//! Coding the way compiled apps do it: through the exported symbols, with Swift's registers.

use super::protocols::*;
use crate::data_overlay::SwiftData;
use crate::rt::*;
use crate::stdlib::{self, stdlib_types, SwiftString};
use crate::swiftcc::{SwiftFrame, SwiftReturn};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::OnceLock;

fn symbol(name: &str) -> u64 {
    static S: OnceLock<HashMap<&'static str, usize>> = OnceLock::new();
    let s = S.get_or_init(|| {
        let mut m = HashMap::new();
        crate::register_symbols(&mut m);
        m
    });
    *s.get(name).unwrap_or_else(|| panic!("{name} is not exported")) as u64
}

fn text(p: u64) -> String {
    SwiftString { count_and_flags: rd64(p), object: rd64(p + 8) }.to_utf8_string()
}

const DECODE: &str = "_$s10Foundation11JSONDecoderC6decode_4fromxxm_AA4DataVtKSeRzlFTj";
const ENCODE: &str = "_$s10Foundation11JSONEncoderC6encodeyAA4DataVxKSERzlFTj";

fn decoder_object() -> u64 {
    call(symbol("_$s10Foundation11JSONDecoderCACycfC"), 0, 0, &[]).ints[0]
}
fn decode_with(d: u64, json: &str, ty: u64, out: &mut [u64]) -> Result<(), String> {
    let data = SwiftData::from_bytes(json.as_bytes());
    let table = conforms(ty, decodable().descriptor);
    assert_ne!(table, 0, "{} is not decodable", type_name(ty));
    match call(symbol(DECODE), d, out.as_mut_ptr() as u64, &[ty, data.w0, data.w1, ty, table]).error {
        0 => Ok(()),
        e => Err(describe(e)),
    }
}
fn decode(json: &str, ty: u64, out: &mut [u64]) -> Result<(), String> {
    decode_with(decoder_object(), json, ty, out)
}
/// An error's case and what it says.
fn describe(e: u64) -> String {
    let (ty, v) = (rd64(e + 16), e + 32);
    let context = match enum_case(ty, v) {
        super::errors::DATA_CORRUPTED => v,
        super::errors::KEY_NOT_FOUND => v + 40,
        _ => v + 8,
    };
    format!("{}/{}: {}", enum_case(ty, v), rd64(rd64(context) + 16), text(context + 8))
}
fn encode(value: u64, ty: u64, encoder: u64) -> String {
    let table = conforms(ty, encodable().descriptor);
    assert_ne!(table, 0, "{} is not encodable", type_name(ty));
    let r = call(symbol(ENCODE), encoder, 0, &[value, ty, table]);
    assert_eq!(r.error, 0);
    String::from_utf8(SwiftData { w0: r.ints[0], w1: r.ints[1] }.to_vec()).unwrap()
}
fn encoder_object() -> u64 {
    call(symbol("_$s10Foundation11JSONEncoderCACycfC"), 0, 0, &[]).ints[0]
}
fn dictionary_of(k: u64, v: u64) -> u64 {
    // Everything is defined once the symbols are.
    symbol(DECODE);
    stdlib::ma_dict(0, k as *const c_void, v as *const c_void, crate::hash_table::hashable(k) as usize).value as u64
}

#[test]
fn standard_types_decode_and_encode() {
    let st = stdlib_types();
    let (int, text_type, double) = (st.t_int.meta as u64, st.t_string.meta as u64, st.t_double.meta as u64);
    let mut out = [0u64; 4];
    // [String: [Int?]]
    let ty = dictionary_of(text_type, array_of(optional_of(int)));
    decode(r#"{"a": [1, null, -3]}"#, ty, &mut out).unwrap();
    assert_eq!(encode(out.as_ptr() as u64, ty, encoder_object()), r#"{"a":[1,null,-3]}"#);

    decode("[1.5, 2, 1e300, 0.00001]", array_of(double), &mut out).unwrap();
    assert_eq!(encode(out.as_ptr() as u64, array_of(double), encoder_object()), "[1.5,2,1e+300,1e-05]");

    let e = decode(r#"[1, "two"]"#, array_of(int), &mut out).unwrap_err();
    assert_eq!(e, "0/1: Expected to decode Int but found a string instead.");
    assert_eq!(decode("[null]", array_of(int), &mut out).unwrap_err(), "1/1: Cannot get value of type Int -- found null value instead");
    assert!(decode("[300]", array_of(known_type("s5UInt8V")), &mut out).unwrap_err().starts_with("3/1: Parsed JSON number <300> does not fit"));
    assert!(decode("{", ty, &mut out).unwrap_err().starts_with("3/0: The given data was not valid JSON."));
}

/// `struct Person { let name: String; let age: Int?; let score: Double; let tags: [String] }`
/// with hand-written witnesses that call what the compiler's would.
fn person_type() -> u64 {
    static T: OnceLock<u64> = OnceLock::new();
    *T.get_or_init(|| {
        let st = stdlib_types();
        let fields = [st.t_string.meta as u64, optional_of(st.t_int.meta as u64), st.t_double.meta as u64, array_of(st.t_string.meta as u64)].map(|t| t as usize);
        let d = crate::gtype::plain_descriptor(crate::gtype::module_descriptor("Test"), "Person", false);
        let md = crate::tuple_meta::host_struct_metadata(d as *const c_void, &[], &fields) as u64;
        crate::conformance::define(d, decodable().descriptor, None, |_| vec![(1, crate::swift_entry_addr!(obuntu_codable_test_person_init) as u64)]);
        crate::conformance::define(d, encodable().descriptor, None, |_| vec![(1, crate::swift_entry_addr!(obuntu_codable_test_person_encode) as u64)]);
        md
    })
}
/// A `CodingKey` named `name`, of the runtime's own key type: `(address, type, table)`.
fn key(name: &str) -> (u64, u64, u64) {
    let path = super::path::Path::default().then(super::path::Item::named(name)).to_swift();
    super::protocols::open(path + 32)
}
fn keyed_type(name: &str) -> u64 {
    let (_, k, table) = key("");
    call(symbol(name), 0, 0, &[0, k, table]).ints[0]
}
fn check(r: SwiftReturn, f: &mut SwiftFrame) -> bool {
    f.error = r.error;
    r.error == 0
}
extern "C" fn person_init(f: &mut SwiftFrame) {
    let (d, out) = (f.arg(0), f.indirect);
    let (value, md, table) = open(d);
    let (_, k, k_table) = key("");
    let mut container = [0u64];
    let c = container.as_mut_ptr() as u64;
    let thunk = symbol("_$ss7DecoderP9container7keyedBys22KeyedDecodingContainerVyqd__Gqd__m_tKs9CodingKeyRd__lFTj");
    if !check(call(thunk, value, c, &[k, k, k_table, md, table]), f) {
        return close(d);
    }
    let ty = keyed_type("_$ss22KeyedDecodingContainerVMa");
    let named = |method: &str| symbol(&format!("_$ss22KeyedDecodingContainerV{method}"));
    let name = call(named("6decode_6forKeyS2Sm_xtKF"), c, 0, &[key("name").0, ty]);
    let mut ok = check(name, f);
    if ok {
        let age = call(named("15decodeIfPresent_6forKeySiSgSim_xtKF"), c, 0, &[key("age").0, ty]);
        let score = call(named("6decode_6forKeyS2dm_xtKF"), c, 0, &[key("bestScore").0, ty]);
        ok = check(age, f) && check(score, f);
        wr64(out, name.ints[0]);
        wr64(out + 8, name.ints[1]);
        wr64(out + 16, age.ints[0]);
        wr8(out + 24, age.ints[1] as u8);
        wr64(out + 32, score.fps[0].to_bits());
    }
    if ok {
        let tags = array_of(stdlib_types().t_string.meta as u64);
        let r = call(named("6decode_6forKeyqd__qd__m_xtKSeRd__lF"), c, out + 40, &[tags, key("tags").0, ty, tags, conforms(tags, decodable().descriptor)]);
        check(r, f);
    }
    destroy(ty, c);
    close(d);
}
extern "C" fn person_encode(f: &mut SwiftFrame) {
    let p = f.self_;
    let (value, md, table) = open(f.arg(0));
    let (_, k, k_table) = key("");
    let mut container = [0u64];
    let c = container.as_mut_ptr() as u64;
    let thunk = symbol("_$ss7EncoderP9container7keyedBys22KeyedEncodingContainerVyqd__Gqd__m_ts9CodingKeyRd__lFTj");
    call(thunk, value, c, &[k, k, k_table, md, table]);
    let ty = keyed_type("_$ss22KeyedEncodingContainerVMa");
    let named = |method: &str| symbol(&format!("_$ss22KeyedEncodingContainerV{method}"));
    call(named("6encode_6forKeyySS_xtKF"), c, 0, &[rd64(p), rd64(p + 8), key("name").0, ty]);
    call(named("15encodeIfPresent_6forKeyySiSg_xtKF"), c, 0, &[rd64(p + 16), rd8(p + 24) as u64, key("age").0, ty]);
    call_fp(named("6encode_6forKeyySd_xtKF"), c, 0, &[key("bestScore").0, ty], &[f64::from_bits(rd64(p + 32))]);
    let tags = array_of(stdlib_types().t_string.meta as u64);
    f.error = call(named("6encode_6forKeyyqd___xtKSERd__lF"), c, 0, &[p + 40, key("tags").0, ty, tags, conforms(tags, encodable().descriptor)]).error;
    destroy(ty, c);
}
crate::swift_entry!(obuntu_codable_test_person_init, person_init);
crate::swift_entry!(obuntu_codable_test_person_encode, person_encode);

#[test]
fn an_apps_type_goes_through_its_own_witnesses() {
    let ty = array_of(person_type());
    let mut out = [0u64; 1];
    let json = r#"[{"name":"Ann","bestScore":1.5,"tags":["x","y"]},{"name":"Bo","age":7,"bestScore":2,"tags":[]}]"#;
    decode(json, ty, &mut out).unwrap();
    assert_eq!(encode(out.as_ptr() as u64, ty, encoder_object()), json);

    let missing = decode(r#"[{"name":"Ann"}]"#, ty, &mut out).unwrap_err();
    assert!(missing.starts_with("2/1: No value associated with key _CodingKey(stringValue: \"bestScore\""), "{missing}");
    assert_eq!(decode(r#"[{"name":5}]"#, ty, &mut out).unwrap_err(), "0/2: Expected to decode String but found number instead.");
}

/// Sets a strategy case without a payload the way an app does.
fn set_case(coder: u64, ty: &str, case: &str, setter: &str) {
    let md = call(symbol(ty), 0, 0, &[0]).ints[0];
    let mut value = [0u64; 4];
    assert!(size_of(md) <= 32);
    enum_inject(md, value.as_mut_ptr() as u64, rd32(symbol(case)));
    call(symbol(setter), coder, 0, &[value.as_ptr() as u64]);
}

#[test]
fn strategies_change_keys_and_dates() {
    let ty = person_type();
    let mut out = [0u64; 6];
    let d = decoder_object();
    let keys = "_$s10Foundation11JSONDecoderC19KeyDecodingStrategyO";
    set_case(d, &format!("{keys}Ma"), &format!("{keys}20convertFromSnakeCaseyA2EmFWC"), "_$s10Foundation11JSONDecoderC19keyDecodingStrategyAC03KeydE0OvsTj");
    decode_with(d, r#"{"name":"Cy","best_score":3,"tags":["t"]}"#, ty, &mut out).unwrap();
    let e = encoder_object();
    let keys = "_$s10Foundation11JSONEncoderC19KeyEncodingStrategyO";
    set_case(e, &format!("{keys}Ma"), &format!("{keys}18convertToSnakeCaseyA2EmFWC"), "_$s10Foundation11JSONEncoderC19keyEncodingStrategyAC03KeydE0OvsTj");
    let bits = [0b10u64];
    call(symbol("_$s10Foundation11JSONEncoderC16outputFormattingAC06OutputD0VvsTj"), e, 0, &[bits.as_ptr() as u64]);
    assert_eq!(encode(out.as_ptr() as u64, ty, e), r#"{"best_score":3,"name":"Cy","tags":["t"]}"#);

    let date = known_type("10Foundation4DateV");
    let d = decoder_object();
    let dates = "_$s10Foundation11JSONDecoderC20DateDecodingStrategyO";
    set_case(d, &format!("{dates}Ma"), &format!("{dates}7iso8601yA2EmFWC"), "_$s10Foundation11JSONDecoderC20dateDecodingStrategyAC04DatedE0OvsTj");
    let mut when = [0u64; 1];
    decode_with(d, r#""2001-01-01T00:01:00Z""#, date, &mut when).unwrap();
    assert_eq!(f64::from_bits(when[0]), 60.0);
    assert!(decode_with(d, r#""yesterday""#, date, &mut when).unwrap_err().starts_with("3/0: Expected date string"));
    let e = encoder_object();
    let dates = "_$s10Foundation11JSONEncoderC20DateEncodingStrategyO";
    set_case(e, &format!("{dates}Ma"), &format!("{dates}16secondsSince1970yA2EmFWC"), "_$s10Foundation11JSONEncoderC20dateEncodingStrategyAC04DatedE0OvsTj");
    assert_eq!(encode(when.as_ptr() as u64, date, e), "978307260");
}

#[test]
fn snake_case_follows_foundation() {
    for (snake, camel) in [("one_two", "oneTwo"), ("_one_two_", "_oneTwo_"), ("one", "one"), ("__", "__")] {
        assert_eq!(super::decode::from_snake_case(snake), camel);
    }
    for (camel, snake) in [("oneTwo", "one_two"), ("myURLProperty", "my_url_property"), ("id", "id"), ("userID", "user_id")] {
        assert_eq!(super::encode::to_snake_case(camel), snake);
    }
}

#[test]
fn property_lists_go_there_and_back() {
    let st = stdlib_types();
    let ty = dictionary_of(st.t_string.meta as u64, st.t_int.meta as u64);
    let mut out = [0u64; 1];
    decode(r#"{"b & c": 2}"#, ty, &mut out).unwrap();
    let e = call(symbol("_$s10Foundation19PropertyListEncoderCACycfC"), 0, 0, &[]).ints[0];
    let r = call(symbol("_$s10Foundation19PropertyListEncoderC6encodeyAA4DataVxKSERzlFTj"), e, 0, &[out.as_ptr() as u64, ty, conforms(ty, encodable().descriptor)]);
    assert_eq!(r.error, 0);
    let d = call(symbol("_$s10Foundation19PropertyListDecoderCACycfC"), 0, 0, &[]).ints[0];
    let mut back = [0u64; 1];
    let read = "_$s10Foundation19PropertyListDecoderC6decode_4fromxxm_AA4DataVtKSeRzlFTj";
    assert_eq!(call(symbol(read), d, back.as_mut_ptr() as u64, &[ty, r.ints[0], r.ints[1], ty, conforms(ty, decodable().descriptor)]).error, 0);
    assert_eq!(encode(back.as_ptr() as u64, ty, encoder_object()), r#"{"b & c":2}"#);
}

#[test]
fn geometry_is_written_as_arrays() {
    // As an app's image has it: a type of the module `__C`.
    let d = crate::gtype::plain_descriptor(crate::gtype::module_descriptor("__C"), "CGRect", false) as *const c_void;
    symbol(DECODE);
    let rect = crate::metadata::intern_mangled_type("test.CGRect", crate::metadata::KIND_STRUCT, 32, 8, d).0 as u64;
    let mut out = [0u64; 4];
    decode("[[1,2.5],[3,4]]", rect, &mut out).unwrap();
    assert_eq!(out.map(f64::from_bits), [1.0, 2.5, 3.0, 4.0]);
    assert_eq!(encode(out.as_ptr() as u64, rect, encoder_object()), "[[1,2.5],[3,4]]");
    assert!(decode("[1,2]", rect, &mut out).is_err());
}

#[test]
fn decimal_decodes_and_encodes_for_host_and_foreign_metadata() {
    let d = crate::gtype::plain_descriptor(crate::gtype::module_descriptor("__C"), "NSDecimal", false) as *const c_void;
    symbol(DECODE);
    let foreign_dec = crate::metadata::intern_mangled_type("test.NSDecimal", crate::metadata::KIND_STRUCT, 20, 4, d).0 as u64;
    let mut out = [0u64; 3];
    decode("12.75", foreign_dec, &mut out).unwrap();
    let dec = unsafe { *(out.as_ptr() as *const crate::foundation_overlay::SwiftDecimal) };
    assert!((dec.to_f64() - 12.75).abs() < 1e-9);
    assert_eq!(encode(out.as_ptr() as u64, foreign_dec, encoder_object()), "12.75");
}
