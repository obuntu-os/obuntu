//! Additional Foundation, AppKit, MapKit, Photos, QuartzCore, SkyLight, and Accessibility
//! C functions & string constants imported by Mac apps.

#![allow(non_snake_case, dead_code)]

use crate::frameworks::corefoundation::cf::{bridge, CFTypeRef};
use crate::frameworks::coregraphics::cg::geom::{CGPoint, CGRect, CGSize};
use crate::frameworks::objc;
use std::collections::BTreeMap;
use std::ffi::{c_char, c_void, CStr};
use std::sync::{Mutex, OnceLock};

fn cell(name: &'static str) -> u64 {
    static CELLS: OnceLock<Mutex<BTreeMap<&'static str, u64>>> = OnceLock::new();
    let m = CELLS.get_or_init(|| Mutex::new(BTreeMap::new()));
    let mut g = m.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(&addr) = g.get(name) {
        return addr;
    }
    let s = bridge::str_immortal(name) as u64;
    let boxed: &'static mut u64 = Box::leak(Box::new(s));
    let addr = boxed as *mut u64 as u64;
    g.insert(name, addr);
    addr
}

static PH_IMAGE_MANAGER_MAX_SIZE: CGSize = CGSize { width: -1.0, height: -1.0 };

#[repr(C)]
struct MKCoordinateRegion {
    lat: f64,
    lon: f64,
    lat_delta: f64,
    lon_delta: f64,
}
unsafe extern "C" fn mk_coord_region_with_distance(lat: f64, lon: f64, lat_meters: f64, lon_meters: f64) -> MKCoordinateRegion {
    const METERS_PER_DEG_LAT: f64 = 111_320.0;
    let lat_delta = (lat_meters / METERS_PER_DEG_LAT).abs();
    let cos_lat = lat.to_radians().cos().abs().max(0.01);
    let lon_delta = (lon_meters / (METERS_PER_DEG_LAT * cos_lat)).abs();
    MKCoordinateRegion { lat, lon, lat_delta, lon_delta }
}

unsafe extern "C" fn ns_divide_rect(in_rect: CGRect, slice: *mut CGRect, rem: *mut CGRect, amount: f64, edge: u32) {
    let mut s = in_rect;
    let mut r = in_rect;
    match edge {
        0 => { // NSMinXEdge
            let a = amount.clamp(0.0, in_rect.size.width);
            s.size.width = a;
            r.origin.x = in_rect.origin.x + a;
            r.size.width = in_rect.size.width - a;
        }
        1 => { // NSMinYEdge
            let a = amount.clamp(0.0, in_rect.size.height);
            s.size.height = a;
            r.origin.y = in_rect.origin.y + a;
            r.size.height = in_rect.size.height - a;
        }
        2 => { // NSMaxXEdge
            let a = amount.clamp(0.0, in_rect.size.width);
            r.size.width = in_rect.size.width - a;
            s.origin.x = in_rect.origin.x + r.size.width;
            s.size.width = a;
        }
        _ => { // NSMaxYEdge
            let a = amount.clamp(0.0, in_rect.size.height);
            r.size.height = in_rect.size.height - a;
            s.origin.y = in_rect.origin.y + r.size.height;
            s.size.height = a;
        }
    }
    if !slice.is_null() { *slice = s; }
    if !rem.is_null() { *rem = r; }
}

#[repr(C)]
struct NSRange { location: usize, length: usize }
unsafe extern "C" fn ns_range_from_string(s: u64) -> NSRange {
    let text = bridge::str_text(s as CFTypeRef).unwrap_or_default();
    let nums: Vec<usize> = text
        .split(|c: char| !c.is_ascii_digit())
        .filter(|p| !p.is_empty())
        .filter_map(|p| p.parse::<usize>().ok())
        .collect();
    NSRange {
        location: nums.first().copied().unwrap_or(0),
        length: nums.get(1).copied().unwrap_or(0),
    }
}

unsafe extern "C" fn ns_protocol_from_string(s: u64) -> u64 {
    let text = bridge::str_text(s as CFTypeRef).unwrap_or_default();
    let Ok(cs) = std::ffi::CString::new(text) else { return 0 };
    if let Some(a) = objc::resolve("_objc_getProtocol") {
        let f: unsafe extern "C" fn(*const c_char) -> u64 = std::mem::transmute(a);
        return f(cs.as_ptr());
    }
    0
}

unsafe extern "C" fn ns_decimal_string(dcm: *const u8, _locale: u64) -> u64 {
    if dcm.is_null() {
        return objc::push_autorelease(bridge::str_new("0", false) as u64);
    }
    // NSDecimal: byte 0 = exponent (i8), bitfield word 1 = length (4 bits) + isNegative (1 bit), mantissa = 8x u16 at +4
    let exp = *(dcm as *const i8) as i32;
    let flags = *(dcm.add(1) as *const u8);
    let len = (flags & 0x0f) as usize;
    let neg = (flags & 0x10) != 0;
    if len == 0 {
        return objc::push_autorelease(bridge::str_new("0", false) as u64);
    }
    let mut val = 0u128;
    for i in (0..len.min(8)).rev() {
        let limb = *(dcm.add(4 + i * 2) as *const u16) as u128;
        val = (val << 16) | limb;
    }
    let mut s = val.to_string();
    if exp < 0 {
        let shift = (-exp) as usize;
        if s.len() <= shift {
            let pad = "0".repeat(shift - s.len());
            s = format!("0.{pad}{s}");
        } else {
            let split = s.len() - shift;
            s.insert(split, '.');
        }
    } else if exp > 0 {
        s.push_str(&"0".repeat(exp as usize));
    }
    if neg { s.insert(0, '-'); }
    objc::push_autorelease(bridge::str_new(&s, false) as u64)
}

/// Full Objective-C `@encode` type parser for `NSGetSizeAndAlignment`.
unsafe extern "C" fn ns_get_size_and_alignment(mut typ: *const c_char, sizep: *mut usize, alignp: *mut usize) -> *const c_char {
    if typ.is_null() {
        if !sizep.is_null() { *sizep = 0; }
        if !alignp.is_null() { *alignp = 1; }
        return typ;
    }
    // Skip qualifiers (r, n, N, o, O, R, V)
    while matches!(*typ as u8, b'r' | b'n' | b'N' | b'o' | b'O' | b'R' | b'V') {
        typ = typ.add(1);
    }
    let b = *typ as u8;
    let (sz, al, next) = match b {
        b'c' | b'C' | b'B' => (1usize, 1usize, typ.add(1)),
        b's' | b'S' => (2, 2, typ.add(1)),
        b'i' | b'I' | b'f' => (4, 4, typ.add(1)),
        b'l' | b'L' | b'q' | b'Q' | b'd' | b'*' | b'@' | b'#' | b':' => {
            let mut n = typ.add(1);
            if b == b'@' && *n as u8 == b'?' { n = n.add(1); }
            (8, 8, n)
        }
        b'v' => (0, 1, typ.add(1)),
        b'^' => {
            let mut sub_sz = 0usize;
            let mut sub_al = 1usize;
            let n = ns_get_size_and_alignment(typ.add(1), &mut sub_sz, &mut sub_al);
            (8, 8, n)
        }
        b'[' => {
            let mut p = typ.add(1);
            let mut count = 0usize;
            while (*p as u8).is_ascii_digit() {
                count = count * 10 + ((*p as u8) - b'0') as usize;
                p = p.add(1);
            }
            let mut esz = 0usize;
            let mut eal = 1usize;
            let mut n = ns_get_size_and_alignment(p, &mut esz, &mut eal);
            if *n as u8 == b']' { n = n.add(1); }
            (esz.saturating_mul(count), eal, n)
        }
        b'{' | b'(' => {
            let close = if b == b'{' { b'}' } else { b')' };
            let is_union = b == b'(';
            let mut p = typ.add(1);
            while *p != 0 && *p as u8 != b'=' && *p as u8 != close { p = p.add(1); }
            let mut total = 0usize;
            let mut max_al = 1usize;
            if *p as u8 == b'=' {
                p = p.add(1);
                while *p != 0 && *p as u8 != close {
                    if *p as u8 == b'"' {
                        p = p.add(1);
                        while *p != 0 && *p as u8 != b'"' { p = p.add(1); }
                        if *p as u8 == b'"' { p = p.add(1); }
                    }
                    let mut fsz = 0usize;
                    let mut fal = 1usize;
                    p = ns_get_size_and_alignment(p, &mut fsz, &mut fal);
                    max_al = max_al.max(fal);
                    if is_union {
                        total = total.max(fsz);
                    } else {
                        total = (total + fal - 1) & !(fal - 1);
                        total += fsz;
                    }
                }
            }
            if *p as u8 == close { p = p.add(1); }
            total = (total + max_al - 1) & !(max_al - 1);
            (total, max_al, p)
        }
        _ => (8, 8, if b == 0 { typ } else { typ.add(1) }),
    };
    if !sizep.is_null() { *sizep = sz; }
    if !alignp.is_null() { *alignp = al; }
    next
}

unsafe extern "C" fn ns_is_controller_marker(_obj: u64) -> u8 { 0 }
unsafe extern "C" fn ns_draw_three_part_image(_frame: CGRect, _s: u64, _c: u64, _e: u64, _vert: u8, _op: usize, _alpha: f64, _flip: u8) {}
unsafe extern "C" fn ns_show_animation_effect(_eff: usize, _pt: CGPoint, _sz: CGSize, _del: u64, _sel: u64, _ctx: *mut c_void) {}
unsafe extern "C" fn ns_extension_main(_argc: i32, _argv: *const *const c_char) -> i32 { 0 }
unsafe extern "C" fn set_front_process(_psn: *const c_void) -> i32 { 0 }
unsafe extern "C" fn ax_ui_element_get_window(_el: CFTypeRef, out_wid: *mut u32) -> i32 {
    if !out_wid.is_null() { *out_wid = 1; }
    0
}
unsafe extern "C" fn sls_get_display_link(_cid: u32, _did: u32) -> u64 { 0 }

pub fn resolve(name: &str) -> Option<u64> {
    let n = name.strip_prefix('_').unwrap_or(name);
    let p: *const () = match n {
        "MKCoordinateRegionMakeWithDistance" => mk_coord_region_with_distance as *const (),
        "NSDivideRect" => ns_divide_rect as *const (),
        "NSRangeFromString" => ns_range_from_string as *const (),
        "NSProtocolFromString" => ns_protocol_from_string as *const (),
        "NSDecimalString" => ns_decimal_string as *const (),
        "NSGetSizeAndAlignment" => ns_get_size_and_alignment as *const (),
        "NSIsControllerMarker" => ns_is_controller_marker as *const (),
        "NSDrawThreePartImage" => ns_draw_three_part_image as *const (),
        "NSShowAnimationEffect" => ns_show_animation_effect as *const (),
        "NSExtensionMain" => ns_extension_main as *const (),
        "SetFrontProcess" => set_front_process as *const (),
        "_AXUIElementGetWindow" => ax_ui_element_get_window as *const (),
        "SLSGetDisplayLink" => sls_get_display_link as *const (),
        "PHImageManagerMaximumSize" => return Some(&raw const PH_IMAGE_MANAGER_MAX_SIZE as u64),
        // String constant cells
        "NSContentObjectBinding" => return Some(cell("contentObject")),
        "NSFileHandleOperationException" => return Some(cell("NSFileHandleOperationException")),
        "NSHiddenBinding" => return Some(cell("hidden")),
        "NSImageColorSyncProfileData" => return Some(cell("NSImageColorSyncProfileData")),
        "NSImageGamma" => return Some(cell("NSImageGamma")),
        "NSImageInterlaced" => return Some(cell("NSImageInterlaced")),
        "NSImageProgressive" => return Some(cell("NSImageProgressive")),
        "NSImageNameEnterFullScreenTemplate" => return Some(cell("NSEnterFullScreenTemplate")),
        "NSImageNameStatusAvailable" => return Some(cell("NSStatusAvailable")),
        "NSImageNameStatusNone" => return Some(cell("NSStatusNone")),
        "NSImageNameStatusPartiallyAvailable" => return Some(cell("NSStatusPartiallyAvailable")),
        "NSImageNameStatusUnavailable" => return Some(cell("NSStatusUnavailable")),
        "NSImageNameTouchBarPauseTemplate" => return Some(cell("NSTouchBarPauseTemplate")),
        "NSImageNameTouchBarPlayPauseTemplate" => return Some(cell("NSTouchBarPlayPauseTemplate")),
        "NSImageNameTouchBarPlayTemplate" => return Some(cell("NSTouchBarPlayTemplate")),
        "NSMultipleUnderlyingErrorsKey" => return Some(cell("NSMultipleUnderlyingErrorsKey")),
        "NSPasteboardTypePDF" => return Some(cell("com.adobe.pdf")),
        "NSProgressFileOperationKindCopying" => return Some(cell("NSProgressFileOperationKindCopying")),
        "NSScrollViewDidEndLiveScrollNotification" => return Some(cell("NSScrollViewDidEndLiveScrollNotification")),
        "NSStringTransformStripDiacritics" => return Some(cell("Any-Latin; Latin-ASCII; [:Nonspacing Mark:] Remove")),
        "NSTextColorBinding" => return Some(cell("textColor")),
        "NSURLVolumeIdentifierKey" => return Some(cell("NSURLVolumeIdentifierKey")),
        "NSValueBinding" => return Some(cell("value")),
        "PDFAnnotationSubtypeText" => return Some(cell("Text")),
        "UTTypeTIFF" => return Some(cell("public.tiff")),
        "kCATruncationEnd" => return Some(cell("end")),
        _ => return None,
    };
    Some(p as u64)
}
