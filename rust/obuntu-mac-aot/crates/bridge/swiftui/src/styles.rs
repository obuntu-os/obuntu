//! Shape styles (`Color`, gradients, hierarchical styles) as paints.

use crate::core_types::COLOR;
use crate::model::{Paint, Semantic};
use crate::types::type_of;

/// The paint a `ShapeStyle` value of type `meta` at `ptr` stands for.
pub fn read_shape_style(ptr: usize, meta: usize) -> Paint {
    if ptr < 0x1000 {
        return Paint::Foreground;
    }
    match type_of(meta) {
        Some(COLOR) => crate::values::read_color(unsafe { *(ptr as *const u64) }),
        Some("7SwiftUI22HierarchicalShapeStyleV") => match unsafe { *(ptr as *const u32) } {
            0 => Paint::Semantic(Semantic::Primary),
            1 => Paint::Semantic(Semantic::Secondary),
            2 => Paint::Semantic(Semantic::Tertiary),
            _ => Paint::Semantic(Semantic::Quaternary),
        },
        Some("7SwiftUI25PlaceholderTextShapeStyleV") => Paint::Semantic(Semantic::Placeholder),
        Some("7SwiftUI13AnyShapeStyleV") | Some(crate::misc::MATERIAL) => {
            crate::boxes::get::<Paint>(unsafe { *(ptr as *const usize) }).cloned().unwrap_or(Paint::Foreground)
        }
        Some("7SwiftUI14LinearGradientV") => {
            let w = unsafe { *(ptr as *const [f64; 5]) };
            let stops = crate::boxes::get::<Vec<(Paint, f64)>>(w[0].to_bits() as usize).cloned().unwrap_or_default();
            Paint::Linear { stops, start: (w[1], w[2]), end: (w[3], w[4]) }
        }
        _ => Paint::Foreground,
    }
}
