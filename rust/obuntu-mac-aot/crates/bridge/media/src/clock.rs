//! CMClock (the host-time clock), CMTimebase, CMSimpleQueue.


use super::obj::{self, lock, Kind};
use super::time::{self, CMTime};
use obuntu_bridge_audio::args::swift_entry_addr;
use std::collections::HashMap;
use obuntu_bridge_audio::cf::{self, CFTypeRef};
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

impl Drop for Timebase {
    fn drop(&mut self) {
        cf::release(self.source_clock);
        cf::release(self.source_tb);
    }
}

fn host_clock() -> CFTypeRef {
    static H: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *H.get_or_init(|| {
        // The static keeps its reference: the host clock never goes away.
        obj::new(Kind::Clock, Clock) as usize
    }) as CFTypeRef
}

fn host_now() -> CMTime {
    CMTime::new(obuntu_abi_darwin::mach_ipc::mach_absolute_time() as i64, 1_000_000_000)
}

pub unsafe extern "C" fn CMClockGetHostTimeClock() -> CFTypeRef {
    host_clock()
}
pub unsafe extern "C" fn CMClockGetTypeID() -> usize {
    Kind::Clock.type_id()
}
pub unsafe fn CMClockGetTime(c: CFTypeRef) -> CMTime {
    if obj::get::<Clock>(c).is_none() {
        return time::INVALID;
    }
    host_now()
}
pub unsafe extern "C" fn CMClockGetAnchorTime(c: CFTypeRef, clock_t: *mut CMTime, ref_t: *mut CMTime) -> i32 {
    if obj::get::<Clock>(c).is_none() {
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
pub unsafe fn CMClockConvertHostTimeToSystemUnits(t: CMTime) -> u64 {
    if !t.is_numeric() || t.timescale <= 0 {
        return 0;
    }
    (t.value as i128 * 1_000_000_000 / t.timescale as i128) as u64
}
pub unsafe fn CMClockMakeHostTimeFromSystemUnits(u: u64) -> CMTime {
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
    if out.is_null() || obj::get::<Clock>(clock).is_none() {
        return ERR_REQUIRED;
    }
    cf::retain(clock);
    let t = Timebase { source_clock: clock, source_tb: std::ptr::null(), st: Mutex::new(TbState { rate: 0.0, anchor_tb: time::ZERO, anchor_src: host_now() }) };
    *out = obj::new(Kind::Timebase, t);
    0
}
pub unsafe extern "C" fn CMTimebaseCreateWithSourceTimebase(_a: CFTypeRef, src: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    if out.is_null() || obj::get::<Timebase>(src).is_none() {
        return ERR_REQUIRED;
    }
    cf::retain(src);
    let anchor = CMTimebaseGetTime(src);
    let t = Timebase { source_clock: std::ptr::null(), source_tb: src, st: Mutex::new(TbState { rate: 0.0, anchor_tb: time::ZERO, anchor_src: anchor }) };
    *out = obj::new(Kind::Timebase, t);
    0
}
pub unsafe extern "C" fn CMTimebaseGetTypeID() -> usize {
    Kind::Timebase.type_id()
}
pub unsafe fn CMTimebaseGetTime(tb: CFTypeRef) -> CMTime {
    match obj::get::<Timebase>(tb) {
        Some(t) => tb_time(t),
        None => time::INVALID,
    }
}
pub unsafe fn CMTimebaseGetTimeWithTimeScale(tb: CFTypeRef, scale: i32, method: u32) -> CMTime {
    time::CMTimeConvertScale(CMTimebaseGetTime(tb), scale, method)
}
pub unsafe fn CMTimebaseSetTime(tb: CFTypeRef, t: CMTime) -> i32 {
    let Some(tbo) = obj::get::<Timebase>(tb) else { return ERR_REQUIRED };
    let now = source_now(tbo);
    let mut st = lock(&tbo.st);
    st.anchor_tb = t;
    st.anchor_src = now;
    0
}
pub unsafe fn CMTimebaseSetRate(tb: CFTypeRef, rate: f64) -> i32 {
    let Some(tbo) = obj::get::<Timebase>(tb) else { return ERR_REQUIRED };
    let cur = tb_time(tbo);
    let now = source_now(tbo);
    let mut st = lock(&tbo.st);
    st.anchor_tb = cur;
    st.anchor_src = now;
    st.rate = rate;
    0
}
pub unsafe fn CMTimebaseGetRate(tb: CFTypeRef) -> f64 {
    obj::get::<Timebase>(tb).map(|t| lock(&t.st).rate).unwrap_or(0.0)
}
pub unsafe fn CMTimebaseGetEffectiveRate(tb: CFTypeRef) -> f64 {
    match obj::get::<Timebase>(tb) {
        Some(t) => {
            let r = lock(&t.st).rate;
            if t.source_tb.is_null() { r } else { r * CMTimebaseGetEffectiveRate(t.source_tb) }
        }
        None => 0.0,
    }
}
pub unsafe fn CMTimebaseSetAnchorTime(tb: CFTypeRef, tb_time_v: CMTime, src_time: CMTime) -> i32 {
    let Some(tbo) = obj::get::<Timebase>(tb) else { return ERR_REQUIRED };
    let mut st = lock(&tbo.st);
    st.anchor_tb = tb_time_v;
    st.anchor_src = src_time;
    0
}
pub unsafe fn CMTimebaseSetRateAndAnchorTime(tb: CFTypeRef, rate: f64, tb_time_v: CMTime, src_time: CMTime) -> i32 {
    let Some(tbo) = obj::get::<Timebase>(tb) else { return ERR_REQUIRED };
    let mut st = lock(&tbo.st);
    st.rate = rate;
    st.anchor_tb = tb_time_v;
    st.anchor_src = src_time;
    0
}
pub unsafe extern "C" fn CMTimebaseGetAnchorTime(tb: CFTypeRef, a: *mut CMTime, b: *mut CMTime) -> i32 {
    let Some(t) = obj::get::<Timebase>(tb) else { return ERR_REQUIRED };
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
    obj::get::<Timebase>(tb).map(|t| cf::retain(t.source_clock)).unwrap_or(std::ptr::null())
}
pub unsafe extern "C" fn CMTimebaseCopySourceTimebase(tb: CFTypeRef) -> CFTypeRef {
    obj::get::<Timebase>(tb).map(|t| cf::retain(t.source_tb)).unwrap_or(std::ptr::null())
}
/// The clock at the end of the chain of source timebases.
pub unsafe extern "C" fn CMTimebaseCopyUltimateSourceClock(tb: CFTypeRef) -> CFTypeRef {
    let Some(t) = obj::get::<Timebase>(tb) else { return std::ptr::null() };
    if t.source_clock.is_null() { CMTimebaseCopyUltimateSourceClock(t.source_tb) } else { cf::retain(t.source_clock) }
}
/// Older names of the source-clock and source-timebase queries.
pub unsafe extern "C" fn CMTimebaseCopyMasterClock(tb: CFTypeRef) -> CFTypeRef {
    CMTimebaseCopySourceClock(tb)
}
pub unsafe extern "C" fn CMTimebaseCopyMasterTimebase(tb: CFTypeRef) -> CFTypeRef {
    CMTimebaseCopySourceTimebase(tb)
}

// ---- CMSimpleQueue
pub unsafe extern "C" fn CMSimpleQueueGetTypeID() -> usize {
    Kind::SimpleQueue.type_id()
}
pub unsafe extern "C" fn CMSimpleQueueCreate(_a: CFTypeRef, cap: i32, out: *mut CFTypeRef) -> i32 {
    if out.is_null() {
        return ERR_REQUIRED;
    }
    if cap < 0 {
        return -12772;
    }
    *out = obj::new(Kind::SimpleQueue, Queue { cap: cap as usize, items: Mutex::new(Default::default()) });
    0
}
pub unsafe extern "C" fn CMSimpleQueueEnqueue(q: CFTypeRef, elem: usize) -> i32 {
    let Some(qq) = obj::get::<Queue>(q) else { return ERR_REQUIRED };
    let mut g = lock(&qq.items);
    if g.len() >= qq.cap {
        return -12773;
    }
    g.push_back(elem);
    0
}
pub unsafe extern "C" fn CMSimpleQueueDequeue(q: CFTypeRef) -> usize {
    obj::get::<Queue>(q).and_then(|qq| lock(&qq.items).pop_front()).unwrap_or(0)
}
pub unsafe extern "C" fn CMSimpleQueueGetHead(q: CFTypeRef) -> usize {
    obj::get::<Queue>(q).and_then(|qq| lock(&qq.items).front().copied()).unwrap_or(0)
}
pub unsafe extern "C" fn CMSimpleQueueReset(q: CFTypeRef) -> i32 {
    match obj::get::<Queue>(q) {
        Some(qq) => {
            lock(&qq.items).clear();
            0
        }
        None => ERR_REQUIRED,
    }
}
pub unsafe extern "C" fn CMSimpleQueueGetCapacity(q: CFTypeRef) -> i32 {
    obj::get::<Queue>(q).map(|qq| qq.cap as i32).unwrap_or(0)
}
pub unsafe extern "C" fn CMSimpleQueueGetCount(q: CFTypeRef) -> i32 {
    obj::get::<Queue>(q).map(|qq| lock(&qq.items).len() as i32).unwrap_or(0)
}
pub unsafe fn CMSimpleQueueGetFullness(q: CFTypeRef) -> f32 {
    obj::get::<Queue>(q).map(|qq| if qq.cap == 0 { 1.0 } else { lock(&qq.items).len() as f32 / qq.cap as f32 }).unwrap_or(0.0)
}

obuntu_bridge_audio::by_value! {
    obuntu_cmclock_get_time: big |a| { unsafe { let x = a.int() as CFTypeRef; a.ret_val(CMClockGetTime(x)); } }
    obuntu_cmclock_convert_host_time_to_system_units: |a| { unsafe { let x = a.val::<CMTime>(); a.ret_int(CMClockConvertHostTimeToSystemUnits(x) as u64); } }
    obuntu_cmclock_make_host_time_from_system_units: big |a| { unsafe { let x = a.int(); a.ret_val(CMClockMakeHostTimeFromSystemUnits(x)); } }
    obuntu_cmtimebase_get_time: big |a| { unsafe { let x = a.int() as CFTypeRef; a.ret_val(CMTimebaseGetTime(x)); } }
    obuntu_cmtimebase_get_time_with_time_scale: big |a| { unsafe { let (x, y, z) = (a.int() as CFTypeRef, a.int() as i32, a.int() as u32); a.ret_val(CMTimebaseGetTimeWithTimeScale(x, y, z)); } }
    obuntu_cmtimebase_set_time: |a| { unsafe { let (x, y) = (a.int() as CFTypeRef, a.val::<CMTime>()); a.ret_int(CMTimebaseSetTime(x, y) as u32 as u64); } }
    obuntu_cmtimebase_set_rate: |a| { unsafe { let (x, y) = (a.int() as CFTypeRef, a.f64()); a.ret_int(CMTimebaseSetRate(x, y) as u32 as u64); } }
    obuntu_cmtimebase_get_rate: |a| { unsafe { let x = a.int() as CFTypeRef; a.ret_f64(&[CMTimebaseGetRate(x)]); } }
    obuntu_cmtimebase_get_effective_rate: |a| { unsafe { let x = a.int() as CFTypeRef; a.ret_f64(&[CMTimebaseGetEffectiveRate(x)]); } }
    obuntu_cmtimebase_set_anchor_time: |a| { unsafe { let (x, y, z) = (a.int() as CFTypeRef, a.val::<CMTime>(), a.val::<CMTime>()); a.ret_int(CMTimebaseSetAnchorTime(x, y, z) as u32 as u64); } }
    obuntu_cmtimebase_set_rate_and_anchor_time: |a| { unsafe { let (x, y, z, w) = (a.int() as CFTypeRef, a.f64(), a.val::<CMTime>(), a.val::<CMTime>()); a.ret_int(CMTimebaseSetRateAndAnchorTime(x, y, z, w) as u32 as u64); } }
    obuntu_cmsimplequeue_get_fullness: |a| { let q = a.int() as CFTypeRef; a.ret_f32(unsafe { CMSimpleQueueGetFullness(q) }); }
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let entries: &[(&'static str, *const ())] = &[
        ("_CMClockGetHostTimeClock", CMClockGetHostTimeClock as *const ()),
        ("_CMClockGetTypeID", CMClockGetTypeID as *const ()),
        ("_CMClockGetAnchorTime", CMClockGetAnchorTime as *const ()),
        ("_CMTimebaseCreateWithSourceClock", CMTimebaseCreateWithSourceClock as *const ()),
        ("_CMTimebaseCreateWithSourceTimebase", CMTimebaseCreateWithSourceTimebase as *const ()),
        ("_CMTimebaseGetTypeID", CMTimebaseGetTypeID as *const ()),
        ("_CMTimebaseGetAnchorTime", CMTimebaseGetAnchorTime as *const ()),
        ("_CMTimebaseCopySourceClock", CMTimebaseCopySourceClock as *const ()),
        ("_CMTimebaseCopySourceTimebase", CMTimebaseCopySourceTimebase as *const ()),
        ("_CMTimebaseCopyMasterClock", CMTimebaseCopyMasterClock as *const ()),
        ("_CMTimebaseCopyMasterTimebase", CMTimebaseCopyMasterTimebase as *const ()),
        ("_CMTimebaseCopyUltimateSourceClock", CMTimebaseCopyUltimateSourceClock as *const ()),
        ("_CMSimpleQueueGetTypeID", CMSimpleQueueGetTypeID as *const ()),
        ("_CMSimpleQueueCreate", CMSimpleQueueCreate as *const ()),
        ("_CMSimpleQueueEnqueue", CMSimpleQueueEnqueue as *const ()),
        ("_CMSimpleQueueDequeue", CMSimpleQueueDequeue as *const ()),
        ("_CMSimpleQueueGetHead", CMSimpleQueueGetHead as *const ()),
        ("_CMSimpleQueueReset", CMSimpleQueueReset as *const ()),
        ("_CMSimpleQueueGetCapacity", CMSimpleQueueGetCapacity as *const ()),
        ("_CMSimpleQueueGetCount", CMSimpleQueueGetCount as *const ()),
    ];
    syms.extend(entries.iter().map(|&(name, f)| (name, f as usize)));
    syms.insert("_CMClockGetTime", swift_entry_addr!(obuntu_cmclock_get_time));
    syms.insert("_CMClockConvertHostTimeToSystemUnits", swift_entry_addr!(obuntu_cmclock_convert_host_time_to_system_units));
    syms.insert("_CMClockMakeHostTimeFromSystemUnits", swift_entry_addr!(obuntu_cmclock_make_host_time_from_system_units));
    syms.insert("_CMTimebaseGetTime", swift_entry_addr!(obuntu_cmtimebase_get_time));
    syms.insert("_CMTimebaseGetTimeWithTimeScale", swift_entry_addr!(obuntu_cmtimebase_get_time_with_time_scale));
    syms.insert("_CMTimebaseSetTime", swift_entry_addr!(obuntu_cmtimebase_set_time));
    syms.insert("_CMTimebaseSetRate", swift_entry_addr!(obuntu_cmtimebase_set_rate));
    syms.insert("_CMTimebaseGetRate", swift_entry_addr!(obuntu_cmtimebase_get_rate));
    syms.insert("_CMTimebaseGetEffectiveRate", swift_entry_addr!(obuntu_cmtimebase_get_effective_rate));
    syms.insert("_CMTimebaseSetAnchorTime", swift_entry_addr!(obuntu_cmtimebase_set_anchor_time));
    syms.insert("_CMTimebaseSetRateAndAnchorTime", swift_entry_addr!(obuntu_cmtimebase_set_rate_and_anchor_time));
    syms.insert("_CMSimpleQueueGetFullness", swift_entry_addr!(obuntu_cmsimplequeue_get_fullness));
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
