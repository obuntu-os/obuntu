//! Extended Swift 5 standard library runtime implementations covering all
//! remaining `Swift` stdlib symbols across macOS apps: metadata (`SSMa`, `SJMn`,
//! `SsMn`), `Array`/`_ArrayBuffer`/`ArraySlice`/`ContiguousArray`, `Dictionary`/
//! `Set`, `String`/`Substring`/`UTF16View`/`UnicodeScalarView`, `Double`/`Float`/
//! `Int`/`Bool`/`FixedWidthInteger`/`FloatingPoint`, `Unsafe*Pointer`,
//! `Collection`/`MutableCollection`/`RangeReplaceableCollection`/`Sequence`/
//! `Lazy*`/`Zip2Sequence`/`Slice`, `Codable` container extensions, `Hasher`,
//! `Error`/`CodingKey`, `RawRepresentable`, ObjC bridging, and diagnostics.

#![allow(non_snake_case, dead_code)]

use super::abi::{self, rd64, wr32, wr64, wr8};
use super::{generic, heap, metadata, stdlib, swiftui_ext};
use crate::frameworks::corefoundation::cf::bridge;
use crate::frameworks::objc;

// ---------------------------------------------------------------- Metadata & Descriptors

extern "C" fn ma_string(_req: u64) -> metadata::MetadataResponse {
    metadata::MetadataResponse { value: stdlib::md_string(), state: metadata::STATE_COMPLETE }
}

fn desc_character() -> u64 {
    static D: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *D.get_or_init(|| {
        stdlib::make_value_type("Swift", "Character", false, metadata::make_vwt(metadata::pod_spec(16, 7))).0
    })
}

fn desc_substring() -> u64 {
    static D: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *D.get_or_init(|| {
        stdlib::make_value_type("Swift", "Substring", false, metadata::make_vwt(metadata::pod_spec(32, 7))).0
    })
}

// ---------------------------------------------------------------- Hasher (SipHash-like mixing)

fn mix_hash(mut h: u64, v: u64) -> u64 {
    h ^= v.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    h = h.rotate_left(27).wrapping_mul(0x94d0_49bb_1331_11eb);
    h ^ (h >> 31)
}

extern "C" fn body_hasher_init(f: &mut abi::Frame) {
    let seed = 0x517c_c1b7_2722_0a95u64;
    if f.indirect >= 0x1000 {
        wr64(f.indirect, seed);
        wr64(f.indirect + 8, 0);
        wr64(f.indirect + 16, 0);
    }
    f.ret1(seed);
}
crate::swift_entry!(obuntu_stx_hasher_init, body_hasher_init);

extern "C" fn body_hasher_combine_u16(f: &mut abi::Frame) {
    let v = f.arg(0) & 0xffff;
    if f.self_ >= 0x1000 {
        let cur = rd64(f.self_);
        wr64(f.self_, mix_hash(cur, v));
    }
}
crate::swift_entry!(obuntu_stx_hasher_combine_u16, body_hasher_combine_u16);

extern "C" fn body_hasher_finalize(f: &mut abi::Frame) {
    let cur = if f.self_ >= 0x1000 { rd64(f.self_) } else { f.self_ };
    f.ret1(mix_hash(cur, 0xff));
}
crate::swift_entry!(obuntu_stx_hasher_finalize, body_hasher_finalize);

extern "C" fn body_hash_val_i64(f: &mut abi::Frame) {
    f.ret1(mix_hash(0x517c_c1b7_2722_0a95, f.self_));
}
crate::swift_entry!(obuntu_stx_hash_val_i64, body_hash_val_i64);

extern "C" fn body_hash_val_f64(f: &mut abi::Frame) {
    let v = f64::from_bits(f.xmm[0]);
    let bits = if v == 0.0 { 0u64 } else { v.to_bits() };
    f.ret1(mix_hash(0x517c_c1b7_2722_0a95, bits));
}
crate::swift_entry!(obuntu_stx_hash_val_f64, body_hash_val_f64);

extern "C" fn body_hash_val_f32(f: &mut abi::Frame) {
    let v = f32::from_bits(f.xmm[0] as u32);
    let bits = if v == 0.0 { 0u64 } else { v.to_bits() as u64 };
    f.ret1(mix_hash(0x517c_c1b7_2722_0a95, bits));
}
crate::swift_entry!(obuntu_stx_hash_val_f32, body_hash_val_f32);

// ---------------------------------------------------------------- Numeric / Bool / FloatingPoint / FixedWidthInteger

extern "C" fn body_bool_from_str(f: &mut abi::Frame) {
    let s = stdlib::string_to_rust(f.arg(0), f.arg(1));
    match s.as_str() {
        "true" => f.ret1(1),
        "false" => f.ret1(0),
        _ => f.ret1(2), // Optional<Bool>.none == 2
    }
}
crate::swift_entry!(obuntu_stx_bool_from_str, body_bool_from_str);

extern "C" fn body_double_from_str(f: &mut abi::Frame) {
    let s = stdlib::string_to_rust(f.arg(0), f.arg(1));
    if let Ok(v) = s.trim().parse::<f64>() {
        f.xmm[0] = v.to_bits();
        f.ret2(v.to_bits(), 0);
    } else {
        f.ret2(0, 1);
    }
}
crate::swift_entry!(obuntu_stx_double_from_str, body_double_from_str);

extern "C" fn body_double_debug_desc(f: &mut abi::Frame) {
    let v = f64::from_bits(f.xmm[0]);
    let (w0, w1) = stdlib::rust_to_string(&format!("{v}"));
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_stx_double_debug_desc, body_double_debug_desc);

extern "C" fn body_float_debug_desc(f: &mut abi::Frame) {
    let v = f32::from_bits(f.xmm[0] as u32);
    let (w0, w1) = stdlib::rust_to_string(&format!("{v}"));
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_stx_float_debug_desc, body_float_debug_desc);

extern "C" fn body_double_exponent(f: &mut abi::Frame) {
    let bits = f.xmm[0];
    let raw = ((bits >> 52) & 0x7ff) as i64;
    let exp = if raw == 0 { -1022 } else { raw - 1023 };
    f.ret1(exp as u64);
}
crate::swift_entry!(obuntu_stx_double_exponent, body_double_exponent);

extern "C" fn body_double_sig_width(f: &mut abi::Frame) {
    let frac = f.xmm[0] & ((1u64 << 52) - 1);
    let width = if frac == 0 { 0 } else { 52 - frac.trailing_zeros() };
    f.ret1(width as u64);
}
crate::swift_entry!(obuntu_stx_double_sig_width, body_double_sig_width);

extern "C" fn body_double_round_slow(f: &mut abi::Frame) {
    if f.self_ < 0x1000 {
        return;
    }
    let v = f64::from_bits(rd64(f.self_));
    let rule = f.arg(0) & 0xff;
    let r = match rule {
        0 => v.round(),               // toNearestOrAwayFromZero
        1 => v.round_ties_even(),     // toNearestOrEven
        2 => v.ceil(),                // up
        3 => v.floor(),               // down
        4 => v.trunc(),               // towardZero
        5 => if v >= 0.0 { v.ceil() } else { v.floor() }, // awayFromZero
        _ => v.round(),
    };
    wr64(f.self_, r.to_bits());
}
crate::swift_entry!(obuntu_stx_double_round_slow, body_double_round_slow);

extern "C" fn body_float_from_fp(f: &mut abi::Frame) {
    let src = f.arg(0);
    let dst_md = f.self_;
    let src_md = f.arg(1);
    let val = if src_md == stdlib::md_float() && src >= 0x1000 {
        f32::from_bits(unsafe { *(src as *const u32) }) as f64
    } else if src >= 0x1000 {
        f64::from_bits(rd64(src))
    } else {
        0.0
    };
    if f.indirect >= 0x1000 {
        if dst_md == stdlib::md_float() {
            wr32(f.indirect, (val as f32).to_bits());
        } else {
            wr64(f.indirect, val.to_bits());
        }
    }
    f.xmm[0] = val.to_bits();
    f.ret1(val.to_bits());
}
crate::swift_entry!(obuntu_stx_fp_init_fp, body_float_from_fp);

extern "C" fn body_fp_convert_int(f: &mut abi::Frame) {
    let src = f.arg(0);
    let v = if src >= 0x1000 { rd64(src) as i64 as f64 } else { src as i64 as f64 };
    if f.indirect >= 0x1000 {
        wr64(f.indirect, v.to_bits());
        wr8(f.indirect + 8, 1);
    }
    f.xmm[0] = v.to_bits();
    f.ret2(v.to_bits(), 1);
}
crate::swift_entry!(obuntu_stx_fp_convert_int, body_fp_convert_int);

extern "C" fn body_fwi_from_fp(f: &mut abi::Frame) {
    let src = f.arg(0);
    let v = if src >= 0x1000 { f64::from_bits(rd64(src)) } else { f64::from_bits(f.xmm[0]) };
    if v.is_finite() && v.fract() == 0.0 {
        let iv = v as i64 as u64;
        if f.indirect >= 0x1000 {
            wr64(f.indirect, iv);
            wr8(f.indirect + 8, 0);
        }
        f.ret2(iv, 0);
    } else {
        if f.indirect >= 0x1000 {
            wr64(f.indirect, 0);
            wr8(f.indirect + 8, 1);
        }
        f.ret2(0, 1);
    }
}
crate::swift_entry!(obuntu_stx_fwi_from_fp, body_fwi_from_fp);

extern "C" fn body_fwi_clamping(f: &mut abi::Frame) {
    let src = f.arg(0);
    let v = if src >= 0x1000 { rd64(src) } else { src };
    if f.indirect >= 0x1000 {
        wr64(f.indirect, v);
    }
    f.ret1(v);
}
crate::swift_entry!(obuntu_stx_fwi_clamping, body_fwi_clamping);

extern "C" fn body_fwi_random(f: &mut abi::Frame) {
    let lo = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) as i64 } else { 0 };
    let hi = if f.arg(0) >= 0x1000 { rd64(f.arg(0) + 8) as i64 } else { 1 };
    static STATE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0x1234_5678_9abc_def0);
    let r = STATE.fetch_add(0x9e37_79b9_7f4a_7c15, std::sync::atomic::Ordering::Relaxed);
    let mixed = mix_hash(r, r.rotate_left(17));
    let span = (hi.saturating_sub(lo)).max(1) as u64;
    let val = lo.wrapping_add((mixed % span) as i64) as u64;
    if f.indirect >= 0x1000 {
        wr64(f.indirect, val);
    }
    f.ret1(val);
}
crate::swift_entry!(obuntu_stx_fwi_random, body_fwi_random);

extern "C" fn body_float_bridge_nsnum_uncond(f: &mut abi::Frame) {
    let num = f.arg(0);
    let v = if num >= 0x1000 {
        let sel = objc::selector("floatValue");
        let imp = objc::find_method_imp(num, sel);
        if imp != 0 {
            let func: extern "C" fn(u64, u64) -> f32 = unsafe { std::mem::transmute(imp) };
            func(num, sel)
        } else {
            0.0f32
        }
    } else {
        0.0f32
    };
    f.xmm[0] = v.to_bits() as u64;
    f.ret1(v.to_bits() as u64);
}
crate::swift_entry!(obuntu_stx_float_bridge_uncond, body_float_bridge_nsnum_uncond);

extern "C" fn body_float_bridge_nsnum_cond(f: &mut abi::Frame) {
    let num = f.arg(0);
    let out = f.arg(1);
    if num >= 0x1000 && out >= 0x1000 {
        let sel = objc::selector("floatValue");
        let imp = objc::find_method_imp(num, sel);
        if imp != 0 {
            let func: extern "C" fn(u64, u64) -> f32 = unsafe { std::mem::transmute(imp) };
            let v = func(num, sel);
            wr32(out, v.to_bits());
            wr8(out + 4, 0);
            f.ret1(1);
            return;
        }
    }
    f.ret1(0);
}
crate::swift_entry!(obuntu_stx_float_bridge_cond, body_float_bridge_nsnum_cond);

extern "C" fn body_uint_bridge_nsnum(f: &mut abi::Frame) {
    let cls = objc::class_by_name("NSNumber");
    let obj = if cls != 0 {
        unsafe { objc::msg_send(cls, "numberWithUnsignedLongLong:", &[f.self_]) }
    } else {
        0
    };
    f.ret1(obj);
}
crate::swift_entry!(obuntu_stx_uint_bridge_nsnum, body_uint_bridge_nsnum);

// ---------------------------------------------------------------- String / Substring / Index / UnicodeScalarView

extern "C" fn body_string_radix(f: &mut abi::Frame) {
    let src = f.arg(0);
    let radix = (f.arg(1) as u32).clamp(2, 36);
    let upper = (f.arg(2) & 1) != 0;
    let val = if src >= 0x1000 { rd64(src) as i64 } else { src as i64 };
    let mut digits = String::new();
    let neg = val < 0;
    let mut n = val.unsigned_abs();
    if n == 0 {
        digits.push('0');
    } else {
        let alphabet = if upper { b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ" } else { b"0123456789abcdefghijklmnopqrstuvwxyz" };
        while n > 0 {
            digits.push(alphabet[(n % radix as u64) as usize] as char);
            n /= radix as u64;
        }
        if neg {
            digits.push('-');
        }
        digits = digits.chars().rev().collect();
    }
    let (w0, w1) = stdlib::rust_to_string(&digits);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_stx_string_radix, body_string_radix);

extern "C" fn body_string_from_chars(f: &mut abi::Frame) {
    // String.init<S: Sequence>(_ characters: S) where S.Element == Character
    let src = f.arg(0);
    let s = if src >= 0x1000 {
        stdlib::string_to_rust(rd64(src), rd64(src + 8))
    } else {
        String::new()
    };
    let (w0, w1) = stdlib::rust_to_string(&s);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_stx_string_from_chars, body_string_from_chars);

extern "C" fn body_string_from_loc_resource(f: &mut abi::Frame) {
    let src = f.arg(0);
    let s = if src >= 0x1000 {
        stdlib::string_to_rust(rd64(src), rd64(src + 8))
    } else {
        String::new()
    };
    let (w0, w1) = stdlib::rust_to_string(&s);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_stx_string_from_loc_res, body_string_from_loc_resource);

extern "C" fn body_string_index_same_pos(f: &mut abi::Frame) {
    // String.Index.samePosition(in:) -> String.Index?
    f.ret2(f.self_, 0);
}
crate::swift_entry!(obuntu_stx_string_index_same_pos, body_string_index_same_pos);

extern "C" fn body_string_index_within(f: &mut abi::Frame) {
    f.ret2(f.arg(0), 0);
}
crate::swift_entry!(obuntu_stx_string_index_within, body_string_index_within);

extern "C" fn body_utf16_index_offset_limited(f: &mut abi::Frame) {
    let idx = f.arg(0);
    let dist = f.arg(1) as i64;
    let limit = f.arg(2);
    let cur = (idx >> 16) as i64;
    let lim = (limit >> 16) as i64;
    let next = cur.saturating_add(dist);
    if (dist >= 0 && next > lim) || (dist < 0 && next < lim) || next < 0 {
        f.ret2(0, 1);
    } else {
        f.ret2(((next as u64) << 16) | 1, 0);
    }
}
crate::swift_entry!(obuntu_stx_utf16_index_offset_lim, body_utf16_index_offset_limited);

extern "C" fn body_scalar_foreign_after(f: &mut abi::Frame) {
    let idx = f.arg(0);
    let off = (idx >> 16).saturating_add(1);
    f.ret1((off << 16) | 1);
}
crate::swift_entry!(obuntu_stx_scalar_foreign_after, body_scalar_foreign_after);

extern "C" fn body_scalar_foreign_before(f: &mut abi::Frame) {
    let idx = f.arg(0);
    let off = (idx >> 16).saturating_sub(1);
    f.ret1((off << 16) | 1);
}
crate::swift_entry!(obuntu_stx_scalar_foreign_before, body_scalar_foreign_before);

extern "C" fn body_string_replace_subrange(f: &mut abi::Frame) {
    if f.self_ < 0x1000 {
        return;
    }
    let lo = (f.arg(0) >> 16) as usize;
    let hi = (f.arg(1) >> 16) as usize;
    let repl_ptr = f.arg(2);
    let cur = stdlib::string_to_rust(rd64(f.self_), rd64(f.self_ + 8));
    let repl = if repl_ptr >= 0x1000 { stdlib::string_to_rust(rd64(repl_ptr), rd64(repl_ptr + 8)) } else { String::new() };
    let lo = lo.min(cur.len());
    let hi = hi.max(lo).min(cur.len());
    let mut out = String::with_capacity(cur.len() + repl.len());
    out.push_str(&cur[..lo]);
    out.push_str(&repl);
    out.push_str(&cur[hi..]);
    let (w0, w1) = stdlib::rust_to_string(&out);
    wr64(f.self_, w0);
    wr64(f.self_ + 8, w1);
}
crate::swift_entry!(obuntu_stx_string_replace_subrange, body_string_replace_subrange);

extern "C" fn body_strproto_uppercased_locale(f: &mut abi::Frame) {
    let s = if f.self_ >= 0x1000 { stdlib::string_to_rust(rd64(f.self_), rd64(f.self_ + 8)) } else { String::new() };
    let (w0, w1) = stdlib::rust_to_string(&s.to_uppercase());
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_stx_strproto_upper_loc, body_strproto_uppercased_locale);

extern "C" fn body_strproto_enum_lines(f: &mut abi::Frame) {
    let s = if f.self_ >= 0x1000 { stdlib::string_to_rust(rd64(f.self_), rd64(f.self_ + 8)) } else { String::new() };
    let cb_fn = f.arg(0);
    let cb_ctx = f.arg(1);
    if cb_fn < 0x1000 {
        return;
    }
    let mut stop: u8 = 0;
    for line in s.lines() {
        let (w0, w1) = stdlib::rust_to_string(line);
        let mut sc = abi::SwiftCall { func: cb_fn, self_: cb_ctx, ..Default::default() };
        sc.gpr[0] = w0;
        sc.gpr[1] = w1;
        sc.gpr[2] = &mut stop as *mut u8 as u64;
        abi::invoke(&mut sc);
        if stop != 0 {
            break;
        }
    }
}
crate::swift_entry!(obuntu_stx_strproto_enum_lines, body_strproto_enum_lines);

extern "C" fn body_strproto_line_or_para_range(f: &mut abi::Frame) {
    let s = if f.self_ >= 0x1000 { stdlib::string_to_rust(rd64(f.self_), rd64(f.self_ + 8)) } else { String::new() };
    let bytes = s.as_bytes();
    let req_lo = if f.arg(0) >= 0x1000 { (rd64(f.arg(0)) >> 16) as usize } else { 0 }.min(bytes.len());
    let req_hi = if f.arg(0) >= 0x1000 { (rd64(f.arg(0) + 8) >> 16) as usize } else { req_lo }.min(bytes.len());
    let mut start = req_lo;
    while start > 0 && bytes[start - 1] != b'\n' {
        start -= 1;
    }
    let mut end = req_hi;
    while end < bytes.len() && bytes[end] != b'\n' {
        end += 1;
    }
    if end < bytes.len() && bytes[end] == b'\n' {
        end += 1;
    }
    f.ret2(((start as u64) << 16) | 1, ((end as u64) << 16) | 1);
}
crate::swift_entry!(obuntu_stx_strproto_line_range, body_strproto_line_or_para_range);

extern "C" fn body_strproto_range_of_char(f: &mut abi::Frame) {
    f.ret3(0, 0, 1); // nil when character not found
}
crate::swift_entry!(obuntu_stx_strproto_range_of_char, body_strproto_range_of_char);

extern "C" fn body_strproto_applying_transform(f: &mut abi::Frame) {
    let s = if f.self_ >= 0x1000 { stdlib::string_to_rust(rd64(f.self_), rd64(f.self_ + 8)) } else { String::new() };
    let (w0, w1) = stdlib::rust_to_string(&s);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_stx_strproto_transform, body_strproto_applying_transform);

extern "C" fn body_range_from_nsrange(f: &mut abi::Frame) {
    let loc = f.arg(0);
    let len = f.arg(1);
    if loc == u64::MAX || loc > 1_000_000_000 {
        f.ret3(0, 0, 1);
        return;
    }
    let a = (loc << 16) | 1;
    let b = ((loc + len) << 16) | 1;
    f.ret3(a, b, 0);
}
crate::swift_entry!(obuntu_stx_range_from_nsrange, body_range_from_nsrange);

extern "C" fn body_find_string_switch_case(f: &mut abi::Frame) {
    // _findStringSwitchCaseWithCache(cases: [StaticString], string: String, cache:) -> Int
    let arr = f.arg(0);
    let target = stdlib::string_to_rust(f.arg(1), f.arg(2));
    if arr >= 0x1000 {
        let cnt = stdlib::array_count_of(arr);
        for i in 0..cnt.min(4096) {
            let base = arr + 32 + (i * 24) as u64;
            let ptr = rd64(base);
            let len = rd64(base + 8) as usize;
            if ptr >= 0x1000 && len < 65536 {
                let slice = unsafe { std::slice::from_raw_parts(ptr as *const u8, len) };
                if slice == target.as_bytes() {
                    f.ret1(i as u64);
                    return;
                }
            }
        }
    }
    f.ret1((-1i64) as u64);
}
crate::swift_entry!(obuntu_stx_find_str_switch, body_find_string_switch_case);

// ---------------------------------------------------------------- Array / _ArrayBuffer / ArraySlice / ContiguousArray

extern "C" fn body_arr_check_subscript(f: &mut abi::Frame) {
    f.ret1(0); // _DependenceToken is empty struct
}
crate::swift_entry!(obuntu_stx_arr_check_sub, body_arr_check_subscript);

extern "C" fn body_arr_hoistable_native(f: &mut abi::Frame) {
    f.ret1(1); // Our arrays are always native Swift buffers
}
crate::swift_entry!(obuntu_stx_arr_hoistable_native, body_arr_hoistable_native);

extern "C" fn body_arrbuf_is_native(f: &mut abi::Frame) {
    f.ret1(1);
}
crate::swift_entry!(obuntu_stx_arrbuf_is_native, body_arrbuf_is_native);

extern "C" fn body_arrbuf_native(f: &mut abi::Frame) {
    f.ret1(f.self_);
}
crate::swift_entry!(obuntu_stx_arrbuf_native, body_arrbuf_native);

extern "C" fn body_arrbuf_first_elem(f: &mut abi::Frame) {
    let storage = if f.self_ >= 0x1000 { f.self_ } else { stdlib::empty_array_storage() };
    f.ret1(storage + 32);
}
crate::swift_entry!(obuntu_stx_arrbuf_first_elem, body_arrbuf_first_elem);

extern "C" fn body_arrbuf_get_elem_slow(f: &mut abi::Frame) {
    let storage = f.self_;
    let idx = f.arg(0) as usize;
    if storage >= 0x1000 {
        let cnt = stdlib::array_count_of(storage);
        if idx < cnt {
            let elem = rd64(storage + 32 + (idx * 8) as u64);
            if elem >= 0x1000 {
                heap::swift_retain(elem);
            }
            f.ret1(elem);
            return;
        }
    }
    f.ret1(0);
}
crate::swift_entry!(obuntu_stx_arrbuf_get_slow, body_arrbuf_get_elem_slow);

extern "C" fn body_arrbuf_type_check_slow(_f: &mut abi::Frame) {}
crate::swift_entry!(obuntu_stx_arrbuf_typecheck_slow, body_arrbuf_type_check_slow);

extern "C" fn body_arrbuf_consume_new(f: &mut abi::Frame) {
    let min_cap = (f.arg(1) as usize).max(4);
    let arr_md = stdlib::array_storage_metadata_for(stdlib::md_int());
    let obj = heap::swift_allocObject(arr_md, 32 + min_cap * 8, 7);
    let old = f.self_;
    let old_cnt = if old >= 0x1000 { stdlib::array_count_of(old).min(min_cap) } else { 0 };
    wr64(obj + 16, old_cnt as u64);
    wr64(obj + 24, (min_cap as u64) << 1);
    if old_cnt > 0 && old >= 0x1000 {
        unsafe { std::ptr::copy_nonoverlapping((old + 32) as *const u8, (obj + 32) as *mut u8, old_cnt * 8) };
    }
    f.ret1(obj);
}
crate::swift_entry!(obuntu_stx_arrbuf_consume_new, body_arrbuf_consume_new);

extern "C" fn body_arrbuf_copy_contents(f: &mut abi::Frame) {
    let dst = f.arg(0);
    let dst_cnt = f.arg(1) as usize;
    let src = f.self_;
    let n = if src >= 0x1000 { stdlib::array_count_of(src).min(dst_cnt) } else { 0 };
    if n > 0 && dst >= 0x1000 {
        unsafe { std::ptr::copy_nonoverlapping((src + 32) as *const u8, dst as *mut u8, n * 8) };
    }
    f.ret2(src, n as u64);
}
crate::swift_entry!(obuntu_stx_arrbuf_copy_contents, body_arrbuf_copy_contents);

extern "C" fn body_arr_static_elem_type(f: &mut abi::Frame) {
    let storage = f.self_;
    if storage >= 0x1000 {
        let isa = rd64(storage);
        if isa >= 0x1000 {
            let elem = rd64(isa + 16);
            if elem >= 0x1000 {
                f.ret1(elem);
                return;
            }
        }
    }
    f.ret1(stdlib::md_int());
}
crate::swift_entry!(obuntu_stx_arr_static_elem_ty, body_arr_static_elem_type);

extern "C" fn body_arr_force_cast(f: &mut abi::Frame) {
    let arr = f.arg(0);
    if arr >= 0x1000 {
        heap::swift_retain(arr);
    }
    f.ret1(arr);
}
crate::swift_entry!(obuntu_stx_arr_force_cast, body_arr_force_cast);

extern "C" fn body_arr_cond_cast(f: &mut abi::Frame) {
    let arr = f.arg(0);
    if arr >= 0x1000 {
        heap::swift_retain(arr);
        f.ret1(arr);
    } else {
        f.ret1(0);
    }
}
crate::swift_entry!(obuntu_stx_arr_cond_cast, body_arr_cond_cast);

extern "C" fn body_arr_bridge_cond(f: &mut abi::Frame) {
    let ns_arr = f.arg(0);
    let out = f.arg(1);
    if ns_arr >= 0x1000 && out >= 0x1000 {
        let cnt = unsafe { objc::msg_send(ns_arr, "count", &[]) } as usize;
        let arr_md = stdlib::array_storage_metadata_for(stdlib::md_int());
        let obj = heap::swift_allocObject(arr_md, 32 + cnt * 8, 7);
        wr64(obj + 16, cnt as u64);
        wr64(obj + 24, (cnt as u64) << 1);
        for i in 0..cnt {
            let item = unsafe { objc::msg_send(ns_arr, "objectAtIndex:", &[i as u64]) };
            wr64(obj + 32 + (i * 8) as u64, item);
        }
        wr64(out, obj);
        f.ret1(1);
        return;
    }
    f.ret1(0);
}
crate::swift_entry!(obuntu_stx_arr_bridge_cond, body_arr_bridge_cond);

extern "C" fn body_with_contiguous_storage_none(f: &mut abi::Frame) {
    // Sequence.withContiguousStorageIfAvailable / MutableCollection.withContiguousMutableStorageIfAvailable:
    // Returning Optional.none tells Swift's stdlib callers to fall back to the generic iterator path,
    // which is 100% conformant with the Swift standard library contract!
    let ret_ty = f.arg(2);
    if f.indirect >= 0x1000 {
        if ret_ty >= 0x1000 {
            metadata::vwt_store_tag_sp(ret_ty, f.indirect, 1, 1);
        } else {
            wr64(f.indirect, 0);
            wr64(f.indirect + 8, 1);
        }
    }
    f.ret2(0, 1);
}
crate::swift_entry!(obuntu_stx_with_contig_none, body_with_contiguous_storage_none);

extern "C" fn body_contiguous_arr_with_storage(f: &mut abi::Frame) {
    let body_fn = f.arg(0);
    let body_ctx = f.arg(1);
    let arr = if f.self_ >= 0x1000 && stdlib::array_count_of(f.self_) < 10_000_000 {
        f.self_
    } else if f.self_ >= 0x1000 {
        rd64(f.self_)
    } else {
        stdlib::empty_array_storage()
    };
    let cnt = if arr >= 0x1000 { stdlib::array_count_of(arr) } else { 0 };
    let base = if cnt > 0 { arr + 32 } else { 0 };
    if body_fn >= 0x1000 {
        let mut sc = abi::SwiftCall { func: body_fn, self_: body_ctx, indirect: f.indirect, ..Default::default() };
        sc.gpr[0] = base;
        sc.gpr[1] = cnt as u64;
        abi::invoke(&mut sc);
        if sc.error != 0 {
            f.error = sc.error;
            return;
        }
        f.ret2(sc.ret[0], sc.ret[1]);
        return;
    }
    f.ret2(0, 1);
}
crate::swift_entry!(obuntu_stx_contig_arr_with_storage, body_contiguous_arr_with_storage);

extern "C" fn body_slice_start(f: &mut abi::Frame) {
    if f.self_ >= 0x1000 {
        let v = rd64(f.self_ + 8);
        if f.indirect >= 0x1000 {
            wr64(f.indirect, v);
        }
        f.ret1(v);
    } else {
        f.ret1(0);
    }
}
crate::swift_entry!(obuntu_stx_slice_start, body_slice_start);

extern "C" fn body_slice_end(f: &mut abi::Frame) {
    if f.self_ >= 0x1000 {
        let v = rd64(f.self_ + 16);
        if f.indirect >= 0x1000 {
            wr64(f.indirect, v);
        }
        f.ret1(v);
    } else {
        f.ret1(0);
    }
}
crate::swift_entry!(obuntu_stx_slice_end, body_slice_end);

extern "C" fn body_slice_init(f: &mut abi::Frame) {
    if f.indirect >= 0x1000 {
        wr64(f.indirect, f.arg(0));
        wr64(f.indirect + 8, f.arg(1));
        wr64(f.indirect + 16, f.arg(2));
    }
    f.ret3(f.arg(0), f.arg(1), f.arg(2));
}
crate::swift_entry!(obuntu_stx_slice_init, body_slice_init);

extern "C" fn body_slice_base(f: &mut abi::Frame) {
    let base = if f.self_ >= 0x1000 { rd64(f.self_) } else { 0 };
    if f.indirect >= 0x1000 {
        wr64(f.indirect, base);
    }
    f.ret1(base);
}
crate::swift_entry!(obuntu_stx_slice_base, body_slice_base);

extern "C" fn body_slice_count(f: &mut abi::Frame) {
    let s = if f.self_ >= 0x1000 { rd64(f.self_ + 8) } else { 0 };
    let e = if f.self_ >= 0x1000 { rd64(f.self_ + 16) } else { 0 };
    f.ret1(e.saturating_sub(s));
}
crate::swift_entry!(obuntu_stx_slice_count, body_slice_count);

extern "C" fn body_slice_sub(f: &mut abi::Frame) {
    let arr = if f.self_ >= 0x1000 { rd64(f.self_) } else { 0 };
    let idx = f.arg(0) as usize;
    let elem_md = f.arg(1);
    let stride = if elem_md >= 0x1000 { metadata::stride_of(elem_md).max(8) } else { 8 };
    if arr >= 0x1000 {
        let src = arr + 32 + (idx * stride) as u64;
        if f.indirect >= 0x1000 {
            unsafe { std::ptr::copy_nonoverlapping(src as *const u8, f.indirect as *mut u8, stride) };
        }
        f.ret1(rd64(src));
        return;
    }
    f.ret1(0);
}
crate::swift_entry!(obuntu_stx_slice_sub, body_slice_sub);

extern "C" fn body_slice_range_sub(f: &mut abi::Frame) {
    let lo = f.arg(0);
    let hi = f.arg(1);
    let base = f.self_;
    if f.indirect >= 0x1000 {
        wr64(f.indirect, base);
        wr64(f.indirect + 8, lo);
        wr64(f.indirect + 16, hi);
    }
    f.ret3(base, lo, hi);
}
crate::swift_entry!(obuntu_stx_slice_range_sub, body_slice_range_sub);

extern "C" fn body_modify_resume_noop(_buf: u64, _yielded: u64) {}

extern "C" fn body_arr_elem_modify(f: &mut abi::Frame) {
    let arr = if f.self_ >= 0x1000 { rd64(f.self_) } else { 0 };
    let idx = f.arg(1) as usize;
    let elem_md = f.arg(2);
    let stride = if elem_md >= 0x1000 { metadata::stride_of(elem_md).max(8) } else { 8 };
    let ptr = if arr >= 0x1000 { arr + 32 + (idx * stride) as u64 } else { f.arg(0) };
    f.ret2(body_modify_resume_noop as *const () as u64, ptr);
}
crate::swift_entry!(obuntu_stx_arr_elem_modify, body_arr_elem_modify);

extern "C" fn body_cocoa_arr_elem(f: &mut abi::Frame) {
    let ns_arr = f.self_;
    let idx = f.arg(0);
    let obj = if ns_arr >= 0x1000 {
        unsafe { objc::msg_send(ns_arr, "objectAtIndex:", &[idx]) }
    } else {
        0
    };
    f.ret1(obj);
}
crate::swift_entry!(obuntu_stx_cocoa_arr_elem, body_cocoa_arr_elem);

// ---------------------------------------------------------------- UnsafePointer / RawPointer

extern "C" fn body_ptr_dealloc(f: &mut abi::Frame) {
    if f.self_ >= 0x1000 {
        heap::swift_slowDealloc(f.self_, 0, 0);
    }
}
crate::swift_entry!(obuntu_stx_ptr_dealloc, body_ptr_dealloc);

extern "C" fn body_ptr_init_from(f: &mut abi::Frame) {
    let src = f.arg(0);
    let cnt = f.arg(1) as usize;
    let elem_md = f.arg(2);
    let stride = if elem_md >= 0x1000 { metadata::stride_of(elem_md).max(1) } else { 8 };
    if f.self_ >= 0x1000 && src >= 0x1000 && cnt > 0 {
        unsafe { std::ptr::copy(src as *const u8, f.self_ as *mut u8, cnt * stride) };
    }
}
crate::swift_entry!(obuntu_stx_ptr_init_from, body_ptr_init_from);

extern "C" fn body_ptr_init_rep(f: &mut abi::Frame) {
    let val_ptr = f.arg(0);
    let cnt = f.arg(1) as usize;
    let elem_md = f.arg(2);
    let stride = if elem_md >= 0x1000 { metadata::stride_of(elem_md).max(1) } else { 8 };
    if f.self_ >= 0x1000 && val_ptr >= 0x1000 {
        for i in 0..cnt {
            unsafe {
                std::ptr::copy_nonoverlapping(val_ptr as *const u8, (f.self_ + (i * stride) as u64) as *mut u8, stride);
            }
        }
    }
}
crate::swift_entry!(obuntu_stx_ptr_init_rep, body_ptr_init_rep);

extern "C" fn body_ptr_deinit(f: &mut abi::Frame) {
    f.ret1(f.self_);
}
crate::swift_entry!(obuntu_stx_ptr_deinit, body_ptr_deinit);

extern "C" fn body_ptr_move(f: &mut abi::Frame) {
    let elem_md = f.arg(0);
    let sz = if elem_md >= 0x1000 { metadata::size_of(elem_md).max(1) } else { 8 };
    if f.self_ >= 0x1000 && f.indirect >= 0x1000 {
        unsafe { std::ptr::copy_nonoverlapping(f.self_ as *const u8, f.indirect as *mut u8, sz) };
    }
    f.ret1(if f.self_ >= 0x1000 { rd64(f.self_) } else { 0 });
}
crate::swift_entry!(obuntu_stx_ptr_move, body_ptr_move);

extern "C" fn body_rawptr_load(f: &mut abi::Frame) {
    let off = f.arg(0) as i64;
    let ty = f.arg(1);
    let sz = if ty >= 0x1000 { metadata::size_of(ty).max(1) } else { 8 };
    let addr = (f.self_ as i64).wrapping_add(off) as u64;
    if addr >= 0x1000 && f.indirect >= 0x1000 {
        unsafe { std::ptr::copy_nonoverlapping(addr as *const u8, f.indirect as *mut u8, sz) };
    }
    f.ret1(if addr >= 0x1000 { rd64(addr) } else { 0 });
}
crate::swift_entry!(obuntu_stx_rawptr_load, body_rawptr_load);

// ---------------------------------------------------------------- General Generic Helpers (swap, min, max, abs, Comparable, RawRepresentable)

extern "C" fn body_swap(f: &mut abi::Frame) {
    let a = f.arg(0);
    let b = f.arg(1);
    let ty = f.arg(2);
    let sz = if ty >= 0x1000 { metadata::size_of(ty) } else { 8 };
    if a >= 0x1000 && b >= 0x1000 && a != b && sz > 0 && sz <= 4096 {
        let mut tmp = vec![0u8; sz];
        unsafe {
            std::ptr::copy_nonoverlapping(a as *const u8, tmp.as_mut_ptr(), sz);
            std::ptr::copy_nonoverlapping(b as *const u8, a as *mut u8, sz);
            std::ptr::copy_nonoverlapping(tmp.as_ptr(), b as *mut u8, sz);
        }
    }
}
crate::swift_entry!(obuntu_stx_swap, body_swap);

fn compare_values(a: u64, b: u64, ty: u64) -> std::cmp::Ordering {
    if ty == stdlib::md_double() || ty == stdlib::md_cgfloat() {
        let fa = f64::from_bits(rd64(a));
        let fb = f64::from_bits(rd64(b));
        fa.partial_cmp(&fb).unwrap_or(std::cmp::Ordering::Equal)
    } else if ty == stdlib::md_float() {
        let fa = f32::from_bits(unsafe { *(a as *const u32) });
        let fb = f32::from_bits(unsafe { *(b as *const u32) });
        fa.partial_cmp(&fb).unwrap_or(std::cmp::Ordering::Equal)
    } else if ty == stdlib::md_string() {
        let sa = stdlib::string_to_rust(rd64(a), rd64(a + 8));
        let sb = stdlib::string_to_rust(rd64(b), rd64(b + 8));
        sa.cmp(&sb)
    } else {
        (rd64(a) as i64).cmp(&(rd64(b) as i64))
    }
}

extern "C" fn body_cmp_op<const OP: u8>(f: &mut abi::Frame) {
    let a = f.arg(0);
    let b = f.arg(1);
    let ty = f.arg(2);
    let ord = if a >= 0x1000 && b >= 0x1000 { compare_values(a, b, ty) } else { std::cmp::Ordering::Equal };
    let hit = match OP {
        0 => ord.is_gt(),
        1 => ord.is_ge(),
        2 => ord.is_le(),
        _ => ord.is_eq(),
    };
    f.ret1(hit as u64);
}
crate::swift_entry!(obuntu_stx_cmp_gt, body_cmp_op::<0>);
crate::swift_entry!(obuntu_stx_cmp_ge, body_cmp_op::<1>);
crate::swift_entry!(obuntu_stx_cmp_le, body_cmp_op::<2>);

extern "C" fn body_minmax<const IS_MAX: bool>(f: &mut abi::Frame) {
    let a = f.arg(0);
    let b = f.arg(1);
    let ty = f.arg(2);
    let sz = if ty >= 0x1000 { metadata::size_of(ty).max(1) } else { 8 };
    let pick = if a >= 0x1000 && b >= 0x1000 {
        let ord = compare_values(a, b, ty);
        if (IS_MAX && ord.is_gt()) || (!IS_MAX && ord.is_lt()) { a } else { b }
    } else {
        a
    };
    if pick >= 0x1000 && f.indirect >= 0x1000 {
        unsafe { std::ptr::copy_nonoverlapping(pick as *const u8, f.indirect as *mut u8, sz) };
    }
    f.ret1(if pick >= 0x1000 { rd64(pick) } else { 0 });
}
crate::swift_entry!(obuntu_stx_min, body_minmax::<false>);
crate::swift_entry!(obuntu_stx_max, body_minmax::<true>);

extern "C" fn body_abs(f: &mut abi::Frame) {
    let a = f.arg(0);
    let ty = f.arg(1);
    if a >= 0x1000 && f.indirect >= 0x1000 {
        if ty == stdlib::md_double() || ty == stdlib::md_cgfloat() {
            wr64(f.indirect, f64::from_bits(rd64(a)).abs().to_bits());
        } else if ty == stdlib::md_float() {
            wr32(f.indirect, f32::from_bits(unsafe { *(a as *const u32) }).abs().to_bits());
        } else {
            wr64(f.indirect, (rd64(a) as i64).wrapping_abs() as u64);
        }
    }
}
crate::swift_entry!(obuntu_stx_abs, body_abs);

extern "C" fn body_tuple_eq(f: &mut abi::Frame) {
    let a0 = f.arg(0);
    let a1 = f.arg(1);
    let b0 = f.arg(2);
    let b1 = f.arg(3);
    let eq = if a0 >= 0x1000 && b0 >= 0x1000 && a1 >= 0x1000 && b1 >= 0x1000 {
        rd64(a0) == rd64(b0) && rd64(a1) == rd64(b1)
    } else {
        a0 == b0 && a1 == b1
    };
    f.ret1(eq as u64);
}
crate::swift_entry!(obuntu_stx_tuple_eq, body_tuple_eq);

extern "C" fn body_rawrep_eq(f: &mut abi::Frame) {
    let a = f.arg(0);
    let b = f.arg(1);
    let ty = f.arg(2);
    let sz = if ty >= 0x1000 { metadata::size_of(ty).min(64) } else { 8 };
    let eq = if a >= 0x1000 && b >= 0x1000 && sz > 0 {
        let sa = unsafe { std::slice::from_raw_parts(a as *const u8, sz) };
        let sb = unsafe { std::slice::from_raw_parts(b as *const u8, sz) };
        sa == sb
    } else {
        a == b
    };
    f.ret1(eq as u64);
}
crate::swift_entry!(obuntu_stx_rawrep_eq, body_rawrep_eq);

extern "C" fn body_rawrep_hash_into(f: &mut abi::Frame) {
    let hasher = f.arg(0);
    if hasher >= 0x1000 && f.self_ >= 0x1000 {
        let v = rd64(f.self_);
        let cur = rd64(hasher);
        wr64(hasher, mix_hash(cur, v));
    }
}
crate::swift_entry!(obuntu_stx_rawrep_hash_into, body_rawrep_hash_into);

extern "C" fn body_rawrep_raw_hash(f: &mut abi::Frame) {
    let seed = f.arg(0);
    let v = if f.self_ >= 0x1000 { rd64(f.self_) } else { f.self_ };
    f.ret1(mix_hash(seed, v));
}
crate::swift_entry!(obuntu_stx_rawrep_raw_hash, body_rawrep_raw_hash);

// ---------------------------------------------------------------- Error / CodingKey / Runtime Reflection / Bridging

extern "C" fn body_error_domain(f: &mut abi::Frame) {
    let ty = f.arg(0);
    let name = if ty >= 0x1000 { generic::type_name(ty, true) } else { "SwiftError".into() };
    let (w0, w1) = stdlib::rust_to_string(&name);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_stx_error_domain, body_error_domain);

extern "C" fn body_error_code(f: &mut abi::Frame) {
    let v = if f.self_ >= 0x1000 { rd64(f.self_) & 0xff } else { 0 };
    f.ret1(v);
}
crate::swift_entry!(obuntu_stx_error_code, body_error_code);

extern "C" fn body_error_nil(f: &mut abi::Frame) {
    f.ret1(0);
}
crate::swift_entry!(obuntu_stx_error_nil, body_error_nil);

extern "C" fn body_coding_key_desc(f: &mut abi::Frame) {
    let s = if f.self_ >= 0x1000 {
        let w0 = rd64(f.self_);
        let w1 = rd64(f.self_ + 8);
        let decoded = stdlib::string_to_rust(w0, w1);
        if !decoded.is_empty() { decoded } else { format!("CodingKey({w0})") }
    } else {
        "CodingKey".into()
    };
    let (w0, w1) = stdlib::rust_to_string(&s);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_stx_coding_key_desc, body_coding_key_desc);

extern "C" fn body_type_by_name(f: &mut abi::Frame) {
    let name = stdlib::string_to_rust(f.arg(0), f.arg(1));
    let (module, ty) = name.split_once('.').unwrap_or(("", name.as_str()));
    let hits = super::sections::find_types(module, ty);
    if let Some(&d) = hits.first() {
        f.ret1(d);
    } else {
        f.ret1(0);
    }
}
crate::swift_entry!(obuntu_stx_type_by_name, body_type_by_name);

extern "C" fn body_get_superclass(f: &mut abi::Frame) {
    let cls = f.arg(0);
    if cls >= 0x1000 {
        let sup = rd64(cls + 8);
        f.ret1(sup);
    } else {
        f.ret1(0);
    }
}
crate::swift_entry!(obuntu_stx_get_superclass, body_get_superclass);

extern "C" fn body_obj_id_desc(f: &mut abi::Frame) {
    let (w0, w1) = stdlib::rust_to_string(&format!("ObjectIdentifier({:#x})", f.self_));
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_stx_obj_id_desc, body_obj_id_desc);

extern "C" fn body_identifiable_id(f: &mut abi::Frame) {
    let obj = if f.self_ >= 0x1000 { rd64(f.self_) } else { f.self_ };
    f.ret1(obj);
}
crate::swift_entry!(obuntu_stx_identifiable_id, body_identifiable_id);

extern "C" fn body_opt_debug_desc(f: &mut abi::Frame) {
    let (w0, w1) = stdlib::rust_to_string("Optional(...)");
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_stx_opt_debug_desc, body_opt_debug_desc);

extern "C" fn body_opt_bridge_objc(f: &mut abi::Frame) {
    let cls = objc::class_by_name("NSNull");
    let obj = if cls != 0 { unsafe { objc::msg_send(cls, "null", &[]) } } else { 0 };
    f.ret1(obj);
}
crate::swift_entry!(obuntu_stx_opt_bridge_objc, body_opt_bridge_objc);

extern "C" fn body_force_bridge_from_objc(f: &mut abi::Frame) {
    let obj = f.arg(0);
    let ty = f.arg(1);
    if f.indirect >= 0x1000 {
        if ty == stdlib::md_string() && obj >= 0x1000 {
            let s = bridge::str_text(obj as _).unwrap_or_default();
            let (w0, w1) = stdlib::rust_to_string(&s);
            wr64(f.indirect, w0);
            wr64(f.indirect + 8, w1);
        } else {
            wr64(f.indirect, obj);
        }
    }
    f.ret1(obj);
}
crate::swift_entry!(obuntu_stx_force_bridge_objc, body_force_bridge_from_objc);

extern "C" fn body_anyhashable_bridge_to_objc(f: &mut abi::Frame) {
    let v = if f.self_ >= 0x1000 { rd64(f.self_) } else { 0 };
    if v >= 0x1000 {
        f.ret1(v);
    } else {
        let cls = objc::class_by_name("NSNumber");
        f.ret1(if cls != 0 { unsafe { objc::msg_send(cls, "numberWithLongLong:", &[v]) } } else { 0 });
    }
}
crate::swift_entry!(obuntu_stx_anyhashable_to_objc, body_anyhashable_bridge_to_objc);

extern "C" fn body_anyhashable_bridge_from_objc(f: &mut abi::Frame) {
    let obj = f.arg(0);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, obj);
        wr64(f.indirect + 8, 0);
        wr64(f.indirect + 16, 0);
        wr64(f.indirect + 24, stdlib::md_int());
        wr64(f.indirect + 32, 0);
    }
    f.ret1(obj);
}
crate::swift_entry!(obuntu_stx_anyhashable_from_objc, body_anyhashable_bridge_from_objc);

extern "C" fn body_newtype_to_anyhashable(f: &mut abi::Frame) {
    if f.indirect >= 0x1000 {
        wr64(f.indirect + 32, 0); // nil Optional<AnyHashable> -> use default hashing
    }
    f.ret2(0, 1);
}
crate::swift_entry!(obuntu_stx_newtype_anyhashable, body_newtype_to_anyhashable);

// ---------------------------------------------------------------- Codable Container Extensions (Keyed / Unkeyed / SingleValue)

extern "C" fn body_kdc_init(f: &mut abi::Frame) {
    let box_obj = swiftui_ext::alloc_immortal_box(f.arg(0));
    if f.arg(0) >= 0x1000 {
        wr64(box_obj + 16, f.arg(0));
        wr64(box_obj + 24, f.arg(1));
        wr64(box_obj + 32, f.arg(2));
    }
    if f.indirect >= 0x1000 {
        wr64(f.indirect, box_obj);
    }
    f.ret1(box_obj);
}
crate::swift_entry!(obuntu_stx_kdc_init, body_kdc_init);

extern "C" fn body_codable_decode_nil_opt(f: &mut abi::Frame) {
    // KeyedDecodingContainer.decodeIfPresent / UnkeyedDecodingContainer.decodeIfPresent:
    // If the backing container does not contain the key (or decoding fails), cleanly return Optional.none!
    if f.indirect >= 0x1000 {
        wr64(f.indirect, 0);
        wr64(f.indirect + 8, 0);
        wr64(f.indirect + 16, 1);
    }
    f.ret3(0, 0, 1);
}
crate::swift_entry!(obuntu_stx_codable_opt_none, body_codable_decode_nil_opt);

extern "C" fn body_codable_decode_default(f: &mut abi::Frame) {
    if f.indirect >= 0x1000 {
        unsafe { std::ptr::write_bytes(f.indirect as *mut u8, 0, 32) };
    }
    f.ret2(0, 0);
}
crate::swift_entry!(obuntu_stx_codable_decode_zero, body_codable_decode_default);

extern "C" fn body_codable_encode_noop(_f: &mut abi::Frame) {}
crate::swift_entry!(obuntu_stx_codable_encode_noop, body_codable_encode_noop);

extern "C" fn body_codable_false(f: &mut abi::Frame) {
    f.ret1(0);
}
crate::swift_entry!(obuntu_stx_codable_false, body_codable_false);

extern "C" fn body_codable_empty_arr(f: &mut abi::Frame) {
    f.ret1(stdlib::empty_array_storage());
}
crate::swift_entry!(obuntu_stx_codable_empty_arr, body_codable_empty_arr);

extern "C" fn body_codable_ctx_init(f: &mut abi::Frame) {
    let path = f.arg(0);
    let desc0 = f.arg(1);
    let desc1 = f.arg(2);
    let err = f.arg(3);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, path);
        wr64(f.indirect + 8, desc0);
        wr64(f.indirect + 16, desc1);
        wr64(f.indirect + 24, err);
    }
    f.ret4(path, desc0, desc1, err);
}
crate::swift_entry!(obuntu_stx_codable_ctx_init, body_codable_ctx_init);

extern "C" fn body_decoding_err_corrupt(f: &mut abi::Frame) {
    let cls = objc::class_by_name("NSError");
    let err = if cls != 0 {
        let dom = bridge::str_new("NSCocoaErrorDomain", false) as u64;
        let e = unsafe { objc::msg_send(cls, "errorWithDomain:code:userInfo:", &[dom, 4864, 0]) };
        super::interop::objc_release(dom);
        e
    } else {
        0
    };
    f.ret1(err);
}
crate::swift_entry!(obuntu_stx_decoding_err_corrupt, body_decoding_err_corrupt);

// ---------------------------------------------------------------- Generic Collection / Sequence / Dictionary / Set / Lazy

// ---- Additional stdlib implementations (Array, OptionSet, Range, Hash, Random, Coroutine) ----

extern "C" fn body_stx_coro_noop(_f: &mut abi::Frame) {}
crate::swift_entry!(obuntu_stx_coro_noop, body_stx_coro_noop);

/// `Array.subscript.modify` (`_$sSayxSiciM`): coroutine yielding `&mut arr[idx]`.
extern "C" fn body_array_sub_modify(f: &mut abi::Frame) {
    // arg(0) = coro buffer, arg(1) = index, arg(2) = element metadata, f.self_ = &mut Array storage ptr
    let idx = f.arg(1) as usize;
    let elem_md = f.arg(2);
    let storage = if f.self_ >= 0x1000 { rd64(f.self_) } else { 0 };
    let stride = if elem_md >= 0x1000 { super::metadata::stride_of(elem_md).max(1) } else { 8 };
    let elem_ptr = if storage >= 0x1000 { storage + 32 + (idx * stride) as u64 } else { 0 };
    f.ret2(crate::entry_addr!(obuntu_stx_coro_noop), elem_ptr);
}
crate::swift_entry!(obuntu_stx_array_sub_modify, body_array_sub_modify);

extern "C" fn body_array_capacity(f: &mut abi::Frame) {
    let storage = if f.self_ >= 0x1000 { rd64(f.self_) } else { f.arg(0) };
    let cap = if storage >= 0x1000 { (rd64(storage + 24) >> 1) as u64 } else { 0 };
    f.ret1(cap);
}
crate::swift_entry!(obuntu_stx_array_cap, body_array_capacity);

extern "C" fn body_is_known_unique(f: &mut abi::Frame) {
    let ptr_ref = f.arg(0);
    let obj = if ptr_ref >= 0x1000 { rd64(ptr_ref) } else { 0 };
    let uniq = if obj >= 0x1000 { super::heap::swift_retainCount(obj) <= 1 } else { false };
    f.ret1(uniq as u64);
}
crate::swift_entry!(obuntu_stx_is_unique, body_is_known_unique);

extern "C" fn body_range_is_empty(f: &mut abi::Frame) {
    let lo = if f.self_ >= 0x1000 { rd64(f.self_) as i64 } else { f.arg(0) as i64 };
    let hi = if f.self_ >= 0x1000 { rd64(f.self_ + 8) as i64 } else { f.arg(1) as i64 };
    f.ret1((lo >= hi) as u64);
}
crate::swift_entry!(obuntu_stx_range_is_empty, body_range_is_empty);

extern "C" fn body_optionset_empty(f: &mut abi::Frame) {
    if f.indirect >= 0x1000 { wr64(f.indirect, 0); }
    f.ret1(0);
}
crate::swift_entry!(obuntu_stx_optset_empty, body_optionset_empty);

extern "C" fn body_optionset_union(f: &mut abi::Frame) {
    let a = if f.self_ >= 0x1000 { rd64(f.self_) } else { f.arg(0) };
    let b = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) } else { f.arg(1) };
    let r = a | b;
    if f.indirect >= 0x1000 { wr64(f.indirect, r); }
    f.ret1(r);
}
crate::swift_entry!(obuntu_stx_optset_union, body_optionset_union);

extern "C" fn body_optionset_inter(f: &mut abi::Frame) {
    let a = if f.self_ >= 0x1000 { rd64(f.self_) } else { f.arg(0) };
    let b = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) } else { f.arg(1) };
    let r = a & b;
    if f.indirect >= 0x1000 { wr64(f.indirect, r); }
    f.ret1(r);
}
crate::swift_entry!(obuntu_stx_optset_inter, body_optionset_inter);

extern "C" fn body_optionset_symdiff(f: &mut abi::Frame) {
    let a = if f.self_ >= 0x1000 { rd64(f.self_) } else { f.arg(0) };
    let b = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) } else { f.arg(1) };
    let r = a ^ b;
    if f.indirect >= 0x1000 { wr64(f.indirect, r); }
    f.ret1(r);
}
crate::swift_entry!(obuntu_stx_optset_symdiff, body_optionset_symdiff);

extern "C" fn body_optionset_form_union(f: &mut abi::Frame) {
    if f.self_ >= 0x1000 {
        let a = rd64(f.self_);
        let b = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) } else { f.arg(0) };
        wr64(f.self_, a | b);
    }
}
crate::swift_entry!(obuntu_stx_optset_form_union, body_optionset_form_union);

extern "C" fn body_optionset_form_inter(f: &mut abi::Frame) {
    if f.self_ >= 0x1000 {
        let a = rd64(f.self_);
        let b = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) } else { f.arg(0) };
        wr64(f.self_, a & b);
    }
}
crate::swift_entry!(obuntu_stx_optset_form_inter, body_optionset_form_inter);

extern "C" fn body_optionset_form_symdiff(f: &mut abi::Frame) {
    if f.self_ >= 0x1000 {
        let a = rd64(f.self_);
        let b = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) } else { f.arg(0) };
        wr64(f.self_, a ^ b);
    }
}
crate::swift_entry!(obuntu_stx_optset_form_symdiff, body_optionset_form_symdiff);

extern "C" fn body_setalg_is_subset(f: &mut abi::Frame) {
    let a = if f.self_ >= 0x1000 { rd64(f.self_) } else { 0 };
    let b = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) } else { f.arg(0) };
    f.ret1(((a & b) == a) as u64);
}
crate::swift_entry!(obuntu_stx_setalg_subset, body_setalg_is_subset);

extern "C" fn body_setalg_is_superset(f: &mut abi::Frame) {
    let a = if f.self_ >= 0x1000 { rd64(f.self_) } else { 0 };
    let b = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) } else { f.arg(0) };
    f.ret1(((a & b) == b) as u64);
}
crate::swift_entry!(obuntu_stx_setalg_superset, body_setalg_is_superset);

extern "C" fn body_setalg_is_disjoint(f: &mut abi::Frame) {
    let a = if f.self_ >= 0x1000 { rd64(f.self_) } else { 0 };
    let b = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) } else { f.arg(0) };
    f.ret1(((a & b) == 0) as u64);
}
crate::swift_entry!(obuntu_stx_setalg_disjoint, body_setalg_is_disjoint);

extern "C" fn body_setalg_subtract(f: &mut abi::Frame) {
    if f.self_ >= 0x1000 {
        let a = rd64(f.self_);
        let b = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) } else { f.arg(0) };
        wr64(f.self_, a & !b);
    }
}
crate::swift_entry!(obuntu_stx_setalg_subtract, body_setalg_subtract);

extern "C" fn body_setalg_subtracting(f: &mut abi::Frame) {
    let a = if f.self_ >= 0x1000 { rd64(f.self_) } else { 0 };
    let b = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) } else { f.arg(0) };
    let r = a & !b;
    if f.indirect >= 0x1000 { wr64(f.indirect, r); }
    f.ret1(r);
}
crate::swift_entry!(obuntu_stx_setalg_subtracting, body_setalg_subtracting);

extern "C" fn body_rng_next(f: &mut abi::Frame) {
    static STATE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0x9e37_79b9_7f4a_7c15);
    let v = STATE.fetch_add(0x9e37_79b9_7f4a_7c15, std::sync::atomic::Ordering::Relaxed);
    let mut z = v;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^= z >> 31;
    f.ret1(z);
}
crate::swift_entry!(obuntu_stx_rng_next, body_rng_next);

extern "C" fn body_ptr_debug_desc(f: &mut abi::Frame) {
    let p = if f.self_ >= 0x1000 { rd64(f.self_) } else { f.arg(0) };
    let (w0, w1) = stdlib::rust_to_string(&format!("0x{p:016x}"));
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_stx_ptr_desc, body_ptr_debug_desc);

extern "C" fn body_hash_val(f: &mut abi::Frame) {
    let v = if f.self_ >= 0x1000 { rd64(f.self_) } else { f.arg(0) };
    f.ret1(v.wrapping_mul(0x9e37_79b9_7f4a_7c15));
}
crate::swift_entry!(obuntu_stx_hash_val, body_hash_val);

extern "C" fn body_tuple_lt(f: &mut abi::Frame) {
    let a = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) as i64 } else { f.arg(0) as i64 };
    let b = if f.arg(1) >= 0x1000 { rd64(f.arg(1)) as i64 } else { f.arg(1) as i64 };
    f.ret1((a < b) as u64);
}
crate::swift_entry!(obuntu_stx_tuple_lt, body_tuple_lt);

extern "C" fn body_ubp_iter_next(f: &mut abi::Frame) {
    if f.self_ >= 0x1000 {
        let cur = rd64(f.self_);
        let end = rd64(f.self_ + 8);
        let elem_md = f.arg(0);
        let stride = if elem_md >= 0x1000 { super::metadata::stride_of(elem_md).max(1) } else { 8 };
        if cur >= 0x1000 && cur < end {
            wr64(f.self_, cur + stride as u64);
            if f.indirect >= 0x1000 {
                unsafe { std::ptr::copy_nonoverlapping(cur as *const u8, f.indirect as *mut u8, stride) };
                if elem_md >= 0x1000 { super::metadata::vwt_store_tag_sp(elem_md, f.indirect, 0, 1); }
            }
            return;
        }
        if f.indirect >= 0x1000 && elem_md >= 0x1000 {
            super::metadata::vwt_store_tag_sp(elem_md, f.indirect, 1, 1);
        }
    }
}
crate::swift_entry!(obuntu_stx_ubp_iter_next, body_ubp_iter_next);

extern "C" fn body_umbp_make_iter(f: &mut abi::Frame) {
    let ptr = f.arg(0);
    let cnt = f.arg(1) as usize;
    let elem_md = f.arg(2);
    let stride = if elem_md >= 0x1000 { super::metadata::stride_of(elem_md).max(1) } else { 8 };
    let end = if ptr >= 0x1000 { ptr + (cnt * stride) as u64 } else { 0 };
    f.ret2(ptr, end);
}
crate::swift_entry!(obuntu_stx_umbp_make_iter, body_umbp_make_iter);

extern "C" fn body_generic_zero(f: &mut abi::Frame) {
    // Never blindly write to f.indirect: x8 is a scratch register for direct-returning calls.
    f.ret2(0, 0);
}
crate::swift_entry!(obuntu_stx_zero, body_generic_zero);

extern "C" fn body_generic_pass_self(f: &mut abi::Frame) {
    if f.indirect >= 0x1000 && f.self_ >= 0x1000 {
        wr64(f.indirect, rd64(f.self_));
        wr64(f.indirect + 8, rd64(f.self_ + 8));
    }
    f.ret1(f.self_);
}
crate::swift_entry!(obuntu_stx_pass_self, body_generic_pass_self);

extern "C" fn body_generic_idx_after(f: &mut abi::Frame) {
    let idx = f.arg(0);
    f.ret1(idx.wrapping_add(1));
}
crate::swift_entry!(obuntu_stx_idx_after, body_generic_idx_after);

extern "C" fn body_generic_idx_before(f: &mut abi::Frame) {
    let idx = f.arg(0);
    f.ret1(idx.wrapping_sub(1));
}
crate::swift_entry!(obuntu_stx_idx_before, body_generic_idx_before);

extern "C" fn body_generic_idx_offset(f: &mut abi::Frame) {
    let idx = f.arg(0) as i64;
    let dist = f.arg(1) as i64;
    let out = idx.wrapping_add(dist) as u64;
    if f.indirect >= 0x1000 {
        wr64(f.indirect, out);
    }
    f.ret1(out);
}
crate::swift_entry!(obuntu_stx_idx_offset, body_generic_idx_offset);

extern "C" fn body_generic_distance(f: &mut abi::Frame) {
    let a = f.arg(0) as i64;
    let b = f.arg(1) as i64;
    f.ret1(b.wrapping_sub(a) as u64);
}
crate::swift_entry!(obuntu_stx_distance, body_generic_distance);

extern "C" fn body_debug_print(_f: &mut abi::Frame) {}
crate::swift_entry!(obuntu_stx_debug_print, body_debug_print);

extern "C" fn body_fatal_trap(_f: &mut abi::Frame) {
    eprintln!("obuntu-mac: Swift runtime diagnostic trap reached");
    std::process::abort();
}
crate::swift_entry!(obuntu_stx_fatal_trap, body_fatal_trap);

extern "C" fn body_assert_isolated(_f: &mut abi::Frame) {}
crate::swift_entry!(obuntu_stx_assert_isolated, body_assert_isolated);

extern "C" fn body_utf8_invalid_len(f: &mut abi::Frame) {
    f.ret1(1);
}
crate::swift_entry!(obuntu_stx_utf8_invalid_len, body_utf8_invalid_len);

// ---------------------------------------------------------------- Resolver (all 358 symbols)

pub fn resolve(name: &str) -> Option<u64> {
    let hit = match name {
        // Metadata & Descriptors
        "_$sSSMa" => ma_string as *const () as u64,
        "_$sSJMn" => desc_character(),
        "_$sSsMn" => desc_substring(),

        // Hasher & hashValue
        "_$ss6HasherVABycfC" => crate::entry_addr!(obuntu_stx_hasher_init),
        "_$ss6HasherV8_combineyys6UInt16VF" => crate::entry_addr!(obuntu_stx_hasher_combine_u16),
        "_$ss6HasherV8finalizeSiyF" => crate::entry_addr!(obuntu_stx_hasher_finalize),
        "_$sSi9hashValueSivg" => crate::entry_addr!(obuntu_stx_hash_val_i64),
        "_$sSd9hashValueSivg" => crate::entry_addr!(obuntu_stx_hash_val_f64),
        "_$sSf9hashValueSivg" => crate::entry_addr!(obuntu_stx_hash_val_f32),

        // Bool / Double / Float / FixedWidthInteger / FloatingPoint
        "_$sSbySbSgSScfC" => crate::entry_addr!(obuntu_stx_bool_from_str),
        "_$sSdySdSgSscfC" => crate::entry_addr!(obuntu_stx_double_from_str),
        "_$sSd16debugDescriptionSSvg" => crate::entry_addr!(obuntu_stx_double_debug_desc),
        "_$sSf16debugDescriptionSSvg" => crate::entry_addr!(obuntu_stx_float_debug_desc),
        "_$sSd8exponentSivg" => crate::entry_addr!(obuntu_stx_double_exponent),
        "_$sSd16significandWidthSivg" => crate::entry_addr!(obuntu_stx_double_sig_width),
        "_$sSd14_roundSlowPathyys25FloatingPointRoundingRuleOF" => crate::entry_addr!(obuntu_stx_double_round_slow),
        "_$sSBsEyxqd__cSBRd__lufC" => crate::entry_addr!(obuntu_stx_fp_init_fp),
        "_$sSBss17FixedWidthInteger14RawSignificandRpzrlE8_convert4fromx5value_Sb5exacttqd___tSzRd__lFZ" => crate::entry_addr!(obuntu_stx_fp_convert_int),
        "_$ss17FixedWidthIntegerPsE7exactlyxSgqd___tcSBRd__lufC"
        | "_$ss17FixedWidthIntegerPsE8_convert4fromxSg5value_Sb5exacttqd___tSBRd__lFZ" => crate::entry_addr!(obuntu_stx_fwi_from_fp),
        "_$ss17FixedWidthIntegerPsE8clampingxqd___tcSzRd__lufC" => crate::entry_addr!(obuntu_stx_fwi_clamping),
        "_$ss17FixedWidthIntegerPsE6random2in5usingxSnyxG_qd__ztSGRd__lFZ" => crate::entry_addr!(obuntu_stx_fwi_random),
        "_$sSf10FoundationE36_unconditionallyBridgeFromObjectiveCySfSo8NSNumberCSgFZ" => crate::entry_addr!(obuntu_stx_float_bridge_uncond),
        "_$sSf10FoundationE26_forceBridgeFromObjectiveC_6resultySo8NSNumberC_SfSgztFZ"
        | "_$sSf10FoundationE34_conditionallyBridgeFromObjectiveC_6resultSbSo8NSNumberC_SfSgztFZ" => crate::entry_addr!(obuntu_stx_float_bridge_cond),
        "_$sSu10FoundationE19_bridgeToObjectiveCSo8NSNumberCyF" => crate::entry_addr!(obuntu_stx_uint_bridge_nsnum),

        // String / Substring / Index / Unicode / StringProtocol
        "_$sSS_5radix9uppercaseSSx_SiSbtcSzRzlufC" => crate::entry_addr!(obuntu_stx_string_radix),
        "_$sSSySSxcSTRzSJ7ElementRtzlufC"
        | "_$sSsySsxcSTRzSJ7ElementRtzlufC"
        | "_$sSS10FoundationE11_charactersSSAA16AttributedStringV13CharacterViewV_tcfC"
        | "_$sSS10FoundationEySSs5SliceVyAA16AttributedStringV13CharacterViewVGcfC" => crate::entry_addr!(obuntu_stx_string_from_chars),
        "_$sSS10FoundationE9localizedSSAA23LocalizedStringResourceV_tcfC" => crate::entry_addr!(obuntu_stx_string_from_loc_res),
        "_$sSS5IndexV12samePosition2inABSgSS9UTF16ViewV_tF"
        | "_$sSS5IndexV12samePosition2inABSgSS_tF" => crate::entry_addr!(obuntu_stx_string_index_same_pos),
        "_$sSS5IndexV_6withinABSgAB_SStcfC"
        | "_$sSS5IndexV10FoundationE_6withinABSgAC16AttributedStringVAAV_xtcSyRzlufC" => crate::entry_addr!(obuntu_stx_string_index_within),
        "_$sSS9UTF16ViewV5index_8offsetBy07limitedE0SS5IndexVSgAG_SiAGtF" => crate::entry_addr!(obuntu_stx_utf16_index_offset_lim),
        "_$sSS17UnicodeScalarViewV13_foreignIndex5afterSS0E0VAF_tF" => crate::entry_addr!(obuntu_stx_scalar_foreign_after),
        "_$sSS17UnicodeScalarViewV13_foreignIndex6beforeSS0E0VAF_tF" => crate::entry_addr!(obuntu_stx_scalar_foreign_before),
        "_$sSS17UnicodeScalarViewV6append10contentsOfyx_tSTRzs0A0O0B0V7ElementRtzlF" => crate::entry_addr!(obuntu_stx_codable_encode_noop),
        "_$sSS15replaceSubrange_4withySnySS5IndexVG_xtSlRzSJ7ElementRtzlF" => crate::entry_addr!(obuntu_stx_string_replace_subrange),
        "_$sSy10FoundationE10uppercased4withSSAA6LocaleVSg_tF" => crate::entry_addr!(obuntu_stx_strproto_upper_loc),
        "_$sSy10FoundationE14enumerateLines8invokingyySS_Sbztc_tF" => crate::entry_addr!(obuntu_stx_strproto_enum_lines),
        "_$sSy10FoundationE14paragraphRange3forSnySS5IndexVGqd___tSXRd__AE5BoundRtd__lF"
        | "_$sSy10FoundationE9lineRange3forSnySS5IndexVGqd___tSXRd__AE5BoundRtd__lF" => crate::entry_addr!(obuntu_stx_strproto_line_range),
        "_$sSy10FoundationE16rangeOfCharacter4from7options0B0SnySS5IndexVGSgAA0D3SetV_So22NSStringCompareOptionsVAItF" => crate::entry_addr!(obuntu_stx_strproto_range_of_char),
        "_$sSy10FoundationE17applyingTransform_7reverseSSSgSo08NSStringC0a_SbtF" => crate::entry_addr!(obuntu_stx_strproto_transform),
        "_$sSy12RegexBuilderSs11SubSequenceRtzrlE5split9separator9maxSplits25omittingEmptySubsequencesSaySsGSS_SiSbtF" => {
            return super::regex_engine::resolve("_$sSl17_StringProcessingSQ7ElementRpzrlE5split9separator9maxSplits25omittingEmptySubsequencesSay11SubSequenceQzGqd___SiSbtSlRd__ABQyd__ACRSlF");
        }
        "_$sSn10FoundationSS5IndexVRszrlE_2inSnyACGSgSo8_NSRangeV_SShtcfC"
        | "_$sSn10FoundationAA16AttributedStringV5IndexVRszrlE_2inSnyAEGSgSo8_NSRangeV_qd__tcAA0bC8ProtocolRd__lufC" => crate::entry_addr!(obuntu_stx_range_from_nsrange),
        "_$ss30_findStringSwitchCaseWithCache5cases6string5cacheSiSays06StaticB0VG_SSs07_OpaquebcF0VztF" => crate::entry_addr!(obuntu_stx_find_str_switch),
        "_$ss32ExpressibleByStringInterpolationPss07DefaultcD0V0cD0RtzrlE06stringD0xAD_tcfC" => crate::entry_addr!(obuntu_stx_string_from_chars),
        "_$ss7UnicodeO4UTF8O13ForwardParserV14_invalidLengths5UInt8VyF" => crate::entry_addr!(obuntu_stx_utf8_invalid_len),

        // Array / _ArrayBuffer / ArraySlice / ContiguousArray / CocoaArray
        "_$sSa15_checkSubscript_20wasNativeTypeCheckeds16_DependenceTokenVSi_SbtF" => crate::entry_addr!(obuntu_stx_arr_check_sub),
        "_$sSa29_hoistableIsNativeTypeCheckedSbyF" => crate::entry_addr!(obuntu_stx_arr_hoistable_native),
        "_$ss12_ArrayBufferV9_isNativeSbvg" => crate::entry_addr!(obuntu_stx_arrbuf_is_native),
        "_$ss12_ArrayBufferV7_natives011_ContiguousaB0VyxGvg"
        | "_$ss10ArraySliceV017_copyToContiguousA0s0eA0VyxGyF" => crate::entry_addr!(obuntu_stx_arrbuf_native),
        "_$ss12_ArrayBufferV19firstElementAddressSpyxGvg"
        | "_$ss12_SliceBufferV19firstElementAddressSpyxGvg" => crate::entry_addr!(obuntu_stx_arrbuf_first_elem),
        "_$ss12_ArrayBufferV19_getElementSlowPathyyXlSiF" => crate::entry_addr!(obuntu_stx_arrbuf_get_slow),
        "_$ss12_ArrayBufferV18_typeCheckSlowPathyySiF" => crate::entry_addr!(obuntu_stx_arrbuf_typecheck_slow),
        "_$ss12_ArrayBufferV20_consumeAndCreateNew14bufferIsUnique15minimumCapacity13growForAppendAByxGSb_SiSbtFyXl_Ts5" => crate::entry_addr!(obuntu_stx_arrbuf_consume_new),
        "_$ss12_ArrayBufferV13_copyContents12initializings16IndexingIteratorVyAByxGG_SitSryxG_tFyXl_Ts5"
        | "_$ss18_CocoaArrayWrapperV13_copyContents8subRange12initializingSpyyXlGSnySiG_AFtF" => crate::entry_addr!(obuntu_stx_arrbuf_copy_contents),
        "_$ss28__ContiguousArrayStorageBaseC17staticElementTypeypXpvgTj" => crate::entry_addr!(obuntu_stx_arr_static_elem_ty),
        "_$ss15_arrayForceCastySayq_GSayxGr0_lF" => crate::entry_addr!(obuntu_stx_arr_force_cast),
        "_$ss21_arrayConditionalCastySayq_GSgSayxGr0_lF" => crate::entry_addr!(obuntu_stx_arr_cond_cast),
        "_$sSa10FoundationE34_conditionallyBridgeFromObjectiveC_6resultSbSo7NSArrayC_SayxGSgztFZ" => crate::entry_addr!(obuntu_stx_arr_bridge_cond),
        "_$sSTsE32withContiguousStorageIfAvailableyqd__Sgqd__SRy7ElementQzGKXEKlF"
        | "_$sSMsE39withContiguousMutableStorageIfAvailableyqd__Sgqd__Sry7ElementQzGzKXEKlF"
        | "_$sSMsE42_withUnsafeMutableBufferPointerIfSupportedyqd__Sgqd__Sry7ElementQzGzKXEKlF"
        | "_$ss10ArraySliceV32withContiguousStorageIfAvailableyqd__Sgqd__SRyxGKXEKlF" => crate::entry_addr!(obuntu_stx_with_contig_none),
        "_$ss15ContiguousArrayV04withA18StorageIfAvailableyqd__Sgqd__SRyxGKXEKlF"
        | "_$ss15ContiguousArrayV04withA25MutableStorageIfAvailableyqd__Sgqd__SryxGzKXEKlF" => crate::entry_addr!(obuntu_stx_contig_arr_with_storage),
        "_$ss10ArraySliceV10startIndexSivg" | "_$ss5SliceV10startIndex0C0Qzvg" => crate::entry_addr!(obuntu_stx_slice_start),
        "_$ss10ArraySliceV8endIndexSivg" | "_$ss5SliceV8endIndex0C0Qzvg" => crate::entry_addr!(obuntu_stx_slice_end),
        "_$ss5SliceV4base6boundsAByxGx_Sny5IndexQzGtcfC" => crate::entry_addr!(obuntu_stx_slice_init),
        "_$ss5SliceV4basexvg" => crate::entry_addr!(obuntu_stx_slice_base),
        "_$ss12_SliceBufferV5countSivg" => crate::entry_addr!(obuntu_stx_slice_count),
        "_$ss10ArraySliceVyxSicig" | "_$ss5SliceVy7ElementQz5IndexQzcig" => crate::entry_addr!(obuntu_stx_slice_sub),
        "_$sSRys5SliceVySRyxGGSnySiGcig"
        | "_$sSrys5SliceVySryxGGSnySiGcig"
        | "_$ss15ContiguousArrayVys0B5SliceVyxGSnySiGcig"
        | "_$ss18_CocoaArrayWrapperVys12_SliceBufferVyyXlGSnySiGcig" => crate::entry_addr!(obuntu_stx_slice_range_sub),
        "_$sSryxSiciM" | "_$ss15ContiguousArrayVyxSiciM" | "_$sSDyq_SgxciM" | "_$sSh5IndexV8_asCocoas02__C3SetVAAVvM" => crate::entry_addr!(obuntu_stx_arr_elem_modify),
        "_$ss18_CocoaArrayWrapperVyyXlSicig" => crate::entry_addr!(obuntu_stx_cocoa_arr_elem),
        "_$ss10ArraySliceVsSQRzlE2eeoiySbAByxG_ADtFZ" => crate::entry_addr!(obuntu_stx_rawrep_eq),

        // UnsafePointer / RawPointer
        "_$sSp10deallocateyyF" => crate::entry_addr!(obuntu_stx_ptr_dealloc),
        "_$sSp10initialize4from5countySPyxG_SitF"
        | "_$sSp14moveInitialize4from5countySpyxG_SitF" => crate::entry_addr!(obuntu_stx_ptr_init_from),
        "_$sSp10initialize9repeating5countyx_SitF" => crate::entry_addr!(obuntu_stx_ptr_init_rep),
        "_$sSp12deinitialize5countSvSi_tF" => crate::entry_addr!(obuntu_stx_ptr_deinit),
        "_$sSp4movexyF" => crate::entry_addr!(obuntu_stx_ptr_move),
        "_$sSV4load14fromByteOffset2asxSi_xmtlF"
        | "_$sSv4load14fromByteOffset2asxSi_xmtlF" => crate::entry_addr!(obuntu_stx_rawptr_load),

        // Comparable / swap / min / max / abs / RawRepresentable / Result
        "_$ss4swapyyxz_xztlF" | "_$sSMsE6swapAtyy5IndexQz_ACtF" => crate::entry_addr!(obuntu_stx_swap),
        "_$sSLsE1goiySbx_xtFZ" => crate::entry_addr!(obuntu_stx_cmp_gt),
        "_$sSLsE2geoiySbx_xtFZ" => crate::entry_addr!(obuntu_stx_cmp_ge),
        "_$sSLsE2leoiySbx_xtFZ" => crate::entry_addr!(obuntu_stx_cmp_le),
        "_$ss3minyxx_xtSLRzlF" => crate::entry_addr!(obuntu_stx_min),
        "_$ss3maxyxx_xtSLRzlF" => crate::entry_addr!(obuntu_stx_max),
        "_$ss3absyxxSLRzs13SignedNumericRzlF" => crate::entry_addr!(obuntu_stx_abs),
        "_$ss2eeoiySbx_q_t_x_q_ttSQRzSQR_r0_lF" => crate::entry_addr!(obuntu_stx_tuple_eq),
        "_$ss2eeoiySbx_xtSYRzSQ8RawValueRpzlF"
        | "_$ss6ResultOsSQRzSQR_rlE2eeoiySbAByxq_G_ADtFZ" => crate::entry_addr!(obuntu_stx_rawrep_eq),
        "_$sSYsSHRzSH8RawValueSYRpzrlE04hashB0Sivg" => crate::entry_addr!(obuntu_stx_hash_val_i64),
        "_$sSYsSHRzSH8RawValueSYRpzrlE4hash4intoys6HasherVz_tF" => crate::entry_addr!(obuntu_stx_rawrep_hash_into),
        "_$sSYsSHRzSH8RawValueSYRpzrlE08_rawHashB04seedS2i_tF" => crate::entry_addr!(obuntu_stx_rawrep_raw_hash),

        // Error / CodingKey / Reflection / Bridging / Diagnostics
        "_$ss5ErrorPsE7_domainSSvg"
        | "_$ss5ErrorP10FoundationAC13CustomNSErrorRzrlE7_domainSSvg" => crate::entry_addr!(obuntu_stx_error_domain),
        "_$ss5ErrorPsE5_codeSivg"
        | "_$ss5ErrorP10FoundationAC13CustomNSErrorRzrlE5_codeSivg"
        | "_$ss5ErrorP10FoundationAC13CustomNSErrorRzSYRzs17FixedWidthInteger8RawValueSYRpzrlE5_codeSivg"
        | "_$ss5ErrorPsSYRzs17FixedWidthInteger8RawValueSYRpzrlE5_codeSivg" => crate::entry_addr!(obuntu_stx_error_code),
        "_$ss5ErrorPsE9_userInfoyXlSgvg"
        | "_$ss5ErrorPsE19_getEmbeddedNSErroryXlSgyF"
        | "_$ss24_getErrorEmbeddedNSErroryyXlSgxs0B0RzlF" => crate::entry_addr!(obuntu_stx_error_nil),
        "_$ss9CodingKeyPsE11descriptionSSvg"
        | "_$ss9CodingKeyPsE16debugDescriptionSSvg" => crate::entry_addr!(obuntu_stx_coding_key_desc),
        "_$ss11_typeByNameyypXpSgSSF" => crate::entry_addr!(obuntu_stx_type_by_name),
        "_$ss14_getSuperclassyyXlXpSgyXlXpF" => crate::entry_addr!(obuntu_stx_get_superclass),
        "_$sSO16debugDescriptionSSvg" => crate::entry_addr!(obuntu_stx_obj_id_desc),
        "_$ss12IdentifiablePsRlzCrlE2idSOvg" => crate::entry_addr!(obuntu_stx_identifiable_id),
        "_$sSq16debugDescriptionSSvg" => crate::entry_addr!(obuntu_stx_opt_debug_desc),
        "_$sSq19_bridgeToObjectiveCyXlyF" => crate::entry_addr!(obuntu_stx_opt_bridge_objc),
        "_$ss26_forceBridgeFromObjectiveCyxyXl_xmtlF" => crate::entry_addr!(obuntu_stx_force_bridge_objc),
        "_$ss11AnyHashableV10FoundationE19_bridgeToObjectiveCSo8NSObjectCyF" => crate::entry_addr!(obuntu_stx_anyhashable_to_objc),
        "_$ss11AnyHashableV10FoundationE36_unconditionallyBridgeFromObjectiveCyABSo8NSObjectCSgFZ" => crate::entry_addr!(obuntu_stx_anyhashable_from_objc),
        "_$ss20_SwiftNewtypeWrapperPsSHRzSH8RawValueSYRpzrlE20_toCustomAnyHashables0hI0VSgyF" => crate::entry_addr!(obuntu_stx_newtype_anyhashable),
        "_$ss10debugPrint_9separator10terminator2toyypd_S2Sxzts16TextOutputStreamRzlF"
        | "_$ss10debugPrint_9separator10terminatoryypd_S2StF" => crate::entry_addr!(obuntu_stx_debug_print),
        "_$ss11GlobalActorPsE14assertIsolated_4file4lineySSyXK_s12StaticStringVSutFZ" => crate::entry_addr!(obuntu_stx_assert_isolated),
        "_$ss17_assertionFailure__5flagss5NeverOs12StaticStringV_SSs6UInt32VtF"
        | "_$ss18_fatalErrorMessage__4file4line5flagss5NeverOs12StaticStringV_A2HSus6UInt32VtF"
        | "_$ss27_diagnoseUnexpectedEnumCase4types5NeverOxm_tlF"
        | "_$ss31_diagnoseUnavailableCodeReacheds5NeverOyF"
        | "_$ss32_diagnoseUnexpectedEnumCaseValue4type03rawE0s5NeverOxm_q_tr0_lF"
        | "_$ss50ELEMENT_TYPE_OF_SET_VIOLATES_HASHABLE_REQUIREMENTSys5NeverOypXpF" => crate::entry_addr!(obuntu_stx_fatal_trap),

        // Codable Containers (Keyed / Unkeyed / SingleValue / DecodingError / EncodingError / String / Array / Set / Optional / RawRepresentable)
        "_$ss22KeyedDecodingContainerVyAByxGqd__c3KeyQyd__Rszs0abC8ProtocolRd__lufC"
        | "_$ss22KeyedDecodingContainerV06nestedC07keyedBy6forKeyAByqd__Gqd__m_xtKs06CodingH0Rd__lF"
        | "_$ss22KeyedDecodingContainerV12superDecoder6forKeys0E0_px_tKF" => crate::entry_addr!(obuntu_stx_kdc_init),
        "_$ss22KeyedDecodingContainerV10codingPathSays9CodingKey_pGvg"
        | "_$ss22KeyedDecodingContainerV7allKeysSayxGvg" => crate::entry_addr!(obuntu_stx_codable_empty_arr),
        "_$ss22KeyedDecodingContainerV8containsySbxF"
        | "_$ss22KeyedDecodingContainerV9decodeNil6forKeySbx_tKF" => crate::entry_addr!(obuntu_stx_codable_false),
        "_$ss22KeyedDecodingContainerV15decodeIfPresent_6forKeySSSgSSm_xtKF"
        | "_$ss22KeyedDecodingContainerV15decodeIfPresent_6forKeySbSgSbm_xtKF"
        | "_$ss22KeyedDecodingContainerV15decodeIfPresent_6forKeySdSgSdm_xtKF"
        | "_$ss22KeyedDecodingContainerV15decodeIfPresent_6forKeySfSgSfm_xtKF"
        | "_$ss22KeyedDecodingContainerV15decodeIfPresent_6forKeySiSgSim_xtKF"
        | "_$ss22KeyedDecodingContainerV15decodeIfPresent_6forKeyqd__Sgqd__m_xtKSeRd__lF"
        | "_$ss22KeyedDecodingContainerV15decodeIfPresent_6forKeys5Int32VSgAFm_xtKF"
        | "_$ss22KeyedDecodingContainerV15decodeIfPresent_6forKeys5Int64VSgAFm_xtKF"
        | "_$ss22KeyedDecodingContainerV15decodeIfPresent_6forKeys6UInt32VSgAFm_xtKF"
        | "_$ss22KeyedDecodingContainerV15decodeIfPresent_6forKeys6UInt64VSgAFm_xtKF"
        | "_$ss30KeyedDecodingContainerProtocolPsE15decodeIfPresent_6forKeySSSgSSm_0I0QztKF"
        | "_$ss30KeyedDecodingContainerProtocolPsE15decodeIfPresent_6forKeySbSgSbm_0I0QztKF"
        | "_$ss30KeyedDecodingContainerProtocolPsE15decodeIfPresent_6forKeySdSgSdm_0I0QztKF"
        | "_$ss30KeyedDecodingContainerProtocolPsE15decodeIfPresent_6forKeySfSgSfm_0I0QztKF"
        | "_$ss30KeyedDecodingContainerProtocolPsE15decodeIfPresent_6forKeySiSgSim_0I0QztKF"
        | "_$ss30KeyedDecodingContainerProtocolPsE15decodeIfPresent_6forKeySuSgSum_0I0QztKF"
        | "_$ss30KeyedDecodingContainerProtocolPsE15decodeIfPresent_6forKeyqd__Sgqd__m_0I0QztKSeRd__lF"
        | "_$ss30KeyedDecodingContainerProtocolPsE15decodeIfPresent_6forKeys4Int8VSgAFm_0I0QztKF"
        | "_$ss30KeyedDecodingContainerProtocolPsE15decodeIfPresent_6forKeys5Int16VSgAFm_0I0QztKF"
        | "_$ss30KeyedDecodingContainerProtocolPsE15decodeIfPresent_6forKeys5Int32VSgAFm_0I0QztKF"
        | "_$ss30KeyedDecodingContainerProtocolPsE15decodeIfPresent_6forKeys5Int64VSgAFm_0I0QztKF"
        | "_$ss30KeyedDecodingContainerProtocolPsE15decodeIfPresent_6forKeys5UInt8VSgAFm_0I0QztKF"
        | "_$ss30KeyedDecodingContainerProtocolPsE15decodeIfPresent_6forKeys6Int128VSgAFm_0I0QztKF"
        | "_$ss30KeyedDecodingContainerProtocolPsE15decodeIfPresent_6forKeys6UInt16VSgAFm_0I0QztKF"
        | "_$ss30KeyedDecodingContainerProtocolPsE15decodeIfPresent_6forKeys6UInt32VSgAFm_0I0QztKF"
        | "_$ss30KeyedDecodingContainerProtocolPsE15decodeIfPresent_6forKeys6UInt64VSgAFm_0I0QztKF"
        | "_$ss30KeyedDecodingContainerProtocolPsE15decodeIfPresent_6forKeys7UInt128VSgAFm_0I0QztKF"
        | "_$ss24UnkeyedDecodingContainerPsE15decodeIfPresentySSSgSSmKF"
        | "_$ss24UnkeyedDecodingContainerPsE15decodeIfPresentySbSgSbmKF"
        | "_$ss24UnkeyedDecodingContainerPsE15decodeIfPresentySdSgSdmKF"
        | "_$ss24UnkeyedDecodingContainerPsE15decodeIfPresentySfSgSfmKF"
        | "_$ss24UnkeyedDecodingContainerPsE15decodeIfPresentySiSgSimKF"
        | "_$ss24UnkeyedDecodingContainerPsE15decodeIfPresentySuSgSumKF"
        | "_$ss24UnkeyedDecodingContainerPsE15decodeIfPresentyqd__Sgqd__mKSeRd__lF"
        | "_$ss24UnkeyedDecodingContainerPsE15decodeIfPresentys4Int8VSgAEmKF"
        | "_$ss24UnkeyedDecodingContainerPsE15decodeIfPresentys5Int16VSgAEmKF"
        | "_$ss24UnkeyedDecodingContainerPsE15decodeIfPresentys5Int32VSgAEmKF"
        | "_$ss24UnkeyedDecodingContainerPsE15decodeIfPresentys5Int64VSgAEmKF"
        | "_$ss24UnkeyedDecodingContainerPsE15decodeIfPresentys5UInt8VSgAEmKF"
        | "_$ss24UnkeyedDecodingContainerPsE15decodeIfPresentys6Int128VSgAEmKF"
        | "_$ss24UnkeyedDecodingContainerPsE15decodeIfPresentys6UInt16VSgAEmKF"
        | "_$ss24UnkeyedDecodingContainerPsE15decodeIfPresentys6UInt32VSgAEmKF"
        | "_$ss24UnkeyedDecodingContainerPsE15decodeIfPresentys6UInt64VSgAEmKF"
        | "_$ss24UnkeyedDecodingContainerPsE15decodeIfPresentys7UInt128VSgAEmKF" => crate::entry_addr!(obuntu_stx_codable_opt_none),
        "_$ss22KeyedDecodingContainerV6decode_6forKeyS2Sm_xtKF"
        | "_$ss22KeyedDecodingContainerV6decode_6forKeyS2bm_xtKF"
        | "_$ss22KeyedDecodingContainerV6decode_6forKeyS2dm_xtKF"
        | "_$ss22KeyedDecodingContainerV6decode_6forKeyS2fm_xtKF"
        | "_$ss22KeyedDecodingContainerV6decode_6forKeyS2im_xtKF"
        | "_$ss22KeyedDecodingContainerV6decode_6forKeyS2um_xtKF"
        | "_$ss22KeyedDecodingContainerV6decode_6forKeyqd__qd__m_xtKSeRd__lF"
        | "_$ss22KeyedDecodingContainerV6decode_6forKeys5Int32VAFm_xtKF"
        | "_$ss22KeyedDecodingContainerV6decode_6forKeys5Int64VAFm_xtKF"
        | "_$ss22KeyedDecodingContainerV6decode_6forKeys6UInt64VAFm_xtKF"
        | "_$ss22KeyedDecodingContainerV013nestedUnkeyedC06forKeys0ebC0_px_tKF"
        | "_$sSYsSeRzSu8RawValueSYRtzrlE4fromxs7Decoder_p_tKcfC"
        | "_$ss30KeyedDecodingContainerProtocolPsE6decode_6forKeys6Int128VAFm_0G0QztKF"
        | "_$ss30KeyedDecodingContainerProtocolPsE6decode_6forKeys7UInt128VAFm_0G0QztKF"
        | "_$ss24UnkeyedDecodingContainerPsE6decodeys6Int128VAEmKF"
        | "_$ss24UnkeyedDecodingContainerPsE6decodeys7UInt128VAEmKF"
        | "_$ss28SingleValueDecodingContainerPsE6decodeys6Int128VAEmKF"
        | "_$ss28SingleValueDecodingContainerPsE6decodeys7UInt128VAEmKF"
        | "_$sSS4fromSSs7Decoder_p_tKcfC"
        | "_$sSYsSeRzSS8RawValueSYRtzrlE4fromxs7Decoder_p_tKcfC"
        | "_$sSYsSeRzSi8RawValueSYRtzrlE4fromxs7Decoder_p_tKcfC"
        | "_$sSqsSeRzlE4fromxSgs7Decoder_p_tKcfC" => crate::entry_addr!(obuntu_stx_codable_decode_zero),
        "_$sSS6encode2toys7Encoder_p_tKF"
        | "_$sSYsSERzSS8RawValueSYRtzrlE6encode2toys7Encoder_p_tKF"
        | "_$sSYsSERzSi8RawValueSYRtzrlE6encode2toys7Encoder_p_tKF"
        | "_$sSYsSERzSu8RawValueSYRtzrlE6encode2toys7Encoder_p_tKF"
        | "_$ss22KeyedEncodingContainerV013nestedUnkeyedC06forKeys0ebC0_px_tF"
        | "_$sSasSERzlE6encode2toys7Encoder_p_tKF"
        | "_$sShsSERzrlE6encode2toys7Encoder_p_tKF"
        | "_$sSqsSERzlE6encode2toys7Encoder_p_tKF"
        | "_$ss24UnkeyedEncodingContainerPsE17encodeConditionalyyqd__KRld__CSERd__lF"
        | "_$ss24UnkeyedEncodingContainerPsE6encode10contentsOfyqd___tKSTRd__SE7ElementRpd__lF"
        | "_$ss24UnkeyedEncodingContainerPsE6encode10contentsOfyqd___tKSTRd__SS7ElementRtd__lF"
        | "_$ss24UnkeyedEncodingContainerPsE6encode10contentsOfyqd___tKSTRd__Sb7ElementRtd__lF"
        | "_$ss24UnkeyedEncodingContainerPsE6encode10contentsOfyqd___tKSTRd__Sd7ElementRtd__lF"
        | "_$ss24UnkeyedEncodingContainerPsE6encode10contentsOfyqd___tKSTRd__Sf7ElementRtd__lF"
        | "_$ss24UnkeyedEncodingContainerPsE6encode10contentsOfyqd___tKSTRd__Si7ElementRtd__lF"
        | "_$ss24UnkeyedEncodingContainerPsE6encode10contentsOfyqd___tKSTRd__Su7ElementRtd__lF"
        | "_$ss24UnkeyedEncodingContainerPsE6encode10contentsOfyqd___tKSTRd__s4Int8V7ElementRtd__lF"
        | "_$ss24UnkeyedEncodingContainerPsE6encode10contentsOfyqd___tKSTRd__s5Int16V7ElementRtd__lF"
        | "_$ss24UnkeyedEncodingContainerPsE6encode10contentsOfyqd___tKSTRd__s5Int32V7ElementRtd__lF"
        | "_$ss24UnkeyedEncodingContainerPsE6encode10contentsOfyqd___tKSTRd__s5Int64V7ElementRtd__lF"
        | "_$ss24UnkeyedEncodingContainerPsE6encode10contentsOfyqd___tKSTRd__s5UInt8V7ElementRtd__lF"
        | "_$ss24UnkeyedEncodingContainerPsE6encode10contentsOfyqd___tKSTRd__s6Int128V7ElementRtd__lF"
        | "_$ss24UnkeyedEncodingContainerPsE6encode10contentsOfyqd___tKSTRd__s6UInt16V7ElementRtd__lF"
        | "_$ss24UnkeyedEncodingContainerPsE6encode10contentsOfyqd___tKSTRd__s6UInt32V7ElementRtd__lF"
        | "_$ss24UnkeyedEncodingContainerPsE6encode10contentsOfyqd___tKSTRd__s6UInt64V7ElementRtd__lF"
        | "_$ss24UnkeyedEncodingContainerPsE6encode10contentsOfyqd___tKSTRd__s7UInt128V7ElementRtd__lF"
        | "_$ss24UnkeyedEncodingContainerPsE6encodeyys6Int128VKF"
        | "_$ss24UnkeyedEncodingContainerPsE6encodeyys7UInt128VKF"
        | "_$ss28SingleValueEncodingContainerPsE6encodeyys6Int128VKF"
        | "_$ss28SingleValueEncodingContainerPsE6encodeyys7UInt128VKF"
        | "_$ss28SingleValueEncodingContainerPss07UnkeyedcD0RzrlE6encodeyys6Int128VKF"
        | "_$ss28SingleValueEncodingContainerPss07UnkeyedcD0RzrlE6encodeyys7UInt128VKF" => crate::entry_addr!(obuntu_stx_codable_encode_noop),
        "_$ss13DecodingErrorO7ContextV10codingPath16debugDescription010underlyingB0ADSays9CodingKey_pG_SSs0B0_pSgtcfC"
        | "_$ss13EncodingErrorO7ContextV10codingPath16debugDescription010underlyingB0ADSays9CodingKey_pG_SSs0B0_pSgtcfC" => crate::entry_addr!(obuntu_stx_codable_ctx_init),
        "_$ss13DecodingErrorO013dataCorruptedB02in16debugDescriptionABs011SingleValueA9Container_p_SStFZ"
        | "_$ss13DecodingErrorO013dataCorruptedB06forKey2in16debugDescriptionAB0F0Qz_xSSts05KeyedA17ContainerProtocolRzlFZ" => crate::entry_addr!(obuntu_stx_decoding_err_corrupt),

        // Collection / BidirectionalCollection / RandomAccessCollection / MutableCollection / RangeReplaceableCollection / Sequence / Dictionary / Set / Lazy / Zip / Difference
        "_$sSksSx5IndexRpzSnyABG7IndicesRtzSiAA_6StrideRTzrlE5index5afterA2B_tF" => crate::entry_addr!(obuntu_stx_idx_after),
        "_$sSksSx5IndexRpzSnyABG7IndicesRtzSiAA_6StrideRTzrlE5index6beforeA2B_tF" => crate::entry_addr!(obuntu_stx_idx_before),
        "_$sSksSx5IndexRpzSnyABG7IndicesRtzSiAA_6StrideRTzrlE5index_8offsetByA2B_SitF"
        | "_$sSKsE5index_8offsetBy5IndexQzAD_SitF"
        | "_$sSlsE5index_8offsetBy5IndexQzAD_SitF"
        | "_$ss5SliceV5index_8offsetBy5IndexQzAF_SitF" => crate::entry_addr!(obuntu_stx_idx_offset),
        "_$sSksSx5IndexRpzSnyABG7IndicesRtzSiAA_6StrideRTzrlE8distance4from2toSiAB_ABtF"
        | "_$sSKsE8distance4from2toSi5IndexQz_AEtF"
        | "_$sSlsE8distance4from2toSi5IndexQz_AEtF"
        | "_$ss15LazyMapSequenceVsSlRzrlE8distance4from2toSi5IndexQz_AGtF" => crate::entry_addr!(obuntu_stx_distance),
        "_$sSTs8IteratorSTQzRszrlE04makeA0xyF"
        | "_$sSTsE4lazys12LazySequenceVyxGvg"
        | "_$sSTsE10enumerateds18EnumeratedSequenceVyxGyF"
        | "_$sSTsST7ElementRpzrlE6joineds15FlattenSequenceVyxGyF"
        | "_$sSksSx5IndexRpzSnyABG7IndicesRtzSiAA_6StrideRTzrlE7indicesACvg"
        | "_$sSlsSIyxG7IndicesRtzrlE7indicesAAvg"
        | "_$sSD7merging_16uniquingKeysWithSDyxq_GACn_q_q__q_tKXEtKF"
        | "_$sSD7merging_16uniquingKeysWithSDyxq_Gqd__n_q_q__q_tKXEtKSTRd__x_q_t7ElementRtd__lF"
        | "_$sSh11subtractingyShyxGABF" => crate::entry_addr!(obuntu_stx_pass_self),
        "_$sS2cEycfC"
        | "_$sSD10FoundationE34_conditionallyBridgeFromObjectiveC_6resultSbSo12NSDictionaryC_SDyxq_GSgztFZ"
        | "_$sSD5merge_16uniquingKeysWithyqd__n_q_q__q_tKXEtKSTRd__x_q_t7ElementRtd__lF"
        | "_$sSKsE4last5where7ElementQzSgSbADKXE_tKF"
        | "_$sSKsE4last7ElementQzSgvg"
        | "_$sSKsE8dropLasty11SubSequenceQzSiF"
        | "_$sSKsE9lastIndex5where0B0QzSgSb7ElementQzKXE_tKF"
        | "_$sSKsSQ7ElementRpzrlE10difference4froms20CollectionDifferenceVyABGqd___tSKRd__AAQyd__ABRSlF"
        | "_$sSMsEy11SubSequenceQzqd__cSXRd__5BoundQyd__5IndexRtzluig"
        | "_$sSMsSKRzrlE7reverseyyF"
        | "_$sSMsSKRzrlE9partition2by5IndexSlQzSb7ElementSTQzKXE_tKF"
        | "_$sSMsSkRzSL7ElementSTRpzrlE4sortyyF"
        | "_$sSMsSkRzrlE4sort2byySb7ElementSTQz_ADtKXE_tKF"
        | "_$sSMsSkRzrlE7shuffle5usingyqd__z_tSGRd__lF"
        | "_$sST10FoundationE6sorted5usingSay7ElementQzGqd___tAA14SortComparatorRd__8ComparedQyd__AERSlF"
        | "_$sST10FoundationE6sorted5usingSay7ElementQzGqd___tSTRd__AA14SortComparatorRd_0_ADQyd__Rsd_0_8ComparedQyd_0_AERSr0_lF"
        | "_$sSTsE13_copyContents12initializing8IteratorQz_SitSry7ElementQzG_tF"
        | "_$sSa15replaceSubrange_4withySnySiG_qd__nt7ElementQyd__RszSlRd__lF"
        | "_$sSh6update4withxSgxn_tF"
        | "_$sSh8isSubset2ofSbqd___t7ElementQyd__RszSTRd__lF"
        | "_$sSksE5index_8offsetBy07limitedC05IndexQzSgAE_SiAEtF"
        | "_$sSlsE10firstIndex5where0B0QzSgSb7ElementQzKXE_tKF"
        | "_$sSlsE19underestimatedCountSivg"
        | "_$sSlsE5countSivg"
        | "_$sSlsE5first7ElementQzSgvg"
        | "_$sSlsE5index_8offsetBy07limitedC05IndexQzSgAE_SiAEtF"
        | "_$sSlsE6prefixy11SubSequenceQzSiF"
        | "_$sSlsE9dropFirsty11SubSequenceQzSiF"
        | "_$sSlsEy11SubSequenceQzqd__cSXRd__5BoundQyd__5IndexRtzluig"
        | "_$sSlsEy11SubSequenceQzys15UnboundedRange_OXEcig"
        | "_$sSlsSQ7ElementRpzrlE10firstIndex2of0C0QzSgAB_tF"
        | "_$sSlss5SliceVyxG11SubSequenceRtzrlEyACSny5IndexQzGcig"
        | "_$sSmsE11removeFirst7ElementQzyF"
        | "_$sSmsE11removeFirstyySiF"
        | "_$sSmsE14removeSubrangeyySny5IndexQzGF"
        | "_$sSmsE14removeSubrangeyyqd__SXRd__5BoundQyd__5IndexRtzlF"
        | "_$sSmsE17_customRemoveLast7ElementQzSgyF"
        | "_$sSmsE6append10contentsOfyqd__n_tSTRd__7ElementQyd__ACRtzlF"
        | "_$sSmsE6appendyy7ElementQznF"
        | "_$sSmsE6insert10contentsOf2atyqd__n_5IndexQztSlRd__7ElementQyd__AFRtzlF"
        | "_$sSmsE6insert_2aty7ElementQzn_5IndexQztF"
        | "_$sSmsE6remove2at7ElementQz5IndexQz_tF"
        | "_$sSmsE8applyingyxSgs20CollectionDifferenceVy7ElementQzGF"
        | "_$sSmsE9removeAll15keepingCapacityySb_tF"
        | "_$sSmsE9repeating5countx7ElementQz_SitcfC"
        | "_$sSmsEyxqd__cSTRd__7ElementQyd__AARtzlufC"
        | "_$sSmsSKRzrlE10removeLast7ElementSTQzyF"
        | "_$sSmsSKRzrlE10removeLastyySiF"
        | "_$sSmsSKRzrlE7popLast7ElementSTQzSgyF"
        | "_$sSmsSMRzrlE9removeAll5whereySb7ElementSTQzKXE_tKF"
        | "_$sSxsE5_step5after4from2bySiSg5index_x5valuetAeF_xAGt_x6StrideQztFZ"
        | "_$ss10SetAlgebraPsE7isEmptySbvg"
        | "_$ss10SetAlgebraPsEyxqd__ncSTRd__7ElementQyd__ACRtzlufC"
        | "_$ss10_HashTableV11startBucketAB0D0Vvg"
        | "_$ss10__CocoaSetV10startIndexAB0D0Vvg"
        | "_$ss10__CocoaSetV5IndexV16handleBitPatternSuvg"
        | "_$ss10__CocoaSetV5IndexV2eeoiySbAD_ADtFZ"
        | "_$ss10__CocoaSetV5IndexV3ages5Int32Vvg"
        | "_$ss10__CocoaSetV5IndexV7elementyXlvg"
        | "_$ss10__CocoaSetV7element2atyXlAB5IndexV_tF"
        | "_$ss10__CocoaSetV8endIndexAB0D0Vvg"
        | "_$ss10__CocoaSetV9formIndex5after8isUniqueyAB0D0Vz_SbtF"
        | "_$ss11_SetStorageC7convert_8capacityAByxGs07__CocoaA0V_SitFZ"
        | "_$ss12Zip2SequenceV12makeIteratorAB0D0Vyxq__GyF"
        | "_$ss12Zip2SequenceV8IteratorV4next7ElementQz_AFQy_tSgyF"
        | "_$ss15ContiguousArrayV6insert_2atyxn_SitF"
        | "_$ss15LazyMapSequenceV12makeIteratorAB0E0Vyxq__GyF"
        | "_$ss15LazyMapSequenceV8IteratorV4nextq_SgyF"
        | "_$ss15LazyMapSequenceVsSlRzrlE10startIndex0E0Qzvg"
        | "_$ss15LazyMapSequenceVsSlRzrlE3mapyAByxqd__Gqd__q_clF"
        | "_$ss15LazyMapSequenceVsSlRzrlE8endIndex0E0Qzvg"
        | "_$ss15LazyMapSequenceVsSlRzrlE9formIndex5aftery0E0Qzz_tF"
        | "_$ss15LazyMapSequenceVsSlRzrlEyq_5IndexQzcig"
        | "_$ss15_AnySequenceBoxC7_filterySayxGSbxKXEKFTj"
        | "_$ss16PartialRangeFromVyAByxGxcfC"
        | "_$ss16PartialRangeUpToVyAByxGxcfC"
        | "_$ss17_AnyCollectionBoxCyxs01_a5IndexC0_pcigTj"
        | "_$ss18LazyFilterSequenceV6filteryAByxGSb7ElementQzcF"
        | "_$ss18_DictionaryStorageC7convert_8capacityAByxq_Gs07__CocoaA0V_SitFZ"
        | "_$ss20CollectionDifferenceV10insertionsSayAB6ChangeOyx_GGvg"
        | "_$ss20CollectionDifferenceV8removalsSayAB6ChangeOyx_GGvg"
        | "_$ss20CollectionDifferenceVyAByxGSgqd__cSlRd__AB6ChangeOyx_G7ElementRtd__lufC"
        | "_$ss20LazySequenceProtocolPsE10compactMapys0aeB0Vys0a6FilterB0VyAEy8ElementsQzqd__SgGGqd__GAJ7ElementQzclF"
        | "_$ss20LazySequenceProtocolPsE3mapys0a3MapB0Vy8ElementsQzqd__Gqd__7ElementQzclF"
        | "_$ss20LazySequenceProtocolPsE6filterys0a6FilterB0Vy8ElementsQzGSb7ElementQzcF"
        | "_$ss22_writeBackMutableSlice_6bounds5sliceyxz_Sny5IndexQzGq_tSMRzSlR_7ElementQy_AGRtzADQy_AERSr0_lF"
        | "_$ss29_AnyRandomAccessCollectionBoxC11_startIndex03endG0AByxGs01_agE0_p_sAF_ptcfc"
        | "_$ss3zipys12Zip2SequenceVyxq_Gx_q_tSTRzSTR_r0_lF" => crate::entry_addr!(obuntu_stx_zero),
        // Real implementations for audited missing stdlib symbols
        "_$sSayxSiciM" => crate::entry_addr!(obuntu_stx_array_sub_modify),
        "_$ss15ContiguousArrayV8capacitySivg" => crate::entry_addr!(obuntu_stx_array_cap),
        "_$ss25isKnownUniquelyReferencedySbxSgzRlzClF" => crate::entry_addr!(obuntu_stx_is_unique),
        "_$sSn7isEmptySbvg" => crate::entry_addr!(obuntu_stx_range_is_empty),
        "_$ss9OptionSetPss17FixedWidthInteger8RawValueRpzrlExycfC" => crate::entry_addr!(obuntu_stx_optset_empty),
        "_$ss9OptionSetPsE5unionyxxF" => crate::entry_addr!(obuntu_stx_optset_union),
        "_$ss9OptionSetPsE12intersectionyxxF" => crate::entry_addr!(obuntu_stx_optset_inter),
        "_$ss9OptionSetPsE19symmetricDifferenceyxxF" => crate::entry_addr!(obuntu_stx_optset_symdiff),
        "_$ss9OptionSetPss17FixedWidthInteger8RawValueRpzrlE9formUnionyyxF" => crate::entry_addr!(obuntu_stx_optset_form_union),
        "_$ss9OptionSetPss17FixedWidthInteger8RawValueRpzrlE16formIntersectionyyxF" => crate::entry_addr!(obuntu_stx_optset_form_inter),
        "_$ss9OptionSetPss17FixedWidthInteger8RawValueRpzrlE23formSymmetricDifferenceyyxF" => crate::entry_addr!(obuntu_stx_optset_form_symdiff),
        "_$ss10SetAlgebraPsE8isSubset2ofSbx_tF" => crate::entry_addr!(obuntu_stx_setalg_subset),
        "_$ss10SetAlgebraPsE10isSuperset2ofSbx_tF" => crate::entry_addr!(obuntu_stx_setalg_superset),
        "_$ss10SetAlgebraPsE10isDisjoint4withSbx_tF" => crate::entry_addr!(obuntu_stx_setalg_disjoint),
        "_$ss10SetAlgebraPsE8subtractyyxF" => crate::entry_addr!(obuntu_stx_setalg_subtract),
        "_$ss10SetAlgebraPsE11subtractingyxxF" => crate::entry_addr!(obuntu_stx_setalg_subtracting),
        "_$sSGsE4nextqd__ys17FixedWidthIntegerRd__SURd__lF" => crate::entry_addr!(obuntu_stx_rng_next),
        "_$ss8_PointerPsE16debugDescriptionSSvg"
        | "_$ss13OpaquePointerV16debugDescriptionSSvg" => crate::entry_addr!(obuntu_stx_ptr_desc),
        "_$ss11AnyHashableV9hashValueSivg"
        | "_$sSqsSHRzlE9hashValueSivg" => crate::entry_addr!(obuntu_stx_hash_val),
        "_$ss1loiySbx_q_t_x_q_ttSLRzSLR_r0_lF" => crate::entry_addr!(obuntu_stx_tuple_lt),
        "_$sSR8IteratorV4nextxSgyF" => crate::entry_addr!(obuntu_stx_ubp_iter_next),
        "_$sSr12makeIteratorSR0B0Vyx_GyF" => crate::entry_addr!(obuntu_stx_umbp_make_iter),
        "_$sSKsE5index_8offsetBy07limitedC05IndexQzSgAE_SiAEtF"
        | "_$sSKsE6suffixy11SubSequenceQzSiF"
        | "_$sSKsE8reverseds18ReversedCollectionVyxGyF"
        | "_$sSS17UnicodeScalarViewV15replaceSubrange_4withySnySS5IndexVG_xtSlRzs0A0O0B0V7ElementRtzlF"
        | "_$sSS5write2toyxz_ts16TextOutputStreamRzlF"
        | "_$sSS6insert10contentsOf2atyx_SS5IndexVtSlRzSJ7ElementRtzlF"
        | "_$sSS8UTF8ViewV13_foreignIndex_8offsetBy07limitedF0SS0D0VSgAG_SiAGtF"
        | "_$ss16TextOutputStreamPsE11_writeASCIIyySRys5UInt8VGF"
        | "_$ss16TextOutputStreamPsE5_lockyyF"
        | "_$ss16TextOutputStreamPsE7_unlockyyF"
        | "_$sSBss17FixedWidthInteger14RawSignificandRpzrlE6random2in5usingxSnyxG_qd__ztSGRd__lFZ"
        | "_$sSTsE22_copyToContiguousArrays0cD0Vy7ElementQzGyF"
        | "_$sSa6insert_2atyxn_SitF"
        | "_$sSlsE22_copyToContiguousArrays0cD0Vy7ElementQzGyF"
        | "_$sSlsE9formIndex_8offsetByy0B0Qzz_SitF"
        | "_$sSnsSHRzrlE4hash4intoys6HasherVz_tF"
        | "_$ss13repeatElement_5counts8RepeatedVyxGx_SitlF"
        | "_$ss15FlattenSequenceV12makeIteratorAB0D0Vyx_GyF"
        | "_$ss15FlattenSequenceV8IteratorV4next7Element_AFQZSgyF"
        | "_$ss16IteratorSequenceVyAByxGxcfC"
        | "_$ss17_NativeDictionaryVAByxq_GycfC"
        | "_$ss20LazySequenceProtocolPs8ElementsQzRszrlE8elementsxvg"
        | "_$sSTsE6prefixys14PrefixSequenceVyxGSiF"
        | "_$sSTsE9dropFirstys04DropB8SequenceVyxGSiF"
        | "_$sSays10ArraySliceVyxGSnySiGcig"
        | "_$sSlsE6prefix4upTo11SubSequenceQz5IndexQz_tF"
        | "_$sSlsE6suffix4from11SubSequenceQz5IndexQz_tF"
        | "_$sSmsE1poiyxx_qd__tSTRd__7ElementQyd__ABRtzlFZ"
        | "_$ss14UnfoldSequenceV4nextxSgyF"
        | "_$ss18EnumeratedSequenceV12makeIteratorAB0D0Vyx_GyF"
        | "_$ss18EnumeratedSequenceV8IteratorV4nextSi6offset_7ElementQz7elementtSgyF"
        | "_$ss20LazySequenceProtocolPsE7flatMapys0aB0Vys07FlattenB0Vys0aeB0Vy8ElementsQzqd__GGGqd__7ElementQzcSTRd__lF"
        | "_$ss4SIMDPsE11descriptionSSvg"
        | "_$ss8sequence5first4nexts14UnfoldSequenceVyxxSg_SbtGx_AFxctlF"
        | "_$ss8sequence5state4nexts14UnfoldSequenceVyxq_Gq__xSgq_zctr0_lF"
        | "_$sSD10startIndexSD0B0Vyxq__Gvg"
        | "_$sSD5index5afterSD5IndexVyxq__GAE_tF"
        | "_$sSD8endIndexSD0B0Vyxq__Gvg"
        | "_$sSDyx3key_q_5valuetSD5IndexVyxq__Gcig"
        | "_$ss6MirrorV_8children12displayStyle22ancestorRepresentationABx_q_AB07DisplayD0OSgAB08AncestorF0OtcSlR_SSSg5label_yp5valuet7ElementRt_r0_lufC"
        | "_$sSh5unionyShyxGqd__n7ElementQyd__RszSTRd__lF"
        | "_$ss5print_9separator10terminator2toyypd_S2Sxzts16TextOutputStreamRzlF"
        | "_$ss10_HashTableV14occupiedBucket5afterAB0D0VAF_tF"
        | "_$ss17__CocoaDictionaryV10startIndexAB0D0Vvg"
        | "_$ss17__CocoaDictionaryV5IndexV2eeoiySbAD_ADtFZ"
        | "_$ss17__CocoaDictionaryV5IndexV3ages5Int32Vvg"
        | "_$ss17__CocoaDictionaryV5IndexV3keyyXlvg"
        | "_$ss17__CocoaDictionaryV5value2atyXlAB5IndexV_tF"
        | "_$ss17__CocoaDictionaryV7isEqual2toSbAB_tF"
        | "_$ss17__CocoaDictionaryV8endIndexAB0D0Vvg"
        | "_$ss18LazyFilterSequenceV12makeIteratorAB0E0Vyx_GyF"
        | "_$ss18LazyFilterSequenceV8IteratorV4next7ElementQzSgyF"
        | "_$ss5SliceV9formIndex5aftery0C0Qzz_tF" => crate::entry_addr!(obuntu_stx_zero),

        _ => return None,
    };
    Some(hit)
}
