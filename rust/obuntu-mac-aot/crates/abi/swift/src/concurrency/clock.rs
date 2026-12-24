//! Clocks, `Duration` arithmetic and sleeping.

use super::abi::*;
use super::protocols::{self as proto, *};
use super::task;
use crate::rt::*;
use crate::swiftcc::SwiftFrame;
use crate::{conformance, metadata};
use std::collections::{BinaryHeap, HashMap};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

const ATTOSECONDS: i128 = 1_000_000_000_000_000_000;

// ---------------------------------------------------------------- waking tasks at a time

struct Alarm {
    at: Instant,
    order: u64,
    ring: Box<dyn FnOnce() + Send>,
}
impl PartialEq for Alarm {
    fn eq(&self, o: &Alarm) -> bool {
        self.cmp(o).is_eq()
    }
}
impl Eq for Alarm {}
impl PartialOrd for Alarm {
    fn partial_cmp(&self, o: &Alarm) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Alarm {
    /// The earliest is the greatest: the heap gives that one first.
    fn cmp(&self, o: &Alarm) -> std::cmp::Ordering {
        o.at.cmp(&self.at).then(o.order.cmp(&self.order))
    }
}

#[derive(Default)]
struct Alarms {
    heap: BinaryHeap<Alarm>,
    order: u64,
    started: bool,
}
static ALARMS: Mutex<Option<Alarms>> = Mutex::new(None);
static ALARM_SET: Condvar = Condvar::new();

fn ring_at(at: Instant, ring: impl FnOnce() + Send + 'static) {
    let mut guard = ALARMS.lock().unwrap();
    let a = guard.get_or_insert_with(Alarms::default);
    a.order += 1;
    a.heap.push(Alarm { at, order: a.order, ring: Box::new(ring) });
    if !std::mem::replace(&mut a.started, true) {
        if let Err(e) = obuntu_abi_darwin::gs_tls::spawn_named("swift-alarm", alarm_thread) {
            fatal(&format!("could not start the timer thread: {e}"));
        }
    }
    ALARM_SET.notify_one();
}
fn alarm_thread() {
    let mut guard = ALARMS.lock().unwrap();
    loop {
        let heap = &mut guard.as_mut().unwrap().heap;
        let now = Instant::now();
        match heap.peek().map(|a| a.at.saturating_duration_since(now)) {
            Some(Duration::ZERO) => {
                let alarm = heap.pop().unwrap();
                drop(guard);
                (alarm.ring)();
                guard = ALARMS.lock().unwrap();
            }
            Some(wait) => guard = ALARM_SET.wait_timeout(guard, wait).unwrap().0,
            None => guard = ALARM_SET.wait(guard).unwrap(),
        }
    }
}

/// Waits for `time`, or until the task is cancelled: then `after` gets a `CancellationError` (+1).
fn sleep(time: Duration, after: impl FnOnce(u64) + 'static) {
    /// The sleeper, taken by whoever is first to wake it.
    type Sleeper = Arc<Mutex<Option<task::Parked>>>;
    let sleeper: Sleeper = Arc::default();
    let task = super::executor::current_task();
    if task::is_cancelled(task) {
        return after(super::cancellation_error());
    }
    let wake = |s: &Sleeper| {
        if let Some(p) = s.lock().unwrap().take() {
            p.wake();
        }
    };
    let (on_cancel, on_time) = (sleeper.clone(), sleeper.clone());
    let record = task::on_cancel(move || wake(&on_cancel));
    let mut slot = sleeper.lock().unwrap();
    *slot = Some(task::park(move || {
        task::remove_cancellation_handler(record);
        after(if task::is_cancelled(task) { super::cancellation_error() } else { 0 });
    }));
    drop(slot);
    // A cancellation just before that found nobody to wake.
    if task::is_cancelled(task) {
        return wake(&sleeper);
    }
    match Instant::now().checked_add(time) {
        Some(at) => ring_at(at, move || wake(&on_time)),
        None => {} // Longer than the machine will be on: only cancellation ends it.
    }
}

// Task.sleep(nanoseconds:): arg0 = nanoseconds
extern "C" fn body_sleep_nanoseconds(f: &mut SwiftFrame) {
    let ctx = f.async_ctx;
    sleep(Duration::from_nanos(f.arg(0)), move |error| finish(ctx, &[], error));
}
crate::swift_entry!(obuntu_aot_sleep_nanoseconds, body_sleep_nanoseconds);
// Task.sleep(until:tolerance:clock:): arg0 = &instant, arg1 = &tolerance, arg2 = &clock,
// arg3 = C, arg4 = C: Clock
extern "C" fn body_sleep_until(f: &mut SwiftFrame) {
    let (ctx, table) = (f.async_ctx, f.arg(4));
    let sleep = proto::witness(table, CLOCK_SLEEP);
    call_async(sleep, ctx, f.arg(2), &[f.arg(0), f.arg(1), f.arg(3), table], Box::new(move |r| finish(ctx, &[], r.error)));
}
crate::swift_entry!(obuntu_aot_sleep_until, body_sleep_until);

// ---------------------------------------------------------------- the clocks

/// Each clock: its name, whether it stops while the machine is suspended, and the property
/// of `Clock` that makes one.
const CLOCKS: [(&str, bool); 2] = [("ContinuousClock", false), ("SuspendingClock", true)];

fn now(suspending: bool) -> i128 {
    let mut t = libc_time::Timespec { sec: 0, nsec: 0 };
    let clock = if suspending { libc_time::CLOCK_MONOTONIC } else { libc_time::CLOCK_BOOTTIME };
    unsafe { libc_time::clock_gettime(clock, &mut t) };
    t.sec as i128 * ATTOSECONDS + t.nsec as i128 * 1_000_000_000
}
mod libc_time {
    #[repr(C)]
    pub struct Timespec {
        pub sec: i64,
        pub nsec: i64,
    }
    pub const CLOCK_MONOTONIC: i32 = 1;
    pub const CLOCK_BOOTTIME: i32 = 7;
    unsafe extern "C" {
        pub fn clock_gettime(clock: i32, time: *mut Timespec) -> i32;
    }
}

fn rd128(p: u64) -> i128 {
    (rd64(p) as u128 | (rd64(p + 8) as u128) << 64) as i128
}
fn wr128(p: u64, v: i128) {
    wr64(p, v as u64);
    wr64(p + 8, (v >> 64) as u64);
}
fn arg128(f: &SwiftFrame, i: usize) -> i128 {
    (f.arg(i) as u128 | (f.arg(i + 1) as u128) << 64) as i128
}
fn ret128(f: &mut SwiftFrame, v: i128) {
    f.ret2(v as u64, (v >> 64) as u64);
}

/// The clock types and their instants, in the order of [`CLOCKS`].
fn types() -> &'static [(u64, u64); 2] {
    static T: OnceLock<[(u64, u64); 2]> = OnceLock::new();
    T.get_or_init(|| {
        let module = crate::gtype::module_descriptor("Swift");
        CLOCKS.map(|(name, _)| {
            let plain = |parent: u64, name: &str, key: &str, size: usize| {
                let d = crate::gtype::plain_descriptor(parent, name, false);
                let vwt = metadata::make_pod_vwt(size, if size == 0 { 1 } else { 8 });
                let md = metadata::alloc_type_metadata_with_vwt(vwt, metadata::KIND_STRUCT, d as *const _, 0, 0);
                metadata::register_mangled_type(key.to_owned().leak(), md);
                (d, md as u64)
            };
            let key = format!("s{}{name}V", name.len());
            let (d, clock) = plain(module, name, &key, 0);
            let (_, instant) = plain(d, "Instant", &format!("{key}7InstantV"), 16);
            (clock, instant)
        })
    })
}
/// Which of the clocks type `clock` is.
fn index_of(clock: u64) -> usize {
    types().iter().position(|t| t.0 == clock).unwrap_or_else(|| fatal("not one of the standard clocks"))
}

macro_rules! per_clock {
    ($(($i:literal, $init:ident, $init_b:ident, $now:ident, $now_b:ident, $sleep:ident, $sleep_b:ident)),*) => {$(
        // init(): clocks have no contents
        extern "C" fn $init_b(_: &mut SwiftFrame) {}
        crate::swift_entry!($init, $init_b);
        // now
        extern "C" fn $now_b(f: &mut SwiftFrame) {
            wr128(f.indirect, now(CLOCKS[$i].1));
        }
        crate::swift_entry!($now, $now_b);
        // sleep(until:tolerance:): arg0 = &instant; the tolerance is only a permission
        extern "C" fn $sleep_b(f: &mut SwiftFrame) {
            sleep_until(f, $i);
        }
        crate::swift_entry!($sleep, $sleep_b);
    )*};
}
per_clock!(
    (0, obuntu_aot_clock_init_0, body_init_0, obuntu_aot_clock_now_0, body_now_0, obuntu_aot_clock_sleep_0, body_sleep_0),
    (1, obuntu_aot_clock_init_1, body_init_1, obuntu_aot_clock_now_1, body_now_1, obuntu_aot_clock_sleep_1, body_sleep_1)
);
fn sleep_until(f: &mut SwiftFrame, i: usize) {
    let ctx = f.async_ctx;
    let left = (rd128(f.arg(0)) - now(CLOCKS[i].1)).max(0);
    let time = Duration::new(u64::try_from(left / ATTOSECONDS).unwrap_or(u64::MAX), (left % ATTOSECONDS / 1_000_000_000) as u32);
    sleep(time, move |error| finish(ctx, &[], error));
}
// minimumResolution, as a `Clock` witness: result = &Duration
extern "C" fn body_resolution(f: &mut SwiftFrame) {
    wr128(f.indirect, 1_000_000_000);
}
crate::swift_entry!(obuntu_aot_clock_resolution, body_resolution);
// minimumResolution, direct concrete getter: returns Duration directly in 2 regs
extern "C" fn body_min_resolution_direct(f: &mut SwiftFrame) {
    ret128(f, 1_000_000_000);
}
crate::swift_entry!(obuntu_aot_clock_min_resolution_direct, body_min_resolution_direct);

// Instants are durations since the clock's start.
// advanced(by:): self = &instant, arg0-1 = duration
extern "C" fn body_advanced(f: &mut SwiftFrame) {
    wr128(f.indirect, rd128(f.self_) + arg128(f, 0));
}
crate::swift_entry!(obuntu_aot_instant_advanced, body_advanced);
// duration(to:): self = &instant, arg0 = &other
extern "C" fn body_duration(f: &mut SwiftFrame) {
    let d = rd128(f.arg(0)) - rd128(f.self_);
    ret128(f, d);
}
crate::swift_entry!(obuntu_aot_instant_duration, body_duration);
// Instant.<(_:_:): arg0 = &lhs, arg1 = &rhs -> Bool
extern "C" fn body_instant_less(f: &mut SwiftFrame) {
    f.ret1((rd128(f.arg(0)) < rd128(f.arg(1))) as u64);
}
crate::swift_entry!(obuntu_aot_instant_less, body_instant_less);
// Instant.==(_:_:): arg0 = &lhs, arg1 = &rhs -> Bool
extern "C" fn body_instant_eq(f: &mut SwiftFrame) {
    f.ret1((rd128(f.arg(0)) == rd128(f.arg(1))) as u64);
}
crate::swift_entry!(obuntu_aot_instant_eq, body_instant_eq);
// Instant.hash(into:): self = &instant, arg0 = &hasher
extern "C" fn body_instant_hash_into(f: &mut SwiftFrame) {
    let h = crate::hasher::SwiftHasher::at(f.arg(0));
    h.u64(rd64(f.self_));
    h.u64(rd64(f.self_ + 8));
}
crate::swift_entry!(obuntu_aot_instant_hash_into, body_instant_hash_into);
// Instant.hashValue: self = &instant -> Int
extern "C" fn body_instant_hash_value(f: &mut SwiftFrame) {
    let mut h = crate::hasher::SwiftHasher::new(0);
    h.u64(rd64(f.self_));
    h.u64(rd64(f.self_ + 8));
    f.ret1(h.finish());
}
crate::swift_entry!(obuntu_aot_instant_hash_value, body_instant_hash_value);
// The same as `InstantProtocol` witnesses: durations by address
extern "C" fn body_advanced_witness(f: &mut SwiftFrame) {
    wr128(f.indirect, rd128(f.self_) + rd128(f.arg(0)));
}
crate::swift_entry!(obuntu_aot_instant_advanced_witness, body_advanced_witness);
extern "C" fn body_duration_witness(f: &mut SwiftFrame) {
    wr128(f.indirect, rd128(f.arg(0)) - rd128(f.self_));
}
crate::swift_entry!(obuntu_aot_instant_duration_witness, body_duration_witness);

fn define_conformances() -> [(u64, u64); 2] {
    let duration = known_type("s8DurationV");
    std::array::from_fn(|i| {
        let (clock, instant) = types()[i];
        let is_instant = conformance::define(descriptor_of(instant), proto::protocol("InstantProtocol"), None, |ty| {
            vec![
                (proto::slot(INSTANT_COMPARABLE), conforms(ty, known_protocol("SL"))),
                (proto::slot(INSTANT_HASHABLE), conforms(ty, known_protocol("SH"))),
                (proto::slot(INSTANT_DURATION), known_type("s8DurationV")),
                (proto::slot(INSTANT_DURATION_CONFORMS), conforms(known_type("s8DurationV"), proto::protocol("DurationProtocol"))),
                (proto::slot(INSTANT_ADVANCED), crate::swift_entry_addr!(obuntu_aot_instant_advanced_witness) as u64),
                (proto::slot(INSTANT_DURATION_TO), crate::swift_entry_addr!(obuntu_aot_instant_duration_witness) as u64),
            ]
        });
        debug_assert!(duration != 0);
        let is_clock = conformance::define(descriptor_of(clock), proto::protocol("Clock"), None, |ty| {
            let i = index_of(ty);
            let instant = types()[i].1;
            let now = [crate::swift_entry_addr!(obuntu_aot_clock_now_0), crate::swift_entry_addr!(obuntu_aot_clock_now_1)][i];
            vec![
                (proto::slot(CLOCK_DURATION), known_type("s8DurationV")),
                (proto::slot(CLOCK_INSTANT), instant),
                (proto::slot(CLOCK_INSTANT_CONFORMS), conforms(instant, proto::protocol("InstantProtocol"))),
                (proto::slot(CLOCK_NOW), now as u64),
                (proto::slot(CLOCK_RESOLUTION), crate::swift_entry_addr!(obuntu_aot_clock_resolution) as u64),
                (proto::slot(CLOCK_SLEEP), sleep_witness(i)),
            ]
        });
        (is_clock, is_instant)
    })
}
/// `sleep(until:tolerance:)` of clock `i` for its witness table, where async functions are
/// function pointers.
fn sleep_witness(i: usize) -> u64 {
    static P: OnceLock<[u64; 2]> = OnceLock::new();
    P.get_or_init(|| [crate::swift_entry_addr!(obuntu_aot_clock_sleep_0), crate::swift_entry_addr!(obuntu_aot_clock_sleep_1)].map(|a| function_pointer(a) as u64))[i]
}

// ---------------------------------------------------------------- Duration

fn seconds_as_double(v: i128) -> f64 {
    (v / ATTOSECONDS) as f64 + (v % ATTOSECONDS) as f64 / ATTOSECONDS as f64
}
fn from_double(v: f64, unit: f64) -> i128 {
    let v = v * unit;
    let whole = v.trunc();
    if !(-1.7e20..1.7e20).contains(&whole) {
        fatal("a duration is out of range");
    }
    whole as i128 * ATTOSECONDS + ((v - whole) * ATTOSECONDS as f64) as i128
}
/// A generic binary integer: arg0 = &value, arg1 = its type.
fn integer(f: &SwiftFrame, value: usize, ty: usize) -> i128 {
    let (p, t) = (f.arg(value), f.arg(ty));
    match super::integer_value(p, t) {
        Some(v) => v,
        None => fatal(&format!("a duration was made from {}, which is not supported yet", type_name(t))),
    }
}
macro_rules! durations {
    ($($entry:ident, $body:ident, |$f:ident| $e:expr;)*) => {$(
        extern "C" fn $body($f: &mut SwiftFrame) {
            $e
        }
        crate::swift_entry!($entry, $body);
    )*};
}
durations! {
    obuntu_aot_duration_seconds_d, b_seconds_d, |f| ret128(f, from_double(f.f64_arg(0), 1.0));
    obuntu_aot_duration_millis_d, b_millis_d, |f| ret128(f, from_double(f.f64_arg(0), 1e-3));
    obuntu_aot_duration_seconds, b_seconds, |f| ret128(f, integer(f, 0, 1) * ATTOSECONDS);
    obuntu_aot_duration_millis, b_millis, |f| ret128(f, integer(f, 0, 1) * ATTOSECONDS / 1000);
    obuntu_aot_duration_micros, b_micros, |f| ret128(f, integer(f, 0, 1) * ATTOSECONDS / 1_000_000);
    obuntu_aot_duration_nanos, b_nanos, |f| ret128(f, integer(f, 0, 1) * 1_000_000_000);
    obuntu_aot_duration_parts, b_parts, |f| ret128(f, f.arg(0) as i64 as i128 * ATTOSECONDS + f.arg(1) as i64 as i128);
    obuntu_aot_duration_components, b_components, |f| {
        let v = arg128(f, 0);
        f.ret2((v / ATTOSECONDS) as u64, (v % ATTOSECONDS) as u64);
    };
    obuntu_aot_duration_add, b_add, |f| ret128(f, arg128(f, 0) + arg128(f, 2));
    obuntu_aot_duration_sub, b_sub, |f| ret128(f, arg128(f, 0) - arg128(f, 2));
    obuntu_aot_duration_add_to, b_add_to, |f| wr128(f.arg(0), rd128(f.arg(0)) + arg128(f, 1));
    obuntu_aot_duration_sub_from, b_sub_from, |f| wr128(f.arg(0), rd128(f.arg(0)) - arg128(f, 1));
    obuntu_aot_duration_less, b_less, |f| f.ret1((arg128(f, 0) < arg128(f, 2)) as u64);
    obuntu_aot_duration_zero, b_zero, |f| ret128(f, 0);
    obuntu_aot_duration_ratio, b_ratio, |f| {
        let r = arg128(f, 0) as f64 / arg128(f, 2) as f64;
        f.ret_f64(&[r]);
    };
    obuntu_aot_duration_times_d, b_times_d, |f| ret128(f, from_double(seconds_as_double(arg128(f, 0)) * f.f64_arg(0), 1.0));
    obuntu_aot_duration_times, b_times, |f| ret128(f, arg128(f, 0) * integer(f, 2, 3));
    obuntu_aot_duration_over_d, b_over_d, |f| ret128(f, from_double(seconds_as_double(arg128(f, 0)) / f.f64_arg(0), 1.0));
    obuntu_aot_duration_over, b_over, |f| ret128(f, arg128(f, 0) / integer(f, 2, 3));
    obuntu_aot_duration_text, b_text, |f| {
        let text = crate::stdlib::SwiftString::from_bytes(describe(arg128(f, 0)).as_bytes());
        f.ret2(text.count_and_flags, text.object);
    };
}
/// `description`: seconds, with as many decimals as it takes.
fn describe(v: i128) -> String {
    let (whole, part) = (v / ATTOSECONDS, (v % ATTOSECONDS).unsigned_abs());
    let sign = if v < 0 && whole == 0 { "-" } else { "" };
    let digits = format!("{part:018}");
    let digits = digits.trim_end_matches('0');
    format!("{sign}{whole}.{} seconds", if digits.is_empty() { "0" } else { digits })
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let mut add = |name: String, v: usize| {
        syms.insert(name.leak(), v);
    };
    let conformances = define_conformances();
    let codes = [
        [crate::swift_entry_addr!(obuntu_aot_clock_init_0), crate::swift_entry_addr!(obuntu_aot_clock_now_0), crate::swift_entry_addr!(obuntu_aot_clock_sleep_0)],
        [crate::swift_entry_addr!(obuntu_aot_clock_init_1), crate::swift_entry_addr!(obuntu_aot_clock_now_1), crate::swift_entry_addr!(obuntu_aot_clock_sleep_1)],
    ];
    for (i, (name, _)) in CLOCKS.iter().enumerate() {
        let stem = format!("_$ss{}{name}V", name.len());
        let (clock, instant) = types()[i];
        for (md, stem, accessor) in [
            (clock, stem.clone(), [accessor_clock_0 as *const () as usize, accessor_clock_1 as *const () as usize][i]),
            (instant, format!("{stem}7InstantV"), [accessor_instant_0 as *const () as usize, accessor_instant_1 as *const () as usize][i]),
        ] {
            add(format!("{stem}N"), md as usize);
            add(format!("{stem}Mn"), descriptor_of(md) as usize);
            add(format!("{stem}Ma"), accessor);
        }
        let [init, now, sleep] = codes[i];
        add(format!("{stem}ABycfC"), init);
        add(format!("{stem}17minimumResolutions8DurationVvg"), crate::swift_entry_addr!(obuntu_aot_clock_min_resolution_direct));
        add(format!("{stem}3nowAB7InstantVvg"), now);
        add(format!("{stem}3nowAB7InstantVvgZ"), now);
        add(format!("{stem}7InstantV3nowADvgZ"), now);
        add(format!("{stem}7InstantV8advanced2byADs8DurationV_tF"), crate::swift_entry_addr!(obuntu_aot_instant_advanced));
        add(format!("{stem}7InstantV8duration2tos8DurationVAD_tF"), crate::swift_entry_addr!(obuntu_aot_instant_duration));
        add(format!("{stem}7InstantV1loiySbAD_ADtFZ"), crate::swift_entry_addr!(obuntu_aot_instant_less));
        add(format!("{stem}7InstantV2eeoiySbAD_ADtFZ"), crate::swift_entry_addr!(obuntu_aot_instant_eq));
        add(format!("{stem}7InstantV4hash4intoys6HasherVz_tF"), crate::swift_entry_addr!(obuntu_aot_instant_hash_into));
        add(format!("{stem}7InstantV9hashValueSivg"), crate::swift_entry_addr!(obuntu_aot_instant_hash_value));
        add(format!("{stem}s0B0sMc"), conformances[i].0 as usize);
        add(format!("{stem}s0B0sWP"), conforms(clock, proto::protocol("Clock")) as usize);
        add(format!("{stem}7InstantVs0C8ProtocolsMc"), conformances[i].1 as usize);
        let sleep_name = format!("{stem}5sleep5until9toleranceyAB7InstantV_s8DurationVSgtYaKF");
        add(sleep_name.clone(), sleep);
        add(format!("{sleep_name}Tu"), sleep_witness(i) as usize);
    }
    for (name, code) in [
        ("_$ss5ClockPss010ContinuousA0VRszrlE10continuousADvgZ", crate::swift_entry_addr!(obuntu_aot_clock_init_0)),
        ("_$ss5ClockPss010SuspendingA0VRszrlE10suspendingADvgZ", crate::swift_entry_addr!(obuntu_aot_clock_init_1)),
        ("_$ss8DurationV7secondsyABSdFZ", crate::swift_entry_addr!(obuntu_aot_duration_seconds_d)),
        ("_$ss8DurationV12millisecondsyABSdFZ", crate::swift_entry_addr!(obuntu_aot_duration_millis_d)),
        ("_$ss8DurationV7secondsyABxSzRzlFZ", crate::swift_entry_addr!(obuntu_aot_duration_seconds)),
        ("_$ss8DurationV12millisecondsyABxSzRzlFZ", crate::swift_entry_addr!(obuntu_aot_duration_millis)),
        ("_$ss8DurationV12microsecondsyABxSzRzlFZ", crate::swift_entry_addr!(obuntu_aot_duration_micros)),
        ("_$ss8DurationV11nanosecondsyABxSzRzlFZ", crate::swift_entry_addr!(obuntu_aot_duration_nanos)),
        ("_$ss8DurationV16secondsComponent011attosecondsC0ABs5Int64V_AFtcfC", crate::swift_entry_addr!(obuntu_aot_duration_parts)),
        ("_$ss8DurationV10componentss5Int64V7seconds_AE11attosecondstvg", crate::swift_entry_addr!(obuntu_aot_duration_components)),
        ("_$ss8DurationV1poiyA2B_ABtFZ", crate::swift_entry_addr!(obuntu_aot_duration_add)),
        ("_$ss8DurationV1soiyA2B_ABtFZ", crate::swift_entry_addr!(obuntu_aot_duration_sub)),
        ("_$ss8DurationV2peoiyyABz_ABtFZ", crate::swift_entry_addr!(obuntu_aot_duration_add_to)),
        ("_$ss8DurationV2seoiyyABz_ABtFZ", crate::swift_entry_addr!(obuntu_aot_duration_sub_from)),
        ("_$ss8DurationV1loiySbAB_ABtFZ", crate::swift_entry_addr!(obuntu_aot_duration_less)),
        ("_$ss8DurationV4zeroABvgZ", crate::swift_entry_addr!(obuntu_aot_duration_zero)),
        ("_$ss8DurationV1doiySdAB_ABtFZ", crate::swift_entry_addr!(obuntu_aot_duration_ratio)),
        ("_$ss8DurationV1doiyA2B_SdtFZ", crate::swift_entry_addr!(obuntu_aot_duration_over_d)),
        ("_$ss8DurationV1doiyA2B_xtSzRzlFZ", crate::swift_entry_addr!(obuntu_aot_duration_over)),
        ("_$ss8DurationV1moiyA2B_SdtFZ", crate::swift_entry_addr!(obuntu_aot_duration_times_d)),
        ("_$ss8DurationV1moiyA2B_xtSzRzlFZ", crate::swift_entry_addr!(obuntu_aot_duration_times)),
        ("_$ss8DurationV11descriptionSSvg", crate::swift_entry_addr!(obuntu_aot_duration_text)),
    ] {
        add(name.to_owned(), code);
    }
    super::async_symbol(syms, "_$sScTss5NeverORszABRs_rlE5sleep11nanosecondsys6UInt64V_tYaKFZ", crate::swift_entry_addr!(obuntu_aot_sleep_nanoseconds));
    super::async_symbol(syms, "_$sScTss5NeverORszABRs_rlE5sleep5until9tolerance5clocky7InstantQyd___8DurationQyd__Sgqd__tYaKs5ClockRd__lFZ", crate::swift_entry_addr!(obuntu_aot_sleep_until));
}
macro_rules! accessors {
    ($($name:ident => |$t:ident| $e:expr;)*) => {$(
        extern "C" fn $name(_request: usize) -> metadata::MetadataResponse {
            let $t = types();
            metadata::MetadataResponse { value: $e as *const _, state: 0 }
        }
    )*};
}
accessors! {
    accessor_clock_0 => |t| t[0].0;
    accessor_clock_1 => |t| t[1].0;
    accessor_instant_0 => |t| t[0].1;
    accessor_instant_1 => |t| t[1].1;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_print_like_swift() {
        assert_eq!(describe(ATTOSECONDS * 3 / 2), "1.5 seconds");
        assert_eq!(describe(-ATTOSECONDS / 4), "-0.25 seconds");
        assert_eq!(describe(ATTOSECONDS * 7), "7.0 seconds");
    }

    #[test]
    fn clock_instant_comparison_and_hashing() {
        use crate::combine::tests::BOTH;
        for arch in BOTH {
            let mut a: [u64; 2] = [100, 0];
            let mut b: [u64; 2] = [200, 0];
            let ap = a.as_mut_ptr() as u64;
            let bp = b.as_mut_ptr() as u64;
            for sym in [
                "_$ss15SuspendingClockV7InstantV1loiySbAD_ADtFZ",
                "_$ss15ContinuousClockV7InstantV1loiySbAD_ADtFZ",
            ] {
                assert_eq!(arch.call(sym, 0, 0, &[ap, bp]).ints[0], 1);
                assert_eq!(arch.call(sym, 0, 0, &[bp, ap]).ints[0], 0);
                assert_eq!(arch.call(sym, 0, 0, &[ap, ap]).ints[0], 0);
            }
            for sym in [
                "_$ss15SuspendingClockV7InstantV2eeoiySbAD_ADtFZ",
                "_$ss15ContinuousClockV7InstantV2eeoiySbAD_ADtFZ",
            ] {
                assert_eq!(arch.call(sym, 0, 0, &[ap, ap]).ints[0], 1);
                assert_eq!(arch.call(sym, 0, 0, &[ap, bp]).ints[0], 0);
            }
            let h1 = arch.call("_$ss15SuspendingClockV7InstantV9hashValueSivg", ap, 0, &[]).ints[0];
            let h2 = arch.call("_$ss15ContinuousClockV7InstantV9hashValueSivg", ap, 0, &[]).ints[0];
            assert_eq!(h1, h2);
            let res = arch.call("_$ss15SuspendingClockV17minimumResolutions8DurationVvg", 0, 0, &[]).ints;
            assert_eq!(res[0], 1_000_000_000);
            assert_eq!(res[1], 0);
        }
    }
}
