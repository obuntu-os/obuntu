//! Keychain items in the freedesktop Secret Service (the same store as `secret-tool`).
//!
//! Every item is stored with attributes `service=obuntu-mac` and `bundle=<bundle id>`,
//! plus kSecAttr* values (`svce`, `acct`, `srvr`, `labl`, …). The secret bytes are
//! kSecValueData. A prompt from the service is not completed here (no GNOME UI);
//! that returns errSecInteractionNotAllowed.

use super::trust::cert_from_der;
use super::{DECODE, DUP, INTERACT, NOT_AVAIL, NOT_FOUND, OK, PARAM};
use crate::frameworks::corefoundation::cf::sec_bridge as cf;
use crate::frameworks::corefoundation::cf::external::{self, ExtObj, VTable, TID_SEC_IDENTITY, TID_SEC_ITEM, TID_SEC_KEYCHAIN};
use crate::frameworks::corefoundation::cf::CFTypeRef;
use crate::frameworks::session_bus::{self, Body, Val};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

const DEST: &str = "org.freedesktop.secrets";
const SVC_PATH: &str = "/org/freedesktop/secrets";
const SVC_IF: &str = "org.freedesktop.Secret.Service";
const COL_IF: &str = "org.freedesktop.Secret.Collection";
const ITEM_IF: &str = "org.freedesktop.Secret.Item";
const PROPS: &str = "org.freedesktop.DBus.Properties";

struct Ss {
    session: String,
    collection: String,
}
static SS: Mutex<Option<Ss>> = Mutex::new(None);
static INTERACT_OK: AtomicBool = AtomicBool::new(true);

struct Kc;
pub struct ItemRef {
    pub path: String,
}
struct Identity {
    cert: CFTypeRef,
    key: CFTypeRef,
}

static KC_VT: VTable = VTable {
    drop_fn: |p| unsafe { drop(Box::from_raw(p as *mut ExtObj<Kc>)) },
    describe: |_| "<SecKeychain obuntu-mac>".into(),
};
static ITEM_VT: VTable = VTable {
    drop_fn: |p| unsafe { drop(Box::from_raw(p as *mut ExtObj<ItemRef>)) },
    describe: |p| external::borrow::<ItemRef>(p, TID_SEC_ITEM).map(|i| format!("<SecKeychainItem {}>", i.path)).unwrap_or_else(|| "<SecKeychainItem>".into()),
};
static ID_VT: VTable = VTable {
    drop_fn: drop_identity,
    describe: |_| "<SecIdentity>".into(),
};
unsafe fn drop_identity(p: CFTypeRef) {
    let o = Box::from_raw(p as *mut ExtObj<Identity>);
    cf::drop_cf(o.value.cert);
    cf::drop_cf(o.value.key);
}

extern "C" {
    fn malloc(n: usize) -> *mut u8;
    fn free(p: *mut u8);
}

fn dbus(path: &str, iface: &str, member: &str, sig: &str, body: &[u8]) -> Result<session_bus::Reply, i32> {
    session_bus::call(DEST, path, iface, member, sig, body).map_err(|e| {
        eprintln!("secret-service {member}: {e}");
        let l = e.to_ascii_lowercase();
        if l.contains("already") || l.contains("exist") { DUP } else if !INTERACT_OK.load(Ordering::Relaxed) && l.contains("locked") { INTERACT } else { NOT_AVAIL }
    })
}

fn open_ss() -> Result<Ss, i32> {
    if let Some(s) = SS.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        return Ok(s);
    }
    let mut b = Body::new();
    b.str("plain");
    b.variant_sig("s");
    b.str("");
    let reply = dbus(SVC_PATH, SVC_IF, "OpenSession", "sv", b.as_bytes())?;
    let session = reply.values.get(1).and_then(Val::as_str).unwrap_or("").to_string();
    if session.is_empty() || session == "/" {
        return Err(NOT_AVAIL);
    }
    let mut b = Body::new();
    b.str("default");
    let alias = dbus(SVC_PATH, SVC_IF, "ReadAlias", "s", b.as_bytes()).ok();
    let mut collection = alias.as_ref().and_then(|r| r.values.first().and_then(Val::as_str)).unwrap_or("").to_string();
    if collection.is_empty() || collection == "/" {
        collection = "/org/freedesktop/secrets/aliases/default".into();
    }
    let ss = Ss { session, collection };
    *SS.lock().unwrap_or_else(|e| e.into_inner()) = Some(ss.clone());
    Ok(ss)
}
impl Clone for Ss {
    fn clone(&self) -> Self {
        Self { session: self.session.clone(), collection: self.collection.clone() }
    }
}

fn encode_val(v: CFTypeRef) -> Option<String> {
    if let Some(s) = cf::str_get(v) {
        return Some(s);
    }
    if let Some(b) = cf::data_get(v) {
        return Some(format!("hex:{}", hex(&b)));
    }
    if let Some(n) = number_value(v) {
        return Some(format!("int:{n}"));
    }
    if let Some(b) = cf::as_bool(v) {
        return Some(if b { "bool:1".into() } else { "bool:0".into() });
    }
    None
}
/// A CFNumber, or an NSNumber that is not one (a compiler constant `@5`), as an integer.
fn number_value(v: CFTypeRef) -> Option<i64> {
    if let Some(n) = cf::as_i64(v) {
        return Some(n);
    }
    use crate::frameworks::objc;
    let obj = v as u64;
    let num = objc::class_by_name("NSNumber");
    // CF's own objects (booleans included) answered above or are not numbers.
    if obj == 0 || num == 0 || crate::frameworks::corefoundation::cf::type_id(v) != 0 || unsafe { objc::msg_send(obj, "isKindOfClass:", &[num]) } == 0 {
        return None;
    }
    Some(unsafe { objc::msg_send(obj, "longLongValue", &[]) } as i64)
}
fn decode_val(s: &str) -> CFTypeRef {
    if let Some(h) = s.strip_prefix("hex:") {
        cf::data_new(&unhex(h))
    } else if let Some(n) = s.strip_prefix("int:") {
        cf::num_i64(n.parse().unwrap_or(0))
    } else if let Some(b) = s.strip_prefix("bool:") {
        cf::bool_new(b == "1")
    } else {
        cf::str_new(s)
    }
}
fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}
fn unhex(s: &str) -> Vec<u8> {
    let bytes = s.as_bytes();
    let mut o = Vec::new();
    let mut i = 0;
    while i + 1 < bytes.len() {
        let h = |c: u8| match c { b'0'..=b'9' => c - b'0', b'a'..=b'f' => c - b'a' + 10, b'A'..=b'F' => c - b'A' + 10, _ => 0 };
        o.push((h(bytes[i]) << 4) | h(bytes[i + 1]));
        i += 2;
    }
    o
}

fn meta(key: &str) -> bool {
    matches!(key, "v_Data" | "v_Ref" | "v_PersistentRef") || key.starts_with('m') && key.contains('_') || key.starts_with('r') && key.contains('_') || key.starts_with('u') && key.contains('_')
}

struct Query {
    attrs: Vec<(String, String)>,
    secret: Option<Vec<u8>>,
    limit_all: bool,
    /// A numeric kSecMatchLimit: at most this many results.
    limit: Option<usize>,
    ret_data: bool,
    ret_attrs: bool,
    ret_ref: bool,
    ret_persist: bool,
    persistent: Option<String>,
}

fn read_query(d: CFTypeRef) -> Query {
    let mut q = Query { attrs: Vec::new(), secret: None, limit_all: false, limit: None, ret_data: false, ret_attrs: false, ret_ref: false, ret_persist: false, persistent: None };
    for (k, v) in cf::dict_items(d) {
        let Some(key) = cf::str_get(k) else { continue };
        if key == "m_Limit" {
            // kSecMatchLimitAll, kSecMatchLimitOne, or a CFNumber count (more than one → a list).
            q.limit_all = cf::str_get(v).as_deref() == Some("m_LimitAll") || number_value(v).is_some_and(|n| n > 1);
            q.limit = number_value(v).filter(|n| *n > 0).map(|n| n as usize);
        } else if key == "r_Data" {
            q.ret_data = cf::as_bool(v).unwrap_or(false);
        } else if key == "r_Attributes" {
            q.ret_attrs = cf::as_bool(v).unwrap_or(false);
        } else if key == "r_Ref" {
            q.ret_ref = cf::as_bool(v).unwrap_or(false);
        } else if key == "r_PersistentRef" {
            q.ret_persist = cf::as_bool(v).unwrap_or(false);
        } else if key == "v_Data" {
            q.secret = cf::data_get(v).or_else(|| cf::str_get(v).map(|s| s.into_bytes()));
        } else if key == "v_PersistentRef" {
            q.persistent = cf::data_get(v).and_then(|b| String::from_utf8(b).ok()).or_else(|| cf::str_get(v));
        } else if !meta(&key) {
            if let Some(s) = encode_val(v) {
                q.attrs.push((key, s));
            }
        }
    }
    q.attrs.push(("service".into(), "obuntu-mac".into()));
    q.attrs.push(("bundle".into(), cf::bundle_id()));
    q
}

fn label_of(attrs: &[(String, String)]) -> String {
    attrs.iter().find(|(k, _)| k == "labl" || k == "acct" || k == "svce").map(|(_, v)| v.clone()).filter(|s| !s.is_empty()).unwrap_or_else(|| "obuntu-mac".into())
}

fn search_paths(ss: &Ss, attrs: &[(String, String)]) -> Result<Vec<String>, i32> {
    let mut b = Body::new();
    b.dict_ss(attrs);
    let reply = dbus(&ss.collection, COL_IF, "SearchItems", "a{ss}", b.as_bytes())?;
    let paths = reply.values.first().map(|v| v.as_array().unwrap_or(&[]).iter().filter_map(|p| p.as_str().map(|s| s.to_string())).filter(|s| s != "/").collect()).unwrap_or_default();
    Ok(paths)
}

fn secret_of(ss: &Ss, path: &str) -> Result<Vec<u8>, i32> {
    let mut b = Body::new();
    b.path(&ss.session);
    let reply = dbus(path, ITEM_IF, "GetSecret", "o", b.as_bytes())?;
    if std::env::var_os("DBUS_DEBUG").is_some() {
        eprintln!("getsecret {path} values {:?}", reply.values);
    }
    let bytes = reply.values.first().and_then(Val::as_struct).and_then(|s| s.get(2)).and_then(Val::as_bytes).unwrap_or(&[]).to_vec();
    Ok(bytes)
}

fn attrs_of(path: &str) -> Vec<(String, String)> {
    let mut b = Body::new();
    b.str("org.freedesktop.Secret.Item");
    b.str("Attributes");
    let Ok(reply) = dbus(path, PROPS, "Get", "ss", b.as_bytes()) else { return Vec::new() };
    reply.values.first().map(Val::dict_ss).unwrap_or_default()
}

fn create_item(ss: &Ss, attrs: &[(String, String)], secret: &[u8], replace: bool) -> Result<String, i32> {
    let label = label_of(attrs);
    let mut b = Body::new();
    b.array(8, |w| {
        w.pad(8);
        w.str("org.freedesktop.Secret.Item.Label");
        w.variant_sig("s");
        w.str(&label);
        w.pad(8);
        w.str("org.freedesktop.Secret.Item.Attributes");
        w.variant_sig("a{ss}");
        w.dict_ss(attrs);
    });
    b.structure(|w| {
        w.path(&ss.session);
        w.bytes(&[]);
        w.bytes(secret);
        w.str("application/octet-stream");
    });
    b.bool(replace);
    let reply = dbus(&ss.collection, COL_IF, "CreateItem", "a{sv}(oayays)b", b.as_bytes())?;
    let prompt = reply.values.get(1).and_then(Val::as_str).unwrap_or("/");
    if prompt != "/" && !prompt.is_empty() {
        return Err(INTERACT);
    }
    let path = reply.values.first().and_then(Val::as_str).unwrap_or("").to_string();
    if path.is_empty() || path == "/" {
        return Err(NOT_AVAIL);
    }
    Ok(path)
}

fn delete_path(path: &str) -> Result<(), i32> {
    let reply = dbus(path, ITEM_IF, "Delete", "", &[])?;
    let prompt = reply.values.first().and_then(Val::as_str).unwrap_or("/");
    if prompt != "/" && !prompt.is_empty() { Err(INTERACT) } else { Ok(()) }
}

fn set_secret(ss: &Ss, path: &str, secret: &[u8]) -> Result<(), i32> {
    let mut b = Body::new();
    b.structure(|w| {
        w.path(&ss.session);
        w.bytes(&[]);
        w.bytes(secret);
        w.str("application/octet-stream");
    });
    dbus(path, ITEM_IF, "SetSecret", "(oayays)", b.as_bytes())?;
    Ok(())
}

fn set_attrs(path: &str, attrs: &[(String, String)]) -> Result<(), i32> {
    let mut b = Body::new();
    b.str("org.freedesktop.Secret.Item");
    b.str("Attributes");
    b.variant_sig("a{ss}");
    b.dict_ss(attrs);
    dbus(path, PROPS, "Set", "ssv", b.as_bytes())?;
    Ok(())
}

struct Found {
    path: String,
    attrs: Vec<(String, String)>,
    secret: Vec<u8>,
}

fn load_found(ss: &Ss, path: &str, want_secret: bool) -> Result<Found, i32> {
    let attrs = attrs_of(path);
    let secret = if want_secret { secret_of(ss, path)? } else { Vec::new() };
    Ok(Found { path: path.to_string(), attrs, secret })
}

fn result_one(f: &Found, q: &Query) -> CFTypeRef {
    let n = u8::from(q.ret_data) + u8::from(q.ret_attrs) + u8::from(q.ret_ref) + u8::from(q.ret_persist);
    if n == 0 || (n == 1 && q.ret_persist) {
        return cf::data_new(f.path.as_bytes());
    }
    if n == 1 && q.ret_data {
        return cf::data_new(&f.secret);
    }
    if n == 1 && q.ret_ref {
        return external::alloc(TID_SEC_ITEM, &ITEM_VT, ItemRef { path: f.path.clone() });
    }
    let d = cf::dict_new();
    if q.ret_attrs || n != 1 {
        for (k, v) in &f.attrs {
            if k == "service" || k == "bundle" {
                continue;
            }
            let key = cf::str_new(k);
            let val = decode_val(v);
            cf::dict_set(d, key, val);
            cf::drop_cf(key);
            cf::drop_cf(val);
        }
    }
    if q.ret_data {
        let key = cf::str_new("v_Data");
        let val = cf::data_new(&f.secret);
        cf::dict_set(d, key, val);
        cf::drop_cf(key);
        cf::drop_cf(val);
    }
    if q.ret_persist {
        let key = cf::str_new("v_PersistentRef");
        let val = cf::data_new(f.path.as_bytes());
        cf::dict_set(d, key, val);
        cf::drop_cf(key);
        cf::drop_cf(val);
    }
    d
}

fn paths_for(ss: &Ss, q: &Query) -> Result<Vec<String>, i32> {
    if let Some(p) = &q.persistent {
        return Ok(vec![p.clone()]);
    }
    search_paths(ss, &q.attrs)
}

pub fn item_add(attrs: CFTypeRef, result: *mut CFTypeRef) -> i32 {
    let q = read_query(attrs);
    let Ok(ss) = open_ss() else { return NOT_AVAIL };
    let Ok(existing) = search_paths(&ss, &q.attrs) else { return NOT_AVAIL };
    if !existing.is_empty() {
        return DUP;
    }
    match create_item(&ss, &q.attrs, q.secret.as_deref().unwrap_or(&[]), false) {
        Ok(path) => {
            if !result.is_null() {
                let found = Found { path: path.clone(), attrs: q.attrs.clone(), secret: q.secret.clone().unwrap_or_default() };
                unsafe { *result = result_one(&found, &q) };
            }
            OK
        }
        Err(e) => e,
    }
}

pub fn item_copy(query: CFTypeRef, result: *mut CFTypeRef) -> i32 {
    let q = read_query(query);
    if std::env::var_os("OBUNTU_MAC_SEC_TRACE").is_some() {
        // Attribute names and values only: secret data (`v_Data`) is never printed.
        let keys: Vec<String> = cf::dict_items(query)
            .into_iter()
            .map(|(k, v)| {
                let name = cf::str_get(k).unwrap_or_default();
                let shown = if name == "v_Data" { "<secret>".to_string() } else { encode_val(v).unwrap_or_else(|| "?".into()) };
                format!("{name}={shown}")
            })
            .collect();
        eprintln!("obuntu-mac: [SecItemCopyMatching pid={} {}] {keys:?} limit_all={} data={} attrs={} ref={} persist={}", std::process::id(), crate::frameworks::objc::class_name_of_object(query as u64), q.limit_all, q.ret_data, q.ret_attrs, q.ret_ref, q.ret_persist);
    }
    let Ok(ss) = open_ss() else { return NOT_AVAIL };
    let paths = match paths_for(&ss, &q) {
        Ok(p) => p,
        Err(e) => return e,
    };
    if paths.is_empty() {
        return NOT_FOUND;
    }
    let want_secret = q.ret_data || (!q.ret_attrs && !q.ret_ref && !q.ret_persist);
    let use_paths: Vec<&String> = if q.limit_all { paths.iter().take(q.limit.unwrap_or(usize::MAX)).collect() } else { vec![&paths[0]] };
    let mut found = Vec::new();
    for p in use_paths {
        match load_found(&ss, p, want_secret || q.ret_data) {
            Ok(f) => found.push(f),
            Err(e) => return e,
        }
    }
    if !result.is_null() {
        unsafe {
            *result = if q.limit_all {
                let vals: Vec<_> = found.iter().map(|f| result_one(f, &q)).collect();
                let arr = cf::array_new(&vals);
                for v in vals {
                    cf::drop_cf(v);
                }
                arr
            } else {
                result_one(&found[0], &q)
            };
        }
    }
    OK
}

pub fn item_update(query: CFTypeRef, update: CFTypeRef) -> i32 {
    let q = read_query(query);
    let u = read_query(update);
    let Ok(ss) = open_ss() else { return NOT_AVAIL };
    let paths = match paths_for(&ss, &q) {
        Ok(p) if p.is_empty() => return NOT_FOUND,
        Ok(p) => p,
        Err(e) => return e,
    };
    for path in &paths {
        if let Some(secret) = &u.secret {
            if let Err(e) = set_secret(&ss, path, secret) {
                return e;
            }
        }
        if u.attrs.iter().any(|(k, _)| k != "service" && k != "bundle") {
            let mut attrs = attrs_of(path);
            for (k, v) in &u.attrs {
                if k == "service" || k == "bundle" {
                    continue;
                }
                if let Some(slot) = attrs.iter_mut().find(|(ek, _)| ek == k) {
                    slot.1 = v.clone();
                } else {
                    attrs.push((k.clone(), v.clone()));
                }
            }
            if !attrs.iter().any(|(k, _)| k == "service") {
                attrs.push(("service".into(), "obuntu-mac".into()));
            }
            if let Err(e) = set_attrs(path, &attrs) {
                return e;
            }
        }
    }
    OK
}

pub fn item_delete(query: CFTypeRef) -> i32 {
    let q = read_query(query);
    let Ok(ss) = open_ss() else { return NOT_AVAIL };
    let paths = match paths_for(&ss, &q) {
        Ok(p) if p.is_empty() => return NOT_FOUND,
        Ok(p) => p,
        Err(e) => return e,
    };
    for p in &paths {
        if let Err(e) = delete_path(p) {
            return e;
        }
    }
    OK
}

fn bytes_at(p: *const u8, n: u32) -> String {
    if p.is_null() || n == 0 {
        return String::new();
    }
    let s = unsafe { std::slice::from_raw_parts(p, n as usize) };
    String::from_utf8_lossy(s).into_owned()
}

fn password_query(service: &str, account: &str) -> CFTypeRef {
    let d = cf::dict_new();
    let put = |d: CFTypeRef, k: &str, v: CFTypeRef| {
        let key = cf::str_new(k);
        cf::dict_set(d, key, v);
        cf::drop_cf(key);
        cf::drop_cf(v);
    };
    put(d, "class", cf::str_new("genp"));
    if !service.is_empty() {
        put(d, "svce", cf::str_new(service));
    }
    if !account.is_empty() {
        put(d, "acct", cf::str_new(account));
    }
    put(d, "r_Data", cf::bool_new(true));
    d
}

fn copy_password(service: &str, account: &str, plen: *mut u32, pw: *mut *mut u8, item: *mut CFTypeRef) -> i32 {
    let q = password_query(service, account);
    let mut data = std::ptr::null();
    let rc = item_copy(q, &mut data);
    cf::drop_cf(q);
    if rc != OK {
        return rc;
    }
    let bytes = cf::data_get(data).unwrap_or_default();
    cf::drop_cf(data);
    if !plen.is_null() {
        unsafe { *plen = bytes.len() as u32 };
    }
    if !pw.is_null() {
        let buf = unsafe { malloc(bytes.len().max(1)) };
        if buf.is_null() {
            return super::ALLOC;
        }
        if !bytes.is_empty() {
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), buf, bytes.len()) };
        }
        unsafe { *pw = buf };
    }
    if !item.is_null() {
        let q = password_query(service, account);
        let mut r = std::ptr::null();
        let _ = item_copy_ref(&q, &mut r);
        cf::drop_cf(q);
        unsafe { *item = r };
    }
    OK
}

fn item_copy_ref(query: &CFTypeRef, out: *mut CFTypeRef) -> i32 {
    let mut qitems = cf::dict_items(*query);
    let d = cf::dict_new();
    for (k, v) in &qitems {
        cf::dict_set(d, *k, *v);
    }
    let rk = cf::str_new("r_Ref");
    let rv = cf::bool_new(true);
    cf::dict_set(d, rk, rv);
    cf::drop_cf(rk);
    cf::drop_cf(rv);
    let rd = cf::str_new("r_Data");
    cf::dict_set(d, rd, cf::bool_new(false));
    cf::drop_cf(rd);
    let rc = item_copy(d, out);
    cf::drop_cf(d);
    let _ = &mut qitems;
    rc
}

unsafe extern "C" fn sec_item_add(attrs: CFTypeRef, result: *mut CFTypeRef) -> i32 {
    item_add(attrs, result)
}
unsafe extern "C" fn sec_item_copy_matching(query: CFTypeRef, result: *mut CFTypeRef) -> i32 {
    item_copy(query, result)
}
unsafe extern "C" fn sec_item_update(query: CFTypeRef, attrs: CFTypeRef) -> i32 {
    item_update(query, attrs)
}
unsafe extern "C" fn sec_item_delete(query: CFTypeRef) -> i32 {
    item_delete(query)
}
unsafe extern "C" fn sec_random_copy_bytes(_rnd: *mut u8, count: usize, bytes: *mut u8) -> i32 {
    if bytes.is_null() && count > 0 {
        return PARAM;
    }
    if count == 0 {
        return OK;
    }
    let mut off = 0;
    while off < count {
        let n = unsafe { getrandom(bytes.add(off), count - off, 0) };
        if n < 0 {
            return NOT_AVAIL;
        }
        off += n as usize;
    }
    OK
}
extern "C" {
    fn getrandom(buf: *mut u8, buflen: usize, flags: u32) -> isize;
}

unsafe extern "C" fn sec_keychain_copy_default(out: *mut CFTypeRef) -> i32 {
    if out.is_null() {
        return PARAM;
    }
    unsafe { *out = external::alloc(TID_SEC_KEYCHAIN, &KC_VT, Kc) };
    OK
}
unsafe extern "C" fn sec_keychain_get_status(_kc: CFTypeRef, status: *mut u32) -> i32 {
    if open_ss().is_err() {
        return NOT_AVAIL;
    }
    if !status.is_null() {
        unsafe { *status = 1 | 2 | 4 };
    }
    OK
}
unsafe extern "C" fn sec_keychain_set_interaction(allow: u8) -> i32 {
    INTERACT_OK.store(allow != 0, Ordering::Relaxed);
    OK
}
unsafe extern "C" fn sec_keychain_get_interaction(state: *mut u8) -> i32 {
    if !state.is_null() {
        unsafe { *state = u8::from(INTERACT_OK.load(Ordering::Relaxed)) };
    }
    OK
}
unsafe extern "C" fn sec_keychain_find_generic(_kc: CFTypeRef, slen: u32, service: *const u8, alen: u32, account: *const u8, plen: *mut u32, pw: *mut *mut u8, item: *mut CFTypeRef) -> i32 {
    copy_password(&bytes_at(service, slen), &bytes_at(account, alen), plen, pw, item)
}
unsafe extern "C" fn sec_keychain_add_generic(_kc: CFTypeRef, slen: u32, service: *const u8, alen: u32, account: *const u8, plen: u32, pw: *const u8, item: *mut CFTypeRef) -> i32 {
    let d = password_query(&bytes_at(service, slen), &bytes_at(account, alen));
    let secret = if pw.is_null() { Vec::new() } else { unsafe { std::slice::from_raw_parts(pw, plen as usize) }.to_vec() };
    let data = cf::data_new(&secret);
    let key = cf::str_new("v_Data");
    cf::dict_set(d, key, data);
    cf::drop_cf(key);
    cf::drop_cf(data);
    let mut out = std::ptr::null();
    let rc = item_add(d, &mut out);
    cf::drop_cf(d);
    if !item.is_null() {
        unsafe { *item = out };
    } else {
        cf::drop_cf(out);
    }
    rc
}
unsafe extern "C" fn sec_keychain_item_free_content(_attrs: *mut u8, data: *mut u8) -> i32 {
    if !data.is_null() {
        unsafe { free(data) };
    }
    OK
}
unsafe extern "C" fn sec_keychain_item_delete(item: CFTypeRef) -> i32 {
    let Some(i) = external::borrow::<ItemRef>(item, TID_SEC_ITEM) else { return PARAM };
    delete_path(&i.path).err().unwrap_or(OK)
}
unsafe extern "C" fn sec_keychain_item_copy_keychain(_item: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    sec_keychain_copy_default(out)
}
unsafe extern "C" fn sec_keychain_add_callback(_cb: *const u8, _mask: u32, _ctx: *mut u8) -> i32 {
    OK
}

#[repr(C)]
struct KcAttr {
    tag: u32,
    length: u32,
    data: *const u8,
}
#[repr(C)]
struct KcAttrList {
    count: u32,
    attr: *const KcAttr,
}
unsafe extern "C" fn sec_keychain_item_create_from_content(class: u32, list: *const KcAttrList, length: u32, data: *const u8, _kc: CFTypeRef, _access: CFTypeRef, item: *mut CFTypeRef) -> i32 {
    let d = cf::dict_new();
    let put = |d: CFTypeRef, k: &str, v: CFTypeRef| {
        let key = cf::str_new(k);
        cf::dict_set(d, key, v);
        cf::drop_cf(key);
        cf::drop_cf(v);
    };
    let class_s = match class {
        0x696e6574 => "inet",
        0x6b657973 => "keys",
        0x63657274 => "cert",
        _ => "genp",
    };
    put(d, "class", cf::str_new(class_s));
    if !list.is_null() {
        let list = unsafe { &*list };
        if !list.attr.is_null() {
            for i in 0..list.count as usize {
                let a = unsafe { &*list.attr.add(i) };
                let tag = String::from_utf8_lossy(&a.tag.to_be_bytes()).into_owned();
                let raw = if a.data.is_null() { &[] } else { unsafe { std::slice::from_raw_parts(a.data, a.length as usize) } };
                put(d, &tag, cf::str_new(&String::from_utf8_lossy(raw)));
            }
        }
    }
    if !data.is_null() {
        put(d, "v_Data", cf::data_new(unsafe { std::slice::from_raw_parts(data, length as usize) }));
    }
    let mut out = std::ptr::null();
    let rc = item_add(d, &mut out);
    cf::drop_cf(d);
    if !item.is_null() {
        unsafe { *item = out };
    } else {
        cf::drop_cf(out);
    }
    rc
}

unsafe extern "C" fn sec_item_import(data: CFTypeRef, _name: CFTypeRef, _fmt: *mut u32, _typ: *mut u32, _flags: u32, _params: *const u8, _kc: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    let Some(bytes) = cf::data_get(data) else { return PARAM };
    if let Some(cert) = cert_from_der(bytes.clone()) {
        if !out.is_null() {
            let arr = cf::array_new(&[cert]);
            unsafe { *out = arr };
        }
        cf::drop_cf(cert);
        return OK;
    }
    if let Some(key) = super::key::from_parts(&bytes, "", "", 0) {
        let obj = super::key::wrap(key);
        if !out.is_null() {
            unsafe { *out = cf::array_new(&[obj]) };
        }
        cf::drop_cf(obj);
        return OK;
    }
    DECODE
}
unsafe extern "C" fn sec_identity_copy_preferred(_name: CFTypeRef, _usage: CFTypeRef, _issuers: CFTypeRef) -> CFTypeRef {
    std::ptr::null()
}
unsafe extern "C" fn sec_identity_copy_certificate(id: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    let Some(i) = external::borrow::<Identity>(id, TID_SEC_IDENTITY) else { return PARAM };
    if !out.is_null() {
        unsafe { *out = cf::keep(i.cert) };
    }
    OK
}
unsafe extern "C" fn sec_identity_copy_private_key(id: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    let Some(i) = external::borrow::<Identity>(id, TID_SEC_IDENTITY) else { return PARAM };
    if !out.is_null() {
        unsafe { *out = cf::keep(i.key) };
    }
    OK
}

pub(super) fn lookup(n: &str) -> Option<u64> {
    Some(match n {
        "SecItemAdd" => sec_item_add as u64,
        "SecItemCopyMatching" => sec_item_copy_matching as u64,
        "SecItemUpdate" => sec_item_update as u64,
        "SecItemDelete" => sec_item_delete as u64,
        "SecItemImport" => sec_item_import as u64,
        "SecRandomCopyBytes" => sec_random_copy_bytes as u64,
        "SecKeychainCopyDefault" => sec_keychain_copy_default as u64,
        "SecKeychainGetStatus" => sec_keychain_get_status as u64,
        "SecKeychainSetUserInteractionAllowed" => sec_keychain_set_interaction as u64,
        "SecKeychainGetUserInteractionAllowed" => sec_keychain_get_interaction as u64,
        "SecKeychainFindGenericPassword" => sec_keychain_find_generic as u64,
        "SecKeychainAddGenericPassword" => sec_keychain_add_generic as u64,
        "SecKeychainItemFreeContent" => sec_keychain_item_free_content as u64,
        "SecKeychainItemDelete" => sec_keychain_item_delete as u64,
        "SecKeychainItemCopyKeychain" => sec_keychain_item_copy_keychain as u64,
        "SecKeychainItemCreateFromContent" => sec_keychain_item_create_from_content as u64,
        "SecKeychainAddCallback" => sec_keychain_add_callback as u64,
        "SecIdentityCopyPreferred" => sec_identity_copy_preferred as u64,
        "SecIdentityCopyCertificate" => sec_identity_copy_certificate as u64,
        "SecIdentityCopyPrivateKey" => sec_identity_copy_private_key as u64,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(d: CFTypeRef, k: &str, v: CFTypeRef) {
        let key = cf::str_new(k);
        cf::dict_set(d, key, v);
        cf::drop_cf(key);
        cf::drop_cf(v);
    }
    fn test_query(with_secret: Option<&[u8]>, ret_data: bool) -> CFTypeRef {
        let d = cf::dict_new();
        put(d, "class", cf::str_new("genp"));
        put(d, "svce", cf::str_new("obuntu-mac-test"));
        put(d, "acct", cf::str_new("obuntu-mac-test"));
        put(d, "labl", cf::str_new("obuntu-mac-test"));
        if let Some(s) = with_secret {
            put(d, "v_Data", cf::data_new(s));
        }
        if ret_data {
            put(d, "r_Data", cf::bool_new(true));
        }
        d
    }

    #[test]
    fn secret_service_add_find_update_delete() {
        let stale = test_query(None, false);
        let _ = item_delete(stale);
        cf::drop_cf(stale);
        let add = test_query(Some(b"pw-1"), false);
        let mut out = std::ptr::null();
        let rc = item_add(add, &mut out);
        cf::drop_cf(add);
        cf::drop_cf(out);
        assert_eq!(rc, OK, "SecItemAdd");
        let q = test_query(None, true);
        let mut got = std::ptr::null();
        assert_eq!(item_copy(q, &mut got), OK);
        assert_eq!(cf::data_get(got).unwrap(), b"pw-1");
        cf::drop_cf(got);
        cf::drop_cf(q);
        let query = test_query(None, false);
        let upd = cf::dict_new();
        put(upd, "v_Data", cf::data_new(b"pw-2"));
        assert_eq!(item_update(query, upd), OK);
        cf::drop_cf(query);
        cf::drop_cf(upd);
        let q = test_query(None, true);
        let mut got = std::ptr::null();
        assert_eq!(item_copy(q, &mut got), OK);
        assert_eq!(cf::data_get(got).unwrap(), b"pw-2");
        cf::drop_cf(got);
        cf::drop_cf(q);
        let del = test_query(None, false);
        assert_eq!(item_delete(del), OK);
        cf::drop_cf(del);
        let q = test_query(None, true);
        assert_eq!(item_copy(q, std::ptr::null_mut()), NOT_FOUND);
        cf::drop_cf(q);
    }

    #[test]
    fn random_bytes_are_not_zero() {
        let mut b = [0u8; 32];
        assert_eq!(unsafe { sec_random_copy_bytes(std::ptr::null_mut(), 32, b.as_mut_ptr()) }, 0);
        assert!(b.iter().any(|x| *x != 0));
    }
}
