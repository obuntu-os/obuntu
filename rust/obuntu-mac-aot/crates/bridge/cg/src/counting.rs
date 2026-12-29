//! How each of Core Graphics' objects is counted, for `CFRetain`, `CFRelease` and what they are
//! put in. Those with a count of their own use it; the others share a table.

use crate::cg_drawing::{retain_ptr, should_drop_ptr};
use obuntu_abi_darwin::counted::{leave, Counted, Kind};
use std::ffi::c_void;

/// Frees an object when its last use is given up.
extern "C" fn release<T>(p: *mut c_void) {
    if should_drop_ptr(p) {
        leave(p);
        // SAFETY: it was made as a `T`, and nobody has it any more.
        drop(unsafe { Box::from_raw(p.cast::<T>()) });
    }
}
macro_rules! counted {
    ($($t:ty = $id:expr $(, $retain:path, $release:path)?;)*) => { $( impl Counted for $t {
        const KIND: &'static Kind = &counted!(@ $t, $id $(, $retain, $release)?);
    } )* };
    (@ $t:ty, $id:expr) => { Kind { type_id: $id, retain: retain_ptr, release: release::<$t> } };
    (@ $t:ty, $id:expr, $retain:path, $release:path) => { Kind { type_id: $id, retain: $retain, release: $release } };
}
pub const IMAGE: usize = 0x1043;
pub const FONT: usize = 0x1044;
const COLOUR: usize = 0x1042;
const DESCRIPTOR: usize = 0x1041;
pub const CG_FONT: usize = 0x1040;
const SPACE: usize = 42;
pub const CONTEXT: usize = 0x1045;
pub const PATH: usize = 0x1046;
const MODE: usize = 0x1047;
const LINK: usize = 0x1048;
pub const PROVIDER: usize = 0x1049;
const CONSUMER: usize = 0x104a;
const SOURCE: usize = 0x104b;
const DESTINATION: usize = 0x104c;
const EVENT: usize = 0x104d;
const REGION: usize = 0x104e;
pub const FUNCTION: usize = 0x104f;
pub const SHADING: usize = 0x1050;
pub const EVENT_SOURCE: usize = 0x1052;

counted! {
    crate::types::CGImage = IMAGE;
    crate::types::CGColor = COLOUR;
    crate::types::CGColorSpace = SPACE, retain_ptr, crate::cg_color_space_release;
    crate::context::CGContext = CONTEXT, crate::patterns::context_retain, crate::cg_context_release;
    crate::cg_path::CGPath = PATH, crate::cg_path::cg_path_retain, crate::cg_path::cg_path_release;
    crate::DisplayMode = MODE, crate::cg_display_mode_retain, crate::cg_display_mode_release;
    crate::text::CTFont = FONT, retain_ptr, crate::ct_font::ct_font_release;
    crate::ct_font::CTFontDescriptorObj = DESCRIPTOR;
    crate::ct_font::CGFontObj = CG_FONT, crate::ct_font::cg_font_retain, crate::ct_font::cg_font_release;
    crate::ct_font::CGDataProviderObj = PROVIDER, crate::ct_font::cg_data_provider_retain, crate::ct_font::cg_data_provider_release;
    crate::cv_display::CVDisplayLink = LINK, crate::cv_display::CVDisplayLinkRetain, crate::cv_display::CVDisplayLinkRelease;
    crate::cg_drawing::CGDataConsumerObj = CONSUMER, crate::cg_drawing::cg_data_consumer_retain, crate::cg_drawing::cg_data_consumer_release;
    crate::cg_drawing::CGImageDestinationObj = DESTINATION;
    crate::cg_extra::CGImageSource = SOURCE;
    crate::cg_extra::CGEvent = EVENT;
    crate::cg_extra::CGRegion = REGION;
    crate::drawing_more::FunctionRef = FUNCTION;
    crate::drawing_more::Shading = SHADING;
    crate::event_taps::Source = EVENT_SOURCE;
}

#[cfg(test)]
mod tests {
    use crate::types::CGImage;
    use obuntu_abi_darwin::cf::*;
    use obuntu_abi_darwin::cf_extra::{cf_get_type_id, K_CF_TYPE_ARRAY_CALLBACKS};
    use obuntu_abi_darwin::counted::{kind_of, own};
    use obuntu_abi_darwin::sysctl::{cf_release, cf_retain};

    #[test]
    fn a_picture_in_a_list_outlives_its_makers_use() {
        let p = own(CGImage { width: 1, height: 1, rgba: vec![7; 4] });
        assert_eq!(cf_get_type_id(p), super::IMAGE);
        let a = cf_array_create_mutable(std::ptr::null(), 0, (&raw const K_CF_TYPE_ARRAY_CALLBACKS).cast());
        cf_array_append_value(a, p);
        crate::cg_image_release(p);
        assert!(kind_of(p).is_some());
        assert_eq!(unsafe { &*(p as *const CGImage) }.rgba, [7; 4]);
        cf_retain(p);
        cf_release(a);
        assert!(kind_of(p).is_some());
        cf_release(p);
        assert!(kind_of(p).is_none());
    }
    #[test]
    fn a_display_mode_is_kept_by_its_list() {
        let all = crate::cg_display_copy_mode(crate::cg_main_display_id());
        let a = cf_array_create_mutable(std::ptr::null(), 0, (&raw const K_CF_TYPE_ARRAY_CALLBACKS).cast());
        cf_array_append_value(a, all);
        crate::cg_display_mode_release(all);
        assert!(crate::cg_display_mode_width(all) > 0);
        cf_release(a);
        assert!(kind_of(all).is_none());
    }
}
