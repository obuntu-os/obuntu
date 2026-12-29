//! `CodingUserInfoKey`: what apps file things under in a coder's `userInfo`. One string.

use crate::metadata::{self, MetadataResponse};
use crate::rt::*;
use crate::swiftcc::SwiftFrame;
use std::ffi::c_void;
use std::sync::OnceLock;

fn key_type() -> u64 {
    static T: OnceLock<u64> = OnceLock::new();
    *T.get_or_init(|| {
        let d = crate::gtype::plain_descriptor(crate::gtype::module_descriptor("Swift"), "CodingUserInfoKey", false);
        let md = metadata::alloc_type_metadata_with_vwt(crate::value_witness::string_vwt(), metadata::KIND_STRUCT, d as *const c_void, 0, 0);
        metadata::register_mangled_type("s17CodingUserInfoKeyV", md);
        md as u64
    })
}
extern "C" fn accessor(_request: usize) -> MetadataResponse {
    MetadataResponse { value: key_type() as *const c_void, state: 0 }
}
// init?(rawValue:): arg0-1 = the string (+1). Every string is a key.
extern "C" fn body_init(f: &mut SwiftFrame) {
    wr64(f.indirect, f.arg(0));
    wr64(f.indirect + 8, f.arg(1));
}
crate::swift_entry!(obuntu_codable_user_key_init, body_init);
// rawValue: self = &key
extern "C" fn body_raw(f: &mut SwiftFrame) {
    crate::heap::swift_bridgeObjectRetain(rd64(f.self_ + 8) as *mut c_void);
    f.ret2(rd64(f.self_), rd64(f.self_ + 8));
}
crate::swift_entry!(obuntu_codable_user_key_raw, body_raw);

pub fn register_symbols(syms: &mut std::collections::HashMap<&'static str, usize>) {
    syms.extend([
        ("_$ss17CodingUserInfoKeyVN", key_type() as usize),
        ("_$ss17CodingUserInfoKeyVMn", descriptor_of(key_type()) as usize),
        ("_$ss17CodingUserInfoKeyVMa", accessor as *const () as usize),
        ("_$ss17CodingUserInfoKeyV8rawValueABSgSS_tcfC", crate::swift_entry_addr!(obuntu_codable_user_key_init)),
        ("_$ss17CodingUserInfoKeyV8rawValueSSvg", crate::swift_entry_addr!(obuntu_codable_user_key_raw)),
    ]);
}
