//! Additional CoreGraphics, CoreText, CoreVideo, CGS, and QuartzCore symbols imported
//! across macOS apps (`CTRunGetTypeID`, `CVDisplayLinkSetOutputHandler`,
//! `CVImageBufferCreateColorSpaceFromAttachments`, display configuration, CGS window
//! blur/tags, `CAEDRMetadata`, `CAConstraint`, `CAConstraintLayoutManager`).

use crate::cg_colorspace::cg_color_space_create_with_name;
use crate::cv_display::{CVDisplayLinkSetOutputCallback, CVReturn, CVTimeStamp};
use obuntu_abi_darwin::cf;
use obuntu_abi_darwin::cf_extra::{cf_string_to_rust, new_cf_string_from_str};
use obuntu_abi_foundation::payload::{add_class_method, add_method, alloc_with_payload, define_class, get_class, payload_ref};
use obuntu_abi_foundation::strings::{nsstring_from_str, nsstring_to_string};
use obuntu_abi_objc::blocks::{block_copy, block_release};
use obuntu_abi_objc::dispatch::objc_autorelease;
use obuntu_abi_objc::runtime::{objc_alloc_init, object_getClass};
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void};
use std::sync::{Mutex, OnceLock};

pub const CT_TYPE_ID_RUN: usize = 73;

pub extern "C" fn ct_run_get_type_id() -> usize {
    CT_TYPE_ID_RUN
}

// --- CVDisplayLinkSetOutputHandler (block-based display link callback) ---

static LINK_BLOCKS: OnceLock<Mutex<HashMap<usize, usize>>> = OnceLock::new();

fn link_blocks() -> &'static Mutex<HashMap<usize, usize>> {
    LINK_BLOCKS.get_or_init(|| Mutex::new(HashMap::new()))
}

extern "C" fn display_link_block_trampoline(
    link: *mut c_void,
    now: *const CVTimeStamp,
    output_time: *const CVTimeStamp,
    flags_in: u64,
    flags_out: *mut u64,
    ctx: *mut c_void,
) -> CVReturn {
    let block = ctx as usize;
    if block < 0x1000 {
        return 0;
    }
    let invoke = unsafe { *((block as *const usize).add(2)) };
    if invoke < 0x1000 {
        return 0;
    }
    obuntu_abi_darwin::guest_call::call_c(
        invoke,
        &[
            block as u64,
            link as u64,
            now as u64,
            output_time as u64,
            flags_in,
            flags_out as u64,
        ],
    ) as CVReturn
}

pub extern "C" fn cv_display_link_set_output_handler(link: *mut c_void, block: *mut c_void) -> CVReturn {
    if link.is_null() {
        return -6661; // kCVReturnInvalidArgument
    }
    let copied = if block.is_null() { 0 } else { block_copy(block) as usize };
    let old = link_blocks().lock().unwrap().insert(link as usize, copied);
    if let Some(prev) = old.filter(|&p| p >= 0x1000) {
        block_release(prev as *mut c_void);
    }
    if copied == 0 {
        CVDisplayLinkSetOutputCallback(link, None, std::ptr::null_mut())
    } else {
        CVDisplayLinkSetOutputCallback(link, Some(display_link_block_trampoline), copied as *mut c_void)
    }
}

// --- CVImageBufferCreateColorSpaceFromAttachments ---

pub extern "C" fn cv_image_buffer_create_color_space_from_attachments(attachments: *const c_void) -> *mut c_void {
    let mut name = "kCGColorSpaceSRGB";
    if !attachments.is_null() {
        let key = new_cf_string_from_str("CVImageBufferColorPrimaries");
        let val = cf::cf_dict_get_value(attachments, key);
        obuntu_abi_darwin::sysctl::cf_release(key as *mut c_void);
        if let Some(prim) = cf_string_to_rust(val) {
            if prim.contains("P3") {
                name = "kCGColorSpaceDisplayP3";
            }
        }
    }
    let cfs = new_cf_string_from_str(name);
    let cs = cg_color_space_create_with_name(cfs);
    obuntu_abi_darwin::sysctl::cf_release(cfs as *mut c_void);
    cs
}

// --- Display configuration transactions ---

struct DisplayConfig {
    mirrors: Vec<(u32, u32)>,
}

pub extern "C" fn cg_begin_display_configuration(config_out: *mut *mut c_void) -> i32 {
    if config_out.is_null() {
        return 1000; // kCGErrorFailure
    }
    unsafe { *config_out = Box::into_raw(Box::new(DisplayConfig { mirrors: Vec::new() })).cast() };
    0
}

pub extern "C" fn cg_configure_display_mirror_of_display(config: *mut c_void, display: u32, master: u32) -> i32 {
    if config.is_null() {
        return 1000;
    }
    unsafe { &mut *(config.cast::<DisplayConfig>()) }.mirrors.push((display, master));
    0
}

pub extern "C" fn cg_complete_display_configuration(config: *mut c_void, _option: u32) -> i32 {
    if config.is_null() {
        return 1000;
    }
    unsafe { drop(Box::from_raw(config.cast::<DisplayConfig>())) };
    0
}

// --- CGS window blur radius & tags ---

#[derive(Default)]
struct CgsWindowState {
    blur_radius: c_int,
    tags: [u32; 2],
}

static CGS_WINDOWS: OnceLock<Mutex<HashMap<u32, CgsWindowState>>> = OnceLock::new();

fn cgs_windows() -> &'static Mutex<HashMap<u32, CgsWindowState>> {
    CGS_WINDOWS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub extern "C" fn cgs_set_window_background_blur_radius(_cid: u32, wid: u32, radius: c_int) -> i32 {
    cgs_windows().lock().unwrap().entry(wid).or_default().blur_radius = radius.max(0);
    0
}

pub extern "C" fn cgs_set_window_tags(_cid: u32, wid: u32, tags: *const u32, tag_size: usize) -> i32 {
    if tags.is_null() {
        return 1000;
    }
    let mut map = cgs_windows().lock().unwrap();
    let st = map.entry(wid).or_default();
    let n = (tag_size / 32).clamp(1, 2);
    for i in 0..n {
        st.tags[i] |= unsafe { *tags.add(i) };
    }
    0
}

pub extern "C" fn cgs_clear_window_tags(_cid: u32, wid: u32, tags: *const u32, tag_size: usize) -> i32 {
    if tags.is_null() {
        return 1000;
    }
    let mut map = cgs_windows().lock().unwrap();
    let st = map.entry(wid).or_default();
    let n = (tag_size / 32).clamp(1, 2);
    for i in 0..n {
        st.tags[i] &= !unsafe { *tags.add(i) };
    }
    0
}

// --- CAEDRMetadata, CAConstraint, CAConstraintLayoutManager ---

#[derive(Clone, Copy)]
struct EdrData {
    kind: u8, // 0=HDR10, 1=HLG
    optical_scale: f32,
}

extern "C-unwind" fn edr_hdr10(_: *mut c_void, _: *const c_char, _: *const c_void, _: *const c_void, scale: f32) -> *mut c_void {
    objc_autorelease(alloc_with_payload(get_class("CAEDRMetadata"), EdrData { kind: 0, optical_scale: scale }))
}

extern "C-unwind" fn edr_hlg(_: *mut c_void, _: *const c_char) -> *mut c_void {
    objc_autorelease(alloc_with_payload(get_class("CAEDRMetadata"), EdrData { kind: 1, optical_scale: 1000.0 }))
}

extern "C-unwind" fn edr_available(_: *mut c_void, _: *const c_char) -> bool {
    true
}

extern "C-unwind" fn edr_scale(this: *mut c_void, _: *const c_char) -> f32 {
    unsafe { payload_ref::<EdrData>(this) }.map_or(100.0, |d| {
        let _ = d.kind;
        d.optical_scale
    })
}

struct ConstraintData {
    attribute: i32,
    relative_to: String,
    source_attribute: i32,
    scale: f64,
    offset: f64,
}

extern "C-unwind" fn constraint_with_attr(
    _: *mut c_void,
    _: *const c_char,
    attr: i32,
    rel: *const c_void,
    src_attr: i32,
) -> *mut c_void {
    let scale = obuntu_abi_objc::dispatch::msg_f64(0, 0);
    let offset = obuntu_abi_objc::dispatch::msg_f64(1, 0);
    let s = if scale == 0.0 { 1.0 } else { scale };
    objc_autorelease(alloc_with_payload(
        get_class("CAConstraint"),
        ConstraintData {
            attribute: attr,
            relative_to: nsstring_to_string(rel).unwrap_or_else(|| "superlayer".to_owned()),
            source_attribute: src_attr,
            scale: s,
            offset,
        },
    ))
}

extern "C-unwind" fn constraint_attr(this: *mut c_void, _: *const c_char) -> i32 {
    unsafe { payload_ref::<ConstraintData>(this) }.map_or(0, |d| d.attribute)
}
extern "C-unwind" fn constraint_src_attr(this: *mut c_void, _: *const c_char) -> i32 {
    unsafe { payload_ref::<ConstraintData>(this) }.map_or(0, |d| d.source_attribute)
}
extern "C-unwind" fn constraint_rel(this: *mut c_void, _: *const c_char) -> *mut c_void {
    let s = unsafe { payload_ref::<ConstraintData>(this) }.map(|d| d.relative_to.as_str()).unwrap_or("superlayer");
    objc_autorelease(nsstring_from_str(s))
}
extern "C-unwind" fn constraint_scale(this: *mut c_void, _: *const c_char) -> f64 {
    unsafe { payload_ref::<ConstraintData>(this) }.map_or(1.0, |d| d.scale)
}
extern "C-unwind" fn constraint_offset(this: *mut c_void, _: *const c_char) -> f64 {
    unsafe { payload_ref::<ConstraintData>(this) }.map_or(0.0, |d| d.offset)
}

extern "C-unwind" fn layout_manager_singleton(_: *mut c_void, _: *const c_char) -> *mut c_void {
    static INST: OnceLock<usize> = OnceLock::new();
    *INST.get_or_init(|| objc_alloc_init(get_class("CAConstraintLayoutManager")) as usize) as *mut c_void
}

extern "C-unwind" fn layout_sublayers(_: *mut c_void, _: *const c_char, _layer: *mut c_void) {}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    obuntu_abi_foundation::init_foundation_classes();
    let ns_obj = get_class("NSObject");

    let edr = define_class::<EdrData>("CAEDRMetadata", ns_obj);
    add_class_method(edr, "HDR10MetadataWithDisplayInfo:contentInfo:opticalOutputScale:", edr_hdr10 as *const c_void);
    add_class_method(edr, "HDR10MetadataWithMinLuminance:maxLuminance:opticalOutputScale:", edr_hdr10 as *const c_void);
    add_class_method(edr, "HLGMetadata", edr_hlg as *const c_void);
    add_class_method(edr, "isAvailable", edr_available as *const c_void);
    add_method(edr, "opticalOutputScale", edr_scale as *const c_void);

    let cstr = define_class::<ConstraintData>("CAConstraint", ns_obj);
    add_class_method(cstr, "constraintWithAttribute:relativeTo:attribute:scale:offset:", constraint_with_attr as *const c_void);
    add_class_method(cstr, "constraintWithAttribute:relativeTo:attribute:offset:", constraint_with_attr as *const c_void);
    add_class_method(cstr, "constraintWithAttribute:relativeTo:attribute:", constraint_with_attr as *const c_void);
    add_method(cstr, "attribute", constraint_attr as *const c_void);
    add_method(cstr, "sourceAttribute", constraint_src_attr as *const c_void);
    add_method(cstr, "sourceName", constraint_rel as *const c_void);
    add_method(cstr, "scale", constraint_scale as *const c_void);
    add_method(cstr, "offset", constraint_offset as *const c_void);

    let lm = define_class::<u8>("CAConstraintLayoutManager", ns_obj);
    add_class_method(lm, "layoutManager", layout_manager_singleton as *const c_void);
    add_method(lm, "layoutSublayersOfLayer:", layout_sublayers as *const c_void);

    for name in ["CAEDRMetadata", "CAConstraint", "CAConstraintLayoutManager"] {
        let cls = get_class(name);
        if !cls.is_null() {
            let meta = object_getClass(cls as *const c_void);
            syms.insert(Box::leak(format!("_OBJC_CLASS_$_{name}").into_boxed_str()), cls as usize);
            syms.insert(Box::leak(format!("_OBJC_METACLASS_$_{name}").into_boxed_str()), meta as usize);
        }
    }

    for (name, addr) in [
        ("_CTRunGetTypeID", ct_run_get_type_id as *const () as usize),
        ("_CVDisplayLinkSetOutputHandler", cv_display_link_set_output_handler as *const () as usize),
        ("_CVImageBufferCreateColorSpaceFromAttachments", cv_image_buffer_create_color_space_from_attachments as *const () as usize),
        ("_CGBeginDisplayConfiguration", cg_begin_display_configuration as *const () as usize),
        ("_CGConfigureDisplayMirrorOfDisplay", cg_configure_display_mirror_of_display as *const () as usize),
        ("_CGCompleteDisplayConfiguration", cg_complete_display_configuration as *const () as usize),
        ("_CGSSetWindowBackgroundBlurRadius", cgs_set_window_background_blur_radius as *const () as usize),
        ("_CGSSetWindowTags", cgs_set_window_tags as *const () as usize),
        ("_CGSClearWindowTags", cgs_clear_window_tags as *const () as usize),
    ] {
        syms.insert(name, addr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_config_cgs_and_colorspace_work() {
        let mut cfg = std::ptr::null_mut();
        assert_eq!(cg_begin_display_configuration(&mut cfg), 0);
        assert!(!cfg.is_null());
        assert_eq!(cg_configure_display_mirror_of_display(cfg, 2, 1), 0);
        assert_eq!(cg_complete_display_configuration(cfg, 0), 0);
        assert_eq!(cgs_set_window_background_blur_radius(1, 42, 12), 0);
        let tags = [0x04u32, 0];
        assert_eq!(cgs_set_window_tags(1, 42, tags.as_ptr(), 64), 0);
        assert_eq!(cgs_windows().lock().unwrap()[&42].tags[0], 0x04);
        assert_eq!(cgs_clear_window_tags(1, 42, tags.as_ptr(), 64), 0);
        assert_eq!(cgs_windows().lock().unwrap()[&42].tags[0], 0);
        let cs = cv_image_buffer_create_color_space_from_attachments(std::ptr::null());
        assert!(!cs.is_null());
    }
}
