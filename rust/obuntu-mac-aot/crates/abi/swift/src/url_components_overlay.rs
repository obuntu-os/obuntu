//! Swift Foundation overlay for `URLComponents` and `URLQueryItem`.
//!
//! Both are resilient value types, so client code only sees them through metadata and value
//! witnesses. Each value is one strong reference to an immutable-by-convention
//! `NSURLComponents` / `NSURLQueryItem` payload object (class-reference value witnesses retain on
//! copy and release on destroy, and a null reference is `Optional.none`). Mutating accessors
//! clone the object, change the clone and swap it in, which gives exact value semantics even
//! when the old reference is shared by other copies.

use crate::foundation_overlay::SwiftURL;
use crate::heap::{swift_bridgeObjectRelease, swift_release, SwiftHeapObject};
use crate::metadata::{
    alloc_nominal_descriptor, alloc_type_metadata_with_vwt_args, make_class_existential_vwt,
    register_mangled_type, MetadataResponse, KIND_STRUCT,
};
use crate::stdlib::{empty_array_storage_ptr, swift_allocate_uninitialized_array, SwiftString};
use crate::swiftcc::SwiftFrame;
use obuntu_abi_foundation::init_foundation_classes;
use obuntu_abi_foundation::url_components::{
    decoded, encoded, nsurlcomponents_get, nsurlcomponents_new, nsurlqueryitem_get,
    nsurlqueryitem_new, percent_decode, percent_encode, Allowed, QueryItem, UrlComponents,
};
use obuntu_abi_foundation::url_date::nsurl_from_string;
use obuntu_abi_objc::runtime::{is_objc_instance, objc_release};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::OnceLock;

struct OverlayTypes {
    components: (*const c_void, *const c_void),
    query_item: (*const c_void, *const c_void),
}

// SAFETY: metadata and descriptors are immutable, process-lifetime allocations.
unsafe impl Send for OverlayTypes {}
unsafe impl Sync for OverlayTypes {}

fn make_ref_struct(mangled: &str, name: &'static str) -> (*const c_void, *const c_void) {
    let desc = alloc_nominal_descriptor(0x0000_0051, name) as *const c_void;
    let meta = alloc_type_metadata_with_vwt_args(make_class_existential_vwt(8), KIND_STRUCT, desc, [0; 4]);
    register_mangled_type(mangled, meta);
    (meta, desc)
}

fn types() -> &'static OverlayTypes {
    static T: OnceLock<OverlayTypes> = OnceLock::new();
    T.get_or_init(|| OverlayTypes {
        components: make_ref_struct("10Foundation13URLComponentsV", "URLComponents"),
        query_item: make_ref_struct("10Foundation12URLQueryItemV", "URLQueryItem"),
    })
}

extern "C" fn ma_url_components(_request: usize) -> MetadataResponse {
    MetadataResponse { value: types().components.0, state: 0 }
}

extern "C" fn ma_url_query_item(_request: usize) -> MetadataResponse {
    MetadataResponse { value: types().query_item.0, state: 0 }
}

// --- Frame helpers ---

fn valid_ptr(p: u64) -> bool {
    p >= 0x1000 && p < 0x0000_8000_0000_0000 && p & 7 == 0
}

fn arg_string(f: &SwiftFrame, idx: usize) -> SwiftString {
    SwiftString { count_and_flags: f.arg(idx), object: f.arg(idx + 1) }
}

/// Decodes a `String?` passed in two registers (`(0, 0)` is `nil`).
fn arg_opt_string(f: &SwiftFrame, idx: usize) -> Option<String> {
    let s = arg_string(f, idx);
    if s.count_and_flags == 0 && s.object == 0 {
        None
    } else {
        Some(s.to_utf8_string())
    }
}

/// Releases an owned (`__owned`) `String` argument once its contents have been copied.
fn release_owned_string(f: &SwiftFrame, idx: usize) {
    let obj = f.arg(idx + 1);
    if obj != 0 {
        swift_bridgeObjectRelease(obj as *mut c_void);
    }
}

fn ret_string(f: &mut SwiftFrame, s: &str) {
    let out = SwiftString::from_bytes(s.as_bytes());
    f.ret2(out.count_and_flags, out.object);
}

fn ret_opt_string(f: &mut SwiftFrame, s: Option<String>) {
    match s {
        Some(s) => ret_string(f, &s),
        None => f.ret2(0, 0),
    }
}

fn self_object(f: &SwiftFrame) -> *mut c_void {
    if !valid_ptr(f.self_) {
        return std::ptr::null_mut();
    }
    unsafe { *(f.self_ as *const *mut c_void) }
}

fn self_components(f: &SwiftFrame) -> UrlComponents {
    nsurlcomponents_get(self_object(f)).unwrap_or_default()
}

fn self_query_item(f: &SwiftFrame) -> QueryItem {
    nsurlqueryitem_get(self_object(f)).unwrap_or_default()
}

/// Replaces `*self` with a fresh object built from the mutated copy, releasing the old one.
fn replace_self(f: &SwiftFrame, new_obj: *mut c_void) {
    if !valid_ptr(f.self_) {
        return;
    }
    let slot = f.self_ as *mut *mut c_void;
    let old = unsafe { std::ptr::replace(slot, new_obj) };
    if !old.is_null() && is_objc_instance(old) {
        objc_release(old);
    }
}

fn mutate_components(f: &SwiftFrame, change: impl FnOnce(&mut UrlComponents)) {
    let mut c = self_components(f);
    change(&mut c);
    replace_self(f, nsurlcomponents_new(c));
}

// --- URLComponents initialisers ---

extern "C" fn body_uc_init(f: &mut SwiftFrame) {
    init_foundation_classes();
    f.write_indirect_u64(nsurlcomponents_new(UrlComponents::default()) as u64);
}

fn write_parsed(f: &mut SwiftFrame, text: Option<String>, encode_invalid: bool) {
    init_foundation_classes();
    let obj = text
        .and_then(|t| UrlComponents::parse(&t, encode_invalid))
        .map(nsurlcomponents_new)
        .unwrap_or(std::ptr::null_mut());
    f.write_indirect_u64(obj as u64);
}

extern "C" fn body_uc_init_string(f: &mut SwiftFrame) {
    let text = arg_string(f, 0).to_utf8_string();
    write_parsed(f, Some(text), false);
}

extern "C" fn body_uc_init_string_encoding(f: &mut SwiftFrame) {
    let text = arg_string(f, 0).to_utf8_string();
    let encode = f.arg(2) & 1 != 0;
    write_parsed(f, Some(text), encode);
}

/// `init?(url: __shared URL, resolvingAgainstBaseURL: Bool)`: the URL arrives by address.
extern "C" fn body_uc_init_url(f: &mut SwiftFrame) {
    let raw = f.arg(0);
    let nsurl = if is_objc_instance(raw as *const c_void) {
        raw as *mut c_void
    } else if valid_ptr(raw) {
        unsafe { *(raw as *const *mut c_void) }
    } else {
        std::ptr::null_mut()
    };
    let text = (!nsurl.is_null()).then(|| SwiftURL { nsurl }.absolute_string());
    write_parsed(f, text, false);
}

// --- URLComponents whole-value accessors ---

extern "C" fn body_uc_string(f: &mut SwiftFrame) {
    let s = self_components(f).string();
    ret_opt_string(f, s);
}

extern "C" fn body_uc_url(f: &mut SwiftFrame) {
    let url = self_components(f).string().map(|s| nsurl_from_string(&s)).unwrap_or(std::ptr::null_mut());
    f.write_indirect_u64(url as u64);
}

// --- Optional text components ---

macro_rules! text_component {
    ($get:ident, $set:ident, $get_enc:ident, $set_enc:ident, $field:ident, $allowed:expr) => {
        extern "C" fn $get(f: &mut SwiftFrame) {
            let v = decoded(&self_components(f).$field);
            ret_opt_string(f, v);
        }
        extern "C" fn $set(f: &mut SwiftFrame) {
            let v = arg_opt_string(f, 0);
            release_owned_string(f, 0);
            mutate_components(f, |c| c.$field = encoded(v.as_deref(), $allowed));
        }
        extern "C" fn $get_enc(f: &mut SwiftFrame) {
            let v = self_components(f).$field;
            ret_opt_string(f, v);
        }
        extern "C" fn $set_enc(f: &mut SwiftFrame) {
            let v = arg_opt_string(f, 0);
            release_owned_string(f, 0);
            mutate_components(f, |c| c.$field = v);
        }
    };
}

text_component!(body_uc_user, body_uc_set_user, body_uc_user_enc, body_uc_set_user_enc, user, Allowed::User);
text_component!(body_uc_password, body_uc_set_password, body_uc_password_enc, body_uc_set_password_enc, password, Allowed::Password);
text_component!(body_uc_host, body_uc_set_host, body_uc_host_enc, body_uc_set_host_enc, host, Allowed::Host);
text_component!(body_uc_query, body_uc_set_query, body_uc_query_enc, body_uc_set_query_enc, query, Allowed::Query);
text_component!(body_uc_fragment, body_uc_set_fragment, body_uc_fragment_enc, body_uc_set_fragment_enc, fragment, Allowed::Fragment);

extern "C" fn body_uc_scheme(f: &mut SwiftFrame) {
    let v = self_components(f).scheme;
    ret_opt_string(f, v);
}

extern "C" fn body_uc_set_scheme(f: &mut SwiftFrame) {
    let v = arg_opt_string(f, 0);
    release_owned_string(f, 0);
    mutate_components(f, |c| c.scheme = v);
}

// --- path (non-optional) ---

fn decoded_path(c: &UrlComponents) -> String {
    percent_decode(&c.path).unwrap_or_else(|| c.path.clone())
}

extern "C" fn body_uc_path(f: &mut SwiftFrame) {
    let p = decoded_path(&self_components(f));
    ret_string(f, &p);
}

extern "C" fn body_uc_set_path(f: &mut SwiftFrame) {
    let p = arg_string(f, 0).to_utf8_string();
    release_owned_string(f, 0);
    mutate_components(f, |c| c.path = percent_encode(&p, Allowed::Path));
}

extern "C" fn body_uc_path_enc(f: &mut SwiftFrame) {
    let p = self_components(f).path;
    ret_string(f, &p);
}

extern "C" fn body_uc_set_path_enc(f: &mut SwiftFrame) {
    let p = arg_string(f, 0).to_utf8_string();
    release_owned_string(f, 0);
    mutate_components(f, |c| c.path = p);
}

/// Yield-once coroutine frame stored in the caller's fixed-size coroutine buffer.
#[repr(C)]
struct PathModifyFrame {
    self_slot: *mut *mut c_void,
    value: *mut SwiftString,
}

/// Resumes a `path` `_modify` access: writes the (possibly changed) string back into `self`.
extern "C" fn uc_path_modify_resume(buffer: *mut c_void, _is_abort: bool) {
    if buffer.is_null() {
        return;
    }
    let frame = unsafe { std::ptr::read(buffer as *const PathModifyFrame) };
    if frame.value.is_null() {
        return;
    }
    let value = unsafe { Box::from_raw(frame.value) };
    let text = value.to_utf8_string();
    if value.object != 0 {
        swift_bridgeObjectRelease(value.object as *mut c_void);
    }
    if frame.self_slot.is_null() {
        return;
    }
    let old = unsafe { *frame.self_slot };
    let mut c = nsurlcomponents_get(old).unwrap_or_default();
    c.path = percent_encode(&text, Allowed::Path);
    unsafe { *frame.self_slot = nsurlcomponents_new(c) };
    if !old.is_null() && is_objc_instance(old) {
        objc_release(old);
    }
}

/// `path { _modify }`: `x0`/`rdi` is the coroutine buffer; yields the address of a `String`.
extern "C" fn body_uc_path_modify(f: &mut SwiftFrame) {
    let buffer = f.arg(0) as *mut PathModifyFrame;
    let current = decoded_path(&self_components(f));
    let value = Box::into_raw(Box::new(SwiftString::from_bytes(current.as_bytes())));
    if valid_ptr(buffer as u64) {
        let slot = if valid_ptr(f.self_) { f.self_ as *mut *mut c_void } else { std::ptr::null_mut() };
        unsafe { std::ptr::write(buffer, PathModifyFrame { self_slot: slot, value }) };
    }
    f.ret2(uc_path_modify_resume as *const () as u64, value as u64);
}

// --- port: Int? travels as (value, isNil) ---

extern "C" fn body_uc_port(f: &mut SwiftFrame) {
    match self_components(f).port {
        Some(p) => f.ret2(p as u64, 0),
        None => f.ret2(0, 1),
    }
}

extern "C" fn body_uc_set_port(f: &mut SwiftFrame) {
    let port = if f.arg(1) & 1 != 0 { None } else { Some(f.arg(0) as i64) };
    mutate_components(f, |c| c.port = port);
}

// --- queryItems: [URLQueryItem]? is one (nullable) array storage reference ---

fn query_items_to_array(items: Option<Vec<QueryItem>>) -> u64 {
    let Some(items) = items else { return 0 };
    if items.is_empty() {
        return empty_array_storage_ptr() as u64;
    }
    let res = swift_allocate_uninitialized_array(items.len(), types().query_item.0);
    if !res.elem_ptr.is_null() {
        let dst = res.elem_ptr as *mut *mut c_void;
        for (i, item) in items.into_iter().enumerate() {
            unsafe { *dst.add(i) = nsurlqueryitem_new(item) };
        }
    }
    res.array_storage as u64
}

/// Reads and consumes an owned `[URLQueryItem]?` argument.
fn take_query_items_arg(storage: u64) -> Option<Vec<QueryItem>> {
    if storage == 0 {
        return None;
    }
    if storage == empty_array_storage_ptr() as u64 || !valid_ptr(storage) {
        return Some(Vec::new());
    }
    let count = unsafe { *((storage + 16) as *const usize) }.min(1 << 20);
    let elems = (storage + 32) as *const *mut c_void;
    let items = (0..count).filter_map(|i| nsurlqueryitem_get(unsafe { *elems.add(i) })).collect();
    swift_release(storage as *mut SwiftHeapObject);
    Some(items)
}

extern "C" fn body_uc_query_items(f: &mut SwiftFrame) {
    let arr = query_items_to_array(self_components(f).query_items(true));
    f.ret1(arr);
}

extern "C" fn body_uc_set_query_items(f: &mut SwiftFrame) {
    let items = take_query_items_arg(f.arg(0));
    mutate_components(f, |c| c.set_query_items(items.as_deref(), true));
}

extern "C" fn body_uc_query_items_enc(f: &mut SwiftFrame) {
    let arr = query_items_to_array(self_components(f).query_items(false));
    f.ret1(arr);
}

extern "C" fn body_uc_set_query_items_enc(f: &mut SwiftFrame) {
    let items = take_query_items_arg(f.arg(0));
    mutate_components(f, |c| c.set_query_items(items.as_deref(), false));
}

// --- URLQueryItem ---

extern "C" fn body_qi_init(f: &mut SwiftFrame) {
    init_foundation_classes();
    let name = arg_string(f, 0).to_utf8_string();
    let value = arg_opt_string(f, 2);
    f.write_indirect_u64(nsurlqueryitem_new(QueryItem { name, value }) as u64);
}

extern "C" fn body_qi_name(f: &mut SwiftFrame) {
    let n = self_query_item(f).name;
    ret_string(f, &n);
}

extern "C" fn body_qi_set_name(f: &mut SwiftFrame) {
    let name = arg_string(f, 0).to_utf8_string();
    release_owned_string(f, 0);
    let mut q = self_query_item(f);
    q.name = name;
    replace_self(f, nsurlqueryitem_new(q));
}

extern "C" fn body_qi_value(f: &mut SwiftFrame) {
    let v = self_query_item(f).value;
    ret_opt_string(f, v);
}

extern "C" fn body_qi_set_value(f: &mut SwiftFrame) {
    let value = arg_opt_string(f, 0);
    release_owned_string(f, 0);
    let mut q = self_query_item(f);
    q.value = value;
    replace_self(f, nsurlqueryitem_new(q));
}

crate::swift_entry!(obuntu_aot_uc_init, body_uc_init);
crate::swift_entry!(obuntu_aot_uc_init_string, body_uc_init_string);
crate::swift_entry!(obuntu_aot_uc_init_string_encoding, body_uc_init_string_encoding);
crate::swift_entry!(obuntu_aot_uc_init_url, body_uc_init_url);
crate::swift_entry!(obuntu_aot_uc_string, body_uc_string);
crate::swift_entry!(obuntu_aot_uc_url, body_uc_url);
crate::swift_entry!(obuntu_aot_uc_scheme, body_uc_scheme);
crate::swift_entry!(obuntu_aot_uc_set_scheme, body_uc_set_scheme);
crate::swift_entry!(obuntu_aot_uc_user, body_uc_user);
crate::swift_entry!(obuntu_aot_uc_set_user, body_uc_set_user);
crate::swift_entry!(obuntu_aot_uc_user_enc, body_uc_user_enc);
crate::swift_entry!(obuntu_aot_uc_set_user_enc, body_uc_set_user_enc);
crate::swift_entry!(obuntu_aot_uc_password, body_uc_password);
crate::swift_entry!(obuntu_aot_uc_set_password, body_uc_set_password);
crate::swift_entry!(obuntu_aot_uc_password_enc, body_uc_password_enc);
crate::swift_entry!(obuntu_aot_uc_set_password_enc, body_uc_set_password_enc);
crate::swift_entry!(obuntu_aot_uc_host, body_uc_host);
crate::swift_entry!(obuntu_aot_uc_set_host, body_uc_set_host);
crate::swift_entry!(obuntu_aot_uc_host_enc, body_uc_host_enc);
crate::swift_entry!(obuntu_aot_uc_set_host_enc, body_uc_set_host_enc);
crate::swift_entry!(obuntu_aot_uc_query, body_uc_query);
crate::swift_entry!(obuntu_aot_uc_set_query, body_uc_set_query);
crate::swift_entry!(obuntu_aot_uc_query_enc, body_uc_query_enc);
crate::swift_entry!(obuntu_aot_uc_set_query_enc, body_uc_set_query_enc);
crate::swift_entry!(obuntu_aot_uc_fragment, body_uc_fragment);
crate::swift_entry!(obuntu_aot_uc_set_fragment, body_uc_set_fragment);
crate::swift_entry!(obuntu_aot_uc_fragment_enc, body_uc_fragment_enc);
crate::swift_entry!(obuntu_aot_uc_set_fragment_enc, body_uc_set_fragment_enc);
crate::swift_entry!(obuntu_aot_uc_path, body_uc_path);
crate::swift_entry!(obuntu_aot_uc_set_path, body_uc_set_path);
crate::swift_entry!(obuntu_aot_uc_path_enc, body_uc_path_enc);
crate::swift_entry!(obuntu_aot_uc_set_path_enc, body_uc_set_path_enc);
crate::swift_entry!(obuntu_aot_uc_path_modify, body_uc_path_modify);
crate::swift_entry!(obuntu_aot_uc_port, body_uc_port);
crate::swift_entry!(obuntu_aot_uc_set_port, body_uc_set_port);
crate::swift_entry!(obuntu_aot_uc_query_items, body_uc_query_items);
crate::swift_entry!(obuntu_aot_uc_set_query_items, body_uc_set_query_items);
crate::swift_entry!(obuntu_aot_uc_query_items_enc, body_uc_query_items_enc);
crate::swift_entry!(obuntu_aot_uc_set_query_items_enc, body_uc_set_query_items_enc);
crate::swift_entry!(obuntu_aot_qi_init, body_qi_init);
crate::swift_entry!(obuntu_aot_qi_name, body_qi_name);
crate::swift_entry!(obuntu_aot_qi_set_name, body_qi_set_name);
crate::swift_entry!(obuntu_aot_qi_value, body_qi_value);
crate::swift_entry!(obuntu_aot_qi_set_value, body_qi_set_value);

pub fn register_url_components_symbols(syms: &mut HashMap<&'static str, usize>) {
    let t = types();
    syms.insert("_$s10Foundation13URLComponentsVMa", ma_url_components as *const () as usize);
    syms.insert("_$s10Foundation13URLComponentsVMn", t.components.1 as usize);
    syms.insert("_$s10Foundation13URLComponentsVN", t.components.0 as usize);
    syms.insert("_$s10Foundation12URLQueryItemVMa", ma_url_query_item as *const () as usize);
    syms.insert("_$s10Foundation12URLQueryItemVMn", t.query_item.1 as usize);
    syms.insert("_$s10Foundation12URLQueryItemVN", t.query_item.0 as usize);
    let entries: &[(&'static str, usize)] = &[
        ("_$s10Foundation13URLComponentsVACycfC", crate::swift_entry_addr!(obuntu_aot_uc_init)),
        ("_$s10Foundation13URLComponentsV6stringACSgSSh_tcfC", crate::swift_entry_addr!(obuntu_aot_uc_init_string)),
        ("_$s10Foundation13URLComponentsV6stringACSgSS_tcfC", crate::swift_entry_addr!(obuntu_aot_uc_init_string)),
        ("_$s10Foundation13URLComponentsV6string25encodingInvalidCharactersACSgSSh_SbtcfC", crate::swift_entry_addr!(obuntu_aot_uc_init_string_encoding)),
        ("_$s10Foundation13URLComponentsV3url23resolvingAgainstBaseURLACSgAA0G0Vh_SbtcfC", crate::swift_entry_addr!(obuntu_aot_uc_init_url)),
        ("_$s10Foundation13URLComponentsV3url23resolvingAgainstBaseURLACSgAA0G0V_SbtcfC", crate::swift_entry_addr!(obuntu_aot_uc_init_url)),
        ("_$s10Foundation13URLComponentsV6stringSSSgvg", crate::swift_entry_addr!(obuntu_aot_uc_string)),
        ("_$s10Foundation13URLComponentsV3urlAA3URLVSgvg", crate::swift_entry_addr!(obuntu_aot_uc_url)),
        ("_$s10Foundation13URLComponentsV6schemeSSSgvg", crate::swift_entry_addr!(obuntu_aot_uc_scheme)),
        ("_$s10Foundation13URLComponentsV6schemeSSSgvs", crate::swift_entry_addr!(obuntu_aot_uc_set_scheme)),
        ("_$s10Foundation13URLComponentsV4userSSSgvg", crate::swift_entry_addr!(obuntu_aot_uc_user)),
        ("_$s10Foundation13URLComponentsV4userSSSgvs", crate::swift_entry_addr!(obuntu_aot_uc_set_user)),
        ("_$s10Foundation13URLComponentsV18percentEncodedUserSSSgvg", crate::swift_entry_addr!(obuntu_aot_uc_user_enc)),
        ("_$s10Foundation13URLComponentsV18percentEncodedUserSSSgvs", crate::swift_entry_addr!(obuntu_aot_uc_set_user_enc)),
        ("_$s10Foundation13URLComponentsV8passwordSSSgvg", crate::swift_entry_addr!(obuntu_aot_uc_password)),
        ("_$s10Foundation13URLComponentsV8passwordSSSgvs", crate::swift_entry_addr!(obuntu_aot_uc_set_password)),
        ("_$s10Foundation13URLComponentsV22percentEncodedPasswordSSSgvg", crate::swift_entry_addr!(obuntu_aot_uc_password_enc)),
        ("_$s10Foundation13URLComponentsV22percentEncodedPasswordSSSgvs", crate::swift_entry_addr!(obuntu_aot_uc_set_password_enc)),
        ("_$s10Foundation13URLComponentsV4hostSSSgvg", crate::swift_entry_addr!(obuntu_aot_uc_host)),
        ("_$s10Foundation13URLComponentsV4hostSSSgvs", crate::swift_entry_addr!(obuntu_aot_uc_set_host)),
        ("_$s10Foundation13URLComponentsV18percentEncodedHostSSSgvg", crate::swift_entry_addr!(obuntu_aot_uc_host_enc)),
        ("_$s10Foundation13URLComponentsV18percentEncodedHostSSSgvs", crate::swift_entry_addr!(obuntu_aot_uc_set_host_enc)),
        ("_$s10Foundation13URLComponentsV5querySSSgvg", crate::swift_entry_addr!(obuntu_aot_uc_query)),
        ("_$s10Foundation13URLComponentsV5querySSSgvs", crate::swift_entry_addr!(obuntu_aot_uc_set_query)),
        ("_$s10Foundation13URLComponentsV19percentEncodedQuerySSSgvg", crate::swift_entry_addr!(obuntu_aot_uc_query_enc)),
        ("_$s10Foundation13URLComponentsV19percentEncodedQuerySSSgvs", crate::swift_entry_addr!(obuntu_aot_uc_set_query_enc)),
        ("_$s10Foundation13URLComponentsV8fragmentSSSgvg", crate::swift_entry_addr!(obuntu_aot_uc_fragment)),
        ("_$s10Foundation13URLComponentsV8fragmentSSSgvs", crate::swift_entry_addr!(obuntu_aot_uc_set_fragment)),
        ("_$s10Foundation13URLComponentsV22percentEncodedFragmentSSSgvg", crate::swift_entry_addr!(obuntu_aot_uc_fragment_enc)),
        ("_$s10Foundation13URLComponentsV22percentEncodedFragmentSSSgvs", crate::swift_entry_addr!(obuntu_aot_uc_set_fragment_enc)),
        ("_$s10Foundation13URLComponentsV4pathSSvg", crate::swift_entry_addr!(obuntu_aot_uc_path)),
        ("_$s10Foundation13URLComponentsV4pathSSvs", crate::swift_entry_addr!(obuntu_aot_uc_set_path)),
        ("_$s10Foundation13URLComponentsV4pathSSvM", crate::swift_entry_addr!(obuntu_aot_uc_path_modify)),
        ("_$s10Foundation13URLComponentsV18percentEncodedPathSSvg", crate::swift_entry_addr!(obuntu_aot_uc_path_enc)),
        ("_$s10Foundation13URLComponentsV18percentEncodedPathSSvs", crate::swift_entry_addr!(obuntu_aot_uc_set_path_enc)),
        ("_$s10Foundation13URLComponentsV4portSiSgvg", crate::swift_entry_addr!(obuntu_aot_uc_port)),
        ("_$s10Foundation13URLComponentsV4portSiSgvs", crate::swift_entry_addr!(obuntu_aot_uc_set_port)),
        ("_$s10Foundation13URLComponentsV10queryItemsSayAA12URLQueryItemVGSgvg", crate::swift_entry_addr!(obuntu_aot_uc_query_items)),
        ("_$s10Foundation13URLComponentsV10queryItemsSayAA12URLQueryItemVGSgvs", crate::swift_entry_addr!(obuntu_aot_uc_set_query_items)),
        ("_$s10Foundation13URLComponentsV24percentEncodedQueryItemsSayAA12URLQueryItemVGSgvg", crate::swift_entry_addr!(obuntu_aot_uc_query_items_enc)),
        ("_$s10Foundation13URLComponentsV24percentEncodedQueryItemsSayAA12URLQueryItemVGSgvs", crate::swift_entry_addr!(obuntu_aot_uc_set_query_items_enc)),
        ("_$s10Foundation12URLQueryItemV4name5valueACSSh_SSSghtcfC", crate::swift_entry_addr!(obuntu_aot_qi_init)),
        ("_$s10Foundation12URLQueryItemV4name5valueACSS_SSSgtcfC", crate::swift_entry_addr!(obuntu_aot_qi_init)),
        ("_$s10Foundation12URLQueryItemV4nameSSvg", crate::swift_entry_addr!(obuntu_aot_qi_name)),
        ("_$s10Foundation12URLQueryItemV4nameSSvs", crate::swift_entry_addr!(obuntu_aot_qi_set_name)),
        ("_$s10Foundation12URLQueryItemV5valueSSSgvg", crate::swift_entry_addr!(obuntu_aot_qi_value)),
        ("_$s10Foundation12URLQueryItemV5valueSSSgvs", crate::swift_entry_addr!(obuntu_aot_qi_set_value)),
    ];
    for &(sym, addr) in entries {
        syms.insert(sym, addr);
    }
}
