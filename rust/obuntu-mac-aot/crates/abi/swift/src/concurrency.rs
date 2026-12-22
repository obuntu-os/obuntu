//! Swift Concurrency runtime (`libswift_Concurrency`): tasks, executors, continuations, and `async let`.

use crate::heap::{is_swift_allocated_object, swift_allocObject, swift_retain, SwiftHeapObject};
use crate::metadata::{
    alloc_nominal_descriptor, metadata_size, register_mangled_type,
    swift_allocateGenericClassMetadata, MetadataResponse, NominalTypeDescriptor, KIND_CLASS,
};
use crate::swiftcc::SwiftFrame;
use obuntu_abi_objc::runtime::{is_objc_instance, objc_retain};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

extern "C" {
    fn malloc(size: usize) -> *mut c_void;
    fn free(ptr: *mut c_void);
}

#[repr(C)]
pub struct SwiftAsyncTask {
    pub header: SwiftHeapObject,
    pub task_id: u64,
    pub flags: usize,
    pub state: AtomicU32, // 0=created, 1=running, 2=completed, 3=cancelled
    pub cancelled: AtomicBool,
    pub resume_fn: Option<extern "C" fn(*mut c_void)>,
    pub context: *mut c_void,
    pub result_type: *const c_void,
}

#[repr(C)]
pub struct AsyncTaskAndContext {
    pub task: *mut c_void,
    pub initial_context: *mut c_void,
}

#[repr(C)]
pub struct CheckedContinuation {
    pub task: *mut c_void,
    pub result_ptr: *mut c_void,
    pub error_ptr: *mut c_void,
    pub resumed: AtomicBool,
    pub is_error: AtomicBool,
    pub on_resume: Option<extern "C" fn(*mut c_void)>,
}

#[repr(C)]
pub struct AsyncLetSlot {
    pub task: *mut c_void,
    pub result_buf: *mut c_void,
    pub finished: AtomicBool,
}

static NEXT_TASK_ID: AtomicU64 = AtomicU64::new(1);
static MAIN_EXECUTOR_QUEUE: OnceLock<Mutex<VecDeque<usize>>> = OnceLock::new();

fn main_queue() -> &'static Mutex<VecDeque<usize>> {
    MAIN_EXECUTOR_QUEUE.get_or_init(|| Mutex::new(VecDeque::new()))
}

thread_local! {
    static CURRENT_TASK: Cell<*mut c_void> = const { Cell::new(std::ptr::null_mut()) };
}

pub extern "C" fn swift_task_getCurrent() -> *mut c_void {
    CURRENT_TASK.with(|c| c.get())
}

static TASK_ALLOCS: OnceLock<Mutex<HashSet<usize>>> = OnceLock::new();

fn task_allocs() -> &'static Mutex<HashSet<usize>> {
    TASK_ALLOCS.get_or_init(|| Mutex::new(HashSet::new()))
}

pub extern "C" fn swift_task_alloc(size: usize) -> *mut c_void {
    let sz = size.max(16);
    let ptr = unsafe { malloc(sz) };
    if !ptr.is_null() {
        unsafe { std::ptr::write_bytes(ptr as *mut u8, 0, sz); }
        task_allocs().lock().unwrap().insert(ptr as usize);
    }
    ptr
}

pub extern "C" fn swift_task_dealloc(ptr: *mut c_void) {
    if !ptr.is_null() && task_allocs().lock().unwrap().remove(&(ptr as usize)) {
        unsafe { free(ptr); }
    }
}

pub extern "C" fn swift_task_create(
    flags: usize,
    _options: *const c_void,
    future_result_type: *const c_void,
    task_fn: *const c_void,
    closure_ctx: *mut c_void,
) -> AsyncTaskAndContext {
    let raw = swift_allocObject(future_result_type, std::mem::size_of::<SwiftAsyncTask>(), 15);
    if raw.is_null() {
        return AsyncTaskAndContext {
            task: std::ptr::null_mut(),
            initial_context: std::ptr::null_mut(),
        };
    }
    let task = raw as *mut SwiftAsyncTask;
    let resume_fn = if task_fn.is_null() {
        None
    } else {
        Some(unsafe { std::mem::transmute::<*const c_void, extern "C" fn(*mut c_void)>(task_fn) })
    };
    let ctx = if closure_ctx.is_null() { swift_task_alloc(64) } else { closure_ctx };
    unsafe {
        (*task).task_id = NEXT_TASK_ID.fetch_add(1, Ordering::Relaxed);
        (*task).flags = flags;
        (*task).state = AtomicU32::new(0);
        (*task).cancelled = AtomicBool::new(false);
        (*task).resume_fn = resume_fn;
        (*task).context = ctx;
        (*task).result_type = future_result_type;
    }
    AsyncTaskAndContext { task: task as *mut c_void, initial_context: ctx }
}

pub extern "C" fn swift_task_create_common(
    flags: usize,
    options: *const c_void,
    future_result_type: *const c_void,
    task_fn: *const c_void,
    closure_ctx: *mut c_void,
    _initial_slab_size: usize,
) -> AsyncTaskAndContext {
    swift_task_create(flags, options, future_result_type, task_fn, closure_ctx)
}

fn run_job(job_addr: usize) {
    let job = job_addr as *mut SwiftAsyncTask;
    if job.is_null() { return; }
    let prev = CURRENT_TASK.with(|c| c.replace(job as *mut c_void));
    unsafe {
        (*job).state.store(1, Ordering::Release);
        if let Some(f) = (*job).resume_fn {
            f((*job).context);
        }
        (*job).state.store(2, Ordering::Release);
    }
    CURRENT_TASK.with(|c| c.set(prev));
}

pub extern "C" fn swift_task_switch(
    context: *mut c_void,
    resume_fn: Option<extern "C" fn(*mut c_void)>,
    _new_executor_first: usize,
    _new_executor_second: usize,
) {
    if let Some(f) = resume_fn {
        f(context);
    }
}

pub extern "C" fn swift_task_enqueueGlobal(job: *mut c_void) {
    if job.is_null() { return; }
    let addr = job as usize;
    let _ = std::thread::Builder::new().name("swift-async".into()).spawn(move || {
        run_job(addr);
    });
}

pub extern "C" fn swift_task_enqueueMainExecutor(job: *mut c_void) {
    if job.is_null() { return; }
    main_queue().lock().unwrap().push_back(job as usize);
}

/// Drain all jobs queued on the Swift main executor, returning how many ran.
pub fn drain_main_executor() -> usize {
    let jobs: Vec<usize> = main_queue().lock().unwrap().drain(..).collect();
    let n = jobs.len();
    for j in jobs {
        run_job(j);
    }
    n
}

pub extern "C" fn swift_task_enqueueGlobalWithDelay(delay_ns: u64, job: *mut c_void) {
    if job.is_null() { return; }
    let addr = job as usize;
    let clamped = delay_ns.min(30_000_000_000);
    let _ = std::thread::Builder::new().name("swift-async-delay".into()).spawn(move || {
        if clamped > 0 {
            std::thread::sleep(Duration::from_nanos(clamped));
        }
        run_job(addr);
    });
}

pub extern "C" fn swift_task_cancel(task: *mut c_void) {
    if !task.is_null() {
        let t = unsafe { &*(task as *const SwiftAsyncTask) };
        t.cancelled.store(true, Ordering::Release);
        t.state.store(3, Ordering::Release);
    }
}

pub extern "C" fn swift_task_isCancelled(task: *mut c_void) -> bool {
    let target = if task.is_null() { swift_task_getCurrent() } else { task };
    if target.is_null() {
        false
    } else {
        unsafe { (*(target as *const SwiftAsyncTask)).cancelled.load(Ordering::Acquire) }
    }
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct SwiftExecutorRef {
    pub identity: usize,
    pub impl_ptr: usize,
}

static MAIN_ACTOR_SINGLETON: [usize; 4] = [0x4d41_494e_4143_5452, 0, 0, 0];
static MAIN_ACTOR_CONFORMANCE: [usize; 4] = [0, 0, 0, 0];
pub static SWIFT_ISA_MASK: usize = 0xffff_ffff_ffff_fff8;

pub extern "C" fn swift_task_getMainExecutor() -> SwiftExecutorRef {
    SwiftExecutorRef { identity: 1, impl_ptr: 0 }
}

pub extern "C" fn swift_task_isCurrentExecutor(_id: usize, _imp: usize) -> bool { true }
pub extern "C" fn swift_task_reportUnexpectedExecutor(_file: *const u8, _flen: isize, _ascii: bool, _line: isize, _exec: SwiftExecutorRef) {}

pub extern "C" fn swift_task_priority_meta(_req: usize) -> crate::metadata::MetadataResponse {
    let m = crate::metadata::swift_getTypeByMangledNameInContext(b"ScP".as_ptr(), 3, std::ptr::null(), std::ptr::null());
    crate::metadata::MetadataResponse { value: m, state: 0 }
}

pub extern "C" fn swift_task_priority_raw_value(prio: u8) -> u8 { prio }

pub extern "C" fn swift_main_actor_meta(_req: usize) -> crate::metadata::MetadataResponse {
    let m = crate::metadata::swift_getTypeByMangledNameInContext(b"ScM".as_ptr(), 3, std::ptr::null(), std::ptr::null());
    crate::metadata::MetadataResponse { value: m, state: 0 }
}

pub extern "C" fn swift_main_actor_shared() -> *const c_void {
    MAIN_ACTOR_SINGLETON.as_ptr() as *const c_void
}

pub fn main_actor_conformance_ptr() -> usize {
    MAIN_ACTOR_CONFORMANCE.as_ptr() as usize
}

pub extern "C" fn swift_actor_unowned_executor(_actor: *const c_void) -> SwiftExecutorRef {
    swift_task_getMainExecutor()
}

pub extern "C" fn swift_getObjectType(obj: *const c_void) -> *const c_void {
    let addr = obj as usize;
    if addr < 0x10000 || addr >= 0x0000_8000_0000_0000 || !addr.is_multiple_of(8) {
        return std::ptr::null();
    }
    if obuntu_abi_objc::runtime::is_objc_instance(obj) {
        let cls = obuntu_abi_objc::runtime::object_getClass(obj);
        if !cls.is_null() {
            let raw_swift = unsafe { (*cls).raw_swift_cls };
            if raw_swift >= 0x10000 && raw_swift < 0x0000_8000_0000_0000 {
                return raw_swift as *const c_void;
            }
            // An Objective-C class is not type metadata; its wrapper is.
            return crate::metadata::swift_getObjCClassMetadata(cls as *const c_void);
        }
    }
    let isa = unsafe { *(obj as *const usize) } & SWIFT_ISA_MASK;
    if isa < 0x10000 || isa >= 0x0000_8000_0000_0000 {
        return std::ptr::null();
    }
    if obuntu_abi_objc::runtime::is_known_objc_class(isa) {
        let raw_swift = unsafe { (*(isa as *const obuntu_abi_objc::runtime::ObjcClass)).raw_swift_cls };
        if raw_swift >= 0x10000 && raw_swift < 0x0000_8000_0000_0000 {
            return raw_swift as *const c_void;
        }
    }
    isa as *const c_void
}

pub extern "C" fn swift_initStaticObject(meta: *const c_void, obj: *mut c_void) -> *mut c_void {
    if !obj.is_null() { unsafe { *(obj as *mut *const c_void) = meta; } }
    obj
}

pub extern "C" fn swift_setDeallocating(_obj: *mut c_void) {}

pub extern "C" fn swift_initStructMetadata(
    meta: *mut c_void,
    layout: usize,
    num_fields: usize,
    types: *const *const c_void,
    offsets: *mut u32,
) {
    crate::metadata::swift_initStructMetadata(meta, layout, num_fields, types, offsets);
}

pub extern "C" fn swift_updateClassMetadata2(
    meta: *mut c_void,
    layout: usize,
    num_fields: usize,
    types: *const *const c_void,
    offsets: *mut usize,
) -> crate::metadata::MetadataResponse {
    crate::metadata::swift_updateClassMetadata2(meta, layout, num_fields, types, offsets)
}
pub extern "C" fn swift_lookUpClassMethod(_meta: *const c_void, _method: *const c_void, _desc: *const c_void) -> *const c_void { std::ptr::null() }
pub extern "C" fn swift_deletedMethodError() -> ! { std::process::abort() }

// --- Continuations ---

pub extern "C" fn swift_continuation_init(cont: *mut CheckedContinuation, _flags: usize) -> *mut c_void {
    if cont.is_null() { return std::ptr::null_mut(); }
    let cur = swift_task_getCurrent();
    unsafe {
        (*cont).task = cur;
        (*cont).resumed = AtomicBool::new(false);
        (*cont).is_error = AtomicBool::new(false);
        (*cont).error_ptr = std::ptr::null_mut();
    }
    cur
}

pub extern "C" fn swift_continuation_resume(cont: *mut CheckedContinuation) {
    if cont.is_null() { return; }
    let c = unsafe { &*cont };
    if !c.resumed.swap(true, Ordering::AcqRel) {
        if let Some(cb) = c.on_resume {
            cb(c.result_ptr);
        }
    }
}

pub extern "C" fn swift_continuation_throwingResume(cont: *mut CheckedContinuation) {
    swift_continuation_resume(cont);
}

pub extern "C" fn swift_continuation_throwingResumeWithError(
    cont: *mut CheckedContinuation,
    err: *mut c_void,
) {
    if cont.is_null() { return; }
    unsafe {
        (*cont).error_ptr = err;
        (*cont).is_error.store(true, Ordering::Release);
    }
    swift_continuation_resume(cont);
}

// --- AsyncLet ---

pub extern "C" fn swift_asyncLet_begin(
    async_let: *mut AsyncLetSlot,
    options: *const c_void,
    result_buf: *mut c_void,
    task_fn: *const c_void,
    ctx: *mut c_void,
) {
    if async_let.is_null() { return; }
    let created = swift_task_create(0, options, std::ptr::null(), task_fn, ctx);
    unsafe {
        (*async_let).task = created.task;
        (*async_let).result_buf = result_buf;
        (*async_let).finished = AtomicBool::new(false);
    }
    if !created.task.is_null() {
        run_job(created.task as usize);
        unsafe { (*async_let).finished.store(true, Ordering::Release); }
    }
}

pub extern "C" fn swift_asyncLet_get(async_let: *mut AsyncLetSlot, _result_buf: *mut c_void) {
    if !async_let.is_null() {
        unsafe { (*async_let).finished.store(true, Ordering::Release); }
    }
}

pub extern "C" fn swift_asyncLet_finish(async_let: *mut AsyncLetSlot, _ctx: *mut c_void) {
    if !async_let.is_null() {
        unsafe { (*async_let).finished.store(true, Ordering::Release); }
    }
}

pub extern "C" fn swift_asyncLet_end(async_let: *mut AsyncLetSlot) {
    if async_let.is_null() { return; }
    let task = unsafe { (*async_let).task };
    if !task.is_null() {
        crate::heap::swift_release(task as *mut SwiftHeapObject);
        unsafe { (*async_let).task = std::ptr::null_mut(); }
    }
}

// --- Swift.TaskLocal<Value> (`_$ss9TaskLocalC*`) ---

const TASK_LOCAL_MAGIC: u64 = 0x5441_534b_4c4f_4341; // "TASKLOCA"

/// Heap object layout for `Swift.TaskLocal<Value>` (`sizeof == 64`, `align == 8`).
#[repr(C)]
pub struct TaskLocalObject {
    pub isa: *const c_void,
    pub refcounts: usize,
    pub value_size: usize,
    pub value_meta: *const c_void,
    pub value_buf: *mut u8,
    pub inline_val: u64,
    pub magic: u64,
    pub _pad: u64,
}

#[inline]
fn tl_valid_ptr(addr: u64) -> bool {
    addr >= 0x10000 && addr < 0x0000_8000_0000_0000
}

struct TaskLocalMeta {
    desc: *const NominalTypeDescriptor,
    meta: *const c_void,
    method_offset: usize,
}

unsafe impl Sync for TaskLocalMeta {}
unsafe impl Send for TaskLocalMeta {}

static TASK_LOCAL_META: OnceLock<TaskLocalMeta> = OnceLock::new();

fn task_local_meta() -> &'static TaskLocalMeta {
    TASK_LOCAL_META.get_or_init(|| {
        // Class context descriptor (flags & 0x1f == 16 = Class)
        let desc = alloc_nominal_descriptor(0x0000_0050, "TaskLocal");
        let words = 1 + (0x80 / std::mem::size_of::<usize>());
        let mut buf = vec![0usize; words].into_boxed_slice();
        buf[0] = crate::metadata::make_class_existential_vwt(8) as usize;
        let raw = Box::into_raw(buf) as *mut usize;
        let meta = unsafe { raw.add(1) as *mut u8 };
        unsafe {
            *(meta.add(0x00) as *mut usize) = KIND_CLASS;
            *(meta.add(0x08) as *mut usize) = 0;
            *(meta.add(0x20) as *mut usize) = 0x2; // Swift class bit
            *(meta.add(0x30) as *mut u32) = std::mem::size_of::<TaskLocalObject>() as u32;
            *(meta.add(0x34) as *mut u16) = (std::mem::align_of::<TaskLocalObject>() - 1) as u16;
            *(meta.add(0x38) as *mut u32) = 0x80;
            *(meta.add(0x40) as *mut usize) = desc as usize;
        }
        register_mangled_type("s9TaskLocalC", meta as *const c_void);
        let method_offset = Box::into_raw(Box::new([0usize; 4])) as usize;
        TaskLocalMeta {
            desc,
            meta: meta as *const c_void,
            method_offset,
        }
    })
}

pub extern "C" fn ma_task_local(_req: usize, val_meta: *const c_void) -> MetadataResponse {
    let tl = task_local_meta();
    if val_meta.is_null() {
        return MetadataResponse { value: tl.meta, state: 0 };
    }
    let args = [val_meta, std::ptr::null()];
    let meta = swift_allocateGenericClassMetadata(tl.desc as *const c_void, args.as_ptr(), std::ptr::null());
    unsafe { *((meta as *mut u8).add(0x30) as *mut u32) = std::mem::size_of::<TaskLocalObject>() as u32 };
    MetadataResponse { value: meta as *const c_void, state: 0 }
}

thread_local! {
    static TASK_LOCAL_OVERRIDES: RefCell<HashMap<usize, Vec<Vec<u8>>>> = RefCell::new(HashMap::new());
}

fn value_meta_from_task_local(obj: *const TaskLocalObject) -> *const c_void {
    if !tl_valid_ptr(obj as u64) {
        return std::ptr::null();
    }
    let isa = unsafe { (*obj).isa } as usize;
    if tl_valid_ptr(isa as u64) {
        let data_bits = unsafe { *((isa + 0x20) as *const usize) };
        if (data_bits & 0x2) != 0 {
            let arg0 = unsafe { *((isa + 0x50) as *const usize) };
            if tl_valid_ptr(arg0 as u64) {
                return arg0 as *const c_void;
            }
        }
    }
    std::ptr::null()
}

fn retain_if_object_word(word: u64) {
    if !tl_valid_ptr(word) {
        return;
    }
    let p = word as *mut c_void;
    if is_objc_instance(p) {
        objc_retain(p);
    } else if is_swift_allocated_object(p) {
        swift_retain(p as *mut SwiftHeapObject);
    }
}

fn init_task_local_in_place(obj: *mut TaskLocalObject, val_ptr: *const u8) {
    if !tl_valid_ptr(obj as u64) {
        return;
    }
    let val_meta = value_meta_from_task_local(obj);
    let val_sz = if tl_valid_ptr(val_meta as u64) {
        metadata_size(val_meta).clamp(1, 65536)
    } else {
        8
    };
    let mut buf = vec![0u8; val_sz].into_boxed_slice();
    let mut inline_val = 0u64;
    if tl_valid_ptr(val_ptr as u64) {
        unsafe {
            std::ptr::copy_nonoverlapping(val_ptr, buf.as_mut_ptr(), val_sz);
        }
        if val_sz == 8 {
            inline_val = unsafe { *(val_ptr as *const u64) };
            retain_if_object_word(inline_val);
        }
    }
    let raw_buf = Box::into_raw(buf) as *mut u8;
    unsafe {
        (*obj).value_size = val_sz;
        (*obj).value_meta = val_meta;
        (*obj).value_buf = raw_buf;
        (*obj).inline_val = inline_val;
        (*obj).magic = TASK_LOCAL_MAGIC;
        (*obj)._pad = 0;
    }
}

extern "C" fn body_task_local_init_cfc(f: &mut SwiftFrame) {
    let val_ptr = f.arg(0) as *const u8;
    let obj = if tl_valid_ptr(f.self_) {
        let p = f.self_ as *mut TaskLocalObject;
        init_task_local_in_place(p, val_ptr);
        p
    } else {
        let p = swift_allocObject(
            task_local_meta().meta,
            std::mem::size_of::<TaskLocalObject>(),
            std::mem::align_of::<TaskLocalObject>() - 1,
        ) as *mut TaskLocalObject;
        init_task_local_in_place(p, val_ptr);
        p
    };
    f.ret1(obj as u64);
}

extern "C" fn body_task_local_init_alloc(f: &mut SwiftFrame) {
    let meta = if tl_valid_ptr(f.self_) {
        f.self_ as *const c_void
    } else {
        task_local_meta().meta
    };
    let p = swift_allocObject(
        meta,
        std::mem::size_of::<TaskLocalObject>(),
        std::mem::align_of::<TaskLocalObject>() - 1,
    ) as *mut TaskLocalObject;
    init_task_local_in_place(p, f.arg(0) as *const u8);
    f.ret1(p as u64);
}

extern "C" fn body_task_local_get(f: &mut SwiftFrame) {
    if !tl_valid_ptr(f.self_) {
        f.ret1(0);
        return;
    }
    let obj = unsafe { &*(f.self_ as *const TaskLocalObject) };
    if obj.magic != TASK_LOCAL_MAGIC {
        f.ret1(0);
        return;
    }
    let sz = obj.value_size.clamp(1, 65536);
    let override_bytes: Option<Vec<u8>> = TASK_LOCAL_OVERRIDES.with(|m| {
        m.borrow()
            .get(&(f.self_ as usize))
            .and_then(|stack| stack.last().cloned())
    });
    let src_ptr = match &override_bytes {
        Some(v) if v.len() >= sz => v.as_ptr(),
        _ => obj.value_buf as *const u8,
    };
    if !src_ptr.is_null() {
        let word0 = if sz >= 8 {
            unsafe { *(src_ptr as *const u64) }
        } else {
            unsafe { *src_ptr as u64 }
        };
        if tl_valid_ptr(f.indirect) {
            crate::metadata::vwt_copy_or_take(
                f.indirect as *mut c_void,
                src_ptr as *mut c_void,
                obj.value_meta,
                false,
            );
            if sz == 8 {
                retain_if_object_word(word0);
            }
        }
        f.ret1(word0);
    } else {
        f.ret1(0);
    }
}

extern "C" fn body_task_local_with_value(f: &mut SwiftFrame) {
    let val_ptr = f.arg(0) as *const u8;
    let op_fn = f.arg(1);
    let op_ctx = f.arg(2);
    let pushed = if tl_valid_ptr(f.self_) && tl_valid_ptr(val_ptr as u64) {
        let obj = unsafe { &*(f.self_ as *const TaskLocalObject) };
        if obj.magic == TASK_LOCAL_MAGIC {
            let sz = obj.value_size.clamp(1, 65536);
            let mut copy = vec![0u8; sz];
            unsafe { std::ptr::copy_nonoverlapping(val_ptr, copy.as_mut_ptr(), sz); }
            TASK_LOCAL_OVERRIDES.with(|m| {
                m.borrow_mut().entry(f.self_ as usize).or_default().push(copy);
            });
            true
        } else {
            false
        }
    } else {
        false
    };

    #[cfg(target_arch = "x86_64")]
    if tl_valid_ptr(op_fn) {
        let (r0, r1, err) = crate::swiftcc::call_swift_closure(op_fn, op_ctx, f.indirect, 0);
        f.ret2(r0, r1);
        f.error = err;
    }

    if pushed {
        TASK_LOCAL_OVERRIDES.with(|m| {
            if let Some(stack) = m.borrow_mut().get_mut(&(f.self_ as usize)) {
                stack.pop();
            }
        });
    }
}

#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_task_local_init_cfc, body_task_local_init_cfc);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_task_local_init_alloc, body_task_local_init_alloc);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_task_local_get, body_task_local_get);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_task_local_with_value, body_task_local_with_value);

pub fn register_task_local_symbols(syms: &mut HashMap<&'static str, usize>) {
    let tl = task_local_meta();
    syms.insert("_$ss9TaskLocalCMa", ma_task_local as *const () as usize);
    syms.insert("_$ss9TaskLocalCMn", tl.desc as usize);
    syms.insert("_$ss9TaskLocalCN", tl.meta as usize);
    syms.insert("_$ss9TaskLocalCMo", tl.method_offset);

    #[cfg(target_arch = "x86_64")]
    {
        syms.insert("_$ss9TaskLocalC12wrappedValueAByxGx_tcfc", crate::swift_entry_addr!(obuntu_aot_task_local_init_cfc));
        syms.insert("_$ss9TaskLocalC12wrappedValueAByxGx_tcfC", crate::swift_entry_addr!(obuntu_aot_task_local_init_alloc));
        syms.insert("_$ss9TaskLocalC3getxyF", crate::swift_entry_addr!(obuntu_aot_task_local_get));
        syms.insert("_$ss9TaskLocalC12wrappedValuexvg", crate::swift_entry_addr!(obuntu_aot_task_local_get));
        syms.insert("_$ss9TaskLocalC9withValue_9operation4file4lineqd__x_qd__yKXESSSutKlF", crate::swift_entry_addr!(obuntu_aot_task_local_with_value));
        syms.insert("_$ss9TaskLocalC9withValue_9operation9isolation4file4lineqd__x_qd__yYaKXEScA_pSgYiSSSutYaKlF", crate::swift_entry_addr!(obuntu_aot_task_local_with_value));
        syms.insert("_$ss9TaskLocalC13withValueImpl_9operation9isolation4file4lineqd__xn_qd__yYaKXEScA_pSgYiSSSutYaKlF", crate::swift_entry_addr!(obuntu_aot_task_local_with_value));
    }
}

#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
    use super::*;
    use crate::heap::{swift_deallocObject, swift_release, swift_retainCount};
    use crate::metadata::swift_int_metadata;
    use crate::swiftcc::call_swift_thunk;

    #[test]
    fn task_local_init_get_and_safe_heap_free_work() {
        let mut syms = HashMap::new();
        register_task_local_symbols(&mut syms);

        for req in [
            "_$ss9TaskLocalCMa",
            "_$ss9TaskLocalCMn",
            "_$ss9TaskLocalCMo",
            "_$ss9TaskLocalC12wrappedValueAByxGx_tcfc",
            "_$ss9TaskLocalC12wrappedValueAByxGx_tcfC",
            "_$ss9TaskLocalC3getxyF",
            "_$ss9TaskLocalC12wrappedValuexvg",
            "_$ss9TaskLocalC9withValue_9operation4file4lineqd__x_qd__yKXESSSutKlF",
        ] {
            assert!(syms.contains_key(req), "missing TaskLocal symbol: {req}");
            assert_ne!(syms[req], 0);
        }

        // 1. Mirror ChatGPT Factory.Container.shared:
        //    alloc Container -> alloc TaskLocal<Container> -> init(wrappedValue:) -> get()
        let container_meta = swift_int_metadata();
        let container = swift_allocObject(container_meta, 32, 7);
        assert!(!container.is_null());
        unsafe { *((container as *mut u8).add(0x10) as *mut u64) = 0xfeed_face_cafe_babe; }

        let tl_meta = ma_task_local(0, container_meta).value;
        let inst_sz = unsafe { *((tl_meta as *const u8).add(0x30) as *const u32) } as usize;
        let inst_align = unsafe { *((tl_meta as *const u8).add(0x34) as *const u16) } as usize;
        assert!(inst_sz >= std::mem::size_of::<TaskLocalObject>());
        let raw_tl = swift_allocObject(tl_meta, inst_sz, inst_align);

        let mut init_slot = container as u64;
        let (tl_ptr, _, _) = call_swift_thunk(
            syms["_$ss9TaskLocalC12wrappedValueAByxGx_tcfc"] as u64,
            raw_tl as u64,
            0,
            &mut init_slot as *mut u64 as u64,
            0,
            0,
            0,
        );
        assert_eq!(tl_ptr, raw_tl as u64);

        let mut got_container: u64 = 0xdead_beef;
        call_swift_thunk(
            syms["_$ss9TaskLocalC3getxyF"] as u64,
            tl_ptr,
            &mut got_container as *mut u64 as u64,
            0,
            0,
            0,
            0,
        );
        assert_eq!(got_container, container as u64);
        assert_eq!(unsafe { *((got_container as *const u8).add(0x10) as *const u64) }, 0xfeed_face_cafe_babe);
        assert!(swift_retainCount(container) >= 2);

        // 2. Heap safety: swift_release / swift_deallocObject on stack/static/double-free NEVER corrupts glibc heap
        let mut fake_stack_obj = [0usize; 4];
        fake_stack_obj[1] = 2; // looks like RC=1!
        swift_release(fake_stack_obj.as_mut_ptr() as *mut SwiftHeapObject);
        swift_deallocObject(fake_stack_obj.as_mut_ptr() as *mut SwiftHeapObject, 32, 7);

        let tmp = swift_allocObject(container_meta, 32, 7);
        swift_release(tmp);
        swift_release(tmp); // double-release must be a safe no-op!
        swift_deallocObject(tmp, 32, 7);

        // 3. Large SwiftString (>15 bytes) has 32-byte Darwin immortal __StringStorage header
        let long_str = crate::stdlib::SwiftString::from_bytes(b"/Users/test/Library/Application Support/Sketch");
        let base_ptr = (long_str.object & 0x0000_ffff_ffff_ffff) as *const u8;
        assert_eq!(long_str.to_utf8_string(), "/Users/test/Library/Application Support/Sketch");
        // Verify compiled Swift guest reading at `base_ptr + 32` sees exact UTF-8 bytes!
        let guest_slice = unsafe { std::slice::from_raw_parts(base_ptr.add(32), 46) };
        assert_eq!(guest_slice, b"/Users/test/Library/Application Support/Sketch");
        assert_eq!(unsafe { *(base_ptr.add(0x08) as *const u64) }, crate::heap::IMMORTAL_RC);

        swift_release(tl_ptr as *mut SwiftHeapObject);
        swift_release(container);
    }
}
