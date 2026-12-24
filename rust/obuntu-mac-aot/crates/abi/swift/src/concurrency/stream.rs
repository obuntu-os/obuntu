//! `AsyncStream` and `AsyncThrowingStream`: a buffer between code that produces values and a
//! task that iterates over them.

use super::abi::*;
use super::protocols::*;
use super::task::{self, Parked};
use crate::combine::core::{error_existential, Closure, Val};
use crate::rt::*;
use crate::swiftcc::SwiftFrame;
use crate::{conformance, gtype, metadata};
use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::sync::{Arc, Mutex, OnceLock, Weak};

// ---------------------------------------------------------------- the types

/// The kinds of stream: `AsyncStream<Element>` and `AsyncThrowingStream<Element, Failure>`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Flavour {
    Plain,
    Throwing,
}
use Flavour::*;

impl Flavour {
    fn params(self) -> u16 {
        if self == Plain { 1 } else { 2 }
    }
}

/// Descriptors of a stream type and the types nested in it.
struct Types {
    stream: u64,
    continuation: u64,
    iterator: u64,
    policy: u64,
    yielded: u64,
    termination: u64,
}

fn reference() -> u64 {
    crate::combine::types::l_object()
}
fn types(flavour: Flavour) -> &'static Types {
    // Each has one stored property, a reference.
    fn one_reference(d: *const c_void, key: &[usize]) -> *const c_void {
        crate::tuple_meta::host_struct_metadata(d, key, &[reference() as usize])
    }
    fn policy(d: *const c_void, key: &[usize]) -> *const c_void {
        let int = known_type("Si") as usize;
        crate::tuple_meta::host_enum_metadata(d, key, &[int, int], 1)
    }
    fn yielded(d: *const c_void, key: &[usize]) -> *const c_void {
        crate::tuple_meta::host_enum_metadata(d, key, &[known_type("Si") as usize, key[0]], 1)
    }
    fn plain_termination(d: *const c_void, key: &[usize]) -> *const c_void {
        crate::tuple_meta::host_enum_metadata(d, key, &[], 2)
    }
    fn throwing_termination(d: *const c_void, key: &[usize]) -> *const c_void {
        crate::tuple_meta::host_enum_metadata(d, key, &[optional_of(key[1] as u64) as usize], 1)
    }
    static T: [OnceLock<Types>; 2] = [const { OnceLock::new() }; 2];
    T[flavour as usize].get_or_init(|| {
        let (name, key) = if flavour == Plain { ("AsyncStream", "ScS") } else { ("AsyncThrowingStream", "Scs") };
        let error = known_protocol("s5ErrorP");
        let requirements: &[(u16, u64)] = if flavour == Plain { &[] } else { &[(1, error)] };
        let params = flavour.params();
        let known = |d: u64, suffix: &str| {
            metadata::register_host_generic_name(&format!("{key}{suffix}"), d as *const c_void);
            d
        };
        let stream = known(gtype::struct_descriptor(gtype::module_descriptor("Swift"), name, params, requirements, 0, one_reference), "");
        let nested = |name: &str| gtype::struct_descriptor(stream, name, params, requirements, 0, one_reference);
        let continuation = known(nested("Continuation"), "12ContinuationV");
        let choice = |name: &str, cases, make| {
            let d = gtype::enum_descriptor(continuation, name, params, requirements, cases, make);
            known(d, &format!("12ContinuationV{}{name}O", name.len()))
        };
        Types {
            stream,
            continuation,
            iterator: known(nested("Iterator"), "8IteratorV"),
            policy: choice("BufferingPolicy", [2, 1], policy),
            yielded: choice("YieldResult", [2, 1], yielded),
            termination: match flavour {
                Plain => choice("Termination", [0, 2], plain_termination),
                Throwing => choice("Termination", [1, 1], throwing_termination),
            },
        }
    })
}

/// How many values wait for the reader, and which go when there are too many.
#[derive(Clone, Copy)]
enum Policy {
    Unbounded,
    Oldest(usize),
    Newest(usize),
}
const POLICY_OLDEST: u32 = 0;
const POLICY_NEWEST: u32 = 1;
const POLICY_UNBOUNDED: u32 = 2;
const YIELD_ENQUEUED: u32 = 0;
const YIELD_DROPPED: u32 = 1;
const YIELD_TERMINATED: u32 = 2;

// ---------------------------------------------------------------- the buffer

/// How a stream ended: with the error (+1) the reader gets last, if it failed.
#[derive(Default)]
struct End {
    error: u64,
}

struct Buffer {
    element: u64,
    /// `Never` for streams that cannot fail.
    failure: u64,
    flavour: Flavour,
    policy: Policy,
    state: Mutex<BufferState>,
}
#[derive(Default)]
struct BufferState {
    values: VecDeque<Val>,
    end: Option<End>,
    readers: VecDeque<Parked>,
    on_termination: Option<Closure>,
}
impl Drop for Buffer {
    fn drop(&mut self) {
        self.cancel();
        if let Some(End { error }) = &self.state.get_mut().unwrap().end {
            release(*error);
        }
    }
}

enum Yielded {
    Enqueued(usize),
    Dropped(Val),
    Terminated,
}

impl Buffer {
    fn put(&self, value: Val) -> Yielded {
        let mut s = self.state.lock().unwrap();
        if s.end.is_some() {
            return Yielded::Terminated;
        }
        let limit = match self.policy {
            Policy::Unbounded => usize::MAX,
            Policy::Oldest(n) | Policy::Newest(n) => n,
        };
        // A reader that waits takes a value however small the buffer is.
        let reader = s.readers.pop_front();
        if reader.is_none() && s.values.len() >= limit {
            return match self.policy {
                Policy::Newest(n) if n > 0 => {
                    let old = s.values.pop_front().unwrap();
                    s.values.push_back(value);
                    Yielded::Dropped(old)
                }
                _ => Yielded::Dropped(value),
            };
        }
        s.values.push_back(value);
        let left = if limit == usize::MAX { i64::MAX as usize } else { limit.saturating_sub(s.values.len() - reader.is_some() as usize) };
        drop(s);
        if let Some(r) = reader {
            r.wake();
        }
        Yielded::Enqueued(left)
    }

    /// Ends the stream (once): `error` is +1.
    fn finish(&self, error: u64, cancelled: bool) {
        let mut s = self.state.lock().unwrap();
        if s.end.is_some() {
            drop(s);
            return release(error);
        }
        s.end = Some(End { error });
        let handler = s.on_termination.take();
        let readers = std::mem::take(&mut s.readers);
        drop(s);
        if let Some(h) = handler {
            self.tell(&h, error, cancelled);
        }
        readers.into_iter().for_each(Parked::wake);
    }
    fn cancel(&self) {
        self.finish(0, true);
    }
    /// Calls `onTermination` with the reason.
    fn tell(&self, handler: &Closure, error: u64, cancelled: bool) {
        let args: &[u64] = if self.flavour == Plain { &[self.element] } else { &[self.element, self.failure] };
        let reason = gtype::instantiate(types(self.flavour).termination, args);
        let v = Val::make(reason, |p| match (self.flavour, cancelled) {
            (Plain, _) => enum_inject(reason, p, cancelled as u32),
            (Throwing, true) => enum_inject(reason, p, 1),
            (Throwing, false) => {
                if error != 0 {
                    task::store_failure(self.failure, p, error);
                }
                store_nil(self.failure, p, error == 0);
                enum_inject(reason, p, 0);
            }
        });
        let _ = handler.call(&[v.p()], 0);
    }

    /// Takes the next value to `result`, as an optional, or gives `after` the error (+1).
    fn next(self: Arc<Self>, result: u64, after: Box<dyn FnOnce(u64)>) {
        let mut s = self.state.lock().unwrap();
        let t = self.element;
        if let Some(v) = s.values.pop_front() {
            drop(s);
            v.move_into(result);
            store_nil(t, result, false);
            return after(0);
        }
        if let Some(end) = &mut s.end {
            let error = std::mem::take(&mut end.error);
            drop(s);
            if error == 0 {
                store_nil(t, result, true);
            }
            return after(error);
        }
        let again = self.clone();
        s.readers.push_back(task::park(move || again.next(result, after)));
    }

    /// The same for a task: cancelling it ends the stream.
    fn next_in_task(self: Arc<Self>, result: u64, after: impl FnOnce(u64) + 'static) {
        let weak: Weak<Buffer> = Arc::downgrade(&self);
        let record = task::on_cancel(move || {
            if let Some(b) = weak.upgrade() {
                b.cancel();
            }
        });
        self.next(result, Box::new(move |error| {
            task::remove_cancellation_handler(record);
            after(error);
        }));
    }
}

// ---------------------------------------------------------------- objects

/// What a `Continuation` refers to.
fn storage_class() -> &'static BoxClass<Arc<Buffer>> {
    static C: OnceLock<BoxClass<Arc<Buffer>>> = OnceLock::new();
    C.get_or_init(|| BoxClass::new("_AsyncStreamStorage"))
}

/// Where a stream's values come from.
enum Source {
    Buffer(Arc<Buffer>),
    /// A closure asked for each one, until it gives nil; and one to call if that is cut short.
    Unfolding { element: u64, produce: Mutex<Option<Arc<Closure>>>, on_cancel: Option<Closure> },
}
impl Drop for Source {
    fn drop(&mut self) {
        // The stream and its iterators are gone: nobody will read.
        if let Source::Buffer(b) = self {
            b.cancel();
        }
    }
}
/// What a stream and its iterators refer to.
fn source_class() -> &'static BoxClass<Arc<Source>> {
    static C: OnceLock<BoxClass<Arc<Source>>> = OnceLock::new();
    C.get_or_init(|| BoxClass::new("_AsyncStreamContext"))
}

fn buffer_at(p: u64) -> &'static Arc<Buffer> {
    storage_class().get(rd64(p)).unwrap_or_else(|| fatal("not a stream's continuation"))
}
fn source_at(p: u64) -> Arc<Source> {
    source_class().get(rd64(p)).unwrap_or_else(|| fatal("not an async stream")).clone()
}

impl Source {
    fn next(self: Arc<Self>, result: u64, ctx: u64, after: impl FnOnce(u64) + 'static) {
        match &*self {
            Source::Buffer(b) => {
                // The iterator that waits keeps the stream from being taken for abandoned.
                let b = b.clone();
                b.next_in_task(result, move |error| {
                    drop(self);
                    after(error);
                });
            }
            Source::Unfolding { element, produce, .. } => {
                let element = *element;
                let Some(closure) = produce.lock().unwrap().clone() else {
                    store_nil(element, result, true);
                    return after(0);
                };
                let weak = Arc::downgrade(&self);
                let record = task::on_cancel(move || {
                    let Some(s) = weak.upgrade() else { return };
                    let Source::Unfolding { produce, on_cancel, .. } = &*s else { return };
                    let was_running = produce.lock().unwrap().take().is_some();
                    if let (true, Some(c)) = (was_running, on_cancel) {
                        let _ = c.call(&[], 0);
                    }
                });
                call_async(closure.f(), ctx, closure.ctx(), &[result], Box::new(move |r| {
                    let _running = closure;
                    task::remove_cancellation_handler(record);
                    if r.error != 0 || is_nil(element, result) {
                        if let Source::Unfolding { produce, .. } = &*self {
                            let ended = produce.lock().unwrap().take();
                            drop(ended);
                        }
                    }
                    after(r.error);
                }));
            }
        }
    }
}

// ---------------------------------------------------------------- the methods

/// The policy at `p`, of type `BufferingPolicy` for these arguments.
fn read_policy(flavour: Flavour, args: &[u64], p: u64) -> Policy {
    let md = gtype::instantiate(types(flavour).policy, args);
    let n = (rd64(p) as i64).max(0) as usize;
    match enum_case(md, p) {
        POLICY_OLDEST => Policy::Oldest(n),
        POLICY_NEWEST => Policy::Newest(n),
        _ => Policy::Unbounded,
    }
}
fn new_buffer(flavour: Flavour, args: &[u64], policy: u64) -> Arc<Buffer> {
    let failure = args.get(1).copied().unwrap_or_else(|| known_type("s5NeverO"));
    Arc::new(Buffer { element: args[0], failure, flavour, policy: read_policy(flavour, args, policy), state: Mutex::default() })
}
fn new_stream(b: Arc<Buffer>) -> u64 {
    source_class().make(Arc::new(Source::Buffer(b)))
}

/// Allocates a real `AsyncStream<element>` whose buffer is already finished (so iterating it
/// yields `nil` immediately and releasing it cleans up properly).
pub fn make_finished_stream(element: u64) -> u64 {
    let b = Arc::new(Buffer {
        element,
        failure: known_type("s5NeverO"),
        flavour: Plain,
        policy: Policy::Unbounded,
        state: Mutex::default(),
    });
    b.finish(0, false);
    new_stream(b)
}

macro_rules! entries {
    ($($entry:ident, $body:ident, |$f:ident| $e:expr;)*) => {$(
        extern "C" fn $body($f: &mut SwiftFrame) {
            $e
        }
        crate::swift_entry!($entry, $body);
    )*};
}
entries! {
    // makeStream(of:bufferingPolicy:): arg0 = &stream, arg1 = &continuation, arg3 = &policy, arg4 = Element
    obuntu_aot_stream_make, b_make, |f| make(f.arg(0), f.arg(1), new_buffer(Plain, &[f.arg(4)], f.arg(3)));
    // makeStream(of:throwing:bufferingPolicy:): the failure is `any Error`; its type is no argument
    obuntu_aot_stream_make_throwing, b_make_throwing, |f| make(f.arg(0), f.arg(1), new_buffer(Throwing, &[f.arg(4), error_existential()], f.arg(3)));
    // init(_:bufferingPolicy:_:): arg1 = &policy, arg2-3 = the closure given the continuation, arg4 = Element
    obuntu_aot_stream_build, b_build, |f| build(f, new_buffer(Plain, &[f.arg(4)], f.arg(1)));
    obuntu_aot_stream_build_throwing, b_build_throwing, |f| build(f, new_buffer(Throwing, &[f.arg(4), error_existential()], f.arg(1)));
    // init(unfolding:onCancel:): arg0-1 = the closure, arg2-3 = the handler, arg4 = Element
    obuntu_aot_stream_unfold, b_unfold, |f| {
        let on_cancel = (f.arg(2) != 0).then(|| Closure::owned(f.arg(2), f.arg(3)));
        unfold(f, f.arg(4), on_cancel);
    };
    // init(unfolding:): arg0-1 = the closure, arg2 = Element
    obuntu_aot_stream_unfold_throwing, b_unfold_throwing, |f| unfold(f, f.arg(2), None);
    // makeAsyncIterator(): self = &stream (borrowed); iterator takes a new retain
    obuntu_aot_stream_iterator, b_iterator, |f| {
        let s = rd64(f.self_);
        retain(s);
        wr64(f.indirect, s);
    };
    // The witness: self = &stream (+1, consumed by AsyncSequence.makeAsyncIterator)
    obuntu_aot_stream_iterator_witness, b_iterator_witness, |f| wr64(f.indirect, rd64(f.self_));
    // next(), next(isolation:): self = &iterator, arg0 = result
    obuntu_aot_stream_next, b_next, |f| {
        let ctx = f.async_ctx;
        source_at(f.self_).next(f.arg(0), ctx, move |error| finish(ctx, &[], error));
    };
    // Continuation.yield(_:): self = &continuation, arg0 = &value (+1), arg1 = Self
    obuntu_aot_stream_yield, b_yield, |f| yield_value(f, f.arg(1), |b| Val::take(b.element, f.arg(0)));
    // yield() where Element == (): arg0 = Self
    obuntu_aot_stream_yield_void, b_yield_void, |f| yield_value(f, f.arg(0), |_| Val::void());
    obuntu_aot_stream_finish, b_finish, |f| buffer_at(f.self_).finish(0, false);
    // finish(throwing:): arg0 = &error, an optional (+1)
    obuntu_aot_stream_finish_throwing, b_finish_throwing, |f| {
        let b = buffer_at(f.self_);
        let (at, failure) = (f.arg(0), b.failure);
        let error = if is_nil(failure, at) {
            0
        } else if failure == error_existential() {
            rd64(at)
        } else {
            let e = super::box_error(failure, at);
            destroy(failure, at);
            e
        };
        b.finish(error, false);
    };
    // onTermination = ...: arg0-1 = the closure (+1) or nil
    obuntu_aot_stream_on_termination, b_on_termination, |f| {
        let new = (f.arg(0) != 0).then(|| Closure::owned(f.arg(0), f.arg(1)));
        let b = buffer_at(f.self_);
        let mut s = b.state.lock().unwrap();
        let old = if s.end.is_none() { std::mem::replace(&mut s.on_termination, new) } else { new };
        drop(s);
        drop(old);
    };
}

fn make(stream: u64, continuation: u64, b: Arc<Buffer>) {
    wr64(stream, new_stream(b.clone()));
    wr64(continuation, storage_class().make(b));
}
fn build(f: &mut SwiftFrame, b: Arc<Buffer>) {
    let continuation = Val::make(reference(), |p| wr64(p, storage_class().make(b.clone())));
    let stream = new_stream(b);
    call(f.arg(2), f.arg(3), 0, &[continuation.p()]);
    wr64(f.indirect, stream);
}
fn unfold(f: &mut SwiftFrame, element: u64, on_cancel: Option<Closure>) {
    let produce = Mutex::new(Some(Arc::new(Closure::owned(f.arg(0), f.arg(1)))));
    wr64(f.indirect, source_class().make(Arc::new(Source::Unfolding { element, produce, on_cancel })));
}
fn yield_value(f: &SwiftFrame, continuation: u64, value: impl FnOnce(&Buffer) -> Val) {
    let b = buffer_at(f.self_);
    let args: Vec<u64> = (0..b.flavour.params() as usize).map(|i| generic_arg(continuation, i)).collect();
    let md = gtype::instantiate(types(b.flavour).yielded, &args);
    let case = match b.put(value(b)) {
        Yielded::Enqueued(left) => {
            wr64(f.indirect, left as u64);
            YIELD_ENQUEUED
        }
        Yielded::Dropped(v) => {
            v.move_into(f.indirect);
            YIELD_DROPPED
        }
        Yielded::Terminated => YIELD_TERMINATED,
    };
    enum_inject(md, f.indirect, case);
}

// ---------------------------------------------------------------- conformances and symbols

/// Defines `T: AsyncIteratorProtocol` for the types `d` describes. Its `Element` is argument
/// 0; `failure` tells the other type; `next` serves both requirements.
pub fn define_iterator(d: u64, conformance: fn(u64) -> Vec<(usize, u64)>) -> u64 {
    conformance::define(d, protocol("AsyncIteratorProtocol"), None, conformance)
}
/// Witnesses of an iterator with these types whose `next()` is the function pointer `next`.
/// `next(isolation:)` is made from it by the protocol's default.
pub fn iterator_witnesses(element: u64, failure: u64, next: u64) -> Vec<(usize, u64)> {
    vec![
        (slot(ITERATOR_ELEMENT), element),
        (slot(ITERATOR_FAILURE), failure),
        (slot(ITERATOR_FAILURE_ERROR), conforms(failure, known_protocol("s5ErrorP"))),
        (slot(ITERATOR_NEXT), next),
        (slot(ITERATOR_NEXT_ISOLATED), isolated_default()),
    ]
}
fn isolated_default() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| function_pointer(crate::swift_entry_addr!(obuntu_aot_next_isolated_default)) as u64)
}
pub fn sequence_witnesses(iterator: u64, element: u64, failure: u64, make: usize) -> Vec<(usize, u64)> {
    vec![
        (slot(SEQUENCE_ITERATOR), iterator),
        (slot(SEQUENCE_ELEMENT), element),
        (slot(SEQUENCE_FAILURE), failure),
        (slot(SEQUENCE_ITERATOR_CONFORMS), conforms(iterator, protocol("AsyncIteratorProtocol"))),
        (slot(SEQUENCE_FAILURE_ERROR), conforms(failure, known_protocol("s5ErrorP"))),
        (slot(SEQUENCE_MAKE_ITERATOR), make as u64),
    ]
}
fn stream_next() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| function_pointer(crate::swift_entry_addr!(obuntu_aot_stream_next)) as u64)
}

macro_rules! accessors {
    ($($name:ident, $flavour:ident, $field:ident;)*) => {$(
        extern "C" fn $name(_request: usize, a: usize, b: usize, c: usize) -> metadata::MetadataResponse {
            gtype::access(types($flavour).$field, [a, b, c])
        }
    )*};
}
accessors! {
    ma_s, Plain, stream; ma_sc, Plain, continuation; ma_si, Plain, iterator;
    ma_sp, Plain, policy; ma_sy, Plain, yielded; ma_st, Plain, termination;
    ma_t, Throwing, stream; ma_tc, Throwing, continuation; ma_ti, Throwing, iterator;
    ma_tp, Throwing, policy; ma_ty, Throwing, yielded; ma_tt, Throwing, termination;
}

static CASES: [u32; 3] = [0, 1, 2];

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let mut add = |name: String, v: usize| {
        syms.insert(name.leak(), v);
    };
    type Accessor = extern "C" fn(usize, usize, usize, usize) -> metadata::MetadataResponse;
    let accessors: [[Accessor; 6]; 2] = [[ma_s, ma_sc, ma_si, ma_sp, ma_sy, ma_st], [ma_t, ma_tc, ma_ti, ma_tp, ma_ty, ma_tt]];
    for flavour in [Plain, Throwing] {
        let t = types(flavour);
        let key = if flavour == Plain { "_$sScS" } else { "_$sScs" };
        let names = ["", "12ContinuationV", "8IteratorV", "12ContinuationV15BufferingPolicyO", "12ContinuationV11YieldResultO", "12ContinuationV11TerminationO"];
        let descriptors = [t.stream, t.continuation, t.iterator, t.policy, t.yielded, t.termination];
        for ((name, d), ma) in names.iter().zip(descriptors).zip(accessors[flavour as usize]) {
            add(format!("{key}{name}Mn"), d as usize);
            add(format!("{key}{name}Ma"), ma as *const () as usize);
        }
        // The case numbers, spelled with the type's own arguments.
        let bound = if flavour == Plain { "x__G" } else { "xq___G" };
        let tail = if flavour == Plain { "l" } else { "s5ErrorR_r0_l" };
        for (what, case) in [
            (format!("15BufferingPolicyO15bufferingOldestyADy{bound}SicAFm{tail}"), POLICY_OLDEST),
            (format!("15BufferingPolicyO15bufferingNewestyADy{bound}SicAFm{tail}"), POLICY_NEWEST),
            (format!("15BufferingPolicyO9unboundedyADy{bound}AFm{tail}"), POLICY_UNBOUNDED),
            (format!("11YieldResultO8enqueuedyADy{bound}Si_tcAFm{tail}"), YIELD_ENQUEUED),
            (format!("11YieldResultO7droppedyADy{bound}xcAFm{tail}"), YIELD_DROPPED),
            (format!("11YieldResultO10terminatedyADy{bound}AFm{tail}"), YIELD_TERMINATED),
        ] {
            add(format!("{key}12ContinuationV{what}FWC"), &CASES[case as usize] as *const u32 as usize);
        }
        // Every type but the plain stream's failure is among the type's arguments.
        fn failure_of(md: u64) -> u64 {
            if descriptor_of(md) == types(Throwing).iterator || descriptor_of(md) == types(Throwing).stream { generic_arg(md, 1) } else { known_type("s5NeverO") }
        }
        let iterator = define_iterator(t.iterator, |ty| iterator_witnesses(generic_arg(ty, 0), failure_of(ty), stream_next()));
        let sequence = conformance::define(t.stream, protocol("AsyncSequence"), None, |ty| {
            let throwing = descriptor_of(ty) == types(Throwing).stream;
            let args: Vec<u64> = (0..1 + throwing as usize).map(|i| generic_arg(ty, i)).collect();
            let iterator = gtype::instantiate(types(if throwing { Throwing } else { Plain }).iterator, &args);
            sequence_witnesses(iterator, args[0], failure_of(ty), crate::swift_entry_addr!(obuntu_aot_stream_iterator_witness))
        });
        let (it, seq) = if flavour == Plain { ("8IteratorVyx_GScIsMc", "yxGScisMc") } else { ("8IteratorVyxq__GScIsMc", "yxq_GScisMc") };
        add(format!("{key}{it}"), iterator as usize);
        add(format!("{key}{seq}"), sequence as usize);
    }
    for (name, case) in [
        ("_$sScS12ContinuationV11TerminationO8finishedyADyx__GAFmlFWC", 0),
        ("_$sScS12ContinuationV11TerminationO9cancelledyADyx__GAFmlFWC", 1),
        ("_$sScs12ContinuationV11TerminationO8finishedyADyxq___Gq_SgcAFms5ErrorR_r0_lFWC", 0),
        ("_$sScs12ContinuationV11TerminationO9cancelledyADyxq___GAFms5ErrorR_r0_lFWC", 1),
    ] {
        add(name.to_owned(), &CASES[case] as *const u32 as usize);
    }
    let (iterator, yields) = (crate::swift_entry_addr!(obuntu_aot_stream_iterator), crate::swift_entry_addr!(obuntu_aot_stream_yield));
    let on_termination = crate::swift_entry_addr!(obuntu_aot_stream_on_termination);
    syms.extend([
        ("_$sScS10makeStream2of15bufferingPolicyScSyxG6stream_ScS12ContinuationVyx_G12continuationtxm_AG09BufferingE0Oyx__GtFZ", crate::swift_entry_addr!(obuntu_aot_stream_make)),
        ("_$sScs10makeStream2of8throwing15bufferingPolicyScsyxs5Error_pG6stream_Scs12ContinuationVyxsAE_p_G12continuationtxm_sAE_pmAI09BufferingF0OyxsAE_p__GtsAE_pRs_rlFZ", crate::swift_entry_addr!(obuntu_aot_stream_make_throwing)),
        ("_$sScS_15bufferingPolicy_ScSyxGxm_ScS12ContinuationV09BufferingB0Oyx__GyADyx_GXEtcfC", crate::swift_entry_addr!(obuntu_aot_stream_build)),
        ("_$sScs_15bufferingPolicy_Scsyxs5Error_pGxm_Scs12ContinuationV09BufferingB0OyxsAB_p__GyAEyxsAB_p_GXEtcsAB_pRs_rlufC", crate::swift_entry_addr!(obuntu_aot_stream_build_throwing)),
        ("_$sScS9unfolding8onCancelScSyxGxSgyYac_yyYbcSgtcfC", crate::swift_entry_addr!(obuntu_aot_stream_unfold)),
        ("_$sScs9unfoldingScsyxs5Error_pGxSgyYaKc_tcsAB_pRs_rlufC", crate::swift_entry_addr!(obuntu_aot_stream_unfold_throwing)),
        ("_$sScS17makeAsyncIteratorScS0C0Vyx_GyF", iterator),
        ("_$sScs17makeAsyncIteratorScs0C0Vyxq__GyF", iterator),
        ("_$sScS12ContinuationV5yieldyAB11YieldResultOyx__GxnF", yields),
        ("_$sScs12ContinuationV5yieldyAB11YieldResultOyxq___GxnF", yields),
        ("_$sScS12ContinuationV5yieldAB11YieldResultOyyt__GyytRszlF", crate::swift_entry_addr!(obuntu_aot_stream_yield_void)),
        ("_$sScs12ContinuationV5yieldAB11YieldResultOyytq___GyytRszrlF", crate::swift_entry_addr!(obuntu_aot_stream_yield_void)),
        ("_$sScS12ContinuationV6finishyyF", crate::swift_entry_addr!(obuntu_aot_stream_finish)),
        ("_$sScs12ContinuationV6finish8throwingyq_Sgn_tF", crate::swift_entry_addr!(obuntu_aot_stream_finish_throwing)),
        ("_$sScS12ContinuationV13onTerminationyAB0C0Oyx__GYbcSgvs", on_termination),
        ("_$sScs12ContinuationV13onTerminationyAB0C0Oyxq___GYbcSgvs", on_termination),
    ]);
    let next = crate::swift_entry_addr!(obuntu_aot_stream_next);
    for name in ["_$sScS8IteratorV4nextxSgyYaF", "_$sScS8IteratorV4next9isolationxSgScA_pSgYi_tYaF", "_$sScs8IteratorV4nextxSgyYaKF"] {
        super::async_symbol(syms, name, next);
    }
}
