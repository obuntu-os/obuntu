//! SecKey: RSA and EC sign, verify, RSA PKCS#1/OAEP encrypt/decrypt, and
//! ECIES (ECDH + ANSI X9.63 KDF + AES-GCM) encrypt/decrypt through libcrypto.

use super::ossl::*;
use super::{set_error, DECODE, OK, PARAM, UNIMPL};
use crate::frameworks::corefoundation::cf::sec_bridge as cf;
use crate::frameworks::corefoundation::cf::external::{self, ExtObj, VTable, TID_SEC_KEY};
use crate::frameworks::corefoundation::cf::CFTypeRef;

pub struct Key {
    pub pkey: P,
    pub private: bool,
}
unsafe impl Send for Key {}
unsafe impl Sync for Key {}
impl Drop for Key {
    fn drop(&mut self) {
        if !self.pkey.is_null() {
            unsafe { EVP_PKEY_free(self.pkey) };
            self.pkey = std::ptr::null_mut();
        }
    }
}

static VT: VTable = VTable { drop_fn: drop_key, describe: describe_key };
unsafe fn drop_key(p: CFTypeRef) {
    drop(Box::from_raw(p as *mut ExtObj<Key>));
}
fn describe_key(p: CFTypeRef) -> String {
    match external::borrow::<Key>(p, TID_SEC_KEY) {
        Some(k) => format!("<SecKey {} {}-bit>", if k.private { "private" } else { "public" }, unsafe { EVP_PKEY_get_bits(k.pkey) }),
        None => "<SecKey>".into(),
    }
}
pub fn wrap(key: Key) -> CFTypeRef {
    external::alloc(TID_SEC_KEY, &VT, key)
}
pub fn get(p: CFTypeRef) -> Option<&'static Key> {
    external::borrow(p, TID_SEC_KEY)
}
fn is_rsa(k: &Key) -> bool {
    unsafe { EVP_PKEY_get_base_id(k.pkey) == NID_RSA }
}
fn md_of(alg: &str) -> P {
    unsafe {
        if alg.contains("SHA512") {
            EVP_sha512()
        } else if alg.contains("SHA384") {
            EVP_sha384()
        } else if alg.contains("SHA1") {
            EVP_sha1()
        } else {
            EVP_sha256()
        }
    }
}
fn curve_for_bits(bits: i32) -> i32 {
    if bits > 384 { NID_P521 } else if bits > 256 { NID_P384 } else { NID_P256 }
}

fn adopt_rsa(rsa: P, private: bool) -> Option<Key> {
    if rsa.is_null() {
        return None;
    }
    let pkey = unsafe { EVP_PKEY_new() };
    if pkey.is_null() || unsafe { EVP_PKEY_set1_RSA(pkey, rsa) } != 1 {
        unsafe { RSA_free(rsa) };
        if !pkey.is_null() {
            unsafe { EVP_PKEY_free(pkey) };
        }
        return None;
    }
    unsafe { RSA_free(rsa) };
    Some(Key { pkey, private })
}

fn load_ec_public(bytes: &[u8], bits: i32) -> Option<Key> {
    let nid = if bytes.len() >= 2 && bytes[0] == 0x04 {
        curve_for_bits(((bytes.len() - 1) / 2 * 8) as i32)
    } else {
        curve_for_bits(bits)
    };
    let ec = unsafe { EC_KEY_new_by_curve_name(nid) };
    if ec.is_null() {
        return None;
    }
    let group = unsafe { EC_KEY_get0_group(ec) };
    let pt = unsafe { EC_POINT_new(group) };
    let ok = unsafe { EC_POINT_oct2point(group, pt, bytes.as_ptr(), bytes.len(), std::ptr::null_mut()) } == 1
        && unsafe { EC_KEY_set_public_key(ec, pt) } == 1;
    unsafe { EC_POINT_free(pt) };
    if !ok {
        unsafe { EC_KEY_free(ec) };
        return None;
    }
    let pkey = unsafe { EVP_PKEY_new() };
    if pkey.is_null() || unsafe { EVP_PKEY_set1_EC_KEY(pkey, ec) } != 1 {
        unsafe {
            EC_KEY_free(ec);
            if !pkey.is_null() {
                EVP_PKEY_free(pkey);
            }
        }
        return None;
    }
    unsafe { EC_KEY_free(ec) };
    Some(Key { pkey, private: false })
}

fn load_ec_private(bytes: &[u8], bits: i32) -> Option<Key> {
    let nid = curve_for_bits(if bits > 0 { bits } else { (bytes.len() * 8) as i32 });
    let ec = unsafe { EC_KEY_new_by_curve_name(nid) };
    if ec.is_null() {
        return None;
    }
    let bn = unsafe { BN_bin2bn(bytes.as_ptr(), bytes.len() as i32, std::ptr::null_mut()) };
    let group = unsafe { EC_KEY_get0_group(ec) };
    let pt = unsafe { EC_POINT_new(group) };
    let ok = !bn.is_null()
        && unsafe { EC_POINT_mul(group, pt, bn, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) } == 1
        && unsafe { EC_KEY_set_private_key(ec, bn) } == 1
        && unsafe { EC_KEY_set_public_key(ec, pt) } == 1;
    unsafe {
        EC_POINT_free(pt);
        if !bn.is_null() {
            BN_free(bn);
        }
    }
    if !ok {
        unsafe { EC_KEY_free(ec) };
        return None;
    }
    let pkey = unsafe { EVP_PKEY_new() };
    if pkey.is_null() || unsafe { EVP_PKEY_set1_EC_KEY(pkey, ec) } != 1 {
        unsafe {
            EC_KEY_free(ec);
            if !pkey.is_null() {
                EVP_PKEY_free(pkey);
            }
        }
        return None;
    }
    unsafe { EC_KEY_free(ec) };
    Some(Key { pkey, private: true })
}

pub fn from_parts(bytes: &[u8], type_s: &str, class_s: &str, bits: i32) -> Option<Key> {
    let ec = type_s == "73" || type_s.contains("EC");
    let private = class_s == "1" || class_s == "private";
    let public = class_s == "0" || class_s == "public";
    if ec || (!private && !public && bytes.first() == Some(&0x04) && bytes.len() > 32) {
        if private {
            return load_ec_private(bytes, bits);
        }
        if let Some(k) = load_ec_public(bytes, bits) {
            return Some(k);
        }
    }
    if !public {
        if let Some(k) = adopt_rsa(d2i(d2i_RSAPrivateKey, bytes), true) {
            return Some(k);
        }
        if let Some(k) = adopt_rsa(d2i(d2i_AutoPrivateKey, bytes), true) {
            return Some(k);
        }
        if private {
            if let Some(k) = load_ec_private(bytes, bits) {
                return Some(k);
            }
        }
    }
    if let Some(k) = adopt_rsa(d2i(d2i_RSAPublicKey, bytes), false) {
        return Some(k);
    }
    let spki = d2i(d2i_PUBKEY, bytes);
    if !spki.is_null() {
        return Some(Key { pkey: spki, private: false });
    }
    load_ec_public(bytes, bits)
}

pub fn public_copy(key: &Key) -> Option<Key> {
    let der = der_out(i2d_PUBKEY, key.pkey)?;
    let pkey = d2i(d2i_PUBKEY, &der);
    if pkey.is_null() {
        None
    } else {
        Some(Key { pkey, private: false })
    }
}

pub fn external_bytes(key: &Key) -> Option<Vec<u8>> {
    if is_rsa(key) {
        let rsa = unsafe { EVP_PKEY_get1_RSA(key.pkey) };
        if rsa.is_null() {
            return None;
        }
        let der = if key.private { der_out(i2d_RSAPrivateKey, rsa) } else { der_out(i2d_RSAPublicKey, rsa) };
        unsafe { RSA_free(rsa) };
        return der;
    }
    let ec = unsafe { EVP_PKEY_get0_EC_KEY(key.pkey) };
    if ec.is_null() {
        return None;
    }
    let group = unsafe { EC_KEY_get0_group(ec) };
    if key.private {
        let bn = unsafe { EC_KEY_get0_private_key(ec) };
        if bn.is_null() {
            return None;
        }
        let n = ((unsafe { EC_GROUP_get_degree(group) } + 7) / 8).max(0) as usize;
        let mut raw = vec![0u8; n.max(8)];
        let got = unsafe { BN_bn2bin(bn, raw.as_mut_ptr()) };
        if got <= 0 {
            return None;
        }
        let mut out = vec![0u8; n];
        let got = got as usize;
        if got <= n {
            out[n - got..].copy_from_slice(&raw[..got]);
        }
        return Some(out);
    }
    let pt = unsafe { EC_KEY_get0_public_key(ec) };
    if pt.is_null() {
        return None;
    }
    let n = unsafe { EC_POINT_point2oct(group, pt, POINT_UNCOMPRESSED, std::ptr::null_mut(), 0, std::ptr::null_mut()) };
    if n == 0 {
        return None;
    }
    let mut buf = vec![0u8; n];
    unsafe { EC_POINT_point2oct(group, pt, POINT_UNCOMPRESSED, buf.as_mut_ptr(), n, std::ptr::null_mut()) };
    Some(buf)
}

enum Dir {
    Sign,
    Encrypt,
    Decrypt,
}

fn pkey_op(key: &Key, dir: Dir, pad: i32, md: P, data: &[u8]) -> Option<Vec<u8>> {
    let ctx = unsafe { EVP_PKEY_CTX_new(key.pkey, std::ptr::null_mut()) };
    let init = match dir {
        Dir::Sign => EVP_PKEY_sign_init,
        Dir::Encrypt => EVP_PKEY_encrypt_init,
        Dir::Decrypt => EVP_PKEY_decrypt_init,
    };
    if ctx.is_null() || unsafe { init(ctx) } != 1 {
        unsafe { EVP_PKEY_CTX_free(ctx) };
        return None;
    }
    if pad != 0 && unsafe { EVP_PKEY_CTX_set_rsa_padding(ctx, pad) } != 1 {
        unsafe { EVP_PKEY_CTX_free(ctx) };
        return None;
    }
    if !md.is_null() {
        let _ = unsafe { EVP_PKEY_CTX_set_signature_md(ctx, md) };
        if pad == PAD_OAEP {
            let _ = unsafe { EVP_PKEY_CTX_set_rsa_oaep_md(ctx, md) };
        }
    }
    let mut len = unsafe { EVP_PKEY_get_size(key.pkey) }.max(0) as usize + 64;
    let mut buf = vec![0u8; len.max(32)];
    let rc = unsafe {
        match dir {
            Dir::Decrypt => EVP_PKEY_decrypt(ctx, buf.as_mut_ptr(), &mut len, data.as_ptr(), data.len()),
            Dir::Encrypt => EVP_PKEY_encrypt(ctx, buf.as_mut_ptr(), &mut len, data.as_ptr(), data.len()),
            Dir::Sign => EVP_PKEY_sign(ctx, buf.as_mut_ptr(), &mut len, data.as_ptr(), data.len()),
        }
    };
    unsafe { EVP_PKEY_CTX_free(ctx) };
    if rc != 1 {
        return None;
    }
    buf.truncate(len);
    Some(buf)
}

fn sign_message(key: &Key, md: P, data: &[u8]) -> Option<Vec<u8>> {
    let ctx = unsafe { EVP_MD_CTX_new() };
    if ctx.is_null() || unsafe { EVP_DigestSignInit(ctx, std::ptr::null_mut(), md, std::ptr::null_mut(), key.pkey) } != 1 {
        unsafe { EVP_MD_CTX_free(ctx) };
        return None;
    }
    let mut len = unsafe { EVP_PKEY_get_size(key.pkey) }.max(64) as usize + 32;
    let mut buf = vec![0u8; len];
    let rc = unsafe { EVP_DigestSign(ctx, buf.as_mut_ptr(), &mut len, data.as_ptr(), data.len()) };
    unsafe { EVP_MD_CTX_free(ctx) };
    if rc != 1 {
        return None;
    }
    buf.truncate(len);
    Some(buf)
}

fn verify_message(key: &Key, md: P, data: &[u8], sig: &[u8]) -> bool {
    let ctx = unsafe { EVP_MD_CTX_new() };
    if ctx.is_null() || unsafe { EVP_DigestVerifyInit(ctx, std::ptr::null_mut(), md, std::ptr::null_mut(), key.pkey) } != 1 {
        unsafe { EVP_MD_CTX_free(ctx) };
        return false;
    }
    let rc = unsafe { EVP_DigestVerify(ctx, sig.as_ptr(), sig.len(), data.as_ptr(), data.len()) };
    unsafe { EVP_MD_CTX_free(ctx) };
    rc == 1
}

fn verify_digest(key: &Key, pad: i32, md: P, digest: &[u8], sig: &[u8]) -> bool {
    let ctx = unsafe { EVP_PKEY_CTX_new(key.pkey, std::ptr::null_mut()) };
    if ctx.is_null() || unsafe { EVP_PKEY_verify_init(ctx) } != 1 {
        unsafe { EVP_PKEY_CTX_free(ctx) };
        return false;
    }
    if pad != 0 {
        let _ = unsafe { EVP_PKEY_CTX_set_rsa_padding(ctx, pad) };
    }
    if !md.is_null() {
        let _ = unsafe { EVP_PKEY_CTX_set_signature_md(ctx, md) };
    }
    let rc = unsafe { EVP_PKEY_verify(ctx, sig.as_ptr(), sig.len(), digest.as_ptr(), digest.len()) };
    unsafe { EVP_PKEY_CTX_free(ctx) };
    rc == 1
}

pub fn sign(key: &Key, alg: &str, data: &[u8]) -> Option<Vec<u8>> {
    if !key.private {
        return None;
    }
    let md = md_of(alg);
    if alg.contains("PSS") {
        return pkey_op(key, Dir::Sign, PAD_PSS, md, data);
    }
    if alg.contains("Raw") {
        let mut block = vec![0u8; unsafe { EVP_PKEY_get_size(key.pkey) }.max(0) as usize];
        if data.len() > block.len() || block.is_empty() {
            return None;
        }
        let start = block.len() - data.len();
        block[start..].copy_from_slice(data);
        return pkey_op(key, Dir::Sign, PAD_NONE, std::ptr::null_mut(), &block);
    }
    if alg.contains("Digest") {
        let pad = if is_rsa(key) { PAD_PKCS1 } else { 0 };
        return pkey_op(key, Dir::Sign, pad, md, data);
    }
    sign_message(key, md, data)
}

pub fn verify(key: &Key, alg: &str, data: &[u8], sig: &[u8]) -> bool {
    let md = md_of(alg);
    if alg.contains("PSS") {
        return verify_digest(key, PAD_PSS, md, data, sig);
    }
    if alg.contains("Digest") || alg.contains("Raw") {
        let pad = if alg.contains("Raw") { PAD_NONE } else if is_rsa(key) { PAD_PKCS1 } else { 0 };
        return verify_digest(key, pad, md, data, sig);
    }
    verify_message(key, md, data, sig)
}

fn is_ecies_alg(alg: &str) -> bool {
    alg.to_ascii_lowercase().contains("ecies")
}

fn ecies_hash(alg: &str) -> (P, usize) {
    let u = alg.to_ascii_uppercase();
    unsafe {
        if u.contains("SHA512") {
            (EVP_sha512(), 64)
        } else if u.contains("SHA384") {
            (EVP_sha384(), 48)
        } else if u.contains("SHA224") {
            (EVP_sha224(), 28)
        } else if u.contains("SHA1") {
            (EVP_sha1(), 20)
        } else {
            (EVP_sha256(), 32)
        }
    }
}

fn x963_kdf(md: P, md_len: usize, secret: &[u8], shared_info: &[u8], out_len: usize) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(out_len + md_len);
    let mut counter = 1u32;
    while out.len() < out_len {
        let ctx = unsafe { EVP_MD_CTX_new() };
        if ctx.is_null() {
            return None;
        }
        let c_bytes = counter.to_be_bytes();
        let mut block = [0u8; 64];
        let mut got = 0u32;
        let ok = unsafe {
            EVP_DigestInit_ex(ctx, md, std::ptr::null_mut()) == 1
                && EVP_DigestUpdate(ctx, secret.as_ptr(), secret.len()) == 1
                && EVP_DigestUpdate(ctx, c_bytes.as_ptr(), 4) == 1
                && EVP_DigestUpdate(ctx, shared_info.as_ptr(), shared_info.len()) == 1
                && EVP_DigestFinal_ex(ctx, block.as_mut_ptr(), &mut got) == 1
        };
        unsafe { EVP_MD_CTX_free(ctx) };
        if !ok || got as usize != md_len {
            return None;
        }
        out.extend_from_slice(&block[..md_len]);
        counter = counter.checked_add(1)?;
    }
    out.truncate(out_len);
    Some(out)
}

fn ecdh_shared_secret(priv_pkey: P, peer_pub_pkey: P) -> Option<Vec<u8>> {
    let ctx = unsafe { EVP_PKEY_CTX_new(priv_pkey, std::ptr::null_mut()) };
    if ctx.is_null() {
        return None;
    }
    let mut zlen = 0usize;
    if unsafe { EVP_PKEY_derive_init(ctx) } != 1
        || unsafe { EVP_PKEY_derive_set_peer(ctx, peer_pub_pkey) } != 1
        || unsafe { EVP_PKEY_derive(ctx, std::ptr::null_mut(), &mut zlen) } != 1
        || zlen == 0
    {
        unsafe { EVP_PKEY_CTX_free(ctx) };
        return None;
    }
    let mut z = vec![0u8; zlen];
    let rc = unsafe { EVP_PKEY_derive(ctx, z.as_mut_ptr(), &mut zlen) };
    unsafe { EVP_PKEY_CTX_free(ctx) };
    if rc != 1 {
        return None;
    }
    z.truncate(zlen);
    Some(z)
}

const GCM_CTRL_SET_IVLEN: i32 = 0x9;
const GCM_CTRL_GET_TAG: i32 = 0x10;
const GCM_CTRL_SET_TAG: i32 = 0x11;

fn aes_gcm_seal(aes_key: &[u8], iv: &[u8], pt: &[u8]) -> Option<(Vec<u8>, [u8; 16])> {
    let cipher = unsafe { if aes_key.len() == 32 { EVP_aes_256_gcm() } else { EVP_aes_128_gcm() } };
    let ctx = unsafe { EVP_CIPHER_CTX_new() };
    if ctx.is_null() {
        return None;
    }
    let mut ct = vec![0u8; pt.len() + 16];
    let mut outl = 0i32;
    let mut finl = 0i32;
    let mut tag = [0u8; 16];
    let ok = unsafe {
        EVP_EncryptInit_ex(ctx, cipher, std::ptr::null_mut(), std::ptr::null(), std::ptr::null()) == 1
            && EVP_CIPHER_CTX_ctrl(ctx, GCM_CTRL_SET_IVLEN, iv.len() as i32, std::ptr::null_mut()) == 1
            && EVP_EncryptInit_ex(ctx, std::ptr::null_mut(), std::ptr::null_mut(), aes_key.as_ptr(), iv.as_ptr()) == 1
            && EVP_EncryptUpdate(ctx, ct.as_mut_ptr(), &mut outl, pt.as_ptr(), pt.len() as i32) == 1
            && EVP_EncryptFinal_ex(ctx, ct.as_mut_ptr().add(outl as usize), &mut finl) == 1
            && EVP_CIPHER_CTX_ctrl(ctx, GCM_CTRL_GET_TAG, 16, tag.as_mut_ptr() as *mut std::ffi::c_void) == 1
    };
    unsafe { EVP_CIPHER_CTX_free(ctx) };
    if !ok {
        return None;
    }
    ct.truncate((outl + finl) as usize);
    Some((ct, tag))
}

fn aes_gcm_open(aes_key: &[u8], iv: &[u8], ct: &[u8], tag: &[u8; 16]) -> Option<Vec<u8>> {
    let cipher = unsafe { if aes_key.len() == 32 { EVP_aes_256_gcm() } else { EVP_aes_128_gcm() } };
    let ctx = unsafe { EVP_CIPHER_CTX_new() };
    if ctx.is_null() {
        return None;
    }
    let mut pt = vec![0u8; ct.len() + 16];
    let mut outl = 0i32;
    let mut finl = 0i32;
    let mut tag_buf = *tag;
    let ok = unsafe {
        EVP_DecryptInit_ex(ctx, cipher, std::ptr::null_mut(), std::ptr::null(), std::ptr::null()) == 1
            && EVP_CIPHER_CTX_ctrl(ctx, GCM_CTRL_SET_IVLEN, iv.len() as i32, std::ptr::null_mut()) == 1
            && EVP_DecryptInit_ex(ctx, std::ptr::null_mut(), std::ptr::null_mut(), aes_key.as_ptr(), iv.as_ptr()) == 1
            && EVP_DecryptUpdate(ctx, pt.as_mut_ptr(), &mut outl, ct.as_ptr(), ct.len() as i32) == 1
            && EVP_CIPHER_CTX_ctrl(ctx, GCM_CTRL_SET_TAG, 16, tag_buf.as_mut_ptr() as *mut std::ffi::c_void) == 1
            && EVP_DecryptFinal_ex(ctx, pt.as_mut_ptr().add(outl as usize), &mut finl) == 1
    };
    unsafe { EVP_CIPHER_CTX_free(ctx) };
    if !ok {
        return None;
    }
    pt.truncate((outl + finl) as usize);
    Some(pt)
}

fn ecies_encrypt(key: &Key, alg: &str, pt: &[u8]) -> Option<Vec<u8>> {
    if is_rsa(key) {
        return None;
    }
    let bits = unsafe { EVP_PKEY_get_bits(key.pkey) };
    if bits <= 0 {
        return None;
    }
    let peer_holder = if key.private { Some(public_copy(key)?) } else { None };
    let peer_pkey = peer_holder.as_ref().map(|k| k.pkey).unwrap_or(key.pkey);
    let eph = generate("73", bits)?;
    let eph_pub = public_copy(&eph)?;
    let eph_oct = external_bytes(&eph_pub)?;
    let secret = ecdh_shared_secret(eph.pkey, peer_pkey)?;
    let key_len = if bits > 256 { 32 } else { 16 };
    let var_iv = alg.to_ascii_lowercase().contains("variableiv");
    let (md, md_len) = ecies_hash(alg);
    let km = x963_kdf(md, md_len, &secret, &eph_oct, key_len + if var_iv { 16 } else { 0 })?;
    let zero_iv = [0u8; 16];
    let iv = if var_iv { &km[key_len..key_len + 16] } else { &zero_iv[..] };
    let (ct, tag) = aes_gcm_seal(&km[..key_len], iv, pt)?;
    let mut out = Vec::with_capacity(eph_oct.len() + ct.len() + 16);
    out.extend_from_slice(&eph_oct);
    out.extend_from_slice(&ct);
    out.extend_from_slice(&tag);
    Some(out)
}

fn ecies_decrypt(key: &Key, alg: &str, data: &[u8]) -> Option<Vec<u8>> {
    if !key.private || is_rsa(key) {
        return None;
    }
    let bits = unsafe { EVP_PKEY_get_bits(key.pkey) };
    if bits <= 0 {
        return None;
    }
    let coord_len = ((bits + 7) / 8) as usize;
    let pub_len = 1 + 2 * coord_len;
    if data.len() < pub_len + 16 || data[0] != 0x04 {
        return None;
    }
    let eph_oct = &data[..pub_len];
    let ct = &data[pub_len..data.len() - 16];
    let tag: &[u8; 16] = data[data.len() - 16..].try_into().ok()?;
    let eph_pub = load_ec_public(eph_oct, bits)?;
    let secret = ecdh_shared_secret(key.pkey, eph_pub.pkey)?;
    let key_len = if bits > 256 { 32 } else { 16 };
    let var_iv = alg.to_ascii_lowercase().contains("variableiv");
    let (md, md_len) = ecies_hash(alg);
    let km = x963_kdf(md, md_len, &secret, eph_oct, key_len + if var_iv { 16 } else { 0 })?;
    let zero_iv = [0u8; 16];
    let iv = if var_iv { &km[key_len..key_len + 16] } else { &zero_iv[..] };
    aes_gcm_open(&km[..key_len], iv, ct, tag)
}

pub fn encrypt(key: &Key, alg: &str, data: &[u8]) -> Option<Vec<u8>> {
    if is_ecies_alg(alg) {
        return ecies_encrypt(key, alg, data);
    }
    let (pad, md) = if alg.contains("OAEPSHA1") {
        (PAD_OAEP, unsafe { EVP_sha1() })
    } else if alg.contains("OAEP") {
        (PAD_OAEP, md_of(alg))
    } else if alg.contains("Raw") {
        (PAD_NONE, std::ptr::null_mut())
    } else {
        (PAD_PKCS1, std::ptr::null_mut())
    };
    pkey_op(key, Dir::Encrypt, pad, md, data)
}
pub fn decrypt(key: &Key, alg: &str, data: &[u8]) -> Option<Vec<u8>> {
    if !key.private {
        return None;
    }
    if is_ecies_alg(alg) {
        return ecies_decrypt(key, alg, data);
    }
    let (pad, md) = if alg.contains("OAEPSHA1") {
        (PAD_OAEP, unsafe { EVP_sha1() })
    } else if alg.contains("OAEP") {
        (PAD_OAEP, md_of(alg))
    } else if alg.contains("Raw") {
        (PAD_NONE, std::ptr::null_mut())
    } else {
        (PAD_PKCS1, std::ptr::null_mut())
    };
    pkey_op(key, Dir::Decrypt, pad, md, data)
}

fn attr_str(d: CFTypeRef, key: &str) -> String {
    let k = cf::str_new(key);
    let v = cf::dict_get(d, k);
    let s = cf::str_get(v).unwrap_or_default();
    cf::drop_cf(k);
    s
}
fn attr_i64(d: CFTypeRef, key: &str) -> i32 {
    let k = cf::str_new(key);
    let v = cf::dict_get(d, k);
    let n = cf::as_i64(v).unwrap_or(0) as i32;
    cf::drop_cf(k);
    n
}

fn generate(type_s: &str, bits: i32) -> Option<Key> {
    let bits = if bits <= 0 { if type_s == "73" { 256 } else { 2048 } } else { bits };
    let ctx = if type_s == "73" {
        let c = unsafe { EVP_PKEY_CTX_new_id(NID_EC, std::ptr::null_mut()) };
        if c.is_null() || unsafe { EVP_PKEY_keygen_init(c) } != 1 || unsafe { EVP_PKEY_CTX_set_ec_paramgen_curve_nid(c, curve_for_bits(bits)) } != 1 {
            unsafe { EVP_PKEY_CTX_free(c) };
            return None;
        }
        c
    } else {
        let c = unsafe { EVP_PKEY_CTX_new_id(NID_RSA, std::ptr::null_mut()) };
        if c.is_null() || unsafe { EVP_PKEY_keygen_init(c) } != 1 || unsafe { EVP_PKEY_CTX_set_rsa_keygen_bits(c, bits) } != 1 {
            unsafe { EVP_PKEY_CTX_free(c) };
            return None;
        }
        c
    };
    let mut pkey: P = std::ptr::null_mut();
    let rc = unsafe { EVP_PKEY_keygen(ctx, &mut pkey) };
    unsafe { EVP_PKEY_CTX_free(ctx) };
    if rc != 1 || pkey.is_null() {
        return None;
    }
    Some(Key { pkey, private: true })
}

unsafe extern "C" fn sec_key_get_type_id() -> usize {
    TID_SEC_KEY as usize
}
unsafe extern "C" fn sec_key_create_with_data(data: CFTypeRef, attrs: CFTypeRef, err: *mut CFTypeRef) -> CFTypeRef {
    let Some(bytes) = cf::data_get(data) else {
        set_error(err, PARAM as i64, "SecKeyCreateWithData expects CFData");
        return std::ptr::null();
    };
    let type_s = attr_str(attrs, "type");
    let class_s = attr_str(attrs, "kcls");
    let bits = attr_i64(attrs, "bsiz");
    match from_parts(&bytes, &type_s, &class_s, bits) {
        Some(k) => wrap(k),
        None => {
            set_error(err, DECODE as i64, "key data was not RSA PKCS#1/SPKI or an EC point/scalar");
            std::ptr::null()
        }
    }
}
unsafe extern "C" fn sec_key_create_random(params: CFTypeRef, err: *mut CFTypeRef) -> CFTypeRef {
    let type_s = attr_str(params, "type");
    let bits = attr_i64(params, "bsiz");
    match generate(&type_s, bits) {
        Some(k) => wrap(k),
        None => {
            set_error(err, UNIMPL as i64, "SecKeyCreateRandomKey failed");
            std::ptr::null()
        }
    }
}
unsafe extern "C" fn sec_key_copy_public(key: CFTypeRef) -> CFTypeRef {
    get(key).and_then(public_copy).map(wrap).unwrap_or(std::ptr::null())
}
unsafe extern "C" fn sec_key_copy_external(key: CFTypeRef, err: *mut CFTypeRef) -> CFTypeRef {
    match get(key).and_then(external_bytes) {
        Some(b) => cf::data_new(&b),
        None => {
            set_error(err, PARAM as i64, "SecKeyCopyExternalRepresentation");
            std::ptr::null()
        }
    }
}
unsafe extern "C" fn sec_key_create_signature(key: CFTypeRef, alg: CFTypeRef, data: CFTypeRef, err: *mut CFTypeRef) -> CFTypeRef {
    let Some(k) = get(key) else {
        set_error(err, PARAM as i64, "SecKeyCreateSignature");
        return std::ptr::null();
    };
    let alg_s = cf::str_get(alg).unwrap_or_default();
    if is_ecies_alg(&alg_s) || alg_s.to_ascii_lowercase().contains("encryption") {
        set_error(err, PARAM as i64, "SecKeyCreateSignature requires a signature algorithm");
        return std::ptr::null();
    }
    let Some(bytes) = cf::data_get(data) else {
        set_error(err, PARAM as i64, "dataToSign");
        return std::ptr::null();
    };
    match sign(k, &alg_s, &bytes) {
        Some(sig) => cf::data_new(&sig),
        None => {
            set_error(err, DECODE as i64, "signature failed");
            std::ptr::null()
        }
    }
}
unsafe extern "C" fn sec_key_verify_signature(key: CFTypeRef, alg: CFTypeRef, data: CFTypeRef, sig: CFTypeRef, err: *mut CFTypeRef) -> u8 {
    let (Some(k), Some(bytes), Some(sb)) = (get(key), cf::data_get(data), cf::data_get(sig)) else {
        set_error(err, PARAM as i64, "SecKeyVerifySignature");
        return 0;
    };
    u8::from(verify(k, &cf::str_get(alg).unwrap_or_default(), &bytes, &sb))
}
unsafe extern "C" fn sec_key_create_encrypted(key: CFTypeRef, alg: CFTypeRef, data: CFTypeRef, err: *mut CFTypeRef) -> CFTypeRef {
    let Some(k) = get(key) else {
        set_error(err, PARAM as i64, "SecKeyCreateEncryptedData");
        return std::ptr::null();
    };
    let alg_s = cf::str_get(alg).unwrap_or_default();
    let Some(bytes) = cf::data_get(data) else {
        set_error(err, PARAM as i64, "plaintext");
        return std::ptr::null();
    };
    match encrypt(k, &alg_s, &bytes) {
        Some(out) => cf::data_new(&out),
        None => {
            set_error(err, DECODE as i64, "encrypt failed");
            std::ptr::null()
        }
    }
}
unsafe extern "C" fn sec_key_create_decrypted(key: CFTypeRef, alg: CFTypeRef, data: CFTypeRef, err: *mut CFTypeRef) -> CFTypeRef {
    let Some(k) = get(key) else {
        set_error(err, PARAM as i64, "SecKeyCreateDecryptedData");
        return std::ptr::null();
    };
    let Some(bytes) = cf::data_get(data) else {
        set_error(err, PARAM as i64, "ciphertext");
        return std::ptr::null();
    };
    match decrypt(k, &cf::str_get(alg).unwrap_or_default(), &bytes) {
        Some(out) => cf::data_new(&out),
        None => {
            set_error(err, DECODE as i64, "decrypt failed");
            std::ptr::null()
        }
    }
}
unsafe extern "C" fn sec_key_get_block_size(key: CFTypeRef) -> usize {
    get(key).map(|k| unsafe { EVP_PKEY_get_size(k.pkey).max(0) as usize }).unwrap_or(0)
}
unsafe extern "C" fn sec_key_is_algorithm_supported(key: CFTypeRef, op: i64, alg: CFTypeRef) -> u8 {
    let Some(k) = get(key) else { return 0 };
    let alg_s = cf::str_get(alg).unwrap_or_default();
    let rsa = is_rsa(k);
    if is_ecies_alg(&alg_s) {
        if rsa {
            return 0;
        }
        return u8::from(match op {
            2 => true,
            3 => k.private,
            _ => false,
        });
    }
    let ec_alg = alg_s.to_ascii_uppercase().contains("ECDSA") || alg_s.to_ascii_uppercase().contains("X962");
    let rsa_alg = alg_s.to_ascii_uppercase().contains("RSA");
    if (rsa && !rsa_alg) || (!rsa && !ec_alg && !rsa_alg) {
        return 0;
    }
    let ok = match op {
        0 | 3 => k.private,
        1 | 2 => true,
        _ => false,
    };
    u8::from(ok && (rsa || op <= 1))
}
unsafe extern "C" fn sec_key_copy_attributes(key: CFTypeRef) -> CFTypeRef {
    let Some(k) = get(key) else { return std::ptr::null() };
    let d = cf::dict_new();
    let put = |d: CFTypeRef, key: &str, v: CFTypeRef| {
        let k = cf::str_new(key);
        cf::dict_set(d, k, v);
        cf::drop_cf(k);
        cf::drop_cf(v);
    };
    put(d, "type", cf::str_new(if is_rsa(k) { "42" } else { "73" }));
    put(d, "kcls", cf::str_new(if k.private { "1" } else { "0" }));
    put(d, "bsiz", cf::num_i64(unsafe { EVP_PKEY_get_bits(k.pkey) } as i64));
    d
}
unsafe extern "C" fn sec_key_generate_pair(params: CFTypeRef, public: *mut CFTypeRef, private: *mut CFTypeRef) -> i32 {
    let key = unsafe { sec_key_create_random(params, std::ptr::null_mut()) };
    if key.is_null() {
        return UNIMPL;
    }
    if !public.is_null() {
        unsafe { *public = sec_key_copy_public(key) };
    }
    if !private.is_null() {
        unsafe { *private = key };
    } else {
        cf::drop_cf(key);
    }
    OK
}

pub(super) fn lookup(n: &str) -> Option<u64> {
    Some(match n {
        "SecKeyGetTypeID" => sec_key_get_type_id as u64,
        "SecKeyCreateWithData" => sec_key_create_with_data as u64,
        "SecKeyCreateRandomKey" => sec_key_create_random as u64,
        "SecKeyGeneratePair" => sec_key_generate_pair as u64,
        "SecKeyCopyPublicKey" => sec_key_copy_public as u64,
        "SecKeyCopyExternalRepresentation" => sec_key_copy_external as u64,
        "SecKeyCreateSignature" => sec_key_create_signature as u64,
        "SecKeyVerifySignature" => sec_key_verify_signature as u64,
        "SecKeyCreateEncryptedData" => sec_key_create_encrypted as u64,
        "SecKeyCreateDecryptedData" => sec_key_create_decrypted as u64,
        "SecKeyGetBlockSize" => sec_key_get_block_size as u64,
        "SecKeyIsAlgorithmSupported" => sec_key_is_algorithm_supported as u64,
        "SecKeyCopyAttributes" => sec_key_copy_attributes as u64,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ec_p256_sign_and_verify() {
        let key = generate("73", 256).expect("p256");
        let msg = b"obuntu-mac-key";
        let sig = sign(&key, "ECDSASignatureMessageX962SHA256", msg).expect("sign");
        assert!(verify(&key, "ECDSASignatureMessageX962SHA256", msg, &sig));
        assert!(!verify(&key, "ECDSASignatureMessageX962SHA256", b"other", &sig));
        let public = public_copy(&key).expect("public");
        assert!(verify(&public, "ECDSASignatureMessageX962SHA256", msg, &sig));
        let raw = external_bytes(&public).expect("point");
        assert_eq!(raw[0], 0x04);
        assert!(from_parts(&raw, "73", "0", 256).is_some());
    }

    #[test]
    fn rsa_encrypt_roundtrip() {
        let key = generate("42", 2048).expect("rsa");
        let ct = encrypt(&key, "RSAEncryptionPKCS1", b"hello key").expect("enc");
        let pt = decrypt(&key, "RSAEncryptionPKCS1", &ct).expect("dec");
        assert_eq!(pt, b"hello key");
    }

    #[test]
    fn ecies_x963_aes_gcm_roundtrip_p256_and_p384() {
        for (bits, alg) in [
            (256, "eciesEncryptionStandardX963SHA256AESGCM"),
            (256, "eciesEncryptionStandardVariableIVX963SHA256AESGCM"),
            (384, "eciesEncryptionStandardX963SHA384AESGCM"),
        ] {
            let priv_k = generate("73", bits).expect("ec key");
            let pub_k = public_copy(&priv_k).expect("ec pub");
            let wrap_pub = wrap(pub_k);
            let wrap_priv = wrap(priv_k);
            let alg_cf = cf::str_new(alg);
            assert_eq!(unsafe { sec_key_is_algorithm_supported(wrap_pub, 2, alg_cf) }, 1);
            assert_eq!(unsafe { sec_key_is_algorithm_supported(wrap_pub, 3, alg_cf) }, 0);
            assert_eq!(unsafe { sec_key_is_algorithm_supported(wrap_priv, 3, alg_cf) }, 1);
            let pt_cf = cf::data_new(b"obuntu-ecies-secret-payload");
            let ct_cf = unsafe { sec_key_create_encrypted(wrap_pub, alg_cf, pt_cf, std::ptr::null_mut()) };
            assert!(!ct_cf.is_null(), "ECIES encrypt failed for {alg}");
            let dec_cf = unsafe { sec_key_create_decrypted(wrap_priv, alg_cf, ct_cf, std::ptr::null_mut()) };
            assert!(!dec_cf.is_null(), "ECIES decrypt failed for {alg}");
            assert_eq!(cf::data_get(dec_cf).as_deref(), Some(&b"obuntu-ecies-secret-payload"[..]));
            cf::drop_cf(dec_cf);
            cf::drop_cf(ct_cf);
            cf::drop_cf(pt_cf);
            cf::drop_cf(alg_cf);
            cf::drop_cf(wrap_pub);
            cf::drop_cf(wrap_priv);
        }
    }
}
