//! `libswiftDispatch` and `libswiftos`.
//!
//! None of the value types here are `@frozen` (except `DispatchTimeoutResult`): they are resilient,
//! so arguments and `self` arrive by address, results are written through the result pointer, and
//! enum cases are numbered through the `...FWC` symbols.

#![allow(non_snake_case)]

use super::abi::{self, rd32, rd64, wr32, wr64};
use super::{arena, heap, interop, metadata, stdlib};
use crate::frameworks::{blocks, dispatch, objc};
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

macro_rules! swift_types {
    ($($f:ident = $make:expr;)*) => {
        $(fn $f() -> (u64, u64) {
            static T: OnceLock<(u64, u64)> = OnceLock::new();
            *T.get_or_init(|| $make)
        })*
    };
}

swift_types! {
    // enum QoSClass { background, utility, default, userInitiated, userInteractive, unspecified }
    t_qos_class = stdlib::make_enum_type("Dispatch", "DispatchQoS.QoSClass", &[], 6);
    // struct DispatchQoS { qosClass: QoSClass, relativePriority: Int }
    t_qos = stdlib::make_struct_type("Dispatch", "DispatchQoS", &[t_qos_class().1, stdlib::md_int()]);
    t_time = stdlib::make_value_type("Dispatch", "DispatchTime", false, metadata::builtins().i64);
    // enum DispatchTimeInterval { seconds(Int), milliseconds(Int), microseconds(Int), nanoseconds(Int), never }
    t_interval = stdlib::make_enum_type("Dispatch", "DispatchTimeInterval", &[stdlib::md_int(); 4], 1);
    t_timeout_result = stdlib::make_enum_type("Dispatch", "DispatchTimeoutResult", &[], 2);
    t_item_flags = stdlib::make_value_type("Dispatch", "DispatchWorkItemFlags", false, metadata::builtins().i64);
    // enum DispatchPredicate { onQueue(DispatchQueue), onQueueAsBarrier(DispatchQueue), notOnQueue(DispatchQueue) }
    t_predicate = stdlib::make_enum_type("Dispatch", "DispatchPredicate", &[metadata::any_object_metadata(); 3], 0);
    t_queue_attrs = stdlib::make_value_type("Dispatch", "DispatchQueue.Attributes", false, metadata::builtins().i64);
    // enum AutoreleaseFrequency { inherit, workItem, never }
    t_autorelease = stdlib::make_enum_type("Dispatch", "DispatchQueue.AutoreleaseFrequency", &[], 3);
    // struct SchedulerOptions { qos: DispatchQoS, flags: DispatchWorkItemFlags, group: DispatchGroup? }
    t_sched_options = stdlib::make_struct_type("Dispatch", "DispatchQueue.SchedulerOptions",
        &[t_qos().1, t_item_flags().1, metadata::any_object_metadata()]);
    t_sched_time = stdlib::make_value_type("Dispatch", "DispatchQueue.SchedulerTimeType", false, metadata::builtins().i64);
    t_sched_stride = stdlib::make_value_type("Dispatch", "DispatchQueue.SchedulerTimeType.Stride", false, metadata::builtins().i64);
    t_timer_flags = stdlib::make_value_type("Dispatch", "DispatchSource.TimerFlags", false, metadata::builtins().i64);
    t_fs_event = stdlib::make_value_type("Dispatch", "DispatchSource.FileSystemEvent", false, metadata::builtins().i64);
    t_work_item = stdlib::make_class_type("Dispatch", "DispatchWorkItem", ITEM_SIZE, crate::entry_addr!(obuntu_dwi_destroy));
    // struct Logger { logObject: OSLog }
    t_logger = stdlib::make_struct_type("os", "Logger", &[metadata::any_object_metadata()]);
    t_signposter = stdlib::make_struct_type("os", "OSSignposter", &[metadata::any_object_metadata()]);
    t_signpost_id = stdlib::make_value_type("os", "OSSignpostID", false, metadata::builtins().i64);
    t_signpost_error = stdlib::make_enum_type("os", "OSSignpostError", &[], 2);
    t_signpost_state = stdlib::make_class_type("os", "OSSignpostIntervalState", 32, crate::entry_addr!(obuntu_os_signpost_state_destroy));
}

extern "C" fn metadata_of<const TAG: u8>(_req: u64) -> metadata::MetadataResponse {
    let value = match TAG {
        0 => t_qos_class(),
        1 => t_qos(),
        2 => t_time(),
        3 => t_interval(),
        4 => t_timeout_result(),
        5 => t_item_flags(),
        6 => t_predicate(),
        7 => t_queue_attrs(),
        8 => t_autorelease(),
        9 => t_sched_options(),
        10 => t_sched_time(),
        11 => t_sched_stride(),
        12 => t_timer_flags(),
        13 => t_fs_event(),
        14 => t_work_item(),
        15 => t_logger(),
        16 => t_signposter(),
        17 => t_signpost_id(),
        18 => t_signpost_error(),
        _ => t_signpost_state(),
    }
    .1;
    metadata::MetadataResponse { value, state: metadata::STATE_COMPLETE }
}

fn c_fn(name: &str) -> u64 {
    dispatch::resolve(name).unwrap_or_else(|| abi::fatal(&format!("libdispatch lacks {name}")))
}
macro_rules! call_c {
    ($name:literal, fn($($t:ty),*) $(-> $r:ty)?, $($a:expr),*) => {{
        static F: OnceLock<u64> = OnceLock::new();
        let f: extern "C" fn($($t),*) $(-> $r)? = unsafe { std::mem::transmute(*F.get_or_init(|| c_fn($name))) };
        f($($a),*)
    }};
}

/// A block calling `func(context)`: gives the `_f` form to libdispatch calls that only take blocks.
#[repr(C)]
struct FnBlock {
    isa: u64,
    flags: i32,
    reserved: i32,
    invoke: extern "C" fn(*const FnBlock),
    descriptor: *const [u64; 2],
    func: extern "C" fn(*mut c_void),
    context: *mut c_void,
}

impl FnBlock {
    fn new(func: extern "C" fn(*mut c_void), context: *mut c_void) -> FnBlock {
        static DESCRIPTOR: [u64; 2] = [0, std::mem::size_of::<FnBlock>() as u64];
        extern "C" fn invoke(b: *const FnBlock) {
            let b = unsafe { &*b };
            (b.func)(b.context);
        }
        let isa = objc::resolve("__NSConcreteStackBlock").unwrap_or(0);
        FnBlock { isa, flags: 0, reserved: 0, invoke, descriptor: &DESCRIPTOR, func, context }
    }
}

fn barrier_async_f(queue: u64, context: *mut c_void, func: extern "C" fn(*mut c_void)) {
    let b = FnBlock::new(func, context);
    call_c!("_dispatch_barrier_async", fn(u64, *const FnBlock), queue, &b);
}
fn barrier_sync_f(queue: u64, context: *mut c_void, func: extern "C" fn(*mut c_void)) {
    let b = FnBlock::new(func, context);
    call_c!("_dispatch_barrier_sync", fn(u64, *const FnBlock), queue, &b);
}

// ---------------------------------------------------------------- QoS

/// `qos_class_t` of each `QoSClass` case.
const QOS_RAW: [u32; 6] = [0x09, 0x11, 0x15, 0x19, 0x21, 0];
const QOS_UNSPECIFIED: u32 = 5;

extern "C" fn body_qos_preset<const CASE: u32>(f: &mut abi::Frame) {
    metadata::vw_enum_inject(f.indirect, CASE, t_qos_class().1);
    wr64(f.indirect + 8, 0);
}
crate::swift_entry!(obuntu_dqos_background, body_qos_preset::<0>);
crate::swift_entry!(obuntu_dqos_utility, body_qos_preset::<1>);
crate::swift_entry!(obuntu_dqos_default, body_qos_preset::<2>);
crate::swift_entry!(obuntu_dqos_user_initiated, body_qos_preset::<3>);
crate::swift_entry!(obuntu_dqos_user_interactive, body_qos_preset::<4>);
crate::swift_entry!(obuntu_dqos_unspecified, body_qos_preset::<QOS_UNSPECIFIED>);

fn qos_raw(p: u64) -> u32 {
    QOS_RAW[metadata::vw_enum_case(p, t_qos_class().1) as usize]
}

// ---------------------------------------------------------------- time

extern "C" fn body_time_now(f: &mut abi::Frame) {
    wr64(f.indirect, call_c!("_dispatch_time", fn(u64, i64) -> u64, 0, 0));
}
crate::swift_entry!(obuntu_dtime_now, body_time_now);

const FOREVER: u64 = u64::MAX;

extern "C" fn body_time_distant_future(f: &mut abi::Frame) {
    wr64(f.indirect, FOREVER);
}
crate::swift_entry!(obuntu_dtime_distant_future, body_time_distant_future);

extern "C" fn body_time_uptime(f: &mut abi::Frame) {
    f.ret1(rd64(f.self_));
}
crate::swift_entry!(obuntu_dtime_uptime, body_time_uptime);

/// Nanoseconds of a `DispatchTimeInterval`, or `None` for `.never`.
fn interval_ns(p: u64) -> Option<i64> {
    let unit = match metadata::vw_enum_case(p, t_interval().1) {
        0 => 1_000_000_000,
        1 => 1_000_000,
        2 => 1_000,
        3 => 1,
        _ => return None,
    };
    Some((rd64(p) as i64).saturating_mul(unit))
}

fn time_plus(base: u64, delta: Option<i64>) -> u64 {
    match delta {
        Some(ns) => call_c!("_dispatch_time", fn(u64, i64) -> u64, base, ns),
        None => FOREVER,
    }
}

fn seconds_to_ns(s: f64) -> Option<i64> {
    let ns = s * 1e9;
    if ns.is_nan() || ns >= i64::MAX as f64 { None } else { Some(ns as i64) }
}

// DispatchTime + Double
extern "C" fn body_time_plus_seconds(f: &mut abi::Frame) {
    wr64(f.indirect, time_plus(rd64(f.arg(0)), seconds_to_ns(f64::from_bits(f.xmm[0]))));
}
crate::swift_entry!(obuntu_dtime_plus_seconds, body_time_plus_seconds);

// DispatchTime + DispatchTimeInterval
extern "C" fn body_time_plus_interval(f: &mut abi::Frame) {
    wr64(f.indirect, time_plus(rd64(f.arg(0)), interval_ns(f.arg(1))));
}
crate::swift_entry!(obuntu_dtime_plus_interval, body_time_plus_interval);

extern "C" fn body_interval_eq(f: &mut abi::Frame) {
    f.ret1((interval_ns(f.arg(0)) == interval_ns(f.arg(1))) as u64);
}
crate::swift_entry!(obuntu_dinterval_eq, body_interval_eq);

// `DispatchTimeoutResult` is frozen: passed as its case number.
extern "C" fn body_timeout_result_eq(f: &mut abi::Frame) {
    f.ret1((f.arg(0) as u8 == f.arg(1) as u8) as u64);
}
crate::swift_entry!(obuntu_dtimeout_eq, body_timeout_result_eq);

// ---------------------------------------------------------------- option sets

extern "C" fn body_option<const BITS: u64>(f: &mut abi::Frame) {
    wr64(f.indirect, BITS);
}
const ITEM_BARRIER: u64 = 0x1;
crate::swift_entry!(obuntu_dwif_barrier, body_option::<ITEM_BARRIER>);
crate::swift_entry!(obuntu_dwif_inherit_qos, body_option::<0x10>);
const ATTR_CONCURRENT: u64 = 0x2;
const ATTR_INACTIVE: u64 = 0x4;
crate::swift_entry!(obuntu_dqa_concurrent, body_option::<ATTR_CONCURRENT>);
crate::swift_entry!(obuntu_dfs_delete, body_option::<0x1>);
crate::swift_entry!(obuntu_dfs_write, body_option::<0x2>);
crate::swift_entry!(obuntu_dfs_rename, body_option::<0x20>);

// ---------------------------------------------------------------- queues

extern "C" fn body_queue_main(f: &mut abi::Frame) {
    // `class var main`: returned at +1
    let q = dispatch::resolve("__dispatch_main_q").unwrap_or(0);
    f.ret1(interop::objc_retain(q));
}
crate::swift_entry!(obuntu_dq_main, body_queue_main);

extern "C" fn body_queue_global(f: &mut abi::Frame) {
    let q = call_c!("_dispatch_get_global_queue", fn(isize, usize) -> u64, qos_raw(f.arg(0)) as isize, 0);
    f.ret1(interop::objc_retain(q));
}
crate::swift_entry!(obuntu_dq_global, body_queue_global);

// DispatchQueue(label:qos:attributes:autoreleaseFrequency:target:)
extern "C" fn body_queue_init(f: &mut abi::Frame) {
    let label = std::ffi::CString::new(stdlib::string_to_rust(f.arg(0), f.arg(1))).unwrap_or_default();
    let (qos, attributes, frequency, target) = (f.arg(2), rd64(f.arg(3)), f.arg(4), f.arg(5));
    let mut attr = if attributes & ATTR_CONCURRENT != 0 { c_fn("__dispatch_queue_attr_concurrent") } else { 0 };
    if attributes & ATTR_INACTIVE != 0 {
        attr = call_c!("_dispatch_queue_attr_make_initially_inactive", fn(u64) -> u64, attr);
    }
    let frequency = metadata::vw_enum_case(frequency, t_autorelease().1);
    if frequency != 0 {
        attr = call_c!("_dispatch_queue_attr_make_with_autorelease_frequency", fn(u64, u64) -> u64, attr, frequency as u64);
    }
    let class = qos_raw(qos);
    if class != 0 {
        let priority = rd64(qos + 8) as i32;
        attr = call_c!("_dispatch_queue_attr_make_with_qos_class", fn(u64, u32, i32) -> u64, attr, class, priority);
    }
    let q = call_c!("_dispatch_queue_create_with_target$V2", fn(u64, u64, u64) -> u64, label.as_ptr() as u64, attr, target);
    interop::objc_release(target); // __owned
    f.ret1(q);
}
crate::swift_entry!(obuntu_dq_init, body_queue_init);

/// Submit `block` (borrowed: dispatch copies it) with `DispatchWorkItemFlags`.
fn submit(queue: u64, group: u64, flags: u64, block: u64) {
    if flags & ITEM_BARRIER != 0 {
        if group != 0 {
            // the group stays entered until the barrier block has run
            let job = Box::new((block_copy(block), interop::objc_retain(group)));
            call_c!("_dispatch_group_enter", fn(u64), group);
            extern "C" fn run(ctx: *mut c_void) {
                let (block, group) = *unsafe { Box::from_raw(ctx as *mut (u64, u64)) };
                blocks::invoke(block as *mut u8);
                blocks::release(block as *mut u8);
                call_c!("_dispatch_group_leave", fn(u64), group);
                interop::objc_release(group);
            }
            barrier_async_f(queue, Box::into_raw(job) as *mut c_void, run);
        } else {
            call_c!("_dispatch_barrier_async", fn(u64, u64), queue, block);
        }
    } else if group != 0 {
        call_c!("_dispatch_group_async", fn(u64, u64, u64), group, queue, block);
    } else {
        call_c!("_dispatch_async", fn(u64, u64), queue, block);
    }
}

fn block_copy(block: u64) -> u64 {
    blocks::copy(block as *const u8) as u64
}

// DispatchQueue.async(group:qos:flags:execute:)
extern "C" fn body_queue_async(f: &mut abi::Frame) {
    submit(f.self_, f.arg(0), rd64(f.arg(2)), f.arg(3));
}
crate::swift_entry!(obuntu_dq_async, body_queue_async);

// DispatchQueue.asyncAfter(deadline:qos:flags:execute:)
extern "C" fn body_queue_after(f: &mut abi::Frame) {
    call_c!("_dispatch_after", fn(u64, u64, u64), rd64(f.arg(0)), f.self_, f.arg(3));
}
crate::swift_entry!(obuntu_dq_after, body_queue_after);

/// A `() throws -> T` closure being run on a queue on behalf of a blocked caller.
struct SyncCall {
    call: abi::SwiftCall,
}
extern "C" fn run_sync(p: *mut c_void) {
    abi::invoke(&mut unsafe { &mut *(p as *mut SyncCall) }.call);
}

fn queue_sync(f: &mut abi::Frame, func: u64, context: u64, barrier: bool) {
    let mut s = SyncCall { call: abi::SwiftCall { func, self_: context, indirect: f.indirect, ..Default::default() } };
    let p = &mut s as *mut SyncCall as *mut c_void;
    if barrier {
        barrier_sync_f(f.self_, p, run_sync);
    } else {
        call_c!("_dispatch_sync_f", fn(u64, *mut c_void, extern "C" fn(*mut c_void)), f.self_, p, run_sync);
    }
    f.error = s.call.error;
    f.ret = s.call.ret;
    f.fret = s.call.fret;
}

// DispatchQueue.sync<T>(execute: () throws -> T) rethrows -> T
extern "C" fn body_queue_sync(f: &mut abi::Frame) {
    queue_sync(f, f.arg(0), f.arg(1), false);
}
crate::swift_entry!(obuntu_dq_sync, body_queue_sync);

// DispatchQueue.sync<T>(flags:execute:)
extern "C" fn body_queue_sync_flags(f: &mut abi::Frame) {
    let barrier = rd64(f.arg(0)) & ITEM_BARRIER != 0;
    queue_sync(f, f.arg(1), f.arg(2), barrier);
}
crate::swift_entry!(obuntu_dq_sync_flags, body_queue_sync_flags);

// DispatchQueue.concurrentPerform(iterations: Int, execute: (Int) -> Void)
extern "C" fn body_concurrent_perform(f: &mut abi::Frame) {
    let (n, func, context) = (f.arg(0) as i64, f.arg(1), f.arg(2));
    if n <= 0 {
        return;
    }
    let next = AtomicU64::new(0);
    let threads = std::thread::available_parallelism().map(|c| c.get()).unwrap_or(1).min(n as usize);
    let work = || loop {
        let i = next.fetch_add(1, Ordering::Relaxed);
        if i >= n as u64 {
            break;
        }
        abi::call_self(func, context, &[i]);
    };
    std::thread::scope(|s| {
        for _ in 1..threads {
            s.spawn(|| {
                crate::frameworks::tsd::ensure();
                work()
            });
        }
        work();
    });
}
crate::swift_entry!(obuntu_dq_concurrent_perform, body_concurrent_perform);

// _dispatchPreconditionTest(_ condition: DispatchPredicate) -> Bool
extern "C" fn body_precondition(f: &mut abi::Frame) {
    extern "C" {
        fn getpid() -> i32;
        fn gettid() -> i32;
    }
    let p = f.arg(0);
    let main = dispatch::resolve("__dispatch_main_q").unwrap_or(0);
    let is_main_queue = rd64(p) == main;
    let on_main = unsafe { getpid() == gettid() };
    let not_on = metadata::vw_enum_case(p, t_predicate().1) == 2;
    // Only the main queue is bound to one thread; a worker of another queue is never the main
    // thread unless it runs a `sync` body there, so nothing can be disproved for other queues.
    f.ret1((!is_main_queue || on_main != not_on) as u64);
}
crate::swift_entry!(obuntu_dprecondition, body_precondition);

extern "C" fn body_queue_serial_executor(f: &mut abi::Frame) {
    f.ret2(f.self_, 0);
}
crate::swift_entry!(obuntu_dq_serial_exec, body_queue_serial_executor);

// SchedulerTimeType.init(_: DispatchTime) and Stride constructors (nanoseconds)
extern "C" fn body_sched_time(f: &mut abi::Frame) {
    wr64(f.indirect, rd64(f.arg(0)));
}
crate::swift_entry!(obuntu_dq_sched_time, body_sched_time);
extern "C" fn body_stride_int<const UNIT: i64>(f: &mut abi::Frame) {
    wr64(f.indirect, (f.arg(0) as i64).saturating_mul(UNIT) as u64);
}
crate::swift_entry!(obuntu_dq_stride_s, body_stride_int::<1_000_000_000>);
crate::swift_entry!(obuntu_dq_stride_ms, body_stride_int::<1_000_000>);
extern "C" fn body_stride_double(f: &mut abi::Frame) {
    wr64(f.indirect, seconds_to_ns(f64::from_bits(f.xmm[0])).unwrap_or(i64::MAX) as u64);
}
crate::swift_entry!(obuntu_dq_stride_double, body_stride_double);

// ---------------------------------------------------------------- DispatchWorkItem

// { header, block, flags, cancelled, group entered until the item first completes }
const ITEM_SIZE: u32 = 48;
const ITEM_BLOCK: u64 = 16;
const ITEM_FLAGS: u64 = 24;
const ITEM_CANCELLED: u64 = 32;

fn item_init(f: &mut abi::Frame, flags: u64, block: u64) {
    let obj = f.self_;
    wr64(obj + ITEM_BLOCK, block_copy(block));
    wr64(obj + ITEM_FLAGS, flags);
    wr64(obj + ITEM_CANCELLED, 0);
    f.ret1(obj);
}
// DispatchWorkItem.init(qos:flags:block:) / init(flags:block:)
extern "C" fn body_item_init_qos(f: &mut abi::Frame) {
    item_init(f, rd64(f.arg(1)), f.arg(2));
}
crate::swift_entry!(obuntu_dwi_init_qos, body_item_init_qos);
extern "C" fn body_item_init(f: &mut abi::Frame) {
    item_init(f, rd64(f.arg(0)), f.arg(1));
}
crate::swift_entry!(obuntu_dwi_init, body_item_init);

extern "C" fn body_item_destroy(f: &mut abi::Frame) {
    blocks::release(rd64(f.self_ + ITEM_BLOCK) as *mut u8);
    heap::swift_deallocObject(f.self_, ITEM_SIZE as usize, 7);
}
crate::swift_entry!(obuntu_dwi_destroy, body_item_destroy);

extern "C" fn body_item_cancel(f: &mut abi::Frame) {
    abi::atomic64(f.self_ + ITEM_CANCELLED).store(1, Ordering::Release);
}
crate::swift_entry!(obuntu_dwi_cancel, body_item_cancel);

/// Run a work item unless it was cancelled meanwhile; consumes one reference.
extern "C" fn run_item(p: *mut c_void) {
    let item = p as u64;
    if abi::atomic64(item + ITEM_CANCELLED).load(Ordering::Acquire) == 0 {
        blocks::invoke(rd64(item + ITEM_BLOCK) as *mut u8);
    }
    heap::swift_release(item);
}

// DispatchQueue.async(execute: DispatchWorkItem)
extern "C" fn body_queue_async_item(f: &mut abi::Frame) {
    let item = heap::swift_retain(f.arg(0)) as *mut c_void;
    if rd64(f.arg(0) + ITEM_FLAGS) & ITEM_BARRIER != 0 {
        barrier_async_f(f.self_, item, run_item);
    } else {
        call_c!("_dispatch_async_f", fn(u64, *mut c_void, extern "C" fn(*mut c_void)), f.self_, item, run_item);
    }
}
crate::swift_entry!(obuntu_dq_async_item, body_queue_async_item);

// DispatchQueue.asyncAfter(deadline:execute: DispatchWorkItem)
extern "C" fn body_queue_after_item(f: &mut abi::Frame) {
    let item = heap::swift_retain(f.arg(1)) as *mut c_void;
    call_c!("_dispatch_after_f", fn(u64, u64, *mut c_void, extern "C" fn(*mut c_void)), rd64(f.arg(0)), f.self_, item, run_item);
}
crate::swift_entry!(obuntu_dq_after_item, body_queue_after_item);

// ---------------------------------------------------------------- groups and semaphores

// DispatchGroup.notify(qos:flags:queue:execute:)
extern "C" fn body_group_notify(f: &mut abi::Frame) {
    call_c!("_dispatch_group_notify", fn(u64, u64, u64), f.self_, f.arg(2), f.arg(3));
}
crate::swift_entry!(obuntu_dgroup_notify, body_group_notify);

extern "C" fn body_group_wait(f: &mut abi::Frame) {
    call_c!("_dispatch_group_wait", fn(u64, u64) -> isize, f.self_, FOREVER);
}
crate::swift_entry!(obuntu_ddgroup_wait, body_group_wait);

extern "C" fn body_sem_signal(f: &mut abi::Frame) {
    f.ret1(call_c!("_dispatch_semaphore_signal", fn(u64) -> isize, f.self_) as u64);
}
crate::swift_entry!(obuntu_dsem_signal, body_sem_signal);

extern "C" fn body_sem_wait(f: &mut abi::Frame) {
    call_c!("_dispatch_semaphore_wait", fn(u64, u64) -> isize, f.self_, FOREVER);
}
crate::swift_entry!(obuntu_dsem_wait, body_sem_wait);

// DispatchSemaphore.wait(timeout: DispatchTime) -> DispatchTimeoutResult { success, timedOut }
extern "C" fn body_sem_wait_timeout(f: &mut abi::Frame) {
    let r = call_c!("_dispatch_semaphore_wait", fn(u64, u64) -> isize, f.self_, rd64(f.arg(0)));
    f.ret1((r != 0) as u64);
}
crate::swift_entry!(obuntu_dsem_wait_timeout, body_sem_wait_timeout);

// ---------------------------------------------------------------- sources (self is the source itself)

// DispatchSource.makeTimerSource(flags:queue:)
extern "C" fn body_source_timer(f: &mut abi::Frame) {
    let ty = c_fn("__dispatch_source_type_timer");
    f.ret1(call_c!("_dispatch_source_create", fn(u64, u64, u64, u64) -> u64, ty, 0, rd64(f.arg(0)), f.arg(1)));
}
crate::swift_entry!(obuntu_dsource_timer, body_source_timer);

// DispatchSource.makeFileSystemObjectSource(fileDescriptor:eventMask:queue:)
extern "C" fn body_source_vnode(f: &mut abi::Frame) {
    let ty = c_fn("__dispatch_source_type_vnode");
    let fd = f.arg(0) as u32 as u64;
    f.ret1(call_c!("_dispatch_source_create", fn(u64, u64, u64, u64) -> u64, ty, fd, rd64(f.arg(1)), f.arg(2)));
}
crate::swift_entry!(obuntu_dsource_vnode, body_source_vnode);

// setEventHandler(qos:flags:handler:) / setCancelHandler(qos:flags:handler:)
extern "C" fn body_source_event(f: &mut abi::Frame) {
    call_c!("_dispatch_source_set_event_handler", fn(u64, u64), f.self_, f.arg(2));
}
crate::swift_entry!(obuntu_dsource_event, body_source_event);
extern "C" fn body_source_on_cancel(f: &mut abi::Frame) {
    call_c!("_dispatch_source_set_cancel_handler", fn(u64, u64), f.self_, f.arg(2));
}
crate::swift_entry!(obuntu_dsource_on_cancel, body_source_on_cancel);
extern "C" fn body_source_resume(f: &mut abi::Frame) {
    call_c!("_dispatch_resume", fn(u64), f.self_);
}
crate::swift_entry!(obuntu_dsource_resume, body_source_resume);
extern "C" fn body_source_suspend(f: &mut abi::Frame) {
    call_c!("_dispatch_suspend", fn(u64), f.self_);
}
crate::swift_entry!(obuntu_dsource_suspend, body_source_suspend);
extern "C" fn body_source_cancel(f: &mut abi::Frame) {
    call_c!("_dispatch_source_cancel", fn(u64), f.self_);
}
crate::swift_entry!(obuntu_dsource_cancel, body_source_cancel);

fn schedule(source: u64, start: u64, repeat: Option<i64>, leeway: u64) {
    let repeat = repeat.filter(|&r| r > 0).map(|r| r as u64).unwrap_or(FOREVER);
    let leeway = interval_ns(leeway).unwrap_or(i64::MAX).max(0) as u64;
    call_c!("_dispatch_source_set_timer", fn(u64, u64, u64, u64), source, start, repeat, leeway);
}
// schedule(deadline:repeating: Double, leeway:)
extern "C" fn body_schedule_double(f: &mut abi::Frame) {
    schedule(f.self_, rd64(f.arg(0)), seconds_to_ns(f64::from_bits(f.xmm[0])), f.arg(1));
}
crate::swift_entry!(obuntu_dsource_schedule_double, body_schedule_double);
// schedule(deadline:repeating: DispatchTimeInterval, leeway:)
extern "C" fn body_schedule_interval(f: &mut abi::Frame) {
    schedule(f.self_, rd64(f.arg(0)), interval_ns(f.arg(1)), f.arg(2));
}
crate::swift_entry!(obuntu_dsource_schedule_interval, body_schedule_interval);

// ---------------------------------------------------------------- os.Logger / OSLog / OSSignposter

/// A retained `OSLog` (`OS_os_log`) carrying its subsystem and category (C strings at +16, +24).
fn os_log_object(subsystem: &str, category: &str) -> u64 {
    static CLASS: OnceLock<u64> = OnceLock::new();
    let class = *CLASS.get_or_init(|| objc::define_class("OS_os_log", objc::class_by_name("NSObject"), 24));
    let obj = unsafe { objc::msg_send(class, "alloc", &[]) };
    wr64(obj + 16, abi::leak_cstr(subsystem));
    wr64(obj + 24, abi::leak_cstr(category));
    obj
}

fn default_log() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| os_log_object("", "default"))
}

extern "C" fn body_os_log_default(f: &mut abi::Frame) {
    f.ret1(interop::objc_retain(default_log()));
}
crate::swift_entry!(obuntu_os_log_default, body_os_log_default);

// Logger(subsystem:category:) / OSSignposter(subsystem:category:), strings __owned
extern "C" fn body_logger_init(f: &mut abi::Frame) {
    let (subsystem, category) = (stdlib::string_to_rust(f.arg(0), f.arg(1)), stdlib::string_to_rust(f.arg(2), f.arg(3)));
    wr64(f.indirect, os_log_object(&subsystem, &category));
    heap::swift_bridgeObjectRelease(f.arg(1));
    heap::swift_bridgeObjectRelease(f.arg(3));
}
crate::swift_entry!(obuntu_os_logger_init, body_logger_init);

// Logger(_ logObj: OSLog) / OSSignposter(logHandle: OSLog), __owned
extern "C" fn body_logger_from_log(f: &mut abi::Frame) {
    wr64(f.indirect, f.arg(0));
}
crate::swift_entry!(obuntu_os_logger_from_log, body_logger_from_log);

// OSSignposter(logger: Logger): Logger @in
extern "C" fn body_signposter_from_logger(f: &mut abi::Frame) {
    wr64(f.indirect, rd64(f.arg(0)));
}
crate::swift_entry!(obuntu_os_signposter_from_logger, body_signposter_from_logger);

// Logger.logObject / OSSignposter.logHandle
extern "C" fn body_logger_object(f: &mut abi::Frame) {
    f.ret1(interop::objc_retain(rd64(f.self_)));
}
crate::swift_entry!(obuntu_os_logger_object, body_logger_object);

// os_log(_: OSLogType, dso:, log:, _: StaticString, _: CVarArg...)
extern "C" fn body_os_log(f: &mut abi::Frame) {
    if std::env::var_os("OBUNTU_MAC_DEBUG").is_none() {
        return;
    }
    // StaticString is (pointer, length, flags) after the log object
    let (p, n) = (f.arg(3), f.arg(4) as usize);
    if p >= 0x10000 && n < 4096 {
        eprintln!("os_log: {}", String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(p as *const u8, n) }));
    }
}
crate::swift_entry!(obuntu_os_log, body_os_log);

// Signposts are recorded only while a tool such as Instruments is attached: never here, which
// `OSLog.signpostsEnabled` reports truthfully.
extern "C" fn body_signposts_enabled(f: &mut abi::Frame) {
    f.ret1(0);
}
crate::swift_entry!(obuntu_os_signposts_enabled, body_signposts_enabled);
extern "C" fn body_signpost_emit(_f: &mut abi::Frame) {}
crate::swift_entry!(obuntu_os_signpost_emit, body_signpost_emit);

extern "C" fn body_signpost_id_new(f: &mut abi::Frame) {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    wr64(f.indirect, NEXT.fetch_add(1, Ordering::Relaxed));
}
crate::swift_entry!(obuntu_os_signpost_id_new, body_signpost_id_new);
// OSSignpostID(log:object:): the same object gives the same id
extern "C" fn body_signpost_id_object(f: &mut abi::Frame) {
    wr64(f.indirect, f.arg(1));
}
crate::swift_entry!(obuntu_os_signpost_id_object, body_signpost_id_object);
extern "C" fn body_signpost_id_raw(f: &mut abi::Frame) {
    f.ret1(rd64(f.self_));
}
crate::swift_entry!(obuntu_os_signpost_id_raw, body_signpost_id_raw);
crate::swift_entry!(obuntu_os_signpost_id_exclusive, body_option::<0xeeee_b0b5_b2b2_eeee>);

// OSSignpostIntervalState { id: OSSignpostID, isOpen: Bool }
extern "C" fn body_signpost_state_init(f: &mut abi::Frame) {
    wr64(f.self_ + 16, rd64(f.arg(0)));
    wr32(f.self_ + 24, (f.arg(1) & 1) as u32);
    f.ret1(f.self_);
}
crate::swift_entry!(obuntu_os_signpost_state_init, body_signpost_state_init);
extern "C" fn body_signpost_state_destroy(f: &mut abi::Frame) {
    heap::swift_deallocObject(f.self_, 32, 7);
}
crate::swift_entry!(obuntu_os_signpost_state_destroy, body_signpost_state_destroy);
extern "C" fn body_signpost_state_id(f: &mut abi::Frame) {
    wr64(f.indirect, rd64(f.self_ + 16));
}
crate::swift_entry!(obuntu_os_signpost_state_id, body_signpost_state_id);
// checkForErrorAndConsumeState(state:) -> OSSignpostError { noError, doubleEnd }
extern "C" fn body_signpost_consume(f: &mut abi::Frame) {
    let was_open = rd32(f.arg(0) + 24) != 0;
    wr32(f.arg(0) + 24, 0);
    metadata::vw_enum_inject(f.indirect, !was_open as u32, t_signpost_error().1);
}
crate::swift_entry!(obuntu_os_signpost_consume, body_signpost_consume);

// os_log_type_t / os_signpost_type_t constants (C enums, returned directly)
extern "C" fn body_c_enum<const V: u64>(f: &mut abi::Frame) {
    f.ret1(V);
}
crate::swift_entry!(obuntu_os_const_0, body_c_enum::<0>);
crate::swift_entry!(obuntu_os_const_1, body_c_enum::<1>);
crate::swift_entry!(obuntu_os_const_2, body_c_enum::<2>);
crate::swift_entry!(obuntu_os_const_16, body_c_enum::<16>);
crate::swift_entry!(obuntu_os_const_17, body_c_enum::<17>);

// ---------------------------------------------------------------- symbols

fn equatable(type_desc: u64, eq: u64) -> u64 {
    stdlib::make_conformance_desc(stdlib::proto_equatable(), type_desc, &[eq])
}

/// `(mangled type stem, accessor, (descriptor, metadata))`
fn types() -> &'static [(&'static str, u64, (u64, u64))] {
    static T: OnceLock<Vec<(&'static str, u64, (u64, u64))>> = OnceLock::new();
    macro_rules! t {
        ($($stem:literal $tag:literal $ty:ident;)*) => { vec![$(($stem, metadata_of::<$tag> as *const () as u64, $ty())),*] };
    }
    T.get_or_init(|| {
        t! {
            "_$s8Dispatch0A3QoSV0B6SClassO" 0 t_qos_class;
            "_$s8Dispatch0A3QoSV" 1 t_qos;
            "_$s8Dispatch0A4TimeV" 2 t_time;
            "_$s8Dispatch0A12TimeIntervalO" 3 t_interval;
            "_$s8Dispatch0A13TimeoutResultO" 4 t_timeout_result;
            "_$s8Dispatch0A13WorkItemFlagsV" 5 t_item_flags;
            "_$s8Dispatch0A9PredicateO" 6 t_predicate;
            "_$sSo17OS_dispatch_queueC8DispatchE10AttributesV" 7 t_queue_attrs;
            "_$sSo17OS_dispatch_queueC8DispatchE20AutoreleaseFrequencyO" 8 t_autorelease;
            "_$sSo17OS_dispatch_queueC8DispatchE16SchedulerOptionsV" 9 t_sched_options;
            "_$sSo17OS_dispatch_queueC8DispatchE17SchedulerTimeTypeV" 10 t_sched_time;
            "_$sSo17OS_dispatch_queueC8DispatchE17SchedulerTimeTypeV6StrideV" 11 t_sched_stride;
            "_$sSo18OS_dispatch_sourceC8DispatchE10TimerFlagsV" 12 t_timer_flags;
            "_$sSo18OS_dispatch_sourceC8DispatchE15FileSystemEventV" 13 t_fs_event;
            "_$s8Dispatch0A8WorkItemC" 14 t_work_item;
            "_$s2os6LoggerV" 15 t_logger;
            "_$s2os12OSSignposterV" 16 t_signposter;
            "_$s2os12OSSignpostIDV" 17 t_signpost_id;
            "_$s2os15OSSignpostErrorO" 18 t_signpost_error;
            "_$s2os23OSSignpostIntervalStateC" 19 t_signpost_state;
        }
    })
}

/// Enum cases by `FWC` symbol.
fn enum_case(name: &str) -> Option<u32> {
    Some(match name.strip_suffix("FWC")? {
        "_$s8Dispatch0A3QoSV0B6SClassO10backgroundyA2Em" => 0,
        "_$s8Dispatch0A3QoSV0B6SClassO7utilityyA2Em" => 1,
        "_$s8Dispatch0A3QoSV0B6SClassO7defaultyA2Em" => 2,
        "_$s8Dispatch0A3QoSV0B6SClassO13userInitiatedyA2Em" => 3,
        "_$s8Dispatch0A3QoSV0B6SClassO15userInteractiveyA2Em" => 4,
        "_$s8Dispatch0A3QoSV0B6SClassO11unspecifiedyA2Em" => QOS_UNSPECIFIED,
        "_$s8Dispatch0A12TimeIntervalO7secondsyACSicACm" => 0,
        "_$s8Dispatch0A12TimeIntervalO12millisecondsyACSicACm" => 1,
        "_$s8Dispatch0A12TimeIntervalO12microsecondsyACSicACm" => 2,
        "_$s8Dispatch0A12TimeIntervalO11nanosecondsyACSicACm" => 3,
        "_$s8Dispatch0A12TimeIntervalO5neveryA2Cm" => 4,
        "_$s8Dispatch0A9PredicateO7onQueueyACSo17OS_dispatch_queueCcACm" => 0,
        "_$s8Dispatch0A9PredicateO16onQueueAsBarrieryACSo17OS_dispatch_queueCcACm" => 1,
        "_$s8Dispatch0A9PredicateO10notOnQueueyACSo17OS_dispatch_queueCcACm" => 2,
        "_$sSo17OS_dispatch_queueC8DispatchE20AutoreleaseFrequencyO7inherityA2Em" => 0,
        "_$sSo17OS_dispatch_queueC8DispatchE20AutoreleaseFrequencyO8workItemyA2Em" => 1,
        "_$sSo17OS_dispatch_queueC8DispatchE20AutoreleaseFrequencyO5neveryA2Em" => 2,
        "_$s2os15OSSignpostErrorO7noErroryA2Cm" => 0,
        "_$s2os15OSSignpostErrorO9doubleEndyA2Cm" => 1,
        _ => return None,
    })
}

extern "C" fn body_dtime_uptime_ns(f: &mut abi::Frame) {
    f.ret1(f.arg(0));
}
crate::swift_entry!(obuntu_dtime_uptime_ns, body_dtime_uptime_ns);

extern "C" fn body_dspec_key_init(f: &mut abi::Frame) {
    f.ret1(f.self_);
}
crate::swift_entry!(obuntu_dspec_key_init, body_dspec_key_init);

static QUEUE_SPECIFIC: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<(u64, u64), Vec<u8>>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

extern "C" fn body_dq_set_specific(f: &mut abi::Frame) {
    let q = f.self_;
    let key = f.arg(0);
    let val_ptr = f.arg(1);
    let val_md = f.arg(2);
    let sz = if val_md >= 0x1000 { super::metadata::size_of(val_md).min(256) } else { 8 };
    let mut g = QUEUE_SPECIFIC.lock().unwrap_or_else(|e| e.into_inner());
    if val_ptr >= 0x1000 && sz > 0 {
        let slice = unsafe { std::slice::from_raw_parts(val_ptr as *const u8, sz) };
        g.insert((q, key), slice.to_vec());
    } else {
        g.remove(&(q, key));
    }
}
crate::swift_entry!(obuntu_dq_set_specific, body_dq_set_specific);

extern "C" fn body_dq_get_specific(f: &mut abi::Frame) {
    let key = f.arg(0);
    let val_md = f.arg(1);
    let g = QUEUE_SPECIFIC.lock().unwrap_or_else(|e| e.into_inner());
    let found = g.iter().find(|((_, k), _)| *k == key).map(|(_, v)| v.clone());
    if f.indirect >= 0x1000 {
        if let Some(bytes) = found {
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), f.indirect as *mut u8, bytes.len()) };
            if val_md >= 0x1000 {
                super::metadata::vwt_store_tag_sp(val_md, f.indirect, 0, 1);
            }
            return;
        }
        if val_md >= 0x1000 {
            super::metadata::vwt_store_tag_sp(val_md, f.indirect, 1, 1);
        }
    }
}
crate::swift_entry!(obuntu_dq_get_specific, body_dq_get_specific);

extern "C" fn body_dgroup_wait_timeout(f: &mut abi::Frame) {
    let grp = f.self_;
    let ns = f.arg(0);
    let rc = if let Some(a) = crate::frameworks::dispatch::resolve("_dispatch_group_wait") {
        let func: unsafe extern "C" fn(u64, u64) -> i64 = unsafe { std::mem::transmute(a) };
        unsafe { func(grp, ns) }
    } else {
        0
    };
    f.ret1(if rc == 0 { 0 } else { 1 }); // DispatchTimeoutResult: 0=success, 1=timedOut
}
crate::swift_entry!(obuntu_dgroup_wait_timeout, body_dgroup_wait_timeout);

extern "C" fn body_dq_sched_now(f: &mut abi::Frame) {
    let now = crate::frameworks::mach::resolve("_mach_absolute_time")
        .map(|a| {
            let func: unsafe extern "C" fn() -> u64 = unsafe { std::mem::transmute(a) };
            unsafe { func() }
        })
        .unwrap_or(0);
    f.ret1(now);
}
crate::swift_entry!(obuntu_dq_sched_now, body_dq_sched_now);

extern "C" fn body_dq_sched_min_tol(f: &mut abi::Frame) {
    f.ret1(0);
}
crate::swift_entry!(obuntu_dq_sched_min_tol, body_dq_sched_min_tol);

extern "C" fn body_dq_sched_run(f: &mut abi::Frame) {
    let act_fn = f.arg(1);
    let act_ctx = f.arg(2);
    if act_fn >= 0x1000 {
        let mut c = abi::SwiftCall { func: act_fn, self_: act_ctx, ..Default::default() };
        abi::invoke(&mut c);
    }
    f.ret1(0);
}
crate::swift_entry!(obuntu_dq_sched_run, body_dq_sched_run);

extern "C" fn body_dq_sched_after_noop(f: &mut abi::Frame) {
    f.ret1(0);
}
crate::swift_entry!(obuntu_dq_sched_after_noop, body_dq_sched_after_noop);

pub fn resolve(name: &str) -> Option<u64> {
    if !name.starts_with("_$s") || !(name.contains("ispatch") || name.starts_with("_$s2os") || name.contains("OS_os_log") || name.contains("os_signpost_type") || name.contains("os_log_type")) {
        return None;
    }
    if let Some(case) = enum_case(name) {
        return Some(stdlib::enum_case_cell(case));
    }
    for (suffix, what) in [("Ma", 0), ("Mn", 1), ("N", 2)] {
        if let Some(stem) = name.strip_suffix(suffix) {
            if let Some(t) = types().iter().find(|t| t.0 == stem) {
                return Some([t.1, t.2 .0, t.2 .1][what]);
            }
        }
    }
    let set_algebra = |t: u64| stdlib::make_conformance_desc(stdlib::proto_set_algebra(), t, &[]);
    Some(match name {
        "_$s8Dispatch0A3QoSV10backgroundACvgZ" => crate::entry_addr!(obuntu_dqos_background),
        "_$s8Dispatch0A3QoSV7utilityACvgZ" => crate::entry_addr!(obuntu_dqos_utility),
        "_$s8Dispatch0A3QoSV7defaultACvgZ" => crate::entry_addr!(obuntu_dqos_default),
        "_$s8Dispatch0A3QoSV13userInitiatedACvgZ" => crate::entry_addr!(obuntu_dqos_user_initiated),
        "_$s8Dispatch0A3QoSV15userInteractiveACvgZ" => crate::entry_addr!(obuntu_dqos_user_interactive),
        "_$s8Dispatch0A3QoSV11unspecifiedACvgZ" => crate::entry_addr!(obuntu_dqos_unspecified),
        "_$s8Dispatch0A4TimeV3nowACyFZ" => crate::entry_addr!(obuntu_dtime_now),
        "_$s8Dispatch0A4TimeV13distantFutureACvgZ" => crate::entry_addr!(obuntu_dtime_distant_future),
        "_$s8Dispatch0A4TimeV17uptimeNanosecondss6UInt64Vvg" => crate::entry_addr!(obuntu_dtime_uptime),
        "_$s8Dispatch1poiyAA0A4TimeVAD_SdtF" => crate::entry_addr!(obuntu_dtime_plus_seconds),
        "_$s8Dispatch1poiyAA0A4TimeVAD_AA0aB8IntervalOtF" => crate::entry_addr!(obuntu_dtime_plus_interval),
        "_$s8Dispatch0A12TimeIntervalOSQAAMc" => equatable(t_interval().0, crate::entry_addr!(obuntu_dinterval_eq)),
        "_$s8Dispatch0A13TimeoutResultO2eeoiySbAC_ACtFZ" => crate::entry_addr!(obuntu_dtimeout_eq),
        "_$s8Dispatch0A13WorkItemFlagsV7barrierACvgZ" => crate::entry_addr!(obuntu_dwif_barrier),
        "_$s8Dispatch0A13WorkItemFlagsV10inheritQoSACvgZ" => crate::entry_addr!(obuntu_dwif_inherit_qos),
        "_$s8Dispatch0A13WorkItemFlagsVs10SetAlgebraAAMc" => set_algebra(t_item_flags().0),
        "_$s8Dispatch0A8WorkItemC3qos5flags5blockAcA0A3QoSV_AA0abC5FlagsVyyXBtcfc" => crate::entry_addr!(obuntu_dwi_init_qos),
        "_$s8Dispatch0A8WorkItemC5flags5blockAcA0abC5FlagsV_yyXBtcfc" => crate::entry_addr!(obuntu_dwi_init),
        "_$s8Dispatch0A8WorkItemC6cancelyyFTj" => crate::entry_addr!(obuntu_dwi_cancel),
        "_$s8Dispatch25_dispatchPreconditionTestySbAA0A9PredicateOF" => crate::entry_addr!(obuntu_dprecondition),
        "_$sSo17OS_dispatch_queueC8DispatchE10AttributesV10concurrentAEvgZ" => crate::entry_addr!(obuntu_dqa_concurrent),
        "_$sSo17OS_dispatch_queueC8DispatchE10AttributesVs10SetAlgebraACMc" => set_algebra(t_queue_attrs().0),
        "_$sSo17OS_dispatch_queueC8DispatchE4mainABvgZ" => crate::entry_addr!(obuntu_dq_main),
        "_$sSo17OS_dispatch_queueC8DispatchE6global3qosAbC0D3QoSV0G6SClassO_tFZ" => crate::entry_addr!(obuntu_dq_global),
        "_$sSo17OS_dispatch_queueC8DispatchE5label3qos10attributes20autoreleaseFrequency6targetABSS_AC0D3QoSVAbCE10AttributesVAbCE011AutoreleaseI0OABSgtcfC"
        | "_$sSo24OS_dispatch_queue_serialC8DispatchE5label3qos10attributes20autoreleaseFrequency6targetABSS_AC0E3QoSVAbCE10AttributesVSo0a1_b1_C0CACE011AutoreleaseJ0OANSgtcfC" => {
            crate::entry_addr!(obuntu_dq_init)
        }
        "_$sSo17OS_dispatch_queueC8DispatchE5async5group3qos5flags7executeySo0a1_b1_F0CSg_AC0D3QoSVAC0D13WorkItemFlagsVyyXBtF" => {
            crate::entry_addr!(obuntu_dq_async)
        }
        "_$sSo17OS_dispatch_queueC8DispatchE5async7executeyAC0D8WorkItemC_tF" => crate::entry_addr!(obuntu_dq_async_item),
        "_$sSo17OS_dispatch_queueC8DispatchE10asyncAfter8deadline3qos5flags7executeyAC0D4TimeV_AC0D3QoSVAC0D13WorkItemFlagsVyyXBtF" => {
            crate::entry_addr!(obuntu_dq_after)
        }
        "_$sSo17OS_dispatch_queueC8DispatchE10asyncAfter8deadline7executeyAC0D4TimeV_AC0D8WorkItemCtF" => crate::entry_addr!(obuntu_dq_after_item),
        "_$sSo17OS_dispatch_queueC8DispatchE4sync7executexxyKXE_tKlF" => crate::entry_addr!(obuntu_dq_sync),
        "_$sSo17OS_dispatch_queueC8DispatchE4sync5flags7executexAC0D13WorkItemFlagsV_xyKXEtKlF" => crate::entry_addr!(obuntu_dq_sync_flags),
        "_$sSo17OS_dispatch_queueC8DispatchE17concurrentPerform10iterations7executeySi_ySiXEtFZ" => {
            crate::entry_addr!(obuntu_dq_concurrent_perform)
        }
        "_$sSo17OS_dispatch_queueC8DispatchE17SchedulerTimeTypeV6StrideV12millisecondsyAGSiFZ" => crate::entry_addr!(obuntu_dq_stride_ms),
        "_$sSo17OS_dispatch_queueC8DispatchE17SchedulerTimeTypeV6StrideV7secondsyAGSiFZ"
        | "_$sSo17OS_dispatch_queueC8DispatchE17SchedulerTimeTypeV6StrideV14integerLiteralAGSi_tcfC" => crate::entry_addr!(obuntu_dq_stride_s),
        "_$sSo17OS_dispatch_queueC8DispatchE17SchedulerTimeTypeV6StrideV7secondsyAGSdFZ"
        | "_$sSo17OS_dispatch_queueC8DispatchE17SchedulerTimeTypeV6StrideV12floatLiteralAGSd_tcfC" => {
            crate::entry_addr!(obuntu_dq_stride_double)
        }
        "_$sSo17OS_dispatch_queueC8DispatchE17SchedulerTimeTypeVyAeC0dF0VcfC" => crate::entry_addr!(obuntu_dq_sched_time),
        "_$s8Dispatch0A4TimeV17uptimeNanosecondsACs6UInt64V_tcfC" => crate::entry_addr!(obuntu_dtime_uptime_ns),
        "_$s8Dispatch0A11SpecificKeyCACyxGycfc" => crate::entry_addr!(obuntu_dspec_key_init),
        "_$sSo17OS_dispatch_queueC8DispatchE11setSpecific3key5valueyAC0dF3KeyCyxG_xSgtlF" => crate::entry_addr!(obuntu_dq_set_specific),
        "_$sSo17OS_dispatch_queueC8DispatchE11getSpecific3keyxSgAC0dF3KeyCyxG_tlFZ" => crate::entry_addr!(obuntu_dq_get_specific),
        "_$sSo17OS_dispatch_groupC8DispatchE4wait7timeoutAC0D13TimeoutResultOAC0D4TimeV_tF" => crate::entry_addr!(obuntu_dgroup_wait_timeout),
        "_$sSo17OS_dispatch_queueC8DispatchE3nowAbCE17SchedulerTimeTypeVvg" => crate::entry_addr!(obuntu_dq_sched_now),
        "_$sSo17OS_dispatch_queueC8DispatchE16minimumToleranceAbCE17SchedulerTimeTypeV6StrideVvg" => crate::entry_addr!(obuntu_dq_sched_min_tol),
        "_$sSo17OS_dispatch_queueC8DispatchE8schedule7options_yAbCE16SchedulerOptionsVSg_yyctF" => crate::entry_addr!(obuntu_dq_sched_run),
        "_$sSo17OS_dispatch_queueC8DispatchE8schedule5after9tolerance7options_yAbCE17SchedulerTimeTypeV_AI6StrideVAbCE0I7OptionsVSgyyctF"
        | "_$sSo17OS_dispatch_queueC8DispatchE8schedule5after8interval9tolerance7options_7Combine11Cancellable_pAbCE17SchedulerTimeTypeV_AL6StrideVAnbCE0L7OptionsVSgyyctF" => {
            crate::entry_addr!(obuntu_dq_sched_after_noop)
        }
        "_$sSo33OS_dispatch_queue_serial_executorC8DispatchE23asUnownedSerialExecutorSceyF" => crate::entry_addr!(obuntu_dq_serial_exec),
        "_$sSo21OS_dispatch_semaphoreC8DispatchE6signalSiyF" => crate::entry_addr!(obuntu_dsem_signal),
        "_$sSo21OS_dispatch_semaphoreC8DispatchE4waityyF" => crate::entry_addr!(obuntu_dsem_wait),
        "_$sSo21OS_dispatch_semaphoreC8DispatchE4wait7timeoutAC0D13TimeoutResultOAC0D4TimeV_tF" => crate::entry_addr!(obuntu_dsem_wait_timeout),
        "_$sSo17OS_dispatch_groupC8DispatchE4waityyF" => crate::entry_addr!(obuntu_ddgroup_wait),
        "_$sSo17OS_dispatch_groupC8DispatchE6notify3qos5flags5queue7executeyAC0D3QoSV_AC0D13WorkItemFlagsVSo0a1_b1_H0CyyXBtF" => {
            crate::entry_addr!(obuntu_dgroup_notify)
        }
        "_$sSo18OS_dispatch_sourceC8DispatchE15makeTimerSource5flags5queueSo0a1_b1_C6_timer_pAbCE0F5FlagsV_So0a1_b1_I0CSgtFZ" => {
            crate::entry_addr!(obuntu_dsource_timer)
        }
        "_$sSo18OS_dispatch_sourceC8DispatchE26makeFileSystemObjectSource14fileDescriptor9eventMask5queueSo0a1_b1_C6_vnode_ps5Int32V_AbCE0fG5EventVSo0a1_b1_N0CSgtFZ" => {
            crate::entry_addr!(obuntu_dsource_vnode)
        }
        "_$sSo18OS_dispatch_sourceC8DispatchE10TimerFlagsVs10SetAlgebraACMc" => set_algebra(t_timer_flags().0),
        "_$sSo18OS_dispatch_sourceC8DispatchE15FileSystemEventVs10SetAlgebraACMc" => set_algebra(t_fs_event().0),
        "_$sSo18OS_dispatch_sourceC8DispatchE15FileSystemEventV5writeAEvgZ" => crate::entry_addr!(obuntu_dfs_write),
        "_$sSo18OS_dispatch_sourceC8DispatchE15FileSystemEventV6deleteAEvgZ" => crate::entry_addr!(obuntu_dfs_delete),
        "_$sSo18OS_dispatch_sourceC8DispatchE15FileSystemEventV6renameAEvgZ" => crate::entry_addr!(obuntu_dfs_rename),
        "_$sSo18OS_dispatch_sourceP8DispatchE15setEventHandler3qos5flags7handleryAC0D3QoSV_AC0D13WorkItemFlagsVyyXBSgtF" => {
            crate::entry_addr!(obuntu_dsource_event)
        }
        "_$sSo18OS_dispatch_sourceP8DispatchE16setCancelHandler3qos5flags7handleryAC0D3QoSV_AC0D13WorkItemFlagsVyyXBSgtF" => {
            crate::entry_addr!(obuntu_dsource_on_cancel)
        }
        "_$sSo18OS_dispatch_sourceP8DispatchE6resumeyyF" | "_$sSo18OS_dispatch_sourceP8DispatchE8activateyyF" => crate::entry_addr!(obuntu_dsource_resume),
        "_$sSo18OS_dispatch_sourceP8DispatchE7suspendyyF" => crate::entry_addr!(obuntu_dsource_suspend),
        "_$sSo18OS_dispatch_sourceP8DispatchE6cancelyyF" => crate::entry_addr!(obuntu_dsource_cancel),
        "_$sSo24OS_dispatch_source_timerP8DispatchE8schedule8deadline9repeating6leewayyAC0E4TimeV_SdAC0eJ8IntervalOtF" => {
            crate::entry_addr!(obuntu_dsource_schedule_double)
        }
        "_$sSo24OS_dispatch_source_timerP8DispatchE8schedule8deadline9repeating6leewayyAC0E4TimeV_AC0eJ8IntervalOAKtF" => {
            crate::entry_addr!(obuntu_dsource_schedule_interval)
        }
        // os
        "_$s2os6LoggerVyACSo03OS_A4_logCcfC" | "_$s2os12OSSignposterV9logHandleACSo03OS_a1_C0C_tcfC" => {
            crate::entry_addr!(obuntu_os_logger_from_log)
        }
        "_$s2os6LoggerV9subsystem8categoryACSS_SStcfC" | "_$s2os12OSSignposterV9subsystem8categoryACSS_SStcfC" => {
            crate::entry_addr!(obuntu_os_logger_init)
        }
        "_$s2os6LoggerV9logObjectSo03OS_a1_C0Cvg" | "_$s2os12OSSignposterV9logHandleSo03OS_a1_C0Cvg" => crate::entry_addr!(obuntu_os_logger_object),
        "_$s2os12OSSignposterV6loggerAcA6LoggerV_tcfC" => crate::entry_addr!(obuntu_os_signposter_from_logger),
        "_$s2os0A4_log_3dso0B04type_ys12StaticStringV_SVSgSo03OS_a1_B0CSo0a1_b1_D2_tas7CVarArg_pdtF"
        | "_$s2os0A4_log_3dso0B0__ySo0a1_B7_type_ta_SVSo03OS_a1_B0Cs12StaticStringVs7CVarArg_pdtF" => crate::entry_addr!(obuntu_os_log),
        "_$s2os0A9_signpost_3dso3log4name0B2IDySo0a1_B7_type_ta_SVSo03OS_a1_D0Cs12StaticStringVAA010OSSignpostF0VtF"
        | "_$s2os0A9_signpost_3dso3log4name0B2ID__ySo0a1_B7_type_ta_SVSo03OS_a1_D0Cs12StaticStringVAA010OSSignpostF0VALs7CVarArg_pdtF" => {
            crate::entry_addr!(obuntu_os_signpost_emit)
        }
        "_$s2os12OSSignpostIDV3logACSo03OS_a1_D0C_tcfC" => crate::entry_addr!(obuntu_os_signpost_id_new),
        "_$s2os12OSSignpostIDV3log6objectACSo03OS_a1_D0C_yXltcfC" => crate::entry_addr!(obuntu_os_signpost_id_object),
        "_$s2os12OSSignpostIDV8rawValues6UInt64Vvg" => crate::entry_addr!(obuntu_os_signpost_id_raw),
        "_$s2os12OSSignpostIDV9exclusiveACvgZ" => crate::entry_addr!(obuntu_os_signpost_id_exclusive),
        "_$s2os23OSSignpostIntervalStateC2id6isOpenAcA0B2IDV_Sbtcfc" => crate::entry_addr!(obuntu_os_signpost_state_init),
        "_$s2os23OSSignpostIntervalStateC10signpostIDAA0bF0Vvg" => crate::entry_addr!(obuntu_os_signpost_state_id),
        "_$s2os28checkForErrorAndConsumeState5stateAA010OSSignpostD0OAA0i8IntervalG0C_tF" => crate::entry_addr!(obuntu_os_signpost_consume),
        "_$sSo9OS_os_logC0B0E7defaultABvgZ" => crate::entry_addr!(obuntu_os_log_default),
        "_$sSo9OS_os_logC0B0E16signpostsEnabledSbvg" => crate::entry_addr!(obuntu_os_signposts_enabled),
        "_$sSo18os_signpost_type_ta0A0E5eventABvgZ" | "_$sSo13os_log_type_ta0A0E7defaultABvgZ" => crate::entry_addr!(obuntu_os_const_0),
        "_$sSo18os_signpost_type_ta0A0E5beginABvgZ" | "_$sSo13os_log_type_ta0A0E4infoABvgZ" => crate::entry_addr!(obuntu_os_const_1),
        "_$sSo18os_signpost_type_ta0A0E3endABvgZ" | "_$sSo13os_log_type_ta0A0E5debugABvgZ" => crate::entry_addr!(obuntu_os_const_2),
        "_$sSo13os_log_type_ta0A0E5errorABvgZ" => crate::entry_addr!(obuntu_os_const_16),
        "_$sSo13os_log_type_ta0A0E5faultABvgZ" => crate::entry_addr!(obuntu_os_const_17),
        _ => return None,
    })
}

/// `qosClass` numbering, interval arithmetic and queue attributes as compiled callers see them.
#[cfg(test)]
mod tests {
    use super::*;

    fn call(f: u64, self_: u64, args: &[u64], out: u64, x0: f64) -> abi::SwiftCall {
        let mut c = abi::SwiftCall { func: f, self_, indirect: out, ..Default::default() };
        c.gpr[..args.len()].copy_from_slice(args);
        c.xmm[0] = x0.to_bits();
        abi::invoke(&mut c);
        c
    }

    #[test]
    fn times_and_intervals_travel_by_address() {
        super::super::ensure();
        let (mut now, mut later, mut iv) = (0u64, 0u64, [0u64; 4]);
        let (pn, pl, pi) = (&mut now as *mut u64 as u64, &mut later as *mut u64 as u64, iv.as_mut_ptr() as u64);
        call(resolve("_$s8Dispatch0A4TimeV3nowACyFZ").unwrap(), 0, &[], pn, 0.0);
        assert_ne!(rd64(pn), 0);
        // .milliseconds(100), built the way compiled code does
        wr64(pi, 100);
        let case = rd32(resolve("_$s8Dispatch0A12TimeIntervalO12millisecondsyACSicACmFWC").unwrap());
        metadata::vwt_inject_enum(t_interval().1, pi, case);
        call(resolve("_$s8Dispatch1poiyAA0A4TimeVAD_AA0aB8IntervalOtF").unwrap(), 0, &[pn, pi], pl, 0.0);
        assert_eq!(rd64(pl) - rd64(pn), 100_000_000);
        call(resolve("_$s8Dispatch1poiyAA0A4TimeVAD_SdtF").unwrap(), 0, &[pn], pl, 0.5);
        assert_eq!(rd64(pl) - rd64(pn), 500_000_000);
    }

    #[test]
    fn enum_types_keep_payloads_and_extra_inhabitants() {
        super::super::ensure();
        let md = t_predicate().1;
        let obj = unsafe { objc::msg_send(objc::class_by_name("NSObject"), "new", &[]) };
        let (mut a, mut b) = ([obj, 0u64], [0u64; 2]);
        let (pa, pb) = (a.as_mut_ptr() as u64, b.as_mut_ptr() as u64);
        metadata::vwt_inject_enum(md, pa, 2);
        metadata::vwt_init_with_copy(md, pb, pa);
        assert_eq!((rd64(pb), metadata::vwt_get_enum_tag(md, pb)), (obj, 2));
        metadata::vwt_destroy(md, pb);
        // Optional<DispatchPredicate> uses a spare tag value
        assert_eq!(metadata::vwt_get_tag_sp(md, pa, 1), 0);
        metadata::vwt_store_tag_sp(md, pa, 1, 1);
        assert_eq!(metadata::vwt_get_tag_sp(md, pa, 1), 1);
    }

    #[test]
    fn work_item_runs_once_and_not_after_cancel() {
        super::super::ensure();
        let mut flags = 0u64;
        let pf = &mut flags as *mut u64 as u64;
        static RAN: AtomicU64 = AtomicU64::new(0);
        extern "C" fn body(_b: *mut u8) {
            RAN.fetch_add(1, Ordering::SeqCst);
        }
        let block = arena::alloc(40, 16);
        wr64(block, objc::resolve("__NSConcreteGlobalBlock").unwrap());
        wr32(block + 8, 1 << 28);
        wr64(block + 16, body as *const () as u64);
        let desc = arena::alloc(16, 8);
        wr64(desc + 8, 32);
        wr64(block + 24, desc);
        let mk = || {
            let md = t_work_item().1;
            let obj = heap::swift_allocObject(md, rd32(md + 48) as usize, 15);
            call(crate::entry_addr!(obuntu_dwi_init), obj, &[pf, block], 0, 0.0).ret[0]
        };
        let (a, b) = (mk(), mk());
        call(crate::entry_addr!(obuntu_dwi_cancel), b, &[], 0, 0.0);
        run_item(heap::swift_retain(a) as *mut c_void);
        run_item(heap::swift_retain(b) as *mut c_void);
        assert_eq!(RAN.load(Ordering::SeqCst), 1);
        heap::swift_release(a);
        heap::swift_release(b);
    }
}
