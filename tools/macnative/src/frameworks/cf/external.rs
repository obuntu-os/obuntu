//! CF types owned by other frameworks (Security, IOSurface).
//!
//! The type id lives in the normal header so `CFGetTypeID` matches `SecKeyGetTypeID`.
//! A vtable after the header frees and describes the object. Type ids start at
//! [`super::TYPE_EXT_BASE`].

use super::{alloc_obj, header, CFTypeRef};

pub const TID_SEC_KEYCHAIN: u16 = 22;
pub const TID_SEC_ITEM: u16 = 23;
pub const TID_SEC_KEY: u16 = 24;
pub const TID_SEC_CERT: u16 = 25;
pub const TID_SEC_TRUST: u16 = 26;
pub const TID_SEC_POLICY: u16 = 27;
pub const TID_SEC_CODE: u16 = 28;
pub const TID_SEC_STATIC: u16 = 29;
pub const TID_SEC_REQ: u16 = 30;
pub const TID_SEC_TASK: u16 = 31;
pub const TID_SEC_IDENTITY: u16 = 32;
pub const TID_SEC_ACCESS: u16 = 33;
pub const TID_IOSURFACE: u16 = 34;
pub const TID_HID: u16 = 35;
pub const TID_IO_NOTE: u16 = 36;

pub struct VTable {
    pub drop_fn: unsafe fn(CFTypeRef),
    pub describe: fn(CFTypeRef) -> String,
}

#[repr(C)]
pub struct ExtObj<T> {
    pub hdr: super::Header,
    pub vt: &'static VTable,
    pub value: T,
}

pub fn alloc<T>(tid: u16, vt: &'static VTable, value: T) -> CFTypeRef {
    alloc_obj(ExtObj { hdr: header(tid, false, false), vt, value }) as CFTypeRef
}

pub fn alloc_immortal<T>(tid: u16, vt: &'static VTable, value: T) -> CFTypeRef {
    alloc_obj(ExtObj { hdr: header(tid, true, false), vt, value }) as CFTypeRef
}

pub fn borrow<T>(p: CFTypeRef, tid: u16) -> Option<&'static T> {
    if p.is_null() || super::type_id(p) != tid as usize {
        return None;
    }
    Some(unsafe { &(*(p as *const ExtObj<T>)).value })
}

pub(super) fn destroy(p: CFTypeRef) {
    let vt = unsafe { (*(p as *const ExtObj<()>)).vt };
    unsafe { (vt.drop_fn)(p) };
}

pub(super) fn describe(p: CFTypeRef) -> String {
    let vt = unsafe { (*(p as *const ExtObj<()>)).vt };
    (vt.describe)(p)
}
