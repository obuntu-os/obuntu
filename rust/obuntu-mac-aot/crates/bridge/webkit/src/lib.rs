//! JavaScriptCore and WebKit for Mac apps.
//!
//! - `jsc`: the JavaScriptCore C API on QuickJS;
//! - `jsobjc`: its Objective-C classes (`JSContext`, `JSValue`, `JSExport` ...);
//! - `wk`: WebKit (`WKWebView` and its classes) on the user's own browser.

pub mod jsc;
pub mod jsobjc;
mod objc;
mod pac;
mod wk;

use std::collections::HashMap;

/// Adds the class and metaclass symbols of registered Objective-C classes.
fn register_class_symbols(syms: &mut HashMap<&'static str, usize>, names: &[&'static str]) {
    for name in names {
        let class = objc::cls(name) as usize;
        let meta = unsafe { *(class as *const usize) };
        syms.insert(Box::leak(format!("_OBJC_CLASS_$_{name}").into_boxed_str()), class);
        syms.insert(Box::leak(format!("_OBJC_METACLASS_$_{name}").into_boxed_str()), meta);
    }
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    obuntu_abi_foundation::init_foundation_classes();
    jsc::register_symbols(syms);
    pac::register();
    register_class_symbols(syms, jsobjc::register());
    jsobjc::value::register_symbols(syms);
    let web = wk::register_symbols(syms);
    register_class_symbols(syms, &web);
}
