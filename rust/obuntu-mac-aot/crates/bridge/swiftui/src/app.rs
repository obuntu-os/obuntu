//! SwiftUI `App` and `Scene` lifecycle (`App.main()`, `NSApplicationDelegateAdaptor`,
//! `WindowGroup`, `MenuBarExtra`, `Settings`, `SceneBuilder`, `ScenePhase`).

use crate::boxes::{get, new_box};
use crate::swift::{Closure, Value};
use crate::types::{define, object_t, Layout};
use obuntu_abi_objc::runtime::{objc_getClass, objc_msgSend, objc_retain};
use obuntu_abi_objc::selector::intern_sel;
use obuntu_abi_swift::swiftcc::SwiftFrame;
use obuntu_bridge_cg::CGRect;
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;

pub const WINDOW_GROUP: &str = "7SwiftUI11WindowGroupV";
pub const SETTINGS: &str = "7SwiftUI8SettingsV";

/// Runtime representation of a SwiftUI `Scene` value (stored in a 1-word runtime box).
pub enum SceneSpec {
    WindowGroup { title: Option<String>, content: Value },
    MenuBarExtra { title: String, content: Value },
    Settings { content: Value },
    Tuple(Vec<Value>),
}

thread_local! {
    /// Delegate created by `NSApplicationDelegateAdaptor.init` during `App.init()`,
    /// installed on `NSApplication.shared` before `[NSApp run]`.
    static PENDING_DELEGATE: RefCell<Option<usize>> = const { RefCell::new(None) };
    /// Keep scenes, hosting views, windows, and status items alive for the app's lifetime.
    static LIVE_SCENES: RefCell<Vec<Value>> = const { RefCell::new(Vec::new()) };
}

pub fn define_types() {
    define(WINDOW_GROUP, "WindowGroup", Layout::Generic(1, |_| vec![object_t()]));
    define(SETTINGS, "Settings", Layout::Generic(1, |_| vec![object_t()]));
}

fn ret_scene(f: &mut SwiftFrame, spec: SceneSpec) {
    let boxed = new_box(spec);
    if f.indirect >= 0x1000 {
        unsafe { *(f.indirect as *mut usize) = boxed };
    } else {
        f.ret1(boxed as u64);
    }
}

fn build_view(f: &SwiftFrame, closure_arg: usize, content_type: usize) -> Value {
    let c = Closure { func: f.arg(closure_arg) as usize, ctx: f.arg(closure_arg + 1) as usize };
    let v = Value::init_with(content_type, |buf| {
        if c.func >= 0x1000 {
            c.call(buf, &[], &[]);
        }
    });
    // Builder closures passed to Scene initializers are `@ViewBuilder` (non-escaping/borrowed)
    // or owned depending on overload; keep `ctx` alive via `forget` to avoid double-free.
    std::mem::forget(c);
    v
}

// --- NSApplicationDelegateAdaptor ---

/// `NSApplicationDelegateAdaptor.init(_ delegateType: DelegateType.Type)`:
/// `arg(0)` = `DelegateType.Type`, `indirect` = `&out` (1-word delegate object).
extern "C" fn delegate_adaptor_init(f: &mut SwiftFrame) {
    let cls = f.arg(0) as *mut c_void;
    let del = if (cls as usize) >= 0x1000 {
        let alloc = objc_msgSend(cls, intern_sel("alloc"), 0, 0, 0, 0);
        if !alloc.is_null() {
            objc_msgSend(alloc, intern_sel("init"), 0, 0, 0, 0)
        } else {
            std::ptr::null_mut()
        }
    } else {
        std::ptr::null_mut()
    };
    if !del.is_null() {
        PENDING_DELEGATE.with(|p| *p.borrow_mut() = Some(objc_retain(del) as usize));
    }
    if f.indirect >= 0x1000 {
        unsafe { *(f.indirect as *mut usize) = del as usize };
    } else {
        f.ret1(del as u64);
    }
}

/// `NSApplicationDelegateAdaptor.wrappedValue` getter.
extern "C" fn delegate_adaptor_get(f: &mut SwiftFrame) {
    let obj = if f.self_ >= 0x1000 { unsafe { *(f.self_ as *const usize) } } else { 0 };
    if obj >= 0x1000 {
        objc_retain(obj as *mut c_void);
    }
    f.ret1(obj as u64);
}

// --- Scenes ---

/// `MenuBarExtra<Text, Content>(_ titleKey: LocalizedStringKey, isInserted: Binding<Bool>, content: () -> Content)`:
/// `0..4` = `LocalizedStringKey`, `4..7` = `Binding<Bool>`, `7..9` = `content` closure, `9` = `Content.Type`.
extern "C" fn menu_bar_extra_key_inserted(f: &mut SwiftFrame) {
    let key = crate::swift::string_from_words(f.arg(0), f.arg(1));
    let title = crate::values::localize(&key, None, 0);
    let content = build_view(f, 7, f.arg(9) as usize);
    ret_scene(f, SceneSpec::MenuBarExtra { title, content });
}

/// `MenuBarExtra<Text, Content>(_ titleKey: LocalizedStringKey, content: () -> Content)`:
/// `0..4` = `LocalizedStringKey`, `4..6` = `content` closure, `6` = `Content.Type`.
extern "C" fn menu_bar_extra_key(f: &mut SwiftFrame) {
    let key = crate::swift::string_from_words(f.arg(0), f.arg(1));
    let title = crate::values::localize(&key, None, 0);
    let content = build_view(f, 4, f.arg(6) as usize);
    ret_scene(f, SceneSpec::MenuBarExtra { title, content });
}

/// `WindowGroup(content: () -> Content)`: `0..2` = closure, `2` = `Content.Type`.
extern "C" fn window_group_content(f: &mut SwiftFrame) {
    let content = build_view(f, 0, f.arg(2) as usize);
    ret_scene(f, SceneSpec::WindowGroup { title: None, content });
}

/// `WindowGroup(_ titleKey: LocalizedStringKey, content: () -> Content)`:
/// `0..4` = `LocalizedStringKey`, `4..6` = closure, `6` = `Content.Type`.
extern "C" fn window_group_key_content(f: &mut SwiftFrame) {
    let key = crate::swift::string_from_words(f.arg(0), f.arg(1));
    let title = crate::values::localize(&key, None, 0);
    let content = build_view(f, 4, f.arg(6) as usize);
    ret_scene(f, SceneSpec::WindowGroup { title: Some(title), content });
}

/// `Settings(content: () -> Content)`: `0..2` = closure, `2` = `Content.Type`.
extern "C" fn settings_content(f: &mut SwiftFrame) {
    let content = build_view(f, 0, f.arg(2) as usize);
    ret_scene(f, SceneSpec::Settings { content });
}

/// `SceneBuilder.buildBlock<Content: Scene>(_ content: Content) -> Content`:
/// `arg(0)` = `&content` (taken), `arg(1)` = `Content.Type`, `indirect` = `&out`.
extern "C" fn scene_builder_build_block(f: &mut SwiftFrame) {
    let ty = f.arg(1) as usize;
    if f.indirect >= 0x1000 && f.arg(0) >= 0x1000 && ty >= 0x1000 {
        obuntu_abi_swift::metadata::value_take(ty as *const c_void, f.indirect as *mut u8, f.arg(0) as *mut u8);
    }
}

/// `ScenePhase.==` (resilient enum passed by address in `arg(0)`, `arg(1)`).
extern "C" fn scene_phase_eq(f: &mut SwiftFrame) {
    let a = if f.arg(0) >= 0x1000 { unsafe { *(f.arg(0) as *const u8) } } else { 0 };
    let b = if f.arg(1) >= 0x1000 { unsafe { *(f.arg(1) as *const u8) } } else { 0 };
    f.ret1(u64::from(a == b));
}

// --- Scene realization & App.main() ---

fn realize_scene(scene: &Value) {
    let obj = if scene.addr() >= 0x1000 { unsafe { *(scene.addr() as *const usize) } } else { 0 };
    let Some(spec) = get::<SceneSpec>(obj) else {
        return;
    };
    match spec {
        SceneSpec::WindowGroup { title, content } => {
            let hosting = crate::host::make_hosting_view(content.clone());
            let (w, h) = crate::host::fitting_size(hosting as usize).unwrap_or((800.0, 600.0));
            let w = w.clamp(400.0, 1440.0);
            let h = h.clamp(300.0, 900.0);
            let win_cls = objc_getClass(c"NSWindow".as_ptr()) as *mut c_void;
            let alloc = objc_msgSend(win_cls, intern_sel("alloc"), 0, 0, 0, 0);
            type InitWin = extern "C-unwind" fn(*mut c_void, *const std::ffi::c_char, CGRect, usize, usize, u8) -> *mut c_void;
            let init_sel = intern_sel("initWithContentRect:styleMask:backing:defer:");
            let imp = obuntu_abi_objc::runtime::class_getMethodImplementation(
                win_cls as *const obuntu_abi_objc::runtime::ObjcClass,
                init_sel,
            );
            if !imp.is_null() && !alloc.is_null() {
                let f: InitWin = unsafe { std::mem::transmute(imp) };
                let win = f(alloc, init_sel, CGRect::new(100.0, 100.0, w, h), 0xf, 2, 0);
                if !win.is_null() {
                    if let Some(t) = title {
                        let ns = obuntu_abi_foundation::strings::nsstring_from_str(t);
                        objc_msgSend(win, intern_sel("setTitle:"), ns as usize, 0, 0, 0);
                        obuntu_abi_objc::runtime::objc_release(ns);
                    }
                    objc_msgSend(win, intern_sel("setContentView:"), hosting as usize, 0, 0, 0);
                    objc_msgSend(win, intern_sel("makeKeyAndOrderFront:"), 0, 0, 0, 0);
                }
            }
        }
        SceneSpec::MenuBarExtra { title, .. } => {
            let sb_cls = objc_getClass(c"NSStatusBar".as_ptr()) as *mut c_void;
            if !sb_cls.is_null() {
                let sb = objc_msgSend(sb_cls, intern_sel("systemStatusBar"), 0, 0, 0, 0);
                if !sb.is_null() {
                    type StatusItemWithLen = extern "C-unwind" fn(*mut c_void, *const std::ffi::c_char, f64) -> *mut c_void;
                    let sel = intern_sel("statusItemWithLength:");
                    let imp = obuntu_abi_objc::runtime::class_getMethodImplementation(
                        sb_cls as *const obuntu_abi_objc::runtime::ObjcClass,
                        sel,
                    );
                    if !imp.is_null() {
                        let f: StatusItemWithLen = unsafe { std::mem::transmute(imp) };
                        let item = f(sb, sel, -1.0);
                        if !item.is_null() && !title.is_empty() {
                            let btn = objc_msgSend(item, intern_sel("button"), 0, 0, 0, 0);
                            if !btn.is_null() {
                                let ns = obuntu_abi_foundation::strings::nsstring_from_str(title);
                                objc_msgSend(btn, intern_sel("setTitle:"), ns as usize, 0, 0, 0);
                                obuntu_abi_objc::runtime::objc_release(ns);
                            }
                        }
                    }
                }
            }
        }
        SceneSpec::Settings { .. } => {}
        SceneSpec::Tuple(children) => {
            for c in children {
                realize_scene(c);
            }
        }
    }
}

/// `App.main()` (`static func main()`):
/// `self_` = `Self.Type`, `arg(0)` = `Self.Type`, `arg(1)` = `Self: App` witness table.
extern "C" fn app_main(f: &mut SwiftFrame) {
    let app_meta = if f.self_ >= 0x1000 { f.self_ as usize } else { f.arg(0) as usize };
    let app_wt = f.arg(1) as usize;

    let ns_app_cls = objc_getClass(c"NSApplication".as_ptr()) as *mut c_void;
    let ns_app = if !ns_app_cls.is_null() {
        objc_msgSend(ns_app_cls, intern_sel("sharedApplication"), 0, 0, 0, 0)
    } else {
        std::ptr::null_mut()
    };

    let protos = crate::protocols::protocols();
    let app_proto = protos.get("7SwiftUI3AppP");

    // 1. Instantiate the `@main` `App` struct via `App.init()` witness.
    let app_val = if app_meta >= 0x1000 && app_wt >= 0x1000 {
        let init_slot = protos.slot("_$s7SwiftUI3AppPxycfCTq").unwrap_or(0);
        let init_fn = if init_slot > 0 { unsafe { *((app_wt as *const usize).add(init_slot)) } } else { 0 };
        if init_fn >= 0x1000 {
            Some(Value::init_with(app_meta, |buf| {
                crate::swift::call(init_fn, app_meta, buf, &[app_meta as u64, app_wt as u64]);
            }))
        } else {
            None
        }
    } else {
        None
    };

    // 2. Wire any `NSApplicationDelegateAdaptor` delegate onto `NSApplication.shared`.
    if let Some(del) = PENDING_DELEGATE.with(|p| p.borrow_mut().take()) {
        if !ns_app.is_null() && del >= 0x1000 {
            objc_msgSend(ns_app, intern_sel("setDelegate:"), del, 0, 0, 0);
        }
    }

    // 3. Evaluate `app.body` and realize scenes (`WindowGroup`, `MenuBarExtra`, `Settings`).
    if let Some(ref app_v) = app_val {
        let body_slot = protos.slot("_$s7SwiftUI3AppP4body4BodyQzvgTq").unwrap_or(0);
        let body_fn = if body_slot > 0 { unsafe { *((app_wt as *const usize).add(body_slot)) } } else { 0 };
        let body_meta = obuntu_abi_swift::metadata::swift_getAssociatedTypeWitness(
            0,
            app_wt as *const c_void,
            app_meta as *const c_void,
            protos.base(app_proto) as *const c_void,
            protos.requirement("_$s4Body7SwiftUI3AppPTl") as *const c_void,
        )
        .value as usize;
        if body_fn >= 0x1000 && body_meta >= 0x1000 {
            let scene_val = Value::init_with(body_meta, |buf| {
                crate::swift::call(body_fn, app_v.addr(), buf, &[app_meta as u64, app_wt as u64]);
            });
            realize_scene(&scene_val);
            LIVE_SCENES.with(|s| s.borrow_mut().push(scene_val));
        }
    }
    if let Some(app_v) = app_val {
        LIVE_SCENES.with(|s| s.borrow_mut().push(app_v));
    }

    // 4. Enter AppKit's event loop (`applicationWillFinishLaunching:` / `applicationDidFinishLaunching:`).
    if !ns_app.is_null() {
        objc_msgSend(ns_app, intern_sel("run"), 0, 0, 0, 0);
    }
}

crate::swift_fns! {
    "_$s7SwiftUI3AppPAAE4mainyyFZ" => obuntu_sui_app_main: app_main,
    "_$s7SwiftUI28NSApplicationDelegateAdaptorVyACyxGxmcfC" => obuntu_sui_nsapp_del_init: delegate_adaptor_init,
    "_$s7SwiftUI28NSApplicationDelegateAdaptorV12wrappedValuexvg" => obuntu_sui_nsapp_del_get: delegate_adaptor_get,
    "_$s7SwiftUI12MenuBarExtraVA2A4TextVRszrlE_10isInserted7contentACyAEq_GAA18LocalizedStringKeyV_AA7BindingVySbGq_yXEtcfC" => obuntu_sui_mbe_key_ins: menu_bar_extra_key_inserted,
    "_$s7SwiftUI12MenuBarExtraVA2A4TextVRszrlE_7contentACyAEq_GAA18LocalizedStringKeyV_q_yXEtcfC" => obuntu_sui_mbe_key: menu_bar_extra_key,
    "_$s7SwiftUI11WindowGroupV7contentACyxGxyXE_tcfC" => obuntu_sui_wg_content: window_group_content,
    "_$s7SwiftUI11WindowGroupV_7contentACyxGAA18LocalizedStringKeyV_xyXEtcfC" => obuntu_sui_wg_key: window_group_key_content,
    "_$s7SwiftUI8SettingsV7contentACyxGxyXE_tcfC" => obuntu_sui_settings_content: settings_content,
    "_$s7SwiftUI12SceneBuilderV10buildBlockyxxAA0C0RzlFZ" => obuntu_sui_scene_build_block: scene_builder_build_block,
    "_$s7SwiftUI10ScenePhaseO2eeoiySbAC_ACtFZ" => obuntu_sui_scene_phase_eq: scene_phase_eq,
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    register_swift_fns(syms);
    syms.insert("_$s7SwiftUI10ScenePhaseO8inactiveyA2CmFWC", Box::leak(Box::new(1u32)) as *const u32 as usize);
    let sp_td = crate::types::desc("7SwiftUI10ScenePhaseO") as u64;
    if sp_td >= 0x1000 {
        let eq = obuntu_abi_swift::rt::known_protocol("SQ");
        let mc = obuntu_abi_swift::conformance::define(sp_td, eq, None, |_| {
            vec![(1, obuntu_abi_swift::swift_entry_addr!(obuntu_sui_scene_phase_eq) as u64)]
        }) as usize;
        syms.insert("_$s7SwiftUI10ScenePhaseOSQAAMc", mc);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scene_types_and_app_symbols_register() {
        crate::init_for_tests();
        let mut syms = HashMap::new();
        crate::register_symbols(&mut syms);
        for sym in [
            "_$s7SwiftUI3AppPAAE4mainyyFZ",
            "_$s7SwiftUI28NSApplicationDelegateAdaptorVyACyxGxmcfC",
            "_$s7SwiftUI12MenuBarExtraVA2A4TextVRszrlE_10isInserted7contentACyAEq_GAA18LocalizedStringKeyV_AA7BindingVySbGq_yXEtcfC",
            "_$s7SwiftUI11WindowGroupV7contentACyxGxyXE_tcfC",
            "_$s7SwiftUI8SettingsV7contentACyxGxyXE_tcfC",
            "_$s7SwiftUI12SceneBuilderV10buildBlockyxxAA0C0RzlFZ",
            "_$s7SwiftUI10ScenePhaseO2eeoiySbAC_ACtFZ",
            "_$s7SwiftUI10ScenePhaseOSQAAMc",
        ] {
            assert!(syms.contains_key(sym), "missing symbol {sym}");
        }
        assert!(crate::resolve_symbol("_$s7SwiftUI12MenuBarExtraVyxq_GAA5SceneAAMc").is_some());
        assert!(crate::resolve_symbol("_$s7SwiftUI11WindowGroupVyxGAA5SceneAAMc").is_some());
        assert!(crate::resolve_symbol("_$s7SwiftUI8SettingsVyxGAA5SceneAAMc").is_some());
    }
}
