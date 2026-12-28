//! `libswiftAppKit`/`libswiftFoundation` overlay entry points that wrap Objective-C API
//! with Swift types (`String` instead of `NSString`, `Int` constants, `NSEvent.SpecialKey`,
//! `NSView.Invalidating`, `NSViewController.ViewLoading`, `NSView.LayoutRegion`,
//! `CGRect.fill`/`frame`, `_AppKitNumericRawRepresentable`).

use crate::conformance;
use crate::gtype;
use crate::metadata::{
    alloc_nominal_descriptor, alloc_protocol_with_requirements, intern_mangled_type,
    MetadataResponse, KIND_ENUM, KIND_STRUCT,
};
use crate::rt::*;
use crate::stdlib::SwiftString;
use crate::stdlib_collections::slot;
use crate::swiftcc::SwiftFrame;
use obuntu_abi_foundation::strings::nsstring_from_str;
use obuntu_abi_objc::dispatch::{objc_release, objc_retain};
use obuntu_abi_objc::runtime::{objc_getClass, objc_msgSend};
use obuntu_abi_objc::selector::intern_sel;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::OnceLock;

/// `static NSMenuItem.sectionHeader(title: String) -> NSMenuItem` (macOS 14): the
/// overlay calls `+[NSMenuItem sectionHeaderWithTitle:]` and returns it owned.
extern "C" fn body_menu_item_section_header(f: &mut SwiftFrame) {
    let title = SwiftString { count_and_flags: f.arg(0), object: f.arg(1) }.to_utf8_string();
    let cls = if f.self_ >= 0x1000 {
        crate::metadata::swift_getObjCClassFromMetadata(f.self_ as *const c_void) as *mut c_void
    } else {
        objc_getClass(c"NSMenuItem".as_ptr()) as *mut c_void
    };
    let ns = nsstring_from_str(&title);
    let item = objc_msgSend(cls, intern_sel("sectionHeaderWithTitle:"), ns as usize, 0, 0, 0);
    objc_release(ns);
    f.ret1(objc_retain(item) as u64);
}
crate::swift_entry!(obuntu_aot_menu_item_section_header, body_menu_item_section_header);

/// `Foundation.NSNotFound: Int` (the overlay's getter): `Int.max`, as in ObjC.
extern "C" fn ns_not_found() -> isize {
    isize::MAX
}

// --- NSEvent.SpecialKey & AppKit Swift value types ---

struct AppKitSwiftTypes {
    special_key_desc: u64,
    special_key_meta: u64,
    special_key_sq_mc: u64,
    special_key_sh_mc: u64,
    invalidating_desc: u64,
    inv_display_desc: u64,
    inv_display_meta: u64,
    inv_display_wp: u64,
    view_loading_desc: u64,
    layout_region_desc: u64,
    layout_region_meta: u64,
    adapt_axis_desc: u64,
    adapt_axis_meta: u64,
    layout_priority_num_mc: u64,
}

static APPKIT_TYPES: OnceLock<AppKitSwiftTypes> = OnceLock::new();

extern "C" fn body_special_key_eq(f: &mut SwiftFrame) {
    f.ret1(u64::from(rd64(f.arg(0)) == rd64(f.arg(1))));
}
crate::swift_entry!(obuntu_aot_special_key_eq, body_special_key_eq);

extern "C" fn body_special_key_hash_value(f: &mut SwiftFrame) {
    let mut h = crate::hasher::SwiftHasher::new(0);
    h.u64(rd64(f.self_));
    f.ret1(h.finish());
}
crate::swift_entry!(obuntu_aot_special_key_hash_value, body_special_key_hash_value);

extern "C" fn body_special_key_hash_into(f: &mut SwiftFrame) {
    let hp = f.arg(0) as *mut crate::hasher::SwiftHasher;
    if !hp.is_null() {
        unsafe { (*hp).u64(rd64(f.self_)) };
    }
}
crate::swift_entry!(obuntu_aot_special_key_hash_into, body_special_key_hash_into);

extern "C" fn body_special_key_raw_hash(f: &mut SwiftFrame) {
    let mut h = crate::hasher::SwiftHasher::new(f.arg(0));
    h.u64(rd64(f.self_));
    f.ret1(h.finish());
}
crate::swift_entry!(obuntu_aot_special_key_raw_hash, body_special_key_raw_hash);

fn build_invalidating(desc: *const c_void, key: &[usize]) -> *const c_void {
    let val_ty = key.first().copied().filter(|&t| t >= 0x1000).unwrap_or(known_type("Si") as usize);
    crate::tuple_meta::host_struct_metadata(desc, key, &[val_ty])
}

fn build_view_loading(desc: *const c_void, key: &[usize]) -> *const c_void {
    let val_ty = key.first().copied().filter(|&t| t >= 0x1000).unwrap_or(known_type("Si") as usize);
    let opt_ty = optional_of(val_ty as u64) as usize;
    crate::tuple_meta::host_struct_metadata(desc, key, &[opt_ty])
}

fn appkit_types() -> &'static AppKitSwiftTypes {
    APPKIT_TYPES.get_or_init(|| {
        let module = gtype::module_descriptor("AppKit");

        let special_key_desc = alloc_nominal_descriptor(0x0000_0051, "SpecialKey") as u64;
        let (special_key_meta, _) = intern_mangled_type(
            "So7NSEventC6AppKitE10SpecialKeyV",
            KIND_STRUCT,
            8,
            8,
            special_key_desc as *const c_void,
        );
        let special_key_meta = special_key_meta as u64;

        let special_key_sq_mc = conformance::define(special_key_desc, known_protocol("SQ"), None, |_| {
            vec![(slot("_$sSQ2eeoiySbx_xtFZTq"), crate::swift_entry_addr!(obuntu_aot_special_key_eq) as u64)]
        });
        let special_key_sh_mc = conformance::define(special_key_desc, known_protocol("SH"), None, |ty| {
            vec![
                (slot("_$sSHSQTb"), conforms(ty, known_protocol("SQ"))),
                (slot("_$sSH9hashValueSivgTq"), crate::swift_entry_addr!(obuntu_aot_special_key_hash_value) as u64),
                (slot("_$sSH4hash4intoys6HasherVz_tFTq"), crate::swift_entry_addr!(obuntu_aot_special_key_hash_into) as u64),
                (slot("_$sSH13_rawHashValue4seedS2i_tFTq"), crate::swift_entry_addr!(obuntu_aot_special_key_raw_hash) as u64),
            ]
        });

        let nsview_ext = gtype::extension_descriptor(module, "So6NSViewC");
        let invalidations_desc = gtype::plain_descriptor(nsview_ext, "Invalidations", true);
        let inv_display_desc = gtype::plain_descriptor(invalidations_desc, "Display", false);
        let (inv_display_meta, _) = intern_mangled_type(
            "So6NSViewC6AppKitE13InvalidationsO7DisplayV",
            KIND_STRUCT,
            0,
            1,
            inv_display_desc as *const c_void,
        );
        let inv_display_meta = inv_display_meta as u64;
        let (proto_inv, _) = alloc_protocol_with_requirements("NSViewInvalidating", &[], &[]);
        let _inv_mc = conformance::define(inv_display_desc, proto_inv as u64, None, |_| Vec::new());
        let inv_display_wp = conforms(inv_display_meta, proto_inv as u64);

        let invalidating_desc = gtype::struct_descriptor(
            nsview_ext,
            "Invalidating",
            2,
            &[(0, known_protocol("SQ")), (1, proto_inv as u64)],
            1,
            build_invalidating,
        );

        let nsvc_ext = gtype::extension_descriptor(module, "So16NSViewControllerC");
        let view_loading_desc = gtype::struct_descriptor(nsvc_ext, "ViewLoading", 1, &[], 1, build_view_loading);

        let layout_region_desc = alloc_nominal_descriptor(0x0000_0051, "LayoutRegion") as u64;
        let (layout_region_meta, _) = intern_mangled_type(
            "So6NSViewC6AppKitE12LayoutRegionV",
            KIND_STRUCT,
            8,
            8,
            layout_region_desc as *const c_void,
        );
        let layout_region_meta = layout_region_meta as u64;

        let adapt_axis_desc = alloc_nominal_descriptor(0x0000_0052, "AdaptivityAxis") as u64;
        let (adapt_axis_meta, _) = intern_mangled_type(
            "So6NSViewC6AppKitE12LayoutRegionV14AdaptivityAxisO",
            KIND_ENUM,
            1,
            1,
            adapt_axis_desc as *const c_void,
        );
        let adapt_axis_meta = adapt_axis_meta as u64;

        let lp_desc = alloc_nominal_descriptor(0x0000_0051, "NSLayoutPriority") as u64;
        let (proto_num, _) = alloc_protocol_with_requirements("_AppKitNumericRawRepresentable", &[], &[]);
        let layout_priority_num_mc = conformance::define(lp_desc, proto_num as u64, None, |_| Vec::new());

        AppKitSwiftTypes {
            special_key_desc,
            special_key_meta,
            special_key_sq_mc,
            special_key_sh_mc,
            invalidating_desc,
            inv_display_desc,
            inv_display_meta,
            inv_display_wp,
            view_loading_desc,
            layout_region_desc,
            layout_region_meta,
            adapt_axis_desc,
            adapt_axis_meta,
            layout_priority_num_mc,
        }
    })
}

extern "C" fn ma_special_key(_req: usize) -> MetadataResponse {
    MetadataResponse { value: appkit_types().special_key_meta as *const c_void, state: 0 }
}
// `NSView.Invalidating<Value: Equatable, InvalidationType: NSViewInvalidating>` has 4
// generic arguments (2 type params + 2 witness tables), so Swift passes a pointer to the
// 4-word argument buffer in `args`.
extern "C" fn ma_invalidating(req: usize, args: *const *const c_void) -> MetadataResponse {
    if (args as usize) < 0x1000 {
        return MetadataResponse { value: std::ptr::null(), state: 0 };
    }
    crate::metadata::swift_getGenericMetadata(req, args, appkit_types().invalidating_desc as *const c_void)
}
extern "C" fn ma_inv_display(_req: usize) -> MetadataResponse {
    MetadataResponse { value: appkit_types().inv_display_meta as *const c_void, state: 0 }
}
extern "C" fn ma_view_loading(_req: usize, val: *const c_void) -> MetadataResponse {
    gtype::access(appkit_types().view_loading_desc, [val as usize, 0, 0])
}
extern "C" fn ma_layout_region(_req: usize) -> MetadataResponse {
    MetadataResponse { value: appkit_types().layout_region_meta as *const c_void, state: 0 }
}
extern "C" fn ma_adapt_axis(_req: usize) -> MetadataResponse {
    MetadataResponse { value: appkit_types().adapt_axis_meta as *const c_void, state: 0 }
}

// --- NSEvent.SpecialKey methods & constants ---

extern "C" fn body_sk_init_raw(f: &mut SwiftFrame) {
    wr64(f.indirect, f.arg(0));
}
crate::swift_entry!(obuntu_aot_sk_init_raw, body_sk_init_raw);

extern "C" fn body_sk_raw_value(f: &mut SwiftFrame) {
    f.ret1(rd64(f.self_));
}
crate::swift_entry!(obuntu_aot_sk_raw_value, body_sk_raw_value);

extern "C" fn body_sk_unicode_scalar(f: &mut SwiftFrame) {
    f.ret1(rd64(f.self_) as u32 as u64);
}
crate::swift_entry!(obuntu_aot_sk_unicode_scalar, body_sk_unicode_scalar);

macro_rules! special_keys {
    ($($entry:ident, $body:ident, $sym:literal => $val:expr;)*) => {
        $(
            extern "C" fn $body(f: &mut SwiftFrame) {
                wr64(f.indirect, $val);
            }
            crate::swift_entry!($entry, $body);
        )*
        fn register_special_keys(syms: &mut HashMap<&'static str, usize>) {
            $(syms.insert(concat!("_$sSo7NSEventC6AppKitE10SpecialKeyV", $sym, "AEvgZ"), crate::swift_entry_addr!($entry));)*
        }
    };
}

special_keys! {
    obuntu_aot_sk_enter, b_sk_enter, "5enter" => 0x0003;
    obuntu_aot_sk_backspace, b_sk_backspace, "9backspace" => 0x0008;
    obuntu_aot_sk_tab, b_sk_tab, "3tab" => 0x0009;
    obuntu_aot_sk_newline, b_sk_newline, "7newline" => 0x000a;
    obuntu_aot_sk_form_feed, b_sk_form_feed, "8formFeed" => 0x000c;
    obuntu_aot_sk_cr, b_sk_cr, "14carriageReturn" => 0x000d;
    obuntu_aot_sk_back_tab, b_sk_back_tab, "7backTab" => 0x0019;
    obuntu_aot_sk_delete, b_sk_delete, "6delete" => 0x007f;
    obuntu_aot_sk_up, b_sk_up, "7upArrow" => 0xf700;
    obuntu_aot_sk_down, b_sk_down, "9downArrow" => 0xf701;
    obuntu_aot_sk_left, b_sk_left, "9leftArrow" => 0xf702;
    obuntu_aot_sk_right, b_sk_right, "10rightArrow" => 0xf703;
    obuntu_aot_sk_f1, b_sk_f1, "2f1" => 0xf704;
    obuntu_aot_sk_f2, b_sk_f2, "2f2" => 0xf705;
    obuntu_aot_sk_f3, b_sk_f3, "2f3" => 0xf706;
    obuntu_aot_sk_f4, b_sk_f4, "2f4" => 0xf707;
    obuntu_aot_sk_f5, b_sk_f5, "2f5" => 0xf708;
    obuntu_aot_sk_f6, b_sk_f6, "2f6" => 0xf709;
    obuntu_aot_sk_f7, b_sk_f7, "2f7" => 0xf70a;
    obuntu_aot_sk_f8, b_sk_f8, "2f8" => 0xf70b;
    obuntu_aot_sk_f9, b_sk_f9, "2f9" => 0xf70c;
    obuntu_aot_sk_f10, b_sk_f10, "3f10" => 0xf70d;
    obuntu_aot_sk_f11, b_sk_f11, "3f11" => 0xf70e;
    obuntu_aot_sk_f12, b_sk_f12, "3f12" => 0xf70f;
    obuntu_aot_sk_f13, b_sk_f13, "3f13" => 0xf710;
    obuntu_aot_sk_f14, b_sk_f14, "3f14" => 0xf711;
    obuntu_aot_sk_f15, b_sk_f15, "3f15" => 0xf712;
    obuntu_aot_sk_f16, b_sk_f16, "3f16" => 0xf713;
    obuntu_aot_sk_f17, b_sk_f17, "3f17" => 0xf714;
    obuntu_aot_sk_f18, b_sk_f18, "3f18" => 0xf715;
    obuntu_aot_sk_f19, b_sk_f19, "3f19" => 0xf716;
    obuntu_aot_sk_f20, b_sk_f20, "3f20" => 0xf717;
    obuntu_aot_sk_f21, b_sk_f21, "3f21" => 0xf718;
    obuntu_aot_sk_f22, b_sk_f22, "3f22" => 0xf719;
    obuntu_aot_sk_f23, b_sk_f23, "3f23" => 0xf71a;
    obuntu_aot_sk_f24, b_sk_f24, "3f24" => 0xf71b;
    obuntu_aot_sk_f25, b_sk_f25, "3f25" => 0xf71c;
    obuntu_aot_sk_f26, b_sk_f26, "3f26" => 0xf71d;
    obuntu_aot_sk_f27, b_sk_f27, "3f27" => 0xf71e;
    obuntu_aot_sk_f28, b_sk_f28, "3f28" => 0xf71f;
    obuntu_aot_sk_f29, b_sk_f29, "3f29" => 0xf720;
    obuntu_aot_sk_f30, b_sk_f30, "3f30" => 0xf721;
    obuntu_aot_sk_f31, b_sk_f31, "3f31" => 0xf722;
    obuntu_aot_sk_f32, b_sk_f32, "3f32" => 0xf723;
    obuntu_aot_sk_f33, b_sk_f33, "3f33" => 0xf724;
    obuntu_aot_sk_f34, b_sk_f34, "3f34" => 0xf725;
    obuntu_aot_sk_f35, b_sk_f35, "3f35" => 0xf726;
    obuntu_aot_sk_del_fwd, b_sk_del_fwd, "13deleteForward" => 0xf728;
    obuntu_aot_sk_home, b_sk_home, "4home" => 0xf729;
    obuntu_aot_sk_end, b_sk_end, "3end" => 0xf72b;
    obuntu_aot_sk_page_up, b_sk_page_up, "6pageUp" => 0xf72c;
    obuntu_aot_sk_page_down, b_sk_page_down, "8pageDown" => 0xf72d;
    obuntu_aot_sk_clear_line, b_sk_clear_line, "9clearLine" => 0xf739;
    obuntu_aot_sk_clear_disp, b_sk_clear_disp, "12clearDisplay" => 0xf73a;
    obuntu_aot_sk_help, b_sk_help, "4help" => 0xf746;
}

// --- NSView.Invalidating / NSViewController.ViewLoading / LayoutRegion / CGRect ---

extern "C" fn body_inv_display_init(_f: &mut SwiftFrame) {}
crate::swift_entry!(obuntu_aot_inv_display_init, body_inv_display_init);

// NSView.Invalidating.init(wrappedValue: Value, _: Invalidation)
// f.indirect = &out Invalidating, arg0 = &val (taken), arg1 = &inv, arg2 = Value.Type
extern "C" fn body_invalidating_init(f: &mut SwiftFrame) {
    let val_ty = f.arg(2);
    if f.indirect >= 0x1000 && f.arg(0) >= 0x1000 && val_ty >= 0x1000 {
        init_take(val_ty, f.indirect, f.arg(0));
    }
}
crate::swift_entry!(obuntu_aot_invalidating_init, body_invalidating_init);

// NSView.Invalidating.subscript(_enclosingInstance:wrapped:storage:) getter
// arg0 = instance, arg1 = wrappedKP, arg2 = storageKP
extern "C" fn body_invalidating_get(f: &mut SwiftFrame) {
    let instance = f.arg(0);
    let wrapped_kp = f.arg(1);
    let storage_kp = f.arg(2);
    if f.indirect >= 0x1000 && storage_kp >= 0x1000 {
        let storage_ty = crate::keypath::value_type(storage_kp);
        let val_ty = if wrapped_kp >= 0x1000 {
            crate::keypath::value_type(wrapped_kp)
        } else {
            generic_arg(storage_ty, 0)
        };
        if val_ty >= 0x1000 {
            let mut root_holder = instance;
            let tmp = alloc(size_of(storage_ty).max(size_of(val_ty)).max(8), align_mask_of(storage_ty).max(7));
            crate::keypath::get(tmp, &mut root_holder as *mut u64 as u64, storage_kp);
            init_take(val_ty, f.indirect, tmp);
            dealloc(tmp);
        }
    }
}
crate::swift_entry!(obuntu_aot_invalidating_get, body_invalidating_get);

// NSView.Invalidating.subscript(_enclosingInstance:wrapped:storage:) setter
// arg0 = &newValue, arg1 = instance, arg2 = wrappedKP, arg3 = storageKP
extern "C" fn body_invalidating_set(f: &mut SwiftFrame) {
    let new_val = f.arg(0);
    let instance = f.arg(1);
    let storage_kp = f.arg(3);
    if new_val >= 0x1000 && storage_kp >= 0x1000 {
        let mut root_holder = instance;
        crate::keypath::set(&mut root_holder as *mut u64 as u64, storage_kp, new_val);
        if instance >= 0x1000 {
            objc_msgSend(instance as *mut c_void, intern_sel("setNeedsDisplay:"), 1, 0, 0, 0);
        }
    }
}
crate::swift_entry!(obuntu_aot_invalidating_set, body_invalidating_set);

// NSViewController.ViewLoading.init() -> nil Optional<Value>
extern "C" fn body_view_loading_init(f: &mut SwiftFrame) {
    let val_ty = f.arg(0);
    if f.indirect >= 0x1000 && val_ty >= 0x1000 {
        store_nil(val_ty, f.indirect, true);
    }
}
crate::swift_entry!(obuntu_aot_view_loading_init, body_view_loading_init);

// NSViewController.ViewLoading.subscript(_enclosingInstance:wrapped:storage:) getter
// arg0 = instance, arg1 = wrappedKP, arg2 = storageKP
extern "C" fn body_view_loading_get(f: &mut SwiftFrame) {
    let instance = f.arg(0);
    let wrapped_kp = f.arg(1);
    let storage_kp = f.arg(2);
    if instance >= 0x1000 {
        // Ensure view is loaded (`[vc loadViewIfNeeded]`)
        objc_msgSend(instance as *mut c_void, intern_sel("loadViewIfNeeded"), 0, 0, 0, 0);
    }
    if f.indirect >= 0x1000 && storage_kp >= 0x1000 {
        let storage_ty = crate::keypath::value_type(storage_kp);
        let val_ty = if wrapped_kp >= 0x1000 {
            crate::keypath::value_type(wrapped_kp)
        } else {
            generic_arg(storage_ty, 0)
        };
        if val_ty >= 0x1000 {
            let mut root_holder = instance;
            let opt_ty = optional_of(val_ty);
            let tmp = alloc(size_of(opt_ty).max(size_of(storage_ty)).max(8), align_mask_of(opt_ty).max(7));
            crate::keypath::get(tmp, &mut root_holder as *mut u64 as u64, storage_kp);
            if !is_nil(val_ty, tmp) {
                init_take(val_ty, f.indirect, tmp);
            }
            dealloc(tmp);
        }
    }
}
crate::swift_entry!(obuntu_aot_view_loading_get, body_view_loading_get);

// NSViewController.ViewLoading.subscript(_enclosingInstance:wrapped:storage:) setter
// arg0 = &newValue, arg1 = instance, arg2 = wrappedKP, arg3 = storageKP
extern "C" fn body_view_loading_set(f: &mut SwiftFrame) {
    let new_val = f.arg(0);
    let instance = f.arg(1);
    let wrapped_kp = f.arg(2);
    let storage_kp = f.arg(3);
    if new_val >= 0x1000 && storage_kp >= 0x1000 {
        let storage_ty = crate::keypath::value_type(storage_kp);
        let val_ty = if wrapped_kp >= 0x1000 {
            crate::keypath::value_type(wrapped_kp)
        } else {
            generic_arg(storage_ty, 0)
        };
        if val_ty >= 0x1000 {
            let opt_ty = optional_of(val_ty);
            let tmp = alloc(size_of(opt_ty).max(size_of(storage_ty)).max(8), align_mask_of(opt_ty).max(7));
            init_copy(val_ty, tmp, new_val);
            store_nil(val_ty, tmp, false);
            let mut root_holder = instance;
            crate::keypath::set(&mut root_holder as *mut u64 as u64, storage_kp, tmp);
            dealloc(tmp);
        }
    }
}
crate::swift_entry!(obuntu_aot_view_loading_set, body_view_loading_set);

// NSView.LayoutRegion.margins(cornerAdaptation:) -> LayoutRegion
extern "C" fn body_layout_region_margins(f: &mut SwiftFrame) {
    if f.indirect >= 0x1000 {
        wr64(f.indirect, 0);
    }
}
crate::swift_entry!(obuntu_aot_layout_region_margins, body_layout_region_margins);

// NSView.edgeInsets(for: LayoutRegion) -> NSEdgeInsets (4 f64s, indirect return)
extern "C" fn body_view_edge_insets(f: &mut SwiftFrame) {
    if f.indirect >= 0x1000 {
        wr64(f.indirect, 0);
        wr64(f.indirect + 8, 0);
        wr64(f.indirect + 16, 0);
        wr64(f.indirect + 24, 0);
    }
}
crate::swift_entry!(obuntu_aot_view_edge_insets, body_view_edge_insets);

#[repr(C)]
#[derive(Clone, Copy)]
struct CgRectAbi {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

// CGRect.fill(using:) -> draws into current NSGraphicsContext via NSBezierPath.fillRect:
extern "C" fn body_cgrect_fill(f: &mut SwiftFrame) {
    let bp_cls = objc_getClass(c"NSBezierPath".as_ptr()) as *mut c_void;
    if bp_cls.is_null() {
        return;
    }
    let imp = obuntu_abi_objc::runtime::class_getMethodImplementation(
        obuntu_abi_objc::runtime::object_getClass(bp_cls),
        intern_sel("fillRect:"),
    );
    if !imp.is_null() {
        let sel = intern_sel("fillRect:");
        // Swift passes `self: CGRect` in xmm0..xmm3 (4 f64s) on x86_64/arm64, or in f.self_ pointer.
        let (x, y, w, h) = if f.self_ >= 0x1000 {
            (
                f64::from_bits(rd64(f.self_)),
                f64::from_bits(rd64(f.self_ + 8)),
                f64::from_bits(rd64(f.self_ + 16)),
                f64::from_bits(rd64(f.self_ + 24)),
            )
        } else {
            (f.f64_arg(0), f.f64_arg(1), f.f64_arg(2), f.f64_arg(3))
        };
        let rect_fn: extern "C-unwind" fn(*mut c_void, *const std::ffi::c_char, CgRectAbi) =
            unsafe { std::mem::transmute(imp) };
        rect_fn(bp_cls, sel, CgRectAbi { x, y, w, h });
    }
}
crate::swift_entry!(obuntu_aot_cgrect_fill, body_cgrect_fill);

// CGRect.frame(withWidth:using:) -> strokes into current NSGraphicsContext via NSBezierPath.strokeRect:
extern "C" fn body_cgrect_frame(f: &mut SwiftFrame) {
    let bp_cls = objc_getClass(c"NSBezierPath".as_ptr()) as *mut c_void;
    if bp_cls.is_null() {
        return;
    }
    let imp = obuntu_abi_objc::runtime::class_getMethodImplementation(
        obuntu_abi_objc::runtime::object_getClass(bp_cls),
        intern_sel("strokeRect:"),
    );
    if !imp.is_null() {
        let sel = intern_sel("strokeRect:");
        let (x, y, w, h) = if f.self_ >= 0x1000 {
            (
                f64::from_bits(rd64(f.self_)),
                f64::from_bits(rd64(f.self_ + 8)),
                f64::from_bits(rd64(f.self_ + 16)),
                f64::from_bits(rd64(f.self_ + 24)),
            )
        } else {
            (f.f64_arg(1), f.f64_arg(2), f.f64_arg(3), f.f64_arg(4))
        };
        let rect_fn: extern "C-unwind" fn(*mut c_void, *const std::ffi::c_char, CgRectAbi) =
            unsafe { std::mem::transmute(imp) };
        rect_fn(bp_cls, sel, CgRectAbi { x, y, w, h });
    }
}
crate::swift_entry!(obuntu_aot_cgrect_frame, body_cgrect_frame);

// _AppKitNumericRawRepresentable.+ (e.g. NSLayoutPriority + Float)
// arg0 = &lhs (f32), arg1 = &rhs (f32), f.indirect = &out (f32)
extern "C" fn body_numeric_raw_add(f: &mut SwiftFrame) {
    if f.indirect >= 0x1000 && f.arg(0) >= 0x1000 && f.arg(1) >= 0x1000 {
        let a = f32::from_bits(rd32(f.arg(0)));
        let b = f32::from_bits(rd32(f.arg(1)));
        wr32(f.indirect, (a + b).to_bits());
    }
}
crate::swift_entry!(obuntu_aot_numeric_raw_add, body_numeric_raw_add);

// NSEvent.specialKey -> NSEvent.SpecialKey? (8-byte struct + 1-byte optional tag in rdx)
extern "C" fn body_nsevent_special_key(f: &mut SwiftFrame) {
    let ev = f.self_ as *mut c_void;
    if !ev.is_null() {
        let chars = objc_msgSend(ev, intern_sel("charactersIgnoringModifiers"), 0, 0, 0, 0);
        if let Some(s) = obuntu_abi_foundation::strings::nsstring_to_string(chars) {
            if let Some(ch) = s.chars().next() {
                let cp = ch as u32;
                if (0xF700..=0xF8FF).contains(&cp)
                    || matches!(cp, 0x0003 | 0x0008 | 0x0009 | 0x000A | 0x000D | 0x0019 | 0x007F)
                {
                    f.ret2(cp as u64, 0);
                    return;
                }
            }
        }
    }
    f.ret2(0, 1);
}
crate::swift_entry!(obuntu_aot_nsevent_special_key, body_nsevent_special_key);

extern "C" fn body_nssound_beep(_f: &mut SwiftFrame) {
    let cls = objc_getClass(c"NSSound".as_ptr()) as *mut c_void;
    if !cls.is_null() {
        objc_msgSend(cls, intern_sel("beep"), 0, 0, 0, 0);
    }
}
crate::swift_entry!(obuntu_aot_nssound_beep, body_nssound_beep);

extern "C" fn body_nsimage_literal(f: &mut SwiftFrame) {
    let name = SwiftString { count_and_flags: f.arg(0), object: f.arg(1) }.to_utf8_string();
    let cls = objc_getClass(c"NSImage".as_ptr()) as *mut c_void;
    let ns = nsstring_from_str(&name);
    let img = objc_msgSend(cls, intern_sel("imageNamed:"), ns as usize, 0, 0, 0);
    objc_release(ns);
    f.ret1(objc_retain(img) as u64);
}
crate::swift_entry!(obuntu_aot_nsimage_literal, body_nsimage_literal);

// NSStoryboard.instantiateInitialController(creator:) -> Controller?
extern "C" fn body_storyboard_init_ctrl(f: &mut SwiftFrame) {
    let sb = f.self_ as *mut c_void;
    let ctrl = if !sb.is_null() {
        objc_msgSend(sb, intern_sel("instantiateInitialController"), 0, 0, 0, 0) as u64
    } else {
        0
    };
    f.ret1(retain(ctrl));
}
crate::swift_entry!(obuntu_aot_storyboard_init_ctrl, body_storyboard_init_ctrl);

pub fn register_appkit_overlay_symbols(syms: &mut HashMap<&'static str, usize>) {
    let t = appkit_types();
    syms.insert("_$s10Foundation10NSNotFoundSivg", ns_not_found as *const () as usize);
    syms.insert(
        "_$sSo10NSMenuItemC6AppKitE13sectionHeader5titleABSS_tFZ",
        crate::swift_entry_addr!(obuntu_aot_menu_item_section_header),
    );
    syms.insert(
        "_$sSo7NSEventC6AppKitE10specialKeyAbCE07SpecialE0VSgvg",
        crate::swift_entry_addr!(obuntu_aot_nsevent_special_key),
    );
    syms.insert(
        "_$sSo7NSSoundC6AppKitE4beepyyFZ",
        crate::swift_entry_addr!(obuntu_aot_nssound_beep),
    );
    syms.insert(
        "_$sSo7NSImageC6AppKitE24imageLiteralResourceNameABSS_tcfC",
        crate::swift_entry_addr!(obuntu_aot_nsimage_literal),
    );

    // NSEvent.SpecialKey
    syms.insert("_$sSo7NSEventC6AppKitE10SpecialKeyVMa", ma_special_key as *const () as usize);
    syms.insert("_$sSo7NSEventC6AppKitE10SpecialKeyVMn", t.special_key_desc as usize);
    syms.insert("_$sSo7NSEventC6AppKitE10SpecialKeyVN", t.special_key_meta as usize);
    syms.insert("_$sSo7NSEventC6AppKitE10SpecialKeyVSQACMc", t.special_key_sq_mc as usize);
    syms.insert("_$sSo7NSEventC6AppKitE10SpecialKeyVSHACMc", t.special_key_sh_mc as usize);
    syms.insert("_$sSo7NSEventC6AppKitE10SpecialKeyV8rawValueAESi_tcfC", crate::swift_entry_addr!(obuntu_aot_sk_init_raw));
    syms.insert("_$sSo7NSEventC6AppKitE10SpecialKeyV8rawValueSivg", crate::swift_entry_addr!(obuntu_aot_sk_raw_value));
    syms.insert("_$sSo7NSEventC6AppKitE10SpecialKeyV13unicodeScalars7UnicodeO0G0Vvg", crate::swift_entry_addr!(obuntu_aot_sk_unicode_scalar));
    register_special_keys(syms);

    // NSView.Invalidating & Invalidations.Display
    syms.insert("_$sSo6NSViewC6AppKitE12InvalidatingVMa", ma_invalidating as *const () as usize);
    syms.insert("_$sSo6NSViewC6AppKitE12InvalidatingVMn", t.invalidating_desc as usize);
    syms.insert("_$sSo6NSViewC6AppKitE12InvalidatingV12wrappedValue_AEy_xq_Gx_q_tcfC", crate::swift_entry_addr!(obuntu_aot_invalidating_init));
    syms.insert("_$sSo6NSViewC6AppKitE12InvalidatingV18_enclosingInstance7wrapped7storagexqd___s24ReferenceWritableKeyPathCyqd__xGAJyqd__AEy_xq_GGtcABRbd__luigZ", crate::swift_entry_addr!(obuntu_aot_invalidating_get));
    syms.insert("_$sSo6NSViewC6AppKitE12InvalidatingV18_enclosingInstance7wrapped7storagexqd___s24ReferenceWritableKeyPathCyqd__xGAJyqd__AEy_xq_GGtcABRbd__luisZ", crate::swift_entry_addr!(obuntu_aot_invalidating_set));
    syms.insert("_$sSo6NSViewC6AppKitE13InvalidationsO7DisplayVMa", ma_inv_display as *const () as usize);
    syms.insert("_$sSo6NSViewC6AppKitE13InvalidationsO7DisplayVMn", t.inv_display_desc as usize);
    syms.insert("_$sSo6NSViewC6AppKitE13InvalidationsO7DisplayVN", t.inv_display_meta as usize);
    syms.insert("_$sSo6NSViewC6AppKitE13InvalidationsO7DisplayVAGycfC", crate::swift_entry_addr!(obuntu_aot_inv_display_init));
    syms.insert("_$sSo6NSViewC6AppKitE13InvalidationsO7DisplayVAC0A12InvalidatingACWP", t.inv_display_wp as usize);

    // NSViewController.ViewLoading
    syms.insert("_$sSo16NSViewControllerC6AppKitE11ViewLoadingVMa", ma_view_loading as *const () as usize);
    syms.insert("_$sSo16NSViewControllerC6AppKitE11ViewLoadingVMn", t.view_loading_desc as usize);
    syms.insert("_$sSo16NSViewControllerC6AppKitE11ViewLoadingVAEy_xGycfC", crate::swift_entry_addr!(obuntu_aot_view_loading_init));
    syms.insert("_$sSo16NSViewControllerC6AppKitE11ViewLoadingV18_enclosingInstance7wrapped7storagexqd___s24ReferenceWritableKeyPathCyqd__xGAJyqd__AEy_xGGtcABRbd__luigZ", crate::swift_entry_addr!(obuntu_aot_view_loading_get));
    syms.insert("_$sSo16NSViewControllerC6AppKitE11ViewLoadingV18_enclosingInstance7wrapped7storagexqd___s24ReferenceWritableKeyPathCyqd__xGAJyqd__AEy_xGGtcABRbd__luisZ", crate::swift_entry_addr!(obuntu_aot_view_loading_set));

    // NSView.LayoutRegion & edgeInsets
    syms.insert("_$sSo6NSViewC6AppKitE12LayoutRegionVMa", ma_layout_region as *const () as usize);
    syms.insert("_$sSo6NSViewC6AppKitE12LayoutRegionVMn", t.layout_region_desc as usize);
    syms.insert("_$sSo6NSViewC6AppKitE12LayoutRegionV14AdaptivityAxisOMa", ma_adapt_axis as *const () as usize);
    syms.insert("_$sSo6NSViewC6AppKitE12LayoutRegionV14AdaptivityAxisOMn", t.adapt_axis_desc as usize);
    syms.insert("_$sSo6NSViewC6AppKitE12LayoutRegionV7margins16cornerAdaptationA2E14AdaptivityAxisOSg_tFZ", crate::swift_entry_addr!(obuntu_aot_layout_region_margins));
    syms.insert("_$sSo6NSViewC6AppKitE10edgeInsets3forSo06NSEdgeE0VAbCE12LayoutRegionV_tF", crate::swift_entry_addr!(obuntu_aot_view_edge_insets));

    // CGRect drawing helpers, NSLayoutPriority arithmetic, NSStoryboard
    syms.insert("_$sSo6CGRectV6AppKitE4fill5usingySo22NSCompositingOperationV_tF", crate::swift_entry_addr!(obuntu_aot_cgrect_fill));
    syms.insert("_$sSo6CGRectV6AppKitE5frame9withWidth5usingy12CoreGraphics7CGFloatV_So22NSCompositingOperationVtF", crate::swift_entry_addr!(obuntu_aot_cgrect_frame));
    syms.insert("_$s6AppKit01_abB23NumericRawRepresentablePAAE1poiyxx_0D5ValueQztFZ", crate::swift_entry_addr!(obuntu_aot_numeric_raw_add));
    syms.insert("_$sSo16NSLayoutPrioritya6AppKit01_cdD23NumericRawRepresentableACMc", t.layout_priority_num_mc as usize);
    syms.insert("_$sSo12NSStoryboardC6AppKitE28instantiateInitialController7creatorxSgAFSo7NSCoderCcSg_tSo06NSViewF0CRbzlF", crate::swift_entry_addr!(obuntu_aot_storyboard_init_ctrl));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nsevent_special_key_constants_and_unicode_scalar() {
        let mut syms = HashMap::new();
        register_appkit_overlay_symbols(&mut syms);
        let mut key = 0u64;
        call(syms["_$sSo7NSEventC6AppKitE10SpecialKeyV7upArrowAEvgZ"] as u64, 0, &raw mut key as u64, &[]);
        assert_eq!(key, 0xf700);
        let scalar = call(
            syms["_$sSo7NSEventC6AppKitE10SpecialKeyV13unicodeScalars7UnicodeO0G0Vvg"] as u64,
            &raw const key as u64,
            0,
            &[],
        )
        .ints[0];
        assert_eq!(scalar, 0xf700);
    }

    #[test]
    fn cgrect_fill_and_frame_pass_struct_by_value() {
        use std::sync::Mutex;
        static CAPTURED: OnceLock<Mutex<Vec<(usize, f64, f64, f64, f64)>>> = OnceLock::new();
        extern "C-unwind" fn mock_fill(_cls: *mut c_void, _sel: *const std::ffi::c_char, r: CgRectAbi) {
            CAPTURED.get_or_init(|| Mutex::new(Vec::new())).lock().unwrap().push((1, r.x, r.y, r.w, r.h));
        }
        extern "C-unwind" fn mock_stroke(_cls: *mut c_void, _sel: *const std::ffi::c_char, r: CgRectAbi) {
            CAPTURED.get_or_init(|| Mutex::new(Vec::new())).lock().unwrap().push((2, r.x, r.y, r.w, r.h));
        }
        let ns_obj = objc_getClass(c"NSObject".as_ptr());
        let bp_cls = if objc_getClass(c"NSBezierPath".as_ptr()).is_null() {
            let cls = obuntu_abi_objc::runtime::objc_allocateClassPair(ns_obj, c"NSBezierPath".as_ptr(), 0);
            obuntu_abi_objc::runtime::objc_registerClassPair(cls);
            cls as *mut c_void
        } else {
            objc_getClass(c"NSBezierPath".as_ptr()) as *mut c_void
        };
        let meta = obuntu_abi_objc::runtime::object_getClass(bp_cls) as *mut obuntu_abi_objc::runtime::ObjcClass;
        let prev_fill = obuntu_abi_objc::runtime::class_replaceMethod(meta, intern_sel("fillRect:"), mock_fill as *const c_void, c"v@:{CGRect={CGPoint=dd}{CGSize=dd}}".as_ptr());
        let prev_stroke = obuntu_abi_objc::runtime::class_replaceMethod(meta, intern_sel("strokeRect:"), mock_stroke as *const c_void, c"v@:{CGRect={CGPoint=dd}{CGSize=dd}}".as_ptr());
        CAPTURED.get_or_init(|| Mutex::new(Vec::new())).lock().unwrap().clear();

        let rect = CgRectAbi { x: 10.5, y: 20.25, w: 300.0, h: 150.75 };
        let mut syms = HashMap::new();
        register_appkit_overlay_symbols(&mut syms);
        call(syms["_$sSo6CGRectV6AppKitE4fill5usingySo22NSCompositingOperationV_tF"] as u64, &raw const rect as u64, 0, &[2]);
        call(syms["_$sSo6CGRectV6AppKitE5frame9withWidth5usingy12CoreGraphics7CGFloatV_So22NSCompositingOperationVtF"] as u64, &raw const rect as u64, 0, &[2]);

        // Restore any previous implementations
        if !prev_fill.is_null() {
            obuntu_abi_objc::runtime::class_replaceMethod(meta, intern_sel("fillRect:"), prev_fill, c"v@:{CGRect={CGPoint=dd}{CGSize=dd}}".as_ptr());
        }
        if !prev_stroke.is_null() {
            obuntu_abi_objc::runtime::class_replaceMethod(meta, intern_sel("strokeRect:"), prev_stroke, c"v@:{CGRect={CGPoint=dd}{CGSize=dd}}".as_ptr());
        }

        let got = CAPTURED.get().unwrap().lock().unwrap().clone();
        assert_eq!(got, vec![(1, 10.5, 20.25, 300.0, 150.75), (2, 10.5, 20.25, 300.0, 150.75)]);
    }
}
