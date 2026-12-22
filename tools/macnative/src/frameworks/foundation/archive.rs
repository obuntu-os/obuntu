//! NSKeyedArchiver / NSKeyedUnarchiver in Apple's keyed-archive format, so archives written here
//! and on a Mac read the same:
//!
//! ```text
//! { $version = 100000; $archiver = NSKeyedArchiver;
//!   $top = { root = UID(1) };
//!   $objects = ( "$null", <object 1>, <object 2>, ... ) }
//! ```
//!
//! Strings, numbers and immutable data are stored as plain property-list values. Every other
//! object is a dictionary of its keyed values plus `$class`, a UID of
//! `{ $classname = X; $classes = (X, superclasses...) }`. Foundation value classes use Apple's
//! keys (`NS.objects`, `NS.keys`, `NS.string`, `NS.time`, `NS.base`/`NS.relative`,
//! `NS.uuidbytes`, ...); any other object is written by its `-encodeWithCoder:` and read back by
//! `-initWithCoder:` (then `-awakeAfterUsingCoder:`). Object identity is kept: an object encoded
//! twice is stored once, and cycles resolve to the same instance.

use super::super::corefoundation::cf::{self, bridge, plist::PValue};
use super::super::objc;
use super::support::*;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

const VERSION: i128 = 100000;
/// NSCoderReadCorruptError: the data is not a keyed archive.
const ERR_CORRUPT: i64 = 4864;
/// NSCoderValueNotFoundError: the archive has no value for the requested key.
const ERR_NOT_FOUND: i64 = 4865;
/// NSDecodingFailurePolicySetErrorAndReturn.
const POLICY_SET_ERROR: u64 = 1;

pub fn register() {
    let _ = Class::new("NSCoder", "NSObject")
        .inst("allowsKeyedCoding", coder_yes as *const (), "B@:")
        .inst("requiresSecureCoding", coder_no as *const (), "B@:");
    let _ = Class::new("NSKeyedArchiver", "NSCoder")
        .meta("archivedDataWithRootObject:", arch_data as *const (), "@@:@")
        .meta("archivedDataWithRootObject:requiringSecureCoding:error:", arch_data_err as *const (), "@@:@B^@")
        .meta("archiveRootObject:toFile:", arch_to_file as *const (), "B@:@@")
        .meta("setClassName:forClass:", arch_set_global_name as *const (), "v@:@#")
        .meta("classNameForClass:", arch_global_name as *const (), "@@:#")
        .inst("init", arch_init as *const (), "@@:")
        .inst("initRequiringSecureCoding:", arch_init_sec as *const (), "@@:B")
        .inst("initForWritingWithMutableData:", arch_init_mdata as *const (), "@@:@")
        .inst("setRequiresSecureCoding:", arch_set_sec as *const (), "v@:B")
        .inst("requiresSecureCoding", arch_get_sec as *const (), "B@:")
        .inst("setOutputFormat:", arch_set_fmt as *const (), "v@:Q")
        .inst("outputFormat", arch_get_fmt as *const (), "Q@:")
        .inst("setDelegate:", arch_set_delegate as *const (), "v@:@")
        .inst("delegate", arch_delegate as *const (), "@@:")
        .inst("setClassName:forClass:", arch_set_name as *const (), "v@:@#")
        .inst("classNameForClass:", arch_name as *const (), "@@:#")
        .inst("encodeObject:forKey:", arch_encode_obj as *const (), "v@:@@")
        .inst("encodeConditionalObject:forKey:", arch_encode_obj as *const (), "v@:@@")
        .inst("encodeObject:", arch_encode_obj_unkeyed as *const (), "v@:@")
        .inst("encodeRootObject:", arch_encode_obj_unkeyed as *const (), "v@:@")
        .inst("encodeBool:forKey:", arch_encode_bool as *const (), "v@:B@")
        .inst("encodeInt:forKey:", arch_encode_i32 as *const (), "v@:i@")
        .inst("encodeInt32:forKey:", arch_encode_i32 as *const (), "v@:i@")
        .inst("encodeInt64:forKey:", arch_encode_i64 as *const (), "v@:q@")
        .inst("encodeInteger:forKey:", arch_encode_i64 as *const (), "v@:q@")
        .inst("encodeFloat:forKey:", arch_encode_f32 as *const (), "v@:f@")
        .inst("encodeDouble:forKey:", arch_encode_f64 as *const (), "v@:d@")
        .inst("encodeBytes:length:forKey:", arch_encode_bytes as *const (), "v@:^vQ@")
        .inst("finishEncoding", arch_finish as *const (), "v@:")
        .inst("encodedData", arch_encoded_data as *const (), "@@:")
        .inst("dealloc", arch_dealloc as *const (), "v@:");
    let _ = Class::new("NSArchiver", "NSKeyedArchiver").meta("archivedDataWithRootObject:", arch_data as *const (), "@@:@");
    let _ = Class::new("NSKeyedUnarchiver", "NSCoder")
        .meta("unarchiveObjectWithData:", unarch_data as *const (), "@@:@")
        .meta("unarchiveObjectWithFile:", unarch_file as *const (), "@@:@")
        .meta("unarchiveTopLevelObjectWithData:error:", unarch_data_err as *const (), "@@:@^@")
        .meta("unarchivedObjectOfClass:fromData:error:", unarch_classes as *const (), "@@:#@^@")
        .meta("unarchivedObjectOfClasses:fromData:error:", unarch_classes as *const (), "@@:@@^@")
        .meta("unarchivedArrayOfObjectsOfClass:fromData:error:", unarch_classes as *const (), "@@:#@^@")
        .meta("unarchivedArrayOfObjectsOfClasses:fromData:error:", unarch_classes as *const (), "@@:@@^@")
        .meta("unarchivedDictionaryWithKeysOfClass:objectsOfClass:fromData:error:", unarch_dict_classes as *const (), "@@:##@^@")
        .meta("unarchivedDictionaryWithKeysOfClasses:objectsOfClasses:fromData:error:", unarch_dict_classes as *const (), "@@:@@@^@")
        .meta("setClass:forClassName:", unarch_set_global_class as *const (), "v@:#@")
        .meta("classForClassName:", unarch_global_class as *const (), "#@:@")
        .inst("init", unarch_init_empty as *const (), "@@:")
        .inst("initForReadingFromData:error:", unarch_init_err as *const (), "@@:@^@")
        .inst("initForReadingWithData:", unarch_init_data as *const (), "@@:@")
        .inst("setRequiresSecureCoding:", unarch_set_sec as *const (), "v@:B")
        .inst("requiresSecureCoding", unarch_get_sec as *const (), "B@:")
        .inst("setDecodingFailurePolicy:", unarch_set_policy as *const (), "v@:q")
        .inst("decodingFailurePolicy", unarch_get_policy as *const (), "q@:")
        .inst("error", unarch_error as *const (), "@@:")
        .inst("setDelegate:", unarch_set_delegate as *const (), "v@:@")
        .inst("delegate", unarch_delegate as *const (), "@@:")
        .inst("setClass:forClassName:", unarch_set_class as *const (), "v@:#@")
        .inst("classForClassName:", unarch_class as *const (), "#@:@")
        .inst("containsValueForKey:", unarch_contains as *const (), "B@:@")
        .inst("decodeObjectForKey:", unarch_decode_obj as *const (), "@@:@")
        .inst("decodeObject", unarch_decode_obj_unkeyed as *const (), "@@:")
        .inst("decodeObjectOfClass:forKey:", unarch_decode_obj_cls as *const (), "@@:#@")
        .inst("decodeObjectOfClasses:forKey:", unarch_decode_obj_cls as *const (), "@@:@@")
        .inst("decodeArrayOfObjectsOfClass:forKey:", unarch_decode_obj_cls as *const (), "@@:#@")
        .inst("decodeArrayOfObjectsOfClasses:forKey:", unarch_decode_obj_cls as *const (), "@@:@@")
        .inst("decodeDictionaryWithKeysOfClass:objectsOfClass:forKey:", unarch_decode_dict_cls as *const (), "@@:##@")
        .inst("decodeDictionaryWithKeysOfClasses:objectsOfClasses:forKey:", unarch_decode_dict_cls as *const (), "@@:@@@")
        .inst("decodePropertyListForKey:", unarch_decode_obj as *const (), "@@:@")
        .inst("decodeTopLevelObjectForKey:error:", unarch_decode_top as *const (), "@@:@^@")
        .inst("decodeTopLevelObjectOfClass:forKey:error:", unarch_decode_top_cls as *const (), "@@:#@^@")
        .inst("decodeTopLevelObjectOfClasses:forKey:error:", unarch_decode_top_cls as *const (), "@@:@@^@")
        .inst("decodeBoolForKey:", unarch_decode_bool as *const (), "B@:@")
        .inst("decodeIntForKey:", unarch_decode_i32 as *const (), "i@:@")
        .inst("decodeInt32ForKey:", unarch_decode_i32 as *const (), "i@:@")
        .inst("decodeInt64ForKey:", unarch_decode_i64 as *const (), "q@:@")
        .inst("decodeIntegerForKey:", unarch_decode_i64 as *const (), "q@:@")
        .inst("decodeFloatForKey:", unarch_decode_f32 as *const (), "f@:@")
        .inst("decodeDoubleForKey:", unarch_decode_f64 as *const (), "d@:@")
        .inst("decodeBytesForKey:returnedLength:", unarch_decode_bytes as *const (), "^v@:@^Q")
        .inst("finishDecoding", unarch_finish as *const (), "v@:")
        .inst("dealloc", unarch_dealloc as *const (), "v@:");
    let _ = Class::new("NSUnarchiver", "NSKeyedUnarchiver").meta("unarchiveObjectWithData:", unarch_data as *const (), "@@:@");
}

unsafe extern "C" fn coder_yes(_this: u64, _: u64) -> u8 {
    1
}
unsafe extern "C" fn coder_no(_this: u64, _: u64) -> u8 {
    0
}

fn retain_obj(x: u64) -> u64 {
    if x == 0 { 0 } else { unsafe { objc::msg_send(x, "retain", &[]) } }
}
fn responds(obj: u64, sel: &str) -> bool {
    obj != 0 && unsafe { objc::msg_send(obj, "respondsToSelector:", &[objc::selector(sel)]) } != 0
}
fn kind_of(obj: u64, name: &str) -> bool {
    let cls = class(name);
    cls != 0 && obj != 0 && unsafe { objc::msg_send(obj, "isKindOfClass:", &[cls]) } != 0
}
fn class_chain(cls: u64) -> Vec<String> {
    let mut out = Vec::new();
    let mut c = cls;
    for _ in 0..64 {
        if c == 0 {
            break;
        }
        out.push(objc::class_name_of_class(c));
        c = unsafe { objc::msg_send(c, "superclass", &[]) };
    }
    out
}
fn pairs_get<'a>(pairs: &'a [(String, PValue)], key: &str) -> Option<&'a PValue> {
    pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

/// Class-name substitutions shared by every archiver (`+setClassName:forClass:`) and every
/// unarchiver (`+setClass:forClassName:`).
static GLOBAL_NAMES: LazyLock<Mutex<HashMap<u64, String>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static GLOBAL_CLASSES: LazyLock<Mutex<HashMap<String, u64>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

// ------------------------------------------------------------------------------------------
// Encoding
// ------------------------------------------------------------------------------------------

struct Encoder {
    /// `$objects`; slot 0 is `$null`.
    objects: Vec<PValue>,
    /// Object pointer → UID, so an object is stored once.
    ids: HashMap<u64, u64>,
    /// The objects in `ids`, retained until the archiver goes away so a temporary freed during
    /// encoding cannot hand its address (and UID) to a different object.
    kept: Vec<u64>,
    /// String value → UID.
    strings: HashMap<String, u64>,
    /// Class name → UID of its `{$classname, $classes}` dictionary.
    classes: HashMap<String, u64>,
    /// Keyed values of the objects being encoded; `frames[0]` is `$top`.
    frames: Vec<Vec<(String, PValue)>>,
    /// Next generated key for `-encodeObject:` without a key, per frame.
    unkeyed: Vec<u64>,
    names: HashMap<u64, String>,
    secure: bool,
    format: i64,
    mdata: u64,
    delegate: u64,
    encoded: u64,
}

impl Encoder {
    fn new(secure: bool, mdata: u64) -> Self {
        Self {
            objects: vec![PValue::String("$null".into())],
            ids: HashMap::new(),
            kept: Vec::new(),
            strings: HashMap::new(),
            classes: HashMap::new(),
            frames: vec![Vec::new()],
            unkeyed: vec![0],
            names: HashMap::new(),
            secure,
            format: bridge::PLIST_BINARY,
            mdata,
            delegate: 0,
            encoded: 0,
        }
    }
}

static ENCODERS: LazyLock<Mutex<HashMap<u64, Encoder>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn with_enc<T>(arch: u64, f: impl FnOnce(&mut Encoder) -> T) -> T {
    let mut g = ENCODERS.lock().unwrap_or_else(|e| e.into_inner());
    let e = g.entry(arch).or_insert_with(|| Encoder::new(false, 0));
    f(e)
}

fn put_value(arch: u64, key: &str, v: PValue) {
    with_enc(arch, |e| {
        let frame = e.frames.last_mut().expect("the $top frame is never popped");
        if let Some(slot) = frame.iter_mut().find(|(k, _)| k == key) {
            slot.1 = v;
        } else {
            frame.push((key.to_string(), v));
        }
    });
}

/// UID of the class dictionary for `name` (with `chain` as `$classes`).
fn class_uid(arch: u64, name: &str, chain: &[String]) -> u64 {
    with_enc(arch, |e| {
        if let Some(&u) = e.classes.get(name) {
            return u;
        }
        let mut classes: Vec<PValue> = vec![PValue::String(name.to_string())];
        classes.extend(chain.iter().filter(|c| c.as_str() != name).map(|c| PValue::String(c.clone())));
        let u = e.objects.len() as u64;
        e.objects.push(PValue::Dict(vec![
            ("$classes".into(), PValue::Array(classes)),
            ("$classname".into(), PValue::String(name.to_string())),
        ]));
        e.classes.insert(name.to_string(), u);
        u
    })
}

/// The archived name of `cls`: this archiver's substitution, the global one, or the class name.
fn archived_name(arch: u64, cls: u64) -> String {
    if let Some(n) = with_enc(arch, |e| e.names.get(&cls).cloned()) {
        return n;
    }
    if let Some(n) = GLOBAL_NAMES.lock().unwrap_or_else(|e| e.into_inner()).get(&cls).cloned() {
        return n;
    }
    objc::class_name_of_class(cls)
}

fn reserve(arch: u64, obj: u64) -> u64 {
    let kept = retain_obj(obj);
    with_enc(arch, |e| {
        let u = e.objects.len() as u64;
        e.objects.push(PValue::Null);
        e.ids.insert(obj, u);
        e.kept.push(kept);
        u
    })
}
fn fill(arch: u64, uid: u64, v: PValue) {
    with_enc(arch, |e| e.objects[uid as usize] = v);
}

/// A plain property-list value for a number object, CF or not (constant `@1` literals).
fn number_value(obj: u64) -> Option<PValue> {
    let tid = bridge::type_id(obj as _) as u16;
    if tid == cf::TYPE_BOOLEAN {
        return Some(PValue::Bool(bridge::bool_of(obj as _)));
    }
    if tid == cf::TYPE_NUMBER {
        if bridge::num_is_float(obj as _) {
            return Some(PValue::Real(bridge::num_as_f64(obj as _).unwrap_or(0.0)));
        }
        return Some(PValue::Int(bridge::num_as_i64(obj as _).unwrap_or(0) as i128));
    }
    if tid != 0 || !kind_of(obj, "NSNumber") {
        return None;
    }
    let enc = unsafe { objc::msg_send(obj, "objCType", &[]) };
    let kind = if enc == 0 { b'q' } else { unsafe { *(enc as *const u8) } };
    if kind == b'd' || kind == b'f' {
        let imp = objc::find_method_imp(obj, objc::selector("doubleValue"));
        if imp == 0 {
            return None;
        }
        let f: unsafe extern "C" fn(u64, u64) -> f64 = unsafe { std::mem::transmute(imp) };
        return Some(PValue::Real(unsafe { f(obj, objc::selector("doubleValue")) }));
    }
    if kind == b'c' || kind == b'B' {
        let v = unsafe { objc::msg_send(obj, "longLongValue", &[]) } as i64;
        if kind == b'B' || v == 0 || v == 1 {
            return Some(PValue::Bool(v != 0));
        }
    }
    Some(PValue::Int(unsafe { objc::msg_send(obj, "longLongValue", &[]) } as i64 as i128))
}

fn string_text(obj: u64) -> Option<String> {
    if let Some(s) = bridge::str_text(obj as _) {
        return Some(s);
    }
    if !kind_of(obj, "NSString") {
        return None;
    }
    let p = unsafe { objc::msg_send(obj, "UTF8String", &[]) };
    Some(cstr(p))
}

fn uid_array(arch: u64, items: &[u64]) -> PValue {
    PValue::Array(items.iter().map(|&o| PValue::Uid(encode_object(arch, o))).collect())
}

/// Encodes `obj` into the archive and answers its UID (0 for nil).
fn encode_object(arch: u64, obj: u64) -> u64 {
    if obj == 0 {
        return 0;
    }
    let mut obj = obj;
    if responds(obj, "replacementObjectForKeyedArchiver:") {
        obj = unsafe { objc::msg_send(obj, "replacementObjectForKeyedArchiver:", &[arch]) };
        if obj == 0 {
            return 0;
        }
    }
    let delegate = with_enc(arch, |e| e.delegate);
    if delegate != 0 && responds(delegate, "archiver:willEncodeObject:") {
        obj = unsafe { objc::msg_send(delegate, "archiver:willEncodeObject:", &[arch, obj]) };
        if obj == 0 {
            return 0;
        }
    }
    if let Some(u) = with_enc(arch, |e| e.ids.get(&obj).copied()) {
        return u;
    }
    let uid = encode_new(arch, obj);
    if delegate != 0 && responds(delegate, "archiver:didEncodeObject:") {
        unsafe { objc::msg_send(delegate, "archiver:didEncodeObject:", &[arch, obj]) };
    }
    uid
}

fn encode_new(arch: u64, obj: u64) -> u64 {
    let tid = cf::bridged_type_id(obj as _) as u16;
    let mutable = bridge::is_mutable(obj as _);
    let builtin = |name: &str, chain: &[&str]| -> (String, Vec<String>) { (name.to_string(), chain.iter().map(|s| s.to_string()).collect()) };

    if let Some(s) = string_text(obj).filter(|_| tid == cf::TYPE_STRING || tid == 0) {
        if !(mutable || kind_of(obj, "NSMutableString") && tid == 0) {
            if let Some(u) = with_enc(arch, |e| e.strings.get(&s).copied()) {
                let kept = retain_obj(obj);
                with_enc(arch, |e| {
                    e.ids.insert(obj, u);
                    e.kept.push(kept);
                });
                return u;
            }
            let u = reserve(arch, obj);
            fill(arch, u, PValue::String(s.clone()));
            with_enc(arch, |e| e.strings.insert(s, u));
            return u;
        }
        let u = reserve(arch, obj);
        let (n, c) = builtin("NSMutableString", &["NSMutableString", "NSString", "NSObject"]);
        let cu = class_uid(arch, &n, &c);
        fill(arch, u, PValue::Dict(vec![("NS.string".into(), PValue::String(s)), ("$class".into(), PValue::Uid(cu))]));
        return u;
    }
    if let Some(v) = number_value(obj) {
        let u = reserve(arch, obj);
        fill(arch, u, v);
        return u;
    }
    if tid == cf::TYPE_DATA || (tid == 0 && kind_of(obj, "NSData")) {
        let bytes = bridge::data_bytes(obj as _).unwrap_or_else(|| unsafe {
            let n = objc::msg_send(obj, "length", &[]) as usize;
            let p = objc::msg_send(obj, "bytes", &[]) as *const u8;
            if p.is_null() || n == 0 { Vec::new() } else { std::slice::from_raw_parts(p, n).to_vec() }
        });
        let u = reserve(arch, obj);
        if mutable || kind_of(obj, "NSMutableData") {
            let (n, c) = builtin("NSMutableData", &["NSMutableData", "NSData", "NSObject"]);
            let cu = class_uid(arch, &n, &c);
            fill(arch, u, PValue::Dict(vec![("NS.data".into(), PValue::Data(bytes)), ("$class".into(), PValue::Uid(cu))]));
        } else {
            fill(arch, u, PValue::Data(bytes));
        }
        return u;
    }
    if tid == cf::TYPE_DATE {
        let u = reserve(arch, obj);
        let cu = class_uid(arch, "NSDate", &["NSDate".into(), "NSObject".into()]);
        fill(arch, u, PValue::Dict(vec![("NS.time".into(), PValue::Real(bridge::date_abs(obj as _))), ("$class".into(), PValue::Uid(cu))]));
        return u;
    }
    if tid == cf::TYPE_NULL {
        let u = reserve(arch, obj);
        let cu = class_uid(arch, "NSNull", &["NSNull".into(), "NSObject".into()]);
        fill(arch, u, PValue::Dict(vec![("$class".into(), PValue::Uid(cu))]));
        return u;
    }
    if tid == cf::TYPE_ARRAY {
        let u = reserve(arch, obj);
        let items: Vec<u64> = bridge::arr_values(obj as _).into_iter().map(|v| v as u64).collect();
        let list = uid_array(arch, &items);
        let (n, c) = if mutable || kind_of(obj, "NSMutableArray") {
            builtin("NSMutableArray", &["NSMutableArray", "NSArray", "NSObject"])
        } else {
            builtin("NSArray", &["NSArray", "NSObject"])
        };
        let cu = class_uid(arch, &n, &c);
        fill(arch, u, PValue::Dict(vec![("NS.objects".into(), list), ("$class".into(), PValue::Uid(cu))]));
        return u;
    }
    if tid == cf::TYPE_DICTIONARY {
        let u = reserve(arch, obj);
        let pairs = bridge::dict_pairs(obj as _);
        let keys: Vec<u64> = pairs.iter().map(|(k, _)| *k as u64).collect();
        let vals: Vec<u64> = pairs.iter().map(|(_, v)| *v as u64).collect();
        let keys = uid_array(arch, &keys);
        let vals = uid_array(arch, &vals);
        let (n, c) = if mutable || kind_of(obj, "NSMutableDictionary") {
            builtin("NSMutableDictionary", &["NSMutableDictionary", "NSDictionary", "NSObject"])
        } else {
            builtin("NSDictionary", &["NSDictionary", "NSObject"])
        };
        let cu = class_uid(arch, &n, &c);
        fill(arch, u, PValue::Dict(vec![("NS.keys".into(), keys), ("NS.objects".into(), vals), ("$class".into(), PValue::Uid(cu))]));
        return u;
    }
    if tid == cf::TYPE_SET {
        let u = reserve(arch, obj);
        let items: Vec<u64> = bridge::set_values(obj as _).into_iter().map(|v| v as u64).collect();
        let list = uid_array(arch, &items);
        let (n, c) = if mutable || kind_of(obj, "NSMutableSet") {
            builtin("NSMutableSet", &["NSMutableSet", "NSSet", "NSObject"])
        } else {
            builtin("NSSet", &["NSSet", "NSObject"])
        };
        let cu = class_uid(arch, &n, &c);
        fill(arch, u, PValue::Dict(vec![("NS.objects".into(), list), ("$class".into(), PValue::Uid(cu))]));
        return u;
    }
    if tid == cf::TYPE_URL {
        let u = reserve(arch, obj);
        let base = unsafe { objc::msg_send(obj, "baseURL", &[]) };
        let rel = unsafe { objc::msg_send(obj, "relativeString", &[]) };
        let bu = encode_object(arch, base);
        let ru = encode_object(arch, rel);
        let cu = class_uid(arch, "NSURL", &["NSURL".into(), "NSObject".into()]);
        fill(arch, u, PValue::Dict(vec![("NS.base".into(), PValue::Uid(bu)), ("NS.relative".into(), PValue::Uid(ru)), ("$class".into(), PValue::Uid(cu))]));
        return u;
    }
    if tid == cf::TYPE_UUID {
        let u = reserve(arch, obj);
        let cu = class_uid(arch, "NSUUID", &["NSUUID".into(), "NSObject".into()]);
        fill(arch, u, PValue::Dict(vec![("NS.uuidbytes".into(), PValue::Data(bridge::uuid_bytes(obj as _).to_vec())), ("$class".into(), PValue::Uid(cu))]));
        return u;
    }
    if tid == 0 && kind_of(obj, "NSOrderedSet") {
        let u = reserve(arch, obj);
        let arr = unsafe { objc::msg_send(obj, "array", &[]) };
        let items: Vec<u64> = bridge::arr_values(arr as _).into_iter().map(|v| v as u64).collect();
        let list = uid_array(arch, &items);
        let (n, c) = if kind_of(obj, "NSMutableOrderedSet") {
            builtin("NSMutableOrderedSet", &["NSMutableOrderedSet", "NSOrderedSet", "NSObject"])
        } else {
            builtin("NSOrderedSet", &["NSOrderedSet", "NSObject"])
        };
        let cu = class_uid(arch, &n, &c);
        fill(arch, u, PValue::Dict(vec![("NS.objects".into(), list), ("$class".into(), PValue::Uid(cu))]));
        return u;
    }

    // Any other object writes itself with -encodeWithCoder: (raising, as on macOS, when it
    // does not adopt NSCoding).
    let cls = if responds(obj, "classForKeyedArchiver") {
        unsafe { objc::msg_send(obj, "classForKeyedArchiver", &[]) }
    } else {
        objc::object_get_class(obj)
    };
    let u = reserve(arch, obj);
    with_enc(arch, |e| {
        e.frames.push(Vec::new());
        e.unkeyed.push(0);
    });
    unsafe { objc::msg_send(obj, "encodeWithCoder:", &[arch]) };
    let mut pairs = with_enc(arch, |e| {
        e.unkeyed.pop();
        e.frames.pop().unwrap_or_default()
    });
    let name = archived_name(arch, cls);
    let chain: Vec<String> = class_chain(cls).into_iter().map(|c| archived_name_of_chain(arch, &c)).collect();
    let cu = class_uid(arch, &name, &chain);
    pairs.push(("$class".into(), PValue::Uid(cu)));
    fill(arch, u, PValue::Dict(pairs));
    u
}

fn archived_name_of_chain(arch: u64, name: &str) -> String {
    let cls = class(name);
    if cls == 0 { name.to_string() } else { archived_name(arch, cls) }
}

fn archive_bytes(arch: u64) -> Vec<u8> {
    let (objects, top, format) = with_enc(arch, |e| (e.objects.clone(), e.frames.first().cloned().unwrap_or_default(), e.format));
    let root = PValue::Dict(vec![
        ("$version".into(), PValue::Int(VERSION)),
        ("$archiver".into(), PValue::String("NSKeyedArchiver".into())),
        ("$top".into(), PValue::Dict(top)),
        ("$objects".into(), PValue::Array(objects)),
    ]);
    let format = if format == bridge::PLIST_XML { bridge::PLIST_XML } else { bridge::PLIST_BINARY };
    cf::plist::write_bytes(&root, format).unwrap_or_default()
}

unsafe extern "C" fn arch_init(this: u64, _: u64) -> u64 {
    ENCODERS.lock().unwrap_or_else(|e| e.into_inner()).insert(this, Encoder::new(false, 0));
    this
}
unsafe extern "C" fn arch_init_sec(this: u64, _: u64, sec: u8) -> u64 {
    ENCODERS.lock().unwrap_or_else(|e| e.into_inner()).insert(this, Encoder::new(sec != 0, 0));
    this
}
unsafe extern "C" fn arch_init_mdata(this: u64, _: u64, mdata: u64) -> u64 {
    ENCODERS.lock().unwrap_or_else(|e| e.into_inner()).insert(this, Encoder::new(false, retain_obj(mdata)));
    this
}
unsafe extern "C" fn arch_set_sec(this: u64, _: u64, sec: u8) {
    with_enc(this, |e| e.secure = sec != 0);
}
unsafe extern "C" fn arch_get_sec(this: u64, _: u64) -> u8 {
    u8::from(with_enc(this, |e| e.secure))
}
unsafe extern "C" fn arch_set_fmt(this: u64, _: u64, fmt: u64) {
    with_enc(this, |e| e.format = fmt as i64);
}
unsafe extern "C" fn arch_get_fmt(this: u64, _: u64) -> u64 {
    with_enc(this, |e| e.format as u64)
}
unsafe extern "C" fn arch_set_delegate(this: u64, _: u64, d: u64) {
    with_enc(this, |e| e.delegate = d);
}
unsafe extern "C" fn arch_delegate(this: u64, _: u64) -> u64 {
    with_enc(this, |e| e.delegate)
}
unsafe extern "C" fn arch_set_name(this: u64, _: u64, name: u64, cls: u64) {
    with_enc(this, |e| {
        if name == 0 {
            e.names.remove(&cls);
        } else {
            e.names.insert(cls, text(name));
        }
    });
}
unsafe extern "C" fn arch_name(this: u64, _: u64, cls: u64) -> u64 {
    match with_enc(this, |e| e.names.get(&cls).cloned()) {
        Some(n) => ns(&n),
        None => 0,
    }
}
unsafe extern "C" fn arch_set_global_name(_c: u64, _: u64, name: u64, cls: u64) {
    let mut g = GLOBAL_NAMES.lock().unwrap_or_else(|e| e.into_inner());
    if name == 0 {
        g.remove(&cls);
    } else {
        g.insert(cls, text(name));
    }
}
unsafe extern "C" fn arch_global_name(_c: u64, _: u64, cls: u64) -> u64 {
    match GLOBAL_NAMES.lock().unwrap_or_else(|e| e.into_inner()).get(&cls).cloned() {
        Some(n) => ns(&n),
        None => 0,
    }
}
unsafe extern "C" fn arch_encode_obj(this: u64, _: u64, obj: u64, key: u64) {
    let u = encode_object(this, obj);
    put_value(this, &text(key), PValue::Uid(u));
}
unsafe extern "C" fn arch_encode_obj_unkeyed(this: u64, _: u64, obj: u64) {
    let u = encode_object(this, obj);
    let key = with_enc(this, |e| {
        let n = e.unkeyed.last_mut().expect("a frame per object");
        let k = format!("${n}");
        *n += 1;
        k
    });
    put_value(this, &key, PValue::Uid(u));
}
unsafe extern "C" fn arch_encode_bool(this: u64, _: u64, v: u8, key: u64) {
    put_value(this, &text(key), PValue::Bool(v != 0));
}
unsafe extern "C" fn arch_encode_i32(this: u64, _: u64, v: i32, key: u64) {
    put_value(this, &text(key), PValue::Int(v as i128));
}
unsafe extern "C" fn arch_encode_i64(this: u64, _: u64, v: i64, key: u64) {
    put_value(this, &text(key), PValue::Int(v as i128));
}
unsafe extern "C" fn arch_encode_f32(this: u64, _: u64, v: f32, key: u64) {
    put_value(this, &text(key), PValue::Real(v as f64));
}
unsafe extern "C" fn arch_encode_f64(this: u64, _: u64, v: f64, key: u64) {
    put_value(this, &text(key), PValue::Real(v));
}
unsafe extern "C" fn arch_encode_bytes(this: u64, _: u64, ptr: *const u8, len: usize, key: u64) {
    let b = if ptr.is_null() || len == 0 { Vec::new() } else { std::slice::from_raw_parts(ptr, len).to_vec() };
    put_value(this, &text(key), PValue::Data(b));
}
unsafe extern "C" fn arch_finish(this: u64, _: u64) {
    let bytes = archive_bytes(this);
    let data = bridge::data_new(&bytes, false) as u64;
    let (old, mdata) = with_enc(this, |e| (std::mem::replace(&mut e.encoded, data), e.mdata));
    if old != 0 {
        release_msg(old);
    }
    if mdata != 0 {
        objc::msg_send(mdata, "appendBytes:length:", &[bytes.as_ptr() as u64, bytes.len() as u64]);
    }
    let delegate = with_enc(this, |e| e.delegate);
    if delegate != 0 {
        if responds(delegate, "archiverWillFinish:") {
            objc::msg_send(delegate, "archiverWillFinish:", &[this]);
        }
        if responds(delegate, "archiverDidFinish:") {
            objc::msg_send(delegate, "archiverDidFinish:", &[this]);
        }
    }
}
unsafe extern "C" fn arch_encoded_data(this: u64, _: u64) -> u64 {
    if with_enc(this, |e| e.encoded) == 0 {
        arch_finish(this, 0);
    }
    autorelease(retain_obj(with_enc(this, |e| e.encoded)))
}
unsafe extern "C" fn arch_dealloc(this: u64, _: u64) {
    let st = ENCODERS.lock().unwrap_or_else(|e| e.into_inner()).remove(&this);
    if let Some(st) = st {
        release_msg(st.mdata);
        release_msg(st.encoded);
        for o in st.kept {
            release_msg(o);
        }
    }
    objc::call_super_dealloc(this, arch_dealloc as *const ());
}

/// A finished archive of `root` under the key `root`.
fn archive_root(root: u64, secure: bool) -> u64 {
    let arch = unsafe { objc::msg_send(class("NSKeyedArchiver"), "alloc", &[]) };
    unsafe { arch_init_sec(arch, 0, u8::from(secure)) };
    unsafe { arch_encode_obj(arch, 0, root, ns("root")) };
    let bytes = archive_bytes(arch);
    release_msg(arch);
    autorelease(bridge::data_new(&bytes, false) as u64)
}
unsafe extern "C" fn arch_data(_c: u64, _: u64, root: u64) -> u64 {
    archive_root(root, false)
}
unsafe extern "C" fn arch_data_err(_c: u64, _: u64, root: u64, sec: u8, err: *mut u64) -> u64 {
    if !err.is_null() {
        *err = 0;
    }
    archive_root(root, sec != 0)
}
unsafe extern "C" fn arch_to_file(_c: u64, _: u64, root: u64, path: u64) -> u8 {
    let data = archive_root(root, false);
    let bytes = bridge::data_bytes(data as _).unwrap_or_default();
    u8::from(std::fs::write(rewrite_mac_path(&text(path)), bytes).is_ok())
}

// ------------------------------------------------------------------------------------------
// Decoding
// ------------------------------------------------------------------------------------------

struct Decoder {
    objects: Vec<PValue>,
    /// UID → decoded object (+1), so shared references and cycles resolve to one instance.
    cache: HashMap<u64, u64>,
    /// Keyed values of the objects being decoded; `frames[0]` is `$top`.
    frames: Vec<Vec<(String, PValue)>>,
    unkeyed: Vec<u64>,
    classes: HashMap<String, u64>,
    /// NSData kept alive for `-decodeBytesForKey:returnedLength:` until the unarchiver goes away.
    keep: Vec<u64>,
    error: u64,
    secure: bool,
    policy: u64,
    delegate: u64,
    /// Written by Obuntu releases before this archiver: `$top` and containers hold plain
    /// integer indexes instead of UIDs, and an object that could not be stored is a null.
    legacy: bool,
}

static DECODERS: LazyLock<Mutex<HashMap<u64, Decoder>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn with_dec<T>(un: u64, f: impl FnOnce(&mut Decoder) -> T) -> Option<T> {
    DECODERS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&un).map(f)
}

/// Splits a keyed archive into `$objects` and `$top`.
fn parse_archive(bytes: &[u8]) -> Option<(Vec<PValue>, Vec<(String, PValue)>)> {
    let PValue::Dict(root) = cf::plist::parse_bytes(bytes).ok()? else { return None };
    let Some(PValue::Array(objects)) = pairs_get(&root, "$objects").cloned() else { return None };
    let Some(PValue::Dict(top)) = pairs_get(&root, "$top").cloned() else { return None };
    Some((objects, top))
}

fn set_error(un: u64, code: i64, msg: &str) {
    let mut slot = 0u64;
    write_ns_error(&mut slot, bridge::err_cocoa() as u64, code, msg);
    let kept = retain_obj(slot);
    let old = with_dec(un, |d| std::mem::replace(&mut d.error, kept)).unwrap_or(0);
    release_msg(old);
}

fn value_for(un: u64, key: &str) -> Option<PValue> {
    with_dec(un, |d| d.frames.last().and_then(|f| pairs_get(f, key).cloned())).flatten()
}

/// The class to instantiate for an archived `$classes` list: a substitution, else the first
/// name this process has.
fn resolve_class(un: u64, names: &[String]) -> u64 {
    for n in names {
        if let Some(c) = with_dec(un, |d| d.classes.get(n).copied()).flatten() {
            return c;
        }
        if let Some(&c) = GLOBAL_CLASSES.lock().unwrap_or_else(|e| e.into_inner()).get(n) {
            return c;
        }
        let c = class(n);
        if c != 0 {
            return c;
        }
    }
    0
}

/// A plist value that is not an object reference, as a +1 Foundation object.
fn plain_object(v: &PValue) -> u64 {
    match v {
        PValue::Null => retain_obj(bridge::null_obj() as u64),
        PValue::Uid(_) => 0,
        other => cf::plist::to_cf(other, false, false) as u64,
    }
}

/// Decodes the object stored at `uid` (+1; 0 for nil or failure).
fn decode_uid(un: u64, uid: u64) -> u64 {
    if uid == 0 {
        return 0;
    }
    if let Some(o) = with_dec(un, |d| d.cache.get(&uid).copied()).flatten() {
        return retain_obj(o);
    }
    let Some(v) = with_dec(un, |d| d.objects.get(uid as usize).cloned()).flatten() else {
        set_error(un, ERR_CORRUPT, &format!("object reference {uid} is outside the archive"));
        return 0;
    };
    let obj = match &v {
        PValue::Dict(pairs) => match pairs_get(pairs, "$class") {
            Some(PValue::Uid(cu)) => decode_instance(un, uid, pairs, *cu),
            _ => plain_object(&v),
        },
        PValue::Uid(inner) => decode_uid(un, *inner),
        other => plain_object(other),
    };
    let delegate = with_dec(un, |d| d.delegate).unwrap_or(0);
    let obj = if obj != 0 && delegate != 0 && responds(delegate, "unarchiver:didDecodeObject:") {
        let r = unsafe { objc::msg_send(delegate, "unarchiver:didDecodeObject:", &[un, obj]) };
        if r != obj {
            retain_obj(r);
            release_msg(obj);
        }
        r
    } else {
        obj
    };
    let replaced = with_dec(un, |d| d.cache.insert(uid, obj)).flatten();
    if let Some(old) = replaced {
        if old != obj {
            release_msg(old);
        }
    }
    retain_obj(obj)
}

fn decode_list(un: u64, v: Option<&PValue>, pairs: &[(String, PValue)], prefix: &str) -> Vec<u64> {
    let uids: Vec<u64> = match v {
        Some(PValue::Array(items)) => items.iter().map(|i| if let PValue::Uid(u) = i { *u } else { 0 }).collect(),
        // Older archives spell the elements out as NS.object.0, NS.object.1, ...
        _ => (0..).map_while(|i| match pairs_get(pairs, &format!("{prefix}.{i}")) {
            Some(PValue::Uid(u)) => Some(*u),
            _ => None,
        })
        .collect(),
    };
    uids.into_iter().map(|u| decode_uid(un, u)).collect()
}

fn release_all(objs: Vec<u64>) {
    for o in objs {
        release_msg(o);
    }
}

fn decode_instance(un: u64, uid: u64, pairs: &[(String, PValue)], class_uid: u64) -> u64 {
    let Some(PValue::Dict(cinfo)) = with_dec(un, |d| d.objects.get(class_uid as usize).cloned()).flatten() else {
        set_error(un, ERR_CORRUPT, "an archived object has no class description");
        return 0;
    };
    let mut names: Vec<String> = match pairs_get(&cinfo, "$classes") {
        Some(PValue::Array(list)) => list.iter().filter_map(|n| if let PValue::String(s) = n { Some(s.clone()) } else { None }).collect(),
        _ => Vec::new(),
    };
    if let Some(PValue::String(n)) = pairs_get(&cinfo, "$classname") {
        if !names.contains(n) {
            names.insert(0, n.clone());
        }
    }
    let first = names.first().cloned().unwrap_or_default();
    let has = |n: &str| names.iter().any(|x| x == n);
    let mutable = first.starts_with("NSMutable") || first.starts_with("__NSArrayM") || first.starts_with("__NSDictionaryM");

    if has("NSArray") || has("NSSet") || has("NSOrderedSet") {
        let items = decode_list(un, pairs_get(pairs, "NS.objects"), pairs, "NS.object");
        let made = if has("NSOrderedSet") {
            let arr = bridge::arr_new(&items.iter().map(|&o| o as bridge::Obj).collect::<Vec<_>>(), false) as u64;
            let cls = class(if mutable { "NSMutableOrderedSet" } else { "NSOrderedSet" });
            let set = unsafe { objc::msg_send(if cls != 0 { cls } else { class("NSOrderedSet") }, "orderedSetWithArray:", &[arr]) };
            release_msg(arr);
            retain_obj(set)
        } else if has("NSSet") {
            let cls = class(if mutable { "NSMutableSet" } else { "NSSet" });
            stamp(bridge::set_new(&items.iter().map(|&o| o as bridge::Obj).collect::<Vec<_>>(), mutable) as u64, cls)
        } else {
            let cls = class(if mutable { "NSMutableArray" } else { "NSArray" });
            stamp(bridge::arr_new(&items.iter().map(|&o| o as bridge::Obj).collect::<Vec<_>>(), mutable) as u64, cls)
        };
        release_all(items);
        return made;
    }
    if has("NSDictionary") {
        let keys = decode_list(un, pairs_get(pairs, "NS.keys"), pairs, "NS.key");
        let vals = decode_list(un, pairs_get(pairs, "NS.objects"), pairs, "NS.object");
        let n = keys.len().min(vals.len());
        let k: Vec<bridge::Obj> = keys[..n].iter().map(|&o| o as bridge::Obj).collect();
        let v: Vec<bridge::Obj> = vals[..n].iter().map(|&o| o as bridge::Obj).collect();
        let cls = class(if mutable { "NSMutableDictionary" } else { "NSDictionary" });
        let made = stamp(bridge::dict_from(&k, &v, mutable) as u64, cls);
        release_all(keys);
        release_all(vals);
        return made;
    }
    if has("NSString") {
        let s = match pairs_get(pairs, "NS.string") {
            Some(PValue::String(s)) => s.clone(),
            _ => match pairs_get(pairs, "NS.bytes") {
                Some(PValue::Data(b)) => String::from_utf8_lossy(b).into_owned(),
                _ => String::new(),
            },
        };
        let cls = class(if mutable { "NSMutableString" } else { "NSString" });
        return stamp(bridge::str_new(&s, mutable) as u64, cls);
    }
    if has("NSData") {
        let b = match pairs_get(pairs, "NS.data").or_else(|| pairs_get(pairs, "NS.bytes")) {
            Some(PValue::Data(b)) => b.clone(),
            _ => Vec::new(),
        };
        let cls = class(if mutable { "NSMutableData" } else { "NSData" });
        return stamp(bridge::data_new(&b, mutable) as u64, cls);
    }
    if has("NSDate") {
        let t = match pairs_get(pairs, "NS.time") {
            Some(PValue::Real(t)) => *t,
            Some(PValue::Int(t)) => *t as f64,
            _ => 0.0,
        };
        return bridge::date_new(t) as u64;
    }
    if has("NSNull") {
        return retain_obj(bridge::null_obj() as u64);
    }
    if has("NSURL") {
        let base = match pairs_get(pairs, "NS.base") {
            Some(PValue::Uid(u)) => decode_uid(un, *u),
            _ => 0,
        };
        let rel = match pairs_get(pairs, "NS.relative") {
            Some(PValue::Uid(u)) => decode_uid(un, *u),
            _ => 0,
        };
        let url = unsafe { objc::msg_send(class("NSURL"), "URLWithString:relativeToURL:", &[rel, base]) };
        release_msg(rel);
        release_msg(base);
        return retain_obj(url);
    }
    if has("NSUUID") {
        if let Some(PValue::Data(b)) = pairs_get(pairs, "NS.uuidbytes") {
            if b.len() == 16 {
                let u = unsafe { objc::msg_send(class("NSUUID"), "alloc", &[]) };
                return unsafe { objc::msg_send(u, "initWithUUIDBytes:", &[b.as_ptr() as u64]) };
            }
        }
        set_error(un, ERR_CORRUPT, "an archived NSUUID has no 16 UUID bytes");
        return 0;
    }

    let mut cls = resolve_class(un, &names);
    if cls == 0 {
        let delegate = with_dec(un, |d| d.delegate).unwrap_or(0);
        if delegate != 0 && responds(delegate, "unarchiver:cannotDecodeObjectOfClassName:originalClasses:") {
            let list: Vec<bridge::Obj> = names.iter().map(|n| bridge::str_new(n, false)).collect();
            let arr = bridge::arr_new(&list, false) as u64;
            for s in list {
                bridge::release(s);
            }
            cls = unsafe { objc::msg_send(delegate, "unarchiver:cannotDecodeObjectOfClassName:originalClasses:", &[un, ns(&first), arr]) };
            release_msg(arr);
        }
    }
    if cls == 0 {
        set_error(un, ERR_CORRUPT, &format!("cannot decode object of class ({first}) for key (root); the class may be defined in source code or a library that is not linked"));
        return 0;
    }
    if !responds_class(cls, "initWithCoder:") {
        set_error(un, ERR_CORRUPT, &format!("class ({}) does not adopt NSCoding", objc::class_name_of_class(cls)));
        return 0;
    }
    let obj = unsafe { objc::msg_send(cls, "alloc", &[]) };
    if obj == 0 {
        return 0;
    }
    // Cached before -initWithCoder: so references back to this object (cycles) find it.
    with_dec(un, |d| d.cache.insert(uid, obj));
    with_dec(un, |d| {
        d.frames.push(pairs.to_vec());
        d.unkeyed.push(0);
    });
    let mut made = unsafe { objc::msg_send(obj, "initWithCoder:", &[un]) };
    with_dec(un, |d| {
        d.frames.pop();
        d.unkeyed.pop();
    });
    if made != 0 && responds(made, "awakeAfterUsingCoder:") {
        let awake = unsafe { objc::msg_send(made, "awakeAfterUsingCoder:", &[un]) };
        if awake != made {
            retain_obj(awake);
            release_msg(made);
            made = awake;
        }
    }
    // The cache entry for `obj` was +0 (owned by the init chain); decode_uid stores `made`.
    with_dec(un, |d| d.cache.remove(&uid));
    made
}

fn responds_class(cls: u64, sel: &str) -> bool {
    unsafe { objc::msg_send(cls, "instancesRespondToSelector:", &[objc::selector(sel)]) != 0 }
}

/// Decodes the object stored under `key` in the current frame (+0 autoreleased).
fn decode_key(un: u64, key: &str) -> u64 {
    match value_for(un, key) {
        Some(PValue::Uid(u)) => autorelease(decode_uid(un, u)),
        Some(PValue::Int(i)) if is_legacy(un) && i > 0 => autorelease(decode_legacy(un, i as u64)),
        Some(other) => autorelease(plain_object(&other)),
        None => 0,
    }
}

fn is_legacy(un: u64) -> bool {
    with_dec(un, |d| d.legacy).unwrap_or(false)
}

/// An object of a pre-UID Obuntu archive: the plain value at `$objects[index]`, nil for the
/// null it wrote in place of an object it could not store.
fn decode_legacy(un: u64, index: u64) -> u64 {
    match with_dec(un, |d| d.objects.get(index as usize).cloned()).flatten() {
        Some(PValue::Null) | None => 0,
        Some(v) => plain_object(&without_lost(v)),
    }
}

/// Drops the nulls a pre-UID Obuntu archive wrote for objects it could not store, so a
/// container reads back with the objects it really has instead of NSNull placeholders.
fn without_lost(v: PValue) -> PValue {
    match v {
        PValue::Array(items) => PValue::Array(items.into_iter().filter(|i| *i != PValue::Null).map(without_lost).collect()),
        PValue::Dict(pairs) => PValue::Dict(pairs.into_iter().filter(|(_, v)| *v != PValue::Null).map(|(k, v)| (k, without_lost(v))).collect()),
        other => other,
    }
}

fn number_for(un: u64, key: &str) -> Option<PValue> {
    match value_for(un, key)? {
        PValue::Uid(u) => with_dec(un, |d| d.objects.get(u as usize).cloned()).flatten(),
        v => Some(v),
    }
}
fn int_for(un: u64, key: &str) -> i64 {
    match number_for(un, key) {
        Some(PValue::Int(n)) => n as i64,
        Some(PValue::Real(f)) => f as i64,
        Some(PValue::Bool(b)) => i64::from(b),
        _ => 0,
    }
}
fn real_for(un: u64, key: &str) -> f64 {
    match number_for(un, key) {
        Some(PValue::Int(n)) => n as f64,
        Some(PValue::Real(f)) => f,
        Some(PValue::Bool(b)) => f64::from(u8::from(b)),
        _ => 0.0,
    }
}

fn has_uid(v: &PValue) -> bool {
    match v {
        PValue::Uid(_) => true,
        PValue::Array(items) => items.iter().any(has_uid),
        PValue::Dict(pairs) => pairs.iter().any(|(_, v)| has_uid(v)),
        _ => false,
    }
}

fn new_decoder(un: u64, data: u64) -> bool {
    let bytes = bridge::data_bytes(data as _).unwrap_or_default();
    let parsed = parse_archive(&bytes);
    let ok = parsed.is_some();
    let (objects, top) = parsed.unwrap_or_default();
    let legacy = ok && !objects.iter().any(has_uid) && !top.iter().any(|(_, v)| has_uid(v));
    let d = Decoder {
        objects,
        cache: HashMap::new(),
        frames: vec![top],
        unkeyed: vec![0],
        classes: HashMap::new(),
        keep: Vec::new(),
        error: 0,
        secure: false,
        policy: POLICY_SET_ERROR,
        delegate: 0,
        legacy,
    };
    DECODERS.lock().unwrap_or_else(|e| e.into_inner()).insert(un, d);
    ok
}

unsafe extern "C" fn unarch_init_empty(this: u64, _: u64) -> u64 {
    new_decoder(this, 0);
    this
}
unsafe extern "C" fn unarch_init_data(this: u64, _: u64, data: u64) -> u64 {
    if !new_decoder(this, data) {
        set_error(this, ERR_CORRUPT, "the data is not a keyed archive");
    }
    this
}
unsafe extern "C" fn unarch_init_err(this: u64, _: u64, data: u64, err: *mut u64) -> u64 {
    if !err.is_null() {
        *err = 0;
    }
    if new_decoder(this, data) {
        with_dec(this, |d| d.secure = true);
        return this;
    }
    write_ns_error(err, bridge::err_cocoa() as u64, ERR_CORRUPT, "The data couldn't be read because it isn't in the correct format.");
    release_msg(this);
    0
}
unsafe extern "C" fn unarch_set_sec(this: u64, _: u64, v: u8) {
    with_dec(this, |d| d.secure = v != 0);
}
unsafe extern "C" fn unarch_get_sec(this: u64, _: u64) -> u8 {
    u8::from(with_dec(this, |d| d.secure).unwrap_or(false))
}
unsafe extern "C" fn unarch_set_policy(this: u64, _: u64, v: u64) {
    with_dec(this, |d| d.policy = v);
}
unsafe extern "C" fn unarch_get_policy(this: u64, _: u64) -> u64 {
    with_dec(this, |d| d.policy).unwrap_or(POLICY_SET_ERROR)
}
unsafe extern "C" fn unarch_error(this: u64, _: u64) -> u64 {
    with_dec(this, |d| d.error).unwrap_or(0)
}
unsafe extern "C" fn unarch_set_delegate(this: u64, _: u64, v: u64) {
    with_dec(this, |d| d.delegate = v);
}
unsafe extern "C" fn unarch_delegate(this: u64, _: u64) -> u64 {
    with_dec(this, |d| d.delegate).unwrap_or(0)
}
unsafe extern "C" fn unarch_set_class(this: u64, _: u64, cls: u64, name: u64) {
    let n = text(name);
    with_dec(this, |d| {
        if cls == 0 {
            d.classes.remove(&n);
        } else {
            d.classes.insert(n, cls);
        }
    });
}
unsafe extern "C" fn unarch_class(this: u64, _: u64, name: u64) -> u64 {
    with_dec(this, |d| d.classes.get(&text(name)).copied()).flatten().unwrap_or(0)
}
unsafe extern "C" fn unarch_set_global_class(_c: u64, _: u64, cls: u64, name: u64) {
    let mut g = GLOBAL_CLASSES.lock().unwrap_or_else(|e| e.into_inner());
    if cls == 0 {
        g.remove(&text(name));
    } else {
        g.insert(text(name), cls);
    }
}
unsafe extern "C" fn unarch_global_class(_c: u64, _: u64, name: u64) -> u64 {
    GLOBAL_CLASSES.lock().unwrap_or_else(|e| e.into_inner()).get(&text(name)).copied().unwrap_or(0)
}
unsafe extern "C" fn unarch_contains(this: u64, _: u64, key: u64) -> u8 {
    u8::from(value_for(this, &text(key)).is_some())
}
unsafe extern "C" fn unarch_decode_obj(this: u64, _: u64, key: u64) -> u64 {
    decode_key(this, &text(key))
}
unsafe extern "C" fn unarch_decode_obj_unkeyed(this: u64, _: u64) -> u64 {
    let key = with_dec(this, |d| {
        let n = d.unkeyed.last_mut().expect("a frame per object");
        let k = format!("${n}");
        *n += 1;
        k
    });
    match key {
        Some(k) => decode_key(this, &k),
        None => 0,
    }
}
unsafe extern "C" fn unarch_decode_obj_cls(this: u64, _: u64, _classes: u64, key: u64) -> u64 {
    decode_key(this, &text(key))
}
unsafe extern "C" fn unarch_decode_dict_cls(this: u64, _: u64, _k: u64, _v: u64, key: u64) -> u64 {
    decode_key(this, &text(key))
}
unsafe extern "C" fn unarch_decode_top(this: u64, _: u64, key: u64, err: *mut u64) -> u64 {
    if !err.is_null() {
        *err = 0;
    }
    let k = text(key);
    if value_for(this, &k).is_none() {
        write_ns_error(err, bridge::err_cocoa() as u64, ERR_NOT_FOUND, &format!("no value for key ({k})"));
        return 0;
    }
    let obj = decode_key(this, &k);
    if obj == 0 {
        let e = with_dec(this, |d| d.error).unwrap_or(0);
        if !err.is_null() && e != 0 {
            *err = e;
        }
    }
    obj
}
unsafe extern "C" fn unarch_decode_top_cls(this: u64, cmd: u64, _classes: u64, key: u64, err: *mut u64) -> u64 {
    unarch_decode_top(this, cmd, key, err)
}
unsafe extern "C" fn unarch_decode_bool(this: u64, _: u64, key: u64) -> u8 {
    u8::from(int_for(this, &text(key)) != 0)
}
unsafe extern "C" fn unarch_decode_i32(this: u64, _: u64, key: u64) -> i32 {
    int_for(this, &text(key)) as i32
}
unsafe extern "C" fn unarch_decode_i64(this: u64, _: u64, key: u64) -> i64 {
    int_for(this, &text(key))
}
unsafe extern "C" fn unarch_decode_f32(this: u64, _: u64, key: u64) -> f32 {
    real_for(this, &text(key)) as f32
}
unsafe extern "C" fn unarch_decode_f64(this: u64, _: u64, key: u64) -> f64 {
    real_for(this, &text(key))
}
unsafe extern "C" fn unarch_decode_bytes(this: u64, _: u64, key: u64, out_len: *mut usize) -> *const u8 {
    let bytes = match number_for(this, &text(key)) {
        Some(PValue::Data(b)) => b,
        _ => {
            if !out_len.is_null() {
                *out_len = 0;
            }
            return std::ptr::null();
        }
    };
    let d = bridge::data_new(&bytes, false);
    with_dec(this, |dec| dec.keep.push(d as u64));
    if !out_len.is_null() {
        *out_len = bytes.len();
    }
    bridge::data_ptr(d)
}
unsafe extern "C" fn unarch_finish(this: u64, _: u64) {
    let delegate = with_dec(this, |d| d.delegate).unwrap_or(0);
    if delegate != 0 {
        if responds(delegate, "unarchiverWillFinish:") {
            objc::msg_send(delegate, "unarchiverWillFinish:", &[this]);
        }
        if responds(delegate, "unarchiverDidFinish:") {
            objc::msg_send(delegate, "unarchiverDidFinish:", &[this]);
        }
    }
}
unsafe extern "C" fn unarch_dealloc(this: u64, _: u64) {
    let st = DECODERS.lock().unwrap_or_else(|e| e.into_inner()).remove(&this);
    if let Some(st) = st {
        for (_, o) in st.cache {
            release_msg(o);
        }
        for o in st.keep {
            release_msg(o);
        }
        release_msg(st.error);
    }
    objc::call_super_dealloc(this, unarch_dealloc as *const ());
}

/// The `root` object of a keyed archive (+0), or nil with `err` set.
fn unarchive_root(data: u64, err: *mut u64) -> u64 {
    if !err.is_null() {
        unsafe { *err = 0 };
    }
    let un = unsafe { objc::msg_send(class("NSKeyedUnarchiver"), "alloc", &[]) };
    if !new_decoder(un, data) {
        write_ns_error(err, bridge::err_cocoa() as u64, ERR_CORRUPT, "The data couldn't be read because it isn't in the correct format.");
        release_msg(un);
        return 0;
    }
    let obj = match value_for(un, "root") {
        Some(PValue::Uid(u)) => decode_uid(un, u),
        Some(PValue::Int(i)) if is_legacy(un) && i > 0 => decode_legacy(un, i as u64),
        Some(other) => plain_object(&other),
        None => 0,
    };
    if obj == 0 && !err.is_null() {
        let e = with_dec(un, |d| d.error).unwrap_or(0);
        if e != 0 {
            unsafe { *err = autorelease(retain_obj(e)) };
        } else {
            write_ns_error(err, bridge::err_cocoa() as u64, ERR_NOT_FOUND, "The archive has no root object.");
        }
    }
    release_msg(un);
    autorelease(obj)
}
unsafe extern "C" fn unarch_data(_c: u64, _: u64, data: u64) -> u64 {
    unarchive_root(data, std::ptr::null_mut())
}
unsafe extern "C" fn unarch_data_err(_c: u64, _: u64, data: u64, err: *mut u64) -> u64 {
    unarchive_root(data, err)
}
unsafe extern "C" fn unarch_classes(_c: u64, _: u64, _classes: u64, data: u64, err: *mut u64) -> u64 {
    unarchive_root(data, err)
}
unsafe extern "C" fn unarch_dict_classes(_c: u64, _: u64, _k: u64, _v: u64, data: u64, err: *mut u64) -> u64 {
    unarchive_root(data, err)
}
unsafe extern "C" fn unarch_file(_c: u64, _: u64, path: u64) -> u64 {
    let Ok(bytes) = std::fs::read(rewrite_mac_path(&text(path))) else { return 0 };
    let data = bridge::data_new(&bytes, false) as u64;
    let obj = unarchive_root(data, std::ptr::null_mut());
    release_msg(data);
    obj
}
