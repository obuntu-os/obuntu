//! Apple `Dispatch` Swift overlay (`libswiftDispatch`) backed by `obuntu_abi_darwin::sync`:
//! `DispatchQueue`, `DispatchQoS`, `DispatchGroup`, `DispatchSemaphore`, `DispatchWorkItem`,
//! `DispatchWorkItemFlags`, `DispatchTime`, `DispatchWallTime`, `DispatchTimeInterval`,
//! `DispatchTimeoutResult`, `DispatchPredicate`, `DispatchSpecificKey`, `DispatchData`,
//! and `DispatchSource`.

use crate::heap::{swift_release, swift_retain, SwiftHeapObject};
use crate::metadata::{
    self, alloc_nominal_descriptor, intern_mangled_type, metadata_vwt,
    MetadataResponse, NominalTypeDescriptor, KIND_CLASS, KIND_ENUM, KIND_STRUCT,
};
use crate::stdlib::SwiftString;
use crate::swiftcc::SwiftFrame;
use obuntu_abi_darwin::{queues, sync};
use obuntu_abi_darwin::sync::{
    dispatch_after_f, dispatch_async_f, dispatch_barrier_async_f, dispatch_barrier_sync_f,
    dispatch_data_create, dispatch_data_get_size, dispatch_get_global_queue,
    dispatch_get_main_queue, dispatch_group_enter, dispatch_group_leave, dispatch_group_wait,
    dispatch_queue_create_with_target, dispatch_release, dispatch_retain, dispatch_resume,
    dispatch_semaphore_signal, dispatch_semaphore_wait, dispatch_source_cancel,
    dispatch_source_create, dispatch_source_set_timer, dispatch_suspend, dispatch_sync_f,
    dispatch_time, dispatch_walltime, DispatchTimespec,
};
use obuntu_abi_objc::blocks::{block_copy, block_release};
use std::collections::HashMap;
use std::ffi::{c_void, CString};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

const DISPATCH_TIME_FOREVER: u64 = u64::MAX;
const ITEM_BARRIER: u64 = 0x1;
const ITEM_INHERIT_QOS: u64 = 0x10;
const ATTR_CONCURRENT: u64 = 0x2;
const ATTR_INACTIVE: u64 = 0x4;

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
    if block as usize >= 0x1000 {
        obuntu_abi_darwin::work_blocks::run_block(block);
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
        dispatch_release(job.group);
    }
}

fn submit_block(queue: *mut c_void, group: *mut c_void, flags: u64, block: *mut c_void) {
    let copied = block_copy(block as *const c_void);
    if copied.is_null() {
        return;
    }
    if !group.is_null() {
        dispatch_retain(group);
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
    pub t_mem_pressure: DispatchTypeRecord,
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
        t_mem_pressure: make_dispatch_type("So18OS_dispatch_sourceC8DispatchE19MemoryPressureEventV", "DispatchSource.MemoryPressureEvent", KIND_STRUCT, 8, 8),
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
def_dispatch_accessor!(ma_mem_pressure, t_mem_pressure);

fn specific_key_descriptor() -> u64 {
    fn instantiate(desc: *const c_void, key: &[usize]) -> *const c_void {
        let args = [key.first().copied().unwrap_or(0) as *const c_void];
        let md = crate::generic_class::allocate(desc as usize, args.as_ptr(), 1, 0, 0) as u64;
        crate::rt::wr32(md + 0x30, 16);
        crate::rt::wr16(md + 0x34, 7);
        md as *const c_void
    }
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| {
        let d = crate::gtype::class_descriptor(
            crate::gtype::module_descriptor("Dispatch"),
            "DispatchSpecificKey",
            1,
            &[],
            instantiate,
        );
        crate::metadata::register_host_generic_name("8Dispatch0A11SpecificKeyC", d as *const c_void);
        d
    })
}

pub extern "C" fn ma_specific_key(_request: usize, val_meta: *const c_void) -> MetadataResponse {
    if val_meta.is_null() {
        return MetadataResponse {
            value: dispatch_types().t_specific_key.meta,
            state: 0,
        };
    }
    crate::gtype::access(specific_key_descriptor(), [val_meta as usize, 0, 0])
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

extern "C" fn body_option_raw_value(f: &mut SwiftFrame) {
    f.ret1(rd64(f.self_));
}

extern "C" fn body_option_init_raw(f: &mut SwiftFrame) {
    f.write_indirect_u64(f.arg(0));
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
    // Whatever is no attribute made before is the concurrent one.
    let mut attr = if (attrs & ATTR_CONCURRENT) != 0 { 1usize as *const c_void } else { std::ptr::null() };
    let qos = qos_raw_from_ptr(f.arg(2)) as u32;
    if qos != 0 {
        attr = queues::dispatch_queue_attr_make_with_qos_class(attr, qos, rd64(f.arg(2) + 8) as i32);
    }
    if attrs & ATTR_INACTIVE != 0 {
        attr = queues::dispatch_queue_attr_make_initially_inactive(attr);
    }
    let q = dispatch_queue_create_with_target(label.as_ptr(), attr, target);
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
        extern "C" fn each(closure: *mut c_void, i: usize) {
            let [func, context] = unsafe { *(closure as *const [u64; 2]) };
            crate::swiftcc::call_swift_closure(func, context, 0, i as u64);
        }
        let closure = [f.arg(1), f.arg(2)];
        queues::dispatch_apply_f((f.arg(0) as isize).max(0) as usize, std::ptr::null_mut(), closure.as_ptr() as *mut c_void, each);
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

/// A value of any type, kept with a queue until the queue ends or has another.
#[repr(C)]
struct Kept {
    ty: *const c_void,
    value: *mut c_void,
}
extern "C" fn end_kept(kept: *mut c_void) {
    let k = unsafe { Box::from_raw(kept as *mut Kept) };
    metadata::value_destroy(k.ty, k.value as *mut u8);
    unsafe { std::alloc::dealloc(k.value as *mut u8, layout_of(k.ty)) };
}
fn layout_of(ty: *const c_void) -> std::alloc::Layout {
    let t = unsafe { &*metadata_vwt(ty) };
    let align = (t.flags & 0xff) as usize + 1;
    std::alloc::Layout::from_size_align(t.size.max(1), align).unwrap_or(std::alloc::Layout::new::<[u64; 2]>())
}

fn specific_key_value_type(key: u64, fallback_ty: u64) -> *const c_void {
    if valid_ptr(key) {
        let isa = rd64(key);
        if valid_ptr(isa) && crate::rt::descriptor_of(isa) == specific_key_descriptor() {
            let t = crate::rt::generic_arg(isa, 0);
            if valid_ptr(t) {
                return t as *const c_void;
            }
        }
    }
    if valid_ptr(fallback_ty) {
        fallback_ty as *const c_void
    } else {
        crate::stdlib::stdlib_types().t_void.meta
    }
}

/// `setSpecific(key:value:)` for a `T` (whose metadata lives on `key: DispatchSpecificKey<T>`).
extern "C" fn body_set_specific(f: &mut SwiftFrame) {
    let key = f.arg(0);
    let value = f.arg(1);
    let ty = specific_key_value_type(key, f.arg(2));
    let none = metadata::value_enum_tag_single_payload(ty, value as *const u8, 1) != 0;
    if none {
        return queues::dispatch_queue_set_specific(f.self_ as *mut c_void, key as *const c_void, std::ptr::null_mut(), std::ptr::null());
    }
    let at = unsafe { std::alloc::alloc(layout_of(ty)) };
    metadata::value_copy(ty, at, value as *const u8);
    let kept = Box::into_raw(Box::new(Kept { ty, value: at as *mut c_void }));
    queues::dispatch_queue_set_specific(f.self_ as *mut c_void, key as *const c_void, kept as *mut c_void, end_kept as *const c_void);
}

/// `static getSpecific(key:)`: the value of the queue this runs on, or none.
extern "C" fn body_get_specific(f: &mut SwiftFrame) {
    let key = f.arg(0);
    let ty = specific_key_value_type(key, f.arg(1));
    let to = f.indirect;
    let kept = queues::dispatch_get_specific(key as *const c_void) as *const Kept;
    if let Some(k) = unsafe { kept.as_ref() } {
        metadata::value_copy(ty, to as *mut u8, k.value as *const u8);
    }
    metadata::value_store_enum_tag_single_payload(ty, to as *mut u8, kept.is_null() as u32, 1);
}

/// Instance `queue.getSpecific(key:)`: the value attached to `self`, or none.
extern "C" fn body_queue_get_specific(f: &mut SwiftFrame) {
    let key = f.arg(0);
    let ty = specific_key_value_type(key, f.arg(1));
    let to = f.indirect;
    let kept = queues::dispatch_queue_get_specific(f.self_ as *mut c_void, key as *const c_void) as *const Kept;
    if let Some(k) = unsafe { kept.as_ref() } {
        metadata::value_copy(ty, to as *mut u8, k.value as *const u8);
    }
    metadata::value_store_enum_tag_single_payload(ty, to as *mut u8, kept.is_null() as u32, 1);
}

// --- DispatchWorkItem ---
// Object layout: +0 isa, +8 refcounts, +16 block, +24 flags, +32 cancelled, +40 done (AtomicU32)

const ITEM_BLOCK: u64 = 16;
const ITEM_FLAGS: u64 = 24;
const ITEM_CANCELLED: u64 = 32;
const ITEM_DONE: u64 = 40;

#[cfg(target_os = "linux")]
fn futex_wait_u32(addr: *const std::sync::atomic::AtomicU32, expected: u32) {
    const SYS_FUTEX: std::ffi::c_long = if cfg!(target_arch = "x86_64") { 202 } else { 98 };
    const FUTEX_WAIT_PRIVATE: std::ffi::c_int = 128;
    extern "C" {
        fn syscall(num: std::ffi::c_long, ...) -> std::ffi::c_long;
    }
    unsafe {
        let _ = syscall(
            SYS_FUTEX,
            addr as *const u32,
            FUTEX_WAIT_PRIVATE,
            expected,
            std::ptr::null::<c_void>(),
            std::ptr::null::<u32>(),
            0u32,
        );
    }
}

#[cfg(target_os = "linux")]
fn futex_wait_u32_timeout(addr: *const std::sync::atomic::AtomicU32, expected: u32, timeout_ns: u64) {
    const SYS_FUTEX: std::ffi::c_long = if cfg!(target_arch = "x86_64") { 202 } else { 98 };
    const FUTEX_WAIT_PRIVATE: std::ffi::c_int = 128;
    #[repr(C)]
    struct Ts {
        tv_sec: i64,
        tv_nsec: i64,
    }
    extern "C" {
        fn syscall(num: std::ffi::c_long, ...) -> std::ffi::c_long;
    }
    let ts = Ts {
        tv_sec: (timeout_ns / 1_000_000_000) as i64,
        tv_nsec: (timeout_ns % 1_000_000_000) as i64,
    };
    unsafe {
        let _ = syscall(
            SYS_FUTEX,
            addr as *const u32,
            FUTEX_WAIT_PRIVATE,
            expected,
            &ts as *const Ts,
            std::ptr::null::<u32>(),
            0u32,
        );
    }
}

#[cfg(target_os = "linux")]
fn futex_wake_all_u32(addr: *const std::sync::atomic::AtomicU32) {
    const SYS_FUTEX: std::ffi::c_long = if cfg!(target_arch = "x86_64") { 202 } else { 98 };
    const FUTEX_WAKE_PRIVATE: std::ffi::c_int = 129;
    extern "C" {
        fn syscall(num: std::ffi::c_long, ...) -> std::ffi::c_long;
    }
    unsafe {
        let _ = syscall(SYS_FUTEX, addr as *const u32, FUTEX_WAKE_PRIVATE, i32::MAX);
    }
}

fn mark_work_item_done(item: u64) {
    if valid_ptr(item) {
        let done = unsafe { &*((item + ITEM_DONE) as *const std::sync::atomic::AtomicU32) };
        done.store(1, Ordering::Release);
        futex_wake_all_u32(done);
    }
}

fn init_work_item(obj: u64, flags: u64, block: u64) -> u64 {
    if valid_ptr(obj) {
        let copied = block_copy(block as *const c_void);
        wr64(obj + ITEM_BLOCK, copied as u64);
        wr64(obj + ITEM_FLAGS, flags);
        wr64(obj + ITEM_CANCELLED, 0);
        wr64(obj + ITEM_DONE, 0);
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

extern "C" fn body_work_item_is_cancelled(f: &mut SwiftFrame) {
    let cancelled = if valid_ptr(f.self_) {
        unsafe { (*((f.self_ + ITEM_CANCELLED) as *const AtomicU64)).load(Ordering::Acquire) }
    } else {
        0
    };
    f.ret1((cancelled != 0) as u64);
}

extern "C" fn body_work_item_perform(f: &mut SwiftFrame) {
    if valid_ptr(f.self_) {
        let cancelled = unsafe { (*((f.self_ + ITEM_CANCELLED) as *const AtomicU64)).load(Ordering::Acquire) };
        if cancelled == 0 {
            invoke_objc_block(rd64(f.self_ + ITEM_BLOCK) as *mut c_void);
        }
        mark_work_item_done(f.self_);
    }
}

extern "C" fn body_work_item_wait(f: &mut SwiftFrame) {
    if !valid_ptr(f.self_) {
        return;
    }
    let done = unsafe { &*((f.self_ + ITEM_DONE) as *const std::sync::atomic::AtomicU32) };
    while done.load(Ordering::Acquire) == 0 {
        futex_wait_u32(done, 0);
    }
}

extern "C" fn body_work_item_wait_timeout(f: &mut SwiftFrame) {
    if !valid_ptr(f.self_) {
        f.ret1(0);
        return;
    }
    let deadline = rd64(f.arg(0));
    let done = unsafe { &*((f.self_ + ITEM_DONE) as *const std::sync::atomic::AtomicU32) };
    loop {
        if done.load(Ordering::Acquire) != 0 {
            f.ret1(0); // .success
            return;
        }
        if deadline == DISPATCH_TIME_FOREVER {
            futex_wait_u32(done, 0);
            continue;
        }
        let now = dispatch_time(0, 0);
        if now >= deadline {
            f.ret1(1); // .timedOut
            return;
        }
        futex_wait_u32_timeout(done, 0, deadline - now);
    }
}

extern "C" fn run_work_item(ctx: *mut c_void) {
    let item = ctx as u64;
    if valid_ptr(item) {
        let cancelled = unsafe { (*((item + ITEM_CANCELLED) as *const AtomicU64)).load(Ordering::Acquire) };
        if cancelled == 0 {
            invoke_objc_block(rd64(item + ITEM_BLOCK) as *mut c_void);
        }
        mark_work_item_done(item);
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
    if flags & ITEM_BARRIER == 0 {
        return sync::dispatch_group_notify(group, queue, block);
    }
    extern "C" fn then(raw: *mut c_void) {
        let (queue, block) = unsafe { *Box::from_raw(raw as *mut (usize, usize)) };
        submit_block(queue as *mut c_void, std::ptr::null_mut(), ITEM_BARRIER, block as *mut c_void);
        block_release(block as *mut c_void);
        sync::dispatch_release(queue as *mut c_void);
    }
    dispatch_retain(queue);
    let kept = (queue as usize, block_copy(block) as usize);
    sync::dispatch_group_notify_f(group, dispatch_get_global_queue(0, 0), Box::into_raw(Box::new(kept)) as *mut c_void, then);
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

// Both copy the block (arg2, or nil), which stays the caller's.
extern "C" fn body_source_set_event_handler(f: &mut SwiftFrame) {
    obuntu_abi_darwin::sync::dispatch_source_set_event_handler(f.self_ as *mut c_void, f.arg(2) as *mut c_void);
}
extern "C" fn body_source_set_cancel_handler(f: &mut SwiftFrame) {
    obuntu_abi_darwin::sync::dispatch_source_set_cancel_handler(f.self_ as *mut c_void, f.arg(2) as *mut c_void);
}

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

// --- DispatchQueue.SchedulerTimeType (scheduling itself is in `combine::time`) ---

extern "C" fn body_sched_time_init(f: &mut SwiftFrame) {
    f.write_indirect_u64(rd64(f.arg(0)));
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
crate::swift_entry!(obuntu_aot_dmp_normal, body_option::<0x1>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dmp_warning, body_option::<0x2>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dmp_critical, body_option::<0x4>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dmp_all, body_option::<0x7>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dopt_raw, body_option_raw_value);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dopt_init_raw, body_option_init_raw);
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
crate::swift_entry!(obuntu_aot_dq_get_spec_inst, body_queue_get_specific);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dwi_init_qos, body_work_item_init_qos);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dwi_init, body_work_item_init);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dwi_cancel, body_work_item_cancel);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dwi_is_cancelled, body_work_item_is_cancelled);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dwi_perform, body_work_item_perform);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dwi_wait, body_work_item_wait);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dwi_wait_to, body_work_item_wait_timeout);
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
crate::swift_entry!(obuntu_aot_dsrc_on_cancel, body_source_set_cancel_handler);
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
    syms.insert("_$s8Dispatch0A11SpecificKeyCMa", ma_specific_key as *const () as usize);
    syms.insert("_$s8Dispatch0A11SpecificKeyCMn", specific_key_descriptor() as usize);
    syms.insert("_$s8Dispatch0A11SpecificKeyCN", dt.t_specific_key.meta as usize);
    register_triple(syms, "_$s8Dispatch0A4DataVMa", "_$s8Dispatch0A4DataVMn", "_$s8Dispatch0A4DataVN", dt.t_data, ma_data as *const () as usize);
    register_triple(syms, "_$sSo17OS_dispatch_queueC8DispatchE10AttributesVMa", "_$sSo17OS_dispatch_queueC8DispatchE10AttributesVMn", "_$sSo17OS_dispatch_queueC8DispatchE10AttributesVN", dt.t_queue_attributes, ma_queue_attributes as *const () as usize);
    register_triple(syms, "_$sSo24OS_dispatch_queue_serialC8DispatchE10AttributesVMa", "_$sSo24OS_dispatch_queue_serialC8DispatchE10AttributesVMn", "_$sSo24OS_dispatch_queue_serialC8DispatchE10AttributesVN", dt.t_serial_attributes, ma_serial_attributes as *const () as usize);
    register_triple(syms, "_$sSo17OS_dispatch_queueC8DispatchE20AutoreleaseFrequencyOMa", "_$sSo17OS_dispatch_queueC8DispatchE20AutoreleaseFrequencyOMn", "_$sSo17OS_dispatch_queueC8DispatchE20AutoreleaseFrequencyON", dt.t_autorelease_freq, ma_autorelease_freq as *const () as usize);
    register_triple(syms, "_$sSo17OS_dispatch_queueC8DispatchE17SchedulerTimeTypeVMa", "_$sSo17OS_dispatch_queueC8DispatchE17SchedulerTimeTypeVMn", "_$sSo17OS_dispatch_queueC8DispatchE17SchedulerTimeTypeVN", dt.t_scheduler_time, ma_scheduler_time as *const () as usize);
    register_triple(syms, "_$sSo17OS_dispatch_queueC8DispatchE17SchedulerTimeTypeV6StrideVMa", "_$sSo17OS_dispatch_queueC8DispatchE17SchedulerTimeTypeV6StrideVMn", "_$sSo17OS_dispatch_queueC8DispatchE17SchedulerTimeTypeV6StrideVN", dt.t_scheduler_stride, ma_scheduler_stride as *const () as usize);
    register_triple(syms, "_$sSo17OS_dispatch_queueC8DispatchE16SchedulerOptionsVMa", "_$sSo17OS_dispatch_queueC8DispatchE16SchedulerOptionsVMn", "_$sSo17OS_dispatch_queueC8DispatchE16SchedulerOptionsVN", dt.t_scheduler_options, ma_scheduler_options as *const () as usize);
    register_triple(syms, "_$sSo18OS_dispatch_sourceC8DispatchE10TimerFlagsVMa", "_$sSo18OS_dispatch_sourceC8DispatchE10TimerFlagsVMn", "_$sSo18OS_dispatch_sourceC8DispatchE10TimerFlagsVN", dt.t_timer_flags, ma_timer_flags as *const () as usize);
    register_triple(syms, "_$sSo18OS_dispatch_sourceC8DispatchE15FileSystemEventVMa", "_$sSo18OS_dispatch_sourceC8DispatchE15FileSystemEventVMn", "_$sSo18OS_dispatch_sourceC8DispatchE15FileSystemEventVN", dt.t_fs_event, ma_fs_event as *const () as usize);
    register_triple(syms, "_$sSo18OS_dispatch_sourceC8DispatchE19MemoryPressureEventVMa", "_$sSo18OS_dispatch_sourceC8DispatchE19MemoryPressureEventVMn", "_$sSo18OS_dispatch_sourceC8DispatchE19MemoryPressureEventVN", dt.t_mem_pressure, ma_mem_pressure as *const () as usize);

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
        ("_$sSo18OS_dispatch_sourceC8DispatchE19MemoryPressureEventV6normalAEvgZ", crate::swift_entry_addr!(obuntu_aot_dmp_normal)),
        ("_$sSo18OS_dispatch_sourceC8DispatchE19MemoryPressureEventV7warningAEvgZ", crate::swift_entry_addr!(obuntu_aot_dmp_warning)),
        ("_$sSo18OS_dispatch_sourceC8DispatchE19MemoryPressureEventV8criticalAEvgZ", crate::swift_entry_addr!(obuntu_aot_dmp_critical)),
        ("_$sSo18OS_dispatch_sourceC8DispatchE19MemoryPressureEventV3allAEvgZ", crate::swift_entry_addr!(obuntu_aot_dmp_all)),
        ("_$sSo18OS_dispatch_sourceC8DispatchE19MemoryPressureEventV8rawValueSuvg", crate::swift_entry_addr!(obuntu_aot_dopt_raw)),
        ("_$sSo18OS_dispatch_sourceC8DispatchE19MemoryPressureEventV8rawValueAESu_tcfC", crate::swift_entry_addr!(obuntu_aot_dopt_init_raw)),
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
        ("_$s8Dispatch1poiyAA0A8WallTimeVAD_AA0aD8IntervalOtF", crate::swift_entry_addr!(obuntu_aot_dtime_plus_int)),
        ("_$s8Dispatch1poiyAA0A8WallTimeVAD_SdtF", crate::swift_entry_addr!(obuntu_aot_dtime_plus_dbl)),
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
        ("_$sSo17OS_dispatch_queueC8DispatchE11getSpecific3keyxSgAC0dF3KeyCyxG_tlF", crate::swift_entry_addr!(obuntu_aot_dq_get_spec_inst)),
        // DispatchWorkItem
        ("_$s8Dispatch0A8WorkItemC3qos5flags5blockAcA0A3QoSV_AA0abC5FlagsVyyXBtcfc", crate::swift_entry_addr!(obuntu_aot_dwi_init_qos)),
        ("_$s8Dispatch0A8WorkItemC5flags5blockAcA0abC5FlagsV_yyXBtcfc", crate::swift_entry_addr!(obuntu_aot_dwi_init)),
        ("_$s8Dispatch0A8WorkItemC6cancelyyFTj", crate::swift_entry_addr!(obuntu_aot_dwi_cancel)),
        ("_$s8Dispatch0A8WorkItemC11isCancelledSbvgTj", crate::swift_entry_addr!(obuntu_aot_dwi_is_cancelled)),
        ("_$s8Dispatch0A8WorkItemC7performyyFTj", crate::swift_entry_addr!(obuntu_aot_dwi_perform)),
        ("_$s8Dispatch0A8WorkItemC4waityyFTj", crate::swift_entry_addr!(obuntu_aot_dwi_wait)),
        ("_$s8Dispatch0A8WorkItemC4wait7timeoutAA0A13TimeoutResultOAA0A4TimeV_tFTj", crate::swift_entry_addr!(obuntu_aot_dwi_wait_to)),
        ("_$s8Dispatch0A8WorkItemC4wait11wallTimeoutAA0A13TimeoutResultOAA0A8WallTimeV_tFTj", crate::swift_entry_addr!(obuntu_aot_dwi_wait_to)),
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
        ("_$sSo18OS_dispatch_sourceP8DispatchE16setCancelHandler3qos5flags7handleryAC0D3QoSV_AC0D13WorkItemFlagsVyyXBSgtF", crate::swift_entry_addr!(obuntu_aot_dsrc_on_cancel)),
        ("_$sSo18OS_dispatch_sourceP8DispatchE6resumeyyF", crate::swift_entry_addr!(obuntu_aot_dsrc_resume)),
        ("_$sSo18OS_dispatch_sourceP8DispatchE7suspendyyF", crate::swift_entry_addr!(obuntu_aot_dsrc_suspend)),
        ("_$sSo18OS_dispatch_sourceP8DispatchE6cancelyyF", crate::swift_entry_addr!(obuntu_aot_dsrc_cancel)),
        ("_$sSo18OS_dispatch_sourceP8DispatchE8activateyyF", crate::swift_entry_addr!(obuntu_aot_dsrc_resume)),
        ("_$sSo24OS_dispatch_source_vnodeP8DispatchE4dataSo0a1_b1_C0CACE15FileSystemEventVvg", crate::swift_entry_addr!(obuntu_aot_dsrc_vnode_data)),
        ("_$sSo24OS_dispatch_source_timerP8DispatchE8schedule8deadline9repeating6leewayyAC0E4TimeV_AC0eJ8IntervalOAKtF", crate::swift_entry_addr!(obuntu_aot_dsrc_sched_int)),
        ("_$sSo24OS_dispatch_source_timerP8DispatchE8schedule8deadline9repeating6leewayyAC0E4TimeV_SdAC0eJ8IntervalOtF", crate::swift_entry_addr!(obuntu_aot_dsrc_sched_dbl)),
        ("_$sSo24OS_dispatch_source_timerP8DispatchE8schedule12wallDeadline9repeating6leewayyAC0E8WallTimeV_AC0eL8IntervalOAKtF", crate::swift_entry_addr!(obuntu_aot_dsrc_sched_int)),
        ("_$sSo24OS_dispatch_source_timerP8DispatchE8schedule12wallDeadline9repeating6leewayyAC0E8WallTimeV_SdAC0eL8IntervalOtF", crate::swift_entry_addr!(obuntu_aot_dsrc_sched_dbl)),
        // DispatchData
        ("_$s8Dispatch0A4DataV5emptyACvgZ", crate::swift_entry_addr!(obuntu_aot_ddata_empty)),
        ("_$s8Dispatch0A4DataV5countSivg", crate::swift_entry_addr!(obuntu_aot_ddata_count)),
        // Combine Scheduler on DispatchQueue
        ("_$sSo17OS_dispatch_queueC8DispatchE17SchedulerTimeTypeVyAeC0dF0VcfC", crate::swift_entry_addr!(obuntu_aot_dsched_time)),
    ];

    #[cfg(not(target_arch = "x86_64"))]
    let funcs: &[(&'static str, usize)] = &[];

    for &(k, v) in funcs {
        syms.insert(k, v);
    }
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_dsrc_vnode_data(f: &mut SwiftFrame) {
    let data = if f.self_ >= 0x1000 {
        sync::dispatch_source_get_data(f.self_ as *mut c_void) as u64
    } else {
        0
    };
    f.ret1(data);
}
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dsrc_vnode_data, body_dsrc_vnode_data);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn specific_key_generic_metadata_and_live_existential_parsing() {
        let int_ty = crate::stdlib::stdlib_types().t_int.meta;
        let resp = ma_specific_key(0, int_ty);
        assert!(!resp.value.is_null());
        assert_eq!(crate::rt::descriptor_of(resp.value as u64), specific_key_descriptor());
        assert_eq!(crate::rt::generic_arg(resp.value as u64, 0), int_ty as u64);

        // Verify live TargetExistentialTypeMetadata parsing for class-bound (AnyObject) vs opaque (Any)
        #[repr(C)]
        struct RawExistential {
            kind: usize,
            flags: u32,
            num_protocols: u32,
        }
        let any_obj = RawExistential { kind: metadata::KIND_EXISTENTIAL, flags: 0, num_protocols: 0 };
        let any_val = RawExistential { kind: metadata::KIND_EXISTENTIAL, flags: 0x8000_0000, num_protocols: 0 };
        let info_obj = metadata::lookup_existential_info(&any_obj as *const _ as *const c_void).unwrap();
        let info_any = metadata::lookup_existential_info(&any_val as *const _ as *const c_void).unwrap();
        assert_eq!(info_obj.class_constraint, 0);
        assert_eq!(info_any.class_constraint, 1);
    }

    #[test]
    fn work_item_wait_blocks_until_marked_done_and_times_out() {
        let mut obj = [0u64; 6];
        let ptr = obj.as_mut_ptr() as u64;
        // Wait with already-expired deadline should time out (1)
        let mut deadline = 1u64;
        let mut f = SwiftFrame::default();
        f.self_ = ptr;
        f.gpr[0] = &mut deadline as *mut u64 as u64;
        body_work_item_wait_timeout(&mut f);
        assert_eq!(f.ret[0], 1);

        // Background thread marks work item done; wait() returns immediately once signaled.
        let handle = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(20));
            mark_work_item_done(ptr);
        });
        let mut f2 = SwiftFrame::default();
        f2.self_ = ptr;
        body_work_item_wait(&mut f2);
        handle.join().unwrap();

        // Now wait(timeout:) sees done == 1 -> .success (0)
        let mut f3 = SwiftFrame::default();
        f3.self_ = ptr;
        f3.gpr[0] = &mut deadline as *mut u64 as u64;
        body_work_item_wait_timeout(&mut f3);
        assert_eq!(f3.ret[0], 0);
    }
}
