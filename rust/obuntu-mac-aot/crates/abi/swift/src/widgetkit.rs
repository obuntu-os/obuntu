//! WidgetKit's Control Center. Obuntu's own panel has no slots for an app's controls, so none
//! of them is ever placed: the list of those in use is empty and there is none to reload.

use crate::concurrency::{finish_with, function_pointer};
use crate::metadata::{self, MetadataResponse};
use crate::rt::*;
use crate::swiftcc::SwiftFrame;
use crate::{gtype, tuple_meta};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::OnceLock;

/// `ControlCenter`'s metadata and its one instance.
fn center() -> (u64, u64) {
    static C: OnceLock<(u64, u64)> = OnceLock::new();
    *C.get_or_init(|| {
        let desc = metadata::alloc_nominal_descriptor(0x50, "ControlCenter") as *const c_void;
        let md = metadata::swift_allocateGenericClassMetadata(desc, std::ptr::null(), std::ptr::null());
        metadata::register_mangled_type("9WidgetKit13ControlCenterC", md as *const c_void);
        (md as u64, alloc_object(md as u64, 32))
    })
}
/// `ControlInfo`: a control in use, of which only the kind can be asked.
fn info() -> u64 {
    static T: OnceLock<u64> = OnceLock::new();
    *T.get_or_init(|| {
        let d = gtype::plain_descriptor(gtype::module_descriptor("WidgetKit"), "ControlInfo", false);
        let md = tuple_meta::host_struct_metadata(d as *const c_void, &[], &[known_type("SS") as usize]);
        metadata::register_mangled_type("9WidgetKit11ControlInfoV", md);
        md as u64
    })
}
extern "C" fn center_accessor(_request: usize) -> MetadataResponse {
    MetadataResponse { value: center().0 as *const c_void, state: 0 }
}
extern "C" fn info_accessor(_request: usize) -> MetadataResponse {
    MetadataResponse { value: info() as *const c_void, state: 0 }
}
extern "C" fn body_shared(f: &mut SwiftFrame) {
    f.ret1(retain(center().1));
}
crate::swift_entry!(obuntu_aot_widget_control_center, body_shared);
// currentControls() async throws -> [ControlInfo]
extern "C" fn body_current(f: &mut SwiftFrame) {
    finish_with(f.async_ctx, &[crate::stdlib::empty_array_storage_ptr() as u64]);
}
crate::swift_async_entry!(obuntu_aot_widget_current_controls, body_current);
// reloadAllControls(), reloadControls(ofKind:): every control in use, which is none
extern "C" fn body_reload(_: &mut SwiftFrame) {}
crate::swift_entry!(obuntu_aot_widget_reload_controls, body_reload);
// ControlInfo.kind: self = &info
extern "C" fn body_kind(f: &mut SwiftFrame) {
    f.ret2(rd64(f.self_), retain_string(rd64(f.self_ + 8)));
}
crate::swift_entry!(obuntu_aot_widget_control_kind, body_kind);
fn retain_string(object: u64) -> u64 {
    crate::heap::swift_bridgeObjectRetain(object as *mut _);
    object
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let current = crate::swift_entry_addr!(obuntu_aot_widget_current_controls);
    let reload = crate::swift_entry_addr!(obuntu_aot_widget_reload_controls);
    syms.extend([
        ("_$s9WidgetKit13ControlCenterCMa", center_accessor as *const () as usize),
        ("_$s9WidgetKit13ControlCenterC6sharedACvgZ", crate::swift_entry_addr!(obuntu_aot_widget_control_center)),
        ("_$s9WidgetKit13ControlCenterC15currentControlsSayAA0C4InfoVGyYaKFTj", current),
        ("_$s9WidgetKit13ControlCenterC15currentControlsSayAA0C4InfoVGyYaKFTjTu", function_pointer(current)),
        ("_$s9WidgetKit13ControlCenterC17reloadAllControlsyyFTj", reload),
        ("_$s9WidgetKit13ControlCenterC14reloadControls6ofKindySS_tFTj", reload),
        ("_$s9WidgetKit11ControlInfoVMa", info_accessor as *const () as usize),
        ("_$s9WidgetKit11ControlInfoV4kindSSvg", crate::swift_entry_addr!(obuntu_aot_widget_control_kind)),
    ]);
}
