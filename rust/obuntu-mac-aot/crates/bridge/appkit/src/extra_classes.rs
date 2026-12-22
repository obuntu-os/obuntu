//! Additional AppKit ObjC classes: controllers, screen, events, pasteboard, workspace,
//! appearance, alerts/panels, OpenGL, tracking areas, cursors, bezier/transforms,
//! graphics context, attributed strings, popovers, and status bar items.

use crate::state::{extract_string, release_objc, retain_objc};
use obuntu_abi_foundation::collections::{nsarray_from_vec, nsdict_from_pairs};
use obuntu_abi_foundation::init_foundation_classes;
use obuntu_abi_foundation::strings::nsstring_from_str;
use obuntu_abi_foundation::values::nsnumber_int;
use obuntu_abi_objc::runtime::{
    class_addMethod, class_createInstance, objc_allocateClassPair, objc_getClass, objc_msgSend,
    objc_registerClassPair, objc_release, object_getClass, ObjcClass,
};
use obuntu_abi_objc::selector::intern_sel;
use obuntu_bridge_cg::{CGAffineTransform, CGContext, CGPoint, CGRect};
use obuntu_bridge_wayland::{displays, main_display, Display};
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CString};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

pub(crate) fn add_method(cls: *mut ObjcClass, sel: &str, imp: *const c_void) {
    class_addMethod(cls, intern_sel(sel), imp, std::ptr::null());
}

/// Installs `imp`, replacing an implementation the class already has.
pub(crate) fn override_method(cls: *mut ObjcClass, sel: &str, imp: *const c_void) {
    obuntu_abi_objc::runtime::class_replaceMethod(cls, intern_sel(sel), imp, std::ptr::null());
}

/// Class-method counterpart of `override_method`.
pub(crate) fn override_class_method(cls: *mut ObjcClass, sel: &str, imp: *const c_void) {
    let meta = object_getClass(cls as *const c_void) as *mut ObjcClass;
    let target = if meta.is_null() { cls } else { meta };
    obuntu_abi_objc::runtime::class_replaceMethod(target, intern_sel(sel), imp, std::ptr::null());
}

pub(crate) fn add_class_method(cls: *mut ObjcClass, sel: &str, imp: *const c_void) {
    let meta = object_getClass(cls as *const c_void) as *mut ObjcClass;
    let target = if meta.is_null() { cls } else { meta };
    class_addMethod(target, intern_sel(sel), imp, std::ptr::null());
}

/// The system alert sound (`NSBeep`): the desktop sound theme's "bell" if installed,
/// otherwise a short synthesized tone, played through PipeWire/PulseAudio without blocking.
pub fn beep() {
    let themed = ["/usr/share/sounds/freedesktop/stereo/bell.oga", "/usr/share/sounds/freedesktop/stereo/dialog-warning.oga"]
        .into_iter()
        .find(|p| std::path::Path::new(p).is_file())
        .map(std::path::PathBuf::from);
    let file = themed.or_else(|| {
        let dir = std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let p = dir.join("obuntu-mac-beep.wav");
        if !p.is_file() {
            let rate = 44_100u32;
            let n = rate / 8;
            let mut wav = Vec::with_capacity(44 + n as usize * 2);
            wav.extend_from_slice(b"RIFF");
            wav.extend_from_slice(&(36 + n * 2).to_le_bytes());
            wav.extend_from_slice(b"WAVEfmt ");
            wav.extend_from_slice(&16u32.to_le_bytes());
            wav.extend_from_slice(&1u16.to_le_bytes());
            wav.extend_from_slice(&1u16.to_le_bytes());
            wav.extend_from_slice(&rate.to_le_bytes());
            wav.extend_from_slice(&(rate * 2).to_le_bytes());
            wav.extend_from_slice(&2u16.to_le_bytes());
            wav.extend_from_slice(&16u16.to_le_bytes());
            wav.extend_from_slice(b"data");
            wav.extend_from_slice(&(n * 2).to_le_bytes());
            for i in 0..n {
                let t = i as f64 / rate as f64;
                let env = (1.0 - i as f64 / n as f64).powi(2);
                let v = (t * 880.0 * std::f64::consts::TAU).sin() * env * 0.25;
                wav.extend_from_slice(&((v * i16::MAX as f64) as i16).to_le_bytes());
            }
            std::fs::write(&p, wav).ok()?;
        }
        Some(p)
    });
    let Some(file) = file else { return };
    for player in ["pw-play", "paplay"] {
        if std::process::Command::new(player)
            .arg(&file)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map(|mut c| std::thread::spawn(move || c.wait()))
            .is_ok()
        {
            return;
        }
    }
}

pub(crate) fn reg_class(name: &str, super_cls: *const ObjcClass) -> *mut ObjcClass {
    let cname = CString::new(name).unwrap();
    let cls = objc_allocateClassPair(super_cls, cname.as_ptr(), 0);
    objc_registerClassPair(cls);
    cls
}

#[derive(Default, Clone)]
struct ViewControllerState {
    view: usize,
    view_loaded: bool,
    loading: bool,
    title: String,
    nib_name: String,
    nib_bundle: usize,
    nib_dir: Option<PathBuf>,
    storyboard: usize,
    represented_object: usize,
    parent: usize,
    children: Vec<usize>,
}

#[derive(Default, Clone)]
struct WindowControllerState {
    window: usize,
    window_loaded: bool,
    loading: bool,
    window_nib_name: String,
    owner: usize,
    content_view_controller: usize,
    storyboard: usize,
    document: usize,
}

#[derive(Default)]
struct ExtraState {
    vc_state: HashMap<usize, ViewControllerState>,
    wc_state: HashMap<usize, WindowControllerState>,
    pasteboard_items: HashMap<String, String>,
    pasteboard_change_count: isize,
    appearance_names: HashMap<usize, String>,
    alert_message: HashMap<usize, String>,
    alert_info: HashMap<usize, String>,
    alert_style: HashMap<usize, usize>,
    panel_name: HashMap<usize, String>,
    panel_dir: HashMap<usize, usize>,
    panel_flags: HashMap<usize, (bool, bool, bool)>,
    gl_view: HashMap<usize, usize>,
    gl_view_ctx: HashMap<usize, usize>,
    gl_view_pf: HashMap<usize, usize>,
    tracking_areas: HashMap<usize, (CGRect, usize, usize, usize)>,
    bezier_points: HashMap<usize, Vec<(f64, f64)>>,
    bezier_widths: HashMap<usize, f64>,
    transforms: HashMap<usize, CGAffineTransform>,
    gfx_contexts: HashMap<usize, (usize, bool)>,
    attr_strings: HashMap<usize, String>,
    popover_state: HashMap<usize, (usize, isize, bool)>,
    status_items: HashMap<usize, (usize, usize, f64, bool)>,
    event_monitors: HashMap<usize, (usize, usize)>,
}

static EXTRA: OnceLock<Mutex<ExtraState>> = OnceLock::new();
static GENERAL_PASTEBOARD: AtomicUsize = AtomicUsize::new(0);
static SHARED_WORKSPACE: AtomicUsize = AtomicUsize::new(0);
static CURRENT_APPEARANCE: AtomicUsize = AtomicUsize::new(0);
static CURRENT_GL_CONTEXT: AtomicUsize = AtomicUsize::new(0);
static CURRENT_GFX_CONTEXT: AtomicUsize = AtomicUsize::new(0);
static ARROW_CURSOR: AtomicUsize = AtomicUsize::new(0);
static SYSTEM_STATUS_BAR: AtomicUsize = AtomicUsize::new(0);
static CURRENT_RUNNING_APP: AtomicUsize = AtomicUsize::new(0);
static DEFAULT_PARAGRAPH_STYLE: AtomicUsize = AtomicUsize::new(0);

fn extra() -> &'static Mutex<ExtraState> {
    EXTRA.get_or_init(|| Mutex::new(ExtraState::default()))
}

fn singleton(slot: &AtomicUsize, cls_name: &[u8]) -> *mut c_void {
    let existing = slot.load(Ordering::Acquire);
    if existing != 0 {
        return existing as *mut c_void;
    }
    let cls = objc_getClass(cls_name.as_ptr() as *const c_char);
    if cls.is_null() {
        return std::ptr::null_mut();
    }
    let inst = class_createInstance(cls, 0);
    match slot.compare_exchange(0, inst as usize, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => inst,
        Err(prev) => prev as *mut c_void,
    }
}

pub fn current_graphics_cg_context() -> *mut c_void {
    let gctx = CURRENT_GFX_CONTEXT.load(Ordering::Acquire);
    if gctx == 0 {
        return std::ptr::null_mut();
    }
    extra()
        .lock()
        .unwrap()
        .gfx_contexts
        .get(&gctx)
        .map(|&(cg, _)| cg as *mut c_void)
        .unwrap_or(std::ptr::null_mut())
}

// --- NSViewController / NSWindowController ---

pub(crate) fn vc_configure_from_nib(
    vc: usize,
    nib_name: Option<String>,
    nib_dir: Option<PathBuf>,
    storyboard: usize,
) {
    let mut st = extra().lock().unwrap();
    let entry = st.vc_state.entry(vc).or_default();
    if let Some(name) = nib_name {
        if !name.is_empty() {
            entry.nib_name = name;
        }
    }
    if nib_dir.is_some() {
        entry.nib_dir = nib_dir;
    }
    if storyboard != 0 {
        entry.storyboard = storyboard;
    }
}

pub(crate) fn wc_configure_from_nib(wc: usize, storyboard: usize) {
    let mut st = extra().lock().unwrap();
    let entry = st.wc_state.entry(wc).or_default();
    if storyboard != 0 {
        entry.storyboard = storyboard;
    }
}

pub(crate) fn wc_mark_window_loaded(wc: usize, loaded: bool) {
    let mut st = extra().lock().unwrap();
    st.wc_state.entry(wc).or_default().window_loaded = loaded;
}

extern "C" fn vc_init(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if !obj.is_null() {
        extra().lock().unwrap().vc_state.entry(obj as usize).or_default();
    }
    obj
}

extern "C" fn vc_init_nib(obj: *mut c_void, _: *const c_char, nib_name: usize, bundle: usize, _: usize, _: usize) -> *mut c_void {
    if obj.is_null() {
        return std::ptr::null_mut();
    }
    let name = extract_string(nib_name as *const c_void);
    let mut st = extra().lock().unwrap();
    let entry = st.vc_state.entry(obj as usize).or_default();
    entry.nib_name = name;
    entry.nib_bundle = bundle;
    obj
}

extern "C" fn vc_nib_name(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let name = extra().lock().unwrap().vc_state.get(&(obj as usize)).map(|v| v.nib_name.clone()).unwrap_or_default();
    if name.is_empty() {
        return std::ptr::null_mut();
    }
    init_foundation_classes();
    nsstring_from_str(&name)
}

extern "C" fn vc_nib_bundle(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().vc_state.get(&(obj as usize)).map(|v| v.nib_bundle).unwrap_or(0) as *mut c_void
}

extern "C" fn vc_storyboard(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().vc_state.get(&(obj as usize)).map(|v| v.storyboard).unwrap_or(0) as *mut c_void
}

extern "C" fn vc_set_storyboard(obj: *mut c_void, _: *const c_char, sb: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().vc_state.entry(obj as usize).or_default().storyboard = sb;
    std::ptr::null_mut()
}

extern "C" fn vc_represented_object(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().vc_state.get(&(obj as usize)).map(|v| v.represented_object).unwrap_or(0) as *mut c_void
}

extern "C" fn vc_set_represented_object(obj: *mut c_void, _: *const c_char, rep: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().vc_state.entry(obj as usize).or_default().represented_object = rep;
    std::ptr::null_mut()
}

extern "C" fn vc_parent(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().vc_state.get(&(obj as usize)).map(|v| v.parent).unwrap_or(0) as *mut c_void
}

extern "C" fn vc_children(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let kids: Vec<*mut c_void> = extra()
        .lock()
        .unwrap()
        .vc_state
        .get(&(obj as usize))
        .map(|v| v.children.iter().map(|&c| c as *mut c_void).collect())
        .unwrap_or_default();
    init_foundation_classes();
    nsarray_from_vec(kids)
}

extern "C" fn vc_add_child(obj: *mut c_void, _: *const c_char, child: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if child == 0 {
        return std::ptr::null_mut();
    }
    let mut st = extra().lock().unwrap();
    let entry = st.vc_state.entry(obj as usize).or_default();
    if !entry.children.contains(&child) {
        entry.children.push(child);
    }
    st.vc_state.entry(child).or_default().parent = obj as usize;
    std::ptr::null_mut()
}

extern "C" fn vc_remove_from_parent(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = extra().lock().unwrap();
    let parent = st.vc_state.get_mut(&(obj as usize)).map(|v| {
        let p = v.parent;
        v.parent = 0;
        p
    }).unwrap_or(0);
    if parent != 0 {
        if let Some(pv) = st.vc_state.get_mut(&parent) {
            pv.children.retain(|&c| c != obj as usize);
        }
    }
    std::ptr::null_mut()
}

extern "C" fn vc_is_view_loaded(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let loaded = extra().lock().unwrap().vc_state.get(&(obj as usize)).is_some_and(|v| v.view_loaded && v.view != 0);
    usize::from(loaded) as *mut c_void
}

extern "C" fn vc_view_if_loaded(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra()
        .lock()
        .unwrap()
        .vc_state
        .get(&(obj as usize))
        .filter(|v| v.view_loaded)
        .map(|v| v.view)
        .unwrap_or(0) as *mut c_void
}

extern "C" fn vc_load_view(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if obj.is_null() {
        return std::ptr::null_mut();
    }
    let (existing_view, nib_name, nib_bundle, nib_dir, storyboard) = {
        let st = extra().lock().unwrap();
        let entry = st.vc_state.get(&(obj as usize)).cloned().unwrap_or_default();
        (entry.view, entry.nib_name, entry.nib_bundle, entry.nib_dir, entry.storyboard)
    };
    if existing_view != 0 {
        extra().lock().unwrap().vc_state.entry(obj as usize).or_default().view_loaded = true;
        return std::ptr::null_mut();
    }
    if !nib_name.is_empty() {
        let mut nib_path = nib_dir.as_ref().and_then(|dir| {
            let clean = nib_name.strip_suffix(".nib").unwrap_or(&nib_name);
            crate::nib::resolve_nib_file_path(&dir.join(format!("{clean}.nib")))
        });
        if nib_path.is_none() {
            let bundle = if nib_bundle != 0 {
                nib_bundle as *mut c_void
            } else {
                init_foundation_classes();
                let bcls = objc_getClass(b"NSBundle\0".as_ptr() as *const c_char);
                if bcls.is_null() {
                    std::ptr::null_mut()
                } else {
                    objc_msgSend(bcls as *mut c_void, intern_sel("mainBundle"), 0, 0, 0, 0)
                }
            };
            nib_path = crate::nib::find_nib_in_bundle(bundle, &nib_name);
        }
        if let Some(p) = nib_path {
            let _ = crate::nib::load_scene_nib_from_path(
                &p,
                obj,
                storyboard as *mut c_void,
                nib_dir.as_deref(),
                std::ptr::null_mut(),
            );
        }
    }
    let cur_view = extra().lock().unwrap().vc_state.get(&(obj as usize)).map(|v| v.view).unwrap_or(0);
    if cur_view == 0 {
        let view_cls = objc_getClass(b"NSView\0".as_ptr() as *const c_char);
        if !view_cls.is_null() {
            let v = class_createInstance(view_cls, 0);
            crate::state::store().lock().unwrap().views.entry(v as usize).or_insert_with(|| {
                crate::state::ViewState::new(crate::state::ViewKind::Plain, CGRect::new(0.0, 0.0, 640.0, 480.0))
            });
            objc_msgSend(obj, intern_sel("setView:"), v as usize, 0, 0, 0);
        }
    }
    extra().lock().unwrap().vc_state.entry(obj as usize).or_default().view_loaded = true;
    std::ptr::null_mut()
}

extern "C" fn vc_view(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if obj.is_null() {
        return std::ptr::null_mut();
    }
    let need_load = {
        let mut st = extra().lock().unwrap();
        let entry = st.vc_state.entry(obj as usize).or_default();
        if entry.view != 0 && entry.view_loaded {
            return entry.view as *mut c_void;
        }
        if entry.loading {
            return entry.view as *mut c_void;
        }
        entry.loading = true;
        true
    };
    if need_load {
        objc_msgSend(obj, intern_sel("loadView"), 0, 0, 0, 0);
        {
            let mut st = extra().lock().unwrap();
            let entry = st.vc_state.entry(obj as usize).or_default();
            entry.view_loaded = true;
            entry.loading = false;
        }
        objc_msgSend(obj, intern_sel("viewDidLoad"), 0, 0, 0, 0);
    }
    extra().lock().unwrap().vc_state.get(&(obj as usize)).map(|v| v.view).unwrap_or(0) as *mut c_void
}

extern "C" fn vc_set_view(obj: *mut c_void, _: *const c_char, view: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    retain_objc(view);
    let old = {
        let mut st = extra().lock().unwrap();
        let entry = st.vc_state.entry(obj as usize).or_default();
        let prev = entry.view;
        entry.view = view;
        if view != 0 {
            entry.view_loaded = true;
        }
        prev
    };
    release_objc(old);
    std::ptr::null_mut()
}

extern "C" fn vc_title(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let t = extra().lock().unwrap().vc_state.get(&(obj as usize)).map(|v| v.title.clone()).unwrap_or_default();
    init_foundation_classes();
    nsstring_from_str(&t)
}

extern "C" fn vc_set_title(obj: *mut c_void, _: *const c_char, t: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let s = extract_string(t as *const c_void);
    extra().lock().unwrap().vc_state.entry(obj as usize).or_default().title = s;
    std::ptr::null_mut()
}

extern "C" fn noop_method(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    std::ptr::null_mut()
}

extern "C" fn wc_init(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if !obj.is_null() {
        extra().lock().unwrap().wc_state.entry(obj as usize).or_default();
    }
    obj
}

extern "C" fn wc_init_window(obj: *mut c_void, _: *const c_char, win: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if obj.is_null() {
        return std::ptr::null_mut();
    }
    {
        let mut st = extra().lock().unwrap();
        let entry = st.wc_state.entry(obj as usize).or_default();
        entry.window = win;
        entry.window_loaded = win != 0;
        entry.owner = obj as usize;
    }
    if win != 0 {
        objc_msgSend(win as *mut c_void, intern_sel("setWindowController:"), obj as usize, 0, 0, 0);
    }
    obj
}

extern "C" fn wc_init_window_nib_name(obj: *mut c_void, _: *const c_char, nib_name: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if obj.is_null() {
        return std::ptr::null_mut();
    }
    let name = extract_string(nib_name as *const c_void);
    let mut st = extra().lock().unwrap();
    let entry = st.wc_state.entry(obj as usize).or_default();
    entry.window_nib_name = name;
    entry.owner = obj as usize;
    obj
}

extern "C" fn wc_init_window_nib_name_owner(obj: *mut c_void, _: *const c_char, nib_name: usize, owner: usize, _: usize, _: usize) -> *mut c_void {
    if obj.is_null() {
        return std::ptr::null_mut();
    }
    let name = extract_string(nib_name as *const c_void);
    let mut st = extra().lock().unwrap();
    let entry = st.wc_state.entry(obj as usize).or_default();
    entry.window_nib_name = name;
    entry.owner = if owner != 0 { owner } else { obj as usize };
    obj
}

extern "C" fn wc_window_nib_name(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let name = extra().lock().unwrap().wc_state.get(&(obj as usize)).map(|w| w.window_nib_name.clone()).unwrap_or_default();
    if name.is_empty() {
        return std::ptr::null_mut();
    }
    init_foundation_classes();
    nsstring_from_str(&name)
}

extern "C" fn wc_owner(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let owner = extra().lock().unwrap().wc_state.get(&(obj as usize)).map(|w| w.owner).unwrap_or(0);
    if owner != 0 { owner as *mut c_void } else { obj }
}

extern "C" fn wc_storyboard(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().wc_state.get(&(obj as usize)).map(|w| w.storyboard).unwrap_or(0) as *mut c_void
}

extern "C" fn wc_set_storyboard(obj: *mut c_void, _: *const c_char, sb: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().wc_state.entry(obj as usize).or_default().storyboard = sb;
    std::ptr::null_mut()
}

extern "C" fn wc_document(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().wc_state.get(&(obj as usize)).map(|w| w.document).unwrap_or(0) as *mut c_void
}

extern "C" fn wc_set_document(obj: *mut c_void, _: *const c_char, doc: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().wc_state.entry(obj as usize).or_default().document = doc;
    std::ptr::null_mut()
}

extern "C" fn wc_is_window_loaded(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let loaded = extra().lock().unwrap().wc_state.get(&(obj as usize)).is_some_and(|w| w.window_loaded && w.window != 0);
    usize::from(loaded) as *mut c_void
}

extern "C" fn wc_load_window(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if obj.is_null() {
        return std::ptr::null_mut();
    }
    let (already_loaded, existing_win, nib_name, owner, storyboard) = {
        let mut st = extra().lock().unwrap();
        let entry = st.wc_state.entry(obj as usize).or_default();
        if entry.loading || (entry.window_loaded && entry.window != 0) {
            return std::ptr::null_mut();
        }
        entry.loading = true;
        (
            entry.window_loaded,
            entry.window,
            entry.window_nib_name.clone(),
            if entry.owner != 0 { entry.owner } else { obj as usize },
            entry.storyboard,
        )
    };
    if already_loaded && existing_win != 0 {
        extra().lock().unwrap().wc_state.entry(obj as usize).or_default().loading = false;
        return std::ptr::null_mut();
    }
    objc_msgSend(obj, intern_sel("windowWillLoad"), 0, 0, 0, 0);
    if existing_win == 0 {
        let mut loaded_from_nib = false;
        if !nib_name.is_empty() {
            init_foundation_classes();
            let bcls = objc_getClass(b"NSBundle\0".as_ptr() as *const c_char);
            if !bcls.is_null() {
                let main_b = objc_msgSend(bcls as *mut c_void, intern_sel("mainBundle"), 0, 0, 0, 0);
                if let Some(path) = crate::nib::find_nib_in_bundle(main_b, &nib_name) {
                    if let Some(res) = crate::nib::load_scene_nib_from_path(
                        &path,
                        owner as *mut c_void,
                        storyboard as *mut c_void,
                        None,
                        std::ptr::null_mut(),
                    ) {
                        let cur = extra().lock().unwrap().wc_state.get(&(obj as usize)).map(|w| w.window).unwrap_or(0);
                        if cur == 0 && !res.first_window.is_null() {
                            objc_msgSend(obj, intern_sel("setWindow:"), res.first_window as usize, 0, 0, 0);
                        }
                        loaded_from_nib = true;
                    }
                }
            }
        }
        let cur = extra().lock().unwrap().wc_state.get(&(obj as usize)).map(|w| w.window).unwrap_or(0);
        if cur == 0 && !loaded_from_nib {
            let win = crate::window::create_window("", 800, 600);
            objc_msgSend(obj, intern_sel("setWindow:"), win as usize, 0, 0, 0);
        }
    }
    {
        let mut st = extra().lock().unwrap();
        let entry = st.wc_state.entry(obj as usize).or_default();
        entry.window_loaded = true;
        entry.loading = false;
    }
    objc_msgSend(obj, intern_sel("windowDidLoad"), 0, 0, 0, 0);
    std::ptr::null_mut()
}

extern "C" fn wc_window(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if obj.is_null() {
        return std::ptr::null_mut();
    }
    let (win, loaded, loading) = {
        let st = extra().lock().unwrap();
        st.wc_state
            .get(&(obj as usize))
            .map(|w| (w.window, w.window_loaded, w.loading))
            .unwrap_or((0, false, false))
    };
    if (win == 0 || !loaded) && !loading {
        objc_msgSend(obj, intern_sel("loadWindow"), 0, 0, 0, 0);
    }
    extra().lock().unwrap().wc_state.get(&(obj as usize)).map(|w| w.window).unwrap_or(0) as *mut c_void
}

extern "C" fn wc_set_window(obj: *mut c_void, _: *const c_char, win: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    retain_objc(win);
    let (old_win, pending_cvc) = {
        let mut st = extra().lock().unwrap();
        let entry = st.wc_state.entry(obj as usize).or_default();
        let prev = entry.window;
        entry.window = win;
        if win != 0 {
            entry.window_loaded = true;
        }
        (prev, entry.content_view_controller)
    };
    if win != 0 {
        objc_msgSend(win as *mut c_void, intern_sel("setWindowController:"), obj as usize, 0, 0, 0);
        if pending_cvc != 0 {
            let cur_cvc = objc_msgSend(win as *mut c_void, intern_sel("contentViewController"), 0, 0, 0, 0);
            if cur_cvc.is_null() {
                objc_msgSend(win as *mut c_void, intern_sel("setContentViewController:"), pending_cvc, 0, 0, 0);
            }
        }
    }
    release_objc(old_win);
    std::ptr::null_mut()
}

extern "C" fn wc_content_view_controller(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let (win, cvc) = extra()
        .lock()
        .unwrap()
        .wc_state
        .get(&(obj as usize))
        .map(|w| (w.window, w.content_view_controller))
        .unwrap_or((0, 0));
    if win != 0 {
        let w_cvc = objc_msgSend(win as *mut c_void, intern_sel("contentViewController"), 0, 0, 0, 0);
        if !w_cvc.is_null() {
            return w_cvc;
        }
    }
    cvc as *mut c_void
}

extern "C" fn wc_set_content_view_controller(obj: *mut c_void, _: *const c_char, vc: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let win = {
        let mut st = extra().lock().unwrap();
        let entry = st.wc_state.entry(obj as usize).or_default();
        entry.content_view_controller = vc;
        entry.window
    };
    if win != 0 {
        objc_msgSend(win as *mut c_void, intern_sel("setContentViewController:"), vc, 0, 0, 0);
    }
    std::ptr::null_mut()
}

extern "C" fn wc_show_window(obj: *mut c_void, _: *const c_char, sender: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let win = objc_msgSend(obj, intern_sel("window"), 0, 0, 0, 0);
    if !win.is_null() {
        let cvc = objc_msgSend(win, intern_sel("contentViewController"), 0, 0, 0, 0);
        if !cvc.is_null() {
            objc_msgSend(cvc, intern_sel("viewWillAppear"), 0, 0, 0, 0);
        }
        objc_msgSend(win, intern_sel("makeKeyAndOrderFront:"), sender, 0, 0, 0);
        if !cvc.is_null() {
            objc_msgSend(cvc, intern_sel("viewDidAppear"), 0, 0, 0, 0);
        }
    }
    std::ptr::null_mut()
}

extern "C" fn wc_close(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let win = extra().lock().unwrap().wc_state.get(&(obj as usize)).map(|w| w.window).unwrap_or(0);
    if win != 0 {
        objc_msgSend(win as *mut c_void, intern_sel("close"), 0, 0, 0, 0);
    }
    std::ptr::null_mut()
}

// --- NSScreen ---

/// The `NSScreen` of each display, by display id.
fn screen_objects() -> &'static Mutex<HashMap<u32, usize>> {
    static M: OnceLock<Mutex<HashMap<u32, usize>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn screen_for(id: u32) -> *mut c_void {
    let mut map = screen_objects().lock().unwrap();
    *map.entry(id).or_insert_with(|| class_createInstance(objc_getClass(c"NSScreen".as_ptr()), 0) as usize) as *mut c_void
}

/// The display an `NSScreen` stands for; the main one if it has been unplugged.
fn display_of(screen: *mut c_void) -> Display {
    let id = screen_objects().lock().unwrap().iter().find(|(_, &o)| o == screen as usize).map(|(&id, _)| id);
    let mut all = displays();
    let i = all.iter().position(|d| Some(d.id) == id).unwrap_or(0);
    all.swap_remove(i)
}

extern "C" fn screen_main(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    screen_for(main_display().id)
}
extern "C" fn screen_screens(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    nsarray_from_vec(displays().iter().map(|d| screen_for(d.id)).collect())
}
extern "C" fn screen_backing_scale_factor(obj: *mut c_void, _: *const c_char) -> f64 {
    display_of(obj).backing_scale() as f64
}
/// Cocoa measures up from the bottom-left corner of the main display.
extern "C" fn screen_frame(obj: *mut c_void, _: *const c_char) -> CGRect {
    let d = display_of(obj);
    let main = main_display();
    CGRect::new(d.x as f64, main.height as f64 - (d.y as f64 + d.height as f64), d.width as f64, d.height as f64)
}
extern "C" fn screen_device_description(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    init_foundation_classes();
    let d = display_of(obj);
    let size = |w: f64, h: f64| {
        let cls = objc_getClass(c"NSValue".as_ptr()) as *mut c_void;
        objc_msgSend(cls, intern_sel("valueWithSize:"), w.to_bits() as usize, h.to_bits() as usize, 0, 0)
    };
    let dpi = 72.0 * d.backing_scale() as f64;
    nsdict_from_pairs(vec![
        (nsstring_from_str("NSScreenNumber"), nsnumber_int(d.id as i64)),
        (nsstring_from_str("NSDeviceColorSpaceName"), nsstring_from_str("NSCalibratedRGBColorSpace")),
        (nsstring_from_str("NSDeviceBitsPerSample"), nsnumber_int(8)),
        (nsstring_from_str("NSDeviceIsScreen"), nsstring_from_str("YES")),
        (nsstring_from_str("NSDeviceSize"), size(d.width as f64, d.height as f64)),
        (nsstring_from_str("NSDeviceResolution"), size(dpi, dpi)),
    ])
}
extern "C" fn screen_color_space(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let cls = objc_getClass(b"NSColorSpace\0".as_ptr() as *const c_char);
    if cls.is_null() {
        return std::ptr::null_mut();
    }
    let cs = objc_msgSend(cls as *mut c_void, intern_sel("sRGBColorSpace"), 0, 0, 0, 0);
    if cs.is_null() { class_createInstance(cls, 0) } else { cs }
}
extern "C" fn screen_refresh_interval(obj: *mut c_void, _: *const c_char) -> f64 {
    1.0 / display_of(obj).refresh_hz
}
extern "C" fn screen_max_fps(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    display_of(obj).refresh_hz.round() as usize as *mut c_void
}
extern "C" fn screen_edr_one(_: *mut c_void, _: *const c_char) -> f64 {
    1.0
}
extern "C" fn screen_localized_name(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    init_foundation_classes();
    let d = display_of(obj);
    nsstring_from_str(if d.is_built_in() || d.description.is_empty() { "Built-in Display" } else { &d.description })
}
pub(crate) extern "C" fn create_display_link_for_target_selector(
    _obj: *mut c_void,
    _sel: *const c_char,
    target: usize,
    sel: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    let _ = obuntu_bridge_cg::cv_display::init_cadisplaylink_class();
    let dl_cls = objc_getClass(b"CADisplayLink\0".as_ptr() as *const c_char);
    if dl_cls.is_null() {
        return std::ptr::null_mut();
    }
    objc_msgSend(
        dl_cls as *mut c_void,
        intern_sel("displayLinkWithTarget:selector:"),
        target,
        sel,
        0,
        0,
    )
}

// --- NSEvent ---

extern "C" fn event_zero_u(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    std::ptr::null_mut()
}
extern "C" fn event_zero_f64(_: *mut c_void, _: *const c_char) -> f64 { 0.0 }
extern "C" fn event_zero_pt(_: *mut c_void, _: *const c_char) -> CGPoint { CGPoint::default() }
extern "C" fn event_chars(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    nsstring_from_str("")
}
extern "C" fn event_add_local_monitor(_: *mut c_void, _: *const c_char, mask: usize, handler: usize, _: usize, _: usize) -> *mut c_void {
    let ns_obj = objc_getClass(b"NSObject\0".as_ptr() as *const c_char);
    let token = class_createInstance(ns_obj, 0);
    if !token.is_null() {
        extra().lock().unwrap().event_monitors.insert(token as usize, (mask, handler));
    }
    token
}
extern "C" fn event_remove_monitor(_: *mut c_void, _: *const c_char, token: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().event_monitors.remove(&token);
    std::ptr::null_mut()
}

// --- NSPasteboard ---

extern "C" fn pb_general(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    singleton(&GENERAL_PASTEBOARD, b"NSPasteboard\0")
}
extern "C" fn pb_clear(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = extra().lock().unwrap();
    st.pasteboard_items.clear();
    st.pasteboard_change_count += 1;
    st.pasteboard_change_count as usize as *mut c_void
}
extern "C" fn pb_set_string(_: *mut c_void, _: *const c_char, s: usize, ty: usize, _: usize, _: usize) -> *mut c_void {
    let text = extract_string(s as *const c_void);
    let key = extract_string(ty as *const c_void);
    let mut st = extra().lock().unwrap();
    st.pasteboard_items.insert(if key.is_empty() { "public.utf8-plain-text".into() } else { key }, text);
    st.pasteboard_change_count += 1;
    1usize as *mut c_void
}
extern "C" fn pb_string_for_type(_: *mut c_void, _: *const c_char, ty: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let key = extract_string(ty as *const c_void);
    let st = extra().lock().unwrap();
    let val = st.pasteboard_items.get(&key)
        .or_else(|| st.pasteboard_items.get("public.utf8-plain-text"))
        .cloned();
    match val {
        Some(v) => nsstring_from_str(&v),
        None => std::ptr::null_mut(),
    }
}
extern "C" fn pb_change_count(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().pasteboard_change_count as usize as *mut c_void
}
extern "C" fn pb_types(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let keys: Vec<String> = extra().lock().unwrap().pasteboard_items.keys().cloned().collect();
    let objs: Vec<*mut c_void> = keys.iter().map(|k| nsstring_from_str(k)).collect();
    let arr = nsarray_from_vec(objs.clone());
    for o in objs { objc_release(o); }
    arr
}

// --- NSWorkspace ---

extern "C" fn ws_shared(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    singleton(&SHARED_WORKSPACE, b"NSWorkspace\0")
}
extern "C" fn ws_notif_center(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let cls = objc_getClass(b"NSNotificationCenter\0".as_ptr() as *const c_char);
    if cls.is_null() { std::ptr::null_mut() } else { objc_msgSend(cls as *mut c_void, intern_sel("defaultCenter"), 0, 0, 0, 0) }
}
extern "C" fn ws_running_apps(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    nsarray_from_vec(Vec::new())
}
extern "C" fn ws_bool_no(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    std::ptr::null_mut()
}
extern "C" fn ws_url_for_bundle_id(_: *mut c_void, _: *const c_char, bid: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let want = extract_string(bid as *const c_void);
    if want.is_empty() {
        return std::ptr::null_mut();
    }
    let bundle_cls = objc_getClass(b"NSBundle\0".as_ptr() as *const c_char);
    if !bundle_cls.is_null() {
        let main_b = objc_msgSend(bundle_cls as *mut c_void, intern_sel("mainBundle"), 0, 0, 0, 0);
        if !main_b.is_null() {
            let cur_id = extract_string(objc_msgSend(main_b, intern_sel("bundleIdentifier"), 0, 0, 0, 0));
            if !cur_id.is_empty() && cur_id == want {
                return objc_msgSend(main_b, intern_sel("bundleURL"), 0, 0, 0, 0);
            }
        }
    }
    std::ptr::null_mut()
}
extern "C" fn ws_url_for_open_url(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    std::ptr::null_mut()
}

// --- NSAppearance ---

#[repr(C)]
struct AppleBlock {
    isa: *const c_void,
    flags: i32,
    reserved: i32,
    invoke: *const c_void,
}

fn make_appearance(name: &str) -> *mut c_void {
    let cls = objc_getClass(b"NSAppearance\0".as_ptr() as *const c_char);
    let inst = class_createInstance(cls, 0);
    extra().lock().unwrap().appearance_names.insert(inst as usize, name.to_owned());
    inst
}

/// Return the process-wide current `NSAppearance` (always non-null).
pub(crate) fn current_appearance() -> *mut c_void {
    let existing = CURRENT_APPEARANCE.load(Ordering::Acquire);
    if existing != 0 {
        return existing as *mut c_void;
    }
    let def = make_appearance("NSAppearanceNameDarkAqua");
    match CURRENT_APPEARANCE.compare_exchange(0, def as usize, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => def,
        Err(prev) => prev as *mut c_void,
    }
}

extern "C" fn app_appearance_named(_: *mut c_void, _: *const c_char, name: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let s = extract_string(name as *const c_void);
    make_appearance(if s.is_empty() { "NSAppearanceNameDarkAqua" } else { &s })
}
extern "C" fn app_appearance_current(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    current_appearance()
}
extern "C" fn app_appearance_set_current(_: *mut c_void, _: *const c_char, ap: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    CURRENT_APPEARANCE.store(ap, Ordering::Release);
    std::ptr::null_mut()
}
extern "C" fn app_appearance_name(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let s = extra().lock().unwrap().appearance_names.get(&(obj as usize)).cloned()
        .unwrap_or_else(|| "NSAppearanceNameDarkAqua".to_owned());
    nsstring_from_str(&s)
}
extern "C" fn app_appearance_perform_as_current(obj: *mut c_void, _: *const c_char, block: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let prev = CURRENT_APPEARANCE.swap(obj as usize, Ordering::AcqRel);
    if block >= 0x1000 {
        let invoke = unsafe { (*(block as *const AppleBlock)).invoke };
        if (invoke as usize) >= 0x1000 {
            let f: extern "C" fn(*mut c_void) = unsafe { std::mem::transmute(invoke) };
            f(block as *mut c_void);
        }
    }
    CURRENT_APPEARANCE.store(prev, Ordering::Release);
    std::ptr::null_mut()
}
extern "C" fn app_appearance_best_match(obj: *mut c_void, _: *const c_char, names: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let my_name = extra()
        .lock()
        .unwrap()
        .appearance_names
        .get(&(obj as usize))
        .cloned()
        .unwrap_or_else(|| "NSAppearanceNameDarkAqua".to_owned());
    if names != 0 {
        let arr = names as *mut c_void;
        let count = objc_msgSend(arr, intern_sel("count"), 0, 0, 0, 0) as usize;
        let obj_at = intern_sel("objectAtIndex:");
        let mut first = std::ptr::null_mut();
        for i in 0..count {
            let item = objc_msgSend(arr, obj_at, i, 0, 0, 0);
            if i == 0 {
                first = item;
            }
            if extract_string(item) == my_name {
                return item;
            }
        }
        if !first.is_null() {
            return first;
        }
    }
    nsstring_from_str(&my_name)
}

// --- NSAlert / NSSavePanel / NSOpenPanel ---

extern "C" fn alert_set_msg(obj: *mut c_void, _: *const c_char, s: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().alert_message.insert(obj as usize, extract_string(s as *const c_void));
    std::ptr::null_mut()
}
extern "C" fn alert_msg(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let s = extra().lock().unwrap().alert_message.get(&(obj as usize)).cloned().unwrap_or_default();
    nsstring_from_str(&s)
}
extern "C" fn alert_set_info(obj: *mut c_void, _: *const c_char, s: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().alert_info.insert(obj as usize, extract_string(s as *const c_void));
    std::ptr::null_mut()
}
extern "C" fn alert_info(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let s = extra().lock().unwrap().alert_info.get(&(obj as usize)).cloned().unwrap_or_default();
    nsstring_from_str(&s)
}
extern "C" fn alert_set_style(obj: *mut c_void, _: *const c_char, st: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().alert_style.insert(obj as usize, st);
    std::ptr::null_mut()
}
extern "C" fn alert_style(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().alert_style.get(&(obj as usize)).copied().unwrap_or(0) as *mut c_void
}
extern "C" fn alert_run_modal(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    1000usize as *mut c_void // NSAlertFirstButtonReturn
}

extern "C" fn save_panel_new(cls: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    class_createInstance(cls as *const ObjcClass, 0)
}
extern "C" fn save_panel_set_name(obj: *mut c_void, _: *const c_char, s: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().panel_name.insert(obj as usize, extract_string(s as *const c_void));
    std::ptr::null_mut()
}
extern "C" fn save_panel_name(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let s = extra().lock().unwrap().panel_name.get(&(obj as usize)).cloned().unwrap_or_default();
    nsstring_from_str(&s)
}
extern "C" fn save_panel_set_dir(obj: *mut c_void, _: *const c_char, u: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().panel_dir.insert(obj as usize, u);
    std::ptr::null_mut()
}
extern "C" fn save_panel_dir(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().panel_dir.get(&(obj as usize)).copied().unwrap_or(0) as *mut c_void
}
extern "C" fn open_panel_urls(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    nsarray_from_vec(Vec::new())
}
extern "C" fn open_panel_set_files(obj: *mut c_void, _: *const c_char, f: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().panel_flags.entry(obj as usize).or_insert((true, false, false)).0 = f != 0;
    std::ptr::null_mut()
}
extern "C" fn open_panel_set_dirs(obj: *mut c_void, _: *const c_char, f: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().panel_flags.entry(obj as usize).or_insert((true, false, false)).1 = f != 0;
    std::ptr::null_mut()
}
extern "C" fn open_panel_set_multi(obj: *mut c_void, _: *const c_char, f: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().panel_flags.entry(obj as usize).or_insert((true, false, false)).2 = f != 0;
    std::ptr::null_mut()
}

// --- NSOpenGLContext / NSOpenGLPixelFormat / NSOpenGLView ---

extern "C" fn gl_init_self(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void { obj }
extern "C" fn gl_current_ctx(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    CURRENT_GL_CONTEXT.load(Ordering::Acquire) as *mut c_void
}
extern "C" fn gl_clear_ctx(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    CURRENT_GL_CONTEXT.store(0, Ordering::Release);
    std::ptr::null_mut()
}
extern "C" fn gl_make_current(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    CURRENT_GL_CONTEXT.store(obj as usize, Ordering::Release);
    std::ptr::null_mut()
}
extern "C" fn gl_set_view(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().gl_view.insert(obj as usize, v);
    std::ptr::null_mut()
}
extern "C" fn gl_view(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().gl_view.get(&(obj as usize)).copied().unwrap_or(0) as *mut c_void
}
extern "C" fn gl_pf_vscreens(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    1usize as *mut c_void
}
extern "C" fn gl_view_init_pf(obj: *mut c_void, _: *const c_char, pf: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().gl_view_pf.insert(obj as usize, pf);
    obj
}
extern "C" fn gl_view_get_ctx(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let st = extra().lock().unwrap();
    if let Some(&c) = st.gl_view_ctx.get(&(obj as usize)) {
        return c as *mut c_void;
    }
    drop(st);
    let cls = objc_getClass(b"NSOpenGLContext\0".as_ptr() as *const c_char);
    let ctx = class_createInstance(cls, 0);
    extra().lock().unwrap().gl_view_ctx.insert(obj as usize, ctx as usize);
    ctx
}
extern "C" fn gl_view_set_ctx(obj: *mut c_void, _: *const c_char, ctx: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().gl_view_ctx.insert(obj as usize, ctx);
    std::ptr::null_mut()
}

// --- NSTrackingArea / NSCursor ---

extern "C" fn ta_init(obj: *mut c_void, _: *const c_char, opts: usize, owner: usize, info: usize, _: usize) -> *mut c_void {
    let r = obuntu_abi_objc::dispatch::msg_rect_arg();
    let rect = CGRect::new(r[0], r[1], r[2], r[3]);
    extra().lock().unwrap().tracking_areas.insert(obj as usize, (rect, opts, owner, info));
    obj
}
pub fn tracking_area_rect(area: usize) -> CGRect {
    extra().lock().unwrap().tracking_areas.get(&area).map_or(CGRect::new(0.0, 0.0, 0.0, 0.0), |v| v.0)
}
extern "C" fn ta_rect(obj: *mut c_void, _: *const c_char) -> CGRect {
    tracking_area_rect(obj as usize)
}
extern "C" fn ta_user_info(obj: *mut c_void, _: *const c_char) -> *mut c_void {
    extra().lock().unwrap().tracking_areas.get(&(obj as usize)).map_or(0, |v| v.3) as *mut c_void
}
extern "C" fn ta_options(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().tracking_areas.get(&(obj as usize)).map(|v| v.1).unwrap_or(0) as *mut c_void
}
extern "C" fn ta_owner(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().tracking_areas.get(&(obj as usize)).map(|v| v.2).unwrap_or(0) as *mut c_void
}
extern "C" fn cursor_singleton(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    singleton(&ARROW_CURSOR, b"NSCursor\0")
}

// --- NSBezierPath / NSAffineTransform / NSGraphicsContext ---

extern "C" fn bezier_new(cls: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    class_createInstance(cls as *const ObjcClass, 0)
}
extern "C" fn bezier_add_pt(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let fp = obuntu_abi_objc::dispatch::msg_fp_args();
    extra().lock().unwrap().bezier_points.entry(obj as usize).or_default().push((fp[0], fp[1]));
    std::ptr::null_mut()
}
extern "C" fn bezier_set_lw(obj: *mut c_void, _: *const c_char, bits: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let w = obuntu_abi_objc::dispatch::msg_f64(0, bits);
    extra().lock().unwrap().bezier_widths.insert(obj as usize, w.max(0.5));
    std::ptr::null_mut()
}
extern "C" fn bezier_lw(obj: *mut c_void, _: *const c_char) -> f64 {
    extra().lock().unwrap().bezier_widths.get(&(obj as usize)).copied().unwrap_or(1.0)
}
extern "C" fn bezier_count(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().bezier_points.get(&(obj as usize)).map(|v| v.len()).unwrap_or(0) as *mut c_void
}
extern "C" fn bezier_clear(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if let Some(v) = extra().lock().unwrap().bezier_points.get_mut(&(obj as usize)) { v.clear(); }
    std::ptr::null_mut()
}

extern "C" fn xform_new(cls: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let inst = class_createInstance(cls as *const ObjcClass, 0);
    extra().lock().unwrap().transforms.insert(inst as usize, CGAffineTransform::default());
    inst
}
extern "C" fn xform_translate(obj: *mut c_void, _: *const c_char, tx_bits: usize, ty_bits: usize, _: usize, _: usize) -> *mut c_void {
    let (tx, ty) = (obuntu_abi_objc::dispatch::msg_f64(0, tx_bits), obuntu_abi_objc::dispatch::msg_f64(1, ty_bits));
    let mut st = extra().lock().unwrap();
    let m = st.transforms.entry(obj as usize).or_default();
    m.tx += m.a * tx + m.c * ty;
    m.ty += m.b * tx + m.d * ty;
    std::ptr::null_mut()
}
extern "C" fn xform_scale(obj: *mut c_void, _: *const c_char, sx_bits: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let s = obuntu_abi_objc::dispatch::msg_f64(0, sx_bits);
    let mut st = extra().lock().unwrap();
    let m = st.transforms.entry(obj as usize).or_default();
    m.a *= s; m.b *= s; m.c *= s; m.d *= s;
    std::ptr::null_mut()
}

extern "C" fn gfx_with_cg(cls: *mut c_void, _: *const c_char, cg: usize, flipped: usize, _: usize, _: usize) -> *mut c_void {
    let inst = class_createInstance(cls as *const ObjcClass, 0);
    extra().lock().unwrap().gfx_contexts.insert(inst as usize, (cg, flipped != 0));
    inst
}
extern "C" fn gfx_with_bitmap_rep(cls: *mut c_void, _: *const c_char, rep: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let (w, h) = crate::image::bitmap_rep_dimensions(rep as *mut c_void);
    let cg = Box::into_raw(Box::new(CGContext::new(w, h))) as usize;
    let inst = class_createInstance(cls as *const ObjcClass, 0);
    extra().lock().unwrap().gfx_contexts.insert(inst as usize, (cg, false));
    inst
}
extern "C" fn gfx_current(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    CURRENT_GFX_CONTEXT.load(Ordering::Acquire) as *mut c_void
}
extern "C" fn gfx_set_current(_: *mut c_void, _: *const c_char, ctx: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    CURRENT_GFX_CONTEXT.store(ctx, Ordering::Release);
    std::ptr::null_mut()
}
extern "C" fn gfx_cg_context(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().gfx_contexts.get(&(obj as usize)).map(|v| v.0).unwrap_or(0) as *mut c_void
}
extern "C" fn gfx_is_flipped(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().gfx_contexts.get(&(obj as usize)).map(|v| v.1 as usize).unwrap_or(0) as *mut c_void
}
extern "C" fn gfx_save_state(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let cg = current_graphics_cg_context();
    if !cg.is_null() { unsafe { (&mut *(cg as *mut CGContext)).save_gstate(); } }
    std::ptr::null_mut()
}
extern "C" fn gfx_restore_state(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let cg = current_graphics_cg_context();
    if !cg.is_null() { unsafe { (&mut *(cg as *mut CGContext)).restore_gstate(); } }
    std::ptr::null_mut()
}

// --- NSAttributedString / NSMutableAttributedString ---

extern "C" fn attr_init_str(obj: *mut c_void, _: *const c_char, s: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().attr_strings.insert(obj as usize, extract_string(s as *const c_void));
    obj
}
extern "C" fn attr_string(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let s = extra().lock().unwrap().attr_strings.get(&(obj as usize)).cloned().unwrap_or_default();
    nsstring_from_str(&s)
}
extern "C" fn attr_length(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().attr_strings.get(&(obj as usize)).map(|s| s.encode_utf16().count()).unwrap_or(0) as *mut c_void
}
extern "C" fn mattr_append(obj: *mut c_void, _: *const c_char, other: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = extra().lock().unwrap();
    let add = st.attr_strings.get(&other).cloned().unwrap_or_default();
    st.attr_strings.entry(obj as usize).or_default().push_str(&add);
    std::ptr::null_mut()
}
extern "C" fn mattr_set(obj: *mut c_void, _: *const c_char, other: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = extra().lock().unwrap();
    let val = st.attr_strings.get(&other).cloned().unwrap_or_default();
    st.attr_strings.insert(obj as usize, val);
    std::ptr::null_mut()
}

// --- NSPopover / NSStatusBar / NSStatusItem ---

extern "C" fn popover_set_vc(obj: *mut c_void, _: *const c_char, vc: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().popover_state.entry(obj as usize).or_insert((0, 0, false)).0 = vc;
    std::ptr::null_mut()
}
extern "C" fn popover_vc(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().popover_state.get(&(obj as usize)).map(|v| v.0).unwrap_or(0) as *mut c_void
}
extern "C" fn popover_show(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().popover_state.entry(obj as usize).or_insert((0, 0, false)).2 = true;
    std::ptr::null_mut()
}
extern "C" fn popover_close(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().popover_state.entry(obj as usize).or_insert((0, 0, false)).2 = false;
    std::ptr::null_mut()
}
extern "C" fn popover_is_shown(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().popover_state.get(&(obj as usize)).map(|v| v.2 as usize).unwrap_or(0) as *mut c_void
}

extern "C" fn status_bar_system(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    singleton(&SYSTEM_STATUS_BAR, b"NSStatusBar\0")
}
extern "C" fn status_bar_new_item(_: *mut c_void, _: *const c_char, len_bits: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let cls = objc_getClass(b"NSStatusItem\0".as_ptr() as *const c_char);
    let item = class_createInstance(cls, 0);
    let btn_cls = objc_getClass(b"NSButton\0".as_ptr() as *const c_char);
    let btn = if btn_cls.is_null() { std::ptr::null_mut() } else { class_createInstance(btn_cls, 0) };
    let len = obuntu_abi_objc::dispatch::msg_f64(0, len_bits);
    extra().lock().unwrap().status_items.insert(item as usize, (btn as usize, 0, len, true));
    item
}
/// Height of the system menu/status bar in points.
pub const SYSTEM_STATUS_BAR_THICKNESS: f64 = 24.0;

extern "C" fn status_bar_thickness(_: *mut c_void, _: *const c_char) -> f64 {
    SYSTEM_STATUS_BAR_THICKNESS
}
extern "C" fn status_item_button(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().status_items.get(&(obj as usize)).map(|v| v.0).unwrap_or(0) as *mut c_void
}
extern "C" fn status_item_menu(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().status_items.get(&(obj as usize)).map(|v| v.1).unwrap_or(0) as *mut c_void
}
extern "C" fn status_item_set_menu(obj: *mut c_void, _: *const c_char, m: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().status_items.entry(obj as usize).or_insert((0, 0, -1.0, true)).1 = m;
    std::ptr::null_mut()
}
extern "C" fn status_item_visible(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().status_items.get(&(obj as usize)).map(|v| v.3 as usize).unwrap_or(1) as *mut c_void
}
extern "C" fn status_item_set_visible(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().status_items.entry(obj as usize).or_insert((0, 0, -1.0, true)).3 = v != 0;
    std::ptr::null_mut()
}

/// Register all core extra AppKit classes and return `(class_name, class_ptr)` pairs.
pub fn register_extra_classes(
    responder: *const ObjcClass,
    ns_window: *const ObjcClass,
    ns_view: *const ObjcClass,
) -> Vec<(&'static str, *const ObjcClass)> {
    let ns_obj = objc_getClass(b"NSObject\0".as_ptr() as *const c_char);

    let view_controller = reg_class("NSViewController", responder);
    add_method(view_controller, "init", vc_init as *const c_void);
    add_method(view_controller, "initWithCoder:", vc_init as *const c_void);
    add_method(view_controller, "initWithNibName:bundle:", vc_init_nib as *const c_void);
    add_method(view_controller, "nibName", vc_nib_name as *const c_void);
    add_method(view_controller, "nibBundle", vc_nib_bundle as *const c_void);
    add_method(view_controller, "storyboard", vc_storyboard as *const c_void);
    add_method(view_controller, "setStoryboard:", vc_set_storyboard as *const c_void);
    add_method(view_controller, "representedObject", vc_represented_object as *const c_void);
    add_method(view_controller, "setRepresentedObject:", vc_set_represented_object as *const c_void);
    add_method(view_controller, "parentViewController", vc_parent as *const c_void);
    add_method(view_controller, "childViewControllers", vc_children as *const c_void);
    add_method(view_controller, "addChildViewController:", vc_add_child as *const c_void);
    add_method(view_controller, "removeFromParentViewController", vc_remove_from_parent as *const c_void);
    add_method(view_controller, "isViewLoaded", vc_is_view_loaded as *const c_void);
    add_method(view_controller, "viewIfLoaded", vc_view_if_loaded as *const c_void);
    add_method(view_controller, "view", vc_view as *const c_void);
    add_method(view_controller, "setView:", vc_set_view as *const c_void);
    add_method(view_controller, "loadView", vc_load_view as *const c_void);
    add_method(view_controller, "viewDidLoad", noop_method as *const c_void);
    add_method(view_controller, "viewWillAppear", noop_method as *const c_void);
    add_method(view_controller, "viewDidAppear", noop_method as *const c_void);
    add_method(view_controller, "viewWillDisappear", noop_method as *const c_void);
    add_method(view_controller, "viewDidDisappear", noop_method as *const c_void);
    add_method(view_controller, "viewWillLayout", noop_method as *const c_void);
    add_method(view_controller, "viewDidLayout", noop_method as *const c_void);
    add_method(view_controller, "title", vc_title as *const c_void);
    add_method(view_controller, "setTitle:", vc_set_title as *const c_void);

    let window_controller = reg_class("NSWindowController", responder);
    add_method(window_controller, "init", wc_init as *const c_void);
    add_method(window_controller, "initWithCoder:", wc_init as *const c_void);
    add_method(window_controller, "initWithWindow:", wc_init_window as *const c_void);
    add_method(window_controller, "initWithWindowNibName:", wc_init_window_nib_name as *const c_void);
    add_method(window_controller, "initWithWindowNibName:owner:", wc_init_window_nib_name_owner as *const c_void);
    add_method(window_controller, "windowNibName", wc_window_nib_name as *const c_void);
    add_method(window_controller, "owner", wc_owner as *const c_void);
    add_method(window_controller, "storyboard", wc_storyboard as *const c_void);
    add_method(window_controller, "setStoryboard:", wc_set_storyboard as *const c_void);
    add_method(window_controller, "document", wc_document as *const c_void);
    add_method(window_controller, "setDocument:", wc_set_document as *const c_void);
    add_method(window_controller, "isWindowLoaded", wc_is_window_loaded as *const c_void);
    add_method(window_controller, "loadWindow", wc_load_window as *const c_void);
    add_method(window_controller, "windowWillLoad", noop_method as *const c_void);
    add_method(window_controller, "windowDidLoad", noop_method as *const c_void);
    add_method(window_controller, "window", wc_window as *const c_void);
    add_method(window_controller, "setWindow:", wc_set_window as *const c_void);
    add_method(window_controller, "contentViewController", wc_content_view_controller as *const c_void);
    add_method(window_controller, "setContentViewController:", wc_set_content_view_controller as *const c_void);
    add_method(window_controller, "showWindow:", wc_show_window as *const c_void);
    add_method(window_controller, "close", wc_close as *const c_void);

    let screen = reg_class("NSScreen", ns_obj);
    add_class_method(screen, "mainScreen", screen_main as *const c_void);
    add_class_method(screen, "screens", screen_screens as *const c_void);
    add_method(screen, "backingScaleFactor", screen_backing_scale_factor as *const c_void);
    add_method(screen, "frame", screen_frame as *const c_void);
    add_method(screen, "visibleFrame", screen_frame as *const c_void);
    add_method(screen, "deviceDescription", screen_device_description as *const c_void);
    add_method(screen, "colorSpace", screen_color_space as *const c_void);
    add_method(screen, "minimumRefreshInterval", screen_refresh_interval as *const c_void);
    add_method(screen, "maximumRefreshInterval", screen_refresh_interval as *const c_void);
    add_method(screen, "displayUpdateGranularity", screen_refresh_interval as *const c_void);
    add_method(screen, "maximumFramesPerSecond", screen_max_fps as *const c_void);
    add_method(
        screen,
        "maximumPotentialExtendedDynamicRangeColorComponentValue",
        screen_edr_one as *const c_void,
    );
    add_method(
        screen,
        "maximumExtendedDynamicRangeColorComponentValue",
        screen_edr_one as *const c_void,
    );
    add_method(
        screen,
        "maximumReferenceExtendedDynamicRangeColorComponentValue",
        screen_edr_one as *const c_void,
    );
    add_method(screen, "localizedName", screen_localized_name as *const c_void);
    add_method(screen, "displayLinkWithTarget:selector:", create_display_link_for_target_selector as *const c_void);

    let event = reg_class("NSEvent", ns_obj);
    add_class_method(event, "modifierFlags", event_zero_u as *const c_void);
    add_class_method(event, "pressedMouseButtons", event_zero_u as *const c_void);
    add_class_method(event, "mouseLocation", event_zero_pt as *const c_void);
    add_class_method(event, "addLocalMonitorForEventsMatchingMask:handler:", event_add_local_monitor as *const c_void);
    add_class_method(event, "removeMonitor:", event_remove_monitor as *const c_void);
    add_method(event, "type", event_zero_u as *const c_void);
    add_method(event, "modifierFlags", event_zero_u as *const c_void);
    add_method(event, "keyCode", event_zero_u as *const c_void);
    add_method(event, "characters", event_chars as *const c_void);
    add_method(event, "charactersIgnoringModifiers", event_chars as *const c_void);
    add_method(event, "timestamp", event_zero_f64 as *const c_void);
    add_method(event, "locationInWindow", event_zero_pt as *const c_void);
    add_method(event, "deltaX", event_zero_f64 as *const c_void);
    add_method(event, "deltaY", event_zero_f64 as *const c_void);
    add_method(event, "scrollingDeltaX", event_zero_f64 as *const c_void);
    add_method(event, "scrollingDeltaY", event_zero_f64 as *const c_void);
    add_method(event, "buttonNumber", event_zero_u as *const c_void);
    add_method(event, "clickCount", event_zero_u as *const c_void);

    let pasteboard = reg_class("NSPasteboard", ns_obj);
    add_class_method(pasteboard, "generalPasteboard", pb_general as *const c_void);
    add_method(pasteboard, "clearContents", pb_clear as *const c_void);
    add_method(pasteboard, "setString:forType:", pb_set_string as *const c_void);
    add_method(pasteboard, "stringForType:", pb_string_for_type as *const c_void);
    add_method(pasteboard, "changeCount", pb_change_count as *const c_void);
    add_method(pasteboard, "types", pb_types as *const c_void);
    add_method(pasteboard, "declareTypes:owner:", pb_clear as *const c_void);

    let workspace = reg_class("NSWorkspace", ns_obj);
    add_class_method(workspace, "sharedWorkspace", ws_shared as *const c_void);
    add_method(workspace, "notificationCenter", ws_notif_center as *const c_void);
    add_method(workspace, "runningApplications", ws_running_apps as *const c_void);
    add_method(workspace, "openURL:", noop_method as *const c_void);
    add_method(workspace, "openFile:", noop_method as *const c_void);
    add_method(workspace, "URLForApplicationWithBundleIdentifier:", ws_url_for_bundle_id as *const c_void);
    add_method(workspace, "URLForApplicationToOpenURL:", ws_url_for_open_url as *const c_void);
    add_method(workspace, "accessibilityDisplayShouldIncreaseContrast", ws_bool_no as *const c_void);
    add_method(workspace, "accessibilityDisplayShouldReduceTransparency", ws_bool_no as *const c_void);
    add_method(workspace, "accessibilityDisplayShouldInvertColors", ws_bool_no as *const c_void);
    add_method(workspace, "accessibilityDisplayShouldDifferentiateWithoutColor", ws_bool_no as *const c_void);
    add_method(workspace, "accessibilityDisplayShouldReduceMotion", ws_bool_no as *const c_void);

    let appearance = reg_class("NSAppearance", ns_obj);
    add_class_method(appearance, "appearanceNamed:", app_appearance_named as *const c_void);
    add_class_method(appearance, "currentAppearance", app_appearance_current as *const c_void);
    add_class_method(appearance, "setCurrentAppearance:", app_appearance_set_current as *const c_void);
    add_class_method(appearance, "currentDrawingAppearance", app_appearance_current as *const c_void);
    add_method(appearance, "name", app_appearance_name as *const c_void);
    add_method(appearance, "performAsCurrentDrawingAppearance:", app_appearance_perform_as_current as *const c_void);
    add_method(appearance, "bestMatchFromAppearancesWithNames:", app_appearance_best_match as *const c_void);

    let alert = reg_class("NSAlert", ns_obj);
    add_method(alert, "setMessageText:", alert_set_msg as *const c_void);
    add_method(alert, "messageText", alert_msg as *const c_void);
    add_method(alert, "setInformativeText:", alert_set_info as *const c_void);
    add_method(alert, "informativeText", alert_info as *const c_void);
    add_method(alert, "setAlertStyle:", alert_set_style as *const c_void);
    add_method(alert, "alertStyle", alert_style as *const c_void);
    add_method(alert, "addButtonWithTitle:", noop_method as *const c_void);
    add_method(alert, "runModal", alert_run_modal as *const c_void);

    let save_panel = reg_class("NSSavePanel", ns_window);
    add_class_method(save_panel, "savePanel", save_panel_new as *const c_void);
    add_method(save_panel, "setNameFieldStringValue:", save_panel_set_name as *const c_void);
    add_method(save_panel, "nameFieldStringValue", save_panel_name as *const c_void);
    add_method(save_panel, "setDirectoryURL:", save_panel_set_dir as *const c_void);
    add_method(save_panel, "directoryURL", save_panel_dir as *const c_void);
    add_method(save_panel, "URL", noop_method as *const c_void);
    add_method(save_panel, "runModal", noop_method as *const c_void);

    let open_panel = reg_class("NSOpenPanel", save_panel);
    add_class_method(open_panel, "openPanel", save_panel_new as *const c_void);
    add_method(open_panel, "URLs", open_panel_urls as *const c_void);
    add_method(open_panel, "setCanChooseFiles:", open_panel_set_files as *const c_void);
    add_method(open_panel, "setCanChooseDirectories:", open_panel_set_dirs as *const c_void);
    add_method(open_panel, "setAllowsMultipleSelection:", open_panel_set_multi as *const c_void);

    let gl_context = reg_class("NSOpenGLContext", ns_obj);
    add_class_method(gl_context, "currentContext", gl_current_ctx as *const c_void);
    add_class_method(gl_context, "clearCurrentContext", gl_clear_ctx as *const c_void);
    add_method(gl_context, "initWithFormat:shareContext:", gl_init_self as *const c_void);
    add_method(gl_context, "makeCurrentContext", gl_make_current as *const c_void);
    add_method(gl_context, "setView:", gl_set_view as *const c_void);
    add_method(gl_context, "view", gl_view as *const c_void);
    add_method(gl_context, "update", noop_method as *const c_void);
    add_method(gl_context, "flushBuffer", noop_method as *const c_void);
    add_method(gl_context, "setValues:forParameter:", noop_method as *const c_void);
    add_method(gl_context, "getValues:forParameter:", noop_method as *const c_void);

    let gl_pixel_format = reg_class("NSOpenGLPixelFormat", ns_obj);
    add_method(gl_pixel_format, "initWithAttributes:", gl_init_self as *const c_void);
    add_method(gl_pixel_format, "getValues:forAttribute:forVirtualScreen:", noop_method as *const c_void);
    add_method(gl_pixel_format, "numberOfVirtualScreens", gl_pf_vscreens as *const c_void);

    let gl_view_cls = reg_class("NSOpenGLView", ns_view);
    add_method(gl_view_cls, "initWithFrame:pixelFormat:", gl_view_init_pf as *const c_void);
    add_method(gl_view_cls, "openGLContext", gl_view_get_ctx as *const c_void);
    add_method(gl_view_cls, "setOpenGLContext:", gl_view_set_ctx as *const c_void);
    add_method(gl_view_cls, "prepareOpenGL", noop_method as *const c_void);
    add_method(gl_view_cls, "update", noop_method as *const c_void);

    let tracking_area = reg_class("NSTrackingArea", ns_obj);
    add_method(tracking_area, "initWithRect:options:owner:userInfo:", ta_init as *const c_void);
    add_method(tracking_area, "options", ta_options as *const c_void);
    add_method(tracking_area, "rect", ta_rect as *const c_void);
    add_method(tracking_area, "userInfo", ta_user_info as *const c_void);
    add_method(tracking_area, "owner", ta_owner as *const c_void);

    let cursor = reg_class("NSCursor", ns_obj);
    for sel in [
        "arrowCursor", "IBeamCursor", "pointingHandCursor", "closedHandCursor",
        "openHandCursor", "crosshairCursor", "resizeLeftRightCursor", "resizeUpDownCursor",
        "currentCursor",
    ] {
        add_class_method(cursor, sel, cursor_singleton as *const c_void);
    }
    add_class_method(cursor, "hide", noop_method as *const c_void);
    add_class_method(cursor, "unhide", noop_method as *const c_void);
    add_class_method(cursor, "pop", noop_method as *const c_void);
    add_method(cursor, "set", noop_method as *const c_void);
    add_method(cursor, "push", noop_method as *const c_void);

    let bezier = reg_class("NSBezierPath", ns_obj);
    add_class_method(bezier, "bezierPath", bezier_new as *const c_void);
    add_class_method(bezier, "bezierPathWithRect:", bezier_new as *const c_void);
    add_class_method(bezier, "bezierPathWithOvalInRect:", bezier_new as *const c_void);
    add_class_method(bezier, "bezierPathWithRoundedRect:xRadius:yRadius:", bezier_new as *const c_void);
    add_method(bezier, "moveToPoint:", bezier_add_pt as *const c_void);
    add_method(bezier, "lineToPoint:", bezier_add_pt as *const c_void);
    add_method(bezier, "closePath", noop_method as *const c_void);
    add_method(bezier, "setLineWidth:", bezier_set_lw as *const c_void);
    add_method(bezier, "lineWidth", bezier_lw as *const c_void);
    add_method(bezier, "elementCount", bezier_count as *const c_void);
    add_method(bezier, "removeAllPoints", bezier_clear as *const c_void);
    add_method(bezier, "stroke", noop_method as *const c_void);
    add_method(bezier, "fill", noop_method as *const c_void);

    let affine = reg_class("NSAffineTransform", ns_obj);
    add_class_method(affine, "transform", xform_new as *const c_void);
    add_method(affine, "translateXBy:yBy:", xform_translate as *const c_void);
    add_method(affine, "scaleBy:", xform_scale as *const c_void);
    add_method(affine, "concat", noop_method as *const c_void);
    add_method(affine, "invert", noop_method as *const c_void);

    let gfx_ctx = reg_class("NSGraphicsContext", ns_obj);
    add_class_method(gfx_ctx, "currentContext", gfx_current as *const c_void);
    add_class_method(gfx_ctx, "setCurrentContext:", gfx_set_current as *const c_void);
    add_class_method(gfx_ctx, "graphicsContextWithCGContext:flipped:", gfx_with_cg as *const c_void);
    add_class_method(gfx_ctx, "graphicsContextWithBitmapImageRep:", gfx_with_bitmap_rep as *const c_void);
    add_class_method(gfx_ctx, "saveGraphicsState", gfx_save_state as *const c_void);
    add_class_method(gfx_ctx, "restoreGraphicsState", gfx_restore_state as *const c_void);
    add_method(gfx_ctx, "CGContext", gfx_cg_context as *const c_void);
    add_method(gfx_ctx, "graphicsPort", gfx_cg_context as *const c_void);
    add_method(gfx_ctx, "isFlipped", gfx_is_flipped as *const c_void);
    add_method(gfx_ctx, "flushGraphics", noop_method as *const c_void);

    let attr_str = reg_class("NSAttributedString", ns_obj);
    add_method(attr_str, "initWithString:", attr_init_str as *const c_void);
    add_method(attr_str, "initWithString:attributes:", attr_init_str as *const c_void);
    add_method(attr_str, "string", attr_string as *const c_void);
    add_method(attr_str, "length", attr_length as *const c_void);

    let mut_attr_str = reg_class("NSMutableAttributedString", attr_str);
    add_method(mut_attr_str, "appendAttributedString:", mattr_append as *const c_void);
    add_method(mut_attr_str, "setAttributedString:", mattr_set as *const c_void);
    add_method(mut_attr_str, "addAttribute:value:range:", noop_method as *const c_void);

    let popover = reg_class("NSPopover", responder);
    add_method(popover, "setContentViewController:", popover_set_vc as *const c_void);
    add_method(popover, "contentViewController", popover_vc as *const c_void);
    add_method(popover, "showRelativeToRect:ofView:preferredEdge:", popover_show as *const c_void);
    add_method(popover, "close", popover_close as *const c_void);
    add_method(popover, "performClose:", popover_close as *const c_void);
    add_method(popover, "isShown", popover_is_shown as *const c_void);

    let status_bar = reg_class("NSStatusBar", ns_obj);
    add_class_method(status_bar, "systemStatusBar", status_bar_system as *const c_void);
    add_method(status_bar, "statusItemWithLength:", status_bar_new_item as *const c_void);
    add_method(status_bar, "removeStatusItem:", noop_method as *const c_void);
    add_method(status_bar, "thickness", status_bar_thickness as *const c_void);

extern "C" fn running_app_current(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    singleton(&CURRENT_RUNNING_APP, b"NSRunningApplication\0")
}
extern "C" fn running_app_pid(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    std::process::id() as usize as *mut c_void
}
extern "C" fn running_app_bundle_id(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let cls = objc_getClass(b"NSBundle\0".as_ptr() as *const c_char);
    if !cls.is_null() {
        let b = objc_msgSend(cls as *mut c_void, intern_sel("mainBundle"), 0, 0, 0, 0);
        if !b.is_null() {
            return objc_msgSend(b, intern_sel("bundleIdentifier"), 0, 0, 0, 0);
        }
    }
    nsstring_from_str("org.obuntu.mac.aot")
}
extern "C" fn running_app_true(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    1usize as *mut c_void
}
extern "C" fn running_app_list(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    nsarray_from_vec(vec![singleton(&CURRENT_RUNNING_APP, b"NSRunningApplication\0")])
}
extern "C" fn para_default(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    singleton(&DEFAULT_PARAGRAPH_STYLE, b"NSParagraphStyle\0")
}
extern "C" fn layout_new(cls: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    class_createInstance(cls as *const ObjcClass, 0)
}
extern "C" fn layout_constraints_visual(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    nsarray_from_vec(Vec::new())
}

    let status_item = reg_class("NSStatusItem", ns_obj);
    add_method(status_item, "button", status_item_button as *const c_void);
    add_method(status_item, "menu", status_item_menu as *const c_void);
    add_method(status_item, "setMenu:", status_item_set_menu as *const c_void);
    add_method(status_item, "isVisible", status_item_visible as *const c_void);
    add_method(status_item, "setVisible:", status_item_set_visible as *const c_void);

    let layout_constraint = reg_class("NSLayoutConstraint", ns_obj);
    add_class_method(layout_constraint, "activateConstraints:", noop_method as *const c_void);
    add_class_method(layout_constraint, "deactivateConstraints:", noop_method as *const c_void);
    add_class_method(layout_constraint, "constraintWithItem:attribute:relatedBy:toItem:attribute:multiplier:constant:", layout_new as *const c_void);
    add_class_method(layout_constraint, "constraintsWithVisualFormat:options:metrics:views:", layout_constraints_visual as *const c_void);
    add_method(layout_constraint, "setActive:", noop_method as *const c_void);
    add_method(layout_constraint, "isActive", running_app_true as *const c_void);

    let para_style = reg_class("NSParagraphStyle", ns_obj);
    add_class_method(para_style, "defaultParagraphStyle", para_default as *const c_void);
    let mut_para_style = reg_class("NSMutableParagraphStyle", para_style);
    add_method(mut_para_style, "setAlignment:", noop_method as *const c_void);
    add_method(mut_para_style, "setLineBreakMode:", noop_method as *const c_void);
    add_method(mut_para_style, "setLineSpacing:", noop_method as *const c_void);

    let running_app = reg_class("NSRunningApplication", ns_obj);
    add_class_method(running_app, "currentApplication", running_app_current as *const c_void);
    add_class_method(running_app, "runningApplicationsWithBundleIdentifier:", running_app_list as *const c_void);
    add_class_method(running_app, "runningApplicationWithProcessIdentifier:", running_app_current as *const c_void);
    add_method(running_app, "processIdentifier", running_app_pid as *const c_void);
    add_method(running_app, "bundleIdentifier", running_app_bundle_id as *const c_void);
    add_method(running_app, "isActive", running_app_true as *const c_void);
    add_method(running_app, "isFinishedLaunching", running_app_true as *const c_void);
    add_method(running_app, "activateWithOptions:", running_app_true as *const c_void);

    vec![
        ("NSViewController", view_controller),
        ("NSWindowController", window_controller),
        ("NSScreen", screen),
        ("NSEvent", event),
        ("NSPasteboard", pasteboard),
        ("NSWorkspace", workspace),
        ("NSAppearance", appearance),
        ("NSAlert", alert),
        ("NSOpenPanel", open_panel),
        ("NSSavePanel", save_panel),
        ("NSOpenGLContext", gl_context),
        ("NSOpenGLPixelFormat", gl_pixel_format),
        ("NSOpenGLView", gl_view_cls),
        ("NSTrackingArea", tracking_area),
        ("NSCursor", cursor),
        ("NSBezierPath", bezier),
        ("NSAffineTransform", affine),
        ("NSGraphicsContext", gfx_ctx),
        ("NSAttributedString", attr_str),
        ("NSMutableAttributedString", mut_attr_str),
        ("NSPopover", popover),
        ("NSStatusBar", status_bar),
        ("NSStatusItem", status_item),
        ("NSLayoutConstraint", layout_constraint),
        ("NSParagraphStyle", para_style),
        ("NSMutableParagraphStyle", mut_para_style),
        ("NSRunningApplication", running_app),
    ]
}
