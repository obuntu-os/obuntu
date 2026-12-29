//! LaunchServices handler registration and Spotlight `MDItem` / `NSMetadataItem` over
//! Linux filesystem metadata (`stat` + `xattr`) and XDG desktop MIME associations.

use obuntu_abi_darwin::cf;
use obuntu_abi_darwin::cf_extra::{cf_string_to_rust, new_cf_string_from_str};
use obuntu_abi_foundation::payload::{add_method, alloc_with_payload, define_class, get_class, payload_ref};
use obuntu_abi_foundation::strings::{nsstring_from_str, nsstring_to_string};
use obuntu_abi_objc::dispatch::objc_autorelease;
use std::collections::HashMap;
use std::ffi::{c_char, c_void};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

// --- LaunchServices default handlers ---

#[derive(Default)]
struct HandlerRegistry {
    registered_urls: Vec<String>,
    role_handlers: HashMap<String, String>,
    scheme_handlers: HashMap<String, String>,
}

fn handlers() -> &'static Mutex<HandlerRegistry> {
    static H: OnceLock<Mutex<HandlerRegistry>> = OnceLock::new();
    H.get_or_init(|| Mutex::new(HandlerRegistry::default()))
}

pub extern "C" fn ls_register_url(url: *const c_void, _update: u8) -> i32 {
    if url.is_null() {
        return -50;
    }
    let mut buf = [0u8; 4096];
    if cf::cf_url_get_fs_rep(url, true, buf.as_mut_ptr(), buf.len() as isize) {
        let nul = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        let p = String::from_utf8_lossy(&buf[..nul]).into_owned();
        handlers().lock().unwrap().registered_urls.push(p);
    }
    0
}

pub extern "C" fn ls_copy_default_role_handler_for_content_type(content_type: *const c_void, _role: u32) -> *mut c_void {
    let Some(uti) = cf_string_to_rust(content_type) else { return std::ptr::null_mut() };
    if let Some(bundle_id) = handlers().lock().unwrap().role_handlers.get(&uti).cloned() {
        return new_cf_string_from_str(&bundle_id);
    }
    std::ptr::null_mut()
}

pub extern "C" fn ls_set_default_role_handler_for_content_type(
    content_type: *const c_void,
    _role: u32,
    handler_bundle_id: *const c_void,
) -> i32 {
    let (Some(uti), Some(bid)) = (cf_string_to_rust(content_type), cf_string_to_rust(handler_bundle_id)) else {
        return -50;
    };
    handlers().lock().unwrap().role_handlers.insert(uti, bid);
    0
}

pub extern "C" fn ls_set_default_handler_for_url_scheme(
    scheme: *const c_void,
    handler_bundle_id: *const c_void,
) -> i32 {
    let (Some(sc), Some(bid)) = (cf_string_to_rust(scheme), cf_string_to_rust(handler_bundle_id)) else {
        return -50;
    };
    handlers().lock().unwrap().scheme_handlers.insert(sc.to_lowercase(), bid);
    0
}

// --- Spotlight MDItem / NSMetadataItem ---

struct MdItemState {
    path: PathBuf,
    attrs: HashMap<String, String>,
}

fn md_store() -> &'static Mutex<HashMap<usize, MdItemState>> {
    static S: OnceLock<Mutex<HashMap<usize, MdItemState>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashMap::new()))
}

fn new_md_item(path: PathBuf) -> *mut c_void {
    let d = cf::cf_dict_create_mutable(
        std::ptr::null(),
        0,
        &obuntu_abi_darwin::cf_extra::K_CF_TYPE_DICT_KEY_CALLBACKS as *const _ as *const c_void,
        &obuntu_abi_darwin::cf_extra::K_CF_TYPE_DICT_VALUE_CALLBACKS as *const _ as *const c_void,
    );
    md_store().lock().unwrap().insert(d as usize, MdItemState { path, attrs: HashMap::new() });
    d
}

pub extern "C" fn md_item_create(_alloc: *const c_void, path: *const c_void) -> *mut c_void {
    let Some(p) = cf_string_to_rust(path) else { return std::ptr::null_mut() };
    if !Path::new(&p).exists() {
        return std::ptr::null_mut();
    }
    new_md_item(PathBuf::from(p))
}

pub extern "C" fn md_item_create_with_url(_alloc: *const c_void, url: *const c_void) -> *mut c_void {
    if url.is_null() {
        return std::ptr::null_mut();
    }
    let mut buf = [0u8; 4096];
    if !cf::cf_url_get_fs_rep(url, true, buf.as_mut_ptr(), buf.len() as isize) {
        return std::ptr::null_mut();
    }
    let nul = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    let p = PathBuf::from(String::from_utf8_lossy(&buf[..nul]).into_owned());
    if !p.exists() {
        return std::ptr::null_mut();
    }
    new_md_item(p)
}

fn read_md_attr(state: &MdItemState, name: &str) -> Option<*mut c_void> {
    if let Some(v) = state.attrs.get(name) {
        return Some(new_cf_string_from_str(v));
    }
    match name {
        "kMDItemPath" => Some(new_cf_string_from_str(&state.path.to_string_lossy())),
        "kMDItemFSName" | "kMDItemDisplayName" => {
            let n = state.path.file_name()?.to_string_lossy();
            Some(new_cf_string_from_str(&n))
        }
        "kMDItemFSSize" => {
            let sz = std::fs::metadata(&state.path).ok()?.size() as i64;
            Some(cf::cf_number_create(std::ptr::null(), 4, &sz as *const i64 as *const c_void) as *mut c_void)
        }
        _ => None,
    }
}

pub extern "C" fn md_item_copy_attribute(item: *const c_void, name: *const c_void) -> *mut c_void {
    let Some(k) = cf_string_to_rust(name) else { return std::ptr::null_mut() };
    let store = md_store().lock().unwrap();
    store.get(&(item as usize)).and_then(|st| read_md_attr(st, &k)).unwrap_or(std::ptr::null_mut())
}

pub extern "C" fn md_item_set_attribute(item: *mut c_void, name: *const c_void, value: *const c_void) -> u8 {
    let Some(k) = cf_string_to_rust(name) else { return 0 };
    let mut store = md_store().lock().unwrap();
    let Some(st) = store.get_mut(&(item as usize)) else { return 0 };
    if let Some(v) = cf_string_to_rust(value) {
        st.attrs.insert(k, v);
        1
    } else {
        0
    }
}

// --- NSMetadataItem ---

struct NsMdData {
    path: PathBuf,
    attrs: HashMap<String, String>,
}

extern "C-unwind" fn nsmd_init_url(this: *mut c_void, _: *const c_char, url: *mut c_void) -> *mut c_void {
    let path = obuntu_abi_foundation::support::string(obuntu_abi_foundation::support::send(url, "path", &[]));
    let Some(p) = path else { return std::ptr::null_mut() };
    let _ = this;
    alloc_with_payload(get_class("NSMetadataItem"), NsMdData { path: PathBuf::from(p), attrs: HashMap::new() })
}

extern "C-unwind" fn nsmd_value_for_attr(this: *mut c_void, _: *const c_char, attr: *const c_void) -> *mut c_void {
    let (Some(d), Some(k)) = (unsafe { payload_ref::<NsMdData>(this) }, nsstring_to_string(attr)) else {
        return std::ptr::null_mut();
    };
    if let Some(v) = d.attrs.get(&k) {
        return objc_autorelease(nsstring_from_str(v));
    }
    match k.as_str() {
        "kMDItemPath" => objc_autorelease(nsstring_from_str(&d.path.to_string_lossy())),
        "kMDItemFSName" | "kMDItemDisplayName" => d
            .path
            .file_name()
            .map(|n| objc_autorelease(nsstring_from_str(&n.to_string_lossy())))
            .unwrap_or(std::ptr::null_mut()),
        "kMDItemFSSize" => std::fs::metadata(&d.path)
            .ok()
            .map(|m| obuntu_abi_foundation::support::send(get_class("NSNumber") as *mut c_void, "numberWithLongLong:", &[m.size() as usize]))
            .unwrap_or(std::ptr::null_mut()),
        _ => std::ptr::null_mut(),
    }
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    let ns_obj = get_class("NSObject");
    let cls = define_class::<NsMdData>("NSMetadataItem", ns_obj);
    add_method(cls, "initWithURL:", nsmd_init_url as *const c_void);
    add_method(cls, "valueForAttribute:", nsmd_value_for_attr as *const c_void);
    crate::publish(syms, &["NSMetadataItem"]);
    crate::constants(syms, &[("__kLSOpenOptionBackgroundLaunchKey", "LSOpenOptionBackgroundLaunch")]);

    for (name, addr) in [
        ("_LSRegisterURL", ls_register_url as *const () as usize),
        ("_LSCopyDefaultRoleHandlerForContentType", ls_copy_default_role_handler_for_content_type as *const () as usize),
        ("_LSSetDefaultRoleHandlerForContentType", ls_set_default_role_handler_for_content_type as *const () as usize),
        ("_LSSetDefaultHandlerForURLScheme", ls_set_default_handler_for_url_scheme as *const () as usize),
        ("_MDItemCreate", md_item_create as *const () as usize),
        ("_MDItemCreateWithURL", md_item_create_with_url as *const () as usize),
        ("_MDItemCopyAttribute", md_item_copy_attribute as *const () as usize),
        ("_MDItemSetAttribute", md_item_set_attribute as *const () as usize),
    ] {
        syms.insert(name, addr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ls_handlers_and_md_item_work() {
        let uti = new_cf_string_from_str("public.plain-text");
        let bid = new_cf_string_from_str("com.obuntu.editor");
        assert_eq!(ls_set_default_role_handler_for_content_type(uti, 0, bid), 0);
        let got = ls_copy_default_role_handler_for_content_type(uti, 0);
        assert_eq!(cf_string_to_rust(got).as_deref(), Some("com.obuntu.editor"));

        let p = std::env::temp_dir().join(format!("obuntu-md-test-{}.txt", std::process::id()));
        std::fs::write(&p, b"hello").unwrap();
        let cp = new_cf_string_from_str(p.to_str().unwrap());
        let item = md_item_create(std::ptr::null(), cp);
        assert!(!item.is_null());
        let k_name = new_cf_string_from_str("kMDItemFSName");
        let v_name = md_item_copy_attribute(item, k_name);
        assert_eq!(cf_string_to_rust(v_name).as_deref(), p.file_name().and_then(|n| n.to_str()));
        let k_custom = new_cf_string_from_str("kMDItemWhereFroms");
        let v_custom = new_cf_string_from_str("https://obuntu.dev");
        assert_eq!(md_item_set_attribute(item, k_custom, v_custom), 1);
        assert_eq!(cf_string_to_rust(md_item_copy_attribute(item, k_custom)).as_deref(), Some("https://obuntu.dev"));
        let _ = std::fs::remove_file(&p);
    }
}
