//! AppKit and the Cocoa umbrella (Cocoa.framework re-exports AppKit; the loader
//! binds by symbol name, so one `resolve` covers both).
//!
//! Windows are Wayland toplevels when `WAYLAND_DISPLAY` is set and
//! `OBUNTU_MAC_OFFSCREEN` is not `1`; otherwise they render into memory and
//! `OBUNTU_MAC_DUMP_WINDOWS=<dir>` writes them as PNG (see `backend`).

#![allow(non_snake_case, dead_code, unused_imports)]

mod access;
mod app;
pub use app::scene_phase;
/// Backing scale factor of the main screen, as macOS reports it (a whole number).
pub fn main_backing_scale() -> f64 {
    screen::scale_of(0)
}
pub mod appearance;
mod backend;
pub(crate) mod car;
mod controls;
mod cursor;
mod dialogs;
mod docclose;
pub(crate) mod event;
mod font;
pub(crate) mod graphics;
mod image;
mod input;
mod keys;
mod layers;
mod menu;
mod nib;
mod pasteboard;
mod screen;
pub(crate) mod support;
mod text;
pub(crate) mod view;
mod wayland;
mod window;

use appearance::is_dark;
use app::{NSApplicationLoad, NSApplicationMain};
use graphics::fill_rect;
use support::*;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, Once, OnceLock};

/// Returns the current `NSApp` pointer without creating `NSApplication` if it has not been initialized.
pub fn current_app() -> u64 {
    app::NS_APP.load(Ordering::SeqCst)
}

pub use app::wake as wake_app;
pub use window::invalidate_all_visible;

pub fn ensure() {
    crate::frameworks::foundation::ensure();
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        appearance::register();
        graphics::register();
        event::register();
        view::register();
        controls::register();
        screen::register();
        font::register();
        image::register();
        text::register();
        window::register();
        controls::register_collection_item();
        menu::register();
        pasteboard::register();
        cursor::register();
        app::register();
        dialogs::register();
        docclose::register();
        nib::register();
    });
}

/// `_Block_copy` for blocks stored past the call.
pub fn support_block_copy(b: u64) -> u64 {
    if b == 0 {
        return 0;
    }
    match crate::frameworks::objc::resolve("__Block_copy") {
        Some(f) => {
            let f: extern "C" fn(u64) -> u64 = unsafe { std::mem::transmute(f) };
            f(b)
        }
        None => b,
    }
}
fn block_invoke(b: u64) -> u64 {
    if b == 0 { 0 } else { unsafe { *((b + 16) as *const u64) } }
}
/// Call a block taking one pointer-sized argument.
pub fn call_block1(b: u64, a: u64) -> u64 {
    let f = block_invoke(b);
    if f == 0 {
        return 0;
    }
    let f: extern "C" fn(u64, u64) -> u64 = unsafe { std::mem::transmute(f) };
    f(b, a)
}
/// Call a block taking two pointer-sized arguments.
pub fn call_block2(b: u64, a: u64, c: u64) -> u64 {
    let f = block_invoke(b);
    if f == 0 {
        return 0;
    }
    let f: extern "C" fn(u64, u64, u64) -> u64 = unsafe { std::mem::transmute(f) };
    f(b, a, c)
}
/// Call a block taking no arguments.
pub fn call_block0(b: u64) -> u64 {
    let f = block_invoke(b);
    if f == 0 {
        return 0;
    }
    let f: extern "C" fn(u64) -> u64 = unsafe { std::mem::transmute(f) };
    f(b)
}

pub fn dump_window_tree_json() -> String {
    window::dump_window_tree_json()
}

pub fn synthetic_click(win_num: i64, x_top: f64, y_top: f64) -> bool {
    window::synthetic_click(win_num, x_top, y_top)
}

pub fn synthetic_type(win_num: i64, text: &str) -> bool {
    window::synthetic_type(win_num, text)
}

/// `diag window <pid> <number> show|hide|close|layers|frame [x y w h]`, on the main thread.
pub fn window_command(num: i64, what: &str, r: [f64; 4]) -> bool {
    let what = what.to_string();
    if !matches!(what.as_str(), "show" | "hide" | "close" | "frame" | "layers") {
        return false;
    }
    crate::frameworks::dispatch::run_on_main(move || {
        let w = window::by_number(num);
        if w == 0 {
            return;
        }
        match what.as_str() {
            "show" => unsafe { crate::frameworks::objc::msg_send(w, "makeKeyAndOrderFront:", &[0]); },
            "hide" => unsafe { crate::frameworks::objc::msg_send(w, "orderOut:", &[0]); },
            "close" => window::on_close_request(w),
            "layers" => window::log_layers(w),
            _ => window::set_frame(w, rect(r[0], r[1], r[2], r[3]), true, false),
        }
    });
    true
}

pub fn class_name_of(obj: u64) -> String {
    support::class_name(obj)
}

pub fn reopen_app() -> bool {
    app::reopen_app()
}

pub fn resolve(name: &str) -> Option<u64> {
    ensure();
    if let Some(fp) = function(name) {
        return Some(fp);
    }
    if let Some(bits) = data_symbol(name) {
        return Some(bits);
    }
    if let Some(n) = name.strip_prefix("_OBJC_CLASS_$_") {
        let c = class(n);
        return (c != 0).then_some(c);
    }
    if let Some(n) = name.strip_prefix("_OBJC_METACLASS_$_") {
        let c = class(n);
        return (c != 0).then_some(crate::frameworks::objc::class_metaclass(c));
    }
    None
}

fn function(name: &str) -> Option<u64> {
    Some(match name {
        "_NSApplicationMain" => NSApplicationMain as u64,
        "_NSApplicationLoad" => NSApplicationLoad as u64,
        "_NSBeep" => NSBeep as u64,
        "_NSRectFill" => NSRectFill as u64,
        "_NSRectClip" => NSRectClip as u64,
        "_NSRectFillList" => NSRectFillList as u64,
        "_NSRectFillUsingOperation" => NSRectFill as u64,
        "_NSFrameRect" => NSFrameRect as u64,
        "_NSFrameRectWithWidth" => NSFrameRectWithWidth as u64,
        "_NSInsetRect" => NSInsetRect as u64,
        "_NSOffsetRect" => NSOffsetRect as u64,
        "_NSIntegralRect" => NSIntegralRect as u64,
        "_NSIntersectionRect" => NSIntersectionRect as u64,
        "_NSUnionRect" => NSUnionRect as u64,
        "_NSContainsRect" => NSContainsRect as u64,
        "_NSEqualRects" => NSEqualRects as u64,
        "_NSEqualPoints" => NSEqualPoints as u64,
        "_NSEqualSizes" => NSEqualSizes as u64,
        "_NSIsEmptyRect" => NSIsEmptyRect as u64,
        "_NSIntersectsRect" => NSIntersectsRect as u64,
        "_NSMouseInRect" => NSMouseInRect as u64,
        "_NSPointInRect" => NSPointInRect as u64,
        "_NSRectFromString" => NSRectFromString as u64,
        "_NSPointFromString" => NSPointFromString as u64,
        "_NSSizeFromString" => NSSizeFromString as u64,
        "_NSStringFromRect" => NSStringFromRect as u64,
        "_NSStringFromPoint" => NSStringFromPoint as u64,
        "_NSStringFromSize" => NSStringFromSize as u64,
        "_NSPerformService" => NSPerformService as u64,
        "_NSAccessibilityPostNotification" => NSAccessibilityPostNotification as u64,
        "_NSAccessibilityPostNotificationWithUserInfo" => NSAccessibilityPostNotificationWithUserInfo as u64,
        "_NSAccessibilityRoleDescription" => NSAccessibilityRoleDescription as u64,
        "_NSAccessibilityActionDescription" => NSAccessibilityActionDescription as u64,
        "_NSAccessibilityUnignoredAncestor" => NSAccessibilityUnignoredAncestor as u64,
        "_NSAccessibilityUnignoredChildren" => NSAccessibilityUnignoredChildren as u64,
        "_NSSetFocusRingStyle" => NSSetFocusRingStyle as u64,
        "_NSUpdateDynamicServices" => NSUpdateDynamicServices as u64,
        "__NSInitializeKillRing" => _NSInitializeKillRing as u64,
        "__NSAppendToKillRing" => _NSAppendToKillRing as u64,
        "__NSYankFromKillRing" => _NSYankFromKillRing as u64,
        "__NSNewKillRingSequence" => _NSNewKillRingSequence as u64,
        "__NSSetKillRingToYankedState" => _NSSetKillRingToYankedState as u64,
        _ => return None,
    })
}

fn data_symbol(name: &str) -> Option<u64> {
    if name == "_NSApp" {
        return Some(&app::NS_APP as *const AtomicU64 as u64);
    }
    if let Some(v) = float_symbol(name) {
        return Some(float_cell(name, v));
    }
    if let Some(v) = int_symbol(name) {
        return Some(int_cell(name, v));
    }
    if name == "_NSZeroRect" {
        static Z: NSRect = rect(0.0, 0.0, 0.0, 0.0);
        return Some(&Z as *const NSRect as u64);
    }
    if name == "_NSZeroPoint" {
        static Z: NSPoint = point(0.0, 0.0);
        return Some(&Z as *const NSPoint as u64);
    }
    if name == "_NSZeroSize" {
        static Z: NSSize = size(0.0, 0.0);
        return Some(&Z as *const NSSize as u64);
    }
    if let Some(text) = string_symbol(name) {
        return Some(cached_string(name, text));
    }
    None
}

fn float_symbol(name: &str) -> Option<f64> {
    Some(match name {
        "_NSAppKitVersionNumber" => 2685.0,
        "_NSFontWeightUltraLight" => -0.8,
        "_NSFontWeightThin" => -0.6,
        "_NSFontWeightLight" => -0.4,
        "_NSFontWeightRegular" => 0.0,
        "_NSFontWeightMedium" => 0.23,
        "_NSFontWeightSemibold" => 0.3,
        "_NSFontWeightBold" => 0.4,
        "_NSFontWeightHeavy" => 0.56,
        "_NSFontWeightBlack" => 0.62,
        "_NSViewNoIntrinsicMetric" => -1.0,
        _ => return None,
    })
}
fn int_symbol(name: &str) -> Option<i64> {
    Some(match name {
        "_NSPrintAllPages" => 0,
        "_NSPrintFirstPage" => 1,
        "_NSPrintLastPage" => i64::MAX,
        _ => return None,
    })
}

fn string_symbol(name: &str) -> Option<&'static str> {
    if let Some(s) = known_string(name) {
        return Some(s);
    }
    ax_string(name)
}

fn known_string(name: &str) -> Option<&'static str> {
    Some(match name {
        "_NSAppearanceNameAqua" => "NSAppearanceNameAqua",
        "_NSAppearanceNameDarkAqua" => "NSAppearanceNameDarkAqua",
        "_NSAppearanceNameVibrantLight" => "NSAppearanceNameVibrantLight",
        "_NSAppearanceNameVibrantDark" => "NSAppearanceNameVibrantDark",
        "_NSAppearanceNameAccessibilityHighContrastAqua" => "NSAppearanceNameAccessibilityHighContrastAqua",
        "_NSAppearanceNameAccessibilityHighContrastDarkAqua" => "NSAppearanceNameAccessibilityHighContrastDarkAqua",
        "_NSApplicationDidFinishLaunchingNotification" => "NSApplicationDidFinishLaunchingNotification",
        "_NSApplicationWillFinishLaunchingNotification" => "NSApplicationWillFinishLaunchingNotification",
        "_NSApplicationDidBecomeActiveNotification" => "NSApplicationDidBecomeActiveNotification",
        "_NSApplicationDidResignActiveNotification" => "NSApplicationDidResignActiveNotification",
        "_NSApplicationWillResignActiveNotification" => "NSApplicationWillResignActiveNotification",
        "_NSApplicationWillTerminateNotification" => "NSApplicationWillTerminateNotification",
        "_NSApplicationWillBecomeActiveNotification" => "NSApplicationWillBecomeActiveNotification",
        "_NSApplicationWillHideNotification" => "NSApplicationWillHideNotification",
        "_NSApplicationDidHideNotification" => "NSApplicationDidHideNotification",
        "_NSApplicationWillUnhideNotification" => "NSApplicationWillUnhideNotification",
        "_NSApplicationDidUnhideNotification" => "NSApplicationDidUnhideNotification",
        "_NSApplicationWillUpdateNotification" => "NSApplicationWillUpdateNotification",
        "_NSApplicationDidUpdateNotification" => "NSApplicationDidUpdateNotification",
        "_NSApplicationDidChangeScreenParametersNotification" => "NSApplicationDidChangeScreenParametersNotification",
        "_NSApplicationLaunchUserNotificationKey" => "NSApplicationLaunchUserNotificationKey",
        "_NSAttachmentAttributeName" => "NSAttachment",
        "_NSFontFaceAttribute" => "NSFontFaceAttribute",
        "_NSFontFamilyAttribute" => "NSFontFamilyAttribute",
        "_NSFontFeatureSelectorIdentifierKey" => "CTFeatureSelectorIdentifier",
        "_NSFontFeatureSettingsAttribute" => "CTFontFeatureSettings",
        "_NSViewBoundsDidChangeNotification" => "NSViewBoundsDidChangeNotification",
        "_NSViewFocusDidChangeNotification" => "NSViewFocusDidChangeNotification",
        "_NSWindowWillBeginSheetNotification" => "NSWindowWillBeginSheetNotification",
        "_NSWindowDidEndSheetNotification" => "NSWindowDidEndSheetNotification",
        "_NSWorkspaceDidDeactivateApplicationNotification" => "NSWorkspaceDidDeactivateApplicationNotification",
        "_NSWorkspaceDidLaunchApplicationNotification" => "NSWorkspaceDidLaunchApplicationNotification",
        "_NSWorkspaceWillLaunchApplicationNotification" => "NSWorkspaceWillLaunchApplicationNotification",
        "_NSWorkspaceDidTerminateApplicationNotification" => "NSWorkspaceDidTerminateApplicationNotification",
        "_NSWorkspaceDidHideApplicationNotification" => "NSWorkspaceDidHideApplicationNotification",
        "_NSWorkspaceDidUnhideApplicationNotification" => "NSWorkspaceDidUnhideApplicationNotification",
        "_NSEventTrackingRunLoopMode" => "NSEventTrackingRunLoopMode",
        "_NSFontAttributeName" => "NSFont",
        "_NSTextContentTypeUsername" => "username",
        "_NSTextContentTypePassword" => "password",
        "_NSTextContentTypeNewPassword" => "new-password",
        "_NSTextContentTypeOneTimeCode" => "one-time-code",
        "_NSTextContentTypeEmailAddress" => "email",
        "_NSTextContentTypeURL" => "url",
        "_NSTextContentTypeName" => "name",
        "_NSTextContentTypeGivenName" => "given-name",
        "_NSTextContentTypeFamilyName" => "family-name",
        "_NSTextContentTypeTelephoneNumber" => "tel",
        "_NSTextContentTypeFullStreetAddress" => "street-address",
        "_NSTextContentTypeCreditCardNumber" => "cc-number",
        "_NSForegroundColorAttributeName" => "NSColor",
        "_NSBackgroundColorAttributeName" => "NSBackgroundColor",
        "_NSParagraphStyleAttributeName" => "NSParagraphStyle",
        "_NSUnderlineStyleAttributeName" => "NSUnderline",
        "_NSStrikethroughStyleAttributeName" => "NSStrikethrough",
        "_NSLinkAttributeName" => "NSLink",
        "_NSShadowAttributeName" => "NSShadow",
        "_NSWritingDirectionAttributeName" => "NSWritingDirection",
        "_NSFontNameAttribute" => "NSFontNameAttribute",
        "_NSFontTraitsAttribute" => "NSCTFontTraitsAttribute",
        "_NSFontSymbolicTrait" => "NSCTFontSymbolicTrait",
        "_NSCalibratedRGBColorSpace" => "NSCalibratedRGBColorSpace",
        "_NSDeviceRGBColorSpace" => "NSDeviceRGBColorSpace",
        "_NSDeviceWhiteColorSpace" => "NSDeviceWhiteColorSpace",
        "_NSCalibratedWhiteColorSpace" => "NSCalibratedWhiteColorSpace",
        "_NSDeviceResolution" => "NSDeviceResolution",
        "_NSDeviceSize" => "NSDeviceSize",
        "_NSPasteboardNameGeneral" => "Apple CFPasteboard general",
        "_NSPasteboardNameDrag" => "Apple CFPasteboard drag",
        "_NSPasteboardNameFind" => "Apple CFPasteboard find",
        "_NSPasteboardTypeString" => "public.utf8-plain-text",
        "_NSPasteboardTypeURL" => "public.url",
        "_NSPasteboardTypeFileURL" => "public.file-url",
        "_NSPasteboardTypePNG" => "public.png",
        "_NSPasteboardTypeTIFF" => "public.tiff",
        "_NSPasteboardTypeHTML" => "public.html",
        "_NSPasteboardTypeRTF" => "public.rtf",
        "_NSFilenamesPboardType" => "NSFilenamesPboardType",
        "_NSDocumentTypeDocumentAttribute" => "DocumentType",
        "_NSHTMLTextDocumentType" => "NSHTML",
        "_NSImageNameApplicationIcon" => "NSApplicationIcon",
        "_NSImageNameFolder" => "NSFolder",
        "_NSImageHintCTM" => "NSImageHintCTM",
        "_NSMarkedClauseSegmentAttributeName" => "NSMarkedClauseSegment",
        "_NSTextInputReplacementRangeAttributeName" => "NSTextInputReplacementRangeAttributeName",
        "_NSTextInputContextKeyboardSelectionDidChangeNotification" => "NSTextInputContextKeyboardSelectionDidChangeNotification",
        "_NSTouchBarItemIdentifierFlexibleSpace" => "NSTouchBarItemIdentifierFlexibleSpace",
        "_NSTouchBarItemIdentifierFixedSpaceSmall" => "NSTouchBarItemIdentifierFixedSpaceSmall",
        "_NSTouchBarItemIdentifierFixedSpaceLarge" => "NSTouchBarItemIdentifierFixedSpaceLarge",
        "_NSTouchBarItemIdentifierCharacterPicker" => "NSTouchBarItemIdentifierCharacterPicker",
        "_NSTouchBarItemIdentifierCandidateList" => "NSTouchBarItemIdentifierCandidateList",
        "_NSViewFrameDidChangeNotification" => "NSViewFrameDidChangeNotification",
        "_NSWindowDidBecomeKeyNotification" => "NSWindowDidBecomeKeyNotification",
        "_NSWindowDidResignKeyNotification" => "NSWindowDidResignKeyNotification",
        "_NSWindowDidBecomeMainNotification" => "NSWindowDidBecomeMainNotification",
        "_NSWindowDidResignMainNotification" => "NSWindowDidResignMainNotification",
        "_NSWindowWillCloseNotification" => "NSWindowWillCloseNotification",
        "_NSWindowDidResizeNotification" => "NSWindowDidResizeNotification",
        "_NSWindowDidMoveNotification" => "NSWindowDidMoveNotification",
        "_NSWindowWillMoveNotification" => "NSWindowWillMoveNotification",
        "_NSWindowDidMiniaturizeNotification" => "NSWindowDidMiniaturizeNotification",
        "_NSWindowWillMiniaturizeNotification" => "NSWindowWillMiniaturizeNotification",
        "_NSAboutPanelOptionVersion" => "Version",
        "_NSAboutPanelOptionApplicationName" => "ApplicationName",
        "_NSAboutPanelOptionApplicationVersion" => "ApplicationVersion",
        "_NSAboutPanelOptionApplicationIcon" => "ApplicationIcon",
        "_NSApplicationLaunchIsDefaultLaunchKey" => "NSApplicationLaunchIsDefaultLaunchKey",
        "_NSImageCompressionFactor" => "NSImageCompressionFactor",
        "_NSPasteboardURLReadingFileURLsOnlyKey" => "NSPasteboardURLReadingFileURLsOnlyKey",
        "_NSPasteboardURLReadingContentsConformToTypesKey" => "NSPasteboardURLReadingContentsConformToTypesKey",
        "_NSSharingServiceNameSendViaAirDrop" => "com.apple.share.AirDrop.send",
        "_NSAccessibilityRoleAttribute" => "AXRole",
        "_NSAccessibilitySubroleAttribute" => "AXSubrole",
        "_NSAccessibilityValueAttribute" => "AXValue",
        "_NSCursorAttributeName" => "NSCursor",
        "_NSWindowDidDeminiaturizeNotification" => "NSWindowDidDeminiaturizeNotification",
        "_NSWindowDidEnterFullScreenNotification" => "NSWindowDidEnterFullScreenNotification",
        "_NSWindowDidExitFullScreenNotification" => "NSWindowDidExitFullScreenNotification",
        "_NSWindowWillEnterFullScreenNotification" => "NSWindowWillEnterFullScreenNotification",
        "_NSWindowWillExitFullScreenNotification" => "NSWindowWillExitFullScreenNotification",
        "_NSWindowDidEndLiveResizeNotification" => "NSWindowDidEndLiveResizeNotification",
        "_NSWindowWillStartLiveResizeNotification" => "NSWindowWillStartLiveResizeNotification",
        "_NSWindowDidChangeBackingPropertiesNotification" => "NSWindowDidChangeBackingPropertiesNotification",
        "_NSWindowDidChangeOcclusionStateNotification" => "NSWindowDidChangeOcclusionStateNotification",
        "_NSWindowDidChangeScreenNotification" => "NSWindowDidChangeScreenNotification",
        "_NSScreenColorSpaceDidChangeNotification" => "NSScreenColorSpaceDidChangeNotification",
        "_NSSystemColorsDidChangeNotification" => "NSSystemColorsDidChangeNotification",
        "_NSPreferredScrollerStyleDidChangeNotification" => "NSPreferredScrollerStyleDidChangeNotification",
        "_NSMenuDidBeginTrackingNotification" => "NSMenuDidBeginTrackingNotification",
        "_NSMenuDidEndTrackingNotification" => "NSMenuDidEndTrackingNotification",
        "_NSWorkspaceDidActivateApplicationNotification" => "NSWorkspaceDidActivateApplicationNotification",
        "_NSWorkspaceDidWakeNotification" => "NSWorkspaceDidWakeNotification",
        "_NSWorkspaceWillSleepNotification" => "NSWorkspaceWillSleepNotification",
        "_NSWorkspaceWillPowerOffNotification" => "NSWorkspaceWillPowerOffNotification",
        "_NSWorkspaceScreensDidSleepNotification" => "NSWorkspaceScreensDidSleepNotification",
        "_NSWorkspaceScreensDidWakeNotification" => "NSWorkspaceScreensDidWakeNotification",
        "_NSWorkspaceSessionDidBecomeActiveNotification" => "NSWorkspaceSessionDidBecomeActiveNotification",
        "_NSWorkspaceSessionDidResignActiveNotification" => "NSWorkspaceSessionDidResignActiveNotification",
        "_NSWorkspaceActiveSpaceDidChangeNotification" => "NSWorkspaceActiveSpaceDidChangeNotification",
        "_NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification" => "NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification",
        "_NSWorkspaceApplicationKey" => "NSWorkspaceApplicationKey",
        "_NSWorkspaceLaunchConfigurationArguments" => "NSWorkspaceLaunchConfigurationArguments",
        "_NSSharingServiceNameComposeEmail" => "com.apple.share.Mail.compose",
        "_NSSharingServiceNameAddToSafariReadingList" => "com.apple.share.System.add-to-safari-reading-list",
        "_NSUnderlineColorAttributeName" => "NSUnderlineColor",
        "_NSBaselineOffsetAttributeName" => "NSBaselineOffset",
        "_NSExpansionAttributeName" => "NSExpansion",
        "_NSKernAttributeName" => "NSKern",
        "_NSLigatureAttributeName" => "NSLigature",
        "_NSObliquenessAttributeName" => "NSObliqueness",
        "_NSStrikethroughColorAttributeName" => "NSStrikethroughColor",
        "_NSStrokeColorAttributeName" => "NSStrokeColor",
        "_NSStrokeWidthAttributeName" => "NSStrokeWidth",
        "_NSSuperscriptAttributeName" => "NSSuperScript",
        "_NSTextEffectAttributeName" => "NSTextEffect",
        "_NSFontCascadeListAttribute" => "NSFontCascadeListAttribute",
        "_NSFontCharacterSetAttribute" => "NSFontCharacterSetAttribute",
        "_NSFontFeatureTypeIdentifierKey" => "CTFeatureTypeIdentifier",
        "_NSFontFixedAdvanceAttribute" => "NSFontFixedAdvanceAttribute",
        "_NSFontMatrixAttribute" => "NSFontMatrixAttribute",
        "_NSFontSetChangedNotification" => "NSFontSetChangedNotification",
        "_NSFontSizeAttribute" => "NSFontSizeAttribute",
        "_NSFontVariationAttribute" => "NSFontVariationAttribute",
        "_NSFontVariationAxisDefaultValueKey" => "NSFontVariationAxisDefaultValue",
        "_NSFontVariationAxisIdentifierKey" => "NSFontVariationAxisIdentifier",
        "_NSFontVariationAxisMaximumValueKey" => "NSFontVariationAxisMaximumValue",
        "_NSFontVariationAxisMinimumValueKey" => "NSFontVariationAxisMinimumValue",
        "_NSFontVariationAxisNameKey" => "NSFontVariationAxisName",
        "_NSFontVisibleNameAttribute" => "NSFontVisibleNameAttribute",
        "_NSConditionallySetsEnabledBindingOption" => "NSConditionallySetsEnabled",
        "_NSMultipleValuesPlaceholderBindingOption" => "NSMultipleValuesPlaceholder",
        "_NSNoSelectionPlaceholderBindingOption" => "NSNoSelectionPlaceholder",
        "_NSRaisesForNotApplicableKeysBindingOption" => "NSRaisesForNotApplicableKeys",
        "_NSValueTransformerBindingOption" => "NSValueTransformer",
        "_NSValueTransformerNameBindingOption" => "NSValueTransformerName",
        "_NSControlTextDidChangeNotification" => "NSControlTextDidChangeNotification",
        "_NSDraggingImageComponentIconKey" => "icon",
        "_NSMenuDidSendActionNotification" => "NSMenuDidSendActionNotification",
        "_NSOutlineViewDisclosureButtonKey" => "NSOutlineViewDisclosureButtonKey",
        "_NSOutlineViewShowHideButtonKey" => "NSOutlineViewShowHideButtonKey",
        "_NSCollectionElementKindSectionHeader" => "NSCollectionElementKindSectionHeader",
        "_NSCollectionElementKindSectionFooter" => "NSCollectionElementKindSectionFooter",
        "_NSCollectionElementKindInterItemGapIndicator" => "NSCollectionElementKindInterItemGapIndicator",
        "_NSFontFeatureTypeIdentifierKey" => "CTFeatureTypeIdentifier",
        "_NSFontSetChangedNotification" => "NSFontSetChangedNotification",
        "_NSFontVariationAttribute" => "NSCTFontVariationAttribute",
        "_NSFontVariationAxisDefaultValueKey" => "NSCTFontVariationAxisDefaultValue",
        "_NSFontVariationAxisIdentifierKey" => "NSCTFontVariationAxisIdentifier",
        "_NSFontVariationAxisMaximumValueKey" => "NSCTFontVariationAxisMaximumValue",
        "_NSFontVariationAxisMinimumValueKey" => "NSCTFontVariationAxisMinimumValue",
        "_NSFontVariationAxisNameKey" => "NSCTFontVariationAxisName",
        "_NSFontTextStyleLargeTitle" => "UICTFontTextStyleTitle0",
        "_NSFontTextStyleTitle1" => "UICTFontTextStyleTitle1",
        "_NSFontTextStyleTitle2" => "UICTFontTextStyleTitle2",
        "_NSFontTextStyleTitle3" => "UICTFontTextStyleTitle3",
        "_NSFontTextStyleHeadline" => "UICTFontTextStyleHeadline",
        "_NSFontTextStyleSubheadline" => "UICTFontTextStyleSubhead",
        "_NSFontTextStyleBody" => "UICTFontTextStyleBody",
        "_NSFontTextStyleCallout" => "UICTFontTextStyleCallout",
        "_NSFontTextStyleFootnote" => "UICTFontTextStyleFootnote",
        "_NSFontTextStyleCaption1" => "UICTFontTextStyleCaption1",
        "_NSFontTextStyleCaption2" => "UICTFontTextStyleCaption2",
        "_NSRTFPboardType" => "NeXT Rich Text Format v1.0 pasteboard type",
        "_NSTIFFPboardType" => "NeXT TIFF v4.0 pasteboard type",
        "_NSTextStorageDidProcessEditingNotification" => "NSTextStorageDidProcessEditingNotification",
        "_NSTextViewDidChangeSelectionNotification" => "NSTextViewDidChangeSelectionNotification",
        "_NSToolbarFlexibleSpaceItemIdentifier" => "NSToolbarFlexibleSpaceItem",
        "_NSToolbarSidebarTrackingSeparatorItemIdentifier" => "NSToolbarSidebarTrackingSeparatorItem",
        "_NSToolbarPrimarySidebarTrackingSeparatorItemIdentifier" => "NSToolbarPrimarySidebarTrackingSeparatorItem",
        "_NSToolbarToggleSidebarItemIdentifier" => "NSToolbarToggleSidebarItem",
        "_NSToolbarSpaceItemIdentifier" => "NSToolbarSpaceItem",
        "_NSVoiceIdentifier" => "VoiceIdentifier",
        "_NSVoiceName" => "VoiceName",
        "_NSVoiceLocaleIdentifier" => "VoiceLocaleIdentifier",
        "_NSVoiceLanguage" => "VoiceLanguage",
        "_NSVoiceGender" => "VoiceGender",
        "_NSVoiceGenderMale" => "VoiceGenderMale",
        "_NSVoiceGenderFemale" => "VoiceGenderFemale",
        "_NSVoiceGenderNeuter" => "VoiceGenderNeuter",
        "_NSVoiceAge" => "VoiceAge",
        "_NSVoiceDemoText" => "VoiceDemoText",
        "_NSSpeechRateProperty" => "rate",
        "_NSSpeechVolumeProperty" => "volm",
        "_NSSpeechPitchBaseProperty" => "pbas",
        "_NSSpeechPitchModProperty" => "pmod",
        "_NSSpeechResetProperty" => "rset",
        _ => return None,
    })
}

fn ax_string(name: &str) -> Option<&'static str> {
    let rest = name.strip_prefix("_NSAccessibility")?;
    // Functions are resolved earlier. Everything else is an AX string constant.
    let stem = rest
        .trim_end_matches("ParameterizedAttribute")
        .trim_end_matches("Attribute")
        .trim_end_matches("Notification")
        .trim_end_matches("Subrole")
        .trim_end_matches("Role")
        .trim_end_matches("Action")
        .trim_end_matches("Value")
        .trim_end_matches("Key")
        .trim_end_matches("TextAttribute");
    if stem.is_empty() {
        return None;
    }
    // Leak one stable string per symbol. The process keeps them for the exported cells.
    let text = format!("AX{stem}");
    let leaked: &'static str = Box::leak(text.into_boxed_str());
    Some(leaked)
}

fn cached_string(name: &str, text: &'static str) -> u64 {
    static CELLS: OnceLock<Mutex<std::collections::HashMap<String, u64>>> = OnceLock::new();
    let mut g = CELLS.get_or_init(|| Mutex::new(std::collections::HashMap::new())).lock().unwrap_or_else(|e| e.into_inner());
    if let Some(a) = g.get(name) {
        return *a;
    }
    let addr = string_cell(text);
    g.insert(name.to_string(), addr);
    addr
}
fn float_cell(name: &str, value: f64) -> u64 {
    static CELLS: OnceLock<Mutex<std::collections::HashMap<String, u64>>> = OnceLock::new();
    let mut g = CELLS.get_or_init(|| Mutex::new(std::collections::HashMap::new())).lock().unwrap_or_else(|e| e.into_inner());
    if let Some(a) = g.get(name) { return *a; }
    let leaked: &'static f64 = Box::leak(Box::new(value));
    let addr = leaked as *const f64 as u64;
    g.insert(name.to_string(), addr);
    addr
}
fn int_cell(name: &str, value: i64) -> u64 {
    static CELLS: OnceLock<Mutex<std::collections::HashMap<String, u64>>> = OnceLock::new();
    let mut g = CELLS.get_or_init(|| Mutex::new(std::collections::HashMap::new())).lock().unwrap_or_else(|e| e.into_inner());
    if let Some(a) = g.get(name) { return *a; }
    let leaked: &'static i64 = Box::leak(Box::new(value));
    let addr = leaked as *const i64 as u64;
    g.insert(name.to_string(), addr);
    addr
}

pub unsafe extern "C" fn NSBeep() {}
pub unsafe extern "C" fn NSRectFill(r: NSRect) { fill_rect(r); }
pub unsafe extern "C" fn NSRectClip(r: NSRect) {
    let ctx = graphics::current_cg();
    if !ctx.is_null() {
        unsafe { crate::frameworks::coregraphics::cg::context::CGContextClipToRect(ctx, r) };
    }
}
pub unsafe extern "C" fn NSRectFillList(rects: *const NSRect, count: i64) {
    if rects.is_null() { return; }
    for i in 0..count.max(0) {
        fill_rect(unsafe { *rects.add(i as usize) });
    }
}
pub unsafe extern "C" fn NSFrameRect(r: NSRect) {
    let cg = graphics::current_cg();
    if !cg.is_null() {
        unsafe { crate::frameworks::coregraphics::cg::context::CGContextStrokeRect(cg, r) };
    }
}
pub unsafe extern "C" fn NSFrameRectWithWidth(r: NSRect, w: f64) {
    let cg = graphics::current_cg();
    if !cg.is_null() {
        unsafe { crate::frameworks::coregraphics::cg::context::CGContextSetLineWidth(cg, w) };
        unsafe { crate::frameworks::coregraphics::cg::context::CGContextStrokeRect(cg, r) };
    }
}
pub unsafe extern "C" fn NSInsetRect(r: NSRect, dx: f64, dy: f64) -> NSRect {
    rect(r.origin.x + dx, r.origin.y + dy, r.size.width - 2.0 * dx, r.size.height - 2.0 * dy)
}
pub unsafe extern "C" fn NSOffsetRect(r: NSRect, dx: f64, dy: f64) -> NSRect {
    rect(r.origin.x + dx, r.origin.y + dy, r.size.width, r.size.height)
}
pub unsafe extern "C" fn NSIntegralRect(r: NSRect) -> NSRect {
    let x0 = r.origin.x.floor();
    let y0 = r.origin.y.floor();
    let x1 = (r.origin.x + r.size.width).ceil();
    let y1 = (r.origin.y + r.size.height).ceil();
    rect(x0, y0, x1 - x0, y1 - y0)
}
pub unsafe extern "C" fn NSIntersectionRect(a: NSRect, b: NSRect) -> NSRect {
    let x0 = a.origin.x.max(b.origin.x);
    let y0 = a.origin.y.max(b.origin.y);
    let x1 = (a.origin.x + a.size.width).min(b.origin.x + b.size.width);
    let y1 = (a.origin.y + a.size.height).min(b.origin.y + b.size.height);
    if x1 <= x0 || y1 <= y0 { zero_rect() } else { rect(x0, y0, x1 - x0, y1 - y0) }
}
pub unsafe extern "C" fn NSUnionRect(a: NSRect, b: NSRect) -> NSRect {
    if a.size.width <= 0.0 || a.size.height <= 0.0 { return b; }
    if b.size.width <= 0.0 || b.size.height <= 0.0 { return a; }
    let x0 = a.origin.x.min(b.origin.x);
    let y0 = a.origin.y.min(b.origin.y);
    let x1 = (a.origin.x + a.size.width).max(b.origin.x + b.size.width);
    let y1 = (a.origin.y + a.size.height).max(b.origin.y + b.size.height);
    rect(x0, y0, x1 - x0, y1 - y0)
}
pub unsafe extern "C" fn NSContainsRect(a: NSRect, b: NSRect) -> u8 {
    u8::from(b.origin.x >= a.origin.x && b.origin.y >= a.origin.y
        && b.origin.x + b.size.width <= a.origin.x + a.size.width
        && b.origin.y + b.size.height <= a.origin.y + a.size.height)
}
pub unsafe extern "C" fn NSEqualRects(a: NSRect, b: NSRect) -> u8 { u8::from(rect_eq(a, b)) }
pub unsafe extern "C" fn NSEqualPoints(a: NSPoint, b: NSPoint) -> u8 { u8::from(point_eq(a, b)) }
pub unsafe extern "C" fn NSEqualSizes(a: NSSize, b: NSSize) -> u8 { u8::from(size_eq(a, b)) }
pub unsafe extern "C" fn NSIsEmptyRect(r: NSRect) -> u8 { u8::from(r.size.width <= 0.0 || r.size.height <= 0.0) }
pub unsafe extern "C" fn NSIntersectsRect(a: NSRect, b: NSRect) -> u8 {
    u8::from(NSIntersectionRect(a, b).size.width > 0.0)
}
pub unsafe extern "C" fn NSPointInRect(p: NSPoint, r: NSRect) -> u8 { u8::from(contains(r, p)) }
pub unsafe extern "C" fn NSMouseInRect(p: NSPoint, r: NSRect, flipped: u8) -> u8 {
    let _ = flipped;
    NSPointInRect(p, r)
}
pub unsafe extern "C" fn NSStringFromRect(r: NSRect) -> u64 {
    ns(&format!("{{{{{}, {}}}, {{{}, {}}}}}", r.origin.x, r.origin.y, r.size.width, r.size.height))
}
pub unsafe extern "C" fn NSStringFromPoint(p: NSPoint) -> u64 { ns(&format!("{{{}, {}}}", p.x, p.y)) }
pub unsafe extern "C" fn NSStringFromSize(s: NSSize) -> u64 { ns(&format!("{{{}, {}}}", s.width, s.height)) }
pub unsafe extern "C" fn NSRectFromString(s: u64) -> NSRect { parse_rect(&text(s)) }
pub unsafe extern "C" fn NSPointFromString(s: u64) -> NSPoint { let r = parse_rect(&text(s)); r.origin }
pub unsafe extern "C" fn NSSizeFromString(s: u64) -> NSSize { let r = parse_rect(&text(s)); r.size }

fn parse_rect(s: &str) -> NSRect {
    let nums: Vec<f64> = s.split(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-' || c == '+')).filter(|t| !t.is_empty()).filter_map(|t| t.parse().ok()).collect();
    match nums.as_slice() {
        [x, y, w, h] => rect(*x, *y, *w, *h),
        [x, y] => rect(*x, *y, 0.0, 0.0),
        _ => zero_rect(),
    }
}

pub unsafe extern "C" fn NSPerformService(_name: u64, _board: u64) -> u8 { 0 }
pub unsafe extern "C" fn NSAccessibilityPostNotification(_el: u64, _note: u64) {}
pub unsafe extern "C" fn NSAccessibilityPostNotificationWithUserInfo(_el: u64, _note: u64, _info: u64) {}
pub unsafe extern "C" fn NSAccessibilityRoleDescription(role: u64, _sub: u64) -> u64 { role }
pub unsafe extern "C" fn NSAccessibilityActionDescription(action: u64) -> u64 { action }
pub unsafe extern "C" fn NSAccessibilityUnignoredAncestor(el: u64) -> u64 { el }
pub unsafe extern "C" fn NSAccessibilityUnignoredChildren(children: u64) -> u64 { children }
pub unsafe extern "C" fn NSSetFocusRingStyle(_placement: i64) {}
pub unsafe extern "C" fn NSUpdateDynamicServices() {}

static KILL_RING: std::sync::LazyLock<Mutex<Vec<String>>> = std::sync::LazyLock::new(|| Mutex::new(Vec::new()));
static KILL_NEW_SEQ: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

pub unsafe extern "C" fn _NSInitializeKillRing() {
    KILL_RING.lock().unwrap_or_else(|e| e.into_inner()).clear();
    KILL_NEW_SEQ.store(true, std::sync::atomic::Ordering::Relaxed);
}
pub unsafe extern "C" fn _NSNewKillRingSequence() {
    KILL_NEW_SEQ.store(true, std::sync::atomic::Ordering::Relaxed);
}
pub unsafe extern "C" fn _NSSetKillRingToYankedState() {
    KILL_NEW_SEQ.store(true, std::sync::atomic::Ordering::Relaxed);
}
pub unsafe extern "C" fn _NSAppendToKillRing(s: u64) {
    let txt = text(s);
    if txt.is_empty() { return; }
    let mut ring = KILL_RING.lock().unwrap_or_else(|e| e.into_inner());
    if KILL_NEW_SEQ.swap(false, std::sync::atomic::Ordering::Relaxed) || ring.is_empty() {
        ring.push(txt);
        if ring.len() > 64 {
            ring.remove(0);
        }
    } else if let Some(last) = ring.last_mut() {
        last.push_str(&txt);
    }
}
pub unsafe extern "C" fn _NSYankFromKillRing() -> u64 {
    let s = KILL_RING.lock().unwrap_or_else(|e| e.into_inner()).last().cloned().unwrap_or_default();
    ns(&s)
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::frameworks::objc;
    use std::sync::atomic::{AtomicU64, Ordering};

    /// AppKit state is process-global (one NSApp, one event queue): run these one at a time.
    static SERIAL: Mutex<()> = Mutex::new(());

    static HIT: AtomicU64 = AtomicU64::new(0);
    static KEYS: Mutex<Vec<(u16, String, u64)>> = Mutex::new(Vec::new());
    static CLOSES: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    static ALLOW_CLOSE: AtomicU64 = AtomicU64::new(0);

    unsafe extern "C" fn draw_red(_: u64, _: u64, r: NSRect) {
        let c = unsafe { objc::msg_send(class("NSColor"), "redColor", &[]) };
        unsafe { objc::msg_send(c, "setFill", &[]) };
        NSRectFill(r);
    }
    unsafe extern "C" fn draw_blue(this: u64, _: u64, _r: NSRect) {
        let c = unsafe { objc::msg_send(class("NSColor"), "blueColor", &[]) };
        unsafe { objc::msg_send(c, "setFill", &[]) };
        let b = unsafe { get_r(this, "bounds") };
        NSRectFill(rect(0.0, 0.0, b.size.width, 10.0));
    }
    unsafe extern "C" fn mouse_down(this: u64, _: u64, _ev: u64) {
        HIT.store(this, Ordering::SeqCst);
    }
    unsafe extern "C" fn key_down(_: u64, _: u64, ev: u64) {
        let code = unsafe { objc::msg_send(ev, "keyCode", &[]) } as u16;
        let chars = text(unsafe { objc::msg_send(ev, "characters", &[]) });
        let mods = unsafe { objc::msg_send(ev, "modifierFlags", &[]) };
        KEYS.lock().unwrap().push((code, chars, mods));
    }
    unsafe extern "C" fn yes_(_: u64, _: u64) -> u64 { 1 }
    unsafe extern "C" fn should_close(_: u64, _: u64, _w: u64) -> u64 {
        CLOSES.lock().unwrap().push("should");
        ALLOW_CLOSE.load(Ordering::SeqCst)
    }
    unsafe extern "C" fn will_close(_: u64, _: u64, note: u64) {
        let name = text(unsafe { objc::msg_send(note, "name", &[]) });
        assert_eq!(name, "NSWindowWillCloseNotification");
        CLOSES.lock().unwrap().push("will");
    }

    fn test_view_class() -> u64 {
        ensure();
        if class("OBTestView") == 0 {
            let cls = objc::define_class("OBTestView", class("NSView"), 16);
            objc::add_method(cls, "drawRect:", draw_red as u64, "v@:{CGRect=dddd}", false);
            objc::add_method(cls, "mouseDown:", mouse_down as u64, "v@:@", false);
            objc::add_method(cls, "keyDown:", key_down as u64, "v@:@", false);
            objc::add_method(cls, "acceptsFirstResponder", yes_ as u64, "B@:", false);
            let flipped = objc::define_class("OBFlippedView", class("NSView"), 0);
            objc::add_method(flipped, "isFlipped", yes_ as u64, "B@:", false);
            let strip = objc::define_class("OBStripView", class("NSView"), 0);
            objc::add_method(strip, "drawRect:", draw_blue as u64, "v@:{CGRect=dddd}", false);
            let del = objc::define_class("OBTestWindowDelegate", 0, 0);
            objc::add_method(del, "windowShouldClose:", should_close as u64, "B@:@", false);
            objc::add_method(del, "windowWillClose:", will_close as u64, "v@:@", false);
        }
        class("OBTestView")
    }

    unsafe fn new_window(w: f64, h: f64) -> u64 {
        test_view_class();
        let win = unsafe { objc::msg_send(class("NSWindow"), "alloc", &[]) };
        let f: extern "C" fn(u64, u64, NSRect, u64, u64, u8) -> u64 = unsafe { std::mem::transmute(objc::resolve("_objc_msgSend").unwrap()) };
        let win = f(win, objc::selector("initWithContentRect:styleMask:backing:defer:"), rect(100.0, 100.0, w, h), 15, 2, 0);
        unsafe { objc::msg_send(win, "setReleasedWhenClosed:", &[0]) };
        // Tests check 1x pixels; don't depend on the scale of the machine's real display.
        window::on_scale(win, 1.0);
        win
    }

    #[test]
    fn fractional_display_scales_map_to_whole_mac_backing_factors() {
        use super::screen::mac_backing_scale;
        assert_eq!(mac_backing_scale(1.0), 1.0);
        assert_eq!(mac_backing_scale(0.5), 1.0);
        assert_eq!(mac_backing_scale(1.25), 2.0);
        assert_eq!(mac_backing_scale(1.5), 2.0);
        assert_eq!(mac_backing_scale(2.0), 2.0);
        assert_eq!(mac_backing_scale(2.5), 3.0);
        assert_eq!(mac_backing_scale(f64::NAN), 1.0);
    }
    unsafe fn new_view(cls: u64, r: NSRect) -> u64 {
        let v = unsafe { objc::msg_send(cls, "alloc", &[]) };
        unsafe { send_r(v, "initWithFrame:", r) }
    }

    #[test]
    fn offscreen_window_draws_view_pixels() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            let win = new_window(100.0, 80.0);
            let v = new_view(test_view_class(), rect(0.0, 0.0, 100.0, 80.0));
            objc::msg_send(win, "setContentView:", &[v]);
            objc::msg_send(win, "orderFront:", &[0]);
            let (pw, ph) = window::backing_size(win);
            assert_eq!((pw, ph), (100, 80));
            let px = window::backing_pixel(win, 50, 40);
            assert!(px[0] > 200 && px[1] < 40 && px[3] > 200, "center pixel {px:?}");
            // A child of a flipped view at y=0 sits at the top of its parent.
            let flipped = new_view(class("OBFlippedView"), rect(0.0, 0.0, 100.0, 80.0));
            let strip = new_view(class("OBStripView"), rect(0.0, 0.0, 100.0, 20.0));
            objc::msg_send(flipped, "addSubview:", &[strip]);
            objc::msg_send(win, "setContentView:", &[flipped]);
            objc::msg_send(win, "display", &[]);
            // Strip view draws a blue band in its own bottom 10 points (non-flipped):
            // window rows 10..20 from the top.
            let top = window::backing_pixel(win, 50, 15);
            let above = window::backing_pixel(win, 50, 5);
            assert!(top[2] > 200 && top[0] < 40, "blue band below the top {top:?}");
            assert!(above[2] < 40, "nothing above the band {above:?}");
            // The off-screen backend kept the presented frame.
            let sid = window::surface_of(win);
            let (frame, fw, fh) = backend::offscreen_frame(sid).expect("presented");
            assert_eq!((fw, fh), (100, 80));
            assert_eq!(frame.len(), 100 * 80 * 4);
            let info = backend::offscreen_info(sid).unwrap();
            assert!(info.decorated);
            objc::msg_send(win, "close", &[]);
        }
    }

    #[test]
    fn backend_events_reach_the_view() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            HIT.store(0, Ordering::SeqCst);
            KEYS.lock().unwrap().clear();
            let _app = app::shared();
            let win = new_window(100.0, 80.0);
            let content = objc::msg_send(win, "contentView", &[]);
            let left = new_view(test_view_class(), rect(0.0, 0.0, 40.0, 80.0));
            let right = new_view(test_view_class(), rect(40.0, 0.0, 60.0, 80.0));
            objc::msg_send(content, "addSubview:", &[left]);
            objc::msg_send(content, "addSubview:", &[right]);
            objc::msg_send(win, "makeKeyAndOrderFront:", &[0]);
            event::discard(u64::MAX);
            // Wayland-style coordinates: origin top left.
            input::pointer_enter(win, 70.0, 10.0);
            input::pointer_button(win, input::BTN_LEFT, true);
            input::pointer_button(win, input::BTN_LEFT, false);
            app::dispatch_pending();
            assert_eq!(HIT.load(Ordering::SeqCst), right, "mouseDown: hit-tested to the right view");
            assert_eq!(window::first_responder(win), right, "click made it first responder");
            // Keys: 'a' with Shift (evdev 30), then Ctrl→Command + 'c' (evdev 46).
            input::modifiers(input::mac_mods(true, false, false, false, false));
            input::key(win, 30, true, Some("A"), false);
            input::modifiers(0);
            input::key(win, 105, true, None, false); // left arrow
            app::dispatch_pending();
            let k = KEYS.lock().unwrap().clone();
            assert_eq!(k.len(), 2, "{k:?}");
            assert_eq!(k[0].0, 0x00);
            assert_eq!(k[0].1, "A");
            assert!(k[0].2 & keys::SHIFT != 0);
            assert_eq!(k[1].0, 0x7B);
            assert_eq!(k[1].1, "\u{F702}");
            assert!(k[1].2 & keys::FUNCTION != 0);
            objc::msg_send(win, "close", &[]);
        }
    }

    #[test]
    fn pasteboard_round_trip() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            ensure();
            let pb = objc::msg_send(class("NSPasteboard"), "generalPasteboard", &[]);
            let c0 = objc::msg_send(pb, "changeCount", &[]) as i64;
            let c1 = objc::msg_send(pb, "clearContents", &[]) as i64;
            assert!(c1 > c0);
            let ty = ns("public.utf8-plain-text");
            assert_eq!(objc::msg_send(pb, "setString:forType:", &[ns("héllo"), ty]) & 0xff, 1);
            assert_eq!(text(objc::msg_send(pb, "stringForType:", &[ty])), "héllo");
            // Legacy type name maps to the same UTI.
            assert_eq!(text(objc::msg_send(pb, "stringForType:", &[ns("NSStringPboardType")])), "héllo");
            let types = objc::msg_send(pb, "types", &[]);
            assert_eq!(objc::msg_send(types, "count", &[]), 1);
            let classes = array_of(&[class("NSString")]);
            let read = objc::msg_send(pb, "readObjectsForClasses:options:", &[classes, 0]);
            assert_eq!(text(objc::msg_send(read, "objectAtIndex:", &[0])), "héllo");
            // Items.
            let item = objc::msg_send(class("NSPasteboardItem"), "new", &[]);
            objc::msg_send(item, "setString:forType:", &[ns("x"), ns("public.html")]);
            objc::msg_send(pb, "clearContents", &[]);
            objc::msg_send(pb, "writeObjects:", &[array_of(&[item])]);
            assert_eq!(text(objc::msg_send(pb, "stringForType:", &[ns("public.html")])), "x");
        }
    }

    #[test]
    fn scale_factor_two() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            let win = new_window(50.0, 40.0);
            let v = new_view(test_view_class(), rect(10.0, 10.0, 20.0, 10.0));
            let content = objc::msg_send(win, "contentView", &[]);
            objc::msg_send(content, "addSubview:", &[v]);
            objc::msg_send(win, "orderFront:", &[0]);
            window::on_scale(win, 2.0);
            objc::msg_send(win, "display", &[]);
            assert_eq!(get_f(win, "backingScaleFactor"), 2.0);
            assert_eq!(window::backing_size(win), (100, 80));
            // View (10,10)-(30,20) in points; buffer y from the top: 40-20=20 → rows 40..60 at 2x.
            let inside = window::backing_pixel(win, 40, 50);
            let outside = window::backing_pixel(win, 10, 50);
            assert!(inside[0] > 200, "inside {inside:?}");
            assert!(outside[0] < 200 || outside[1] > 100, "outside {outside:?}");
            let b = send_r_rect(v, "convertRectToBacking:", rect(0.0, 0.0, 3.0, 4.0));
            assert_eq!((b.size.width, b.size.height), (6.0, 8.0));
            objc::msg_send(win, "close", &[]);
        }
    }

    unsafe fn send_r_rect(recv: u64, sel: &str, r: NSRect) -> NSRect {
        let f: extern "C" fn(u64, u64, NSRect) -> NSRect = unsafe { std::mem::transmute(objc::resolve("_objc_msgSend_stret").unwrap()) };
        f(recv, objc::selector(sel), r)
    }

    #[test]
    fn an_event_for_a_closed_window_has_no_window() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            let win = new_window(60.0, 40.0);
            objc::msg_send(win, "setReleasedWhenClosed:", &[0]);
            objc::msg_send(win, "makeKeyAndOrderFront:", &[0]);
            let n = objc::msg_send(win, "windowNumber", &[]) as i64;
            let ev = event::make_mouse(event::MOUSE_MOVED, 5.0, 5.0, win, n, 0, 0);
            assert_eq!(objc::msg_send(ev, "window", &[]), win);
            objc::msg_send(win, "close", &[]);
            assert_eq!(objc::msg_send(ev, "window", &[]), 0);
            objc::msg_send(app::shared(), "sendEvent:", &[ev]);
            objc::msg_send(win, "makeKeyAndOrderFront:", &[0]);
            assert!(window::all().contains(&win), "listed again when shown again");
            assert_eq!(objc::msg_send(ev, "window", &[]), win);
            objc::msg_send(win, "close", &[]);
        }
    }

    #[test]
    fn window_delegate_close_path() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            test_view_class();
            CLOSES.lock().unwrap().clear();
            let win = new_window(60.0, 40.0);
            let del = objc::msg_send(class("OBTestWindowDelegate"), "new", &[]);
            objc::msg_send(win, "setDelegate:", &[del]);
            objc::msg_send(win, "makeKeyAndOrderFront:", &[0]);
            assert_eq!(objc::msg_send(win, "isVisible", &[]) & 0xff, 1);
            // The compositor's close request goes through performClose: → windowShouldClose:.
            ALLOW_CLOSE.store(0, Ordering::SeqCst);
            window::on_close_request(win);
            assert_eq!(objc::msg_send(win, "isVisible", &[]) & 0xff, 1, "delegate said no");
            ALLOW_CLOSE.store(1, Ordering::SeqCst);
            window::on_close_request(win);
            assert_eq!(objc::msg_send(win, "isVisible", &[]) & 0xff, 0);
            assert_eq!(CLOSES.lock().unwrap().clone(), vec!["should", "should", "will"]);
        }
    }

    #[test]
    fn png_writer_and_nib_reader() {
        let png = backend::encode_png(&[255, 0, 0, 255, 0, 255, 0, 255], 2, 1);
        assert_eq!(&png[1..4], b"PNG");
        let (w, h, px, _) = crate::frameworks::coregraphics::cg::image::decode_encoded(&png).expect("decodes");
        assert_eq!((w, h), (2, 1));
        assert_eq!(&px[..8], &[255, 0, 0, 255, 0, 255, 0, 255]);
        // A real compiled nib when the extracted apps are on this machine.
        let p = "/home/jordan/obuntu-mac-work/apps/spotify/Spotify.app/Contents/Resources/English.lproj/MainMenu.nib";
        if let Ok(d) = std::fs::read(p) {
            let (n, classes) = nib::parse_ok(&d).expect("NIBArchive parses");
            assert!(n > 100);
            assert!(classes.iter().any(|c| c == "NSMenuItem"));
        }
    }

    #[test]
    fn symbols_resolve() {
        ensure();
        assert!(resolve("_NSApplicationMain").is_some());
        assert!(resolve("_NSApp").is_some());
        assert!(resolve("_OBJC_CLASS_$_NSWindow").is_some());
        assert!(resolve("_OBJC_METACLASS_$_NSView").is_some());
        let cell = resolve("_NSAccessibilityButtonRole").unwrap();
        assert_eq!(text(unsafe { *(cell as *const u64) }), "AXButton");
    }

    #[test]
    fn auto_layout_edge_pinning_siblings_and_scrollview_resize() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            let win = new_window(500.0, 400.0);
            let content = objc::msg_send(win, "contentView", &[]);

            // Zero-frame NSScrollView pinned to superview edges via NSLayoutAnchor
            let scroll = new_view(class("NSScrollView"), zero_rect());
            let doc = new_view(class("NSView"), zero_rect());
            objc::msg_send(scroll, "setDocumentView:", &[doc]);
            objc::msg_send(scroll, "setTranslatesAutoresizingMaskIntoConstraints:", &[0]);
            objc::msg_send(content, "addSubview:", &[scroll]);

            let c_lead = send_f_u64(
                objc::msg_send(scroll, "leadingAnchor", &[]),
                "constraintEqualToAnchor:constant:",
                objc::msg_send(content, "leadingAnchor", &[]),
                10.0,
            );
            let c_trail = send_f_u64(
                objc::msg_send(scroll, "trailingAnchor", &[]),
                "constraintEqualToAnchor:constant:",
                objc::msg_send(content, "trailingAnchor", &[]),
                -10.0,
            );
            let c_top = send_f_u64(
                objc::msg_send(scroll, "topAnchor", &[]),
                "constraintEqualToAnchor:constant:",
                objc::msg_send(content, "topAnchor", &[]),
                20.0,
            );
            let c_bot = send_f_u64(
                objc::msg_send(scroll, "bottomAnchor", &[]),
                "constraintEqualToAnchor:constant:",
                objc::msg_send(content, "bottomAnchor", &[]),
                -30.0,
            );

            // Centered badge view with explicit width/height constraints
            let badge = new_view(class("NSView"), zero_rect());
            objc::msg_send(badge, "setTranslatesAutoresizingMaskIntoConstraints:", &[0]);
            objc::msg_send(content, "addSubview:", &[badge]);
            let b_cx = objc::msg_send(
                objc::msg_send(badge, "centerXAnchor", &[]),
                "constraintEqualToAnchor:",
                &[objc::msg_send(content, "centerXAnchor", &[])],
            );
            let b_cy = objc::msg_send(
                objc::msg_send(badge, "centerYAnchor", &[]),
                "constraintEqualToAnchor:",
                &[objc::msg_send(content, "centerYAnchor", &[])],
            );
            let b_w = send_only_f(objc::msg_send(badge, "widthAnchor", &[]), "constraintEqualToConstant:", 120.0);
            let b_h = send_only_f(objc::msg_send(badge, "heightAnchor", &[]), "constraintEqualToConstant:", 40.0);

            let all_c = array_of(&[c_lead, c_trail, c_top, c_bot, b_cx, b_cy, b_w, b_h]);
            objc::msg_send(class("NSLayoutConstraint"), "activateConstraints:", &[all_c]);

            objc::msg_send(content, "layoutSubtreeIfNeeded", &[]);
            let sf = view::frame(scroll);
            // Non-flipped parent (500x400): top=20, bottom=30 -> height=350, origin.y=30
            assert!((sf.origin.x - 10.0).abs() < 0.5 && (sf.origin.y - 30.0).abs() < 0.5, "scroll origin {sf:?}");
            assert!((sf.size.width - 480.0).abs() < 0.5 && (sf.size.height - 350.0).abs() < 0.5, "scroll size {sf:?}");

            // NSScrollView -> NSClipView -> documentView propagation
            let clip = objc::msg_send(scroll, "contentView", &[]);
            let cf = view::frame(clip);
            let df = view::frame(doc);
            assert!((cf.size.width - 480.0).abs() < 0.5 && (cf.size.height - 350.0).abs() < 0.5, "clip {cf:?}");
            assert!((df.size.width - 480.0).abs() < 0.5 && (df.size.height - 350.0).abs() < 0.5, "doc {df:?}");

            let bf = view::frame(badge);
            assert!((bf.origin.x - 190.0).abs() < 0.5 && (bf.origin.y - 180.0).abs() < 0.5, "badge origin {bf:?}");
            assert!((bf.size.width - 120.0).abs() < 0.5 && (bf.size.height - 40.0).abs() < 0.5, "badge size {bf:?}");

            // Window resize updates Auto Layout frames cleanly
            window::on_configure(win, 700, 500, false, false, false);
            objc::msg_send(content, "layoutSubtreeIfNeeded", &[]);
            let sf2 = view::frame(scroll);
            assert!((sf2.size.width - 680.0).abs() < 0.5 && (sf2.size.height - 450.0).abs() < 0.5, "resized scroll {sf2:?}");
            objc::msg_send(win, "close", &[]);
        }
    }

    unsafe fn send_f_u64(recv: u64, sel: &str, a: u64, c: f64) -> u64 {
        let f: extern "C" fn(u64, u64, u64, f64) -> u64 = unsafe { std::mem::transmute(objc::resolve("_objc_msgSend").unwrap()) };
        f(recv, objc::selector(sel), a, c)
    }
    unsafe fn send_only_f(recv: u64, sel: &str, c: f64) -> u64 {
        let f: extern "C" fn(u64, u64, f64) -> u64 = unsafe { std::mem::transmute(objc::resolve("_objc_msgSend").unwrap()) };
        f(recv, objc::selector(sel), c)
    }

    #[test]
    fn stack_view_intrinsic_height_propagates_to_wrapper() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            let win = new_window(600.0, 400.0);
            let content = objc::msg_send(win, "contentView", &[]);

            // Matches Sketch's StatusStackView ([65, 144, 400, 0]) containing an edge-pinned NSStackView ([0, 0, 0, 0])
            let wrapper = new_view(class("NSView"), rect(65.0, 20.0, 400.0, 0.0));
            objc::msg_send(wrapper, "setTranslatesAutoresizingMaskIntoConstraints:", &[0]);
            objc::msg_send(content, "addSubview:", &[wrapper]);

            let lbl1 = objc::msg_send(class("NSTextField"), "labelWithString:", &[ns("Create or Open a Sketch Document")]);
            let lbl2 = objc::msg_send(class("NSTextField"), "labelWithString:", &[ns("Browse workspace templates and recent files")]);
            let btn = objc::msg_send(class("NSButton"), "buttonWithTitle:target:action:", &[ns("New Document"), 0, 0]);

            let stack = objc::msg_send(class("NSStackView"), "stackViewWithViews:", &[array_of(&[lbl1, lbl2, btn])]);
            objc::msg_send(stack, "setOrientation:", &[1]); // Vertical
            send_only_f(stack, "setSpacing:", 8.0);
            objc::msg_send(stack, "setTranslatesAutoresizingMaskIntoConstraints:", &[0]);
            objc::msg_send(wrapper, "addSubview:", &[stack]);

            let cx = objc::msg_send(
                objc::msg_send(wrapper, "centerXAnchor", &[]),
                "constraintEqualToAnchor:",
                &[objc::msg_send(content, "centerXAnchor", &[])],
            );
            let bot = send_f_u64(
                objc::msg_send(wrapper, "bottomAnchor", &[]),
                "constraintEqualToAnchor:constant:",
                objc::msg_send(content, "bottomAnchor", &[]),
                -20.0,
            );
            let s_l = objc::msg_send(objc::msg_send(stack, "leadingAnchor", &[]), "constraintEqualToAnchor:", &[objc::msg_send(wrapper, "leadingAnchor", &[])]);
            let s_r = objc::msg_send(objc::msg_send(stack, "trailingAnchor", &[]), "constraintEqualToAnchor:", &[objc::msg_send(wrapper, "trailingAnchor", &[])]);
            let s_t = objc::msg_send(objc::msg_send(stack, "topAnchor", &[]), "constraintEqualToAnchor:", &[objc::msg_send(wrapper, "topAnchor", &[])]);
            let s_b = objc::msg_send(objc::msg_send(stack, "bottomAnchor", &[]), "constraintEqualToAnchor:", &[objc::msg_send(wrapper, "bottomAnchor", &[])]);
            objc::msg_send(class("NSLayoutConstraint"), "activateConstraints:", &[array_of(&[cx, bot, s_l, s_r, s_t, s_b])]);

            objc::msg_send(content, "layoutSubtreeIfNeeded", &[]);
            let wf = view::frame(wrapper);
            let stf = view::frame(stack);
            assert!(wf.size.width >= 150.0 && wf.size.height >= 55.0, "wrapper got non-zero intrinsic frame {wf:?}");
            assert!((stf.size.height - wf.size.height).abs() < 1.0, "stack matches wrapper {stf:?} vs {wf:?}");
            let f1 = view::frame(lbl1);
            let f2 = view::frame(lbl2);
            let fb = view::frame(btn);
            // NSStackView is non-flipped (y=0 at bottom), so top-to-bottom arranged views have f1.y > f2.y > fb.y
            assert!(f1.origin.y > f2.origin.y && f2.origin.y > fb.origin.y, "vertical stack order (non-flipped): {f1:?}, {f2:?}, {fb:?}");
            objc::msg_send(win, "close", &[]);
        }
    }

    unsafe extern "C" fn ov_num_children(_: u64, _: u64, _ov: u64, item: u64) -> i64 {
        if item == 0 { 2 } else if text(item) == "Workspace" { 3 } else { 0 }
    }
    unsafe extern "C" fn ov_child(_: u64, _: u64, _ov: u64, idx: i64, item: u64) -> u64 {
        if item == 0 {
            if idx == 0 { ns("Workspace") } else { ns("Templates") }
        } else {
            ns(&format!("Doc {}", idx + 1))
        }
    }
    unsafe extern "C" fn ov_expandable(_: u64, _: u64, _ov: u64, item: u64) -> u8 {
        u8::from(text(item) == "Workspace")
    }
    unsafe extern "C" fn ov_view_for(_: u64, _: u64, _ov: u64, _col: u64, item: u64) -> u64 {
        unsafe { objc::msg_send(class("NSTextField"), "labelWithString:", &[item]) }
    }

    #[test]
    fn outline_view_reload_and_expand_materializes_rows() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            ensure();
            if class("OBOutlineDS") == 0 {
                let ds = objc::define_class("OBOutlineDS", 0, 0);
                objc::add_method(ds, "outlineView:numberOfChildrenOfItem:", ov_num_children as u64, "q@:@@", false);
                objc::add_method(ds, "outlineView:child:ofItem:", ov_child as u64, "@@:@q@", false);
                objc::add_method(ds, "outlineView:isItemExpandable:", ov_expandable as u64, "B@:@@", false);
                objc::add_method(ds, "outlineView:viewForTableColumn:item:", ov_view_for as u64, "@@:@@@", false);
            }
            let ds = objc::msg_send(class("OBOutlineDS"), "new", &[]);
            let ov = new_view(class("NSOutlineView"), rect(0.0, 0.0, 220.0, 300.0));
            let col = objc::msg_send(class("NSTableColumn"), "alloc", &[]);
            let col = objc::msg_send(col, "initWithIdentifier:", &[ns("MainCol")]);
            objc::msg_send(ov, "addTableColumn:", &[col]);
            objc::msg_send(ov, "setDataSource:", &[ds]);
            objc::msg_send(ov, "setDelegate:", &[ds]);
            objc::msg_send(ov, "reloadData", &[]);

            let rows0 = objc::msg_send(ov, "numberOfRows", &[]) as i64;
            assert_eq!(rows0, 2, "two top-level rows before expand");
            let root0 = objc::msg_send(ov, "itemAtRow:", &[0]);
            assert_eq!(text(root0), "Workspace");

            objc::msg_send(ov, "expandItem:", &[root0]);
            let rows1 = objc::msg_send(ov, "numberOfRows", &[]) as i64;
            assert_eq!(rows1, 5, "expanded Workspace adds 3 child rows");
            assert_eq!(text(objc::msg_send(ov, "itemAtRow:", &[1])), "Doc 1");
            assert_eq!(text(objc::msg_send(ov, "itemAtRow:", &[4])), "Templates");

            let subs = view::subviews(ov);
            assert!(subs.len() >= 5, "materialized row subviews {}", subs.len());
            let r1_rect: NSRect = {
                let f: extern "C" fn(u64, u64, i64) -> NSRect = std::mem::transmute(objc::resolve("_objc_msgSend_stret").unwrap());
                f(ov, objc::selector("rectOfRow:"), 1)
            };
            assert!(r1_rect.origin.y > 0.0 && r1_rect.size.height >= 16.0, "row 1 rect {r1_rect:?}");
        }
    }

    unsafe extern "C" fn cv_num_sections(_: u64, _: u64, _cv: u64) -> i64 { 1 }
    unsafe extern "C" fn cv_num_items(_: u64, _: u64, _cv: u64, _sec: i64) -> i64 { 5 }
    unsafe extern "C" fn cv_item_at(_: u64, _: u64, cv: u64, ip: u64) -> u64 {
        let item = unsafe { objc::msg_send(cv, "makeItemWithIdentifier:forIndexPath:", &[ns("Card"), ip]) };
        let idx = unsafe { objc::msg_send(ip, "item", &[]) } as i64;
        let v = unsafe { objc::msg_send(item, "view", &[]) };
        let lbl = unsafe { objc::msg_send(class("NSTextField"), "labelWithString:", &[ns(&format!("Card {idx}"))]) };
        unsafe { objc::msg_send(v, "addSubview:", &[lbl]) };
        item
    }

    #[test]
    fn collection_view_flow_layout_materializes_and_wraps_items() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            ensure();
            if class("OBCollDS") == 0 {
                let ds = objc::define_class("OBCollDS", 0, 0);
                objc::add_method(ds, "numberOfSectionsInCollectionView:", cv_num_sections as u64, "q@:@", false);
                objc::add_method(ds, "collectionView:numberOfItemsInSection:", cv_num_items as u64, "q@:@q", false);
                objc::add_method(ds, "collectionView:itemForRepresentedObjectAtIndexPath:", cv_item_at as u64, "@@:@@", false);
            }
            let scroll = new_view(class("NSScrollView"), rect(0.0, 0.0, 360.0, 300.0));
            let cv = new_view(class("NSCollectionView"), rect(0.0, 0.0, 360.0, 300.0));
            let flow = objc::msg_send(class("NSCollectionViewFlowLayout"), "new", &[]);
            send_s(flow, "setItemSize:", size(100.0, 80.0));
            send_only_f(flow, "setMinimumInteritemSpacing:", 10.0);
            send_only_f(flow, "setMinimumLineSpacing:", 12.0);
            {
                let f: extern "C" fn(u64, u64, controls::NSEdgeInsets) = std::mem::transmute(objc::resolve("_objc_msgSend").unwrap());
                f(flow, objc::selector("setSectionInset:"), controls::NSEdgeInsets { top: 10.0, left: 15.0, bottom: 10.0, right: 15.0 });
            }
            objc::msg_send(cv, "setCollectionViewLayout:", &[flow]);
            objc::msg_send(cv, "registerClass:forItemWithIdentifier:", &[class("NSCollectionViewItem"), ns("Card")]);
            let ds = objc::msg_send(class("OBCollDS"), "new", &[]);
            objc::msg_send(cv, "setDataSource:", &[ds]);
            objc::msg_send(scroll, "setDocumentView:", &[cv]);
            objc::msg_send(cv, "reloadData", &[]);

            // Width 360 - 15 - 15 = 330 -> 3 items per row (100 + 10 + 100 + 10 + 100 = 320), 2 rows for 5 items
            let subs = view::subviews(cv);
            assert_eq!(subs.len(), 5, "5 collection item views materialized");
            let f0 = view::frame(subs[0]);
            let f1 = view::frame(subs[1]);
            let f3 = view::frame(subs[3]);
            assert!((f0.origin.x - 15.0).abs() < 0.5 && (f0.origin.y - 10.0).abs() < 0.5, "item 0 {f0:?}");
            assert!((f1.origin.x - 125.0).abs() < 0.5 && (f1.origin.y - 10.0).abs() < 0.5, "item 1 {f1:?}");
            assert!((f3.origin.x - 15.0).abs() < 0.5 && (f3.origin.y - 102.0).abs() < 0.5, "item 3 wrapped {f3:?}");
        }
    }

    #[test]
    fn popup_button_box_splitview_and_toolbar_render_pixels() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            let win = new_window(420.0, 240.0);
            let bg: u64 = {
                let f: extern "C" fn(u64, u64, f64, f64, f64, f64) -> u64 =
                    std::mem::transmute(objc::resolve("_objc_msgSend").unwrap());
                f(class("NSColor"), objc::selector("colorWithSRGBRed:green:blue:alpha:"), 0.10, 0.10, 0.10, 1.0)
            };
            objc::msg_send(win, "setBackgroundColor:", &[bg]);

            // Attach a visible NSToolbar with an item and confirm non-overlapping content rect
            let tb = objc::msg_send(class("NSToolbar"), "alloc", &[]);
            let tb = objc::msg_send(tb, "initWithIdentifier:", &[ns("MainTB")]);
            objc::msg_send(tb, "insertItemWithItemIdentifier:atIndex:", &[ns("NSToolbarFlexibleSpaceItem"), 0]);
            objc::msg_send(win, "setToolbar:", &[tb]);

            let sv = new_view(class("NSSplitView"), rect(0.0, 0.0, 420.0, 202.0));
            objc::msg_send(sv, "setVertical:", &[1]);
            let left = new_view(class("NSView"), rect(0.0, 0.0, 180.0, 202.0));
            let right = new_view(class("NSView"), rect(181.0, 0.0, 239.0, 202.0));
            objc::msg_send(sv, "addArrangedSubview:", &[left]);
            objc::msg_send(sv, "addArrangedSubview:", &[right]);
            {
                let f: extern "C" fn(u64, u64, f32, i64) = std::mem::transmute(objc::resolve("_objc_msgSend").unwrap());
                f(sv, objc::selector("setHoldingPriority:forSubviewAtIndex:"), 270.0, 0);
                f(sv, objc::selector("setHoldingPriority:forSubviewAtIndex:"), 240.0, 1);
            }

            let pop = new_view(class("NSPopUpButton"), rect(12.0, 150.0, 150.0, 28.0));
            objc::msg_send(pop, "addItemWithTitle:", &[ns("Personal Workspace")]);
            objc::msg_send(pop, "addItemWithTitle:", &[ns("Team Workspace")]);
            objc::msg_send(pop, "selectItemAtIndex:", &[1]);
            assert_eq!(text(objc::msg_send(pop, "titleOfSelectedItem", &[])), "Team Workspace");
            objc::msg_send(left, "addSubview:", &[pop]);

            let sep = new_view(class("NSBox"), rect(12.0, 140.0, 150.0, 5.0));
            objc::msg_send(sep, "setBoxType:", &[2]); // NSBoxSeparator
            objc::msg_send(left, "addSubview:", &[sep]);

            objc::msg_send(win, "setContentView:", &[sv]);
            objc::msg_send(win, "orderFront:", &[0]);
            objc::msg_send(win, "display", &[]);

            // Content view sits below the 38pt toolbar without overlapping
            let sv_fr = view::frame(sv);
            assert!((sv_fr.size.height - 202.0).abs() < 0.5, "content sits below 38pt toolbar: {sv_fr:?}");

            // Holding priority: growing window from 420 -> 520 keeps left pane at 180pt while right pane absorbs +100pt
            let left_w0 = view::frame(left).size.width;
            window::on_configure(win, 520, 240, false, false, false);
            objc::msg_send(win, "display", &[]);
            let left_w1 = view::frame(left).size.width;
            let right_w1 = view::frame(right).size.width;
            assert!((left_w1 - left_w0).abs() < 1.0, "higher holding priority preserved left width: {left_w0} -> {left_w1}");
            assert!((left_w1 + 1.0 + right_w1 - 520.0).abs() < 1.0, "panes + divider span 520: {left_w1} + 1 + {right_w1}");

            // Verify NSPopUpButton rendered real visible pixels (brighter than 0.10 = 26 background)
            let mut bright_in_popup = 0usize;
            // Toolbar occupies top 38px; left pane has height 202px; pop is at y=[150..178] from bottom of left pane -> top_y=[38 + 24 .. 38 + 52] = [62..90]
            for py in 64..88 {
                for px in 16..158 {
                    let c = window::backing_pixel(win, px, py);
                    if c[0] > 34 || c[1] > 34 || c[2] > 34 {
                        bright_in_popup += 1;
                    }
                }
            }
            assert!(bright_in_popup > 80, "NSPopUpButton rendered bezel, title & chevron ({bright_in_popup} bright px)");

            // Verify NSSplitView divider rendered a crisp vertical line at x = left_w1
            let div_px = window::backing_pixel(win, left_w1.round() as i32, 120);
            let bg_px = window::backing_pixel(win, (left_w1.round() as i32) + 20, 120);
            assert!(div_px[0] != bg_px[0], "NSSplitView divider pixel {div_px:?} differs from pane background {bg_px:?}");

            objc::msg_send(win, "close", &[]);
        }
    }

    /// Teams takes its views apart while they are being told that their window closed.
    #[test]
    fn a_view_may_drop_its_subviews_while_leaving_its_window() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        ensure();
        static TOLD: AtomicU64 = AtomicU64::new(0);
        unsafe extern "C" fn drop_children(this: u64, _: u64, window: u64) {
            if window == 0 {
                for s in view::subviews(this) {
                    unsafe { objc::msg_send(s, "removeFromSuperview", &[]) }; // its last reference
                }
                TOLD.fetch_add(1, Ordering::SeqCst);
            }
        }
        let _ = sub("_TestDropsChildren", "NSView").inst("viewWillMoveToWindow:", drop_children as *const (), "v@:@");
        let new = |c: &str| unsafe { objc::msg_send(objc::msg_send(class(c), "alloc", &[]), "init", &[]) };
        let (root, parent) = (new("NSView"), new("_TestDropsChildren"));
        unsafe { objc::msg_send(root, "addSubview:", &[parent]) };
        for _ in 0..8 {
            let child = new("NSView");
            unsafe {
                objc::msg_send(parent, "addSubview:", &[child]);
                objc::msg_send(child, "release", &[]);
            }
        }
        let win = new("NSWindow");
        view::set_window(root, win);
        unsafe { objc::msg_send(parent, "removeFromSuperview", &[]) };
        assert_eq!(TOLD.load(Ordering::SeqCst), 1);
        assert!(view::subviews(parent).is_empty());
    }
}
