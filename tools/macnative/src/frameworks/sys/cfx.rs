//! Small CoreFoundation conveniences for the system-framework modules. Constructors return +1
//! objects; the container builders consume the references they are given.

use crate::frameworks::corefoundation::cf::{self, bridge, CFTypeRef};

pub fn s(x: &str) -> CFTypeRef {
    cf::string::from_str(x)
}
pub fn text(p: CFTypeRef) -> Option<String> {
    cf::string::to_string(p)
}
pub fn int(v: i64) -> CFTypeRef {
    bridge::num_i64(v)
}
pub fn flt(v: f64) -> CFTypeRef {
    bridge::num_f64(v)
}
pub fn boolean(v: bool) -> CFTypeRef {
    bridge::num_bool(v)
}
pub fn data(b: &[u8]) -> CFTypeRef {
    bridge::data_new(b, false)
}
pub fn release(p: CFTypeRef) {
    cf::release(p);
}
pub fn retain(p: CFTypeRef) -> CFTypeRef {
    cf::retain(p)
}
/// Array of `items` (their references are consumed).
pub fn arr(items: Vec<CFTypeRef>) -> CFTypeRef {
    let a = bridge::arr_new(&items, false);
    for i in items {
        cf::release(i);
    }
    a
}
/// Immutable dictionary from key/value pairs (their references are consumed).
pub fn dict(pairs: Vec<(CFTypeRef, CFTypeRef)>) -> CFTypeRef {
    let keys: Vec<CFTypeRef> = pairs.iter().map(|p| p.0).collect();
    let vals: Vec<CFTypeRef> = pairs.iter().map(|p| p.1).collect();
    let d = bridge::dict_from(&keys, &vals, false);
    for (k, v) in pairs {
        cf::release(k);
        cf::release(v);
    }
    d
}
/// Dictionary value for a string key (borrowed).
pub fn dict_get_str(d: CFTypeRef, key: &str) -> CFTypeRef {
    let k = s(key);
    let v = bridge::dict_get(d, k);
    cf::release(k);
    v
}
