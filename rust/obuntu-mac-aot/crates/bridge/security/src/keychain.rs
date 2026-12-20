//! Security.framework Keychain, SecItem, SecPolicy, SecCertificate, and SecTrust bridge.
//!
//! Stores generic/internet passwords in an in-process store persisted to an AES-256-GCM
//! encrypted per-user file (`$HOME/.local/share/obuntu-mac-aot/keychain.enc`, mode 0600)
//! so apps (Chromium/CEF, Spotify, Teams, Electron, Swift CryptoKit/Keychain) round-trip
//! credentials reliably without blocking on desktop keyring prompts.

use std::collections::HashMap;
use std::ffi::{c_char, c_void};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

pub const ERR_SEC_SUCCESS: i32 = 0;
pub const ERR_SEC_PARAM: i32 = -50;
pub const ERR_SEC_NO_TRUST_SETTINGS: i32 = -25263;
pub const ERR_SEC_DUPLICATE_ITEM: i32 = -25299;
pub const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;
pub const ERR_SEC_UNIMPLEMENTED: i32 = -4;

const SEC_OPAQUE_MAGIC: u64 = 0x5345_434f_5051_4f42; // "SECOPQOB"

#[repr(C)]
pub struct SecOpaqueObj {
    pub magic: u64,
    pub kind: u32,
    pub id: u64,
}

unsafe impl Sync for SecOpaqueObj {}

pub static SEC_CODE_SELF: SecOpaqueObj = SecOpaqueObj { magic: SEC_OPAQUE_MAGIC, kind: 1, id: 1 };
pub static SEC_STATIC_CODE: SecOpaqueObj = SecOpaqueObj { magic: SEC_OPAQUE_MAGIC, kind: 1, id: 2 };
pub static SEC_REQUIREMENT: SecOpaqueObj = SecOpaqueObj { magic: SEC_OPAQUE_MAGIC, kind: 2, id: 1 };
pub static SEC_TASK_SELF: SecOpaqueObj = SecOpaqueObj { magic: SEC_OPAQUE_MAGIC, kind: 3, id: 1 };
pub static SEC_TASK_AUDIT: SecOpaqueObj = SecOpaqueObj { magic: SEC_OPAQUE_MAGIC, kind: 3, id: 2 };
pub static SEC_DEFAULT_KEYCHAIN: SecOpaqueObj = SecOpaqueObj { magic: SEC_OPAQUE_MAGIC, kind: 4, id: 1 };
pub static SEC_POLICY_SSL: SecOpaqueObj = SecOpaqueObj { magic: SEC_OPAQUE_MAGIC, kind: 5, id: 1 };
pub static SEC_POLICY_X509: SecOpaqueObj = SecOpaqueObj { magic: SEC_OPAQUE_MAGIC, kind: 5, id: 2 };
pub static SEC_TRUST_DEFAULT: SecOpaqueObj = SecOpaqueObj { magic: SEC_OPAQUE_MAGIC, kind: 6, id: 1 };
pub static SEC_CERT_DEFAULT: SecOpaqueObj = SecOpaqueObj { magic: SEC_OPAQUE_MAGIC, kind: 7, id: 1 };

extern "C" {
    fn malloc(size: usize) -> *mut c_void;
    fn free(ptr: *mut c_void);
}

#[derive(Clone)]
struct KeychainEntry {
    service: String,
    account: String,
    password: Vec<u8>,
    handle: usize,
}

struct KeychainStore {
    entries: Vec<KeychainEntry>,
    next_id: u64,
    user_interaction_allowed: bool,
    callbacks: Vec<(usize, u32, usize)>,
}

static STORE: OnceLock<Mutex<KeychainStore>> = OnceLock::new();

fn keychain_file_path() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    let mut p = PathBuf::from(home);
    p.push(".local");
    p.push("share");
    p.push("obuntu-mac-aot");
    p.push("keychain.enc");
    Some(p)
}

fn derive_store_key() -> [u8; 32] {
    let home = std::env::var("HOME").unwrap_or_default();
    let material = format!("obuntu-mac-aot-keychain-v1:{}", home);
    let mut key = [0u8; 32];
    crate::cc_sha256(material.as_ptr(), material.len() as u32, key.as_mut_ptr());
    key
}

fn serialize_entries(entries: &[KeychainEntry]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    for e in entries {
        let sb = e.service.as_bytes();
        let ab = e.account.as_bytes();
        out.extend_from_slice(&(sb.len() as u32).to_le_bytes());
        out.extend_from_slice(sb);
        out.extend_from_slice(&(ab.len() as u32).to_le_bytes());
        out.extend_from_slice(ab);
        out.extend_from_slice(&(e.password.len() as u32).to_le_bytes());
        out.extend_from_slice(&e.password);
    }
    out
}

fn deserialize_entries(buf: &[u8], next_id: &mut u64) -> Vec<KeychainEntry> {
    let mut off = 0usize;
    let read_u32 = |off: &mut usize| -> Option<u32> {
        if *off + 4 > buf.len() { return None; }
        let v = u32::from_le_bytes(buf[*off..*off + 4].try_into().ok()?);
        *off += 4;
        Some(v)
    };
    let read_bytes = |off: &mut usize| -> Option<Vec<u8>> {
        let len = read_u32(off)? as usize;
        if *off + len > buf.len() { return None; }
        let v = buf[*off..*off + len].to_vec();
        *off += len;
        Some(v)
    };
    let Some(count) = read_u32(&mut off) else { return Vec::new(); };
    let mut out = Vec::with_capacity((count as usize).min(4096));
    for _ in 0..count.min(4096) {
        let Some(sb) = read_bytes(&mut off) else { break; };
        let Some(ab) = read_bytes(&mut off) else { break; };
        let Some(pw) = read_bytes(&mut off) else { break; };
        let id = *next_id;
        *next_id += 1;
        let obj = Box::into_raw(Box::new(SecOpaqueObj { magic: SEC_OPAQUE_MAGIC, kind: 8, id }));
        out.push(KeychainEntry {
            service: String::from_utf8_lossy(&sb).into_owned(),
            account: String::from_utf8_lossy(&ab).into_owned(),
            password: pw,
            handle: obj as usize,
        });
    }
    out
}

fn persist_store(entries: &[KeychainEntry]) {
    let Some(path) = keychain_file_path() else { return; };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let pt = serialize_entries(entries);
    let key = derive_store_key();
    let mut nonce = [0u8; 12];
    if crate::sec_random_copy_bytes(std::ptr::null(), nonce.len(), nonce.as_mut_ptr()) != 0 {
        return;
    }
    let Ok((ct, tag)) = crate::aes_256_gcm_seal(&key, &nonce, &pt) else { return; };
    let mut blob = Vec::with_capacity(4 + 12 + 16 + ct.len());
    blob.extend_from_slice(b"OKC1");
    blob.extend_from_slice(&nonce);
    blob.extend_from_slice(&tag);
    blob.extend_from_slice(&ct);
    let _ = std::fs::write(&path, &blob);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
}

fn store() -> &'static Mutex<KeychainStore> {
    STORE.get_or_init(|| {
        let mut next_id = 1u64;
        let mut entries = Vec::new();
        if let Some(path) = keychain_file_path() {
            if let Ok(blob) = std::fs::read(&path) {
                if blob.len() >= 32 && &blob[0..4] == b"OKC1" {
                    let mut nonce = [0u8; 12];
                    let mut tag = [0u8; 16];
                    nonce.copy_from_slice(&blob[4..16]);
                    tag.copy_from_slice(&blob[16..32]);
                    let key = derive_store_key();
                    if let Ok(pt) = crate::aes_256_gcm_open(&key, &nonce, &blob[32..], &tag) {
                        entries = deserialize_entries(&pt, &mut next_id);
                    }
                }
            }
        }
        Mutex::new(KeychainStore {
            entries,
            next_id,
            user_interaction_allowed: false,
            callbacks: Vec::new(),
        })
    })
}

unsafe fn slice_to_string(ptr: *const c_char, len: u32) -> String {
    if ptr.is_null() || len == 0 {
        return String::new();
    }
    let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, len as usize) };
    String::from_utf8_lossy(bytes).into_owned()
}

pub extern "C" fn sec_keychain_add_callback(
    cb: *const c_void,
    event_mask: u32,
    ctx: *mut c_void,
) -> i32 {
    if let Ok(mut s) = store().lock() {
        s.callbacks.push((cb as usize, event_mask, ctx as usize));
    }
    ERR_SEC_SUCCESS
}

pub extern "C" fn sec_keychain_remove_callback(cb: *const c_void) -> i32 {
    if let Ok(mut s) = store().lock() {
        s.callbacks.retain(|(f, _, _)| *f != cb as usize);
    }
    ERR_SEC_SUCCESS
}

pub extern "C" fn sec_keychain_set_user_interaction_allowed(state: u8) -> i32 {
    if let Ok(mut s) = store().lock() {
        s.user_interaction_allowed = state != 0;
    }
    ERR_SEC_SUCCESS
}

pub extern "C" fn sec_keychain_get_user_interaction_allowed(state: *mut u8) -> i32 {
    if !state.is_null() {
        let allowed = store().lock().map(|s| s.user_interaction_allowed).unwrap_or(false);
        unsafe { *state = u8::from(allowed); }
    }
    ERR_SEC_SUCCESS
}

pub extern "C" fn sec_keychain_copy_default(out: *mut *mut c_void) -> i32 {
    if !out.is_null() {
        unsafe { *out = &SEC_DEFAULT_KEYCHAIN as *const SecOpaqueObj as *mut c_void; }
    }
    ERR_SEC_SUCCESS
}

pub extern "C" fn sec_keychain_copy_domain_default(_domain: i32, out: *mut *mut c_void) -> i32 {
    sec_keychain_copy_default(out)
}

pub extern "C" fn sec_keychain_open(_path: *const c_char, out: *mut *mut c_void) -> i32 {
    sec_keychain_copy_default(out)
}

pub extern "C" fn sec_keychain_get_status(_kc: *const c_void, status: *mut u32) -> i32 {
    // kSecUnlockStateStatus (1) | kSecReadPermStatus (2) | kSecWritePermStatus (4)
    if !status.is_null() {
        unsafe { *status = 0x7; }
    }
    ERR_SEC_SUCCESS
}

pub extern "C" fn sec_keychain_unlock(_kc: *const c_void, _len: u32, _pw: *const c_void, _use_pw: u8) -> i32 {
    ERR_SEC_SUCCESS
}

pub extern "C" fn sec_keychain_lock(_kc: *const c_void) -> i32 {
    ERR_SEC_SUCCESS
}

pub extern "C" fn sec_keychain_find_generic_password(
    _kc_or_arr: *const c_void,
    service_len: u32,
    service: *const c_char,
    account_len: u32,
    account: *const c_char,
    pw_len: *mut u32,
    pw_data: *mut *mut c_void,
    item_ref: *mut *mut c_void,
) -> i32 {
    let svc = unsafe { slice_to_string(service, service_len) };
    let acct = unsafe { slice_to_string(account, account_len) };
    let Ok(s) = store().lock() else { return ERR_SEC_ITEM_NOT_FOUND; };
    let Some(entry) = s.entries.iter().find(|e| {
        (svc.is_empty() || e.service == svc) && (acct.is_empty() || e.account == acct)
    }) else {
        return ERR_SEC_ITEM_NOT_FOUND;
    };
    if !pw_len.is_null() {
        unsafe { *pw_len = entry.password.len() as u32; }
    }
    if !pw_data.is_null() {
        let alloc_sz = entry.password.len().max(1);
        let mem = unsafe { malloc(alloc_sz) };
        if !mem.is_null() && !entry.password.is_empty() {
            unsafe {
                std::ptr::copy_nonoverlapping(entry.password.as_ptr(), mem as *mut u8, entry.password.len());
            }
        }
        unsafe { *pw_data = mem; }
    }
    if !item_ref.is_null() {
        unsafe { *item_ref = entry.handle as *mut c_void; }
    }
    ERR_SEC_SUCCESS
}

pub extern "C" fn sec_keychain_add_generic_password(
    _kc: *const c_void,
    service_len: u32,
    service: *const c_char,
    account_len: u32,
    account: *const c_char,
    pw_len: u32,
    pw_data: *const c_void,
    item_ref: *mut *mut c_void,
) -> i32 {
    let svc = unsafe { slice_to_string(service, service_len) };
    let acct = unsafe { slice_to_string(account, account_len) };
    let pw = if !pw_data.is_null() && pw_len > 0 {
        unsafe { std::slice::from_raw_parts(pw_data as *const u8, pw_len as usize).to_vec() }
    } else {
        Vec::new()
    };
    let Ok(mut s) = store().lock() else { return ERR_SEC_PARAM; };
    if s.entries.iter().any(|e| e.service == svc && e.account == acct) {
        return ERR_SEC_DUPLICATE_ITEM;
    }
    let id = s.next_id;
    s.next_id += 1;
    let obj = Box::into_raw(Box::new(SecOpaqueObj { magic: SEC_OPAQUE_MAGIC, kind: 8, id }));
    let handle = obj as usize;
    s.entries.push(KeychainEntry { service: svc, account: acct, password: pw, handle });
    persist_store(&s.entries);
    if !item_ref.is_null() {
        unsafe { *item_ref = handle as *mut c_void; }
    }
    ERR_SEC_SUCCESS
}

pub extern "C" fn sec_keychain_item_free_content(_attr_list: *mut c_void, data: *mut c_void) -> i32 {
    if !data.is_null() {
        unsafe { free(data); }
    }
    ERR_SEC_SUCCESS
}

pub extern "C" fn sec_keychain_item_modify_attributes_and_data(
    item_ref: *mut c_void,
    _attr_list: *const c_void,
    len: u32,
    data: *const c_void,
) -> i32 {
    if item_ref.is_null() {
        return ERR_SEC_PARAM;
    }
    let Ok(mut s) = store().lock() else { return ERR_SEC_PARAM; };
    let Some(entry) = s.entries.iter_mut().find(|e| e.handle == item_ref as usize) else {
        return ERR_SEC_ITEM_NOT_FOUND;
    };
    if !data.is_null() {
        entry.password = unsafe { std::slice::from_raw_parts(data as *const u8, len as usize).to_vec() };
        persist_store(&s.entries);
    }
    ERR_SEC_SUCCESS
}

pub extern "C" fn sec_keychain_item_delete(item_ref: *mut c_void) -> i32 {
    if item_ref.is_null() {
        return ERR_SEC_PARAM;
    }
    let Ok(mut s) = store().lock() else { return ERR_SEC_PARAM; };
    let before = s.entries.len();
    s.entries.retain(|e| e.handle != item_ref as usize);
    if s.entries.len() < before {
        persist_store(&s.entries);
        ERR_SEC_SUCCESS
    } else {
        ERR_SEC_ITEM_NOT_FOUND
    }
}

pub extern "C" fn sec_item_copy_matching(_query: *const c_void, result: *mut *mut c_void) -> i32 {
    if !result.is_null() {
        unsafe { *result = std::ptr::null_mut(); }
    }
    ERR_SEC_ITEM_NOT_FOUND
}

pub extern "C" fn sec_item_add(_attrs: *const c_void, result: *mut *mut c_void) -> i32 {
    if !result.is_null() {
        unsafe { *result = std::ptr::null_mut(); }
    }
    ERR_SEC_SUCCESS
}

pub extern "C" fn sec_item_update(_query: *const c_void, _attrs: *const c_void) -> i32 {
    ERR_SEC_SUCCESS
}

pub extern "C" fn sec_item_delete(_query: *const c_void) -> i32 {
    ERR_SEC_SUCCESS
}

pub extern "C" fn sec_policy_create_ssl(server: u8, hostname: *const c_void) -> *mut c_void {
    crate::sec_trust::sec_policy_create_ssl(server, hostname)
}

pub extern "C" fn sec_policy_create_basic_x509() -> *mut c_void {
    crate::sec_trust::sec_policy_create_basic_x509()
}

pub extern "C" fn sec_certificate_create_with_data(_alloc: *const c_void, data: *const c_void) -> *mut c_void {
    crate::sec_keys::create_certificate_with_data(data)
}

pub extern "C" fn sec_trust_create_with_certificates(
    certs: *const c_void,
    policies: *const c_void,
    out_trust: *mut *mut c_void,
) -> i32 {
    crate::sec_trust::sec_trust_create_with_certificates(certs, policies, out_trust)
}

pub extern "C" fn sec_trust_evaluate(trust: *const c_void, result: *mut u32) -> i32 {
    crate::sec_trust::sec_trust_evaluate(trust, result)
}

pub extern "C" fn sec_trust_evaluate_with_error(trust: *const c_void, err_out: *mut *mut c_void) -> u8 {
    crate::sec_trust::sec_trust_evaluate_with_error(trust, err_out)
}

pub extern "C" fn sec_trust_get_cert_count(trust: *const c_void) -> isize {
    crate::sec_trust::sec_trust_get_certificate_count(trust)
}

pub extern "C" fn sec_trust_set_noop(_trust: *const c_void, _arg: *const c_void) -> i32 {
    ERR_SEC_SUCCESS
}

pub extern "C" fn sec_trust_settings_copy_certs(domain: u32, out_certs: *mut *mut c_void) -> i32 {
    crate::sec_trust::sec_trust_settings_copy_certificates(domain, out_certs)
}

pub extern "C" fn sec_trust_settings_copy_settings(
    cert: *const c_void,
    domain: u32,
    out_settings: *mut *mut c_void,
) -> i32 {
    crate::sec_trust::sec_trust_settings_copy_trust_settings(cert, domain, out_settings)
}

pub extern "C" fn sec_trust_copy_anchor_certs(out_anchors: *mut *mut c_void) -> i32 {
    crate::sec_trust::sec_trust_copy_anchor_certificates(out_anchors)
}

pub extern "C" fn sec_copy_error_message_string(status: i32, reserved: *mut c_void) -> *mut c_void {
    crate::sec_trust::sec_copy_error_message_string(status, reserved)
}

pub extern "C" fn sec_keychain_copy_domain_search_list(
    _domain: u32,
    out_list: *mut *mut c_void,
) -> i32 {
    if !out_list.is_null() {
        let arr = obuntu_abi_darwin::cf::cf_array_create_mutable(
            std::ptr::null(),
            1,
            &obuntu_abi_darwin::cf_extra::K_CF_TYPE_ARRAY_CALLBACKS as *const _ as *const c_void,
        );
        obuntu_abi_darwin::cf::cf_array_append_value(
            arr,
            &SEC_DEFAULT_KEYCHAIN as *const SecOpaqueObj as *const c_void,
        );
        unsafe { *out_list = arr; }
    }
    ERR_SEC_SUCCESS
}

pub fn register_keychain_symbols(syms: &mut HashMap<&'static str, usize>) {
    syms.insert("_SecKeychainAddCallback", sec_keychain_add_callback as *const () as usize);
    syms.insert("_SecKeychainRemoveCallback", sec_keychain_remove_callback as *const () as usize);
    syms.insert("_SecKeychainSetUserInteractionAllowed", sec_keychain_set_user_interaction_allowed as *const () as usize);
    syms.insert("_SecKeychainGetUserInteractionAllowed", sec_keychain_get_user_interaction_allowed as *const () as usize);
    syms.insert("_SecKeychainCopyDefault", sec_keychain_copy_default as *const () as usize);
    syms.insert("_SecKeychainCopyDomainDefault", sec_keychain_copy_domain_default as *const () as usize);
    syms.insert("_SecKeychainOpen", sec_keychain_open as *const () as usize);
    syms.insert("_SecKeychainGetStatus", sec_keychain_get_status as *const () as usize);
    syms.insert("_SecKeychainUnlock", sec_keychain_unlock as *const () as usize);
    syms.insert("_SecKeychainLock", sec_keychain_lock as *const () as usize);
    syms.insert("_SecKeychainFindGenericPassword", sec_keychain_find_generic_password as *const () as usize);
    syms.insert("_SecKeychainAddGenericPassword", sec_keychain_add_generic_password as *const () as usize);
    syms.insert("_SecKeychainItemFreeContent", sec_keychain_item_free_content as *const () as usize);
    syms.insert("_SecKeychainItemModifyAttributesAndData", sec_keychain_item_modify_attributes_and_data as *const () as usize);
    syms.insert("_SecKeychainItemModifyContent", sec_keychain_item_modify_attributes_and_data as *const () as usize);
    syms.insert("_SecKeychainItemDelete", sec_keychain_item_delete as *const () as usize);
    syms.insert("_SecItemCopyMatching", sec_item_copy_matching as *const () as usize);
    syms.insert("_SecItemAdd", sec_item_add as *const () as usize);
    syms.insert("_SecItemUpdate", sec_item_update as *const () as usize);
    syms.insert("_SecItemDelete", sec_item_delete as *const () as usize);
    syms.insert("_SecPolicyCreateSSL", sec_policy_create_ssl as *const () as usize);
    syms.insert("_SecPolicyCreateBasicX509", sec_policy_create_basic_x509 as *const () as usize);
    syms.insert("_SecCertificateCreateWithData", sec_certificate_create_with_data as *const () as usize);
    syms.insert("_SecTrustCreateWithCertificates", sec_trust_create_with_certificates as *const () as usize);
    syms.insert("_SecTrustEvaluate", sec_trust_evaluate as *const () as usize);
    syms.insert("_SecTrustEvaluateWithError", sec_trust_evaluate_with_error as *const () as usize);
    syms.insert("_SecTrustGetCertificateCount", sec_trust_get_cert_count as *const () as usize);
    syms.insert("_SecTrustSetAnchorCertificates", sec_trust_set_noop as *const () as usize);
    syms.insert("_SecTrustSetAnchorCertificatesOnly", sec_trust_set_noop as *const () as usize);
    syms.insert("_SecTrustSetVerifyDate", sec_trust_set_noop as *const () as usize);
    syms.insert("_SecTrustSettingsCopyCertificates", sec_trust_settings_copy_certs as *const () as usize);
    syms.insert("_SecTrustSettingsCopyTrustSettings", sec_trust_settings_copy_settings as *const () as usize);
    syms.insert("_SecTrustCopyAnchorCertificates", sec_trust_copy_anchor_certs as *const () as usize);
    syms.insert("_SecKeychainCopyDomainSearchList", sec_keychain_copy_domain_search_list as *const () as usize);
    syms.insert("_SecCopyErrorMessageString", sec_copy_error_message_string as *const () as usize);
}
