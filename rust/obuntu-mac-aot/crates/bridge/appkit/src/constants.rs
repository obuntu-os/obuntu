//! AppKit/Cocoa data constants, `NSString *const` globals, and geometry/runtime helpers.

use crate::state::extract_string;
use obuntu_abi_foundation::collections::nsarray_from_vec;
use obuntu_abi_foundation::init_foundation_classes;
use obuntu_abi_foundation::strings::nsstring_from_str;
use obuntu_abi_objc::runtime::{class_getName, objc_getClass, objc_release, ObjcClass};
use obuntu_abi_objc::selector::{intern_sel, sel_getName};
use obuntu_bridge_cg::{CGPoint, CGRect, CGSize};
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;

pub static NS_ZERO_POINT: CGPoint = CGPoint { x: 0.0, y: 0.0 };
pub static NS_ZERO_SIZE: CGSize = CGSize { width: 0.0, height: 0.0 };
pub static NS_ZERO_RECT: CGRect = CGRect::new(0.0, 0.0, 0.0, 0.0);

/// AppKit as it came with the macOS version this engine says it is (15.3).
static APPKIT_VERSION: f64 = 2575.4;
pub static NS_FONT_WEIGHT_ULTRA_LIGHT: f64 = -0.8;
pub static NS_FONT_WEIGHT_THIN: f64 = -0.6;
pub static NS_FONT_WEIGHT_LIGHT: f64 = -0.4;
pub static NS_FONT_WEIGHT_REGULAR: f64 = 0.0;
pub static NS_FONT_WEIGHT_MEDIUM: f64 = 0.23;
pub static NS_FONT_WEIGHT_SEMIBOLD: f64 = 0.3;
pub static NS_FONT_WEIGHT_BOLD: f64 = 0.4;
pub static NS_FONT_WEIGHT_HEAVY: f64 = 0.56;
pub static NS_FONT_WEIGHT_BLACK: f64 = 0.62;

pub extern "C" fn ns_accessibility_post_notification(
    _element: *mut c_void,
    _notification: *const c_void,
) {}

pub extern "C" fn ns_accessibility_post_notification_with_user_info(
    _element: *mut c_void,
    _notification: *const c_void,
    _user_info: *const c_void,
) {}

pub extern "C" fn ns_accessibility_unignored_ancestor(element: *mut c_void) -> *mut c_void {
    element
}

pub extern "C" fn ns_accessibility_unignored_children(
    original_children: *mut c_void,
) -> *mut c_void {
    if !original_children.is_null() {
        original_children
    } else {
        init_foundation_classes();
        nsarray_from_vec(Vec::new())
    }
}

pub extern "C" fn ns_inset_rect(rect: CGRect, dx: f64, dy: f64) -> CGRect {
    let w = rect.size.width - 2.0 * dx;
    let h = rect.size.height - 2.0 * dy;
    if w < 0.0 || h < 0.0 {
        NS_ZERO_RECT
    } else {
        CGRect::new(rect.origin.x + dx, rect.origin.y + dy, w, h)
    }
}

/// Parse Cocoa `NSRectFromString` formats such as `"{{10, 20}, {300, 400}}"`.
pub extern "C" fn ns_rect_from_string(str_ptr: *const c_void) -> CGRect {
    let s = extract_string(str_ptr);
    let nums: Vec<f64> = s
        .split(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-' || c == '+' || c == 'e' || c == 'E'))
        .filter(|tok| !tok.is_empty())
        .filter_map(|tok| tok.parse::<f64>().ok())
        .collect();
    if nums.len() >= 4 {
        CGRect::new(nums[0], nums[1], nums[2], nums[3])
    } else {
        NS_ZERO_RECT
    }
}

pub extern "C" fn ns_selector_from_string(str_ptr: *const c_void) -> *const c_char {
    let s = extract_string(str_ptr);
    if s.is_empty() {
        std::ptr::null()
    } else {
        intern_sel(&s)
    }
}

pub extern "C" fn ns_string_from_selector(sel: *const c_char) -> *mut c_void {
    init_foundation_classes();
    if sel.is_null() {
        return nsstring_from_str("");
    }
    let name = sel_getName(sel);
    if name.is_null() {
        return nsstring_from_str("");
    }
    let s = unsafe { CStr::from_ptr(name).to_string_lossy() };
    nsstring_from_str(&s)
}

pub fn resolve_class_by_name(s: &str) -> *const ObjcClass {
    if s.is_empty() {
        return std::ptr::null();
    }
    if let Ok(cname) = CString::new(s) {
        let cls = objc_getClass(cname.as_ptr());
        if !cls.is_null() {
            return cls;
        }
    }
    if let Some((module, name)) = s.split_once('.') {
        let mangled = format!("_TtC{}{}{}{}", module.len(), module, name.len(), name);
        if let Ok(cname) = CString::new(mangled) {
            let cls = objc_getClass(cname.as_ptr());
            if !cls.is_null() {
                return cls;
            }
        }
    }
    std::ptr::null()
}

pub extern "C" fn ns_class_from_string(str_ptr: *const c_void) -> *const ObjcClass {
    let s = extract_string(str_ptr);
    resolve_class_by_name(&s)
}

/// `NSStringFromProtocol`: the protocol's name, or nil for nil.
pub extern "C" fn ns_string_from_protocol(proto: *const c_void) -> *mut c_void {
    init_foundation_classes();
    if proto.is_null() {
        return std::ptr::null_mut();
    }
    let name = obuntu_abi_objc::protocol::protocol_getName(proto as _);
    if name.is_null() {
        return std::ptr::null_mut();
    }
    let s = unsafe { CStr::from_ptr(name).to_string_lossy() };
    obuntu_abi_objc::dispatch::objc_autorelease(nsstring_from_str(&s))
}

/// `NSProtocolFromString`: the registered protocol with that name, or nil.
pub extern "C" fn ns_protocol_from_string(name: *const c_void) -> *mut c_void {
    let s = crate::state::extract_string(name);
    if s.is_empty() {
        return std::ptr::null_mut();
    }
    let Ok(c) = std::ffi::CString::new(s) else { return std::ptr::null_mut() };
    obuntu_abi_objc::protocol::objc_getProtocol(c.as_ptr()) as *mut c_void
}

pub extern "C" fn ns_string_from_class(cls: *const ObjcClass) -> *mut c_void {
    init_foundation_classes();
    if cls.is_null() {
        return nsstring_from_str("");
    }
    let name = class_getName(cls);
    if name.is_null() {
        return nsstring_from_str("");
    }
    let s = unsafe { CStr::from_ptr(name).to_string_lossy() };
    nsstring_from_str(&s)
}

/// `NSSearchPathForDirectoriesInDomains`: the directory's locations in the requested domains
/// (see `obuntu_abi_foundation::system::search_dir_paths`); empty when it has none.
pub extern "C" fn ns_search_path_for_directories_in_domains(
    directory: usize,
    domain_mask: usize,
    expand_tilde: u8,
) -> *mut c_void {
    init_foundation_classes();
    let home = std::env::var("HOME").unwrap_or_default();
    let items: Vec<*mut c_void> = obuntu_abi_foundation::system::search_dir_paths(directory, domain_mask)
        .into_iter()
        .map(|resolved| {
            let shown = match resolved.strip_prefix(&home) {
                Some(rest) if expand_tilde == 0 && !home.is_empty() && (rest.is_empty() || rest.starts_with('/')) => format!("~{rest}"),
                _ => resolved,
            };
            nsstring_from_str(&shown)
        })
        .collect();
    let arr = nsarray_from_vec(items.clone());
    for s in items {
        objc_release(s);
    }
    arr
}

const STRING_CONST_SPECS: &[(&str, &str)] = &[
    ("_NSDefaultRunLoopMode", "kCFRunLoopDefaultMode"),
    ("_NSRunLoopCommonModes", "kCFRunLoopCommonModes"),
    ("_NSDeviceRGBColorSpace", "NSDeviceRGBColorSpace"),
    ("_NSDeviceWhiteColorSpace", "NSDeviceWhiteColorSpace"),
    ("_NSCalibratedRGBColorSpace", "NSCalibratedRGBColorSpace"),
    ("_NSNamedColorSpace", "NSNamedColorSpace"),
    ("_NSPatternColorSpace", "NSPatternColorSpace"),
    ("_NSAppearanceNameAqua", "NSAppearanceNameAqua"),
    ("_NSAppearanceNameDarkAqua", "NSAppearanceNameDarkAqua"),
    ("_NSAppearanceNameVibrantDark", "NSAppearanceNameVibrantDark"),
    ("_NSAppearanceNameVibrantLight", "NSAppearanceNameVibrantLight"),
    ("_NSPasteboardTypeHTML", "public.html"),
    ("_NSPasteboardTypePDF", "com.adobe.pdf"),
    ("_NSPasteboardTypeRTF", "public.rtf"),
    ("_NSPasteboardTypeRTFD", "com.apple.flat-rtfd"),
    ("_NSPasteboardTypeURL", "public.url"),
    ("_NSPasteboardTypeColor", "com.apple.cocoa.pasteboard.color"),
    ("_NSPasteboardTypeSound", "com.apple.cocoa.pasteboard.sound"),
    ("_NSPasteboardTypeTabularText", "public.utf8-tab-separated-values-text"),
    ("_NSPasteboardTypeMultipleTextSelection", "com.apple.cocoa.pasteboard.multiple-text-selection"),
    ("_NSPasteboardNameGeneral", "Apple CFPasteboard general"),
    ("_NSPasteboardNameDrag", "Apple CFPasteboard drag"),
    ("_NSPasteboardNameFind", "Apple CFPasteboard find"),
    ("_NSPasteboardNameFont", "Apple CFPasteboard font"),
    ("_NSPasteboardNameRuler", "Apple CFPasteboard ruler"),
    ("_NSStringPboardType", "NSStringPboardType"),
    ("_NSRTFPboardType", "NeXT Rich Text Format v1.0 pasteboard type"),
    ("_NSTIFFPboardType", "NeXT TIFF v4.0 pasteboard type"),
    ("_NSURLPboardType", "Apple URL pasteboard type"),
    ("_NSGeneralPboard", "Apple CFPasteboard general"),
    ("_NSDragPboard", "Apple CFPasteboard drag"),
    ("_NSFindPboard", "Apple CFPasteboard find"),
    ("_NSPasteboardTypeString", "public.utf8-plain-text"),
    ("_NSPasteboardTypePNG", "public.png"),
    ("_NSPasteboardTypeTIFF", "public.tiff"),
    ("_NSPasteboardTypeFileURL", "public.file-url"),
    ("_NSFilenamesPboardType", "NSFilenamesPboardType"),
    ("_NSWindowWillCloseNotification", "NSWindowWillCloseNotification"),
    ("_NSApplicationDidBecomeActiveNotification", "NSApplicationDidBecomeActiveNotification"),
    ("_NSApplicationDidResignActiveNotification", "NSApplicationDidResignActiveNotification"),
    ("_NSApplicationWillResignActiveNotification", "NSApplicationWillResignActiveNotification"),
    ("_NSApplicationWillTerminateNotification", "NSApplicationWillTerminateNotification"),
    ("_NSTextInputContextKeyboardSelectionDidChangeNotification", "NSTextInputContextKeyboardSelectionDidChangeNotification"),
    ("_NSPasteboardURLReadingContentsConformToTypesKey", "NSPasteboardURLReadingContentsConformToTypesKey"),
    ("_NSPasteboardURLReadingFileURLsOnlyKey", "NSPasteboardURLReadingFileURLsOnlyKey"),
    ("_NSURLIsAliasFileKey", "NSURLIsAliasFileKey"),
    ("_NSURLIsHiddenKey", "NSURLIsHiddenKey"),
    ("_NSURLIsReadableKey", "NSURLIsReadableKey"),
    ("_NSURLIsWritableKey", "NSURLIsWritableKey"),
    ("_kTISPropertyInputModeID", "TISPropertyInputModeID"),
    ("_kTISPropertyInputSourceIsASCIICapable", "TISPropertyInputSourceIsASCIICapable"),
    ("_kTISPropertyUnicodeKeyLayoutData", "TISPropertyUnicodeKeyLayoutData"),
    ("_kTISPropertyInputSourceCategory", "TISPropertyInputSourceCategory"),
    ("_kTISPropertyInputSourceType", "TISPropertyInputSourceType"),
    ("_kTISPropertyInputSourceIsEnableCapable", "TISPropertyInputSourceIsEnableCapable"),
    ("_kTISPropertyInputSourceIsSelectCapable", "TISPropertyInputSourceIsSelectCapable"),
    ("_kTISPropertyInputSourceIsEnabled", "TISPropertyInputSourceIsEnabled"),
    ("_kTISPropertyInputSourceIsSelected", "TISPropertyInputSourceIsSelected"),
    ("_kTISCategoryKeyboardInputSource", "TISCategoryKeyboardInputSource"),
    ("_kTISTypeKeyboardLayout", "TISTypeKeyboardLayout"),
    ("_kTISNotifyEnabledKeyboardInputSourcesChanged", "AppleEnabledInputSourcesChangedNotification"),
    ("_NSFontDescriptorSystemDesignDefault", "NSFontDescriptorSystemDesignDefault"),
    ("_NSFontDescriptorSystemDesignMonospaced", "NSFontDescriptorSystemDesignMonospaced"),
    ("_NSFontDescriptorSystemDesignRounded", "NSFontDescriptorSystemDesignRounded"),
    ("_NSFontDescriptorSystemDesignSerif", "NSFontDescriptorSystemDesignSerif"),
    ("_NSFontNameAttribute", "NSFontNameAttribute"),
    ("_NSFontFamilyAttribute", "NSFontFamilyAttribute"),
    ("_NSFontSizeAttribute", "NSFontSizeAttribute"),
    ("_NSFontFaceAttribute", "NSFontFaceAttribute"),
    ("_NSFontTraitsAttribute", "NSFontTraitsAttribute"),
    ("_NSFontSymbolicTrait", "NSFontSymbolicTrait"),
    ("_NSFontWeightTrait", "NSFontWeightTrait"),
    ("_NSFontAttributeName", "NSFont"),
    ("_NSTrackingAttributeName", "CTTracking"),
    ("_NSGlyphInfoAttributeName", "NSGlyphInfo"),
    ("_NSTextInputReplacementRangeAttributeName", "NSTextInputReplacementRangeAttributeName"),
    ("_NSMarkedClauseSegmentAttributeName", "NSMarkedClauseSegment"),
    ("_NSTextEffectAttributeName", "NSTextEffect"),
    ("_NSWritingDirectionAttributeName", "NSWritingDirection"),
    ("_NSToolTipAttributeName", "NSToolTip"),
    ("_NSCursorAttributeName", "NSCursor"),
    ("_NSLigatureAttributeName", "NSLigature"),
    ("_NSExpansionAttributeName", "NSExpansion"),
    ("_NSObliquenessAttributeName", "NSObliqueness"),
    ("_NSStrokeColorAttributeName", "NSStrokeColor"),
    ("_NSStrokeWidthAttributeName", "NSStrokeWidth"),
    ("_NSShadowAttributeName", "NSShadow"),
    ("_NSAttachmentAttributeName", "NSAttachment"),
    ("_NSSuperscriptAttributeName", "NSSuperScript"),
    ("_NSStrikethroughColorAttributeName", "NSStrikethroughColor"),
    ("_NSUnderlineColorAttributeName", "NSUnderlineColor"),
    // `NSTextContentType` values (autofill hints; the HTML autocomplete tokens).
    ("_NSTextContentTypeUsername", "username"),
    ("_NSTextContentTypePassword", "password"),
    ("_NSTextContentTypeOneTimeCode", "one-time-code"),
    ("_NSTextContentTypeNewPassword", "new-password"),
    ("_NSTextContentTypeName", "name"),
    ("_NSTextContentTypeNamePrefix", "honorific-prefix"),
    ("_NSTextContentTypeGivenName", "given-name"),
    ("_NSTextContentTypeMiddleName", "additional-name"),
    ("_NSTextContentTypeFamilyName", "family-name"),
    ("_NSTextContentTypeNameSuffix", "honorific-suffix"),
    ("_NSTextContentTypeNickname", "nickname"),
    ("_NSTextContentTypeJobTitle", "organization-title"),
    ("_NSTextContentTypeOrganizationName", "organization"),
    ("_NSTextContentTypeLocation", "location"),
    ("_NSTextContentTypeFullStreetAddress", "street-address"),
    ("_NSTextContentTypeStreetAddressLine1", "address-line1"),
    ("_NSTextContentTypeStreetAddressLine2", "address-line2"),
    ("_NSTextContentTypeAddressCity", "address-level2"),
    ("_NSTextContentTypeAddressState", "address-level1"),
    ("_NSTextContentTypeAddressCityAndState", "address-level1+2"),
    ("_NSTextContentTypeSublocality", "address-level3"),
    ("_NSTextContentTypeCountryName", "country-name"),
    ("_NSTextContentTypePostalCode", "postal-code"),
    ("_NSTextContentTypeTelephoneNumber", "tel"),
    ("_NSTextContentTypeEmailAddress", "email"),
    ("_NSTextContentTypeURL", "url"),
    ("_NSTextContentTypeCreditCardNumber", "cc-number"),
    ("_NSTextContentTypeCreditCardName", "cc-name"),
    ("_NSTextContentTypeCreditCardExpiration", "cc-exp"),
    ("_NSTextContentTypeCreditCardSecurityCode", "cc-csc"),
    ("_NSTextContentTypeDateTime", "date-time"),
    ("_NSTextContentTypeFlightNumber", "flight-number"),
    ("_NSTextContentTypeShipmentTrackingNumber", "shipment-tracking-number"),
    ("_NSTextContentTypeBirthdate", "bday"),
    ("_NSImageHintCTM", "NSImageHintCTM"),
    ("_NSImageHintInterpolation", "NSImageHintInterpolation"),
    ("_NSImageHintUserInterfaceLayoutDirection", "NSImageHintUserInterfaceLayoutDirection"),
    ("_NSImageNameApplicationIcon", "NSApplicationIcon"),
    ("_NSImageNameFolder", "NSFolder"),
    ("_NSAppearanceNameAccessibilityHighContrastAqua", "NSAppearanceNameAccessibilityHighContrastAqua"),
    ("_NSAppearanceNameAccessibilityHighContrastDarkAqua", "NSAppearanceNameAccessibilityHighContrastDarkAqua"),
    ("_NSWindowDidChangeOcclusionStateNotification", "NSWindowDidChangeOcclusionStateNotification"),
    ("_NSWindowDidBecomeKeyNotification", "NSWindowDidBecomeKeyNotification"),
    ("_NSWindowDidResignKeyNotification", "NSWindowDidResignKeyNotification"),
    ("_NSWindowDidBecomeMainNotification", "NSWindowDidBecomeMainNotification"),
    ("_NSWindowDidResignMainNotification", "NSWindowDidResignMainNotification"),
    ("_NSWindowDidResizeNotification", "NSWindowDidResizeNotification"),
    ("_NSWindowDidMoveNotification", "NSWindowDidMoveNotification"),
    ("_NSWindowDidExposeNotification", "NSWindowDidExposeNotification"),
    ("_NSWindowDidMiniaturizeNotification", "NSWindowDidMiniaturizeNotification"),
    ("_NSWindowDidDeminiaturizeNotification", "NSWindowDidDeminiaturizeNotification"),
    ("_NSApplicationDidFinishLaunchingNotification", "NSApplicationDidFinishLaunchingNotification"),
    ("_NSApplicationWillFinishLaunchingNotification", "NSApplicationWillFinishLaunchingNotification"),
    ("_NSApplicationWillBecomeActiveNotification", "NSApplicationWillBecomeActiveNotification"),
    ("_NSApplicationDidChangeOcclusionStateNotification", "NSApplicationDidChangeOcclusionStateNotification"),
    ("_NSViewFrameDidChangeNotification", "NSViewFrameDidChangeNotification"),
    ("_NSViewBoundsDidChangeNotification", "NSViewBoundsDidChangeNotification"),
    ("_NSDeviceColorSpaceName", "NSDeviceColorSpaceName"),
    ("_NSDeviceBitsPerSample", "NSDeviceBitsPerSample"),
    ("_NSDeviceIsScreen", "NSDeviceIsScreen"),
    ("_NSDeviceSize", "NSDeviceSize"),
    ("_NSDeviceResolution", "NSDeviceResolution"),
    ("_NSAccessibilityGroupRole", "AXGroup"),
    ("_NSAccessibilityMenuButtonRole", "AXMenuButton"),
    ("_NSAccessibilitySplitterRole", "AXSplitter"),
    ("_NSAccessibilityValueChangedNotification", "AXValueChanged"),
    ("_NSAllRomanInputSourcesLocaleIdentifier", "com.apple.Roman"),
    ("_NSAppearanceNameAccessibilityHighContrastVibrantDark", "NSAppearanceNameAccessibilityHighContrastVibrantDark"),
    ("_NSAppearanceNameAccessibilityHighContrastVibrantLight", "NSAppearanceNameAccessibilityHighContrastVibrantLight"),
    ("_NSApplicationDidUpdateNotification", "NSApplicationDidUpdateNotification"),
    ("_NSFileOwnerAccountName", "NSFileOwnerAccountName"),
    ("_NSFileType", "NSFileType"),
    ("_NSFileTypeSymbolicLink", "NSFileTypeSymbolicLink"),
    ("_NSFontFeatureSelectorIdentifierKey", "CTFeatureSelectorIdentifier"),
    ("_NSFontFeatureSettingsAttribute", "CTFontFeatureSettingsAttribute"),
    ("_NSFontFeatureTypeIdentifierKey", "CTFeatureTypeIdentifier"),
    ("_NSLocalizedFailureErrorKey", "NSLocalizedFailure"),
    ("_NSLocalizedRecoveryOptionsErrorKey", "NSLocalizedRecoveryOptions"),
    ("_NSLocalizedRecoverySuggestionErrorKey", "NSLocalizedRecoverySuggestion"),
    ("_NSMetadataItemFSNameKey", "kMDItemFSName"),
    ("_NSMetadataItemURLKey", "kMDItemURL"),
    ("_NSMetadataQueryDidUpdateNotification", "NSMetadataQueryDidUpdateNotification"),
    ("_NSMetadataQueryUbiquitousDataScope", "NSMetadataQueryUbiquitousDataScope"),
    ("_NSPrintHeaderAndFooter", "NSPrintHeaderAndFooter"),
    ("_NSPrintPanelAccessorySummaryItemDescriptionKey", "description"),
    ("_NSPrintPanelAccessorySummaryItemNameKey", "name"),
    ("_NSRecoveryAttempterErrorKey", "NSRecoveryAttempter"),
    ("_NSRegistrationDomain", "NSRegistrationDomain"),
    ("_NSStringEncodingErrorKey", "NSStringEncoding"),
    ("_NSStringTransformFullwidthToHalfwidth", "Fullwidth-Halfwidth"),
    ("_NSTextDidChangeNotification", "NSTextDidChangeNotification"),
    ("_NSTextStorageDidProcessEditingNotification", "NSTextStorageDidProcessEditingNotification"),
    ("_NSTextStorageWillProcessEditingNotification", "NSTextStorageWillProcessEditingNotification"),
    ("_NSTextViewDidChangeSelectionNotification", "NSTextViewDidChangeSelectionNotification"),
    ("_NSToolbarFlexibleSpaceItemIdentifier", "NSToolbarFlexibleSpaceItem"),
    ("_NSToolbarInspectorTrackingSeparatorItemIdentifier", "NSToolbarInspectorTrackingSeparatorItemIdentifier"),
    ("_NSToolbarPrintItemIdentifier", "NSToolbarPrintItem"),
    ("_NSToolbarSidebarTrackingSeparatorItemIdentifier", "NSToolbarSidebarTrackingSeparatorItemIdentifier"),
    ("_NSToolbarSpaceItemIdentifier", "NSToolbarSpaceItem"),
    ("_NSToolbarToggleInspectorItemIdentifier", "NSToolbarToggleInspectorItemIdentifier"),
    ("_NSToolbarToggleSidebarItemIdentifier", "NSToolbarToggleSidebarItemIdentifier"),
    ("_NSToolbarWritingToolsItemIdentifier", "NSToolbarWritingToolsItemIdentifier"),
    ("_NSTouchBarItemIdentifierFixedSpaceSmall", "NSTouchBarItemIdentifierFixedSpaceSmall"),
    ("_NSTouchBarItemIdentifierOtherItemsProxy", "NSTouchBarItemIdentifierOtherItemsProxy"),
    ("_NSURLContentTypeKey", "NSURLContentTypeKey"),
    ("_NSURLErrorKey", "NSURLErrorKey"),
    ("_NSURLIsExecutableKey", "NSURLIsExecutableKey"),
    ("_NSURLIsSymbolicLinkKey", "NSURLIsSymbolicLinkKey"),
    ("_NSURLIsUserImmutableKey", "NSURLIsUserImmutableKey"),
    ("_NSWindowDidExitVersionBrowserNotification", "NSWindowDidExitVersionBrowserNotification"),
    ("_NSWindowWillEnterVersionBrowserNotification", "NSWindowWillEnterVersionBrowserNotification"),
];

static NS_SPLIT_VIEW_ITEM_UNSPECIFIED_DIMENSION: f64 = -1.0;

static STRING_CONST_SLOTS: [AtomicUsize; STRING_CONST_SPECS.len()] = [const { AtomicUsize::new(0) }; STRING_CONST_SPECS.len()];
static STRING_CONST_INIT: OnceLock<()> = OnceLock::new();

pub extern "C" fn carbon_ua_zoom_enabled() -> u8 { 0 }
pub extern "C" fn carbon_ua_zoom_change_focus(_rect: *const c_void, _highlight: *const c_void, _change_type: u32) -> i32 { 0 }
pub fn init_string_constants() {
    STRING_CONST_INIT.get_or_init(|| {
        init_foundation_classes();
        for (idx, &(_, value)) in STRING_CONST_SPECS.iter().enumerate() {
            let ptr = nsstring_from_str(value) as usize;
            STRING_CONST_SLOTS[idx].store(ptr, Ordering::Release);
        }
    });
}

static SHARED_DOC_CTRL: AtomicUsize = AtomicUsize::new(0);

extern "C" fn doc_ctrl_init(obj: *mut c_void, _sel: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if !obj.is_null() {
        let _ = SHARED_DOC_CTRL.compare_exchange(0, obj as usize, Ordering::AcqRel, Ordering::Acquire);
    }
    obj
}
extern "C" fn doc_ctrl_shared(cls: *mut c_void, _sel: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let cur = SHARED_DOC_CTRL.load(Ordering::Acquire);
    if cur != 0 {
        return cur as *mut c_void;
    }
    let alloc_sel = obuntu_abi_objc::selector::intern_sel("alloc");
    let init_sel = obuntu_abi_objc::selector::intern_sel("init");
    let inst = obuntu_abi_objc::runtime::objc_msgSend(cls, alloc_sel, 0, 0, 0, 0);
    let inst = if !inst.is_null() {
        obuntu_abi_objc::runtime::objc_msgSend(inst, init_sel, 0, 0, 0, 0)
    } else {
        std::ptr::null_mut()
    };
    if !inst.is_null() {
        obuntu_abi_objc::runtime::objc_retain(inst);
        let _ = SHARED_DOC_CTRL.compare_exchange(0, inst as usize, Ordering::AcqRel, Ordering::Acquire);
    }
    SHARED_DOC_CTRL.load(Ordering::Acquire) as *mut c_void
}
static DOC_LIST: std::sync::OnceLock<std::sync::Mutex<Vec<usize>>> = std::sync::OnceLock::new();
fn doc_list() -> &'static std::sync::Mutex<Vec<usize>> {
    DOC_LIST.get_or_init(|| std::sync::Mutex::new(Vec::new()))
}

struct DocumentState {
    file_url: usize,
    file_type: usize,
    display_name: usize,
    window_controllers: Vec<usize>,
    change_count: isize,
}
static DOC_STATES: std::sync::OnceLock<std::sync::Mutex<HashMap<usize, DocumentState>>> = std::sync::OnceLock::new();
fn doc_states() -> &'static std::sync::Mutex<HashMap<usize, DocumentState>> {
    DOC_STATES.get_or_init(|| std::sync::Mutex::new(HashMap::new()))
}

extern "C" fn doc_init(obj: *mut c_void, _sel: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if !obj.is_null() {
        doc_states().lock().unwrap().entry(obj as usize).or_insert(DocumentState {
            file_url: 0,
            file_type: 0,
            display_name: 0,
            window_controllers: Vec::new(),
            change_count: 0,
        });
    }
    obj
}
extern "C" fn doc_init_with_type(obj: *mut c_void, _sel: *const c_char, ty: usize, _err: usize, _: usize, _: usize) -> *mut c_void {
    let init_sel = obuntu_abi_objc::selector::intern_sel("init");
    let res = obuntu_abi_objc::runtime::objc_msgSend(obj, init_sel, 0, 0, 0, 0);
    if !res.is_null() && ty != 0 {
        obuntu_abi_objc::runtime::objc_retain(ty as *mut c_void);
        if let Some(st) = doc_states().lock().unwrap().get_mut(&(res as usize)) {
            st.file_type = ty;
        }
    }
    res
}
extern "C" fn doc_file_url(obj: *mut c_void, _sel: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    doc_states().lock().unwrap().get(&(obj as usize)).map_or(std::ptr::null_mut(), |s| s.file_url as *mut c_void)
}
extern "C" fn doc_set_file_url(obj: *mut c_void, _sel: *const c_char, url: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if url != 0 { obuntu_abi_objc::runtime::objc_retain(url as *mut c_void); }
    doc_states().lock().unwrap().entry(obj as usize).or_insert(DocumentState { file_url: 0, file_type: 0, display_name: 0, window_controllers: Vec::new(), change_count: 0 }).file_url = url;
    std::ptr::null_mut()
}
extern "C" fn doc_file_type(obj: *mut c_void, _sel: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    doc_states().lock().unwrap().get(&(obj as usize)).map_or(std::ptr::null_mut(), |s| s.file_type as *mut c_void)
}
extern "C" fn doc_set_file_type(obj: *mut c_void, _sel: *const c_char, ty: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if ty != 0 { obuntu_abi_objc::runtime::objc_retain(ty as *mut c_void); }
    doc_states().lock().unwrap().entry(obj as usize).or_insert(DocumentState { file_url: 0, file_type: 0, display_name: 0, window_controllers: Vec::new(), change_count: 0 }).file_type = ty;
    std::ptr::null_mut()
}
extern "C" fn doc_display_name(obj: *mut c_void, _sel: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let cur = doc_states().lock().unwrap().get(&(obj as usize)).map_or(0, |s| s.display_name);
    if cur != 0 { return cur as *mut c_void; }
    obuntu_abi_foundation::strings::nsstring_from_str("Untitled")
}
extern "C" fn doc_set_display_name(obj: *mut c_void, _sel: *const c_char, name: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if name != 0 { obuntu_abi_objc::runtime::objc_retain(name as *mut c_void); }
    doc_states().lock().unwrap().entry(obj as usize).or_insert(DocumentState { file_url: 0, file_type: 0, display_name: 0, window_controllers: Vec::new(), change_count: 0 }).display_name = name;
    std::ptr::null_mut()
}
extern "C" fn doc_window_controllers(obj: *mut c_void, _sel: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let vcs: Vec<*mut c_void> = doc_states().lock().unwrap().get(&(obj as usize))
        .map(|s| s.window_controllers.iter().map(|&p| p as *mut c_void).collect())
        .unwrap_or_default();
    obuntu_abi_foundation::collections::nsarray_from_vec(vcs)
}
extern "C" fn doc_add_window_controller(obj: *mut c_void, _sel: *const c_char, wc: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if wc != 0 {
        obuntu_abi_objc::runtime::objc_retain(wc as *mut c_void);
        let mut map = doc_states().lock().unwrap();
        let st = map.entry(obj as usize).or_insert(DocumentState { file_url: 0, file_type: 0, display_name: 0, window_controllers: Vec::new(), change_count: 0 });
        if !st.window_controllers.contains(&wc) {
            st.window_controllers.push(wc);
        }
        drop(map);
        obuntu_abi_objc::runtime::objc_msgSend(wc as *mut c_void, obuntu_abi_objc::selector::intern_sel("setDocument:"), obj as usize, 0, 0, 0);
    }
    std::ptr::null_mut()
}
extern "C" fn doc_remove_window_controller(obj: *mut c_void, _sel: *const c_char, wc: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if let Some(st) = doc_states().lock().unwrap().get_mut(&(obj as usize)) {
        st.window_controllers.retain(|&p| p != wc);
    }
    std::ptr::null_mut()
}
extern "C" fn doc_show_windows(obj: *mut c_void, _sel: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let wcs: Vec<usize> = doc_states().lock().unwrap().get(&(obj as usize))
        .map(|s| s.window_controllers.clone())
        .unwrap_or_default();
    let show_sel = obuntu_abi_objc::selector::intern_sel("showWindow:");
    for wc in wcs {
        obuntu_abi_objc::runtime::objc_msgSend(wc as *mut c_void, show_sel, obj as usize, 0, 0, 0);
    }
    std::ptr::null_mut()
}
extern "C" fn doc_is_edited(obj: *mut c_void, _sel: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let edited = doc_states().lock().unwrap().get(&(obj as usize)).is_some_and(|s| s.change_count != 0);
    usize::from(edited) as *mut c_void
}
extern "C" fn doc_update_change_count(obj: *mut c_void, _sel: *const c_char, change: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if let Some(st) = doc_states().lock().unwrap().get_mut(&(obj as usize)) {
        match change {
            0 => st.change_count += 1,
            1 => st.change_count = (st.change_count - 1).max(0),
            2 | 4 => st.change_count = 0,
            _ => {}
        }
    }
    std::ptr::null_mut()
}
extern "C" fn doc_ctrl_documents(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let docs: Vec<*mut c_void> = doc_list().lock().unwrap().iter().map(|&p| p as *mut c_void).collect();
    obuntu_abi_foundation::collections::nsarray_from_vec(docs)
}
extern "C" fn doc_ctrl_current_doc(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    doc_list().lock().unwrap().last().copied().unwrap_or(0) as *mut c_void
}
extern "C" fn doc_ctrl_add_doc(_: *mut c_void, _: *const c_char, doc: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if doc != 0 {
        obuntu_abi_objc::runtime::objc_retain(doc as *mut c_void);
        let mut list = doc_list().lock().unwrap();
        if !list.contains(&doc) { list.push(doc); }
    }
    std::ptr::null_mut()
}
extern "C" fn doc_ctrl_remove_doc(_: *mut c_void, _: *const c_char, doc: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    doc_list().lock().unwrap().retain(|&p| p != doc);
    std::ptr::null_mut()
}
extern "C" fn doc_ctrl_new_document(ctrl: *mut c_void, _: *const c_char, _sender: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut err: *mut c_void = std::ptr::null_mut();
    let _ = obuntu_abi_objc::runtime::objc_msgSend(
        ctrl,
        obuntu_abi_objc::selector::intern_sel("openUntitledDocumentAndDisplay:error:"),
        1,
        &mut err as *mut *mut c_void as usize,
        0,
        0,
    );
    std::ptr::null_mut()
}
extern "C" fn doc_ctrl_open_untitled(ctrl: *mut c_void, _: *const c_char, display: usize, err: usize, _: usize, _: usize) -> *mut c_void {
    let ty = obuntu_abi_objc::runtime::objc_msgSend(ctrl, obuntu_abi_objc::selector::intern_sel("defaultType"), 0, 0, 0, 0);
    let doc = obuntu_abi_objc::runtime::objc_msgSend(
        ctrl,
        obuntu_abi_objc::selector::intern_sel("makeUntitledDocumentOfType:error:"),
        ty as usize,
        err,
        0,
        0,
    );
    if !doc.is_null() {
        obuntu_abi_objc::runtime::objc_msgSend(ctrl, obuntu_abi_objc::selector::intern_sel("addDocument:"), doc as usize, 0, 0, 0);
        obuntu_abi_objc::runtime::objc_msgSend(doc, obuntu_abi_objc::selector::intern_sel("makeWindowControllers"), 0, 0, 0, 0);
        if display != 0 {
            obuntu_abi_objc::runtime::objc_msgSend(doc, obuntu_abi_objc::selector::intern_sel("showWindows"), 0, 0, 0, 0);
        }
    }
    doc
}
extern "C" fn doc_ctrl_make_untitled(ctrl: *mut c_void, _: *const c_char, ty: usize, err: usize, _: usize, _: usize) -> *mut c_void {
    let cls = obuntu_abi_objc::runtime::objc_msgSend(ctrl, obuntu_abi_objc::selector::intern_sel("documentClassForType:"), ty, 0, 0, 0);
    let cls = if cls.is_null() {
        objc_getClass(c"NSDocument".as_ptr()) as *mut c_void
    } else {
        cls
    };
    let inst = obuntu_abi_objc::runtime::objc_msgSend(cls, obuntu_abi_objc::selector::intern_sel("alloc"), 0, 0, 0, 0);
    if inst.is_null() { return std::ptr::null_mut(); }
    obuntu_abi_objc::runtime::objc_msgSend(inst, obuntu_abi_objc::selector::intern_sel("initWithType:error:"), ty, err, 0, 0)
}
struct DocTypeEntry {
    name: String,
    class_name: String,
    role: String,
    content_types: Vec<String>,
}

fn info_document_types() -> Vec<DocTypeEntry> {
    init_foundation_classes();
    let bcls = objc_getClass(c"NSBundle".as_ptr());
    if bcls.is_null() {
        return Vec::new();
    }
    let main_b = obuntu_abi_objc::runtime::objc_msgSend(bcls as *mut c_void, obuntu_abi_objc::selector::intern_sel("mainBundle"), 0, 0, 0, 0);
    if main_b.is_null() {
        return Vec::new();
    }
    let key = nsstring_from_str("CFBundleDocumentTypes");
    let arr = obuntu_abi_objc::runtime::objc_msgSend(main_b, obuntu_abi_objc::selector::intern_sel("objectForInfoDictionaryKey:"), key as usize, 0, 0, 0);
    if arr.is_null() {
        return Vec::new();
    }
    let count = obuntu_abi_objc::runtime::objc_msgSend(arr, obuntu_abi_objc::selector::intern_sel("count"), 0, 0, 0, 0) as usize;
    let obj_at = obuntu_abi_objc::selector::intern_sel("objectAtIndex:");
    let obj_for_key = obuntu_abi_objc::selector::intern_sel("objectForKey:");
    let k_name = nsstring_from_str("CFBundleTypeName") as usize;
    let k_cls = nsstring_from_str("NSDocumentClass") as usize;
    let k_role = nsstring_from_str("CFBundleTypeRole") as usize;
    let k_cts = nsstring_from_str("LSItemContentTypes") as usize;
    let mut out = Vec::new();
    for i in 0..count {
        let dict = obuntu_abi_objc::runtime::objc_msgSend(arr, obj_at, i, 0, 0, 0);
        if dict.is_null() {
            continue;
        }
        let name = extract_string(obuntu_abi_objc::runtime::objc_msgSend(dict, obj_for_key, k_name, 0, 0, 0));
        let class_name = extract_string(obuntu_abi_objc::runtime::objc_msgSend(dict, obj_for_key, k_cls, 0, 0, 0));
        let role = extract_string(obuntu_abi_objc::runtime::objc_msgSend(dict, obj_for_key, k_role, 0, 0, 0));
        let mut content_types = Vec::new();
        let cts = obuntu_abi_objc::runtime::objc_msgSend(dict, obj_for_key, k_cts, 0, 0, 0);
        if !cts.is_null() {
            let n = obuntu_abi_objc::runtime::objc_msgSend(cts, obuntu_abi_objc::selector::intern_sel("count"), 0, 0, 0, 0) as usize;
            for j in 0..n {
                let s = extract_string(obuntu_abi_objc::runtime::objc_msgSend(cts, obj_at, j, 0, 0, 0));
                if !s.is_empty() {
                    content_types.push(s);
                }
            }
        }
        if !class_name.is_empty() {
            out.push(DocTypeEntry { name, class_name, role, content_types });
        }
    }
    out
}

pub fn has_editor_document_types() -> bool {
    info_document_types().iter().any(|e| e.role.is_empty() || e.role == "Editor")
}

extern "C" fn doc_ctrl_default_type(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let entries = info_document_types();
    let chosen = entries
        .iter()
        .find(|e| e.role.is_empty() || e.role == "Editor")
        .or_else(|| entries.first());
    match chosen {
        Some(e) if !e.name.is_empty() => nsstring_from_str(&e.name),
        Some(e) if !e.content_types.is_empty() => nsstring_from_str(&e.content_types[0]),
        _ => std::ptr::null_mut(),
    }
}

extern "C" fn doc_ctrl_document_class_for_type(_: *mut c_void, _: *const c_char, ty: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let wanted = extract_string(ty as *const c_void);
    let entries = info_document_types();
    let found = entries
        .iter()
        .find(|e| !wanted.is_empty() && (e.name == wanted || e.content_types.iter().any(|c| c == &wanted)))
        .or_else(|| entries.iter().find(|e| e.role.is_empty() || e.role == "Editor"))
        .or_else(|| entries.first());
    match found {
        Some(e) => resolve_class_by_name(&e.class_name) as *mut c_void,
        None => std::ptr::null_mut(),
    }
}

extern "C" fn doc_ctrl_document_class_names(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut names = Vec::new();
    for e in info_document_types() {
        if !names.contains(&e.class_name) {
            names.push(e.class_name);
        }
    }
    let objs: Vec<*mut c_void> = names.iter().map(|s| nsstring_from_str(s)).collect();
    obuntu_abi_foundation::collections::nsarray_from_vec(objs)
}

extern "C" fn doc_ctrl_nil(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    std::ptr::null_mut()
}
extern "C" fn doc_ctrl_empty_arr(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    obuntu_abi_foundation::collections::nsarray_from_vec(Vec::new())
}

extern "C" fn ruler_init_with_scroll_view(
    this: *mut c_void,
    _: *const c_char,
    scroll_view: usize,
    orientation: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    let sel = obuntu_abi_objc::selector::intern_sel("initWithFrame:");
    let cls = obuntu_abi_objc::runtime::object_getClass(this as *const c_void);
    let imp = obuntu_abi_objc::runtime::class_getMethodImplementation(cls, sel);
    let frame_bytes: Vec<u8> = [0.0f64, 0.0, 32.0, 200.0]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    let made = obuntu_abi_foundation::invocation::call_typed(
        this,
        sel,
        imp,
        b"@@:{CGRect={CGPoint=dd}{CGSize=dd}}",
        &[frame_bytes],
    );
    let this = u64::from_le_bytes(made.try_into().unwrap_or_default()) as *mut c_void;
    if this.is_null() {
        return std::ptr::null_mut();
    }
    obuntu_abi_foundation::props::store(this, "scrollView", obuntu_abi_foundation::props::Kind::Assign, scroll_view as u64);
    obuntu_abi_foundation::props::store(this, "orientation", obuntu_abi_foundation::props::Kind::Int, orientation as u64);
    obuntu_abi_foundation::props::store(this, "ruleThickness", obuntu_abi_foundation::props::Kind::Real, 16.0f64.to_bits());
    if scroll_view != 0 {
        let doc = obuntu_abi_objc::runtime::objc_msgSend(
            scroll_view as *mut c_void,
            obuntu_abi_objc::selector::intern_sel("documentView"),
            0, 0, 0, 0,
        );
        if !doc.is_null() {
            obuntu_abi_foundation::props::store(this, "clientView", obuntu_abi_foundation::props::Kind::Assign, doc as u64);
        }
    }
    this
}

extern "C" fn ruler_required_thickness(this: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> f64 {
    f64::from_bits(obuntu_abi_foundation::props::load_or(this, "ruleThickness", 16.0f64.to_bits()))
}

extern "C" fn ruler_invalidate_hash_marks(this: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    obuntu_abi_objc::runtime::objc_msgSend(this, obuntu_abi_objc::selector::intern_sel("setNeedsDisplay:"), 1, 0, 0, 0);
    std::ptr::null_mut()
}

pub fn register_constant_symbols(syms: &mut HashMap<&'static str, usize>) {
    init_string_constants();
    syms.insert("_NSAppKitVersionNumber", &raw const APPKIT_VERSION as usize);
    syms.insert(
        "_NSSplitViewItemUnspecifiedDimension",
        (&NS_SPLIT_VIEW_ITEM_UNSPECIFIED_DIMENSION as *const f64) as usize,
    );
    for (idx, &(sym, _)) in STRING_CONST_SPECS.iter().enumerate() {
        syms.insert(sym, (&STRING_CONST_SLOTS[idx] as *const AtomicUsize) as usize);
    }
    let ns_obj = objc_getClass(b"NSObject\0".as_ptr() as *const c_char);
    let ns_view = objc_getClass(b"NSView\0".as_ptr() as *const c_char);
    let ns_control = objc_getClass(b"NSControl\0".as_ptr() as *const c_char);
    let ns_vc = objc_getClass(b"NSViewController\0".as_ptr() as *const c_char);
    let extra_specs: [(&str, *const ObjcClass); 22] = [
        ("NSColorSpace", ns_obj),
        ("NSColorSampler", ns_obj),
        ("NSDocument", ns_obj),
        ("NSDocumentController", ns_obj),
        ("NSTextInputContext", ns_obj),
        ("NSFileWrapper", ns_obj),
        ("NSMetadataQuery", ns_obj),
        ("NSRulerView", if !ns_view.is_null() { ns_view } else { ns_obj }),
        ("NSRulerMarker", ns_obj),
        ("NSRuleEditor", if !ns_control.is_null() { ns_control } else { ns_obj }),
        ("NSSplitViewItemAccessoryViewController", if !ns_vc.is_null() { ns_vc } else { ns_obj }),
        ("NSTextFinder", ns_obj),
        ("NSColorList", ns_obj),
        ("NSUserUnixTask", ns_obj),
        ("NSFileAccessIntent", ns_obj),
        ("NSScriptCommand", ns_obj),
        ("NSScriptObjectSpecifier", ns_obj),
        ("NSTouchBar", ns_obj),
        ("NSSliderTouchBarItem", ns_obj),
        ("NSTextContentManager", ns_obj),
        ("NSTextLayoutFragment", ns_obj),
        ("QLPreviewView", if !ns_view.is_null() { ns_view } else { ns_obj }),
    ];
    for (cls_name, super_cls) in extra_specs {
        let cn = CString::new(cls_name).unwrap();
        let existing = objc_getClass(cn.as_ptr());
        let cls = if !existing.is_null() {
            existing
        } else {
            let c = obuntu_abi_objc::runtime::objc_allocateClassPair(super_cls, cn.as_ptr(), 0);
            obuntu_abi_objc::runtime::objc_registerClassPair(c);
            c as *const ObjcClass
        };
        if cls_name == "NSRulerView" {
            let cm = cls as *mut ObjcClass;
            obuntu_abi_foundation::props::property(cm, "scrollView", obuntu_abi_foundation::props::Kind::Assign, None, 0);
            obuntu_abi_foundation::props::property(cm, "clientView", obuntu_abi_foundation::props::Kind::Assign, None, 0);
            obuntu_abi_foundation::props::property(cm, "accessoryView", obuntu_abi_foundation::props::Kind::Strong, None, 0);
            obuntu_abi_foundation::props::property(cm, "orientation", obuntu_abi_foundation::props::Kind::Int, None, 0);
            obuntu_abi_foundation::props::property(cm, "ruleThickness", obuntu_abi_foundation::props::Kind::Real, None, 16.0f64.to_bits());
            obuntu_abi_foundation::props::property(cm, "reservedThicknessForMarkers", obuntu_abi_foundation::props::Kind::Real, None, 0);
            obuntu_abi_foundation::props::property(cm, "reservedThicknessForAccessoryView", obuntu_abi_foundation::props::Kind::Real, None, 0);
            obuntu_abi_foundation::props::property(cm, "originOffset", obuntu_abi_foundation::props::Kind::Real, None, 0);
            obuntu_abi_foundation::props::property(cm, "markers", obuntu_abi_foundation::props::Kind::Strong, None, 0);
            obuntu_abi_objc::runtime::class_addMethod(cm, obuntu_abi_objc::selector::intern_sel("initWithScrollView:orientation:"), ruler_init_with_scroll_view as *const c_void, std::ptr::null());
            obuntu_abi_objc::runtime::class_addMethod(cm, obuntu_abi_objc::selector::intern_sel("requiredThickness"), ruler_required_thickness as *const c_void, std::ptr::null());
            obuntu_abi_objc::runtime::class_addMethod(cm, obuntu_abi_objc::selector::intern_sel("invalidateHashMarks"), ruler_invalidate_hash_marks as *const c_void, std::ptr::null());
            obuntu_abi_objc::runtime::class_addMethod(cm, obuntu_abi_objc::selector::intern_sel("drawHashMarksAndLabelsInRect:"), doc_ctrl_nil as *const c_void, std::ptr::null());
        }
        if cls_name == "NSTextFinder" {
            let cm = cls as *mut ObjcClass;
            obuntu_abi_foundation::props::property(cm, "client", obuntu_abi_foundation::props::Kind::Assign, None, 0);
            obuntu_abi_foundation::props::property(cm, "findBarContainer", obuntu_abi_foundation::props::Kind::Assign, None, 0);
            obuntu_abi_foundation::props::property(cm, "incrementalSearchingEnabled", obuntu_abi_foundation::props::Kind::Int, Some("isIncrementalSearchingEnabled"), 0);
            obuntu_abi_foundation::props::property(cm, "incrementalSearchingShouldDimContentView", obuntu_abi_foundation::props::Kind::Int, None, 0);
            obuntu_abi_objc::runtime::class_addMethod(cm, obuntu_abi_objc::selector::intern_sel("noteClientStringWillChange"), doc_ctrl_nil as *const c_void, std::ptr::null());
            obuntu_abi_objc::runtime::class_addMethod(cm, obuntu_abi_objc::selector::intern_sel("performAction:"), doc_ctrl_nil as *const c_void, std::ptr::null());
            obuntu_abi_objc::runtime::class_addMethod(cm, obuntu_abi_objc::selector::intern_sel("validateAction:"), doc_ctrl_nil as *const c_void, std::ptr::null());
        }
        if cls_name == "NSDocument" {
            let cm = cls as *mut ObjcClass;
            let add = |s: &str, f: *const c_void| {
                obuntu_abi_objc::runtime::class_addMethod(cm, obuntu_abi_objc::selector::intern_sel(s), f, std::ptr::null());
            };
            add("init", doc_init as *const c_void);
            add("initWithType:error:", doc_init_with_type as *const c_void);
            add("fileURL", doc_file_url as *const c_void);
            add("setFileURL:", doc_set_file_url as *const c_void);
            add("fileType", doc_file_type as *const c_void);
            add("setFileType:", doc_set_file_type as *const c_void);
            add("displayName", doc_display_name as *const c_void);
            add("setDisplayName:", doc_set_display_name as *const c_void);
            add("windowControllers", doc_window_controllers as *const c_void);
            add("addWindowController:", doc_add_window_controller as *const c_void);
            add("removeWindowController:", doc_remove_window_controller as *const c_void);
            add("makeWindowControllers", doc_ctrl_nil as *const c_void);
            add("showWindows", doc_show_windows as *const c_void);
            add("isDocumentEdited", doc_is_edited as *const c_void);
            add("updateChangeCount:", doc_update_change_count as *const c_void);
            add("close", doc_ctrl_nil as *const c_void);
            obuntu_abi_objc::runtime::class_add_class_method(cm, obuntu_abi_objc::selector::intern_sel("autosavesInPlace"), doc_ctrl_nil as *const c_void);
            obuntu_abi_objc::runtime::class_add_class_method(cm, obuntu_abi_objc::selector::intern_sel("readableTypes"), doc_ctrl_empty_arr as *const c_void);
            obuntu_abi_objc::runtime::class_add_class_method(cm, obuntu_abi_objc::selector::intern_sel("writableTypes"), doc_ctrl_empty_arr as *const c_void);
        }
        if cls_name == "NSDocumentController" {
            let cm = cls as *mut ObjcClass;
            obuntu_abi_objc::runtime::class_add_class_method(cm, obuntu_abi_objc::selector::intern_sel("sharedDocumentController"), doc_ctrl_shared as *const c_void);
            obuntu_abi_objc::runtime::class_addMethod(cm, obuntu_abi_objc::selector::intern_sel("init"), doc_ctrl_init as *const c_void, std::ptr::null());
            obuntu_abi_objc::runtime::class_addMethod(cm, obuntu_abi_objc::selector::intern_sel("documents"), doc_ctrl_documents as *const c_void, std::ptr::null());
            obuntu_abi_objc::runtime::class_addMethod(cm, obuntu_abi_objc::selector::intern_sel("currentDocument"), doc_ctrl_current_doc as *const c_void, std::ptr::null());
            obuntu_abi_objc::runtime::class_addMethod(cm, obuntu_abi_objc::selector::intern_sel("addDocument:"), doc_ctrl_add_doc as *const c_void, std::ptr::null());
            obuntu_abi_objc::runtime::class_addMethod(cm, obuntu_abi_objc::selector::intern_sel("removeDocument:"), doc_ctrl_remove_doc as *const c_void, std::ptr::null());
            obuntu_abi_objc::runtime::class_addMethod(cm, obuntu_abi_objc::selector::intern_sel("recentDocumentURLs"), doc_ctrl_empty_arr as *const c_void, std::ptr::null());
            obuntu_abi_objc::runtime::class_addMethod(cm, obuntu_abi_objc::selector::intern_sel("newDocument:"), doc_ctrl_new_document as *const c_void, std::ptr::null());
            obuntu_abi_objc::runtime::class_addMethod(cm, obuntu_abi_objc::selector::intern_sel("openUntitledDocumentAndDisplay:error:"), doc_ctrl_open_untitled as *const c_void, std::ptr::null());
            obuntu_abi_objc::runtime::class_addMethod(cm, obuntu_abi_objc::selector::intern_sel("makeUntitledDocumentOfType:error:"), doc_ctrl_make_untitled as *const c_void, std::ptr::null());
            obuntu_abi_objc::runtime::class_addMethod(cm, obuntu_abi_objc::selector::intern_sel("defaultType"), doc_ctrl_default_type as *const c_void, std::ptr::null());
            obuntu_abi_objc::runtime::class_addMethod(cm, obuntu_abi_objc::selector::intern_sel("documentClassForType:"), doc_ctrl_document_class_for_type as *const c_void, std::ptr::null());
            obuntu_abi_objc::runtime::class_addMethod(cm, obuntu_abi_objc::selector::intern_sel("documentClassNames"), doc_ctrl_document_class_names as *const c_void, std::ptr::null());
            obuntu_abi_objc::runtime::class_addMethod(cm, obuntu_abi_objc::selector::intern_sel("noteNewRecentDocumentURL:"), doc_ctrl_nil as *const c_void, std::ptr::null());
            obuntu_abi_objc::runtime::class_addMethod(cm, obuntu_abi_objc::selector::intern_sel("setAutosavingDelay:"), doc_ctrl_nil as *const c_void, std::ptr::null());
        }
        if cls_name == "NSMetadataQuery" {
            let cm = cls as *mut ObjcClass;
            obuntu_abi_objc::runtime::class_addMethod(cm, obuntu_abi_objc::selector::intern_sel("startQuery"), doc_ctrl_nil as *const c_void, std::ptr::null());
            obuntu_abi_objc::runtime::class_addMethod(cm, obuntu_abi_objc::selector::intern_sel("stopQuery"), doc_ctrl_nil as *const c_void, std::ptr::null());
            obuntu_abi_objc::runtime::class_addMethod(cm, obuntu_abi_objc::selector::intern_sel("isStarted"), doc_ctrl_nil as *const c_void, std::ptr::null());
            obuntu_abi_objc::runtime::class_addMethod(cm, obuntu_abi_objc::selector::intern_sel("results"), doc_ctrl_empty_arr as *const c_void, std::ptr::null());
        }
        let meta = obuntu_abi_objc::runtime::object_getClass(cls as *const c_void) as usize;
        let ck: &'static str = Box::leak(format!("_OBJC_CLASS_$_{cls_name}").into_boxed_str());
        let mk: &'static str = Box::leak(format!("_OBJC_METACLASS_$_{cls_name}").into_boxed_str());
        syms.insert(ck, cls as usize);
        syms.insert(mk, meta);
    }
    syms.extend(crate::keyboard_layout::symbols());
    syms.insert("_UAZoomEnabled", carbon_ua_zoom_enabled as *const () as usize);
    syms.insert("_UAZoomChangeFocus", carbon_ua_zoom_change_focus as *const () as usize);
    let entries: [(&'static str, usize); 25] = [
        ("_NSZeroPoint", (&NS_ZERO_POINT as *const CGPoint) as usize),
        ("_NSZeroRect", (&NS_ZERO_RECT as *const CGRect) as usize),
        ("_NSZeroSize", (&NS_ZERO_SIZE as *const CGSize) as usize),
        ("_NSFontWeightUltraLight", (&NS_FONT_WEIGHT_ULTRA_LIGHT as *const f64) as usize),
        ("_NSFontWeightThin", (&NS_FONT_WEIGHT_THIN as *const f64) as usize),
        ("_NSFontWeightLight", (&NS_FONT_WEIGHT_LIGHT as *const f64) as usize),
        ("_NSFontWeightRegular", (&NS_FONT_WEIGHT_REGULAR as *const f64) as usize),
        ("_NSFontWeightMedium", (&NS_FONT_WEIGHT_MEDIUM as *const f64) as usize),
        ("_NSFontWeightSemibold", (&NS_FONT_WEIGHT_SEMIBOLD as *const f64) as usize),
        ("_NSFontWeightBold", (&NS_FONT_WEIGHT_BOLD as *const f64) as usize),
        ("_NSFontWeightHeavy", (&NS_FONT_WEIGHT_HEAVY as *const f64) as usize),
        ("_NSFontWeightBlack", (&NS_FONT_WEIGHT_BLACK as *const f64) as usize),
        ("_NSAccessibilityPostNotification", ns_accessibility_post_notification as *const () as usize),
        (
            "_NSAccessibilityPostNotificationWithUserInfo",
            ns_accessibility_post_notification_with_user_info as *const () as usize,
        ),
        (
            "_NSAccessibilityUnignoredAncestor",
            ns_accessibility_unignored_ancestor as *const () as usize,
        ),
        (
            "_NSAccessibilityUnignoredChildren",
            ns_accessibility_unignored_children as *const () as usize,
        ),
        ("_NSInsetRect", ns_inset_rect as *const () as usize),
        (
            "_NSSearchPathForDirectoriesInDomains",
            ns_search_path_for_directories_in_domains as *const () as usize,
        ),
        ("_NSSelectorFromString", ns_selector_from_string as *const () as usize),
        ("_NSStringFromSelector", ns_string_from_selector as *const () as usize),
        ("_NSClassFromString", ns_class_from_string as *const () as usize),
        ("_NSStringFromClass", ns_string_from_class as *const () as usize),
        ("_NSStringFromProtocol", ns_string_from_protocol as *const () as usize),
        ("_NSProtocolFromString", ns_protocol_from_string as *const () as usize),
        ("_NSRectFromString", ns_rect_from_string as *const () as usize),
    ];
    for (k, v) in entries {
        syms.insert(k, v);
    }
}
