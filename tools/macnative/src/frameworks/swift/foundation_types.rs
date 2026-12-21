//! Real Darwin-ABI Swift Foundation value types (`CharacterSet`, `Locale`,
//! `TimeZone`, `Notification`, `IndexSet`, `IndexPath`) and Foundation
//! `StringProtocol` extensions (`trimmingCharacters(in:)`,
//! `components(separatedBy:)`, `addingPercentEncoding(withAllowedCharacters:)`).

#![allow(non_snake_case, dead_code)]

use super::abi::{self, rd32, rd64, wr32, wr64, wr8};
use super::{arena, demangle, desc, generic, heap, interop, metadata, overlays, protocols, stdlib};
use crate::frameworks::corefoundation::cf::bridge;
use crate::frameworks::corefoundation::cf::plist::{self, PValue, FMT_BINARY, FMT_OPENSTEP, FMT_XML};
use crate::frameworks::objc;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

// ---------------------------------------------------------------- NSNumber.decimalValue bridge

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct NsDecimal {
    header: u32,
    mantissa: [u16; 8],
}

fn decimal_from_u128(mut mag: u128, mut exp: i32, neg: bool) -> NsDecimal {
    if mag == 0 {
        return NsDecimal::default();
    }
    while mag % 10 == 0 && exp < 127 {
        mag /= 10;
        exp += 1;
    }
    let exp_i8 = exp.clamp(-128, 127) as i8;
    let mut mantissa = [0u16; 8];
    let mut len = 0u32;
    let mut rem = mag;
    for i in 0..8 {
        if rem == 0 {
            break;
        }
        mantissa[i] = (rem & 0xffff) as u16;
        rem >>= 16;
        len = (i + 1) as u32;
    }
    let header = (exp_i8 as u8 as u32) | (len << 8) | ((neg as u32) << 12) | (1 << 13);
    NsDecimal { header, mantissa }
}

fn decimal_to_regs(d: NsDecimal) -> (u64, u64, u64) {
    let mut b = [0u8; 24];
    b[0..4].copy_from_slice(&d.header.to_le_bytes());
    for i in 0..8 {
        b[4 + i * 2..6 + i * 2].copy_from_slice(&d.mantissa[i].to_le_bytes());
    }
    (
        u64::from_le_bytes(b[0..8].try_into().unwrap()),
        u64::from_le_bytes(b[8..16].try_into().unwrap()),
        u64::from_le_bytes(b[16..24].try_into().unwrap()),
    )
}

fn decimal_from_regs(w0: u64, w1: u64, w2: u64) -> NsDecimal {
    let mut b = [0u8; 24];
    b[0..8].copy_from_slice(&w0.to_le_bytes());
    b[8..16].copy_from_slice(&w1.to_le_bytes());
    b[16..24].copy_from_slice(&w2.to_le_bytes());
    let header = u32::from_le_bytes(b[0..4].try_into().unwrap());
    let mut mantissa = [0u16; 8];
    for i in 0..8 {
        mantissa[i] = u16::from_le_bytes(b[4 + i * 2..6 + i * 2].try_into().unwrap());
    }
    NsDecimal { header, mantissa }
}

fn decimal_to_string(d: NsDecimal) -> String {
    let len = ((d.header >> 8) & 0xf) as usize;
    let neg = ((d.header >> 12) & 1) != 0;
    let exp = (d.header & 0xff) as u8 as i8 as i32;
    if len == 0 {
        return if neg { "NaN".to_string() } else { "0".to_string() };
    }
    let mut mag = 0u128;
    for i in (0..len.min(8)).rev() {
        mag = (mag << 16) | (d.mantissa[i] as u128);
    }
    let digits = mag.to_string();
    let sign = if neg { "-" } else { "" };
    if exp == 0 {
        format!("{sign}{digits}")
    } else if exp > 0 {
        format!("{sign}{digits}{}", "0".repeat(exp as usize))
    } else {
        let shift = (-exp) as usize;
        if digits.len() > shift {
            let split = digits.len() - shift;
            let frac = digits[split..].trim_end_matches('0');
            if frac.is_empty() {
                format!("{sign}{}", &digits[..split])
            } else {
                format!("{sign}{}.{}", &digits[..split], frac)
            }
        } else {
            let zeros = "0".repeat(shift - digits.len());
            let frac = format!("{zeros}{digits}");
            let frac = frac.trim_end_matches('0');
            if frac.is_empty() {
                "0".to_string()
            } else {
                format!("{sign}0.{frac}")
            }
        }
    }
}

fn decimal_to_f64(d: NsDecimal) -> f64 {
    let len = ((d.header >> 8) & 0xf) as usize;
    let neg = ((d.header >> 12) & 1) != 0;
    let exp = (d.header & 0xff) as u8 as i8 as i32;
    if len == 0 {
        return if neg { f64::NAN } else { 0.0 };
    }
    let mut mag = 0u128;
    for i in (0..len.min(8)).rev() {
        mag = (mag << 16) | (d.mantissa[i] as u128);
    }
    let mut v = (mag as f64) * 10f64.powi(exp);
    if neg {
        v = -v;
    }
    v
}

extern "C" fn body_decimal_bridge_to_objc(f: &mut abi::Frame) {
    let d = decimal_from_regs(f.arg(0), f.arg(1), f.arg(2));
    let s = decimal_to_string(d);
    let cls = objc::class_by_name("NSDecimalNumber");
    let ns_s = bridge::str_new(&s, false) as u64;
    let num = if cls != 0 {
        let n = unsafe { objc::msg_send(cls, "decimalNumberWithString:", &[ns_s]) };
        interop::objc_retain(n)
    } else {
        0
    };
    interop::objc_release(ns_s);
    f.ret1(num);
}
crate::swift_entry!(obuntu_fnd_decimal_bridge_to_objc, body_decimal_bridge_to_objc);

extern "C" fn body_decimal_description(f: &mut abi::Frame) {
    let d = decimal_from_regs(f.arg(0), f.arg(1), f.arg(2));
    let (w0, w1) = stdlib::rust_to_string(&decimal_to_string(d));
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_fnd_decimal_description, body_decimal_description);

extern "C" fn body_decimal_eq(f: &mut abi::Frame) {
    let a = decimal_to_f64(decimal_from_regs(f.arg(0), f.arg(1), f.arg(2)));
    let b = decimal_to_f64(decimal_from_regs(f.arg(3), f.arg(4), f.arg(5)));
    f.ret1(u64::from(a == b));
}
crate::swift_entry!(obuntu_fnd_decimal_eq, body_decimal_eq);

extern "C" fn body_decimal_hash(f: &mut abi::Frame) {
    let hasher = f.arg(0);
    let d = decimal_from_regs(f.arg(1), f.arg(2), f.arg(3));
    if hasher != 0 {
        let v = decimal_to_f64(d);
        let bits = if v == 0.0 { 0u64 } else { v.to_bits() };
        stdlib::hasher_combine_bytes(hasher, &bits.to_le_bytes());
    }
}
crate::swift_entry!(obuntu_fnd_decimal_hash, body_decimal_hash);

extern "C" fn body_decimal_init_double(f: &mut abi::Frame) {
    let d = f64::from_bits(f.xmm[0]);
    let (w0, w1, w2) = decimal_to_regs(decimal_from_f64(d));
    f.ret = [w0, w1, w2, 0];
}
crate::swift_entry!(obuntu_fnd_decimal_init_double, body_decimal_init_double);

extern "C" fn body_decimal_init_string(f: &mut abi::Frame) {
    let s = stdlib::string_to_rust(f.arg(0), f.arg(1));
    if let Ok(v) = s.trim().parse::<f64>() {
        let (w0, w1, w2) = decimal_to_regs(decimal_from_f64(v));
        f.ret = [w0, w1, w2 & 0xffff_ffff, 0];
    } else {
        f.ret = [0, 0, 1u64 << 32, 0];
    }
}
crate::swift_entry!(obuntu_fnd_decimal_init_string, body_decimal_init_string);

fn decimal_from_f64(d: f64) -> NsDecimal {
    if !d.is_finite() {
        return NsDecimal { header: 1 << 12, mantissa: [0; 8] }; // NaN
    }
    if d == 0.0 {
        return NsDecimal::default();
    }
    let neg = d.is_sign_negative();
    let s = format!("{:.15e}", d.abs());
    let Some((mant_s, exp_s)) = s.split_once('e') else {
        return NsDecimal::default();
    };
    let e: i32 = exp_s.parse().unwrap_or(0);
    let mut mag = 0u128;
    let mut frac_digits = 0i32;
    let mut seen_dot = false;
    for b in mant_s.bytes() {
        if b == b'.' {
            seen_dot = true;
        } else if b.is_ascii_digit() {
            mag = mag * 10 + (b - b'0') as u128;
            if seen_dot {
                frac_digits += 1;
            }
        }
    }
    decimal_from_u128(mag, e - frac_digits, neg)
}

extern "C" fn nsnum_decimal_value(this: u64, _sel: u64) -> NsDecimal {
    if this == 0 {
        return NsDecimal::default();
    }
    let ty_ptr = unsafe { objc::msg_send(this, "objCType", &[]) };
    let ty_ch = if ty_ptr >= 0x10000 { abi::rd8(ty_ptr) } else { b'd' };
    match ty_ch {
        b'd' | b'f' => {
            let sel = objc::selector("doubleValue");
            let cls = objc::object_get_class(this);
            let imp = objc::lookup_imp_and_types(cls, sel).0;
            let d = if imp != 0 {
                let func: unsafe extern "C" fn(u64, u64) -> f64 = unsafe { std::mem::transmute(imp as usize) };
                unsafe { func(this, sel) }
            } else {
                0.0
            };
            decimal_from_f64(d)
        }
        b'Q' | b'L' | b'I' | b'S' | b'C' => {
            let v = unsafe { objc::msg_send(this, "unsignedLongLongValue", &[]) };
            decimal_from_u128(v as u128, 0, false)
        }
        _ => {
            let v = unsafe { objc::msg_send(this, "longLongValue", &[]) } as i64;
            decimal_from_u128(v.unsigned_abs() as u128, 0, v < 0)
        }
    }
}

fn swift_fh_fds() -> &'static Mutex<HashMap<u64, i32>> {
    static M: OnceLock<Mutex<HashMap<u64, i32>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn swift_fh_new(fd: i32) -> u64 {
    let cls = objc::class_by_name("_ObuntuSwiftFileHandle");
    let obj = unsafe { objc::msg_send(cls, "new", &[]) };
    swift_fh_fds().lock().unwrap().insert(obj, fd);
    interop::objc_autorelease(obj)
}

fn swift_fh_open(path_str: &str, read: bool, write: bool, err_out: u64) -> u64 {
    let mut opts = std::fs::OpenOptions::new();
    opts.read(read).write(write);
    match opts.open(path_str) {
        Ok(f) => {
            use std::os::unix::io::IntoRawFd;
            swift_fh_new(f.into_raw_fd())
        }
        Err(_) => {
            if err_out >= 0x10000 {
                let ns_err = objc::class_by_name("NSError");
                let dom = bridge::str_new("NSCocoaErrorDomain", false) as u64;
                let e = unsafe { objc::msg_send(ns_err, "errorWithDomain:code:userInfo:", &[dom, 4, 0]) };
                interop::objc_release(dom);
                wr64(err_out, e);
            }
            0
        }
    }
}

fn fh_path_from_url(url: u64) -> String {
    if url == 0 {
        return String::new();
    }
    let p = unsafe { objc::msg_send(url, "path", &[]) };
    if p != 0 { overlays::nsstring_to_rust(p) } else { String::new() }
}

extern "C" fn sfh_fd(this: u64, _cmd: u64) -> u64 {
    swift_fh_fds().lock().unwrap().get(&this).copied().unwrap_or(-1) as i64 as u64
}
extern "C" fn sfh_read_all(this: u64, _cmd: u64) -> u64 {
    let fd = unsafe { objc::msg_send(this, "fileDescriptor", &[]) } as i32;
    let mut buf = Vec::new();
    if fd >= 0 {
        extern "C" { fn read(fd: i32, buf: *mut u8, n: usize) -> isize; }
        let mut tmp = [0u8; 4096];
        loop {
            let n = unsafe { read(fd, tmp.as_mut_ptr(), tmp.len()) };
            if n <= 0 { break; }
            buf.extend_from_slice(&tmp[..n as usize]);
        }
    }
    interop::objc_autorelease(bridge::data_new(&buf, false) as u64)
}
extern "C" fn sfh_read_n(this: u64, _cmd: u64, len: u64) -> u64 {
    let fd = unsafe { objc::msg_send(this, "fileDescriptor", &[]) } as i32;
    let mut buf = vec![0u8; (len as usize).min(64 << 20)];
    if fd >= 0 && !buf.is_empty() {
        extern "C" { fn read(fd: i32, buf: *mut u8, n: usize) -> isize; }
        let got = unsafe { read(fd, buf.as_mut_ptr(), buf.len()) }.max(0) as usize;
        buf.truncate(got);
    } else {
        buf.clear();
    }
    interop::objc_autorelease(bridge::data_new(&buf, false) as u64)
}
extern "C" fn sfh_write(this: u64, _cmd: u64, data: u64) {
    let fd = unsafe { objc::msg_send(this, "fileDescriptor", &[]) } as i32;
    if fd >= 0 && data != 0 {
        let b = bridge::data_bytes(data as _).unwrap_or_default();
        if !b.is_empty() {
            extern "C" { fn write(fd: i32, buf: *const u8, n: usize) -> isize; }
            unsafe { write(fd, b.as_ptr(), b.len()) };
        }
    }
}
extern "C" fn sfh_close(this: u64, _cmd: u64) {
    if let Some(fd) = swift_fh_fds().lock().unwrap().remove(&this) {
        if fd > 2 {
            extern "C" { fn close(fd: i32) -> i32; }
            unsafe { close(fd) };
        }
    }
}
extern "C" fn sfh_for_updating_url(_c: u64, _cmd: u64, url: u64, err: u64) -> u64 {
    swift_fh_open(&fh_path_from_url(url), true, true, err)
}
extern "C" fn sfh_for_writing_url(_c: u64, _cmd: u64, url: u64, err: u64) -> u64 {
    swift_fh_open(&fh_path_from_url(url), false, true, err)
}
extern "C" fn sfh_for_reading_url(_c: u64, _cmd: u64, url: u64, err: u64) -> u64 {
    swift_fh_open(&fh_path_from_url(url), true, false, err)
}
extern "C" fn sfh_for_updating_path(_c: u64, _cmd: u64, path: u64) -> u64 {
    let s = if path != 0 { overlays::nsstring_to_rust(path) } else { String::new() };
    swift_fh_open(&s, true, true, 0)
}
extern "C" fn sfh_for_writing_path(_c: u64, _cmd: u64, path: u64) -> u64 {
    let s = if path != 0 { overlays::nsstring_to_rust(path) } else { String::new() };
    swift_fh_open(&s, false, true, 0)
}
extern "C" fn sfh_seek_end(this: u64, _cmd: u64) -> u64 {
    extern "C" { fn lseek(fd: i32, off: i64, whence: i32) -> i64; }
    let fd = unsafe { objc::msg_send(this, "fileDescriptor", &[]) } as i32;
    if fd >= 0 { unsafe { lseek(fd, 0, 2) }.max(0) as u64 } else { 0 }
}
extern "C" fn sfh_seek_end_err(this: u64, _cmd: u64, off_out: u64, _err: u64) -> u64 {
    let pos = sfh_seek_end(this, 0);
    if off_out >= 0x10000 { wr64(off_out, pos); }
    1
}
extern "C" fn sfh_seek_to(this: u64, _cmd: u64, off: u64) {
    extern "C" { fn lseek(fd: i32, off: i64, whence: i32) -> i64; }
    let fd = unsafe { objc::msg_send(this, "fileDescriptor", &[]) } as i32;
    if fd >= 0 { unsafe { lseek(fd, off as i64, 0) }; }
}
extern "C" fn sfh_seek_to_err(this: u64, _cmd: u64, off: u64, _err: u64) -> u64 {
    sfh_seek_to(this, 0, off);
    1
}
extern "C" fn sfh_offset(this: u64, _cmd: u64) -> u64 {
    extern "C" { fn lseek(fd: i32, off: i64, whence: i32) -> i64; }
    let fd = unsafe { objc::msg_send(this, "fileDescriptor", &[]) } as i32;
    if fd >= 0 { unsafe { lseek(fd, 0, 1) }.max(0) as u64 } else { 0 }
}
extern "C" fn sfh_get_offset_err(this: u64, _cmd: u64, off_out: u64, _err: u64) -> u64 {
    let pos = sfh_offset(this, 0);
    if off_out >= 0x10000 { wr64(off_out, pos); }
    1
}
extern "C" fn sfh_write_err(this: u64, _cmd: u64, data: u64, _err: u64) -> u64 {
    unsafe { objc::msg_send(this, "writeData:", &[data]) };
    1
}
extern "C" fn sfh_close_err(this: u64, _cmd: u64, _err: u64) -> u64 {
    unsafe { objc::msg_send(this, "closeFile", &[]) };
    1
}
extern "C" fn sfh_sync(this: u64, _cmd: u64) {
    extern "C" { fn fsync(fd: i32) -> i32; }
    let fd = unsafe { objc::msg_send(this, "fileDescriptor", &[]) } as i32;
    if fd >= 0 { unsafe { fsync(fd) }; }
}
extern "C" fn sfh_sync_err(this: u64, _cmd: u64, _err: u64) -> u64 {
    sfh_sync(this, 0);
    1
}
extern "C" fn sfh_truncate(this: u64, _cmd: u64, off: u64) {
    extern "C" { fn ftruncate(fd: i32, len: i64) -> i32; }
    let fd = unsafe { objc::msg_send(this, "fileDescriptor", &[]) } as i32;
    if fd >= 0 { unsafe { ftruncate(fd, off as i64) }; }
}
extern "C" fn sfh_truncate_err(this: u64, _cmd: u64, off: u64, _err: u64) -> u64 {
    sfh_truncate(this, 0, off);
    1
}
extern "C" fn sfh_read_end_err(this: u64, _cmd: u64, _err: u64) -> u64 {
    unsafe { objc::msg_send(this, "readDataToEndOfFile", &[]) }
}
extern "C" fn sfh_read_upto_err(this: u64, _cmd: u64, len: u64, _err: u64) -> u64 {
    unsafe { objc::msg_send(this, "readDataOfLength:", &[len]) }
}

extern "C" fn body_fh_write_contents_of(f: &mut abi::Frame) {
    let this = f.self_;
    let ptr = f.arg(0);
    let md = f.arg(1);
    let wt = f.arg(2);
    if this != 0 {
        let bytes = super::cryptokit::extract_bytes(ptr, md, wt);
        if !bytes.is_empty() {
            let ns_data = bridge::data_new(&bytes, false) as u64;
            unsafe { objc::msg_send(this, "writeData:", &[ns_data]) };
            interop::objc_release(ns_data);
        }
    }
    f.error = 0;
}
crate::swift_entry!(obuntu_fnd_fh_write_contents_of, body_fh_write_contents_of);

extern "C" fn body_fh_read_upto(f: &mut abi::Frame) {
    let this = f.self_;
    let count = (f.arg(0) as i64).max(0) as u64;
    f.error = 0;
    if this == 0 {
        let (w0, w1) = overlays::DATA_NIL;
        f.ret2(w0, w1);
        return;
    }
    let ns_data = unsafe { objc::msg_send(this, "readDataOfLength:", &[count]) };
    if ns_data == 0 {
        let (w0, w1) = overlays::DATA_NIL;
        f.ret2(w0, w1);
        return;
    }
    let bytes = overlays::ns_data_bytes(ns_data);
    if bytes.is_empty() {
        let (w0, w1) = overlays::DATA_NIL;
        f.ret2(w0, w1);
    } else {
        let (w0, w1) = overlays::data_from_bytes(&bytes);
        f.ret2(w0, w1);
    }
}
crate::swift_entry!(obuntu_fnd_fh_read_upto, body_fh_read_upto);

extern "C" fn body_fh_seek_to_end(f: &mut abi::Frame) {
    let this = f.self_;
    f.error = 0;
    let pos = if this != 0 {
        unsafe { objc::msg_send(this, "seekToEndOfFile", &[]) }
    } else {
        0
    };
    f.ret1(pos);
}
crate::swift_entry!(obuntu_fnd_fh_seek_to_end, body_fh_seek_to_end);

pub fn ensure() {
    static INIT: OnceLock<()> = OnceLock::new();
    INIT.get_or_init(|| {
        let ns_num = objc::class_by_name("NSNumber");
        if ns_num != 0 {
            objc::add_method(
                ns_num,
                "decimalValue",
                nsnum_decimal_value as *const () as u64,
                "{NSDecimal=I[8S]}@:",
                false,
            );
        }
        let ns_fh = objc::class_by_name("NSFileHandle");
        if ns_fh != 0 {
            let sub = objc::define_class("_ObuntuSwiftFileHandle", ns_fh, 0);
            objc::replace_method(sub, "fileDescriptor", sfh_fd as *const () as u64, "i@:", false);
            objc::replace_method(sub, "readDataToEndOfFile", sfh_read_all as *const () as u64, "@@:", false);
            objc::replace_method(sub, "readDataOfLength:", sfh_read_n as *const () as u64, "@@:Q", false);
            objc::replace_method(sub, "writeData:", sfh_write as *const () as u64, "v@:@", false);
            objc::replace_method(sub, "closeFile", sfh_close as *const () as u64, "v@:", false);
            objc::add_method(ns_fh, "fileHandleForUpdatingURL:error:", sfh_for_updating_url as *const () as u64, "@@:@^@", true);
            objc::add_method(ns_fh, "fileHandleForWritingToURL:error:", sfh_for_writing_url as *const () as u64, "@@:@^@", true);
            objc::add_method(ns_fh, "fileHandleForReadingFromURL:error:", sfh_for_reading_url as *const () as u64, "@@:@^@", true);
            objc::add_method(ns_fh, "fileHandleForUpdatingAtPath:", sfh_for_updating_path as *const () as u64, "@@:@", true);
            objc::add_method(ns_fh, "fileHandleForWritingAtPath:", sfh_for_writing_path as *const () as u64, "@@:@", true);
            objc::add_method(ns_fh, "seekToEndOfFile", sfh_seek_end as *const () as u64, "Q@:", false);
            objc::add_method(ns_fh, "seekToEndReturningOffset:error:", sfh_seek_end_err as *const () as u64, "B@:^Q^@", false);
            objc::add_method(ns_fh, "seekToFileOffset:", sfh_seek_to as *const () as u64, "v@:Q", false);
            objc::add_method(ns_fh, "seekToOffset:error:", sfh_seek_to_err as *const () as u64, "B@:Q^@", false);
            objc::add_method(ns_fh, "offsetInFile", sfh_offset as *const () as u64, "Q@:", false);
            objc::add_method(ns_fh, "getOffset:error:", sfh_get_offset_err as *const () as u64, "B@:^Q^@", false);
            objc::add_method(ns_fh, "writeData:error:", sfh_write_err as *const () as u64, "B@:@^@", false);
            objc::add_method(ns_fh, "closeAndReturnError:", sfh_close_err as *const () as u64, "B@:^@", false);
            objc::add_method(ns_fh, "synchronizeFile", sfh_sync as *const () as u64, "v@:", false);
            objc::add_method(ns_fh, "synchronizeAndReturnError:", sfh_sync_err as *const () as u64, "B@:^@", false);
            objc::add_method(ns_fh, "truncateFileAtOffset:", sfh_truncate as *const () as u64, "v@:Q", false);
            objc::add_method(ns_fh, "truncateAtOffset:error:", sfh_truncate_err as *const () as u64, "B@:Q^@", false);
            objc::add_method(ns_fh, "readDataToEndOfFileAndReturnError:", sfh_read_end_err as *const () as u64, "@@:^@", false);
            objc::add_method(ns_fh, "readDataUpToLength:error:", sfh_read_upto_err as *const () as u64, "@@:Q^@", false);
        }
    });
}

// ---------------------------------------------------------------- CharacterSet

#[derive(Clone, Debug)]
struct CharSetData {
    chars: HashSet<char>,
    inverted: bool,
    preset: Option<&'static str>,
}

impl CharSetData {
    fn contains(&self, c: char) -> bool {
        let base = match self.preset {
            Some("whitespaces") => c == ' ' || c == '\t' || c.is_whitespace() && !matches!(c, '\n' | '\r' | '\u{000B}' | '\u{000C}' | '\u{0085}' | '\u{2028}' | '\u{2029}'),
            Some("newlines") => matches!(c, '\n' | '\r' | '\u{000B}' | '\u{000C}' | '\u{0085}' | '\u{2028}' | '\u{2029}'),
            Some("whitespacesAndNewlines") => c.is_whitespace(),
            Some("decimalDigits") => c.is_ascii_digit() || c.is_numeric(),
            Some("letters") => c.is_alphabetic(),
            Some("lowercaseLetters") => c.is_lowercase(),
            Some("uppercaseLetters") => c.is_uppercase(),
            Some("alphanumerics") => c.is_alphanumeric(),
            Some("controlCharacters") => c.is_control(),
            Some("urlHostAllowed") => c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_' | '~' | '!' | '$' | '&' | '\'' | '(' | ')' | '*' | '+' | ',' | ';' | '=' | '[' | ']' | ':'),
            Some("urlPathAllowed") => c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_' | '~' | '!' | '$' | '&' | '\'' | '(' | ')' | '*' | '+' | ',' | ';' | '=' | ':' | '@' | '/'),
            Some("urlQueryAllowed") => c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_' | '~' | '!' | '$' | '&' | '\'' | '(' | ')' | '*' | '+' | ',' | ';' | '=' | ':' | '@' | '/' | '?'),
            _ => false,
        } || self.chars.contains(&c);
        if self.inverted { !base } else { base }
    }
}

fn charsets() -> &'static Mutex<HashMap<u64, CharSetData>> {
    static M: OnceLock<Mutex<HashMap<u64, CharSetData>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn new_charset(data: CharSetData) -> u64 {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    charsets().lock().unwrap().insert(id, data);
    id
}

fn get_charset(ptr: u64) -> CharSetData {
    if ptr == 0 {
        return CharSetData { chars: HashSet::new(), inverted: false, preset: None };
    }
    let id = rd64(ptr);
    charsets()
        .lock()
        .unwrap()
        .get(&id)
        .cloned()
        .unwrap_or_else(|| CharSetData { chars: HashSet::new(), inverted: false, preset: None })
}

fn write_charset(f: &mut abi::Frame, data: CharSetData) {
    let id = new_charset(data);
    if f.indirect != 0 {
        wr64(f.indirect, id);
    }
    f.ret1(id);
}

macro_rules! cs_preset {
    ($fn_name:ident, $sym_name:ident, $preset:expr) => {
        extern "C" fn $fn_name(f: &mut abi::Frame) {
            write_charset(f, CharSetData { chars: HashSet::new(), inverted: false, preset: Some($preset) });
        }
        crate::swift_entry!($sym_name, $fn_name);
    };
}

cs_preset!(body_cs_ws, obuntu_fnd_cs_ws, "whitespaces");
cs_preset!(body_cs_nl, obuntu_fnd_cs_nl, "newlines");
cs_preset!(body_cs_wsnl, obuntu_fnd_cs_wsnl, "whitespacesAndNewlines");
cs_preset!(body_cs_digits, obuntu_fnd_cs_digits, "decimalDigits");
cs_preset!(body_cs_letters, obuntu_fnd_cs_letters, "letters");
cs_preset!(body_cs_lower, obuntu_fnd_cs_lower, "lowercaseLetters");
cs_preset!(body_cs_upper, obuntu_fnd_cs_upper, "uppercaseLetters");
cs_preset!(body_cs_alnum, obuntu_fnd_cs_alnum, "alphanumerics");
cs_preset!(body_cs_ctrl, obuntu_fnd_cs_ctrl, "controlCharacters");
cs_preset!(body_cs_url_host, obuntu_fnd_cs_url_host, "urlHostAllowed");
cs_preset!(body_cs_url_path, obuntu_fnd_cs_url_path, "urlPathAllowed");
cs_preset!(body_cs_url_query, obuntu_fnd_cs_url_query, "urlQueryAllowed");

extern "C" fn body_cs_chars_in_str(f: &mut abi::Frame) {
    let s = stdlib::string_to_rust(f.arg(0), f.arg(1));
    write_charset(f, CharSetData { chars: s.chars().collect(), inverted: false, preset: None });
}
crate::swift_entry!(obuntu_fnd_cs_chars_in_str, body_cs_chars_in_str);

extern "C" fn body_cs_chars_in_range(f: &mut abi::Frame) {
    let lo = f.arg(0) as u32;
    let hi = f.arg(1) as u32;
    let mut chars = HashSet::new();
    for v in lo..=hi.min(lo.saturating_add(65536)) {
        if let Some(c) = char::from_u32(v) {
            chars.insert(c);
        }
    }
    write_charset(f, CharSetData { chars, inverted: false, preset: None });
}
crate::swift_entry!(obuntu_fnd_cs_chars_in_range, body_cs_chars_in_range);

extern "C" fn body_cs_inverted(f: &mut abi::Frame) {
    let mut cs = get_charset(f.self_);
    cs.inverted = !cs.inverted;
    write_charset(f, cs);
}
crate::swift_entry!(obuntu_fnd_cs_inverted, body_cs_inverted);

extern "C" fn body_cs_union(f: &mut abi::Frame) {
    let mut a = get_charset(f.self_);
    let b = get_charset(f.arg(0));
    a.chars.extend(b.chars);
    if a.preset.is_none() {
        a.preset = b.preset;
    }
    write_charset(f, a);
}
crate::swift_entry!(obuntu_fnd_cs_union, body_cs_union);

extern "C" fn body_cs_form_union(f: &mut abi::Frame) {
    if f.self_ == 0 {
        return;
    }
    let mut a = get_charset(f.self_);
    let b = get_charset(f.arg(0));
    a.chars.extend(b.chars);
    if a.preset.is_none() {
        a.preset = b.preset;
    }
    let id = new_charset(a);
    wr64(f.self_, id);
}
crate::swift_entry!(obuntu_fnd_cs_form_union, body_cs_form_union);

extern "C" fn body_cs_subtracting(f: &mut abi::Frame) {
    let mut a = get_charset(f.self_);
    let b = get_charset(f.arg(0));
    for c in &b.chars {
        a.chars.remove(c);
    }
    write_charset(f, a);
}
crate::swift_entry!(obuntu_fnd_cs_subtracting, body_cs_subtracting);

extern "C" fn body_cs_insert_chars(f: &mut abi::Frame) {
    if f.self_ == 0 {
        return;
    }
    let s = stdlib::string_to_rust(f.arg(0), f.arg(1));
    let mut a = get_charset(f.self_);
    a.chars.extend(s.chars());
    wr64(f.self_, new_charset(a));
}
crate::swift_entry!(obuntu_fnd_cs_insert_chars, body_cs_insert_chars);

extern "C" fn body_cs_remove_chars(f: &mut abi::Frame) {
    if f.self_ == 0 {
        return;
    }
    let s = stdlib::string_to_rust(f.arg(0), f.arg(1));
    let mut a = get_charset(f.self_);
    for c in s.chars() {
        a.chars.remove(&c);
    }
    wr64(f.self_, new_charset(a));
}
crate::swift_entry!(obuntu_fnd_cs_remove_chars, body_cs_remove_chars);

extern "C" fn body_cs_remove_scalar(f: &mut abi::Frame) {
    let sc = f.arg(0) as u32;
    let Some(c) = char::from_u32(sc) else {
        f.ret1(0x11_0000); // Optional<Unicode.Scalar>.none
        return;
    };
    let mut a = get_charset(f.self_);
    let existed = a.chars.remove(&c);
    if f.self_ != 0 {
        wr64(f.self_, new_charset(a));
    }
    f.ret1(if existed { sc as u64 } else { 0x11_0000 });
}
crate::swift_entry!(obuntu_fnd_cs_remove_scalar, body_cs_remove_scalar);

extern "C" fn body_cs_contains(f: &mut abi::Frame) {
    let sc = f.arg(0) as u32;
    let cs = get_charset(f.self_);
    let ok = char::from_u32(sc).map(|c| cs.contains(c)).unwrap_or(false);
    f.ret1(u64::from(ok));
}
crate::swift_entry!(obuntu_fnd_cs_contains, body_cs_contains);

extern "C" fn body_cs_bridge_objc(f: &mut abi::Frame) {
    let cs = get_charset(f.self_);
    let cls = objc::class_by_name("NSCharacterSet");
    let ns = match cs.preset {
        Some("whitespaces") => unsafe { objc::msg_send(cls, "whitespaceCharacterSet", &[]) },
        Some("newlines") => unsafe { objc::msg_send(cls, "newlineCharacterSet", &[]) },
        Some("whitespacesAndNewlines") => unsafe { objc::msg_send(cls, "whitespaceAndNewlineCharacterSet", &[]) },
        Some("decimalDigits") => unsafe { objc::msg_send(cls, "decimalDigitCharacterSet", &[]) },
        Some("letters") => unsafe { objc::msg_send(cls, "letterCharacterSet", &[]) },
        Some("alphanumerics") => unsafe { objc::msg_send(cls, "alphanumericCharacterSet", &[]) },
        _ => {
            let s: String = cs.chars.iter().collect();
            let ns_s = crate::frameworks::corefoundation::cf::bridge::str_new(&s, false) as u64;
            unsafe { objc::msg_send(cls, "characterSetWithCharactersInString:", &[ns_s]) }
        }
    };
    f.ret1(interop::objc_retain(ns));
}
crate::swift_entry!(obuntu_fnd_cs_bridge_objc, body_cs_bridge_objc);

// StringProtocol.trimmingCharacters(in:)
extern "C" fn body_strproto_trimming(f: &mut abi::Frame) {
    let cs = get_charset(f.arg(0));
    let s = if f.self_ != 0 {
        stdlib::string_to_rust(rd64(f.self_), rd64(f.self_ + 8))
    } else {
        String::new()
    };
    let trimmed = s.trim_matches(|c| cs.contains(c));
    let (w0, w1) = stdlib::rust_to_string(trimmed);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_strproto_trimming, body_strproto_trimming);

// StringProtocol.components(separatedBy: CharacterSet) -> [String]
extern "C" fn body_strproto_components_cs(f: &mut abi::Frame) {
    let cs = get_charset(f.arg(0));
    let s = if f.self_ != 0 {
        stdlib::string_to_rust(rd64(f.self_), rd64(f.self_ + 8))
    } else {
        String::new()
    };
    let parts: Vec<&str> = s.split(|c| cs.contains(c)).collect();
    let (storage, base) = stdlib::alloc_array_storage(stdlib::md_string(), parts.len(), parts.len());
    for (i, part) in parts.iter().enumerate() {
        let (w0, w1) = stdlib::rust_to_string(part);
        wr64(base + (i as u64) * 16, w0);
        wr64(base + (i as u64) * 16 + 8, w1);
    }
    f.ret1(storage);
}
crate::swift_entry!(obuntu_strproto_components_cs, body_strproto_components_cs);

// StringProtocol.addingPercentEncoding(withAllowedCharacters:) -> String?
extern "C" fn body_strproto_percent_encode(f: &mut abi::Frame) {
    let cs = get_charset(f.arg(0));
    let s = if f.self_ != 0 {
        stdlib::string_to_rust(rd64(f.self_), rd64(f.self_ + 8))
    } else {
        String::new()
    };
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if cs.contains(ch) {
            out.push(ch);
        } else {
            let mut buf = [0u8; 4];
            for &b in ch.encode_utf8(&mut buf).as_bytes() {
                out.push_str(&format!("%{:02X}", b));
            }
        }
    }
    let (w0, w1) = stdlib::rust_to_string(&out);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_strproto_percent_encode, body_strproto_percent_encode);

// ---------------------------------------------------------------- Locale

fn locales() -> &'static Mutex<HashMap<u64, String>> {
    static M: OnceLock<Mutex<HashMap<u64, String>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn system_locale_id() -> String {
    let raw = std::env::var("LC_ALL")
        .or_else(|_| std::env::var("LANG"))
        .unwrap_or_else(|_| "en_US".to_string());
    let base = raw.split('.').next().unwrap_or("en_US");
    if base.is_empty() || base == "C" || base == "POSIX" {
        "en_US".to_string()
    } else {
        base.to_string()
    }
}

fn new_locale(id_str: String) -> u64 {
    let h = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    locales().lock().unwrap().insert(h, id_str);
    h
}

fn get_locale(ptr: u64) -> String {
    if ptr == 0 {
        return system_locale_id();
    }
    let h = rd64(ptr);
    locales().lock().unwrap().get(&h).cloned().unwrap_or_else(system_locale_id)
}

/// A `Locale` value for the user's current locale.
pub fn current_locale_handle() -> u64 {
    new_locale(system_locale_id())
}

extern "C" fn body_locale_current(f: &mut abi::Frame) {
    let h = new_locale(system_locale_id());
    if f.indirect != 0 { wr64(f.indirect, h); }
    f.ret1(h);
}
crate::swift_entry!(obuntu_fnd_locale_current, body_locale_current);

extern "C" fn body_locale_init_id(f: &mut abi::Frame) {
    let id = stdlib::string_to_rust(f.arg(0), f.arg(1));
    let h = new_locale(id);
    if f.indirect != 0 { wr64(f.indirect, h); }
    f.ret1(h);
}
crate::swift_entry!(obuntu_fnd_locale_init_id, body_locale_init_id);

extern "C" fn body_locale_identifier(f: &mut abi::Frame) {
    let id = get_locale(f.self_);
    let (w0, w1) = stdlib::rust_to_string(&id);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_fnd_locale_identifier, body_locale_identifier);

extern "C" fn body_locale_lang_code(f: &mut abi::Frame) {
    let id = get_locale(f.self_);
    let code = id.split(&['_', '-'][..]).next().unwrap_or("en");
    let (w0, w1) = stdlib::rust_to_string(code);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_fnd_locale_lang_code, body_locale_lang_code);

extern "C" fn body_locale_currency(f: &mut abi::Frame) {
    let id = get_locale(f.self_);
    let sym = if id.ends_with("GB") { "£" } else if id.ends_with("DE") || id.ends_with("FR") { "€" } else { "$" };
    let (w0, w1) = stdlib::rust_to_string(sym);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_fnd_locale_currency, body_locale_currency);

extern "C" fn body_locale_pref_langs(f: &mut abi::Frame) {
    let id = system_locale_id().replace('_', "-");
    let (storage, base) = stdlib::alloc_array_storage(stdlib::md_string(), 1, 1);
    let (w0, w1) = stdlib::rust_to_string(&id);
    wr64(base, w0);
    wr64(base + 8, w1);
    f.ret1(storage);
}
crate::swift_entry!(obuntu_fnd_locale_pref_langs, body_locale_pref_langs);

extern "C" fn body_locale_eq(f: &mut abi::Frame) {
    let eq = get_locale(f.arg(0)) == get_locale(f.arg(1));
    f.ret1(u64::from(eq));
}
crate::swift_entry!(obuntu_fnd_locale_eq, body_locale_eq);

extern "C" fn body_locale_canonical(f: &mut abi::Frame) {
    let s = stdlib::string_to_rust(f.arg(0), f.arg(1)).replace('_', "-");
    let (w0, w1) = stdlib::rust_to_string(&s);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_fnd_locale_canonical, body_locale_canonical);

extern "C" fn body_locale_bridge(f: &mut abi::Frame) {
    let id = get_locale(f.self_);
    let cls = objc::class_by_name("NSLocale");
    let ns_s = crate::frameworks::corefoundation::cf::bridge::str_new(&id, false) as u64;
    let obj = unsafe { objc::msg_send(cls, "localeWithLocaleIdentifier:", &[ns_s]) };
    f.ret1(interop::objc_retain(obj));
}
crate::swift_entry!(obuntu_fnd_locale_bridge, body_locale_bridge);

extern "C" fn body_locale_region(f: &mut abi::Frame) {
    let id = get_locale(f.self_);
    let reg = id.split(&['_', '-'][..]).nth(1).unwrap_or("US").to_string();
    let h = new_locale(reg);
    if f.indirect != 0 {
        wr64(f.indirect, h);
        wr8(f.indirect + 64, 0); // Optional.some for 64B resilient struct
    }
    f.ret1(h);
}
crate::swift_entry!(obuntu_fnd_locale_region, body_locale_region);

extern "C" fn body_locale_language(f: &mut abi::Frame) {
    let id = get_locale(f.self_);
    let h = new_locale(id);
    if f.indirect != 0 {
        wr64(f.indirect, h);
    }
    f.ret1(h);
}
crate::swift_entry!(obuntu_fnd_locale_language, body_locale_language);

extern "C" fn body_locale_language_code(f: &mut abi::Frame) {
    let id = get_locale(f.self_);
    let code = id.split(&['_', '-'][..]).next().unwrap_or("en").to_lowercase();
    let h = new_locale(code);
    if f.indirect != 0 {
        wr64(f.indirect, h);
        wr8(f.indirect + 64, 0); // Optional.some for 64B resilient struct
    }
    f.ret1(h);
}
crate::swift_entry!(obuntu_fnd_locale_language_code, body_locale_language_code);

fn make_resilient_locale_array(md_sym: &str, codes: &[&str]) -> u64 {
    let elem_md = super::meta_synth::resolve(md_sym).unwrap_or(0);
    let stride = if elem_md != 0 { metadata::stride_of(elem_md) } else { 64 };
    let (storage, base) = stdlib::alloc_array_storage(elem_md, codes.len(), codes.len());
    for (i, code) in codes.iter().enumerate() {
        let h = new_locale((*code).to_string());
        wr64(base + (i as u64) * (stride as u64), h);
    }
    storage
}

extern "C" fn body_locale_iso_lang_codes(f: &mut abi::Frame) {
    const CODES: &[&str] = &[
        "en", "fr", "de", "es", "it", "pt", "nl", "sv", "no", "da", "fi",
        "pl", "cs", "ru", "uk", "tr", "ar", "he", "hi", "th", "vi", "id",
        "ja", "ko", "zh",
    ];
    f.ret1(make_resilient_locale_array("_$s10Foundation6LocaleV12LanguageCodeVN", CODES));
}
crate::swift_entry!(obuntu_fnd_locale_iso_lang_codes, body_locale_iso_lang_codes);

extern "C" fn body_locale_iso_regions(f: &mut abi::Frame) {
    const REGIONS: &[&str] = &[
        "US", "GB", "CA", "AU", "NZ", "IE", "DE", "FR", "ES", "IT", "PT",
        "NL", "BE", "CH", "AT", "SE", "NO", "DK", "FI", "PL", "CZ", "BR",
        "MX", "IN", "JP", "KR", "CN", "TW", "HK", "SG",
    ];
    f.ret1(make_resilient_locale_array("_$s10Foundation6LocaleV6RegionVN", REGIONS));
}
crate::swift_entry!(obuntu_fnd_locale_iso_regions, body_locale_iso_regions);

extern "C" fn body_locale_sub_regions(f: &mut abi::Frame) {
    f.ret1(stdlib::empty_array_storage());
}
crate::swift_entry!(obuntu_fnd_locale_sub_regions, body_locale_sub_regions);

extern "C" fn body_locale_localized_string(f: &mut abi::Frame) {
    let code = stdlib::string_to_rust(f.arg(0), f.arg(1));
    let label = match code.as_str() {
        "en" => "English",
        "fr" => "French",
        "de" => "German",
        "es" => "Spanish",
        "it" => "Italian",
        "pt" => "Portuguese",
        "ja" => "Japanese",
        "ko" => "Korean",
        "zh" => "Chinese",
        "US" => "United States",
        "GB" => "United Kingdom",
        "CA" => "Canada",
        "AU" => "Australia",
        "DE" => "Germany",
        "FR" => "France",
        "JP" => "Japan",
        _ => code.as_str(),
    };
    let (w0, w1) = stdlib::rust_to_string(label);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_fnd_locale_localized_string, body_locale_localized_string);

// ---------------------------------------------------------------- TimeZone

fn timezones() -> &'static Mutex<HashMap<u64, (String, i64)>> {
    static M: OnceLock<Mutex<HashMap<u64, (String, i64)>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn system_tz() -> (String, i64) {
    let name = std::fs::read_link("/etc/localtime")
        .ok()
        .and_then(|p| {
            let s = p.to_string_lossy().into_owned();
            s.split("zoneinfo/").nth(1).map(|x| x.to_string())
        })
        .unwrap_or_else(|| "UTC".to_string());
    // Compute local GMT offset via libc localtime_r
    #[repr(C)]
    struct Tm {
        tm_sec: i32, tm_min: i32, tm_hour: i32, tm_mday: i32, tm_mon: i32, tm_year: i32,
        tm_wday: i32, tm_yday: i32, tm_isdst: i32, tm_gmtoff: i64, tm_zone: *const i8,
    }
    extern "C" {
        fn time(t: *mut i64) -> i64;
        fn localtime_r(t: *const i64, out: *mut Tm) -> *mut Tm;
    }
    let off = unsafe {
        let mut now = 0i64;
        time(&mut now);
        let mut tm = std::mem::zeroed::<Tm>();
        localtime_r(&now, &mut tm);
        tm.tm_gmtoff
    };
    (name, off)
}

fn new_tz(name: String, off: i64) -> u64 {
    let h = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    timezones().lock().unwrap().insert(h, (name, off));
    h
}

fn get_tz(ptr: u64) -> (String, i64) {
    if ptr == 0 {
        return system_tz();
    }
    let h = rd64(ptr);
    timezones().lock().unwrap().get(&h).cloned().unwrap_or_else(system_tz)
}

extern "C" fn body_tz_current(f: &mut abi::Frame) {
    let (n, o) = system_tz();
    let h = new_tz(n, o);
    if f.indirect != 0 { wr64(f.indirect, h); }
    f.ret1(h);
}
crate::swift_entry!(obuntu_fnd_tz_current, body_tz_current);

extern "C" fn body_tz_init_id(f: &mut abi::Frame) {
    let id = stdlib::string_to_rust(f.arg(0), f.arg(1));
    let off = if id == "UTC" || id == "GMT" { 0 } else { system_tz().1 };
    let h = new_tz(id, off);
    if f.indirect != 0 {
        wr64(f.indirect, h);
    }
    f.ret1(h);
}
crate::swift_entry!(obuntu_fnd_tz_init_id, body_tz_init_id);

extern "C" fn body_tz_init_secs(f: &mut abi::Frame) {
    let secs = f.arg(0) as i64;
    let h = new_tz(format!("GMT{:+}", secs / 3600), secs);
    if f.indirect != 0 {
        wr64(f.indirect, h);
    }
    f.ret1(h);
}
crate::swift_entry!(obuntu_fnd_tz_init_secs, body_tz_init_secs);

extern "C" fn body_tz_identifier(f: &mut abi::Frame) {
    let (id, _) = get_tz(f.self_);
    let (w0, w1) = stdlib::rust_to_string(&id);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_fnd_tz_identifier, body_tz_identifier);

extern "C" fn body_tz_secs_from_gmt(f: &mut abi::Frame) {
    let (_, off) = get_tz(f.self_);
    f.ret1(off as u64);
}
crate::swift_entry!(obuntu_fnd_tz_secs_from_gmt, body_tz_secs_from_gmt);

extern "C" fn body_tz_eq(f: &mut abi::Frame) {
    let eq = get_tz(f.arg(0)) == get_tz(f.arg(1));
    f.ret1(u64::from(eq));
}
crate::swift_entry!(obuntu_fnd_tz_eq, body_tz_eq);

extern "C" fn body_tz_bridge(f: &mut abi::Frame) {
    let (id, _) = get_tz(f.self_);
    let cls = objc::class_by_name("NSTimeZone");
    let ns_s = crate::frameworks::corefoundation::cf::bridge::str_new(&id, false) as u64;
    let obj = unsafe { objc::msg_send(cls, "timeZoneWithName:", &[ns_s]) };
    f.ret1(interop::objc_retain(obj));
}
crate::swift_entry!(obuntu_fnd_tz_bridge, body_tz_bridge);

// ---------------------------------------------------------------- Calendar & DateComponents

const CAL_REF_EPOCH: f64 = 978_307_200.0; // 2001-01-01 00:00:00 UTC

#[derive(Clone, Debug)]
struct CalState {
    identifier: u32,
    tz_name: String,
    tz_offset: i64,
    locale_id: Option<String>,
}

impl Default for CalState {
    fn default() -> Self {
        let (tz_name, tz_offset) = system_tz();
        Self { identifier: 0, tz_name, tz_offset, locale_id: Some(system_locale_id()) }
    }
}

fn calendars() -> &'static Mutex<HashMap<u64, CalState>> {
    static M: OnceLock<Mutex<HashMap<u64, CalState>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

#[derive(Clone, Debug, Default)]
struct DateCompState {
    calendar: Option<u64>,
    tz_offset: Option<i64>,
    era: Option<i64>,
    year: Option<i64>,
    month: Option<i64>,
    day: Option<i64>,
    hour: Option<i64>,
    minute: Option<i64>,
    second: Option<i64>,
    nanosecond: Option<i64>,
    weekday: Option<i64>,
    weekday_ordinal: Option<i64>,
    quarter: Option<i64>,
    week_of_month: Option<i64>,
    week_of_year: Option<i64>,
    year_for_week_of_year: Option<i64>,
}

fn date_comps_map() -> &'static Mutex<HashMap<u64, DateCompState>> {
    static M: OnceLock<Mutex<HashMap<u64, DateCompState>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn alloc_calendar_obj(state: CalState) -> u64 {
    let cls = objc::class_by_name("NSCalendar");
    let obj = if cls != 0 {
        let o = unsafe { objc::msg_send(cls, "alloc", &[]) };
        unsafe { objc::msg_send(o, "init", &[]) }
    } else {
        NEXT_ID.fetch_add(1, Ordering::Relaxed)
    };
    calendars().lock().unwrap().insert(obj, state);
    obj
}

fn get_cal_state(self_ptr: u64) -> CalState {
    if self_ptr == 0 {
        return CalState::default();
    }
    let obj = rd64(self_ptr);
    calendars().lock().unwrap().get(&obj).cloned().unwrap_or_default()
}

fn alloc_date_components_obj(st: DateCompState) -> u64 {
    let cls = objc::class_by_name("NSDateComponents");
    let obj = if cls != 0 {
        let o = unsafe { objc::msg_send(cls, "alloc", &[]) };
        let o = unsafe { objc::msg_send(o, "init", &[]) };
        if let Some(v) = st.year { unsafe { objc::msg_send(o, "setYear:", &[v as u64]); } }
        if let Some(v) = st.month { unsafe { objc::msg_send(o, "setMonth:", &[v as u64]); } }
        if let Some(v) = st.day { unsafe { objc::msg_send(o, "setDay:", &[v as u64]); } }
        if let Some(v) = st.hour { unsafe { objc::msg_send(o, "setHour:", &[v as u64]); } }
        if let Some(v) = st.minute { unsafe { objc::msg_send(o, "setMinute:", &[v as u64]); } }
        if let Some(v) = st.second { unsafe { objc::msg_send(o, "setSecond:", &[v as u64]); } }
        o
    } else {
        NEXT_ID.fetch_add(1, Ordering::Relaxed)
    };
    date_comps_map().lock().unwrap().insert(obj, st);
    obj
}

fn get_date_comp_state(ptr: u64) -> DateCompState {
    if ptr == 0 {
        return DateCompState::default();
    }
    let obj = rd64(ptr);
    if let Some(st) = date_comps_map().lock().unwrap().get(&obj).cloned() {
        return st;
    }
    let mut st = DateCompState::default();
    if obj >= 0x10000 {
        let rd = |sel: &str| -> Option<i64> {
            let v = unsafe { objc::msg_send(obj, sel, &[]) } as i64;
            if v == i64::MIN || v == i64::MAX { None } else { Some(v) }
        };
        st.year = rd("year");
        st.month = rd("month");
        st.day = rd("day");
        st.hour = rd("hour");
        st.minute = rd("minute");
        st.second = rd("second");
    }
    st
}

// Howard Hinnant civil calendar algorithms
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy as i64 - (153 * mp + 2) as i64 / 5 + 1;
    let m = if mp < 10 { mp as i64 + 3 } else { mp as i64 - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m, d)
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy as u64;
    era * 146_097 + doe as i64 - 719_468
}

fn is_leap_year(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || (y % 400 == 0)
}

fn days_in_month(y: i64, m: i64) -> i64 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => if is_leap_year(y) { 29 } else { 28 },
        _ => 30,
    }
}

fn decompose_date(ref_secs: f64, tz_offset: i64) -> (i64, i64, i64, i64, i64, i64, i64, i64) {
    let unix = ref_secs + CAL_REF_EPOCH + tz_offset as f64;
    let secs = unix.floor() as i64;
    let nanos = ((unix - unix.floor()) * 1_000_000_000.0) as i64;
    let days = secs.div_euclid(86_400);
    let tod = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    // 1970-01-01 was Thursday (weekday 5 in Apple's Sun=1..Sat=7 convention)
    let weekday = (days + 4).rem_euclid(7) + 1;
    (y, m, d, tod / 3600, (tod % 3600) / 60, tod % 60, nanos, weekday)
}

fn cal_component_value(comp: u32, ref_secs: f64, tz_offset: i64) -> i64 {
    let (y, m, d, h, min, s, ns, wday) = decompose_date(ref_secs, tz_offset);
    let jan1 = days_from_civil(y, 1, 1);
    let cur = days_from_civil(y, m, d);
    let doy = cur - jan1 + 1;
    match comp {
        0 => if y > 0 { 1 } else { 0 }, // era
        1 => y,                         // year
        2 => m,                         // month
        3 => d,                         // day
        4 => h,                         // hour
        5 => min,                       // minute
        6 => s,                         // second
        7 => wday,                      // weekday (1=Sun..7=Sat)
        8 => (d - 1) / 7 + 1,           // weekdayOrdinal
        9 => (m - 1) / 3 + 1,           // quarter
        10 => (d - 1) / 7 + 1,          // weekOfMonth
        11 => ((doy - 1) / 7 + 1).min(53), // weekOfYear
        12 => y,                        // yearForWeekOfYear
        13 => ns,                       // nanosecond
        _ => 0,
    }
}

// 4-byte POD enum VWT for Calendar.Identifier and Calendar.Component (tag at +0)
extern "C" fn cal_enum_get_tag(val: u64, _md: u64) -> u32 {
    if val != 0 { rd32(val) } else { 0 }
}
extern "C" fn cal_enum_project(_val: u64, _md: u64) {}
extern "C" fn cal_enum_inject_tag(val: u64, tag: u32, _md: u64) {
    if val != 0 { wr32(val, tag); }
}

fn cal_enum_vwt() -> u64 {
    static V: OnceLock<u64> = OnceLock::new();
    *V.get_or_init(|| {
        let v = arena::alloc(metadata::ENUM_VWT_SIZE, 16);
        let mut spec = metadata::pod_spec(4, 3);
        spec.flags_extra |= metadata::F_HAS_ENUM_WITNESSES;
        metadata::write_vwt(v, spec);
        wr64(v + metadata::VW_GET_ENUM_TAG, cal_enum_get_tag as *const () as u64);
        wr64(v + metadata::VW_PROJECT_ENUM, cal_enum_project as *const () as u64);
        wr64(v + metadata::VW_INJECT_ENUM, cal_enum_inject_tag as *const () as u64);
        v
    })
}

fn t_cal_identifier() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("Foundation", "Identifier", true, cal_enum_vwt()))
}
extern "C" fn ma_cal_identifier(_req: u64) -> metadata::MetadataResponse {
    metadata::MetadataResponse { value: t_cal_identifier().1, state: metadata::STATE_COMPLETE }
}

fn t_cal_component() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("Foundation", "Component", true, cal_enum_vwt()))
}
extern "C" fn ma_cal_component(_req: u64) -> metadata::MetadataResponse {
    metadata::MetadataResponse { value: t_cal_component().1, state: metadata::STATE_COMPLETE }
}

extern "C" fn body_cal_enum_eq(f: &mut abi::Frame) {
    let a = if f.arg(0) != 0 { rd32(f.arg(0)) } else { 0 };
    let b = if f.arg(1) != 0 { rd32(f.arg(1)) } else { 0 };
    f.ret1(u64::from(a == b));
}
crate::swift_entry!(obuntu_fnd_cal_enum_eq, body_cal_enum_eq);

extern "C" fn body_cal_enum_hash_val(f: &mut abi::Frame) {
    let v = if f.self_ != 0 { rd32(f.self_) as u64 } else { 0 };
    f.ret1(v.wrapping_mul(0x9e37_79b9_7f4a_7c15));
}
crate::swift_entry!(obuntu_fnd_cal_enum_hash_val, body_cal_enum_hash_val);

extern "C" fn body_cal_enum_hash_into(f: &mut abi::Frame) {
    let hasher = f.arg(0);
    let v = if f.self_ != 0 { rd32(f.self_) as u64 } else { 0 };
    if hasher != 0 {
        let mut sc = abi::SwiftCall {
            func: stdlib::resolve("_$ss6HasherV8_combineyySuF").unwrap_or(0),
            self_: hasher,
            gpr: [v, 0, 0, 0, 0, 0],
            ..Default::default()
        };
        if sc.func != 0 {
            abi::invoke(&mut sc);
        }
    }
}
crate::swift_entry!(obuntu_fnd_cal_enum_hash_into, body_cal_enum_hash_into);

fn cal_component_eq_desc() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| {
        stdlib::make_conformance_desc(
            stdlib::proto_equatable(),
            t_cal_component().0,
            &[crate::entry_addr!(obuntu_fnd_cal_enum_eq)],
        )
    })
}

fn cal_component_hash_desc() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| {
        let eq_wt = stdlib::make_witness_table(
            stdlib::proto_equatable(),
            t_cal_component().0,
            &[crate::entry_addr!(obuntu_fnd_cal_enum_eq)],
        );
        stdlib::make_conformance_desc(
            stdlib::proto_hashable(),
            t_cal_component().0,
            &[
                eq_wt,
                crate::entry_addr!(obuntu_fnd_cal_enum_hash_val),
                crate::entry_addr!(obuntu_fnd_cal_enum_hash_into),
                0,
            ],
        )
    })
}

fn cal_tag_cell(tag: u32) -> u64 {
    static CELLS: OnceLock<Mutex<HashMap<u32, u64>>> = OnceLock::new();
    let mut g = CELLS.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap();
    *g.entry(tag).or_insert_with(|| {
        let c = arena::alloc(8, 8);
        wr32(c, tag);
        c
    })
}

extern "C" fn body_cal_current(f: &mut abi::Frame) {
    let obj = alloc_calendar_obj(CalState::default());
    if f.indirect != 0 { wr64(f.indirect, obj); }
    f.ret1(obj);
}
crate::swift_entry!(obuntu_fnd_cal_current, body_cal_current);

extern "C" fn body_cal_init_ident(f: &mut abi::Frame) {
    let ident_ptr = f.arg(0);
    let ident = if ident_ptr != 0 { rd32(ident_ptr) } else { 0 };
    let mut st = CalState::default();
    st.identifier = ident;
    let obj = alloc_calendar_obj(st);
    if f.indirect != 0 { wr64(f.indirect, obj); }
    f.ret1(obj);
}
crate::swift_entry!(obuntu_fnd_cal_init_ident, body_cal_init_ident);

extern "C" fn body_cal_bridge_to_ns(f: &mut abi::Frame) {
    let obj = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    let obj = if obj != 0 { interop::objc_retain(obj) } else { alloc_calendar_obj(CalState::default()) };
    f.ret1(obj);
}
crate::swift_entry!(obuntu_fnd_cal_bridge_to_ns, body_cal_bridge_to_ns);

extern "C" fn body_cal_bridge_from_ns(f: &mut abi::Frame) {
    let ns_cal = f.arg(0);
    let obj = if ns_cal != 0 {
        interop::objc_retain(ns_cal)
    } else {
        alloc_calendar_obj(CalState::default())
    };
    if f.indirect != 0 { wr64(f.indirect, obj); }
    f.ret1(obj);
}
crate::swift_entry!(obuntu_fnd_cal_bridge_from_ns, body_cal_bridge_from_ns);

extern "C" fn body_cal_eq(f: &mut abi::Frame) {
    let a = get_cal_state(f.arg(0));
    let b = get_cal_state(f.arg(1));
    f.ret1(u64::from(a.identifier == b.identifier && a.tz_offset == b.tz_offset && a.locale_id == b.locale_id));
}
crate::swift_entry!(obuntu_fnd_cal_eq, body_cal_eq);

extern "C" fn body_cal_tz_get(f: &mut abi::Frame) {
    let st = get_cal_state(f.self_);
    let h = new_tz(st.tz_name, st.tz_offset);
    if f.indirect != 0 { wr64(f.indirect, h); }
    f.ret1(h);
}
crate::swift_entry!(obuntu_fnd_cal_tz_get, body_cal_tz_get);

extern "C" fn body_cal_tz_set(f: &mut abi::Frame) {
    let tz_ptr = f.arg(0);
    let (name, off) = get_tz(tz_ptr);
    if f.self_ != 0 {
        let mut st = get_cal_state(f.self_);
        st.tz_name = name;
        st.tz_offset = off;
        let old = rd64(f.self_);
        let fresh = alloc_calendar_obj(st);
        wr64(f.self_, fresh);
        if old >= 0x10000 {
            interop::objc_release(old);
        }
    }
}
crate::swift_entry!(obuntu_fnd_cal_tz_set, body_cal_tz_set);

extern "C" fn body_cal_locale_get(f: &mut abi::Frame) {
    let st = get_cal_state(f.self_);
    let out = f.indirect;
    if out == 0 {
        return;
    }
    let locale_md = super::meta_synth::resolve("_$s10Foundation6LocaleVN").unwrap_or(0);
    if let Some(id) = st.locale_id {
        let h = new_locale(id);
        wr64(out, h);
        if locale_md != 0 {
            metadata::vwt_store_tag_sp(locale_md, out, 0, 1);
        }
    } else if locale_md != 0 {
        metadata::vwt_store_tag_sp(locale_md, out, 1, 1);
    } else {
        wr64(out, 0);
    }
}
crate::swift_entry!(obuntu_fnd_cal_locale_get, body_cal_locale_get);

extern "C" fn body_cal_locale_set(f: &mut abi::Frame) {
    let loc_opt_ptr = f.arg(0);
    let locale_md = super::meta_synth::resolve("_$s10Foundation6LocaleVN").unwrap_or(0);
    let new_loc = if loc_opt_ptr == 0 {
        None
    } else if locale_md != 0 && metadata::vwt_get_tag_sp(locale_md, loc_opt_ptr, 1) != 0 {
        None
    } else {
        Some(get_locale(loc_opt_ptr))
    };
    if f.self_ != 0 {
        let mut st = get_cal_state(f.self_);
        st.locale_id = new_loc;
        let old = rd64(f.self_);
        let fresh = alloc_calendar_obj(st);
        wr64(f.self_, fresh);
        if old >= 0x10000 {
            interop::objc_release(old);
        }
    }
}
crate::swift_entry!(obuntu_fnd_cal_locale_set, body_cal_locale_set);

extern "C" fn body_cal_component_from(f: &mut abi::Frame) {
    let comp = if f.arg(0) != 0 { rd32(f.arg(0)) } else { 0 };
    let date = if f.arg(1) != 0 { f64::from_bits(rd64(f.arg(1))) } else { 0.0 };
    let st = get_cal_state(f.self_);
    f.ret1(cal_component_value(comp, date, st.tz_offset) as u64);
}
crate::swift_entry!(obuntu_fnd_cal_component_from, body_cal_component_from);

fn read_component_set(set_storage: u64) -> Vec<u32> {
    if set_storage == 0 || set_storage == stdlib::empty_set_singleton() {
        return Vec::new();
    }
    let p = super::heap::bridge_pointer(set_storage);
    if p < 0x10000 {
        return Vec::new();
    }
    let scale = super::abi::rd8(p + 32) as usize;
    let nbuckets = if scale < 32 { 1usize << scale } else { return Vec::new() };
    let keys = rd64(p + 48);
    if keys < 0x10000 {
        return Vec::new();
    }
    let mut out = Vec::new();
    for b in 0..nbuckets {
        let word = rd64(p + 64 + ((b >> 6) as u64) * 8);
        if (word >> (b & 63)) & 1 != 0 {
            out.push(rd32(keys + (b as u64) * 4));
        }
    }
    out
}

extern "C" fn body_cal_date_comps_from(f: &mut abi::Frame) {
    let set_raw = f.arg(0);
    let date = if f.arg(1) != 0 { f64::from_bits(rd64(f.arg(1))) } else { 0.0 };
    let st = get_cal_state(f.self_);
    let comps = read_component_set(set_raw);
    let mut dc = DateCompState::default();
    let iter_comps: Vec<u32> = if comps.is_empty() { vec![1, 2, 3, 4, 5, 6] } else { comps };
    for c in iter_comps {
        let v = cal_component_value(c, date, st.tz_offset);
        match c {
            0 => dc.era = Some(v),
            1 => dc.year = Some(v),
            2 => dc.month = Some(v),
            3 => dc.day = Some(v),
            4 => dc.hour = Some(v),
            5 => dc.minute = Some(v),
            6 => dc.second = Some(v),
            7 => dc.weekday = Some(v),
            8 => dc.weekday_ordinal = Some(v),
            9 => dc.quarter = Some(v),
            10 => dc.week_of_month = Some(v),
            11 => dc.week_of_year = Some(v),
            12 => dc.year_for_week_of_year = Some(v),
            13 => dc.nanosecond = Some(v),
            _ => {}
        }
    }
    let obj = alloc_date_components_obj(dc);
    if f.indirect != 0 { wr64(f.indirect, obj); }
    f.ret1(obj);
}
crate::swift_entry!(obuntu_fnd_cal_date_comps_from, body_cal_date_comps_from);

extern "C" fn body_cal_date_comps_from_to(f: &mut abi::Frame) {
    let set_raw = f.arg(0);
    let d1 = if f.arg(1) != 0 { f64::from_bits(rd64(f.arg(1))) } else { 0.0 };
    let d2 = if f.arg(2) != 0 { f64::from_bits(rd64(f.arg(2))) } else { 0.0 };
    let st = get_cal_state(f.self_);
    let diff = (d2 - d1) as i64;
    let comps = read_component_set(set_raw);
    let mut dc = DateCompState::default();
    let (y1, m1, day1, _, _, _, _, _) = decompose_date(d1, st.tz_offset);
    let (y2, m2, day2, _, _, _, _, _) = decompose_date(d2, st.tz_offset);
    let mut rem = diff;
    for &c in &[1u32, 2, 3, 4, 5, 6] {
        if !comps.contains(&c) {
            continue;
        }
        match c {
            1 => {
                let dy = y2 - y1;
                dc.year = Some(dy);
                rem -= dy * 365 * 86_400;
            }
            2 => {
                let dm = if comps.contains(&1) { m2 - m1 } else { (y2 - y1) * 12 + (m2 - m1) };
                dc.month = Some(dm);
                rem -= dm * 30 * 86_400;
            }
            3 => {
                let dd = if comps.contains(&2) { day2 - day1 } else { rem / 86_400 };
                dc.day = Some(dd);
                rem -= dd * 86_400;
            }
            4 => {
                let dh = rem / 3600;
                dc.hour = Some(dh);
                rem -= dh * 3600;
            }
            5 => {
                let dmin = rem / 60;
                dc.minute = Some(dmin);
                rem -= dmin * 60;
            }
            6 => {
                dc.second = Some(rem);
                rem = 0;
            }
            _ => {}
        }
    }
    if comps.contains(&11) {
        dc.week_of_year = Some(diff / (7 * 86_400));
    }
    let obj = alloc_date_components_obj(dc);
    if f.indirect != 0 { wr64(f.indirect, obj); }
    f.ret1(obj);
}
crate::swift_entry!(obuntu_fnd_cal_date_comps_from_to, body_cal_date_comps_from_to);

extern "C" fn body_cal_date_from_comps(f: &mut abi::Frame) {
    let dc = get_date_comp_state(f.arg(0));
    let st = get_cal_state(f.self_);
    let y = dc.year.unwrap_or(2001);
    let m = dc.month.unwrap_or(1).clamp(1, 12);
    let d = dc.day.unwrap_or(1).clamp(1, 31);
    let h = dc.hour.unwrap_or(0);
    let min = dc.minute.unwrap_or(0);
    let s = dc.second.unwrap_or(0);
    let ns = dc.nanosecond.unwrap_or(0);
    let tz_off = dc.tz_offset.unwrap_or(st.tz_offset);
    let days = days_from_civil(y, m, d);
    let unix = (days * 86_400 + h * 3600 + min * 60 + s - tz_off) as f64 + (ns as f64) / 1e9;
    let ref_secs = unix - CAL_REF_EPOCH;
    if f.indirect != 0 {
        wr64(f.indirect, ref_secs.to_bits());
        metadata::vwt_store_tag_sp(overlays::md_date(), f.indirect, 0, 1);
    }
}
crate::swift_entry!(obuntu_fnd_cal_date_from_comps, body_cal_date_from_comps);

extern "C" fn body_cal_date_by_adding(f: &mut abi::Frame) {
    let comp = if f.arg(0) != 0 { rd32(f.arg(0)) } else { 3 };
    let val = f.arg(1) as i64;
    let date = if f.arg(2) != 0 { f64::from_bits(rd64(f.arg(2))) } else { 0.0 };
    let st = get_cal_state(f.self_);
    let new_ref = match comp {
        1 => {
            let (y, m, d, h, min, s, ns, _) = decompose_date(date, st.tz_offset);
            let ny = y + val;
            let nd = d.min(days_in_month(ny, m));
            let days = days_from_civil(ny, m, nd);
            (days * 86_400 + h * 3600 + min * 60 + s - st.tz_offset) as f64 + (ns as f64) / 1e9 - CAL_REF_EPOCH
        }
        2 => {
            let (y, m, d, h, min, s, ns, _) = decompose_date(date, st.tz_offset);
            let total_m = (y * 12 + (m - 1)) + val;
            let ny = total_m.div_euclid(12);
            let nm = total_m.rem_euclid(12) + 1;
            let nd = d.min(days_in_month(ny, nm));
            let days = days_from_civil(ny, nm, nd);
            (days * 86_400 + h * 3600 + min * 60 + s - st.tz_offset) as f64 + (ns as f64) / 1e9 - CAL_REF_EPOCH
        }
        3 => date + (val * 86_400) as f64,
        4 => date + (val * 3600) as f64,
        5 => date + (val * 60) as f64,
        6 => date + val as f64,
        10 | 11 => date + (val * 7 * 86_400) as f64,
        13 => date + (val as f64) / 1e9,
        _ => date,
    };
    if f.indirect != 0 {
        wr64(f.indirect, new_ref.to_bits());
        metadata::vwt_store_tag_sp(overlays::md_date(), f.indirect, 0, 1);
    }
}
crate::swift_entry!(obuntu_fnd_cal_date_by_adding, body_cal_date_by_adding);

extern "C" fn body_cal_start_of_day(f: &mut abi::Frame) {
    let date = if f.arg(0) != 0 { f64::from_bits(rd64(f.arg(0))) } else { 0.0 };
    let st = get_cal_state(f.self_);
    let unix_local = (date + CAL_REF_EPOCH + st.tz_offset as f64).floor() as i64;
    let day_start_local = unix_local.div_euclid(86_400) * 86_400;
    let ref_secs = (day_start_local - st.tz_offset) as f64 - CAL_REF_EPOCH;
    if f.indirect != 0 {
        wr64(f.indirect, ref_secs.to_bits());
    }
}
crate::swift_entry!(obuntu_fnd_cal_start_of_day, body_cal_start_of_day);

fn now_ref_secs_cal() -> f64 {
    let dur = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    dur.as_secs_f64() - CAL_REF_EPOCH
}

extern "C" fn body_cal_is_today(f: &mut abi::Frame) {
    let date = if f.arg(0) != 0 { f64::from_bits(rd64(f.arg(0))) } else { 0.0 };
    let st = get_cal_state(f.self_);
    let d1 = ((date + CAL_REF_EPOCH + st.tz_offset as f64).floor() as i64).div_euclid(86_400);
    let d2 = ((now_ref_secs_cal() + CAL_REF_EPOCH + st.tz_offset as f64).floor() as i64).div_euclid(86_400);
    f.ret1(u64::from(d1 == d2));
}
crate::swift_entry!(obuntu_fnd_cal_is_today, body_cal_is_today);

extern "C" fn body_cal_is_yesterday(f: &mut abi::Frame) {
    let date = if f.arg(0) != 0 { f64::from_bits(rd64(f.arg(0))) } else { 0.0 };
    let st = get_cal_state(f.self_);
    let d1 = ((date + CAL_REF_EPOCH + st.tz_offset as f64).floor() as i64).div_euclid(86_400);
    let d2 = ((now_ref_secs_cal() + CAL_REF_EPOCH + st.tz_offset as f64).floor() as i64).div_euclid(86_400);
    f.ret1(u64::from(d1 + 1 == d2));
}
crate::swift_entry!(obuntu_fnd_cal_is_yesterday, body_cal_is_yesterday);

extern "C" fn body_cal_is_same_day(f: &mut abi::Frame) {
    let d1 = if f.arg(0) != 0 { f64::from_bits(rd64(f.arg(0))) } else { 0.0 };
    let d2 = if f.arg(1) != 0 { f64::from_bits(rd64(f.arg(1))) } else { 0.0 };
    let st = get_cal_state(f.self_);
    let day1 = ((d1 + CAL_REF_EPOCH + st.tz_offset as f64).floor() as i64).div_euclid(86_400);
    let day2 = ((d2 + CAL_REF_EPOCH + st.tz_offset as f64).floor() as i64).div_euclid(86_400);
    f.ret1(u64::from(day1 == day2));
}
crate::swift_entry!(obuntu_fnd_cal_is_same_day, body_cal_is_same_day);

extern "C" fn body_cal_is_equal_granularity(f: &mut abi::Frame) {
    let d1 = if f.arg(0) != 0 { f64::from_bits(rd64(f.arg(0))) } else { 0.0 };
    let d2 = if f.arg(1) != 0 { f64::from_bits(rd64(f.arg(1))) } else { 0.0 };
    let gran = if f.arg(2) != 0 { rd32(f.arg(2)) } else { 3 };
    let st = get_cal_state(f.self_);
    let a = decompose_date(d1, st.tz_offset);
    let b = decompose_date(d2, st.tz_offset);
    let eq = match gran {
        1 => a.0 == b.0,
        2 => a.0 == b.0 && a.1 == b.1,
        3 => a.0 == b.0 && a.1 == b.1 && a.2 == b.2,
        4 => a.0 == b.0 && a.1 == b.1 && a.2 == b.2 && a.3 == b.3,
        5 => a.0 == b.0 && a.1 == b.1 && a.2 == b.2 && a.3 == b.3 && a.4 == b.4,
        6 => a.0 == b.0 && a.1 == b.1 && a.2 == b.2 && a.3 == b.3 && a.4 == b.4 && a.5 == b.5,
        _ => a.0 == b.0 && a.1 == b.1 && a.2 == b.2,
    };
    f.ret1(u64::from(eq));
}
crate::swift_entry!(obuntu_fnd_cal_is_equal_granularity, body_cal_is_equal_granularity);

extern "C" fn body_cal_month_symbols(f: &mut abi::Frame) {
    const MONTHS: [&str; 12] = [
        "January", "February", "March", "April", "May", "June",
        "July", "August", "September", "October", "November", "December",
    ];
    let elem = stdlib::md_string();
    let (storage, elems) = stdlib::alloc_array_storage(elem, MONTHS.len(), MONTHS.len());
    for (i, s) in MONTHS.iter().enumerate() {
        let (w0, w1) = stdlib::rust_to_string(s);
        wr64(elems + (i as u64) * 16, w0);
        wr64(elems + (i as u64) * 16 + 8, w1);
    }
    f.ret1(storage);
}
crate::swift_entry!(obuntu_fnd_cal_month_symbols, body_cal_month_symbols);

extern "C" fn body_cal_weekday_symbols(f: &mut abi::Frame) {
    const DAYS: [&str; 7] = [
        "Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday",
    ];
    let elem = stdlib::md_string();
    let (storage, elems) = stdlib::alloc_array_storage(elem, DAYS.len(), DAYS.len());
    for (i, s) in DAYS.iter().enumerate() {
        let (w0, w1) = stdlib::rust_to_string(s);
        wr64(elems + (i as u64) * 16, w0);
        wr64(elems + (i as u64) * 16 + 8, w1);
    }
    f.ret1(storage);
}
crate::swift_entry!(obuntu_fnd_cal_weekday_symbols, body_cal_weekday_symbols);

extern "C" fn body_cal_range(f: &mut abi::Frame) {
    let smaller = if f.arg(0) != 0 { rd32(f.arg(0)) } else { 3 };
    let larger = if f.arg(1) != 0 { rd32(f.arg(1)) } else { 2 };
    let date = if f.arg(2) != 0 { f64::from_bits(rd64(f.arg(2))) } else { 0.0 };
    let st = get_cal_state(f.self_);
    let (y, m, _, _, _, _, _, _) = decompose_date(date, st.tz_offset);
    let (lo, hi): (i64, i64) = match (smaller, larger) {
        (3, 2) => (1, days_in_month(y, m) + 1),
        (3, 1) => (1, if is_leap_year(y) { 367 } else { 366 }),
        (2, 1) => (1, 13),
        (4, 3) => (0, 24),
        (5, 4) => (0, 60),
        (6, 5) => (0, 60),
        (7, 10) | (7, 11) => (1, 8),
        _ => (1, 2),
    };
    f.ret[0] = lo as u64;
    f.ret[1] = hi as u64;
    f.ret[2] = 0; // .some
}
crate::swift_entry!(obuntu_fnd_cal_range, body_cal_range);

extern "C" fn body_cal_ordinality(f: &mut abi::Frame) {
    let smaller = if f.arg(0) != 0 { rd32(f.arg(0)) } else { 3 };
    let date = if f.arg(2) != 0 { f64::from_bits(rd64(f.arg(2))) } else { 0.0 };
    let st = get_cal_state(f.self_);
    let v = cal_component_value(smaller, date, st.tz_offset);
    f.ret2(v as u64, 0);
}
crate::swift_entry!(obuntu_fnd_cal_ordinality, body_cal_ordinality);

extern "C" fn body_cal_date_interval(f: &mut abi::Frame) {
    // Returns DateInterval? (single-payload optional over NSDateInterval* wrapper: 0 = nil)
    if f.indirect != 0 {
        wr64(f.indirect, 0);
    }
    f.ret1(0);
}
crate::swift_entry!(obuntu_fnd_cal_date_interval, body_cal_date_interval);

extern "C" fn body_cal_date_setting_hms(f: &mut abi::Frame) {
    let h = f.arg(0) as i64;
    let min = f.arg(1) as i64;
    let s = f.arg(2) as i64;
    let date = if f.arg(3) != 0 { f64::from_bits(rd64(f.arg(3))) } else { 0.0 };
    let st = get_cal_state(f.self_);
    let (y, m, d, _, _, _, _, _) = decompose_date(date, st.tz_offset);
    let days = days_from_civil(y, m, d);
    let ref_secs = (days * 86_400 + h * 3600 + min * 60 + s - st.tz_offset) as f64 - CAL_REF_EPOCH;
    if f.indirect != 0 {
        wr64(f.indirect, ref_secs.to_bits());
        metadata::vwt_store_tag_sp(overlays::md_date(), f.indirect, 0, 1);
    }
}
crate::swift_entry!(obuntu_fnd_cal_date_setting_hms, body_cal_date_setting_hms);

extern "C" fn body_cal_next_date(f: &mut abi::Frame) {
    let after = if f.arg(0) != 0 { f64::from_bits(rd64(f.arg(0))) } else { 0.0 };
    let dc = get_date_comp_state(f.arg(1));
    let st = get_cal_state(f.self_);
    let (y, m, d, h, min, s, _, _) = decompose_date(after, st.tz_offset);
    let ny = dc.year.unwrap_or(y);
    let nm = dc.month.unwrap_or(m).clamp(1, 12);
    let nd = dc.day.unwrap_or(d).clamp(1, days_in_month(ny, nm));
    let nh = dc.hour.unwrap_or(if dc.day.is_some() { 0 } else { h });
    let nmin = dc.minute.unwrap_or(if dc.hour.is_some() { 0 } else { min });
    let ns = dc.second.unwrap_or(if dc.minute.is_some() { 0 } else { s });
    let days = days_from_civil(ny, nm, nd);
    let mut ref_secs = (days * 86_400 + nh * 3600 + nmin * 60 + ns - st.tz_offset) as f64 - CAL_REF_EPOCH;
    if ref_secs <= after {
        ref_secs += 86_400.0;
    }
    if f.indirect != 0 {
        wr64(f.indirect, ref_secs.to_bits());
        metadata::vwt_store_tag_sp(overlays::md_date(), f.indirect, 0, 1);
    }
}
crate::swift_entry!(obuntu_fnd_cal_next_date, body_cal_next_date);

extern "C" fn body_date_comps_init(f: &mut abi::Frame) {
    // DateComponents.init(calendar:timeZone:era:year:month:day:hour:minute:second:nanosecond:weekday:weekdayOrdinal:quarter:weekOfMonth:weekOfYear:yearForWeekOfYear:)
    // All resilient/optional Int params: first 2 are Calendar? (ptr), TimeZone? (ptr), then 14 Optional<Int> (each 2 words: val, isNil)
    let mut dc = DateCompState::default();
    let cal_ptr = f.arg(0);
    if cal_ptr != 0 && rd64(cal_ptr) != 0 {
        dc.calendar = Some(rd64(cal_ptr));
    }
    let tz_ptr = f.arg(1);
    if tz_ptr != 0 && rd64(tz_ptr) != 0 {
        dc.tz_offset = Some(get_tz(tz_ptr).1);
    }
    let opt_int = |idx: usize| -> Option<i64> {
        let v = f.arg(idx) as i64;
        let is_nil = f.arg(idx + 1) & 1 != 0;
        if is_nil { None } else { Some(v) }
    };
    dc.era = opt_int(2);
    dc.year = opt_int(4);
    dc.month = opt_int(6);
    dc.day = opt_int(8);
    dc.hour = opt_int(10);
    dc.minute = opt_int(12);
    dc.second = opt_int(14);
    dc.nanosecond = opt_int(16);
    dc.weekday = opt_int(18);
    dc.weekday_ordinal = opt_int(20);
    dc.quarter = opt_int(22);
    dc.week_of_month = opt_int(24);
    dc.week_of_year = opt_int(26);
    dc.year_for_week_of_year = opt_int(28);
    let obj = alloc_date_components_obj(dc);
    if f.indirect != 0 { wr64(f.indirect, obj); }
    f.ret1(obj);
}
crate::swift_entry!(obuntu_fnd_date_comps_init, body_date_comps_init);

extern "C" fn body_date_comps_set_cal(f: &mut abi::Frame) {
    let cal_opt = f.arg(0);
    if f.self_ != 0 {
        let obj = rd64(f.self_);
        let mut g = date_comps_map().lock().unwrap();
        let e = g.entry(obj).or_default();
        e.calendar = if cal_opt != 0 && rd64(cal_opt) != 0 { Some(rd64(cal_opt)) } else { None };
    }
}
crate::swift_entry!(obuntu_fnd_date_comps_set_cal, body_date_comps_set_cal);

// ---------------------------------------------------------------- Notification

/// `Foundation.Notification` values are represented by their (retained) `NSNotification`
/// reference, so the type's value witnesses are those of an unknown-refcounted object.
fn t_notification() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| super::stdlib::make_value_type("Foundation", "Notification", false, super::metadata::builtins().unknown))
}

pub fn md_notification() -> u64 {
    t_notification().1
}

extern "C" fn ma_notification(_req: u64) -> super::metadata::MetadataResponse {
    super::metadata::MetadataResponse { value: md_notification(), state: super::metadata::STATE_COMPLETE }
}

extern "C" fn body_notif_from_ns(f: &mut abi::Frame) {
    let ns = f.arg(0);
    if f.indirect != 0 {
        wr64(f.indirect, interop::objc_retain(ns));
    }
    f.ret1(ns);
}
crate::swift_entry!(obuntu_fnd_notif_from_ns, body_notif_from_ns);

extern "C" fn body_notif_object(f: &mut abi::Frame) {
    let ns = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    let obj = if ns != 0 { unsafe { objc::msg_send(ns, "object", &[]) } } else { 0 };
    if f.indirect != 0 {
        if obj != 0 {
            let md = interop::swift_getObjectType(obj);
            wr64(f.indirect, interop::objc_retain(obj));
            wr64(
                f.indirect + 24,
                if md != 0 { md } else { super::metadata::any_object_metadata() },
            );
        } else {
            wr64(f.indirect, 0);
            wr64(f.indirect + 24, 0);
        }
    }
}
crate::swift_entry!(obuntu_fnd_notif_object, body_notif_object);

extern "C" fn body_notif_userinfo(f: &mut abi::Frame) {
    f.ret1(0); // nil optional Dictionary
}
crate::swift_entry!(obuntu_fnd_notif_userinfo, body_notif_userinfo);

// ---------------------------------------------------------------- IndexSet & IndexPath

fn indexsets() -> &'static Mutex<HashMap<u64, BTreeSet<i64>>> {
    static M: OnceLock<Mutex<HashMap<u64, BTreeSet<i64>>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

extern "C" fn body_idxset_init(f: &mut abi::Frame) {
    let h = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    indexsets().lock().unwrap().insert(h, BTreeSet::new());
    if f.indirect != 0 { wr64(f.indirect, h); }
    f.ret1(h);
}
crate::swift_entry!(obuntu_fnd_idxset_init, body_idxset_init);

extern "C" fn body_idxset_insert(f: &mut abi::Frame) {
    let val = f.arg(0) as i64;
    let h = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    let inserted = indexsets().lock().unwrap().entry(h).or_default().insert(val);
    f.ret2(u64::from(inserted), val as u64);
}
crate::swift_entry!(obuntu_fnd_idxset_insert, body_idxset_insert);

extern "C" fn body_idxset_contains(f: &mut abi::Frame) {
    let val = f.arg(0) as i64;
    let h = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    let ok = indexsets().lock().unwrap().get(&h).map(|s| s.contains(&val)).unwrap_or(false);
    f.ret1(u64::from(ok));
}
crate::swift_entry!(obuntu_fnd_idxset_contains, body_idxset_contains);

extern "C" fn body_idxset_isempty(f: &mut abi::Frame) {
    let h = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    let empty = indexsets().lock().unwrap().get(&h).map(|s| s.is_empty()).unwrap_or(true);
    f.ret1(u64::from(empty));
}
crate::swift_entry!(obuntu_fnd_idxset_isempty, body_idxset_isempty);

extern "C" fn body_idxpath_init(f: &mut abi::Frame) {
    let item = f.arg(0);
    let section = f.arg(1);
    if f.indirect != 0 {
        wr64(f.indirect, section);
        wr64(f.indirect + 8, item);
    }
    f.ret2(section, item);
}
crate::swift_entry!(obuntu_fnd_idxpath_init, body_idxpath_init);

extern "C" fn body_idxpath_item(f: &mut abi::Frame) {
    f.ret1(if f.self_ != 0 { rd64(f.self_ + 8) } else { 0 });
}
crate::swift_entry!(obuntu_fnd_idxpath_item, body_idxpath_item);

extern "C" fn body_idxpath_section(f: &mut abi::Frame) {
    f.ret1(if f.self_ != 0 { rd64(f.self_) } else { 0 });
}
crate::swift_entry!(obuntu_fnd_idxpath_section, body_idxpath_section);

extern "C" fn body_idxpath_eq(f: &mut abi::Frame) {
    let a = f.arg(0);
    let b = f.arg(1);
    let eq = a != 0 && b != 0 && rd64(a) == rd64(b) && rd64(a + 8) == rd64(b + 8);
    f.ret1(u64::from(eq));
}
crate::swift_entry!(obuntu_fnd_idxpath_eq, body_idxpath_eq);

// ---------------------------------------------------------------- URL, URLComponents, URLQueryItem, URLRequest, Data

fn ns_str(s: &str) -> u64 {
    crate::frameworks::corefoundation::cf::bridge::str_new(s, false) as u64
}

fn ns_to_opt_string(ns: u64) -> (u64, u64) {
    if ns == 0 {
        return (0, 0); // Optional<String>.none
    }
    let cptr = unsafe { objc::msg_send(ns, "UTF8String", &[]) };
    if cptr == 0 {
        return (0, 0);
    }
    stdlib::rust_to_string(&abi::cstr(cptr))
}

fn ns_to_string(ns: u64) -> (u64, u64) {
    if ns == 0 {
        return stdlib::rust_to_string("");
    }
    let cptr = unsafe { objc::msg_send(ns, "UTF8String", &[]) };
    if cptr == 0 {
        return stdlib::rust_to_string("");
    }
    stdlib::rust_to_string(&abi::cstr(cptr))
}

fn url_str_getter(f: &mut abi::Frame, sel: &str, optional: bool) {
    let u = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    let ns = if u != 0 { unsafe { objc::msg_send(u, sel, &[]) } } else { 0 };
    let (w0, w1) = if optional { ns_to_opt_string(ns) } else { ns_to_string(ns) };
    f.ret2(w0, w1);
}

extern "C" fn body_url_scheme(f: &mut abi::Frame) { url_str_getter(f, "scheme", true); }
crate::swift_entry!(obuntu_fnd_url_scheme, body_url_scheme);
extern "C" fn body_url_user(f: &mut abi::Frame) { url_str_getter(f, "user", true); }
crate::swift_entry!(obuntu_fnd_url_user, body_url_user);
extern "C" fn body_url_password(f: &mut abi::Frame) { url_str_getter(f, "password", true); }
crate::swift_entry!(obuntu_fnd_url_password, body_url_password);
extern "C" fn body_url_host(f: &mut abi::Frame) { url_str_getter(f, "host", true); }
crate::swift_entry!(obuntu_fnd_url_host, body_url_host);
extern "C" fn body_url_query(f: &mut abi::Frame) { url_str_getter(f, "query", true); }
crate::swift_entry!(obuntu_fnd_url_query, body_url_query);
extern "C" fn body_url_fragment(f: &mut abi::Frame) { url_str_getter(f, "fragment", true); }
crate::swift_entry!(obuntu_fnd_url_fragment, body_url_fragment);
extern "C" fn body_url_last_comp(f: &mut abi::Frame) { url_str_getter(f, "lastPathComponent", false); }
crate::swift_entry!(obuntu_fnd_url_last_comp, body_url_last_comp);
extern "C" fn body_url_path_ext(f: &mut abi::Frame) { url_str_getter(f, "pathExtension", false); }
crate::swift_entry!(obuntu_fnd_url_path_ext, body_url_path_ext);
extern "C" fn body_url_rel_path(f: &mut abi::Frame) { url_str_getter(f, "path", false); }
crate::swift_entry!(obuntu_fnd_url_rel_path, body_url_rel_path);
extern "C" fn body_url_desc(f: &mut abi::Frame) { url_str_getter(f, "absoluteString", false); }
crate::swift_entry!(obuntu_fnd_url_desc, body_url_desc);
extern "C" fn body_url_nil_opt_str(f: &mut abi::Frame) { f.ret2(0, 0); }
crate::swift_entry!(obuntu_fnd_url_nil_opt_str, body_url_nil_opt_str);

extern "C" fn body_url_port(f: &mut abi::Frame) {
    let u = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    let num = if u != 0 { unsafe { objc::msg_send(u, "port", &[]) } } else { 0 };
    if num != 0 {
        let p = unsafe { objc::msg_send(num, "integerValue", &[]) };
        f.ret2(p, 0); // Optional<Int>.some
    } else {
        f.ret2(0, 1); // Optional<Int>.none
    }
}
crate::swift_entry!(obuntu_fnd_url_port, body_url_port);

extern "C" fn body_url_is_file(f: &mut abi::Frame) {
    let u = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    let b = if u != 0 { unsafe { objc::msg_send(u, "isFileURL", &[]) } } else { 0 };
    f.ret1(b & 1);
}
crate::swift_entry!(obuntu_fnd_url_is_file, body_url_is_file);

extern "C" fn body_url_abs(f: &mut abi::Frame) {
    let u = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    let ret = interop::objc_retain(u);
    if f.indirect != 0 { wr64(f.indirect, ret); }
    f.ret1(ret);
}
crate::swift_entry!(obuntu_fnd_url_abs, body_url_abs);

extern "C" fn body_url_standardized(f: &mut abi::Frame) {
    let u = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    let next = if u != 0 { unsafe { objc::msg_send(u, "URLByStandardizingPath", &[]) } } else { 0 };
    let ret = interop::objc_retain(if next != 0 { next } else { u });
    if f.indirect != 0 { wr64(f.indirect, ret); }
    f.ret1(ret);
}
crate::swift_entry!(obuntu_fnd_url_standardized, body_url_standardized);

extern "C" fn body_url_path_components(f: &mut abi::Frame) {
    let u = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    let ns = if u != 0 { unsafe { objc::msg_send(u, "path", &[]) } } else { 0 };
    let path = if ns != 0 {
        let cptr = unsafe { objc::msg_send(ns, "UTF8String", &[]) };
        if cptr != 0 { abi::cstr(cptr) } else { String::new() }
    } else {
        String::new()
    };
    let mut parts: Vec<String> = Vec::new();
    if path.starts_with('/') {
        parts.push("/".to_string());
    }
    for p in path.split('/').filter(|x| !x.is_empty()) {
        parts.push(p.to_string());
    }
    let (storage, base) = stdlib::alloc_array_storage(stdlib::md_string(), parts.len(), parts.len());
    for (i, part) in parts.iter().enumerate() {
        let (w0, w1) = stdlib::rust_to_string(part);
        wr64(base + (i as u64) * 16, w0);
        wr64(base + (i as u64) * 16 + 8, w1);
    }
    f.ret1(storage);
}
crate::swift_entry!(obuntu_fnd_url_path_components, body_url_path_components);

extern "C" fn body_url_eq(f: &mut abi::Frame) {
    let a = if f.arg(0) != 0 { rd64(f.arg(0)) } else { 0 };
    let b = if f.arg(1) != 0 { rd64(f.arg(1)) } else { 0 };
    let sa = if a != 0 {
        let ns = unsafe { objc::msg_send(a, "absoluteString", &[]) };
        let p = if ns != 0 { unsafe { objc::msg_send(ns, "UTF8String", &[]) } } else { 0 };
        if p != 0 { abi::cstr(p) } else { String::new() }
    } else { String::new() };
    let sb = if b != 0 {
        let ns = unsafe { objc::msg_send(b, "absoluteString", &[]) };
        let p = if ns != 0 { unsafe { objc::msg_send(ns, "UTF8String", &[]) } } else { 0 };
        if p != 0 { abi::cstr(p) } else { String::new() }
    } else { String::new() };
    f.ret1(u64::from(sa == sb));
}
crate::swift_entry!(obuntu_fnd_url_eq, body_url_eq);

extern "C" fn body_url_init_rel(f: &mut abi::Frame) {
    let s = stdlib::string_to_rust(f.arg(0), f.arg(1));
    let base_ptr = f.arg(2);
    let base = if base_ptr != 0 { rd64(base_ptr) } else { 0 };
    let ns_s = ns_str(&s);
    let cls = objc::class_by_name("NSURL");
    let u = if base != 0 {
        unsafe { objc::msg_send(cls, "URLWithString:relativeToURL:", &[ns_s, base]) }
    } else {
        unsafe { objc::msg_send(cls, "URLWithString:", &[ns_s]) }
    };
    interop::objc_release(ns_s);
    let ret = interop::objc_retain(u);
    if f.indirect != 0 { wr64(f.indirect, ret); }
    f.ret1(ret);
}
crate::swift_entry!(obuntu_fnd_url_init_rel, body_url_init_rel);

fn dir_url(f: &mut abi::Frame, path: &str) {
    let _ = std::fs::create_dir_all(path);
    let ns_p = ns_str(path);
    let cls = objc::class_by_name("NSURL");
    let u = unsafe { objc::msg_send(cls, "fileURLWithPath:isDirectory:", &[ns_p, 1]) };
    interop::objc_release(ns_p);
    let ret = interop::objc_retain(u);
    if f.indirect != 0 { wr64(f.indirect, ret); }
    f.ret1(ret);
}

extern "C" fn body_url_tmp_dir(f: &mut abi::Frame) {
    dir_url(f, &std::env::temp_dir().to_string_lossy());
}
crate::swift_entry!(obuntu_fnd_url_tmp_dir, body_url_tmp_dir);

extern "C" fn body_url_caches_dir(f: &mut abi::Frame) {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
    dir_url(f, &format!("{home}/.cache/obuntu-mac"));
}
crate::swift_entry!(obuntu_fnd_url_caches_dir, body_url_caches_dir);

extern "C" fn body_url_library_dir(f: &mut abi::Frame) {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
    dir_url(f, &format!("{home}/.local/share/obuntu-mac/Library"));
}
crate::swift_entry!(obuntu_fnd_url_library_dir, body_url_library_dir);

extern "C" fn body_url_appsup_dir(f: &mut abi::Frame) {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
    dir_url(f, &format!("{home}/.local/share/obuntu-mac/Application Support"));
}
crate::swift_entry!(obuntu_fnd_url_appsup_dir, body_url_appsup_dir);

extern "C" fn body_url_mut_append_comp(f: &mut abi::Frame) {
    if f.self_ == 0 { return; }
    let u = rd64(f.self_);
    let comp = stdlib::string_to_rust(f.arg(0), f.arg(1));
    let ns_c = ns_str(&comp);
    let next = unsafe { objc::msg_send(u, "URLByAppendingPathComponent:", &[ns_c]) };
    interop::objc_release(ns_c);
    let ret = interop::objc_retain(next);
    interop::objc_release(u);
    wr64(f.self_, ret);
}
crate::swift_entry!(obuntu_fnd_url_mut_append_comp, body_url_mut_append_comp);

extern "C" fn body_url_mut_del_last(f: &mut abi::Frame) {
    if f.self_ == 0 { return; }
    let u = rd64(f.self_);
    let next = unsafe { objc::msg_send(u, "URLByDeletingLastPathComponent", &[]) };
    let ret = interop::objc_retain(next);
    interop::objc_release(u);
    wr64(f.self_, ret);
}
crate::swift_entry!(obuntu_fnd_url_mut_del_last, body_url_mut_del_last);

extern "C" fn body_url_appending_ext(f: &mut abi::Frame) {
    let u = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    let ext = stdlib::string_to_rust(f.arg(0), f.arg(1));
    let ns_e = ns_str(&ext);
    let next = unsafe { objc::msg_send(u, "URLByAppendingPathExtension:", &[ns_e]) };
    interop::objc_release(ns_e);
    let ret = interop::objc_retain(next);
    if f.indirect != 0 { wr64(f.indirect, ret); }
    f.ret1(ret);
}
crate::swift_entry!(obuntu_fnd_url_appending_ext, body_url_appending_ext);

extern "C" fn body_url_del_ext(f: &mut abi::Frame) {
    let u = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    let next = unsafe { objc::msg_send(u, "URLByDeletingPathExtension", &[]) };
    let ret = interop::objc_retain(next);
    if f.indirect != 0 { wr64(f.indirect, ret); }
    f.ret1(ret);
}
crate::swift_entry!(obuntu_fnd_url_del_ext, body_url_del_ext);

extern "C" fn body_url_reachable(f: &mut abi::Frame) {
    let u = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    let ns = if u != 0 { unsafe { objc::msg_send(u, "path", &[]) } } else { 0 };
    let ok = if ns != 0 {
        let p = unsafe { objc::msg_send(ns, "UTF8String", &[]) };
        p != 0 && std::path::Path::new(&abi::cstr(p)).exists()
    } else {
        false
    };
    f.ret1(u64::from(ok));
}
crate::swift_entry!(obuntu_fnd_url_reachable, body_url_reachable);

extern "C" fn body_url_start_sec(f: &mut abi::Frame) { f.ret1(1); }
crate::swift_entry!(obuntu_fnd_url_start_sec, body_url_start_sec);
extern "C" fn body_url_stop_sec(_f: &mut abi::Frame) {}
crate::swift_entry!(obuntu_fnd_url_stop_sec, body_url_stop_sec);

fn read_str_proto_arg(ptr: u64, md: u64) -> String {
    super::string_ext::string_protocol(ptr, md).unwrap_or_else(|| stdlib::describe_value(ptr, md))
}

// URL.appending(component:directoryHint:) / appending(path:directoryHint:)
extern "C" fn body_url_appending_comp_hint(f: &mut abi::Frame) {
    let u = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    let comp = read_str_proto_arg(f.arg(0), f.arg(2));
    let ns_c = ns_str(&comp);
    let next = unsafe { objc::msg_send(u, "URLByAppendingPathComponent:", &[ns_c]) };
    interop::objc_release(ns_c);
    let ret = interop::objc_retain(next);
    if f.indirect != 0 { wr64(f.indirect, ret); }
    f.ret1(ret);
}
crate::swift_entry!(obuntu_fnd_url_appending_comp_hint, body_url_appending_comp_hint);

extern "C" fn body_url_append_comp_hint(f: &mut abi::Frame) {
    if f.self_ == 0 { return; }
    let u = rd64(f.self_);
    let comp = read_str_proto_arg(f.arg(0), f.arg(2));
    let ns_c = ns_str(&comp);
    let next = unsafe { objc::msg_send(u, "URLByAppendingPathComponent:", &[ns_c]) };
    interop::objc_release(ns_c);
    let ret = interop::objc_retain(next);
    interop::objc_release(u);
    wr64(f.self_, ret);
}
crate::swift_entry!(obuntu_fnd_url_append_comp_hint, body_url_append_comp_hint);

/// The `NSURL` after `selector(argument)`, +1.
fn url_by(u: u64, selector: &str, args: &[u64]) -> u64 {
    interop::objc_retain(unsafe { objc::msg_send(u, selector, args) })
}

// URL.appending(components: S..., directoryHint:) where S: StringProtocol
extern "C" fn body_url_appending_components(f: &mut abi::Frame) {
    let (array, ty) = (super::heap::bridge_pointer(f.arg(0)), f.arg(2));
    let stride = super::metadata::stride_of(ty) as u64;
    let first = array + ((32 + super::metadata::align_mask_of(ty) as u64) & !(super::metadata::align_mask_of(ty) as u64));
    let mut u = interop::objc_retain(rd64(f.self_));
    for i in 0..rd64(array + 16) {
        let c = ns_str(&read_str_proto_arg(first + i * stride, ty));
        let next = url_by(u, "URLByAppendingPathComponent:", &[c]);
        interop::objc_release(c);
        interop::objc_release(u);
        u = next;
    }
    wr64(f.indirect, u);
}
crate::swift_entry!(obuntu_fnd_url_appending_components, body_url_appending_components);

/// `url` with the elements of `items` (`[URLQueryItem]`) added to its query.
fn url_with_query(u: u64, items: u64) -> u64 {
    let array = super::heap::bridge_pointer(items);
    let mut added = Vec::new();
    let c = unsafe { objc::msg_send(objc::class_by_name("NSURLComponents"), "componentsWithString:", &[objc::msg_send(u, "absoluteString", &[])]) };
    let text = |o: u64| super::overlays::nsstring_to_rust(o);
    for i in 0..rd64(array + 16) {
        // URLQueryItem holds one NSURLQueryItem
        let item = rd64(array + 32 + 8 * i);
        let (name, value) = unsafe { (objc::msg_send(item, "name", &[]), objc::msg_send(item, "value", &[])) };
        // every reserved character inside a name or value is escaped
        let escape = |s: String| {
            s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~!$'()*,;:@/?".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect::<String>()
        };
        added.push(if value != 0 { format!("{}={}", escape(text(name)), escape(text(value))) } else { escape(text(name)) });
    }
    if c == 0 || added.is_empty() {
        return interop::objc_retain(u);
    }
    let old = unsafe { objc::msg_send(c, "percentEncodedQuery", &[]) };
    let query = if old != 0 && !text(old).is_empty() { format!("{}&{}", text(old), added.join("&")) } else { added.join("&") };
    let q = ns_str(&query);
    unsafe { objc::msg_send(c, "setPercentEncodedQuery:", &[q]) };
    interop::objc_release(q);
    url_by(c, "URL", &[])
}
// URL.appending(queryItems:) / append(queryItems:)
extern "C" fn body_url_appending_query(f: &mut abi::Frame) {
    wr64(f.indirect, url_with_query(rd64(f.self_), f.arg(0)));
}
crate::swift_entry!(obuntu_fnd_url_appending_query, body_url_appending_query);
extern "C" fn body_url_append_query(f: &mut abi::Frame) {
    let old = rd64(f.self_);
    wr64(f.self_, url_with_query(old, f.arg(0)));
    interop::objc_release(old);
}
crate::swift_entry!(obuntu_fnd_url_append_query, body_url_append_query);

// URL.appendPathExtension(_:) / deletePathExtension()
extern "C" fn body_url_append_ext(f: &mut abi::Frame) {
    let old = rd64(f.self_);
    let e = ns_str(&stdlib::string_to_rust(f.arg(0), f.arg(1)));
    wr64(f.self_, url_by(old, "URLByAppendingPathExtension:", &[e]));
    interop::objc_release(e);
    interop::objc_release(old);
}
crate::swift_entry!(obuntu_fnd_url_append_ext, body_url_append_ext);
extern "C" fn body_url_delete_ext(f: &mut abi::Frame) {
    let old = rd64(f.self_);
    wr64(f.self_, url_by(old, "URLByDeletingPathExtension", &[]));
    interop::objc_release(old);
}
crate::swift_entry!(obuntu_fnd_url_delete_ext, body_url_delete_ext);

fn url_path(u: u64) -> String {
    super::overlays::nsstring_to_rust(unsafe { objc::msg_send(u, "path", &[]) })
}
// URL.hasDirectoryPath
extern "C" fn body_url_has_dir_path(f: &mut abi::Frame) {
    let s = super::overlays::nsstring_to_rust(unsafe { objc::msg_send(rd64(f.self_), "absoluteString", &[]) });
    f.ret1(s.split(['?', '#']).next().unwrap_or("").ends_with('/') as u64);
}
crate::swift_entry!(obuntu_fnd_url_has_dir_path, body_url_has_dir_path);
// URL.resolvingSymlinksInPath()
extern "C" fn body_url_resolve_links(f: &mut abi::Frame) {
    let u = rd64(f.self_);
    let path = url_path(u);
    match std::fs::canonicalize(&path) {
        Ok(p) => {
            let s = ns_str(&p.to_string_lossy());
            wr64(f.indirect, url_by(objc::class_by_name("NSURL"), "fileURLWithPath:", &[s]));
            interop::objc_release(s);
        }
        Err(_) => wr64(f.indirect, interop::objc_retain(u)),
    }
}
crate::swift_entry!(obuntu_fnd_url_resolve_links, body_url_resolve_links);
// URL.withUnsafeFileSystemRepresentation<R>(_ block: (UnsafePointer<Int8>?) throws -> R) rethrows -> R
extern "C" fn body_url_fs_representation(f: &mut abi::Frame) {
    let path = std::ffi::CString::new(url_path(rd64(f.self_))).unwrap_or_default();
    let mut c = abi::SwiftCall { func: f.arg(0), self_: f.arg(1), indirect: f.indirect, ..Default::default() };
    c.gpr[0] = if path.is_empty() { 0 } else { path.as_ptr() as u64 };
    abi::invoke(&mut c);
    f.error = c.error;
    f.ret = c.ret;
}
crate::swift_entry!(obuntu_fnd_url_fs_representation, body_url_fs_representation);

extern "C" fn body_url_init_filepath_hint(f: &mut abi::Frame) {
    let path = stdlib::string_to_rust(f.arg(0), f.arg(1));
    let ns_p = ns_str(&path);
    let cls = objc::class_by_name("NSURL");
    let u = unsafe { objc::msg_send(cls, "fileURLWithPath:", &[ns_p]) };
    interop::objc_release(ns_p);
    let ret = interop::objc_retain(u);
    if f.indirect != 0 { wr64(f.indirect, ret); }
    f.ret1(ret);
}
crate::swift_entry!(obuntu_fnd_url_init_filepath_hint, body_url_init_filepath_hint);

// URLComponents (backed by NSURLComponents* at [ptr + 0])
extern "C" fn body_urlc_init_empty(f: &mut abi::Frame) {
    let cls = objc::class_by_name("NSURLComponents");
    let obj = unsafe { objc::msg_send(cls, "new", &[]) };
    if f.indirect != 0 { wr64(f.indirect, obj); }
    f.ret1(obj);
}
crate::swift_entry!(obuntu_fnd_urlc_init_empty, body_urlc_init_empty);

extern "C" fn body_urlc_init_str(f: &mut abi::Frame) {
    let s = stdlib::string_to_rust(f.arg(0), f.arg(1));
    let ns_s = ns_str(&s);
    let cls = objc::class_by_name("NSURLComponents");
    let obj = unsafe { objc::msg_send(cls, "componentsWithString:", &[ns_s]) };
    interop::objc_release(ns_s);
    let ret = interop::objc_retain(obj);
    if f.indirect != 0 { wr64(f.indirect, ret); }
    f.ret1(ret);
}
crate::swift_entry!(obuntu_fnd_urlc_init_str, body_urlc_init_str);

extern "C" fn body_urlc_init_url(f: &mut abi::Frame) {
    let u = if f.arg(0) != 0 { rd64(f.arg(0)) } else { 0 };
    let ns_s = if u != 0 { unsafe { objc::msg_send(u, "absoluteString", &[]) } } else { 0 };
    let cls = objc::class_by_name("NSURLComponents");
    let obj = if ns_s != 0 { unsafe { objc::msg_send(cls, "componentsWithString:", &[ns_s]) } } else { 0 };
    let ret = interop::objc_retain(obj);
    if f.indirect != 0 { wr64(f.indirect, ret); }
    f.ret1(ret);
}
crate::swift_entry!(obuntu_fnd_urlc_init_url, body_urlc_init_url);

extern "C" fn body_urlc_url(f: &mut abi::Frame) {
    let c = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    let u = if c != 0 { unsafe { objc::msg_send(c, "URL", &[]) } } else { 0 };
    let ret = interop::objc_retain(u);
    if f.indirect != 0 { wr64(f.indirect, ret); }
    f.ret1(ret);
}
crate::swift_entry!(obuntu_fnd_urlc_url, body_urlc_url);

extern "C" fn body_urlc_string(f: &mut abi::Frame) { url_str_getter(f, "string", true); }
crate::swift_entry!(obuntu_fnd_urlc_string, body_urlc_string);

fn urlc_set_opt_str(f: &mut abi::Frame, sel: &str) {
    let c = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    if c == 0 { return; }
    let (w0, w1) = (f.arg(0), f.arg(1));
    if w1 == 0 {
        unsafe { objc::msg_send(c, sel, &[0]) };
    } else {
        let s = stdlib::string_to_rust(w0, w1);
        let ns_s = ns_str(&s);
        unsafe { objc::msg_send(c, sel, &[ns_s]) };
        interop::objc_release(ns_s);
    }
}

extern "C" fn body_urlc_set_scheme(f: &mut abi::Frame) { urlc_set_opt_str(f, "setScheme:"); }
crate::swift_entry!(obuntu_fnd_urlc_set_scheme, body_urlc_set_scheme);
extern "C" fn body_urlc_set_host(f: &mut abi::Frame) { urlc_set_opt_str(f, "setHost:"); }
crate::swift_entry!(obuntu_fnd_urlc_set_host, body_urlc_set_host);
extern "C" fn body_urlc_set_path(f: &mut abi::Frame) { urlc_set_opt_str(f, "setPath:"); }
crate::swift_entry!(obuntu_fnd_urlc_set_path, body_urlc_set_path);
extern "C" fn body_urlc_set_query(f: &mut abi::Frame) { urlc_set_opt_str(f, "setQuery:"); }
crate::swift_entry!(obuntu_fnd_urlc_set_query, body_urlc_set_query);
extern "C" fn body_urlc_set_frag(f: &mut abi::Frame) { urlc_set_opt_str(f, "setFragment:"); }
crate::swift_entry!(obuntu_fnd_urlc_set_frag, body_urlc_set_frag);
extern "C" fn body_urlc_set_user(f: &mut abi::Frame) { urlc_set_opt_str(f, "setUser:"); }
crate::swift_entry!(obuntu_fnd_urlc_set_user, body_urlc_set_user);
extern "C" fn body_urlc_set_pass(f: &mut abi::Frame) { urlc_set_opt_str(f, "setPassword:"); }
crate::swift_entry!(obuntu_fnd_urlc_set_pass, body_urlc_set_pass);
extern "C" fn body_urlc_set_port(f: &mut abi::Frame) {
    let c = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    if c == 0 { return; }
    let val = f.arg(0) as i64;
    let is_nil = (f.arg(1) & 1) != 0;
    if is_nil {
        unsafe { objc::msg_send(c, "setPort:", &[0]) };
    } else {
        let num = unsafe { objc::msg_send(objc::class_by_name("NSNumber"), "numberWithInteger:", &[val as u64]) };
        unsafe { objc::msg_send(c, "setPort:", &[num]) };
    }
}
crate::swift_entry!(obuntu_fnd_urlc_set_port, body_urlc_set_port);

extern "C" fn body_urlc_query_items(f: &mut abi::Frame) {
    let c = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    let ns_arr = if c != 0 { unsafe { objc::msg_send(c, "queryItems", &[]) } } else { 0 };
    if ns_arr == 0 {
        f.ret1(0);
        return;
    }
    let n = unsafe { objc::msg_send(ns_arr, "count", &[]) } as usize;
    let elem_md = super::swift_value::resolve("_$s10Foundation12URLQueryItemVN").unwrap_or_else(stdlib::md_int);
    let (buf, elems) = stdlib::alloc_array_storage(elem_md, n, n);
    for i in 0..n {
        let it = unsafe { objc::msg_send(ns_arr, "objectAtIndex:", &[i as u64]) };
        wr64(elems + (i * 8) as u64, interop::objc_retain(it));
    }
    f.ret1(buf);
}
crate::swift_entry!(obuntu_fnd_urlc_query_items, body_urlc_query_items);

extern "C" fn body_urlc_set_query_items(f: &mut abi::Frame) {
    let c = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    if c == 0 { return; }
    let items_arg = f.arg(0);
    if items_arg == 0 {
        unsafe { objc::msg_send(c, "setQueryItems:", &[0]) };
        return;
    }
    let array = super::heap::bridge_pointer(items_arg);
    let n = if array != 0 { rd64(array + 16) } else { 0 };
    let mut ns_items = Vec::with_capacity(n as usize);
    for i in 0..n {
        let it = rd64(array + 32 + 8 * i);
        if it != 0 {
            ns_items.push(it as bridge::Obj);
        }
    }
    let ns_arr = bridge::arr_new(&ns_items, false);
    unsafe { objc::msg_send(c, "setQueryItems:", &[ns_arr as u64]) };
    interop::objc_release(ns_arr as u64);
}
crate::swift_entry!(obuntu_fnd_urlc_set_query_items, body_urlc_set_query_items);

// URLQueryItem (backed by NSURLQueryItem* at [ptr + 0], matching swift_value::WRAPPERS)
extern "C" fn body_urlqi_init(f: &mut abi::Frame) {
    let name = stdlib::string_to_rust(f.arg(0), f.arg(1));
    let ns_name = ns_str(&name);
    let ns_val = if f.arg(3) != 0 {
        ns_str(&stdlib::string_to_rust(f.arg(2), f.arg(3)))
    } else {
        0
    };
    let cls = objc::class_by_name("NSURLQueryItem");
    let obj = unsafe { objc::msg_send(cls, "queryItemWithName:value:", &[ns_name, ns_val]) };
    interop::objc_release(ns_name);
    if ns_val != 0 { interop::objc_release(ns_val); }
    let ret = interop::objc_retain(obj);
    if f.indirect != 0 { wr64(f.indirect, ret); }
    f.ret1(ret);
}
crate::swift_entry!(obuntu_fnd_urlqi_init, body_urlqi_init);
extern "C" fn body_urlqi_name(f: &mut abi::Frame) {
    let q = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    let s = if q != 0 {
        super::overlays::nsstring_to_rust(unsafe { objc::msg_send(q, "name", &[]) })
    } else {
        String::new()
    };
    let (w0, w1) = stdlib::rust_to_string(&s);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_fnd_urlqi_name, body_urlqi_name);
extern "C" fn body_urlqi_val(f: &mut abi::Frame) {
    let q = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    let v = if q != 0 { unsafe { objc::msg_send(q, "value", &[]) } } else { 0 };
    if v == 0 {
        f.ret2(0, 0);
    } else {
        let (w0, w1) = stdlib::rust_to_string(&super::overlays::nsstring_to_rust(v));
        f.ret2(w0, w1);
    }
}
crate::swift_entry!(obuntu_fnd_urlqi_val, body_urlqi_val);
extern "C" fn body_urlqi_set_val(f: &mut abi::Frame) {
    if f.self_ == 0 { return; }
    let old = rd64(f.self_);
    let ns_name = if old != 0 { unsafe { objc::msg_send(old, "name", &[]) } } else { ns_str("") };
    let ns_val = if f.arg(1) != 0 {
        ns_str(&stdlib::string_to_rust(f.arg(0), f.arg(1)))
    } else {
        0
    };
    let obj = unsafe { objc::msg_send(objc::class_by_name("NSURLQueryItem"), "queryItemWithName:value:", &[ns_name, ns_val]) };
    if ns_val != 0 { interop::objc_release(ns_val); }
    let ret = interop::objc_retain(obj);
    wr64(f.self_, ret);
    if old != 0 { interop::objc_release(old); }
}
crate::swift_entry!(obuntu_fnd_urlqi_set_val, body_urlqi_set_val);

// URLRequest (backed by NSMutableURLRequest* at [ptr + 0])
extern "C" fn body_urlreq_init(f: &mut abi::Frame) {
    let u = if f.arg(0) != 0 { rd64(f.arg(0)) } else { 0 };
    let cls = objc::class_by_name("NSMutableURLRequest");
    let req = unsafe { objc::msg_send(cls, "requestWithURL:", &[u]) };
    let ret = interop::objc_retain(req);
    if f.indirect != 0 { wr64(f.indirect, ret); }
    f.ret1(ret);
}
crate::swift_entry!(obuntu_fnd_urlreq_init, body_urlreq_init);

extern "C" fn body_urlreq_to_ns(f: &mut abi::Frame) {
    let r = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    f.ret1(interop::objc_retain(r));
}
crate::swift_entry!(obuntu_fnd_urlreq_to_ns, body_urlreq_to_ns);

extern "C" fn body_urlreq_from_ns(f: &mut abi::Frame) {
    let r = interop::objc_retain(f.arg(0));
    if f.indirect != 0 { wr64(f.indirect, r); }
    f.ret1(r);
}
crate::swift_entry!(obuntu_fnd_urlreq_from_ns, body_urlreq_from_ns);

extern "C" fn body_urlreq_url_get(f: &mut abi::Frame) {
    let r = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    let u = if r != 0 { unsafe { objc::msg_send(r, "URL", &[]) } } else { 0 };
    let ret = interop::objc_retain(u);
    if f.indirect != 0 { wr64(f.indirect, ret); }
    f.ret1(ret);
}
crate::swift_entry!(obuntu_fnd_urlreq_url_get, body_urlreq_url_get);

extern "C" fn body_urlreq_url_set(f: &mut abi::Frame) {
    let r = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    let u = if f.arg(0) != 0 { rd64(f.arg(0)) } else { 0 };
    if r != 0 { unsafe { objc::msg_send(r, "setURL:", &[u]) }; }
}
crate::swift_entry!(obuntu_fnd_urlreq_url_set, body_urlreq_url_set);

extern "C" fn body_urlreq_method_get(f: &mut abi::Frame) { url_str_getter(f, "HTTPMethod", true); }
crate::swift_entry!(obuntu_fnd_urlreq_method_get, body_urlreq_method_get);
extern "C" fn body_urlreq_method_set(f: &mut abi::Frame) { urlc_set_opt_str(f, "setHTTPMethod:"); }
crate::swift_entry!(obuntu_fnd_urlreq_method_set, body_urlreq_method_set);

extern "C" fn body_urlreq_set_hdr(f: &mut abi::Frame) {
    let r = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    if r == 0 { return; }
    let val = if f.arg(1) != 0 { ns_str(&stdlib::string_to_rust(f.arg(0), f.arg(1))) } else { 0 };
    let field = ns_str(&stdlib::string_to_rust(f.arg(2), f.arg(3)));
    unsafe { objc::msg_send(r, "setValue:forHTTPHeaderField:", &[val, field]) };
    if val != 0 { interop::objc_release(val); }
    interop::objc_release(field);
}
crate::swift_entry!(obuntu_fnd_urlreq_set_hdr, body_urlreq_set_hdr);

extern "C" fn body_urlreq_add_hdr(f: &mut abi::Frame) {
    let r = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    if r == 0 { return; }
    let val = ns_str(&stdlib::string_to_rust(f.arg(0), f.arg(1)));
    let field = ns_str(&stdlib::string_to_rust(f.arg(2), f.arg(3)));
    unsafe { objc::msg_send(r, "addValue:forHTTPHeaderField:", &[val, field]) };
    interop::objc_release(val);
    interop::objc_release(field);
}
crate::swift_entry!(obuntu_fnd_urlreq_add_hdr, body_urlreq_add_hdr);

extern "C" fn body_urlreq_val_hdr(f: &mut abi::Frame) {
    let r = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    if r == 0 { f.ret2(0, 0); return; }
    let field = ns_str(&stdlib::string_to_rust(f.arg(0), f.arg(1)));
    let v = unsafe { objc::msg_send(r, "valueForHTTPHeaderField:", &[field]) };
    interop::objc_release(field);
    let (w0, w1) = ns_to_opt_string(v);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_fnd_urlreq_val_hdr, body_urlreq_val_hdr);

extern "C" fn body_urlreq_body_get(f: &mut abi::Frame) {
    let r = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    let d = if r != 0 { unsafe { objc::msg_send(r, "HTTPBody", &[]) } } else { 0 };
    let (w0, w1) = super::overlays::opt_data_from_ns(d);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_fnd_urlreq_body_get, body_urlreq_body_get);

extern "C" fn body_urlreq_body_set(f: &mut abi::Frame) {
    let r = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    // newValue: Data? (owned)
    let (w0, w1) = (f.arg(0), f.arg(1));
    let d = if w1 >> 60 == 0xf { 0 } else { super::overlays::data_words_to_nsdata(w0, w1) };
    if r != 0 { unsafe { objc::msg_send(r, "setHTTPBody:", &[d]) }; }
    interop::objc_release(d);
    super::overlays::data_release_words(w0, w1);
}
crate::swift_entry!(obuntu_fnd_urlreq_body_set, body_urlreq_body_set);

// Data methods (Darwin Swift 5 16-byte Data._Representation or legacy { nsdata, 0 })
// Non-mutating Data methods pass self by value in (arg(val_arg_idx), arg(val_arg_idx+1));
// NEVER dereference f.self_ first because on ARM64 x20 is callee-saved caller state (e.g. a small string).
fn data_self_bytes(f: &abi::Frame, val_arg_idx: usize) -> Vec<u8> {
    let (w0, w1) = (f.arg(val_arg_idx), f.arg(val_arg_idx + 1));
    if w0 != 0 || w1 != 0 {
        return super::overlays::data_words_to_vec(w0, w1);
    }
    if f.self_ >= 0x10000 && f.self_ < 0x0000_7fff_ffff_0000 && (f.self_ & 7) == 0 {
        if crate::frameworks::corefoundation::cf::type_id(f.self_ as *const std::ffi::c_void)
            == crate::frameworks::corefoundation::cf::TYPE_DATA as usize
        {
            return super::overlays::data_words_to_vec(f.self_, 0);
        }
    }
    Vec::new()
}

extern "C" fn body_data_count(f: &mut abi::Frame) {
    let bytes = data_self_bytes(f, 0);
    f.ret1(bytes.len() as u64);
}
crate::swift_entry!(obuntu_fnd_data_count, body_data_count);

extern "C" fn body_data_copy_bytes(f: &mut abi::Frame) {
    let dst = f.arg(0) as *mut u8;
    let cnt = f.arg(1) as usize;
    if dst.is_null() || cnt == 0 { return; }
    let bytes = data_self_bytes(f, 2);
    if !bytes.is_empty() {
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), dst, cnt.min(bytes.len())) };
    }
}
crate::swift_entry!(obuntu_fnd_data_copy_bytes, body_data_copy_bytes);

fn make_cocoa_error(code: i64) -> u64 {
    let dom = ns_str("NSCocoaErrorDomain");
    let cls = objc::class_by_name("NSError");
    let err = unsafe { objc::msg_send(cls, "errorWithDomain:code:userInfo:", &[dom, code as u64, 0]) };
    interop::objc_release(dom);
    interop::objc_retain(err)
}

extern "C" fn body_data_contents_of_url(f: &mut abi::Frame) {
    let u = if f.arg(0) != 0 { rd64(f.arg(0)) } else { 0 };
    let ns_p = if u != 0 { unsafe { objc::msg_send(u, "path", &[]) } } else { 0 };
    let path = if ns_p != 0 {
        let p = unsafe { objc::msg_send(ns_p, "UTF8String", &[]) };
        if p != 0 { abi::cstr(p) } else { String::new() }
    } else { String::new() };
    match std::fs::read(&path) {
        Ok(bytes) => {
            let (w0, w1) = super::overlays::data_from_bytes(&bytes);
            f.ret2(w0, w1);
        }
        Err(_) => {
            f.error = make_cocoa_error(260);
            f.ret2(0, 0);
        }
    }
}
crate::swift_entry!(obuntu_fnd_data_contents_of_url, body_data_contents_of_url);

extern "C" fn body_data_write_to_url(f: &mut abi::Frame) {
    let u = if f.arg(0) != 0 { rd64(f.arg(0)) } else { 0 };
    let ns_p = if u != 0 { unsafe { objc::msg_send(u, "path", &[]) } } else { 0 };
    let path = if ns_p != 0 {
        let p = unsafe { objc::msg_send(ns_p, "UTF8String", &[]) };
        if p != 0 { abi::cstr(p) } else { String::new() }
    } else { String::new() };
    let bytes = data_self_bytes(f, 2);
    if let Some(parent) = std::path::Path::new(&path).parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if std::fs::write(&path, &bytes).is_err() {
        f.error = make_cocoa_error(512);
    }
}
crate::swift_entry!(obuntu_fnd_data_write_to_url, body_data_write_to_url);

fn base64_encode_bytes(input: &[u8], opts: u64) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut raw = Vec::with_capacity(((input.len() + 2) / 3) * 4);
    let mut i = 0;
    while i < input.len() {
        let b0 = input[i] as u32;
        let b1 = if i + 1 < input.len() { input[i + 1] as u32 } else { 0 };
        let b2 = if i + 2 < input.len() { input[i + 2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        raw.push(TABLE[((triple >> 18) & 0x3f) as usize]);
        raw.push(TABLE[((triple >> 12) & 0x3f) as usize]);
        raw.push(if i + 1 < input.len() { TABLE[((triple >> 6) & 0x3f) as usize] } else { b'=' });
        raw.push(if i + 2 < input.len() { TABLE[(triple & 0x3f) as usize] } else { b'=' });
        i += 3;
    }
    let line_len = if opts & 1 != 0 {
        64
    } else if opts & 2 != 0 {
        76
    } else {
        0
    };
    if line_len == 0 || raw.len() <= line_len {
        return String::from_utf8(raw).unwrap_or_default();
    }
    let sep: &[u8] = match (opts & 16 != 0, opts & 32 != 0) {
        (true, true) | (false, false) => b"\r\n",
        (true, false) => b"\r",
        (false, true) => b"\n",
    };
    let mut out = Vec::with_capacity(raw.len() + (raw.len() / line_len) * 2);
    for (idx, chunk) in raw.chunks(line_len).enumerate() {
        if idx > 0 {
            out.extend_from_slice(sep);
        }
        out.extend_from_slice(chunk);
    }
    String::from_utf8(out).unwrap_or_default()
}

fn base64_decode_str(s: &str, opts: u64) -> Option<Vec<u8>> {
    let ignore_unknown = (opts & 1) != 0;
    let mut vals = Vec::with_capacity(s.len());
    let mut pad = 0usize;
    for b in s.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => {
                pad += 1;
                continue;
            }
            b' ' | b'\t' | b'\r' | b'\n' if ignore_unknown => continue,
            _ if ignore_unknown => continue,
            _ => return None,
        };
        if pad > 0 {
            return None;
        }
        vals.push(v);
    }
    let total = vals.len() + pad;
    if total % 4 != 0 && !ignore_unknown {
        return None;
    }
    let mut out = Vec::with_capacity((vals.len() * 3) / 4);
    let mut i = 0;
    while i + 1 < vals.len() {
        let a = vals[i] as u32;
        let b = vals[i + 1] as u32;
        out.push(((a << 2) | (b >> 4)) as u8);
        if i + 2 < vals.len() {
            let c = vals[i + 2] as u32;
            out.push((((b & 0xf) << 4) | (c >> 2)) as u8);
            if i + 3 < vals.len() {
                let d = vals[i + 3] as u32;
                out.push((((c & 0x3) << 6) | d) as u8);
            }
        }
        i += 4;
    }
    Some(out)
}

extern "C" fn body_data_base64_encoded_string(f: &mut abi::Frame) {
    let opts = f.arg(0);
    let bytes = super::overlays::data_words_to_vec(f.arg(1), f.arg(2));
    let encoded = base64_encode_bytes(&bytes, opts);
    let (w0, w1) = stdlib::rust_to_string(&encoded);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_fnd_data_base64_encoded_string, body_data_base64_encoded_string);

extern "C" fn body_data_init_base64(f: &mut abi::Frame) {
    let s = stdlib::string_to_rust(f.arg(0), f.arg(1));
    let opts = f.arg(2);
    match base64_decode_str(&s, opts) {
        Some(bytes) => {
            let (w0, w1) = super::overlays::data_from_bytes(&bytes);
            f.ret2(w0, w1);
        }
        None => {
            let (w0, w1) = super::overlays::DATA_NIL;
            f.ret2(w0, w1);
        }
    }
}
crate::swift_entry!(obuntu_fnd_data_init_base64, body_data_init_base64);

extern "C" fn body_data_append_data(f: &mut abi::Frame) {
    let other = super::overlays::data_words_to_vec(f.arg(0), f.arg(1));
    if f.self_ >= 0x10000 && f.self_ < 0x0000_8000_0000_0000 {
        let old0 = rd64(f.self_);
        let old1 = rd64(f.self_ + 8);
        let mut combined = super::overlays::data_words_to_vec(old0, old1);
        combined.extend_from_slice(&other);
        let (nw0, nw1) = super::overlays::data_from_bytes(&combined);
        wr64(f.self_, nw0);
        wr64(f.self_ + 8, nw1);
        super::overlays::data_release_words(old0, old1);
    }
}
crate::swift_entry!(obuntu_fnd_data_append_data, body_data_append_data);

extern "C" fn body_data_subdata(f: &mut abi::Frame) {
    let lo = f.arg(0) as usize;
    let hi = f.arg(1) as usize;
    let bytes = super::overlays::data_words_to_vec(f.arg(2), f.arg(3));
    let start = lo.min(bytes.len());
    let end = hi.min(bytes.len()).max(start);
    let (w0, w1) = super::overlays::data_from_bytes(&bytes[start..end]);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_fnd_data_subdata, body_data_subdata);

extern "C" fn body_data_range_of(f: &mut abi::Frame) {
    let needle = super::overlays::data_words_to_vec(f.arg(0), f.arg(1));
    let opts = f.arg(2);
    let lo = f.arg(3) as usize;
    let hi = f.arg(4) as usize;
    let hay = super::overlays::data_words_to_vec(f.arg(5), f.arg(6));
    let start = lo.min(hay.len());
    let end = hi.min(hay.len()).max(start);
    let slice = &hay[start..end];
    if needle.is_empty() || needle.len() > slice.len() {
        f.ret[0] = 0;
        f.ret[1] = 0;
        f.ret[2] = 1; // Optional.none
        return;
    }
    let backwards = (opts & 1) != 0;
    let anchored = (opts & 2) != 0;
    let found = if anchored {
        if backwards {
            if slice.ends_with(&needle) { Some(slice.len() - needle.len()) } else { None }
        } else if slice.starts_with(&needle) {
            Some(0)
        } else {
            None
        }
    } else if backwards {
        slice.windows(needle.len()).rposition(|w| w == needle.as_slice())
    } else {
        slice.windows(needle.len()).position(|w| w == needle.as_slice())
    };
    if let Some(pos) = found {
        f.ret[0] = (start + pos) as u64;
        f.ret[1] = (start + pos + needle.len()) as u64;
        f.ret[2] = 0; // Optional.some
    } else {
        f.ret[0] = 0;
        f.ret[1] = 0;
        f.ret[2] = 1; // Optional.none
    }
}
crate::swift_entry!(obuntu_fnd_data_range_of, body_data_range_of);

extern "C" fn body_data_hash_value(f: &mut abi::Frame) {
    let bytes = super::overlays::data_words_to_vec(f.arg(0), f.arg(1));
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in &bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    f.ret1(h);
}
crate::swift_entry!(obuntu_fnd_data_hash_value, body_data_hash_value);

extern "C" fn body_data_hash_into(f: &mut abi::Frame) {
    let hasher = f.arg(0);
    let bytes = super::overlays::data_words_to_vec(f.arg(1), f.arg(2));
    if hasher >= 0x10000 {
        let mut h = rd64(hasher);
        for &b in &bytes {
            h ^= b as u64;
            h = h.wrapping_mul(0x100_0000_01b3);
        }
        wr64(hasher, h);
    }
}
crate::swift_entry!(obuntu_fnd_data_hash_into, body_data_hash_into);

extern "C" fn body_data_with_unsafe_bytes(f: &mut abi::Frame) {
    let fn_ptr = f.arg(0);
    let ctx = f.arg(1);
    let bytes = data_self_bytes(f, 2);
    if fn_ptr != 0 {
        let mut c = abi::SwiftCall { func: fn_ptr, self_: ctx, indirect: f.indirect, ..Default::default() };
        c.gpr[0] = if bytes.is_empty() { 0 } else { bytes.as_ptr() as u64 };
        c.gpr[1] = bytes.len() as u64;
        abi::invoke(&mut c);
        f.ret2(c.ret[0], c.ret[1]);
        f.error = c.error;
    }
}
crate::swift_entry!(obuntu_fnd_data_with_unsafe_bytes, body_data_with_unsafe_bytes);

// ---------------------------------------------------------------- JSONEncoder & JSONDecoder

struct JsonCoderState {
    user_info: u64,
    formatting: u64,
    allows_json5: bool,
}

fn json_coders() -> &'static Mutex<HashMap<u64, JsonCoderState>> {
    static M: OnceLock<Mutex<HashMap<u64, JsonCoderState>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

extern "C" fn body_json_coder_init(f: &mut abi::Frame) {
    let obj = f.self_;
    if obj != 0 {
        json_coders().lock().unwrap().insert(
            obj,
            JsonCoderState {
                user_info: stdlib::empty_dict_singleton(),
                formatting: 0,
                allows_json5: false,
            },
        );
    }
    f.ret1(obj);
}
crate::swift_entry!(obuntu_fnd_json_coder_init, body_json_coder_init);

extern "C" fn body_json_coder_set_noop(_f: &mut abi::Frame) {}
crate::swift_entry!(obuntu_fnd_json_coder_set_noop, body_json_coder_set_noop);

extern "C" fn body_json_coder_set_fmt(f: &mut abi::Frame) {
    if let Some(st) = json_coders().lock().unwrap().get_mut(&f.self_) {
        st.formatting = f.arg(0);
    }
}
crate::swift_entry!(obuntu_fnd_json_coder_set_fmt, body_json_coder_set_fmt);

extern "C" fn body_json_coder_set_json5(f: &mut abi::Frame) {
    if let Some(st) = json_coders().lock().unwrap().get_mut(&f.self_) {
        st.allows_json5 = f.arg(0) & 1 != 0;
    }
}
crate::swift_entry!(obuntu_fnd_json_coder_set_json5, body_json_coder_set_json5);

extern "C" fn body_json_coder_userinfo_get(f: &mut abi::Frame) {
    let d = json_coders()
        .lock()
        .unwrap()
        .get(&f.self_)
        .map(|s| s.user_info)
        .unwrap_or_else(stdlib::empty_dict_singleton);
    f.ret1(d);
}
crate::swift_entry!(obuntu_fnd_json_coder_userinfo_get, body_json_coder_userinfo_get);

extern "C" fn body_json_userinfo_modify_resume(f: &mut abi::Frame) {
    let coro_buf = f.arg(0);
    if coro_buf != 0 {
        let obj = rd64(coro_buf);
        let slot = rd64(coro_buf + 8);
        if slot != 0 {
            if let Some(st) = json_coders().lock().unwrap().get_mut(&obj) {
                st.user_info = rd64(slot);
            }
        }
    }
}
crate::swift_entry!(obuntu_fnd_json_userinfo_modify_resume, body_json_userinfo_modify_resume);

extern "C" fn body_json_coder_userinfo_modify(f: &mut abi::Frame) {
    let coro_buf = f.arg(0);
    let d = json_coders()
        .lock()
        .unwrap()
        .get(&f.self_)
        .map(|s| s.user_info)
        .unwrap_or_else(stdlib::empty_dict_singleton);
    let slot = abi::alloc_permanent(8, 8);
    wr64(slot, d);
    if coro_buf != 0 {
        wr64(coro_buf, f.self_);
        wr64(coro_buf + 8, slot);
    }
    f.ret2(crate::entry_addr!(obuntu_fnd_json_userinfo_modify_resume), slot);
}
crate::swift_entry!(obuntu_fnd_json_coder_userinfo_modify, body_json_coder_userinfo_modify);

extern "C" fn body_json_fmt_pretty(f: &mut abi::Frame) { f.ret1(1); }
crate::swift_entry!(obuntu_fnd_json_fmt_pretty, body_json_fmt_pretty);
extern "C" fn body_json_fmt_sorted(f: &mut abi::Frame) { f.ret1(2); }
crate::swift_entry!(obuntu_fnd_json_fmt_sorted, body_json_fmt_sorted);
extern "C" fn body_json_fmt_noslash(f: &mut abi::Frame) { f.ret1(8); }
crate::swift_entry!(obuntu_fnd_json_fmt_noslash, body_json_fmt_noslash);

fn json_escape_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn encode_swift_value_to_json(ptr: u64, md: u64) -> String {
    if ptr == 0 || md == 0 {
        return "null".to_string();
    }
    if md == stdlib::md_string() {
        return json_escape_str(&stdlib::string_to_rust(rd64(ptr), rd64(ptr + 8)));
    }
    if md == stdlib::md_bool() {
        return if super::abi::rd8(ptr) & 1 != 0 { "true".into() } else { "false".into() };
    }
    if md == stdlib::md_int() {
        return format!("{}", rd64(ptr) as i64);
    }
    if md == stdlib::md_uint() {
        return format!("{}", rd64(ptr));
    }
    if md == stdlib::md_double() {
        let v = f64::from_bits(rd64(ptr));
        return if v.is_finite() { format!("{v}") } else { "0".into() };
    }
    if md == stdlib::md_float() {
        let v = f32::from_bits(super::abi::rd32(ptr));
        return if v.is_finite() { format!("{v}") } else { "0".into() };
    }
    let td = super::generic::descriptor_of(md);
    if td == stdlib::desc_array() {
        let storage = rd64(ptr);
        if storage == 0 || storage == stdlib::empty_array_storage() {
            return "[]".into();
        }
        let elem = rd64(super::generic::generic_args_ptr(md));
        let n = rd64(storage + 16) as usize;
        let am = super::metadata::align_mask_of(elem).max(7);
        let stride = super::metadata::stride_of(elem) as u64;
        let base = storage + ((32 + am) & !am) as u64;
        let mut items = Vec::with_capacity(n.min(4096));
        for i in 0..n.min(4096) {
            items.push(encode_swift_value_to_json(base + (i as u64) * stride, elem));
        }
        return format!("[{}]", items.join(","));
    }
    if td == stdlib::desc_dictionary() {
        let storage = rd64(ptr);
        if storage == 0 || storage == stdlib::empty_dict_singleton() {
            return "{}".into();
        }
        let ga = super::generic::generic_args_ptr(md);
        let k_ty = rd64(ga);
        let v_ty = rd64(ga + 8);
        let scale = super::abi::rd8(storage + 32);
        let nb = if scale == 0 { 0 } else { 1usize << scale };
        let rk = rd64(storage + 48);
        let rv = rd64(storage + 56);
        let ks = super::metadata::stride_of(k_ty) as u64;
        let vs = super::metadata::stride_of(v_ty) as u64;
        let mut pairs = Vec::new();
        for b in 0..nb.min(4096) {
            let w = rd64(storage + 64 + ((b >> 6) as u64) * 8);
            if (w & (1u64 << (b & 63))) != 0 {
                let k_str = if k_ty == stdlib::md_string() {
                    let kp = rk + (b as u64) * ks;
                    stdlib::string_to_rust(rd64(kp), rd64(kp + 8))
                } else {
                    stdlib::describe_value(rk + (b as u64) * ks, k_ty)
                };
                let v_json = encode_swift_value_to_json(rv + (b as u64) * vs, v_ty);
                pairs.push(format!("{}:{}", json_escape_str(&k_str), v_json));
            }
        }
        return format!("{{{}}}", pairs.join(","));
    }
    "{}".into()
}

extern "C" fn body_json_encode(f: &mut abi::Frame) {
    let val_ptr = f.arg(0);
    let val_md = f.arg(1);
    let json = encode_swift_value_to_json(val_ptr, val_md);
    let (w0, w1) = super::overlays::data_from_bytes(json.as_bytes());
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_fnd_json_encode, body_json_encode);

extern "C" fn body_json_decode(f: &mut abi::Frame) {
    let out = f.indirect;
    let ty_md = f.arg(0);
    let bytes = super::overlays::data_words_to_vec(f.arg(1), f.arg(2));
    let text = String::from_utf8_lossy(&bytes).trim().to_string();
    if ty_md == stdlib::md_string() && text.starts_with('"') && text.ends_with('"') && text.len() >= 2 {
        let inner = &text[1..text.len() - 1];
        let (w0, w1) = stdlib::rust_to_string(inner);
        if out != 0 { wr64(out, w0); wr64(out + 8, w1); }
        f.ret2(w0, w1);
        return;
    }
    if ty_md == stdlib::md_int() {
        if let Ok(v) = text.parse::<i64>() {
            if out != 0 { wr64(out, v as u64); }
            f.ret1(v as u64);
            return;
        }
    }
    if ty_md == stdlib::md_bool() {
        if text == "true" || text == "false" {
            let b = u64::from(text == "true");
            if out != 0 { wr8(out, b as u8); }
            f.ret1(b);
            return;
        }
    }
    // Throw real NSCocoaErrorDomain dataCorrupted (4864) when unable to decode complex Decodable
    f.error = make_cocoa_error(4864);
}
crate::swift_entry!(obuntu_fnd_json_decode, body_json_decode);

// ---------------------------------------------------------------- PropertyListEncoder & PropertyListDecoder

struct PlistCoderState {
    user_info: u64,
    output_format: i64,
}

fn plist_coders() -> &'static Mutex<HashMap<u64, PlistCoderState>> {
    static M: OnceLock<Mutex<HashMap<u64, PlistCoderState>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn init_plist_coder_state(obj: u64) {
    if obj != 0 {
        plist_coders().lock().unwrap().insert(
            obj,
            PlistCoderState {
                user_info: stdlib::empty_dict_singleton(),
                output_format: FMT_BINARY,
            },
        );
    }
}

extern "C" fn body_plist_coder_init(f: &mut abi::Frame) {
    let obj = f.self_;
    init_plist_coder_state(obj);
    f.ret1(obj);
}
crate::swift_entry!(obuntu_fnd_plist_coder_init, body_plist_coder_init);

extern "C" fn body_plist_encoder_alloc_init(f: &mut abi::Frame) {
    let md = if f.self_ >= 0x10000 { f.self_ } else { overlays::md_plist_encoder() };
    let obj = heap::swift_allocObject(md, 64, 7);
    init_plist_coder_state(obj);
    f.ret1(obj);
}
crate::swift_entry!(obuntu_fnd_plist_encoder_alloc_init, body_plist_encoder_alloc_init);

extern "C" fn body_plist_decoder_alloc_init(f: &mut abi::Frame) {
    let md = if f.self_ >= 0x10000 { f.self_ } else { overlays::md_plist_decoder() };
    let obj = heap::swift_allocObject(md, 64, 7);
    init_plist_coder_state(obj);
    f.ret1(obj);
}
crate::swift_entry!(obuntu_fnd_plist_decoder_alloc_init, body_plist_decoder_alloc_init);

extern "C" fn body_plist_encoder_set_format(f: &mut abi::Frame) {
    let mut g = plist_coders().lock().unwrap();
    let st = g.entry(f.self_).or_insert(PlistCoderState {
        user_info: stdlib::empty_dict_singleton(),
        output_format: FMT_BINARY,
    });
    st.output_format = f.arg(0) as i64;
}
crate::swift_entry!(obuntu_fnd_plist_encoder_set_format, body_plist_encoder_set_format);

extern "C" fn body_plist_encoder_get_format(f: &mut abi::Frame) {
    let fmt = plist_coders()
        .lock()
        .unwrap()
        .get(&f.self_)
        .map(|s| s.output_format)
        .unwrap_or(FMT_BINARY);
    f.ret1(fmt as u64);
}
crate::swift_entry!(obuntu_fnd_plist_encoder_get_format, body_plist_encoder_get_format);

extern "C" fn body_plist_format_modify_resume(f: &mut abi::Frame) {
    let coro_buf = f.arg(0);
    if coro_buf != 0 {
        let obj = rd64(coro_buf);
        let slot = rd64(coro_buf + 8);
        if slot != 0 {
            let mut g = plist_coders().lock().unwrap();
            let st = g.entry(obj).or_insert(PlistCoderState {
                user_info: stdlib::empty_dict_singleton(),
                output_format: FMT_BINARY,
            });
            st.output_format = rd64(slot) as i64;
        }
    }
}
crate::swift_entry!(obuntu_fnd_plist_format_modify_resume, body_plist_format_modify_resume);

extern "C" fn body_plist_encoder_modify_format(f: &mut abi::Frame) {
    let coro_buf = f.arg(0);
    let fmt = plist_coders()
        .lock()
        .unwrap()
        .get(&f.self_)
        .map(|s| s.output_format)
        .unwrap_or(FMT_BINARY);
    let slot = abi::alloc_permanent(8, 8);
    wr64(slot, fmt as u64);
    if coro_buf != 0 {
        wr64(coro_buf, f.self_);
        wr64(coro_buf + 8, slot);
    }
    f.ret2(crate::entry_addr!(obuntu_fnd_plist_format_modify_resume), slot);
}
crate::swift_entry!(obuntu_fnd_plist_encoder_modify_format, body_plist_encoder_modify_format);

extern "C" fn body_plist_coder_userinfo_get(f: &mut abi::Frame) {
    let d = plist_coders()
        .lock()
        .unwrap()
        .get(&f.self_)
        .map(|s| s.user_info)
        .unwrap_or_else(stdlib::empty_dict_singleton);
    f.ret1(d);
}
crate::swift_entry!(obuntu_fnd_plist_coder_userinfo_get, body_plist_coder_userinfo_get);

extern "C" fn body_plist_coder_userinfo_set(f: &mut abi::Frame) {
    let mut g = plist_coders().lock().unwrap();
    let st = g.entry(f.self_).or_insert(PlistCoderState {
        user_info: stdlib::empty_dict_singleton(),
        output_format: FMT_BINARY,
    });
    st.user_info = f.arg(0);
}
crate::swift_entry!(obuntu_fnd_plist_coder_userinfo_set, body_plist_coder_userinfo_set);

extern "C" fn body_plist_userinfo_modify_resume(f: &mut abi::Frame) {
    let coro_buf = f.arg(0);
    if coro_buf != 0 {
        let obj = rd64(coro_buf);
        let slot = rd64(coro_buf + 8);
        if slot != 0 {
            let mut g = plist_coders().lock().unwrap();
            let st = g.entry(obj).or_insert(PlistCoderState {
                user_info: stdlib::empty_dict_singleton(),
                output_format: FMT_BINARY,
            });
            st.user_info = rd64(slot);
        }
    }
}
crate::swift_entry!(obuntu_fnd_plist_userinfo_modify_resume, body_plist_userinfo_modify_resume);

extern "C" fn body_plist_coder_userinfo_modify(f: &mut abi::Frame) {
    let coro_buf = f.arg(0);
    let d = plist_coders()
        .lock()
        .unwrap()
        .get(&f.self_)
        .map(|s| s.user_info)
        .unwrap_or_else(stdlib::empty_dict_singleton);
    let slot = abi::alloc_permanent(8, 8);
    wr64(slot, d);
    if coro_buf != 0 {
        wr64(coro_buf, f.self_);
        wr64(coro_buf + 8, slot);
    }
    f.ret2(crate::entry_addr!(obuntu_fnd_plist_userinfo_modify_resume), slot);
}
crate::swift_entry!(obuntu_fnd_plist_coder_userinfo_modify, body_plist_coder_userinfo_modify);

fn uuid_bytes_to_string(ptr: u64) -> String {
    let mut b = [0u8; 16];
    unsafe { std::ptr::copy_nonoverlapping(ptr as *const u8, b.as_mut_ptr(), 16) };
    format!(
        "{:02X}{:02X}{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

fn parse_uuid_bytes(s: &str) -> Option<[u8; 16]> {
    let hex: String = s.chars().filter(|&c| c != '-').collect();
    if hex.len() != 32 || !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let mut b = [0u8; 16];
    for i in 0..16 {
        b[i] = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(b)
}

fn encode_swift_value_to_plist(ptr: u64, md: u64, depth: usize) -> Result<PValue, i64> {
    if depth > 64 {
        return Err(4866);
    }
    if ptr == 0 || md == 0 {
        return Ok(PValue::Null);
    }
    if metadata::kind(md) == metadata::K_OPTIONAL {
        let wrapped = rd64(generic::generic_args_ptr(md));
        if wrapped == 0 || metadata::vwt_get_tag_sp(wrapped, ptr, 1) != 0 {
            return Ok(PValue::Null);
        }
        return encode_swift_value_to_plist(ptr, wrapped, depth + 1);
    }
    if md == stdlib::md_string() {
        return Ok(PValue::String(stdlib::string_to_rust(rd64(ptr), rd64(ptr + 8))));
    }
    if md == stdlib::md_bool() {
        return Ok(PValue::Bool(abi::rd8(ptr) & 1 != 0));
    }
    if let Some((bits, signed)) = protocols::integer(md) {
        return Ok(PValue::Int(protocols::load_int(ptr, bits / 8, signed)));
    }
    if md == stdlib::md_double() || md == stdlib::md_cgfloat() {
        return Ok(PValue::Real(f64::from_bits(rd64(ptr))));
    }
    if md == stdlib::md_float() {
        return Ok(PValue::Real(f32::from_bits(rd32(ptr)) as f64));
    }
    if md == overlays::md_data() {
        return Ok(PValue::Data(overlays::data_words_to_vec(rd64(ptr), rd64(ptr + 8))));
    }
    if md == overlays::md_date() {
        return Ok(PValue::Date(f64::from_bits(rd64(ptr))));
    }
    if md == overlays::md_uuid() {
        return Ok(PValue::String(uuid_bytes_to_string(ptr)));
    }
    if md == overlays::md_url() {
        let ns = rd64(ptr);
        if ns == 0 {
            return Ok(PValue::Null);
        }
        let s_obj = unsafe { objc::msg_send(ns, "absoluteString", &[]) };
        let s = overlays::nsstring_to_rust(s_obj);
        return Ok(PValue::Dict(vec![("relative".to_string(), PValue::String(s))]));
    }
    let td = generic::descriptor_of(md);
    if td == stdlib::desc_array() || td == stdlib::desc_contiguous_array() {
        let storage = rd64(ptr);
        if storage == 0 || storage == stdlib::empty_array_storage() {
            return Ok(PValue::Array(Vec::new()));
        }
        let elem = rd64(generic::generic_args_ptr(md));
        if heap::bridge_is_objc(storage) {
            let ns = heap::bridge_pointer(storage);
            let cnt = unsafe { objc::msg_send(ns, "count", &[]) } as usize;
            let mut items = Vec::with_capacity(cnt.min(65536));
            for i in 0..cnt.min(65536) {
                let obj = unsafe { objc::msg_send(ns, "objectAtIndex:", &[i as u64]) };
                if let Some(pv) = plist::from_cf(obj as *const std::ffi::c_void) {
                    items.push(pv);
                } else {
                    items.push(PValue::Null);
                }
            }
            return Ok(PValue::Array(items));
        }
        let p = heap::bridge_pointer(storage);
        let n = rd64(p + 16) as usize;
        let base = stdlib::array_storage_elems(p, elem);
        let stride = metadata::stride_of(elem) as u64;
        let mut items = Vec::with_capacity(n.min(65536));
        for i in 0..n.min(65536) {
            items.push(encode_swift_value_to_plist(base + (i as u64) * stride, elem, depth + 1)?);
        }
        return Ok(PValue::Array(items));
    }
    if td == stdlib::desc_set() {
        let storage = rd64(ptr);
        let elem = rd64(generic::generic_args_ptr(md));
        let entries = stdlib::dict_occupied_entries(storage, elem, 0, true);
        let mut items = Vec::with_capacity(entries.len());
        for (kp, _) in entries {
            items.push(encode_swift_value_to_plist(kp, elem, depth + 1)?);
        }
        return Ok(PValue::Array(items));
    }
    if td == stdlib::desc_dictionary() {
        let storage = rd64(ptr);
        if storage == 0 || storage == stdlib::empty_dict_singleton() {
            return Ok(PValue::Dict(Vec::new()));
        }
        let ga = generic::generic_args_ptr(md);
        let k_ty = rd64(ga);
        let v_ty = rd64(ga + 8);
        let entries = stdlib::dict_occupied_entries(storage, k_ty, v_ty, false);
        let mut pairs = Vec::with_capacity(entries.len());
        for (kp, vp) in entries {
            let k_str = if k_ty == stdlib::md_string() {
                stdlib::string_to_rust(rd64(kp), rd64(kp + 8))
            } else {
                stdlib::describe_value(kp, k_ty)
            };
            let pv = encode_swift_value_to_plist(vp, v_ty, depth + 1)?;
            pairs.push((k_str, pv));
        }
        return Ok(PValue::Dict(pairs));
    }
    match metadata::kind(md) {
        metadata::K_STRUCT => {
            if td >= 0x10000 {
                let fd = desc::fields(td);
                let recs = desc::field_records(fd);
                let fov = desc::struct_field_offset_vector_offset(td) as u64;
                if !recs.is_empty() && fov != 0 {
                    let ga = generic::generic_args_ptr(md);
                    let mut pairs = Vec::with_capacity(recs.len());
                    for (i, r) in recs.iter().enumerate() {
                        let off = rd32(md + fov * 8 + (i as u64) * 4) as u64;
                        let fty = if r.mangled_type != 0 {
                            demangle::resolve_mangled_type(r.mangled_type, demangle::mangled_name_len(r.mangled_type), td, ga)
                        } else {
                            0
                        };
                        if fty == 0 || r.name.is_empty() {
                            continue;
                        }
                        if metadata::kind(fty) == metadata::K_OPTIONAL {
                            let wrapped = rd64(generic::generic_args_ptr(fty));
                            if wrapped == 0 || metadata::vwt_get_tag_sp(wrapped, ptr + off, 1) != 0 {
                                continue;
                            }
                            let pv = encode_swift_value_to_plist(ptr + off, wrapped, depth + 1)?;
                            pairs.push((r.name.clone(), pv));
                        } else {
                            let pv = encode_swift_value_to_plist(ptr + off, fty, depth + 1)?;
                            pairs.push((r.name.clone(), pv));
                        }
                    }
                    return Ok(PValue::Dict(pairs));
                }
            }
            Ok(PValue::Dict(Vec::new()))
        }
        metadata::K_CLASS => {
            let obj = rd64(ptr);
            if obj < 0x10000 || (obj & heap::OBJC_TAG_BITS) != 0 {
                return Ok(PValue::Null);
            }
            if let Some(pv) = plist::from_cf(obj as *const std::ffi::c_void) {
                return Ok(pv);
            }
            let dyn_md = rd64(obj);
            let cls_md = if dyn_md >= 0x10000 && metadata::is_class_kind(dyn_md) { dyn_md } else { md };
            let cls_d = generic::descriptor_of(cls_md);
            if cls_d >= 0x10000 && desc::is_type(cls_d) {
                let fd = desc::fields(cls_d);
                let recs = desc::field_records(fd);
                let fov = desc::class_field_offset_vector_offset_raw(cls_d) as u64;
                if !recs.is_empty() && fov != 0 {
                    let ga = generic::generic_args_ptr(cls_md);
                    let mut pairs = Vec::with_capacity(recs.len());
                    for (i, r) in recs.iter().enumerate() {
                        let off = rd64(cls_md + (fov + i as u64) * 8);
                        if off < 16 || off > 65536 || r.name.is_empty() {
                            continue;
                        }
                        let fty = if r.mangled_type != 0 {
                            demangle::resolve_mangled_type(r.mangled_type, demangle::mangled_name_len(r.mangled_type), cls_d, ga)
                        } else {
                            0
                        };
                        if fty == 0 {
                            continue;
                        }
                        if metadata::kind(fty) == metadata::K_OPTIONAL {
                            let wrapped = rd64(generic::generic_args_ptr(fty));
                            if wrapped == 0 || metadata::vwt_get_tag_sp(wrapped, obj + off, 1) != 0 {
                                continue;
                            }
                            let pv = encode_swift_value_to_plist(obj + off, wrapped, depth + 1)?;
                            pairs.push((r.name.clone(), pv));
                        } else {
                            let pv = encode_swift_value_to_plist(obj + off, fty, depth + 1)?;
                            pairs.push((r.name.clone(), pv));
                        }
                    }
                    return Ok(PValue::Dict(pairs));
                }
            }
            Ok(PValue::Dict(Vec::new()))
        }
        metadata::K_ENUM => {
            if td >= 0x10000 {
                let tag = metadata::vwt_get_enum_tag(md, ptr) as usize;
                let recs = desc::field_records(desc::fields(td));
                if let Some(r) = recs.get(tag) {
                    if !r.name.is_empty() {
                        return Ok(PValue::String(r.name.clone()));
                    }
                }
                return Ok(PValue::Int(tag as i128));
            }
            Ok(PValue::Null)
        }
        _ => Ok(PValue::Dict(Vec::new())),
    }
}

fn decode_plist_to_swift(pv: &PValue, ty_md: u64, out: u64, depth: usize) -> Result<(), i64> {
    if depth > 64 || out == 0 || ty_md == 0 {
        return Err(4864);
    }
    if metadata::kind(ty_md) == metadata::K_OPTIONAL {
        let wrapped = rd64(generic::generic_args_ptr(ty_md));
        if wrapped == 0 {
            return Err(4864);
        }
        let is_null = matches!(pv, PValue::Null)
            || matches!(pv, PValue::String(s) if s == "$null");
        if is_null {
            let sz = metadata::size_of(ty_md);
            unsafe { std::ptr::write_bytes(out as *mut u8, 0, sz) };
            metadata::vwt_store_tag_sp(wrapped, out, 1, 1);
            return Ok(());
        }
        decode_plist_to_swift(pv, wrapped, out, depth + 1)?;
        metadata::vwt_store_tag_sp(wrapped, out, 0, 1);
        return Ok(());
    }
    if ty_md == stdlib::md_string() {
        let s = match pv {
            PValue::String(s) => s.as_str(),
            _ => return Err(4864),
        };
        let (w0, w1) = stdlib::rust_to_string(s);
        wr64(out, w0);
        wr64(out + 8, w1);
        return Ok(());
    }
    if ty_md == stdlib::md_bool() {
        let b = match pv {
            PValue::Bool(b) => *b,
            PValue::Int(i) => *i != 0,
            _ => return Err(4864),
        };
        wr8(out, u8::from(b));
        return Ok(());
    }
    if let Some((bits, signed)) = protocols::integer(ty_md) {
        let n = match pv {
            PValue::Int(i) => *i,
            PValue::Real(r) if r.is_finite() && r.fract() == 0.0 => *r as i128,
            PValue::Bool(b) => i128::from(*b),
            _ => return Err(4864),
        };
        if protocols::store_int(out, n, bits / 8, signed) {
            return Err(4864);
        }
        return Ok(());
    }
    if ty_md == stdlib::md_double() || ty_md == stdlib::md_cgfloat() {
        let v = match pv {
            PValue::Real(r) => *r,
            PValue::Int(i) => *i as f64,
            _ => return Err(4864),
        };
        wr64(out, v.to_bits());
        return Ok(());
    }
    if ty_md == stdlib::md_float() {
        let v = match pv {
            PValue::Real(r) => *r as f32,
            PValue::Int(i) => *i as f32,
            _ => return Err(4864),
        };
        wr32(out, v.to_bits());
        return Ok(());
    }
    if ty_md == overlays::md_data() {
        let bytes = match pv {
            PValue::Data(b) => b.as_slice(),
            _ => return Err(4864),
        };
        let (w0, w1) = overlays::data_from_bytes(bytes);
        wr64(out, w0);
        wr64(out + 8, w1);
        return Ok(());
    }
    if ty_md == overlays::md_date() {
        let t = match pv {
            PValue::Date(t) => *t,
            PValue::Real(r) => *r,
            PValue::Int(i) => *i as f64,
            _ => return Err(4864),
        };
        wr64(out, t.to_bits());
        return Ok(());
    }
    if ty_md == overlays::md_uuid() {
        let s = match pv {
            PValue::String(s) => s.as_str(),
            _ => return Err(4864),
        };
        let b = parse_uuid_bytes(s).ok_or(4864i64)?;
        let w0 = u64::from_le_bytes(b[0..8].try_into().unwrap());
        let w1 = u64::from_le_bytes(b[8..16].try_into().unwrap());
        wr64(out, w0);
        wr64(out + 8, w1);
        return Ok(());
    }
    if ty_md == overlays::md_url() {
        let url_str = match pv {
            PValue::String(s) => s.as_str(),
            PValue::Dict(pairs) => pairs
                .iter()
                .find(|(k, _)| k == "relative")
                .and_then(|(_, v)| match v {
                    PValue::String(s) => Some(s.as_str()),
                    _ => None,
                })
                .ok_or(4864i64)?,
            _ => return Err(4864),
        };
        let ns_str = crate::frameworks::corefoundation::cf::bridge::str_new(url_str, false) as u64;
        let cls = objc::class_by_name("NSURL");
        let u = unsafe { objc::msg_send(cls, "URLWithString:", &[ns_str]) };
        interop::objc_release(ns_str);
        if u == 0 {
            return Err(4864);
        }
        wr64(out, interop::objc_retain(u));
        return Ok(());
    }
    let td = generic::descriptor_of(ty_md);
    if td == stdlib::desc_array() || td == stdlib::desc_contiguous_array() {
        let items = match pv {
            PValue::Array(items) => items,
            _ => return Err(4864),
        };
        if items.is_empty() {
            wr64(out, stdlib::empty_array_storage());
            return Ok(());
        }
        let elem = rd64(generic::generic_args_ptr(ty_md));
        let stride = metadata::stride_of(elem) as u64;
        let (storage, base) = stdlib::alloc_array_storage(elem, items.len(), items.len());
        for (i, item) in items.iter().enumerate() {
            if let Err(code) = decode_plist_to_swift(item, elem, base + (i as u64) * stride, depth + 1) {
                for j in 0..i {
                    metadata::vwt_destroy(elem, base + (j as u64) * stride);
                }
                wr64(storage + 16, 0);
                heap::swift_release(storage);
                return Err(code);
            }
        }
        wr64(out, storage);
        return Ok(());
    }
    if td == stdlib::desc_dictionary() {
        let pairs = match pv {
            PValue::Dict(pairs) => pairs,
            _ => return Err(4864),
        };
        if pairs.is_empty() {
            wr64(out, stdlib::empty_dict_singleton());
            return Ok(());
        }
        let ga = generic::generic_args_ptr(ty_md);
        let k_ty = rd64(ga);
        let v_ty = rd64(ga + 8);
        let k_wt = rd64(ga + 16);
        let storage = stdlib::alloc_dict_storage(k_ty, v_ty, pairs.len());
        let k_size = metadata::size_of(k_ty).max(8);
        let v_size = metadata::size_of(v_ty).max(8);
        let mut k_buf = vec![0u64; (k_size + 7) / 8];
        let mut v_buf = vec![0u64; (v_size + 7) / 8];
        for (k, v) in pairs {
            if let Err(code) = decode_plist_to_swift(&PValue::String(k.clone()), k_ty, k_buf.as_mut_ptr() as u64, depth + 1) {
                heap::swift_release(storage);
                return Err(code);
            }
            if let Err(code) = decode_plist_to_swift(v, v_ty, v_buf.as_mut_ptr() as u64, depth + 1) {
                metadata::vwt_destroy(k_ty, k_buf.as_mut_ptr() as u64);
                heap::swift_release(storage);
                return Err(code);
            }
            stdlib::dict_insert_take(
                storage,
                k_ty,
                v_ty,
                k_wt,
                k_buf.as_mut_ptr() as u64,
                v_buf.as_mut_ptr() as u64,
                false,
            );
        }
        wr64(out, storage);
        return Ok(());
    }
    match metadata::kind(ty_md) {
        metadata::K_STRUCT if td >= 0x10000 => {
            let pairs = match pv {
                PValue::Dict(pairs) => pairs,
                _ => return Err(4864),
            };
            let fd = desc::fields(td);
            let recs = desc::field_records(fd);
            let fov = desc::struct_field_offset_vector_offset(td) as u64;
            if recs.is_empty() || fov == 0 {
                return Err(4864);
            }
            let ga = generic::generic_args_ptr(ty_md);
            let mut initialized: Vec<(u64, u64)> = Vec::with_capacity(recs.len());
            for (i, r) in recs.iter().enumerate() {
                let off = rd32(ty_md + fov * 8 + (i as u64) * 4) as u64;
                let fty = if r.mangled_type != 0 {
                    demangle::resolve_mangled_type(r.mangled_type, demangle::mangled_name_len(r.mangled_type), td, ga)
                } else {
                    0
                };
                if fty == 0 {
                    for (t, p) in initialized {
                        metadata::vwt_destroy(t, p);
                    }
                    return Err(4864);
                }
                let field_ptr = out + off;
                if let Some((_, val)) = pairs.iter().find(|(k, _)| *k == r.name) {
                    if let Err(code) = decode_plist_to_swift(val, fty, field_ptr, depth + 1) {
                        for (t, p) in initialized {
                            metadata::vwt_destroy(t, p);
                        }
                        return Err(code);
                    }
                    initialized.push((fty, field_ptr));
                } else if metadata::kind(fty) == metadata::K_OPTIONAL {
                    let wrapped = rd64(generic::generic_args_ptr(fty));
                    let sz = metadata::size_of(fty);
                    unsafe { std::ptr::write_bytes(field_ptr as *mut u8, 0, sz) };
                    if wrapped != 0 {
                        metadata::vwt_store_tag_sp(wrapped, field_ptr, 1, 1);
                    }
                    initialized.push((fty, field_ptr));
                } else {
                    for (t, p) in initialized {
                        metadata::vwt_destroy(t, p);
                    }
                    return Err(4865);
                }
            }
            Ok(())
        }
        metadata::K_ENUM if td >= 0x10000 => {
            let num_payload = desc::enum_num_payload_cases(td);
            if num_payload == 0 {
                let recs = desc::field_records(desc::fields(td));
                let tag = match pv {
                    PValue::String(name) => recs.iter().position(|r| r.name == *name).ok_or(4864i64)?,
                    PValue::Int(i) if *i >= 0 && (*i as usize) < recs.len() => *i as usize,
                    _ => return Err(4864),
                };
                metadata::vwt_inject_enum(ty_md, out, tag as u32);
                return Ok(());
            }
            Err(4864)
        }
        _ => Err(4864),
    }
}

extern "C" fn body_plist_encode(f: &mut abi::Frame) {
    let val_ptr = f.arg(0);
    let val_md = f.arg(1);
    let fmt = plist_coders()
        .lock()
        .unwrap()
        .get(&f.self_)
        .map(|s| s.output_format)
        .unwrap_or(FMT_BINARY);
    match encode_swift_value_to_plist(val_ptr, val_md, 0) {
        Ok(pv) => match plist::write_bytes(&pv, fmt) {
            Ok(bytes) => {
                let (w0, w1) = overlays::data_from_bytes(&bytes);
                f.ret2(w0, w1);
            }
            Err(_) => {
                f.error = make_cocoa_error(4866);
            }
        },
        Err(code) => {
            f.error = make_cocoa_error(code);
        }
    }
}
crate::swift_entry!(obuntu_fnd_plist_encode, body_plist_encode);

fn detect_plist_format(bytes: &[u8]) -> i64 {
    let trimmed = if bytes.starts_with(&[0xef, 0xbb, 0xbf]) { &bytes[3..] } else { bytes };
    if trimmed.starts_with(b"bplist0") {
        FMT_BINARY
    } else if trimmed.starts_with(b"<") || trimmed.windows(5).any(|w| w == b"<?xml" || w == b"<plis") {
        FMT_XML
    } else {
        FMT_OPENSTEP
    }
}

extern "C" fn body_plist_decode(f: &mut abi::Frame) {
    let out = f.indirect;
    let ty_md = if f.arg(3) >= 0x10000 { f.arg(3) } else { f.arg(0) };
    let dec_wt = f.arg(4);
    let bytes = overlays::data_words_to_vec(f.arg(1), f.arg(2));
    if bytes.is_empty() {
        f.error = make_cocoa_error(4864);
        return;
    }
    let pv = match plist::parse_bytes(&bytes) {
        Ok(v) => v,
        Err(_) => {
            f.error = make_cocoa_error(4864);
            return;
        }
    };
    let user_info = plist_coders()
        .lock()
        .unwrap()
        .get(&f.self_)
        .map(|s| s.user_info)
        .unwrap_or_else(stdlib::empty_dict_singleton);
    if let Err(err) = super::codable::decode_pvalue_via_codable(&pv, ty_md, dec_wt, user_info, out) {
        if let Err(code) = decode_plist_to_swift(&pv, ty_md, out, 0) {
            f.error = if err != 0 { err } else { make_cocoa_error(code) };
        }
    }
}
crate::swift_entry!(obuntu_fnd_plist_decode, body_plist_decode);

extern "C" fn body_plist_decode_with_format(f: &mut abi::Frame) {
    let out = f.indirect;
    let ty_md = if f.arg(4) >= 0x10000 { f.arg(4) } else { f.arg(0) };
    let dec_wt = f.arg(5);
    let bytes = overlays::data_words_to_vec(f.arg(1), f.arg(2));
    let fmt_ptr = f.arg(3);
    if bytes.is_empty() {
        f.error = make_cocoa_error(4864);
        return;
    }
    let fmt = detect_plist_format(&bytes);
    let pv = match plist::parse_bytes(&bytes) {
        Ok(v) => v,
        Err(_) => {
            f.error = make_cocoa_error(4864);
            return;
        }
    };
    let user_info = plist_coders()
        .lock()
        .unwrap()
        .get(&f.self_)
        .map(|s| s.user_info)
        .unwrap_or_else(stdlib::empty_dict_singleton);
    if let Err(err) = super::codable::decode_pvalue_via_codable(&pv, ty_md, dec_wt, user_info, out) {
        if let Err(code) = decode_plist_to_swift(&pv, ty_md, out, 0) {
            f.error = if err != 0 { err } else { make_cocoa_error(code) };
            return;
        }
    }
    if fmt_ptr != 0 {
        wr64(fmt_ptr, fmt as u64);
    }
}
crate::swift_entry!(obuntu_fnd_plist_decode_with_format, body_plist_decode_with_format);

// ---------------------------------------------------------------- URLSession async overlays (Swift Concurrency)

#[repr(C)]
struct UrlSessionBlockDesc {
    reserved: u64,
    size: u64,
}
static URL_SESSION_BLOCK_DESC: UrlSessionBlockDesc = UrlSessionBlockDesc { reserved: 0, size: 64 };

#[repr(C)]
struct UrlSessionAsyncBlock {
    isa: u64,
    flags: u32,
    reserved: u32,
    invoke: u64,
    descriptor: u64,
    ctx: u64,
    task: u64,
    exec: u64,
    out_slot: u64,
}

fn nsdata_to_swift_words(nsdata: u64) -> (u64, u64) {
    if nsdata == 0 {
        return super::overlays::data_from_bytes(&[]);
    }
    let len = unsafe { objc::msg_send(nsdata, "length", &[]) } as usize;
    let ptr = unsafe { objc::msg_send(nsdata, "bytes", &[]) };
    let slice = if ptr != 0 && len > 0 && len < (256 << 20) {
        unsafe { std::slice::from_raw_parts(ptr as *const u8, len) }
    } else {
        &[]
    };
    super::overlays::data_from_bytes(slice)
}

extern "C" fn url_data_completion_invoke(block_ptr: u64, data: u64, resp: u64, err: u64) {
    let b = unsafe { Box::from_raw(block_ptr as *mut UrlSessionAsyncBlock) };
    if err != 0 {
        let e = interop::objc_retain(err);
        super::concurrency::resume_async_with_vals(b.ctx, [0; 6], e, b.task, b.exec);
    } else {
        let (w0, w1) = nsdata_to_swift_words(data);
        let r = if resp != 0 { interop::objc_retain(resp) } else { 0 };
        super::concurrency::resume_async_with_vals(b.ctx, [w0, w1, r, 0, 0, 0], 0, b.task, b.exec);
    }
}

extern "C" fn url_download_completion_invoke(block_ptr: u64, loc_url: u64, resp: u64, err: u64) {
    let b = unsafe { Box::from_raw(block_ptr as *mut UrlSessionAsyncBlock) };
    if err != 0 {
        let e = interop::objc_retain(err);
        super::concurrency::resume_async_with_vals(b.ctx, [0; 6], e, b.task, b.exec);
    } else {
        let u = if loc_url != 0 { interop::objc_retain(loc_url) } else { 0 };
        if b.out_slot >= 0x1000 {
            wr64(b.out_slot, u);
        }
        let r = if resp != 0 { interop::objc_retain(resp) } else { 0 };
        super::concurrency::resume_async_with_vals(b.ctx, [r, 0, 0, 0, 0, 0], 0, b.task, b.exec);
    }
}

extern "C" fn url_bytes_completion_invoke(block_ptr: u64, data: u64, resp: u64, err: u64) {
    let b = unsafe { Box::from_raw(block_ptr as *mut UrlSessionAsyncBlock) };
    if err != 0 {
        let e = interop::objc_retain(err);
        super::concurrency::resume_async_with_vals(b.ctx, [0; 6], e, b.task, b.exec);
    } else {
        let d = if data != 0 { interop::objc_retain(data) } else { 0 };
        if b.out_slot >= 0x1000 {
            wr64(b.out_slot, d);
            wr64(b.out_slot + 8, 0);
        }
        let r = if resp != 0 { interop::objc_retain(resp) } else { 0 };
        super::concurrency::resume_async_with_vals(b.ctx, [r, 0, 0, 0, 0, 0], 0, b.task, b.exec);
    }
}

fn make_url_session_block(invoke: u64, ctx: u64, out_slot: u64) -> u64 {
    let (task, exec) = super::concurrency::current_task_and_exec();
    let isa = objc::resolve("__NSConcreteGlobalBlock").unwrap_or(0);
    let b = Box::new(UrlSessionAsyncBlock {
        isa,
        flags: 1 << 28,
        reserved: 0,
        invoke,
        descriptor: &URL_SESSION_BLOCK_DESC as *const UrlSessionBlockDesc as u64,
        ctx,
        task,
        exec,
        out_slot,
    });
    Box::into_raw(b) as u64
}

fn launch_url_session_task(session: u64, task_obj: u64, ctx: u64) {
    if task_obj != 0 {
        unsafe { objc::msg_send(task_obj, "resume", &[]) };
    } else {
        let _ = session;
        let dom = ns_str("NSURLErrorDomain");
        let cls = objc::class_by_name("NSError");
        let err = unsafe { objc::msg_send(cls, "errorWithDomain:code:userInfo:", &[dom, (-1000i64) as u64, 0]) };
        let (task, exec) = super::concurrency::current_task_and_exec();
        super::concurrency::resume_async_with_vals(ctx, [0; 6], interop::objc_retain(err), task, exec);
    }
}

extern "C" fn body_urlsession_data_for(f: &mut abi::Frame) {
    let session = f.self_;
    let nsreq = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) } else { 0 };
    let block = make_url_session_block(url_data_completion_invoke as *const () as u64, f.async_ctx, 0);
    let task_obj = if session != 0 && nsreq != 0 {
        unsafe { objc::msg_send(session, "dataTaskWithRequest:completionHandler:", &[nsreq, block]) }
    } else {
        0
    };
    if task_obj == 0 {
        let _ = unsafe { Box::from_raw(block as *mut UrlSessionAsyncBlock) };
    }
    launch_url_session_task(session, task_obj, f.async_ctx);
}
crate::swift_entry!(obuntu_fnd_urlsession_data_for, body_urlsession_data_for);
fn urlsession_data_for_tu() -> u64 {
    static TU: OnceLock<u64> = OnceLock::new();
    *TU.get_or_init(|| super::concurrency::make_async_fn_ptr(crate::entry_addr!(obuntu_fnd_urlsession_data_for), 64))
}

extern "C" fn body_urlsession_data_from(f: &mut abi::Frame) {
    let session = f.self_;
    let nsurl = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) } else { 0 };
    let block = make_url_session_block(url_data_completion_invoke as *const () as u64, f.async_ctx, 0);
    let task_obj = if session != 0 && nsurl != 0 {
        unsafe { objc::msg_send(session, "dataTaskWithURL:completionHandler:", &[nsurl, block]) }
    } else {
        0
    };
    if task_obj == 0 {
        let _ = unsafe { Box::from_raw(block as *mut UrlSessionAsyncBlock) };
    }
    launch_url_session_task(session, task_obj, f.async_ctx);
}
crate::swift_entry!(obuntu_fnd_urlsession_data_from, body_urlsession_data_from);
fn urlsession_data_from_tu() -> u64 {
    static TU: OnceLock<u64> = OnceLock::new();
    *TU.get_or_init(|| super::concurrency::make_async_fn_ptr(crate::entry_addr!(obuntu_fnd_urlsession_data_from), 64))
}

extern "C" fn body_urlsession_upload_from(f: &mut abi::Frame) {
    let session = f.self_;
    let nsreq = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) } else { 0 };
    let nsdata = super::overlays::data_words_to_nsdata(f.arg(1), f.arg(2));
    let block = make_url_session_block(url_data_completion_invoke as *const () as u64, f.async_ctx, 0);
    let task_obj = if session != 0 && nsreq != 0 {
        unsafe { objc::msg_send(session, "uploadTaskWithRequest:fromData:completionHandler:", &[nsreq, nsdata, block]) }
    } else {
        0
    };
    if task_obj == 0 {
        let _ = unsafe { Box::from_raw(block as *mut UrlSessionAsyncBlock) };
    }
    launch_url_session_task(session, task_obj, f.async_ctx);
}
crate::swift_entry!(obuntu_fnd_urlsession_upload_from, body_urlsession_upload_from);
fn urlsession_upload_from_tu() -> u64 {
    static TU: OnceLock<u64> = OnceLock::new();
    *TU.get_or_init(|| super::concurrency::make_async_fn_ptr(crate::entry_addr!(obuntu_fnd_urlsession_upload_from), 64))
}

extern "C" fn body_urlsession_upload_from_file(f: &mut abi::Frame) {
    let session = f.self_;
    let nsreq = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) } else { 0 };
    let file_url = if f.arg(1) >= 0x1000 { rd64(f.arg(1)) } else { 0 };
    let nsdata = if file_url != 0 {
        let cls = objc::class_by_name("NSData");
        unsafe { objc::msg_send(cls, "dataWithContentsOfURL:", &[file_url]) }
    } else {
        0
    };
    let block = make_url_session_block(url_data_completion_invoke as *const () as u64, f.async_ctx, 0);
    let task_obj = if session != 0 && nsreq != 0 {
        unsafe { objc::msg_send(session, "uploadTaskWithRequest:fromData:completionHandler:", &[nsreq, nsdata, block]) }
    } else {
        0
    };
    if task_obj == 0 {
        let _ = unsafe { Box::from_raw(block as *mut UrlSessionAsyncBlock) };
    }
    launch_url_session_task(session, task_obj, f.async_ctx);
}
crate::swift_entry!(obuntu_fnd_urlsession_upload_from_file, body_urlsession_upload_from_file);
fn urlsession_upload_from_file_tu() -> u64 {
    static TU: OnceLock<u64> = OnceLock::new();
    *TU.get_or_init(|| super::concurrency::make_async_fn_ptr(crate::entry_addr!(obuntu_fnd_urlsession_upload_from_file), 64))
}

extern "C" fn body_urlsession_download_for(f: &mut abi::Frame) {
    let session = f.self_;
    let out_url = f.arg(0);
    let nsreq = if f.arg(1) >= 0x1000 { rd64(f.arg(1)) } else { 0 };
    let block = make_url_session_block(url_download_completion_invoke as *const () as u64, f.async_ctx, out_url);
    let task_obj = if session != 0 && nsreq != 0 {
        unsafe { objc::msg_send(session, "downloadTaskWithRequest:completionHandler:", &[nsreq, block]) }
    } else {
        0
    };
    if task_obj == 0 {
        let _ = unsafe { Box::from_raw(block as *mut UrlSessionAsyncBlock) };
    }
    launch_url_session_task(session, task_obj, f.async_ctx);
}
crate::swift_entry!(obuntu_fnd_urlsession_download_for, body_urlsession_download_for);
fn urlsession_download_for_tu() -> u64 {
    static TU: OnceLock<u64> = OnceLock::new();
    *TU.get_or_init(|| super::concurrency::make_async_fn_ptr(crate::entry_addr!(obuntu_fnd_urlsession_download_for), 64))
}

extern "C" fn body_urlsession_download_from(f: &mut abi::Frame) {
    let session = f.self_;
    let out_url = f.arg(0);
    let nsurl = if f.arg(1) >= 0x1000 { rd64(f.arg(1)) } else { 0 };
    let block = make_url_session_block(url_download_completion_invoke as *const () as u64, f.async_ctx, out_url);
    let task_obj = if session != 0 && nsurl != 0 {
        unsafe { objc::msg_send(session, "downloadTaskWithURL:completionHandler:", &[nsurl, block]) }
    } else {
        0
    };
    if task_obj == 0 {
        let _ = unsafe { Box::from_raw(block as *mut UrlSessionAsyncBlock) };
    }
    launch_url_session_task(session, task_obj, f.async_ctx);
}
crate::swift_entry!(obuntu_fnd_urlsession_download_from, body_urlsession_download_from);
fn urlsession_download_from_tu() -> u64 {
    static TU: OnceLock<u64> = OnceLock::new();
    *TU.get_or_init(|| super::concurrency::make_async_fn_ptr(crate::entry_addr!(obuntu_fnd_urlsession_download_from), 64))
}

extern "C" fn body_urlsession_bytes_for(f: &mut abi::Frame) {
    let session = f.self_;
    let out_bytes = f.arg(0);
    let nsreq = if f.arg(1) >= 0x1000 { rd64(f.arg(1)) } else { 0 };
    let block = make_url_session_block(url_bytes_completion_invoke as *const () as u64, f.async_ctx, out_bytes);
    let task_obj = if session != 0 && nsreq != 0 {
        unsafe { objc::msg_send(session, "dataTaskWithRequest:completionHandler:", &[nsreq, block]) }
    } else {
        0
    };
    if task_obj == 0 {
        let _ = unsafe { Box::from_raw(block as *mut UrlSessionAsyncBlock) };
    }
    launch_url_session_task(session, task_obj, f.async_ctx);
}
crate::swift_entry!(obuntu_fnd_urlsession_bytes_for, body_urlsession_bytes_for);
fn urlsession_bytes_for_tu() -> u64 {
    static TU: OnceLock<u64> = OnceLock::new();
    *TU.get_or_init(|| super::concurrency::make_async_fn_ptr(crate::entry_addr!(obuntu_fnd_urlsession_bytes_for), 64))
}

extern "C" fn body_async_bytes_reload_next(f: &mut abi::Frame) {
    // `_AsyncBytesBuffer.reloadBufferAndNext() async throws -> UInt8?` -> (byte: u8, is_nil: u8) in x0/x1
    let mut byte_out = 0u64;
    let mut is_nil = 1u64;
    if f.self_ >= 0x1000 {
        let nsdata = rd64(f.self_);
        let pos = rd64(f.self_ + 8) as usize;
        if nsdata != 0 {
            let len = unsafe { objc::msg_send(nsdata, "length", &[]) } as usize;
            let ptr = unsafe { objc::msg_send(nsdata, "bytes", &[]) };
            if ptr != 0 && pos < len {
                byte_out = super::abi::rd8(ptr + pos as u64) as u64;
                is_nil = 0;
                wr64(f.self_ + 8, (pos + 1) as u64);
            }
        }
    }
    let (task, exec) = super::concurrency::current_task_and_exec();
    super::concurrency::resume_async_with_vals(f.async_ctx, [byte_out, is_nil, 0, 0, 0, 0], 0, task, exec);
}
crate::swift_entry!(obuntu_fnd_async_bytes_reload_next, body_async_bytes_reload_next);
fn async_bytes_reload_next_tu() -> u64 {
    static TU: OnceLock<u64> = OnceLock::new();
    *TU.get_or_init(|| super::concurrency::make_async_fn_ptr(crate::entry_addr!(obuntu_fnd_async_bytes_reload_next), 64))
}

// ---------------------------------------------------------------- Resolution

pub fn resolve(name: &str) -> Option<u64> {
    let hit = match name {
        // CharacterSet
        "_$s10Foundation12CharacterSetV11whitespacesACvgZ" => crate::entry_addr!(obuntu_fnd_cs_ws),
        "_$s10Foundation12CharacterSetV8newlinesACvgZ" => crate::entry_addr!(obuntu_fnd_cs_nl),
        "_$s10Foundation12CharacterSetV22whitespacesAndNewlinesACvgZ" => crate::entry_addr!(obuntu_fnd_cs_wsnl),
        "_$s10Foundation12CharacterSetV13decimalDigitsACvgZ" => crate::entry_addr!(obuntu_fnd_cs_digits),
        "_$s10Foundation12CharacterSetV7lettersACvgZ" => crate::entry_addr!(obuntu_fnd_cs_letters),
        "_$s10Foundation12CharacterSetV16lowercaseLettersACvgZ" => crate::entry_addr!(obuntu_fnd_cs_lower),
        "_$s10Foundation12CharacterSetV16uppercaseLettersACvgZ" => crate::entry_addr!(obuntu_fnd_cs_upper),
        "_$s10Foundation12CharacterSetV13alphanumericsACvgZ" => crate::entry_addr!(obuntu_fnd_cs_alnum),
        "_$s10Foundation12CharacterSetV17controlCharactersACvgZ" => crate::entry_addr!(obuntu_fnd_cs_ctrl),
        "_$s10Foundation12CharacterSetV14urlHostAllowedACvgZ" => crate::entry_addr!(obuntu_fnd_cs_url_host),
        "_$s10Foundation12CharacterSetV14urlPathAllowedACvgZ" => crate::entry_addr!(obuntu_fnd_cs_url_path),
        "_$s10Foundation12CharacterSetV15urlQueryAllowedACvgZ" => crate::entry_addr!(obuntu_fnd_cs_url_query),
        "_$s10Foundation12CharacterSetV12charactersInACSSh_tcfC" => crate::entry_addr!(obuntu_fnd_cs_chars_in_str),
        "_$s10Foundation12CharacterSetV12charactersInACSNys7UnicodeO6ScalarVG_tcfC" => {
            crate::entry_addr!(obuntu_fnd_cs_chars_in_range)
        }
        "_$s10Foundation12CharacterSetV8invertedACvg" => crate::entry_addr!(obuntu_fnd_cs_inverted),
        "_$s10Foundation12CharacterSetV5unionyA2CF" => crate::entry_addr!(obuntu_fnd_cs_union),
        "_$s10Foundation12CharacterSetV9formUnionyyACF" => crate::entry_addr!(obuntu_fnd_cs_form_union),
        "_$s10Foundation12CharacterSetV11subtractingyA2CF" => crate::entry_addr!(obuntu_fnd_cs_subtracting),
        "_$s10Foundation12CharacterSetV6insert12charactersInySS_tF" => crate::entry_addr!(obuntu_fnd_cs_insert_chars),
        "_$s10Foundation12CharacterSetV6remove12charactersInySS_tF" => crate::entry_addr!(obuntu_fnd_cs_remove_chars),
        "_$s10Foundation12CharacterSetV6removeys7UnicodeO6ScalarVSgAHF" => crate::entry_addr!(obuntu_fnd_cs_remove_scalar),
        "_$s10Foundation12CharacterSetV8containsySbs7UnicodeO6ScalarVF" => crate::entry_addr!(obuntu_fnd_cs_contains),
        "_$s10Foundation12CharacterSetV19_bridgeToObjectiveCSo011NSCharacterC0CyF" => {
            crate::entry_addr!(obuntu_fnd_cs_bridge_objc)
        }
        // StringProtocol CharacterSet extensions
        "_$sSy10FoundationE18trimmingCharacters2inSSAA12CharacterSetV_tF" => crate::entry_addr!(obuntu_strproto_trimming),
        "_$sSy10FoundationE10components11separatedBySaySSGAA12CharacterSetV_tF" => {
            crate::entry_addr!(obuntu_strproto_components_cs)
        }
        "_$sSy10FoundationE21addingPercentEncoding21withAllowedCharactersSSSgAA12CharacterSetV_tF" => {
            crate::entry_addr!(obuntu_strproto_percent_encode)
        }
        // Locale
        "_$s10Foundation6LocaleV7currentACvgZ" | "_$s10Foundation6LocaleV19autoupdatingCurrentACvgZ" => {
            crate::entry_addr!(obuntu_fnd_locale_current)
        }
        "_$s10Foundation6LocaleV10identifierACSS_tcfC" | "_$s10Foundation6LocaleV6RegionVyAESScfC" => {
            crate::entry_addr!(obuntu_fnd_locale_init_id)
        }
        "_$s10Foundation6LocaleV10identifierSSvg"
        | "_$s10Foundation6LocaleV6RegionV10identifierSSvg"
        | "_$s10Foundation6LocaleV12LanguageCodeV10identifierSSvg"
        | "_$s10Foundation6LocaleV8LanguageV17minimalIdentifierSSvg" => {
            crate::entry_addr!(obuntu_fnd_locale_identifier)
        }
        "_$s10Foundation6LocaleV12languageCodeSSSgvg" => crate::entry_addr!(obuntu_fnd_locale_lang_code),
        "_$s10Foundation6LocaleV14currencySymbolSSSgvg" => crate::entry_addr!(obuntu_fnd_locale_currency),
        "_$s10Foundation6LocaleV18preferredLanguagesSaySSGvgZ" => crate::entry_addr!(obuntu_fnd_locale_pref_langs),
        "_$s10Foundation6LocaleV2eeoiySbAC_ACtFZ" => crate::entry_addr!(obuntu_fnd_locale_eq),
        "_$s10Foundation6LocaleV27canonicalLanguageIdentifier4fromS2S_tFZ" => crate::entry_addr!(obuntu_fnd_locale_canonical),
        "_$s10Foundation6LocaleV19_bridgeToObjectiveCSo8NSLocaleCyF" => crate::entry_addr!(obuntu_fnd_locale_bridge),
        "_$s10Foundation6LocaleV6regionAC6RegionVSgvg" => {
            crate::entry_addr!(obuntu_fnd_locale_region)
        }
        "_$s10Foundation6LocaleV8languageAC8LanguageVvg" => {
            crate::entry_addr!(obuntu_fnd_locale_language)
        }
        "_$s10Foundation6LocaleV8LanguageV12languageCodeAC0cE0VSgvg" => {
            crate::entry_addr!(obuntu_fnd_locale_language_code)
        }
        "_$s10Foundation6LocaleV12LanguageCodeV03isoC5CodesSayAEGvgZ" => {
            crate::entry_addr!(obuntu_fnd_locale_iso_lang_codes)
        }
        "_$s10Foundation6LocaleV6RegionV10isoRegionsSayAEGvgZ" => {
            crate::entry_addr!(obuntu_fnd_locale_iso_regions)
        }
        "_$s10Foundation6LocaleV6RegionV10subRegionsSayAEGvg" => {
            crate::entry_addr!(obuntu_fnd_locale_sub_regions)
        }
        "_$s10Foundation6LocaleV15localizedString13forIdentifierSSSgSS_tF"
        | "_$s10Foundation6LocaleV15localizedString13forRegionCodeSSSgSS_tF"
        | "_$s10Foundation6LocaleV15localizedString15forLanguageCodeSSSgSS_tF" => {
            crate::entry_addr!(obuntu_fnd_locale_localized_string)
        }
        // NSFileHandle Swift overlay methods
        "_$sSo12NSFileHandleC10FoundationE5write10contentsOfyx_tKAC12DataProtocolRzlF" => {
            crate::entry_addr!(obuntu_fnd_fh_write_contents_of)
        }
        "_$sSo12NSFileHandleC10FoundationE4read9upToCountAC4DataVSgSi_tKF" => {
            crate::entry_addr!(obuntu_fnd_fh_read_upto)
        }
        "_$sSo12NSFileHandleC10FoundationE9seekToEnds6UInt64VyKF" => {
            crate::entry_addr!(obuntu_fnd_fh_seek_to_end)
        }
        // Decimal (`NSDecimal`)
        "_$sSo9NSDecimala10FoundationE19_bridgeToObjectiveCSo0A6NumberCyF" => {
            crate::entry_addr!(obuntu_fnd_decimal_bridge_to_objc)
        }
        "_$sSo9NSDecimala10FoundationE11descriptionSSvg" => {
            crate::entry_addr!(obuntu_fnd_decimal_description)
        }
        "_$sSo9NSDecimala10FoundationE2eeoiySbAB_ABtFZ" => {
            crate::entry_addr!(obuntu_fnd_decimal_eq)
        }
        "_$sSo9NSDecimala10FoundationE4hash4intoys6HasherVz_tF" => {
            crate::entry_addr!(obuntu_fnd_decimal_hash)
        }
        "_$sSo9NSDecimala10FoundationEyABSdcfC" => {
            crate::entry_addr!(obuntu_fnd_decimal_init_double)
        }
        "_$sSo9NSDecimala10FoundationE6string6localeABSgSSh_AC6LocaleVSghtcfC" => {
            crate::entry_addr!(obuntu_fnd_decimal_init_string)
        }
        // TimeZone
        "_$s10Foundation8TimeZoneV7currentACvgZ" | "_$s10Foundation8TimeZoneV19autoupdatingCurrentACvgZ" => {
            crate::entry_addr!(obuntu_fnd_tz_current)
        }
        "_$s10Foundation8TimeZoneV10identifierACSgSSh_tcfC"
        | "_$s10Foundation8TimeZoneV12abbreviationACSgSSh_tcfC" => crate::entry_addr!(obuntu_fnd_tz_init_id),
        "_$s10Foundation8TimeZoneV14secondsFromGMTACSgSi_tcfC" => crate::entry_addr!(obuntu_fnd_tz_init_secs),
        "_$s10Foundation8TimeZoneV10identifierSSvg" => crate::entry_addr!(obuntu_fnd_tz_identifier),
        "_$s10Foundation8TimeZoneV14secondsFromGMT3forSiAA4DateV_tF" => crate::entry_addr!(obuntu_fnd_tz_secs_from_gmt),
        "_$s10Foundation8TimeZoneV2eeoiySbAC_ACtFZ" => crate::entry_addr!(obuntu_fnd_tz_eq),
        "_$s10Foundation8TimeZoneV19_bridgeToObjectiveCSo06NSTimeC0CyF" => crate::entry_addr!(obuntu_fnd_tz_bridge),
        // Calendar & Calendar.Identifier & Calendar.Component & DateComponents
        "_$s10Foundation8CalendarV10IdentifierOMa" => ma_cal_identifier as *const () as u64,
        "_$s10Foundation8CalendarV10IdentifierOMn" => t_cal_identifier().0,
        "_$s10Foundation8CalendarV10IdentifierON" => t_cal_identifier().1,
        "_$s10Foundation8CalendarV10IdentifierO9gregorianyA2EmFWC" => cal_tag_cell(0),
        "_$s10Foundation8CalendarV10IdentifierO8buddhistyA2EmFWC" => cal_tag_cell(1),
        "_$s10Foundation8CalendarV10IdentifierO7chineseyA2EmFWC" => cal_tag_cell(2),
        "_$s10Foundation8CalendarV10IdentifierO6copticyA2EmFWC" => cal_tag_cell(3),
        "_$s10Foundation8CalendarV10IdentifierO19ethiopicAmeteMihretyA2EmFWC" => cal_tag_cell(4),
        "_$s10Foundation8CalendarV10IdentifierO17ethiopicAmeteAlemyA2EmFWC" => cal_tag_cell(5),
        "_$s10Foundation8CalendarV10IdentifierO6hebrewyA2EmFWC" => cal_tag_cell(6),
        "_$s10Foundation8CalendarV10IdentifierO7iso8601yA2EmFWC" => cal_tag_cell(7),
        "_$s10Foundation8CalendarV10IdentifierO6indianyA2EmFWC" => cal_tag_cell(8),
        "_$s10Foundation8CalendarV10IdentifierO7islamicyA2EmFWC" => cal_tag_cell(9),
        "_$s10Foundation8CalendarV10IdentifierO12islamicCivilyA2EmFWC" => cal_tag_cell(10),
        "_$s10Foundation8CalendarV10IdentifierO8japaneseyA2EmFWC" => cal_tag_cell(11),
        "_$s10Foundation8CalendarV10IdentifierO7persianyA2EmFWC" => cal_tag_cell(12),
        "_$s10Foundation8CalendarV10IdentifierO15republicOfChinayA2EmFWC" => cal_tag_cell(13),
        "_$s10Foundation8CalendarV10IdentifierO14islamicTabularyA2EmFWC" => cal_tag_cell(14),
        "_$s10Foundation8CalendarV10IdentifierO16islamicUmmAlQurayA2EmFWC" => cal_tag_cell(15),
        "_$s10Foundation8CalendarV9ComponentOMa" => ma_cal_component as *const () as u64,
        "_$s10Foundation8CalendarV9ComponentOMn" => t_cal_component().0,
        "_$s10Foundation8CalendarV9ComponentON" => t_cal_component().1,
        "_$s10Foundation8CalendarV9ComponentOSQAAMc" => cal_component_eq_desc(),
        "_$s10Foundation8CalendarV9ComponentOSHAAMc" => cal_component_hash_desc(),
        "_$s10Foundation8CalendarV9ComponentO3erayA2EmFWC" => cal_tag_cell(0),
        "_$s10Foundation8CalendarV9ComponentO4yearyA2EmFWC" => cal_tag_cell(1),
        "_$s10Foundation8CalendarV9ComponentO5monthyA2EmFWC" => cal_tag_cell(2),
        "_$s10Foundation8CalendarV9ComponentO3dayyA2EmFWC" => cal_tag_cell(3),
        "_$s10Foundation8CalendarV9ComponentO4houryA2EmFWC" => cal_tag_cell(4),
        "_$s10Foundation8CalendarV9ComponentO6minuteyA2EmFWC" => cal_tag_cell(5),
        "_$s10Foundation8CalendarV9ComponentO6secondyA2EmFWC" => cal_tag_cell(6),
        "_$s10Foundation8CalendarV9ComponentO7weekdayyA2EmFWC" => cal_tag_cell(7),
        "_$s10Foundation8CalendarV9ComponentO14weekdayOrdinalyA2EmFWC" => cal_tag_cell(8),
        "_$s10Foundation8CalendarV9ComponentO7quarteryA2EmFWC" => cal_tag_cell(9),
        "_$s10Foundation8CalendarV9ComponentO11weekOfMonthyA2EmFWC" => cal_tag_cell(10),
        "_$s10Foundation8CalendarV9ComponentO10weekOfYearyA2EmFWC" => cal_tag_cell(11),
        "_$s10Foundation8CalendarV9ComponentO17yearForWeekOfYearyA2EmFWC" => cal_tag_cell(12),
        "_$s10Foundation8CalendarV9ComponentO10nanosecondyA2EmFWC" => cal_tag_cell(13),
        "_$s10Foundation8CalendarV9ComponentO8calendaryA2EmFWC" => cal_tag_cell(14),
        "_$s10Foundation8CalendarV9ComponentO8timeZoneyA2EmFWC" => cal_tag_cell(15),
        "_$s10Foundation8CalendarV9ComponentO11isLeapMonthyA2EmFWC" => cal_tag_cell(16),
        "_$s10Foundation8CalendarV7currentACvgZ"
        | "_$s10Foundation8CalendarV19autoupdatingCurrentACvgZ" => crate::entry_addr!(obuntu_fnd_cal_current),
        "_$s10Foundation8CalendarV10identifierA2C10IdentifierOh_tcfC" => crate::entry_addr!(obuntu_fnd_cal_init_ident),
        "_$s10Foundation8CalendarV19_bridgeToObjectiveCSo10NSCalendarCyF" => crate::entry_addr!(obuntu_fnd_cal_bridge_to_ns),
        "_$s10Foundation8CalendarV36_unconditionallyBridgeFromObjectiveCyACSo10NSCalendarCSgFZ" => crate::entry_addr!(obuntu_fnd_cal_bridge_from_ns),
        "_$s10Foundation8CalendarV2eeoiySbAC_ACtFZ" => crate::entry_addr!(obuntu_fnd_cal_eq),
        "_$s10Foundation8CalendarV8timeZoneAA04TimeD0Vvg" => crate::entry_addr!(obuntu_fnd_cal_tz_get),
        "_$s10Foundation8CalendarV8timeZoneAA04TimeD0Vvs" => crate::entry_addr!(obuntu_fnd_cal_tz_set),
        "_$s10Foundation8CalendarV6localeAA6LocaleVSgvg" => crate::entry_addr!(obuntu_fnd_cal_locale_get),
        "_$s10Foundation8CalendarV6localeAA6LocaleVSgvs" => crate::entry_addr!(obuntu_fnd_cal_locale_set),
        "_$s10Foundation8CalendarV9component_4fromSiAC9ComponentO_AA4DateVtF" => crate::entry_addr!(obuntu_fnd_cal_component_from),
        "_$s10Foundation8CalendarV14dateComponents_4fromAA04DateD0VShyAC9ComponentOG_AA0F0VtF" => crate::entry_addr!(obuntu_fnd_cal_date_comps_from),
        "_$s10Foundation8CalendarV14dateComponents_4from2toAA04DateD0VShyAC9ComponentOG_AA0G0VAMtF" => crate::entry_addr!(obuntu_fnd_cal_date_comps_from_to),
        "_$s10Foundation8CalendarV4date4fromAA4DateVSgAA0E10ComponentsV_tF" => crate::entry_addr!(obuntu_fnd_cal_date_from_comps),
        "_$s10Foundation8CalendarV4date8byAdding5value2to18wrappingComponentsAA4DateVSgAC9ComponentO_SiAJSbtF" => crate::entry_addr!(obuntu_fnd_cal_date_by_adding),
        "_$s10Foundation8CalendarV10startOfDay3forAA4DateVAG_tF" => crate::entry_addr!(obuntu_fnd_cal_start_of_day),
        "_$s10Foundation8CalendarV13isDateInTodayySbAA0D0VF" => crate::entry_addr!(obuntu_fnd_cal_is_today),
        "_$s10Foundation8CalendarV17isDateInYesterdayySbAA0D0VF" => crate::entry_addr!(obuntu_fnd_cal_is_yesterday),
        "_$s10Foundation8CalendarV6isDate_11inSameDayAsSbAA0D0V_AGtF" => crate::entry_addr!(obuntu_fnd_cal_is_same_day),
        "_$s10Foundation8CalendarV6isDate_7equalTo13toGranularitySbAA0D0V_AhC9ComponentOtF" => crate::entry_addr!(obuntu_fnd_cal_is_equal_granularity),
        "_$s10Foundation8CalendarV12monthSymbolsSaySSGvg" => crate::entry_addr!(obuntu_fnd_cal_month_symbols),
        "_$s10Foundation8CalendarV14weekdaySymbolsSaySSGvg" => crate::entry_addr!(obuntu_fnd_cal_weekday_symbols),
        "_$s10Foundation8CalendarV5range2of2in3forSnySiGSgAC9ComponentO_AkA4DateVtF" => crate::entry_addr!(obuntu_fnd_cal_range),
        "_$s10Foundation8CalendarV10ordinality2of2in3forSiSgAC9ComponentO_AjA4DateVtF" => crate::entry_addr!(obuntu_fnd_cal_ordinality),
        "_$s10Foundation8CalendarV12dateInterval2of3forAA04DateD0VSgAC9ComponentO_AA0G0VtF" => crate::entry_addr!(obuntu_fnd_cal_date_interval),
        "_$s10Foundation8CalendarV4date13bySettingHour6minute6second2of14matchingPolicy012repeatedTimeK09directionAA4DateVSgSi_S2iAmC08MatchingK0OAC08RepeatedmK0OAC15SearchDirectionOtF" => crate::entry_addr!(obuntu_fnd_cal_date_setting_hms),
        "_$s10Foundation8CalendarV8nextDate5after8matching0F6Policy012repeatedTimeG09directionAA0D0VSgAK_AA0D10ComponentsVAC08MatchingG0OAC08RepeatediG0OAC15SearchDirectionOtF" => crate::entry_addr!(obuntu_fnd_cal_next_date),
        "_$s10Foundation14DateComponentsV8calendar8timeZone3era4year5month3day4hour6minute6second10nanosecond7weekday0O7Ordinal7quarter11weekOfMonth0rS4Year0h7ForWeeksU0AcA8CalendarVSg_AA04TimeF0VSgSiSgA13ZtcfC" => crate::entry_addr!(obuntu_fnd_date_comps_init),
        "_$s10Foundation14DateComponentsV8calendarAA8CalendarVSgvs" => crate::entry_addr!(obuntu_fnd_date_comps_set_cal),
        // Notification
        "_$s10Foundation12NotificationVMa" => ma_notification as *const () as u64,
        "_$s10Foundation12NotificationVN" => md_notification(),
        "_$s10Foundation12NotificationVMn" => t_notification().0,
        "_$s10Foundation12NotificationV36_unconditionallyBridgeFromObjectiveCyACSo14NSNotificationCSgFZ" => {
            crate::entry_addr!(obuntu_fnd_notif_from_ns)
        }
        "_$s10Foundation12NotificationV6objectypSgvg" => crate::entry_addr!(obuntu_fnd_notif_object),
        "_$s10Foundation12NotificationV8userInfoSDys11AnyHashableVypGSgvg" => {
            crate::entry_addr!(obuntu_fnd_notif_userinfo)
        }
        // IndexSet & IndexPath
        "_$s10Foundation8IndexSetVACycfC" => crate::entry_addr!(obuntu_fnd_idxset_init),
        "_$s10Foundation8IndexSetV6insertySb8inserted_Si17memberAfterInserttSiF" => {
            crate::entry_addr!(obuntu_fnd_idxset_insert)
        }
        "_$s10Foundation8IndexSetV8containsySbSiF" => crate::entry_addr!(obuntu_fnd_idxset_contains),
        "_$s10Foundation8IndexSetV7isEmptySbvg" => crate::entry_addr!(obuntu_fnd_idxset_isempty),
        "_$s10Foundation9IndexPathV6AppKitE4item7sectionACSi_SitcfC" => crate::entry_addr!(obuntu_fnd_idxpath_init),
        "_$s10Foundation9IndexPathV6AppKitE4itemSivg" => crate::entry_addr!(obuntu_fnd_idxpath_item),
        "_$s10Foundation9IndexPathV6AppKitE7sectionSivg" => crate::entry_addr!(obuntu_fnd_idxpath_section),
        "_$s10Foundation9IndexPathV2eeoiySbAC_ACtFZ" => crate::entry_addr!(obuntu_fnd_idxpath_eq),
        // URL
        "_$s10Foundation3URLV6schemeSSSgvg" => crate::entry_addr!(obuntu_fnd_url_scheme),
        "_$s10Foundation3URLV4hostSSSgvg" | "_$s10Foundation3URLV4host14percentEncodedSSSgSb_tF" => {
            crate::entry_addr!(obuntu_fnd_url_host)
        }
        "_$s10Foundation3URLV5querySSSgvg" | "_$s10Foundation3URLV5query14percentEncodedSSSgSb_tF" => {
            crate::entry_addr!(obuntu_fnd_url_query)
        }
        "_$s10Foundation3URLV8fragmentSSSgvg" => crate::entry_addr!(obuntu_fnd_url_fragment),
        "_$s10Foundation3URLV4userSSSgvg" => crate::entry_addr!(obuntu_fnd_url_user),
        "_$s10Foundation3URLV8passwordSSSgvg" => crate::entry_addr!(obuntu_fnd_url_password),
        "_$s10Foundation3URLV4portSiSgvg" => crate::entry_addr!(obuntu_fnd_url_port),
        "_$s10Foundation3URLV17lastPathComponentSSvg" => crate::entry_addr!(obuntu_fnd_url_last_comp),
        "_$s10Foundation3URLV13pathExtensionSSvg" => crate::entry_addr!(obuntu_fnd_url_path_ext),
        "_$s10Foundation3URLV12relativePathSSvg" | "_$s10Foundation3URLV4path14percentEncodedSSSb_tF" => {
            crate::entry_addr!(obuntu_fnd_url_rel_path)
        }
        "_$s10Foundation3URLV11descriptionSSvg" => crate::entry_addr!(obuntu_fnd_url_desc),
        "_$s10Foundation3URLV06isFileB0Sbvg" => crate::entry_addr!(obuntu_fnd_url_is_file),
        "_$s10Foundation3URLV08absoluteB0ACvg" => crate::entry_addr!(obuntu_fnd_url_abs),
        "_$s10Foundation3URLV12standardizedACvg" | "_$s10Foundation3URLV016standardizedFileB0ACvg" => {
            crate::entry_addr!(obuntu_fnd_url_standardized)
        }
        "_$s10Foundation3URLV14pathComponentsSaySSGvg" => crate::entry_addr!(obuntu_fnd_url_path_components),
        "_$s10Foundation3URLV2eeoiySbAC_ACtFZ" => crate::entry_addr!(obuntu_fnd_url_eq),
        "_$s10Foundation3URLV6string10relativeToACSgSSh_AFhtcfC" => crate::entry_addr!(obuntu_fnd_url_init_rel),
        "_$s10Foundation3URLV18temporaryDirectoryACvgZ" => crate::entry_addr!(obuntu_fnd_url_tmp_dir),
        "_$s10Foundation3URLV15cachesDirectoryACvgZ" => crate::entry_addr!(obuntu_fnd_url_caches_dir),
        "_$s10Foundation3URLV16libraryDirectoryACvgZ" => crate::entry_addr!(obuntu_fnd_url_library_dir),
        "_$s10Foundation3URLV27applicationSupportDirectoryACvgZ" => crate::entry_addr!(obuntu_fnd_url_appsup_dir),
        "_$s10Foundation3URLV19appendPathComponentyySSF" => crate::entry_addr!(obuntu_fnd_url_mut_append_comp),
        "_$s10Foundation3URLV23deleteLastPathComponentyyF" => crate::entry_addr!(obuntu_fnd_url_mut_del_last),
        "_$s10Foundation3URLV22appendingPathExtensionyACSSF" => crate::entry_addr!(obuntu_fnd_url_appending_ext),
        "_$s10Foundation3URLV21deletingPathExtensionACyF" => crate::entry_addr!(obuntu_fnd_url_del_ext),
        "_$s10Foundation3URLV24checkResourceIsReachableSbyKF" => crate::entry_addr!(obuntu_fnd_url_reachable),
        "_$s10Foundation3URLV36startAccessingSecurityScopedResourceSbyF" => crate::entry_addr!(obuntu_fnd_url_start_sec),
        "_$s10Foundation3URLV35stopAccessingSecurityScopedResourceyyF" => crate::entry_addr!(obuntu_fnd_url_stop_sec),
        "_$s10Foundation3URLV9appending9component13directoryHintACx_AC09DirectoryF0OtSyRzlF"
        | "_$s10Foundation3URLV9appending4path13directoryHintACx_AC09DirectoryF0OtSyRzlF" => {
            crate::entry_addr!(obuntu_fnd_url_appending_comp_hint)
        }
        "_$s10Foundation3URLV9appending10components13directoryHintACxd_AC09DirectoryF0OtSyRzlF" => crate::entry_addr!(obuntu_fnd_url_appending_components),
        "_$s10Foundation3URLV9appending10queryItemsACSayAA12URLQueryItemVG_tF" => crate::entry_addr!(obuntu_fnd_url_appending_query),
        "_$s10Foundation3URLV6append10queryItemsySayAA12URLQueryItemVG_tF" => crate::entry_addr!(obuntu_fnd_url_append_query),
        "_$s10Foundation3URLV19appendPathExtensionyySSF" => crate::entry_addr!(obuntu_fnd_url_append_ext),
        "_$s10Foundation3URLV19deletePathExtensionyyF" => crate::entry_addr!(obuntu_fnd_url_delete_ext),
        "_$s10Foundation3URLV16hasDirectoryPathSbvg" => crate::entry_addr!(obuntu_fnd_url_has_dir_path),
        "_$s10Foundation3URLV23resolvingSymlinksInPathACyF" => crate::entry_addr!(obuntu_fnd_url_resolve_links),
        "_$s10Foundation3URLV34withUnsafeFileSystemRepresentationyxxSPys4Int8VGSgKXEKlF" => crate::entry_addr!(obuntu_fnd_url_fs_representation),
        "_$s10Foundation3URLV6append9component13directoryHintyx_AC09DirectoryF0OtSyRzlF" => {
            crate::entry_addr!(obuntu_fnd_url_append_comp_hint)
        }
        "_$s10Foundation3URLV8filePath13directoryHint10relativeToACSS_AC09DirectoryF0OACSgtcfC"
        | "_$s10Foundation3URLV15fileURLWithPath10relativeToACSSh_ACSghtcfC" => {
            crate::entry_addr!(obuntu_fnd_url_init_filepath_hint)
        }
        // URLComponents
        "_$s10Foundation13URLComponentsVACycfC" => crate::entry_addr!(obuntu_fnd_urlc_init_empty),
        "_$s10Foundation13URLComponentsV6stringACSgSSh_tcfC"
        | "_$s10Foundation13URLComponentsV6string25encodingInvalidCharactersACSgSSh_SbtcfC" => {
            crate::entry_addr!(obuntu_fnd_urlc_init_str)
        }
        "_$s10Foundation13URLComponentsV3url23resolvingAgainstBaseURLACSgAA0G0Vh_SbtcfC" => {
            crate::entry_addr!(obuntu_fnd_urlc_init_url)
        }
        "_$s10Foundation13URLComponentsV3urlAA3URLVSgvg" => crate::entry_addr!(obuntu_fnd_urlc_url),
        "_$s10Foundation13URLComponentsV6stringSSSgvg" => crate::entry_addr!(obuntu_fnd_urlc_string),
        "_$s10Foundation13URLComponentsV6schemeSSSgvg" => crate::entry_addr!(obuntu_fnd_url_scheme),
        "_$s10Foundation13URLComponentsV6schemeSSSgvs" => crate::entry_addr!(obuntu_fnd_urlc_set_scheme),
        "_$s10Foundation13URLComponentsV4hostSSSgvg" => crate::entry_addr!(obuntu_fnd_url_host),
        "_$s10Foundation13URLComponentsV4hostSSSgvs" => crate::entry_addr!(obuntu_fnd_urlc_set_host),
        "_$s10Foundation13URLComponentsV4pathSSvg" | "_$s10Foundation13URLComponentsV18percentEncodedPathSSvg" => {
            crate::entry_addr!(obuntu_fnd_url_rel_path)
        }
        "_$s10Foundation13URLComponentsV4pathSSvs" | "_$s10Foundation13URLComponentsV18percentEncodedPathSSvs" => {
            crate::entry_addr!(obuntu_fnd_urlc_set_path)
        }
        "_$s10Foundation13URLComponentsV5querySSSgvg" | "_$s10Foundation13URLComponentsV19percentEncodedQuerySSSgvg" => {
            crate::entry_addr!(obuntu_fnd_url_query)
        }
        "_$s10Foundation13URLComponentsV5querySSSgvs" | "_$s10Foundation13URLComponentsV19percentEncodedQuerySSSgvs" => {
            crate::entry_addr!(obuntu_fnd_urlc_set_query)
        }
        "_$s10Foundation13URLComponentsV8fragmentSSSgvg" | "_$s10Foundation13URLComponentsV22percentEncodedFragmentSSSgvg" => {
            crate::entry_addr!(obuntu_fnd_url_fragment)
        }
        "_$s10Foundation13URLComponentsV8fragmentSSSgvs" | "_$s10Foundation13URLComponentsV22percentEncodedFragmentSSSgvs" => {
            crate::entry_addr!(obuntu_fnd_urlc_set_frag)
        }
        "_$s10Foundation13URLComponentsV4portSiSgvg" => crate::entry_addr!(obuntu_fnd_url_port),
        "_$s10Foundation13URLComponentsV4portSiSgvs" => crate::entry_addr!(obuntu_fnd_urlc_set_port),
        "_$s10Foundation13URLComponentsV4userSSSgvg" => crate::entry_addr!(obuntu_fnd_url_user),
        "_$s10Foundation13URLComponentsV8passwordSSSgvg" => crate::entry_addr!(obuntu_fnd_url_password),
        "_$s10Foundation13URLComponentsV4userSSSgvs" => crate::entry_addr!(obuntu_fnd_urlc_set_user),
        "_$s10Foundation13URLComponentsV8passwordSSSgvs" => crate::entry_addr!(obuntu_fnd_urlc_set_pass),
        "_$s10Foundation13URLComponentsV10queryItemsSayAA12URLQueryItemVGSgvg"
        | "_$s10Foundation13URLComponentsV24percentEncodedQueryItemsSayAA12URLQueryItemVGSgvg" => {
            crate::entry_addr!(obuntu_fnd_urlc_query_items)
        }
        "_$s10Foundation13URLComponentsV10queryItemsSayAA12URLQueryItemVGSgvs"
        | "_$s10Foundation13URLComponentsV24percentEncodedQueryItemsSayAA12URLQueryItemVGSgvs" => {
            crate::entry_addr!(obuntu_fnd_urlc_set_query_items)
        }
        // URLQueryItem
        "_$s10Foundation12URLQueryItemV4name5valueACSSh_SSSghtcfC" => crate::entry_addr!(obuntu_fnd_urlqi_init),
        "_$s10Foundation12URLQueryItemV4nameSSvg" => crate::entry_addr!(obuntu_fnd_urlqi_name),
        "_$s10Foundation12URLQueryItemV5valueSSSgvg" => crate::entry_addr!(obuntu_fnd_urlqi_val),
        "_$s10Foundation12URLQueryItemV5valueSSSgvs" => crate::entry_addr!(obuntu_fnd_urlqi_set_val),
        // URLRequest
        "_$s10Foundation10URLRequestV3url11cachePolicy15timeoutIntervalAcA3URLV_So017NSURLRequestCacheE0VSdtcfC" => {
            crate::entry_addr!(obuntu_fnd_urlreq_init)
        }
        "_$s10Foundation10URLRequestV19_bridgeToObjectiveCSo12NSURLRequestCyF" => crate::entry_addr!(obuntu_fnd_urlreq_to_ns),
        "_$s10Foundation10URLRequestV36_unconditionallyBridgeFromObjectiveCyACSo12NSURLRequestCSgFZ" => {
            crate::entry_addr!(obuntu_fnd_urlreq_from_ns)
        }
        "_$s10Foundation10URLRequestV3urlAA3URLVSgvg" => crate::entry_addr!(obuntu_fnd_urlreq_url_get),
        "_$s10Foundation10URLRequestV3urlAA3URLVSgvs" => crate::entry_addr!(obuntu_fnd_urlreq_url_set),
        "_$s10Foundation10URLRequestV10httpMethodSSSgvg" => crate::entry_addr!(obuntu_fnd_urlreq_method_get),
        "_$s10Foundation10URLRequestV10httpMethodSSSgvs" => crate::entry_addr!(obuntu_fnd_urlreq_method_set),
        "_$s10Foundation10URLRequestV8setValue_18forHTTPHeaderFieldySSSg_SStF" => crate::entry_addr!(obuntu_fnd_urlreq_set_hdr),
        "_$s10Foundation10URLRequestV8addValue_18forHTTPHeaderFieldySS_SStF" => crate::entry_addr!(obuntu_fnd_urlreq_add_hdr),
        "_$s10Foundation10URLRequestV5value18forHTTPHeaderFieldSSSgSS_tF" => crate::entry_addr!(obuntu_fnd_urlreq_val_hdr),
        "_$s10Foundation10URLRequestV8httpBodyAA4DataVSgvg" => crate::entry_addr!(obuntu_fnd_urlreq_body_get),
        "_$s10Foundation10URLRequestV8httpBodyAA4DataVSgvs" => crate::entry_addr!(obuntu_fnd_urlreq_body_set),
        // Data
        "_$s10Foundation4DataV5countSivg" => crate::entry_addr!(obuntu_fnd_data_count),
        "_$s10Foundation4DataV9copyBytes2to5countySpys5UInt8VG_SitF" => crate::entry_addr!(obuntu_fnd_data_copy_bytes),
        "_$s10Foundation4DataV10contentsOf7optionsAcA3URLVh_So20NSDataReadingOptionsVtKcfC" => {
            crate::entry_addr!(obuntu_fnd_data_contents_of_url)
        }
        "_$s10Foundation4DataV5write2to7optionsyAA3URLV_So20NSDataWritingOptionsVtKF" => {
            crate::entry_addr!(obuntu_fnd_data_write_to_url)
        }
        "_$s10Foundation4DataV19base64EncodedString7optionsSSSo27NSDataBase64EncodingOptionsV_tF" => {
            crate::entry_addr!(obuntu_fnd_data_base64_encoded_string)
        }
        "_$s10Foundation4DataV13base64Encoded7optionsACSgSSh_So27NSDataBase64DecodingOptionsVtcfC" => {
            crate::entry_addr!(obuntu_fnd_data_init_base64)
        }
        "_$s10Foundation4DataV6appendyyACF" => crate::entry_addr!(obuntu_fnd_data_append_data),
        "_$s10Foundation4DataV7subdata2inACSnySiG_tF" => crate::entry_addr!(obuntu_fnd_data_subdata),
        "_$s10Foundation4DataV5range2of7options2inSnySiGSgAC_So19NSDataSearchOptionsVAItF" => {
            crate::entry_addr!(obuntu_fnd_data_range_of)
        }
        "_$s10Foundation4DataV9hashValueSivg" => crate::entry_addr!(obuntu_fnd_data_hash_value),
        "_$s10Foundation4DataV4hash4intoys6HasherVz_tF" => crate::entry_addr!(obuntu_fnd_data_hash_into),
        "_$s10Foundation4DataV15withUnsafeBytesyxxSWKXEKlF"
        | "_$s10Foundation4DataV22withUnsafeMutableBytesyxxSwKXEKlF" => {
            crate::entry_addr!(obuntu_fnd_data_with_unsafe_bytes)
        }
        // JSONEncoder & JSONDecoder
        "_$s10Foundation11JSONEncoderCACycfc"
        | "_$s10Foundation11JSONEncoderCACycfC"
        | "_$s10Foundation11JSONDecoderCACycfc"
        | "_$s10Foundation11JSONDecoderCACycfC" => crate::entry_addr!(obuntu_fnd_json_coder_init),
        "_$s10Foundation11JSONEncoderC16outputFormattingAC06OutputD0VvsTj" => {
            crate::entry_addr!(obuntu_fnd_json_coder_set_fmt)
        }
        "_$s10Foundation11JSONDecoderC11allowsJSON5SbvsTj" => crate::entry_addr!(obuntu_fnd_json_coder_set_json5),
        "_$s10Foundation11JSONEncoderC19keyEncodingStrategyAC03KeydE0OvsTj"
        | "_$s10Foundation11JSONEncoderC20dateEncodingStrategyAC04DatedE0OvsTj"
        | "_$s10Foundation11JSONDecoderC19keyDecodingStrategyAC03KeydE0OvsTj"
        | "_$s10Foundation11JSONDecoderC20dateDecodingStrategyAC04DatedE0OvsTj" => {
            crate::entry_addr!(obuntu_fnd_json_coder_set_noop)
        }
        "_$s10Foundation11JSONEncoderC8userInfoSDys010CodingUserD3KeyVypGvgTj"
        | "_$s10Foundation11JSONDecoderC8userInfoSDys010CodingUserD3KeyVypGvgTj" => {
            crate::entry_addr!(obuntu_fnd_json_coder_userinfo_get)
        }
        "_$s10Foundation11JSONEncoderC8userInfoSDys010CodingUserD3KeyVypGvMTj"
        | "_$s10Foundation11JSONDecoderC8userInfoSDys010CodingUserD3KeyVypGvMTj" => {
            crate::entry_addr!(obuntu_fnd_json_coder_userinfo_modify)
        }
        "_$s10Foundation11JSONEncoderC16OutputFormattingV13prettyPrintedAEvgZ" => {
            crate::entry_addr!(obuntu_fnd_json_fmt_pretty)
        }
        "_$s10Foundation11JSONEncoderC16OutputFormattingV10sortedKeysAEvgZ" => {
            crate::entry_addr!(obuntu_fnd_json_fmt_sorted)
        }
        "_$s10Foundation11JSONEncoderC16OutputFormattingV22withoutEscapingSlashesAEvgZ" => {
            crate::entry_addr!(obuntu_fnd_json_fmt_noslash)
        }
        "_$s10Foundation11JSONEncoderC6encodeyAA4DataVxKSERzlFTj" => crate::entry_addr!(obuntu_fnd_json_encode),
        "_$s10Foundation11JSONDecoderC6decode_4fromxxm_AA4DataVtKSeRzlFTj" => crate::entry_addr!(obuntu_fnd_json_decode),
        // PropertyListEncoder & PropertyListDecoder
        "_$s10Foundation19PropertyListEncoderCACycfc"
        | "_$s10Foundation19PropertyListDecoderCACycfc" => crate::entry_addr!(obuntu_fnd_plist_coder_init),
        "_$s10Foundation19PropertyListEncoderCACycfC" => crate::entry_addr!(obuntu_fnd_plist_encoder_alloc_init),
        "_$s10Foundation19PropertyListDecoderCACycfC" => crate::entry_addr!(obuntu_fnd_plist_decoder_alloc_init),
        "_$s10Foundation19PropertyListEncoderC12outputFormatSo010NSPropertycF0VvsTj"
        | "_$s10Foundation19PropertyListEncoderC12outputFormatSo010NSPropertycF0Vvs" => {
            crate::entry_addr!(obuntu_fnd_plist_encoder_set_format)
        }
        "_$s10Foundation19PropertyListEncoderC12outputFormatSo010NSPropertycF0VvgTj"
        | "_$s10Foundation19PropertyListEncoderC12outputFormatSo010NSPropertycF0Vvg" => {
            crate::entry_addr!(obuntu_fnd_plist_encoder_get_format)
        }
        "_$s10Foundation19PropertyListEncoderC12outputFormatSo010NSPropertycF0VvMTj"
        | "_$s10Foundation19PropertyListEncoderC12outputFormatSo010NSPropertycF0VvM" => {
            crate::entry_addr!(obuntu_fnd_plist_encoder_modify_format)
        }
        "_$s10Foundation19PropertyListEncoderC8userInfoSDys010CodingUserF3KeyVypGvgTj"
        | "_$s10Foundation19PropertyListDecoderC8userInfoSDys010CodingUserF3KeyVypGvgTj"
        | "_$s10Foundation19PropertyListEncoderC8userInfoSDys010CodingUserF3KeyVypGvg"
        | "_$s10Foundation19PropertyListDecoderC8userInfoSDys010CodingUserF3KeyVypGvg" => {
            crate::entry_addr!(obuntu_fnd_plist_coder_userinfo_get)
        }
        "_$s10Foundation19PropertyListEncoderC8userInfoSDys010CodingUserF3KeyVypGvsTj"
        | "_$s10Foundation19PropertyListDecoderC8userInfoSDys010CodingUserF3KeyVypGvsTj"
        | "_$s10Foundation19PropertyListEncoderC8userInfoSDys010CodingUserF3KeyVypGvs"
        | "_$s10Foundation19PropertyListDecoderC8userInfoSDys010CodingUserF3KeyVypGvs" => {
            crate::entry_addr!(obuntu_fnd_plist_coder_userinfo_set)
        }
        "_$s10Foundation19PropertyListEncoderC8userInfoSDys010CodingUserF3KeyVypGvMTj"
        | "_$s10Foundation19PropertyListDecoderC8userInfoSDys010CodingUserF3KeyVypGvMTj"
        | "_$s10Foundation19PropertyListEncoderC8userInfoSDys010CodingUserF3KeyVypGvM"
        | "_$s10Foundation19PropertyListDecoderC8userInfoSDys010CodingUserF3KeyVypGvM" => {
            crate::entry_addr!(obuntu_fnd_plist_coder_userinfo_modify)
        }
        "_$s10Foundation19PropertyListEncoderC6encodeyAA4DataVxKSERzlFTj"
        | "_$s10Foundation19PropertyListEncoderC6encodeyAA4DataVxKSERzlF" => {
            crate::entry_addr!(obuntu_fnd_plist_encode)
        }
        "_$s10Foundation19PropertyListDecoderC6decode_4fromxxm_AA4DataVtKSeRzlFTj"
        | "_$s10Foundation19PropertyListDecoderC6decode_4fromxxm_AA4DataVtKSeRzlF" => {
            crate::entry_addr!(obuntu_fnd_plist_decode)
        }
        "_$s10Foundation19PropertyListDecoderC6decode_4from6formatxxm_AA4DataVSo010NSPropertycF0VztKSeRzlFTj"
        | "_$s10Foundation19PropertyListDecoderC6decode_4from6formatxxm_AA4DataVSo010NSPropertycF0VztKSeRzlF" => {
            crate::entry_addr!(obuntu_fnd_plist_decode_with_format)
        }
        // URLSession async overlays
        "_$sSo12NSURLSessionC10FoundationE4data3for8delegateAC4DataV_So13NSURLResponseCtAC10URLRequestV_So0A12TaskDelegate_pSgtYaKF" => {
            crate::entry_addr!(obuntu_fnd_urlsession_data_for)
        }
        "_$sSo12NSURLSessionC10FoundationE4data3for8delegateAC4DataV_So13NSURLResponseCtAC10URLRequestV_So0A12TaskDelegate_pSgtYaKFTu" => {
            urlsession_data_for_tu()
        }
        "_$sSo12NSURLSessionC10FoundationE4data4from8delegateAC4DataV_So13NSURLResponseCtAC3URLV_So0A12TaskDelegate_pSgtYaKF" => {
            crate::entry_addr!(obuntu_fnd_urlsession_data_from)
        }
        "_$sSo12NSURLSessionC10FoundationE4data4from8delegateAC4DataV_So13NSURLResponseCtAC3URLV_So0A12TaskDelegate_pSgtYaKFTu" => {
            urlsession_data_from_tu()
        }
        "_$sSo12NSURLSessionC10FoundationE6upload3for4from8delegateAC4DataV_So13NSURLResponseCtAC10URLRequestV_AISo0A12TaskDelegate_pSgtYaKF" => {
            crate::entry_addr!(obuntu_fnd_urlsession_upload_from)
        }
        "_$sSo12NSURLSessionC10FoundationE6upload3for4from8delegateAC4DataV_So13NSURLResponseCtAC10URLRequestV_AISo0A12TaskDelegate_pSgtYaKFTu" => {
            urlsession_upload_from_tu()
        }
        "_$sSo12NSURLSessionC10FoundationE6upload3for8fromFile8delegateAC4DataV_So13NSURLResponseCtAC10URLRequestV_AC3URLVSo0A12TaskDelegate_pSgtYaKF" => {
            crate::entry_addr!(obuntu_fnd_urlsession_upload_from_file)
        }
        "_$sSo12NSURLSessionC10FoundationE6upload3for8fromFile8delegateAC4DataV_So13NSURLResponseCtAC10URLRequestV_AC3URLVSo0A12TaskDelegate_pSgtYaKFTu" => {
            urlsession_upload_from_file_tu()
        }
        "_$sSo12NSURLSessionC10FoundationE8download3for8delegateAC3URLV_So13NSURLResponseCtAC10URLRequestV_So0A12TaskDelegate_pSgtYaKF" => {
            crate::entry_addr!(obuntu_fnd_urlsession_download_for)
        }
        "_$sSo12NSURLSessionC10FoundationE8download3for8delegateAC3URLV_So13NSURLResponseCtAC10URLRequestV_So0A12TaskDelegate_pSgtYaKFTu" => {
            urlsession_download_for_tu()
        }
        "_$sSo12NSURLSessionC10FoundationE8download4from8delegateAC3URLV_So13NSURLResponseCtAH_So0A12TaskDelegate_pSgtYaKF" => {
            crate::entry_addr!(obuntu_fnd_urlsession_download_from)
        }
        "_$sSo12NSURLSessionC10FoundationE8download4from8delegateAC3URLV_So13NSURLResponseCtAH_So0A12TaskDelegate_pSgtYaKFTu" => {
            urlsession_download_from_tu()
        }
        "_$sSo12NSURLSessionC10FoundationE5bytes3for8delegateAbCE10AsyncBytesV_So13NSURLResponseCtAC10URLRequestV_So0A12TaskDelegate_pSgtYaKF" => {
            crate::entry_addr!(obuntu_fnd_urlsession_bytes_for)
        }
        "_$sSo12NSURLSessionC10FoundationE5bytes3for8delegateAbCE10AsyncBytesV_So13NSURLResponseCtAC10URLRequestV_So0A12TaskDelegate_pSgtYaKFTu" => {
            urlsession_bytes_for_tu()
        }
        "_$s10Foundation17_AsyncBytesBufferV06reloadD7AndNexts5UInt8VSgyYaKF" => {
            crate::entry_addr!(obuntu_fnd_async_bytes_reload_next)
        }
        "_$s10Foundation17_AsyncBytesBufferV06reloadD7AndNexts5UInt8VSgyYaKFTu" => {
            async_bytes_reload_next_tu()
        }
        _ => return None,
    };
    Some(hit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calendar_init_components_and_date_arithmetic() {
        super::super::ensure();
        let mut cal = 0u64;
        let ident = 0u32; // gregorian
        let mut sc = abi::SwiftCall {
            func: resolve("_$s10Foundation8CalendarV10identifierA2C10IdentifierOh_tcfC").unwrap(),
            indirect: &mut cal as *mut u64 as u64,
            gpr: [&ident as *const u32 as u64, 0, 0, 0, 0, 0],
            ..Default::default()
        };
        abi::invoke(&mut sc);
        assert_ne!(cal, 0);

        // Set timezone to UTC (offset 0) so civil date math is deterministic.
        let utc = new_tz("UTC".into(), 0);
        let mut sc = abi::SwiftCall {
            func: resolve("_$s10Foundation8CalendarV8timeZoneAA04TimeD0Vvs").unwrap(),
            self_: &mut cal as *mut u64 as u64,
            gpr: [&utc as *const u64 as u64, 0, 0, 0, 0, 0],
            ..Default::default()
        };
        abi::invoke(&mut sc);

        // 2024-02-28 12:30:00 UTC -> leap year check: adding 1 day gives 2024-02-29!
        let days = days_from_civil(2024, 2, 28);
        let d0: f64 = (days * 86_400 + 12 * 3600 + 30 * 60) as f64 - CAL_REF_EPOCH;
        let comp_day = 3u32;
        let mut d1_opt = [0u64; 2];
        let mut sc = abi::SwiftCall {
            func: resolve("_$s10Foundation8CalendarV4date8byAdding5value2to18wrappingComponentsAA4DateVSgAC9ComponentO_SiAJSbtF").unwrap(),
            self_: &cal as *const u64 as u64,
            indirect: d1_opt.as_mut_ptr() as u64,
            gpr: [&comp_day as *const u32 as u64, 1, &d0 as *const f64 as u64, 0, 0, 0],
            ..Default::default()
        };
        abi::invoke(&mut sc);
        assert_eq!(metadata::vwt_get_tag_sp(overlays::md_date(), d1_opt.as_ptr() as u64, 1), 0);
        let d1 = f64::from_bits(d1_opt[0]);
        let comp_year = 1u32;
        let comp_month = 2u32;
        let get_comp = |c: &u32, d: &f64| -> i64 {
            let mut call = abi::SwiftCall {
                func: resolve("_$s10Foundation8CalendarV9component_4fromSiAC9ComponentO_AA4DateVtF").unwrap(),
                self_: &cal as *const u64 as u64,
                gpr: [c as *const u32 as u64, d as *const f64 as u64, 0, 0, 0, 0],
                ..Default::default()
            };
            abi::invoke(&mut call);
            call.ret[0] as i64
        };
        assert_eq!(get_comp(&comp_year, &d1), 2024);
        assert_eq!(get_comp(&comp_month, &d1), 2);
        assert_eq!(get_comp(&comp_day, &d1), 29);
    }

    #[test]
    fn data_base64_subdata_range_and_locale_language() {
        super::super::ensure();
        let (w0, w1) = super::overlays::data_from_bytes(b"Hello, Obuntu!");
        // base64EncodedString(options: 0)
        let mut sc = abi::SwiftCall {
            func: resolve("_$s10Foundation4DataV19base64EncodedString7optionsSSSo27NSDataBase64EncodingOptionsV_tF").unwrap(),
            gpr: [0, w0, w1, 0, 0, 0],
            ..Default::default()
        };
        abi::invoke(&mut sc);
        let b64 = stdlib::string_to_rust(sc.ret[0], sc.ret[1]);
        assert_eq!(b64, "SGVsbG8sIE9idW50dSE=");

        // Data(base64Encoded:options:) round-trip
        let (sw0, sw1) = stdlib::rust_to_string(&b64);
        let mut sc = abi::SwiftCall {
            func: resolve("_$s10Foundation4DataV13base64Encoded7optionsACSgSSh_So27NSDataBase64DecodingOptionsVtcfC").unwrap(),
            gpr: [sw0, sw1, 0, 0, 0, 0],
            ..Default::default()
        };
        abi::invoke(&mut sc);
        assert_eq!(super::overlays::data_words_to_vec(sc.ret[0], sc.ret[1]), b"Hello, Obuntu!");

        // subdata(in: 7..<13) -> "Obuntu"
        let mut sc = abi::SwiftCall {
            func: resolve("_$s10Foundation4DataV7subdata2inACSnySiG_tF").unwrap(),
            gpr: [7, 13, w0, w1, 0, 0],
            ..Default::default()
        };
        abi::invoke(&mut sc);
        assert_eq!(super::overlays::data_words_to_vec(sc.ret[0], sc.ret[1]), b"Obuntu");

        // Locale.Language.languageCode & isoLanguageCodes
        let loc_h = new_locale("en_US".into());
        let mut code_buf = [0u64; 9];
        let mut sc = abi::SwiftCall {
            func: resolve("_$s10Foundation6LocaleV8LanguageV12languageCodeAC0cE0VSgvg").unwrap(),
            self_: &loc_h as *const u64 as u64,
            indirect: code_buf.as_mut_ptr() as u64,
            ..Default::default()
        };
        abi::invoke(&mut sc);
        assert_eq!(get_locale(code_buf.as_ptr() as u64), "en");

        let mut sc = abi::SwiftCall {
            func: resolve("_$s10Foundation6LocaleV12LanguageCodeV03isoC5CodesSayAEGvgZ").unwrap(),
            ..Default::default()
        };
        abi::invoke(&mut sc);
        assert!(stdlib::array_count_of(sc.ret[0]) >= 20);
    }

    #[test]
    fn property_list_encoder_and_decoder_xml_and_binary_roundtrip() {
        super::super::ensure();

        // Allocate PropertyListEncoder and PropertyListDecoder via cfC
        let mut sc = abi::SwiftCall {
            func: resolve("_$s10Foundation19PropertyListEncoderCACycfC").unwrap(),
            self_: overlays::md_plist_encoder(),
            ..Default::default()
        };
        abi::invoke(&mut sc);
        let enc = sc.ret[0];
        assert_ne!(enc, 0);

        let mut sc = abi::SwiftCall {
            func: resolve("_$s10Foundation19PropertyListDecoderCACycfC").unwrap(),
            self_: overlays::md_plist_decoder(),
            ..Default::default()
        };
        abi::invoke(&mut sc);
        let dec = sc.ret[0];
        assert_ne!(dec, 0);

        // Default outputFormat is binary (200)
        let mut sc = abi::SwiftCall {
            func: resolve("_$s10Foundation19PropertyListEncoderC12outputFormatSo010NSPropertycF0VvgTj").unwrap(),
            self_: enc,
            ..Default::default()
        };
        abi::invoke(&mut sc);
        assert_eq!(sc.ret[0] as i64, FMT_BINARY);

        // userInfo modify coroutine round-trip
        let mut coro = [0u64; 4];
        let mut sc = abi::SwiftCall {
            func: resolve("_$s10Foundation19PropertyListDecoderC8userInfoSDys010CodingUserF3KeyVypGvMTj").unwrap(),
            self_: dec,
            gpr: [coro.as_mut_ptr() as u64, 0, 0, 0, 0, 0],
            ..Default::default()
        };
        abi::invoke(&mut sc);
        let resume_fn = sc.ret[0];
        let slot = sc.ret[1];
        assert_ne!(resume_fn, 0);
        assert_eq!(rd64(slot), stdlib::empty_dict_singleton());
        let mut sc = abi::SwiftCall {
            func: resume_fn,
            gpr: [coro.as_mut_ptr() as u64, 0, 0, 0, 0, 0],
            ..Default::default()
        };
        abi::invoke(&mut sc);

        // Test both binary (200) and XML (100) formats for String, Int, Double, Data, Array<String>, Dictionary<String, Int>
        for fmt in [FMT_BINARY, FMT_XML] {
            let mut sc = abi::SwiftCall {
                func: resolve("_$s10Foundation19PropertyListEncoderC12outputFormatSo010NSPropertycF0VvsTj").unwrap(),
                self_: enc,
                gpr: [fmt as u64, 0, 0, 0, 0, 0],
                ..Default::default()
            };
            abi::invoke(&mut sc);

            // Round-trip String
            let (sw0, sw1) = stdlib::rust_to_string("ChatGPT macOS Plist Roundtrip!");
            let s_val = [sw0, sw1];
            let mut enc_call = abi::SwiftCall {
                func: resolve("_$s10Foundation19PropertyListEncoderC6encodeyAA4DataVxKSERzlFTj").unwrap(),
                self_: enc,
                gpr: [s_val.as_ptr() as u64, stdlib::md_string(), 0, 0, 0, 0],
                ..Default::default()
            };
            abi::invoke(&mut enc_call);
            assert_eq!(enc_call.error, 0);
            let raw_bytes = overlays::data_words_to_vec(enc_call.ret[0], enc_call.ret[1]);
            if fmt == FMT_BINARY {
                assert!(raw_bytes.starts_with(b"bplist00"));
            } else {
                assert!(std::str::from_utf8(&raw_bytes).unwrap().contains("<plist"));
            }
            let mut dec_str = [0u64; 2];
            let mut dec_call = abi::SwiftCall {
                func: resolve("_$s10Foundation19PropertyListDecoderC6decode_4fromxxm_AA4DataVtKSeRzlFTj").unwrap(),
                self_: dec,
                indirect: dec_str.as_mut_ptr() as u64,
                gpr: [stdlib::md_string(), enc_call.ret[0], enc_call.ret[1], stdlib::md_string(), 0, 0],
                ..Default::default()
            };
            abi::invoke(&mut dec_call);
            assert_eq!(dec_call.error, 0);
            assert_eq!(stdlib::string_to_rust(dec_str[0], dec_str[1]), "ChatGPT macOS Plist Roundtrip!");

            // Round-trip Dictionary<String, Int>
            let dict_md = stdlib::md_dictionary(stdlib::md_string(), stdlib::md_int());
            let dict_storage = stdlib::alloc_dict_storage(stdlib::md_string(), stdlib::md_int(), 2);
            for (k, v) in [("alpha", 42i64), ("beta_long_key_over_15_bytes", -9001i64)] {
                let mut kw = [0u64; 2];
                let (w0, w1) = stdlib::rust_to_string(k);
                kw[0] = w0;
                kw[1] = w1;
                let mut vv = v as u64;
                stdlib::dict_insert_take(
                    dict_storage,
                    stdlib::md_string(),
                    stdlib::md_int(),
                    0,
                    kw.as_mut_ptr() as u64,
                    &mut vv as *mut u64 as u64,
                    false,
                );
            }
            let mut enc_dict = abi::SwiftCall {
                func: resolve("_$s10Foundation19PropertyListEncoderC6encodeyAA4DataVxKSERzlFTj").unwrap(),
                self_: enc,
                gpr: [&dict_storage as *const u64 as u64, dict_md, 0, 0, 0, 0],
                ..Default::default()
            };
            abi::invoke(&mut enc_dict);
            assert_eq!(enc_dict.error, 0);

            let mut out_dict = 0u64;
            let mut dec_dict = abi::SwiftCall {
                func: resolve("_$s10Foundation19PropertyListDecoderC6decode_4fromxxm_AA4DataVtKSeRzlFTj").unwrap(),
                self_: dec,
                indirect: &mut out_dict as *mut u64 as u64,
                gpr: [dict_md, enc_dict.ret[0], enc_dict.ret[1], dict_md, 0, 0],
                ..Default::default()
            };
            abi::invoke(&mut dec_dict);
            assert_eq!(dec_dict.error, 0);
            assert_ne!(out_dict, 0);
            let entries = stdlib::dict_occupied_entries(out_dict, stdlib::md_string(), stdlib::md_int(), false);
            assert_eq!(entries.len(), 2);
            let mut map = HashMap::new();
            for (kp, vp) in entries {
                map.insert(stdlib::string_to_rust(rd64(kp), rd64(kp + 8)), rd64(vp) as i64);
            }
            assert_eq!(map.get("alpha"), Some(&42));
            assert_eq!(map.get("beta_long_key_over_15_bytes"), Some(&-9001));
        }

        // Corrupt plist throws Cocoa error (non-zero error)
        let (bad0, bad1) = overlays::data_from_bytes(b"<<<not a valid plist>>>");
        let mut out_int = 0u64;
        let mut bad_call = abi::SwiftCall {
            func: resolve("_$s10Foundation19PropertyListDecoderC6decode_4fromxxm_AA4DataVtKSeRzlFTj").unwrap(),
            self_: dec,
            indirect: &mut out_int as *mut u64 as u64,
            gpr: [stdlib::md_int(), bad0, bad1, stdlib::md_int(), 0, 0],
            ..Default::default()
        };
        abi::invoke(&mut bad_call);
        assert_ne!(bad_call.error, 0);
    }

    #[test]
    fn urlsession_async_overlay_tu_symbols_resolve() {
        super::super::ensure();
        for sym in [
            "_$sSo12NSURLSessionC10FoundationE4data3for8delegateAC4DataV_So13NSURLResponseCtAC10URLRequestV_So0A12TaskDelegate_pSgtYaKF",
            "_$sSo12NSURLSessionC10FoundationE4data3for8delegateAC4DataV_So13NSURLResponseCtAC10URLRequestV_So0A12TaskDelegate_pSgtYaKFTu",
            "_$sSo12NSURLSessionC10FoundationE4data4from8delegateAC4DataV_So13NSURLResponseCtAC3URLV_So0A12TaskDelegate_pSgtYaKFTu",
            "_$sSo12NSURLSessionC10FoundationE6upload3for4from8delegateAC4DataV_So13NSURLResponseCtAC10URLRequestV_AISo0A12TaskDelegate_pSgtYaKFTu",
            "_$sSo12NSURLSessionC10FoundationE6upload3for8fromFile8delegateAC4DataV_So13NSURLResponseCtAC10URLRequestV_AC3URLVSo0A12TaskDelegate_pSgtYaKFTu",
            "_$sSo12NSURLSessionC10FoundationE8download3for8delegateAC3URLV_So13NSURLResponseCtAC10URLRequestV_So0A12TaskDelegate_pSgtYaKFTu",
            "_$sSo12NSURLSessionC10FoundationE8download4from8delegateAC3URLV_So13NSURLResponseCtAH_So0A12TaskDelegate_pSgtYaKFTu",
            "_$sSo12NSURLSessionC10FoundationE5bytes3for8delegateAbCE10AsyncBytesV_So13NSURLResponseCtAC10URLRequestV_So0A12TaskDelegate_pSgtYaKFTu",
            "_$s10Foundation17_AsyncBytesBufferV06reloadD7AndNexts5UInt8VSgyYaKFTu",
        ] {
            let addr = resolve(sym).unwrap_or_else(|| panic!("missing {sym}"));
            assert_ne!(addr, 0);
        }
    }
}
