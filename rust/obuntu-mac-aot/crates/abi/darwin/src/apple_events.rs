//! Carbon / CoreServices Apple Events C API (`AEInstallEventHandler`, `AEGetEventHandler`,
//! `AERemoveEventHandler`, `AEDesc` storage, and UPP helpers).

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};

pub const NO_ERR: i16 = 0;
pub const PARAM_ERR: i16 = -50;
pub const ERR_AE_DESC_NOT_FOUND: i16 = -1701;
pub const ERR_AE_EVENT_NOT_HANDLED: i16 = -1708;
pub const ERR_AE_HANDLER_NOT_FOUND: i16 = -1717;

/// Exact 64-bit macOS `AEDesc` (`<AEDataModel.h>`, 16 bytes).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct AeDesc {
    pub descriptor_type: u32,
    pub _pad: u32,
    pub data_handle: *mut c_void,
}

const _: () = assert!(std::mem::size_of::<AeDesc>() == 16);

fn handlers() -> &'static Mutex<HashMap<(u32, u32, bool), (usize, usize)>> {
    static M: OnceLock<Mutex<HashMap<(u32, u32, bool), (usize, usize)>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn desc_allocs() -> &'static Mutex<HashSet<usize>> {
    static S: OnceLock<Mutex<HashSet<usize>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashSet::new()))
}

struct AeStorage {
    bytes: Vec<u8>,
    event_class: u32,
    event_id: u32,
    params: HashMap<u32, (u32, Vec<u8>)>,
    list_items: Vec<(u32, Vec<u8>)>,
}

pub extern "C" fn ae_install_event_handler(
    event_class: u32,
    event_id: u32,
    handler: *const c_void,
    handler_refcon: usize,
    is_sys_handler: u8,
) -> i16 {
    if handler.is_null() {
        return PARAM_ERR;
    }
    let key = (event_class, event_id, is_sys_handler != 0);
    handlers()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(key, (handler as usize, handler_refcon));
    NO_ERR
}

pub extern "C" fn ae_get_event_handler(
    event_class: u32,
    event_id: u32,
    handler_out: *mut *const c_void,
    refcon_out: *mut usize,
    is_sys_handler: u8,
) -> i16 {
    let key = (event_class, event_id, is_sys_handler != 0);
    let found = handlers()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
        .copied();
    if let Some((h, rc)) = found {
        if !handler_out.is_null() {
            unsafe { *handler_out = h as *const c_void; }
        }
        if !refcon_out.is_null() {
            unsafe { *refcon_out = rc; }
        }
        NO_ERR
    } else {
        if !handler_out.is_null() {
            unsafe { *handler_out = std::ptr::null(); }
        }
        if !refcon_out.is_null() {
            unsafe { *refcon_out = 0; }
        }
        ERR_AE_HANDLER_NOT_FOUND
    }
}

pub extern "C" fn ae_remove_event_handler(
    event_class: u32,
    event_id: u32,
    handler: *const c_void,
    is_sys_handler: u8,
) -> i16 {
    let key = (event_class, event_id, is_sys_handler != 0);
    let mut map = handlers().lock().unwrap_or_else(|e| e.into_inner());
    match map.get(&key).copied() {
        Some((existing, _)) if handler.is_null() || existing == handler as usize => {
            map.remove(&key);
            NO_ERR
        }
        _ => ERR_AE_HANDLER_NOT_FOUND,
    }
}

pub extern "C" fn ae_create_desc(
    type_code: u32,
    data_ptr: *const c_void,
    data_size: isize,
    result: *mut AeDesc,
) -> i16 {
    if result.is_null() || data_size < 0 {
        return PARAM_ERR;
    }
    let bytes = if !data_ptr.is_null() && data_size > 0 {
        unsafe { std::slice::from_raw_parts(data_ptr as *const u8, data_size as usize).to_vec() }
    } else {
        Vec::new()
    };
    let handle = Box::into_raw(Box::new(AeStorage {
        bytes,
        event_class: 0,
        event_id: 0,
        params: HashMap::new(),
        list_items: Vec::new(),
    })) as *mut c_void;
    desc_allocs().lock().unwrap_or_else(|e| e.into_inner()).insert(handle as usize);
    unsafe {
        *result = AeDesc {
            descriptor_type: type_code,
            _pad: 0,
            data_handle: handle,
        };
    }
    NO_ERR
}

pub extern "C" fn ae_dispose_desc(desc: *mut AeDesc) -> i16 {
    if desc.is_null() {
        return NO_ERR;
    }
    let handle = unsafe { (*desc).data_handle };
    if !handle.is_null()
        && desc_allocs()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&(handle as usize))
    {
        unsafe { drop(Box::from_raw(handle as *mut AeStorage)); }
    }
    unsafe {
        (*desc).descriptor_type = 0x6e75_6c6c; // typeNull ('null')
        (*desc).data_handle = std::ptr::null_mut();
    }
    NO_ERR
}

pub extern "C" fn ae_get_desc_data_size(desc: *const AeDesc) -> isize {
    if desc.is_null() {
        return 0;
    }
    let handle = unsafe { (*desc).data_handle };
    if handle.is_null() {
        return 0;
    }
    if desc_allocs()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(&(handle as usize))
    {
        unsafe { (*(handle as *const AeStorage)).bytes.len() as isize }
    } else {
        0
    }
}

pub extern "C" fn ae_get_desc_data(
    desc: *const AeDesc,
    data_ptr: *mut c_void,
    max_size: isize,
) -> i16 {
    if desc.is_null() || data_ptr.is_null() || max_size < 0 {
        return PARAM_ERR;
    }
    let handle = unsafe { (*desc).data_handle };
    if handle.is_null() {
        return NO_ERR;
    }
    if desc_allocs()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(&(handle as usize))
    {
        let src = unsafe { &(*(handle as *const AeStorage)).bytes };
        let n = src.len().min(max_size as usize);
        if n > 0 {
            unsafe { std::ptr::copy_nonoverlapping(src.as_ptr(), data_ptr as *mut u8, n); }
        }
    }
    NO_ERR
}

pub extern "C" fn ae_create_apple_event(
    event_class: u32,
    event_id: u32,
    _target: *const AeDesc,
    _return_id: i16,
    _transaction_id: i32,
    result: *mut AeDesc,
) -> i16 {
    if result.is_null() {
        return PARAM_ERR;
    }
    let handle = Box::into_raw(Box::new(AeStorage {
        bytes: Vec::new(),
        event_class,
        event_id,
        params: HashMap::new(),
        list_items: Vec::new(),
    })) as *mut c_void;
    desc_allocs().lock().unwrap_or_else(|e| e.into_inner()).insert(handle as usize);
    unsafe {
        *result = AeDesc {
            descriptor_type: 0x6165_7674, // 'aevt'
            _pad: 0,
            data_handle: handle,
        };
    }
    NO_ERR
}

pub extern "C" fn ae_put_param_desc(
    evt: *mut AeDesc,
    keyword: u32,
    desc: *const AeDesc,
) -> i16 {
    if evt.is_null() || desc.is_null() {
        return PARAM_ERR;
    }
    let handle = unsafe { (*evt).data_handle };
    if handle.is_null() {
        return PARAM_ERR;
    }
    let (ty, data) = {
        let src_h = unsafe { (*desc).data_handle };
        let ty = unsafe { (*desc).descriptor_type };
        let allocs = desc_allocs().lock().unwrap_or_else(|e| e.into_inner());
        if !allocs.contains(&(handle as usize)) {
            return PARAM_ERR;
        }
        let bytes = if !src_h.is_null() && allocs.contains(&(src_h as usize)) {
            unsafe { (*(src_h as *const AeStorage)).bytes.clone() }
        } else {
            Vec::new()
        };
        (ty, bytes)
    };
    unsafe {
        (*(handle as *mut AeStorage)).params.insert(keyword, (ty, data));
    }
    NO_ERR
}

pub extern "C" fn ae_put_param_ptr(
    evt: *mut AeDesc,
    keyword: u32,
    type_code: u32,
    data_ptr: *const c_void,
    data_size: isize,
) -> i16 {
    if evt.is_null() || data_size < 0 {
        return PARAM_ERR;
    }
    let handle = unsafe { (*evt).data_handle };
    if handle.is_null()
        || !desc_allocs().lock().unwrap_or_else(|e| e.into_inner()).contains(&(handle as usize))
    {
        return PARAM_ERR;
    }
    let bytes = if !data_ptr.is_null() && data_size > 0 {
        unsafe { std::slice::from_raw_parts(data_ptr as *const u8, data_size as usize).to_vec() }
    } else {
        Vec::new()
    };
    unsafe {
        (*(handle as *mut AeStorage)).params.insert(keyword, (type_code, bytes));
    }
    NO_ERR
}

pub extern "C" fn ae_create_list(
    _factoring_ptr: *const c_void,
    _factored_size: isize,
    is_record: u8,
    result: *mut AeDesc,
) -> i16 {
    if result.is_null() {
        return PARAM_ERR;
    }
    let handle = Box::into_raw(Box::new(AeStorage {
        bytes: Vec::new(),
        event_class: 0,
        event_id: 0,
        params: HashMap::new(),
        list_items: Vec::new(),
    })) as *mut c_void;
    desc_allocs().lock().unwrap_or_else(|e| e.into_inner()).insert(handle as usize);
    unsafe {
        *result = AeDesc {
            descriptor_type: if is_record != 0 { 0x7265_636f } else { 0x6c69_7374 }, // 'reco' / 'list'
            _pad: 0,
            data_handle: handle,
        };
    }
    NO_ERR
}

pub extern "C" fn ae_put_desc(
    list: *mut AeDesc,
    index: isize,
    desc: *const AeDesc,
) -> i16 {
    if list.is_null() || desc.is_null() {
        return PARAM_ERR;
    }
    let handle = unsafe { (*list).data_handle };
    let src_h = unsafe { (*desc).data_handle };
    let ty = unsafe { (*desc).descriptor_type };
    let bytes = {
        let allocs = desc_allocs().lock().unwrap_or_else(|e| e.into_inner());
        if handle.is_null() || !allocs.contains(&(handle as usize)) {
            return PARAM_ERR;
        }
        if !src_h.is_null() && allocs.contains(&(src_h as usize)) {
            unsafe { (*(src_h as *const AeStorage)).bytes.clone() }
        } else {
            Vec::new()
        }
    };
    let st = unsafe { &mut *(handle as *mut AeStorage) };
    if index <= 0 || (index as usize) > st.list_items.len() {
        st.list_items.push((ty, bytes));
    } else {
        st.list_items[(index as usize) - 1] = (ty, bytes);
    }
    NO_ERR
}

pub extern "C" fn ae_send_message(
    evt: *const AeDesc,
    reply: *mut AeDesc,
    _send_mode: i32,
    _timeout_ticks: isize,
) -> i32 {
    if !reply.is_null() {
        unsafe {
            *reply = AeDesc {
                descriptor_type: 0x6e75_6c6c,
                _pad: 0,
                data_handle: std::ptr::null_mut(),
            };
        }
    }
    if evt.is_null() {
        return PARAM_ERR as i32;
    }
    let handle = unsafe { (*evt).data_handle };
    if handle.is_null()
        || !desc_allocs().lock().unwrap_or_else(|e| e.into_inner()).contains(&(handle as usize))
    {
        return ERR_AE_EVENT_NOT_HANDLED as i32;
    }
    let (cls, id) = unsafe {
        let st = &*(handle as *const AeStorage);
        (st.event_class, st.event_id)
    };
    let found = {
        let map = handlers().lock().unwrap_or_else(|e| e.into_inner());
        map.get(&(cls, id, false)).or_else(|| map.get(&(cls, id, true))).copied()
    };
    if let Some((h, rc)) = found {
        let mut local_reply = AeDesc {
            descriptor_type: 0x6e75_6c6c,
            _pad: 0,
            data_handle: std::ptr::null_mut(),
        };
        let reply_ptr = if reply.is_null() { &mut local_reply as *mut AeDesc } else { reply };
        let res = crate::guest_call::call_c(h, &[evt as u64, reply_ptr as u64, rc as u64]) as i16;
        return res as i32;
    }
    ERR_AE_EVENT_NOT_HANDLED as i32
}

pub extern "C" fn ae_get_param_desc(
    evt: *const AeDesc,
    keyword: u32,
    _desired_type: u32,
    result: *mut AeDesc,
) -> i16 {
    if !evt.is_null() && !result.is_null() {
        let handle = unsafe { (*evt).data_handle };
        if !handle.is_null()
            && desc_allocs().lock().unwrap_or_else(|e| e.into_inner()).contains(&(handle as usize))
        {
            if let Some((ty, bytes)) = unsafe { (*(handle as *const AeStorage)).params.get(&keyword).cloned() } {
                return ae_create_desc(ty, bytes.as_ptr() as *const c_void, bytes.len() as isize, result);
            }
        }
    }
    if !result.is_null() {
        unsafe {
            *result = AeDesc {
                descriptor_type: 0x6e75_6c6c,
                _pad: 0,
                data_handle: std::ptr::null_mut(),
            };
        }
    }
    ERR_AE_DESC_NOT_FOUND
}

pub extern "C" fn ae_get_param_ptr(
    _evt: *const AeDesc,
    _keyword: u32,
    _desired_type: u32,
    actual_type: *mut u32,
    _data_ptr: *mut c_void,
    _max_size: isize,
    actual_size: *mut isize,
) -> i16 {
    if !actual_type.is_null() {
        unsafe { *actual_type = 0x6e75_6c6c; }
    }
    if !actual_size.is_null() {
        unsafe { *actual_size = 0; }
    }
    ERR_AE_DESC_NOT_FOUND
}

pub extern "C" fn ae_get_attribute_ptr(
    evt: *const AeDesc,
    keyword: u32,
    desired_type: u32,
    actual_type: *mut u32,
    data_ptr: *mut c_void,
    max_size: isize,
    actual_size: *mut isize,
) -> i16 {
    ae_get_param_ptr(evt, keyword, desired_type, actual_type, data_ptr, max_size, actual_size)
}

pub extern "C" fn ae_count_items(_list: *const AeDesc, count: *mut isize) -> i16 {
    if count.is_null() {
        return PARAM_ERR;
    }
    unsafe { *count = 0; }
    NO_ERR
}

pub extern "C" fn ae_get_nth_desc(
    _list: *const AeDesc,
    _index: isize,
    _desired_type: u32,
    keyword_out: *mut u32,
    result: *mut AeDesc,
) -> i16 {
    if !keyword_out.is_null() {
        unsafe { *keyword_out = 0; }
    }
    if !result.is_null() {
        unsafe {
            *result = AeDesc {
                descriptor_type: 0x6e75_6c6c,
                _pad: 0,
                data_handle: std::ptr::null_mut(),
            };
        }
    }
    ERR_AE_DESC_NOT_FOUND
}

pub extern "C" fn ae_get_nth_ptr(
    _list: *const AeDesc,
    _index: isize,
    _desired_type: u32,
    keyword_out: *mut u32,
    actual_type: *mut u32,
    _data_ptr: *mut c_void,
    _max_size: isize,
    actual_size: *mut isize,
) -> i16 {
    if !keyword_out.is_null() {
        unsafe { *keyword_out = 0; }
    }
    if !actual_type.is_null() {
        unsafe { *actual_type = 0x6e75_6c6c; }
    }
    if !actual_size.is_null() {
        unsafe { *actual_size = 0; }
    }
    ERR_AE_DESC_NOT_FOUND
}

pub extern "C" fn ae_process_apple_event(_evt: *const c_void) -> i16 {
    ERR_AE_EVENT_NOT_HANDLED
}

pub extern "C" fn new_ae_event_handler_upp(user_routine: *const c_void) -> *const c_void {
    user_routine
}

pub extern "C" fn dispose_ae_event_handler_upp(_user_upp: *const c_void) {}

pub fn register_apple_events_symbols(syms: &mut HashMap<&'static str, usize>) {
    syms.insert("_AEInstallEventHandler", ae_install_event_handler as *const () as usize);
    syms.insert("_AEGetEventHandler", ae_get_event_handler as *const () as usize);
    syms.insert("_AERemoveEventHandler", ae_remove_event_handler as *const () as usize);
    syms.insert("_AECreateDesc", ae_create_desc as *const () as usize);
    syms.insert("_AEDisposeDesc", ae_dispose_desc as *const () as usize);
    syms.insert("_AEGetDescData", ae_get_desc_data as *const () as usize);
    syms.insert("_AEGetDescDataSize", ae_get_desc_data_size as *const () as usize);
    syms.insert("_AEGetParamDesc", ae_get_param_desc as *const () as usize);
    syms.insert("_AEGetParamPtr", ae_get_param_ptr as *const () as usize);
    syms.insert("_AEGetAttributeDesc", ae_get_param_desc as *const () as usize);
    syms.insert("_AEGetAttributePtr", ae_get_attribute_ptr as *const () as usize);
    syms.insert("_AECountItems", ae_count_items as *const () as usize);
    syms.insert("_AEGetNthDesc", ae_get_nth_desc as *const () as usize);
    syms.insert("_AEGetNthPtr", ae_get_nth_ptr as *const () as usize);
    syms.insert("_AECreateAppleEvent", ae_create_apple_event as *const () as usize);
    syms.insert("_AEPutParamDesc", ae_put_param_desc as *const () as usize);
    syms.insert("_AEPutParamPtr", ae_put_param_ptr as *const () as usize);
    syms.insert("_AECreateList", ae_create_list as *const () as usize);
    syms.insert("_AEPutDesc", ae_put_desc as *const () as usize);
    syms.insert("_AESendMessage", ae_send_message as *const () as usize);
    syms.insert("_AEProcessEvent", ae_process_apple_event as *const () as usize);
    syms.insert("_AEProcessAppleEvent", ae_process_apple_event as *const () as usize);
    syms.insert("_NewAEEventHandlerUPP", new_ae_event_handler_upp as *const () as usize);
    syms.insert("_DisposeAEEventHandlerUPP", dispose_ae_event_handler_upp as *const () as usize);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ae_event_handler_install_get_remove_and_desc_round_trip() {
        let mut syms = HashMap::new();
        crate::register_symbols(&mut syms);
        for sym in [
            "_AEInstallEventHandler",
            "_AEGetEventHandler",
            "_AERemoveEventHandler",
            "_AECreateDesc",
            "_AEDisposeDesc",
            "_AEGetDescData",
            "_AEGetDescDataSize",
            "_AEGetParamDesc",
            "_AEGetParamPtr",
            "_AEGetAttributePtr",
            "_AECountItems",
            "_AEGetNthDesc",
            "_AEGetNthPtr",
            "_AEProcessAppleEvent",
            "_NewAEEventHandlerUPP",
            "_DisposeAEEventHandlerUPP",
        ] {
            assert!(syms.contains_key(sym), "missing symbol {sym}");
        }

        const GURL: u32 = 0x4755_524c; // 'GURL'
        extern "C" fn dummy_handler() {}
        let upp = new_ae_event_handler_upp(dummy_handler as *const c_void);
        assert_eq!(upp, dummy_handler as *const c_void);

        // Absent -> -1717 (errAEHandlerNotFound) and outputs zeroed
        let mut out_h: *const c_void = 0xdead as *const c_void;
        let mut out_rc: usize = 0xbeef;
        assert_eq!(ae_get_event_handler(GURL, GURL, &mut out_h, &mut out_rc, 0), ERR_AE_HANDLER_NOT_FOUND);
        assert!(out_h.is_null());
        assert_eq!(out_rc, 0);

        // Install -> Get returns handler & refcon
        assert_eq!(ae_install_event_handler(GURL, GURL, upp, 0x1234_5678, 0), NO_ERR);
        assert_eq!(ae_get_event_handler(GURL, GURL, &mut out_h, &mut out_rc, 0), NO_ERR);
        assert_eq!(out_h, upp);
        assert_eq!(out_rc, 0x1234_5678);

        // Separate isSysHandler namespace still absent
        assert_eq!(ae_get_event_handler(GURL, GURL, &mut out_h, &mut out_rc, 1), ERR_AE_HANDLER_NOT_FOUND);

        // Remove -> subsequent Get returns -1717
        assert_eq!(ae_remove_event_handler(GURL, GURL, upp, 0), NO_ERR);
        assert_eq!(ae_get_event_handler(GURL, GURL, &mut out_h, &mut out_rc, 0), ERR_AE_HANDLER_NOT_FOUND);
        assert_eq!(ae_remove_event_handler(GURL, GURL, upp, 0), ERR_AE_HANDLER_NOT_FOUND);
        dispose_ae_event_handler_upp(upp);

        // AEDesc create / get size / get data / dispose
        let payload = b"https://teams.microsoft.com";
        let mut desc = AeDesc { descriptor_type: 0, _pad: 0, data_handle: std::ptr::null_mut() };
        assert_eq!(
            ae_create_desc(0x5445_5854 /* 'TEXT' */, payload.as_ptr() as *const c_void, payload.len() as isize, &mut desc),
            NO_ERR
        );
        assert_eq!(ae_get_desc_data_size(&desc), payload.len() as isize);
        let mut out = [0u8; 64];
        assert_eq!(ae_get_desc_data(&desc, out.as_mut_ptr() as *mut c_void, out.len() as isize), NO_ERR);
        assert_eq!(&out[..payload.len()], payload);
        assert_eq!(ae_dispose_desc(&mut desc), NO_ERR);
        assert_eq!(ae_get_desc_data_size(&desc), 0);

        // IOMainPort / IOMasterPort
        assert!(syms.contains_key("_IOMainPort"));
        assert!(syms.contains_key("_IOMasterPort"));
        let mut mp = 0xdead_beefu32;
        assert_eq!(crate::cf_extra::io_main_port(0, &mut mp), 0);
        assert_eq!(mp, 0);
        assert_eq!(crate::cf_extra::io_main_port(0, std::ptr::null_mut()), 4);

        // Stateful AECreateAppleEvent + AEPutParamPtr + AEGetParamDesc + AESendMessage dispatch
        const EV_CLS: u32 = 0x6165_7674; // 'aevt'
        const EV_ID: u32 = 0x6f64_6f63;  // 'odoc'
        const KEY_DIRECT: u32 = 0x2d2d_2d2d; // '----'
        static CALLED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        extern "C" fn handle_ev(evt: *const AeDesc, _reply: *mut AeDesc, refcon: usize) -> i16 {
            let mut param = AeDesc { descriptor_type: 0, _pad: 0, data_handle: std::ptr::null_mut() };
            if ae_get_param_desc(evt, KEY_DIRECT, 0, &mut param) == NO_ERR {
                let sz = ae_get_desc_data_size(&param) as usize;
                CALLED.store(refcon + sz, std::sync::atomic::Ordering::SeqCst);
                ae_dispose_desc(&mut param);
            }
            NO_ERR
        }
        assert_eq!(ae_install_event_handler(EV_CLS, EV_ID, handle_ev as *const c_void, 100, 0), NO_ERR);
        let mut evt = AeDesc { descriptor_type: 0, _pad: 0, data_handle: std::ptr::null_mut() };
        assert_eq!(ae_create_apple_event(EV_CLS, EV_ID, std::ptr::null(), 0, 0, &mut evt), NO_ERR);
        assert_eq!(ae_put_param_ptr(&mut evt, KEY_DIRECT, 0x5445_5854, b"hello".as_ptr() as *const c_void, 5), NO_ERR);
        let mut reply = AeDesc { descriptor_type: 0, _pad: 0, data_handle: std::ptr::null_mut() };
        assert_eq!(ae_send_message(&evt, &mut reply, 0, 0), i32::from(NO_ERR));
        assert_eq!(CALLED.load(std::sync::atomic::Ordering::SeqCst), 105);
        assert_eq!(ae_remove_event_handler(EV_CLS, EV_ID, handle_ev as *const c_void, 0), NO_ERR);
        assert_eq!(ae_dispose_desc(&mut evt), NO_ERR);
    }
}
