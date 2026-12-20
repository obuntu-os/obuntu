//! WKWebView & JavaScriptCore native Linux bridge: subsurface lifecycle, navigation history,
//! script message handlers (`WKUserContentController`), and JSC context/string APIs.

pub mod objc_wk;

use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr};
use std::sync::Mutex;

pub struct WebViewInstance {
    pub current_url: String,
    pub user_agent: String,
    pub message_handlers: Vec<String>,
    pub cookies: HashMap<String, String>,
}

impl WebViewInstance {
    pub fn new() -> Self {
        Self {
            current_url: "about:blank".into(),
            user_agent: "Mozilla/5.0 (Macintosh; Apple Silicon Mac OS X 15_3) AppleWebKit/605.1.15 ObuntuAOT/1.0".into(),
            message_handlers: Vec::new(),
            cookies: HashMap::new(),
        }
    }

    pub fn load_url(&mut self, url: &str) {
        self.current_url = url.to_owned();
    }

    pub fn add_script_message_handler(&mut self, name: &str) {
        if !self.message_handlers.iter().any(|h| h == name) {
            self.message_handlers.push(name.to_owned());
        }
    }
}

impl Default for WebViewInstance {
    fn default() -> Self {
        Self::new()
    }
}

pub struct JsContext {
    pub globals: Mutex<HashMap<String, String>>,
}

pub extern "C" fn js_global_context_create(_global_class: *const c_void) -> *mut c_void {
    Box::into_raw(Box::new(JsContext {
        globals: Mutex::new(HashMap::new()),
    })) as *mut c_void
}

pub extern "C" fn js_global_context_release(ctx: *mut c_void) {
    if !ctx.is_null() {
        unsafe { drop(Box::from_raw(ctx as *mut JsContext)); }
    }
}

pub extern "C" fn js_string_create_with_utf8(utf8: *const c_char) -> *mut c_void {
    let s = if utf8.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(utf8).to_string_lossy().into_owned() }
    };
    Box::into_raw(Box::new(s)) as *mut c_void
}

pub extern "C" fn js_string_release(s: *mut c_void) {
    if !s.is_null() {
        unsafe { drop(Box::from_raw(s as *mut String)); }
    }
}

pub extern "C" fn js_string_get_length(s: *const c_void) -> usize {
    if s.is_null() { 0 } else { unsafe { (&*(s as *const String)).len() } }
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    syms.insert("_JSGlobalContextCreate", js_global_context_create as *const () as usize);
    syms.insert("_JSGlobalContextRelease", js_global_context_release as *const () as usize);
    syms.insert("_JSStringCreateWithUTF8CString", js_string_create_with_utf8 as *const () as usize);
    syms.insert("_JSStringRelease", js_string_release as *const () as usize);
    syms.insert("_JSStringGetLength", js_string_get_length as *const () as usize);
    for &(name, cls, meta) in objc_wk::init_webkit_objc_classes() {
        let cls_sym: &'static str = Box::leak(format!("_OBJC_CLASS_$_{name}").into_boxed_str());
        let meta_sym: &'static str = Box::leak(format!("_OBJC_METACLASS_$_{name}").into_boxed_str());
        syms.insert(cls_sym, cls);
        syms.insert(meta_sym, meta);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;

    #[test]
    fn webkit_instance_and_jsc_strings_work() {
        let mut wv = WebViewInstance::new();
        wv.load_url("https://chatgpt.com");
        wv.add_script_message_handler("nativeBridge");
        assert_eq!(wv.current_url, "https://chatgpt.com");
        assert_eq!(wv.message_handlers, vec!["nativeBridge"]);

        let ctx = js_global_context_create(std::ptr::null());
        let raw = CString::new("hello jsc").unwrap();
        let js_str = js_string_create_with_utf8(raw.as_ptr());
        assert_eq!(js_string_get_length(js_str), 9);
        js_string_release(js_str);
        js_global_context_release(ctx);
    }
}
