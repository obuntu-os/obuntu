//! `NumberFormatStyleConfiguration`, `IntegerFormatStyle`, `FloatingPointFormatStyle`
//! (including `.Percent` and `.Currency`), and `BinaryInteger` / `BinaryFloatingPoint` /
//! `Sequence` `.formatted(...)` extensions.

use crate::conformance;
use crate::format_style::{self as fs, FORMAT, LOCALE, PARSEABLE_STYLE, STRATEGY, STRATEGY_CONFORMS, STRATEGY_GETTER, STYLE_HASHABLE, STYLE_INPUT, STYLE_OUTPUT};
use crate::gtype;
use crate::metadata::{self, MetadataResponse, KIND_STRUCT};
use crate::rt::*;
use crate::stdlib::SwiftString;
use crate::swiftcc::SwiftFrame;
use std::collections::HashMap;
use std::ffi::c_void;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::OnceLock;

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
enum NumberKind {
    Integer,
    Float,
    Percent,
    Currency(String),
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
struct NumberStyle {
    kind: NumberKind,
    grouping: u8, // 0 = automatic, 1 = never
    notation: u8, // 0 = automatic, 1 = scientific, 2 = compactName
    min_frac: Option<usize>,
    max_frac: Option<usize>,
}

impl NumberStyle {
    fn new(kind: NumberKind) -> Self {
        let (min_frac, max_frac) = match &kind {
            NumberKind::Integer => (None, None),
            NumberKind::Float => (None, Some(6)),
            NumberKind::Percent => (None, Some(0)),
            NumberKind::Currency(_) => (Some(2), Some(2)),
        };
        Self { kind, grouping: 0, notation: 0, min_frac, max_frac }
    }

    fn format_f64(&self, mut value: f64) -> String {
        if value.is_nan() {
            return "NaN".into();
        }
        if value.is_infinite() {
            return if value.is_sign_negative() { "-∞".into() } else { "∞".into() };
        }
        if matches!(self.kind, NumberKind::Percent) {
            value *= 100.0;
        }
        if self.notation == 1 {
            let max_f = self.max_frac.unwrap_or(6);
            let s = format!("{value:.max_f$e}");
            return self.decorate(s);
        }
        let mut suffix = "";
        if self.notation == 2 {
            let abs = value.abs();
            if abs >= 1e12 {
                value /= 1e12;
                suffix = "T";
            } else if abs >= 1e9 {
                value /= 1e9;
                suffix = "B";
            } else if abs >= 1e6 {
                value /= 1e6;
                suffix = "M";
            } else if abs >= 1e3 {
                value /= 1e3;
                suffix = "K";
            }
        }
        let neg = value.is_sign_negative() && value != 0.0;
        let abs = value.abs();
        let min_f = self.min_frac.unwrap_or(0);
        let max_f = self.max_frac.unwrap_or(if suffix.is_empty() { 6 } else { 1 }).max(min_f);
        let raw = format!("{abs:.max_f$}");
        let (int_part, frac_part) = match raw.split_once('.') {
            Some((i, f)) => {
                let mut f = f.to_owned();
                while f.len() > min_f && f.ends_with('0') {
                    f.pop();
                }
                (i.to_owned(), f)
            }
            None => (raw, String::new()),
        };
        let grouped = if self.grouping == 0 && suffix.is_empty() && int_part.len() > 3 {
            insert_commas(&int_part)
        } else {
            int_part
        };
        let mut num = String::new();
        if neg {
            num.push('-');
        }
        num.push_str(&grouped);
        if !frac_part.is_empty() {
            num.push('.');
            num.push_str(&frac_part);
        }
        num.push_str(suffix);
        self.decorate(num)
    }

    fn format_i128(&self, value: i128) -> String {
        if self.notation != 0 || matches!(self.kind, NumberKind::Percent | NumberKind::Currency(_)) || self.min_frac.unwrap_or(0) > 0 {
            return self.format_f64(value as f64);
        }
        let neg = value < 0;
        let digits = value.unsigned_abs().to_string();
        let grouped = if self.grouping == 0 && digits.len() > 3 {
            insert_commas(&digits)
        } else {
            digits
        };
        if neg { format!("-{grouped}") } else { grouped }
    }

    fn decorate(&self, mut num: String) -> String {
        match &self.kind {
            NumberKind::Percent => {
                num.push('%');
                num
            }
            NumberKind::Currency(code) => {
                let sym = match code.as_str() {
                    "USD" => "$",
                    "EUR" => "€",
                    "GBP" => "£",
                    "JPY" | "CNY" => "¥",
                    _ => "",
                };
                let (sign, rest) = match num.strip_prefix('-') {
                    Some(r) => ("-", r),
                    None => ("", num.as_str()),
                };
                if !sym.is_empty() {
                    format!("{sign}{sym}{rest}")
                } else {
                    format!("{sign}{code}\u{00a0}{rest}")
                }
            }
            _ => num,
        }
    }
}

fn insert_commas(digits: &str) -> String {
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    let len = digits.len();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (len - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn style_box() -> &'static BoxClass<NumberStyle> {
    static B: OnceLock<BoxClass<NumberStyle>> = OnceLock::new();
    B.get_or_init(|| BoxClass::new("NumberFormatStyle.Storage"))
}

fn get_style(p: u64) -> &'static NumberStyle {
    style_box().get(rd64(p)).unwrap_or_else(|| fatal("not a number format style"))
}

fn store_style(out: u64, s: NumberStyle) {
    wr64(out, style_box().make(s));
}

fn hash_style(s: &NumberStyle) -> u64 {
    let mut h = DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

fn read_float_value(ptr: u64, ty: u64) -> f64 {
    match size_of(ty) {
        4 => f32::from_bits(rd32(ptr)) as f64,
        2 => {
            let bits = unsafe { *(ptr as *const u16) } as u32;
            let (sign, exp, frac) = (bits >> 15 << 31, (bits >> 10) & 0x1f, bits & 0x3ff);
            let f = match exp {
                0 => f32::from_bits(sign | 0x3380_0000) * frac as f32,
                31 => f32::from_bits(sign | 0x7f80_0000 | (frac << 13)),
                _ => f32::from_bits(sign | ((exp + 112) << 23) | (frac << 13)),
            };
            f as f64
        }
        _ => f64::from_bits(rd64(ptr)),
    }
}

fn format_value(style: &NumberStyle, val_ptr: u64, val_ty: u64) -> String {
    if let Some(i) = crate::concurrency::integer_value(val_ptr, val_ty) {
        style.format_i128(i)
    } else {
        style.format_f64(read_float_value(val_ptr, val_ty))
    }
}

// ---------------------------------------------------------------- Types & descriptors

struct ConfigTypes {
    grouping: u64,
    notation: u64,
    precision: u64,
    int_style_desc: u64,
    fp_style_desc: u64,
    fp_percent_desc: u64,
    fp_currency_desc: u64,
}

fn one_ref(descriptor: *const c_void, args: &[usize]) -> *const c_void {
    let mut fixed = [0usize; 4];
    for (dst, &src) in fixed.iter_mut().zip(args) {
        *dst = src;
    }
    metadata::alloc_type_metadata_with_vwt_args(
        metadata::make_class_existential_vwt(8),
        KIND_STRUCT,
        descriptor,
        fixed,
    )
}

fn config_types() -> &'static ConfigTypes {
    static T: OnceLock<ConfigTypes> = OnceLock::new();
    T.get_or_init(|| {
        let foundation = gtype::module_descriptor("Foundation");
        let cfg = gtype::plain_descriptor(foundation, "NumberFormatStyleConfiguration", false);
        let pod = |parent: u64, name: &str, key: &'static str, size: usize| -> u64 {
            let d = gtype::plain_descriptor(parent, name, false);
            let vwt = metadata::make_pod_vwt(size, 8);
            let md = metadata::alloc_type_metadata_with_vwt(vwt, KIND_STRUCT, d as *const c_void, 0, 0);
            metadata::register_mangled_type(key, md);
            md as u64
        };
        let grouping = pod(cfg, "Grouping", "10Foundation30NumberFormatStyleConfigurationO8GroupingV", 8);
        let notation = pod(cfg, "Notation", "10Foundation30NumberFormatStyleConfigurationO8NotationV", 8);
        let precision = pod(cfg, "Precision", "10Foundation30NumberFormatStyleConfigurationO9PrecisionV", 16);

        let int_style_desc = gtype::struct_descriptor(foundation, "IntegerFormatStyle", 1, &[], 0, one_ref);
        metadata::register_host_generic_name("10Foundation18IntegerFormatStyleV", int_style_desc as *const c_void);

        let fp_style_desc = gtype::struct_descriptor(foundation, "FloatingPointFormatStyle", 1, &[], 0, one_ref);
        metadata::register_host_generic_name("10Foundation24FloatingPointFormatStyleV", fp_style_desc as *const c_void);

        let fp_percent_desc = gtype::struct_descriptor(fp_style_desc, "Percent", 1, &[], 0, one_ref);
        metadata::register_host_generic_name("10Foundation24FloatingPointFormatStyleV7PercentV", fp_percent_desc as *const c_void);

        let fp_currency_desc = gtype::struct_descriptor(fp_style_desc, "Currency", 1, &[], 0, one_ref);
        metadata::register_host_generic_name("10Foundation24FloatingPointFormatStyleV8CurrencyV", fp_currency_desc as *const c_void);

        ConfigTypes { grouping, notation, precision, int_style_desc, fp_style_desc, fp_percent_desc, fp_currency_desc }
    })
}

extern "C" fn ma_grouping(_: usize) -> MetadataResponse {
    MetadataResponse { value: config_types().grouping as *const c_void, state: 0 }
}
extern "C" fn ma_notation(_: usize) -> MetadataResponse {
    MetadataResponse { value: config_types().notation as *const c_void, state: 0 }
}
extern "C" fn ma_precision(_: usize) -> MetadataResponse {
    MetadataResponse { value: config_types().precision as *const c_void, state: 0 }
}
extern "C" fn ma_int_style(_: usize, val: usize, wt: usize) -> MetadataResponse {
    gtype::access(config_types().int_style_desc, [val, wt, 0])
}
extern "C" fn ma_fp_style(_: usize, val: usize, wt: usize) -> MetadataResponse {
    gtype::access(config_types().fp_style_desc, [val, wt, 0])
}
extern "C" fn ma_fp_percent(_: usize, val: usize, wt: usize) -> MetadataResponse {
    gtype::access(config_types().fp_percent_desc, [val, wt, 0])
}
extern "C" fn ma_fp_currency(_: usize, val: usize, wt: usize) -> MetadataResponse {
    gtype::access(config_types().fp_currency_desc, [val, wt, 0])
}

// ---------------------------------------------------------------- Configuration builders

extern "C" fn b_grouping_auto(f: &mut SwiftFrame) { wr64(f.indirect, 0); }
extern "C" fn b_grouping_never(f: &mut SwiftFrame) { wr64(f.indirect, 1); }
extern "C" fn b_notation_auto(f: &mut SwiftFrame) { wr64(f.indirect, 0); }
extern "C" fn b_notation_sci(f: &mut SwiftFrame) { wr64(f.indirect, 1); }
extern "C" fn b_notation_compact(f: &mut SwiftFrame) { wr64(f.indirect, 2); }
crate::swift_entry!(obuntu_aot_nf_grouping_auto, b_grouping_auto);
crate::swift_entry!(obuntu_aot_nf_grouping_never, b_grouping_never);
crate::swift_entry!(obuntu_aot_nf_notation_auto, b_notation_auto);
crate::swift_entry!(obuntu_aot_nf_notation_sci, b_notation_sci);
crate::swift_entry!(obuntu_aot_nf_notation_compact, b_notation_compact);

fn write_precision(out: u64, min_f: i32, max_f: i32) {
    wr32(out, min_f as u32);
    wr32(out + 4, max_f as u32);
    wr64(out + 8, u64::MAX);
}

fn read_precision(ptr: u64) -> (Option<usize>, Option<usize>) {
    let min_f = rd32(ptr) as i32;
    let max_f = rd32(ptr + 4) as i32;
    (
        (min_f >= 0).then_some(min_f as usize),
        (max_f >= 0).then_some(max_f as usize),
    )
}

extern "C" fn b_prec_frac_int(f: &mut SwiftFrame) {
    let n = (f.arg(0) as isize).clamp(0, 100) as i32;
    write_precision(f.indirect, n, n);
}
crate::swift_entry!(obuntu_aot_nf_prec_frac_int, b_prec_frac_int);

extern "C" fn b_prec_frac_range(f: &mut SwiftFrame) {
    let (range_ptr, range_ty) = (f.arg(0), f.arg(1));
    let name = type_name(range_ty);
    let (min_f, max_f) = if name.contains("ClosedRange") {
        (rd64(range_ptr) as i64, rd64(range_ptr + 8) as i64)
    } else if name.contains("PartialRangeThrough") {
        (0, rd64(range_ptr) as i64)
    } else if name.contains("PartialRangeUpTo") {
        (0, (rd64(range_ptr) as i64 - 1).max(0))
    } else if name.contains("PartialRangeFrom") {
        (rd64(range_ptr) as i64, -1)
    } else {
        // Half-open Range<Int>
        let lo = rd64(range_ptr) as i64;
        let hi = rd64(range_ptr + 8) as i64;
        (lo, (hi - 1).max(lo))
    };
    let lo = min_f.clamp(0, 100) as i32;
    let hi = if max_f < 0 { -1 } else { max_f.clamp(0, 100) as i32 };
    write_precision(f.indirect, lo, hi);
}
crate::swift_entry!(obuntu_aot_nf_prec_frac_range, b_prec_frac_range);

// ---------------------------------------------------------------- Style constructors & modifiers

extern "C" fn b_init_int(f: &mut SwiftFrame) { store_style(f.indirect, NumberStyle::new(NumberKind::Integer)); }
extern "C" fn b_init_fp(f: &mut SwiftFrame) { store_style(f.indirect, NumberStyle::new(NumberKind::Float)); }
extern "C" fn b_init_percent(f: &mut SwiftFrame) { store_style(f.indirect, NumberStyle::new(NumberKind::Percent)); }
extern "C" fn b_init_currency(f: &mut SwiftFrame) {
    let code = SwiftString { count_and_flags: f.arg(0), object: f.arg(1) }.to_utf8_string();
    store_style(f.indirect, NumberStyle::new(NumberKind::Currency(code)));
}
crate::swift_entry!(obuntu_aot_nf_init_int, b_init_int);
crate::swift_entry!(obuntu_aot_nf_init_fp, b_init_fp);
crate::swift_entry!(obuntu_aot_nf_init_percent, b_init_percent);
crate::swift_entry!(obuntu_aot_nf_init_currency, b_init_currency);

extern "C" fn b_with_locale(f: &mut SwiftFrame) {
    let s = get_style(f.self_).clone();
    store_style(f.indirect, s);
}
extern "C" fn b_with_grouping(f: &mut SwiftFrame) {
    let mut s = get_style(f.self_).clone();
    s.grouping = rd64(f.arg(0)) as u8;
    store_style(f.indirect, s);
}
extern "C" fn b_with_notation(f: &mut SwiftFrame) {
    let mut s = get_style(f.self_).clone();
    s.notation = rd64(f.arg(0)) as u8;
    store_style(f.indirect, s);
}
extern "C" fn b_with_precision(f: &mut SwiftFrame) {
    let mut s = get_style(f.self_).clone();
    let (min_f, max_f) = read_precision(f.arg(0));
    s.min_frac = min_f;
    s.max_frac = max_f;
    store_style(f.indirect, s);
}
crate::swift_entry!(obuntu_aot_nf_with_locale, b_with_locale);
crate::swift_entry!(obuntu_aot_nf_with_grouping, b_with_grouping);
crate::swift_entry!(obuntu_aot_nf_with_notation, b_with_notation);
crate::swift_entry!(obuntu_aot_nf_with_precision, b_with_precision);

// Direct `FloatingPointFormatStyle.format(_ value: Value) -> String`:
// self = &style, arg(0) = &value, arg(1) = Value metadata
extern "C" fn b_format_direct(f: &mut SwiftFrame) {
    let text = format_value(get_style(f.self_), f.arg(0), f.arg(1));
    let s = SwiftString::from_bytes(text.as_bytes());
    f.ret2(s.count_and_flags, s.object);
}
crate::swift_entry!(obuntu_aot_nf_format_direct, b_format_direct);

// Witness `FormatStyle.format`:
// self = &style, indirect = &mut SwiftString, arg(0) = &value, arg(1) = Self (style metadata)
extern "C" fn w_format(f: &mut SwiftFrame) {
    let val_ty = generic_arg(f.arg(1), 0);
    let text = format_value(get_style(f.self_), f.arg(0), val_ty);
    let s = SwiftString::from_bytes(text.as_bytes());
    wr64(f.indirect, s.count_and_flags);
    wr64(f.indirect + 8, s.object);
}
extern "C" fn w_eq(f: &mut SwiftFrame) {
    f.ret1(u64::from(get_style(f.arg(0)) == get_style(f.arg(1))));
}
extern "C" fn w_hash_value(f: &mut SwiftFrame) {
    f.ret1(hash_style(get_style(f.self_)));
}
extern "C" fn w_hash_into(f: &mut SwiftFrame) {
    crate::hasher::SwiftHasher::at(f.arg(0)).u64(hash_style(get_style(f.self_)));
}
extern "C" fn w_raw_hash(f: &mut SwiftFrame) {
    f.ret1(crate::hasher::hash_u64(f.arg(0), hash_style(get_style(f.self_))));
}
extern "C" fn w_strategy(f: &mut SwiftFrame) {
    let s = get_style(f.self_).clone();
    store_style(f.indirect, s);
}
crate::swift_entry!(obuntu_aot_nf_w_format, w_format);
crate::swift_entry!(obuntu_aot_nf_w_eq, w_eq);
crate::swift_entry!(obuntu_aot_nf_w_hash_value, w_hash_value);
crate::swift_entry!(obuntu_aot_nf_w_hash_into, w_hash_into);
crate::swift_entry!(obuntu_aot_nf_w_raw_hash, w_raw_hash);
crate::swift_entry!(obuntu_aot_nf_w_strategy, w_strategy);

// `BinaryInteger.formatted() -> String`: self = &value, arg(0) = Self metadata
extern "C" fn b_int_formatted_default(f: &mut SwiftFrame) {
    let text = format_value(&NumberStyle::new(NumberKind::Integer), f.self_, f.arg(0));
    let s = SwiftString::from_bytes(text.as_bytes());
    f.ret2(s.count_and_flags, s.object);
}
// `BinaryFloatingPoint.formatted() -> String`: self = &value, arg(0) = Self metadata
extern "C" fn b_fp_formatted_default(f: &mut SwiftFrame) {
    let text = format_value(&NumberStyle::new(NumberKind::Float), f.self_, f.arg(0));
    let s = SwiftString::from_bytes(text.as_bytes());
    f.ret2(s.count_and_flags, s.object);
}
// `Protocol.formatted<S: FormatStyle>(_ style: S)`:
// self = &value, indirect = @out S.FormatOutput, arg(0) = &style, arg(1) = Self, arg(2) = S,
// arg(3) = Self: Proto, arg(4) = S: FormatStyle
extern "C" fn b_proto_formatted(f: &mut SwiftFrame) {
    let (style, style_ty, style_wt) = (f.arg(0), f.arg(2), f.arg(4));
    call(fs::table().witness(style_wt, FORMAT), style, f.indirect, &[f.self_, style_ty, style_wt]);
}
crate::swift_entry!(obuntu_aot_int_formatted_default, b_int_formatted_default);
crate::swift_entry!(obuntu_aot_fp_formatted_default, b_fp_formatted_default);
crate::swift_entry!(obuntu_aot_proto_formatted, b_proto_formatted);

fn define_style_conformances(desc: u64) -> (u64, u64) {
    use crate::swift_entry_addr as addr;
    conformance::define(desc, known_protocol("SQ"), None, |_| vec![(1, addr!(obuntu_aot_nf_w_eq) as u64)]);
    conformance::define(desc, known_protocol("SH"), None, |ty| {
        vec![
            (1, conforms(ty, known_protocol("SQ"))),
            (2, addr!(obuntu_aot_nf_w_hash_value) as u64),
            (3, addr!(obuntu_aot_nf_w_hash_into) as u64),
            (4, addr!(obuntu_aot_nf_w_raw_hash) as u64),
        ]
    });
    let style = conformance::define(desc, fs::table().protocol("FormatStyle"), None, |ty| {
        let s = |r| fs::table().slot(r);
        vec![
            (s(STYLE_HASHABLE), conforms(ty, known_protocol("SH"))),
            (s(STYLE_INPUT), generic_arg(ty, 0)),
            (s(STYLE_OUTPUT), known_type("SS")),
            (s(FORMAT), addr!(obuntu_aot_nf_w_format) as u64),
            (s(LOCALE), addr!(obuntu_aot_nf_with_locale) as u64),
        ]
    });
    let parseable = conformance::define(desc, fs::table().protocol("ParseableFormatStyle"), None, |ty| {
        let s = |r| fs::table().slot(r);
        vec![
            (s(PARSEABLE_STYLE), conforms(ty, fs::table().protocol("FormatStyle"))),
            (s(STRATEGY), ty),
            (s(STRATEGY_CONFORMS), 0),
            (s(STRATEGY_GETTER), addr!(obuntu_aot_nf_w_strategy) as u64),
        ]
    });
    (style, parseable)
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    use crate::swift_entry_addr as addr;
    let t = config_types();
    let (int_fs, int_pfs) = define_style_conformances(t.int_style_desc);
    let (fp_fs, fp_pfs) = define_style_conformances(t.fp_style_desc);
    let (pct_fs, _) = define_style_conformances(t.fp_percent_desc);
    let (cur_fs, _) = define_style_conformances(t.fp_currency_desc);

    syms.extend([
        // NumberFormatStyleConfiguration
        ("_$s10Foundation30NumberFormatStyleConfigurationO8GroupingVMa", ma_grouping as *const () as usize),
        ("_$s10Foundation30NumberFormatStyleConfigurationO8GroupingVMn", descriptor_of(t.grouping) as usize),
        ("_$s10Foundation30NumberFormatStyleConfigurationO8GroupingVN", t.grouping as usize),
        ("_$s10Foundation30NumberFormatStyleConfigurationO8GroupingV9automaticAEvgZ", addr!(obuntu_aot_nf_grouping_auto)),
        ("_$s10Foundation30NumberFormatStyleConfigurationO8GroupingV5neverAEvgZ", addr!(obuntu_aot_nf_grouping_never)),
        ("_$s10Foundation30NumberFormatStyleConfigurationO8NotationVMa", ma_notation as *const () as usize),
        ("_$s10Foundation30NumberFormatStyleConfigurationO8NotationVMn", descriptor_of(t.notation) as usize),
        ("_$s10Foundation30NumberFormatStyleConfigurationO8NotationVN", t.notation as usize),
        ("_$s10Foundation30NumberFormatStyleConfigurationO8NotationV9automaticAEvgZ", addr!(obuntu_aot_nf_notation_auto)),
        ("_$s10Foundation30NumberFormatStyleConfigurationO8NotationV10scientificAEvgZ", addr!(obuntu_aot_nf_notation_sci)),
        ("_$s10Foundation30NumberFormatStyleConfigurationO8NotationV11compactNameAEvgZ", addr!(obuntu_aot_nf_notation_compact)),
        ("_$s10Foundation30NumberFormatStyleConfigurationO9PrecisionVMa", ma_precision as *const () as usize),
        ("_$s10Foundation30NumberFormatStyleConfigurationO9PrecisionVMn", descriptor_of(t.precision) as usize),
        ("_$s10Foundation30NumberFormatStyleConfigurationO9PrecisionVN", t.precision as usize),
        ("_$s10Foundation30NumberFormatStyleConfigurationO9PrecisionV14fractionLengthyAESiFZ", addr!(obuntu_aot_nf_prec_frac_int)),
        ("_$s10Foundation30NumberFormatStyleConfigurationO9PrecisionV14fractionLengthyAExSXRzSi5BoundRtzlFZ", addr!(obuntu_aot_nf_prec_frac_range)),
        // IntegerFormatStyle
        ("_$s10Foundation18IntegerFormatStyleVMa", ma_int_style as *const () as usize),
        ("_$s10Foundation18IntegerFormatStyleVMn", t.int_style_desc as usize),
        ("_$s10Foundation18IntegerFormatStyleV6localeACyxGAA6LocaleV_tcfC", addr!(obuntu_aot_nf_init_int)),
        ("_$s10Foundation18IntegerFormatStyleV6localeyACyxGAA6LocaleVF", addr!(obuntu_aot_nf_with_locale)),
        ("_$s10Foundation18IntegerFormatStyleV8groupingyACyxGAA06NumbercD13ConfigurationO8GroupingVF", addr!(obuntu_aot_nf_with_grouping)),
        ("_$s10Foundation18IntegerFormatStyleV8notationyACyxGAA06NumbercD13ConfigurationO8NotationVF", addr!(obuntu_aot_nf_with_notation)),
        ("_$s10Foundation18IntegerFormatStyleV9precisionyACyxGAA06NumbercD13ConfigurationO9PrecisionVF", addr!(obuntu_aot_nf_with_precision)),
        ("_$s10Foundation18IntegerFormatStyleV6formatySSxF", addr!(obuntu_aot_nf_format_direct)),
        ("_$s10Foundation18IntegerFormatStyleVyxGAA0cD0AAMc", int_fs as usize),
        ("_$s10Foundation18IntegerFormatStyleVyxGAA09ParseablecD0AAMc", int_pfs as usize),
        // FloatingPointFormatStyle
        ("_$s10Foundation24FloatingPointFormatStyleVMa", ma_fp_style as *const () as usize),
        ("_$s10Foundation24FloatingPointFormatStyleVMn", t.fp_style_desc as usize),
        ("_$s10Foundation24FloatingPointFormatStyleV6localeACyxGAA6LocaleV_tcfC", addr!(obuntu_aot_nf_init_fp)),
        ("_$s10Foundation24FloatingPointFormatStyleV6localeyACyxGAA6LocaleVF", addr!(obuntu_aot_nf_with_locale)),
        ("_$s10Foundation24FloatingPointFormatStyleV8groupingyACyxGAA06NumberdE13ConfigurationO8GroupingVF", addr!(obuntu_aot_nf_with_grouping)),
        ("_$s10Foundation24FloatingPointFormatStyleV8notationyACyxGAA06NumberdE13ConfigurationO8NotationVF", addr!(obuntu_aot_nf_with_notation)),
        ("_$s10Foundation24FloatingPointFormatStyleV9precisionyACyxGAA06NumberdE13ConfigurationO9PrecisionVF", addr!(obuntu_aot_nf_with_precision)),
        ("_$s10Foundation24FloatingPointFormatStyleV6formatySSxF", addr!(obuntu_aot_nf_format_direct)),
        ("_$s10Foundation24FloatingPointFormatStyleVyxGAA0dE0AAMc", fp_fs as usize),
        ("_$s10Foundation24FloatingPointFormatStyleVyxGAA09ParseabledE0AAMc", fp_pfs as usize),
        // FloatingPointFormatStyle.Percent
        ("_$s10Foundation24FloatingPointFormatStyleV7PercentVMa", ma_fp_percent as *const () as usize),
        ("_$s10Foundation24FloatingPointFormatStyleV7PercentVMn", t.fp_percent_desc as usize),
        ("_$s10Foundation24FloatingPointFormatStyleV7PercentV6localeAEyx_GAA6LocaleV_tcfC", addr!(obuntu_aot_nf_init_percent)),
        ("_$s10Foundation24FloatingPointFormatStyleV7PercentV6localeyAEyx_GAA6LocaleVF", addr!(obuntu_aot_nf_with_locale)),
        ("_$s10Foundation24FloatingPointFormatStyleV7PercentV8groupingyAEyx_GAA06NumberdE13ConfigurationO8GroupingVF", addr!(obuntu_aot_nf_with_grouping)),
        ("_$s10Foundation24FloatingPointFormatStyleV7PercentV8notationyAEyx_GAA06NumberdE13ConfigurationO8NotationVF", addr!(obuntu_aot_nf_with_notation)),
        ("_$s10Foundation24FloatingPointFormatStyleV7PercentV9precisionyAEyx_GAA06NumberdE13ConfigurationO9PrecisionVF", addr!(obuntu_aot_nf_with_precision)),
        ("_$s10Foundation24FloatingPointFormatStyleV7PercentV6formatySSxF", addr!(obuntu_aot_nf_format_direct)),
        ("_$s10Foundation24FloatingPointFormatStyleV7PercentVyx_GAA0dE0AAMc", pct_fs as usize),
        // FloatingPointFormatStyle.Currency
        ("_$s10Foundation24FloatingPointFormatStyleV8CurrencyVMa", ma_fp_currency as *const () as usize),
        ("_$s10Foundation24FloatingPointFormatStyleV8CurrencyVMn", t.fp_currency_desc as usize),
        ("_$s10Foundation24FloatingPointFormatStyleV8CurrencyV4code6localeAEyx_GSS_AA6LocaleVtcfC", addr!(obuntu_aot_nf_init_currency)),
        ("_$s10Foundation24FloatingPointFormatStyleV8CurrencyV6localeyAEyx_GAA6LocaleVF", addr!(obuntu_aot_nf_with_locale)),
        ("_$s10Foundation24FloatingPointFormatStyleV8CurrencyV9precisionyAEyx_GAA06NumberdE13ConfigurationO9PrecisionVF", addr!(obuntu_aot_nf_with_precision)),
        ("_$s10Foundation24FloatingPointFormatStyleV8CurrencyV6formatySSxF", addr!(obuntu_aot_nf_format_direct)),
        ("_$s10Foundation24FloatingPointFormatStyleV8CurrencyVyx_GAA0dE0AAMc", cur_fs as usize),
        // BinaryInteger / BinaryFloatingPoint / Sequence `.formatted(...)`
        ("_$sSz10FoundationE9formattedSSyF", addr!(obuntu_aot_int_formatted_default)),
        ("_$sSB10FoundationE9formattedSSyF", addr!(obuntu_aot_fp_formatted_default)),
        ("_$sSz10FoundationE9formattedy12FormatOutputQyd__qd__0C5InputQyd__RszAA0C5StyleRd__lF", addr!(obuntu_aot_proto_formatted)),
        ("_$sSB10FoundationE9formattedy12FormatOutputQyd__qd__0C5InputQyd__RszAA0C5StyleRd__lF", addr!(obuntu_aot_proto_formatted)),
        ("_$sST10FoundationE9formattedy12FormatOutputQyd__qd__0C5InputQyd__RszAA0C5StyleRd__lF", addr!(obuntu_aot_proto_formatted)),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::combine::tests::{symbols, BOTH};

    #[test]
    fn number_format_styles_format_integers_floats_percent_and_currency() {
        symbols();
        let int_ty = known_type("Si");
        let dbl_ty = known_type("Sd");
        let fp_ty = ma_fp_style(0, dbl_ty as usize, 0).value as u64;
        let fp_wt = conforms(fp_ty, fs::table().protocol("FormatStyle"));
        assert_ne!(fp_wt, 0);

        for arch in BOTH {
            // Precision.fractionLength(2) + FloatingPointFormatStyle<Double>.format(1234.5) -> "1,234.50"
            let mut prec = [0u64; 2];
            arch.call("_$s10Foundation30NumberFormatStyleConfigurationO9PrecisionV14fractionLengthyAESiFZ", 0, prec.as_mut_ptr() as u64, &[2]);
            let mut style = 0u64;
            let mut styled = 0u64;
            let mut locale = 0u64;
            arch.call("_$s10Foundation24FloatingPointFormatStyleV6localeACyxGAA6LocaleV_tcfC", 0, &mut style as *mut u64 as u64, &[&mut locale as *mut u64 as u64, dbl_ty, 0]);
            arch.call("_$s10Foundation24FloatingPointFormatStyleV9precisionyACyxGAA06NumberdE13ConfigurationO9PrecisionVF", &style as *const u64 as u64, &mut styled as *mut u64 as u64, &[prec.as_ptr() as u64, dbl_ty, 0]);
            let mut val = 1234.5f64;
            let r = arch.call("_$s10Foundation24FloatingPointFormatStyleV6formatySSxF", &styled as *const u64 as u64, 0, &[&mut val as *mut f64 as u64, dbl_ty, 0]);
            let out = SwiftString { count_and_flags: r.ints[0], object: r.ints[1] }.to_utf8_string();
            assert_eq!(out, "1,234.50");

            // Through BinaryFloatingPoint.formatted(_:)
            let mut out_str = [0u64; 2];
            arch.call(
                "_$sSB10FoundationE9formattedy12FormatOutputQyd__qd__0C5InputQyd__RszAA0C5StyleRd__lF",
                &val as *const f64 as u64,
                out_str.as_mut_ptr() as u64,
                &[&styled as *const u64 as u64, dbl_ty, fp_ty, 0, fp_wt],
            );
            let out2 = SwiftString { count_and_flags: out_str[0], object: out_str[1] }.to_utf8_string();
            assert_eq!(out2, "1,234.50");

            // IntegerFormatStyle compactName
            let mut istyle = 0u64;
            let mut compact = 0u64;
            let mut istyled = 0u64;
            arch.call("_$s10Foundation30NumberFormatStyleConfigurationO8NotationV11compactNameAEvgZ", 0, &mut compact as *mut u64 as u64, &[]);
            arch.call("_$s10Foundation18IntegerFormatStyleV6localeACyxGAA6LocaleV_tcfC", 0, &mut istyle as *mut u64 as u64, &[&mut locale as *mut u64 as u64, int_ty, 0]);
            arch.call("_$s10Foundation18IntegerFormatStyleV8notationyACyxGAA06NumbercD13ConfigurationO8NotationVF", &istyle as *const u64 as u64, &mut istyled as *mut u64 as u64, &[&compact as *const u64 as u64, int_ty, 0]);
            let mut n = 2_500_000i64;
            let ri = arch.call("_$s10Foundation18IntegerFormatStyleV6formatySSxF", &istyled as *const u64 as u64, 0, &[&mut n as *mut i64 as u64, int_ty, 0]);
            let out_i = SwiftString { count_and_flags: ri.ints[0], object: ri.ints[1] }.to_utf8_string();
            assert_eq!(out_i, "2.5M");

            // Percent and Currency
            let mut pct = 0u64;
            arch.call("_$s10Foundation24FloatingPointFormatStyleV7PercentV6localeAEyx_GAA6LocaleV_tcfC", 0, &mut pct as *mut u64 as u64, &[&mut locale as *mut u64 as u64, dbl_ty, 0]);
            let mut pval = 0.42f64;
            let rp = arch.call("_$s10Foundation24FloatingPointFormatStyleV7PercentV6formatySSxF", &pct as *const u64 as u64, 0, &[&mut pval as *mut f64 as u64, dbl_ty, 0]);
            assert_eq!(SwiftString { count_and_flags: rp.ints[0], object: rp.ints[1] }.to_utf8_string(), "42%");

            let usd = SwiftString::from_bytes(b"USD");
            let mut cur = 0u64;
            arch.call("_$s10Foundation24FloatingPointFormatStyleV8CurrencyV4code6localeAEyx_GSS_AA6LocaleVtcfC", 0, &mut cur as *mut u64 as u64, &[usd.count_and_flags, usd.object, &mut locale as *mut u64 as u64, dbl_ty, 0]);
            let mut cval = 19.9f64;
            let rc = arch.call("_$s10Foundation24FloatingPointFormatStyleV8CurrencyV6formatySSxF", &cur as *const u64 as u64, 0, &[&mut cval as *mut f64 as u64, dbl_ty, 0]);
            assert_eq!(SwiftString { count_and_flags: rc.ints[0], object: rc.ints[1] }.to_utf8_string(), "$19.90");
        }
    }
}
