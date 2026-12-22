//! NSInvocation, NSMethodSignature, NSProxy, NSOrderedSet, NSCache,
//! NSISO8601DateFormatter. Generic, not tied to one app.

use super::super::corefoundation::cf::bridge;
use super::super::objc;
use super::support::*;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

struct Inv {
    sig: u64,
    target: u64,
    sel: u64,
    args: Vec<u64>,
    ret: u64,
    retained: bool,
}
struct OrdSet { items: Vec<u64> }
struct Cache {
    map: HashMap<u64, (u64, usize)>,
    order: Vec<u64>,
    limit: usize,
    total_cost: usize,
    cost_limit: usize,
    name: u64,
    delegate: u64,
    evicts_discarded: bool,
}
impl Default for Cache {
    fn default() -> Self {
        Self {
            map: HashMap::new(),
            order: Vec::new(),
            limit: 0,
            total_cost: 0,
            cost_limit: 0,
            name: 0,
            delegate: 0,
            evicts_discarded: true,
        }
    }
}

static INVS: LazyLock<Mutex<HashMap<u64, Inv>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static SETS: LazyLock<Mutex<HashMap<u64, OrdSet>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static CACHES: LazyLock<Mutex<HashMap<u64, Cache>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

pub fn register() {
    let _ = Class::new("NSMethodSignature", "NSObject")
        .meta("signatureWithObjCTypes:", sig_with as *const (), "@@:*")
        .inst("methodReturnType", sig_ret as *const (), "^*@:")
        .inst("methodReturnLength", sig_ret_len as *const (), "Q@:")
        .inst("frameLength", sig_frame_len as *const (), "Q@:")
        .inst("isOneway", sig_oneway as *const (), "B@:")
        .inst("numberOfArguments", sig_n as *const (), "Q@:")
        .inst("getArgumentTypeAtIndex:", sig_arg as *const (), "^*@:Q");
    let ns_obj = class("NSObject");
    if ns_obj != 0 {
        objc::replace_method(ns_obj, "methodSignatureForSelector:", ns_method_sig as *const () as u64, "@@::", false);
        objc::add_method(ns_obj, "instanceMethodSignatureForSelector:", ns_inst_method_sig as *const () as u64, "@@::", true);
    }
    let _ = Class::new("NSInvocation", "NSObject")
        .meta("invocationWithMethodSignature:", inv_with as *const (), "@@:@")
        .inst("methodSignature", inv_method_sig as *const (), "@@:")
        .inst("retainArguments", inv_retain_args as *const (), "v@:")
        .inst("argumentsRetained", inv_args_retained as *const (), "B@:")
        .inst("setTarget:", inv_set_target as *const (), "v@:@")
        .inst("target", inv_target as *const (), "@@:")
        .inst("setSelector:", inv_set_sel as *const (), "v@::")
        .inst("selector", inv_sel as *const (), ":@:")
        .inst("setArgument:atIndex:", inv_set_arg as *const (), "v@:^vQ")
        .inst("getArgument:atIndex:", inv_get_arg as *const (), "v@:^vQ")
        .inst("getReturnValue:", inv_get_ret as *const (), "v@:^v")
        .inst("setReturnValue:", inv_set_ret as *const (), "v@:^v")
        .inst("invoke", inv_invoke as *const (), "v@:")
        .inst("invokeWithTarget:", inv_invoke_with as *const (), "v@:@");
    let _ = Class::new("NSProxy", "")
        .inst("retain", proxy_retain as *const (), "@@:")
        .inst("release", proxy_release as *const (), "v@:")
        .inst("autorelease", proxy_autorelease as *const (), "@@:")
        .inst("dealloc", proxy_release as *const (), "v@:")
        .meta("alloc", proxy_alloc as *const (), "@@:")
        .inst("init", proxy_init as *const (), "@@:")
        .inst("methodSignatureForSelector:", proxy_sig as *const (), "@@::")
        .inst("forwardInvocation:", proxy_forward as *const (), "v@:@")
        .inst("forwardingTargetForSelector:", proxy_fwd_target as *const (), "@@::");
    let _ = Class::new("NSOrderedSet", "NSObject")
        .meta("orderedSet", oset_empty as *const (), "@@:")
        .meta("orderedSetWithArray:", oset_from as *const (), "@@:@")
        .meta("orderedSetWithObject:", oset_one as *const (), "@@:@")
        .meta("orderedSetWithOrderedSet:", oset_from_oset as *const (), "@@:@")
        .meta("orderedSetWithSet:", oset_from_set as *const (), "@@:@")
        .inst("init", oset_init as *const (), "@@:")
        .inst("initWithArray:", oset_init_array as *const (), "@@:@")
        .inst("initWithOrderedSet:", oset_init_oset as *const (), "@@:@")
        .inst("initWithSet:", oset_init_set as *const (), "@@:@")
        .inst("count", oset_count as *const (), "Q@:")
        .inst("objectAtIndex:", oset_at as *const (), "@@:Q")
        .inst("objectAtIndexedSubscript:", oset_at as *const (), "@@:Q")
        .inst("indexOfObject:", oset_index_of as *const (), "Q@:@")
        .inst("firstObject", oset_first as *const (), "@@:")
        .inst("lastObject", oset_last as *const (), "@@:")
        .inst("containsObject:", oset_has as *const (), "B@:@")
        .inst("isEqualToOrderedSet:", oset_is_equal as *const (), "B@:@")
        .inst("isSubsetOfOrderedSet:", oset_is_subset_oset as *const (), "B@:@")
        .inst("intersectsOrderedSet:", oset_intersects_oset as *const (), "B@:@")
        .inst("isSubsetOfSet:", oset_is_subset_set as *const (), "B@:@")
        .inst("intersectsSet:", oset_intersects_set as *const (), "B@:@")
        .inst("array", oset_array as *const (), "@@:")
        .inst("set", oset_set as *const (), "@@:")
        .inst("copyWithZone:", oset_copy as *const (), "@@:^{_NSZone=}")
        .inst("mutableCopyWithZone:", oset_mut_copy as *const (), "@@:^{_NSZone=}");
    let _ = Class::new("NSMutableOrderedSet", "NSOrderedSet")
        .meta("orderedSet", oset_empty as *const (), "@@:")
        .meta("orderedSetWithCapacity:", oset_empty as *const (), "@@:Q")
        .inst("initWithCapacity:", oset_init_cap as *const (), "@@:Q")
        .inst("addObject:", oset_add as *const (), "v@:@")
        .inst("addObjectsFromArray:", oset_add_array as *const (), "v@:@")
        .inst("insertObject:atIndex:", oset_insert as *const (), "v@:@Q")
        .inst("replaceObjectAtIndex:withObject:", oset_replace_at as *const (), "v@:Q@")
        .inst("removeObject:", oset_remove as *const (), "v@:@")
        .inst("removeObjectAtIndex:", oset_remove_at as *const (), "v@:Q")
        .inst("removeAllObjects", oset_remove_all as *const (), "v@:")
        .inst("unionOrderedSet:", oset_union as *const (), "v@:@")
        .inst("intersectOrderedSet:", oset_intersect as *const (), "v@:@")
        .inst("minusOrderedSet:", oset_minus as *const (), "v@:@");
    let _ = Class::new("NSCache", "NSObject")
        .inst("init", cache_init as *const (), "@@:")
        .inst("setObject:forKey:", cache_set as *const (), "v@:@@")
        .inst("setObject:forKey:cost:", cache_set_cost as *const (), "v@:@@Q")
        .inst("objectForKey:", cache_get as *const (), "@@:@")
        .inst("removeObjectForKey:", cache_del as *const (), "v@:@")
        .inst("removeAllObjects", cache_clear as *const (), "v@:")
        .inst("setCountLimit:", cache_limit as *const (), "v@:Q")
        .inst("countLimit", cache_limit_get as *const (), "Q@:")
        .inst("setTotalCostLimit:", cache_cost_limit as *const (), "v@:Q")
        .inst("totalCostLimit", cache_cost_limit_get as *const (), "Q@:")
        .inst("setName:", cache_set_name as *const (), "v@:@")
        .inst("name", cache_name as *const (), "@@:")
        .inst("setDelegate:", cache_set_delegate as *const (), "v@:@")
        .inst("delegate", cache_delegate as *const (), "@@:")
        .inst("setEvictsObjectsWithDiscardedContent:", cache_set_evicts as *const (), "v@:B")
        .inst("evictsObjectsWithDiscardedContent", cache_evicts as *const (), "B@:");
    let _ = Class::new("NSISO8601DateFormatter", "NSObject")
        .inst("init", iso_init as *const (), "@@:")
        .inst("stringFromDate:", iso_string as *const (), "@@:@")
        .inst("dateFromString:", iso_date as *const (), "@@:@")
        .inst("timeZone", iso_tz as *const (), "@@:")
        .inst("setTimeZone:", iso_set_tz as *const (), "v@:@")
        .inst("formatOptions", iso_opts as *const (), "Q@:")
        .inst("setFormatOptions:", iso_set_opts as *const (), "v@:Q");
}

pub fn make_forward_invocation(obj: u64, sel: u64, args: &[u64]) -> u64 {
    super::ensure();
    let sig = if obj != 0 && sel != 0 {
        unsafe { objc::msg_send(obj, "methodSignatureForSelector:", &[sel]) }
    } else {
        0
    };
    let inv = unsafe { objc::msg_send(class("NSInvocation"), "alloc", &[]) };
    let inv = unsafe { objc::msg_send(inv, "init", &[]) };
    if sig != 0 {
        objc::retain_object(sig);
    }
    let mut g = INVS.lock().unwrap_or_else(|e| e.into_inner());
    g.insert(inv, Inv { sig, target: obj, sel, args: args.to_vec(), ret: 0, retained: false });
    inv
}

pub fn invocation_return(inv: u64) -> u64 {
    INVS.lock().unwrap_or_else(|e| e.into_inner()).get(&inv).map(|i| i.ret).unwrap_or(0)
}

struct ParsedSig {
    ret: String,
    args: Vec<String>,
    oneway: bool,
}

fn parse_one_type(bytes: &[u8], mut i: usize) -> (String, usize) {
    let start = i;
    // Leading qualifiers (const/in/inout/out/bycopy/byref/oneway/atomic/complex)
    while i < bytes.len() && matches!(bytes[i], b'r' | b'n' | b'N' | b'o' | b'O' | b'R' | b'V' | b'A' | b'j') {
        i += 1;
    }
    if i >= bytes.len() {
        return (String::from_utf8_lossy(&bytes[start..i]).into_owned(), i);
    }
    match bytes[i] {
        b'@' => {
            i += 1;
            if i < bytes.len() && bytes[i] == b'?' {
                i += 1;
            } else if i < bytes.len() && bytes[i] == b'"' {
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    i += 1;
                }
                if i < bytes.len() {
                    i += 1;
                }
            }
        }
        b'^' => {
            i += 1;
            if i < bytes.len() {
                let (_, next) = parse_one_type(bytes, i);
                i = next;
            }
        }
        b'{' | b'(' | b'[' => {
            let open = bytes[i];
            let close = match open {
                b'{' => b'}',
                b'(' => b')',
                _ => b']',
            };
            let mut depth = 1usize;
            i += 1;
            while i < bytes.len() && depth > 0 {
                if bytes[i] == open {
                    depth += 1;
                } else if bytes[i] == close {
                    depth -= 1;
                }
                i += 1;
            }
        }
        b'b' => {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
        }
        _ => {
            i += 1;
        }
    }
    (String::from_utf8_lossy(&bytes[start..i]).into_owned(), i)
}

fn parse_objc_sig(types: &str) -> ParsedSig {
    let b = types.as_bytes();
    let mut i = 0;
    let mut parts = Vec::new();
    while i < b.len() {
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i >= b.len() {
            break;
        }
        let (tok, next) = parse_one_type(b, i);
        if next == i {
            i += 1;
            continue;
        }
        parts.push(tok);
        i = next;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
    }
    let ret = parts.first().cloned().unwrap_or_else(|| "v".into());
    let oneway = ret.starts_with('V');
    let args = if parts.len() > 1 { parts[1..].to_vec() } else { vec!["@".into(), ":".into()] };
    ParsedSig { ret, args, oneway }
}

fn objc_type_size(enc: &str) -> usize {
    let s = enc.trim_start_matches(|c| matches!(c, 'r' | 'n' | 'N' | 'o' | 'O' | 'R' | 'V' | 'A' | 'j'));
    match s.as_bytes().first().copied() {
        Some(b'v') | None => 0,
        Some(b'c' | b'C' | b'B') => 1,
        Some(b's' | b'S') => 2,
        Some(b'i' | b'I' | b'f') => 4,
        Some(b'l' | b'L' | b'q' | b'Q' | b'd' | b'@' | b'#' | b':' | b'*' | b'^') => 8,
        Some(b'D') => 16,
        Some(b'{') => {
            // Sum field sizes inside `{Name=fields...}` for common structs (CGPoint/CGSize=16, CGRect=32).
            if let Some(eq) = s.find('=') {
                let inner = &s[eq + 1..s.len().saturating_sub(1)];
                let b = inner.as_bytes();
                let mut i = 0;
                let mut total = 0;
                while i < b.len() {
                    let (tok, next) = parse_one_type(b, i);
                    if next == i { break; }
                    total += objc_type_size(&tok).max(1);
                    i = next;
                }
                total.max(8)
            } else {
                8
            }
        }
        _ => 8,
    }
}

fn cstr_intern(s: &str) -> u64 {
    static INTERNED: LazyLock<Mutex<HashMap<String, usize>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
    let mut g = INTERNED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(&ptr) = g.get(s) {
        return ptr as u64;
    }
    let leaked = Box::leak(format!("{s}\0").into_boxed_str());
    let ptr = leaked.as_ptr() as usize;
    g.insert(s.to_string(), ptr);
    ptr as u64
}

static SIGS: LazyLock<Mutex<HashMap<u64, ParsedSig>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn make_sig_obj(types: &str) -> u64 {
    let parsed = parse_objc_sig(types);
    let obj = unsafe { objc::msg_send(class("NSMethodSignature"), "alloc", &[]) };
    let obj = unsafe { objc::msg_send(obj, "init", &[]) };
    SIGS.lock().unwrap_or_else(|e| e.into_inner()).insert(obj, parsed);
    autorelease(obj)
}

unsafe extern "C" fn ns_method_sig(this: u64, _: u64, sel: u64) -> u64 {
    if this == 0 || sel == 0 {
        return 0;
    }
    if let Some((_, enc)) = objc::find_method_info(this, sel) {
        let enc = if enc.is_empty() { "@@:".to_string() } else { enc };
        return make_sig_obj(&enc);
    }
    0
}

unsafe extern "C" fn ns_inst_method_sig(cls: u64, _: u64, sel: u64) -> u64 {
    if cls == 0 || sel == 0 {
        return 0;
    }
    if let Some((_, enc)) = objc::find_instance_method_info(cls, sel) {
        let enc = if enc.is_empty() { "@@:".to_string() } else { enc };
        return make_sig_obj(&enc);
    }
    0
}

unsafe extern "C" fn sig_with(_c: u64, _: u64, types: *const i8) -> u64 {
    if types.is_null() {
        return 0;
    }
    let t = unsafe { std::ffi::CStr::from_ptr(types) }.to_string_lossy();
    if t.is_empty() {
        return 0;
    }
    make_sig_obj(&t)
}
unsafe extern "C" fn sig_ret(this: u64, _: u64) -> u64 {
    let g = SIGS.lock().unwrap_or_else(|e| e.into_inner());
    let s = g.get(&this).map(|p| p.ret.as_str()).unwrap_or("v");
    cstr_intern(s)
}
unsafe extern "C" fn sig_ret_len(this: u64, _: u64) -> u64 {
    let g = SIGS.lock().unwrap_or_else(|e| e.into_inner());
    g.get(&this).map(|p| objc_type_size(&p.ret) as u64).unwrap_or(0)
}
unsafe extern "C" fn sig_frame_len(this: u64, _: u64) -> u64 {
    let g = SIGS.lock().unwrap_or_else(|e| e.into_inner());
    g.get(&this)
        .map(|p| p.args.iter().map(|a| objc_type_size(a).max(8) as u64).sum())
        .unwrap_or(16)
}
unsafe extern "C" fn sig_oneway(this: u64, _: u64) -> u64 {
    let g = SIGS.lock().unwrap_or_else(|e| e.into_inner());
    u64::from(g.get(&this).map(|p| p.oneway).unwrap_or(false))
}
unsafe extern "C" fn sig_n(this: u64, _: u64) -> u64 {
    SIGS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|p| p.args.len() as u64).unwrap_or(2)
}
unsafe extern "C" fn sig_arg(this: u64, _: u64, idx: u64) -> u64 {
    let g = SIGS.lock().unwrap_or_else(|e| e.into_inner());
    let s = g.get(&this).and_then(|p| p.args.get(idx as usize)).map(|a| a.as_str()).unwrap_or("@");
    cstr_intern(s)
}

fn sig_arg_type(sig: u64, idx: usize) -> Option<String> {
    if sig == 0 {
        return None;
    }
    SIGS.lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&sig)
        .and_then(|p| p.args.get(idx).cloned())
}

fn sig_ret_type(sig: u64) -> Option<String> {
    if sig == 0 {
        return None;
    }
    SIGS.lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&sig)
        .map(|p| p.ret.clone())
}

fn is_objc_object_enc(enc: &str) -> bool {
    let s = enc.trim_start_matches(|c| matches!(c, 'r' | 'n' | 'N' | 'o' | 'O' | 'R' | 'V' | 'A' | 'j'));
    s.starts_with('@')
}

unsafe fn read_typed_u64(ptr: *const u8, enc: Option<&str>) -> u64 {
    let sz = enc.map(objc_type_size).unwrap_or(8).min(8);
    if sz == 0 {
        return 0;
    }
    let s = enc
        .unwrap_or("Q")
        .trim_start_matches(|c| matches!(c, 'r' | 'n' | 'N' | 'o' | 'O' | 'R' | 'V' | 'A' | 'j'));
    match (sz, s.as_bytes().first().copied()) {
        (1, Some(b'c')) => (unsafe { *(ptr as *const i8) }) as i64 as u64,
        (1, _) => (unsafe { *ptr }) as u64,
        (2, Some(b's')) => (unsafe { *(ptr as *const i16) }) as i64 as u64,
        (2, _) => (unsafe { *(ptr as *const u16) }) as u64,
        (4, Some(b'i')) => (unsafe { *(ptr as *const i32) }) as i64 as u64,
        (4, _) => (unsafe { *(ptr as *const u32) }) as u64,
        _ => {
            let mut val = 0u64;
            unsafe {
                std::ptr::copy_nonoverlapping(ptr, &mut val as *mut u64 as *mut u8, sz);
            }
            val
        }
    }
}

unsafe fn write_typed_u64(ptr: *mut u8, val: u64, enc: Option<&str>) {
    let sz = enc.map(objc_type_size).unwrap_or(8).min(8);
    if sz == 0 {
        return;
    }
    let bytes = val.to_ne_bytes();
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, sz);
    }
}

unsafe extern "C" fn inv_with(_c: u64, _: u64, sig: u64) -> u64 {
    if sig == 0 {
        return 0;
    }
    let nargs = SIGS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&sig)
        .map(|p| p.args.len().saturating_sub(2))
        .unwrap_or(0);
    let obj = unsafe { objc::msg_send(class("NSInvocation"), "alloc", &[]) };
    let obj = unsafe { objc::msg_send(obj, "init", &[]) };
    objc::retain_object(sig);
    INVS.lock().unwrap_or_else(|e| e.into_inner()).insert(
        obj,
        Inv { sig, target: 0, sel: 0, args: vec![0; nargs], ret: 0, retained: false },
    );
    autorelease(obj)
}
fn with_inv(this: u64, f: impl FnOnce(&mut Inv)) {
    let mut g = INVS.lock().unwrap_or_else(|e| e.into_inner());
    let e = g.entry(this).or_insert(Inv {
        sig: 0,
        target: 0,
        sel: 0,
        args: Vec::new(),
        ret: 0,
        retained: false,
    });
    f(e);
}
unsafe extern "C" fn inv_method_sig(this: u64, _: u64) -> u64 {
    INVS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|i| i.sig).unwrap_or(0)
}
unsafe extern "C" fn inv_args_retained(this: u64, _: u64) -> u64 {
    u64::from(INVS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|i| i.retained).unwrap_or(false))
}
unsafe extern "C" fn inv_retain_args(this: u64, _: u64) {
    let to_retain: Vec<u64> = {
        let mut g = INVS.lock().unwrap_or_else(|e| e.into_inner());
        let Some(inv) = g.get_mut(&this) else { return };
        if inv.retained {
            return;
        }
        inv.retained = true;
        let mut objs = Vec::new();
        if inv.target != 0 {
            objs.push(inv.target);
        }
        let sig = inv.sig;
        for (idx, &val) in inv.args.iter().enumerate() {
            if val != 0 && sig_arg_type(sig, idx + 2).as_deref().is_some_and(is_objc_object_enc) {
                objs.push(val);
            }
        }
        objs
    };
    for obj in to_retain {
        objc::retain_object(obj);
    }
}
unsafe extern "C" fn inv_set_target(this: u64, _: u64, t: u64) { with_inv(this, |i| i.target = t); }
unsafe extern "C" fn inv_target(this: u64, _: u64) -> u64 {
    INVS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|i| i.target).unwrap_or(0)
}
unsafe extern "C" fn inv_set_sel(this: u64, _: u64, s: u64) { with_inv(this, |i| i.sel = s); }
unsafe extern "C" fn inv_sel(this: u64, _: u64) -> u64 {
    INVS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|i| i.sel).unwrap_or(0)
}
unsafe extern "C" fn inv_set_arg(this: u64, _: u64, ptr: *const u8, idx: u64) {
    if ptr.is_null() { return; }
    let sig = INVS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|i| i.sig).unwrap_or(0);
    let enc = sig_arg_type(sig, idx as usize);
    let v = unsafe { read_typed_u64(ptr, enc.as_deref()) };
    let need_retain = with_inv_ret(this, |i| {
        if idx == 0 {
            i.target = v;
        } else if idx == 1 {
            i.sel = v;
        } else {
            let at = idx as usize - 2;
            if i.args.len() <= at {
                i.args.resize(at + 1, 0);
            }
            i.args[at] = v;
        }
        i.retained && v != 0 && (idx == 0 || enc.as_deref().is_some_and(is_objc_object_enc))
    });
    if need_retain {
        objc::retain_object(v);
    }
}
fn with_inv_ret<R>(this: u64, f: impl FnOnce(&mut Inv) -> R) -> R {
    let mut g = INVS.lock().unwrap_or_else(|e| e.into_inner());
    let e = g.entry(this).or_insert(Inv {
        sig: 0,
        target: 0,
        sel: 0,
        args: Vec::new(),
        ret: 0,
        retained: false,
    });
    f(e)
}
unsafe extern "C" fn inv_get_arg(this: u64, _: u64, ptr: *mut u8, idx: u64) {
    if ptr.is_null() { return; }
    let (sig, v) = {
        let g = INVS.lock().unwrap_or_else(|e| e.into_inner());
        g.get(&this)
            .map(|i| {
                let v = if idx == 0 {
                    i.target
                } else if idx == 1 {
                    i.sel
                } else {
                    i.args.get(idx as usize - 2).copied().unwrap_or(0)
                };
                (i.sig, v)
            })
            .unwrap_or((0, 0))
    };
    let enc = sig_arg_type(sig, idx as usize);
    unsafe { write_typed_u64(ptr, v, enc.as_deref()) };
}
unsafe extern "C" fn inv_get_ret(this: u64, _: u64, ptr: *mut u8) {
    if ptr.is_null() { return; }
    let (sig, v) = {
        let g = INVS.lock().unwrap_or_else(|e| e.into_inner());
        g.get(&this).map(|i| (i.sig, i.ret)).unwrap_or((0, 0))
    };
    let enc = sig_ret_type(sig);
    unsafe { write_typed_u64(ptr, v, enc.as_deref()) };
}
unsafe extern "C" fn inv_set_ret(this: u64, _: u64, ptr: *const u8) {
    if ptr.is_null() { return; }
    let sig = INVS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|i| i.sig).unwrap_or(0);
    let enc = sig_ret_type(sig);
    let v = unsafe { read_typed_u64(ptr, enc.as_deref()) };
    with_inv(this, |i| i.ret = v);
}
fn do_invoke(this: u64) {
    let (target, sel, args) = {
        let g = INVS.lock().unwrap_or_else(|e| e.into_inner());
        let Some(i) = g.get(&this) else { return };
        (i.target, i.sel, i.args.clone())
    };
    if target == 0 || sel == 0 { return; }
    let ret = unsafe { objc::msg_send_sel(target, sel, &args) };
    with_inv(this, |i| i.ret = ret);
}
unsafe extern "C" fn inv_invoke(this: u64, _: u64) { do_invoke(this); }
unsafe extern "C" fn inv_invoke_with(this: u64, _: u64, t: u64) {
    with_inv(this, |i| i.target = t);
    do_invoke(this);
}

unsafe extern "C" fn proxy_retain(this: u64, _: u64) -> u64 { objc::root_retain(this) }
unsafe extern "C" fn proxy_release(this: u64, _: u64) { objc::root_release(this); }
unsafe extern "C" fn proxy_autorelease(this: u64, _: u64) -> u64 { objc::root_autorelease(this) }
unsafe extern "C" fn proxy_alloc(cls: u64, _: u64) -> u64 { objc::alloc_object(cls) }
unsafe extern "C" fn proxy_init(this: u64, _: u64) -> u64 { this }
unsafe extern "C" fn proxy_sig(_this: u64, _: u64, _sel: u64) -> u64 {
    unsafe { sig_with(class("NSMethodSignature"), 0, c"@@:@@".as_ptr()) }
}
unsafe extern "C" fn proxy_forward(this: u64, _: u64, _inv: u64) {
    // Subclasses replace this. The base proxy does not understand the message.
    let _ = this;
}
unsafe extern "C" fn proxy_fwd_target(_this: u64, _: u64, _sel: u64) -> u64 { 0 }

fn oset(this: u64) -> std::sync::MutexGuard<'static, HashMap<u64, OrdSet>> {
    let _ = this;
    SETS.lock().unwrap_or_else(|e| e.into_inner())
}
unsafe extern "C" fn oset_empty(cls: u64, _: u64) -> u64 {
    let o = unsafe { objc::msg_send(cls, "alloc", &[]) };
    autorelease(unsafe { objc::msg_send(o, "init", &[]) })
}
unsafe extern "C" fn oset_init(this: u64, _: u64) -> u64 {
    oset(this).insert(this, OrdSet { items: Vec::new() });
    this
}
unsafe extern "C" fn oset_one(cls: u64, _: u64, obj: u64) -> u64 {
    let o = unsafe { objc::msg_send(cls, "alloc", &[]) };
    let o = unsafe { objc::msg_send(o, "init", &[]) };
    if obj != 0 { oset_add(o, 0, obj); }
    autorelease(o)
}
unsafe extern "C" fn oset_from(cls: u64, _: u64, arr: u64) -> u64 {
    let o = unsafe { objc::msg_send(cls, "alloc", &[]) };
    let o = unsafe { objc::msg_send(o, "init", &[]) };
    let n = bridge::arr_count(arr as _);
    for i in 0..n {
        oset_add(o, 0, bridge::arr_get(arr as _, i) as u64);
    }
    autorelease(o)
}
unsafe extern "C" fn oset_count(this: u64, _: u64) -> u64 {
    oset(this).get(&this).map(|s| s.items.len() as u64).unwrap_or(0)
}
unsafe extern "C" fn oset_at(this: u64, _: u64, i: u64) -> u64 {
    oset(this).get(&this).and_then(|s| s.items.get(i as usize).copied()).unwrap_or(0)
}
fn oset_eq(a: u64, b: u64) -> bool {
    a == b || (a != 0 && b != 0 && (unsafe { objc::msg_send(a, "isEqual:", &[b]) } & 0xff) != 0)
}
fn oset_items_of(obj: u64) -> Vec<u64> {
    if obj == 0 {
        return Vec::new();
    }
    if let Some(items) = oset(obj).get(&obj).map(|s| s.items.clone()) {
        return items;
    }
    // Fallback for generic NSSet / NSArray / bridged ordered sets
    let arr = unsafe { objc::msg_send(obj, "allObjects", &[]) };
    let src = if arr != 0 { arr } else { obj };
    let n = unsafe { objc::msg_send(src, "count", &[]) } as usize;
    let mut out = Vec::with_capacity(n.min(4096));
    for i in 0..n.min(4096) {
        out.push(unsafe { objc::msg_send(src, "objectAtIndex:", &[i as u64]) });
    }
    out
}
unsafe extern "C" fn oset_has(this: u64, _: u64, obj: u64) -> u64 {
    let items = oset(this).get(&this).map(|s| s.items.clone()).unwrap_or_default();
    u64::from(items.iter().any(|&x| oset_eq(x, obj)))
}
unsafe extern "C" fn oset_index_of(this: u64, _: u64, obj: u64) -> u64 {
    let items = oset(this).get(&this).map(|s| s.items.clone()).unwrap_or_default();
    items.iter().position(|&x| oset_eq(x, obj)).map(|i| i as u64).unwrap_or(u64::MAX)
}
unsafe extern "C" fn oset_first(this: u64, _: u64) -> u64 {
    oset(this).get(&this).and_then(|s| s.items.first().copied()).unwrap_or(0)
}
unsafe extern "C" fn oset_last(this: u64, _: u64) -> u64 {
    oset(this).get(&this).and_then(|s| s.items.last().copied()).unwrap_or(0)
}
unsafe extern "C" fn oset_is_equal(this: u64, _: u64, other: u64) -> u64 {
    if this == other { return 1; }
    if other == 0 { return 0; }
    let a = oset_items_of(this);
    let b = oset_items_of(other);
    if a.len() != b.len() { return 0; }
    u64::from(a.iter().zip(b.iter()).all(|(&x, &y)| oset_eq(x, y)))
}
unsafe extern "C" fn oset_is_subset_oset(this: u64, _: u64, other: u64) -> u64 {
    let a = oset_items_of(this);
    let b = oset_items_of(other);
    u64::from(a.iter().all(|&x| b.iter().any(|&y| oset_eq(x, y))))
}
unsafe extern "C" fn oset_intersects_oset(this: u64, _: u64, other: u64) -> u64 {
    let a = oset_items_of(this);
    let b = oset_items_of(other);
    u64::from(a.iter().any(|&x| b.iter().any(|&y| oset_eq(x, y))))
}
unsafe extern "C" fn oset_is_subset_set(this: u64, cmd: u64, other: u64) -> u64 {
    oset_is_subset_oset(this, cmd, other)
}
unsafe extern "C" fn oset_intersects_set(this: u64, cmd: u64, other: u64) -> u64 {
    oset_intersects_oset(this, cmd, other)
}
unsafe extern "C" fn oset_init_cap(this: u64, cmd: u64, _cap: u64) -> u64 {
    oset_init(this, cmd)
}
unsafe extern "C" fn oset_init_array(this: u64, cmd: u64, arr: u64) -> u64 {
    let s = oset_init(this, cmd);
    oset_add_array(s, 0, arr);
    s
}
unsafe extern "C" fn oset_init_oset(this: u64, cmd: u64, other: u64) -> u64 {
    let s = oset_init(this, cmd);
    for item in oset_items_of(other) {
        oset_add(s, 0, item);
    }
    s
}
unsafe extern "C" fn oset_init_set(this: u64, cmd: u64, set_obj: u64) -> u64 {
    oset_init_oset(this, cmd, set_obj)
}
unsafe extern "C" fn oset_from_oset(cls: u64, _: u64, other: u64) -> u64 {
    let inst = unsafe { objc::msg_send(cls, "alloc", &[]) };
    autorelease(oset_init_oset(inst, 0, other))
}
unsafe extern "C" fn oset_from_set(cls: u64, _: u64, set_obj: u64) -> u64 {
    let inst = unsafe { objc::msg_send(cls, "alloc", &[]) };
    autorelease(oset_init_set(inst, 0, set_obj))
}
unsafe extern "C" fn oset_set(this: u64, _: u64) -> u64 {
    let arr = oset_array(this, 0);
    unsafe { objc::msg_send(class("NSSet"), "setWithArray:", &[arr]) }
}
unsafe extern "C" fn oset_copy(this: u64, _: u64, _zone: u64) -> u64 {
    let inst = unsafe { objc::msg_send(class("NSOrderedSet"), "alloc", &[]) };
    oset_init_oset(inst, 0, this)
}
unsafe extern "C" fn oset_mut_copy(this: u64, _: u64, _zone: u64) -> u64 {
    let inst = unsafe { objc::msg_send(class("NSMutableOrderedSet"), "alloc", &[]) };
    oset_init_oset(inst, 0, this)
}
unsafe extern "C" fn oset_add_array(this: u64, _: u64, arr: u64) {
    if arr == 0 { return; }
    let n = unsafe { objc::msg_send(arr, "count", &[]) } as usize;
    for i in 0..n {
        let obj = unsafe { objc::msg_send(arr, "objectAtIndex:", &[i as u64]) };
        oset_add(this, 0, obj);
    }
}
unsafe extern "C" fn oset_replace_at(this: u64, _: u64, idx: u64, obj: u64) {
    if obj == 0 { return; }
    let mut g = oset(this);
    if let Some(s) = g.get_mut(&this) {
        if (idx as usize) < s.items.len() {
            objc::root_retain(obj);
            let old = std::mem::replace(&mut s.items[idx as usize], obj);
            objc::root_release(old);
        }
    }
}
unsafe extern "C" fn oset_remove_all(this: u64, _: u64) {
    let mut g = oset(this);
    if let Some(s) = g.get_mut(&this) {
        for obj in s.items.drain(..) {
            objc::root_release(obj);
        }
    }
}
unsafe extern "C" fn oset_union(this: u64, _: u64, other: u64) {
    for item in oset_items_of(other) {
        oset_add(this, 0, item);
    }
}
unsafe extern "C" fn oset_intersect(this: u64, _: u64, other: u64) {
    let other_items = oset_items_of(other);
    let cur = oset_items_of(this);
    for item in cur {
        if !other_items.iter().any(|&y| oset_eq(item, y)) {
            oset_remove(this, 0, item);
        }
    }
}
unsafe extern "C" fn oset_minus(this: u64, _: u64, other: u64) {
    for item in oset_items_of(other) {
        oset_remove(this, 0, item);
    }
}
unsafe extern "C" fn oset_array(this: u64, _: u64) -> u64 {
    let items = oset(this).get(&this).map(|s| s.items.clone()).unwrap_or_default();
    let cf: Vec<bridge::Obj> = items.iter().map(|v| *v as bridge::Obj).collect();
    autorelease(stamp(bridge::arr_new(&cf, false) as u64, class("NSArray")))
}
unsafe extern "C" fn oset_add(this: u64, _: u64, obj: u64) {
    if obj == 0 { return; }
    let mut g = oset(this);
    let s = g.entry(this).or_insert(OrdSet { items: Vec::new() });
    if !s.items.contains(&obj) {
        objc::root_retain(obj);
        s.items.push(obj);
    }
}
unsafe extern "C" fn oset_insert(this: u64, _: u64, obj: u64, idx: u64) {
    if obj == 0 { return; }
    let mut g = oset(this);
    let s = g.entry(this).or_insert(OrdSet { items: Vec::new() });
    if s.items.contains(&obj) { return; }
    objc::root_retain(obj);
    let i = (idx as usize).min(s.items.len());
    s.items.insert(i, obj);
}
unsafe extern "C" fn oset_remove(this: u64, _: u64, obj: u64) {
    let mut g = oset(this);
    if let Some(s) = g.get_mut(&this) {
        if let Some(i) = s.items.iter().position(|v| *v == obj) {
            s.items.remove(i);
            objc::root_release(obj);
        }
    }
}
unsafe extern "C" fn oset_remove_at(this: u64, _: u64, idx: u64) {
    let mut g = oset(this);
    if let Some(s) = g.get_mut(&this) {
        if (idx as usize) < s.items.len() {
            let obj = s.items.remove(idx as usize);
            objc::root_release(obj);
        }
    }
}

fn cache_evict_if_needed(c: &mut Cache) {
    while (c.limit > 0 && c.order.len() > c.limit) || (c.cost_limit > 0 && c.total_cost > c.cost_limit && !c.order.is_empty()) {
        let k = c.order.remove(0);
        if let Some((v, cost)) = c.map.remove(&k) {
            c.total_cost = c.total_cost.saturating_sub(cost);
            objc::root_release(v);
            objc::root_release(k);
        }
    }
}

unsafe extern "C" fn cache_init(this: u64, _: u64) -> u64 {
    CACHES.lock().unwrap_or_else(|e| e.into_inner()).insert(this, Cache::default());
    this
}
unsafe extern "C" fn cache_set(this: u64, cmd: u64, obj: u64, key: u64) {
    cache_set_cost(this, cmd, obj, key, 0);
}
unsafe extern "C" fn cache_set_cost(this: u64, _: u64, obj: u64, key: u64, cost: u64) {
    if key == 0 || obj == 0 { return; }
    let cost = cost as usize;
    let mut g = CACHES.lock().unwrap_or_else(|e| e.into_inner());
    let c = g.entry(this).or_default();
    if let Some((old, old_cost)) = c.map.insert(key, (obj, cost)) {
        c.total_cost = c.total_cost.saturating_sub(old_cost).saturating_add(cost);
        objc::root_release(old);
    } else {
        objc::root_retain(key);
        c.order.push(key);
        c.total_cost = c.total_cost.saturating_add(cost);
    }
    objc::root_retain(obj);
    cache_evict_if_needed(c);
}
unsafe extern "C" fn cache_get(this: u64, _: u64, key: u64) -> u64 {
    CACHES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).and_then(|c| c.map.get(&key).map(|(v, _)| *v)).unwrap_or(0)
}
unsafe extern "C" fn cache_del(this: u64, _: u64, key: u64) {
    let mut g = CACHES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(c) = g.get_mut(&this) {
        if let Some((v, cost)) = c.map.remove(&key) {
            c.total_cost = c.total_cost.saturating_sub(cost);
            objc::root_release(v);
            objc::root_release(key);
            c.order.retain(|k| *k != key);
        }
    }
}
unsafe extern "C" fn cache_clear(this: u64, _: u64) {
    let mut g = CACHES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(c) = g.get_mut(&this) {
        for (k, (v, _)) in c.map.drain() {
            objc::root_release(k);
            objc::root_release(v);
        }
        c.order.clear();
        c.total_cost = 0;
    }
}
unsafe extern "C" fn cache_limit(this: u64, _: u64, n: u64) {
    let mut g = CACHES.lock().unwrap_or_else(|e| e.into_inner());
    let c = g.entry(this).or_default();
    c.limit = n as usize;
    cache_evict_if_needed(c);
}
unsafe extern "C" fn cache_limit_get(this: u64, _: u64) -> u64 {
    CACHES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|c| c.limit as u64).unwrap_or(0)
}
unsafe extern "C" fn cache_cost_limit(this: u64, _: u64, n: u64) {
    let mut g = CACHES.lock().unwrap_or_else(|e| e.into_inner());
    let c = g.entry(this).or_default();
    c.cost_limit = n as usize;
    cache_evict_if_needed(c);
}
unsafe extern "C" fn cache_cost_limit_get(this: u64, _: u64) -> u64 {
    CACHES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|c| c.cost_limit as u64).unwrap_or(0)
}
unsafe extern "C" fn cache_set_name(this: u64, _: u64, name: u64) {
    let mut g = CACHES.lock().unwrap_or_else(|e| e.into_inner());
    let c = g.entry(this).or_default();
    if c.name != 0 {
        objc::root_release(c.name);
    }
    if name != 0 {
        objc::root_retain(name);
    }
    c.name = name;
}
unsafe extern "C" fn cache_name(this: u64, _: u64) -> u64 {
    let n = CACHES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|c| c.name).unwrap_or(0);
    if n != 0 { n } else { autorelease(bridge::str_new("", false) as u64) }
}
unsafe extern "C" fn cache_set_delegate(this: u64, _: u64, del: u64) {
    CACHES.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().delegate = del;
}
unsafe extern "C" fn cache_delegate(this: u64, _: u64) -> u64 {
    CACHES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|c| c.delegate).unwrap_or(0)
}
unsafe extern "C" fn cache_set_evicts(this: u64, _: u64, v: u8) {
    CACHES.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().evicts_discarded = v != 0;
}
unsafe extern "C" fn cache_evicts(this: u64, _: u64) -> u8 {
    CACHES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|c| c.evicts_discarded as u8).unwrap_or(1)
}

struct IsoState {
    opts: u64,
    tz: u64,
}
static ISO_FMT: std::sync::LazyLock<Mutex<HashMap<u64, IsoState>>> = std::sync::LazyLock::new(Default::default);
const ISO_DEFAULT_OPTS: u64 = 1907; // NSISO8601DateFormatWithInternetDateTime

unsafe extern "C" fn iso_init(this: u64, _: u64) -> u64 {
    ISO_FMT.lock().unwrap_or_else(|e| e.into_inner()).insert(this, IsoState { opts: ISO_DEFAULT_OPTS, tz: 0 });
    this
}
unsafe extern "C" fn iso_opts(this: u64, _: u64) -> u64 {
    ISO_FMT.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.opts).unwrap_or(ISO_DEFAULT_OPTS)
}
unsafe extern "C" fn iso_set_opts(this: u64, _: u64, opts: u64) {
    ISO_FMT.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_insert(IsoState { opts: ISO_DEFAULT_OPTS, tz: 0 }).opts = opts;
}
unsafe extern "C" fn iso_tz(this: u64, _: u64) -> u64 {
    let tz = ISO_FMT.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.tz).unwrap_or(0);
    if tz != 0 {
        tz
    } else {
        unsafe { objc::msg_send(class("NSTimeZone"), "timeZoneWithAbbreviation:", &[ns("UTC")]) }
    }
}
unsafe extern "C" fn iso_set_tz(this: u64, _: u64, tz: u64) {
    if tz != 0 { objc::retain_object(tz); }
    let old = ISO_FMT.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_insert(IsoState { opts: ISO_DEFAULT_OPTS, tz: 0 }).tz;
    ISO_FMT.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this).unwrap().tz = tz;
    if old != 0 && old != tz { objc::root_release(old); }
}
unsafe extern "C" fn iso_string(this: u64, _: u64, date: u64) -> u64 {
    let opts = ISO_FMT.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.opts).unwrap_or(ISO_DEFAULT_OPTS);
    let abs = bridge::date_abs(date as _);
    let unix_f = abs + 978307200.0;
    let unix = unix_f.floor() as i64;
    let ms = ((unix_f - unix as f64) * 1000.0).round().clamp(0.0, 999.0) as u64;
    let days = unix.div_euclid(86400);
    let tod = unix.rem_euclid(86400) as u64;
    let (y, m, d) = civil(days);
    if (opts & (1 << 11)) != 0 {
        ns(&format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{ms:03}Z", tod / 3600, (tod % 3600) / 60, tod % 60))
    } else {
        ns(&format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", tod / 3600, (tod % 3600) / 60, tod % 60))
    }
}
unsafe extern "C" fn iso_date(_this: u64, _: u64, s: u64) -> u64 {
    let t = text(s);
    let b = t.as_bytes();
    if b.len() < 10 { return 0; }
    let y: i64 = std::str::from_utf8(&b[0..4]).ok().and_then(|s| s.parse().ok()).unwrap_or(2001);
    let m: i64 = std::str::from_utf8(&b.get(5..7).unwrap_or(&[])).ok().and_then(|s| s.parse().ok()).unwrap_or(1);
    let d: i64 = std::str::from_utf8(&b.get(8..10).unwrap_or(&[])).ok().and_then(|s| s.parse().ok()).unwrap_or(1);
    let (hh, mm, ss) = if b.len() >= 19 {
        let hh = std::str::from_utf8(&b[11..13]).ok().and_then(|s| s.parse().ok()).unwrap_or(0);
        let mm = std::str::from_utf8(&b[14..16]).ok().and_then(|s| s.parse().ok()).unwrap_or(0);
        let ss = std::str::from_utf8(&b[17..19]).ok().and_then(|s| s.parse().ok()).unwrap_or(0);
        (hh, mm, ss)
    } else { (0, 0, 0) };
    let days = days_from(y, m, d);
    let unix = days * 86400 + hh * 3600 + mm * 60 + ss;
    autorelease(stamp(bridge::date_new(unix as f64 - 978307200.0) as u64, class("NSDate")))
}

fn civil(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy as i64 - (153 * mp + 2) as i64 / 5 + 1;
    let m = if mp < 10 { mp as i64 + 3 } else { mp as i64 - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m, d)
}
fn days_from(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy as u64;
    era * 146097 + doe as i64 - 719468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordered_set_keeps_first_order() {
        register();
        let s = unsafe { oset_empty(class("NSMutableOrderedSet"), 0) };
        // oset_empty autoreleases an inited object; use the side table via a fresh init.
        let raw = unsafe { objc::msg_send(class("NSMutableOrderedSet"), "alloc", &[]) };
        let raw = unsafe { oset_init(raw, 0) };
        let a = ns_kept("a");
        let b = ns_kept("b");
        unsafe { oset_add(raw, 0, a); oset_add(raw, 0, b); oset_add(raw, 0, a); }
        assert_eq!(unsafe { oset_count(raw, 0) }, 2);
        assert_eq!(unsafe { oset_at(raw, 0, 0) }, a);
        assert_eq!(unsafe { oset_at(raw, 0, 1) }, b);
        let _ = s;
    }

    #[test]
    fn iso_round_trip_date() {
        register();
        let fmt = unsafe { iso_init(1, 0) };
        let date = unsafe { iso_date(fmt, 0, ns_kept("2020-01-02T03:04:05Z")) };
        let back = text(unsafe { iso_string(fmt, 0, date) });
        assert_eq!(back, "2020-01-02T03:04:05Z");
    }
}
