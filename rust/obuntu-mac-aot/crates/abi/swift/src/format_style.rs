//! `FormatStyle` and `ParseStrategy`, and `Date.ISO8601FormatStyle`.
//!
//! Not provided: encoding and decoding styles themselves (`FormatStyle: Codable`).

use crate::codable::enums;
use crate::conformance;
use crate::metadata::{self, MetadataResponse, KIND_STRUCT};
use crate::protocol_table::*;
use crate::rt::*;
use crate::stdlib::SwiftString;
use crate::swiftcc::SwiftFrame;
use obuntu_abi_foundation::extras::nserror_new;
use obuntu_abi_foundation::url_date::nsdate_from_reference;
use obuntu_abi_objc::runtime::objc_msgSend;
use obuntu_abi_objc::selector::intern_sel;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::OnceLock;

// ---------------------------------------------------------------- Protocols

pub(crate) const STYLE_INPUT: &str = "_$s11FormatInput10Foundation0A5StylePTl";
pub(crate) const STYLE_OUTPUT: &str = "_$s12FormatOutput10Foundation0A5StylePTl";
pub(crate) const STYLE_HASHABLE: &str = "_$s10Foundation11FormatStylePSHTb";
pub(crate) const FORMAT: &str = "_$s10Foundation11FormatStyleP6formaty0B6OutputQz0B5InputQzFTq";
pub(crate) const LOCALE: &str = "_$s10Foundation11FormatStyleP6localeyxAA6LocaleVFTq";
pub(crate) const STRATEGY_INPUT: &str = "_$s10ParseInput10Foundation0A8StrategyPTl";
pub(crate) const STRATEGY_OUTPUT: &str = "_$s11ParseOutput10Foundation0A8StrategyPTl";
pub(crate) const STRATEGY_HASHABLE: &str = "_$s10Foundation13ParseStrategyPSHTb";
pub(crate) const PARSE: &str = "_$s10Foundation13ParseStrategyP5parsey0B6OutputQz0B5InputQzKFTq";
pub(crate) const PARSEABLE_STYLE: &str = "_$s10Foundation20ParseableFormatStylePAA0cD0Tb";
pub(crate) const STRATEGY: &str = "_$s8Strategy10Foundation20ParseableFormatStylePTl";
pub(crate) const STRATEGY_CONFORMS: &str = "_$s10Foundation20ParseableFormatStyleP8StrategyAC_AA05ParseE0Tn";
pub(crate) const STRATEGY_GETTER: &str = "_$s10Foundation20ParseableFormatStyleP13parseStrategy0F0QzvgTq";

static PROTOCOLS: &[Protocol] = &[
    Protocol {
        name: "FormatStyle",
        stem: "10Foundation11FormatStyle",
        key: "10Foundation11FormatStyleP",
        class_bound: false,
        associated: &["FormatInput", "FormatOutput"],
        requirements: &[
            ("_$s10Foundation11FormatStylePSeTb", BASE, -1),
            ("_$s10Foundation11FormatStylePSETb", BASE, -1),
            (STYLE_HASHABLE, BASE, -1),
            (STYLE_INPUT, TYPE, -1),
            (STYLE_OUTPUT, TYPE, -1),
            (FORMAT, METHOD, 2),
            (LOCALE, METHOD, 2),
        ],
    },
    Protocol {
        name: "ParseStrategy",
        stem: "10Foundation13ParseStrategy",
        key: "10Foundation13ParseStrategyP",
        class_bound: false,
        associated: &["ParseInput", "ParseOutput"],
        requirements: &[
            ("_$s10Foundation13ParseStrategyPSeTb", BASE, -1),
            ("_$s10Foundation13ParseStrategyPSETb", BASE, -1),
            (STRATEGY_HASHABLE, BASE, -1),
            (STRATEGY_INPUT, TYPE, -1),
            (STRATEGY_OUTPUT, TYPE, -1),
            (PARSE, METHOD, 2),
        ],
    },
    Protocol {
        name: "ParseableFormatStyle",
        stem: "10Foundation20ParseableFormatStyle",
        key: "10Foundation20ParseableFormatStyleP",
        class_bound: false,
        associated: &["Strategy"],
        requirements: &[
            (PARSEABLE_STYLE, BASE, -1),
            (STRATEGY, TYPE, -1),
            (STRATEGY_CONFORMS, CONFORMS, -1),
            (STRATEGY_GETTER, GETTER, 1),
        ],
    },
];

pub(crate) fn table() -> &'static Table {
    static T: OnceLock<Table> = OnceLock::new();
    T.get_or_init(|| {
        let t = Table::new(PROTOCOLS, |requirement| match requirement {
            LOCALE => crate::swift_entry_addr!(obuntu_aot_style_locale),
            _ => 0,
        });
        t.set_target(STRATEGY_CONFORMS, t.protocol("ParseStrategy"));
        t
    })
}

// FormatStyle.locale(_:), unless the style has its own: self = &style, arg0 = &locale, arg1 = Self
extern "C" fn b_locale(f: &mut SwiftFrame) {
    init_copy(f.arg(1), f.indirect, f.self_);
}
crate::swift_entry!(obuntu_aot_style_locale, b_locale);

/// `value.formatted(style)`: self = &value, arg0 = &style, arg1 = its type, arg2 = its table.
extern "C" fn b_formatted(f: &mut SwiftFrame) {
    let (style, ty, wt) = (f.arg(0), f.arg(1), f.arg(2));
    call(table().witness(wt, FORMAT), style, f.indirect, &[f.self_, ty, wt]);
}
crate::swift_entry!(obuntu_aot_style_formatted, b_formatted);

/// `T(value, strategy:)`: arg0 = &value (given away), arg1 = &strategy (the same), arg2 = its
/// type, arg3 = its table.
extern "C" fn b_parsed(f: &mut SwiftFrame) {
    let (value, strategy, ty, wt) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3));
    let r = call(table().witness(wt, PARSE), strategy, f.indirect, &[value, ty, wt]);
    destroy(table().associated(ty, wt, STRATEGY_INPUT), value);
    destroy(ty, strategy);
    f.error = r.error;
}
crate::swift_entry!(obuntu_aot_strategy_parsed, b_parsed);

#[inline]
fn ret_str_indirect(f: &mut SwiftFrame, text: &str) {
    let s = SwiftString::from_bytes(text.as_bytes());
    if f.indirect >= 0x1000 {
        wr64(f.indirect, s.count_and_flags);
        wr64(f.indirect + 8, s.object);
    }
    f.ret2(s.count_and_flags, s.object);
}

#[inline]
fn ret_str_direct(f: &mut SwiftFrame, text: &str) {
    let s = SwiftString::from_bytes(text.as_bytes());
    f.ret2(s.count_and_flags, s.object);
}

/// `FormatStyle.format(_:)Tj` dispatch thunk: `self` = &style, `arg0` = &input, `arg1` = Self, `arg2` = Self: FormatStyle.
extern "C" fn b_format_thunk(f: &mut SwiftFrame) {
    let (input, ty, wt) = (f.arg(0), f.arg(1), f.arg(2));
    let func = table().witness(wt, FORMAT);
    if func >= 0x1000 {
        let r = call(func, f.self_, f.indirect, &[input, ty, wt]);
        f.ret = r.ints;
    } else {
        ret_str_indirect(f, "");
    }
}
crate::swift_entry!(obuntu_aot_format_style_format_tj, b_format_thunk);

fn format_int_grouped(n: i64) -> String {
    let neg = n < 0;
    let digits = n.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + 1);
    if neg {
        out.push('-');
    }
    for (i, ch) in digits.chars().enumerate() {
        let rem = digits.len() - i;
        if i > 0 && rem.is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn read_binary_int(ptr: u64, ty: u64) -> i64 {
    if ptr < 0x1000 {
        return 0;
    }
    let sz = size_of(ty);
    unsafe {
        match sz {
            1 => *(ptr as *const i8) as i64,
            2 => *(ptr as *const i16) as i64,
            4 => *(ptr as *const i32) as i64,
            _ => *(ptr as *const i64),
        }
    }
}

fn read_binary_float(ptr: u64, ty: u64) -> f64 {
    if ptr < 0x1000 {
        return 0.0;
    }
    unsafe {
        if size_of(ty) == 4 {
            *(ptr as *const f32) as f64
        } else {
            *(ptr as *const f64)
        }
    }
}

/// `BinaryInteger.formatted() -> String`: `self` = &int, `arg0` = Self.Type, `arg1` = Self: BinaryInteger.
extern "C" fn b_int_formatted_default(f: &mut SwiftFrame) {
    let v = read_binary_int(f.self_, f.arg(0));
    ret_str_direct(f, &format_int_grouped(v));
}
crate::swift_entry!(obuntu_aot_fs_int_formatted_default, b_int_formatted_default);

/// `BinaryInteger.formatted<S>(_ format: S)` (both `S.FormatInput == Self` and `S.FormatInput: BinaryInteger`):
/// `self` = &int, `arg0` = &style, `arg1` = Self.Type, `arg2` = S.Type, `arg3` = Self: BinaryInteger, `arg4` = S: FormatStyle.
extern "C" fn b_int_formatted_style(f: &mut SwiftFrame) {
    let (style, self_ty, s_ty, s_wt) = (f.arg(0), f.arg(1), f.arg(2), f.arg(4));
    let func = table().witness(s_wt, FORMAT);
    if func >= 0x1000 {
        call(func, style, f.indirect, &[f.self_, s_ty, s_wt]);
    } else {
        ret_str_indirect(f, &format_int_grouped(read_binary_int(f.self_, self_ty)));
    }
}
crate::swift_entry!(obuntu_aot_int_formatted_style, b_int_formatted_style);

/// `BinaryFloatingPoint.formatted() -> String`: `self` = &float, `arg0` = Self.Type.
extern "C" fn b_float_formatted_default(f: &mut SwiftFrame) {
    let v = read_binary_float(f.self_, f.arg(0));
    let text = if v.fract() == 0.0 && v.abs() < 1e15 { format!("{v:.0}") } else { format!("{v:.2}") };
    ret_str_direct(f, &text);
}
crate::swift_entry!(obuntu_aot_float_formatted_default, b_float_formatted_default);

/// `BinaryFloatingPoint.formatted<S>(_ format: S)`: `arg0` = &style, `arg1` = Self.Type, `arg2` = S.Type, `arg4` = S: FormatStyle.
extern "C" fn b_float_formatted_style(f: &mut SwiftFrame) {
    let (style, self_ty, s_ty, s_wt) = (f.arg(0), f.arg(1), f.arg(2), f.arg(4));
    let func = table().witness(s_wt, FORMAT);
    if func >= 0x1000 {
        call(func, style, f.indirect, &[f.self_, s_ty, s_wt]);
    } else {
        let v = read_binary_float(f.self_, self_ty);
        ret_str_indirect(f, &format!("{v:.2}"));
    }
}
crate::swift_entry!(obuntu_aot_float_formatted_style, b_float_formatted_style);

/// `Sequence.formatted<S>(_ format: S)`: `arg0` = &style, `arg1` = Self.Type, `arg2` = S.Type, `arg4` = S: FormatStyle.
extern "C" fn b_seq_formatted_style(f: &mut SwiftFrame) {
    let (style, s_ty, s_wt) = (f.arg(0), f.arg(2), f.arg(4));
    let func = table().witness(s_wt, FORMAT);
    if func >= 0x1000 {
        call(func, style, f.indirect, &[f.self_, s_ty, s_wt]);
    } else {
        ret_str_indirect(f, "");
    }
}
crate::swift_entry!(obuntu_aot_seq_formatted_style, b_seq_formatted_style);

/// `Date.formatted(date:time:) -> String`: `self` = &Date (`f64` ref secs).
extern "C" fn b_date_formatted_dt(f: &mut SwiftFrame) {
    let secs = if f.self_ >= 0x1000 { unsafe { *(f.self_ as *const f64) } } else { 0.0 };
    let iso = Iso { fields: YEAR | MONTH | DAY | TIME, date_dash: true, space_before_time: true, time_colon: true, ..Default::default() };
    ret_str_direct(f, &iso.format(secs));
}
crate::swift_entry!(obuntu_aot_date_formatted_dt, b_date_formatted_dt);

/// `ByteCountFormatStyle.format(_ value: Int64) -> String` (witness).
extern "C" fn b_byte_count_format_w(f: &mut SwiftFrame) {
    let bytes = if f.arg(0) >= 0x1000 { unsafe { *(f.arg(0) as *const i64) } } else { 0 };
    let abs = bytes.unsigned_abs() as f64;
    let text = if abs < 1000.0 {
        format!("{bytes} bytes")
    } else if abs < 1_000_000.0 {
        format!("{:.1} KB", abs / 1000.0)
    } else if abs < 1_000_000_000.0 {
        format!("{:.1} MB", abs / 1_000_000.0)
    } else {
        format!("{:.2} GB", abs / 1_000_000_000.0)
    };
    ret_str_indirect(f, &text);
}
crate::swift_entry!(obuntu_aot_byte_count_format_w, b_byte_count_format_w);

/// `URL.FormatStyle.format(_ value: URL) -> String` (witness).
extern "C" fn b_url_format_w(f: &mut SwiftFrame) {
    let nsurl = if f.arg(0) >= 0x1000 { unsafe { *(f.arg(0) as *const usize) } } else { 0 };
    let text = if nsurl >= 0x1000 {
        let p = objc_msgSend(nsurl as *mut c_void, intern_sel("path"), 0, 0, 0, 0);
        let s = if !p.is_null() { p } else { objc_msgSend(nsurl as *mut c_void, intern_sel("absoluteString"), 0, 0, 0, 0) };
        if !s.is_null() {
            obuntu_abi_foundation::strings::nsstring_to_string(s).unwrap_or_default()
        } else {
            String::new()
        }
    } else {
        String::new()
    };
    ret_str_indirect(f, &text);
}
crate::swift_entry!(obuntu_aot_url_format_w, b_url_format_w);

/// `Date.FormatStyle.format(_ value: Date) -> String` (witness).
extern "C" fn b_date_style_format_w(f: &mut SwiftFrame) {
    let secs = if f.arg(0) >= 0x1000 { unsafe { *(f.arg(0) as *const f64) } } else { 0.0 };
    let iso = Iso { fields: YEAR | MONTH | DAY | TIME, date_dash: true, space_before_time: true, time_colon: true, ..Default::default() };
    ret_str_indirect(f, &iso.format(secs));
}
crate::swift_entry!(obuntu_aot_date_style_format_w, b_date_style_format_w);

/// `IntegerFormatStyle.format(_ value: Value) -> String` (witness).
extern "C" fn b_int_style_format_w(f: &mut SwiftFrame) {
    let val_ty = if f.arg(1) >= 0x1000 { unsafe { *((f.arg(1) as *const u64).add(2)) } } else { 0 };
    let v = read_binary_int(f.arg(0), val_ty);
    ret_str_indirect(f, &format_int_grouped(v));
}
crate::swift_entry!(obuntu_aot_int_style_format_w, b_int_style_format_w);

/// `FloatingPointFormatStyle.format(_ value: Value) -> String` (witness).
extern "C" fn b_float_style_format_w(f: &mut SwiftFrame) {
    let val_ty = if f.arg(1) >= 0x1000 { unsafe { *((f.arg(1) as *const u64).add(2)) } } else { 0 };
    let v = read_binary_float(f.arg(0), val_ty);
    ret_str_indirect(f, &format!("{v:.2}"));
}
crate::swift_entry!(obuntu_aot_float_style_format_w, b_float_style_format_w);

/// `ListFormatStyle.format(_ value: Base) -> String` (witness).
extern "C" fn b_list_style_format_w(f: &mut SwiftFrame) {
    ret_str_indirect(f, "");
}
crate::swift_entry!(obuntu_aot_list_style_format_w, b_list_style_format_w);

/// Zero-init resilient 8-byte POD style/option into `f.indirect` (and `ret1`).
extern "C" fn b_pod_zero(f: &mut SwiftFrame) {
    if f.indirect >= 0x1000 {
        wr64(f.indirect, 0);
    }
    f.ret1(0);
}
crate::swift_entry!(obuntu_aot_style_pod_zero, b_pod_zero);

/// `ByteCountFormatStyle`, `URL.FormatStyle`, `Date.FormatStyle`, `IntegerFormatStyle`,
/// `FloatingPointFormatStyle`, `ListFormatStyle` resilient POD descriptors + conformances.
fn register_extra_format_styles(syms: &mut HashMap<&'static str, usize>) {
    use crate::swift_entry_addr as addr;
    let foundation = crate::gtype::module_descriptor("Foundation");
    let proto_fs = table().protocol("FormatStyle");
    let proto_pfs = table().protocol("ParseableFormatStyle");

    fn fs_witnesses(ty: u64, input_ty: u64, fmt_fn: usize) -> Vec<(usize, u64)> {
        let s = |r| table().slot(r);
        vec![
            (s(STYLE_HASHABLE), conforms(ty, known_protocol("SH"))),
            (s(STYLE_INPUT), input_ty),
            (s(STYLE_OUTPUT), known_type("SS")),
            (s(FORMAT), fmt_fn as u64),
            (s(LOCALE), crate::swift_entry_addr!(obuntu_aot_style_locale) as u64),
        ]
    }
    fn w_byte_count(ty: u64) -> Vec<(usize, u64)> {
        fs_witnesses(ty, known_type("s5Int64V"), crate::swift_entry_addr!(obuntu_aot_byte_count_format_w))
    }
    fn w_url(ty: u64) -> Vec<(usize, u64)> {
        fs_witnesses(ty, known_type("10Foundation3URLV"), crate::swift_entry_addr!(obuntu_aot_url_format_w))
    }
    fn w_date(ty: u64) -> Vec<(usize, u64)> {
        fs_witnesses(ty, known_type("10Foundation4DateV"), crate::swift_entry_addr!(obuntu_aot_date_style_format_w))
    }
    fn w_int(ty: u64) -> Vec<(usize, u64)> {
        let in_ty = unsafe { *((ty as *const u64).add(2)) };
        fs_witnesses(ty, in_ty, crate::swift_entry_addr!(obuntu_aot_int_style_format_w))
    }
    fn w_float(ty: u64) -> Vec<(usize, u64)> {
        let in_ty = unsafe { *((ty as *const u64).add(2)) };
        fs_witnesses(ty, in_ty, crate::swift_entry_addr!(obuntu_aot_float_style_format_w))
    }
    fn w_list(ty: u64) -> Vec<(usize, u64)> {
        let in_ty = unsafe { *((ty as *const u64).add(3)) };
        fs_witnesses(ty, in_ty, crate::swift_entry_addr!(obuntu_aot_list_style_format_w))
    }

    // Non-generic 8-byte POD resilient types (`Ma`, `Mn`, `N`, plus optional `FormatStyle` Mc).
    struct PodSpec {
        stem: &'static str,
        name: &'static str,
        mc: Option<(&'static str, fn(u64) -> Vec<(usize, u64)>)>,
    }
    let pod_specs: &[PodSpec] = &[
        PodSpec { stem: "10Foundation20ByteCountFormatStyleV", name: "ByteCountFormatStyle", mc: Some(("AA0dE0AAMc", w_byte_count)) },
        PodSpec { stem: "10Foundation20ByteCountFormatStyleV10AttributedV", name: "Attributed", mc: Some(("AA0dE0AAMc", w_byte_count)) },
        PodSpec { stem: "10Foundation20ByteCountFormatStyleV0E0O", name: "Style", mc: None },
        PodSpec { stem: "10Foundation20ByteCountFormatStyleV5UnitsV", name: "Units", mc: None },
        PodSpec { stem: "10Foundation3URLV11FormatStyleV", name: "FormatStyle", mc: Some(("AadAMc", w_url)) },
        PodSpec { stem: "10Foundation3URLV11FormatStyleV22ComponentDisplayOptionV", name: "ComponentDisplayOption", mc: None },
        PodSpec { stem: "10Foundation4DateV11FormatStyleV", name: "FormatStyle", mc: Some(("AadAMc", w_date)) },
        PodSpec { stem: "10Foundation4DateV11FormatStyleV0bD0V", name: "DateStyle", mc: None },
        PodSpec { stem: "10Foundation4DateV11FormatStyleV04TimeD0V", name: "TimeStyle", mc: None },
        PodSpec { stem: "10Foundation30NumberFormatStyleConfigurationO8GroupingV", name: "Grouping", mc: None },
        PodSpec { stem: "10Foundation30NumberFormatStyleConfigurationO9PrecisionV", name: "Precision", mc: None },
    ];

    static POD_METAS: OnceLock<Vec<u64>> = OnceLock::new();
    let metas = POD_METAS.get_or_init(|| {
        pod_specs
            .iter()
            .map(|sp| {
                let is_enum = sp.stem.ends_with('O');
                let d = crate::gtype::plain_descriptor(foundation, sp.name, is_enum);
                let kind = if is_enum { metadata::KIND_ENUM } else { KIND_STRUCT };
                let (sz, al) = if is_enum { (1, 1) } else { (8, 8) };
                let m = metadata::alloc_type_metadata_with_vwt(
                    metadata::make_pod_vwt_with_xi(sz, al, 0),
                    kind,
                    d as *const c_void,
                    0,
                    0,
                ) as u64;
                metadata::register_mangled_type(sp.stem, m as *const c_void);
                m
            })
            .collect()
    });

    extern "C" fn pod_ma<const I: usize>(_req: usize) -> MetadataResponse {
        let m = POD_METAS.get().and_then(|v| v.get(I)).copied().unwrap_or(0);
        MetadataResponse { value: m as *const c_void, state: 0 }
    }
    let pod_accessors: [extern "C" fn(usize) -> MetadataResponse; 11] = [
        pod_ma::<0>, pod_ma::<1>, pod_ma::<2>, pod_ma::<3>, pod_ma::<4>, pod_ma::<5>,
        pod_ma::<6>, pod_ma::<7>, pod_ma::<8>, pod_ma::<9>, pod_ma::<10>,
    ];

    for (i, sp) in pod_specs.iter().enumerate() {
        let m = metas[i];
        let d = descriptor_of(m);
        syms.insert(format!("_$s{}N", sp.stem).leak(), m as usize);
        syms.insert(format!("_$s{}Mn", sp.stem).leak(), d as usize);
        syms.insert(format!("_$s{}Ma", sp.stem).leak(), pod_accessors[i] as usize);
        if let Some((suffix, witnesses)) = sp.mc {
            let fs_mc = conformance::define(d, proto_fs, None, witnesses);
            syms.insert(format!("_$s{}{suffix}", sp.stem).leak(), fs_mc as usize);
        }
    }

    // Generic POD resilient format styles (`IntegerFormatStyle`, `FloatingPointFormatStyle`, `ListFormatStyle`).
    fn gen_pod_inst(desc: *const c_void, args: &[usize]) -> *const c_void {
        let mut words = vec![0usize; 3 + args.len() + 1];
        words[0] = metadata::make_pod_vwt_with_xi(8, 8, 0) as usize;
        words[1] = KIND_STRUCT;
        words[2] = desc as usize;
        words[3..3 + args.len()].copy_from_slice(args);
        words[3 + args.len()] = 0x2;
        unsafe { Box::leak(words.into_boxed_slice()).as_ptr().add(1) as *const c_void }
    }
    let reg_gen = |syms: &mut HashMap<&'static str, usize>,
                   stem: &'static str,
                   name: &'static str,
                   params: u16,
                   fs_suffix: Option<(&'static str, fn(u64) -> Vec<(usize, u64)>)>,
                   pfs_suffix: Option<&'static str>| {
        let d = crate::gtype::struct_descriptor(foundation, name, params, &[], 0, gen_pod_inst);
        metadata::register_host_generic_name(stem, d as *const c_void);
        syms.insert(format!("_$s{stem}Mn").leak(), d as usize);
        if let Some((suf, witnesses)) = fs_suffix {
            let fs_mc = conformance::define(d, proto_fs, None, witnesses);
            syms.insert(format!("_$s{stem}{suf}").leak(), fs_mc as usize);
        }
        if let Some(suf) = pfs_suffix {
            let pfs_mc = conformance::define(d, proto_pfs, None, |ty| {
                let s = |r| table().slot(r);
                vec![(s(PARSEABLE_STYLE), conforms(ty, table().protocol("FormatStyle")))]
            });
            syms.insert(format!("_$s{stem}{suf}").leak(), pfs_mc as usize);
        }
    };
    reg_gen(syms, "10Foundation18IntegerFormatStyleV", "IntegerFormatStyle", 1, Some(("yxGAA0cD0AAMc", w_int)), Some("yxGAA09ParseablecD0AAMc"));
    reg_gen(syms, "10Foundation18IntegerFormatStyleV7PercentV", "Percent", 1, Some(("yx_GAA0cD0AAMc", w_int)), None);
    reg_gen(syms, "10Foundation24FloatingPointFormatStyleV", "FloatingPointFormatStyle", 1, Some(("yxGAA0dE0AAMc", w_float)), Some("yxGAA09ParseabledE0AAMc"));
    reg_gen(syms, "10Foundation24FloatingPointFormatStyleV7PercentV", "Percent", 1, Some(("yx_GAA0dE0AAMc", w_float)), Some("yx_GAA09ParseabledE0AAMc"));
    reg_gen(syms, "10Foundation15ListFormatStyleV", "ListFormatStyle", 2, Some(("yxq_GAA0cD0AAMc", w_list)), None);
    reg_gen(syms, "10Foundation15ListFormatStyleV0B4TypeO", "ListType", 2, None, None);
    reg_gen(syms, "10Foundation15ListFormatStyleV5WidthO", "Width", 2, None, None);

    let pod = addr!(obuntu_aot_style_pod_zero);
    syms.extend([
        ("_$s10Foundation11FormatStyleP6formaty0B6OutputQz0B5InputQzFTj", addr!(obuntu_aot_format_style_format_tj)),
        ("_$sSz10FoundationE9formattedSSyF", addr!(obuntu_aot_fs_int_formatted_default)),
        ("_$sSz10FoundationE9formattedy12FormatOutputQyd__qd__0C5InputQyd__RszAA0C5StyleRd__lF", addr!(obuntu_aot_int_formatted_style)),
        ("_$sSz10FoundationE9formattedy12FormatOutputQyd__qd__AA0C5StyleRd__Sz0C5InputRpd__lF", addr!(obuntu_aot_int_formatted_style)),
        ("_$sSB10FoundationE9formattedSSyF", addr!(obuntu_aot_float_formatted_default)),
        ("_$sSB10FoundationE9formattedy12FormatOutputQyd__qd__0C5InputQyd__RszAA0C5StyleRd__lF", addr!(obuntu_aot_float_formatted_style)),
        ("_$sST10FoundationE9formattedy12FormatOutputQyd__qd__0C5InputQyd__RszAA0C5StyleRd__lF", addr!(obuntu_aot_seq_formatted_style)),
        ("_$s10Foundation4DateV9formatted4date4timeSSAC11FormatStyleV0bG0V_AH04TimeG0VtF", addr!(obuntu_aot_date_formatted_dt)),
        ("_$s10Foundation3URLV9formattedy12FormatOutputQzxAA0D5StyleRzAC0D5InputRtzlF", addr!(obuntu_aot_style_formatted)),
        ("_$s10Foundation11FormatStylePA2A09ByteCountbC0VRszrlE04byteE05style12allowedUnits13spellsOutZero014includesActualdE0A2E0C0O_AE0I0VS2btFZ", pod),
        ("_$s10Foundation11FormatStylePA2A3URLVABVRszrlE3urlAFvgZ", pod),
        ("_$s10Foundation11FormatStylePA2A4DateVABVRszrlE8dateTimeAFvgZ", pod),
        ("_$s10Foundation11FormatStylePAAE4list4type5widthAA04ListbC0VyAA06StringC0Vqd__GAH0G4TypeOyAJqd___G_AH5WidthOyAJqd___GtAKRszSTRd__SS7ElementRtd__lFZ", pod),
        ("_$s10Foundation18IntegerFormatStyleV6localeACyxGAA6LocaleV_tcfC", pod),
        ("_$s10Foundation18IntegerFormatStyleV7PercentV6localeAEyx_GAA6LocaleV_tcfC", pod),
        ("_$s10Foundation18IntegerFormatStyleV8groupingyACyxGAA06NumbercD13ConfigurationO8GroupingVF", pod),
        ("_$s10Foundation20ByteCountFormatStyleV10attributedAC10AttributedVvg", pod),
        ("_$s10Foundation20ByteCountFormatStyleV5UnitsV3allAEvgZ", pod),
        ("_$s10Foundation20ByteCountFormatStyleV5UnitsV5bytesAEvgZ", pod),
        ("_$s10Foundation24FloatingPointFormatStyleV13parseStrategyAA0bc5ParseG0VyACyxGGvg", pod),
        ("_$s10Foundation24FloatingPointFormatStyleV6localeACyxGAA6LocaleV_tcfC", pod),
        ("_$s10Foundation24FloatingPointFormatStyleV6localeyACyxGAA6LocaleVF", pod),
        ("_$s10Foundation24FloatingPointFormatStyleV7PercentV6localeAEyx_GAA6LocaleV_tcfC", pod),
        ("_$s10Foundation24FloatingPointFormatStyleV7PercentV9precisionyAEyx_GAA06NumberdE13ConfigurationO9PrecisionVF", pod),
        ("_$s10Foundation24FloatingPointFormatStyleV9precisionyACyxGAA06NumberdE13ConfigurationO9PrecisionVF", pod),
        ("_$s10Foundation30NumberFormatStyleConfigurationO8GroupingV5neverAEvgZ", pod),
        ("_$s10Foundation30NumberFormatStyleConfigurationO9PrecisionV14fractionLengthyAESiFZ", pod),
        ("_$s10Foundation30NumberFormatStyleConfigurationO9PrecisionV14fractionLengthyAExSXRzSi5BoundRtzlFZ", pod),
        ("_$s10Foundation3URLV11FormatStyleV22ComponentDisplayOptionV5neverAGvgZ", pod),
        ("_$s10Foundation3URLV11FormatStyleV6schemeyA2E22ComponentDisplayOptionVF", pod),
        ("_$s10Foundation4DateV11FormatStyleV04TimeD0V7omittedAGvgZ", pod),
        ("_$s10Foundation4DateV11FormatStyleV04TimeD0V9shortenedAGvgZ", pod),
        ("_$s10Foundation4DateV11FormatStyleV0bD0V11abbreviatedAGvgZ", pod),
        ("_$s10Foundation4DateV11FormatStyleV0bD0V4longAGvgZ", pod),
    ]);
}

// ---------------------------------------------------------------- Date.ISO8601FormatStyle

const YEAR: u8 = 1;
const MONTH: u8 = 2;
const WEEK: u8 = 4;
const DAY: u8 = 8;
const TIME: u8 = 16;
const ZONE: u8 = 32;

#[derive(Clone, PartialEq, Hash)]
struct Iso {
    /// What to write; nothing chosen means a whole date and time.
    fields: u8,
    date_dash: bool,
    space_before_time: bool,
    time_colon: bool,
    zone_colon: bool,
    fraction: bool,
    /// An `NSTimeZone`, or 0 for GMT.
    zone: u64,
}
impl Default for Iso {
    fn default() -> Iso {
        Iso { fields: 0, date_dash: true, space_before_time: false, time_colon: true, zone_colon: false, fraction: false, zone: 0 }
    }
}

const REFERENCE: f64 = 978_307_200.0;

/// Year, month and day of a day counted from 1970.
fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let (era, doe) = (z.div_euclid(146_097), z.rem_euclid(146_097));
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + (m <= 2) as i64, m, doy - (153 * mp + 2) / 5 + 1)
}
fn day_number(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let (era, yoe) = (y.div_euclid(400), y.rem_euclid(400));
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + (153 * ((m + 9) % 12) + 2) / 5 + d - 1 - 719_468
}
/// Monday is 1.
fn weekday(days: i64) -> i64 {
    (days + 3).rem_euclid(7) + 1
}
/// The first day of the ISO year's week 1, which is the week with 4 January.
fn first_week(year: i64) -> i64 {
    let fourth = day_number(year, 1, 4);
    fourth - (weekday(fourth) - 1)
}

impl Iso {
    fn chosen(&self) -> u8 {
        if self.fields == 0 { YEAR | MONTH | DAY | TIME | ZONE } else { self.fields }
    }

    /// Seconds the style's zone is ahead of GMT at a time.
    fn offset(&self, since_reference: f64) -> i64 {
        if self.zone == 0 {
            return 0;
        }
        let date = nsdate_from_reference(since_reference);
        let r = objc_msgSend(self.zone as *mut c_void, intern_sel("secondsFromGMTForDate:"), date as usize, 0, 0, 0) as i64;
        obuntu_abi_objc::dispatch::objc_release(date);
        r
    }

    fn format(&self, since_reference: f64) -> String {
        let fields = self.chosen();
        let offset = self.offset(since_reference);
        let mut t = since_reference + REFERENCE;
        let mut millis = 0;
        if self.fraction {
            let all = (t * 1000.0).floor();
            millis = all.rem_euclid(1000.0) as i64;
            t = (all / 1000.0).floor();
        }
        let local = t.floor() as i64 + offset;
        let (days, s) = (local.div_euclid(86_400), local.rem_euclid(86_400));
        let (year, month, day) = civil(days);
        let dash = if self.date_dash { "-" } else { "" };
        let mut date = Vec::new();
        let week_year = (year - 1..=year + 1).rev().find(|&y| first_week(y) <= days).unwrap_or(year);
        if fields & YEAR != 0 {
            date.push(format!("{:04}", if fields & WEEK != 0 { week_year } else { year }));
        }
        if fields & MONTH != 0 {
            date.push(format!("{month:02}"));
        }
        if fields & WEEK != 0 {
            date.push(format!("W{:02}", (days - first_week(week_year)) / 7 + 1));
        }
        if fields & DAY != 0 {
            date.push(match (fields & WEEK != 0, fields & MONTH != 0) {
                (true, _) => format!("{:02}", weekday(days)),
                (_, true) => format!("{day:02}"),
                _ => format!("{:03}", days - day_number(year, 1, 1) + 1),
            });
        }
        let mut out = date.join(dash);
        if fields & TIME != 0 {
            if !out.is_empty() {
                out.push(if self.space_before_time { ' ' } else { 'T' });
            }
            let colon = if self.time_colon { ":" } else { "" };
            out += &format!("{:02}{colon}{:02}{colon}{:02}", s / 3600, s / 60 % 60, s % 60);
            if self.fraction {
                out += &format!(".{millis:03}");
            }
        }
        if fields & ZONE != 0 {
            if offset == 0 {
                out.push('Z');
            } else {
                let (sign, o) = (if offset < 0 { '-' } else { '+' }, offset.abs());
                let colon = if self.zone_colon { ":" } else { "" };
                out += &format!("{sign}{:02}{colon}{:02}", o / 3600, o / 60 % 60);
                if o % 60 != 0 {
                    out += &format!("{colon}{:02}", o % 60);
                }
            }
        }
        out
    }

    /// Seconds since the start of 2001 of the time `text` gives.
    fn parse(&self, text: &str) -> Option<f64> {
        let fields = self.chosen();
        let mut p = Cursor { text: text.trim().as_bytes(), at: 0 };
        let mut separated = false;
        let mut separate = |p: &mut Cursor| -> Option<()> {
            let needed = std::mem::replace(&mut separated, true) && self.date_dash;
            if needed { p.take(b'-') } else { Some(()) }
        };
        let (mut year, mut month, mut day, mut week) = (1970, 1, 1, None);
        if fields & YEAR != 0 {
            separate(&mut p)?;
            year = p.digits(4)?;
        }
        if fields & MONTH != 0 {
            separate(&mut p)?;
            month = p.digits(2)?;
        }
        if fields & WEEK != 0 {
            separate(&mut p)?;
            p.take(b'W')?;
            week = Some(p.digits(2)?);
        }
        if fields & DAY != 0 {
            separate(&mut p)?;
            day = match (week, fields & MONTH != 0) {
                (None, false) => p.digits(3)?,
                (Some(_), _) => p.digits(if p.peek() == Some(b'0') { 2 } else { 1 })?,
                _ => p.digits(2)?,
            };
        }
        let days = match week {
            Some(w) if (1..=53).contains(&w) && (1..=7).contains(&day) => first_week(year) + 7 * (w - 1) + day - 1,
            None if fields & MONTH == 0 && (1..=366).contains(&day) => day_number(year, 1, 1) + day - 1,
            None if (1..=12).contains(&month) && (1..=31).contains(&day) => {
                let n = day_number(year, month, day);
                (civil(n) == (year, month, day)).then_some(n)?
            }
            _ => return None,
        };
        let (mut seconds, mut fraction) = (0, 0.0);
        if fields & TIME != 0 {
            if fields & !(TIME | ZONE) != 0 {
                p.take(if self.space_before_time { b' ' } else { b'T' })?;
            }
            let colon = |p: &mut Cursor| if self.time_colon { p.take(b':') } else { Some(()) };
            let h = p.digits(2)?;
            colon(&mut p)?;
            let m = p.digits(2)?;
            colon(&mut p)?;
            let s = p.digits(2)?;
            if h > 24 || m > 59 || s > 60 {
                return None;
            }
            seconds = h * 3600 + m * 60 + s;
            if self.fraction || p.peek() == Some(b'.') {
                p.take(b'.')?;
                fraction = p.fraction()?;
            }
        }
        let offset = match fields & ZONE != 0 {
            true => p.zone()?,
            // The text says nothing, so it is the style's own zone's time.
            false => self.offset((days * 86_400 + seconds) as f64 - REFERENCE),
        };
        (p.at == p.text.len()).then(|| (days * 86_400 + seconds - offset) as f64 - REFERENCE + fraction)
    }
}

struct Cursor<'a> {
    text: &'a [u8],
    at: usize,
}
impl Cursor<'_> {
    fn peek(&self) -> Option<u8> {
        self.text.get(self.at).copied()
    }
    fn take(&mut self, c: u8) -> Option<()> {
        (self.peek()?.eq_ignore_ascii_case(&c)).then(|| self.at += 1)
    }
    fn digits(&mut self, count: usize) -> Option<i64> {
        let d = self.text.get(self.at..self.at + count)?;
        self.at += count;
        d.iter().all(u8::is_ascii_digit).then(|| d.iter().fold(0, |n, c| n * 10 + (c - b'0') as i64))
    }
    fn fraction(&mut self) -> Option<f64> {
        let start = self.at;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.at += 1;
        }
        let digits = std::str::from_utf8(&self.text[start..self.at]).ok()?;
        format!("0.{digits}").parse().ok().filter(|_| !digits.is_empty())
    }
    /// `Z` or an offset such as `+0100`, `-05:30`.
    fn zone(&mut self) -> Option<i64> {
        if self.take(b'Z').is_some() {
            return Some(0);
        }
        let sign = match self.peek()? {
            b'+' => 1,
            b'-' => -1,
            _ => return None,
        };
        self.at += 1;
        let mut offset = self.digits(2)? * 3600;
        for unit in [60, 1] {
            let start = self.at;
            let _ = self.take(b':');
            if self.peek().is_none_or(|c| !c.is_ascii_digit()) {
                self.at = start;
                break;
            }
            offset += self.digits(2)? * unit;
        }
        Some(sign * offset)
    }
}

/// A style is a reference to its settings, which never change: a changed style is a new one.
fn settings_class() -> &'static BoxClass<Iso> {
    static C: OnceLock<BoxClass<Iso>> = OnceLock::new();
    C.get_or_init(|| BoxClass::new("ISO8601FormatStyle.Storage"))
}
fn iso(p: u64) -> &'static Iso {
    settings_class().get(rd64(p)).unwrap_or_else(|| fatal("not an ISO 8601 format style"))
}
fn store(out: u64, style: Iso) {
    wr64(out, settings_class().make(style));
}

struct Types {
    style: u64,
    date_separator: u64,
    date_time_separator: u64,
    time_separator: u64,
    zone_separator: u64,
}
fn types() -> &'static Types {
    static T: OnceLock<Types> = OnceLock::new();
    T.get_or_init(|| {
        let parent = crate::gtype::module_descriptor("Foundation");
        let d = crate::gtype::plain_descriptor(parent, "ISO8601FormatStyle", false);
        let style = metadata::alloc_type_metadata_with_vwt_args(metadata::make_class_existential_vwt(8), KIND_STRUCT, d as *const c_void, [0; 4]);
        const KEY: &str = "10Foundation4DateV18ISO8601FormatStyleV";
        metadata::register_mangled_type(KEY, style);
        let choice = |name: &str| enums::define(d, name, &format!("{KEY}{}{name}O", name.len()), &[], 2);
        Types {
            style: style as u64,
            date_separator: choice("DateSeparator"),
            date_time_separator: choice("DateTimeSeparator"),
            time_separator: choice("TimeSeparator"),
            zone_separator: choice("TimeZoneSeparator"),
        }
    })
}
/// The cases of every separator, in the order they are declared.
static FIRST: u32 = 0;
static SECOND: u32 = 1;

fn is_first(ty: u64, p: u64) -> bool {
    enum_case(ty, p) == FIRST
}
fn string(f: &SwiftFrame, i: usize) -> String {
    SwiftString { count_and_flags: f.arg(i), object: f.arg(i + 1) }.to_utf8_string()
}

fn parse_into(f: &mut SwiftFrame, style: &Iso, text: &str) {
    match style.parse(text) {
        Some(t) => wr64(f.indirect, t.to_bits()),
        None => {
            let message = format!("Cannot parse {text}. String should adhere to the preferred format of the style, such as {}.", style.format(0.0));
            // NSFormattingError
            f.error = nserror_new("NSCocoaErrorDomain", 2048, &message) as u64;
        }
    }
}

macro_rules! functions {
    ($($entry:ident, $body:ident, [$($symbol:literal),*], |$f:ident| $e:expr;)*) => {
        $(
            extern "C" fn $body($f: &mut SwiftFrame) {
                $e
            }
            crate::swift_entry!($entry, $body);
        )*
        fn register_functions(syms: &mut HashMap<&'static str, usize>) {
            $($(syms.insert($symbol, crate::swift_entry_addr!($entry));)*)*
        }
    };
}
functions! {
    obuntu_aot_iso_default, b_default, [
        "_$s10Foundation11FormatStylePA2A4DateV07ISO8601bC0VRszrlE7iso8601AGvgZ",
        "_$s10Foundation13ParseStrategyPA2A4DateV18ISO8601FormatStyleVRszrlE7iso8601AGvgZ",
        "_$s10Foundation20ParseableFormatStylePA2A4DateV07ISO8601cD0VRszrlE7iso8601AGvgZ"
    ], |f| store(f.indirect, Iso::default());
    obuntu_aot_iso_year, b_year, ["_$s10Foundation4DateV18ISO8601FormatStyleV4yearAEyF"], |f| add(f, YEAR);
    obuntu_aot_iso_month, b_month, ["_$s10Foundation4DateV18ISO8601FormatStyleV5monthAEyF"], |f| add(f, MONTH);
    obuntu_aot_iso_week, b_week, ["_$s10Foundation4DateV18ISO8601FormatStyleV10weekOfYearAEyF"], |f| add(f, WEEK);
    obuntu_aot_iso_day, b_day, ["_$s10Foundation4DateV18ISO8601FormatStyleV3dayAEyF"], |f| add(f, DAY);
    obuntu_aot_iso_time, b_time, ["_$s10Foundation4DateV18ISO8601FormatStyleV4time26includingFractionalSecondsAESb_tF"], |f| {
        let s = iso(f.self_);
        store(f.indirect, Iso { fields: s.fields | TIME, fraction: f.arg(0) & 1 != 0, ..s.clone() });
    };
    obuntu_aot_iso_zone, b_zone, ["_$s10Foundation4DateV18ISO8601FormatStyleV8timeZone9separatorA2E04TimeG9SeparatorO_tF"], |f| {
        let s = iso(f.self_);
        store(f.indirect, Iso { fields: s.fields | ZONE, zone_colon: is_first(types().zone_separator, f.arg(0)), ..s.clone() });
    };
    obuntu_aot_iso_date_separator, b_date_separator, ["_$s10Foundation4DateV18ISO8601FormatStyleV13dateSeparatoryA2E0bG0OF"], |f|
        store(f.indirect, Iso { date_dash: is_first(types().date_separator, f.arg(0)), ..iso(f.self_).clone() });
    obuntu_aot_iso_date_time_separator, b_date_time_separator, ["_$s10Foundation4DateV18ISO8601FormatStyleV17dateTimeSeparatoryA2E0bgH0OF"], |f|
        store(f.indirect, Iso { space_before_time: is_first(types().date_time_separator, f.arg(0)), ..iso(f.self_).clone() });
    obuntu_aot_iso_time_separator, b_time_separator, ["_$s10Foundation4DateV18ISO8601FormatStyleV13timeSeparatoryA2E04TimeG0OF"], |f|
        store(f.indirect, Iso { time_colon: is_first(types().time_separator, f.arg(0)), ..iso(f.self_).clone() });
    // arg0-3 = &separators (date, date and time, time, zone), arg4 = fraction, arg5 = &zone
    obuntu_aot_iso_init, b_init, ["_$s10Foundation4DateV18ISO8601FormatStyleV13dateSeparator0f4TimeG004timeG00i4ZoneG026includingFractionalSeconds0iJ0A2E0bG0O_AE0bhG0OAE0hG0OAE0hjG0OSbAA0hJ0VtcfC"], |f| {
        let t = types();
        store(f.indirect, Iso {
            fields: 0,
            date_dash: is_first(t.date_separator, f.arg(0)),
            space_before_time: is_first(t.date_time_separator, f.arg(1)),
            time_colon: is_first(t.time_separator, f.arg(2)),
            zone_colon: is_first(t.zone_separator, f.arg(3)),
            fraction: f.arg(4) & 1 != 0,
            // Styles are few and a zone is small: it is never given back.
            zone: rd64(f.arg(5)),
        });
    };
    // self = &style, arg0-1 = the text
    obuntu_aot_iso_parse, b_parse, ["_$s10Foundation4DateV18ISO8601FormatStyleV5parseyACSSKF"], |f| {
        let text = string(f, 0);
        parse_into(f, iso(f.self_), &text);
    };
    // self = &style, arg0 = &date
    obuntu_aot_iso_format, b_format, ["_$s10Foundation4DateV18ISO8601FormatStyleV6formatySSACF"], |f| {
        let s = SwiftString::from_bytes(iso(f.self_).format(f64::from_bits(rd64(f.arg(0)))).as_bytes());
        f.ret2(s.count_and_flags, s.object);
    };
    // Witnesses: everything by address
    obuntu_aot_iso_format_w, w_format, [], |f| {
        let s = SwiftString::from_bytes(iso(f.self_).format(f64::from_bits(rd64(f.arg(0)))).as_bytes());
        wr64(f.indirect, s.count_and_flags);
        wr64(f.indirect + 8, s.object);
    };
    obuntu_aot_iso_parse_w, w_parse, [], |f| {
        let p = f.arg(0);
        let text = SwiftString { count_and_flags: rd64(p), object: rd64(p + 8) }.to_utf8_string();
        parse_into(f, iso(f.self_), &text);
    };
    obuntu_aot_iso_strategy_w, w_strategy, [], |f| init_copy(types().style, f.indirect, f.self_);
    obuntu_aot_iso_eq_w, w_eq, [], |f| f.ret1((iso(f.arg(0)) == iso(f.arg(1))) as u64);
    obuntu_aot_iso_hash_value_w, w_hash_value, [], |f| f.ret1(hash(iso(f.self_)));
    obuntu_aot_iso_hash_into_w, w_hash_into, [], |f| crate::hasher::SwiftHasher::at(f.arg(0)).u64(hash(iso(f.self_)));
    obuntu_aot_iso_raw_hash_w, w_raw_hash, [], |f| f.ret1(crate::hasher::hash_u64(f.arg(0), hash(iso(f.self_))));
}
fn add(f: &mut SwiftFrame, field: u8) {
    let s = iso(f.self_);
    store(f.indirect, Iso { fields: s.fields | field, ..s.clone() });
}
fn hash(style: &Iso) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    style.hash(&mut h);
    h.finish()
}

macro_rules! accessors {
    ($($name:ident => $field:ident),*) => {
        $(extern "C" fn $name(_request: usize) -> MetadataResponse {
            MetadataResponse { value: types().$field as *const c_void, state: 0 }
        })*
    };
}
accessors! { m_style => style, m_date => date_separator, m_date_time => date_time_separator, m_time => time_separator, m_zone => zone_separator }

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    use crate::swift_entry_addr as addr;
    table().register_symbols(syms);
    register_functions(syms);
    let (t, protocols) = (types(), table());
    let d = descriptor_of(t.style);
    conformance::define(d, known_protocol("SQ"), None, |_| vec![(1, addr!(obuntu_aot_iso_eq_w) as u64)]);
    conformance::define(d, known_protocol("SH"), None, |ty| {
        vec![
            (1, conforms(ty, known_protocol("SQ"))),
            (2, addr!(obuntu_aot_iso_hash_value_w) as u64),
            (3, addr!(obuntu_aot_iso_hash_into_w) as u64),
            (4, addr!(obuntu_aot_iso_raw_hash_w) as u64),
        ]
    });
    let style = conformance::define(d, protocols.protocol("FormatStyle"), None, |ty| {
        let s = |r| table().slot(r);
        vec![
            (s(STYLE_HASHABLE), conforms(ty, known_protocol("SH"))),
            (s(STYLE_INPUT), known_type("10Foundation4DateV")),
            (s(STYLE_OUTPUT), known_type("SS")),
            (s(FORMAT), addr!(obuntu_aot_iso_format_w) as u64),
            (s(LOCALE), addr!(obuntu_aot_style_locale) as u64),
        ]
    });
    let strategy = conformance::define(d, protocols.protocol("ParseStrategy"), None, |ty| {
        let s = |r| table().slot(r);
        vec![
            (s(STRATEGY_HASHABLE), conforms(ty, known_protocol("SH"))),
            (s(STRATEGY_INPUT), known_type("SS")),
            (s(STRATEGY_OUTPUT), known_type("10Foundation4DateV")),
            (s(PARSE), addr!(obuntu_aot_iso_parse_w) as u64),
        ]
    });
    let parseable = conformance::define(d, protocols.protocol("ParseableFormatStyle"), None, |ty| {
        let s = |r| table().slot(r);
        vec![
            (s(PARSEABLE_STYLE), conforms(ty, table().protocol("FormatStyle"))),
            (s(STRATEGY), ty),
            (s(STRATEGY_CONFORMS), conforms(ty, table().protocol("ParseStrategy"))),
            (s(STRATEGY_GETTER), addr!(obuntu_aot_iso_strategy_w) as u64),
        ]
    });
    const STYLE: &str = "_$s10Foundation4DateV18ISO8601FormatStyleV";
    let mut put = |name: String, value: u64| {
        syms.insert(name.leak(), value as usize);
    };
    for (name, value) in [("AA0dE0AAMc", style), ("AA13ParseStrategyAAMc", strategy), ("AA09ParseabledE0AAMc", parseable), ("Mn", d), ("N", t.style)] {
        put(format!("{STYLE}{name}"), value);
    }
    put(format!("{STYLE}Ma"), m_style as *const () as u64);
    // The types' names as their symbols spell them, with their two cases.
    for (name, ty, accessor, cases) in [
        ("0B9SeparatorO", t.date_separator, m_date as *const () as u64, ["4dash", "7omitted"]),
        ("0B13TimeSeparatorO", t.date_time_separator, m_date_time as *const () as u64, ["5space", "8standard"]),
        ("13TimeSeparatorO", t.time_separator, m_time as *const () as u64, ["5colon", "7omitted"]),
        ("17TimeZoneSeparatorO", t.zone_separator, m_zone as *const () as u64, ["5colon", "7omitted"]),
    ] {
        put(format!("{STYLE}{name}Ma"), accessor);
        put(format!("{STYLE}{name}Mn"), descriptor_of(ty));
        put(format!("{STYLE}{name}N"), ty);
        for (case, tag) in cases.into_iter().zip([&FIRST, &SECOND]) {
            put(format!("{STYLE}{name}{case}yA2GmFWC"), tag as *const u32 as u64);
        }
    }
    let (formatted, parsed) = (addr!(obuntu_aot_style_formatted), addr!(obuntu_aot_strategy_parsed));
    syms.extend([
        ("_$s10Foundation11FormatStylePAAE6localeyxAA6LocaleVF", addr!(obuntu_aot_style_locale)),
        ("_$s10Foundation4DateV9formattedy12FormatOutputQzxAA0D5StyleRzAC0D5InputRtzlF", formatted),
        ("_$s10Foundation20PersonNameComponentsV9formattedy12FormatOutputQzxAA0F5StyleRzAC0F5InputRtzlF", formatted),
        ("_$ss8DurationV10FoundationE9formattedy12FormatOutputQzxAC0D5StyleRzAB0D5InputRtzlF", formatted),
        ("_$sSo9NSDecimala10FoundationE9formattedy12FormatOutputQzxAC0D5StyleRzAB0D5InputRtzlF", formatted),
        ("_$s10Foundation4DateV_8strategyAC10ParseInputQz_xtKcAA0D8StrategyRzAC0D6OutputRtzlufC", parsed),
        ("_$s10Foundation3URLV_8strategyAC10ParseInputQz_xtKcAA0D8StrategyRzAC0D6OutputRtzlufC", parsed),
    ]);
    register_extra_format_styles(syms);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_dates_are_written_and_read() {
        let s = Iso::default();
        let t = s.parse("2026-10-27T11:34:32Z").unwrap();
        assert_eq!(t + REFERENCE, 1_793_100_872.0);
        assert_eq!(s.format(t), "2026-10-27T11:34:32Z");
        assert_eq!(s.parse("2026-10-27T13:04:32+0130"), Some(t));
        assert_eq!(s.parse("2026-10-27T06:34:32-05:00"), Some(t));
        assert_eq!(s.parse("2022-06-08T07:54:53.578760Z").map(|t| ((t.fract() + 1.0).fract() * 1000.0).round()), Some(579.0));
        for wrong in ["2026-13-01T00:00:00Z", "2026-02-30T00:00:00Z", "2026-10-27", "2026-10-27T11:34:32", "2026-10-27T11:34:32Zx", ""] {
            assert_eq!(s.parse(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn chosen_fields_and_separators_apply() {
        let t = Iso::default().parse("2027-01-02T03:04:05Z").unwrap();
        let date = Iso { fields: YEAR | MONTH | DAY, date_dash: false, ..Default::default() };
        assert_eq!((date.format(t), date.parse("20270102")), ("20270102".into(), Some(t - 11_045.0)));
        // 2 January 2027 is the Saturday of the last week of 2026.
        let week = Iso { fields: YEAR | WEEK | DAY, ..Default::default() };
        assert_eq!((week.format(t), week.parse("2026-W53-06")), ("2026-W53-06".into(), Some(t - 11_045.0)));
        assert_eq!(Iso { fields: YEAR | DAY, ..Default::default() }.format(t), "2027-002");
        let time = Iso { fields: TIME, fraction: true, ..Default::default() };
        assert_eq!(time.format(t + 0.25), "03:04:05.250");
    }

    #[test]
    fn apps_reach_the_style_through_its_protocols() {
        let mut syms = HashMap::new();
        crate::register_symbols(&mut syms);
        let f = |name: &str| syms[name] as u64;
        let (mut style, mut dated) = ([0u64], [0u64]);
        let (s, d) = (style.as_mut_ptr() as u64, dated.as_mut_ptr() as u64);
        call(f("_$s10Foundation13ParseStrategyPA2A4DateV18ISO8601FormatStyleVRszrlE7iso8601AGvgZ"), 0, s, &[]);
        call(f("_$s10Foundation4DateV18ISO8601FormatStyleV4time26includingFractionalSecondsAESb_tF"), s, d, &[1]);
        let ty = types().style;
        let text = |t: &str| {
            let s = SwiftString::from_bytes(t.as_bytes());
            [s.count_and_flags, s.object]
        };
        let (wt, mut date) = (conforms(ty, table().protocol("ParseStrategy")), [0u64]);
        let init = f("_$s10Foundation4DateV_8strategyAC10ParseInputQz_xtKcAA0D8StrategyRzAC0D6OutputRtzlufC");
        let given = text("2001-01-01T00:00:10Z");
        assert_eq!(call(init, 0, date.as_mut_ptr() as u64, &[given.as_ptr() as u64, s, ty, wt]).error, 0);
        assert_eq!(f64::from_bits(date[0]), 10.0);
        let (wt, mut out) = (conforms(ty, table().protocol("FormatStyle")), [0u64; 2]);
        let formatted = f("_$s10Foundation4DateV9formattedy12FormatOutputQzxAA0D5StyleRzAC0D5InputRtzlF");
        call(formatted, date.as_ptr() as u64, out.as_mut_ptr() as u64, &[d, ty, wt]);
        assert_eq!(SwiftString { count_and_flags: out[0], object: out[1] }.to_utf8_string(), "00:00:10.000");
        let (bad, mut again) = (text("soon"), [0u64]);
        call(f("_$s10Foundation13ParseStrategyPA2A4DateV18ISO8601FormatStyleVRszrlE7iso8601AGvgZ"), 0, again.as_mut_ptr() as u64, &[]);
        let wt = conforms(ty, table().protocol("ParseStrategy"));
        assert_ne!(call(init, 0, date.as_mut_ptr() as u64, &[bad.as_ptr() as u64, again.as_ptr() as u64, ty, wt]).error, 0);
    }
}
