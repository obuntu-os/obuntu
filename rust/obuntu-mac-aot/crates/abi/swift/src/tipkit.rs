//! Apple `TipKit.framework` Swift 5/6 overlay (`Tips`, `Tip`, `Tips.ConfigurationOption`,
//! `Tips.Event`, `Tips.Parameter`, `Tips.Rule`, `Tips.Action`, `Tips.Status`,
//! `Tips.InvalidationReason`, `TipNSView`, `TipNSPopover`, `MiniTipViewStyle`).
//!
//! Because `TipKit` is compiled with Swift library evolution (resilience), value-type
//! initializers and static getters write into `f.indirect` (`rax` on x86_64, `x8` on arm64)
//! and throwing entrypoints (`Tips.configure`, `Tips.resetDatastore`) explicitly clear
//! `f.error` (`r12 = 0`).

use crate::heap::swift_allocObject;
use crate::metadata::{
    alloc_nominal_descriptor, alloc_protocol_with_requirements, intern_mangled_type,
    MetadataResponse, NominalTypeDescriptor, KIND_CLASS, KIND_ENUM, KIND_STRUCT,
    REQ_BASE_PROTOCOL, REQ_GETTER, REQ_INSTANCE,
};
use crate::stdlib::{empty_array_storage_ptr, SwiftString};
use crate::swiftcc::SwiftFrame;
use obuntu_abi_objc::runtime::{objc_alloc_init, objc_getClass};
use std::collections::HashMap;
use std::ffi::{c_void, CString};
use std::sync::OnceLock;

#[inline]
fn valid_ptr(addr: u64) -> bool {
    let a = addr as usize;
    a >= 0x1000 && a < 0x0000_8000_0000_0000 && (a & 7) == 0
}

#[repr(C)]
struct TipKitBoxObject {
    isa: *const c_void,
    refcounts: usize,
    payload: [usize; 6],
}

#[derive(Clone, Copy)]
struct TipKitTypeRec {
    meta: *const c_void,
    desc: *const NominalTypeDescriptor,
}

unsafe impl Sync for TipKitTypeRec {}
unsafe impl Send for TipKitTypeRec {}

struct TipKitTypes {
    t_display_freq: TipKitTypeRec,
    t_config_opt: TipKitTypeRec,
    t_max_display: TipKitTypeRec,
    t_ignores_freq: TipKitTypeRec,
    t_inval_reason: TipKitTypeRec,
    t_status: TipKitTypeRec,
    t_rule: TipKitTypeRec,
    t_action: TipKitTypeRec,
    t_event: TipKitTypeRec,
    t_empty_donation: TipKitTypeRec,
    t_parameter: TipKitTypeRec,
    t_mini_style: TipKitTypeRec,
    t_tip_nsview: TipKitTypeRec,
    t_tip_nspopover: TipKitTypeRec,
    p_tip: usize,
    tb_identifiable: usize,
    mc_mini_style: usize,
    wp_max_display: usize,
    wp_ignores_freq: usize,
    opaque_opts_expr: usize,
    opaque_opts_first: usize,
    opaque_opts_next: usize,
    tq_descs: [usize; 7],
}

unsafe impl Sync for TipKitTypes {}
unsafe impl Send for TipKitTypes {}

static TIPKIT_TYPES: OnceLock<TipKitTypes> = OnceLock::new();

fn make_tip_value(mangled: &str, name: &'static str, kind: usize, size: usize, align: usize) -> TipKitTypeRec {
    let flags = match kind {
        KIND_ENUM => 0x0000_0052,
        KIND_CLASS => 0x0000_0050,
        _ => 0x0000_0051,
    };
    let desc = alloc_nominal_descriptor(flags, name);
    let (meta, _) = intern_mangled_type(mangled, kind, size, align, desc as *const c_void);
    TipKitTypeRec { meta, desc }
}

fn make_tip_class(mangled: &str, name: &'static str) -> TipKitTypeRec {
    let desc = alloc_nominal_descriptor(0x0000_0050, name);
    let words = 1 + (0x80 / std::mem::size_of::<usize>());
    let mut buf = vec![0usize; words].into_boxed_slice();
    buf[0] = crate::metadata::make_class_existential_vwt(8) as usize;
    let raw = Box::into_raw(buf) as *mut usize;
    let meta = unsafe { raw.add(1) as *mut u8 };
    unsafe {
        *(meta.add(0x00) as *mut usize) = KIND_CLASS;
        *(meta.add(0x20) as *mut usize) = 0x2;
        *(meta.add(0x30) as *mut u32) = std::mem::size_of::<TipKitBoxObject>() as u32;
        *(meta.add(0x34) as *mut u16) = 7;
        *(meta.add(0x38) as *mut u32) = 0x80;
        *(meta.add(0x40) as *mut usize) = desc as usize;
    }
    let meta_ptr = meta as *const c_void;
    crate::metadata::register_mangled_type(mangled, meta_ptr);
    TipKitTypeRec { meta: meta_ptr, desc }
}

fn alloc_opaque_desc() -> usize {
    // Minimal Swift `TargetOpaqueTypeDescriptor` (flags=0x0000_0004 = OpaqueType, 8 u32 words)
    Box::into_raw(Box::new([0x0000_0004u32, 0, 0, 0, 0, 0, 0, 0])) as usize
}

fn tipkit_types() -> &'static TipKitTypes {
    TIPKIT_TYPES.get_or_init(|| {
        let alloc_desc4 = || Box::into_raw(Box::new([0u32; 4])) as usize;
        let alloc_wt = || Box::into_raw(Box::new([0usize; 8])) as usize;
        let (p_tip, tip_reqs) = alloc_protocol_with_requirements(
            "Tip",
            &[
                (REQ_BASE_PROTOCOL, 0),
                (REQ_GETTER | REQ_INSTANCE, 0),
                (REQ_GETTER | REQ_INSTANCE, 0),
                (REQ_GETTER | REQ_INSTANCE, 0),
                (REQ_GETTER | REQ_INSTANCE, 0),
                (REQ_GETTER | REQ_INSTANCE, 0),
                (REQ_GETTER | REQ_INSTANCE, 0),
                (REQ_GETTER | REQ_INSTANCE, 0),
            ],
            &[],
        );
        TipKitTypes {
            t_display_freq: make_tip_value(
                "6TipKit4TipsO19ConfigurationOptionV16DisplayFrequencyV",
                "DisplayFrequency",
                KIND_STRUCT,
                8,
                8,
            ),
            t_config_opt: make_tip_value(
                "6TipKit4TipsO19ConfigurationOptionV",
                "ConfigurationOption",
                KIND_STRUCT,
                8,
                8,
            ),
            t_max_display: make_tip_value(
                "6TipKit4TipsO15MaxDisplayCountV",
                "MaxDisplayCount",
                KIND_STRUCT,
                8,
                8,
            ),
            t_ignores_freq: make_tip_value(
                "6TipKit4TipsO23IgnoresDisplayFrequencyV",
                "IgnoresDisplayFrequency",
                KIND_STRUCT,
                1,
                1,
            ),
            t_inval_reason: make_tip_value(
                "6TipKit4TipsO18InvalidationReasonO",
                "InvalidationReason",
                KIND_ENUM,
                1,
                1,
            ),
            t_status: make_tip_value("6TipKit4TipsO6StatusO", "Status", KIND_ENUM, 8, 8),
            t_rule: make_tip_value("6TipKit4TipsO4RuleV", "Rule", KIND_STRUCT, 16, 8),
            t_action: make_tip_value("6TipKit4TipsO6ActionV", "Action", KIND_STRUCT, 32, 8),
            t_event: make_tip_value("6TipKit4TipsO5EventV", "Event", KIND_STRUCT, 16, 8),
            t_empty_donation: make_tip_value(
                "6TipKit4TipsO13EmptyDonationV",
                "EmptyDonation",
                KIND_STRUCT,
                0,
                1,
            ),
            t_parameter: make_tip_value("6TipKit4TipsO9ParameterV", "Parameter", KIND_STRUCT, 16, 8),
            t_mini_style: make_tip_value("6TipKit04MiniA9ViewStyleV", "MiniTipViewStyle", KIND_STRUCT, 8, 8),
            t_tip_nsview: make_tip_class("6TipKit0A6NSViewC", "TipNSView"),
            t_tip_nspopover: make_tip_class("6TipKit0A9NSPopoverC", "TipNSPopover"),
            p_tip: p_tip as usize,
            tb_identifiable: tip_reqs[0],
            mc_mini_style: alloc_desc4(),
            wp_max_display: alloc_wt(),
            wp_ignores_freq: alloc_wt(),
            opaque_opts_expr: alloc_opaque_desc(),
            opaque_opts_first: alloc_opaque_desc(),
            opaque_opts_next: alloc_opaque_desc(),
            tq_descs: [
                tip_reqs[1],
                tip_reqs[2],
                tip_reqs[3],
                tip_reqs[4],
                tip_reqs[5],
                tip_reqs[6],
                tip_reqs[7],
            ],
        }
    })
}

macro_rules! def_tip_ma {
    ($fn_name:ident, $field:ident) => {
        extern "C" fn $fn_name(_req: usize) -> MetadataResponse {
            MetadataResponse {
                value: tipkit_types().$field.meta,
                state: 0,
            }
        }
    };
}

def_tip_ma!(ma_display_freq, t_display_freq);
def_tip_ma!(ma_config_opt, t_config_opt);
def_tip_ma!(ma_max_display, t_max_display);
def_tip_ma!(ma_ignores_freq, t_ignores_freq);
def_tip_ma!(ma_inval_reason, t_inval_reason);
def_tip_ma!(ma_status, t_status);
def_tip_ma!(ma_rule, t_rule);
def_tip_ma!(ma_action, t_action);
def_tip_ma!(ma_mini_style, t_mini_style);
def_tip_ma!(ma_tip_nsview, t_tip_nsview);
def_tip_ma!(ma_tip_nspopover, t_tip_nspopover);

// --- Enum case tag globals (*FWC) ---

static INVAL_ACTION_PERFORMED: u32 = 0;
static STATUS_PENDING: u32 = 0;
static STATUS_AVAILABLE: u32 = 1;
static STATUS_INVALIDATED: u32 = 2;

// --- `swiftcc` function bodies ---

#[cfg(target_arch = "x86_64")]
extern "C" fn body_tips_throwing_noop(f: &mut SwiftFrame) {
    // Throwing `Tips.configure(_:)` / `Tips.resetDatastore()`: succeed with swifterror = 0.
    f.error = 0;
    f.ret1(0);
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_display_freq_hourly(f: &mut SwiftFrame) {
    f.write_indirect_u64(3600);
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_config_opt_display_freq(f: &mut SwiftFrame) {
    let val = if valid_ptr(f.arg(0)) {
        unsafe { *(f.arg(0) as *const u64) }
    } else {
        f.arg(0)
    };
    f.write_indirect_u64(val);
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_max_display_init(f: &mut SwiftFrame) {
    f.write_indirect_u64(f.arg(0));
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_ignores_freq_init(f: &mut SwiftFrame) {
    let b = f.arg(0) & 1;
    let p = f.indirect as usize;
    if (0x1000..0x0000_8000_0000_0000).contains(&p) {
        unsafe {
            *(p as *mut u8) = b as u8;
        }
    }
    f.ret1(b);
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_event_init(f: &mut SwiftFrame) {
    if valid_ptr(f.indirect) {
        unsafe {
            let p = f.indirect as *mut u64;
            *p = f.arg(0);
            *p.add(1) = f.arg(1);
        }
    }
    f.ret2(f.arg(0), f.arg(1));
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_noop(_f: &mut SwiftFrame) {}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_action_init(f: &mut SwiftFrame) {
    if valid_ptr(f.indirect) {
        unsafe {
            std::ptr::write_bytes(f.indirect as *mut u8, 0, 32);
            let p = f.indirect as *mut u64;
            *p = f.arg(0);
            *p.add(1) = f.arg(1);
        }
    }
    f.ret2(f.arg(0), f.arg(1));
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_action_with_index(f: &mut SwiftFrame) {
    if valid_ptr(f.indirect) {
        if valid_ptr(f.self_) {
            unsafe {
                std::ptr::copy_nonoverlapping(f.self_ as *const u8, f.indirect as *mut u8, 32);
            }
        } else {
            unsafe {
                std::ptr::write_bytes(f.indirect as *mut u8, 0, 32);
            }
        }
    }
    f.ret1(f.indirect);
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_param_init(f: &mut SwiftFrame) {
    if valid_ptr(f.indirect) {
        unsafe {
            std::ptr::write_bytes(f.indirect as *mut u8, 0, 16);
        }
    }
    f.ret1(0);
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_rule_init(f: &mut SwiftFrame) {
    if valid_ptr(f.indirect) {
        unsafe {
            std::ptr::write_bytes(f.indirect as *mut u8, 0, 16);
        }
    }
    f.ret2(0, 0);
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_empty_array(f: &mut SwiftFrame) {
    let empty = empty_array_storage_ptr() as u64;
    if valid_ptr(f.indirect) {
        unsafe {
            *(f.indirect as *mut u64) = empty;
        }
    }
    f.ret1(empty);
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_options_builder_opaque(f: &mut SwiftFrame) {
    if valid_ptr(f.indirect) {
        unsafe {
            *(f.indirect as *mut u64) = 0;
        }
    }
    f.ret1(0);
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_tip_id_thunk(f: &mut SwiftFrame) {
    let sw = SwiftString::from_bytes(b"tip");
    f.ret2(sw.count_and_flags, sw.object);
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_tip_should_display(f: &mut SwiftFrame) {
    // Suppress TipKit popovers cleanly on Linux desktop.
    f.ret1(0);
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_tip_status_updates(f: &mut SwiftFrame) {
    let stream = crate::concurrency::stream::make_finished_stream(tipkit_types().t_status.meta as u64);
    if valid_ptr(f.indirect) {
        unsafe {
            *(f.indirect as *mut u64) = stream;
        }
    }
    f.ret1(stream);
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_mini_style_static(f: &mut SwiftFrame) {
    f.write_indirect_u64(1);
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_tip_nsview_alloc_init(f: &mut SwiftFrame) {
    let cname = CString::new("NSView").unwrap();
    let cls = objc_getClass(cname.as_ptr());
    let view = if !cls.is_null() {
        objc_alloc_init(cls)
    } else {
        swift_allocObject(
            tipkit_types().t_tip_nsview.meta,
            std::mem::size_of::<TipKitBoxObject>(),
            7,
        ) as *mut c_void
    };
    f.ret1(view as u64);
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_tip_nspopover_init(f: &mut SwiftFrame) {
    if f.self_ >= 0x1000 {
        f.ret1(f.self_);
        return;
    }
    let cname = CString::new("NSPopover").unwrap();
    let cls = objc_getClass(cname.as_ptr());
    let pop = if !cls.is_null() {
        objc_alloc_init(cls)
    } else {
        swift_allocObject(
            tipkit_types().t_tip_nspopover.meta,
            std::mem::size_of::<TipKitBoxObject>(),
            7,
        ) as *mut c_void
    };
    f.ret1(pop as u64);
}

#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_tip_throwing_noop, body_tips_throwing_noop);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_tip_freq_hourly, body_display_freq_hourly);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_tip_opt_freq, body_config_opt_display_freq);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_tip_max_display, body_max_display_init);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_tip_ignores_freq, body_ignores_freq_init);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_tip_event_init, body_event_init);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_tip_noop, body_noop);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_tip_action_init, body_action_init);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_tip_action_idx, body_action_with_index);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_tip_param_init, body_param_init);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_tip_rule_init, body_rule_init);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_tip_empty_arr, body_empty_array);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_tip_opts_opaque, body_options_builder_opaque);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_tip_id_thunk, body_tip_id_thunk);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_tip_should_display, body_tip_should_display);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_tip_status_updates, body_tip_status_updates);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_tip_mini_style, body_mini_style_static);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_tip_nsview_init, body_tip_nsview_alloc_init);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_tip_nspopover_init, body_tip_nspopover_init);

pub fn register_tipkit_symbols(syms: &mut HashMap<&'static str, usize>) {
    let tk = tipkit_types();

    // Metadata accessors (*Ma), nominal descriptors (*Mn), type metadata (*N)
    syms.insert("_$s6TipKit4TipsO19ConfigurationOptionV16DisplayFrequencyVMa", ma_display_freq as *const () as usize);
    syms.insert("_$s6TipKit4TipsO19ConfigurationOptionV16DisplayFrequencyVMn", tk.t_display_freq.desc as usize);
    syms.insert("_$s6TipKit4TipsO19ConfigurationOptionVMa", ma_config_opt as *const () as usize);
    syms.insert("_$s6TipKit4TipsO19ConfigurationOptionVMn", tk.t_config_opt.desc as usize);
    syms.insert("_$s6TipKit4TipsO15MaxDisplayCountVMa", ma_max_display as *const () as usize);
    syms.insert("_$s6TipKit4TipsO15MaxDisplayCountVMn", tk.t_max_display.desc as usize);
    syms.insert("_$s6TipKit4TipsO15MaxDisplayCountVAA0A6OptionAAWP", tk.wp_max_display);
    syms.insert("_$s6TipKit4TipsO23IgnoresDisplayFrequencyVMa", ma_ignores_freq as *const () as usize);
    syms.insert("_$s6TipKit4TipsO23IgnoresDisplayFrequencyVMn", tk.t_ignores_freq.desc as usize);
    syms.insert("_$s6TipKit4TipsO23IgnoresDisplayFrequencyVAA0A6OptionAAWP", tk.wp_ignores_freq);
    syms.insert("_$s6TipKit4TipsO18InvalidationReasonOMa", ma_inval_reason as *const () as usize);
    syms.insert("_$s6TipKit4TipsO18InvalidationReasonO15actionPerformedyA2EmFWC", &INVAL_ACTION_PERFORMED as *const u32 as usize);
    syms.insert("_$s6TipKit4TipsO6StatusOMa", ma_status as *const () as usize);
    syms.insert("_$s6TipKit4TipsO6StatusOMn", tk.t_status.desc as usize);
    syms.insert("_$s6TipKit4TipsO6StatusO7pendingyA2EmFWC", &STATUS_PENDING as *const u32 as usize);
    syms.insert("_$s6TipKit4TipsO6StatusO9availableyA2EmFWC", &STATUS_AVAILABLE as *const u32 as usize);
    syms.insert("_$s6TipKit4TipsO6StatusO11invalidatedyAeC18InvalidationReasonOcAEmFWC", &STATUS_INVALIDATED as *const u32 as usize);
    syms.insert("_$s6TipKit4TipsO4RuleVMa", ma_rule as *const () as usize);
    syms.insert("_$s6TipKit4TipsO4RuleVMn", tk.t_rule.desc as usize);
    syms.insert("_$s6TipKit4TipsO6ActionVMa", ma_action as *const () as usize);
    syms.insert("_$s6TipKit4TipsO6ActionVMn", tk.t_action.desc as usize);
    syms.insert("_$s6TipKit4TipsO5EventVMn", tk.t_event.desc as usize);
    syms.insert("_$s6TipKit4TipsO13EmptyDonationVMn", tk.t_empty_donation.desc as usize);
    syms.insert("_$s6TipKit4TipsO9ParameterVMn", tk.t_parameter.desc as usize);
    syms.insert("_$s6TipKit04MiniA9ViewStyleVMa", ma_mini_style as *const () as usize);
    syms.insert("_$s6TipKit04MiniA9ViewStyleVAA0adE0AAMc", tk.mc_mini_style);
    syms.insert("_$s6TipKit0A6NSViewCMa", ma_tip_nsview as *const () as usize);
    syms.insert("_$s6TipKit0A9NSPopoverCMa", ma_tip_nspopover as *const () as usize);

    // Protocol descriptors (*Mp), base conformances (*Tb), requirement descriptors (*Tq)
    syms.insert("_$s6TipKit0A0Mp", tk.p_tip);
    syms.insert("_$s6TipKit0A0Ps12IdentifiableTb", tk.tb_identifiable);
    syms.insert("_$s6TipKit0A0P2idSSvgTq", tk.tq_descs[0]);
    syms.insert("_$s6TipKit0A0P5image7SwiftUI5ImageVSgvgTq", tk.tq_descs[1]);
    syms.insert("_$s6TipKit0A0P5rulesSayAA4TipsO4RuleVGvgTq", tk.tq_descs[2]);
    syms.insert("_$s6TipKit0A0P5title7SwiftUI4TextVvgTq", tk.tq_descs[3]);
    syms.insert("_$s6TipKit0A0P7actionsSayAA4TipsO6ActionVGvgTq", tk.tq_descs[4]);
    syms.insert("_$s6TipKit0A0P7message7SwiftUI4TextVSgvgTq", tk.tq_descs[5]);
    syms.insert("_$s6TipKit0A0P7optionsSayAA0A6Option_pGvgTq", tk.tq_descs[6]);

    // Opaque return type descriptors (*FZQOMQ)
    syms.insert("_$s6TipKit4TipsO14OptionsBuilderV15buildExpressionyQrxAA0A6OptionRzlFZQOMQ", tk.opaque_opts_expr);
    syms.insert("_$s6TipKit4TipsO14OptionsBuilderV17buildPartialBlock5firstQrx_tAA0A6OptionRzlFZQOMQ", tk.opaque_opts_first);
    syms.insert("_$s6TipKit4TipsO14OptionsBuilderV17buildPartialBlock11accumulated4nextQrx_q_tAA0A6OptionRzAaIR_r0_lFZQOMQ", tk.opaque_opts_next);

    #[cfg(target_arch = "x86_64")]
    {
        let entries: &[(&'static str, usize)] = &[
            ("_$s6TipKit4TipsO9configureyySayAC19ConfigurationOptionVGKFZ", crate::swift_entry_addr!(obuntu_aot_tip_throwing_noop)),
            ("_$s6TipKit4TipsO14resetDatastoreyyKFZ", crate::swift_entry_addr!(obuntu_aot_tip_throwing_noop)),
            ("_$s6TipKit4TipsO19ConfigurationOptionV16DisplayFrequencyV6hourlyAGvgZ", crate::swift_entry_addr!(obuntu_aot_tip_freq_hourly)),
            ("_$s6TipKit4TipsO19ConfigurationOptionV16displayFrequencyyA2E07DisplayG0VFZ", crate::swift_entry_addr!(obuntu_aot_tip_opt_freq)),
            ("_$s6TipKit4TipsO15MaxDisplayCountVyAESicfC", crate::swift_entry_addr!(obuntu_aot_tip_max_display)),
            ("_$s6TipKit4TipsO23IgnoresDisplayFrequencyVyAESbcfC", crate::swift_entry_addr!(obuntu_aot_tip_ignores_freq)),
            ("_$s6TipKit4TipsO5EventV2idAEy_AC13EmptyDonationVGSS_tcAHRszrlufC", crate::swift_entry_addr!(obuntu_aot_tip_event_init)),
            ("_$s6TipKit4TipsO5EventV12sendDonationyyyyYbcSgAC05EmptyF0VRszrlF", crate::swift_entry_addr!(obuntu_aot_tip_noop)),
            ("_$s6TipKit4TipsO6ActionV2id5title7performAESSSg_xyyctcSyRzlufC", crate::swift_entry_addr!(obuntu_aot_tip_action_init)),
            ("_$s6TipKit4TipsO6ActionV4with5indexAESi_tF", crate::swift_entry_addr!(obuntu_aot_tip_action_idx)),
            ("_$s6TipKit4TipsO9ParameterV12wrappedValuexvs", crate::swift_entry_addr!(obuntu_aot_tip_noop)),
            ("_$s6TipKit4TipsO9ParameterVyAEy_xGqd__m_SSxAC0D6OptionVdtclufC", crate::swift_entry_addr!(obuntu_aot_tip_param_init)),
            ("_$s6TipKit4TipsO4RuleVyAeC9ParameterVy_xG_10Foundation27StandardPredicateExpression_pSb6OutputAI0hI0PRts_XPAI0H11ExpressionsO8VariableVy_xGXEtcSeRzSERzs8SendableRzlufC", crate::swift_entry_addr!(obuntu_aot_tip_rule_init)),
            ("_$s6TipKit4TipsO11RuleBuilderV15buildExpressionySayAC0D0VGAHFZ", crate::swift_entry_addr!(obuntu_aot_tip_empty_arr)),
            ("_$s6TipKit4TipsO11RuleBuilderV17buildPartialBlock5firstSayAC0D0VGAJ_tFZ", crate::swift_entry_addr!(obuntu_aot_tip_empty_arr)),
            ("_$s6TipKit4TipsO11RuleBuilderV17buildPartialBlock11accumulated4nextSayAC0D0VGAK_AKtFZ", crate::swift_entry_addr!(obuntu_aot_tip_empty_arr)),
            ("_$s6TipKit4TipsO14OptionsBuilderV15buildExpressionyQrxAA0A6OptionRzlFZ", crate::swift_entry_addr!(obuntu_aot_tip_opts_opaque)),
            ("_$s6TipKit4TipsO14OptionsBuilderV16buildFinalResultySayAA0A6Option_pGxAaGRzlFZ", crate::swift_entry_addr!(obuntu_aot_tip_empty_arr)),
            ("_$s6TipKit4TipsO14OptionsBuilderV17buildPartialBlock5firstQrx_tAA0A6OptionRzlFZ", crate::swift_entry_addr!(obuntu_aot_tip_opts_opaque)),
            ("_$s6TipKit4TipsO14OptionsBuilderV17buildPartialBlock11accumulated4nextQrx_q_tAA0A6OptionRzAaIR_r0_lFZ", crate::swift_entry_addr!(obuntu_aot_tip_opts_opaque)),
            ("_$s6TipKit0A0P2idSSvgTj", crate::swift_entry_addr!(obuntu_aot_tip_id_thunk)),
            ("_$s6TipKit0A0PAAE10invalidate6reasonyAA4TipsO18InvalidationReasonO_tF", crate::swift_entry_addr!(obuntu_aot_tip_noop)),
            ("_$s6TipKit0A0PAAE13shouldDisplaySbvg", crate::swift_entry_addr!(obuntu_aot_tip_should_display)),
            ("_$s6TipKit0A0PAAE13statusUpdatesScSyAA4TipsO6StatusOGvg", crate::swift_entry_addr!(obuntu_aot_tip_status_updates)),
            ("_$s6TipKit0A0PAAE5rulesSayAA4TipsO4RuleVGvg", crate::swift_entry_addr!(obuntu_aot_tip_empty_arr)),
            ("_$s6TipKit0A0PAAE7actionsSayAA4TipsO6ActionVGvg", crate::swift_entry_addr!(obuntu_aot_tip_empty_arr)),
            ("_$s6TipKit0A6NSViewC9imageSizeSo6CGSizeVvs", crate::swift_entry_addr!(obuntu_aot_tip_noop)),
            ("_$s6TipKit0A6NSViewC9viewStyleAA0a4ViewE0_pvs", crate::swift_entry_addr!(obuntu_aot_tip_noop)),
            ("_$s6TipKit0A6NSViewC_9arrowEdge13actionHandlerAcA0A0_p_7SwiftUI0E0OSgyAA4TipsO6ActionVctcfC", crate::swift_entry_addr!(obuntu_aot_tip_nsview_init)),
            ("_$s6TipKit0A9NSPopoverC11contentSizeSo6CGSizeVvs", crate::swift_entry_addr!(obuntu_aot_tip_noop)),
            ("_$s6TipKit0A9NSPopoverC9imageSizeSo6CGSizeVvs", crate::swift_entry_addr!(obuntu_aot_tip_noop)),
            ("_$s6TipKit0A9NSPopoverC_8delegate13actionHandlerAcA0A0_p_So0C8Delegate_pSgyAA4TipsO6ActionVctcfc", crate::swift_entry_addr!(obuntu_aot_tip_nspopover_init)),
            ("_$s6TipKit0A9ViewStylePA2A04MiniacD0VRszrlE04miniA0AEvgZ", crate::swift_entry_addr!(obuntu_aot_tip_mini_style)),
        ];
        for &(k, v) in entries {
            syms.insert(k, v);
        }
    }
}
