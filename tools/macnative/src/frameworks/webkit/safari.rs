//! SafariServices: SFSafariViewController opens its URL in the user's default browser
//! (Obuntu Default apps). A view controller has no embedded page on Linux, so presenting one means
//! showing the page in the browser; the page opens the first time the controller's view is loaded.
//!
//! `SFSafariViewControllerConfiguration` options (reader mode, bar collapsing) describe Safari's own
//! chrome and have no effect in another browser; they are kept so apps can read them back.

use super::*;

extern "C" fn vc_init_url(this: u64, _s: u64, url: u64) -> u64 {
    set_prop_obj(this, "URL", url);
    this
}
extern "C" fn vc_init_url_config(this: u64, _s: u64, url: u64, config: u64) -> u64 {
    set_prop_obj(this, "URL", url);
    set_prop_obj(this, "configuration", config);
    this
}
extern "C" fn vc_open(this: u64, _s: u64) {
    if prop_raw(this, "opened") != 0 {
        return;
    }
    set_prop_raw(this, "opened", 1);
    unsafe {
        let url = url_string(prop_raw(this, "URL"));
        if !url.is_empty() {
            crate::desktop::open(&url);
        }
    }
}
extern "C" fn vc_view(this: u64, s: u64) -> u64 {
    vc_open(this, s);
    0
}
extern "C" fn vc_dealloc(this: u64, _s: u64) {
    clear_props(this);
    rt::call_super_dealloc(this, vc_dealloc as *const ());
}
extern "C" fn cfg_init(this: u64, _s: u64) -> u64 {
    this
}
extern "C" fn ul_init_webpage(this: u64, _s: u64, url: u64) -> u64 {
    if url == 0 {
        return 0;
    }
    set_prop_obj(this, "webpageURL", url);
    set_prop_raw(this, "enabled", 0);
    this
}
extern "C" fn ul_webpage_url(this: u64, _s: u64) -> u64 {
    prop_raw(this, "webpageURL")
}
extern "C" fn ul_app_url(this: u64, _s: u64) -> u64 {
    prop_raw(this, "applicationURL")
}
extern "C" fn ul_is_enabled(this: u64, _s: u64) -> u8 {
    if prop_raw(this, "enabled") != 0 { 1 } else { 0 }
}
extern "C" fn ul_set_enabled(this: u64, _s: u64, v: u8) {
    set_prop_raw(this, "enabled", u64::from(v != 0));
}

pub fn register() {
    let vc = rt::define_class("SFSafariViewController", 0, 0);
    add(vc, "initWithURL:", vc_init_url as usize, "@@:@");
    add(vc, "initWithURL:configuration:", vc_init_url_config as usize, "@@:@@");
    add(vc, "loadView", vc_open as usize, "v@:");
    add(vc, "viewDidLoad", vc_open as usize, "v@:");
    add(vc, "viewWillAppear", vc_open as usize, "v@:");
    add(vc, "view", vc_view as usize, "@@:");
    add(vc, "dealloc", vc_dealloc as usize, "v@:");
    getter_setter(vc, "delegate", PropKind::Weak, "@");
    let cfg = rt::define_class("SFSafariViewControllerConfiguration", 0, 0);
    add(cfg, "init", cfg_init as usize, "@@:");
    getter_setter(cfg, "entersReaderIfAvailable", PropKind::Val, "B");
    getter_setter(cfg, "barCollapsingEnabled", PropKind::Val, "B");
    let ul = rt::define_class("SFUniversalLink", 0, 0);
    add(ul, "initWithWebpageURL:", ul_init_webpage as usize, "@@:@");
    add(ul, "webpageURL", ul_webpage_url as usize, "@@:");
    add(ul, "applicationURL", ul_app_url as usize, "@@:");
    add(ul, "isEnabled", ul_is_enabled as usize, "B@:");
    add(ul, "setEnabled:", ul_set_enabled as usize, "v@:B");
    add(ul, "dealloc", vc_dealloc as usize, "v@:");
}
