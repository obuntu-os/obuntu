//! `Range<Bound>` and `ClosedRange<Bound>`: a lower and an upper bound, one after the other.

use crate::gtype;
use crate::metadata::{self, MetadataResponse};
use crate::rt::known_protocol;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::OnceLock;

fn build(desc: *const c_void, key: &[usize]) -> *const c_void {
    crate::tuple_meta::host_struct_metadata(desc, key, &[key[0], key[0]])
}

/// The descriptors of `Range` and `ClosedRange`.
pub fn descriptors() -> [u64; 2] {
    static D: OnceLock<[u64; 2]> = OnceLock::new();
    *D.get_or_init(|| {
        crate::stdlib::stdlib_types();
        let swift = gtype::module_descriptor("Swift");
        [("Sn", "Range"), ("SN", "ClosedRange")].map(|(key, name)| {
            let d = gtype::struct_descriptor(swift, name, 1, &[(0, known_protocol("SL"))], 2, build);
            metadata::register_host_generic_name(key, d as *const c_void);
            d
        })
    })
}

/// `Range<bound>`.
pub fn range_of(bound: u64) -> u64 {
    gtype::instantiate(descriptors()[0], &[bound])
}

extern "C" fn range_accessor(_request: usize, bound: usize, comparable: usize) -> MetadataResponse {
    gtype::access(descriptors()[0], [bound, comparable, 0])
}
extern "C" fn closed_range_accessor(_request: usize, bound: usize, comparable: usize) -> MetadataResponse {
    gtype::access(descriptors()[1], [bound, comparable, 0])
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let [range, closed_range] = descriptors();
    syms.extend([
        ("_$sSnMn", range as usize),
        ("_$sSnMa", range_accessor as *const () as usize),
        ("_$sSNMn", closed_range as usize),
        ("_$sSNMa", closed_range_accessor as *const () as usize),
    ]);
}
