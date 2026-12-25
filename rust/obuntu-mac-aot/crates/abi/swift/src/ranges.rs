//! `Range<Bound>`, `ClosedRange<Bound>`, `PartialRangeFrom<Bound>`, `PartialRangeUpTo<Bound>`,
//! `PartialRangeThrough<Bound>`, `RangeExpression` (`SX`), and `NSRange` <-> `String.Index`
//! conversions.

use crate::conformance;
use crate::gtype;
use crate::metadata::{self, is_valid_user_ptr, MetadataResponse};
use crate::rt::{init_take, known_protocol, rd64, type_name};
use crate::stdlib::{stdlib_types, SwiftString};
use crate::swiftcc::SwiftFrame;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::OnceLock;

fn build_two(desc: *const c_void, key: &[usize]) -> *const c_void {
    crate::tuple_meta::host_struct_metadata(desc, key, &[key[0], key[0]])
}

fn build_one(desc: *const c_void, key: &[usize]) -> *const c_void {
    crate::tuple_meta::host_struct_metadata(desc, key, &[key[0]])
}

/// The descriptors of `Range`, `ClosedRange`, `PartialRangeFrom`, `PartialRangeUpTo`,
/// and `PartialRangeThrough`.
pub fn all_descriptors() -> [u64; 5] {
    static D: OnceLock<[u64; 5]> = OnceLock::new();
    *D.get_or_init(|| {
        crate::stdlib::stdlib_types();
        let swift = gtype::module_descriptor("Swift");
        let cmp = known_protocol("SL");
        let range = gtype::struct_descriptor(swift, "Range", 1, &[(0, cmp)], 2, build_two);
        let closed = gtype::struct_descriptor(swift, "ClosedRange", 1, &[(0, cmp)], 2, build_two);
        let from = gtype::struct_descriptor(swift, "PartialRangeFrom", 1, &[(0, cmp)], 1, build_one);
        let up_to = gtype::struct_descriptor(swift, "PartialRangeUpTo", 1, &[(0, cmp)], 1, build_one);
        let through = gtype::struct_descriptor(swift, "PartialRangeThrough", 1, &[(0, cmp)], 1, build_one);
        metadata::register_host_generic_name("Sn", range as *const c_void);
        metadata::register_host_generic_name("SN", closed as *const c_void);
        metadata::register_host_generic_name("s16PartialRangeFromV", from as *const c_void);
        metadata::register_host_generic_name("s16PartialRangeUpToV", up_to as *const c_void);
        metadata::register_host_generic_name("s19PartialRangeThroughV", through as *const c_void);
        [range, closed, from, up_to, through]
    })
}

/// The descriptors of `Range` and `ClosedRange`.
pub fn descriptors() -> [u64; 2] {
    let [r, c, ..] = all_descriptors();
    [r, c]
}

/// `Range<bound>`.
pub fn range_of(bound: u64) -> u64 {
    gtype::instantiate(descriptors()[0], &[bound])
}

fn range_expression_proto() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| {
        let p = metadata::alloc_protocol_descriptor("RangeExpression", 4);
        metadata::register_known_protocol("SX", p);
        p as u64
    })
}

extern "C" fn range_accessor(_request: usize, bound: usize, comparable: usize) -> MetadataResponse {
    gtype::access(all_descriptors()[0], [bound, comparable, 0])
}
extern "C" fn closed_range_accessor(_request: usize, bound: usize, comparable: usize) -> MetadataResponse {
    gtype::access(all_descriptors()[1], [bound, comparable, 0])
}
extern "C" fn partial_from_accessor(_request: usize, bound: usize, comparable: usize) -> MetadataResponse {
    gtype::access(all_descriptors()[2], [bound, comparable, 0])
}
extern "C" fn partial_up_to_accessor(_request: usize, bound: usize, comparable: usize) -> MetadataResponse {
    gtype::access(all_descriptors()[3], [bound, comparable, 0])
}
extern "C" fn partial_through_accessor(_request: usize, bound: usize, comparable: usize) -> MetadataResponse {
    gtype::access(all_descriptors()[4], [bound, comparable, 0])
}

/// `PartialRange{From,UpTo,Through}.init(_ bound: Bound)`: moves indirect `Bound` at `arg(0)`
/// (type in `arg(1)`) into `f.indirect`.
extern "C" fn body_partial_range_init(f: &mut SwiftFrame) {
    let src = f.arg(0);
    let bound_ty = f.arg(1);
    let dst = f.indirect;
    if is_valid_user_ptr(src as usize, 1)
        && is_valid_user_ptr(dst as usize, 1)
        && is_valid_user_ptr(bound_ty as usize, 8)
    {
        init_take(bound_ty, dst, src);
    }
}

fn floor_char_boundary(s: &str, mut off: usize) -> usize {
    if off >= s.len() {
        return s.len();
    }
    while off > 0 && !s.is_char_boundary(off) {
        off -= 1;
    }
    off
}

fn next_char_end(s: &str, off: usize) -> usize {
    let start = floor_char_boundary(s, off);
    s[start..].chars().next().map_or(start, |c| start + c.len_utf8())
}

fn read_string_protocol_arg(ptr: u64, ty: u64) -> String {
    if !is_valid_user_ptr(ptr as usize, 8) {
        return String::new();
    }
    let st = stdlib_types();
    if ty == st.t_string.meta as u64 {
        let sw = SwiftString { count_and_flags: rd64(ptr), object: rd64(ptr + 8) };
        return sw.to_utf8_string();
    }
    // `Substring` is 4 words: `(lower, upper, count_and_flags, object)`
    let lo = (rd64(ptr) >> 16) as usize;
    let hi = (rd64(ptr + 8) >> 16) as usize;
    let sw = SwiftString { count_and_flags: rd64(ptr + 16), object: rd64(ptr + 24) };
    let full = sw.to_utf8_string();
    let a = floor_char_boundary(&full, lo);
    let b = floor_char_boundary(&full, hi).max(a);
    full[a..b].to_owned()
}

/// `NSRange.init<R: RangeExpression, S: StringProtocol>(_ region: R, in target: S) where R.Bound == String.Index`
extern "C" fn body_nsrange_init_in_string(f: &mut SwiftFrame) {
    let region_ptr = f.arg(0);
    let target_ptr = f.arg(1);
    let region_ty = f.arg(2);
    let target_ty = f.arg(3);
    let s = read_string_protocol_arg(target_ptr, target_ty);
    if !is_valid_user_ptr(region_ptr as usize, 8) {
        f.ret2(0, 0);
        return;
    }
    let rname = if is_valid_user_ptr(region_ty as usize, 8) {
        type_name(region_ty)
    } else {
        String::new()
    };
    let a = (rd64(region_ptr) >> 16) as usize;
    let (start_b, end_b) = if rname.contains("PartialRangeFrom") {
        (floor_char_boundary(&s, a), s.len())
    } else if rname.contains("PartialRangeUpTo") {
        (0, floor_char_boundary(&s, a))
    } else if rname.contains("PartialRangeThrough") {
        (0, next_char_end(&s, a))
    } else if rname.contains("ClosedRange") {
        let b = (rd64(region_ptr + 8) >> 16) as usize;
        let lo = floor_char_boundary(&s, a);
        let hi = next_char_end(&s, b).max(lo);
        (lo, hi)
    } else {
        // `Range<String.Index>`
        let b = (rd64(region_ptr + 8) >> 16) as usize;
        let lo = floor_char_boundary(&s, a);
        let hi = floor_char_boundary(&s, b).max(lo);
        (lo, hi)
    };
    let loc = s[..start_b].encode_utf16().count() as u64;
    let len = s[start_b..end_b].encode_utf16().count() as u64;
    f.ret2(loc, len);
}

/// `Range<String.Index>.init?(_ range: NSRange, in string: String)`
/// Args: `arg(0) = loc`, `arg(1) = len`, `arg(2) = str.count_and_flags`, `arg(3) = str.object`.
/// Returns `(lower_idx, upper_idx, is_none)` where `is_none = 0` for `.some`, `1` for `.none`.
extern "C" fn body_range_from_nsrange_in_string(f: &mut SwiftFrame) {
    let loc = f.arg(0) as usize;
    let len = f.arg(1) as usize;
    let s = SwiftString { count_and_flags: f.arg(2), object: f.arg(3) }.to_utf8_string();
    let Some(end_u16) = loc.checked_add(len) else {
        f.ret4(0, 0, 1, 0);
        return;
    };
    let mut u16_pos = 0usize;
    let mut start_byte = if loc == 0 { Some(0usize) } else { None };
    let mut end_byte = if end_u16 == 0 { Some(0usize) } else { None };
    for (byte_idx, ch) in s.char_indices() {
        u16_pos += ch.len_utf16();
        let next_byte = byte_idx + ch.len_utf8();
        if start_byte.is_none() && u16_pos == loc {
            start_byte = Some(next_byte);
        }
        if end_byte.is_none() && u16_pos == end_u16 {
            end_byte = Some(next_byte);
            break;
        }
    }
    match (start_byte, end_byte) {
        (Some(a), Some(b)) if a <= b => {
            f.ret4(((a as u64) << 16) | 1, ((b as u64) << 16) | 1, 0, 0);
        }
        _ => f.ret4(0, 0, 1, 0),
    }
}

/// `NSRange.description`: `arg(0) = location`, `arg(1) = length`.
extern "C" fn body_nsrange_description(f: &mut SwiftFrame) {
    let text = format!("{{{}, {}}}", f.arg(0) as usize, f.arg(1) as usize);
    let sw = SwiftString::from_bytes(text.as_bytes());
    f.ret2(sw.count_and_flags, sw.object);
}

crate::swift_entry!(obuntu_aot_partial_range_init, body_partial_range_init);
crate::swift_entry!(obuntu_aot_nsrange_init_in_string, body_nsrange_init_in_string);
crate::swift_entry!(obuntu_aot_range_from_nsrange_in_string, body_range_from_nsrange_in_string);
crate::swift_entry!(obuntu_aot_nsrange_description, body_nsrange_description);

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let [range, closed_range, from, up_to, through] = all_descriptors();
    let sx = range_expression_proto();
    static CONF: OnceLock<[u64; 5]> = OnceLock::new();
    let [c_range, c_closed, c_from, c_up_to, c_through] = *CONF.get_or_init(|| {
        let mk = |d| conformance::define(d, sx, None, |_| Vec::new());
        [mk(range), mk(closed_range), mk(from), mk(up_to), mk(through)]
    });
    syms.extend([
        ("_$sSXMp", sx as usize),
        ("_$sSnMn", range as usize),
        ("_$sSnMa", range_accessor as *const () as usize),
        ("_$sSnyxGSXsMc", c_range as usize),
        ("_$sSNMn", closed_range as usize),
        ("_$sSNMa", closed_range_accessor as *const () as usize),
        ("_$sSNyxGSXsMc", c_closed as usize),
        ("_$ss16PartialRangeFromVMn", from as usize),
        ("_$ss16PartialRangeFromVMa", partial_from_accessor as *const () as usize),
        ("_$ss16PartialRangeFromVyxGSXsMc", c_from as usize),
        ("_$ss16PartialRangeUpToVMn", up_to as usize),
        ("_$ss16PartialRangeUpToVMa", partial_up_to_accessor as *const () as usize),
        ("_$ss16PartialRangeUpToVyxGSXsMc", c_up_to as usize),
        ("_$ss19PartialRangeThroughVMn", through as usize),
        ("_$ss19PartialRangeThroughVMa", partial_through_accessor as *const () as usize),
        ("_$ss19PartialRangeThroughVyxGSXsMc", c_through as usize),
    ]);
    #[cfg(target_arch = "x86_64")]
    {
        use crate::swift_entry_addr as addr;
        syms.extend([
            ("_$ss16PartialRangeFromVyAByxGxcfC", addr!(obuntu_aot_partial_range_init)),
            ("_$ss16PartialRangeUpToVyAByxGxcfC", addr!(obuntu_aot_partial_range_init)),
            ("_$ss19PartialRangeThroughVyAByxGxcfC", addr!(obuntu_aot_partial_range_init)),
            (
                "_$sSo8_NSRangeV10FoundationE_2inABx_q_tcSXRzSyR_SS5IndexV5BoundRtzr0_lufC",
                addr!(obuntu_aot_nsrange_init_in_string),
            ),
            (
                "_$sSn10FoundationSS5IndexVRszrlE_2inSnyACGSgSo8_NSRangeV_SShtcfC",
                addr!(obuntu_aot_range_from_nsrange_in_string),
            ),
            ("_$sSo8_NSRangeV10FoundationE11descriptionSSvg", addr!(obuntu_aot_nsrange_description)),
        ]);
    }
}

#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
    use super::*;

    #[test]
    fn partial_ranges_and_nsrange_string_conversions_work() {
        let mut syms = HashMap::new();
        crate::register_symbols(&mut syms);

        let idx_ty = crate::rt::known_type("SS5IndexV");
        let [_, _, from_desc, up_to_desc, _] = all_descriptors();
        let from_ty = gtype::instantiate(from_desc, &[idx_ty]);
        let up_to_ty = gtype::instantiate(up_to_desc, &[idx_ty]);
        assert_ne!(from_ty, 0);
        assert_ne!(up_to_ty, 0);

        // Multi-byte UTF-8 string: "hi😀!" -> "hi" = 2 UTF-16, "😀" = 4 UTF-8 / 2 UTF-16, "!" = 1 UTF-16
        let s = SwiftString::from_bytes("hi😀!".as_bytes());
        let str_ty = stdlib_types().t_string.meta as u64;

        // PartialRangeFrom(byte 2 = start of "😀") -> NSRange { location: 2, length: 3 }
        let start_idx: u64 = (2u64 << 16) | 1;
        let mut f = SwiftFrame::default();
        f.gpr[0] = &start_idx as *const u64 as u64;
        f.gpr[1] = &s as *const SwiftString as u64;
        f.gpr[2] = from_ty;
        f.gpr[3] = str_ty;
        body_nsrange_init_in_string(&mut f);
        assert_eq!((f.ret[0], f.ret[1]), (2, 3));

        // Round-trip Range(NSRange(2, 3), in: "hi😀!") -> byte offsets [2, 7)
        let mut fr = SwiftFrame::default();
        fr.gpr[0] = 2;
        fr.gpr[1] = 3;
        fr.gpr[2] = s.count_and_flags;
        fr.gpr[3] = s.object;
        body_range_from_nsrange_in_string(&mut fr);
        assert_eq!(fr.ret[2], 0, "valid NSRange should produce .some");
        assert_eq!(fr.ret[0] >> 16, 2);
        assert_eq!(fr.ret[1] >> 16, 7);
    }
}
