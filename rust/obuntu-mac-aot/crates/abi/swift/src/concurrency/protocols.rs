//! The library's protocols: their requirements, dispatch thunks and default implementations.

use super::abi::*;
use crate::combine::core::error_existential;
use crate::metadata;
use crate::protocol_table::*;
use crate::rt::*;
use crate::swiftcc::SwiftFrame;
use std::collections::HashMap;
use std::sync::OnceLock;

pub const ITERATOR_ELEMENT: &str = "_$s7ElementScITl";
pub const ITERATOR_FAILURE: &str = "_$s7FailureScITl";
pub const ITERATOR_FAILURE_ERROR: &str = "_$sScI7FailureScI_s5ErrorTn";
pub const ITERATOR_NEXT: &str = "_$sScI4next7ElementQzSgyYaKFTq";
pub const ITERATOR_NEXT_ISOLATED: &str = "_$sScI4next9isolation7ElementQzSgScA_pSgYi_tYa7FailureQzYKFTq";
pub const SEQUENCE_ITERATOR: &str = "_$s13AsyncIteratorSciTl";
pub const SEQUENCE_ELEMENT: &str = "_$s7ElementSciTl";
pub const SEQUENCE_FAILURE: &str = "_$s7FailureSciTl";
pub const SEQUENCE_ITERATOR_CONFORMS: &str = "_$sSci13AsyncIteratorSci_ScITn";
pub const SEQUENCE_FAILURE_ERROR: &str = "_$sSci7FailureSci_s5ErrorTn";
pub const SEQUENCE_MAKE_ITERATOR: &str = "_$sSci17makeAsyncIterator0bC0QzyFTq";
pub const CLOCK_DURATION: &str = "_$s8Durations5ClockPTl";
pub const CLOCK_INSTANT: &str = "_$s7Instants5ClockPTl";
pub const CLOCK_INSTANT_CONFORMS: &str = "_$ss5ClockP7InstantAB_s0B8ProtocolTn";
pub const CLOCK_NOW: &str = "_$ss5ClockP3now7InstantQzvgTq";
pub const CLOCK_RESOLUTION: &str = "_$ss5ClockP17minimumResolution8DurationQzvgTq";
pub const CLOCK_SLEEP: &str = "_$ss5ClockP5sleep5until9tolerancey7InstantQz_8DurationQzSgtYaKFTq";
pub const INSTANT_COMPARABLE: &str = "_$ss15InstantProtocolPSLTb";
pub const INSTANT_HASHABLE: &str = "_$ss15InstantProtocolPSHTb";
pub const INSTANT_DURATION: &str = "_$s8Durations15InstantProtocolPTl";
pub const INSTANT_DURATION_CONFORMS: &str = "_$ss15InstantProtocolP8DurationAB_s0cB0Tn";
pub const INSTANT_ADVANCED: &str = "_$ss15InstantProtocolP8advanced2byx8DurationQz_tFTq";
pub const INSTANT_DURATION_TO: &str = "_$ss15InstantProtocolP8duration2to8DurationQzx_tFTq";
pub const ACTOR_EXECUTOR: &str = "_$sScA15unownedExecutorScevgTq";
pub const GLOBAL_ACTOR_TYPE: &str = "_$s9ActorTypes06GlobalA0PTl";
pub const GLOBAL_ACTOR_CONFORMS: &str = "_$ss11GlobalActorP0B4TypeAB_ScATn";
pub const GLOBAL_ACTOR_SHARED: &str = "_$ss11GlobalActorP6shared0B4TypeQzvgZTq";

static PROTOCOLS: &[Protocol] = &[
    Protocol {
        name: "AsyncIteratorProtocol",
        stem: "ScI",
        key: "ScI",
        class_bound: false,
        associated: &["Element", "Failure"],
        requirements: &[
            (ITERATOR_ELEMENT, TYPE, -1),
            (ITERATOR_FAILURE, TYPE, -1),
            (ITERATOR_FAILURE_ERROR, CONFORMS, -1),
            (ITERATOR_NEXT, ASYNC, 2),
            (ITERATOR_NEXT_ISOLATED, ASYNC, 5),
        ],
    },
    Protocol {
        name: "AsyncSequence",
        stem: "Sci",
        key: "Sci",
        class_bound: false,
        associated: &["AsyncIterator", "Element", "Failure"],
        requirements: &[
            (SEQUENCE_ITERATOR, TYPE, -1),
            (SEQUENCE_ELEMENT, TYPE, -1),
            (SEQUENCE_FAILURE, TYPE, -1),
            (SEQUENCE_ITERATOR_CONFORMS, CONFORMS, -1),
            (SEQUENCE_FAILURE_ERROR, CONFORMS, -1),
            (SEQUENCE_MAKE_ITERATOR, METHOD, 1),
        ],
    },
    Protocol {
        name: "InstantProtocol",
        stem: "s15InstantProtocol",
        key: "s15InstantProtocolP",
        class_bound: false,
        associated: &["Duration"],
        requirements: &[
            (INSTANT_COMPARABLE, BASE, -1),
            (INSTANT_HASHABLE, BASE, -1),
            (INSTANT_DURATION, TYPE, -1),
            (INSTANT_DURATION_CONFORMS, CONFORMS, -1),
            (INSTANT_ADVANCED, METHOD, 2),
            (INSTANT_DURATION_TO, METHOD, 2),
        ],
    },
    Protocol {
        name: "Clock",
        stem: "s5Clock",
        key: "s5ClockP",
        class_bound: false,
        associated: &["Duration", "Instant"],
        requirements: &[
            (CLOCK_DURATION, TYPE, -1),
            (CLOCK_INSTANT, TYPE, -1),
            (CLOCK_INSTANT_CONFORMS, CONFORMS, -1),
            (CLOCK_NOW, GETTER, 1),
            (CLOCK_RESOLUTION, GETTER, 1),
            (CLOCK_SLEEP, ASYNC, 3),
        ],
    },
    Protocol { name: "Actor", stem: "ScA", key: "ScA", class_bound: true, associated: &[], requirements: &[(ACTOR_EXECUTOR, GETTER, 1)] },
    Protocol {
        name: "GlobalActor",
        stem: "s11GlobalActor",
        key: "s11GlobalActorP",
        class_bound: false,
        associated: &["ActorType"],
        requirements: &[(GLOBAL_ACTOR_TYPE, TYPE, -1), (GLOBAL_ACTOR_CONFORMS, CONFORMS, -1), (GLOBAL_ACTOR_SHARED, STATIC_GETTER, 1)],
    },
];

fn table() -> &'static Table {
    static T: OnceLock<Table> = OnceLock::new();
    T.get_or_init(|| {
        let t = Table::new(PROTOCOLS, default_for);
        let error = known_protocol("s5ErrorP");
        t.set_target(ITERATOR_FAILURE_ERROR, error);
        t.set_target(SEQUENCE_FAILURE_ERROR, error);
        t.set_target(SEQUENCE_ITERATOR_CONFORMS, t.protocol("AsyncIteratorProtocol"));
        t.set_target(INSTANT_DURATION_CONFORMS, duration_protocol());
        t.set_target(CLOCK_INSTANT_CONFORMS, t.protocol("InstantProtocol"));
        t.set_target(GLOBAL_ACTOR_CONFORMS, t.protocol("Actor"));
        t
    })
}

/// `DurationProtocol`, which `Duration` conforms to.
fn duration_protocol() -> u64 {
    if let Some(p) = metadata::lookup_known_protocol("s16DurationProtocolP") {
        return p as u64;
    }
    let p = metadata::alloc_protocol_descriptor("DurationProtocol", 0);
    metadata::register_known_protocol("s16DurationProtocolP", p);
    p as u64
}

/// What a conformance that leaves the requirement out gets. Apps built before iterators had a
/// `Failure` leave that out, and all but the newest leave out one of the two `next`s.
fn default_for(requirement: &str) -> usize {
    match requirement {
        ITERATOR_FAILURE | SEQUENCE_FAILURE => error_existential() as usize,
        ITERATOR_FAILURE_ERROR | SEQUENCE_FAILURE_ERROR => conforms(error_existential(), known_protocol("s5ErrorP")) as usize,
        ITERATOR_NEXT => function_pointer(crate::swift_entry_addr!(obuntu_aot_next_default)),
        ITERATOR_NEXT_ISOLATED => function_pointer(crate::swift_entry_addr!(obuntu_aot_next_isolated_default)),
        _ => 0,
    }
}

pub fn protocol(name: &str) -> u64 {
    if name == "DurationProtocol" { duration_protocol() } else { table().protocol(name) }
}
pub fn slot(sym: &str) -> usize {
    table().slot(sym)
}
pub fn witness(wt: u64, sym: &str) -> u64 {
    table().witness(wt, sym)
}
pub fn associated(ty: u64, wt: u64, sym: &str) -> u64 {
    table().associated(ty, wt, sym)
}
pub fn associated_conformance(ty: u64, wt: u64, of: u64, sym: &str) -> u64 {
    table().associated_conformance(ty, wt, of, sym)
}

// ---------------------------------------------------------------- the two ways to iterate

/// Calls `next()` of the iterator at `it`: the element goes to `result` as an optional, or
/// `after` gets the error (+1).
pub fn next(ty: u64, wt: u64, it: u64, result: u64, caller: u64, after: impl FnOnce(u64) + 'static) {
    call_async(witness(wt, ITERATOR_NEXT), caller, it, &[result, ty, wt], Box::new(move |r| after(r.error)));
}

/// Finishes a function that throws its failure of type `failure` by address.
fn finish_typed(ctx: u64, error: u64, failure: u64, error_to: u64) {
    if error == 0 {
        return finish(ctx, &[], 0);
    }
    if failure == known_type("s5NeverO") {
        fatal("an async sequence that cannot fail failed");
    }
    super::task::store_failure(failure, error_to, error);
    release(error);
    finish(ctx, &[], 1);
}

/// `next(isolation:)` by way of `next()`: self = &iterator, arg0 = result, arg1-2 = isolation.
fn next_isolated(f: &mut SwiftFrame, ty: u64, wt: u64, error_to: u64) {
    let ctx = f.async_ctx;
    next(ty, wt, f.self_, f.arg(0), ctx, move |error| finish_typed(ctx, error, associated(ty, wt, ITERATOR_FAILURE), error_to));
}
// As a requirement's default: arg3 = &error, arg4 = Self, arg5 = Self: AsyncIteratorProtocol
extern "C" fn body_next_isolated_default(f: &mut SwiftFrame) {
    next_isolated(f, f.arg(4), f.arg(5), f.arg(3));
}
crate::swift_entry!(obuntu_aot_next_isolated_default, body_next_isolated_default);
// As the protocol extension's method: arg3 = Self, arg4 = conformance, arg5 = &error
extern "C" fn body_next_isolated_method(f: &mut SwiftFrame) {
    next_isolated(f, f.arg(3), f.arg(4), f.arg(5));
}
crate::swift_entry!(obuntu_aot_next_isolated_method, body_next_isolated_method);

// `next()` by way of `next(isolation:)`: self = &iterator, arg0 = result, arg1 = Self, arg2 = conformance
extern "C" fn body_next_default(f: &mut SwiftFrame) {
    let (ctx, ty, wt) = (f.async_ctx, f.arg(1), f.arg(2));
    let failure = associated(ty, wt, ITERATOR_FAILURE);
    let error_at = task_alloc(size_of(failure));
    call_async(witness(wt, ITERATOR_NEXT_ISOLATED), ctx, f.self_, &[f.arg(0), 0, 0, error_at, ty, wt], Box::new(move |r| {
        let error = match r.error {
            0 => 0,
            _ if failure == error_existential() => rd64(error_at),
            _ => {
                let e = super::box_error(failure, error_at);
                destroy(failure, error_at);
                e
            }
        };
        task_dealloc(error_at);
        finish(ctx, &[], error);
    }));
}
crate::swift_entry!(obuntu_aot_next_default, body_next_default);

// ---------------------------------------------------------------- async dispatch thunks

/// The thunk of an async requirement calls its witness with the same arguments and finishes
/// with whatever that does.
fn dispatch(f: &mut SwiftFrame, requirement: &str, table_at: usize) {
    let ctx = f.async_ctx;
    let args: Vec<u64> = (0..=table_at).map(|i| f.arg(i)).collect();
    call_async(witness(f.arg(table_at), requirement), ctx, f.self_, &args, Box::new(move |r| finish(ctx, &r.ints, r.error)));
}
extern "C" fn body_dispatch_next(f: &mut SwiftFrame) {
    dispatch(f, ITERATOR_NEXT, 2);
}
crate::swift_entry!(obuntu_aot_dispatch_next, body_dispatch_next);
extern "C" fn body_dispatch_next_isolated(f: &mut SwiftFrame) {
    dispatch(f, ITERATOR_NEXT_ISOLATED, 5);
}
crate::swift_entry!(obuntu_aot_dispatch_next_isolated, body_dispatch_next_isolated);
extern "C" fn body_dispatch_sleep(f: &mut SwiftFrame) {
    dispatch(f, CLOCK_SLEEP, 3);
}
crate::swift_entry!(obuntu_aot_dispatch_sleep, body_dispatch_sleep);

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    table().register_symbols(syms);
    super::async_symbol(syms, "_$sScI4next7ElementQzSgyYaKFTj", crate::swift_entry_addr!(obuntu_aot_dispatch_next));
    super::async_symbol(syms, "_$sScI4next9isolation7ElementQzSgScA_pSgYi_tYa7FailureQzYKFTj", crate::swift_entry_addr!(obuntu_aot_dispatch_next_isolated));
    super::async_symbol(syms, "_$ss5ClockP5sleep5until9tolerancey7InstantQz_8DurationQzSgtYaKFTj", crate::swift_entry_addr!(obuntu_aot_dispatch_sleep));
    super::async_symbol(syms, "_$sScIsE4next9isolation7ElementQzSgScA_pSgYi_tYa7FailureQzYKF", crate::swift_entry_addr!(obuntu_aot_next_isolated_method));
}
