//! `JSONDecoder`, `JSONEncoder`, `PropertyListDecoder` and `PropertyListEncoder`.

use super::enums::{self, Payload};
use super::{decode, encode, errors, path::Path, value};
use super::decode::{Dates, Keys};
use super::value::{Format, Value};
use crate::data_overlay::SwiftData;
use crate::metadata::MetadataResponse;
use crate::rt::*;
use crate::swiftcc::SwiftFrame;
use obuntu_macho::PlistValue;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};

/// What an app has set on a coder.
#[derive(Default)]
struct Options {
    /// The strategies as the app gave them, kept alive: `(type, copy)`.
    kept: HashMap<&'static str, (u64, u64)>,
    dates: Dates,
    keys: Keys,
    /// `JSONEncoder.OutputFormatting`'s bits.
    format: u64,
    /// `PropertyListEncoder.outputFormat` (`NSPropertyListFormat`: 100 = XML, 200 = binary).
    plist_format: u64,
    /// `JSONDecoder.allowsJSON5`.
    allows_json5: bool,
}
struct Coder {
    options: Mutex<Options>,
    /// `[CodingUserInfoKey: Any]` storage, at an address of its own for in-place changes.
    user_info: Box<std::cell::UnsafeCell<u64>>,
}
unsafe impl Send for Coder {}
unsafe impl Sync for Coder {}
impl Drop for Coder {
    fn drop(&mut self) {
        for (_, (ty, v)) in self.options.get_mut().unwrap().kept.drain() {
            destroy(ty, v);
            dealloc(v);
        }
        release(unsafe { *self.user_info.get() });
    }
}

const NAMES: [(&str, &str); 4] = [
    ("JSONDecoder", "10Foundation11JSONDecoderC"),
    ("JSONEncoder", "10Foundation11JSONEncoderC"),
    ("PropertyListDecoder", "10Foundation19PropertyListDecoderC"),
    ("PropertyListEncoder", "10Foundation19PropertyListEncoderC"),
];
fn classes() -> &'static [BoxClass<Coder>; 4] {
    static C: OnceLock<[BoxClass<Coder>; 4]> = OnceLock::new();
    C.get_or_init(|| {
        NAMES.map(|(name, key)| {
            let c = BoxClass::new(name);
            crate::metadata::register_mangled_type(key, c.md as *const c_void);
            c
        })
    })
}
fn coder(obj: u64) -> &'static Coder {
    // An app's subclass keeps what we do where we do: its own members come after.
    match coder_class(rd64(obj)).map(|_| rd64(obj + 16)) {
        Some(c) if c != 0 => unsafe { &*(c as *const Coder) },
        _ => fatal("a coder lost its settings"),
    }
}
/// Which of the coder classes `md` is, or descends from.
fn coder_class(mut md: u64) -> Option<usize> {
    while md >= 0x1000 && is_class(md) {
        if let Some(n) = classes().iter().position(|c| c.md == md) {
            return Some(n);
        }
        md = rd64(md + 8);
    }
    None
}
fn new_coder() -> Coder {
    let mut opts = Options::default();
    opts.plist_format = 200; // NSPropertyListBinaryFormat_v1_0
    Coder { options: Mutex::new(opts), user_info: Box::new(std::cell::UnsafeCell::new(decode::user_info(0))) }
}

/// The allocating initializer: self = the class, which may be an app's own.
extern "C" fn create<const N: usize>(f: &mut SwiftFrame) {
    let md = f.self_;
    if md == classes()[N].md || coder_class(md) != Some(N) {
        return f.ret1(classes()[N].make(new_coder()));
    }
    let size = rd32(md + 0x30) as usize;
    f.self_ = alloc_object(md, size);
    initialize(f);
}
/// The initializing one: a subclass or caller has allocated the object (possibly uninitialized
/// when allocated through Apple's `libswiftCore.dylib` `_swift_allocObject`).
extern "C" fn initialize(f: &mut SwiftFrame) {
    wr64(f.self_ + 16, Box::into_raw(Box::new(new_coder())) as u64);
    f.ret1(f.self_);
}
/// `deinit` of the base class, which a subclass's calls: the object itself stays.
extern "C" fn deinitialize(f: &mut SwiftFrame) {
    let c = rd64(f.self_ + 16);
    if c != 0 {
        wr64(f.self_ + 16, 0);
        drop(unsafe { Box::from_raw(c as *mut Coder) });
    }
    f.ret1(f.self_);
}

// --- Strategies ---

/// Cases with a payload are numbered before those without.
struct Strategies {
    decode_dates: u64,
    encode_dates: u64,
    decode_keys: u64,
    encode_keys: u64,
}
const FORMATTED: u32 = 0;
const CUSTOM_DATE: u32 = 1;
const DEFERRED: u32 = 2;
const SECONDS: u32 = 3;
const MILLISECONDS: u32 = 4;
const ISO8601: u32 = 5;
const CUSTOM_KEY: u32 = 0;
const AS_WRITTEN: u32 = 1;
const SNAKE_CASE: u32 = 2;

fn strategies() -> &'static Strategies {
    static S: OnceLock<Strategies> = OnceLock::new();
    S.get_or_init(|| {
        let foundation = crate::gtype::module_descriptor("Foundation");
        let formatter = Payload::Of(crate::stdlib::stdlib_types().t_any_object_meta as u64);
        let dates = |name, key| enums::define(foundation, name, key, &[formatter, Payload::Closure], 4);
        let keys = |name, key| enums::define(foundation, name, key, &[Payload::Closure], 2);
        Strategies {
            decode_dates: dates("DateDecodingStrategy", "10Foundation11JSONDecoderC20DateDecodingStrategyO"),
            encode_dates: dates("DateEncodingStrategy", "10Foundation11JSONEncoderC20DateEncodingStrategyO"),
            decode_keys: keys("KeyDecodingStrategy", "10Foundation11JSONDecoderC19KeyDecodingStrategyO"),
            encode_keys: keys("KeyEncodingStrategy", "10Foundation11JSONEncoderC19KeyEncodingStrategyO"),
        }
    })
}
extern "C" fn strategy_type<const N: usize>(_request: usize) -> MetadataResponse {
    let s = strategies();
    let md = [s.decode_dates, s.encode_dates, s.decode_keys, s.encode_keys][N];
    MetadataResponse { value: md as *const c_void, state: 0 }
}

/// Keeps the strategy at `from`, which the setter was given to own, and returns its address.
fn keep(o: &mut Options, what: &'static str, ty: u64, from: u64) -> u64 {
    let v = alloc(size_of(ty), 7);
    init_take(ty, v, from);
    if let Some((ty, old)) = o.kept.insert(what, (ty, v)) {
        destroy(ty, old);
        dealloc(old);
    }
    v
}
extern "C" fn set_dates<const ENCODING: bool>(f: &mut SwiftFrame) {
    let s = strategies();
    let ty = if ENCODING { s.encode_dates } else { s.decode_dates };
    let mut o = coder(f.self_).options.lock().unwrap();
    let v = keep(&mut o, "dates", ty, f.arg(0));
    o.dates = match enum_case(ty, v) {
        FORMATTED => Dates::Formatted(rd64(v)),
        CUSTOM_DATE => Dates::Custom(rd64(v), rd64(v + 8)),
        SECONDS => Dates::Seconds,
        MILLISECONDS => Dates::Milliseconds,
        ISO8601 => Dates::Iso8601,
        _ => Dates::Deferred,
    };
}
extern "C" fn set_keys<const ENCODING: bool>(f: &mut SwiftFrame) {
    let s = strategies();
    let ty = if ENCODING { s.encode_keys } else { s.decode_keys };
    let mut o = coder(f.self_).options.lock().unwrap();
    let v = keep(&mut o, "keys", ty, f.arg(0));
    o.keys = match enum_case(ty, v) {
        SNAKE_CASE => Keys::SnakeCase,
        AS_WRITTEN => Keys::AsWritten,
        _ => fatal("custom key strategies are not supported"),
    };
}
extern "C" fn set_format(f: &mut SwiftFrame) {
    coder(f.self_).options.lock().unwrap().format = rd64(f.arg(0));
}
extern "C" fn get_plist_format(f: &mut SwiftFrame) {
    f.ret1(coder(f.self_).options.lock().unwrap().plist_format);
}
extern "C" fn set_plist_format(f: &mut SwiftFrame) {
    coder(f.self_).options.lock().unwrap().plist_format = f.arg(0);
}
extern "C" fn get_allows_json5(f: &mut SwiftFrame) {
    f.ret1(u64::from(coder(f.self_).options.lock().unwrap().allows_json5));
}
extern "C" fn set_allows_json5(f: &mut SwiftFrame) {
    coder(f.self_).options.lock().unwrap().allows_json5 = (f.arg(0) & 1) != 0;
}
extern "C" fn user_info(f: &mut SwiftFrame) {
    f.ret1(retain(unsafe { *coder(f.self_).user_info.get() }));
}
extern "C" fn end_change(_buffer: *mut c_void, _unwinding: bool) {}
/// Changing `userInfo` in place: what to call afterwards, and where it is.
extern "C" fn change_user_info(f: &mut SwiftFrame) {
    f.ret2(end_change as *const () as u64, coder(f.self_).user_info.get() as u64);
}

// --- Coding ---

fn corrupted(what: &str) -> u64 {
    errors::corrupted(&Path::default(), what)
}

/// Strip JSON5 single-line (`//`) and block (`/* */`) comments and trailing commas outside
/// string literals so standard JSON parsing accepts common JSON5 inputs.
fn strip_json5(src: &[u8]) -> Vec<u8> {
    let mut no_comments = Vec::with_capacity(src.len());
    let mut i = 0usize;
    let mut in_str: Option<u8> = None;
    let mut escape = false;
    while i < src.len() {
        let b = src[i];
        if let Some(q) = in_str {
            no_comments.push(b);
            if escape {
                escape = false;
            } else if b == b'\\' {
                escape = true;
            } else if b == q {
                in_str = None;
            }
            i += 1;
            continue;
        }
        if b == b'"' {
            in_str = Some(b);
            no_comments.push(b);
            i += 1;
        } else if b == b'/' && i + 1 < src.len() && src[i + 1] == b'/' {
            i += 2;
            while i < src.len() && src[i] != b'\n' {
                i += 1;
            }
        } else if b == b'/' && i + 1 < src.len() && src[i + 1] == b'*' {
            i += 2;
            while i + 1 < src.len() && !(src[i] == b'*' && src[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(src.len());
        } else {
            no_comments.push(b);
            i += 1;
        }
    }
    // Strip trailing commas before `}` or `]` outside strings.
    let mut out = Vec::with_capacity(no_comments.len());
    let mut j = 0usize;
    let mut in_str = false;
    let mut escape = false;
    while j < no_comments.len() {
        let b = no_comments[j];
        if in_str {
            out.push(b);
            if escape {
                escape = false;
            } else if b == b'\\' {
                escape = true;
            } else if b == b'"' {
                in_str = false;
            }
            j += 1;
            continue;
        }
        if b == b'"' {
            in_str = true;
            out.push(b);
            j += 1;
        } else if b == b',' {
            let mut k = j + 1;
            while k < no_comments.len() && matches!(no_comments[k], b' ' | b'\t' | b'\r' | b'\n') {
                k += 1;
            }
            if k < no_comments.len() && matches!(no_comments[k], b'}' | b']') {
                j += 1; // skip trailing comma
            } else {
                out.push(b);
                j += 1;
            }
        } else {
            out.push(b);
            j += 1;
        }
    }
    out
}

/// `decode(_:from:)`: `(T.Type, data, T, T: Decodable)`.
extern "C" fn decode_json(f: &mut SwiftFrame) {
    let c = coder(f.self_);
    let raw = SwiftData { w0: f.arg(1), w1: f.arg(2) }.to_vec();
    let (settings, allows_json5) = {
        let o = c.options.lock().unwrap();
        (
            decode::Settings { dates: o.dates, keys: o.keys, user_info: unsafe { *c.user_info.get() }, is_plist: false },
            o.allows_json5,
        )
    };
    let data = if allows_json5 { strip_json5(&raw) } else { raw };
    let document = value::parse(&data).map_err(|e| corrupted(&format!("The given data was not valid JSON. {e}")));
    match document.and_then(|d| decode::decode_document(d, settings, f.arg(3), f.arg(4), f.indirect)) {
        Ok(()) => f.error = 0,
        Err(e) => throw(f, e),
    }
}
/// `OBUNTU_MAC_TRACE_CODABLE=1` lists what could not be encoded or decoded: apps often go on
/// without a word.
fn throw(f: &mut SwiftFrame, error: u64) {
    static TRACE: OnceLock<bool> = OnceLock::new();
    if *TRACE.get_or_init(|| std::env::var_os("OBUNTU_MAC_TRACE_CODABLE").is_some()) {
        let mut scratch = std::ptr::null_mut();
        let mut value = crate::stdlib::ErrorValueResult { value: std::ptr::null_mut(), type_meta: std::ptr::null(), witness_table: std::ptr::null() };
        crate::stdlib::swift_getErrorValue(error as *mut c_void, &mut scratch, &mut value);
        let what = crate::protocols::describe_value(value.value as u64, value.type_meta as u64, true);
        eprintln!("[codable] {what}");
    }
    f.error = error;
}

/// `encode(_:)`: `(value, T, T: Encodable)`.
extern "C" fn encode_json(f: &mut SwiftFrame) {
    let c = coder(f.self_);
    let (settings, bits) = {
        let o = c.options.lock().unwrap();
        (encode::Settings { dates: o.dates, keys: o.keys, user_info: unsafe { *c.user_info.get() }, is_plist: false }, o.format)
    };
    let format = Format { pretty: bits & PRETTY != 0, sorted: bits & SORTED != 0, plain_slashes: bits & PLAIN_SLASHES != 0 };
    match encode::encode_document(f.arg(0), f.arg(1), f.arg(2), settings) {
        Ok(v) => give_data(f, value::write(&v, format).as_bytes()),
        Err(e) => throw(f, e),
    }
}
fn give_data(f: &mut SwiftFrame, bytes: &[u8]) {
    let d = SwiftData::from_bytes(bytes);
    f.ret2(d.w0, d.w1);
    f.error = 0;
}

fn from_plist(p: PlistValue) -> Value {
    match p {
        PlistValue::String(s) => Value::String(s),
        PlistValue::Integer(i) => Value::Number(i.to_string()),
        PlistValue::Real(r) => Value::Number(r.to_string()),
        PlistValue::Bool(b) => Value::Bool(b),
        PlistValue::Data(d) => Value::Data(d),
        PlistValue::Date(d) => Value::Date(d),
        PlistValue::Uid(u) => Value::Object(vec![("CF$UID".into(), Value::Number(u.to_string()))].into_iter().collect()),
        PlistValue::Array(a) => Value::Array(a.into_iter().map(from_plist).collect()),
        PlistValue::Dict(d) => Value::Object(d.into_iter().map(|(k, v)| (k, from_plist(v))).collect()),
    }
}
extern "C" fn decode_plist(f: &mut SwiftFrame) {
    let c = coder(f.self_);
    let data = SwiftData { w0: f.arg(1), w1: f.arg(2) }.to_vec();
    let settings = decode::Settings { user_info: unsafe { *c.user_info.get() }, is_plist: true, ..Default::default() };
    let document = obuntu_macho::plist::parse_plist(&data).map(from_plist).map_err(|_| corrupted("The given data was not a valid property list."));
    match document.and_then(|d| decode::decode_document(d, settings, f.arg(3), f.arg(4), f.indirect)) {
        Ok(()) => f.error = 0,
        Err(e) => throw(f, e),
    }
}

fn xml_text(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}
fn xml(v: &Value, depth: usize, out: &mut String) {
    let tabs = "\t".repeat(depth);
    let line = match v {
        // Property lists have no null; Foundation writes this in its place.
        Value::Null => "<string>$null</string>".to_owned(),
        Value::Bool(b) => format!("<{b}/>"),
        Value::Number(n) if n.contains(['.', 'e']) => format!("<real>{n}</real>"),
        Value::Number(n) => format!("<integer>{n}</integer>"),
        Value::String(s) => format!("<string>{}</string>", xml_text(s)),
        Value::Date(d) => format!("<date>{}</date>", super::dates::format(d + 978_307_200.0)),
        Value::Data(d) => format!("<data>{}</data>", crate::data_overlay::base64(d)),
        Value::Array(a) => {
            out.push_str(&format!("{tabs}<array>\n"));
            a.iter().for_each(|v| xml(v, depth + 1, out));
            "</array>".to_owned()
        }
        Value::Object(o) => {
            out.push_str(&format!("{tabs}<dict>\n"));
            let mut items: Vec<_> = o.iter().collect();
            items.sort_by(|a, b| a.0.cmp(&b.0));
            for (k, v) in items {
                out.push_str(&format!("{tabs}\t<key>{}</key>\n", xml_text(k)));
                xml(v, depth + 1, out);
            }
            "</dict>".to_owned()
        }
    };
    out.push_str(&format!("{tabs}{line}\n"));
}
/// Writes the XML form whichever `outputFormat` was asked for; every reader takes it.
extern "C" fn encode_plist(f: &mut SwiftFrame) {
    let c = coder(f.self_);
    let settings = encode::Settings { user_info: unsafe { *c.user_info.get() }, is_plist: true, ..Default::default() };
    match encode::encode_document(f.arg(0), f.arg(1), f.arg(2), settings) {
        Ok(v) => {
            let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n");
            xml(&v, 0, &mut out);
            out.push_str("</plist>\n");
            give_data(f, out.as_bytes());
        }
        Err(e) => throw(f, e),
    }
}

// --- JSONEncoder.OutputFormatting ---

const PRETTY: u64 = 1;
const SORTED: u64 = 1 << 1;
const PLAIN_SLASHES: u64 = 1 << 3;

fn formatting_type() -> u64 {
    static T: OnceLock<u64> = OnceLock::new();
    *T.get_or_init(|| {
        let d = crate::metadata::alloc_nominal_descriptor(0x51, "OutputFormatting") as *const c_void;
        crate::metadata::intern_mangled_type("10Foundation11JSONEncoderC16OutputFormattingV", crate::metadata::KIND_STRUCT, 8, 8, d).0 as u64
    })
}
extern "C" fn formatting_accessor(_request: usize) -> MetadataResponse {
    MetadataResponse { value: formatting_type() as *const c_void, state: 0 }
}
extern "C" fn formatting<const BITS: u64>(f: &mut SwiftFrame) {
    f.write_indirect_u64(BITS);
}

static CASES: [u32; 6] = [0, 1, 2, 3, 4, 5];

macro_rules! entries {
    ($($label:ident = $body:path;)*) => { $(crate::swift_entry!($label, $body);)* };
}
entries! {
    obuntu_codable_json_decoder_new = create::<0>;
    obuntu_codable_json_encoder_new = create::<1>;
    obuntu_codable_plist_decoder_new = create::<2>;
    obuntu_codable_plist_encoder_new = create::<3>;
    obuntu_codable_coder_init = initialize;
    obuntu_codable_set_decode_dates = set_dates::<false>;
    obuntu_codable_set_encode_dates = set_dates::<true>;
    obuntu_codable_set_decode_keys = set_keys::<false>;
    obuntu_codable_set_encode_keys = set_keys::<true>;
    obuntu_codable_set_format = set_format;
    obuntu_codable_get_plist_format = get_plist_format;
    obuntu_codable_set_plist_format = set_plist_format;
    obuntu_codable_get_allows_json5 = get_allows_json5;
    obuntu_codable_set_allows_json5 = set_allows_json5;
    obuntu_codable_coder_deinit = deinitialize;
    obuntu_codable_coder_user_info = user_info;
    obuntu_codable_change_user_info = change_user_info;
    obuntu_codable_decode_json = decode_json;
    obuntu_codable_encode_json = encode_json;
    obuntu_codable_decode_plist = decode_plist;
    obuntu_codable_encode_plist = encode_plist;
    obuntu_codable_format_pretty = formatting::<PRETTY>;
    obuntu_codable_format_sorted = formatting::<SORTED>;
    obuntu_codable_format_slashes = formatting::<PLAIN_SLASHES>;
}

extern "C" fn coder_type<const N: usize>(_request: usize) -> MetadataResponse {
    MetadataResponse { value: classes()[N].md as *const c_void, state: 0 }
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let mut add = |name: String, at: usize| {
        syms.insert(Box::leak(name.into_boxed_str()), at);
    };
    let entries = [
        crate::swift_entry_addr!(obuntu_codable_json_decoder_new),
        crate::swift_entry_addr!(obuntu_codable_json_encoder_new),
        crate::swift_entry_addr!(obuntu_codable_plist_decoder_new),
        crate::swift_entry_addr!(obuntu_codable_plist_encoder_new),
    ];
    let accessors = [coder_type::<0> as *const () as usize, coder_type::<1> as *const () as usize, coder_type::<2> as *const () as usize, coder_type::<3> as *const () as usize];
    for (n, (_, key)) in NAMES.iter().enumerate() {
        let md = classes()[n].md;
        add(format!("_$s{key}ACycfC"), entries[n]);
        add(format!("_$s{key}ACycfc"), crate::swift_entry_addr!(obuntu_codable_coder_init));
        add(format!("_$s{key}fd"), crate::swift_entry_addr!(obuntu_codable_coder_deinit));
        add(format!("_$s{key}N"), md as usize);
        add(format!("_$s{key}Mn"), descriptor_of(md) as usize);
        add(format!("_$s{key}Ma"), accessors[n]);
        // In mangled names a repeated word is a letter: `D` in the JSON coders, `F` in the others.
        let word = if n < 2 { "D" } else { "F" };
        for (kind, at) in [("g", crate::swift_entry_addr!(obuntu_codable_coder_user_info)), ("M", crate::swift_entry_addr!(obuntu_codable_change_user_info))] {
            add(format!("_$s{key}8userInfoSDys010CodingUser{word}3KeyVypGv{kind}Tj"), at);
            add(format!("_$s{key}8userInfoSDys010CodingUser{word}3KeyVypGv{kind}"), at);
        }
    }
    let case = |n: u32| &CASES[n as usize] as *const u32 as usize;
    let (json_decoder, json_encoder) = ("_$s10Foundation11JSONDecoderC", "_$s10Foundation11JSONEncoderC");
    for suffix in ["Tj", ""] {
        add(format!("{json_decoder}6decode_4fromxxm_AA4DataVtKSeRzlF{suffix}"), crate::swift_entry_addr!(obuntu_codable_decode_json));
        add(format!("{json_encoder}6encodeyAA4DataVxKSERzlF{suffix}"), crate::swift_entry_addr!(obuntu_codable_encode_json));
        add(format!("_$s10Foundation19PropertyListDecoderC6decode_4fromxxm_AA4DataVtKSeRzlF{suffix}"), crate::swift_entry_addr!(obuntu_codable_decode_plist));
        add(format!("_$s10Foundation19PropertyListEncoderC6encodeyAA4DataVxKSERzlF{suffix}"), crate::swift_entry_addr!(obuntu_codable_encode_plist));
        add(format!("_$s10Foundation19PropertyListEncoderC12outputFormatSo010NSPropertycF0Vvg{suffix}"), crate::swift_entry_addr!(obuntu_codable_get_plist_format));
        add(format!("_$s10Foundation19PropertyListEncoderC12outputFormatSo010NSPropertycF0Vvs{suffix}"), crate::swift_entry_addr!(obuntu_codable_set_plist_format));
        add(format!("{json_decoder}11allowsJSON5Sbvg{suffix}"), crate::swift_entry_addr!(obuntu_codable_get_allows_json5));
        add(format!("{json_decoder}11allowsJSON5Sbvs{suffix}"), crate::swift_entry_addr!(obuntu_codable_set_allows_json5));
        add(format!("{json_decoder}20dateDecodingStrategyAC04DatedE0Ovs{suffix}"), crate::swift_entry_addr!(obuntu_codable_set_decode_dates));
        add(format!("{json_encoder}20dateEncodingStrategyAC04DatedE0Ovs{suffix}"), crate::swift_entry_addr!(obuntu_codable_set_encode_dates));
        add(format!("{json_decoder}19keyDecodingStrategyAC03KeydE0Ovs{suffix}"), crate::swift_entry_addr!(obuntu_codable_set_decode_keys));
        add(format!("{json_encoder}19keyEncodingStrategyAC03KeydE0Ovs{suffix}"), crate::swift_entry_addr!(obuntu_codable_set_encode_keys));
        add(format!("{json_encoder}16outputFormattingAC06OutputD0Vvs{suffix}"), crate::swift_entry_addr!(obuntu_codable_set_format));
    }
    add(format!("{json_encoder}16OutputFormattingVMa"), formatting_accessor as *const () as usize);
    add(format!("{json_encoder}16OutputFormattingVMn"), crate::rt::descriptor_of(formatting_accessor(0).value as u64) as usize);
    add(format!("{json_encoder}16OutputFormattingV13prettyPrintedAEvgZ"), crate::swift_entry_addr!(obuntu_codable_format_pretty));
    add(format!("{json_encoder}16OutputFormattingV10sortedKeysAEvgZ"), crate::swift_entry_addr!(obuntu_codable_format_sorted));
    add(format!("{json_encoder}16OutputFormattingV22withoutEscapingSlashesAEvgZ"), crate::swift_entry_addr!(obuntu_codable_format_slashes));
    for (n, name) in ["_$s10Foundation11JSONDecoderC20DateDecodingStrategyO", "_$s10Foundation11JSONEncoderC20DateEncodingStrategyO"].into_iter().enumerate() {
        add(format!("{name}Ma"), if n == 0 { strategy_type::<0> as *const () as usize } else { strategy_type::<1> as *const () as usize });
        let empty = |label: &str| format!("{name}{label}yA2EmFWC");
        add(empty("14deferredToDate"), case(DEFERRED));
        add(empty("16secondsSince1970"), case(SECONDS));
        add(empty("21millisecondsSince1970"), case(MILLISECONDS));
        add(empty("7iso8601"), case(ISO8601));
        add(format!("{name}9formattedyAESo15NSDateFormatterCcAEmFWC"), case(FORMATTED));
    }
    add("_$s10Foundation11JSONDecoderC20DateDecodingStrategyO6customyAeA0C0Vs7Decoder_pKccAEmFWC".into(), case(CUSTOM_DATE));
    add("_$s10Foundation11JSONEncoderC20DateEncodingStrategyO6customyAEyAA0C0V_s7Encoder_ptKccAEmFWC".into(), case(CUSTOM_DATE));
    for (n, name, snake) in [(0, "_$s10Foundation11JSONDecoderC19KeyDecodingStrategyO", "20convertFromSnakeCase"), (1, "_$s10Foundation11JSONEncoderC19KeyEncodingStrategyO", "18convertToSnakeCase")] {
        add(format!("{name}Ma"), if n == 0 { strategy_type::<2> as *const () as usize } else { strategy_type::<3> as *const () as usize });
        add(format!("{name}14useDefaultKeysyA2EmFWC"), case(AS_WRITTEN));
        add(format!("{name}{snake}yA2EmFWC"), case(SNAKE_CASE));
    }
    const _: () = assert!(CUSTOM_KEY == 0);
}

#[cfg(test)]
mod json5_tests {
    use super::strip_json5;

    #[test]
    fn strip_json5_handles_comments_trailing_commas_and_preserves_strings() {
        let src = br#"{
            // single-line comment
            "url": "https://example.com/*not-a-comment*/",
            /* block
               comment */
            "arr": [1, 2, 3,],
        }"#;
        let cleaned = strip_json5(src);
        let s = std::str::from_utf8(&cleaned).unwrap();
        assert!(s.contains("\"https://example.com/*not-a-comment*/\""));
        assert!(!s.contains("single-line"));
        assert!(!s.contains("block"));
        assert!(super::value::parse(&cleaned).is_ok(), "cleaned JSON5 failed to parse: {s}");
    }
}
