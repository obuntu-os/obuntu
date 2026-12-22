//! Foundation.framework. Classes are Objective-C classes defined here; the toll-free
//! ones are the CoreFoundation objects with their `isa` set to the matching class.

mod archive;
mod collections;
mod extra;
pub(crate) mod files;
mod forward;
mod host;
mod indexset;
mod xpc_ns;
mod runtime;
mod string;
pub(crate) mod support;
mod text;
mod url;
mod values;

use super::corefoundation::cf::{self, bridge};
use super::objc;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, Once};

pub fn ensure() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        string::register();
        collections::register();
        indexset::register();
        values::register();
        files::register();
        runtime::register();
        runtime::install_exit_trace();
        text::register();
        url::register();
        extra::register();
        forward::register();
        xpc_ns::register();
        host::register();
        super::javascriptcore::register();
        install_bridge();
    });
}

fn install_bridge() {
    let c = objc::class_by_name;
    cf::set_toll_free_class(cf::TYPE_STRING, c("NSString"), c("NSMutableString"));
    cf::set_toll_free_class(cf::TYPE_ARRAY, c("NSArray"), c("NSMutableArray"));
    cf::set_toll_free_class(cf::TYPE_DICTIONARY, c("NSDictionary"), c("NSMutableDictionary"));
    cf::set_toll_free_class(cf::TYPE_SET, c("NSSet"), c("NSMutableSet"));
    cf::set_toll_free_class(cf::TYPE_NUMBER, c("NSNumber"), 0);
    cf::set_toll_free_class(cf::TYPE_BOOLEAN, c("NSNumber"), 0);
    cf::set_toll_free_class(cf::TYPE_DATA, c("NSData"), c("NSMutableData"));
    cf::set_toll_free_class(cf::TYPE_DATE, c("NSDate"), 0);
    cf::set_toll_free_class(cf::TYPE_URL, c("NSURL"), 0);
    cf::set_toll_free_class(cf::TYPE_ERROR, c("NSError"), 0);
    cf::set_toll_free_class(cf::TYPE_UUID, c("NSUUID"), 0);
    cf::set_toll_free_class(cf::TYPE_LOCALE, c("NSLocale"), 0);
    cf::set_toll_free_class(cf::TYPE_TIMEZONE, c("NSTimeZone"), 0);
    cf::set_toll_free_class(cf::TYPE_BUNDLE, c("NSBundle"), 0);
    cf::set_toll_free_class(cf::TYPE_NULL, c("NSNull"), 0);
    cf::set_toll_free_class(cf::TYPE_RUNLOOP, c("NSRunLoop"), 0);
    cf::set_toll_free_class(cf::TYPE_RL_TIMER, c("NSTimer"), 0);
    let nso = c("NSObject");
    if nso != 0 {
        objc::add_method(nso, "className", nso_inst_class_name as u64, "@@:", false);
        objc::add_method(nso, "className", nso_cls_class_name as u64, "@@:", true);
        objc::add_method(nso, "performSelector:withObject:afterDelay:", nso_perform_delay as u64, "v@::@d", false);
        objc::add_method(nso, "performSelector:withObject:afterDelay:inModes:", nso_perform_delay_modes as u64, "v@::@d@", false);
        objc::add_method(nso, "performSelectorOnMainThread:withObject:waitUntilDone:", nso_perform_main as u64, "v@::@B", false);
        objc::add_method(nso, "performSelectorOnMainThread:withObject:waitUntilDone:modes:", nso_perform_main_modes as u64, "v@::@B@", false);
        objc::add_method(nso, "performSelectorInBackground:withObject:", nso_perform_bg as u64, "v@::@", false);
        objc::add_method(nso, "cancelPreviousPerformRequestsWithTarget:", nso_cancel_target as u64, "v@:@", true);
        objc::add_method(nso, "cancelPreviousPerformRequestsWithTarget:selector:object:", nso_cancel_target_sel as u64, "v@:@:@", true);
    }
}
static PERFORM_GEN: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<u64, u64>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

struct DelayedPerform {
    target: u64,
    sel: u64,
    arg: u64,
    gen_id: u64,
    done: Option<std::sync::Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>>,
}
extern "C" fn run_delayed_perform(ctx: *mut std::ffi::c_void) {
    let dp = unsafe { Box::from_raw(ctx as *mut DelayedPerform) };
    let cur = PERFORM_GEN.lock().unwrap_or_else(|e| e.into_inner()).get(&dp.target).copied().unwrap_or(0);
    if cur <= dp.gen_id && dp.target != 0 && dp.sel != 0 {
        let pool = objc::pool_push_token();
        let _ = unsafe { objc::msg_send_sel(dp.target, dp.sel, &[dp.arg]) };
        objc::pool_pop_token(pool);
    }
    if dp.arg != 0 { objc::release_object(dp.arg); }
    if dp.target != 0 { objc::release_object(dp.target); }
    if let Some(done) = dp.done {
        let mut g = done.0.lock().unwrap_or_else(|e| e.into_inner());
        *g = true;
        done.1.notify_all();
    }
}
fn schedule_perform_on_main(
    target: u64,
    sel: u64,
    arg: u64,
    delay_secs: f64,
    done: Option<std::sync::Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>>,
) {
    if target == 0 || sel == 0 {
        if let Some(d) = done {
            let mut g = d.0.lock().unwrap_or_else(|e| e.into_inner());
            *g = true;
            d.1.notify_all();
        }
        return;
    }
    objc::retain_object(target);
    if arg != 0 { objc::retain_object(arg); }
    let gen_id = PERFORM_GEN.lock().unwrap_or_else(|e| e.into_inner()).get(&target).copied().unwrap_or(0);
    let dp = Box::into_raw(Box::new(DelayedPerform { target, sel, arg, gen_id, done })) as usize;
    let enqueue = move || {
        if let Some(q) = crate::frameworks::dispatch::resolve("__dispatch_main_q") {
            crate::frameworks::dispatch::async_raw(q as *mut std::ffi::c_void, run_delayed_perform as usize, dp);
        } else {
            run_delayed_perform(dp as *mut std::ffi::c_void);
        }
    };
    if delay_secs <= 0.0 {
        enqueue();
    } else {
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs_f64(delay_secs.min(3600.0)));
            enqueue();
        });
    }
}
unsafe extern "C" fn nso_perform_delay(this: u64, _: u64, sel: u64, arg: u64, delay: f64) {
    schedule_perform_on_main(this, sel, arg, delay, None);
}
unsafe extern "C" fn nso_perform_delay_modes(this: u64, _: u64, sel: u64, arg: u64, delay: f64, _modes: u64) {
    schedule_perform_on_main(this, sel, arg, delay, None);
}
unsafe extern "C" fn nso_perform_main(this: u64, _: u64, sel: u64, arg: u64, wait: u8) {
    if wait != 0 {
        if crate::frameworks::dispatch::on_main_thread() {
            if this != 0 && sel != 0 {
                let _ = objc::msg_send_sel(this, sel, &[arg]);
            }
            return;
        }
        let done = std::sync::Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
        schedule_perform_on_main(this, sel, arg, 0.0, Some(done.clone()));
        let mut g = done.0.lock().unwrap_or_else(|e| e.into_inner());
        while !*g {
            g = done.1.wait(g).unwrap_or_else(|e| e.into_inner());
        }
        return;
    }
    schedule_perform_on_main(this, sel, arg, 0.0, None);
}
unsafe extern "C" fn nso_perform_main_modes(this: u64, _: u64, sel: u64, arg: u64, wait: u8, _modes: u64) {
    nso_perform_main(this, 0, sel, arg, wait);
}
unsafe extern "C" fn nso_perform_bg(this: u64, _: u64, sel: u64, arg: u64) {
    if this == 0 || sel == 0 { return; }
    objc::retain_object(this);
    if arg != 0 { objc::retain_object(arg); }
    std::thread::spawn(move || {
        crate::frameworks::tsd::ensure();
        let pool = objc::pool_push_token();
        let _ = objc::msg_send_sel(this, sel, &[arg]);
        objc::pool_pop_token(pool);
        if arg != 0 { objc::release_object(arg); }
        objc::release_object(this);
    });
}
unsafe extern "C" fn nso_cancel_target(_cls: u64, _: u64, target: u64) {
    let mut g = PERFORM_GEN.lock().unwrap_or_else(|e| e.into_inner());
    let e = g.entry(target).or_insert(0);
    *e = e.wrapping_add(1);
}
unsafe extern "C" fn nso_cancel_target_sel(cls: u64, _: u64, target: u64, _sel: u64, _arg: u64) {
    nso_cancel_target(cls, 0, target);
}
unsafe extern "C" fn nso_inst_class_name(this: u64, _: u64) -> u64 {
    files::NSStringFromClass(objc::object_get_class(this))
}
unsafe extern "C" fn nso_cls_class_name(cls: u64, _: u64) -> u64 {
    files::NSStringFromClass(cls)
}

pub fn make_forward_invocation(obj: u64, sel: u64, args: &[u64]) -> u64 {
    ensure();
    forward::make_forward_invocation(obj, sel, args)
}
pub fn invocation_return(inv: u64) -> u64 {
    forward::invocation_return(inv)
}

pub fn resolve(name: &str) -> Option<u64> {
    ensure();
    if name == "___CFConstantStringClassReference" || name == "____CFConstantStringClassReference" {
        let c = objc::class_by_name("NSConstantString");
        return (c != 0).then_some(c);
    }
    if let Some(n) = name.strip_prefix("_OBJC_CLASS_$_") {
        let c = objc::class_by_name(n);
        return (c != 0).then_some(c);
    }
    if let Some(n) = name.strip_prefix("_OBJC_METACLASS_$_") {
        let c = objc::class_by_name(n);
        return (c != 0).then_some(objc::class_metaclass(c));
    }
    if let Some(fp) = function(name) {
        return Some(fp);
    }
    if let Some(bits) = float_constant(name) {
        return Some(bits);
    }
    if let Some(text) = constant_text(name) {
        return Some(string_cell(name, text));
    }
    None
}

fn ns_zero_rect() -> u64 {
    static Z: [f64; 4] = [0.0; 4];
    Z.as_ptr() as u64
}
#[repr(C)]
#[derive(Clone, Copy)]
struct NsRange { loc: u64, len: u64 }
unsafe extern "C" fn ns_intersection_range(a: NsRange, b: NsRange) -> NsRange {
    let a_end = a.loc.saturating_add(a.len);
    let b_end = b.loc.saturating_add(b.len);
    let start = a.loc.max(b.loc);
    let end = a_end.min(b_end);
    if end > start { NsRange { loc: start, len: end - start } } else { NsRange { loc: 0, len: 0 } }
}
unsafe extern "C" fn ns_union_range(a: NsRange, b: NsRange) -> NsRange {
    if a.len == 0 { return b; }
    if b.len == 0 { return a; }
    let start = a.loc.min(b.loc);
    let end = a.loc.saturating_add(a.len).max(b.loc.saturating_add(b.len));
    NsRange { loc: start, len: end.saturating_sub(start) }
}
#[repr(C)]
#[derive(Clone, Copy)]
struct NsEdgeInsets { top: f64, left: f64, bottom: f64, right: f64 }
unsafe extern "C" fn ns_edge_insets_equal(a: NsEdgeInsets, b: NsEdgeInsets) -> u8 {
    u8::from(a.top == b.top && a.left == b.left && a.bottom == b.bottom && a.right == b.right)
}
#[repr(C)]
#[derive(Clone, Copy)]
struct NsRect { x: f64, y: f64, w: f64, h: f64 }
unsafe extern "C" fn ns_integral_rect_with_options(r: NsRect, opts: u64) -> NsRect {
    if r.w <= 0.0 || r.h <= 0.0 {
        return NsRect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 };
    }
    let align_nearest = (opts & (1 << 16)) != 0;
    let (x0, y0, x1, y1) = if align_nearest {
        (r.x.round(), r.y.round(), (r.x + r.w).round(), (r.y + r.h).round())
    } else {
        (r.x.floor(), r.y.floor(), (r.x + r.w).ceil(), (r.y + r.h).ceil())
    };
    NsRect { x: x0, y: y0, w: (x1 - x0).max(0.0), h: (y1 - y0).max(0.0) }
}
unsafe extern "C" fn ns_is_empty_rect(r: *const f64) -> u8 {
    if r.is_null() {
        return 1;
    }
    let (w, h) = unsafe { (*r.add(2), *r.add(3)) };
    u8::from(!(w > 0.0 && h > 0.0))
}
unsafe extern "C" fn ns_rect_from_string(out: *mut f64, s: u64) {
    if out.is_null() {
        return;
    }
    let text = bridge::str_text(s as _).unwrap_or_default();
    let nums: Vec<f64> = text
        .split(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))
        .filter(|p| !p.is_empty())
        .filter_map(|p| p.parse().ok())
        .collect();
    let v = |i: usize| nums.get(i).copied().unwrap_or(0.0);
    unsafe {
        *out = v(0);
        *out.add(1) = v(1);
        *out.add(2) = v(2);
        *out.add(3) = v(3);
    }
}

fn function(name: &str) -> Option<u64> {
    Some(match name {
        "_NSLog" => files::NSLog as u64,
        "_NSLogv" => files::NSLogv as u64,
        "_NSHomeDirectory" => files::NSHomeDirectory as u64,
        "_NSHomeDirectoryForUser" => files::NSHomeDirectoryForUser as u64,
        "_NSTemporaryDirectory" => files::NSTemporaryDirectory as u64,
        "_NSUserName" => files::NSUserName as u64,
        "_NSFullUserName" => files::NSFullUserName as u64,
        "_NSSearchPathForDirectoriesInDomains" => files::NSSearchPathForDirectoriesInDomains as u64,
        "_NSStringFromClass" => files::NSStringFromClass as u64,
        "_NSStringFromSelector" => files::NSStringFromSelector as u64,
        "_NSClassFromString" => files::NSClassFromString as u64,
        "_NSSelectorFromString" => files::NSSelectorFromString as u64,
        "_NSStringFromProtocol" => files::NSStringFromClass as u64,
        "_NSStringFromRange" => files::NSStringFromRange as u64,
        "_NSIsEmptyRect" => ns_is_empty_rect as u64,
        "_NSRectFromString" => ns_rect_from_string as u64,
        "_NSZeroRect" => ns_zero_rect(),
        "_NSEdgeInsetsZero" | "_NSDirectionalEdgeInsetsZero" => ns_zero_rect(),
        "_NSEdgeInsetsEqual" => ns_edge_insets_equal as u64,
        "_NSIntegralRectWithOptions" => ns_integral_rect_with_options as u64,
        "_NSIntersectionRange" => ns_intersection_range as u64,
        "_NSUnionRange" => ns_union_range as u64,
        "_NSSetUncaughtExceptionHandler" => files::NSSetUncaughtExceptionHandler as u64,
        "_NSGetUncaughtExceptionHandler" => files::NSGetUncaughtExceptionHandler as u64,
        "___NSArray0__struct" | "__NSArray0__struct" => empty_collection(true),
        "___NSDictionary0__struct" | "__NSDictionary0__struct" => empty_collection(false),
        "___NSArray0__" => {
            static CELL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let _ = CELL.compare_exchange(0, empty_collection(true), std::sync::atomic::Ordering::Release, std::sync::atomic::Ordering::Relaxed);
            &CELL as *const std::sync::atomic::AtomicU64 as u64
        }
        "___NSDictionary0__" => {
            static CELL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let _ = CELL.compare_exchange(0, empty_collection(false), std::sync::atomic::Ordering::Release, std::sync::atomic::Ordering::Relaxed);
            &CELL as *const std::sync::atomic::AtomicU64 as u64
        }
        _ => return None,
    })
}

fn constant_text(name: &str) -> Option<&'static str> {
    Some(match name {
        "_NSFileType" => "NSFileType",
        "_NSFileTypeDirectory" => "NSFileTypeDirectory",
        "_NSFileTypeRegular" => "NSFileTypeRegular",
        "_NSFileTypeSymbolicLink" => "NSFileTypeSymbolicLink",
        "_NSFileTypeSocket" => "NSFileTypeSocket",
        "_NSFileTypeCharacterSpecial" => "NSFileTypeCharacterSpecial",
        "_NSFileTypeBlockSpecial" => "NSFileTypeBlockSpecial",
        "_NSFileTypeUnknown" => "NSFileTypeUnknown",
        "_NSFileSize" => "NSFileSize",
        "_NSFileModificationDate" => "NSFileModificationDate",
        "_NSFileCreationDate" => "NSFileCreationDate",
        "_NSFilePosixPermissions" => "NSFilePosixPermissions",
        "_NSFileOwnerAccountID" => "NSFileOwnerAccountID",
        "_NSFileOwnerAccountName" => "NSFileOwnerAccountName",
        "_NSFileGroupOwnerAccountID" => "NSFileGroupOwnerAccountID",
        "_NSFileGroupOwnerAccountName" => "NSFileGroupOwnerAccountName",
        "_NSFileSystemFileNumber" => "NSFileSystemFileNumber",
        "_NSFileSystemNumber" => "NSFileSystemNumber",
        "_NSFileExtensionHidden" => "NSFileExtensionHidden",
        "_NSFileSystemSize" => "NSFileSystemSize",
        "_NSFileSystemFreeSize" => "NSFileSystemFreeSize",
        "_NSFileSystemNodes" => "NSFileSystemNodes",
        "_NSFileSystemFreeNodes" => "NSFileSystemFreeNodes",
        "_NSCocoaErrorDomain" => "NSCocoaErrorDomain",
        "_NSPOSIXErrorDomain" => "NSPOSIXErrorDomain",
        "_NSOSStatusErrorDomain" => "NSOSStatusErrorDomain",
        "_NSMachErrorDomain" => "NSMachErrorDomain",
        "_NSURLErrorDomain" => "NSURLErrorDomain",
        "_NSUnderlyingErrorKey" => "NSUnderlyingError",
        "_NSLocalizedDescriptionKey" => "NSLocalizedDescription",
        "_NSLocalizedFailureReasonErrorKey" => "NSLocalizedFailureReason",
        "_NSLocalizedRecoverySuggestionErrorKey" => "NSLocalizedRecoverySuggestion",
        "_NSLocalizedRecoveryOptionsErrorKey" => "NSLocalizedRecoveryOptions",
        "_NSRecoveryAttempterErrorKey" => "NSRecoveryAttempter",
        "_NSHelpAnchorErrorKey" => "NSHelpAnchor",
        "_NSDebugDescriptionErrorKey" => "NSDebugDescription",
        "_NSStringEncodingErrorKey" => "NSStringEncoding",
        "_NSURLErrorFailingURLErrorKey" => "NSURL",
        "_NSURLErrorFailingURLStringErrorKey" => "NSErrorFailingURLStringKey",
        "_NSLocaleLanguageCode" => "kCFLocaleLanguageCode",
        "_NSLocaleCountryCode" => "kCFLocaleCountryCode",
        "_NSLocaleIdentifier" => "kCFLocaleIdentifier",
        "_NSLocaleScriptCode" => "kCFLocaleScriptCode",
        "_NSLocaleVariantCode" => "kCFLocaleVariantCode",
        "_NSLocaleCalendar" => "kCFLocaleCalendar",
        "_NSDefaultRunLoopMode" => "kCFRunLoopDefaultMode",
        "_NSRunLoopCommonModes" => "kCFRunLoopCommonModes",
        "_NSGregorianCalendar" => "gregorian",
        "_NSCalendarIdentifierGregorian" => "gregorian",
        "_NSCurrentLocaleDidChangeNotification" => "NSCurrentLocaleDidChangeNotification",
        "_NSSystemTimeZoneDidChangeNotification" => "NSSystemTimeZoneDidChangeNotification",
        "_NSThreadWillExitNotification" => "NSThreadWillExitNotification",
        "_NSURLIsDirectoryKey" => "NSURLIsDirectoryKey",
        "_NSURLIsRegularFileKey" => "NSURLIsRegularFileKey",
        "_NSURLIsSymbolicLinkKey" => "NSURLIsSymbolicLinkKey",
        "_NSURLIsAliasFileKey" => "NSURLIsAliasFileKey",
        "_NSURLIsHiddenKey" => "NSURLIsHiddenKey",
        "_NSURLIsReadableKey" => "NSURLIsReadableKey",
        "_NSURLIsWritableKey" => "NSURLIsWritableKey",
        "_NSURLIsExecutableKey" => "NSURLIsExecutableKey",
        "_NSURLIsPackageKey" => "NSURLIsPackageKey",
        "_NSURLCanonicalPathKey" => "NSURLCanonicalPathKey",
        "_NSURLContentAccessDateKey" => "NSURLContentAccessDateKey",
        "_NSURLContentTypeKey" => "NSURLContentTypeKey",
        "_NSURLTypeIdentifierKey" => "NSURLTypeIdentifierKey",
        "_NSURLEffectiveIconKey" => "NSURLEffectiveIconKey",
        "_NSURLFileSizeKey" => "NSURLFileSizeKey",
        "_NSURLFileScheme" => "file",
        "_NSURLFileProtectionKey" => "NSURLFileProtectionKey",
        "_NSURLFileProtectionComplete" => "NSURLFileProtectionComplete",
        "_NSURLFileProtectionCompleteUnlessOpen" => "NSURLFileProtectionCompleteUnlessOpen",
        "_NSURLNameKey" => "NSURLNameKey",
        "_NSURLLocalizedNameKey" => "NSURLLocalizedNameKey",
        "_NSURLVolumeIsLocalKey" => "NSURLVolumeIsLocalKey",
        "_NSURLVolumeIsRemovableKey" => "NSURLVolumeIsRemovableKey",
        "_NSURLVolumeIsEjectableKey" => "NSURLVolumeIsEjectableKey",
        "_NSURLVolumeIsInternalKey" => "NSURLVolumeIsInternalKey",
        "_NSURLVolumeIsBrowsableKey" => "NSURLVolumeIsBrowsableKey",
        "_NSURLVolumeLocalizedNameKey" => "NSURLVolumeLocalizedNameKey",
        "_NSURLVolumeNameKey" => "NSURLVolumeNameKey",
        "_NSURLVolumeURLKey" => "NSURLVolumeURLKey",
        "_NSURLContentModificationDateKey" => "NSURLContentModificationDateKey",
        "_NSURLCreationDateKey" => "NSURLCreationDateKey",
        "_NSURLErrorNetworkUnavailableReasonKey" => "NSURLErrorNetworkUnavailableReasonKey",
        "_NSURLAuthenticationMethodServerTrust" => "NSURLAuthenticationMethodServerTrust",
        "_NSProgressFileOperationKindKey" => "NSProgressFileOperationKindKey",
        "_NSProgressFileURLKey" => "NSProgressFileURLKey",
        "_NSStreamDataWrittenToMemoryStreamKey" => "NSStreamDataWrittenToMemoryStreamKey",
        "_NSStreamNetworkServiceType" => "NSStreamNetworkServiceType",
        "_NSItemProviderErrorDomain" => "NSItemProviderErrorDomain",
        "_NSIsNilTransformerName" => "NSIsNil",
        "_NSIsNotNilTransformerName" => "NSIsNotNil",
        "_NSNegateBooleanTransformerName" => "NSNegateBoolean",
        "_NSObservedKeyPathKey" => "NSObservedKeyPath",
        "_NSObservedObjectKey" => "NSObservedObject",
        "_NSOptionsKey" => "NSOptions",
        "_NSInlinePresentationIntentAttributeName" => "NSInlinePresentationIntent",
        "_NSCalendarDayChangedNotification" => "NSCalendarDayChangedNotification",
        "_NSFileProtectionKey" => "NSFileProtectionKey",
        "_NSFileType" => "NSFileType",
        "_NSDebugDescriptionErrorKey" => "NSDebugDescription",
        "_kCVPixelBufferCGBitmapContextCompatibilityKey" => "CGBitmapContextCompatibility",
        "_kCVPixelBufferCGImageCompatibilityKey" => "CGImageCompatibility",
        "_kSecTransformInputAttributeName" => "INPUT",
        "_kSecTransformOutputAttributeName" => "OUTPUT",
        "_kCTFontFeatureSelectorDefaultKey" => "CTFeatureSelectorDefault",
        "_kCTFontFeatureSelectorIdentifierKey" => "CTFeatureSelectorIdentifier",
        "_kCTFontFeatureSelectorNameKey" => "CTFeatureSelectorName",
        "_kCTFontFeatureSettingsAttribute" => "CTFontFeatureSettings",
        "_kCTFontFeatureTypeExclusiveKey" => "CTFeatureTypeExclusive",
        "_kCTFontFeatureTypeIdentifierKey" => "CTFeatureTypeIdentifier",
        "_kCTFontFeatureTypeNameKey" => "CTFeatureTypeName",
        "_kCTFontFeatureTypeSelectorsKey" => "CTFeatureTypeSelectors",
        "_kCTFontPriorityAttribute" => "CTFontPriority",
        "_kCTFontStyleNameKey" => "NSFontStyleName",
        "_kCTFontURLAttribute" => "NSCTFontFileURLAttribute",
        "_kCAAlignmentLeft" => "left",
        "_kCAAlignmentRight" => "right",
        "_kCAAlignmentCenter" => "center",
        "_kCAAlignmentJustified" => "justified",
        "_kCAAlignmentNatural" => "natural",
        "_kCAAnimationDiscrete" => "discrete",
        "_kCAAnimationLinear" => "linear",
        "_kCAAnimationPaced" => "paced",
        "_kCAAnimationCubic" => "cubic",
        "_kCACornerCurveCircular" => "circular",
        "_kCACornerCurveContinuous" => "continuous",
        "_kCAFillModeForwards" => "forwards",
        "_kCAFillModeBackwards" => "backwards",
        "_kCAFillModeBoth" => "both",
        "_kCAFillModeRemoved" => "removed",
        "_kCAFillRuleEvenOdd" => "even-odd",
        "_kCAFillRuleNonZero" => "non-zero",
        "_kCALineCapButt" => "butt",
        "_kCALineCapRound" => "round",
        "_kCALineCapSquare" => "square",
        "_kCALineJoinMiter" => "miter",
        "_kCALineJoinRound" => "round",
        "_kCALineJoinBevel" => "bevel",
        "_kCAMediaTimingFunctionLinear" => "linear",
        "_kCAMediaTimingFunctionEaseIn" => "easeIn",
        "_kCAMediaTimingFunctionEaseOut" => "easeOut",
        "_kCAMediaTimingFunctionEaseInEaseOut" => "easeInEaseOut",
        "_kCAMediaTimingFunctionDefault" => "default",
        "_kCFHTTPVersion1_0" => "HTTP/1.0",
        "_kCFHTTPVersion1_1" => "HTTP/1.1",
        "_kCFStreamPropertyShouldCloseNativeSocket" => "kCFStreamPropertyShouldCloseNativeSocket",
        "_kCFStreamPropertySocketNativeHandle" => "kCFStreamPropertySocketNativeHandle",
        "_kCFStreamPropertySOCKSProxy" => "kCFStreamPropertySOCKSProxy",
        "_kCFStreamPropertySSLContext" => "kCFStreamPropertySSLContext",
        "_kCFStreamPropertySSLPeerTrust" => "kCFStreamPropertySSLPeerTrust",
        "_kCFStreamSocketSecurityLevelNegotiatedSSL" => "kCFStreamSocketSecurityLevelNegotiatedSSL",
        "_kCFStreamSSLCertificates" => "kCFStreamSSLCertificates",
        "_kCFStreamSSLLevel" => "kCFStreamSSLLevel",
        "_kCFStreamSSLValidatesCertificateChain" => "kCFStreamSSLValidatesCertificateChain",
        "_kCGImagePropertyDPIHeight" => "DPIHeight",
        "_kCGImagePropertyDPIWidth" => "DPIWidth",
        "_kCGImagePropertyOrientation" => "Orientation",
        "_kCGImagePropertyPNGDictionary" => "{PNG}",
        "_kCGImagePropertyPNGGamma" => "Gamma",
        "_kCGImagePropertyTIFFCompression" => "Compression",
        "_kCGImagePropertyTIFFDictionary" => "{TIFF}",
        "_kNWErrorDomainPOSIX" => "POSIXErrorDomain",
        "_kSecAttrKeyClassPublic" => "0",
        "_kSecAttrKeyClassPrivate" => "1",
        "_kSecAttrKeyClassSymmetric" => "2",
        "_kSecDigestSHA1" => "SHA1",
        "_kSecDigestSHA2" => "SHA2",
        "_NSAboutPanelOptionCredits" => "Credits",
        "_NSAppearanceNameAccessibilityHighContrastVibrantDark" => "NSAppearanceNameAccessibilityHighContrastVibrantDark",
        "_NSAppearanceNameAccessibilityHighContrastVibrantLight" => "NSAppearanceNameAccessibilityHighContrastVibrantLight",
        "_NSKeyedArchiveRootObjectKey" => "root",
        "_NSStreamSocketSecurityLevelNegotiatedSSL" => "NSStreamSocketSecurityLevelNegotiatedSSL",
        "_NSStreamSOCKSProxyHostKey" => "SOCKSProxyHost",
        "_NSHTTPCookieDomain" => "Domain",
        "_NSHTTPCookiePath" => "Path",
        "_NSHTTPCookieName" => "Name",
        "_NSHTTPCookieValue" => "Value",
        "_NSInvalidArgumentException" => "NSInvalidArgumentException",
        "_NSRangeException" => "NSRangeException",
        "_NSInternalInconsistencyException" => "NSInternalInconsistencyException",
        "_NSGenericException" => "NSGenericException",
        "_NSMallocException" => "NSMallocException",
        "_NSUndefinedKeyException" => "NSUnknownKeyException",
        "_NSKeyValueChangeNewKey" => "new",
        "_NSKeyValueChangeOldKey" => "old",
        "_NSKeyValueChangeIndexesKey" => "indexes",
        "_NSKeyValueChangeKindKey" => "kind",
        "_NSKeyValueChangeNotificationIsPriorKey" => "notificationIsPrior",
        "_NSProcessInfoThermalStateDidChangeNotification" => "NSProcessInfoThermalStateDidChangeNotification",
        "_NSURLAuthenticationMethodServerTrust" => "NSURLAuthenticationMethodServerTrust",
        "_NSURLAuthenticationMethodHTTPBasic" => "NSURLAuthenticationMethodHTTPBasic",
        "_NSURLContentTypeKey" => "NSURLContentTypeKey",
        "_NSURLEffectiveIconKey" => "NSURLEffectiveIconKey",
        "_NSURLHasHiddenExtensionKey" => "NSURLHasHiddenExtensionKey",
        "_NSURLIsExcludedFromBackupKey" => "NSURLIsExcludedFromBackupKey",
        "_NSURLLocalizedNameKey" => "NSURLLocalizedNameKey",
        "_NSURLQuarantinePropertiesKey" => "NSURLQuarantinePropertiesKey",
        "_NSURLTagNamesKey" => "NSURLTagNamesKey",
        "_NSUserActivityTypeBrowsingWeb" => "NSUserActivityTypeBrowsingWeb",
        "_NSUserDefaultsDidChangeNotification" => "NSUserDefaultsDidChangeNotification",
        "_NSBundleDidLoadNotification" => "NSBundleDidLoadNotification",
        "_NSBundleResourceRequestLowDiskSpaceNotification" => "NSBundleResourceRequestLowDiskSpaceNotification",
        "_NSFilePathErrorKey" => "NSFilePath",
        "_NSLocalizedFailureErrorKey" => "NSLocalizedFailure",
        "_NSURLErrorKey" => "NSURL",
        "_NSProgressKindFile" => "NSProgressKindFile",
        "_NSProgressFileOperationKindDownloading" => "NSProgressFileOperationKindDownloading",
        "_NSFileProtectionComplete" => "NSFileProtectionComplete",
        "_NSFileProtectionCompleteUnlessOpen" => "NSFileProtectionCompleteUnlessOpen",
        "_NSFileProtectionCompleteUntilFirstUserAuthentication" => "NSFileProtectionCompleteUntilFirstUserAuthentication",
        "_NSFileProtectionNone" => "NSFileProtectionNone",
        "_NSURLFileProtectionKey" => "NSURLFileProtectionKey",
        "_NSURLFileProtectionCompleteUntilFirstUserAuthentication" => "NSURLFileProtectionCompleteUntilFirstUserAuthentication",
        "_NSURLTypeIdentifierKey" => "NSURLTypeIdentifierKey",
        "_NSURLAuthenticationMethodClientCertificate" => "NSURLAuthenticationMethodClientCertificate",
        "_NSURLAuthenticationMethodNTLM" => "NSURLAuthenticationMethodNTLM",
        "_NSURLAuthenticationMethodNegotiate" => "NSURLAuthenticationMethodNegotiate",
        "_NSProcessInfoPowerStateDidChangeNotification" => "NSProcessInfoPowerStateDidChangeNotification",
        "_NSProcessInfoPerformanceProfileDidChangeNotification" => "NSProcessInfoPerformanceProfileDidChangeNotification",
        "_AXPrefersNonBlinkingTextInsertionIndicatorDidChangeNotification" => "AXPrefersNonBlinkingTextInsertionIndicatorDidChangeNotification",
        "_AXAnimatedImagesEnabledDidChangeNotification" => "AXAnimatedImagesEnabledDidChangeNotification",
        "_AXReduceMotionStatusDidChangeNotification" => "AXReduceMotionStatusDidChangeNotification",
        "_AXDifferentiateWithoutColorDidChangeNotification" => "AXDifferentiateWithoutColorDidChangeNotification",
        "_AXIncreaseContrastDidChangeNotification" => "AXIncreaseContrastDidChangeNotification",
        "_AXReduceTransparencyStatusDidChangeNotification" => "AXReduceTransparencyStatusDidChangeNotification",
        "_NSHTTPCookieExpires" => "Expires",
        "_NSHTTPCookieSecure" => "Secure",
        "_NSStreamNetworkServiceTypeBackground" => "kCFStreamNetworkServiceTypeBackground",
        "_NSStreamNetworkServiceTypeVideo" => "kCFStreamNetworkServiceTypeVideo",
        "_NSStreamNetworkServiceTypeVoIP" => "kCFStreamNetworkServiceTypeVoIP",
        "_NSStreamNetworkServiceTypeVoice" => "kCFStreamNetworkServiceTypeVoice",
        "_NSCharacterEncodingDocumentOption" => "CharacterEncoding",
        "_NSDocumentTypeDocumentOption" => "DocumentType",
        "_NSRTFTextDocumentType" => "NSRTF",
        "_NSFontWeightTrait" => "NSCTFontWeightTrait",
        "_NSFontDescriptorSystemDesignDefault" => "NSCTFontUIFontDesignDefault",
        "_NSFontDescriptorSystemDesignMonospaced" => "NSCTFontUIFontDesignMonospaced",
        "_NSFontDescriptorSystemDesignRounded" => "NSCTFontUIFontDesignRounded",
        "_NSFontDescriptorSystemDesignSerif" => "NSCTFontUIFontDesignSerif",
        "_NSScrollViewWillStartLiveScrollNotification" => "NSScrollViewWillStartLiveScrollNotification",
        "_NSTextContentTypeEmailAddress" => "emailAddress",
        "_NSTextContentTypeFamilyName" => "familyName",
        "_NSTextContentTypeGivenName" => "givenName",
        "_NSTextContentTypeName" => "name",
        "_NSTextContentTypeNewPassword" => "newPassword",
        "_NSTextContentTypeOneTimeCode" => "oneTimeCode",
        "_NSTextContentTypePassword" => "password",
        "_NSTextContentTypeTelephoneNumber" => "telephoneNumber",
        "_NSTextContentTypeUsername" => "username",
        "_NSTextListMarkerDecimal" => "{decimal}",
        "_NSTextListMarkerDisc" => "{disc}",
        "_NSMarkdownSourcePositionAttributeName" => "NSMarkdownSourcePosition",
        "_NSPresentationIntentAttributeName" => "NSPresentationIntent",
        _ => return None,
    })
}

/// The shared empty `NSArray` / `NSDictionary` (`__NSArray0__struct`, `__NSDictionary0__struct`).
/// Programs return them autoreleased like any object, so they are immortal: a release must
/// never free the one instance every `@[]` / `@{}` in the process points at.
fn empty_collection(array: bool) -> u64 {
    static ARR: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    static DICT: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    if array {
        *ARR.get_or_init(|| bridge::make_immortal(bridge::arr_new(&[], false)) as u64)
    } else {
        *DICT.get_or_init(|| bridge::make_immortal(bridge::dict_new(false)) as u64)
    }
}

fn exception_type() -> u64 {
    static T: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *T.get_or_init(|| {
        // A stable address @catch can compare. The personality routine lives in the Objective-C runtime.
        let leaked: &'static u64 = Box::leak(Box::new(0));
        leaked as *const u64 as u64
    })
}

fn float_constant(name: &str) -> Option<u64> {
    let value: f32 = match name {
        "_NSURLSessionTaskPriorityDefault" => 0.5,
        "_NSURLSessionTaskPriorityLow" => 0.25,
        "_NSURLSessionTaskPriorityHigh" => 0.75,
        _ => return None,
    };
    static CELLS: LazyLock<Mutex<HashMap<String, &'static f32>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
    let mut g = CELLS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(p) = g.get(name) {
        return Some(*p as *const f32 as u64);
    }
    let leaked: &'static f32 = Box::leak(Box::new(value));
    g.insert(name.to_string(), leaked);
    Some(leaked as *const f32 as u64)
}

fn string_cell(name: &str, text: &str) -> u64 {
    static CELLS: LazyLock<Mutex<HashMap<String, &'static AtomicU64>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
    let mut g = CELLS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(cell) = g.get(name) {
        return *cell as *const AtomicU64 as u64;
    }
    let obj = bridge::str_immortal(text);
    let cell: &'static AtomicU64 = Box::leak(Box::new(AtomicU64::new(obj as u64)));
    let addr = cell as *const AtomicU64 as u64;
    g.insert(name.to_string(), cell);
    addr
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frameworks::objc;
    use std::ffi::CStr;

    fn cls(name: &str) -> u64 {
        ensure();
        objc::class_by_name(name)
    }
    fn send(recv: u64, sel: &str, args: &[u64]) -> u64 {
        unsafe { objc::msg_send(recv, sel, args) }
    }
    fn s(text: &str) -> u64 {
        let c = std::ffi::CString::new(text).unwrap();
        send(cls("NSString"), "stringWithUTF8String:", &[c.as_ptr() as u64])
    }

    #[test]
    fn nsstring_messages_and_toll_free_bridge() {
        let obj = s("Hello");
        assert_eq!(send(obj, "length", &[]), 5);
        let utf = send(obj, "UTF8String", &[]);
        assert_eq!(unsafe { CStr::from_ptr(utf as *const i8) }.to_str().unwrap(), "Hello");
        assert_eq!(send(obj, "hasPrefix:", &[s("He")]), 1);
        assert_eq!(send(obj, "integerValue", &[]), 0);
        let n = s("42");
        assert_eq!(send(n, "integerValue", &[]), 42);
        let path = s("~/Library/Application Support/Spotify");
        let exp = send(path, "stringByExpandingTildeInPath", &[]);
        let shown = cf::string::to_string(exp as _).unwrap();
        assert!(shown.contains(".local/share/obuntu-mac"), "{shown}");
        let cf_s = cf::string::from_str("bridge");
        let isa = unsafe { *(cf_s as *const u64) };
        assert_eq!(isa, cls("NSString"));
        assert_eq!(send(cf_s as u64, "length", &[]), 6);
        assert_eq!(cf::string::to_string(obj as _).as_deref(), Some("Hello"));
        let mutbl = send(cls("NSMutableString"), "stringWithString:", &[obj]);
        send(mutbl, "appendString:", &[s("!")]);
        assert_eq!(cf::string::to_string(mutbl as _).as_deref(), Some("Hello!"));
        assert_eq!(unsafe { *(mutbl as *const u64) }, cls("NSMutableString"));
    }

    #[test]
    fn collections_number_and_json() {
        let arr = send(cls("NSMutableArray"), "array", &[]);
        send(arr, "addObject:", &[s("a")]);
        send(arr, "addObject:", &[s("b")]);
        assert_eq!(send(arr, "count", &[]), 2);
        assert_eq!(cf::string::to_string(send(arr, "objectAtIndex:", &[1]) as _).as_deref(), Some("b"));
        let key = s("name");
        let dict = send(cls("NSMutableDictionary"), "dictionary", &[]);
        send(dict, "setObject:forKey:", &[s("Spotify"), key]);
        assert_eq!(cf::string::to_string(send(dict, "objectForKey:", &[key]) as _).as_deref(), Some("Spotify"));
        let num = send(cls("NSNumber"), "numberWithInteger:", &[7]);
        assert_eq!(send(num, "integerValue", &[]), 7);
        let cf_n = cf::bridge::num_i64(7);
        assert_eq!(unsafe { *(cf_n as *const u64) }, cls("NSNumber"));
        assert_eq!(send(cf_n as u64, "intValue", &[]), 7);
        assert_eq!(send(num, "isEqualToNumber:", &[cf_n as u64]), 1);
        let raw = br#"{"ok":true,"n":3}"#;
        let data = cf::bridge::data_new(raw, false);
        let parsed = send(cls("NSJSONSerialization"), "JSONObjectWithData:options:error:", &[data as u64, 0, 0]);
        let k = s("n");
        assert_eq!(send(send(parsed, "objectForKey:", &[k]), "integerValue", &[]), 3);
        let back = send(cls("NSJSONSerialization"), "dataWithJSONObject:options:error:", &[parsed, 0, 0]);
        let bytes = cf::bridge::data_bytes(back as _).unwrap();
        assert!(std::str::from_utf8(&bytes).unwrap().contains("\"n\": 3") || std::str::from_utf8(&bytes).unwrap().contains("\"n\":3"), "{}", String::from_utf8_lossy(&bytes));
    }

    #[test]
    fn subpaths_and_host() {
        let root = std::env::temp_dir().join(format!("obuntu-subpaths-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("a/x")).unwrap();
        std::fs::create_dir_all(root.join("empty")).unwrap();
        std::fs::write(root.join("a/x/f.txt"), b"1").unwrap();
        std::fs::write(root.join("a/g.txt"), b"2").unwrap();
        std::fs::write(root.join("z.txt"), b"3").unwrap();
        let fm = send(cls("NSFileManager"), "defaultManager", &[]);
        let list = send(fm, "subpathsOfDirectoryAtPath:error:", &[s(root.to_str().unwrap()), 0]);
        assert_ne!(list, 0);
        let n = send(list, "count", &[]) as usize;
        let got: Vec<String> = (0..n)
            .map(|i| cf::string::to_string(send(list, "objectAtIndex:", &[i as u64]) as _).unwrap())
            .collect();
        assert_eq!(got, ["a", "a/g.txt", "a/x", "a/x/f.txt", "empty", "z.txt"]);
        let mut err = 0u64;
        let none = send(fm, "subpathsOfDirectoryAtPath:error:", &[s("/obuntu-no-such-dir"), &mut err as *mut u64 as u64]);
        assert_eq!(none, 0);
        assert_ne!(err, 0);
        assert_eq!(send(fm, "subpathsAtPath:", &[s("/obuntu-no-such-dir")]), 0);
        assert_eq!(send(fm, "isExecutableFileAtPath:", &[s("/bin/sh")]) & 0xff, 1);
        assert_eq!(send(fm, "isExecutableFileAtPath:", &[s(root.join("z.txt").to_str().unwrap())]) & 0xff, 0);
        let _ = std::fs::remove_dir_all(&root);

        let host = send(cls("NSHost"), "currentHost", &[]);
        assert_ne!(host, 0);
        assert_eq!(host, send(cls("NSHost"), "currentHost", &[]));
        let name = send(host, "name", &[]);
        assert!(cf::string::to_string(name as _).map(|t| !t.is_empty()).unwrap_or(false));
        assert!(send(send(host, "names", &[]), "count", &[]) >= 2);
        let addrs = send(host, "addresses", &[]);
        assert!(send(addrs, "count", &[]) >= 1);
        let first = cf::string::to_string(send(host, "address", &[]) as _).unwrap();
        assert!(first.contains('.') || first.contains(':'), "{first}");
        assert_ne!(send(host, "localizedName", &[]), 0);
        let again = send(cls("NSHost"), "hostWithName:", &[name]);
        assert_eq!(send(host, "isEqualToHost:", &[again]) & 0xff, 1);
        let lo = send(cls("NSHost"), "hostWithAddress:", &[s("127.0.0.1")]);
        assert_eq!(send(lo, "isEqualToHost:", &[host]) & 0xff, 1); // the loopback address belongs to this machine
    }

    #[test]
    fn defaults_files_url_and_archive() {
        let d = send(cls("NSUserDefaults"), "standardUserDefaults", &[]);
        let key = s("obuntu.foundation.test");
        send(d, "setObject:forKey:", &[s("yes"), key]);
        assert_eq!(cf::string::to_string(send(d, "stringForKey:", &[key]) as _).as_deref(), Some("yes"));
        let home = unsafe { files::NSHomeDirectory() };
        assert!(cf::string::to_string(home as _).unwrap().starts_with('/'));
        let paths = unsafe { files::NSSearchPathForDirectoriesInDomains(14, 1, 1) };
        let first = send(paths, "objectAtIndex:", &[0]);
        let shown = cf::string::to_string(first as _).unwrap();
        assert!(shown.contains(".local/share/obuntu-mac"), "{shown}");
        let url = send(cls("NSURL"), "URLWithString:", &[s("https://example.com/a/b.txt?x=1")]);
        assert_eq!(cf::string::to_string(send(url, "host", &[]) as _).as_deref(), Some("example.com"));
        assert_eq!(send(url, "isFileURL", &[]), 0);
        let file = send(cls("NSURL"), "fileURLWithPath:", &[s("/tmp/obuntu-foundation-test")]);
        assert_eq!(send(file, "isFileURL", &[]), 1);
        let root = s("root-value");
        let archived = send(cls("NSKeyedArchiver"), "archivedDataWithRootObject:", &[root]);
        assert!(send(archived, "length", &[]) > 0);
        let back = send(cls("NSKeyedUnarchiver"), "unarchiveObjectWithData:", &[archived]);
        assert_eq!(cf::string::to_string(back as _).as_deref(), Some("root-value"));
        let pred = send(cls("NSPredicate"), "predicateWithFormat:", &[s("SELF == \"root-value\"")]);
        assert_eq!(send(pred, "evaluateWithObject:", &[s("root-value")]), 1);
        assert_eq!(send(pred, "evaluateWithObject:", &[s("other")]), 0);
    }

    #[test]
    fn new_on_storage_classes_gives_working_objects() {
        // +new by message must run the class's own +alloc (OneAuth's keychain query).
        let d = send(cls("NSMutableDictionary"), "new", &[]);
        send(d, "setObject:forKeyedSubscript:", &[s("v"), s("k")]);
        assert_eq!(send(d, "count", &[]), 1);
        let a = send(cls("NSMutableArray"), "new", &[]);
        send(a, "addObject:", &[s("x")]);
        assert_eq!(send(a, "count", &[]), 1);
        let m = send(cls("NSMutableString"), "stringWithUTF8String:", &[c"ab".as_ptr() as u64]);
        send(m, "appendString:", &[s("c")]);
        assert_eq!(cf::string::to_string(m as _).as_deref(), Some("abc"));
    }

    #[test]
    fn index_sets_and_range_removal() {
        let set = send(cls("NSMutableIndexSet"), "indexSet", &[]);
        for i in [1u64, 2, 3, 7] {
            send(set, "addIndex:", &[i]);
        }
        assert_eq!(send(set, "count", &[]), 4);
        assert_eq!(send(set, "firstIndex", &[]), 1);
        assert_eq!(send(set, "indexGreaterThanIndex:", &[3]), 7);
        let arr = send(cls("NSMutableArray"), "array", &[]);
        for t in ["a", "b", "c", "d", "e", "f", "g", "h"] {
            send(arr, "addObject:", &[s(t)]);
        }
        send(arr, "removeObjectsAtIndexes:", &[set]);
        assert_eq!(send(arr, "count", &[]), 4);
        let joined = send(arr, "componentsJoinedByString:", &[s(",")]);
        assert_eq!(cf::string::to_string(joined as _).as_deref(), Some("a,e,f,g"));
        let f: unsafe extern "C" fn(u64, u64, support::NSRange) = unsafe { std::mem::transmute(objc::find_method_imp(arr, objc::selector("removeObjectsInRange:"))) };
        unsafe { f(arr, objc::selector("removeObjectsInRange:"), support::NSRange::new(1, 2)) };
        let joined = send(arr, "componentsJoinedByString:", &[s("-")]);
        assert_eq!(cf::string::to_string(joined as _).as_deref(), Some("a-g"));
        let nums = send(cls("NSMutableArray"), "array", &[]);
        send(nums, "addObject:", &[cf::bridge::num_i64(5) as u64]);
        send(nums, "addObject:", &[cf::bridge::num_i64(8) as u64]);
        let joined = send(nums, "componentsJoinedByString:", &[s("','")]);
        assert_eq!(cf::string::to_string(joined as _).as_deref(), Some("5','8"));
    }

    #[test]
    fn keyed_archive_round_trips_in_apple_format() {
        let inner = send(cls("NSMutableDictionary"), "dictionary", &[]);
        send(inner, "setObject:forKey:", &[cf::bridge::num_i64(3) as u64, s("n")]);
        let arr = send(cls("NSMutableArray"), "array", &[]);
        send(arr, "addObject:", &[s("one")]);
        send(arr, "addObject:", &[inner]);
        send(arr, "addObject:", &[inner]);
        let data = send(cls("NSKeyedArchiver"), "archivedDataWithRootObject:", &[arr]);
        let bytes = cf::bridge::data_bytes(data as _).unwrap();
        let cf::plist::PValue::Dict(root) = cf::plist::parse_bytes(&bytes).unwrap() else { panic!("not a dict") };
        let top = root.iter().find(|(k, _)| k == "$top").map(|(_, v)| v.clone()).unwrap();
        assert_eq!(top, cf::plist::PValue::Dict(vec![("root".into(), cf::plist::PValue::Uid(1))]));
        let back = send(cls("NSKeyedUnarchiver"), "unarchiveObjectWithData:", &[data]);
        assert_eq!(send(back, "count", &[]), 3);
        assert_eq!(cf::string::to_string(send(back, "objectAtIndex:", &[0]) as _).as_deref(), Some("one"));
        let d1 = send(back, "objectAtIndex:", &[1]);
        let d2 = send(back, "objectAtIndex:", &[2]);
        assert_eq!(d1, d2, "an object archived twice reads back as one instance");
        assert_eq!(send(send(d1, "objectForKey:", &[s("n")]), "integerValue", &[]), 3);
        // An archive written by Obuntu before UIDs: `$top.root` is a plain index.
        let legacy = cf::plist::PValue::Dict(vec![
            ("$archiver".into(), cf::plist::PValue::String("NSKeyedArchiver".into())),
            ("$top".into(), cf::plist::PValue::Dict(vec![("root".into(), cf::plist::PValue::Int(1))])),
            ("$objects".into(), cf::plist::PValue::Array(vec![cf::plist::PValue::String("$null".into()), cf::plist::PValue::Array(vec![cf::plist::PValue::Null, cf::plist::PValue::String("kept".into())])])),
        ]);
        let raw = cf::plist::write_bytes(&legacy, cf::bridge::PLIST_BINARY).unwrap();
        let old = send(cls("NSKeyedUnarchiver"), "unarchiveObjectWithData:", &[cf::bridge::data_new(&raw, false) as u64]);
        assert_eq!(send(old, "count", &[]), 1);
    }

    #[test]
    fn shared_empty_collections_survive_release() {
        let d = resolve("___NSDictionary0__struct").unwrap();
        for _ in 0..4 {
            send(d, "release", &[]);
        }
        assert_eq!(send(d, "count", &[]), 0);
    }

    #[test]
    fn format_percent_c_with_nul_adds_nothing() {
        let f: unsafe extern "C" fn(u64, u64, u64, ...) -> u64 = unsafe { std::mem::transmute(objc::find_method_imp(cls("NSString"), objc::selector("stringWithFormat:"))) };
        let out = unsafe { f(cls("NSString"), 0, s("IN (%c%@%c)"), 0i32, s("5"), 0i32) };
        assert_eq!(cf::string::to_string(out as _).as_deref(), Some("IN (5)"));
    }

    #[test]
    fn string_data_using_encoding_utf32le_and_utf16() {
        // NSUTF32LittleEndianStringEncoding = 0x9c000100 (used by Teams WebView2 URI bridge)
        let str_obj = s("https://t");
        let d32 = send(str_obj, "dataUsingEncoding:", &[0x9c00_0100]);
        let b32 = cf::bridge::data_bytes(d32 as _).unwrap();
        assert_eq!(b32.len(), 9 * 4);
        assert_eq!(&b32[0..4], &(b'h' as u32).to_le_bytes());
        assert_eq!(&b32[32..36], &(b't' as u32).to_le_bytes());

        // NSUTF16LittleEndianStringEncoding = 0x94000100
        let d16 = send(str_obj, "dataUsingEncoding:", &[0x9400_0100]);
        let b16 = cf::bridge::data_bytes(d16 as _).unwrap();
        assert_eq!(b16.len(), 9 * 2);
        assert_eq!(&b16[0..2], &(b'h' as u16).to_le_bytes());
    }

    #[test]
    fn array_enumerators_and_nsbundle_urls() {
        let arr = send(cls("NSMutableArray"), "array", &[]);
        send(arr, "addObject:", &[s("first")]);
        send(arr, "addObject:", &[s("second")]);
        send(arr, "addObject:", &[s("third")]);

        let rev = send(arr, "reverseObjectEnumerator", &[]);
        assert_eq!(cf::string::to_string(send(rev, "nextObject", &[]) as _).as_deref(), Some("third"));
        assert_eq!(cf::string::to_string(send(rev, "nextObject", &[]) as _).as_deref(), Some("second"));
        assert_eq!(cf::string::to_string(send(rev, "nextObject", &[]) as _).as_deref(), Some("first"));
        assert_eq!(send(rev, "nextObject", &[]), 0);

        let fwd = send(arr, "objectEnumerator", &[]);
        let all = send(fwd, "allObjects", &[]);
        assert_eq!(send(all, "count", &[]), 3);
        assert_eq!(cf::string::to_string(send(all, "objectAtIndex:", &[0]) as _).as_deref(), Some("first"));

        // NSURLVolume*Key globals resolve to non-null NSString* cells
        for sym in ["_NSURLVolumeIsLocalKey", "_NSURLVolumeIsRemovableKey", "_NSURLVolumeLocalizedNameKey", "_NSUndefinedKeyException"] {
            let cell = resolve(sym).expect(sym);
            let obj = unsafe { *(cell as *const u64) };
            assert_ne!(obj, 0, "{sym} cell must hold a valid NSString*");
            assert!(!cf::string::to_string(obj as _).unwrap_or_default().is_empty());
        }
    }
}
