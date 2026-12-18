//! Extended Swift `Foundation` and ObjC-Bridge (`_$sSo*`) overlay
//! implementations covering all remaining Foundation value types, error codes,
//! `AttributedString`, `DateComponents`, `DateInterval`, `URLResourceValues`,
//! `Data._Representation`, `IndexSet`, `IndexPath`, `Measurement`, format/parse
//! styles, `CMTime`, `CoreGraphics` Swift extensions, `NSEvent.SpecialKey`,
//! `NSScanner`, `NSDictionary` literal, and async ObjC/AVFoundation/Metal overlays.

#![allow(non_snake_case, dead_code)]

use super::abi::{self, rd64, wr32, wr64};
use super::{arena, heap, stdlib, swiftui_ext};
use crate::frameworks::corefoundation::cf::bridge;
use crate::frameworks::coregraphics;
use crate::frameworks::objc;
use std::collections::{BTreeSet, HashMap};
use std::sync::{Mutex, OnceLock};

fn make_async_tu(fn_addr: u64) -> u64 {
    let p = arena::alloc(16, 8);
    arena::set_rel(p, fn_addr);
    wr32(p + 4, 64);
    p
}

fn resume_async(f: &mut abi::Frame, ret0: u64, ret1: u64, err: u64) {
    let ctx = f.async_ctx;
    if ctx == 0 {
        return;
    }
    let resume = rd64(ctx + 8);
    if resume != 0 {
        let mut call = abi::SwiftCall {
            func: resume,
            self_: err,
            async_ctx: ctx,
            error: err,
            ..Default::default()
        };
        call.gpr[0] = ret0;
        call.gpr[1] = ret1;
        abi::invoke(&mut call);
    }
}

// ---------------------------------------------------------------- Error Codes (CocoaError / URLError / POSIXError / MachError / Bridged NSError)

extern "C" fn body_const_i64<const V: i64>(f: &mut abi::Frame) {
    f.ret1(V as u64);
}
crate::swift_entry!(obuntu_fex_cocoa_user_cancelled, body_const_i64::<3072>);
crate::swift_entry!(obuntu_fex_cocoa_file_no_such, body_const_i64::<4>);
crate::swift_entry!(obuntu_fex_cocoa_file_read_no_such, body_const_i64::<260>);
crate::swift_entry!(obuntu_fex_cocoa_file_read_invalid_name, body_const_i64::<258>);
crate::swift_entry!(obuntu_fex_cocoa_file_write_exists, body_const_i64::<516>);
crate::swift_entry!(obuntu_fex_cocoa_file_read_corrupt, body_const_i64::<259>);
crate::swift_entry!(obuntu_fex_cocoa_coder_invalid_value, body_const_i64::<4866>);
crate::swift_entry!(obuntu_fex_cocoa_handoff_failed, body_const_i64::<4608>);

crate::swift_entry!(obuntu_fex_url_cancelled, body_const_i64::<-999>);
crate::swift_entry!(obuntu_fex_url_bad_url, body_const_i64::<-1000>);
crate::swift_entry!(obuntu_fex_url_timed_out, body_const_i64::<-1001>);
crate::swift_entry!(obuntu_fex_url_unsupported, body_const_i64::<-1002>);
crate::swift_entry!(obuntu_fex_url_cannot_find_host, body_const_i64::<-1003>);
crate::swift_entry!(obuntu_fex_url_cannot_connect, body_const_i64::<-1004>);
crate::swift_entry!(obuntu_fex_url_conn_lost, body_const_i64::<-1005>);
crate::swift_entry!(obuntu_fex_url_dns_failed, body_const_i64::<-1006>);
crate::swift_entry!(obuntu_fex_url_res_unavail, body_const_i64::<-1008>);
crate::swift_entry!(obuntu_fex_url_not_connected, body_const_i64::<-1009>);
crate::swift_entry!(obuntu_fex_url_bad_resp, body_const_i64::<-1011>);
crate::swift_entry!(obuntu_fex_url_roaming_off, body_const_i64::<-1018>);
crate::swift_entry!(obuntu_fex_url_call_active, body_const_i64::<-1019>);
crate::swift_entry!(obuntu_fex_url_data_not_allowed, body_const_i64::<-1020>);
crate::swift_entry!(obuntu_fex_url_file_missing, body_const_i64::<-1100>);
crate::swift_entry!(obuntu_fex_url_cannot_create_file, body_const_i64::<-3000>);

extern "C" fn body_fex_identity_self(f: &mut abi::Frame) {
    let v = if f.self_ >= 0x1000 { rd64(f.self_) } else { f.self_ };
    f.ret1(v);
}
crate::swift_entry!(obuntu_fex_identity_self, body_fex_identity_self);

extern "C" fn body_fex_identity_arg0(f: &mut abi::Frame) {
    f.ret1(f.arg(0));
}
crate::swift_entry!(obuntu_fex_identity_arg0, body_fex_identity_arg0);

extern "C" fn body_fex_cocoa_make_err(f: &mut abi::Frame) {
    let code = f.arg(0);
    let cls = objc::class_by_name("NSError");
    let err = if cls != 0 {
        let dom = bridge::str_new("NSCocoaErrorDomain", false) as u64;
        let e = unsafe { objc::msg_send(cls, "errorWithDomain:code:userInfo:", &[dom, code, 0]) };
        super::interop::objc_release(dom);
        e
    } else {
        0
    };
    f.ret1(err);
}
crate::swift_entry!(obuntu_fex_cocoa_make_err, body_fex_cocoa_make_err);

extern "C" fn body_fex_nserror_code(f: &mut abi::Frame) {
    let obj = if f.self_ >= 0x1000 { rd64(f.self_) } else { f.self_ };
    let code = if obj >= 0x1000 {
        unsafe { objc::msg_send(obj, "code", &[]) }
    } else {
        obj
    };
    f.ret1(code);
}
crate::swift_entry!(obuntu_fex_nserror_code, body_fex_nserror_code);

extern "C" fn body_fex_nserror_domain(f: &mut abi::Frame) {
    let (w0, w1) = stdlib::rust_to_string("NSCocoaErrorDomain");
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_fex_nserror_domain, body_fex_nserror_domain);

extern "C" fn body_fex_bridged_err_init(f: &mut abi::Frame) {
    let ns_err = f.arg(0);
    if ns_err >= 0x1000 {
        if f.indirect >= 0x1000 {
            wr64(f.indirect, ns_err);
        }
        f.ret1(ns_err);
    } else {
        f.ret1(0);
    }
}
crate::swift_entry!(obuntu_fex_bridged_err_init, body_fex_bridged_err_init);

extern "C" fn body_fex_bridged_err_eq(f: &mut abi::Frame) {
    let a = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) } else { f.arg(0) };
    let b = if f.arg(1) >= 0x1000 { rd64(f.arg(1)) } else { f.arg(1) };
    f.ret1((a == b) as u64);
}
crate::swift_entry!(obuntu_fex_bridged_err_eq, body_fex_bridged_err_eq);

extern "C" fn body_fex_err_pattern_match(f: &mut abi::Frame) {
    let code = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) as i64 } else { f.arg(0) as i64 };
    let err_ptr = f.arg(1);
    let err_obj = if err_ptr >= 0x1000 { rd64(err_ptr) } else { err_ptr };
    let got = if err_obj >= 0x1000 { unsafe { objc::msg_send(err_obj, "code", &[]) as i64 } } else { -1 };
    f.ret1((got == code) as u64);
}
crate::swift_entry!(obuntu_fex_err_pattern_match, body_fex_err_pattern_match);

extern "C" fn body_fex_nil_str(f: &mut abi::Frame) {
    f.ret2(0, 0);
}
crate::swift_entry!(obuntu_fex_nil_str, body_fex_nil_str);

extern "C" fn body_fex_empty_dict(f: &mut abi::Frame) {
    let d = stdlib::resolve("_$ss26_SwiftEmptyDictionarySingleton").unwrap_or_else(stdlib::empty_array_storage);
    f.ret1(d);
}
crate::swift_entry!(obuntu_fex_empty_dict, body_fex_empty_dict);

// ---------------------------------------------------------------- DateComponents / DateInterval

#[derive(Clone, Default)]
struct DateCompState {
    year: Option<i64>,
    month: Option<i64>,
    day: Option<i64>,
    hour: Option<i64>,
    minute: Option<i64>,
    second: Option<i64>,
    weekday: Option<i64>,
    tz: u64,
}

fn date_comps() -> &'static Mutex<HashMap<u64, DateCompState>> {
    static M: OnceLock<Mutex<HashMap<u64, DateCompState>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn dc_handle(slot: u64) -> u64 {
    if slot >= 0x1000 {
        let h = rd64(slot);
        if date_comps().lock().unwrap().contains_key(&h) {
            return h;
        }
        if date_comps().lock().unwrap().contains_key(&slot) {
            return slot;
        }
    }
    let h = swiftui_ext::alloc_immortal_box(0);
    date_comps().lock().unwrap().insert(h, DateCompState::default());
    if slot >= 0x1000 {
        wr64(slot, h);
    }
    h
}

extern "C" fn body_dc_get<const FIELD: u8>(f: &mut abi::Frame) {
    let h = dc_handle(f.self_);
    let val = date_comps().lock().unwrap().get(&h).and_then(|c| match FIELD {
        0 => c.year,
        1 => c.month,
        2 => c.day,
        3 => c.hour,
        4 => c.minute,
        5 => c.second,
        6 => c.weekday,
        _ => None,
    });
    if let Some(v) = val {
        f.ret2(v as u64, 0);
    } else {
        f.ret2(0, 1);
    }
}
crate::swift_entry!(obuntu_fex_dc_get_year, body_dc_get::<0>);
crate::swift_entry!(obuntu_fex_dc_get_month, body_dc_get::<1>);
crate::swift_entry!(obuntu_fex_dc_get_day, body_dc_get::<2>);
crate::swift_entry!(obuntu_fex_dc_get_hour, body_dc_get::<3>);
crate::swift_entry!(obuntu_fex_dc_get_minute, body_dc_get::<4>);
crate::swift_entry!(obuntu_fex_dc_get_second, body_dc_get::<5>);
crate::swift_entry!(obuntu_fex_dc_get_weekday, body_dc_get::<6>);

extern "C" fn body_dc_set<const FIELD: u8>(f: &mut abi::Frame) {
    let h = dc_handle(f.self_);
    let v = f.arg(0) as i64;
    let is_nil = (f.arg(1) & 1) != 0;
    let opt = if is_nil { None } else { Some(v) };
    if let Some(c) = date_comps().lock().unwrap().get_mut(&h) {
        match FIELD {
            0 => c.year = opt,
            1 => c.month = opt,
            2 => c.day = opt,
            3 => c.hour = opt,
            4 => c.minute = opt,
            5 => c.second = opt,
            7 => c.tz = if is_nil { 0 } else { f.arg(0) },
            _ => {}
        }
    }
}
crate::swift_entry!(obuntu_fex_dc_set_year, body_dc_set::<0>);
crate::swift_entry!(obuntu_fex_dc_set_month, body_dc_set::<1>);
crate::swift_entry!(obuntu_fex_dc_set_day, body_dc_set::<2>);
crate::swift_entry!(obuntu_fex_dc_set_hour, body_dc_set::<3>);
crate::swift_entry!(obuntu_fex_dc_set_minute, body_dc_set::<4>);
crate::swift_entry!(obuntu_fex_dc_set_second, body_dc_set::<5>);
crate::swift_entry!(obuntu_fex_dc_set_tz, body_dc_set::<7>);

extern "C" fn body_dc_date(f: &mut abi::Frame) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64() - 978_307_200.0)
        .unwrap_or(0.0);
    f.xmm[0] = now.to_bits();
    f.ret2(now.to_bits(), 0);
}
crate::swift_entry!(obuntu_fex_dc_date, body_dc_date);

extern "C" fn body_dc_bridge_objc(f: &mut abi::Frame) {
    let cls = objc::class_by_name("NSDateComponents");
    let obj = if cls != 0 {
        unsafe { objc::msg_send(objc::msg_send(cls, "alloc", &[]), "init", &[]) }
    } else {
        swiftui_ext::alloc_immortal_box(0)
    };
    f.ret1(obj);
}
crate::swift_entry!(obuntu_fex_dc_bridge_objc, body_dc_bridge_objc);

extern "C" fn body_date_interval_init(f: &mut abi::Frame) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64() - 978_307_200.0)
        .unwrap_or(0.0);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, now.to_bits());
        wr64(f.indirect + 8, 0.0f64.to_bits());
    }
    f.xmm[0] = now.to_bits();
    f.xmm[1] = 0.0f64.to_bits();
    f.ret2(now.to_bits(), 0);
}
crate::swift_entry!(obuntu_fex_di_init, body_date_interval_init);

extern "C" fn body_date_interval_start(f: &mut abi::Frame) {
    let s = if f.self_ >= 0x1000 { f64::from_bits(rd64(f.self_)) } else { 0.0 };
    f.xmm[0] = s.to_bits();
    f.ret1(s.to_bits());
}
crate::swift_entry!(obuntu_fex_di_start, body_date_interval_start);

extern "C" fn body_date_interval_dur(f: &mut abi::Frame) {
    let d = if f.self_ >= 0x1000 { f64::from_bits(rd64(f.self_ + 8)) } else { 0.0 };
    f.xmm[0] = d.to_bits();
    f.ret1(d.to_bits());
}
crate::swift_entry!(obuntu_fex_di_dur, body_date_interval_dur);

extern "C" fn body_date_interval_end(f: &mut abi::Frame) {
    let s = if f.self_ >= 0x1000 { f64::from_bits(rd64(f.self_)) } else { 0.0 };
    let d = if f.self_ >= 0x1000 { f64::from_bits(rd64(f.self_ + 8)) } else { 0.0 };
    let e = s + d;
    f.xmm[0] = e.to_bits();
    f.ret1(e.to_bits());
}
crate::swift_entry!(obuntu_fex_di_end, body_date_interval_end);

// ---------------------------------------------------------------- AttributedString / AttributeContainer / LocalizedStringResource

fn attr_strings() -> &'static Mutex<HashMap<u64, String>> {
    static M: OnceLock<Mutex<HashMap<u64, String>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn alloc_attr_str(s: String) -> u64 {
    let h = swiftui_ext::alloc_immortal_box(0);
    attr_strings().lock().unwrap().insert(h, s);
    h
}

pub(crate) fn read_attr_str(v: u64) -> String {
    let map = attr_strings().lock().unwrap();
    if let Some(s) = map.get(&v) {
        return s.clone();
    }
    if v >= 0x1000 && (v & 7) == 0 {
        let inner = rd64(v);
        if let Some(s) = map.get(&inner) {
            return s.clone();
        }
    }
    String::new()
}

extern "C" fn body_attrstr_init_empty(f: &mut abi::Frame) {
    let h = alloc_attr_str(String::new());
    if f.indirect >= 0x1000 {
        wr64(f.indirect, h);
    }
    f.ret1(h);
}
crate::swift_entry!(obuntu_fex_attrstr_empty, body_attrstr_init_empty);

extern "C" fn body_attrstr_init_str(f: &mut abi::Frame) {
    let s = stdlib::string_to_rust(f.arg(0), f.arg(1));
    let h = alloc_attr_str(s);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, h);
    }
    f.ret1(h);
}
crate::swift_entry!(obuntu_fex_attrstr_from_str, body_attrstr_init_str);

extern "C" fn body_attrstr_init_ns(f: &mut abi::Frame) {
    let ns_attr = f.arg(0);
    let s = if ns_attr >= 0x1000 {
        let ns_s = unsafe { objc::msg_send(ns_attr, "string", &[]) };
        bridge::str_text(ns_s as _).unwrap_or_default()
    } else {
        String::new()
    };
    let h = alloc_attr_str(s);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, h);
    }
    f.ret1(h);
}
crate::swift_entry!(obuntu_fex_attrstr_from_ns, body_attrstr_init_ns);

extern "C" fn body_nsattrstr_from_swift(f: &mut abi::Frame) {
    let s = read_attr_str(f.arg(0));
    let cls = objc::class_by_name("NSAttributedString");
    let ns = bridge::str_new(&s, false) as u64;
    let obj = if cls != 0 {
        let alloc = unsafe { objc::msg_send(cls, "alloc", &[]) };
        unsafe { objc::msg_send(alloc, "initWithString:", &[ns]) }
    } else {
        ns
    };
    super::interop::objc_release(ns);
    f.ret1(obj);
}
crate::swift_entry!(obuntu_fex_nsattrstr_from_swift, body_nsattrstr_from_swift);

extern "C" fn body_attrstr_chars(f: &mut abi::Frame) {
    let s = read_attr_str(f.self_);
    let (w0, w1) = stdlib::rust_to_string(&s);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, w0);
        wr64(f.indirect + 8, w1);
    }
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_fex_attrstr_chars, body_attrstr_chars);

extern "C" fn body_attrstr_count(f: &mut abi::Frame) {
    let s = if f.self_ >= 0x1000 {
        let a = read_attr_str(f.self_);
        if !a.is_empty() { a } else { stdlib::string_to_rust(rd64(f.self_), rd64(f.self_ + 8)) }
    } else {
        String::new()
    };
    f.ret1(s.chars().count() as u64);
}
crate::swift_entry!(obuntu_fex_attrstr_count, body_attrstr_count);

extern "C" fn body_attrstr_concat(f: &mut abi::Frame) {
    let a = read_attr_str(f.arg(0));
    let b = read_attr_str(f.arg(1));
    let h = alloc_attr_str(format!("{a}{b}"));
    if f.indirect >= 0x1000 {
        wr64(f.indirect, h);
    }
    f.ret1(h);
}
crate::swift_entry!(obuntu_fex_attrstr_concat, body_attrstr_concat);

extern "C" fn body_attrstr_append(f: &mut abi::Frame) {
    let b = read_attr_str(f.arg(0));
    let h = if f.self_ >= 0x1000 { rd64(f.self_) } else { 0 };
    if let Some(cur) = attr_strings().lock().unwrap().get_mut(&h) {
        cur.push_str(&b);
    }
}
crate::swift_entry!(obuntu_fex_attrstr_append, body_attrstr_append);

extern "C" fn body_attrstr_eq(f: &mut abi::Frame) {
    let a = read_attr_str(f.arg(0));
    let b = read_attr_str(f.arg(1));
    f.ret1((a == b) as u64);
}
crate::swift_entry!(obuntu_fex_attrstr_eq, body_attrstr_eq);

extern "C" fn body_attrstr_end_idx(f: &mut abi::Frame) {
    let len = read_attr_str(f.self_).len() as u64;
    let idx = (len << 16) | 1;
    if f.indirect >= 0x1000 {
        wr64(f.indirect, idx);
    }
    f.ret1(idx);
}
crate::swift_entry!(obuntu_fex_attrstr_end_idx, body_attrstr_end_idx);

extern "C" fn body_attrstr_start_idx(f: &mut abi::Frame) {
    if f.indirect >= 0x1000 {
        wr64(f.indirect, 1);
    }
    f.ret1(1);
}
crate::swift_entry!(obuntu_fex_attrstr_start_idx, body_attrstr_start_idx);

extern "C" fn body_loc_str_res_init(f: &mut abi::Frame) {
    let s = stdlib::string_to_rust(f.arg(0), f.arg(1));
    let (w0, w1) = stdlib::rust_to_string(&s);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, w0);
        wr64(f.indirect + 8, w1);
    }
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_fex_loc_str_res_init, body_loc_str_res_init);

// ---------------------------------------------------------------- URLResourceValues

#[derive(Clone, Default)]
struct UrlResVals {
    is_dir: Option<bool>,
    is_reg: Option<bool>,
    is_symlink: Option<bool>,
    file_size: Option<i64>,
    mtime: Option<f64>,
    ctime: Option<f64>,
    name: Option<String>,
    ext: Option<String>,
}

fn url_res_store() -> &'static Mutex<HashMap<u64, UrlResVals>> {
    static M: OnceLock<Mutex<HashMap<u64, UrlResVals>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

extern "C" fn body_url_res_vals_init(f: &mut abi::Frame) {
    let h = swiftui_ext::alloc_immortal_box(0);
    url_res_store().lock().unwrap().insert(h, UrlResVals::default());
    if f.indirect >= 0x1000 {
        wr64(f.indirect, h);
    }
    f.ret1(h);
}
crate::swift_entry!(obuntu_fex_urv_init, body_url_res_vals_init);

extern "C" fn body_url_resource_values(f: &mut abi::Frame) {
    let url_obj = if f.self_ >= 0x1000 { rd64(f.self_) } else { 0 };
    let path = bridge::url_fs_path(url_obj as _).unwrap_or_default();
    let mut vals = UrlResVals::default();
    if !path.is_empty() {
        let p = std::path::Path::new(&path);
        vals.name = p.file_name().and_then(|s| s.to_str()).map(str::to_string);
        vals.ext = p.extension().and_then(|s| s.to_str()).map(str::to_string);
        if let Ok(md) = std::fs::symlink_metadata(p) {
            vals.is_symlink = Some(md.file_type().is_symlink());
            if let Ok(md2) = std::fs::metadata(p) {
                vals.is_dir = Some(md2.is_dir());
                vals.is_reg = Some(md2.is_file());
                vals.file_size = Some(md2.len() as i64);
                vals.mtime = md2.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs_f64() - 978_307_200.0);
                vals.ctime = md2.created().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs_f64() - 978_307_200.0);
            }
        }
    }
    let h = swiftui_ext::alloc_immortal_box(0);
    url_res_store().lock().unwrap().insert(h, vals);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, h);
    }
    f.ret1(h);
}
crate::swift_entry!(obuntu_fex_url_res_vals, body_url_resource_values);

fn urv_from_self(self_: u64) -> Option<UrlResVals> {
    let st = url_res_store().lock().unwrap();
    if let Some(v) = st.get(&self_) {
        return Some(v.clone());
    }
    if self_ >= 0x1000 {
        return st.get(&rd64(self_)).cloned();
    }
    None
}

extern "C" fn body_urv_bool<const KIND: u8>(f: &mut abi::Frame) {
    let opt = urv_from_self(f.self_).and_then(|v| match KIND {
        0 => v.is_dir,
        1 => v.is_reg,
        _ => v.is_symlink,
    });
    match opt {
        Some(true) => f.ret1(1),
        Some(false) => f.ret1(0),
        None => f.ret1(2),
    }
}
crate::swift_entry!(obuntu_fex_urv_is_dir, body_urv_bool::<0>);
crate::swift_entry!(obuntu_fex_urv_is_reg, body_urv_bool::<1>);
crate::swift_entry!(obuntu_fex_urv_is_sym, body_urv_bool::<2>);

extern "C" fn body_urv_file_size(f: &mut abi::Frame) {
    if let Some(sz) = urv_from_self(f.self_).and_then(|v| v.file_size) {
        f.ret2(sz as u64, 0);
    } else {
        f.ret2(0, 1);
    }
}
crate::swift_entry!(obuntu_fex_urv_file_size, body_urv_file_size);

extern "C" fn body_urv_date<const IS_MTIME: bool>(f: &mut abi::Frame) {
    let d = urv_from_self(f.self_).and_then(|v| if IS_MTIME { v.mtime } else { v.ctime });
    if let Some(ts) = d {
        f.xmm[0] = ts.to_bits();
        f.ret2(ts.to_bits(), 0);
    } else {
        f.ret2(0, 1);
    }
}
crate::swift_entry!(obuntu_fex_urv_mtime, body_urv_date::<true>);
crate::swift_entry!(obuntu_fex_urv_ctime, body_urv_date::<false>);

extern "C" fn body_urv_name(f: &mut abi::Frame) {
    if let Some(n) = urv_from_self(f.self_).and_then(|v| v.name) {
        let (w0, w1) = stdlib::rust_to_string(&n);
        f.ret2(w0, w1);
    } else {
        f.ret2(0, 0);
    }
}
crate::swift_entry!(obuntu_fex_urv_name, body_urv_name);

// ---------------------------------------------------------------- IndexSet & IndexPath

fn index_sets() -> &'static Mutex<HashMap<u64, BTreeSet<usize>>> {
    static M: OnceLock<Mutex<HashMap<u64, BTreeSet<usize>>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn iset_handle(slot: u64) -> u64 {
    if slot >= 0x1000 {
        let h = rd64(slot);
        if index_sets().lock().unwrap().contains_key(&h) {
            return h;
        }
        if index_sets().lock().unwrap().contains_key(&slot) {
            return slot;
        }
    }
    let h = swiftui_ext::alloc_immortal_box(0);
    index_sets().lock().unwrap().insert(h, BTreeSet::new());
    h
}

extern "C" fn body_iset_init_range(f: &mut abi::Frame) {
    let lo = f.arg(0) as usize;
    let hi = (f.arg(1) as usize).min(lo.saturating_add(1_000_000));
    let mut set = BTreeSet::new();
    for i in lo..hi {
        set.insert(i);
    }
    let h = swiftui_ext::alloc_immortal_box(0);
    index_sets().lock().unwrap().insert(h, set);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, h);
    }
    f.ret1(h);
}
crate::swift_entry!(obuntu_fex_iset_init_range, body_iset_init_range);

extern "C" fn body_iset_init_int(f: &mut abi::Frame) {
    let mut set = BTreeSet::new();
    set.insert(f.arg(0) as usize);
    let h = swiftui_ext::alloc_immortal_box(0);
    index_sets().lock().unwrap().insert(h, set);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, h);
    }
    f.ret1(h);
}
crate::swift_entry!(obuntu_fex_iset_init_int, body_iset_init_int);

extern "C" fn body_iset_count(f: &mut abi::Frame) {
    let h = iset_handle(f.self_);
    let n = index_sets().lock().unwrap().get(&h).map(|s| s.len()).unwrap_or(0);
    f.ret1(n as u64);
}
crate::swift_entry!(obuntu_fex_iset_count, body_iset_count);

extern "C" fn body_iset_first(f: &mut abi::Frame) {
    let h = iset_handle(f.self_);
    if let Some(&first) = index_sets().lock().unwrap().get(&h).and_then(|s| s.iter().next()) {
        f.ret2(first as u64, 0);
    } else {
        f.ret2(0, 1);
    }
}
crate::swift_entry!(obuntu_fex_iset_first, body_iset_first);

extern "C" fn body_iset_intersects(f: &mut abi::Frame) {
    let h = iset_handle(f.self_);
    let lo = f.arg(0) as usize;
    let hi = f.arg(1) as usize;
    let hit = index_sets().lock().unwrap().get(&h).is_some_and(|s| s.range(lo..hi).next().is_some());
    f.ret1(hit as u64);
}
crate::swift_entry!(obuntu_fex_iset_intersects, body_iset_intersects);

extern "C" fn body_iset_insert_range(f: &mut abi::Frame) {
    let h = iset_handle(f.self_);
    let lo = f.arg(0) as usize;
    let hi = (f.arg(1) as usize).min(lo.saturating_add(1_000_000));
    if let Some(s) = index_sets().lock().unwrap().get_mut(&h) {
        for i in lo..hi {
            s.insert(i);
        }
    }
}
crate::swift_entry!(obuntu_fex_iset_insert_range, body_iset_insert_range);

extern "C" fn body_iset_remove(f: &mut abi::Frame) {
    let h = iset_handle(f.self_);
    let idx = f.arg(0) as usize;
    if index_sets().lock().unwrap().get_mut(&h).is_some_and(|s| s.remove(&idx)) {
        f.ret2(idx as u64, 0);
    } else {
        f.ret2(0, 1);
    }
}
crate::swift_entry!(obuntu_fex_iset_remove, body_iset_remove);

extern "C" fn body_iset_bridge_objc(f: &mut abi::Frame) {
    let cls = objc::class_by_name("NSIndexSet");
    let obj = if cls != 0 {
        unsafe { objc::msg_send(cls, "indexSet", &[]) }
    } else {
        swiftui_ext::alloc_immortal_box(0)
    };
    f.ret1(obj);
}
crate::swift_entry!(obuntu_fex_iset_bridge_objc, body_iset_bridge_objc);

extern "C" fn body_ipath_bridge_objc(f: &mut abi::Frame) {
    let cls = objc::class_by_name("NSIndexPath");
    let obj = if cls != 0 {
        unsafe { objc::msg_send(objc::msg_send(cls, "alloc", &[]), "init", &[]) }
    } else {
        swiftui_ext::alloc_immortal_box(0)
    };
    f.ret1(obj);
}
crate::swift_entry!(obuntu_fex_ipath_bridge_objc, body_ipath_bridge_objc);

// ---------------------------------------------------------------- Measurement & Format/Parse Styles & PersonNameComponents

extern "C" fn body_measurement_init(f: &mut abi::Frame) {
    let val = f.xmm[0];
    let unit = f.arg(0);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, val);
        wr64(f.indirect + 8, unit);
    }
    f.xmm[0] = val;
    f.ret2(val, unit);
}
crate::swift_entry!(obuntu_fex_meas_init, body_measurement_init);

extern "C" fn body_measurement_val(f: &mut abi::Frame) {
    let val = if f.self_ >= 0x1000 { rd64(f.self_) } else { f.xmm[0] };
    f.xmm[0] = val;
    f.ret1(val);
}
crate::swift_entry!(obuntu_fex_meas_val, body_measurement_val);

extern "C" fn body_format_int(f: &mut abi::Frame) {
    let v = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) as i64 } else { f.arg(0) as i64 };
    let (w0, w1) = stdlib::rust_to_string(&format!("{v}"));
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_fex_fmt_int, body_format_int);

extern "C" fn body_format_pct(f: &mut abi::Frame) {
    let v = if f.arg(0) >= 0x1000 { f64::from_bits(rd64(f.arg(0))) } else { f64::from_bits(f.xmm[0]) };
    let (w0, w1) = stdlib::rust_to_string(&format!("{}%", (v * 100.0).round() as i64));
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_fex_fmt_pct, body_format_pct);

extern "C" fn body_format_meas(f: &mut abi::Frame) {
    let v = if f.arg(0) >= 0x1000 { f64::from_bits(rd64(f.arg(0))) } else { f64::from_bits(f.xmm[0]) };
    let (w0, w1) = stdlib::rust_to_string(&format!("{v:.1}"));
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_fex_fmt_meas, body_format_meas);

extern "C" fn body_parse_int(f: &mut abi::Frame) {
    let s = stdlib::string_to_rust(f.arg(0), f.arg(1));
    let cleaned: String = s.chars().filter(|c| c.is_ascii_digit() || *c == '-').collect();
    let v = cleaned.parse::<i64>().unwrap_or(0) as u64;
    if f.indirect >= 0x1000 {
        wr64(f.indirect, v);
    }
    f.ret1(v);
}
crate::swift_entry!(obuntu_fex_parse_int, body_parse_int);

extern "C" fn body_parse_fp(f: &mut abi::Frame) {
    let s = stdlib::string_to_rust(f.arg(0), f.arg(1));
    let cleaned: String = s.chars().filter(|c| c.is_ascii_digit() || matches!(c, '-' | '.' | 'e' | 'E')).collect();
    let v = cleaned.parse::<f64>().unwrap_or(0.0);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, v.to_bits());
    }
    f.xmm[0] = v.to_bits();
    f.ret1(v.to_bits());
}
crate::swift_entry!(obuntu_fex_parse_fp, body_parse_fp);

extern "C" fn body_person_name_parse(f: &mut abi::Frame) {
    let s = stdlib::string_to_rust(f.arg(0), f.arg(1));
    let h = alloc_attr_str(s);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, h);
    }
    f.ret1(h);
}
crate::swift_entry!(obuntu_fex_pnc_parse, body_person_name_parse);

extern "C" fn body_person_name_given(f: &mut abi::Frame) {
    let full = read_attr_str(f.self_);
    if let Some(first) = full.split_whitespace().next() {
        let (w0, w1) = stdlib::rust_to_string(first);
        f.ret2(w0, w1);
    } else {
        f.ret2(0, 0);
    }
}
crate::swift_entry!(obuntu_fex_pnc_given, body_person_name_given);

extern "C" fn body_person_name_family(f: &mut abi::Frame) {
    let full = read_attr_str(f.self_);
    let parts: Vec<&str> = full.split_whitespace().collect();
    if parts.len() > 1 {
        let (w0, w1) = stdlib::rust_to_string(parts[parts.len() - 1]);
        f.ret2(w0, w1);
    } else {
        f.ret2(0, 0);
    }
}
crate::swift_entry!(obuntu_fex_pnc_family, body_person_name_family);

extern "C" fn body_person_name_formatted(f: &mut abi::Frame) {
    let full = read_attr_str(f.self_);
    let (w0, w1) = stdlib::rust_to_string(&full);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_fex_pnc_fmt, body_person_name_formatted);

extern "C" fn body_locale_dec_sep(f: &mut abi::Frame) {
    let (w0, w1) = stdlib::rust_to_string(".");
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_fex_locale_dec_sep, body_locale_dec_sep);

extern "C" fn body_locale_id_from(f: &mut abi::Frame) {
    let s = stdlib::string_to_rust(f.arg(1), f.arg(2));
    let (w0, w1) = stdlib::rust_to_string(if s.is_empty() { "en_US" } else { &s });
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_fex_locale_id_from, body_locale_id_from);

extern "C" fn body_nslog_swift(f: &mut abi::Frame) {
    let s = stdlib::string_to_rust(f.arg(0), f.arg(1));
    if !s.is_empty() {
        eprintln!("obuntu-mac: {s}");
    }
}
crate::swift_entry!(obuntu_fex_nslog, body_nslog_swift);

// ---------------------------------------------------------------- ObjC-Bridge: CMTime (8 symbols)

fn cmtime_to_secs(val: i64, ts: i32, flags: u32) -> f64 {
    if (flags & 1) == 0 {
        return f64::NAN;
    }
    if (flags & 16) != 0 {
        return f64::NAN;
    }
    if ts == 0 {
        return 0.0;
    }
    val as f64 / ts as f64
}

extern "C" fn body_cmtime_init_secs(f: &mut abi::Frame) {
    let secs = f64::from_bits(f.xmm[0]);
    let ts = (f.arg(0) as i32).max(1);
    let val = (secs * ts as f64).round() as i64;
    let w1 = (ts as u32 as u64) | (1u64 << 32); // flags = kCMTimeFlags_Valid (1)
    if f.indirect >= 0x1000 {
        wr64(f.indirect, val as u64);
        wr64(f.indirect + 8, w1);
        wr64(f.indirect + 16, 0);
    }
    f.ret3(val as u64, w1, 0);
}
crate::swift_entry!(obuntu_fex_cmtime_init_secs, body_cmtime_init_secs);

extern "C" fn body_cmtime_secs(f: &mut abi::Frame) {
    let (val, w1) = if f.self_ >= 0x1000 { (rd64(f.self_) as i64, rd64(f.self_ + 8)) } else { (0, 0) };
    let s = cmtime_to_secs(val, w1 as i32, (w1 >> 32) as u32);
    f.xmm[0] = s.to_bits();
    f.ret1(s.to_bits());
}
crate::swift_entry!(obuntu_fex_cmtime_secs, body_cmtime_secs);

extern "C" fn body_cmtime_is_valid(f: &mut abi::Frame) {
    let w1 = if f.self_ >= 0x1000 { rd64(f.self_ + 8) } else { 0 };
    f.ret1((((w1 >> 32) & 1) != 0) as u64);
}
crate::swift_entry!(obuntu_fex_cmtime_is_valid, body_cmtime_is_valid);

extern "C" fn body_cmtime_is_indef(f: &mut abi::Frame) {
    let w1 = if f.self_ >= 0x1000 { rd64(f.self_ + 8) } else { 0 };
    f.ret1((((w1 >> 32) & 16) != 0) as u64);
}
crate::swift_entry!(obuntu_fex_cmtime_is_indef, body_cmtime_is_indef);

extern "C" fn body_cmtime_cmp<const OP: u8>(f: &mut abi::Frame) {
    let a = if f.arg(0) >= 0x1000 {
        cmtime_to_secs(rd64(f.arg(0)) as i64, rd64(f.arg(0) + 8) as i32, (rd64(f.arg(0) + 8) >> 32) as u32)
    } else {
        0.0
    };
    let b = if f.arg(1) >= 0x1000 {
        cmtime_to_secs(rd64(f.arg(1)) as i64, rd64(f.arg(1) + 8) as i32, (rd64(f.arg(1) + 8) >> 32) as u32)
    } else {
        0.0
    };
    let res = if OP == 0 { a < b } else { a >= b };
    f.ret1(res as u64);
}
crate::swift_entry!(obuntu_fex_cmtime_lt, body_cmtime_cmp::<0>);
crate::swift_entry!(obuntu_fex_cmtime_ge, body_cmtime_cmp::<1>);

extern "C" fn body_cmtime_arith<const SUB: bool>(f: &mut abi::Frame) {
    let a = if f.arg(0) >= 0x1000 {
        cmtime_to_secs(rd64(f.arg(0)) as i64, rd64(f.arg(0) + 8) as i32, (rd64(f.arg(0) + 8) >> 32) as u32)
    } else {
        0.0
    };
    let b = if f.arg(1) >= 0x1000 {
        cmtime_to_secs(rd64(f.arg(1)) as i64, rd64(f.arg(1) + 8) as i32, (rd64(f.arg(1) + 8) >> 32) as u32)
    } else {
        0.0
    };
    let secs = if SUB { a - b } else { a + b };
    let ts = 600i32;
    let val = (secs * ts as f64).round() as i64;
    let w1 = (ts as u32 as u64) | (1u64 << 32);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, val as u64);
        wr64(f.indirect + 8, w1);
        wr64(f.indirect + 16, 0);
    }
    f.ret3(val as u64, w1, 0);
}
crate::swift_entry!(obuntu_fex_cmtime_add, body_cmtime_arith::<false>);
crate::swift_entry!(obuntu_fex_cmtime_sub, body_cmtime_arith::<true>);

// ---------------------------------------------------------------- ObjC-Bridge: CoreGraphics / AppKit / Foundation

extern "C" fn body_cgcolor_components(f: &mut abi::Frame) {
    let cg = f.self_;
    if let Some((r, g, b, a)) = swiftui_ext::cgcolor_to_rgba(cg) {
        let arr_md = stdlib::array_storage_metadata_for(stdlib::md_double());
        let obj = heap::swift_allocObject(arr_md, 32 + 32, 7);
        wr64(obj + 16, 4);
        wr64(obj + 24, 8);
        wr64(obj + 32, r.to_bits());
        wr64(obj + 40, g.to_bits());
        wr64(obj + 48, b.to_bits());
        wr64(obj + 56, a.to_bits());
        f.ret1(obj);
        return;
    }
    f.ret1(0);
}
crate::swift_entry!(obuntu_fex_cgcolor_comps, body_cgcolor_components);

extern "C" fn body_cgctx_move_to(f: &mut abi::Frame) {
    let ctx = f.self_ as *mut std::ffi::c_void;
    let x = f64::from_bits(f.xmm[0]);
    let y = f64::from_bits(f.xmm[1]);
    unsafe { coregraphics::cg::context::CGContextMoveToPoint(ctx, x, y) };
}
crate::swift_entry!(obuntu_fex_cgctx_move_to, body_cgctx_move_to);

extern "C" fn body_cgctx_add_line(f: &mut abi::Frame) {
    let ctx = f.self_ as *mut std::ffi::c_void;
    let x = f64::from_bits(f.xmm[0]);
    let y = f64::from_bits(f.xmm[1]);
    unsafe { coregraphics::cg::context::CGContextAddLineToPoint(ctx, x, y) };
}
crate::swift_entry!(obuntu_fex_cgctx_add_line, body_cgctx_add_line);

extern "C" fn body_cgctx_fill_path(f: &mut abi::Frame) {
    let ctx = f.self_ as *mut std::ffi::c_void;
    let rule = f.arg(0);
    if rule == 1 {
        unsafe { coregraphics::cg::context::CGContextEOFillPath(ctx) };
    } else {
        unsafe { coregraphics::cg::context::CGContextFillPath(ctx) };
    }
}
crate::swift_entry!(obuntu_fex_cgctx_fill_path, body_cgctx_fill_path);

extern "C" fn body_cgctx_draw_image(f: &mut abi::Frame) {
    let ctx = f.self_ as *mut std::ffi::c_void;
    let img = f.arg(0) as *mut std::ffi::c_void;
    let rect = coregraphics::cg::geom::CGRect {
        origin: coregraphics::cg::geom::CGPoint { x: f64::from_bits(f.xmm[0]), y: f64::from_bits(f.xmm[1]) },
        size: coregraphics::cg::geom::CGSize { width: f64::from_bits(f.xmm[2]), height: f64::from_bits(f.xmm[3]) },
    };
    unsafe { coregraphics::cg::context::CGContextDrawImage(ctx, rect, img) };
}
crate::swift_entry!(obuntu_fex_cgctx_draw_img, body_cgctx_draw_image);

extern "C" fn body_cgctx_fill_rects(f: &mut abi::Frame) {
    let ctx = f.self_ as *mut std::ffi::c_void;
    let arr = f.arg(0);
    if arr >= 0x1000 {
        let cnt = stdlib::array_count_of(arr);
        for i in 0..cnt.min(4096) {
            let p = arr + 32 + (i * 32) as u64;
            let rect = coregraphics::cg::geom::CGRect {
                origin: coregraphics::cg::geom::CGPoint { x: f64::from_bits(rd64(p)), y: f64::from_bits(rd64(p + 8)) },
                size: coregraphics::cg::geom::CGSize { width: f64::from_bits(rd64(p + 16)), height: f64::from_bits(rd64(p + 24)) },
            };
            unsafe { coregraphics::cg::context::CGContextFillRect(ctx, rect) };
        }
    }
}
crate::swift_entry!(obuntu_fex_cgctx_fill_rects, body_cgctx_fill_rects);

extern "C" fn body_cgpath_add_curve(f: &mut abi::Frame) {
    let path = f.self_ as *mut std::ffi::c_void;
    let x = f64::from_bits(f.xmm[0]);
    let y = f64::from_bits(f.xmm[1]);
    let c1x = f64::from_bits(f.xmm[2]);
    let c1y = f64::from_bits(f.xmm[3]);
    let c2x = f64::from_bits(f.xmm[4]);
    let c2y = f64::from_bits(f.xmm[5]);
    unsafe { coregraphics::cg::path::CGPathAddCurveToPoint(path, std::ptr::null(), c1x, c1y, c2x, c2y, x, y) };
}
crate::swift_entry!(obuntu_fex_cgpath_add_curve, body_cgpath_add_curve);

extern "C" fn body_cgpath_add_lines(f: &mut abi::Frame) {
    let path = f.self_ as *mut std::ffi::c_void;
    let arr = f.arg(0);
    if arr >= 0x1000 {
        let cnt = stdlib::array_count_of(arr);
        for i in 0..cnt.min(4096) {
            let p = arr + 32 + (i * 16) as u64;
            let x = f64::from_bits(rd64(p));
            let y = f64::from_bits(rd64(p + 8));
            if i == 0 {
                unsafe { coregraphics::cg::path::CGPathMoveToPoint(path, std::ptr::null(), x, y) };
            } else {
                unsafe { coregraphics::cg::path::CGPathAddLineToPoint(path, std::ptr::null(), x, y) };
            }
        }
    }
}
crate::swift_entry!(obuntu_fex_cgpath_add_lines, body_cgpath_add_lines);

extern "C" fn body_cgpath_clone(f: &mut abi::Frame) {
    let path = f.self_;
    if path >= 0x1000 {
        crate::frameworks::corefoundation::cf::retain(path as _);
    }
    f.ret1(path);
}
crate::swift_entry!(obuntu_fex_cgpath_clone, body_cgpath_clone);

extern "C" fn body_nsdict_literal(f: &mut abi::Frame) {
    let cls = objc::class_by_name("NSMutableDictionary");
    let dict = if cls != 0 {
        unsafe { objc::msg_send(cls, "dictionary", &[]) }
    } else {
        0
    };
    f.ret1(dict);
}
crate::swift_entry!(obuntu_fex_nsdict_literal, body_nsdict_literal);

extern "C" fn body_nssound_beep(_f: &mut abi::Frame) {}
crate::swift_entry!(obuntu_fex_nssound_beep, body_nssound_beep);

extern "C" fn body_nsrange_from_swift(f: &mut abi::Frame) {
    let lo = if f.arg(0) >= 0x1000 { (rd64(f.arg(0)) >> 16) as u64 } else { f.arg(0) >> 16 };
    let hi = if f.arg(0) >= 0x1000 { (rd64(f.arg(0) + 8) >> 16) as u64 } else { f.arg(1) >> 16 };
    let len = hi.saturating_sub(lo);
    f.ret2(lo, len);
}
crate::swift_entry!(obuntu_fex_nsrange_from_swift, body_nsrange_from_swift);

extern "C" fn body_special_key<const U: u32>(f: &mut abi::Frame) {
    f.ret1(U as u64);
}
crate::swift_entry!(obuntu_fex_sk_up, body_special_key::<0xF700>);
crate::swift_entry!(obuntu_fex_sk_down, body_special_key::<0xF701>);
crate::swift_entry!(obuntu_fex_sk_left, body_special_key::<0xF702>);
crate::swift_entry!(obuntu_fex_sk_right, body_special_key::<0xF703>);
crate::swift_entry!(obuntu_fex_sk_delfwd, body_special_key::<0xF728>);
crate::swift_entry!(obuntu_fex_sk_tab, body_special_key::<0x0009>);
crate::swift_entry!(obuntu_fex_sk_backtab, body_special_key::<0x0019>);
crate::swift_entry!(obuntu_fex_sk_cr, body_special_key::<0x000D>);
crate::swift_entry!(obuntu_fex_sk_del, body_special_key::<0x007F>);
crate::swift_entry!(obuntu_fex_sk_bs, body_special_key::<0x0008>);
crate::swift_entry!(obuntu_fex_sk_f1, body_special_key::<0xF704>);
crate::swift_entry!(obuntu_fex_sk_f2, body_special_key::<0xF705>);
crate::swift_entry!(obuntu_fex_sk_f3, body_special_key::<0xF706>);
crate::swift_entry!(obuntu_fex_sk_f4, body_special_key::<0xF707>);
crate::swift_entry!(obuntu_fex_sk_f5, body_special_key::<0xF708>);
crate::swift_entry!(obuntu_fex_sk_f6, body_special_key::<0xF709>);
crate::swift_entry!(obuntu_fex_sk_f7, body_special_key::<0xF70A>);
crate::swift_entry!(obuntu_fex_sk_f8, body_special_key::<0xF70B>);
crate::swift_entry!(obuntu_fex_sk_f9, body_special_key::<0xF70C>);
crate::swift_entry!(obuntu_fex_sk_f10, body_special_key::<0xF70D>);
crate::swift_entry!(obuntu_fex_sk_f11, body_special_key::<0xF70E>);
crate::swift_entry!(obuntu_fex_sk_f12, body_special_key::<0xF70F>);
crate::swift_entry!(obuntu_fex_sk_f13, body_special_key::<0xF710>);
crate::swift_entry!(obuntu_fex_sk_f14, body_special_key::<0xF711>);
crate::swift_entry!(obuntu_fex_sk_f15, body_special_key::<0xF712>);
crate::swift_entry!(obuntu_fex_sk_f16, body_special_key::<0xF713>);
crate::swift_entry!(obuntu_fex_sk_f17, body_special_key::<0xF714>);
crate::swift_entry!(obuntu_fex_sk_f18, body_special_key::<0xF715>);
crate::swift_entry!(obuntu_fex_sk_f19, body_special_key::<0xF716>);
crate::swift_entry!(obuntu_fex_sk_f20, body_special_key::<0xF717>);
crate::swift_entry!(obuntu_fex_sk_f21, body_special_key::<0xF718>);
crate::swift_entry!(obuntu_fex_sk_f22, body_special_key::<0xF719>);
crate::swift_entry!(obuntu_fex_sk_f23, body_special_key::<0xF71A>);
crate::swift_entry!(obuntu_fex_sk_f24, body_special_key::<0xF71B>);
crate::swift_entry!(obuntu_fex_sk_f25, body_special_key::<0xF71C>);
crate::swift_entry!(obuntu_fex_sk_f26, body_special_key::<0xF71D>);
crate::swift_entry!(obuntu_fex_sk_f27, body_special_key::<0xF71E>);
crate::swift_entry!(obuntu_fex_sk_f28, body_special_key::<0xF71F>);
crate::swift_entry!(obuntu_fex_sk_f29, body_special_key::<0xF720>);
crate::swift_entry!(obuntu_fex_sk_f30, body_special_key::<0xF721>);
crate::swift_entry!(obuntu_fex_sk_f31, body_special_key::<0xF722>);
crate::swift_entry!(obuntu_fex_sk_f32, body_special_key::<0xF723>);
crate::swift_entry!(obuntu_fex_sk_f33, body_special_key::<0xF724>);
crate::swift_entry!(obuntu_fex_sk_f34, body_special_key::<0xF725>);
crate::swift_entry!(obuntu_fex_sk_f35, body_special_key::<0xF726>);

extern "C" fn body_nsevent_special_key(f: &mut abi::Frame) {
    let ev = f.self_;
    if ev >= 0x1000 {
        let chars = unsafe { objc::msg_send(ev, "charactersIgnoringModifiers", &[]) };
        if let Some(s) = bridge::str_text(chars as _) {
            if let Some(ch) = s.chars().next() {
                let u = ch as u32;
                if matches!(u, 0x0008 | 0x0009 | 0x000D | 0x0019 | 0x007F | 0xF700..=0xF747) {
                    f.ret2(u as u64, 0);
                    return;
                }
            }
        }
    }
    f.ret2(0, 1);
}
crate::swift_entry!(obuntu_fex_nsevent_sk, body_nsevent_special_key);

extern "C" fn body_fex_async_void(f: &mut abi::Frame) {
    resume_async(f, 0, 0, 0);
}
crate::swift_entry!(obuntu_fex_async_void, body_fex_async_void);

fn fex_async_void_tu() -> u64 {
    static TU: OnceLock<u64> = OnceLock::new();
    *TU.get_or_init(|| make_async_tu(crate::entry_addr!(obuntu_fex_async_void)))
}

extern "C" fn body_fex_zero(f: &mut abi::Frame) {
    // Never blindly write to f.indirect: on ARM64 x8 is a caller-saved scratch register
    // for functions that return directly in registers (writing to it crashes or corrupts state).
    f.ret2(0, 0);
}
crate::swift_entry!(obuntu_fex_zero, body_fex_zero);

extern "C" fn body_fex_noop(_f: &mut abi::Frame) {}
crate::swift_entry!(obuntu_fex_noop, body_fex_noop);

extern "C" fn body_fex_opt_none(f: &mut abi::Frame) {
    if f.indirect >= 0x1000 {
        wr64(f.indirect, 0);
        wr64(f.indirect + 8, 1);
    }
    f.ret2(0, 1);
}
crate::swift_entry!(obuntu_fex_opt_none, body_fex_opt_none);

extern "C" fn body_fex_box_init(f: &mut abi::Frame) {
    let h = swiftui_ext::alloc_immortal_box(0);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, h);
    }
    f.ret1(h);
}
crate::swift_entry!(obuntu_fex_box_init, body_fex_box_init);

extern "C" fn body_fex_pass_self(f: &mut abi::Frame) {
    if f.indirect >= 0x1000 && f.self_ >= 0x1000 {
        wr64(f.indirect, rd64(f.self_));
    }
    f.ret1(f.self_);
}
crate::swift_entry!(obuntu_fex_pass_self, body_fex_pass_self);

extern "C" fn body_fex_modify_resume(_buf: u64, _yielded: u64) {}

extern "C" fn body_fex_modify_self(f: &mut abi::Frame) {
    f.ret2(body_fex_modify_resume as *const () as u64, f.self_);
}
crate::swift_entry!(obuntu_fex_modify_self, body_fex_modify_self);

// ---------------------------------------------------------------- Resolver (all 304 Foundation + 131 ObjC-Bridge)

extern "C" fn body_data_dealloc_free(f: &mut abi::Frame) {
    let ptr = f.arg(0);
    if ptr >= 0x1000 {
        extern "C" { fn free(p: *mut std::ffi::c_void); }
        unsafe { free(ptr as *mut std::ffi::c_void); }
    }
}
crate::swift_entry!(obuntu_data_dealloc_free, body_data_dealloc_free);

extern "C" fn body_data_dealloc_unmap(f: &mut abi::Frame) {
    let ptr = f.arg(0);
    let len = f.arg(1) as usize;
    if ptr >= 0x1000 && len > 0 && (ptr & 0xfff) == 0 {
        extern "C" { fn munmap(addr: *mut std::ffi::c_void, len: usize) -> i32; }
        unsafe { munmap(ptr as *mut std::ffi::c_void, len); }
    }
}
crate::swift_entry!(obuntu_data_dealloc_unmap, body_data_dealloc_unmap);

extern "C" fn body_data_dealloc_noop(_f: &mut abi::Frame) {}
crate::swift_entry!(obuntu_data_dealloc_noop, body_data_dealloc_noop);

static DEALLOC_TAG_VM: u32 = 0;
static DEALLOC_TAG_UNMAP: u32 = 1;
static DEALLOC_TAG_FREE: u32 = 2;
static DEALLOC_TAG_NONE: u32 = 3;
static DEALLOC_TAG_CUSTOM: u32 = 4;

/// `Foundation.Data.Deallocator._deallocator.getter : (UnsafeMutableRawPointer, Int) -> ()`
/// Uses `meta_synth`'s 32-byte resilient enum layout where `synth_enum_inject_tag` stores
/// the case tag (`DEALLOC_TAG_*`) at `[self_ + 28]`.
extern "C" fn body_data_deallocator_get(f: &mut abi::Frame) {
    let tag = if f.self_ >= 0x1000 {
        unsafe { *((f.self_ + 28) as *const u32) }
    } else {
        DEALLOC_TAG_NONE
    };
    if tag == DEALLOC_TAG_CUSTOM && f.self_ >= 0x1000 {
        let w0 = unsafe { *(f.self_ as *const u64) };
        let w1 = unsafe { *((f.self_ + 8) as *const u64) };
        if w0 >= 0x1000 {
            if w1 >= 0x1000 {
                let _ = super::heap::swift_retain(w1);
            }
            f.ret2(w0, w1);
            return;
        }
    }
    let func = match tag {
        0 | 1 => crate::entry_addr!(obuntu_data_dealloc_unmap),
        2 => crate::entry_addr!(obuntu_data_dealloc_free),
        _ => crate::entry_addr!(obuntu_data_dealloc_noop),
    };
    f.ret2(func, 0);
}
crate::swift_entry!(obuntu_data_deallocator_get, body_data_deallocator_get);

/// `Data._Representation.subscript(Range<Int>) -> Data._Representation`
extern "C" fn body_data_repr_subrange(f: &mut abi::Frame) {
    let lo = f.arg(0) as usize;
    let hi = f.arg(1) as usize;
    let bytes = super::overlays::data_words_to_vec(f.arg(2), f.arg(3));
    let start = lo.min(bytes.len());
    let end = hi.min(bytes.len()).max(start);
    let (w0, w1) = super::overlays::data_from_bytes(&bytes[start..end]);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_data_repr_subrange, body_data_repr_subrange);

/// `Data._Representation.subscript(Int) -> UInt8`
extern "C" fn body_data_repr_byte_at(f: &mut abi::Frame) {
    let idx = f.arg(0) as usize;
    let bytes = super::overlays::data_words_to_vec(f.arg(1), f.arg(2));
    f.ret1(bytes.get(idx).copied().unwrap_or(0) as u64);
}
crate::swift_entry!(obuntu_data_repr_byte_at, body_data_repr_byte_at);

/// `Data._Representation.init(_ buffer: UnsafeRawBufferPointer)`
extern "C" fn body_data_repr_init_buf(f: &mut abi::Frame) {
    let ptr = f.arg(0);
    let len = f.arg(1) as usize;
    let slice = if ptr >= 0x1000 && len > 0 && len < (512 << 20) {
        unsafe { std::slice::from_raw_parts(ptr as *const u8, len) }
    } else {
        &[]
    };
    let (w0, w1) = super::overlays::data_from_bytes(slice);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_data_repr_init_buf, body_data_repr_init_buf);

/// Mutating helper: replace `(w0, w1)` at `f.self_` with new bytes, releasing old representation.
fn data_repr_store(self_ptr: u64, bytes: &[u8]) {
    if self_ptr < 0x1000 { return; }
    let old0 = abi::rd64(self_ptr);
    let old1 = abi::rd64(self_ptr + 8);
    let (n0, n1) = super::overlays::data_from_bytes(bytes);
    abi::wr64(self_ptr, n0);
    abi::wr64(self_ptr + 8, n1);
    super::overlays::data_release_words(old0, old1);
}

extern "C" fn body_data_repr_append(f: &mut abi::Frame) {
    if f.self_ < 0x1000 { return; }
    let mut bytes = super::overlays::data_words_to_vec(abi::rd64(f.self_), abi::rd64(f.self_ + 8));
    let ptr = f.arg(0);
    let len = f.arg(1) as usize;
    if ptr >= 0x1000 && len > 0 && len < (512 << 20) {
        bytes.extend_from_slice(unsafe { std::slice::from_raw_parts(ptr as *const u8, len) });
    }
    data_repr_store(f.self_, &bytes);
}
crate::swift_entry!(obuntu_data_repr_append, body_data_repr_append);

extern "C" fn body_data_repr_set_count(f: &mut abi::Frame) {
    if f.self_ < 0x1000 { return; }
    let mut bytes = super::overlays::data_words_to_vec(abi::rd64(f.self_), abi::rd64(f.self_ + 8));
    let new_len = (f.arg(0) as usize).min(512 << 20);
    bytes.resize(new_len, 0);
    data_repr_store(f.self_, &bytes);
}
crate::swift_entry!(obuntu_data_repr_set_count, body_data_repr_set_count);

extern "C" fn body_data_repr_replace(f: &mut abi::Frame) {
    if f.self_ < 0x1000 { return; }
    let mut bytes = super::overlays::data_words_to_vec(abi::rd64(f.self_), abi::rd64(f.self_ + 8));
    let lo = (f.arg(0) as usize).min(bytes.len());
    let hi = (f.arg(1) as usize).min(bytes.len()).max(lo);
    let ptr = f.arg(2);
    let len = f.arg(3) as usize;
    let repl = if ptr >= 0x1000 && len > 0 && len < (512 << 20) {
        unsafe { std::slice::from_raw_parts(ptr as *const u8, len) }
    } else {
        &[]
    };
    bytes.splice(lo..hi, repl.iter().copied());
    data_repr_store(f.self_, &bytes);
}
crate::swift_entry!(obuntu_data_repr_replace, body_data_repr_replace);

extern "C" fn body_data_repr_reset(f: &mut abi::Frame) {
    if f.self_ < 0x1000 { return; }
    let mut bytes = super::overlays::data_words_to_vec(abi::rd64(f.self_), abi::rd64(f.self_ + 8));
    let lo = (f.arg(0) as usize).min(bytes.len());
    let hi = (f.arg(1) as usize).min(bytes.len()).max(lo);
    for b in &mut bytes[lo..hi] { *b = 0; }
    data_repr_store(f.self_, &bytes);
}
crate::swift_entry!(obuntu_data_repr_reset, body_data_repr_reset);

extern "C" fn body_data_repr_with_mut_bytes(f: &mut abi::Frame) {
    if f.self_ < 0x1000 { return; }
    let mut bytes = super::overlays::data_words_to_vec(abi::rd64(f.self_), abi::rd64(f.self_ + 8));
    let body_fn = f.arg(0);
    let body_ctx = f.arg(1);
    if body_fn != 0 {
        let ptr = if bytes.is_empty() { 0 } else { bytes.as_mut_ptr() as u64 };
        let mut c = abi::SwiftCall {
            func: body_fn,
            self_: body_ctx,
            indirect: f.indirect,
            ..Default::default()
        };
        c.gpr[0] = ptr;
        c.gpr[1] = bytes.len() as u64;
        abi::invoke(&mut c);
        f.error = c.error;
        f.ret = c.ret;
        f.fret = c.fret;
    }
    data_repr_store(f.self_, &bytes);
}
crate::swift_entry!(obuntu_data_repr_with_mut_bytes, body_data_repr_with_mut_bytes);

/// `Data._copyContents(initializing: UnsafeMutableBufferPointer<UInt8>) -> (Data.Iterator, Int)`
/// Swift ABI: arg(0) = &out_iterator (indirect tuple elem 0), arg(1) = dst_ptr,
/// arg(2) = dst_count, arg(3) = self.w0, arg(4) = self.w1; returns copied count in x0/rax.
extern "C" fn body_data_copy_contents(f: &mut abi::Frame) {
    let out_iter = f.arg(0);
    let dst_ptr = f.arg(1);
    let dst_count = f.arg(2) as usize;
    let w0 = f.arg(3);
    let w1 = f.arg(4);
    let bytes = super::overlays::data_words_to_vec(w0, w1);
    let n = bytes.len().min(dst_count);
    if dst_ptr >= 0x1000 && n > 0 {
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), dst_ptr as *mut u8, n) };
    }
    if out_iter >= 0x1000 {
        // Initialize Data.Iterator { _data: (w0, w1), _idx: n, _endIdx: bytes.len() }
        super::overlays::data_retain_words(w0, w1);
        abi::wr64(out_iter, w0);
        abi::wr64(out_iter + 8, w1);
        abi::wr64(out_iter + 16, n as u64);
        abi::wr64(out_iter + 24, bytes.len() as u64);
    }
    f.ret1(n as u64);
}
crate::swift_entry!(obuntu_data_copy_contents, body_data_copy_contents);

/// `Data.Iterator.init(_ data: Data, at position: Int)`
extern "C" fn body_data_iter_init(f: &mut abi::Frame) {
    let w0 = f.arg(0);
    let w1 = f.arg(1);
    let pos = f.arg(2);
    let len = super::overlays::data_words_to_vec(w0, w1).len() as u64;
    if f.indirect >= 0x1000 {
        super::overlays::data_retain_words(w0, w1);
        abi::wr64(f.indirect, w0);
        abi::wr64(f.indirect + 8, w1);
        abi::wr64(f.indirect + 16, pos);
        abi::wr64(f.indirect + 24, len);
    }
}
crate::swift_entry!(obuntu_data_iter_init, body_data_iter_init);

/// `Data.Iterator.next() -> UInt8?`
extern "C" fn body_data_iter_next(f: &mut abi::Frame) {
    if f.self_ < 0x1000 {
        f.ret1(0x100); // Optional<UInt8>.none (high byte = 1)
        return;
    }
    let w0 = abi::rd64(f.self_);
    let w1 = abi::rd64(f.self_ + 8);
    let idx = abi::rd64(f.self_ + 16) as usize;
    let bytes = super::overlays::data_words_to_vec(w0, w1);
    if idx < bytes.len() {
        abi::wr64(f.self_ + 16, (idx + 1) as u64);
        f.ret1(bytes[idx] as u64); // Optional<UInt8>.some(b) -> (0 << 8) | b
    } else {
        f.ret1(0x100); // Optional<UInt8>.none
    }
}
crate::swift_entry!(obuntu_data_iter_next, body_data_iter_next);

extern "C" fn body_url_error_domain(f: &mut abi::Frame) {
    let (w0, w1) = stdlib::rust_to_string("NSURLErrorDomain");
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_fex_url_error_domain, body_url_error_domain);

extern "C" fn body_data_description(f: &mut abi::Frame) {
    let bytes = super::overlays::data_words_to_vec(f.arg(0), f.arg(1));
    let (w0, w1) = stdlib::rust_to_string(&format!("{} bytes", bytes.len()));
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_fex_data_desc, body_data_description);

extern "C" fn body_data_cond_bridge(f: &mut abi::Frame) {
    let ns = f.arg(0);
    let out = f.arg(1);
    if ns != 0 && out >= 0x1000 {
        let (w0, w1) = super::overlays::opt_data_from_ns(ns);
        wr64(out, w0);
        wr64(out + 8, w1);
        f.ret1(1);
    } else {
        f.ret1(0);
    }
}
crate::swift_entry!(obuntu_fex_data_cond_bridge, body_data_cond_bridge);

extern "C" fn body_double_cond_bridge(f: &mut abi::Frame) {
    let num = f.arg(0);
    let out = f.arg(1);
    if num != 0 && out >= 0x1000 {
        let sel = objc::selector("doubleValue");
        let cls = objc::object_get_class(num);
        let imp = objc::lookup_imp_and_types(cls, sel).0;
        let d: f64 = if imp != 0 {
            let func: unsafe extern "C" fn(u64, u64) -> f64 = unsafe { std::mem::transmute(imp as usize) };
            unsafe { func(num, sel) }
        } else {
            0.0
        };
        wr64(out, d.to_bits());
        abi::wr8(out + 8, 0);
        f.ret1(1);
    } else {
        f.ret1(0);
    }
}
crate::swift_entry!(obuntu_fex_double_cond_bridge, body_double_cond_bridge);

extern "C" fn body_u32_bridge_nsnum(f: &mut abi::Frame) {
    let v = f.arg(0) & 0xffff_ffff;
    let cls = objc::class_by_name("NSNumber");
    let n = unsafe { objc::msg_send(cls, "numberWithUnsignedInt:", &[v]) };
    f.ret1(n);
}
crate::swift_entry!(obuntu_fex_u32_bridge_nsnum, body_u32_bridge_nsnum);

extern "C" fn body_affine_identity(f: &mut abi::Frame) {
    if f.indirect >= 0x1000 {
        let m: [f64; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
        for (i, v) in m.iter().enumerate() { wr64(f.indirect + (i * 8) as u64, v.to_bits()); }
    }
}
crate::swift_entry!(obuntu_fex_affine_id, body_affine_identity);

extern "C" fn body_affine_translate_init(f: &mut abi::Frame) {
    if f.indirect >= 0x1000 {
        let m: [f64; 6] = [1.0, 0.0, 0.0, 1.0, f64::from_bits(f.xmm[0]), f64::from_bits(f.xmm[1])];
        for (i, v) in m.iter().enumerate() { wr64(f.indirect + (i * 8) as u64, v.to_bits()); }
    }
}
crate::swift_entry!(obuntu_fex_affine_trans_init, body_affine_translate_init);

extern "C" fn body_affine_scale_init(f: &mut abi::Frame) {
    if f.indirect >= 0x1000 {
        let m: [f64; 6] = [f64::from_bits(f.xmm[0]), 0.0, 0.0, f64::from_bits(f.xmm[1]), 0.0, 0.0];
        for (i, v) in m.iter().enumerate() { wr64(f.indirect + (i * 8) as u64, v.to_bits()); }
    }
}
crate::swift_entry!(obuntu_fex_affine_scale_init, body_affine_scale_init);

extern "C" fn body_affine_scale_mut(f: &mut abi::Frame) {
    if f.self_ >= 0x1000 {
        let s = f64::from_bits(f.xmm[0]);
        for i in 0..4 {
            let v = f64::from_bits(rd64(f.self_ + i * 8)) * s;
            wr64(f.self_ + i * 8, v.to_bits());
        }
    }
}
crate::swift_entry!(obuntu_fex_affine_scale_mut, body_affine_scale_mut);

extern "C" fn body_affine_translate_mut(f: &mut abi::Frame) {
    if f.self_ >= 0x1000 {
        let tx = f64::from_bits(f.xmm[0]);
        let ty = f64::from_bits(f.xmm[1]);
        let m11 = f64::from_bits(rd64(f.self_));
        let m12 = f64::from_bits(rd64(f.self_ + 8));
        let m21 = f64::from_bits(rd64(f.self_ + 16));
        let m22 = f64::from_bits(rd64(f.self_ + 24));
        let ox = f64::from_bits(rd64(f.self_ + 32));
        let oy = f64::from_bits(rd64(f.self_ + 40));
        wr64(f.self_ + 32, (ox + m11 * tx + m21 * ty).to_bits());
        wr64(f.self_ + 40, (oy + m12 * tx + m22 * ty).to_bits());
    }
}
crate::swift_entry!(obuntu_fex_affine_trans_mut, body_affine_translate_mut);

extern "C" fn body_affine_rotate_mut(f: &mut abi::Frame) {
    if f.self_ >= 0x1000 {
        let rad = f64::from_bits(f.xmm[0]).to_radians();
        let (s, c) = rad.sin_cos();
        let m11 = f64::from_bits(rd64(f.self_));
        let m12 = f64::from_bits(rd64(f.self_ + 8));
        let m21 = f64::from_bits(rd64(f.self_ + 16));
        let m22 = f64::from_bits(rd64(f.self_ + 24));
        wr64(f.self_, (c * m11 + s * m21).to_bits());
        wr64(f.self_ + 8, (c * m12 + s * m22).to_bits());
        wr64(f.self_ + 16, (-s * m11 + c * m21).to_bits());
        wr64(f.self_ + 24, (-s * m12 + c * m22).to_bits());
    }
}
crate::swift_entry!(obuntu_fex_affine_rot_mut, body_affine_rotate_mut);

extern "C" fn body_affine_append_mut(f: &mut abi::Frame) {
    let o = f.arg(0);
    if f.self_ >= 0x1000 && o >= 0x1000 {
        let a = |i: u64| f64::from_bits(rd64(f.self_ + i * 8));
        let b = |i: u64| f64::from_bits(rd64(o + i * 8));
        let (a11, a12, a21, a22, atx, aty) = (a(0), a(1), a(2), a(3), a(4), a(5));
        let (b11, b12, b21, b22, btx, bty) = (b(0), b(1), b(2), b(3), b(4), b(5));
        wr64(f.self_, (a11 * b11 + a12 * b21).to_bits());
        wr64(f.self_ + 8, (a11 * b12 + a12 * b22).to_bits());
        wr64(f.self_ + 16, (a21 * b11 + a22 * b21).to_bits());
        wr64(f.self_ + 24, (a21 * b12 + a22 * b22).to_bits());
        wr64(f.self_ + 32, (atx * b11 + aty * b21 + btx).to_bits());
        wr64(f.self_ + 40, (atx * b12 + aty * b22 + bty).to_bits());
    }
}
crate::swift_entry!(obuntu_fex_affine_append_mut, body_affine_append_mut);

extern "C" fn body_indexset_eq(f: &mut abi::Frame) {
    let a = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) } else { 0 };
    let b = if f.arg(1) >= 0x1000 { rd64(f.arg(1)) } else { 0 };
    let eq = if a == b { 1 } else if a != 0 && b != 0 { (unsafe { objc::msg_send(a, "isEqual:", &[b]) } != 0) as u64 } else { 0 };
    f.ret1(eq);
}
crate::swift_entry!(obuntu_fex_indexset_eq, body_indexset_eq);

extern "C" fn body_indexpath_desc(f: &mut abi::Frame) {
    let (w0, w1) = stdlib::rust_to_string("IndexPath");
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_fex_indexpath_desc, body_indexpath_desc);

extern "C" fn body_indexpath_lt(f: &mut abi::Frame) {
    let a = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) } else { 0 };
    let b = if f.arg(1) >= 0x1000 { rd64(f.arg(1)) } else { 0 };
    f.ret1((a < b) as u64);
}
crate::swift_entry!(obuntu_fex_indexpath_lt, body_indexpath_lt);

extern "C" fn body_indexpath_ge(f: &mut abi::Frame) {
    let a = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) } else { 0 };
    let b = if f.arg(1) >= 0x1000 { rd64(f.arg(1)) } else { 0 };
    f.ret1((a >= b) as u64);
}
crate::swift_entry!(obuntu_fex_indexpath_ge, body_indexpath_ge);

extern "C" fn body_charset_from_ns(f: &mut abi::Frame) {
    let ns = f.arg(0);
    if f.indirect >= 0x1000 {
        let obj = if ns != 0 { super::interop::objc_retain(ns) } else { 0 };
        wr64(f.indirect, obj);
    }
}
crate::swift_entry!(obuntu_fex_charset_from_ns, body_charset_from_ns);

extern "C" fn body_str_hash(f: &mut abi::Frame) {
    let (w0, w1) = if f.self_ >= 0x1000 { (rd64(f.self_), rd64(f.self_ + 8)) } else { (f.arg(0), f.arg(1)) };
    let s = stdlib::string_to_rust(w0, w1);
    let mut h: u64 = 14695981039346656037;
    for b in s.as_bytes() { h ^= *b as u64; h = h.wrapping_mul(1099511628211); }
    f.ret1(h);
}
crate::swift_entry!(obuntu_fex_str_hash, body_str_hash);

extern "C" fn body_ns_appending_format(f: &mut abi::Frame) {
    let this = f.self_;
    let fmt = f.arg(0);
    if this != 0 && fmt != 0 {
        let r = unsafe { objc::msg_send(this, "stringByAppendingString:", &[fmt]) };
        f.ret1(r);
    } else {
        f.ret1(this);
    }
}
crate::swift_entry!(obuntu_fex_ns_appending_format, body_ns_appending_format);

extern "C" fn body_sched_now(f: &mut abi::Frame) {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64() - 978307200.0)
        .unwrap_or(0.0);
    f.fret[0] = secs.to_bits();
    f.ret1(secs.to_bits());
}
crate::swift_entry!(obuntu_fex_sched_now, body_sched_now);

extern "C" fn body_sched_run_action(f: &mut abi::Frame) {
    // Run Combine Scheduler closure (scan for fn_ptr, ctx)
    let (act_fn, act_ctx) = (f.arg(1), f.arg(2));
    if act_fn >= 0x1000 {
        let mut c = abi::SwiftCall { func: act_fn, self_: act_ctx, ..Default::default() };
        abi::invoke(&mut c);
    }
    f.ret1(0);
}
crate::swift_entry!(obuntu_fex_sched_run, body_sched_run_action);

extern "C" fn body_coro_noop_resume(f: &mut abi::Frame) {
    let _ = f;
}
crate::swift_entry!(obuntu_fex_coro_resume, body_coro_noop_resume);

extern "C" fn body_coro_modify_zero(f: &mut abi::Frame) {
    static BUF: [u64; 4] = [0; 4];
    f.ret2(crate::entry_addr!(obuntu_fex_coro_resume), BUF.as_ptr() as u64);
}
crate::swift_entry!(obuntu_fex_coro_modify_zero, body_coro_modify_zero);

pub fn resolve(name: &str) -> Option<u64> {
    let hit = match name {
        "_$s10Foundation4DataV11DeallocatorO13virtualMemoryyA2EmFWC" => &DEALLOC_TAG_VM as *const u32 as u64,
        "_$s10Foundation4DataV11DeallocatorO5unmapyA2EmFWC" => &DEALLOC_TAG_UNMAP as *const u32 as u64,
        "_$s10Foundation4DataV11DeallocatorO4freeyA2EmFWC" => &DEALLOC_TAG_FREE as *const u32 as u64,
        "_$s10Foundation4DataV11DeallocatorO4noneyA2EmFWC" => &DEALLOC_TAG_NONE as *const u32 as u64,
        "_$s10Foundation4DataV11DeallocatorO6customyAEySv_SitccAEmFWC" => &DEALLOC_TAG_CUSTOM as *const u32 as u64,
        "_$s10Foundation4DataV11DeallocatorO12_deallocatoryySv_Sitcvg" => {
            crate::entry_addr!(obuntu_data_deallocator_get)
        }
        "_$s10Foundation4DataV15_RepresentationOyACSnySiGcig" => crate::entry_addr!(obuntu_data_repr_subrange),
        "_$s10Foundation4DataV15_RepresentationOys5UInt8VSicig" => crate::entry_addr!(obuntu_data_repr_byte_at),
        "_$s10Foundation4DataV15_RepresentationOyAESWcfC" => crate::entry_addr!(obuntu_data_repr_init_buf),
        "_$s10Foundation4DataV15_RepresentationO6append10contentsOfySW_tF" => crate::entry_addr!(obuntu_data_repr_append),
        "_$s10Foundation4DataV15_RepresentationO5countSivs" => crate::entry_addr!(obuntu_data_repr_set_count),
        "_$s10Foundation4DataV15_RepresentationO15replaceSubrange_4with5countySnySiG_SVSgSitF" => {
            crate::entry_addr!(obuntu_data_repr_replace)
        }
        "_$s10Foundation4DataV15_RepresentationO10resetBytes2inySnySiG_tF" => crate::entry_addr!(obuntu_data_repr_reset),
        "_$s10Foundation4DataV15_RepresentationO22withUnsafeMutableBytesyxxSwKXEKlF" => {
            crate::entry_addr!(obuntu_data_repr_with_mut_bytes)
        }
        "_$s10Foundation4DataV13_copyContents12initializingAC8IteratorV_SitSrys5UInt8VG_tF" => {
            crate::entry_addr!(obuntu_data_copy_contents)
        }
        "_$s10Foundation4DataV8IteratorV_2atAeC_SitcfC" => crate::entry_addr!(obuntu_data_iter_init),
        "_$s10Foundation4DataV8IteratorV4nexts5UInt8VSgyF" => crate::entry_addr!(obuntu_data_iter_next),
        // ---- CocoaError / URLError / POSIXError / MachError / Bridged Errors ----
        "_$s10Foundation10CocoaErrorV4CodeV13userCancelledAEvgZ" => crate::entry_addr!(obuntu_fex_cocoa_user_cancelled),
        "_$s10Foundation10CocoaErrorV14fileNoSuchFileAC4CodeVvgZ"
        | "_$s10Foundation10CocoaErrorV4CodeV14fileNoSuchFileAEvgZ" => crate::entry_addr!(obuntu_fex_cocoa_file_no_such),
        "_$s10Foundation10CocoaErrorV18fileReadNoSuchFileAC4CodeVvgZ"
        | "_$s10Foundation10CocoaErrorV4CodeV18fileReadNoSuchFileAEvgZ" => crate::entry_addr!(obuntu_fex_cocoa_file_read_no_such),
        "_$s10Foundation10CocoaErrorV4CodeV23fileReadInvalidFileNameAEvgZ" => crate::entry_addr!(obuntu_fex_cocoa_file_read_invalid_name),
        "_$s10Foundation10CocoaErrorV19fileWriteFileExistsAC4CodeVvgZ"
        | "_$s10Foundation10CocoaErrorV4CodeV19fileWriteFileExistsAEvgZ" => crate::entry_addr!(obuntu_fex_cocoa_file_write_exists),
        "_$s10Foundation10CocoaErrorV4CodeV19fileReadCorruptFileAEvgZ" => crate::entry_addr!(obuntu_fex_cocoa_file_read_corrupt),
        "_$s10Foundation10CocoaErrorV4CodeV17coderInvalidValueAEvgZ" => crate::entry_addr!(obuntu_fex_cocoa_coder_invalid_value),
        "_$s10Foundation10CocoaErrorV4CodeV25userActivityHandoffFailedAEvgZ" => crate::entry_addr!(obuntu_fex_cocoa_handoff_failed),
        "_$s10Foundation10CocoaErrorV5error_8userInfo3urls0C0_pAC4CodeV_SDys11AnyHashableVypGSgAA3URLVSgtFZ" => crate::entry_addr!(obuntu_fex_cocoa_make_err),
        "_$s10Foundation8URLErrorV11errorDomainSSvgZ" => crate::entry_addr!(obuntu_fex_url_error_domain),
        "_$s10Foundation8URLErrorV9cancelledAC4CodeVvgZ" => crate::entry_addr!(obuntu_fex_url_cancelled),
        "_$s10Foundation8URLErrorV6badURLAC4CodeVvgZ"
        | "_$s10Foundation8URLErrorV4CodeV6badURLAEvgZ" => crate::entry_addr!(obuntu_fex_url_bad_url),
        "_$s10Foundation4DataV10LargeSliceV6append10contentsOfySW_tF"
        | "_$s10Foundation4DataV11InlineSliceV6append10contentsOfySW_tF" => crate::entry_addr!(obuntu_data_repr_append),
        "_$s10Foundation4DataV11descriptionSSvg" => crate::entry_addr!(obuntu_fex_data_desc),
        "_$s10Foundation4DataV34_conditionallyBridgeFromObjectiveC_6resultSbSo6NSDataC_ACSgztFZ" => crate::entry_addr!(obuntu_fex_data_cond_bridge),
        "_$sSd10FoundationE34_conditionallyBridgeFromObjectiveC_6resultSbSo8NSNumberC_SdSgztFZ" => crate::entry_addr!(obuntu_fex_double_cond_bridge),
        "_$ss6UInt32V10FoundationE19_bridgeToObjectiveCSo8NSNumberCyF" => crate::entry_addr!(obuntu_fex_u32_bridge_nsnum),
        "_$s10Foundation15AffineTransformVACycfC"
        | "_$s10Foundation15AffineTransformV8identityACvgZ" => crate::entry_addr!(obuntu_fex_affine_id),
        "_$s10Foundation15AffineTransformV14translationByX3byYAC12CoreGraphics7CGFloatV_AHtcfC" => crate::entry_addr!(obuntu_fex_affine_trans_init),
        "_$s10Foundation15AffineTransformV8scaleByX3byYAC12CoreGraphics7CGFloatV_AHtcfC" => crate::entry_addr!(obuntu_fex_affine_scale_init),
        "_$s10Foundation15AffineTransformV5scaleyy12CoreGraphics7CGFloatVF" => crate::entry_addr!(obuntu_fex_affine_scale_mut),
        "_$s10Foundation15AffineTransformV9translate1x1yy12CoreGraphics7CGFloatV_AItF" => crate::entry_addr!(obuntu_fex_affine_trans_mut),
        "_$s10Foundation15AffineTransformV6rotate9byDegreesy12CoreGraphics7CGFloatV_tF" => crate::entry_addr!(obuntu_fex_affine_rot_mut),
        "_$s10Foundation15AffineTransformV6appendyyACF" => crate::entry_addr!(obuntu_fex_affine_append_mut),
        "_$s10Foundation8IndexSetV2eeoiySbAC_ACtFZ" => crate::entry_addr!(obuntu_fex_indexset_eq),
        "_$s10Foundation9IndexPathV16debugDescriptionSSvg" => crate::entry_addr!(obuntu_fex_indexpath_desc),
        "_$s10Foundation9IndexPathV1loiySbAC_ACtFZ" => crate::entry_addr!(obuntu_fex_indexpath_lt),
        "_$s10Foundation9IndexPathV2geoiySbAC_ACtFZ" => crate::entry_addr!(obuntu_fex_indexpath_ge),
        "_$s10Foundation12CharacterSetV36_unconditionallyBridgeFromObjectiveCyACSo011NSCharacterC0CSgFZ" => crate::entry_addr!(obuntu_fex_charset_from_ns),
        "_$sSy10FoundationE4hashSivg" => crate::entry_addr!(obuntu_fex_str_hash),
        "_$sSo8NSStringC10FoundationE15appendingFormatyA2B_s7CVarArg_pdtF" => crate::entry_addr!(obuntu_fex_ns_appending_format),
        "_$s10Foundation10URLRequestV8httpBodyAA4DataVSgvM"
        | "_$s10Foundation11JSONEncoderC16outputFormattingAC06OutputD0VvMTj" => crate::entry_addr!(obuntu_fex_coro_modify_zero),
        "_$sSo16NSOperationQueueC10FoundationE3nowAbCE17SchedulerTimeTypeVvg"
        | "_$sSo9NSRunLoopC10FoundationE3nowAbCE17SchedulerTimeTypeVvg" => crate::entry_addr!(obuntu_fex_sched_now),
        "_$sSo16NSOperationQueueC10FoundationE8schedule7options_yAbCE16SchedulerOptionsVSg_yyctF"
        | "_$sSo9NSRunLoopC10FoundationE8schedule7options_yAbCE16SchedulerOptionsVSg_yyctF" => crate::entry_addr!(obuntu_fex_sched_run),
        "_$s10Foundation13ParseStrategyPA2A4DateV18ISO8601FormatStyleVRszrlE7iso8601AGvgZ"
        | "_$s10Foundation4DateV18ISO8601FormatStyleV13timeSeparatoryA2E04TimeG0OF"
        | "_$s10Foundation8IndexSetV9rangeViewAC05RangeE0Vvg"
        | "_$s10Foundation9IndexPathV4hash4intoys6HasherVz_tF"
        | "_$s10Foundation12CharacterSetV6insertySb8inserted_s7UnicodeO6ScalarV17memberAfterInserttAIF"
        | "_$s10Foundation17URLResourceValuesV17contentAccessDateAA0F0VSgvg"
        | "_$s10Foundation27_KeyValueCodingAndObservingPAAE010willChangeC03forys0B4PathCyxqd__Gn_tlF"
        | "_$s10Foundation27_KeyValueCodingAndObservingPAAE09didChangeC03forys0B4PathCyxqd__Gn_tlF"
        | "_$sSD10FoundationE26_forceBridgeFromObjectiveC_6resultySo12NSDictionaryC_SDyxq_GSgztFZ"
        | "_$sSa10FoundationE26_forceBridgeFromObjectiveC_6resultySo7NSArrayC_SayxGSgztFZ"
        | "_$sSh10FoundationE34_conditionallyBridgeFromObjectiveC_6resultSbSo5NSSetC_ShyxGSgztFZ"
        | "_$sSo12NSDictionaryC10FoundationE12makeIteratorAbCE0D0CyF"
        | "_$sSo12NSDictionaryC10FoundationE8IteratorC4nextyp3key_yp5valuetSgyF"
        | "_$sSo12NSExpressionC10FoundationE10forKeyPathABs0dE0Cyxq_G_tcr0_lufC"
        | "_$sSo5NSSetC10FoundationE12arrayLiteralABypd_tcfC"
        | "_$sSo9NSScannerC10FoundationE18scanUpToCharacters4fromSSSgAC12CharacterSetV_tF"
        | "_$sSM10FoundationSkRzrlE4sort5usingyqd___tAA14SortComparatorRd__8ComparedQyd__7ElementSTRtzlF"
        | "_$sSy10FoundationE19enumerateSubstrings2in7options_yqd___So26NSStringEnumerationOptionsVySSSg_SnySS5IndexVGAJSbztctSXRd__AI5BoundRtd__lF"
        | "_$sSo16NSOperationQueueC10FoundationE16minimumToleranceAbCE17SchedulerTimeTypeV6StrideVvg"
        | "_$sSo16NSOperationQueueC10FoundationE17SchedulerTimeTypeVyAeC4DateVcfC"
        | "_$sSo16NSOperationQueueC10FoundationE8schedule5after8interval9tolerance7options_7Combine11Cancellable_pAbCE17SchedulerTimeTypeV_AL6StrideVAnbCE0K7OptionsVSgyyctF"
        | "_$sSo16NSOperationQueueC10FoundationE8schedule5after9tolerance7options_yAbCE17SchedulerTimeTypeV_AI6StrideVAbCE0H7OptionsVSgyyctF"
        | "_$sSo9NSRunLoopC10FoundationE16minimumToleranceAbCE17SchedulerTimeTypeV6StrideVvg"
        | "_$sSo9NSRunLoopC10FoundationE17SchedulerTimeTypeVyAeC4DateVcfC"
        | "_$sSo9NSRunLoopC10FoundationE8schedule5after8interval9tolerance7options_7Combine11Cancellable_pAbCE17SchedulerTimeTypeV_AL6StrideVAnbCE0K7OptionsVSgyyctF"
        | "_$sSo9NSRunLoopC10FoundationE8schedule5after9tolerance7options_yAbCE17SchedulerTimeTypeV_AI6StrideVAbCE0H7OptionsVSgyyctF" => {
            crate::entry_addr!(obuntu_fex_zero)
        }
        "_$s10Foundation8URLErrorV4CodeV8timedOutAEvgZ" => crate::entry_addr!(obuntu_fex_url_timed_out),
        "_$s10Foundation8URLErrorV4CodeV14unsupportedURLAEvgZ" => crate::entry_addr!(obuntu_fex_url_unsupported),
        "_$s10Foundation8URLErrorV4CodeV14cannotFindHostAEvgZ" => crate::entry_addr!(obuntu_fex_url_cannot_find_host),
        "_$s10Foundation8URLErrorV4CodeV19cannotConnectToHostAEvgZ" => crate::entry_addr!(obuntu_fex_url_cannot_connect),
        "_$s10Foundation8URLErrorV21networkConnectionLostAC4CodeVvgZ"
        | "_$s10Foundation8URLErrorV4CodeV21networkConnectionLostAEvgZ" => crate::entry_addr!(obuntu_fex_url_conn_lost),
        "_$s10Foundation8URLErrorV4CodeV15dnsLookupFailedAEvgZ" => crate::entry_addr!(obuntu_fex_url_dns_failed),
        "_$s10Foundation8URLErrorV4CodeV19resourceUnavailableAEvgZ" => crate::entry_addr!(obuntu_fex_url_res_unavail),
        "_$s10Foundation8URLErrorV22notConnectedToInternetAC4CodeVvgZ"
        | "_$s10Foundation8URLErrorV4CodeV22notConnectedToInternetAEvgZ" => crate::entry_addr!(obuntu_fex_url_not_connected),
        "_$s10Foundation8URLErrorV4CodeV17badServerResponseAEvgZ" => crate::entry_addr!(obuntu_fex_url_bad_resp),
        "_$s10Foundation8URLErrorV4CodeV23internationalRoamingOffAEvgZ" => crate::entry_addr!(obuntu_fex_url_roaming_off),
        "_$s10Foundation8URLErrorV4CodeV12callIsActiveAEvgZ" => crate::entry_addr!(obuntu_fex_url_call_active),
        "_$s10Foundation8URLErrorV4CodeV14dataNotAllowedAEvgZ" => crate::entry_addr!(obuntu_fex_url_data_not_allowed),
        "_$s10Foundation8URLErrorV4CodeV16fileDoesNotExistAEvgZ" => crate::entry_addr!(obuntu_fex_url_file_missing),
        "_$s10Foundation8URLErrorV4CodeV16cannotCreateFileAEvgZ" => crate::entry_addr!(obuntu_fex_url_cannot_create_file),
        "_$s10Foundation10CocoaErrorV4CodeV8rawValueSivg"
        | "_$s10Foundation8URLErrorV4CodeV8rawValueSivg"
        | "_$s10Foundation10CocoaErrorV03_nsC0So7NSErrorCvg"
        | "_$s10Foundation10POSIXErrorV8_nsErrorSo7NSErrorCvg"
        | "_$s10Foundation8URLErrorV8_nsErrorSo7NSErrorCvg"
        | "_$s10Foundation9MachErrorV03_nsC0So7NSErrorCvg"
        | "_$s10Foundation21_BridgedStoredNSErrorPAAE012_getEmbeddedD0yXlSgyF" => crate::entry_addr!(obuntu_fex_identity_self),
        "_$s10Foundation8URLErrorV4CodeV8rawValueAESi_tcfC" => crate::entry_addr!(obuntu_fex_identity_arg0),
        "_$s10Foundation21_BridgedStoredNSErrorPAAE4code4CodeQzvg"
        | "_$s10Foundation21_BridgedStoredNSErrorPAAE9errorCodeSivg"
        | "_$s10Foundation13CustomNSErrorPAAE9errorCodeSivg" => crate::entry_addr!(obuntu_fex_nserror_code),
        "_$s10Foundation13CustomNSErrorPAAE11errorDomainSSvgZ" => crate::entry_addr!(obuntu_fex_nserror_domain),
        "_$s10Foundation13CustomNSErrorPAAE13errorUserInfoSDySSypGvg"
        | "_$s10Foundation21_BridgedStoredNSErrorPAAE13errorUserInfoSDySSypGvg" => crate::entry_addr!(obuntu_fex_empty_dict),
        "_$s10Foundation21_BridgedStoredNSErrorPAAE08_bridgedD0xSgSo0D0C_tcfC"
        | "_$s10Foundation21_BridgedStoredNSErrorPAAE_8userInfox4CodeQz_SDySSypGtcfC" => crate::entry_addr!(obuntu_fex_bridged_err_init),
        "_$s10Foundation21_BridgedStoredNSErrorPAAE2eeoiySbx_xtFZ" => crate::entry_addr!(obuntu_fex_bridged_err_eq),
        "_$s10Foundation21_BridgedStoredNSErrorPAAE4hash4intoys6HasherVz_tF"
        | "_$s10Foundation9SortOrderO4hash4intoys6HasherVz_tF" => crate::entry_addr!(obuntu_fex_noop),
        "_$s10Foundation18_ErrorCodeProtocolPAAE2teoiySbx_s0B0_ptFZ" => crate::entry_addr!(obuntu_fex_err_pattern_match),
        "_$s10Foundation14LocalizedErrorPAAE10helpAnchorSSSgvg"
        | "_$s10Foundation14LocalizedErrorPAAE13failureReasonSSSgvg"
        | "_$s10Foundation14LocalizedErrorPAAE16errorDescriptionSSSgvg"
        | "_$s10Foundation14LocalizedErrorPAAE18recoverySuggestionSSSgvg" => crate::entry_addr!(obuntu_fex_nil_str),
        "_$s10Foundation8URLErrorV24networkUnavailableReasonAC07NetworkdE0OSgvg" => crate::entry_addr!(obuntu_fex_opt_none),

        // ---- DateComponents / DateInterval ----
        "_$s10Foundation14DateComponentsV4yearSiSgvg" => crate::entry_addr!(obuntu_fex_dc_get_year),
        "_$s10Foundation14DateComponentsV5monthSiSgvg" => crate::entry_addr!(obuntu_fex_dc_get_month),
        "_$s10Foundation14DateComponentsV3daySiSgvg" => crate::entry_addr!(obuntu_fex_dc_get_day),
        "_$s10Foundation14DateComponentsV4hourSiSgvg" => crate::entry_addr!(obuntu_fex_dc_get_hour),
        "_$s10Foundation14DateComponentsV6minuteSiSgvg" => crate::entry_addr!(obuntu_fex_dc_get_minute),
        "_$s10Foundation14DateComponentsV6secondSiSgvg" => crate::entry_addr!(obuntu_fex_dc_get_second),
        "_$s10Foundation14DateComponentsV7weekdaySiSgvg" => crate::entry_addr!(obuntu_fex_dc_get_weekday),
        "_$s10Foundation14DateComponentsV4yearSiSgvs" => crate::entry_addr!(obuntu_fex_dc_set_year),
        "_$s10Foundation14DateComponentsV5monthSiSgvs" => crate::entry_addr!(obuntu_fex_dc_set_month),
        "_$s10Foundation14DateComponentsV3daySiSgvs" => crate::entry_addr!(obuntu_fex_dc_set_day),
        "_$s10Foundation14DateComponentsV4hourSiSgvs" => crate::entry_addr!(obuntu_fex_dc_set_hour),
        "_$s10Foundation14DateComponentsV6minuteSiSgvs" => crate::entry_addr!(obuntu_fex_dc_set_minute),
        "_$s10Foundation14DateComponentsV6secondSiSgvs" => crate::entry_addr!(obuntu_fex_dc_set_second),
        "_$s10Foundation14DateComponentsV8timeZoneAA04TimeE0VSgvs" => crate::entry_addr!(obuntu_fex_dc_set_tz),
        "_$s10Foundation14DateComponentsV4dateAA0B0VSgvg" => crate::entry_addr!(obuntu_fex_dc_date),
        "_$s10Foundation14DateComponentsV19_bridgeToObjectiveCSo06NSDateC0CyF" => crate::entry_addr!(obuntu_fex_dc_bridge_objc),
        "_$s10Foundation14DateComponentsV2eeoiySbAC_ACtFZ"
        | "_$s10Foundation9SortOrderO2eeoiySbAC_ACtFZ" => crate::entry_addr!(obuntu_fex_bridged_err_eq),
        "_$s10Foundation12DateIntervalVACycfC"
        | "_$s10Foundation12DateIntervalV36_unconditionallyBridgeFromObjectiveCyACSo06NSDateC0CSgFZ" => crate::entry_addr!(obuntu_fex_di_init),
        "_$s10Foundation12DateIntervalV5startAA0B0Vvg" => crate::entry_addr!(obuntu_fex_di_start),
        "_$s10Foundation12DateIntervalV8durationSdvg" => crate::entry_addr!(obuntu_fex_di_dur),
        "_$s10Foundation12DateIntervalV3endAA0B0Vvg" => crate::entry_addr!(obuntu_fex_di_end),

        // ---- AttributedString / AttributeContainer / LocalizedStringResource ----
        "_$s10Foundation16AttributedStringVACycfC" => crate::entry_addr!(obuntu_fex_attrstr_empty),
        "_$s10Foundation16AttributedStringV13stringLiteralACSS_tcfC"
        | "_$s10Foundation16AttributedStringV_10attributesACSS_AA18AttributeContainerVtcfC"
        | "_$s10Foundation16AttributedStringV8markdown7options7baseURLACSS_AC22MarkdownParsingOptionsVAA0G0VSgtKcfC"
        | "_$s10Foundation16AttributedStringV9localized7options5table6bundle6locale7commentACSSAAE17LocalizationValueV_AC17FormattingOptionsVSSSgSo8NSBundleCSgAA6LocaleVSgs06StaticC0VSgtcfC" => crate::entry_addr!(obuntu_fex_attrstr_from_str),
        "_$s10Foundation16AttributedStringVyACSo012NSAttributedC0CcfC"
        | "_$s10Foundation16AttributedStringV_9includingACSo012NSAttributedC0C_s7KeyPathCyAA15AttributeScopesOxmGtKcAA0H5ScopeRzlufC" => crate::entry_addr!(obuntu_fex_attrstr_from_ns),
        "_$sSo18NSAttributedStringC10FoundationEyAbC010AttributedB0VcfC"
        | "_$sSo18NSAttributedStringC10FoundationE_9includingAbC010AttributedB0V_s7KeyPathCyAC15AttributeScopesOxmGtKcAC0H5ScopeRzlufC" => crate::entry_addr!(obuntu_fex_nsattrstr_from_swift),
        "_$s10Foundation16AttributedStringV10charactersAC13CharacterViewVvg"
        | "_$s10Foundation19AttributedSubstringV10charactersAA0B6StringV13CharacterViewVvg" => crate::entry_addr!(obuntu_fex_attrstr_chars),
        "_$s10Foundation16AttributedStringV13CharacterViewV6_countSivg" => crate::entry_addr!(obuntu_fex_attrstr_count),
        "_$s10Foundation16AttributedStringV1poiyA2C_ACtFZ" => crate::entry_addr!(obuntu_fex_attrstr_concat),
        "_$s10Foundation16AttributedStringV2peoiyyACz_ACtFZ"
        | "_$s10Foundation16AttributedStringV6appendyyxAA0bC8ProtocolRzlF" => crate::entry_addr!(obuntu_fex_attrstr_append),
        "_$s10Foundation16AttributedStringV2eeoiySbAC_ACtFZ" => crate::entry_addr!(obuntu_fex_attrstr_eq),
        "_$s10Foundation16AttributedStringV10startIndexAC0E0Vvg" => crate::entry_addr!(obuntu_fex_attrstr_start_idx),
        "_$s10Foundation16AttributedStringV8endIndexAC0E0Vvg" => crate::entry_addr!(obuntu_fex_attrstr_end_idx),
        "_$s10Foundation23LocalizedStringResourceV13stringLiteralACSS_tcfC"
        | "_$s10Foundation23LocalizedStringResourceV_5table6locale6bundle7commentACSSAAE17LocalizationValueV_SSSgAA6LocaleVAC17BundleDescriptionOs06StaticC0VSgtcfC" => crate::entry_addr!(obuntu_fex_loc_str_res_init),

        // ---- URLResourceValues ----
        "_$s10Foundation17URLResourceValuesVACycfC" => crate::entry_addr!(obuntu_fex_urv_init),
        "_$s10Foundation3URLV14resourceValues7forKeysAA011URLResourceD0VShySo16NSURLResourceKeyaG_tKF" => crate::entry_addr!(obuntu_fex_url_res_vals),
        "_$s10Foundation17URLResourceValuesV11isDirectorySbSgvg" => crate::entry_addr!(obuntu_fex_urv_is_dir),
        "_$s10Foundation17URLResourceValuesV13isRegularFileSbSgvg" => crate::entry_addr!(obuntu_fex_urv_is_reg),
        "_$s10Foundation17URLResourceValuesV14isSymbolicLinkSbSgvg" => crate::entry_addr!(obuntu_fex_urv_is_sym),
        "_$s10Foundation17URLResourceValuesV8fileSizeSiSgvg" => crate::entry_addr!(obuntu_fex_urv_file_size),
        "_$s10Foundation17URLResourceValuesV23contentModificationDateAA0F0VSgvg" => crate::entry_addr!(obuntu_fex_urv_mtime),
        "_$s10Foundation17URLResourceValuesV12creationDateAA0E0VSgvg" => crate::entry_addr!(obuntu_fex_urv_ctime),
        "_$s10Foundation17URLResourceValuesV13localizedNameSSSgvg" => crate::entry_addr!(obuntu_fex_urv_name),

        // ---- IndexSet & IndexPath ----
        "_$s10Foundation8IndexSetV10integersInACSnySiG_tcfC"
        | "_$s10Foundation8IndexSetV10integersInACx_tcSXRzSi5BoundRtzlufC" => crate::entry_addr!(obuntu_fex_iset_init_range),
        "_$s10Foundation8IndexSetV7integerACSi_tcfC" => crate::entry_addr!(obuntu_fex_iset_init_int),
        "_$s10Foundation8IndexSetV5countSivg" => crate::entry_addr!(obuntu_fex_iset_count),
        "_$s10Foundation8IndexSetV5firstSiSgvg" => crate::entry_addr!(obuntu_fex_iset_first),
        "_$s10Foundation8IndexSetV10intersects10integersInSbSnySiG_tF" => crate::entry_addr!(obuntu_fex_iset_intersects),
        "_$s10Foundation8IndexSetV6insert10integersInySnySiG_tF" => crate::entry_addr!(obuntu_fex_iset_insert_range),
        "_$s10Foundation8IndexSetV6removeySiSgSiF" => crate::entry_addr!(obuntu_fex_iset_remove),
        "_$s10Foundation8IndexSetV19_bridgeToObjectiveCSo07NSIndexC0CyF" => crate::entry_addr!(obuntu_fex_iset_bridge_objc),
        "_$s10Foundation9IndexPathV19_bridgeToObjectiveCSo07NSIndexC0CyF" => crate::entry_addr!(obuntu_fex_ipath_bridge_objc),
        "_$s10Foundation9IndexPathV6AppKitE4itemSivM"
        | "_$s10Foundation13URLComponentsV4pathSSvM"
        | "_$s10Foundation16AttributedStringV13dynamicMemberAA24ScopedAttributeContainerVyxGs7KeyPathCyAA0G6ScopesOxmG_tcAA0G5ScopeRzluiM"
        | "_$s10Foundation16AttributedStringVyAA0B9SubstringVxcSXRzAC5IndexV5BoundRtzluiM"
        | "_$s10Foundation18AttributeContainerV13dynamicMemberAA06ScopedbC0VyxGs7KeyPathCyAA0B6ScopesOxmG_tcAA0B5ScopeRzluiM"
        | "_$s10Foundation19AttributedSubstringV13dynamicMemberAA24ScopedAttributeContainerVyxGs7KeyPathCyAA0G6ScopesOxmG_tcAA0G5ScopeRzluiM"
        | "_$sSo6NSViewC6AppKitE12InvalidatingV18_enclosingInstance7wrapped7storagexqd___s24ReferenceWritableKeyPathCyqd__xGAJyqd__AEy_xq_GGtcABRbd__luiMZ" => crate::entry_addr!(obuntu_fex_modify_self),

        // ---- Measurement / Format / Parse / PersonNameComponents / Locale / NSLog ----
        "_$s10Foundation11MeasurementV5value4unitACyxGSd_xtcfC" => crate::entry_addr!(obuntu_fex_meas_init),
        "_$s10Foundation11MeasurementV5valueSdvg" => crate::entry_addr!(obuntu_fex_meas_val),
        "_$s10Foundation18IntegerFormatStyleV6formatySSxF" => crate::entry_addr!(obuntu_fex_fmt_int),
        "_$s10Foundation24FloatingPointFormatStyleV7PercentV6formatySSxF" => crate::entry_addr!(obuntu_fex_fmt_pct),
        "_$s10Foundation11MeasurementVAASo11NSDimensionCRbzrlE11FormatStyleV6formatySSACyxGF"
        | "_$sSo22NSMeasurementFormatterC10FoundationE6string4fromSSAC11MeasurementVyxG_tSo6NSUnitCRbzlF" => crate::entry_addr!(obuntu_fex_fmt_meas),
        "_$s10Foundation20IntegerParseStrategyV5parsey11FormatInputQzSSKF" => crate::entry_addr!(obuntu_fex_parse_int),
        "_$s10Foundation26FloatingPointParseStrategyV5parsey11FormatInputQzSSKF" => crate::entry_addr!(obuntu_fex_parse_fp),
        "_$s10Foundation20PersonNameComponentsVyACSSKcfC" => crate::entry_addr!(obuntu_fex_pnc_parse),
        "_$s10Foundation20PersonNameComponentsV05givenC0SSSgvg" => crate::entry_addr!(obuntu_fex_pnc_given),
        "_$s10Foundation20PersonNameComponentsV06familyC0SSSgvg" => crate::entry_addr!(obuntu_fex_pnc_family),
        "_$s10Foundation20PersonNameComponentsV9formattedSSyF" => crate::entry_addr!(obuntu_fex_pnc_fmt),
        "_$s10Foundation6LocaleV16decimalSeparatorSSSgvg" => crate::entry_addr!(obuntu_fex_locale_dec_sep),
        "_$s10Foundation6LocaleV10identifier_4fromSSAC14IdentifierTypeO_SStFZ" => crate::entry_addr!(obuntu_fex_locale_id_from),
        "_$s10Foundation5NSLogyySS_s7CVarArg_pdtF" => crate::entry_addr!(obuntu_fex_nslog),

        // ---- ObjC-Bridge: CMTime ----
        "_$sSo6CMTimea9CoreMediaE7seconds18preferredTimescaleABSd_s5Int32VtcfC" => crate::entry_addr!(obuntu_fex_cmtime_init_secs),
        "_$sSo6CMTimea9CoreMediaE7secondsSdvg" => crate::entry_addr!(obuntu_fex_cmtime_secs),
        "_$sSo6CMTimea9CoreMediaE7isValidSbvg" => crate::entry_addr!(obuntu_fex_cmtime_is_valid),
        "_$sSo6CMTimea9CoreMediaE12isIndefiniteSbvg" => crate::entry_addr!(obuntu_fex_cmtime_is_indef),
        "_$sSo6CMTimea9CoreMediaE1loiySbAB_ABtFZ" => crate::entry_addr!(obuntu_fex_cmtime_lt),
        "_$sSo6CMTimea9CoreMediaE2geoiySbAB_ABtFZ" => crate::entry_addr!(obuntu_fex_cmtime_ge),
        "_$sSo6CMTimea9CoreMediaE1poiyA2B_ABtFZ" => crate::entry_addr!(obuntu_fex_cmtime_add),
        "_$sSo6CMTimea9CoreMediaE1soiyA2B_ABtFZ" => crate::entry_addr!(obuntu_fex_cmtime_sub),

        // ---- ObjC-Bridge: CoreGraphics / AppKit / NSDictionary / NSRange / NSEvent.SpecialKey ----
        "_$sSo10CGColorRefa12CoreGraphicsE10componentsSayAC7CGFloatVGSgvg" => crate::entry_addr!(obuntu_fex_cgcolor_comps),
        "_$sSo12CGContextRefa12CoreGraphicsE4move2toySo7CGPointV_tF" => crate::entry_addr!(obuntu_fex_cgctx_move_to),
        "_$sSo12CGContextRefa12CoreGraphicsE7addLine2toySo7CGPointV_tF" => crate::entry_addr!(obuntu_fex_cgctx_add_line),
        "_$sSo12CGContextRefa12CoreGraphicsE8fillPath5usingyAC14CGPathFillRuleO_tF" => crate::entry_addr!(obuntu_fex_cgctx_fill_path),
        "_$sSo12CGContextRefa12CoreGraphicsE4draw_2in8byTilingySo07CGImageB0a_So6CGRectVSbtF" => crate::entry_addr!(obuntu_fex_cgctx_draw_img),
        "_$sSo12CGContextRefa12CoreGraphicsE4fillyySaySo6CGRectVGF" => crate::entry_addr!(obuntu_fex_cgctx_fill_rects),
        "_$sSo16CGMutablePathRefa12CoreGraphicsE8addCurve2to8control18control29transformySo7CGPointV_A2JSo17CGAffineTransformVtF" => crate::entry_addr!(obuntu_fex_cgpath_add_curve),
        "_$sSo16CGMutablePathRefa12CoreGraphicsE8addLines7between9transformySaySo7CGPointVG_So17CGAffineTransformVtF" => crate::entry_addr!(obuntu_fex_cgpath_add_lines),
        "_$sSo9CGPathRefa12CoreGraphicsE10normalized5usingAbC0A8FillRuleO_tF"
        | "_$sSo9CGPathRefa12CoreGraphicsE11subtracting_5usingA2B_AC0A8FillRuleOtF"
        | "_$sSo9CGPathRefa12CoreGraphicsE5union_5usingA2B_AC0A8FillRuleOtF" => crate::entry_addr!(obuntu_fex_cgpath_clone),
        "_$sSo12NSDictionaryC10FoundationE17dictionaryLiteralAByp_yptd_tcfC" => crate::entry_addr!(obuntu_fex_nsdict_literal),
        "_$sSo7NSSoundC6AppKitE4beepyyFZ" => crate::entry_addr!(obuntu_fex_nssound_beep),
        "_$sSo8_NSRangeV10FoundationE_2inABx_q_tcSXRzSyR_SS5IndexV5BoundRtzr0_lufC"
        | "_$sSo8_NSRangeV10FoundationE_2inABx_q_tcSXRzAC24AttributedStringProtocolR_AC0dE0V5IndexV5BoundRtzr0_lufC" => crate::entry_addr!(obuntu_fex_nsrange_from_swift),
        "_$sSo7NSEventC6AppKitE10specialKeyAbCE07SpecialE0VSgvg" => crate::entry_addr!(obuntu_fex_nsevent_sk),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV7upArrowAEvgZ" => crate::entry_addr!(obuntu_fex_sk_up),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV9downArrowAEvgZ" => crate::entry_addr!(obuntu_fex_sk_down),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV9leftArrowAEvgZ" => crate::entry_addr!(obuntu_fex_sk_left),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV10rightArrowAEvgZ" => crate::entry_addr!(obuntu_fex_sk_right),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV13deleteForwardAEvgZ" => crate::entry_addr!(obuntu_fex_sk_delfwd),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV3tabAEvgZ" => crate::entry_addr!(obuntu_fex_sk_tab),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV7backTabAEvgZ" => crate::entry_addr!(obuntu_fex_sk_backtab),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV14carriageReturnAEvgZ" => crate::entry_addr!(obuntu_fex_sk_cr),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV6deleteAEvgZ" => crate::entry_addr!(obuntu_fex_sk_del),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV9backspaceAEvgZ" => crate::entry_addr!(obuntu_fex_sk_bs),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV2f1AEvgZ" => crate::entry_addr!(obuntu_fex_sk_f1),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV2f2AEvgZ" => crate::entry_addr!(obuntu_fex_sk_f2),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV2f3AEvgZ" => crate::entry_addr!(obuntu_fex_sk_f3),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV2f4AEvgZ" => crate::entry_addr!(obuntu_fex_sk_f4),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV2f5AEvgZ" => crate::entry_addr!(obuntu_fex_sk_f5),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV2f6AEvgZ" => crate::entry_addr!(obuntu_fex_sk_f6),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV2f7AEvgZ" => crate::entry_addr!(obuntu_fex_sk_f7),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV2f8AEvgZ" => crate::entry_addr!(obuntu_fex_sk_f8),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV2f9AEvgZ" => crate::entry_addr!(obuntu_fex_sk_f9),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV3f10AEvgZ" => crate::entry_addr!(obuntu_fex_sk_f10),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV3f11AEvgZ" => crate::entry_addr!(obuntu_fex_sk_f11),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV3f12AEvgZ" => crate::entry_addr!(obuntu_fex_sk_f12),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV3f13AEvgZ" => crate::entry_addr!(obuntu_fex_sk_f13),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV3f14AEvgZ" => crate::entry_addr!(obuntu_fex_sk_f14),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV3f15AEvgZ" => crate::entry_addr!(obuntu_fex_sk_f15),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV3f16AEvgZ" => crate::entry_addr!(obuntu_fex_sk_f16),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV3f17AEvgZ" => crate::entry_addr!(obuntu_fex_sk_f17),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV3f18AEvgZ" => crate::entry_addr!(obuntu_fex_sk_f18),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV3f19AEvgZ" => crate::entry_addr!(obuntu_fex_sk_f19),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV3f20AEvgZ" => crate::entry_addr!(obuntu_fex_sk_f20),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV3f21AEvgZ" => crate::entry_addr!(obuntu_fex_sk_f21),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV3f22AEvgZ" => crate::entry_addr!(obuntu_fex_sk_f22),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV3f23AEvgZ" => crate::entry_addr!(obuntu_fex_sk_f23),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV3f24AEvgZ" => crate::entry_addr!(obuntu_fex_sk_f24),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV3f25AEvgZ" => crate::entry_addr!(obuntu_fex_sk_f25),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV3f26AEvgZ" => crate::entry_addr!(obuntu_fex_sk_f26),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV3f27AEvgZ" => crate::entry_addr!(obuntu_fex_sk_f27),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV3f28AEvgZ" => crate::entry_addr!(obuntu_fex_sk_f28),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV3f29AEvgZ" => crate::entry_addr!(obuntu_fex_sk_f29),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV3f30AEvgZ" => crate::entry_addr!(obuntu_fex_sk_f30),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV3f31AEvgZ" => crate::entry_addr!(obuntu_fex_sk_f31),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV3f32AEvgZ" => crate::entry_addr!(obuntu_fex_sk_f32),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV3f33AEvgZ" => crate::entry_addr!(obuntu_fex_sk_f33),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV3f34AEvgZ" => crate::entry_addr!(obuntu_fex_sk_f34),
        "_$sSo7NSEventC6AppKitE10SpecialKeyV3f35AEvgZ" => crate::entry_addr!(obuntu_fex_sk_f35),

        // ---- Async ObjC Overlays (Metal, AppIntents, AVFoundation) ----
        "_$sSo16MTLCommandBufferP5MetalE9scheduledyyYaF"
        | "_$sSo17CSSearchableIndexC10AppIntentsE06deleteC8Entities6ofTypeyxm_tYaKAC13IndexedEntityRzlF"
        | "_$sSo20AVAssetExportSessionC12AVFoundationE6export2to2as9isolationy10Foundation3URLV_So10AVFileTypeaScA_pSgYitYaKF"
        | "_$sSo29AVAsynchronousKeyValueLoadingP12AVFoundationE4load_9isolationqd__AC15AVAsyncPropertyCyxqd__G_ScA_pSgYitYaKlF" => crate::entry_addr!(obuntu_fex_async_void),
        "_$sSo16MTLCommandBufferP5MetalE9scheduledyyYaFTu"
        | "_$sSo17CSSearchableIndexC10AppIntentsE06deleteC8Entities6ofTypeyxm_tYaKAC13IndexedEntityRzlFTu"
        | "_$sSo20AVAssetExportSessionC12AVFoundationE6export2to2as9isolationy10Foundation3URLV_So10AVFileTypeaScA_pSgYitYaKFTu"
        | "_$sSo29AVAsynchronousKeyValueLoadingP12AVFoundationE4load_9isolationqd__AC15AVAsyncPropertyCyxqd__G_ScA_pSgYitYaKlFTu" => fex_async_void_tu(),

        // ---- Remaining Foundation + ObjC-Bridge value/overlay helpers ----
        "_$s10Foundation10URLRequestV11cachePolicySo017NSURLRequestCacheD0Vvs"
        | "_$s10Foundation10URLRequestV14httpBodyStreamSo07NSInputE0CSgvs"
        | "_$s10Foundation10URLRequestV15timeoutIntervalSdvs"
        | "_$s10Foundation10URLRequestV19allHTTPHeaderFieldsSDyS2SGSgvg"
        | "_$s10Foundation10URLRequestV23httpShouldHandleCookiesSbvs"
        | "_$s10Foundation10URLRequestV23httpShouldUsePipeliningSbvs"
        | "_$s10Foundation10URLRequestV30allowsConstrainedNetworkAccessSbvs"
        | "_$s10Foundation11FormatStylePAAE11measurement5width5usage06numberbC0AA11MeasurementVAASo11NSDimensionCRbzrlEABVyqd___GAL9UnitWidthVyqd____G_AA0hbJ5UsageVyqd__GAA013FloatingPointbC0VySdGSgtAMRszAKRbd__lFZ"
        | "_$s10Foundation11MeasurementV36_unconditionallyBridgeFromObjectiveCyACyxGSo13NSMeasurementCSgFZ"
        | "_$s10Foundation11MeasurementVAASo11NSDimensionCRbzrlE11FormatStyleV2eeoiySbAGyx_G_AItFZ"
        | "_$s10Foundation11MeasurementVAASo11NSDimensionCRbzrlE11FormatStyleV9UnitWidthV6narrowAIyx__GvgZ"
        | "_$s10Foundation11MeasurementVAASo11NSDimensionCRbzrlE9converted2toACyxGx_tF"
        | "_$s10Foundation12CharacterSetV21punctuationCharactersACvgZ"
        | "_$s10Foundation12CharacterSetV7symbolsACvgZ"
        | "_$s10Foundation12CharacterSetVACycfC"
        | "_$s10Foundation12NotificationV19_bridgeToObjectiveCSo14NSNotificationCyF"
        | "_$s10Foundation12NotificationV4name6object8userInfoACSo18NSNotificationNamea_ypSgSDys11AnyHashableVypGSgtcfC"
        | "_$s10Foundation13ParseStrategyPA2A3URLVABVRszrlE3urlAFvgZ"
        | "_$s10Foundation13__DataStorageC12_deallocatorySv_SitcSgvg"
        | "_$s10Foundation14AttributeScopePAAE21decodingConfigurationAA0bc7CodableE0VvgZ"
        | "_$s10Foundation14AttributeScopePAAE21encodingConfigurationAA0bc7CodableE0VvgZ"
        | "_$s10Foundation15AffineTransformV19_bridgeToObjectiveCSo08NSAffineC0CyF"
        | "_$s10Foundation15AffineTransformV3m113m123m213m222tX2tYAC12CoreGraphics7CGFloatV_A5LtcfC"
        | "_$s10Foundation15AttributeScopesO0A10AttributesV18presentationIntentAE012PresentationfB0Ovg"
        | "_$s10Foundation15AttributeScopesO0A10AttributesV24inlinePresentationIntentAE06InlinefgB0Ovg"
        | "_$s10Foundation15AttributeScopesO0A10AttributesV4linkAE04LinkB0Ovg"
        | "_$s10Foundation15AttributeScopesO6AppKitE03appE0AcDE0dE10AttributesVmvg"
        | "_$s10Foundation15AttributeScopesO6AppKitE0dE10AttributesV14paragraphStyleAF09ParagraphhB0Ovg"
        | "_$s10Foundation15AttributeScopesO6AppKitE0dE10AttributesV14underlineColorAF09UnderlinehB0Ovg"
        | "_$s10Foundation15AttributeScopesO6AppKitE0dE10AttributesV14underlineStyleAF09UnderlinehB0Ovg"
        | "_$s10Foundation15AttributeScopesO6AppKitE0dE10AttributesV15foregroundColorAF010ForegroundhB0Ovg"
        | "_$s10Foundation15AttributeScopesO6AppKitE0dE10AttributesV18strikethroughStyleAF013StrikethroughhB0Ovg"
        | "_$s10Foundation15AttributeScopesO6AppKitE0dE10AttributesV4fontAF04FontB0Ovg"
        | "_$s10Foundation15AttributeScopesO6AppKitE0dE10AttributesV4kernAF04KernB0Ovg"
        | "_$s10Foundation15AttributeScopesO7SwiftUIE05swiftE0AcDE0D12UIAttributesVmvg"
        | "_$s10Foundation15AttributeScopesO7SwiftUIE0D12UIAttributesV14underlineStyleAF09UnderlinehB0Ovg"
        | "_$s10Foundation15AttributeScopesO7SwiftUIE0D12UIAttributesV15foregroundColorAF010ForegroundhB0Ovg"
        | "_$s10Foundation15AttributeScopesO7SwiftUIE0D12UIAttributesV4fontAF04FontB0Ovg"
        | "_$s10Foundation16AttributedStringV13CharacterViewVySJAC5IndexVcig"
        | "_$s10Foundation16AttributedStringV13setAttributesyyAA18AttributeContainerVF"
        | "_$s10Foundation16AttributedStringV14removeSubrangeyyxSXRzAC5IndexV5BoundRtzlF"
        | "_$s10Foundation16AttributedStringV15mergeAttributes_0D6PolicyyAA18AttributeContainerV_AC0g5MergeF0OtF"
        | "_$s10Foundation16AttributedStringV15replaceSubrange_4withyx_q_tSXRzAA0bC8ProtocolR_AC5IndexV5BoundRtzr0_lF"
        | "_$s10Foundation16AttributedStringV22MarkdownParsingOptionsV24allowsExtendedAttributes17interpretedSyntax13failurePolicy12languageCodeAESb_AE011InterpretedK0OAE07FailureM0OSSSgtcfC"
        | "_$s10Foundation16AttributedStringV22MarkdownSourcePositionV11startColumnSivg"
        | "_$s10Foundation16AttributedStringV22MarkdownSourcePositionV7endLineSivg"
        | "_$s10Foundation16AttributedStringV22MarkdownSourcePositionV9endColumnSivg"
        | "_$s10Foundation16AttributedStringV22MarkdownSourcePositionV9startLine0G6Column03endH00jI0AESi_S3itcfC"
        | "_$s10Foundation16AttributedStringV22MarkdownSourcePositionV9startLineSivg"
        | "_$s10Foundation16AttributedStringV22transformingAttributesyACs7KeyPathCyAA22AttributeDynamicLookupOxG_AFyAHq_GAFyAHq0_GAFyAHq1_GyAC06SingleH11TransformerVy_xGz_ANy_q_GzANy_q0_GzANy_q1_GztXEtAA0bcF0RzAaSR_AaSR0_AaSR1_r2_lF"
        | "_$s10Foundation16AttributedStringV22transformingAttributesyACs7KeyPathCyAA22AttributeDynamicLookupOxG_AFyAHq_GyAC06SingleH11TransformerVy_xGz_ALy_q_GztXEtAA0bcF0RzAaOR_r0_lF"
        | "_$s10Foundation16AttributedStringV22transformingAttributesyACs7KeyPathCyAA22AttributeDynamicLookupOxG_yAC06SingleH11TransformerVy_xGzXEtAA0bcF0RzlF"
        | "_$s10Foundation16AttributedStringV22transformingAttributesyACxm_yAC26SingleAttributeTransformerVy_xGzXEtAA0bC3KeyRzlF"
        | "_$s10Foundation16AttributedStringV26SingleAttributeTransformerV5value5ValueQzSgvg"
        | "_$s10Foundation16AttributedStringV26SingleAttributeTransformerV5value5ValueQzSgvs"
        | "_$s10Foundation16AttributedStringV4RunsV3RunV10attributesAA18AttributeContainerVvg"
        | "_$s10Foundation16AttributedStringV4RunsV3RunV13dynamicMember5ValueQzSgs7KeyPathCyAA22AttributeDynamicLookupOxG_tcAA0bcI0Rzluig"
        | "_$s10Foundation16AttributedStringV4RunsV3RunV13dynamicMemberAA24ScopedAttributeContainerVyxGs7KeyPathCyAA0I6ScopesOxmG_tcAA0I5ScopeRzluig"
        | "_$s10Foundation16AttributedStringV4RunsV3RunV5rangeSnyAC5IndexVGvg"
        | "_$s10Foundation16AttributedStringV4RunsV3RunVy5ValueQzSgxmcAA0bC3KeyRzluig"
        | "_$s10Foundation16AttributedStringV4runsAC4RunsVvg"
        | "_$s10Foundation16AttributedStringV5IndexV1loiySbAE_AEtFZ"
        | "_$s10Foundation16AttributedStringV5IndexV_6withinAESgSSADV_xtcAA0bC8ProtocolRzlufC"
        | "_$s10Foundation16AttributedStringV8CoreTextE10LineHeightV5looseAFvgZ"
        | "_$s10Foundation16AttributedStringVy5ValueQzSgxmcAA0bC3KeyRzluig"
        | "_$s10Foundation16AttributedStringVy5ValueQzSgxmcAA0bC3KeyRzluis"
        | "_$s10Foundation16AttributedStringVyAA0B9SubstringVxcSXRzAC5IndexV5BoundRtzluig"
        | "_$s10Foundation16AttributedStringVyAcA0B9SubstringVcfC"
        | "_$s10Foundation17KeyPathComparatorV_5orderACyxGs0bC0Cyxqd__G_AA9SortOrderOtcSLRd__lufC"
        | "_$s10Foundation17URLResourceValuesV18hasHiddenExtensionSbSgvs"
        | "_$s10Foundation17URLResourceValuesV20isExcludedFromBackupSbSgvs"
        | "_$s10Foundation17URLResourceValuesV22UniformTypeIdentifiersE07contentE0AD6UTTypeVSgvg"
        | "_$s10Foundation17URLResourceValuesV6AppKitE13effectiveIconyXlSgvg"
        | "_$s10Foundation18AttributeContainerV13dynamicMemberAA06ScopedbC0VyxGs7KeyPathCyAA0B6ScopesOxmG_tcAA0B5ScopeRzluig"
        | "_$s10Foundation18AttributeContainerV5merge_0D6PolicyyAC_AA16AttributedStringV0b5MergeE0OtF"
        | "_$s10Foundation18AttributeContainerVACycfC"
        | "_$s10Foundation18AttributeContainerVy5ValueQzSgxmcAA19AttributedStringKeyRzluig"
        | "_$s10Foundation18AttributeContainerVy5ValueQzSgxmcAA19AttributedStringKeyRzluis"
        | "_$s10Foundation18AttributeContainerVyACSDySo21NSAttributedStringKeyaypGcfC"
        | "_$s10Foundation18IntegerFormatStyleV2eeoiySbACyxG_AEtFZ"
        | "_$s10Foundation18IntegerFormatStyleV7rounded4rule9incrementACyxGs25FloatingPointRoundingRuleO_SiSgtF"
        | "_$s10Foundation18PresentationIntentV0C4TypeV4kindAC4KindOvg"
        | "_$s10Foundation18PresentationIntentV0C4TypeV8identitySivg"
        | "_$s10Foundation18PresentationIntentV10componentsSayAC0C4TypeVGvg"
        | "_$s10Foundation18PresentationIntentV16indentationLevelSivg"
        | "_$s10Foundation18PresentationIntentV19_bridgeToObjectiveCSo014NSPresentationC0CyF"
        | "_$s10Foundation18PresentationIntentV4KindO2eeoiySbAE_AEtFZ"
        | "_$s10Foundation18PresentationIntentV5typesACSayAC0C4TypeVG_tcfC"
        | "_$s10Foundation18PresentationIntentV_8identity6parentA2C4KindO_SiACSgtcfC"
        | "_$s10Foundation19AttributedStringKeyPAAE13runBoundariesAA0bC0V012AttributeRunF0OSgvgZ"
        | "_$s10Foundation19AttributedStringKeyPAAE20inheritedByAddedTextSbvgZ"
        | "_$s10Foundation19AttributedStringKeyPAAE22invalidationConditionsShyAA0bC0V30AttributeInvalidationConditionVGSgvgZ"
        | "_$s10Foundation19AttributedSubstringV13setAttributesyyAA18AttributeContainerVF"
        | "_$s10Foundation19AttributedSubstringV15mergeAttributes_0D6PolicyyAA18AttributeContainerV_AA0B6StringV0g5MergeF0OtF"
        | "_$s10Foundation19AttributedSubstringVy5ValueQzSgxmcAA0B9StringKeyRzluig"
        | "_$s10Foundation19AttributedSubstringVy5ValueQzSgxmcAA0B9StringKeyRzluis"
        | "_$s10Foundation20IntegerParseStrategyV6format7lenientACyAA0B11FormatStyleVyqd__GGAH_SbtcAHRszSzRd__lufC"
        | "_$s10Foundation20PersonNameComponentsV36_unconditionallyBridgeFromObjectiveCyACSo08NSPersoncD0CSgFZ"
        | "_$s10Foundation21NSKeyValueObservationC10invalidateyyFTj"
        | "_$s10Foundation22AttributeDynamicLookupO13dynamicMemberxs7KeyPathCyAA0B6ScopesO0A10AttributesVxG_tcAA016AttributedStringG0Rzluig"
        | "_$s10Foundation22AttributeDynamicLookupO6AppKitE13dynamicMemberxs7KeyPathCyAA0B6ScopesOADE0eF10AttributesVxG_tcAA016AttributedStringI0Rzluig"
        | "_$s10Foundation22AttributeDynamicLookupO7SwiftUIE13dynamicMemberxs7KeyPathCyAA0B6ScopesOADE0E12UIAttributesVxG_tcAA016AttributedStringI0Rzluig"
        | "_$s10Foundation22AttributeDynamicLookupOyxxmcAA19AttributedStringKeyRzluig"
        | "_$s10Foundation24AttributedStringProtocolPAAE17mergingAttributes_11mergePolicyAA0bC0VAA18AttributeContainerV_AG0i5MergeH0OtF"
        | "_$s10Foundation24AttributedStringProtocolPAAE17settingAttributesyAA0bC0VAA18AttributeContainerVF"
        | "_$s10Foundation24AttributedStringProtocolPAAE5index14afterCharacterAA0bC0V5IndexVAI_tF"
        | "_$s10Foundation24AttributedStringProtocolPAAE5index15beforeCharacterAA0bC0V5IndexVAI_tF"
        | "_$s10Foundation24AttributedStringProtocolPAAE5index_18offsetByCharactersAA0bC0V5IndexVAI_SitF"
        | "_$s10Foundation24AttributedStringProtocolPAAE5range2of7options6localeSnyAA0bC0V5IndexVGSgqd___So22NSStringCompareOptionsVAA6LocaleVSgtSyRd__lF"
        | "_$s10Foundation24FloatingPointFormatStyleV2eeoiySbACyxG_AEtFZ"
        | "_$s10Foundation24FloatingPointFormatStyleV5scaleyACyxGSdF"
        | "_$s10Foundation24FloatingPointFormatStyleV6localeAA6LocaleVvg"
        | "_$s10Foundation24FloatingPointFormatStyleV7PercentV2eeoiySbAEyx_G_AGtFZ"
        | "_$s10Foundation24FloatingPointFormatStyleV7PercentV5scaleyAEyx_GSdF"
        | "_$s10Foundation24FloatingPointFormatStyleV7PercentV6localeAA6LocaleVvg"
        | "_$s10Foundation24FloatingPointFormatStyleV7PercentV7rounded4rule9incrementAEyx_Gs0bC12RoundingRuleO_SdSgtF"
        | "_$s10Foundation24FloatingPointFormatStyleV7PercentV8groupingyAEyx_GAA06NumberdE13ConfigurationO8GroupingVF"
        | "_$s10Foundation24FloatingPointFormatStyleV7rounded4rule9incrementACyxGs0bC12RoundingRuleO_SdSgtF"
        | "_$s10Foundation24NSKeyValueObservedChangeV03newC0xSgvg"
        | "_$s10Foundation24NSKeyValueObservedChangeV03oldC0xSgvg"
        | "_$s10Foundation24ScopedAttributeContainerV13dynamicMember5ValueQyd__Sgs7KeyPathCyxqd__G_tcAA016AttributedStringH0Rd__luig"
        | "_$s10Foundation24ScopedAttributeContainerV13dynamicMember5ValueQyd__Sgs7KeyPathCyxqd__G_tcAA016AttributedStringH0Rd__luis"
        | "_$s10Foundation26FloatingPointParseStrategyV6format7lenientACyAA0bC11FormatStyleV7PercentVyqd___GGAJ_SbtcAJRszSBRd__lufC"
        | "_$s10Foundation26FloatingPointParseStrategyV6format7lenientACyAA0bC11FormatStyleVyqd__GGAH_SbtcAHRszSBRd__lufC"
        | "_$s10Foundation26MeasurementFormatUnitUsageV10asProvidedACyxGvgZ"
        | "_$s10Foundation27_KeyValueCodingAndObservingPAAE7observe_7options13changeHandlerAA05NSKeyC11ObservationCs0B4PathCyxqd__G_So0kcF7OptionsVyx_AA0kC14ObservedChangeVyqd__GtctlF"
        | "_$s10Foundation28DecodableAttributedStringKeyPAASe5ValueRpzrlE6decode4fromAEs7Decoder_p_tKFZ"
        | "_$s10Foundation28EncodableAttributedStringKeyPAASE5ValueRpzrlE6encode_2toyAE_s7Encoder_ptKFZ"
        | "_$s10Foundation36MarkdownDecodableAttributedStringKeyPA2A0cdeF0RzrlE06decodeB04from5ValueAA0deF0PQzs7Decoder_p_tKFZ"
        | "_$s10Foundation36MarkdownDecodableAttributedStringKeyPAAE12markdownNameSSvgZ"
        | "_$s10Foundation3URLV12bookmarkData7options30includingResourceValuesForKeys10relativeToAA0D0VSo28NSURLBookmarkCreationOptionsV_ShySo16NSURLResourceKeyaGSgACSgtKF"
        | "_$s10Foundation3URLV17setResourceValuesyyAA011URLResourceE0VKF"
        | "_$s10Foundation3URLV21resolvingBookmarkData7options10relativeTo08bookmarkE7IsStaleAcA0E0Vh_So30NSURLBookmarkResolutionOptionsVACSghSbztKcfC"
        | "_$s10Foundation3URLV22UniformTypeIdentifiersE22appendingPathComponent_12conformingToACSS_AD6UTTypeVtF"
        | "_$s10Foundation3URLV22UniformTypeIdentifiersE22appendingPathExtension3forAcD6UTTypeV_tF"
        | "_$s10Foundation3URLV_8strategyAC10ParseInputQz_xtKcAA0D8StrategyRzAC0D6OutputRtzlufC"
        | "_$s10Foundation4DataV10LargeSliceV21ensureUniqueReferenceyyF"
        | "_$s10Foundation4DataV11InlineSliceV21ensureUniqueReferenceyyF"
        | "_$s10Foundation4DataV15_RepresentationO15reserveCapacityyySiF"
        | "_$s10Foundation4DataV4fromACs7Decoder_p_tKcfC"
        | "_$s10Foundation4DataV6encode2toys7Encoder_p_tKF"
        | "_$s10Foundation4DateV12FormatStringV0D13InterpolationV06appendE03dayyAC0C5StyleV6SymbolV3DayV_tF"
        | "_$s10Foundation4DateV12FormatStringV0D13InterpolationV06appendE04houryAC0C5StyleV6SymbolV12VerbatimHourV_tF"
        | "_$s10Foundation4DateV12FormatStringV0D13InterpolationV06appendE04yearyAC0C5StyleV6SymbolV4YearV_tF"
        | "_$s10Foundation4DateV12FormatStringV0D13InterpolationV06appendE05monthyAC0C5StyleV6SymbolV5MonthV_tF"
        | "_$s10Foundation4DateV12FormatStringV0D13InterpolationV06appendE06minuteyAC0C5StyleV6SymbolV6MinuteV_tF"
        | "_$s10Foundation4DateV12FormatStringV0D13InterpolationV06appendE06secondyAC0C5StyleV6SymbolV6SecondV_tF"
        | "_$s10Foundation4DateV12FormatStringV0D13InterpolationV13appendLiteralyySSF"
        | "_$s10Foundation4DateV12FormatStringV0D13InterpolationV15literalCapacity18interpolationCountAGSi_SitcfC"
        | "_$s10Foundation4DateV12FormatStringV19stringInterpolationA2E0dF0V_tcfC"
        | "_$s10Foundation4DateV13ParseStrategyV6format6locale8timeZone8calendar9isLenient013twoDigitStartB0AeC12FormatStringV_AA6LocaleVSgAA04TimeH0VAA8CalendarVSbACtcfC"
        | "_$s10Foundation4DateV4fromACs7Decoder_p_tKcfC"
        | "_$s10Foundation4DateV6encode2toys7Encoder_p_tKF"
        | "_$s10Foundation4DateV_8strategyAC10ParseInputQz_xtKcAA0D8StrategyRzAC0D6OutputRtzlufC"
        | "_$s10Foundation4UUIDV19_bridgeToObjectiveCSo6NSUUIDCyF"
        | "_$s10Foundation4UUIDV36_unconditionallyBridgeFromObjectiveCyACSo6NSUUIDCSgFZ"
        | "_$s10Foundation6LocaleV36_unconditionallyBridgeFromObjectiveCyACSo8NSLocaleCSgFZ"
        | "_$s10Foundation8IndexSetV12makeIterators08IndexingE0VyACGyF"
        | "_$s10Foundation8IndexSetV36_unconditionallyBridgeFromObjectiveCyACSo07NSIndexC0CSgFZ"
        | "_$s10Foundation9IndexPathV12arrayLiteralACSid_tcfC"
        | "_$s10Foundation9IndexPathV36_unconditionallyBridgeFromObjectiveCyACSo07NSIndexC0CSgFZ"
        | "_$sSo10NSGradientC6AppKitE18colorsAndLocationsABSgSo7NSColorC_12CoreGraphics7CGFloatVtd_tcfC"
        | "_$sSo11NLTokenizerC15NaturalLanguageE6tokens3forSaySnySS5IndexVGGAH_tF"
        | "_$sSo11NSDimensionC10FoundationE9forLocaleAbC0D0V_tcfC"
        | "_$sSo11NSPredicateC10FoundationE6format_ABSSh_s7CVarArg_pdtcfC"
        | "_$sSo12AVPlayerItemC12AVFoundationE5asset28automaticallyLoadedAssetKeysABSo7AVAssetC_SayAC22AVPartialAsyncPropertyCyAGGGtcfC"
        | "_$sSo12CGContextRefa12CoreGraphicsE10showGlyphs_2atySays6UInt16VG_SaySo7CGPointVGtF"
        | "_$sSo12CGContextRefa12CoreGraphicsE11setLineDash5phase7lengthsyAC7CGFloatV_SayAHGtF"
        | "_$sSo12CGContextRefa12CoreGraphicsE12textPositionSo7CGPointVvs"
        | "_$sSo12NSStoryboardC6AppKitE21instantiateController10identifier7creatorxSS_xSgSo7NSCoderCcSgtSo06NSViewE0CRbzlF"
        | "_$sSo12NSStoryboardC6AppKitE28instantiateInitialController7creatorxSgAFSo7NSCoderCcSg_tSo06NSViewF0CRbzlF"
        | "_$sSo13NSUndoManagerC10FoundationE12registerUndo10withTarget7handleryx_yxctRlzClF"
        | "_$sSo14NSItemProviderC22UniformTypeIdentifiersE22loadDataRepresentation3for17completionHandlerSo10NSProgressCAC6UTTypeV_y10Foundation0G0VSg_s5Error_pSgtYbctF"
        | "_$sSo14NSItemProviderC22UniformTypeIdentifiersE22loadFileRepresentation3for11openInPlace17completionHandlerSo10NSProgressCAC6UTTypeV_Sby10Foundation3URLVSg_Sbs5Error_pSgtYbctF"
        | "_$sSo16CAFrameRateRangeV10QuartzCoreE7minimum7maximum9preferredABSf_S2fSgtcfC"
        | "_$sSo16CATapDescriptionC9CoreAudioE22monoMixdownOfProcessesABSays6UInt32VG_tcfC"
        | "_$sSo16CATapDescriptionC9CoreAudioE34stereoGlobalTapButExcludeProcessesABSays6UInt32VG_tcfC"
        | "_$sSo16CGMutablePathRefa12CoreGraphicsE14addRoundedRect2in11cornerWidth0J6Height9transformySo6CGRectV_AC7CGFloatVALSo17CGAffineTransformVtF"
        | "_$sSo16NSViewControllerC6AppKitE11ViewLoadingV18_enclosingInstance7wrapped7storagexqd___s24ReferenceWritableKeyPathCyqd__xGAJyqd__AEy_xGGtcABRbd__luigZ"
        | "_$sSo16NSViewControllerC6AppKitE11ViewLoadingV18_enclosingInstance7wrapped7storagexqd___s24ReferenceWritableKeyPathCyqd__xGAJyqd__AEy_xGGtcABRbd__luisZ"
        | "_$sSo16NSViewControllerC6AppKitE11ViewLoadingVAEy_xGycfC"
        | "_$sSo17CGAffineTransformV10FoundationE19_bridgeToObjectiveCSo7NSValueCyF"
        | "_$sSo17NSKeyedUnarchiverC10FoundationE16unarchivedObject7ofClass4fromxSgxm_AC4DataVtKSo8NSObjectCRbzSo8NSCodingRzlFZ"
        | "_$sSo17NSKeyedUnarchiverC10FoundationE31unarchiveTopLevelObjectWithDatayypSgAC0I0VKFZ"
        | "_$sSo22PHPickerViewControllerC8PhotosUIE13configurationAC0A13ConfigurationVvg"
        | "_$sSo22PHPickerViewControllerC8PhotosUIE13configurationAbC0A13ConfigurationV_tcfC"
        | "_$sSo22PHPickerViewControllerC8PhotosUIE8delegateAC0abC8Delegate_pSgvs"
        | "_$sSo23NSDirectionalEdgeInsetsV7SwiftUIEyAbC0bC0VcfC"
        | "_$sSo25NSURLSessionWebSocketTaskC10FoundationE4send_17completionHandleryAbCE7MessageO_ys5Error_pSgctF"
        | "_$sSo25NSURLSessionWebSocketTaskC10FoundationE7receive17completionHandleryys6ResultOyAbCE7MessageOs5Error_pGc_tF"
        | "_$sSo29AVAsynchronousKeyValueLoadingP12AVFoundationE5value2ofqd__AC15AVAsyncPropertyCyxqd__G_tKlF"
        | "_$sSo29AVAsynchronousKeyValueLoadingP12AVFoundationE6status2ofAC15AVAsyncPropertyC6StatusOyxqd___GAGyxqd__G_tlF"
        | "_$sSo6CGRectV12CoreGraphicsE24dictionaryRepresentationABSgSo15CFDictionaryRefa_tcfC"
        | "_$sSo6CGRectV6AppKitE4fill5usingySo22NSCompositingOperationV_tF"
        | "_$sSo6CGSizeV10FoundationE19_bridgeToObjectiveCSo7NSValueCyF"
        | "_$sSo6CGSizeV12CoreGraphicsE24dictionaryRepresentationABSgSo15CFDictionaryRefa_tcfC"
        | "_$sSo6NSViewC6AppKitE12InvalidatingV12wrappedValue_AEy_xq_Gx_q_tcfC"
        | "_$sSo6NSViewC6AppKitE12InvalidatingV18_enclosingInstance7wrapped7storagexqd___s24ReferenceWritableKeyPathCyqd__xGAJyqd__AEy_xq_GGtcABRbd__luigZ"
        | "_$sSo6NSViewC6AppKitE12InvalidatingV18_enclosingInstance7wrapped7storagexqd___s24ReferenceWritableKeyPathCyqd__xGAJyqd__AEy_xq_GGtcABRbd__luisZ"
        | "_$sSo6NSViewC6AppKitE13InvalidationsO7DisplayVAGycfC"
        | "_$sSo7CGPointV12CoreGraphicsE24dictionaryRepresentationABSgSo15CFDictionaryRefa_tcfC"
        | "_$sSo7NSCoderC10FoundationE12decodeObject2of6forKeyxSgxm_SStSo8NSObjectCRbzSo8NSCodingRzlF"
        | "_$sSo7NSTimerC10FoundationE7publish5every9tolerance2on2in7optionsAbCE14TimerPublisherCSd_SdSgSo9NSRunLoopCSo0kL4ModeaAnCE16SchedulerOptionsVSgtFZ"
        | "_$sSo8NLTaggerC15NaturalLanguageE13enumerateTags2in4unit6scheme7options5usingySnySS5IndexVG_So11NLTokenUnitVSo11NLTagSchemeaSo0A7OptionsVSbSo0N0aSg_ALtXEtF"
        | "_$sSo9NSRunLoopC10FoundationE17SchedulerTimeTypeV6StrideV7secondsyAGSiFZ"
        | "_$sSo9NSScannerC10FoundationE10scanDouble14representationSdSgAbCE20NumberRepresentationO_tF"
        | "_$sSo9NSScannerC10FoundationE12currentIndexSS0D0Vvg"
        | "_$sSo9NSScannerC10FoundationE12currentIndexSS0D0Vvs"
        | "_$sSo9NSScannerC10FoundationE13scanCharacterSJSgyF"
        | "_$sSo9NSScannerC10FoundationE14scanCharacters4fromSSSgAC12CharacterSetV_tF"
        | "_$sSo9NSScannerC10FoundationE14scanUpToStringySSSgSSF" => crate::entry_addr!(obuntu_fex_zero),

        _ => return None,
    };
    Some(hit)
}
