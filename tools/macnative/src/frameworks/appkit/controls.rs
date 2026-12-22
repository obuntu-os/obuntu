//! AppKit controls, data views, stack views, boxes & scroll views:
//! `NSIndexPath`, `NSCell`, `NSActionCell`, `NSControl`, `NSButtonCell`, `NSButton`,
//! `NSImageCell`, `NSImageView`, `NSTextFieldCell`, `NSTextField`, `NSSearchField`,
//! `NSPopUpButtonCell`, `NSPopUpButton`, `NSSegmentedCell`, `NSSegmentedControl`,
//! `NSScroller`, `NSClipView`, `NSScrollView`, `NSTableColumn`, `NSTableRowView`,
//! `NSTableCellView`, `NSTableView`, `NSOutlineView`, `NSCollectionViewLayout`,
//! `NSCollectionViewFlowLayout`, `NSCollectionViewLayoutAttributes`,
//! `NSCollectionViewItem`, `NSCollectionView`, `NSStackView`, `NSBox`,
//! `NSProgressIndicator`, `NSGestureRecognizer`.

#![allow(non_snake_case, dead_code)]

use super::appearance;
use super::event;
use super::graphics;
use super::support::*;
use super::view;
use crate::frameworks::corefoundation::cf;
use crate::frameworks::coregraphics::cg::{context as cg, path as cgpath};
use crate::frameworks::objc;
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct NSEdgeInsets {
    pub top: f64,
    pub left: f64,
    pub bottom: f64,
    pub right: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct NSRange {
    location: u64,
    length: u64,
}

// ---------------------------------------------------------------------------
// CoreGraphics crisp vector primitives (rounded rects, chevrons, disclosure triangles)

fn draw_rounded_box(
    r: NSRect,
    radius: f64,
    fill_rgba: Option<[f64; 4]>,
    stroke: Option<([f64; 4], f64)>,
) {
    if r.size.width <= 0.0 || r.size.height <= 0.0 {
        return;
    }
    let ctx = graphics::current_cg();
    if ctx.is_null() {
        return;
    }
    let rx = radius.min(r.size.width * 0.5).min(r.size.height * 0.5).max(0.0);
    let p = unsafe { cgpath::CGPathCreateMutable() };
    if rx <= 0.01 {
        unsafe { cgpath::CGPathAddRect(p, std::ptr::null(), r) };
    } else {
        unsafe { cgpath::CGPathAddRoundedRect(p, std::ptr::null(), r, rx, rx) };
    }
    unsafe { cg::CGContextSaveGState(ctx) };
    if let Some([fr, fg, fb, fa]) = fill_rgba {
        if fa > 0.001 {
            unsafe {
                cg::CGContextSetRGBFillColor(ctx, fr, fg, fb, fa);
                cg::CGContextBeginPath(ctx);
                cg::CGContextAddPath(ctx, p);
                cg::CGContextFillPath(ctx);
            }
        }
    }
    if let Some(([sr, sg, sb, sa], lw)) = stroke {
        if sa > 0.001 && lw > 0.0 {
            unsafe {
                cg::CGContextSetRGBStrokeColor(ctx, sr, sg, sb, sa);
                cg::CGContextSetLineWidth(ctx, lw);
                cg::CGContextBeginPath(ctx);
                cg::CGContextAddPath(ctx, p);
                cg::CGContextStrokePath(ctx);
            }
        }
    }
    unsafe { cg::CGContextRestoreGState(ctx) };
    cf::release(p);
}

fn stroke_polyline(pts: &[(f64, f64)], rgba: [f64; 4], lw: f64) {
    if pts.len() < 2 || rgba[3] <= 0.001 {
        return;
    }
    let ctx = graphics::current_cg();
    if ctx.is_null() {
        return;
    }
    unsafe {
        cg::CGContextSaveGState(ctx);
        cg::CGContextSetRGBStrokeColor(ctx, rgba[0], rgba[1], rgba[2], rgba[3]);
        cg::CGContextSetLineWidth(ctx, lw);
        cg::CGContextSetLineCap(ctx, 1); // kCGLineCapRound
        cg::CGContextSetLineJoin(ctx, 1); // kCGLineJoinRound
        cg::CGContextBeginPath(ctx);
        cg::CGContextMoveToPoint(ctx, pts[0].0, pts[0].1);
        for &(x, y) in &pts[1..] {
            cg::CGContextAddLineToPoint(ctx, x, y);
        }
        cg::CGContextStrokePath(ctx);
        cg::CGContextRestoreGState(ctx);
    }
}

// ---------------------------------------------------------------------------
// NSIndexPath + AppKitAdditions (+indexPathForItem:inSection:, -item, -section)

#[derive(Default, Clone)]
struct IndexPathState {
    indices: Vec<u64>,
}

fn ips(obj: u64) -> Option<&'static mut IndexPathState> {
    st_of::<IndexPathState>(obj, "NSIndexPath")
}

pub fn make_index_path(section: i64, item: i64) -> u64 {
    let cls = class("NSIndexPath");
    if cls == 0 {
        return 0;
    }
    let o = unsafe { objc::msg_send(cls, "alloc", &[]) };
    if let Some(s) = ips(o) {
        s.indices = vec![section.max(0) as u64, item.max(0) as u64];
    }
    objc::push_autorelease(o)
}

unsafe extern "C" fn ip_with_index(cls: u64, _: u64, idx: u64) -> u64 {
    let o = unsafe { objc::msg_send(cls, "alloc", &[]) };
    let o = unsafe { ip_init_index(o, 0, idx) };
    objc::push_autorelease(o)
}
unsafe extern "C" fn ip_with_indexes(cls: u64, _: u64, ptr: *const u64, len: u64) -> u64 {
    let o = unsafe { objc::msg_send(cls, "alloc", &[]) };
    let o = unsafe { ip_init_indexes(o, 0, ptr, len) };
    objc::push_autorelease(o)
}
unsafe extern "C" fn ip_for_item_sec(cls: u64, _: u64, item: i64, section: i64) -> u64 {
    let o = unsafe { objc::msg_send(cls, "alloc", &[]) };
    if let Some(s) = ips(o) {
        s.indices = vec![section.max(0) as u64, item.max(0) as u64];
    }
    objc::push_autorelease(o)
}
unsafe extern "C" fn ip_init_index(this: u64, _: u64, idx: u64) -> u64 {
    if let Some(s) = ips(this) {
        s.indices = vec![idx];
    }
    this
}
unsafe extern "C" fn ip_init_indexes(this: u64, _: u64, ptr: *const u64, len: u64) -> u64 {
    let slice = if ptr.is_null() || len == 0 {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(ptr, len.min(64) as usize) }.to_vec()
    };
    if let Some(s) = ips(this) {
        s.indices = slice;
    }
    this
}
unsafe extern "C" fn ip_length(this: u64, _: u64) -> u64 {
    ips(this).map(|s| s.indices.len() as u64).unwrap_or(0)
}
unsafe extern "C" fn ip_at(this: u64, _: u64, pos: u64) -> u64 {
    ips(this)
        .and_then(|s| s.indices.get(pos as usize).copied())
        .unwrap_or(i64::MAX as u64)
}
unsafe extern "C" fn ip_get_indexes(this: u64, _: u64, buf: *mut u64) {
    if buf.is_null() {
        return;
    }
    if let Some(s) = ips(this) {
        for (i, &v) in s.indices.iter().enumerate() {
            unsafe { *buf.add(i) = v };
        }
    }
}
unsafe extern "C" fn ip_get_indexes_range(this: u64, _: u64, buf: *mut u64, r: NSRange) {
    if buf.is_null() {
        return;
    }
    if let Some(s) = ips(this) {
        let start = (r.location as usize).min(s.indices.len());
        let end = start.saturating_add(r.length as usize).min(s.indices.len());
        for (i, &v) in s.indices[start..end].iter().enumerate() {
            unsafe { *buf.add(i) = v };
        }
    }
}
unsafe extern "C" fn ip_section(this: u64, _: u64) -> i64 {
    ips(this).and_then(|s| s.indices.first().copied()).unwrap_or(0) as i64
}
unsafe extern "C" fn ip_item(this: u64, _: u64) -> i64 {
    ips(this).and_then(|s| s.indices.get(1).copied()).unwrap_or(0) as i64
}
unsafe extern "C" fn ip_adding(this: u64, _: u64, idx: u64) -> u64 {
    let mut v = ips(this).map(|s| s.indices.clone()).unwrap_or_default();
    v.push(idx);
    let o = unsafe { objc::msg_send(class("NSIndexPath"), "alloc", &[]) };
    if let Some(s) = ips(o) {
        s.indices = v;
    }
    objc::push_autorelease(o)
}
unsafe extern "C" fn ip_removing(this: u64, _: u64) -> u64 {
    let mut v = ips(this).map(|s| s.indices.clone()).unwrap_or_default();
    v.pop();
    let o = unsafe { objc::msg_send(class("NSIndexPath"), "alloc", &[]) };
    if let Some(s) = ips(o) {
        s.indices = v;
    }
    objc::push_autorelease(o)
}
unsafe extern "C" fn ip_copy(this: u64, _: u64, _zone: u64) -> u64 {
    retain_obj(this);
    this
}
unsafe extern "C" fn ip_equal(this: u64, _: u64, other: u64) -> u64 {
    if this == other {
        return 1;
    }
    let a = ips(this).map(|s| s.indices.clone());
    let b = ips(other).map(|s| s.indices.clone());
    yes(a.is_some() && a == b)
}
unsafe extern "C" fn ip_hash(this: u64, _: u64) -> u64 {
    let Some(s) = ips(this) else { return this };
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &v in &s.indices {
        h ^= v;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}
unsafe extern "C" fn ip_compare(this: u64, _: u64, other: u64) -> i64 {
    let a = ips(this).map(|s| s.indices.clone()).unwrap_or_default();
    let b = ips(other).map(|s| s.indices.clone()).unwrap_or_default();
    match a.cmp(&b) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    }
}
unsafe extern "C" fn ip_desc(this: u64, _: u64) -> u64 {
    let v = ips(this).map(|s| s.indices.clone()).unwrap_or_default();
    ns(&format!("<NSIndexPath {v:?}>"))
}

// ---------------------------------------------------------------------------
// State structures for Cells, Scrollers, ScrollViews

#[derive(Clone)]
struct CellState {
    title: String,
    string_value: String,
    object_value: u64,
    target: u64,
    action: u64,
    tag: i64,
    enabled: bool,
    state: i64,
    font: u64,
    alignment: i64,
    control_size: u64,
    bezel_style: u64,
    button_type: u64,
    image: u64,
    alt_image: u64,
    image_pos: u64,
    image_scaling: u64,
    key_equiv: String,
    key_equiv_mask: u64,
    bordered: bool,
    highlighted: bool,
    editable: bool,
    selectable: bool,
    bezeled: bool,
    draws_background: bool,
    text_color: u64,
    background_color: u64,
    placeholder_string: String,
    placeholder_attr_string: u64,
    delegate: u64,
    max_lines: i64,
    preferred_max_width: f64,
    line_break_mode: u64,
    uses_single_line: bool,
    allows_editing_attr: bool,
    imports_graphics: bool,
    continuous: bool,
    refuses_first_responder: bool,
    formatter: u64,
    custom_cell: u64,
}

impl Default for CellState {
    fn default() -> Self {
        Self {
            title: String::new(),
            string_value: String::new(),
            object_value: 0,
            target: 0,
            action: 0,
            tag: 0,
            enabled: true,
            state: 0,
            font: 0,
            alignment: 0,
            control_size: 0,
            bezel_style: 1,
            button_type: 0,
            image: 0,
            alt_image: 0,
            image_pos: 2,     // NSImageLeft
            image_scaling: 0, // NSImageScaleProportionallyDown
            key_equiv: String::new(),
            key_equiv_mask: 0,
            bordered: true,
            highlighted: false,
            editable: false,
            selectable: false,
            bezeled: false,
            draws_background: false,
            text_color: 0,
            background_color: 0,
            placeholder_string: String::new(),
            placeholder_attr_string: 0,
            delegate: 0,
            max_lines: 0,
            preferred_max_width: 0.0,
            line_break_mode: 0,
            uses_single_line: false,
            allows_editing_attr: false,
            imports_graphics: false,
            continuous: false,
            refuses_first_responder: false,
            formatter: 0,
            custom_cell: 0,
        }
    }
}

#[derive(Clone)]
struct ScrollerState {
    style: i64,      // 0 = Legacy, 1 = Overlay
    knob_style: i64, // 0 = Default, 1 = Dark, 2 = Light
    control_size: u64,
    double_value: f64,
    knob_proportion: f64,
    arrows_position: u64,
    usable_parts: u64,
}

impl Default for ScrollerState {
    fn default() -> Self {
        Self {
            style: preferred_scroller_style(),
            knob_style: 0,
            control_size: 0,
            double_value: 0.0,
            knob_proportion: 1.0,
            arrows_position: 2, // NSScrollerArrowsNone
            usable_parts: 2,    // NSAllScrollerParts
        }
    }
}

#[derive(Clone)]
struct ScrollViewState {
    content_view: u64,
    document_view: u64,
    v_scroller: u64,
    h_scroller: u64,
    has_v: bool,
    has_h: bool,
    autohides: bool,
    scroller_style: i64,
    border_type: u64,
    draws_bg: bool,
    bg_color: u64,
    auto_insets: bool,
    insets: NSEdgeInsets,
}

impl Default for ScrollViewState {
    fn default() -> Self {
        Self {
            content_view: 0,
            document_view: 0,
            v_scroller: 0,
            h_scroller: 0,
            has_v: false,
            has_h: false,
            autohides: true,
            scroller_style: preferred_scroller_style(),
            border_type: 0,
            draws_bg: true,
            bg_color: 0,
            auto_insets: true,
            insets: NSEdgeInsets::default(),
        }
    }
}

static CELLS: LazyLock<Mutex<HashMap<u64, CellState>>> = LazyLock::new(Default::default);
static SCROLLERS: LazyLock<Mutex<HashMap<u64, ScrollerState>>> = LazyLock::new(Default::default);
static SCROLLVIEWS: LazyLock<Mutex<HashMap<u64, ScrollViewState>>> = LazyLock::new(Default::default);

fn with_cell<R>(obj: u64, f: impl FnOnce(&mut CellState) -> R) -> R {
    let mut g = CELLS.lock().unwrap_or_else(|e| e.into_inner());
    f(g.entry(obj).or_default())
}

fn with_scroller<R>(obj: u64, f: impl FnOnce(&mut ScrollerState) -> R) -> R {
    let mut g = SCROLLERS.lock().unwrap_or_else(|e| e.into_inner());
    f(g.entry(obj).or_default())
}

fn with_scroll<R>(obj: u64, f: impl FnOnce(&mut ScrollViewState) -> R) -> R {
    let mut g = SCROLLVIEWS.lock().unwrap_or_else(|e| e.into_inner());
    f(g.entry(obj).or_default())
}

pub fn preferred_scroller_style() -> i64 {
    let defs_cls = class("NSUserDefaults");
    if defs_cls != 0 {
        let defs = unsafe { objc::msg_send(defs_cls, "standardUserDefaults", &[]) };
        if defs != 0 {
            let k = ns("AppleShowScrollBars");
            let v = unsafe { objc::msg_send(defs, "stringForKey:", &[k]) };
            if v != 0 && text(v) == "Always" {
                return 0; // NSScrollerStyleLegacy
            }
        }
    }
    1 // NSScrollerStyleOverlay
}

// ---------------------------------------------------------------------------
// Registration

pub fn register() {
    if class("NSIndexPath") == 0 {
        let _ = root("NSIndexPath")
            .meta("indexPathWithIndex:", ip_with_index as *const (), "@@:Q")
            .meta("indexPathWithIndexes:length:", ip_with_indexes as *const (), "@@:^QQ")
            .meta("indexPathForItem:inSection:", ip_for_item_sec as *const (), "@@:qq")
            .inst("init", init_self as *const (), "@@:")
            .inst("initWithIndex:", ip_init_index as *const (), "@@:Q")
            .inst("initWithIndexes:length:", ip_init_indexes as *const (), "@@:^QQ")
            .inst("length", ip_length as *const (), "Q@:")
            .inst("indexAtPosition:", ip_at as *const (), "Q@:Q")
            .inst("getIndexes:", ip_get_indexes as *const (), "v@:^Q")
            .inst("getIndexes:range:", ip_get_indexes_range as *const (), "v@:^Q{_NSRange=QQ}")
            .inst("section", ip_section as *const (), "q@:")
            .inst("item", ip_item as *const (), "q@:")
            .inst("indexPathByAddingIndex:", ip_adding as *const (), "@@:Q")
            .inst("indexPathByRemovingLastIndex", ip_removing as *const (), "@@:")
            .inst("copyWithZone:", ip_copy as *const (), "@@:^v")
            .inst("isEqual:", ip_equal as *const (), "B@:@")
            .inst("hash", ip_hash as *const (), "Q@:")
            .inst("compare:", ip_compare as *const (), "q@:@")
            .inst("description", ip_desc as *const (), "@@:");
    } else {
        let ip = class("NSIndexPath");
        objc::add_method(ip, "indexPathForItem:inSection:", ip_for_item_sec as u64, "@@:qq", true);
        objc::add_method(ip, "item", ip_item as u64, "q@:", false);
        objc::add_method(ip, "section", ip_section as u64, "q@:", false);
    }

    let _ = root("NSCell")
        .inst("init", c_init as *const (), "@@:")
        .inst("initTextCell:", c_init_text as *const (), "@@:@")
        .inst("initImageCell:", c_init_image as *const (), "@@:@")
        .inst("initWithCoder:", c_init_coder as *const (), "@@:@")
        .inst("title", c_title as *const (), "@@:")
        .inst("setTitle:", c_set_title as *const (), "v@:@")
        .inst("stringValue", c_str as *const (), "@@:")
        .inst("setStringValue:", c_set_str as *const (), "v@:@")
        .inst("intValue", c_int as *const (), "i@:")
        .inst("setIntValue:", c_set_int as *const (), "v@:i")
        .inst("integerValue", c_integer as *const (), "q@:")
        .inst("setIntegerValue:", c_set_integer as *const (), "v@:q")
        .inst("doubleValue", c_double as *const (), "d@:")
        .inst("setDoubleValue:", c_set_double as *const (), "v@:d")
        .inst("floatValue", c_float as *const (), "f@:")
        .inst("setFloatValue:", c_set_float as *const (), "v@:f")
        .inst("objectValue", c_obj as *const (), "@@:")
        .inst("setObjectValue:", c_set_obj as *const (), "v@:@")
        .inst("target", c_target as *const (), "@@:")
        .inst("setTarget:", c_set_target as *const (), "v@:@")
        .inst("action", c_action as *const (), ":@:")
        .inst("setAction:", c_set_action as *const (), "v@::")
        .inst("tag", c_tag as *const (), "q@:")
        .inst("setTag:", c_set_tag as *const (), "v@:q")
        .inst("isEnabled", c_enabled as *const (), "B@:")
        .inst("setEnabled:", c_set_enabled as *const (), "v@:B")
        .inst("state", c_state as *const (), "q@:")
        .inst("setState:", c_set_state as *const (), "v@:q")
        .inst("font", c_font as *const (), "@@:")
        .inst("setFont:", c_set_font as *const (), "v@:@")
        .inst("alignment", c_align as *const (), "q@:")
        .inst("setAlignment:", c_set_align as *const (), "v@:q")
        .inst("controlSize", c_csize as *const (), "Q@:")
        .inst("setControlSize:", c_set_csize as *const (), "v@:Q")
        .inst("image", c_image as *const (), "@@:")
        .inst("setImage:", c_set_image as *const (), "v@:@")
        .inst("isBordered", c_bordered as *const (), "B@:")
        .inst("setBordered:", c_set_bordered as *const (), "v@:B")
        .inst("isHighlighted", c_hl as *const (), "B@:")
        .inst("setHighlighted:", c_set_hl as *const (), "v@:B")
        .inst("isEditable", c_editable as *const (), "B@:")
        .inst("setEditable:", c_set_editable as *const (), "v@:B")
        .inst("isSelectable", c_selectable as *const (), "B@:")
        .inst("setSelectable:", c_set_selectable as *const (), "v@:B")
        .inst("lineBreakMode", c_line_break as *const (), "Q@:")
        .inst("setLineBreakMode:", c_set_line_break as *const (), "v@:Q")
        .inst("usesSingleLineMode", c_single_line as *const (), "B@:")
        .inst("setUsesSingleLineMode:", c_set_single_line as *const (), "v@:B")
        .inst("cellSize", c_cell_size as *const (), "{CGSize=dd}@:");

    let _ = root("NSButtonImageSource")
        .inst("initWithCoder:", bis_init_coder as *const (), "@@:@");

    let _ = sub("NSImageCell", "NSCell")
        .inst("imageAlignment", ret_zero as *const (), "Q@:")
        .inst("setImageAlignment:", nop1 as *const (), "v@:Q")
        .inst("imageScaling", c_img_scaling as *const (), "Q@:")
        .inst("setImageScaling:", c_set_img_scaling as *const (), "v@:Q")
        .inst("imageFrameStyle", ret_zero as *const (), "Q@:")
        .inst("setImageFrameStyle:", nop1 as *const (), "v@:Q");

    let _ = sub("NSActionCell", "NSCell");

    let _ = sub("NSButtonCell", "NSActionCell")
        .inst("bezelStyle", c_bezel as *const (), "Q@:")
        .inst("setBezelStyle:", c_set_bezel as *const (), "v@:Q")
        .inst("setButtonType:", c_set_btype as *const (), "v@:Q")
        .inst("imagePosition", c_img_pos as *const (), "Q@:")
        .inst("setImagePosition:", c_set_img_pos as *const (), "v@:Q")
        .inst("imageScaling", c_img_scaling as *const (), "Q@:")
        .inst("setImageScaling:", c_set_img_scaling as *const (), "v@:Q")
        .inst("alternateImage", c_alt_image as *const (), "@@:")
        .inst("setAlternateImage:", c_set_alt_image as *const (), "v@:@")
        .inst("keyEquivalent", c_keq as *const (), "@@:")
        .inst("setKeyEquivalent:", c_set_keq as *const (), "v@:@")
        .inst("keyEquivalentModifierMask", c_keq_mask as *const (), "Q@:")
        .inst("setKeyEquivalentModifierMask:", c_set_keq_mask as *const (), "v@:Q");

    let _ = sub("NSControl", "NSView")
        .meta("cellClass", ctl_cell_class as *const (), "#@:")
        .inst("initWithCoder:", ctl_init_coder as *const (), "@@:@")
        .inst("cell", ctl_cell as *const (), "@@:")
        .inst("setCell:", ctl_set_cell as *const (), "v@:@")
        .inst("target", c_target as *const (), "@@:")
        .inst("setTarget:", c_set_target as *const (), "v@:@")
        .inst("action", c_action as *const (), ":@:")
        .inst("setAction:", c_set_action as *const (), "v@::")
        .inst("tag", c_tag as *const (), "q@:")
        .inst("setTag:", c_set_tag as *const (), "v@:q")
        .inst("isEnabled", c_enabled as *const (), "B@:")
        .inst("setEnabled:", c_set_enabled as *const (), "v@:B")
        .inst("stringValue", c_str as *const (), "@@:")
        .inst("setStringValue:", c_set_str as *const (), "v@:@")
        .inst("attributedStringValue", c_attr_str as *const (), "@@:")
        .inst("setAttributedStringValue:", c_set_attr_str as *const (), "v@:@")
        .inst("intValue", c_int as *const (), "i@:")
        .inst("setIntValue:", c_set_int as *const (), "v@:i")
        .inst("integerValue", c_integer as *const (), "q@:")
        .inst("setIntegerValue:", c_set_integer as *const (), "v@:q")
        .inst("doubleValue", c_double as *const (), "d@:")
        .inst("setDoubleValue:", c_set_double as *const (), "v@:d")
        .inst("floatValue", c_float as *const (), "f@:")
        .inst("setFloatValue:", c_set_float as *const (), "v@:f")
        .inst("objectValue", c_obj as *const (), "@@:")
        .inst("setObjectValue:", c_set_obj as *const (), "v@:@")
        .inst("font", c_font as *const (), "@@:")
        .inst("setFont:", c_set_font as *const (), "v@:@")
        .inst("alignment", c_align as *const (), "q@:")
        .inst("setAlignment:", c_set_align as *const (), "v@:q")
        .inst("lineBreakMode", c_line_break as *const (), "Q@:")
        .inst("setLineBreakMode:", c_set_line_break as *const (), "v@:Q")
        .inst("usesSingleLineMode", c_single_line as *const (), "B@:")
        .inst("setUsesSingleLineMode:", c_set_single_line as *const (), "v@:B")
        .inst("formatter", c_formatter as *const (), "@@:")
        .inst("setFormatter:", c_set_formatter as *const (), "v@:@")
        .inst("isContinuous", c_continuous as *const (), "B@:")
        .inst("setContinuous:", c_set_continuous as *const (), "v@:B")
        .inst("refusesFirstResponder", c_refuses_fr as *const (), "B@:")
        .inst("setRefusesFirstResponder:", c_set_refuses_fr as *const (), "v@:B")
        .inst("abortEditing", ret_yes as *const (), "B@:")
        .inst("validateEditing", nop as *const (), "v@:")
        .inst("currentEditor", ret_zero as *const (), "@@:")
        .inst("controlSize", c_csize as *const (), "Q@:")
        .inst("setControlSize:", c_set_csize as *const (), "v@:Q")
        .inst("sizeToFit", ctl_size_to_fit as *const (), "v@:")
        .inst("intrinsicContentSize", ctl_intrinsic as *const (), "{CGSize=dd}@:")
        .inst("sendAction:to:", ctl_send_action as *const (), "B@::@")
        .inst("performClick:", ctl_perform_click as *const (), "v@:@")
        .inst("mouseDown:", ctl_mouse_down as *const (), "v@:@");

    let _ = sub("NSButton", "NSControl")
        .meta("buttonWithTitle:target:action:", btn_with_title as *const (), "@@:@@:")
        .meta("buttonWithImage:target:action:", btn_with_image as *const (), "@@:@@:")
        .meta("buttonWithTitle:image:target:action:", btn_with_title_image as *const (), "@@:@@@:")
        .meta("checkboxWithTitle:target:action:", btn_with_title as *const (), "@@:@@:")
        .meta("radioButtonWithTitle:target:action:", btn_with_title as *const (), "@@:@@:")
        .inst("title", c_title as *const (), "@@:")
        .inst("setTitle:", c_set_title as *const (), "v@:@")
        .inst("attributedTitle", c_attr_title as *const (), "@@:")
        .inst("setAttributedTitle:", c_set_attr_title as *const (), "v@:@")
        .inst("alternateTitle", c_title as *const (), "@@:")
        .inst("setAlternateTitle:", nop1 as *const (), "v@:@")
        .inst("attributedAlternateTitle", c_attr_title as *const (), "@@:")
        .inst("setAttributedAlternateTitle:", nop1 as *const (), "v@:@")
        .inst("imagePosition", c_img_pos as *const (), "Q@:")
        .inst("setImagePosition:", c_set_img_pos as *const (), "v@:Q")
        .inst("imageScaling", c_img_scaling as *const (), "Q@:")
        .inst("setImageScaling:", c_set_img_scaling as *const (), "v@:Q")
        .inst("contentTintColor", ret_zero as *const (), "@@:")
        .inst("setContentTintColor:", nop1 as *const (), "v@:@")
        .inst("bezelColor", ret_zero as *const (), "@@:")
        .inst("setBezelColor:", nop1 as *const (), "v@:@")
        .inst("image", c_image as *const (), "@@:")
        .inst("setImage:", c_set_image as *const (), "v@:@")
        .inst("alternateImage", c_alt_image as *const (), "@@:")
        .inst("setAlternateImage:", c_set_alt_image as *const (), "v@:@")
        .inst("state", c_state as *const (), "q@:")
        .inst("setState:", c_set_state as *const (), "v@:q")
        .inst("bezelStyle", c_bezel as *const (), "Q@:")
        .inst("setBezelStyle:", c_set_bezel as *const (), "v@:Q")
        .inst("setButtonType:", c_set_btype as *const (), "v@:Q")
        .inst("isBordered", c_bordered as *const (), "B@:")
        .inst("setBordered:", c_set_bordered as *const (), "v@:B")
        .inst("keyEquivalent", c_keq as *const (), "@@:")
        .inst("setKeyEquivalent:", c_set_keq as *const (), "v@:@")
        .inst("keyEquivalentModifierMask", c_keq_mask as *const (), "Q@:")
        .inst("setKeyEquivalentModifierMask:", c_set_keq_mask as *const (), "v@:Q")
        .inst("isHighlighted", c_hl as *const (), "B@:")
        .inst("setHighlighted:", c_set_hl as *const (), "v@:B")
        .inst("intrinsicContentSize", btn_intrinsic as *const (), "{CGSize=dd}@:")
        .inst("drawRect:", btn_draw as *const (), "v@:{CGRect=dddd}");

    let _ = sub("NSImageView", "NSControl")
        .meta("imageViewWithImage:", imgv_with_image as *const (), "@@:@")
        .inst("image", c_image as *const (), "@@:")
        .inst("setImage:", c_set_image as *const (), "v@:@")
        .inst("imageScaling", c_img_scaling as *const (), "Q@:")
        .inst("setImageScaling:", c_set_img_scaling as *const (), "v@:Q")
        .inst("imageAlignment", ret_zero as *const (), "Q@:")
        .inst("setImageAlignment:", nop1 as *const (), "v@:Q")
        .inst("imageFrameStyle", ret_zero as *const (), "Q@:")
        .inst("setImageFrameStyle:", nop1 as *const (), "v@:Q")
        .inst("contentTintColor", ret_zero as *const (), "@@:")
        .inst("setContentTintColor:", nop1 as *const (), "v@:@")
        .inst("symbolConfiguration", ret_zero as *const (), "@@:")
        .inst("setSymbolConfiguration:", nop1 as *const (), "v@:@")
        .inst("animates", ret_no as *const (), "B@:")
        .inst("setAnimates:", nop1 as *const (), "v@:B")
        .inst("isEditable", c_editable as *const (), "B@:")
        .inst("setEditable:", c_set_editable as *const (), "v@:B")
        .inst("allowsCutCopyPaste", ret_no as *const (), "B@:")
        .inst("setAllowsCutCopyPaste:", nop1 as *const (), "v@:B")
        .inst("intrinsicContentSize", imgv_intrinsic as *const (), "{CGSize=dd}@:")
        .inst("drawRect:", imgv_draw as *const (), "v@:{CGRect=dddd}");

    let _ = sub("NSTextFieldCell", "NSActionCell")
        .inst("drawsBackground", tf_draws_bg as *const (), "B@:")
        .inst("setDrawsBackground:", tf_set_draws_bg as *const (), "v@:B")
        .inst("isBezeled", tf_bezeled as *const (), "B@:")
        .inst("setBezeled:", tf_set_bezeled as *const (), "v@:B")
        .inst("bezelStyle", c_bezel as *const (), "Q@:")
        .inst("setBezelStyle:", c_set_bezel as *const (), "v@:Q")
        .inst("textColor", tf_text_color as *const (), "@@:")
        .inst("setTextColor:", tf_set_text_color as *const (), "v@:@")
        .inst("backgroundColor", tf_bg_color as *const (), "@@:")
        .inst("setBackgroundColor:", tf_set_bg_color as *const (), "v@:@")
        .inst("placeholderString", tf_placeholder as *const (), "@@:")
        .inst("setPlaceholderString:", tf_set_placeholder as *const (), "v@:@")
        .inst("placeholderAttributedString", tf_placeholder_attr as *const (), "@@:")
        .inst("setPlaceholderAttributedString:", tf_set_placeholder_attr as *const (), "v@:@");

    let _ = sub("NSSecureTextFieldCell", "NSTextFieldCell");
    let _ = sub("NSSearchFieldCell", "NSTextFieldCell");

    let _ = sub("NSTextField", "NSControl")
        .meta("labelWithString:", tf_label as *const (), "@@:@")
        .meta("wrappingLabelWithString:", tf_wrapping_label as *const (), "@@:@")
        .meta("labelWithAttributedString:", tf_label_attr as *const (), "@@:@")
        .meta("textFieldWithString:", tf_with_string as *const (), "@@:@")
        .inst("delegate", tf_delegate as *const (), "@@:")
        .inst("setDelegate:", tf_set_delegate as *const (), "v@:@")
        .inst("isEditable", c_editable as *const (), "B@:")
        .inst("setEditable:", c_set_editable as *const (), "v@:B")
        .inst("isSelectable", c_selectable as *const (), "B@:")
        .inst("setSelectable:", c_set_selectable as *const (), "v@:B")
        .inst("isBordered", c_bordered as *const (), "B@:")
        .inst("setBordered:", c_set_bordered as *const (), "v@:B")
        .inst("drawsBackground", tf_draws_bg as *const (), "B@:")
        .inst("setDrawsBackground:", tf_set_draws_bg as *const (), "v@:B")
        .inst("isBezeled", tf_bezeled as *const (), "B@:")
        .inst("setBezeled:", tf_set_bezeled as *const (), "v@:B")
        .inst("bezelStyle", c_bezel as *const (), "Q@:")
        .inst("setBezelStyle:", c_set_bezel as *const (), "v@:Q")
        .inst("textColor", tf_text_color as *const (), "@@:")
        .inst("setTextColor:", tf_set_text_color as *const (), "v@:@")
        .inst("backgroundColor", tf_bg_color as *const (), "@@:")
        .inst("setBackgroundColor:", tf_set_bg_color as *const (), "v@:@")
        .inst("placeholderString", tf_placeholder as *const (), "@@:")
        .inst("setPlaceholderString:", tf_set_placeholder as *const (), "v@:@")
        .inst("placeholderAttributedString", tf_placeholder_attr as *const (), "@@:")
        .inst("setPlaceholderAttributedString:", tf_set_placeholder_attr as *const (), "v@:@")
        .inst("maximumNumberOfLines", tf_max_lines as *const (), "q@:")
        .inst("setMaximumNumberOfLines:", tf_set_max_lines as *const (), "v@:q")
        .inst("preferredMaxLayoutWidth", tf_pref_max_width as *const (), "d@:")
        .inst("setPreferredMaxLayoutWidth:", tf_set_pref_max_width as *const (), "v@:d")
        .inst("allowsEditingTextAttributes", tf_allows_edit_attr as *const (), "B@:")
        .inst("setAllowsEditingTextAttributes:", tf_set_allows_edit_attr as *const (), "v@:B")
        .inst("importsGraphics", tf_imports_gfx as *const (), "B@:")
        .inst("setImportsGraphics:", tf_set_imports_gfx as *const (), "v@:B")
        .inst("allowsDefaultTighteningForTruncation", ret_no as *const (), "B@:")
        .inst("setAllowsDefaultTighteningForTruncation:", nop1 as *const (), "v@:B")
        .inst("isAutomaticTextCompletionEnabled", ret_no as *const (), "B@:")
        .inst("setAutomaticTextCompletionEnabled:", nop1 as *const (), "v@:B")
        .inst("selectText:", nop1 as *const (), "v@:@")
        .inst("intrinsicContentSize", tf_intrinsic as *const (), "{CGSize=dd}@:")
        .inst("drawRect:", tf_draw as *const (), "v@:{CGRect=dddd}");

    let _ = sub("NSSecureTextField", "NSTextField");
    let _ = sub("NSSearchField", "NSTextField")
        .inst("recentSearches", tf_empty_arr as *const (), "@@:")
        .inst("setRecentSearches:", nop1 as *const (), "v@:@")
        .inst("sendsWholeSearchString", ret_no as *const (), "B@:")
        .inst("setSendsWholeSearchString:", nop1 as *const (), "v@:B")
        .inst("sendsSearchStringImmediately", ret_no as *const (), "B@:")
        .inst("setSendsSearchStringImmediately:", nop1 as *const (), "v@:B");
    let _ = sub("NSComboBox", "NSTextField");

    let _ = sub("NSScroller", "NSControl")
        .meta("preferredScrollerStyle", scr_preferred_style as *const (), "q@:")
        .meta("isCompatibleWithOverlayScrollers", ret_yes as *const (), "B@:")
        .meta("scrollerWidthForControlSize:scrollerStyle:", scr_width_for as *const (), "d@:Qq")
        .meta("scrollerWidthForControlSize:", scr_width_size as *const (), "d@:Q")
        .meta("scrollerWidth", scr_width_default as *const (), "d@:")
        .inst("scrollerStyle", scr_style as *const (), "q@:")
        .inst("setScrollerStyle:", scr_set_style as *const (), "v@:q")
        .inst("knobStyle", scr_knob_style as *const (), "q@:")
        .inst("setKnobStyle:", scr_set_knob_style as *const (), "v@:q")
        .inst("controlSize", scr_csize as *const (), "Q@:")
        .inst("setControlSize:", scr_set_csize as *const (), "v@:Q")
        .inst("knobProportion", scr_knob_prop as *const (), "d@:")
        .inst("setKnobProportion:", scr_set_knob_prop as *const (), "v@:d")
        .inst("doubleValue", scr_double as *const (), "d@:")
        .inst("setDoubleValue:", scr_set_double as *const (), "v@:d")
        .inst("floatValue", scr_float as *const (), "f@:")
        .inst("setFloatValue:", scr_set_float as *const (), "v@:f")
        .inst("setFloatValue:knobProportion:", scr_set_float_prop as *const (), "v@:fd")
        .inst("usableParts", scr_usable as *const (), "Q@:")
        .inst("checkSpaceForParts", nop as *const (), "v@:")
        .inst("arrowsPosition", scr_arrows as *const (), "Q@:")
        .inst("setArrowsPosition:", scr_set_arrows as *const (), "v@:Q")
        .inst("rectForPart:", scr_rect_for_part as *const (), "{CGRect=dddd}@:Q")
        .inst("testPart:", scr_test_part as *const (), "Q@:{CGPoint=dd}")
        .inst("hitPart", scr_hit_part as *const (), "Q@:")
        .inst("drawKnob", scr_draw_knob as *const (), "v@:")
        .inst("drawKnobSlotInRect:highlight:", scr_draw_slot as *const (), "v@:{CGRect=dddd}B")
        .inst("drawRect:", scr_draw_rect as *const (), "v@:{CGRect=dddd}");

    let _ = sub("NSClipView", "NSView")
        .inst("initWithCoder:", cv_init_coder as *const (), "@@:@")
        .inst("isFlipped", cv_is_flipped as *const (), "B@:")
        .inst("documentView", cv_doc as *const (), "@@:")
        .inst("setDocumentView:", cv_set_doc as *const (), "v@:@")
        .inst("documentVisibleRect", cv_doc_vis as *const (), "{CGRect=dddd}@:")
        .inst("documentRect", cv_doc_rect as *const (), "{CGRect=dddd}@:")
        .inst("scrollToPoint:", cv_scroll_to as *const (), "v@:{CGPoint=dd}")
        .inst("constrainBoundsRect:", cv_constrain_bounds as *const (), "{CGRect=dddd}@:{CGRect=dddd}")
        .inst("drawsBackground", cv_draws_bg as *const (), "B@:")
        .inst("setDrawsBackground:", cv_set_draws_bg as *const (), "v@:B")
        .inst("backgroundColor", cv_bg as *const (), "@@:")
        .inst("setBackgroundColor:", cv_set_bg as *const (), "v@:@")
        .inst("contentInsets", cv_insets as *const (), "{NSEdgeInsets=dddd}@:")
        .inst("setContentInsets:", cv_set_insets as *const (), "v@:{NSEdgeInsets=dddd}")
        .inst("automaticallyAdjustsContentInsets", cv_auto_insets as *const (), "B@:")
        .inst("setAutomaticallyAdjustsContentInsets:", cv_set_auto_insets as *const (), "v@:B")
        .inst("layout", cv_layout as *const (), "v@:")
        .inst("resizeSubviewsWithOldSize:", cv_resize_subs as *const (), "v@:{CGSize=dd}")
        .inst("drawRect:", cv_draw_rect as *const (), "v@:{CGRect=dddd}");

    let _ = sub("NSScrollView", "NSView")
        .meta("frameSizeForContentSize:horizontalScrollerClass:verticalScrollerClass:borderType:controlSize:scrollerStyle:", sv_frame_for_content as *const (), "{CGSize=dd}@:{CGSize=dd}##QQq")
        .meta("contentSizeForFrameSize:horizontalScrollerClass:verticalScrollerClass:borderType:controlSize:scrollerStyle:", sv_content_for_frame as *const (), "{CGSize=dd}@:{CGSize=dd}##QQq")
        .inst("initWithFrame:", sv_init_frame as *const (), "@@:{CGRect=dddd}")
        .inst("initWithCoder:", sv_init_coder as *const (), "@@:@")
        .inst("contentView", sv_content as *const (), "@@:")
        .inst("setContentView:", sv_set_content as *const (), "v@:@")
        .inst("documentView", sv_doc as *const (), "@@:")
        .inst("setDocumentView:", sv_set_doc as *const (), "v@:@")
        .inst("documentVisibleRect", sv_doc_vis as *const (), "{CGRect=dddd}@:")
        .inst("contentSize", sv_content_size as *const (), "{CGSize=dd}@:")
        .inst("hasVerticalScroller", sv_has_v as *const (), "B@:")
        .inst("setHasVerticalScroller:", sv_set_has_v as *const (), "v@:B")
        .inst("hasHorizontalScroller", sv_has_h as *const (), "B@:")
        .inst("setHasHorizontalScroller:", sv_set_has_h as *const (), "v@:B")
        .inst("autohidesScrollers", sv_autohides as *const (), "B@:")
        .inst("setAutohidesScrollers:", sv_set_autohides as *const (), "v@:B")
        .inst("verticalScroller", sv_v_scr as *const (), "@@:")
        .inst("setVerticalScroller:", sv_set_v_scr as *const (), "v@:@")
        .inst("horizontalScroller", sv_h_scr as *const (), "@@:")
        .inst("setHorizontalScroller:", sv_set_h_scr as *const (), "v@:@")
        .inst("scrollerStyle", sv_style as *const (), "q@:")
        .inst("setScrollerStyle:", sv_set_style as *const (), "v@:q")
        .inst("borderType", sv_border as *const (), "Q@:")
        .inst("setBorderType:", sv_set_border as *const (), "v@:Q")
        .inst("drawsBackground", sv_draws_bg as *const (), "B@:")
        .inst("setDrawsBackground:", sv_set_draws_bg as *const (), "v@:B")
        .inst("backgroundColor", sv_bg as *const (), "@@:")
        .inst("setBackgroundColor:", sv_set_bg as *const (), "v@:@")
        .inst("contentInsets", sv_insets as *const (), "{NSEdgeInsets=dddd}@:")
        .inst("setContentInsets:", sv_set_insets as *const (), "v@:{NSEdgeInsets=dddd}")
        .inst("automaticallyAdjustsContentInsets", sv_auto_insets as *const (), "B@:")
        .inst("setAutomaticallyAdjustsContentInsets:", sv_set_auto_insets as *const (), "v@:B")
        .inst("reflectScrolledClipView:", sv_reflect_clip as *const (), "v@:@")
        .inst("tile", sv_tile as *const (), "v@:")
        .inst("layout", sv_tile as *const (), "v@:")
        .inst("resizeSubviewsWithOldSize:", sv_resize_subs as *const (), "v@:{CGSize=dd}")
        .inst("scrollWheel:", sv_scroll_wheel as *const (), "v@:@")
        .inst("drawRect:", sv_draw_rect as *const (), "v@:{CGRect=dddd}");

    let _ = sub("NSPopUpButtonCell", "NSButtonCell")
        .inst("initWithCoder:", pubc_init_coder as *const (), "@@:@")
        .inst("initTextCell:pullsDown:", pubc_init_text as *const (), "@@:@B")
        .inst("pullsDown", pub_pulls_down as *const (), "B@:")
        .inst("setPullsDown:", pub_set_pulls_down as *const (), "v@:B")
        .inst("autoenablesItems", ret_yes as *const (), "B@:")
        .inst("setAutoenablesItems:", nop1 as *const (), "v@:B")
        .inst("usesItemFromMenu", ret_yes as *const (), "B@:")
        .inst("setUsesItemFromMenu:", nop1 as *const (), "v@:B")
        .inst("altersStateOfSelectedItem", ret_yes as *const (), "B@:")
        .inst("setAltersStateOfSelectedItem:", nop1 as *const (), "v@:B")
        .inst("arrowPosition", pub_arrow_pos as *const (), "Q@:")
        .inst("setArrowPosition:", pub_set_arrow_pos as *const (), "v@:Q")
        .inst("preferredEdge", ret_zero as *const (), "Q@:")
        .inst("setPreferredEdge:", nop1 as *const (), "v@:Q")
        .inst("menu", pub_menu as *const (), "@@:")
        .inst("setMenu:", pub_set_menu as *const (), "v@:@")
        .inst("numberOfItems", pub_num_items as *const (), "q@:")
        .inst("indexOfSelectedItem", pub_sel_idx as *const (), "q@:")
        .inst("selectedItem", pub_sel_item as *const (), "@@:")
        .inst("titleOfSelectedItem", pub_sel_title as *const (), "@@:")
        .inst("itemArray", pub_item_array as *const (), "@@:")
        .inst("itemTitles", pub_item_titles as *const (), "@@:")
        .inst("itemAtIndex:", pub_item_at as *const (), "@@:q")
        .inst("itemWithTitle:", pub_item_title as *const (), "@@:@")
        .inst("lastItem", pub_last_item as *const (), "@@:")
        .inst("selectItemAtIndex:", pub_select_idx as *const (), "v@:q")
        .inst("selectItem:", pub_select_item as *const (), "v@:@")
        .inst("selectItemWithTitle:", pub_select_title as *const (), "v@:@")
        .inst("selectItemWithTag:", pub_select_tag as *const (), "B@:q")
        .inst("removeAllItems", pub_remove_all as *const (), "v@:")
        .inst("removeItemAtIndex:", pub_remove_at as *const (), "v@:q")
        .inst("removeItemWithTitle:", pub_remove_title as *const (), "v@:@")
        .inst("insertItemWithTitle:atIndex:", pub_insert_title as *const (), "v@:@q")
        .inst("addItemWithTitle:", pub_add_title as *const (), "v@:@")
        .inst("addItemsWithTitles:", pub_add_titles as *const (), "v@:@");

    let _ = sub("NSPopUpButton", "NSButton")
        .inst("initWithFrame:pullsDown:", pub_init_frame as *const (), "@@:{CGRect=dddd}B")
        .inst("pullsDown", pub_pulls_down as *const (), "B@:")
        .inst("setPullsDown:", pub_set_pulls_down as *const (), "v@:B")
        .inst("autoenablesItems", ret_yes as *const (), "B@:")
        .inst("setAutoenablesItems:", nop1 as *const (), "v@:B")
        .inst("menu", pub_menu as *const (), "@@:")
        .inst("setMenu:", pub_set_menu as *const (), "v@:@")
        .inst("numberOfItems", pub_num_items as *const (), "q@:")
        .inst("indexOfSelectedItem", pub_sel_idx as *const (), "q@:")
        .inst("selectedItem", pub_sel_item as *const (), "@@:")
        .inst("selectedTag", pub_sel_tag as *const (), "q@:")
        .inst("titleOfSelectedItem", pub_sel_title as *const (), "@@:")
        .inst("itemArray", pub_item_array as *const (), "@@:")
        .inst("itemTitles", pub_item_titles as *const (), "@@:")
        .inst("itemAtIndex:", pub_item_at as *const (), "@@:q")
        .inst("itemWithTitle:", pub_item_title as *const (), "@@:@")
        .inst("lastItem", pub_last_item as *const (), "@@:")
        .inst("selectItemAtIndex:", pub_select_idx as *const (), "v@:q")
        .inst("selectItem:", pub_select_item as *const (), "v@:@")
        .inst("selectItemWithTitle:", pub_select_title as *const (), "v@:@")
        .inst("selectItemWithTag:", pub_select_tag as *const (), "B@:q")
        .inst("removeAllItems", pub_remove_all as *const (), "v@:")
        .inst("removeItemAtIndex:", pub_remove_at as *const (), "v@:q")
        .inst("removeItemWithTitle:", pub_remove_title as *const (), "v@:@")
        .inst("insertItemWithTitle:atIndex:", pub_insert_title as *const (), "v@:@q")
        .inst("addItemWithTitle:", pub_add_title as *const (), "v@:@")
        .inst("addItemsWithTitles:", pub_add_titles as *const (), "v@:@")
        .inst("intrinsicContentSize", pub_intrinsic as *const (), "{CGSize=dd}@:")
        .inst("drawRect:", pub_draw_rect as *const (), "v@:{CGRect=dddd}");

    let _ = root("NSSegmentItem")
        .inst("initWithCoder:", segi_init_coder as *const (), "@@:@");
    let _ = sub("NSSegmentedCell", "NSActionCell")
        .inst("initWithCoder:", segc_init_coder as *const (), "@@:@");
    let _ = sub("NSSegmentedControl", "NSControl")
        .meta("segmentedControlWithLabels:trackingMode:target:action:", seg_with_labels as *const (), "@@:@Q@:")
        .meta("segmentedControlWithImages:trackingMode:target:action:", seg_with_images as *const (), "@@:@Q@:")
        .inst("segmentCount", seg_count as *const (), "q@:")
        .inst("setSegmentCount:", seg_set_count as *const (), "v@:q")
        .inst("selectedSegment", seg_selected as *const (), "q@:")
        .inst("setSelectedSegment:", seg_set_selected as *const (), "v@:q")
        .inst("segmentStyle", seg_style as *const (), "q@:")
        .inst("setSegmentStyle:", seg_set_style as *const (), "v@:q")
        .inst("trackingMode", seg_tracking as *const (), "Q@:")
        .inst("setTrackingMode:", seg_set_tracking as *const (), "v@:Q")
        .inst("labelForSegment:", seg_label as *const (), "@@:q")
        .inst("setLabel:forSegment:", seg_set_label as *const (), "v@:@q")
        .inst("imageForSegment:", seg_image as *const (), "@@:q")
        .inst("setImage:forSegment:", seg_set_image as *const (), "v@:@q")
        .inst("widthForSegment:", seg_width as *const (), "d@:q")
        .inst("setWidth:forSegment:", seg_set_width as *const (), "v@:dq")
        .inst("isEnabledForSegment:", seg_enabled as *const (), "B@:q")
        .inst("setEnabled:forSegment:", seg_set_enabled as *const (), "v@:Bq")
        .inst("isSelectedForSegment:", seg_is_sel as *const (), "B@:q")
        .inst("setSelected:forSegment:", seg_set_is_sel as *const (), "v@:Bq")
        .inst("intrinsicContentSize", seg_intrinsic as *const (), "{CGSize=dd}@:")
        .inst("mouseDown:", seg_mouse_down as *const (), "v@:@")
        .inst("drawRect:", seg_draw_rect as *const (), "v@:{CGRect=dddd}");

    let _ = root("NSTableColumn")
        .inst("init", tc_init as *const (), "@@:")
        .inst("initWithIdentifier:", tc_init_id as *const (), "@@:@")
        .inst("initWithCoder:", tc_init_coder as *const (), "@@:@")
        .inst("identifier", tc_ident as *const (), "@@:")
        .inst("setIdentifier:", tc_set_ident as *const (), "v@:@")
        .inst("title", tc_title as *const (), "@@:")
        .inst("setTitle:", tc_set_title as *const (), "v@:@")
        .inst("width", tc_width as *const (), "d@:")
        .inst("setWidth:", tc_set_width as *const (), "v@:d")
        .inst("minWidth", tc_min_width as *const (), "d@:")
        .inst("setMinWidth:", tc_set_min_width as *const (), "v@:d")
        .inst("maxWidth", tc_max_width as *const (), "d@:")
        .inst("setMaxWidth:", tc_set_max_width as *const (), "v@:d")
        .inst("resizingMask", tc_resizing as *const (), "Q@:")
        .inst("setResizingMask:", tc_set_resizing as *const (), "v@:Q")
        .inst("isHidden", tc_hidden as *const (), "B@:")
        .inst("setHidden:", tc_set_hidden as *const (), "v@:B")
        .inst("isEditable", tc_editable as *const (), "B@:")
        .inst("setEditable:", tc_set_editable as *const (), "v@:B")
        .inst("headerCell", tc_header_cell as *const (), "@@:")
        .inst("setHeaderCell:", tc_set_header_cell as *const (), "v@:@")
        .inst("dataCell", tc_data_cell as *const (), "@@:")
        .inst("setDataCell:", tc_set_data_cell as *const (), "v@:@")
        .inst("tableView", tc_table_view as *const (), "@@:")
        .inst("setTableView:", tc_set_table_view as *const (), "v@:@")
        .inst("sizeToFit", nop as *const (), "v@:");

    let _ = sub("NSTableHeaderCell", "NSTextFieldCell");
    let _ = sub("NSTableHeaderView", "NSView")
        .inst("tableView", thv_table as *const (), "@@:")
        .inst("setTableView:", thv_set_table as *const (), "v@:@");

    let _ = sub("NSTableRowView", "NSView")
        .inst("isFlipped", ret_yes as *const (), "B@:")
        .inst("isSelected", trv_selected as *const (), "B@:")
        .inst("setSelected:", trv_set_selected as *const (), "v@:B")
        .inst("isEmphasized", trv_emphasized as *const (), "B@:")
        .inst("setEmphasized:", trv_set_emphasized as *const (), "v@:B")
        .inst("isGroupRowStyle", trv_group as *const (), "B@:")
        .inst("setGroupRowStyle:", trv_set_group as *const (), "v@:B")
        .inst("interiorBackgroundStyle", trv_bg_style as *const (), "q@:")
        .inst("selectionHighlightStyle", trv_hl_style as *const (), "q@:")
        .inst("setSelectionHighlightStyle:", trv_set_hl_style as *const (), "v@:q")
        .inst("numberOfColumns", trv_num_cols as *const (), "q@:")
        .inst("viewAtColumn:", trv_view_at_col as *const (), "@@:q")
        .inst("drawSelectionInRect:", trv_draw_sel as *const (), "v@:{CGRect=dddd}")
        .inst("drawBackgroundInRect:", nop_r as *const (), "v@:{CGRect=dddd}")
        .inst("drawRect:", trv_draw_rect as *const (), "v@:{CGRect=dddd}");

    let _ = sub("NSTableView", "NSControl")
        .inst("initWithFrame:", tv_init_frame as *const (), "@@:{CGRect=dddd}")
        .inst("initWithCoder:", tv_init_coder as *const (), "@@:@")
        .inst("isFlipped", ret_yes as *const (), "B@:")
        .inst("delegate", tv_delegate as *const (), "@@:")
        .inst("setDelegate:", tv_set_delegate as *const (), "v@:@")
        .inst("dataSource", tv_datasource as *const (), "@@:")
        .inst("setDataSource:", tv_set_datasource as *const (), "v@:@")
        .inst("reloadData", tv_reload_data as *const (), "v@:")
        .inst("reloadDataForRowIndexes:columnIndexes:", tv_reload_for as *const (), "v@:@@")
        .inst("noteNumberOfRowsChanged", tv_reload_data as *const (), "v@:")
        .inst("noteHeightOfRowsWithIndexesChanged:", nop1 as *const (), "v@:@")
        .inst("beginUpdates", nop as *const (), "v@:")
        .inst("endUpdates", nop as *const (), "v@:")
        .inst("numberOfRows", tv_num_rows as *const (), "q@:")
        .inst("numberOfColumns", tv_num_cols as *const (), "q@:")
        .inst("selectedRow", tv_selected_row as *const (), "q@:")
        .inst("selectedRowIndexes", tv_selected_indexes as *const (), "@@:")
        .inst("numberOfSelectedRows", tv_num_selected as *const (), "q@:")
        .inst("isRowSelected:", tv_is_row_selected as *const (), "B@:q")
        .inst("clickedRow", tv_selected_row as *const (), "q@:")
        .inst("clickedColumn", ret_zero as *const (), "q@:")
        .inst("tableColumns", tv_columns as *const (), "@@:")
        .inst("tableColumnWithIdentifier:", tv_col_with_id as *const (), "@@:@")
        .inst("columnWithIdentifier:", tv_col_idx_with_id as *const (), "q@:@")
        .inst("addTableColumn:", tv_add_col as *const (), "v@:@")
        .inst("removeTableColumn:", tv_rm_col as *const (), "v@:@")
        .inst("headerView", tv_header_view as *const (), "@@:")
        .inst("setHeaderView:", tv_set_header_view as *const (), "v@:@")
        .inst("cornerView", ret_zero as *const (), "@@:")
        .inst("setCornerView:", nop1 as *const (), "v@:@")
        .inst("backgroundColor", tv_bg_color as *const (), "@@:")
        .inst("setBackgroundColor:", tv_set_bg_color as *const (), "v@:@")
        .inst("usesAlternatingRowBackgroundColors", tv_alt_bg as *const (), "B@:")
        .inst("setUsesAlternatingRowBackgroundColors:", tv_set_alt_bg as *const (), "v@:B")
        .inst("usesAutomaticRowHeights", tv_auto_rh as *const (), "B@:")
        .inst("setUsesAutomaticRowHeights:", tv_set_auto_rh as *const (), "v@:B")
        .inst("rowHeight", tv_row_h as *const (), "d@:")
        .inst("setRowHeight:", tv_set_row_h as *const (), "v@:d")
        .inst("intercellSpacing", tv_spacing as *const (), "{CGSize=dd}@:")
        .inst("setIntercellSpacing:", tv_set_spacing as *const (), "v@:{CGSize=dd}")
        .inst("selectionHighlightStyle", tv_sel_hl_style as *const (), "q@:")
        .inst("setSelectionHighlightStyle:", tv_set_sel_hl_style as *const (), "v@:q")
        .inst("style", tv_style as *const (), "q@:")
        .inst("setStyle:", tv_set_style as *const (), "v@:q")
        .inst("effectiveStyle", tv_style as *const (), "q@:")
        .inst("allowsEmptySelection", tv_allows_empty as *const (), "B@:")
        .inst("setAllowsEmptySelection:", tv_set_allows_empty as *const (), "v@:B")
        .inst("allowsMultipleSelection", tv_allows_multi as *const (), "B@:")
        .inst("setAllowsMultipleSelection:", tv_set_allows_multi as *const (), "v@:B")
        .inst("floatsGroupRows", ret_no as *const (), "B@:")
        .inst("setFloatsGroupRows:", nop1 as *const (), "v@:B")
        .inst("columnAutoresizingStyle", ret_zero as *const (), "Q@:")
        .inst("setColumnAutoresizingStyle:", nop1 as *const (), "v@:Q")
        .inst("sizeLastColumnToFit", tv_size_last_col as *const (), "v@:")
        .inst("tile", tv_layout as *const (), "v@:")
        .inst("rectOfRow:", tv_rect_of_row as *const (), "{CGRect=dddd}@:q")
        .inst("rectOfColumn:", tv_rect_of_col as *const (), "{CGRect=dddd}@:q")
        .inst("frameOfCellAtColumn:row:", tv_frame_cell as *const (), "{CGRect=dddd}@:qq")
        .inst("rowAtPoint:", tv_row_at_pt as *const (), "q@:{CGPoint=dd}")
        .inst("columnAtPoint:", tv_col_at_pt as *const (), "q@:{CGPoint=dd}")
        .inst("rowsInRect:", tv_rows_in_rect as *const (), "{_NSRange=QQ}@:{CGRect=dddd}")
        .inst("rowViewAtRow:makeIfNecessary:", tv_row_view_at as *const (), "@@:qB")
        .inst("viewAtColumn:row:makeIfNecessary:", tv_view_at_col_row as *const (), "@@:qqB")
        .inst("rowForView:", tv_row_for_view as *const (), "q@:@")
        .inst("columnForView:", ret_zero1 as *const (), "q@:@")
        .inst("scrollRowToVisible:", nop1 as *const (), "v@:q")
        .inst("deselectAll:", tv_deselect_all as *const (), "v@:@")
        .inst("deselectRow:", tv_deselect_row as *const (), "v@:q")
        .inst("selectRowIndexes:byExtendingSelection:", tv_select_rows as *const (), "v@:@B")
        .inst("registerNib:forIdentifier:", tv_register_nib as *const (), "v@:@@")
        .inst("registeredNibsByIdentifier", tv_registered_nibs as *const (), "@@:")
        .inst("makeViewWithIdentifier:owner:", tv_make_view as *const (), "@@:@@")
        .inst("setDoubleAction:", tv_set_double_action as *const (), "v@::")
        .inst("doubleAction", tv_double_action as *const (), ":@:")
        .inst("setDraggingSourceOperationMask:forLocal:", nop2 as *const (), "v@:QB")
        .inst("layout", tv_layout as *const (), "v@:")
        .inst("viewWillDraw", tv_will_draw as *const (), "v@:")
        .inst("mouseDown:", tv_mouse_down as *const (), "v@:@")
        .inst("drawRect:", tv_draw_rect as *const (), "v@:{CGRect=dddd}");

    let _ = sub("NSOutlineView", "NSTableView")
        .inst("initWithCoder:", ov_init_coder as *const (), "@@:@")
        .inst("outlineTableColumn", ov_outline_col as *const (), "@@:")
        .inst("setOutlineTableColumn:", ov_set_outline_col as *const (), "v@:@")
        .inst("indentationPerLevel", ov_indent as *const (), "d@:")
        .inst("setIndentationPerLevel:", ov_set_indent as *const (), "v@:d")
        .inst("indentationMarkerFollowsCell", ret_yes as *const (), "B@:")
        .inst("setIndentationMarkerFollowsCell:", nop1 as *const (), "v@:B")
        .inst("autoresizesOutlineColumn", ret_yes as *const (), "B@:")
        .inst("setAutoresizesOutlineColumn:", nop1 as *const (), "v@:B")
        .inst("autosaveExpandedItems", ret_no as *const (), "B@:")
        .inst("setAutosaveExpandedItems:", nop1 as *const (), "v@:B")
        .inst("stronglyReferencesItems", ret_yes as *const (), "B@:")
        .inst("setStronglyReferencesItems:", nop1 as *const (), "v@:B")
        .inst("reloadData", ov_reload_data as *const (), "v@:")
        .inst("expandItem:", ov_expand as *const (), "v@:@")
        .inst("expandItem:expandChildren:", ov_expand_children as *const (), "v@:@B")
        .inst("collapseItem:", ov_collapse as *const (), "v@:@")
        .inst("collapseItem:collapseChildren:", ov_collapse_children as *const (), "v@:@B")
        .inst("reloadItem:", ov_reload_item as *const (), "v@:@")
        .inst("reloadItem:reloadChildren:", ov_reload_item_children as *const (), "v@:@B")
        .inst("itemAtRow:", ov_item_at_row as *const (), "@@:q")
        .inst("rowForItem:", ov_row_for_item as *const (), "q@:@")
        .inst("levelForItem:", ov_level_for_item as *const (), "q@:@")
        .inst("levelForRow:", ov_level_for_row as *const (), "q@:q")
        .inst("parentForItem:", ov_parent_for_item as *const (), "@@:@")
        .inst("childIndexForItem:", ov_child_idx_for_item as *const (), "q@:@")
        .inst("child:ofItem:", ov_child_of_item as *const (), "@@:q@")
        .inst("numberOfChildrenOfItem:", ov_num_children_of_item as *const (), "q@:@")
        .inst("isExpandable:", ov_is_expandable as *const (), "B@:@")
        .inst("isItemExpanded:", ov_is_expanded as *const (), "B@:@")
        .inst("frameOfOutlineCellAtRow:", ov_frame_outline_cell as *const (), "{CGRect=dddd}@:q")
        .inst("layout", ov_layout as *const (), "v@:")
        .inst("viewWillDraw", ov_will_draw as *const (), "v@:")
        .inst("mouseDown:", ov_mouse_down as *const (), "v@:@");

    let _ = root("NSCollectionViewLayoutAttributes")
        .meta("layoutAttributesForItemWithIndexPath:", cvla_for_item as *const (), "@@:@")
        .meta("layoutAttributesForSupplementaryViewOfKind:withIndexPath:", cvla_for_supp as *const (), "@@:@@")
        .meta("layoutAttributesForInterItemGapBeforeIndexPath:", cvla_for_item as *const (), "@@:@")
        .inst("init", init_self as *const (), "@@:")
        .inst("frame", cvla_frame as *const (), "{CGRect=dddd}@:")
        .inst("setFrame:", cvla_set_frame as *const (), "v@:{CGRect=dddd}")
        .inst("size", cvla_size as *const (), "{CGSize=dd}@:")
        .inst("setSize:", cvla_set_size as *const (), "v@:{CGSize=dd}")
        .inst("alpha", cvla_alpha as *const (), "d@:")
        .inst("setAlpha:", cvla_set_alpha as *const (), "v@:d")
        .inst("zIndex", cvla_z as *const (), "q@:")
        .inst("setZIndex:", cvla_set_z as *const (), "v@:q")
        .inst("isHidden", cvla_hidden as *const (), "B@:")
        .inst("setHidden:", cvla_set_hidden as *const (), "v@:B")
        .inst("indexPath", cvla_index_path as *const (), "@@:")
        .inst("setIndexPath:", cvla_set_index_path as *const (), "v@:@")
        .inst("representedElementCategory", cvla_cat as *const (), "q@:")
        .inst("representedElementKind", cvla_kind as *const (), "@@:")
        .inst("copyWithZone:", cvla_copy as *const (), "@@:^v");

    let _ = root("NSCollectionViewLayout")
        .inst("init", init_self as *const (), "@@:")
        .inst("initWithCoder:", cvl_init_coder as *const (), "@@:@")
        .inst("collectionView", cvl_owner as *const (), "@@:")
        .inst("invalidateLayout", cvl_invalidate as *const (), "v@:")
        .inst("invalidateLayoutWithContext:", cvl_invalidate1 as *const (), "v@:@")
        .inst("prepareLayout", nop as *const (), "v@:")
        .inst("collectionViewContentSize", cvl_content_size as *const (), "{CGSize=dd}@:")
        .inst("layoutAttributesForElementsInRect:", cvl_attrs_rect as *const (), "@@:{CGRect=dddd}")
        .inst("layoutAttributesForItemAtIndexPath:", cvl_attr_at as *const (), "@@:@")
        .inst("layoutAttributesForSupplementaryViewOfKind:atIndexPath:", ret_zero2 as *const (), "@@:@@")
        .inst("shouldInvalidateLayoutForBoundsChange:", cvl_should_inval as *const (), "B@:{CGRect=dddd}");

    let _ = sub("NSCollectionViewFlowLayout", "NSCollectionViewLayout")
        .inst("initWithCoder:", cvfl_init_coder as *const (), "@@:@")
        .inst("scrollDirection", cvfl_dir as *const (), "q@:")
        .inst("setScrollDirection:", cvfl_set_dir as *const (), "v@:q")
        .inst("minimumLineSpacing", cvfl_line_sp as *const (), "d@:")
        .inst("setMinimumLineSpacing:", cvfl_set_line_sp as *const (), "v@:d")
        .inst("minimumInteritemSpacing", cvfl_item_sp as *const (), "d@:")
        .inst("setMinimumInteritemSpacing:", cvfl_set_item_sp as *const (), "v@:d")
        .inst("itemSize", cvfl_item_sz as *const (), "{CGSize=dd}@:")
        .inst("setItemSize:", cvfl_set_item_sz as *const (), "v@:{CGSize=dd}")
        .inst("estimatedItemSize", cvfl_est_sz as *const (), "{CGSize=dd}@:")
        .inst("setEstimatedItemSize:", cvfl_set_est_sz as *const (), "v@:{CGSize=dd}")
        .inst("headerReferenceSize", cvfl_hdr_sz as *const (), "{CGSize=dd}@:")
        .inst("setHeaderReferenceSize:", cvfl_set_hdr_sz as *const (), "v@:{CGSize=dd}")
        .inst("footerReferenceSize", cvfl_ftr_sz as *const (), "{CGSize=dd}@:")
        .inst("setFooterReferenceSize:", cvfl_set_ftr_sz as *const (), "v@:{CGSize=dd}")
        .inst("sectionInset", cvfl_insets as *const (), "{NSEdgeInsets=dddd}@:")
        .inst("setSectionInset:", cvfl_set_insets as *const (), "v@:{NSEdgeInsets=dddd}")
        .inst("sectionHeadersPinToVisibleBounds", cvfl_pin_hdr as *const (), "B@:")
        .inst("setSectionHeadersPinToVisibleBounds:", cvfl_set_pin_hdr as *const (), "v@:B")
        .inst("sectionFootersPinToVisibleBounds", cvfl_pin_ftr as *const (), "B@:")
        .inst("setSectionFootersPinToVisibleBounds:", cvfl_set_pin_ftr as *const (), "v@:B")
        .inst("sectionAtIndexIsCollapsed:", ret_no1 as *const (), "B@:Q")
        .inst("collapseSectionAtIndex:", nop1 as *const (), "v@:Q")
        .inst("expandSectionAtIndex:", nop1 as *const (), "v@:Q");

    let _ = sub("NSCollectionViewGridLayout", "NSCollectionViewLayout");

    let _ = sub("NSCollectionView", "NSView")
        .inst("initWithFrame:", colv_init_frame as *const (), "@@:{CGRect=dddd}")
        .inst("initWithCoder:", colv_init_coder as *const (), "@@:@")
        .inst("isFlipped", ret_yes as *const (), "B@:")
        .inst("delegate", colv_delegate as *const (), "@@:")
        .inst("setDelegate:", colv_set_delegate as *const (), "v@:@")
        .inst("dataSource", colv_datasource as *const (), "@@:")
        .inst("setDataSource:", colv_set_datasource as *const (), "v@:@")
        .inst("collectionViewLayout", cvl_get as *const (), "@@:")
        .inst("setCollectionViewLayout:", cvl_set as *const (), "v@:@")
        .inst("reloadData", colv_reload_data as *const (), "v@:")
        .inst("reloadSections:", colv_reload_sections as *const (), "v@:@")
        .inst("reloadItemsAtIndexPaths:", colv_reload_items as *const (), "v@:@")
        .inst("numberOfSections", colv_num_sections as *const (), "q@:")
        .inst("numberOfItemsInSection:", colv_num_items_in_sec as *const (), "q@:q")
        .inst("backgroundColors", colv_bg_colors as *const (), "@@:")
        .inst("setBackgroundColors:", colv_set_bg_colors as *const (), "v@:@")
        .inst("backgroundView", ret_zero as *const (), "@@:")
        .inst("setBackgroundView:", nop1 as *const (), "v@:@")
        .inst("backgroundViewScrollsWithContent", ret_no as *const (), "B@:")
        .inst("setBackgroundViewScrollsWithContent:", nop1 as *const (), "v@:B")
        .inst("isSelectable", colv_selectable as *const (), "B@:")
        .inst("setSelectable:", colv_set_selectable as *const (), "v@:B")
        .inst("allowsMultipleSelection", colv_multi_sel as *const (), "B@:")
        .inst("setAllowsMultipleSelection:", colv_set_multi_sel as *const (), "v@:B")
        .inst("allowsEmptySelection", colv_empty_sel as *const (), "B@:")
        .inst("setAllowsEmptySelection:", colv_set_empty_sel as *const (), "v@:B")
        .inst("selectionIndexPaths", colv_sel_paths as *const (), "@@:")
        .inst("setSelectionIndexPaths:", colv_set_sel_paths as *const (), "v@:@")
        .inst("selectionIndexes", tv_empty_idx as *const (), "@@:")
        .inst("setSelectionIndexes:", nop1 as *const (), "v@:@")
        .inst("selectItemsAtIndexPaths:scrollPosition:", colv_select_paths as *const (), "v@:@Q")
        .inst("scrollToItemsAtIndexPaths:scrollPosition:", nop2 as *const (), "v@:@Q")
        .inst("deselectItemsAtIndexPaths:", colv_deselect_paths as *const (), "v@:@")
        .inst("deselectAll:", colv_deselect_all as *const (), "v@:@")
        .inst("insertSections:", colv_reload_sections as *const (), "v@:@")
        .inst("deleteSections:", colv_reload_sections as *const (), "v@:@")
        .inst("moveSection:toSection:", colv_move_sec as *const (), "v@:qq")
        .inst("insertItemsAtIndexPaths:", colv_reload_items as *const (), "v@:@")
        .inst("deleteItemsAtIndexPaths:", colv_reload_items as *const (), "v@:@")
        .inst("moveItemAtIndexPath:toIndexPath:", colv_move_item as *const (), "v@:@@")
        .inst("performBatchUpdates:completionHandler:", cv_batch_updates as *const (), "v@:@?@?")
        .inst("visibleItems", colv_visible_items as *const (), "@@:")
        .inst("indexPathsForVisibleItems", colv_visible_paths as *const (), "@@:")
        .inst("visibleSupplementaryViewsOfKind:", cv_empty_arr1 as *const (), "@@:@")
        .inst("indexPathsForVisibleSupplementaryElementsOfKind:", cv_empty_set1 as *const (), "@@:@")
        .inst("supplementaryViewForElementKind:atIndexPath:", colv_supp_at as *const (), "@@:@@")
        .inst("layoutAttributesForItemAtIndexPath:", colv_attr_at as *const (), "@@:@")
        .inst("setDraggingSourceOperationMask:forLocal:", nop2 as *const (), "v@:QB")
        .inst("prefetchDataSource", ret_zero as *const (), "@@:")
        .inst("setPrefetchDataSource:", nop1 as *const (), "v@:@")
        .inst("itemAtIndexPath:", colv_item_at as *const (), "@@:@")
        .inst("itemAtIndex:", colv_item_at_idx as *const (), "@@:Q")
        .inst("indexPathForItem:", colv_path_for_item as *const (), "@@:@")
        .inst("indexPathForItemAtPoint:", colv_path_at_pt as *const (), "@@:{CGPoint=dd}")
        .inst("frameForItemAtIndex:", colv_frame_at_idx as *const (), "{CGRect=dddd}@:Q")
        .inst("makeItemWithIdentifier:forIndexPath:", colv_make_item as *const (), "@@:@@")
        .inst("makeSupplementaryViewOfKind:withIdentifier:forIndexPath:", colv_make_supp as *const (), "@@:@@@")
        .inst("registerNib:forItemWithIdentifier:", colv_reg_nib as *const (), "v@:@@")
        .inst("registerClass:forItemWithIdentifier:", colv_reg_cls as *const (), "v@:#@")
        .inst("registerNib:forSupplementaryViewOfKind:withIdentifier:", colv_reg_supp_nib as *const (), "v@:@@@")
        .inst("registerClass:forSupplementaryViewOfKind:withIdentifier:", colv_reg_supp_cls as *const (), "v@:#@@")
        .inst("content", colv_content as *const (), "@@:")
        .inst("setContent:", colv_set_content as *const (), "v@:@")
        .inst("layout", colv_layout as *const (), "v@:")
        .inst("viewWillDraw", colv_will_draw as *const (), "v@:")
        .inst("mouseDown:", colv_mouse_down as *const (), "v@:@")
        .inst("drawRect:", colv_draw_rect as *const (), "v@:{CGRect=dddd}");

    let _ = sub("NSStackViewContainer", "NSView")
        .inst("initWithCoder:", stvc_init_coder as *const (), "@@:@");

    let _ = sub("NSStackView", "NSView")
        .meta("stackViewWithViews:", stv_with_views as *const (), "@@:@")
        .inst("initWithCoder:", stv_init_coder as *const (), "@@:@")
        .inst("orientation", stv_orient as *const (), "q@:")
        .inst("setOrientation:", stv_set_orient as *const (), "v@:q")
        .inst("alignment", stv_align as *const (), "q@:")
        .inst("setAlignment:", stv_set_align as *const (), "v@:q")
        .inst("distribution", stv_dist as *const (), "q@:")
        .inst("setDistribution:", stv_set_dist as *const (), "v@:q")
        .inst("spacing", stv_spacing as *const (), "d@:")
        .inst("setSpacing:", stv_set_spacing as *const (), "v@:d")
        .inst("arrangedSubviews", stv_arranged as *const (), "@@:")
        .inst("views", stv_arranged as *const (), "@@:")
        .inst("viewsInGravity:", stv_views_grav as *const (), "@@:q")
        .inst("addArrangedSubview:", stv_add as *const (), "v@:@")
        .inst("insertArrangedSubview:atIndex:", stv_insert as *const (), "v@:@q")
        .inst("removeArrangedSubview:", stv_remove as *const (), "v@:@")
        .inst("addView:inGravity:", stv_add_grav as *const (), "v@:@q")
        .inst("insertView:atIndex:inGravity:", stv_insert_grav as *const (), "v@:@Qq")
        .inst("removeView:", stv_remove as *const (), "v@:@")
        .inst("setViews:inGravity:", stv_set_views_grav as *const (), "v@:@q")
        .inst("huggingPriorityForOrientation:", stv_hug as *const (), "f@:q")
        .inst("setHuggingPriority:forOrientation:", stv_set_hug as *const (), "v@:fq")
        .inst("clippingResistancePriorityForOrientation:", stv_clip as *const (), "f@:q")
        .inst("setClippingResistancePriority:forOrientation:", stv_set_clip as *const (), "v@:fq")
        .inst("visibilityPriorityForView:", stv_vis as *const (), "f@:@")
        .inst("setVisibilityPriority:forView:", stv_set_vis as *const (), "v@:f@")
        .inst("detachesHiddenViews", stv_detaches as *const (), "B@:")
        .inst("setDetachesHiddenViews:", stv_set_detaches as *const (), "v@:B")
        .inst("edgeInsets", stv_insets as *const (), "{NSEdgeInsets=dddd}@:")
        .inst("setEdgeInsets:", stv_set_insets as *const (), "v@:{NSEdgeInsets=dddd}")
        .inst("customSpacingAfterView:", stv_custom_sp as *const (), "d@:@")
        .inst("setCustomSpacing:afterView:", stv_set_custom_sp as *const (), "v@:d@")
        .inst("intrinsicContentSize", stv_intrinsic as *const (), "{CGSize=dd}@:")
        .inst("fittingSize", stv_intrinsic as *const (), "{CGSize=dd}@:")
        .inst("layout", stv_layout as *const (), "v@:");

    let _ = sub("NSBox", "NSView")
        .inst("initWithCoder:", box_init_coder as *const (), "@@:@")
        .inst("boxType", box_type as *const (), "Q@:")
        .inst("setBoxType:", box_set_type as *const (), "v@:Q")
        .inst("borderType", box_border_type as *const (), "Q@:")
        .inst("setBorderType:", box_set_border_type as *const (), "v@:Q")
        .inst("titlePosition", box_title_pos as *const (), "Q@:")
        .inst("setTitlePosition:", box_set_title_pos as *const (), "v@:Q")
        .inst("title", box_title as *const (), "@@:")
        .inst("setTitle:", box_set_title as *const (), "v@:@")
        .inst("isTransparent", box_transparent as *const (), "B@:")
        .inst("setTransparent:", box_set_transparent as *const (), "v@:B")
        .inst("fillColor", box_fill_color as *const (), "@@:")
        .inst("setFillColor:", box_set_fill_color as *const (), "v@:@")
        .inst("borderColor", box_border_color as *const (), "@@:")
        .inst("setBorderColor:", box_set_border_color as *const (), "v@:@")
        .inst("borderWidth", box_border_width as *const (), "d@:")
        .inst("setBorderWidth:", box_set_border_width as *const (), "v@:d")
        .inst("cornerRadius", box_corner_radius as *const (), "d@:")
        .inst("setCornerRadius:", box_set_corner_radius as *const (), "v@:d")
        .inst("contentViewMargins", box_margins as *const (), "{CGSize=dd}@:")
        .inst("setContentViewMargins:", box_set_margins as *const (), "v@:{CGSize=dd}")
        .inst("contentView", box_content as *const (), "@@:")
        .inst("setContentView:", box_set_content as *const (), "v@:@")
        .inst("intrinsicContentSize", box_intrinsic as *const (), "{CGSize=dd}@:")
        .inst("drawRect:", box_draw_rect as *const (), "v@:{CGRect=dddd}");

    let _ = sub("NSProgressIndicator", "NSView")
        .inst("initWithCoder:", pi_init_coder as *const (), "@@:@")
        .inst("isIndeterminate", pi_indet as *const (), "B@:")
        .inst("setIndeterminate:", pi_set_indet as *const (), "v@:B")
        .inst("style", pi_style as *const (), "Q@:")
        .inst("setStyle:", pi_set_style as *const (), "v@:Q")
        .inst("controlSize", pi_csize as *const (), "Q@:")
        .inst("setControlSize:", pi_set_csize as *const (), "v@:Q")
        .inst("doubleValue", pi_val as *const (), "d@:")
        .inst("setDoubleValue:", pi_set_val as *const (), "v@:d")
        .inst("minValue", pi_min as *const (), "d@:")
        .inst("setMinValue:", pi_set_min as *const (), "v@:d")
        .inst("maxValue", pi_max as *const (), "d@:")
        .inst("setMaxValue:", pi_set_max as *const (), "v@:d")
        .inst("isDisplayedWhenStopped", pi_disp_stopped as *const (), "B@:")
        .inst("setDisplayedWhenStopped:", pi_set_disp_stopped as *const (), "v@:B")
        .inst("usesThreadedAnimation", ret_no as *const (), "B@:")
        .inst("setUsesThreadedAnimation:", nop1 as *const (), "v@:B")
        .inst("startAnimation:", pi_start as *const (), "v@:@")
        .inst("stopAnimation:", pi_stop as *const (), "v@:@")
        .inst("intrinsicContentSize", pi_intrinsic as *const (), "{CGSize=dd}@:")
        .inst("drawRect:", pi_draw_rect as *const (), "v@:{CGRect=dddd}");

    let _ = sub("NSSliderCell", "NSActionCell");
    let _ = sub("NSSlider", "NSControl")
        .inst("minValue", tv_zero_d as *const (), "d@:")
        .inst("setMinValue:", nop1 as *const (), "v@:d")
        .inst("maxValue", tv_row_h_default as *const (), "d@:")
        .inst("setMaxValue:", nop1 as *const (), "v@:d");
    let _ = sub("NSStepperCell", "NSActionCell");
    let _ = sub("NSStepper", "NSControl");
    let _ = sub("NSColorWell", "NSControl");
    let _ = sub("NSDatePicker", "NSControl");
    let _ = sub("NSLevelIndicator", "NSControl");
    let _ = sub("NSTableCellView", "NSView")
        .inst("textField", tcv_tf as *const (), "@@:")
        .inst("setTextField:", tcv_set_tf as *const (), "v@:@")
        .inst("imageView", tcv_iv as *const (), "@@:")
        .inst("setImageView:", tcv_set_iv as *const (), "v@:@")
        .inst("objectValue", tcv_ov as *const (), "@@:")
        .inst("setObjectValue:", tcv_set_ov as *const (), "v@:@")
        .inst("backgroundStyle", ret_zero as *const (), "q@:")
        .inst("setBackgroundStyle:", nop1 as *const (), "v@:q")
        .inst("rowSizeStyle", ret_zero as *const (), "q@:")
        .inst("setRowSizeStyle:", nop1 as *const (), "v@:q");

    let _ = root("NSGestureRecognizer")
        .inst("init", init_self as *const (), "@@:")
        .inst("initWithTarget:action:", gr_init_ta as *const (), "@@:@:")
        .inst("initWithCoder:", gr_init_coder as *const (), "@@:@")
        .inst("target", gr_target as *const (), "@@:")
        .inst("setTarget:", gr_set_target as *const (), "v@:@")
        .inst("action", gr_action as *const (), ":@:")
        .inst("setAction:", gr_set_action as *const (), "v@::")
        .inst("delegate", gr_delegate as *const (), "@@:")
        .inst("setDelegate:", gr_set_delegate as *const (), "v@:@")
        .inst("isEnabled", gr_enabled as *const (), "B@:")
        .inst("setEnabled:", gr_set_enabled as *const (), "v@:B")
        .inst("state", ret_zero as *const (), "q@:")
        .inst("view", ret_zero as *const (), "@@:")
        .inst("locationInView:", gr_loc as *const (), "{CGPoint=dd}@:@");
    let _ = sub("NSClickGestureRecognizer", "NSGestureRecognizer")
        .inst("numberOfClicksRequired", ret_yes as *const (), "q@:")
        .inst("setNumberOfClicksRequired:", nop1 as *const (), "v@:q")
        .inst("buttonMask", ret_yes as *const (), "Q@:")
        .inst("setButtonMask:", nop1 as *const (), "v@:Q");
    let _ = sub("NSPanGestureRecognizer", "NSGestureRecognizer")
        .inst("buttonMask", ret_yes as *const (), "Q@:")
        .inst("setButtonMask:", nop1 as *const (), "v@:Q")
        .inst("translationInView:", gr_loc as *const (), "{CGPoint=dd}@:@")
        .inst("setTranslation:inView:", nop_p_o as *const (), "v@:{CGPoint=dd}@")
        .inst("velocityInView:", gr_loc as *const (), "{CGPoint=dd}@:@");
    let _ = sub("NSPressGestureRecognizer", "NSGestureRecognizer");
    let _ = sub("NSMagnificationGestureRecognizer", "NSGestureRecognizer");
    let _ = sub("NSRotationGestureRecognizer", "NSGestureRecognizer");

    let vw = class("NSView");
    if vw != 0 {
        objc::add_method(vw, "gestureRecognizers", v_gestures as u64, "@@:", false);
        objc::add_method(vw, "setGestureRecognizers:", v_set_gestures as u64, "v@:@", false);
        objc::add_method(vw, "addGestureRecognizer:", v_add_gesture as u64, "v@:@", false);
        objc::add_method(vw, "removeGestureRecognizer:", v_rm_gesture as u64, "v@:@", false);
    }
}

// ---------------------------------------------------------------------------
// Gesture Recognizer helpers

#[derive(Default)]
struct GestureState {
    target: u64,
    action: u64,
    delegate: u64,
    enabled: bool,
}
fn grs(obj: u64) -> Option<&'static mut GestureState> {
    st_of::<GestureState>(obj, "NSGestureRecognizer")
}
unsafe extern "C" fn gr_init_ta(this: u64, _: u64, target: u64, action: u64) -> u64 {
    if let Some(s) = grs(this) {
        s.target = target;
        s.action = action;
        s.enabled = true;
    }
    this
}
unsafe extern "C" fn gr_init_coder(this: u64, _: u64, coder: u64) -> u64 {
    let target = super::nib::coder_object(coder, "NSGestureRecognizer.target");
    let del = super::nib::coder_object(coder, "NSGestureRecognizer.delegate");
    let act = super::nib::coder_string(coder, "NSGestureRecognizer.action")
        .map(|a| objc::selector(&a))
        .unwrap_or(0);
    let dis = super::nib::coder_bool(coder, "NSGestureRecognizer.disabled").unwrap_or(false);
    if let Some(s) = grs(this) {
        s.target = target;
        s.delegate = del;
        s.action = act;
        s.enabled = !dis;
    }
    this
}
unsafe extern "C" fn gr_target(this: u64, _: u64) -> u64 { grs(this).map(|s| s.target).unwrap_or(0) }
unsafe extern "C" fn gr_set_target(this: u64, _: u64, t: u64) { if let Some(s) = grs(this) { s.target = t; } }
unsafe extern "C" fn gr_action(this: u64, _: u64) -> u64 { grs(this).map(|s| s.action).unwrap_or(0) }
unsafe extern "C" fn gr_set_action(this: u64, _: u64, a: u64) { if let Some(s) = grs(this) { s.action = a; } }
unsafe extern "C" fn gr_delegate(this: u64, _: u64) -> u64 { grs(this).map(|s| s.delegate).unwrap_or(0) }
unsafe extern "C" fn gr_set_delegate(this: u64, _: u64, d: u64) { if let Some(s) = grs(this) { s.delegate = d; } }
unsafe extern "C" fn gr_enabled(this: u64, _: u64) -> u64 { yes(grs(this).map(|s| s.enabled).unwrap_or(true)) }
unsafe extern "C" fn gr_set_enabled(this: u64, _: u64, e: u8) { if let Some(s) = grs(this) { s.enabled = e != 0; } }
unsafe extern "C" fn gr_loc(_: u64, _: u64, _: u64) -> NSPoint { point(0.0, 0.0) }
unsafe extern "C" fn nop_p_o(_: u64, _: u64, _: NSPoint, _: u64) {}
unsafe extern "C" fn nop_r(_: u64, _: u64, _: NSRect) {}

unsafe extern "C" fn v_gestures(this: u64, _: u64) -> u64 {
    array_of(&view::vs(this).map(|v| v.gestures.clone()).unwrap_or_default())
}
unsafe extern "C" fn v_set_gestures(this: u64, _: u64, arr: u64) {
    if let Some(v) = view::vs(this) {
        for old in std::mem::take(&mut v.gestures) {
            release_obj(old);
        }
    }
    if arr != 0 {
        let n = unsafe { objc::msg_send(arr, "count", &[]) };
        for i in 0..n {
            let g = unsafe { objc::msg_send(arr, "objectAtIndex:", &[i]) };
            unsafe { v_add_gesture(this, 0, g) };
        }
    }
}
unsafe extern "C" fn v_add_gesture(this: u64, _: u64, g: u64) {
    if g == 0 { return; }
    let already = view::vs(this).map(|v| v.gestures.contains(&g)).unwrap_or(false);
    if !already {
        retain_obj(g);
        if let Some(v) = view::vs(this) {
            v.gestures.push(g);
        }
    }
}
unsafe extern "C" fn v_rm_gesture(this: u64, _: u64, g: u64) {
    let had = view::vs(this).map(|v| v.gestures.contains(&g)).unwrap_or(false);
    if let Some(v) = view::vs(this) {
        v.gestures.retain(|x| *x != g);
    }
    if had {
        release_obj(g);
    }
}

// ---------------------------------------------------------------------------
// Cell / Control / Button / ImageView / TextField methods

unsafe extern "C" fn bis_init_coder(this: u64, _: u64, coder: u64) -> u64 {
    let name = super::nib::coder_string(coder, "NSImageName").unwrap_or_default();
    release_obj(this);
    if name.is_empty() {
        return 0;
    }
    let img = unsafe { objc::msg_send(class("NSImage"), "imageNamed:", &[ns(&name)]) };
    retain_obj(img);
    img
}

fn cell_key(obj: u64) -> u64 {
    let custom = with_cell(obj, |c| c.custom_cell);
    if custom != 0 { custom } else { obj }
}

unsafe extern "C" fn c_init(this: u64, _: u64) -> u64 { with_cell(this, |_| {}); this }
unsafe extern "C" fn c_init_text(this: u64, _: u64, s: u64) -> u64 {
    let txt = text(s);
    with_cell(this, |c| { c.title = txt.clone(); c.string_value = txt; });
    this
}
unsafe extern "C" fn c_init_image(this: u64, _: u64, img: u64) -> u64 {
    retain_obj(img);
    with_cell(this, |c| c.image = img);
    this
}
unsafe extern "C" fn c_init_coder(this: u64, _: u64, coder: u64) -> u64 {
    let raw_contents = super::nib::coder_object(coder, "NSContents");
    let (contents_str, contents_img) = if raw_contents != 0 && is_kind(raw_contents, "NSImage") {
        (None, raw_contents)
    } else if raw_contents != 0 {
        (Some(text(raw_contents)), 0)
    } else {
        (
            super::nib::coder_string(coder, "NSNormalTitle")
                .or_else(|| super::nib::coder_string(coder, "NSTitle")),
            0,
        )
    };
    let font = {
        let f = super::nib::coder_object(coder, "NSSupport");
        if f != 0 && is_kind(f, "NSFont") {
            f
        } else {
            super::nib::coder_object(coder, "NSFont")
        }
    };
    let normal_img = super::nib::coder_object(coder, "NSNormalImage");
    let img = if normal_img != 0 { normal_img } else { contents_img };
    let tc = super::nib::coder_object(coder, "NSTextColor");
    let bg = super::nib::coder_object(coder, "NSBackgroundColor");
    let ph = super::nib::coder_string(coder, "NSPlaceholderString");
    let bezel = super::nib::coder_int(coder, "NSBezelStyle");
    let scale = super::nib::coder_int(coder, "NSScale");
    let flags = super::nib::coder_int(coder, "NSCellFlags").unwrap_or(0) as u64;
    let flags2 = super::nib::coder_int(coder, "NSCellFlags2").unwrap_or(0) as u64;
    with_cell(this, |c| {
        if let Some(t) = contents_str {
            c.title = t.clone();
            c.string_value = t;
        }
        if font != 0 {
            retain_obj(font);
            c.font = font;
        }
        if img != 0 {
            retain_obj(img);
            c.image = img;
        }
        if tc != 0 {
            retain_obj(tc);
            c.text_color = tc;
        }
        if bg != 0 {
            retain_obj(bg);
            c.background_color = bg;
        }
        if let Some(p) = ph {
            c.placeholder_string = p;
        }
        if let Some(b) = bezel {
            c.bezel_style = b as u64;
        }
        if let Some(sc) = scale {
            c.image_scaling = sc as u64;
        }
        if flags != 0 {
            c.bordered = (flags & 0x0080_0000) != 0 || is_kind(this, "NSButtonCell");
            c.bezeled = (flags & 0x0040_0000) != 0;
        }
        if flags2 != 0 {
            let al = (flags2 >> 26) & 0x7;
            if al <= 4 {
                c.alignment = al as i64;
            }
        }
    });
    this
}

fn mark_ctrl_dirty(this: u64) {
    if view::is_view(this) {
        view::set_needs_display(this, None);
    }
}

unsafe extern "C" fn c_title(this: u64, _: u64) -> u64 { let s = with_cell(cell_key(this), |c| c.title.clone()); ns(&s) }
unsafe extern "C" fn c_set_title(this: u64, _: u64, s: u64) {
    let t = text(s);
    let k = cell_key(this);
    with_cell(k, |c| c.title = t.clone());
    if k != this { with_cell(this, |c| c.title = t); }
    mark_ctrl_dirty(this);
}
unsafe extern "C" fn c_attr_title(this: u64, cmd: u64) -> u64 {
    let t = unsafe { c_title(this, cmd) };
    let cls = class("NSAttributedString");
    if cls != 0 {
        let obj = unsafe { objc::msg_send(cls, "alloc", &[]) };
        objc::push_autorelease(unsafe { objc::msg_send(obj, "initWithString:", &[t]) })
    } else {
        t
    }
}
unsafe extern "C" fn c_set_attr_title(this: u64, cmd: u64, attr: u64) {
    if attr == 0 {
        unsafe { c_set_title(this, cmd, 0) };
        return;
    }
    let s = unsafe { objc::msg_send(attr, "string", &[]) };
    unsafe { c_set_title(this, cmd, if s != 0 { s } else { attr }) };
}
unsafe extern "C" fn c_str(this: u64, _: u64) -> u64 { let s = with_cell(cell_key(this), |c| c.string_value.clone()); ns(&s) }
unsafe extern "C" fn c_set_str(this: u64, _: u64, s: u64) {
    let t = text(s);
    let k = cell_key(this);
    with_cell(k, |c| c.string_value = t.clone());
    if k != this { with_cell(this, |c| c.string_value = t); }
    mark_ctrl_dirty(this);
}
unsafe extern "C" fn c_int(this: u64, _: u64) -> i32 { with_cell(cell_key(this), |c| c.string_value.trim().parse().unwrap_or(0)) }
unsafe extern "C" fn c_set_int(this: u64, _: u64, v: i32) { with_cell(cell_key(this), |c| c.string_value = v.to_string()); mark_ctrl_dirty(this); }
unsafe extern "C" fn c_integer(this: u64, _: u64) -> i64 { with_cell(cell_key(this), |c| c.string_value.trim().parse().unwrap_or(0)) }
unsafe extern "C" fn c_set_integer(this: u64, _: u64, v: i64) { with_cell(cell_key(this), |c| c.string_value = v.to_string()); mark_ctrl_dirty(this); }
unsafe extern "C" fn c_double(this: u64, _: u64) -> f64 { with_cell(cell_key(this), |c| c.string_value.trim().parse().unwrap_or(0.0)) }
unsafe extern "C" fn c_set_double(this: u64, _: u64, v: f64) { with_cell(cell_key(this), |c| c.string_value = v.to_string()); mark_ctrl_dirty(this); }
unsafe extern "C" fn c_float(this: u64, _: u64) -> f32 { with_cell(cell_key(this), |c| c.string_value.trim().parse().unwrap_or(0.0)) }
unsafe extern "C" fn c_set_float(this: u64, _: u64, v: f32) { with_cell(cell_key(this), |c| c.string_value = v.to_string()); mark_ctrl_dirty(this); }
unsafe extern "C" fn c_obj(this: u64, _: u64) -> u64 {
    let (o, s) = with_cell(cell_key(this), |c| (c.object_value, c.string_value.clone()));
    if o != 0 { o } else { ns(&s) }
}
unsafe extern "C" fn c_set_obj(this: u64, _: u64, o: u64) {
    retain_obj(o);
    let k = cell_key(this);
    let txt = if o != 0 && is_kind(o, "NSString") { Some(text(o)) } else { None };
    let old = with_cell(k, |c| {
        if let Some(t) = txt { c.string_value = t; }
        std::mem::replace(&mut c.object_value, o)
    });
    if old != 0 && old != o { release_obj(old); }
    mark_ctrl_dirty(this);
}
unsafe extern "C" fn c_target(this: u64, _: u64) -> u64 {
    let t = with_cell(this, |c| c.target);
    if t != 0 { t } else { with_cell(cell_key(this), |c| c.target) }
}
unsafe extern "C" fn c_set_target(this: u64, _: u64, t: u64) {
    with_cell(this, |c| c.target = t);
    let k = cell_key(this);
    if k != this { with_cell(k, |c| c.target = t); }
}
unsafe extern "C" fn c_action(this: u64, _: u64) -> u64 {
    let a = with_cell(this, |c| c.action);
    if a != 0 { a } else { with_cell(cell_key(this), |c| c.action) }
}
unsafe extern "C" fn c_set_action(this: u64, _: u64, a: u64) {
    with_cell(this, |c| c.action = a);
    let k = cell_key(this);
    if k != this { with_cell(k, |c| c.action = a); }
}
unsafe extern "C" fn c_tag(this: u64, _: u64) -> i64 { with_cell(cell_key(this), |c| c.tag) }
unsafe extern "C" fn c_set_tag(this: u64, _: u64, t: i64) { with_cell(cell_key(this), |c| c.tag = t); }
unsafe extern "C" fn c_enabled(this: u64, _: u64) -> u8 { u8::from(with_cell(cell_key(this), |c| c.enabled)) }
unsafe extern "C" fn c_set_enabled(this: u64, _: u64, e: u8) { with_cell(cell_key(this), |c| c.enabled = e != 0); mark_ctrl_dirty(this); }
unsafe extern "C" fn c_state(this: u64, _: u64) -> i64 { with_cell(cell_key(this), |c| c.state) }
unsafe extern "C" fn c_set_state(this: u64, _: u64, s: i64) { with_cell(cell_key(this), |c| c.state = s); mark_ctrl_dirty(this); }
unsafe extern "C" fn c_font(this: u64, _: u64) -> u64 { with_cell(cell_key(this), |c| c.font) }
unsafe extern "C" fn c_set_font(this: u64, _: u64, f: u64) { retain_obj(f); with_cell(cell_key(this), |c| c.font = f); mark_ctrl_dirty(this); }
unsafe extern "C" fn c_align(this: u64, _: u64) -> i64 { with_cell(cell_key(this), |c| c.alignment) }
unsafe extern "C" fn c_set_align(this: u64, _: u64, a: i64) { with_cell(cell_key(this), |c| c.alignment = a); mark_ctrl_dirty(this); }
unsafe extern "C" fn c_csize(this: u64, _: u64) -> u64 { with_cell(cell_key(this), |c| c.control_size) }
unsafe extern "C" fn c_set_csize(this: u64, _: u64, s: u64) { with_cell(cell_key(this), |c| c.control_size = s); }
unsafe extern "C" fn c_image(this: u64, _: u64) -> u64 { with_cell(cell_key(this), |c| c.image) }
unsafe extern "C" fn c_set_image(this: u64, _: u64, i: u64) {
    retain_obj(i);
    let old = with_cell(cell_key(this), |c| std::mem::replace(&mut c.image, i));
    if old != 0 && old != i { release_obj(old); }
    mark_ctrl_dirty(this);
}
unsafe extern "C" fn c_alt_image(this: u64, _: u64) -> u64 { with_cell(cell_key(this), |c| c.alt_image) }
unsafe extern "C" fn c_set_alt_image(this: u64, _: u64, i: u64) { retain_obj(i); with_cell(cell_key(this), |c| c.alt_image = i); }
unsafe extern "C" fn c_img_pos(this: u64, _: u64) -> u64 { with_cell(cell_key(this), |c| c.image_pos) }
unsafe extern "C" fn c_set_img_pos(this: u64, _: u64, p: u64) { with_cell(cell_key(this), |c| c.image_pos = p); mark_ctrl_dirty(this); }
unsafe extern "C" fn c_img_scaling(this: u64, _: u64) -> u64 { with_cell(cell_key(this), |c| c.image_scaling) }
unsafe extern "C" fn c_set_img_scaling(this: u64, _: u64, s: u64) { with_cell(cell_key(this), |c| c.image_scaling = s); mark_ctrl_dirty(this); }
unsafe extern "C" fn c_bordered(this: u64, _: u64) -> u8 { u8::from(with_cell(cell_key(this), |c| c.bordered)) }
unsafe extern "C" fn c_set_bordered(this: u64, _: u64, b: u8) { with_cell(cell_key(this), |c| c.bordered = b != 0); mark_ctrl_dirty(this); }
unsafe extern "C" fn c_hl(this: u64, _: u64) -> u8 { u8::from(with_cell(cell_key(this), |c| c.highlighted)) }
unsafe extern "C" fn c_set_hl(this: u64, _: u64, h: u8) { with_cell(cell_key(this), |c| c.highlighted = h != 0); mark_ctrl_dirty(this); }
unsafe extern "C" fn c_editable(this: u64, _: u64) -> u8 { u8::from(with_cell(cell_key(this), |c| c.editable)) }
unsafe extern "C" fn c_set_editable(this: u64, _: u64, e: u8) { with_cell(cell_key(this), |c| c.editable = e != 0); }
unsafe extern "C" fn c_selectable(this: u64, _: u64) -> u8 { u8::from(with_cell(cell_key(this), |c| c.selectable)) }
unsafe extern "C" fn c_set_selectable(this: u64, _: u64, s: u8) { with_cell(cell_key(this), |c| c.selectable = s != 0); }
unsafe extern "C" fn c_bezel(this: u64, _: u64) -> u64 { with_cell(cell_key(this), |c| c.bezel_style) }
unsafe extern "C" fn c_set_bezel(this: u64, _: u64, b: u64) { with_cell(cell_key(this), |c| c.bezel_style = b); mark_ctrl_dirty(this); }
unsafe extern "C" fn c_set_btype(this: u64, _: u64, t: u64) { with_cell(cell_key(this), |c| c.button_type = t); }
unsafe extern "C" fn c_keq(this: u64, _: u64) -> u64 { let s = with_cell(cell_key(this), |c| c.key_equiv.clone()); ns(&s) }
unsafe extern "C" fn c_set_keq(this: u64, _: u64, s: u64) { let t = text(s); with_cell(cell_key(this), |c| c.key_equiv = t); }
unsafe extern "C" fn c_keq_mask(this: u64, _: u64) -> u64 { with_cell(cell_key(this), |c| c.key_equiv_mask) }
unsafe extern "C" fn c_set_keq_mask(this: u64, _: u64, m: u64) { with_cell(cell_key(this), |c| c.key_equiv_mask = m); }
unsafe extern "C" fn c_cell_size(this: u64, _: u64) -> NSSize {
    let (title, sv, font, img, bordered) = with_cell(cell_key(this), |c| {
        (c.title.clone(), c.string_value.clone(), c.font, c.image, c.bordered || c.bezeled)
    });
    let s = if !title.is_empty() { &title } else { &sv };
    let m = super::text::measure_text(s, font, None);
    let img_sz = if img != 0 { unsafe { get_s(img, "size") } } else { size(0.0, 0.0) };
    let pad_x = if bordered { 16.0 } else { 4.0 };
    let pad_y = if bordered { 8.0 } else { 2.0 };
    let w = (m.width + if img_sz.width > 0.0 { img_sz.width + 6.0 } else { 0.0 } + pad_x).max(if bordered { 24.0 } else { 4.0 });
    let h = (m.height.max(img_sz.height) + pad_y).max(if bordered { 22.0 } else { 14.0 });
    size(w.ceil(), h.ceil())
}

unsafe extern "C" fn ctl_cell_class(_: u64, _: u64) -> u64 { class("NSCell") }
unsafe extern "C" fn ctl_cell(this: u64, _: u64) -> u64 { cell_key(this) }
unsafe extern "C" fn ctl_intrinsic(this: u64, _: u64) -> NSSize { unsafe { c_cell_size(this, 0) } }
unsafe extern "C" fn ctl_size_to_fit(this: u64, _: u64) {
    let sz = unsafe { get_s(this, "intrinsicContentSize") };
    let sz = if sz.width >= 0.0 && sz.height >= 0.0 { sz } else { unsafe { c_cell_size(this, 0) } };
    let mut f = view::frame(this);
    f.size = sz;
    unsafe { send_r(this, "setFrame:", f) };
}
unsafe extern "C" fn ctl_send_action(this: u64, _: u64, action: u64, target: u64) -> u8 {
    if action == 0 {
        return 0;
    }
    let app = unsafe { objc::msg_send(class("NSApplication"), "sharedApplication", &[]) };
    if app != 0 {
        return unsafe { objc::msg_send(app, "sendAction:to:from:", &[action, target, this]) as u8 };
    }
    if target != 0 && unsafe { objc::msg_send(target, "respondsToSelector:", &[action]) } != 0 {
        unsafe { objc::msg_send_sel(target, action, &[this]) };
        return 1;
    }
    0
}
unsafe extern "C" fn ctl_perform_click(this: u64, _: u64, _: u64) {
    if unsafe { c_enabled(this, 0) } == 0 {
        return;
    }
    let a = unsafe { c_action(this, 0) };
    let t = unsafe { c_target(this, 0) };
    if a != 0 {
        unsafe { ctl_send_action(this, 0, a, t) };
    }
}
unsafe extern "C" fn ctl_mouse_down(this: u64, _: u64, _ev: u64) {
    if unsafe { c_enabled(this, 0) } == 0 {
        return;
    }
    unsafe { ctl_perform_click(this, 0, this) };
}

unsafe extern "C" fn btn_with_title(cls: u64, _: u64, title: u64, target: u64, action: u64) -> u64 {
    let obj = unsafe { objc::msg_send(cls, "alloc", &[]) };
    let obj = unsafe { objc::msg_send(obj, "init", &[]) };
    unsafe {
        objc::msg_send(obj, "setTitle:", &[title]);
        objc::msg_send(obj, "setTarget:", &[target]);
        objc::msg_send(obj, "setAction:", &[action]);
        objc::msg_send(obj, "sizeToFit", &[]);
    }
    objc::push_autorelease(obj)
}
unsafe extern "C" fn btn_with_image(cls: u64, _: u64, img: u64, target: u64, action: u64) -> u64 {
    let obj = unsafe { objc::msg_send(cls, "alloc", &[]) };
    let obj = unsafe { objc::msg_send(obj, "init", &[]) };
    unsafe {
        objc::msg_send(obj, "setImage:", &[img]);
        objc::msg_send(obj, "setTarget:", &[target]);
        objc::msg_send(obj, "setAction:", &[action]);
        objc::msg_send(obj, "sizeToFit", &[]);
    }
    objc::push_autorelease(obj)
}
unsafe extern "C" fn btn_with_title_image(cls: u64, _: u64, title: u64, img: u64, target: u64, action: u64) -> u64 {
    let obj = unsafe { objc::msg_send(cls, "alloc", &[]) };
    let obj = unsafe { objc::msg_send(obj, "init", &[]) };
    unsafe {
        objc::msg_send(obj, "setTitle:", &[title]);
        objc::msg_send(obj, "setImage:", &[img]);
        objc::msg_send(obj, "setTarget:", &[target]);
        objc::msg_send(obj, "setAction:", &[action]);
        objc::msg_send(obj, "sizeToFit", &[]);
    }
    objc::push_autorelease(obj)
}
unsafe extern "C" fn imgv_with_image(cls: u64, _: u64, img: u64) -> u64 {
    let obj = unsafe { objc::msg_send(cls, "alloc", &[]) };
    let obj = unsafe { objc::msg_send(obj, "init", &[]) };
    unsafe {
        objc::msg_send(obj, "setImage:", &[img]);
        objc::msg_send(obj, "sizeToFit", &[]);
    }
    objc::push_autorelease(obj)
}

unsafe extern "C" fn btn_intrinsic(this: u64, _: u64) -> NSSize {
    let (bordered, title, font, img) = with_cell(cell_key(this), |c| (c.bordered, c.title.clone(), c.font, c.image));
    let m = super::text::measure_text(&title, font, None);
    let img_sz = if img != 0 { unsafe { get_s(img, "size") } } else { size(0.0, 0.0) };
    let pad_x = if bordered { 20.0 } else { 4.0 };
    let w = (m.width + if img_sz.width > 0.0 { img_sz.width + if title.is_empty() { 0.0 } else { 6.0 } } else { 0.0 } + pad_x).max(if bordered { 28.0 } else { 8.0 });
    let h = if bordered { 24.0_f64.max(m.height + 8.0).max(img_sz.height + 6.0) } else { m.height.max(img_sz.height).max(16.0) };
    size(w.ceil(), h.ceil())
}

unsafe extern "C" fn btn_draw(this: u64, _: u64, _dirty: NSRect) {
    let (bordered, hl, enabled, title, font, img, keq) = with_cell(cell_key(this), |c| {
        (c.bordered, c.highlighted, c.enabled, c.title.clone(), c.font, c.image, c.key_equiv.clone())
    });
    let b = view::bounds(this);
    if b.size.width <= 0.0 || b.size.height <= 0.0 {
        return;
    }
    let dark = appearance::is_dark();
    let pal = graphics::palette();
    let is_default = keq == "\r" || keq == "\n";
    // Standard AppKit push buttons cap their bezel height even if an AutoLayout/NIB frame is taller.
    let draw_h = if bordered && b.size.height > 36.0 { 28.0 } else { b.size.height };
    let draw_y = b.origin.y + (b.size.height - draw_h) * 0.5;
    let mut default_fill_lum = 0.0f64;
    if bordered {
        let r = rect(b.origin.x + 0.5, draw_y + 1.0, (b.size.width - 1.0).max(2.0), (draw_h - 2.0).max(2.0));
        let fill = if is_default && enabled {
            if hl { [pal.accent[0] * 0.85, pal.accent[1] * 0.85, pal.accent[2] * 0.85, 1.0] } else { pal.accent }
        } else if hl {
            if dark { [0.30, 0.30, 0.33, 1.0] } else { [0.88, 0.88, 0.90, 1.0] }
        } else if dark {
            [0.22, 0.22, 0.24, 1.0]
        } else {
            [1.0, 1.0, 1.0, 0.96]
        };
        default_fill_lum = 0.2126 * fill[0] + 0.7152 * fill[1] + 0.0722 * fill[2];
        let border = if is_default && enabled {
            ([1.0, 1.0, 1.0, 0.18], 1.0)
        } else if dark {
            ([1.0, 1.0, 1.0, 0.14], 1.0)
        } else {
            ([0.0, 0.0, 0.0, 0.15], 1.0)
        };
        draw_rounded_box(r, 6.0, Some(fill), Some(border));
    }

    let mut content_x = b.origin.x + if bordered { 8.0 } else { 2.0 };
    let mut content_w = (b.size.width - if bordered { 16.0 } else { 4.0 }).max(0.0);
    if img != 0 {
        let isz = unsafe { get_s(img, "size") };
        let max_ih = (draw_h - 8.0).clamp(12.0, 20.0);
        let ih = if isz.height > 0.0 { isz.height.clamp(12.0, max_ih) } else { max_ih };
        let iw = if isz.height > 0.0 { (isz.width * ih / isz.height).min(b.size.width) } else { ih };
        let iy = draw_y + (draw_h - ih) * 0.5;
        let ix = if title.is_empty() {
            b.origin.x + (b.size.width - iw) * 0.5
        } else if bordered {
            let tw = super::text::measure_text(&title, font, None).width.min((content_w - iw - 6.0).max(0.0));
            let total = iw + 6.0 + tw;
            (b.origin.x + (b.size.width - total) * 0.5).max(content_x)
        } else {
            content_x
        };
        unsafe { send_r(img, "drawInRect:", rect(ix, iy, iw, ih)) };
        if !title.is_empty() {
            let right = b.origin.x + b.size.width - if bordered { 8.0 } else { 2.0 };
            content_x = ix + iw + 6.0;
            content_w = (right - content_x).max(0.0);
        }
    }
    if !title.is_empty() && content_w > 0.0 {
        let col = if is_default && bordered && enabled {
            if default_fill_lum > 0.55 {
                unsafe { objc::msg_send(class("NSColor"), "blackColor", &[]) }
            } else {
                unsafe { objc::msg_send(class("NSColor"), "whiteColor", &[]) }
            }
        } else if !enabled {
            unsafe { objc::msg_send(class("NSColor"), "disabledControlTextColor", &[]) }
        } else {
            unsafe { objc::msg_send(class("NSColor"), "labelColor", &[]) }
        };
        let align = if bordered && img == 0 { 2 } else { 0 };
        super::text::draw_text_aligned(&title, rect(content_x, draw_y, content_w, draw_h), font, col, align, true, true);
    }
}

unsafe extern "C" fn imgv_intrinsic(this: u64, _: u64) -> NSSize {
    let img = unsafe { c_image(this, 0) };
    if img != 0 {
        let sz = unsafe { get_s(img, "size") };
        if sz.width > 0.0 && sz.height > 0.0 {
            return sz;
        }
    }
    size(-1.0, -1.0)
}

unsafe extern "C" fn imgv_draw(this: u64, _: u64, _dirty: NSRect) {
    let img = unsafe { c_image(this, 0) };
    if img == 0 {
        return;
    }
    let b = view::bounds(this);
    if b.size.width <= 0.0 || b.size.height <= 0.0 {
        return;
    }
    let scaling = unsafe { c_img_scaling(this, 0) };
    let isz = unsafe { get_s(img, "size") };
    let dst = if isz.width <= 0.0 || isz.height <= 0.0 || scaling == 1 {
        // NSImageScaleAxesIndependently (1)
        b
    } else if scaling == 2 {
        // NSImageScaleNone (2)
        rect(b.origin.x + (b.size.width - isz.width) * 0.5, b.origin.y + (b.size.height - isz.height) * 0.5, isz.width, isz.height)
    } else {
        // NSImageScaleProportionallyDown (0) / NSImageScaleProportionallyUpOrDown (3)
        let max_scale = if scaling == 0 { 1.0 } else { f64::INFINITY };
        let k = (b.size.width / isz.width).min(b.size.height / isz.height).min(max_scale);
        let dw = isz.width * k;
        let dh = isz.height * k;
        rect(b.origin.x + (b.size.width - dw) * 0.5, b.origin.y + (b.size.height - dh) * 0.5, dw, dh)
    };
    unsafe { send_r(img, "drawInRect:", dst) };
}

unsafe extern "C" fn tf_label(cls: u64, _: u64, s: u64) -> u64 {
    let obj = unsafe { objc::msg_send(cls, "alloc", &[]) };
    let obj = unsafe { objc::msg_send(obj, "init", &[]) };
    let t = text(s);
    with_cell(obj, |c| {
        c.string_value = t;
        c.bordered = false;
        c.bezeled = false;
        c.draws_background = false;
        c.editable = false;
        c.selectable = false;
        c.uses_single_line = true;
    });
    unsafe { objc::msg_send(obj, "sizeToFit", &[]) };
    objc::push_autorelease(obj)
}
unsafe extern "C" fn tf_wrapping_label(cls: u64, cmd: u64, s: u64) -> u64 {
    let obj = unsafe { tf_label(cls, cmd, s) };
    with_cell(obj, |c| {
        c.uses_single_line = false;
        c.max_lines = 0;
    });
    obj
}
unsafe extern "C" fn tf_label_attr(cls: u64, cmd: u64, attr: u64) -> u64 {
    let s = if attr != 0 {
        unsafe { objc::msg_send(attr, "string", &[]) }
    } else {
        0
    };
    unsafe { tf_label(cls, cmd, s) }
}
unsafe extern "C" fn tf_with_string(cls: u64, _: u64, s: u64) -> u64 {
    let obj = unsafe { objc::msg_send(cls, "alloc", &[]) };
    let obj = unsafe { objc::msg_send(obj, "init", &[]) };
    let t = text(s);
    with_cell(obj, |c| {
        c.string_value = t;
        c.bordered = true;
        c.bezeled = true;
        c.draws_background = true;
        c.editable = true;
        c.selectable = true;
        c.uses_single_line = true;
    });
    unsafe { objc::msg_send(obj, "sizeToFit", &[]) };
    objc::push_autorelease(obj)
}
unsafe extern "C" fn ctl_init_coder(this: u64, sel: u64, coder: u64) -> u64 {
    let this = unsafe { super::view::init_coder_view(this, sel, coder) };
    if this == 0 {
        return 0;
    }
    let en = super::nib::coder_bool(coder, "NSEnabled").unwrap_or(true);
    let align = super::nib::coder_int(coder, "NSControlTextAlignment");
    let lbm = super::nib::coder_int(coder, "NSControlLineBreakMode");
    let single = super::nib::coder_bool(coder, "NSControlUsesSingleLineMode");
    let cell = super::nib::coder_object(coder, "NSCell");
    if cell != 0 {
        unsafe { ctl_set_cell(this, 0, cell) };
    }
    let k = cell_key(this);
    with_cell(k, |c| {
        c.enabled = en;
        if let Some(a) = align { c.alignment = a; }
        if let Some(m) = lbm { c.line_break_mode = m as u64; }
        if let Some(s) = single { c.uses_single_line = s; }
    });
    this
}
unsafe extern "C" fn ctl_set_cell(this: u64, _: u64, cell: u64) {
    retain_obj(cell);
    let old = with_cell(this, |c| std::mem::replace(&mut c.custom_cell, cell));
    if old != 0 && old != cell { release_obj(old); }
    if cell != 0 {
        let snap = with_cell(cell, |c| c.clone());
        with_cell(this, |c| {
            if c.title.is_empty() && !snap.title.is_empty() { c.title = snap.title; }
            if c.string_value.is_empty() && !snap.string_value.is_empty() { c.string_value = snap.string_value; }
            if c.font == 0 && snap.font != 0 { retain_obj(snap.font); c.font = snap.font; }
            if c.image == 0 && snap.image != 0 { retain_obj(snap.image); c.image = snap.image; }
            if c.text_color == 0 && snap.text_color != 0 { retain_obj(snap.text_color); c.text_color = snap.text_color; }
            if c.background_color == 0 && snap.background_color != 0 { retain_obj(snap.background_color); c.background_color = snap.background_color; }
        });
    }
}
unsafe extern "C" fn c_attr_str(this: u64, _: u64) -> u64 {
    let s = with_cell(cell_key(this), |c| c.string_value.clone());
    let str_obj = ns(&s);
    let cls = class("NSAttributedString");
    if cls != 0 {
        let obj = unsafe { objc::msg_send(cls, "alloc", &[]) };
        objc::push_autorelease(unsafe { objc::msg_send(obj, "initWithString:", &[str_obj]) })
    } else {
        str_obj
    }
}
unsafe extern "C" fn c_set_attr_str(this: u64, _: u64, attr: u64) {
    let s = if attr != 0 {
        text(unsafe { objc::msg_send(attr, "string", &[]) })
    } else {
        String::new()
    };
    with_cell(cell_key(this), |c| c.string_value = s);
    mark_ctrl_dirty(this);
}
unsafe extern "C" fn c_line_break(this: u64, _: u64) -> u64 { with_cell(cell_key(this), |c| c.line_break_mode) }
unsafe extern "C" fn c_set_line_break(this: u64, _: u64, m: u64) { with_cell(cell_key(this), |c| c.line_break_mode = m); }
unsafe extern "C" fn c_single_line(this: u64, _: u64) -> u64 { u64::from(with_cell(cell_key(this), |c| c.uses_single_line)) }
unsafe extern "C" fn c_set_single_line(this: u64, _: u64, v: u8) { with_cell(cell_key(this), |c| c.uses_single_line = v != 0); }
unsafe extern "C" fn c_formatter(this: u64, _: u64) -> u64 { with_cell(cell_key(this), |c| c.formatter) }
unsafe extern "C" fn c_set_formatter(this: u64, _: u64, f: u64) {
    retain_obj(f);
    let old = with_cell(cell_key(this), |c| std::mem::replace(&mut c.formatter, f));
    if old != 0 && old != f { release_obj(old); }
}
unsafe extern "C" fn c_continuous(this: u64, _: u64) -> u64 { u64::from(with_cell(cell_key(this), |c| c.continuous)) }
unsafe extern "C" fn c_set_continuous(this: u64, _: u64, v: u8) { with_cell(cell_key(this), |c| c.continuous = v != 0); }
unsafe extern "C" fn c_refuses_fr(this: u64, _: u64) -> u64 { u64::from(with_cell(cell_key(this), |c| c.refuses_first_responder)) }
unsafe extern "C" fn c_set_refuses_fr(this: u64, _: u64, v: u8) { with_cell(cell_key(this), |c| c.refuses_first_responder = v != 0); }
unsafe extern "C" fn tf_delegate(this: u64, _: u64) -> u64 { with_cell(cell_key(this), |c| c.delegate) }
unsafe extern "C" fn tf_set_delegate(this: u64, _: u64, d: u64) { with_cell(cell_key(this), |c| c.delegate = d); }
unsafe extern "C" fn tf_draws_bg(this: u64, _: u64) -> u64 { u64::from(with_cell(cell_key(this), |c| c.draws_background)) }
unsafe extern "C" fn tf_set_draws_bg(this: u64, _: u64, v: u8) { with_cell(cell_key(this), |c| c.draws_background = v != 0); mark_ctrl_dirty(this); }
unsafe extern "C" fn tf_bezeled(this: u64, _: u64) -> u64 { u64::from(with_cell(cell_key(this), |c| c.bezeled)) }
unsafe extern "C" fn tf_set_bezeled(this: u64, _: u64, v: u8) { with_cell(cell_key(this), |c| c.bezeled = v != 0); mark_ctrl_dirty(this); }
unsafe extern "C" fn tf_text_color(this: u64, _: u64) -> u64 {
    let col = with_cell(cell_key(this), |c| c.text_color);
    if col != 0 { return col; }
    let cls = class("NSColor");
    if cls != 0 { unsafe { objc::msg_send(cls, "labelColor", &[]) } } else { 0 }
}
unsafe extern "C" fn tf_set_text_color(this: u64, _: u64, col: u64) {
    retain_obj(col);
    let old = with_cell(cell_key(this), |c| std::mem::replace(&mut c.text_color, col));
    if old != 0 && old != col { release_obj(old); }
    mark_ctrl_dirty(this);
}
unsafe extern "C" fn tf_bg_color(this: u64, _: u64) -> u64 {
    let col = with_cell(cell_key(this), |c| c.background_color);
    if col != 0 { return col; }
    let cls = class("NSColor");
    if cls != 0 { unsafe { objc::msg_send(cls, "textBackgroundColor", &[]) } } else { 0 }
}
unsafe extern "C" fn tf_set_bg_color(this: u64, _: u64, col: u64) {
    retain_obj(col);
    let old = with_cell(cell_key(this), |c| std::mem::replace(&mut c.background_color, col));
    if old != 0 && old != col { release_obj(old); }
    mark_ctrl_dirty(this);
}
unsafe extern "C" fn tf_placeholder(this: u64, _: u64) -> u64 {
    let s = with_cell(cell_key(this), |c| c.placeholder_string.clone());
    if s.is_empty() { 0 } else { ns(&s) }
}
unsafe extern "C" fn tf_set_placeholder(this: u64, _: u64, s: u64) {
    let t = text(s);
    with_cell(cell_key(this), |c| c.placeholder_string = t);
    mark_ctrl_dirty(this);
}
unsafe extern "C" fn tf_placeholder_attr(this: u64, _: u64) -> u64 {
    with_cell(cell_key(this), |c| c.placeholder_attr_string)
}
unsafe extern "C" fn tf_set_placeholder_attr(this: u64, _: u64, a: u64) {
    retain_obj(a);
    let old = with_cell(cell_key(this), |c| std::mem::replace(&mut c.placeholder_attr_string, a));
    if old != 0 && old != a { release_obj(old); }
}
unsafe extern "C" fn tf_max_lines(this: u64, _: u64) -> i64 { with_cell(cell_key(this), |c| c.max_lines) }
unsafe extern "C" fn tf_set_max_lines(this: u64, _: u64, n: i64) { with_cell(cell_key(this), |c| c.max_lines = n); }
unsafe extern "C" fn tf_pref_max_width(this: u64, _: u64) -> f64 { with_cell(cell_key(this), |c| c.preferred_max_width) }
unsafe extern "C" fn tf_set_pref_max_width(this: u64, _: u64, w: f64) { with_cell(cell_key(this), |c| c.preferred_max_width = w); }
unsafe extern "C" fn tf_allows_edit_attr(this: u64, _: u64) -> u64 { u64::from(with_cell(cell_key(this), |c| c.allows_editing_attr)) }
unsafe extern "C" fn tf_set_allows_edit_attr(this: u64, _: u64, v: u8) { with_cell(cell_key(this), |c| c.allows_editing_attr = v != 0); }
unsafe extern "C" fn tf_imports_gfx(this: u64, _: u64) -> u64 { u64::from(with_cell(cell_key(this), |c| c.imports_graphics)) }
unsafe extern "C" fn tf_set_imports_gfx(this: u64, _: u64, v: u8) { with_cell(cell_key(this), |c| c.imports_graphics = v != 0); }
unsafe extern "C" fn tf_empty_arr(_: u64, _: u64) -> u64 { empty_array() }

unsafe extern "C" fn tf_intrinsic(this: u64, _: u64) -> NSSize {
    let (txt, ph, font, bezeled, editable, single, pref_w) = with_cell(cell_key(this), |c| {
        (
            c.string_value.clone(),
            c.placeholder_string.clone(),
            c.font,
            c.bezeled || (c.bordered && c.editable),
            c.editable,
            c.uses_single_line || c.max_lines == 1,
            c.preferred_max_width,
        )
    });
    let s = if !txt.is_empty() { &txt } else { &ph };
    let cur_w = view::frame(this).size.width;
    let wrap_w = if single || editable {
        None
    } else if pref_w > 0.0 {
        Some(pref_w)
    } else if cur_w > 16.0 {
        Some(cur_w)
    } else {
        None
    };
    let m = super::text::measure_text(s, font, wrap_w);
    if bezeled {
        size((m.width + 16.0).max(80.0), m.height.max(16.0) + 6.0)
    } else if editable {
        size(-1.0, (m.height + 4.0).max(18.0))
    } else {
        size((m.width + 4.0).ceil(), (m.height + 2.0).max(14.0).ceil())
    }
}

unsafe extern "C" fn tf_draw(this: u64, _: u64, _dirty: NSRect) {
    let (draws_bg, bezeled, editable, bordered, bg_col, txt, placeholder, font, txt_col, align, single) = with_cell(cell_key(this), |c| {
        (
            c.draws_background,
            c.bezeled,
            c.editable,
            c.bordered,
            c.background_color,
            c.string_value.clone(),
            c.placeholder_string.clone(),
            c.font,
            c.text_color,
            c.alignment,
            c.uses_single_line || c.max_lines == 1 || c.editable,
        )
    });
    let b = view::bounds(this);
    if b.size.width <= 0.0 || b.size.height <= 0.0 {
        return;
    }
    let is_search = is_kind(this, "NSSearchField");
    let has_box = bezeled || is_search || (bordered && editable);
    let dark = appearance::is_dark();
    if has_box {
        let radius = if is_search { (b.size.height * 0.5).min(8.0) } else { 5.0 };
        let fill = if bg_col != 0 {
            graphics::rgba_of(bg_col)
        } else if dark {
            [0.14, 0.14, 0.16, 0.95]
        } else {
            [1.0, 1.0, 1.0, 0.98]
        };
        let border = if dark { ([1.0, 1.0, 1.0, 0.14], 1.0) } else { ([0.0, 0.0, 0.0, 0.15], 1.0) };
        draw_rounded_box(
            rect(b.origin.x + 0.5, b.origin.y + 0.5, (b.size.width - 1.0).max(1.0), (b.size.height - 1.0).max(1.0)),
            radius,
            Some(fill),
            Some(border),
        );
    } else if draws_bg {
        let col = if bg_col != 0 {
            bg_col
        } else {
            unsafe { objc::msg_send(class("NSColor"), "textBackgroundColor", &[]) }
        };
        if col != 0 {
            unsafe { objc::msg_send(col, "setFill", &[]) };
            graphics::fill_rect(b);
        }
    }

    let using_placeholder = txt.is_empty();
    let display = if !using_placeholder {
        txt
    } else if !placeholder.is_empty() {
        placeholder
    } else if is_search {
        "Search".to_string()
    } else {
        String::new()
    };
    if !display.is_empty() {
        let col = if using_placeholder {
            unsafe { objc::msg_send(class("NSColor"), "placeholderTextColor", &[]) }
        } else if txt_col != 0 {
            txt_col
        } else {
            unsafe { objc::msg_send(class("NSColor"), "labelColor", &[]) }
        };
        let pad_x = if is_search { 10.0 } else if has_box { 6.0 } else { 1.0 };
        let tr = rect(b.origin.x + pad_x, b.origin.y, (b.size.width - 2.0 * pad_x).max(0.0), b.size.height);
        super::text::draw_text_aligned(&display, tr, font, col, align, single, has_box || single);
    }
}

// ---------------------------------------------------------------------------
// NSScroller, NSClipView & NSScrollView

unsafe extern "C" fn scr_preferred_style(_: u64, _: u64) -> i64 { preferred_scroller_style() }
unsafe extern "C" fn scr_width_for(_: u64, _: u64, control_size: u64, style: i64) -> f64 {
    match (style, control_size) {
        (0, 0) => 15.0,
        (0, _) => 11.0,
        (_, 0) => 16.0,
        (_, _) => 12.0,
    }
}
unsafe extern "C" fn scr_width_size(cls: u64, _: u64, control_size: u64) -> f64 {
    unsafe { scr_width_for(cls, 0, control_size, preferred_scroller_style()) }
}
unsafe extern "C" fn scr_width_default(cls: u64, _: u64) -> f64 {
    unsafe { scr_width_for(cls, 0, 0, preferred_scroller_style()) }
}
unsafe extern "C" fn scr_style(this: u64, _: u64) -> i64 { with_scroller(this, |s| s.style) }
unsafe extern "C" fn scr_set_style(this: u64, _: u64, st: i64) { with_scroller(this, |s| s.style = st); }
unsafe extern "C" fn scr_knob_style(this: u64, _: u64) -> i64 { with_scroller(this, |s| s.knob_style) }
unsafe extern "C" fn scr_set_knob_style(this: u64, _: u64, st: i64) { with_scroller(this, |s| s.knob_style = st); }
unsafe extern "C" fn scr_csize(this: u64, _: u64) -> u64 { with_scroller(this, |s| s.control_size) }
unsafe extern "C" fn scr_set_csize(this: u64, _: u64, sz: u64) { with_scroller(this, |s| s.control_size = sz); }
unsafe extern "C" fn scr_knob_prop(this: u64, _: u64) -> f64 { with_scroller(this, |s| s.knob_proportion) }
unsafe extern "C" fn scr_set_knob_prop(this: u64, _: u64, p: f64) { with_scroller(this, |s| s.knob_proportion = p.clamp(0.0, 1.0)); }
unsafe extern "C" fn scr_double(this: u64, _: u64) -> f64 { with_scroller(this, |s| s.double_value) }
unsafe extern "C" fn scr_set_double(this: u64, _: u64, v: f64) { with_scroller(this, |s| s.double_value = v.clamp(0.0, 1.0)); }
unsafe extern "C" fn scr_float(this: u64, _: u64) -> f32 { with_scroller(this, |s| s.double_value as f32) }
unsafe extern "C" fn scr_set_float(this: u64, _: u64, v: f32) { with_scroller(this, |s| s.double_value = (v as f64).clamp(0.0, 1.0)); }
unsafe extern "C" fn scr_set_float_prop(this: u64, _: u64, v: f32, p: f64) {
    with_scroller(this, |s| {
        s.double_value = (v as f64).clamp(0.0, 1.0);
        s.knob_proportion = p.clamp(0.0, 1.0);
    });
}
unsafe extern "C" fn scr_usable(this: u64, _: u64) -> u64 { with_scroller(this, |s| s.usable_parts) }
unsafe extern "C" fn scr_arrows(this: u64, _: u64) -> u64 { with_scroller(this, |s| s.arrows_position) }
unsafe extern "C" fn scr_set_arrows(this: u64, _: u64, a: u64) { with_scroller(this, |s| s.arrows_position = a); }
unsafe extern "C" fn scr_rect_for_part(this: u64, _: u64, part: u64) -> NSRect {
    let b = view::bounds(this);
    let (kp, dv) = with_scroller(this, |s| (s.knob_proportion, s.double_value));
    match part {
        6 => b,
        2 => {
            let horiz = b.size.width > b.size.height;
            if horiz {
                let kw = (b.size.width * kp).clamp(18.0, b.size.width.max(2.0));
                let kx = b.origin.x + (b.size.width - kw) * dv;
                rect(kx, b.origin.y + 3.0, kw, (b.size.height - 6.0).max(3.0))
            } else {
                let kh = (b.size.height * kp).clamp(18.0, b.size.height.max(2.0));
                let ky = if view::flipped(this) {
                    b.origin.y + (b.size.height - kh) * dv
                } else {
                    b.origin.y + (b.size.height - kh) * (1.0 - dv)
                };
                rect(b.origin.x + 3.0, ky, (b.size.width - 6.0).max(3.0), kh)
            }
        }
        _ => zero_rect(),
    }
}
unsafe extern "C" fn scr_test_part(this: u64, _: u64, pt: NSPoint) -> u64 {
    let knob = unsafe { scr_rect_for_part(this, 0, 2) };
    if contains(knob, pt) { 2 } else { 6 }
}
unsafe extern "C" fn scr_hit_part(_: u64, _: u64) -> u64 { 0 }
unsafe extern "C" fn scr_draw_knob(this: u64, _: u64) {
    let kp = with_scroller(this, |s| s.knob_proportion);
    if kp >= 0.999 {
        return;
    }
    let kr = unsafe { scr_rect_for_part(this, 0, 2) };
    let dark = appearance::is_dark();
    let fill = if dark { [1.0, 1.0, 1.0, 0.28] } else { [0.0, 0.0, 0.0, 0.28] };
    let radius = kr.size.width.min(kr.size.height) * 0.5;
    draw_rounded_box(kr, radius, Some(fill), None);
}
unsafe extern "C" fn scr_draw_slot(_: u64, _: u64, slot: NSRect, _hl: u8) {
    let col = unsafe { objc::msg_send(class("NSColor"), "controlBackgroundColor", &[]) };
    if col != 0 {
        unsafe { objc::msg_send(col, "setFill", &[]) };
    }
    graphics::fill_rect(slot);
}
unsafe extern "C" fn scr_draw_rect(this: u64, _: u64, dirty: NSRect) {
    if with_scroller(this, |s| s.style) == 0 {
        unsafe { scr_draw_slot(this, 0, dirty, 0) };
    }
    unsafe { scr_draw_knob(this, 0) };
}

unsafe extern "C" fn cv_init_coder(this: u64, sel: u64, coder: u64) -> u64 {
    let this = unsafe { super::view::init_coder_view(this, sel, coder) };
    let doc = super::nib::coder_object(coder, "NSDocView");
    let flags = super::nib::coder_int(coder, "NScvFlags").unwrap_or(0);
    let auto_ins = super::nib::coder_bool(coder, "NSAutomaticallyAdjustsContentInsets").unwrap_or(true);
    let bg = super::nib::coder_object(coder, "NSBGColor");
    with_scroll(this, |s| {
        s.draws_bg = (flags & 4) == 0;
        s.auto_insets = auto_ins;
        if bg != 0 {
            retain_obj(bg);
            s.bg_color = bg;
        }
        if doc != 0 {
            s.document_view = doc;
        }
    });
    if doc != 0 && view::superview(doc) != this {
        unsafe { objc::msg_send(this, "addSubview:", &[doc]) };
    }
    this
}

unsafe extern "C" fn cv_is_flipped(this: u64, _: u64) -> u64 {
    let doc = with_scroll(this, |s| s.document_view);
    if doc != 0 {
        yes(view::flipped(doc))
    } else {
        0
    }
}

fn sync_clip_document_size(clip: u64) {
    let b = view::bounds(clip);
    if b.size.width <= 0.0 && b.size.height <= 0.0 {
        return;
    }
    let mut doc = with_scroll(clip, |s| s.document_view);
    if doc == 0 {
        if let Some(&first) = view::subviews(clip).first() {
            doc = first;
            with_scroll(clip, |s| s.document_view = first);
        }
    }
    if doc == 0 {
        return;
    }
    let df = view::frame(doc);
    let auto_mask = view::vs(doc).map(|v| v.autoresizing).unwrap_or(0);
    let is_data_view = is_kind(doc, "NSTableView") || is_kind(doc, "NSCollectionView") || is_kind(doc, "NSTextView");
    let track_w = is_data_view || df.size.width <= 0.0 || (auto_mask & 2 != 0);
    let track_h = df.size.height <= 0.0 || (auto_mask & 16 != 0);
    let new_w = if track_w { b.size.width } else { df.size.width };
    let new_h = if is_data_view {
        df.size.height.max(b.size.height)
    } else if track_h {
        b.size.height
    } else {
        df.size.height
    };
    if (new_w - df.size.width).abs() > 0.05 || (new_h - df.size.height).abs() > 0.05 {
        unsafe { send_r(doc, "setFrame:", rect(df.origin.x, df.origin.y, new_w, new_h)) };
    }
    if is_data_view {
        unsafe { objc::msg_send(doc, "layout", &[]) };
    }
}

unsafe extern "C" fn cv_layout(this: u64, _: u64) {
    if let Some(v) = view::vs(this) {
        v.needs_layout = false;
    }
    sync_clip_document_size(this);
}
unsafe extern "C" fn cv_resize_subs(this: u64, _: u64, _old: NSSize) {
    sync_clip_document_size(this);
}
unsafe extern "C" fn cv_doc(this: u64, _: u64) -> u64 {
    let d = with_scroll(this, |s| s.document_view);
    if d != 0 {
        return d;
    }
    view::subviews(this).first().copied().unwrap_or(0)
}
unsafe extern "C" fn cv_set_doc(this: u64, _: u64, doc: u64) {
    let prev = with_scroll(this, |s| std::mem::replace(&mut s.document_view, doc));
    if prev != 0 && prev != doc {
        unsafe { objc::msg_send(prev, "removeFromSuperview", &[]) };
    }
    if doc != 0 {
        unsafe { objc::msg_send(this, "addSubview:", &[doc]) };
        sync_clip_document_size(this);
    }
}
unsafe extern "C" fn cv_doc_vis(this: u64, _: u64) -> NSRect { view::bounds(this) }
unsafe extern "C" fn cv_doc_rect(this: u64, _: u64) -> NSRect {
    let doc = unsafe { cv_doc(this, 0) };
    if doc != 0 { view::frame(doc) } else { view::bounds(this) }
}
unsafe extern "C" fn cv_constrain_bounds(this: u64, _: u64, mut proposed: NSRect) -> NSRect {
    let doc = unsafe { cv_doc(this, 0) };
    if doc != 0 {
        let df = view::frame(doc);
        let max_x = (df.size.width - proposed.size.width).max(0.0);
        let max_y = (df.size.height - proposed.size.height).max(0.0);
        proposed.origin.x = proposed.origin.x.clamp(0.0, max_x);
        proposed.origin.y = proposed.origin.y.clamp(0.0, max_y);
    }
    proposed
}
unsafe extern "C" fn cv_scroll_to(this: u64, _: u64, pt: NSPoint) {
    let mut b = view::bounds(this);
    b.origin = pt;
    let b = unsafe { cv_constrain_bounds(this, 0, b) };
    unsafe { send_r(this, "setBounds:", b) };
    let sup = view::superview(this);
    if sup != 0 && is_kind(sup, "NSScrollView") {
        unsafe { objc::msg_send(sup, "reflectScrolledClipView:", &[this]) };
    }
}
unsafe extern "C" fn cv_draws_bg(this: u64, _: u64) -> u64 { yes(with_scroll(this, |s| s.draws_bg)) }
unsafe extern "C" fn cv_set_draws_bg(this: u64, _: u64, d: u8) { with_scroll(this, |s| s.draws_bg = d != 0); mark_ctrl_dirty(this); }
unsafe extern "C" fn cv_bg(this: u64, _: u64) -> u64 {
    let c = with_scroll(this, |s| s.bg_color);
    if c != 0 { c } else { unsafe { objc::msg_send(class("NSColor"), "controlBackgroundColor", &[]) } }
}
unsafe extern "C" fn cv_set_bg(this: u64, _: u64, c: u64) { retain_obj(c); with_scroll(this, |s| s.bg_color = c); mark_ctrl_dirty(this); }
unsafe extern "C" fn cv_insets(this: u64, _: u64) -> NSEdgeInsets { with_scroll(this, |s| s.insets) }
unsafe extern "C" fn cv_set_insets(this: u64, _: u64, ins: NSEdgeInsets) { with_scroll(this, |s| s.insets = ins); }
unsafe extern "C" fn cv_auto_insets(this: u64, _: u64) -> u64 { yes(with_scroll(this, |s| s.auto_insets)) }
unsafe extern "C" fn cv_set_auto_insets(this: u64, _: u64, a: u8) { with_scroll(this, |s| s.auto_insets = a != 0); }
unsafe extern "C" fn cv_draw_rect(this: u64, _: u64, _dirty: NSRect) {
    if with_scroll(this, |s| s.draws_bg) {
        let bg = unsafe { cv_bg(this, 0) };
        if bg != 0 {
            unsafe { objc::msg_send(bg, "setFill", &[]) };
            graphics::fill_rect(view::bounds(this));
        }
    }
}

fn sv_ensure_clip(this: u64) -> u64 {
    let cur = with_scroll(this, |s| s.content_view);
    if cur != 0 {
        return cur;
    }
    for sub in view::subviews(this) {
        if is_kind(sub, "NSClipView") {
            with_scroll(this, |s| s.content_view = sub);
            return sub;
        }
    }
    let cv = unsafe { objc::msg_send(class("NSClipView"), "alloc", &[]) };
    let b = view::bounds(this);
    let cv = unsafe { send_r(cv, "initWithFrame:", b) };
    with_scroll(this, |s| s.content_view = cv);
    unsafe { objc::msg_send(this, "addSubview:", &[cv]) };
    release_obj(cv);
    cv
}

unsafe extern "C" fn sv_init_frame(this: u64, _: u64, r: NSRect) -> u64 {
    if let Some(v) = view::vs(this) {
        v.frame = r;
        v.bounds = rect(0.0, 0.0, r.size.width, r.size.height);
    }
    let _ = sv_ensure_clip(this);
    this
}
unsafe extern "C" fn sv_init_coder(this: u64, sel: u64, coder: u64) -> u64 {
    let this = unsafe { super::view::init_coder_view(this, sel, coder) };
    let cv = super::nib::coder_object(coder, "NSContentView");
    let vs = super::nib::coder_object(coder, "NSVScroller");
    let hs = super::nib::coder_object(coder, "NSHScroller");
    let sflags = super::nib::coder_int(coder, "NSsFlags").unwrap_or(0) as u64;
    let doc = if cv != 0 { unsafe { cv_doc(cv, 0) } } else { 0 };
    with_scroll(this, |s| {
        if cv != 0 {
            retain_obj(cv);
            s.content_view = cv;
        }
        if doc != 0 {
            s.document_view = doc;
        }
        if vs != 0 {
            retain_obj(vs);
            s.v_scroller = vs;
        }
        if hs != 0 {
            retain_obj(hs);
            s.h_scroller = hs;
        }
        s.border_type = sflags & 0x3;
        s.has_v = (sflags & 0x10) != 0;
        s.has_h = (sflags & 0x20) != 0;
        s.autohides = (sflags & 0x200) != 0 || s.autohides;
    });
    if cv != 0 && view::superview(cv) != this {
        unsafe { objc::msg_send(this, "addSubview:", &[cv]) };
    }
    let _ = sv_ensure_clip(this);
    unsafe { sv_tile(this, 0) };
    this
}

unsafe extern "C" fn sv_frame_for_content(_: u64, _: u64, c: NSSize, _h: u64, _v: u64, _bt: u64, _cs: u64, _st: i64) -> NSSize { c }
unsafe extern "C" fn sv_content_for_frame(_: u64, _: u64, f: NSSize, _h: u64, _v: u64, _bt: u64, _cs: u64, _st: i64) -> NSSize { f }
unsafe extern "C" fn sv_content(this: u64, _: u64) -> u64 { sv_ensure_clip(this) }
unsafe extern "C" fn sv_set_content(this: u64, _: u64, cv: u64) {
    retain_obj(cv);
    with_scroll(this, |s| s.content_view = cv);
    if cv != 0 {
        unsafe { objc::msg_send(this, "addSubview:", &[cv]) };
        unsafe { sv_tile(this, 0) };
    }
}
unsafe extern "C" fn sv_doc(this: u64, _: u64) -> u64 {
    let cv = sv_ensure_clip(this);
    unsafe { objc::msg_send(cv, "documentView", &[]) }
}
unsafe extern "C" fn sv_set_doc(this: u64, _: u64, doc: u64) {
    let cv = sv_ensure_clip(this);
    with_scroll(this, |s| s.document_view = doc);
    unsafe { objc::msg_send(cv, "setDocumentView:", &[doc]) };
    unsafe { sv_tile(this, 0) };
}
unsafe extern "C" fn sv_doc_vis(this: u64, _: u64) -> NSRect {
    let cv = sv_ensure_clip(this);
    view::bounds(cv)
}
unsafe extern "C" fn sv_content_size(this: u64, _: u64) -> NSSize { view::bounds(this).size }
unsafe extern "C" fn sv_has_v(this: u64, _: u64) -> u8 { u8::from(with_scroll(this, |s| s.has_v)) }
unsafe extern "C" fn sv_set_has_v(this: u64, _: u64, v: u8) { with_scroll(this, |s| s.has_v = v != 0); }
unsafe extern "C" fn sv_has_h(this: u64, _: u64) -> u8 { u8::from(with_scroll(this, |s| s.has_h)) }
unsafe extern "C" fn sv_set_has_h(this: u64, _: u64, v: u8) { with_scroll(this, |s| s.has_h = v != 0); }
unsafe extern "C" fn sv_autohides(this: u64, _: u64) -> u8 { u8::from(with_scroll(this, |s| s.autohides)) }
unsafe extern "C" fn sv_set_autohides(this: u64, _: u64, v: u8) { with_scroll(this, |s| s.autohides = v != 0); }
unsafe extern "C" fn sv_v_scr(this: u64, _: u64) -> u64 {
    let (cur, has_v) = with_scroll(this, |s| (s.v_scroller, s.has_v));
    if cur != 0 || !has_v {
        return cur;
    }
    let obj = unsafe { objc::msg_send(class("NSScroller"), "alloc", &[]) };
    let sc = unsafe { objc::msg_send(obj, "init", &[]) };
    with_scroll(this, |s| s.v_scroller = sc);
    sc
}
unsafe extern "C" fn sv_set_v_scr(this: u64, _: u64, sc: u64) { retain_obj(sc); with_scroll(this, |s| s.v_scroller = sc); }
unsafe extern "C" fn sv_h_scr(this: u64, _: u64) -> u64 {
    let (cur, has_h) = with_scroll(this, |s| (s.h_scroller, s.has_h));
    if cur != 0 || !has_h {
        return cur;
    }
    let obj = unsafe { objc::msg_send(class("NSScroller"), "alloc", &[]) };
    let sc = unsafe { objc::msg_send(obj, "init", &[]) };
    with_scroll(this, |s| s.h_scroller = sc);
    sc
}
unsafe extern "C" fn sv_set_h_scr(this: u64, _: u64, sc: u64) { retain_obj(sc); with_scroll(this, |s| s.h_scroller = sc); }
unsafe extern "C" fn sv_style(this: u64, _: u64) -> i64 { with_scroll(this, |s| s.scroller_style) }
unsafe extern "C" fn sv_set_style(this: u64, _: u64, st: i64) { with_scroll(this, |s| s.scroller_style = st); }
unsafe extern "C" fn sv_border(this: u64, _: u64) -> u64 { with_scroll(this, |s| s.border_type) }
unsafe extern "C" fn sv_set_border(this: u64, _: u64, bt: u64) { with_scroll(this, |s| s.border_type = bt); mark_ctrl_dirty(this); }
unsafe extern "C" fn sv_draws_bg(this: u64, _: u64) -> u8 { u8::from(with_scroll(this, |s| s.draws_bg)) }
unsafe extern "C" fn sv_set_draws_bg(this: u64, _: u64, d: u8) { with_scroll(this, |s| s.draws_bg = d != 0); mark_ctrl_dirty(this); }
unsafe extern "C" fn sv_bg(this: u64, _: u64) -> u64 {
    let c = with_scroll(this, |s| s.bg_color);
    if c != 0 { c } else { unsafe { objc::msg_send(class("NSColor"), "controlBackgroundColor", &[]) } }
}
unsafe extern "C" fn sv_set_bg(this: u64, _: u64, c: u64) { retain_obj(c); with_scroll(this, |s| s.bg_color = c); mark_ctrl_dirty(this); }
unsafe extern "C" fn sv_insets(this: u64, _: u64) -> NSEdgeInsets { with_scroll(this, |s| s.insets) }
unsafe extern "C" fn sv_set_insets(this: u64, _: u64, ins: NSEdgeInsets) { with_scroll(this, |s| s.insets = ins); }
unsafe extern "C" fn sv_auto_insets(this: u64, _: u64) -> u8 { u8::from(with_scroll(this, |s| s.auto_insets)) }
unsafe extern "C" fn sv_set_auto_insets(this: u64, _: u64, a: u8) { with_scroll(this, |s| s.auto_insets = a != 0); }

unsafe extern "C" fn sv_reflect_clip(this: u64, _: u64, cv: u64) {
    let (v_scr, has_v, autohides) = with_scroll(this, |s| (s.v_scroller, s.has_v, s.autohides));
    if has_v && v_scr != 0 && cv != 0 {
        let cb = view::bounds(cv);
        let doc = unsafe { cv_doc(cv, 0) };
        let dh = if doc != 0 { view::frame(doc).size.height } else { cb.size.height };
        let prop = if dh > 0.0 { (cb.size.height / dh).clamp(0.0, 1.0) } else { 1.0 };
        let max_y = (dh - cb.size.height).max(0.0);
        let dv = if max_y > 0.0 { (cb.origin.y / max_y).clamp(0.0, 1.0) } else { 0.0 };
        with_scroller(v_scr, |sc| {
            sc.knob_proportion = prop;
            sc.double_value = dv;
        });
        if autohides {
            unsafe { objc::msg_send(v_scr, "setHidden:", &[u64::from(prop >= 0.999)]) };
        }
    }
}

unsafe extern "C" fn sv_tile(this: u64, _: u64) {
    if let Some(v) = view::vs(this) {
        v.needs_layout = false;
    }
    let cv = sv_ensure_clip(this);
    let b = view::bounds(this);
    let inset = if with_scroll(this, |s| s.border_type) != 0 { 1.0 } else { 0.0 };
    let clip_f = rect(inset, inset, (b.size.width - 2.0 * inset).max(0.0), (b.size.height - 2.0 * inset).max(0.0));
    let old_cf = view::frame(cv);
    if (old_cf.origin.x - clip_f.origin.x).abs() > 0.05
        || (old_cf.origin.y - clip_f.origin.y).abs() > 0.05
        || (old_cf.size.width - clip_f.size.width).abs() > 0.05
        || (old_cf.size.height - clip_f.size.height).abs() > 0.05
    {
        unsafe { send_r(cv, "setFrame:", clip_f) };
    }
    sync_clip_document_size(cv);
    unsafe { sv_reflect_clip(this, 0, cv) };
}
unsafe extern "C" fn sv_resize_subs(this: u64, _: u64, _old: NSSize) {
    unsafe { sv_tile(this, 0) };
}
unsafe extern "C" fn sv_scroll_wheel(this: u64, _: u64, ev: u64) {
    let Some(e) = event::get(ev) else { return };
    let cv = sv_ensure_clip(this);
    let cb = view::bounds(cv);
    let fl = view::flipped(cv);
    let nx = cb.origin.x - e.scroll_x;
    let ny = if fl { cb.origin.y - e.scroll_y } else { cb.origin.y + e.scroll_y };
    unsafe { cv_scroll_to(cv, 0, point(nx, ny)) };
}
unsafe extern "C" fn sv_draw_rect(this: u64, _: u64, _dirty: NSRect) {
    let (draws_bg, bt) = with_scroll(this, |s| (s.draws_bg, s.border_type));
    let b = view::bounds(this);
    if draws_bg {
        let bg = unsafe { sv_bg(this, 0) };
        if bg != 0 {
            unsafe { objc::msg_send(bg, "setFill", &[]) };
            graphics::fill_rect(b);
        }
    }
    if bt != 0 {
        let sep = unsafe { objc::msg_send(class("NSColor"), "separatorColor", &[]) };
        let rgba = graphics::rgba_of(sep);
        draw_rounded_box(
            rect(b.origin.x + 0.5, b.origin.y + 0.5, (b.size.width - 1.0).max(1.0), (b.size.height - 1.0).max(1.0)),
            0.0,
            None,
            Some((rgba, 1.0)),
        );
    }
}

// ---------------------------------------------------------------------------
// NSPopUpButton & NSPopUpButtonCell

struct PopUpState {
    menu: u64,
    selected: i64,
    pulls_down: bool,
    arrow_pos: u64,
}
impl Default for PopUpState {
    fn default() -> Self {
        Self { menu: 0, selected: -1, pulls_down: false, arrow_pos: 1 }
    }
}
static POPUPS: LazyLock<Mutex<HashMap<u64, PopUpState>>> = LazyLock::new(Default::default);

fn popup_key(this: u64) -> u64 {
    cell_key(this)
}
fn with_popup<R>(this: u64, f: impl FnOnce(&mut PopUpState) -> R) -> R {
    let k = popup_key(this);
    let mut g = POPUPS.lock().unwrap_or_else(|e| e.into_inner());
    f(g.entry(k).or_default())
}

unsafe extern "C" fn pubc_init_coder(this: u64, sel: u64, coder: u64) -> u64 {
    let this = unsafe { c_init_coder(this, sel, coder) };
    let m = super::nib::coder_object(coder, "NSMenu");
    let sel_idx = super::nib::coder_int(coder, "NSSelectedIndex").unwrap_or(-1);
    let pulls = super::nib::coder_bool(coder, "NSPullDown").unwrap_or(false);
    let arrow = super::nib::coder_int(coder, "NSArrowPosition").unwrap_or(1) as u64;
    let menu_item = super::nib::coder_object(coder, "NSMenuItem");
    with_popup(this, |s| {
        if m != 0 {
            retain_obj(m);
            s.menu = m;
        }
        s.selected = sel_idx;
        s.pulls_down = pulls;
        s.arrow_pos = arrow;
    });
    if m != 0 && sel_idx < 0 {
        let count = unsafe { objc::msg_send(m, "numberOfItems", &[]) as i64 };
        if menu_item != 0 {
            let idx = unsafe { objc::msg_send(m, "indexOfItem:", &[menu_item]) as i64 };
            if idx >= 0 {
                with_popup(this, |s| s.selected = idx);
            }
        } else if count > 0 {
            with_popup(this, |s| s.selected = 0);
        }
    }
    this
}
unsafe extern "C" fn pubc_init_text(this: u64, _: u64, title: u64, pulls: u8) -> u64 {
    let this = unsafe { c_init_text(this, 0, title) };
    with_popup(this, |s| s.pulls_down = pulls != 0);
    if title != 0 && !text(title).is_empty() {
        unsafe { pub_add_title(this, 0, title) };
    }
    this
}
unsafe extern "C" fn pub_init_frame(this: u64, _: u64, frame: NSRect, pulls: u8) -> u64 {
    let this = unsafe { send_r(this, "initWithFrame:", frame) };
    with_popup(this, |s| s.pulls_down = pulls != 0);
    this
}
unsafe extern "C" fn pub_pulls_down(this: u64, _: u64) -> u64 { yes(with_popup(this, |s| s.pulls_down)) }
unsafe extern "C" fn pub_set_pulls_down(this: u64, _: u64, p: u8) { with_popup(this, |s| s.pulls_down = p != 0); mark_ctrl_dirty(this); }
unsafe extern "C" fn pub_arrow_pos(this: u64, _: u64) -> u64 { with_popup(this, |s| s.arrow_pos) }
unsafe extern "C" fn pub_set_arrow_pos(this: u64, _: u64, a: u64) { with_popup(this, |s| s.arrow_pos = a); mark_ctrl_dirty(this); }

unsafe extern "C" fn pub_menu(this: u64, _: u64) -> u64 {
    let cur = with_popup(this, |s| s.menu);
    if cur != 0 {
        return cur;
    }
    let m = unsafe { objc::msg_send(class("NSMenu"), "alloc", &[]) };
    let m = unsafe { objc::msg_send(m, "init", &[]) };
    with_popup(this, |s| s.menu = m);
    m
}
unsafe extern "C" fn pub_set_menu(this: u64, _: u64, m: u64) {
    retain_obj(m);
    let old = with_popup(this, |s| std::mem::replace(&mut s.menu, m));
    if old != 0 && old != m { release_obj(old); }
    if m != 0 {
        let count = unsafe { objc::msg_send(m, "numberOfItems", &[]) as i64 };
        with_popup(this, |s| {
            if count == 0 {
                s.selected = -1;
            } else if s.selected < 0 || s.selected >= count {
                s.selected = 0;
            }
        });
    }
    mark_ctrl_dirty(this);
}
unsafe extern "C" fn pub_num_items(this: u64, cmd: u64) -> i64 {
    let m = unsafe { pub_menu(this, cmd) };
    if m == 0 { 0 } else { unsafe { objc::msg_send(m, "numberOfItems", &[]) as i64 } }
}
unsafe extern "C" fn pub_sel_idx(this: u64, cmd: u64) -> i64 {
    let count = unsafe { pub_num_items(this, cmd) };
    if count <= 0 {
        return -1;
    }
    with_popup(this, |s| {
        if s.selected < 0 || s.selected >= count {
            s.selected = 0;
        }
        s.selected
    })
}
unsafe extern "C" fn pub_item_array(this: u64, cmd: u64) -> u64 {
    let m = unsafe { pub_menu(this, cmd) };
    if m == 0 { empty_array() } else { unsafe { objc::msg_send(m, "itemArray", &[]) } }
}
unsafe extern "C" fn pub_item_titles(this: u64, cmd: u64) -> u64 {
    let n = unsafe { pub_num_items(this, cmd) };
    let mut titles = Vec::new();
    for i in 0..n {
        let it = unsafe { pub_item_at(this, cmd, i) };
        if it != 0 {
            let t = unsafe { objc::msg_send(it, "title", &[]) };
            if t != 0 { titles.push(t); }
        }
    }
    array_of(&titles)
}
unsafe extern "C" fn pub_item_at(this: u64, cmd: u64, idx: i64) -> u64 {
    let m = unsafe { pub_menu(this, cmd) };
    let n = if m == 0 { 0 } else { unsafe { objc::msg_send(m, "numberOfItems", &[]) as i64 } };
    if m == 0 || idx < 0 || idx >= n { 0 } else { unsafe { objc::msg_send(m, "itemAtIndex:", &[idx as u64]) } }
}
unsafe extern "C" fn pub_item_title(this: u64, cmd: u64, title: u64) -> u64 {
    let m = unsafe { pub_menu(this, cmd) };
    if m == 0 { 0 } else { unsafe { objc::msg_send(m, "itemWithTitle:", &[title]) } }
}
unsafe extern "C" fn pub_last_item(this: u64, cmd: u64) -> u64 {
    let n = unsafe { pub_num_items(this, cmd) };
    if n <= 0 { 0 } else { unsafe { pub_item_at(this, cmd, n - 1) } }
}
unsafe extern "C" fn pub_sel_item(this: u64, cmd: u64) -> u64 {
    let idx = unsafe { pub_sel_idx(this, cmd) };
    if idx < 0 { 0 } else { unsafe { pub_item_at(this, cmd, idx) } }
}
unsafe extern "C" fn pub_sel_tag(this: u64, cmd: u64) -> i64 {
    let it = unsafe { pub_sel_item(this, cmd) };
    if it == 0 { 0 } else { unsafe { objc::msg_send(it, "tag", &[]) as i64 } }
}
unsafe extern "C" fn pub_sel_title(this: u64, cmd: u64) -> u64 {
    let it = unsafe { pub_sel_item(this, cmd) };
    if it != 0 {
        let t = unsafe { objc::msg_send(it, "title", &[]) };
        if t != 0 && !text(t).is_empty() {
            return t;
        }
    }
    let fallback = with_cell(cell_key(this), |c| c.title.clone());
    ns(&fallback)
}
unsafe extern "C" fn pub_select_idx(this: u64, _: u64, idx: i64) {
    with_popup(this, |s| s.selected = idx);
    mark_ctrl_dirty(this);
}
unsafe extern "C" fn pub_select_item(this: u64, cmd: u64, item: u64) {
    let m = unsafe { pub_menu(this, cmd) };
    if m != 0 && item != 0 {
        let idx = unsafe { objc::msg_send(m, "indexOfItem:", &[item]) as i64 };
        with_popup(this, |s| s.selected = idx);
    } else if item == 0 {
        with_popup(this, |s| s.selected = -1);
    }
    mark_ctrl_dirty(this);
}
unsafe extern "C" fn pub_select_title(this: u64, cmd: u64, title: u64) {
    let m = unsafe { pub_menu(this, cmd) };
    if m != 0 {
        let idx = unsafe { objc::msg_send(m, "indexOfItemWithTitle:", &[title]) as i64 };
        if idx >= 0 {
            with_popup(this, |s| s.selected = idx);
        }
    }
    mark_ctrl_dirty(this);
}
unsafe extern "C" fn pub_select_tag(this: u64, cmd: u64, tag: i64) -> u64 {
    let m = unsafe { pub_menu(this, cmd) };
    if m != 0 {
        let idx = unsafe { objc::msg_send(m, "indexOfItemWithTag:", &[tag as u64]) as i64 };
        if idx >= 0 {
            with_popup(this, |s| s.selected = idx);
            mark_ctrl_dirty(this);
            return 1;
        }
    }
    0
}
unsafe extern "C" fn pub_remove_all(this: u64, cmd: u64) {
    let m = unsafe { pub_menu(this, cmd) };
    if m != 0 {
        unsafe { objc::msg_send(m, "removeAllItems", &[]) };
    }
    with_popup(this, |s| s.selected = -1);
    mark_ctrl_dirty(this);
}
unsafe extern "C" fn pub_remove_at(this: u64, cmd: u64, idx: i64) {
    let m = unsafe { pub_menu(this, cmd) };
    let n = unsafe { pub_num_items(this, cmd) };
    if m != 0 && idx >= 0 && idx < n {
        unsafe { objc::msg_send(m, "removeItemAtIndex:", &[idx as u64]) };
        let new_n = n - 1;
        with_popup(this, |s| {
            if new_n <= 0 {
                s.selected = -1;
            } else if s.selected >= new_n {
                s.selected = new_n - 1;
            }
        });
        mark_ctrl_dirty(this);
    }
}
unsafe extern "C" fn pub_remove_title(this: u64, cmd: u64, title: u64) {
    let m = unsafe { pub_menu(this, cmd) };
    if m != 0 {
        let idx = unsafe { objc::msg_send(m, "indexOfItemWithTitle:", &[title]) as i64 };
        if idx >= 0 {
            unsafe { pub_remove_at(this, cmd, idx) };
        }
    }
}
unsafe extern "C" fn pub_insert_title(this: u64, cmd: u64, title: u64, idx: i64) {
    let m = unsafe { pub_menu(this, cmd) };
    if m != 0 {
        let n = unsafe { pub_num_items(this, cmd) };
        let at = idx.clamp(0, n) as u64;
        unsafe { objc::msg_send(m, "insertItemWithTitle:action:keyEquivalent:atIndex:", &[title, 0, ns(""), at]) };
        with_popup(this, |s| if s.selected < 0 { s.selected = 0; });
        mark_ctrl_dirty(this);
    }
}
unsafe extern "C" fn pub_add_title(this: u64, cmd: u64, title: u64) {
    let m = unsafe { pub_menu(this, cmd) };
    if m != 0 {
        unsafe { objc::msg_send(m, "addItemWithTitle:action:keyEquivalent:", &[title, 0, ns("")]) };
        with_popup(this, |s| if s.selected < 0 { s.selected = 0; });
        mark_ctrl_dirty(this);
    }
}
unsafe extern "C" fn pub_add_titles(this: u64, cmd: u64, arr: u64) {
    if arr == 0 { return; }
    let n = unsafe { objc::msg_send(arr, "count", &[]) };
    for i in 0..n {
        let t = unsafe { objc::msg_send(arr, "objectAtIndex:", &[i]) };
        unsafe { pub_add_title(this, cmd, t) };
    }
}

unsafe extern "C" fn pub_intrinsic(this: u64, cmd: u64) -> NSSize {
    let title = text(unsafe { pub_sel_title(this, cmd) });
    let font = unsafe { c_font(this, 0) };
    let m = super::text::measure_text(&title, font, None);
    size((m.width + 38.0).max(64.0).ceil(), (m.height + 10.0).max(24.0).ceil())
}

unsafe extern "C" fn pub_draw_rect(this: u64, cmd: u64, _dirty: NSRect) {
    let b = view::bounds(this);
    if b.size.width <= 0.0 || b.size.height <= 0.0 {
        return;
    }
    let (bordered, hl, enabled, font, btn_img) = with_cell(cell_key(this), |c| {
        (c.bordered, c.highlighted, c.enabled, c.font, c.image)
    });
    let (pulls_down, arrow_pos) = with_popup(this, |s| (s.pulls_down, s.arrow_pos));
    let dark = appearance::is_dark();
    let r = rect(b.origin.x + 1.0, b.origin.y + 2.0, (b.size.width - 2.0).max(4.0), (b.size.height - 4.0).max(4.0));

    if bordered {
        let fill = if hl {
            if dark { [0.28, 0.28, 0.31, 1.0] } else { [0.90, 0.90, 0.92, 1.0] }
        } else if dark {
            [0.21, 0.21, 0.23, 0.96]
        } else {
            [1.0, 1.0, 1.0, 0.96]
        };
        let border = if dark { ([1.0, 1.0, 1.0, 0.14], 1.0) } else { ([0.0, 0.0, 0.0, 0.15], 1.0) };
        draw_rounded_box(r, 6.0, Some(fill), Some(border));
    }

    let sel_item = unsafe { pub_sel_item(this, cmd) };
    let item_img = if sel_item != 0 { unsafe { objc::msg_send(sel_item, "image", &[]) } } else { 0 };
    let icon = if item_img != 0 { item_img } else { btn_img };
    let title = text(unsafe { pub_sel_title(this, cmd) });

    let mut tx = r.origin.x + 9.0;
    let chevron_reserve = if arrow_pos == 0 { 8.0 } else { 24.0 };
    if icon != 0 {
        let isz = unsafe { get_s(icon, "size") };
        let ih = isz.height.clamp(12.0, (r.size.height - 6.0).max(12.0));
        let iw = if isz.height > 0.0 { (isz.width * ih / isz.height).min(20.0) } else { ih };
        let iy = r.origin.y + (r.size.height - ih) * 0.5;
        unsafe { send_r(icon, "drawInRect:", rect(tx, iy, iw, ih)) };
        tx += iw + 6.0;
    }

    let tw = (r.origin.x + r.size.width - chevron_reserve - tx).max(0.0);
    if !title.is_empty() && tw > 0.0 {
        let col = unsafe {
            objc::msg_send(
                class("NSColor"),
                if enabled { "labelColor" } else { "disabledControlTextColor" },
                &[],
            )
        };
        super::text::draw_text_aligned(&title, rect(tx, r.origin.y, tw, r.size.height), font, col, 0, true, true);
    }

    // Crisp macOS popup chevron indicator on the trailing side.
    if arrow_pos != 0 && r.size.width >= 24.0 {
        let cx = r.origin.x + r.size.width - 12.0;
        let cy = r.origin.y + r.size.height * 0.5;
        let fl = graphics::current_flipped();
        let fg = if dark {
            [0.88, 0.88, 0.90, if enabled { 0.82 } else { 0.35 }]
        } else {
            [0.12, 0.12, 0.14, if enabled { 0.78 } else { 0.35 }]
        };
        if pulls_down {
            // Single downward chevron `⌄`
            let dy = if fl { 1.5 } else { -1.5 };
            stroke_polyline(&[(cx - 3.2, cy - dy), (cx, cy + dy * 1.3), (cx + 3.2, cy - dy)], fg, 1.45);
        } else {
            // Double up/down macOS popup chevron `⌃` above `⌄`
            let up_dir = if fl { -1.0 } else { 1.0 };
            let y_up = cy + up_dir * 3.0;
            let y_dn = cy - up_dir * 3.0;
            stroke_polyline(
                &[(cx - 2.8, y_up - up_dir * 1.3), (cx, y_up + up_dir * 1.5), (cx + 2.8, y_up - up_dir * 1.3)],
                fg,
                1.35,
            );
            stroke_polyline(
                &[(cx - 2.8, y_dn + up_dir * 1.3), (cx, y_dn - up_dir * 1.5), (cx + 2.8, y_dn + up_dir * 1.3)],
                fg,
                1.35,
            );
        }
    }
}

// ---------------------------------------------------------------------------
// NSSegmentedControl

#[derive(Clone, Default)]
struct SegItem {
    label: String,
    image: u64,
    width: f64,
    selected: bool,
    enabled: bool,
}
#[derive(Clone)]
struct SegCtrlState {
    segments: Vec<SegItem>,
    selected: i64,
    style: i64,
    tracking: u64,
}
impl Default for SegCtrlState {
    fn default() -> Self {
        Self { segments: Vec::new(), selected: -1, style: 0, tracking: 0 }
    }
}
static SEG_ITEMS: LazyLock<Mutex<HashMap<u64, SegItem>>> = LazyLock::new(Default::default);
static SEG_CTRLS: LazyLock<Mutex<HashMap<u64, SegCtrlState>>> = LazyLock::new(Default::default);

fn with_seg<R>(this: u64, f: impl FnOnce(&mut SegCtrlState) -> R) -> R {
    let k = cell_key(this);
    let mut g = SEG_CTRLS.lock().unwrap_or_else(|e| e.into_inner());
    f(g.entry(k).or_default())
}

unsafe extern "C" fn segi_init_coder(this: u64, _: u64, coder: u64) -> u64 {
    let lbl = super::nib::coder_string(coder, "NSSegmentItemLabel").unwrap_or_default();
    let img = super::nib::coder_object(coder, "NSSegmentItemImage");
    let w = super::nib::coder_f64(coder, "NSSegmentItemWidth").unwrap_or(0.0);
    let sel = super::nib::coder_bool(coder, "NSSegmentItemSelected").unwrap_or(false);
    let dis = super::nib::coder_bool(coder, "NSSegmentItemDisabled").unwrap_or(false);
    if img != 0 { retain_obj(img); }
    SEG_ITEMS.lock().unwrap_or_else(|e| e.into_inner()).insert(
        this,
        SegItem { label: lbl, image: img, width: w, selected: sel, enabled: !dis },
    );
    this
}
unsafe extern "C" fn segc_init_coder(this: u64, sel: u64, coder: u64) -> u64 {
    let this = unsafe { c_init_coder(this, sel, coder) };
    let items_arr = super::nib::coder_object(coder, "NSSegmentImages");
    let sel_idx = super::nib::coder_int(coder, "NSSelectedSegment").unwrap_or(-1);
    let style = super::nib::coder_int(coder, "NSSegmentStyle").unwrap_or(0);
    let mut segs = Vec::new();
    if items_arr != 0 {
        let n = unsafe { objc::msg_send(items_arr, "count", &[]) };
        let map = SEG_ITEMS.lock().unwrap_or_else(|e| e.into_inner());
        for i in 0..n {
            let it = unsafe { objc::msg_send(items_arr, "objectAtIndex:", &[i]) };
            if let Some(si) = map.get(&it) {
                segs.push(si.clone());
            } else {
                segs.push(SegItem { enabled: true, ..Default::default() });
            }
        }
    }
    with_seg(this, |s| {
        s.segments = segs;
        s.selected = sel_idx;
        s.style = style;
        if s.selected < 0 {
            if let Some(pos) = s.segments.iter().position(|x| x.selected) {
                s.selected = pos as i64;
            }
        }
    });
    this
}
unsafe extern "C" fn seg_with_labels(cls: u64, _: u64, labels: u64, tracking: u64, target: u64, action: u64) -> u64 {
    let o = unsafe { objc::msg_send(cls, "alloc", &[]) };
    let o = unsafe { objc::msg_send(o, "init", &[]) };
    let n = if labels != 0 { unsafe { objc::msg_send(labels, "count", &[]) as i64 } } else { 0 };
    unsafe {
        seg_set_count(o, 0, n);
        seg_set_tracking(o, 0, tracking);
        c_set_target(o, 0, target);
        c_set_action(o, 0, action);
        for i in 0..n {
            let l = objc::msg_send(labels, "objectAtIndex:", &[i as u64]);
            seg_set_label(o, 0, l, i);
        }
        objc::msg_send(o, "sizeToFit", &[]);
    }
    objc::push_autorelease(o)
}
unsafe extern "C" fn seg_with_images(cls: u64, _: u64, images: u64, tracking: u64, target: u64, action: u64) -> u64 {
    let o = unsafe { objc::msg_send(cls, "alloc", &[]) };
    let o = unsafe { objc::msg_send(o, "init", &[]) };
    let n = if images != 0 { unsafe { objc::msg_send(images, "count", &[]) as i64 } } else { 0 };
    unsafe {
        seg_set_count(o, 0, n);
        seg_set_tracking(o, 0, tracking);
        c_set_target(o, 0, target);
        c_set_action(o, 0, action);
        for i in 0..n {
            let im = objc::msg_send(images, "objectAtIndex:", &[i as u64]);
            seg_set_image(o, 0, im, i);
        }
        objc::msg_send(o, "sizeToFit", &[]);
    }
    objc::push_autorelease(o)
}
unsafe extern "C" fn seg_count(this: u64, _: u64) -> i64 { with_seg(this, |s| s.segments.len() as i64) }
unsafe extern "C" fn seg_set_count(this: u64, _: u64, n: i64) {
    with_seg(this, |s| s.segments.resize_with(n.max(0) as usize, || SegItem { enabled: true, ..Default::default() }));
    mark_ctrl_dirty(this);
}
unsafe extern "C" fn seg_selected(this: u64, _: u64) -> i64 { with_seg(this, |s| s.selected) }
unsafe extern "C" fn seg_set_selected(this: u64, _: u64, idx: i64) {
    with_seg(this, |s| {
        s.selected = idx;
        for (i, seg) in s.segments.iter_mut().enumerate() {
            seg.selected = (i as i64) == idx;
        }
    });
    mark_ctrl_dirty(this);
}
unsafe extern "C" fn seg_style(this: u64, _: u64) -> i64 { with_seg(this, |s| s.style) }
unsafe extern "C" fn seg_set_style(this: u64, _: u64, st: i64) { with_seg(this, |s| s.style = st); }
unsafe extern "C" fn seg_tracking(this: u64, _: u64) -> u64 { with_seg(this, |s| s.tracking) }
unsafe extern "C" fn seg_set_tracking(this: u64, _: u64, t: u64) { with_seg(this, |s| s.tracking = t); }
unsafe extern "C" fn seg_label(this: u64, _: u64, i: i64) -> u64 {
    let l = with_seg(this, |s| s.segments.get(i as usize).map(|x| x.label.clone()).unwrap_or_default());
    if l.is_empty() { 0 } else { ns(&l) }
}
unsafe extern "C" fn seg_set_label(this: u64, _: u64, l: u64, i: i64) {
    let t = text(l);
    with_seg(this, |s| if let Some(x) = s.segments.get_mut(i as usize) { x.label = t; });
    mark_ctrl_dirty(this);
}
unsafe extern "C" fn seg_image(this: u64, _: u64, i: i64) -> u64 {
    with_seg(this, |s| s.segments.get(i as usize).map(|x| x.image).unwrap_or(0))
}
unsafe extern "C" fn seg_set_image(this: u64, _: u64, img: u64, i: i64) {
    retain_obj(img);
    with_seg(this, |s| if let Some(x) = s.segments.get_mut(i as usize) { x.image = img; });
    mark_ctrl_dirty(this);
}
unsafe extern "C" fn seg_width(this: u64, _: u64, i: i64) -> f64 {
    with_seg(this, |s| s.segments.get(i as usize).map(|x| x.width).unwrap_or(0.0))
}
unsafe extern "C" fn seg_set_width(this: u64, _: u64, w: f64, i: i64) {
    with_seg(this, |s| if let Some(x) = s.segments.get_mut(i as usize) { x.width = w; });
    mark_ctrl_dirty(this);
}
unsafe extern "C" fn seg_enabled(this: u64, _: u64, i: i64) -> u64 {
    yes(with_seg(this, |s| s.segments.get(i as usize).map(|x| x.enabled).unwrap_or(false)))
}
unsafe extern "C" fn seg_set_enabled(this: u64, _: u64, e: u8, i: i64) {
    with_seg(this, |s| if let Some(x) = s.segments.get_mut(i as usize) { x.enabled = e != 0; });
    mark_ctrl_dirty(this);
}
unsafe extern "C" fn seg_is_sel(this: u64, _: u64, i: i64) -> u64 {
    yes(with_seg(this, |s| s.selected == i || s.segments.get(i as usize).map(|x| x.selected).unwrap_or(false)))
}
unsafe extern "C" fn seg_set_is_sel(this: u64, _: u64, on: u8, i: i64) {
    with_seg(this, |s| {
        if let Some(x) = s.segments.get_mut(i as usize) { x.selected = on != 0; }
        if on != 0 { s.selected = i; }
    });
    mark_ctrl_dirty(this);
}
unsafe extern "C" fn seg_intrinsic(this: u64, _: u64) -> NSSize {
    let font = unsafe { c_font(this, 0) };
    let segs = with_seg(this, |s| s.segments.clone());
    if segs.is_empty() {
        return size(48.0, 24.0);
    }
    let mut w = 4.0;
    for seg in &segs {
        if seg.width > 0.0 {
            w += seg.width;
        } else {
            let m = super::text::measure_text(&seg.label, font, None);
            w += (m.width + if seg.image != 0 { 22.0 } else { 0.0 } + 16.0).max(28.0);
        }
    }
    size(w.ceil(), 24.0)
}
unsafe extern "C" fn seg_mouse_down(this: u64, _: u64, ev: u64) {
    let Some(e) = event::get(ev) else { return };
    let local = view::convert_point(point(e.x, e.y), 0, this);
    let b = view::bounds(this);
    let n = with_seg(this, |s| s.segments.len());
    if n == 0 || b.size.width <= 0.0 { return; }
    let idx = (((local.x - b.origin.x) / (b.size.width / n as f64)).floor() as i64).clamp(0, n as i64 - 1);
    unsafe { seg_set_selected(this, 0, idx) };
    unsafe { ctl_perform_click(this, 0, this) };
}
unsafe extern "C" fn seg_draw_rect(this: u64, _: u64, _dirty: NSRect) {
    let b = view::bounds(this);
    let (segs, sel) = with_seg(this, |s| (s.segments.clone(), s.selected));
    if segs.is_empty() || b.size.width <= 0.0 || b.size.height <= 0.0 {
        return;
    }
    let dark = appearance::is_dark();
    let r = rect(b.origin.x + 0.5, b.origin.y + 1.0, (b.size.width - 1.0).max(2.0), (b.size.height - 2.0).max(2.0));
    let bg = if dark { [0.18, 0.18, 0.20, 0.95] } else { [0.91, 0.91, 0.93, 0.95] };
    let border = if dark { ([1.0, 1.0, 1.0, 0.12], 1.0) } else { ([0.0, 0.0, 0.0, 0.12], 1.0) };
    draw_rounded_box(r, 6.0, Some(bg), Some(border));

    let n = segs.len();
    let seg_w = r.size.width / n as f64;
    let font = unsafe { c_font(this, 0) };
    for (i, seg) in segs.iter().enumerate() {
        let sx = r.origin.x + i as f64 * seg_w;
        let sr = rect(sx + 1.5, r.origin.y + 1.5, (seg_w - 3.0).max(1.0), (r.size.height - 3.0).max(1.0));
        let is_sel = sel == i as i64 || seg.selected;
        if is_sel {
            let pill = if dark { [0.32, 0.32, 0.35, 1.0] } else { [1.0, 1.0, 1.0, 1.0] };
            draw_rounded_box(sr, 4.5, Some(pill), None);
        }
        if seg.image != 0 {
            let isz = unsafe { get_s(seg.image, "size") };
            let ih = isz.height.clamp(11.0, (sr.size.height - 4.0).max(11.0));
            let iw = if isz.height > 0.0 { (isz.width * ih / isz.height).min(sr.size.width) } else { ih };
            let ix = sr.origin.x + (sr.size.width - iw) * 0.5;
            let iy = sr.origin.y + (sr.size.height - ih) * 0.5;
            unsafe { send_r(seg.image, "drawInRect:", rect(ix, iy, iw, ih)) };
        }
        if !seg.label.is_empty() {
            let col = unsafe { objc::msg_send(class("NSColor"), "labelColor", &[]) };
            super::text::draw_text_aligned(&seg.label, sr, font, col, 2, true, true);
        }
    }
}

// ---------------------------------------------------------------------------
// NSTableColumn, NSTableHeaderView, NSTableRowView, NSTableView, NSOutlineView

struct TableColumnState {
    ident: u64,
    title: String,
    width: f64,
    min_w: f64,
    max_w: f64,
    resizing: u64,
    hidden: bool,
    editable: bool,
    header_cell: u64,
    data_cell: u64,
    table_view: u64,
}
impl Default for TableColumnState {
    fn default() -> Self {
        Self {
            ident: 0,
            title: String::new(),
            width: 120.0,
            min_w: 16.0,
            max_w: 10000.0,
            resizing: 3,
            hidden: false,
            editable: true,
            header_cell: 0,
            data_cell: 0,
            table_view: 0,
        }
    }
}
fn tcs(obj: u64) -> Option<&'static mut TableColumnState> {
    st_of::<TableColumnState>(obj, "NSTableColumn")
}

unsafe extern "C" fn tc_init(this: u64, _: u64) -> u64 { let _ = tcs(this); this }
unsafe extern "C" fn tc_init_id(this: u64, _: u64, id: u64) -> u64 {
    let c = if id != 0 { unsafe { objc::msg_send(id, "copy", &[]) } } else { 0 };
    if let Some(s) = tcs(this) { s.ident = c; }
    this
}
unsafe extern "C" fn tc_init_coder(this: u64, _: u64, coder: u64) -> u64 {
    let id = super::nib::coder_object(coder, "NSIdentifier");
    let w = super::nib::coder_f64(coder, "NSWidth").unwrap_or(150.0);
    let min_w = super::nib::coder_f64(coder, "NSMinWidth").unwrap_or(16.0);
    let max_w = super::nib::coder_f64(coder, "NSMaxWidth").unwrap_or(10000.0);
    let rmask = super::nib::coder_int(coder, "NSResizingMask").unwrap_or(3) as u64;
    let edit = super::nib::coder_bool(coder, "NSIsEditable").unwrap_or(true);
    let hcell = super::nib::coder_object(coder, "NSHeaderCell");
    let dcell = super::nib::coder_object(coder, "NSDataCell");
    let tv = super::nib::coder_object(coder, "NSTableView");
    let hdr_title = if hcell != 0 { with_cell(hcell, |c| c.title.clone()) } else { String::new() };
    if let Some(s) = tcs(this) {
        if id != 0 { retain_obj(id); s.ident = id; }
        s.width = w;
        s.min_w = min_w;
        s.max_w = max_w;
        s.resizing = rmask;
        s.editable = edit;
        s.title = hdr_title;
        if hcell != 0 { retain_obj(hcell); s.header_cell = hcell; }
        if dcell != 0 { retain_obj(dcell); s.data_cell = dcell; }
        s.table_view = tv;
    }
    this
}
unsafe extern "C" fn tc_ident(this: u64, _: u64) -> u64 { tcs(this).map(|s| s.ident).unwrap_or(0) }
unsafe extern "C" fn tc_set_ident(this: u64, _: u64, id: u64) {
    let c = if id != 0 { unsafe { objc::msg_send(id, "copy", &[]) } } else { 0 };
    if let Some(s) = tcs(this) {
        let old = std::mem::replace(&mut s.ident, c);
        release_obj(old);
    }
}
unsafe extern "C" fn tc_title(this: u64, _: u64) -> u64 {
    let t = tcs(this).map(|s| s.title.clone()).unwrap_or_default();
    ns(&t)
}
unsafe extern "C" fn tc_set_title(this: u64, _: u64, t: u64) {
    let s = text(t);
    if let Some(st) = tcs(this) { st.title = s; }
}
unsafe extern "C" fn tc_width(this: u64, _: u64) -> f64 { tcs(this).map(|s| s.width).unwrap_or(120.0) }
unsafe extern "C" fn tc_set_width(this: u64, _: u64, w: f64) {
    if let Some(s) = tcs(this) { s.width = w.clamp(s.min_w, s.max_w.max(s.min_w)); }
}
unsafe extern "C" fn tc_min_width(this: u64, _: u64) -> f64 { tcs(this).map(|s| s.min_w).unwrap_or(16.0) }
unsafe extern "C" fn tc_set_min_width(this: u64, _: u64, w: f64) { if let Some(s) = tcs(this) { s.min_w = w; } }
unsafe extern "C" fn tc_max_width(this: u64, _: u64) -> f64 { tcs(this).map(|s| s.max_w).unwrap_or(10000.0) }
unsafe extern "C" fn tc_set_max_width(this: u64, _: u64, w: f64) { if let Some(s) = tcs(this) { s.max_w = w; } }
unsafe extern "C" fn tc_resizing(this: u64, _: u64) -> u64 { tcs(this).map(|s| s.resizing).unwrap_or(3) }
unsafe extern "C" fn tc_set_resizing(this: u64, _: u64, r: u64) { if let Some(s) = tcs(this) { s.resizing = r; } }
unsafe extern "C" fn tc_hidden(this: u64, _: u64) -> u64 { yes(tcs(this).map(|s| s.hidden).unwrap_or(false)) }
unsafe extern "C" fn tc_set_hidden(this: u64, _: u64, h: u8) { if let Some(s) = tcs(this) { s.hidden = h != 0; } }
unsafe extern "C" fn tc_editable(this: u64, _: u64) -> u64 { yes(tcs(this).map(|s| s.editable).unwrap_or(true)) }
unsafe extern "C" fn tc_set_editable(this: u64, _: u64, e: u8) { if let Some(s) = tcs(this) { s.editable = e != 0; } }
unsafe extern "C" fn tc_header_cell(this: u64, _: u64) -> u64 {
    let cur = tcs(this).map(|s| s.header_cell).unwrap_or(0);
    if cur != 0 { return cur; }
    let c = unsafe { objc::msg_send(class("NSTableHeaderCell"), "new", &[]) };
    if let Some(s) = tcs(this) { s.header_cell = c; }
    c
}
unsafe extern "C" fn tc_set_header_cell(this: u64, _: u64, c: u64) {
    retain_obj(c);
    if let Some(s) = tcs(this) {
        let old = std::mem::replace(&mut s.header_cell, c);
        release_obj(old);
    }
}
unsafe extern "C" fn tc_data_cell(this: u64, _: u64) -> u64 {
    let cur = tcs(this).map(|s| s.data_cell).unwrap_or(0);
    if cur != 0 { return cur; }
    let c = unsafe { objc::msg_send(class("NSTextFieldCell"), "new", &[]) };
    if let Some(s) = tcs(this) { s.data_cell = c; }
    c
}
unsafe extern "C" fn tc_set_data_cell(this: u64, _: u64, c: u64) {
    retain_obj(c);
    if let Some(s) = tcs(this) {
        let old = std::mem::replace(&mut s.data_cell, c);
        release_obj(old);
    }
}
unsafe extern "C" fn tc_table_view(this: u64, _: u64) -> u64 { tcs(this).map(|s| s.table_view).unwrap_or(0) }
unsafe extern "C" fn tc_set_table_view(this: u64, _: u64, tv: u64) { if let Some(s) = tcs(this) { s.table_view = tv; } }

static THV_TABLE: LazyLock<Mutex<HashMap<u64, u64>>> = LazyLock::new(Default::default);
unsafe extern "C" fn thv_table(this: u64, _: u64) -> u64 { THV_TABLE.lock().unwrap_or_else(|e| e.into_inner()).get(&this).copied().unwrap_or(0) }
unsafe extern "C" fn thv_set_table(this: u64, _: u64, tv: u64) { THV_TABLE.lock().unwrap_or_else(|e| e.into_inner()).insert(this, tv); }

#[derive(Clone, Default)]
struct RowViewState {
    selected: bool,
    emphasized: bool,
    group_style: bool,
    hl_style: i64,
    col_views: Vec<u64>,
    outline_expandable: bool,
    outline_expanded: bool,
    outline_indent: f64,
}
static ROW_VIEWS: LazyLock<Mutex<HashMap<u64, RowViewState>>> = LazyLock::new(Default::default);
fn with_row_view<R>(this: u64, f: impl FnOnce(&mut RowViewState) -> R) -> R {
    let mut g = ROW_VIEWS.lock().unwrap_or_else(|e| e.into_inner());
    f(g.entry(this).or_default())
}
unsafe extern "C" fn trv_selected(this: u64, _: u64) -> u64 { yes(with_row_view(this, |r| r.selected)) }
unsafe extern "C" fn trv_set_selected(this: u64, _: u64, s: u8) { with_row_view(this, |r| r.selected = s != 0); mark_ctrl_dirty(this); }
unsafe extern "C" fn trv_emphasized(this: u64, _: u64) -> u64 { yes(with_row_view(this, |r| r.emphasized)) }
unsafe extern "C" fn trv_set_emphasized(this: u64, _: u64, e: u8) { with_row_view(this, |r| r.emphasized = e != 0); mark_ctrl_dirty(this); }
unsafe extern "C" fn trv_group(this: u64, _: u64) -> u64 { yes(with_row_view(this, |r| r.group_style)) }
unsafe extern "C" fn trv_set_group(this: u64, _: u64, g: u8) { with_row_view(this, |r| r.group_style = g != 0); mark_ctrl_dirty(this); }
unsafe extern "C" fn trv_bg_style(this: u64, _: u64) -> i64 { if with_row_view(this, |r| r.selected) { 1 } else { 0 } }
unsafe extern "C" fn trv_hl_style(this: u64, _: u64) -> i64 { with_row_view(this, |r| r.hl_style) }
unsafe extern "C" fn trv_set_hl_style(this: u64, _: u64, s: i64) { with_row_view(this, |r| r.hl_style = s); }
unsafe extern "C" fn trv_num_cols(this: u64, _: u64) -> i64 { with_row_view(this, |r| r.col_views.len() as i64) }
unsafe extern "C" fn trv_view_at_col(this: u64, _: u64, col: i64) -> u64 {
    with_row_view(this, |r| r.col_views.get(col as usize).copied().unwrap_or(0))
}
unsafe extern "C" fn trv_draw_sel(this: u64, _: u64, _r: NSRect) {
    let b = view::bounds(this);
    let (hl_style, emph) = with_row_view(this, |rv| (rv.hl_style, rv.emphasized));
    if hl_style < 0 {
        return;
    }
    let dark = appearance::is_dark();
    let pal = graphics::palette();
    let fill = if emph {
        [pal.accent[0], pal.accent[1], pal.accent[2], if dark { 0.42 } else { 0.24 }]
    } else if dark {
        [1.0, 1.0, 1.0, 0.11]
    } else {
        [0.0, 0.0, 0.0, 0.08]
    };
    let pill = rect(b.origin.x + 6.0, b.origin.y + 1.0, (b.size.width - 12.0).max(2.0), (b.size.height - 2.0).max(2.0));
    draw_rounded_box(pill, 5.5, Some(fill), None);
}
unsafe extern "C" fn trv_draw_rect(this: u64, _: u64, dirty: NSRect) {
    let (sel, exp_able, exp_open, indent) = with_row_view(this, |r| {
        (r.selected, r.outline_expandable, r.outline_expanded, r.outline_indent)
    });
    if sel {
        unsafe { send_r(this, "drawSelectionInRect:", dirty) };
    }
    if exp_able {
        let b = view::bounds(this);
        let cx = b.origin.x + (indent - 9.0).max(7.0);
        let cy = b.origin.y + b.size.height * 0.5;
        let dark = appearance::is_dark();
        let fg = if dark { [0.85, 0.85, 0.88, 0.65] } else { [0.2, 0.2, 0.22, 0.60] };
        if exp_open {
            // Downward chevron `⌄`
            stroke_polyline(&[(cx - 3.2, cy - 1.5), (cx, cy + 2.0), (cx + 3.2, cy - 1.5)], fg, 1.35);
        } else {
            // Rightward chevron `›`
            stroke_polyline(&[(cx - 1.5, cy - 3.2), (cx + 2.0, cy), (cx - 1.5, cy + 3.2)], fg, 1.35);
        }
    }
}

#[derive(Clone)]
struct OutlineFlatRow {
    item: u64,
    parent: u64,
    child_idx: usize,
    level: usize,
    expandable: bool,
    group: bool,
}

struct TableState {
    delegate: u64,
    datasource: u64,
    columns: Vec<u64>,
    outline_col: u64,
    header_view: u64,
    bg_color: u64,
    alt_bg: bool,
    auto_row_heights: bool,
    row_height: f64,
    spacing: NSSize,
    sel_hl_style: i64,
    style: i64,
    allows_empty_sel: bool,
    allows_multi_sel: bool,
    indent_per_level: f64,
    double_action: u64,
    registered_nibs: HashMap<String, u64>,
    prototype_ext_objs: HashMap<String, u64>,
    selected_rows: Vec<usize>,
    expanded_items: Vec<u64>,
    flat_outline: Vec<OutlineFlatRow>,
    row_views: Vec<u64>,
    row_rects: Vec<NSRect>,
    num_rows_cached: usize,
    needs_reload: bool,
    reloading: bool,
}

impl Default for TableState {
    fn default() -> Self {
        Self {
            delegate: 0,
            datasource: 0,
            columns: Vec::new(),
            outline_col: 0,
            header_view: 0,
            bg_color: 0,
            alt_bg: false,
            auto_row_heights: false,
            row_height: 24.0,
            spacing: size(0.0, 2.0),
            sel_hl_style: 0,
            style: 0,
            allows_empty_sel: true,
            allows_multi_sel: false,
            indent_per_level: 14.0,
            double_action: 0,
            registered_nibs: HashMap::new(),
            prototype_ext_objs: HashMap::new(),
            selected_rows: Vec::new(),
            expanded_items: Vec::new(),
            flat_outline: Vec::new(),
            row_views: Vec::new(),
            row_rects: Vec::new(),
            num_rows_cached: 0,
            needs_reload: true,
            reloading: false,
        }
    }
}

static TABLES: LazyLock<Mutex<HashMap<u64, TableState>>> = LazyLock::new(Default::default);
fn with_table<R>(this: u64, f: impl FnOnce(&mut TableState) -> R) -> R {
    let mut g = TABLES.lock().unwrap_or_else(|e| e.into_inner());
    f(g.entry(this).or_default())
}

unsafe extern "C" fn tv_init_frame(this: u64, _: u64, r: NSRect) -> u64 {
    if let Some(v) = view::vs(this) {
        v.frame = r;
        v.bounds = rect(0.0, 0.0, r.size.width, r.size.height);
    }
    with_table(this, |_| {});
    this
}

unsafe extern "C" fn tv_init_coder(this: u64, sel: u64, coder: u64) -> u64 {
    let this = unsafe { ctl_init_coder(this, sel, coder) };
    let cols = super::nib::coder_object(coder, "NSTableColumns");
    let rh = super::nib::coder_f64(coder, "NSRowHeight").unwrap_or(24.0);
    let sp_w = super::nib::coder_f64(coder, "NSIntercellSpacingWidth").unwrap_or(0.0);
    let sp_h = super::nib::coder_f64(coder, "NSIntercellSpacingHeight").unwrap_or(0.0);
    let bg = super::nib::coder_object(coder, "NSBackgroundColor");
    let hl = super::nib::coder_int(coder, "NSTableViewSelectionHighlightStyle").unwrap_or(0);
    let ds = super::nib::coder_object(coder, "NSDataSource");
    let del = super::nib::coder_object(coder, "NSDelegate");
    let archived = super::nib::coder_object(coder, "NSTableViewArchivedReusableViewsKey");
    let proto_ext = super::nib::coder_object(coder, "NSTableViewCellPrototypeNibExternalObjects");

    with_table(this, |t| {
        t.row_height = rh.max(16.0);
        t.spacing = size(sp_w.max(0.0), sp_h.max(0.0));
        t.sel_hl_style = hl;
        if bg != 0 {
            retain_obj(bg);
            t.bg_color = bg;
        }
        if ds != 0 { t.datasource = ds; }
        if del != 0 { t.delegate = del; }
        t.needs_reload = true;
    });

    if cols != 0 {
        let n = unsafe { objc::msg_send(cols, "count", &[]) };
        for i in 0..n {
            let col = unsafe { objc::msg_send(cols, "objectAtIndex:", &[i]) };
            if col != 0 {
                unsafe { tv_add_col(this, 0, col) };
            }
        }
    }

    if archived != 0 {
        let keys = unsafe { objc::msg_send(archived, "allKeys", &[]) };
        if keys != 0 {
            let n = unsafe { objc::msg_send(keys, "count", &[]) };
            for i in 0..n {
                let k = unsafe { objc::msg_send(keys, "objectAtIndex:", &[i]) };
                let nib = unsafe { objc::msg_send(archived, "objectForKey:", &[k]) };
                if k != 0 && nib != 0 {
                    unsafe { tv_register_nib(this, 0, nib, k) };
                }
            }
        }
    }

    if proto_ext != 0 {
        let keys = unsafe { objc::msg_send(proto_ext, "allKeys", &[]) };
        if keys != 0 {
            let n = unsafe { objc::msg_send(keys, "count", &[]) };
            for i in 0..n {
                let k = unsafe { objc::msg_send(keys, "objectAtIndex:", &[i]) };
                let dict = unsafe { objc::msg_send(proto_ext, "objectForKey:", &[k]) };
                let ks = text(k);
                if !ks.is_empty() && dict != 0 {
                    retain_obj(dict);
                    with_table(this, |t| {
                        t.prototype_ext_objs.insert(ks, dict);
                    });
                }
            }
        }
    }
    this
}

unsafe extern "C" fn ov_init_coder(this: u64, sel: u64, coder: u64) -> u64 {
    let this = unsafe { tv_init_coder(this, sel, coder) };
    let ind = super::nib::coder_f64(coder, "NSOutlineViewIndentationPerLevelKey").unwrap_or(14.0);
    let ocol = super::nib::coder_object(coder, "NSOutlineTableColumn");
    with_table(this, |t| {
        t.indent_per_level = if ind > 0.0 { ind } else { 14.0 };
        if ocol != 0 {
            t.outline_col = ocol;
        } else if let Some(&first_col) = t.columns.first() {
            t.outline_col = first_col;
        }
    });
    this
}

fn make_plain_cell_label(val_obj: u64, width: f64, height: f64, is_group: bool) -> u64 {
    let s = if val_obj == 0 {
        String::new()
    } else if is_kind(val_obj, "NSString") {
        text(val_obj)
    } else if is_kind(val_obj, "NSAttributedString") {
        text(unsafe { objc::msg_send(val_obj, "string", &[]) })
    } else if responds(val_obj, "description") {
        text(unsafe { objc::msg_send(val_obj, "description", &[]) })
    } else {
        String::new()
    };
    let tf = unsafe { tf_label(class("NSTextField"), 0, ns(&s)) };
    if is_group {
        let col = unsafe { objc::msg_send(class("NSColor"), "secondaryLabelColor", &[]) };
        unsafe { tf_set_text_color(tf, 0, col) };
        let bold = unsafe { send_f(class("NSFont"), "boldSystemFontOfSize:", 11.0) };
        if bold != 0 {
            unsafe { c_set_font(tf, 0, bold) };
        }
    }
    unsafe { send_r(tf, "setFrame:", rect(0.0, 0.0, width.max(20.0), height.max(16.0))) };
    tf
}

fn outline_item_eq(a: u64, b: u64) -> bool {
    if a == b {
        return true;
    }
    if a == 0 || b == 0 {
        return false;
    }
    responds(a, "isEqual:") && (unsafe { objc::msg_send(a, "isEqual:", &[b]) } & 0xff) != 0
}

fn outline_contains(list: &[u64], item: u64) -> bool {
    item != 0 && list.iter().any(|&x| outline_item_eq(x, item))
}

fn ov_collect_flat(this: u64, ds: u64, del: u64, expanded: &[u64]) -> Vec<OutlineFlatRow> {
    let mut out = Vec::new();
    if ds == 0 || !responds(ds, "outlineView:numberOfChildrenOfItem:") || !responds(ds, "outlineView:child:ofItem:") {
        return out;
    }
    fn walk(
        this: u64,
        ds: u64,
        del: u64,
        parent: u64,
        level: usize,
        expanded: &[u64],
        ancestors: &mut Vec<u64>,
        out: &mut Vec<OutlineFlatRow>,
    ) {
        if level > 16 || out.len() >= 1024 {
            return;
        }
        let n = unsafe { objc::msg_send(ds, "outlineView:numberOfChildrenOfItem:", &[this, parent]) as i64 };
        for i in 0..n.clamp(0, 512) {
            let item = unsafe { objc::msg_send(ds, "outlineView:child:ofItem:", &[this, i as u64, parent]) };
            if item == 0 || outline_contains(ancestors, item) {
                continue;
            }
            retain_obj(item);
            let expandable = responds(ds, "outlineView:isItemExpandable:")
                && (unsafe { objc::msg_send(ds, "outlineView:isItemExpandable:", &[this, item]) } & 0xff) != 0;
            let group = del != 0
                && responds(del, "outlineView:isGroupItem:")
                && (unsafe { objc::msg_send(del, "outlineView:isGroupItem:", &[this, item]) } & 0xff) != 0;
            // Group headers in macOS source-list sidebars auto-expand unless explicitly collapsed.
            let is_open = outline_contains(expanded, item) || (group && expandable && level == 0);
            out.push(OutlineFlatRow {
                item,
                parent,
                child_idx: i as usize,
                level,
                expandable,
                group,
            });
            if expandable && is_open {
                ancestors.push(item);
                walk(this, ds, del, item, level + 1, expanded, ancestors, out);
                ancestors.pop();
            }
        }
    }
    let mut ancestors = Vec::new();
    walk(this, ds, del, 0, 0, expanded, &mut ancestors, &mut out);
    out
}

fn materialize_table_or_outline(this: u64, is_outline: bool) {
    let (already, ds, del, cols, base_rh, sp, indent_lvl, sel_rows, sel_hl, expanded) = with_table(this, |t| {
        if t.reloading {
            return (true, 0, 0, Vec::new(), 24.0, size(0.0, 0.0), 14.0, Vec::new(), 0, Vec::new());
        }
        t.reloading = true;
        t.needs_reload = false;
        (
            false,
            t.datasource,
            t.delegate,
            t.columns.clone(),
            t.row_height.max(16.0),
            t.spacing,
            t.indent_per_level.max(8.0),
            t.selected_rows.clone(),
            t.sel_hl_style,
            t.expanded_items.clone(),
        )
    });
    if already {
        return;
    }

    let old_rows = with_table(this, |t| std::mem::take(&mut t.row_views));
    for rv in old_rows {
        if rv != 0 {
            ROW_VIEWS.lock().unwrap_or_else(|e| e.into_inner()).remove(&rv);
            unsafe { objc::msg_send(rv, "removeFromSuperview", &[]) };
        }
    }

    let sup = view::superview(this);
    let clip_sz = if sup != 0 && is_kind(sup, "NSClipView") {
        view::bounds(sup).size
    } else {
        view::bounds(this).size
    };
    let table_w = view::bounds(this).size.width.max(clip_sz.width).max(120.0);
    if cols.len() == 1 {
        unsafe { tc_set_width(cols[0], 0, table_w) };
    }

    let mut new_row_views = Vec::new();
    let mut new_row_rects = Vec::new();
    let mut y = 2.0_f64;

    if is_outline {
        let flat = ov_collect_flat(this, ds, del, &expanded);
        with_table(this, |t| {
            t.num_rows_cached = flat.len();
            t.flat_outline = flat.clone();
        });
        let has_height_del = del != 0 && responds(del, "outlineView:heightOfRowByItem:");
        let has_row_del = del != 0 && responds(del, "outlineView:rowViewForItem:");
        let has_view_del = del != 0 && responds(del, "outlineView:viewForTableColumn:item:");
        let has_val_ds = ds != 0 && responds(ds, "outlineView:objectValueForTableColumn:byItem:");
        let has_did_add = del != 0 && responds(del, "outlineView:didAddRowView:forRow:");

        for (row_idx, row_info) in flat.iter().enumerate() {
            let rh = if has_height_del {
                let f: extern "C" fn(u64, u64, u64, u64) -> f64 =
                    unsafe { std::mem::transmute(objc::resolve("_objc_msgSend").unwrap()) };
                f(del, objc::selector("outlineView:heightOfRowByItem:"), this, row_info.item).max(16.0)
            } else if row_info.group {
                base_rh.max(22.0)
            } else {
                base_rh.max(24.0)
            };

            let mut rv = if has_row_del {
                unsafe { objc::msg_send(del, "outlineView:rowViewForItem:", &[this, row_info.item]) }
            } else {
                0
            };
            if rv == 0 {
                let o = unsafe { objc::msg_send(class("NSTableRowView"), "alloc", &[]) };
                rv = unsafe { send_r(o, "initWithFrame:", rect(0.0, y, table_w, rh)) };
                objc::push_autorelease(rv);
            } else {
                unsafe { send_r(rv, "setFrame:", rect(0.0, y, table_w, rh)) };
            }

            let is_sel = sel_rows.contains(&row_idx);
            let is_open = outline_contains(&expanded, row_info.item) || (row_info.group && row_info.expandable && row_info.level == 0);
            let indent = if row_info.group {
                10.0
            } else {
                12.0 + (row_info.level as f64) * indent_lvl + if row_info.expandable { 12.0 } else { 4.0 }
            };
            with_row_view(rv, |rs| {
                rs.selected = is_sel;
                rs.group_style = row_info.group;
                rs.hl_style = sel_hl;
                rs.outline_expandable = row_info.expandable && !row_info.group;
                rs.outline_expanded = is_open;
                rs.outline_indent = indent;
                rs.col_views.clear();
            });

            let eff_cols: Vec<u64> = if row_info.group {
                vec![0]
            } else if cols.is_empty() {
                vec![0]
            } else {
                cols.clone()
            };

            let mut cx = 0.0;
            for (ci, &col) in eff_cols.iter().enumerate() {
                let col_w = if eff_cols.len() == 1 || col == 0 {
                    table_w
                } else {
                    unsafe { tc_width(col, 0) }.max(24.0)
                };
                let mut cell_v = 0u64;
                if has_view_del {
                    cell_v = unsafe { objc::msg_send(del, "outlineView:viewForTableColumn:item:", &[this, col, row_info.item]) };
                    if cell_v == 0 && row_info.group && !cols.is_empty() {
                        cell_v = unsafe { objc::msg_send(del, "outlineView:viewForTableColumn:item:", &[this, cols[0], row_info.item]) };
                    }
                }
                if cell_v == 0 && has_val_ds {
                    let qcol = if col == 0 && !cols.is_empty() { cols[0] } else { col };
                    let val = unsafe { objc::msg_send(ds, "outlineView:objectValueForTableColumn:byItem:", &[this, qcol, row_info.item]) };
                    cell_v = make_plain_cell_label(val, (col_w - indent - 8.0).max(20.0), rh, row_info.group);
                }
                if cell_v != 0 {
                    let x_off = if ci == 0 { cx + indent } else { cx + 4.0 };
                    let cw = (col_w - (x_off - cx) - 8.0).max(16.0);
                    unsafe { send_r(cell_v, "setFrame:", rect(x_off, 0.0, cw, rh)) };
                    unsafe { objc::msg_send(rv, "addSubview:", &[cell_v]) };
                    view::layout_tree(cell_v);
                    with_row_view(rv, |rs| rs.col_views.push(cell_v));
                }
                cx += col_w + sp.width;
            }

            unsafe { objc::msg_send(this, "addSubview:", &[rv]) };
            if has_did_add {
                unsafe { objc::msg_send(del, "outlineView:didAddRowView:forRow:", &[this, rv, row_idx as u64]) };
            }
            new_row_rects.push(rect(0.0, y, table_w, rh));
            new_row_views.push(rv);
            y += rh + sp.height;
        }
    } else {
        let n_rows = if ds != 0 && responds(ds, "numberOfRowsInTableView:") {
            (unsafe { objc::msg_send(ds, "numberOfRowsInTableView:", &[this]) as i64 }).clamp(0, 2048) as usize
        } else {
            0
        };
        with_table(this, |t| t.num_rows_cached = n_rows);

        let has_height_del = del != 0 && responds(del, "tableView:heightOfRow:");
        let has_group_del = del != 0 && responds(del, "tableView:isGroupRow:");
        let has_row_del = del != 0 && responds(del, "tableView:rowViewForRow:");
        let has_view_del = del != 0 && responds(del, "tableView:viewForTableColumn:row:");
        let has_val_ds = ds != 0 && responds(ds, "tableView:objectValueForTableColumn:row:");
        let has_did_add = del != 0 && responds(del, "tableView:didAddRowView:forRow:");

        for row_idx in 0..n_rows {
            let is_group = has_group_del && (unsafe { objc::msg_send(del, "tableView:isGroupRow:", &[this, row_idx as u64]) } & 0xff) != 0;
            let rh = if has_height_del {
                let f: extern "C" fn(u64, u64, u64, i64) -> f64 =
                    unsafe { std::mem::transmute(objc::resolve("_objc_msgSend").unwrap()) };
                f(del, objc::selector("tableView:heightOfRow:"), this, row_idx as i64).max(16.0)
            } else {
                base_rh
            };
            let mut rv = if has_row_del {
                unsafe { objc::msg_send(del, "tableView:rowViewForRow:", &[this, row_idx as u64]) }
            } else {
                0
            };
            if rv == 0 {
                let o = unsafe { objc::msg_send(class("NSTableRowView"), "alloc", &[]) };
                rv = unsafe { send_r(o, "initWithFrame:", rect(0.0, y, table_w, rh)) };
                objc::push_autorelease(rv);
            } else {
                unsafe { send_r(rv, "setFrame:", rect(0.0, y, table_w, rh)) };
            }
            let is_sel = sel_rows.contains(&row_idx);
            with_row_view(rv, |rs| {
                rs.selected = is_sel;
                rs.group_style = is_group;
                rs.hl_style = sel_hl;
                rs.col_views.clear();
            });

            let eff_cols: Vec<u64> = if is_group || cols.is_empty() { vec![0] } else { cols.clone() };
            let mut cx = 0.0;
            for &col in &eff_cols {
                let col_w = if eff_cols.len() == 1 || col == 0 {
                    table_w
                } else {
                    unsafe { tc_width(col, 0) }.max(24.0)
                };
                let mut cell_v = 0u64;
                if has_view_del {
                    cell_v = unsafe { objc::msg_send(del, "tableView:viewForTableColumn:row:", &[this, col, row_idx as u64]) };
                }
                if cell_v == 0 && has_val_ds {
                    let qcol = if col == 0 && !cols.is_empty() { cols[0] } else { col };
                    let val = unsafe { objc::msg_send(ds, "tableView:objectValueForTableColumn:row:", &[this, qcol, row_idx as u64]) };
                    cell_v = make_plain_cell_label(val, (col_w - 16.0).max(20.0), rh, is_group);
                }
                if cell_v != 0 {
                    unsafe { send_r(cell_v, "setFrame:", rect(cx + 8.0, 0.0, (col_w - 16.0).max(16.0), rh)) };
                    unsafe { objc::msg_send(rv, "addSubview:", &[cell_v]) };
                    view::layout_tree(cell_v);
                    with_row_view(rv, |rs| rs.col_views.push(cell_v));
                }
                cx += col_w + sp.width;
            }

            unsafe { objc::msg_send(this, "addSubview:", &[rv]) };
            if has_did_add {
                unsafe { objc::msg_send(del, "tableView:didAddRowView:forRow:", &[this, rv, row_idx as u64]) };
            }
            new_row_rects.push(rect(0.0, y, table_w, rh));
            new_row_views.push(rv);
            y += rh + sp.height;
        }
    }

    with_table(this, |t| {
        t.row_views = new_row_views;
        t.row_rects = new_row_rects;
        t.reloading = false;
    });

    let cur_f = view::frame(this);
    let target_h = y.max(clip_sz.height).max(cur_f.size.height.min(clip_sz.height.max(1.0)));
    let target_w = table_w;
    if (cur_f.size.width - target_w).abs() > 0.05 || (cur_f.size.height - target_h).abs() > 0.05 {
        unsafe { send_s(this, "setFrameSize:", size(target_w, target_h)) };
    }
    view::set_needs_display(this, None);
}

fn relayout_existing_table_widths(this: u64) {
    let b = view::bounds(this);
    if b.size.width <= 0.0 {
        return;
    }
    let (cols, rvs) = with_table(this, |t| (t.columns.clone(), t.row_views.clone()));
    if cols.len() == 1 {
        unsafe { tc_set_width(cols[0], 0, b.size.width) };
    }
    for rv in rvs {
        if rv == 0 { continue; }
        let mut rf = view::frame(rv);
        if (rf.size.width - b.size.width).abs() > 0.5 {
            let dw = b.size.width - rf.size.width;
            rf.size.width = b.size.width;
            unsafe { send_r(rv, "setFrame:", rf) };
            let cvs = with_row_view(rv, |r| r.col_views.clone());
            if cvs.len() == 1 && cvs[0] != 0 {
                let mut cf = view::frame(cvs[0]);
                cf.size.width = (cf.size.width + dw).max(16.0);
                unsafe { send_r(cvs[0], "setFrame:", cf) };
                view::layout_tree(cvs[0]);
            }
        }
    }
}

unsafe extern "C" fn tv_delegate(this: u64, _: u64) -> u64 { with_table(this, |t| t.delegate) }
unsafe extern "C" fn tv_set_delegate(this: u64, _: u64, d: u64) {
    with_table(this, |t| {
        if t.delegate != d {
            t.delegate = d;
            t.needs_reload = true;
        }
    });
    unsafe { objc::msg_send(this, "setNeedsLayout:", &[1]) };
}
unsafe extern "C" fn tv_datasource(this: u64, _: u64) -> u64 { with_table(this, |t| t.datasource) }
unsafe extern "C" fn tv_set_datasource(this: u64, _: u64, d: u64) {
    with_table(this, |t| {
        if t.datasource != d {
            t.datasource = d;
            t.needs_reload = true;
        }
    });
    unsafe { objc::msg_send(this, "setNeedsLayout:", &[1]) };
}

unsafe extern "C" fn tv_reload_data(this: u64, _: u64) {
    materialize_table_or_outline(this, is_kind(this, "NSOutlineView"));
}
unsafe extern "C" fn tv_reload_for(this: u64, _: u64, _rows: u64, _cols: u64) {
    materialize_table_or_outline(this, is_kind(this, "NSOutlineView"));
}
unsafe extern "C" fn tv_layout(this: u64, _: u64) {
    if let Some(v) = view::vs(this) {
        v.needs_layout = false;
    }
    if with_table(this, |t| t.needs_reload) {
        materialize_table_or_outline(this, is_kind(this, "NSOutlineView"));
    } else {
        relayout_existing_table_widths(this);
    }
}
unsafe extern "C" fn tv_will_draw(this: u64, _: u64) {
    if with_table(this, |t| t.needs_reload) {
        materialize_table_or_outline(this, is_kind(this, "NSOutlineView"));
    }
}

unsafe extern "C" fn tv_num_rows(this: u64, _: u64) -> i64 {
    if with_table(this, |t| t.needs_reload && !t.reloading && t.datasource != 0) {
        materialize_table_or_outline(this, is_kind(this, "NSOutlineView"));
    }
    with_table(this, |t| t.num_rows_cached as i64)
}
unsafe extern "C" fn tv_num_cols(this: u64, _: u64) -> i64 {
    with_table(this, |t| t.columns.len() as i64)
}
unsafe extern "C" fn tv_selected_row(this: u64, _: u64) -> i64 {
    with_table(this, |t| t.selected_rows.first().map(|&r| r as i64).unwrap_or(-1))
}
unsafe extern "C" fn tv_num_selected(this: u64, _: u64) -> i64 {
    with_table(this, |t| t.selected_rows.len() as i64)
}
unsafe extern "C" fn tv_is_row_selected(this: u64, _: u64, row: i64) -> u64 {
    yes(row >= 0 && with_table(this, |t| t.selected_rows.contains(&(row as usize))))
}
unsafe extern "C" fn tv_selected_indexes(this: u64, _: u64) -> u64 {
    let rows = with_table(this, |t| t.selected_rows.clone());
    let mcls = class("NSMutableIndexSet");
    if mcls != 0 {
        let set = unsafe { objc::msg_send(mcls, "indexSet", &[]) };
        for r in rows {
            unsafe { objc::msg_send(set, "addIndex:", &[r as u64]) };
        }
        return set;
    }
    let c = class("NSIndexSet");
    if c != 0 {
        if let Some(&first) = rows.first() {
            unsafe { objc::msg_send(c, "indexSetWithIndex:", &[first as u64]) }
        } else {
            unsafe { objc::msg_send(c, "indexSet", &[]) }
        }
    } else {
        0
    }
}
unsafe extern "C" fn tv_columns(this: u64, _: u64) -> u64 {
    array_of(&with_table(this, |t| t.columns.clone()))
}
unsafe extern "C" fn tv_col_with_id(this: u64, _: u64, id: u64) -> u64 {
    let want = text(id);
    let cols = with_table(this, |t| t.columns.clone());
    for col in cols {
        if text(unsafe { tc_ident(col, 0) }) == want {
            return col;
        }
    }
    0
}
unsafe extern "C" fn tv_col_idx_with_id(this: u64, _: u64, id: u64) -> i64 {
    let want = text(id);
    let cols = with_table(this, |t| t.columns.clone());
    for (i, col) in cols.into_iter().enumerate() {
        if text(unsafe { tc_ident(col, 0) }) == want {
            return i as i64;
        }
    }
    -1
}
unsafe extern "C" fn tv_add_col(this: u64, _: u64, col: u64) {
    if col == 0 { return; }
    unsafe { tc_set_table_view(col, 0, this) };
    with_table(this, |t| {
        if !t.columns.contains(&col) {
            retain_obj(col);
            t.columns.push(col);
            if t.outline_col == 0 {
                t.outline_col = col;
            }
            t.needs_reload = true;
        }
    });
}
unsafe extern "C" fn tv_rm_col(this: u64, _: u64, col: u64) {
    let had = with_table(this, |t| {
        let h = t.columns.contains(&col);
        t.columns.retain(|&x| x != col);
        if t.outline_col == col {
            t.outline_col = t.columns.first().copied().unwrap_or(0);
        }
        t.needs_reload = true;
        h
    });
    if had { release_obj(col); }
}
unsafe extern "C" fn tv_header_view(this: u64, _: u64) -> u64 { with_table(this, |t| t.header_view) }
unsafe extern "C" fn tv_set_header_view(this: u64, _: u64, hv: u64) {
    retain_obj(hv);
    let old = with_table(this, |t| std::mem::replace(&mut t.header_view, hv));
    if old != 0 && old != hv { release_obj(old); }
    if hv != 0 { unsafe { thv_set_table(hv, 0, this) }; }
}
unsafe extern "C" fn tv_bg_color(this: u64, _: u64) -> u64 {
    let c = with_table(this, |t| t.bg_color);
    if c != 0 { c } else { unsafe { objc::msg_send(class("NSColor"), "controlBackgroundColor", &[]) } }
}
unsafe extern "C" fn tv_set_bg_color(this: u64, _: u64, c: u64) {
    retain_obj(c);
    let old = with_table(this, |t| std::mem::replace(&mut t.bg_color, c));
    if old != 0 && old != c { release_obj(old); }
    mark_ctrl_dirty(this);
}
unsafe extern "C" fn tv_alt_bg(this: u64, _: u64) -> u64 { yes(with_table(this, |t| t.alt_bg)) }
unsafe extern "C" fn tv_set_alt_bg(this: u64, _: u64, b: u8) { with_table(this, |t| t.alt_bg = b != 0); mark_ctrl_dirty(this); }
unsafe extern "C" fn tv_auto_rh(this: u64, _: u64) -> u64 { yes(with_table(this, |t| t.auto_row_heights)) }
unsafe extern "C" fn tv_set_auto_rh(this: u64, _: u64, b: u8) { with_table(this, |t| t.auto_row_heights = b != 0); }
unsafe extern "C" fn tv_row_h(this: u64, _: u64) -> f64 { with_table(this, |t| t.row_height) }
unsafe extern "C" fn tv_row_h_default(_: u64, _: u64) -> f64 { 24.0 }
unsafe extern "C" fn tv_set_row_h(this: u64, _: u64, h: f64) {
    with_table(this, |t| { t.row_height = h.max(12.0); t.needs_reload = true; });
    unsafe { objc::msg_send(this, "setNeedsLayout:", &[1]) };
}
unsafe extern "C" fn tv_spacing(this: u64, _: u64) -> NSSize { with_table(this, |t| t.spacing) }
unsafe extern "C" fn tv_set_spacing(this: u64, _: u64, s: NSSize) { with_table(this, |t| t.spacing = s); }
unsafe extern "C" fn tv_sel_hl_style(this: u64, _: u64) -> i64 { with_table(this, |t| t.sel_hl_style) }
unsafe extern "C" fn tv_set_sel_hl_style(this: u64, _: u64, s: i64) { with_table(this, |t| t.sel_hl_style = s); mark_ctrl_dirty(this); }
unsafe extern "C" fn tv_style(this: u64, _: u64) -> i64 { with_table(this, |t| t.style) }
unsafe extern "C" fn tv_set_style(this: u64, _: u64, s: i64) { with_table(this, |t| t.style = s); }
unsafe extern "C" fn tv_allows_empty(this: u64, _: u64) -> u64 { yes(with_table(this, |t| t.allows_empty_sel)) }
unsafe extern "C" fn tv_set_allows_empty(this: u64, _: u64, b: u8) { with_table(this, |t| t.allows_empty_sel = b != 0); }
unsafe extern "C" fn tv_allows_multi(this: u64, _: u64) -> u64 { yes(with_table(this, |t| t.allows_multi_sel)) }
unsafe extern "C" fn tv_set_allows_multi(this: u64, _: u64, b: u8) { with_table(this, |t| t.allows_multi_sel = b != 0); }
unsafe extern "C" fn tv_size_last_col(this: u64, _: u64) { relayout_existing_table_widths(this); }
unsafe extern "C" fn tv_set_double_action(this: u64, _: u64, a: u64) { with_table(this, |t| t.double_action = a); }
unsafe extern "C" fn tv_double_action(this: u64, _: u64) -> u64 { with_table(this, |t| t.double_action) }

unsafe extern "C" fn tv_rect_of_row(this: u64, _: u64, row: i64) -> NSRect {
    if row < 0 { return zero_rect(); }
    with_table(this, |t| t.row_rects.get(row as usize).copied().unwrap_or_else(zero_rect))
}
unsafe extern "C" fn tv_rect_of_col(this: u64, _: u64, col: i64) -> NSRect {
    let b = view::bounds(this);
    let cols = with_table(this, |t| t.columns.clone());
    if col < 0 || (col as usize) >= cols.len() {
        return zero_rect();
    }
    let mut x = 0.0;
    for (i, c) in cols.into_iter().enumerate() {
        let w = unsafe { tc_width(c, 0) };
        if i == col as usize {
            return rect(x, 0.0, w, b.size.height);
        }
        x += w;
    }
    zero_rect()
}
unsafe extern "C" fn tv_frame_cell(this: u64, _: u64, col: i64, row: i64) -> NSRect {
    let rr = unsafe { tv_rect_of_row(this, 0, row) };
    let cr = unsafe { tv_rect_of_col(this, 0, col) };
    if rr.size.height <= 0.0 {
        return zero_rect();
    }
    if cr.size.width <= 0.0 {
        return rr;
    }
    rect(cr.origin.x, rr.origin.y, cr.size.width, rr.size.height)
}
unsafe extern "C" fn tv_row_at_pt(this: u64, _: u64, pt: NSPoint) -> i64 {
    with_table(this, |t| {
        for (i, r) in t.row_rects.iter().enumerate() {
            if pt.y >= r.origin.y && pt.y < r.origin.y + r.size.height {
                return i as i64;
            }
        }
        -1
    })
}
unsafe extern "C" fn tv_col_at_pt(this: u64, _: u64, pt: NSPoint) -> i64 {
    let cols = with_table(this, |t| t.columns.clone());
    if cols.len() <= 1 {
        return if pt.x >= 0.0 { 0 } else { -1 };
    }
    let mut x = 0.0;
    for (i, c) in cols.into_iter().enumerate() {
        let w = unsafe { tc_width(c, 0) };
        if pt.x >= x && pt.x < x + w {
            return i as i64;
        }
        x += w;
    }
    -1
}
unsafe extern "C" fn tv_rows_in_rect(this: u64, _: u64, r: NSRect) -> NSRange {
    with_table(this, |t| {
        let mut first = None;
        let mut last = 0usize;
        for (i, rr) in t.row_rects.iter().enumerate() {
            if rr.origin.y + rr.size.height > r.origin.y && rr.origin.y < r.origin.y + r.size.height {
                if first.is_none() { first = Some(i); }
                last = i + 1;
            }
        }
        match first {
            Some(f) => NSRange { location: f as u64, length: (last - f) as u64 },
            None => NSRange { location: 0, length: 0 },
        }
    })
}
unsafe extern "C" fn tv_row_view_at(this: u64, _: u64, row: i64, make: u8) -> u64 {
    if make != 0 && with_table(this, |t| t.needs_reload) {
        materialize_table_or_outline(this, is_kind(this, "NSOutlineView"));
    }
    if row < 0 { return 0; }
    with_table(this, |t| t.row_views.get(row as usize).copied().unwrap_or(0))
}
unsafe extern "C" fn tv_view_at_col_row(this: u64, _: u64, col: i64, row: i64, make: u8) -> u64 {
    let rv = unsafe { tv_row_view_at(this, 0, row, make) };
    if rv == 0 || col < 0 { return 0; }
    unsafe { trv_view_at_col(rv, 0, col) }
}
unsafe extern "C" fn tv_row_for_view(this: u64, _: u64, target: u64) -> i64 {
    if target == 0 { return -1; }
    let rvs = with_table(this, |t| t.row_views.clone());
    let mut cur = target;
    for _ in 0..16 {
        if cur == 0 || cur == this {
            break;
        }
        if let Some(pos) = rvs.iter().position(|&rv| rv == cur) {
            return pos as i64;
        }
        cur = view::superview(cur);
    }
    -1
}

fn sync_table_row_selection_visuals(this: u64) {
    let (rvs, sel) = with_table(this, |t| (t.row_views.clone(), t.selected_rows.clone()));
    for (i, rv) in rvs.into_iter().enumerate() {
        if rv != 0 {
            let on = sel.contains(&i);
            unsafe { trv_set_selected(rv, 0, u8::from(on)) };
        }
    }
    mark_ctrl_dirty(this);
}

fn notify_table_selection_changed(this: u64) {
    let del = with_table(this, |t| t.delegate);
    if is_kind(this, "NSOutlineView") {
        notify(del, "outlineViewSelectionDidChange:", "NSOutlineViewSelectionDidChangeNotification", this);
    } else {
        notify(del, "tableViewSelectionDidChange:", "NSTableViewSelectionDidChangeNotification", this);
    }
}

unsafe extern "C" fn tv_deselect_all(this: u64, _: u64, _: u64) {
    with_table(this, |t| t.selected_rows.clear());
    sync_table_row_selection_visuals(this);
    notify_table_selection_changed(this);
}
unsafe extern "C" fn tv_deselect_row(this: u64, _: u64, row: i64) {
    if row < 0 { return; }
    with_table(this, |t| t.selected_rows.retain(|&r| r != row as usize));
    sync_table_row_selection_visuals(this);
    notify_table_selection_changed(this);
}
unsafe extern "C" fn tv_select_rows(this: u64, _: u64, index_set: u64, extend: u8) {
    let mut picked = Vec::new();
    if index_set != 0 {
        let mut idx = unsafe { objc::msg_send(index_set, "firstIndex", &[]) };
        let not_found = i64::MAX as u64;
        for _ in 0..2048 {
            if idx == not_found || idx >= 1_000_000 {
                break;
            }
            picked.push(idx as usize);
            idx = unsafe { objc::msg_send(index_set, "indexGreaterThanIndex:", &[idx]) };
        }
    }
    with_table(this, |t| {
        if extend == 0 {
            t.selected_rows.clear();
        }
        for r in picked {
            if !t.selected_rows.contains(&r) {
                t.selected_rows.push(r);
            }
        }
        t.selected_rows.sort_unstable();
    });
    sync_table_row_selection_visuals(this);
    notify_table_selection_changed(this);
}

unsafe extern "C" fn tv_register_nib(this: u64, _: u64, nib: u64, ident: u64) {
    let k = text(ident);
    if k.is_empty() { return; }
    if nib != 0 { retain_obj(nib); }
    let old = with_table(this, |t| {
        if nib == 0 {
            t.registered_nibs.remove(&k)
        } else {
            t.registered_nibs.insert(k, nib)
        }
    });
    if let Some(o) = old {
        if o != nib { release_obj(o); }
    }
}
unsafe extern "C" fn tv_registered_nibs(this: u64, _: u64) -> u64 {
    let pairs = with_table(this, |t| t.registered_nibs.clone());
    let d = cf::bridge::dict_new(false);
    for (k, v) in pairs {
        cf::bridge::dict_set(d, cf::bridge::str_new(&k, false), v as cf::bridge::Obj);
    }
    objc::push_autorelease(d as u64)
}
unsafe extern "C" fn tv_make_view(this: u64, _: u64, ident: u64, owner: u64) -> u64 {
    let id_str = text(ident);
    if id_str.is_empty() {
        return 0;
    }
    let (nib, ext) = with_table(this, |t| {
        (
            t.registered_nibs.get(&id_str).copied().unwrap_or(0),
            t.prototype_ext_objs.get(&id_str).copied().unwrap_or(0),
        )
    });
    if nib != 0 {
        let data = super::nib::nib_data(nib);
        if !data.is_empty() {
            let mut top_arr = 0u64;
            if super::nib::instantiate_with_ext(&data, owner, ext, (&mut top_arr as *mut u64) as u64) && top_arr != 0 {
                let n = unsafe { objc::msg_send(top_arr, "count", &[]) };
                let mut first_view = 0u64;
                for i in 0..n {
                    let obj = unsafe { objc::msg_send(top_arr, "objectAtIndex:", &[i]) };
                    if obj != 0 && is_kind(obj, "NSView") {
                        if first_view == 0 {
                            first_view = obj;
                        }
                        if text(unsafe { objc::msg_send(obj, "identifier", &[]) }) == id_str {
                            first_view = obj;
                            break;
                        }
                    }
                }
                if first_view != 0 {
                    unsafe { objc::msg_send(first_view, "setIdentifier:", &[ident]) };
                    retain_obj(first_view);
                    return objc::push_autorelease(first_view);
                }
            }
        }
    }
    0
}

unsafe extern "C" fn tv_mouse_down(this: u64, _: u64, ev: u64) {
    let Some(e) = event::get(ev) else { return };
    let local = view::convert_point(point(e.x, e.y), 0, this);
    let row = unsafe { tv_row_at_pt(this, 0, local) };
    if row >= 0 {
        with_table(this, |t| t.selected_rows = vec![row as usize]);
        sync_table_row_selection_visuals(this);
        notify_table_selection_changed(this);
        if e.click >= 2 {
            let da = with_table(this, |t| t.double_action);
            if da != 0 {
                let target = unsafe { c_target(this, 0) };
                unsafe { ctl_send_action(this, 0, da, target) };
                return;
            }
        }
        unsafe { ctl_perform_click(this, 0, this) };
    }
}

unsafe extern "C" fn tv_draw_rect(this: u64, _: u64, _dirty: NSRect) {
    let (bg, alt, rects) = with_table(this, |t| (t.bg_color, t.alt_bg, t.row_rects.clone()));
    let b = view::bounds(this);
    if bg != 0 {
        let rgba = graphics::rgba_of(bg);
        if rgba[3] > 0.001 {
            unsafe { objc::msg_send(bg, "setFill", &[]) };
            graphics::fill_rect(b);
        }
    }
    if alt {
        let alt_col = unsafe { objc::msg_send(class("NSColor"), "alternatingContentBackgroundColors", &[]) };
        let c1 = if alt_col != 0 && unsafe { objc::msg_send(alt_col, "count", &[]) } > 1 {
            unsafe { objc::msg_send(alt_col, "objectAtIndex:", &[1]) }
        } else {
            0
        };
        if c1 != 0 {
            unsafe { objc::msg_send(c1, "setFill", &[]) };
            for (i, r) in rects.into_iter().enumerate() {
                if i % 2 == 1 {
                    graphics::fill_rect(r);
                }
            }
        }
    }
}

// --- NSOutlineView methods ---

unsafe extern "C" fn ov_outline_col(this: u64, _: u64) -> u64 {
    with_table(this, |t| if t.outline_col != 0 { t.outline_col } else { t.columns.first().copied().unwrap_or(0) })
}
unsafe extern "C" fn ov_set_outline_col(this: u64, _: u64, col: u64) {
    with_table(this, |t| t.outline_col = col);
}
unsafe extern "C" fn ov_indent(this: u64, _: u64) -> f64 { with_table(this, |t| t.indent_per_level) }
unsafe extern "C" fn ov_set_indent(this: u64, _: u64, ind: f64) {
    with_table(this, |t| { t.indent_per_level = ind.max(0.0); t.needs_reload = true; });
    unsafe { objc::msg_send(this, "setNeedsLayout:", &[1]) };
}
unsafe extern "C" fn ov_reload_data(this: u64, _: u64) {
    materialize_table_or_outline(this, true);
}
unsafe extern "C" fn ov_reload_item(this: u64, _: u64, _item: u64) {
    materialize_table_or_outline(this, true);
}
unsafe extern "C" fn ov_reload_item_children(this: u64, _: u64, _item: u64, _children: u8) {
    materialize_table_or_outline(this, true);
}

fn ov_expand_recursive(this: u64, ds: u64, item: u64, children: bool, expanded: &mut Vec<u64>, depth: usize) {
    if depth > 12 || ds == 0 {
        return;
    }
    if item != 0 {
        let can_exp = !responds(ds, "outlineView:isItemExpandable:")
            || (unsafe { objc::msg_send(ds, "outlineView:isItemExpandable:", &[this, item]) } & 0xff) != 0;
        if !can_exp {
            return;
        }
        if !outline_contains(expanded, item) {
            retain_obj(item);
            expanded.push(item);
        }
        if !children {
            return;
        }
    }
    if responds(ds, "outlineView:numberOfChildrenOfItem:") && responds(ds, "outlineView:child:ofItem:") {
        let n = unsafe { objc::msg_send(ds, "outlineView:numberOfChildrenOfItem:", &[this, item]) as i64 };
        for i in 0..n.clamp(0, 256) {
            let child = unsafe { objc::msg_send(ds, "outlineView:child:ofItem:", &[this, i as u64, item]) };
            if child != 0 {
                ov_expand_recursive(this, ds, child, children, expanded, depth + 1);
            }
        }
    }
}

unsafe extern "C" fn ov_expand(this: u64, _: u64, item: u64) {
    unsafe { ov_expand_children(this, 0, item, 0) };
}
unsafe extern "C" fn ov_expand_children(this: u64, _: u64, item: u64, children: u8) {
    let ds = with_table(this, |t| t.datasource);
    let mut exp = with_table(this, |t| t.expanded_items.clone());
    if item == 0 && children == 0 {
        return;
    }
    ov_expand_recursive(this, ds, item, children != 0, &mut exp, 0);
    with_table(this, |t| t.expanded_items = exp);
    materialize_table_or_outline(this, true);
}
unsafe extern "C" fn ov_collapse(this: u64, _: u64, item: u64) {
    unsafe { ov_collapse_children(this, 0, item, 0) };
}
unsafe extern "C" fn ov_collapse_children(this: u64, _: u64, item: u64, _children: u8) {
    if item == 0 {
        with_table(this, |t| t.expanded_items.clear());
    } else {
        with_table(this, |t| t.expanded_items.retain(|&x| !outline_item_eq(x, item)));
    }
    materialize_table_or_outline(this, true);
}
unsafe extern "C" fn ov_item_at_row(this: u64, _: u64, row: i64) -> u64 {
    if row < 0 { return 0; }
    if with_table(this, |t| t.needs_reload && !t.reloading && t.datasource != 0) {
        materialize_table_or_outline(this, true);
    }
    with_table(this, |t| t.flat_outline.get(row as usize).map(|r| r.item).unwrap_or(0))
}
unsafe extern "C" fn ov_row_for_item(this: u64, _: u64, item: u64) -> i64 {
    if item == 0 { return -1; }
    if with_table(this, |t| t.needs_reload && !t.reloading && t.datasource != 0) {
        materialize_table_or_outline(this, true);
    }
    with_table(this, |t| {
        t.flat_outline
            .iter()
            .position(|r| outline_item_eq(r.item, item))
            .map(|i| i as i64)
            .unwrap_or(-1)
    })
}
unsafe extern "C" fn ov_level_for_item(this: u64, _: u64, item: u64) -> i64 {
    if item == 0 { return -1; }
    with_table(this, |t| {
        t.flat_outline
            .iter()
            .find(|r| outline_item_eq(r.item, item))
            .map(|r| r.level as i64)
            .unwrap_or(-1)
    })
}
unsafe extern "C" fn ov_level_for_row(this: u64, _: u64, row: i64) -> i64 {
    if row < 0 { return -1; }
    with_table(this, |t| t.flat_outline.get(row as usize).map(|r| r.level as i64).unwrap_or(-1))
}
unsafe extern "C" fn ov_parent_for_item(this: u64, _: u64, item: u64) -> u64 {
    with_table(this, |t| {
        t.flat_outline
            .iter()
            .find(|r| outline_item_eq(r.item, item))
            .map(|r| r.parent)
            .unwrap_or(0)
    })
}
unsafe extern "C" fn ov_child_idx_for_item(this: u64, _: u64, item: u64) -> i64 {
    with_table(this, |t| {
        t.flat_outline
            .iter()
            .find(|r| outline_item_eq(r.item, item))
            .map(|r| r.child_idx as i64)
            .unwrap_or(-1)
    })
}
unsafe extern "C" fn ov_child_of_item(this: u64, _: u64, idx: i64, parent: u64) -> u64 {
    let ds = with_table(this, |t| t.datasource);
    if ds != 0 && idx >= 0 && responds(ds, "outlineView:child:ofItem:") {
        unsafe { objc::msg_send(ds, "outlineView:child:ofItem:", &[this, idx as u64, parent]) }
    } else {
        0
    }
}
unsafe extern "C" fn ov_num_children_of_item(this: u64, _: u64, parent: u64) -> i64 {
    let ds = with_table(this, |t| t.datasource);
    if ds != 0 && responds(ds, "outlineView:numberOfChildrenOfItem:") {
        unsafe { objc::msg_send(ds, "outlineView:numberOfChildrenOfItem:", &[this, parent]) as i64 }
    } else {
        0
    }
}
unsafe extern "C" fn ov_is_expandable(this: u64, _: u64, item: u64) -> u64 {
    let ds = with_table(this, |t| t.datasource);
    yes(ds != 0 && responds(ds, "outlineView:isItemExpandable:") && (unsafe { objc::msg_send(ds, "outlineView:isItemExpandable:", &[this, item]) } & 0xff) != 0)
}
unsafe extern "C" fn ov_is_expanded(this: u64, _: u64, item: u64) -> u64 {
    yes(item != 0 && with_table(this, |t| outline_contains(&t.expanded_items, item)))
}
unsafe extern "C" fn ov_frame_outline_cell(this: u64, _: u64, row: i64) -> NSRect {
    if row < 0 { return zero_rect(); }
    with_table(this, |t| {
        let Some(info) = t.flat_outline.get(row as usize) else { return zero_rect() };
        if !info.expandable || info.group {
            return zero_rect();
        }
        let rr = t.row_rects.get(row as usize).copied().unwrap_or_else(zero_rect);
        let x = 8.0 + (info.level as f64) * t.indent_per_level;
        rect(x, rr.origin.y, 16.0, rr.size.height)
    })
}
unsafe extern "C" fn ov_layout(this: u64, _: u64) {
    if let Some(v) = view::vs(this) {
        v.needs_layout = false;
    }
    if with_table(this, |t| t.needs_reload) {
        materialize_table_or_outline(this, true);
    } else {
        relayout_existing_table_widths(this);
    }
}
unsafe extern "C" fn ov_will_draw(this: u64, _: u64) {
    if with_table(this, |t| t.needs_reload) {
        materialize_table_or_outline(this, true);
    }
}
unsafe extern "C" fn ov_mouse_down(this: u64, _: u64, ev: u64) {
    let Some(e) = event::get(ev) else { return };
    let local = view::convert_point(point(e.x, e.y), 0, this);
    let row = unsafe { tv_row_at_pt(this, 0, local) };
    if row >= 0 {
        let disc = unsafe { ov_frame_outline_cell(this, 0, row) };
        if disc.size.width > 0.0 && local.x <= disc.origin.x + disc.size.width + 4.0 {
            let item = unsafe { ov_item_at_row(this, 0, row) };
            if item != 0 {
                if unsafe { ov_is_expanded(this, 0, item) } != 0 {
                    unsafe { ov_collapse(this, 0, item) };
                } else {
                    unsafe { ov_expand(this, 0, item) };
                }
                return;
            }
        }
        let is_group = with_table(this, |t| t.flat_outline.get(row as usize).map(|r| r.group).unwrap_or(false));
        let del = with_table(this, |t| t.delegate);
        let item = unsafe { ov_item_at_row(this, 0, row) };
        let selectable = if del != 0 && responds(del, "outlineView:shouldSelectItem:") {
            (unsafe { objc::msg_send(del, "outlineView:shouldSelectItem:", &[this, item]) } & 0xff) != 0
        } else {
            !is_group
        };
        if selectable {
            with_table(this, |t| t.selected_rows = vec![row as usize]);
            sync_table_row_selection_visuals(this);
            notify_table_selection_changed(this);
            unsafe { ctl_perform_click(this, 0, this) };
        }
    }
}

// ---------------------------------------------------------------------------
// NSCollectionViewLayoutAttributes, NSCollectionViewFlowLayout, NSCollectionViewItem, NSCollectionView

struct LayoutAttrState {
    frame: NSRect,
    alpha: f64,
    z_index: i64,
    hidden: bool,
    index_path: u64,
    category: i64,
    kind: u64,
}
impl Default for LayoutAttrState {
    fn default() -> Self {
        Self {
            frame: zero_rect(),
            alpha: 1.0,
            z_index: 0,
            hidden: false,
            index_path: 0,
            category: 0,
            kind: 0,
        }
    }
}
fn las(obj: u64) -> Option<&'static mut LayoutAttrState> {
    st_of::<LayoutAttrState>(obj, "NSCollectionViewLayoutAttributes")
}
unsafe extern "C" fn cvla_for_item(cls: u64, _: u64, path: u64) -> u64 {
    let o = unsafe { objc::msg_send(cls, "new", &[]) };
    retain_obj(path);
    if let Some(s) = las(o) {
        s.index_path = path;
        s.category = 0;
    }
    objc::push_autorelease(o)
}
unsafe extern "C" fn cvla_for_supp(cls: u64, _: u64, kind: u64, path: u64) -> u64 {
    let o = unsafe { objc::msg_send(cls, "new", &[]) };
    retain_obj(kind);
    retain_obj(path);
    if let Some(s) = las(o) {
        s.index_path = path;
        s.kind = kind;
        s.category = 1;
    }
    objc::push_autorelease(o)
}
unsafe extern "C" fn cvla_frame(this: u64, _: u64) -> NSRect { las(this).map(|s| s.frame).unwrap_or_else(zero_rect) }
unsafe extern "C" fn cvla_set_frame(this: u64, _: u64, r: NSRect) { if let Some(s) = las(this) { s.frame = r; } }
unsafe extern "C" fn cvla_size(this: u64, _: u64) -> NSSize { las(this).map(|s| s.frame.size).unwrap_or(size(0.0, 0.0)) }
unsafe extern "C" fn cvla_set_size(this: u64, _: u64, sz: NSSize) { if let Some(s) = las(this) { s.frame.size = sz; } }
unsafe extern "C" fn cvla_alpha(this: u64, _: u64) -> f64 { las(this).map(|s| s.alpha).unwrap_or(1.0) }
unsafe extern "C" fn cvla_set_alpha(this: u64, _: u64, a: f64) { if let Some(s) = las(this) { s.alpha = a; } }
unsafe extern "C" fn cvla_z(this: u64, _: u64) -> i64 { las(this).map(|s| s.z_index).unwrap_or(0) }
unsafe extern "C" fn cvla_set_z(this: u64, _: u64, z: i64) { if let Some(s) = las(this) { s.z_index = z; } }
unsafe extern "C" fn cvla_hidden(this: u64, _: u64) -> u64 { yes(las(this).map(|s| s.hidden).unwrap_or(false)) }
unsafe extern "C" fn cvla_set_hidden(this: u64, _: u64, h: u8) { if let Some(s) = las(this) { s.hidden = h != 0; } }
unsafe extern "C" fn cvla_index_path(this: u64, _: u64) -> u64 { las(this).map(|s| s.index_path).unwrap_or(0) }
unsafe extern "C" fn cvla_set_index_path(this: u64, _: u64, p: u64) {
    retain_obj(p);
    if let Some(s) = las(this) {
        let old = std::mem::replace(&mut s.index_path, p);
        release_obj(old);
    }
}
unsafe extern "C" fn cvla_cat(this: u64, _: u64) -> i64 { las(this).map(|s| s.category).unwrap_or(0) }
unsafe extern "C" fn cvla_kind(this: u64, _: u64) -> u64 { las(this).map(|s| s.kind).unwrap_or(0) }
unsafe extern "C" fn cvla_copy(this: u64, _: u64, _: u64) -> u64 {
    let o = unsafe { objc::msg_send(class("NSCollectionViewLayoutAttributes"), "new", &[]) };
    if let Some(src) = las(this).map(|s| (s.frame, s.alpha, s.z_index, s.hidden, s.index_path, s.category, s.kind)) {
        retain_obj(src.4);
        retain_obj(src.6);
        if let Some(dst) = las(o) {
            dst.frame = src.0;
            dst.alpha = src.1;
            dst.z_index = src.2;
            dst.hidden = src.3;
            dst.index_path = src.4;
            dst.category = src.5;
            dst.kind = src.6;
        }
    }
    o
}

#[derive(Clone, Copy)]
struct FlowLayoutCfg {
    owner: u64,
    dir: i64,
    line_sp: f64,
    item_sp: f64,
    item_sz: NSSize,
    item_sz_explicit: bool,
    est_sz: NSSize,
    hdr_sz: NSSize,
    ftr_sz: NSSize,
    insets: NSEdgeInsets,
    pin_hdr: bool,
    pin_ftr: bool,
}
impl Default for FlowLayoutCfg {
    fn default() -> Self {
        Self {
            owner: 0,
            dir: 0,
            line_sp: 10.0,
            item_sp: 10.0,
            item_sz: NSSize { width: 50.0, height: 50.0 },
            item_sz_explicit: false,
            est_sz: NSSize { width: 0.0, height: 0.0 },
            hdr_sz: NSSize { width: 0.0, height: 0.0 },
            ftr_sz: NSSize { width: 0.0, height: 0.0 },
            insets: NSEdgeInsets { top: 0.0, left: 0.0, bottom: 0.0, right: 0.0 },
            pin_hdr: false,
            pin_ftr: false,
        }
    }
}
static FLOW_LAYOUTS: LazyLock<Mutex<HashMap<u64, FlowLayoutCfg>>> = LazyLock::new(Default::default);
fn with_flow<R>(this: u64, f: impl FnOnce(&mut FlowLayoutCfg) -> R) -> R {
    let mut g = FLOW_LAYOUTS.lock().unwrap_or_else(|e| e.into_inner());
    f(g.entry(this).or_default())
}

unsafe extern "C" fn cvl_init_coder(this: u64, _: u64, _coder: u64) -> u64 {
    with_flow(this, |_| {});
    this
}
unsafe extern "C" fn cvfl_init_coder(this: u64, _: u64, coder: u64) -> u64 {
    let line_sp = super::nib::coder_f64(coder, "NSMinimumLineSpacing").unwrap_or(10.0);
    let item_sp = super::nib::coder_f64(coder, "NSMinimumInteritemSpacing").unwrap_or(10.0);
    let item_sz = super::nib::coder_size(coder, "NSItemSize");
    let hdr_sz = super::nib::coder_size(coder, "NSHeaderReferenceSize").unwrap_or(size(0.0, 0.0));
    let ftr_sz = super::nib::coder_size(coder, "NSFooterReferenceSize").unwrap_or(size(0.0, 0.0));
    let dir = super::nib::coder_int(coder, "NSScrollDirection").unwrap_or(0);
    let top = super::nib::coder_f64(coder, "NSSectionInsetTop").unwrap_or(0.0);
    let left = super::nib::coder_f64(coder, "NSSectionInsetLeft").unwrap_or(0.0);
    let bottom = super::nib::coder_f64(coder, "NSSectionInsetBottom").unwrap_or(0.0);
    let right = super::nib::coder_f64(coder, "NSSectionInsetRight").unwrap_or(0.0);
    with_flow(this, |c| {
        c.line_sp = line_sp;
        c.item_sp = item_sp;
        if let Some(sz) = item_sz {
            c.item_sz = sz;
            c.item_sz_explicit = true;
        }
        c.hdr_sz = hdr_sz;
        c.ftr_sz = ftr_sz;
        c.dir = dir;
        c.insets = NSEdgeInsets { top, left, bottom, right };
    });
    this
}
unsafe extern "C" fn cvl_owner(this: u64, _: u64) -> u64 { with_flow(this, |c| c.owner) }
unsafe extern "C" fn cvl_invalidate(this: u64, _: u64) {
    let owner = with_flow(this, |c| c.owner);
    if owner != 0 {
        unsafe { objc::msg_send(owner, "setNeedsLayout:", &[1]) };
    }
}
unsafe extern "C" fn cvl_invalidate1(this: u64, _: u64, _: u64) { unsafe { cvl_invalidate(this, 0) } }
unsafe extern "C" fn cvl_content_size(this: u64, _: u64) -> NSSize {
    let owner = with_flow(this, |c| c.owner);
    if owner != 0 {
        with_colv(owner, |s| if s.content_size.width > 0.0 || s.content_size.height > 0.0 { s.content_size } else { view::bounds(owner).size })
    } else {
        size(0.0, 0.0)
    }
}
unsafe extern "C" fn cvl_attrs_rect(this: u64, _: u64, r: NSRect) -> u64 {
    let owner = with_flow(this, |c| c.owner);
    if owner == 0 {
        return empty_array();
    }
    let items = with_colv(owner, |s| s.items.clone());
    let mut out = Vec::new();
    for entry in items {
        let inter = view::intersect(entry.frame, r);
        if inter.size.width > 0.0 && inter.size.height > 0.0 {
            let ip = make_index_path(entry.section, entry.item);
            let a = unsafe { cvla_for_item(class("NSCollectionViewLayoutAttributes"), 0, ip) };
            unsafe { cvla_set_frame(a, 0, entry.frame) };
            out.push(a);
        }
    }
    array_of(&out)
}
unsafe extern "C" fn cvl_attr_at(this: u64, _: u64, path: u64) -> u64 {
    let owner = with_flow(this, |c| c.owner);
    if owner == 0 || path == 0 {
        return 0;
    }
    unsafe { colv_attr_at(owner, 0, path) }
}
unsafe extern "C" fn cvl_should_inval(_: u64, _: u64, _: NSRect) -> u64 { 1 }
unsafe extern "C" fn cvfl_dir(this: u64, _: u64) -> i64 { with_flow(this, |c| c.dir) }
unsafe extern "C" fn cvfl_set_dir(this: u64, _: u64, d: i64) { with_flow(this, |c| c.dir = d); unsafe { cvl_invalidate(this, 0) }; }
unsafe extern "C" fn cvfl_line_sp(this: u64, _: u64) -> f64 { with_flow(this, |c| c.line_sp) }
unsafe extern "C" fn cvfl_set_line_sp(this: u64, _: u64, s: f64) { with_flow(this, |c| c.line_sp = s); unsafe { cvl_invalidate(this, 0) }; }
unsafe extern "C" fn cvfl_item_sp(this: u64, _: u64) -> f64 { with_flow(this, |c| c.item_sp) }
unsafe extern "C" fn cvfl_set_item_sp(this: u64, _: u64, s: f64) { with_flow(this, |c| c.item_sp = s); unsafe { cvl_invalidate(this, 0) }; }
unsafe extern "C" fn cvfl_item_sz(this: u64, _: u64) -> NSSize { with_flow(this, |c| c.item_sz) }
unsafe extern "C" fn cvfl_set_item_sz(this: u64, _: u64, s: NSSize) {
    with_flow(this, |c| { c.item_sz = s; c.item_sz_explicit = true; });
    unsafe { cvl_invalidate(this, 0) };
}
unsafe extern "C" fn cvfl_est_sz(this: u64, _: u64) -> NSSize { with_flow(this, |c| c.est_sz) }
unsafe extern "C" fn cvfl_set_est_sz(this: u64, _: u64, s: NSSize) { with_flow(this, |c| c.est_sz = s); unsafe { cvl_invalidate(this, 0) }; }
unsafe extern "C" fn cvfl_hdr_sz(this: u64, _: u64) -> NSSize { with_flow(this, |c| c.hdr_sz) }
unsafe extern "C" fn cvfl_set_hdr_sz(this: u64, _: u64, s: NSSize) { with_flow(this, |c| c.hdr_sz = s); unsafe { cvl_invalidate(this, 0) }; }
unsafe extern "C" fn cvfl_ftr_sz(this: u64, _: u64) -> NSSize { with_flow(this, |c| c.ftr_sz) }
unsafe extern "C" fn cvfl_set_ftr_sz(this: u64, _: u64, s: NSSize) { with_flow(this, |c| c.ftr_sz = s); unsafe { cvl_invalidate(this, 0) }; }
unsafe extern "C" fn cvfl_insets(this: u64, _: u64) -> NSEdgeInsets { with_flow(this, |c| c.insets) }
unsafe extern "C" fn cvfl_set_insets(this: u64, _: u64, ins: NSEdgeInsets) { with_flow(this, |c| c.insets = ins); unsafe { cvl_invalidate(this, 0) }; }
unsafe extern "C" fn cvfl_pin_hdr(this: u64, _: u64) -> u64 { yes(with_flow(this, |c| c.pin_hdr)) }
unsafe extern "C" fn cvfl_set_pin_hdr(this: u64, _: u64, b: u8) { with_flow(this, |c| c.pin_hdr = b != 0); }
unsafe extern "C" fn cvfl_pin_ftr(this: u64, _: u64) -> u64 { yes(with_flow(this, |c| c.pin_ftr)) }
unsafe extern "C" fn cvfl_set_pin_ftr(this: u64, _: u64, b: u8) { with_flow(this, |c| c.pin_ftr = b != 0); }

#[derive(Clone, Default)]
struct CviState {
    owner: u64,
    selected: bool,
    hl: i64,
}
static CVI_STATES: LazyLock<Mutex<HashMap<u64, CviState>>> = LazyLock::new(Default::default);
fn with_cvi<R>(this: u64, f: impl FnOnce(&mut CviState) -> R) -> R {
    let mut g = CVI_STATES.lock().unwrap_or_else(|e| e.into_inner());
    f(g.entry(this).or_default())
}
unsafe extern "C" fn cvi_owner(this: u64, _: u64) -> u64 { with_cvi(this, |s| s.owner) }
unsafe extern "C" fn cvi_selected(this: u64, _: u64) -> u64 { yes(with_cvi(this, |s| s.selected)) }
unsafe extern "C" fn cvi_set_selected(this: u64, _: u64, on: u8) {
    with_cvi(this, |s| s.selected = on != 0);
    let v = unsafe { objc::msg_send(this, "view", &[]) };
    if v != 0 { view::set_needs_display(v, None); }
}
unsafe extern "C" fn cvi_hl(this: u64, _: u64) -> i64 { with_cvi(this, |s| s.hl) }
unsafe extern "C" fn cvi_set_hl(this: u64, _: u64, h: i64) { with_cvi(this, |s| s.hl = h); }

#[derive(Clone)]
struct MaterializedItem {
    section: i64,
    item: i64,
    ctrl: u64,
    view: u64,
    natural_sz: NSSize,
    frame: NSRect,
}

struct CollectionState {
    delegate: u64,
    datasource: u64,
    layout: u64,
    bg_colors: Vec<u64>,
    content: u64,
    selectable: bool,
    allows_multi: bool,
    allows_empty: bool,
    reg_item_nibs: HashMap<String, u64>,
    reg_item_classes: HashMap<String, u64>,
    reg_supp_nibs: HashMap<(String, String), u64>,
    reg_supp_classes: HashMap<(String, String), u64>,
    section_counts: Vec<usize>,
    items: Vec<MaterializedItem>,
    supp_views: Vec<(String, i64, i64, u64)>,
    selected_paths: Vec<(i64, i64)>,
    content_size: NSSize,
    needs_reload: bool,
    reloading: bool,
}

impl Default for CollectionState {
    fn default() -> Self {
        Self {
            delegate: 0,
            datasource: 0,
            layout: 0,
            bg_colors: Vec::new(),
            content: 0,
            selectable: true,
            allows_multi: false,
            allows_empty: true,
            reg_item_nibs: HashMap::new(),
            reg_item_classes: HashMap::new(),
            reg_supp_nibs: HashMap::new(),
            reg_supp_classes: HashMap::new(),
            section_counts: Vec::new(),
            items: Vec::new(),
            supp_views: Vec::new(),
            selected_paths: Vec::new(),
            content_size: size(0.0, 0.0),
            needs_reload: true,
            reloading: false,
        }
    }
}

static COLVS: LazyLock<Mutex<HashMap<u64, CollectionState>>> = LazyLock::new(Default::default);
fn with_colv<R>(this: u64, f: impl FnOnce(&mut CollectionState) -> R) -> R {
    let mut g = COLVS.lock().unwrap_or_else(|e| e.into_inner());
    f(g.entry(this).or_default())
}

unsafe extern "C" fn colv_init_frame(this: u64, _: u64, r: NSRect) -> u64 {
    if let Some(v) = view::vs(this) {
        v.frame = r;
        v.bounds = rect(0.0, 0.0, r.size.width, r.size.height);
    }
    let fl = unsafe { objc::msg_send(class("NSCollectionViewFlowLayout"), "new", &[]) };
    with_flow(fl, |c| c.owner = this);
    with_colv(this, |s| s.layout = fl);
    this
}

unsafe extern "C" fn colv_init_coder(this: u64, sel: u64, coder: u64) -> u64 {
    let this = unsafe { super::view::init_coder_view(this, sel, coder) };
    let lay = {
        let l = super::nib::coder_object(coder, "NSCollectionViewLayout");
        if l != 0 { l } else { super::nib::coder_object(coder, "collectionViewLayout") }
    };
    let ds = super::nib::coder_object(coder, "NSDataSource");
    let del = super::nib::coder_object(coder, "NSDelegate");
    let bgs = super::nib::coder_object(coder, "NSBackgroundColors");
    let selectable = super::nib::coder_bool(coder, "NSSelectable").unwrap_or(true);
    let multi = super::nib::coder_bool(coder, "NSAllowsMultipleSelection").unwrap_or(false);
    with_colv(this, |s| {
        s.selectable = selectable;
        s.allows_multi = multi;
        if ds != 0 { s.datasource = ds; }
        if del != 0 { s.delegate = del; }
        if lay != 0 {
            retain_obj(lay);
            s.layout = lay;
        } else {
            let fl = unsafe { objc::msg_send(class("NSCollectionViewFlowLayout"), "new", &[]) };
            s.layout = fl;
        }
        s.needs_reload = true;
    });
    let l_ptr = with_colv(this, |s| s.layout);
    if l_ptr != 0 {
        with_flow(l_ptr, |c| c.owner = this);
    }
    if bgs != 0 {
        unsafe { colv_set_bg_colors(this, 0, bgs) };
    }
    this
}

fn layout_collection_items(this: u64) {
    let (layout_obj, del, ds) = with_colv(this, |s| (s.layout, s.delegate, s.datasource));
    let cfg = if layout_obj != 0 { with_flow(layout_obj, |c| *c) } else { FlowLayoutCfg::default() };

    let sup = view::superview(this);
    let clip_sz = if sup != 0 && is_kind(sup, "NSClipView") {
        view::bounds(sup).size
    } else {
        view::bounds(this).size
    };
    let bounds_w = view::bounds(this).size.width.max(clip_sz.width).max(64.0);

    let has_size_del = del != 0 && responds(del, "collectionView:layout:sizeForItemAtIndexPath:");
    let has_insets_del = del != 0 && responds(del, "collectionView:layout:insetForSectionAtIndex:");
    let has_line_del = del != 0 && responds(del, "collectionView:layout:minimumLineSpacingForSectionAtIndex:");
    let has_item_del = del != 0 && responds(del, "collectionView:layout:minimumInteritemSpacingForSectionAtIndex:");
    let has_hdr_del = del != 0 && responds(del, "collectionView:layout:referenceSizeForHeaderInSection:");
    let has_ftr_del = del != 0 && responds(del, "collectionView:layout:referenceSizeForFooterInSection:");
    let has_supp_ds = ds != 0 && responds(ds, "collectionView:viewForSupplementaryElementOfKind:atIndexPath:");

    let (sec_counts, mut items, old_supps) = with_colv(this, |s| {
        (s.section_counts.clone(), s.items.clone(), std::mem::take(&mut s.supp_views))
    });
    for (_, _, _, sv) in old_supps {
        if sv != 0 {
            unsafe { objc::msg_send(sv, "removeFromSuperview", &[]) };
        }
    }
    let mut new_supps = Vec::new();
    let mut y = 0.0_f64;
    let mut item_cursor = 0usize;

    for (sec_idx, &count) in sec_counts.iter().enumerate() {
        let sec = sec_idx as i64;
        let insets = if has_insets_del {
            let f: extern "C" fn(u64, u64, u64, u64, i64) -> NSEdgeInsets =
                unsafe { std::mem::transmute(objc::resolve("_objc_msgSend_stret").unwrap()) };
            f(del, objc::selector("collectionView:layout:insetForSectionAtIndex:"), this, layout_obj, sec)
        } else {
            cfg.insets
        };
        let line_sp = if has_line_del {
            let f: extern "C" fn(u64, u64, u64, u64, i64) -> f64 =
                unsafe { std::mem::transmute(objc::resolve("_objc_msgSend").unwrap()) };
            f(del, objc::selector("collectionView:layout:minimumLineSpacingForSectionAtIndex:"), this, layout_obj, sec)
        } else {
            cfg.line_sp
        };
        let item_sp = if has_item_del {
            let f: extern "C" fn(u64, u64, u64, u64, i64) -> f64 =
                unsafe { std::mem::transmute(objc::resolve("_objc_msgSend").unwrap()) };
            f(del, objc::selector("collectionView:layout:minimumInteritemSpacingForSectionAtIndex:"), this, layout_obj, sec)
        } else {
            cfg.item_sp
        };
        let hdr_sz = if has_hdr_del {
            let f: extern "C" fn(u64, u64, u64, u64, i64) -> NSSize =
                unsafe { std::mem::transmute(objc::resolve("_objc_msgSend").unwrap()) };
            f(del, objc::selector("collectionView:layout:referenceSizeForHeaderInSection:"), this, layout_obj, sec)
        } else {
            cfg.hdr_sz
        };
        if hdr_sz.height > 0.0 {
            if has_supp_ds {
                let kind = ns("NSCollectionElementKindSectionHeader");
                let ip = make_index_path(sec, 0);
                let sv = unsafe { objc::msg_send(ds, "collectionView:viewForSupplementaryElementOfKind:atIndexPath:", &[this, kind, ip]) };
                if sv != 0 {
                    unsafe { send_r(sv, "setFrame:", rect(0.0, y, bounds_w, hdr_sz.height)) };
                    unsafe { objc::msg_send(this, "addSubview:", &[sv]) };
                    view::layout_tree(sv);
                    new_supps.push(("NSCollectionElementKindSectionHeader".to_string(), sec, 0, sv));
                }
            }
            y += hdr_sz.height;
        }

        y += insets.top;
        let mut x = insets.left;
        let max_x = (bounds_w - insets.right).max(insets.left + 1.0);
        let mut row_h = 0.0_f64;

        for _ in 0..count {
            let Some(entry) = items.get_mut(item_cursor) else { break };
            item_cursor += 1;
            let sz = if has_size_del {
                let ip = make_index_path(entry.section, entry.item);
                let f: extern "C" fn(u64, u64, u64, u64, u64) -> NSSize =
                    unsafe { std::mem::transmute(objc::resolve("_objc_msgSend").unwrap()) };
                f(del, objc::selector("collectionView:layout:sizeForItemAtIndexPath:"), this, layout_obj, ip)
            } else if cfg.item_sz_explicit {
                cfg.item_sz
            } else if cfg.est_sz.width > 0.0 && cfg.est_sz.height > 0.0 {
                cfg.est_sz
            } else if entry.natural_sz.width > 0.0 && entry.natural_sz.height > 0.0 {
                entry.natural_sz
            } else {
                cfg.item_sz
            };
            let iw = sz.width.max(1.0);
            let ih = sz.height.max(1.0);
            if x > insets.left && x + iw > max_x {
                x = insets.left;
                y += row_h + line_sp;
                row_h = 0.0;
            }
            let fr = rect(x, y, iw, ih);
            entry.frame = fr;
            if entry.view != 0 {
                unsafe { send_r(entry.view, "setFrame:", fr) };
                if view::superview(entry.view) != this {
                    unsafe { objc::msg_send(this, "addSubview:", &[entry.view]) };
                }
                view::layout_tree(entry.view);
            }
            x += iw + item_sp;
            row_h = row_h.max(ih);
        }

        if count > 0 {
            y += row_h;
        }
        y += insets.bottom;

        let ftr_sz = if has_ftr_del {
            let f: extern "C" fn(u64, u64, u64, u64, i64) -> NSSize =
                unsafe { std::mem::transmute(objc::resolve("_objc_msgSend").unwrap()) };
            f(del, objc::selector("collectionView:layout:referenceSizeForFooterInSection:"), this, layout_obj, sec)
        } else {
            cfg.ftr_sz
        };
        if ftr_sz.height > 0.0 {
            y += ftr_sz.height;
        }
    }

    let total_h = y.max(clip_sz.height);
    with_colv(this, |s| {
        s.items = items;
        s.supp_views = new_supps;
        s.content_size = size(bounds_w, total_h);
    });

    let cur_f = view::frame(this);
    if (cur_f.size.width - bounds_w).abs() > 0.05 || (cur_f.size.height - total_h).abs() > 0.05 {
        unsafe { send_s(this, "setFrameSize:", size(bounds_w, total_h)) };
    }
}

fn materialize_collection(this: u64) {
    let (already, ds) = with_colv(this, |s| {
        if s.reloading {
            return (true, 0);
        }
        s.reloading = true;
        s.needs_reload = false;
        (false, s.datasource)
    });
    if already {
        return;
    }

    let (old_items, old_supps) = with_colv(this, |s| {
        (std::mem::take(&mut s.items), std::mem::take(&mut s.supp_views))
    });
    for old in old_items {
        if old.view != 0 {
            unsafe { objc::msg_send(old.view, "removeFromSuperview", &[]) };
        }
        if old.ctrl != 0 {
            CVI_STATES.lock().unwrap_or_else(|e| e.into_inner()).remove(&old.ctrl);
            release_obj(old.ctrl);
        }
    }
    for (_, _, _, sv) in old_supps {
        if sv != 0 {
            unsafe { objc::msg_send(sv, "removeFromSuperview", &[]) };
        }
    }

    let mut sec_counts = Vec::new();
    let mut materialized = Vec::new();

    if ds != 0 && responds(ds, "collectionView:numberOfItemsInSection:") {
        let n_sec = if responds(ds, "numberOfSectionsInCollectionView:") {
            (unsafe { objc::msg_send(ds, "numberOfSectionsInCollectionView:", &[this]) as i64 }).clamp(0, 128)
        } else {
            1
        };
        let has_item_ds = responds(ds, "collectionView:itemForRepresentedObjectAtIndexPath:");
        for sec in 0..n_sec {
            let n_items = (unsafe { objc::msg_send(ds, "collectionView:numberOfItemsInSection:", &[this, sec as u64]) as i64 }).clamp(0, 1024);
            sec_counts.push(n_items as usize);
            if has_item_ds {
                for it in 0..n_items {
                    let ip = make_index_path(sec, it);
                    let ctrl = unsafe { objc::msg_send(ds, "collectionView:itemForRepresentedObjectAtIndexPath:", &[this, ip]) };
                    if ctrl != 0 {
                        retain_obj(ctrl);
                        with_cvi(ctrl, |cs| cs.owner = this);
                        let v = unsafe { objc::msg_send(ctrl, "view", &[]) };
                        let nat_sz = if v != 0 { view::frame(v).size } else { size(0.0, 0.0) };
                        materialized.push(MaterializedItem {
                            section: sec,
                            item: it,
                            ctrl,
                            view: v,
                            natural_sz: nat_sz,
                            frame: zero_rect(),
                        });
                    }
                }
            }
        }
    }

    with_colv(this, |s| {
        s.section_counts = sec_counts;
        s.items = materialized;
    });
    layout_collection_items(this);
    with_colv(this, |s| s.reloading = false);
    view::set_needs_display(this, None);
}

unsafe extern "C" fn colv_delegate(this: u64, _: u64) -> u64 { with_colv(this, |s| s.delegate) }
unsafe extern "C" fn colv_set_delegate(this: u64, _: u64, d: u64) {
    with_colv(this, |s| {
        if s.delegate != d {
            s.delegate = d;
            s.needs_reload = true;
        }
    });
    unsafe { objc::msg_send(this, "setNeedsLayout:", &[1]) };
}
unsafe extern "C" fn colv_datasource(this: u64, _: u64) -> u64 { with_colv(this, |s| s.datasource) }
unsafe extern "C" fn colv_set_datasource(this: u64, _: u64, d: u64) {
    with_colv(this, |s| {
        if s.datasource != d {
            s.datasource = d;
            s.needs_reload = true;
        }
    });
    unsafe { objc::msg_send(this, "setNeedsLayout:", &[1]) };
}
unsafe extern "C" fn cvl_get(this: u64, _: u64) -> u64 {
    let cur = with_colv(this, |s| s.layout);
    if cur != 0 {
        return cur;
    }
    let fl = unsafe { objc::msg_send(class("NSCollectionViewFlowLayout"), "new", &[]) };
    with_flow(fl, |c| c.owner = this);
    with_colv(this, |s| s.layout = fl);
    fl
}
unsafe extern "C" fn cvl_set(this: u64, _: u64, l: u64) {
    retain_obj(l);
    let old = with_colv(this, |s| std::mem::replace(&mut s.layout, l));
    if old != 0 && old != l { release_obj(old); }
    if l != 0 {
        with_flow(l, |c| c.owner = this);
    }
    unsafe { objc::msg_send(this, "setNeedsLayout:", &[1]) };
}

unsafe extern "C" fn colv_reload_data(this: u64, _: u64) {
    materialize_collection(this);
}
unsafe extern "C" fn colv_reload_sections(this: u64, _: u64, _secs: u64) {
    materialize_collection(this);
}
unsafe extern "C" fn colv_reload_items(this: u64, _: u64, _paths: u64) {
    materialize_collection(this);
}
unsafe extern "C" fn colv_move_sec(this: u64, _: u64, _from: i64, _to: i64) {
    materialize_collection(this);
}
unsafe extern "C" fn colv_move_item(this: u64, _: u64, _from: u64, _to: u64) {
    materialize_collection(this);
}
unsafe extern "C" fn colv_layout(this: u64, _: u64) {
    if let Some(v) = view::vs(this) {
        v.needs_layout = false;
    }
    if with_colv(this, |s| s.needs_reload) {
        materialize_collection(this);
    } else {
        layout_collection_items(this);
    }
}
unsafe extern "C" fn colv_will_draw(this: u64, _: u64) {
    if with_colv(this, |s| s.needs_reload) {
        materialize_collection(this);
    }
}

unsafe extern "C" fn colv_num_sections(this: u64, _: u64) -> i64 {
    if with_colv(this, |s| s.needs_reload && !s.reloading && s.datasource != 0) {
        materialize_collection(this);
    }
    with_colv(this, |s| s.section_counts.len() as i64)
}
unsafe extern "C" fn colv_num_items_in_sec(this: u64, _: u64, sec: i64) -> i64 {
    if sec < 0 { return 0; }
    if with_colv(this, |s| s.needs_reload && !s.reloading && s.datasource != 0) {
        materialize_collection(this);
    }
    with_colv(this, |s| s.section_counts.get(sec as usize).copied().unwrap_or(0) as i64)
}
unsafe extern "C" fn colv_bg_colors(this: u64, _: u64) -> u64 {
    let v = with_colv(this, |s| s.bg_colors.clone());
    if v.is_empty() {
        let c = unsafe { objc::msg_send(class("NSColor"), "controlBackgroundColor", &[]) };
        array_of(&[c])
    } else {
        array_of(&v)
    }
}
unsafe extern "C" fn colv_set_bg_colors(this: u64, _: u64, arr: u64) {
    let mut colors = Vec::new();
    if arr != 0 {
        let n = unsafe { objc::msg_send(arr, "count", &[]) };
        for i in 0..n {
            let c = unsafe { objc::msg_send(arr, "objectAtIndex:", &[i]) };
            if c != 0 {
                retain_obj(c);
                colors.push(c);
            }
        }
    }
    let old = with_colv(this, |s| std::mem::replace(&mut s.bg_colors, colors));
    for o in old { release_obj(o); }
    mark_ctrl_dirty(this);
}
unsafe extern "C" fn colv_selectable(this: u64, _: u64) -> u64 { yes(with_colv(this, |s| s.selectable)) }
unsafe extern "C" fn colv_set_selectable(this: u64, _: u64, b: u8) { with_colv(this, |s| s.selectable = b != 0); }
unsafe extern "C" fn colv_multi_sel(this: u64, _: u64) -> u64 { yes(with_colv(this, |s| s.allows_multi)) }
unsafe extern "C" fn colv_set_multi_sel(this: u64, _: u64, b: u8) { with_colv(this, |s| s.allows_multi = b != 0); }
unsafe extern "C" fn colv_empty_sel(this: u64, _: u64) -> u64 { yes(with_colv(this, |s| s.allows_empty)) }
unsafe extern "C" fn colv_set_empty_sel(this: u64, _: u64, b: u8) { with_colv(this, |s| s.allows_empty = b != 0); }

unsafe extern "C" fn colv_sel_paths(this: u64, _: u64) -> u64 {
    let paths: Vec<u64> = with_colv(this, |s| {
        s.selected_paths.iter().map(|&(sec, it)| make_index_path(sec, it)).collect()
    });
    let cf: Vec<_> = paths.into_iter().filter(|&p| p != 0).map(|p| p as cf::bridge::Obj).collect();
    objc::push_autorelease(cf::bridge::set_new(&cf, false) as u64)
}
fn parse_index_path_set(set_obj: u64) -> Vec<(i64, i64)> {
    let mut out = Vec::new();
    if set_obj == 0 {
        return out;
    }
    let arr = if responds(set_obj, "allObjects") {
        unsafe { objc::msg_send(set_obj, "allObjects", &[]) }
    } else {
        set_obj
    };
    if arr != 0 && responds(arr, "count") {
        let n = unsafe { objc::msg_send(arr, "count", &[]) };
        for i in 0..n {
            let ip = unsafe { objc::msg_send(arr, "objectAtIndex:", &[i]) };
            if ip != 0 {
                let sec = unsafe { ip_section(ip, 0) };
                let it = unsafe { ip_item(ip, 0) };
                if !out.contains(&(sec, it)) {
                    out.push((sec, it));
                }
            }
        }
    }
    out
}
fn sync_colv_selection_visuals(this: u64) {
    let (items, sel) = with_colv(this, |s| (s.items.clone(), s.selected_paths.clone()));
    for entry in items {
        if entry.ctrl != 0 {
            let on = sel.contains(&(entry.section, entry.item));
            unsafe { objc::msg_send(entry.ctrl, "setSelected:", &[u64::from(on)]) };
        }
    }
    mark_ctrl_dirty(this);
}
unsafe extern "C" fn colv_set_sel_paths(this: u64, _: u64, paths: u64) {
    let parsed = parse_index_path_set(paths);
    with_colv(this, |s| s.selected_paths = parsed);
    sync_colv_selection_visuals(this);
}
unsafe extern "C" fn colv_select_paths(this: u64, _: u64, paths: u64, _pos: u64) {
    let parsed = parse_index_path_set(paths);
    with_colv(this, |s| {
        if !s.allows_multi {
            s.selected_paths.clear();
        }
        for p in parsed {
            if !s.selected_paths.contains(&p) {
                s.selected_paths.push(p);
            }
        }
    });
    sync_colv_selection_visuals(this);
}
unsafe extern "C" fn colv_deselect_paths(this: u64, _: u64, paths: u64) {
    let parsed = parse_index_path_set(paths);
    with_colv(this, |s| s.selected_paths.retain(|p| !parsed.contains(p)));
    sync_colv_selection_visuals(this);
}
unsafe extern "C" fn colv_deselect_all(this: u64, _: u64, _: u64) {
    with_colv(this, |s| s.selected_paths.clear());
    sync_colv_selection_visuals(this);
}

unsafe extern "C" fn colv_visible_items(this: u64, _: u64) -> u64 {
    let ctrls: Vec<u64> = with_colv(this, |s| s.items.iter().map(|e| e.ctrl).filter(|&c| c != 0).collect());
    array_of(&ctrls)
}
unsafe extern "C" fn colv_visible_paths(this: u64, _: u64) -> u64 {
    let paths: Vec<u64> = with_colv(this, |s| {
        s.items.iter().map(|e| make_index_path(e.section, e.item)).filter(|&p| p != 0).collect()
    });
    let cf: Vec<_> = paths.into_iter().map(|p| p as cf::bridge::Obj).collect();
    objc::push_autorelease(cf::bridge::set_new(&cf, false) as u64)
}
unsafe extern "C" fn colv_supp_at(this: u64, _: u64, kind: u64, path: u64) -> u64 {
    let ks = text(kind);
    let sec = unsafe { ip_section(path, 0) };
    let it = unsafe { ip_item(path, 0) };
    with_colv(this, |s| {
        s.supp_views
            .iter()
            .find(|(k, sc, im, _)| k == &ks && *sc == sec && *im == it)
            .map(|(_, _, _, v)| *v)
            .unwrap_or(0)
    })
}
unsafe extern "C" fn colv_attr_at(this: u64, _: u64, path: u64) -> u64 {
    if path == 0 { return 0; }
    let sec = unsafe { ip_section(path, 0) };
    let it = unsafe { ip_item(path, 0) };
    let fr = with_colv(this, |s| {
        s.items
            .iter()
            .find(|e| e.section == sec && e.item == it)
            .map(|e| e.frame)
    });
    if let Some(f) = fr {
        let a = unsafe { cvla_for_item(class("NSCollectionViewLayoutAttributes"), 0, path) };
        unsafe { cvla_set_frame(a, 0, f) };
        a
    } else {
        0
    }
}
unsafe extern "C" fn colv_item_at(this: u64, _: u64, path: u64) -> u64 {
    if path == 0 { return 0; }
    let sec = unsafe { ip_section(path, 0) };
    let it = unsafe { ip_item(path, 0) };
    with_colv(this, |s| {
        s.items
            .iter()
            .find(|e| e.section == sec && e.item == it)
            .map(|e| e.ctrl)
            .unwrap_or(0)
    })
}
unsafe extern "C" fn colv_item_at_idx(this: u64, _: u64, idx: u64) -> u64 {
    with_colv(this, |s| s.items.get(idx as usize).map(|e| e.ctrl).unwrap_or(0))
}
unsafe extern "C" fn colv_frame_at_idx(this: u64, _: u64, idx: u64) -> NSRect {
    with_colv(this, |s| s.items.get(idx as usize).map(|e| e.frame).unwrap_or_else(zero_rect))
}
unsafe extern "C" fn colv_path_for_item(this: u64, _: u64, item_ctrl: u64) -> u64 {
    let found = with_colv(this, |s| {
        s.items
            .iter()
            .find(|e| e.ctrl == item_ctrl)
            .map(|e| (e.section, e.item))
    });
    match found {
        Some((sec, it)) => make_index_path(sec, it),
        None => 0,
    }
}
unsafe extern "C" fn colv_path_at_pt(this: u64, _: u64, pt: NSPoint) -> u64 {
    let found = with_colv(this, |s| {
        s.items
            .iter()
            .find(|e| contains(e.frame, pt))
            .map(|e| (e.section, e.item))
    });
    match found {
        Some((sec, it)) => make_index_path(sec, it),
        None => 0,
    }
}

unsafe extern "C" fn colv_reg_nib(this: u64, _: u64, nib: u64, ident: u64) {
    let k = text(ident);
    if k.is_empty() { return; }
    if nib != 0 { retain_obj(nib); }
    let old = with_colv(this, |s| {
        if nib == 0 { s.reg_item_nibs.remove(&k) } else { s.reg_item_nibs.insert(k, nib) }
    });
    if let Some(o) = old { if o != nib { release_obj(o); } }
}
unsafe extern "C" fn colv_reg_cls(this: u64, _: u64, cls: u64, ident: u64) {
    let k = text(ident);
    if k.is_empty() { return; }
    with_colv(this, |s| {
        if cls == 0 { s.reg_item_classes.remove(&k); } else { s.reg_item_classes.insert(k, cls); }
    });
}
unsafe extern "C" fn colv_reg_supp_nib(this: u64, _: u64, nib: u64, kind: u64, ident: u64) {
    let key = (text(kind), text(ident));
    if key.0.is_empty() || key.1.is_empty() { return; }
    if nib != 0 { retain_obj(nib); }
    let old = with_colv(this, |s| {
        if nib == 0 { s.reg_supp_nibs.remove(&key) } else { s.reg_supp_nibs.insert(key, nib) }
    });
    if let Some(o) = old { if o != nib { release_obj(o); } }
}
unsafe extern "C" fn colv_reg_supp_cls(this: u64, _: u64, cls: u64, kind: u64, ident: u64) {
    let key = (text(kind), text(ident));
    if key.0.is_empty() || key.1.is_empty() { return; }
    with_colv(this, |s| {
        if cls == 0 { s.reg_supp_classes.remove(&key); } else { s.reg_supp_classes.insert(key, cls); }
    });
}

unsafe extern "C" fn colv_make_item(this: u64, _: u64, ident: u64, _path: u64) -> u64 {
    let k = text(ident);
    let (mut nib, reg_cls) = with_colv(this, |s| {
        (
            s.reg_item_nibs.get(&k).copied().unwrap_or(0),
            s.reg_item_classes.get(&k).copied().unwrap_or(0),
        )
    });
    if nib == 0 && !k.is_empty() {
        // AppKit falls back to loading a bundle NIB named after the identifier or registered class.
        let try_name = if reg_cls != 0 {
            let cn = objc::class_name_of_class(reg_cls);
            let bare = cn.rsplit('.').next().unwrap_or(&cn).to_string();
            bare
        } else {
            k.clone()
        };
        let n = unsafe { objc::msg_send(class("NSNib"), "alloc", &[]) };
        let n = unsafe { objc::msg_send(n, "initWithNibNamed:bundle:", &[ns(&try_name), 0]) };
        if n != 0 && !super::nib::nib_data(n).is_empty() {
            nib = n;
            with_colv(this, |s| {
                s.reg_item_nibs.insert(k.clone(), n);
            });
        } else if n != 0 {
            release_obj(n);
        }
    }

    if nib != 0 {
        let data = super::nib::nib_data(nib);
        if !data.is_empty() {
            let mut owner_cls = reg_cls;
            if owner_cls == 0 {
                if let Some(root_name) = super::nib::root_class_of_nib(&data) {
                    let c = super::nib::lookup_class(&root_name);
                    let cvi_cls = class("NSCollectionViewItem");
                    if c != 0 && cvi_cls != 0 && unsafe { objc::msg_send(c, "isSubclassOfClass:", &[cvi_cls]) } != 0 {
                        owner_cls = c;
                    }
                }
            }
            let owner_item = if owner_cls != 0 {
                let o = unsafe { objc::msg_send(owner_cls, "alloc", &[]) };
                unsafe { objc::msg_send(o, "initWithNibName:bundle:", &[0, 0]) }
            } else {
                0
            };
            let mut top_arr = 0u64;
            if super::nib::instantiate(&data, owner_item, (&mut top_arr as *mut u64) as u64) {
                if owner_item != 0 {
                    with_cvi(owner_item, |cs| cs.owner = this);
                    return objc::push_autorelease(owner_item);
                }
                if top_arr != 0 {
                    let n = unsafe { objc::msg_send(top_arr, "count", &[]) };
                    let mut top_view = 0u64;
                    for i in 0..n {
                        let obj = unsafe { objc::msg_send(top_arr, "objectAtIndex:", &[i]) };
                        if obj != 0 && is_kind(obj, "NSCollectionViewItem") {
                            with_cvi(obj, |cs| cs.owner = this);
                            retain_obj(obj);
                            return objc::push_autorelease(obj);
                        }
                        if top_view == 0 && obj != 0 && is_kind(obj, "NSView") {
                            top_view = obj;
                        }
                    }
                    if top_view != 0 {
                        let item = unsafe { objc::msg_send(class("NSCollectionViewItem"), "new", &[]) };
                        unsafe { objc::msg_send(item, "setView:", &[top_view]) };
                        with_cvi(item, |cs| cs.owner = this);
                        return objc::push_autorelease(item);
                    }
                }
            } else if owner_item != 0 {
                release_obj(owner_item);
            }
        }
    }

    let cls = if reg_cls != 0 { reg_cls } else { class("NSCollectionViewItem") };
    let item = unsafe { objc::msg_send(cls, "alloc", &[]) };
    let item = unsafe { objc::msg_send(item, "initWithNibName:bundle:", &[0, 0]) };
    with_cvi(item, |cs| cs.owner = this);
    objc::push_autorelease(item)
}

unsafe extern "C" fn colv_make_supp(this: u64, _: u64, kind: u64, ident: u64, _path: u64) -> u64 {
    let key = (text(kind), text(ident));
    let (nib, cls) = with_colv(this, |s| {
        (
            s.reg_supp_nibs.get(&key).copied().unwrap_or(0),
            s.reg_supp_classes.get(&key).copied().unwrap_or(0),
        )
    });
    if nib != 0 {
        let data = super::nib::nib_data(nib);
        if !data.is_empty() {
            let mut top_arr = 0u64;
            if super::nib::instantiate(&data, this, (&mut top_arr as *mut u64) as u64) && top_arr != 0 {
                let n = unsafe { objc::msg_send(top_arr, "count", &[]) };
                for i in 0..n {
                    let obj = unsafe { objc::msg_send(top_arr, "objectAtIndex:", &[i]) };
                    if obj != 0 && is_kind(obj, "NSView") {
                        retain_obj(obj);
                        return objc::push_autorelease(obj);
                    }
                }
            }
        }
    }
    if cls != 0 {
        let v = unsafe { objc::msg_send(cls, "alloc", &[]) };
        let v = unsafe { send_r(v, "initWithFrame:", zero_rect()) };
        return objc::push_autorelease(v);
    }
    0
}

unsafe extern "C" fn colv_content(this: u64, _: u64) -> u64 {
    let c = with_colv(this, |s| s.content);
    if c != 0 { c } else { empty_array() }
}
unsafe extern "C" fn colv_set_content(this: u64, _: u64, arr: u64) {
    retain_obj(arr);
    let old = with_colv(this, |s| std::mem::replace(&mut s.content, arr));
    if old != 0 && old != arr { release_obj(old); }
}

unsafe extern "C" fn colv_mouse_down(this: u64, _: u64, ev: u64) {
    if !with_colv(this, |s| s.selectable) {
        return;
    }
    let Some(e) = event::get(ev) else { return };
    let local = view::convert_point(point(e.x, e.y), 0, this);
    let ip = unsafe { colv_path_at_pt(this, 0, local) };
    if ip != 0 {
        let sec = unsafe { ip_section(ip, 0) };
        let it = unsafe { ip_item(ip, 0) };
        with_colv(this, |s| s.selected_paths = vec![(sec, it)]);
        sync_colv_selection_visuals(this);
        let del = with_colv(this, |s| s.delegate);
        if del != 0 && responds(del, "collectionView:didSelectItemsAtIndexPaths:") {
            let set = unsafe { colv_sel_paths(this, 0) };
            unsafe { objc::msg_send(del, "collectionView:didSelectItemsAtIndexPaths:", &[this, set]) };
        }
    }
}

unsafe extern "C" fn colv_draw_rect(this: u64, _: u64, _dirty: NSRect) {
    let bgs = with_colv(this, |s| s.bg_colors.clone());
    if let Some(&first) = bgs.first() {
        let rgba = graphics::rgba_of(first);
        if rgba[3] > 0.001 {
            unsafe { objc::msg_send(first, "setFill", &[]) };
            graphics::fill_rect(view::bounds(this));
        }
    }
}

unsafe extern "C" fn cv_empty_arr1(_: u64, _: u64, _: u64) -> u64 { empty_array() }
unsafe extern "C" fn cv_empty_set1(_: u64, _: u64, _: u64) -> u64 { unsafe { tv_empty_set(0, 0) } }
unsafe extern "C" fn cv_batch_updates(this: u64, _: u64, updates: u64, completion: u64) {
    if updates != 0 {
        crate::frameworks::blocks::invoke(updates as *mut u8);
    }
    materialize_collection(this);
    if completion != 0 {
        let invoke = unsafe { *((completion + 16) as *const u64) };
        if invoke != 0 {
            let invoke = crate::rosetta::bridge::ensure_host_callable(invoke);
            let f: extern "C" fn(u64, u8) = unsafe { std::mem::transmute(invoke) };
            f(completion, 1);
        }
    }
}

// ---------------------------------------------------------------------------
// NSStackView & NSStackViewContainer

static STACK_CONTAINERS: LazyLock<Mutex<HashMap<u64, Vec<u64>>>> = LazyLock::new(Default::default);

unsafe extern "C" fn stvc_init_coder(this: u64, sel: u64, coder: u64) -> u64 {
    let this = unsafe { super::view::init_coder_view(this, sel, coder) };
    let arr = super::nib::coder_object(coder, "NSStackViewContainerNonDroppedViews");
    let mut views = Vec::new();
    if arr != 0 {
        let n = unsafe { objc::msg_send(arr, "count", &[]) };
        for i in 0..n {
            let v = unsafe { objc::msg_send(arr, "objectAtIndex:", &[i]) };
            if v != 0 {
                views.push(v);
            }
        }
    }
    STACK_CONTAINERS.lock().unwrap_or_else(|e| e.into_inner()).insert(this, views);
    this
}

#[derive(Clone)]
struct StackCfg {
    orient: i64, // 0 = Horizontal, 1 = Vertical
    align: i64,
    dist: i64,
    spacing: f64,
    hug: [f32; 2],
    clip: [f32; 2],
    detaches: bool,
    insets: [f64; 4], // [top, left, bottom, right]
    arranged: Vec<u64>,
    custom_spacing: HashMap<u64, f64>,
}
impl Default for StackCfg {
    fn default() -> Self {
        Self {
            orient: 0,
            align: 0,
            dist: 0,
            spacing: 8.0,
            hug: [250.0, 250.0],
            clip: [750.0, 750.0],
            detaches: true,
            insets: [0.0; 4],
            arranged: Vec::new(),
            custom_spacing: HashMap::new(),
        }
    }
}
static STACK_CFGS: LazyLock<Mutex<HashMap<u64, StackCfg>>> = LazyLock::new(Default::default);
fn with_stack_cfg<R>(this: u64, f: impl FnOnce(&mut StackCfg) -> R) -> R {
    let mut g = STACK_CFGS.lock().unwrap_or_else(|e| e.into_inner());
    f(g.entry(this).or_default())
}

unsafe extern "C" fn stv_init_coder(this: u64, sel: u64, coder: u64) -> u64 {
    let this = unsafe { super::view::init_coder_view(this, sel, coder) };
    let orient = super::nib::coder_int(coder, "NSStackViewOrientation").unwrap_or(0);
    let align = super::nib::coder_int(coder, "NSStackViewAlignment").unwrap_or(0);
    let dist = super::nib::coder_int(coder, "NSStackViewdistribution")
        .or_else(|| super::nib::coder_int(coder, "NSStackViewDistribution"))
        .unwrap_or(0);
    let spacing = super::nib::coder_f64(coder, "NSStackViewSpacing").unwrap_or(8.0);
    let detaches = super::nib::coder_bool(coder, "NSStackViewDetachesHiddenViews").unwrap_or(true);
    let top = super::nib::coder_f64(coder, "NSStackViewEdgeInsets.top").unwrap_or(0.0);
    let left = super::nib::coder_f64(coder, "NSStackViewEdgeInsets.left").unwrap_or(0.0);
    let bottom = super::nib::coder_f64(coder, "NSStackViewEdgeInsets.bottom").unwrap_or(0.0);
    let right = super::nib::coder_f64(coder, "NSStackViewEdgeInsets.right").unwrap_or(0.0);
    let hug_h = super::nib::coder_f64(coder, "NSStackViewHorizontalHugging").unwrap_or(250.0) as f32;
    let hug_v = super::nib::coder_f64(coder, "NSStackViewVerticalHugging").unwrap_or(250.0) as f32;
    let clip_h = super::nib::coder_f64(coder, "NSStackViewHorizontalClippingResistance").unwrap_or(750.0) as f32;
    let clip_v = super::nib::coder_f64(coder, "NSStackViewVerticalClippingResistance").unwrap_or(750.0) as f32;

    let mut arranged = Vec::new();
    for key in ["NSStackViewBeginningContainer", "NSStackViewMiddleContainer", "NSStackViewEndContainer"] {
        let cont = super::nib::coder_object(coder, key);
        if cont != 0 {
            if let Some(vs) = STACK_CONTAINERS.lock().unwrap_or_else(|e| e.into_inner()).get(&cont) {
                for &v in vs {
                    if v != 0 && !arranged.contains(&v) {
                        arranged.push(v);
                    }
                }
            }
        }
    }
    if arranged.is_empty() {
        for v in view::subviews(this) {
            if !is_kind(v, "NSStackViewContainer") && !arranged.contains(&v) {
                arranged.push(v);
            }
        }
    }
    for &v in &arranged {
        if view::superview(v) != this {
            unsafe { objc::msg_send(this, "addSubview:", &[v]) };
        }
    }

    with_stack_cfg(this, |c| {
        c.orient = orient;
        c.align = align;
        c.dist = dist;
        c.spacing = spacing;
        c.detaches = detaches;
        c.insets = [top, left, bottom, right];
        c.hug = [hug_h, hug_v];
        c.clip = [clip_h, clip_v];
        c.arranged = arranged;
    });
    this
}

unsafe extern "C" fn stv_with_views(cls: u64, _: u64, arr: u64) -> u64 {
    let o = unsafe { objc::msg_send(cls, "alloc", &[]) };
    let o = unsafe { objc::msg_send(o, "init", &[]) };
    if arr != 0 {
        let n = unsafe { objc::msg_send(arr, "count", &[]) };
        for i in 0..n {
            let v = unsafe { objc::msg_send(arr, "objectAtIndex:", &[i]) };
            unsafe { stv_add(o, 0, v) };
        }
    }
    objc::push_autorelease(o)
}
unsafe extern "C" fn stv_arranged(this: u64, _: u64) -> u64 { array_of(&with_stack_cfg(this, |s| s.arranged.clone())) }
unsafe extern "C" fn stv_add(this: u64, _: u64, v: u64) {
    if v == 0 { return; }
    with_stack_cfg(this, |s| if !s.arranged.contains(&v) { s.arranged.push(v); });
    if view::superview(v) != this {
        unsafe { objc::msg_send(this, "addSubview:", &[v]) };
    }
    unsafe { objc::msg_send(this, "setNeedsLayout:", &[1]) };
}
unsafe extern "C" fn stv_insert(this: u64, _: u64, v: u64, idx: i64) {
    if v == 0 { return; }
    with_stack_cfg(this, |s| {
        s.arranged.retain(|&x| x != v);
        let i = (idx.max(0) as usize).min(s.arranged.len());
        s.arranged.insert(i, v);
    });
    if view::superview(v) != this {
        unsafe { objc::msg_send(this, "addSubview:", &[v]) };
    }
    unsafe { objc::msg_send(this, "setNeedsLayout:", &[1]) };
}
unsafe extern "C" fn stv_insert_grav(this: u64, cmd: u64, v: u64, idx: u64, _g: i64) {
    unsafe { stv_insert(this, cmd, v, idx as i64) };
}
unsafe extern "C" fn stv_remove(this: u64, _: u64, v: u64) {
    with_stack_cfg(this, |s| s.arranged.retain(|&x| x != v));
    if v != 0 && view::superview(v) == this {
        unsafe { objc::msg_send(v, "removeFromSuperview", &[]) };
    }
    unsafe { objc::msg_send(this, "setNeedsLayout:", &[1]) };
}
unsafe extern "C" fn stv_add_grav(this: u64, cmd: u64, v: u64, _g: i64) { unsafe { stv_add(this, cmd, v) } }
unsafe extern "C" fn stv_views_grav(this: u64, cmd: u64, _g: i64) -> u64 { unsafe { stv_arranged(this, cmd) } }
unsafe extern "C" fn stv_set_views_grav(this: u64, cmd: u64, arr: u64, _g: i64) {
    with_stack_cfg(this, |s| s.arranged.clear());
    if arr == 0 { return; }
    let n = unsafe { objc::msg_send(arr, "count", &[]) };
    for i in 0..n {
        let v = unsafe { objc::msg_send(arr, "objectAtIndex:", &[i]) };
        unsafe { stv_add(this, cmd, v) };
    }
}

unsafe extern "C" fn stv_orient(this: u64, _: u64) -> i64 { with_stack_cfg(this, |c| c.orient) }
unsafe extern "C" fn stv_set_orient(this: u64, _: u64, o: i64) { with_stack_cfg(this, |c| c.orient = o); unsafe { objc::msg_send(this, "setNeedsLayout:", &[1]) }; }
unsafe extern "C" fn stv_align(this: u64, _: u64) -> i64 { with_stack_cfg(this, |c| c.align) }
unsafe extern "C" fn stv_set_align(this: u64, _: u64, a: i64) { with_stack_cfg(this, |c| c.align = a); unsafe { objc::msg_send(this, "setNeedsLayout:", &[1]) }; }
unsafe extern "C" fn stv_dist(this: u64, _: u64) -> i64 { with_stack_cfg(this, |c| c.dist) }
unsafe extern "C" fn stv_set_dist(this: u64, _: u64, d: i64) { with_stack_cfg(this, |c| c.dist = d); unsafe { objc::msg_send(this, "setNeedsLayout:", &[1]) }; }
unsafe extern "C" fn stv_spacing(this: u64, _: u64) -> f64 { with_stack_cfg(this, |c| c.spacing) }
unsafe extern "C" fn stv_set_spacing(this: u64, _: u64, s: f64) { with_stack_cfg(this, |c| c.spacing = s); unsafe { objc::msg_send(this, "setNeedsLayout:", &[1]) }; }
unsafe extern "C" fn stv_hug(this: u64, _: u64, o: i64) -> f32 { with_stack_cfg(this, |c| c.hug[usize::from(o != 0)]) }
unsafe extern "C" fn stv_set_hug(this: u64, _: u64, p: f32, o: i64) { with_stack_cfg(this, |c| c.hug[usize::from(o != 0)] = p); }
unsafe extern "C" fn stv_clip(this: u64, _: u64, o: i64) -> f32 { with_stack_cfg(this, |c| c.clip[usize::from(o != 0)]) }
unsafe extern "C" fn stv_set_clip(this: u64, _: u64, p: f32, o: i64) { with_stack_cfg(this, |c| c.clip[usize::from(o != 0)] = p); }
unsafe extern "C" fn stv_vis(_: u64, _: u64, _: u64) -> f32 { 1000.0 }
unsafe extern "C" fn stv_set_vis(_: u64, _: u64, _: f32, _: u64) {}
unsafe extern "C" fn stv_detaches(this: u64, _: u64) -> u64 { yes(with_stack_cfg(this, |c| c.detaches)) }
unsafe extern "C" fn stv_set_detaches(this: u64, _: u64, d: u8) { with_stack_cfg(this, |c| c.detaches = d != 0); unsafe { objc::msg_send(this, "setNeedsLayout:", &[1]) }; }
unsafe extern "C" fn stv_insets(this: u64, _: u64) -> NSEdgeInsets {
    let i = with_stack_cfg(this, |c| c.insets);
    NSEdgeInsets { top: i[0], left: i[1], bottom: i[2], right: i[3] }
}
unsafe extern "C" fn stv_set_insets(this: u64, _: u64, ins: NSEdgeInsets) {
    with_stack_cfg(this, |c| c.insets = [ins.top, ins.left, ins.bottom, ins.right]);
    unsafe { objc::msg_send(this, "setNeedsLayout:", &[1]) };
}
unsafe extern "C" fn stv_custom_sp(this: u64, _: u64, v: u64) -> f64 {
    with_stack_cfg(this, |c| c.custom_spacing.get(&v).copied().unwrap_or(c.spacing))
}
unsafe extern "C" fn stv_set_custom_sp(this: u64, _: u64, sp: f64, v: u64) {
    with_stack_cfg(this, |c| { c.custom_spacing.insert(v, sp); });
    unsafe { objc::msg_send(this, "setNeedsLayout:", &[1]) };
}

fn is_flexible_stack_child(v: u64) -> bool {
    is_kind(v, "NSScrollView") || is_kind(v, "NSTableView") || is_kind(v, "NSCollectionView") || is_kind(v, "NSSplitView")
}

fn stack_child_natural_size(stack: u64, v: u64) -> (f64, f64) {
    let intr = unsafe { get_s(v, "intrinsicContentSize") };
    let fr = view::frame(v).size;
    let (_, _, cw) = view::stack_cross_insets(stack, v, 1);
    let (_, _, ch) = view::stack_cross_insets(stack, v, 0);
    let flex = is_flexible_stack_child(v);
    let w = if let Some(fw) = cw {
        fw
    } else if intr.width >= 0.0 {
        intr.width
    } else if !flex && fr.width > 0.0 {
        fr.width
    } else {
        -1.0
    };
    let h = if let Some(fh) = ch {
        fh
    } else if intr.height >= 0.0 {
        intr.height
    } else if !flex && fr.height > 0.0 {
        fr.height
    } else {
        -1.0
    };
    (w, h)
}

unsafe extern "C" fn stv_intrinsic(this: u64, _: u64) -> NSSize {
    let cfg = with_stack_cfg(this, |c| c.clone());
    let vis: Vec<u64> = cfg
        .arranged
        .iter()
        .copied()
        .filter(|&v| v != 0 && (!cfg.detaches || !view::get(v).map(|s| s.hidden).unwrap_or(false)))
        .collect();
    if vis.is_empty() {
        return size(cfg.insets[1] + cfg.insets[3], cfg.insets[0] + cfg.insets[2]);
    }
    let mut sp_total = 0.0;
    for &v in vis.iter().take(vis.len().saturating_sub(1)) {
        sp_total += cfg.custom_spacing.get(&v).copied().unwrap_or(cfg.spacing).max(0.0);
    }
    if cfg.orient == 1 {
        let mut total_h = cfg.insets[0] + cfg.insets[2] + sp_total;
        let mut max_w = -1.0_f64;
        for &v in &vis {
            let (nw, nh) = stack_child_natural_size(this, v);
            total_h += if nh >= 0.0 { nh } else { view::frame(v).size.height.max(24.0) };
            if nw >= 0.0 {
                max_w = max_w.max(nw);
            }
        }
        let out_w = if max_w >= 0.0 { cfg.insets[1] + cfg.insets[3] + max_w } else { -1.0 };
        size(out_w, total_h.ceil())
    } else {
        let mut total_w = cfg.insets[1] + cfg.insets[3] + sp_total;
        let mut max_h = -1.0_f64;
        for &v in &vis {
            let (nw, nh) = stack_child_natural_size(this, v);
            total_w += if nw >= 0.0 { nw } else { view::frame(v).size.width.max(32.0) };
            if nh >= 0.0 {
                max_h = max_h.max(nh);
            }
        }
        let out_h = if max_h >= 0.0 { cfg.insets[0] + cfg.insets[2] + max_h } else { -1.0 };
        size(total_w.ceil(), out_h)
    }
}

unsafe extern "C" fn stv_layout(this: u64, _: u64) {
    if let Some(v) = view::vs(this) {
        v.needs_layout = false;
    }
    let cfg = with_stack_cfg(this, |c| c.clone());
    let vis: Vec<u64> = cfg
        .arranged
        .iter()
        .copied()
        .filter(|&v| v != 0 && (!cfg.detaches || !view::get(v).map(|s| s.hidden).unwrap_or(false)))
        .collect();
    if vis.is_empty() {
        return;
    }
    let mut b = view::bounds(this);
    if b.size.width <= 0.0 || b.size.height <= 0.0 {
        let intr = unsafe { stv_intrinsic(this, 0) };
        if b.size.width <= 0.0 && intr.width > 0.0 {
            b.size.width = intr.width;
        }
        if b.size.height <= 0.0 && intr.height > 0.0 {
            b.size.height = intr.height;
        }
        if b.size.width <= 0.0 || b.size.height <= 0.0 {
            return;
        }
        let cur_f = view::frame(this);
        unsafe { send_r(this, "setFrame:", rect(cur_f.origin.x, cur_f.origin.y, b.size.width, b.size.height)) };
    }

    let n = vis.len();
    let mut spacings = Vec::with_capacity(n);
    for (i, &v) in vis.iter().enumerate() {
        if i + 1 < n {
            spacings.push(cfg.custom_spacing.get(&v).copied().unwrap_or(cfg.spacing).max(0.0));
        } else {
            spacings.push(0.0);
        }
    }
    let sp_total: f64 = spacings.iter().sum();
    let inner_w = (b.size.width - cfg.insets[1] - cfg.insets[3]).max(0.0);
    let inner_h = (b.size.height - cfg.insets[0] - cfg.insets[2]).max(0.0);
    let is_fl = view::flipped(this);

    if cfg.orient == 1 {
        // Vertical stack (top to bottom)
        let nat: Vec<(f64, f64)> = vis.iter().map(|&v| stack_child_natural_size(this, v)).collect();
        let mut heights = vec![0.0_f64; n];
        if cfg.dist == 2 {
            // NSStackViewDistributionFillEqually
            let each = ((inner_h - sp_total) / n as f64).max(0.0);
            heights.fill(each);
        } else {
            let mut fixed_sum = 0.0;
            let mut flex_indices = Vec::new();
            for (i, &(_, nh)) in nat.iter().enumerate() {
                if nh >= 0.0 {
                    heights[i] = nh;
                    fixed_sum += nh;
                } else {
                    flex_indices.push(i);
                }
            }
            let rem = inner_h - fixed_sum - sp_total;
            if !flex_indices.is_empty() {
                let each = (rem / flex_indices.len() as f64).max(0.0);
                for idx in flex_indices {
                    heights[idx] = each;
                }
            } else if rem < -0.5 && fixed_sum > 0.0 {
                let scale = ((inner_h - sp_total).max(0.0)) / fixed_sum;
                for h in &mut heights {
                    *h *= scale;
                }
            } else if rem > 0.5 && cfg.dist == 1 {
                // Fill: stretch the view with lowest vertical hugging priority
                let mut best = n - 1;
                let mut best_hug = f32::MAX;
                for (i, &v) in vis.iter().enumerate() {
                    let h = view::get(v).map(|s| s.hugging[1]).unwrap_or(250.0);
                    if h <= best_hug {
                        best_hug = h;
                        best = i;
                    }
                }
                heights[best] += rem;
            }
        }

        let mut y_top = cfg.insets[0];
        for (i, &v) in vis.iter().enumerate() {
            let ch = heights[i].max(0.0);
            let (nw, _) = nat[i];
            let (lead, trail, fixed_w) = view::stack_cross_insets(this, v, 1);
            let (x, cw) = if let (Some(l), Some(r)) = (lead, trail) {
                (l, (b.size.width - l - r).max(0.0))
            } else if let Some(fw) = fixed_w {
                let x = match cfg.align {
                    9 => cfg.insets[1] + (inner_w - fw) * 0.5,
                    2 | 6 => b.size.width - cfg.insets[3] - fw,
                    _ => lead.unwrap_or(cfg.insets[1]),
                };
                (x, fw)
            } else if nw > 0.0 && nw < inner_w && !is_flexible_stack_child(v) && matches!(cfg.align, 9 | 1 | 2 | 5 | 6) {
                let x = match cfg.align {
                    9 => cfg.insets[1] + (inner_w - nw) * 0.5,
                    2 | 6 => b.size.width - cfg.insets[3] - nw,
                    _ => cfg.insets[1],
                };
                (x, nw)
            } else {
                (lead.unwrap_or(cfg.insets[1]), (b.size.width - lead.unwrap_or(cfg.insets[1]) - trail.unwrap_or(cfg.insets[3])).max(0.0))
            };
            let y = if is_fl { y_top } else { (b.size.height - y_top - ch).max(0.0) };
            unsafe { send_r(v, "setFrame:", rect(x, y, cw, ch)) };
            y_top += ch + spacings[i];
        }
    } else {
        // Horizontal stack (leading to trailing)
        let nat: Vec<(f64, f64)> = vis.iter().map(|&v| stack_child_natural_size(this, v)).collect();
        let mut widths = vec![0.0_f64; n];
        if cfg.dist == 2 {
            let each = ((inner_w - sp_total) / n as f64).max(0.0);
            widths.fill(each);
        } else {
            let mut fixed_sum = 0.0;
            let mut flex_indices = Vec::new();
            for (i, &(nw, _)) in nat.iter().enumerate() {
                if nw >= 0.0 {
                    widths[i] = nw;
                    fixed_sum += nw;
                } else {
                    flex_indices.push(i);
                }
            }
            let rem = inner_w - fixed_sum - sp_total;
            if !flex_indices.is_empty() {
                let each = (rem / flex_indices.len() as f64).max(0.0);
                for idx in flex_indices {
                    widths[idx] = each;
                }
            } else if rem < -0.5 && fixed_sum > 0.0 {
                let scale = ((inner_w - sp_total).max(0.0)) / fixed_sum;
                for w in &mut widths {
                    *w *= scale;
                }
            } else if rem > 0.5 && cfg.dist == 1 {
                let mut best = n - 1;
                let mut best_hug = f32::MAX;
                for (i, &v) in vis.iter().enumerate() {
                    let h = view::get(v).map(|s| s.hugging[0]).unwrap_or(250.0);
                    if h <= best_hug {
                        best_hug = h;
                        best = i;
                    }
                }
                widths[best] += rem;
            }
        }

        let mut x = cfg.insets[1];
        for (i, &v) in vis.iter().enumerate() {
            let cw = widths[i].max(0.0);
            let (_, nh) = nat[i];
            let (top_i, bot_i, fixed_h) = view::stack_cross_insets(this, v, 0);
            let (y_top, ch) = if let (Some(t), Some(bt)) = (top_i, bot_i) {
                (t, (b.size.height - t - bt).max(0.0))
            } else if let Some(fh) = fixed_h {
                let yt = match cfg.align {
                    10 | 11 | 12 => cfg.insets[0] + (inner_h - fh) * 0.5,
                    4 => b.size.height - cfg.insets[2] - fh,
                    _ => top_i.unwrap_or(cfg.insets[0]),
                };
                (yt, fh)
            } else if nh > 0.0 && nh < inner_h && !is_flexible_stack_child(v) && matches!(cfg.align, 10 | 3 | 4 | 11 | 12) {
                let yt = match cfg.align {
                    10 | 11 | 12 => cfg.insets[0] + (inner_h - nh) * 0.5,
                    4 => b.size.height - cfg.insets[2] - nh,
                    _ => cfg.insets[0],
                };
                (yt, nh)
            } else {
                (cfg.insets[0], inner_h)
            };
            let y = if is_fl { y_top } else { (b.size.height - y_top - ch).max(0.0) };
            unsafe { send_r(v, "setFrame:", rect(x, y, cw, ch)) };
            x += cw + spacings[i];
        }
    }
}

// ---------------------------------------------------------------------------
// NSBox

#[derive(Clone)]
struct BoxState {
    box_type: u64,    // 0 Primary, 1 Secondary, 2 Separator, 3 OldStyle, 4 Custom
    border_type: u64, // 0 NoBorder, 1 LineBorder, 2 BezelBorder, 3 GrooveBorder
    title_pos: u64,
    title: String,
    transparent: bool,
    fill_color: u64,
    border_color: u64,
    border_width: f64,
    corner_radius: f64,
    margins: NSSize,
    content_view: u64,
}
impl Default for BoxState {
    fn default() -> Self {
        Self {
            box_type: 0,
            border_type: 1,
            title_pos: 2,
            title: String::new(),
            transparent: false,
            fill_color: 0,
            border_color: 0,
            border_width: 1.0,
            corner_radius: 0.0,
            margins: size(5.0, 5.0),
            content_view: 0,
        }
    }
}
static BOXES: LazyLock<Mutex<HashMap<u64, BoxState>>> = LazyLock::new(Default::default);
fn with_box<R>(this: u64, f: impl FnOnce(&mut BoxState) -> R) -> R {
    let mut g = BOXES.lock().unwrap_or_else(|e| e.into_inner());
    f(g.entry(this).or_default())
}

unsafe extern "C" fn box_init_coder(this: u64, sel: u64, coder: u64) -> u64 {
    let this = unsafe { super::view::init_coder_view(this, sel, coder) };
    let btype = super::nib::coder_int(coder, "NSBoxType").unwrap_or(0) as u64;
    let brd = super::nib::coder_int(coder, "NSBorderType").unwrap_or(1) as u64;
    let tpos = super::nib::coder_int(coder, "NSTitlePosition").unwrap_or(0) as u64;
    let transp = super::nib::coder_bool(coder, "NSTransparent").unwrap_or(false);
    let fill = {
        let f = super::nib::coder_object(coder, "NSFillColor2");
        if f != 0 { f } else { super::nib::coder_object(coder, "NSFillColor") }
    };
    let border_c = {
        let bc = super::nib::coder_object(coder, "NSBorderColor2");
        if bc != 0 { bc } else { super::nib::coder_object(coder, "NSBorderColor") }
    };
    let bw = super::nib::coder_f64(coder, "NSBorderWidth2")
        .or_else(|| super::nib::coder_f64(coder, "NSBorderWidth"))
        .unwrap_or(1.0);
    let cr = super::nib::coder_f64(coder, "NSCornerRadius2")
        .or_else(|| super::nib::coder_f64(coder, "NSCornerRadius"))
        .unwrap_or(0.0);
    let offsets = super::nib::coder_size(coder, "NSOffsets").unwrap_or(size(5.0, 5.0));
    let cv = super::nib::coder_object(coder, "NSContentView");
    let tcell = super::nib::coder_object(coder, "NSTitleCell");
    let title = if tcell != 0 { with_cell(tcell, |c| c.title.clone()) } else { String::new() };
    with_box(this, |s| {
        s.box_type = btype;
        s.border_type = brd;
        s.title_pos = tpos;
        s.title = title;
        s.transparent = transp;
        if fill != 0 { retain_obj(fill); s.fill_color = fill; }
        if border_c != 0 { retain_obj(border_c); s.border_color = border_c; }
        s.border_width = bw;
        s.corner_radius = cr;
        s.margins = offsets;
        if cv != 0 { retain_obj(cv); s.content_view = cv; }
    });
    if cv != 0 && view::superview(cv) != this {
        unsafe { objc::msg_send(this, "addSubview:", &[cv]) };
    }
    this
}

unsafe extern "C" fn box_type(this: u64, _: u64) -> u64 { with_box(this, |s| s.box_type) }
unsafe extern "C" fn box_set_type(this: u64, _: u64, t: u64) { with_box(this, |s| s.box_type = t); mark_ctrl_dirty(this); }
unsafe extern "C" fn box_border_type(this: u64, _: u64) -> u64 { with_box(this, |s| s.border_type) }
unsafe extern "C" fn box_set_border_type(this: u64, _: u64, t: u64) { with_box(this, |s| s.border_type = t); mark_ctrl_dirty(this); }
unsafe extern "C" fn box_title_pos(this: u64, _: u64) -> u64 { with_box(this, |s| s.title_pos) }
unsafe extern "C" fn box_set_title_pos(this: u64, _: u64, p: u64) { with_box(this, |s| s.title_pos = p); mark_ctrl_dirty(this); }
unsafe extern "C" fn box_title(this: u64, _: u64) -> u64 { let t = with_box(this, |s| s.title.clone()); ns(&t) }
unsafe extern "C" fn box_set_title(this: u64, _: u64, t: u64) { let s = text(t); with_box(this, |b| b.title = s); mark_ctrl_dirty(this); }
unsafe extern "C" fn box_transparent(this: u64, _: u64) -> u64 { yes(with_box(this, |s| s.transparent)) }
unsafe extern "C" fn box_set_transparent(this: u64, _: u64, t: u8) { with_box(this, |s| s.transparent = t != 0); mark_ctrl_dirty(this); }
unsafe extern "C" fn box_fill_color(this: u64, _: u64) -> u64 {
    let c = with_box(this, |s| s.fill_color);
    if c != 0 { c } else { unsafe { objc::msg_send(class("NSColor"), "controlBackgroundColor", &[]) } }
}
unsafe extern "C" fn box_set_fill_color(this: u64, _: u64, c: u64) {
    retain_obj(c);
    let old = with_box(this, |s| std::mem::replace(&mut s.fill_color, c));
    if old != 0 && old != c { release_obj(old); }
    mark_ctrl_dirty(this);
}
unsafe extern "C" fn box_border_color(this: u64, _: u64) -> u64 {
    let c = with_box(this, |s| s.border_color);
    if c != 0 { c } else { unsafe { objc::msg_send(class("NSColor"), "separatorColor", &[]) } }
}
unsafe extern "C" fn box_set_border_color(this: u64, _: u64, c: u64) {
    retain_obj(c);
    let old = with_box(this, |s| std::mem::replace(&mut s.border_color, c));
    if old != 0 && old != c { release_obj(old); }
    mark_ctrl_dirty(this);
}
unsafe extern "C" fn box_border_width(this: u64, _: u64) -> f64 { with_box(this, |s| s.border_width) }
unsafe extern "C" fn box_set_border_width(this: u64, _: u64, w: f64) { with_box(this, |s| s.border_width = w.max(0.0)); mark_ctrl_dirty(this); }
unsafe extern "C" fn box_corner_radius(this: u64, _: u64) -> f64 { with_box(this, |s| s.corner_radius) }
unsafe extern "C" fn box_set_corner_radius(this: u64, _: u64, r: f64) { with_box(this, |s| s.corner_radius = r.max(0.0)); mark_ctrl_dirty(this); }
unsafe extern "C" fn box_margins(this: u64, _: u64) -> NSSize { with_box(this, |s| s.margins) }
unsafe extern "C" fn box_set_margins(this: u64, _: u64, m: NSSize) { with_box(this, |s| s.margins = m); }

unsafe extern "C" fn box_content(this: u64, _: u64) -> u64 {
    let cur = with_box(this, |s| s.content_view);
    if cur != 0 { return cur; }
    if let Some(&first) = view::subviews(this).first() {
        with_box(this, |s| s.content_view = first);
        return first;
    }
    let v = unsafe { objc::msg_send(class("NSView"), "alloc", &[]) };
    let v = unsafe { send_r(v, "initWithFrame:", view::bounds(this)) };
    with_box(this, |s| s.content_view = v);
    unsafe { objc::msg_send(this, "addSubview:", &[v]) };
    v
}
unsafe extern "C" fn box_set_content(this: u64, _: u64, v: u64) {
    retain_obj(v);
    let old = with_box(this, |s| std::mem::replace(&mut s.content_view, v));
    if old != 0 && old != v { release_obj(old); }
    if v != 0 && view::superview(v) != this {
        unsafe { objc::msg_send(this, "addSubview:", &[v]) };
    }
}

unsafe extern "C" fn box_intrinsic(this: u64, _: u64) -> NSSize {
    let btype = with_box(this, |s| s.box_type);
    if btype == 2 {
        let f = view::frame(this).size;
        if f.height > f.width && f.width <= 5.0 {
            size(1.0, -1.0)
        } else {
            size(-1.0, 1.0)
        }
    } else {
        size(-1.0, -1.0)
    }
}

unsafe extern "C" fn box_draw_rect(this: u64, _: u64, _dirty: NSRect) {
    let st = with_box(this, |s| s.clone());
    if st.transparent {
        return;
    }
    let b = view::bounds(this);
    if b.size.width <= 0.0 || b.size.height <= 0.0 {
        return;
    }
    let dark = appearance::is_dark();

    if st.box_type == 2 {
        // NSBoxSeparator: crisp 1pt horizontal or vertical divider line
        let sep_rgba = if st.border_color != 0 {
            graphics::rgba_of(st.border_color)
        } else if dark {
            [1.0, 1.0, 1.0, 0.12]
        } else {
            [0.0, 0.0, 0.0, 0.12]
        };
        let line_r = if b.size.width >= b.size.height {
            let ly = (b.origin.y + (b.size.height - 1.0) * 0.5).floor();
            rect(b.origin.x, ly, b.size.width, 1.0)
        } else {
            let lx = (b.origin.x + (b.size.width - 1.0) * 0.5).floor();
            rect(lx, b.origin.y, 1.0, b.size.height)
        };
        draw_rounded_box(line_r, 0.0, Some(sep_rgba), None);
        return;
    }

    // NSBoxPrimary (0), NSBoxSecondary (1), NSBoxOldStyle (3), NSBoxCustom (4)
    let radius = if st.box_type == 4 {
        st.corner_radius
    } else if st.corner_radius > 0.0 {
        st.corner_radius
    } else {
        6.0
    };
    let fill_rgba = if st.fill_color != 0 {
        Some(graphics::rgba_of(st.fill_color))
    } else if st.box_type == 4 {
        None
    } else if dark {
        Some([1.0, 1.0, 1.0, 0.04])
    } else {
        Some([0.0, 0.0, 0.0, 0.03])
    };
    let stroke = if st.border_type != 0 && st.border_width > 0.0 {
        let brgba = if st.border_color != 0 {
            graphics::rgba_of(st.border_color)
        } else if dark {
            [1.0, 1.0, 1.0, 0.12]
        } else {
            [0.0, 0.0, 0.0, 0.12]
        };
        Some((brgba, st.border_width))
    } else {
        None
    };
    let inset = if stroke.is_some() { st.border_width * 0.5 } else { 0.0 };
    let r = rect(
        b.origin.x + inset,
        b.origin.y + inset,
        (b.size.width - 2.0 * inset).max(0.0),
        (b.size.height - 2.0 * inset).max(0.0),
    );
    draw_rounded_box(r, radius, fill_rgba, stroke);
}

// ---------------------------------------------------------------------------
// NSProgressIndicator

#[derive(Clone, Copy)]
struct ProgressState {
    indeterminate: bool,
    style: u64, // 0 = Bar, 1 = Spinning
    csize: u64,
    val: f64,
    min: f64,
    max: f64,
    disp_when_stopped: bool,
    animating: bool,
}
impl Default for ProgressState {
    fn default() -> Self {
        Self {
            indeterminate: true,
            style: 0,
            csize: 0,
            val: 0.0,
            min: 0.0,
            max: 100.0,
            disp_when_stopped: true,
            animating: false,
        }
    }
}
static PROGRESS: LazyLock<Mutex<HashMap<u64, ProgressState>>> = LazyLock::new(Default::default);
fn with_pi<R>(this: u64, f: impl FnOnce(&mut ProgressState) -> R) -> R {
    let mut g = PROGRESS.lock().unwrap_or_else(|e| e.into_inner());
    f(g.entry(this).or_default())
}

unsafe extern "C" fn pi_init_coder(this: u64, sel: u64, coder: u64) -> u64 {
    let this = unsafe { super::view::init_coder_view(this, sel, coder) };
    let flags = super::nib::coder_int(coder, "NSpiFlags").unwrap_or(0) as u64;
    let max_v = super::nib::coder_f64(coder, "NSMaxValue").unwrap_or(100.0);
    let min_v = super::nib::coder_f64(coder, "NSMinValue").unwrap_or(0.0);
    with_pi(this, |p| {
        p.max = max_v;
        p.min = min_v;
        p.indeterminate = (flags & 0x2) != 0;
        p.style = if (flags & 0x1000) != 0 { 1 } else { 0 };
        p.disp_when_stopped = (flags & 0x2000) == 0;
    });
    this
}
unsafe extern "C" fn pi_indet(this: u64, _: u64) -> u64 { yes(with_pi(this, |p| p.indeterminate)) }
unsafe extern "C" fn pi_set_indet(this: u64, _: u64, b: u8) { with_pi(this, |p| p.indeterminate = b != 0); mark_ctrl_dirty(this); }
unsafe extern "C" fn pi_style(this: u64, _: u64) -> u64 { with_pi(this, |p| p.style) }
unsafe extern "C" fn pi_set_style(this: u64, _: u64, s: u64) { with_pi(this, |p| p.style = s); mark_ctrl_dirty(this); }
unsafe extern "C" fn pi_csize(this: u64, _: u64) -> u64 { with_pi(this, |p| p.csize) }
unsafe extern "C" fn pi_set_csize(this: u64, _: u64, s: u64) { with_pi(this, |p| p.csize = s); }
unsafe extern "C" fn pi_val(this: u64, _: u64) -> f64 { with_pi(this, |p| p.val) }
unsafe extern "C" fn pi_set_val(this: u64, _: u64, v: f64) { with_pi(this, |p| p.val = v); mark_ctrl_dirty(this); }
unsafe extern "C" fn pi_min(this: u64, _: u64) -> f64 { with_pi(this, |p| p.min) }
unsafe extern "C" fn pi_set_min(this: u64, _: u64, v: f64) { with_pi(this, |p| p.min = v); }
unsafe extern "C" fn pi_max(this: u64, _: u64) -> f64 { with_pi(this, |p| p.max) }
unsafe extern "C" fn pi_set_max(this: u64, _: u64, v: f64) { with_pi(this, |p| p.max = v); }
unsafe extern "C" fn pi_disp_stopped(this: u64, _: u64) -> u64 { yes(with_pi(this, |p| p.disp_when_stopped)) }
unsafe extern "C" fn pi_set_disp_stopped(this: u64, _: u64, b: u8) { with_pi(this, |p| p.disp_when_stopped = b != 0); mark_ctrl_dirty(this); }
unsafe extern "C" fn pi_start(this: u64, _: u64, _: u64) { with_pi(this, |p| p.animating = true); mark_ctrl_dirty(this); }
unsafe extern "C" fn pi_stop(this: u64, _: u64, _: u64) { with_pi(this, |p| p.animating = false); mark_ctrl_dirty(this); }

unsafe extern "C" fn pi_intrinsic(this: u64, _: u64) -> NSSize {
    let (st, cs) = with_pi(this, |p| (p.style, p.csize));
    if st == 1 {
        let d = if cs == 1 { 16.0 } else { 32.0 };
        size(d, d)
    } else {
        size(-1.0, 6.0)
    }
}

unsafe extern "C" fn pi_draw_rect(this: u64, _: u64, _dirty: NSRect) {
    let st = with_pi(this, |p| *p);
    if !st.animating && !st.disp_when_stopped {
        return;
    }
    let b = view::bounds(this);
    if b.size.width <= 0.0 || b.size.height <= 0.0 {
        return;
    }
    let dark = appearance::is_dark();
    let pal = graphics::palette();
    if st.style == 1 {
        // Spinning progress indicator (12 ticks)
        let cx = b.origin.x + b.size.width * 0.5;
        let cy = b.origin.y + b.size.height * 0.5;
        let r_out = (b.size.width.min(b.size.height) * 0.5 - 1.5).max(3.0);
        let r_in = r_out * 0.52;
        for i in 0..12 {
            let ang = (i as f64) * std::f64::consts::TAU / 12.0;
            let alpha = 0.18 + 0.65 * ((i as f64) / 11.0);
            let fg = if dark { [1.0, 1.0, 1.0, alpha] } else { [0.15, 0.15, 0.18, alpha] };
            stroke_polyline(
                &[(cx + r_in * ang.cos(), cy + r_in * ang.sin()), (cx + r_out * ang.cos(), cy + r_out * ang.sin())],
                fg,
                (r_out * 0.18).clamp(1.2, 2.4),
            );
        }
    } else {
        let bh = b.size.height.min(6.0);
        let by = b.origin.y + (b.size.height - bh) * 0.5;
        let track = rect(b.origin.x, by, b.size.width, bh);
        let track_c = if dark { [1.0, 1.0, 1.0, 0.12] } else { [0.0, 0.0, 0.0, 0.10] };
        draw_rounded_box(track, bh * 0.5, Some(track_c), None);
        let frac = if st.indeterminate {
            0.35
        } else if st.max > st.min {
            ((st.val - st.min) / (st.max - st.min)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        if frac > 0.0 {
            let fill_r = rect(b.origin.x, by, (b.size.width * frac).max(bh), bh);
            draw_rounded_box(fill_r, bh * 0.5, Some(pal.accent), None);
        }
    }
}

// ---------------------------------------------------------------------------
// NSTableCellView / NSCollectionViewItem outlet slots & misc shared helpers

#[derive(Default)]
struct CellViewSlots {
    text_field: u64,
    image_view: u64,
    object_value: u64,
}
static CELL_VIEW_SLOTS: LazyLock<Mutex<HashMap<u64, CellViewSlots>>> = LazyLock::new(Default::default);
fn with_cv_slots<R>(this: u64, f: impl FnOnce(&mut CellViewSlots) -> R) -> R {
    let mut g = CELL_VIEW_SLOTS.lock().unwrap_or_else(|e| e.into_inner());
    f(g.entry(this).or_default())
}

unsafe extern "C" fn tcv_tf(this: u64, _: u64) -> u64 { with_cv_slots(this, |s| s.text_field) }
unsafe extern "C" fn tcv_set_tf(this: u64, _: u64, v: u64) {
    retain_obj(v);
    let old = with_cv_slots(this, |s| std::mem::replace(&mut s.text_field, v));
    if old != 0 && old != v { release_obj(old); }
}
unsafe extern "C" fn tcv_iv(this: u64, _: u64) -> u64 { with_cv_slots(this, |s| s.image_view) }
unsafe extern "C" fn tcv_set_iv(this: u64, _: u64, v: u64) {
    retain_obj(v);
    let old = with_cv_slots(this, |s| std::mem::replace(&mut s.image_view, v));
    if old != 0 && old != v { release_obj(old); }
}
unsafe extern "C" fn tcv_ov(this: u64, _: u64) -> u64 { with_cv_slots(this, |s| s.object_value) }
unsafe extern "C" fn tcv_set_ov(this: u64, _: u64, v: u64) {
    retain_obj(v);
    let old = with_cv_slots(this, |s| std::mem::replace(&mut s.object_value, v));
    if old != 0 && old != v { release_obj(old); }
}

unsafe extern "C" fn tv_zero_d(_: u64, _: u64) -> f64 { 0.0 }
unsafe extern "C" fn tv_empty_idx(_: u64, _: u64) -> u64 {
    let c = class("NSIndexSet");
    if c != 0 { unsafe { objc::msg_send(c, "indexSet", &[]) } } else { 0 }
}
unsafe extern "C" fn tv_empty_set(_: u64, _: u64) -> u64 {
    let c = class("NSSet");
    if c != 0 { unsafe { objc::msg_send(c, "set", &[]) } } else { 0 }
}
unsafe extern "C" fn ret_zero1(_: u64, _: u64, _: u64) -> u64 { 0 }
unsafe extern "C" fn ret_zero2(_: u64, _: u64, _: u64, _: u64) -> u64 { 0 }
unsafe extern "C" fn ret_no1(_: u64, _: u64, _: u64) -> u64 { 0 }
unsafe extern "C" fn nop2(_: u64, _: u64, _: u64, _: u64) {}

pub fn register_collection_item() {
    let _ = sub("NSCollectionViewItem", "NSViewController")
        .inst("collectionView", cvi_owner as *const (), "@@:")
        .inst("isSelected", cvi_selected as *const (), "B@:")
        .inst("setSelected:", cvi_set_selected as *const (), "v@:B")
        .inst("highlightState", cvi_hl as *const (), "q@:")
        .inst("setHighlightState:", cvi_set_hl as *const (), "v@:q")
        .inst("textField", tcv_tf as *const (), "@@:")
        .inst("setTextField:", tcv_set_tf as *const (), "v@:@")
        .inst("imageView", tcv_iv as *const (), "@@:")
        .inst("setImageView:", tcv_set_iv as *const (), "v@:@")
        .inst("draggingImageComponents", tf_empty_arr as *const (), "@@:")
        .inst("prepareForReuse", nop as *const (), "v@:");
}
