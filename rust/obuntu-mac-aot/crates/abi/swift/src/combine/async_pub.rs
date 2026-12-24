//! `Combine.AsyncPublisher<P>` and `Combine.AsyncThrowingPublisher<P>`, plus
//! `Publisher.values`, bridging any Combine `Publisher` to Swift Concurrency's
//! `AsyncSequence` / `AsyncIteratorProtocol`.

use super::core::*;
use super::protocols::*;
use super::types::*;
use crate::concurrency::abi::{finish, function_pointer};
use crate::concurrency::protocols::protocol as concurrency_protocol;
use crate::concurrency::stream::{define_iterator, iterator_witnesses, sequence_witnesses};
use crate::concurrency::task::{self, Parked};
use crate::concurrency::{async_symbol, box_error};
use crate::rt::*;
use crate::swiftcc::SwiftFrame;
use crate::{conformance, gtype, metadata};
use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::sync::{Arc, Mutex, OnceLock, Weak};

// ---------------------------------------------------------------- descriptors & metadata

#[derive(Clone, Copy, PartialEq, Eq)]
enum Flavour {
    Plain,
    Throwing,
}
use Flavour::*;

struct Types {
    seq: u64,
    iter: u64,
}

fn types(flavour: Flavour) -> &'static Types {
    fn one_ref(d: *const c_void, key: &[usize]) -> *const c_void {
        crate::tuple_meta::host_struct_metadata(d, key, &[l_object() as usize])
    }
    static T: [OnceLock<Types>; 2] = [const { OnceLock::new() }; 2];
    T[flavour as usize].get_or_init(|| {
        let (name, mangled) = match flavour {
            Plain => ("AsyncPublisher", "7Combine14AsyncPublisherV"),
            Throwing => ("AsyncThrowingPublisher", "7Combine22AsyncThrowingPublisherV"),
        };
        let reqs = [(0u16, proto_publisher())];
        let seq = gtype::struct_descriptor(gtype::module_descriptor("Combine"), name, 1, &reqs, 0, one_ref);
        metadata::register_host_generic_name(mangled, seq as *const c_void);
        let iter = gtype::struct_descriptor(seq, "Iterator", 1, &reqs, 0, one_ref);
        metadata::register_host_generic_name(&format!("{mangled}8IteratorV"), iter as *const c_void);
        Types { seq, iter }
    })
}

extern "C" fn ma_async_pub(_req: usize, p: usize, wt: usize) -> metadata::MetadataResponse {
    gtype::access(types(Plain).seq, [p, wt, 0])
}
extern "C" fn ma_async_pub_iter(_req: usize, p: usize, wt: usize) -> metadata::MetadataResponse {
    gtype::access(types(Plain).iter, [p, wt, 0])
}
extern "C" fn ma_async_throwing_pub(_req: usize, p: usize, wt: usize) -> metadata::MetadataResponse {
    gtype::access(types(Throwing).seq, [p, wt, 0])
}
extern "C" fn ma_async_throwing_pub_iter(_req: usize, p: usize, wt: usize) -> metadata::MetadataResponse {
    gtype::access(types(Throwing).iter, [p, wt, 0])
}

// ---------------------------------------------------------------- runtime bridge

struct AsyncPub {
    upstream: AnyPub,
    throwing: bool,
}

fn pub_class() -> &'static BoxClass<Arc<AsyncPub>> {
    static C: OnceLock<BoxClass<Arc<AsyncPub>>> = OnceLock::new();
    C.get_or_init(|| BoxClass::new("_ObuntuCombineAsyncPublisher"))
}

struct IterState {
    values: VecDeque<Val>,
    /// `Some(0)` for normal completion, `Some(error_box)` for failure.
    end: Option<u64>,
    readers: VecDeque<Parked>,
    pending_demand: Demand,
}

struct AsyncIter {
    element: u64,
    failure: u64,
    throwing: bool,
    upstream: Upstream,
    state: Mutex<IterState>,
}

impl Drop for AsyncIter {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl AsyncIter {
    fn new(p: &AsyncPub) -> Arc<Self> {
        let iter = Arc::new(AsyncIter {
            element: p.upstream.output(),
            failure: p.upstream.failure(),
            throwing: p.throwing,
            upstream: Upstream::default(),
            state: Mutex::new(IterState {
                values: VecDeque::new(),
                end: None,
                readers: VecDeque::new(),
                pending_demand: 0,
            }),
        });
        let sub = Arc::new(IterSub { iter: Arc::downgrade(&iter) });
        p.upstream.subscribe(sub);
        iter
    }

    fn cancel(&self) {
        self.upstream.cancel();
        let readers = {
            let mut s = lock(&self.state);
            if s.end.is_none() {
                s.end = Some(0);
            }
            std::mem::take(&mut s.readers)
        };
        for r in readers {
            r.wake();
        }
    }

    fn push_value(&self, v: Val) {
        let reader = {
            let mut s = lock(&self.state);
            if s.end.is_some() {
                return;
            }
            s.values.push_back(v);
            s.readers.pop_front()
        };
        if let Some(r) = reader {
            r.wake();
        }
    }

    fn push_completion(&self, c: Completion) {
        let err = match c {
            Completion::Finished => 0,
            Completion::Failure(v) if self.throwing => {
                if self.failure == error_existential() {
                    v.consume(rd64)
                } else {
                    box_error(self.failure, v.p())
                }
            }
            Completion::Failure(_) => 0,
        };
        self.upstream.clear();
        let readers = {
            let mut s = lock(&self.state);
            if s.end.is_some() {
                drop(s);
                if err != 0 {
                    release(err);
                }
                return;
            }
            s.end = Some(err);
            std::mem::take(&mut s.readers)
        };
        for r in readers {
            r.wake();
        }
    }

    fn next(self: Arc<Self>, result: u64, after: Box<dyn FnOnce(u64) + 'static>) {
        loop {
            let mut s = lock(&self.state);
            if let Some(v) = s.values.pop_front() {
                drop(s);
                v.move_into(result);
                store_nil(self.element, result, false);
                return after(0);
            }
            if let Some(end) = &mut s.end {
                let err = std::mem::take(end);
                drop(s);
                if err == 0 {
                    store_nil(self.element, result, true);
                }
                return after(err);
            }
            if s.pending_demand == 0 {
                s.pending_demand = 1;
                drop(s);
                self.upstream.request(1);
                continue;
            }
            let again = self.clone();
            s.readers.push_back(task::park(move || again.next(result, after)));
            return;
        }
    }

    fn next_in_task(self: Arc<Self>, result: u64, after: impl FnOnce(u64) + 'static) {
        let weak = Arc::downgrade(&self);
        let record = task::on_cancel(move || {
            if let Some(it) = weak.upgrade() {
                it.cancel();
            }
        });
        self.next(result, Box::new(move |err| {
            task::remove_cancellation_handler(record);
            after(err);
        }));
    }
}

struct IterSub {
    iter: Weak<AsyncIter>,
}
impl Subscriber for IterSub {
    fn receive_subscription(&self, s: Arc<dyn Subscription>) {
        let Some(it) = self.iter.upgrade() else {
            s.cancel();
            return;
        };
        if !it.upstream.set(s) {
            return;
        }
        let pending = lock(&it.state).pending_demand;
        if pending > 0 {
            it.upstream.request(pending);
        }
    }
    fn receive(&self, value: Val) -> Demand {
        let Some(it) = self.iter.upgrade() else {
            return 0;
        };
        {
            let mut s = lock(&it.state);
            s.pending_demand = sub1(s.pending_demand);
        }
        it.push_value(value);
        0
    }
    fn receive_completion(&self, c: Completion) {
        if let Some(it) = self.iter.upgrade() {
            it.push_completion(c);
        }
    }
}

fn iter_class() -> &'static BoxClass<Arc<AsyncIter>> {
    static C: OnceLock<BoxClass<Arc<AsyncIter>>> = OnceLock::new();
    C.get_or_init(|| BoxClass::new("_ObuntuCombineAsyncPublisherIterator"))
}

// ---------------------------------------------------------------- Swift entry points

fn make_values(f: &mut SwiftFrame, throwing: bool) {
    let p_md = f.arg(0);
    let upstream = AnyPub::copy(p_md, f.self_);
    let obj = pub_class().make(Arc::new(AsyncPub { upstream, throwing }));
    if f.indirect >= 0x1000 {
        wr64(f.indirect, obj);
    } else {
        f.ret1(obj);
    }
}

extern "C" fn body_values_plain(f: &mut SwiftFrame) {
    make_values(f, false);
}
extern "C" fn body_values_throwing(f: &mut SwiftFrame) {
    make_values(f, true);
}
crate::swift_entry!(obuntu_aot_comb_values_plain, body_values_plain);
crate::swift_entry!(obuntu_aot_comb_values_throwing, body_values_throwing);

fn make_iterator(f: &mut SwiftFrame) {
    let src_ptr = if f.self_ >= 0x1000 && pub_class().get(rd64(f.self_)).is_some() {
        f.self_
    } else {
        f.arg(0)
    };
    let obj = if let Some(ap) = pub_class().get(rd64(src_ptr)) {
        iter_class().make(AsyncIter::new(ap))
    } else {
        0
    };
    if f.indirect >= 0x1000 {
        wr64(f.indirect, obj);
    } else {
        f.ret1(obj);
    }
}

extern "C" fn body_make_async_iter(f: &mut SwiftFrame) {
    make_iterator(f);
}
crate::swift_entry!(obuntu_aot_comb_make_async_iter, body_make_async_iter);

extern "C" fn body_async_iter_next(f: &mut SwiftFrame) {
    let ctx = f.async_ctx;
    let result = f.arg(0);
    let Some(it) = iter_class().get(rd64(f.self_)).cloned() else {
        finish(ctx, &[], 0);
        return;
    };
    it.next_in_task(result, move |err| finish(ctx, &[], err));
}
crate::swift_entry!(obuntu_aot_comb_async_iter_next, body_async_iter_next);

fn iter_next_ptr() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| function_pointer(crate::swift_entry_addr!(obuntu_aot_comb_async_iter_next)) as u64)
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let plain = types(Plain);
    let throwing = types(Throwing);

    // AsyncPublisher<P> & Iterator
    syms.insert("_$s7Combine14AsyncPublisherVMa", ma_async_pub as *const () as usize);
    syms.insert("_$s7Combine14AsyncPublisherVMn", plain.seq as usize);
    syms.insert("_$s7Combine14AsyncPublisherV8IteratorVMa", ma_async_pub_iter as *const () as usize);
    syms.insert("_$s7Combine14AsyncPublisherV8IteratorVMn", plain.iter as usize);
    syms.insert(
        "_$s7Combine14AsyncPublisherV04makeB8IteratorAC0E0Vyx_GyF",
        crate::swift_entry_addr!(obuntu_aot_comb_make_async_iter),
    );
    async_symbol(
        syms,
        "_$s7Combine14AsyncPublisherV8IteratorV4next6OutputQzSgyYaF",
        crate::swift_entry_addr!(obuntu_aot_comb_async_iter_next),
    );

    // AsyncThrowingPublisher<P> & Iterator
    syms.insert("_$s7Combine22AsyncThrowingPublisherVMa", ma_async_throwing_pub as *const () as usize);
    syms.insert("_$s7Combine22AsyncThrowingPublisherVMn", throwing.seq as usize);
    syms.insert("_$s7Combine22AsyncThrowingPublisherV8IteratorVMa", ma_async_throwing_pub_iter as *const () as usize);
    syms.insert("_$s7Combine22AsyncThrowingPublisherV8IteratorVMn", throwing.iter as usize);
    syms.insert(
        "_$s7Combine22AsyncThrowingPublisherV04makeB8IteratorAC0F0Vyx_GyF",
        crate::swift_entry_addr!(obuntu_aot_comb_make_async_iter),
    );
    async_symbol(
        syms,
        "_$s7Combine22AsyncThrowingPublisherV8IteratorV4next6OutputQzSgyYaKF",
        crate::swift_entry_addr!(obuntu_aot_comb_async_iter_next),
    );

    // Publisher.values (throwing & non-throwing)
    syms.insert(
        "_$s7Combine9PublisherPAAE6valuesAA013AsyncThrowingB0VyxGvg",
        crate::swift_entry_addr!(obuntu_aot_comb_values_throwing),
    );
    syms.insert(
        "_$s7Combine9PublisherPAAs5NeverO7FailureRtzrlE6valuesAA05AsyncB0VyxGvg",
        crate::swift_entry_addr!(obuntu_aot_comb_values_plain),
    );

    // AsyncIteratorProtocol & AsyncSequence conformances
    for flavour in [Plain, Throwing] {
        let t = types(flavour);
        let is_throwing = flavour == Throwing;
        let iter_mc = define_iterator(t.iter, |ty| {
            let p_md = generic_arg(ty, 0);
            let out = output_of(p_md);
            let fail = if descriptor_of(ty) == types(Throwing).iter { error_existential() } else { never() };
            iterator_witnesses(out, fail, iter_next_ptr())
        });
        let seq_mc = conformance::define(t.seq, concurrency_protocol("AsyncSequence"), None, |ty| {
            let p_md = generic_arg(ty, 0);
            let p_wt = generic_arg(ty, 1);
            let is_t = descriptor_of(ty) == types(Throwing).seq;
            let iter_md = gtype::instantiate(types(if is_t { Throwing } else { Plain }).iter, &[p_md, p_wt]);
            let out = output_of(p_md);
            let fail = if is_t { error_existential() } else { never() };
            sequence_witnesses(iter_md, out, fail, crate::swift_entry_addr!(obuntu_aot_comb_make_async_iter))
        });
        if is_throwing {
            syms.insert("_$s7Combine22AsyncThrowingPublisherV8IteratorVyx_GScIAAMc", iter_mc as usize);
            syms.insert("_$s7Combine22AsyncThrowingPublisherVyxGSciAAMc", seq_mc as usize);
        } else {
            syms.insert("_$s7Combine14AsyncPublisherV8IteratorVyx_GScIAAMc", iter_mc as usize);
            syms.insert("_$s7Combine14AsyncPublisherVyxGSciAAMc", seq_mc as usize);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::combine::sources::JUST;
    use crate::combine::tests::symbols;

    #[test]
    fn async_publisher_types_and_iterator_deliver_values() {
        let syms = symbols();
        let int = known_type("Si");
        let just_md = gtype::instantiate(descriptor(&JUST), &[int]);
        let just_wt = conforms(just_md, proto_publisher());
        assert_ne!(just_wt, 0);

        let ap_md = ma_async_throwing_pub(0, just_md as usize, just_wt as usize).value;
        assert!(!ap_md.is_null());
        let it_md = ma_async_throwing_pub_iter(0, just_md as usize, just_wt as usize).value;
        assert!(!it_md.is_null());
        assert_ne!(syms.get("_$s7Combine22AsyncThrowingPublisherV8IteratorV4next6OutputQzSgyYaKFTu"), None);

        // Subscribe via AsyncIter directly and verify it receives 42 then finishes.
        let mut just_val = 42u64;
        let up = AnyPub::copy(just_md, &mut just_val as *mut u64 as u64);
        let ap = AsyncPub { upstream: up, throwing: true };
        let it = AsyncIter::new(&ap);
        let mut opt_slot = [0u64; 2];
        let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let d1 = done.clone();
        it.clone().next(opt_slot.as_mut_ptr() as u64, Box::new(move |err| {
            assert_eq!(err, 0);
            d1.store(true, std::sync::atomic::Ordering::SeqCst);
        }));
        assert!(done.load(std::sync::atomic::Ordering::SeqCst));
        assert!(!is_nil(int, opt_slot.as_ptr() as u64));
        assert_eq!(opt_slot[0], 42);

        // Second next() sees completion -> nil.
        done.store(false, std::sync::atomic::Ordering::SeqCst);
        let d2 = done.clone();
        it.next(opt_slot.as_mut_ptr() as u64, Box::new(move |err| {
            assert_eq!(err, 0);
            d2.store(true, std::sync::atomic::Ordering::SeqCst);
        }));
        assert!(done.load(std::sync::atomic::Ordering::SeqCst));
        assert!(is_nil(int, opt_slot.as_ptr() as u64));
    }
}
