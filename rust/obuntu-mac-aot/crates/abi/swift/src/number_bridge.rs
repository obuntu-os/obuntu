//! Swift-to-Objective-C bridging for numeric types, `NSNumber` literal initializers,
//! CoreGraphics/QuartzCore geometry `NSValue` bridging, and `Optional._bridgeToObjectiveC()`.

use crate::bridge_values::bridge_value_at;
use crate::metadata::{is_valid_user_ptr, optional_is_none};
use crate::swiftcc::SwiftFrame;
use obuntu_abi_foundation::values::{nsnumber_bool, nsnumber_double, nsnumber_int, nsnumber_to_val, NumberVal};
use obuntu_abi_objc::runtime::{objc_getClass, objc_msgSend, objc_retain};
use obuntu_abi_objc::selector::intern_sel;
use std::collections::HashMap;
use std::ffi::{c_char, c_void};

fn number_as_i64(obj: *const c_void) -> Option<i64> {
    nsnumber_to_val(obj).map(|n| match n {
        NumberVal::Int(v) => v,
        NumberVal::UInt(v) => v as i64,
        NumberVal::Double(v) => v as i64,
        NumberVal::Bool(v) => i64::from(v),
    })
}

fn number_as_u64(obj: *const c_void) -> Option<u64> {
    nsnumber_to_val(obj).map(|n| match n {
        NumberVal::Int(v) => v as u64,
        NumberVal::UInt(v) => v,
        NumberVal::Double(v) => v as u64,
        NumberVal::Bool(v) => u64::from(v),
    })
}

fn number_as_f64(obj: *const c_void) -> Option<f64> {
    nsnumber_to_val(obj).map(|n| match n {
        NumberVal::Int(v) => v as f64,
        NumberVal::UInt(v) => v as f64,
        NumberVal::Double(v) => v,
        NumberVal::Bool(v) => if v { 1.0 } else { 0.0 },
    })
}

fn number_as_bool(obj: *const c_void) -> Option<bool> {
    nsnumber_to_val(obj).map(|n| match n {
        NumberVal::Int(v) => v != 0,
        NumberVal::UInt(v) => v != 0,
        NumberVal::Double(v) => v != 0.0,
        NumberVal::Bool(v) => v,
    })
}

fn nsnumber_uint(v: u64) -> *mut c_void {
    let cls = objc_getClass(c"NSNumber".as_ptr()) as *mut c_void;
    objc_msgSend(cls, intern_sel("numberWithUnsignedLongLong:"), v as usize, 0, 0, 0)
}

fn nsvalue_bytes(bytes: *const u8, encoding: *const c_char) -> *mut c_void {
    let cls = objc_getClass(c"NSValue".as_ptr()) as *mut c_void;
    objc_retain(objc_msgSend(
        cls,
        intern_sel("valueWithBytes:objCType:"),
        bytes as usize,
        encoding as usize,
        0,
        0,
    ))
}

// --- NSNumber literal initializers & numeric `_bridgeToObjectiveC()` ---

extern "C" fn body_num_int_to_objc(f: &mut SwiftFrame) {
    f.ret1(nsnumber_int(f.arg(0) as i64) as u64);
}

extern "C" fn body_num_i32_to_objc(f: &mut SwiftFrame) {
    f.ret1(nsnumber_int(f.arg(0) as i32 as i64) as u64);
}

extern "C" fn body_num_i16_to_objc(f: &mut SwiftFrame) {
    f.ret1(nsnumber_int(f.arg(0) as i16 as i64) as u64);
}

extern "C" fn body_num_i8_to_objc(f: &mut SwiftFrame) {
    f.ret1(nsnumber_int(f.arg(0) as i8 as i64) as u64);
}

extern "C" fn body_num_uint_to_objc(f: &mut SwiftFrame) {
    f.ret1(nsnumber_uint(f.arg(0)) as u64);
}

extern "C" fn body_num_u32_to_objc(f: &mut SwiftFrame) {
    f.ret1(nsnumber_uint(f.arg(0) as u32 as u64) as u64);
}

extern "C" fn body_num_u16_to_objc(f: &mut SwiftFrame) {
    f.ret1(nsnumber_uint(f.arg(0) as u16 as u64) as u64);
}

extern "C" fn body_num_u8_to_objc(f: &mut SwiftFrame) {
    f.ret1(nsnumber_uint(f.arg(0) as u8 as u64) as u64);
}

extern "C" fn body_num_bool_to_objc(f: &mut SwiftFrame) {
    f.ret1(nsnumber_bool((f.arg(0) & 1) != 0) as u64);
}

extern "C" fn body_num_double_to_objc(f: &mut SwiftFrame) {
    f.ret1(nsnumber_double(f.f64_arg(0)) as u64);
}

extern "C" fn body_num_float_to_objc(f: &mut SwiftFrame) {
    let v = f32::from_bits(f.xmm[0] as u32);
    f.ret1(nsnumber_double(v as f64) as u64);
}

// --- `init(truncating: NSNumber)` ---

extern "C" fn body_truncating_f64(f: &mut SwiftFrame) {
    let v = number_as_f64(f.arg(0) as *const c_void).unwrap_or(0.0);
    f.ret_f64(&[v]);
}

extern "C" fn body_truncating_f32(f: &mut SwiftFrame) {
    let v = number_as_f64(f.arg(0) as *const c_void).unwrap_or(0.0) as f32;
    f.fret[0] = v.to_bits() as u64;
}

extern "C" fn body_truncating_i64(f: &mut SwiftFrame) {
    let v = number_as_i64(f.arg(0) as *const c_void).unwrap_or(0);
    f.ret1(v as u64);
}

extern "C" fn body_truncating_u64(f: &mut SwiftFrame) {
    let v = number_as_u64(f.arg(0) as *const c_void).unwrap_or(0);
    f.ret1(v);
}

extern "C" fn body_truncating_u32(f: &mut SwiftFrame) {
    let v = number_as_u64(f.arg(0) as *const c_void).unwrap_or(0) as u32;
    f.ret1(v as u64);
}

extern "C" fn body_truncating_i32(f: &mut SwiftFrame) {
    let v = number_as_i64(f.arg(0) as *const c_void).unwrap_or(0) as i32;
    f.ret1(v as u32 as u64);
}

extern "C" fn body_truncating_bool(f: &mut SwiftFrame) {
    let v = number_as_bool(f.arg(0) as *const c_void).unwrap_or(false);
    f.ret1(u64::from(v));
}

// --- `_forceBridgeFromObjectiveC` / `_conditionallyBridgeFromObjectiveC` / `_unconditionallyBridgeFromObjectiveC` ---

fn write_opt_u64(dst: usize, val: Option<u64>) -> bool {
    if !is_valid_user_ptr(dst, 1) {
        return false;
    }
    unsafe {
        if let Some(v) = val {
            (dst as *mut u64).write_unaligned(v);
            *((dst + 8) as *mut u8) = 0;
            true
        } else {
            *((dst + 8) as *mut u8) = 1;
            false
        }
    }
}

extern "C" fn body_int_bridge_from_objc(f: &mut SwiftFrame) {
    let ok = write_opt_u64(f.arg(1) as usize, number_as_i64(f.arg(0) as *const c_void).map(|v| v as u64));
    f.ret1(u64::from(ok));
}

extern "C" fn body_f64_bridge_from_objc(f: &mut SwiftFrame) {
    let ok = write_opt_u64(f.arg(1) as usize, number_as_f64(f.arg(0) as *const c_void).map(f64::to_bits));
    f.ret1(u64::from(ok));
}

extern "C" fn body_bool_bridge_from_objc(f: &mut SwiftFrame) {
    let dst = f.arg(1) as usize;
    if !is_valid_user_ptr(dst, 1) {
        f.ret1(0);
        return;
    }
    let val = number_as_bool(f.arg(0) as *const c_void);
    unsafe {
        *(dst as *mut u8) = match val {
            Some(true) => 1,
            Some(false) => 0,
            None => 2,
        };
    }
    f.ret1(u64::from(val.is_some()));
}

// --- Geometry `NSValue` bridging ---

extern "C" fn body_cgpoint_to_objc(f: &mut SwiftFrame) {
    let pt = [f.f64_arg(0), f.f64_arg(1)];
    f.ret1(nsvalue_bytes(pt.as_ptr() as *const u8, c"{CGPoint=dd}".as_ptr()) as u64);
}

extern "C" fn body_cgsize_to_objc(f: &mut SwiftFrame) {
    let sz = [f.f64_arg(0), f.f64_arg(1)];
    f.ret1(nsvalue_bytes(sz.as_ptr() as *const u8, c"{CGSize=dd}".as_ptr()) as u64);
}

extern "C" fn body_cgrect_to_objc(f: &mut SwiftFrame) {
    let r = [f.f64_arg(0), f.f64_arg(1), f.f64_arg(2), f.f64_arg(3)];
    f.ret1(nsvalue_bytes(r.as_ptr() as *const u8, c"{CGRect={CGPoint=dd}{CGSize=dd}}".as_ptr()) as u64);
}

extern "C" fn body_cgaffine_to_objc(f: &mut SwiftFrame) {
    let src = if is_valid_user_ptr(f.self_ as usize, 8) { f.self_ as *const u8 } else { f.arg(0) as *const u8 };
    let mut buf = [0.0f64; 6];
    if is_valid_user_ptr(src as usize, 8) {
        unsafe { std::ptr::copy_nonoverlapping(src, buf.as_mut_ptr() as *mut u8, 48) };
    }
    f.ret1(nsvalue_bytes(buf.as_ptr() as *const u8, c"{CGAffineTransform=dddddd}".as_ptr()) as u64);
}

extern "C" fn body_catransform3d_to_objc(f: &mut SwiftFrame) {
    let src = if is_valid_user_ptr(f.self_ as usize, 8) { f.self_ as *const u8 } else { f.arg(0) as *const u8 };
    let mut buf = [0.0f64; 16];
    if is_valid_user_ptr(src as usize, 8) {
        unsafe { std::ptr::copy_nonoverlapping(src, buf.as_mut_ptr() as *mut u8, 128) };
    }
    f.ret1(nsvalue_bytes(buf.as_ptr() as *const u8, c"{CATransform3D=dddddddddddddddd}".as_ptr()) as u64);
}

// --- `Optional._bridgeToObjectiveC() -> AnyObject` ---

extern "C" fn body_optional_to_objc(f: &mut SwiftFrame) {
    let val_ptr = f.self_ as *const c_void;
    let elem_meta = f.arg(0) as *const c_void;
    let obj = if !is_valid_user_ptr(val_ptr as usize, 1)
        || !is_valid_user_ptr(elem_meta as usize, 8)
        || optional_is_none(val_ptr, elem_meta)
    {
        let cls = objc_getClass(c"NSNull".as_ptr()) as *mut c_void;
        objc_retain(objc_msgSend(cls, intern_sel("null"), 0, 0, 0, 0))
    } else {
        bridge_value_at(val_ptr, elem_meta)
    };
    f.ret1(obj as u64);
}

crate::swift_entry!(obuntu_aot_num_int_to_objc, body_num_int_to_objc);
crate::swift_entry!(obuntu_aot_num_i32_to_objc, body_num_i32_to_objc);
crate::swift_entry!(obuntu_aot_num_i16_to_objc, body_num_i16_to_objc);
crate::swift_entry!(obuntu_aot_num_i8_to_objc, body_num_i8_to_objc);
crate::swift_entry!(obuntu_aot_num_uint_to_objc, body_num_uint_to_objc);
crate::swift_entry!(obuntu_aot_num_u32_to_objc, body_num_u32_to_objc);
crate::swift_entry!(obuntu_aot_num_u16_to_objc, body_num_u16_to_objc);
crate::swift_entry!(obuntu_aot_num_u8_to_objc, body_num_u8_to_objc);
crate::swift_entry!(obuntu_aot_num_bool_to_objc, body_num_bool_to_objc);
crate::swift_entry!(obuntu_aot_num_double_to_objc, body_num_double_to_objc);
crate::swift_entry!(obuntu_aot_num_float_to_objc, body_num_float_to_objc);
crate::swift_entry!(obuntu_aot_truncating_f64, body_truncating_f64);
crate::swift_entry!(obuntu_aot_truncating_f32, body_truncating_f32);
crate::swift_entry!(obuntu_aot_truncating_i64, body_truncating_i64);
crate::swift_entry!(obuntu_aot_truncating_u64, body_truncating_u64);
crate::swift_entry!(obuntu_aot_truncating_u32, body_truncating_u32);
crate::swift_entry!(obuntu_aot_truncating_i32, body_truncating_i32);
crate::swift_entry!(obuntu_aot_truncating_bool, body_truncating_bool);
crate::swift_entry!(obuntu_aot_int_bridge_from_objc, body_int_bridge_from_objc);
crate::swift_entry!(obuntu_aot_f64_bridge_from_objc, body_f64_bridge_from_objc);
crate::swift_entry!(obuntu_aot_bool_bridge_from_objc, body_bool_bridge_from_objc);
crate::swift_entry!(obuntu_aot_cgpoint_to_objc, body_cgpoint_to_objc);
crate::swift_entry!(obuntu_aot_cgsize_to_objc, body_cgsize_to_objc);
crate::swift_entry!(obuntu_aot_cgrect_to_objc, body_cgrect_to_objc);
crate::swift_entry!(obuntu_aot_cgaffine_to_objc, body_cgaffine_to_objc);
crate::swift_entry!(obuntu_aot_catransform3d_to_objc, body_catransform3d_to_objc);
crate::swift_entry!(obuntu_aot_optional_to_objc, body_optional_to_objc);

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    #[cfg(target_arch = "x86_64")]
    {
        use crate::swift_entry_addr as addr;
        let entries: &[(&'static str, usize)] = &[
            // NSNumber literal initializers
            ("_$sSo8NSNumberC10FoundationE14integerLiteralABSi_tcfC", addr!(obuntu_aot_num_int_to_objc)),
            ("_$sSo8NSNumberC10FoundationE12floatLiteralABSd_tcfC", addr!(obuntu_aot_num_double_to_objc)),
            ("_$sSo8NSNumberC10FoundationE14booleanLiteralABSb_tcfC", addr!(obuntu_aot_num_bool_to_objc)),
            // Numeric `_bridgeToObjectiveC()`
            ("_$sSi10FoundationE19_bridgeToObjectiveCSo8NSNumberCyF", addr!(obuntu_aot_num_int_to_objc)),
            ("_$ss5Int64V10FoundationE19_bridgeToObjectiveCSo8NSNumberCyF", addr!(obuntu_aot_num_int_to_objc)),
            ("_$ss5Int32V10FoundationE19_bridgeToObjectiveCSo8NSNumberCyF", addr!(obuntu_aot_num_i32_to_objc)),
            ("_$ss5Int16V10FoundationE19_bridgeToObjectiveCSo8NSNumberCyF", addr!(obuntu_aot_num_i16_to_objc)),
            ("_$ss4Int8V10FoundationE19_bridgeToObjectiveCSo8NSNumberCyF", addr!(obuntu_aot_num_i8_to_objc)),
            ("_$sSu10FoundationE19_bridgeToObjectiveCSo8NSNumberCyF", addr!(obuntu_aot_num_uint_to_objc)),
            ("_$ss6UInt64V10FoundationE19_bridgeToObjectiveCSo8NSNumberCyF", addr!(obuntu_aot_num_uint_to_objc)),
            ("_$ss6UInt32V10FoundationE19_bridgeToObjectiveCSo8NSNumberCyF", addr!(obuntu_aot_num_u32_to_objc)),
            ("_$ss6UInt16V10FoundationE19_bridgeToObjectiveCSo8NSNumberCyF", addr!(obuntu_aot_num_u16_to_objc)),
            ("_$ss5UInt8V10FoundationE19_bridgeToObjectiveCSo8NSNumberCyF", addr!(obuntu_aot_num_u8_to_objc)),
            ("_$sSb10FoundationE19_bridgeToObjectiveCSo8NSNumberCyF", addr!(obuntu_aot_num_bool_to_objc)),
            ("_$sSd10FoundationE19_bridgeToObjectiveCSo8NSNumberCyF", addr!(obuntu_aot_num_double_to_objc)),
            ("_$sSf10FoundationE19_bridgeToObjectiveCSo8NSNumberCyF", addr!(obuntu_aot_num_float_to_objc)),
            ("_$s12CoreGraphics7CGFloatV10FoundationE19_bridgeToObjectiveCSo8NSNumberCyF", addr!(obuntu_aot_num_double_to_objc)),
            // `init(truncating: NSNumber)`
            ("_$s12CoreGraphics7CGFloatV10FoundationE10truncatingACSo8NSNumberCh_tcfC", addr!(obuntu_aot_truncating_f64)),
            ("_$sSd10FoundationE10truncatingSdSo8NSNumberCh_tcfC", addr!(obuntu_aot_truncating_f64)),
            ("_$sSf10FoundationE10truncatingSfSo8NSNumberCh_tcfC", addr!(obuntu_aot_truncating_f32)),
            ("_$sSi10FoundationE10truncatingSiSo8NSNumberCh_tcfC", addr!(obuntu_aot_truncating_i64)),
            ("_$sSu10FoundationE10truncatingSuSo8NSNumberCh_tcfC", addr!(obuntu_aot_truncating_u64)),
            ("_$ss6UInt32V10FoundationE10truncatingABSo8NSNumberCh_tcfC", addr!(obuntu_aot_truncating_u32)),
            ("_$ss5Int32V10FoundationE10truncatingABSo8NSNumberCh_tcfC", addr!(obuntu_aot_truncating_i32)),
            ("_$sSb10FoundationE10truncatingSbSo8NSNumberCh_tcfC", addr!(obuntu_aot_truncating_bool)),
            // `_forceBridgeFromObjectiveC` / `_conditionallyBridgeFromObjectiveC` / `_unconditionallyBridgeFromObjectiveC`
            ("_$sSi10FoundationE26_forceBridgeFromObjectiveC_6resultySo8NSNumberC_SiSgztFZ", addr!(obuntu_aot_int_bridge_from_objc)),
            ("_$sSi10FoundationE34_conditionallyBridgeFromObjectiveC_6resultSbSo8NSNumberC_SiSgztFZ", addr!(obuntu_aot_int_bridge_from_objc)),
            ("_$sSi10FoundationE36_unconditionallyBridgeFromObjectiveCySiSo8NSNumberCSgFZ", addr!(obuntu_aot_truncating_i64)),
            ("_$sSd10FoundationE26_forceBridgeFromObjectiveC_6resultySo8NSNumberC_SdSgztFZ", addr!(obuntu_aot_f64_bridge_from_objc)),
            ("_$sSd10FoundationE34_conditionallyBridgeFromObjectiveC_6resultSbSo8NSNumberC_SdSgztFZ", addr!(obuntu_aot_f64_bridge_from_objc)),
            ("_$sSd10FoundationE36_unconditionallyBridgeFromObjectiveCySdSo8NSNumberCSgFZ", addr!(obuntu_aot_truncating_f64)),
            ("_$sSb10FoundationE26_forceBridgeFromObjectiveC_6resultySo8NSNumberC_SbSgztFZ", addr!(obuntu_aot_bool_bridge_from_objc)),
            ("_$sSb10FoundationE34_conditionallyBridgeFromObjectiveC_6resultSbSo8NSNumberC_SbSgztFZ", addr!(obuntu_aot_bool_bridge_from_objc)),
            ("_$sSb10FoundationE36_unconditionallyBridgeFromObjectiveCySbSo8NSNumberCSgFZ", addr!(obuntu_aot_truncating_bool)),
            ("_$s12CoreGraphics7CGFloatV10FoundationE26_forceBridgeFromObjectiveC_6resultySo8NSNumberC_ACSgztFZ", addr!(obuntu_aot_f64_bridge_from_objc)),
            ("_$s12CoreGraphics7CGFloatV10FoundationE34_conditionallyBridgeFromObjectiveC_6resultSbSo8NSNumberC_ACSgztFZ", addr!(obuntu_aot_f64_bridge_from_objc)),
            ("_$s12CoreGraphics7CGFloatV10FoundationE36_unconditionallyBridgeFromObjectiveCyACSo8NSNumberCSgFZ", addr!(obuntu_aot_truncating_f64)),
            // Geometry `NSValue` bridging
            ("_$sSo7CGPointV10FoundationE19_bridgeToObjectiveCSo7NSValueCyF", addr!(obuntu_aot_cgpoint_to_objc)),
            ("_$sSo6CGSizeV10FoundationE19_bridgeToObjectiveCSo7NSValueCyF", addr!(obuntu_aot_cgsize_to_objc)),
            ("_$sSo6CGRectV10FoundationE19_bridgeToObjectiveCSo7NSValueCyF", addr!(obuntu_aot_cgrect_to_objc)),
            ("_$sSo17CGAffineTransformV10FoundationE19_bridgeToObjectiveCSo7NSValueCyF", addr!(obuntu_aot_cgaffine_to_objc)),
            ("_$sSo13CATransform3DV10QuartzCoreE19_bridgeToObjectiveCSo7NSValueCyF", addr!(obuntu_aot_catransform3d_to_objc)),
            // Optional._bridgeToObjectiveC()
            ("_$sSq19_bridgeToObjectiveCyXlyF", addr!(obuntu_aot_optional_to_objc)),
        ];
        for &(sym, ptr) in entries {
            syms.insert(sym, ptr);
        }
    }
}

#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
    use super::*;

    #[test]
    fn nsnumber_literals_and_bridges_round_trip() {
        obuntu_abi_foundation::init_foundation_classes();

        // NSNumber(integerLiteral: -42)
        let mut f = SwiftFrame::default();
        f.gpr[0] = (-42i64) as u64;
        body_num_int_to_objc(&mut f);
        let n_int = f.ret[0] as *const c_void;
        assert_eq!(number_as_i64(n_int), Some(-42));

        // Int._conditionallyBridgeFromObjectiveC
        let mut opt_buf = [0u8; 16];
        let mut fb = SwiftFrame::default();
        fb.gpr[0] = n_int as u64;
        fb.gpr[1] = opt_buf.as_mut_ptr() as u64;
        body_int_bridge_from_objc(&mut fb);
        assert_eq!(fb.ret[0], 1);
        assert_eq!(opt_buf[8], 0);
        assert_eq!(i64::from_le_bytes(opt_buf[0..8].try_into().unwrap()), -42);

        // NSNumber(floatLiteral: 3.25) -> CGFloat(truncating:)
        let mut fd = SwiftFrame::default();
        fd.xmm[0] = 3.25f64.to_bits();
        body_num_double_to_objc(&mut fd);
        let n_dbl = fd.ret[0] as *const c_void;
        let mut ft = SwiftFrame::default();
        ft.gpr[0] = n_dbl as u64;
        body_truncating_f64(&mut ft);
        assert_eq!(f64::from_bits(ft.fret[0]), 3.25);

        // Optional<Int>.none -> NSNull
        let mut syms = HashMap::new();
        crate::stdlib::register_stdlib_symbols(&mut syms);
        let int_meta = crate::stdlib::stdlib_types().t_int.meta;
        let none_opt: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0];
        let mut fo = SwiftFrame::default();
        fo.self_ = none_opt.as_ptr() as u64;
        fo.gpr[0] = int_meta as u64;
        body_optional_to_objc(&mut fo);
        let ns_null_cls = objc_getClass(c"NSNull".as_ptr()) as *mut c_void;
        let null_obj = objc_msgSend(ns_null_cls, intern_sel("null"), 0, 0, 0, 0);
        assert_eq!(fo.ret[0], null_obj as u64);
    }
}
