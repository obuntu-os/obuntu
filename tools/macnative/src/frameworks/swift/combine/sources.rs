//! Publishers that make values: `Just`, `Empty`, `Fail`, `Deferred`, `Publishers.Sequence`
//! (and `Sequence.publisher`), `Result.Publisher`, `NotificationCenter.Publisher` and
//! `NSObject.KeyValueObservingPublisher`.

use super::super::abi::{self, rd64, wr64};
use super::super::{conformance, generic, heap, interop, keypath, metadata, sequence, stdlib};
use super::core::*;
use super::ops::{build, put_copy};
use super::types::*;
use crate::frameworks::objc;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, OnceLock};

// ---------------------------------------------------------------- a finite list of values

/// Emits `values` as demand allows, then the completion.
pub struct ListSub {
    down: Arc<dyn Subscriber>,
    st: Mutex<(VecDeque<Val>, Demand, bool, Option<Completion>)>,
    busy: Mutex<bool>,
}
impl ListSub {
    pub fn start(down: Arc<dyn Subscriber>, values: VecDeque<Val>, end: Completion) {
        let s = Arc::new(ListSub { down: down.clone(), st: Mutex::new((values, 0, false, Some(end))), busy: Mutex::new(false) });
        down.receive_subscription(s.clone());
        // nothing to wait for: an empty list completes at once
        if lock(&s.st).0.is_empty() {
            s.pump();
        }
    }
    fn pump(&self) {
        {
            let mut b = lock(&self.busy);
            if *b {
                return;
            }
            *b = true;
        }
        loop {
            let next = {
                let mut st = lock(&self.st);
                if st.2 {
                    None
                } else if st.0.is_empty() {
                    st.2 = true;
                    st.3.take().map(Err)
                } else if st.1 > 0 {
                    st.1 = sub1(st.1);
                    st.0.pop_front().map(Ok)
                } else {
                    None
                }
            };
            match next {
                Some(Ok(v)) => {
                    let more = self.down.receive(v);
                    let mut st = lock(&self.st);
                    st.1 = add(st.1, more);
                }
                Some(Err(c)) => {
                    self.down.receive_completion(c);
                    break;
                }
                None => break,
            }
        }
        *lock(&self.busy) = false;
    }
}
impl Subscription for ListSub {
    fn request(&self, d: Demand) {
        {
            let mut st = lock(&self.st);
            st.1 = add(st.1, d);
        }
        self.pump();
    }
    fn cancel(&self) {
        let mut st = lock(&self.st);
        st.2 = true;
        st.0.clear();
    }
}

struct ListPub {
    values: Vec<Val>,
    end: Completion,
}
impl Pub for ListPub {
    fn subscribe(&self, s: Arc<dyn Subscriber>) {
        ListSub::start(s, self.values.iter().map(|v| v.dup()).collect(), self.end.clone());
    }
}

// ---------------------------------------------------------------- Just / Empty / Fail

fn make_just(i: &Inst) -> Arc<dyn Pub> {
    Arc::new(ListPub { values: vec![i.val(0, i.arg(0))], end: Completion::Finished })
}
pub static JUST: Spec = Spec {
    stem: "_$s7Combine4JustV",
    name: "Just",
    params: 1,
    fields: |a| vec![layout_md(a[0])],
    output: Some(|a| a[0]),
    failure: Some(|_| never()),
    make: Some(make_just),
    abi_args: 1,
    ma: ma_just,
};
crate::combine_ma!(ma_just, JUST);

/// `Empty` completes at once (`completeImmediately`) or never.
struct EmptyPub {
    now: bool,
}
impl Pub for EmptyPub {
    fn subscribe(&self, s: Arc<dyn Subscriber>) {
        if self.now {
            ListSub::start(s, VecDeque::new(), Completion::Finished);
        } else {
            s.receive_subscription(done());
        }
    }
}
fn make_empty(i: &Inst) -> Arc<dyn Pub> {
    Arc::new(EmptyPub { now: i.byte(0) & 1 != 0 })
}
pub static EMPTY: Spec = Spec {
    stem: "_$s7Combine5EmptyV",
    name: "Empty",
    params: 2,
    fields: |_| vec![l_bool()],
    output: Some(|a| a[0]),
    failure: Some(|a| a[1]),
    make: Some(make_empty),
    abi_args: 3,
    ma: ma_empty,
};
crate::combine_ma!(ma_empty, EMPTY);

fn make_fail(i: &Inst) -> Arc<dyn Pub> {
    Arc::new(ListPub { values: vec![], end: Completion::Failure(i.val(0, i.arg(1))) })
}
pub static FAIL: Spec = Spec {
    stem: "_$s7Combine4FailV",
    name: "Fail",
    params: 2,
    fields: |a| vec![layout_md(a[1])],
    output: Some(|a| a[0]),
    failure: Some(|a| a[1]),
    make: Some(make_fail),
    abi_args: 3,
    ma: ma_fail,
};
crate::combine_ma!(ma_fail, FAIL);

// Just(_ output): arg0 = &output (+1), arg1 = Output
extern "C" fn body_just_init(f: &mut abi::Frame) {
    let (v, t) = (f.arg(0), f.arg(1));
    build(&JUST, &[t], f.indirect, |at| {
        metadata::vwt_init_with_take(t, at(0), v);
    });
}
crate::swift_entry!(obuntu_comb_just_init, body_just_init);
// Empty(completeImmediately:): arg0 = Bool; one byte, returned directly
extern "C" fn body_empty_init(f: &mut abi::Frame) {
    f.ret1(f.arg(0) & 1);
}
crate::swift_entry!(obuntu_comb_empty_init, body_empty_init);
// Fail(error:): arg0 = &error (+1), arg1 = Output, arg2 = Failure
extern "C" fn body_fail_init(f: &mut abi::Frame) {
    let (e, o, fl) = (f.arg(0), f.arg(1), f.arg(2));
    build(&FAIL, &[o, fl], f.indirect, |at| {
        metadata::vwt_init_with_take(fl, at(0), e);
    });
}
crate::swift_entry!(obuntu_comb_fail_init, body_fail_init);

// ---------------------------------------------------------------- Deferred

struct DeferredPub {
    make: Closure,
    md: u64,
}
impl Pub for DeferredPub {
    fn subscribe(&self, s: Arc<dyn Subscriber>) {
        if let Ok(p) = self.make.map(0, self.md) {
            AnyPub { wt: publisher_wt(p.md), val: p }.subscribe(s);
        }
    }
}
fn make_deferred(i: &Inst) -> Arc<dyn Pub> {
    Arc::new(DeferredPub { make: i.closure(0), md: i.arg(0) })
}
pub static DEFERRED: Spec = Spec {
    stem: "_$s7Combine8DeferredV",
    name: "Deferred",
    params: 1,
    fields: |_| vec![l_closure()],
    output: Some(|a| output_of(a[0], publisher_wt(a[0]))),
    failure: Some(|a| failure_of(a[0], publisher_wt(a[0]))),
    make: Some(make_deferred),
    abi_args: 2,
    ma: ma_deferred,
};
crate::combine_ma!(ma_deferred, DEFERRED);
// Deferred(createPublisher:): arg0/1 = closure (+1), arg2 = DeferredPublisher
extern "C" fn body_deferred_init(f: &mut abi::Frame) {
    let (func, ctx, p) = (f.arg(0), f.arg(1), f.arg(2));
    build(&DEFERRED, &[p], f.indirect, |at| {
        wr64(at(0), func);
        wr64(at(0) + 8, ctx);
    });
}
crate::swift_entry!(obuntu_comb_deferred_init, body_deferred_init);

// ---------------------------------------------------------------- Publishers.Sequence

fn sequence_values(p: u64, s: u64) -> Vec<Val> {
    let wt = conformance::swift_conformsToProtocol2(s, stdlib::proto_sequence());
    let el = sequence::element_type(s, wt);
    let mut out = Vec::new();
    sequence::for_each(p, s, wt, &mut |e| {
        out.push(Val::copy(el, e));
        true
    });
    out
}
fn make_sequence(i: &Inst) -> Arc<dyn Pub> {
    Arc::new(ListPub { values: sequence_values(i.field(0), i.arg(0)), end: Completion::Finished })
}
pub static SEQUENCE: Spec = Spec {
    stem: "_$s7Combine10PublishersO8SequenceV",
    name: "Publishers.Sequence",
    params: 2,
    fields: |a| vec![layout_md(a[0])],
    output: Some(|a| {
        let wt = conformance::swift_conformsToProtocol2(a[0], stdlib::proto_sequence());
        sequence::element_type(a[0], wt)
    }),
    failure: Some(|a| a[1]),
    make: Some(make_sequence),
    abi_args: 4,
    ma: ma_sequence,
};
crate::combine_ma!(ma_sequence, SEQUENCE);
// Sequence.publisher: self = &sequence, arg0 = S
extern "C" fn body_sequence_publisher(f: &mut abi::Frame) {
    let s = f.arg(0);
    let me = f.self_;
    build(&SEQUENCE, &[s, never()], f.indirect, |at| put_copy(s, at(0), me));
}
crate::swift_entry!(obuntu_comb_sequence_publisher, body_sequence_publisher);
// Publishers.Sequence(sequence:): arg0 = &S (+1), arg1 = Elements, arg2 = Failure
extern "C" fn body_sequence_init(f: &mut abi::Frame) {
    let (p, s, fl) = (f.arg(0), f.arg(1), f.arg(2));
    build(&SEQUENCE, &[s, fl], f.indirect, |at| {
        metadata::vwt_init_with_take(s, at(0), p);
    });
}
crate::swift_entry!(obuntu_comb_sequence_init, body_sequence_init);
// Publishers.Sequence.scan(_:_:) -> Publishers.Sequence<[T], Failure>: eager, as in Combine.
// arg0 = &initial, arg1/2 = closure, arg3 = Self (Sequence<Elements, Failure>), arg4 = T
extern "C" fn body_sequence_scan(f: &mut abi::Frame) {
    let (init, func, ctx, self_md, t) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3), f.arg(4));
    let (s, fl) = (rd64(generic::generic_args_ptr(self_md)), rd64(generic::generic_args_ptr(self_md) + 8));
    let field0 = f.self_ + super::super::gtype::field_offset(self_md, 0);
    let next = Closure::borrowed(func, ctx);
    let mut acc = Val::copy(t, init);
    let mut out = sequence::Values::new(t);
    for v in sequence_values(field0, s) {
        if let Some(n) = Val::build(t, |p| next.call(&[acc.p, v.p], p).1 == 0) {
            out.push_copy(n.p);
            acc = n;
        }
    }
    let arr = out.into_array();
    let arr_md = stdlib::md_array(t);
    build(&SEQUENCE, &[arr_md, fl], f.indirect, |at| wr64(at(0), arr));
}
crate::swift_entry!(obuntu_comb_sequence_scan, body_sequence_scan);
// prepend(_ elements: S) -> Concatenate<Sequence<S, Failure>, Self>: arg0 = &S, arg1 = Self, arg2 = S
extern "C" fn body_prepend_sequence(f: &mut abi::Frame) {
    let (p, self_md, s) = (f.arg(0), f.arg(1), f.arg(2));
    prepend(f, p, s, self_md);
}
crate::swift_entry!(obuntu_comb_prepend_sequence, body_prepend_sequence);
// prepend(_ elements: Output...): arg0 = [Output], arg1 = Self
extern "C" fn body_prepend_values(f: &mut abi::Frame) {
    let (arr, self_md) = (f.arg(0), f.arg(1));
    let out = output_of(self_md, publisher_wt(self_md));
    let arr_md = stdlib::md_array(out);
    let slot = [arr];
    // a variadic argument is borrowed
    prepend(f, slot.as_ptr() as u64, arr_md, self_md);
}
crate::swift_entry!(obuntu_comb_prepend_values, body_prepend_values);
fn prepend(f: &mut abi::Frame, seq: u64, s: u64, self_md: u64) {
    if std::env::var_os("OBUNTU_MAC_DEBUG").is_some() {
        eprintln!("combine: prepend to {} at {:#x} first word {:#x} from {}", generic::type_name(self_md, true), f.self_, rd64(f.self_), crate::loader::describe(crate::rosetta::current_guest_lr()));
    }
    let fl = failure_of(self_md, publisher_wt(self_md));
    let seq_md = metadata_for(&SEQUENCE, &[s, fl]);
    let me = f.self_;
    build(&super::multi::CONCATENATE, &[seq_md, self_md], f.indirect, |at| {
        build(&SEQUENCE, &[s, fl], at(0), |at2| put_copy(s, at2(0), seq));
        put_copy(self_md, at(1), me);
    });
}

// ---------------------------------------------------------------- Result.Publisher

fn result_md(s: u64, fl: u64) -> u64 {
    stdlib::md_result(s, fl, 0)
}
fn make_result(i: &Inst) -> Arc<dyn Pub> {
    let (s, fl) = (i.arg(0), i.arg(1));
    let md = result_md(s, fl);
    let tmp = i.val(0, md);
    let tag = metadata::vwt_get_enum_tag(md, tmp.p);
    metadata::vwt_project_enum(md, tmp.p);
    let p = tmp.p;
    std::mem::forget(tmp);
    if tag == 0 {
        let v = Val::take(s, p);
        heap::swift_slowDealloc(p, 0, 0);
        Arc::new(ListPub { values: vec![v], end: Completion::Finished })
    } else {
        let e = Val::take(fl, p);
        heap::swift_slowDealloc(p, 0, 0);
        Arc::new(ListPub { values: vec![], end: Completion::Failure(e) })
    }
}
pub static RESULT_PUBLISHER: Spec = Spec {
    stem: "_$ss6ResultO7CombineE9PublisherV",
    name: "Result.Publisher",
    params: 2,
    fields: |a| vec![layout_md(result_md(a[0], a[1]))],
    output: Some(|a| a[0]),
    failure: Some(|a| a[1]),
    make: Some(make_result),
    abi_args: 3,
    ma: ma_result,
};
crate::combine_ma!(ma_result, RESULT_PUBLISHER);
// Just.setFailureType(to:) -> Result<Output, E>.Publisher: arg0 = E.Type, arg1 = Just<Output>, arg2 = E
extern "C" fn body_just_set_failure(f: &mut abi::Frame) {
    let (just_md, e) = (f.arg(1), f.arg(2));
    let o = rd64(generic::generic_args_ptr(just_md));
    let md = result_md(o, e);
    let src = f.self_ + super::super::gtype::field_offset(just_md, 0);
    build(&RESULT_PUBLISHER, &[o, e], f.indirect, |at| {
        metadata::vwt_init_with_copy(o, at(0), src);
        metadata::vwt_inject_enum(md, at(0), 0);
    });
}
crate::swift_entry!(obuntu_comb_just_set_failure, body_just_set_failure);

// ---------------------------------------------------------------- NotificationCenter.Publisher

/// `NotificationCenter.Publisher { center, name, object }` (object references).
fn nc_type() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| {
        let obj = metadata::existential_metadata(true, 0, &[]);
        let opt = stdlib::md_optional(obj);
        stdlib::make_struct_type("Foundation", "NSNotificationCenter.Publisher", &[obj, obj, opt])
    })
}
extern "C" fn ma_nc(_req: u64, _a: u64, _b: u64, _c: u64) -> metadata::MetadataResponse {
    metadata::MetadataResponse { value: nc_type().1, state: metadata::STATE_COMPLETE }
}

/// Subscribers of one observer registration.
struct NcPub {
    center: u64,
    name: u64,
    object: u64,
}
unsafe impl Send for NcPub {}
unsafe impl Sync for NcPub {}

struct NcSub {
    down: Arc<dyn Subscriber>,
    st: Mutex<(Demand, bool, u64)>,
    center: u64,
}
unsafe impl Send for NcSub {}
unsafe impl Sync for NcSub {}
impl Subscription for NcSub {
    fn request(&self, d: Demand) {
        let mut st = lock(&self.st);
        st.0 = add(st.0, d);
    }
    fn cancel(&self) {
        let token = {
            let mut st = lock(&self.st);
            st.1 = true;
            std::mem::take(&mut st.2)
        };
        if token != 0 {
            unsafe { objc::msg_send(self.center, "removeObserver:", &[token]) };
            interop::objc_release(token);
        }
    }
}
impl Pub for NcPub {
    fn subscribe(&self, s: Arc<dyn Subscriber>) {
        let sub = Arc::new(NcSub { down: s.clone(), st: Mutex::new((0, false, 0)), center: self.center });
        let weak = Arc::downgrade(&sub);
        let block = crate::frameworks::blocks::rust_block(move |args| {
            let Some(sub) = weak.upgrade() else { return };
            {
                let mut st = lock(&sub.st);
                if st.1 || st.0 == 0 {
                    return;
                }
                st.0 = sub1(st.0);
            }
            let note = args[0];
            let v = Val::build(super::super::foundation_types::md_notification(), |p| {
                unsafe { std::ptr::write_bytes(p as *mut u8, 0, metadata::size_of(super::super::foundation_types::md_notification())) };
                wr64(p, interop::objc_retain(note));
                true
            })
            .unwrap();
            let more = sub.down.receive(v);
            let mut st = lock(&sub.st);
            st.0 = add(st.0, more);
        });
        s.receive_subscription(sub.clone());
        let token = unsafe { objc::msg_send(self.center, "addObserverForName:object:queue:usingBlock:", &[self.name, self.object, 0, block]) };
        let mut st = lock(&sub.st);
        if st.1 {
            drop(st);
            unsafe { objc::msg_send(self.center, "removeObserver:", &[token]) };
        } else {
            st.2 = interop::objc_retain(token);
        }
    }
}
fn nc_publisher(p: u64) -> Arc<dyn Pub> {
    let (_, md) = nc_type();
    let t = rd64(md + 16);
    let at = |i: usize| p + metadata::tuple_elt(t, i).1 as u64;
    Arc::new(NcPub { center: rd64(at(0)), name: rd64(at(1)), object: rd64(at(2)) })
}
// NotificationCenter.publisher(for:object:): self = center, arg0 = name, arg1 = object?
extern "C" fn body_nc_publisher(f: &mut abi::Frame) {
    let (name, object, center) = (f.arg(0), f.arg(1), f.self_);
    let (_, md) = nc_type();
    let t = rd64(md + 16);
    let out = f.indirect;
    let at = |i: usize| out + metadata::tuple_elt(t, i).1 as u64;
    wr64(at(0), interop::objc_retain(center));
    wr64(at(1), interop::objc_retain(name));
    wr64(at(2), if object != 0 { interop::objc_retain(object) } else { 0 });
}
crate::swift_entry!(obuntu_comb_nc_publisher, body_nc_publisher);

// ---------------------------------------------------------------- KeyValueObservingPublisher

/// `KeyValueObservingPublisher<Subject, Value> { object, keyPath, options }`.
fn kvo_publisher(i: &Inst) -> Arc<dyn Pub> {
    let (object, kp, options) = (rd64(i.field(0)), rd64(i.field(1)), rd64(i.field(2)));
    interop::objc_retain(object);
    heap::swift_retain(kp);
    Arc::new(KvoPub { object, kp, options, value: i.arg(1) })
}
struct KvoPub {
    object: u64,
    kp: u64,
    options: u64,
    value: u64,
}
unsafe impl Send for KvoPub {}
unsafe impl Sync for KvoPub {}
impl Drop for KvoPub {
    fn drop(&mut self) {
        interop::objc_release(self.object);
        heap::swift_release(self.kp);
    }
}

/// Engine subscribers of the `_ObuntuKVOObserver` objects.
fn kvo_observers() -> &'static Mutex<HashMap<u64, Arc<KvoSub>>> {
    static M: OnceLock<Mutex<HashMap<u64, Arc<KvoSub>>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}
struct KvoSub {
    down: Arc<dyn Subscriber>,
    st: Mutex<(Demand, bool)>,
    object: u64,
    kp: u64,
    value: u64,
    key: String,
    observer: u64,
}
unsafe impl Send for KvoSub {}
unsafe impl Sync for KvoSub {}
impl KvoSub {
    fn send_current(&self) {
        {
            let mut st = lock(&self.st);
            if st.1 || st.0 == 0 {
                return;
            }
            st.0 = sub1(st.0);
        }
        let root = [self.object];
        let (kp, value) = (self.kp, self.value);
        let v = Val::build(value, |p| {
            keypath::get(p, root.as_ptr() as u64, kp);
            true
        })
        .unwrap();
        let more = self.down.receive(v);
        let mut st = lock(&self.st);
        st.0 = add(st.0, more);
    }
}
impl Subscription for KvoSub {
    fn request(&self, d: Demand) {
        let mut st = lock(&self.st);
        st.0 = add(st.0, d);
    }
    fn cancel(&self) {
        let first = {
            let mut st = lock(&self.st);
            let f = !st.1;
            st.1 = true;
            f
        };
        if first {
            let k = crate::frameworks::appkit::support::ns(&self.key);
            unsafe { objc::msg_send(self.object, "removeObserver:forKeyPath:", &[self.observer, k]) };
            lock(kvo_observers()).remove(&self.observer);
        }
    }
}
unsafe extern "C" fn kvo_observe(this: u64, _: u64, _kp: u64, _obj: u64, _change: u64, _ctx: u64) {
    let s = lock(kvo_observers()).get(&this).cloned();
    if let Some(s) = s {
        s.send_current();
    }
}
fn kvo_observer_class() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| {
        let c = objc::define_class("_ObuntuKVOObserver", objc::class_by_name("NSObject"), 0);
        objc::add_method(c, "observeValueForKeyPath:ofObject:change:context:", kvo_observe as u64, "v@:@@@^v", false);
        c
    })
}
impl Pub for KvoPub {
    fn subscribe(&self, s: Arc<dyn Subscriber>) {
        let Some(key) = keypath::kvc_string(self.kp) else {
            abi::fatal("KeyValueObservingPublisher: the key path has no Objective-C name (only @objc properties can be observed)");
        };
        let observer = unsafe { objc::msg_send(objc::msg_send(kvo_observer_class(), "alloc", &[]), "init", &[]) };
        interop::objc_retain(self.object);
        heap::swift_retain(self.kp);
        let sub = Arc::new(KvoSub { down: s.clone(), st: Mutex::new((0, false)), object: self.object, kp: self.kp, value: self.value, key: key.clone(), observer });
        lock(kvo_observers()).insert(observer, sub.clone());
        s.receive_subscription(sub.clone());
        // .initial (4): the current value first; .prior (8) is reported like a change
        let k = crate::frameworks::appkit::support::ns(&key);
        unsafe { objc::msg_send(self.object, "addObserver:forKeyPath:options:context:", &[observer, k, self.options & !4, 0]) };
        if self.options & 4 != 0 {
            sub.send_current();
        }
    }
}
pub static KVO: Spec = Spec {
    stem: "_$sSo8NSObjectC10FoundationE26KeyValueObservingPublisherV",
    name: "NSObject.KeyValueObservingPublisher",
    params: 2,
    fields: |_| vec![l_unknown(), l_native(), l_int()],
    output: Some(|a| a[1]),
    failure: Some(|_| never()),
    make: Some(kvo_publisher),
    abi_args: 2,
    ma: ma_kvo,
};
crate::combine_ma!(ma_kvo, KVO);
// publisher(for:options:): self = the object (Self: NSObject is a class), arg0 = key path, arg1 = options, arg2 = Self, arg3 = Value
extern "C" fn body_kvo_publisher(f: &mut abi::Frame) {
    let (kp, options, root, value) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3));
    let obj = f.self_;
    build(&KVO, &[root, value], f.indirect, |at| {
        wr64(at(0), interop::objc_retain(obj));
        heap::swift_retain(kp);
        wr64(at(1), kp);
        wr64(at(2), options);
    });
}
crate::swift_entry!(obuntu_comb_kvo_publisher, body_kvo_publisher);
// publisher(for:) with the default options [.initial, .new]: arg0 = key path, arg1 = Self, arg2 = Value
extern "C" fn body_kvo_publisher_default(f: &mut abi::Frame) {
    let mut g = abi::Frame { ..*f };
    g.gpr = [f.arg(0), 5, f.arg(1), f.arg(2), 0, 0];
    body_kvo_publisher(&mut g);
}
crate::swift_entry!(obuntu_comb_kvo_publisher_default, body_kvo_publisher_default);

// ---------------------------------------------------------------- resolution

pub static SPECS: &[&Spec] = &[&JUST, &EMPTY, &FAIL, &DEFERRED, &SEQUENCE, &RESULT_PUBLISHER, &KVO];

/// Engine publisher for the non-generic value types here.
pub fn plain_publisher(md: u64, p: u64) -> Option<Arc<dyn Pub>> {
    if md == nc_type().1 {
        return Some(nc_publisher(p));
    }
    None
}

fn nc_conformance() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| {
        let (d, md) = nc_type();
        let wt = publisher_wt_for(d, super::super::foundation_types::md_notification(), never());
        conformance::register_direct_conformance(md, proto_publisher(), wt);
        rd64(wt)
    })
}

pub fn resolve(name: &str) -> Option<u64> {
    Some(match name {
        "_$s7Combine4JustVyACyxGxcfC" => crate::entry_addr!(obuntu_comb_just_init),
        "_$s7Combine5EmptyV19completeImmediatelyACyxq_GSb_tcfC" => crate::entry_addr!(obuntu_comb_empty_init),
        "_$s7Combine4FailV5errorACyxq_Gq__tcfC" => crate::entry_addr!(obuntu_comb_fail_init),
        "_$s7Combine8DeferredV15createPublisherACyxGxyc_tcfC" => crate::entry_addr!(obuntu_comb_deferred_init),
        "_$sST7CombineE9publisherAA10PublishersO8SequenceVy_xs5NeverOGvg" => crate::entry_addr!(obuntu_comb_sequence_publisher),
        "_$s7Combine10PublishersO8SequenceV8sequenceAEy_xq_Gx_tcfC" => crate::entry_addr!(obuntu_comb_sequence_init),
        "_$s7Combine10PublishersO8SequenceV4scanyAEy_Sayqd__Gq_Gqd___qd__qd___7ElementQztctlF" => crate::entry_addr!(obuntu_comb_sequence_scan),
        "_$s7Combine9PublisherPAAE7prependyAA10PublishersO11ConcatenateVy_AF8SequenceVy_qd__7FailureQzGxGqd__STRd__7ElementQyd__6OutputRtzlF" => {
            crate::entry_addr!(obuntu_comb_prepend_sequence)
        }
        "_$s7Combine9PublisherPAAE7prependyAA10PublishersO11ConcatenateVy_AF8SequenceVy_Say6OutputQzG7FailureQzGxGALd_tF" => {
            crate::entry_addr!(obuntu_comb_prepend_values)
        }
        "_$s7Combine4JustV14setFailureType2tos6ResultOAAE9PublisherVyxqd___Gqd__m_ts5ErrorRd__lF" => crate::entry_addr!(obuntu_comb_just_set_failure),
        "_$sSo20NSNotificationCenterC10FoundationE9publisher3for6objectAbCE9PublisherVSo0A4Namea_yXlSgtF" => crate::entry_addr!(obuntu_comb_nc_publisher),
        "_$sSo20NSNotificationCenterC10FoundationE9PublisherVMa" => ma_nc as *const () as u64,
        "_$sSo20NSNotificationCenterC10FoundationE9PublisherVMn" => nc_type().0,
        "_$sSo20NSNotificationCenterC10FoundationE9PublisherV7CombineAdCMc" => nc_conformance(),
        "_$s10Foundation37_KeyValueCodingAndObservingPublishingPAASo8NSObjectCRbzrlE9publisher3for7optionsAeAE0bcF9PublisherVy_xqd__Gs0B4PathCyxqd__G_So05NSKeycF7OptionsVtlF" => {
            crate::entry_addr!(obuntu_comb_kvo_publisher)
        }
        "_$s10Foundation37_KeyValueCodingAndObservingPublishingPAASo8NSObjectCRbzrlE9publisher3forAeAE0bcF9PublisherVy_xqd__Gs0B4PathCyxqd__G_tlF" => {
            crate::entry_addr!(obuntu_comb_kvo_publisher_default)
        }
        "_$sSo8NSObjectC10FoundationE26KeyValueObservingPublisherVy_xq_G7Combine0F0ACMc" => publisher_conformance(&KVO),
        "_$sSo8NSObjectC10FoundationE26KeyValueObservingPublisherVMn" => descriptor(&KVO),
        "_$sSo8NSObjectC10FoundationE26KeyValueObservingPublisherVMa" => ma_kvo as *const () as u64,
        _ => return None,
    })
}
