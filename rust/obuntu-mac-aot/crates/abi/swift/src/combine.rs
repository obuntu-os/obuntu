//! Swift `Combine` overlay (`Published<Value>`, `ObservableObject`, `ObservableObjectPublisher`,
//! `PassthroughSubject`, `CurrentValueSubject`, `AnyPublisher`, `AnyCancellable`, `Just`, `Empty`,
//! `Publisher` operators, and `Publishers.*` metadata/conformance descriptors).

use crate::cast::SwiftKeyPathObject;
use crate::heap::{is_swift_allocated_object, swift_allocObject, swift_retain, SwiftHeapObject};
use crate::metadata::{
    alloc_nominal_descriptor, alloc_protocol_descriptor, alloc_type_metadata_with_vwt,
    make_class_existential_vwt, make_pod_vwt, metadata_size, register_mangled_type,
    swift_getGenericMetadata, MetadataResponse, NominalTypeDescriptor, ProtocolDescriptor,
    KIND_CLASS, KIND_STRUCT,
};
use crate::swiftcc::SwiftFrame;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

// --- Combine Runtime Subjects & Cancellables ---

#[derive(Clone, Copy)]
struct Subscriber {
    token: u64,
    callback: extern "C" fn(usize, usize),
    context: usize,
}

pub struct CombineSubject {
    pub is_current_value: bool,
    pub current_value: AtomicUsize,
    pub completed: AtomicBool,
    subscribers: Mutex<Vec<Subscriber>>,
}

pub struct CombineCancellable {
    subject: usize,
    token: u64,
    cancelled: AtomicBool,
}

static NEXT_SUB_TOKEN: AtomicU64 = AtomicU64::new(1);

pub extern "C" fn combine_passthrough_create() -> *mut CombineSubject {
    Box::into_raw(Box::new(CombineSubject {
        is_current_value: false,
        current_value: AtomicUsize::new(0),
        completed: AtomicBool::new(false),
        subscribers: Mutex::new(Vec::new()),
    }))
}

pub extern "C" fn combine_current_value_create(initial: usize) -> *mut CombineSubject {
    Box::into_raw(Box::new(CombineSubject {
        is_current_value: true,
        current_value: AtomicUsize::new(initial),
        completed: AtomicBool::new(false),
        subscribers: Mutex::new(Vec::new()),
    }))
}

pub extern "C" fn combine_current_value_get(subj: *const CombineSubject) -> usize {
    if subj.is_null() {
        0
    } else {
        unsafe { (*subj).current_value.load(Ordering::Acquire) }
    }
}

pub extern "C" fn combine_subject_subscribe(
    subj: *mut CombineSubject,
    callback: extern "C" fn(usize, usize),
    context: usize,
) -> *mut CombineCancellable {
    if subj.is_null() {
        return std::ptr::null_mut();
    }
    let s = unsafe { &*subj };
    let token = NEXT_SUB_TOKEN.fetch_add(1, Ordering::Relaxed);
    if !s.completed.load(Ordering::Acquire) {
        s.subscribers.lock().unwrap().push(Subscriber {
            token,
            callback,
            context,
        });
        if s.is_current_value {
            callback(s.current_value.load(Ordering::Acquire), context);
        }
    }
    Box::into_raw(Box::new(CombineCancellable {
        subject: subj as usize,
        token,
        cancelled: AtomicBool::new(false),
    }))
}

pub extern "C" fn combine_subject_send(subj: *mut CombineSubject, value: usize) {
    if subj.is_null() {
        return;
    }
    let s = unsafe { &*subj };
    if s.completed.load(Ordering::Acquire) {
        return;
    }
    if s.is_current_value {
        s.current_value.store(value, Ordering::Release);
    }
    let subs: Vec<Subscriber> = s.subscribers.lock().unwrap().clone();
    for sub in subs {
        (sub.callback)(value, sub.context);
    }
}

pub extern "C" fn combine_subject_finish(subj: *mut CombineSubject) {
    if subj.is_null() {
        return;
    }
    let s = unsafe { &*subj };
    s.completed.store(true, Ordering::Release);
    s.subscribers.lock().unwrap().clear();
}

pub extern "C" fn combine_cancellable_cancel(cancel: *mut CombineCancellable) {
    if cancel.is_null() {
        return;
    }
    let c = unsafe { &*cancel };
    if !c.cancelled.swap(true, Ordering::AcqRel) && c.subject != 0 {
        let s = unsafe { &*(c.subject as *const CombineSubject) };
        s.subscribers
            .lock()
            .unwrap()
            .retain(|sub| sub.token != c.token);
    }
}

pub extern "C" fn combine_cancellable_release(cancel: *mut CombineCancellable) {
    if !cancel.is_null() {
        combine_cancellable_cancel(cancel);
        unsafe {
            drop(Box::from_raw(cancel));
        }
    }
}

pub extern "C" fn combine_subject_release(subj: *mut CombineSubject) {
    if !subj.is_null() {
        unsafe {
            drop(Box::from_raw(subj));
        }
    }
}

// --- Swift Heap Object Layouts for Combine Classes & Published<T> ---

#[inline]
fn valid_ptr(addr: u64) -> bool {
    addr >= 0x10000 && addr < 0x0000_8000_0000_0000
}

const PUBLISHED_BOX_MAGIC: u64 = 0x5055_424c_424f_5831; // "PUBLBOX1"

static KNOWN_COMBINE_BOXES: OnceLock<Mutex<HashSet<usize>>> = OnceLock::new();

fn register_combine_box(ptr: usize) {
    if ptr != 0 {
        KNOWN_COMBINE_BOXES
            .get_or_init(|| Mutex::new(HashSet::new()))
            .lock()
            .unwrap()
            .insert(ptr);
    }
}

fn is_known_combine_box(addr: u64) -> bool {
    if !valid_ptr(addr) || (addr & 7) != 0 {
        return false;
    }
    KNOWN_COMBINE_BOXES
        .get()
        .is_some_and(|m| m.lock().unwrap().contains(&(addr as usize)))
}

/// Heap-allocated backing box stored in word 0 of `Published<Value>` (16-byte struct).
#[repr(C)]
pub struct PublishedBox {
    pub magic: u64,
    pub value_meta: *const c_void,
    pub value_size: usize,
    pub value_ptr: *mut u8,
    pub subject: *mut CombineSubject,
}

impl PublishedBox {
    fn alloc_with_value(val_ptr: *const u8, value_meta: *const c_void) -> *mut Self {
        let sz = if valid_ptr(value_meta as u64) {
            metadata_size(value_meta).clamp(1, 65536)
        } else {
            8
        };
        let mut buf = vec![0u8; sz].into_boxed_slice();
        if valid_ptr(val_ptr as u64) {
            unsafe {
                std::ptr::copy_nonoverlapping(val_ptr, buf.as_mut_ptr(), sz);
            }
        }
        let raw_buf = Box::into_raw(buf) as *mut u8;
        let ptr = Box::into_raw(Box::new(PublishedBox {
            magic: PUBLISHED_BOX_MAGIC,
            value_meta,
            value_size: sz,
            value_ptr: raw_buf,
            subject: combine_passthrough_create(),
        }));
        register_combine_box(ptr as usize);
        ptr
    }

    fn write_value(&mut self, src: *const u8) {
        if valid_ptr(src as u64) && !self.value_ptr.is_null() && self.value_size > 0 {
            unsafe {
                std::ptr::copy_nonoverlapping(src, self.value_ptr, self.value_size);
            }
        }
        combine_subject_send(self.subject, self.value_ptr as usize);
        notify_published_change();
    }

    fn read_value(&self, dst: *mut u8) {
        if valid_ptr(dst as u64) && !self.value_ptr.is_null() && self.value_size > 0 {
            crate::metadata::vwt_copy_or_take(
                dst as *mut c_void,
                self.value_ptr as *mut c_void,
                self.value_meta,
                false,
            );
        }
    }
}

/// Heap object layout for `PassthroughSubject`, `CurrentValueSubject`, and `ObservableObjectPublisher`.
#[repr(C)]
pub struct CombineSubjectObject {
    pub isa: *const c_void,
    pub refcounts: usize,
    pub subject: *mut CombineSubject,
    pub value_box: *mut PublishedBox,
    pub send_count: u64,
    pub _pad: u64,
}

/// Heap object layout for `Combine.AnyCancellable`.
#[repr(C)]
pub struct AnyCancellableObject {
    pub isa: *const c_void,
    pub refcounts: usize,
    pub cancellable: *mut CombineCancellable,
    pub cancelled: u64,
    pub cancel_fn: u64,
    pub cancel_ctx: u64,
}

const KVO_PUBLISHER_MAGIC: u64 = 0x4b56_4f50_5542_3031; // "KVOPUB01"

/// Heap-allocated backing box stored in word 0 of `NSObject.KeyValueObservingPublisher`
/// and `NotificationCenter.Publisher` (16-byte publisher value types).
#[repr(C)]
pub struct KvoPublisherBox {
    pub magic: u64,
    pub object: usize,
    pub key_path_or_name: usize,
    pub options: usize,
    pub subject: *mut CombineSubject,
}

impl KvoPublisherBox {
    fn alloc(object: usize, key_path_or_name: usize, options: usize) -> *mut Self {
        let ptr = Box::into_raw(Box::new(Self {
            magic: KVO_PUBLISHER_MAGIC,
            object,
            key_path_or_name,
            options,
            subject: combine_passthrough_create(),
        }));
        register_combine_box(ptr as usize);
        ptr
    }
}

/// Heap object layout for `Foundation.NSKeyValueObservation`.
#[repr(C)]
pub struct KvoObservationObject {
    pub isa: *const c_void,
    pub refcounts: usize,
    pub object: usize,
    pub key_path: usize,
    pub options: usize,
    pub invalidated: AtomicBool,
}

static OBSERVABLE_PUBLISHERS: OnceLock<Mutex<HashMap<usize, usize>>> = OnceLock::new();
static ENCLOSING_PUBLISHED: OnceLock<Mutex<HashMap<(usize, usize), usize>>> = OnceLock::new();

fn observable_publishers() -> &'static Mutex<HashMap<usize, usize>> {
    OBSERVABLE_PUBLISHERS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn enclosing_published() -> &'static Mutex<HashMap<(usize, usize), usize>> {
    ENCLOSING_PUBLISHED.get_or_init(|| Mutex::new(HashMap::new()))
}

// --- Combine Type Metadata & Protocol Descriptors ---

#[derive(Clone, Copy)]
pub struct CombineTypeRecord {
    pub meta: *const c_void,
    pub desc: *const NominalTypeDescriptor,
}

unsafe impl Sync for CombineTypeRecord {}
unsafe impl Send for CombineTypeRecord {}

fn alloc_combine_class_metadata(
    desc: *const NominalTypeDescriptor,
    inst_size: usize,
) -> *const c_void {
    // Full 64-bit Darwin TargetClassMetadata (8B VWT at -8 + 0x80B class metadata)
    // so guest `movl 0x30(%rax), %esi; movzwl 0x34(%rax), %edx; call _swift_allocObject` works!
    let words = 1 + (0x80 / std::mem::size_of::<usize>());
    let mut buf = vec![0usize; words].into_boxed_slice();
    buf[0] = make_class_existential_vwt(8) as usize;
    let raw = Box::into_raw(buf) as *mut usize;
    let meta = unsafe { raw.add(1) as *mut u8 };
    unsafe {
        *(meta.add(0x00) as *mut usize) = KIND_CLASS;
        *(meta.add(0x08) as *mut usize) = 0;
        *(meta.add(0x20) as *mut usize) = 0x2; // Swift class bit
        *(meta.add(0x30) as *mut u32) = inst_size as u32;
        *(meta.add(0x34) as *mut u16) = 7;
        *(meta.add(0x38) as *mut u32) = 0x80;
        *(meta.add(0x40) as *mut usize) = desc as usize;
    }
    meta as *const c_void
}

fn make_combine_type(
    mangled: &str,
    name: &'static str,
    kind: usize,
    size: usize,
) -> CombineTypeRecord {
    let flags = if kind == KIND_CLASS { 0x0000_0050 } else { 0x0000_0051 };
    let desc = alloc_nominal_descriptor(flags, name);
    let meta = if kind == KIND_CLASS {
        alloc_combine_class_metadata(desc, size)
    } else {
        let vwt = make_pod_vwt(size, 8);
        alloc_type_metadata_with_vwt(vwt, kind, desc as *const c_void, 0, 0)
    };
    register_mangled_type(mangled, meta);
    CombineTypeRecord { meta, desc }
}

pub struct CombineTypes {
    pub p_observable_object: *const ProtocolDescriptor,
    pub p_publisher: *const ProtocolDescriptor,
    pub p_subject: *const ProtocolDescriptor,
    pub p_cancellable: *const ProtocolDescriptor,
    pub p_scheduler: *const ProtocolDescriptor,
    pub p_top_level_decoder: *const ProtocolDescriptor,
    pub p_top_level_encoder: *const ProtocolDescriptor,
    pub p_subscriber: *const ProtocolDescriptor,
    pub p_subscription: *const ProtocolDescriptor,
    pub p_connectable_publisher: *const ProtocolDescriptor,
    pub p_custom_combine_id: *const ProtocolDescriptor,
    pub p_sched_interval_conv: *const ProtocolDescriptor,
    pub t_passthrough: CombineTypeRecord,
    pub t_current_value: CombineTypeRecord,
    pub t_any_cancellable: CombineTypeRecord,
    pub t_any_publisher: CombineTypeRecord,
    pub t_published: CombineTypeRecord,
    pub t_published_publisher: CombineTypeRecord,
    pub t_observable_object_publisher: CombineTypeRecord,
    pub t_just: CombineTypeRecord,
    pub t_empty: CombineTypeRecord,
    pub t_async_publisher: CombineTypeRecord,
    pub t_async_publisher_iter: CombineTypeRecord,
    pub t_kvo_publisher: CombineTypeRecord,
    pub t_notif_publisher: CombineTypeRecord,
    pub t_kvo_observation: CombineTypeRecord,
    pub t_kvo_observed_change: CombineTypeRecord,
    pub t_publishers_enum: CombineTypeRecord,
    pub t_demand: CombineTypeRecord,
    pub t_any_subscriber: CombineTypeRecord,
    pub t_any_subscriber_box: CombineTypeRecord,
    pub publishers_map: CombineTypeRecord,
    pub publishers_compact_map: CombineTypeRecord,
    pub publishers_filter: CombineTypeRecord,
    pub publishers_combine_latest: CombineTypeRecord,
    pub publishers_combine_latest3: CombineTypeRecord,
    pub publishers_combine_latest4: CombineTypeRecord,
    pub publishers_merge: CombineTypeRecord,
    pub publishers_merge3: CombineTypeRecord,
    pub publishers_merge_many: CombineTypeRecord,
    pub publishers_concatenate: CombineTypeRecord,
    pub publishers_sequence: CombineTypeRecord,
    pub publishers_handle_events: CombineTypeRecord,
    pub publishers_scan: CombineTypeRecord,
    pub publishers_switch_to_latest: CombineTypeRecord,
    pub publishers_remove_duplicates: CombineTypeRecord,
    pub publishers_delay: CombineTypeRecord,
    pub publishers_first: CombineTypeRecord,
    pub publishers_first_where: CombineTypeRecord,
    pub publishers_output: CombineTypeRecord,
    pub publishers_map_key_path: CombineTypeRecord,
    pub publishers_drop: CombineTypeRecord,
    pub publishers_debounce: CombineTypeRecord,
    pub publishers_throttle: CombineTypeRecord,
    pub publishers_timeout: CombineTypeRecord,
    pub publishers_receive_on: CombineTypeRecord,
    pub publishers_subscribe_on: CombineTypeRecord,
    pub publishers_flat_map: CombineTypeRecord,
}

unsafe impl Sync for CombineTypes {}
unsafe impl Send for CombineTypes {}

static COMBINE_TYPES: OnceLock<CombineTypes> = OnceLock::new();

pub fn combine_types() -> &'static CombineTypes {
    COMBINE_TYPES.get_or_init(|| {
        let subj_sz = std::mem::size_of::<CombineSubjectObject>();
        let canc_sz = std::mem::size_of::<AnyCancellableObject>();
        let obs_sz = std::mem::size_of::<KvoObservationObject>();
        CombineTypes {
            p_observable_object: alloc_protocol_descriptor("ObservableObject", 2),
            p_publisher: alloc_protocol_descriptor("Publisher", 3),
            p_subject: alloc_protocol_descriptor("Subject", 4),
            p_cancellable: alloc_protocol_descriptor("Cancellable", 1),
            p_scheduler: alloc_protocol_descriptor("Scheduler", 6),
            p_top_level_decoder: alloc_protocol_descriptor("TopLevelDecoder", 2),
            p_top_level_encoder: alloc_protocol_descriptor("TopLevelEncoder", 2),
            p_subscriber: alloc_protocol_descriptor("Subscriber", 5),
            p_subscription: alloc_protocol_descriptor("Subscription", 3),
            p_connectable_publisher: alloc_protocol_descriptor("ConnectablePublisher", 2),
            p_custom_combine_id: alloc_protocol_descriptor("CustomCombineIdentifierConvertible", 1),
            p_sched_interval_conv: alloc_protocol_descriptor("SchedulerTimeIntervalConvertible", 5),
            t_passthrough: make_combine_type("7Combine18PassthroughSubjectC", "PassthroughSubject", KIND_CLASS, subj_sz),
            t_current_value: make_combine_type("7Combine19CurrentValueSubjectC", "CurrentValueSubject", KIND_CLASS, subj_sz),
            t_any_cancellable: make_combine_type("7Combine14AnyCancellableC", "AnyCancellable", KIND_CLASS, canc_sz),
            t_any_publisher: {
                // On Darwin Swift 5 ABI, `AnyPublisher<Output, Failure>` is a 1-word (8B) struct
                // wrapping `AnyPublisherBoxBase` (a retainable SwiftHeapObject, xi = 0x7fffffff),
                // returned directly in x0/rax (NO x8/rax sret!).
                let desc = alloc_nominal_descriptor(0x0000_0051, "AnyPublisher");
                let vwt = make_class_existential_vwt(8);
                let meta = alloc_type_metadata_with_vwt(vwt, KIND_STRUCT, desc as *const c_void, 0, 0);
                register_mangled_type("7Combine12AnyPublisherV", meta);
                CombineTypeRecord { meta, desc }
            },
            t_published: make_combine_type("7Combine9PublishedV", "Published", KIND_STRUCT, 16),
            t_published_publisher: make_combine_type("7Combine9PublishedV9PublisherV", "Published.Publisher", KIND_STRUCT, 16),
            t_observable_object_publisher: make_combine_type("7Combine25ObservableObjectPublisherC", "ObservableObjectPublisher", KIND_CLASS, subj_sz),
            t_just: make_combine_type("7Combine4JustV", "Just", KIND_STRUCT, 16),
            t_empty: make_combine_type("7Combine5EmptyV", "Empty", KIND_STRUCT, 16),
            t_async_publisher: make_combine_type("7Combine14AsyncPublisherV", "AsyncPublisher", KIND_STRUCT, 16),
            t_async_publisher_iter: make_combine_type("7Combine14AsyncPublisherV8IteratorV", "AsyncPublisher.Iterator", KIND_STRUCT, 16),
            t_kvo_publisher: make_combine_type("So8NSObjectC10FoundationE26KeyValueObservingPublisherV", "KeyValueObservingPublisher", KIND_STRUCT, 16),
            t_notif_publisher: make_combine_type("So20NSNotificationCenterC10FoundationE9PublisherV", "NotificationCenter.Publisher", KIND_STRUCT, 16),
            t_kvo_observation: make_combine_type("10Foundation21NSKeyValueObservationC", "NSKeyValueObservation", KIND_CLASS, obs_sz),
            t_kvo_observed_change: make_combine_type("10Foundation24NSKeyValueObservedChangeV", "NSKeyValueObservedChange", KIND_STRUCT, 32),
            t_publishers_enum: make_combine_type("7Combine10PublishersO", "Publishers", KIND_STRUCT, 0),
            t_demand: make_combine_type("7Combine11SubscribersO6DemandV", "Subscribers.Demand", KIND_STRUCT, 8),
            t_any_subscriber: make_combine_type("7Combine13AnySubscriberV", "AnySubscriber", KIND_STRUCT, 16),
            t_any_subscriber_box: make_combine_type("7Combine16AnySubscriberBoxC", "AnySubscriberBox", KIND_CLASS, 32),
            publishers_map: make_combine_type("7Combine10PublishersO3MapV", "Publishers.Map", KIND_STRUCT, 16),
            publishers_compact_map: make_combine_type("7Combine10PublishersO10CompactMapV", "Publishers.CompactMap", KIND_STRUCT, 16),
            publishers_filter: make_combine_type("7Combine10PublishersO6FilterV", "Publishers.Filter", KIND_STRUCT, 16),
            publishers_combine_latest: make_combine_type("7Combine10PublishersO13CombineLatestV", "Publishers.CombineLatest", KIND_STRUCT, 16),
            publishers_combine_latest3: make_combine_type("7Combine10PublishersO14CombineLatest3V", "Publishers.CombineLatest3", KIND_STRUCT, 16),
            publishers_combine_latest4: make_combine_type("7Combine10PublishersO14CombineLatest4V", "Publishers.CombineLatest4", KIND_STRUCT, 16),
            publishers_merge: make_combine_type("7Combine10PublishersO5MergeV", "Publishers.Merge", KIND_STRUCT, 16),
            publishers_merge3: make_combine_type("7Combine10PublishersO6Merge3V", "Publishers.Merge3", KIND_STRUCT, 16),
            publishers_merge_many: make_combine_type("7Combine10PublishersO9MergeManyV", "Publishers.MergeMany", KIND_STRUCT, 16),
            publishers_concatenate: make_combine_type("7Combine10PublishersO11ConcatenateV", "Publishers.Concatenate", KIND_STRUCT, 16),
            publishers_sequence: make_combine_type("7Combine10PublishersO8SequenceV", "Publishers.Sequence", KIND_STRUCT, 16),
            publishers_handle_events: make_combine_type("7Combine10PublishersO12HandleEventsV", "Publishers.HandleEvents", KIND_STRUCT, 16),
            publishers_scan: make_combine_type("7Combine10PublishersO4ScanV", "Publishers.Scan", KIND_STRUCT, 16),
            publishers_switch_to_latest: make_combine_type("7Combine10PublishersO14SwitchToLatestV", "Publishers.SwitchToLatest", KIND_STRUCT, 16),
            publishers_remove_duplicates: make_combine_type("7Combine10PublishersO16RemoveDuplicatesV", "Publishers.RemoveDuplicates", KIND_STRUCT, 16),
            publishers_delay: make_combine_type("7Combine10PublishersO5DelayV", "Publishers.Delay", KIND_STRUCT, 16),
            publishers_first: make_combine_type("7Combine10PublishersO5FirstV", "Publishers.First", KIND_STRUCT, 16),
            publishers_first_where: make_combine_type("7Combine10PublishersO10FirstWhereV", "Publishers.FirstWhere", KIND_STRUCT, 16),
            publishers_output: make_combine_type("7Combine10PublishersO6OutputV", "Publishers.Output", KIND_STRUCT, 16),
            publishers_map_key_path: make_combine_type("7Combine10PublishersO10MapKeyPathV", "Publishers.MapKeyPath", KIND_STRUCT, 16),
            publishers_drop: make_combine_type("7Combine10PublishersO4DropV", "Publishers.Drop", KIND_STRUCT, 16),
            publishers_debounce: make_combine_type("7Combine10PublishersO8DebounceV", "Publishers.Debounce", KIND_STRUCT, 16),
            publishers_throttle: make_combine_type("7Combine10PublishersO8ThrottleV", "Publishers.Throttle", KIND_STRUCT, 16),
            publishers_timeout: make_combine_type("7Combine10PublishersO7TimeoutV", "Publishers.Timeout", KIND_STRUCT, 16),
            publishers_receive_on: make_combine_type("7Combine10PublishersO9ReceiveOnV", "Publishers.ReceiveOn", KIND_STRUCT, 16),
            publishers_subscribe_on: make_combine_type("7Combine10PublishersO11SubscribeOnV", "Publishers.SubscribeOn", KIND_STRUCT, 16),
            publishers_flat_map: make_combine_type("7Combine10PublishersO7FlatMapV", "Publishers.FlatMap", KIND_STRUCT, 16),
        }
    })
}

pub extern "C" fn combine_passthrough_meta_accessor(_req: usize) -> MetadataResponse {
    MetadataResponse { value: combine_types().t_passthrough.meta, state: 0 }
}

pub extern "C" fn combine_current_value_meta_accessor(_req: usize) -> MetadataResponse {
    MetadataResponse { value: combine_types().t_current_value.meta, state: 0 }
}

pub extern "C" fn combine_cancellable_meta_accessor(_req: usize) -> MetadataResponse {
    MetadataResponse { value: combine_types().t_any_cancellable.meta, state: 0 }
}

pub extern "C" fn combine_any_publisher_meta_accessor(
    _req: usize,
    out_meta: *const c_void,
    fail_meta: *const c_void,
) -> MetadataResponse {
    if out_meta.is_null() {
        return MetadataResponse { value: combine_types().t_any_publisher.meta, state: 0 };
    }
    static ANY_PUB_CACHE: OnceLock<Mutex<HashMap<(usize, usize), usize>>> = OnceLock::new();
    let cache = ANY_PUB_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key = (out_meta as usize, fail_meta as usize);
    let mut guard = cache.lock().unwrap();
    let meta = *guard.entry(key).or_insert_with(|| {
        let vwt = make_class_existential_vwt(8);
        alloc_type_metadata_with_vwt(
            vwt,
            KIND_STRUCT,
            combine_types().t_any_publisher.desc as *const c_void,
            out_meta as usize,
            fail_meta as usize,
        ) as usize
    });
    MetadataResponse { value: meta as *const c_void, state: 0 }
}

pub extern "C" fn combine_published_meta_accessor(
    req: usize,
    value_meta: *const c_void,
) -> MetadataResponse {
    if value_meta.is_null() {
        return MetadataResponse { value: combine_types().t_published.meta, state: 0 };
    }
    let args = [value_meta, std::ptr::null()];
    swift_getGenericMetadata(req, args.as_ptr(), combine_types().t_published.desc as *const c_void)
}

pub extern "C" fn combine_published_publisher_meta_accessor(
    req: usize,
    value_meta: *const c_void,
) -> MetadataResponse {
    if value_meta.is_null() {
        return MetadataResponse { value: combine_types().t_published_publisher.meta, state: 0 };
    }
    let args = [value_meta, std::ptr::null()];
    swift_getGenericMetadata(req, args.as_ptr(), combine_types().t_published_publisher.desc as *const c_void)
}

pub extern "C" fn combine_observable_object_publisher_meta_accessor(_req: usize) -> MetadataResponse {
    MetadataResponse { value: combine_types().t_observable_object_publisher.meta, state: 0 }
}

pub extern "C" fn combine_just_meta_accessor(req: usize, out_meta: *const c_void) -> MetadataResponse {
    if out_meta.is_null() {
        return MetadataResponse { value: combine_types().t_just.meta, state: 0 };
    }
    let args = [out_meta, std::ptr::null()];
    swift_getGenericMetadata(req, args.as_ptr(), combine_types().t_just.desc as *const c_void)
}

pub extern "C" fn combine_empty_meta_accessor(
    req: usize,
    out_meta: *const c_void,
    fail_meta: *const c_void,
) -> MetadataResponse {
    if out_meta.is_null() {
        return MetadataResponse { value: combine_types().t_empty.meta, state: 0 };
    }
    let args = [out_meta, fail_meta];
    swift_getGenericMetadata(req, args.as_ptr(), combine_types().t_empty.desc as *const c_void)
}

macro_rules! def_pub_ma {
    ($fn_name:ident, $field:ident) => {
        pub extern "C" fn $fn_name(req: usize, a0: *const c_void, a1: *const c_void) -> MetadataResponse {
            if a0.is_null() {
                return MetadataResponse { value: combine_types().$field.meta, state: 0 };
            }
            let args = [a0, a1];
            swift_getGenericMetadata(req, args.as_ptr(), combine_types().$field.desc as *const c_void)
        }
    };
}

def_pub_ma!(ma_pub_map, publishers_map);
def_pub_ma!(ma_pub_compact_map, publishers_compact_map);
def_pub_ma!(ma_pub_filter, publishers_filter);
def_pub_ma!(ma_pub_combine_latest, publishers_combine_latest);
def_pub_ma!(ma_pub_combine_latest3, publishers_combine_latest3);
def_pub_ma!(ma_pub_combine_latest4, publishers_combine_latest4);
def_pub_ma!(ma_pub_merge, publishers_merge);
def_pub_ma!(ma_pub_merge3, publishers_merge3);
def_pub_ma!(ma_pub_merge_many, publishers_merge_many);
def_pub_ma!(ma_pub_concatenate, publishers_concatenate);
def_pub_ma!(ma_pub_sequence, publishers_sequence);
def_pub_ma!(ma_pub_handle_events, publishers_handle_events);
def_pub_ma!(ma_pub_scan, publishers_scan);
def_pub_ma!(ma_pub_switch_to_latest, publishers_switch_to_latest);
def_pub_ma!(ma_kvo_publisher, t_kvo_publisher);
def_pub_ma!(ma_kvo_observed_change, t_kvo_observed_change);
def_pub_ma!(ma_any_subscriber, t_any_subscriber);
def_pub_ma!(ma_any_subscriber_box, t_any_subscriber_box);

pub extern "C" fn ma_notif_publisher(_req: usize) -> MetadataResponse {
    MetadataResponse { value: combine_types().t_notif_publisher.meta, state: 0 }
}

pub extern "C" fn ma_kvo_observation(_req: usize) -> MetadataResponse {
    MetadataResponse { value: combine_types().t_kvo_observation.meta, state: 0 }
}

pub extern "C" fn ma_demand(_req: usize) -> MetadataResponse {
    MetadataResponse { value: combine_types().t_demand.meta, state: 0 }
}
def_pub_ma!(ma_pub_remove_duplicates, publishers_remove_duplicates);
def_pub_ma!(ma_pub_delay, publishers_delay);
def_pub_ma!(ma_pub_first, publishers_first);
def_pub_ma!(ma_pub_first_where, publishers_first_where);
def_pub_ma!(ma_pub_output, publishers_output);
def_pub_ma!(ma_pub_map_key_path, publishers_map_key_path);
def_pub_ma!(ma_pub_drop, publishers_drop);
def_pub_ma!(ma_pub_debounce, publishers_debounce);
def_pub_ma!(ma_pub_throttle, publishers_throttle);
def_pub_ma!(ma_pub_timeout, publishers_timeout);
def_pub_ma!(ma_pub_receive_on, publishers_receive_on);
def_pub_ma!(ma_pub_subscribe_on, publishers_subscribe_on);
def_pub_ma!(ma_pub_flat_map, publishers_flat_map);

// --- Helper Allocators for Combine Swift Heap Objects ---

fn init_subject_object(
    obj: *mut CombineSubjectObject,
    is_current: bool,
    val_ptr: *const u8,
    val_meta: *const c_void,
) {
    if !valid_ptr(obj as u64) {
        return;
    }
    let subj = if is_current {
        combine_current_value_create(0)
    } else {
        combine_passthrough_create()
    };
    let vbox = if is_current {
        PublishedBox::alloc_with_value(val_ptr, val_meta)
    } else {
        std::ptr::null_mut()
    };
    unsafe {
        (*obj).subject = subj;
        (*obj).value_box = vbox;
        (*obj).send_count = 0;
        (*obj)._pad = 0;
    }
}

fn alloc_subject_object(
    meta: *const c_void,
    is_current: bool,
    val_ptr: *const u8,
    val_meta: *const c_void,
) -> *mut CombineSubjectObject {
    let obj = swift_allocObject(
        meta,
        std::mem::size_of::<CombineSubjectObject>(),
        std::mem::align_of::<CombineSubjectObject>() - 1,
    ) as *mut CombineSubjectObject;
    init_subject_object(obj, is_current, val_ptr, val_meta);
    obj
}

fn alloc_cancellable_object(canc: *mut CombineCancellable) -> *mut AnyCancellableObject {
    let obj = swift_allocObject(
        combine_types().t_any_cancellable.meta,
        std::mem::size_of::<AnyCancellableObject>(),
        std::mem::align_of::<AnyCancellableObject>() - 1,
    ) as *mut AnyCancellableObject;
    if !obj.is_null() {
        unsafe {
            (*obj).cancellable = canc;
            (*obj).cancelled = 0;
            (*obj).cancel_fn = 0;
            (*obj).cancel_ctx = 0;
        }
    }
    obj
}

fn alloc_kvo_observation(object: usize, key_path: usize, options: usize) -> *mut KvoObservationObject {
    let obj = swift_allocObject(
        combine_types().t_kvo_observation.meta,
        std::mem::size_of::<KvoObservationObject>(),
        std::mem::align_of::<KvoObservationObject>() - 1,
    ) as *mut KvoObservationObject;
    if !obj.is_null() {
        unsafe {
            (*obj).object = object;
            (*obj).key_path = key_path;
            (*obj).options = options;
            (*obj).invalidated = AtomicBool::new(false);
        }
    }
    obj
}

/// Extract the underlying `CombineSubject*` (if any) from a publisher handle or 16-byte struct.
fn extract_publisher_subject(raw: u64) -> *mut CombineSubject {
    if !valid_ptr(raw) || (raw & 7) != 0 {
        return std::ptr::null_mut();
    }
    if is_known_combine_box(raw) {
        let word0 = unsafe { *(raw as *const u64) };
        if word0 == KVO_PUBLISHER_MAGIC {
            return unsafe { (*(raw as *const KvoPublisherBox)).subject };
        }
        if word0 == PUBLISHED_BOX_MAGIC {
            return unsafe { (*(raw as *const PublishedBox)).subject };
        }
    }
    let word0 = unsafe { *(raw as *const u64) };
    if is_known_combine_box(word0) {
        let inner0 = unsafe { *(word0 as *const u64) };
        if inner0 == KVO_PUBLISHER_MAGIC {
            return unsafe { (*(word0 as *const KvoPublisherBox)).subject };
        }
        if inner0 == PUBLISHED_BOX_MAGIC {
            return unsafe { (*(word0 as *const PublishedBox)).subject };
        }
    }
    let ct = combine_types();
    if is_swift_allocated_object(raw as *const c_void)
        && (word0 == ct.t_passthrough.meta as u64
            || word0 == ct.t_current_value.meta as u64
            || word0 == ct.t_observable_object_publisher.meta as u64)
    {
        return unsafe { (*(raw as *const CombineSubjectObject)).subject };
    }
    if is_swift_allocated_object(word0 as *const c_void) {
        let inner_isa = unsafe { *(word0 as *const u64) };
        if inner_isa == ct.t_passthrough.meta as u64
            || inner_isa == ct.t_current_value.meta as u64
            || inner_isa == ct.t_observable_object_publisher.meta as u64
        {
            return unsafe { (*(word0 as *const CombineSubjectObject)).subject };
        }
    }
    std::ptr::null_mut()
}

/// Try to extract a class stored-property byte offset from a Swift `KeyPath` object's pattern.
fn try_keypath_class_field_offset(kp_raw: u64) -> Option<usize> {
    if !valid_ptr(kp_raw) {
        return None;
    }
    let kp = unsafe { &*(kp_raw as *const SwiftKeyPathObject) };
    let pat = kp.pattern as usize;
    if !valid_ptr(pat as u64) {
        return None;
    }
    let comp_hdr = unsafe { *((pat + 0x14) as *const u32) };
    let kind = (comp_hdr >> 24) & 0x3f;
    // Kind 0x01 (struct) or 0x03 (class) stored property
    if kind == 1 || kind == 3 {
        let payload = (comp_hdr & 0x00ff_ffff) as usize;
        if payload < 0x00ff_fffe {
            return Some(payload);
        } else if payload == 0x00ff_ffff {
            let off = unsafe { *((pat + 0x18) as *const u32) } as usize;
            return Some(off);
        }
    }
    None
}

fn resolve_enclosing_published_box(
    enclosing: u64,
    storage_kp: u64,
    value_meta: *const c_void,
) -> *mut PublishedBox {
    // 1. Check direct class stored property offset via storage KeyPath
    if valid_ptr(enclosing) {
        if let Some(off) = try_keypath_class_field_offset(storage_kp) {
            if off >= 16 && off < 4096 {
                let slot = (enclosing as usize + off) as *mut [u64; 2];
                let candidate = unsafe { (*slot)[0] };
                if is_known_combine_box(candidate) {
                    let b = candidate as *mut PublishedBox;
                    if unsafe { (*b).magic } == PUBLISHED_BOX_MAGIC {
                        return b;
                    }
                }
                let created = PublishedBox::alloc_with_value(std::ptr::null(), value_meta);
                unsafe {
                    (*slot)[0] = created as u64;
                    (*slot)[1] = value_meta as u64;
                }
                return created;
            }
        }
    }
    // 2. Fallback table keyed by (enclosing_instance, storage_kp)
    let mut map = enclosing_published().lock().unwrap();
    let entry = map
        .entry((enclosing as usize, storage_kp as usize))
        .or_insert_with(|| PublishedBox::alloc_with_value(std::ptr::null(), value_meta) as usize);
    *entry as *mut PublishedBox
}

// --- `swiftcc` Bodies ---

/// `Published<Value>.init(initialValue:)` (`_$s7Combine9PublishedV12initialValueACyxGx_tcfC`):
/// Verified in Sketch `0x100401db4..0x100401dbb`:
///   `rax` (`f.indirect`) = `*mut Published<T>` (16B output),
///   `rdi` (`f.arg(0)`) = `*const T` (`&initialValue`),
///   `rsi` (`f.arg(1)`) = `T` metadata.
extern "C" fn body_published_init(f: &mut SwiftFrame) {
    let val_ptr = f.arg(0) as *const u8;
    let val_meta = f.arg(1) as *const c_void;
    let pbox = PublishedBox::alloc_with_value(val_ptr, val_meta);
    if valid_ptr(f.indirect) {
        unsafe {
            let out = f.indirect as *mut [u64; 2];
            (*out)[0] = pbox as u64;
            (*out)[1] = val_meta as u64;
        }
    }
    f.ret2(pbox as u64, val_meta as u64);
}

extern "C" fn body_published_projected_get(f: &mut SwiftFrame) {
    let (mut pbox_u64, mut val_meta) = if valid_ptr(f.self_) && (f.self_ & 7) == 0 {
        unsafe {
            let s = f.self_ as *const [u64; 2];
            ((*s)[0], (*s)[1])
        }
    } else {
        (0, 0)
    };
    if !is_known_combine_box(pbox_u64)
        || unsafe { (*(pbox_u64 as *const PublishedBox)).magic } != PUBLISHED_BOX_MAGIC
    {
        let m = if valid_ptr(f.arg(0)) && (f.arg(0) & 7) == 0 {
            f.arg(0) as *const c_void
        } else {
            std::ptr::null()
        };
        let b = PublishedBox::alloc_with_value(std::ptr::null(), m);
        pbox_u64 = b as u64;
        val_meta = m as u64;
        if valid_ptr(f.self_) && (f.self_ & 7) == 0 {
            unsafe {
                let s = f.self_ as *mut [u64; 2];
                (*s)[0] = pbox_u64;
                (*s)[1] = val_meta;
            }
        }
    }
    if valid_ptr(f.indirect) && (f.indirect & 7) == 0 {
        unsafe {
            let out = f.indirect as *mut [u64; 2];
            (*out)[0] = pbox_u64;
            (*out)[1] = val_meta;
        }
    }
    f.ret2(pbox_u64, val_meta);
}

/// `Published<Value>.projectedValue.setter` (`_$s7Combine9PublishedV14projectedValueAC9PublisherVyx_Gvs`):
/// Verified in ChatGPT `0x31420..0x3142c`:
///   `x20` (`f.self_`) = `*mut Published<Value>` (16B inout),
///   `x0` (`f.arg(0)`) = `*const Published<Value>.Publisher` (16B indirect stack value),
///   `x1` (`f.arg(1)`) = `Value` type metadata.
/// Never frees `f.arg(0)` or `f.self_`; copies `[pbox, val_meta]` safely when valid.
extern "C" fn body_published_projected_set(f: &mut SwiftFrame) {
    if valid_ptr(f.self_) && (f.self_ & 7) == 0 && valid_ptr(f.arg(0)) && (f.arg(0) & 7) == 0 {
        unsafe {
            let src = *(f.arg(0) as *const [u64; 2]);
            let dst = f.self_ as *mut [u64; 2];
            if is_known_combine_box(src[0]) {
                *dst = src;
            } else if src[0] == 0 && !is_known_combine_box((*dst)[0]) {
                *dst = src;
            }
        }
    }
}

/// `Publisher<Failure == Never>.assign(to published: inout Published<Output>.Publisher)`
/// (`_$s7Combine9PublisherPAAs5NeverO7FailureRtzrlE6assign2toyAA9PublishedVABVy6OutputQz_Gz_tF`):
/// Verified in ChatGPT `0x313dc..0x313ec`: `x0` = `*mut Published.Publisher`, `x20` = `*const Self`, returns `Void`.
extern "C" fn body_publisher_assign_to_published(f: &mut SwiftFrame) {
    let subj = extract_publisher_subject(f.self_);
    if !subj.is_null() {
        let _ = combine_subject_subscribe(subj, noop_subject_callback, f.arg(0) as usize);
    }
}

/// `Published<Value>.subscript(_enclosingInstance:wrapped:storage:)` getter (`...uigZ`)
extern "C" fn body_published_enclosing_get(f: &mut SwiftFrame) {
    let enclosing = f.arg(0);
    let storage_kp = f.arg(2);
    let val_meta = if valid_ptr(f.arg(4)) {
        f.arg(4) as *const c_void
    } else if valid_ptr(f.arg(3)) {
        f.arg(3) as *const c_void
    } else {
        std::ptr::null()
    };
    let pbox = resolve_enclosing_published_box(enclosing, storage_kp, val_meta);
    let b = unsafe { &*pbox };
    if valid_ptr(f.indirect) {
        b.read_value(f.indirect as *mut u8);
    }
    let ret_word = if !b.value_ptr.is_null() && b.value_size >= 8 {
        unsafe { *(b.value_ptr as *const u64) }
    } else if !b.value_ptr.is_null() && b.value_size >= 1 {
        unsafe { *b.value_ptr as u64 }
    } else {
        0
    };
    f.ret1(ret_word);
}

/// `Published<Value>.subscript(_enclosingInstance:wrapped:storage:)` setter (`...uisZ`)
extern "C" fn body_published_enclosing_set(f: &mut SwiftFrame) {
    let new_val_ptr = f.arg(0) as *const u8;
    let enclosing = f.arg(1);
    let storage_kp = f.arg(3);
    let val_meta = if valid_ptr(f.arg(5)) {
        f.arg(5) as *const c_void
    } else if valid_ptr(f.arg(4)) {
        f.arg(4) as *const c_void
    } else {
        std::ptr::null()
    };
    let pbox = resolve_enclosing_published_box(enclosing, storage_kp, val_meta);
    unsafe { (*pbox).write_value(new_val_ptr) };
}

extern "C" fn published_modify_coro_resume(_buf: *mut c_void, _abort: bool) {
    notify_published_change();
}

static PUBLISHED_OBSERVER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Registers a function called after any `@Published` property changes (UI frameworks
/// re-evaluate views that read observable objects).
pub fn set_published_change_observer(observer: fn()) {
    PUBLISHED_OBSERVER.store(observer as usize, std::sync::atomic::Ordering::Release);
}

fn notify_published_change() {
    let f = PUBLISHED_OBSERVER.load(std::sync::atomic::Ordering::Acquire);
    if f != 0 {
        let f: fn() = unsafe { std::mem::transmute(f) };
        f();
    }
}

/// `Published<Value>.subscript(_enclosingInstance:wrapped:storage:)` `_modify` coroutine (`...uiMZ`)
extern "C" fn body_published_enclosing_modify(f: &mut SwiftFrame) {
    let enclosing = f.arg(1);
    let storage_kp = f.arg(3);
    let val_meta = if valid_ptr(f.arg(5)) {
        f.arg(5) as *const c_void
    } else {
        std::ptr::null()
    };
    let pbox = resolve_enclosing_published_box(enclosing, storage_kp, val_meta);
    let ptr = unsafe { (*pbox).value_ptr as u64 };
    f.ret2(published_modify_coro_resume as *const () as u64, ptr);
}

/// `ObservableObject.objectWillChange.getter` default extension (`...E06objecteF0AEvg`)
extern "C" fn body_observable_object_will_change(f: &mut SwiftFrame) {
    let key = if valid_ptr(f.self_) {
        let w = unsafe { *(f.self_ as *const usize) };
        if valid_ptr(w as u64) { w } else { f.self_ as usize }
    } else {
        0
    };
    let mut map = observable_publishers().lock().unwrap();
    let pub_obj = *map.entry(key).or_insert_with(|| {
        alloc_subject_object(
            combine_types().t_observable_object_publisher.meta,
            false,
            std::ptr::null(),
            std::ptr::null(),
        ) as usize
    });
    f.ret1(pub_obj as u64);
}

extern "C" fn body_obs_pub_init_alloc(f: &mut SwiftFrame) {
    let meta = if valid_ptr(f.self_) {
        f.self_ as *const c_void
    } else {
        combine_types().t_observable_object_publisher.meta
    };
    let obj = alloc_subject_object(meta, false, std::ptr::null(), std::ptr::null());
    f.ret1(obj as u64);
}

extern "C" fn body_obs_pub_init_cfc(f: &mut SwiftFrame) {
    let obj = if valid_ptr(f.self_) {
        let p = f.self_ as *mut CombineSubjectObject;
        init_subject_object(p, false, std::ptr::null(), std::ptr::null());
        p
    } else {
        alloc_subject_object(
            combine_types().t_observable_object_publisher.meta,
            false,
            std::ptr::null(),
            std::ptr::null(),
        )
    };
    f.ret1(obj as u64);
}

extern "C" fn body_passthrough_init_alloc(f: &mut SwiftFrame) {
    let meta = if valid_ptr(f.self_) {
        f.self_ as *const c_void
    } else {
        combine_types().t_passthrough.meta
    };
    let obj = alloc_subject_object(meta, false, std::ptr::null(), std::ptr::null());
    f.ret1(obj as u64);
}

extern "C" fn body_passthrough_init_cfc(f: &mut SwiftFrame) {
    let obj = if valid_ptr(f.self_) {
        let p = f.self_ as *mut CombineSubjectObject;
        init_subject_object(p, false, std::ptr::null(), std::ptr::null());
        p
    } else {
        alloc_subject_object(
            combine_types().t_passthrough.meta,
            false,
            std::ptr::null(),
            std::ptr::null(),
        )
    };
    f.ret1(obj as u64);
}

extern "C" fn body_current_val_init_alloc(f: &mut SwiftFrame) {
    let val_ptr = f.arg(0) as *const u8;
    let meta = if valid_ptr(f.self_) {
        f.self_ as *const c_void
    } else {
        combine_types().t_current_value.meta
    };
    let val_meta = if valid_ptr(f.arg(1)) { f.arg(1) as *const c_void } else { std::ptr::null() };
    let obj = alloc_subject_object(meta, true, val_ptr, val_meta);
    f.ret1(obj as u64);
}

extern "C" fn body_current_val_init_cfc(f: &mut SwiftFrame) {
    let val_ptr = f.arg(0) as *const u8;
    let val_meta = if valid_ptr(f.arg(1)) { f.arg(1) as *const c_void } else { std::ptr::null() };
    let obj = if valid_ptr(f.self_) {
        let p = f.self_ as *mut CombineSubjectObject;
        init_subject_object(p, true, val_ptr, val_meta);
        p
    } else {
        alloc_subject_object(combine_types().t_current_value.meta, true, val_ptr, val_meta)
    };
    f.ret1(obj as u64);
}

extern "C" fn body_subject_send_value(f: &mut SwiftFrame) {
    if valid_ptr(f.self_) {
        let obj = unsafe { &mut *(f.self_ as *mut CombineSubjectObject) };
        obj.send_count = obj.send_count.wrapping_add(1);
        if valid_ptr(obj.value_box as u64) && valid_ptr(f.arg(0)) {
            unsafe { (*obj.value_box).write_value(f.arg(0) as *const u8) };
        } else if valid_ptr(obj.subject as u64) {
            combine_subject_send(obj.subject, f.arg(0) as usize);
        }
    }
}

extern "C" fn body_subject_send_void(f: &mut SwiftFrame) {
    if valid_ptr(f.self_) {
        let raw = f.self_ as *mut CombineSubjectObject;
        let obj = unsafe { &mut *raw };
        obj.send_count = obj.send_count.wrapping_add(1);
        if valid_ptr(obj.subject as u64) {
            combine_subject_send(obj.subject, 0);
        }
    }
}

extern "C" fn body_current_val_get(f: &mut SwiftFrame) {
    if valid_ptr(f.self_) {
        let obj = unsafe { &*(f.self_ as *const CombineSubjectObject) };
        if valid_ptr(obj.value_box as u64) {
            let b = unsafe { &*obj.value_box };
            if valid_ptr(f.indirect) {
                b.read_value(f.indirect as *mut u8);
            }
            let w = if !b.value_ptr.is_null() && b.value_size >= 8 {
                unsafe { *(b.value_ptr as *const u64) }
            } else if !b.value_ptr.is_null() {
                unsafe { *b.value_ptr as u64 }
            } else {
                0
            };
            f.ret1(w);
            return;
        }
    }
    f.ret1(0);
}

extern "C" fn body_current_val_set(f: &mut SwiftFrame) {
    body_subject_send_value(f);
}

extern "C" fn body_cancellable_cancel(f: &mut SwiftFrame) {
    if valid_ptr(f.self_) {
        let obj = unsafe { &mut *(f.self_ as *mut AnyCancellableObject) };
        let was_cancelled = obj.cancelled != 0;
        obj.cancelled = 1;
        if valid_ptr(obj.cancellable as u64) {
            combine_cancellable_cancel(obj.cancellable);
        }
        if !was_cancelled && valid_ptr(obj.cancel_fn) {
            #[cfg(target_arch = "x86_64")]
            {
                let _ = crate::swiftcc::call_swift_closure(obj.cancel_fn, obj.cancel_ctx, 0, 0);
            }
        }
    }
}

extern "C" fn body_cancellable_init_closure(f: &mut SwiftFrame) {
    let cancel_fn = f.arg(0);
    let cancel_ctx = f.arg(1);
    let obj = if valid_ptr(f.self_) && f.self_ != combine_types().t_any_cancellable.meta as u64 {
        let p = f.self_ as *mut AnyCancellableObject;
        unsafe {
            (*p).cancellable = std::ptr::null_mut();
            (*p).cancelled = 0;
            (*p).cancel_fn = cancel_fn;
            (*p).cancel_ctx = cancel_ctx;
        }
        p
    } else {
        let p = alloc_cancellable_object(std::ptr::null_mut());
        if !p.is_null() {
            unsafe {
                (*p).cancel_fn = cancel_fn;
                (*p).cancel_ctx = cancel_ctx;
            }
        }
        p
    };
    f.ret1(obj as u64);
}

extern "C" fn body_cancellable_init_canceller(f: &mut SwiftFrame) {
    let obj = if valid_ptr(f.self_) && f.self_ != combine_types().t_any_cancellable.meta as u64 {
        let p = f.self_ as *mut AnyCancellableObject;
        unsafe {
            (*p).cancellable = std::ptr::null_mut();
            (*p).cancelled = 0;
            (*p).cancel_fn = 0;
            (*p).cancel_ctx = 0;
        }
        p
    } else {
        alloc_cancellable_object(std::ptr::null_mut())
    };
    f.ret1(obj as u64);
}

extern "C" fn body_cancellable_store(_f: &mut SwiftFrame) {
    // No-op safe storage (caller retains AnyCancellable handle until cancelled)
}

extern "C" fn noop_subject_callback(_val: usize, _ctx: usize) {}

extern "C" fn body_publisher_sink_or_assign(f: &mut SwiftFrame) {
    let subj = extract_publisher_subject(f.self_);
    let raw_canc = if !subj.is_null() {
        combine_subject_subscribe(subj, noop_subject_callback, f.arg(1) as usize)
    } else {
        std::ptr::null_mut()
    };
    let canc = alloc_cancellable_object(raw_canc);
    f.ret1(canc as u64);
}

/// Propagate any underlying heap publisher box (`KvoPublisherBox` / `PublishedBox` /
/// `SwiftHeapObject` subject) when wrapping a 16-byte stack publisher struct.
/// NEVER returns a guest stack pointer (`raw_self`), so callers calling `swift_release` on
/// word 0 can never pass a stack address to the allocator.
fn propagate_publisher_word0(raw_self: u64, fallback_arg0: u64) -> u64 {
    if valid_ptr(raw_self) && (raw_self & 7) == 0 {
        if is_swift_allocated_object(raw_self as *const c_void) || is_known_combine_box(raw_self) {
            return raw_self;
        }
        let word0 = unsafe { *(raw_self as *const u64) };
        if is_swift_allocated_object(word0 as *const c_void) || is_known_combine_box(word0) {
            return word0;
        }
    }
    if valid_ptr(fallback_arg0)
        && (is_swift_allocated_object(fallback_arg0 as *const c_void)
            || is_known_combine_box(fallback_arg0))
    {
        return fallback_arg0;
    }
    0
}

/// `Publisher.eraseToAnyPublisher() -> AnyPublisher<Output, Failure>`
/// Verified in ChatGPT `0x417ec`: `AnyPublisher` is a 1-word (8B) struct wrapping a retainable
/// `AnyPublisherBoxBase` (`SwiftHeapObject*`), returned directly in `x0`/`rax` with NO `x8` sret!
/// Writing to `f.indirect` (`x8`) would clobber an unrelated live register in the caller.
extern "C" fn body_erase_to_any_publisher(f: &mut SwiftFrame) {
    let existing = propagate_publisher_word0(f.self_, 0);
    if valid_ptr(existing) && is_swift_allocated_object(existing as *const c_void) {
        swift_retain(existing as *mut SwiftHeapObject);
        f.ret1(existing);
        return;
    }
    let subj = extract_publisher_subject(f.self_);
    let box_obj = swift_allocObject(
        combine_types().t_observable_object_publisher.meta,
        std::mem::size_of::<CombineSubjectObject>(),
        7,
    ) as *mut CombineSubjectObject;
    if !box_obj.is_null() {
        unsafe {
            (*box_obj).subject = if !subj.is_null() {
                subj
            } else {
                combine_passthrough_create()
            };
            (*box_obj).value_box = std::ptr::null_mut();
            (*box_obj).send_count = 0;
            (*box_obj)._pad = 0;
        }
    }
    f.ret1(box_obj as u64);
}

/// Generic 16-byte publisher value constructor/operator (`Just`, `Empty`, `eraseToAnyPublisher`,
/// `map`, `compactMap`, `filter`, `prepend`, `dropFirst`, `removeDuplicates`, `combineLatest`,
/// `merge`, `debounce`, `receive(on:)`, `handleEvents`, `scan`, etc.).
extern "C" fn body_publisher_value_wrap(f: &mut SwiftFrame) {
    let w0 = propagate_publisher_word0(f.self_, f.arg(0));
    let w1 = f.arg(1);
    if valid_ptr(f.indirect) {
        unsafe {
            let out = f.indirect as *mut [u64; 2];
            (*out)[0] = w0;
            (*out)[1] = w1;
        }
    }
    f.ret2(w0, w1);
}

/// `Foundation._KeyValueCodingAndObservingPublishing.publisher(for:options:)`
/// Verified in `SketchControllers 0x931cf..0x931da`:
///   `r13` (`f.self_`) = `NSObject*`, `rax` (`f.indirect`) = sret `KeyValueObservingPublisher` (16B),
///   `rdi` (`f.arg(0)`) = `KeyPath*`, `rsi` (`f.arg(1)`) = `NSKeyValueObservingOptions`.
extern "C" fn body_kvo_publisher(f: &mut SwiftFrame) {
    let kvo_box = KvoPublisherBox::alloc(f.self_ as usize, f.arg(0) as usize, f.arg(1) as usize);
    let w0 = kvo_box as u64;
    let w1 = f.arg(1);
    if valid_ptr(f.indirect) {
        unsafe {
            let out = f.indirect as *mut [u64; 2];
            (*out)[0] = w0;
            (*out)[1] = w1;
        }
    }
    f.ret2(w0, w1);
}

/// `Foundation.NotificationCenter.publisher(for:object:)`
extern "C" fn body_notification_publisher(f: &mut SwiftFrame) {
    let pub_box = KvoPublisherBox::alloc(f.self_ as usize, f.arg(0) as usize, f.arg(1) as usize);
    let w0 = pub_box as u64;
    let w1 = f.arg(1);
    if valid_ptr(f.indirect) {
        unsafe {
            let out = f.indirect as *mut [u64; 2];
            (*out)[0] = w0;
            (*out)[1] = w1;
        }
    }
    f.ret2(w0, w1);
}

/// `Foundation._KeyValueCodingAndObserving.observe(_:options:changeHandler:) -> NSKeyValueObservation`
extern "C" fn body_kvo_observe(f: &mut SwiftFrame) {
    let obs = alloc_kvo_observation(f.self_ as usize, f.arg(0) as usize, f.arg(1) as usize);
    f.ret1(obs as u64);
}

/// `Foundation.NSKeyValueObservation.invalidate()`
extern "C" fn body_kvo_observation_invalidate(f: &mut SwiftFrame) {
    if valid_ptr(f.self_) {
        let obs = unsafe { &*(f.self_ as *const KvoObservationObject) };
        obs.invalidated.store(true, Ordering::Release);
    }
}

/// `Foundation.NSKeyValueObservedChange.newValue` / `.oldValue` -> `Optional<Value>.none`
extern "C" fn body_kvo_observed_change_get(f: &mut SwiftFrame) {
    let val_meta = if valid_ptr(f.arg(0)) {
        f.arg(0) as *const c_void
    } else {
        std::ptr::null()
    };
    if valid_ptr(f.indirect) {
        if !val_meta.is_null() {
            crate::metadata::swift_storeEnumTagSinglePayloadGeneric(
                f.indirect as *mut c_void,
                1,
                1,
                val_meta,
                None,
            );
        } else {
            unsafe { *(f.indirect as *mut u64) = 0; }
        }
    }
    f.ret2(0, 1);
}

extern "C" fn body_subject_send_completion(f: &mut SwiftFrame) {
    if valid_ptr(f.self_) {
        let obj = unsafe { &*(f.self_ as *const CombineSubjectObject) };
        if valid_ptr(obj.subject as u64) {
            combine_subject_finish(obj.subject);
        }
    }
}

extern "C" fn body_demand_unlimited(f: &mut SwiftFrame) {
    f.ret1(usize::MAX as u64);
}

extern "C" fn body_demand_none(f: &mut SwiftFrame) {
    f.ret1(0);
}

extern "C" fn body_demand_eq(f: &mut SwiftFrame) {
    f.ret1(u64::from(f.arg(0) == f.arg(1)));
}

extern "C" fn body_combine_identifier(f: &mut SwiftFrame) {
    f.ret1(f.self_);
}

extern "C" fn body_noop_void(_f: &mut SwiftFrame) {}

extern "C" fn body_subscriber_box_init(f: &mut SwiftFrame) {
    let meta = if valid_ptr(f.self_) {
        f.self_ as *const c_void
    } else {
        combine_types().t_any_subscriber_box.meta
    };
    let obj = swift_allocObject(meta, 32, 7);
    f.ret1(obj as u64);
}

extern "C" fn body_scheduler_now(f: &mut SwiftFrame) {
    if valid_ptr(f.indirect) {
        unsafe { *(f.indirect as *mut u64) = 0; }
    }
    f.ret1(0);
}

extern "C" fn body_scheduler_schedule_cancellable(f: &mut SwiftFrame) {
    let canc = alloc_cancellable_object(std::ptr::null_mut());
    if valid_ptr(f.indirect) {
        unsafe {
            let out = f.indirect as *mut [u64; 5];
            (*out)[0] = canc as u64;
            (*out)[1] = 0;
            (*out)[2] = 0;
            (*out)[3] = combine_types().t_any_cancellable.meta as u64;
            (*out)[4] = 0;
        }
    }
    f.ret1(canc as u64);
}

extern "C" fn body_scheduler_seconds(f: &mut SwiftFrame) {
    let secs = f.f64_arg(0);
    let nanos = (secs * 1_000_000_000.0) as i64;
    if valid_ptr(f.indirect) {
        unsafe { *(f.indirect as *mut i64) = nanos; }
    }
    f.ret1(nanos as u64);
}

#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_combine_pub_init, body_published_init);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_combine_pub_proj_get, body_published_projected_get);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_combine_pub_proj_set, body_published_projected_set);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_combine_pub_enc_get, body_published_enclosing_get);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_combine_pub_enc_set, body_published_enclosing_set);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_combine_pub_enc_mod, body_published_enclosing_modify);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_combine_obs_will_change, body_observable_object_will_change);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_combine_obs_pub_alloc, body_obs_pub_init_alloc);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_combine_obs_pub_cfc, body_obs_pub_init_cfc);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_combine_pt_alloc, body_passthrough_init_alloc);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_combine_pt_cfc, body_passthrough_init_cfc);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_combine_cv_alloc, body_current_val_init_alloc);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_combine_cv_cfc, body_current_val_init_cfc);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_combine_subj_send_val, body_subject_send_value);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_combine_subj_send_void, body_subject_send_void);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_combine_cv_get, body_current_val_get);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_combine_cv_set, body_current_val_set);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_combine_canc_cancel, body_cancellable_cancel);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_combine_canc_init_cl, body_cancellable_init_closure);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_combine_canc_init_c, body_cancellable_init_canceller);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_combine_canc_store, body_cancellable_store);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_combine_pub_sink, body_publisher_sink_or_assign);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_combine_assign_published, body_publisher_assign_to_published);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_combine_pub_wrap, body_publisher_value_wrap);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_combine_erase_any_pub, body_erase_to_any_publisher);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_combine_kvo_pub, body_kvo_publisher);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_combine_notif_pub, body_notification_publisher);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_combine_kvo_observe, body_kvo_observe);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_combine_kvo_obs_inv, body_kvo_observation_invalidate);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_combine_kvo_chg_get, body_kvo_observed_change_get);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_combine_subj_send_comp, body_subject_send_completion);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_combine_demand_unlim, body_demand_unlimited);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_combine_demand_none, body_demand_none);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_combine_demand_eq, body_demand_eq);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_combine_id, body_combine_identifier);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_combine_noop, body_noop_void);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_combine_sub_box_init, body_subscriber_box_init);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_combine_sched_now, body_scheduler_now);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_combine_sched_canc, body_scheduler_schedule_cancellable);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_combine_sched_secs, body_scheduler_seconds);

fn alloc_desc_stub(tag: usize) -> usize {
    Box::into_raw(Box::new([tag, 0usize, 0usize, 0usize])) as usize
}

fn register_combine_triple(
    syms: &mut HashMap<&'static str, usize>,
    ma_sym: &'static str,
    mn_sym: &'static str,
    n_sym: &'static str,
    rec: CombineTypeRecord,
    ma_addr: usize,
) {
    syms.insert(ma_sym, ma_addr);
    syms.insert(mn_sym, rec.desc as usize);
    syms.insert(n_sym, rec.meta as usize);
}

pub fn register_combine_symbols(syms: &mut HashMap<&'static str, usize>) {
    let ct = combine_types();

    // Protocol descriptors (*Mp)
    syms.insert("_$s7Combine16ObservableObjectMp", ct.p_observable_object as usize);
    syms.insert("_$s7Combine9PublisherMp", ct.p_publisher as usize);
    syms.insert("_$s7Combine7SubjectMp", ct.p_subject as usize);
    syms.insert("_$s7Combine11CancellableMp", ct.p_cancellable as usize);
    syms.insert("_$s7Combine9SchedulerMp", ct.p_scheduler as usize);
    syms.insert("_$s7Combine15TopLevelDecoderMp", ct.p_top_level_decoder as usize);
    syms.insert("_$s7Combine15TopLevelEncoderMp", ct.p_top_level_encoder as usize);
    syms.insert("_$s7Combine10SubscriberMp", ct.p_subscriber as usize);
    syms.insert("_$s7Combine12SubscriptionMp", ct.p_subscription as usize);
    syms.insert("_$s7Combine20ConnectablePublisherMp", ct.p_connectable_publisher as usize);
    syms.insert("_$s7Combine06CustomA21IdentifierConvertibleMp", ct.p_custom_combine_id as usize);
    syms.insert("_$s7Combine32SchedulerTimeIntervalConvertibleMp", ct.p_sched_interval_conv as usize);

    // Core types (*Ma, *Mn, *N)
    register_combine_triple(syms, "_$s7Combine18PassthroughSubjectCMa", "_$s7Combine18PassthroughSubjectCMn", "_$s7Combine18PassthroughSubjectCN", ct.t_passthrough, combine_passthrough_meta_accessor as *const () as usize);
    register_combine_triple(syms, "_$s7Combine19CurrentValueSubjectCMa", "_$s7Combine19CurrentValueSubjectCMn", "_$s7Combine19CurrentValueSubjectCN", ct.t_current_value, combine_current_value_meta_accessor as *const () as usize);
    register_combine_triple(syms, "_$s7Combine14AnyCancellableCMa", "_$s7Combine14AnyCancellableCMn", "_$s7Combine14AnyCancellableCN", ct.t_any_cancellable, combine_cancellable_meta_accessor as *const () as usize);
    register_combine_triple(syms, "_$s7Combine12AnyPublisherVMa", "_$s7Combine12AnyPublisherVMn", "_$s7Combine12AnyPublisherVN", ct.t_any_publisher, combine_any_publisher_meta_accessor as *const () as usize);
    register_combine_triple(syms, "_$s7Combine9PublishedVMa", "_$s7Combine9PublishedVMn", "_$s7Combine9PublishedVN", ct.t_published, combine_published_meta_accessor as *const () as usize);
    register_combine_triple(syms, "_$s7Combine9PublishedV9PublisherVMa", "_$s7Combine9PublishedV9PublisherVMn", "_$s7Combine9PublishedV9PublisherVN", ct.t_published_publisher, combine_published_publisher_meta_accessor as *const () as usize);
    register_combine_triple(syms, "_$s7Combine25ObservableObjectPublisherCMa", "_$s7Combine25ObservableObjectPublisherCMn", "_$s7Combine25ObservableObjectPublisherCN", ct.t_observable_object_publisher, combine_observable_object_publisher_meta_accessor as *const () as usize);
    register_combine_triple(syms, "_$s7Combine4JustVMa", "_$s7Combine4JustVMn", "_$s7Combine4JustVN", ct.t_just, combine_just_meta_accessor as *const () as usize);
    register_combine_triple(syms, "_$s7Combine5EmptyVMa", "_$s7Combine5EmptyVMn", "_$s7Combine5EmptyVN", ct.t_empty, combine_empty_meta_accessor as *const () as usize);
    syms.insert("_$s7Combine14AsyncPublisherVMn", ct.t_async_publisher.desc as usize);
    syms.insert("_$s7Combine14AsyncPublisherV8IteratorVMn", ct.t_async_publisher_iter.desc as usize);

    // Foundation KVO & NotificationCenter Combine publishers + KVO observation types
    register_combine_triple(syms, "_$sSo8NSObjectC10FoundationE26KeyValueObservingPublisherVMa", "_$sSo8NSObjectC10FoundationE26KeyValueObservingPublisherVMn", "_$sSo8NSObjectC10FoundationE26KeyValueObservingPublisherVN", ct.t_kvo_publisher, ma_kvo_publisher as *const () as usize);
    register_combine_triple(syms, "_$sSo20NSNotificationCenterC10FoundationE9PublisherVMa", "_$sSo20NSNotificationCenterC10FoundationE9PublisherVMn", "_$sSo20NSNotificationCenterC10FoundationE9PublisherVN", ct.t_notif_publisher, ma_notif_publisher as *const () as usize);
    register_combine_triple(syms, "_$s10Foundation21NSKeyValueObservationCMa", "_$s10Foundation21NSKeyValueObservationCMn", "_$s10Foundation21NSKeyValueObservationCN", ct.t_kvo_observation, ma_kvo_observation as *const () as usize);
    register_combine_triple(syms, "_$s10Foundation24NSKeyValueObservedChangeVMa", "_$s10Foundation24NSKeyValueObservedChangeVMn", "_$s10Foundation24NSKeyValueObservedChangeVN", ct.t_kvo_observed_change, ma_kvo_observed_change as *const () as usize);
    syms.insert("_$s7Combine10PublishersOMn", ct.t_publishers_enum.desc as usize);
    register_combine_triple(syms, "_$s7Combine11SubscribersO6DemandVMa", "_$s7Combine11SubscribersO6DemandVMn", "_$s7Combine11SubscribersO6DemandVN", ct.t_demand, ma_demand as *const () as usize);
    register_combine_triple(syms, "_$s7Combine13AnySubscriberVMa", "_$s7Combine13AnySubscriberVMn", "_$s7Combine13AnySubscriberVN", ct.t_any_subscriber, ma_any_subscriber as *const () as usize);
    register_combine_triple(syms, "_$s7Combine16AnySubscriberBoxCMa", "_$s7Combine16AnySubscriberBoxCMn", "_$s7Combine16AnySubscriberBoxCN", ct.t_any_subscriber_box, ma_any_subscriber_box as *const () as usize);

    // SwiftUI re-export aliases for `@Published`
    register_combine_triple(syms, "_$s7SwiftUI9PublishedVMa", "_$s7SwiftUI9PublishedVMn", "_$s7SwiftUI9PublishedVN", ct.t_published, combine_published_meta_accessor as *const () as usize);

    // Combine.Publishers.* metadata & nominal descriptors
    register_combine_triple(syms, "_$s7Combine10PublishersO3MapVMa", "_$s7Combine10PublishersO3MapVMn", "_$s7Combine10PublishersO3MapVN", ct.publishers_map, ma_pub_map as *const () as usize);
    register_combine_triple(syms, "_$s7Combine10PublishersO10CompactMapVMa", "_$s7Combine10PublishersO10CompactMapVMn", "_$s7Combine10PublishersO10CompactMapVN", ct.publishers_compact_map, ma_pub_compact_map as *const () as usize);
    register_combine_triple(syms, "_$s7Combine10PublishersO6FilterVMa", "_$s7Combine10PublishersO6FilterVMn", "_$s7Combine10PublishersO6FilterVN", ct.publishers_filter, ma_pub_filter as *const () as usize);
    register_combine_triple(syms, "_$s7Combine10PublishersO0A6LatestVMa", "_$s7Combine10PublishersO0A6LatestVMn", "_$s7Combine10PublishersO0A6LatestVN", ct.publishers_combine_latest, ma_pub_combine_latest as *const () as usize);
    register_combine_triple(syms, "_$s7Combine10PublishersO0A7Latest3VMa", "_$s7Combine10PublishersO0A7Latest3VMn", "_$s7Combine10PublishersO0A7Latest3VN", ct.publishers_combine_latest3, ma_pub_combine_latest3 as *const () as usize);
    register_combine_triple(syms, "_$s7Combine10PublishersO0A7Latest4VMa", "_$s7Combine10PublishersO0A7Latest4VMn", "_$s7Combine10PublishersO0A7Latest4VN", ct.publishers_combine_latest4, ma_pub_combine_latest4 as *const () as usize);
    register_combine_triple(syms, "_$s7Combine10PublishersO5MergeVMa", "_$s7Combine10PublishersO5MergeVMn", "_$s7Combine10PublishersO5MergeVN", ct.publishers_merge, ma_pub_merge as *const () as usize);
    register_combine_triple(syms, "_$s7Combine10PublishersO6Merge3VMa", "_$s7Combine10PublishersO6Merge3VMn", "_$s7Combine10PublishersO6Merge3VN", ct.publishers_merge3, ma_pub_merge3 as *const () as usize);
    register_combine_triple(syms, "_$s7Combine10PublishersO9MergeManyVMa", "_$s7Combine10PublishersO9MergeManyVMn", "_$s7Combine10PublishersO9MergeManyVN", ct.publishers_merge_many, ma_pub_merge_many as *const () as usize);
    register_combine_triple(syms, "_$s7Combine10PublishersO11ConcatenateVMa", "_$s7Combine10PublishersO11ConcatenateVMn", "_$s7Combine10PublishersO11ConcatenateVN", ct.publishers_concatenate, ma_pub_concatenate as *const () as usize);
    register_combine_triple(syms, "_$s7Combine10PublishersO8SequenceVMa", "_$s7Combine10PublishersO8SequenceVMn", "_$s7Combine10PublishersO8SequenceVN", ct.publishers_sequence, ma_pub_sequence as *const () as usize);
    register_combine_triple(syms, "_$s7Combine10PublishersO12HandleEventsVMa", "_$s7Combine10PublishersO12HandleEventsVMn", "_$s7Combine10PublishersO12HandleEventsVN", ct.publishers_handle_events, ma_pub_handle_events as *const () as usize);
    register_combine_triple(syms, "_$s7Combine10PublishersO4ScanVMa", "_$s7Combine10PublishersO4ScanVMn", "_$s7Combine10PublishersO4ScanVN", ct.publishers_scan, ma_pub_scan as *const () as usize);
    register_combine_triple(syms, "_$s7Combine10PublishersO14SwitchToLatestVMa", "_$s7Combine10PublishersO14SwitchToLatestVMn", "_$s7Combine10PublishersO14SwitchToLatestVN", ct.publishers_switch_to_latest, ma_pub_switch_to_latest as *const () as usize);
    register_combine_triple(syms, "_$s7Combine10PublishersO16RemoveDuplicatesVMa", "_$s7Combine10PublishersO16RemoveDuplicatesVMn", "_$s7Combine10PublishersO16RemoveDuplicatesVN", ct.publishers_remove_duplicates, ma_pub_remove_duplicates as *const () as usize);
    register_combine_triple(syms, "_$s7Combine10PublishersO5DelayVMa", "_$s7Combine10PublishersO5DelayVMn", "_$s7Combine10PublishersO5DelayVN", ct.publishers_delay, ma_pub_delay as *const () as usize);
    register_combine_triple(syms, "_$s7Combine10PublishersO5FirstVMa", "_$s7Combine10PublishersO5FirstVMn", "_$s7Combine10PublishersO5FirstVN", ct.publishers_first, ma_pub_first as *const () as usize);
    register_combine_triple(syms, "_$s7Combine10PublishersO10FirstWhereVMa", "_$s7Combine10PublishersO10FirstWhereVMn", "_$s7Combine10PublishersO10FirstWhereVN", ct.publishers_first_where, ma_pub_first_where as *const () as usize);
    register_combine_triple(syms, "_$s7Combine10PublishersO6OutputVMa", "_$s7Combine10PublishersO6OutputVMn", "_$s7Combine10PublishersO6OutputVN", ct.publishers_output, ma_pub_output as *const () as usize);
    register_combine_triple(syms, "_$s7Combine10PublishersO10MapKeyPathVMa", "_$s7Combine10PublishersO10MapKeyPathVMn", "_$s7Combine10PublishersO10MapKeyPathVN", ct.publishers_map_key_path, ma_pub_map_key_path as *const () as usize);
    register_combine_triple(syms, "_$s7Combine10PublishersO4DropVMa", "_$s7Combine10PublishersO4DropVMn", "_$s7Combine10PublishersO4DropVN", ct.publishers_drop, ma_pub_drop as *const () as usize);
    register_combine_triple(syms, "_$s7Combine10PublishersO8DebounceVMa", "_$s7Combine10PublishersO8DebounceVMn", "_$s7Combine10PublishersO8DebounceVN", ct.publishers_debounce, ma_pub_debounce as *const () as usize);
    register_combine_triple(syms, "_$s7Combine10PublishersO8ThrottleVMa", "_$s7Combine10PublishersO8ThrottleVMn", "_$s7Combine10PublishersO8ThrottleVN", ct.publishers_throttle, ma_pub_throttle as *const () as usize);
    register_combine_triple(syms, "_$s7Combine10PublishersO7TimeoutVMa", "_$s7Combine10PublishersO7TimeoutVMn", "_$s7Combine10PublishersO7TimeoutVN", ct.publishers_timeout, ma_pub_timeout as *const () as usize);
    register_combine_triple(syms, "_$s7Combine10PublishersO9ReceiveOnVMa", "_$s7Combine10PublishersO9ReceiveOnVMn", "_$s7Combine10PublishersO9ReceiveOnVN", ct.publishers_receive_on, ma_pub_receive_on as *const () as usize);
    register_combine_triple(syms, "_$s7Combine10PublishersO11SubscribeOnVMa", "_$s7Combine10PublishersO11SubscribeOnVMn", "_$s7Combine10PublishersO11SubscribeOnVN", ct.publishers_subscribe_on, ma_pub_subscribe_on as *const () as usize);
    register_combine_triple(syms, "_$s7Combine10PublishersO7FlatMapVMa", "_$s7Combine10PublishersO7FlatMapVMn", "_$s7Combine10PublishersO7FlatMapVN", ct.publishers_flat_map, ma_pub_flat_map as *const () as usize);

    // Conformance descriptors (*Mc), witness tables (*WP), associated types (*PTl), method descriptors (*Tq/*Tn/*TL/*vpMV)
    static DESCRIPTORS: OnceLock<Vec<(&'static str, usize)>> = OnceLock::new();
    let descs = DESCRIPTORS.get_or_init(|| {
        let names: &[&'static str] = &[
            "_$s7Combine9PublishedV9PublisherVyx_GAadAMc",
            "_$s7Combine16ObservableObjectP0C19WillChangePublisherAC_AA0F0Tn",
            "_$s7Combine16ObservableObjectP16objectWillChange0ceF9PublisherQzvgTq",
            "_$s7Combine25ObservableObjectPublisherCAA0D0AAWP",
            "_$s7Combine12AnyPublisherVyxq_GAA0C0AAMc",
            "_$s7Combine14AnyCancellableCAA0C0AAWP",
            "_$s7Combine14AnyCancellableCSHAAMc",
            "_$s7Combine14AnyCancellableCSQAAMc",
            "_$s7Combine18PassthroughSubjectCyxq_GAA0C0AAMc",
            "_$s7Combine18PassthroughSubjectCyxq_GAA9PublisherAAMc",
            "_$s7Combine19CurrentValueSubjectCyxq_GAA9PublisherAAMc",
            "_$s7Combine19CurrentValueSubjectCyxq_GAA0C0AAMc",
            "_$s7Combine19CurrentValueSubjectC5valuexvpMV",
            "_$s7Combine4JustVyxGAA9PublisherAAMc",
            "_$s7Combine5EmptyVyxq_GAA9PublisherAAMc",
            "_$s7Combine14AsyncPublisherV8IteratorVyx_GScIAAMc",
            "_$s7Combine10PublishersO3MapVy_xq_GAA9PublisherAAMc",
            "_$s7Combine10PublishersO10CompactMapVy_xq_GAA9PublisherAAMc",
            "_$s7Combine10PublishersO6FilterVy_xGAA9PublisherAAMc",
            "_$s7Combine10PublishersO0A6LatestVy_xq_GAA9PublisherAAMc",
            "_$s7Combine10PublishersO0A7Latest3Vy_xq_q0_GAA9PublisherAAMc",
            "_$s7Combine10PublishersO0A7Latest4Vy_xq_q0_q1_GAA9PublisherAAMc",
            "_$s7Combine10PublishersO5MergeVy_xq_GAA9PublisherAAMc",
            "_$s7Combine10PublishersO9MergeManyVy_xGAA9PublisherAAMc",
            "_$s7Combine10PublishersO11ConcatenateVy_xq_GAA9PublisherAAMc",
            "_$s7Combine10PublishersO14SwitchToLatestVy_xq_GAA9PublisherAAMc",
            "_$s7Combine10PublishersO16RemoveDuplicatesVy_xGAA9PublisherAAMc",
            "_$s7Combine10PublishersO5DelayVy_xq_GAA9PublisherAAMc",
            "_$s7Combine10PublishersO5FirstVy_xGAA9PublisherAAMc",
            "_$s7Combine10PublishersO10FirstWhereVy_xGAA9PublisherAAMc",
            "_$s7Combine10PublishersO6OutputVy_xGAA9PublisherAAMc",
            "_$s7Combine10PublishersO10MapKeyPathVy_xq_GAA9PublisherAAMc",
            "_$s7Combine10PublishersO4DropVy_xGAA9PublisherAAMc",
            "_$s7Combine10PublishersO8DebounceVy_xq_GAA9PublisherAAMc",
            "_$s7Combine10PublishersO8ThrottleVy_xq_GAA9PublisherAAMc",
            "_$s7Combine10PublishersO7TimeoutVy_xq_GAA9PublisherAAMc",
            "_$s7Combine10PublishersO9ReceiveOnVy_xq_GAA9PublisherAAMc",
            "_$s7Combine10PublishersO11SubscribeOnVy_xq_GAA9PublisherAAMc",
            "_$s7Combine10PublishersO7FlatMapVy_xq_GAA9PublisherAAMc",
            "_$s25ObjectWillChangePublisher7Combine010ObservableA0PTl",
            "_$s16SchedulerOptions7Combine0A0PTl",
            "_$s17SchedulerTimeType7Combine0A0PTl",
            "_$s5Input7Combine15TopLevelDecoderPTl",
            "_$s6Output7Combine15TopLevelEncoderPTl",
            "_$s7Combine9SchedulerP0B8TimeTypeAC_6StrideSxAA0bC19IntervalConvertibleTn",
            "_$s7Combine9SchedulerP0B8TimeTypeAC_SxTn",
            "_$s7Combine9SchedulerTL",
            "_$s7Combine15TopLevelDecoderP6decode_4fromqd__qd__m_5InputQztKSeRd__lFTq",
            "_$s7Combine15TopLevelEncoderP6encodey6OutputQzqd__KSERd__lFTq",
            "_$sSo17OS_dispatch_queueC7Combine9Scheduler8DispatchMc",
            "_$sSo17OS_dispatch_queueC8DispatchE17SchedulerTimeTypeV6StrideV7Combine0eF19IntervalConvertibleACMc",
            "_$sSo20NSNotificationCenterC10FoundationE9PublisherV7CombineAdCMc",
            "_$sSo8NSObjectC10FoundationE26KeyValueObservingPublisherVy_xq_G7Combine0F0ACMc",
            "_$sSo8NSObjectC10Foundation37_KeyValueCodingAndObservingPublishingACWP",
            "_$sSo8NSObjectC10Foundation27_KeyValueCodingAndObservingACWP",
            "_$sSo9NSRunLoopC7Combine9Scheduler10FoundationMc",
            "_$s7Combine10PublishersO6Merge3Vy_xq_q0_GAA9PublisherAAMc",
            "_$s7Combine10PublishersO8SequenceVy_xq_GAA9PublisherAAMc",
            "_$s7Combine10PublishersO12HandleEventsVy_xGAA9PublisherAAMc",
            "_$s7Combine10PublishersO4ScanVy_xq_GAA9PublisherAAMc",
            "_$s5Input7Combine10SubscriberPTl",
            "_$s6Output7Combine9PublisherPTl",
            "_$s7Failure7Combine10SubscriberPTl",
            "_$s7Failure7Combine9PublisherPTl",
            "_$s7Combine9PublisherTL",
            "_$s7Combine9PublisherP7FailureAC_s5ErrorTn",
            "_$s7Combine9PublisherP7receive10subscriberyqd___tAA10SubscriberRd__7FailureQyd__AGRtz5InputQyd__6OutputRtzlFTq",
            "_$s7Combine10SubscriberP7FailureAC_s5ErrorTn",
            "_$s7Combine10SubscriberP7receive10completionyAA11SubscribersO10CompletionOy_7FailureQzG_tFTq",
            "_$s7Combine10SubscriberP7receive12subscriptionyAA12Subscription_p_tFTq",
            "_$s7Combine10SubscriberP7receiveyAA11SubscribersO6DemandV5InputQzFTq",
            "_$s7Combine10SubscriberPAA06CustomA21IdentifierConvertibleTb",
            "_$s7Combine11CancellableP6cancelyyFTq",
            "_$s7Combine12SubscriptionP7requestyyAA11SubscribersO6DemandVFTq",
            "_$s7Combine12SubscriptionPAA06CustomA21IdentifierConvertibleTb",
            "_$s7Combine12SubscriptionPAA11CancellableTb",
            "_$s7Combine19CurrentValueSubjectCMo",
            "_$s7Combine20ConnectablePublisherP7connectAA11Cancellable_pyFTq",
            "_$s7Combine20ConnectablePublisherPAA0C0Tb",
            "_$s7Combine06CustomA21IdentifierConvertibleP07combineC0AA0aC0VvgTq",
            "_$s7Combine9SchedulerP16minimumTolerance0B8TimeType_6StrideQZvgTq",
            "_$s7Combine9SchedulerP3now0B8TimeTypeQzvgTq",
            "_$s7Combine9SchedulerP8schedule5after8interval9tolerance7options_AA11Cancellable_p0B8TimeTypeQz_AJ_6StrideQZAM0B7OptionsQzSgyyctFTq",
            "_$s7Combine9SchedulerP8schedule5after9tolerance7options_y0B8TimeTypeQz_AH_6StrideQZ0B7OptionsQzSgyyctFTq",
            "_$s7Combine9SchedulerP8schedule7options_y0B7OptionsQzSg_yyctFTq",
        ];
        names
            .iter()
            .enumerate()
            .map(|(i, &name)| (name, alloc_desc_stub(i + 1)))
            .collect()
    });
    for &(k, v) in descs {
        syms.insert(k, v);
    }

    #[cfg(target_arch = "x86_64")]
    let funcs: &[(&'static str, usize)] = &[
        // Published<Value>
        ("_$s7Combine9PublishedV12initialValueACyxGx_tcfC", crate::swift_entry_addr!(obuntu_aot_combine_pub_init)),
        ("_$s7Combine9PublishedV14projectedValueAC9PublisherVyx_Gvg", crate::swift_entry_addr!(obuntu_aot_combine_pub_proj_get)),
        ("_$s7Combine9PublishedV14projectedValueAC9PublisherVyx_Gvs", crate::swift_entry_addr!(obuntu_aot_combine_pub_proj_set)),
        ("_$s7Combine9PublishedV18_enclosingInstance7wrapped7storagexqd___s24ReferenceWritableKeyPathCyqd__xGAHyqd__ACyxGGtcRld__CluigZ", crate::swift_entry_addr!(obuntu_aot_combine_pub_enc_get)),
        ("_$s7Combine9PublishedV18_enclosingInstance7wrapped7storagexqd___s24ReferenceWritableKeyPathCyqd__xGAHyqd__ACyxGGtcRld__CluisZ", crate::swift_entry_addr!(obuntu_aot_combine_pub_enc_set)),
        ("_$s7Combine9PublishedV18_enclosingInstance7wrapped7storagexqd___s24ReferenceWritableKeyPathCyqd__xGAHyqd__ACyxGGtcRld__CluiMZ", crate::swift_entry_addr!(obuntu_aot_combine_pub_enc_mod)),
        // ObservableObject & ObservableObjectPublisher
        ("_$s7Combine16ObservableObjectPA2A0bC9PublisherC0c10WillChangeD0RtzrlE06objecteF0AEvg", crate::swift_entry_addr!(obuntu_aot_combine_obs_will_change)),
        ("_$s7Combine25ObservableObjectPublisherCACycfC", crate::swift_entry_addr!(obuntu_aot_combine_obs_pub_alloc)),
        ("_$s7Combine25ObservableObjectPublisherCACycfc", crate::swift_entry_addr!(obuntu_aot_combine_obs_pub_cfc)),
        ("_$s7Combine25ObservableObjectPublisherC4sendyyF", crate::swift_entry_addr!(obuntu_aot_combine_subj_send_void)),
        // PassthroughSubject & CurrentValueSubject
        ("_$s7Combine18PassthroughSubjectCACyxq_GycfC", crate::swift_entry_addr!(obuntu_aot_combine_pt_alloc)),
        ("_$s7Combine18PassthroughSubjectCACyxq_Gycfc", crate::swift_entry_addr!(obuntu_aot_combine_pt_cfc)),
        ("_$s7Combine18PassthroughSubjectC4sendyyxF", crate::swift_entry_addr!(obuntu_aot_combine_subj_send_val)),
        ("_$s7Combine19CurrentValueSubjectCyACyxq_GxcfC", crate::swift_entry_addr!(obuntu_aot_combine_cv_alloc)),
        ("_$s7Combine19CurrentValueSubjectCyACyxq_Gxcfc", crate::swift_entry_addr!(obuntu_aot_combine_cv_cfc)),
        ("_$s7Combine19CurrentValueSubjectC4sendyyxF", crate::swift_entry_addr!(obuntu_aot_combine_subj_send_val)),
        ("_$s7Combine19CurrentValueSubjectC5valuexvg", crate::swift_entry_addr!(obuntu_aot_combine_cv_get)),
        ("_$s7Combine19CurrentValueSubjectC5valuexvs", crate::swift_entry_addr!(obuntu_aot_combine_cv_set)),
        ("_$s7Combine7SubjectPAAyt6OutputRtzrlE4sendyyF", crate::swift_entry_addr!(obuntu_aot_combine_subj_send_void)),
        // AnyCancellable
        ("_$s7Combine14AnyCancellableC6cancelyyF", crate::swift_entry_addr!(obuntu_aot_combine_canc_cancel)),
        ("_$s7Combine14AnyCancellableC5store2inyShyACGz_tF", crate::swift_entry_addr!(obuntu_aot_combine_canc_store)),
        ("_$s7Combine14AnyCancellableC5store2inyxz_tSmRzAC7ElementRtzlF", crate::swift_entry_addr!(obuntu_aot_combine_canc_store)),
        // Just / Empty / Publisher sink / assign / eraseToAnyPublisher / operators
        ("_$s7Combine4JustVyACyxGxcfC", crate::swift_entry_addr!(obuntu_aot_combine_pub_wrap)),
        ("_$s7Combine5EmptyV19completeImmediatelyACyxq_GSb_tcfC", crate::swift_entry_addr!(obuntu_aot_combine_pub_wrap)),
        ("_$s7Combine9PublisherPAAs5NeverO7FailureRtzrlE4sink12receiveValueAA14AnyCancellableCy6OutputQzc_tF", crate::swift_entry_addr!(obuntu_aot_combine_pub_sink)),
        ("_$s7Combine9PublisherPAAs5NeverO7FailureRtzrlE6assign2to2onAA14AnyCancellableCs24ReferenceWritableKeyPathCyqd__6OutputQzG_qd__tlF", crate::swift_entry_addr!(obuntu_aot_combine_pub_sink)),
        ("_$s7Combine9PublisherPAAs5NeverO7FailureRtzrlE6assign2toyAA9PublishedVABVy6OutputQz_Gz_tF", crate::swift_entry_addr!(obuntu_aot_combine_assign_published)),
        ("_$s7Combine9PublisherPAAE010eraseToAnyB0AA0eB0Vy6OutputQz7FailureQzGyF", crate::swift_entry_addr!(obuntu_aot_combine_erase_any_pub)),
        ("_$s7Combine9PublisherPAAE18eraseToAnyPublisherAA0eF0Vy6OutputQz7FailureQzGyF", crate::swift_entry_addr!(obuntu_aot_combine_erase_any_pub)),
        ("_$s7Combine12AnyPublisherVyACyxq_Gqd__c6OutputQyd__Rsz7FailureQyd__Rs_AA0C0Rd__lufC", crate::swift_entry_addr!(obuntu_aot_combine_erase_any_pub)),
        ("_$s7Combine9PublisherPAAE3mapyAA10PublishersO3MapVy_xqd__Gqd__6OutputQzclF", crate::swift_entry_addr!(obuntu_aot_combine_pub_wrap)),
        ("_$s7Combine9PublisherPAAE3mapyAA10PublishersO10MapKeyPathVy_xqd__Gs0fG0Cy6OutputQzqd__GlF", crate::swift_entry_addr!(obuntu_aot_combine_pub_wrap)),
        ("_$s7Combine9PublisherPAAE10compactMapyAA10PublishersO07CompactD0Vy_xqd__Gqd__Sg6OutputQzclF", crate::swift_entry_addr!(obuntu_aot_combine_pub_wrap)),
        ("_$s7Combine9PublisherPAAE6filteryAA10PublishersO6FilterVy_xGSb6OutputQzcF", crate::swift_entry_addr!(obuntu_aot_combine_pub_wrap)),
        ("_$s7Combine9PublisherPAAE13combineLatestyAA10PublishersO0aD0Vy_xqd__Gqd__AaBRd__7FailureQyd__AJRtzlF", crate::swift_entry_addr!(obuntu_aot_combine_pub_wrap)),
        ("_$s7Combine9PublisherPAAE13combineLatestyAA10PublishersO0A7Latest4Vy_xqd__qd_0_qd_1_Gqd___qd_0_qd_1_tAaBRd__AaBRd_0_AaBRd_1_7FailureQyd__AJRtzAJQyd_0_AKRSAJQyd_1_AMRSr1_lF", crate::swift_entry_addr!(obuntu_aot_combine_pub_wrap)),
        ("_$s7Combine9PublisherPAASQ6OutputRpzrlE16removeDuplicatesAA10PublishersO06RemoveE0Vy_xGyF", crate::swift_entry_addr!(obuntu_aot_combine_pub_wrap)),
        ("_$s7Combine9PublisherPAAE16removeDuplicates2byAA10PublishersO06RemoveD0Vy_xGSb6OutputQz_ALtc_tF", crate::swift_entry_addr!(obuntu_aot_combine_pub_wrap)),
        ("_$s7Combine9PublisherPAAE5delay3for9tolerance9scheduler7optionsAA10PublishersO5DelayVy_xqd__G17SchedulerTimeType_6StrideQYd___APSgqd__0J7OptionsQyd__SgtAA0J0Rd__lF", crate::swift_entry_addr!(obuntu_aot_combine_pub_wrap)),
        ("_$s7Combine9PublisherPAAE5firstAA10PublishersO5FirstVy_xGyF", crate::swift_entry_addr!(obuntu_aot_combine_pub_wrap)),
        ("_$s7Combine9PublisherPAAE5first5whereAA10PublishersO10FirstWhereVy_xGSb6OutputQzc_tF", crate::swift_entry_addr!(obuntu_aot_combine_pub_wrap)),
        ("_$s7Combine9PublisherPAAE6appendyAA10PublishersO11ConcatenateVy_xqd__Gqd__AaBRd__7FailureQyd__AJRtz6OutputQyd__AMRtzlF", crate::swift_entry_addr!(obuntu_aot_combine_pub_wrap)),
        ("_$s7Combine9PublisherPAAE6prefixyAA10PublishersO6OutputVy_xGSiF", crate::swift_entry_addr!(obuntu_aot_combine_pub_wrap)),
        ("_$s7Combine9PublisherPAAE7receive2on7optionsAA10PublishersO9ReceiveOnVy_xqd__Gqd___16SchedulerOptionsQyd__SgtAA0I0Rd__lF", crate::swift_entry_addr!(obuntu_aot_combine_pub_wrap)),
        ("_$s7Combine9PublisherPAAE7timeout_9scheduler7options11customErrorAA10PublishersO7TimeoutVy_xqd__G17SchedulerTimeType_6StrideQYd___qd__0J7OptionsQyd__Sg7FailureQzycSgtAA0J0Rd__lF", crate::swift_entry_addr!(obuntu_aot_combine_pub_wrap)),
        ("_$s7Combine9PublisherPAAE8debounce3for9scheduler7optionsAA10PublishersO8DebounceVy_xqd__G17SchedulerTimeType_6StrideQYd___qd__0I7OptionsQyd__SgtAA0I0Rd__lF", crate::swift_entry_addr!(obuntu_aot_combine_pub_wrap)),
        ("_$s7Combine9PublisherPAAE8throttle3for9scheduler6latestAA10PublishersO8ThrottleVy_xqd__G17SchedulerTimeType_6StrideQYd___qd__SbtAA0I0Rd__lF", crate::swift_entry_addr!(obuntu_aot_combine_pub_wrap)),
        ("_$s7Combine9PublisherPAAs5NeverO7FailureRtzAaB6OutputRpzAeH_AFRTzrlE14switchToLatestAA10PublishersO06SwitchgH0Vy_AIxGyF", crate::swift_entry_addr!(obuntu_aot_combine_pub_wrap)),
        ("_$s7Combine9PublisherPAAs5NeverO7FailureRtzrlE7flatMap13maxPublishers_AA0H0O04FlatF0Vy_qd__xGAA11SubscribersO6DemandV_qd__6OutputQzctAaBRd__AeFRtd__lF", crate::swift_entry_addr!(obuntu_aot_combine_pub_wrap)),
        ("_$s7Combine9PublisherPAAs5NeverO7FailureRtzrlE6valuesAA05AsyncB0VyxGvg", crate::swift_entry_addr!(obuntu_aot_combine_pub_wrap)),
        ("_$s7Combine14AsyncPublisherV04makeB8IteratorAC0E0Vyx_GyF", crate::swift_entry_addr!(obuntu_aot_combine_pub_wrap)),
        ("_$s7Combine10PublishersO0A6LatestVyAEy_xq_Gx_q_tcfC", crate::swift_entry_addr!(obuntu_aot_combine_pub_wrap)),
        ("_$s7Combine10PublishersO0A7Latest3VyAEy_xq_q0_Gx_q_q0_tcfC", crate::swift_entry_addr!(obuntu_aot_combine_pub_wrap)),
        ("_$s7Combine10PublishersO0A7Latest4VyAEy_xq_q0_q1_Gx_q_q0_q1_tcfC", crate::swift_entry_addr!(obuntu_aot_combine_pub_wrap)),
        ("_$s7Combine10PublishersO5MergeVyAEy_xq_Gx_q_tcfC", crate::swift_entry_addr!(obuntu_aot_combine_pub_wrap)),
        ("_$s7Combine10PublishersO9MergeManyVyAEy_xGqd__c7ElementQyd__RszSTRd__lufC", crate::swift_entry_addr!(obuntu_aot_combine_pub_wrap)),
        ("_$s7Combine10PublishersO9MergeManyVyAEy_xGxd_tcfC", crate::swift_entry_addr!(obuntu_aot_combine_pub_wrap)),
        ("_$s7Combine10PublishersO3MapV3mapyAEy_xqd__Gqd__q_clF", crate::swift_entry_addr!(obuntu_aot_combine_pub_wrap)),
        ("_$s7Combine10PublishersO10CompactMapV3mapyAEy_xqd__Gqd__q_clF", crate::swift_entry_addr!(obuntu_aot_combine_pub_wrap)),
        ("_$s7Combine11SubscribersO6DemandV9unlimitedAEvgZ", crate::swift_entry_addr!(obuntu_aot_combine_demand_unlim)),
        ("_$s7Combine11SubscribersO6DemandV4noneAEvgZ", crate::swift_entry_addr!(obuntu_aot_combine_demand_none)),
        ("_$s7Combine11SubscribersO6DemandV2eeoiySbAE_AEtFZ", crate::swift_entry_addr!(obuntu_aot_combine_demand_eq)),
        ("_$s7Combine32SchedulerTimeIntervalConvertibleP7secondsyxSdFZTj", crate::swift_entry_addr!(obuntu_aot_combine_sched_secs)),
        // Foundation KVO & NotificationCenter Publishing + KVO Observation
        ("_$s10Foundation37_KeyValueCodingAndObservingPublishingPAASo8NSObjectCRbzrlE9publisher3for7optionsAeAE0bcF9PublisherVy_xqd__Gs0B4PathCyxqd__G_So05NSKeycF7OptionsVtlF", crate::swift_entry_addr!(obuntu_aot_combine_kvo_pub)),
        ("_$sSo20NSNotificationCenterC10FoundationE9publisher3for6objectAbCE9PublisherVSo0A4Namea_yXlSgtF", crate::swift_entry_addr!(obuntu_aot_combine_notif_pub)),
        ("_$s10Foundation27_KeyValueCodingAndObservingPAAE7observe_7options13changeHandlerAA05NSKeyC11ObservationCs0B4PathCyxqd__G_So0kcF7OptionsVyx_AA0kC14ObservedChangeVyqd__GtctlF", crate::swift_entry_addr!(obuntu_aot_combine_kvo_observe)),
        ("_$s10Foundation27_KeyValueCodingAndObservingPAAE010willChangeC03forys0B4PathCyxqd__Gn_tlF", crate::swift_entry_addr!(obuntu_aot_combine_noop)),
        ("_$s10Foundation27_KeyValueCodingAndObservingPAAE09didChangeC03forys0B4PathCyxqd__Gn_tlF", crate::swift_entry_addr!(obuntu_aot_combine_noop)),
        ("_$s10Foundation21NSKeyValueObservationC10invalidateyyFTj", crate::swift_entry_addr!(obuntu_aot_combine_kvo_obs_inv)),
        ("_$s10Foundation21NSKeyValueObservationC10invalidateyyF", crate::swift_entry_addr!(obuntu_aot_combine_kvo_obs_inv)),
        ("_$s10Foundation24NSKeyValueObservedChangeV03newC0xSgvg", crate::swift_entry_addr!(obuntu_aot_combine_kvo_chg_get)),
        ("_$s10Foundation24NSKeyValueObservedChangeV03oldC0xSgvg", crate::swift_entry_addr!(obuntu_aot_combine_kvo_chg_get)),
        // Missing Publisher operators (prepend, dropFirst, handleEvents, scan, merge, filter)
        ("_$s7Combine9PublisherPAAE7prependyAA10PublishersO11ConcatenateVy_AF8SequenceVy_Say6OutputQzG7FailureQzGxGALd_tF", crate::swift_entry_addr!(obuntu_aot_combine_pub_wrap)),
        ("_$s7Combine9PublisherPAAE7prependyAA10PublishersO11ConcatenateVy_AF8SequenceVy_qd__7FailureQzGxGqd__STRd__7ElementQyd__6OutputRtzlF", crate::swift_entry_addr!(obuntu_aot_combine_pub_wrap)),
        ("_$s7Combine9PublisherPAAE7prependyAA10PublishersO11ConcatenateVy_qd__xGqd__AaBRd__7FailureQyd__AJRtz6OutputQyd__AMRtzlF", crate::swift_entry_addr!(obuntu_aot_combine_pub_wrap)),
        ("_$s7Combine9PublisherPAAE9dropFirstyAA10PublishersO4DropVy_xGSiF", crate::swift_entry_addr!(obuntu_aot_combine_pub_wrap)),
        ("_$s7Combine9PublisherPAAE9dropFirstAA10PublishersO4DropVy_xGyF", crate::swift_entry_addr!(obuntu_aot_combine_pub_wrap)),
        ("_$s7Combine9PublisherPAAE12handleEvents19receiveSubscription0E6Output0E10Completion0E6Cancel0E7RequestAA10PublishersO06HandleD0Vy_xGyAA0F0_pcSg_y0G0QzcSgyAA11SubscribersO0H0Oy_7FailureQzGcSgyycSgyAU6DemandVcSgtF", crate::swift_entry_addr!(obuntu_aot_combine_pub_wrap)),
        ("_$s7Combine9PublisherPAAE4scanyAA10PublishersO4ScanVy_xqd__Gqd___qd__qd___6OutputQztctlF", crate::swift_entry_addr!(obuntu_aot_combine_pub_wrap)),
        ("_$s7Combine9PublisherPAAE5merge4withAA10PublishersO5MergeVy_xqd__Gqd___tAaBRd__7FailureQyd__AKRtz6OutputQyd__ANRtzlF", crate::swift_entry_addr!(obuntu_aot_combine_pub_wrap)),
        ("_$s7Combine9PublisherPAAE5merge4with_AA10PublishersO6Merge3Vy_xqd__qd_0_Gqd___qd_0_tAaBRd__AaBRd_0_7FailureQyd__AKRtz6OutputQyd__ANRtzAKQyd_0_ALRSANQyd_0_AORSr0_lF", crate::swift_entry_addr!(obuntu_aot_combine_pub_wrap)),
        ("_$s7Combine10PublishersO6FilterV6filteryAEy_xGSb6OutputQzcF", crate::swift_entry_addr!(obuntu_aot_combine_pub_wrap)),
        // AnyCancellable initializers, Cancellable/Subscriber/Scheduler protocol thunks
        ("_$s7Combine14AnyCancellableCyACyyccfc", crate::swift_entry_addr!(obuntu_aot_combine_canc_init_cl)),
        ("_$s7Combine14AnyCancellableCyACyyccfC", crate::swift_entry_addr!(obuntu_aot_combine_canc_init_cl)),
        ("_$s7Combine14AnyCancellableCyACxcAA0C0RzlufC", crate::swift_entry_addr!(obuntu_aot_combine_canc_init_c)),
        ("_$s7Combine14AnyCancellableCyACxcAA0C0Rzlufc", crate::swift_entry_addr!(obuntu_aot_combine_canc_init_c)),
        ("_$s7Combine11CancellableP6cancelyyFTj", crate::swift_entry_addr!(obuntu_aot_combine_canc_cancel)),
        ("_$s7Combine18PassthroughSubjectC4send10completionyAA11SubscribersO10CompletionOy_q_G_tF", crate::swift_entry_addr!(obuntu_aot_combine_subj_send_comp)),
        ("_$s7Combine06CustomA21IdentifierConvertibleP07combineC0AA0aC0VvgTj", crate::swift_entry_addr!(obuntu_aot_combine_id)),
        ("_$s7Combine06CustomA21IdentifierConvertiblePAARlzCrlE07combineC0AA0aC0Vvg", crate::swift_entry_addr!(obuntu_aot_combine_id)),
        ("_$s7Combine10SubscriberP7receive12subscriptionyAA12Subscription_p_tFTj", crate::swift_entry_addr!(obuntu_aot_combine_noop)),
        ("_$s7Combine10SubscriberP7receiveyAA11SubscribersO6DemandV5InputQzFTj", crate::swift_entry_addr!(obuntu_aot_combine_demand_none)),
        ("_$s7Combine16AnySubscriberBoxCyACyxGxcfC", crate::swift_entry_addr!(obuntu_aot_combine_sub_box_init)),
        ("_$s7Combine17AnySubscriberBaseC7receive10completionyAA11SubscribersO10CompletionOy_q_G_tFTj", crate::swift_entry_addr!(obuntu_aot_combine_noop)),
        ("_$s7Combine17AnySubscriberBaseC7receive12subscriptionyAA12Subscription_p_tFTj", crate::swift_entry_addr!(obuntu_aot_combine_noop)),
        ("_$s7Combine17AnySubscriberBaseC7receiveyAA11SubscribersO6DemandVxFTj", crate::swift_entry_addr!(obuntu_aot_combine_demand_none)),
        ("_$s7Combine9SchedulerP16minimumTolerance0B8TimeType_6StrideQZvgTj", crate::swift_entry_addr!(obuntu_aot_combine_sched_now)),
        ("_$s7Combine9SchedulerP3now0B8TimeTypeQzvgTj", crate::swift_entry_addr!(obuntu_aot_combine_sched_now)),
        ("_$s7Combine9SchedulerP8schedule5after8interval9tolerance7options_AA11Cancellable_p0B8TimeTypeQz_AJ_6StrideQZAM0B7OptionsQzSgyyctFTj", crate::swift_entry_addr!(obuntu_aot_combine_sched_canc)),
        ("_$s7Combine9SchedulerP8schedule5after9tolerance7options_y0B8TimeTypeQz_AH_6StrideQZ0B7OptionsQzSgyyctFTj", crate::swift_entry_addr!(obuntu_aot_combine_noop)),
        ("_$s7Combine9SchedulerP8schedule7options_y0B7OptionsQzSg_yyctFTj", crate::swift_entry_addr!(obuntu_aot_combine_noop)),
        ("_$s7Combine9SchedulerPAAE8scheduleyyyycF", crate::swift_entry_addr!(obuntu_aot_combine_noop)),
        ("_$sSo16NSOperationQueueC10FoundationE8schedule5after8interval9tolerance7options_7Combine11Cancellable_pAbCE17SchedulerTimeTypeV_AL6StrideVAnbCE0K7OptionsVSgyyctF", crate::swift_entry_addr!(obuntu_aot_combine_sched_canc)),
        ("_$sSo9NSRunLoopC10FoundationE8schedule5after8interval9tolerance7options_7Combine11Cancellable_pAbCE17SchedulerTimeTypeV_AL6StrideVAnbCE0K7OptionsVSgyyctF", crate::swift_entry_addr!(obuntu_aot_combine_sched_canc)),
    ];

    #[cfg(not(target_arch = "x86_64"))]
    let funcs: &[(&'static str, usize)] = &[];

    for &(k, v) in funcs {
        syms.insert(k, v);
    }
}

#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
    use super::*;
    use crate::heap::{swift_release, SwiftHeapObject};
    use crate::metadata::swift_int_metadata;
    use crate::swiftcc::call_swift_thunk;

    #[test]
    fn combine_published_subjects_observable_and_cancellable_work() {
        let mut syms = HashMap::new();
        register_combine_symbols(&mut syms);

        for required in [
            "_$s7Combine9PublishedVMa",
            "_$s7Combine9PublishedVMn",
            "_$s7Combine9PublishedV12initialValueACyxGx_tcfC",
            "_$s7Combine9PublishedV14projectedValueAC9PublisherVyx_Gvg",
            "_$s7Combine9PublishedV14projectedValueAC9PublisherVyx_Gvs",
            "_$s7Combine9PublishedV18_enclosingInstance7wrapped7storagexqd___s24ReferenceWritableKeyPathCyqd__xGAHyqd__ACyxGGtcRld__CluigZ",
            "_$s7Combine9PublishedV18_enclosingInstance7wrapped7storagexqd___s24ReferenceWritableKeyPathCyqd__xGAHyqd__ACyxGGtcRld__CluisZ",
            "_$s7Combine9PublishedV18_enclosingInstance7wrapped7storagexqd___s24ReferenceWritableKeyPathCyqd__xGAHyqd__ACyxGGtcRld__CluiMZ",
            "_$s7Combine9PublishedV9PublisherVMn",
            "_$s7Combine9PublishedV9PublisherVyx_GAadAMc",
            "_$s7Combine16ObservableObjectMp",
            "_$s7Combine16ObservableObjectP0C19WillChangePublisherAC_AA0F0Tn",
            "_$s7Combine16ObservableObjectP16objectWillChange0ceF9PublisherQzvgTq",
            "_$s7Combine16ObservableObjectPA2A0bC9PublisherC0c10WillChangeD0RtzrlE06objecteF0AEvg",
            "_$s7Combine25ObservableObjectPublisherCMa",
            "_$s7Combine25ObservableObjectPublisherCMn",
            "_$s7Combine25ObservableObjectPublisherCAA0D0AAWP",
            "_$s7Combine25ObservableObjectPublisherC4sendyyF",
            "_$s7Combine25ObservableObjectPublisherCACycfC",
            "_$s7Combine25ObservableObjectPublisherCACycfc",
            "_$s7Combine12AnyPublisherVMa",
            "_$s7Combine12AnyPublisherVMn",
            "_$s7Combine14AnyCancellableCMa",
            "_$s7Combine14AnyCancellableC6cancelyyF",
            "_$s7Combine14AnyCancellableC5store2inyShyACGz_tF",
            "_$s7Combine18PassthroughSubjectCMa",
            "_$s7Combine18PassthroughSubjectCACyxq_GycfC",
            "_$s7Combine18PassthroughSubjectC4sendyyxF",
            "_$s7Combine19CurrentValueSubjectCMa",
            "_$s7Combine19CurrentValueSubjectCyACyxq_GxcfC",
            "_$s7Combine19CurrentValueSubjectC5valuexvg",
            "_$s7Combine19CurrentValueSubjectC5valuexvs",
            "_$s7Combine4JustVMa",
            "_$s7Combine5EmptyVMa",
            "_$s7Combine7SubjectPAAyt6OutputRtzrlE4sendyyF",
            "_$s7Combine9PublisherPAAs5NeverO7FailureRtzrlE4sink12receiveValueAA14AnyCancellableCy6OutputQzc_tF",
            "_$s7Combine9PublisherPAAE010eraseToAnyB0AA0eB0Vy6OutputQz7FailureQzGyF",
            "_$s7Combine9PublisherPAAE18eraseToAnyPublisherAA0eF0Vy6OutputQz7FailureQzGyF",
            "_$s25ObjectWillChangePublisher7Combine010ObservableA0PTl",
            "_$s16SchedulerOptions7Combine0A0PTl",
            "_$s17SchedulerTimeType7Combine0A0PTl",
            "_$s5Input7Combine15TopLevelDecoderPTl",
            "_$s6Output7Combine15TopLevelEncoderPTl",
        ] {
            assert!(syms.contains_key(required), "missing Combine symbol: {required}");
            assert_ne!(syms[required], 0);
        }

        let int_meta = swift_int_metadata();

        // 1. Published<Int>(initialValue: 42) -> indirect return + projectedValue
        let init_val: i64 = 42;
        let mut pub_storage = [0u64; 2];
        call_swift_thunk(
            syms["_$s7Combine9PublishedV12initialValueACyxGx_tcfC"] as u64,
            0,
            pub_storage.as_mut_ptr() as u64,
            &init_val as *const i64 as u64,
            int_meta as u64,
            0,
            0,
        );
        assert_ne!(pub_storage[0], 0);
        assert_eq!(pub_storage[1], int_meta as u64);
        let pbox = unsafe { &*(pub_storage[0] as *const PublishedBox) };
        assert_eq!(pbox.magic, PUBLISHED_BOX_MAGIC);
        assert_eq!(unsafe { *(pbox.value_ptr as *const i64) }, 42);

        let mut proj = [0u64; 2];
        call_swift_thunk(
            syms["_$s7Combine9PublishedV14projectedValueAC9PublisherVyx_Gvg"] as u64,
            pub_storage.as_mut_ptr() as u64,
            proj.as_mut_ptr() as u64,
            0,
            0,
            0,
            0,
        );
        assert_eq!(proj[0], pub_storage[0]);

        // 2. CurrentValueSubject<Int, Never>(100) -> value get / set / send
        let cv_init: i64 = 100;
        let (cv_ptr, _, _) = call_swift_thunk(
            syms["_$s7Combine19CurrentValueSubjectCyACyxq_GxcfC"] as u64,
            combine_types().t_current_value.meta as u64,
            0,
            &cv_init as *const i64 as u64,
            int_meta as u64,
            0,
            0,
        );
        assert_ne!(cv_ptr, 0);
        let mut got_val: i64 = 0;
        call_swift_thunk(
            syms["_$s7Combine19CurrentValueSubjectC5valuexvg"] as u64,
            cv_ptr,
            &mut got_val as *mut i64 as u64,
            0,
            0,
            0,
            0,
        );
        assert_eq!(got_val, 100);

        let cv_next: i64 = 250;
        call_swift_thunk(
            syms["_$s7Combine19CurrentValueSubjectC4sendyyxF"] as u64,
            cv_ptr,
            0,
            &cv_next as *const i64 as u64,
            0,
            0,
            0,
        );
        call_swift_thunk(
            syms["_$s7Combine19CurrentValueSubjectC5valuexvg"] as u64,
            cv_ptr,
            &mut got_val as *mut i64 as u64,
            0,
            0,
            0,
            0,
        );
        assert_eq!(got_val, 250);
        swift_release(cv_ptr as *mut SwiftHeapObject);

        // 3. PassthroughSubject + ObservableObjectPublisher + send()
        let (pt_ptr, _, _) = call_swift_thunk(
            syms["_$s7Combine18PassthroughSubjectCACyxq_GycfC"] as u64,
            combine_types().t_passthrough.meta as u64,
            0,
            0,
            0,
            0,
            0,
        );
        assert_ne!(pt_ptr, 0);
        call_swift_thunk(
            syms["_$s7Combine18PassthroughSubjectC4sendyyxF"] as u64,
            pt_ptr,
            0,
            &cv_next as *const i64 as u64,
            0,
            0,
            0,
        );
        assert_eq!(unsafe { (*(pt_ptr as *const CombineSubjectObject)).send_count }, 1);
        swift_release(pt_ptr as *mut SwiftHeapObject);

        let (obs_ptr, _, _) = call_swift_thunk(
            syms["_$s7Combine25ObservableObjectPublisherCACycfC"] as u64,
            combine_types().t_observable_object_publisher.meta as u64,
            0,
            0,
            0,
            0,
            0,
        );
        assert_ne!(obs_ptr, 0);
        call_swift_thunk(
            syms["_$s7Combine25ObservableObjectPublisherC4sendyyF"] as u64,
            obs_ptr,
            0,
            0,
            0,
            0,
            0,
        );
        assert_eq!(unsafe { (*(obs_ptr as *const CombineSubjectObject)).send_count }, 1);
        swift_release(obs_ptr as *mut SwiftHeapObject);

        // 4. Publisher.sink -> AnyCancellable -> cancel()
        let (canc_ptr, _, _) = call_swift_thunk(
            syms["_$s7Combine9PublisherPAAs5NeverO7FailureRtzrlE4sink12receiveValueAA14AnyCancellableCy6OutputQzc_tF"] as u64,
            0,
            0,
            0,
            0,
            0,
            0,
        );
        assert_ne!(canc_ptr, 0);
        call_swift_thunk(
            syms["_$s7Combine14AnyCancellableC6cancelyyF"] as u64,
            canc_ptr,
            0,
            0,
            0,
            0,
            0,
        );
        assert_eq!(unsafe { (*(canc_ptr as *const AnyCancellableObject)).cancelled }, 1);
        swift_release(canc_ptr as *mut SwiftHeapObject);

        // 5. SketchControllers KVO pipeline:
        //    NSObject.publisher(for:options:) -> map -> map -> prepend -> removeDuplicates -> dropFirst -> sink -> cancel
        for kvo_sym in [
            "_$s10Foundation37_KeyValueCodingAndObservingPublishingPAASo8NSObjectCRbzrlE9publisher3for7optionsAeAE0bcF9PublisherVy_xqd__Gs0B4PathCyxqd__G_So05NSKeycF7OptionsVtlF",
            "_$sSo8NSObjectC10FoundationE26KeyValueObservingPublisherVMa",
            "_$sSo8NSObjectC10FoundationE26KeyValueObservingPublisherVMn",
            "_$sSo8NSObjectC10FoundationE26KeyValueObservingPublisherVy_xq_G7Combine0F0ACMc",
            "_$sSo8NSObjectC10Foundation27_KeyValueCodingAndObservingACWP",
            "_$s7Combine10PublishersO8SequenceVMn",
            "_$s7Combine9PublisherPAAE7prependyAA10PublishersO11ConcatenateVy_AF8SequenceVy_Say6OutputQzG7FailureQzGxGALd_tF",
            "_$s7Combine9PublisherPAAE9dropFirstyAA10PublishersO4DropVy_xGSiF",
            "_$sSo20NSNotificationCenterC10FoundationE9PublisherVMa",
            "_$sSo20NSNotificationCenterC10FoundationE9PublisherVMn",
            "_$sSo20NSNotificationCenterC10FoundationE9publisher3for6objectAbCE9PublisherVSo0A4Namea_yXlSgtF",
            "_$s10Foundation21NSKeyValueObservationCMa",
            "_$s10Foundation21NSKeyValueObservationCMn",
            "_$s10Foundation21NSKeyValueObservationC10invalidateyyFTj",
            "_$s10Foundation27_KeyValueCodingAndObservingPAAE7observe_7options13changeHandlerAA05NSKeyC11ObservationCs0B4PathCyxqd__G_So0kcF7OptionsVyx_AA0kC14ObservedChangeVyqd__GtctlF",
        ] {
            assert!(syms.contains_key(kvo_sym), "missing KVO/Combine symbol: {kvo_sym}");
            assert_ne!(syms[kvo_sym], 0);
        }

        let mut kvo_pub = [0u64; 2];
        let fake_obj: u64 = 0x1000_2000;
        let fake_kp: u64 = 0x1000_3000;
        call_swift_thunk(
            syms["_$s10Foundation37_KeyValueCodingAndObservingPublishingPAASo8NSObjectCRbzrlE9publisher3for7optionsAeAE0bcF9PublisherVy_xqd__Gs0B4PathCyxqd__G_So05NSKeycF7OptionsVtlF"] as u64,
            fake_obj,
            kvo_pub.as_mut_ptr() as u64,
            fake_kp,
            1, // .new
            0,
            0,
        );
        assert_ne!(kvo_pub[0], 0);
        assert_eq!(kvo_pub[1], 1);
        let kbox = unsafe { &*(kvo_pub[0] as *const KvoPublisherBox) };
        assert_eq!(kbox.magic, KVO_PUBLISHER_MAGIC);
        assert_eq!(kbox.object, fake_obj as usize);
        assert_eq!(kbox.key_path_or_name, fake_kp as usize);
        assert_eq!(kbox.options, 1);

        // Chain through map -> map -> prepend -> removeDuplicates -> dropFirst -> sink
        let mut s_map1 = [0u64; 2];
        call_swift_thunk(syms["_$s7Combine9PublisherPAAE3mapyAA10PublishersO3MapVy_xqd__Gqd__6OutputQzclF"] as u64, kvo_pub.as_ptr() as u64, s_map1.as_mut_ptr() as u64, 0, 0, 0, 0);
        assert_eq!(s_map1[0], kvo_pub[0], "heap KvoPublisherBox must propagate across map");

        let mut s_map2 = [0u64; 2];
        call_swift_thunk(syms["_$s7Combine10PublishersO3MapV3mapyAEy_xqd__Gqd__q_clF"] as u64, s_map1.as_ptr() as u64, s_map2.as_mut_ptr() as u64, 0, 0, 0, 0);
        let mut s_pre = [0u64; 2];
        call_swift_thunk(syms["_$s7Combine9PublisherPAAE7prependyAA10PublishersO11ConcatenateVy_AF8SequenceVy_Say6OutputQzG7FailureQzGxGALd_tF"] as u64, s_map2.as_ptr() as u64, s_pre.as_mut_ptr() as u64, 0, 0, 0, 0);
        let mut s_dedup = [0u64; 2];
        call_swift_thunk(syms["_$s7Combine9PublisherPAASQ6OutputRpzrlE16removeDuplicatesAA10PublishersO06RemoveE0Vy_xGyF"] as u64, s_pre.as_ptr() as u64, s_dedup.as_mut_ptr() as u64, 0, 0, 0, 0);
        let mut s_drop = [0u64; 2];
        call_swift_thunk(syms["_$s7Combine9PublisherPAAE9dropFirstyAA10PublishersO4DropVy_xGSiF"] as u64, s_dedup.as_ptr() as u64, s_drop.as_mut_ptr() as u64, 1, 0, 0, 0);
        assert_eq!(s_drop[0], kvo_pub[0], "heap KvoPublisherBox must propagate across full chain");

        let (kvo_canc, _, _) = call_swift_thunk(
            syms["_$s7Combine9PublisherPAAs5NeverO7FailureRtzrlE4sink12receiveValueAA14AnyCancellableCy6OutputQzc_tF"] as u64,
            s_drop.as_ptr() as u64,
            0,
            0,
            0,
            0,
            0,
        );
        assert_ne!(kvo_canc, 0);
        assert!(!unsafe { (*(kvo_canc as *const AnyCancellableObject)).cancellable }.is_null());
        call_swift_thunk(syms["_$s7Combine11CancellableP6cancelyyFTj"] as u64, kvo_canc, 0, 0, 0, 0, 0);
        assert_eq!(unsafe { (*(kvo_canc as *const AnyCancellableObject)).cancelled }, 1);
        swift_release(kvo_canc as *mut SwiftHeapObject);

        // NSObject.observe(_:options:changeHandler:) -> NSKeyValueObservation -> invalidate()
        let (kvo_obs, _, _) = call_swift_thunk(
            syms["_$s10Foundation27_KeyValueCodingAndObservingPAAE7observe_7options13changeHandlerAA05NSKeyC11ObservationCs0B4PathCyxqd__G_So0kcF7OptionsVyx_AA0kC14ObservedChangeVyqd__GtctlF"] as u64,
            fake_obj,
            0,
            fake_kp,
            1,
            0,
            0,
        );
        assert_ne!(kvo_obs, 0);
        assert!(!unsafe { (*(kvo_obs as *const KvoObservationObject)).invalidated.load(Ordering::Acquire) });
        call_swift_thunk(syms["_$s10Foundation21NSKeyValueObservationC10invalidateyyFTj"] as u64, kvo_obs, 0, 0, 0, 0, 0);
        assert!(unsafe { (*(kvo_obs as *const KvoObservationObject)).invalidated.load(Ordering::Acquire) });
        swift_release(kvo_obs as *mut SwiftHeapObject);
    }

    #[test]
    fn combine_erase_to_any_publisher_no_stack_leak_and_os_version() {
        use crate::heap::swift_release;
        use crate::metadata::{make_optional_metadata, metadata_extra_inhabitants};

        let mut syms = HashMap::new();
        register_combine_symbols(&mut syms);
        crate::stdlib::register_stdlib_symbols(&mut syms);

        // 1. AnyPublisher<Int, Never> MUST be 8 bytes with xi = 0x7fffffff (Optional = 8 bytes)
        let int_meta = crate::stdlib::stdlib_types().t_int.meta;
        let never_meta = crate::stdlib::stdlib_types().t_never.meta;
        let any_pub_meta = combine_any_publisher_meta_accessor(0, int_meta, never_meta).value;
        assert_eq!(metadata_size(any_pub_meta), 8);
        assert_eq!(metadata_extra_inhabitants(any_pub_meta), 0x7fff_ffff);
        assert_eq!(metadata_size(make_optional_metadata(any_pub_meta)), 8);

        // 2. eraseToAnyPublisher on a stack-allocated publisher MUST:
        //    - NEVER clobber `f.indirect` (`x8`/`rax` unrelated live register!)
        //    - Return a real SwiftHeapObject (never the stack address!)
        //    - Support `swift_release` cleanly!
        let stack_pub = [0x1111_2222u64, 0x3333_4444u64];
        let mut live_x8_guard = [0xDEAD_BEEF_CAFE_0001u64, 0xDEAD_BEEF_CAFE_0002u64];
        let (erased, _, _) = call_swift_thunk(
            syms["_$s7Combine9PublisherPAAE010eraseToAnyB0AA0eB0Vy6OutputQz7FailureQzGyF"] as u64,
            stack_pub.as_ptr() as u64,
            live_x8_guard.as_mut_ptr() as u64,
            int_meta as u64,
            0,
            0,
            0,
        );
        assert_eq!(live_x8_guard[0], 0xDEAD_BEEF_CAFE_0001, "eraseToAnyPublisher must not touch x8/indirect");
        assert_eq!(live_x8_guard[1], 0xDEAD_BEEF_CAFE_0002);
        assert_ne!(erased, 0);
        assert_ne!(erased, stack_pub.as_ptr() as u64, "must never return stack address");
        assert!(is_swift_allocated_object(erased as *const c_void));

        // 3. handleEvents on a stack publisher must never store a stack pointer in word 0
        let mut handled = [0u64; 2];
        call_swift_thunk(
            syms["_$s7Combine9PublisherPAAE12handleEvents19receiveSubscription0E6Output0E10Completion0E6Cancel0E7RequestAA10PublishersO06HandleD0Vy_xGyAA0F0_pcSg_y0G0QzcSgyAA11SubscribersO0H0Oy_7FailureQzGcSgyycSgyAU6DemandVcSgtF"] as u64,
            stack_pub.as_ptr() as u64,
            handled.as_mut_ptr() as u64,
            0,
            0,
            0,
            0,
        );
        assert_ne!(handled[0], stack_pub.as_ptr() as u64);
        assert_eq!(handled[0], 0);

        // Clean release of the erased AnyPublisher box
        swift_release(erased as *mut SwiftHeapObject);

        // 4. Swift OS availability checks (`_stdlib_isOSVersionAtLeast`)
        assert!(syms.contains_key("_$ss26_stdlib_isOSVersionAtLeastyBi1_Bw_BwBwtF"));
        assert!(syms.contains_key("_$ss26_stdlib_isVariantOSVersionAtLeastyBi1_Bw_Bw_BwtF"));
        assert!(syms.contains_key("_$ss33_stdlib_isOSVersionAtLeastOrVariantyBi1_Bw_Bw_BwBwBwBwtF"));
        assert_eq!(crate::stdlib::swift_stdlib_is_os_version_at_least(14, 0, 0), 1);
        assert_eq!(crate::stdlib::swift_stdlib_is_os_version_at_least(15, 3, 0), 1);
        assert_eq!(crate::stdlib::swift_stdlib_is_os_version_at_least(15, 4, 0), 0);
        assert_eq!(crate::stdlib::swift_stdlib_is_os_version_at_least(16, 0, 0), 0);

        // 5. Published.projectedValue.get -> assign(to: &published) -> projectedValue.set (ChatGPT 0x313a8..0x3142c)
        let mut pub_field = [0u64; 2];
        let mut proj_stack = [0u64; 2];
        call_swift_thunk(
            syms["_$s7Combine9PublishedV14projectedValueAC9PublisherVyx_Gvg"] as u64,
            pub_field.as_mut_ptr() as u64,
            proj_stack.as_mut_ptr() as u64,
            int_meta as u64,
            0,
            0,
            0,
        );
        assert!(is_known_combine_box(proj_stack[0]));
        assert_eq!(pub_field[0], proj_stack[0]);
        assert!(syms.contains_key("_$s7Combine9PublisherPAAs5NeverO7FailureRtzrlE6assign2toyAA9PublishedVABVy6OutputQz_Gz_tF"));
        call_swift_thunk(
            syms["_$s7Combine9PublisherPAAs5NeverO7FailureRtzrlE6assign2toyAA9PublishedVABVy6OutputQz_Gz_tF"] as u64,
            stack_pub.as_ptr() as u64,
            0,
            proj_stack.as_mut_ptr() as u64,
            int_meta as u64,
            0,
            0,
        );
        let proj_copy = proj_stack;
        call_swift_thunk(
            syms["_$s7Combine9PublishedV14projectedValueAC9PublisherVyx_Gvs"] as u64,
            pub_field.as_mut_ptr() as u64,
            0,
            proj_copy.as_ptr() as u64,
            int_meta as u64,
            0,
            0,
        );
        assert_eq!(pub_field[0], proj_copy[0]);

        // 6. DeveloperToolsSupport.ImageResource & ColorResource (24B resilient structs)
        let mut sui_syms = HashMap::new();
        crate::developer_tools::register_developer_tools_symbols(&mut sui_syms);
        for name in [
            "_$s21DeveloperToolsSupport13ImageResourceVMa",
            "_$s21DeveloperToolsSupport13ImageResourceVMn",
            "_$s21DeveloperToolsSupport13ImageResourceVN",
            "_$s21DeveloperToolsSupport13ImageResourceVWV",
            "_$s21DeveloperToolsSupport13ImageResourceV4name6bundleACSS_So8NSBundleCtcfC",
            "_$s21DeveloperToolsSupport13ColorResourceVMa",
            "_$s21DeveloperToolsSupport13ColorResourceVMn",
            "_$s21DeveloperToolsSupport13ColorResourceVN",
            "_$s21DeveloperToolsSupport13ColorResourceVWV",
            "_$s21DeveloperToolsSupport13ColorResourceV4name6bundleACSS_So8NSBundleCtcfC",
            "_$sSo7NSImageC6AppKitE8resourceAB21DeveloperToolsSupport13ImageResourceV_tcfC",
            "_$sSo7NSColorC6AppKitE8resourceAB21DeveloperToolsSupport13ColorResourceV_tcfC",
        ] {
            assert!(sui_syms.contains_key(name), "missing DeveloperToolsSupport symbol: {name}");
        }
        assert_eq!(metadata_size(sui_syms["_$s21DeveloperToolsSupport13ImageResourceVN"] as *const c_void), 24);
        assert_eq!(metadata_size(sui_syms["_$s21DeveloperToolsSupport13ColorResourceVN"] as *const c_void), 24);
        let icon_name = crate::stdlib::SwiftString::from_bytes(b"DevIcon");
        let mut res_out = [0u64; 3];
        call_swift_thunk(
            sui_syms["_$s21DeveloperToolsSupport13ImageResourceV4name6bundleACSS_So8NSBundleCtcfC"] as u64,
            0,
            res_out.as_mut_ptr() as u64,
            icon_name.count_and_flags,
            icon_name.object,
            0x2000_0000,
            0,
        );
        assert_eq!(res_out[0], icon_name.count_and_flags);
        assert_eq!(res_out[1], icon_name.object);
        assert_eq!(res_out[2], 0x2000_0000);
    }
}
