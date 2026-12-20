//! Apple `Dispatch` Swift overlay (`libswiftDispatch`) backed by `obuntu_abi_darwin::sync`:
//! `DispatchQueue`, `DispatchQoS`, `DispatchGroup`, `DispatchSemaphore`, `DispatchWorkItem`,
//! `DispatchWorkItemFlags`, `DispatchTime`, `DispatchWallTime`, `DispatchTimeInterval`,
//! `DispatchTimeoutResult`, `DispatchPredicate`, `DispatchSpecificKey`, `DispatchData`,
//! and `DispatchSource`.

use crate::heap::{swift_release, swift_retain, SwiftHeapObject};
use crate::metadata::{
    alloc_nominal_descriptor, intern_mangled_type, metadata_vwt, swift_getGenericMetadata,
    MetadataResponse, NominalTypeDescriptor, KIND_CLASS, KIND_ENUM, KIND_STRUCT,
};
use crate::stdlib::SwiftString;
use crate::swiftcc::SwiftFrame;
use obuntu_abi_darwin::sync::{
    dispatch_after_f, dispatch_async_f, dispatch_barrier_async_f, dispatch_barrier_sync_f,
    dispatch_data_create, dispatch_data_get_size, dispatch_get_global_queue,
    dispatch_get_main_queue, dispatch_group_enter, dispatch_group_leave, dispatch_group_wait,
    dispatch_queue_create_with_target, dispatch_retain, dispatch_resume, dispatch_semaphore_signal,
    dispatch_semaphore_wait, dispatch_source_cancel, dispatch_source_create,
    dispatch_source_set_event_handler_f, dispatch_source_set_timer, dispatch_suspend,
    dispatch_sync_f, dispatch_time, dispatch_walltime, DispatchTimespec,
};
use obuntu_abi_objc::blocks::{block_copy, block_release, BlockLiteral};
use std::collections::HashMap;
use std::ffi::{c_void, CString};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

const DISPATCH_TIME_FOREVER: u64 = u64::MAX;
const ITEM_BARRIER: u64 = 0x1;
const ITEM_INHERIT_QOS: u64 = 0x10;
const ATTR_CONCURRENT: u64 = 0x2;

// QoSClass case indices: 0=background, 1=utility, 2=default, 3=userInitiated, 4=userInteractive, 5=unspecified
const QOS_RAW: [isize; 6] = [0x09, 0x11, 0x15, 0x19, 0x21, 0x00];

// --- Safe pointer helpers ---

#[inline]
fn valid_ptr(addr: u64) -> bool {
    let a = addr as usize;
    a >= 0x1000 && a < 0x0000_8000_0000_0000 && (a & 7) == 0
}

#[inline]
fn rd64(addr: u64) -> u64 {
    if valid_ptr(addr) {
        unsafe { *(addr as *const u64) }
    } else {
        0
    }
}

#[inline]
fn wr64(addr: u64, val: u64) {
    if valid_ptr(addr) {
        unsafe {
            *(addr as *mut u64) = val;
        }
    }
}

#[inline]
fn rd8(addr: u64) -> u8 {
    let a = addr as usize;
    if a >= 0x1000 && a < 0x0000_8000_0000_0000 {
        unsafe { *(a as *const u8) }
    } else {
        0
    }
}

#[inline]
fn wr8(addr: u64, val: u8) {
    let a = addr as usize;
    if a >= 0x1000 && a < 0x0000_8000_0000_0000 {
        unsafe {
            *(a as *mut u8) = val;
        }
    }
}

// --- ObjC Block execution helper for GCD ---

fn invoke_objc_block(block: *mut c_void) {
    if (block as usize) < 0x1000 {
        return;
    }
    let invoke = unsafe { (*(block as *const BlockLiteral)).invoke };
    if (invoke as usize) >= 0x1000 {
        let f: extern "C" fn(*mut c_void) = unsafe { std::mem::transmute(invoke) };
        f(block);
    }
}

struct BlockJob {
    block: *mut c_void,
    group: *mut c_void,
}

extern "C" fn run_block_job(ctx: *mut c_void) {
    if ctx.is_null() {
        return;
    }
    let job = unsafe { Box::from_raw(ctx as *mut BlockJob) };
    invoke_objc_block(job.block);
    block_release(job.block);
    if !job.group.is_null() {
        dispatch_group_leave(job.group);
    }
}

fn submit_block(queue: *mut c_void, group: *mut c_void, flags: u64, block: *mut c_void) {
    let copied = block_copy(block as *const c_void);
    if copied.is_null() {
        return;
    }
    if !group.is_null() {
        dispatch_group_enter(group);
    }
    let ctx = Box::into_raw(Box::new(BlockJob {
        block: copied,
        group,
    })) as *mut c_void;
    let q = if queue.is_null() {
        dispatch_get_global_queue(0, 0)
    } else {
        queue
    };
    if (flags & ITEM_BARRIER) != 0 {
        dispatch_barrier_async_f(q, ctx, run_block_job);
    } else {
        dispatch_async_f(q, ctx, run_block_job);
    }
}

// --- Queue-specific key storage ---

static QUEUE_SPECIFIC: OnceLock<Mutex<HashMap<(usize, usize), Vec<u8>>>> = OnceLock::new();

fn queue_specific_map() -> &'static Mutex<HashMap<(usize, usize), Vec<u8>>> {
    QUEUE_SPECIFIC.get_or_init(|| Mutex::new(HashMap::new()))
}

// --- Type Metadata & Nominal Descriptors ---

#[derive(Clone, Copy)]
pub struct DispatchTypeRecord {
    pub meta: *const c_void,
    pub desc: *const NominalTypeDescriptor,
}

unsafe impl Sync for DispatchTypeRecord {}
unsafe impl Send for DispatchTypeRecord {}

pub struct DispatchTypes {
    pub t_qos: DispatchTypeRecord,
    pub t_qos_class: DispatchTypeRecord,
    pub t_time: DispatchTypeRecord,
    pub t_wall_time: DispatchTypeRecord,
    pub t_time_interval: DispatchTypeRecord,
    pub t_timeout_result: DispatchTypeRecord,
    pub t_work_item: DispatchTypeRecord,
    pub t_work_item_flags: DispatchTypeRecord,
    pub t_predicate: DispatchTypeRecord,
    pub t_specific_key: DispatchTypeRecord,
    pub t_data: DispatchTypeRecord,
    pub t_queue_attributes: DispatchTypeRecord,
    pub t_serial_attributes: DispatchTypeRecord,
    pub t_autorelease_freq: DispatchTypeRecord,
    pub t_scheduler_time: DispatchTypeRecord,
    pub t_scheduler_stride: DispatchTypeRecord,
    pub t_scheduler_options: DispatchTypeRecord,
    pub t_timer_flags: DispatchTypeRecord,
    pub t_fs_event: DispatchTypeRecord,
}

unsafe impl Sync for DispatchTypes {}
unsafe impl Send for DispatchTypes {}

fn make_dispatch_type(
    mangled: &str,
    name: &'static str,
    kind: usize,
    size: usize,
    align: usize,
) -> DispatchTypeRecord {
    let flags = match kind {
        KIND_CLASS => 0x0000_0050,
        KIND_ENUM => 0x0000_0052,
        _ => 0x0000_0051,
    };
    let desc = alloc_nominal_descriptor(flags, name);
    let (meta, _) = intern_mangled_type(mangled, kind, size, align, desc as *const c_void);
    DispatchTypeRecord { meta, desc }
}

static DISPATCH_TYPES: OnceLock<DispatchTypes> = OnceLock::new();

pub fn dispatch_types() -> &'static DispatchTypes {
    DISPATCH_TYPES.get_or_init(|| DispatchTypes {
        t_qos: make_dispatch_type("8Dispatch0A3QoSV", "DispatchQoS", KIND_STRUCT, 16, 8),
        t_qos_class: make_dispatch_type("8Dispatch0A3QoSV0B6SClassO", "DispatchQoS.QoSClass", KIND_ENUM, 1, 1),
        t_time: make_dispatch_type("8Dispatch0A4TimeV", "DispatchTime", KIND_STRUCT, 8, 8),
        t_wall_time: make_dispatch_type("8Dispatch0A8WallTimeV", "DispatchWallTime", KIND_STRUCT, 8, 8),
        t_time_interval: make_dispatch_type("8Dispatch0A12TimeIntervalO", "DispatchTimeInterval", KIND_ENUM, 9, 8),
        t_timeout_result: make_dispatch_type("8Dispatch0A13TimeoutResultO", "DispatchTimeoutResult", KIND_ENUM, 1, 1),
        t_work_item: make_dispatch_type("8Dispatch0A8WorkItemC", "DispatchWorkItem", KIND_CLASS, 48, 8),
        t_work_item_flags: make_dispatch_type("8Dispatch0A13WorkItemFlagsV", "DispatchWorkItemFlags", KIND_STRUCT, 8, 8),
        t_predicate: make_dispatch_type("8Dispatch0A9PredicateO", "DispatchPredicate", KIND_ENUM, 9, 8),
        t_specific_key: make_dispatch_type("8Dispatch0A11SpecificKeyC", "DispatchSpecificKey", KIND_CLASS, 16, 8),
        t_data: make_dispatch_type("8Dispatch0A4DataV", "DispatchData", KIND_STRUCT, 16, 8),
        t_queue_attributes: make_dispatch_type("So17OS_dispatch_queueC8DispatchE10AttributesV", "DispatchQueue.Attributes", KIND_STRUCT, 8, 8),
        t_serial_attributes: make_dispatch_type("So24OS_dispatch_queue_serialC8DispatchE10AttributesV", "DispatchSerialQueue.Attributes", KIND_STRUCT, 8, 8),
        t_autorelease_freq: make_dispatch_type("So17OS_dispatch_queueC8DispatchE20AutoreleaseFrequencyO", "DispatchQueue.AutoreleaseFrequency", KIND_ENUM, 1, 1),
        t_scheduler_time: make_dispatch_type("So17OS_dispatch_queueC8DispatchE17SchedulerTimeTypeV", "DispatchQueue.SchedulerTimeType", KIND_STRUCT, 8, 8),
        t_scheduler_stride: make_dispatch_type("So17OS_dispatch_queueC8DispatchE17SchedulerTimeTypeV6StrideV", "DispatchQueue.SchedulerTimeType.Stride", KIND_STRUCT, 8, 8),
        t_scheduler_options: make_dispatch_type("So17OS_dispatch_queueC8DispatchE16SchedulerOptionsV", "DispatchQueue.SchedulerOptions", KIND_STRUCT, 24, 8),
        t_timer_flags: make_dispatch_type("So18OS_dispatch_sourceC8DispatchE10TimerFlagsV", "DispatchSource.TimerFlags", KIND_STRUCT, 8, 8),
        t_fs_event: make_dispatch_type("So18OS_dispatch_sourceC8DispatchE15FileSystemEventV", "DispatchSource.FileSystemEvent", KIND_STRUCT, 8, 8),
    })
}

macro_rules! def_dispatch_accessor {
    ($fn_name:ident, $field:ident) => {
        pub extern "C" fn $fn_name(_request: usize) -> MetadataResponse {
            MetadataResponse {
                value: dispatch_types().$field.meta,
                state: 0,
            }
        }
    };
}

def_dispatch_accessor!(ma_qos, t_qos);
def_dispatch_accessor!(ma_qos_class, t_qos_class);
def_dispatch_accessor!(ma_time, t_time);
def_dispatch_accessor!(ma_wall_time, t_wall_time);
def_dispatch_accessor!(ma_time_interval, t_time_interval);
def_dispatch_accessor!(ma_timeout_result, t_timeout_result);
def_dispatch_accessor!(ma_work_item, t_work_item);
def_dispatch_accessor!(ma_work_item_flags, t_work_item_flags);
def_dispatch_accessor!(ma_predicate, t_predicate);
def_dispatch_accessor!(ma_data, t_data);
def_dispatch_accessor!(ma_queue_attributes, t_queue_attributes);
def_dispatch_accessor!(ma_serial_attributes, t_serial_attributes);
def_dispatch_accessor!(ma_autorelease_freq, t_autorelease_freq);
def_dispatch_accessor!(ma_scheduler_time, t_scheduler_time);
def_dispatch_accessor!(ma_scheduler_stride, t_scheduler_stride);
def_dispatch_accessor!(ma_scheduler_options, t_scheduler_options);
def_dispatch_accessor!(ma_timer_flags, t_timer_flags);
def_dispatch_accessor!(ma_fs_event, t_fs_event);

pub extern "C" fn ma_specific_key(request: usize, val_meta: *const c_void) -> MetadataResponse {
    if val_meta.is_null() {
        return MetadataResponse {
            value: dispatch_types().t_specific_key.meta,
            state: 0,
        };
    }
    let args = [val_meta, std::ptr::null()];
    swift_getGenericMetadata(
        request,
        args.as_ptr(),
        dispatch_types().t_specific_key.desc as *const c_void,
    )
}

// --- Enum case tag constants (*FWC) ---

static TAG_0: u32 = 0;
static TAG_1: u32 = 1;
static TAG_2: u32 = 2;
static TAG_3: u32 = 3;
static TAG_4: u32 = 4;
static TAG_5: u32 = 5;

// --- Time & Interval helpers ---

fn interval_ns(ptr: u64) -> Option<i64> {
    if !valid_ptr(ptr) {
        return Some(0);
    }
    let tag = rd8(ptr + 8);
    let val = rd64(ptr) as i64;
    let unit = match tag {
        0 => 1_000_000_000i64,
        1 => 1_000_000i64,
        2 => 1_000i64,
        3 => 1i64,
        _ => return None,
    };
    Some(val.saturating_mul(unit))
}

fn seconds_to_ns(s: f64) -> Option<i64> {
    let ns = s * 1e9;
    if ns.is_nan() || ns >= i64::MAX as f64 {
        None
    } else {
        Some(ns as i64)
    }
}

fn qos_raw_from_ptr(ptr: u64) -> isize {
    let idx = rd8(ptr) as usize;
    QOS_RAW.get(idx).copied().unwrap_or(0)
}

// --- Darwin x86_64 `swiftcc` Bodies ---

extern "C" fn body_qos_preset<const CLASS: u8>(f: &mut SwiftFrame) {
    let dst = f.indirect;
    if valid_ptr(dst) {
        wr8(dst, CLASS);
        wr64(dst + 8, 0);
    }
    f.ret1(CLASS as u64);
}

extern "C" fn body_option<const BITS: u64>(f: &mut SwiftFrame) {
    f.write_indirect_u64(BITS);
}

extern "C" fn body_time_now(f: &mut SwiftFrame) {
    f.write_indirect_u64(dispatch_time(0, 0));
}

extern "C" fn body_time_distant_future(f: &mut SwiftFrame) {
    f.write_indirect_u64(DISPATCH_TIME_FOREVER);
}

extern "C" fn body_time_init_uptime(f: &mut SwiftFrame) {
    f.write_indirect_u64(f.arg(0));
}

extern "C" fn body_time_uptime(f: &mut SwiftFrame) {
    f.ret1(rd64(f.self_));
}

extern "C" fn body_walltime_now(f: &mut SwiftFrame) {
    f.write_indirect_u64(dispatch_walltime(std::ptr::null(), 0));
}

extern "C" fn body_walltime_timespec(f: &mut SwiftFrame) {
    let ts = DispatchTimespec {
        tv_sec: f.arg(0) as i64,
        tv_nsec: f.arg(1) as i64,
    };
    f.write_indirect_u64(dispatch_walltime(&ts, 0));
}

extern "C" fn body_time_plus_interval(f: &mut SwiftFrame) {
    let base = rd64(f.arg(0));
    let out = match interval_ns(f.arg(1)) {
        Some(ns) => dispatch_time(base, ns),
        None => DISPATCH_TIME_FOREVER,
    };
    f.write_indirect_u64(out);
}

extern "C" fn body_time_plus_double(f: &mut SwiftFrame) {
    let base = rd64(f.arg(0));
    let out = match seconds_to_ns(f.f64_arg(0)) {
        Some(ns) => dispatch_time(base, ns),
        None => DISPATCH_TIME_FOREVER,
    };
    f.write_indirect_u64(out);
}

extern "C" fn body_timeout_result_eq(f: &mut SwiftFrame) {
    f.ret1(((f.arg(0) as u8) == (f.arg(1) as u8)) as u64);
}

extern "C" fn body_queue_main(f: &mut SwiftFrame) {
    let q = dispatch_get_main_queue();
    dispatch_retain(q);
    f.ret1(q as u64);
}

extern "C" fn body_queue_global(f: &mut SwiftFrame) {
    let q = dispatch_get_global_queue(qos_raw_from_ptr(f.arg(0)), 0);
    dispatch_retain(q);
    f.ret1(q as u64);
}

extern "C" fn body_queue_init(f: &mut SwiftFrame) {
    let label_str = SwiftString {
        count_and_flags: f.arg(0),
        object: f.arg(1),
    }
    .to_utf8_string();
    let label = CString::new(label_str.replace('\0', "")).unwrap_or_else(|_| CString::new("swift.queue").unwrap());
    let attrs = rd64(f.arg(3));
    let target = f.arg(5) as *mut c_void;
    let attr_ptr = if (attrs & ATTR_CONCURRENT) != 0 {
        1usize as *const c_void
    } else {
        std::ptr::null()
    };
    let q = dispatch_queue_create_with_target(label.as_ptr(), attr_ptr, target);
    f.ret1(q as u64);
}

extern "C" fn body_queue_async(f: &mut SwiftFrame) {
    let queue = f.self_ as *mut c_void;
    let group = f.arg(0) as *mut c_void;
    let flags = rd64(f.arg(2));
    let block = f.arg(3) as *mut c_void;
    submit_block(queue, group, flags, block);
}

extern "C" fn body_queue_after(f: &mut SwiftFrame) {
    let deadline = rd64(f.arg(0));
    let queue = f.self_ as *mut c_void;
    let block = f.arg(3) as *mut c_void;
    let copied = block_copy(block as *const c_void);
    if copied.is_null() {
        return;
    }
    let ctx = Box::into_raw(Box::new(BlockJob {
        block: copied,
        group: std::ptr::null_mut(),
    })) as *mut c_void;
    dispatch_after_f(deadline, queue, ctx, run_block_job);
}

#[cfg(target_arch = "x86_64")]
struct SyncClosureCtx {
    func: u64,
    context: u64,
    indirect: u64,
    r0: u64,
    r1: u64,
    err: u64,
}

#[cfg(target_arch = "x86_64")]
extern "C" fn run_sync_closure(ctx_ptr: *mut c_void) {
    let ctx = unsafe { &mut *(ctx_ptr as *mut SyncClosureCtx) };
    let (r0, r1, err) = crate::swiftcc::call_swift_closure(ctx.func, ctx.context, ctx.indirect, 0);
    ctx.r0 = r0;
    ctx.r1 = r1;
    ctx.err = err;
}

#[cfg(target_arch = "x86_64")]
fn run_queue_sync(f: &mut SwiftFrame, func: u64, context: u64, barrier: bool) {
    let mut ctx = SyncClosureCtx {
        func,
        context,
        indirect: f.indirect,
        r0: 0,
        r1: 0,
        err: 0,
    };
    let q = f.self_ as *mut c_void;
    let raw = &mut ctx as *mut SyncClosureCtx as *mut c_void;
    if barrier {
        dispatch_barrier_sync_f(q, raw, run_sync_closure);
    } else {
        dispatch_sync_f(q, raw, run_sync_closure);
    }
    f.ret2(ctx.r0, ctx.r1);
    f.error = ctx.err;
}

extern "C" fn body_queue_sync(f: &mut SwiftFrame) {
    #[cfg(target_arch = "x86_64")]
    run_queue_sync(f, f.arg(0), f.arg(1), false);
    #[cfg(not(target_arch = "x86_64"))]
    let _ = f;
}

extern "C" fn body_queue_sync_flags(f: &mut SwiftFrame) {
    #[cfg(target_arch = "x86_64")]
    {
        let barrier = (rd64(f.arg(0)) & ITEM_BARRIER) != 0;
        run_queue_sync(f, f.arg(1), f.arg(2), barrier);
    }
    #[cfg(not(target_arch = "x86_64"))]
    let _ = f;
}

extern "C" fn body_concurrent_perform(f: &mut SwiftFrame) {
    #[cfg(target_arch = "x86_64")]
    {
        let n = f.arg(0) as isize;
        let func = f.arg(1);
        let ctx = f.arg(2);
        for i in 0..n.max(0) {
            crate::swiftcc::call_swift_closure(func, ctx, 0, i as u64);
        }
    }
    #[cfg(not(target_arch = "x86_64"))]
    let _ = f;
}

extern "C" fn body_precondition(f: &mut SwiftFrame) {
    let p = f.arg(0);
    let q = rd64(p);
    let not_on = rd8(p + 8) == 2;
    let is_main = q == (dispatch_get_main_queue() as u64);
    f.ret1((!is_main || !not_on) as u64);
}

extern "C" fn body_serial_executor(f: &mut SwiftFrame) {
    f.ret2(f.self_, 0);
}

extern "C" fn body_specific_key_init(f: &mut SwiftFrame) {
    f.ret1(f.self_);
}

extern "C" fn body_set_specific(f: &mut SwiftFrame) {
    let queue = f.self_ as usize;
    let key = f.arg(0) as usize;
    let val_ptr = f.arg(1) as usize;
    let mut map = queue_specific_map().lock().unwrap();
    if val_ptr >= 0x1000 && val_ptr < 0x0000_8000_0000_0000 {
        let bytes = unsafe { std::slice::from_raw_parts(val_ptr as *const u8, 16) }.to_vec();
        map.insert((queue, key), bytes);
    } else {
        map.remove(&(queue, key));
    }
}

extern "C" fn body_get_specific(f: &mut SwiftFrame) {
    let key = f.arg(0) as usize;
    let map = queue_specific_map().lock().unwrap();
    if let Some((_, bytes)) = map.iter().find(|((_, k), _)| *k == key) {
        if valid_ptr(f.indirect) {
            unsafe {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), f.indirect as *mut u8, bytes.len());
            }
        }
        return;
    }
    // Optional<T>.none: write zeroed buffer + none tag
    if valid_ptr(f.indirect) {
        unsafe {
            std::ptr::write_bytes(f.indirect as *mut u8, 0, 16);
        }
    }
}

// --- DispatchWorkItem ---
// Object layout: +0 isa, +8 refcounts, +16 block, +24 flags, +32 cancelled

const ITEM_BLOCK: u64 = 16;
const ITEM_FLAGS: u64 = 24;
const ITEM_CANCELLED: u64 = 32;

fn init_work_item(obj: u64, flags: u64, block: u64) -> u64 {
    if valid_ptr(obj) {
        let copied = block_copy(block as *const c_void);
        wr64(obj + ITEM_BLOCK, copied as u64);
        wr64(obj + ITEM_FLAGS, flags);
        wr64(obj + ITEM_CANCELLED, 0);
    }
    obj
}

extern "C" fn body_work_item_init_qos(f: &mut SwiftFrame) {
    let obj = init_work_item(f.self_, rd64(f.arg(1)), f.arg(2));
    f.ret1(obj);
}

extern "C" fn body_work_item_init(f: &mut SwiftFrame) {
    let obj = init_work_item(f.self_, rd64(f.arg(0)), f.arg(1));
    f.ret1(obj);
}

extern "C" fn body_work_item_cancel(f: &mut SwiftFrame) {
    if valid_ptr(f.self_) {
        unsafe {
            let slot = &*((f.self_ + ITEM_CANCELLED) as *const AtomicU64);
            slot.store(1, Ordering::Release);
        }
    }
}

extern "C" fn run_work_item(ctx: *mut c_void) {
    let item = ctx as u64;
    if valid_ptr(item) {
        let cancelled = unsafe { (*((item + ITEM_CANCELLED) as *const AtomicU64)).load(Ordering::Acquire) };
        if cancelled == 0 {
            invoke_objc_block(rd64(item + ITEM_BLOCK) as *mut c_void);
        }
        swift_release(item as *mut SwiftHeapObject);
    }
}

extern "C" fn body_queue_async_item(f: &mut SwiftFrame) {
    let item = f.arg(0);
    if !valid_ptr(item) {
        return;
    }
    swift_retain(item as *mut SwiftHeapObject);
    let q = f.self_ as *mut c_void;
    if (rd64(item + ITEM_FLAGS) & ITEM_BARRIER) != 0 {
        dispatch_barrier_async_f(q, item as *mut c_void, run_work_item);
    } else {
        dispatch_async_f(q, item as *mut c_void, run_work_item);
    }
}

extern "C" fn body_queue_after_item(f: &mut SwiftFrame) {
    let deadline = rd64(f.arg(0));
    let item = f.arg(1);
    if !valid_ptr(item) {
        return;
    }
    swift_retain(item as *mut SwiftHeapObject);
    dispatch_after_f(deadline, f.self_ as *mut c_void, item as *mut c_void, run_work_item);
}

// --- DispatchGroup & DispatchSemaphore ---

extern "C" fn body_group_wait_forever(f: &mut SwiftFrame) {
    let _ = dispatch_group_wait(f.self_ as *mut c_void, DISPATCH_TIME_FOREVER);
}

extern "C" fn body_group_wait_timeout(f: &mut SwiftFrame) {
    let r = dispatch_group_wait(f.self_ as *mut c_void, rd64(f.arg(0)));
    f.ret1(if r == 0 { 0 } else { 1 });
}

extern "C" fn body_group_notify(f: &mut SwiftFrame) {
    let group = f.self_ as *mut c_void;
    let flags = rd64(f.arg(1));
    let queue = f.arg(2) as *mut c_void;
    let block = f.arg(3) as *mut c_void;
    let _ = dispatch_group_wait(group, DISPATCH_TIME_FOREVER);
    submit_block(queue, std::ptr::null_mut(), flags, block);
}

extern "C" fn body_sema_wait_forever(f: &mut SwiftFrame) {
    let _ = dispatch_semaphore_wait(f.self_ as *mut c_void, DISPATCH_TIME_FOREVER);
}

extern "C" fn body_sema_wait_timeout(f: &mut SwiftFrame) {
    let r = dispatch_semaphore_wait(f.self_ as *mut c_void, rd64(f.arg(0)));
    f.ret1(if r == 0 { 0 } else { 1 });
}

extern "C" fn body_sema_signal(f: &mut SwiftFrame) {
    f.ret1(dispatch_semaphore_signal(f.self_ as *mut c_void) as u64);
}

// --- DispatchSource ---

extern "C" fn body_make_timer_source(f: &mut SwiftFrame) {
    let flags = rd64(f.arg(0)) as usize;
    let queue = f.arg(1) as *mut c_void;
    let src = dispatch_source_create(1usize as *const c_void, 0, flags, queue);
    f.ret1(src as u64);
}

extern "C" fn body_make_vnode_source(f: &mut SwiftFrame) {
    let fd = f.arg(0) as usize;
    let mask = rd64(f.arg(1)) as usize;
    let queue = f.arg(2) as *mut c_void;
    let src = dispatch_source_create(2usize as *const c_void, fd, mask, queue);
    f.ret1(src as u64);
}

extern "C" fn run_source_block(ctx: *mut c_void) {
    invoke_objc_block(ctx);
}

extern "C" fn body_source_set_event_handler(f: &mut SwiftFrame) {
    let src = f.self_ as *mut c_void;
    let block = f.arg(2) as *mut c_void;
    if !block.is_null() {
        let copied = block_copy(block as *const c_void);
        obuntu_abi_darwin::sync::dispatch_set_context(src, copied);
        dispatch_source_set_event_handler_f(src, Some(run_source_block));
    } else {
        dispatch_source_set_event_handler_f(src, None);
    }
}

extern "C" fn body_source_noop(_f: &mut SwiftFrame) {}

extern "C" fn body_source_resume(f: &mut SwiftFrame) {
    dispatch_resume(f.self_ as *mut c_void);
}

extern "C" fn body_source_suspend(f: &mut SwiftFrame) {
    dispatch_suspend(f.self_ as *mut c_void);
}

extern "C" fn body_source_cancel(f: &mut SwiftFrame) {
    dispatch_source_cancel(f.self_ as *mut c_void);
}

extern "C" fn body_timer_schedule_interval(f: &mut SwiftFrame) {
    let src = f.self_ as *mut c_void;
    let deadline = rd64(f.arg(0));
    let repeating = interval_ns(f.arg(1)).map(|n| n.max(0) as u64).unwrap_or(DISPATCH_TIME_FOREVER);
    let leeway = interval_ns(f.arg(2)).map(|n| n.max(0) as u64).unwrap_or(0);
    dispatch_source_set_timer(src, deadline, repeating, leeway);
}

extern "C" fn body_timer_schedule_double(f: &mut SwiftFrame) {
    let src = f.self_ as *mut c_void;
    let deadline = rd64(f.arg(0));
    let repeating = seconds_to_ns(f.f64_arg(0)).map(|n| n.max(0) as u64).unwrap_or(DISPATCH_TIME_FOREVER);
    let leeway = interval_ns(f.arg(1)).map(|n| n.max(0) as u64).unwrap_or(0);
    dispatch_source_set_timer(src, deadline, repeating, leeway);
}

// --- DispatchData ---

extern "C" fn body_data_empty(f: &mut SwiftFrame) {
    let d = dispatch_data_create(std::ptr::null(), 0, std::ptr::null_mut(), std::ptr::null_mut());
    f.write_indirect_u64(d as u64);
}

extern "C" fn body_data_count(f: &mut SwiftFrame) {
    let d = rd64(f.self_) as *const c_void;
    f.ret1(dispatch_data_get_size(d) as u64);
}

// --- DispatchQueue Combine Scheduler ---

extern "C" fn body_sched_time_init(f: &mut SwiftFrame) {
    f.write_indirect_u64(rd64(f.arg(0)));
}

extern "C" fn body_stride_int<const UNIT: i64>(f: &mut SwiftFrame) {
    f.write_indirect_u64((f.arg(0) as i64).saturating_mul(UNIT) as u64);
}

extern "C" fn body_stride_double(f: &mut SwiftFrame) {
    let ns = seconds_to_ns(f.f64_arg(0)).unwrap_or(i64::MAX);
    f.write_indirect_u64(ns as u64);
}

extern "C" fn body_sched_min_tolerance(f: &mut SwiftFrame) {
    f.write_indirect_u64(0);
}

extern "C" fn body_sched_schedule_now(f: &mut SwiftFrame) {
    #[cfg(target_arch = "x86_64")]
    {
        let func = f.arg(1);
        let ctx = f.arg(2);
        crate::swiftcc::call_swift_closure(func, ctx, 0, 0);
    }
    #[cfg(not(target_arch = "x86_64"))]
    let _ = f;
}

extern "C" fn body_sched_schedule_after(_f: &mut SwiftFrame) {}

extern "C" fn body_sched_schedule_interval(f: &mut SwiftFrame) {
    let cancel = crate::overlays::combine_cancellable_cancel as *const () as u64;
    f.ret1(cancel);
}

// --- x86_64 `swiftcc` Assembly Entries ---

#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dqos_bg, body_qos_preset::<0>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dqos_util, body_qos_preset::<1>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dqos_def, body_qos_preset::<2>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dqos_ui_init, body_qos_preset::<3>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dqos_ui_inter, body_qos_preset::<4>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dqos_unspec, body_qos_preset::<5>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dwif_barrier, body_option::<ITEM_BARRIER>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dwif_inherit, body_option::<ITEM_INHERIT_QOS>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dqa_concurrent, body_option::<ATTR_CONCURRENT>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dfs_delete, body_option::<0x1>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dfs_write, body_option::<0x2>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dfs_rename, body_option::<0x20>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dtime_now, body_time_now);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dtime_future, body_time_distant_future);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dtime_init_uptime, body_time_init_uptime);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dtime_uptime, body_time_uptime);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dwall_now, body_walltime_now);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dwall_ts, body_walltime_timespec);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dtime_plus_int, body_time_plus_interval);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dtime_plus_dbl, body_time_plus_double);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dtimeout_eq, body_timeout_result_eq);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dq_main, body_queue_main);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dq_global, body_queue_global);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dq_init, body_queue_init);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dq_async, body_queue_async);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dq_after, body_queue_after);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dq_sync, body_queue_sync);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dq_sync_flags, body_queue_sync_flags);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dq_cperform, body_concurrent_perform);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dprecond, body_precondition);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dq_serial_exec, body_serial_executor);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dspec_init, body_specific_key_init);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dq_set_spec, body_set_specific);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dq_get_spec, body_get_specific);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dwi_init_qos, body_work_item_init_qos);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dwi_init, body_work_item_init);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dwi_cancel, body_work_item_cancel);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dq_async_item, body_queue_async_item);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dq_after_item, body_queue_after_item);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dg_wait, body_group_wait_forever);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dg_wait_to, body_group_wait_timeout);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dg_notify, body_group_notify);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ds_wait, body_sema_wait_forever);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ds_wait_to, body_sema_wait_timeout);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ds_signal, body_sema_signal);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dsrc_timer, body_make_timer_source);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dsrc_vnode, body_make_vnode_source);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dsrc_ev, body_source_set_event_handler);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dsrc_noop, body_source_noop);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dsrc_resume, body_source_resume);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dsrc_suspend, body_source_suspend);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dsrc_cancel, body_source_cancel);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dsrc_sched_int, body_timer_schedule_interval);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dsrc_sched_dbl, body_timer_schedule_double);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ddata_empty, body_data_empty);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ddata_count, body_data_count);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dsched_time, body_sched_time_init);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dstride_s, body_stride_int::<1_000_000_000>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dstride_ms, body_stride_int::<1_000_000>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dstride_ns, body_stride_int::<1>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dstride_dbl, body_stride_double);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dsched_tol, body_sched_min_tolerance);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dsched_now, body_sched_schedule_now);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dsched_after, body_sched_schedule_after);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dsched_int, body_sched_schedule_interval);

fn make_conf_stub(tag: usize, desc: *const NominalTypeDescriptor) -> usize {
    Box::into_raw(Box::new([tag, desc as usize, 0usize, 0usize])) as usize
}

fn register_triple(
    syms: &mut HashMap<&'static str, usize>,
    ma_sym: &'static str,
    mn_sym: &'static str,
    n_sym: &'static str,
    rec: DispatchTypeRecord,
    ma_addr: usize,
) {
    syms.insert(ma_sym, ma_addr);
    syms.insert(mn_sym, rec.desc as usize);
    syms.insert(n_sym, rec.meta as usize);
}

pub fn register_dispatch_overlay_symbols(syms: &mut HashMap<&'static str, usize>) {
    let dt = dispatch_types();

    // Metadata (*Ma, *Mn, *N) for all Dispatch overlay types
    register_triple(syms, "_$s8Dispatch0A3QoSVMa", "_$s8Dispatch0A3QoSVMn", "_$s8Dispatch0A3QoSVN", dt.t_qos, ma_qos as *const () as usize);
    register_triple(syms, "_$s8Dispatch0A3QoSV0B6SClassOMa", "_$s8Dispatch0A3QoSV0B6SClassOMn", "_$s8Dispatch0A3QoSV0B6SClassON", dt.t_qos_class, ma_qos_class as *const () as usize);
    register_triple(syms, "_$s8Dispatch0A4TimeVMa", "_$s8Dispatch0A4TimeVMn", "_$s8Dispatch0A4TimeVN", dt.t_time, ma_time as *const () as usize);
    register_triple(syms, "_$s8Dispatch0A8WallTimeVMa", "_$s8Dispatch0A8WallTimeVMn", "_$s8Dispatch0A8WallTimeVN", dt.t_wall_time, ma_wall_time as *const () as usize);
    register_triple(syms, "_$s8Dispatch0A12TimeIntervalOMa", "_$s8Dispatch0A12TimeIntervalOMn", "_$s8Dispatch0A12TimeIntervalON", dt.t_time_interval, ma_time_interval as *const () as usize);
    register_triple(syms, "_$s8Dispatch0A13TimeoutResultOMa", "_$s8Dispatch0A13TimeoutResultOMn", "_$s8Dispatch0A13TimeoutResultON", dt.t_timeout_result, ma_timeout_result as *const () as usize);
    register_triple(syms, "_$s8Dispatch0A8WorkItemCMa", "_$s8Dispatch0A8WorkItemCMn", "_$s8Dispatch0A8WorkItemCN", dt.t_work_item, ma_work_item as *const () as usize);
    register_triple(syms, "_$s8Dispatch0A13WorkItemFlagsVMa", "_$s8Dispatch0A13WorkItemFlagsVMn", "_$s8Dispatch0A13WorkItemFlagsVN", dt.t_work_item_flags, ma_work_item_flags as *const () as usize);
    register_triple(syms, "_$s8Dispatch0A9PredicateOMa", "_$s8Dispatch0A9PredicateOMn", "_$s8Dispatch0A9PredicateON", dt.t_predicate, ma_predicate as *const () as usize);
    register_triple(syms, "_$s8Dispatch0A11SpecificKeyCMa", "_$s8Dispatch0A11SpecificKeyCMn", "_$s8Dispatch0A11SpecificKeyCN", dt.t_specific_key, ma_specific_key as *const () as usize);
    register_triple(syms, "_$s8Dispatch0A4DataVMa", "_$s8Dispatch0A4DataVMn", "_$s8Dispatch0A4DataVN", dt.t_data, ma_data as *const () as usize);
    register_triple(syms, "_$sSo17OS_dispatch_queueC8DispatchE10AttributesVMa", "_$sSo17OS_dispatch_queueC8DispatchE10AttributesVMn", "_$sSo17OS_dispatch_queueC8DispatchE10AttributesVN", dt.t_queue_attributes, ma_queue_attributes as *const () as usize);
    register_triple(syms, "_$sSo24OS_dispatch_queue_serialC8DispatchE10AttributesVMa", "_$sSo24OS_dispatch_queue_serialC8DispatchE10AttributesVMn", "_$sSo24OS_dispatch_queue_serialC8DispatchE10AttributesVN", dt.t_serial_attributes, ma_serial_attributes as *const () as usize);
    register_triple(syms, "_$sSo17OS_dispatch_queueC8DispatchE20AutoreleaseFrequencyOMa", "_$sSo17OS_dispatch_queueC8DispatchE20AutoreleaseFrequencyOMn", "_$sSo17OS_dispatch_queueC8DispatchE20AutoreleaseFrequencyON", dt.t_autorelease_freq, ma_autorelease_freq as *const () as usize);
    register_triple(syms, "_$sSo17OS_dispatch_queueC8DispatchE17SchedulerTimeTypeVMa", "_$sSo17OS_dispatch_queueC8DispatchE17SchedulerTimeTypeVMn", "_$sSo17OS_dispatch_queueC8DispatchE17SchedulerTimeTypeVN", dt.t_scheduler_time, ma_scheduler_time as *const () as usize);
    register_triple(syms, "_$sSo17OS_dispatch_queueC8DispatchE17SchedulerTimeTypeV6StrideVMa", "_$sSo17OS_dispatch_queueC8DispatchE17SchedulerTimeTypeV6StrideVMn", "_$sSo17OS_dispatch_queueC8DispatchE17SchedulerTimeTypeV6StrideVN", dt.t_scheduler_stride, ma_scheduler_stride as *const () as usize);
    register_triple(syms, "_$sSo17OS_dispatch_queueC8DispatchE16SchedulerOptionsVMa", "_$sSo17OS_dispatch_queueC8DispatchE16SchedulerOptionsVMn", "_$sSo17OS_dispatch_queueC8DispatchE16SchedulerOptionsVN", dt.t_scheduler_options, ma_scheduler_options as *const () as usize);
    register_triple(syms, "_$sSo18OS_dispatch_sourceC8DispatchE10TimerFlagsVMa", "_$sSo18OS_dispatch_sourceC8DispatchE10TimerFlagsVMn", "_$sSo18OS_dispatch_sourceC8DispatchE10TimerFlagsVN", dt.t_timer_flags, ma_timer_flags as *const () as usize);
    register_triple(syms, "_$sSo18OS_dispatch_sourceC8DispatchE15FileSystemEventVMa", "_$sSo18OS_dispatch_sourceC8DispatchE15FileSystemEventVMn", "_$sSo18OS_dispatch_sourceC8DispatchE15FileSystemEventVN", dt.t_fs_event, ma_fs_event as *const () as usize);

    // Value witness tables for key Dispatch types
    syms.insert("_$sSo17OS_dispatch_queueC8DispatchE20AutoreleaseFrequencyOWV", metadata_vwt(dt.t_autorelease_freq.meta) as usize);
    syms.insert("_$s8Dispatch0A3QoSVWV", metadata_vwt(dt.t_qos.meta) as usize);
    syms.insert("_$s8Dispatch0A4TimeVWV", metadata_vwt(dt.t_time.meta) as usize);

    // Enum case tag descriptors (*FWC)
    let t0 = (&TAG_0 as *const u32) as usize;
    let t1 = (&TAG_1 as *const u32) as usize;
    let t2 = (&TAG_2 as *const u32) as usize;
    let t3 = (&TAG_3 as *const u32) as usize;
    let t4 = (&TAG_4 as *const u32) as usize;
    let t5 = (&TAG_5 as *const u32) as usize;
    let tags: &[(&'static str, usize)] = &[
        // AutoreleaseFrequency
        ("_$sSo17OS_dispatch_queueC8DispatchE20AutoreleaseFrequencyO7inherityA2EmFWC", t0),
        ("_$sSo17OS_dispatch_queueC8DispatchE20AutoreleaseFrequencyO8workItemyA2EmFWC", t1),
        ("_$sSo17OS_dispatch_queueC8DispatchE20AutoreleaseFrequencyO5neveryA2EmFWC", t2),
        // QoSClass
        ("_$s8Dispatch0A3QoSV0B6SClassO10backgroundyA2EmFWC", t0),
        ("_$s8Dispatch0A3QoSV0B6SClassO7utilityyA2EmFWC", t1),
        ("_$s8Dispatch0A3QoSV0B6SClassO7defaultyA2EmFWC", t2),
        ("_$s8Dispatch0A3QoSV0B6SClassO13userInitiatedyA2EmFWC", t3),
        ("_$s8Dispatch0A3QoSV0B6SClassO15userInteractiveyA2EmFWC", t4),
        ("_$s8Dispatch0A3QoSV0B6SClassO11unspecifiedyA2EmFWC", t5),
        // DispatchTimeInterval
        ("_$s8Dispatch0A12TimeIntervalO7secondsyACSicACmFWC", t0),
        ("_$s8Dispatch0A12TimeIntervalO12millisecondsyACSicACmFWC", t1),
        ("_$s8Dispatch0A12TimeIntervalO12microsecondsyACSicACmFWC", t2),
        ("_$s8Dispatch0A12TimeIntervalO11nanosecondsyACSicACmFWC", t3),
        ("_$s8Dispatch0A12TimeIntervalO5neveryA2CmFWC", t4),
        // DispatchPredicate
        ("_$s8Dispatch0A9PredicateO7onQueueyACSo17OS_dispatch_queueCcACmFWC", t0),
        ("_$s8Dispatch0A9PredicateO16onQueueAsBarrieryACSo17OS_dispatch_queueCcACmFWC", t1),
        ("_$s8Dispatch0A9PredicateO10notOnQueueyACSo17OS_dispatch_queueCcACmFWC", t2),
    ];
    for &(k, v) in tags {
        syms.insert(k, v);
    }

    // Protocol conformance descriptors (*Mc)
    static CONFS: OnceLock<[usize; 11]> = OnceLock::new();
    let confs = CONFS.get_or_init(|| [
        make_conf_stub(1, dt.t_time_interval.desc),
        make_conf_stub(2, dt.t_work_item_flags.desc),
        make_conf_stub(3, dt.t_queue_attributes.desc),
        make_conf_stub(4, dt.t_serial_attributes.desc),
        make_conf_stub(5, dt.t_timer_flags.desc),
        make_conf_stub(6, dt.t_fs_event.desc),
        make_conf_stub(7, dt.t_scheduler_time.desc),
        make_conf_stub(8, dt.t_scheduler_stride.desc),
        make_conf_stub(9, dt.t_scheduler_stride.desc),
        make_conf_stub(10, dt.t_scheduler_stride.desc),
        make_conf_stub(11, dt.t_queue_attributes.desc),
    ]);
    let conf_entries: &[(&'static str, usize)] = &[
        ("_$s8Dispatch0A12TimeIntervalOSQAAMc", confs[0]),
        ("_$s8Dispatch0A13WorkItemFlagsVs10SetAlgebraAAMc", confs[1]),
        ("_$sSo17OS_dispatch_queueC8DispatchE10AttributesVs10SetAlgebraACMc", confs[2]),
        ("_$sSo24OS_dispatch_queue_serialC8DispatchE10AttributesVs10SetAlgebraACMc", confs[3]),
        ("_$sSo18OS_dispatch_sourceC8DispatchE10TimerFlagsVs10SetAlgebraACMc", confs[4]),
        ("_$sSo18OS_dispatch_sourceC8DispatchE15FileSystemEventVs10SetAlgebraACMc", confs[5]),
        ("_$sSo17OS_dispatch_queueC8DispatchE17SchedulerTimeTypeVSxACMc", confs[6]),
        ("_$sSo17OS_dispatch_queueC8DispatchE17SchedulerTimeTypeV6StrideVSLACMc", confs[7]),
        ("_$sSo17OS_dispatch_queueC8DispatchE17SchedulerTimeTypeV6StrideVs18AdditiveArithmeticACMc", confs[8]),
        ("_$sSo17OS_dispatch_queueC8DispatchE17SchedulerTimeTypeV6StrideV7Combine0eF19IntervalConvertibleACMc", confs[9]),
        ("_$sSo17OS_dispatch_queueC7Combine9Scheduler8DispatchMc", confs[10]),
    ];
    for &(k, v) in conf_entries {
        syms.insert(k, v);
    }

    #[cfg(target_arch = "x86_64")]
    let funcs: &[(&'static str, usize)] = &[
        // DispatchQoS presets
        ("_$s8Dispatch0A3QoSV10backgroundACvgZ", crate::swift_entry_addr!(obuntu_aot_dqos_bg)),
        ("_$s8Dispatch0A3QoSV7utilityACvgZ", crate::swift_entry_addr!(obuntu_aot_dqos_util)),
        ("_$s8Dispatch0A3QoSV7defaultACvgZ", crate::swift_entry_addr!(obuntu_aot_dqos_def)),
        ("_$s8Dispatch0A3QoSV13userInitiatedACvgZ", crate::swift_entry_addr!(obuntu_aot_dqos_ui_init)),
        ("_$s8Dispatch0A3QoSV15userInteractiveACvgZ", crate::swift_entry_addr!(obuntu_aot_dqos_ui_inter)),
        ("_$s8Dispatch0A3QoSV11unspecifiedACvgZ", crate::swift_entry_addr!(obuntu_aot_dqos_unspec)),
        // Option sets
        ("_$s8Dispatch0A13WorkItemFlagsV7barrierACvgZ", crate::swift_entry_addr!(obuntu_aot_dwif_barrier)),
        ("_$s8Dispatch0A13WorkItemFlagsV10inheritQoSACvgZ", crate::swift_entry_addr!(obuntu_aot_dwif_inherit)),
        ("_$sSo17OS_dispatch_queueC8DispatchE10AttributesV10concurrentAEvgZ", crate::swift_entry_addr!(obuntu_aot_dqa_concurrent)),
        ("_$sSo18OS_dispatch_sourceC8DispatchE15FileSystemEventV6deleteAEvgZ", crate::swift_entry_addr!(obuntu_aot_dfs_delete)),
        ("_$sSo18OS_dispatch_sourceC8DispatchE15FileSystemEventV5writeAEvgZ", crate::swift_entry_addr!(obuntu_aot_dfs_write)),
        ("_$sSo18OS_dispatch_sourceC8DispatchE15FileSystemEventV6renameAEvgZ", crate::swift_entry_addr!(obuntu_aot_dfs_rename)),
        // DispatchTime & DispatchWallTime & DispatchTimeoutResult
        ("_$s8Dispatch0A4TimeV3nowACyFZ", crate::swift_entry_addr!(obuntu_aot_dtime_now)),
        ("_$s8Dispatch0A4TimeV13distantFutureACvgZ", crate::swift_entry_addr!(obuntu_aot_dtime_future)),
        ("_$s8Dispatch0A4TimeV17uptimeNanosecondsACs6UInt64V_tcfC", crate::swift_entry_addr!(obuntu_aot_dtime_init_uptime)),
        ("_$s8Dispatch0A4TimeV17uptimeNanosecondss6UInt64Vvg", crate::swift_entry_addr!(obuntu_aot_dtime_uptime)),
        ("_$s8Dispatch0A8WallTimeV3nowACyFZ", crate::swift_entry_addr!(obuntu_aot_dwall_now)),
        ("_$s8Dispatch0A8WallTimeV13distantFutureACvgZ", crate::swift_entry_addr!(obuntu_aot_dtime_future)),
        ("_$s8Dispatch0A8WallTimeV8timespecACSo0D0V_tcfC", crate::swift_entry_addr!(obuntu_aot_dwall_ts)),
        ("_$s8Dispatch1poiyAA0A4TimeVAD_AA0aB8IntervalOtF", crate::swift_entry_addr!(obuntu_aot_dtime_plus_int)),
        ("_$s8Dispatch1poiyAA0A4TimeVAD_SdtF", crate::swift_entry_addr!(obuntu_aot_dtime_plus_dbl)),
        ("_$s8Dispatch0A13TimeoutResultO2eeoiySbAC_ACtFZ", crate::swift_entry_addr!(obuntu_aot_dtimeout_eq)),
        // DispatchQueue
        ("_$sSo17OS_dispatch_queueC8DispatchE4mainABvgZ", crate::swift_entry_addr!(obuntu_aot_dq_main)),
        ("_$sSo17OS_dispatch_queueC8DispatchE6global3qosAbC0D3QoSV0G6SClassO_tFZ", crate::swift_entry_addr!(obuntu_aot_dq_global)),
        ("_$sSo17OS_dispatch_queueC8DispatchE5label3qos10attributes20autoreleaseFrequency6targetABSS_AC0D3QoSVAbCE10AttributesVAbCE011AutoreleaseI0OABSgtcfC", crate::swift_entry_addr!(obuntu_aot_dq_init)),
        ("_$sSo24OS_dispatch_queue_serialC8DispatchE5label3qos10attributes20autoreleaseFrequency6targetABSS_AC0E3QoSVAbCE10AttributesVSo0a1_b1_C0CACE011AutoreleaseJ0OANSgtcfC", crate::swift_entry_addr!(obuntu_aot_dq_init)),
        ("_$sSo17OS_dispatch_queueC8DispatchE5async5group3qos5flags7executeySo0a1_b1_F0CSg_AC0D3QoSVAC0D13WorkItemFlagsVyyXBtF", crate::swift_entry_addr!(obuntu_aot_dq_async)),
        ("_$sSo17OS_dispatch_queueC8DispatchE5async7executeyAC0D8WorkItemC_tF", crate::swift_entry_addr!(obuntu_aot_dq_async_item)),
        ("_$sSo17OS_dispatch_queueC8DispatchE10asyncAfter8deadline3qos5flags7executeyAC0D4TimeV_AC0D3QoSVAC0D13WorkItemFlagsVyyXBtF", crate::swift_entry_addr!(obuntu_aot_dq_after)),
        ("_$sSo17OS_dispatch_queueC8DispatchE10asyncAfter8deadline7executeyAC0D4TimeV_AC0D8WorkItemCtF", crate::swift_entry_addr!(obuntu_aot_dq_after_item)),
        ("_$sSo17OS_dispatch_queueC8DispatchE4sync7executexxyKXE_tKlF", crate::swift_entry_addr!(obuntu_aot_dq_sync)),
        ("_$sSo17OS_dispatch_queueC8DispatchE4sync5flags7executexAC0D13WorkItemFlagsV_xyKXEtKlF", crate::swift_entry_addr!(obuntu_aot_dq_sync_flags)),
        ("_$sSo17OS_dispatch_queueC8DispatchE17concurrentPerform10iterations7executeySi_ySiXEtFZ", crate::swift_entry_addr!(obuntu_aot_dq_cperform)),
        ("_$s8Dispatch25_dispatchPreconditionTestySbAA0A9PredicateOF", crate::swift_entry_addr!(obuntu_aot_dprecond)),
        ("_$sSo33OS_dispatch_queue_serial_executorC8DispatchE23asUnownedSerialExecutorSceyF", crate::swift_entry_addr!(obuntu_aot_dq_serial_exec)),
        ("_$s8Dispatch0A11SpecificKeyCACyxGycfc", crate::swift_entry_addr!(obuntu_aot_dspec_init)),
        ("_$sSo17OS_dispatch_queueC8DispatchE11setSpecific3key5valueyAC0dF3KeyCyxG_xSgtlF", crate::swift_entry_addr!(obuntu_aot_dq_set_spec)),
        ("_$sSo17OS_dispatch_queueC8DispatchE11getSpecific3keyxSgAC0dF3KeyCyxG_tlFZ", crate::swift_entry_addr!(obuntu_aot_dq_get_spec)),
        // DispatchWorkItem
        ("_$s8Dispatch0A8WorkItemC3qos5flags5blockAcA0A3QoSV_AA0abC5FlagsVyyXBtcfc", crate::swift_entry_addr!(obuntu_aot_dwi_init_qos)),
        ("_$s8Dispatch0A8WorkItemC5flags5blockAcA0abC5FlagsV_yyXBtcfc", crate::swift_entry_addr!(obuntu_aot_dwi_init)),
        ("_$s8Dispatch0A8WorkItemC6cancelyyFTj", crate::swift_entry_addr!(obuntu_aot_dwi_cancel)),
        // DispatchGroup & DispatchSemaphore
        ("_$sSo17OS_dispatch_groupC8DispatchE4waityyF", crate::swift_entry_addr!(obuntu_aot_dg_wait)),
        ("_$sSo17OS_dispatch_groupC8DispatchE4wait7timeoutAC0D13TimeoutResultOAC0D4TimeV_tF", crate::swift_entry_addr!(obuntu_aot_dg_wait_to)),
        ("_$sSo17OS_dispatch_groupC8DispatchE6notify3qos5flags5queue7executeyAC0D3QoSV_AC0D13WorkItemFlagsVSo0a1_b1_H0CyyXBtF", crate::swift_entry_addr!(obuntu_aot_dg_notify)),
        ("_$sSo21OS_dispatch_semaphoreC8DispatchE4waityyF", crate::swift_entry_addr!(obuntu_aot_ds_wait)),
        ("_$sSo21OS_dispatch_semaphoreC8DispatchE4wait7timeoutAC0D13TimeoutResultOAC0D4TimeV_tF", crate::swift_entry_addr!(obuntu_aot_ds_wait_to)),
        ("_$sSo21OS_dispatch_semaphoreC8DispatchE6signalSiyF", crate::swift_entry_addr!(obuntu_aot_ds_signal)),
        // DispatchSource
        ("_$sSo18OS_dispatch_sourceC8DispatchE15makeTimerSource5flags5queueSo0a1_b1_C6_timer_pAbCE0F5FlagsV_So0a1_b1_I0CSgtFZ", crate::swift_entry_addr!(obuntu_aot_dsrc_timer)),
        ("_$sSo18OS_dispatch_sourceC8DispatchE26makeFileSystemObjectSource14fileDescriptor9eventMask5queueSo0a1_b1_C6_vnode_ps5Int32V_AbCE0fG5EventVSo0a1_b1_N0CSgtFZ", crate::swift_entry_addr!(obuntu_aot_dsrc_vnode)),
        ("_$sSo18OS_dispatch_sourceP8DispatchE15setEventHandler3qos5flags7handleryAC0D3QoSV_AC0D13WorkItemFlagsVyyXBSgtF", crate::swift_entry_addr!(obuntu_aot_dsrc_ev)),
        ("_$sSo18OS_dispatch_sourceP8DispatchE16setCancelHandler3qos5flags7handleryAC0D3QoSV_AC0D13WorkItemFlagsVyyXBSgtF", crate::swift_entry_addr!(obuntu_aot_dsrc_noop)),
        ("_$sSo18OS_dispatch_sourceP8DispatchE6resumeyyF", crate::swift_entry_addr!(obuntu_aot_dsrc_resume)),
        ("_$sSo18OS_dispatch_sourceP8DispatchE7suspendyyF", crate::swift_entry_addr!(obuntu_aot_dsrc_suspend)),
        ("_$sSo18OS_dispatch_sourceP8DispatchE6cancelyyF", crate::swift_entry_addr!(obuntu_aot_dsrc_cancel)),
        ("_$sSo18OS_dispatch_sourceP8DispatchE8activateyyF", crate::swift_entry_addr!(obuntu_aot_dsrc_resume)),
        ("_$sSo24OS_dispatch_source_timerP8DispatchE8schedule8deadline9repeating6leewayyAC0E4TimeV_AC0eJ8IntervalOAKtF", crate::swift_entry_addr!(obuntu_aot_dsrc_sched_int)),
        ("_$sSo24OS_dispatch_source_timerP8DispatchE8schedule8deadline9repeating6leewayyAC0E4TimeV_SdAC0eJ8IntervalOtF", crate::swift_entry_addr!(obuntu_aot_dsrc_sched_dbl)),
        // DispatchData
        ("_$s8Dispatch0A4DataV5emptyACvgZ", crate::swift_entry_addr!(obuntu_aot_ddata_empty)),
        ("_$s8Dispatch0A4DataV5countSivg", crate::swift_entry_addr!(obuntu_aot_ddata_count)),
        // Combine Scheduler on DispatchQueue
        ("_$sSo17OS_dispatch_queueC8DispatchE3nowAbCE17SchedulerTimeTypeVvg", crate::swift_entry_addr!(obuntu_aot_dtime_now)),
        ("_$sSo17OS_dispatch_queueC8DispatchE16minimumToleranceAbCE17SchedulerTimeTypeV6StrideVvg", crate::swift_entry_addr!(obuntu_aot_dsched_tol)),
        ("_$sSo17OS_dispatch_queueC8DispatchE17SchedulerTimeTypeVyAeC0dF0VcfC", crate::swift_entry_addr!(obuntu_aot_dsched_time)),
        ("_$sSo17OS_dispatch_queueC8DispatchE17SchedulerTimeTypeV6StrideV7secondsyAGSiFZ", crate::swift_entry_addr!(obuntu_aot_dstride_s)),
        ("_$sSo17OS_dispatch_queueC8DispatchE17SchedulerTimeTypeV6StrideV7secondsyAGSdFZ", crate::swift_entry_addr!(obuntu_aot_dstride_dbl)),
        ("_$sSo17OS_dispatch_queueC8DispatchE17SchedulerTimeTypeV6StrideV12millisecondsyAGSiFZ", crate::swift_entry_addr!(obuntu_aot_dstride_ms)),
        ("_$sSo17OS_dispatch_queueC8DispatchE17SchedulerTimeTypeV6StrideV14integerLiteralAGSi_tcfC", crate::swift_entry_addr!(obuntu_aot_dstride_ns)),
        ("_$sSo17OS_dispatch_queueC8DispatchE17SchedulerTimeTypeV6StrideV12floatLiteralAGSd_tcfC", crate::swift_entry_addr!(obuntu_aot_dstride_dbl)),
        ("_$sSo17OS_dispatch_queueC8DispatchE8schedule7options_yAbCE16SchedulerOptionsVSg_yyctF", crate::swift_entry_addr!(obuntu_aot_dsched_now)),
        ("_$sSo17OS_dispatch_queueC8DispatchE8schedule5after9tolerance7options_yAbCE17SchedulerTimeTypeV_AI6StrideVAbCE0I7OptionsVSgyyctF", crate::swift_entry_addr!(obuntu_aot_dsched_after)),
        ("_$sSo17OS_dispatch_queueC8DispatchE8schedule5after8interval9tolerance7options_7Combine11Cancellable_pAbCE17SchedulerTimeTypeV_AL6StrideVAnbCE0L7OptionsVSgyyctF", crate::swift_entry_addr!(obuntu_aot_dsched_int)),
    ];

    #[cfg(not(target_arch = "x86_64"))]
    let funcs: &[(&'static str, usize)] = &[];

    for &(k, v) in funcs {
        syms.insert(k, v);
    }
}
