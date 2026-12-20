//! Objective-C WebKit (`WKWebView`, `WKWebViewConfiguration`, `WKUserContentController`,
//! `WKWebsiteDataStore`, `WKPreferences`, `WKUserScript`, `WKNavigation`, `WKScriptMessage`,
//! `WKProcessPool`, `WKHTTPCookieStore`) class hierarchy registered with `obuntu-abi-objc`.

use crate::WebViewInstance;
use obuntu_abi_foundation::strings::{nsstring_from_str, nsstring_to_string};
use obuntu_abi_objc::runtime::{
    class_addMethod, class_add_class_method, objc_alloc_init, objc_allocateClassPair, objc_getClass,
    objc_msgSend, objc_registerClassPair, object_getClass, ObjcClass,
};
use obuntu_abi_objc::selector::intern_sel;
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CString};
use std::sync::{Mutex, OnceLock};

struct WkStore {
    views: HashMap<usize, WebViewInstance>,
    configs: HashMap<usize, WkConfigState>,
    controllers: HashMap<usize, Vec<(String, usize)>>,
    nav_delegates: HashMap<usize, usize>,
    ui_delegates: HashMap<usize, usize>,
    titles: HashMap<usize, String>,
    loading: HashMap<usize, bool>,
}

#[derive(Clone, Default)]
struct WkConfigState {
    user_content_controller: usize,
    website_data_store: usize,
    preferences: usize,
    process_pool: usize,
    app_name_for_ua: String,
}

static WK_STORE: OnceLock<Mutex<WkStore>> = OnceLock::new();
static WK_CLASSES: OnceLock<Vec<(&'static str, usize, usize)>> = OnceLock::new();
static DEFAULT_DATA_STORE: OnceLock<usize> = OnceLock::new();

fn wk_store() -> &'static Mutex<WkStore> {
    WK_STORE.get_or_init(|| {
        Mutex::new(WkStore {
            views: HashMap::new(),
            configs: HashMap::new(),
            controllers: HashMap::new(),
            nav_delegates: HashMap::new(),
            ui_delegates: HashMap::new(),
            titles: HashMap::new(),
            loading: HashMap::new(),
        })
    })
}

fn alloc_cls(name: &[u8]) -> *mut c_void {
    let cls = objc_getClass(name.as_ptr() as *const c_char);
    if cls.is_null() { std::ptr::null_mut() } else { objc_alloc_init(cls) }
}

extern "C" fn wk_view_init(obj: *mut c_void, _: *const c_char, _cfg: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    wk_store().lock().unwrap().views.entry(obj as usize).or_default();
    obj
}

extern "C" fn wk_view_load_request(obj: *mut c_void, _: *const c_char, req: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let url_str = if req != 0 {
        let u = objc_msgSend(req as *mut c_void, intern_sel("URL"), 0, 0, 0, 0);
        if !u.is_null() {
            let abs = objc_msgSend(u, intern_sel("absoluteString"), 0, 0, 0, 0);
            nsstring_to_string(abs).unwrap_or_default()
        } else {
            String::new()
        }
    } else {
        String::new()
    };
    let mut st = wk_store().lock().unwrap();
    let inst = st.views.entry(obj as usize).or_default();
    if !url_str.is_empty() {
        inst.load_url(&url_str);
    }
    st.loading.insert(obj as usize, false);
    alloc_cls(b"WKNavigation\0")
}

extern "C" fn wk_view_load_html(obj: *mut c_void, _: *const c_char, _html: usize, base: usize, _: usize, _: usize) -> *mut c_void {
    if base != 0 {
        let abs = objc_msgSend(base as *mut c_void, intern_sel("absoluteString"), 0, 0, 0, 0);
        if let Some(s) = nsstring_to_string(abs) {
            wk_store().lock().unwrap().views.entry(obj as usize).or_default().load_url(&s);
        }
    }
    alloc_cls(b"WKNavigation\0")
}

extern "C" fn wk_view_url(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let url = wk_store()
        .lock()
        .unwrap()
        .views
        .get(&(obj as usize))
        .map(|v| v.current_url.clone())
        .unwrap_or_else(|| "about:blank".into());
    let ns = nsstring_from_str(&url);
    let cls = objc_getClass(b"NSURL\0".as_ptr() as *const c_char);
    if cls.is_null() { std::ptr::null_mut() } else { objc_msgSend(cls as *mut c_void, intern_sel("URLWithString:"), ns as usize, 0, 0, 0) }
}

extern "C" fn wk_view_title(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let t = wk_store().lock().unwrap().titles.get(&(obj as usize)).cloned().unwrap_or_default();
    nsstring_from_str(&t)
}

extern "C" fn wk_view_set_nav_del(obj: *mut c_void, _: *const c_char, d: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    wk_store().lock().unwrap().nav_delegates.insert(obj as usize, d);
    std::ptr::null_mut()
}

extern "C" fn wk_view_nav_del(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    wk_store().lock().unwrap().nav_delegates.get(&(obj as usize)).copied().unwrap_or(0) as *mut c_void
}

extern "C" fn wk_view_set_ui_del(obj: *mut c_void, _: *const c_char, d: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    wk_store().lock().unwrap().ui_delegates.insert(obj as usize, d);
    std::ptr::null_mut()
}

extern "C" fn wk_view_ui_del(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    wk_store().lock().unwrap().ui_delegates.get(&(obj as usize)).copied().unwrap_or(0) as *mut c_void
}

extern "C" fn wk_view_custom_ua(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let ua = wk_store()
        .lock()
        .unwrap()
        .views
        .get(&(obj as usize))
        .map(|v| v.user_agent.clone())
        .unwrap_or_else(|| WebViewInstance::new().user_agent);
    nsstring_from_str(&ua)
}

extern "C" fn wk_view_set_custom_ua(obj: *mut c_void, _: *const c_char, s: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if let Some(ua) = nsstring_to_string(s as *const c_void) {
        wk_store().lock().unwrap().views.entry(obj as usize).or_default().user_agent = ua;
    }
    std::ptr::null_mut()
}

extern "C" fn wk_view_is_loading(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    usize::from(wk_store().lock().unwrap().loading.get(&(obj as usize)).copied().unwrap_or(false)) as *mut c_void
}

extern "C" fn wk_view_config(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    alloc_cls(b"WKWebViewConfiguration\0")
}

extern "C" fn wk_cfg_ucc(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let existing = wk_store().lock().unwrap().configs.get(&(obj as usize)).map(|c| c.user_content_controller).unwrap_or(0);
    if existing != 0 {
        return existing as *mut c_void;
    }
    let ucc = alloc_cls(b"WKUserContentController\0");
    wk_store().lock().unwrap().configs.entry(obj as usize).or_default().user_content_controller = ucc as usize;
    ucc
}

extern "C" fn wk_cfg_set_ucc(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    wk_store().lock().unwrap().configs.entry(obj as usize).or_default().user_content_controller = v;
    std::ptr::null_mut()
}

extern "C" fn wk_cfg_prefs(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let existing = wk_store().lock().unwrap().configs.get(&(obj as usize)).map(|c| c.preferences).unwrap_or(0);
    if existing != 0 {
        return existing as *mut c_void;
    }
    let p = alloc_cls(b"WKPreferences\0");
    wk_store().lock().unwrap().configs.entry(obj as usize).or_default().preferences = p as usize;
    p
}

extern "C" fn wk_cfg_set_prefs(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    wk_store().lock().unwrap().configs.entry(obj as usize).or_default().preferences = v;
    std::ptr::null_mut()
}

extern "C" fn wk_cfg_store(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let existing = wk_store().lock().unwrap().configs.get(&(obj as usize)).map(|c| c.website_data_store).unwrap_or(0);
    if existing != 0 {
        return existing as *mut c_void;
    }
    wk_ds_default(std::ptr::null_mut(), std::ptr::null(), 0, 0, 0, 0)
}

extern "C" fn wk_cfg_set_store(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    wk_store().lock().unwrap().configs.entry(obj as usize).or_default().website_data_store = v;
    std::ptr::null_mut()
}

extern "C" fn wk_cfg_pool(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let existing = wk_store().lock().unwrap().configs.get(&(obj as usize)).map(|c| c.process_pool).unwrap_or(0);
    if existing != 0 { return existing as *mut c_void; }
    let p = alloc_cls(b"WKProcessPool\0");
    wk_store().lock().unwrap().configs.entry(obj as usize).or_default().process_pool = p as usize;
    p
}

extern "C" fn wk_cfg_set_pool(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    wk_store().lock().unwrap().configs.entry(obj as usize).or_default().process_pool = v;
    std::ptr::null_mut()
}

extern "C" fn wk_cfg_set_app_ua(obj: *mut c_void, _: *const c_char, s: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if let Some(v) = nsstring_to_string(s as *const c_void) {
        wk_store().lock().unwrap().configs.entry(obj as usize).or_default().app_name_for_ua = v;
    }
    std::ptr::null_mut()
}

extern "C" fn wk_ucc_add_handler(obj: *mut c_void, _: *const c_char, handler: usize, name: usize, _: usize, _: usize) -> *mut c_void {
    if let Some(n) = nsstring_to_string(name as *const c_void) {
        wk_store().lock().unwrap().controllers.entry(obj as usize).or_default().push((n, handler));
    }
    std::ptr::null_mut()
}

extern "C" fn wk_ucc_remove_handler(obj: *mut c_void, _: *const c_char, name: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if let Some(n) = nsstring_to_string(name as *const c_void) {
        if let Some(list) = wk_store().lock().unwrap().controllers.get_mut(&(obj as usize)) {
            list.retain(|(k, _)| k != &n);
        }
    }
    std::ptr::null_mut()
}

extern "C" fn wk_ds_default(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    *DEFAULT_DATA_STORE.get_or_init(|| alloc_cls(b"WKWebsiteDataStore\0") as usize) as *mut c_void
}

extern "C" fn wk_ds_non_persistent(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    alloc_cls(b"WKWebsiteDataStore\0")
}

extern "C" fn wk_ds_cookie_store(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    alloc_cls(b"WKHTTPCookieStore\0")
}

extern "C" fn wk_self(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    obj
}

extern "C" fn wk_noop(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    std::ptr::null_mut()
}

const WK_CLASS_NAMES: &[&str] = &[
    "WKWebView",
    "WKWebViewConfiguration",
    "WKUserContentController",
    "WKWebsiteDataStore",
    "WKPreferences",
    "WKUserScript",
    "WKNavigation",
    "WKNavigationAction",
    "WKNavigationResponse",
    "WKScriptMessage",
    "WKProcessPool",
    "WKHTTPCookieStore",
    "WKContentRuleListStore",
    "WKWebpagePreferences",
    "WKFrameInfo",
    "WKSecurityOrigin",
];

pub fn init_webkit_objc_classes() -> &'static [(&'static str, usize, usize)] {
    WK_CLASSES.get_or_init(|| {
        obuntu_abi_foundation::init_foundation_classes();
        let ns_obj = objc_getClass(b"NSObject\0".as_ptr() as *const c_char);
        let ns_view = objc_getClass(b"NSView\0".as_ptr() as *const c_char);
        let mut out = Vec::with_capacity(WK_CLASS_NAMES.len());

        for &name in WK_CLASS_NAMES {
            let cname = CString::new(name).unwrap();
            let existing = objc_getClass(cname.as_ptr());
            let cls = if !existing.is_null() {
                existing as *mut ObjcClass
            } else {
                let super_cls = if name == "WKWebView" && !ns_view.is_null() { ns_view } else { ns_obj };
                let c = objc_allocateClassPair(super_cls, cname.as_ptr(), 0);
                match name {
                    "WKWebView" => {
                        class_addMethod(c, intern_sel("init"), wk_view_init as *const c_void, std::ptr::null());
                        class_addMethod(c, intern_sel("initWithFrame:"), wk_view_init as *const c_void, std::ptr::null());
                        class_addMethod(c, intern_sel("initWithFrame:configuration:"), wk_view_init as *const c_void, std::ptr::null());
                        class_addMethod(c, intern_sel("loadRequest:"), wk_view_load_request as *const c_void, std::ptr::null());
                        class_addMethod(c, intern_sel("loadHTMLString:baseURL:"), wk_view_load_html as *const c_void, std::ptr::null());
                        class_addMethod(c, intern_sel("loadFileURL:allowingReadAccessToURL:"), wk_view_load_html as *const c_void, std::ptr::null());
                        class_addMethod(c, intern_sel("URL"), wk_view_url as *const c_void, std::ptr::null());
                        class_addMethod(c, intern_sel("title"), wk_view_title as *const c_void, std::ptr::null());
                        class_addMethod(c, intern_sel("isLoading"), wk_view_is_loading as *const c_void, std::ptr::null());
                        class_addMethod(c, intern_sel("configuration"), wk_view_config as *const c_void, std::ptr::null());
                        class_addMethod(c, intern_sel("navigationDelegate"), wk_view_nav_del as *const c_void, std::ptr::null());
                        class_addMethod(c, intern_sel("setNavigationDelegate:"), wk_view_set_nav_del as *const c_void, std::ptr::null());
                        class_addMethod(c, intern_sel("UIDelegate"), wk_view_ui_del as *const c_void, std::ptr::null());
                        class_addMethod(c, intern_sel("setUIDelegate:"), wk_view_set_ui_del as *const c_void, std::ptr::null());
                        class_addMethod(c, intern_sel("customUserAgent"), wk_view_custom_ua as *const c_void, std::ptr::null());
                        class_addMethod(c, intern_sel("setCustomUserAgent:"), wk_view_set_custom_ua as *const c_void, std::ptr::null());
                        class_addMethod(c, intern_sel("evaluateJavaScript:completionHandler:"), wk_noop as *const c_void, std::ptr::null());
                        class_addMethod(c, intern_sel("reload"), wk_noop as *const c_void, std::ptr::null());
                        class_addMethod(c, intern_sel("stopLoading"), wk_noop as *const c_void, std::ptr::null());
                    }
                    "WKWebViewConfiguration" => {
                        class_addMethod(c, intern_sel("userContentController"), wk_cfg_ucc as *const c_void, std::ptr::null());
                        class_addMethod(c, intern_sel("setUserContentController:"), wk_cfg_set_ucc as *const c_void, std::ptr::null());
                        class_addMethod(c, intern_sel("preferences"), wk_cfg_prefs as *const c_void, std::ptr::null());
                        class_addMethod(c, intern_sel("setPreferences:"), wk_cfg_set_prefs as *const c_void, std::ptr::null());
                        class_addMethod(c, intern_sel("websiteDataStore"), wk_cfg_store as *const c_void, std::ptr::null());
                        class_addMethod(c, intern_sel("setWebsiteDataStore:"), wk_cfg_set_store as *const c_void, std::ptr::null());
                        class_addMethod(c, intern_sel("processPool"), wk_cfg_pool as *const c_void, std::ptr::null());
                        class_addMethod(c, intern_sel("setProcessPool:"), wk_cfg_set_pool as *const c_void, std::ptr::null());
                        class_addMethod(c, intern_sel("setApplicationNameForUserAgent:"), wk_cfg_set_app_ua as *const c_void, std::ptr::null());
                        class_addMethod(c, intern_sel("setURLSchemeHandler:forURLScheme:"), wk_noop as *const c_void, std::ptr::null());
                    }
                    "WKUserContentController" => {
                        class_addMethod(c, intern_sel("addScriptMessageHandler:name:"), wk_ucc_add_handler as *const c_void, std::ptr::null());
                        class_addMethod(c, intern_sel("removeScriptMessageHandlerForName:"), wk_ucc_remove_handler as *const c_void, std::ptr::null());
                        class_addMethod(c, intern_sel("addUserScript:"), wk_noop as *const c_void, std::ptr::null());
                        class_addMethod(c, intern_sel("removeAllUserScripts"), wk_noop as *const c_void, std::ptr::null());
                    }
                    "WKWebsiteDataStore" => {
                        class_add_class_method(c, intern_sel("defaultDataStore"), wk_ds_default as *const c_void);
                        class_add_class_method(c, intern_sel("nonPersistentDataStore"), wk_ds_non_persistent as *const c_void);
                        class_addMethod(c, intern_sel("httpCookieStore"), wk_ds_cookie_store as *const c_void, std::ptr::null());
                    }
                    "WKUserScript" => {
                        class_addMethod(c, intern_sel("initWithSource:injectionTime:forMainFrameOnly:"), wk_self as *const c_void, std::ptr::null());
                    }
                    _ => {}
                }
                objc_registerClassPair(c);
                c
            };
            let meta = object_getClass(cls as *const c_void) as usize;
            out.push((name, cls as usize, meta));
        }
        out
    })
}
