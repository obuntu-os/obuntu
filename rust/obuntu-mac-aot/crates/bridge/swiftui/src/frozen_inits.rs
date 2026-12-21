//! Initializers of SwiftUI's frozen modifier structs that apps call (rather than inline):
//! they store their arguments in Apple's layout.

use crate::core_types::{field_offsets, BACKGROUND};
use crate::types::generic;
use obuntu_abi_swift::swiftcc::SwiftFrame;
use std::ffi::c_void;

fn put_opt_f64(dst: usize, bits: u64, nil: u64) {
    unsafe {
        *(dst as *mut u64) = if nil & 1 == 0 { bits } else { 0 };
        *((dst + 8) as *mut u8) = (nil & 1) as u8;
    }
}

/// `_FrameLayout(width:height:alignment:)`: two `CGFloat?` and an `Alignment`.
extern "C" fn frame_layout_init(f: &mut SwiftFrame) {
    let d = f.indirect as usize;
    put_opt_f64(d, f.arg(0), f.arg(1));
    put_opt_f64(d + 16, f.arg(2), f.arg(3));
    unsafe { *((d + 32) as *mut [u64; 2]) = [f.arg(4), f.arg(5)] };
}

/// `_FlexFrameLayout(minWidth:idealWidth:maxWidth:minHeight:idealHeight:maxHeight:alignment:)`.
extern "C" fn flex_frame_layout_init(f: &mut SwiftFrame) {
    let d = f.indirect as usize;
    for i in 0..6 {
        put_opt_f64(d + i * 16, f.arg(i * 2), f.arg(i * 2 + 1));
    }
    unsafe { *((d + 96) as *mut [u64; 2]) = [f.arg(12), f.arg(13)] };
}

/// `_BackgroundModifier(background:alignment:)`: background (owned, by address),
/// alignment, `Background`.
extern "C" fn background_modifier_init(f: &mut SwiftFrame) {
    let bg_type = f.arg(3) as usize;
    let meta = generic(BACKGROUND, &[bg_type]);
    let offs = field_offsets(meta);
    let d = f.indirect as usize;
    obuntu_abi_swift::metadata::value_take(bg_type as *const c_void, (d + offs[0]) as *mut u8, f.arg(0) as *mut u8);
    unsafe { *((d + offs[1]) as *mut [u64; 2]) = [f.arg(1), f.arg(2)] };
}

crate::swift_fns! {
    "_$s7SwiftUI12_FrameLayoutV5width6height9alignmentAC12CoreGraphics7CGFloatVSg_AjA9AlignmentVtcfC" => obuntu_sui_frame_layout_init: frame_layout_init,
    "_$s7SwiftUI16_FlexFrameLayoutV8minWidth05idealG003maxG00F6Height0hJ00iJ09alignmentAC12CoreGraphics7CGFloatVSg_A5nA9AlignmentVtcfC" => obuntu_sui_flex_frame_init: flex_frame_layout_init,
    "_$s7SwiftUI19_BackgroundModifierV10background9alignmentACyxGx_AA9AlignmentVtcfC" => obuntu_sui_background_init: background_modifier_init,
}
