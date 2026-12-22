//! CMClock (the host-time clock), CMTimebase, CMSimpleQueue.

#![allow(non_snake_case, dead_code, clippy::missing_safety_doc)]

use super::obj::{self, lock};
use super::time::{self, CMTime};
use crate::frameworks::audio::consts;
use crate::frameworks::corefoundation::cf::{self, CFTypeRef};
use std::sync::Mutex;

const ERR_REQUIRED: i32 = -12770;

struct Clock;
struct Timebase {
    source_clock: CFTypeRef,
    source_tb: CFTypeRef,
    st: Mutex<TbState>,
}
struct TbState {
    rate: f64,
    anchor_tb: CMTime,
    anchor_src: CMTime,
}
unsafe impl Send for Timebase {}
unsafe impl Sync for Timebase {}
struct Queue {
    cap: usize,
    items: Mutex<std::collections::VecDeque<usize>>,
}

fn clock_tid() -> u16 {
    crate::cg_type_id!(195, clock_destroy, obj::ptr_equal, obj::ptr_hash, clock_describe)
}
fn clock_destroy(p: CFTypeRef) {
    unsafe { obj::free::<Clock>(p) }
}
fn clock_describe(p: CFTypeRef) -> String {
    format!("<CMClock {:p} (host time)>", p)
}
fn tb_tid() -> u16 {
    crate::cg_type_id!(196, tb_destroy, obj::ptr_equal, obj::ptr_hash, tb_describe)
}
fn tb_destroy(p: CFTypeRef) {
    if let Some(t) = obj::get::<Timebase>(p, tb_tid()) {
        cf::release(t.source_clock);
        cf::release(t.source_tb);
    }
    unsafe { obj::free::<Timebase>(p) }
}
fn tb_describe(p: CFTypeRef) -> String {
    format!("<CMTimebase {:p}>", p)
}
fn q_tid() -> u16 {
    crate::cg_type_id!(197, q_destroy, obj::ptr_equal, obj::ptr_hash, q_describe)
}
fn q_destroy(p: CFTypeRef) {
    unsafe { obj::free::<Queue>(p) }
}
fn q_describe(p: CFTypeRef) -> String {
    format!("<CMSimpleQueue {:p}>", p)
}

fn host_clock() -> CFTypeRef {
    static H: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *H.get_or_init(|| {
        let p = obj::new(clock_tid(), Clock);
        // immortal: the host clock never goes away
        cf::retain(p);
        p as usize
    }) as CFTypeRef
}

fn host_now() -> CMTime {
    CMTime::new(crate::frameworks::mach::absolute_time() as i64, 1_000_000_000)
}

pub unsafe extern "C" fn CMClockGetHostTimeClock() -> CFTypeRef {
    host_clock()
}
pub unsafe extern "C" fn CMClockGetTypeID() -> usize {
    clock_tid() as usize
}
pub unsafe extern "C" fn CMClockGetTime(c: CFTypeRef) -> CMTime {
    if obj::get::<Clock>(c, clock_tid()).is_none() {
        return time::INVALID;
    }
    host_now()
}
pub unsafe extern "C" fn CMClockGetAnchorTime(c: CFTypeRef, clock_t: *mut CMTime, ref_t: *mut CMTime) -> i32 {
    if obj::get::<Clock>(c, clock_tid()).is_none() {
        return ERR_REQUIRED;
    }
    let n = host_now();
    if !clock_t.is_null() {
        *clock_t = n;
    }
    if !ref_t.is_null() {
        *ref_t = n;
    }
    0
}
pub unsafe extern "C" fn CMClockConvertHostTimeToSystemUnits(t: CMTime) -> u64 {
    if !t.is_numeric() || t.timescale <= 0 {
        return 0;
    }
    (t.value as i128 * 1_000_000_000 / t.timescale as i128) as u64
}
pub unsafe extern "C" fn CMClockMakeHostTimeFromSystemUnits(u: u64) -> CMTime {
    CMTime::new(u as i64, 1_000_000_000)
}
fn source_now(t: &Timebase) -> CMTime {
    if !t.source_tb.is_null() {
        unsafe { CMTimebaseGetTime(t.source_tb) }
    } else {
        host_now()
    }
}
fn tb_time(t: &Timebase) -> CMTime {
    let st = lock(&t.st);
    let elapsed = time::CMTimeSubtract(source_now(t), st.anchor_src);
    time::CMTimeAdd(st.anchor_tb, time::CMTimeMultiplyByFloat64(elapsed, st.rate))
}

pub unsafe extern "C" fn CMTimebaseCreateWithSourceClock(_a: CFTypeRef, clock: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    if out.is_null() || obj::get::<Clock>(clock, clock_tid()).is_none() {
        return ERR_REQUIRED;
    }
    cf::retain(clock);
    let t = Timebase { source_clock: clock, source_tb: std::ptr::null(), st: Mutex::new(TbState { rate: 0.0, anchor_tb: time::ZERO, anchor_src: host_now() }) };
    *out = obj::new(tb_tid(), t);
    0
}
pub unsafe extern "C" fn CMTimebaseCreateWithSourceTimebase(_a: CFTypeRef, src: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    if out.is_null() || obj::get::<Timebase>(src, tb_tid()).is_none() {
        return ERR_REQUIRED;
    }
    cf::retain(src);
    let anchor = CMTimebaseGetTime(src);
    let t = Timebase { source_clock: std::ptr::null(), source_tb: src, st: Mutex::new(TbState { rate: 0.0, anchor_tb: time::ZERO, anchor_src: anchor }) };
    *out = obj::new(tb_tid(), t);
    0
}
pub unsafe extern "C" fn CMTimebaseGetTypeID() -> usize {
    tb_tid() as usize
}
pub unsafe extern "C" fn CMTimebaseGetTime(tb: CFTypeRef) -> CMTime {
    match obj::get::<Timebase>(tb, tb_tid()) {
        Some(t) => tb_time(t),
        None => time::INVALID,
    }
}
pub unsafe extern "C" fn CMTimebaseGetTimeWithTimeScale(tb: CFTypeRef, scale: i32, method: u32) -> CMTime {
    time::CMTimeConvertScale(CMTimebaseGetTime(tb), scale, method)
}
pub unsafe extern "C" fn CMTimebaseSetTime(tb: CFTypeRef, t: CMTime) -> i32 {
    let Some(tbo) = obj::get::<Timebase>(tb, tb_tid()) else { return ERR_REQUIRED };
    let now = source_now(tbo);
    let mut st = lock(&tbo.st);
    st.anchor_tb = t;
    st.anchor_src = now;
    0
}
pub unsafe extern "C" fn CMTimebaseSetRate(tb: CFTypeRef, rate: f64) -> i32 {
    let Some(tbo) = obj::get::<Timebase>(tb, tb_tid()) else { return ERR_REQUIRED };
    let cur = tb_time(tbo);
    let now = source_now(tbo);
    let mut st = lock(&tbo.st);
    st.anchor_tb = cur;
    st.anchor_src = now;
    st.rate = rate;
    0
}
pub unsafe extern "C" fn CMTimebaseGetRate(tb: CFTypeRef) -> f64 {
    obj::get::<Timebase>(tb, tb_tid()).map(|t| lock(&t.st).rate).unwrap_or(0.0)
}
pub unsafe extern "C" fn CMTimebaseGetEffectiveRate(tb: CFTypeRef) -> f64 {
    match obj::get::<Timebase>(tb, tb_tid()) {
        Some(t) => {
            let r = lock(&t.st).rate;
            if t.source_tb.is_null() { r } else { r * CMTimebaseGetEffectiveRate(t.source_tb) }
        }
        None => 0.0,
    }
}
pub unsafe extern "C" fn CMTimebaseSetAnchorTime(tb: CFTypeRef, tb_time_v: CMTime, src_time: CMTime) -> i32 {
    let Some(tbo) = obj::get::<Timebase>(tb, tb_tid()) else { return ERR_REQUIRED };
    let mut st = lock(&tbo.st);
    st.anchor_tb = tb_time_v;
    st.anchor_src = src_time;
    0
}
pub unsafe extern "C" fn CMTimebaseSetRateAndAnchorTime(tb: CFTypeRef, rate: f64, tb_time_v: CMTime, src_time: CMTime) -> i32 {
    let Some(tbo) = obj::get::<Timebase>(tb, tb_tid()) else { return ERR_REQUIRED };
    let mut st = lock(&tbo.st);
    st.rate = rate;
    st.anchor_tb = tb_time_v;
    st.anchor_src = src_time;
    0
}
pub unsafe extern "C" fn CMTimebaseGetAnchorTime(tb: CFTypeRef, a: *mut CMTime, b: *mut CMTime) -> i32 {
    let Some(t) = obj::get::<Timebase>(tb, tb_tid()) else { return ERR_REQUIRED };
    let st = lock(&t.st);
    if !a.is_null() {
        *a = st.anchor_tb;
    }
    if !b.is_null() {
        *b = st.anchor_src;
    }
    0
}
pub unsafe extern "C" fn CMTimebaseCopySourceClock(tb: CFTypeRef) -> CFTypeRef {
    obj::get::<Timebase>(tb, tb_tid()).map(|t| cf::retain(t.source_clock)).unwrap_or(std::ptr::null())
}
pub unsafe extern "C" fn CMTimebaseCopySourceTimebase(tb: CFTypeRef) -> CFTypeRef {
    obj::get::<Timebase>(tb, tb_tid()).map(|t| cf::retain(t.source_tb)).unwrap_or(std::ptr::null())
}
pub unsafe extern "C" fn CMTimebaseCopyMasterClock(tb: CFTypeRef) -> CFTypeRef {
    let t = match obj::get::<Timebase>(tb, tb_tid()) {
        Some(t) => t,
        None => return std::ptr::null(),
    };
    if !t.source_clock.is_null() { cf::retain(t.source_clock) } else { CMTimebaseCopyMasterClock(t.source_tb) }
}
pub unsafe extern "C" fn CMTimebaseCopyMaster(tb: CFTypeRef) -> CFTypeRef {
    CMTimebaseCopyMasterClock(tb)
}
// timers are accepted but never fire (apps use them for UI scheduling only)
// ---- CMSimpleQueue
pub unsafe extern "C" fn CMSimpleQueueGetTypeID() -> usize {
    q_tid() as usize
}
pub unsafe extern "C" fn CMSimpleQueueCreate(_a: CFTypeRef, cap: i32, out: *mut CFTypeRef) -> i32 {
    if out.is_null() {
        return ERR_REQUIRED;
    }
    if cap < 0 {
        return -12772;
    }
    *out = obj::new(q_tid(), Queue { cap: cap as usize, items: Mutex::new(Default::default()) });
    0
}
pub unsafe extern "C" fn CMSimpleQueueEnqueue(q: CFTypeRef, elem: usize) -> i32 {
    let Some(qq) = obj::get::<Queue>(q, q_tid()) else { return ERR_REQUIRED };
    let mut g = lock(&qq.items);
    if g.len() >= qq.cap {
        return -12773;
    }
    g.push_back(elem);
    0
}
pub unsafe extern "C" fn CMSimpleQueueDequeue(q: CFTypeRef) -> usize {
    obj::get::<Queue>(q, q_tid()).and_then(|qq| lock(&qq.items).pop_front()).unwrap_or(0)
}
pub unsafe extern "C" fn CMSimpleQueueGetHead(q: CFTypeRef) -> usize {
    obj::get::<Queue>(q, q_tid()).and_then(|qq| lock(&qq.items).front().copied()).unwrap_or(0)
}
pub unsafe extern "C" fn CMSimpleQueueReset(q: CFTypeRef) -> i32 {
    match obj::get::<Queue>(q, q_tid()) {
        Some(qq) => {
            lock(&qq.items).clear();
            0
        }
        None => ERR_REQUIRED,
    }
}
pub unsafe extern "C" fn CMSimpleQueueGetCapacity(q: CFTypeRef) -> i32 {
    obj::get::<Queue>(q, q_tid()).map(|qq| qq.cap as i32).unwrap_or(0)
}
pub unsafe extern "C" fn CMSimpleQueueGetCount(q: CFTypeRef) -> i32 {
    obj::get::<Queue>(q, q_tid()).map(|qq| lock(&qq.items).len() as i32).unwrap_or(0)
}
pub unsafe extern "C" fn CMSimpleQueueGetFullness(q: CFTypeRef) -> f32 {
    obj::get::<Queue>(q, q_tid()).map(|qq| if qq.cap == 0 { 1.0 } else { lock(&qq.items).len() as f32 / qq.cap as f32 }).unwrap_or(0.0)
}

struct MemoryPool {
    invalid: std::sync::atomic::AtomicBool,
}
fn mempool_tid() -> u16 {
    crate::cg_type_id!(210, mempool_destroy, obj::ptr_equal, obj::ptr_hash, mempool_describe)
}
fn mempool_destroy(p: CFTypeRef) {
    unsafe { obj::free::<MemoryPool>(p) }
}
fn mempool_describe(p: CFTypeRef) -> String {
    format!("<CMMemoryPool {:p}>", p)
}
pub unsafe extern "C" fn CMMemoryPoolGetTypeID() -> usize {
    mempool_tid() as usize
}
pub unsafe extern "C" fn CMMemoryPoolCreate(_options: CFTypeRef) -> CFTypeRef {
    obj::new(mempool_tid(), MemoryPool { invalid: std::sync::atomic::AtomicBool::new(false) })
}
pub unsafe extern "C" fn CMMemoryPoolGetAllocator(_pool: CFTypeRef) -> CFTypeRef {
    std::ptr::null() // kCFAllocatorDefault
}
pub unsafe extern "C" fn CMMemoryPoolFlush(_pool: CFTypeRef) {}
pub unsafe extern "C" fn CMMemoryPoolInvalidate(pool: CFTypeRef) {
    if let Some(m) = obj::get::<MemoryPool>(pool, mempool_tid()) {
        m.invalid.store(true, std::sync::atomic::Ordering::Release);
    }
}

pub fn constant(n: &str) -> Option<u64> {
    let text = match n {
        "kCMTimebaseNotification_EffectiveRateChanged" => "CMTimebaseNotification_EffectiveRateChanged",
        "kCMTimebaseNotification_TimeJumped" => "CMTimebaseNotification_TimeJumped",
        "kCMTimebaseNotificationKey_EventTime" => "EventTime",
        _ => return None,
    };
    Some(consts::str_cell(n, text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timebase_runs_at_its_rate() {
        unsafe {
            let clock = CMClockGetHostTimeClock();
            let mut tb = std::ptr::null();
            assert_eq!(CMTimebaseCreateWithSourceClock(std::ptr::null(), clock, &mut tb), 0);
            assert_eq!(CMTimebaseSetTime(tb, CMTime::new(10, 1)), 0);
            let t0 = CMTimebaseGetTime(tb);
            assert!((t0.seconds() - 10.0).abs() < 0.05);
            std::thread::sleep(std::time::Duration::from_millis(50));
            assert!((CMTimebaseGetTime(tb).seconds() - 10.0).abs() < 0.05, "paused timebase must not advance");
            assert_eq!(CMTimebaseSetRate(tb, 2.0), 0);
            std::thread::sleep(std::time::Duration::from_millis(100));
            let t1 = CMTimebaseGetTime(tb).seconds();
            assert!(t1 > 10.15 && t1 < 10.5, "rate 2 for ~0.1s moved to {t1}");
            assert_eq!(CMTimebaseGetRate(tb), 2.0);
            cf::release(tb);
        }
    }

    #[test]
    fn simple_queue_is_fifo_and_bounded() {
        unsafe {
            let mut q = std::ptr::null();
            assert_eq!(CMSimpleQueueCreate(std::ptr::null(), 2, &mut q), 0);
            assert_eq!(CMSimpleQueueEnqueue(q, 11), 0);
            assert_eq!(CMSimpleQueueEnqueue(q, 22), 0);
            assert_eq!(CMSimpleQueueEnqueue(q, 33), -12773);
            assert_eq!(CMSimpleQueueGetCount(q), 2);
            assert_eq!(CMSimpleQueueGetHead(q), 11);
            assert_eq!(CMSimpleQueueDequeue(q), 11);
            assert_eq!(CMSimpleQueueDequeue(q), 22);
            assert_eq!(CMSimpleQueueDequeue(q), 0);
            cf::release(q);
        }
    }
}
