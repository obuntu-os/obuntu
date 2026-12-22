//! Reference counting, autorelease pools, weak references, associated objects,
//! `@synchronized`, and block copies. Retain counts live in a side table
//! (x86_64 has no non-pointer isa). Nil and tagged pointers are not retained.

use super::abi::{self, read_i32, read_u64, write_i32, write_u64};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Mutex;

extern "C" {
    fn malloc(n: usize) -> *mut u8;
    fn calloc(n: usize, s: usize) -> *mut u8;
    fn free(p: *mut u8);
    fn _exit(c: i32) -> !;
    fn pthread_mutex_init(m: *mut std::ffi::c_void, a: *const std::ffi::c_void) -> i32;
    fn pthread_mutex_lock(m: *mut std::ffi::c_void) -> i32;
    fn pthread_mutex_unlock(m: *mut std::ffi::c_void) -> i32;
    fn pthread_mutexattr_init(a: *mut std::ffi::c_void) -> i32;
    fn pthread_mutexattr_settype(a: *mut std::ffi::c_void, t: i32) -> i32;
    fn pthread_mutexattr_destroy(a: *mut std::ffi::c_void) -> i32;
}

const RECURSIVE: i32 = 1;
const BLOCK_NEEDS_FREE: i32 = 1 << 24;
const BLOCK_HAS_COPY_DISPOSE: i32 = 1 << 25;
const BLOCK_IS_GLOBAL: i32 = 1 << 28;

struct ObjectInfo {
    retain: u32,
    deallocating: bool,
    heap_owned: bool,
    weaks: Vec<u64>,
}

struct Assoc {
    value: u64,
    policy: usize,
}

fn objs_map() -> &'static Mutex<HashMap<u64, ObjectInfo>> {
    use std::sync::OnceLock;
    static M: OnceLock<Mutex<HashMap<u64, ObjectInfo>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}
fn assocs() -> &'static Mutex<HashMap<(u64, u64), Assoc>> {
    use std::sync::OnceLock;
    static M: OnceLock<Mutex<HashMap<(u64, u64), Assoc>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}
fn syncs() -> &'static Mutex<HashMap<u64, u64>> {
    use std::sync::OnceLock;
    static M: OnceLock<Mutex<HashMap<u64, u64>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn ignored(obj: u64) -> bool {
    obj < 4096
        || obj & 0x8000_0000_0000_0001 != 0
        || obj >= 0x0000_7fff_ffff_0000
        || super::class_is_registered(obj)
        || crate::frameworks::dispatch::is_static_sentinel(obj)
}

pub fn note_alloc(obj: u64) {
    if ignored(obj) {
        return;
    }
    objs_map().lock().unwrap().insert(
        obj,
        ObjectInfo { retain: 1, deallocating: false, heap_owned: true, weaks: Vec::new() },
    );
}

pub fn retain_count(obj: u64) -> u64 {
    if ignored(obj) {
        return 0;
    }
    objs_map().lock().unwrap().get(&obj).map(|i| i.retain as u64).unwrap_or(0)
}

pub fn root_retain(obj: u64) -> u64 {
    if ignored(obj) {
        return obj;
    }
    let mut g = objs_map().lock().unwrap();
    if let Some(i) = g.get_mut(&obj) {
        if !i.deallocating {
            i.retain = i.retain.saturating_add(1);
        }
    } else {
        g.insert(obj, ObjectInfo { retain: 2, deallocating: false, heap_owned: false, weaks: Vec::new() });
    }
    obj
}

/// Drop one retain. At zero, clear weak slots and run `-dealloc`.
pub fn root_release(obj: u64) {
    if ignored(obj) {
        return;
    }
    let go = {
        let mut g = objs_map().lock().unwrap();
        let Some(i) = g.get_mut(&obj) else { return };
        if i.deallocating {
            return;
        }
        if i.retain > 1 {
            i.retain -= 1;
            return;
        }
        i.retain = 0;
        i.deallocating = true;
        let slots = std::mem::take(&mut i.weaks);
        for slot in slots {
            if slot != 0 {
                unsafe { (slot as *mut u64).write(0) }
            }
        }
        true
    };
    if go {
        super::invoke_dealloc(obj);
    }
}

pub fn destruct_instance(obj: u64) {
    if obj == 0 {
        return;
    }
    super::run_cxx_destruct(obj);
    remove_assocs(obj);
}

pub fn root_dealloc(obj: u64) {
    if obj == 0 {
        return;
    }
    let heap_owned = objs_map().lock().unwrap().remove(&obj).map(|i| i.heap_owned).unwrap_or(false);
    if !heap_owned {
        return;
    }
    destruct_instance(obj);
    unsafe { free(obj as *mut u8) }
}

/// Tear down side-table state (weak references and associated objects) without freeing `obj`.
pub fn destruct_side_tables(obj: u64) {
    if ignored(obj) {
        return;
    }
    remove_assocs(obj);
    let slots = objs_map()
        .lock()
        .unwrap()
        .get_mut(&obj)
        .map(|i| std::mem::take(&mut i.weaks))
        .unwrap_or_default();
    for slot in slots {
        if slot != 0 {
            unsafe { (slot as *mut u64).write(0) };
        }
    }
}

pub fn is_deallocating(obj: u64) -> bool {
    if ignored(obj) {
        return false;
    }
    objs_map().lock().unwrap().get(&obj).map(|i| i.deallocating).unwrap_or(false)
}

// ---------------------------------------------------------------- pools

thread_local! {
    static POOL: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
}

pub fn pool_push() -> u64 {
    let idx = POOL.with(|p| {
        let mut v = p.borrow_mut();
        let idx = v.len();
        v.push(0);
        idx
    });
    let t = unsafe { malloc(8) } as u64;
    if t == 0 {
        return 0;
    }
    unsafe { (t as *mut u64).write(idx as u64) }
    t
}

pub fn pool_pop(token: u64) {
    if token == 0 {
        return;
    }
    let idx = unsafe { (token as *const u64).read() } as usize;
    unsafe { free(token as *mut u8) }
    let doomed = POOL.with(|p| {
        let mut v = p.borrow_mut();
        if idx > v.len() {
            return Vec::new();
        }
        let mut out = Vec::new();
        while v.len() > idx + 1 {
            if let Some(obj) = v.pop() {
                if obj != 0 {
                    out.push(obj);
                }
            }
        }
        if v.len() == idx + 1 {
            v.pop();
        }
        out
    });
    for obj in doomed.into_iter().rev() {
        objc_release(obj);
    }
}

pub fn root_autorelease(obj: u64) -> u64 {
    if ignored(obj) {
        return obj;
    }
    POOL.with(|p| p.borrow_mut().push(obj));
    obj
}

// ---------------------------------------------------------------- weak

fn weak_register(slot: u64, obj: u64) {
    if ignored(obj) || slot == 0 {
        return;
    }
    let mut g = objs_map().lock().unwrap();
    let i = g.entry(obj).or_insert(ObjectInfo { retain: 1, deallocating: false, heap_owned: false, weaks: Vec::new() });
    if !i.weaks.contains(&slot) {
        i.weaks.push(slot);
    }
}

fn weak_unregister(slot: u64) {
    if slot == 0 {
        return;
    }
    let obj = unsafe { (slot as *const u64).read() };
    if ignored(obj) {
        return;
    }
    if let Some(i) = objs_map().lock().unwrap().get_mut(&obj) {
        i.weaks.retain(|s| *s != slot);
    }
}

pub unsafe fn init_weak(loc: *mut u64, obj: u64) -> u64 {
    if loc.is_null() {
        return 0;
    }
    let obj = if is_deallocating(obj) { 0 } else { obj };
    loc.write(obj);
    weak_register(loc as u64, obj);
    obj
}

pub unsafe fn store_weak(loc: *mut u64, obj: u64) -> u64 {
    if loc.is_null() {
        return 0;
    }
    destroy_weak(loc);
    init_weak(loc, obj)
}

pub unsafe fn destroy_weak(loc: *mut u64) {
    if loc.is_null() {
        return;
    }
    weak_unregister(loc as u64);
    loc.write(0);
}

pub unsafe fn load_weak_retained(loc: *mut u64) -> u64 {
    if loc.is_null() {
        return 0;
    }
    let obj = loc.read();
    if ignored(obj) {
        return obj;
    }
    if is_deallocating(obj) {
        loc.write(0);
        weak_unregister(loc as u64);
        return 0;
    }
    objc_retain(obj)
}

pub unsafe fn copy_weak(dst: *mut u64, src: *mut u64) {
    let obj = if src.is_null() { 0 } else { src.read() };
    store_weak(dst, obj);
}

pub unsafe fn move_weak(dst: *mut u64, src: *mut u64) {
    if src.is_null() || dst.is_null() {
        return;
    }
    let obj = src.read();
    weak_unregister(src as u64);
    src.write(0);
    dst.write(obj);
    weak_register(dst as u64, obj);
}

// ---------------------------------------------------------------- associated objects

const POLICY_RETAIN: usize = 0o1401;
const POLICY_COPY: usize = 0o1403;

fn retains(policy: usize) -> bool {
    policy == 1 || policy == 3 || policy == POLICY_RETAIN || policy == POLICY_COPY
}
fn copies(policy: usize) -> bool {
    policy == 3 || policy == POLICY_COPY
}

pub fn set_assoc(obj: u64, key: u64, value: u64, policy: usize) {
    if ignored(obj) || key == 0 {
        return;
    }
    if value == 0 {
        let old = assocs().lock().unwrap().remove(&(obj, key));
        if let Some(a) = old {
            if retains(a.policy) {
                objc_release(a.value);
            }
        }
        return;
    }
    let stored = if copies(policy) {
        super::call_copy(value).unwrap_or_else(|| objc_retain(value))
    } else if retains(policy) {
        objc_retain(value)
    } else {
        value
    };
    let old = assocs().lock().unwrap().insert((obj, key), Assoc { value: stored, policy });
    if let Some(a) = old {
        if retains(a.policy) {
            objc_release(a.value);
        }
    }
}

pub fn get_assoc(obj: u64, key: u64) -> u64 {
    if obj == 0 || key == 0 {
        return 0;
    }
    assocs().lock().unwrap().get(&(obj, key)).map(|a| a.value).unwrap_or(0)
}

pub fn forget_assocs(obj: u64) {
    remove_assocs(obj);
}

fn remove_assocs(obj: u64) {
    let mut g = assocs().lock().unwrap();
    let keys: Vec<_> = g.keys().filter(|(o, _)| *o == obj).copied().collect();
    let old: Vec<_> = keys.into_iter().filter_map(|k| g.remove(&k)).collect();
    drop(g);
    for a in old {
        if retains(a.policy) {
            objc_release(a.value);
        }
    }
}

// ---------------------------------------------------------------- synchronized

fn sync_mutex(obj: u64) -> u64 {
    let mut g = syncs().lock().unwrap();
    if let Some(&m) = g.get(&obj) {
        return m;
    }
    let mem = unsafe { calloc(1, 64) } as u64;
    let attr = unsafe { calloc(1, 32) };
    unsafe {
        pthread_mutexattr_init(attr as *mut std::ffi::c_void);
        pthread_mutexattr_settype(attr as *mut std::ffi::c_void, RECURSIVE);
        pthread_mutex_init(mem as *mut std::ffi::c_void, attr as *const std::ffi::c_void);
        pthread_mutexattr_destroy(attr as *mut std::ffi::c_void);
        free(attr);
    }
    g.insert(obj, mem);
    mem
}

pub fn sync_enter(obj: u64) -> i32 {
    if obj == 0 {
        return 0;
    }
    let m = sync_mutex(obj);
    unsafe { pthread_mutex_lock(m as *mut std::ffi::c_void) }
}

pub fn sync_exit(obj: u64) -> i32 {
    if obj == 0 {
        return 0;
    }
    let m = match syncs().lock().unwrap().get(&obj).copied() {
        Some(m) => m,
        None => return -1,
    };
    unsafe { pthread_mutex_unlock(m as *mut std::ffi::c_void) }
}

// ---------------------------------------------------------------- entry points the trampoline and ARC calls share

fn custom_rr(obj: u64) -> bool {
    if ignored(obj) {
        return false;
    }
    let isa = read_u64(obj);
    !super::class_has_default_rr(isa)
}

pub fn objc_retain(obj: u64) -> u64 {
    if ignored(obj) {
        return obj;
    }
    if crate::frameworks::swift::interop::is_native_object(obj) {
        return crate::frameworks::swift::heap::swift_retain(obj);
    }
    if custom_rr(obj) {
        return super::msg_sel(obj, "retain", &[]);
    }
    root_retain(obj)
}

pub fn objc_release(obj: u64) {
    if ignored(obj) {
        return;
    }
    if crate::frameworks::swift::interop::is_native_object(obj) {
        crate::frameworks::swift::heap::swift_release(obj);
        return;
    }
    if custom_rr(obj) {
        super::msg_sel(obj, "release", &[]);
        return;
    }
    root_release(obj)
}

pub fn objc_autorelease(obj: u64) -> u64 {
    if ignored(obj) {
        return obj;
    }
    if custom_rr(obj) {
        return super::msg_sel(obj, "autorelease", &[]);
    }
    root_autorelease(obj)
}

pub fn retain_autorelease(obj: u64) -> u64 {
    root_autorelease(objc_retain(obj))
}

pub fn retain_block(block: u64) -> u64 {
    if block == 0 {
        return 0;
    }
    crate::frameworks::blocks::copy(block as *const u8) as u64
}

pub fn enumeration_mutation(obj: u64) -> ! {
    let name = super::class_name_of_object(obj);
    eprintln!("obuntu-mac: collection {name} mutated while being enumerated ({obj:#x})");
    unsafe { _exit(127) }
}

/// `-doesNotRecognizeSelector:`: raises `NSInvalidArgumentException`. Always logged, because a
/// program that catches it would otherwise hide a method Obuntu does not provide yet.
pub fn raise_unrecognized(obj: u64, sel: u64) -> ! {
    use crate::frameworks::corefoundation::cf::bridge::str_immortal;
    let text = super::unrecognized_text(obj, sel);
    eprintln!("obuntu-mac: {text}");
    if std::env::var_os("OBUNTU_MAC_TRACE_FWD").is_some() {
        let mut pcs = [std::ptr::null_mut::<std::ffi::c_void>(); 16];
        let n = crate::frameworks::libc_shim::w_backtrace(pcs.as_mut_ptr(), pcs.len() as i32) as usize;
        for (i, p) in pcs[..n.min(pcs.len())].iter().enumerate() {
            let addr = *p as u64;
            eprintln!("  unrec[{i}]: {addr:#x} {}", crate::loader::describe_mac_only(addr));
        }
    }
    let cls = super::class_by_name("NSException");
    if cls == 0 {
        unsafe { _exit(127) }
    }
    let args = [str_immortal("NSInvalidArgumentException") as u64, str_immortal(&text) as u64, 0];
    super::throw_exception(unsafe { super::msg_send(cls, "exceptionWithName:reason:userInfo:", &args) })
}

#[allow(dead_code)]
pub fn abi_leak_for_tests(bytes: &[u8]) -> u64 {
    abi::leak_bytes(bytes)
}
