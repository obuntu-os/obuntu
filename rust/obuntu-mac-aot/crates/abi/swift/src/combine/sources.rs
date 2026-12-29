//! Publishers that make values: `Just`, `Empty`, `Fail`, `Deferred`, `Publishers.Sequence`
//! (and `Sequence.publisher`), `Result.Publisher` and `NotificationCenter.Publisher`.

use super::core::*;
use super::protocols::*;
use super::types::*;
use crate::{conformance, gtype};
use crate::metadata::{self, MetadataResponse};
use crate::rt::*;
use crate::swiftcc::SwiftFrame;
use obuntu_abi_objc::dispatch::objc_msgSend;
use obuntu_abi_objc::selector::intern_sel;
use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::sync::{Arc, Mutex, OnceLock};

// ---------------------------------------------------------------- Swift collections

/// The elements of a `[element]`.
pub fn array_elements(storage: u64, element: u64) -> Vec<Val> {
    let slot = [storage];
    sequence_values(slot.as_ptr() as u64, array_of(element), 0)
}

/// The values of the sequence at `p` of type `ty` (its table is looked up when not given).
pub fn sequence_values(p: u64, ty: u64, wt: u64) -> Vec<Val> {
    sequence_iter(p, ty, wt).collect()
}
/// The same, asked for one at a time.
pub fn sequence_iter(p: u64, ty: u64, wt: u64) -> SequenceIter {
    use crate::stdlib_collections::slot;
    let wt = match if wt != 0 { wt } else { conforms(ty, known_protocol("ST")) } {
        0 => fatal(&format!("{} is not a Sequence", type_name(ty))),
        wt => wt,
    };
    let types = sequence_types(ty, wt);
    // makeIterator() consumes a copy of the sequence.
    let make = rd64(wt + 8 * slot("_$sST12makeIterator0B0QzyFTq") as u64);
    let iterator = Val::copy(ty, p).consume(|q| Val::make(types.iterator, |out| {
        call(make, q, out, &[ty, wt]);
    }));
    let next = rd64(types.iterator_wt + 8 * slot("_$sSt4next7ElementQzSgyFTq") as u64);
    SequenceIter { iterator, table: types.iterator_wt, element: types.element, next }
}
/// The type of a sequence's elements.
pub fn sequence_element(ty: u64, wt: u64) -> u64 {
    sequence_types(ty, wt).element
}

pub struct SequenceIter {
    iterator: Val,
    table: u64,
    element: u64,
    next: u64,
}
impl Iterator for SequenceIter {
    type Item = Val;
    fn next(&mut self) -> Option<Val> {
        let item = Val::make(optional_of(self.element), |out| {
            call(self.next, self.iterator.p(), out, &[self.iterator.md(), self.table]);
        });
        (!is_nil(self.element, item.p())).then(|| item.consume(|q| Val::take(self.element, q)))
    }
}

struct SequenceTypes {
    element: u64,
    iterator: u64,
    iterator_wt: u64,
}
fn sequence_types(ty: u64, wt: u64) -> SequenceTypes {
    use crate::stdlib_collections::{requirement, slot};
    let associated = |sym: &str| {
        let r = requirement(sym);
        let base = r - 8 * slot(sym);
        metadata::swift_getAssociatedTypeWitness(0, wt as _, ty as _, base as _, r as _).value as u64
    };
    let iterator = associated("_$s8IteratorSTTl");
    let sym = "_$sST8IteratorST_StTn";
    let base = requirement(sym) - 8 * slot(sym);
    let iterator_wt =
        metadata::swift_getAssociatedConformanceWitness(wt as _, ty as _, iterator as _, base as _, requirement(sym) as _) as u64;
    SequenceTypes { element: associated("_$s7ElementSTTl"), iterator, iterator_wt }
}

/// A new `[element]` (+1) holding copies of `values`.
pub fn array_from(element: u64, values: &[Val]) -> u64 {
    let r = crate::stdlib::swift_allocate_uninitialized_array(values.len(), element as *const c_void);
    for (i, v) in values.iter().enumerate() {
        init_copy(element, r.elem_ptr as u64 + (i * stride_of(element)) as u64, v.p());
    }
    r.array_storage as u64
}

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

pub struct ListPub {
    pub values: Vec<Val>,
    pub end: Completion,
}
impl Pub for ListPub {
    fn subscribe(&self, s: Arc<dyn Subscriber>) {
        ListSub::start(s, self.values.iter().cloned().collect(), self.end.clone());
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
    fields: |a| vec![a[0]],
    output: Some(|a| a[0]),
    failure: Some(|_| never()),
    make: Some(make_just),
    ma: ma_just,
};
combine_accessor!(ma_just, JUST);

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
    ma: ma_empty,
};
combine_accessor!(ma_empty, EMPTY);

fn make_fail(i: &Inst) -> Arc<dyn Pub> {
    Arc::new(ListPub { values: vec![], end: Completion::Failure(i.val(0, i.arg(1))) })
}
pub static FAIL: Spec = Spec {
    stem: "_$s7Combine4FailV",
    name: "Fail",
    params: 2,
    fields: |a| vec![a[1]],
    output: Some(|a| a[0]),
    failure: Some(|a| a[1]),
    make: Some(make_fail),
    ma: ma_fail,
};
combine_accessor!(ma_fail, FAIL);

// Just(_ output): arg0 = &output (+1), arg1 = Output
extern "C" fn body_just_init(f: &mut SwiftFrame) {
    let (v, t) = (f.arg(0), f.arg(1));
    build(&JUST, &[t], f.indirect, |at| {
        init_take(t, at(0), v);
    });
}
crate::swift_entry!(obuntu_aot_comb_just_init, body_just_init);
// Empty(completeImmediately:): arg0 = Bool; one byte, returned directly
extern "C" fn body_empty_init(f: &mut SwiftFrame) {
    f.ret1(f.arg(0) & 1);
}
crate::swift_entry!(obuntu_aot_comb_empty_init, body_empty_init);
// Fail(error:): arg0 = &error (+1), arg1 = Output, arg2 = Failure
extern "C" fn body_fail_init(f: &mut SwiftFrame) {
    let (e, o, fl) = (f.arg(0), f.arg(1), f.arg(2));
    build(&FAIL, &[o, fl], f.indirect, |at| {
        init_take(fl, at(0), e);
    });
}
crate::swift_entry!(obuntu_aot_comb_fail_init, body_fail_init);

// ---------------------------------------------------------------- Deferred

struct DeferredPub {
    make: Closure,
    md: u64,
}
impl Pub for DeferredPub {
    fn subscribe(&self, s: Arc<dyn Subscriber>) {
        if let Ok(p) = self.make.map(&[], self.md) {
            AnyPub { val: p }.subscribe(s);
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
    output: Some(|a| output_of(a[0])),
    failure: Some(|a| failure_of(a[0])),
    make: Some(make_deferred),
    ma: ma_deferred,
};
combine_accessor!(ma_deferred, DEFERRED);
// Deferred(createPublisher:): arg0/1 = closure (+1), arg2 = DeferredPublisher
extern "C" fn body_deferred_init(f: &mut SwiftFrame) {
    let (func, ctx, p) = (f.arg(0), f.arg(1), f.arg(2));
    build(&DEFERRED, &[p], f.indirect, |at| {
        wr64(at(0), func);
        wr64(at(0) + 8, ctx);
    });
}
crate::swift_entry!(obuntu_aot_comb_deferred_init, body_deferred_init);

// ---------------------------------------------------------------- Publishers.Sequence

fn make_sequence(i: &Inst) -> Arc<dyn Pub> {
    Arc::new(ListPub { values: sequence_values(i.field(0), i.arg(0), 0), end: Completion::Finished })
}
pub static SEQUENCE: Spec = Spec {
    stem: "_$s7Combine10PublishersO8SequenceV",
    name: "Publishers.Sequence",
    params: 2,
    fields: |a| vec![a[0]],
    output: Some(|a| sequence_types(a[0], conforms(a[0], known_protocol("ST"))).element),
    failure: Some(|a| a[1]),
    make: Some(make_sequence),
    ma: ma_sequence,
};
combine_accessor!(ma_sequence, SEQUENCE);
// Sequence.publisher: self = &sequence, arg0 = S
extern "C" fn body_sequence_publisher(f: &mut SwiftFrame) {
    let s = f.arg(0);
    let me = f.self_;
    build(&SEQUENCE, &[s, never()], f.indirect, |at| init_copy(s, at(0), me));
}
crate::swift_entry!(obuntu_aot_comb_sequence_publisher, body_sequence_publisher);
// Publishers.Sequence(sequence:): arg0 = &S (+1), arg1 = Elements, arg2 = Failure
extern "C" fn body_sequence_init(f: &mut SwiftFrame) {
    let (p, s, fl) = (f.arg(0), f.arg(1), f.arg(2));
    build(&SEQUENCE, &[s, fl], f.indirect, |at| {
        init_take(s, at(0), p);
    });
}
crate::swift_entry!(obuntu_aot_comb_sequence_init, body_sequence_init);
// Publishers.Sequence.scan(_:_:) -> Publishers.Sequence<[T], Failure>: eager, as in Combine.
// arg0 = &initial, arg1/2 = closure, arg3 = Self (Sequence<Elements, Failure>), arg4 = T
extern "C" fn body_sequence_scan(f: &mut SwiftFrame) {
    let (init, func, ctx, self_md, t) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3), f.arg(4));
    let (s, fl) = (generic_arg(self_md, 0), generic_arg(self_md, 1));
    let field0 = f.self_ + gtype::field_offset(self_md, 0);
    let next = Closure::borrowed(func, ctx);
    let mut out: Vec<Val> = Vec::new();
    for v in sequence_values(field0, s, 0) {
        let previous = out.last().map_or(init, |v| v.p());
        if let Ok(n) = next.map(&[previous, v.p()], t) {
            out.push(n);
        }
    }
    let arr = array_from(t, &out);
    let arr_md = array_of(t);
    build(&SEQUENCE, &[arr_md, fl], f.indirect, |at| wr64(at(0), arr));
}
crate::swift_entry!(obuntu_aot_comb_sequence_scan, body_sequence_scan);
// prepend(_ elements: S) -> Concatenate<Sequence<S, Failure>, Self>: arg0 = &S, arg1 = Self, arg2 = S
extern "C" fn body_prepend_sequence(f: &mut SwiftFrame) {
    let (p, self_md, s) = (f.arg(0), f.arg(1), f.arg(2));
    prepend(f, p, s, self_md);
}
crate::swift_entry!(obuntu_aot_comb_prepend_sequence, body_prepend_sequence);
// prepend(_ elements: Output...): arg0 = [Output], arg1 = Self
extern "C" fn body_prepend_values(f: &mut SwiftFrame) {
    let (arr, self_md) = (f.arg(0), f.arg(1));
    let out = output_of(self_md);
    let arr_md = array_of(out);
    let slot = [arr];
    // a variadic argument is borrowed
    prepend(f, slot.as_ptr() as u64, arr_md, self_md);
}
crate::swift_entry!(obuntu_aot_comb_prepend_values, body_prepend_values);
fn prepend(f: &mut SwiftFrame, seq: u64, s: u64, self_md: u64) {
    let fl = failure_of(self_md);
    let seq_md = metadata_for(&SEQUENCE, &[s, fl]);
    let me = f.self_;
    build(&super::multi::CONCATENATE, &[seq_md, self_md], f.indirect, |at| {
        build(&SEQUENCE, &[s, fl], at(0), |at2| init_copy(s, at2(0), seq));
        init_copy(self_md, at(1), me);
    });
}

// ---------------------------------------------------------------- Result.Publisher

fn make_result(i: &Inst) -> Arc<dyn Pub> {
    let (s, fl) = (i.arg(0), i.arg(1));
    let md = result_of(s, fl);
    let r = i.val(0, md);
    let failed = enum_case(md, r.p()) != 0;
    r.consume(|p| {
        enum_project(md, p);
        Arc::new(if failed {
            ListPub { values: vec![], end: Completion::Failure(Val::take(fl, p)) }
        } else {
            ListPub { values: vec![Val::take(s, p)], end: Completion::Finished }
        })
    })
}
pub static RESULT_PUBLISHER: Spec = Spec {
    stem: "_$ss6ResultO7CombineE9PublisherV",
    name: "Result.Publisher",
    params: 2,
    fields: |a| vec![result_of(a[0], a[1])],
    output: Some(|a| a[0]),
    failure: Some(|a| a[1]),
    make: Some(make_result),
    ma: ma_result,
};
combine_accessor!(ma_result, RESULT_PUBLISHER);
// Just.setFailureType(to:) -> Result<Output, E>.Publisher: arg0 = E.Type, arg1 = Just<Output>, arg2 = E
extern "C" fn body_just_set_failure(f: &mut SwiftFrame) {
    let (just_md, e) = (f.arg(1), f.arg(2));
    let o = generic_arg(just_md, 0);
    let md = result_of(o, e);
    let src = f.self_ + gtype::field_offset(just_md, 0);
    build(&RESULT_PUBLISHER, &[o, e], f.indirect, |at| {
        init_copy(o, at(0), src);
        enum_inject(md, at(0), 0);
    });
}
crate::swift_entry!(obuntu_aot_comb_just_set_failure, body_just_set_failure);

// ---------------------------------------------------------------- NotificationCenter.Publisher

/// `NotificationCenter.Publisher { center, name, object }` (object references).
fn center_type() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| {
        let object = l_object();
        let d = gtype::plain_descriptor(namespace("NSNotificationCenter"), "Publisher", false);
        let fields = [object, object, optional_of(object)].map(|f| f as usize);
        let md = crate::tuple_meta::host_struct_metadata(d as *const c_void, &[], &fields);
        metadata::register_mangled_type("So20NSNotificationCenterC10FoundationE9PublisherV", md);
        (d, md as u64)
    })
}
extern "C" fn center_accessor(_request: usize) -> MetadataResponse {
    MetadataResponse { value: center_type().1 as *const c_void, state: 0 }
}

/// Sends an Objective-C message with integer and object arguments.
pub fn message(object: u64, selector: &str, args: [u64; 4]) -> u64 {
    let [a, b, c, d] = args.map(|a| a as usize);
    objc_msgSend(object as *mut c_void, intern_sel(selector), a, b, c, d) as u64
}

struct CenterPub {
    /// The publisher value: three references.
    value: Val,
}
struct CenterSub {
    down: Arc<dyn Subscriber>,
    publisher: Val,
    demand: Mutex<Demand>,
    /// The observation to remove, once it is made.
    token: Mutex<Token>,
}
enum Token {
    None,
    Observing(u64),
    Cancelled,
}
impl CenterSub {
    fn remove(&self, token: u64) {
        message(rd64(self.publisher.p()), "removeObserver:", [token, 0, 0, 0]);
        release(token);
    }
    fn posted(&self, note: u64) {
        {
            let mut d = lock(&self.demand);
            if *d == 0 || matches!(*lock(&self.token), Token::Cancelled) {
                return;
            }
            *d = sub1(*d);
        }
        // `Notification` keeps the notification object it bridges to.
        let v = Val::make(known_type("10Foundation12NotificationV"), |p| {
            unsafe { std::ptr::write_bytes(p as *mut u8, 0, size_of(known_type("10Foundation12NotificationV"))) };
            wr64(p, retain(note));
        });
        let more = self.down.receive(v);
        let mut d = lock(&self.demand);
        *d = add(*d, more);
    }
}
impl Subscription for CenterSub {
    fn request(&self, d: Demand) {
        let mut g = lock(&self.demand);
        *g = add(*g, d);
    }
    fn cancel(&self) {
        let before = std::mem::replace(&mut *lock(&self.token), Token::Cancelled);
        if let Token::Observing(t) = before {
            self.remove(t);
        }
    }
}
impl Pub for CenterPub {
    fn subscribe(&self, s: Arc<dyn Subscriber>) {
        let sub = Arc::new(CenterSub {
            down: s.clone(),
            publisher: self.value.clone(),
            demand: Mutex::new(0),
            token: Mutex::new(Token::None),
        });
        let (center, name, object) = (rd64(self.value.p()), rd64(self.value.p() + 8), rd64(self.value.p() + 16));
        s.receive_subscription(sub.clone());
        let observer = sub.clone();
        let block = obuntu_abi_objc::blocks::host_block(1, move |args| observer.posted(args[0]));
        let token = retain(message(center, "addObserverForName:object:queue:usingBlock:", [name, object, 0, block as u64]));
        obuntu_abi_objc::blocks::block_release(block);
        let mut g = lock(&sub.token);
        if matches!(*g, Token::Cancelled) {
            drop(g);
            sub.remove(token);
        } else {
            *g = Token::Observing(token);
        }
    }
}
// NotificationCenter.publisher(for:object:): self = center, arg0 = name, arg1 = object?
extern "C" fn body_center_publisher(f: &mut SwiftFrame) {
    for (i, reference) in [f.self_, f.arg(0), f.arg(1)].into_iter().enumerate() {
        wr64(f.indirect + 8 * i as u64, retain(reference));
    }
}
crate::swift_entry!(obuntu_aot_comb_center_publisher, body_center_publisher);

// ---------------------------------------------------------------- symbols

pub static SPECS: &[&Spec] = &[&JUST, &EMPTY, &FAIL, &DEFERRED, &SEQUENCE, &RESULT_PUBLISHER];

/// Engine publisher for the value types here that are not generic.
pub fn plain_publisher(md: u64, p: u64) -> Option<Arc<dyn Pub>> {
    (md == center_type().1).then(|| Arc::new(CenterPub { value: Val::copy(md, p) }) as Arc<dyn Pub>)
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    syms.extend([
        ("_$s7Combine4JustVyACyxGxcfC", crate::swift_entry_addr!(obuntu_aot_comb_just_init)),
        ("_$s7Combine5EmptyV19completeImmediatelyACyxq_GSb_tcfC", crate::swift_entry_addr!(obuntu_aot_comb_empty_init)),
        ("_$s7Combine4FailV5errorACyxq_Gq__tcfC", crate::swift_entry_addr!(obuntu_aot_comb_fail_init)),
        ("_$s7Combine8DeferredV15createPublisherACyxGxyc_tcfC", crate::swift_entry_addr!(obuntu_aot_comb_deferred_init)),
        ("_$sST7CombineE9publisherAA10PublishersO8SequenceVy_xs5NeverOGvpMV", &crate::keypath::PLAIN_PROPERTY as *const u32 as usize),
        ("_$sST7CombineE9publisherAA10PublishersO8SequenceVy_xs5NeverOGvg", crate::swift_entry_addr!(obuntu_aot_comb_sequence_publisher)),
        ("_$s7Combine10PublishersO8SequenceV8sequenceAEy_xq_Gx_tcfC", crate::swift_entry_addr!(obuntu_aot_comb_sequence_init)),
        ("_$s7Combine10PublishersO8SequenceV4scanyAEy_Sayqd__Gq_Gqd___qd__qd___7ElementQztctlF", crate::swift_entry_addr!(obuntu_aot_comb_sequence_scan)),
        ("_$s7Combine9PublisherPAAE7prependyAA10PublishersO11ConcatenateVy_AF8SequenceVy_qd__7FailureQzGxGqd__STRd__7ElementQyd__6OutputRtzlF", crate::swift_entry_addr!(obuntu_aot_comb_prepend_sequence)),
        ("_$s7Combine9PublisherPAAE7prependyAA10PublishersO11ConcatenateVy_AF8SequenceVy_Say6OutputQzG7FailureQzGxGALd_tF", crate::swift_entry_addr!(obuntu_aot_comb_prepend_values)),
        ("_$s7Combine4JustV14setFailureType2tos6ResultOAAE9PublisherVyxqd___Gqd__m_ts5ErrorRd__lF", crate::swift_entry_addr!(obuntu_aot_comb_just_set_failure)),
        (
            "_$sSo20NSNotificationCenterC10FoundationE9publisher3for6objectAbCE9PublisherVSo0A4Namea_yXlSgtF",
            crate::swift_entry_addr!(obuntu_aot_comb_center_publisher),
        ),
        ("_$sSo20NSNotificationCenterC10FoundationE9PublisherVMa", center_accessor as *const () as usize),
        ("_$sSo20NSNotificationCenterC10FoundationE9PublisherVMn", center_type().0 as usize),
        (
            "_$sSo20NSNotificationCenterC10FoundationE9PublisherV7CombineAdCMc",
            conformance::define(center_type().0, proto_publisher(), None, |_| {
                publisher_witnesses(known_type("10Foundation12NotificationV"), never())
            }) as usize,
        ),
    ]);
}
