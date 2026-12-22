//! macOS Accessibility (`HIServices` / `ApplicationServices` `AXUIElement*`, `AXValue*`,
//! `AXObserver*`, `AXTextMarker*`, `AXIsProcessTrusted*`, `AXCustomContent`) backed by Linux
//! AT-SPI2 (`libatspi.so.0` + AT-SPI D-Bus bus via `dlopen`).
//!
//! Trust is persisted per bundle identifier in `~/.config/obuntu-mac/privacy` (tab-separated
//! `<bundle_id>\taccessibility\tallow|deny`) and prompted once via `obuntu-form --confirm` when
//! `AXIsProcessTrustedWithOptions` is called with `kAXTrustedCheckOptionPrompt = true` (never a
//! GNOME dialog, and never prompted in offscreen/headless mode).

use super::cfx;
use super::dbus::{Bus, Rule, Signal};
use super::dl::{cs, cstr};
use super::objc_util::{self as ou, States};
use crate::cg_type_id;
use crate::frameworks::coregraphics::cg::obj as cgobj;
use crate::frameworks::corefoundation::cf::{self, bridge, CFTypeRef};
use crate::frameworks::services::constant_str;
use std::collections::VecDeque;
use std::ffi::{c_char, c_int, c_uint, c_void};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};

const SLOT_AX_ELEMENT: u16 = 262;
const SLOT_AX_VALUE: u16 = 263;
const SLOT_AX_OBSERVER: u16 = 264;
const SLOT_AX_MARKER: u16 = 265;
const SLOT_AX_RANGE: u16 = 266;

// AXError codes (AXError.h)
pub const K_AX_ERROR_SUCCESS: i32 = 0;
pub const K_AX_ERROR_FAILURE: i32 = -25200;
pub const K_AX_ERROR_ILLEGAL_ARGUMENT: i32 = -25201;
pub const K_AX_ERROR_INVALID_UI_ELEMENT: i32 = -25202;
pub const K_AX_ERROR_INVALID_UI_ELEMENT_OBSERVER: i32 = -25203;
pub const K_AX_ERROR_CANNOT_COMPLETE: i32 = -25204;
pub const K_AX_ERROR_ATTRIBUTE_UNSUPPORTED: i32 = -25205;
pub const K_AX_ERROR_ACTION_UNSUPPORTED: i32 = -25206;
pub const K_AX_ERROR_NOTIFICATION_UNSUPPORTED: i32 = -25207;
pub const K_AX_ERROR_NOT_IMPLEMENTED: i32 = -25208;
pub const K_AX_ERROR_NOTIFICATION_ALREADY_REGISTERED: i32 = -25209;
pub const K_AX_ERROR_NOTIFICATION_NOT_REGISTERED: i32 = -25210;
pub const K_AX_ERROR_API_DISABLED: i32 = -25211;
pub const K_AX_ERROR_NO_VALUE: i32 = -25212;
pub const K_AX_ERROR_PARAMETERIZED_ATTRIBUTE_UNSUPPORTED: i32 = -25213;

// AXValueType (AXValue.h)
pub const K_AX_VALUE_ILLEGAL: i32 = 0;
pub const K_AX_VALUE_CGPOINT: i32 = 1;
pub const K_AX_VALUE_CGSIZE: i32 = 2;
pub const K_AX_VALUE_CGRECT: i32 = 3;
pub const K_AX_VALUE_CFRANGE: i32 = 4;
pub const K_AX_VALUE_AXERROR: i32 = 5;

const ATSPI_COORD_SCREEN: c_uint = 0;
const ATSPI_STATE_ACTIVE: c_uint = 1;
const ATSPI_STATE_ENABLED: c_uint = 7;
const ATSPI_STATE_FOCUSED: c_uint = 11;

#[repr(C)]
struct AtspiRect {
    x: c_int,
    y: c_int,
    width: c_int,
    height: c_int,
}

#[repr(C)]
struct AtspiRange {
    start_offset: c_int,
    end_offset: c_int,
}

dyn_lib! { Atspi, ["libatspi.so.0", "libatspi.so"], {
    fn atspi_init() -> c_int;
    fn atspi_get_desktop(c_int) -> *mut c_void;
    fn atspi_accessible_get_child_count(*mut c_void, *mut *mut c_void) -> c_int;
    fn atspi_accessible_get_child_at_index(*mut c_void, c_int, *mut *mut c_void) -> *mut c_void;
    fn atspi_accessible_get_parent(*mut c_void, *mut *mut c_void) -> *mut c_void;
    fn atspi_accessible_get_process_id(*mut c_void, *mut *mut c_void) -> c_uint;
    fn atspi_accessible_get_name(*mut c_void, *mut *mut c_void) -> *mut c_char;
    fn atspi_accessible_get_description(*mut c_void, *mut *mut c_void) -> *mut c_char;
    fn atspi_accessible_get_help_text(*mut c_void, *mut *mut c_void) -> *mut c_char;
    fn atspi_accessible_get_role(*mut c_void, *mut *mut c_void) -> c_uint;
    fn atspi_accessible_get_role_name(*mut c_void, *mut *mut c_void) -> *mut c_char;
    fn atspi_accessible_get_localized_role_name(*mut c_void, *mut *mut c_void) -> *mut c_char;
    fn atspi_accessible_get_state_set(*mut c_void) -> *mut c_void;
    fn atspi_accessible_get_component_iface(*mut c_void) -> *mut c_void;
    fn atspi_accessible_get_action_iface(*mut c_void) -> *mut c_void;
    fn atspi_accessible_get_text_iface(*mut c_void) -> *mut c_void;
    fn atspi_accessible_get_editable_text_iface(*mut c_void) -> *mut c_void;
    fn atspi_accessible_get_value_iface(*mut c_void) -> *mut c_void;
    fn atspi_state_set_contains(*mut c_void, c_uint) -> c_int;
    fn atspi_component_get_extents(*mut c_void, c_uint, *mut *mut c_void) -> *mut AtspiRect;
    fn atspi_component_get_accessible_at_point(*mut c_void, c_int, c_int, c_uint, *mut *mut c_void) -> *mut c_void;
    fn atspi_component_grab_focus(*mut c_void, *mut *mut c_void) -> c_int;
    fn atspi_component_set_position(*mut c_void, c_int, c_int, c_uint, *mut *mut c_void) -> c_int;
    fn atspi_component_set_size(*mut c_void, c_int, c_int, *mut *mut c_void) -> c_int;
    fn atspi_action_get_n_actions(*mut c_void, *mut *mut c_void) -> c_int;
    fn atspi_action_get_action_name(*mut c_void, c_int, *mut *mut c_void) -> *mut c_char;
    fn atspi_action_get_action_description(*mut c_void, c_int, *mut *mut c_void) -> *mut c_char;
    fn atspi_action_do_action(*mut c_void, c_int, *mut *mut c_void) -> c_int;
    fn atspi_text_get_character_count(*mut c_void, *mut *mut c_void) -> c_int;
    fn atspi_text_get_text(*mut c_void, c_int, c_int, *mut *mut c_void) -> *mut c_char;
    fn atspi_text_get_caret_offset(*mut c_void, *mut *mut c_void) -> c_int;
    fn atspi_text_set_caret_offset(*mut c_void, c_int, *mut *mut c_void) -> c_int;
    fn atspi_text_get_n_selections(*mut c_void, *mut *mut c_void) -> c_int;
    fn atspi_text_get_selection(*mut c_void, c_int, *mut *mut c_void) -> *mut AtspiRange;
    fn atspi_text_set_selection(*mut c_void, c_int, c_int, c_int, *mut *mut c_void) -> c_int;
    fn atspi_text_get_range_extents(*mut c_void, c_int, c_int, c_uint, *mut *mut c_void) -> *mut AtspiRect;
    fn atspi_editable_text_set_text_contents(*mut c_void, *const c_char, *mut *mut c_void) -> c_int;
    fn atspi_value_get_current_value(*mut c_void, *mut *mut c_void) -> f64;
    fn atspi_value_get_minimum_value(*mut c_void, *mut *mut c_void) -> f64;
    fn atspi_value_get_maximum_value(*mut c_void, *mut *mut c_void) -> f64;
    fn atspi_value_set_current_value(*mut c_void, f64, *mut *mut c_void) -> c_int;
} }

dyn_lib! { GObj, ["libgobject-2.0.so.0", "libgobject-2.0.so"], {
    fn g_object_ref(*mut c_void) -> *mut c_void;
    fn g_object_unref(*mut c_void);
} }

dyn_lib! { GLib, ["libglib-2.0.so.0", "libglib-2.0.so"], {
    fn g_free(*mut c_void);
    fn g_error_free(*mut c_void);
} }

static ATSPI_LOCK: Mutex<()> = Mutex::new(());

fn atspi_ready() -> Option<&'static Atspi> {
    let a = Atspi::get()?;
    static INIT: OnceLock<bool> = OnceLock::new();
    let ok = *INIT.get_or_init(|| {
        let rc = unsafe { (a.atspi_init)() };
        rc == 0 || rc == 1
    });
    ok.then_some(a)
}

unsafe fn g_unref(p: *mut c_void) {
    if !p.is_null() {
        if let Some(g) = GObj::get() {
            unsafe { (g.g_object_unref)(p) };
        }
    }
}

unsafe fn g_ref(p: *mut c_void) -> *mut c_void {
    if p.is_null() {
        std::ptr::null_mut()
    } else if let Some(g) = GObj::get() {
        unsafe { (g.g_object_ref)(p) }
    } else {
        p
    }
}

unsafe fn clear_gerr(e: &mut *mut c_void) {
    if !(*e).is_null() {
        if let Some(g) = GLib::get() {
            unsafe { (g.g_error_free)(*e) };
        }
        *e = std::ptr::null_mut();
    }
}

unsafe fn take_gstr(p: *mut c_char) -> Option<String> {
    if p.is_null() {
        return None;
    }
    let s = unsafe { cstr(p) };
    if let Some(g) = GLib::get() {
        unsafe { (g.g_free)(p as *mut c_void) };
    }
    s
}

// ------------------------------------------------------------------ Trust & Privacy

static PRIVACY_LOCK: Mutex<()> = Mutex::new(());

fn privacy_path() -> std::path::PathBuf {
    std::env::var("OBUNTU_MAC_PRIVACY_FILE").map(std::path::PathBuf::from).unwrap_or_else(|_| {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
        let cfg = std::env::var("XDG_CONFIG_HOME").unwrap_or_else(|_| format!("{home}/.config"));
        std::path::PathBuf::from(cfg).join("obuntu-mac/privacy")
    })
}

fn current_bundle_id() -> String {
    if let Ok(b) = std::env::var("OBUNTU_MAC_AX_BUNDLE_ID") {
        if !b.is_empty() {
            return b;
        }
    }
    bridge::bundle_identifier_string().unwrap_or_else(|| {
        std::env::args()
            .next()
            .and_then(|a| std::path::Path::new(&a).file_name().map(|f| f.to_string_lossy().into_owned()))
            .unwrap_or_else(|| "unknown".into())
    })
}

fn read_privacy_entries() -> Vec<(String, String, bool)> {
    let Ok(t) = std::fs::read_to_string(privacy_path()) else {
        return Vec::new();
    };
    t.lines()
        .filter_map(|l| {
            let mut p = l.split('\t');
            Some((p.next()?.to_string(), p.next()?.to_string(), p.next()? == "allow"))
        })
        .collect()
}

fn remembered_trust() -> Option<bool> {
    let _g = ou::lock(&PRIVACY_LOCK);
    let id = current_bundle_id();
    read_privacy_entries()
        .into_iter()
        .find(|(a, k, _)| *a == id && k == "accessibility")
        .map(|(_, _, allow)| allow)
}

fn store_trust(allow: bool) {
    let _g = ou::lock(&PRIVACY_LOCK);
    let id = current_bundle_id();
    let mut all = read_privacy_entries();
    all.retain(|(a, k, _)| !(*a == id && k == "accessibility"));
    all.push((id, "accessibility".into(), allow));
    let p = privacy_path();
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let text: String = all
        .iter()
        .map(|(a, k, v)| format!("{a}\t{k}\t{}\n", if *v { "allow" } else { "deny" }))
        .collect();
    let _ = std::fs::write(p, text);
}

fn prompt_trust() -> bool {
    if let Some(a) = remembered_trust() {
        return a;
    }
    if let Ok(forced) = std::env::var("OBUNTU_MAC_PRIVACY_ANSWER") {
        let allow = forced == "allow";
        store_trust(allow);
        return allow;
    }
    if std::env::var_os("OBUNTU_MAC_OFFSCREEN").is_some() {
        return false;
    }
    let app = current_bundle_id();
    let status = Command::new("obuntu-form")
        .args([
            "--confirm",
            &format!("Allow {app} to control your computer?"),
            &format!("{app} wants accessibility access (AT-SPI) to inspect and control windows on your Obuntu desktop."),
            "Allow",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    match status {
        Ok(s) if s.code() == Some(0) => {
            store_trust(true);
            true
        }
        Ok(s) if s.code() == Some(1) => {
            store_trust(false);
            false
        }
        _ => false,
    }
}

pub fn is_trusted() -> bool {
    remembered_trust() == Some(true)
}

extern "C" fn ax_is_process_trusted() -> u8 {
    u8::from(is_trusted())
}

extern "C" fn ax_is_process_trusted_with_options(options: CFTypeRef) -> u8 {
    let want_prompt = if options.is_null() {
        false
    } else {
        let v = cfx::dict_get_str(options, "AXTrustedCheckOptionPrompt");
        !v.is_null() && bridge::bool_of(v)
    };
    let ok = if want_prompt { prompt_trust() } else { is_trusted() };
    u8::from(ok)
}

// ------------------------------------------------------------------ AXValue

#[derive(Clone, Debug, PartialEq)]
enum Val {
    Point([f64; 2]),
    Size([f64; 2]),
    Rect([f64; 4]),
    Range([i64; 2]),
    Error(i32),
}

fn val_tid() -> u16 {
    cg_type_id!(SLOT_AX_VALUE, val_destroy, val_eq, val_hash, val_desc)
}
fn val_destroy(p: CFTypeRef) {
    cgobj::free::<Val>(p);
}
fn val_eq(a: CFTypeRef, b: CFTypeRef) -> bool {
    match (cgobj::body::<Val>(a, val_tid()), cgobj::body::<Val>(b, val_tid())) {
        (Some(x), Some(y)) => x == y,
        _ => false,
    }
}
fn val_hash(p: CFTypeRef) -> u64 {
    match cgobj::body::<Val>(p, val_tid()) {
        Some(Val::Point(v)) | Some(Val::Size(v)) => v[0].to_bits() ^ v[1].to_bits().rotate_left(17),
        Some(Val::Rect(v)) => v[0].to_bits() ^ v[1].to_bits() ^ v[2].to_bits() ^ v[3].to_bits(),
        Some(Val::Range(v)) => (v[0] as u64) ^ (v[1] as u64).rotate_left(17),
        Some(Val::Error(e)) => (*e) as i64 as u64,
        None => 0,
    }
}
fn val_desc(p: CFTypeRef) -> String {
    cgobj::body::<Val>(p, val_tid()).map(|v| format!("<AXValue {v:?}>")).unwrap_or_else(|| "<AXValue>".into())
}

extern "C" fn ax_value_get_type_id() -> usize {
    val_tid() as usize
}

extern "C" fn ax_value_create(ty: i32, ptr: *const c_void) -> CFTypeRef {
    if ptr.is_null() {
        return std::ptr::null();
    }
    let v = unsafe {
        match ty {
            K_AX_VALUE_CGPOINT => {
                let s = std::slice::from_raw_parts(ptr as *const f64, 2);
                Val::Point([s[0], s[1]])
            }
            K_AX_VALUE_CGSIZE => {
                let s = std::slice::from_raw_parts(ptr as *const f64, 2);
                Val::Size([s[0], s[1]])
            }
            K_AX_VALUE_CGRECT => {
                let s = std::slice::from_raw_parts(ptr as *const f64, 4);
                Val::Rect([s[0], s[1], s[2], s[3]])
            }
            K_AX_VALUE_CFRANGE => {
                let s = std::slice::from_raw_parts(ptr as *const i64, 2);
                Val::Range([s[0], s[1]])
            }
            K_AX_VALUE_AXERROR => Val::Error(*(ptr as *const i32)),
            _ => return std::ptr::null(),
        }
    };
    cgobj::adopt(val_tid(), v)
}

extern "C" fn ax_value_get_type(v: CFTypeRef) -> i32 {
    match cgobj::body::<Val>(v, val_tid()) {
        Some(Val::Point(_)) => K_AX_VALUE_CGPOINT,
        Some(Val::Size(_)) => K_AX_VALUE_CGSIZE,
        Some(Val::Rect(_)) => K_AX_VALUE_CGRECT,
        Some(Val::Range(_)) => K_AX_VALUE_CFRANGE,
        Some(Val::Error(_)) => K_AX_VALUE_AXERROR,
        None => K_AX_VALUE_ILLEGAL,
    }
}

extern "C" fn ax_value_get_value(v: CFTypeRef, ty: i32, out: *mut c_void) -> u8 {
    if out.is_null() {
        return 0;
    }
    let Some(val) = cgobj::body::<Val>(v, val_tid()) else {
        return 0;
    };
    unsafe {
        match (val, ty) {
            (Val::Point(a), K_AX_VALUE_CGPOINT) | (Val::Size(a), K_AX_VALUE_CGSIZE) => {
                std::ptr::copy_nonoverlapping(a.as_ptr(), out as *mut f64, 2);
                1
            }
            (Val::Rect(a), K_AX_VALUE_CGRECT) => {
                std::ptr::copy_nonoverlapping(a.as_ptr(), out as *mut f64, 4);
                1
            }
            (Val::Range(a), K_AX_VALUE_CFRANGE) => {
                std::ptr::copy_nonoverlapping(a.as_ptr(), out as *mut i64, 2);
                1
            }
            (Val::Error(e), K_AX_VALUE_AXERROR) => {
                let code: i32 = *e;
                *(out as *mut i32) = code;
                1
            }
            _ => 0,
        }
    }
}

// ------------------------------------------------------------------ AXTextMarker & Range

struct Marker {
    bytes: Vec<u8>,
}
fn marker_tid() -> u16 {
    cg_type_id!(SLOT_AX_MARKER, marker_destroy, marker_eq, marker_hash, marker_desc)
}
fn marker_destroy(p: CFTypeRef) {
    cgobj::free::<Marker>(p);
}
fn marker_eq(a: CFTypeRef, b: CFTypeRef) -> bool {
    match (cgobj::body::<Marker>(a, marker_tid()), cgobj::body::<Marker>(b, marker_tid())) {
        (Some(x), Some(y)) => x.bytes == y.bytes,
        _ => false,
    }
}
fn marker_hash(p: CFTypeRef) -> u64 {
    cgobj::body::<Marker>(p, marker_tid())
        .map(|m| m.bytes.iter().fold(5381u64, |h, b| h.wrapping_mul(33) ^ *b as u64))
        .unwrap_or(0)
}
fn marker_desc(p: CFTypeRef) -> String {
    cgobj::body::<Marker>(p, marker_tid())
        .map(|m| format!("<AXTextMarker {} bytes>", m.bytes.len()))
        .unwrap_or_else(|| "<AXTextMarker>".into())
}

extern "C" fn ax_marker_get_type_id() -> usize {
    marker_tid() as usize
}
extern "C" fn ax_marker_create(_alloc: CFTypeRef, bytes: *const u8, len: isize) -> CFTypeRef {
    if len < 0 || (len > 0 && bytes.is_null()) {
        return std::ptr::null();
    }
    let v = if len == 0 {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(bytes, len as usize) }.to_vec()
    };
    cgobj::adopt(marker_tid(), Marker { bytes: v })
}
extern "C" fn ax_marker_get_length(m: CFTypeRef) -> isize {
    cgobj::body::<Marker>(m, marker_tid()).map(|x| x.bytes.len() as isize).unwrap_or(0)
}
extern "C" fn ax_marker_get_byte_ptr(m: CFTypeRef) -> *const u8 {
    cgobj::body::<Marker>(m, marker_tid()).map(|x| x.bytes.as_ptr()).unwrap_or(std::ptr::null())
}

struct MarkerRange {
    start: CFTypeRef,
    end: CFTypeRef,
}
fn range_tid() -> u16 {
    cg_type_id!(SLOT_AX_RANGE, range_destroy, range_eq, ptr_hash, range_desc)
}
fn range_destroy(p: CFTypeRef) {
    if let Some(r) = cgobj::body::<MarkerRange>(p, range_tid()) {
        cf::release(r.start);
        cf::release(r.end);
    }
    cgobj::free::<MarkerRange>(p);
}
fn range_eq(a: CFTypeRef, b: CFTypeRef) -> bool {
    match (cgobj::body::<MarkerRange>(a, range_tid()), cgobj::body::<MarkerRange>(b, range_tid())) {
        (Some(x), Some(y)) => marker_eq(x.start, y.start) && marker_eq(x.end, y.end),
        _ => false,
    }
}
fn range_desc(_: CFTypeRef) -> String {
    "<AXTextMarkerRange>".into()
}
fn ptr_hash(p: CFTypeRef) -> u64 {
    p as u64
}

extern "C" fn ax_range_get_type_id() -> usize {
    range_tid() as usize
}
extern "C" fn ax_range_create(_alloc: CFTypeRef, start: CFTypeRef, end: CFTypeRef) -> CFTypeRef {
    if cgobj::body::<Marker>(start, marker_tid()).is_none() || cgobj::body::<Marker>(end, marker_tid()).is_none() {
        return std::ptr::null();
    }
    cgobj::adopt(
        range_tid(),
        MarkerRange {
            start: cf::retain(start),
            end: cf::retain(end),
        },
    )
}
extern "C" fn ax_range_copy_start(r: CFTypeRef) -> CFTypeRef {
    cgobj::body::<MarkerRange>(r, range_tid()).map(|x| cf::retain(x.start)).unwrap_or(std::ptr::null())
}
extern "C" fn ax_range_copy_end(r: CFTypeRef) -> CFTypeRef {
    cgobj::body::<MarkerRange>(r, range_tid()).map(|x| cf::retain(x.end)).unwrap_or(std::ptr::null())
}

// ------------------------------------------------------------------ AXUIElement over libatspi

enum ElemTarget {
    SystemWide,
    App(i32),
    Node { acc: *mut c_void, pid: i32 },
}

struct Elem {
    target: Mutex<ElemTarget>,
}
unsafe impl Send for Elem {}
unsafe impl Sync for Elem {}

fn elem_tid() -> u16 {
    cg_type_id!(SLOT_AX_ELEMENT, elem_destroy, elem_eq, ptr_hash, elem_desc)
}
fn elem_destroy(p: CFTypeRef) {
    if let Some(e) = cgobj::body::<Elem>(p, elem_tid()) {
        if let ElemTarget::Node { acc, .. } = *ou::lock(&e.target) {
            let _g = ou::lock(&ATSPI_LOCK);
            unsafe { g_unref(acc) };
        }
    }
    cgobj::free::<Elem>(p);
}
fn elem_eq(a: CFTypeRef, b: CFTypeRef) -> bool {
    if a == b {
        return true;
    }
    let (Some(ea), Some(eb)) = (cgobj::body::<Elem>(a, elem_tid()), cgobj::body::<Elem>(b, elem_tid())) else {
        return false;
    };
    match (&*ou::lock(&ea.target), &*ou::lock(&eb.target)) {
        (ElemTarget::SystemWide, ElemTarget::SystemWide) => true,
        (ElemTarget::App(x), ElemTarget::App(y)) => x == y,
        (ElemTarget::Node { acc: x, .. }, ElemTarget::Node { acc: y, .. }) => x == y,
        _ => false,
    }
}
fn elem_desc(p: CFTypeRef) -> String {
    cgobj::body::<Elem>(p, elem_tid())
        .map(|e| match &*ou::lock(&e.target) {
            ElemTarget::SystemWide => "<AXUIElement SystemWide>".into(),
            ElemTarget::App(pid) => format!("<AXUIElement App pid={pid}>"),
            ElemTarget::Node { acc, pid } => format!("<AXUIElement Node {:p} pid={pid}>", *acc),
        })
        .unwrap_or_else(|| "<AXUIElement>".into())
}

extern "C" fn ax_element_get_type_id() -> usize {
    elem_tid() as usize
}

extern "C" fn ax_create_system_wide() -> CFTypeRef {
    cgobj::adopt(elem_tid(), Elem { target: Mutex::new(ElemTarget::SystemWide) })
}

extern "C" fn ax_create_application(pid: c_int) -> CFTypeRef {
    cgobj::adopt(elem_tid(), Elem { target: Mutex::new(ElemTarget::App(pid)) })
}

/// Adopt a `+1` GObject `AtspiAccessible*` into an `AXUIElementRef`.
fn wrap_acc(acc: *mut c_void, fallback_pid: i32) -> CFTypeRef {
    if acc.is_null() {
        return std::ptr::null();
    }
    let pid = if let Some(a) = Atspi::get() {
        let mut err: *mut c_void = std::ptr::null_mut();
        let p = unsafe { (a.atspi_accessible_get_process_id)(acc, &mut err) };
        unsafe { clear_gerr(&mut err) };
        if p != 0 && p != u32::MAX { p as i32 } else { fallback_pid }
    } else {
        fallback_pid
    };
    cgobj::adopt(elem_tid(), Elem { target: Mutex::new(ElemTarget::Node { acc, pid }) })
}

/// Resolve an `Elem` to a `+1` referenced `AtspiAccessible*`. Caller holds `ATSPI_LOCK` and must `g_unref`.
unsafe fn resolve_acc(a: &Atspi, e: &Elem) -> Result<(*mut c_void, i32), i32> {
    let mut g = ou::lock(&e.target);
    match &*g {
        ElemTarget::Node { acc, pid } => Ok((unsafe { g_ref(*acc) }, *pid)),
        ElemTarget::SystemWide => {
            let desk = unsafe { (a.atspi_get_desktop)(0) };
            if desk.is_null() {
                Err(K_AX_ERROR_CANNOT_COMPLETE)
            } else {
                Ok((desk, 0))
            }
        }
        ElemTarget::App(pid) => {
            let pid = *pid;
            let desk = unsafe { (a.atspi_get_desktop)(0) };
            if desk.is_null() {
                return Err(K_AX_ERROR_CANNOT_COMPLETE);
            }
            let mut err: *mut c_void = std::ptr::null_mut();
            let n = unsafe { (a.atspi_accessible_get_child_count)(desk, &mut err) };
            unsafe { clear_gerr(&mut err) };
            let mut found: *mut c_void = std::ptr::null_mut();
            for i in 0..n.max(0) {
                let ch = unsafe { (a.atspi_accessible_get_child_at_index)(desk, i, &mut err) };
                unsafe { clear_gerr(&mut err) };
                if ch.is_null() {
                    continue;
                }
                let cpid = unsafe { (a.atspi_accessible_get_process_id)(ch, &mut err) };
                unsafe { clear_gerr(&mut err) };
                if cpid as i32 == pid {
                    found = ch;
                    break;
                }
                unsafe { g_unref(ch) };
            }
            unsafe { g_unref(desk) };
            if found.is_null() {
                Err(K_AX_ERROR_INVALID_UI_ELEMENT)
            } else {
                let ret = unsafe { g_ref(found) };
                *g = ElemTarget::Node { acc: found, pid };
                Ok((ret, pid))
            }
        }
    }
}

fn map_role(role_name: &str) -> &'static str {
    match role_name.to_ascii_lowercase().as_str() {
        "application" => "AXApplication",
        "frame" | "window" | "dialog" | "alert" | "file chooser" => "AXWindow",
        "push button" | "button" | "toggle button" => "AXButton",
        "check box" | "check menu item" => "AXCheckBox",
        "radio button" | "radio menu item" => "AXRadioButton",
        "text" | "entry" | "password text" => "AXTextField",
        "paragraph" | "document text" | "document frame" => "AXTextArea",
        "label" | "static" | "caption" | "heading" => "AXStaticText",
        "panel" | "filler" | "grouping" | "LayeredPane" | "split pane" => "AXGroup",
        "scroll pane" | "viewport" => "AXScrollArea",
        "scroll bar" => "AXScrollBar",
        "slider" => "AXSlider",
        "progress bar" | "level bar" => "AXProgressIndicator",
        "menu bar" => "AXMenuBar",
        "menu" | "popup menu" => "AXMenu",
        "menu item" => "AXMenuItem",
        "tool bar" => "AXToolbar",
        "table" | "tree table" => "AXTable",
        "tree" => "AXOutline",
        "list" | "list box" => "AXList",
        "table row" | "list item" | "tree item" => "AXRow",
        "table cell" => "AXCell",
        "combo box" => "AXPopUpButton",
        "page tab list" => "AXTabGroup",
        "page tab" => "AXRadioButton",
        "image" | "icon" | "canvas" => "AXImage",
        "document web" => "AXWebArea",
        "link" => "AXLink",
        "desktop frame" => "AXSystemWide",
        _ => "AXGroup",
    }
}

unsafe fn find_descendant_with_state(a: &Atspi, root: *mut c_void, state_bit: c_uint, pid: i32, depth: usize) -> *mut c_void {
    if root.is_null() || depth > 6 {
        return std::ptr::null_mut();
    }
    let ss = unsafe { (a.atspi_accessible_get_state_set)(root) };
    if !ss.is_null() {
        let has = unsafe { (a.atspi_state_set_contains)(ss, state_bit) } != 0;
        unsafe { g_unref(ss) };
        if has && depth > 0 {
            return unsafe { g_ref(root) };
        }
    }
    let mut err: *mut c_void = std::ptr::null_mut();
    let n = unsafe { (a.atspi_accessible_get_child_count)(root, &mut err) };
    unsafe { clear_gerr(&mut err) };
    for i in 0..n.clamp(0, 128) {
        let ch = unsafe { (a.atspi_accessible_get_child_at_index)(root, i, &mut err) };
        unsafe { clear_gerr(&mut err) };
        if ch.is_null() {
            continue;
        }
        let hit = unsafe { find_descendant_with_state(a, ch, state_bit, pid, depth + 1) };
        unsafe { g_unref(ch) };
        if !hit.is_null() {
            return hit;
        }
    }
    std::ptr::null_mut()
}

unsafe fn put_null(out: *mut CFTypeRef) {
    if !out.is_null() {
        unsafe { *out = std::ptr::null() };
    }
}

extern "C" fn ax_get_pid(el: CFTypeRef, out: *mut c_int) -> i32 {
    if out.is_null() {
        return K_AX_ERROR_ILLEGAL_ARGUMENT;
    }
    let Some(e) = cgobj::body::<Elem>(el, elem_tid()) else {
        return K_AX_ERROR_INVALID_UI_ELEMENT;
    };
    let pid = match &*ou::lock(&e.target) {
        ElemTarget::SystemWide => 0,
        ElemTarget::App(p) => *p,
        ElemTarget::Node { pid, .. } => *pid,
    };
    unsafe { *out = pid };
    K_AX_ERROR_SUCCESS
}

extern "C" fn ax_set_messaging_timeout(el: CFTypeRef, _timeout: f32) -> i32 {
    if cgobj::body::<Elem>(el, elem_tid()).is_none() {
        return K_AX_ERROR_INVALID_UI_ELEMENT;
    }
    K_AX_ERROR_SUCCESS
}

extern "C" fn ax_copy_attribute_names(el: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    unsafe { put_null(out) };
    if out.is_null() {
        return K_AX_ERROR_ILLEGAL_ARGUMENT;
    }
    if !is_trusted() {
        return K_AX_ERROR_API_DISABLED;
    }
    let Some(e) = cgobj::body::<Elem>(el, elem_tid()) else {
        return K_AX_ERROR_INVALID_UI_ELEMENT;
    };
    let Some(a) = atspi_ready() else {
        return K_AX_ERROR_CANNOT_COMPLETE;
    };
    let _g = ou::lock(&ATSPI_LOCK);
    let (acc, _) = match unsafe { resolve_acc(a, e) } {
        Ok(x) => x,
        Err(rc) => return rc,
    };
    let mut names = vec![
        "AXRole",
        "AXRoleDescription",
        "AXTitle",
        "AXDescription",
        "AXHelp",
        "AXParent",
        "AXChildren",
        "AXWindows",
        "AXFocusedUIElement",
        "AXFocusedWindow",
        "AXEnabled",
        "AXFocused",
    ];
    let comp = unsafe { (a.atspi_accessible_get_component_iface)(acc) };
    if !comp.is_null() {
        names.extend_from_slice(&["AXPosition", "AXSize", "AXFrame"]);
        unsafe { g_unref(comp) };
    }
    let txt = unsafe { (a.atspi_accessible_get_text_iface)(acc) };
    let val = unsafe { (a.atspi_accessible_get_value_iface)(acc) };
    if !txt.is_null() || !val.is_null() {
        names.push("AXValue");
    }
    if !txt.is_null() {
        names.extend_from_slice(&["AXNumberOfCharacters", "AXSelectedTextRange"]);
        unsafe { g_unref(txt) };
    }
    if !val.is_null() {
        names.extend_from_slice(&["AXMinValue", "AXMaxValue"]);
        unsafe { g_unref(val) };
    }
    unsafe { g_unref(acc) };
    unsafe { *out = cfx::arr(names.into_iter().map(cfx::s).collect()) };
    K_AX_ERROR_SUCCESS
}

extern "C" fn ax_copy_attribute_value(el: CFTypeRef, attr: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    unsafe { put_null(out) };
    if out.is_null() || attr.is_null() {
        return K_AX_ERROR_ILLEGAL_ARGUMENT;
    }
    if !is_trusted() {
        return K_AX_ERROR_API_DISABLED;
    }
    let Some(e) = cgobj::body::<Elem>(el, elem_tid()) else {
        return K_AX_ERROR_INVALID_UI_ELEMENT;
    };
    let Some(key) = cfx::text(attr) else {
        return K_AX_ERROR_ILLEGAL_ARGUMENT;
    };
    let Some(a) = atspi_ready() else {
        return K_AX_ERROR_CANNOT_COMPLETE;
    };
    let _g = ou::lock(&ATSPI_LOCK);
    let (acc, pid) = match unsafe { resolve_acc(a, e) } {
        Ok(x) => x,
        Err(rc) => return rc,
    };
    let mut err: *mut c_void = std::ptr::null_mut();
    let res: Result<CFTypeRef, i32> = unsafe {
        match key.as_str() {
            "AXRole" => {
                let rname = take_gstr((a.atspi_accessible_get_role_name)(acc, &mut err)).unwrap_or_default();
                clear_gerr(&mut err);
                Ok(cfx::s(map_role(&rname)))
            }
            "AXRoleDescription" => {
                let r = take_gstr((a.atspi_accessible_get_localized_role_name)(acc, &mut err))
                    .or_else(|| take_gstr((a.atspi_accessible_get_role_name)(acc, &mut err)))
                    .unwrap_or_default();
                clear_gerr(&mut err);
                Ok(cfx::s(&r))
            }
            "AXTitle" => {
                let s = take_gstr((a.atspi_accessible_get_name)(acc, &mut err)).unwrap_or_default();
                clear_gerr(&mut err);
                Ok(cfx::s(&s))
            }
            "AXDescription" => {
                let s = take_gstr((a.atspi_accessible_get_description)(acc, &mut err)).unwrap_or_default();
                clear_gerr(&mut err);
                Ok(cfx::s(&s))
            }
            "AXHelp" => {
                let s = take_gstr((a.atspi_accessible_get_help_text)(acc, &mut err)).unwrap_or_default();
                clear_gerr(&mut err);
                Ok(cfx::s(&s))
            }
            "AXParent" => {
                let p = (a.atspi_accessible_get_parent)(acc, &mut err);
                clear_gerr(&mut err);
                if p.is_null() {
                    Err(K_AX_ERROR_NO_VALUE)
                } else {
                    Ok(wrap_acc(p, pid))
                }
            }
            "AXChildren" | "AXWindows" => {
                let only_win = key == "AXWindows";
                let n = (a.atspi_accessible_get_child_count)(acc, &mut err);
                clear_gerr(&mut err);
                let mut kids = Vec::new();
                for i in 0..n.max(0) {
                    let ch = (a.atspi_accessible_get_child_at_index)(acc, i, &mut err);
                    clear_gerr(&mut err);
                    if ch.is_null() {
                        continue;
                    }
                    if only_win {
                        let rn = take_gstr((a.atspi_accessible_get_role_name)(ch, &mut err)).unwrap_or_default();
                        clear_gerr(&mut err);
                        if map_role(&rn) != "AXWindow" {
                            g_unref(ch);
                            continue;
                        }
                    }
                    kids.push(wrap_acc(ch, pid));
                }
                Ok(cfx::arr(kids))
            }
            "AXFocusedUIElement" | "AXFocusedWindow" => {
                let bit = if key == "AXFocusedWindow" { ATSPI_STATE_ACTIVE } else { ATSPI_STATE_FOCUSED };
                let hit = find_descendant_with_state(a, acc, bit, pid, 0);
                if hit.is_null() {
                    Err(K_AX_ERROR_NO_VALUE)
                } else {
                    Ok(wrap_acc(hit, pid))
                }
            }
            "AXEnabled" | "AXFocused" => {
                let bit = if key == "AXEnabled" { ATSPI_STATE_ENABLED } else { ATSPI_STATE_FOCUSED };
                let ss = (a.atspi_accessible_get_state_set)(acc);
                let b = if ss.is_null() {
                    false
                } else {
                    let v = (a.atspi_state_set_contains)(ss, bit) != 0;
                    g_unref(ss);
                    v
                };
                Ok(cfx::boolean(b))
            }
            "AXPosition" | "AXSize" | "AXFrame" => {
                let comp = (a.atspi_accessible_get_component_iface)(acc);
                if comp.is_null() {
                    Err(K_AX_ERROR_ATTRIBUTE_UNSUPPORTED)
                } else {
                    let r = (a.atspi_component_get_extents)(comp, ATSPI_COORD_SCREEN, &mut err);
                    clear_gerr(&mut err);
                    g_unref(comp);
                    if r.is_null() {
                        Err(K_AX_ERROR_CANNOT_COMPLETE)
                    } else {
                        let rect = [(*r).x as f64, (*r).y as f64, (*r).width as f64, (*r).height as f64];
                        if let Some(g) = GLib::get() {
                            (g.g_free)(r as *mut c_void);
                        }
                        let v = match key.as_str() {
                            "AXPosition" => ax_value_create(K_AX_VALUE_CGPOINT, rect.as_ptr() as *const c_void),
                            "AXSize" => ax_value_create(K_AX_VALUE_CGSIZE, rect[2..].as_ptr() as *const c_void),
                            _ => ax_value_create(K_AX_VALUE_CGRECT, rect.as_ptr() as *const c_void),
                        };
                        Ok(v)
                    }
                }
            }
            "AXValue" => {
                let txt = (a.atspi_accessible_get_text_iface)(acc);
                if !txt.is_null() {
                    let count = (a.atspi_text_get_character_count)(txt, &mut err);
                    clear_gerr(&mut err);
                    let s = if count > 0 {
                        take_gstr((a.atspi_text_get_text)(txt, 0, count, &mut err)).unwrap_or_default()
                    } else {
                        String::new()
                    };
                    clear_gerr(&mut err);
                    g_unref(txt);
                    Ok(cfx::s(&s))
                } else {
                    let val = (a.atspi_accessible_get_value_iface)(acc);
                    if !val.is_null() {
                        let cur = (a.atspi_value_get_current_value)(val, &mut err);
                        clear_gerr(&mut err);
                        g_unref(val);
                        Ok(cfx::flt(cur))
                    } else {
                        Err(K_AX_ERROR_ATTRIBUTE_UNSUPPORTED)
                    }
                }
            }
            "AXMinValue" | "AXMaxValue" => {
                let val = (a.atspi_accessible_get_value_iface)(acc);
                if val.is_null() {
                    Err(K_AX_ERROR_ATTRIBUTE_UNSUPPORTED)
                } else {
                    let num = if key == "AXMinValue" {
                        (a.atspi_value_get_minimum_value)(val, &mut err)
                    } else {
                        (a.atspi_value_get_maximum_value)(val, &mut err)
                    };
                    clear_gerr(&mut err);
                    g_unref(val);
                    Ok(cfx::flt(num))
                }
            }
            "AXNumberOfCharacters" => {
                let txt = (a.atspi_accessible_get_text_iface)(acc);
                if txt.is_null() {
                    Err(K_AX_ERROR_ATTRIBUTE_UNSUPPORTED)
                } else {
                    let n = (a.atspi_text_get_character_count)(txt, &mut err);
                    clear_gerr(&mut err);
                    g_unref(txt);
                    Ok(cfx::int(n.max(0) as i64))
                }
            }
            "AXSelectedTextRange" => {
                let txt = (a.atspi_accessible_get_text_iface)(acc);
                if txt.is_null() {
                    Err(K_AX_ERROR_ATTRIBUTE_UNSUPPORTED)
                } else {
                    let nsel = (a.atspi_text_get_n_selections)(txt, &mut err);
                    clear_gerr(&mut err);
                    let rng = if nsel > 0 {
                        let r = (a.atspi_text_get_selection)(txt, 0, &mut err);
                        clear_gerr(&mut err);
                        if !r.is_null() {
                            let st = (*r).start_offset.max(0) as i64;
                            let en = (*r).end_offset.max((*r).start_offset) as i64;
                            if let Some(g) = GLib::get() {
                                (g.g_free)(r as *mut c_void);
                            }
                            [st, en - st]
                        } else {
                            [0, 0]
                        }
                    } else {
                        let c = (a.atspi_text_get_caret_offset)(txt, &mut err).max(0) as i64;
                        clear_gerr(&mut err);
                        [c, 0]
                    };
                    g_unref(txt);
                    Ok(ax_value_create(K_AX_VALUE_CFRANGE, rng.as_ptr() as *const c_void))
                }
            }
            _ => Err(K_AX_ERROR_ATTRIBUTE_UNSUPPORTED),
        }
    };
    unsafe { g_unref(acc) };
    match res {
        Ok(v) => {
            unsafe { *out = v };
            K_AX_ERROR_SUCCESS
        }
        Err(code) => code,
    }
}

extern "C" fn ax_copy_param_names(el: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    unsafe { put_null(out) };
    if out.is_null() {
        return K_AX_ERROR_ILLEGAL_ARGUMENT;
    }
    if !is_trusted() {
        return K_AX_ERROR_API_DISABLED;
    }
    let Some(e) = cgobj::body::<Elem>(el, elem_tid()) else {
        return K_AX_ERROR_INVALID_UI_ELEMENT;
    };
    let Some(a) = atspi_ready() else {
        return K_AX_ERROR_CANNOT_COMPLETE;
    };
    let _g = ou::lock(&ATSPI_LOCK);
    let (acc, _) = match unsafe { resolve_acc(a, e) } {
        Ok(x) => x,
        Err(rc) => return rc,
    };
    let txt = unsafe { (a.atspi_accessible_get_text_iface)(acc) };
    let mut names = Vec::new();
    if !txt.is_null() {
        names.push(cfx::s("AXStringForRange"));
        names.push(cfx::s("AXBoundsForRange"));
        unsafe { g_unref(txt) };
    }
    unsafe { g_unref(acc) };
    unsafe { *out = cfx::arr(names) };
    K_AX_ERROR_SUCCESS
}

extern "C" fn ax_copy_param_value(el: CFTypeRef, attr: CFTypeRef, param: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    unsafe { put_null(out) };
    if out.is_null() || attr.is_null() || param.is_null() {
        return K_AX_ERROR_ILLEGAL_ARGUMENT;
    }
    if !is_trusted() {
        return K_AX_ERROR_API_DISABLED;
    }
    let Some(e) = cgobj::body::<Elem>(el, elem_tid()) else {
        return K_AX_ERROR_INVALID_UI_ELEMENT;
    };
    let Some(key) = cfx::text(attr) else {
        return K_AX_ERROR_ILLEGAL_ARGUMENT;
    };
    let mut rng = [0i64; 2];
    if ax_value_get_value(param, K_AX_VALUE_CFRANGE, rng.as_mut_ptr() as *mut c_void) == 0 {
        return K_AX_ERROR_ILLEGAL_ARGUMENT;
    }
    let Some(a) = atspi_ready() else {
        return K_AX_ERROR_CANNOT_COMPLETE;
    };
    let _g = ou::lock(&ATSPI_LOCK);
    let (acc, _) = match unsafe { resolve_acc(a, e) } {
        Ok(x) => x,
        Err(rc) => return rc,
    };
    let txt = unsafe { (a.atspi_accessible_get_text_iface)(acc) };
    unsafe { g_unref(acc) };
    if txt.is_null() {
        return K_AX_ERROR_PARAMETERIZED_ATTRIBUTE_UNSUPPORTED;
    }
    let start = rng[0].max(0) as c_int;
    let end = (rng[0] + rng[1]).max(rng[0]) as c_int;
    let mut err: *mut c_void = std::ptr::null_mut();
    let rc = unsafe {
        match key.as_str() {
            "AXStringForRange" => {
                let s = take_gstr((a.atspi_text_get_text)(txt, start, end, &mut err)).unwrap_or_default();
                clear_gerr(&mut err);
                *out = cfx::s(&s);
                K_AX_ERROR_SUCCESS
            }
            "AXBoundsForRange" => {
                let r = (a.atspi_text_get_range_extents)(txt, start, end, ATSPI_COORD_SCREEN, &mut err);
                clear_gerr(&mut err);
                if r.is_null() {
                    K_AX_ERROR_CANNOT_COMPLETE
                } else {
                    let rect = [(*r).x as f64, (*r).y as f64, (*r).width as f64, (*r).height as f64];
                    if let Some(g) = GLib::get() {
                        (g.g_free)(r as *mut c_void);
                    }
                    *out = ax_value_create(K_AX_VALUE_CGRECT, rect.as_ptr() as *const c_void);
                    K_AX_ERROR_SUCCESS
                }
            }
            _ => K_AX_ERROR_PARAMETERIZED_ATTRIBUTE_UNSUPPORTED,
        }
    };
    unsafe { g_unref(txt) };
    rc
}

extern "C" fn ax_is_attribute_settable(el: CFTypeRef, attr: CFTypeRef, settable: *mut u8) -> i32 {
    if settable.is_null() || attr.is_null() {
        return K_AX_ERROR_ILLEGAL_ARGUMENT;
    }
    unsafe { *settable = 0 };
    if !is_trusted() {
        return K_AX_ERROR_API_DISABLED;
    }
    if cgobj::body::<Elem>(el, elem_tid()).is_none() {
        return K_AX_ERROR_INVALID_UI_ELEMENT;
    }
    let Some(k) = cfx::text(attr) else {
        return K_AX_ERROR_ILLEGAL_ARGUMENT;
    };
    unsafe {
        *settable = u8::from(matches!(
            k.as_str(),
            "AXFocused" | "AXPosition" | "AXSize" | "AXValue" | "AXSelectedTextRange"
        ));
    }
    K_AX_ERROR_SUCCESS
}

extern "C" fn ax_set_attribute_value(el: CFTypeRef, attr: CFTypeRef, val: CFTypeRef) -> i32 {
    if attr.is_null() || val.is_null() {
        return K_AX_ERROR_ILLEGAL_ARGUMENT;
    }
    if !is_trusted() {
        return K_AX_ERROR_API_DISABLED;
    }
    let Some(e) = cgobj::body::<Elem>(el, elem_tid()) else {
        return K_AX_ERROR_INVALID_UI_ELEMENT;
    };
    let Some(key) = cfx::text(attr) else {
        return K_AX_ERROR_ILLEGAL_ARGUMENT;
    };
    let Some(a) = atspi_ready() else {
        return K_AX_ERROR_CANNOT_COMPLETE;
    };
    let _g = ou::lock(&ATSPI_LOCK);
    let (acc, _) = match unsafe { resolve_acc(a, e) } {
        Ok(x) => x,
        Err(rc) => return rc,
    };
    let mut err: *mut c_void = std::ptr::null_mut();
    let rc = unsafe {
        match key.as_str() {
            "AXFocused" => {
                if !bridge::bool_of(val) {
                    K_AX_ERROR_SUCCESS
                } else {
                    let comp = (a.atspi_accessible_get_component_iface)(acc);
                    if comp.is_null() {
                        K_AX_ERROR_ATTRIBUTE_UNSUPPORTED
                    } else {
                        let ok = (a.atspi_component_grab_focus)(comp, &mut err) != 0;
                        clear_gerr(&mut err);
                        g_unref(comp);
                        if ok { K_AX_ERROR_SUCCESS } else { K_AX_ERROR_FAILURE }
                    }
                }
            }
            "AXPosition" => {
                let mut pt = [0.0f64; 2];
                if ax_value_get_value(val, K_AX_VALUE_CGPOINT, pt.as_mut_ptr() as *mut c_void) == 0 {
                    K_AX_ERROR_ILLEGAL_ARGUMENT
                } else {
                    let comp = (a.atspi_accessible_get_component_iface)(acc);
                    if comp.is_null() {
                        K_AX_ERROR_ATTRIBUTE_UNSUPPORTED
                    } else {
                        let ok = (a.atspi_component_set_position)(comp, pt[0] as c_int, pt[1] as c_int, ATSPI_COORD_SCREEN, &mut err) != 0;
                        clear_gerr(&mut err);
                        g_unref(comp);
                        if ok { K_AX_ERROR_SUCCESS } else { K_AX_ERROR_FAILURE }
                    }
                }
            }
            "AXSize" => {
                let mut sz = [0.0f64; 2];
                if ax_value_get_value(val, K_AX_VALUE_CGSIZE, sz.as_mut_ptr() as *mut c_void) == 0 {
                    K_AX_ERROR_ILLEGAL_ARGUMENT
                } else {
                    let comp = (a.atspi_accessible_get_component_iface)(acc);
                    if comp.is_null() {
                        K_AX_ERROR_ATTRIBUTE_UNSUPPORTED
                    } else {
                        let ok = (a.atspi_component_set_size)(comp, sz[0] as c_int, sz[1] as c_int, &mut err) != 0;
                        clear_gerr(&mut err);
                        g_unref(comp);
                        if ok { K_AX_ERROR_SUCCESS } else { K_AX_ERROR_FAILURE }
                    }
                }
            }
            "AXValue" => {
                if let Some(s) = cfx::text(val) {
                    let et = (a.atspi_accessible_get_editable_text_iface)(acc);
                    if et.is_null() {
                        K_AX_ERROR_ATTRIBUTE_UNSUPPORTED
                    } else {
                        let c = cs(&s);
                        let ok = (a.atspi_editable_text_set_text_contents)(et, c.as_ptr(), &mut err) != 0;
                        clear_gerr(&mut err);
                        g_unref(et);
                        if ok { K_AX_ERROR_SUCCESS } else { K_AX_ERROR_FAILURE }
                    }
                } else if let Some(num) = bridge::num_as_f64(val) {
                    let vi = (a.atspi_accessible_get_value_iface)(acc);
                    if vi.is_null() {
                        K_AX_ERROR_ATTRIBUTE_UNSUPPORTED
                    } else {
                        let ok = (a.atspi_value_set_current_value)(vi, num, &mut err) != 0;
                        clear_gerr(&mut err);
                        g_unref(vi);
                        if ok { K_AX_ERROR_SUCCESS } else { K_AX_ERROR_FAILURE }
                    }
                } else {
                    K_AX_ERROR_ILLEGAL_ARGUMENT
                }
            }
            "AXSelectedTextRange" => {
                let mut rng = [0i64; 2];
                if ax_value_get_value(val, K_AX_VALUE_CFRANGE, rng.as_mut_ptr() as *mut c_void) == 0 {
                    K_AX_ERROR_ILLEGAL_ARGUMENT
                } else {
                    let txt = (a.atspi_accessible_get_text_iface)(acc);
                    if txt.is_null() {
                        K_AX_ERROR_ATTRIBUTE_UNSUPPORTED
                    } else {
                        let ok = if rng[1] <= 0 {
                            (a.atspi_text_set_caret_offset)(txt, rng[0] as c_int, &mut err) != 0
                        } else {
                            (a.atspi_text_set_selection)(txt, 0, rng[0] as c_int, (rng[0] + rng[1]) as c_int, &mut err) != 0
                        };
                        clear_gerr(&mut err);
                        g_unref(txt);
                        if ok { K_AX_ERROR_SUCCESS } else { K_AX_ERROR_FAILURE }
                    }
                }
            }
            _ => K_AX_ERROR_ATTRIBUTE_UNSUPPORTED,
        }
    };
    unsafe { g_unref(acc) };
    rc
}

extern "C" fn ax_copy_action_names(el: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    unsafe { put_null(out) };
    if out.is_null() {
        return K_AX_ERROR_ILLEGAL_ARGUMENT;
    }
    if !is_trusted() {
        return K_AX_ERROR_API_DISABLED;
    }
    let Some(e) = cgobj::body::<Elem>(el, elem_tid()) else {
        return K_AX_ERROR_INVALID_UI_ELEMENT;
    };
    let Some(a) = atspi_ready() else {
        return K_AX_ERROR_CANNOT_COMPLETE;
    };
    let _g = ou::lock(&ATSPI_LOCK);
    let (acc, _) = match unsafe { resolve_acc(a, e) } {
        Ok(x) => x,
        Err(rc) => return rc,
    };
    let act = unsafe { (a.atspi_accessible_get_action_iface)(acc) };
    unsafe { g_unref(acc) };
    let mut list: Vec<String> = Vec::new();
    if !act.is_null() {
        let mut err: *mut c_void = std::ptr::null_mut();
        let n = unsafe { (a.atspi_action_get_n_actions)(act, &mut err) };
        unsafe { clear_gerr(&mut err) };
        for i in 0..n.max(0) {
            if let Some(raw) = unsafe { take_gstr((a.atspi_action_get_action_name)(act, i, &mut err)) } {
                unsafe { clear_gerr(&mut err) };
                let mapped = match raw.to_ascii_lowercase().as_str() {
                    "click" | "press" | "activate" | "jump" => "AXPress".into(),
                    "menu" | "show-menu" => "AXShowMenu".into(),
                    _ => raw,
                };
                if !list.contains(&mapped) {
                    list.push(mapped);
                }
            }
        }
        unsafe { g_unref(act) };
    }
    unsafe { *out = cfx::arr(list.into_iter().map(|s| cfx::s(&s)).collect()) };
    K_AX_ERROR_SUCCESS
}

extern "C" fn ax_perform_action(el: CFTypeRef, action: CFTypeRef) -> i32 {
    if action.is_null() {
        return K_AX_ERROR_ILLEGAL_ARGUMENT;
    }
    if !is_trusted() {
        return K_AX_ERROR_API_DISABLED;
    }
    let Some(e) = cgobj::body::<Elem>(el, elem_tid()) else {
        return K_AX_ERROR_INVALID_UI_ELEMENT;
    };
    let Some(want) = cfx::text(action) else {
        return K_AX_ERROR_ILLEGAL_ARGUMENT;
    };
    let Some(a) = atspi_ready() else {
        return K_AX_ERROR_CANNOT_COMPLETE;
    };
    let _g = ou::lock(&ATSPI_LOCK);
    let (acc, _) = match unsafe { resolve_acc(a, e) } {
        Ok(x) => x,
        Err(rc) => return rc,
    };
    if want == "AXRaise" {
        let comp = unsafe { (a.atspi_accessible_get_component_iface)(acc) };
        unsafe { g_unref(acc) };
        if comp.is_null() {
            return K_AX_ERROR_ACTION_UNSUPPORTED;
        }
        let mut err: *mut c_void = std::ptr::null_mut();
        let ok = unsafe { (a.atspi_component_grab_focus)(comp, &mut err) != 0 };
        unsafe {
            clear_gerr(&mut err);
            g_unref(comp);
        }
        return if ok { K_AX_ERROR_SUCCESS } else { K_AX_ERROR_FAILURE };
    }
    let act = unsafe { (a.atspi_accessible_get_action_iface)(acc) };
    unsafe { g_unref(acc) };
    if act.is_null() {
        return K_AX_ERROR_ACTION_UNSUPPORTED;
    }
    let mut err: *mut c_void = std::ptr::null_mut();
    let n = unsafe { (a.atspi_action_get_n_actions)(act, &mut err) };
    unsafe { clear_gerr(&mut err) };
    let mut target_idx: Option<c_int> = None;
    for i in 0..n.max(0) {
        if let Some(raw) = unsafe { take_gstr((a.atspi_action_get_action_name)(act, i, &mut err)) } {
            unsafe { clear_gerr(&mut err) };
            let low = raw.to_ascii_lowercase();
            let hit = raw == want
                || (want == "AXPress" && matches!(low.as_str(), "click" | "press" | "activate" | "jump"))
                || (want == "AXShowMenu" && matches!(low.as_str(), "menu" | "show-menu"));
            if hit {
                target_idx = Some(i);
                break;
            }
        }
    }
    let rc = match target_idx {
        Some(i) => {
            let ok = unsafe { (a.atspi_action_do_action)(act, i, &mut err) != 0 };
            unsafe { clear_gerr(&mut err) };
            if ok { K_AX_ERROR_SUCCESS } else { K_AX_ERROR_FAILURE }
        }
        None => K_AX_ERROR_ACTION_UNSUPPORTED,
    };
    unsafe { g_unref(act) };
    rc
}

extern "C" fn ax_copy_element_at_position(app: CFTypeRef, x: f32, y: f32, out: *mut CFTypeRef) -> i32 {
    unsafe { put_null(out) };
    if out.is_null() {
        return K_AX_ERROR_ILLEGAL_ARGUMENT;
    }
    if !is_trusted() {
        return K_AX_ERROR_API_DISABLED;
    }
    let Some(e) = cgobj::body::<Elem>(app, elem_tid()) else {
        return K_AX_ERROR_INVALID_UI_ELEMENT;
    };
    let Some(a) = atspi_ready() else {
        return K_AX_ERROR_CANNOT_COMPLETE;
    };
    let _g = ou::lock(&ATSPI_LOCK);
    let (acc, pid) = match unsafe { resolve_acc(a, e) } {
        Ok(x) => x,
        Err(rc) => return rc,
    };
    let mut err: *mut c_void = std::ptr::null_mut();
    let comp = unsafe { (a.atspi_accessible_get_component_iface)(acc) };
    let mut hit: *mut c_void = std::ptr::null_mut();
    if !comp.is_null() {
        hit = unsafe { (a.atspi_component_get_accessible_at_point)(comp, x as c_int, y as c_int, ATSPI_COORD_SCREEN, &mut err) };
        unsafe {
            clear_gerr(&mut err);
            g_unref(comp);
        }
    }
    if hit.is_null() {
        // Walk top-level children (windows/apps) for component hit testing.
        let n = unsafe { (a.atspi_accessible_get_child_count)(acc, &mut err) };
        unsafe { clear_gerr(&mut err) };
        for i in 0..n.max(0) {
            let ch = unsafe { (a.atspi_accessible_get_child_at_index)(acc, i, &mut err) };
            unsafe { clear_gerr(&mut err) };
            if ch.is_null() {
                continue;
            }
            let ccomp = unsafe { (a.atspi_accessible_get_component_iface)(ch) };
            if !ccomp.is_null() {
                hit = unsafe { (a.atspi_component_get_accessible_at_point)(ccomp, x as c_int, y as c_int, ATSPI_COORD_SCREEN, &mut err) };
                unsafe {
                    clear_gerr(&mut err);
                    g_unref(ccomp);
                }
            }
            unsafe { g_unref(ch) };
            if !hit.is_null() {
                break;
            }
        }
    }
    unsafe { g_unref(acc) };
    if hit.is_null() {
        return K_AX_ERROR_NO_VALUE;
    }
    unsafe { *out = wrap_acc(hit, pid) };
    K_AX_ERROR_SUCCESS
}

// ------------------------------------------------------------------ AXObserver over AT-SPI D-Bus

type ObsCb = unsafe extern "C" fn(CFTypeRef, CFTypeRef, CFTypeRef, *mut c_void);
type ObsInfoCb = unsafe extern "C" fn(CFTypeRef, CFTypeRef, CFTypeRef, CFTypeRef, *mut c_void);

#[repr(C)]
struct RlSourceCtx {
    version: i64,
    info: *mut c_void,
    retain: Option<extern "C" fn(*const c_void) -> *const c_void>,
    release: Option<extern "C" fn(*const c_void)>,
    copy_description: Option<extern "C" fn(*const c_void) -> CFTypeRef>,
    equal: Option<extern "C" fn(*const c_void, *const c_void) -> u8>,
    hash: Option<extern "C" fn(*const c_void) -> u64>,
    schedule: Option<extern "C" fn(*mut c_void, CFTypeRef, CFTypeRef)>,
    cancel: Option<extern "C" fn(*mut c_void, CFTypeRef, CFTypeRef)>,
    perform: Option<extern "C" fn(*mut c_void)>,
}

struct RegNotif {
    element: usize, // retained AXUIElementRef
    notif: String,
    refcon: usize,
}

struct ObsCore {
    observer_ref: usize,
    pid: i32,
    cb_plain: Option<ObsCb>,
    cb_info: Option<ObsInfoCb>,
    rl_source: usize,
    runloops: Vec<usize>,
    regs: Vec<RegNotif>,
    queue: VecDeque<(usize, String, usize)>, // (element, notif, refcon)
    dbus_sub: Option<u64>,
}

struct Observer {
    core: Arc<Mutex<ObsCore>>,
}
unsafe impl Send for Observer {}
unsafe impl Sync for Observer {}

fn obs_tid() -> u16 {
    cg_type_id!(SLOT_AX_OBSERVER, obs_destroy, ptr_eq, ptr_hash, obs_desc)
}
fn ptr_eq(a: CFTypeRef, b: CFTypeRef) -> bool {
    a == b
}

fn obs_destroy(p: CFTypeRef) {
    if let Some(o) = cgobj::body::<Observer>(p, obs_tid()) {
        let mut g = ou::lock(&o.core);
        if let (Some(bus), Some(sub)) = (atspi_bus(), g.dbus_sub.take()) {
            bus.unsubscribe(sub);
        }
        for r in g.regs.drain(..) {
            cf::release(r.element as CFTypeRef);
        }
        if g.rl_source != 0 {
            if let Some(inv) = cf::resolve("_CFRunLoopSourceInvalidate") {
                let inv: extern "C" fn(CFTypeRef) = unsafe { std::mem::transmute(inv) };
                inv(g.rl_source as CFTypeRef);
            }
            cf::release(g.rl_source as CFTypeRef);
            g.rl_source = 0;
        }
    }
    cgobj::free::<Observer>(p);
}
fn obs_desc(_: CFTypeRef) -> String {
    "<AXObserver>".into()
}

extern "C" fn ax_observer_get_type_id() -> usize {
    obs_tid() as usize
}

fn atspi_bus() -> Option<&'static Bus> {
    static B: OnceLock<Option<Bus>> = OnceLock::new();
    B.get_or_init(|| {
        let addr = std::env::var("AT_SPI_BUS_ADDRESS")
            .ok()
            .filter(|s| !s.is_empty())
            .or_else(|| {
                let sess = Bus::session()?;
                let r = sess.call("org.a11y.Bus", "/org/a11y/bus", "org.a11y.Bus", "GetAddress", &[]).ok()?;
                r.first().and_then(|v| v.as_str()).map(str::to_string).filter(|s| !s.is_empty())
            })?;
        Bus::connect_address(&addr)
    })
    .as_ref()
}

fn map_atspi_signal_to_ax(sig: &Signal) -> Option<&'static str> {
    let detail = sig.args.first().and_then(|v| v.as_str()).unwrap_or("");
    match (sig.iface.as_str(), sig.member.as_str(), detail) {
        ("org.a11y.atspi.Event.Object", "StateChanged", "focused") => Some("AXFocusedUIElementChanged"),
        ("org.a11y.atspi.Event.Focus", "Focus", _) => Some("AXFocusedUIElementChanged"),
        ("org.a11y.atspi.Event.Window", "Activate", _) => Some("AXFocusedWindowChanged"),
        ("org.a11y.atspi.Event.Window", "Create", _) => Some("AXWindowCreated"),
        ("org.a11y.atspi.Event.Window", "Destroy", _) => Some("AXUIElementDestroyed"),
        ("org.a11y.atspi.Event.Window", "Move", _) => Some("AXWindowMoved"),
        ("org.a11y.atspi.Event.Window", "Resize", _) => Some("AXWindowResized"),
        ("org.a11y.atspi.Event.Object", "TextChanged", _) | ("org.a11y.atspi.Event.Object", "PropertyChange", "accessible-value") => {
            Some("AXValueChanged")
        }
        ("org.a11y.atspi.Event.Object", "TextCaretMoved", _) | ("org.a11y.atspi.Event.Object", "TextSelectionChanged", _) => {
            Some("AXSelectedTextChanged")
        }
        ("org.a11y.atspi.Event.Object", "PropertyChange", "accessible-name") => Some("AXTitleChanged"),
        ("org.a11y.atspi.Event.Object", "BoundsChanged", _) => Some("AXMoved"),
        _ => None,
    }
}

extern "C" fn obs_rl_schedule(info: *mut c_void, rl: CFTypeRef, _mode: CFTypeRef) {
    if info.is_null() || rl.is_null() {
        return;
    }
    let arc = unsafe { &*(info as *const Arc<Mutex<ObsCore>>) };
    let mut g = ou::lock(arc);
    let r = rl as usize;
    if !g.runloops.contains(&r) {
        g.runloops.push(r);
    }
}

extern "C" fn obs_rl_cancel(info: *mut c_void, rl: CFTypeRef, _mode: CFTypeRef) {
    if info.is_null() || rl.is_null() {
        return;
    }
    let arc = unsafe { &*(info as *const Arc<Mutex<ObsCore>>) };
    let mut g = ou::lock(arc);
    g.runloops.retain(|x| *x != rl as usize);
}

extern "C" fn obs_rl_release(info: *const c_void) {
    if !info.is_null() {
        drop(unsafe { Box::from_raw(info as *mut Arc<Mutex<ObsCore>>) });
    }
}

extern "C" fn obs_rl_perform(info: *mut c_void) {
    crate::frameworks::tsd::ensure();
    if info.is_null() {
        return;
    }
    let arc = unsafe { &*(info as *const Arc<Mutex<ObsCore>>) };
    let (obs_ref, cb_plain, cb_info, batch) = {
        let mut g = ou::lock(arc);
        let items: Vec<(usize, String, usize)> = g.queue.drain(..).collect();
        (g.observer_ref as CFTypeRef, g.cb_plain, g.cb_info, items)
    };
    for (el, notif, refcon) in batch {
        let ns = cfx::s(&notif);
        if let Some(cb) = cb_info {
            let empty = cfx::dict(Vec::new());
            unsafe { cb(obs_ref, el as CFTypeRef, ns, empty, refcon as *mut c_void) };
            cf::release(empty);
        } else if let Some(cb) = cb_plain {
            unsafe { cb(obs_ref, el as CFTypeRef, ns, refcon as *mut c_void) };
        }
        cf::release(ns);
        cf::release(el as CFTypeRef);
    }
}

fn create_observer(pid: c_int, cb_plain: Option<ObsCb>, cb_info: Option<ObsInfoCb>, out: *mut CFTypeRef) -> i32 {
    unsafe { put_null(out) };
    if out.is_null() || (cb_plain.is_none() && cb_info.is_none()) {
        return K_AX_ERROR_ILLEGAL_ARGUMENT;
    }
    if !is_trusted() {
        return K_AX_ERROR_API_DISABLED;
    }
    let core = Arc::new(Mutex::new(ObsCore {
        observer_ref: 0,
        pid,
        cb_plain,
        cb_info,
        rl_source: 0,
        runloops: Vec::new(),
        regs: Vec::new(),
        queue: VecDeque::new(),
        dbus_sub: None,
    }));
    let info_ptr = Box::into_raw(Box::new(core.clone())) as *mut c_void;
    let ctx = RlSourceCtx {
        version: 0,
        info: info_ptr,
        retain: None,
        release: Some(obs_rl_release),
        copy_description: None,
        equal: None,
        hash: None,
        schedule: Some(obs_rl_schedule),
        cancel: Some(obs_rl_cancel),
        perform: Some(obs_rl_perform),
    };
    let rl_src = cf::resolve("_CFRunLoopSourceCreate")
        .map(|f| {
            let create: extern "C" fn(CFTypeRef, i64, *const RlSourceCtx) -> CFTypeRef = unsafe { std::mem::transmute(f) };
            create(std::ptr::null(), 0, &ctx)
        })
        .unwrap_or_else(bridge::rl_source_noop);

    let obs = cgobj::adopt(obs_tid(), Observer { core: core.clone() });
    {
        let mut g = ou::lock(&core);
        g.observer_ref = obs as usize;
        g.rl_source = rl_src as usize;
    }
    unsafe { *out = obs };
    K_AX_ERROR_SUCCESS
}

extern "C" fn ax_observer_create(pid: c_int, cb: Option<ObsCb>, out: *mut CFTypeRef) -> i32 {
    create_observer(pid, cb, None, out)
}

extern "C" fn ax_observer_create_with_info(pid: c_int, cb: Option<ObsInfoCb>, out: *mut CFTypeRef) -> i32 {
    create_observer(pid, None, cb, out)
}

extern "C" fn ax_observer_get_run_loop_source(obs: CFTypeRef) -> CFTypeRef {
    cgobj::body::<Observer>(obs, obs_tid())
        .map(|o| ou::lock(&o.core).rl_source as CFTypeRef)
        .unwrap_or(std::ptr::null())
}

fn ensure_dbus_listener(core: &Arc<Mutex<ObsCore>>) {
    let mut g = ou::lock(core);
    if g.dbus_sub.is_some() {
        return;
    }
    let Some(bus) = atspi_bus() else {
        return;
    };
    let weak = Arc::downgrade(core);
    let sub = bus.subscribe(Rule::default(), move |sig| {
        let Some(ax_name) = map_atspi_signal_to_ax(sig) else {
            return;
        };
        let Some(arc) = weak.upgrade() else {
            return;
        };
        let (src, rls) = {
            let mut cg = ou::lock(&arc);
            let ObsCore { regs, queue, rl_source, runloops, .. } = &mut *cg;
            let mut matched = false;
            for r in regs.iter() {
                if r.notif == ax_name {
                    cf::retain(r.element as CFTypeRef);
                    queue.push_back((r.element, ax_name.to_string(), r.refcon));
                    matched = true;
                }
            }
            if !matched {
                return;
            }
            (*rl_source, runloops.clone())
        };
        if src != 0 {
            if let Some(sig_fn) = cf::resolve("_CFRunLoopSourceSignal") {
                let sig_fn: extern "C" fn(CFTypeRef) = unsafe { std::mem::transmute(sig_fn) };
                sig_fn(src as CFTypeRef);
            }
            if let Some(wake_fn) = cf::resolve("_CFRunLoopWakeUp") {
                let wake_fn: extern "C" fn(CFTypeRef) = unsafe { std::mem::transmute(wake_fn) };
                for rl in rls {
                    wake_fn(rl as CFTypeRef);
                }
            }
        }
    });
    g.dbus_sub = Some(sub);
}

extern "C" fn ax_observer_add_notification(obs: CFTypeRef, el: CFTypeRef, notif: CFTypeRef, refcon: *mut c_void) -> i32 {
    if !is_trusted() {
        return K_AX_ERROR_API_DISABLED;
    }
    let Some(o) = cgobj::body::<Observer>(obs, obs_tid()) else {
        return K_AX_ERROR_INVALID_UI_ELEMENT_OBSERVER;
    };
    if cgobj::body::<Elem>(el, elem_tid()).is_none() {
        return K_AX_ERROR_INVALID_UI_ELEMENT;
    }
    let Some(name) = cfx::text(notif) else {
        return K_AX_ERROR_ILLEGAL_ARGUMENT;
    };
    ensure_dbus_listener(&o.core);
    let mut g = ou::lock(&o.core);
    if g.regs.iter().any(|r| elem_eq(r.element as CFTypeRef, el) && r.notif == name) {
        return K_AX_ERROR_NOTIFICATION_ALREADY_REGISTERED;
    }
    g.regs.push(RegNotif {
        element: cf::retain(el) as usize,
        notif: name,
        refcon: refcon as usize,
    });
    K_AX_ERROR_SUCCESS
}

extern "C" fn ax_observer_remove_notification(obs: CFTypeRef, el: CFTypeRef, notif: CFTypeRef) -> i32 {
    let Some(o) = cgobj::body::<Observer>(obs, obs_tid()) else {
        return K_AX_ERROR_INVALID_UI_ELEMENT_OBSERVER;
    };
    let Some(name) = cfx::text(notif) else {
        return K_AX_ERROR_ILLEGAL_ARGUMENT;
    };
    let mut g = ou::lock(&o.core);
    if let Some(pos) = g.regs.iter().position(|r| elem_eq(r.element as CFTypeRef, el) && r.notif == name) {
        let old = g.regs.remove(pos);
        cf::release(old.element as CFTypeRef);
        K_AX_ERROR_SUCCESS
    } else {
        K_AX_ERROR_NOTIFICATION_NOT_REGISTERED
    }
}

// ------------------------------------------------------------------ AXCustomContent & Preferences

#[derive(Default)]
struct CustomContentState {
    label: String,
    value: String,
    attr_label: u64,
    attr_value: u64,
    importance: u64,
}
static CUSTOM_CONTENTS: States<CustomContentState> = States::new();

unsafe extern "C" fn cc_with_label_val(_cls: u64, _sel: u64, label: u64, val: u64) -> u64 {
    let o = ou::new_inst("AXCustomContent");
    let st = CUSTOM_CONTENTS.of(o);
    let mut g = ou::lock(&st);
    g.label = ou::text(label);
    g.value = ou::text(val);
    o
}

unsafe extern "C" fn cc_with_attr(_cls: u64, _sel: u64, al: u64, av: u64) -> u64 {
    let o = ou::new_inst("AXCustomContent");
    let st = CUSTOM_CONTENTS.of(o);
    let mut g = ou::lock(&st);
    g.attr_label = ou::retain(al);
    g.attr_value = ou::retain(av);
    g.label = ou::text(ou::send(al, "string", &[]));
    g.value = ou::text(ou::send(av, "string", &[]));
    o
}

unsafe extern "C" fn cc_label(this: u64, _sel: u64) -> u64 {
    ou::ns(&ou::lock(&CUSTOM_CONTENTS.of(this)).label)
}
unsafe extern "C" fn cc_value(this: u64, _sel: u64) -> u64 {
    ou::ns(&ou::lock(&CUSTOM_CONTENTS.of(this)).value)
}
unsafe extern "C" fn cc_attr_label(this: u64, _sel: u64) -> u64 {
    ou::lock(&CUSTOM_CONTENTS.of(this)).attr_label
}
unsafe extern "C" fn cc_attr_value(this: u64, _sel: u64) -> u64 {
    ou::lock(&CUSTOM_CONTENTS.of(this)).attr_value
}
unsafe extern "C" fn cc_importance(this: u64, _sel: u64) -> u64 {
    ou::lock(&CUSTOM_CONTENTS.of(this)).importance
}
unsafe extern "C" fn cc_set_importance(this: u64, _sel: u64, imp: u64) {
    ou::lock(&CUSTOM_CONTENTS.of(this)).importance = imp;
}
unsafe extern "C" fn cc_dealloc(this: u64, _sel: u64) {
    if let Some(st) = CUSTOM_CONTENTS.remove(this) {
        let g = ou::lock(&st);
        ou::release(g.attr_label);
        ou::release(g.attr_value);
    }
}

pub fn register() {
    ou::def_class(
        "AXCustomContent",
        "NSObject",
        &[
            ("customContentWithLabel:value:", cc_with_label_val as *const (), "@@:@@", true),
            ("customContentWithAttributedLabel:attributedValue:", cc_with_attr as *const (), "@@:@@", true),
            ("label", cc_label as *const (), "@@:", false),
            ("value", cc_value as *const (), "@@:", false),
            ("attributedLabel", cc_attr_label as *const (), "@@:", false),
            ("attributedValue", cc_attr_value as *const (), "@@:", false),
            ("importance", cc_importance as *const (), "Q@:", false),
            ("setImportance:", cc_set_importance as *const (), "v@:Q", false),
            ("dealloc", cc_dealloc as *const (), "v@:", false),
        ],
    );
}

extern "C" fn ax_prefers_non_blinking_cursor() -> u8 {
    // Check GTK3/GTK4 settings.ini (`gtk-cursor-blink=0` / `false`).
    let home = std::env::var("HOME").unwrap_or_default();
    let cfg = std::env::var("XDG_CONFIG_HOME").unwrap_or_else(|_| format!("{home}/.config"));
    for rel in ["gtk-4.0/settings.ini", "gtk-3.0/settings.ini"] {
        if let Ok(t) = std::fs::read_to_string(std::path::Path::new(&cfg).join(rel)) {
            for line in t.lines() {
                if let Some((k, v)) = line.split_once('=') {
                    if k.trim() == "gtk-cursor-blink" {
                        let val = v.trim();
                        return u8::from(val == "0" || val.eq_ignore_ascii_case("false"));
                    }
                }
            }
        }
    }
    0
}

pub fn resolve(name: &str) -> Option<u64> {
    let n = name.strip_prefix('_').unwrap_or(name);
    let konst = match n {
        "kAXTrustedCheckOptionPrompt" => "AXTrustedCheckOptionPrompt",
        "AXPrefersNonBlinkingTextInsertionIndicatorDidChangeNotification" => {
            "AXPrefersNonBlinkingTextInsertionIndicatorDidChangeNotification"
        }
        _ => "",
    };
    if !konst.is_empty() {
        return Some(constant_str(konst));
    }
    let p: *const () = match n {
        "AXIsProcessTrusted" => ax_is_process_trusted as *const (),
        "AXIsProcessTrustedWithOptions" => ax_is_process_trusted_with_options as *const (),
        "AXPrefersNonBlinkingTextInsertionIndicator" => ax_prefers_non_blinking_cursor as *const (),
        "AXUIElementGetTypeID" => ax_element_get_type_id as *const (),
        "AXUIElementCreateSystemWide" => ax_create_system_wide as *const (),
        "AXUIElementCreateApplication" => ax_create_application as *const (),
        "AXUIElementGetPid" => ax_get_pid as *const (),
        "AXUIElementSetMessagingTimeout" => ax_set_messaging_timeout as *const (),
        "AXUIElementCopyAttributeNames" => ax_copy_attribute_names as *const (),
        "AXUIElementCopyAttributeValue" => ax_copy_attribute_value as *const (),
        "AXUIElementCopyParameterizedAttributeNames" => ax_copy_param_names as *const (),
        "AXUIElementCopyParameterizedAttributeValue" => ax_copy_param_value as *const (),
        "AXUIElementIsAttributeSettable" => ax_is_attribute_settable as *const (),
        "AXUIElementSetAttributeValue" => ax_set_attribute_value as *const (),
        "AXUIElementCopyActionNames" => ax_copy_action_names as *const (),
        "AXUIElementPerformAction" => ax_perform_action as *const (),
        "AXUIElementCopyElementAtPosition" => ax_copy_element_at_position as *const (),
        "AXValueGetTypeID" => ax_value_get_type_id as *const (),
        "AXValueCreate" => ax_value_create as *const (),
        "AXValueGetType" => ax_value_get_type as *const (),
        "AXValueGetValue" => ax_value_get_value as *const (),
        "AXTextMarkerGetTypeID" => ax_marker_get_type_id as *const (),
        "AXTextMarkerCreate" => ax_marker_create as *const (),
        "AXTextMarkerGetLength" => ax_marker_get_length as *const (),
        "AXTextMarkerGetBytePtr" => ax_marker_get_byte_ptr as *const (),
        "AXTextMarkerRangeGetTypeID" => ax_range_get_type_id as *const (),
        "AXTextMarkerRangeCreate" => ax_range_create as *const (),
        "AXTextMarkerRangeCopyStartMarker" => ax_range_copy_start as *const (),
        "AXTextMarkerRangeCopyEndMarker" => ax_range_copy_end as *const (),
        "AXObserverGetTypeID" => ax_observer_get_type_id as *const (),
        "AXObserverCreate" => ax_observer_create as *const (),
        "AXObserverCreateWithInfoCallback" => ax_observer_create_with_info as *const (),
        "AXObserverGetRunLoopSource" => ax_observer_get_run_loop_source as *const (),
        "AXObserverAddNotification" => ax_observer_add_notification as *const (),
        "AXObserverRemoveNotification" => ax_observer_remove_notification as *const (),
        _ => return None,
    };
    Some(p as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ax_value_and_text_markers_round_trip() {
        let rect = [10.0f64, 20.0, 300.0, 400.0];
        let v = ax_value_create(K_AX_VALUE_CGRECT, rect.as_ptr() as *const c_void);
        assert!(!v.is_null());
        assert_eq!(ax_value_get_type(v), K_AX_VALUE_CGRECT);
        let mut back = [0.0f64; 4];
        assert_eq!(ax_value_get_value(v, K_AX_VALUE_CGRECT, back.as_mut_ptr() as *mut c_void), 1);
        assert_eq!(back, rect);
        // Wrong type query returns 0 without clobbering.
        assert_eq!(ax_value_get_value(v, K_AX_VALUE_CGPOINT, back.as_mut_ptr() as *mut c_void), 0);
        cf::release(v);

        let m1 = ax_marker_create(std::ptr::null(), b"start".as_ptr(), 5);
        let m2 = ax_marker_create(std::ptr::null(), b"end!".as_ptr(), 4);
        assert_eq!(ax_marker_get_length(m1), 5);
        assert_eq!(unsafe { std::slice::from_raw_parts(ax_marker_get_byte_ptr(m1), 5) }, b"start");
        let rng = ax_range_create(std::ptr::null(), m1, m2);
        assert!(!rng.is_null());
        let s = ax_range_copy_start(rng);
        let e = ax_range_copy_end(rng);
        assert!(cf::equal(s, m1));
        assert!(cf::equal(e, m2));
        cf::release(s);
        cf::release(e);
        cf::release(rng);
        cf::release(m1);
        cf::release(m2);
    }

    #[test]
    fn trust_persists_per_bundle_id_and_gates_atspi_queries_and_observers() {
        let dir = std::env::var("TMPDIR").unwrap_or_else(|_| "/tmp".into());
        let pfile = format!("{dir}/obuntu-ax-privacy-{}", std::process::id());
        let _ = std::fs::remove_file(&pfile);
        std::env::set_var("OBUNTU_MAC_PRIVACY_FILE", &pfile);
        std::env::set_var("OBUNTU_MAC_AX_BUNDLE_ID", "com.example.axtest");

        // Untrusted initially: AXIsProcessTrusted is false and queries return kAXErrorAPIDisabled.
        assert_eq!(ax_is_process_trusted(), 0);
        let sys = ax_create_system_wide();
        let mut out: CFTypeRef = std::ptr::null();
        assert_eq!(ax_copy_attribute_names(sys, &mut out), K_AX_ERROR_API_DISABLED);
        assert!(out.is_null());

        // Grant trust through the policy hook (persists in privacy file without opening a dialog).
        std::env::set_var("OBUNTU_MAC_PRIVACY_ANSWER", "allow");
        let opts = cfx::dict(vec![(cfx::s("AXTrustedCheckOptionPrompt"), cfx::boolean(true))]);
        assert_eq!(ax_is_process_trusted_with_options(opts), 1);
        cf::release(opts);
        std::env::remove_var("OBUNTU_MAC_PRIVACY_ANSWER");
        assert_eq!(ax_is_process_trusted(), 1);

        // A different bundle ID is still untrusted.
        std::env::set_var("OBUNTU_MAC_AX_BUNDLE_ID", "com.example.untrusted");
        assert_eq!(ax_is_process_trusted(), 0);

        // Switch back to trusted bundle and test AT-SPI desktop root + AXObserver run-loop source.
        std::env::set_var("OBUNTU_MAC_AX_BUNDLE_ID", "com.example.axtest");
        unsafe extern "C" fn dummy_obs(_o: CFTypeRef, _e: CFTypeRef, _n: CFTypeRef, _i: CFTypeRef, _r: *mut c_void) {}
        let mut obs: CFTypeRef = std::ptr::null();
        assert_eq!(ax_observer_create_with_info(1234, Some(dummy_obs), &mut obs), K_AX_ERROR_SUCCESS);
        assert!(!obs.is_null());
        assert!(!ax_observer_get_run_loop_source(obs).is_null());
        let notif = cfx::s("AXFocusedUIElementChanged");
        assert_eq!(ax_observer_add_notification(obs, sys, notif, std::ptr::null_mut()), K_AX_ERROR_SUCCESS);
        assert_eq!(
            ax_observer_add_notification(obs, sys, notif, std::ptr::null_mut()),
            K_AX_ERROR_NOTIFICATION_ALREADY_REGISTERED
        );
        assert_eq!(ax_observer_remove_notification(obs, sys, notif), K_AX_ERROR_SUCCESS);
        cf::release(notif);
        cf::release(obs);

        if atspi_ready().is_some() {
            let rc = ax_copy_attribute_names(sys, &mut out);
            if rc == K_AX_ERROR_SUCCESS {
                assert!(bridge::arr_count(out) >= 5);
                cf::release(out);
                let role_k = cfx::s("AXRole");
                let mut role_v: CFTypeRef = std::ptr::null();
                if ax_copy_attribute_value(sys, role_k, &mut role_v) == K_AX_ERROR_SUCCESS {
                    assert!(cfx::text(role_v).unwrap_or_default().starts_with("AX"));
                    cf::release(role_v);
                }
                cf::release(role_k);
            } else {
                eprintln!("AT-SPI bus not reachable in headless test session (rc={rc}); skipped live desktop tree query");
            }
        }

        cf::release(sys);
        std::env::remove_var("OBUNTU_MAC_AX_BUNDLE_ID");
        std::env::remove_var("OBUNTU_MAC_PRIVACY_FILE");
        let _ = std::fs::remove_file(&pfile);
    }

    #[test]
    fn ax_custom_content_objc_class_works() {
        crate::frameworks::foundation::ensure();
        register();
        let c = ou::cls("AXCustomContent");
        assert_ne!(c, 0);
        let obj = ou::send(c, "customContentWithLabel:value:", &[ou::ns("Volume"), ou::ns("75%")]);
        assert_ne!(obj, 0);
        assert_eq!(ou::text(ou::send(obj, "label", &[])), "Volume");
        assert_eq!(ou::text(ou::send(obj, "value", &[])), "75%");
    }
}
