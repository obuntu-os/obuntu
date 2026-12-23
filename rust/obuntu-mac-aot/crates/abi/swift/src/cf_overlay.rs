//! Apple `CoreFoundation` Swift overlay (`libswiftCoreFoundation`):
//! `_CFObject` protocol descriptor, `Hashable` base requirement, `==`, `hash(into:)`,
//! `hashValue`, and `_cVarArgEncoding` backed by `obuntu_abi_darwin::cf_extra::{cf_equal, cf_hash}`.

use crate::metadata::{alloc_protocol_descriptor, ProtocolDescriptor};
use crate::hasher::{hasher_mix_u64, SwiftHasher};
use crate::stdlib::{
    stdlib_types, swift_allocate_uninitialized_array,
};
use crate::swiftcc::SwiftFrame;
use obuntu_abi_darwin::cf_extra::{cf_equal, cf_hash};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::OnceLock;

struct CFOverlayDescriptors {
    proto_cfobject: *const ProtocolDescriptor,
    base_hashable_req: usize,
}

unsafe impl Sync for CFOverlayDescriptors {}
unsafe impl Send for CFOverlayDescriptors {}

static CF_DESCS: OnceLock<CFOverlayDescriptors> = OnceLock::new();

fn cf_descriptors() -> &'static CFOverlayDescriptors {
    CF_DESCS.get_or_init(|| {
        let proto = alloc_protocol_descriptor("_CFObject", 1);
        let req = Box::into_raw(Box::new([proto as usize, stdlib_types().p_hashable as usize])) as usize;
        CFOverlayDescriptors {
            proto_cfobject: proto,
            base_hashable_req: req,
        }
    })
}

pub fn proto_cfobject() -> *const ProtocolDescriptor {
    cf_descriptors().proto_cfobject
}

// --- Direct Rust-callable helpers ---

pub extern "C" fn swift_cfobject_hash_value(obj: *const c_void) -> isize {
    if obj.is_null() {
        0
    } else {
        cf_hash(obj) as isize
    }
}

pub extern "C" fn swift_cfobject_hash_into(hasher: *mut SwiftHasher, obj: *const c_void) {
    let h = if obj.is_null() { 0 } else { cf_hash(obj) as u64 };
    hasher_mix_u64(hasher, h);
}

pub extern "C" fn swift_cfobject_equal(lhs: *const c_void, rhs: *const c_void) -> bool {
    if lhs == rhs {
        return true;
    }
    if lhs.is_null() || rhs.is_null() {
        return false;
    }
    cf_equal(lhs, rhs)
}

// --- Darwin x86_64 `swiftcc` Bodies ---

extern "C" fn body_cfobject_eq(f: &mut SwiftFrame) {
    let lhs = f.arg(0) as *const c_void;
    let rhs = f.arg(1) as *const c_void;
    f.ret1(swift_cfobject_equal(lhs, rhs) as u64);
}

extern "C" fn body_cfobject_hash_into(f: &mut SwiftFrame) {
    let hasher = f.arg(0) as *mut SwiftHasher;
    let obj = f.self_ as *const c_void;
    swift_cfobject_hash_into(hasher, obj);
}

extern "C" fn body_cfobject_hash_val(f: &mut SwiftFrame) {
    let obj = f.self_ as *const c_void;
    f.ret1(swift_cfobject_hash_value(obj) as u64);
}

extern "C" fn body_cfobject_cvararg(f: &mut SwiftFrame) {
    let st = stdlib_types();
    let res = swift_allocate_uninitialized_array(1, st.t_int.meta);
    if !res.elem_ptr.is_null() {
        unsafe {
            *(res.elem_ptr as *mut usize) = f.self_ as usize;
        }
    }
    f.ret1(res.array_storage as u64);
}

#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_cfobject_eq, body_cfobject_eq);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_cfobject_hash_into, body_cfobject_hash_into);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_cfobject_hash_val, body_cfobject_hash_val);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_cfobject_cvararg, body_cfobject_cvararg);

pub fn register_cf_overlay_symbols(syms: &mut HashMap<&'static str, usize>) {
    let d = cf_descriptors();
    syms.insert("_$s14CoreFoundation9_CFObjectMp", d.proto_cfobject as usize);
    syms.insert("_$s14CoreFoundation9_CFObjectPSHTb", d.base_hashable_req);

    #[cfg(target_arch = "x86_64")]
    let entries: &[(&'static str, usize)] = &[
        ("_$s14CoreFoundation9_CFObjectPAAE2eeoiySbx_xtFZ", crate::swift_entry_addr!(obuntu_aot_cfobject_eq)),
        ("_$s14CoreFoundation9_CFObjectPAAE4hash4intoys6HasherVz_tF", crate::swift_entry_addr!(obuntu_aot_cfobject_hash_into)),
        ("_$s14CoreFoundation9_CFObjectPAAE9hashValueSivg", crate::swift_entry_addr!(obuntu_aot_cfobject_hash_val)),
        ("_$s14CoreFoundation9_CFObjectPAAE16_cVarArgEncodingSaySiGvg", crate::swift_entry_addr!(obuntu_aot_cfobject_cvararg)),
    ];

    #[cfg(not(target_arch = "x86_64"))]
    let entries: &[(&'static str, usize)] = &[
        ("_$s14CoreFoundation9_CFObjectPAAE2eeoiySbx_xtFZ", swift_cfobject_equal as *const () as usize),
        ("_$s14CoreFoundation9_CFObjectPAAE4hash4intoys6HasherVz_tF", swift_cfobject_hash_into as *const () as usize),
        ("_$s14CoreFoundation9_CFObjectPAAE9hashValueSivg", swift_cfobject_hash_value as *const () as usize),
    ];

    for &(k, v) in entries {
        syms.insert(k, v);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_protocol_of_ours_has_its_own_name() {
        assert_eq!(crate::metadata::protocol_name(super::proto_cfobject() as usize), "_CFObject");
    }
}
