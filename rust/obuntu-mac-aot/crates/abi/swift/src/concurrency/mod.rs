//! Swift's concurrency library (`libswift_Concurrency`): tasks, executors and actors,
//! continuations, `async let`, task groups, task locals, clocks and async sequences.
//!
//! Compiled code uses this in two ways: through runtime functions whose arguments and
//! structures are fixed (`Task.h` and `Concurrency.h` of the Swift project), and through the
//! library's types, whose layout is private to it. The first follow Swift's to the letter,
//! the second are ours.

pub(crate) mod abi;
mod async_let;
mod clock;
mod continuation;
mod executor;
mod group;
mod locals;
pub(crate) mod protocols;
mod sequences;
pub(crate) mod stream;
pub(crate) mod task;
#[cfg(test)]
mod tests;

pub use crate::objects::*;
pub use abi::{call_async, function_pointer, task_alloc};
pub use executor::Executor;
pub use task::{on_cancel, park, remove_cancellation_handler, spawn, Parked};

use crate::combine::core::error_existential;
use crate::rt::*;
use crate::swiftcc::SwiftFrame;
use crate::{conformance, gtype, metadata};
use abi::*;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::OnceLock;

/// Registers an async function: its code, and the function pointer callers start from.
pub fn async_symbol(syms: &mut HashMap<&'static str, usize>, name: &'static str, code: usize) {
    syms.insert(name, code);
    syms.insert(format!("{name}Tu").leak(), function_pointer(code));
}

/// Runs `body` as a task of its own; it gets the context to finish.
#[cfg(test)]
pub fn spawn_host(body: impl Fn(u64) + Send + Sync + 'static) {
    let (code, ctx) = crate::combine::types::swift_closure(move |f| body(f.async_ctx));
    spawn(crate::combine::core::Closure::owned(function_pointer(code as usize) as u64, ctx), Executor::default());
}
/// Finishes an async function of another library whose context is `ctx`.
pub fn finish_with(ctx: u64, results: &[u64]) {
    finish(ctx, results, 0);
}
/// The same for one that throws `error` (+1) unless it is 0.
pub fn finish_with_error(ctx: u64, results: &[u64], error: u64) {
    finish(ctx, results, error);
}

/// An `any Error` (+1) holding a copy of the error of type `ty` at `p`.
pub fn box_error(ty: u64, p: u64) -> u64 {
    let table = conforms(ty, known_protocol("s5ErrorP"));
    if table == 0 {
        fatal(&format!("{} is not an error", type_name(ty)));
    }
    crate::stdlib::swift_allocError(ty as *const c_void, table as *const c_void, p as *mut c_void, false).object as u64
}

/// The integer of a standard type `ty` at `p`.
pub(crate) fn integer_value(p: u64, ty: u64) -> Option<i128> {
    let is = |keys: &[&str]| keys.iter().any(|k| known_type(k) == ty);
    Some(match () {
        _ if is(&["Si", "s5Int64V"]) => rd64(p) as i64 as i128,
        _ if is(&["Su", "s6UInt64V"]) => rd64(p) as i128,
        _ if is(&["s5Int32V"]) => rd32(p) as i32 as i128,
        _ if is(&["s6UInt32V"]) => rd32(p) as i128,
        _ if is(&["s5Int16V"]) => rd32(p & !3).unbounded_shr((p & 2) as u32 * 8) as i16 as i128,
        _ if is(&["s6UInt16V"]) => rd32(p & !3).unbounded_shr((p & 2) as u32 * 8) as u16 as i128,
        _ if is(&["s4Int8V"]) => rd8(p) as i8 as i128,
        _ if is(&["s5UInt8V"]) => rd8(p) as i128,
        _ => return None,
    })
}

// ---------------------------------------------------------------- Task

fn task_descriptor() -> u64 {
    fn instantiate(d: *const c_void, key: &[usize]) -> *const c_void {
        crate::tuple_meta::host_struct_metadata(d, key, &[crate::combine::types::l_object() as usize])
    }
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| {
        let d = gtype::struct_descriptor(gtype::module_descriptor("Swift"), "Task", 2, &[(1, known_protocol("s5ErrorP"))], 0, instantiate);
        metadata::register_host_generic_name("ScT", d as *const c_void);
        d
    })
}
// `Task` is one reference; its methods get it as an argument. value: arg0 = result, arg1 = task
extern "C" fn body_value(f: &mut SwiftFrame) {
    let (ctx, result, t) = (f.async_ctx, f.arg(0), f.arg(1));
    task::wait_for(t, move |r| finish(ctx, &[], task::copy_result(t, r, result)));
}
crate::swift_entry!(obuntu_aot_task_value, body_value);
// result: arg0 = &Result, arg1 = task, arg2 = Success, arg3 = Failure
extern "C" fn body_result(f: &mut SwiftFrame) {
    let (ctx, to, t) = (f.async_ctx, f.arg(0), f.arg(1));
    let md = result_of(f.arg(2), f.arg(3));
    task::wait_for(t, move |r| {
        group::store_result(md, to, t, r);
        finish(ctx, &[], 0);
    });
}
crate::swift_entry!(obuntu_aot_task_result, body_result);
extern "C" fn body_cancel(f: &mut SwiftFrame) {
    task::cancel(f.arg(0));
}
crate::swift_entry!(obuntu_aot_task_cancel, body_cancel);
extern "C" fn body_task_eq(f: &mut SwiftFrame) {
    f.ret1((f.arg(0) == f.arg(1)) as u64);
}
crate::swift_entry!(obuntu_aot_task_eq, body_task_eq);
// hash(into:): arg0 = &hasher, arg1 = task
extern "C" fn body_task_hash(f: &mut SwiftFrame) {
    crate::hasher::SwiftHasher::at(f.arg(0)).u64(f.arg(1));
}
crate::swift_entry!(obuntu_aot_task_hash, body_task_hash);
// escalatePriority(to:): arg0 = &priority, arg1 = task
extern "C" fn body_escalate(f: &mut SwiftFrame) {
    task::escalate(f.arg(1), rd8(f.arg(0)));
}
crate::swift_entry!(obuntu_aot_task_escalate, body_escalate);
// Task.isCancelled
extern "C" fn body_is_cancelled(f: &mut SwiftFrame) {
    f.ret1(task::is_cancelled(executor::current_task()) as u64);
}
crate::swift_entry!(obuntu_aot_task_is_cancelled, body_is_cancelled);
// Task.checkCancellation()
extern "C" fn body_check_cancellation(f: &mut SwiftFrame) {
    if task::is_cancelled(executor::current_task()) {
        f.error = cancellation_error();
    }
}
crate::swift_entry!(obuntu_aot_task_check, body_check_cancellation);
// Task.yield()
extern "C" fn body_yield(f: &mut SwiftFrame) {
    let ctx = f.async_ctx;
    task::park(move || finish(ctx, &[], 0)).wake();
}
crate::swift_entry!(obuntu_aot_task_yield, body_yield);

/// `withTaskCancellationHandler(operation:onCancel:isolation:)`: arg0 = result, arg1-2 = the
/// operation, arg3-4 = the handler.
extern "C" fn body_with_handler(f: &mut SwiftFrame) {
    let ctx = f.async_ctx;
    let record = task::add_cancellation_handler(f.arg(3), f.arg(4));
    call_async(f.arg(1), ctx, f.arg(2), &[f.arg(0)], Box::new(move |r| {
        task::remove_cancellation_handler(record);
        finish(ctx, &[], r.error);
    }));
}
crate::swift_entry!(obuntu_aot_with_handler, body_with_handler);

// ---------------------------------------------------------------- small types

/// A struct or class of the library without generic arguments.
fn plain(name: &str, key: &'static str, size: usize) -> u64 {
    let d = gtype::plain_descriptor(gtype::module_descriptor("Swift"), name, false);
    let vwt = metadata::make_pod_vwt(size, 1);
    let md = metadata::alloc_type_metadata_with_vwt(vwt, metadata::KIND_STRUCT, d as *const c_void, 0, 0);
    metadata::register_mangled_type(key, md);
    md as u64
}
fn priority_type() -> u64 {
    static T: OnceLock<u64> = OnceLock::new();
    *T.get_or_init(|| plain("TaskPriority", "ScP", 1))
}
extern "C" fn priority_accessor(_request: usize) -> metadata::MetadataResponse {
    metadata::MetadataResponse { value: priority_type() as *const c_void, state: 0 }
}
macro_rules! priorities {
    ($($name:literal, $value:literal, $entry:ident, $body:ident;)*) => {
        $(
            extern "C" fn $body(f: &mut SwiftFrame) {
                wr8(f.indirect, $value);
            }
            crate::swift_entry!($entry, $body);
        )*
        fn priority_symbols() -> Vec<(&'static str, usize)> {
            vec![$((concat!("_$sScP", $name, "ScPvgZ"), crate::swift_entry_addr!($entry))),*]
        }
    };
}
priorities! {
    "10background", 9, obuntu_aot_priority_background, p_background;
    "7utility", 17, obuntu_aot_priority_utility, p_utility;
    "3low", 17, obuntu_aot_priority_low, p_low;
    "7default", 21, obuntu_aot_priority_default, p_default;
    "6medium", 21, obuntu_aot_priority_medium, p_medium;
    "13userInitiated", 25, obuntu_aot_priority_user, p_user;
    "4high", 25, obuntu_aot_priority_high, p_high;
}
extern "C" fn body_current_priority(f: &mut SwiftFrame) {
    wr8(f.indirect, task::current_priority());
}
crate::swift_entry!(obuntu_aot_priority_current, body_current_priority);
extern "C" fn body_priority_make(f: &mut SwiftFrame) {
    wr8(f.indirect, f.arg(0) as u8);
}
crate::swift_entry!(obuntu_aot_priority_make, body_priority_make);
extern "C" fn body_priority_raw(f: &mut SwiftFrame) {
    f.ret1(rd8(f.self_) as u64);
}
crate::swift_entry!(obuntu_aot_priority_raw, body_priority_raw);

fn cancellation_type() -> u64 {
    static T: OnceLock<u64> = OnceLock::new();
    *T.get_or_init(|| {
        let md = plain("CancellationError", "ScE", 0);
        crate::protocols::define_error(descriptor_of(md));
        md
    })
}
extern "C" fn cancellation_accessor(_request: usize) -> metadata::MetadataResponse {
    metadata::MetadataResponse { value: cancellation_type() as *const c_void, state: 0 }
}
/// A `CancellationError` (+1).
pub fn cancellation_error() -> u64 {
    box_error(cancellation_type(), 0)
}
extern "C" fn body_cancellation_init(_: &mut SwiftFrame) {}
crate::swift_entry!(obuntu_aot_cancellation_init, body_cancellation_init);

// ---------------------------------------------------------------- MainActor

fn main_actor() -> (u64, u64) {
    static M: OnceLock<(u64, u64)> = OnceLock::new();
    *M.get_or_init(|| {
        let desc = metadata::alloc_nominal_descriptor(0x50, "MainActor") as *const c_void;
        let md = metadata::swift_allocateGenericClassMetadata(desc, std::ptr::null(), std::ptr::null());
        metadata::register_mangled_type("ScM", md as *const c_void);
        (md as u64, alloc_object(md as u64, 32))
    })
}
extern "C" fn main_actor_accessor(_request: usize) -> metadata::MetadataResponse {
    metadata::MetadataResponse { value: main_actor().0 as *const c_void, state: 0 }
}
// MainActor.shared (+1)
extern "C" fn body_main_actor_shared(f: &mut SwiftFrame) {
    f.ret1(retain(main_actor().1));
}
crate::swift_entry!(obuntu_aot_main_actor_shared, body_main_actor_shared);
// The same as `GlobalActor`'s requirement: by address
extern "C" fn body_main_actor_shared_witness(f: &mut SwiftFrame) {
    wr64(f.indirect, retain(main_actor().1));
}
crate::swift_entry!(obuntu_aot_main_actor_shared_witness, body_main_actor_shared_witness);
extern "C" fn body_main_actor_executor(f: &mut SwiftFrame) {
    let e = Executor::main();
    f.ret2(e.identity, e.implementation);
}
crate::swift_entry!(obuntu_aot_main_actor_executor, body_main_actor_executor);

/// `GlobalActor.assertIsolated(_:file:line:)`: arg0-1 = the message, arg2-4 = the file,
/// arg5 = the line, arg6 = Self, arg7 = Self: GlobalActor
extern "C" fn body_assert_isolated(f: &mut SwiftFrame) {
    let (ty, table) = (f.arg(6), f.arg(7));
    let actor_type = protocols::associated(ty, table, protocols::GLOBAL_ACTOR_TYPE);
    let is_actor = protocols::associated_conformance(ty, table, actor_type, protocols::GLOBAL_ACTOR_CONFORMS);
    let mut shared = 0u64;
    call(protocols::witness(table, protocols::GLOBAL_ACTOR_SHARED), ty, &mut shared as *mut u64 as u64, &[ty, table]);
    let e = call(protocols::witness(is_actor, protocols::ACTOR_EXECUTOR), shared, 0, &[actor_type, is_actor]);
    let here = executor::is_current_executor(e.ints[0], e.ints[1]);
    release(shared);
    if !here {
        let m = call(f.arg(0), f.arg(1), 0, &[]);
        let message = crate::stdlib::SwiftString { count_and_flags: m.ints[0], object: m.ints[1] }.to_utf8_string();
        fatal(&format!("Incorrect actor executor assumption; Expected '{}' executor. {message}", type_name(ty)));
    }
}
crate::swift_entry!(obuntu_aot_assert_isolated, body_assert_isolated);

// ---------------------------------------------------------------- group types

/// A group's iterator holds the group and whether it has ended.
fn group_descriptors(throwing: bool) -> (u64, u64) {
    fn group(d: *const c_void, key: &[usize]) -> *const c_void {
        crate::tuple_meta::host_struct_metadata(d, key, &[known_type("Sv") as usize])
    }
    fn iterator(d: *const c_void, key: &[usize]) -> *const c_void {
        crate::tuple_meta::host_struct_metadata(d, key, &[known_type("Sv") as usize, known_type("Sb") as usize])
    }
    static D: [OnceLock<(u64, u64)>; 2] = [const { OnceLock::new() }; 2];
    *D[throwing as usize].get_or_init(|| {
        let (name, key) = if throwing { ("ThrowingTaskGroup", "Scg") } else { ("TaskGroup", "ScG") };
        let requirements = [(1, known_protocol("s5ErrorP"))];
        let requirements: &[(u16, u64)] = if throwing { &requirements } else { &[] };
        let params = 1 + throwing as u16;
        let g = gtype::struct_descriptor(gtype::module_descriptor("Swift"), name, params, requirements, 0, group);
        metadata::register_host_generic_name(key, g as *const c_void);
        let i = gtype::struct_descriptor(g, "Iterator", params, requirements, 0, iterator);
        metadata::register_host_generic_name(&format!("{key}8IteratorV"), i as *const c_void);
        (g, i)
    })
}
macro_rules! group_accessors {
    ($($name:ident, $throwing:literal, $which:tt;)*) => {$(
        extern "C" fn $name(_request: usize, a: usize, b: usize, c: usize) -> metadata::MetadataResponse {
            gtype::access(group_descriptors($throwing).$which, [a, b, c])
        }
    )*};
}
group_accessors! {
    ma_group, false, 0;
    ma_group_iterator, false, 1;
    ma_throwing_group, true, 0;
    ma_throwing_group_iterator, true, 1;
}
// init(group:): one word in, the same word out
extern "C" fn body_group_init(f: &mut SwiftFrame) {
    f.ret1(f.arg(0));
}
crate::swift_entry!(obuntu_aot_group_init, body_group_init);
// makeAsyncIterator(): arg0 = the group
extern "C" fn body_group_iterator(f: &mut SwiftFrame) {
    wr64(f.indirect, f.arg(0));
    wr8(f.indirect + 8, 0);
}
crate::swift_entry!(obuntu_aot_group_iterator, body_group_iterator);
extern "C" fn body_group_iterator_witness(f: &mut SwiftFrame) {
    wr64(f.indirect, rd64(f.self_));
    wr8(f.indirect + 8, 0);
}
crate::swift_entry!(obuntu_aot_group_iterator_witness, body_group_iterator_witness);
// next(): self = &iterator, arg0 = result
extern "C" fn body_group_iterator_next(f: &mut SwiftFrame) {
    let ctx = f.async_ctx;
    group::iterator_next(f.self_, f.arg(0), move |error| finish(ctx, &[], error));
}
crate::swift_entry!(obuntu_aot_group_iterator_next, body_group_iterator_next);
fn group_next_pointer() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| function_pointer(crate::swift_entry_addr!(obuntu_aot_group_iterator_next)) as u64)
}
fn register_groups(syms: &mut HashMap<&'static str, usize>) {
    fn throws(ty: u64) -> bool {
        let d = descriptor_of(ty);
        d == group_descriptors(true).0 || d == group_descriptors(true).1
    }
    fn failure(ty: u64) -> u64 {
        if throws(ty) { generic_arg(ty, 1) } else { known_type("s5NeverO") }
    }
    let accessors: [[usize; 2]; 2] = [
        [ma_group as *const () as usize, ma_group_iterator as *const () as usize],
        [ma_throwing_group as *const () as usize, ma_throwing_group_iterator as *const () as usize],
    ];
    for throwing in [false, true] {
        let (key, args) = if throwing { ("Scg", "xq_") } else { ("ScG", "x") };
        let (g, i) = group_descriptors(throwing);
        let is_iterator = stream::define_iterator(i, |ty| stream::iterator_witnesses(generic_arg(ty, 0), failure(ty), group_next_pointer()));
        let is_sequence = conformance::define(g, protocols::protocol("AsyncSequence"), None, |ty| {
            let args: Vec<u64> = (0..1 + throws(ty) as usize).map(|i| generic_arg(ty, i)).collect();
            let iterator = gtype::instantiate(group_descriptors(throws(ty)).1, &args);
            stream::sequence_witnesses(iterator, args[0], failure(ty), crate::swift_entry_addr!(obuntu_aot_group_iterator_witness))
        });
        for (name, v) in [
            ("Ma".to_owned(), accessors[throwing as usize][0]),
            ("Mn".to_owned(), g as usize),
            ("8IteratorVMa".to_owned(), accessors[throwing as usize][1]),
            ("8IteratorVMn".to_owned(), i as usize),
            (format!("y{args}GScisMc"), is_sequence as usize),
            (format!("8IteratorVy{args}_GScIsMc"), is_iterator as usize),
            (format!("5group{key}y{args}GBp_tcfC"), crate::swift_entry_addr!(obuntu_aot_group_init)),
            (format!("17makeAsyncIterator{key}0C0Vy{args}_GyF"), crate::swift_entry_addr!(obuntu_aot_group_iterator)),
        ] {
            syms.insert(format!("_$s{key}{name}").leak(), v);
        }
    }
    let next = crate::swift_entry_addr!(obuntu_aot_group_iterator_next);
    for name in ["_$sScG8IteratorV4nextxSgyYaF", "_$sScG8IteratorV4next9isolationxSgScA_pSgYi_tYaF", "_$sScg8IteratorV4nextxSgyYaKF"] {
        async_symbol(syms, name, next);
    }
}

// ---------------------------------------------------------------- continuations' types

/// `UnsafeContinuation` is the task; `CheckedContinuation` refers to what checks it.
fn continuation_descriptor(checked: bool) -> u64 {
    fn unsafe_one(d: *const c_void, key: &[usize]) -> *const c_void {
        crate::tuple_meta::host_struct_metadata(d, key, &[known_type("Sv") as usize])
    }
    fn checked_one(d: *const c_void, key: &[usize]) -> *const c_void {
        crate::tuple_meta::host_struct_metadata(d, key, &[crate::combine::types::l_object() as usize])
    }
    static D: [OnceLock<u64>; 2] = [const { OnceLock::new() }; 2];
    *D[checked as usize].get_or_init(|| {
        let (name, key) = if checked { ("CheckedContinuation", "ScC") } else { ("UnsafeContinuation", "Scc") };
        let make = if checked { checked_one } else { unsafe_one };
        let d = gtype::struct_descriptor(gtype::module_descriptor("Swift"), name, 2, &[(1, known_protocol("s5ErrorP"))], 0, make);
        metadata::register_host_generic_name(key, d as *const c_void);
        d
    })
}
extern "C" fn checked_accessor(_request: usize, a: usize, b: usize, c: usize) -> metadata::MetadataResponse {
    gtype::access(continuation_descriptor(true), [a, b, c])
}
extern "C" fn unsafe_accessor(_request: usize, a: usize, b: usize, c: usize) -> metadata::MetadataResponse {
    gtype::access(continuation_descriptor(false), [a, b, c])
}
extern "C" fn task_accessor(_request: usize, a: usize, b: usize, c: usize) -> metadata::MetadataResponse {
    gtype::access(task_descriptor(), [a, b, c])
}

/// An async method that was removed from its class: calling it is an error in the app.
extern "C" fn body_deleted_method(_: &mut SwiftFrame) {
    fatal("an async method that no longer exists was called");
}
crate::swift_entry!(obuntu_aot_deleted_async, body_deleted_method);
/// `swift_async_extendedFramePointerFlags`: what marks a frame as async in its saved frame
/// pointer. An absolute symbol: its address is the value.
const EXTENDED_FRAME_FLAGS: usize = 0x1000_0000_0000_0000;

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    // The types first: conformances and accessors name them.
    let _ = (task_descriptor(), continuation_descriptor(true), continuation_descriptor(false), main_actor(), priority_type(), cancellation_type());
    debug_assert_eq!(size_of(error_existential()), 8);
    protocols::register_symbols(syms);
    continuation::register_symbols(syms);
    async_let::register_symbols(syms);
    group::register_symbols(syms);
    locals::register_symbols(syms);
    clock::register_symbols(syms);
    stream::register_symbols(syms);
    sequences::register_symbols(syms);
    register_groups(syms);

    let executor = crate::swift_entry_addr!(obuntu_aot_main_actor_executor) as u64;
    static MAIN_EXECUTOR: OnceLock<u64> = OnceLock::new();
    MAIN_EXECUTOR.get_or_init(|| executor);
    let is_actor = conformance::define(descriptor_of(main_actor().0), protocols::protocol("Actor"), None, |_| {
        vec![(protocols::slot(protocols::ACTOR_EXECUTOR), *MAIN_EXECUTOR.get().unwrap())]
    });
    let is_global = conformance::define(descriptor_of(main_actor().0), protocols::protocol("GlobalActor"), None, |ty| {
        vec![
            (protocols::slot(protocols::GLOBAL_ACTOR_TYPE), ty),
            (protocols::slot(protocols::GLOBAL_ACTOR_CONFORMS), conforms(ty, protocols::protocol("Actor"))),
            (protocols::slot(protocols::GLOBAL_ACTOR_SHARED), crate::swift_entry_addr!(obuntu_aot_main_actor_shared_witness) as u64),
        ]
    });
    let future_wait = crate::swift_entry_addr!(obuntu_aot_task_future_wait);
    syms.extend(priority_symbols());
    syms.extend([
        ("_swift_task_getCurrent", executor::current_task_c as *const () as usize),
        ("_swift_task_alloc", task_alloc as *const () as usize),
        ("_swift_task_dealloc", task_dealloc as *const () as usize),
        ("_swift_task_create", task::task_create as *const () as usize),
        ("_swift_task_create_common", task::task_create_common as *const () as usize),
        ("_swift_task_switch", crate::swift_entry_addr!(obuntu_aot_task_switch)),
        ("_swift_task_future_wait", future_wait),
        ("_swift_task_future_wait_throwing", future_wait),
        ("_swift_task_enqueueGlobal", executor::enqueue_global as *const () as usize),
        ("_swift_task_enqueueMainExecutor", executor::enqueue_main as *const () as usize),
        ("_swift_task_cancel", task::cancel as *const () as usize),
        ("_swift_task_isCancelled", task::is_cancelled as *const () as usize),
        ("_swift_task_isCancelledWithFlags", task::is_cancelled_with_flags as *const () as usize),
        ("_swift_task_addCancellationHandler", task::add_cancellation_handler as *const () as usize),
        ("_swift_task_removeCancellationHandler", task::remove_cancellation_handler as *const () as usize),
        ("_swift_task_getMainExecutor", executor::get_main_executor as *const () as usize),
        ("_swift_task_getCurrentExecutor", executor::get_current_executor as *const () as usize),
        ("_swift_task_isCurrentExecutor", executor::is_current_executor as *const () as usize),
        ("_swift_task_isCurrentExecutorWithFlags", executor::is_current_executor_with_flags as *const () as usize),
        ("_swift_task_reportUnexpectedExecutor", executor::report_unexpected_executor as *const () as usize),
        ("_swift_task_asyncMainDrainQueue", executor::async_main_drain_queue as *const () as usize),
        ("_swift_task_deinitOnExecutor", executor::deinit_on_executor as *const () as usize),
        ("_swift_task_immediate", executor::task_immediate as *const () as usize),
        ("_swift_job_run", executor::job_run as *const () as usize),
        ("_swift_defaultActor_initialize", executor::default_actor_initialize as *const () as usize),
        ("_swift_defaultActor_destroy", executor::default_actor_destroy as *const () as usize),
        ("_swift_defaultActor_deallocate", executor::default_actor_deallocate as *const () as usize),
        ("_swift_defaultActor_enqueue", executor::default_actor_enqueue as *const () as usize),
        ("_swift_deletedAsyncMethodError", crate::swift_entry_addr!(obuntu_aot_deleted_async)),
        ("_swift_deletedAsyncMethodErrorTu", function_pointer(crate::swift_entry_addr!(obuntu_aot_deleted_async))),
        ("_swift_async_extendedFramePointerFlags", EXTENDED_FRAME_FLAGS),
        ("_$sScTMa", task_accessor as *const () as usize),
        ("_$sScTMn", task_descriptor() as usize),
        ("_$sScT6cancelyyF", crate::swift_entry_addr!(obuntu_aot_task_cancel)),
        ("_$sScT16escalatePriority2toyScP_tF", crate::swift_entry_addr!(obuntu_aot_task_escalate)),
        ("_$sScT4hash4intoys6HasherVz_tF", crate::swift_entry_addr!(obuntu_aot_task_hash)),
        ("_$sScT2eeoiySbScTyxq_G_ABtFZ", crate::swift_entry_addr!(obuntu_aot_task_eq)),
        ("_$sScTss5NeverORszABRs_rlE11isCancelledSbvgZ", crate::swift_entry_addr!(obuntu_aot_task_is_cancelled)),
        ("_$sScTss5NeverORszABRs_rlE17checkCancellationyyKFZ", crate::swift_entry_addr!(obuntu_aot_task_check)),
        ("_$sScTss5NeverORszABRs_rlE15currentPriorityScPvgZ", crate::swift_entry_addr!(obuntu_aot_priority_current)),
        ("_$sScCMa", checked_accessor as *const () as usize),
        ("_$sScCMn", continuation_descriptor(true) as usize),
        ("_$sSccMa", unsafe_accessor as *const () as usize),
        ("_$sSccMn", continuation_descriptor(false) as usize),
        ("_$sScEMa", cancellation_accessor as *const () as usize),
        ("_$sScEMn", descriptor_of(cancellation_type()) as usize),
        ("_$sScEN", cancellation_type() as usize),
        ("_$sScEs5ErrorsMc", crate::protocols::define_error(descriptor_of(cancellation_type())) as usize),
        ("_$sS2cEycfC", crate::swift_entry_addr!(obuntu_aot_cancellation_init)),
        ("_$sScPMa", priority_accessor as *const () as usize),
        ("_$sScPMn", descriptor_of(priority_type()) as usize),
        ("_$sScPN", priority_type() as usize),
        ("_$sScP8rawValueScPs5UInt8V_tcfC", crate::swift_entry_addr!(obuntu_aot_priority_make)),
        ("_$sScP8rawValues5UInt8Vvg", crate::swift_entry_addr!(obuntu_aot_priority_raw)),
        ("_$sScMMa", main_actor_accessor as *const () as usize),
        ("_$sScMMn", descriptor_of(main_actor().0) as usize),
        ("_$sScMN", main_actor().0 as usize),
        ("_$sScM6sharedScMvgZ", crate::swift_entry_addr!(obuntu_aot_main_actor_shared)),
        ("_$sScMScAsMc", is_actor as usize),
        ("_$sScMScAsWP", conforms(main_actor().0, protocols::protocol("Actor")) as usize),
        ("_$sScMs11GlobalActorsMc", is_global as usize),
        ("_$ss11GlobalActorPsE14assertIsolated_4file4lineySSyXK_s12StaticStringVSutFZ", crate::swift_entry_addr!(obuntu_aot_assert_isolated)),
    ]);
    let value = crate::swift_entry_addr!(obuntu_aot_task_value);
    for (name, code) in [
        ("_$sScT5valuexvg", value),
        ("_$sScTss5NeverORs_rlE5valuexvg", value),
        ("_$sScT6results6ResultOyxq_Gvg", crate::swift_entry_addr!(obuntu_aot_task_result)),
        ("_$sScTss5NeverORszABRs_rlE5yieldyyYaFZ", crate::swift_entry_addr!(obuntu_aot_task_yield)),
        ("_$ss27withTaskCancellationHandler9operation8onCancel9isolationxxyYaKXE_yyYbXEScA_pSgYitYaKlF", crate::swift_entry_addr!(obuntu_aot_with_handler)),
    ] {
        async_symbol(syms, name, code);
    }
}
