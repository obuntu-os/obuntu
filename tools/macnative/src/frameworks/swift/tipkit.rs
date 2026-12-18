//! Apple `TipKit` framework in Rust (Darwin Swift 5 ABI).
//!
//! Provides a real TipKit datastore, rule/parameter/event tracking, `Tip`
//! protocol & extensions (`shouldDisplay`, `invalidate(reason:)`,
//! `statusUpdates`, `rules`, `actions`), `OptionsBuilder`, `RuleBuilder`,
//! `Tips.Action`, `Tips.Status`, `Tips.InvalidationReason`,
//! `Tips.ConfigurationOption` / `DisplayFrequency`, `MiniTipViewStyle`, and
//! AppKit-backed `TipNSView` (`NSView` subclass) + `TipNSPopover` (`NSPopover`
//! subclass).

#![allow(non_snake_case, dead_code)]

use super::abi::{self, rd32, rd64, wr32, wr64};
use super::{arena, concurrency, desc, generic, heap, interop, metadata, protocols, stdlib};
use crate::frameworks::corefoundation::cf::bridge;
use crate::frameworks::objc;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

// ---------------------------------------------------------------- Constants & Handles

const OPT_GROUP_MAGIC: u64 = 0x5449_504f_5054_4752; // "TIPOPTGR"
const OPT_KIND_MAX_DISPLAY: u64 = 1;
const OPT_KIND_IGNORES_FREQ: u64 = 2;

const FREQ_IMMEDIATE: u64 = 0;
const FREQ_HOURLY: u64 = 3600;
const FREQ_DAILY: u64 = 86400;
const FREQ_WEEKLY: u64 = 604800;
const FREQ_MONTHLY: u64 = 2592000;

/// `Tips.Status` enum tags (Darwin resilient enum: payload cases first, then no-payload cases).
pub const STATUS_TAG_INVALIDATED: u32 = 0;
pub const STATUS_TAG_PENDING: u32 = 1;
pub const STATUS_TAG_AVAILABLE: u32 = 2;

/// `Tips.InvalidationReason` enum tags.
pub const REASON_ACTION_PERFORMED: u32 = 0;
pub const REASON_TIP_CLOSED: u32 = 1;
pub const REASON_DISPLAY_COUNT_EXCEEDED: u32 = 2;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn next_id() -> u64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

// ---------------------------------------------------------------- TipKit Datastore

#[derive(Clone, Debug)]
enum TipOptionItem {
    MaxDisplayCount(i64),
    IgnoresDisplayFrequency(bool),
}

#[derive(Clone, Debug)]
struct TipEventState {
    id: String,
    donations: usize,
}

#[derive(Clone, Debug)]
struct TipParamState {
    name: String,
    value_md: u64,
    bytes: Vec<u8>,
}

#[derive(Clone, Debug)]
struct TipRuleState {
    param_id: u64,
    satisfied: bool,
}

#[derive(Clone, Debug)]
struct TipActionState {
    id: String,
    title: String,
    index: i64,
    perform_fn: u64,
    perform_ctx: u64,
}

#[derive(Default)]
struct TipDatastore {
    configured: bool,
    display_frequency_secs: u64,
    invalidated: HashMap<String, u32>,
    display_counts: HashMap<String, usize>,
    events: HashMap<u64, TipEventState>,
    params: HashMap<u64, TipParamState>,
    rules: HashMap<u64, TipRuleState>,
    actions: HashMap<u64, TipActionState>,
    option_groups: HashMap<u64, Vec<TipOptionItem>>,
    /// Active `AsyncStream<Tips.Status>` storage handles per tip ID.
    status_streams: HashMap<String, Vec<u64>>,
    /// Per-`TipNSView` / `TipNSPopover` state.
    view_image_sizes: HashMap<u64, (f64, f64)>,
    popover_content_sizes: HashMap<u64, (f64, f64)>,
}

impl TipDatastore {
    fn status_of(&self, tip_id: &str) -> (u32, u32) {
        if let Some(&reason) = self.invalidated.get(tip_id) {
            return (STATUS_TAG_INVALIDATED, reason);
        }
        if !self.configured {
            return (STATUS_TAG_PENDING, 0);
        }
        (STATUS_TAG_AVAILABLE, 0)
    }

    fn reset(&mut self) {
        self.invalidated.clear();
        self.display_counts.clear();
        for ev in self.events.values_mut() {
            ev.donations = 0;
        }
    }
}

fn store() -> &'static Mutex<TipDatastore> {
    static S: OnceLock<Mutex<TipDatastore>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(TipDatastore::default()))
}

// ---------------------------------------------------------------- ObjC Classes (`TipNSView`, `TipNSPopover`)

pub fn ensure() {
    static INIT: OnceLock<()> = OnceLock::new();
    INIT.get_or_init(|| {
        crate::frameworks::appkit::ensure();
        let ns_view = objc::class_by_name("NSView");
        let base_view = if ns_view != 0 { ns_view } else { objc::class_by_name("NSObject") };
        if base_view != 0 && objc::class_by_name("TipNSView") == 0 {
            let cls = objc::define_class("TipNSView", base_view, 32);
            objc::alias_class_name("_TtC6TipKit9TipNSView", cls);
        }
        let base_pop = {
            let p = objc::class_by_name("NSPopover");
            if p != 0 {
                p
            } else {
                let r = objc::class_by_name("NSResponder");
                if r != 0 { r } else { objc::class_by_name("NSObject") }
            }
        };
        if base_pop != 0 && objc::class_by_name("TipNSPopover") == 0 {
            let cls = objc::define_class("TipNSPopover", base_pop, 32);
            objc::alias_class_name("_TtC6TipKit12TipNSPopover", cls);
        }
        // Ensure descriptors are registered for mangled-type lookups.
        let _ = t_tip_option_group();
        let _ = t_status();
        let _ = t_invalidation_reason();
    });
}

fn tip_nsview_class() -> u64 {
    ensure();
    objc::class_by_name("TipNSView")
}

fn tip_nspopover_class() -> u64 {
    ensure();
    objc::class_by_name("TipNSPopover")
}

// ---------------------------------------------------------------- Protocols

pub fn proto_tip() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| stdlib::make_protocol("TipKit", "Tip", 24, false, 0))
}

pub fn proto_tip_option() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| stdlib::make_protocol("TipKit", "TipOption", 8, false, 0))
}

pub fn proto_tip_view_style() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| stdlib::make_protocol("TipKit", "TipViewStyle", 8, false, 0))
}

// ---------------------------------------------------------------- Resilient Enum VWT & Value Types

extern "C" fn tip_enum_get_tag(val: u64, _md: u64) -> u32 {
    if val != 0 { rd32(val + 8) } else { 0 }
}

extern "C" fn tip_enum_project(_val: u64, _md: u64) {}

extern "C" fn tip_enum_inject_tag(val: u64, tag: u32, _md: u64) {
    if val != 0 {
        wr32(val + 8, tag);
    }
}

fn tip_enum_vwt() -> u64 {
    static V: OnceLock<u64> = OnceLock::new();
    *V.get_or_init(|| {
        let v = arena::alloc(metadata::ENUM_VWT_SIZE, 16);
        let mut spec = metadata::pod_spec(16, 7);
        spec.flags_extra |= metadata::F_HAS_ENUM_WITNESSES;
        metadata::write_vwt(v, spec);
        wr64(v + metadata::VW_GET_ENUM_TAG, tip_enum_get_tag as *const () as u64);
        wr64(v + metadata::VW_PROJECT_ENUM, tip_enum_project as *const () as u64);
        wr64(v + metadata::VW_INJECT_ENUM, tip_enum_inject_tag as *const () as u64);
        v
    })
}

fn pod16_vwt() -> u64 {
    static V: OnceLock<u64> = OnceLock::new();
    *V.get_or_init(|| metadata::make_vwt(metadata::pod_spec(16, 7)))
}

fn t_display_frequency() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("TipKit", "DisplayFrequency", false, pod16_vwt()))
}

fn t_config_option() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("TipKit", "ConfigurationOption", false, pod16_vwt()))
}

fn t_max_display_count() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("TipKit", "MaxDisplayCount", false, pod16_vwt()))
}

fn t_ignores_display_freq() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("TipKit", "IgnoresDisplayFrequency", false, pod16_vwt()))
}

fn t_tip_option_group() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("TipKit", "TipOptionGroup", false, pod16_vwt()))
}

fn t_rule() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("TipKit", "Rule", false, pod16_vwt()))
}

fn t_action() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("TipKit", "Action", false, pod16_vwt()))
}

fn t_empty_donation() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("TipKit", "EmptyDonation", false, metadata::builtins().empty_tuple))
}

fn t_status() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("TipKit", "Status", true, status_enum_vwt()))
}

fn t_invalidation_reason() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("TipKit", "InvalidationReason", true, tip_enum_vwt()))
}

fn t_mini_tip_view_style() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("TipKit", "MiniTipViewStyle", false, pod16_vwt()))
}

fn desc_event() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("TipKit", "Event", false, 1, pod16_vwt(), 0))
}

fn desc_parameter() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("TipKit", "Parameter", false, 1, pod16_vwt(), 0))
}

// ---------------------------------------------------------------- Witness Tables & Conformances & Enum Tags

fn wt_max_display_count_option() -> u64 {
    static W: OnceLock<u64> = OnceLock::new();
    *W.get_or_init(|| stdlib::make_witness_table(proto_tip_option(), t_max_display_count().0, &[0; 4]))
}

fn wt_ignores_freq_option() -> u64 {
    static W: OnceLock<u64> = OnceLock::new();
    *W.get_or_init(|| stdlib::make_witness_table(proto_tip_option(), t_ignores_display_freq().0, &[0; 4]))
}

fn conf_tip_option_group() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| stdlib::make_conformance_desc(proto_tip_option(), t_tip_option_group().0, &[0; 4]))
}

fn conf_mini_tip_view_style() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| stdlib::make_conformance_desc(proto_tip_view_style(), t_mini_tip_view_style().0, &[0; 4]))
}

fn qomq_options_builder() -> u64 {
    static Q: OnceLock<u64> = OnceLock::new();
    *Q.get_or_init(|| {
        let _ = t_tip_option_group();
        let m = stdlib::module_desc("TipKit");
        let underlying = arena::cstr("6TipKit14TipOptionGroupV");
        let conf = conf_tip_option_group();
        let d = arena::alloc(32, 8);
        // flags = CK_OPAQUE | 0x40 | (num_types=1 << 16)
        wr32(d, desc::CK_OPAQUE | 0x40 | (1u32 << 16));
        arena::set_rel(d + 4, m);
        arena::set_rel(d + 8, underlying);
        arena::set_rel(d + 12, conf);
        arena::set_rel(d + 16, conf);
        arena::set_rel(d + 20, conf);
        d
    })
}

fn make_enum_tag_cell(tag: u32) -> u64 {
    let cell = arena::alloc(8, 8);
    wr32(cell, tag);
    cell
}

fn tag_status_invalidated() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| make_enum_tag_cell(STATUS_TAG_INVALIDATED))
}

fn tag_status_pending() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| make_enum_tag_cell(STATUS_TAG_PENDING))
}

fn tag_status_available() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| make_enum_tag_cell(STATUS_TAG_AVAILABLE))
}

fn tag_reason_action_performed() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| make_enum_tag_cell(REASON_ACTION_PERFORMED))
}

fn tag_reason_tip_closed() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| make_enum_tag_cell(REASON_TIP_CLOSED))
}

fn tag_reason_display_count_exceeded() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| make_enum_tag_cell(REASON_DISPLAY_COUNT_EXCEEDED))
}

// ---------------------------------------------------------------- Metadata Accessors

extern "C" fn ma_tipkit<const TAG: u8>(_req: u64) -> metadata::MetadataResponse {
    let v = match TAG {
        0 => t_display_frequency().1,
        1 => t_config_option().1,
        2 => t_max_display_count().1,
        3 => t_ignores_display_freq().1,
        4 => t_rule().1,
        5 => t_action().1,
        6 => t_status().1,
        7 => t_invalidation_reason().1,
        8 => t_mini_tip_view_style().1,
        9 => t_empty_donation().1,
        10 => t_tip_option_group().1,
        11 => interop::swift_getObjCClassMetadata(tip_nsview_class()),
        12 => interop::swift_getObjCClassMetadata(tip_nspopover_class()),
        _ => 0,
    };
    metadata::MetadataResponse { value: v, state: metadata::STATE_COMPLETE }
}

extern "C" fn ma_tipkit_generic1<const TAG: u8>(req: u64, t: u64) -> metadata::MetadataResponse {
    let d = match TAG {
        0 => desc_event(),
        1 => desc_parameter(),
        _ => return metadata::MetadataResponse { value: 0, state: metadata::STATE_COMPLETE },
    };
    let args = [t];
    generic::swift_getGenericMetadata(req, args.as_ptr() as u64, d)
}

// ---------------------------------------------------------------- Tip Protocol Helper

/// Query `tip.id: String` through the `Tip` witness table (`Tip.id` getter),
/// falling back to the type name if the witness slot is not yet populated.
fn tip_id_from_witness(tip_ptr: u64, tip_md: u64, tip_wt: u64) -> String {
    if tip_ptr != 0 && tip_wt != 0 {
        if let Some(thunk) = protocols::resolve("_$s6TipKit0A0P2idSSvgTj") {
            let mut call = abi::SwiftCall {
                func: thunk,
                self_: tip_ptr,
                ..Default::default()
            };
            call.gpr[0] = tip_md;
            call.gpr[1] = tip_wt;
            abi::invoke(&mut call);
            let s = stdlib::string_to_rust(call.ret[0], call.ret[1]);
            if !s.is_empty() {
                return s;
            }
        }
    }
    if tip_md != 0 {
        let name = generic::type_name(tip_md, true);
        if !name.is_empty() {
            return name;
        }
    }
    format!("tip_{tip_ptr:#x}")
}

extern "C" fn status_enum_get_tag(val: u64, _md: u64) -> u32 {
    if val != 0 { rd32(val + 28) } else { STATUS_TAG_PENDING }
}

extern "C" fn status_enum_project(_val: u64, _md: u64) {}

extern "C" fn status_enum_inject_tag(val: u64, tag: u32, _md: u64) {
    if val != 0 {
        wr32(val + 28, tag);
    }
}

fn status_enum_vwt() -> u64 {
    static V: OnceLock<u64> = OnceLock::new();
    *V.get_or_init(|| {
        let v = arena::alloc(metadata::ENUM_VWT_SIZE, 16);
        let mut spec = metadata::pod_spec(32, 7);
        spec.flags_extra |= metadata::F_HAS_ENUM_WITNESSES;
        metadata::write_vwt(v, spec);
        wr64(v + metadata::VW_GET_ENUM_TAG, status_enum_get_tag as *const () as u64);
        wr64(v + metadata::VW_PROJECT_ENUM, status_enum_project as *const () as u64);
        wr64(v + metadata::VW_INJECT_ENUM, status_enum_inject_tag as *const () as u64);
        v
    })
}

fn encode_status_bytes(tag: u32, reason: u32) -> [u8; 32] {
    let mut buf = [0u8; 32];
    if tag == STATUS_TAG_INVALIDATED {
        // Payload is `Tips.InvalidationReason` at bytes 0..16 (its tag is at offset +8).
        buf[8..12].copy_from_slice(&reason.to_le_bytes());
    }
    // Outer `Tips.Status` tag at offset +28.
    buf[28..32].copy_from_slice(&tag.to_le_bytes());
    buf
}

// ---------------------------------------------------------------- Configuration & Datastore Methods

extern "C" fn body_freq_immediate(f: &mut abi::Frame) {
    if f.indirect != 0 {
        wr64(f.indirect, FREQ_IMMEDIATE);
        wr64(f.indirect + 8, 0);
    }
    f.ret1(FREQ_IMMEDIATE);
}
crate::swift_entry!(obuntu_tk_freq_immediate, body_freq_immediate);

extern "C" fn body_freq_hourly(f: &mut abi::Frame) {
    if f.indirect != 0 {
        wr64(f.indirect, FREQ_HOURLY);
        wr64(f.indirect + 8, 0);
    }
    f.ret1(FREQ_HOURLY);
}
crate::swift_entry!(obuntu_tk_freq_hourly, body_freq_hourly);

extern "C" fn body_freq_daily(f: &mut abi::Frame) {
    if f.indirect != 0 {
        wr64(f.indirect, FREQ_DAILY);
        wr64(f.indirect + 8, 0);
    }
    f.ret1(FREQ_DAILY);
}
crate::swift_entry!(obuntu_tk_freq_daily, body_freq_daily);

extern "C" fn body_freq_weekly(f: &mut abi::Frame) {
    if f.indirect != 0 {
        wr64(f.indirect, FREQ_WEEKLY);
        wr64(f.indirect + 8, 0);
    }
    f.ret1(FREQ_WEEKLY);
}
crate::swift_entry!(obuntu_tk_freq_weekly, body_freq_weekly);

extern "C" fn body_freq_monthly(f: &mut abi::Frame) {
    if f.indirect != 0 {
        wr64(f.indirect, FREQ_MONTHLY);
        wr64(f.indirect + 8, 0);
    }
    f.ret1(FREQ_MONTHLY);
}
crate::swift_entry!(obuntu_tk_freq_monthly, body_freq_monthly);

/// `Tips.ConfigurationOption.displayFrequency(_ frequency: DisplayFrequency) -> ConfigurationOption`
extern "C" fn body_config_display_freq(f: &mut abi::Frame) {
    let freq_ptr = f.arg(0);
    let secs = if freq_ptr >= 0x10000 { rd64(freq_ptr) } else { freq_ptr };
    if f.indirect != 0 {
        wr64(f.indirect, 1); // kind = displayFrequency
        wr64(f.indirect + 8, secs);
    }
    f.ret2(1, secs);
}
crate::swift_entry!(obuntu_tk_config_display_freq, body_config_display_freq);

/// `Tips.configure(_ configuration: [ConfigurationOption] = []) throws`
extern "C" fn body_tips_configure(f: &mut abi::Frame) {
    let arr = f.arg(0);
    let mut freq = FREQ_IMMEDIATE;
    if arr >= 0x10000 && arr != stdlib::empty_array_storage() {
        let count = stdlib::array_count_of(arr);
        let data = stdlib::array_storage_elems(arr, t_config_option().1);
        if data != 0 {
            for i in 0..count {
                let elem = data + (i as u64) * 16;
                let kind = rd64(elem);
                let val = rd64(elem + 8);
                if kind == 1 {
                    freq = val;
                }
            }
        }
    }
    let mut s = store().lock().unwrap();
    s.configured = true;
    s.display_frequency_secs = freq;
    f.error = 0;
}
crate::swift_entry!(obuntu_tk_tips_configure, body_tips_configure);

/// `Tips.resetDatastore() throws`
extern "C" fn body_tips_reset_datastore(f: &mut abi::Frame) {
    store().lock().unwrap().reset();
    f.error = 0;
}
crate::swift_entry!(obuntu_tk_tips_reset_datastore, body_tips_reset_datastore);

// ---------------------------------------------------------------- Options & OptionsBuilder

/// `Tips.MaxDisplayCount.init(_ count: Int)`
extern "C" fn body_max_display_count_init(f: &mut abi::Frame) {
    let count = f.arg(0);
    if f.indirect != 0 {
        wr64(f.indirect, OPT_KIND_MAX_DISPLAY);
        wr64(f.indirect + 8, count);
    }
    f.ret2(OPT_KIND_MAX_DISPLAY, count);
}
crate::swift_entry!(obuntu_tk_max_display_count_init, body_max_display_count_init);

/// `Tips.IgnoresDisplayFrequency.init(_ ignores: Bool)`
extern "C" fn body_ignores_display_freq_init(f: &mut abi::Frame) {
    let ignores = f.arg(0) & 1;
    if f.indirect != 0 {
        wr64(f.indirect, OPT_KIND_IGNORES_FREQ);
        wr64(f.indirect + 8, ignores);
    }
    f.ret2(OPT_KIND_IGNORES_FREQ, ignores);
}
crate::swift_entry!(obuntu_tk_ignores_display_freq_init, body_ignores_display_freq_init);

fn extract_options_from_ptr(ptr: u64, out: &mut Vec<TipOptionItem>) {
    if ptr < 0x10000 {
        return;
    }
    let w0 = rd64(ptr);
    let w1 = rd64(ptr + 8);
    if w0 == OPT_GROUP_MAGIC {
        if let Some(items) = store().lock().unwrap().option_groups.get(&w1).cloned() {
            out.extend(items);
        }
    } else if w0 == OPT_KIND_MAX_DISPLAY {
        out.push(TipOptionItem::MaxDisplayCount(w1 as i64));
    } else if w0 == OPT_KIND_IGNORES_FREQ {
        out.push(TipOptionItem::IgnoresDisplayFrequency(w1 != 0));
    }
}

/// `OptionsBuilder.buildExpression(_:)` / `OptionsBuilder.buildPartialBlock(first:)`
/// `indirect` = *mut TipOptionGroup, `arg(0)` = *const T, `arg(1)` = T_md, `arg(2)` = T_wt
extern "C" fn body_options_build_single(f: &mut abi::Frame) {
    let mut items = Vec::new();
    extract_options_from_ptr(f.arg(0), &mut items);
    let gid = next_id();
    store().lock().unwrap().option_groups.insert(gid, items);
    if f.indirect != 0 {
        wr64(f.indirect, OPT_GROUP_MAGIC);
        wr64(f.indirect + 8, gid);
    }
}
crate::swift_entry!(obuntu_tk_options_build_single, body_options_build_single);

/// `OptionsBuilder.buildPartialBlock(accumulated:next:)`
/// `indirect` = *mut TipOptionGroup, `arg(0)` = *const A, `arg(1)` = *const B
extern "C" fn body_options_build_pair(f: &mut abi::Frame) {
    let mut items = Vec::new();
    extract_options_from_ptr(f.arg(0), &mut items);
    extract_options_from_ptr(f.arg(1), &mut items);
    let gid = next_id();
    store().lock().unwrap().option_groups.insert(gid, items);
    if f.indirect != 0 {
        wr64(f.indirect, OPT_GROUP_MAGIC);
        wr64(f.indirect + 8, gid);
    }
}
crate::swift_entry!(obuntu_tk_options_build_pair, body_options_build_pair);

/// `OptionsBuilder.buildFinalResult(_:) -> [any TipOption]`
extern "C" fn body_options_build_final(f: &mut abi::Frame) {
    let mut items = Vec::new();
    extract_options_from_ptr(f.arg(0), &mut items);
    if items.is_empty() {
        f.ret1(stdlib::empty_array_storage());
        return;
    }
    // Existential `any TipOption` container is 40 bytes: [payload: 24B, metadata: 8B, witness_table: 8B].
    let elem_proto = proto_tip_option();
    let ex_md = metadata::existential_metadata(false, 0, &[elem_proto]);
    let (arr, data) = stdlib::alloc_array_storage(ex_md, items.len(), items.len());
    let max_md = t_max_display_count().1;
    let max_wt = wt_max_display_count_option();
    let ign_md = t_ignores_display_freq().1;
    let ign_wt = wt_ignores_freq_option();
    for (i, item) in items.iter().enumerate() {
        let slot = data + (i as u64) * 40;
        match *item {
            TipOptionItem::MaxDisplayCount(n) => {
                wr64(slot, OPT_KIND_MAX_DISPLAY);
                wr64(slot + 8, n as u64);
                wr64(slot + 16, 0);
                wr64(slot + 24, max_md);
                wr64(slot + 32, max_wt);
            }
            TipOptionItem::IgnoresDisplayFrequency(b) => {
                wr64(slot, OPT_KIND_IGNORES_FREQ);
                wr64(slot + 8, b as u64);
                wr64(slot + 16, 0);
                wr64(slot + 24, ign_md);
                wr64(slot + 32, ign_wt);
            }
        }
    }
    f.ret1(arr);
}
crate::swift_entry!(obuntu_tk_options_build_final, body_options_build_final);

// ---------------------------------------------------------------- Parameter, Event, Rule, RuleBuilder

/// `Tips.Event<EmptyDonation>.init(id: String)`
/// `indirect` = *mut Event, `arg(0), arg(1)` = String id
extern "C" fn body_event_init_id(f: &mut abi::Frame) {
    let id_str = stdlib::string_to_rust(f.arg(0), f.arg(1));
    let eid = next_id();
    store().lock().unwrap().events.insert(eid, TipEventState { id: id_str, donations: 0 });
    if f.indirect != 0 {
        wr64(f.indirect, eid);
        wr64(f.indirect + 8, 0);
    }
}
crate::swift_entry!(obuntu_tk_event_init_id, body_event_init_id);

/// `Tips.Event<EmptyDonation>.sendDonation(_ completion: (@Sendable () -> Void)? = nil)`
/// `self_` = *const Event, `arg(0)` = fn_ptr, `arg(1)` = ctx_ptr
extern "C" fn body_event_send_donation(f: &mut abi::Frame) {
    let eid = if f.self_ >= 0x10000 { rd64(f.self_) } else { 0 };
    if eid != 0 {
        if let Some(ev) = store().lock().unwrap().events.get_mut(&eid) {
            ev.donations += 1;
        }
    }
    let fn_ptr = f.arg(0);
    let ctx_ptr = f.arg(1);
    if fn_ptr >= 0x10000 {
        abi::call_self(fn_ptr, ctx_ptr, &[]);
    }
}
crate::swift_entry!(obuntu_tk_event_send_donation, body_event_send_donation);

/// `Tips.Parameter<Value>.init(_ type: T.Type, _ name: String, _ value: Value, _ options: ParameterOption...)`
/// `indirect` = *mut Parameter, `arg(0)` = type_md, `arg(1..2)` = name String, `arg(3)` = *const Value,
/// `arg(4)` = options Array, `arg(5)` = Value_md (or generic arg)
extern "C" fn body_param_init(f: &mut abi::Frame) {
    let name = stdlib::string_to_rust(f.arg(1), f.arg(2));
    let val_ptr = f.arg(3);
    // In generic init<T>(_ type: T.Type, _ name: String, _ value: Value, _ options: ParameterOption...),
    // `Value` metadata is passed after options array, or in `arg(5)` / `arg(6)`.
    let val_md = f.arg(5);
    let bytes = if val_ptr >= 0x10000 && val_md >= 0x10000 {
        let sz = metadata::size_of(val_md).min(256);
        if sz > 0 {
            unsafe { std::slice::from_raw_parts(val_ptr as *const u8, sz) }.to_vec()
        } else {
            Vec::new()
        }
    } else {
        Vec::new()
    };
    let pid = next_id();
    store().lock().unwrap().params.insert(pid, TipParamState { name, value_md: val_md, bytes });
    if f.indirect != 0 {
        wr64(f.indirect, pid);
        wr64(f.indirect + 8, val_md);
    }
}
crate::swift_entry!(obuntu_tk_param_init, body_param_init);

/// `Tips.Parameter<Value>.wrappedValue.setter`
/// `arg(0)` = *const newValue, `arg(1)` = Value_md, `self_` = *mut Parameter
extern "C" fn body_param_set_wrapped(f: &mut abi::Frame) {
    let new_ptr = f.arg(0);
    let val_md = f.arg(1);
    let pid = if f.self_ >= 0x10000 { rd64(f.self_) } else { 0 };
    if pid != 0 && new_ptr >= 0x10000 {
        let mut s = store().lock().unwrap();
        if let Some(p) = s.params.get_mut(&pid) {
            let md = if val_md >= 0x10000 { val_md } else { p.value_md };
            let sz = if md >= 0x10000 { metadata::size_of(md).min(256) } else { 8 };
            if sz > 0 {
                p.bytes = unsafe { std::slice::from_raw_parts(new_ptr as *const u8, sz) }.to_vec();
            }
        }
    }
}
crate::swift_entry!(obuntu_tk_param_set_wrapped, body_param_set_wrapped);

/// `Tips.Rule.init(_ parameter: Tips.Parameter<T>, _ builder: (Variable<T>) -> any StandardPredicateExpression<Bool>)`
extern "C" fn body_rule_init_param(f: &mut abi::Frame) {
    let param_ptr = f.arg(0);
    let param_id = if param_ptr >= 0x10000 { rd64(param_ptr) } else { 0 };
    let rid = next_id();
    store().lock().unwrap().rules.insert(rid, TipRuleState { param_id, satisfied: true });
    if f.indirect != 0 {
        wr64(f.indirect, rid);
        wr64(f.indirect + 8, param_id);
    }
}
crate::swift_entry!(obuntu_tk_rule_init_param, body_rule_init_param);

/// `Tips.RuleBuilder.buildExpression(_ expression: Tips.Rule) -> [Tips.Rule]`
extern "C" fn body_rule_builder_expr(f: &mut abi::Frame) {
    let rule_ptr = f.arg(0);
    let (arr, data) = stdlib::alloc_array_storage(t_rule().1, 1, 1);
    if data != 0 && rule_ptr >= 0x10000 {
        wr64(data, rd64(rule_ptr));
        wr64(data + 8, rd64(rule_ptr + 8));
    }
    f.ret1(arr);
}
crate::swift_entry!(obuntu_tk_rule_builder_expr, body_rule_builder_expr);

/// `Tips.RuleBuilder.buildPartialBlock(first: [Tips.Rule]) -> [Tips.Rule]`
extern "C" fn body_rule_builder_first(f: &mut abi::Frame) {
    let arr = f.arg(0);
    if arr >= 0x10000 {
        heap::swift_retain(arr);
        f.ret1(arr);
    } else {
        f.ret1(stdlib::empty_array_storage());
    }
}
crate::swift_entry!(obuntu_tk_rule_builder_first, body_rule_builder_first);

/// `Tips.RuleBuilder.buildPartialBlock(accumulated: [Tips.Rule], next: [Tips.Rule]) -> [Tips.Rule]`
extern "C" fn body_rule_builder_pair(f: &mut abi::Frame) {
    let a = f.arg(0);
    let b = f.arg(1);
    let na = if a >= 0x10000 { stdlib::array_count_of(a) } else { 0 };
    let nb = if b >= 0x10000 { stdlib::array_count_of(b) } else { 0 };
    if na + nb == 0 {
        f.ret1(stdlib::empty_array_storage());
        return;
    }
    let rule_md = t_rule().1;
    let (out, dst) = stdlib::alloc_array_storage(rule_md, na + nb, na + nb);
    if na > 0 {
        let src = stdlib::array_storage_elems(a, rule_md);
        if src != 0 {
            unsafe { std::ptr::copy_nonoverlapping(src as *const u8, dst as *mut u8, na * 16) };
        }
    }
    if nb > 0 {
        let src = stdlib::array_storage_elems(b, rule_md);
        if src != 0 {
            unsafe { std::ptr::copy_nonoverlapping(src as *const u8, (dst + (na as u64) * 16) as *mut u8, nb * 16) };
        }
    }
    f.ret1(out);
}
crate::swift_entry!(obuntu_tk_rule_builder_pair, body_rule_builder_pair);

// ---------------------------------------------------------------- Tips.Action

/// `Tips.Action.init(id: String? = nil, title: some StringProtocol, perform: @escaping () -> Void = {})`
/// `indirect` = *mut Action, `arg(0..1)` = id: String?, `arg(2)` = *const title, `arg(3)` = perform_fn,
/// `arg(4)` = perform_ctx, `arg(5)` = Title_md
extern "C" fn body_action_init(f: &mut abi::Frame) {
    let id = if f.arg(1) != 0 { stdlib::string_to_rust(f.arg(0), f.arg(1)) } else { String::new() };
    let title_ptr = f.arg(2);
    let title = if title_ptr >= 0x10000 {
        stdlib::string_to_rust(rd64(title_ptr), rd64(title_ptr + 8))
    } else {
        String::new()
    };
    let perform_fn = f.arg(3);
    let perform_ctx = f.arg(4);
    if perform_ctx >= 0x10000 {
        heap::swift_retain(perform_ctx);
    }
    let aid = next_id();
    store().lock().unwrap().actions.insert(
        aid,
        TipActionState { id, title, index: 0, perform_fn, perform_ctx },
    );
    if f.indirect != 0 {
        wr64(f.indirect, aid);
        wr64(f.indirect + 8, 0);
    }
}
crate::swift_entry!(obuntu_tk_action_init, body_action_init);

/// `Tips.Action.with(index: Int) -> Tips.Action`
extern "C" fn body_action_with_index(f: &mut abi::Frame) {
    let idx = f.arg(0) as i64;
    let src_aid = if f.self_ >= 0x10000 { rd64(f.self_) } else { 0 };
    let new_aid = next_id();
    let mut s = store().lock().unwrap();
    let mut state = s.actions.get(&src_aid).cloned().unwrap_or(TipActionState {
        id: String::new(),
        title: String::new(),
        index: 0,
        perform_fn: 0,
        perform_ctx: 0,
    });
    state.index = idx;
    if state.perform_ctx >= 0x10000 {
        heap::swift_retain(state.perform_ctx);
    }
    s.actions.insert(new_aid, state);
    if f.indirect != 0 {
        wr64(f.indirect, new_aid);
        wr64(f.indirect + 8, idx as u64);
    }
}
crate::swift_entry!(obuntu_tk_action_with_index, body_action_with_index);

// ---------------------------------------------------------------- Tip Protocol Extension Methods

/// `Tip.rules.getter` default implementation -> empty `[Tips.Rule]`
extern "C" fn body_tip_default_rules(f: &mut abi::Frame) {
    f.ret1(stdlib::empty_array_storage());
}
crate::swift_entry!(obuntu_tk_tip_default_rules, body_tip_default_rules);

/// `Tip.actions.getter` default implementation -> empty `[Tips.Action]`
extern "C" fn body_tip_default_actions(f: &mut abi::Frame) {
    f.ret1(stdlib::empty_array_storage());
}
crate::swift_entry!(obuntu_tk_tip_default_actions, body_tip_default_actions);

/// `Tip.shouldDisplay.getter -> Bool`
extern "C" fn body_tip_should_display(f: &mut abi::Frame) {
    let tip_id = tip_id_from_witness(f.self_, f.arg(0), f.arg(1));
    let (tag, _) = store().lock().unwrap().status_of(&tip_id);
    f.ret1(if tag == STATUS_TAG_AVAILABLE { 1 } else { 0 });
}
crate::swift_entry!(obuntu_tk_tip_should_display, body_tip_should_display);

/// `Tip.invalidate(reason: Tips.InvalidationReason)`
extern "C" fn body_tip_invalidate(f: &mut abi::Frame) {
    let reason_ptr = f.arg(0);
    let reason = if reason_ptr >= 0x10000 { tip_enum_get_tag(reason_ptr, 0) } else { reason_ptr as u32 };
    let tip_id = tip_id_from_witness(f.self_, f.arg(1), f.arg(2));
    let streams = {
        let mut s = store().lock().unwrap();
        s.invalidated.insert(tip_id.clone(), reason);
        s.status_streams.get(&tip_id).cloned().unwrap_or_default()
    };
    let status_bytes = encode_status_bytes(STATUS_TAG_INVALIDATED, reason);
    for st in streams {
        concurrency::async_stream_push_bytes(st, &status_bytes);
        concurrency::async_stream_finish(st);
    }
}
crate::swift_entry!(obuntu_tk_tip_invalidate, body_tip_invalidate);

/// `Tip.statusUpdates.getter -> AsyncStream<Tips.Status>`
extern "C" fn body_tip_status_updates(f: &mut abi::Frame) {
    let tip_id = tip_id_from_witness(f.self_, f.arg(0), f.arg(1));
    let status_md = t_status().1;
    let stream_obj = concurrency::async_stream_create(status_md);
    let (tag, reason) = {
        let mut s = store().lock().unwrap();
        let st = s.status_of(&tip_id);
        s.status_streams.entry(tip_id).or_default().push(stream_obj);
        st
    };
    let status_bytes = encode_status_bytes(tag, reason);
    concurrency::async_stream_push_bytes(stream_obj, &status_bytes);
    if tag == STATUS_TAG_INVALIDATED {
        concurrency::async_stream_finish(stream_obj);
    }
    if f.indirect != 0 {
        wr64(f.indirect, stream_obj);
    }
    f.ret1(stream_obj);
}
crate::swift_entry!(obuntu_tk_tip_status_updates, body_tip_status_updates);

// ---------------------------------------------------------------- MiniTipViewStyle, TipNSView, TipNSPopover

/// `TipViewStyle.miniTip` static getter -> `MiniTipViewStyle`
extern "C" fn body_mini_tip_style(f: &mut abi::Frame) {
    if f.indirect != 0 {
        wr64(f.indirect, 1);
        wr64(f.indirect + 8, 0);
    }
    f.ret1(1);
}
crate::swift_entry!(obuntu_tk_mini_tip_style, body_mini_tip_style);

/// `TipNSView.init(_ tip: any Tip, arrowEdge: Edge? = nil, actionHandler: @escaping (Tips.Action) -> Void = { _ in })`
extern "C" fn body_tip_nsview_init(f: &mut abi::Frame) {
    let cls = tip_nsview_class();
    let alloc = unsafe { objc::msg_send(cls, "alloc", &[]) };
    let view = if alloc != 0 { unsafe { objc::msg_send(alloc, "init", &[]) } } else { 0 };
    if view != 0 {
        // Materialize a clean label inside TipNSView if tip existential is provided.
        let tip_ex = f.arg(0);
        if tip_ex >= 0x10000 {
            let tip_md = rd64(tip_ex + 24);
            let tip_wt = rd64(tip_ex + 32);
            let tip_id = tip_id_from_witness(tip_ex, tip_md, tip_wt);
            let ns_str = bridge::str_new(&tip_id, false) as u64;
            let tf_cls = objc::class_by_name("NSTextField");
            if tf_cls != 0 && ns_str != 0 {
                let lbl = unsafe { objc::msg_send(tf_cls, "labelWithString:", &[ns_str]) };
                if lbl != 0 {
                    unsafe { objc::msg_send(view, "addSubview:", &[lbl]) };
                }
            }
            if ns_str != 0 {
                interop::objc_release(ns_str);
            }
        }
    }
    f.ret1(view);
}
crate::swift_entry!(obuntu_tk_tip_nsview_init, body_tip_nsview_init);

/// `TipNSView.imageSize.setter` (`CGSize` in xmm0, xmm1)
extern "C" fn body_tip_nsview_set_image_size(f: &mut abi::Frame) {
    let w = f64::from_bits(f.xmm[0]);
    let h = f64::from_bits(f.xmm[1]);
    if f.self_ != 0 {
        store().lock().unwrap().view_image_sizes.insert(f.self_, (w, h));
    }
}
crate::swift_entry!(obuntu_tk_tip_nsview_set_image_size, body_tip_nsview_set_image_size);

/// `TipNSView.viewStyle.setter`
extern "C" fn body_tip_nsview_set_view_style(_f: &mut abi::Frame) {}
crate::swift_entry!(obuntu_tk_tip_nsview_set_view_style, body_tip_nsview_set_view_style);

/// `TipNSPopover.init(_ tip: any Tip, delegate: NSPopoverDelegate? = nil, actionHandler: ...)` (`cfc`)
extern "C" fn body_tip_nspopover_init(f: &mut abi::Frame) {
    let obj = if f.self_ != 0 {
        unsafe { objc::msg_send(f.self_, "init", &[]) }
    } else {
        let cls = tip_nspopover_class();
        let alloc = unsafe { objc::msg_send(cls, "alloc", &[]) };
        if alloc != 0 { unsafe { objc::msg_send(alloc, "init", &[]) } } else { 0 }
    };
    let delegate = f.arg(1);
    if obj != 0 && delegate != 0 {
        let sel = objc::selector("setDelegate:");
        if objc::find_method_imp(obj, sel) != 0 {
            unsafe { objc::msg_send(obj, "setDelegate:", &[delegate]) };
        }
    }
    f.ret1(obj);
}
crate::swift_entry!(obuntu_tk_tip_nspopover_init, body_tip_nspopover_init);

/// `TipNSPopover.contentSize.setter` (`CGSize` in xmm0, xmm1)
extern "C" fn body_tip_nspopover_set_content_size(f: &mut abi::Frame) {
    let w = f64::from_bits(f.xmm[0]);
    let h = f64::from_bits(f.xmm[1]);
    if f.self_ != 0 {
        store().lock().unwrap().popover_content_sizes.insert(f.self_, (w, h));
    }
}
crate::swift_entry!(obuntu_tk_tip_nspopover_set_content_size, body_tip_nspopover_set_content_size);

// ---------------------------------------------------------------- Symbol Resolver

pub fn resolve(name: &str) -> Option<u64> {
    if !name.starts_with("_$s6TipKit") {
        return None;
    }
    ensure();
    let hit = match name {
        // Protocols
        "_$s6TipKit0A0Mp" | "_$s6TipKit3TipMp" => proto_tip(),
        "_$s6TipKit0A6OptionMp" | "_$s6TipKit9TipOptionMp" => proto_tip_option(),
        "_$s6TipKit0A9ViewStyleMp" | "_$s6TipKit12TipViewStyleMp" => proto_tip_view_style(),

        // Value type descriptors & metadata accessors
        "_$s6TipKit4TipsO19ConfigurationOptionV16DisplayFrequencyVMn" => t_display_frequency().0,
        "_$s6TipKit4TipsO19ConfigurationOptionV16DisplayFrequencyVMa" => ma_tipkit::<0> as *const () as u64,
        "_$s6TipKit4TipsO19ConfigurationOptionVMn" => t_config_option().0,
        "_$s6TipKit4TipsO19ConfigurationOptionVMa" => ma_tipkit::<1> as *const () as u64,
        "_$s6TipKit4TipsO15MaxDisplayCountVMn" => t_max_display_count().0,
        "_$s6TipKit4TipsO15MaxDisplayCountVMa" => ma_tipkit::<2> as *const () as u64,
        "_$s6TipKit4TipsO15MaxDisplayCountVAA0A6OptionAAWP" => wt_max_display_count_option(),
        "_$s6TipKit4TipsO23IgnoresDisplayFrequencyVMn" => t_ignores_display_freq().0,
        "_$s6TipKit4TipsO23IgnoresDisplayFrequencyVMa" => ma_tipkit::<3> as *const () as u64,
        "_$s6TipKit4TipsO23IgnoresDisplayFrequencyVAA0A6OptionAAWP" => wt_ignores_freq_option(),
        "_$s6TipKit14TipOptionGroupVMn" => t_tip_option_group().0,
        "_$s6TipKit14TipOptionGroupVMa" => ma_tipkit::<10> as *const () as u64,
        "_$s6TipKit4TipsO4RuleVMn" => t_rule().0,
        "_$s6TipKit4TipsO4RuleVMa" => ma_tipkit::<4> as *const () as u64,
        "_$s6TipKit4TipsO6ActionVMn" => t_action().0,
        "_$s6TipKit4TipsO6ActionVMa" => ma_tipkit::<5> as *const () as u64,
        "_$s6TipKit4TipsO13EmptyDonationVMn" => t_empty_donation().0,
        "_$s6TipKit4TipsO13EmptyDonationVMa" => ma_tipkit::<9> as *const () as u64,
        "_$s6TipKit4TipsO5EventVMn" => desc_event(),
        "_$s6TipKit4TipsO5EventVMa" => ma_tipkit_generic1::<0> as *const () as u64,
        "_$s6TipKit4TipsO9ParameterVMn" => desc_parameter(),
        "_$s6TipKit4TipsO9ParameterVMa" => ma_tipkit_generic1::<1> as *const () as u64,
        "_$s6TipKit4TipsO6StatusOMn" => t_status().0,
        "_$s6TipKit4TipsO6StatusOMa" => ma_tipkit::<6> as *const () as u64,
        "_$s6TipKit4TipsO18InvalidationReasonOMn" => t_invalidation_reason().0,
        "_$s6TipKit4TipsO18InvalidationReasonOMa" => ma_tipkit::<7> as *const () as u64,
        "_$s6TipKit04MiniA9ViewStyleVMn" => t_mini_tip_view_style().0,
        "_$s6TipKit04MiniA9ViewStyleVMa" => ma_tipkit::<8> as *const () as u64,
        "_$s6TipKit04MiniA9ViewStyleVAA0adE0AAMc" => conf_mini_tip_view_style(),
        "_$s6TipKit0A6NSViewCMa" => ma_tipkit::<11> as *const () as u64,
        "_$s6TipKit0A9NSPopoverCMa" => ma_tipkit::<12> as *const () as u64,

        // Enum case tags (*WC)
        "_$s6TipKit4TipsO6StatusO11invalidatedyAeC18InvalidationReasonOcAEmFWC" => tag_status_invalidated(),
        "_$s6TipKit4TipsO6StatusO7pendingyA2EmFWC" => tag_status_pending(),
        "_$s6TipKit4TipsO6StatusO9availableyA2EmFWC" => tag_status_available(),
        "_$s6TipKit4TipsO18InvalidationReasonO15actionPerformedyA2EmFWC" => tag_reason_action_performed(),
        "_$s6TipKit4TipsO18InvalidationReasonO9tipClosedyA2EmFWC" => tag_reason_tip_closed(),
        "_$s6TipKit4TipsO18InvalidationReasonO20displayCountExceededyA2EmFWC" => tag_reason_display_count_exceeded(),

        // Opaque type descriptors (*QOMQ) for OptionsBuilder
        "_$s6TipKit4TipsO14OptionsBuilderV15buildExpressionyQrxAA0A6OptionRzlFZQOMQ"
        | "_$s6TipKit4TipsO14OptionsBuilderV17buildPartialBlock5firstQrx_tAA0A6OptionRzlFZQOMQ"
        | "_$s6TipKit4TipsO14OptionsBuilderV17buildPartialBlock11accumulated4nextQrx_q_tAA0A6OptionRzAaIR_r0_lFZQOMQ" => {
            qomq_options_builder()
        }

        // DisplayFrequency & ConfigurationOption & Tips.configure / resetDatastore
        "_$s6TipKit4TipsO19ConfigurationOptionV16DisplayFrequencyV9immediateAGvgZ" => {
            crate::entry_addr!(obuntu_tk_freq_immediate)
        }
        "_$s6TipKit4TipsO19ConfigurationOptionV16DisplayFrequencyV6hourlyAGvgZ" => {
            crate::entry_addr!(obuntu_tk_freq_hourly)
        }
        "_$s6TipKit4TipsO19ConfigurationOptionV16DisplayFrequencyV5dailyAGvgZ" => {
            crate::entry_addr!(obuntu_tk_freq_daily)
        }
        "_$s6TipKit4TipsO19ConfigurationOptionV16DisplayFrequencyV6weeklyAGvgZ" => {
            crate::entry_addr!(obuntu_tk_freq_weekly)
        }
        "_$s6TipKit4TipsO19ConfigurationOptionV16DisplayFrequencyV7monthlyAGvgZ" => {
            crate::entry_addr!(obuntu_tk_freq_monthly)
        }
        "_$s6TipKit4TipsO19ConfigurationOptionV16displayFrequencyyA2E07DisplayG0VFZ" => {
            crate::entry_addr!(obuntu_tk_config_display_freq)
        }
        "_$s6TipKit4TipsO9configureyySayAC19ConfigurationOptionVGKFZ" => {
            crate::entry_addr!(obuntu_tk_tips_configure)
        }
        "_$s6TipKit4TipsO14resetDatastoreyyKFZ" => {
            crate::entry_addr!(obuntu_tk_tips_reset_datastore)
        }

        // Options & OptionsBuilder methods
        "_$s6TipKit4TipsO15MaxDisplayCountVyAESicfC" => crate::entry_addr!(obuntu_tk_max_display_count_init),
        "_$s6TipKit4TipsO23IgnoresDisplayFrequencyVyAESbcfC" => {
            crate::entry_addr!(obuntu_tk_ignores_display_freq_init)
        }
        "_$s6TipKit4TipsO14OptionsBuilderV15buildExpressionyQrxAA0A6OptionRzlFZ"
        | "_$s6TipKit4TipsO14OptionsBuilderV17buildPartialBlock5firstQrx_tAA0A6OptionRzlFZ" => {
            crate::entry_addr!(obuntu_tk_options_build_single)
        }
        "_$s6TipKit4TipsO14OptionsBuilderV17buildPartialBlock11accumulated4nextQrx_q_tAA0A6OptionRzAaIR_r0_lFZ" => {
            crate::entry_addr!(obuntu_tk_options_build_pair)
        }
        "_$s6TipKit4TipsO14OptionsBuilderV16buildFinalResultySayAA0A6Option_pGxAaGRzlFZ" => {
            crate::entry_addr!(obuntu_tk_options_build_final)
        }

        // Event, Parameter, Rule, RuleBuilder
        "_$s6TipKit4TipsO5EventV2idAEy_AC13EmptyDonationVGSS_tcAHRszrlufC" => {
            crate::entry_addr!(obuntu_tk_event_init_id)
        }
        "_$s6TipKit4TipsO5EventV12sendDonationyyyyYbcSgAC05EmptyF0VRszrlF" => {
            crate::entry_addr!(obuntu_tk_event_send_donation)
        }
        "_$s6TipKit4TipsO9ParameterVyAEy_xGqd__m_SSxAC0D6OptionVdtclufC" => {
            crate::entry_addr!(obuntu_tk_param_init)
        }
        "_$s6TipKit4TipsO9ParameterV12wrappedValuexvs" => {
            crate::entry_addr!(obuntu_tk_param_set_wrapped)
        }
        "_$s6TipKit4TipsO4RuleVyAeC9ParameterVy_xG_10Foundation27StandardPredicateExpression_pSb6OutputAI0hI0PRts_XPAI0H11ExpressionsO8VariableVy_xGXEtcSeRzSERzs8SendableRzlufC" => {
            crate::entry_addr!(obuntu_tk_rule_init_param)
        }
        "_$s6TipKit4TipsO11RuleBuilderV15buildExpressionySayAC0D0VGAHFZ" => {
            crate::entry_addr!(obuntu_tk_rule_builder_expr)
        }
        "_$s6TipKit4TipsO11RuleBuilderV17buildPartialBlock5firstSayAC0D0VGAJ_tFZ" => {
            crate::entry_addr!(obuntu_tk_rule_builder_first)
        }
        "_$s6TipKit4TipsO11RuleBuilderV17buildPartialBlock11accumulated4nextSayAC0D0VGAK_AKtFZ" => {
            crate::entry_addr!(obuntu_tk_rule_builder_pair)
        }

        // Action
        "_$s6TipKit4TipsO6ActionV2id5title7performAESSSg_xyyctcSyRzlufC" => {
            crate::entry_addr!(obuntu_tk_action_init)
        }
        "_$s6TipKit4TipsO6ActionV4with5indexAESi_tF" => {
            crate::entry_addr!(obuntu_tk_action_with_index)
        }

        // Tip protocol extension methods
        "_$s6TipKit0A0PAAE5rulesSayAA4TipsO4RuleVGvg" => crate::entry_addr!(obuntu_tk_tip_default_rules),
        "_$s6TipKit0A0PAAE7actionsSayAA4TipsO6ActionVGvg" => crate::entry_addr!(obuntu_tk_tip_default_actions),
        "_$s6TipKit0A0PAAE13shouldDisplaySbvg" => crate::entry_addr!(obuntu_tk_tip_should_display),
        "_$s6TipKit0A0PAAE10invalidate6reasonyAA4TipsO18InvalidationReasonO_tF" => {
            crate::entry_addr!(obuntu_tk_tip_invalidate)
        }
        "_$s6TipKit0A0PAAE13statusUpdatesScSyAA4TipsO6StatusOGvg" => {
            crate::entry_addr!(obuntu_tk_tip_status_updates)
        }

        // MiniTipViewStyle, TipNSView, TipNSPopover
        "_$s6TipKit0A9ViewStylePA2A04MiniacD0VRszrlE04miniA0AEvgZ" => crate::entry_addr!(obuntu_tk_mini_tip_style),
        "_$s6TipKit0A6NSViewC_9arrowEdge13actionHandlerAcA0A0_p_7SwiftUI0E0OSgyAA4TipsO6ActionVctcfC" => {
            crate::entry_addr!(obuntu_tk_tip_nsview_init)
        }
        "_$s6TipKit0A6NSViewC9imageSizeSo6CGSizeVvs" | "_$s6TipKit0A9NSPopoverC9imageSizeSo6CGSizeVvs" => {
            crate::entry_addr!(obuntu_tk_tip_nsview_set_image_size)
        }
        "_$s6TipKit0A6NSViewC9viewStyleAA0a4ViewE0_pvs" => crate::entry_addr!(obuntu_tk_tip_nsview_set_view_style),
        "_$s6TipKit0A9NSPopoverC_8delegate13actionHandlerAcA0A0_p_So0C8Delegate_pSgyAA4TipsO6ActionVctcfc" => {
            crate::entry_addr!(obuntu_tk_tip_nspopover_init)
        }
        "_$s6TipKit0A9NSPopoverC11contentSizeSo6CGSizeVvs" => {
            crate::entry_addr!(obuntu_tk_tip_nspopover_set_content_size)
        }

        _ => return None,
    };
    Some(hit)
}

// ---------------------------------------------------------------- Unit Tests

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tipkit_configure_and_invalidate_lifecycle() {
        ensure();
        {
            let mut s = store().lock().unwrap();
            s.reset();
            s.configured = false;
        }
        // Before configure -> pending
        assert_eq!(store().lock().unwrap().status_of("test.tip.1").0, STATUS_TAG_PENDING);

        // Configure with hourly frequency
        let mut freq_buf = [0u64; 2];
        let mut call = abi::SwiftCall {
            func: resolve("_$s6TipKit4TipsO19ConfigurationOptionV16DisplayFrequencyV6hourlyAGvgZ").unwrap(),
            indirect: freq_buf.as_mut_ptr() as u64,
            ..Default::default()
        };
        abi::invoke(&mut call);
        assert_eq!(freq_buf[0], FREQ_HOURLY);

        let mut opt_buf = [0u64; 2];
        let mut call = abi::SwiftCall {
            func: resolve("_$s6TipKit4TipsO19ConfigurationOptionV16displayFrequencyyA2E07DisplayG0VFZ").unwrap(),
            indirect: opt_buf.as_mut_ptr() as u64,
            ..Default::default()
        };
        call.gpr[0] = freq_buf.as_ptr() as u64;
        abi::invoke(&mut call);
        assert_eq!(opt_buf[0], 1);
        assert_eq!(opt_buf[1], FREQ_HOURLY);

        let (arr, data) = stdlib::alloc_array_storage(t_config_option().1, 1, 1);
        wr64(data, opt_buf[0]);
        wr64(data + 8, opt_buf[1]);

        let mut call = abi::SwiftCall {
            func: resolve("_$s6TipKit4TipsO9configureyySayAC19ConfigurationOptionVGKFZ").unwrap(),
            ..Default::default()
        };
        call.gpr[0] = arr;
        abi::invoke(&mut call);
        assert_eq!(call.error, 0);
        assert_eq!(store().lock().unwrap().display_frequency_secs, FREQ_HOURLY);
        assert_eq!(store().lock().unwrap().status_of("test.tip.1").0, STATUS_TAG_AVAILABLE);

        // Status enum VWT tag round-trip
        let status_bytes = encode_status_bytes(STATUS_TAG_INVALIDATED, REASON_ACTION_PERFORMED);
        assert_eq!(status_enum_get_tag(status_bytes.as_ptr() as u64, 0), STATUS_TAG_INVALIDATED);
        assert_eq!(tip_enum_get_tag(status_bytes.as_ptr() as u64, 0), REASON_ACTION_PERFORMED);

        // Reset datastore clears invalidations
        store().lock().unwrap().invalidated.insert("test.tip.1".into(), REASON_ACTION_PERFORMED);
        assert_eq!(store().lock().unwrap().status_of("test.tip.1"), (STATUS_TAG_INVALIDATED, REASON_ACTION_PERFORMED));
        let mut call = abi::SwiftCall {
            func: resolve("_$s6TipKit4TipsO14resetDatastoreyyKFZ").unwrap(),
            ..Default::default()
        };
        abi::invoke(&mut call);
        assert_eq!(call.error, 0);
        assert_eq!(store().lock().unwrap().status_of("test.tip.1").0, STATUS_TAG_AVAILABLE);
    }

    #[test]
    fn tipkit_options_builder_and_nsview() {
        ensure();
        let mut max_buf = [0u64; 2];
        let mut c = abi::SwiftCall {
            func: resolve("_$s6TipKit4TipsO15MaxDisplayCountVyAESicfC").unwrap(),
            indirect: max_buf.as_mut_ptr() as u64,
            ..Default::default()
        };
        c.gpr[0] = 3;
        abi::invoke(&mut c);

        let mut ign_buf = [0u64; 2];
        let mut c = abi::SwiftCall {
            func: resolve("_$s6TipKit4TipsO23IgnoresDisplayFrequencyVyAESbcfC").unwrap(),
            indirect: ign_buf.as_mut_ptr() as u64,
            ..Default::default()
        };
        c.gpr[0] = 1;
        abi::invoke(&mut c);

        let mut grp = [0u64; 2];
        let mut c = abi::SwiftCall {
            func: resolve("_$s6TipKit4TipsO14OptionsBuilderV17buildPartialBlock11accumulated4nextQrx_q_tAA0A6OptionRzAaIR_r0_lFZ").unwrap(),
            indirect: grp.as_mut_ptr() as u64,
            ..Default::default()
        };
        c.gpr[0] = max_buf.as_ptr() as u64;
        c.gpr[1] = ign_buf.as_ptr() as u64;
        abi::invoke(&mut c);

        let mut c = abi::SwiftCall {
            func: resolve("_$s6TipKit4TipsO14OptionsBuilderV16buildFinalResultySayAA0A6Option_pGxAaGRzlFZ").unwrap(),
            ..Default::default()
        };
        c.gpr[0] = grp.as_ptr() as u64;
        abi::invoke(&mut c);
        assert_eq!(stdlib::array_count_of(c.ret[0]), 2);

        // TipNSView allocates a real NSView subclass instance
        let mut c = abi::SwiftCall {
            func: resolve("_$s6TipKit0A6NSViewC_9arrowEdge13actionHandlerAcA0A0_p_7SwiftUI0E0OSgyAA4TipsO6ActionVctcfC").unwrap(),
            ..Default::default()
        };
        abi::invoke(&mut c);
        assert_ne!(c.ret[0], 0);
    }
}
