//! `SecTransform` pipeline (`SecDigestTransformCreate`, `SecVerifyTransformCreate`,
//! `SecTransformCreateReadTransformWithReadStream`, `SecTransformCreateGroupTransform`,
//! `SecTransformConnectTransforms`, `SecTransformSetAttribute`, `SecTransformExecute`).
//!
//! Backed by OpenSSL 3 via `commoncrypto` / `key::Key` and toll-free `CFReadStream`.

use crate::algorithm::{Hash, Scheme};
use crate::cf::{self, CFRef, Dict};
use crate::commoncrypto;
use crate::key::Key;
use crate::object::{self, Kind};
use crate::status;
use obuntu_abi_objc::{dispatch, selector};
use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};

#[derive(Clone)]
struct Connection {
    src: usize,
    dst: usize,
    dst_attr: String,
}

static GROUP_LINKS: OnceLock<Mutex<HashMap<usize, Vec<Connection>>>> = OnceLock::new();

fn group_links() -> &'static Mutex<HashMap<usize, Vec<Connection>>> {
    GROUP_LINKS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn transform_new(kind: &str) -> Dict {
    let d = object::new(Kind::Transform);
    d.put("tx.kind", cf::string(kind));
    d
}

fn transform_kind(t: CFRef) -> Option<String> {
    object::text(t, Kind::Transform, "tx.kind")
}

/// Reads all bytes from a `CFReadStream` / `NSInputStream`.
fn read_all_stream(stream: CFRef) -> Option<Vec<u8>> {
    if stream.is_null() {
        return None;
    }
    let obj = stream as *mut c_void;
    // NSStreamStatusNotOpen == 0 -> open it before reading.
    let st = dispatch::objc_msgSend(obj, selector::intern_sel("streamStatus"), 0, 0, 0, 0) as usize;
    let opened_here = st == 0;
    if opened_here {
        dispatch::objc_msgSend(obj, selector::intern_sel("open"), 0, 0, 0, 0);
    }
    let mut out = Vec::new();
    let mut buf = [0u8; 8192];
    let read_sel = selector::intern_sel("read:maxLength:");
    loop {
        let n = dispatch::objc_msgSend(
            obj,
            read_sel,
            buf.as_mut_ptr() as usize,
            buf.len(),
            0,
            0,
        ) as isize;
        if n <= 0 {
            if opened_here {
                dispatch::objc_msgSend(obj, selector::intern_sel("close"), 0, 0, 0, 0);
            }
            return if n < 0 { None } else { Some(out) };
        }
        out.extend_from_slice(&buf[..n as usize]);
    }
}

fn resolve_hash(digest_type: Option<&str>, digest_len: i64) -> Option<Hash> {
    match digest_type.unwrap_or("SHA2") {
        "SHA1" | "kSecDigestSHA1" => Some(Hash::Sha1),
        "SHA2" | "kSecDigestSHA2" => match digest_len {
            224 => Some(Hash::Sha224),
            0 | 256 => Some(Hash::Sha256),
            384 => Some(Hash::Sha384),
            512 => Some(Hash::Sha512),
            _ => None,
        },
        _ => None,
    }
}

fn compute_digest(digest_type: &str, digest_len: i64, hmac_key: Option<&[u8]>, input: &[u8]) -> Option<Vec<u8>> {
    match digest_type {
        "MD5" | "kSecDigestMD5" => {
            let mut out = vec![0u8; 16];
            commoncrypto::cc_md5(input.as_ptr(), input.len() as u32, out.as_mut_ptr());
            Some(out)
        }
        "MD4" | "kSecDigestMD4" => {
            let mut out = vec![0u8; 16];
            commoncrypto::cc_md4(input.as_ptr(), input.len() as u32, out.as_mut_ptr());
            Some(out)
        }
        "HMACMD5" | "kSecDigestHMACMD5" => {
            let key = hmac_key?;
            let mut out = vec![0u8; 16];
            commoncrypto::cc_hmac(1, key.as_ptr(), key.len(), input.as_ptr(), input.len(), out.as_mut_ptr());
            Some(out)
        }
        "HMACSHA1" | "kSecDigestHMACSHA1" => {
            let key = hmac_key?;
            let mut out = vec![0u8; 20];
            commoncrypto::cc_hmac(0, key.as_ptr(), key.len(), input.as_ptr(), input.len(), out.as_mut_ptr());
            Some(out)
        }
        "HMACSHA2" | "kSecDigestHMACSHA2" => {
            let key = hmac_key?;
            let (alg, sz) = match digest_len {
                224 => (3, 28),
                0 | 256 => (2, 32),
                384 => (4, 48),
                512 => (5, 64),
                _ => return None,
            };
            let mut out = vec![0u8; sz];
            commoncrypto::cc_hmac(alg, key.as_ptr(), key.len(), input.as_ptr(), input.len(), out.as_mut_ptr());
            Some(out)
        }
        other => Some(resolve_hash(Some(other), digest_len)?.digest(input)),
    }
}

fn execute_single(transform: CFRef, override_input: Option<&[u8]>, error: *mut CFRef) -> CFRef {
    let Some(kind) = transform_kind(transform) else {
        cf::set_error(error, status::PARAM as i64, "invalid SecTransformRef");
        return std::ptr::null();
    };
    match kind.as_str() {
        "read" => {
            let stream = object::field(transform, Kind::Transform, "tx.stream");
            match read_all_stream(stream) {
                Some(bytes) => cf::data(&bytes),
                None => {
                    cf::set_error(error, status::IO as i64, "failed reading CFReadStream");
                    std::ptr::null()
                }
            }
        }
        "digest" => {
            let owned;
            let input = match override_input {
                Some(b) => b,
                None => {
                    owned = cf::read_data(object::field(transform, Kind::Transform, "INPUT")).unwrap_or_default();
                    &owned
                }
            };
            let dtype = object::text(transform, Kind::Transform, "DigestType")
                .or_else(|| object::text(transform, Kind::Transform, "tx.digest_type"))
                .unwrap_or_else(|| "SHA2".to_owned());
            let dlen = cf::read_number(object::field(transform, Kind::Transform, "DigestLength"))
                .or_else(|| cf::read_number(object::field(transform, Kind::Transform, "tx.digest_len")))
                .unwrap_or(0);
            let hmac_key = cf::read_data(object::field(transform, Kind::Transform, "HMACKey"));
            match compute_digest(&dtype, dlen, hmac_key.as_deref(), input) {
                Some(out) => cf::data(&out),
                None => {
                    cf::set_error(error, status::PARAM as i64, "unsupported digest algorithm or length");
                    std::ptr::null()
                }
            }
        }
        "verify" => {
            let owned;
            let input = match override_input {
                Some(b) => b,
                None => {
                    owned = cf::read_data(object::field(transform, Kind::Transform, "INPUT")).unwrap_or_default();
                    &owned
                }
            };
            let key_ref = object::field(transform, Kind::Transform, "tx.key");
            let sig = cf::read_data(object::field(transform, Kind::Transform, "tx.signature")).unwrap_or_default();
            let Some(key) = Key::load(key_ref) else {
                cf::set_error(error, status::PARAM as i64, "SecVerifyTransform missing key");
                return std::ptr::null();
            };
            let input_is = object::text(transform, Kind::Transform, "InputIs").unwrap_or_else(|| "PlainText".to_owned());
            let dtype = object::text(transform, Kind::Transform, "DigestType");
            let dlen = cf::read_number(object::field(transform, Kind::Transform, "DigestLength")).unwrap_or(0);
            let is_digest = input_is == "Digest" || input_is == "kSecInputIsDigest";
            let is_raw = input_is == "Raw" || input_is == "kSecInputIsRaw";
            let hash = if dtype.is_some() {
                resolve_hash(dtype.as_deref(), dlen)
            } else if is_digest {
                match input.len() {
                    20 => Some(Hash::Sha1),
                    28 => Some(Hash::Sha224),
                    32 => Some(Hash::Sha256),
                    48 => Some(Hash::Sha384),
                    64 => Some(Hash::Sha512),
                    _ => Some(Hash::Sha1),
                }
            } else {
                Some(Hash::Sha1)
            };
            let scheme = if is_raw && key.is_rsa() {
                Scheme::RsaSignRaw
            } else if key.is_rsa() {
                Scheme::RsaSignPkcs1 { hash, message: !is_digest }
            } else {
                Scheme::EcdsaSign { hash, message: !is_digest }
            };
            cf::boolean(key.verify(scheme, input, &sig))
        }
        "sign" => {
            let owned;
            let input = match override_input {
                Some(b) => b,
                None => {
                    owned = cf::read_data(object::field(transform, Kind::Transform, "INPUT")).unwrap_or_default();
                    &owned
                }
            };
            let key_ref = object::field(transform, Kind::Transform, "tx.key");
            let Some(key) = Key::load(key_ref) else {
                cf::set_error(error, status::PARAM as i64, "SecSignTransform missing key");
                return std::ptr::null();
            };
            let input_is = object::text(transform, Kind::Transform, "InputIs").unwrap_or_else(|| "PlainText".to_owned());
            let dtype = object::text(transform, Kind::Transform, "DigestType");
            let dlen = cf::read_number(object::field(transform, Kind::Transform, "DigestLength")).unwrap_or(0);
            let is_digest = input_is == "Digest" || input_is == "kSecInputIsDigest";
            let hash = resolve_hash(dtype.as_deref(), dlen).or(Some(Hash::Sha256));
            let scheme = if key.is_rsa() {
                Scheme::RsaSignPkcs1 { hash, message: !is_digest }
            } else {
                Scheme::EcdsaSign { hash, message: !is_digest }
            };
            match key.sign(scheme, input) {
                Some(sig) => cf::data(&sig),
                None => {
                    cf::set_error(error, status::PARAM as i64, "SecSignTransform signing failed");
                    std::ptr::null()
                }
            }
        }
        "group" => execute_group(transform, error),
        _ => {
            cf::set_error(error, status::PARAM as i64, "unknown transform kind");
            std::ptr::null()
        }
    }
}

fn execute_group(group: CFRef, error: *mut CFRef) -> CFRef {
    let links = group_links().lock().unwrap().get(&(group as usize)).cloned().unwrap_or_default();
    if links.is_empty() {
        cf::set_error(error, status::PARAM as i64, "empty SecGroupTransform");
        return std::ptr::null();
    }
    let mut nodes = Vec::new();
    let mut in_deg: HashMap<usize, usize> = HashMap::new();
    for l in &links {
        if !nodes.contains(&l.src) {
            nodes.push(l.src);
            in_deg.entry(l.src).or_insert(0);
        }
        if !nodes.contains(&l.dst) {
            nodes.push(l.dst);
            in_deg.entry(l.dst).or_insert(0);
        }
        *in_deg.entry(l.dst).or_insert(0) += 1;
    }
    let mut q: VecDeque<usize> = nodes.iter().copied().filter(|n| in_deg.get(n).copied().unwrap_or(0) == 0).collect();
    let mut order = Vec::with_capacity(nodes.len());
    while let Some(u) = q.pop_front() {
        order.push(u);
        for l in &links {
            if l.src == u {
                let e = in_deg.get_mut(&l.dst).unwrap();
                *e -= 1;
                if *e == 0 {
                    q.push_back(l.dst);
                }
            }
        }
    }
    let mut outputs: HashMap<usize, CFRef> = HashMap::new();
    let mut last = std::ptr::null();
    for node in order {
        let mut piped_bytes: Option<Vec<u8>> = None;
        for l in &links {
            if l.dst == node {
                if let Some(&val) = outputs.get(&l.src) {
                    if l.dst_attr == "INPUT" || l.dst_attr == "kSecTransformInputAttributeName" {
                        piped_bytes = cf::read_data(val);
                    } else if !val.is_null() {
                        Dict(node as CFRef).set(&l.dst_attr, val);
                    }
                }
            }
        }
        let res = execute_single(node as CFRef, piped_bytes.as_deref(), error);
        if res.is_null() {
            for v in outputs.into_values() {
                cf::release(v);
            }
            return std::ptr::null();
        }
        outputs.insert(node, res);
        last = res;
    }
    let ret = cf::retain(last);
    for v in outputs.into_values() {
        cf::release(v);
    }
    ret
}

pub extern "C" fn sec_transform_create_read_transform_with_read_stream(input_stream: CFRef) -> CFRef {
    if input_stream.is_null() {
        return std::ptr::null();
    }
    let d = transform_new("read");
    d.set("tx.stream", input_stream);
    d.0
}

pub extern "C" fn sec_digest_transform_create(digest_type: CFRef, digest_length: isize, error: *mut CFRef) -> CFRef {
    if !error.is_null() {
        unsafe { *error = std::ptr::null() };
    }
    let dtype = cf::read_string(digest_type).unwrap_or_else(|| "SHA2".to_owned());
    let d = transform_new("digest");
    d.put("tx.digest_type", cf::string(&dtype))
        .put("tx.digest_len", cf::number(digest_length as i64));
    d.0
}

pub extern "C" fn sec_verify_transform_create(key: CFRef, signature: CFRef, error: *mut CFRef) -> CFRef {
    if !error.is_null() {
        unsafe { *error = std::ptr::null() };
    }
    if key.is_null() || Key::load(key).is_none() {
        cf::set_error(error, status::PARAM as i64, "SecVerifyTransformCreate requires a valid SecKeyRef");
        return std::ptr::null();
    }
    let d = transform_new("verify");
    d.set("tx.key", key);
    if !signature.is_null() {
        d.set("tx.signature", signature);
    }
    d.0
}

pub extern "C" fn sec_sign_transform_create(key: CFRef, error: *mut CFRef) -> CFRef {
    if !error.is_null() {
        unsafe { *error = std::ptr::null() };
    }
    if key.is_null() || Key::load(key).is_none() {
        cf::set_error(error, status::PARAM as i64, "SecSignTransformCreate requires a valid SecKeyRef");
        return std::ptr::null();
    }
    let d = transform_new("sign");
    d.set("tx.key", key);
    d.0
}

pub extern "C" fn sec_transform_create_group_transform() -> CFRef {
    transform_new("group").0
}

pub extern "C" fn sec_transform_connect_transforms(
    source_transform: CFRef,
    source_attribute_name: CFRef,
    destination_transform: CFRef,
    destination_attribute_name: CFRef,
    group: CFRef,
    error: *mut CFRef,
) -> CFRef {
    if !error.is_null() {
        unsafe { *error = std::ptr::null() };
    }
    if source_transform.is_null() || destination_transform.is_null() || group.is_null() {
        cf::set_error(error, status::PARAM as i64, "SecTransformConnectTransforms requires non-null transforms and group");
        return std::ptr::null();
    }
    let _src_attr = cf::read_string(source_attribute_name);
    let dst_attr = cf::read_string(destination_attribute_name).unwrap_or_else(|| "INPUT".to_owned());
    // Retain transforms inside the group dictionary so they stay alive while connected.
    let key = format!("member.{:x}", source_transform as usize);
    Dict(group).set(&key, source_transform);
    let key2 = format!("member.{:x}", destination_transform as usize);
    Dict(group).set(&key2, destination_transform);
    group_links().lock().unwrap().entry(group as usize).or_default().push(Connection {
        src: source_transform as usize,
        dst: destination_transform as usize,
        dst_attr,
    });
    group
}

pub extern "C" fn sec_transform_set_attribute(
    transform: CFRef,
    key: CFRef,
    value: CFRef,
    error: *mut CFRef,
) -> u8 {
    if !error.is_null() {
        unsafe { *error = std::ptr::null() };
    }
    let Some(name) = cf::read_string(key) else {
        cf::set_error(error, status::PARAM as i64, "SecTransformSetAttribute requires string key");
        return 0;
    };
    if !object::is(transform, Kind::Transform) {
        cf::set_error(error, status::PARAM as i64, "invalid SecTransformRef");
        return 0;
    }
    if !value.is_null() {
        Dict(transform).set(&name, value);
    }
    1
}

pub extern "C" fn sec_transform_get_attribute(transform: CFRef, key: CFRef) -> CFRef {
    let Some(name) = cf::read_string(key) else { return std::ptr::null() };
    object::field(transform, Kind::Transform, &name)
}

pub extern "C" fn sec_transform_execute(transform: CFRef, error: *mut CFRef) -> CFRef {
    if !error.is_null() {
        unsafe { *error = std::ptr::null() };
    }
    execute_single(transform, None, error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::key::{Key, RSA};

    #[test]
    fn digest_transform_computes_sha256_and_md5() {
        let dtype = cf::string("SHA2");
        let tx = sec_digest_transform_create(dtype, 256, std::ptr::null_mut());
        assert!(!tx.is_null());
        let k_in = cf::string("INPUT");
        let data = cf::data(b"hello world");
        assert_eq!(sec_transform_set_attribute(tx, k_in, data, std::ptr::null_mut()), 1);
        let out = sec_transform_execute(tx, std::ptr::null_mut());
        let got = cf::read_data(out).unwrap();
        assert_eq!(got.len(), 32);
        let mut expected = [0u8; 32];
        commoncrypto::cc_sha256(b"hello world".as_ptr(), 11, expected.as_mut_ptr());
        assert_eq!(got.as_slice(), &expected[..]);
        cf::release(out);
        cf::release(data);
        cf::release(k_in);
        cf::release(tx);
        cf::release(dtype);
    }

    #[test]
    fn connected_group_digest_and_rsa_verify_succeeds_and_rejects_tamper() {
        let priv_key = Key::generate(RSA, 2048).unwrap();
        let pub_key = priv_key.public().unwrap();
        let msg = b"sparkle-update-archive-payload";
        let sig = priv_key
            .sign(Scheme::RsaSignPkcs1 { hash: Some(Hash::Sha256), message: true }, msg)
            .unwrap();

        let pub_ref = pub_key.object();
        let sig_ref = cf::data(&sig);
        let d_type = cf::string("SHA2");
        let digest_tx = sec_digest_transform_create(d_type, 256, std::ptr::null_mut());
        let verify_tx = sec_verify_transform_create(pub_ref, sig_ref, std::ptr::null_mut());
        let k_in = cf::string("INPUT");
        let k_out = cf::string("OUTPUT");
        let k_input_is = cf::string("InputIs");
        let v_digest = cf::string("Digest");
        let k_dtype = cf::string("DigestType");
        let k_dlen = cf::string("DigestLength");
        let n256 = cf::number(256);

        let payload = cf::data(msg);
        assert_eq!(sec_transform_set_attribute(digest_tx, k_in, payload, std::ptr::null_mut()), 1);
        assert_eq!(sec_transform_set_attribute(verify_tx, k_input_is, v_digest, std::ptr::null_mut()), 1);
        assert_eq!(sec_transform_set_attribute(verify_tx, k_dtype, d_type, std::ptr::null_mut()), 1);
        assert_eq!(sec_transform_set_attribute(verify_tx, k_dlen, n256, std::ptr::null_mut()), 1);

        let group = sec_transform_create_group_transform();
        assert_eq!(
            sec_transform_connect_transforms(digest_tx, k_out, verify_tx, k_in, group, std::ptr::null_mut()),
            group
        );
        let ok = sec_transform_execute(group, std::ptr::null_mut());
        assert!(cf::read_bool(ok));
        cf::release(ok);

        // Tamper the input and confirm verification returns false.
        let tampered = cf::data(b"sparkle-update-archive-TAMPERED");
        assert_eq!(sec_transform_set_attribute(digest_tx, k_in, tampered, std::ptr::null_mut()), 1);
        let bad = sec_transform_execute(group, std::ptr::null_mut());
        assert!(!cf::read_bool(bad));
        cf::release(bad);

        for r in [tampered, group, payload, n256, k_dlen, k_dtype, v_digest, k_input_is, k_out, k_in, verify_tx, digest_tx, d_type, sig_ref, pub_ref] {
            cf::release(r);
        }
    }
}
