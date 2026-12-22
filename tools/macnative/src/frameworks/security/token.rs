//! CryptoTokenKit (`TKTokenWatcher`, `TKTokenWatcherTokenInfo`) backed by Linux PC/SC (`libpcsclite.so.1`).

use crate::frameworks::corefoundation::cf::bridge;
use crate::frameworks::objc;
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_long, c_ulong, c_void, CStr, CString};
use std::sync::{LazyLock, Mutex, Once};

#[derive(Clone)]
struct TokenInfo {
    token_id: String,
    slot_name: String,
    driver_name: String,
}

#[derive(Default)]
struct WatcherState {
    insertion_handler: u64,
    removal_handlers: HashMap<String, u64>,
    tokens: HashMap<String, TokenInfo>,
}

static WATCHERS: LazyLock<Mutex<HashMap<u64, WatcherState>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static TOKEN_INFOS: LazyLock<Mutex<HashMap<u64, TokenInfo>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

extern "C" {
    fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(h: *mut c_void, name: *const c_char) -> *mut c_void;
}

/// Enumerate real PC/SC smartcard readers with inserted cards via `libpcsclite.so.1` when present.
fn scan_pcsc_tokens() -> Vec<TokenInfo> {
    let mut out = Vec::new();
    unsafe {
        let lib = dlopen(b"libpcsclite.so.1\0".as_ptr() as *const c_char, 1);
        if lib.is_null() {
            return out;
        }
        let est = dlsym(lib, b"SCardEstablishContext\0".as_ptr() as *const c_char);
        let rel = dlsym(lib, b"SCardReleaseContext\0".as_ptr() as *const c_char);
        let list = dlsym(lib, b"SCardListReaders\0".as_ptr() as *const c_char);
        if est.is_null() || rel.is_null() || list.is_null() {
            return out;
        }
        type EstFn = unsafe extern "C" fn(c_ulong, *const c_void, *const c_void, *mut c_long) -> c_long;
        type RelFn = unsafe extern "C" fn(c_long) -> c_long;
        type ListFn = unsafe extern "C" fn(c_long, *const c_char, *mut c_char, *mut c_ulong) -> c_long;
        let establish: EstFn = std::mem::transmute(est);
        let release: RelFn = std::mem::transmute(rel);
        let list_readers: ListFn = std::mem::transmute(list);

        let mut ctx: c_long = 0;
        // SCARD_SCOPE_SYSTEM = 2
        if establish(2, std::ptr::null(), std::ptr::null(), &mut ctx) != 0 {
            return out;
        }
        let mut len: c_ulong = 0;
        if list_readers(ctx, std::ptr::null(), std::ptr::null_mut(), &mut len) == 0 && len > 1 && len < 65536 {
            let mut buf = vec![0u8; len as usize];
            if list_readers(ctx, std::ptr::null(), buf.as_mut_ptr() as *mut c_char, &mut len) == 0 {
                let mut i = 0usize;
                let n = (len as usize).min(buf.len());
                while i < n && buf[i] != 0 {
                    let end = buf[i..n].iter().position(|&b| b == 0).map(|p| i + p).unwrap_or(n);
                    if let Ok(name) = CStr::from_bytes_with_nul(&buf[i..=end.min(n - 1)]) {
                        let slot = name.to_string_lossy().into_owned();
                        if !slot.is_empty() {
                            let id = format!("pcsc:{slot}");
                            out.push(TokenInfo {
                                token_id: id,
                                slot_name: slot,
                                driver_name: "pcsc-lite".to_string(),
                            });
                        }
                    }
                    i = end + 1;
                }
            }
        }
        let _ = release(ctx);
    }
    out
}

pub fn ensure() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let info_cls = objc::define_class("TKTokenWatcherTokenInfo", 0, 0);
        objc::add_method(info_cls, "tokenID", info_token_id as u64, "@@:", false);
        objc::add_method(info_cls, "slotName", info_slot_name as u64, "@@:", false);
        objc::add_method(info_cls, "driverName", info_driver_name as u64, "@@:", false);

        let cls = objc::define_class("TKTokenWatcher", 0, 0);
        objc::add_method(cls, "init", watcher_init as u64, "@@:", false);
        objc::add_method(cls, "initWithInsertionHandler:", watcher_init_handler as u64, "@@:@?", false);
        objc::add_method(cls, "setInsertionHandler:", watcher_set_handler as u64, "v@:@?", false);
        objc::add_method(cls, "addRemovalHandler:forTokenID:", watcher_add_removal as u64, "v@:@?@", false);
        objc::add_method(cls, "tokenIDs", watcher_token_ids as u64, "@@:", false);
        objc::add_method(cls, "tokenInfoForTokenID:", watcher_token_info as u64, "@@:@", false);
        objc::add_method(cls, "dealloc", watcher_dealloc as u64, "v@:", false);
    });
}

fn ns_str(s: &str) -> u64 {
    let p = bridge::str_new(s, false) as u64;
    unsafe { objc::msg_send(p, "autorelease", &[]) }
}

unsafe extern "C" fn watcher_init(this: u64, _cmd: u64) -> u64 {
    if this == 0 {
        return 0;
    }
    let mut state = WatcherState::default();
    for tok in scan_pcsc_tokens() {
        state.tokens.insert(tok.token_id.clone(), tok);
    }
    WATCHERS.lock().unwrap_or_else(|e| e.into_inner()).insert(this, state);
    this
}

unsafe extern "C" fn watcher_init_handler(this: u64, _cmd: u64, handler: u64) -> u64 {
    let this = watcher_init(this, 0);
    if this != 0 && handler != 0 {
        watcher_set_handler(this, 0, handler);
    }
    this
}

unsafe extern "C" fn watcher_set_handler(this: u64, _cmd: u64, handler: u64) {
    let copied = if handler != 0 {
        crate::frameworks::blocks::copy(handler as *const u8) as u64
    } else {
        0
    };
    let mut g = WATCHERS.lock().unwrap_or_else(|e| e.into_inner());
    let entry = g.entry(this).or_default();
    if entry.insertion_handler != 0 {
        crate::frameworks::blocks::release(entry.insertion_handler as *mut u8);
    }
    entry.insertion_handler = copied;
    let existing: Vec<String> = entry.tokens.keys().cloned().collect();
    drop(g);
    if copied != 0 {
        for id in existing {
            let ns_id = bridge::str_new(&id, false) as u64;
            let invoke = *(copied as *const u64).add(2);
            if invoke != 0 {
                let invoke = crate::rosetta::bridge::ensure_host_callable(invoke);
                let f: unsafe extern "C" fn(u64, u64) = std::mem::transmute(invoke);
                f(copied, ns_id);
            }
            bridge::release(ns_id as _);
        }
    }
}

unsafe extern "C" fn watcher_add_removal(this: u64, _cmd: u64, handler: u64, token_id: u64) {
    if this == 0 || handler == 0 || token_id == 0 {
        return;
    }
    let id = bridge::str_text(token_id as _).unwrap_or_default();
    let copied = crate::frameworks::blocks::copy(handler as *const u8) as u64;
    let mut g = WATCHERS.lock().unwrap_or_else(|e| e.into_inner());
    let entry = g.entry(this).or_default();
    if let Some(old) = entry.removal_handlers.insert(id, copied) {
        if old != 0 {
            crate::frameworks::blocks::release(old as *mut u8);
        }
    }
}

unsafe extern "C" fn watcher_token_ids(this: u64, _cmd: u64) -> u64 {
    let fresh = scan_pcsc_tokens();
    let mut g = WATCHERS.lock().unwrap_or_else(|e| e.into_inner());
    let entry = g.entry(this).or_default();
    entry.tokens.clear();
    let mut items = Vec::with_capacity(fresh.len());
    for tok in fresh {
        let s = bridge::str_new(&tok.token_id, false);
        items.push(s);
        entry.tokens.insert(tok.token_id.clone(), tok);
    }
    drop(g);
    let arr = bridge::arr_new(&items, false) as u64;
    for s in items {
        bridge::release(s);
    }
    objc::msg_send(arr, "autorelease", &[])
}

unsafe extern "C" fn watcher_token_info(this: u64, _cmd: u64, token_id: u64) -> u64 {
    let id = bridge::str_text(token_id as _).unwrap_or_default();
    let info = WATCHERS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&this)
        .and_then(|s| s.tokens.get(&id).cloned());
    let Some(info) = info else { return 0 };
    let cls = objc::class_by_name("TKTokenWatcherTokenInfo");
    let obj = objc::msg_send(cls, "alloc", &[]);
    let obj = objc::msg_send(obj, "init", &[]);
    TOKEN_INFOS.lock().unwrap_or_else(|e| e.into_inner()).insert(obj, info);
    objc::msg_send(obj, "autorelease", &[])
}

unsafe extern "C" fn watcher_dealloc(this: u64, _cmd: u64) {
    if let Some(state) = WATCHERS.lock().unwrap_or_else(|e| e.into_inner()).remove(&this) {
        if state.insertion_handler != 0 {
            crate::frameworks::blocks::release(state.insertion_handler as *mut u8);
        }
        for (_, h) in state.removal_handlers {
            if h != 0 {
                crate::frameworks::blocks::release(h as *mut u8);
            }
        }
    }
}

unsafe extern "C" fn info_token_id(this: u64, _cmd: u64) -> u64 {
    TOKEN_INFOS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&this)
        .map(|i| ns_str(&i.token_id))
        .unwrap_or(0)
}
unsafe extern "C" fn info_slot_name(this: u64, _cmd: u64) -> u64 {
    TOKEN_INFOS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&this)
        .map(|i| ns_str(&i.slot_name))
        .unwrap_or(0)
}
unsafe extern "C" fn info_driver_name(this: u64, _cmd: u64) -> u64 {
    TOKEN_INFOS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&this)
        .map(|i| ns_str(&i.driver_name))
        .unwrap_or(0)
}
