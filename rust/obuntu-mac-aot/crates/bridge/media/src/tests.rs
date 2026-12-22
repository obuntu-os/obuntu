//! The CoreMedia C entry points as apps call them, through the registered symbols.

use crate::cv;
use crate::sample::Timing;
use crate::time::{CMTime, CMTimeRange, INVALID, ZERO};
use obuntu_bridge_audio::args::SwiftFrame;
use obuntu_bridge_audio::cf::{self, CFTypeRef};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;

pub fn syms() -> &'static HashMap<&'static str, usize> {
    static SYMS: OnceLock<HashMap<&'static str, usize>> = OnceLock::new();
    SYMS.get_or_init(|| {
        let mut syms = HashMap::new();
        obuntu_abi_darwin::register_symbols(&mut syms);
        obuntu_abi_foundation::register_symbols(&mut syms);
        obuntu_bridge_cg::register_symbols(&mut syms);
        crate::test_cv::register(&mut syms);
        crate::register_symbols(&mut syms);
        syms
    })
}

macro_rules! c {
    ($name:literal as fn($($t:ty),*) $(-> $r:ty)?) => {{
        let f: extern "C" fn($($t),*) $(-> $r)? = unsafe { std::mem::transmute(syms()[$name]) };
        f
    }};
}

fn t(v: i64, s: i32) -> CMTime {
    CMTime::new(v, s)
}

#[test]
fn time_arithmetic_through_the_intel_convention() {
    let add = c!("_CMTimeAdd" as fn(CMTime, CMTime) -> CMTime);
    let seconds = c!("_CMTimeGetSeconds" as fn(CMTime) -> f64);
    let make = c!("_CMTimeMake" as fn(i64, i32) -> CMTime);
    let range = c!("_CMTimeRangeMake" as fn(CMTime, CMTime) -> CMTimeRange);
    let contains = c!("_CMTimeRangeContainsTime" as fn(CMTimeRange, CMTime) -> u8);
    let fold = c!("_CMTimeFoldIntoRange" as fn(CMTime, CMTimeRange) -> CMTime);
    assert_eq!(add(make(1, 2), make(1, 3)), t(5, 6));
    assert_eq!(seconds(make(90, 600)), 0.15);
    assert_eq!(make(1, 0), INVALID);
    let r = range(t(10, 1), t(5, 1));
    assert_eq!((contains(r, t(14, 1)), contains(r, t(15, 1))), (1, 0));
    assert_eq!(seconds(fold(t(27, 1), r)), 12.0);
    assert_eq!(seconds(fold(t(-1, 1), r)), 14.0);
}

#[test]
fn time_arithmetic_through_the_apple_chip_convention() {
    let body = obuntu_abi_swift::swiftcc::swift_entry_body(syms()["_CMTimeSubtract"]).unwrap();
    let (a, b, mut out) = (t(7, 10), t(1, 5), INVALID);
    let mut f = SwiftFrame { arch: 1, indirect: &mut out as *mut CMTime as u64, ..Default::default() };
    f.gpr[0] = &a as *const CMTime as u64;
    f.gpr[1] = &b as *const CMTime as u64;
    body(&mut f);
    assert_eq!(out, t(5, 10));
    // A double argument and a structure result.
    let body = obuntu_abi_swift::swiftcc::swift_entry_body(syms()["_CMTimeMakeWithSeconds"]).unwrap();
    let mut f = SwiftFrame { arch: 1, indirect: &mut out as *mut CMTime as u64, ..Default::default() };
    f.gpr[0] = 600;
    f.xmm[0] = 1.5f64.to_bits();
    body(&mut f);
    assert_eq!(out, t(900, 600));
}

static FREED: AtomicUsize = AtomicUsize::new(0);
extern "C" fn free_block(refcon: usize, _p: *mut u8, size: usize) {
    assert_eq!((refcon, size), (0x55, 8));
    FREED.fetch_add(1, Ordering::SeqCst);
}
extern "C" fn allocate_block(_refcon: usize, size: usize) -> *mut u8 {
    static MEM: [u8; 8] = *b"custom!!";
    assert_eq!(size, 8);
    MEM.as_ptr() as *mut u8
}

#[test]
fn corefoundation_reference_counting_frees_block_memory_once() {
    let retain = c!("_CFRetain" as fn(CFTypeRef) -> CFTypeRef);
    let release = c!("_CFRelease" as fn(CFTypeRef));
    let type_of = c!("_CFGetTypeID" as fn(CFTypeRef) -> usize);
    let count = c!("_CFGetRetainCount" as fn(CFTypeRef) -> usize);
    let create = c!("_CMBlockBufferCreateWithMemoryBlock" as fn(CFTypeRef, *mut u8, usize, CFTypeRef, *const c_void, usize, usize, u32, *mut CFTypeRef) -> i32);
    let copy = c!("_CMBlockBufferCopyDataBytes" as fn(CFTypeRef, usize, usize, *mut u8) -> i32);
    // The SDK declares CMBlockBufferCustomBlockSource packed to 4 bytes.
    let mut source = [0u8; 28];
    source[4..12].copy_from_slice(&(allocate_block as *const () as u64).to_ne_bytes());
    source[12..20].copy_from_slice(&(free_block as *const () as u64).to_ne_bytes());
    source[20..28].copy_from_slice(&0x55u64.to_ne_bytes());
    let mut b: CFTypeRef = std::ptr::null();
    assert_eq!(create(std::ptr::null(), std::ptr::null_mut(), 8, std::ptr::null(), source.as_ptr().cast(), 2, 4, 0, &mut b), 0);
    assert_eq!(type_of(b), c!("_CMBlockBufferGetTypeID" as fn() -> usize)());
    let mut got = [0u8; 4];
    assert_eq!(copy(b, 0, 4, got.as_mut_ptr()), 0);
    assert_eq!(&got, b"stom");
    assert_eq!(retain(b), b);
    assert_eq!(count(b), 2);
    // A buffer referencing part of it keeps it alive.
    let mut part: CFTypeRef = std::ptr::null();
    let reference = c!("_CMBlockBufferCreateWithBufferReference" as fn(CFTypeRef, CFTypeRef, usize, usize, u32, *mut CFTypeRef) -> i32);
    assert_eq!(reference(std::ptr::null(), b, 1, 2, 0, &mut part), 0);
    release(b);
    release(b);
    assert_eq!(FREED.load(Ordering::SeqCst), 0);
    assert_eq!(copy(part, 0, 2, got.as_mut_ptr()), 0);
    assert_eq!(&got[..2], b"to");
    release(part);
    assert_eq!(FREED.load(Ordering::SeqCst), 1);
    // Ordinary CoreFoundation objects still work through the wrapped functions.
    let s = cf::str_new("plain");
    assert_eq!(type_of(s), c!("_CFStringGetTypeID" as fn() -> usize)());
    release(retain(s));
    assert_eq!(cf::str_text(s).as_deref(), Some("plain"));
    release(s);
}

#[test]
fn sample_buffers_carry_images_timing_and_attachments() {
    let create = c!("_CMSampleBufferCreateReadyWithImageBuffer" as fn(CFTypeRef, CFTypeRef, CFTypeRef, *const Timing, *mut CFTypeRef) -> i32);
    let describe = c!("_CMVideoFormatDescriptionCreateForImageBuffer" as fn(CFTypeRef, CFTypeRef, *mut CFTypeRef) -> i32);
    let pts = c!("_CMSampleBufferGetPresentationTimeStamp" as fn(CFTypeRef) -> CMTime);
    let image_of = c!("_CMSampleBufferGetImageBuffer" as fn(CFTypeRef) -> CFTypeRef);
    let list = c!("_CMSampleBufferGetSampleAttachmentsArray" as fn(CFTypeRef, u8) -> CFTypeRef);
    let set = c!("_CFDictionarySetValue" as fn(CFTypeRef, CFTypeRef, CFTypeRef));
    let release = c!("_CFRelease" as fn(CFTypeRef));
    let image = cv::create(64, 32, cv::PF_BGRA);
    let mut fmt: CFTypeRef = std::ptr::null();
    assert_eq!(describe(std::ptr::null(), image, &mut fmt), 0);
    let dims = c!("_CMVideoFormatDescriptionGetDimensions" as fn(CFTypeRef) -> [i32; 2]);
    assert_eq!(dims(fmt), [64, 32]);
    let timing = Timing { duration: t(1, 30), pts: t(5, 30), dts: INVALID };
    let mut s: CFTypeRef = std::ptr::null();
    assert_eq!(create(std::ptr::null(), image, fmt, &timing, &mut s), 0);
    cv::release(image);
    release(fmt);
    assert_eq!((pts(s), image_of(s)), (t(5, 30), image));
    assert!(list(s, 0).is_null());
    let first = cf::arr_get(list(s, 1), 0);
    let key = unsafe { *(syms()["_kCMSampleAttachmentKey_DisplayImmediately"] as *const CFTypeRef) };
    set(first, key, cf::num_bool(true));
    let mut copy: CFTypeRef = std::ptr::null();
    assert_eq!(c!("_CMSampleBufferCreateCopy" as fn(CFTypeRef, CFTypeRef, *mut CFTypeRef) -> i32)(std::ptr::null(), s, &mut copy), 0);
    assert!(cf::bool_of(cf::dict_get(cf::arr_get(list(copy, 0), 0), key)));
    release(copy);
    assert_eq!(c!("_CMSampleBufferInvalidate" as fn(CFTypeRef) -> i32)(s), 0);
    assert!(image_of(s).is_null());
    assert_eq!(c!("_CMSampleBufferIsValid" as fn(CFTypeRef) -> u8)(s), 0);
    release(s);
}

#[test]
fn attachments_propagate_by_mode() {
    let (a, b) = (crate::block::from_bytes(b"a"), crate::block::from_bytes(b"b"));
    let set = c!("_CMSetAttachment" as fn(CFTypeRef, CFTypeRef, CFTypeRef, u32));
    let get = c!("_CMGetAttachment" as fn(CFTypeRef, CFTypeRef, *mut u32) -> CFTypeRef);
    let (k1, k2, v) = (cf::str_new("keep"), cf::str_new("follow"), cf::num_i64(42));
    set(a, k1, v, 0);
    set(a, k2, v, 1);
    c!("_CMPropagateAttachments" as fn(CFTypeRef, CFTypeRef))(a, b);
    let mut mode = 9;
    assert!(get(b, k1, &mut mode).is_null());
    assert_eq!((cf::num_as_i64(get(b, k2, &mut mode)), mode), (Some(42), 1));
    let d = c!("_CMCopyDictionaryOfAttachments" as fn(CFTypeRef, CFTypeRef, u32) -> CFTypeRef)(std::ptr::null(), a, 0);
    assert_eq!(cf::dict_pairs(d).len(), 1);
    for p in [a, b, k1, k2, v, d] {
        cf::release(p);
    }
}

#[test]
fn timebases_run_at_their_rate() {
    let clock = c!("_CMClockGetHostTimeClock" as fn() -> CFTypeRef)();
    let mut tb: CFTypeRef = std::ptr::null();
    assert_eq!(c!("_CMTimebaseCreateWithSourceClock" as fn(CFTypeRef, CFTypeRef, *mut CFTypeRef) -> i32)(std::ptr::null(), clock, &mut tb), 0);
    let set_rate = c!("_CMTimebaseSetRate" as fn(CFTypeRef, f64) -> i32);
    let set_time = c!("_CMTimebaseSetTime" as fn(CFTypeRef, CMTime) -> i32);
    let now = c!("_CMTimebaseGetTime" as fn(CFTypeRef) -> CMTime);
    let anchored = c!("_CMTimebaseSetRateAndAnchorTime" as fn(CFTypeRef, f64, CMTime, CMTime) -> i32);
    assert_eq!(now(tb).seconds(), 0.0);
    assert_eq!(set_time(tb, t(100, 1)), 0);
    assert_eq!(now(tb).seconds(), 100.0);
    // Double speed from a known host time in the past.
    let host = c!("_CMClockGetTime" as fn(CFTypeRef) -> CMTime);
    let start = host(clock);
    assert_eq!(anchored(tb, 2.0, ZERO, t(start.value - 1_000_000_000, 1_000_000_000)), 0);
    let (before, got, after) = (host(clock), now(tb).seconds(), host(clock));
    let expect = |h: CMTime| 2.0 * ((h.value - start.value) as f64 / 1e9 + 1.0);
    assert!(got >= expect(before) - 1e-6 && got <= expect(after) + 1e-6, "{got}");
    assert_eq!(set_rate(tb, 0.0), 0);
    assert_eq!(now(tb), now(tb));
    cf::release(tb);
}
