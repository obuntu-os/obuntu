//! The reactive engine behind Combine: owned Swift values, demand, completions, and the
//! publisher / subscriber / subscription contracts, plus the bridges that let a Rust
//! subscriber listen to any Swift `Publisher` and a Swift `Subscriber` listen to us.
//!
//! The contracts are Combine's own: a subscriber gets exactly one subscription, then values
//! only up to the demand it asked for, then at most one completion; cancelling stops
//! everything; no subscriber method runs concurrently with another for the same subscriber.

use super::super::abi::{self, rd64, wr64};
use super::super::{conformance, desc, errors, generic, heap, metadata, protocols, stdlib};
use std::sync::{Arc, Mutex, OnceLock, Weak};

// ---------------------------------------------------------------- owned values

/// An owned, initialised Swift value of type `md` in its own heap buffer.
pub struct Val {
    pub p: u64,
    pub md: u64,
}
unsafe impl Send for Val {}
unsafe impl Sync for Val {}

fn buffer(md: u64) -> u64 {
    let size = metadata::size_of(md).max(1);
    heap::swift_slowAlloc(size + 16, metadata::align_mask_of(md).max(15))
}

impl Val {
    /// A copy of the value at `src`.
    pub fn copy(md: u64, src: u64) -> Val {
        let p = buffer(md);
        metadata::vwt_init_with_copy(md, p, src);
        Val { p, md }
    }
    /// Takes the value at `src` (which is left uninitialised).
    pub fn take(md: u64, src: u64) -> Val {
        let p = buffer(md);
        metadata::vwt_init_with_take(md, p, src);
        Val { p, md }
    }
    /// A buffer `fill` initialises (returns false when it did not, e.g. a thrown error).
    pub fn build(md: u64, fill: impl FnOnce(u64) -> bool) -> Option<Val> {
        let p = buffer(md);
        if fill(p) {
            Some(Val { p, md })
        } else {
            heap::swift_slowDealloc(p, 0, 0);
            None
        }
    }
    pub fn dup(&self) -> Val {
        Val::copy(self.md, self.p)
    }
    /// Moves the value out into `dst` and frees the buffer.
    pub fn move_into(self, dst: u64) {
        metadata::vwt_init_with_take(self.md, dst, self.p);
        heap::swift_slowDealloc(self.p, 0, 0);
        std::mem::forget(self);
    }
    /// Bytes of the value (for consumers that keep raw copies, e.g. async streams, which then
    /// own it: call `forget_contents` afterwards).
    pub fn bytes(&self) -> &[u8] {
        let n = metadata::size_of(self.md);
        if n == 0 {
            return &[];
        }
        unsafe { std::slice::from_raw_parts(self.p as *const u8, n) }
    }
    /// Frees the buffer without destroying the value (its ownership went elsewhere).
    pub fn forget_contents(self) {
        heap::swift_slowDealloc(self.p, 0, 0);
        std::mem::forget(self);
    }
}

impl Drop for Val {
    fn drop(&mut self) {
        metadata::vwt_destroy(self.md, self.p);
        heap::swift_slowDealloc(self.p, 0, 0);
    }
}

impl Clone for Val {
    fn clone(&self) -> Val {
        self.dup()
    }
}

thread_local! {
    /// The last closure the engine called on this thread: (function, first argument, result).
    pub static LAST_CALL: std::cell::Cell<(u64, u64, u64)> = const { std::cell::Cell::new((0, 0, 0)) };
}

/// A Swift closure value `(fn, context)`, retained for as long as this lives.
pub struct Closure {
    pub f: u64,
    pub ctx: u64,
}
unsafe impl Send for Closure {}
unsafe impl Sync for Closure {}

impl Closure {
    /// From a guaranteed (+0) closure argument.
    pub fn borrowed(f: u64, ctx: u64) -> Closure {
        if ctx != 0 {
            heap::swift_retain(ctx);
        }
        Closure { f, ctx }
    }
    /// From the thick function stored at `p` (16 bytes).
    pub fn at(p: u64) -> Option<Closure> {
        let f = rd64(p);
        (f != 0).then(|| Closure::borrowed(f, rd64(p + 8)))
    }
    pub fn none() -> Closure {
        Closure { f: 0, ctx: 0 }
    }
    pub fn is_some(&self) -> bool {
        self.f != 0
    }
    /// Calls it with `args` (indirect values by address) and an optional result buffer;
    /// returns the direct result and the thrown error (0 = none).
    pub fn call(&self, args: &[u64], indirect: u64) -> (u64, u64) {
        if self.f < 0x10000 {
            abi::fatal(&format!("Combine: called a closure with no function ({:#x}, context {:#x})\n{}", self.f, self.ctx, std::backtrace::Backtrace::force_capture()));
        }
        LAST_CALL.with(|l| l.set((self.f, args.first().copied().unwrap_or(0), indirect)));
        let mut c = abi::SwiftCall { func: self.f, self_: self.ctx, indirect, ..Default::default() };
        c.gpr[..args.len()].copy_from_slice(args);
        abi::invoke(&mut c);
        (c.ret[0], c.error)
    }
    /// `(In) -> Out` into a new value; `Err(error)` when it throws.
    pub fn map(&self, input: u64, out_md: u64) -> Result<Val, u64> {
        let mut err = 0;
        Val::build(out_md, |p| {
            err = self.call(&[input], p).1;
            err == 0
        })
        .ok_or(err)
    }
    pub fn predicate(&self, args: &[u64]) -> Result<bool, u64> {
        let (r, e) = self.call(args, 0);
        if e != 0 { Err(e) } else { Ok(r & 1 != 0) }
    }
}

impl Drop for Closure {
    fn drop(&mut self) {
        if self.ctx != 0 {
            heap::swift_release(self.ctx);
        }
    }
}

impl Clone for Closure {
    fn clone(&self) -> Closure {
        Closure::borrowed(self.f, self.ctx)
    }
}

// ---------------------------------------------------------------- demand & completion

/// `Subscribers.Demand` (`UInt`; `UInt.max` is unlimited).
pub type Demand = u64;
pub const UNLIMITED: Demand = u64::MAX;

pub fn add(a: Demand, b: Demand) -> Demand {
    if a == UNLIMITED || b == UNLIMITED { UNLIMITED } else { a.saturating_add(b).min(UNLIMITED - 1) }
}
pub fn sub1(a: Demand) -> Demand {
    if a == UNLIMITED { UNLIMITED } else { a.saturating_sub(1) }
}

pub enum Completion {
    Finished,
    Failure(Val),
}
impl Clone for Completion {
    fn clone(&self) -> Completion {
        match self {
            Completion::Finished => Completion::Finished,
            Completion::Failure(v) => Completion::Failure(v.dup()),
        }
    }
}

/// `Subscribers.Completion<Failure>`: laid out as `Optional<Failure>` (the failure is the
/// payload case, `finished` the one empty case).
pub fn completion_to_swift(c: &Completion, failure_md: u64) -> Val {
    let md = super::types::md_completion(failure_md);
    Val::build(md, |p| {
        match c {
            Completion::Finished => metadata::vwt_store_tag_sp(failure_md, p, 1, 1),
            Completion::Failure(v) => {
                metadata::vwt_init_with_copy(failure_md, p, v.p);
                metadata::vwt_store_tag_sp(failure_md, p, 0, 1);
            }
        }
        true
    })
    .unwrap()
}

pub fn completion_from_swift(p: u64, failure_md: u64) -> Completion {
    if metadata::vwt_get_tag_sp(failure_md, p, 1) != 0 {
        Completion::Finished
    } else {
        Completion::Failure(Val::copy(failure_md, p))
    }
}

/// `any Error` holding `failure` (an existential `Error` is passed through as is).
pub fn error_box(failure: &Val) -> u64 {
    if failure.md == error_existential() {
        return errors::swift_errorRetain(rd64(failure.p));
    }
    let wt = conformance::swift_conformsToProtocol2(failure.md, stdlib::proto_error());
    errors::swift_allocError(failure.md, wt, failure.p, 0).error
}

/// A failure of type `any Error` from a thrown error (+1, consumed).
pub fn failure_from_error(err: u64) -> Val {
    let md = error_existential();
    Val::build(md, |p| {
        wr64(p, err);
        true
    })
    .unwrap()
}

pub fn error_existential() -> u64 {
    static M: OnceLock<u64> = OnceLock::new();
    *M.get_or_init(|| metadata::existential_metadata(false, 0, &[stdlib::proto_error()]))
}

pub fn never() -> u64 {
    stdlib::md_never()
}

// ---------------------------------------------------------------- contracts

pub trait Subscription: Send + Sync {
    fn request(&self, demand: Demand);
    fn cancel(&self);
}

pub trait Subscriber: Send + Sync {
    fn receive_subscription(&self, s: Arc<dyn Subscription>);
    /// More demand to add to what was asked so far.
    fn receive(&self, value: Val) -> Demand;
    fn receive_completion(&self, c: Completion);
}

/// A publisher the engine can subscribe to: one of ours, or any Swift publisher through its
/// `Publisher` witness table.
pub trait Pub: Send + Sync {
    fn subscribe(&self, s: Arc<dyn Subscriber>);
}

/// A subscription that does nothing more (for publishers that complete at once).
pub struct Done;
impl Subscription for Done {
    fn request(&self, _: Demand) {}
    fn cancel(&self) {}
}
pub fn done() -> Arc<dyn Subscription> {
    Arc::new(Done)
}

/// Upstream subscription slot shared by operators: set once, cancelled once.
#[derive(Default)]
pub struct Upstream {
    s: Mutex<Option<Arc<dyn Subscription>>>,
    cancelled: std::sync::atomic::AtomicBool,
}
impl Upstream {
    /// Stores the subscription; false (and the subscription is cancelled) when one was already
    /// stored or this side was cancelled first.
    pub fn set(&self, s: Arc<dyn Subscription>) -> bool {
        let mut g = self.s.lock().unwrap_or_else(|e| e.into_inner());
        if g.is_some() || self.cancelled.load(std::sync::atomic::Ordering::Acquire) {
            drop(g);
            s.cancel();
            return false;
        }
        *g = Some(s);
        true
    }
    pub fn request(&self, d: Demand) {
        if d == 0 {
            return;
        }
        let s = self.s.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(s) = s {
            s.request(d);
        }
    }
    pub fn cancel(&self) {
        self.cancelled.store(true, std::sync::atomic::Ordering::Release);
        let s = self.s.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(s) = s {
            s.cancel();
        }
    }
    /// Drops the subscription after the upstream finished (no cancel is sent).
    pub fn clear(&self) {
        self.s.lock().unwrap_or_else(|e| e.into_inner()).take();
    }
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(std::sync::atomic::Ordering::Acquire)
    }
}

/// Downstream bookkeeping for sources and operators that buffer: demand asked for, whether a
/// completion was sent.
#[derive(Default)]
pub struct Downstream {
    pub demand: Demand,
    pub done: bool,
}

// ---------------------------------------------------------------- Swift protocols

pub const PUB_RECEIVE: &str = "_$s7Combine9PublisherP7receive10subscriberyqd___tAA10SubscriberRd__7FailureQyd__AGRtz5InputQyd__6OutputRtzlFTq";
pub const PUB_OUTPUT: &str = "_$s6Output7Combine9PublisherPTl";
pub const PUB_FAILURE: &str = "_$s7Failure7Combine9PublisherPTl";
pub const PUB_FAILURE_ERROR: &str = "_$s7Combine9PublisherP7FailureAC_s5ErrorTn";
pub const SUB_INPUT: &str = "_$s5Input7Combine10SubscriberPTl";
pub const SUB_FAILURE: &str = "_$s7Failure7Combine10SubscriberPTl";
pub const SUB_FAILURE_ERROR: &str = "_$s7Combine10SubscriberP7FailureAC_s5ErrorTn";
pub const SUB_BASE_ID: &str = "_$s7Combine10SubscriberPAA06CustomA21IdentifierConvertibleTb";
pub const SUB_RECEIVE_SUBSCRIPTION: &str = "_$s7Combine10SubscriberP7receive12subscriptionyAA12Subscription_p_tFTq";
pub const SUB_RECEIVE: &str = "_$s7Combine10SubscriberP7receiveyAA11SubscribersO6DemandV5InputQzFTq";
pub const SUB_RECEIVE_COMPLETION: &str = "_$s7Combine10SubscriberP7receive10completionyAA11SubscribersO10CompletionOy_7FailureQzG_tFTq";
pub const SUBSCRIPTION_REQUEST: &str = "_$s7Combine12SubscriptionP7requestyyAA11SubscribersO6DemandVFTq";
pub const SUBSCRIPTION_BASE_CANCELLABLE: &str = "_$s7Combine12SubscriptionPAA11CancellableTb";
pub const SUBSCRIPTION_BASE_ID: &str = "_$s7Combine12SubscriptionPAA06CustomA21IdentifierConvertibleTb";
pub const CANCELLABLE_CANCEL: &str = "_$s7Combine11CancellableP6cancelyyFTq";
pub const ID_GET: &str = "_$s7Combine06CustomA21IdentifierConvertibleP07combineC0AA0aC0VvgTq";

/// A `Combine` protocol descriptor (made here once; `Subject` and `ObservableObject` are
/// class-bound).
pub fn proto(name: &str) -> u64 {
    let class_bound = matches!(name, "Subject" | "ObservableObject");
    stdlib::make_protocol("Combine", name, 48, class_bound, 0)
}
pub fn proto_publisher() -> u64 {
    proto("Publisher")
}
pub fn proto_subscriber() -> u64 {
    proto("Subscriber")
}
pub fn proto_subscription() -> u64 {
    proto("Subscription")
}
pub fn proto_cancellable() -> u64 {
    proto("Cancellable")
}
pub fn proto_identifiable() -> u64 {
    proto("CustomCombineIdentifierConvertible")
}

/// The witness for requirement `sym` in table `wt` of protocol `p`.
pub fn witness(wt: u64, p: u64, sym: &str) -> u64 {
    let r = protocols::requirement(sym).unwrap_or(0);
    if r == 0 || wt == 0 {
        return 0;
    }
    let f = rd64(wt + (r - desc::protocol_requirements_base(p)));
    if f != 0 && f < 0x10000 {
        abi::fatal(&format!("Combine: witness table {wt:#x} has {f:#x} for {sym}\n{}", std::backtrace::Backtrace::force_capture()));
    }
    f
}

/// Slot of requirement `sym` in a table of protocol `p` (for filling our own tables).
pub fn slot(wt: u64, p: u64, sym: &str) -> u64 {
    let r = protocols::requirement(sym).unwrap_or(0);
    wt + (r - desc::protocol_requirements_base(p))
}

/// `T.Output` / `T.Failure` of a publisher type.
pub fn assoc(ty: u64, wt: u64, sym: &str) -> u64 {
    let p = proto_publisher();
    let base = desc::protocol_requirements_base(p);
    conformance::swift_getAssociatedTypeWitness(0, wt, ty, base, protocols::requirement(sym).unwrap_or(0)).value
}
pub fn output_of(ty: u64, wt: u64) -> u64 {
    assoc(ty, wt, PUB_OUTPUT)
}
pub fn failure_of(ty: u64, wt: u64) -> u64 {
    assoc(ty, wt, PUB_FAILURE)
}
pub fn publisher_wt(ty: u64) -> u64 {
    conformance::swift_conformsToProtocol2(ty, proto_publisher())
}

// ---------------------------------------------------------------- any Swift publisher

/// A publisher value of any Swift type: subscribing goes straight to our implementation when the
/// type is one of ours, and through `receive(subscriber:)` otherwise.
pub struct AnyPub {
    pub val: Val,
    pub wt: u64,
}

impl AnyPub {
    pub fn copy(md: u64, p: u64, wt: u64) -> AnyPub {
        let wt = if wt != 0 { wt } else { publisher_wt(md) };
        AnyPub { val: Val::copy(md, p), wt }
    }
    pub fn take(md: u64, p: u64, wt: u64) -> AnyPub {
        let wt = if wt != 0 { wt } else { publisher_wt(md) };
        AnyPub { val: Val::take(md, p), wt }
    }
    pub fn output(&self) -> u64 {
        output_of(self.val.md, self.wt)
    }
    pub fn failure(&self) -> u64 {
        failure_of(self.val.md, self.wt)
    }
    pub fn dup(&self) -> AnyPub {
        AnyPub { val: self.val.dup(), wt: self.wt }
    }
}

impl Pub for AnyPub {
    fn subscribe(&self, s: Arc<dyn Subscriber>) {
        if let Some(p) = super::types::native_publisher(self.val.md, self.val.p) {
            return p.subscribe(s);
        }
        let output = self.output();
        let failure = self.failure();
        let sub_md = super::types::md_bridge_subscriber(output, failure);
        let sub_wt = super::types::bridge_subscriber_wt(sub_md);
        let sub = Val::build(sub_md, |p| {
            wr64(p, super::types::bridge_box_new(s));
            true
        })
        .unwrap();
        let f = witness(self.wt, proto_publisher(), PUB_RECEIVE);
        if f == 0 {
            abi::fatal(&format!(
                "{} has no receive(subscriber:) (descriptor {:#x}, ours {}, table {:#x}, conformance {:#x})",
                generic::type_name(self.val.md, true),
                generic::descriptor_of(self.val.md),
                super::types::spec_of(self.val.md).is_some(),
                self.wt,
                if self.wt != 0 { rd64(self.wt) } else { 0 }
            ));
        }
        let mut c = abi::SwiftCall { func: f, self_: self.val.p, ..Default::default() };
        c.gpr[..5].copy_from_slice(&[sub.p, sub_md, sub_wt, self.val.md, self.wt]);
        abi::invoke(&mut c);
    }
}

// ---------------------------------------------------------------- any Swift subscriber

/// A Swift subscriber value (of any type) driven by the engine through its witness table.
pub struct SwiftSub {
    val: Val,
    wt: u64,
    input: u64,
    failure: u64,
    lock: Mutex<()>,
}

impl SwiftSub {
    pub fn new(md: u64, p: u64, wt: u64) -> Arc<SwiftSub> {
        let wt = if wt != 0 { wt } else { conformance::swift_conformsToProtocol2(md, proto_subscriber()) };
        let base = desc::protocol_requirements_base(proto_subscriber());
        let assoc = |sym| conformance::swift_getAssociatedTypeWitness(0, wt, md, base, protocols::requirement(sym).unwrap_or(0)).value;
        Arc::new(SwiftSub { input: assoc(SUB_INPUT), failure: assoc(SUB_FAILURE), val: Val::copy(md, p), wt, lock: Mutex::new(()) })
    }
    fn call(&self, sym: &str, args: &[u64]) -> u64 {
        let f = witness(self.wt, proto_subscriber(), sym);
        if f == 0 {
            return 0;
        }
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut c = abi::SwiftCall { func: f, self_: self.val.p, ..Default::default() };
        let n = args.len();
        c.gpr[..n].copy_from_slice(args);
        c.gpr[n] = self.val.md;
        c.gpr[n + 1] = self.wt;
        abi::invoke(&mut c);
        c.ret[0]
    }
}

impl Subscriber for SwiftSub {
    fn receive_subscription(&self, s: Arc<dyn Subscription>) {
        let ex = super::types::subscription_existential(s);
        self.call(SUB_RECEIVE_SUBSCRIPTION, &[ex.as_ptr() as u64]);
        super::types::subscription_existential_release(&ex);
    }
    fn receive(&self, value: Val) -> Demand {
        let v = if value.md == self.input { value } else { Val::copy(self.input, value.p) };
        self.call(SUB_RECEIVE, &[v.p])
    }
    fn receive_completion(&self, c: Completion) {
        let v = completion_to_swift(&c, self.failure);
        self.call(SUB_RECEIVE_COMPLETION, &[v.p]);
    }
}

// ---------------------------------------------------------------- small helpers

/// Locks a mutex even after a panic elsewhere.
pub fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A subscription that forwards to a closure pair (for simple operators).
pub struct FnSubscription<R: Fn(Demand) + Send + Sync, C: Fn() + Send + Sync> {
    pub request: R,
    pub cancel: C,
}
impl<R: Fn(Demand) + Send + Sync, C: Fn() + Send + Sync> Subscription for FnSubscription<R, C> {
    fn request(&self, d: Demand) {
        (self.request)(d)
    }
    fn cancel(&self) {
        (self.cancel)()
    }
}

/// Weak back-reference helper for subscriptions that point at their operator state.
pub fn weak<T: ?Sized>(a: &Arc<T>) -> Weak<T> {
    Arc::downgrade(a)
}

// ---------------------------------------------------------------- developer check

/// `OBUNTU_MAC_COMBINE_CHECK`: every value passing through an operator is checked for
/// existential containers that hold no real type (a corrupted value), naming the stage.
pub fn check_value(v: &Val, stage: &str) {
    static ON: OnceLock<bool> = OnceLock::new();
    if !*ON.get_or_init(|| std::env::var_os("OBUNTU_MAC_COMBINE_CHECK").is_some()) {
        return;
    }
    if let Some(bad) = find_bad(v.md, v.p, 0) {
        eprintln!("combine check: {stage}: bad value of type {} ({bad})\n{}", generic::type_name(v.md, true), std::backtrace::Backtrace::force_capture());
    }
}
fn valid_md(md: u64) -> bool {
    if md < 0x10000 || md & 7 != 0 {
        return false;
    }
    // metadata lives in a Mac image, in our own data, or on the heap: never on a stack
    let placed = md < 0x7000_0000_0000 || crate::loader::describe_mac_only(md).contains('+') || crate::loader::host_offset(md).contains('+');
    if !placed {
        return false;
    }
    let k = metadata::kind(md);
    let known = matches!(
        k,
        metadata::K_STRUCT | metadata::K_ENUM | metadata::K_OPTIONAL | metadata::K_OPAQUE | metadata::K_TUPLE | metadata::K_FUNCTION
            | metadata::K_EXISTENTIAL | metadata::K_METATYPE | metadata::K_OBJC_WRAPPER | metadata::K_EXISTENTIAL_METATYPE | metadata::K_FOREIGN_CLASS
    ) || k > 0x7ff;
    if !known {
        return false;
    }
    // its first value witness must be code: ours (dladdr finds it) or a Mac image's
    let f = rd64(metadata::vwt_of(md));
    f >= 0x10000 && (crate::rosetta::is_guest_code(f) || crate::loader::host_offset(f).contains('+') || crate::loader::describe_mac_only(f).contains('+'))
}
fn find_bad(md: u64, p: u64, depth: u32) -> Option<String> {
    if depth > 8 {
        return None;
    }
    match metadata::kind(md) {
        metadata::K_TUPLE => {
            for i in 0..metadata::tuple_count(md) {
                let (t, o) = metadata::tuple_elt(md, i);
                if let Some(b) = find_bad(t, p + o as u64, depth + 1) {
                    return Some(format!("element {i}: {b}"));
                }
            }
            None
        }
        // our Optional metadata has the plain enum kind
        k if k == metadata::K_OPTIONAL || generic::descriptor_of(md) == stdlib::desc_optional() => {
            let el = rd64(md + 16);
            if metadata::vwt_get_tag_sp(el, p, 1) == 0 {
                find_bad(el, p, depth + 1).map(|b| format!("some: {b}"))
            } else {
                None
            }
        }
        metadata::K_EXISTENTIAL => {
            if metadata::size_of(md) >= 32 {
                let ty = rd64(p + 24);
                if !valid_md(ty) {
                    return Some(format!("existential type word {ty:#x}"));
                }
            }
            None
        }
        _ => None,
    }
}
