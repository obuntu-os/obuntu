//! CMTime / CMTimeRange (CMTime.h, CMTimeRange.h): 24- and 48-byte structs passed by value.

#![allow(non_snake_case, dead_code, clippy::missing_safety_doc)]

use crate::frameworks::audio::consts;
use crate::frameworks::corefoundation::cf::{self, bridge, CFTypeRef};

pub const VALID: u32 = 1;
pub const ROUNDED: u32 = 2;
pub const POS_INF: u32 = 4;
pub const NEG_INF: u32 = 8;
pub const INDEFINITE: u32 = 16;
const IMPLIED_MASK: u32 = POS_INF | NEG_INF | INDEFINITE;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CMTime {
    pub value: i64,
    pub timescale: i32,
    pub flags: u32,
    pub epoch: i64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CMTimeRange {
    pub start: CMTime,
    pub duration: CMTime,
}

pub const INVALID: CMTime = CMTime { value: 0, timescale: 0, flags: 0, epoch: 0 };
pub const ZERO: CMTime = CMTime { value: 0, timescale: 1, flags: VALID, epoch: 0 };
pub const INDEF: CMTime = CMTime { value: 0, timescale: 0, flags: VALID | INDEFINITE, epoch: 0 };
pub const PINF: CMTime = CMTime { value: 0, timescale: 0, flags: VALID | POS_INF, epoch: 0 };
pub const NINF: CMTime = CMTime { value: 0, timescale: 0, flags: VALID | NEG_INF, epoch: 0 };

impl CMTime {
    pub fn new(value: i64, timescale: i32) -> CMTime {
        CMTime { value, timescale, flags: VALID, epoch: 0 }
    }
    pub fn is_valid(&self) -> bool {
        self.flags & VALID != 0
    }
    pub fn is_numeric(&self) -> bool {
        self.flags & (VALID | IMPLIED_MASK) == VALID
    }
    pub fn seconds(&self) -> f64 {
        if !self.is_valid() {
            return f64::NAN;
        }
        if self.flags & POS_INF != 0 {
            return f64::INFINITY;
        }
        if self.flags & NEG_INF != 0 {
            return f64::NEG_INFINITY;
        }
        if self.flags & INDEFINITE != 0 || self.timescale <= 0 {
            return f64::NAN;
        }
        self.value as f64 / self.timescale as f64
    }
}

fn gcd(a: i64, b: i64) -> i64 {
    let (mut a, mut b) = (a.abs(), b.abs());
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a
}
fn lcm(a: i32, b: i32) -> i64 {
    let g = gcd(a as i64, b as i64).max(1);
    a as i64 / g * b as i64
}

pub extern "C" fn CMTimeMake(value: i64, timescale: i32) -> CMTime {
    CMTime::new(value, timescale)
}
pub extern "C" fn CMTimeMakeWithEpoch(value: i64, timescale: i32, epoch: i64) -> CMTime {
    CMTime { value, timescale, flags: VALID, epoch }
}
pub extern "C" fn CMTimeMakeWithSeconds(seconds: f64, preferred: i32) -> CMTime {
    if seconds.is_nan() {
        return INDEF;
    }
    if seconds.is_infinite() {
        return if seconds > 0.0 { PINF } else { NINF };
    }
    if preferred <= 0 {
        return INVALID;
    }
    let mut scale = preferred as i64;
    let mut v = seconds * scale as f64;
    let mut flags = VALID;
    // keep the value inside i64 by lowering the timescale (and flag rounding)
    while v.abs() >= 9.2e18 && scale > 1 {
        scale /= 2;
        v = seconds * scale as f64;
        flags |= ROUNDED;
    }
    if v.abs() >= 9.2e18 {
        return if seconds > 0.0 { PINF } else { NINF };
    }
    let r = v.round();
    if (r - v).abs() > 1e-9 {
        flags |= ROUNDED;
    }
    CMTime { value: r as i64, timescale: scale as i32, flags, epoch: 0 }
}
pub extern "C" fn CMTimeGetSeconds(t: CMTime) -> f64 {
    t.seconds()
}

fn special_result(a: CMTime, b: CMTime, sub: bool) -> Option<CMTime> {
    if !a.is_valid() || !b.is_valid() {
        return Some(INVALID);
    }
    let b_flags = if sub {
        // negate infinities
        let mut f = b.flags;
        if b.flags & POS_INF != 0 {
            f = (f & !POS_INF) | NEG_INF;
        } else if b.flags & NEG_INF != 0 {
            f = (f & !NEG_INF) | POS_INF;
        }
        f
    } else {
        b.flags
    };
    let ai = a.flags & IMPLIED_MASK;
    let bi = b_flags & IMPLIED_MASK;
    if ai == 0 && bi == 0 {
        return None;
    }
    if (ai & INDEFINITE != 0) || (bi & INDEFINITE != 0) {
        return Some(INDEF);
    }
    if ai != 0 && bi != 0 && ai != bi {
        return Some(INVALID);
    }
    Some(if ai != 0 { CMTime { value: 0, timescale: 0, flags: VALID | ai, epoch: 0 } } else { CMTime { value: 0, timescale: 0, flags: VALID | bi, epoch: 0 } })
}

fn add_sub(a: CMTime, b: CMTime, sub: bool) -> CMTime {
    if let Some(r) = special_result(a, b, sub) {
        return r;
    }
    let (av, bv) = (a.value, if sub { -b.value } else { b.value });
    if a.timescale == b.timescale {
        return match av.checked_add(bv) {
            Some(v) => CMTime { value: v, timescale: a.timescale, flags: VALID | ((a.flags | b.flags) & ROUNDED), epoch: a.epoch },
            None => if av > 0 { PINF } else { NINF },
        };
    }
    let ts = lcm(a.timescale, b.timescale);
    let mut flags = VALID | ((a.flags | b.flags) & ROUNDED);
    let (mut scale, mut x, mut y) = (ts, av as i128 * (ts / a.timescale as i64) as i128, bv as i128 * (ts / b.timescale as i64) as i128);
    // too large for i32 timescale: reduce
    while scale > i32::MAX as i64 {
        scale = scale / 2 + 1;
        x = av as i128 * scale as i128 / a.timescale as i128;
        y = bv as i128 * scale as i128 / b.timescale as i128;
        flags |= ROUNDED;
    }
    let sum = x + y;
    if sum > i64::MAX as i128 || sum < i64::MIN as i128 {
        return if sum > 0 { PINF } else { NINF };
    }
    CMTime { value: sum as i64, timescale: scale as i32, flags, epoch: a.epoch }
}
pub extern "C" fn CMTimeAdd(a: CMTime, b: CMTime) -> CMTime {
    add_sub(a, b, false)
}
pub extern "C" fn CMTimeSubtract(a: CMTime, b: CMTime) -> CMTime {
    add_sub(a, b, true)
}
pub extern "C" fn CMTimeMultiply(t: CMTime, m: i32) -> CMTime {
    if !t.is_valid() {
        return INVALID;
    }
    if !t.is_numeric() {
        return t;
    }
    match t.value.checked_mul(m as i64) {
        Some(v) => CMTime { value: v, ..t },
        None => if (t.value > 0) == (m > 0) { PINF } else { NINF },
    }
}
pub extern "C" fn CMTimeMultiplyByFloat64(t: CMTime, m: f64) -> CMTime {
    if !t.is_valid() {
        return INVALID;
    }
    if !t.is_numeric() {
        return t;
    }
    CMTimeMakeWithSeconds(t.seconds() * m, t.timescale.max(1)).with_epoch(t.epoch)
}
impl CMTime {
    fn with_epoch(mut self, e: i64) -> CMTime {
        self.epoch = e;
        self
    }
}
pub extern "C" fn CMTimeMultiplyByRatio(t: CMTime, m: i32, d: i32) -> CMTime {
    if !t.is_valid() || d == 0 {
        return INVALID;
    }
    if !t.is_numeric() {
        return t;
    }
    let v = t.value as i128 * m as i128;
    CMTime { value: (v / d as i128) as i64, timescale: t.timescale, flags: VALID | if v % d as i128 != 0 { ROUNDED } else { 0 }, epoch: t.epoch }
}

fn rank(t: &CMTime) -> i32 {
    if t.flags & NEG_INF != 0 {
        -2
    } else if t.flags & POS_INF != 0 {
        2
    } else if t.flags & INDEFINITE != 0 {
        3
    } else {
        0
    }
}
pub extern "C" fn CMTimeCompare(a: CMTime, b: CMTime) -> i32 {
    if !a.is_valid() || !b.is_valid() {
        return 0;
    }
    let (ra, rb) = (rank(&a), rank(&b));
    if ra != 0 || rb != 0 {
        return (ra - rb).signum();
    }
    if a.epoch != b.epoch {
        return (a.epoch - b.epoch).signum() as i32;
    }
    let l = a.value as i128 * b.timescale as i128;
    let r = b.value as i128 * a.timescale as i128;
    (l > r) as i32 - (l < r) as i32
}
pub extern "C" fn CMTimeMinimum(a: CMTime, b: CMTime) -> CMTime {
    if CMTimeCompare(a, b) <= 0 { a } else { b }
}
pub extern "C" fn CMTimeMaximum(a: CMTime, b: CMTime) -> CMTime {
    if CMTimeCompare(a, b) >= 0 { a } else { b }
}
pub extern "C" fn CMTimeAbsoluteValue(t: CMTime) -> CMTime {
    if t.flags & NEG_INF != 0 {
        return PINF;
    }
    if t.is_numeric() && t.value < 0 {
        return CMTime { value: -t.value, ..t };
    }
    t
}
pub extern "C" fn CMTimeConvertScale(t: CMTime, scale: i32, method: u32) -> CMTime {
    if !t.is_numeric() || scale <= 0 || t.timescale <= 0 {
        return t;
    }
    let num = t.value as i128 * scale as i128;
    let den = t.timescale as i128;
    let (mut q, r) = (num.div_euclid(den), num.rem_euclid(den));
    let mut flags = t.flags;
    if r != 0 {
        flags |= ROUNDED;
        match method {
            // kCMTimeRoundingMethod_RoundHalfAwayFromZero 1, Default (=1), QuickTime 4, RoundTowardZero 2, RoundAwayFromZero 3, RoundTowardPositiveInfinity 5, RoundTowardNegativeInfinity 6
            2 => if t.value < 0 { q += 1 },
            3 => if t.value >= 0 { q += 1 },
            5 => q += 1,
            6 => {}
            _ => if r * 2 >= den { q += 1 },
        }
    }
    CMTime { value: q as i64, timescale: scale, flags, epoch: t.epoch }
}

pub extern "C" fn CMTimeCopyDescription(_a: CFTypeRef, t: CMTime) -> CFTypeRef {
    let s = if !t.is_valid() {
        "{INVALID}".to_string()
    } else if t.flags & POS_INF != 0 {
        "{+INF}".into()
    } else if t.flags & NEG_INF != 0 {
        "{-INF}".into()
    } else if t.flags & INDEFINITE != 0 {
        "{INDEFINITE}".into()
    } else {
        format!("{{{}/{} = {:.3}}}", t.value, t.timescale, t.seconds())
    };
    cf::string::from_str(&s)
}
pub extern "C" fn CMTimeShow(t: CMTime) {
    let d = CMTimeCopyDescription(std::ptr::null(), t);
    eprintln!("{}", cf::string::to_string(d).unwrap_or_default());
    cf::release(d);
}

fn key(n: &str) -> CFTypeRef {
    bridge::str_new(n, false)
}
pub extern "C" fn CMTimeCopyAsDictionary(t: CMTime, _a: CFTypeRef) -> CFTypeRef {
    let ks = [key("value"), key("timescale"), key("flags"), key("epoch")];
    let vs = [bridge::num_i64(t.value), bridge::num_i64(t.timescale as i64), bridge::num_i64(t.flags as i64), bridge::num_i64(t.epoch)];
    let d = bridge::dict_from(&ks, &vs, false);
    for k in ks.iter().chain(vs.iter()) {
        cf::release(*k);
    }
    d
}
pub extern "C" fn CMTimeMakeFromDictionary(d: CFTypeRef) -> CMTime {
    if d.is_null() {
        return INVALID;
    }
    let get = |n: &str| -> Option<i64> {
        let k = key(n);
        let v = bridge::num_as_i64(bridge::dict_get(d, k));
        cf::release(k);
        v
    };
    match (get("value"), get("timescale"), get("flags"), get("epoch")) {
        (Some(v), Some(s), Some(f), Some(e)) => CMTime { value: v, timescale: s as i32, flags: f as u32, epoch: e },
        _ => INVALID,
    }
}
pub extern "C" fn CMTimeFoldIntoRange(t: CMTime, r: CMTimeRange) -> CMTime {
    if !r.duration.is_numeric() || r.duration.value <= 0 {
        return t;
    }
    let rel = CMTimeSubtract(t, r.start);
    let d = CMTimeGetSeconds(r.duration);
    if d <= 0.0 {
        return t;
    }
    let s = CMTimeGetSeconds(rel);
    let folded = s - (s / d).floor() * d;
    CMTimeAdd(r.start, CMTimeMakeWithSeconds(folded, t.timescale.max(600)))
}

pub extern "C" fn CMTimeRangeMake(start: CMTime, duration: CMTime) -> CMTimeRange {
    CMTimeRange { start, duration }
}
pub extern "C" fn CMTimeRangeGetEnd(r: CMTimeRange) -> CMTime {
    if !r.start.is_valid() || !r.duration.is_valid() || r.duration.epoch != 0 || r.duration.value < 0 {
        return INVALID;
    }
    CMTimeAdd(r.start, r.duration)
}
pub extern "C" fn CMTimeRangeFromTimeToTime(start: CMTime, end: CMTime) -> CMTimeRange {
    CMTimeRange { start, duration: CMTimeSubtract(end, start) }
}
pub extern "C" fn CMTimeRangeContainsTime(r: CMTimeRange, t: CMTime) -> u8 {
    u8::from(CMTimeCompare(t, r.start) >= 0 && CMTimeCompare(t, CMTimeRangeGetEnd(r)) < 0)
}
pub extern "C" fn CMTimeRangeContainsTimeRange(r: CMTimeRange, o: CMTimeRange) -> u8 {
    u8::from(CMTimeCompare(o.start, r.start) >= 0 && CMTimeCompare(CMTimeRangeGetEnd(o), CMTimeRangeGetEnd(r)) <= 0)
}
pub extern "C" fn CMTimeRangeEqual(a: CMTimeRange, b: CMTimeRange) -> u8 {
    u8::from(CMTimeCompare(a.start, b.start) == 0 && CMTimeCompare(a.duration, b.duration) == 0)
}
pub extern "C" fn CMTimeRangeGetUnion(a: CMTimeRange, b: CMTimeRange) -> CMTimeRange {
    let start = CMTimeMinimum(a.start, b.start);
    let end = CMTimeMaximum(CMTimeRangeGetEnd(a), CMTimeRangeGetEnd(b));
    CMTimeRangeFromTimeToTime(start, end)
}
pub extern "C" fn CMTimeRangeGetIntersection(a: CMTimeRange, b: CMTimeRange) -> CMTimeRange {
    let start = CMTimeMaximum(a.start, b.start);
    let end = CMTimeMinimum(CMTimeRangeGetEnd(a), CMTimeRangeGetEnd(b));
    if CMTimeCompare(end, start) <= 0 {
        return CMTimeRange { start: ZERO, duration: ZERO };
    }
    CMTimeRangeFromTimeToTime(start, end)
}
pub extern "C" fn CMTimeMapTimeFromRangeToRange(t: CMTime, from: CMTimeRange, to: CMTimeRange) -> CMTime {
    let rel = CMTimeSubtract(t, from.start);
    let scaled = if CMTimeCompare(from.duration, ZERO) == 0 {
        rel
    } else {
        CMTimeMultiplyByFloat64(rel, CMTimeGetSeconds(to.duration) / CMTimeGetSeconds(from.duration))
    };
    CMTimeAdd(to.start, scaled)
}
pub extern "C" fn CMTimeRangeCopyDescription(_a: CFTypeRef, r: CMTimeRange) -> CFTypeRef {
    cf::string::from_str(&format!("{{start = {:.3}, duration = {:.3}}}", r.start.seconds(), r.duration.seconds()))
}
pub extern "C" fn CMTimeRangeShow(r: CMTimeRange) {
    eprintln!("{{start = {:.3}, duration = {:.3}}}", r.start.seconds(), r.duration.seconds());
}

fn as_bytes<T>(v: &T) -> &[u8] {
    unsafe { std::slice::from_raw_parts(v as *const T as *const u8, std::mem::size_of::<T>()) }
}

pub fn constant(n: &str) -> Option<u64> {
    Some(match n {
        "kCMTimeInvalid" => consts::data_cell(n, as_bytes(&INVALID)),
        "kCMTimeZero" => consts::data_cell(n, as_bytes(&ZERO)),
        "kCMTimeIndefinite" => consts::data_cell(n, as_bytes(&INDEF)),
        "kCMTimePositiveInfinity" => consts::data_cell(n, as_bytes(&PINF)),
        "kCMTimeNegativeInfinity" => consts::data_cell(n, as_bytes(&NINF)),
        "kCMTimeRangeInvalid" => consts::data_cell(n, as_bytes(&CMTimeRange { start: INVALID, duration: INVALID })),
        "kCMTimeRangeZero" => consts::data_cell(n, as_bytes(&CMTimeRange { start: ZERO, duration: ZERO })),
        "kCMTimeValueKey" => consts::str_cell(n, "value"),
        "kCMTimeScaleKey" => consts::str_cell(n, "timescale"),
        "kCMTimeEpochKey" => consts::str_cell(n, "epoch"),
        "kCMTimeFlagsKey" => consts::str_cell(n, "flags"),
        "kCMTimeRangeStartKey" => consts::str_cell(n, "start"),
        "kCMTimeRangeDurationKey" => consts::str_cell(n, "duration"),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn make_add_compare_convert() {
        let a = CMTimeMake(1, 3);
        let b = CMTimeMake(1, 6);
        let s = CMTimeAdd(a, b);
        assert_eq!((s.value, s.timescale), (3, 6));
        assert!((CMTimeGetSeconds(s) - 0.5).abs() < 1e-12);
        assert_eq!(CMTimeCompare(a, b), 1);
        assert_eq!(CMTimeCompare(b, a), -1);
        assert_eq!(CMTimeCompare(CMTimeMake(2, 6), a), 0);
        let d = CMTimeSubtract(a, b);
        assert_eq!((d.value, d.timescale), (1, 6));
        let c = CMTimeConvertScale(CMTimeMake(5, 3), 90000, 1);
        assert_eq!(c.value, 150000);
        let r = CMTimeConvertScale(CMTimeMake(1, 3), 10, 1);
        assert_eq!(r.value, 3);
        assert!(r.flags & ROUNDED != 0);
        let w = CMTimeMakeWithSeconds(1.5, 600);
        assert_eq!((w.value, w.timescale), (900, 600));
        assert!(CMTimeMakeWithSeconds(f64::INFINITY, 1).flags & POS_INF != 0);
        assert_eq!(CMTimeMultiply(CMTimeMake(3, 30), 4).value, 12);
        assert_eq!(CMTimeCompare(PINF, CMTimeMake(i64::MAX / 2, 1)), 1);
        assert!(!INVALID.is_valid());
        assert!(CMTimeAdd(PINF, NINF).flags & VALID == 0);
        assert_eq!(CMTimeAbsoluteValue(CMTimeMake(-5, 10)).value, 5);
    }

    #[test]
    fn ranges() {
        let r = CMTimeRangeMake(CMTimeMake(10, 1), CMTimeMake(5, 1));
        assert_eq!(CMTimeRangeGetEnd(r).value, 15);
        assert_eq!(CMTimeRangeContainsTime(r, CMTimeMake(12, 1)), 1);
        assert_eq!(CMTimeRangeContainsTime(r, CMTimeMake(15, 1)), 0);
        let o = CMTimeRangeMake(CMTimeMake(12, 1), CMTimeMake(10, 1));
        let i = CMTimeRangeGetIntersection(r, o);
        assert_eq!((i.start.value, CMTimeRangeGetEnd(i).value), (12, 15));
        let u = CMTimeRangeGetUnion(r, o);
        assert_eq!((u.start.value, CMTimeRangeGetEnd(u).value), (10, 22));
        let m = CMTimeMapTimeFromRangeToRange(CMTimeMake(12, 1), r, CMTimeRangeMake(ZERO, CMTimeMake(10, 1)));
        assert!((CMTimeGetSeconds(m) - 4.0).abs() < 1e-9);
    }

    #[test]
    fn dictionary_round_trip() {
        let t = CMTimeMake(12345, 600);
        let d = CMTimeCopyAsDictionary(t, std::ptr::null());
        assert_eq!(CMTimeMakeFromDictionary(d), t);
        cf::release(d);
    }
}
