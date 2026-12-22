//! CMTime / CMTimeRange (CMTime.h, CMTimeRange.h): 24- and 48-byte structs passed by value.


use obuntu_bridge_audio::args::swift_entry_addr;
use obuntu_bridge_audio::consts;
use std::collections::HashMap;
use obuntu_bridge_audio::cf::{self, CFTypeRef};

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

pub fn CMTimeMake(value: i64, timescale: i32) -> CMTime {
    if timescale > 0 { CMTime::new(value, timescale) } else { INVALID }
}
pub fn CMTimeMakeWithEpoch(value: i64, timescale: i32, epoch: i64) -> CMTime {
    CMTime { value, timescale, flags: VALID, epoch }
}
pub fn CMTimeMakeWithSeconds(seconds: f64, preferred: i32) -> CMTime {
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
pub fn CMTimeGetSeconds(t: CMTime) -> f64 {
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
pub fn CMTimeAdd(a: CMTime, b: CMTime) -> CMTime {
    add_sub(a, b, false)
}
pub fn CMTimeSubtract(a: CMTime, b: CMTime) -> CMTime {
    add_sub(a, b, true)
}
pub fn CMTimeMultiply(t: CMTime, m: i32) -> CMTime {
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
pub fn CMTimeMultiplyByFloat64(t: CMTime, m: f64) -> CMTime {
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
pub fn CMTimeMultiplyByRatio(t: CMTime, m: i32, d: i32) -> CMTime {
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
pub fn CMTimeCompare(a: CMTime, b: CMTime) -> i32 {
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
pub fn CMTimeMinimum(a: CMTime, b: CMTime) -> CMTime {
    if CMTimeCompare(a, b) <= 0 { a } else { b }
}
pub fn CMTimeMaximum(a: CMTime, b: CMTime) -> CMTime {
    if CMTimeCompare(a, b) >= 0 { a } else { b }
}
pub fn CMTimeAbsoluteValue(t: CMTime) -> CMTime {
    if t.flags & NEG_INF != 0 {
        return PINF;
    }
    if t.is_numeric() && t.value < 0 {
        return CMTime { value: -t.value, ..t };
    }
    t
}
pub fn CMTimeConvertScale(t: CMTime, scale: i32, method: u32) -> CMTime {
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

pub fn CMTimeCopyDescription(_a: CFTypeRef, t: CMTime) -> CFTypeRef {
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
    cf::str_new(&s)
}
pub fn CMTimeShow(t: CMTime) {
    let d = CMTimeCopyDescription(std::ptr::null(), t);
    eprintln!("{}", cf::str_text(d).unwrap_or_default());
    cf::release(d);
}

fn key(n: &str) -> CFTypeRef {
    cf::str_new(n)
}
pub fn CMTimeCopyAsDictionary(t: CMTime, _a: CFTypeRef) -> CFTypeRef {
    let ks = [key("value"), key("timescale"), key("flags"), key("epoch")];
    let vs = [cf::num_i64(t.value), cf::num_i64(t.timescale as i64), cf::num_i64(t.flags as i64), cf::num_i64(t.epoch)];
    let d = cf::dict_from(&ks, &vs);
    for k in ks.iter().chain(vs.iter()) {
        cf::release(*k);
    }
    d
}
pub fn CMTimeMakeFromDictionary(d: CFTypeRef) -> CMTime {
    if d.is_null() {
        return INVALID;
    }
    let get = |n: &str| -> Option<i64> {
        let k = key(n);
        let v = cf::num_as_i64(cf::dict_get(d, k));
        cf::release(k);
        v
    };
    match (get("value"), get("timescale"), get("flags"), get("epoch")) {
        (Some(v), Some(s), Some(f), Some(e)) => CMTime { value: v, timescale: s as i32, flags: f as u32, epoch: e },
        _ => INVALID,
    }
}
pub fn CMTimeFoldIntoRange(t: CMTime, r: CMTimeRange) -> CMTime {
    if !t.is_numeric() || !r.start.is_numeric() || !r.duration.is_numeric() || r.duration.value <= 0 {
        return t;
    }
    // Everything in one timescale, so the remainder is exact.
    let (rel, d) = (CMTimeSubtract(t, r.start), r.duration);
    let scale = lcm(rel.timescale, d.timescale) as i128;
    let folded = (rel.value as i128 * (scale / rel.timescale as i128)).rem_euclid(d.value as i128 * (scale / d.timescale as i128));
    match i32::try_from(scale) {
        Ok(scale) => CMTimeAdd(r.start, CMTime::new(folded as i64, scale)),
        Err(_) => CMTimeAdd(r.start, CMTimeMakeWithSeconds(folded as f64 / scale as f64, i32::MAX)),
    }
}

pub fn CMTimeRangeMake(start: CMTime, duration: CMTime) -> CMTimeRange {
    CMTimeRange { start, duration }
}
pub fn CMTimeRangeGetEnd(r: CMTimeRange) -> CMTime {
    if !r.start.is_valid() || !r.duration.is_valid() || r.duration.epoch != 0 || r.duration.value < 0 {
        return INVALID;
    }
    CMTimeAdd(r.start, r.duration)
}
pub fn CMTimeRangeFromTimeToTime(start: CMTime, end: CMTime) -> CMTimeRange {
    CMTimeRange { start, duration: CMTimeSubtract(end, start) }
}
pub fn CMTimeRangeContainsTime(r: CMTimeRange, t: CMTime) -> u8 {
    u8::from(CMTimeCompare(t, r.start) >= 0 && CMTimeCompare(t, CMTimeRangeGetEnd(r)) < 0)
}
pub fn CMTimeRangeContainsTimeRange(r: CMTimeRange, o: CMTimeRange) -> u8 {
    u8::from(CMTimeCompare(o.start, r.start) >= 0 && CMTimeCompare(CMTimeRangeGetEnd(o), CMTimeRangeGetEnd(r)) <= 0)
}
pub fn CMTimeRangeEqual(a: CMTimeRange, b: CMTimeRange) -> u8 {
    u8::from(CMTimeCompare(a.start, b.start) == 0 && CMTimeCompare(a.duration, b.duration) == 0)
}
pub fn CMTimeRangeGetUnion(a: CMTimeRange, b: CMTimeRange) -> CMTimeRange {
    let start = CMTimeMinimum(a.start, b.start);
    let end = CMTimeMaximum(CMTimeRangeGetEnd(a), CMTimeRangeGetEnd(b));
    CMTimeRangeFromTimeToTime(start, end)
}
pub fn CMTimeRangeGetIntersection(a: CMTimeRange, b: CMTimeRange) -> CMTimeRange {
    let start = CMTimeMaximum(a.start, b.start);
    let end = CMTimeMinimum(CMTimeRangeGetEnd(a), CMTimeRangeGetEnd(b));
    if CMTimeCompare(end, start) <= 0 {
        return CMTimeRange { start: ZERO, duration: ZERO };
    }
    CMTimeRangeFromTimeToTime(start, end)
}
pub fn CMTimeMapTimeFromRangeToRange(t: CMTime, from: CMTimeRange, to: CMTimeRange) -> CMTime {
    let rel = CMTimeSubtract(t, from.start);
    let scaled = if CMTimeCompare(from.duration, ZERO) == 0 {
        rel
    } else {
        CMTimeMultiplyByFloat64(rel, CMTimeGetSeconds(to.duration) / CMTimeGetSeconds(from.duration))
    };
    CMTimeAdd(to.start, scaled)
}
pub fn CMTimeRangeCopyDescription(_a: CFTypeRef, r: CMTimeRange) -> CFTypeRef {
    cf::str_new(&format!("{{start = {:.3}, duration = {:.3}}}", r.start.seconds(), r.duration.seconds()))
}
pub fn CMTimeRangeShow(r: CMTimeRange) {
    eprintln!("{{start = {:.3}, duration = {:.3}}}", r.start.seconds(), r.duration.seconds());
}

const STRINGS: &[(&str, &str)] = &[
    ("_kCMTimeValueKey", "value"),
    ("_kCMTimeScaleKey", "timescale"),
    ("_kCMTimeEpochKey", "epoch"),
    ("_kCMTimeFlagsKey", "flags"),
    ("_kCMTimeRangeStartKey", "start"),
    ("_kCMTimeRangeDurationKey", "duration"),
];

obuntu_bridge_audio::by_value! {
    obuntu_cmtime_make: big |a| { let (x, y) = (a.int() as i64, a.int() as i32); a.ret_val(CMTimeMake(x, y)); }
    obuntu_cmtime_make_with_epoch: big |a| { let (x, y, z) = (a.int() as i64, a.int() as i32, a.int() as i64); a.ret_val(CMTimeMakeWithEpoch(x, y, z)); }
    obuntu_cmtime_make_with_seconds: big |a| { let (x, y) = (a.f64(), a.int() as i32); a.ret_val(CMTimeMakeWithSeconds(x, y)); }
    obuntu_cmtime_get_seconds: |a| { let x = a.val::<CMTime>(); a.ret_f64(&[CMTimeGetSeconds(x)]); }
    obuntu_cmtime_add: big |a| { let (x, y) = (a.val::<CMTime>(), a.val::<CMTime>()); a.ret_val(CMTimeAdd(x, y)); }
    obuntu_cmtime_subtract: big |a| { let (x, y) = (a.val::<CMTime>(), a.val::<CMTime>()); a.ret_val(CMTimeSubtract(x, y)); }
    obuntu_cmtime_multiply: big |a| { let (x, y) = (a.val::<CMTime>(), a.int() as i32); a.ret_val(CMTimeMultiply(x, y)); }
    obuntu_cmtime_multiply_by_float64: big |a| { let (x, y) = (a.val::<CMTime>(), a.f64()); a.ret_val(CMTimeMultiplyByFloat64(x, y)); }
    obuntu_cmtime_multiply_by_ratio: big |a| { let (x, y, z) = (a.val::<CMTime>(), a.int() as i32, a.int() as i32); a.ret_val(CMTimeMultiplyByRatio(x, y, z)); }
    obuntu_cmtime_compare: |a| { let (x, y) = (a.val::<CMTime>(), a.val::<CMTime>()); a.ret_int(CMTimeCompare(x, y) as u32 as u64); }
    obuntu_cmtime_minimum: big |a| { let (x, y) = (a.val::<CMTime>(), a.val::<CMTime>()); a.ret_val(CMTimeMinimum(x, y)); }
    obuntu_cmtime_maximum: big |a| { let (x, y) = (a.val::<CMTime>(), a.val::<CMTime>()); a.ret_val(CMTimeMaximum(x, y)); }
    obuntu_cmtime_absolute_value: big |a| { let x = a.val::<CMTime>(); a.ret_val(CMTimeAbsoluteValue(x)); }
    obuntu_cmtime_convert_scale: big |a| { let (x, y, z) = (a.val::<CMTime>(), a.int() as i32, a.int() as u32); a.ret_val(CMTimeConvertScale(x, y, z)); }
    obuntu_cmtime_copy_description: |a| { let (x, y) = (a.int() as CFTypeRef, a.val::<CMTime>()); a.ret_int(CMTimeCopyDescription(x, y) as u64); }
    obuntu_cmtime_show: |a| { let x = a.val::<CMTime>(); CMTimeShow(x); }
    obuntu_cmtime_copy_as_dictionary: |a| { let (x, y) = (a.val::<CMTime>(), a.int() as CFTypeRef); a.ret_int(CMTimeCopyAsDictionary(x, y) as u64); }
    obuntu_cmtime_make_from_dictionary: big |a| { let x = a.int() as CFTypeRef; a.ret_val(CMTimeMakeFromDictionary(x)); }
    obuntu_cmtime_fold_into_range: big |a| { let (x, y) = (a.val::<CMTime>(), a.val::<CMTimeRange>()); a.ret_val(CMTimeFoldIntoRange(x, y)); }
    obuntu_cmtime_range_make: big |a| { let (x, y) = (a.val::<CMTime>(), a.val::<CMTime>()); a.ret_val(CMTimeRangeMake(x, y)); }
    obuntu_cmtime_range_get_end: big |a| { let x = a.val::<CMTimeRange>(); a.ret_val(CMTimeRangeGetEnd(x)); }
    obuntu_cmtime_range_from_time_to_time: big |a| { let (x, y) = (a.val::<CMTime>(), a.val::<CMTime>()); a.ret_val(CMTimeRangeFromTimeToTime(x, y)); }
    obuntu_cmtime_range_contains_time: |a| { let (x, y) = (a.val::<CMTimeRange>(), a.val::<CMTime>()); a.ret_int(CMTimeRangeContainsTime(x, y) as u64); }
    obuntu_cmtime_range_contains_time_range: |a| { let (x, y) = (a.val::<CMTimeRange>(), a.val::<CMTimeRange>()); a.ret_int(CMTimeRangeContainsTimeRange(x, y) as u64); }
    obuntu_cmtime_range_equal: |a| { let (x, y) = (a.val::<CMTimeRange>(), a.val::<CMTimeRange>()); a.ret_int(CMTimeRangeEqual(x, y) as u64); }
    obuntu_cmtime_range_get_union: big |a| { let (x, y) = (a.val::<CMTimeRange>(), a.val::<CMTimeRange>()); a.ret_val(CMTimeRangeGetUnion(x, y)); }
    obuntu_cmtime_range_get_intersection: big |a| { let (x, y) = (a.val::<CMTimeRange>(), a.val::<CMTimeRange>()); a.ret_val(CMTimeRangeGetIntersection(x, y)); }
    obuntu_cmtime_map_time_from_range_to_range: big |a| { let (x, y, z) = (a.val::<CMTime>(), a.val::<CMTimeRange>(), a.val::<CMTimeRange>()); a.ret_val(CMTimeMapTimeFromRangeToRange(x, y, z)); }
    obuntu_cmtime_range_copy_description: |a| { let (x, y) = (a.int() as CFTypeRef, a.val::<CMTimeRange>()); a.ret_int(CMTimeRangeCopyDescription(x, y) as u64); }
    obuntu_cmtime_range_show: |a| { let x = a.val::<CMTimeRange>(); CMTimeRangeShow(x); }
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let times = [("_kCMTimeInvalid", INVALID), ("_kCMTimeZero", ZERO), ("_kCMTimeIndefinite", INDEF), ("_kCMTimePositiveInfinity", PINF), ("_kCMTimeNegativeInfinity", NINF)];
    syms.extend(times.map(|(name, t)| (name, consts::value_cell(t))));
    syms.insert("_kCMTimeRangeInvalid", consts::value_cell(CMTimeRange { start: INVALID, duration: INVALID }));
    syms.insert("_kCMTimeRangeZero", consts::value_cell(CMTimeRange { start: ZERO, duration: ZERO }));
    consts::register_strings(syms, STRINGS);
    syms.insert("_CMTimeMake", swift_entry_addr!(obuntu_cmtime_make));
    syms.insert("_CMTimeMakeWithEpoch", swift_entry_addr!(obuntu_cmtime_make_with_epoch));
    syms.insert("_CMTimeMakeWithSeconds", swift_entry_addr!(obuntu_cmtime_make_with_seconds));
    syms.insert("_CMTimeGetSeconds", swift_entry_addr!(obuntu_cmtime_get_seconds));
    syms.insert("_CMTimeAdd", swift_entry_addr!(obuntu_cmtime_add));
    syms.insert("_CMTimeSubtract", swift_entry_addr!(obuntu_cmtime_subtract));
    syms.insert("_CMTimeMultiply", swift_entry_addr!(obuntu_cmtime_multiply));
    syms.insert("_CMTimeMultiplyByFloat64", swift_entry_addr!(obuntu_cmtime_multiply_by_float64));
    syms.insert("_CMTimeMultiplyByRatio", swift_entry_addr!(obuntu_cmtime_multiply_by_ratio));
    syms.insert("_CMTimeCompare", swift_entry_addr!(obuntu_cmtime_compare));
    syms.insert("_CMTimeMinimum", swift_entry_addr!(obuntu_cmtime_minimum));
    syms.insert("_CMTimeMaximum", swift_entry_addr!(obuntu_cmtime_maximum));
    syms.insert("_CMTimeAbsoluteValue", swift_entry_addr!(obuntu_cmtime_absolute_value));
    syms.insert("_CMTimeConvertScale", swift_entry_addr!(obuntu_cmtime_convert_scale));
    syms.insert("_CMTimeCopyDescription", swift_entry_addr!(obuntu_cmtime_copy_description));
    syms.insert("_CMTimeShow", swift_entry_addr!(obuntu_cmtime_show));
    syms.insert("_CMTimeCopyAsDictionary", swift_entry_addr!(obuntu_cmtime_copy_as_dictionary));
    syms.insert("_CMTimeMakeFromDictionary", swift_entry_addr!(obuntu_cmtime_make_from_dictionary));
    syms.insert("_CMTimeFoldIntoRange", swift_entry_addr!(obuntu_cmtime_fold_into_range));
    syms.insert("_CMTimeRangeMake", swift_entry_addr!(obuntu_cmtime_range_make));
    syms.insert("_CMTimeRangeGetEnd", swift_entry_addr!(obuntu_cmtime_range_get_end));
    syms.insert("_CMTimeRangeFromTimeToTime", swift_entry_addr!(obuntu_cmtime_range_from_time_to_time));
    syms.insert("_CMTimeRangeContainsTime", swift_entry_addr!(obuntu_cmtime_range_contains_time));
    syms.insert("_CMTimeRangeContainsTimeRange", swift_entry_addr!(obuntu_cmtime_range_contains_time_range));
    syms.insert("_CMTimeRangeEqual", swift_entry_addr!(obuntu_cmtime_range_equal));
    syms.insert("_CMTimeRangeGetUnion", swift_entry_addr!(obuntu_cmtime_range_get_union));
    syms.insert("_CMTimeRangeGetIntersection", swift_entry_addr!(obuntu_cmtime_range_get_intersection));
    syms.insert("_CMTimeMapTimeFromRangeToRange", swift_entry_addr!(obuntu_cmtime_map_time_from_range_to_range));
    syms.insert("_CMTimeRangeCopyDescription", swift_entry_addr!(obuntu_cmtime_range_copy_description));
    syms.insert("_CMTimeRangeShow", swift_entry_addr!(obuntu_cmtime_range_show));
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
