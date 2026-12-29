//! Foundation geometry C functions (`NSEqualRects`, `NSUnionRect`, `NSStringFromRect`,
//! `NSEdgeInsetsZero`, ...) and Foundation `NSString *const` global symbol slots.

use crate::payload::pin_immortal;
use crate::strings::nsstring_from_str;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NSPoint {
    pub x: f64,
    pub y: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NSSize {
    pub width: f64,
    pub height: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NSRect {
    pub origin: NSPoint,
    pub size: NSSize,
}

impl NSRect {
    pub const ZERO: Self = Self {
        origin: NSPoint { x: 0.0, y: 0.0 },
        size: NSSize { width: 0.0, height: 0.0 },
    };

    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            origin: NSPoint { x, y },
            size: NSSize { width, height },
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NSEdgeInsets {
    pub top: f64,
    pub left: f64,
    pub bottom: f64,
    pub right: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NSDirectionalEdgeInsets {
    pub top: f64,
    pub leading: f64,
    pub bottom: f64,
    pub trailing: f64,
}

pub static NS_EDGE_INSETS_ZERO: NSEdgeInsets = NSEdgeInsets {
    top: 0.0,
    left: 0.0,
    bottom: 0.0,
    right: 0.0,
};

pub static NS_DIRECTIONAL_EDGE_INSETS_ZERO: NSDirectionalEdgeInsets = NSDirectionalEdgeInsets {
    top: 0.0,
    leading: 0.0,
    bottom: 0.0,
    trailing: 0.0,
};

pub extern "C" fn ns_equal_points(a: NSPoint, b: NSPoint) -> bool {
    a.x == b.x && a.y == b.y
}

pub extern "C" fn ns_equal_sizes(a: NSSize, b: NSSize) -> bool {
    a.width == b.width && a.height == b.height
}

pub extern "C" fn ns_equal_rects(a: NSRect, b: NSRect) -> bool {
    ns_equal_points(a.origin, b.origin) && ns_equal_sizes(a.size, b.size)
}

pub extern "C" fn ns_is_empty_rect(r: NSRect) -> bool {
    r.size.width <= 0.0 || r.size.height <= 0.0
}

pub extern "C" fn ns_contains_rect(a: NSRect, b: NSRect) -> bool {
    !ns_is_empty_rect(a)
        && !ns_is_empty_rect(b)
        && b.origin.x >= a.origin.x
        && b.origin.y >= a.origin.y
        && (b.origin.x + b.size.width) <= (a.origin.x + a.size.width)
        && (b.origin.y + b.size.height) <= (a.origin.y + a.size.height)
}

pub extern "C" fn ns_offset_rect(r: NSRect, dx: f64, dy: f64) -> NSRect {
    NSRect {
        origin: NSPoint { x: r.origin.x + dx, y: r.origin.y + dy },
        size: r.size,
    }
}

pub extern "C" fn ns_integral_rect(r: NSRect) -> NSRect {
    if ns_is_empty_rect(r) {
        return NSRect::ZERO;
    }
    let min_x = r.origin.x.floor();
    let min_y = r.origin.y.floor();
    let max_x = (r.origin.x + r.size.width).ceil();
    let max_y = (r.origin.y + r.size.height).ceil();
    NSRect::new(min_x, min_y, max_x - min_x, max_y - min_y)
}

pub extern "C" fn ns_union_rect(a: NSRect, b: NSRect) -> NSRect {
    let ea = ns_is_empty_rect(a);
    let eb = ns_is_empty_rect(b);
    if ea && eb {
        return NSRect::ZERO;
    }
    if ea {
        return b;
    }
    if eb {
        return a;
    }
    let min_x = a.origin.x.min(b.origin.x);
    let min_y = a.origin.y.min(b.origin.y);
    let max_x = (a.origin.x + a.size.width).max(b.origin.x + b.size.width);
    let max_y = (a.origin.y + a.size.height).max(b.origin.y + b.size.height);
    NSRect::new(min_x, min_y, max_x - min_x, max_y - min_y)
}

pub extern "C" fn ns_intersection_rect(a: NSRect, b: NSRect) -> NSRect {
    if ns_is_empty_rect(a) || ns_is_empty_rect(b) {
        return NSRect::ZERO;
    }
    let min_x = a.origin.x.max(b.origin.x);
    let min_y = a.origin.y.max(b.origin.y);
    let max_x = (a.origin.x + a.size.width).min(b.origin.x + b.size.width);
    let max_y = (a.origin.y + a.size.height).min(b.origin.y + b.size.height);
    if max_x <= min_x || max_y <= min_y {
        NSRect::ZERO
    } else {
        NSRect::new(min_x, min_y, max_x - min_x, max_y - min_y)
    }
}

pub extern "C" fn ns_point_in_rect(p: NSPoint, r: NSRect) -> bool {
    !ns_is_empty_rect(r)
        && p.x >= r.origin.x
        && p.x < r.origin.x + r.size.width
        && p.y >= r.origin.y
        && p.y < r.origin.y + r.size.height
}

fn fmt_cgfloat(v: f64) -> String {
    if v == 0.0 {
        "0".to_owned()
    } else if v.fract() == 0.0 && v.abs() < 1e15 {
        format!("{}", v as i64)
    } else {
        format!("{v}")
    }
}

pub extern "C" fn ns_string_from_point(p: NSPoint) -> *mut c_void {
    nsstring_from_str(&format!("{{{}, {}}}", fmt_cgfloat(p.x), fmt_cgfloat(p.y)))
}

pub extern "C" fn ns_string_from_size(s: NSSize) -> *mut c_void {
    nsstring_from_str(&format!("{{{}, {}}}", fmt_cgfloat(s.width), fmt_cgfloat(s.height)))
}

pub extern "C" fn ns_string_from_rect(r: NSRect) -> *mut c_void {
    nsstring_from_str(&format!(
        "{{{{{}, {}}}, {{{}, {}}}}}",
        fmt_cgfloat(r.origin.x),
        fmt_cgfloat(r.origin.y),
        fmt_cgfloat(r.size.width),
        fmt_cgfloat(r.size.height),
    ))
}

pub extern "C" fn ns_edge_insets_equal(a: NSEdgeInsets, b: NSEdgeInsets) -> bool {
    a.top == b.top && a.left == b.left && a.bottom == b.bottom && a.right == b.right
}

// --- Foundation `NSString * const` global constants ---

const FOUNDATION_STRING_CONSTS: &[(&str, &str)] = &[
    ("_NSCalendarIdentifierGregorian", "gregorian"),
    ("_NSFilePosixPermissions", "NSFilePosixPermissions"),
    ("_NSFileSize", "NSFileSize"),
    ("_NSFileModificationDate", "NSFileModificationDate"),
    ("_NSFileCreationDate", "NSFileCreationDate"),
    ("_NSFileTypeDirectory", "NSFileTypeDirectory"),
    ("_NSFileOwnerAccountID", "NSFileOwnerAccountID"),
    ("_NSFileGroupOwnerAccountID", "NSFileGroupOwnerAccountID"),
    ("_NSProgressKindFile", "NSProgressKindFile"),
    ("_NSFileHandleNotificationDataItem", "NSFileHandleNotificationDataItem"),
    ("_NSFileHandleNotificationFileHandleItem", "NSFileHandleNotificationFileHandleItem"),
    ("_NSFileHandleReadCompletionNotification", "NSFileHandleReadCompletionNotification"),
    ("_NSFileHandleReadToEndOfFileCompletionNotification", "NSFileHandleReadToEndOfFileCompletionNotification"),
    ("_NSFileHandleDataAvailableNotification", "NSFileHandleDataAvailableNotification"),
    ("_NSTaskDidTerminateNotification", "NSTaskDidTerminateNotification"),
    ("_NSUndoManagerCheckpointNotification", "NSUndoManagerCheckpointNotification"),
    ("_NSUndoManagerDidOpenUndoGroupNotification", "NSUndoManagerDidOpenUndoGroupNotification"),
    ("_NSUndoManagerWillCloseUndoGroupNotification", "NSUndoManagerWillCloseUndoGroupNotification"),
    ("_NSUndoManagerDidCloseUndoGroupNotification", "NSUndoManagerDidCloseUndoGroupNotification"),
    ("_NSUndoManagerWillUndoChangeNotification", "NSUndoManagerWillUndoChangeNotification"),
    ("_NSUndoManagerDidUndoChangeNotification", "NSUndoManagerDidUndoChangeNotification"),
    ("_NSUndoManagerWillRedoChangeNotification", "NSUndoManagerWillRedoChangeNotification"),
    ("_NSUndoManagerDidRedoChangeNotification", "NSUndoManagerDidRedoChangeNotification"),
    ("_NSUndoManagerGroupIsDiscardableKey", "NSUndoManagerGroupIsDiscardableKey"),
    ("_NSProgressEstimatedTimeRemainingKey", "NSProgressEstimatedTimeRemainingKey"),
    ("_NSProgressThroughputKey", "NSProgressThroughputKey"),
    ("_NSProgressFileOperationKindKey", "NSProgressFileOperationKindKey"),
    ("_NSProgressFileURLKey", "NSProgressFileURLKey"),
    ("_NSProgressFileTotalCountKey", "NSProgressFileTotalCountKey"),
    ("_NSProgressFileCompletedCountKey", "NSProgressFileCompletedCountKey"),
    ("_NSProgressFileOperationKindCopying", "NSProgressFileOperationKindCopying"),
    ("_NSProgressFileOperationKindReceiving", "NSProgressFileOperationKindReceiving"),
    ("_NSProgressFileOperationKindUploading", "NSProgressFileOperationKindUploading"),
    ("_NSProgressFileOperationKindDuplicating", "NSProgressFileOperationKindDuplicating"),
    ("_NSProgressFileOperationKindDecompressingAfterDownloading", "NSProgressFileOperationKindDecompressingAfterDownloading"),
    ("_NSProgressFileAnimationImageKey", "NSProgressFileAnimationImageKey"),
    ("_NSProgressFileAnimationImageOriginalRectKey", "NSProgressFileAnimationImageOriginalRectKey"),
    ("_NSProgressFileIconKey", "NSProgressFileIconKey"),
    ("_NSProgressFileOperationKindDownloading", "NSProgressFileOperationKindDownloading"),
    ("_NSCharacterEncodingDocumentOption", "CharacterEncoding"),
    ("_NSDocumentTypeDocumentOption", "DocumentType"),
    ("_NSDeviceSize", "NSDeviceSize"),
    ("_NSLocalizedDescriptionKey", "NSLocalizedDescription"),
    ("_NSCocoaErrorDomain", "NSCocoaErrorDomain"),
    ("_NSPOSIXErrorDomain", "NSPOSIXErrorDomain"),
    ("_NSInternalInconsistencyException", "NSInternalInconsistencyException"),
    ("_NSInvalidArgumentException", "NSInvalidArgumentException"),
    ("_NSGenericException", "NSGenericException"),
    ("_NSURLIsExcludedFromBackupKey", "NSURLIsExcludedFromBackupKey"),
    ("_NSURLIsDirectoryKey", "NSURLIsDirectoryKey"),
    ("_NSURLIsRegularFileKey", "NSURLIsRegularFileKey"),
    ("_NSURLFileSizeKey", "NSURLFileSizeKey"),
    ("_NSURLNameKey", "NSURLNameKey"),
    ("_NSURLContentModificationDateKey", "NSURLContentModificationDateKey"),
    ("_NSURLCreationDateKey", "NSURLCreationDateKey"),
    ("_NSKeyValueChangeKindKey", "kind"),
    ("_NSKeyValueChangeNewKey", "new"),
    ("_NSKeyValueChangeOldKey", "old"),
    ("_NSKeyValueChangeIndexesKey", "indexes"),
    ("_NSKeyValueChangeNotificationIsPriorKey", "notificationIsPrior"),
    ("_NSUserActivityTypeBrowsingWeb", "NSUserActivityTypeBrowsingWeb"),
];

const NUM_CONSTS: usize = FOUNDATION_STRING_CONSTS.len();
static CONST_SLOTS: [AtomicUsize; NUM_CONSTS] = [const { AtomicUsize::new(0) }; NUM_CONSTS];
static CONST_INIT: OnceLock<()> = OnceLock::new();

fn ensure_string_constants() {
    CONST_INIT.get_or_init(|| {
        for (i, &(_, val)) in FOUNDATION_STRING_CONSTS.iter().enumerate() {
            let ptr = pin_immortal(nsstring_from_str(val)) as usize;
            CONST_SLOTS[i].store(ptr, Ordering::Release);
        }
    });
}

/// The numbers in a text such as `{{1, 2}, {3, 4}}`.
fn numbers<const N: usize>(s: *mut c_void) -> [f64; N] {
    let s = crate::support::string(s).unwrap_or_default();
    let mut all = s.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))).filter_map(|n| n.parse::<f64>().ok());
    std::array::from_fn(|_| all.next().unwrap_or(0.0))
}
extern "C" fn ns_point_from_string(s: *mut c_void) -> NSPoint {
    let [x, y] = numbers(s);
    NSPoint { x, y }
}
extern "C" fn ns_size_from_string(s: *mut c_void) -> NSSize {
    let [width, height] = numbers(s);
    NSSize { width, height }
}
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct NSRange {
    location: usize,
    length: usize,
}
extern "C" fn ns_range_from_string(s: *mut c_void) -> NSRange {
    let [a, b] = numbers(s);
    NSRange { location: a as usize, length: b as usize }
}
extern "C" fn ns_string_from_range(r: NSRange) -> *mut c_void {
    crate::support::text(&format!("{{{}, {}}}", r.location, r.length))
}
extern "C" fn ns_union_range(a: NSRange, b: NSRange) -> NSRange {
    let from = a.location.min(b.location);
    let to = a.location.wrapping_add(a.length).max(b.location.wrapping_add(b.length));
    NSRange { location: from, length: to.wrapping_sub(from) }
}
/// Whether the pointer is in a rectangle: the edge at the top, where y is largest unless the view
/// is flipped, is in it, and the one at the foot is not.
extern "C" fn ns_mouse_in_rect(p: NSPoint, r: NSRect, flipped: bool) -> bool {
    let (left, foot) = (r.origin.x, r.origin.y);
    let (right, top) = (left + r.size.width, foot + r.size.height);
    let tall = if flipped { p.y >= foot && p.y < top } else { p.y > foot && p.y <= top };
    p.x >= left && p.x < right && tall
}
/// Moves each edge to a whole number as its option says: inwards, outwards or to the nearest.
extern "C" fn ns_integral_rect_with_options(r: NSRect, options: u64) -> NSRect {
    const INWARD: u64 = 0;
    const OUTWARD: u64 = 8;
    const NEAREST: u64 = 16;
    const FLIPPED: u64 = 1 << 63;
    let is = |edge: u64, how: u64| options & 1 << (edge + how) != 0;
    // Edges: least x, least y, largest x, largest y; and the width and height.
    let one = |low: f64, size: f64, e: u64, whole: u64, up: bool| {
        let round = |v: f64, edge: u64, is_low: bool| {
            if is(edge, INWARD) {
                Some(if is_low { v.ceil() } else { v.floor() })
            } else if is(edge, OUTWARD) {
                Some(if is_low { v.floor() } else { v.ceil() })
            } else if is(edge, NEAREST) {
                Some(if up { (v - 0.5).ceil() } else { (v + 0.5).floor() })
            } else {
                None
            }
        };
        let (a, b) = (round(low, e, true), round(low + size, e + 2, false));
        let length = if is(whole, INWARD) { size.floor() } else if is(whole, OUTWARD) { size.ceil() } else { size.round() };
        match (a, b) {
            (Some(a), Some(b)) => (a, (b - a).max(0.0)),
            (Some(a), None) => (a, length),
            (None, Some(b)) => (b - length, length),
            (None, None) => (low, size),
        }
    };
    let (x, width) = one(r.origin.x, r.size.width, 0, 4, false);
    let (y, height) = one(r.origin.y, r.size.height, 1, 5, options & FLIPPED != 0);
    NSRect::new(x, y, width, height)
}

pub fn register_geometry_and_constants(syms: &mut HashMap<&'static str, usize>) {
    ensure_string_constants();
    for (i, &(sym, _)) in FOUNDATION_STRING_CONSTS.iter().enumerate() {
        syms.insert(sym, (&CONST_SLOTS[i] as *const AtomicUsize) as usize);
    }

    let geom_entries: &[(&'static str, usize)] = &[
        ("_NSEqualRects", ns_equal_rects as *const () as usize),
        ("_NSEqualSizes", ns_equal_sizes as *const () as usize),
        ("_NSEqualPoints", ns_equal_points as *const () as usize),
        ("_NSContainsRect", ns_contains_rect as *const () as usize),
        ("_NSIsEmptyRect", ns_is_empty_rect as *const () as usize),
        ("_NSOffsetRect", ns_offset_rect as *const () as usize),
        ("_NSIntegralRect", ns_integral_rect as *const () as usize),
        ("_NSUnionRect", ns_union_rect as *const () as usize),
        ("_NSIntersectionRect", ns_intersection_rect as *const () as usize),
        ("_NSPointFromString", ns_point_from_string as *const () as usize),
        ("_NSSizeFromString", ns_size_from_string as *const () as usize),
        ("_NSRangeFromString", ns_range_from_string as *const () as usize),
        ("_NSStringFromRange", ns_string_from_range as *const () as usize),
        ("_NSUnionRange", ns_union_range as *const () as usize),
        ("_NSMouseInRect", ns_mouse_in_rect as *const () as usize),
        ("_NSIntegralRectWithOptions", ns_integral_rect_with_options as *const () as usize),
        ("_NSPointInRect", ns_point_in_rect as *const () as usize),
        ("_NSStringFromRect", ns_string_from_rect as *const () as usize),
        ("_NSStringFromSize", ns_string_from_size as *const () as usize),
        ("_NSStringFromPoint", ns_string_from_point as *const () as usize),
        ("_NSEdgeInsetsZero", (&NS_EDGE_INSETS_ZERO as *const NSEdgeInsets) as usize),
        (
            "_NSDirectionalEdgeInsetsZero",
            (&NS_DIRECTIONAL_EDGE_INSETS_ZERO as *const NSDirectionalEdgeInsets) as usize,
        ),
        ("_NSEdgeInsetsEqual", ns_edge_insets_equal as *const () as usize),
    ];
    for &(k, v) in geom_entries {
        syms.insert(k, v);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_and_ranges_go_both_ways() {
        crate::init_foundation_classes();
        let t = crate::support::text;
        assert_eq!((ns_point_from_string(t("{1.5, -2}")).x, ns_size_from_string(t("{3, 4e1}")).height), (1.5, 40.0));
        let r = NSRange { location: 3, length: 4 };
        assert_eq!(ns_range_from_string(ns_string_from_range(r)), r);
        assert_eq!(ns_union_range(r, NSRange { location: 5, length: 9 }), NSRange { location: 3, length: 11 });
    }

    #[test]
    fn edges_go_where_they_are_told() {
        let r = NSRect::new(0.4, 0.6, 2.0, 2.0);
        const ALL_IN: u64 = 0xf;
        assert_eq!(ns_integral_rect_with_options(r, ALL_IN), NSRect::new(1.0, 1.0, 1.0, 1.0));
        assert_eq!(ns_integral_rect_with_options(r, ALL_IN << 8), NSRect::new(0.0, 0.0, 3.0, 3.0));
        assert_eq!(ns_integral_rect_with_options(r, ALL_IN << 16), NSRect::new(0.0, 1.0, 2.0, 2.0));
        let (r, p) = (NSRect::new(0.0, 0.0, 10.0, 10.0), |x, y| NSPoint { x, y });
        assert_eq!((ns_mouse_in_rect(p(5.0, 10.0), r, false), ns_mouse_in_rect(p(5.0, 0.0), r, false)), (true, false));
        assert_eq!((ns_mouse_in_rect(p(5.0, 10.0), r, true), ns_mouse_in_rect(p(5.0, 0.0), r, true)), (false, true));
    }
}
