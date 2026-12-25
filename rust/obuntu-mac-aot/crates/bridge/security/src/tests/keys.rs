use super::*;
use crate::algorithm::{scheme, Scheme};
use crate::key::{self, Key, EC, RSA};
use crate::status;
use cf::{data, number, string};

fn named(name: &str) -> Scheme {
    scheme(name).unwrap_or_else(|| panic!("unknown algorithm {name}"))
}

#[test]
fn external_forms_are_apples_and_import_again() {
    for (kind, bits, public_length, private_length) in [(EC, 256, 65, 97), (EC, 384, 97, 145), (EC, 521, 133, 199)] {
        let private = Key::generate(kind, bits).unwrap();
        let public = private.public().unwrap();
        let (secret, open) = (private.external().unwrap(), public.external().unwrap());
        assert_eq!((open.len(), secret.len(), open[0]), (public_length, private_length, 4));
        assert_eq!(secret[..public_length], open[..], "the private form starts with the public key");
        assert_eq!(Key::from_external(&secret, EC, true).unwrap().external().unwrap(), secret);
        assert_eq!(Key::from_external(&open, EC, false).unwrap().external().unwrap(), open);
        // A scalar that does not belong to the point is refused.
        let mut wrong = secret.clone();
        *wrong.last_mut().unwrap() ^= 1;
        assert!(Key::from_external(&wrong, EC, true).is_none());
    }
    let private = Key::generate(RSA, 2048).unwrap();
    let (secret, open) = (private.external().unwrap(), private.public().unwrap().external().unwrap());
    // PKCS#1 RSAPublicKey: a sequence of the modulus and exponent, no algorithm identifier.
    assert_eq!(open.len(), 270);
    assert_eq!(Key::from_external(&open, RSA, false).unwrap().external().unwrap(), open);
    assert_eq!(Key::from_external(&secret, RSA, true).unwrap().external().unwrap(), secret);
    assert!(Key::from_external(&secret, EC, true).is_none());
    assert!(Key::from_external(b"junk", RSA, false).is_none());
}

/// Verifies with the `openssl` program, so the signature format is not only our own.
fn openssl_accepts(public: &Key, hash: &str, message: &[u8], signature: &[u8], pss: bool) {
    let scratch = Scratch::new("sign");
    std::fs::write(scratch.path("key.der"), public.public_der().unwrap()).unwrap();
    std::fs::write(scratch.path("message"), message).unwrap();
    std::fs::write(scratch.path("signature"), signature).unwrap();
    let mut arguments = vec!["dgst", hash, "-verify", "key.der", "-keyform", "DER", "-signature", "signature"];
    if pss {
        arguments.extend(["-sigopt", "rsa_padding_mode:pss", "-sigopt", "rsa_pss_saltlen:digest"]);
    }
    arguments.push("message");
    openssl(&scratch.0, &arguments);
}

#[test]
fn signatures_verify_here_and_in_openssl() {
    let message = b"obuntu signs this";
    let rsa = Key::generate(RSA, 2048).unwrap();
    let ec = Key::generate(EC, 256).unwrap();
    for (key, name, hash, pss) in [
        (&rsa, "RSASignatureMessagePKCS1v15SHA256", "-sha256", false),
        (&rsa, "RSASignatureMessagePKCS1v15SHA1", "-sha1", false),
        (&rsa, "RSASignatureMessagePSSSHA384", "-sha384", true),
        (&ec, "ECDSASignatureMessageX962SHA256", "-sha256", false),
        (&ec, "ECDSASignatureMessageX962SHA512", "-sha512", false),
    ] {
        let algorithm = named(name);
        let signature = key.sign(algorithm, message).unwrap();
        let public = key.public().unwrap();
        assert!(public.verify(algorithm, message, &signature), "{name}");
        assert!(!public.verify(algorithm, b"another message", &signature), "{name}");
        openssl_accepts(&public, hash, message, &signature, pss);
    }
    // A digest algorithm takes the hash, and only one of the right length.
    let digest = crate::algorithm::Hash::Sha256.digest(message);
    for (key, form, whole) in [(&rsa, "RSASignatureDigestPKCS1v15SHA256", "RSASignatureMessagePKCS1v15SHA256"), (&ec, "ECDSASignatureDigestX962SHA256", "ECDSASignatureMessageX962SHA256")] {
        let signature = key.sign(named(form), &digest).unwrap();
        assert!(key.public().unwrap().verify(named(whole), message, &signature), "{form}");
        assert!(key.sign(named(form), message).is_none(), "{form} takes a digest");
    }
    let raw = rsa.sign(named("RSASignatureRaw"), &digest).unwrap();
    assert_eq!(raw.len(), 256);
    assert!(rsa.public().unwrap().verify(named("RSASignatureRaw"), &digest, &raw));
    // The wrong kind of key, and a public key, cannot sign.
    assert!(ec.sign(named("RSASignatureMessagePKCS1v15SHA256"), message).is_none());
    assert!(rsa.public().unwrap().sign(named("RSASignatureMessagePKCS1v15SHA256"), message).is_none());
}

#[test]
fn rsa_and_ecies_encryption() {
    let rsa = Key::generate(RSA, 2048).unwrap();
    for name in ["RSAEncryptionPKCS1", "RSAEncryptionOAEPSHA1", "RSAEncryptionOAEPSHA256"] {
        let sealed = rsa.public().unwrap().encrypt(named(name), b"secret").unwrap();
        assert_eq!(rsa.decrypt(named(name), &sealed).unwrap(), b"secret", "{name}");
    }
    let scratch = Scratch::new("oaep");
    std::fs::write(scratch.path("key.der"), rsa.der().unwrap()).unwrap();
    std::fs::write(scratch.path("sealed"), rsa.public().unwrap().encrypt(named("RSAEncryptionOAEPSHA256"), b"for openssl").unwrap()).unwrap();
    let opened = openssl(&scratch.0, &["pkeyutl", "-decrypt", "-inkey", "key.der", "-keyform", "DER", "-in", "sealed", "-pkeyopt", "rsa_padding_mode:oaep", "-pkeyopt", "rsa_oaep_md:sha256"]);
    assert_eq!(opened, b"for openssl");

    for (bits, name) in [(256, "ECIESEncryptionStandardX963SHA256AESGCM"), (384, "ECIESEncryptionCofactorVariableIVX963SHA384AESGCM")] {
        let private = Key::generate(EC, bits).unwrap();
        let algorithm = named(name);
        let sealed = private.public().unwrap().encrypt(algorithm, b"ecies payload").unwrap();
        // Ephemeral public key, ciphertext, 16-byte tag.
        assert_eq!(sealed.len(), 1 + 2 * (bits as usize / 8) + 13 + 16);
        assert_eq!(private.decrypt(algorithm, &sealed).unwrap(), b"ecies payload");
        assert!(Key::generate(EC, bits).unwrap().decrypt(algorithm, &sealed).is_none());
        let mut tampered = sealed.clone();
        *tampered.last_mut().unwrap() ^= 1;
        assert!(private.decrypt(algorithm, &tampered).is_none());
        assert!(private.decrypt(algorithm, &sealed[..20]).is_none());
    }
}

#[test]
fn key_exchange_agrees_and_derives() {
    let (a, b) = (Key::generate(EC, 256).unwrap(), Key::generate(EC, 256).unwrap());
    let one = a.exchange(&b.public().unwrap()).unwrap();
    assert_eq!(one, b.exchange(&a.public().unwrap()).unwrap());
    assert_eq!(one.len(), 32);
    let derived = key::x963_kdf(crate::algorithm::Hash::Sha256, &one, b"info", 40);
    let first = crate::algorithm::Hash::Sha256.digest(&[&one[..], &1u32.to_be_bytes(), b"info"].concat());
    assert_eq!((derived.len(), &derived[..32]), (40, &first[..]));
}

#[test]
fn the_c_calls_check_their_arguments() {
    foundation();
    let parameters = |kind: &str, bits| dictionary(&[("type", string(kind)), ("bsiz", number(bits))]);
    let private = key::sec_key_create_random_key(parameters(EC, 256), std::ptr::null_mut());
    assert_eq!(crate::object::cf_get_type_id(private), key::sec_key_get_type_id());
    let public = key::sec_key_copy_public_key(private);
    assert_eq!(key::sec_key_get_block_size(public), 32);

    let mut error = std::ptr::null();
    let exported = key::sec_key_copy_external_representation(public, &mut error);
    let attributes = dictionary(&[("type", string(EC)), ("kcls", string("0"))]);
    assert!(!key::sec_key_create_with_data(exported, attributes, &mut error).is_null());
    assert!(key::sec_key_create_with_data(exported, dictionary(&[("type", string(EC))]), &mut error).is_null());
    assert_eq!(obuntu_abi_darwin::cf_extra::cf_error_get_code(error), status::PARAM as isize);
    assert!(key::sec_key_create_with_data(data(b"short"), attributes, &mut error).is_null());
    assert_eq!(obuntu_abi_darwin::cf_extra::cf_error_get_code(error), status::DECODE as isize);
    assert!(text(obuntu_abi_darwin::cf_extra::cf_error_copy_description(error)).contains("not a key"));

    let described = key::sec_key_copy_attributes(public);
    assert_eq!(cf::read_number(cf::get(described, "bsiz")), Some(256));
    assert_eq!(text(cf::get(described, "kcls")), "0");

    let supported = |k, operation, name: &str| key::sec_key_is_algorithm_supported(k, operation, string(name));
    assert_eq!(supported(private, 0, "ECDSASignatureMessageX962SHA256"), 1);
    assert_eq!(supported(public, 1, "ECDSASignatureMessageX962SHA256"), 1);
    assert_eq!(supported(public, 0, "ECDSASignatureMessageX962SHA256"), 0);
    assert_eq!(supported(public, 2, "ECIESEncryptionStandardX963SHA256AESGCM"), 1);
    assert_eq!(supported(private, 4, "ECDHKeyExchangeStandard"), 1);
    assert_eq!(supported(private, 0, "RSASignatureMessagePKCS1v15SHA256"), 0);

    assert!(key::sec_key_create_random_key(parameters(EC, 123), &mut error).is_null());
    let enclave = dictionary(&[("type", string(EC)), ("bsiz", number(256)), ("tkid", string("com.apple.setoken"))]);
    assert!(key::sec_key_create_random_key(enclave, &mut error).is_null());
    assert_eq!(obuntu_abi_darwin::cf_extra::cf_error_get_code(error), status::UNIMPLEMENTED as isize);
}
