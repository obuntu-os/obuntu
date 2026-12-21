//! SwiftUI view initialisers that build the frozen view structs the evaluator in `swiftui.rs`
//! reads: type-erased `AnyView`, the horizontal and vertical stacks, `ModifiedContent` and the
//! background modifier. Each writes the same storage the app's own inlined code would write, so a
//! view built by a call and one built inline evaluate the same way.

use super::abi::{self, rd64, wr64};
use super::{generic, metadata, swiftui};

/// Complete metadata of a SwiftUI generic struct for `args`.
fn instantiate(desc: u64, args: &[u64]) -> u64 {
    if args.iter().any(|a| *a < 0x1000) {
        return 0;
    }
    generic::swift_getGenericMetadata(metadata::STATE_COMPLETE, args.as_ptr() as u64, desc).value
}

/// Offset of field `i` of a struct whose field offset vector starts at `vector` bytes into its
/// metadata (32-bit offsets).
fn field_offset(md: u64, vector: u64, i: u64) -> u64 {
    abi::rd32(md + vector + i * 4) as u64
}

/// Runs a `() -> Content` view-builder closure straight into `dst`.
fn build_content(func: u64, ctx: u64, dst: u64) -> abi::SwiftCall {
    let mut sc = abi::SwiftCall { func, self_: ctx, indirect: dst, ..Default::default() };
    if func >= 0x1000 {
        abi::invoke(&mut sc);
    }
    sc
}

// HStack(alignment: VerticalAlignment, spacing: CGFloat?, content: () -> Content)
// VStack(alignment: HorizontalAlignment, spacing: CGFloat?, content: () -> Content)
// arg0=alignment key, arg1/2=spacing (bits, is_none), arg3/4=content, arg5=Content, arg6=Content:View
// Storage: _VariadicView.Tree { root: _H/VStackLayout { alignment, spacing: CGFloat? }, content }.
fn stack_init<const VERTICAL: bool>(f: &mut abi::Frame) {
    let content_md = f.arg(5);
    let out = f.indirect;
    if out < 0x1000 || content_md < 0x1000 {
        return;
    }
    let desc = if VERTICAL { swiftui::desc_vstack() } else { swiftui::desc_hstack() };
    let md = instantiate(desc, &[content_md, f.arg(6)]);
    let content_off = if md >= 0x1000 { super::gtype::field_offset(md, 1) } else { 24 };
    wr64(out, f.arg(0));
    wr64(out + 8, f.arg(1));
    wr64(out + 16, f.arg(2) & 1);
    let sc = build_content(f.arg(3), f.arg(4), out + content_off);
    f.error = sc.error;
}
extern "C" fn body_hstack_init(f: &mut abi::Frame) {
    stack_init::<false>(f);
}
crate::swift_entry!(obuntu_suiv_hstack_init, body_hstack_init);
extern "C" fn body_vstack_init(f: &mut abi::Frame) {
    stack_init::<true>(f);
}
crate::swift_entry!(obuntu_suiv_vstack_init, body_vstack_init);

// ModifiedContent(content: Content, modifier: Modifier)
// arg0=&content, arg1=&modifier, arg2=Content, arg3=Modifier; both values are taken.
extern "C" fn body_modified_content_init(f: &mut abi::Frame) {
    let (content, modifier, content_md, modifier_md) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3));
    let out = f.indirect;
    if out < 0x1000 {
        return;
    }
    let md = instantiate(swiftui::desc_modified_content(), &[content_md, modifier_md]);
    if md < 0x1000 {
        return;
    }
    metadata::vwt_init_with_take(content_md, out + field_offset(md, 32, 0), content);
    metadata::vwt_init_with_take(modifier_md, out + field_offset(md, 32, 1), modifier);
}
crate::swift_entry!(obuntu_suiv_modified_content_init, body_modified_content_init);

// _BackgroundModifier(background: Background, alignment: Alignment)
// arg0=&background (taken), arg1/2=alignment, arg3=Background, arg4=Background:View
extern "C" fn body_background_modifier_init(f: &mut abi::Frame) {
    let (bg, bg_md) = (f.arg(0), f.arg(3));
    let out = f.indirect;
    if out < 0x1000 {
        return;
    }
    let md = instantiate(swiftui::desc_background_modifier(), &[bg_md, f.arg(4)]);
    if md < 0x1000 {
        return;
    }
    metadata::vwt_init_with_take(bg_md, out + field_offset(md, 32, 0), bg);
    let a = out + field_offset(md, 32, 1);
    wr64(a, f.arg(1));
    wr64(a + 8, f.arg(2));
}
crate::swift_entry!(obuntu_suiv_background_modifier_init, body_background_modifier_init);

pub fn resolve(name: &str) -> Option<u64> {
    Some(match name {
        "_$s7SwiftUI7AnyViewVyACxcAA0D0RzlufC" => crate::entry_addr!(obuntu_sui_anyview_init),
        "_$s7SwiftUI6HStackV9alignment7spacing7contentACyxGAA17VerticalAlignmentV_12CoreGraphics7CGFloatVSgxyXEtcfC" => {
            crate::entry_addr!(obuntu_suiv_hstack_init)
        }
        "_$s7SwiftUI6VStackV9alignment7spacing7contentACyxGAA19HorizontalAlignmentV_12CoreGraphics7CGFloatVSgxyXEtcfC" => {
            crate::entry_addr!(obuntu_suiv_vstack_init)
        }
        "_$s7SwiftUI15ModifiedContentV7content8modifierACyxq_Gx_q_tcfC" => {
            crate::entry_addr!(obuntu_suiv_modified_content_init)
        }
        "_$s7SwiftUI19_BackgroundModifierV10background9alignmentACyxGx_AA9AlignmentVtcfC" => {
            crate::entry_addr!(obuntu_suiv_background_modifier_init)
        }
        _ => return None,
    })
}
