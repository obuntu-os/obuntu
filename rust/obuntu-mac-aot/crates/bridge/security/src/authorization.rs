//! Authorization Services: the rights apps define, and whether they are granted.
//!
//! Definitions an app registers are kept per user and read back. A right is granted when its
//! rule allows it outright. A rule that needs the user to authenticate is refused, since
//! there is no macOS authentication agent here; nothing is ever run with more privilege.

use crate::cf::{self, parse_plist, CFRef};
use crate::status;
use std::ffi::{c_char, c_void, CStr};
use std::fmt::Write;
use std::path::PathBuf;

const DENIED: i32 = -60005;
const INTERACTION_NOT_ALLOWED: i32 = -60007;
const INVALID_SET: i32 = -60001;
const INVALID_REFERENCE: i32 = -60002;
const INTERNAL: i32 = -60008;

/// `kAuthorizationFlagPartialRights`.
const PARTIAL_RIGHTS: u32 = 1 << 2;

#[repr(C)]
pub struct Item {
    name: *const c_char,
    value_length: usize,
    value: *mut c_void,
    flags: u32,
}

/// `AuthorizationItemSet`.
#[repr(C)]
pub struct ItemSet {
    count: u32,
    items: *mut Item,
}

extern "C" {
    fn malloc(size: usize) -> *mut c_void;
    fn free(ptr: *mut c_void);
    fn strdup(s: *const c_char) -> *mut c_char;
}

/// An `AuthorizationRef`.
struct Session {
    tag: u64,
}
const SESSION_TAG: u64 = 0x6f62_7561_7574_6831;

fn is_session(reference: *const c_void) -> bool {
    !reference.is_null() && unsafe { (*(reference as *const Session)).tag } == SESSION_TAG
}

fn directory() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|p| p.is_absolute());
    let base = base.or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/share")))?;
    Some(base.join("obuntu-mac-aot/rights"))
}

/// The file holding a right's definition; names that would leave the directory are refused.
fn file_of(name: *const c_char) -> Option<PathBuf> {
    if name.is_null() {
        return None;
    }
    let name = unsafe { CStr::from_ptr(name) }.to_str().ok()?;
    if name.is_empty() || name.starts_with('.') || name.contains('/') {
        return None;
    }
    Some(directory()?.join(format!("{name}.plist")))
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// A definition as XML property list elements.
fn write_value(value: CFRef, out: &mut String, depth: usize) -> Option<()> {
    if depth > 16 {
        return None;
    }
    if value == cf::boolean(true) {
        out.push_str("<true/>");
    } else if value == cf::boolean(false) {
        out.push_str("<false/>");
    } else if let Some(s) = cf::read_string(value) {
        let _ = write!(out, "<string>{}</string>", escape(&s));
    } else if let Some(n) = cf::read_number(value) {
        let _ = write!(out, "<integer>{n}</integer>");
    } else if let Some(items) = cf::read_array(value) {
        out.push_str("<array>");
        for item in items {
            write_value(item, out, depth + 1)?;
        }
        out.push_str("</array>");
    } else {
        out.push_str("<dict>");
        for (key, item) in cf::read_dict(value)? {
            let _ = write!(out, "<key>{}</key>", escape(&key));
            write_value(item, out, depth + 1)?;
        }
        out.push_str("</dict>");
    }
    Some(())
}

fn definition(name: *const c_char) -> Option<CFRef> {
    let data = std::fs::read(file_of(name)?).ok()?;
    Some(cf::plist(&parse_plist(&data)?))
}

/// Whether the right's definition allows it without authentication.
fn allowed(name: *const c_char) -> Result<(), i32> {
    let definition = definition(name).ok_or(DENIED)?;
    // A definition is a rule name, or a dictionary whose `rule` or `class` says what it is.
    let rule = cf::read_string(definition)
        .or_else(|| cf::read_string(cf::get(definition, "class")))
        .or_else(|| cf::read_string(cf::get(definition, "rule")))
        .or_else(|| cf::read_array(cf::get(definition, "rule")).and_then(|r| cf::read_string(*r.first()?)));
    cf::release(definition);
    match rule.as_deref() {
        Some("allow") => Ok(()),
        Some("deny") | None => Err(DENIED),
        Some(_) => Err(INTERACTION_NOT_ALLOWED),
    }
}

/// Checks the requested rights and returns the granted ones.
fn evaluate(rights: *const ItemSet, flags: u32, granted: *mut *mut ItemSet) -> i32 {
    let requested: &[Item] = match unsafe { rights.as_ref() } {
        Some(set) if !set.items.is_null() => unsafe { std::slice::from_raw_parts(set.items, set.count as usize) },
        _ => &[],
    };
    let mut names = Vec::new();
    for item in requested {
        match allowed(item.name) {
            Ok(()) => names.push(item.name),
            Err(_) if flags & PARTIAL_RIGHTS != 0 => {}
            Err(status) => return status,
        }
    }
    if granted.is_null() {
        return status::SUCCESS;
    }
    unsafe {
        let set = malloc(std::mem::size_of::<ItemSet>()) as *mut ItemSet;
        let items = malloc(std::mem::size_of::<Item>() * names.len().max(1)) as *mut Item;
        if set.is_null() || items.is_null() {
            free(set as *mut c_void);
            free(items as *mut c_void);
            return INTERNAL;
        }
        for (i, &name) in names.iter().enumerate() {
            items.add(i).write(Item { name: strdup(name), value_length: 0, value: std::ptr::null_mut(), flags: 0 });
        }
        set.write(ItemSet { count: names.len() as u32, items });
        *granted = set;
    }
    status::SUCCESS
}

pub extern "C" fn authorization_create(rights: *const ItemSet, _environment: *const ItemSet, flags: u32, out: *mut *mut c_void) -> i32 {
    let status = evaluate(rights, flags, std::ptr::null_mut());
    if status != status::SUCCESS {
        if !out.is_null() {
            unsafe { *out = std::ptr::null_mut() };
        }
        return status;
    }
    if !out.is_null() {
        unsafe { *out = Box::into_raw(Box::new(Session { tag: SESSION_TAG })) as *mut c_void };
    }
    status::SUCCESS
}

pub extern "C" fn authorization_free(reference: *mut c_void, _flags: u32) -> i32 {
    if !is_session(reference) {
        return INVALID_REFERENCE;
    }
    unsafe {
        (*(reference as *mut Session)).tag = 0;
        drop(Box::from_raw(reference as *mut Session));
    }
    status::SUCCESS
}

pub extern "C" fn authorization_copy_rights(
    reference: *const c_void,
    rights: *const ItemSet,
    _environment: *const ItemSet,
    flags: u32,
    granted: *mut *mut ItemSet,
) -> i32 {
    if !granted.is_null() {
        unsafe { *granted = std::ptr::null_mut() };
    }
    if !is_session(reference) {
        return INVALID_REFERENCE;
    }
    evaluate(rights, flags, granted)
}

pub extern "C" fn authorization_free_item_set(set: *mut ItemSet) -> i32 {
    let Some(list) = (unsafe { set.as_ref() }) else { return INVALID_SET };
    unsafe {
        for i in 0..list.count as usize {
            let item = &*list.items.add(i);
            free(item.name as *mut c_void);
            free(item.value);
        }
        free(list.items as *mut c_void);
        free(set as *mut c_void);
    }
    status::SUCCESS
}

pub extern "C" fn authorization_right_get(name: *const c_char, out: *mut CFRef) -> i32 {
    if file_of(name).is_none() {
        return INVALID_SET;
    }
    match definition(name) {
        Some(value) => {
            cf::give(out, value);
            status::SUCCESS
        }
        None => {
            if !out.is_null() {
                unsafe { *out = std::ptr::null() };
            }
            DENIED
        }
    }
}

pub extern "C-unwind" fn authorization_right_set(
    reference: *const c_void,
    name: *const c_char,
    value: CFRef,
    _description: CFRef,
    _bundle: CFRef,
    _table: CFRef,
) -> i32 {
    if !is_session(reference) {
        return INVALID_REFERENCE;
    }
    let Some(file) = file_of(name) else { return INVALID_SET };
    let mut body = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\">");
    if write_value(value, &mut body, 0).is_none() {
        return INVALID_SET;
    }
    body.push_str("</plist>\n");
    let saved = file.parent().map(std::fs::create_dir_all).is_some_and(|r| r.is_ok()) && std::fs::write(&file, body).is_ok();
    if saved { status::SUCCESS } else { INTERNAL }
}

pub extern "C-unwind" fn authorization_right_remove(reference: *const c_void, name: *const c_char) -> i32 {
    if !is_session(reference) {
        return INVALID_REFERENCE;
    }
    match file_of(name).map(std::fs::remove_file) {
        Some(Ok(())) => status::SUCCESS,
        Some(Err(_)) => DENIED,
        None => INVALID_SET,
    }
}
