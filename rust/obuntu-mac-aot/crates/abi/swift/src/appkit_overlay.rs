//! `libswiftAppKit`/`libswiftFoundation` overlay entry points that wrap Objective-C API
//! with Swift types (`String` instead of `NSString`, `Int` constants).

use crate::stdlib::SwiftString;
use crate::swiftcc::SwiftFrame;
use obuntu_abi_foundation::strings::nsstring_from_str;
use obuntu_abi_objc::dispatch::{objc_release, objc_retain};
use obuntu_abi_objc::runtime::{objc_getClass, objc_msgSend};
use obuntu_abi_objc::selector::intern_sel;
use std::collections::HashMap;
use std::ffi::c_void;

/// `static NSMenuItem.sectionHeader(title: String) -> NSMenuItem` (macOS 14): the
/// overlay calls `+[NSMenuItem sectionHeaderWithTitle:]` and returns it owned.
extern "C" fn body_menu_item_section_header(f: &mut SwiftFrame) {
    let title = SwiftString { count_and_flags: f.arg(0), object: f.arg(1) }.to_utf8_string();
    let cls = if f.self_ >= 0x1000 { f.self_ as *mut c_void } else { objc_getClass(c"NSMenuItem".as_ptr()) as *mut c_void };
    let ns = nsstring_from_str(&title);
    let item = objc_msgSend(cls, intern_sel("sectionHeaderWithTitle:"), ns as usize, 0, 0, 0);
    objc_release(ns);
    f.ret1(objc_retain(item) as u64);
}

#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_menu_item_section_header, body_menu_item_section_header);

/// `Foundation.NSNotFound: Int` (the overlay's getter): `Int.max`, as in ObjC.
extern "C" fn ns_not_found() -> isize {
    isize::MAX
}

pub fn register_appkit_overlay_symbols(syms: &mut HashMap<&'static str, usize>) {
    syms.insert("_$s10Foundation10NSNotFoundSivg", ns_not_found as *const () as usize);
    #[cfg(target_arch = "x86_64")]
    syms.insert(
        "_$sSo10NSMenuItemC6AppKitE13sectionHeader5titleABSS_tFZ",
        crate::swift_entry_addr!(obuntu_aot_menu_item_section_header),
    );
    let _ = body_menu_item_section_header;
}
