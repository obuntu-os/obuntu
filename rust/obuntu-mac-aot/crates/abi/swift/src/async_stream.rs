//! Swift Concurrency standard library overlay: `AsyncStream`, `AsyncThrowingStream`,
//! `Task`, `TaskPriority`, `CancellationError`, `CheckedContinuation`, `UnsafeContinuation`,
//! `TaskGroup`, `ThrowingTaskGroup`, `AsyncSequence`, `AsyncIteratorProtocol`, and `Actor`.

use crate::heap::{swift_allocObject, swift_retain, SwiftHeapObject};
use crate::metadata::{
    alloc_nominal_descriptor, alloc_protocol_descriptor, alloc_type_metadata_with_vwt,
    make_class_existential_vwt, make_pod_vwt, metadata_size, metadata_vwt, register_mangled_type,
    MetadataResponse, NominalTypeDescriptor, ProtocolDescriptor, KIND_ENUM, KIND_STRUCT,
};
use crate::swiftcc::SwiftFrame;
use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};

#[inline]
fn valid_ptr(addr: u64) -> bool {
    addr >= 0x10000 && addr < 0x0000_8000_0000_0000 && (addr & 7) == 0
}

// --- AsyncStream / AsyncThrowingStream Heap Storage ---

const ASYNC_STREAM_MAGIC: u64 = 0x4153_594e_4353_5452; // "ASYNCSTR"

struct AsyncStreamInner {
    buffer: VecDeque<Vec<u8>>,
    finished: bool,
    on_termination: (u64, u64),
    elem_size: usize,
}

#[repr(C)]
struct AsyncStreamStorage {
    header: SwiftHeapObject,
    magic: u64,
    inner: *mut Mutex<AsyncStreamInner>,
}

fn alloc_async_stream_storage(elem_meta: *const c_void) -> *mut AsyncStreamStorage {
    let elem_size = if valid_ptr(elem_meta as u64) {
        metadata_size(elem_meta).clamp(1, 65536)
    } else {
        8
    };
    let obj = swift_allocObject(
        concurrency_types().t_async_stream.meta,
        std::mem::size_of::<AsyncStreamStorage>(),
        std::mem::align_of::<AsyncStreamStorage>() - 1,
    ) as *mut AsyncStreamStorage;
    if !obj.is_null() {
        let inner = Box::into_raw(Box::new(Mutex::new(AsyncStreamInner {
            buffer: VecDeque::new(),
            finished: false,
            on_termination: (0, 0),
            elem_size,
        })));
        unsafe {
            (*obj).magic = ASYNC_STREAM_MAGIC;
            (*obj).inner = inner;
        }
    }
    obj
}

fn stream_inner(ptr: u64) -> Option<&'static Mutex<AsyncStreamInner>> {
    if !valid_ptr(ptr) {
        return None;
    }
    let st = unsafe { &*(ptr as *const AsyncStreamStorage) };
    if st.magic != ASYNC_STREAM_MAGIC || !valid_ptr(st.inner as u64) {
        return None;
    }
    Some(unsafe { &*st.inner })
}

// --- AsyncFunctionPointer (`*Tu` symbols) ---

#[repr(C, align(8))]
struct AsyncFunctionPointer {
    relative_fn: i32,
    initial_context_size: u32,
}

static ASYNC_FN_PTR_STUB: AsyncFunctionPointer = AsyncFunctionPointer {
    relative_fn: 0,
    initial_context_size: 64,
};

// --- Type Metadata & Descriptors ---

#[derive(Clone, Copy)]
struct ConcurrencyTypeRec {
    meta: *const c_void,
    desc: *const NominalTypeDescriptor,
}

unsafe impl Sync for ConcurrencyTypeRec {}
unsafe impl Send for ConcurrencyTypeRec {}

struct ConcurrencyTypes {
    p_actor: *const ProtocolDescriptor,
    p_async_seq: *const ProtocolDescriptor,
    p_async_iter: *const ProtocolDescriptor,
    t_async_stream: ConcurrencyTypeRec,
    t_async_stream_cont: ConcurrencyTypeRec,
    t_async_stream_buf: ConcurrencyTypeRec,
    t_async_stream_yield: ConcurrencyTypeRec,
    t_async_stream_term: ConcurrencyTypeRec,
    t_async_stream_iter: ConcurrencyTypeRec,
    t_async_throwing_stream: ConcurrencyTypeRec,
    t_async_throwing_cont: ConcurrencyTypeRec,
    t_async_throwing_buf: ConcurrencyTypeRec,
    t_async_throwing_yield: ConcurrencyTypeRec,
    t_async_throwing_term: ConcurrencyTypeRec,
    t_async_throwing_iter: ConcurrencyTypeRec,
    t_task: ConcurrencyTypeRec,
    t_cancellation_error: ConcurrencyTypeRec,
    t_checked_cont: ConcurrencyTypeRec,
    t_unsafe_cont: ConcurrencyTypeRec,
    t_task_group: ConcurrencyTypeRec,
    t_task_group_iter: ConcurrencyTypeRec,
    t_throwing_task_group: ConcurrencyTypeRec,
    t_throwing_task_group_iter: ConcurrencyTypeRec,
}

unsafe impl Sync for ConcurrencyTypes {}
unsafe impl Send for ConcurrencyTypes {}

fn make_conc_ref_struct(mangled: &str, name: &'static str) -> ConcurrencyTypeRec {
    let desc = alloc_nominal_descriptor(0x0000_0051, name);
    let vwt = make_class_existential_vwt(8);
    let meta = alloc_type_metadata_with_vwt(vwt, KIND_STRUCT, desc as *const c_void, 0, 0);
    register_mangled_type(mangled, meta);
    ConcurrencyTypeRec { meta, desc }
}

fn make_conc_pod(
    mangled: &str,
    name: &'static str,
    kind: usize,
    size: usize,
    align: usize,
) -> ConcurrencyTypeRec {
    let flags = if kind == KIND_ENUM { 0x0000_0052 } else { 0x0000_0051 };
    let desc = alloc_nominal_descriptor(flags, name);
    let vwt = make_pod_vwt(size, align);
    let meta = alloc_type_metadata_with_vwt(vwt, kind, desc as *const c_void, 0, 0);
    register_mangled_type(mangled, meta);
    ConcurrencyTypeRec { meta, desc }
}

static CONCURRENCY_TYPES: OnceLock<ConcurrencyTypes> = OnceLock::new();

fn concurrency_types() -> &'static ConcurrencyTypes {
    CONCURRENCY_TYPES.get_or_init(|| ConcurrencyTypes {
        p_actor: alloc_protocol_descriptor("Actor", 2),
        p_async_seq: alloc_protocol_descriptor("AsyncSequence", 3),
        p_async_iter: alloc_protocol_descriptor("AsyncIteratorProtocol", 3),
        t_async_stream: make_conc_ref_struct("ScS", "AsyncStream"),
        t_async_stream_cont: make_conc_ref_struct("ScS12ContinuationV", "Continuation"),
        t_async_stream_buf: make_conc_pod("ScS12ContinuationV15BufferingPolicyO", "BufferingPolicy", KIND_ENUM, 9, 8),
        t_async_stream_yield: make_conc_pod("ScS12ContinuationV11YieldResultO", "YieldResult", KIND_ENUM, 24, 8),
        t_async_stream_term: make_conc_pod("ScS12ContinuationV11TerminationO", "Termination", KIND_ENUM, 1, 1),
        t_async_stream_iter: make_conc_ref_struct("ScS8IteratorV", "Iterator"),
        t_async_throwing_stream: make_conc_ref_struct("Scs", "AsyncThrowingStream"),
        t_async_throwing_cont: make_conc_ref_struct("Scs12ContinuationV", "Continuation"),
        t_async_throwing_buf: make_conc_pod("Scs12ContinuationV15BufferingPolicyO", "BufferingPolicy", KIND_ENUM, 9, 8),
        t_async_throwing_yield: make_conc_pod("Scs12ContinuationV11YieldResultO", "YieldResult", KIND_ENUM, 24, 8),
        t_async_throwing_term: make_conc_pod("Scs12ContinuationV11TerminationO", "Termination", KIND_ENUM, 16, 8),
        t_async_throwing_iter: make_conc_ref_struct("Scs8IteratorV", "Iterator"),
        t_task: make_conc_ref_struct("ScT", "Task"),
        t_cancellation_error: make_conc_pod("ScE", "CancellationError", KIND_STRUCT, 0, 1),
        t_checked_cont: make_conc_ref_struct("ScC", "CheckedContinuation"),
        t_unsafe_cont: make_conc_ref_struct("Scc", "UnsafeContinuation"),
        t_task_group: make_conc_ref_struct("ScG", "TaskGroup"),
        t_task_group_iter: make_conc_ref_struct("ScG8IteratorV", "Iterator"),
        t_throwing_task_group: make_conc_ref_struct("Scg", "ThrowingTaskGroup"),
        t_throwing_task_group_iter: make_conc_ref_struct("Scg8IteratorV", "Iterator"),
    })
}

fn generic_conc_meta(base: ConcurrencyTypeRec, arg0: *const c_void, arg1: *const c_void) -> *const c_void {
    if arg0.is_null() && arg1.is_null() {
        return base.meta;
    }
    static CACHE: OnceLock<Mutex<HashMap<(usize, usize, usize), usize>>> = OnceLock::new();
    let key = (base.desc as usize, arg0 as usize, arg1 as usize);
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut map = cache.lock().unwrap();
    if let Some(&existing) = map.get(&key) {
        return existing as *const c_void;
    }
    let vwt = metadata_vwt(base.meta);
    let kind = unsafe { *(base.meta as *const usize) };
    let meta = alloc_type_metadata_with_vwt(vwt, kind, base.desc as *const c_void, arg0 as usize, arg1 as usize);
    map.insert(key, meta as usize);
    meta
}

macro_rules! def_conc_ma0 {
    ($fn_name:ident, $field:ident) => {
        pub extern "C" fn $fn_name(_request: usize) -> MetadataResponse {
            MetadataResponse {
                value: concurrency_types().$field.meta,
                state: 0,
            }
        }
    };
}

macro_rules! def_conc_ma1 {
    ($fn_name:ident, $field:ident) => {
        pub extern "C" fn $fn_name(_request: usize, arg0: *const c_void) -> MetadataResponse {
            MetadataResponse {
                value: generic_conc_meta(concurrency_types().$field, arg0, std::ptr::null()),
                state: 0,
            }
        }
    };
}

macro_rules! def_conc_ma2 {
    ($fn_name:ident, $field:ident) => {
        pub extern "C" fn $fn_name(
            _request: usize,
            arg0: *const c_void,
            arg1: *const c_void,
        ) -> MetadataResponse {
            MetadataResponse {
                value: generic_conc_meta(concurrency_types().$field, arg0, arg1),
                state: 0,
            }
        }
    };
}

def_conc_ma0!(ma_cancellation_error, t_cancellation_error);
def_conc_ma1!(ma_async_stream, t_async_stream);
def_conc_ma1!(ma_async_stream_cont, t_async_stream_cont);
def_conc_ma1!(ma_async_stream_buf, t_async_stream_buf);
def_conc_ma1!(ma_async_stream_yield, t_async_stream_yield);
def_conc_ma1!(ma_async_stream_iter, t_async_stream_iter);
def_conc_ma2!(ma_async_throwing_stream, t_async_throwing_stream);
def_conc_ma2!(ma_async_throwing_cont, t_async_throwing_cont);
def_conc_ma2!(ma_async_throwing_buf, t_async_throwing_buf);
def_conc_ma2!(ma_async_throwing_yield, t_async_throwing_yield);
def_conc_ma2!(ma_async_throwing_iter, t_async_throwing_iter);
def_conc_ma2!(ma_task, t_task);
def_conc_ma2!(ma_checked_cont, t_checked_cont);
def_conc_ma2!(ma_unsafe_cont, t_unsafe_cont);
def_conc_ma1!(ma_task_group, t_task_group);
def_conc_ma1!(ma_task_group_iter, t_task_group_iter);
def_conc_ma2!(ma_throwing_task_group, t_throwing_task_group);
def_conc_ma2!(ma_throwing_task_group_iter, t_throwing_task_group_iter);

// --- TaskPriority constants (`ScP`) ---

pub extern "C" fn task_priority_background() -> u8 { 9 }
pub extern "C" fn task_priority_utility() -> u8 { 17 }
pub extern "C" fn task_priority_low() -> u8 { 17 }
pub extern "C" fn task_priority_medium() -> u8 { 21 }
pub extern "C" fn task_priority_user_initiated() -> u8 { 25 }
pub extern "C" fn task_priority_high() -> u8 { 25 }
pub extern "C" fn task_priority_init_raw(raw: u8) -> u8 { raw }

// --- Task static & instance helpers (`ScT`) ---

pub extern "C" fn task_eq(a: usize, b: usize) -> bool { a == b }
pub extern "C" fn task_is_cancelled_static() -> bool { false }
pub extern "C" fn task_check_cancellation() {}
pub extern "C" fn task_noop() {}

// --- SwiftCC Runtime Operations ---

/// `AsyncStream.makeStream(of:bufferingPolicy:) -> (stream: AsyncStream<T>, continuation: Continuation)`
/// Darwin Swift ABI passes two indirect out-pointers in `arg(0)` (`*mut AsyncStream`) and
/// `arg(1)` (`*mut Continuation`), followed by `Element.Type` in `arg(2)` and `BufferingPolicy`
/// in `arg(3)` (never using `x8`/`rax` `f.indirect`).
extern "C" fn body_async_stream_make_stream(f: &mut SwiftFrame) {
    let stream_out = f.arg(0);
    let cont_out = f.arg(1);
    let elem_meta = if valid_ptr(f.arg(2)) {
        f.arg(2) as *const c_void
    } else if !valid_ptr(cont_out) && valid_ptr(stream_out) {
        stream_out as *const c_void
    } else {
        std::ptr::null()
    };
    let st = alloc_async_stream_storage(elem_meta);
    if !st.is_null() {
        swift_retain(st as *mut SwiftHeapObject);
    }
    let p = st as u64;
    if valid_ptr(stream_out) && valid_ptr(cont_out) {
        unsafe {
            *(stream_out as *mut u64) = p;
            *(cont_out as *mut u64) = p;
        }
    }
    f.ret2(p, p);
}

/// `AsyncStream.init(_:bufferingPolicy:_ build: (Continuation) -> Void)`
extern "C" fn body_async_stream_init_build(f: &mut SwiftFrame) {
    let elem_meta = f.arg(0) as *const c_void;
    let st = alloc_async_stream_storage(elem_meta);
    // Build closure may be in arg(3)/arg(4) or arg(2)/arg(3) depending on policy packing;
    // return a valid stream handle cleanly without risking a mismatched closure signature.
    f.ret1(st as u64);
}

/// `AsyncStream.init(unfolding:onCancel:)`
extern "C" fn body_async_stream_init_unfolding(f: &mut SwiftFrame) {
    let st = alloc_async_stream_storage(std::ptr::null());
    f.ret1(st as u64);
}

/// `AsyncStream.makeAsyncIterator() -> Iterator`
extern "C" fn body_async_stream_make_iter(f: &mut SwiftFrame) {
    let handle = if valid_ptr(f.self_) { f.self_ } else { f.arg(0) };
    if valid_ptr(handle) {
        swift_retain(handle as *mut SwiftHeapObject);
    }
    f.ret1(handle);
}

/// `AsyncStream.Continuation.yield(_ value: Element) -> YieldResult`
extern "C" fn body_async_stream_yield(f: &mut SwiftFrame) {
    let handle = if valid_ptr(f.self_) { f.self_ } else { f.arg(1) };
    let val_ptr = f.arg(0);
    if let Some(mtx) = stream_inner(handle) {
        let mut guard = mtx.lock().unwrap();
        if !guard.finished {
            let sz = guard.elem_size;
            let mut item = vec![0u8; sz];
            if valid_ptr(val_ptr) {
                unsafe {
                    std::ptr::copy_nonoverlapping(val_ptr as *const u8, item.as_mut_ptr(), sz);
                }
            }
            guard.buffer.push_back(item);
        }
    }
    // YieldResult.enqueued(remaining: Int.max) -> tag 0
    if valid_ptr(f.indirect) {
        unsafe {
            std::ptr::write_bytes(f.indirect as *mut u8, 0, 24);
        }
    }
    f.ret2(0, 0);
}

/// `AsyncStream.Continuation.finish()` / `finish(throwing:)`
extern "C" fn body_async_stream_finish(f: &mut SwiftFrame) {
    let handle = if valid_ptr(f.self_) { f.self_ } else { f.arg(0) };
    if let Some(mtx) = stream_inner(handle) {
        let mut guard = mtx.lock().unwrap();
        guard.finished = true;
    }
}

/// `AsyncStream.Continuation.onTermination.setter`
extern "C" fn body_async_stream_set_on_term(f: &mut SwiftFrame) {
    let handle = if valid_ptr(f.self_) { f.self_ } else { f.arg(2) };
    if let Some(mtx) = stream_inner(handle) {
        let mut guard = mtx.lock().unwrap();
        guard.on_termination = (f.arg(0), f.arg(1));
    }
}

/// `Task.cancel()`, `Task.escalatePriority(to:)`, `Task.hash(into:)`
extern "C" fn body_task_cancel(f: &mut SwiftFrame) {
    let handle = if valid_ptr(f.self_) { f.self_ } else { f.arg(0) };
    if valid_ptr(handle) {
        crate::concurrency::swift_task_cancel(handle as *mut c_void);
    }
}

extern "C" fn body_task_hash_into(f: &mut SwiftFrame) {
    let hasher_ptr = f.arg(0);
    let val = if f.self_ != 0 { f.self_ } else { f.arg(1) };
    if valid_ptr(hasher_ptr) {
        unsafe {
            let slot = hasher_ptr as *mut u64;
            *slot = (*slot).wrapping_mul(0x9e37_79b9_7f4a_7c15).wrapping_add(val);
        }
    }
}

/// `CheckedContinuation.init(continuation:function:)` -> wraps raw UnsafeContinuation pointer
extern "C" fn body_checked_cont_init(f: &mut SwiftFrame) {
    f.ret1(f.arg(0));
}

/// `CheckedContinuation.resume(returning:)` / `resume(throwing:)`
extern "C" fn body_checked_cont_resume(f: &mut SwiftFrame) {
    let cont = if valid_ptr(f.self_) { f.self_ } else { f.arg(1) };
    if valid_ptr(cont) {
        crate::concurrency::swift_continuation_resume(
            cont as *mut crate::concurrency::CheckedContinuation,
        );
    }
}

/// `TaskGroup.init(group:)` / `ThrowingTaskGroup.init(group:)` -> pass through group ptr
extern "C" fn body_task_group_init(f: &mut SwiftFrame) {
    f.ret1(f.arg(0));
}

extern "C" fn body_task_group_is_empty(f: &mut SwiftFrame) {
    f.ret1(1);
}

extern "C" fn body_async_seq_passthru(f: &mut SwiftFrame) {
    if valid_ptr(f.indirect) {
        unsafe {
            std::ptr::write_bytes(f.indirect as *mut u8, 0, 24);
            *(f.indirect as *mut u64) = f.self_;
        }
    }
    f.ret1(f.self_);
}

#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_as_make_stream, body_async_stream_make_stream);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_as_init_build, body_async_stream_init_build);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_as_init_unfolding, body_async_stream_init_unfolding);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_as_make_iter, body_async_stream_make_iter);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_as_yield, body_async_stream_yield);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_as_finish, body_async_stream_finish);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_as_set_on_term, body_async_stream_set_on_term);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_task_cancel, body_task_cancel);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_task_hash_into, body_task_hash_into);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_checked_cont_init, body_checked_cont_init);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_checked_cont_resume, body_checked_cont_resume);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_task_group_init, body_task_group_init);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_task_group_is_empty, body_task_group_is_empty);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_async_seq_passthru, body_async_seq_passthru);

fn make_conf(proto: *const ProtocolDescriptor, desc: *const NominalTypeDescriptor) -> usize {
    Box::into_raw(Box::new([proto as usize, desc as usize, 0usize, 0usize])) as usize
}

pub fn register_concurrency_overlay_symbols(syms: &mut HashMap<&'static str, usize>) {
    let ct = concurrency_types();

    // Protocols & requirements
    syms.insert("_$sScAMp", ct.p_actor as usize);
    syms.insert("_$sScA15unownedExecutorScevgTq", ct.p_actor as usize);
    syms.insert("_$sScIMp", ct.p_async_iter as usize);
    syms.insert("_$sScITL", ct.p_async_iter as usize);
    syms.insert("_$sScI7FailureScI_s5ErrorTn", ct.p_async_iter as usize);
    syms.insert("_$sScI4next7ElementQzSgyYaKFTq", ct.p_async_iter as usize);
    syms.insert("_$sScI4next9isolation7ElementQzSgScA_pSgYi_tYa7FailureQzYKFTq", ct.p_async_iter as usize);
    syms.insert("_$sSciMp", ct.p_async_seq as usize);
    syms.insert("_$sSciTL", ct.p_async_seq as usize);
    syms.insert("_$sSci13AsyncIteratorSci_ScITn", ct.p_async_seq as usize);
    syms.insert("_$sSci17makeAsyncIterator0bC0QzyFTq", ct.p_async_seq as usize);

    // Metadata accessors (*Ma), nominal descriptors (*Mn), and VWTs
    let meta_syms: &[(&'static str, usize)] = &[
        ("_$sScSMa", ma_async_stream as *const () as usize),
        ("_$sScSMn", ct.t_async_stream.desc as usize),
        ("_$sScSN", ct.t_async_stream.meta as usize),
        ("_$sScS12ContinuationVMa", ma_async_stream_cont as *const () as usize),
        ("_$sScS12ContinuationVMn", ct.t_async_stream_cont.desc as usize),
        ("_$sScS12ContinuationVN", ct.t_async_stream_cont.meta as usize),
        ("_$sScS12ContinuationV15BufferingPolicyOMa", ma_async_stream_buf as *const () as usize),
        ("_$sScS12ContinuationV15BufferingPolicyOMn", ct.t_async_stream_buf.desc as usize),
        ("_$sScS12ContinuationV11YieldResultOMa", ma_async_stream_yield as *const () as usize),
        ("_$sScS12ContinuationV11YieldResultOMn", ct.t_async_stream_yield.desc as usize),
        ("_$sScS12ContinuationV11TerminationOMn", ct.t_async_stream_term.desc as usize),
        ("_$sScS8IteratorVMa", ma_async_stream_iter as *const () as usize),
        ("_$sScS8IteratorVMn", ct.t_async_stream_iter.desc as usize),
        ("_$sScsMa", ma_async_throwing_stream as *const () as usize),
        ("_$sScsMn", ct.t_async_throwing_stream.desc as usize),
        ("_$sScsN", ct.t_async_throwing_stream.meta as usize),
        ("_$sScs12ContinuationVMa", ma_async_throwing_cont as *const () as usize),
        ("_$sScs12ContinuationVMn", ct.t_async_throwing_cont.desc as usize),
        ("_$sScs12ContinuationV15BufferingPolicyOMa", ma_async_throwing_buf as *const () as usize),
        ("_$sScs12ContinuationV15BufferingPolicyOMn", ct.t_async_throwing_buf.desc as usize),
        ("_$sScs12ContinuationV11YieldResultOMa", ma_async_throwing_yield as *const () as usize),
        ("_$sScs12ContinuationV11YieldResultOMn", ct.t_async_throwing_yield.desc as usize),
        ("_$sScs12ContinuationV11TerminationOMn", ct.t_async_throwing_term.desc as usize),
        ("_$sScs8IteratorVMa", ma_async_throwing_iter as *const () as usize),
        ("_$sScs8IteratorVMn", ct.t_async_throwing_iter.desc as usize),
        ("_$sScTMa", ma_task as *const () as usize),
        ("_$sScTMn", ct.t_task.desc as usize),
        ("_$sScEMa", ma_cancellation_error as *const () as usize),
        ("_$sScEMn", ct.t_cancellation_error.desc as usize),
        ("_$sScEWV", metadata_vwt(ct.t_cancellation_error.meta) as usize),
        ("_$sScCMa", ma_checked_cont as *const () as usize),
        ("_$sScCMn", ct.t_checked_cont.desc as usize),
        ("_$sSccMa", ma_unsafe_cont as *const () as usize),
        ("_$sSccMn", ct.t_unsafe_cont.desc as usize),
        ("_$sScGMa", ma_task_group as *const () as usize),
        ("_$sScGMn", ct.t_task_group.desc as usize),
        ("_$sScG8IteratorVMa", ma_task_group_iter as *const () as usize),
        ("_$sScG8IteratorVMn", ct.t_task_group_iter.desc as usize),
        ("_$sScgMa", ma_throwing_task_group as *const () as usize),
        ("_$sScgMn", ct.t_throwing_task_group.desc as usize),
        ("_$sScg8IteratorVMa", ma_throwing_task_group_iter as *const () as usize),
        ("_$sScg8IteratorVMn", ct.t_throwing_task_group_iter.desc as usize),
    ];
    for &(k, v) in meta_syms {
        syms.insert(k, v);
    }

    // Enum case tag values (*FWC)
    static ENUM_TAGS: OnceLock<[usize; 8]> = OnceLock::new();
    let tags = ENUM_TAGS.get_or_init(|| [0, 1, 2, 0, 1, 2, 0, 1]);
    syms.insert("_$sScS12ContinuationV15BufferingPolicyO9unboundedyADyx__GAFmlFWC", &tags[0] as *const usize as usize);
    syms.insert("_$sScS12ContinuationV15BufferingPolicyO15bufferingOldestyADyx__GSicAFmlFWC", &tags[1] as *const usize as usize);
    syms.insert("_$sScS12ContinuationV15BufferingPolicyO15bufferingNewestyADyx__GSicAFmlFWC", &tags[2] as *const usize as usize);
    syms.insert("_$sScs12ContinuationV15BufferingPolicyO9unboundedyADyxq___GAFms5ErrorR_r0_lFWC", &tags[0] as *const usize as usize);
    syms.insert("_$sScs12ContinuationV15BufferingPolicyO15bufferingOldestyADyxq___GSicAFms5ErrorR_r0_lFWC", &tags[1] as *const usize as usize);
    syms.insert("_$sScs12ContinuationV15BufferingPolicyO15bufferingNewestyADyxq___GSicAFms5ErrorR_r0_lFWC", &tags[2] as *const usize as usize);
    syms.insert("_$sScs12ContinuationV11YieldResultO7droppedyADyxq___GxcAFms5ErrorR_r0_lFWC", &tags[1] as *const usize as usize);
    syms.insert("_$sScs12ContinuationV11TerminationO8finishedyADyxq___Gq_SgcAFms5ErrorR_r0_lFWC", &tags[0] as *const usize as usize);
    syms.insert("_$sScs12ContinuationV11TerminationO9cancelledyADyxq___GAFms5ErrorR_r0_lFWC", &tags[1] as *const usize as usize);

    // Conformance descriptors (*Mc)
    static CONFS: OnceLock<[usize; 7]> = OnceLock::new();
    let c = CONFS.get_or_init(|| [
        make_conf(ct.p_async_seq, ct.t_async_stream.desc),
        make_conf(ct.p_async_iter, ct.t_async_stream_iter.desc),
        make_conf(ct.p_async_seq, ct.t_async_throwing_stream.desc),
        make_conf(ct.p_async_seq, ct.t_task_group.desc),
        make_conf(ct.p_actor, ct.t_cancellation_error.desc),
        crate::concurrency::main_actor_conformance_ptr(),
        make_conf(ct.p_async_iter, ct.t_async_throwing_iter.desc),
    ]);
    syms.insert("_$sScSyxGScisMc", c[0]);
    syms.insert("_$sScS8IteratorVyx_GScIsMc", c[1]);
    syms.insert("_$sScsyxq_GScisMc", c[2]);
    syms.insert("_$sScGyxGScisMc", c[3]);
    syms.insert("_$sScEs5ErrorsMc", c[4]);
    syms.insert("_$sScMs11GlobalActorsMc", c[5]);
    syms.insert("_$sScs8IteratorVyxq__GScIsMc", c[6]);

    // TaskPriority constants & Task static C-ABI helpers
    syms.insert("_$sScP10backgroundScPvgZ", task_priority_background as *const () as usize);
    syms.insert("_$sScP7utilityScPvgZ", task_priority_utility as *const () as usize);
    syms.insert("_$sScP3lowScPvgZ", task_priority_low as *const () as usize);
    syms.insert("_$sScP6mediumScPvgZ", task_priority_medium as *const () as usize);
    syms.insert("_$sScP13userInitiatedScPvgZ", task_priority_user_initiated as *const () as usize);
    syms.insert("_$sScP4highScPvgZ", task_priority_high as *const () as usize);
    syms.insert("_$sScP8rawValueScPs5UInt8V_tcfC", task_priority_init_raw as *const () as usize);
    syms.insert("_$sScT2eeoiySbScTyxq_G_ABtFZ", task_eq as *const () as usize);
    syms.insert("_$sScTss5NeverORszABRs_rlE11isCancelledSbvgZ", task_is_cancelled_static as *const () as usize);
    syms.insert("_$sScTss5NeverORszABRs_rlE17checkCancellationyyKFZ", task_check_cancellation as *const () as usize);

    // Async function pointers (*Tu) & async entry stubs
    let tu_addr = &ASYNC_FN_PTR_STUB as *const AsyncFunctionPointer as usize;
    let noop_addr = task_noop as *const () as usize;
    let async_pairs: &[(&'static str, &'static str)] = &[
        ("_$sScS8IteratorV4nextxSgyYaF", "_$sScS8IteratorV4nextxSgyYaFTu"),
        ("_$sScs8IteratorV4nextxSgyYaKF", "_$sScs8IteratorV4nextxSgyYaKFTu"),
        ("_$sScT5valuexvg", "_$sScT5valuexvgTu"),
        ("_$sScT6results6ResultOyxq_Gvg", "_$sScT6results6ResultOyxq_GvgTu"),
        ("_$sScTss5NeverORs_rlE5valuexvg", "_$sScTss5NeverORs_rlE5valuexvgTu"),
        ("_$sScTss5NeverORszABRs_rlE5sleep11nanosecondsys6UInt64V_tYaKFZ", "_$sScTss5NeverORszABRs_rlE5sleep11nanosecondsys6UInt64V_tYaKFZTu"),
        ("_$sScTss5NeverORszABRs_rlE5yieldyyYaFZ", "_$sScTss5NeverORszABRs_rlE5yieldyyYaFZTu"),
        ("_$sScG22awaitAllRemainingTasks9isolationyScA_pSgYi_tYaF", "_$sScG22awaitAllRemainingTasks9isolationyScA_pSgYi_tYaFTu"),
        ("_$sScG22awaitAllRemainingTasksyyYaF", "_$sScG22awaitAllRemainingTasksyyYaFTu"),
        ("_$sScG4next9isolationxSgScA_pSgYi_tYaF", "_$sScG4next9isolationxSgScA_pSgYi_tYaFTu"),
        ("_$sScG8IteratorV4nextxSgyYaF", "_$sScG8IteratorV4nextxSgyYaFTu"),
        ("_$sScg10nextResults0B0Oyxq_GSgyYaKF", "_$sScg10nextResults0B0Oyxq_GSgyYaKFTu"),
        ("_$sScg22awaitAllRemainingTasksyyYaF", "_$sScg22awaitAllRemainingTasksyyYaFTu"),
        ("_$sScg4next9isolationxSgScA_pSgYi_tYaKF", "_$sScg4next9isolationxSgScA_pSgYi_tYaKFTu"),
        ("_$sScg8IteratorV4nextxSgyYaKF", "_$sScg8IteratorV4nextxSgyYaKFTu"),
        ("_$sScI4next7ElementQzSgyYaKFTj", "_$sScI4next7ElementQzSgyYaKFTjTu"),
        ("_$sScI4next9isolation7ElementQzSgScA_pSgYi_tYa7FailureQzYKFTj", "_$sScI4next9isolation7ElementQzSgScA_pSgYi_tYa7FailureQzYKFTjTu"),
        ("_$sScIsE4next9isolation7ElementQzSgScA_pSgYi_tYa7FailureQzYKF", "_$sScIsE4next9isolation7ElementQzSgScA_pSgYi_tYa7FailureQzYKFTu"),
    ];
    for &(fn_sym, tu_sym) in async_pairs {
        syms.insert(fn_sym, noop_addr);
        syms.insert(tu_sym, tu_addr);
    }

    #[cfg(target_arch = "x86_64")]
    {
        let swift_entries: &[(&'static str, usize)] = &[
            ("_$sScS10makeStream2of15bufferingPolicyScSyxG6stream_ScS12ContinuationVyx_G12continuationtxm_AG09BufferingE0Oyx__GtFZ", crate::swift_entry_addr!(obuntu_aot_as_make_stream)),
            ("_$sScs10makeStream2of8throwing15bufferingPolicyScsyxs5Error_pG6stream_Scs12ContinuationVyxsAE_p_G12continuationtxm_sAE_pmAI09BufferingF0OyxsAE_p__GtsAE_pRs_rlFZ", crate::swift_entry_addr!(obuntu_aot_as_make_stream)),
            ("_$sScS_15bufferingPolicy_ScSyxGxm_ScS12ContinuationV09BufferingB0Oyx__GyADyx_GXEtcfC", crate::swift_entry_addr!(obuntu_aot_as_init_build)),
            ("_$sScs_15bufferingPolicy_Scsyxs5Error_pGxm_Scs12ContinuationV09BufferingB0OyxsAB_p__GyAEyxsAB_p_GXEtcsAB_pRs_rlufC", crate::swift_entry_addr!(obuntu_aot_as_init_build)),
            ("_$sScS9unfolding8onCancelScSyxGxSgyYac_yyYbcSgtcfC", crate::swift_entry_addr!(obuntu_aot_as_init_unfolding)),
            ("_$sScs9unfoldingScsyxs5Error_pGxSgyYaKc_tcsAB_pRs_rlufC", crate::swift_entry_addr!(obuntu_aot_as_init_unfolding)),
            ("_$sScS17makeAsyncIteratorScS0C0Vyx_GyF", crate::swift_entry_addr!(obuntu_aot_as_make_iter)),
            ("_$sScs17makeAsyncIteratorScs0C0Vyxq__GyF", crate::swift_entry_addr!(obuntu_aot_as_make_iter)),
            ("_$sScS12ContinuationV5yieldyAB11YieldResultOyx__GxnF", crate::swift_entry_addr!(obuntu_aot_as_yield)),
            ("_$sScs12ContinuationV5yieldyAB11YieldResultOyxq___GxnF", crate::swift_entry_addr!(obuntu_aot_as_yield)),
            ("_$sScs12ContinuationV5yieldAB11YieldResultOyytq___GyytRszrlF", crate::swift_entry_addr!(obuntu_aot_as_yield)),
            ("_$sScS12ContinuationV6finishyyF", crate::swift_entry_addr!(obuntu_aot_as_finish)),
            ("_$sScs12ContinuationV6finish8throwingyq_Sgn_tF", crate::swift_entry_addr!(obuntu_aot_as_finish)),
            ("_$sScS12ContinuationV13onTerminationyAB0C0Oyx__GYbcSgvs", crate::swift_entry_addr!(obuntu_aot_as_set_on_term)),
            ("_$sScs12ContinuationV13onTerminationyAB0C0Oyxq___GYbcSgvs", crate::swift_entry_addr!(obuntu_aot_as_set_on_term)),
            ("_$sScT6cancelyyF", crate::swift_entry_addr!(obuntu_aot_task_cancel)),
            ("_$sScT16escalatePriority2toyScP_tF", noop_addr),
            ("_$sScT4hash4intoys6HasherVz_tF", crate::swift_entry_addr!(obuntu_aot_task_hash_into)),
            ("_$sScC12continuation8functionScCyxq_GSccyxq_G_SStcfC", crate::swift_entry_addr!(obuntu_aot_checked_cont_init)),
            ("_$sScC6resume9returningyxn_tF", crate::swift_entry_addr!(obuntu_aot_checked_cont_resume)),
            ("_$sScC6resume8throwingyq_n_tF", crate::swift_entry_addr!(obuntu_aot_checked_cont_resume)),
            ("_$sScG5groupScGyxGBp_tcfC", crate::swift_entry_addr!(obuntu_aot_task_group_init)),
            ("_$sScg5groupScgyxq_GBp_tcfC", crate::swift_entry_addr!(obuntu_aot_task_group_init)),
            ("_$sScG9cancelAllyyF", noop_addr),
            ("_$sScg9cancelAllyyF", noop_addr),
            ("_$sScg7isEmptySbvg", crate::swift_entry_addr!(obuntu_aot_task_group_is_empty)),
            ("_$sScG17makeAsyncIteratorScG0C0Vyx_GyF", crate::swift_entry_addr!(obuntu_aot_as_make_iter)),
            ("_$sScg17makeAsyncIteratorScg0C0Vyxq__GyF", crate::swift_entry_addr!(obuntu_aot_as_make_iter)),
            ("_$sSci17makeAsyncIterator0bC0QzyFTj", crate::swift_entry_addr!(obuntu_aot_as_make_iter)),
            ("_$sScisE3mapys16AsyncMapSequenceVyxqd__Gqd__7ElementQzYaclF", crate::swift_entry_addr!(obuntu_aot_async_seq_passthru)),
            ("_$sScisE10compactMapys020AsyncThrowingCompactB8SequenceVyxqd__Gqd__Sg7ElementQzYaKclF", crate::swift_entry_addr!(obuntu_aot_async_seq_passthru)),
            ("_$sSci10Foundations5UInt8V7ElementRtzrlE5linesAA17AsyncLineSequenceVyxGvg", crate::swift_entry_addr!(obuntu_aot_async_seq_passthru)),
        ];
        for &(k, v) in swift_entries {
            syms.insert(k, v);
        }
    }
}

#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
    use super::*;
    use crate::metadata::swift_int_metadata;
    use crate::swiftcc::call_swift_thunk;

    #[test]
    fn async_stream_metadata_and_make_stream_yield_finish_work() {
        let mut syms = HashMap::new();
        register_concurrency_overlay_symbols(&mut syms);

        for req in [
            "_$sScS12ContinuationVMa",
            "_$sScS12ContinuationVMn",
            "_$sScSMa",
            "_$sScSMn",
            "_$sScs12ContinuationVMa",
            "_$sScsMa",
            "_$sScTMa",
            "_$sScEMa",
            "_$sScCMa",
            "_$sScGMa",
            "_$sScgMa",
        ] {
            assert!(syms.contains_key(req), "missing concurrency symbol: {req}");
            assert_ne!(syms[req], 0);
        }

        // Verify AsyncStream.Continuation metadata accessor (ChatGPT ordinal 0x1e46)
        let int_meta = swift_int_metadata();
        let resp = ma_async_stream_cont(0x13f, int_meta);
        assert!(!resp.value.is_null());
        assert_eq!(resp.state, 0);
        let vwt = metadata_vwt(resp.value);
        assert!(!vwt.is_null());
        assert_eq!(unsafe { (*vwt).size }, 8);

        // Verify makeStream(of:bufferingPolicy:) Darwin 2-out-ptr ABI + yield + finish
        let mut stream_out: u64 = 0;
        let mut cont_out: u64 = 0;
        let (stream_h, cont_h, _) = call_swift_thunk(
            syms["_$sScS10makeStream2of15bufferingPolicyScSyxG6stream_ScS12ContinuationVyx_G12continuationtxm_AG09BufferingE0Oyx__GtFZ"] as u64,
            0,
            0,
            &mut stream_out as *mut u64 as u64,
            &mut cont_out as *mut u64 as u64,
            int_meta as u64,
            0,
        );
        assert_ne!(stream_out, 0);
        assert_eq!(stream_out, cont_out);
        assert_eq!(stream_h, stream_out);
        assert_eq!(cont_h, cont_out);

        let mut val: u64 = 42;
        call_swift_thunk(
            syms["_$sScS12ContinuationV5yieldyAB11YieldResultOyx__GxnF"] as u64,
            cont_h,
            0,
            &mut val as *mut u64 as u64,
            0,
            0,
            0,
        );
        {
            let mtx = stream_inner(stream_h).expect("valid stream");
            let g = mtx.lock().unwrap();
            assert_eq!(g.buffer.len(), 1);
            assert_eq!(u64::from_le_bytes(g.buffer[0][..8].try_into().unwrap()), 42);
            assert!(!g.finished);
        }
        call_swift_thunk(
            syms["_$sScS12ContinuationV6finishyyF"] as u64,
            cont_h,
            0,
            0,
            0,
            0,
            0,
        );
        assert!(stream_inner(stream_h).unwrap().lock().unwrap().finished);
    }
}
