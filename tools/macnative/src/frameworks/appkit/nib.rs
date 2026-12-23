//! Interface Builder nibs (compiled `NIBArchive` format): parse, instantiate the
//! objects through `-initWithCoder:` with a keyed decoder, wire outlets and
//! actions, send `awakeFromNib`. Used by NSApplicationMain (main menu, app
//! delegate), NSBundle `loadNibNamed:…`, NSNib, NSWindowController and
//! NSViewController.

use super::support::*;
use crate::frameworks::corefoundation::cf::bridge;
use crate::frameworks::objc;
use std::cell::RefCell;

#[derive(Clone, Debug)]
enum Val {
    Int(i64),
    Bool(bool),
    F32(f32),
    F64(f64),
    Data(Vec<u8>),
    Nil,
    Obj(u32),
}

struct Archive {
    objects: Vec<(usize, usize, usize)>,
    keys: Vec<String>,
    values: Vec<(usize, Val)>,
    classes: Vec<String>,
}

fn varint(d: &[u8], p: &mut usize) -> Option<usize> {
    let mut v = 0usize;
    let mut sh = 0;
    loop {
        let b = *d.get(*p)?;
        *p += 1;
        v |= ((b & 0x7f) as usize) << sh;
        sh += 7;
        if b & 0x80 != 0 {
            return Some(v);
        }
        if sh > 56 {
            return None;
        }
    }
}

fn le32(d: &[u8], p: usize) -> Option<u32> {
    Some(u32::from_le_bytes(d.get(p..p + 4)?.try_into().ok()?))
}

fn parse(d: &[u8]) -> Option<Archive> {
    if d.len() < 50 || &d[..10] != b"NIBArchive" {
        return None;
    }
    let h: Vec<usize> = (0..10).map(|i| le32(d, 10 + i * 4).unwrap_or(0) as usize).collect();
    let (no, oo, nk, ko, nv, vo, nc, co) = (h[2], h[3], h[4], h[5], h[6], h[7], h[8], h[9]);
    let mut keys = Vec::with_capacity(nk);
    let mut p = ko;
    for _ in 0..nk {
        let l = varint(d, &mut p)?;
        keys.push(String::from_utf8_lossy(d.get(p..p + l)?).into_owned());
        p += l;
    }
    let mut classes = Vec::with_capacity(nc);
    p = co;
    for _ in 0..nc {
        let l = varint(d, &mut p)?;
        let extra = varint(d, &mut p)?;
        p += 4 * extra;
        let raw = d.get(p..p + l)?;
        classes.push(String::from_utf8_lossy(raw).trim_end_matches('\0').to_string());
        p += l;
    }
    let mut values = Vec::with_capacity(nv);
    p = vo;
    for _ in 0..nv {
        let k = varint(d, &mut p)?;
        let t = *d.get(p)?;
        p += 1;
        let v = match t {
            0 => {
                let v = *d.get(p)? as i8 as i64;
                p += 1;
                Val::Int(v)
            }
            1 => {
                let v = i16::from_le_bytes(d.get(p..p + 2)?.try_into().ok()?) as i64;
                p += 2;
                Val::Int(v)
            }
            2 => {
                let v = i32::from_le_bytes(d.get(p..p + 4)?.try_into().ok()?) as i64;
                p += 4;
                Val::Int(v)
            }
            3 => {
                let v = i64::from_le_bytes(d.get(p..p + 8)?.try_into().ok()?);
                p += 8;
                Val::Int(v)
            }
            4 => Val::Bool(false),
            5 => Val::Bool(true),
            6 => {
                let v = f32::from_le_bytes(d.get(p..p + 4)?.try_into().ok()?);
                p += 4;
                Val::F32(v)
            }
            7 => {
                let v = f64::from_le_bytes(d.get(p..p + 8)?.try_into().ok()?);
                p += 8;
                Val::F64(v)
            }
            8 => {
                let l = varint(d, &mut p)?;
                let v = d.get(p..p + l)?.to_vec();
                p += l;
                Val::Data(v)
            }
            9 => Val::Nil,
            10 => {
                let v = le32(d, p)?;
                p += 4;
                Val::Obj(v)
            }
            _ => return None,
        };
        values.push((k, v));
    }
    let mut objects = Vec::with_capacity(no);
    p = oo;
    for _ in 0..no {
        let c = varint(d, &mut p)?;
        let f = varint(d, &mut p)?;
        let n = varint(d, &mut p)?;
        objects.push((c, f, n));
    }
    Some(Archive { objects, keys, values, classes })
}

struct Loader {
    ar: Archive,
    objs: Vec<u64>,
    state: Vec<u8>,
    owner: u64,
    storyboard: u64,
    storyboard_dir: String,
    external_objects: u64,
    scene_controller: u64,
    root_index: Option<usize>,
    created: Vec<u64>,
}

pub fn current_storyboard() -> u64 {
    with_top(|l| l.storyboard).unwrap_or(0)
}

pub fn current_storyboard_dir() -> String {
    with_top(|l| l.storyboard_dir.clone()).unwrap_or_default()
}

thread_local! {
    static LOADERS: RefCell<Vec<Loader>> = const { RefCell::new(Vec::new()) };
}

impl Loader {
    fn class_of(&self, i: usize) -> &str {
        self.ar.objects.get(i).and_then(|o| self.ar.classes.get(o.0)).map(|s| s.as_str()).unwrap_or("")
    }
    fn vals(&self, i: usize) -> Vec<(String, Val)> {
        let Some(&(_, f, n)) = self.ar.objects.get(i) else { return Vec::new() };
        (f..f + n).filter_map(|j| self.ar.values.get(j)).map(|(k, v)| (self.ar.keys.get(*k).cloned().unwrap_or_default(), v.clone())).collect()
    }
    fn val(&self, i: usize, key: &str) -> Option<Val> {
        self.vals(i).into_iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }
}

fn with_top<R>(f: impl FnOnce(&mut Loader) -> R) -> Option<R> {
    LOADERS.with(|l| l.borrow_mut().last_mut().map(f))
}

fn class_of(i: usize) -> String {
    with_top(|l| l.class_of(i).to_string()).unwrap_or_default()
}
fn val_of(i: usize, key: &str) -> Option<Val> {
    with_top(|l| l.val(i, key)).flatten()
}
fn vals_of(i: usize) -> Vec<(String, Val)> {
    with_top(|l| l.vals(i)).unwrap_or_default()
}

fn string_of(i: usize) -> Option<String> {
    match val_of(i, "NS.bytes") {
        Some(Val::Data(b)) => Some(String::from_utf8_lossy(&b).into_owned()),
        _ => None,
    }
}

fn obj_string(v: &Option<Val>) -> Option<String> {
    match v {
        Some(Val::Obj(i)) => string_of(*i as usize),
        _ => None,
    }
}

/// Class by name, including Swift `Module.Class` spellings.
pub fn lookup_class(name: &str) -> u64 {
    let c = class(name);
    if c != 0 {
        return c;
    }
    if let Some((module, cls)) = name.split_once('.') {
        let mangled = format!("_TtC{}{}{}{}", module.len(), module, cls.len(), cls);
        let c = class(&mangled);
        if c != 0 {
            return c;
        }
        let c = class(cls);
        if c != 0 {
            return c;
        }
    }
    0
}

/// Instantiate object `i` (memoised; in-progress objects return their allocation).
fn obj(i: usize) -> u64 {
    let (st, existing, is_root, owner) = with_top(|l| (l.state.get(i).copied().unwrap_or(2), l.objs.get(i).copied().unwrap_or(0), l.root_index == Some(i), l.owner)).unwrap_or((2, 0, false, 0));
    if st != 0 {
        return existing;
    }
    if is_root {
        set_obj(i, owner, 2);
        return owner;
    }
    set_state(i, 1);
    let c = class_of(i);
    let o = build(i, &c);
    set_obj(i, o, 2);
    o
}

fn set_state(i: usize, s: u8) {
    with_top(|l| {
        if let Some(x) = l.state.get_mut(i) {
            *x = s;
        }
    });
}
fn set_obj(i: usize, o: u64, s: u8) {
    with_top(|l| {
        if let Some(x) = l.objs.get_mut(i) {
            *x = o;
        }
        if let Some(x) = l.state.get_mut(i) {
            *x = s;
        }
    });
}

fn elements(i: usize) -> Vec<u64> {
    vals_of(i)
        .into_iter()
        .filter(|(k, _)| k == "UINibEncoderEmptyKey")
        .map(|(_, v)| match v {
            Val::Obj(j) => obj(j as usize),
            _ => 0,
        })
        .collect()
}

fn number(v: &Val) -> u64 {
    match v {
        Val::Int(n) => bridge::num_i64(*n) as u64,
        Val::Bool(b) => bridge::num_bool(*b) as u64,
        Val::F32(f) => bridge::num_f64(*f as f64) as u64,
        Val::F64(f) => bridge::num_f64(*f) as u64,
        Val::Data(b) => bridge::data_new(b, false) as u64,
        _ => 0,
    }
}

fn build(i: usize, c: &str) -> u64 {
    match c {
        "NSString" | "NSMutableString" | "NSLocalizableString" | "NSLocalizedString" => {
            let s = string_of(i).unwrap_or_default();
            bridge::str_new(&s, c == "NSMutableString") as u64
        }
        "NSData" | "NSMutableData" => {
            let bytes = match val_of(i, "NS.data").or_else(|| val_of(i, "NS.bytes")) {
                Some(Val::Data(b)) => b,
                _ => Vec::new(),
            };
            bridge::data_new(&bytes, c == "NSMutableData") as u64
        }
        "NSArray" | "NSMutableArray" => {
            let el = elements(i);
            let cf: Vec<_> = el.iter().filter(|o| **o != 0).map(|o| *o as bridge::Obj).collect();
            bridge::arr_new(&cf, c == "NSMutableArray") as u64
        }
        "NSSet" | "NSMutableSet" | "NSOrderedSet" | "NSMutableOrderedSet" => {
            let el = elements(i);
            let cf: Vec<_> = el.iter().filter(|o| **o != 0).map(|o| *o as bridge::Obj).collect();
            bridge::set_new(&cf, c.contains("Mutable")) as u64
        }
        "NSDictionary" | "NSMutableDictionary" => {
            let el = elements(i);
            let d = bridge::dict_new(true);
            for pair in el.chunks(2) {
                if pair.len() == 2 && pair[0] != 0 && pair[1] != 0 {
                    bridge::dict_set(d, pair[0] as bridge::Obj, pair[1] as bridge::Obj);
                }
            }
            d as u64
        }
        "NSNumber" => {
            for k in ["NS.intval", "NS.dblval", "NS.boolval", "NS.fltval"] {
                if let Some(v) = val_of(i, k) {
                    return number(&v);
                }
            }
            bridge::num_i64(0) as u64
        }
        "NSValue" | "IBClassReference" | "NSNibOutletConnector" | "NSNibControlConnector" | "NSNibAuxiliaryActionConnector" | "NSNibBindingConnector" | "NSIBHelpConnector" | "NSIBObjectData" => 0,
        "NSCustomObject" => {
            let name = obj_string(&val_of(i, "NSClassName")).unwrap_or_default();
            match name.as_str() {
                "NSApplication" => super::app::shared(),
                "FirstResponder" | "NSFirstResponder" => 0,
                _ => {
                    let cls = lookup_class(&name);
                    if cls == 0 {
                        if debug() {
                            eprintln!("obuntu-mac: AppKit nib: class {name} not found");
                        }
                        return 0;
                    }
                    let o = unsafe { objc::msg_send(cls, "alloc", &[]) };
                    set_obj(i, o, 1);
                    let o = unsafe { objc::msg_send(o, "init", &[]) };
                    with_top(|l| l.created.push(o));
                    o
                }
            }
        }
        "NSClassSwapper" => {
            let name = obj_string(&val_of(i, "NSClassName")).unwrap_or_default();
            let orig = obj_string(&val_of(i, "NSOriginalClassName")).unwrap_or_default();
            let with_init = matches!(val_of(i, "NSInitializeWithInit"), Some(Val::Bool(true)));
            let mut cls = lookup_class(&name);
            if cls == 0 {
                if debug() {
                    eprintln!("obuntu-mac: AppKit nib: class {name} not found, using {orig}");
                }
                cls = lookup_class(&orig);
            }
            if cls == 0 {
                return 0;
            }
            let o = unsafe { objc::msg_send(cls, "alloc", &[]) };
            set_obj(i, o, 1);
            let o = if with_init || orig == "NSObject" {
                unsafe { objc::msg_send(o, "init", &[]) }
            } else {
                init_with_coder(o, i)
            };
            with_top(|l| l.created.push(o));
            o
        }
        "NSCustomResource" => {
            let cls = obj_string(&val_of(i, "NSClassName")).unwrap_or_default();
            let name = obj_string(&val_of(i, "NSResourceName")).unwrap_or_default();
            if cls == "NSImage" || cls.is_empty() {
                unsafe { objc::msg_send(class("NSImage"), "imageNamed:", &[ns(&name)]) }
            } else {
                0
            }
        }
        "NSNibExternalObjectPlaceholder" => {
            let ident = obj_string(&val_of(i, "NSExternalObjectPlaceholderIdentifier")).unwrap_or_default();
            if ident == "NSStoryboardPlaceholder" {
                with_top(|l| l.storyboard).unwrap_or(0)
            } else {
                let ext = with_top(|l| l.external_objects).unwrap_or(0);
                if ext != 0 && !ident.is_empty() {
                    unsafe { objc::msg_send(ext, "objectForKey:", &[ns(&ident)]) }
                } else {
                    0
                }
            }
        }
        "NSWindowTemplate" => {
            let cname = obj_string(&val_of(i, "NSWindowClass")).unwrap_or_else(|| "NSWindow".to_string());
            let mut cls = lookup_class(&cname);
            if cls == 0 {
                cls = class("NSWindow");
            }
            if cls == 0 {
                return 0;
            }
            let r = obj_string(&val_of(i, "NSWindowRect"))
                .and_then(|s| match nums_in(&s).as_slice() {
                    [x, y, w, h] => Some(rect(*x, *y, *w, *h)),
                    _ => None,
                })
                .unwrap_or_else(|| rect(100.0, 100.0, 800.0, 600.0));
            let style = match val_of(i, "NSWindowStyleMask") {
                Some(Val::Int(n)) => n as u64,
                _ => 15,
            };
            let backing = match val_of(i, "NSWindowBacking") {
                Some(Val::Int(n)) => n as u64,
                _ => 2,
            };
            let w = unsafe { objc::msg_send(cls, "alloc", &[]) };
            set_obj(i, w, 1);
            let init_fn: extern "C" fn(u64, u64, NSRect, u64, u64, u8) -> u64 =
                unsafe { std::mem::transmute(objc::resolve("_objc_msgSend").unwrap()) };
            let w = init_fn(w, objc::selector("initWithContentRect:styleMask:backing:defer:"), r, style, backing, 0);
            if w != 0 {
                set_obj(i, w, 1);
                if let Some(Val::Obj(ti)) = val_of(i, "NSWindowTitle") {
                    let t = obj(ti as usize);
                    if t != 0 {
                        unsafe { objc::msg_send(w, "setTitle:", &[t]) };
                    }
                }
                if let Some(Val::Obj(vi)) = val_of(i, "NSWindowView") {
                    let v = obj(vi as usize);
                    if v != 0 {
                        unsafe { objc::msg_send(w, "setContentView:", &[v]) };
                    }
                }
                if let Some(Val::Obj(tbi)) = val_of(i, "NSViewClass") {
                    let tb = obj(tbi as usize);
                    if tb != 0 && is_kind(tb, "NSToolbar") {
                        unsafe { objc::msg_send(w, "setToolbar:", &[tb]) };
                    }
                }
                if let Some(s) = obj_string(&val_of(i, "NSWindowContentMinSize")) {
                    if let [mw, mh] = nums_in(&s).as_slice() {
                        let sz_fn: extern "C" fn(u64, u64, NSSize) =
                            unsafe { std::mem::transmute(objc::resolve("_objc_msgSend").unwrap()) };
                        sz_fn(w, objc::selector("setContentMinSize:"), size(*mw, *mh));
                    }
                }
                if let Some(Val::Obj(ai)) = val_of(i, "NSFrameAutosaveName") {
                    let a = obj(ai as usize);
                    if a != 0 {
                        unsafe { objc::msg_send(w, "setFrameAutosaveName:", &[a]) };
                    }
                }
                with_top(|l| l.created.push(w));
            }
            w
        }
        _ => {
            let cls = lookup_class(c);
            if cls == 0 {
                if debug() {
                    eprintln!("obuntu-mac: AppKit nib: class {c} not found");
                }
                return 0;
            }
            let o = unsafe { objc::msg_send(cls, "alloc", &[]) };
            set_obj(i, o, 1);
            let o = init_with_coder(o, i);
            with_top(|l| l.created.push(o));
            o
        }
    }
}

// ---------------------------------------------------------------------------
// The keyed decoder handed to -initWithCoder:

#[derive(Default)]
struct DecState {
    index: usize,
}

fn decoder_for(i: usize) -> u64 {
    let d = unsafe { objc::msg_send(class("OBNibDecoder"), "alloc", &[]) };
    if let Some(s) = st::<DecState>(d) {
        s.index = i;
    }
    d
}

fn init_with_coder(o: u64, i: usize) -> u64 {
    let d = decoder_for(i);
    let r = unsafe { objc::msg_send(o, "initWithCoder:", &[d]) };
    release_obj(d);
    r
}

fn dec_index(coder: u64) -> Option<usize> {
    st_get::<DecState>(coder).map(|s| s.index)
}

/// For AppKit's own initWithCoder: implementations: values of the object being decoded.
pub fn coder_value_obj(coder: u64, key: &str) -> Option<u64> {
    let i = dec_index(coder)?;
    match val_of(i, key)? {
        Val::Obj(j) => Some(obj(j as usize)),
        Val::Nil => Some(0),
        v => Some(number(&v)),
    }
}
pub fn coder_object(coder: u64, key: &str) -> u64 {
    if dec_index(coder).is_some() {
        return coder_value_obj(coder, key).unwrap_or(0);
    }
    if coder != 0 && responds(coder, "decodeObjectForKey:") {
        return unsafe { objc::msg_send(coder, "decodeObjectForKey:", &[ns(key)]) };
    }
    0
}
pub fn coder_string(coder: u64, key: &str) -> Option<String> {
    let o = coder_object(coder, key);
    if o == 0 { None } else { Some(text(o)) }
}
pub fn coder_int(coder: u64, key: &str) -> Option<i64> {
    let i = dec_index(coder)?;
    match val_of(i, key)? {
        Val::Int(n) => Some(n),
        Val::Bool(b) => Some(b as i64),
        Val::F32(f) => Some(f as i64),
        Val::F64(f) => Some(f as i64),
        _ => None,
    }
}
pub fn coder_bool(coder: u64, key: &str) -> Option<bool> {
    let i = dec_index(coder)?;
    match val_of(i, key)? {
        Val::Bool(b) => Some(b),
        Val::Int(n) => Some(n != 0),
        _ => None,
    }
}
pub fn coder_f64(coder: u64, key: &str) -> Option<f64> {
    let i = dec_index(coder)?;
    match val_of(i, key)? {
        Val::F32(f) => Some(f as f64),
        Val::F64(f) => Some(f),
        Val::Int(n) => Some(n as f64),
        _ => None,
    }
}
fn nums_in(s: &str) -> Vec<f64> {
    s.split(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-' || c == 'e'))
        .filter(|t| !t.is_empty())
        .filter_map(|t| t.parse().ok())
        .collect()
}
pub fn coder_rect(coder: u64, key: &str) -> Option<NSRect> {
    let s = coder_string(coder, key)?;
    match nums_in(&s).as_slice() {
        [x, y, w, h] => Some(rect(*x, *y, *w, *h)),
        _ => None,
    }
}
pub fn coder_size(coder: u64, key: &str) -> Option<NSSize> {
    let s = coder_string(coder, key)?;
    match nums_in(&s).as_slice() {
        [w, h] => Some(size(*w, *h)),
        _ => None,
    }
}

unsafe extern "C" fn d_keyed(_: u64, _: u64) -> u64 { 1 }
unsafe extern "C" fn d_contains(this: u64, _: u64, key: u64) -> u64 {
    let Some(i) = dec_index(this) else { return 0 };
    yes(val_of(i, &text(key)).is_some())
}
unsafe extern "C" fn d_object(this: u64, _: u64, key: u64) -> u64 {
    let v = coder_value_obj(this, &text(key)).unwrap_or(0);
    v
}
unsafe extern "C" fn d_object_of(this: u64, s: u64, _cls: u64, key: u64) -> u64 { unsafe { d_object(this, s, key) } }
unsafe extern "C" fn d_bool(this: u64, _: u64, key: u64) -> u64 { yes(coder_bool(this, &text(key)).unwrap_or(false)) }
unsafe extern "C" fn d_int(this: u64, _: u64, key: u64) -> i64 { coder_int(this, &text(key)).unwrap_or(0) }
unsafe extern "C" fn d_double(this: u64, _: u64, key: u64) -> f64 { coder_f64(this, &text(key)).unwrap_or(0.0) }
unsafe extern "C" fn d_float(this: u64, _: u64, key: u64) -> f32 { coder_f64(this, &text(key)).unwrap_or(0.0) as f32 }
unsafe extern "C" fn d_bytes(this: u64, _: u64, key: u64, len: *mut u64) -> *const u8 {
    let Some(i) = dec_index(this) else { return std::ptr::null() };
    match val_of(i, &text(key)) {
        Some(Val::Data(b)) => {
            if !len.is_null() {
                unsafe { *len = b.len() as u64 };
            }
            let d = bridge::data_new(&b, false);
            objc::push_autorelease(d as u64);
            bridge::data_ptr(d)
        }
        _ => {
            if !len.is_null() {
                unsafe { *len = 0 };
            }
            std::ptr::null()
        }
    }
}
unsafe extern "C" fn d_point(this: u64, _: u64, key: u64) -> NSPoint {
    coder_size(this, &text(key)).map(|s| point(s.width, s.height)).unwrap_or(point(0.0, 0.0))
}
unsafe extern "C" fn d_size(this: u64, _: u64, key: u64) -> NSSize { coder_size(this, &text(key)).unwrap_or(size(0.0, 0.0)) }
unsafe extern "C" fn d_rect(this: u64, _: u64, key: u64) -> NSRect { coder_rect(this, &text(key)).unwrap_or_else(zero_rect) }
unsafe extern "C" fn d_nil(_: u64, _: u64) -> u64 { 0 }
unsafe extern "C" fn d_version(_: u64, _: u64, _: u64) -> i64 { 0 }
unsafe extern "C" fn d_value_at(_: u64, _: u64, _: u64, _: u64) {}

pub fn register() {
    if class("NSCoder") == 0 {
        let _ = Class::new("NSCoder", "NSObject")
            .inst("allowsKeyedCoding", ret_no as *const (), "B@:")
            .inst("requiresSecureCoding", ret_no as *const (), "B@:")
            .inst("decodingFailurePolicy", ret_zero as *const (), "q@:")
            .inst("error", ret_zero as *const (), "@@:")
            .inst("systemVersion", ret_zero as *const (), "I@:");
    }
    let _ = root_under("OBNibDecoder", class("NSCoder"));
    let c = class("OBNibDecoder");
    let add = |n: &str, f: *const (), t: &str| {
        objc::add_method(c, n, f as u64, t, false);
    };
    add("allowsKeyedCoding", d_keyed as *const (), "B@:");
    add("containsValueForKey:", d_contains as *const (), "B@:@");
    add("decodeObjectForKey:", d_object as *const (), "@@:@");
    add("decodeObjectOfClass:forKey:", d_object_of as *const (), "@@:#@");
    add("decodeObjectOfClasses:forKey:", d_object_of as *const (), "@@:@@");
    add("decodeArrayOfObjectsOfClass:forKey:", d_object_of as *const (), "@@:#@");
    add("decodeArrayOfObjectsOfClasses:forKey:", d_object_of as *const (), "@@:@@");
    add("decodeDictionaryWithKeysOfClass:objectsOfClass:forKey:", d_object_of3 as *const (), "@@:##@");
    add("decodeTopLevelObjectForKey:error:", d_object_err as *const (), "@@:@^@");
    add("decodeBoolForKey:", d_bool as *const (), "B@:@");
    add("decodeIntForKey:", d_int as *const (), "i@:@");
    add("decodeIntegerForKey:", d_int as *const (), "q@:@");
    add("decodeInt32ForKey:", d_int as *const (), "i@:@");
    add("decodeInt64ForKey:", d_int as *const (), "q@:@");
    add("decodeDoubleForKey:", d_double as *const (), "d@:@");
    add("decodeFloatForKey:", d_float as *const (), "f@:@");
    add("decodeBytesForKey:returnedLength:", d_bytes as *const (), "r*@:@^Q");
    add("decodePointForKey:", d_point as *const (), "{CGPoint=dd}@:@");
    add("decodeSizeForKey:", d_size as *const (), "{CGSize=dd}@:@");
    add("decodeRectForKey:", d_rect as *const (), "{CGRect=dddd}@:@");
    add("decodeObject", d_nil as *const (), "@@:");
    add("decodeValueOfObjCType:at:", d_value_at as *const (), "v@:r*^v");
    add("versionForClassName:", d_version as *const (), "q@:@");
    add("requiresSecureCoding", ret_no as *const (), "B@:");
    add("error", d_nil as *const (), "@@:");
    add("failWithError:", nop1 as *const (), "v@:@");

    let _ = root("NSNib")
        .inst("initWithCoder:", nib_init_coder as *const (), "@@:@")
        .inst("initWithNibNamed:bundle:", nib_init_named as *const (), "@@:@@")
        .inst("initWithNibData:bundle:", nib_init_data as *const (), "@@:@@")
        .inst("instantiateWithOwner:topLevelObjects:", nib_instantiate as *const (), "B@:@^@")
        .inst("instantiateNibWithOwner:topLevelObjects:", nib_instantiate as *const (), "B@:@^@");
    let _ = root("NSStoryboard")
        .meta("storyboardWithName:bundle:", sb_with_name as *const (), "@@:@@")
        .inst("instantiateInitialController", sb_init_ctrl as *const (), "@@:")
        .inst("instantiateInitialControllerWithCreator:", sb_init_ctrl_creator as *const (), "@@:@?")
        .inst("instantiateControllerWithIdentifier:", sb_ctrl_with_id as *const (), "@@:@")
        .inst("instantiateControllerWithIdentifier:creator:", sb_ctrl_with_id_creator as *const (), "@@:@@?");
    let b = class("NSBundle");
    if b != 0 {
        objc::add_method(b, "loadNibNamed:owner:topLevelObjects:", bundle_load3 as u64, "B@:@@^@", false);
        objc::add_method(b, "loadNibNamed:owner:", bundle_load2 as u64, "B@:@@", true);
        objc::add_method(b, "loadNibFile:externalNameTable:withZone:", bundle_load_file as u64, "B@:@@^v", true);
        objc::add_method(b, "pathForImageResource:", bundle_image_path as u64, "@@:@", false);
        objc::add_method(b, "imageForResource:", bundle_image as u64, "@@:@", false);
    }
}
unsafe extern "C" fn d_object_of3(this: u64, s: u64, _a: u64, _b: u64, key: u64) -> u64 { unsafe { d_object(this, s, key) } }
unsafe extern "C" fn d_object_err(this: u64, s: u64, key: u64, _err: u64) -> u64 { unsafe { d_object(this, s, key) } }

// ---------------------------------------------------------------------------
// Loading

fn resources_dir(bundle: u64) -> Option<String> {
    let b = if bundle != 0 { bundle } else { unsafe { objc::msg_send(class("NSBundle"), "mainBundle", &[]) } };
    let rp = unsafe { objc::msg_send(b, "resourcePath", &[]) };
    let s = text(rp);
    if !s.is_empty() {
        return Some(s);
    }
    let bp = text(unsafe { objc::msg_send(b, "bundlePath", &[]) });
    if bp.is_empty() { None } else { Some(format!("{bp}/Contents/Resources")) }
}

fn preferred_lprojs() -> Vec<String> {
    let mut v = Vec::new();
    if let Ok(lang) = std::env::var("LANG") {
        let l = lang.split(['.', '_']).next().unwrap_or("").to_string();
        if !l.is_empty() && l != "C" {
            v.push(format!("{l}.lproj"));
        }
    }
    for l in ["Base.lproj", "en.lproj", "English.lproj", "en_US.lproj", "en_GB.lproj"] {
        v.push(l.to_string());
    }
    v
}

fn nib_file(dir: &str, name: &str) -> Option<Vec<u8>> {
    let name = name.trim_end_matches(".nib");
    let mut candidates = vec![format!("{dir}/{name}.nib")];
    for l in preferred_lprojs() {
        candidates.push(format!("{dir}/{l}/{name}.nib"));
    }
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if n.ends_with(".lproj") {
                candidates.push(format!("{dir}/{n}/{name}.nib"));
            }
        }
    }
    for c in candidates {
        let p = std::path::Path::new(&c);
        if p.is_file() {
            if let Ok(d) = std::fs::read(p) {
                return Some(d);
            }
        } else if p.is_dir() {
            for inner in ["keyedobjects-110000.nib", "keyedobjects-101300.nib", "keyedobjects.nib", "runtime.nib"] {
                if let Ok(d) = std::fs::read(p.join(inner)) {
                    return Some(d);
                }
            }
        }
    }
    None
}

/// Load nib `name` from the main bundle with `owner`. `top_out`: `NSArray **` (or 0).
pub fn load_named(name: &str, owner: u64, top_out: u64) -> bool {
    load_from_bundle(name, 0, owner, top_out)
}

fn load_from_bundle(name: &str, bundle: u64, owner: u64, top_out: u64) -> bool {
    let Some(dir) = resources_dir(bundle) else { return false };
    let Some(data) = nib_file(&dir, name) else {
        if debug() {
            eprintln!("obuntu-mac: AppKit: nib {name} not found in {dir}");
        }
        return false;
    };
    instantiate(&data, owner, top_out)
}

/// Instantiate a NIBArchive. Returns false when the format is not understood.
pub fn instantiate(data: &[u8], owner: u64, top_out: u64) -> bool {
    instantiate_in_storyboard(data, owner, 0, "", 0, top_out)
}

pub fn load_from_dir(dir: &str, name: &str, owner: u64, storyboard: u64, external_objects: u64, top_out: u64) -> bool {
    let Some(data) = nib_file(dir, name) else { return false };
    instantiate_in_storyboard(&data, owner, storyboard, dir, external_objects, top_out)
}

fn instantiate_in_storyboard(data: &[u8], owner: u64, storyboard: u64, storyboard_dir: &str, external_objects: u64, top_out: u64) -> bool {
    let Some(ar) = parse(data) else {
        if debug() {
            eprintln!("obuntu-mac: AppKit: nib format not supported (not NIBArchive)");
        }
        return false;
    };
    let n = ar.objects.len();
    LOADERS.with(|l| {
        l.borrow_mut().push(Loader {
            ar,
            objs: vec![0; n],
            state: vec![0; n],
            owner,
            storyboard,
            storyboard_dir: storyboard_dir.to_string(),
            external_objects,
            scene_controller: 0,
            root_index: None,
            created: Vec::new(),
        })
    });
    let ok = run_loader();
    let (top, scene_ctrl) = LOADERS.with(|l| l.borrow_mut().pop()).map(|l| (top_level(&l), l.scene_controller)).unwrap_or_default();
    LAST_SCENE_CTRL.with(|c| c.set(scene_ctrl));
    if top_out != 0 {
        let arr = array_of(&top);
        unsafe { *(top_out as *mut u64) = arr };
    }
    for o in top {
        retain_obj(o);
    }
    ok
}

thread_local! {
    static LAST_SCENE_CTRL: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

fn top_level(l: &Loader) -> Vec<u64> {
    let _ = l;
    TOP.with(|t| t.borrow_mut().pop()).unwrap_or_default()
}

thread_local! {
    static TOP: RefCell<Vec<Vec<u64>>> = const { RefCell::new(Vec::new()) };
}

fn run_loader() -> bool {
    // Object 0 is the archive root; its IB.objectdata is NSIBObjectData.
    let data_idx = match val_of(0, "IB.objectdata") {
        Some(Val::Obj(i)) => i as usize,
        _ => {
            TOP.with(|t| t.borrow_mut().push(Vec::new()));
            return false;
        }
    };
    let root = match val_of(data_idx, "NSRoot") {
        Some(Val::Obj(i)) => Some(i as usize),
        _ => None,
    };
    with_top(|l| l.root_index = root);
    let owner = with_top(|l| l.owner).unwrap_or(0);
    if let Some(r) = root {
        set_obj(r, owner, 2);
    }
    // Every object IB knows about, and its parent.
    let keys_idx = match val_of(data_idx, "NSObjectsKeys") {
        Some(Val::Obj(i)) => Some(i as usize),
        _ => None,
    };
    let vals_idx = match val_of(data_idx, "NSObjectsValues") {
        Some(Val::Obj(i)) => Some(i as usize),
        _ => None,
    };
    let key_list: Vec<usize> = keys_idx.map(|k| obj_indices(k)).unwrap_or_default();
    let parent_list: Vec<usize> = vals_idx.map(|k| obj_indices(k)).unwrap_or_default();
    let mut all = Vec::new();
    for k in &key_list {
        all.push((*k, obj(*k)));
    }
    // Connections.
    if let Some(Val::Obj(ci)) = val_of(data_idx, "NSConnections") {
        for c in obj_indices(ci as usize) {
            connect(c);
        }
    }
    // Menus with special names.
    for (_, o) in &all {
        if *o != 0 && is_kind(*o, "NSMenu") {
            super::menu::nib_menu_loaded(*o, owner);
        }
    }
    // awakeFromNib (owner included, as on macOS).
    let mut woken = Vec::new();
    for (_, o) in all.iter() {
        if *o != 0 && !woken.contains(o) && unsafe { objc::msg_send(*o, "respondsToSelector:", &[objc::selector("awakeFromNib")]) } != 0 {
            woken.push(*o);
        }
    }
    if owner != 0 && !woken.contains(&owner) && responds(owner, "awakeFromNib") && owner != super::app::NS_APP.load(std::sync::atomic::Ordering::SeqCst) {
        woken.push(owner);
    }
    for o in woken {
        unsafe { objc::msg_send(o, "awakeFromNib", &[]) };
    }
    // Top-level objects: parent is the root (File's Owner).
    let mut top = Vec::new();
    for (n, k) in key_list.iter().enumerate() {
        let parent = parent_list.get(n).copied();
        if parent == root && Some(*k) != root {
            let o = with_top(|l| l.objs.get(*k).copied().unwrap_or(0)).unwrap_or(0);
            if o != 0 {
                top.push(o);
            }
        }
    }
    TOP.with(|t| t.borrow_mut().push(top));
    // Windows marked "visible at launch".
    if let Some(Val::Obj(vi)) = val_of(data_idx, "NSVisibleWindows") {
        for w in elements_or_set(vi as usize) {
            if w != 0 {
                unsafe { objc::msg_send(w, "makeKeyAndOrderFront:", &[0]) };
            }
        }
    }
    true
}

fn elements_or_set(i: usize) -> Vec<u64> {
    elements(i)
}

/// Archive indices held by a collection object (without instantiating them).
fn obj_indices(i: usize) -> Vec<usize> {
    vals_of(i)
        .into_iter()
        .filter(|(k, _)| k == "UINibEncoderEmptyKey")
        .filter_map(|(_, v)| match v {
            Val::Obj(j) => Some(j as usize),
            _ => None,
        })
        .collect()
}

fn connect(c: usize) {
    let cls = class_of(c);
    let src_idx = match val_of(c, "NSSource") {
        Some(Val::Obj(i)) => Some(i as usize),
        _ => None,
    };
    let src = src_idx.map(obj).unwrap_or(0);
    let dst = match val_of(c, "NSDestination") {
        Some(Val::Obj(i)) => obj(i as usize),
        _ => 0,
    };
    let label = obj_string(&val_of(c, "NSLabel")).unwrap_or_default();
    match cls.as_str() {
        "NSNibOutletConnector" => {
            if label == "sceneController" && dst != 0 && with_top(|l| l.root_index == src_idx).unwrap_or(false) {
                with_top(|l| l.scene_controller = dst);
                if src == 0 {
                    return;
                }
            }
            if src != 0 && !label.is_empty() {
                set_outlet(src, &label, dst);
            }
        }
        "NSNibControlConnector" => {
            if src != 0 && !label.is_empty() {
                unsafe { objc::msg_send(src, "setTarget:", &[dst]) };
                unsafe { objc::msg_send(src, "setAction:", &[objc::selector(&label)]) };
            }
        }
        _ => {}
    }
}

fn set_outlet(src: u64, label: &str, dst: u64) {
    let mut setter = String::from("set");
    let mut chars = label.chars();
    if let Some(f) = chars.next() {
        setter.extend(f.to_uppercase());
    }
    setter.push_str(chars.as_str());
    setter.push(':');
    if responds(src, &setter) {
        unsafe { objc::msg_send(src, &setter, &[dst]) };
        return;
    }
    // Direct ivar (label or _label), as the nib loader does for non-property outlets.
    let get_ivar: Option<extern "C" fn(u64, *const i8) -> u64> = objc::resolve("_class_getInstanceVariable").map(|a| unsafe { std::mem::transmute(a) });
    let ivar_off: Option<extern "C" fn(u64) -> i64> = objc::resolve("_ivar_getOffset").map(|a| unsafe { std::mem::transmute(a) });
    if let (Some(g), Some(o)) = (get_ivar, ivar_off) {
        let cls = objc::object_get_class(src);
        for name in [label.to_string(), format!("_{label}")] {
            let c = std::ffi::CString::new(name).unwrap_or_default();
            let iv = g(cls, c.as_ptr());
            if iv != 0 {
                let off = o(iv);
                retain_obj(dst);
                unsafe { *((src as i64 + off) as *mut u64) = dst };
                return;
            }
        }
    }
    if debug() {
        eprintln!("obuntu-mac: AppKit nib: outlet {label} not found on {}", class_name(src));
    }
}

// ---------------------------------------------------------------------------
// NSNib / NSBundle

#[derive(Default)]
struct NibState {
    data: Vec<u8>,
}
unsafe extern "C" fn nib_init_coder(this: u64, _: u64, coder: u64) -> u64 {
    let data = coder_object(coder, "NSNibFileData");
    if data != 0 {
        if let Some(s) = st::<NibState>(this) {
            s.data = bridge::data_bytes(data as _).unwrap_or_default();
        }
    }
    this
}
unsafe extern "C" fn nib_init_named(this: u64, _: u64, name: u64, bundle: u64) -> u64 {
    let Some(dir) = resources_dir(bundle) else { return this };
    if let Some(d) = nib_file(&dir, &text(name)) {
        if let Some(s) = st::<NibState>(this) {
            s.data = d;
        }
    }
    this
}
unsafe extern "C" fn nib_init_data(this: u64, _: u64, data: u64, _bundle: u64) -> u64 {
    if let Some(s) = st::<NibState>(this) {
        s.data = bridge::data_bytes(data as _).unwrap_or_default();
    }
    this
}
unsafe extern "C" fn nib_instantiate(this: u64, _: u64, owner: u64, top: u64) -> u64 {
    let d = st::<NibState>(this).map(|s| s.data.clone()).unwrap_or_default();
    yes(!d.is_empty() && instantiate(&d, owner, top))
}

pub fn nib_data(nib: u64) -> Vec<u8> {
    st_get::<NibState>(nib).map(|s| s.data.clone()).unwrap_or_default()
}

pub fn instantiate_with_ext(data: &[u8], owner: u64, external_objects: u64, top_out: u64) -> bool {
    instantiate_in_storyboard(data, owner, current_storyboard(), &current_storyboard_dir(), external_objects, top_out)
}

/// Inspect the `NSRoot` (`File's Owner`) class name declared in a compiled NIBArchive.
pub fn root_class_of_nib(data: &[u8]) -> Option<String> {
    let ar = parse(data)?;
    let val = |idx: usize, key: &str| -> Option<Val> {
        let &(_, f, n) = ar.objects.get(idx)?;
        (f..f + n)
            .filter_map(|j| ar.values.get(j))
            .find(|(k, _)| ar.keys.get(*k).map(|s| s.as_str()) == Some(key))
            .map(|(_, v)| v.clone())
    };
    let str_at = |idx: usize| -> Option<String> {
        match val(idx, "NS.bytes") {
            Some(Val::Data(b)) => Some(String::from_utf8_lossy(&b).into_owned()),
            _ => None,
        }
    };
    let Some(Val::Obj(data_idx)) = val(0, "IB.objectdata") else { return None };
    let Some(Val::Obj(root_idx)) = val(data_idx as usize, "NSRoot") else { return None };
    if let Some(Val::Obj(ref_idx)) = val(root_idx as usize, "IBClassReference") {
        let cls = match val(ref_idx as usize, "IBClassName") {
            Some(Val::Obj(si)) => str_at(si as usize),
            _ => None,
        };
        let module = match val(ref_idx as usize, "IBModuleName") {
            Some(Val::Obj(si)) => str_at(si as usize),
            _ => None,
        };
        if let Some(c) = cls {
            if let Some(m) = module.filter(|m| !m.is_empty()) {
                return Some(format!("{m}.{c}"));
            }
            if !c.is_empty() {
                return Some(c);
            }
        }
    }
    match val(root_idx as usize, "NSClassName") {
        Some(Val::Obj(si)) => str_at(si as usize),
        _ => None,
    }
}

#[derive(Default)]
struct StoryboardState {
    dir: String,
    entry_point: String,
    id_to_nib: std::collections::HashMap<String, String>,
}

fn find_storyboardc_dir(name: &str, bundle: u64) -> Option<String> {
    let res = resources_dir(bundle)?;
    let base = name.strip_suffix(".storyboardc").unwrap_or(name);
    let direct = format!("{res}/{base}.storyboardc");
    if std::path::Path::new(&direct).is_dir() {
        return Some(direct);
    }
    for lproj in preferred_lprojs() {
        let p = format!("{res}/{lproj}/{base}.storyboardc");
        if std::path::Path::new(&p).is_dir() {
            return Some(p);
        }
    }
    None
}

fn parse_storyboard_plist(dir: &str) -> (String, std::collections::HashMap<String, String>) {
    use crate::frameworks::corefoundation::cf::plist::{parse_bytes, PValue};
    let mut entry = String::new();
    let mut map = std::collections::HashMap::new();
    let Ok(bytes) = std::fs::read(format!("{dir}/Info.plist")) else {
        return (entry, map);
    };
    let Ok(PValue::Dict(pairs)) = parse_bytes(&bytes) else {
        return (entry, map);
    };
    for (k, v) in pairs {
        match (k.as_str(), v) {
            ("NSStoryboardDesignatedEntryPointIdentifier", PValue::String(s)) => entry = s,
            ("NSViewControllerIdentifiersToNibNames", PValue::Dict(entries)) => {
                for (id, nib) in entries {
                    if let PValue::String(ns) = nib {
                        map.insert(id, ns);
                    }
                }
            }
            _ => {}
        }
    }
    (entry, map)
}

unsafe fn sb_instantiate_ident(this: u64, ident: &str) -> u64 {
    let (dir, nib_name) = {
        let Some(s) = st::<StoryboardState>(this) else { return 0 };
        let target_id = if ident.is_empty() { s.entry_point.as_str() } else { ident };
        let nib = s.id_to_nib.get(target_id).cloned().unwrap_or_else(|| target_id.to_string());
        (s.dir.clone(), nib)
    };
    if dir.is_empty() || nib_name.is_empty() {
        return 0;
    }
    let Some(data) = nib_file(&dir, &nib_name) else {
        return 0;
    };
    let mut top_arr: u64 = 0;
    if !instantiate_in_storyboard(&data, 0, this, &dir, 0, (&mut top_arr as *mut u64) as u64) {
        return 0;
    }
    let scene_ctrl = LAST_SCENE_CTRL.with(|c| c.get());
    if scene_ctrl != 0 {
        objc::msg_send(scene_ctrl, "retain", &[]);
        return objc::push_autorelease(scene_ctrl);
    }
    if top_arr == 0 {
        return 0;
    }
    let count = objc::msg_send(top_arr, "count", &[]);
    let wc_cls = class("NSWindowController");
    let vc_cls = class("NSViewController");
    let mut fallback = 0u64;
    for i in 0..count {
        let obj = objc::msg_send(top_arr, "objectAtIndex:", &[i]);
        if obj == 0 { continue; }
        let is_wc = wc_cls != 0 && objc::msg_send(obj, "isKindOfClass:", &[wc_cls]) != 0;
        let is_vc = vc_cls != 0 && objc::msg_send(obj, "isKindOfClass:", &[vc_cls]) != 0;
        if is_wc || is_vc {
            objc::msg_send(obj, "retain", &[]);
            return objc::push_autorelease(obj);
        }
        if fallback == 0 {
            fallback = obj;
        }
    }
    if fallback != 0 {
        objc::msg_send(fallback, "retain", &[]);
        objc::push_autorelease(fallback)
    } else {
        0
    }
}

unsafe extern "C" fn sb_with_name(cls_id: u64, _: u64, name: u64, bundle: u64) -> u64 {
    let n = text(name);
    let Some(dir) = find_storyboardc_dir(&n, bundle) else {
        return 0;
    };
    let (entry_point, id_to_nib) = parse_storyboard_plist(&dir);
    let obj = objc::msg_send(cls_id, "alloc", &[]);
    let obj = objc::msg_send(obj, "init", &[]);
    if let Some(s) = st::<StoryboardState>(obj) {
        s.dir = dir;
        s.entry_point = entry_point;
        s.id_to_nib = id_to_nib;
    }
    objc::push_autorelease(obj)
}
unsafe extern "C" fn sb_init_ctrl(this: u64, _: u64) -> u64 {
    sb_instantiate_ident(this, "")
}
unsafe extern "C" fn sb_init_ctrl_creator(this: u64, _: u64, _creator: u64) -> u64 {
    sb_instantiate_ident(this, "")
}
unsafe extern "C" fn sb_ctrl_with_id(this: u64, _: u64, ident: u64) -> u64 {
    sb_instantiate_ident(this, &text(ident))
}
unsafe extern "C" fn sb_ctrl_with_id_creator(this: u64, _: u64, ident: u64, _creator: u64) -> u64 {
    sb_instantiate_ident(this, &text(ident))
}
unsafe extern "C" fn bundle_load3(this: u64, _: u64, name: u64, owner: u64, top: u64) -> u64 {
    yes(load_from_bundle(&text(name), this, owner, top))
}
unsafe extern "C" fn bundle_load2(_: u64, _: u64, name: u64, owner: u64) -> u64 {
    yes(load_from_bundle(&text(name), 0, owner, 0))
}
unsafe extern "C" fn bundle_load_file(_: u64, _: u64, path: u64, _table: u64, _zone: u64) -> u64 {
    match std::fs::read(text(path)) {
        Ok(d) => yes(instantiate(&d, 0, 0)),
        Err(_) => 0,
    }
}
unsafe extern "C" fn bundle_image_path(this: u64, _: u64, name: u64) -> u64 {
    let Some(dir) = resources_dir(this) else { return 0 };
    let n = text(name);
    for ext in ["", ".png", ".icns", ".tiff", ".pdf", ".jpg"] {
        let p = format!("{dir}/{n}{ext}");
        if std::path::Path::new(&p).is_file() {
            return ns(&p);
        }
    }
    0
}
unsafe extern "C" fn bundle_image(this: u64, s: u64, name: u64) -> u64 {
    let p = unsafe { bundle_image_path(this, s, name) };
    if p == 0 {
        return 0;
    }
    let img = unsafe { objc::msg_send(class("NSImage"), "alloc", &[]) };
    let img = unsafe { objc::msg_send(img, "initWithContentsOfFile:", &[p]) };
    objc::push_autorelease(img)
}

#[cfg(test)]
pub fn parse_ok(d: &[u8]) -> Option<(usize, Vec<String>)> {
    parse(d).map(|a| (a.objects.len(), a.classes))
}
