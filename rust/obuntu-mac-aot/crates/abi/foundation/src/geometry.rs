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
