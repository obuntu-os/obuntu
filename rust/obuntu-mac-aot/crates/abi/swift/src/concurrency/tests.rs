//! Async code as the compiler makes it, stood in for by runtime closures: they get their
//! context and arguments in the same registers and finish the same way.

use super::abi::*;
use super::protocols::*;
use super::*;
use crate::combine::types::swift_closure;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const ENQUEUE: u64 = 1 << 12;
const COPY_LOCALS: u64 = 1 << 10;

fn int() -> u64 {
    known_type("Si")
}
fn setup() -> &'static HashMap<&'static str, usize> {
    static S: OnceLock<HashMap<&'static str, usize>> = OnceLock::new();
    S.get_or_init(|| {
        let mut s = HashMap::new();
        crate::register_symbols(&mut s);
        s
    })
}
fn symbol(name: &str) -> u64 {
    *setup().get(name).unwrap_or_else(|| panic!("no {name}")) as u64
}

/// An async closure: its function pointer and context.
fn async_closure(body: impl Fn(&mut SwiftFrame) + Send + Sync + 'static) -> (u64, u64) {
    let (code, ctx) = swift_closure(body);
    (function_pointer(code as usize) as u64, ctx)
}
/// Starts a task that ends with an `Int`; `body` gets its context and where the result goes.
fn start(flags: u64, body: impl Fn(u64, u64) + Send + Sync + 'static) -> u64 {
    setup();
    let (f, ctx) = async_closure(move |f| body(f.async_ctx, f.arg(0)));
    let created = task::task_create(ENQUEUE | flags, 0, int(), f, ctx);
    unsafe { *(&created as *const _ as *const u64) }
}
/// Blocks this thread until `task` has ended.
fn join(task: u64) -> Result<u64, u64> {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !task::has_ended(task) {
        assert!(Instant::now() < deadline, "the task never ended");
        std::thread::sleep(Duration::from_millis(1));
    }
    task::outcome(task).map(rd64)
}
/// Calls the library's async function `name` from the task whose context is `ctx`.
fn library(name: &str, ctx: u64, self_: u64, args: &[u64], after: impl FnOnce(Outcome) + 'static) {
    call_async(symbol(&format!("{name}Tu")), ctx, self_, args, Box::new(after));
}
fn return_int(ctx: u64, to: u64, v: u64) {
    wr64(to, v);
    finish(ctx, &[], 0);
}

#[test]
fn tasks_wait_for_each_other() {
    let inner = start(0, |ctx, to| {
        library("_$sScTss5NeverORszABRs_rlE5sleep11nanosecondsys6UInt64V_tYaKFZ", ctx, 0, &[20_000_000], move |r| {
            assert_eq!(r.error, 0);
            return_int(ctx, to, 21);
        });
    });
    let outer = start(0, move |ctx, to| {
        library("_$sScTss5NeverORs_rlE5valuexvg", ctx, 0, &[to, inner, int()], move |_| return_int(ctx, to, rd64(to) * 2));
    });
    assert_eq!(join(outer), Ok(42));
    release(inner);
    release(outer);
}

#[test]
fn a_long_chain_of_calls_does_not_use_up_the_stack() {
    fn step(ctx: u64, to: u64, left: u64) {
        if left == 0 {
            return return_int(ctx, to, 7);
        }
        let (f, closure) = async_closure(|f| finish(f.async_ctx, &[], 0));
        call_async(f, ctx, closure, &[], Box::new(move |_| {
            release(closure);
            step(ctx, to, left - 1);
        }));
    }
    assert_eq!(join(start(0, |ctx, to| step(ctx, to, 200_000))), Ok(7));
}

#[test]
fn cancelling_ends_a_sleep_with_an_error() {
    let begun = Instant::now();
    let t = start(0, |ctx, _| {
        library("_$sScTss5NeverORszABRs_rlE5sleep11nanosecondsys6UInt64V_tYaKFZ", ctx, 0, &[60_000_000_000], move |r| finish(ctx, &[], r.error));
    });
    std::thread::sleep(Duration::from_millis(30));
    task::cancel(t);
    let error = join(t).unwrap_err();
    assert_eq!(rd64(error + 16), cancellation_type());
    assert!(begun.elapsed() < Duration::from_secs(10));
}

#[test]
fn a_group_gives_results_as_they_come_and_waits_for_the_rest() {
    static RAN: AtomicUsize = AtomicUsize::new(0);
    let t = start(0, |ctx, to| {
        let (body, body_ctx) = async_closure(|f| {
            let (ctx, to, group) = (f.async_ctx, f.arg(0), f.arg(1));
            for v in [1u64, 2, 3, 4] {
                assert!(group::add_pending(rd64(group), false));
                let options = [1u64, 0, rd64(group)];
                let (f, c) = async_closure(move |f| {
                    RAN.fetch_add(1, Ordering::SeqCst);
                    return_int(f.async_ctx, f.arg(0), v);
                });
                let made = task::task_create(ENQUEUE | 1 << 8, options.as_ptr() as u64, int(), f, c);
                release(unsafe { *(&made as *const _ as *const u64) });
            }
            // Takes three of the four.
            fn take(ctx: u64, to: u64, group: u64, left: u32, sum: u64) {
                if left == 0 {
                    return return_int(ctx, to, sum);
                }
                let slot = task_alloc(16);
                library("_$sScG4next9isolationxSgScA_pSgYi_tYaF", ctx, group, &[slot, 0, 0, 0], move |_| {
                    assert!(!is_nil(int(), slot));
                    let v = rd64(slot);
                    task_dealloc(slot);
                    take(ctx, to, group, left - 1, sum + v);
                });
            }
            take(ctx, to, group, 3, 0);
        });
        let name = "_$ss13withTaskGroup2of9returning9isolation4bodyq_xm_q_mScA_pSgYiq_ScGyxGzYaXEtYas8SendableRzr0_lF";
        library(name, ctx, 0, &[to, int(), int(), 0, 0, body, body_ctx, int(), int()], move |r| finish(ctx, &[], r.error));
    });
    let sum = join(t).unwrap();
    assert!((6..=9).contains(&sum), "{sum}");
    assert_eq!(RAN.load(Ordering::SeqCst), 4);
}

#[test]
fn async_let_hands_over_its_result_once() {
    let t = start(0, |ctx, to| {
        let handle = alloc(640, 15);
        let buffer = alloc(8, 7);
        let (f, c) = async_closure(|f| return_int(f.async_ctx, f.arg(0), 30));
        async_let::begin(handle, 0, int(), f, c, buffer);
        let (resume, resume_ctx) = swift_closure(move |f| {
            // Resumed with our own context, not the callee's.
            assert_eq!(f.async_ctx, ctx);
            let sum = rd64(buffer) + 12;
            let (f, c) = swift_closure(move |_| return_int(ctx, to, sum));
            go("_swift_asyncLet_finish", ctx, handle, buffer, trampoline(f, c));
        });
        go("_swift_asyncLet_get", ctx, handle, buffer, trampoline(resume, resume_ctx));
    });
    fn go(name: &str, ctx: u64, handle: u64, buffer: u64, resume: u64) {
        let ints = [handle, buffer, resume, 0, 0, 0];
        then(crate::swiftcc::SwiftCall { func: symbol(name), async_ctx: ctx, ints, ..Default::default() });
    }
    assert_eq!(join(t), Ok(42));
}
/// The runtime resumes plain functions, not closures: this remembers which closure to run.
fn trampoline(f: u64, closure: u64) -> u64 {
    PENDING.lock().unwrap().push((super::executor::current_task(), f, closure));
    crate::swift_entry_addr!(obuntu_aot_test_trampoline) as u64
}
static PENDING: Mutex<Vec<(u64, u64, u64)>> = Mutex::new(Vec::new());
extern "C" fn body_trampoline(f: &mut SwiftFrame) {
    let me = super::executor::current_task();
    let mut p = PENDING.lock().unwrap();
    let at = p.iter().position(|e| e.0 == me).unwrap();
    let (_, func, closure) = p.remove(at);
    drop(p);
    then(crate::swiftcc::SwiftCall { func, self_: closure, async_ctx: f.async_ctx, ..Default::default() });
}
crate::swift_entry!(obuntu_aot_test_trampoline, body_trampoline);

#[test]
fn a_checked_continuation_is_resumed_from_another_thread() {
    let t = start(0, |ctx, to| {
        let (body, body_ctx) = swift_closure(|f| {
            let c = retain(rd64(f.arg(0)));
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(10));
                let md = gtype::instantiate(continuation_descriptor(true), &[int(), error_existential()]);
                let (mut value, holder) = (99u64, c);
                call(symbol("_$sScC6resume9returningyxn_tF"), &holder as *const u64 as u64, 0, &[&mut value as *mut u64 as u64, md]);
                release(c);
            });
        });
        let name = crate::stdlib::SwiftString::from_bytes(b"test()");
        let with = "_$ss31withCheckedThrowingContinuation9isolation8function_xScA_pSgYi_SSyScCyxs5Error_pGXEtYaKlF";
        library(with, ctx, 0, &[to, 0, 0, name.count_and_flags, name.object, body, body_ctx, int()], move |r| finish(ctx, &[], r.error));
    });
    assert_eq!(join(t), Ok(99));
}

#[test]
fn an_actor_runs_one_thing_at_a_time() {
    let md = main_actor().0;
    let actor = alloc_object(md, 16 + 12 * 8);
    executor::default_actor_initialize(actor);
    let (inside, most, total) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    setup();
    let tasks: Vec<u64> = (0..40)
        .map(|_| {
            let (inside, most, total) = (inside.clone(), most.clone(), total.clone());
            start(0, move |ctx, to| {
                let (inside, most, total) = (inside.clone(), most.clone(), total.clone());
                let (f, c) = swift_closure(move |_| {
                    most.fetch_max(inside.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_micros(300));
                    total.fetch_add(1, Ordering::SeqCst);
                    inside.fetch_sub(1, Ordering::SeqCst);
                    // Leaves the actor again before it ends.
                    let (f, c) = swift_closure(move |_| return_int(ctx, to, 1));
                    executor::switch(ctx, trampoline(f, c), Executor::GENERIC);
                });
                let resume = trampoline(f, c);
                executor::switch(ctx, resume, Executor { identity: actor, implementation: 0 });
            })
        })
        .collect();
    tasks.into_iter().for_each(|t| assert_eq!(join(t), Ok(1)));
    assert_eq!((most.load(Ordering::SeqCst), total.load(Ordering::SeqCst)), (1, 40));
}

#[test]
fn task_locals_reach_the_tasks_made_inside() {
    setup();
    let md = symbol_type("_$ss9TaskLocalCMa", int());
    let local = crate::heap::swift_allocObject(md as *const c_void, rd32(md + 0x30) as usize, 15) as u64;
    let default = 5u64;
    call(symbol("_$ss9TaskLocalC12wrappedValueAByxGx_tcfc"), local, 0, &[&default as *const u64 as u64]);
    let read = move || {
        let mut v = 0u64;
        call(symbol("_$ss9TaskLocalC3getxyF"), local, &mut v as *mut u64 as u64, &[]);
        v
    };
    assert_eq!(read(), 5);
    let made = Arc::new(Mutex::new(Vec::new()));
    let keep = made.clone();
    let (operation, ctx) = swift_closure(move |_| {
        assert_eq!(read(), 8);
        keep.lock().unwrap().push(start(COPY_LOCALS, move |ctx, to| return_int(ctx, to, read())));
    });
    let value = 8u64;
    let with = symbol("_$ss9TaskLocalC9withValue_9operation4file4lineqd__x_qd__yKXESSSutKlF");
    call(with, local, 0, &[&value as *const u64 as u64, operation, ctx, 0, 0, 0, int()]);
    assert_eq!(read(), 5);
    let t = made.lock().unwrap()[0];
    assert_eq!(join(t), Ok(8));
}
fn symbol_type(accessor: &str, arg: u64) -> u64 {
    let f: extern "C" fn(usize, u64) -> metadata::MetadataResponse = unsafe { std::mem::transmute(symbol(accessor) as usize) };
    f(0, arg).value as u64
}

/// Sums the sequence of type `ty` at `p` with its own iterator; negative elements end it early.
fn sum(ty: u64, p: u64, ctx: u64, to: u64) {
    let wt = conforms(ty, protocol("AsyncSequence"));
    assert_ne!(wt, 0, "{} is not an async sequence", type_name(ty));
    let iterator = associated(ty, wt, SEQUENCE_ITERATOR);
    let table = associated_conformance(ty, wt, iterator, SEQUENCE_ITERATOR_CONFORMS);
    let it = alloc(size_of(iterator), 15);
    call(symbol("_$sSci17makeAsyncIterator0bC0QzyFTj"), p, it, &[ty, wt]);
    fn step(iterator: u64, table: u64, it: u64, ctx: u64, to: u64, sum: u64) {
        let slot = task_alloc(16);
        library("_$sScI4next7ElementQzSgyYaKFTj", ctx, it, &[slot, iterator, table], move |r| {
            assert_eq!(r.error, 0);
            let (end, v) = (is_nil(int(), slot), rd64(slot));
            task_dealloc(slot);
            if end {
                destroy(iterator, it);
                return return_int(ctx, to, sum);
            }
            step(iterator, table, it, ctx, to, sum + v);
        });
    }
    step(iterator, table, it, ctx, to, 0);
}
fn new_stream(limit: Option<(u32, u64)>) -> (u64, u64, u64, u64) {
    let (stream, continuation) = (alloc(8, 7), alloc(8, 7));
    let policy_type = symbol_type("_$sScS12ContinuationV15BufferingPolicyOMa", int());
    let policy = alloc(size_of(policy_type), 7);
    let (case, n) = limit.unwrap_or((2, 0));
    wr64(policy, n);
    enum_inject(policy_type, policy, case);
    let make = "_$sScS10makeStream2of15bufferingPolicyScSyxG6stream_ScS12ContinuationVyx_G12continuationtxm_AG09BufferingE0Oyx__GtFZ";
    call(symbol(make), 0, 0, &[stream, continuation, int(), policy, int()]);
    (stream, continuation, symbol_type("_$sScSMa", int()), symbol_type("_$sScS12ContinuationVMa", int()))
}
/// Yields `v`; returns which case the result was.
fn yield_int(continuation: u64, md: u64, mut v: u64) -> u32 {
    let result = alloc(24, 7);
    call(symbol("_$sScS12ContinuationV5yieldyAB11YieldResultOyx__GxnF"), continuation, result, &[&mut v as *mut u64 as u64, md]);
    enum_case(symbol_type("_$sScS12ContinuationV11YieldResultOMa", int()), result)
}

#[test]
fn a_stream_passes_values_on_as_they_come() {
    setup();
    let (stream, continuation, ty, continuation_type) = new_stream(None);
    let t = start(0, move |ctx, to| sum(ty, stream, ctx, to));
    for v in 1..=10 {
        if v == 5 {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(yield_int(continuation, continuation_type, v), 0);
    }
    call(symbol("_$sScS12ContinuationV6finishyyF"), continuation, 0, &[continuation_type]);
    assert_eq!(join(t), Ok(55));
    assert_eq!(yield_int(continuation, continuation_type, 1), 2);
}

#[test]
fn a_full_stream_drops_values_by_its_policy() {
    setup();
    for (case, kept) in [(0u32, 1 + 2), (1, 4 + 5)] {
        let (stream, continuation, ty, continuation_type) = new_stream(Some((case, 2)));
        let results: Vec<u32> = (1..=5).map(|v| yield_int(continuation, continuation_type, v)).collect();
        assert_eq!(results, [0, 0, 1, 1, 1]);
        call(symbol("_$sScS12ContinuationV6finishyyF"), continuation, 0, &[continuation_type]);
        assert_eq!(join(start(0, move |ctx, to| sum(ty, stream, ctx, to))), Ok(kept));
    }
}

#[test]
fn mapped_and_filtered_streams_are_sequences_too() {
    setup();
    let (stream, continuation, ty, continuation_type) = new_stream(None);
    for v in 1..=6 {
        yield_int(continuation, continuation_type, v);
    }
    call(symbol("_$sScS12ContinuationV6finishyyF"), continuation, 0, &[continuation_type]);
    let wt = conforms(ty, protocol("AsyncSequence"));
    // Even ones, times ten.
    let (even, even_ctx) = async_closure(|f| finish(f.async_ctx, &[(rd64(f.arg(0)) % 2 == 0) as u64], 0));
    let filtered = alloc(64, 15);
    call(symbol("_$ss19AsyncFilterSequenceV_10isIncludedAByxGx_Sb7ElementQzYactcfC"), 0, filtered, &[stream, even, even_ctx, ty, wt]);
    let filtered_type = symbol_type_with("_$ss19AsyncFilterSequenceVMa", &[ty, wt]);
    let (ten, ten_ctx) = async_closure(|f| return_int(f.async_ctx, f.arg(0), rd64(f.arg(1)) * 10));
    let mapped = alloc(96, 15);
    let table = conforms(filtered_type, protocol("AsyncSequence"));
    call(symbol("_$sScisE3mapys16AsyncMapSequenceVyxqd__Gqd__7ElementQzYaclF"), filtered, mapped, &[ten, ten_ctx, filtered_type, int(), table]);
    let mapped_type = symbol_type_with("_$ss16AsyncMapSequenceVMa", &[filtered_type, int(), table]);
    assert_eq!(join(start(0, move |ctx, to| sum(mapped_type, mapped, ctx, to))), Ok(120));
}
fn symbol_type_with(accessor: &str, args: &[u64]) -> u64 {
    let f: extern "C" fn(usize, u64, u64, u64) -> metadata::MetadataResponse = unsafe { std::mem::transmute(symbol(accessor) as usize) };
    f(0, args[0], args[1], args.get(2).copied().unwrap_or(0)).value as u64
}

#[test]
fn dropping_a_stream_tells_its_producer() {
    setup();
    let (stream, continuation, ty, _) = new_stream(None);
    let reason = Arc::new(AtomicUsize::new(9));
    let seen = reason.clone();
    let termination = symbol_type("_$sScS12ContinuationV11TerminationOMa", int());
    let (f, c) = swift_closure(move |f| seen.store(enum_case(termination, f.arg(0)) as usize, Ordering::SeqCst));
    call(symbol("_$sScS12ContinuationV13onTerminationyAB0C0Oyx__GYbcSgvs"), continuation, 0, &[f, c, 0]);
    destroy(ty, stream);
    assert_eq!(reason.load(Ordering::SeqCst), 1);
}

#[test]
fn direct_make_async_iterator_reads_self_and_retains() {
    setup();
    let (stream, continuation, ty, _) = new_stream(None);
    let it_ty = symbol_type("_$sScS8IteratorVMa", int());
    let it = alloc(size_of(it_ty).max(8), 7);
    // Direct method passes &stream in self_ (r13/x20) and Element metadata in arg0.
    call(symbol("_$sScS17makeAsyncIteratorScS0C0Vyx_GyF"), stream, it, &[int()]);
    assert_eq!(rd64(it), rd64(stream));
    // Releasing the stream must keep the iterator's reference alive.
    destroy(ty, stream);
    let cont_ty = symbol_type("_$sScS12ContinuationVMa", int());
    let val = alloc(8, 7);
    let yield_out = alloc(16, 7);
    wr64(val, 42);
    call(symbol("_$sScS12ContinuationV5yieldyAB11YieldResultOyx__GxnF"), continuation, yield_out, &[val, cont_ty]);
    call(symbol("_$sScS12ContinuationV6finishyyF"), continuation, 0, &[]);
    destroy(cont_ty, continuation);
    destroy(it_ty, it);
}

#[test]
fn the_librarys_types_are_found_by_name() {
    setup();
    for name in ["ScCySis5Error_pG", "SccySis5Error_pG", "ScTySis5NeverOG", "ScSySiG", "ScsySis5Error_pG", "ScS12ContinuationVySi_G", "ScS8IteratorVySi_G", "ScGySiG", "s9TaskLocalCySiG", "ScP", "ScM", "s15ContinuousClockV7InstantV"] {
        let md = crate::type_names::resolve_type_name(name.as_ptr(), name.len(), 0, std::ptr::null());
        assert!(md.is_some(), "{name} was not found");
    }
}
