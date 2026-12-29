//! Initializers of SwiftUI's frozen modifier structs that apps call (rather than inline):
//! they store their arguments in Apple's layout.

use crate::core_types::{field_offsets, BACKGROUND, CONDITIONAL_STORAGE, MODIFIED};
use crate::lifetimes::TaskSpec;
use crate::swift::{Closure, Value};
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

/// `_ConditionalContent(storage:)`: `arg(0)=&storage, arg(1)=TrueContent, arg(2)=FalseContent`.
extern "C" fn conditional_content_init(f: &mut SwiftFrame) {
    let storage_meta = generic(CONDITIONAL_STORAGE, &[f.arg(1) as usize, f.arg(2) as usize]);
    obuntu_abi_swift::metadata::value_take(storage_meta as *const c_void, f.indirect as *mut u8, f.arg(0) as *mut u8);
}

/// `ModifiedContent(content:modifier:)`: `arg(0)=&content, arg(1)=&modifier, arg(2)=Content, arg(3)=Modifier`.
extern "C" fn modified_content_init(f: &mut SwiftFrame) {
    let (c_ty, m_ty) = (f.arg(2) as usize, f.arg(3) as usize);
    let meta = generic(MODIFIED, &[c_ty, m_ty]);
    let offs = field_offsets(meta);
    let d = f.indirect as usize;
    obuntu_abi_swift::metadata::value_take(c_ty as *const c_void, (d + offs[0]) as *mut u8, f.arg(0) as *mut u8);
    obuntu_abi_swift::metadata::value_take(m_ty as *const c_void, (d + offs[1]) as *mut u8, f.arg(1) as *mut u8);
}

/// An `async` closure and a priority (by address), as an init is given them: its own to keep.
fn task_spec(f: &SwiftFrame, priority: usize, action: usize, id: Option<(Value, usize)>) -> u64 {
    let action = Closure::new(f.arg(action) as usize, f.arg(action + 1) as usize);
    crate::swift::release_object(action.ctx);
    let priority = match f.arg(priority) {
        at if at >= 0x1000 => unsafe { *(at as *const u8) },
        _ => 0,
    };
    crate::boxes::new_box(crate::eval::ModSpec::Task(std::rc::Rc::new(TaskSpec { action, priority, id }))) as u64
}
fn ret_object(f: &mut SwiftFrame, o: u64) {
    if f.indirect >= 0x1000 {
        unsafe { *(f.indirect as *mut u64) = o };
    }
    f.ret1(o);
}
/// `_TaskModifier2(name:executorPreference:priority:action:)`: a name for debuggers (`0..2`), an
/// executor of the app's own (`2..4`), priority, action.
extern "C" fn task_modifier_init(f: &mut SwiftFrame) {
    obuntu_abi_swift::heap::swift_bridgeObjectRelease(f.arg(1) as *mut c_void);
    crate::swift::release_object(f.arg(2) as usize);
    let o = task_spec(f, 4, 5, None);
    ret_object(f, o);
}
/// The same with the value to start over for in front, and its type and witnesses at the end.
extern "C" fn task_id_modifier_init(f: &mut SwiftFrame) {
    obuntu_abi_swift::heap::swift_bridgeObjectRelease(f.arg(2) as *mut c_void);
    crate::swift::release_object(f.arg(3) as usize);
    let id = Value::take_from(f.arg(8) as usize, f.arg(0) as usize);
    let o = task_spec(f, 5, 6, Some((id, f.arg(9) as usize)));
    ret_object(f, o);
}
/// `_GeometryActionModifier(value:action:)`: two closures, returned as they are.
extern "C" fn geometry_action_init(f: &mut SwiftFrame) {
    f.ret4(f.arg(0), f.arg(1), f.arg(2), f.arg(3));
}

/// `_TaskValueModifier(value:priority:action:)`: `@frozen` `{ action, priority, value }`.
extern "C" fn task_value_modifier_init(f: &mut SwiftFrame) {
    let val_ty = f.arg(4) as usize;
    let meta = generic("7SwiftUI18_TaskValueModifierV", &[val_ty]);
    let offs = field_offsets(meta);
    let d = f.indirect as usize;
    unsafe {
        *((d + offs[0]) as *mut [u64; 2]) = [f.arg(2), f.arg(3)];
        *((d + offs[1]) as *mut u8) = if f.arg(1) >= 0x1000 { *(f.arg(1) as *const u8) } else { f.arg(1) as u8 };
    }
    obuntu_abi_swift::metadata::value_take(val_ty as *const c_void, (d + offs[2]) as *mut u8, f.arg(0) as *mut u8);
}

crate::swift_fns! {
    "_$s7SwiftUI12_FrameLayoutV5width6height9alignmentAC12CoreGraphics7CGFloatVSg_AjA9AlignmentVtcfC" => obuntu_sui_frame_layout_init: frame_layout_init,
    "_$s7SwiftUI16_FlexFrameLayoutV8minWidth05idealG003maxG00F6Height0hJ00iJ09alignmentAC12CoreGraphics7CGFloatVSg_A5nA9AlignmentVtcfC" => obuntu_sui_flex_frame_init: flex_frame_layout_init,
    "_$s7SwiftUI19_BackgroundModifierV10background9alignmentACyxGx_AA9AlignmentVtcfC" => obuntu_sui_background_init: background_modifier_init,
    "_$s7SwiftUI19_ConditionalContentVA2A4ViewRzAaDR_rlE7storageACyxq_GAC7StorageOyxq__G_tcfC" => obuntu_sui_cond_content_init: conditional_content_init,
    "_$s7SwiftUI15ModifiedContentV7content8modifierACyxq_Gx_q_tcfC" => obuntu_sui_mod_content_init: modified_content_init,
    "_$s7SwiftUI14_TaskModifier2V4name18executorPreference8priority6actionACSS_Sch_pSgScPyyYaYAcntcfC" => obuntu_sui_task_mod2_init: task_modifier_init,
    "_$s7SwiftUI18_TaskValueModifierV5value8priority6actionACyxGx_ScPyyYaYbctcfC" => obuntu_sui_task_val_mod_init: task_value_modifier_init,
    "_$s7SwiftUI19_TaskValueModifier2V2id4name18executorPreference8priority6actionACyxGx_SSSch_pSgScPyyYaYAcntcfC" => obuntu_sui_task_val_mod2_init: task_id_modifier_init,
    "_$s7SwiftUI23_GeometryActionModifierV5value6actionACyxGxAA0C5ProxyVc_yxctcfC" => obuntu_sui_geometry_action_init: geometry_action_init,
}
