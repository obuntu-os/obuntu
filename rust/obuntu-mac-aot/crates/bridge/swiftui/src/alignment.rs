//! Alignment guides: `HorizontalAlignment`, `VerticalAlignment` and `Alignment` values.
//!
//! Each alignment is a frozen one-word key. Keys used here: horizontal 1 leading, 2 center,
//! 3 trailing; vertical 1 top, 2 center, 3 bottom, 4 first and 5 last text baseline.

use obuntu_abi_swift::swiftcc::SwiftFrame;

macro_rules! keys {
    ($($name:ident => $($w:expr),+);* $(;)?) => {
        $( extern "C" fn $name(f: &mut SwiftFrame) { let w = [$($w as u64),+]; f.ret2(w[0], *w.get(1).unwrap_or(&0)); } )*
    };
}

keys! {
    h_leading => 1;
    h_center => 2;
    h_trailing => 3;
    v_top => 1;
    v_center => 2;
    v_bottom => 3;
    v_first_baseline => 4;
    v_last_baseline => 5;
    a_center => 2, 2;
    a_leading => 1, 2;
    a_trailing => 3, 2;
    a_top => 2, 1;
    a_bottom => 2, 3;
    a_top_leading => 1, 1;
    a_top_trailing => 3, 1;
    a_bottom_leading => 1, 3;
    a_bottom_trailing => 3, 3;
}

extern "C" fn key_eq(f: &mut SwiftFrame) {
    f.ret1((f.arg(0) == f.arg(1)) as u64);
}

extern "C" fn alignment_eq(f: &mut SwiftFrame) {
    f.ret1((f.arg(0) == f.arg(2) && f.arg(1) == f.arg(3)) as u64);
}

crate::swift_fns! {
    "_$s7SwiftUI19HorizontalAlignmentV7leadingACvgZ" => obuntu_sui_h_leading: h_leading,
    "_$s7SwiftUI19HorizontalAlignmentV6centerACvgZ" => obuntu_sui_h_center: h_center,
    "_$s7SwiftUI19HorizontalAlignmentV8trailingACvgZ" => obuntu_sui_h_trailing: h_trailing,
    "_$s7SwiftUI19HorizontalAlignmentV2eeoiySbAC_ACtFZ" => obuntu_sui_h_eq: key_eq,
    "_$s7SwiftUI17VerticalAlignmentV3topACvgZ" => obuntu_sui_v_top: v_top,
    "_$s7SwiftUI17VerticalAlignmentV6centerACvgZ" => obuntu_sui_v_center: v_center,
    "_$s7SwiftUI17VerticalAlignmentV6bottomACvgZ" => obuntu_sui_v_bottom: v_bottom,
    "_$s7SwiftUI17VerticalAlignmentV17firstTextBaselineACvgZ" => obuntu_sui_v_first_baseline: v_first_baseline,
    "_$s7SwiftUI17VerticalAlignmentV16lastTextBaselineACvgZ" => obuntu_sui_v_last_baseline: v_last_baseline,
    "_$s7SwiftUI17VerticalAlignmentV2eeoiySbAC_ACtFZ" => obuntu_sui_v_eq: key_eq,
    "_$s7SwiftUI9AlignmentV6centerACvgZ" => obuntu_sui_a_center: a_center,
    "_$s7SwiftUI9AlignmentV7leadingACvgZ" => obuntu_sui_a_leading: a_leading,
    "_$s7SwiftUI9AlignmentV8trailingACvgZ" => obuntu_sui_a_trailing: a_trailing,
    "_$s7SwiftUI9AlignmentV3topACvgZ" => obuntu_sui_a_top: a_top,
    "_$s7SwiftUI9AlignmentV6bottomACvgZ" => obuntu_sui_a_bottom: a_bottom,
    "_$s7SwiftUI9AlignmentV10topLeadingACvgZ" => obuntu_sui_a_top_leading: a_top_leading,
    "_$s7SwiftUI9AlignmentV11topTrailingACvgZ" => obuntu_sui_a_top_trailing: a_top_trailing,
    "_$s7SwiftUI9AlignmentV13bottomLeadingACvgZ" => obuntu_sui_a_bottom_leading: a_bottom_leading,
    "_$s7SwiftUI9AlignmentV14bottomTrailingACvgZ" => obuntu_sui_a_bottom_trailing: a_bottom_trailing,
    "_$s7SwiftUI9AlignmentV2eeoiySbAC_ACtFZ" => obuntu_sui_a_eq: alignment_eq,
}
