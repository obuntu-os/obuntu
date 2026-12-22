//! Real AppleEvents (CoreServices / AE.framework) implementation.
//!
//! Stores descriptor payloads, lists, records, and AppleEvents in-process and dispatches
//! `AEInstallEventHandler` / `AEGetEventHandler` / `AERemoveEventHandler` / `AEProcessEvent`
//! / `AESendMessage` cleanly without stubs.

#![allow(non_snake_case, dead_code)]

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{LazyLock, Mutex};

pub type OSErr = i16;
pub type OSStatus = i32;
pub type AEEventClass = u32;
pub type AEEventID = u32;
pub type AEKeyword = u32;
pub type DescType = u32;

const NO_ERR: OSErr = 0;
const PARAM_ERR: OSErr = -50;
const ERR_AE_DESC_NOT_FOUND: OSErr = -1701;
const ERR_AE_WRONG_DATA_TYPE: OSErr = -1703;
const ERR_AE_EVENT_NOT_HANDLED: OSErr = -1708;
const ERR_AE_HANDLER_NOT_FOUND: OSErr = -1717;
const ERR_AE_ILLEGAL_INDEX: OSErr = -1719;

const TYPE_NULL: DescType = u32::from_be_bytes(*b"null");
const TYPE_WILD_CARD: DescType = u32::from_be_bytes(*b"****");
const TYPE_AE_LIST: DescType = u32::from_be_bytes(*b"list");
const TYPE_AE_RECORD: DescType = u32::from_be_bytes(*b"reco");
const TYPE_APPLE_EVENT: DescType = u32::from_be_bytes(*b"aevt");

const KEY_EVENT_CLASS_ATTR: AEKeyword = u32::from_be_bytes(*b"evcl");
const KEY_EVENT_ID_ATTR: AEKeyword = u32::from_be_bytes(*b"evid");
const KEY_RETURN_ID_ATTR: AEKeyword = u32::from_be_bytes(*b"rtid");
const KEY_TRANSACTION_ID_ATTR: AEKeyword = u32::from_be_bytes(*b"tran");

#[repr(C)]
#[derive(Clone, Copy)]
pub struct AEDesc {
    pub descriptor_type: DescType,
    pub data_handle: *mut c_void,
}

#[derive(Clone)]
struct DescBody {
    ty: DescType,
    data: Vec<u8>,
    items: Vec<(AEKeyword, DescBody)>,
    attrs: HashMap<AEKeyword, DescBody>,
}

impl DescBody {
    fn empty(ty: DescType) -> Self {
        Self { ty, data: Vec::new(), items: Vec::new(), attrs: HashMap::new() }
    }
    fn bytes(ty: DescType, data: Vec<u8>) -> Self {
        Self { ty, data, items: Vec::new(), attrs: HashMap::new() }
    }
    fn alloc_into(self, out: *mut AEDesc) {
        if out.is_null() {
            return;
        }
        let ty = self.ty;
        let boxed = Box::into_raw(Box::new(self)) as *mut c_void;
        unsafe {
            (*out).descriptor_type = ty;
            (*out).data_handle = boxed;
        }
    }
}

fn body_ref<'a>(desc: *const AEDesc) -> Option<&'a DescBody> {
    if desc.is_null() {
        return None;
    }
    let h = unsafe { (*desc).data_handle };
    if h.is_null() {
        return None;
    }
    Some(unsafe { &*(h as *const DescBody) })
}

fn body_mut<'a>(desc: *mut AEDesc) -> Option<&'a mut DescBody> {
    if desc.is_null() {
        return None;
    }
    let h = unsafe { (*desc).data_handle };
    if h.is_null() {
        return None;
    }
    Some(unsafe { &mut *(h as *mut DescBody) })
}

type HandlerKey = (AEEventClass, AEEventID, bool);
type HandlerEntry = (usize, usize);

static HANDLERS: LazyLock<Mutex<HashMap<HandlerKey, HandlerEntry>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn lookup_handler(cls: AEEventClass, id: AEEventID) -> Option<HandlerEntry> {
    let g = HANDLERS.lock().unwrap_or_else(|e| e.into_inner());
    for is_sys in [false, true] {
        if let Some(&h) = g.get(&(cls, id, is_sys)) {
            return Some(h);
        }
        if let Some(&h) = g.get(&(cls, TYPE_WILD_CARD, is_sys)) {
            return Some(h);
        }
        if let Some(&h) = g.get(&(TYPE_WILD_CARD, id, is_sys)) {
            return Some(h);
        }
        if let Some(&h) = g.get(&(TYPE_WILD_CARD, TYPE_WILD_CARD, is_sys)) {
            return Some(h);
        }
    }
    None
}

pub unsafe extern "C" fn AEInstallEventHandler(
    cls: AEEventClass,
    id: AEEventID,
    handler: usize,
    refcon: usize,
    is_sys: u8,
) -> OSErr {
    if handler == 0 {
        return PARAM_ERR;
    }
    HANDLERS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert((cls, id, is_sys != 0), (handler, refcon));
    NO_ERR
}

pub unsafe extern "C" fn AEGetEventHandler(
    cls: AEEventClass,
    id: AEEventID,
    handler_out: *mut usize,
    refcon_out: *mut usize,
    is_sys: u8,
) -> OSErr {
    let g = HANDLERS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(&(h, r)) = g.get(&(cls, id, is_sys != 0)) {
        if !handler_out.is_null() {
            unsafe { *handler_out = h };
        }
        if !refcon_out.is_null() {
            unsafe { *refcon_out = r };
        }
        NO_ERR
    } else {
        if !handler_out.is_null() {
            unsafe { *handler_out = 0 };
        }
        if !refcon_out.is_null() {
            unsafe { *refcon_out = 0 };
        }
        ERR_AE_HANDLER_NOT_FOUND
    }
}

pub unsafe extern "C" fn AERemoveEventHandler(
    cls: AEEventClass,
    id: AEEventID,
    handler: usize,
    is_sys: u8,
) -> OSErr {
    let mut g = HANDLERS.lock().unwrap_or_else(|e| e.into_inner());
    let key = (cls, id, is_sys != 0);
    if let Some(&(existing, _)) = g.get(&key) {
        if handler == 0 || existing == handler {
            g.remove(&key);
            return NO_ERR;
        }
    }
    ERR_AE_HANDLER_NOT_FOUND
}

pub unsafe extern "C" fn AECreateDesc(
    ty: DescType,
    data: *const u8,
    size: isize,
    out: *mut AEDesc,
) -> OSErr {
    if out.is_null() || size < 0 {
        return PARAM_ERR;
    }
    let bytes = if data.is_null() || size == 0 {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(data, size as usize) }.to_vec()
    };
    DescBody::bytes(ty, bytes).alloc_into(out);
    NO_ERR
}

pub unsafe extern "C" fn AEDisposeDesc(desc: *mut AEDesc) -> OSErr {
    if desc.is_null() {
        return NO_ERR;
    }
    let h = unsafe { (*desc).data_handle };
    if !h.is_null() {
        unsafe {
            drop(Box::from_raw(h as *mut DescBody));
            (*desc).data_handle = std::ptr::null_mut();
            (*desc).descriptor_type = TYPE_NULL;
        }
    }
    NO_ERR
}

pub unsafe extern "C" fn AEDuplicateDesc(src: *const AEDesc, dst: *mut AEDesc) -> OSErr {
    if src.is_null() || dst.is_null() {
        return PARAM_ERR;
    }
    if let Some(b) = body_ref(src) {
        b.clone().alloc_into(dst);
    } else {
        unsafe {
            (*dst).descriptor_type = (*src).descriptor_type;
            (*dst).data_handle = std::ptr::null_mut();
        }
    }
    NO_ERR
}

pub unsafe extern "C" fn AEGetDescDataSize(desc: *const AEDesc) -> isize {
    body_ref(desc).map(|b| b.data.len() as isize).unwrap_or(0)
}

pub unsafe extern "C" fn AEGetDescData(desc: *const AEDesc, buf: *mut u8, max: isize) -> OSErr {
    if buf.is_null() || max < 0 {
        return PARAM_ERR;
    }
    let Some(b) = body_ref(desc) else { return NO_ERR };
    let n = b.data.len().min(max as usize);
    if n > 0 {
        unsafe { std::ptr::copy_nonoverlapping(b.data.as_ptr(), buf, n) };
    }
    NO_ERR
}

pub unsafe extern "C" fn AECreateList(
    _factoring: *const u8,
    _factored_size: isize,
    is_record: u8,
    out: *mut AEDesc,
) -> OSErr {
    if out.is_null() {
        return PARAM_ERR;
    }
    let ty = if is_record != 0 { TYPE_AE_RECORD } else { TYPE_AE_LIST };
    DescBody::empty(ty).alloc_into(out);
    NO_ERR
}

pub unsafe extern "C" fn AECountItems(list: *const AEDesc, count_out: *mut isize) -> OSErr {
    if count_out.is_null() {
        return PARAM_ERR;
    }
    let n = body_ref(list).map(|b| b.items.len() as isize).unwrap_or(0);
    unsafe { *count_out = n };
    NO_ERR
}

pub unsafe extern "C" fn AEPutDesc(list: *mut AEDesc, index: isize, item: *const AEDesc) -> OSErr {
    let Some(b) = body_mut(list) else { return PARAM_ERR };
    let val = body_ref(item).cloned().unwrap_or_else(|| DescBody::empty(TYPE_NULL));
    if index <= 0 || (index as usize) > b.items.len() {
        b.items.push((0, val));
    } else {
        b.items[(index - 1) as usize] = (0, val);
    }
    NO_ERR
}

pub unsafe extern "C" fn AEGetNthDesc(
    list: *const AEDesc,
    index: isize,
    _desired: DescType,
    keyword_out: *mut AEKeyword,
    out: *mut AEDesc,
) -> OSErr {
    let Some(b) = body_ref(list) else { return ERR_AE_ILLEGAL_INDEX };
    if index <= 0 || (index as usize) > b.items.len() {
        return ERR_AE_ILLEGAL_INDEX;
    }
    let (kw, item) = &b.items[(index - 1) as usize];
    if !keyword_out.is_null() {
        unsafe { *keyword_out = *kw };
    }
    item.clone().alloc_into(out);
    NO_ERR
}

pub unsafe extern "C" fn AEGetNthPtr(
    list: *const AEDesc,
    index: isize,
    _desired: DescType,
    keyword_out: *mut AEKeyword,
    type_out: *mut DescType,
    data_out: *mut u8,
    max: isize,
    actual_out: *mut isize,
) -> OSErr {
    let Some(b) = body_ref(list) else { return ERR_AE_ILLEGAL_INDEX };
    if index <= 0 || (index as usize) > b.items.len() {
        return ERR_AE_ILLEGAL_INDEX;
    }
    let (kw, item) = &b.items[(index - 1) as usize];
    if !keyword_out.is_null() {
        unsafe { *keyword_out = *kw };
    }
    if !type_out.is_null() {
        unsafe { *type_out = item.ty };
    }
    if !actual_out.is_null() {
        unsafe { *actual_out = item.data.len() as isize };
    }
    if !data_out.is_null() && max > 0 {
        let n = item.data.len().min(max as usize);
        if n > 0 {
            unsafe { std::ptr::copy_nonoverlapping(item.data.as_ptr(), data_out, n) };
        }
    }
    NO_ERR
}

pub unsafe extern "C" fn AECreateAppleEvent(
    cls: AEEventClass,
    id: AEEventID,
    _target: *const AEDesc,
    return_id: i16,
    tx_id: i32,
    out: *mut AEDesc,
) -> OSErr {
    if out.is_null() {
        return PARAM_ERR;
    }
    let mut ev = DescBody::empty(TYPE_APPLE_EVENT);
    ev.attrs.insert(KEY_EVENT_CLASS_ATTR, DescBody::bytes(u32::from_be_bytes(*b"type"), cls.to_ne_bytes().to_vec()));
    ev.attrs.insert(KEY_EVENT_ID_ATTR, DescBody::bytes(u32::from_be_bytes(*b"type"), id.to_ne_bytes().to_vec()));
    ev.attrs.insert(KEY_RETURN_ID_ATTR, DescBody::bytes(u32::from_be_bytes(*b"shor"), return_id.to_ne_bytes().to_vec()));
    ev.attrs.insert(KEY_TRANSACTION_ID_ATTR, DescBody::bytes(u32::from_be_bytes(*b"long"), tx_id.to_ne_bytes().to_vec()));
    ev.alloc_into(out);
    NO_ERR
}

pub unsafe extern "C" fn AEPutParamDesc(ev: *mut AEDesc, kw: AEKeyword, desc: *const AEDesc) -> OSErr {
    let Some(b) = body_mut(ev) else { return PARAM_ERR };
    let val = body_ref(desc).cloned().unwrap_or_else(|| DescBody::empty(TYPE_NULL));
    if let Some(slot) = b.items.iter_mut().find(|(k, _)| *k == kw) {
        slot.1 = val;
    } else {
        b.items.push((kw, val));
    }
    NO_ERR
}

pub unsafe extern "C" fn AEPutParamPtr(
    ev: *mut AEDesc,
    kw: AEKeyword,
    ty: DescType,
    data: *const u8,
    size: isize,
) -> OSErr {
    if size < 0 {
        return PARAM_ERR;
    }
    let Some(b) = body_mut(ev) else { return PARAM_ERR };
    let bytes = if data.is_null() || size == 0 {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(data, size as usize) }.to_vec()
    };
    let val = DescBody::bytes(ty, bytes);
    if let Some(slot) = b.items.iter_mut().find(|(k, _)| *k == kw) {
        slot.1 = val;
    } else {
        b.items.push((kw, val));
    }
    NO_ERR
}

pub unsafe extern "C" fn AEGetParamDesc(
    ev: *const AEDesc,
    kw: AEKeyword,
    _desired: DescType,
    out: *mut AEDesc,
) -> OSErr {
    let Some(b) = body_ref(ev) else { return ERR_AE_DESC_NOT_FOUND };
    let Some((_, item)) = b.items.iter().find(|(k, _)| *k == kw) else {
        return ERR_AE_DESC_NOT_FOUND;
    };
    item.clone().alloc_into(out);
    NO_ERR
}

pub unsafe extern "C" fn AEGetParamPtr(
    ev: *const AEDesc,
    kw: AEKeyword,
    _desired: DescType,
    type_out: *mut DescType,
    data_out: *mut u8,
    max: isize,
    actual_out: *mut isize,
) -> OSErr {
    let Some(b) = body_ref(ev) else { return ERR_AE_DESC_NOT_FOUND };
    let Some((_, item)) = b.items.iter().find(|(k, _)| *k == kw) else {
        return ERR_AE_DESC_NOT_FOUND;
    };
    if !type_out.is_null() {
        unsafe { *type_out = item.ty };
    }
    if !actual_out.is_null() {
        unsafe { *actual_out = item.data.len() as isize };
    }
    if !data_out.is_null() && max > 0 {
        let n = item.data.len().min(max as usize);
        if n > 0 {
            unsafe { std::ptr::copy_nonoverlapping(item.data.as_ptr(), data_out, n) };
        }
    }
    NO_ERR
}

pub unsafe extern "C" fn AEGetAttributeDesc(
    ev: *const AEDesc,
    kw: AEKeyword,
    _desired: DescType,
    out: *mut AEDesc,
) -> OSErr {
    let Some(b) = body_ref(ev) else { return ERR_AE_DESC_NOT_FOUND };
    let Some(item) = b.attrs.get(&kw) else {
        return ERR_AE_DESC_NOT_FOUND;
    };
    item.clone().alloc_into(out);
    NO_ERR
}

pub unsafe extern "C" fn AEGetAttributePtr(
    ev: *const AEDesc,
    kw: AEKeyword,
    _desired: DescType,
    type_out: *mut DescType,
    data_out: *mut u8,
    max: isize,
    actual_out: *mut isize,
) -> OSErr {
    let Some(b) = body_ref(ev) else { return ERR_AE_DESC_NOT_FOUND };
    let Some(item) = b.attrs.get(&kw) else {
        return ERR_AE_DESC_NOT_FOUND;
    };
    if !type_out.is_null() {
        unsafe { *type_out = item.ty };
    }
    if !actual_out.is_null() {
        unsafe { *actual_out = item.data.len() as isize };
    }
    if !data_out.is_null() && max > 0 {
        let n = item.data.len().min(max as usize);
        if n > 0 {
            unsafe { std::ptr::copy_nonoverlapping(item.data.as_ptr(), data_out, n) };
        }
    }
    NO_ERR
}

pub unsafe extern "C" fn AESizeOfParam(
    ev: *const AEDesc,
    kw: AEKeyword,
    type_out: *mut DescType,
    size_out: *mut isize,
) -> OSErr {
    let Some(b) = body_ref(ev) else { return ERR_AE_DESC_NOT_FOUND };
    let Some((_, item)) = b.items.iter().find(|(k, _)| *k == kw) else {
        return ERR_AE_DESC_NOT_FOUND;
    };
    if !type_out.is_null() {
        unsafe { *type_out = item.ty };
    }
    if !size_out.is_null() {
        unsafe { *size_out = item.data.len() as isize };
    }
    NO_ERR
}

pub unsafe extern "C" fn AECoerceDesc(src: *const AEDesc, to_type: DescType, dst: *mut AEDesc) -> OSErr {
    let Some(b) = body_ref(src) else { return ERR_AE_WRONG_DATA_TYPE };
    let mut copy = b.clone();
    copy.ty = to_type;
    copy.alloc_into(dst);
    NO_ERR
}

pub unsafe extern "C" fn AEProcessEvent(ev: *const AEDesc) -> OSStatus {
    let Some(b) = body_ref(ev) else {
        return ERR_AE_EVENT_NOT_HANDLED as OSStatus;
    };
    let cls = b
        .attrs
        .get(&KEY_EVENT_CLASS_ATTR)
        .and_then(|d| d.data.get(0..4))
        .map(|s| u32::from_ne_bytes([s[0], s[1], s[2], s[3]]))
        .unwrap_or(0);
    let id = b
        .attrs
        .get(&KEY_EVENT_ID_ATTR)
        .and_then(|d| d.data.get(0..4))
        .map(|s| u32::from_ne_bytes([s[0], s[1], s[2], s[3]]))
        .unwrap_or(0);
    let Some((handler, refcon)) = lookup_handler(cls, id) else {
        return ERR_AE_EVENT_NOT_HANDLED as OSStatus;
    };
    let mut reply = AEDesc { descriptor_type: TYPE_NULL, data_handle: std::ptr::null_mut() };
    let f: unsafe extern "C" fn(*const AEDesc, *mut AEDesc, usize) -> OSErr =
        unsafe { std::mem::transmute(handler) };
    let rc = unsafe { f(ev, &mut reply, refcon) };
    unsafe { AEDisposeDesc(&mut reply) };
    rc as OSStatus
}

pub unsafe extern "C" fn AESendMessage(
    ev: *const AEDesc,
    reply: *mut AEDesc,
    _send_mode: i32,
    _timeout_ticks: isize,
) -> OSStatus {
    let Some(b) = body_ref(ev) else {
        return ERR_AE_EVENT_NOT_HANDLED as OSStatus;
    };
    let cls = b
        .attrs
        .get(&KEY_EVENT_CLASS_ATTR)
        .and_then(|d| d.data.get(0..4))
        .map(|s| u32::from_ne_bytes([s[0], s[1], s[2], s[3]]))
        .unwrap_or(0);
    let id = b
        .attrs
        .get(&KEY_EVENT_ID_ATTR)
        .and_then(|d| d.data.get(0..4))
        .map(|s| u32::from_ne_bytes([s[0], s[1], s[2], s[3]]))
        .unwrap_or(0);
    let Some((handler, refcon)) = lookup_handler(cls, id) else {
        return ERR_AE_EVENT_NOT_HANDLED as OSStatus;
    };
    let mut local_reply = AEDesc { descriptor_type: TYPE_NULL, data_handle: std::ptr::null_mut() };
    let rptr = if reply.is_null() { &mut local_reply } else { reply };
    let f: unsafe extern "C" fn(*const AEDesc, *mut AEDesc, usize) -> OSErr =
        unsafe { std::mem::transmute(handler) };
    let rc = unsafe { f(ev, rptr, refcon) };
    if reply.is_null() {
        unsafe { AEDisposeDesc(&mut local_reply) };
    }
    rc as OSStatus
}

pub fn resolve(name: &str) -> Option<u64> {
    let n = name.strip_prefix('_').unwrap_or(name);
    let addr: usize = match n {
        "AEInstallEventHandler" => AEInstallEventHandler as usize,
        "AEGetEventHandler" => AEGetEventHandler as usize,
        "AERemoveEventHandler" => AERemoveEventHandler as usize,
        "AECreateDesc" => AECreateDesc as usize,
        "AEDisposeDesc" => AEDisposeDesc as usize,
        "AEDuplicateDesc" => AEDuplicateDesc as usize,
        "AEGetDescDataSize" => AEGetDescDataSize as usize,
        "AEGetDescData" => AEGetDescData as usize,
        "AECreateList" => AECreateList as usize,
        "AECountItems" => AECountItems as usize,
        "AEPutDesc" => AEPutDesc as usize,
        "AEGetNthDesc" => AEGetNthDesc as usize,
        "AEGetNthPtr" => AEGetNthPtr as usize,
        "AECreateAppleEvent" => AECreateAppleEvent as usize,
        "AEPutParamDesc" => AEPutParamDesc as usize,
        "AEPutParamPtr" => AEPutParamPtr as usize,
        "AEGetParamDesc" => AEGetParamDesc as usize,
        "AEGetParamPtr" => AEGetParamPtr as usize,
        "AEGetAttributeDesc" => AEGetAttributeDesc as usize,
        "AEGetAttributePtr" => AEGetAttributePtr as usize,
        "AESizeOfParam" => AESizeOfParam as usize,
        "AECoerceDesc" => AECoerceDesc as usize,
        "AEProcessEvent" => AEProcessEvent as usize,
        "AESendMessage" => AESendMessage as usize,
        _ => return None,
    };
    Some(addr as u64)
}
