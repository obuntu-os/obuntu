//! The reactive engine behind Combine: owned Swift values, demand, completions, and the
//! publisher / subscriber / subscription contracts, plus the bridges that let a Rust
//! subscriber listen to any Swift `Publisher` and a Swift `Subscriber` listen to us.
//!
//! The contracts are Combine's own: a subscriber gets exactly one subscription, then values
//! only up to the demand it asked for, then at most one completion; cancelling stops
//! everything. No engine lock is held while app code runs: it may ask for more, send or
//! cancel from inside any call.

use super::protocols::*;
use super::types::*;
use crate::rt::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

/// Locks a mutex even after a panic elsewhere.
pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------- owned values

/// An owned, initialised Swift value of type `md` in its own buffer.
pub struct Val {
    // Private: a closure that names a field captures a copy of just that field, and the value
    // is then destroyed before the closure runs. Going through a method captures the owner.
    p: u64,
    md: u64,
}
unsafe impl Send for Val {}
unsafe impl Sync for Val {}

impl Val {
    /// Address of the value.
    pub fn p(&self) -> u64 {
        self.p
    }
    /// Metadata of its type.
    pub fn md(&self) -> u64 {
        self.md
    }
    /// A copy of the value at `src`.
    pub fn copy(md: u64, src: u64) -> Val {
        Val::make(md, |p| init_copy(md, p, src))
    }
    /// Takes the value at `src` (which is left uninitialised).
    pub fn take(md: u64, src: u64) -> Val {
        Val::make(md, |p| init_take(md, p, src))
    }
    /// A value `fill` initialises.
    pub fn make(md: u64, fill: impl FnOnce(u64)) -> Val {
        Val::try_make(md, |p| {
            fill(p);
            Ok::<_, std::convert::Infallible>(())
        })
        .unwrap_or_else(|e| match e {})
    }
    /// A value `fill` initialises unless it fails.
    pub fn try_make<E>(md: u64, fill: impl FnOnce(u64) -> Result<(), E>) -> Result<Val, E> {
        let p = alloc(size_of(md).max(1), align_mask_of(md));
        match fill(p) {
            Ok(()) => Ok(Val { p, md }),
            Err(e) => {
                dealloc(p);
                Err(e)
            }
        }
    }
    /// `()`.
    pub fn void() -> Val {
        Val::make(known_type("yt"), |_| {})
    }
    /// Moves the value out to where `use_` puts it.
    pub fn consume<R>(self, use_: impl FnOnce(u64) -> R) -> R {
        let r = use_(self.p);
        dealloc(self.p);
        std::mem::forget(self);
        r
    }
    pub fn move_into(self, dst: u64) {
        let md = self.md;
        self.consume(|p| init_take(md, dst, p));
    }
}

impl Drop for Val {
    fn drop(&mut self) {
        destroy(self.md, self.p);
        dealloc(self.p);
    }
}

impl Clone for Val {
    fn clone(&self) -> Val {
        Val::copy(self.md, self.p)
    }
}

/// A Swift closure value `(fn, context)`, retained for as long as this lives.
pub struct Closure {
    // Private for the same reason as the fields of `Val`.
    f: u64,
    ctx: u64,
}
unsafe impl Send for Closure {}
unsafe impl Sync for Closure {}

impl Closure {
    /// The function's address.
    pub fn f(&self) -> u64 {
        self.f
    }
    /// Its context object.
    pub fn ctx(&self) -> u64 {
        self.ctx
    }
    /// From a guaranteed (+0) closure argument.
    pub fn borrowed(f: u64, ctx: u64) -> Closure {
        Closure { f, ctx: retain(ctx) }
    }
    /// From an owned (+1) closure argument.
    pub fn owned(f: u64, ctx: u64) -> Closure {
        Closure { f, ctx }
    }
    /// From the closure stored at `p`.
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
    /// Calls it with `args` (values of generic type by address) and an optional result
    /// buffer: the direct result, or the error it throws.
    pub fn call(&self, args: &[u64], indirect: u64) -> Result<u64, u64> {
        let r = call(self.f, self.ctx, indirect, args);
        if r.error != 0 { Err(r.error) } else { Ok(r.ints[0]) }
    }
    /// `(In) -> Out` into a new value.
    pub fn map(&self, args: &[u64], out: u64) -> Result<Val, u64> {
        Val::try_make(out, |p| self.call(args, p).map(|_| ()))
    }
    pub fn predicate(&self, args: &[u64]) -> Result<bool, u64> {
        self.call(args, 0).map(|r| r & 1 != 0)
    }
}

impl Drop for Closure {
    fn drop(&mut self) {
        release(self.ctx);
    }
}

impl Clone for Closure {
    fn clone(&self) -> Closure {
        Closure::borrowed(self.f, self.ctx)
    }
}

// ---------------------------------------------------------------- demand & completion

/// `Subscribers.Demand`: a count, where `Int.max + 1` is `unlimited`.
pub type Demand = u64;
pub const UNLIMITED: Demand = 1 << 63;

pub fn add(a: Demand, b: Demand) -> Demand {
    a.saturating_add(b).min(UNLIMITED)
}
/// The demand left after one value.
pub fn sub1(a: Demand) -> Demand {
    if a >= UNLIMITED { UNLIMITED } else { a.saturating_sub(1) }
}

#[derive(Clone)]
pub enum Completion {
    Finished,
    Failure(Val),
}

/// `Subscribers.Completion<Failure>` for `c`.
pub fn completion_to_swift(c: &Completion, failure: u64) -> Val {
    Val::make(completion_type(failure), |p| {
        if let Completion::Failure(v) = c {
            init_copy(failure, p, v.p);
        }
        store_nil(failure, p, matches!(c, Completion::Finished));
    })
}
pub fn completion_from_swift(p: u64, failure: u64) -> Completion {
    if is_nil(failure, p) { Completion::Finished } else { Completion::Failure(Val::copy(failure, p)) }
}

/// A failure of type `any Error` from a thrown error (+1, consumed).
pub fn failure_from_error(err: u64) -> Val {
    Val::make(error_existential(), |p| wr64(p, err))
}
pub fn error_existential() -> u64 {
    existential_of(known_protocol("s5ErrorP"))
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
    cancelled: AtomicBool,
}
impl Upstream {
    /// Stores the subscription; false (and the subscription is cancelled) when one was already
    /// stored or this side was cancelled first.
    pub fn set(&self, s: Arc<dyn Subscription>) -> bool {
        let mut g = lock(&self.s);
        if g.is_some() || self.cancelled.load(Ordering::Acquire) {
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
        let s = lock(&self.s).clone();
        if let Some(s) = s {
            s.request(d);
        }
    }
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        let s = lock(&self.s).take();
        if let Some(s) = s {
            s.cancel();
        }
    }
    /// Drops the subscription after the upstream finished (no cancel is sent).
    pub fn clear(&self) {
        lock(&self.s).take();
    }
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
}

// ---------------------------------------------------------------- any Swift publisher

/// A publisher value of any Swift type: subscribing goes straight to our implementation when
/// the type is one of ours, and through `receive(subscriber:)` otherwise.
#[derive(Clone)]
pub struct AnyPub {
    pub val: Val,
}

impl AnyPub {
    pub fn copy(md: u64, p: u64) -> AnyPub {
        AnyPub { val: Val::copy(md, p) }
    }
    pub fn output(&self) -> u64 {
        output_of(self.val.md)
    }
    pub fn failure(&self) -> u64 {
        failure_of(self.val.md)
    }
}

impl Pub for AnyPub {
    fn subscribe(&self, s: Arc<dyn Subscriber>) {
        let md = self.val.md;
        if let Some(p) = native_publisher(md, self.val.p) {
            return p.subscribe(s);
        }
        let (sub_md, sub_wt) = bridge_type(self.output(), self.failure());
        let sub = Val::make(sub_md, |p| wr64(p, bridge_value(s)));
        let wt = publisher_wt(md);
        call(witness(wt, PUB_RECEIVE), self.val.p, 0, &[sub.p, sub_md, sub_wt, md, wt]);
    }
}

// ---------------------------------------------------------------- any Swift subscriber

/// A Swift subscriber value (of any type) driven through its witness table.
pub struct SwiftSub {
    val: Val,
    wt: u64,
    failure: u64,
}

impl SwiftSub {
    pub fn new(md: u64, p: u64, wt: u64) -> Arc<SwiftSub> {
        let wt = if wt != 0 { wt } else { conforms(md, proto_subscriber()) };
        Arc::new(SwiftSub { failure: assoc(md, wt, SUB_FAILURE), val: Val::copy(md, p), wt })
    }
    fn call(&self, sym: &str, arg: u64) -> u64 {
        call(witness(self.wt, sym), self.val.p, 0, &[arg, self.val.md, self.wt]).ints[0]
    }
}

impl Subscriber for SwiftSub {
    fn receive_subscription(&self, s: Arc<dyn Subscription>) {
        self.call(SUB_RECEIVE_SUBSCRIPTION, subscription_existential(s).p);
    }
    fn receive(&self, value: Val) -> Demand {
        self.call(SUB_RECEIVE, value.p)
    }
    fn receive_completion(&self, c: Completion) {
        self.call(SUB_RECEIVE_COMPLETION, completion_to_swift(&c, self.failure).p);
    }
}
