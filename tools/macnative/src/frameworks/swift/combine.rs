//! Apple `Combine` and `Observation` frameworks in Rust (Darwin Swift ABI).
//!
//! Combine:
//! - Real `AnyCancellable` (idempotent cancel, deinit auto-cancel, `store(in:)`).
//! - Real reactive publisher graph (`CurrentValueSubject`, `PassthroughSubject`,
//!   `ObservableObjectPublisher`, `@Published`, `Just`, `Empty`, `Future`,
//!   `Deferred`, `AnyPublisher`, `Publishers.*` operators, `sink`, `assign`,
//!   `eraseToAnyPublisher`, `Subscribers.Demand`, `Scheduler.schedule`).
//! Observation:
//! - Real `ObservationRegistrar` with thread-local access tracking for
//!   `withObservationTracking(_:onChange:)` and `willSet` / `withMutation`
//!   invalidation callbacks.

#![allow(non_snake_case, dead_code)]

use super::abi::{self, rd64, wr32, wr64};
use super::{arena, desc, generic, heap, interop, metadata, stdlib};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

const PUB_MAGIC: u64 = 0x434f_4d42_0000_0000; // "COMB"
const PUB_MAGIC_MASK: u64 = 0xffff_ffff_0000_0000;

static NEXT_PUB_ID: AtomicU64 = AtomicU64::new(1);

fn alloc_pub_id() -> u64 {
    PUB_MAGIC | NEXT_PUB_ID.fetch_add(1, Ordering::Relaxed)
}

fn is_pub_id(v: u64) -> bool {
    (v & PUB_MAGIC_MASK) == PUB_MAGIC && (v & 0xffff_ffff) != 0
}

fn is_valid_ptr(p: u64) -> bool {
    p >= 0x10000 && p < 0x0000_8000_0000_0000 && (p & 7) == 0
}

/// Extract the `pub_id` from a Combine `self_` pointer, supporting:
/// 1. Direct struct publisher (`*self_ == pub_id`)
/// 2. Class publisher passed indirectly to a protocol extension (`*( *self_ + 16 ) == pub_id`)
/// 3. Class publisher passed directly (`*(self_ + 16) == pub_id`)
fn extract_pub_id(self_ptr: u64) -> Option<u64> {
    if !is_valid_ptr(self_ptr) {
        return None;
    }
    let w0 = rd64(self_ptr);
    if is_pub_id(w0) {
        return Some(w0);
    }
    let w2 = rd64(self_ptr + 16);
    if is_pub_id(w2) {
        return Some(w2);
    }
    if is_valid_ptr(w0) {
        let obj_w2 = rd64(w0 + 16);
        if is_pub_id(obj_w2) {
            return Some(obj_w2);
        }
    }
    None
}

// ---------------------------------------------------------------- Combine protocols

pub fn proto_publisher() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| stdlib::make_protocol("Combine", "Publisher", 48, false, 0))
}
pub fn proto_cancellable() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| stdlib::make_protocol("Combine", "Cancellable", 48, false, 0))
}
pub fn proto_scheduler() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| stdlib::make_protocol("Combine", "Scheduler", 48, false, 0))
}
pub fn proto_observable_object() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| stdlib::make_protocol("Combine", "ObservableObject", 48, true, 0))
}
pub fn proto_subject() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| stdlib::make_protocol("Combine", "Subject", 48, true, 0))
}

/// Resolve `Publisher.Output` or `Publisher.Failure` dynamically for any
/// Combine publisher / subject / operator generic instantiation by walking its
/// generic arguments recursively.
pub fn resolve_publisher_assoc(conforming_type: u64, assoc: &str) -> u64 {
    resolve_publisher_assoc_depth(conforming_type, assoc, 0)
}

fn md_never() -> u64 {
    let f: extern "C" fn(u64) -> metadata::MetadataResponse =
        unsafe { std::mem::transmute(stdlib::resolve("_$ss5NeverOMa").unwrap()) };
    f(0).value
}

fn resolve_publisher_assoc_depth(ty: u64, assoc: &str, depth: usize) -> u64 {
    if ty == 0 || depth > 16 {
        return 0;
    }
    let td = generic::descriptor_of(ty);
    if td == 0 {
        return 0;
    }
    let name = desc::name(td);
    let short = name.rsplit('.').next().unwrap_or(&name);
    let ga = generic::generic_args_ptr(ty);
    let arg = |i: usize| -> u64 {
        if ga != 0 { rd64(ga + (i as u64) * 8) } else { 0 }
    };
    let is_out = assoc == "Output";
    let is_fail = assoc == "Failure";
    if !is_out && !is_fail {
        return 0;
    }
    match short {
        // Direct `<Output, Failure>` publishers & subjects
        "PassthroughSubject" | "CurrentValueSubject" | "AnyPublisher" | "Future" | "Empty" | "Fail" => {
            if is_out { arg(0) } else { arg(1) }
        }
        // `Published<Value>.Publisher` and `Just<Output>`
        "Just" => if is_out { arg(0) } else { md_never() },
        "Publisher" => {
            // Distinguish `NotificationCenter.Publisher`, `Published<V>.Publisher`, `Timer.TimerPublisher`, `URLSession.DataTaskPublisher`
            let full = generic::type_name(ty, true);
            if full.contains("NotificationCenter") {
                if is_out {
                    super::foundation_types::resolve("_$s10Foundation12NotificationVMa")
                        .map(|f| {
                            let ma: extern "C" fn(u64) -> metadata::MetadataResponse = unsafe { std::mem::transmute(f) };
                            ma(0).value
                        })
                        .unwrap_or(0)
                } else {
                    md_never()
                }
            } else if full.contains("Published") {
                if is_out { arg(0) } else { md_never() }
            } else if arg(0) != 0 {
                if is_out { arg(0) } else { md_never() }
            } else {
                0
            }
        }
        "ObservableObjectPublisher" => {
            if is_out { metadata::tuple_metadata(&[], 0) } else { md_never() }
        }
        "KeyValueObservingPublisher" => {
            if is_out { arg(1) } else { md_never() }
        }
        "Deferred" | "PublisherBox" => resolve_publisher_assoc_depth(arg(0), assoc, depth + 1),
        // Map-style `<Upstream, Output>`
        "Map" | "CompactMap" | "MapKeyPath" | "MapKeyPath2" | "MapKeyPath3" | "Scan" | "CollectByCount" => {
            if is_out { arg(1) } else { resolve_publisher_assoc_depth(arg(0), "Failure", depth + 1) }
        }
        // TryMap-style `<Upstream, Output>` -> Failure = any Error
        "TryMap" | "TryCompactMap" | "TryScan" => {
            if is_out { arg(1) } else { metadata::existential_metadata(false, 0, &[stdlib::proto_error()]) }
        }
        "TryFilter" | "TryRemoveDuplicates" | "TryDropWhile" | "TryPrefixWhile" | "TryFirstWhere" | "TryLastWhere" => {
            if is_out {
                resolve_publisher_assoc_depth(arg(0), "Output", depth + 1)
            } else {
                metadata::existential_metadata(false, 0, &[stdlib::proto_error()])
            }
        }
        // `<Upstream, NewFailure>`
        "MapError" | "SetFailureType" => {
            if is_out { resolve_publisher_assoc_depth(arg(0), "Output", depth + 1) } else { arg(1) }
        }
        "ReplaceError" | "AssertNoFailure" => {
            if is_out { resolve_publisher_assoc_depth(arg(0), "Output", depth + 1) } else { md_never() }
        }
        "Catch" => {
            if is_out {
                resolve_publisher_assoc_depth(arg(0), "Output", depth + 1)
            } else {
                resolve_publisher_assoc_depth(arg(1), "Failure", depth + 1)
            }
        }
        // `<NewPublisher, Upstream>`
        "FlatMap" => resolve_publisher_assoc_depth(arg(0), assoc, depth + 1),
        // `<P, Upstream>`
        "SwitchToLatest" => {
            if is_out {
                resolve_publisher_assoc_depth(arg(0), "Output", depth + 1)
            } else {
                resolve_publisher_assoc_depth(arg(1), "Failure", depth + 1)
            }
        }
        // Tuple-combining operators
        "CombineLatest" | "Zip" => {
            if is_out {
                let a = resolve_publisher_assoc_depth(arg(0), "Output", depth + 1);
                let b = resolve_publisher_assoc_depth(arg(1), "Output", depth + 1);
                if a != 0 && b != 0 { metadata::tuple_metadata(&[a, b], 0) } else { 0 }
            } else {
                resolve_publisher_assoc_depth(arg(0), "Failure", depth + 1)
            }
        }
        "CombineLatest3" | "Zip3" => {
            if is_out {
                let a = resolve_publisher_assoc_depth(arg(0), "Output", depth + 1);
                let b = resolve_publisher_assoc_depth(arg(1), "Output", depth + 1);
                let c = resolve_publisher_assoc_depth(arg(2), "Output", depth + 1);
                if a != 0 && b != 0 && c != 0 { metadata::tuple_metadata(&[a, b, c], 0) } else { 0 }
            } else {
                resolve_publisher_assoc_depth(arg(0), "Failure", depth + 1)
            }
        }
        "CombineLatest4" | "Zip4" => {
            if is_out {
                let a = resolve_publisher_assoc_depth(arg(0), "Output", depth + 1);
                let b = resolve_publisher_assoc_depth(arg(1), "Output", depth + 1);
                let c = resolve_publisher_assoc_depth(arg(2), "Output", depth + 1);
                let d = resolve_publisher_assoc_depth(arg(3), "Output", depth + 1);
                if a != 0 && b != 0 && c != 0 && d != 0 { metadata::tuple_metadata(&[a, b, c, d], 0) } else { 0 }
            } else {
                resolve_publisher_assoc_depth(arg(0), "Failure", depth + 1)
            }
        }
        "Sequence" => {
            if is_out {
                // `Elements` is typically `Array<T>` -> generic arg 0 of `Elements`.
                let elems = arg(0);
                let ega = if elems != 0 { generic::generic_args_ptr(elems) } else { 0 };
                if ega != 0 { rd64(ega) } else { 0 }
            } else {
                arg(1)
            }
        }
        "Collect" => {
            if is_out {
                let elem = resolve_publisher_assoc_depth(arg(0), "Output", depth + 1);
                if elem != 0 { stdlib::md_array(elem) } else { 0 }
            } else {
                resolve_publisher_assoc_depth(arg(0), "Failure", depth + 1)
            }
        }
        // Pass-through `<Upstream, ...>` operators
        "RemoveDuplicates" | "Filter" | "ReceiveOn" | "SubscribeOn" | "Debounce" | "Throttle"
        | "Delay" | "Timeout" | "HandleEvents" | "Drop" | "DropWhile" | "DropUntilOutput"
        | "First" | "FirstWhere" | "Last" | "LastWhere" | "Output" | "PrefixWhile"
        | "PrefixUntilOutput" | "Buffer" | "Share" | "Autoconnect" | "Multicast"
        | "Print" | "Merge" | "Merge3" | "Merge4" | "Merge5" | "Merge6" | "Merge7" | "Merge8"
        | "MergeMany" | "Concatenate" | "Retry" | "ReplaceEmpty" | "IgnoreOutput"
        | "MakeConnectable" | "Breakpoint" => {
            if name == "IgnoreOutput" && is_out {
                md_never()
            } else {
                resolve_publisher_assoc_depth(arg(0), assoc, depth + 1)
            }
        }
        _ => {
            // Fallback: user-defined Publisher or custom Combine operator.
            // 1. Check real Mach-O witness table slot for Combine.Publisher.
            let wt = super::conformance::swift_conformsToProtocol(ty, proto_publisher());
            if wt != 0 {
                let pub_base = desc::protocol_requirements_base(proto_publisher());
                let slot_off = if is_out { 8u64 } else { 16u64 };
                if rd64(wt + slot_off) != 0 {
                    let r = super::conformance::swift_getAssociatedTypeWitness(0, wt, ty, pub_base, pub_base + slot_off);
                    if r.value != 0 {
                        return r.value;
                    }
                }
            }
            // 2. Check `__swift5_assocty` associated type records on `ty`.
            let from_assocty = super::demangle::resolve_associated_type(ty, assoc);
            if from_assocty != 0 && from_assocty != metadata::any_metadata() {
                return from_assocty;
            }
            // 3. Try generic arg 0 if this is an unenumerated wrapper operator.
            if wt != 0 {
                let u = arg(0);
                if u != 0 {
                    let r = resolve_publisher_assoc_depth(u, assoc, depth + 1);
                    if r != 0 {
                        return r;
                    }
                }
            }
            0
        }
    }
}

// ---------------------------------------------------------------- AnyCancellable (real heap object)

struct CancellableInner {
    cancelled: AtomicBool,
    on_cancel: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

fn cancellables() -> &'static Mutex<HashMap<u64, Arc<CancellableInner>>> {
    static M: OnceLock<Mutex<HashMap<u64, Arc<CancellableInner>>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

extern "C" fn cancellable_destroy_body(f: &mut abi::Frame) {
    let obj = f.self_;
    cancel_cancellable(obj);
    cancellables().lock().unwrap().remove(&obj);
    heap::swift_deallocObject(obj, 32, 7);
}
crate::swift_entry!(obuntu_combine_cancellable_destroy, cancellable_destroy_body);

pub fn md_any_cancellable() -> u64 {
    static M: OnceLock<u64> = OnceLock::new();
    *M.get_or_init(|| {
        let full = arena::alloc(16 + 80, 16);
        wr64(full, crate::entry_addr!(obuntu_combine_cancellable_destroy));
        wr64(full + 8, metadata::builtins().native);
        let md = full + 16;
        wr64(md, interop::swift_object_metaclass());
        wr64(md + 8, interop::swift_object_class());
        wr64(md + 32, 2);
        wr32(md + 40, metadata::CF_USES_SWIFT_REFCOUNTING);
        wr32(md + 48, 32);
        wr64(md + 64, desc_any_cancellable());
        super::generic::register_descriptor_metadata(desc_any_cancellable(), md);
        md
    })
}

pub fn desc_any_cancellable() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| {
        let m = stdlib::module_desc("Combine");
        let d = arena::alloc(64, 8);
        wr32(d, desc::CK_CLASS | 0x40);
        arena::set_rel(d + 4, m);
        arena::set_rel(d + 8, arena::cstr("AnyCancellable"));
        super::sections::register_type_descriptor(d);
        d
    })
}

pub fn create_cancellable(on_cancel: impl FnOnce() + Send + 'static) -> u64 {
    let obj = heap::swift_allocObject(md_any_cancellable(), 32, 7);
    let inner = Arc::new(CancellableInner {
        cancelled: AtomicBool::new(false),
        on_cancel: Mutex::new(Some(Box::new(on_cancel))),
    });
    cancellables().lock().unwrap().insert(obj, inner);
    obj
}

pub fn cancel_cancellable(obj: u64) {
    if obj == 0 {
        return;
    }
    let inner = cancellables().lock().unwrap().get(&obj).cloned();
    if let Some(c) = inner {
        if !c.cancelled.swap(true, Ordering::AcqRel) {
            if let Some(f) = c.on_cancel.lock().unwrap().take() {
                f();
            }
        }
    }
}

extern "C" fn body_cancellable_init(f: &mut abi::Frame) {
    let fn_ptr = f.arg(0);
    let ctx = f.arg(1);
    if ctx != 0 {
        heap::swift_retain(ctx);
    }
    let obj = create_cancellable(move || {
        if fn_ptr != 0 {
            abi::call_self(fn_ptr, ctx, &[]);
        }
        if ctx != 0 {
            heap::swift_release(ctx);
        }
    });
    f.ret1(obj);
}
crate::swift_entry!(obuntu_combine_cancellable_init, body_cancellable_init);

extern "C" fn body_cancellable_cancel(f: &mut abi::Frame) {
    cancel_cancellable(f.self_);
}
crate::swift_entry!(obuntu_combine_cancel, body_cancellable_cancel);

fn store_cancellable_in_set(set_ptr: u64, obj: u64) {
    if set_ptr == 0 || obj == 0 {
        return;
    }
    let md = md_any_cancellable();
    let mut val = obj;
    heap::swift_retain(obj);
    stdlib::set_insert_element(set_ptr, md, 0, &mut val as *mut u64 as u64, 0);
}

extern "C" fn body_cancellable_store_set(f: &mut abi::Frame) {
    store_cancellable_in_set(f.arg(0), f.self_);
}
crate::swift_entry!(obuntu_combine_store_set, body_cancellable_store_set);

// Cancellable.store(in set: inout Set<AnyCancellable>) protocol extension
extern "C" fn body_proto_cancellable_store_set(f: &mut abi::Frame) {
    let set_ptr = f.arg(0);
    let obj = if is_valid_ptr(f.self_) { rd64(f.self_) } else { 0 };
    if obj != 0 {
        store_cancellable_in_set(set_ptr, obj);
    }
}
crate::swift_entry!(obuntu_combine_proto_store_set, body_proto_cancellable_store_set);

extern "C" fn body_cancellable_store_col(f: &mut abi::Frame) {
    let arr_ptr = f.arg(0);
    let obj = f.self_;
    if arr_ptr == 0 || obj == 0 {
        return;
    }
    let md = md_any_cancellable();
    heap::swift_retain(obj);
    let mut val = obj;
    abi::call_self(
        crate::entry_addr!(obuntu_array_append),
        arr_ptr,
        &[&mut val as *mut u64 as u64, md],
    );
}
crate::swift_entry!(obuntu_combine_store_col, body_cancellable_store_col);

pub fn any_cancellable_wt() -> u64 {
    static W: OnceLock<u64> = OnceLock::new();
    *W.get_or_init(|| {
        stdlib::make_witness_table(
            proto_cancellable(),
            desc_any_cancellable(),
            &[crate::entry_addr!(obuntu_combine_cancel)],
        )
    })
}

// ---------------------------------------------------------------- Reactive Publisher & Subject Graph

type SubId = u64;
type SubscriberFn = Arc<dyn Fn(&[u8], u64) + Send + Sync>;

struct SubjectState {
    next_id: SubId,
    finished: bool,
    output_md: u64,
    /// Owned heap buffer storing the current typed value (for CurrentValueSubject).
    current_buf: Option<u64>,
    current_size: usize,
    subs: HashMap<SubId, SubscriberFn>,
}

impl SubjectState {
    fn current_bytes(&self) -> Option<Vec<u8>> {
        let ptr = self.current_buf?;
        if ptr == 0 || self.current_size == 0 {
            return Some(Vec::new());
        }
        Some(unsafe { std::slice::from_raw_parts(ptr as *const u8, self.current_size).to_vec() })
    }

    fn set_typed_value(&mut self, src_ptr: u64) {
        let sz = if self.output_md != 0 { metadata::size_of(self.output_md) } else { 8 };
        if sz == 0 {
            self.current_size = 0;
            return;
        }
        if let Some(buf) = self.current_buf {
            if self.output_md != 0 {
                metadata::vwt_assign_with_copy(self.output_md, buf, src_ptr);
            } else {
                unsafe { std::ptr::copy_nonoverlapping(src_ptr as *const u8, buf as *mut u8, sz) };
            }
        } else {
            let buf = abi::alloc_permanent(sz.max(8), 16);
            if self.output_md != 0 {
                metadata::vwt_init_with_copy(self.output_md, buf, src_ptr);
            } else {
                unsafe { std::ptr::copy_nonoverlapping(src_ptr as *const u8, buf as *mut u8, sz) };
            }
            self.current_buf = Some(buf);
            self.current_size = sz;
        }
    }
}

#[derive(Clone)]
enum PubNode {
    Subject(Arc<Mutex<SubjectState>>),
    Just { val_buf: u64, size: usize, output_md: u64 },
    Empty { complete_immediately: bool },
    PassThrough { upstream: u64 },
    MultiUpstream { upstreams: Vec<u64> },
    CombineLatest { upstreams: Vec<u64>, transform: Option<(u64, u64, u64)> },
    Zip { upstreams: Vec<u64> },
    Transform { upstream: u64, fn_ptr: u64, ctx: u64, kind: TransformKind },
}

struct OwnedSwiftVal {
    buf: u64,
    size: usize,
    align: usize,
    md: u64,
}

impl OwnedSwiftVal {
    fn from_slice(bytes: &[u8], md: u64) -> Self {
        let md_sz = if md != 0 { metadata::size_of(md) } else { 0 };
        let size = md_sz.max(bytes.len());
        let align = if md != 0 { metadata::align_mask_of(md).max(7) } else { 7 };
        if size == 0 {
            return Self { buf: 0, size: 0, align, md };
        }
        let alloc_sz = size.max(8);
        let buf = heap::swift_slowAlloc(alloc_sz, align);
        unsafe { std::ptr::write_bytes(buf as *mut u8, 0, alloc_sz) };
        if md != 0 && md_sz > 0 && bytes.len() >= md_sz {
            metadata::vwt_init_with_copy(md, buf, bytes.as_ptr() as u64);
        } else if !bytes.is_empty() {
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), buf as *mut u8, bytes.len()) };
        }
        Self { buf, size, align, md }
    }
}

impl Drop for OwnedSwiftVal {
    fn drop(&mut self) {
        if self.buf != 0 {
            if self.md != 0 && self.size > 0 {
                metadata::vwt_destroy(self.md, self.buf);
            }
            heap::swift_slowDealloc(self.buf, self.size.max(8), self.align);
        }
    }
}

fn emit_combined_tuple(
    vals: &[OwnedSwiftVal],
    transform: Option<(u64, u64, u64)>,
    on_value: &SubscriberFn,
) {
    let dummy = [0u64; 4];
    if let Some((fn_ptr, ctx, out_md)) = transform {
        if fn_ptr != 0 && out_md != 0 {
            let out_sz = metadata::size_of(out_md);
            let align = metadata::align_mask_of(out_md).max(15);
            let alloc_sz = out_sz.max(16);
            let out_buf = heap::swift_slowAlloc(alloc_sz, align);
            unsafe { std::ptr::write_bytes(out_buf as *mut u8, 0, alloc_sz) };
            let mut call = abi::SwiftCall {
                func: fn_ptr,
                self_: ctx,
                indirect: out_buf,
                ..Default::default()
            };
            for (i, v) in vals.iter().take(6).enumerate() {
                call.gpr[i] = if v.buf != 0 { v.buf } else { dummy.as_ptr() as u64 };
            }
            abi::invoke(&mut call);
            let slice = if out_sz > 0 {
                unsafe { std::slice::from_raw_parts(out_buf as *const u8, out_sz) }
            } else {
                &[]
            };
            on_value(slice, out_md);
            if out_sz > 0 {
                metadata::vwt_destroy(out_md, out_buf);
            }
            heap::swift_slowDealloc(out_buf, alloc_sz, align);
        }
        return;
    }
    let mut mds = Vec::with_capacity(vals.len());
    let mut offsets = Vec::with_capacity(vals.len());
    let mut cur_off = 0usize;
    let mut max_align = 7usize;
    for v in vals {
        let md = if v.md != 0 { v.md } else { metadata::empty_tuple() };
        let sz = if v.md != 0 { metadata::size_of(v.md) } else { v.size };
        let am = if v.md != 0 { metadata::align_mask_of(v.md) } else { 7 };
        cur_off = (cur_off + am) & !am;
        offsets.push((cur_off, sz, v.md));
        mds.push(md);
        cur_off += sz;
        max_align = max_align.max(am);
    }
    let tuple_md = metadata::tuple_metadata(&mds, 0);
    let total_sz = cur_off;
    let alloc_sz = total_sz.max(16);
    let tuple_buf = heap::swift_slowAlloc(alloc_sz, max_align.max(15));
    unsafe { std::ptr::write_bytes(tuple_buf as *mut u8, 0, alloc_sz) };
    for (v, &(off, sz, md)) in vals.iter().zip(offsets.iter()) {
        if sz > 0 && v.buf != 0 {
            if md != 0 {
                metadata::vwt_init_with_copy(md, tuple_buf + off as u64, v.buf);
            } else {
                unsafe { std::ptr::copy_nonoverlapping(v.buf as *const u8, (tuple_buf + off as u64) as *mut u8, sz) };
            }
        }
    }
    let slice = if total_sz > 0 {
        unsafe { std::slice::from_raw_parts(tuple_buf as *const u8, total_sz) }
    } else {
        &[]
    };
    on_value(slice, tuple_md);
    for &(off, sz, md) in &offsets {
        if sz > 0 && md != 0 {
            metadata::vwt_destroy(md, tuple_buf + off as u64);
        }
    }
    heap::swift_slowDealloc(tuple_buf, alloc_sz, max_align.max(15));
}

#[derive(Clone, Copy)]
enum TransformKind {
    Map { out_md: u64 },
    CompactMap { out_md: u64 },
    MapKeyPath { kp: u64 },
    ReplaceNil { out_md: u64, default_buf: u64, default_size: usize },
    Filter,
    RemoveDuplicates,
    HandleEvents,
}

fn pub_nodes() -> &'static Mutex<HashMap<u64, PubNode>> {
    static M: OnceLock<Mutex<HashMap<u64, PubNode>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Legacy object-keyed lookup map (kept for unit tests & direct Rust callers).
fn subjects() -> &'static Mutex<HashMap<u64, Arc<Mutex<SubjectState>>>> {
    static M: OnceLock<Mutex<HashMap<u64, Arc<Mutex<SubjectState>>>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn obj_will_change_map() -> &'static Mutex<HashMap<u64, u64>> {
    static M: OnceLock<Mutex<HashMap<u64, u64>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn register_node(node: PubNode) -> u64 {
    let id = alloc_pub_id();
    pub_nodes().lock().unwrap().insert(id, node);
    id
}

fn subscribe_pub_id(pub_id: u64, on_value: SubscriberFn) -> u64 {
    let node = pub_nodes().lock().unwrap().get(&pub_id).cloned();
    match node {
        Some(PubNode::Subject(st)) => {
            let (id, init_info) = {
                let mut g = st.lock().unwrap();
                let id = g.next_id;
                g.next_id += 1;
                let init = g.current_bytes().map(|b| (b, g.output_md));
                if !g.finished {
                    g.subs.insert(id, on_value.clone());
                }
                (id, init)
            };
            if let Some((bytes, md)) = init_info {
                on_value(&bytes, md);
            }
            let st_weak = Arc::downgrade(&st);
            create_cancellable(move || {
                if let Some(s) = st_weak.upgrade() {
                    s.lock().unwrap().subs.remove(&id);
                }
            })
        }
        Some(PubNode::Just { val_buf, size, output_md }) => {
            let bytes = if val_buf != 0 && size > 0 {
                unsafe { std::slice::from_raw_parts(val_buf as *const u8, size).to_vec() }
            } else {
                Vec::new()
            };
            on_value(&bytes, output_md);
            create_cancellable(|| {})
        }
        Some(PubNode::Empty { .. }) => create_cancellable(|| {}),
        Some(PubNode::PassThrough { upstream }) => subscribe_pub_id(upstream, on_value),
        Some(PubNode::MultiUpstream { upstreams }) => {
            let mut cancels = Vec::new();
            for u in upstreams {
                cancels.push(subscribe_pub_id(u, on_value.clone()));
            }
            create_cancellable(move || {
                for c in cancels {
                    cancel_cancellable(c);
                }
            })
        }
        Some(PubNode::CombineLatest { upstreams, transform }) => {
            let n = upstreams.len();
            if n == 0 {
                return create_cancellable(|| {});
            }
            let slots: Arc<Mutex<Vec<Option<OwnedSwiftVal>>>> =
                Arc::new(Mutex::new((0..n).map(|_| None).collect()));
            let mut cancels = Vec::with_capacity(n);
            for (idx, u) in upstreams.into_iter().enumerate() {
                let slots_c = slots.clone();
                let on_val_c = on_value.clone();
                cancels.push(subscribe_pub_id(
                    u,
                    Arc::new(move |bytes, md| {
                        let ready_vals: Option<Vec<OwnedSwiftVal>> = {
                            let mut g = slots_c.lock().unwrap();
                            g[idx] = Some(OwnedSwiftVal::from_slice(bytes, md));
                            if g.iter().all(|s| s.is_some()) {
                                Some(
                                    g.iter()
                                        .map(|s| {
                                            let v = s.as_ref().unwrap();
                                            let sl = if v.buf != 0 && v.size > 0 {
                                                unsafe { std::slice::from_raw_parts(v.buf as *const u8, v.size) }
                                            } else {
                                                &[]
                                            };
                                            OwnedSwiftVal::from_slice(sl, v.md)
                                        })
                                        .collect(),
                                )
                            } else {
                                None
                            }
                        };
                        if let Some(vals) = ready_vals {
                            emit_combined_tuple(&vals, transform, &on_val_c);
                        }
                    }),
                ));
            }
            create_cancellable(move || {
                for c in cancels {
                    cancel_cancellable(c);
                }
            })
        }
        Some(PubNode::Zip { upstreams }) => {
            let n = upstreams.len();
            if n == 0 {
                return create_cancellable(|| {});
            }
            let queues: Arc<Mutex<Vec<std::collections::VecDeque<OwnedSwiftVal>>>> =
                Arc::new(Mutex::new((0..n).map(|_| std::collections::VecDeque::new()).collect()));
            let mut cancels = Vec::with_capacity(n);
            for (idx, u) in upstreams.into_iter().enumerate() {
                let queues_c = queues.clone();
                let on_val_c = on_value.clone();
                cancels.push(subscribe_pub_id(
                    u,
                    Arc::new(move |bytes, md| {
                        let ready_vals: Option<Vec<OwnedSwiftVal>> = {
                            let mut g = queues_c.lock().unwrap();
                            g[idx].push_back(OwnedSwiftVal::from_slice(bytes, md));
                            if g.iter().all(|q| !q.is_empty()) {
                                Some(g.iter_mut().map(|q| q.pop_front().unwrap()).collect())
                            } else {
                                None
                            }
                        };
                        if let Some(vals) = ready_vals {
                            emit_combined_tuple(&vals, None, &on_val_c);
                        }
                    }),
                ));
            }
            create_cancellable(move || {
                for c in cancels {
                    cancel_cancellable(c);
                }
            })
        }
        Some(PubNode::Transform { upstream, fn_ptr, ctx, kind }) => {
            let last_bytes: Arc<Mutex<Option<Vec<u8>>>> = Arc::new(Mutex::new(None));
            let wrapped: SubscriberFn = Arc::new(move |bytes, md| match kind {
                TransformKind::RemoveDuplicates => {
                    let mut prev = last_bytes.lock().unwrap();
                    if prev.as_deref() == Some(bytes) {
                        return;
                    }
                    *prev = Some(bytes.to_vec());
                    drop(prev);
                    on_value(bytes, md);
                }
                TransformKind::Filter => {
                    if fn_ptr != 0 {
                        let keep = abi::call_self(fn_ptr, ctx, &[bytes.as_ptr() as u64]).0 & 1 != 0;
                        if !keep {
                            return;
                        }
                    }
                    on_value(bytes, md);
                }
                TransformKind::HandleEvents => {
                    if fn_ptr != 0 {
                        abi::call_self(fn_ptr, ctx, &[bytes.as_ptr() as u64]);
                    }
                    on_value(bytes, md);
                }
                TransformKind::Map { out_md } => {
                    if fn_ptr != 0 && out_md != 0 {
                        let dummy = [0u64; 4];
                        let in_ptr = if bytes.is_empty() { dummy.as_ptr() as u64 } else { bytes.as_ptr() as u64 };
                        let out_sz = metadata::size_of(out_md);
                        let align = metadata::align_mask_of(out_md).max(15);
                        let alloc_sz = out_sz.max(16);
                        let out_buf = heap::swift_slowAlloc(alloc_sz, align);
                        unsafe { std::ptr::write_bytes(out_buf as *mut u8, 0, alloc_sz) };
                        let mut call = abi::SwiftCall {
                            func: fn_ptr,
                            self_: ctx,
                            indirect: out_buf,
                            ..Default::default()
                        };
                        call.gpr[0] = in_ptr;
                        abi::invoke(&mut call);
                        let slice = if out_sz > 0 {
                            unsafe { std::slice::from_raw_parts(out_buf as *const u8, out_sz) }
                        } else {
                            &[]
                        };
                        on_value(slice, out_md);
                        if out_sz > 0 {
                            metadata::vwt_destroy(out_md, out_buf);
                        }
                        heap::swift_slowDealloc(out_buf, alloc_sz, align);
                    }
                }
                TransformKind::CompactMap { out_md } => {
                    if fn_ptr != 0 && out_md != 0 {
                        let dummy = [0u64; 4];
                        let in_ptr = if bytes.is_empty() { dummy.as_ptr() as u64 } else { bytes.as_ptr() as u64 };
                        let out_sz = metadata::size_of(out_md);
                        let align = metadata::align_mask_of(out_md).max(15);
                        let alloc_sz = (out_sz + 16).max(32);
                        let out_buf = heap::swift_slowAlloc(alloc_sz, align);
                        unsafe { std::ptr::write_bytes(out_buf as *mut u8, 0, alloc_sz) };
                        let mut call = abi::SwiftCall {
                            func: fn_ptr,
                            self_: ctx,
                            indirect: out_buf,
                            ..Default::default()
                        };
                        call.gpr[0] = in_ptr;
                        abi::invoke(&mut call);
                        let tag = metadata::vwt_get_tag_sp(out_md, out_buf, 1);
                        if tag == 0 {
                            let slice = if out_sz > 0 {
                                unsafe { std::slice::from_raw_parts(out_buf as *const u8, out_sz) }
                            } else {
                                &[]
                            };
                            on_value(slice, out_md);
                            if out_sz > 0 {
                                metadata::vwt_destroy(out_md, out_buf);
                            }
                        }
                        heap::swift_slowDealloc(out_buf, alloc_sz, align);
                    }
                }
                TransformKind::MapKeyPath { kp } => {
                    if kp != 0 {
                        let out_md = super::keypath::value_metadata(kp);
                        if out_md != 0 {
                            let dummy = [0u64; 4];
                            let in_ptr = if bytes.is_empty() { dummy.as_ptr() as u64 } else { bytes.as_ptr() as u64 };
                            let out_sz = metadata::size_of(out_md);
                            let align = metadata::align_mask_of(out_md).max(15);
                            let alloc_sz = out_sz.max(16);
                            let out_buf = heap::swift_slowAlloc(alloc_sz, align);
                            unsafe { std::ptr::write_bytes(out_buf as *mut u8, 0, alloc_sz) };
                            super::keypath::get(out_buf, in_ptr, kp);
                            let slice = if out_sz > 0 {
                                unsafe { std::slice::from_raw_parts(out_buf as *const u8, out_sz) }
                            } else {
                                &[]
                            };
                            on_value(slice, out_md);
                            if out_sz > 0 {
                                metadata::vwt_destroy(out_md, out_buf);
                            }
                            heap::swift_slowDealloc(out_buf, alloc_sz, align);
                        }
                    }
                }
                TransformKind::ReplaceNil { out_md, default_buf, default_size } => {
                    if out_md != 0 {
                        let out_sz = metadata::size_of(out_md);
                        let is_some = !bytes.is_empty() && metadata::vwt_get_tag_sp(out_md, bytes.as_ptr() as u64, 1) == 0;
                        if is_some {
                            on_value(&bytes[..out_sz.min(bytes.len())], out_md);
                        } else if default_buf != 0 {
                            let slice = if default_size > 0 {
                                unsafe { std::slice::from_raw_parts(default_buf as *const u8, default_size) }
                            } else {
                                &[]
                            };
                            on_value(slice, out_md);
                        }
                    }
                }
            });
            subscribe_pub_id(upstream, wrapped)
        }
        None => create_cancellable(|| {}),
    }
}

// ---------------------------------------------------------------- NotificationCenter.Publisher

#[repr(C)]
struct BlockDescriptor {
    reserved: u64,
    size: u64,
}
static NC_BLOCK_DESC: BlockDescriptor = BlockDescriptor { reserved: 0, size: 40 };

/// Observer block invoked by `NSNotificationCenter` for a `NotificationCenter.Publisher`
/// (`void (^)(NSNotification *)`); the block captures the publisher's node id at +32.
extern "C" fn nc_publisher_block_invoke(block: u64, note: u64) {
    let pub_id = rd64(block + 32);
    let node = pub_nodes().lock().unwrap().get(&pub_id).cloned();
    let Some(PubNode::Subject(st)) = node else { return };
    let (subs, md): (Vec<SubscriberFn>, u64) = {
        let g = st.lock().unwrap();
        if g.finished {
            return;
        }
        (g.subs.values().cloned().collect(), g.output_md)
    };
    if subs.is_empty() || note == 0 {
        return;
    }
    // `Notification` value = the retained `NSNotification`; subscribers borrow it.
    let size = if md != 0 { metadata::size_of(md).max(8) } else { 8 };
    let mut bytes = vec![0u8; size];
    bytes[..8].copy_from_slice(&interop::objc_retain(note).to_le_bytes());
    for s in subs {
        s(&bytes, md);
    }
    interop::objc_release(note);
}

/// Live `NSNotificationCenter` registrations of `NotificationCenter.Publisher` nodes.
fn nc_observers() -> &'static Mutex<HashMap<u64, (u64, u64)>> {
    static M: OnceLock<Mutex<HashMap<u64, (u64, u64)>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

// NotificationCenter.publisher(for name: Notification.Name, object: AnyObject? = nil) -> NotificationCenter.Publisher
// x8 &result (resilient struct), x0 name (NSString), x1 object (AnyObject?), x20 self (NSNotificationCenter)
extern "C" fn body_nc_publisher(f: &mut abi::Frame) {
    let (name, object, center) = (f.arg(0), f.arg(1), f.self_);
    let st = Arc::new(Mutex::new(SubjectState {
        next_id: 1,
        finished: false,
        output_md: super::foundation_types::md_notification(),
        current_buf: None,
        current_size: 0,
        subs: HashMap::new(),
    }));
    let pub_id = register_node(PubNode::Subject(st));
    if center != 0 {
        let block = arena::alloc(40, 16);
        let isa = crate::frameworks::objc::resolve("__NSConcreteGlobalBlock").unwrap_or(0);
        wr64(block, isa);
        wr32(block + 8, 1 << 28); // BLOCK_IS_GLOBAL: lives as long as the registration
        wr32(block + 12, 0);
        wr64(block + 16, nc_publisher_block_invoke as *const () as u64);
        wr64(block + 24, &NC_BLOCK_DESC as *const BlockDescriptor as u64);
        wr64(block + 32, pub_id);
        let token = unsafe {
            crate::frameworks::objc::msg_send(center, "addObserverForName:object:queue:usingBlock:", &[name, object, 0, block])
        };
        nc_observers().lock().unwrap().insert(pub_id, (interop::objc_retain(center), interop::objc_retain(token)));
    }
    if f.indirect != 0 {
        // Publisher { pub_id, center, name, object } (the value witnesses copy it bitwise).
        wr64(f.indirect, pub_id);
        wr64(f.indirect + 8, if center != 0 { interop::objc_retain(center) } else { 0 });
        wr64(f.indirect + 16, if name != 0 { interop::objc_retain(name) } else { 0 });
        wr64(f.indirect + 24, if object != 0 { interop::objc_retain(object) } else { 0 });
    }
}
crate::swift_entry!(obuntu_combine_nc_publisher, body_nc_publisher);

// ---------------------------------------------------------------- Subject heap class & Rust API

extern "C" fn subject_destroy_body(f: &mut abi::Frame) {
    let obj = f.self_;
    subjects().lock().unwrap().remove(&obj);
    heap::swift_deallocObject(obj, 48, 7);
}
crate::swift_entry!(obuntu_combine_subject_destroy, subject_destroy_body);

pub fn md_subject_class() -> u64 {
    static M: OnceLock<u64> = OnceLock::new();
    *M.get_or_init(|| {
        let full = arena::alloc(16 + 80, 16);
        wr64(full, crate::entry_addr!(obuntu_combine_subject_destroy));
        wr64(full + 8, metadata::builtins().native);
        let md = full + 16;
        wr64(md, interop::swift_object_metaclass());
        wr64(md + 8, interop::swift_object_class());
        wr64(md + 32, 2);
        wr32(md + 40, metadata::CF_USES_SWIFT_REFCOUNTING);
        wr32(md + 48, 48);
        md
    })
}

fn alloc_subject_obj(cls_md: u64, output_md: u64, initial_ptr: Option<u64>, initial_bytes: Option<&[u8]>) -> u64 {
    let md = if cls_md != 0 && metadata::is_class_kind(cls_md) { cls_md } else { md_subject_class() };
    let obj = heap::swift_allocObject(md, 48, 7);
    let mut state = SubjectState {
        next_id: 1,
        finished: false,
        output_md,
        current_buf: None,
        current_size: 0,
        subs: HashMap::new(),
    };
    if let Some(p) = initial_ptr {
        state.set_typed_value(p);
    } else if let Some(b) = initial_bytes {
        let sz = b.len();
        let buf = abi::alloc_permanent(sz.max(8), 8);
        if sz > 0 {
            unsafe { std::ptr::copy_nonoverlapping(b.as_ptr(), buf as *mut u8, sz) };
        }
        state.current_buf = Some(buf);
        state.current_size = sz;
    }
    let st = Arc::new(Mutex::new(state));
    let pub_id = register_node(PubNode::Subject(st.clone()));
    wr64(obj + 16, pub_id);
    wr64(obj + 24, output_md);
    subjects().lock().unwrap().insert(obj, st);
    obj
}

pub fn create_passthrough_subject() -> u64 {
    alloc_subject_obj(md_subject_class(), 0, None, None)
}

pub fn create_current_value_subject(initial: &[u8]) -> u64 {
    alloc_subject_obj(md_subject_class(), 0, None, Some(initial))
}

pub fn subject_send(obj: u64, value: &[u8]) {
    let st = subjects().lock().unwrap().get(&obj).cloned();
    let Some(st) = st else { return };
    let (subs_snap, md) = {
        let mut g = st.lock().unwrap();
        if g.finished {
            return;
        }
        if g.current_buf.is_some() {
            let sz = value.len();
            let buf = abi::alloc_permanent(sz.max(8), 8);
            if sz > 0 {
                unsafe { std::ptr::copy_nonoverlapping(value.as_ptr(), buf as *mut u8, sz) };
            }
            g.current_buf = Some(buf);
            g.current_size = sz;
        }
        (g.subs.values().cloned().collect::<Vec<_>>(), g.output_md)
    };
    for f in subs_snap {
        f(value, md);
    }
}

pub fn subject_subscribe(obj: u64, on_value: impl Fn(&[u8]) + Send + Sync + 'static) -> u64 {
    let pub_id = if is_valid_ptr(obj) { rd64(obj + 16) } else { 0 };
    if is_pub_id(pub_id) {
        return subscribe_pub_id(pub_id, Arc::new(move |b, _| on_value(b)));
    }
    create_cancellable(|| {})
}

pub fn subject_current_value(obj: u64) -> Option<Vec<u8>> {
    subjects()
        .lock()
        .unwrap()
        .get(&obj)
        .and_then(|s| s.lock().unwrap().current_bytes())
}

// ---------------------------------------------------------------- Subject & ObservableObject Swift entry points

// CurrentValueSubject.init(_ value: Output) (`cfC` allocating init)
extern "C" fn body_cvs_alloc_init(f: &mut abi::Frame) {
    let val_ptr = f.arg(0);
    let cls_md = f.self_;
    let out_md = if is_valid_ptr(cls_md) { rd64(generic::generic_args_ptr(cls_md)) } else { 0 };
    let obj = alloc_subject_obj(cls_md, out_md, Some(val_ptr), None);
    f.ret1(obj);
}
crate::swift_entry!(obuntu_combine_cvs_alloc_init, body_cvs_alloc_init);

// CurrentValueSubject.init(_ value: Output) (`cfc` initializing init)
extern "C" fn body_cvs_init(f: &mut abi::Frame) {
    let val_ptr = f.arg(0);
    let obj = f.self_;
    let cls_md = if is_valid_ptr(obj) { rd64(obj) } else { 0 };
    let out_md = if is_valid_ptr(cls_md) { rd64(generic::generic_args_ptr(cls_md)) } else { 0 };
    let mut state = SubjectState {
        next_id: 1,
        finished: false,
        output_md: out_md,
        current_buf: None,
        current_size: 0,
        subs: HashMap::new(),
    };
    if val_ptr != 0 {
        state.set_typed_value(val_ptr);
    }
    let st = Arc::new(Mutex::new(state));
    let pub_id = register_node(PubNode::Subject(st.clone()));
    if is_valid_ptr(obj) {
        wr64(obj + 16, pub_id);
        wr64(obj + 24, out_md);
    }
    subjects().lock().unwrap().insert(obj, st);
    f.ret1(obj);
}
crate::swift_entry!(obuntu_combine_cvs_init, body_cvs_init);

// CurrentValueSubject.value getter
extern "C" fn body_cvs_value_get(f: &mut abi::Frame) {
    let obj = f.self_;
    let out = f.indirect;
    let st = subjects().lock().unwrap().get(&obj).cloned();
    if let Some(st) = st {
        let g = st.lock().unwrap();
        if let Some(buf) = g.current_buf {
            if out != 0 {
                if g.output_md != 0 {
                    metadata::vwt_init_with_copy(g.output_md, out, buf);
                } else if g.current_size > 0 {
                    unsafe { std::ptr::copy_nonoverlapping(buf as *const u8, out as *mut u8, g.current_size) };
                }
            }
        }
    }
}
crate::swift_entry!(obuntu_combine_cvs_value_get, body_cvs_value_get);

fn cvs_update_and_notify(obj: u64, val_ptr: u64) {
    let st = subjects().lock().unwrap().get(&obj).cloned();
    let Some(st) = st else { return };
    let (subs_snap, bytes, md) = {
        let mut g = st.lock().unwrap();
        if g.finished {
            return;
        }
        if val_ptr != 0 {
            g.set_typed_value(val_ptr);
        }
        let b = g.current_bytes().unwrap_or_default();
        (g.subs.values().cloned().collect::<Vec<_>>(), b, g.output_md)
    };
    for sub in subs_snap {
        sub(&bytes, md);
    }
}

// CurrentValueSubject.value setter & send(_:)
extern "C" fn body_cvs_send(f: &mut abi::Frame) {
    cvs_update_and_notify(f.self_, f.arg(0));
}
crate::swift_entry!(obuntu_combine_cvs_send, body_cvs_send);

// CurrentValueSubject.value `_modify` coroutine resume
extern "C" fn body_cvs_modify_resume(f: &mut abi::Frame) {
    let buf = f.arg(0);
    if is_valid_ptr(buf) {
        let obj = rd64(buf);
        let st = subjects().lock().unwrap().get(&obj).cloned();
        if let Some(st) = st {
            let (subs_snap, bytes, md) = {
                let g = st.lock().unwrap();
                (g.subs.values().cloned().collect::<Vec<_>>(), g.current_bytes().unwrap_or_default(), g.output_md)
            };
            for sub in subs_snap {
                sub(&bytes, md);
            }
        }
    }
}
crate::swift_entry!(obuntu_combine_cvs_modify_resume, body_cvs_modify_resume);

// CurrentValueSubject.value `_modify` coroutine start
extern "C" fn body_cvs_value_modify(f: &mut abi::Frame) {
    let coro_buf = f.arg(0);
    let obj = f.self_;
    let val_ptr = if let Some(st) = subjects().lock().unwrap().get(&obj).cloned() {
        let mut g = st.lock().unwrap();
        if g.current_buf.is_none() {
            let sz = if g.output_md != 0 { metadata::size_of(g.output_md).max(8) } else { 8 };
            g.current_buf = Some(abi::alloc_permanent(sz, 8));
            g.current_size = sz;
        }
        g.current_buf.unwrap()
    } else {
        abi::alloc_permanent(64, 8)
    };
    if is_valid_ptr(coro_buf) {
        wr64(coro_buf, obj);
    }
    f.ret2(crate::entry_addr!(obuntu_combine_cvs_modify_resume), val_ptr);
}
crate::swift_entry!(obuntu_combine_cvs_value_modify, body_cvs_value_modify);

// PassthroughSubject.init() (`cfC` / `cfc`)
extern "C" fn body_pts_alloc_init(f: &mut abi::Frame) {
    let cls_md = f.self_;
    let out_md = if is_valid_ptr(cls_md) { rd64(generic::generic_args_ptr(cls_md)) } else { 0 };
    let obj = alloc_subject_obj(cls_md, out_md, None, None);
    f.ret1(obj);
}
crate::swift_entry!(obuntu_combine_pts_alloc_init, body_pts_alloc_init);

extern "C" fn body_pts_init(f: &mut abi::Frame) {
    let obj = f.self_;
    let cls_md = if is_valid_ptr(obj) { rd64(obj) } else { 0 };
    let out_md = if is_valid_ptr(cls_md) { rd64(generic::generic_args_ptr(cls_md)) } else { 0 };
    let st = Arc::new(Mutex::new(SubjectState {
        next_id: 1,
        finished: false,
        output_md: out_md,
        current_buf: None,
        current_size: 0,
        subs: HashMap::new(),
    }));
    let pub_id = register_node(PubNode::Subject(st.clone()));
    if is_valid_ptr(obj) {
        wr64(obj + 16, pub_id);
        wr64(obj + 24, out_md);
    }
    subjects().lock().unwrap().insert(obj, st);
    f.ret1(obj);
}
crate::swift_entry!(obuntu_combine_pts_init, body_pts_init);

// PassthroughSubject.send(_ input:) / Subject.send(_:) / Subject.send() / ObservableObjectPublisher.send()
extern "C" fn body_pts_send(f: &mut abi::Frame) {
    let obj = f.self_;
    let val_ptr = f.arg(0);
    let real_obj = if subjects().lock().unwrap().contains_key(&obj) {
        obj
    } else if is_valid_ptr(obj) && subjects().lock().unwrap().contains_key(&rd64(obj)) {
        rd64(obj)
    } else {
        return;
    };
    let st = subjects().lock().unwrap().get(&real_obj).cloned();
    let Some(st) = st else { return };
    let (subs_snap, md) = {
        let g = st.lock().unwrap();
        if g.finished {
            return;
        }
        (g.subs.values().cloned().collect::<Vec<_>>(), g.output_md)
    };
    let sz = if md != 0 { metadata::size_of(md) } else { 0 };
    let bytes = if val_ptr != 0 && sz > 0 {
        unsafe { std::slice::from_raw_parts(val_ptr as *const u8, sz.min(4096)).to_vec() }
    } else {
        Vec::new()
    };
    for sub in subs_snap {
        sub(&bytes, md);
    }
}
crate::swift_entry!(obuntu_combine_pts_send, body_pts_send);

extern "C" fn body_subject_send_void(f: &mut abi::Frame) {
    let obj = f.self_;
    let real_obj = if subjects().lock().unwrap().contains_key(&obj) {
        obj
    } else if is_valid_ptr(obj) && subjects().lock().unwrap().contains_key(&rd64(obj)) {
        rd64(obj)
    } else {
        return;
    };
    let st = subjects().lock().unwrap().get(&real_obj).cloned();
    let Some(st) = st else { return };
    let subs_snap = {
        let g = st.lock().unwrap();
        if g.finished {
            return;
        }
        g.subs.values().cloned().collect::<Vec<_>>()
    };
    for sub in subs_snap {
        sub(&[], 0);
    }
}
crate::swift_entry!(obuntu_combine_subject_send_void, body_subject_send_void);

extern "C" fn body_subject_send_completion(f: &mut abi::Frame) {
    let obj = f.self_;
    if let Some(st) = subjects().lock().unwrap().get(&obj).cloned() {
        let mut g = st.lock().unwrap();
        g.finished = true;
        g.subs.clear();
    }
}
crate::swift_entry!(obuntu_combine_subject_send_completion, body_subject_send_completion);

// ObservableObject.objectWillChange -> ObservableObjectPublisher
extern "C" fn body_observable_object_will_change(f: &mut abi::Frame) {
    let inst = if is_valid_ptr(f.self_) { rd64(f.self_) } else { f.self_ };
    let mut map = obj_will_change_map().lock().unwrap();
    let pub_obj = *map.entry(inst).or_insert_with(|| alloc_subject_obj(md_subject_class(), 0, None, None));
    heap::swift_retain(pub_obj);
    f.ret1(pub_obj);
}
crate::swift_entry!(obuntu_combine_obj_will_change, body_observable_object_will_change);

// ---------------------------------------------------------------- Value Publishers (Just, Empty, Future, Deferred, AnyPublisher, Sequence)

extern "C" fn body_just_init(f: &mut abi::Frame) {
    let val_ptr = f.arg(0);
    let out_md = f.arg(1);
    let sz = if out_md != 0 { metadata::size_of(out_md) } else { 8 };
    let buf = if sz > 0 && val_ptr != 0 {
        let b = abi::alloc_permanent(sz, 16);
        if out_md != 0 {
            metadata::vwt_init_with_copy(out_md, b, val_ptr);
        } else {
            unsafe { std::ptr::copy_nonoverlapping(val_ptr as *const u8, b as *mut u8, sz) };
        }
        b
    } else {
        0
    };
    let pub_id = register_node(PubNode::Just { val_buf: buf, size: sz, output_md: out_md });
    if f.indirect != 0 {
        wr64(f.indirect, pub_id);
        wr64(f.indirect + 8, out_md);
    }
    f.ret1(pub_id);
}
crate::swift_entry!(obuntu_combine_just_init, body_just_init);

extern "C" fn body_empty_init(f: &mut abi::Frame) {
    let complete = f.arg(0) & 1 != 0;
    let pub_id = register_node(PubNode::Empty { complete_immediately: complete });
    // `Combine.Empty` is `@frozen` (1-byte Bool); always returned directly in x0/rax, never via x8.
    f.ret1(pub_id);
}
crate::swift_entry!(obuntu_combine_empty_init, body_empty_init);

extern "C" fn body_future_init(f: &mut abi::Frame) {
    let cls_md = f.self_;
    let out_md = if is_valid_ptr(cls_md) { rd64(generic::generic_args_ptr(cls_md)) } else { 0 };
    let obj = alloc_subject_obj(cls_md, out_md, None, None);
    f.ret1(obj);
}
crate::swift_entry!(obuntu_combine_future_init, body_future_init);

extern "C" fn body_erase_to_any_publisher(f: &mut abi::Frame) {
    let upstream = extract_pub_id(f.self_)
        .or_else(|| extract_pub_id(f.arg(0)))
        .unwrap_or_else(|| register_node(PubNode::Empty { complete_immediately: false }));
    let pub_id = register_node(PubNode::PassThrough { upstream });
    // `Combine.AnyPublisher` is `@frozen` (single 8-byte `PublisherBoxBase` reference):
    // always returned directly in x0/rax, never via indirect x8 (which holds caller scratch).
    f.ret1(pub_id);
}
crate::swift_entry!(obuntu_combine_erase_to_any_pub, body_erase_to_any_publisher);

extern "C" fn body_passthrough_pub_struct(f: &mut abi::Frame) {
    let upstream = extract_pub_id(f.self_)
        .or_else(|| extract_pub_id(f.arg(0)))
        .unwrap_or_else(|| register_node(PubNode::Empty { complete_immediately: false }));
    let pub_id = register_node(PubNode::PassThrough { upstream });
    if f.indirect != 0 {
        wr64(f.indirect, pub_id);
    }
    f.ret1(pub_id);
}
crate::swift_entry!(obuntu_combine_passthrough_struct, body_passthrough_pub_struct);

extern "C" fn body_async_pub_make_iter(f: &mut abi::Frame) {
    let pub_id = extract_pub_id(f.self_)
        .or_else(|| extract_pub_id(f.arg(0)))
        .unwrap_or(0);
    let mut p_md = (0..4)
        .map(|i| f.arg(i))
        .find(|&a| a >= 0x10000 && a < 0x0000_8000_0000_0000 && (a & 7) == 0)
        .unwrap_or(0);
    if p_md != 0 {
        let td = generic::descriptor_of(p_md);
        if td == desc_async_publisher() || td == desc_async_throwing_publisher() {
            let ga = generic::generic_args_ptr(p_md);
            if ga != 0 {
                p_md = rd64(ga);
            }
        }
    }
    let elem_md = if p_md != 0 {
        let m = resolve_publisher_assoc(p_md, "Output");
        if m != 0 { m } else { metadata::empty_tuple() }
    } else {
        metadata::empty_tuple()
    };
    let stream_obj = super::concurrency::async_stream_create(elem_md);
    if pub_id != 0 {
        super::heap::swift_retain(stream_obj);
        let _c = subscribe_pub_id(
            pub_id,
            Arc::new(move |bytes, _md| {
                super::concurrency::async_stream_push_bytes(stream_obj, bytes);
            }),
        );
    }
    if f.indirect >= 0x10000 && f.indirect < 0x0000_8000_0000_0000 {
        wr64(f.indirect, stream_obj);
    }
    f.ret1(stream_obj);
}
crate::swift_entry!(obuntu_combine_async_pub_make_iter, body_async_pub_make_iter);

fn desc_async_publisher() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("Combine", "AsyncPublisher", false, 1, metadata::builtins().i64, 0))
}
fn desc_async_publisher_iter() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("Combine", "AsyncPublisher.Iterator", false, 1, metadata::builtins().native, 0))
}
fn desc_async_throwing_publisher() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("Combine", "AsyncThrowingPublisher", false, 1, metadata::builtins().i64, 0))
}
fn desc_async_throwing_publisher_iter() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("Combine", "AsyncThrowingPublisher.Iterator", false, 1, metadata::builtins().native, 0))
}
extern "C" fn ma_async_pub<const THROWING: bool>(req: u64, p: u64) -> metadata::MetadataResponse {
    let a = [p];
    let d = if THROWING { desc_async_throwing_publisher() } else { desc_async_publisher() };
    generic::swift_getGenericMetadata(req, a.as_ptr() as u64, d)
}
extern "C" fn ma_async_pub_iter<const THROWING: bool>(req: u64, p: u64) -> metadata::MetadataResponse {
    let a = [p];
    let d = if THROWING { desc_async_throwing_publisher_iter() } else { desc_async_publisher_iter() };
    generic::swift_getGenericMetadata(req, a.as_ptr() as u64, d)
}
extern "C" fn instantiate_async_pub_sci_wt<const THROWING: bool>(wt: u64, ty: u64, _inst_args: u64) {
    let ga = generic::generic_args_ptr(ty);
    let p_md = if ga != 0 { rd64(ga) } else { 0 };
    let out = if p_md != 0 { resolve_publisher_assoc(p_md, "Output") } else { 0 };
    let elem_md = if out != 0 { out } else { metadata::empty_tuple() };
    let fail = if THROWING && p_md != 0 { resolve_publisher_assoc(p_md, "Failure") } else { 0 };
    let fail_md = if fail != 0 { fail } else { stdlib::md_never() };
    let iter_md = ma_async_pub_iter::<THROWING>(0, p_md).value;
    let iter_cd = if THROWING { cd_async_throwing_pub_iter_sci() } else { cd_async_pub_iter_sci() };
    let iter_wt = super::conformance::swift_getWitnessTable(iter_cd, iter_md, 0);
    wr64(wt + 8 * 1, elem_md);
    wr64(wt + 8 * 2, fail_md);
    wr64(wt + 8 * 3, iter_md);
    wr64(wt + 8 * 4, iter_wt);
    wr64(wt + 8 * 5, crate::entry_addr!(obuntu_combine_async_pub_make_iter));
}
extern "C" fn instantiate_async_pub_iter_sci_wt<const THROWING: bool>(wt: u64, ty: u64, _inst_args: u64) {
    let ga = generic::generic_args_ptr(ty);
    let p_md = if ga != 0 { rd64(ga) } else { 0 };
    let out = if p_md != 0 { resolve_publisher_assoc(p_md, "Output") } else { 0 };
    let elem_md = if out != 0 { out } else { metadata::empty_tuple() };
    let fail = if THROWING && p_md != 0 { resolve_publisher_assoc(p_md, "Failure") } else { 0 };
    let fail_md = if fail != 0 { fail } else { stdlib::md_never() };
    wr64(wt + 8 * 1, elem_md);
    wr64(wt + 8 * 2, fail_md);
    wr64(wt + 8 * 3, stdlib::never_error_wt());
    wr64(wt + 8 * 4, super::concurrency::async_stream_iter_next_tu());
    wr64(wt + 8 * 5, super::concurrency::async_stream_iter_next_tu());
}
fn cd_async_pub_sci() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| {
        super::concurrency::make_generic_conformance_desc(
            super::concurrency::proto_async_sequence(),
            desc_async_publisher(),
            instantiate_async_pub_sci_wt::<false>,
        )
    })
}
fn cd_async_pub_iter_sci() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| {
        super::concurrency::make_generic_conformance_desc(
            super::concurrency::proto_async_iterator(),
            desc_async_publisher_iter(),
            instantiate_async_pub_iter_sci_wt::<false>,
        )
    })
}
fn cd_async_throwing_pub_sci() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| {
        super::concurrency::make_generic_conformance_desc(
            super::concurrency::proto_async_sequence(),
            desc_async_throwing_publisher(),
            instantiate_async_pub_sci_wt::<true>,
        )
    })
}
fn cd_async_throwing_pub_iter_sci() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| {
        super::concurrency::make_generic_conformance_desc(
            super::concurrency::proto_async_iterator(),
            desc_async_throwing_publisher_iter(),
            instantiate_async_pub_iter_sci_wt::<true>,
        )
    })
}

pub fn ensure() {
    static INIT: OnceLock<()> = OnceLock::new();
    INIT.get_or_init(|| {
        let _ = (
            desc_async_publisher(),
            desc_async_publisher_iter(),
            desc_async_throwing_publisher(),
            desc_async_throwing_publisher_iter(),
            cd_async_pub_sci(),
            cd_async_pub_iter_sci(),
            cd_async_throwing_pub_sci(),
            cd_async_throwing_pub_iter_sci(),
        );
    });
}

extern "C" fn body_passthrough_pub_class(f: &mut abi::Frame) {
    let upstream = extract_pub_id(f.self_)
        .or_else(|| extract_pub_id(f.arg(0)))
        .unwrap_or_else(|| register_node(PubNode::Empty { complete_immediately: false }));
    let pub_id = register_node(PubNode::PassThrough { upstream });
    let obj = heap::swift_allocObject(md_subject_class(), 48, 7);
    wr64(obj + 16, pub_id);
    f.ret1(obj);
}
crate::swift_entry!(obuntu_combine_passthrough_class, body_passthrough_pub_class);

extern "C" fn body_multi_pub_struct(f: &mut abi::Frame) {
    let mut ups = Vec::new();
    if let Some(u) = extract_pub_id(f.self_) {
        ups.push(u);
    }
    for i in 0..4 {
        if let Some(u) = extract_pub_id(f.arg(i)) {
            if !ups.contains(&u) {
                ups.push(u);
            }
        }
    }
    let pub_id = register_node(PubNode::MultiUpstream { upstreams: ups });
    if f.indirect != 0 {
        wr64(f.indirect, pub_id);
    }
    f.ret1(pub_id);
}
crate::swift_entry!(obuntu_combine_multi_struct, body_multi_pub_struct);

fn collect_combine_upstreams(f: &abi::Frame, has_self: bool, n_args: usize) -> Vec<u64> {
    let mut ups = Vec::with_capacity(n_args + usize::from(has_self));
    if has_self {
        ups.push(
            extract_pub_id(f.self_)
                .unwrap_or_else(|| register_node(PubNode::Empty { complete_immediately: false })),
        );
    }
    for i in 0..n_args {
        ups.push(
            extract_pub_id(f.arg(i))
                .unwrap_or_else(|| register_node(PubNode::Empty { complete_immediately: false })),
        );
    }
    ups
}

extern "C" fn body_combine_latest_2(f: &mut abi::Frame) {
    let ups = collect_combine_upstreams(f, true, 1);
    let pub_id = register_node(PubNode::CombineLatest { upstreams: ups, transform: None });
    if f.indirect != 0 { wr64(f.indirect, pub_id); }
    f.ret1(pub_id);
}
crate::swift_entry!(obuntu_combine_latest_2, body_combine_latest_2);

extern "C" fn body_combine_latest_3(f: &mut abi::Frame) {
    let ups = collect_combine_upstreams(f, true, 2);
    let pub_id = register_node(PubNode::CombineLatest { upstreams: ups, transform: None });
    if f.indirect != 0 { wr64(f.indirect, pub_id); }
    f.ret1(pub_id);
}
crate::swift_entry!(obuntu_combine_latest_3, body_combine_latest_3);

extern "C" fn body_combine_latest_4(f: &mut abi::Frame) {
    let ups = collect_combine_upstreams(f, true, 3);
    let pub_id = register_node(PubNode::CombineLatest { upstreams: ups, transform: None });
    if f.indirect != 0 { wr64(f.indirect, pub_id); }
    f.ret1(pub_id);
}
crate::swift_entry!(obuntu_combine_latest_4, body_combine_latest_4);

extern "C" fn body_combine_latest_init_2(f: &mut abi::Frame) {
    let ups = collect_combine_upstreams(f, false, 2);
    let pub_id = register_node(PubNode::CombineLatest { upstreams: ups, transform: None });
    if f.indirect != 0 { wr64(f.indirect, pub_id); }
    f.ret1(pub_id);
}
crate::swift_entry!(obuntu_combine_latest_init_2, body_combine_latest_init_2);

extern "C" fn body_combine_latest_init_3(f: &mut abi::Frame) {
    let ups = collect_combine_upstreams(f, false, 3);
    let pub_id = register_node(PubNode::CombineLatest { upstreams: ups, transform: None });
    if f.indirect != 0 { wr64(f.indirect, pub_id); }
    f.ret1(pub_id);
}
crate::swift_entry!(obuntu_combine_latest_init_3, body_combine_latest_init_3);

extern "C" fn body_combine_latest_init_4(f: &mut abi::Frame) {
    let ups = collect_combine_upstreams(f, false, 4);
    let pub_id = register_node(PubNode::CombineLatest { upstreams: ups, transform: None });
    if f.indirect != 0 { wr64(f.indirect, pub_id); }
    f.ret1(pub_id);
}
crate::swift_entry!(obuntu_combine_latest_init_4, body_combine_latest_init_4);

// Publisher.combineLatest<A, B>(_ other: A, _ transform: (Self.Output, A.Output) -> B)
// args: self_=&Self, arg(0)=&other, arg(1)=fn_ptr, arg(2)=ctx, arg(3)=Self, arg(4)=A, arg(5)=B
extern "C" fn body_combine_latest_2_map(f: &mut abi::Frame) {
    let ups = collect_combine_upstreams(f, true, 1);
    let fn_ptr = f.arg(1);
    let ctx = f.arg(2);
    let out_md = f.arg(5);
    if ctx != 0 {
        heap::swift_retain(ctx);
    }
    let pub_id = register_node(PubNode::CombineLatest {
        upstreams: ups,
        transform: Some((fn_ptr, ctx, out_md)),
    });
    if f.indirect != 0 { wr64(f.indirect, pub_id); }
    f.ret1(pub_id);
}
crate::swift_entry!(obuntu_combine_latest_2_map, body_combine_latest_2_map);

extern "C" fn body_zip_2(f: &mut abi::Frame) {
    let ups = collect_combine_upstreams(f, true, 1);
    let pub_id = register_node(PubNode::Zip { upstreams: ups });
    if f.indirect != 0 { wr64(f.indirect, pub_id); }
    f.ret1(pub_id);
}
crate::swift_entry!(obuntu_combine_zip_2, body_zip_2);

extern "C" fn body_remove_duplicates(f: &mut abi::Frame) {
    let upstream = extract_pub_id(f.self_)
        .unwrap_or_else(|| register_node(PubNode::Empty { complete_immediately: false }));
    let pub_id = register_node(PubNode::Transform {
        upstream,
        fn_ptr: 0,
        ctx: 0,
        kind: TransformKind::RemoveDuplicates,
    });
    if f.indirect != 0 {
        wr64(f.indirect, pub_id);
    }
    f.ret1(pub_id);
}
crate::swift_entry!(obuntu_combine_remove_duplicates, body_remove_duplicates);

fn make_map_pub(f: &mut abi::Frame, out_md: u64) {
    if std::env::var_os("OBUNTU_MAC_DEBUG").is_some() {
        let lr = crate::rosetta::current_guest_lr();
        eprintln!(
            "combine: map -> {} ({} bytes) self={} from {}",
            super::generic::type_name(out_md, true),
            metadata::size_of(out_md),
            super::generic::type_name(f.arg(2), true),
            crate::loader::describe(lr)
        );
    }
    let upstream = extract_pub_id(f.self_)
        .unwrap_or_else(|| register_node(PubNode::Empty { complete_immediately: false }));
    let fn_ptr = f.arg(0);
    let ctx = f.arg(1);
    if ctx != 0 {
        heap::swift_retain(ctx);
    }
    let pub_id = register_node(PubNode::Transform {
        upstream,
        fn_ptr,
        ctx,
        kind: TransformKind::Map { out_md },
    });
    if f.indirect != 0 {
        wr64(f.indirect, pub_id);
    }
    f.ret1(pub_id);
}

// Publisher.map<T>(_:) — generic params: (Self=arg2, T=arg3)
extern "C" fn body_map_pub(f: &mut abi::Frame) {
    make_map_pub(f, f.arg(3));
}
crate::swift_entry!(obuntu_combine_map, body_map_pub);

// Publishers.{Map,CompactMap}<Upstream, Output>.map<T>(_:)
// arg0/1 = transform, arg2 = Self metadata (it carries Upstream and Output), arg3 = T; self = x20.
extern "C" fn body_map_pub_chained(f: &mut abi::Frame) {
    make_map_pub(f, f.arg(3));
}
crate::swift_entry!(obuntu_combine_map_chained, body_map_pub_chained);

fn make_compact_map_pub(f: &mut abi::Frame, out_md: u64) {
    if std::env::var_os("OBUNTU_MAC_DEBUG").is_some() {
        let lr = crate::rosetta::current_guest_lr();
        eprintln!(
            "combine: compactMap -> {} ({} bytes) self={} from {}",
            super::generic::type_name(out_md, true),
            metadata::size_of(out_md),
            super::generic::type_name(f.arg(2), true),
            crate::loader::describe(lr)
        );
    }
    let upstream = extract_pub_id(f.self_)
        .unwrap_or_else(|| register_node(PubNode::Empty { complete_immediately: false }));
    let fn_ptr = f.arg(0);
    let ctx = f.arg(1);
    if ctx != 0 {
        heap::swift_retain(ctx);
    }
    let pub_id = register_node(PubNode::Transform {
        upstream,
        fn_ptr,
        ctx,
        kind: TransformKind::CompactMap { out_md },
    });
    if f.indirect != 0 {
        wr64(f.indirect, pub_id);
    }
    f.ret1(pub_id);
}

// Publisher.compactMap<T>(_:) — generic params: (Self=arg2, T=arg3)
extern "C" fn body_compact_map_pub(f: &mut abi::Frame) {
    make_compact_map_pub(f, f.arg(3));
}
crate::swift_entry!(obuntu_combine_compact_map, body_compact_map_pub);

// Publishers.CompactMap<Upstream, Output>.compactMap<T>(_:)
// arg0/1 = transform, arg2 = Self metadata (it carries Upstream and Output), arg3 = T; self = x20.
extern "C" fn body_compact_map_pub_chained(f: &mut abi::Frame) {
    make_compact_map_pub(f, f.arg(3));
}
crate::swift_entry!(obuntu_combine_compact_map_chained, body_compact_map_pub_chained);

extern "C" fn body_map_keypath_pub(f: &mut abi::Frame) {
    let upstream = extract_pub_id(f.self_)
        .unwrap_or_else(|| register_node(PubNode::Empty { complete_immediately: false }));
    let kp = f.arg(0);
    if kp != 0 {
        heap::swift_retain(kp);
    }
    let pub_id = register_node(PubNode::Transform {
        upstream,
        fn_ptr: 0,
        ctx: 0,
        kind: TransformKind::MapKeyPath { kp },
    });
    if f.indirect != 0 {
        wr64(f.indirect, pub_id);
    }
    f.ret1(pub_id);
}
crate::swift_entry!(obuntu_combine_map_keypath, body_map_keypath_pub);

extern "C" fn body_replace_nil_pub(f: &mut abi::Frame) {
    let upstream = extract_pub_id(f.self_)
        .unwrap_or_else(|| register_node(PubNode::Empty { complete_immediately: false }));
    let default_src = f.arg(0);
    let out_md = f.arg(2);
    let (default_buf, default_size) = if out_md != 0 && default_src != 0 {
        let sz = metadata::size_of(out_md);
        let align = metadata::align_mask_of(out_md).max(15);
        let buf = heap::swift_slowAlloc(sz.max(16), align);
        unsafe { std::ptr::write_bytes(buf as *mut u8, 0, sz.max(16)) };
        if sz > 0 {
            metadata::vwt_init_with_copy(out_md, buf, default_src);
        }
        (buf, sz)
    } else {
        (0, 0)
    };
    let pub_id = register_node(PubNode::Transform {
        upstream,
        fn_ptr: 0,
        ctx: 0,
        kind: TransformKind::ReplaceNil { out_md, default_buf, default_size },
    });
    if f.indirect != 0 {
        wr64(f.indirect, pub_id);
    }
    f.ret1(pub_id);
}
crate::swift_entry!(obuntu_combine_replace_nil, body_replace_nil_pub);

extern "C" fn body_filter_pub(f: &mut abi::Frame) {
    let upstream = extract_pub_id(f.self_)
        .unwrap_or_else(|| register_node(PubNode::Empty { complete_immediately: false }));
    let fn_ptr = f.arg(0);
    let ctx = f.arg(1);
    if ctx != 0 {
        heap::swift_retain(ctx);
    }
    let pub_id = register_node(PubNode::Transform {
        upstream,
        fn_ptr,
        ctx,
        kind: TransformKind::Filter,
    });
    if f.indirect != 0 {
        wr64(f.indirect, pub_id);
    }
    f.ret1(pub_id);
}
crate::swift_entry!(obuntu_combine_filter, body_filter_pub);

// Publisher.sink(receiveValue:)
extern "C" fn body_sink_value(f: &mut abi::Frame) {
    let fn_ptr = f.arg(0);
    let ctx = f.arg(1);
    if ctx != 0 {
        heap::swift_retain(ctx);
    }
    let Some(pub_id) = extract_pub_id(f.self_) else {
        f.ret1(create_cancellable(move || {
            if ctx != 0 {
                heap::swift_release(ctx);
            }
        }));
        return;
    };
    let cancel = subscribe_pub_id(
        pub_id,
        Arc::new(move |bytes, _md| {
            if fn_ptr != 0 {
                let mut local = bytes.to_vec();
                if local.len() < 8 {
                    local.resize(8, 0);
                }
                abi::call_self(fn_ptr, ctx, &[local.as_ptr() as u64]);
            }
        }),
    );
    f.ret1(cancel);
}
crate::swift_entry!(obuntu_combine_sink_value, body_sink_value);

// Publisher.sink(receiveCompletion:receiveValue:)
extern "C" fn body_sink_comp_value(f: &mut abi::Frame) {
    let comp_ctx = f.arg(1);
    let val_fn = f.arg(2);
    let val_ctx = f.arg(3);
    if comp_ctx != 0 {
        heap::swift_retain(comp_ctx);
    }
    if val_ctx != 0 {
        heap::swift_retain(val_ctx);
    }
    let Some(pub_id) = extract_pub_id(f.self_) else {
        f.ret1(create_cancellable(move || {
            if comp_ctx != 0 {
                heap::swift_release(comp_ctx);
            }
            if val_ctx != 0 {
                heap::swift_release(val_ctx);
            }
        }));
        return;
    };
    let cancel = subscribe_pub_id(
        pub_id,
        Arc::new(move |bytes, _md| {
            if val_fn != 0 {
                let mut local = bytes.to_vec();
                if local.len() < 8 {
                    local.resize(8, 0);
                }
                abi::call_self(val_fn, val_ctx, &[local.as_ptr() as u64]);
            }
        }),
    );
    f.ret1(cancel);
}
crate::swift_entry!(obuntu_combine_sink_comp_value, body_sink_comp_value);

// Publisher.assign(to:on:)
extern "C" fn body_assign_to_on(f: &mut abi::Frame) {
    let kp = f.arg(0);
    let obj = f.arg(1);
    let Some(pub_id) = extract_pub_id(f.self_) else {
        f.ret1(create_cancellable(|| {}));
        return;
    };
    let cancel = subscribe_pub_id(
        pub_id,
        Arc::new(move |bytes, _md| {
            if kp != 0 && obj != 0 {
                // the setter consumes its value; subscribers only borrow theirs
                let ty = super::keypath::value_metadata(kp);
                let copy = heap::swift_slowAlloc(metadata::size_of(ty).max(8), metadata::align_mask_of(ty).max(15));
                metadata::vwt_init_with_copy(ty, copy, bytes.as_ptr() as u64);
                super::keypath::set(&obj as *const u64 as u64, kp, copy);
                heap::swift_slowDealloc(copy, 0, 0);
            }
        }),
    );
    f.ret1(cancel);
}
crate::swift_entry!(obuntu_combine_assign_to_on, body_assign_to_on);

// Publisher.assign(to: inout Published<Output>.Publisher)
extern "C" fn body_assign_to_published(f: &mut abi::Frame) {
    let target_ptr = f.arg(0);
    let Some(pub_id) = extract_pub_id(f.self_) else { return };
    let target_id = if is_valid_ptr(target_ptr) { rd64(target_ptr) } else { 0 };
    if is_pub_id(target_id) {
        let _ = subscribe_pub_id(
            pub_id,
            Arc::new(move |bytes, _md| {
                if let Some(PubNode::Subject(st)) = pub_nodes().lock().unwrap().get(&target_id).cloned() {
                    let (subs, md) = {
                        let g = st.lock().unwrap();
                        (g.subs.values().cloned().collect::<Vec<_>>(), g.output_md)
                    };
                    for s in subs {
                        s(bytes, md);
                    }
                }
            }),
        );
    }
}
crate::swift_entry!(obuntu_combine_assign_to_published, body_assign_to_published);

// Subscribers.Demand.unlimited -> Int.max
extern "C" fn body_demand_unlimited(f: &mut abi::Frame) {
    f.ret1(i64::MAX as u64);
}
crate::swift_entry!(obuntu_combine_demand_unlimited, body_demand_unlimited);

// Multicast.connect() -> Cancellable existential
extern "C" fn body_multicast_connect(f: &mut abi::Frame) {
    let c = create_cancellable(|| {});
    if f.indirect != 0 {
        wr64(f.indirect, c);
        wr64(f.indirect + 24, md_any_cancellable());
        wr64(f.indirect + 32, any_cancellable_wt());
    }
    f.ret1(c);
}
crate::swift_entry!(obuntu_combine_multicast_connect, body_multicast_connect);

// CombineIdentifier / CustomCombineIdentifierConvertible.combineIdentifier
static NEXT_COMBINE_ID: AtomicU64 = AtomicU64::new(1);
extern "C" fn body_combine_identifier(f: &mut abi::Frame) {
    f.ret1(NEXT_COMBINE_ID.fetch_add(1, Ordering::Relaxed));
}
crate::swift_entry!(obuntu_combine_id, body_combine_identifier);

// Scheduler.schedule(after:tolerance:_:)
extern "C" fn body_scheduler_schedule(f: &mut abi::Frame) {
    let fn_ptr = f.arg(2);
    let ctx = f.arg(3);
    if fn_ptr != 0 {
        abi::call_self(fn_ptr, ctx, &[]);
    }
}
crate::swift_entry!(obuntu_combine_scheduler_schedule, body_scheduler_schedule);

// Publisher.receive(subscriber:) no-op fallback for direct receive calls
extern "C" fn body_receive_subscriber(_f: &mut abi::Frame) {}
crate::swift_entry!(obuntu_combine_receive_sub, body_receive_subscriber);

// ---------------------------------------------------------------- Combine generic descriptors

fn desc_published() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("Combine", "Published", false, 1, metadata::make_vwt(metadata::pod_spec(32, 7)), 0))
}
fn desc_published_pub() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("Combine", "Published.Publisher", false, 1, metadata::make_vwt(metadata::pod_spec(32, 7)), 0))
}
/// `CurrentValueSubject<Output, Failure>` / `PassthroughSubject<Output, Failure>` are generic
/// *classes*: their descriptor must be the same class descriptor their `Ma` accessor
/// instantiates (a value-type descriptor here made mangled-name lookups build struct metadata,
/// and the app then allocated instances with a bogus size). Instances hold the node id at +16
/// and the output type at +24 (48-byte objects, see `alloc_subject_obj`).
fn subject_class_desc(stem: &str) -> u64 {
    let d = super::meta_synth::synth_type_descriptor(stem, b'C');
    generic::register_runtime_class_layout(d, 48, crate::entry_addr!(obuntu_combine_subject_destroy));
    d
}
static PUBLISHER_BOX_MO: u64 = 80;

extern "C" fn body_publisher_box_destroy(f: &mut abi::Frame) {
    let obj = f.self_;
    if obj != 0 {
        let md = rd64(obj);
        let base_md = rd64(md + 80);
        let field_off = rd64(md + 96);
        if base_md != 0 && field_off >= 16 {
            metadata::vwt_destroy(base_md, obj + field_off);
        }
        let sz = metadata::class_instance_size(md) as usize;
        let am = metadata::class_instance_align_mask(md) as usize;
        heap::swift_deallocObject(obj, sz.max(16), am.max(7));
    }
}
crate::swift_entry!(obuntu_combine_publisher_box_destroy, body_publisher_box_destroy);

pub fn desc_publisher_box() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| {
        let m = stdlib::module_desc("Combine");
        let pat = arena::alloc(32, 8);
        arena::set_rel(pat, 0);
        arena::set_rel(pat + 4, 0);
        wr32(pat + 8, 0);
        let cache = arena::alloc(128, 8);
        let d = arena::alloc(68, 8);
        wr32(d, desc::CK_CLASS | 0x80 | 0x40);
        arena::set_rel(d + 4, m);
        arena::set_rel(d + 8, arena::cstr("PublisherBox"));
        wr32(d + 24, 2); // negative_size_in_words
        wr32(d + 28, 13); // positive_size_in_words (10 header + Base + wt + field_offset)
        wr32(d + 32, 3); // num_immediate_members
        wr32(d + 36, 1); // num_fields
        wr32(d + 40, 12); // field_offset_vector_offset (word 12 = byte 96 = CMo + 0x10)
        // TypeGenericContextDescriptorHeader at d + 44
        arena::set_rel(d + 44, cache);
        arena::set_rel(d + 48, pat);
        abi::wr16(d + 52, 1); // num_params
        abi::wr16(d + 54, 0); // num_requirements
        abi::wr16(d + 56, 1); // num_key_arguments
        abi::wr16(d + 58, 0); // flags
        abi::wr8(d + 60, desc::GP_HAS_KEY | desc::GP_KIND_TYPE);
        super::sections::register_type_descriptor(d);
        d
    })
}

pub fn publisher_box_metadata_for(base_md: u64, base_wt: u64) -> u64 {
    static CACHE: OnceLock<Mutex<HashMap<(u64, u64), u64>>> = OnceLock::new();
    let wt = if base_wt != 0 {
        base_wt
    } else if base_md != 0 {
        super::conformance::swift_conformsToProtocol2(base_md, proto_publisher())
    } else {
        0
    };
    let mut g = CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap();
    if let Some(&m) = g.get(&(base_md, wt)) {
        return m;
    }
    let am = if base_md != 0 { metadata::align_mask_of(base_md) } else { 7 };
    let bsz = if base_md != 0 { metadata::size_of(base_md) } else { 8 };
    let field_off = (16 + am) & !am;
    let inst_am = am.max(7);
    let inst_size = ((field_off + bsz + inst_am) & !inst_am).max(16);
    let full = arena::alloc(16 + 104, 16);
    wr64(full, crate::entry_addr!(obuntu_combine_publisher_box_destroy));
    wr64(full + 8, metadata::builtins().native);
    let md = full + 16;
    wr64(md, interop::swift_object_metaclass());
    wr64(md + 8, interop::swift_object_class());
    wr64(md + 32, 2);
    wr32(md + 40, metadata::CF_USES_SWIFT_REFCOUNTING);
    wr32(md + 48, inst_size as u32);
    abi::wr16(md + 52, inst_am as u16);
    wr32(md + 56, 120);
    wr32(md + 60, 16);
    wr64(md + 64, desc_publisher_box());
    wr64(md + 80, base_md);
    wr64(md + 88, wt);
    wr64(md + 96, field_off as u64);
    g.insert((base_md, wt), md);
    md
}

extern "C" fn ma_publisher_box(_req: u64, base_md: u64, base_wt: u64) -> metadata::MetadataResponse {
    metadata::MetadataResponse {
        value: publisher_box_metadata_for(base_md, base_wt),
        state: metadata::STATE_COMPLETE,
    }
}

fn desc_cvs() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| subject_class_desc("_$s7Combine19CurrentValueSubjectC"))
}
fn desc_pts() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| subject_class_desc("_$s7Combine18PassthroughSubjectC"))
}
fn desc_pub_map() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("Combine", "Publishers.Map", false, 2, metadata::make_vwt(metadata::pod_spec(64, 7)), 0))
}
fn desc_pub_compact_map() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("Combine", "Publishers.CompactMap", false, 2, metadata::make_vwt(metadata::pod_spec(64, 7)), 0))
}
fn desc_pub_filter() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("Combine", "Publishers.Filter", false, 1, metadata::make_vwt(metadata::pod_spec(64, 7)), 0))
}
fn desc_pub_merge() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("Combine", "Publishers.Merge", false, 2, metadata::make_vwt(metadata::pod_spec(64, 7)), 0))
}
fn desc_pub_concat() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("Combine", "Publishers.Concatenate", false, 2, metadata::make_vwt(metadata::pod_spec(64, 7)), 0))
}
fn desc_pub_receive_on() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("Combine", "Publishers.ReceiveOn", false, 2, metadata::make_vwt(metadata::pod_spec(64, 7)), 0))
}

extern "C" fn ma_published(req: u64, t: u64) -> metadata::MetadataResponse {
    let args = [t];
    generic::swift_getGenericMetadata(req, args.as_ptr() as u64, desc_published())
}

// @Published.init(initialValue:)
extern "C" fn body_published_init(f: &mut abi::Frame) {
    let val_ptr = f.arg(0);
    let val_md = f.arg(1);
    let subj_obj = alloc_subject_obj(md_subject_class(), val_md, Some(val_ptr), None);
    let pub_id = rd64(subj_obj + 16);
    if f.indirect != 0 {
        wr64(f.indirect, subj_obj);
        wr64(f.indirect + 8, pub_id);
        wr64(f.indirect + 16, val_md);
    }
    f.ret1(subj_obj);
}
crate::swift_entry!(obuntu_combine_published_init, body_published_init);

// @Published.projectedValue getter / setter
extern "C" fn body_published_projected_get(f: &mut abi::Frame) {
    let pub_id = if is_valid_ptr(f.self_) {
        let p = rd64(f.self_ + 8);
        if is_pub_id(p) { p } else { alloc_pub_id() }
    } else {
        alloc_pub_id()
    };
    if f.indirect != 0 {
        wr64(f.indirect, pub_id);
    }
    f.ret1(pub_id);
}
crate::swift_entry!(obuntu_combine_published_proj_get, body_published_projected_get);

extern "C" fn body_published_projected_set(_f: &mut abi::Frame) {}
crate::swift_entry!(obuntu_combine_published_proj_set, body_published_projected_set);

// @Published static subscript(_enclosingInstance:wrapped:storage:)
//
// Both key paths are `ReferenceWritableKeyPath` objects whose class carries the generic
// arguments, so no metadata is passed: the getter takes (object, wrapped, storage), the setter
// (newValue, object, wrapped, storage) and `modify` (buffer, object, wrapped, storage).

/// The `Published<Value>` storage of `instance`, as its backing subject.
fn published_subject(instance: u64, storage_kp: u64) -> u64 {
    let mut storage = [0u64; 4];
    super::keypath::get(storage.as_mut_ptr() as u64, &instance as *const u64 as u64, storage_kp);
    storage[0]
}

fn notify_object_will_change(instance: u64) {
    let owc = obj_will_change_map().lock().unwrap().get(&instance).copied();
    if let Some(owc) = owc {
        subject_send(owc, &[]);
    }
    super::swiftui::schedule_recompute_all();
}

extern "C" fn body_published_get(f: &mut abi::Frame) {
    let (out, instance, wrapped_kp, storage_kp) = (f.indirect, f.arg(0), f.arg(1), f.arg(2));
    if instance < 0x1000 {
        if out >= 0x1000 && wrapped_kp >= 0x1000 {
            let ty = super::keypath::value_metadata(wrapped_kp);
            if ty >= 0x1000 {
                unsafe { std::ptr::write_bytes(out as *mut u8, 0, metadata::size_of(ty)) };
            }
        }
        return;
    }
    let subj = published_subject(instance, storage_kp);
    let st = subjects().lock().unwrap().get(&subj).cloned();
    let buf = st.and_then(|st| st.lock().unwrap().current_buf);
    let Some(buf) = buf else { abi::fatal("@Published property read before it was initialized") };
    metadata::vwt_init_with_copy(super::keypath::value_metadata(wrapped_kp), out, buf);
}
crate::swift_entry!(obuntu_combine_published_get, body_published_get);

extern "C" fn body_published_set(f: &mut abi::Frame) {
    let (new_val, instance, wrapped_kp, storage_kp) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3));
    let subj = published_subject(instance, storage_kp);
    notify_object_will_change(instance);
    cvs_update_and_notify(subj, new_val);
    metadata::vwt_destroy(super::keypath::value_metadata(wrapped_kp), new_val);
}
crate::swift_entry!(obuntu_combine_published_set, body_published_set);

extern "C" fn body_published_modify(f: &mut abi::Frame) {
    let (coro_buf, instance, storage_kp) = (f.arg(0), f.arg(1), f.arg(3));
    let subj = published_subject(instance, storage_kp);
    let st = subjects().lock().unwrap().get(&subj).cloned();
    let buf = st.and_then(|st| st.lock().unwrap().current_buf);
    let Some(buf) = buf else { abi::fatal("@Published property modified before it was initialized") };
    notify_object_will_change(instance);
    wr64(coro_buf, subj);
    f.ret2(crate::entry_addr!(obuntu_combine_cvs_modify_resume), buf);
}
crate::swift_entry!(obuntu_combine_published_modify, body_published_modify);

// ---------------------------------------------------------------- Observation framework (real dependency tracker)

struct TrackingScope {
    accessed: HashSet<(u64, u64)>, // (registrar_id, keypath_id)
}

thread_local! {
    static OBS_STACK: RefCell<Vec<TrackingScope>> = const { RefCell::new(Vec::new()) };
}

struct RegistrarState {
    watchers: HashMap<u64, Vec<Box<dyn FnOnce() + Send>>>,
}

fn registrars() -> &'static Mutex<HashMap<u64, RegistrarState>> {
    static M: OnceLock<Mutex<HashMap<u64, RegistrarState>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

static NEXT_REGISTRAR: AtomicU64 = AtomicU64::new(1);

pub fn observation_registrar_new() -> u64 {
    let id = NEXT_REGISTRAR.fetch_add(1, Ordering::Relaxed);
    registrars().lock().unwrap().insert(id, RegistrarState { watchers: HashMap::new() });
    id
}

pub fn observation_access(registrar_id: u64, keypath_id: u64) {
    OBS_STACK.with(|s| {
        if let Some(scope) = s.borrow_mut().last_mut() {
            scope.accessed.insert((registrar_id, keypath_id));
        }
    });
}

pub fn observation_will_set(registrar_id: u64, keypath_id: u64) {
    let callbacks = {
        let mut g = registrars().lock().unwrap();
        g.get_mut(&registrar_id)
            .and_then(|r| r.watchers.remove(&keypath_id))
            .unwrap_or_default()
    };
    for cb in callbacks {
        cb();
    }
    super::swiftui::schedule_recompute_all();
}

/// Real `withObservationTracking`: runs `apply()`, records every `(registrar, keyPath)`
/// accessed during `apply()`, and arms `on_change` to fire once on the first mutation
/// of any tracked property.
pub fn with_observation_tracking<R>(apply: impl FnOnce() -> R, on_change: impl FnOnce() + Send + 'static) -> R {
    OBS_STACK.with(|s| s.borrow_mut().push(TrackingScope { accessed: HashSet::new() }));
    let result = apply();
    let scope = OBS_STACK.with(|s| s.borrow_mut().pop()).unwrap();
    if !scope.accessed.is_empty() {
        let fired = Arc::new(AtomicBool::new(false));
        let cb: Arc<Mutex<Option<Box<dyn FnOnce() + Send>>>> = Arc::new(Mutex::new(Some(Box::new(on_change))));
        let mut g = registrars().lock().unwrap();
        for (reg_id, kp_id) in scope.accessed {
            let f_flag = fired.clone();
            let cb_ref = cb.clone();
            if let Some(reg) = g.get_mut(&reg_id) {
                reg.watchers.entry(kp_id).or_default().push(Box::new(move || {
                    if !f_flag.swap(true, Ordering::AcqRel) {
                        if let Some(f) = cb_ref.lock().unwrap().take() {
                            f();
                        }
                    }
                }));
            }
        }
    }
    result
}

pub fn proto_observable() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| stdlib::make_protocol("Observation", "Observable", 48, true, 0))
}
fn t_obs_registrar() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("Observation", "ObservationRegistrar", false, metadata::builtins().i64))
}

extern "C" fn ma_obs_registrar(_req: u64) -> metadata::MetadataResponse {
    metadata::MetadataResponse { value: t_obs_registrar().1, state: metadata::STATE_COMPLETE }
}

extern "C" fn body_obs_init(f: &mut abi::Frame) {
    let id = observation_registrar_new();
    if f.indirect != 0 {
        wr64(f.indirect, id);
    }
    f.ret1(id);
}
crate::swift_entry!(obuntu_obs_init, body_obs_init);

extern "C" fn body_obs_access(f: &mut abi::Frame) {
    let reg = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    let kp = super::keypath::identity(f.arg(1));
    observation_access(reg, kp);
}
crate::swift_entry!(obuntu_obs_access, body_obs_access);

extern "C" fn body_obs_willset(f: &mut abi::Frame) {
    let reg = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    let kp = super::keypath::identity(f.arg(1));
    observation_will_set(reg, kp);
}
crate::swift_entry!(obuntu_obs_willset, body_obs_willset);

extern "C" fn body_obs_didset(_f: &mut abi::Frame) {}
crate::swift_entry!(obuntu_obs_didset, body_obs_didset);

extern "C" fn body_obs_with_mutation(f: &mut abi::Frame) {
    let reg = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    let kp = super::keypath::identity(f.arg(1));
    observation_will_set(reg, kp);
    let fn_ptr = f.arg(2);
    let ctx = f.arg(3);
    if fn_ptr != 0 {
        let mut c = abi::SwiftCall {
            func: fn_ptr,
            self_: ctx,
            indirect: f.indirect,
            ..Default::default()
        };
        abi::invoke(&mut c);
        f.ret = c.ret;
        f.fret = c.fret;
        f.error = c.error;
    }
}
crate::swift_entry!(obuntu_obs_with_mutation, body_obs_with_mutation);

extern "C" fn body_anycancellable_init_cancellable(f: &mut abi::Frame) {
    let md = md_any_cancellable();
    let obj = if f.self_ >= 0x1000 && f.self_ != md {
        f.self_
    } else {
        heap::swift_allocObject(md, 48, 7)
    };
    wr64(obj + 16, 0);
    wr64(obj + 24, 0);
    f.ret1(obj);
}
crate::swift_entry!(obuntu_anycancellable_init_c, body_anycancellable_init_cancellable);

extern "C" fn body_demand_none(f: &mut abi::Frame) {
    f.ret1(0);
}
crate::swift_entry!(obuntu_demand_none, body_demand_none);

extern "C" fn body_demand_eq(f: &mut abi::Frame) {
    f.ret1((f.arg(0) == f.arg(1)) as u64);
}
crate::swift_entry!(obuntu_demand_eq, body_demand_eq);

extern "C" fn body_any_sub_base_recv(f: &mut abi::Frame) {
    f.ret1(0);
}
crate::swift_entry!(obuntu_any_sub_base_recv, body_any_sub_base_recv);

extern "C" fn body_combine_sched_run(f: &mut abi::Frame) {
    let act_fn = f.arg(0);
    let act_ctx = f.arg(1);
    if act_fn >= 0x1000 {
        let mut c = abi::SwiftCall { func: act_fn, self_: act_ctx, ..Default::default() };
        abi::invoke(&mut c);
    }
}
crate::swift_entry!(obuntu_combine_sched_run, body_combine_sched_run);

pub fn resolve(name: &str) -> Option<u64> {
    let hit = match name {
        // Foundation's Combine integration
        "_$sSo20NSNotificationCenterC10FoundationE9publisher3for6objectAbCE9PublisherVSo0A4Namea_yXlSgtF" => {
            crate::entry_addr!(obuntu_combine_nc_publisher)
        }
        // Combine protocols
        "_$s7Combine9PublisherMp" => proto_publisher(),
        "_$s7Combine9PublisherTL" => desc::protocol_requirements_base(proto_publisher()),
        "_$s7Combine11CancellableMp" => proto_cancellable(),
        "_$s7Combine11CancellableTL" => desc::protocol_requirements_base(proto_cancellable()),
        "_$s7Combine9SchedulerMp" => proto_scheduler(),
        "_$s7Combine9SchedulerTL" => desc::protocol_requirements_base(proto_scheduler()),
        "_$s7Combine16ObservableObjectMp" => proto_observable_object(),
        "_$s7Combine16ObservableObjectTL" => desc::protocol_requirements_base(proto_observable_object()),
        "_$s7Combine7SubjectMp" => proto_subject(),
        "_$s7Combine7SubjectTL" => desc::protocol_requirements_base(proto_subject()),
        // AnyCancellable & Cancellable
        "_$s7Combine14AnyCancellableCN" => md_any_cancellable(),
        "_$s7Combine14AnyCancellableCMn" => desc_any_cancellable(),
        "_$s7Combine14AnyCancellableCAA0C0AAWP" => any_cancellable_wt(),
        "_$s7Combine14AnyCancellableCyACyyccfc" | "_$s7Combine14AnyCancellableCyACyyccfC" => {
            crate::entry_addr!(obuntu_combine_cancellable_init)
        }
        "_$s7Combine14AnyCancellableC6cancelyyF" => crate::entry_addr!(obuntu_combine_cancel),
        "_$s7Combine14AnyCancellableC5store2inyShyACGz_tF" => crate::entry_addr!(obuntu_combine_store_set),
        "_$s7Combine11CancellablePAAE5store2inyShyAA03AnyB0CGz_tF" => crate::entry_addr!(obuntu_combine_proto_store_set),
        "_$s7Combine14AnyCancellableC5store2inyxz_tSmRzAC7ElementRtzlF" => crate::entry_addr!(obuntu_combine_store_col),
        "_$s7Combine14AnyCancellableCSHAAMc" => stdlib::make_conformance_desc(stdlib::proto_hashable(), desc_any_cancellable(), &[]),
        "_$s7Combine14AnyCancellableCSQAAMc" => stdlib::make_conformance_desc(stdlib::proto_equatable(), desc_any_cancellable(), &[]),
        // Published
        "_$s7Combine9PublishedVMa" => ma_published as *const () as u64,
        "_$s7Combine9PublishedVMn" => desc_published(),
        "_$s7Combine9PublishedV9PublisherVyx_GAadAMc" => stdlib::make_conformance_desc(proto_publisher(), desc_published_pub(), &[]),
        "_$s7Combine9PublishedV12initialValueACyxGx_tcfC"
        | "_$s7Combine9PublishedV12wrappedValueACyxGx_tcfC" => crate::entry_addr!(obuntu_combine_published_init),
        "_$s7Combine9PublishedV14projectedValueAC9PublisherVyx_Gvg" => crate::entry_addr!(obuntu_combine_published_proj_get),
        "_$s7Combine9PublishedV14projectedValueAC9PublisherVyx_Gvs" => crate::entry_addr!(obuntu_combine_published_proj_set),
        "_$s7Combine9PublishedV18_enclosingInstance7wrapped7storagexqd___s24ReferenceWritableKeyPathCyqd__xGAHyqd__ACyxGGtcRld__CluigZ" => {
            crate::entry_addr!(obuntu_combine_published_get)
        }
        "_$s7Combine9PublishedV18_enclosingInstance7wrapped7storagexqd___s24ReferenceWritableKeyPathCyqd__xGAHyqd__ACyxGGtcRld__CluisZ" => {
            crate::entry_addr!(obuntu_combine_published_set)
        }
        "_$s7Combine9PublishedV18_enclosingInstance7wrapped7storagexqd___s24ReferenceWritableKeyPathCyqd__xGAHyqd__ACyxGGtcRld__CluiMZ" => {
            crate::entry_addr!(obuntu_combine_published_modify)
        }
        // CurrentValueSubject
        "_$s7Combine19CurrentValueSubjectCMn" => desc_cvs(),
        "_$s7Combine19CurrentValueSubjectCMa" => {
            let _ = desc_cvs();
            return super::meta_synth::resolve(name);
        }
        "_$s7Combine18PassthroughSubjectCMa" => {
            let _ = desc_pts();
            return super::meta_synth::resolve(name);
        }
        "_$s7Combine19CurrentValueSubjectCyxq_GAA9PublisherAAMc" => stdlib::make_conformance_desc(proto_publisher(), desc_cvs(), &[]),
        "_$s7Combine19CurrentValueSubjectCyACyxq_GxcfC" => crate::entry_addr!(obuntu_combine_cvs_alloc_init),
        "_$s7Combine19CurrentValueSubjectCyACyxq_Gxcfc" => crate::entry_addr!(obuntu_combine_cvs_init),
        "_$s7Combine19CurrentValueSubjectC5valuexvg" => crate::entry_addr!(obuntu_combine_cvs_value_get),
        "_$s7Combine19CurrentValueSubjectC5valuexvs" | "_$s7Combine19CurrentValueSubjectC4sendyyxF" => {
            crate::entry_addr!(obuntu_combine_cvs_send)
        }
        "_$s7Combine19CurrentValueSubjectC5valuexvM" => crate::entry_addr!(obuntu_combine_cvs_value_modify),
        "_$s7Combine19CurrentValueSubjectC4send10completionyAA11SubscribersO10CompletionOy_q_G_tF" => {
            crate::entry_addr!(obuntu_combine_subject_send_completion)
        }
        "_$s7Combine19CurrentValueSubjectC7receive10subscriberyqd___t5InputQyd__Rsz7FailureQyd__Rs_AA10SubscriberRd__lF" => {
            crate::entry_addr!(obuntu_combine_receive_sub)
        }
        // PassthroughSubject & ObservableObjectPublisher & Subject protocol
        "_$s7Combine18PassthroughSubjectCMn" => desc_pts(),
        "_$s7Combine18PassthroughSubjectCyxq_GAA9PublisherAAMc" => stdlib::make_conformance_desc(proto_publisher(), desc_pts(), &[]),
        "_$s7Combine18PassthroughSubjectCACyxq_GycfC" => crate::entry_addr!(obuntu_combine_pts_alloc_init),
        "_$s7Combine18PassthroughSubjectCACyxq_Gycfc" => crate::entry_addr!(obuntu_combine_pts_init),
        "_$s7Combine18PassthroughSubjectC4sendyyxF" | "_$s7Combine7SubjectP4sendyy6OutputQzFTj" => {
            crate::entry_addr!(obuntu_combine_pts_send)
        }
        "_$s7Combine18PassthroughSubjectC4send10completionyAA11SubscribersO10CompletionOy_q_G_tF" => {
            crate::entry_addr!(obuntu_combine_subject_send_completion)
        }
        "_$s7Combine7SubjectPAAyt6OutputRtzrlE4sendyyF"
        | "_$s7Combine25ObservableObjectPublisherC4sendyyF" => crate::entry_addr!(obuntu_combine_subject_send_void),
        "_$s7Combine16ObservableObjectPA2A0bC9PublisherC0c10WillChangeD0RtzrlE06objecteF0AEvg"
        | "_$s7Combine16ObservableObjectP16objectWillChange0ceF9PublisherQzvgTj" => {
            crate::entry_addr!(obuntu_combine_obj_will_change)
        }
        // Value publishers
        "_$s7Combine4JustVyACyxGxcfC" => crate::entry_addr!(obuntu_combine_just_init),
        "_$s7Combine4JustV14setFailureType2tos6ResultOAAE9PublisherVyxqd___Gqd__m_ts5ErrorRd__lF" => {
            crate::entry_addr!(obuntu_combine_passthrough_struct)
        }
        "_$s7Combine5EmptyV19completeImmediatelyACyxq_GSb_tcfC" => crate::entry_addr!(obuntu_combine_empty_init),
        "_$s7Combine6FutureCyACyxq_Gyys6ResultOyxq_GcccfC"
        | "_$s7Combine6FutureCyACyxq_Gyys6ResultOyxq_Gcccfc" => crate::entry_addr!(obuntu_combine_future_init),
        "_$s7Combine12AnyPublisherVyACyxq_Gqd__c6OutputQyd__Rsz7FailureQyd__Rs_AA0C0Rd__lufC" => {
            crate::entry_addr!(obuntu_combine_erase_to_any_pub)
        }
        "_$s7Combine8DeferredV15createPublisherACyxGxyc_tcfC"
        | "_$s7Combine10PublishersO8SequenceV8sequenceAEy_xq_Gx_tcfC"
        | "_$s7Combine10PublishersO8SequenceV4scanyAEy_Sayqd__Gq_Gqd___qd__qd___7ElementQztctlF"
        | "_$sST7CombineE9publisherAA10PublishersO8SequenceVy_xs5NeverOGvg" => {
            crate::entry_addr!(obuntu_combine_passthrough_struct)
        }
        // Publishers descriptors
        "_$s7Combine12PublisherBoxCMn" => desc_publisher_box(),
        "_$s7Combine12PublisherBoxCMo" => &PUBLISHER_BOX_MO as *const u64 as u64,
        "_$s7Combine12PublisherBoxCMa" => ma_publisher_box as *const () as u64,
        "_$s7Combine10PublishersO3MapVMn" => desc_pub_map(),
        "_$s7Combine10PublishersO3MapVy_xq_GAA9PublisherAAMc" => stdlib::make_conformance_desc(proto_publisher(), desc_pub_map(), &[]),
        "_$s7Combine10PublishersO10CompactMapVMn" => desc_pub_compact_map(),
        "_$s7Combine10PublishersO10CompactMapVy_xq_GAA9PublisherAAMc" => stdlib::make_conformance_desc(proto_publisher(), desc_pub_compact_map(), &[]),
        "_$s7Combine10PublishersO6FilterVMn" => desc_pub_filter(),
        "_$s7Combine10PublishersO6FilterVy_xGAA9PublisherAAMc" => stdlib::make_conformance_desc(proto_publisher(), desc_pub_filter(), &[]),
        "_$s7Combine10PublishersO5MergeVMn" => desc_pub_merge(),
        "_$s7Combine10PublishersO5MergeVy_xq_GAA9PublisherAAMc" => stdlib::make_conformance_desc(proto_publisher(), desc_pub_merge(), &[]),
        "_$s7Combine10PublishersO11ConcatenateVy_xq_GAA9PublisherAAMc" => stdlib::make_conformance_desc(proto_publisher(), desc_pub_concat(), &[]),
        "_$s7Combine10PublishersO9ReceiveOnVy_xq_GAA9PublisherAAMc" => stdlib::make_conformance_desc(proto_publisher(), desc_pub_receive_on(), &[]),
        // NSObject KVO publisher (`Foundation._KeyValueCodingAndObservingPublishing.publisher(for:options:)`)
        "_$s10Foundation37_KeyValueCodingAndObservingPublishingPAASo8NSObjectCRbzrlE9publisher3for7optionsAeAE0bcF9PublisherVy_xqd__Gs0B4PathCyxqd__G_So05NSKeycF7OptionsVtlF"
        | "_$s10Foundation37_KeyValueCodingAndObservingPublishingPAASo8NSObjectCRbzrlE9publisher3forAeAE0bcF9PublisherVy_xqd__Gs0B4PathCyxqd__G_tlF" => {
            crate::entry_addr!(obuntu_combine_passthrough_struct)
        }
        // Publisher operators (transforming Output type)
        "_$s7Combine9PublisherPAAE3mapyAA10PublishersO3MapVy_xqd__Gqd__6OutputQzclF" => {
            crate::entry_addr!(obuntu_combine_map)
        }
        "_$s7Combine10PublishersO10CompactMapV3mapyAEy_xqd__Gqd__q_clF"
        | "_$s7Combine10PublishersO3MapV3mapyAEy_xqd__Gqd__q_clF" => {
            crate::entry_addr!(obuntu_combine_map_chained)
        }
        "_$s7Combine9PublisherPAAE10compactMapyAA10PublishersO07CompactD0Vy_xqd__Gqd__Sg6OutputQzclF" => {
            crate::entry_addr!(obuntu_combine_compact_map)
        }
        "_$s7Combine10PublishersO10CompactMapV07compactD0yAEy_xqd__Gqd__Sgq_clF" => {
            crate::entry_addr!(obuntu_combine_compact_map_chained)
        }
        "_$s7Combine9PublisherPAAE3mapyAA10PublishersO10MapKeyPathVy_xqd__Gs0fG0Cy6OutputQzqd__GlF" => {
            crate::entry_addr!(obuntu_combine_map_keypath)
        }
        "_$s7Combine9PublisherPAAE10replaceNil4withAA10PublishersO3MapVy_xqd__Gqd___tqd__Sg6OutputRtzlF" => {
            crate::entry_addr!(obuntu_combine_replace_nil)
        }
        // Publisher operators (direct `@frozen` AnyPublisher return)
        "_$s7Combine9PublisherPAAE010eraseToAnyB0AA0eB0Vy6OutputQz7FailureQzGyF" => {
            crate::entry_addr!(obuntu_combine_erase_to_any_pub)
        }
        // Publisher operators (struct return, passthrough)
        "_$s7Combine9PublisherPAAE7receive2on7optionsAA10PublishersO9ReceiveOnVy_xqd__Gqd___16SchedulerOptionsQyd__SgtAA0I0Rd__lF"
        | "_$s7Combine9PublisherPAAE8debounce3for9scheduler7optionsAA10PublishersO8DebounceVy_xqd__G17SchedulerTimeType_6StrideQYd___qd__0I7OptionsQyd__SgtAA0I0Rd__lF"
        | "_$s7Combine9PublisherPAAE8throttle3for9scheduler6latestAA10PublishersO8ThrottleVy_xqd__G17SchedulerTimeType_6StrideQYd___qd__SbtAA0I0Rd__lF"
        | "_$s7Combine9PublisherPAAE5delay3for9tolerance9scheduler7optionsAA10PublishersO5DelayVy_xqd__G17SchedulerTimeType_6StrideQYd___APSgqd__0J7OptionsQyd__SgtAA0J0Rd__lF"
        | "_$s7Combine9PublisherPAAE7timeout_9scheduler7options11customErrorAA10PublishersO7TimeoutVy_xqd__G17SchedulerTimeType_6StrideQYd___qd__0J7OptionsQyd__Sg7FailureQzycSgtAA0J0Rd__lF"
        | "_$s7Combine9PublisherPAAE12handleEvents19receiveSubscription0E6Output0E10Completion0E6Cancel0E7RequestAA10PublishersO06HandleD0Vy_xGyAA0F0_pcSg_y0G0QzcSgyAA11SubscribersO0H0Oy_7FailureQzGcSgyycSgyAU6DemandVcSgtF"
        | "_$s7Combine9PublisherPAAE9dropFirstyAA10PublishersO4DropVy_xGSiF"
        | "_$s7Combine9PublisherPAAE4drop5whileAA10PublishersO9DropWhileVy_xGSb6OutputQzc_tF"
        | "_$s7Combine9PublisherPAAE5firstAA10PublishersO5FirstVy_xGyF"
        | "_$s7Combine9PublisherPAAE5first5whereAA10PublishersO10FirstWhereVy_xGSb6OutputQzc_tF"
        | "_$s7Combine9PublisherPAAE6prefixyAA10PublishersO6OutputVy_xGSiF"
        | "_$s7Combine9PublisherPAAE5catchyAA10PublishersO5CatchVy_xqd__Gqd__7FailureQzcAaBRd__6OutputQyd__ALRtzlF"
        | "_$s7Combine9PublisherPAAE4scanyAA10PublishersO4ScanVy_xqd__Gqd___qd__qd___6OutputQztctlF"
        | "_$s7Combine9PublisherPAAE6buffer4size8prefetch8whenFullAA10PublishersO6BufferVy_xGSi_AI16PrefetchStrategyOAI09BufferingK0Oy_7FailureQzGtF"
        | "_$s7Combine9PublisherPAAE7flatMap13maxPublishers_AA0F0O04FlatD0Vy_qd_0_xGAA11SubscribersO6DemandV_qd_0_6OutputQzctAOQyd_0_Rsd__AaBRd_0_7FailureQyd_0_ARRtzr0_lF"
        | "_$s7Combine9PublisherPAAs5NeverO7FailureRtzrlE7flatMap13maxPublishers_AA0H0O04FlatF0Vy_qd__xGAA11SubscribersO6DemandV_qd__6OutputQzctAaBRd__AeFRtd__lF"
        | "_$s7Combine9PublisherPAAs5NeverO7FailureRtzAaB6OutputRpzAeH_AFRTzrlE14switchToLatestAA10PublishersO06SwitchgH0Vy_AIxGyF"
        | "_$s7Combine9PublisherPAAs5NeverO7FailureRtzrlE03setD4Type2toAA10PublishersO03SetdF0Vy_xqd__Gqd__m_ts5ErrorRd__lF"
        | "_$s7Combine9PublisherPAAE6valuesAA013AsyncThrowingB0VyxGvg"
        | "_$s7Combine9PublisherPAAs5NeverO7FailureRtzrlE6valuesAA05AsyncB0VyxGvg" => {
            crate::entry_addr!(obuntu_combine_passthrough_struct)
        }
        "_$s7Combine14AsyncPublisherVMa" => ma_async_pub::<false> as *const () as u64,
        "_$s7Combine14AsyncPublisherVMn" => desc_async_publisher(),
        "_$s7Combine14AsyncPublisherV8IteratorVMa" => ma_async_pub_iter::<false> as *const () as u64,
        "_$s7Combine14AsyncPublisherV8IteratorVMn" => desc_async_publisher_iter(),
        "_$s7Combine14AsyncPublisherVyxGSciAAMc" => cd_async_pub_sci(),
        "_$s7Combine14AsyncPublisherV8IteratorVyx_GScIAAMc" => cd_async_pub_iter_sci(),
        "_$s7Combine22AsyncThrowingPublisherVMa" => ma_async_pub::<true> as *const () as u64,
        "_$s7Combine22AsyncThrowingPublisherVMn" => desc_async_throwing_publisher(),
        "_$s7Combine22AsyncThrowingPublisherV8IteratorVMa" => ma_async_pub_iter::<true> as *const () as u64,
        "_$s7Combine22AsyncThrowingPublisherV8IteratorVMn" => desc_async_throwing_publisher_iter(),
        "_$s7Combine22AsyncThrowingPublisherVyxGSciAAMc" => cd_async_throwing_pub_sci(),
        "_$s7Combine22AsyncThrowingPublisherV8IteratorVyx_GScIAAMc" => cd_async_throwing_pub_iter_sci(),
        "_$s7Combine14AsyncPublisherV04makeB8IteratorAC0E0Vyx_GyF"
        | "_$s7Combine22AsyncThrowingPublisherV04makeB8IteratorAC0F0Vyx_GyF" => {
            crate::entry_addr!(obuntu_combine_async_pub_make_iter)
        }
        "_$s7Combine14AsyncPublisherV8IteratorV4next6OutputQzSgyYaF"
        | "_$s7Combine22AsyncThrowingPublisherV8IteratorV4next6OutputQzSgyYaKF" => {
            super::concurrency::async_stream_iter_next_entry()
        }
        "_$s7Combine14AsyncPublisherV8IteratorV4next6OutputQzSgyYaFTu"
        | "_$s7Combine22AsyncThrowingPublisherV8IteratorV4next6OutputQzSgyYaKFTu" => {
            super::concurrency::async_stream_iter_next_tu()
        }
        // RemoveDuplicates & Filter
        "_$s7Combine9PublisherPAASQ6OutputRpzrlE16removeDuplicatesAA10PublishersO06RemoveE0Vy_xGyF"
        | "_$s7Combine9PublisherPAAE16removeDuplicates2byAA10PublishersO06RemoveD0Vy_xGSb6OutputQz_ALtc_tF" => {
            crate::entry_addr!(obuntu_combine_remove_duplicates)
        }
        "_$s7Combine9PublisherPAAE6filteryAA10PublishersO6FilterVy_xGSb6OutputQzcF"
        | "_$s7Combine10PublishersO6FilterV6filteryAEy_xGSb6OutputQzcF" => {
            crate::entry_addr!(obuntu_combine_filter)
        }
        // Tuple-producing multi-upstream operators (CombineLatest, Zip)
        "_$s7Combine10PublishersO0A6LatestVyAEy_xq_Gx_q_tcfC" => {
            crate::entry_addr!(obuntu_combine_latest_init_2)
        }
        "_$s7Combine10PublishersO0A7Latest3VyAEy_xq_q0_Gx_q_q0_tcfC" => {
            crate::entry_addr!(obuntu_combine_latest_init_3)
        }
        "_$s7Combine10PublishersO0A7Latest4VyAEy_xq_q0_q1_Gx_q_q0_q1_tcfC" => {
            crate::entry_addr!(obuntu_combine_latest_init_4)
        }
        "_$s7Combine9PublisherPAAE13combineLatestyAA10PublishersO0aD0Vy_xqd__Gqd__AaBRd__7FailureQyd__AJRtzlF" => {
            crate::entry_addr!(obuntu_combine_latest_2)
        }
        "_$s7Combine9PublisherPAAE13combineLatestyAA10PublishersO0A7Latest3Vy_xqd__qd_0_Gqd___qd_0_tAaBRd__AaBRd_0_7FailureQyd__AJRtzAJQyd_0_AKRSr0_lF" => {
            crate::entry_addr!(obuntu_combine_latest_3)
        }
        "_$s7Combine9PublisherPAAE13combineLatestyAA10PublishersO0A7Latest4Vy_xqd__qd_0_qd_1_Gqd___qd_0_qd_1_tAaBRd__AaBRd_0_AaBRd_1_7FailureQyd__AJRtzAJQyd_0_AKRSAJQyd_1_AMRSr1_lF" => {
            crate::entry_addr!(obuntu_combine_latest_4)
        }
        "_$s7Combine9PublisherPAAE13combineLatestyAA10PublishersO3MapVy_AF0aD0Vy_xqd__Gqd_0_Gqd___qd_0_6OutputQz_AMQyd__tctAaBRd__7FailureQyd__APRtzr0_lF" => {
            crate::entry_addr!(obuntu_combine_latest_2_map)
        }
        "_$s7Combine9PublisherPAAE3zipyAA10PublishersO3ZipVy_xqd__Gqd__AaBRd__7FailureQyd__AJRtzlF" => {
            crate::entry_addr!(obuntu_combine_zip_2)
        }
        // Same-output multi-upstream operators (Merge, Append, Prepend)
        "_$s7Combine10PublishersO5MergeVyAEy_xq_Gx_q_tcfC"
        | "_$s7Combine10PublishersO6Merge3VyAEy_xq_q0_Gx_q_q0_tcfC"
        | "_$s7Combine10PublishersO9MergeManyVyAEy_xGqd__c7ElementQyd__RszSTRd__lufC"
        | "_$s7Combine9PublisherPAAE5merge4withAA10PublishersO5MergeVy_xqd__Gqd___tAaBRd__7FailureQyd__AKRtz6OutputQyd__ANRtzlF"
        | "_$s7Combine9PublisherPAAE5merge4withAA10PublishersO9MergeManyVy_xGx_tF"
        | "_$s7Combine9PublisherPAAE5merge4with___AA10PublishersO6Merge5Vy_xqd__qd_0_qd_1_qd_2_Gqd___qd_0_qd_1_qd_2_tAaBRd__AaBRd_0_AaBRd_1_AaBRd_2_7FailureQyd__AKRtz6OutputQyd__ANRtzAKQyd_0_ALRSANQyd_0_AORSAKQyd_1_AQRSANQyd_1_ARRSAKQyd_2_ASRSANQyd_2_ATRSr2_lF"
        | "_$s7Combine9PublisherPAAE6appendyAA10PublishersO11ConcatenateVy_xqd__Gqd__AaBRd__7FailureQyd__AJRtz6OutputQyd__AMRtzlF"
        | "_$s7Combine9PublisherPAAE7prependyAA10PublishersO11ConcatenateVy_AF8SequenceVy_Say6OutputQzG7FailureQzGxGALd_tF"
        | "_$s7Combine9PublisherPAAE7prependyAA10PublishersO11ConcatenateVy_AF8SequenceVy_qd__7FailureQzGxGqd__STRd__7ElementQyd__6OutputRtzlF"
        | "_$s7Combine9PublisherPAAE7prependyAA10PublishersO11ConcatenateVy_qd__xGqd__AaBRd__7FailureQyd__AJRtz6OutputQyd__AMRtzlF" => {
            crate::entry_addr!(obuntu_combine_multi_struct)
        }
        // Class-returning operators (Share, Autoconnect, Multicast)
        "_$s7Combine9PublisherPAAE5shareAA10PublishersO5ShareCy_xGyF"
        | "_$s7Combine20ConnectablePublisherPAAE11autoconnectAA10PublishersO11AutoconnectCy_xGyF"
        | "_$s7Combine9PublisherPAAE9multicast7subjectAA10PublishersO9MulticastCy_xqd__Gqd___tAA7SubjectRd__7FailureQyd__ALRtz6OutputQyd__AORtzlF"
        | "_$s7Combine16AnySubscriberBoxCyACyxGxcfC" => {
            crate::entry_addr!(obuntu_combine_passthrough_class)
        }
        "_$s7Combine10PublishersO9MulticastC7connectAA11Cancellable_pyF" => {
            crate::entry_addr!(obuntu_combine_multicast_connect)
        }
        // Subscribers (sink, assign, receive)
        "_$s7Combine9PublisherPAAs5NeverO7FailureRtzrlE4sink12receiveValueAA14AnyCancellableCy6OutputQzc_tF" => {
            crate::entry_addr!(obuntu_combine_sink_value)
        }
        "_$s7Combine9PublisherPAAE4sink17receiveCompletion0D5ValueAA14AnyCancellableCyAA11SubscribersO0E0Oy_7FailureQzGc_y6OutputQzctF" => {
            crate::entry_addr!(obuntu_combine_sink_comp_value)
        }
        "_$s7Combine9PublisherPAAs5NeverO7FailureRtzrlE6assign2to2onAA14AnyCancellableCs24ReferenceWritableKeyPathCyqd__6OutputQzG_qd__tlF" => {
            crate::entry_addr!(obuntu_combine_assign_to_on)
        }
        "_$s7Combine9PublisherPAAs5NeverO7FailureRtzrlE6assign2toyAA9PublishedVABVy6OutputQz_Gz_tF" => {
            crate::entry_addr!(obuntu_combine_assign_to_published)
        }
        "_$s7Combine10PublishersO3MapV7receive10subscriberyqd___t5InputQyd__Rs_AA10SubscriberRd__7FailureQyd__AKRtzlF" => {
            crate::entry_addr!(obuntu_combine_receive_sub)
        }
        // Misc Combine
        "_$s7Combine11SubscribersO6DemandV9unlimitedAEvgZ" => crate::entry_addr!(obuntu_combine_demand_unlimited),
        "_$s7Combine06CustomA21IdentifierConvertibleP07combineC0AA0aC0VvgTj" => crate::entry_addr!(obuntu_combine_id),
        "_$s7Combine9SchedulerPAAE8schedule5after9tolerance_y0B8TimeTypeQz_AG_6StrideQZyyctF" => {
            crate::entry_addr!(obuntu_combine_scheduler_schedule)
        }
        "_$sSo17OS_dispatch_queueC7Combine9Scheduler8DispatchMc" => stdlib::make_conformance_desc(proto_scheduler(), 0, &[]),
        "_$s7Combine14AnyCancellableCyACxcAA0C0RzlufC"
        | "_$s7Combine14AnyCancellableCyACxcAA0C0Rzlufc" => crate::entry_addr!(obuntu_anycancellable_init_c),
        "_$s7Combine06CustomA21IdentifierConvertiblePAARlzCrlE07combineC0AA0aC0Vvg" => crate::entry_addr!(obuntu_combine_id),
        "_$s7Combine11SubscribersO6DemandV4noneAEvgZ" => crate::entry_addr!(obuntu_demand_none),
        "_$s7Combine11SubscribersO6DemandV2eeoiySbAE_AEtFZ" => crate::entry_addr!(obuntu_demand_eq),
        "_$s7Combine17AnySubscriberBaseC7receive10completionyAA11SubscribersO10CompletionOy_q_G_tFTj"
        | "_$s7Combine17AnySubscriberBaseC7receive12subscriptionyAA12Subscription_p_tFTj"
        | "_$s7Combine17AnySubscriberBaseC7receiveyAA11SubscribersO6DemandVxFTj" => crate::entry_addr!(obuntu_any_sub_base_recv),
        "_$s7Combine9SchedulerPAAE8scheduleyyyycF" => crate::entry_addr!(obuntu_combine_sched_run),
        "_$s7Combine9PublisherPAAE5merge4with_AA10PublishersO6Merge3Vy_xqd__qd_0_Gqd___qd_0_tAaBRd__AaBRd_0_7FailureQyd__AKRtz6OutputQyd__ANRtzAKQyd_0_ALRSANQyd_0_AORSr0_lF" => {
            crate::entry_addr!(obuntu_combine_multi_struct)
        }

        // Observation
        "_$s11Observation10ObservableMp" => proto_observable(),
        "_$s11Observation10ObservableTL" => desc::protocol_requirements_base(proto_observable()),
        "_$s11Observation0A9RegistrarVMa" => ma_obs_registrar as *const () as u64,
        "_$s11Observation0A9RegistrarVMn" => t_obs_registrar().0,
        "_$s11Observation0A9RegistrarVACycfC" => crate::entry_addr!(obuntu_obs_init),
        "_$s11Observation0A9RegistrarV6access_7keyPathyx_s03KeyE0Cyxq_GtAA10ObservableRzr0_lF" => crate::entry_addr!(obuntu_obs_access),
        "_$s11Observation0A9RegistrarV7willSet_7keyPathyx_s03KeyF0Cyxq_GtAA10ObservableRzr0_lF"
        | "_$s11Observation0A9RegistrarV7willSet_7keyPathyx_s03KeyE0Cyxq_GtAA10ObservableRzr0_lF" => {
            crate::entry_addr!(obuntu_obs_willset)
        }
        "_$s11Observation0A9RegistrarV6didSet_7keyPathyx_s03KeyF0Cyxq_GtAA10ObservableRzr0_lF"
        | "_$s11Observation0A9RegistrarV6didSet_7keyPathyx_s03KeyE0Cyxq_GtAA10ObservableRzr0_lF" => {
            crate::entry_addr!(obuntu_obs_didset)
        }
        "_$s11Observation0A9RegistrarV12withMutation2of7keyPath_q0_x_s03KeyG0Cyxq_Gq0_yKXEtKAA10ObservableRzr1_lF" => {
            crate::entry_addr!(obuntu_obs_with_mutation)
        }
        _ => return None,
    };
    Some(hit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publisher_box_metadata_layout_and_lifecycle() {
        super::super::ensure();
        let cmo_addr = resolve("_$s7Combine12PublisherBoxCMo").unwrap();
        let cmo = rd64(cmo_addr);
        assert_eq!(cmo, 80);

        let desc = resolve("_$s7Combine12PublisherBoxCMn").unwrap();
        let args = [stdlib::md_string(), 0u64];
        let resp = generic::swift_getGenericMetadata(0, args.as_ptr() as u64, desc);
        let md = resp.value;
        assert_ne!(md, 0);
        assert_eq!(rd64(md + cmo), stdlib::md_string());
        let field_off = rd64(md + cmo + 0x10);
        assert_eq!(field_off, 16);
        let inst_sz = metadata::class_instance_size(md) as usize;
        assert!(inst_sz >= 16 + metadata::size_of(stdlib::md_string()));

        // Allocate a PublisherBox<String>, initialize its stored `base`, and release it cleanly.
        let obj = heap::swift_allocObject(md, inst_sz, metadata::class_instance_align_mask(md) as usize);
        let (w0, w1) = stdlib::rust_to_string("a_long_combine_publisher_box_string_value");
        wr64(obj + field_off, w0);
        wr64(obj + field_off + 8, w1);
        heap::swift_release(obj);
    }
}
