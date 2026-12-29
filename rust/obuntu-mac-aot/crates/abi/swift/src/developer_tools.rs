//! `DeveloperToolsSupport`: the `ImageResource` and `ColorResource` values Xcode generates
//! for asset catalog entries, and AppKit's `NSImage(resource:)` / `NSColor(resource:)`.
//!
//! Both resources are `struct { name: String; bundle: Bundle }`.

use crate::metadata::{
    alloc_nominal_descriptor, lookup_known_mangled_type, metadata_vwt, register_mangled_type, MetadataResponse,
};
use crate::stdlib::{stdlib_types, SwiftString};
use crate::swiftcc::SwiftFrame;
use obuntu_abi_foundation::strings::nsstring_from_str;
use obuntu_abi_objc::runtime::{objc_getClass, objc_msgSend};
use obuntu_abi_objc::selector::intern_sel;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::OnceLock;

struct ResourceTypes {
    image: usize,
    color: usize,
}

fn resource_types() -> &'static ResourceTypes {
    static T: OnceLock<ResourceTypes> = OnceLock::new();
    T.get_or_init(|| {
        let fields = [
            lookup_known_mangled_type("SS").expect("String metadata") as usize,
            stdlib_types().t_any_object_meta as usize,
        ];
        let make = |mangled: &str, name: &'static str| {
            let desc = alloc_nominal_descriptor(0x51, name) as *const c_void;
            let meta = crate::tuple_meta::host_struct_metadata(desc, &[], &fields);
            register_mangled_type(mangled, meta);
            meta as usize
        };
        ResourceTypes {
            image: make("21DeveloperToolsSupport13ImageResourceV", "ImageResource"),
            color: make("21DeveloperToolsSupport13ColorResourceV", "ColorResource"),
        }
    })
}

extern "C" fn ma_image_resource(_request: usize) -> MetadataResponse {
    MetadataResponse { value: resource_types().image as *const c_void, state: 0 }
}

extern "C" fn ma_color_resource(_request: usize) -> MetadataResponse {
    MetadataResponse { value: resource_types().color as *const c_void, state: 0 }
}

/// A resource's `(name, bundle)` read from its 24-byte value.
pub fn read_resource(ptr: u64) -> Option<(String, *mut c_void)> {
    if ptr < 0x1000 {
        return None;
    }
    let words = unsafe { *(ptr as *const [u64; 3]) };
    let name = SwiftString { count_and_flags: words[0], object: words[1] }.to_utf8_string();
    Some((name, words[2] as *mut c_void))
}

/// `ImageResource.init(name:bundle:)` / `ColorResource.init(name:bundle:)`: the owned name
/// and bundle are stored into the indirect result.
extern "C" fn body_resource_init(f: &mut SwiftFrame) {
    if f.indirect >= 0x1000 {
        unsafe { *(f.indirect as *mut [u64; 3]) = [f.arg(0), f.arg(1), f.arg(2)] };
    }
}

/// `NSImage(resource:)`: the bundle's image for the name, else a named system image.
extern "C" fn body_nsimage_resource(f: &mut SwiftFrame) {
    let Some((name, bundle)) = read_resource(f.arg(0)) else {
        f.ret1(0);
        return;
    };
    let ns_name = nsstring_from_str(&name);
    let mut img = std::ptr::null_mut();
    if !bundle.is_null() {
        img = objc_msgSend(bundle, intern_sel("imageForResource:"), ns_name as usize, 0, 0, 0);
    }
    if img.is_null() {
        let cls = objc_getClass(c"NSImage".as_ptr()) as *mut c_void;
        img = objc_msgSend(cls, intern_sel("imageNamed:"), ns_name as usize, 0, 0, 0);
    }
    if !img.is_null() {
        obuntu_abi_objc::runtime::objc_retain(img);
    }
    f.ret1(img as u64);
}

/// `NSColor(resource:)`: `+[NSColor colorNamed:bundle:]`.
extern "C" fn body_nscolor_resource(f: &mut SwiftFrame) {
    let Some((name, bundle)) = read_resource(f.arg(0)) else {
        f.ret1(0);
        return;
    };
    let ns_name = nsstring_from_str(&name);
    let cls = objc_getClass(c"NSColor".as_ptr()) as *mut c_void;
    let col = objc_msgSend(cls, intern_sel("colorNamed:bundle:"), ns_name as usize, bundle as usize, 0, 0);
    if !col.is_null() {
        obuntu_abi_objc::runtime::objc_retain(col);
    }
    f.ret1(col as u64);
}

#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dts_resource_init, body_resource_init);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dts_nsimage_resource, body_nsimage_resource);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dts_nscolor_resource, body_nscolor_resource);

pub fn register_developer_tools_symbols(syms: &mut HashMap<&'static str, usize>) {
    let t = resource_types();
    let image_desc = crate::metadata::swift_getTypeContextDescriptor(t.image as *const c_void) as usize;
    let color_desc = crate::metadata::swift_getTypeContextDescriptor(t.color as *const c_void) as usize;
    syms.insert("_$s21DeveloperToolsSupport13ImageResourceVMa", ma_image_resource as *const () as usize);
    syms.insert("_$s21DeveloperToolsSupport13ImageResourceVMn", image_desc);
    syms.insert("_$s21DeveloperToolsSupport13ImageResourceVN", t.image);
    syms.insert("_$s21DeveloperToolsSupport13ImageResourceVWV", metadata_vwt(t.image as *const c_void) as usize);
    syms.insert("_$s21DeveloperToolsSupport13ColorResourceVMa", ma_color_resource as *const () as usize);
    syms.insert("_$s21DeveloperToolsSupport13ColorResourceVMn", color_desc);
    syms.insert("_$s21DeveloperToolsSupport13ColorResourceVN", t.color);
    syms.insert("_$s21DeveloperToolsSupport13ColorResourceVWV", metadata_vwt(t.color as *const c_void) as usize);
    #[cfg(target_arch = "x86_64")]
    {
        let init = crate::swift_entry_addr!(obuntu_aot_dts_resource_init);
        syms.insert("_$s21DeveloperToolsSupport13ImageResourceV4name6bundleACSS_So8NSBundleCtcfC", init);
        syms.insert("_$s21DeveloperToolsSupport13ColorResourceV4name6bundleACSS_So8NSBundleCtcfC", init);
        syms.insert(
            "_$sSo7NSImageC6AppKitE8resourceAB21DeveloperToolsSupport13ImageResourceV_tcfC",
            crate::swift_entry_addr!(obuntu_aot_dts_nsimage_resource),
        );
        syms.insert(
            "_$sSo7NSColorC6AppKitE8resourceAB21DeveloperToolsSupport13ColorResourceV_tcfC",
            crate::swift_entry_addr!(obuntu_aot_dts_nscolor_resource),
        );
    }
}
