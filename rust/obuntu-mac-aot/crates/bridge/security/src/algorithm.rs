//! `SecKeyAlgorithm` constants and what each one means.

use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hash {
    Sha1,
    Sha224,
    Sha256,
    Sha384,
    Sha512,
}

impl Hash {
    pub const ALL: [(Hash, &str); 5] =
        [(Hash::Sha1, "SHA1"), (Hash::Sha224, "SHA224"), (Hash::Sha256, "SHA256"), (Hash::Sha384, "SHA384"), (Hash::Sha512, "SHA512")];

    pub fn length(self) -> usize {
        match self {
            Hash::Sha1 => 20,
            Hash::Sha224 => 28,
            Hash::Sha256 => 32,
            Hash::Sha384 => 48,
            Hash::Sha512 => 64,
        }
    }

    pub fn digest(self, data: &[u8]) -> Vec<u8> {
        use crate::ossl;
        let mut out = vec![0; self.length()];
        let function = match self {
            Hash::Sha1 => ossl::SHA1,
            Hash::Sha224 => ossl::SHA224,
            Hash::Sha256 => ossl::SHA256,
            Hash::Sha384 => ossl::SHA384,
            Hash::Sha512 => ossl::SHA512,
        };
        unsafe { function(data.as_ptr(), data.len(), out.as_mut_ptr()) };
        out
    }

    pub fn evp(self) -> crate::ossl::P {
        use crate::ossl;
        unsafe {
            match self {
                Hash::Sha1 => ossl::EVP_sha1(),
                Hash::Sha224 => ossl::EVP_sha224(),
                Hash::Sha256 => ossl::EVP_sha256(),
                Hash::Sha384 => ossl::EVP_sha384(),
                Hash::Sha512 => ossl::EVP_sha512(),
            }
        }
    }
}

/// What an algorithm does. "Message" forms hash their input; "digest" forms are given the hash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scheme {
    RsaSignRaw,
    RsaSignPkcs1 { hash: Option<Hash>, message: bool },
    RsaSignPss { hash: Hash, message: bool },
    EcdsaSign { hash: Option<Hash>, message: bool },
    RsaEncryptRaw,
    RsaEncryptPkcs1,
    RsaEncryptOaep(Hash),
    Ecies { hash: Hash, variable_iv: bool },
    Ecdh { kdf: Option<Hash> },
}

fn leak(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

/// `(symbol, value, scheme)` of every algorithm constant.
fn table() -> &'static [(&'static str, &'static str, Scheme)] {
    static TABLE: OnceLock<Vec<(&'static str, &'static str, Scheme)>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut all: Vec<(String, Scheme)> = vec![
            ("RSASignatureRaw".into(), Scheme::RsaSignRaw),
            ("RSASignatureDigestPKCS1v15Raw".into(), Scheme::RsaSignPkcs1 { hash: None, message: false }),
            ("ECDSASignatureDigestX962".into(), Scheme::EcdsaSign { hash: None, message: false }),
            ("RSAEncryptionRaw".into(), Scheme::RsaEncryptRaw),
            ("RSAEncryptionPKCS1".into(), Scheme::RsaEncryptPkcs1),
            ("ECDHKeyExchangeStandard".into(), Scheme::Ecdh { kdf: None }),
            ("ECDHKeyExchangeCofactor".into(), Scheme::Ecdh { kdf: None }),
        ];
        for (hash, name) in Hash::ALL {
            for (form, message) in [("Digest", false), ("Message", true)] {
                all.push((format!("RSASignature{form}PKCS1v15{name}"), Scheme::RsaSignPkcs1 { hash: Some(hash), message }));
                all.push((format!("RSASignature{form}PSS{name}"), Scheme::RsaSignPss { hash, message }));
                all.push((format!("ECDSASignature{form}X962{name}"), Scheme::EcdsaSign { hash: Some(hash), message }));
            }
            all.push((format!("RSAEncryptionOAEP{name}"), Scheme::RsaEncryptOaep(hash)));
            // The cofactor of the NIST curves is one, so both forms compute the same.
            for kind in ["Standard", "Cofactor"] {
                all.push((format!("ECIESEncryption{kind}X963{name}AESGCM"), Scheme::Ecies { hash, variable_iv: false }));
                all.push((format!("ECIESEncryption{kind}VariableIVX963{name}AESGCM"), Scheme::Ecies { hash, variable_iv: true }));
                all.push((format!("ECDHKeyExchange{kind}X963{name}"), Scheme::Ecdh { kdf: Some(hash) }));
            }
        }
        all.into_iter().map(|(name, scheme)| (leak(format!("_kSecKeyAlgorithm{name}")), leak(name), scheme)).collect()
    })
}

/// The data symbols and their string values, including the key exchange parameters.
pub fn constants() -> impl Iterator<Item = (&'static str, &'static str)> {
    table().iter().map(|&(symbol, value, _)| (symbol, value)).chain([
        ("_kSecKeyKeyExchangeParameterRequestedSize", "requestedSize"),
        ("_kSecKeyKeyExchangeParameterSharedInfo", "sharedInfo"),
    ])
}

pub fn scheme(value: &str) -> Option<Scheme> {
    table().iter().find(|(_, v, _)| *v == value).map(|&(_, _, s)| s)
}
