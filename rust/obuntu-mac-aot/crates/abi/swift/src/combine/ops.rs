//! `Publishers.*` operators with one upstream: their types, the `Publisher` operator methods
//! that build them, and their behaviour (through `relay::Logic`).

use super::core::*;
use super::protocols::*;
use super::relay::{Emit, Logic, RelayPub};
use super::types::*;
use crate::keypath;
use crate::metadata::MetadataResponse;
use crate::rt::*;
use crate::swiftcc::SwiftFrame;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Arc, Mutex, OnceLock};

// ---------------------------------------------------------------- Map / TryMap

struct MapL {
    f: Closure,
    out: u64,
}
impl Logic for MapL {
    fn value(&self, v: Val, e: &mut Emit) {
        match self.f.map(&[v.p()], self.out) {
            Ok(x) => e.value(x),
            Err(err) => e.fail_with_error(err),
        }
    }
}
fn make_map(i: &Inst) -> Arc<dyn Pub> {
    let (f, out) = (i.closure(1), i.arg(1));
    let up = i.publisher(0, i.arg(0));
    let f = Arc::new(f);
    Arc::new(RelayPub { upstream: Box::new(up), make: move || MapL { f: (*f).clone(), out } })
}
pub static MAP: Spec = Spec {
    stem: "_$s7Combine10PublishersO3MapV",
    name: "Publishers.Map",
    params: 2,
    fields: |a| vec![a[0], l_closure()],
    output: Some(|a| a[1]),
    failure: Some(|a| failure_of(a[0])),
    make: Some(make_map),
    ma: ma_map,
};
combine_accessor!(ma_map, MAP);
pub static TRY_MAP: Spec = Spec {
    stem: "_$s7Combine10PublishersO6TryMapV",
    name: "Publishers.TryMap",
    params: 2,
    fields: |a| vec![a[0], l_closure()],
    output: Some(|a| a[1]),
    failure: Some(|_| error_existential()),
    make: Some(make_map),
    ma: ma_try_map,
};
combine_accessor!(ma_try_map, TRY_MAP);

// ---------------------------------------------------------------- CompactMap / TryCompactMap

struct CompactMapL {
    f: Closure,
    out: u64,
}
impl Logic for CompactMapL {
    fn value(&self, v: Val, e: &mut Emit) {
        let opt = optional_of(self.out);
        match self.f.map(&[v.p()], opt) {
            Ok(x) => {
                if is_nil(self.out, x.p()) {
                    e.drop_one();
                } else {
                    e.value(x.consume(|p| Val::take(self.out, p)));
                }
            }
            Err(err) => e.fail_with_error(err),
        }
    }
}
fn make_compact_map(i: &Inst) -> Arc<dyn Pub> {
    let (f, out) = (Arc::new(i.closure(1)), i.arg(1));
    Arc::new(RelayPub { upstream: Box::new(i.publisher(0, i.arg(0))), make: move || CompactMapL { f: (*f).clone(), out } })
}
pub static COMPACT_MAP: Spec = Spec {
    stem: "_$s7Combine10PublishersO10CompactMapV",
    name: "Publishers.CompactMap",
    params: 2,
    fields: |a| vec![a[0], l_closure()],
    output: Some(|a| a[1]),
    failure: Some(|a| failure_of(a[0])),
    make: Some(make_compact_map),
    ma: ma_compact_map,
};
combine_accessor!(ma_compact_map, COMPACT_MAP);
pub static TRY_COMPACT_MAP: Spec = Spec {
    stem: "_$s7Combine10PublishersO13TryCompactMapV",
    name: "Publishers.TryCompactMap",
    params: 2,
    fields: |a| vec![a[0], l_closure()],
    output: Some(|a| a[1]),
    failure: Some(|_| error_existential()),
    make: Some(make_compact_map),
    ma: ma_try_compact_map,
};
combine_accessor!(ma_try_compact_map, TRY_COMPACT_MAP);

// ---------------------------------------------------------------- MapKeyPath

struct KeyPathL {
    kp: u64,
    out: u64,
}
unsafe impl Send for KeyPathL {}
unsafe impl Sync for KeyPathL {}
impl Logic for KeyPathL {
    fn value(&self, v: Val, e: &mut Emit) {
        e.value(Val::make(self.out, |p| keypath::get(p, v.p(), self.kp)));
    }
}
impl Drop for KeyPathL {
    fn drop(&mut self) {
        release(self.kp);
    }
}
fn make_map_keypath(i: &Inst) -> Arc<dyn Pub> {
    let (kp, out) = (i.val(1, l_object()), i.arg(1));
    Arc::new(RelayPub {
        upstream: Box::new(i.publisher(0, i.arg(0))),
        make: move || KeyPathL { kp: retain(rd64(kp.p())), out },
    })
}
pub static MAP_KEYPATH: Spec = Spec {
    stem: "_$s7Combine10PublishersO10MapKeyPathV",
    name: "Publishers.MapKeyPath",
    params: 2,
    fields: |a| vec![a[0], l_object()],
    output: Some(|a| a[1]),
    failure: Some(|a| failure_of(a[0])),
    make: Some(make_map_keypath),
    ma: ma_map_keypath,
};
combine_accessor!(ma_map_keypath, MAP_KEYPATH);

// ---------------------------------------------------------------- Filter / TryFilter

struct FilterL {
    f: Closure,
}
impl Logic for FilterL {
    fn value(&self, v: Val, e: &mut Emit) {
        match self.f.predicate(&[v.p()]) {
            Ok(true) => e.value(v),
            Ok(false) => e.drop_one(),
            Err(err) => e.fail_with_error(err),
        }
    }
}
fn make_filter(i: &Inst) -> Arc<dyn Pub> {
    let f = Arc::new(i.closure(1));
    Arc::new(RelayPub { upstream: Box::new(i.publisher(0, i.arg(0))), make: move || FilterL { f: (*f).clone() } })
}
pub static FILTER: Spec = Spec {
    stem: "_$s7Combine10PublishersO6FilterV",
    name: "Publishers.Filter",
    params: 1,
    fields: |a| vec![a[0], l_closure()],
    output: Some(|a| output_of(a[0])),
    failure: Some(|a| failure_of(a[0])),
    make: Some(make_filter),
    ma: ma_filter,
};
combine_accessor!(ma_filter, FILTER);
pub static TRY_FILTER: Spec = Spec {
    stem: "_$s7Combine10PublishersO9TryFilterV",
    name: "Publishers.TryFilter",
    params: 1,
    fields: |a| vec![a[0], l_closure()],
    output: Some(|a| output_of(a[0])),
    failure: Some(|_| error_existential()),
    make: Some(make_filter),
    ma: ma_try_filter,
};
combine_accessor!(ma_try_filter, TRY_FILTER);

// ---------------------------------------------------------------- RemoveDuplicates

struct RemoveDupL {
    f: Closure,
    last: Mutex<Option<Val>>,
}
impl Logic for RemoveDupL {
    fn value(&self, v: Val, e: &mut Emit) {
        let previous = lock(&self.last).take();
        let same = previous.as_ref().map_or(Ok(false), |prev| self.f.predicate(&[prev.p(), v.p()]));
        match same {
            Ok(true) => {
                *lock(&self.last) = previous;
                e.drop_one();
            }
            Ok(false) => {
                *lock(&self.last) = Some(v.clone());
                e.value(v);
            }
            Err(err) => e.fail_with_error(err),
        }
    }
}
fn make_remove_duplicates(i: &Inst) -> Arc<dyn Pub> {
    let f = Arc::new(i.closure(1));
    Arc::new(RelayPub { upstream: Box::new(i.publisher(0, i.arg(0))), make: move || RemoveDupL { f: (*f).clone(), last: Mutex::new(None) } })
}
pub static REMOVE_DUPLICATES: Spec = Spec {
    stem: "_$s7Combine10PublishersO16RemoveDuplicatesV",
    name: "Publishers.RemoveDuplicates",
    params: 1,
    fields: |a| vec![a[0], l_closure()],
    output: Some(|a| output_of(a[0])),
    failure: Some(|a| failure_of(a[0])),
    make: Some(make_remove_duplicates),
    ma: ma_remove_duplicates,
};
combine_accessor!(ma_remove_duplicates, REMOVE_DUPLICATES);

// ---------------------------------------------------------------- Scan

struct ScanL {
    f: Closure,
    acc: Mutex<Val>,
}
impl Logic for ScanL {
    fn value(&self, v: Val, e: &mut Emit) {
        let acc = lock(&self.acc).clone();
        match self.f.map(&[acc.p(), v.p()], acc.md()) {
            Ok(next) => {
                *lock(&self.acc) = next.clone();
                e.value(next);
            }
            Err(err) => e.fail_with_error(err),
        }
    }
}
fn make_scan(i: &Inst) -> Arc<dyn Pub> {
    let (initial, f) = (Arc::new(i.val(1, i.arg(1))), Arc::new(i.closure(2)));
    Arc::new(RelayPub { upstream: Box::new(i.publisher(0, i.arg(0))), make: move || ScanL { f: (*f).clone(), acc: Mutex::new((*initial).clone()) } })
}
pub static SCAN: Spec = Spec {
    stem: "_$s7Combine10PublishersO4ScanV",
    name: "Publishers.Scan",
    params: 2,
    fields: |a| vec![a[0], a[1], l_closure()],
    output: Some(|a| a[1]),
    failure: Some(|a| failure_of(a[0])),
    make: Some(make_scan),
    ma: ma_scan,
};
combine_accessor!(ma_scan, SCAN);
pub static TRY_SCAN: Spec = Spec {
    stem: "_$s7Combine10PublishersO7TryScanV",
    name: "Publishers.TryScan",
    params: 2,
    fields: |a| vec![a[0], a[1], l_closure()],
    output: Some(|a| a[1]),
    failure: Some(|_| error_existential()),
    make: Some(make_scan),
    ma: ma_try_scan,
};
combine_accessor!(ma_try_scan, TRY_SCAN);

// ---------------------------------------------------------------- Drop / DropWhile

struct DropL {
    left: Mutex<i64>,
}
impl Logic for DropL {
    fn value(&self, v: Val, e: &mut Emit) {
        let mut n = lock(&self.left);
        if *n > 0 {
            *n -= 1;
            e.drop_one();
        } else {
            drop(n);
            e.value(v);
        }
    }
}
fn make_drop(i: &Inst) -> Arc<dyn Pub> {
    let n = i.int(1);
    Arc::new(RelayPub { upstream: Box::new(i.publisher(0, i.arg(0))), make: move || DropL { left: Mutex::new(n) } })
}
pub static DROP: Spec = Spec {
    stem: "_$s7Combine10PublishersO4DropV",
    name: "Publishers.Drop",
    params: 1,
    fields: |a| vec![a[0], l_int()],
    output: Some(|a| output_of(a[0])),
    failure: Some(|a| failure_of(a[0])),
    make: Some(make_drop),
    ma: ma_drop,
};
combine_accessor!(ma_drop, DROP);

struct DropWhileL {
    f: Closure,
    dropping: Mutex<bool>,
}
impl Logic for DropWhileL {
    fn value(&self, v: Val, e: &mut Emit) {
        if *lock(&self.dropping) {
            match self.f.predicate(&[v.p()]) {
                Ok(true) => return e.drop_one(),
                Ok(false) => *lock(&self.dropping) = false,
                Err(err) => return e.fail_with_error(err),
            }
        }
        e.value(v);
    }
}
fn make_drop_while(i: &Inst) -> Arc<dyn Pub> {
    let f = Arc::new(i.closure(1));
    Arc::new(RelayPub { upstream: Box::new(i.publisher(0, i.arg(0))), make: move || DropWhileL { f: (*f).clone(), dropping: Mutex::new(true) } })
}
pub static DROP_WHILE: Spec = Spec {
    stem: "_$s7Combine10PublishersO9DropWhileV",
    name: "Publishers.DropWhile",
    params: 1,
    fields: |a| vec![a[0], l_closure()],
    output: Some(|a| output_of(a[0])),
    failure: Some(|a| failure_of(a[0])),
    make: Some(make_drop_while),
    ma: ma_drop_while,
};
combine_accessor!(ma_drop_while, DROP_WHILE);

// ---------------------------------------------------------------- First / FirstWhere / prefix

struct FirstL {
    f: Option<Closure>,
}
impl Logic for FirstL {
    fn value(&self, v: Val, e: &mut Emit) {
        match &self.f {
            None => {
                e.value(v);
                e.finish(Completion::Finished);
            }
            Some(f) => match f.predicate(&[v.p()]) {
                Ok(true) => {
                    e.value(v);
                    e.finish(Completion::Finished);
                }
                Ok(false) => e.drop_one(),
                Err(err) => e.fail_with_error(err),
            },
        }
    }
    fn upstream_demand(&self, d: Demand) -> Demand {
        if d > 0 { UNLIMITED } else { 0 }
    }
}
fn make_first(i: &Inst) -> Arc<dyn Pub> {
    Arc::new(RelayPub { upstream: Box::new(i.publisher(0, i.arg(0))), make: || FirstL { f: None } })
}
fn make_first_where(i: &Inst) -> Arc<dyn Pub> {
    let f = Arc::new(i.closure(1));
    Arc::new(RelayPub { upstream: Box::new(i.publisher(0, i.arg(0))), make: move || FirstL { f: Some((*f).clone()) } })
}
pub static FIRST: Spec = Spec {
    stem: "_$s7Combine10PublishersO5FirstV",
    name: "Publishers.First",
    params: 1,
    fields: |a| vec![a[0]],
    output: Some(|a| output_of(a[0])),
    failure: Some(|a| failure_of(a[0])),
    make: Some(make_first),
    ma: ma_first,
};
combine_accessor!(ma_first, FIRST);
pub static FIRST_WHERE: Spec = Spec {
    stem: "_$s7Combine10PublishersO10FirstWhereV",
    name: "Publishers.FirstWhere",
    params: 1,
    fields: |a| vec![a[0], l_closure()],
    output: Some(|a| output_of(a[0])),
    failure: Some(|a| failure_of(a[0])),
    make: Some(make_first_where),
    ma: ma_first_where,
};
combine_accessor!(ma_first_where, FIRST_WHERE);

/// `Publishers.Output`: the values whose index falls in `lower..<upper`.
struct RangeL {
    lower: i64,
    upper: i64,
    index: Mutex<i64>,
}
impl Logic for RangeL {
    fn value(&self, v: Val, e: &mut Emit) {
        let mut i = lock(&self.index);
        let at = *i;
        *i += 1;
        drop(i);
        if at < self.lower {
            e.drop_one();
            return;
        }
        if at < self.upper {
            e.value(v);
        }
        if at + 1 >= self.upper {
            e.finish(Completion::Finished);
        }
    }
}
fn make_output(i: &Inst) -> Arc<dyn Pub> {
    let (lower, upper) = (i.int(1), i.int(2));
    if upper <= lower {
        // Nothing can come out: it finishes without waiting for a value.
        return Arc::new(super::sources::ListPub { values: Vec::new(), end: Completion::Finished });
    }
    Arc::new(RelayPub { upstream: Box::new(i.publisher(0, i.arg(0))), make: move || RangeL { lower, upper, index: Mutex::new(0) } })
}
pub static OUTPUT: Spec = Spec {
    stem: "_$s7Combine10PublishersO6OutputV",
    name: "Publishers.Output",
    params: 1,
    fields: |a| vec![a[0], l_int(), l_int()],
    output: Some(|a| output_of(a[0])),
    failure: Some(|a| failure_of(a[0])),
    make: Some(make_output),
    ma: ma_output,
};
combine_accessor!(ma_output, OUTPUT);

// ---------------------------------------------------------------- HandleEvents

struct EventsL {
    on_sub: Closure,
    on_output: Closure,
    on_completion: Closure,
    on_cancel: Closure,
    on_request: Closure,
    failure: u64,
}
impl Logic for EventsL {
    fn value(&self, v: Val, e: &mut Emit) {
        if self.on_output.is_some() {
            let _ = self.on_output.call(&[v.p()], 0);
        }
        e.value(v);
    }
    fn completion(&self, c: Completion, e: &mut Emit) {
        if self.on_completion.is_some() {
            let s = completion_to_swift(&c, self.failure);
            let _ = self.on_completion.call(&[s.p()], 0);
        }
        e.finish(c);
    }
    fn upstream_demand(&self, d: Demand) -> Demand {
        if self.on_request.is_some() {
            let _ = self.on_request.call(&[d], 0);
        }
        d
    }
    fn subscribed_with(&self, s: &Arc<dyn Subscription>) {
        if self.on_sub.is_some() {
            let ex = subscription_existential(s.clone());
            let _ = self.on_sub.call(&[ex.p()], 0);
        }
    }
    fn cancelled(&self) {
        if self.on_cancel.is_some() {
            let _ = self.on_cancel.call(&[], 0);
        }
    }
}
fn make_handle_events(i: &Inst) -> Arc<dyn Pub> {
    let cl: Arc<Vec<Closure>> = Arc::new((1..=5).map(|k| i.closure(k)).collect());
    let failure = failure_of(i.arg(0));
    Arc::new(RelayPub {
        upstream: Box::new(i.publisher(0, i.arg(0))),
        make: move || EventsL {
            on_sub: cl[0].clone(),
            on_output: cl[1].clone(),
            on_completion: cl[2].clone(),
            on_cancel: cl[3].clone(),
            on_request: cl[4].clone(),
            failure,
        },
    })
}
pub static HANDLE_EVENTS: Spec = Spec {
    stem: "_$s7Combine10PublishersO12HandleEventsV",
    name: "Publishers.HandleEvents",
    params: 1,
    fields: |a| vec![a[0], l_closure(), l_closure(), l_closure(), l_closure(), l_closure()],
    output: Some(|a| output_of(a[0])),
    failure: Some(|a| failure_of(a[0])),
    make: Some(make_handle_events),
    ma: ma_handle_events,
};
combine_accessor!(ma_handle_events, HANDLE_EVENTS);

// ---------------------------------------------------------------- SetFailureType

struct PassL;
impl Logic for PassL {
    fn value(&self, v: Val, e: &mut Emit) {
        e.value(v);
    }
}
fn make_set_failure_type(i: &Inst) -> Arc<dyn Pub> {
    Arc::new(RelayPub { upstream: Box::new(i.publisher(0, i.arg(0))), make: || PassL })
}
pub static SET_FAILURE_TYPE: Spec = Spec {
    stem: "_$s7Combine10PublishersO14SetFailureTypeV",
    name: "Publishers.SetFailureType",
    params: 2,
    fields: |a| vec![a[0]],
    output: Some(|a| output_of(a[0])),
    failure: Some(|a| a[1]),
    make: Some(make_set_failure_type),
    ma: ma_set_failure_type,
};
combine_accessor!(ma_set_failure_type, SET_FAILURE_TYPE);

// ---------------------------------------------------------------- operator methods

/// `Self` value at `self_` copied into field 0 of a new operator value.
fn with_upstream(spec: &'static Spec, args: &[u64], out: u64, self_md: u64, self_: u64, rest: impl FnOnce(&dyn Fn(usize) -> u64)) -> u64 {
    build(spec, args, out, |at| {
        init_copy(self_md, at(0), self_);
        rest(at);
    })
}

// map<T>(_:) / tryMap / compactMap / tryCompactMap: arg0/1 = closure, arg2 = Self, arg3 = T
fn transform_op(f: &mut SwiftFrame, spec: &'static Spec) {
    let (func, ctx, self_md, t) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3));
    with_upstream(spec, &[self_md, t], f.indirect, self_md, f.self_, |at| put_closure(at(1), func, ctx));
}
extern "C" fn body_map(f: &mut SwiftFrame) {
    transform_op(f, &MAP)
}
crate::swift_entry!(obuntu_aot_comb_map, body_map);
extern "C" fn body_try_map(f: &mut SwiftFrame) {
    transform_op(f, &TRY_MAP)
}
crate::swift_entry!(obuntu_aot_comb_try_map, body_try_map);
extern "C" fn body_compact_map(f: &mut SwiftFrame) {
    transform_op(f, &COMPACT_MAP)
}
crate::swift_entry!(obuntu_aot_comb_compact_map, body_compact_map);
extern "C" fn body_try_compact_map(f: &mut SwiftFrame) {
    transform_op(f, &TRY_COMPACT_MAP)
}
crate::swift_entry!(obuntu_aot_comb_try_compact_map, body_try_compact_map);

// Publishers.Map.map / CompactMap.map / CompactMap.compactMap: the operator itself is the
// upstream (self = &operator, arg2 = Self metadata, arg3 = T).
extern "C" fn body_chained_map(f: &mut SwiftFrame) {
    transform_op(f, &MAP)
}
crate::swift_entry!(obuntu_aot_comb_chained_map, body_chained_map);
extern "C" fn body_chained_compact_map(f: &mut SwiftFrame) {
    transform_op(f, &COMPACT_MAP)
}
crate::swift_entry!(obuntu_aot_comb_chained_compact_map, body_chained_compact_map);

// map<T>(_ keyPath): arg0 = key path, arg1 = Self; T is the key path's value type
extern "C" fn body_map_keypath(f: &mut SwiftFrame) {
    let (kp, self_md) = (f.arg(0), f.arg(1));
    let t = keypath::value_type(kp);
    with_upstream(&MAP_KEYPATH, &[self_md, t], f.indirect, self_md, f.self_, |at| {
        retain(kp);
        wr64(at(1), kp);
    });
}
crate::swift_entry!(obuntu_aot_comb_map_keypath, body_map_keypath);

// replaceNil(with: T) where Output == T?: arg0 = &T, arg1 = Self, arg2 = T
extern "C" fn body_replace_nil(f: &mut SwiftFrame) {
    let (value, self_md, t) = (Val::copy(f.arg(2), f.arg(0)), f.arg(1), f.arg(2));
    let (func, ctx) = swift_closure(move |cf| {
        // (T?) -> T: arg0 = &input, indirect = &out
        let (input, out) = (cf.arg(0), cf.indirect);
        if is_nil(t, input) {
            init_copy(t, out, value.p());
        } else {
            init_copy(t, out, input);
        }
    });
    with_upstream(&MAP, &[self_md, t], f.indirect, self_md, f.self_, |at| {
        wr64(at(1), func);
        wr64(at(1) + 8, ctx);
    });
}
crate::swift_entry!(obuntu_aot_comb_replace_nil, body_replace_nil);

// filter / tryFilter / drop(while:) / first(where:) / removeDuplicates(by:): arg0/1 = closure, arg2 = Self
fn predicate_op(f: &mut SwiftFrame, spec: &'static Spec) {
    let (func, ctx, self_md) = (f.arg(0), f.arg(1), f.arg(2));
    with_upstream(spec, &[self_md], f.indirect, self_md, f.self_, |at| put_closure(at(1), func, ctx));
}
extern "C" fn body_filter(f: &mut SwiftFrame) {
    predicate_op(f, &FILTER)
}
crate::swift_entry!(obuntu_aot_comb_filter, body_filter);
extern "C" fn body_try_filter(f: &mut SwiftFrame) {
    predicate_op(f, &TRY_FILTER)
}
crate::swift_entry!(obuntu_aot_comb_try_filter, body_try_filter);
extern "C" fn body_drop_while(f: &mut SwiftFrame) {
    predicate_op(f, &DROP_WHILE)
}
crate::swift_entry!(obuntu_aot_comb_drop_while, body_drop_while);
extern "C" fn body_first_where(f: &mut SwiftFrame) {
    predicate_op(f, &FIRST_WHERE)
}
crate::swift_entry!(obuntu_aot_comb_first_where, body_first_where);
extern "C" fn body_remove_duplicates_by(f: &mut SwiftFrame) {
    predicate_op(f, &REMOVE_DUPLICATES)
}
crate::swift_entry!(obuntu_aot_comb_remove_duplicates_by, body_remove_duplicates_by);
// Publishers.Filter.filter(_:): chains into one Filter
extern "C" fn body_chained_filter(f: &mut SwiftFrame) {
    predicate_op(f, &FILTER)
}
crate::swift_entry!(obuntu_aot_comb_chained_filter, body_chained_filter);

// removeDuplicates() where Output: Equatable: arg0 = Self, arg1 = Self: Publisher, arg2 = Output: Equatable
extern "C" fn body_remove_duplicates(f: &mut SwiftFrame) {
    let (self_md, eq_wt) = (f.arg(0), f.arg(2));
    let out = output_of(self_md);
    let (func, ctx) = swift_closure(move |cf| {
        // (Output, Output) -> Bool
        let r = crate::container_eq::equal(out, eq_wt, cf.arg(0), cf.arg(1));
        cf.ret1(r as u64);
    });
    with_upstream(&REMOVE_DUPLICATES, &[self_md], f.indirect, self_md, f.self_, |at| {
        wr64(at(1), func);
        wr64(at(1) + 8, ctx);
    });
}
crate::swift_entry!(obuntu_aot_comb_remove_duplicates, body_remove_duplicates);

// first(): arg0 = Self
extern "C" fn body_first(f: &mut SwiftFrame) {
    let self_md = f.arg(0);
    with_upstream(&FIRST, &[self_md], f.indirect, self_md, f.self_, |_| {});
}
crate::swift_entry!(obuntu_aot_comb_first, body_first);

// dropFirst(_ count): arg0 = count, arg1 = Self
extern "C" fn body_drop_first(f: &mut SwiftFrame) {
    let (n, self_md) = (f.arg(0), f.arg(1));
    with_upstream(&DROP, &[self_md], f.indirect, self_md, f.self_, |at| wr64(at(1), n));
}
crate::swift_entry!(obuntu_aot_comb_drop_first, body_drop_first);

// prefix(_ maxLength): arg0 = n, arg1 = Self
extern "C" fn body_prefix(f: &mut SwiftFrame) {
    let (n, self_md) = (f.arg(0), f.arg(1));
    with_upstream(&OUTPUT, &[self_md], f.indirect, self_md, f.self_, |at| {
        wr64(at(1), 0);
        wr64(at(2), n);
    });
}
crate::swift_entry!(obuntu_aot_comb_prefix, body_prefix);

// scan<T>(_ initialResult: T, _ next: (T, Output) -> T): arg0 = &T, arg1/2 = closure, arg3 = Self, arg4 = T
extern "C" fn body_scan(f: &mut SwiftFrame) {
    let (init, func, ctx, self_md, t) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3), f.arg(4));
    with_upstream(&SCAN, &[self_md, t], f.indirect, self_md, f.self_, |at| {
        init_copy(t, at(1), init);
        put_closure(at(2), func, ctx);
    });
}
crate::swift_entry!(obuntu_aot_comb_scan, body_scan);

// handleEvents(receiveSubscription:receiveOutput:receiveCompletion:receiveCancel:receiveRequest:):
// arg0..9 = five optional closures, arg10 = Self
extern "C" fn body_handle_events(f: &mut SwiftFrame) {
    let self_md = f.arg(10);
    let cl: Vec<(u64, u64)> = (0..5).map(|k| (f.arg(2 * k), f.arg(2 * k + 1))).collect();
    with_upstream(&HANDLE_EVENTS, &[self_md], f.indirect, self_md, f.self_, |at| {
        for (k, (func, ctx)) in cl.iter().enumerate() {
            put_closure(at(1 + k), *func, *ctx);
        }
    });
}
crate::swift_entry!(obuntu_aot_comb_handle_events, body_handle_events);

// setFailureType(to:) where Failure == Never: arg0 = E.Type, arg1 = Self, arg2 = E
extern "C" fn body_set_failure_type(f: &mut SwiftFrame) {
    let (self_md, e) = (f.arg(1), f.arg(2));
    with_upstream(&SET_FAILURE_TYPE, &[self_md, e], f.indirect, self_md, f.self_, |_| {});
}
crate::swift_entry!(obuntu_aot_comb_set_failure_type, body_set_failure_type);

// Publishers.Map.receive(subscriber:): self = &map, arg0 = &subscriber, arg1 = Self, arg2 = S, arg3 = S wt
extern "C" fn body_map_receive(f: &mut SwiftFrame) {
    receive_subscriber(f.arg(1), f.self_, f.arg(2), f.arg(0), f.arg(3));
}
crate::swift_entry!(obuntu_aot_comb_map_receive, body_map_receive);

// PrefetchStrategy: keepFull (0) / byRequest (1), one byte
pub(super) fn prefetch_type() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| plain_enum("7Combine10PublishersO16PrefetchStrategyO", "PrefetchStrategy", &[], 2))
}
extern "C" fn prefetch_accessor(_request: usize) -> MetadataResponse {
    MetadataResponse { value: prefetch_type().1 as *const c_void, state: 0 }
}

/// A `Publishers` enum that is not generic in its layout: its descriptor and metadata.
pub(super) fn plain_enum(mangled: &str, name: &str, payloads: &[u64], empty_cases: u32) -> (u64, u64) {
    let d = crate::gtype::plain_descriptor(namespace("Publishers"), name, true);
    let payloads: Vec<usize> = payloads.iter().map(|&p| p as usize).collect();
    let md = crate::tuple_meta::host_enum_metadata(d as *const c_void, &[], &payloads, empty_cases);
    crate::metadata::register_mangled_type(mangled, md);
    (d, md as u64)
}

// ---------------------------------------------------------------- symbols

pub static SPECS: &[&Spec] = &[
    &MAP,
    &TRY_MAP,
    &COMPACT_MAP,
    &TRY_COMPACT_MAP,
    &MAP_KEYPATH,
    &FILTER,
    &TRY_FILTER,
    &REMOVE_DUPLICATES,
    &SCAN,
    &TRY_SCAN,
    &DROP,
    &DROP_WHILE,
    &FIRST,
    &FIRST_WHERE,
    &OUTPUT,
    &HANDLE_EVENTS,
    &SET_FAILURE_TYPE,
];

/// Cases of enums other modules cannot see the layout of: they read a case's number here.
pub(super) static ENUM_CASES: [u32; 3] = [0, 1, 2];

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    syms.extend([
        ("_$s7Combine9PublisherPAAE3mapyAA10PublishersO3MapVy_xqd__Gqd__6OutputQzclF", crate::swift_entry_addr!(obuntu_aot_comb_map)),
        ("_$s7Combine10PublishersO3MapV7receive10subscriberyqd___t5InputQyd__Rs_AA10SubscriberRd__7FailureQyd__AKRtzlF", crate::swift_entry_addr!(obuntu_aot_comb_map_receive)),
        ("_$s7Combine9PublisherPAAE6tryMapyAA10PublishersO03TryC0Vy_xqd__Gqd__6OutputQzKclF", crate::swift_entry_addr!(obuntu_aot_comb_try_map)),
        ("_$s7Combine9PublisherPAAE10compactMapyAA10PublishersO07CompactD0Vy_xqd__Gqd__Sg6OutputQzclF", crate::swift_entry_addr!(obuntu_aot_comb_compact_map)),
        ("_$s7Combine9PublisherPAAE13tryCompactMapyAA10PublishersO03TrycD0Vy_xqd__Gqd__Sg6OutputQzKclF", crate::swift_entry_addr!(obuntu_aot_comb_try_compact_map)),
        ("_$s7Combine10PublishersO10CompactMapV3mapyAEy_xqd__Gqd__q_clF", crate::swift_entry_addr!(obuntu_aot_comb_chained_map)),
        ("_$s7Combine10PublishersO3MapV3mapyAEy_xqd__Gqd__q_clF", crate::swift_entry_addr!(obuntu_aot_comb_chained_map)),
        ("_$s7Combine10PublishersO10CompactMapV07compactD0yAEy_xqd__Gqd__Sgq_clF", crate::swift_entry_addr!(obuntu_aot_comb_chained_compact_map)),
        ("_$s7Combine9PublisherPAAE3mapyAA10PublishersO10MapKeyPathVy_xqd__Gs0fG0Cy6OutputQzqd__GlF", crate::swift_entry_addr!(obuntu_aot_comb_map_keypath)),
        ("_$s7Combine9PublisherPAAE10replaceNil4withAA10PublishersO3MapVy_xqd__Gqd___tqd__Sg6OutputRtzlF", crate::swift_entry_addr!(obuntu_aot_comb_replace_nil)),
        ("_$s7Combine9PublisherPAAE6filteryAA10PublishersO6FilterVy_xGSb6OutputQzcF", crate::swift_entry_addr!(obuntu_aot_comb_filter)),
        ("_$s7Combine10PublishersO6FilterV6filteryAEy_xGSb6OutputQzcF", crate::swift_entry_addr!(obuntu_aot_comb_chained_filter)),
        ("_$s7Combine9PublisherPAAE9tryFilteryAA10PublishersO03TryC0Vy_xGSb6OutputQzKcF", crate::swift_entry_addr!(obuntu_aot_comb_try_filter)),
        ("_$s7Combine9PublisherPAAE4drop5whileAA10PublishersO9DropWhileVy_xGSb6OutputQzc_tF", crate::swift_entry_addr!(obuntu_aot_comb_drop_while)),
        ("_$s7Combine9PublisherPAAE5first5whereAA10PublishersO10FirstWhereVy_xGSb6OutputQzc_tF", crate::swift_entry_addr!(obuntu_aot_comb_first_where)),
        ("_$s7Combine9PublisherPAAE16removeDuplicates2byAA10PublishersO06RemoveD0Vy_xGSb6OutputQz_ALtc_tF", crate::swift_entry_addr!(obuntu_aot_comb_remove_duplicates_by)),
        ("_$s7Combine9PublisherPAASQ6OutputRpzrlE16removeDuplicatesAA10PublishersO06RemoveE0Vy_xGyF", crate::swift_entry_addr!(obuntu_aot_comb_remove_duplicates)),
        ("_$s7Combine9PublisherPAAE5firstAA10PublishersO5FirstVy_xGyF", crate::swift_entry_addr!(obuntu_aot_comb_first)),
        ("_$s7Combine9PublisherPAAE9dropFirstyAA10PublishersO4DropVy_xGSiF", crate::swift_entry_addr!(obuntu_aot_comb_drop_first)),
        ("_$s7Combine9PublisherPAAE6prefixyAA10PublishersO6OutputVy_xGSiF", crate::swift_entry_addr!(obuntu_aot_comb_prefix)),
        ("_$s7Combine9PublisherPAAE4scanyAA10PublishersO4ScanVy_xqd__Gqd___qd__qd___6OutputQztctlF", crate::swift_entry_addr!(obuntu_aot_comb_scan)),
        ("_$s7Combine9PublisherPAAE12handleEvents19receiveSubscription0E6Output0E10Completion0E6Cancel0E7RequestAA10PublishersO06HandleD0Vy_xGyAA0F0_pcSg_y0G0QzcSgyAA11SubscribersO0H0Oy_7FailureQzGcSgyycSgyAU6DemandVcSgtF", crate::swift_entry_addr!(obuntu_aot_comb_handle_events)),
        ("_$s7Combine9PublisherPAAs5NeverO7FailureRtzrlE03setD4Type2toAA10PublishersO03SetdF0Vy_xqd__Gqd__m_ts5ErrorRd__lF", crate::swift_entry_addr!(obuntu_aot_comb_set_failure_type)),
        ("_$s7Combine10PublishersO16PrefetchStrategyO8keepFullyA2EmFWC", &ENUM_CASES[0] as *const u32 as usize),
        ("_$s7Combine10PublishersO16PrefetchStrategyO9byRequestyA2EmFWC", &ENUM_CASES[1] as *const u32 as usize),
        ("_$s7Combine10PublishersO16PrefetchStrategyOMa", prefetch_accessor as *const () as usize),
        ("_$s7Combine10PublishersO16PrefetchStrategyOMn", prefetch_type().0 as usize),
    ]);
}
