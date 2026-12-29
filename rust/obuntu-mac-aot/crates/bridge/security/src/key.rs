//! `SecKey`: RSA and NIST-curve keys — making, importing, exporting, signing, verifying,
//! encrypting (RSA, ECIES) and ECDH.
//!
//! A key object holds its DER encoding (the private key, or the SubjectPublicKeyInfo), so it
//! owns no OpenSSL state and is freed with the object.

use crate::algorithm::{self, Hash, Scheme};
use crate::cf::{self, CFRef};
use crate::object::{self, Kind};
use crate::ossl::{self, Owned, P};
use crate::status;

pub const RSA: &str = "42";
pub const EC: &str = "73";
const PUBLIC_CLASS: &str = "0";
const PRIVATE_CLASS: &str = "1";

pub struct Key {
    pkey: Owned,
    pub private: bool,
}

impl Key {
    pub fn is_rsa(&self) -> bool {
        unsafe { ossl::EVP_PKEY_get_base_id(self.pkey.ptr) == ossl::NID_RSA }
    }

    pub fn bits(&self) -> i64 {
        unsafe { ossl::EVP_PKEY_get_bits(self.pkey.ptr) as i64 }
    }

    fn size(&self) -> usize {
        unsafe { ossl::EVP_PKEY_get_size(self.pkey.ptr).max(0) as usize }
    }

    pub fn from_private_der(der: &[u8]) -> Option<Key> {
        Some(Key { pkey: ossl::private_key(der)?, private: true }).filter(Key::supported)
    }

    pub fn from_public_der(spki: &[u8]) -> Option<Key> {
        Some(Key { pkey: ossl::public_key(spki)?, private: false }).filter(Key::supported)
    }

    fn supported(&self) -> bool {
        let id = unsafe { ossl::EVP_PKEY_get_base_id(self.pkey.ptr) };
        id == ossl::NID_RSA || id == ossl::NID_EC
    }

    /// The encoding the key object stores.
    pub fn der(&self) -> Option<Vec<u8>> {
        if self.private { ossl::der(ossl::i2d_PrivateKey, self.pkey.ptr) } else { self.public_der() }
    }

    /// The SubjectPublicKeyInfo of either half.
    pub fn public_der(&self) -> Option<Vec<u8>> {
        ossl::der(ossl::i2d_PUBKEY, self.pkey.ptr)
    }

    pub fn public(&self) -> Option<Key> {
        Key::from_public_der(&self.public_der()?)
    }

    /// Apple's external representation: PKCS#1 for RSA; `04 X Y` for an EC public key,
    /// followed by the scalar `K` for a private one.
    pub fn external(&self) -> Option<Vec<u8>> {
        if self.is_rsa() {
            return ossl::der(if self.private { ossl::i2d_PrivateKey } else { ossl::i2d_PublicKey }, self.pkey.ptr);
        }
        let ec = Owned::new(unsafe { ossl::EVP_PKEY_get1_EC_KEY(self.pkey.ptr) }, ossl::EC_KEY_free)?;
        unsafe {
            let group = ossl::EC_KEY_get0_group(ec.ptr);
            let point = ossl::EC_KEY_get0_public_key(ec.ptr);
            let form = ossl::POINT_UNCOMPRESSED;
            let n = ossl::EC_POINT_point2oct(group, point, form, std::ptr::null_mut(), 0, std::ptr::null_mut());
            if n == 0 {
                return None;
            }
            let mut out = vec![0u8; n];
            ossl::EC_POINT_point2oct(group, point, form, out.as_mut_ptr(), n, std::ptr::null_mut());
            if self.private {
                let width = (ossl::EC_GROUP_get_degree(group) as usize).div_ceil(8);
                let mut scalar = vec![0u8; width];
                if ossl::BN_bn2binpad(ossl::EC_KEY_get0_private_key(ec.ptr), scalar.as_mut_ptr(), width as i32) < 0 {
                    return None;
                }
                out.extend(scalar);
            }
            Some(out)
        }
    }

    /// Imports an external representation of the given type and class.
    pub fn from_external(bytes: &[u8], key_type: &str, private: bool) -> Option<Key> {
        match key_type {
            RSA if private => Key::from_private_der(bytes).filter(Key::is_rsa),
            RSA => {
                let mut at = bytes.as_ptr();
                let pkcs1 = unsafe { ossl::d2i_PublicKey(ossl::NID_RSA, std::ptr::null_mut(), &mut at, bytes.len() as _) };
                match Owned::new(pkcs1, ossl::EVP_PKEY_free) {
                    Some(pkey) => Some(Key { pkey, private: false }),
                    None => Key::from_public_der(bytes).filter(Key::is_rsa),
                }
            }
            EC => Key::from_ec_point(bytes, private),
            _ => None,
        }
    }

    fn from_ec_point(bytes: &[u8], private: bool) -> Option<Key> {
        let parts = if private { 3 } else { 2 };
        let (nid, width) = [(ossl::NID_P256, 32), (ossl::NID_P384, 48), (ossl::NID_P521, 66)]
            .into_iter()
            .find(|&(_, width)| bytes.len() == 1 + parts * width)?;
        if bytes[0] != 0x04 {
            return None;
        }
        let (point_bytes, scalar) = bytes.split_at(1 + 2 * width);
        unsafe {
            let ec = Owned::new(ossl::EC_KEY_new_by_curve_name(nid), ossl::EC_KEY_free)?;
            let group = ossl::EC_KEY_get0_group(ec.ptr);
            let point = Owned::new(ossl::EC_POINT_new(group), ossl::EC_POINT_free)?;
            if ossl::EC_POINT_oct2point(group, point.ptr, point_bytes.as_ptr(), point_bytes.len(), std::ptr::null_mut()) != 1
                || ossl::EC_KEY_set_public_key(ec.ptr, point.ptr) != 1
            {
                return None;
            }
            if private {
                let n = Owned::new(ossl::BN_bin2bn(scalar.as_ptr(), scalar.len() as i32, std::ptr::null_mut()), ossl::BN_clear_free)?;
                // The check also refuses a scalar that does not belong to the point.
                if ossl::EC_KEY_set_private_key(ec.ptr, n.ptr) != 1 || ossl::EC_KEY_check_key(ec.ptr) != 1 {
                    return None;
                }
            }
            let pkey = Owned::new(ossl::EVP_PKEY_new(), ossl::EVP_PKEY_free)?;
            (ossl::EVP_PKEY_set1_EC_KEY(pkey.ptr, ec.ptr) == 1).then_some(Key { pkey, private })
        }
    }

    pub fn generate(key_type: &str, bits: i64) -> Option<Key> {
        let (id, nid) = match (key_type, bits) {
            (RSA, 1024..=16384) => (ossl::NID_RSA, 0),
            (EC, 256) => (ossl::NID_EC, ossl::NID_P256),
            (EC, 384) => (ossl::NID_EC, ossl::NID_P384),
            (EC, 521) => (ossl::NID_EC, ossl::NID_P521),
            _ => return None,
        };
        unsafe {
            let ctx = Owned::new(ossl::EVP_PKEY_CTX_new_id(id, std::ptr::null_mut()), ossl::EVP_PKEY_CTX_free)?;
            if ossl::EVP_PKEY_keygen_init(ctx.ptr) != 1 {
                return None;
            }
            let set = if id == ossl::NID_RSA {
                ossl::EVP_PKEY_CTX_set_rsa_keygen_bits(ctx.ptr, bits as i32)
            } else {
                ossl::EVP_PKEY_CTX_set_ec_paramgen_curve_nid(ctx.ptr, nid)
            };
            let mut pkey = std::ptr::null_mut();
            if set != 1 || ossl::EVP_PKEY_keygen(ctx.ptr, &mut pkey) != 1 {
                return None;
            }
            Some(Key { pkey: Owned::new(pkey, ossl::EVP_PKEY_free)?, private: true })
        }
    }

    pub fn object(&self) -> CFRef {
        let Some(der) = self.der() else { return std::ptr::null() };
        let object = object::new(Kind::Key);
        object.put("der", cf::data(&der)).put("private", cf::boolean(self.private));
        object.0
    }

    pub fn load(object: CFRef) -> Option<Key> {
        let der = object::bytes(object, Kind::Key, "der")?;
        if cf::read_bool(object::field(object, Kind::Key, "private")) {
            Key::from_private_der(&der)
        } else {
            Key::from_public_der(&der)
        }
    }

    /// Apple's `kSecAttrApplicationLabel`: the SHA-1 of the public key's external form.
    pub fn label_hash(&self) -> Option<[u8; 20]> {
        Some(ossl::sha1(&self.public()?.external()?))
    }

    // --- Operations ---

    fn context(&self, init: unsafe fn(P) -> i32) -> Option<Owned> {
        unsafe {
            let ctx = Owned::new(ossl::EVP_PKEY_CTX_new(self.pkey.ptr, std::ptr::null_mut()), ossl::EVP_PKEY_CTX_free)?;
            (init(ctx.ptr) == 1).then_some(ctx)
        }
    }

    /// Padding and hashes for the RSA schemes; `false` if OpenSSL refuses one.
    fn configure(ctx: P, padding: i32, signature_hash: Option<Hash>) -> bool {
        unsafe {
            (padding == 0 || ossl::EVP_PKEY_CTX_set_rsa_padding(ctx, padding) == 1)
                && signature_hash.is_none_or(|h| ossl::EVP_PKEY_CTX_set_signature_md(ctx, h.evp()) == 1)
                && (padding != ossl::PAD_PSS || ossl::EVP_PKEY_CTX_set_rsa_pss_saltlen(ctx, ossl::PSS_SALT_IS_DIGEST) == 1)
        }
    }

    /// The padding, hash and bytes to sign or check for a signature scheme, or `None` when
    /// this key cannot use it.
    fn signature_input(&self, scheme: Scheme, data: &[u8]) -> Option<(i32, Option<Hash>, Vec<u8>)> {
        let (rsa, padding, hash, message) = match scheme {
            Scheme::RsaSignRaw => (true, ossl::PAD_NONE, None, false),
            Scheme::RsaSignPkcs1 { hash, message } => (true, ossl::PAD_PKCS1, hash, message),
            Scheme::RsaSignPss { hash, message } => (true, ossl::PAD_PSS, Some(hash), message),
            Scheme::EcdsaSign { hash, message } => (false, 0, hash, message),
            _ => return None,
        };
        if rsa != self.is_rsa() {
            return None;
        }
        let input = match hash {
            Some(h) if message => h.digest(data),
            Some(h) if data.len() != h.length() => return None,
            _ if padding == ossl::PAD_NONE => {
                // A raw operation takes a whole block; shorter input is a smaller number.
                let mut block = vec![0; self.size().checked_sub(data.len())?];
                block.extend_from_slice(data);
                block
            }
            _ => data.to_vec(),
        };
        Some((padding, hash, input))
    }

    pub fn sign(&self, scheme: Scheme, data: &[u8]) -> Option<Vec<u8>> {
        let (padding, hash, input) = self.signature_input(scheme, data)?;
        if !self.private {
            return None;
        }
        let ctx = self.context(ossl::EVP_PKEY_sign_init)?;
        if !Self::configure(ctx.ptr, padding, hash) {
            return None;
        }
        let mut n = self.size();
        let mut out = vec![0; n];
        let ok = unsafe { ossl::EVP_PKEY_sign(ctx.ptr, out.as_mut_ptr(), &mut n, input.as_ptr(), input.len()) } == 1;
        out.truncate(n);
        ok.then_some(out)
    }

    pub fn verify(&self, scheme: Scheme, data: &[u8], signature: &[u8]) -> bool {
        let Some((padding, hash, input)) = self.signature_input(scheme, data) else { return false };
        let Some(ctx) = self.context(ossl::EVP_PKEY_verify_init) else { return false };
        Self::configure(ctx.ptr, padding, hash)
            && unsafe { ossl::EVP_PKEY_verify(ctx.ptr, signature.as_ptr(), signature.len(), input.as_ptr(), input.len()) } == 1
    }

    fn rsa_crypt(&self, scheme: Scheme, data: &[u8], encrypt: bool) -> Option<Vec<u8>> {
        let (padding, hash) = match scheme {
            Scheme::RsaEncryptRaw => (ossl::PAD_NONE, None),
            Scheme::RsaEncryptPkcs1 => (ossl::PAD_PKCS1, None),
            Scheme::RsaEncryptOaep(h) => (ossl::PAD_OAEP, Some(h)),
            _ => return None,
        };
        if !self.is_rsa() {
            return None;
        }
        let ctx = self.context(if encrypt { ossl::EVP_PKEY_encrypt_init } else { ossl::EVP_PKEY_decrypt_init })?;
        let mut n = self.size();
        let mut out = vec![0; n];
        unsafe {
            if ossl::EVP_PKEY_CTX_set_rsa_padding(ctx.ptr, padding) != 1 {
                return None;
            }
            if hash.is_some_and(|h| ossl::EVP_PKEY_CTX_set_rsa_oaep_md(ctx.ptr, h.evp()) != 1) {
                return None;
            }
            let run = if encrypt { ossl::EVP_PKEY_encrypt } else { ossl::EVP_PKEY_decrypt };
            if run(ctx.ptr, out.as_mut_ptr(), &mut n, data.as_ptr(), data.len()) != 1 {
                return None;
            }
        }
        out.truncate(n);
        Some(out)
    }

    pub fn encrypt(&self, scheme: Scheme, data: &[u8]) -> Option<Vec<u8>> {
        match scheme {
            Scheme::Ecies { hash, variable_iv } => self.ecies_encrypt(hash, variable_iv, data),
            _ => self.rsa_crypt(scheme, data, true),
        }
    }

    pub fn decrypt(&self, scheme: Scheme, data: &[u8]) -> Option<Vec<u8>> {
        if !self.private {
            return None;
        }
        match scheme {
            Scheme::Ecies { hash, variable_iv } => self.ecies_decrypt(hash, variable_iv, data),
            _ => self.rsa_crypt(scheme, data, false),
        }
    }

    /// The ECDH secret between this private key and a peer's public key.
    pub fn exchange(&self, peer: &Key) -> Option<Vec<u8>> {
        if !self.private || self.is_rsa() || peer.is_rsa() {
            return None;
        }
        let ctx = self.context(ossl::EVP_PKEY_derive_init)?;
        unsafe {
            let mut n = 0;
            if ossl::EVP_PKEY_derive_set_peer(ctx.ptr, peer.pkey.ptr) != 1
                || ossl::EVP_PKEY_derive(ctx.ptr, std::ptr::null_mut(), &mut n) != 1
            {
                return None;
            }
            let mut out = vec![0; n];
            if ossl::EVP_PKEY_derive(ctx.ptr, out.as_mut_ptr(), &mut n) != 1 {
                return None;
            }
            out.truncate(n);
            Some(out)
        }
    }

    /// The AES key and IV of one ECIES message: AES-128 up to P-256, AES-256 above; a zero IV
    /// unless the variable form draws it from the KDF too.
    fn ecies_material(&self, secret: &[u8], ephemeral: &[u8], hash: Hash, variable_iv: bool) -> (Vec<u8>, [u8; 16]) {
        let key_length = if self.bits() > 256 { 32 } else { 16 };
        let mut material = x963_kdf(hash, secret, ephemeral, key_length + if variable_iv { 16 } else { 0 });
        let mut iv = [0; 16];
        if variable_iv {
            iv.copy_from_slice(&material[key_length..]);
        }
        material.truncate(key_length);
        (material, iv)
    }

    /// `ephemeral public key || ciphertext || GCM tag`.
    fn ecies_encrypt(&self, hash: Hash, variable_iv: bool, data: &[u8]) -> Option<Vec<u8>> {
        if self.is_rsa() {
            return None;
        }
        let ephemeral = Key::generate(EC, self.bits())?;
        let mut out = ephemeral.public()?.external()?;
        let secret = ephemeral.exchange(self)?;
        let (key, iv) = self.ecies_material(&secret, &out, hash, variable_iv);
        out.extend(gcm(&key, &iv, data, None)?);
        Some(out)
    }

    fn ecies_decrypt(&self, hash: Hash, variable_iv: bool, data: &[u8]) -> Option<Vec<u8>> {
        if self.is_rsa() {
            return None;
        }
        let point = 1 + 2 * (self.bits() as usize).div_ceil(8);
        let (ephemeral, sealed) = data.split_at_checked(point)?;
        let peer = Key::from_external(ephemeral, EC, false)?;
        let secret = self.exchange(&peer)?;
        let (key, iv) = self.ecies_material(&secret, ephemeral, hash, variable_iv);
        let (ciphertext, tag) = sealed.split_at_checked(sealed.len().checked_sub(16)?)?;
        gcm(&key, &iv, ciphertext, Some(tag))
    }
}

/// The ANSI X9.63 key derivation function.
pub fn x963_kdf(hash: Hash, secret: &[u8], info: &[u8], length: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(length + hash.length());
    let mut counter = 1u32;
    while out.len() < length {
        out.extend(hash.digest(&[secret, &counter.to_be_bytes(), info].concat()));
        counter += 1;
    }
    out.truncate(length);
    out
}

/// AES-GCM with a 16-byte IV and tag. Encrypting (no `tag`) appends the tag; decrypting
/// checks it.
fn gcm(key: &[u8], iv: &[u8; 16], input: &[u8], tag: Option<&[u8]>) -> Option<Vec<u8>> {
    const SET_IV_LENGTH: i32 = 0x9;
    const GET_TAG: i32 = 0x10;
    const SET_TAG: i32 = 0x11;
    unsafe {
        let cipher = if key.len() == 32 { ossl::EVP_aes_256_gcm() } else { ossl::EVP_aes_128_gcm() };
        let ctx = Owned::new(ossl::EVP_CIPHER_CTX_new(), ossl::EVP_CIPHER_CTX_free)?;
        let encrypt = tag.is_none() as i32;
        let null = std::ptr::null_mut();
        if ossl::EVP_CipherInit_ex(ctx.ptr, cipher, null, std::ptr::null(), std::ptr::null(), encrypt) != 1
            || ossl::EVP_CIPHER_CTX_ctrl(ctx.ptr, SET_IV_LENGTH, iv.len() as i32, null) != 1
            || ossl::EVP_CipherInit_ex(ctx.ptr, null, null, key.as_ptr(), iv.as_ptr(), encrypt) != 1
        {
            return None;
        }
        let mut out = vec![0; input.len() + 16];
        let (mut n, mut last) = (0, 0);
        if ossl::EVP_CipherUpdate(ctx.ptr, out.as_mut_ptr(), &mut n, input.as_ptr(), i32::try_from(input.len()).ok()?) != 1 {
            return None;
        }
        if let Some(tag) = tag {
            if ossl::EVP_CIPHER_CTX_ctrl(ctx.ptr, SET_TAG, 16, tag.as_ptr() as P) != 1 {
                return None;
            }
        }
        if ossl::EVP_CipherFinal_ex(ctx.ptr, out.as_mut_ptr().add(n as usize), &mut last) != 1 {
            return None;
        }
        out.truncate((n + last) as usize);
        if tag.is_none() {
            let mut tag = [0u8; 16];
            if ossl::EVP_CIPHER_CTX_ctrl(ctx.ptr, GET_TAG, 16, tag.as_mut_ptr() as P) != 1 {
                return None;
            }
            out.extend(tag);
        }
        Some(out)
    }
}

// --- C API ---

fn scheme_of(algorithm: CFRef) -> Option<Scheme> {
    algorithm::scheme(&cf::read_string(algorithm)?)
}

fn fail(error: *mut CFRef, code: i32, what: &str) -> CFRef {
    cf::set_error(error, code as i64, what);
    std::ptr::null()
}

/// `kSecAttrKeyType` as a string, which apps may pass as a CFNumber.
fn type_of(attributes: CFRef) -> Option<String> {
    let value = cf::get(attributes, "type");
    cf::read_string(value).or_else(|| cf::read_number(value).map(|n| n.to_string()))
}

fn secure_enclave(attributes: CFRef) -> bool {
    cf::read_string(cf::get(attributes, "tkid")).is_some()
}

pub extern "C" fn sec_key_get_type_id() -> usize {
    Kind::Key.type_id()
}

pub extern "C" fn sec_key_create_with_data(data: CFRef, attributes: CFRef, error: *mut CFRef) -> CFRef {
    let key_type = type_of(attributes);
    let class = cf::read_string(cf::get(attributes, "kcls"));
    let (Some(bytes), Some(key_type), Some(class)) = (cf::read_data(data), key_type, class) else {
        return fail(error, status::PARAM, "SecKeyCreateWithData needs data, kSecAttrKeyType and kSecAttrKeyClass");
    };
    if class != PUBLIC_CLASS && class != PRIVATE_CLASS {
        return fail(error, status::UNIMPLEMENTED, "only public and private keys are supported");
    }
    match Key::from_external(&bytes, &key_type, class == PRIVATE_CLASS) {
        Some(key) => key.object(),
        None => fail(error, status::DECODE, "the data is not a key of the stated type and class"),
    }
}

pub extern "C" fn sec_key_create_random_key(parameters: CFRef, error: *mut CFRef) -> CFRef {
    if secure_enclave(parameters) {
        return fail(error, status::UNIMPLEMENTED, "there is no Secure Enclave on this computer");
    }
    let key_type = type_of(parameters);
    let bits = cf::read_number(cf::get(parameters, "bsiz"));
    let (Some(key_type), Some(bits)) = (key_type, bits) else {
        return fail(error, status::PARAM, "SecKeyCreateRandomKey needs kSecAttrKeyType and kSecAttrKeySizeInBits");
    };
    let Some(key) = Key::generate(&key_type, bits) else {
        return fail(error, status::PARAM, "unsupported key type or size");
    };
    let object = key.object();
    let private_attributes = cf::get(parameters, "private");
    let permanent = cf::read_bool(cf::get(private_attributes, "perm")) || cf::read_bool(cf::get(parameters, "perm"));
    if permanent {
        let status = crate::item::store_key(object, parameters, private_attributes);
        if status != status::SUCCESS {
            cf::release(object);
            return fail(error, status, "the new key could not be saved in the keychain");
        }
    }
    object
}

pub extern "C" fn sec_key_generate_pair(parameters: CFRef, public: *mut CFRef, private: *mut CFRef) -> i32 {
    let key = sec_key_create_random_key(parameters, std::ptr::null_mut());
    if key.is_null() {
        return status::PARAM;
    }
    cf::give(public, sec_key_copy_public_key(key));
    cf::give(private, key);
    status::SUCCESS
}

pub extern "C" fn sec_key_copy_public_key(key: CFRef) -> CFRef {
    Key::load(key).and_then(|k| k.public()).map_or(std::ptr::null(), |k| k.object())
}

pub extern "C" fn sec_key_copy_external_representation(key: CFRef, error: *mut CFRef) -> CFRef {
    match Key::load(key).and_then(|k| k.external()) {
        Some(bytes) => cf::data(&bytes),
        None => fail(error, status::PARAM, "not a key"),
    }
}

pub extern "C" fn sec_key_get_block_size(key: CFRef) -> usize {
    match Key::load(key) {
        Some(k) if k.is_rsa() => k.size(),
        // For an EC key the block size is the size of a coordinate.
        Some(k) => (k.bits() as usize).div_ceil(8),
        None => 0,
    }
}

/// The attributes describing a key.
pub fn attributes(key: &Key) -> cf::Dict {
    let d = cf::Dict::new();
    d.put("class", cf::string("keys"))
        .put("type", cf::string(if key.is_rsa() { RSA } else { EC }))
        .put("kcls", cf::string(if key.private { PRIVATE_CLASS } else { PUBLIC_CLASS }))
        .put("bsiz", cf::number(key.bits()))
        .put("esiz", cf::number(key.bits()))
        .put("sign", cf::boolean(key.private))
        .put("decr", cf::boolean(key.private))
        .put("vrfy", cf::boolean(!key.private))
        .put("encr", cf::boolean(!key.private))
        .put("drve", cf::boolean(key.private && !key.is_rsa()))
        .put("perm", cf::boolean(false));
    if let Some(hash) = key.label_hash() {
        d.put("klbl", cf::data(&hash));
    }
    d
}

pub extern "C" fn sec_key_copy_attributes(key: CFRef) -> CFRef {
    Key::load(key).map_or(std::ptr::null(), |k| attributes(&k).0)
}

pub extern "C" fn sec_key_create_signature(key: CFRef, algorithm: CFRef, data: CFRef, error: *mut CFRef) -> CFRef {
    let (Some(key), Some(scheme), Some(data)) = (Key::load(key), scheme_of(algorithm), cf::read_data(data)) else {
        return fail(error, status::PARAM, "SecKeyCreateSignature needs a key, a signature algorithm and data");
    };
    match key.sign(scheme, &data) {
        Some(signature) => cf::data(&signature),
        None => fail(error, status::PARAM, "this key cannot sign that data with that algorithm"),
    }
}

pub extern "C" fn sec_key_verify_signature(key: CFRef, algorithm: CFRef, data: CFRef, signature: CFRef, error: *mut CFRef) -> u8 {
    let (Some(key), Some(scheme), Some(data), Some(signature)) =
        (Key::load(key), scheme_of(algorithm), cf::read_data(data), cf::read_data(signature))
    else {
        cf::set_error(error, status::PARAM as i64, "SecKeyVerifySignature");
        return 0;
    };
    if key.verify(scheme, &data, &signature) {
        return 1;
    }
    cf::set_error(error, status::VERIFY_FAILED as i64, "the signature does not match");
    0
}

fn crypt(key: CFRef, algorithm: CFRef, data: CFRef, error: *mut CFRef, encrypt: bool) -> CFRef {
    let (Some(key), Some(scheme), Some(data)) = (Key::load(key), scheme_of(algorithm), cf::read_data(data)) else {
        return fail(error, status::PARAM, "a key, an encryption algorithm and data are needed");
    };
    let out = if encrypt { key.encrypt(scheme, &data) } else { key.decrypt(scheme, &data) };
    match out {
        Some(out) => cf::data(&out),
        None if encrypt => fail(error, status::PARAM, "this key cannot encrypt that data with that algorithm"),
        None => fail(error, status::DECODE, "the data could not be decrypted"),
    }
}

pub extern "C" fn sec_key_create_encrypted_data(key: CFRef, algorithm: CFRef, data: CFRef, error: *mut CFRef) -> CFRef {
    crypt(key, algorithm, data, error, true)
}

pub extern "C" fn sec_key_create_decrypted_data(key: CFRef, algorithm: CFRef, data: CFRef, error: *mut CFRef) -> CFRef {
    crypt(key, algorithm, data, error, false)
}

pub extern "C" fn sec_key_copy_key_exchange_result(private: CFRef, algorithm: CFRef, public: CFRef, parameters: CFRef, error: *mut CFRef) -> CFRef {
    let (Some(private), Some(Scheme::Ecdh { kdf }), Some(public)) = (Key::load(private), scheme_of(algorithm), Key::load(public)) else {
        return fail(error, status::PARAM, "SecKeyCopyKeyExchangeResult needs two EC keys and an exchange algorithm");
    };
    let Some(secret) = private.exchange(&public) else {
        return fail(error, status::PARAM, "those keys cannot be exchanged");
    };
    let Some(hash) = kdf else { return cf::data(&secret) };
    let size = cf::read_number(cf::get(parameters, "requestedSize")).filter(|&n| (1..=1 << 20).contains(&n));
    let Some(size) = size else {
        return fail(error, status::PARAM, "the requested size is missing");
    };
    let info = cf::read_data(cf::get(parameters, "sharedInfo")).unwrap_or_default();
    cf::data(&x963_kdf(hash, &secret, &info, size as usize))
}

/// Operations: 0 sign, 1 verify, 2 encrypt, 3 decrypt, 4 key exchange.
pub extern "C" fn sec_key_is_algorithm_supported(key: CFRef, operation: isize, algorithm: CFRef) -> u8 {
    let (Some(key), Some(scheme)) = (Key::load(key), scheme_of(algorithm)) else { return 0 };
    let (rsa, allowed): (bool, &[isize]) = match scheme {
        Scheme::RsaSignRaw | Scheme::RsaSignPkcs1 { .. } | Scheme::RsaSignPss { .. } => (true, &[0, 1]),
        Scheme::EcdsaSign { .. } => (false, &[0, 1]),
        Scheme::RsaEncryptRaw | Scheme::RsaEncryptPkcs1 | Scheme::RsaEncryptOaep(_) => (true, &[2, 3]),
        Scheme::Ecies { .. } => (false, &[2, 3]),
        Scheme::Ecdh { .. } => (false, &[4]),
    };
    // Signing, decrypting and exchanging take the private key; the others the public one.
    let needs_private = matches!(operation, 0 | 3 | 4);
    u8::from(rsa == key.is_rsa() && allowed.contains(&operation) && needs_private == key.private)
}
