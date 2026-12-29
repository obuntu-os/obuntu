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
    objc_registerClassPair, object_getClass, ObjcClass,
};
use obuntu_abi_objc::selector::intern_sel;
use obuntu_bridge_cg::{CGContext, CGPoint, CGRect};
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
    tracking_areas: HashMap<usize, (CGRect, usize, usize, usize)>,
    popover_state: HashMap<usize, (usize, isize, bool)>,
    status_items: HashMap<usize, (usize, usize, f64, bool)>,
    event_monitors: HashMap<usize, (usize, usize)>,
}

static EXTRA: OnceLock<Mutex<ExtraState>> = OnceLock::new();
static SHARED_WORKSPACE: AtomicUsize = AtomicUsize::new(0);
// Each thread draws in a context of its own.
thread_local!(static CURRENT_GFX_CONTEXT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });
static SYSTEM_STATUS_BAR: AtomicUsize = AtomicUsize::new(0);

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
    let gctx = CURRENT_GFX_CONTEXT.get();
    if gctx == 0 {
        return std::ptr::null_mut();
    }
    gfx_cg(gctx as *mut c_void)
}
/// What a graphics context draws on, which it keeps.
fn gfx_cg(gfx: *mut c_void) -> *mut c_void {
    obuntu_abi_foundation::props::load(gfx, "context") as *mut c_void
}
fn new_gfx(cls: *mut c_void, cg: usize, flipped: bool) -> *mut c_void {
    use obuntu_abi_foundation::props::{store, Kind};
    let g = obuntu_abi_objc::dispatch::objc_autorelease(class_createInstance(cls as *const ObjcClass, 0));
    // One of a window that is being drawn is not counted, and is there for as long as that takes.
    let kind = if obuntu_abi_darwin::counted::kind_of(cg as *const c_void).is_some() { Kind::Strong } else { Kind::Int };
    store(g, "context", kind, cg as u64);
    store(g, "flipped", Kind::Int, flipped as u64);
    g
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

extern "C-unwind" fn vc_init(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if obj.is_null() {
        return std::ptr::null_mut();
    }
    objc_msgSend(obj, intern_sel("initWithNibName:bundle:"), 0, 0, 0, 0)
}

extern "C-unwind" fn vc_init_coder(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if !obj.is_null() {
        extra().lock().unwrap().vc_state.entry(obj as usize).or_default();
    }
    obj
}

extern "C-unwind" fn vc_init_nib(obj: *mut c_void, _: *const c_char, nib_name: usize, bundle: usize, _: usize, _: usize) -> *mut c_void {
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

extern "C-unwind" fn vc_nib_name(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let name = extra().lock().unwrap().vc_state.get(&(obj as usize)).map(|v| v.nib_name.clone()).unwrap_or_default();
    if name.is_empty() {
        return std::ptr::null_mut();
    }
    init_foundation_classes();
    nsstring_from_str(&name)
}

extern "C-unwind" fn vc_nib_bundle(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().vc_state.get(&(obj as usize)).map(|v| v.nib_bundle).unwrap_or(0) as *mut c_void
}

extern "C-unwind" fn vc_storyboard(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().vc_state.get(&(obj as usize)).map(|v| v.storyboard).unwrap_or(0) as *mut c_void
}

extern "C-unwind" fn vc_set_storyboard(obj: *mut c_void, _: *const c_char, sb: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().vc_state.entry(obj as usize).or_default().storyboard = sb;
    std::ptr::null_mut()
}

extern "C-unwind" fn vc_represented_object(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().vc_state.get(&(obj as usize)).map(|v| v.represented_object).unwrap_or(0) as *mut c_void
}

extern "C-unwind" fn vc_set_represented_object(obj: *mut c_void, _: *const c_char, rep: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().vc_state.entry(obj as usize).or_default().represented_object = rep;
    std::ptr::null_mut()
}

extern "C-unwind" fn vc_parent(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().vc_state.get(&(obj as usize)).map(|v| v.parent).unwrap_or(0) as *mut c_void
}

extern "C-unwind" fn vc_children(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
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

/// Makes a controller a child of another, which holds on to it, at a place among the others.
fn put_child(obj: *mut c_void, child: usize, at: usize) {
    if child == 0 || child == obj as usize {
        return;
    }
    retain_objc(child);
    let before = {
        let mut st = extra().lock().unwrap();
        let before = std::mem::replace(&mut st.vc_state.entry(child).or_default().parent, obj as usize);
        let had = st.vc_state.get_mut(&before).is_some_and(|p| {
            let n = p.children.len();
            p.children.retain(|&c| c != child);
            p.children.len() != n
        });
        let children = &mut st.vc_state.entry(obj as usize).or_default().children;
        children.insert(at.min(children.len()), child);
        had
    };
    if before {
        release_objc(child);
    }
}
extern "C-unwind" fn vc_add_child(obj: *mut c_void, _: *const c_char, child: usize) {
    put_child(obj, child, usize::MAX);
}
extern "C-unwind" fn vc_insert_child(obj: *mut c_void, _: *const c_char, child: usize, at: usize) {
    put_child(obj, child, at);
}
extern "C-unwind" fn vc_remove_child_at(obj: *mut c_void, _: *const c_char, at: usize) {
    let child = extra().lock().unwrap().vc_state.get(&(obj as usize)).and_then(|v| v.children.get(at).copied());
    if let Some(c) = child {
        objc_msgSend(c as *mut c_void, intern_sel("removeFromParentViewController"), 0, 0, 0, 0);
    }
}
extern "C-unwind" fn vc_set_children(obj: *mut c_void, _: *const c_char, all: *mut c_void) {
    use obuntu_abi_foundation::support::{list, send, Held};
    let new: Vec<Held> = list(all).into_iter().map(Held::new).collect();
    for c in list(send(obj, "childViewControllers", &[])) {
        if !new.iter().any(|n| n.get() == c) {
            send(c, "removeFromParentViewController", &[]);
        }
    }
    for c in &new {
        send(obj, "addChildViewController:", &[c.get() as usize]);
    }
}
extern "C-unwind" fn vc_remove_from_parent(obj: *mut c_void, _: *const c_char) {
    let held = {
        let mut st = extra().lock().unwrap();
        let parent = st.vc_state.get_mut(&(obj as usize)).map_or(0, |v| std::mem::take(&mut v.parent));
        st.vc_state.get_mut(&parent).is_some_and(|p| {
            let n = p.children.len();
            p.children.retain(|&c| c != obj as usize);
            p.children.len() != n
        })
    };
    if held {
        release_objc(obj as usize);
    }
}
/// A controller is gone: so is what it held, and what was known of it.
extern "C-unwind" fn vc_destruct(obj: *mut c_void, _: *const c_char) {
    let gone = {
        let mut st = extra().lock().unwrap();
        let Some(v) = st.vc_state.remove(&(obj as usize)) else { return };
        for c in &v.children {
            if let Some(c) = st.vc_state.get_mut(c) {
                c.parent = 0;
            }
        }
        v
    };
    gone.children.into_iter().for_each(release_objc);
    release_objc(gone.view);
}
extern "C-unwind" fn wc_destruct(obj: *mut c_void, _: *const c_char) {
    let Some(w) = extra().lock().unwrap().wc_state.remove(&(obj as usize)) else { return };
    if w.window != 0 {
        let win = w.window as *mut c_void;
        if objc_msgSend(win, intern_sel("windowController"), 0, 0, 0, 0) == obj {
            objc_msgSend(win, intern_sel("setWindowController:"), 0, 0, 0, 0);
        }
        release_objc(w.window);
    }
}

extern "C-unwind" fn vc_is_view_loaded(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let loaded = extra().lock().unwrap().vc_state.get(&(obj as usize)).is_some_and(|v| v.view_loaded && v.view != 0);
    usize::from(loaded) as *mut c_void
}

extern "C-unwind" fn vc_view_if_loaded(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra()
        .lock()
        .unwrap()
        .vc_state
        .get(&(obj as usize))
        .filter(|v| v.view_loaded)
        .map(|v| v.view)
        .unwrap_or(0) as *mut c_void
}

extern "C-unwind" fn vc_load_view(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if obj.is_null() {
        return std::ptr::null_mut();
    }
    let (existing_view, nib_name, nib_bundle, nib_dir, storyboard) = {
        let st = extra().lock().unwrap();
        let entry = st.vc_state.get(&(obj as usize)).cloned().unwrap_or_default();
        (entry.view, entry.nib_name, entry.nib_bundle, entry.nib_dir, entry.storyboard)
    };
    // One that was given no name looks for a file with that of its class.
    let nib_name = if nib_name.is_empty() {
        let class = obuntu_abi_foundation::payload::class_name_of(obj);
        class.rsplit('.').next().unwrap_or_default().to_owned()
    } else {
        nib_name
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

extern "C-unwind" fn vc_load_view_if_needed(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if !obj.is_null() {
        let _ = objc_msgSend(obj, intern_sel("view"), 0, 0, 0, 0);
    }
    std::ptr::null_mut()
}

extern "C-unwind" fn vc_view(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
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

extern "C-unwind" fn vc_set_view(obj: *mut c_void, _: *const c_char, view: usize, _: usize, _: usize, _: usize) -> *mut c_void {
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

extern "C-unwind" fn vc_title(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let t = extra().lock().unwrap().vc_state.get(&(obj as usize)).map(|v| v.title.clone()).unwrap_or_default();
    init_foundation_classes();
    nsstring_from_str(&t)
}

extern "C-unwind" fn vc_set_title(obj: *mut c_void, _: *const c_char, t: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let s = extract_string(t as *const c_void);
    extra().lock().unwrap().vc_state.entry(obj as usize).or_default().title = s;
    std::ptr::null_mut()
}

extern "C-unwind" fn noop_method(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    std::ptr::null_mut()
}

extern "C-unwind" fn panel_can_become_main(_: *mut c_void, _: *const c_char) -> bool {
    false
}

extern "C-unwind" fn wc_init(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if obj.is_null() {
        return std::ptr::null_mut();
    }
    objc_msgSend(obj, intern_sel("initWithWindow:"), 0, 0, 0, 0)
}

extern "C-unwind" fn wc_init_coder(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if !obj.is_null() {
        extra().lock().unwrap().wc_state.entry(obj as usize).or_default();
    }
    obj
}

extern "C-unwind" fn wc_init_window(obj: *mut c_void, _: *const c_char, win: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if obj.is_null() {
        return std::ptr::null_mut();
    }
    retain_objc(win);
    let old_win = {
        let mut st = extra().lock().unwrap();
        let entry = st.wc_state.entry(obj as usize).or_default();
        let prev = entry.window;
        entry.window = win;
        entry.window_loaded = win != 0;
        entry.owner = obj as usize;
        prev
    };
    if win != 0 {
        objc_msgSend(win as *mut c_void, intern_sel("setWindowController:"), obj as usize, 0, 0, 0);
    }
    release_objc(old_win);
    obj
}

extern "C-unwind" fn wc_init_window_nib_name(obj: *mut c_void, _: *const c_char, nib_name: usize, _: usize, _: usize, _: usize) -> *mut c_void {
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

extern "C-unwind" fn wc_init_window_nib_name_owner(obj: *mut c_void, _: *const c_char, nib_name: usize, owner: usize, _: usize, _: usize) -> *mut c_void {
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

extern "C-unwind" fn wc_window_nib_name(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let name = extra().lock().unwrap().wc_state.get(&(obj as usize)).map(|w| w.window_nib_name.clone()).unwrap_or_default();
    if name.is_empty() {
        return std::ptr::null_mut();
    }
    init_foundation_classes();
    nsstring_from_str(&name)
}

extern "C-unwind" fn wc_owner(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let owner = extra().lock().unwrap().wc_state.get(&(obj as usize)).map(|w| w.owner).unwrap_or(0);
    if owner != 0 { owner as *mut c_void } else { obj }
}

extern "C-unwind" fn wc_storyboard(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().wc_state.get(&(obj as usize)).map(|w| w.storyboard).unwrap_or(0) as *mut c_void
}

extern "C-unwind" fn wc_set_storyboard(obj: *mut c_void, _: *const c_char, sb: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().wc_state.entry(obj as usize).or_default().storyboard = sb;
    std::ptr::null_mut()
}

extern "C-unwind" fn wc_document(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().wc_state.get(&(obj as usize)).map(|w| w.document).unwrap_or(0) as *mut c_void
}

extern "C-unwind" fn wc_set_document(obj: *mut c_void, _: *const c_char, doc: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().wc_state.entry(obj as usize).or_default().document = doc;
    std::ptr::null_mut()
}

extern "C-unwind" fn wc_is_window_loaded(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let loaded = extra().lock().unwrap().wc_state.get(&(obj as usize)).is_some_and(|w| w.window_loaded && w.window != 0);
    usize::from(loaded) as *mut c_void
}

extern "C-unwind" fn wc_load_window(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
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
    crate::documents::window_loads(obj, false);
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
    crate::documents::window_loads(obj, true);
    objc_msgSend(obj, intern_sel("windowDidLoad"), 0, 0, 0, 0);
    std::ptr::null_mut()
}

extern "C-unwind" fn wc_window(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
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

extern "C-unwind" fn wc_set_window(obj: *mut c_void, _: *const c_char, win: usize, _: usize, _: usize, _: usize) -> *mut c_void {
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

extern "C-unwind" fn wc_content_view_controller(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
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

extern "C-unwind" fn wc_set_content_view_controller(obj: *mut c_void, _: *const c_char, vc: usize, _: usize, _: usize, _: usize) -> *mut c_void {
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

extern "C-unwind" fn wc_show_window(obj: *mut c_void, _: *const c_char, sender: usize, _: usize, _: usize, _: usize) -> *mut c_void {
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

extern "C-unwind" fn wc_close(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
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

extern "C-unwind" fn screen_main(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    screen_for(main_display().id)
}
extern "C-unwind" fn screen_screens(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    nsarray_from_vec(displays().iter().map(|d| screen_for(d.id)).collect())
}
extern "C-unwind" fn screen_backing_scale_factor(obj: *mut c_void, _: *const c_char) -> f64 {
    display_of(obj).backing_scale() as f64
}
/// Cocoa measures up from the bottom-left corner of the main display.
pub(crate) fn screen_frame_rect(obj: *mut c_void) -> CGRect {
    let d = display_of(obj);
    let main = main_display();
    CGRect::new(d.x as f64, main.height as f64 - (d.y as f64 + d.height as f64), d.width as f64, d.height as f64)
}
extern "C-unwind" fn screen_frame(obj: *mut c_void, _: *const c_char) -> CGRect {
    screen_frame_rect(obj)
}
extern "C-unwind" fn screen_device_description(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    init_foundation_classes();
    let d = display_of(obj);
    let size = |w: f64, h: f64| {
        let cls = objc_getClass(c"NSValue".as_ptr()) as *mut c_void;
        let both = [w, h];
        objc_msgSend(cls, intern_sel("valueWithBytes:objCType:"), both.as_ptr() as usize, c"{CGSize=dd}".as_ptr() as usize, 0, 0)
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
extern "C-unwind" fn screen_color_space(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let cls = objc_getClass(b"NSColorSpace\0".as_ptr() as *const c_char);
    if cls.is_null() {
        return std::ptr::null_mut();
    }
    let cs = objc_msgSend(cls as *mut c_void, intern_sel("sRGBColorSpace"), 0, 0, 0, 0);
    if cs.is_null() { class_createInstance(cls, 0) } else { cs }
}
extern "C-unwind" fn screen_refresh_interval(obj: *mut c_void, _: *const c_char) -> f64 {
    1.0 / display_of(obj).refresh_hz
}
extern "C-unwind" fn screen_max_fps(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    display_of(obj).refresh_hz.round() as usize as *mut c_void
}
extern "C-unwind" fn screen_edr_one(_: *mut c_void, _: *const c_char) -> f64 {
    1.0
}
extern "C-unwind" fn screen_localized_name(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    init_foundation_classes();
    let d = display_of(obj);
    nsstring_from_str(if d.is_built_in() || d.description.is_empty() { "Built-in Display" } else { &d.description })
}
pub(crate) extern "C-unwind" fn create_display_link_for_target_selector(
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

extern "C-unwind" fn event_zero_u(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    std::ptr::null_mut()
}
extern "C-unwind" fn event_zero_f64(_: *mut c_void, _: *const c_char) -> f64 { 0.0 }
extern "C-unwind" fn event_zero_pt(_: *mut c_void, _: *const c_char) -> CGPoint { CGPoint::default() }
extern "C-unwind" fn event_chars(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    nsstring_from_str("")
}
extern "C-unwind" fn event_add_local_monitor(_: *mut c_void, _: *const c_char, mask: usize, handler: usize, _: usize, _: usize) -> *mut c_void {
    let ns_obj = objc_getClass(b"NSObject\0".as_ptr() as *const c_char);
    let token = class_createInstance(ns_obj, 0);
    if !token.is_null() {
        extra().lock().unwrap().event_monitors.insert(token as usize, (mask, handler));
    }
    token
}
extern "C-unwind" fn event_remove_monitor(_: *mut c_void, _: *const c_char, token: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().event_monitors.remove(&token);
    std::ptr::null_mut()
}

// --- NSWorkspace ---

extern "C-unwind" fn ws_shared(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    singleton(&SHARED_WORKSPACE, b"NSWorkspace\0")
}
extern "C-unwind" fn ws_notif_center(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let cls = objc_getClass(b"NSNotificationCenter\0".as_ptr() as *const c_char);
    if cls.is_null() { std::ptr::null_mut() } else { objc_msgSend(cls as *mut c_void, intern_sel("defaultCenter"), 0, 0, 0, 0) }
}
// --- NSTrackingArea / NSCursor ---

extern "C-unwind" fn ta_init(obj: *mut c_void, _: *const c_char, opts: usize, owner: usize, info: usize, _: usize) -> *mut c_void {
    let r = obuntu_abi_objc::dispatch::msg_rect_arg();
    let rect = CGRect::new(r[0], r[1], r[2], r[3]);
    extra().lock().unwrap().tracking_areas.insert(obj as usize, (rect, opts, owner, info));
    obj
}
pub fn tracking_area_rect(area: usize) -> CGRect {
    extra().lock().unwrap().tracking_areas.get(&area).map_or(CGRect::new(0.0, 0.0, 0.0, 0.0), |v| v.0)
}
extern "C-unwind" fn ta_rect(obj: *mut c_void, _: *const c_char) -> CGRect {
    tracking_area_rect(obj as usize)
}
extern "C-unwind" fn ta_user_info(obj: *mut c_void, _: *const c_char) -> *mut c_void {
    extra().lock().unwrap().tracking_areas.get(&(obj as usize)).map_or(0, |v| v.3) as *mut c_void
}
extern "C-unwind" fn ta_options(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().tracking_areas.get(&(obj as usize)).map(|v| v.1).unwrap_or(0) as *mut c_void
}
extern "C-unwind" fn ta_owner(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().tracking_areas.get(&(obj as usize)).map(|v| v.2).unwrap_or(0) as *mut c_void
}

// --- NSGraphicsContext ---

extern "C-unwind" fn gfx_with_cg(cls: *mut c_void, _: *const c_char, cg: usize, flipped: usize, _: usize, _: usize) -> *mut c_void {
    new_gfx(cls, cg, flipped & 0xff != 0)
}
extern "C-unwind" fn gfx_with_bitmap_rep(cls: *mut c_void, _: *const c_char, rep: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    // Drawing goes straight into the representation's own bitmap.
    let data = objc_msgSend(rep as *mut c_void, intern_sel("bitmapData"), 0, 0, 0, 0) as *mut u8;
    let row = objc_msgSend(rep as *mut c_void, intern_sel("bytesPerRow"), 0, 0, 0, 0) as usize;
    let (w, h) = crate::image::bitmap_rep_dimensions(rep as *mut c_void);
    let Some(cg) = (unsafe { CGContext::bitmap(data, w, h, row, obuntu_bridge_cg::pixel_format::PixelFormat::RGBA) }) else { return std::ptr::null_mut() };
    let cg = obuntu_abi_darwin::counted::own(cg);
    let g = new_gfx(cls, cg as usize, false);
    obuntu_abi_darwin::sysctl::cf_release(cg);
    // Its bitmap is what is drawn on.
    obuntu_abi_foundation::props::store(g, "representation", obuntu_abi_foundation::props::Kind::Strong, rep as u64);
    g
}
extern "C-unwind" fn gfx_current(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    CURRENT_GFX_CONTEXT.get() as *mut c_void
}
extern "C-unwind" fn gfx_set_current(_: *mut c_void, _: *const c_char, ctx: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    // The current one is kept while it is that.
    obuntu_abi_objc::dispatch::objc_retain(ctx as *mut c_void);
    let before = CURRENT_GFX_CONTEXT.replace(ctx);
    obuntu_abi_objc::dispatch::objc_autorelease(before as *mut c_void);
    std::ptr::null_mut()
}
extern "C-unwind" fn gfx_cg_context(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    gfx_cg(obj)
}
extern "C-unwind" fn gfx_is_flipped(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    obuntu_abi_foundation::props::load(obj, "flipped") as *mut c_void
}
extern "C-unwind" fn gfx_save_state(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let cg = current_graphics_cg_context();
    if !cg.is_null() { unsafe { (&mut *(cg as *mut CGContext)).save_gstate(); } }
    std::ptr::null_mut()
}
extern "C-unwind" fn gfx_restore_state(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let cg = current_graphics_cg_context();
    if !cg.is_null() { unsafe { (&mut *(cg as *mut CGContext)).restore_gstate(); } }
    std::ptr::null_mut()
}

// --- NSPopover / NSStatusBar / NSStatusItem ---

extern "C-unwind" fn popover_set_vc(obj: *mut c_void, _: *const c_char, vc: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().popover_state.entry(obj as usize).or_insert((0, 0, false)).0 = vc;
    std::ptr::null_mut()
}
extern "C-unwind" fn popover_vc(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().popover_state.get(&(obj as usize)).map(|v| v.0).unwrap_or(0) as *mut c_void
}
extern "C-unwind" fn popover_show(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().popover_state.entry(obj as usize).or_insert((0, 0, false)).2 = true;
    std::ptr::null_mut()
}
extern "C-unwind" fn popover_close(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().popover_state.entry(obj as usize).or_insert((0, 0, false)).2 = false;
    std::ptr::null_mut()
}
extern "C-unwind" fn popover_is_shown(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().popover_state.get(&(obj as usize)).map(|v| v.2 as usize).unwrap_or(0) as *mut c_void
}

extern "C-unwind" fn status_bar_system(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    singleton(&SYSTEM_STATUS_BAR, b"NSStatusBar\0")
}
extern "C-unwind" fn status_bar_new_item(_: *mut c_void, _: *const c_char, len_bits: usize, _: usize, _: usize, _: usize) -> *mut c_void {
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

extern "C-unwind" fn status_bar_thickness(_: *mut c_void, _: *const c_char) -> f64 {
    SYSTEM_STATUS_BAR_THICKNESS
}
extern "C-unwind" fn status_item_button(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().status_items.get(&(obj as usize)).map(|v| v.0).unwrap_or(0) as *mut c_void
}
extern "C-unwind" fn status_item_menu(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().status_items.get(&(obj as usize)).map(|v| v.1).unwrap_or(0) as *mut c_void
}
extern "C-unwind" fn status_item_set_menu(obj: *mut c_void, _: *const c_char, m: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().status_items.entry(obj as usize).or_insert((0, 0, -1.0, true)).1 = m;
    std::ptr::null_mut()
}
extern "C-unwind" fn status_bar_remove_item(_: *mut c_void, _: *const c_char, item: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().status_items.remove(&item);
    std::ptr::null_mut()
}
extern "C-unwind" fn status_item_visible(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    extra().lock().unwrap().status_items.get(&(obj as usize)).map(|v| v.3 as usize).unwrap_or(0) as *mut c_void
}
extern "C-unwind" fn status_item_set_visible(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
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
    add_method(view_controller, "initWithCoder:", vc_init_coder as *const c_void);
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
    add_method(view_controller, "insertChildViewController:atIndex:", vc_insert_child as *const c_void);
    add_method(view_controller, "removeChildViewControllerAtIndex:", vc_remove_child_at as *const c_void);
    add_method(view_controller, "setChildViewControllers:", vc_set_children as *const c_void);
    add_method(view_controller, ".cxx_destruct", vc_destruct as *const c_void);
    add_method(view_controller, "removeFromParentViewController", vc_remove_from_parent as *const c_void);
    add_method(view_controller, "isViewLoaded", vc_is_view_loaded as *const c_void);
    add_method(view_controller, "viewIfLoaded", vc_view_if_loaded as *const c_void);
    add_method(view_controller, "view", vc_view as *const c_void);
    add_method(view_controller, "setView:", vc_set_view as *const c_void);
    add_method(view_controller, "loadView", vc_load_view as *const c_void);
    add_method(view_controller, "loadViewIfNeeded", vc_load_view_if_needed as *const c_void);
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
    add_method(window_controller, ".cxx_destruct", wc_destruct as *const c_void);
    add_method(window_controller, "init", wc_init as *const c_void);
    add_method(window_controller, "initWithCoder:", wc_init_coder as *const c_void);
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


    let workspace = reg_class("NSWorkspace", ns_obj);
    add_class_method(workspace, "sharedWorkspace", ws_shared as *const c_void);
    add_method(workspace, "notificationCenter", ws_notif_center as *const c_void);

    crate::appearance::register();
    let appearance = objc_getClass(c"NSAppearance".as_ptr());

    let panel = reg_class("NSPanel", ns_window);
    add_method(panel, "canBecomeMainWindow", panel_can_become_main as *const c_void);
    use obuntu_abi_foundation::props::{property, Kind};
    for key in ["becomesKeyOnlyIfNeeded", "worksWhenModal"] {
        property(panel, key, Kind::Int, None, 0);
    }
    property(panel, "floatingPanel", Kind::Int, Some("isFloatingPanel"), 0);
    let save_panel = reg_class("NSSavePanel", panel);
    let open_panel = reg_class("NSOpenPanel", save_panel);

    // `opengl` has what these do.
    let (gl_pixel_format, gl_context) = crate::opengl::classes();
    let gl_view_cls = reg_class("NSOpenGLView", ns_view);

    let tracking_area = reg_class("NSTrackingArea", ns_obj);
    add_method(tracking_area, "initWithRect:options:owner:userInfo:", ta_init as *const c_void);
    add_method(tracking_area, "options", ta_options as *const c_void);
    add_method(tracking_area, "rect", ta_rect as *const c_void);
    add_method(tracking_area, "userInfo", ta_user_info as *const c_void);
    add_method(tracking_area, "owner", ta_owner as *const c_void);

    let cursor = reg_class("NSCursor", ns_obj);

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
    add_method(status_bar, "removeStatusItem:", status_bar_remove_item as *const c_void);
    add_method(status_bar, "thickness", status_bar_thickness as *const c_void);


    let status_item = reg_class("NSStatusItem", ns_obj);
    add_method(status_item, "button", status_item_button as *const c_void);
    add_method(status_item, "menu", status_item_menu as *const c_void);
    add_method(status_item, "setMenu:", status_item_set_menu as *const c_void);
    add_method(status_item, "isVisible", status_item_visible as *const c_void);
    add_method(status_item, "setVisible:", status_item_set_visible as *const c_void);


    let running_app = reg_class("NSRunningApplication", ns_obj);

    let titlebar_acc = reg_class("NSTitlebarAccessoryViewController", view_controller);
    {
        use obuntu_abi_foundation::props::{self, Kind};
        props::property(titlebar_acc as *mut ObjcClass, "layoutAttribute", Kind::Int, None, 4); // NSLayoutAttributeBottom
        props::property(titlebar_acc as *mut ObjcClass, "fullScreenMinHeight", Kind::Real, None, 0);
        props::property(titlebar_acc as *mut ObjcClass, "automaticallyAdjustsSize", Kind::Int, None, 1);
        props::property(titlebar_acc as *mut ObjcClass, "hidden", Kind::Int, Some("isHidden"), 0);
    }

    let glass_view = reg_class("NSGlassEffectView", ns_view);
    {
        use obuntu_abi_foundation::props::{self, Kind};
        props::property(glass_view as *mut ObjcClass, "contentView", Kind::Strong, None, 0);
        props::property(glass_view as *mut ObjcClass, "cornerRadius", Kind::Real, None, 0);
        props::property(glass_view as *mut ObjcClass, "tintColor", Kind::Copy, None, 0);
        props::property(glass_view as *mut ObjcClass, "style", Kind::Int, None, 0);
    }

    extern "C-unwind" fn sound_beep(_self: *mut c_void, _cmd: *const std::ffi::c_char) {
        beep();
    }
    extern "C-unwind" fn sound_named(_cls: *mut c_void, _cmd: *const std::ffi::c_char, name: *mut c_void) -> *mut c_void {
        let cls = objc_getClass(c"NSSound".as_ptr()) as *mut c_void;
        let obj = objc_msgSend(cls, intern_sel("alloc"), 0, 0, 0, 0);
        let obj = objc_msgSend(obj, intern_sel("init"), 0, 0, 0, 0);
        if !name.is_null() {
            objc_msgSend(obj, intern_sel("setName:"), name as usize, 0, 0, 0);
        }
        obj
    }
    extern "C-unwind" fn sound_play(_self: *mut c_void, _cmd: *const std::ffi::c_char) -> u8 {
        beep();
        1
    }
    extern "C-unwind" fn sound_stop(_self: *mut c_void, _cmd: *const std::ffi::c_char) -> u8 {
        1
    }
    let ns_sound = reg_class("NSSound", ns_obj);
    add_class_method(ns_sound, "beep", sound_beep as *const c_void);
    add_class_method(ns_sound, "soundNamed:", sound_named as *const c_void);
    add_method(ns_sound, "play", sound_play as *const c_void);
    add_method(ns_sound, "stop", sound_stop as *const c_void);
    {
        use obuntu_abi_foundation::props::{self, Kind};
        props::property(ns_sound as *mut ObjcClass, "name", Kind::Copy, None, 0);
        props::property(ns_sound as *mut ObjcClass, "volume", Kind::Real, None, 1.0f64.to_bits());
        props::property(ns_sound as *mut ObjcClass, "loops", Kind::Int, None, 0);
        props::property(ns_sound as *mut ObjcClass, "playing", Kind::Int, Some("isPlaying"), 0);
    }

    let next_step_frame = reg_class("NSNextStepFrame", ns_view);
    let sf_cert_panel = reg_class("SFCertificatePanel", panel);

    vec![
        ("NSViewController", view_controller),
        ("NSTitlebarAccessoryViewController", titlebar_acc),
        ("NSWindowController", window_controller),
        ("NSScreen", screen),
        ("NSEvent", event),
        ("NSWorkspace", workspace),
        ("NSAppearance", appearance),
        ("NSPanel", panel),
        ("NSOpenPanel", open_panel),
        ("NSSavePanel", save_panel),
        ("SFCertificatePanel", sf_cert_panel),
        ("NSSound", ns_sound),
        ("NSOpenGLContext", gl_context),
        ("NSOpenGLPixelFormat", gl_pixel_format),
        ("NSOpenGLView", gl_view_cls),
        ("NSGlassEffectView", glass_view),
        ("NSNextStepFrame", next_step_frame),
        ("NSTrackingArea", tracking_area),
        ("NSCursor", cursor),
        ("NSGraphicsContext", gfx_ctx),
        ("NSPopover", popover),
        ("NSStatusBar", status_bar),
        ("NSStatusItem", status_item),
        ("NSRunningApplication", running_app),
    ]
}

#[cfg(test)]
mod init_forwarding_tests {
    use super::*;
    use obuntu_abi_objc::runtime::{class_addMethod, objc_allocateClassPair, objc_registerClassPair};
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn vc_and_wc_init_forward_to_designated_initializers() {
        let _ = crate::init_appkit_classes();

        static VC_NIB_CALLS: AtomicUsize = AtomicUsize::new(0);
        extern "C-unwind" fn sub_vc_init_nib(
            obj: *mut c_void,
            _: *const c_char,
            nib: usize,
            bundle: usize,
            _: usize,
            _: usize,
        ) -> *mut c_void {
            assert_eq!(nib, 0);
            assert_eq!(bundle, 0);
            VC_NIB_CALLS.fetch_add(1, Ordering::Relaxed);
            vc_init_nib(obj, std::ptr::null(), nib, bundle, 0, 0)
        }
        let vc_base = objc_getClass(b"NSViewController\0".as_ptr() as *const c_char);
        let vc_sub = objc_allocateClassPair(vc_base, c"ObuntuTestInitFwdVC".as_ptr(), 0);
        class_addMethod(vc_sub, intern_sel("initWithNibName:bundle:"), sub_vc_init_nib as *const c_void, std::ptr::null());
        objc_registerClassPair(vc_sub);

        let a = objc_msgSend(vc_sub as *mut c_void, intern_sel("alloc"), 0, 0, 0, 0);
        let vc = objc_msgSend(a, intern_sel("init"), 0, 0, 0, 0);
        assert!(!vc.is_null());
        assert_eq!(VC_NIB_CALLS.load(Ordering::Relaxed), 1);

        // initWithCoder: is a separate designated initializer and must not call initWithNibName:bundle:.
        let b = objc_msgSend(vc_sub as *mut c_void, intern_sel("alloc"), 0, 0, 0, 0);
        let vc_coder = objc_msgSend(b, intern_sel("initWithCoder:"), 0, 0, 0, 0);
        assert!(!vc_coder.is_null());
        assert_eq!(VC_NIB_CALLS.load(Ordering::Relaxed), 1);

        static WC_WIN_CALLS: AtomicUsize = AtomicUsize::new(0);
        extern "C-unwind" fn sub_wc_init_win(
            obj: *mut c_void,
            _: *const c_char,
            win: usize,
            _: usize,
            _: usize,
            _: usize,
        ) -> *mut c_void {
            assert_eq!(win, 0);
            WC_WIN_CALLS.fetch_add(1, Ordering::Relaxed);
            wc_init_window(obj, std::ptr::null(), win, 0, 0, 0)
        }
        let wc_base = objc_getClass(b"NSWindowController\0".as_ptr() as *const c_char);
        let wc_sub = objc_allocateClassPair(wc_base, c"ObuntuTestInitFwdWC".as_ptr(), 0);
        class_addMethod(wc_sub, intern_sel("initWithWindow:"), sub_wc_init_win as *const c_void, std::ptr::null());
        objc_registerClassPair(wc_sub);

        let c = objc_msgSend(wc_sub as *mut c_void, intern_sel("alloc"), 0, 0, 0, 0);
        let wc = objc_msgSend(c, intern_sel("init"), 0, 0, 0, 0);
        assert!(!wc.is_null());
        assert_eq!(WC_WIN_CALLS.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn panel_cannot_become_main_window() {
        let _ = crate::init_appkit_classes();
        let panel_cls = objc_getClass(c"NSPanel".as_ptr()) as *mut c_void;
        let panel = objc_msgSend(objc_msgSend(panel_cls, intern_sel("alloc"), 0, 0, 0, 0), intern_sel("init"), 0, 0, 0, 0);
        let can_main = objc_msgSend(panel, intern_sel("canBecomeMainWindow"), 0, 0, 0, 0) as usize & 0xff;
        assert_eq!(can_main, 0);
    }
}
