//! Comprehensive Objective-C class implementations for Foundation, AppKit, Metal/MPS/MTK,
//! CoreML, AVFoundation, AuthenticationServices, SecurityInterface, VideoToolbox, WebKit,
//! PDFKit, Photos, MapKit, CoreLocation, QuickLook, SpriteKit, MetricKit, and NaturalLanguage.

#![allow(non_snake_case, dead_code)]

use crate::frameworks::corefoundation::cf::{self, bridge, CFTypeRef};
use crate::frameworks::coregraphics::cg::geom::{CGPoint, CGRect, CGSize};
use crate::frameworks::objc;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

fn add(cls: u64, sel: &str, f: *const (), types: &str, class_method: bool) {
    objc::add_method(cls, sel, f as u64, types, class_method);
}

fn def(name: &str, super_name: &str) -> u64 {
    let sup = if super_name.is_empty() { 0 } else { objc::class_by_name(super_name) };
    let existing = objc::class_by_name(name);
    if existing != 0 {
        return existing;
    }
    objc::define_class(name, sup, 0)
}

unsafe extern "C" fn ret_self(this: u64, _: u64) -> u64 { this }
unsafe extern "C" fn ret_self1(this: u64, _: u64, _: u64) -> u64 { this }
unsafe extern "C" fn ret_self2(this: u64, _: u64, _: u64, _: u64) -> u64 { this }
unsafe extern "C" fn ret_self3(this: u64, _: u64, _: u64, _: u64, _: u64) -> u64 { this }
unsafe extern "C" fn ret_zero(_: u64, _: u64) -> u64 { 0 }
unsafe extern "C" fn ret_one(_: u64, _: u64) -> u64 { 1 }
unsafe extern "C" fn ret_zero_f64(_: u64, _: u64) -> f64 { 0.0 }
unsafe extern "C" fn ret_one_f64(_: u64, _: u64) -> f64 { 1.0 }
unsafe extern "C" fn noop(_: u64, _: u64) {}
unsafe extern "C" fn noop1(_: u64, _: u64, _: u64) {}
unsafe extern "C" fn noop2(_: u64, _: u64, _: u64, _: u64) {}
unsafe extern "C" fn noop3(_: u64, _: u64, _: u64, _: u64, _: u64) {}
unsafe extern "C" fn cls_new(cls: u64, _: u64) -> u64 {
    let inst = objc::msg_send(cls, "alloc", &[]);
    let init = objc::msg_send(inst, "init", &[]);
    objc::push_autorelease(init)
}
unsafe extern "C" fn empty_str(_: u64, _: u64) -> u64 {
    objc::push_autorelease(bridge::str_new("", false) as u64)
}
unsafe extern "C" fn empty_arr(_: u64, _: u64) -> u64 {
    objc::push_autorelease(bridge::arr_new(&[], false) as u64)
}
unsafe extern "C" fn empty_dict(_: u64, _: u64) -> u64 {
    objc::push_autorelease(bridge::dict_new(false) as u64)
}
unsafe extern "C" fn empty_data(_: u64, _: u64) -> u64 {
    objc::push_autorelease(bridge::data_new(&[], false) as u64)
}

// Generic per-instance key-value property store (for real getters/setters across ObjC classes).
static PROPS: OnceLock<Mutex<HashMap<(u64, String), u64>>> = OnceLock::new();
fn props() -> &'static Mutex<HashMap<(u64, String), u64>> {
    PROPS.get_or_init(|| Mutex::new(HashMap::new()))
}
fn prop_set(this: u64, key: &str, val: u64) {
    props().lock().unwrap_or_else(|e| e.into_inner()).insert((this, key.to_string()), val);
}
fn prop_get(this: u64, key: &str) -> u64 {
    props().lock().unwrap_or_else(|e| e.into_inner()).get(&(this, key.to_string())).copied().unwrap_or(0)
}
fn prop_set_obj(this: u64, key: &str, val: u64) {
    if val != 0 { objc::retain_object(val); }
    let old = props().lock().unwrap_or_else(|e| e.into_inner()).insert((this, key.to_string()), val).unwrap_or(0);
    if old != 0 { objc::release_object(old); }
}

// --- Real Foundation Formatters & Value Classes ---

unsafe extern "C" fn fmt_byte_count(_: u64, _: u64, bytes: i64) -> u64 {
    let b = bytes as f64;
    let s = if b.abs() >= 1e9 {
        format!("{:.1} GB", b / 1e9)
    } else if b.abs() >= 1e6 {
        format!("{:.1} MB", b / 1e6)
    } else if b.abs() >= 1e3 {
        format!("{:.1} KB", b / 1e3)
    } else {
        format!("{bytes} bytes")
    };
    objc::push_autorelease(bridge::str_new(&s, false) as u64)
}
unsafe extern "C" fn fmt_byte_count_cls(_: u64, _: u64, bytes: i64, _style: i64) -> u64 {
    fmt_byte_count(0, 0, bytes)
}
unsafe extern "C" fn fmt_duration(_: u64, _: u64, ti: f64) -> u64 {
    let secs = ti.round().max(0.0) as u64;
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    let text = if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") };
    objc::push_autorelease(bridge::str_new(&text, false) as u64)
}
unsafe extern "C" fn fmt_rel_time(_: u64, _: u64, ti: f64) -> u64 {
    let secs = ti.round() as i64;
    let text = if secs.abs() < 60 {
        "now".to_string()
    } else if secs < 0 {
        format!("{}m ago", (-secs) / 60)
    } else {
        format!("in {}m", secs / 60)
    };
    objc::push_autorelease(bridge::str_new(&text, false) as u64)
}
unsafe extern "C" fn fmt_list_items(_: u64, _: u64, arr: u64) -> u64 {
    let vals = bridge::arr_values(arr as CFTypeRef);
    let parts: Vec<String> = vals.into_iter().filter_map(bridge::str_text).collect();
    objc::push_autorelease(bridge::str_new(&parts.join(", "), false) as u64)
}
unsafe extern "C" fn fmt_string_for_obj(_: u64, _: u64, obj: u64) -> u64 {
    if obj == 0 { return empty_str(0, 0); }
    objc::msg_send(obj, "description", &[])
}

// NSDateInterval
unsafe extern "C" fn date_interval_init_dur(this: u64, _: u64, start: u64, dur: f64) -> u64 {
    prop_set_obj(this, "startDate", start);
    prop_set(this, "duration", dur.to_bits());
    this
}
unsafe extern "C" fn date_interval_start(this: u64, _: u64) -> u64 { prop_get(this, "startDate") }
unsafe extern "C" fn date_interval_dur(this: u64, _: u64) -> f64 { f64::from_bits(prop_get(this, "duration")) }

// NSMeasurement / NSUnit
unsafe extern "C" fn meas_init(this: u64, _: u64, val: f64, unit: u64) -> u64 {
    prop_set(this, "value", val.to_bits());
    prop_set_obj(this, "unit", unit);
    this
}
unsafe extern "C" fn meas_val(this: u64, _: u64) -> f64 { f64::from_bits(prop_get(this, "value")) }
unsafe extern "C" fn meas_unit(this: u64, _: u64) -> u64 { prop_get(this, "unit") }
unsafe extern "C" fn unit_init(this: u64, _: u64, sym: u64) -> u64 { prop_set_obj(this, "symbol", sym); this }
unsafe extern "C" fn unit_sym(this: u64, _: u64) -> u64 {
    let s = prop_get(this, "symbol");
    if s != 0 { s } else { empty_str(0, 0) }
}
unsafe extern "C" fn unit_named(cls: u64, sym: &'static str) -> u64 {
    let inst = objc::msg_send(cls, "alloc", &[]);
    let s = bridge::str_immortal(sym) as u64;
    prop_set_obj(inst, "symbol", s);
    objc::push_autorelease(inst)
}
unsafe extern "C" fn unit_degrees(cls: u64, _: u64) -> u64 { unit_named(cls, "°") }
unsafe extern "C" fn unit_radians(cls: u64, _: u64) -> u64 { unit_named(cls, "rad") }
unsafe extern "C" fn unit_celsius(cls: u64, _: u64) -> u64 { unit_named(cls, "°C") }
unsafe extern "C" fn unit_fahrenheit(cls: u64, _: u64) -> u64 { unit_named(cls, "°F") }
unsafe extern "C" fn unit_kelvin(cls: u64, _: u64) -> u64 { unit_named(cls, "K") }

// NSPointerArray
static PTR_ARRAYS: OnceLock<Mutex<HashMap<u64, Vec<u64>>>> = OnceLock::new();
fn ptr_arrays() -> &'static Mutex<HashMap<u64, Vec<u64>>> {
    PTR_ARRAYS.get_or_init(|| Mutex::new(HashMap::new()))
}
unsafe extern "C" fn pa_add(this: u64, _: u64, p: u64) {
    ptr_arrays().lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().push(p);
}
unsafe extern "C" fn pa_count(this: u64, _: u64) -> usize {
    ptr_arrays().lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|v| v.len()).unwrap_or(0)
}
unsafe extern "C" fn pa_at(this: u64, _: u64, i: usize) -> u64 {
    ptr_arrays().lock().unwrap_or_else(|e| e.into_inner()).get(&this).and_then(|v| v.get(i).copied()).unwrap_or(0)
}
unsafe extern "C" fn pa_remove(this: u64, _: u64, i: usize) {
    if let Some(v) = ptr_arrays().lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) {
        if i < v.len() { v.remove(i); }
    }
}
unsafe extern "C" fn pa_compact(this: u64, _: u64) {
    if let Some(v) = ptr_arrays().lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) {
        v.retain(|&x| x != 0);
    }
}
unsafe extern "C" fn pa_all_objects(this: u64, _: u64) -> u64 {
    let items: Vec<CFTypeRef> = ptr_arrays().lock().unwrap_or_else(|e| e.into_inner())
        .get(&this).cloned().unwrap_or_default().into_iter().filter(|&x| x != 0).map(|x| x as CFTypeRef).collect();
    objc::push_autorelease(bridge::arr_new(&items, false) as u64)
}

// NSAlert / NSOpenPanel / NSSavePanel
unsafe extern "C" fn alert_set_msg(this: u64, _: u64, s: u64) { prop_set_obj(this, "messageText", s); }
unsafe extern "C" fn alert_get_msg(this: u64, _: u64) -> u64 { let v = prop_get(this, "messageText"); if v != 0 { v } else { empty_str(0, 0) } }
unsafe extern "C" fn alert_set_info(this: u64, _: u64, s: u64) { prop_set_obj(this, "informativeText", s); }
unsafe extern "C" fn alert_get_info(this: u64, _: u64) -> u64 { let v = prop_get(this, "informativeText"); if v != 0 { v } else { empty_str(0, 0) } }
unsafe extern "C" fn alert_run_modal(_: u64, _: u64) -> i64 { 1000 } // NSAlertFirstButtonReturn
unsafe extern "C" fn panel_run_modal(_: u64, _: u64) -> i64 { 0 }    // NSModalResponseCancel
unsafe extern "C" fn panel_begin_sheet(_: u64, _: u64, _win: u64, handler: u64) {
    if handler != 0 {
        let fp = unsafe { ((handler as *const u8).add(16) as *const u64).read_unaligned() };
        if fp != 0 {
            let f: extern "C" fn(u64, i64) = unsafe { std::mem::transmute(crate::rosetta::bridge::ensure_host_callable(fp)) };
            f(handler, 0);
        }
    }
}
unsafe extern "C" fn panel_set_url(this: u64, _: u64, u: u64) { prop_set_obj(this, "URL", u); }
unsafe extern "C" fn panel_get_url(this: u64, _: u64) -> u64 { prop_get(this, "URL") }

// NSTextView / NSTextStorage / NSLayoutManager / NSTextContainer
unsafe extern "C" fn tv_set_string(this: u64, _: u64, s: u64) { prop_set_obj(this, "string", s); }
unsafe extern "C" fn tv_get_string(this: u64, _: u64) -> u64 { let v = prop_get(this, "string"); if v != 0 { v } else { empty_str(0, 0) } }
unsafe extern "C" fn tv_text_storage(this: u64, _: u64) -> u64 {
    let mut ts = prop_get(this, "textStorage");
    if ts == 0 {
        ts = objc::msg_send(objc::class_by_name("NSTextStorage"), "new", &[]);
        prop_set_obj(this, "textStorage", ts);
    }
    ts
}
unsafe extern "C" fn tv_layout_mgr(this: u64, _: u64) -> u64 {
    let mut lm = prop_get(this, "layoutManager");
    if lm == 0 {
        lm = objc::msg_send(objc::class_by_name("NSLayoutManager"), "new", &[]);
        prop_set_obj(this, "layoutManager", lm);
    }
    lm
}
unsafe extern "C" fn tv_text_container(this: u64, _: u64) -> u64 {
    let mut tc = prop_get(this, "textContainer");
    if tc == 0 {
        tc = objc::msg_send(objc::class_by_name("NSTextContainer"), "new", &[]);
        prop_set_obj(this, "textContainer", tc);
    }
    tc
}
unsafe extern "C" fn lm_used_rect(_: u64, _: u64, _: u64) -> CGRect {
    CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 100.0, height: 20.0 } }
}

// MTKView
unsafe extern "C" fn mtk_set_dev(this: u64, _: u64, d: u64) { prop_set_obj(this, "device", d); }
unsafe extern "C" fn mtk_get_dev(this: u64, _: u64) -> u64 {
    let d = prop_get(this, "device");
    if d != 0 { d } else { crate::frameworks::metal::system_device() }
}
unsafe extern "C" fn mtk_set_del(this: u64, _: u64, d: u64) { prop_set(this, "delegate", d); }
unsafe extern "C" fn mtk_get_del(this: u64, _: u64) -> u64 { prop_get(this, "delegate") }
unsafe extern "C" fn mtk_drawable_size(this: u64, _: u64) -> CGSize {
    let w = f64::from_bits(prop_get(this, "dw"));
    let h = f64::from_bits(prop_get(this, "dh"));
    CGSize { width: if w > 0.0 { w } else { 800.0 }, height: if h > 0.0 { h } else { 600.0 } }
}
unsafe extern "C" fn mtk_set_drawable_size(this: u64, _: u64, sz: CGSize) {
    prop_set(this, "dw", sz.width.to_bits());
    prop_set(this, "dh", sz.height.to_bits());
}

// NSUndoManager
unsafe extern "C" fn undo_can(_: u64, _: u64) -> u8 { 0 }

// NSConstantFloatNumber
unsafe extern "C" fn const_float_val(this: u64, _: u64) -> f32 {
    if this == 0 { 0.0 } else { unsafe { *((this + 8) as *const f32) } }
}
unsafe extern "C" fn const_double_val(this: u64, _: u64) -> f64 { const_float_val(this, 0) as f64 }

// NSCachedURLResponse / NSURLProtectionSpace
unsafe extern "C" fn cached_resp_init(this: u64, _: u64, resp: u64, data: u64) -> u64 {
    prop_set_obj(this, "response", resp);
    prop_set_obj(this, "data", data);
    this
}
unsafe extern "C" fn cached_resp_get(this: u64, _: u64) -> u64 { prop_get(this, "response") }
unsafe extern "C" fn cached_data_get(this: u64, _: u64) -> u64 { let d = prop_get(this, "data"); if d != 0 { d } else { empty_data(0, 0) } }

// NSHapticFeedbackManager / DCAppAttestService / DCDevice / PHPhotoLibrary / QLPreviewPanel singletons
unsafe extern "C" fn shared_singleton(cls: u64, _: u64) -> u64 {
    static MAP: OnceLock<Mutex<HashMap<u64, u64>>> = OnceLock::new();
    let m = MAP.get_or_init(|| Mutex::new(HashMap::new()));
    let mut g = m.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(&inst) = g.get(&cls) { return inst; }
    let inst = objc::msg_send(objc::msg_send(cls, "alloc", &[]), "init", &[]);
    g.insert(cls, inst);
    inst
}

// PDFDocument / PDFPage
unsafe extern "C" fn pdf_doc_page_count(this: u64, _: u64) -> usize { prop_get(this, "pageCount") as usize }
unsafe extern "C" fn pdf_page_bounds(_: u64, _: u64, _box: i64) -> CGRect {
    CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 612.0, height: 792.0 } }
}

// NSFileWrapper
unsafe extern "C" fn fw_init_data(this: u64, _: u64, data: u64) -> u64 { prop_set_obj(this, "data", data); this }
unsafe extern "C" fn fw_data(this: u64, _: u64) -> u64 { let d = prop_get(this, "data"); if d != 0 { d } else { empty_data(0, 0) } }
unsafe extern "C" fn fw_is_reg(this: u64, _: u64) -> u8 { u8::from(prop_get(this, "data") != 0) }

pub fn ensure() {
    static INIT: OnceLock<()> = OnceLock::new();
    INIT.get_or_init(|| {
        // 1. OS / Swift / Dispatch ObjC bridge classes
        for name in [
            "OS_dispatch_queue", "OS_dispatch_queue_serial", "OS_dispatch_source",
            "SwiftNativeNSObject",
        ] {
            def(name, "NSObject");
        }
        // OS_os_log carries subsystem/category pointers at +16/+24 (see swift::dispatch_overlay).
        let _ = objc::define_class("OS_os_log", objc::class_by_name("NSObject"), 24);

        // 2. Foundation value / formatter / predicate / XML / file / URL / stream classes
        let c = def("NSFormatter", "NSObject");
        add(c, "stringForObjectValue:", fmt_string_for_obj as *const (), "@@:@", false);
        add(c, "getObjectValue:forString:errorDescription:", ret_zero as *const (), "B@:^@^@", false);

        let c = def("NSByteCountFormatter", "NSFormatter");
        add(c, "stringFromByteCount:", fmt_byte_count as *const (), "@@:q", false);
        add(c, "stringFromByteCount:countStyle:", fmt_byte_count_cls as *const (), "@@:qq", true);

        let c = def("NSDateComponentsFormatter", "NSFormatter");
        add(c, "stringFromTimeInterval:", fmt_duration as *const (), "@@:d", false);
        add(c, "stringFromDateComponents:", empty_str as *const (), "@@:@", false);

        let c = def("NSRelativeDateTimeFormatter", "NSFormatter");
        add(c, "localizedStringFromTimeInterval:", fmt_rel_time as *const (), "@@:d", false);
        add(c, "localizedStringForDate:relativeToDate:", empty_str as *const (), "@@:@@", false);

        let c = def("NSListFormatter", "NSFormatter");
        add(c, "stringFromItems:", fmt_list_items as *const (), "@@:@", false);
        add(c, "localizedStringByJoiningStrings:", fmt_list_items as *const (), "@@:@", true);

        let c = def("NSMeasurementFormatter", "NSFormatter");
        add(c, "stringFromMeasurement:", fmt_string_for_obj as *const (), "@@:@", false);

        let c = def("NSMeasurement", "NSObject");
        add(c, "initWithDoubleValue:unit:", meas_init as *const (), "@@:d@", false);
        add(c, "doubleValue", meas_val as *const (), "d@:", false);
        add(c, "unit", meas_unit as *const (), "@@:", false);

        let c = def("NSUnit", "NSObject");
        add(c, "initWithSymbol:", unit_init as *const (), "@@:@", false);
        add(c, "symbol", unit_sym as *const (), "@@:", false);

        let c = def("NSUnitAngle", "NSUnit");
        add(c, "degrees", unit_degrees as *const (), "@@:", true);
        add(c, "radians", unit_radians as *const (), "@@:", true);

        let c = def("NSUnitTemperature", "NSUnit");
        add(c, "celsius", unit_celsius as *const (), "@@:", true);
        add(c, "fahrenheit", unit_fahrenheit as *const (), "@@:", true);
        add(c, "kelvin", unit_kelvin as *const (), "@@:", true);

        let c = def("NSDateInterval", "NSObject");
        add(c, "initWithStartDate:duration:", date_interval_init_dur as *const (), "@@:@d", false);
        add(c, "startDate", date_interval_start as *const (), "@@:", false);
        add(c, "duration", date_interval_dur as *const (), "d@:", false);

        let c = def("NSPointerArray", "NSObject");
        add(c, "weakObjectsPointerArray", cls_new as *const (), "@@:", true);
        add(c, "strongObjectsPointerArray", cls_new as *const (), "@@:", true);
        add(c, "initWithOptions:", ret_self1 as *const (), "@@:Q", false);
        add(c, "addPointer:", pa_add as *const (), "v@:^v", false);
        add(c, "count", pa_count as *const (), "Q@:", false);
        add(c, "pointerAtIndex:", pa_at as *const (), "^v@:Q", false);
        add(c, "removePointerAtIndex:", pa_remove as *const (), "v@:Q", false);
        add(c, "compact", pa_compact as *const (), "v@:", false);
        add(c, "allObjects", pa_all_objects as *const (), "@@:", false);

        let c = def("NSConstantFloatNumber", "NSNumber");
        add(c, "floatValue", const_float_val as *const (), "f@:", false);
        add(c, "doubleValue", const_double_val as *const (), "d@:", false);

        let c = def("NSUndoManager", "NSObject");
        add(c, "canUndo", undo_can as *const (), "B@:", false);
        add(c, "canRedo", undo_can as *const (), "B@:", false);
        add(c, "beginUndoGrouping", noop as *const (), "v@:", false);
        add(c, "endUndoGrouping", noop as *const (), "v@:", false);
        add(c, "removeAllActions", noop as *const (), "v@:", false);

        let c = def("NSCachedURLResponse", "NSObject");
        add(c, "initWithResponse:data:", cached_resp_init as *const (), "@@:@@", false);
        add(c, "response", cached_resp_get as *const (), "@@:", false);
        add(c, "data", cached_data_get as *const (), "@@:", false);

        let c = def("NSFileWrapper", "NSObject");
        add(c, "initRegularFileWithContents:", fw_init_data as *const (), "@@:@", false);
        add(c, "regularFileContents", fw_data as *const (), "@@:", false);
        add(c, "isRegularFile", fw_is_reg as *const (), "B@:", false);

        for name in [
            "NSComparisonPredicate", "NSCompoundPredicate", "NSExpression", "NSDataDetector",
            "NSDecimalNumberHandler", "NSDistantObject", "NSFileAccessIntent", "NSFileCoordinator",
            "NSFilePromiseProvider", "NSFileVersion", "NSItemProvider", "NSMachPort",
            "NSManagedObjectContext", "NSMetadataItem", "NSMetadataQuery", "NSNotificationQueue",
            "NSPropertySpecifier", "NSScriptClassDescription", "NSScriptCommand", "NSStream",
            "NSURLAuthenticationChallenge", "NSURLProtectionSpace", "NSURLSessionTaskTransactionMetrics",
            "NSUniqueIDSpecifier", "NSXMLParser", "NSAppleScript", "NSAttributeDescription",
            "NSAttributedStringMarkdownParsingOptions", "NSBindingSelectionMarker",
        ] {
            def(name, "NSObject");
        }

        // 3. AppKit Panels / Alerts / Popovers / Views / TextKit / Controls / Printing / Sharing
        let c = def("NSAlert", "NSObject");
        add(c, "setMessageText:", alert_set_msg as *const (), "v@:@", false);
        add(c, "messageText", alert_get_msg as *const (), "@@:", false);
        add(c, "setInformativeText:", alert_set_info as *const (), "v@:@", false);
        add(c, "informativeText", alert_get_info as *const (), "@@:", false);
        add(c, "addButtonWithTitle:", ret_zero as *const (), "@@:@", false);
        add(c, "setAlertStyle:", noop1 as *const (), "v@:Q", false);
        add(c, "runModal", alert_run_modal as *const (), "q@:", false);
        add(c, "beginSheetModalForWindow:completionHandler:", panel_begin_sheet as *const (), "v@:@@?", false);

        let sp = def("NSSavePanel", "NSPanel");
        add(sp, "savePanel", cls_new as *const (), "@@:", true);
        add(sp, "runModal", panel_run_modal as *const (), "q@:", false);
        add(sp, "beginSheetModalForWindow:completionHandler:", panel_begin_sheet as *const (), "v@:@@?", false);
        add(sp, "URL", panel_get_url as *const (), "@@:", false);
        add(sp, "setDirectoryURL:", panel_set_url as *const (), "v@:@", false);

        let op = def("NSOpenPanel", "NSSavePanel");
        add(op, "openPanel", cls_new as *const (), "@@:", true);
        add(op, "URLs", empty_arr as *const (), "@@:", false);

        let c = def("NSPopover", "NSResponder");
        add(c, "showRelativeToRect:ofView:preferredEdge:", noop3 as *const (), "v@:{CGRect=dddd}@I", false);
        add(c, "close", noop as *const (), "v@:", false);
        add(c, "isShown", ret_zero as *const (), "B@:", false);

        let c = def("NSText", "NSView");
        add(c, "setString:", tv_set_string as *const (), "v@:@", false);
        add(c, "string", tv_get_string as *const (), "@@:", false);

        let c = def("NSTextView", "NSText");
        add(c, "textStorage", tv_text_storage as *const (), "@@:", false);
        add(c, "layoutManager", tv_layout_mgr as *const (), "@@:", false);
        add(c, "textContainer", tv_text_container as *const (), "@@:", false);

        let c = def("NSTextStorage", "NSMutableAttributedString");
        add(c, "addLayoutManager:", noop1 as *const (), "v@:@", false);
        add(c, "layoutManagers", empty_arr as *const (), "@@:", false);

        let c = def("NSLayoutManager", "NSObject");
        add(c, "addTextContainer:", noop1 as *const (), "v@:@", false);
        add(c, "usedRectForTextContainer:", lm_used_rect as *const (), "{CGRect=dddd}@:@", false);
        add(c, "ensureLayoutForTextContainer:", noop1 as *const (), "v@:@", false);

        let c = def("NSTextContainer", "NSObject");
        add(c, "initWithContainerSize:", ret_self1 as *const (), "@@:{CGSize=dd}", false);
        add(c, "initWithSize:", ret_self1 as *const (), "@@:{CGSize=dd}", false);

        let c = def("NSHapticFeedbackManager", "NSObject");
        add(c, "defaultPerformer", shared_singleton as *const (), "@@:", true);
        add(c, "performFeedbackPattern:performanceTime:", noop2 as *const (), "v@:QQ", false);

        let c = def("NSSound", "NSObject");
        add(c, "soundNamed:", ret_zero as *const (), "@@:@", true);
        add(c, "play", ret_one as *const (), "B@:", false);
        add(c, "stop", ret_one as *const (), "B@:", false);

        let c = def("NSObjectController", "NSObject");
        let _ = c;
        def("NSArrayController", "NSObjectController");
        def("NSGlassEffectView", "NSView");
        def("NSGlassEffectContainerView", "NSView");
        def("NSGridView", "NSView");
        def("NSOpenGLView", "NSView");
        def("NSPathControl", "NSControl");
        def("NSRulerView", "NSView");
        def("NSScrubber", "NSView");
        def("NSScrubberImageItemView", "NSView");
        def("NSTabView", "NSView");
        def("NSTabViewController", "NSViewController");
        def("NSTitlebarAccessoryViewController", "NSViewController");
        def("NSTokenField", "NSTextField");
        def("NSTextInsertionIndicator", "NSView");
        def("NSCIImageRep", "NSImageRep");
        def("NSPDFImageRep", "NSImageRep");

        for name in [
            "NSAccessibilityCustomAction", "NSAnimation", "NSCandidateListTouchBarItem",
            "NSCollectionLayoutBoundarySupplementaryItem", "NSCollectionLayoutDecorationItem",
            "NSCollectionLayoutDimension", "NSCollectionLayoutGroup", "NSCollectionLayoutItem",
            "NSCollectionLayoutSection", "NSCollectionLayoutSize", "NSCollectionLayoutSpacing",
            "NSCollectionViewCompositionalLayout", "NSCollectionViewLayoutInvalidationContext",
            "NSColorSampler", "NSDataAsset", "NSDraggingImageComponent", "NSDraggingItem",
            "NSFontCollection", "NSImageSymbolConfiguration", "NSMenuToolbarItem",
            "NSOpenGLContext", "NSOpenGLPixelFormat", "NSPathCell", "NSPathComponentCell",
            "NSPathControlItem", "NSPreviewRepresentingActivityItem", "NSPrintInfo",
            "NSPrintOperation", "NSPrintPanel", "NSRulerMarker", "NSScrubberFlowLayout",
            "NSScrubberSelectionStyle", "NSSharingService", "NSSharingServicePicker", "NSSliderAccessory",
            "NSStringDrawingContext", "NSTabViewItem", "NSTextAttachment", "NSTextAttachmentCell",
            "NSTextBlock", "NSTextContentStorage", "NSTextElement", "NSTextFinder",
            "NSTextLayoutManager", "NSTextLineFragment", "NSTextList", "NSTextParagraph",
            "NSTextRange", "NSTextSelection", "NSTextTab", "NSWindowTabGroup",
        ] {
            def(name, "NSObject");
        }

        // 4. Metal / MetalKit / MPS / CoreML / VideoToolbox
        let c = def("MTKView", "NSView");
        add(c, "initWithFrame:device:", ret_self2 as *const (), "@@:{CGRect=dddd}@", false);
        add(c, "setDevice:", mtk_set_dev as *const (), "v@:@", false);
        add(c, "device", mtk_get_dev as *const (), "@@:", false);
        add(c, "setDelegate:", mtk_set_del as *const (), "v@:@", false);
        add(c, "delegate", mtk_get_del as *const (), "@@:", false);
        add(c, "drawableSize", mtk_drawable_size as *const (), "{CGSize=dd}@:", false);
        add(c, "setDrawableSize:", mtk_set_drawable_size as *const (), "v@:{CGSize=dd}", false);
        add(c, "currentDrawable", ret_zero as *const (), "@@:", false);
        add(c, "currentRenderPassDescriptor", ret_zero as *const (), "@@:", false);

        for name in [
            "MTKTextureLoader",
            "MTLAccelerationStructureBoundingBoxGeometryDescriptor",
            "MTLAccelerationStructureCurveGeometryDescriptor",
            "MTLAccelerationStructureMotionBoundingBoxGeometryDescriptor",
            "MTLAccelerationStructureMotionCurveGeometryDescriptor",
            "MTLAccelerationStructureMotionTriangleGeometryDescriptor",
            "MTLAccelerationStructureTriangleGeometryDescriptor",
            "MTLBinaryArchiveDescriptor",
            "MTLInstanceAccelerationStructureDescriptor",
            "MTLIntersectionFunctionDescriptor",
            "MTLIntersectionFunctionTableDescriptor",
            "MTLLinkedFunctions",
            "MTLMotionKeyframeData",
            "MTLPrimitiveAccelerationStructureDescriptor",
            "MTLTileRenderPipelineDescriptor",
            "MPSCommandBuffer", "MPSGraph", "MPSGraphConvolution2DOpDescriptor",
            "MPSGraphPooling2DOpDescriptor", "MPSGraphTensorData",
            "MLCPUComputeDevice", "MLComputePlan", "MLFeatureValue", "MLGPUComputeDevice",
            "MLModel", "MLModelAsset", "MLModelConfiguration", "MLMultiArray",
            "MLNeuralEngineComputeDevice", "MLPredictionOptions",
            "VTFrameProcessor", "VTFrameProcessorFrame",
            "VTLowLatencySuperResolutionScalerConfiguration",
            "VTLowLatencySuperResolutionScalerParameters",
        ] {
            def(name, "NSObject");
        }

        // 5. AVFoundation / AVKit
        def("AVPlayerView", "NSView");
        for name in [
            "AVAssetExportSession", "AVAssetImageGenerator", "AVAudioConverter",
            "AVAudioPlayer", "AVAudioRecorder", "AVAudioSinkNode", "AVAudioSourceNode",
            "AVAudioUnitTimePitch", "AVPlayerLooper",
        ] {
            def(name, "NSObject");
        }

        // 6. AuthenticationServices / LocalAuthentication / SecurityInterface / DeviceCheck / IOBluetooth
        def("LAAuthenticationView", "NSView");
        let c = def("DCAppAttestService", "NSObject");
        add(c, "sharedService", shared_singleton as *const (), "@@:", true);
        add(c, "isSupported", ret_zero as *const (), "B@:", false);
        let c = def("DCDevice", "NSObject");
        add(c, "currentDevice", shared_singleton as *const (), "@@:", true);
        add(c, "isSupported", ret_zero as *const (), "B@:", false);

        for name in [
            "ASAuthorizationAppleIDCredential",
            "ASAuthorizationPlatformPublicKeyCredentialAssertion",
            "ASAuthorizationPlatformPublicKeyCredentialDescriptor",
            "ASAuthorizationPlatformPublicKeyCredentialProvider",
            "ASAuthorizationPlatformPublicKeyCredentialRegistration",
            "ASAuthorizationPublicKeyCredentialLargeBlobAssertionInput",
            "ASAuthorizationPublicKeyCredentialLargeBlobRegistrationInput",
            "ASAuthorizationPublicKeyCredentialPRFAssertionInput",
            "ASAuthorizationPublicKeyCredentialPRFAssertionInputValues",
            "ASAuthorizationPublicKeyCredentialPRFRegistrationInput",
            "ASAuthorizationSingleSignOnCredential",
            "ASWebAuthenticationSessionWebBrowserSessionManager",
            "IOBluetoothSDPServiceRecord", "IOBluetoothSDPUUID",
            "SFCertificatePanel", "SFChooseIdentityPanel",
        ] {
            def(name, "NSObject");
        }

        // 7. PDFKit / Photos / MapKit / CoreLocation / Contacts / LinkPresentation / QuickLook / SpriteKit / MetricKit / NaturalLanguage / WebKit / ScriptingBridge
        let c = def("PDFDocument", "NSObject");
        add(c, "initWithURL:", ret_self1 as *const (), "@@:@", false);
        add(c, "initWithData:", ret_self1 as *const (), "@@:@", false);
        add(c, "pageCount", pdf_doc_page_count as *const (), "Q@:", false);
        add(c, "pageAtIndex:", ret_zero as *const (), "@@:Q", false);

        let c = def("PDFPage", "NSObject");
        add(c, "boundsForBox:", pdf_page_bounds as *const (), "{CGRect=dddd}@:q", false);

        let c = def("PHPhotoLibrary", "NSObject");
        add(c, "sharedPhotoLibrary", shared_singleton as *const (), "@@:", true);
        let c = def("PHImageManager", "NSObject");
        add(c, "defaultManager", shared_singleton as *const (), "@@:", true);
        let c = def("QLPreviewPanel", "NSPanel");
        add(c, "sharedPreviewPanel", shared_singleton as *const (), "@@:", true);
        add(c, "sharedPreviewPanelExists", ret_zero as *const (), "B@:", true);

        def("PHPickerViewController", "NSViewController");
        def("SKView", "NSView");
        def("WebView", "NSView");

        for name in [
            "PDFAnnotation", "PHAsset", "PHAssetChangeRequest", "PHFetchOptions",
            "PHImageRequestOptions", "PHLivePhoto",
            "CLGeocoder", "CLPlacemark", "CNContactsUserDefaults",
            "LPLinkMetadata", "LPMetadataProvider",
            "MKMapItem", "MKPlacemark", "MKReverseGeocodingRequest",
            "MXCPUExceptionDiagnostic", "MXCrashDiagnostic", "MXDiagnosticPayload",
            "MXDiskWriteExceptionDiagnostic", "MXHangDiagnostic",
            "NLTagger", "NLTokenizer",
            "QLThumbnailProvider", "QLThumbnailReply",
            "SBApplication", "SKPhysicsBody", "SKScene", "SKShapeNode",
            "WKContentRuleListStore", "WebPreferences",
        ] {
            def(name, "NSObject");
        }
    });
}
