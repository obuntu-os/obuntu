//! Context groups, contexts and the lifetime of the values handed to apps.
//!
//! A `JSValueRef` is either an immediate (int32, double, null, undefined, booleans are encoded in
//! the word) or the address of a `Cell` owned by the group. A cell holds one counted QuickJS
//! reference per distinct heap value. Cells are released by `Group::collect` once the app no
//! longer holds them (see `roots`), when enough have piled up or on `JSGarbageCollect`.
//!
//! One thread at a time runs a group (re-entrant lock). Work that must not happen in the middle
//! of the engine (releasing Objective-C objects from finalizers) is queued and done when the
//! outermost API call returns, as are promise jobs.

use super::api::{js_string, string_units, JSStringRelease, JsStr};
use super::class::{Class, ObjData};
use super::qjs::*;
use super::roots;
use crate::jsobjc::managed::ManagedGraph;
use std::collections::{HashMap, HashSet};
use std::ffi::{c_char, c_int, c_void, CStr};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};

pub type Ref = u64;

pub const REF_NULL: Ref = 2;
pub const REF_UNDEFINED: Ref = 3;
pub const REF_FALSE: Ref = 4;
pub const REF_TRUE: Ref = 5;
const INT_TAG: u64 = 0xFFFE;
const DOUBLE_OFFSET: u64 = 1 << 49;

/// Cells piled up before the first collection; later ones wait until the survivors doubled.
const MIN_CELLS: usize = 10_000;
/// `JSReportExtraMemoryCost` bytes that make a collection worthwhile by themselves.
const EXTRA_COST_LIMIT: usize = 64 << 20;
const MAX_JS_STACK: usize = 1 << 20;
/// Threads with their own bit in `Cell::threads`; the last bit stands for all others.
const OTHER_THREADS: usize = 63;

/// A value handed to the app. Aligned so that a word on the stack identifies it exactly.
#[repr(C, align(32))]
pub struct Cell {
    pub v: JSValue,
    protect: u32,
    /// Threads that were given this ref and have not been seen without it since.
    threads: u64,
}

/// Native work queued by finalizers.
pub enum Deferred {
    ReleaseObject(usize),
    ReleaseBlock(usize),
}

struct ThreadSlot {
    id: u64,
    alive: Arc<AtomicBool>,
}

#[derive(Default)]
struct GroupLock {
    owner: AtomicU64,
    /// Nesting depth; only touched by the owner.
    depth: AtomicUsize,
    waiters: Mutex<usize>,
    released: Condvar,
}

pub struct Group {
    pub rt: *mut JSRuntime,
    /// References from the app plus one per live context.
    rc: AtomicUsize,
    lock: GroupLock,
    by_value: HashMap<u64, *mut Cell>,
    cells: HashSet<usize>,
    next_collection: usize,
    extra_cost: usize,
    collecting: bool,
    /// Refs held in Rust heap memory during a call, where the stack scan cannot see them.
    host_roots: Vec<Ref>,
    threads: Vec<Option<ThreadSlot>>,
    current_thread_bit: u64,
    pub contexts: Vec<*mut Ctx>,
    deferred: Vec<Deferred>,
    /// Unprotects from threads that did not want to wait for the lock.
    late_unprotect: Mutex<Vec<Ref>>,
    pub managed: ManagedGraph,
}

pub struct Ctx {
    pub q: *mut JSContext,
    pub group: *mut Group,
    rc: AtomicUsize,
    pub closed: AtomicBool,
    helpers: JSValue,
    /// Prototype objects carrying the static functions and values of `JSClassRef`s.
    pub class_protos: HashMap<usize, JSValue>,
    /// Constructor and prototype objects of exported Objective-C classes.
    pub objc_classes: HashMap<usize, (JSValue, JSValue)>,
    /// Objective-C object -> its live wrapper in this context (not a counted reference).
    pub wrappers: HashMap<usize, u64>,
    pub name: *mut JsStr,
    pub inspectable: bool,
    /// The `JSContext` object for this context, if one exists (not retained).
    pub objc: AtomicUsize,
}

// ----- the group lock -----

pub struct Guard(*mut Group);

pub unsafe fn enter(c: *mut Ctx) -> Guard {
    unsafe { enter_group((*c).group) }
}

pub unsafe fn enter_group(g: *mut Group) -> Guard {
    let (me, alive) = roots::with_thread(|t| (t.id, t.alive.clone()));
    let lock = unsafe { &(*g).lock };
    if lock.owner.load(Ordering::Acquire) == me {
        lock.depth.fetch_add(1, Ordering::Relaxed);
    } else {
        if lock.owner.compare_exchange(0, me, Ordering::AcqRel, Ordering::Relaxed).is_err() {
            let mut w = lock.waiters.lock().unwrap_or_else(|e| e.into_inner());
            *w += 1;
            while lock.owner.compare_exchange(0, me, Ordering::AcqRel, Ordering::Relaxed).is_err() {
                w = lock.released.wait(w).unwrap_or_else(|e| e.into_inner());
            }
            *w -= 1;
        }
        lock.depth.store(1, Ordering::Relaxed);
        unsafe { (*g).entered(me, alive) };
    }
    let guard = Guard(g);
    unsafe { (*g).collect_if_due() };
    guard
}

impl Drop for Guard {
    fn drop(&mut self) {
        unsafe {
            let g = self.0;
            if (*g).lock.depth.load(Ordering::Relaxed) == 1 {
                (*g).finish_work();
            }
            if (*g).lock.depth.fetch_sub(1, Ordering::Relaxed) == 1 {
                let dead = (*g).rc.load(Ordering::Acquire) == 0;
                let lock = &(*g).lock;
                let w = lock.waiters.lock().unwrap_or_else(|e| e.into_inner());
                lock.owner.store(0, Ordering::Release);
                if *w > 0 {
                    lock.released.notify_one();
                }
                drop(w);
                if dead {
                    destroy_group(g);
                }
            }
        }
    }
}

/// Keeps refs stored in Rust heap memory (argument vectors, conversion tables) alive.
pub struct Rooted {
    g: *mut Group,
    len: usize,
}

impl Rooted {
    pub unsafe fn new(c: *mut Ctx) -> Rooted {
        let g = unsafe { (*c).group };
        Rooted { g, len: unsafe { (&(*g).host_roots).len() } }
    }
    pub fn add(&self, r: Ref) -> Ref {
        unsafe { (&mut (*self.g).host_roots).push(r) };
        r
    }
}

impl Drop for Rooted {
    fn drop(&mut self) {
        unsafe { (&mut (*self.g).host_roots).truncate(self.len) };
    }
}

// ----- groups -----

/// Groups whose runtime could not be freed because something still referenced its objects.
pub static LEAKED_GROUPS: AtomicUsize = AtomicUsize::new(0);

impl Group {
    pub fn create(rc: usize) -> *mut Group {
        let g = Box::into_raw(Box::new(Group {
            rt: unsafe { JS_NewRuntime() },
            rc: AtomicUsize::new(rc),
            lock: GroupLock::default(),
            by_value: HashMap::new(),
            cells: HashSet::new(),
            next_collection: MIN_CELLS,
            extra_cost: 0,
            collecting: false,
            host_roots: Vec::new(),
            threads: Vec::new(),
            current_thread_bit: 0,
            contexts: Vec::new(),
            deferred: Vec::new(),
            late_unprotect: Mutex::new(Vec::new()),
            managed: ManagedGraph::default(),
        }));
        unsafe {
            JS_SetRuntimeOpaque((*g).rt, g as *mut c_void);
            super::class::register_shapes((*g).rt);
        }
        g
    }

    /// First entry of a thread: tell QuickJS about its stack and remember the thread.
    unsafe fn entered(&mut self, id: u64, alive: Arc<AtomicBool>) {
        let limit = match roots::stack_left() {
            Some(left) => MAX_JS_STACK.min(left.saturating_sub(192 << 10)).max(64 << 10),
            None => MAX_JS_STACK,
        };
        unsafe {
            JS_SetMaxStackSize(self.rt, limit);
            JS_UpdateStackTop(self.rt);
        }
        let known = self.threads.iter().position(|t| t.as_ref().is_some_and(|t| t.id == id));
        let slot = known.or_else(|| {
            let s = ThreadSlot { id, alive };
            if let Some(i) = self.threads.iter().position(|t| t.is_none()) {
                self.threads[i] = Some(s);
                return Some(i);
            }
            (self.threads.len() < OTHER_THREADS).then(|| {
                self.threads.push(Some(s));
                self.threads.len() - 1
            })
        });
        self.current_thread_bit = 1 << slot.unwrap_or(OTHER_THREADS);
        let late = std::mem::take(&mut *self.late_unprotect.lock().unwrap_or_else(|e| e.into_inner()));
        for r in late {
            self.unprotect(r);
        }
    }

    /// Promise jobs and queued releases, until neither leads to more.
    unsafe fn finish_work(&mut self) {
        loop {
            while unsafe { JS_IsJobPending(self.rt) } != 0 {
                let mut q: *mut JSContext = std::ptr::null_mut();
                if unsafe { JS_ExecutePendingJob(self.rt, &mut q) } < 0 && !q.is_null() {
                    // An exception escaping a job has no caller to go to.
                    unsafe { free(q, JS_GetException(q)) };
                }
            }
            let work = std::mem::take(&mut self.deferred);
            if work.is_empty() {
                return;
            }
            for w in work {
                match w {
                    Deferred::ReleaseObject(o) => obuntu_abi_objc::runtime::objc_release(o as *mut c_void),
                    Deferred::ReleaseBlock(b) => obuntu_abi_objc::blocks::block_release(b as *mut c_void),
                }
            }
        }
    }

    pub fn defer(&mut self, work: Deferred) {
        self.deferred.push(work);
    }

    pub fn report_extra_cost(&mut self, bytes: usize) {
        self.extra_cost = self.extra_cost.saturating_add(bytes);
    }

    unsafe fn collect_if_due(&mut self) {
        if self.cells.len() > self.next_collection || self.extra_cost > EXTRA_COST_LIMIT {
            unsafe { self.collect() };
        }
    }

    /// Releases every value the app no longer holds.
    #[inline(never)]
    pub unsafe fn collect(&mut self) {
        if self.collecting || self.cells.is_empty() {
            return;
        }
        self.collecting = true;
        self.extra_cost = 0;
        let mut dead_threads = 0u64;
        for (i, slot) in self.threads.iter_mut().enumerate() {
            if slot.as_ref().is_some_and(|t| !t.alive.load(Ordering::Acquire)) {
                dead_threads |= 1 << i;
                *slot = None;
            }
        }
        let me = self.current_thread_bit;
        // Nothing in this frame may hold a cell address (a lowest or highest one to narrow the
        // search, say): the scan would find it here and keep that value alive for good.
        let mut held: HashSet<usize> = self.host_roots.iter().map(|&r| r as usize).collect();
        {
            let cells = &self.cells;
            roots::scan_current_thread(&mut |w| {
                let a = w & !(std::mem::align_of::<Cell>() - 1);
                if is_cell(a as Ref) && cells.contains(&a) {
                    held.insert(a);
                }
            });
        }
        let mut garbage = Vec::new();
        for &a in &self.cells {
            let cell = unsafe { &mut *(a as *mut Cell) };
            cell.threads &= !dead_threads;
            if held.contains(&a) {
                cell.threads |= me;
                continue;
            }
            cell.threads &= !me;
            if cell.protect == 0 && cell.threads == 0 {
                garbage.push(a);
            }
        }
        for &a in &garbage {
            self.cells.remove(&a);
            self.by_value.remove(&unsafe { &*(a as *const Cell) }.v.u);
        }
        // Freeing values runs finalizers, which may call back into this group.
        for a in garbage {
            let cell = unsafe { Box::from_raw(a as *mut Cell) };
            unsafe { free_rt(self.rt, cell.v) };
        }
        self.next_collection = MIN_CELLS.max(self.cells.len() * 2);
        self.collecting = false;
    }

    /// Takes ownership of `v` and gives back a `JSValueRef`.
    pub unsafe fn wrap(&mut self, v: JSValue) -> Ref {
        match v.tag {
            TAG_INT => return (INT_TAG << 48) | (v.u as u32 as u64),
            TAG_FLOAT64 => {
                let bits = if f64::from_bits(v.u).is_nan() { 0x7ff8_0000_0000_0000 } else { v.u };
                return bits.wrapping_add(DOUBLE_OFFSET);
            }
            TAG_NULL => return REF_NULL,
            TAG_UNDEFINED | TAG_UNINITIALIZED | TAG_EXCEPTION => return REF_UNDEFINED,
            TAG_BOOL => return if v.u & 1 != 0 { REF_TRUE } else { REF_FALSE },
            _ => {}
        }
        let counted = has_ref(v);
        if counted {
            if let Some(&c) = self.by_value.get(&v.u) {
                unsafe {
                    free_rt(self.rt, v);
                    (*c).threads |= self.current_thread_bit;
                }
                return c as u64;
            }
        }
        let cell = Box::into_raw(Box::new(Cell { v, protect: 0, threads: self.current_thread_bit }));
        self.cells.insert(cell as usize);
        if counted {
            self.by_value.insert(v.u, cell);
        }
        cell as u64
    }

    pub fn protect(&mut self, r: Ref) {
        if is_cell(r) {
            let c = unsafe { &mut *(r as *mut Cell) };
            c.protect += 1;
            c.threads |= self.current_thread_bit;
        }
    }

    pub fn unprotect(&mut self, r: Ref) {
        if is_cell(r) {
            let c = unsafe { &mut *(r as *mut Cell) };
            c.protect = c.protect.saturating_sub(1);
            c.threads |= self.current_thread_bit;
        }
    }

    /// Unprotects without ever waiting: a thread that is running JavaScript does it later.
    pub unsafe fn unprotect_soon(g: *mut Group, r: Ref) {
        if !is_cell(r) {
            return;
        }
        let me = roots::with_thread(|t| t.id);
        if unsafe { (*g).lock.owner.load(Ordering::Acquire) } == me {
            unsafe { (*g).unprotect(r) };
        } else {
            unsafe { (*g).late_unprotect.lock().unwrap_or_else(|e| e.into_inner()).push(r) };
        }
    }

    #[cfg(test)]
    pub fn cell_count(&self) -> usize {
        self.cells.len()
    }
}

pub unsafe fn retain_group(g: *mut Group) {
    unsafe { (*g).rc.fetch_add(1, Ordering::AcqRel) };
}

pub unsafe fn release_group(g: *mut Group) {
    // The lock is taken so that the last release from inside a callback waits for the call to
    // unwind: `Guard::drop` destroys the group once nothing runs in it.
    let _l = unsafe { enter_group(g) };
    unsafe { (*g).rc.fetch_sub(1, Ordering::AcqRel) };
}

unsafe fn destroy_group(g: *mut Group) {
    let gr = unsafe { &mut *g };
    gr.collecting = true;
    gr.lock.owner.store(roots::with_thread(|t| t.id), Ordering::Release);
    gr.lock.depth.store(2, Ordering::Relaxed); // API calls from finalizers stay nested
    unsafe {
        gr.managed.clear(gr.rt);
        gr.by_value.clear();
        for a in std::mem::take(&mut gr.cells) {
            let cell = Box::from_raw(a as *mut Cell);
            free_rt(gr.rt, cell.v);
        }
        JS_RunGC(gr.rt);
        let mut usage = JSMemoryUsage::default();
        JS_ComputeMemoryUsage(gr.rt, &mut usage);
        if usage.obj_count != 0 {
            // `JS_FreeRuntime` aborts the program if any object is left, so keep the memory.
            LEAKED_GROUPS.fetch_add(1, Ordering::Relaxed);
            eprintln!("[obuntu-mac-aot] JavaScriptCore: {} objects outlived their context group", usage.obj_count);
            return;
        }
        gr.finish_work();
        JS_FreeRuntime(gr.rt);
        gr.finish_work_after_runtime();
        for c in std::mem::take(&mut gr.contexts) {
            drop(Box::from_raw(c));
        }
        drop(Box::from_raw(g));
    }
}

impl Group {
    /// Releases queued while the runtime was freed; there are no jobs any more.
    fn finish_work_after_runtime(&mut self) {
        for w in std::mem::take(&mut self.deferred) {
            match w {
                Deferred::ReleaseObject(o) => obuntu_abi_objc::runtime::objc_release(o as *mut c_void),
                Deferred::ReleaseBlock(b) => obuntu_abi_objc::blocks::block_release(b as *mut c_void),
            }
        }
    }
}

// ----- contexts -----

pub unsafe fn grp(c: *mut Ctx) -> &'static mut Group {
    unsafe { &mut *(*c).group }
}

/// A new context in `g`; its global object behaves like an instance of `class` when given.
pub unsafe fn new_context(g: *mut Group, class: *mut Class) -> *mut Ctx {
    let _l = unsafe { enter_group(g) };
    unsafe {
        let q = JS_NewContext((*g).rt);
        let c = Box::into_raw(Box::new(Ctx {
            q,
            group: g,
            rc: AtomicUsize::new(1),
            closed: AtomicBool::new(false),
            helpers: UNDEFINED,
            class_protos: HashMap::new(),
            objc_classes: HashMap::new(),
            wrappers: HashMap::new(),
            name: std::ptr::null_mut(),
            inspectable: false,
            objc: AtomicUsize::new(0),
        }));
        JS_SetContextOpaque(q, c as *mut c_void);
        (*g).contexts.push(c);
        retain_group(g);
        let src = CString0::new(HELPERS);
        let h = JS_Eval(q, src.ptr(), src.len(), c"<JavaScriptCore>".as_ptr(), EVAL_GLOBAL);
        assert!(is_object(h), "JavaScriptCore helper script failed to compile");
        (*c).helpers = h;
        if !class.is_null() {
            super::class::install_global_class(c, class);
        }
        c
    }
}

pub unsafe fn retain_context(c: *mut Ctx) {
    unsafe { (*c).rc.fetch_add(1, Ordering::AcqRel) };
}

pub unsafe fn release_context(c: *mut Ctx) {
    unsafe {
        if (*c).rc.fetch_sub(1, Ordering::AcqRel) != 1 {
            return;
        }
        let g = (*c).group;
        let _l = enter_group(g);
        (*c).closed.store(true, Ordering::Release);
        (*g).managed.context_closed(c);
        let q = (*c).q;
        free(q, std::mem::replace(&mut (*c).helpers, UNDEFINED));
        super::class::drop_class_protos(c);
        for (_, (ctor, proto)) in std::mem::take(&mut (*c).objc_classes) {
            free(q, ctor);
            free(q, proto);
        }
        JSStringRelease(std::mem::replace(&mut (*c).name, std::ptr::null_mut()));
        JS_FreeContext(q);
        (*g).rc.fetch_sub(1, Ordering::AcqRel);
    }
}

// ----- values -----

fn is_cell(r: Ref) -> bool {
    r > 0xFFFF && r >> 48 == 0
}

/// The value behind a ref (borrowed, not duplicated).
pub unsafe fn decode(r: Ref) -> JSValue {
    if is_cell(r) {
        return unsafe { (*(r as *const Cell)).v };
    }
    match r >> 48 {
        0 => match r {
            REF_NULL => NULL,
            REF_FALSE => FALSE,
            REF_TRUE => TRUE,
            _ => UNDEFINED,
        },
        INT_TAG => int32(r as u32 as i32),
        _ => JSValue { u: r.wrapping_sub(DOUBLE_OFFSET), tag: TAG_FLOAT64 },
    }
}

/// Duplicated JS value for a ref (the caller owns the new reference).
pub unsafe fn dup_ref(r: Ref) -> JSValue {
    unsafe { dup(decode(r)) }
}

/// A ref on the stack for an object that must not be counted (one being finalized or called).
pub struct Borrowed(Cell);

impl Borrowed {
    pub fn new(v: JSValue) -> Borrowed {
        Borrowed(Cell { v, protect: 0, threads: 0 })
    }
    pub fn r(&mut self) -> Ref {
        &mut self.0 as *mut Cell as Ref
    }
}

/// Moves the pending exception into `exc` (or drops it when the caller passed none).
pub unsafe fn take_exception(c: *mut Ctx, exc: *mut Ref) {
    unsafe {
        let e = JS_GetException((*c).q);
        if exc.is_null() {
            free((*c).q, e);
        } else {
            add_error_position(c, e);
            *exc = grp(c).wrap(e);
        }
    }
}

/// `Some(v)`, or `None` after moving the exception `v` stands for into `exc`.
pub unsafe fn ok(c: *mut Ctx, v: JSValue, exc: *mut Ref) -> Option<JSValue> {
    if is_exception(v) {
        unsafe { take_exception(c, exc) };
        return None;
    }
    Some(v)
}

/// `ok`, then hands the value to the app (0 for an exception).
pub unsafe fn give(c: *mut Ctx, v: JSValue, exc: *mut Ref) -> Ref {
    unsafe { ok(c, v, exc).map_or(0, |v| grp(c).wrap(v)) }
}

/// JavaScriptCore puts `line`, `column` and `sourceURL` on the errors it reports; QuickJS only
/// has the position in the first line of `stack` ("    at name (file:line:column)").
unsafe fn add_error_position(c: *mut Ctx, e: JSValue) {
    unsafe {
        let q = (*c).q;
        if JS_IsError(q, e) <= 0 {
            return;
        }
        let stack = JS_GetPropertyStr(q, e, c"stack".as_ptr());
        let text = if is_string(stack) { string_units(c, stack) } else { None };
        free(q, stack);
        if is_exception(stack) {
            free(q, JS_GetException(q));
        }
        let Some(text) = text.map(|u| String::from_utf16_lossy(&u)) else { return };
        let Some((file, line, column)) = text.lines().find_map(parse_position) else { return };
        for (name, v) in [("line", float64(line)), ("column", float64(column))] {
            define_if_missing(c, e, name, v);
        }
        if !file.starts_with('<') {
            let u: Vec<u16> = file.encode_utf16().collect();
            define_if_missing(c, e, "sourceURL", js_string(c, &u));
        }
    }
}

fn parse_position(line: &str) -> Option<(String, f64, f64)> {
    let at = line.trim().strip_prefix("at ")?;
    let place = match (at.rfind('('), at.strip_suffix(')')) {
        (Some(i), Some(s)) => &s[i + 1..],
        _ => at,
    };
    let (rest, column) = place.rsplit_once(':')?;
    let (file, line) = rest.rsplit_once(':')?;
    Some((file.to_owned(), line.parse().ok()?, column.parse().ok()?))
}

unsafe fn define_if_missing(c: *mut Ctx, o: JSValue, name: &str, v: JSValue) {
    unsafe {
        let q = (*c).q;
        let a = JS_NewAtomLen(q, name.as_ptr() as *const c_char, name.len());
        if JS_HasProperty(q, o, a) == 0 {
            JS_DefinePropertyValue(q, o, a, v, PROP_WRITABLE | PROP_CONFIGURABLE);
        } else {
            free(q, v);
        }
        JS_FreeAtom(q, a);
    }
}

// ----- helper functions written in JavaScript -----

/// Evaluated once per context before any app code, so the captured built-ins are the originals.
const HELPERS: &str = r#"(()=>{
 const {getPrototypeOf,keys,defineProperty,getOwnPropertyDescriptor}=Object;
 const call=Function.prototype.call, uncurry=call.bind.bind(call);
 const getTime=uncurry(Date.prototype.getTime), deref=uncurry(WeakRef.prototype.deref);
 const TA=getPrototypeOf(Uint8Array.prototype);
 const tag=uncurry(getOwnPropertyDescriptor(TA,Symbol.toStringTag).get);
 const bufLen=uncurry(getOwnPropertyDescriptor(ArrayBuffer.prototype,'byteLength').get);
 const kinds=['Int8Array','Int16Array','Int32Array','Uint8Array','Uint8ClampedArray','Uint16Array','Uint32Array','Float32Array','Float64Array','ArrayBuffer','','BigInt64Array','BigUint64Array'];
 const O=Object,S=Symbol,E=Error,D=Date,R=RegExp,B=BigInt,W=WeakRef,P=Promise,St=Set;
 return {
  eq:(a,b)=>a==b,
  isdate:(v)=>{try{getTime(v);return true}catch{return false}},
  time:(v)=>getTime(v),
  obj:(v)=>O(v),
  sym:(d)=>d===undefined?S():S(d),
  err:(...a)=>new E(...a),
  date:(...a)=>new D(...a),
  regexp:(...a)=>new R(...a),
  big:(s)=>B(s),
  ta:(v)=>{const n=tag(v);if(n!==undefined){const i=kinds.indexOf(n);return i<0?10:i}try{bufLen(v);return 9}catch{return 10}},
  keys:(o)=>{const r=[],seen=new St();for(let p=o;p!==null&&p!==undefined;p=getPrototypeOf(p))for(const k of keys(p))if(!seen.has(k)){seen.add(k);r.push(k)}return r},
  defprop:(o,k,d)=>{defineProperty(o,k,d)},
  weak:(o)=>new W(o),
  deref:(w)=>deref(w),
  resolved:(v)=>P.resolve(v),
  rejected:(v)=>P.reject(v),
 };
})()"#;

/// Calls one of the helper functions with borrowed arguments; the caller owns the result.
pub unsafe fn helper(c: *mut Ctx, name: &CStr, args: &mut [JSValue]) -> JSValue {
    unsafe {
        let f = JS_GetPropertyStr((*c).q, (*c).helpers, name.as_ptr());
        let r = JS_Call((*c).q, f, UNDEFINED, args.len() as c_int, args.as_mut_ptr());
        free((*c).q, f);
        r
    }
}

/// A NUL-terminated buffer with its length, as `JS_Eval` and `JS_ParseJSON` want it.
pub struct CString0(Vec<u8>);

impl CString0 {
    pub fn new(s: impl Into<Vec<u8>>) -> CString0 {
        let mut v = s.into();
        v.push(0);
        CString0(v)
    }
    pub fn ptr(&self) -> *const c_char {
        self.0.as_ptr() as *const c_char
    }
    pub fn len(&self) -> usize {
        self.0.len() - 1
    }
}

/// The group a finalizer runs in.
pub unsafe fn group_of_runtime(rt: *mut JSRuntime) -> &'static mut Group {
    unsafe { &mut *(JS_GetRuntimeOpaque(rt) as *mut Group) }
}

pub unsafe fn ctx_of(q: *mut JSContext) -> *mut Ctx {
    unsafe { JS_GetContextOpaque(q) as *mut Ctx }
}

/// The native data of an object made by this module, if it is one.
pub unsafe fn native(v: JSValue) -> Option<&'static mut ObjData> {
    unsafe { super::class::obj_data(v) }
}
