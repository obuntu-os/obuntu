use super::*;
use crate::commoncrypto as cc;
use crate::{authorization, status};
use std::ffi::c_void;

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

type OneShot = extern "C" fn(*const u8, u32, *mut u8) -> *mut u8;
type Init = extern "C" fn(*mut c_void) -> i32;
type Update = extern "C" fn(*mut c_void, *const u8, u32) -> i32;
type Final = extern "C" fn(*mut u8, *mut c_void) -> i32;

/// The size of Apple's context structure for each digest.
const DIGESTS: [(&str, usize, usize, OneShot, Init, Update, Final); 7] = [
    ("md4", 16, 92, cc::cc_md4, cc::cc_md4_init, cc::cc_md4_update, cc::cc_md4_final),
    ("md5", 16, 92, cc::cc_md5, cc::cc_md5_init, cc::cc_md5_update, cc::cc_md5_final),
    ("sha1", 20, 96, cc::cc_sha1, cc::cc_sha1_init, cc::cc_sha1_update, cc::cc_sha1_final),
    ("sha224", 28, 104, cc::cc_sha224, cc::cc_sha224_init, cc::cc_sha224_update, cc::cc_sha224_final),
    ("sha256", 32, 104, cc::cc_sha256, cc::cc_sha256_init, cc::cc_sha256_update, cc::cc_sha256_final),
    ("sha384", 48, 208, cc::cc_sha384, cc::cc_sha384_init, cc::cc_sha384_update, cc::cc_sha384_final),
    ("sha512", 64, 208, cc::cc_sha512, cc::cc_sha512_init, cc::cc_sha512_update, cc::cc_sha512_final),
];

#[test]
fn streaming_digests_match_one_shot_and_stay_inside_their_context() {
    let data: Vec<u8> = (0..1000u32).map(|i| (i * 7 + 3) as u8).collect();
    for (name, size, context_size, one_shot, init, update, last) in DIGESTS {
        for length in [0, 1, 55, 56, 63, 64, 65, 111, 112, 127, 128, 129, 999] {
            let mut expected = vec![0; size];
            one_shot(data.as_ptr(), length as u32, expected.as_mut_ptr());
            // Canaries after the context catch a write past Apple's size.
            let mut context = vec![0xa5u32; context_size / 4 + 4];
            let pointer = context.as_mut_ptr() as *mut c_void;
            assert_eq!(init(pointer), 1);
            let mut at = 0;
            let mut copy = None;
            for step in [1, 7, 64, 200, 1000] {
                let take = step.min(length - at);
                update(pointer, data[at..].as_ptr(), take as u32);
                at += take;
                // A context may be copied mid-stream and both copies used.
                if step == 7 {
                    copy = Some((context.clone(), at));
                }
            }
            let mut out = vec![0; size];
            assert_eq!(last(out.as_mut_ptr(), context.as_mut_ptr() as *mut c_void), 1);
            assert_eq!(out, expected, "{name} {length}");
            assert_eq!(context[context_size / 4..], [0xa5a5a5a5u32; 4].map(|_| 0xa5), "{name} overran its context");
            let (mut copy, at) = copy.unwrap();
            let copy_pointer = copy.as_mut_ptr() as *mut c_void;
            update(copy_pointer, data[at..].as_ptr(), (length - at) as u32);
            last(out.as_mut_ptr(), copy_pointer);
            assert_eq!(out, expected, "{name} {length} from a copied context");
        }
    }
}

#[test]
fn published_digest_and_hmac_vectors() {
    for (name, size, _, one_shot, ..) in DIGESTS {
        let mut out = vec![0; size];
        one_shot(b"abc".as_ptr(), 3, out.as_mut_ptr());
        let expected = match name {
            "md4" => "a448017aaf21d8525fc10ae87aa6729d",
            "md5" => "900150983cd24fb0d6963f7d28e17f72",
            "sha1" => "a9993e364706816aba3e25717850c26c9cd0d89d",
            "sha224" => "23097d223405d8228642a477bda255b32aadbce4bda0b3f7e36c9da7",
            "sha256" => "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            "sha384" => "cb00753f45a35e8bb5a03d699ac65007272c32ab0eded1631a8b605a43ff5bed8086072ba1e7cc2358baeca134c825a7",
            _ => "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f",
        };
        assert_eq!(hex(&out), expected, "{name}");
    }
    // RFC 2202 and RFC 4231 test case 2.
    let (key, data) = (b"Jefe", b"what do ya want for nothing?");
    for (algorithm, expected) in [
        (1, "750c783e6ab0b503eaa86e310a5db738"),
        (0, "effcdf6ae5eb2fa2d27416d5f184df9c259a7c79"),
        (5, "a30e01098bc6dbbf45690f3a7e9e6d0f8bbea2a39e6148008fd05e44"),
        (2, "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"),
        (3, "af45d2e376484031617f78d2b58a6b1b9c7ef464f5a01b47e42ec3736322445e8e2240ca5e69e2c78b3239ecfab21649"),
        (4, "164b7a7bfcf819e2e395fbe73b56e0a387bd64222e831fd610270cd7ea2505549758bf75c05a994a6d034f65f8f0e6fdcaeab1a34d4a6b4b636e070a38bce737"),
    ] {
        let mut out = vec![0; expected.len() / 2];
        cc::cc_hmac(algorithm, key.as_ptr(), key.len(), data.as_ptr(), data.len(), out.as_mut_ptr());
        assert_eq!(hex(&out), expected, "algorithm {algorithm}");
        let mut context = [0u32; 96];
        let pointer = context.as_mut_ptr() as *mut c_void;
        cc::cc_hmac_init(pointer, algorithm, key.as_ptr(), key.len());
        cc::cc_hmac_update(pointer, data.as_ptr(), 5);
        let mut copy = context;
        cc::cc_hmac_update(pointer, data[5..].as_ptr(), data.len() - 5);
        cc::cc_hmac_update(copy.as_mut_ptr() as *mut c_void, data[5..].as_ptr(), data.len() - 5);
        for context in [&mut context, &mut copy] {
            let mut streamed = vec![0; out.len()];
            cc::cc_hmac_final(context.as_mut_ptr() as *mut c_void, streamed.as_mut_ptr());
            assert_eq!(streamed, out, "algorithm {algorithm}");
        }
    }
    // A key longer than the block is hashed first (RFC 4231 case 6).
    let long = [0xaa; 131];
    let message = b"Test Using Larger Than Block-Size Key - Hash Key First";
    let mut out = [0; 32];
    cc::cc_hmac(2, long.as_ptr(), long.len(), message.as_ptr(), message.len(), out.as_mut_ptr());
    assert_eq!(hex(&out), "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54");
}

fn crypt(operation: u32, algorithm: u32, options: u32, key: &[u8], iv: Option<&[u8]>, input: &[u8], room: usize) -> (i32, Vec<u8>, usize) {
    let mut out = vec![0; room];
    let mut moved = 0;
    let iv = iv.map_or(std::ptr::null(), <[u8]>::as_ptr);
    let code = cc::cc_crypt(operation, algorithm, options, key.as_ptr(), key.len(), iv, input.as_ptr(), input.len(), out.as_mut_ptr(), room, &mut moved);
    out.truncate(if code == cc::SUCCESS { moved } else { 0 });
    (code, out, moved)
}

#[test]
fn block_ciphers_match_published_vectors() {
    // NIST SP 800-38A F.2.1 and F.1.1.
    let key = unhex("2b7e151628aed2a6abf7158809cf4f3c");
    let iv = unhex("000102030405060708090a0b0c0d0e0f");
    let plain = unhex("6bc1bee22e409f96e93d7e117393172aae2d8a571e03ac9c9eb76fac45af8e51");
    let (code, sealed, _) = crypt(0, 0, 0, &key, Some(&iv), &plain, 32);
    assert_eq!((code, hex(&sealed)), (0, "7649abac8119b246cee98e9b12e9197d5086cb9b507219ee95db113a917678b2".into()));
    assert_eq!(crypt(1, 0, 0, &key, Some(&iv), &sealed, 32).1, plain);
    let (_, ecb, _) = crypt(0, 0, 2, &key, None, &plain[..16], 16);
    assert_eq!(hex(&ecb), "3ad77bb40d7a3660a89ecaf32466ef97");
    // Single DES (FIPS 81 "Now is t"), which is triple DES with one key.
    let des = unhex("0123456789abcdef");
    let (code, sealed, _) = crypt(0, 1, 2, &des, None, b"Now is t", 8);
    assert_eq!((code, hex(&sealed)), (0, "3fa40e8a984d4815".into()));
    let (code, triple, _) = crypt(0, 2, 2, &des.repeat(3), None, b"Now is t", 8);
    assert_eq!((code, triple), (0, sealed));
}

#[test]
fn padding_and_buffer_sizes() {
    let key = [9u8; 32];
    let message = b"seventeen letters";
    let (code, _, needed) = crypt(0, 0, 1, &key, None, message, 31);
    assert_eq!((code, needed), (cc::BUFFER_TOO_SMALL, 32));
    let (code, sealed, _) = crypt(0, 0, 1, &key, None, message, 32);
    assert_eq!((code, sealed.len()), (0, 32));
    // Room for exactly the plaintext is enough to decrypt.
    assert_eq!(crypt(1, 0, 1, &key, None, &sealed, message.len()).1, message);
    assert_eq!(crypt(1, 0, 1, &key, None, &sealed, 4).0, cc::BUFFER_TOO_SMALL);
    assert_eq!(crypt(1, 0, 1, &key, None, &sealed[..31], 64).0, cc::ALIGNMENT_ERROR);
    assert_eq!(crypt(0, 0, 0, &key, None, message, 64).0, cc::ALIGNMENT_ERROR);
    assert_eq!(crypt(0, 0, 1, &key[..15], None, message, 64).0, cc::KEY_SIZE_ERROR);
    assert_eq!(crypt(0, 4, 1, &key, None, message, 64).0, cc::UNIMPLEMENTED);
}

#[test]
fn cryptors_stream_in_any_chunk_size() {
    let key = [3u8; 16];
    let iv = [4u8; 16];
    let message: Vec<u8> = (0..200).collect();
    for (operation_options, chunk) in [(1, 1), (1, 15), (1, 16), (1, 33), (1, 200), (0, 16), (3, 7)] {
        let message = &message[..if operation_options & 1 != 0 { 200 } else { 192 }];
        let whole = crypt(0, 0, operation_options, &key, Some(&iv), message, 256).1;
        for (operation, input, expected) in [(0u32, message, &whole[..]), (1, &whole[..], message)] {
            let mut cryptor = std::ptr::null_mut();
            assert_eq!(cc::cc_cryptor_create(operation, 0, operation_options, key.as_ptr(), 16, iv.as_ptr(), &mut cryptor), 0);
            let run = |cryptor: *mut c_void| {
                let mut out = Vec::new();
                for piece in input.chunks(chunk) {
                    let length = cc::cc_cryptor_get_output_length(cryptor, piece.len(), false);
                    let mut buffer = vec![0; length];
                    let mut moved = 0;
                    assert_eq!(cc::cc_cryptor_update(cryptor, piece.as_ptr(), piece.len(), buffer.as_mut_ptr(), length, &mut moved), 0);
                    assert_eq!(moved, length);
                    out.extend(buffer);
                }
                let room = cc::cc_cryptor_get_output_length(cryptor, 0, true);
                let mut buffer = vec![0; room];
                let mut moved = 0;
                assert_eq!(cc::cc_cryptor_final(cryptor, buffer.as_mut_ptr(), room, &mut moved), 0);
                out.extend(&buffer[..moved]);
                out
            };
            assert_eq!(run(cryptor), expected, "chunk {chunk} options {operation_options}");
            assert_eq!(cc::cc_cryptor_reset(cryptor, iv.as_ptr()), 0);
            assert_eq!(run(cryptor), expected, "after reset");
            cc::cc_cryptor_release(cryptor);
        }
    }
    // A final call without room keeps the block for the next try.
    let mut cryptor = std::ptr::null_mut();
    cc::cc_cryptor_create(0, 0, 1, key.as_ptr(), 16, iv.as_ptr(), &mut cryptor);
    let mut moved = 0;
    assert_eq!(cc::cc_cryptor_final(cryptor, std::ptr::null_mut(), 0, &mut moved), cc::BUFFER_TOO_SMALL);
    let mut buffer = [0; 16];
    assert_eq!(cc::cc_cryptor_final(cryptor, buffer.as_mut_ptr(), moved, &mut moved), 0);
    assert_eq!(crypt(1, 0, 1, &key, Some(&iv), &buffer, 16).1, b"");
    cc::cc_cryptor_release(cryptor);
}

#[test]
fn random_bytes_sessions_and_symbols() {
    let mut a = [0u8; 32];
    let mut b = [0u8; 32];
    assert_eq!(cc::cc_random_generate_bytes(a.as_mut_ptr(), 32), 0);
    assert_eq!(crate::sec_random_copy_bytes(std::ptr::null(), 32, b.as_mut_ptr()), 0);
    assert!(a != b && a != [0; 32]);
    assert_eq!(crate::sec_random_copy_bytes(std::ptr::null(), 4, std::ptr::null_mut()), status::PARAM);

    let (mut id, mut attributes) = (0, 0);
    assert_eq!(crate::session_get_info(u32::MAX, &mut id, &mut attributes), 0);
    assert!(id > 0);

    let mut symbols = std::collections::HashMap::new();
    crate::register_symbols(&mut symbols);
    // Data symbols are cells holding constant CFStrings.
    let constant = |name: &str| text(unsafe { *(symbols[name] as *const CFRef) });
    assert_eq!(constant("_kSecClass"), "class");
    assert_eq!(constant("_kSecAttrAccount"), "acct");
    assert_eq!(constant("_kSecKeyAlgorithmRSASignatureMessagePKCS1v15SHA256"), "RSASignatureMessagePKCS1v15SHA256");
    assert!(unsafe { *(symbols["_kSecRandomDefault"] as *const usize) } == 0);
    // Nothing is registered that only pretends to work.
    for missing in ["_SecCodeSignerCreate", "_AuthorizationExecuteWithPrivileges", "_SecKeychainItemSetAccess", "_SecTaskCreateWithAuditToken"] {
        assert!(!symbols.contains_key(missing), "{missing}");
    }
}

#[test]
fn authorization_rights_are_kept_and_checked() {
    // The rights database lives under XDG_DATA_HOME, which the harness redirects.
    keyring();
    let mut session = std::ptr::null_mut();
    assert_eq!(authorization::authorization_create(std::ptr::null(), std::ptr::null(), 0, &mut session), 0);
    let name = c"com.obuntu.test.right";
    let mut definition = std::ptr::null();
    assert_eq!(authorization::authorization_right_get(name.as_ptr(), &mut definition), -60005);

    #[repr(C)]
    struct Item(*const std::ffi::c_char, usize, *const u8, u32);
    #[repr(C)]
    struct Set(u32, *const Item);
    let item = Item(name.as_ptr(), 0, std::ptr::null(), 0);
    let set = Set(1, &item);
    let rights = &set as *const Set as *const authorization::ItemSet;
    let copy = || authorization::authorization_copy_rights(session, rights, std::ptr::null(), 0, std::ptr::null_mut());
    assert_eq!(copy(), -60005, "an undefined right is denied");

    let set_right = |value: CFRef| authorization::authorization_right_set(session, name.as_ptr(), value, std::ptr::null(), std::ptr::null(), std::ptr::null());
    assert_eq!(set_right(dictionary(&[("class", cf::string("rule")), ("rule", cf::string("authenticate-admin"))])), 0);
    assert_eq!(authorization::authorization_right_get(name.as_ptr(), &mut definition), 0);
    assert_eq!(text(cf::get(definition, "rule")), "authenticate-admin");
    assert_eq!(set_right(cf::string("authenticate-admin")), 0);
    assert_eq!(copy(), -60007, "nothing can authenticate the user");
    assert_eq!(set_right(cf::string("allow")), 0);
    assert_eq!(copy(), 0);
    let mut granted = std::ptr::null_mut();
    assert_eq!(authorization::authorization_copy_rights(session, rights, std::ptr::null(), 0, &mut granted), 0);
    assert_eq!(authorization::authorization_free_item_set(granted), 0);

    assert_eq!(authorization::authorization_right_remove(session, name.as_ptr()), 0);
    assert_eq!(authorization::authorization_right_get(c"../escape".as_ptr(), &mut definition), -60001);
    assert_eq!(authorization::authorization_free(session, 0), 0);
}
