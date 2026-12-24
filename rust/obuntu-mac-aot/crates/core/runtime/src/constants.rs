//! What Apple's named constants really hold. Most hold their own name and need no entry here;
//! these are the texts that differ, and the constants that are no text at all.

use obuntu_abi_foundation::strings::nsstring_from_str;

/// Texts under another name.
const TEXTS: &[(&str, &str)] = &[
    // Errors' user info, exceptions and observation
    ("NSUnderlyingErrorKey", "NSUnderlyingError"),
    ("NSLocalizedDescriptionKey", "NSLocalizedDescription"),
    ("NSLocalizedFailureErrorKey", "NSLocalizedFailure"),
    ("NSLocalizedFailureReasonErrorKey", "NSLocalizedFailureReason"),
    ("NSLocalizedRecoverySuggestionErrorKey", "NSLocalizedRecoverySuggestion"),
    ("NSLocalizedRecoveryOptionsErrorKey", "NSLocalizedRecoveryOptions"),
    ("NSRecoveryAttempterErrorKey", "NSRecoveryAttempter"),
    ("NSHelpAnchorErrorKey", "NSHelpAnchor"),
    ("NSDebugDescriptionErrorKey", "NSDebugDescription"),
    ("NSStringEncodingErrorKey", "NSStringEncoding"),
    ("NSURLErrorKey", "NSURL"),
    ("NSFilePathErrorKey", "NSFilePath"),
    ("NSURLErrorFailingURLErrorKey", "NSErrorFailingURLKey"),
    ("NSURLErrorFailingURLStringErrorKey", "NSErrorFailingURLStringKey"),
    ("NSUndefinedKeyException", "NSUnknownKeyException"),
    ("NSKeyedArchiveRootObjectKey", "root"),
    ("NSObservedObjectKey", "NSObservedObject"),
    ("NSObservedKeyPathKey", "NSObservedKeyPath"),
    ("NSOptionsKey", "NSOptions"),
    // Addresses, cookies and proxies
    ("NSURLFileScheme", "file"),
    ("NSHTTPCookieName", "Name"),
    ("NSHTTPCookieDomain", "Domain"),
    ("kCFHTTPVersion1_0", "HTTP/1.0"),
    ("kCFHTTPVersion1_1", "HTTP/1.1"),
    ("kCFHTTPVersion2_0", "HTTP/2.0"),
    ("kSCNetworkInterfaceTypeWWAN", "WWAN"),
    ("kSCPropNetEthernetMediaSubType", "MediaSubType"),
    // Bindings
    ("NSNegateBooleanTransformerName", "NSNegateBoolean"),
    ("NSIsNilTransformerName", "NSIsNil"),
    ("NSIsNotNilTransformerName", "NSIsNotNil"),
    // Pasteboards from before type identifiers
    ("NSColorPboardType", "NSColor pasteboard type"),
    ("NSFontPboardType", "NeXT font pasteboard type"),
    ("NSRulerPboardType", "NeXT ruler pasteboard type"),
    ("NSTabularTextPboardType", "NeXT tabular text pasteboard type"),
    ("NSPostScriptPboardType", "NeXT Encapsulated PostScript v1.2 pasteboard type"),
    ("NSRTFDPboardType", "NeXT RTFD pasteboard type"),
    ("NSPDFPboardType", "Apple PDF pasteboard type"),
    ("NSHTMLPboardType", "Apple HTML pasteboard type"),
    ("NSFilesPromisePboardType", "Apple files promise pasteboard type"),
    ("NSVCardPboardType", "Apple VCard pasteboard type"),
    ("NSFileContentsPboardType", "NXFileContentsPboardType"),
    ("NSPasteboardTypeFont", "com.apple.cocoa.pasteboard.character-formatting"),
    ("NSPasteboardTypeRuler", "com.apple.cocoa.pasteboard.paragraph-formatting"),
    // Toolbars, panels and dragging
    ("NSToolbarFlexibleSpaceItemIdentifier", "NSToolbarFlexibleSpaceItem"),
    ("NSToolbarSpaceItemIdentifier", "NSToolbarSpaceItem"),
    ("NSToolbarSeparatorItemIdentifier", "NSToolbarSeparatorItem"),
    ("NSToolbarToggleSidebarItemIdentifier", "NSToolbarToggleSidebarItem"),
    ("NSAboutPanelOptionApplicationName", "ApplicationName"),
    ("NSAboutPanelOptionApplicationIcon", "ApplicationIcon"),
    ("NSAboutPanelOptionApplicationVersion", "ApplicationVersion"),
    ("NSAboutPanelOptionVersion", "Version"),
    ("NSAboutPanelOptionCredits", "Credits"),
    ("NSDraggingImageComponentIconKey", "icon"),
    ("NSDraggingImageComponentLabelKey", "label"),
    // Documents
    ("NSDocumentTypeDocumentAttribute", "DocumentType"),
    ("NSTextEncodingNameDocumentOption", "TextEncodingName"),
    ("NSTextEncodingNameDocumentAttribute", "TextEncodingName"),
    ("NSHTMLTextDocumentType", "NSHTML"),
    ("NSRTFTextDocumentType", "NSRTF"),
    ("NSRTFDTextDocumentType", "NSRTFD"),
    ("NSPlainTextDocumentType", "NSPlainText"),
    ("NSPresentationIntentAttributeName", "NSPresentationIntent"),
    ("NSInlinePresentationIntentAttributeName", "NSInlinePresentationIntent"),
    // Fonts: AppKit's names are Core Text's
    ("NSFontCascadeListAttribute", "NSCTFontCascadeListAttribute"),
    ("NSFontCharacterSetAttribute", "NSCTFontCharacterSetAttribute"),
    ("NSFontFixedAdvanceAttribute", "NSCTFontFixedAdvanceAttribute"),
    ("NSFontMatrixAttribute", "NSCTFontMatrixAttribute"),
    ("NSFontVariationAttribute", "NSCTFontVariationAttribute"),
    ("NSFontFeatureSettingsAttribute", "CTFeatureSettings"),
    ("NSFontFeatureTypeIdentifierKey", "CTFeatureTypeIdentifier"),
    ("NSFontFeatureSelectorIdentifierKey", "CTFeatureSelectorIdentifier"),
    ("NSFontVariationAxisIdentifierKey", "NSCTFontVariationAxisIdentifier"),
    ("NSFontVariationAxisMinimumValueKey", "NSCTFontVariationAxisMinimumValue"),
    ("NSFontVariationAxisMaximumValueKey", "NSCTFontVariationAxisMaximumValue"),
    ("NSFontVariationAxisDefaultValueKey", "NSCTFontVariationAxisDefaultValue"),
    ("NSFontVariationAxisNameKey", "NSCTFontVariationAxisName"),
    ("kCTFontVariationAxisNameKey", "NSCTFontVariationAxisName"),
    ("kCTFontCharacterSetAttribute", "NSCTFontCharacterSetAttribute"),
    ("kCTFontEnabledAttribute", "NSCTFontEnabledAttribute"),
    ("kCTFontLanguagesAttribute", "NSCTFontLanguagesAttribute"),
    ("kCTFontOpenTypeFeatureTag", "CTFeatureOpenTypeTag"),
    ("kCTFontOpenTypeFeatureValue", "CTFeatureOpenTypeValue"),
    ("kCTVerticalFormsAttributeName", "CTVerticalForms"),
    // Languages
    ("NSLocaleIdentifier", "kCFLocaleIdentifierKey"),
    ("NSLocaleLanguageCode", "kCFLocaleLanguageCodeKey"),
    ("NSLocaleCountryCode", "kCFLocaleCountryCodeKey"),
    ("NSLocaleScriptCode", "kCFLocaleScriptCodeKey"),
    // Pictures and video
    ("kCGImagePropertyExifDictionary", "{Exif}"),
    ("kCGImagePropertyExifUserComment", "UserComment"),
    ("kCGImagePropertyGIFDictionary", "{GIF}"),
    ("kCGImagePropertyGIFDelayTime", "DelayTime"),
    ("kCGImagePropertyGIFUnclampedDelayTime", "UnclampedDelayTime"),
    ("kCGImagePropertyGIFLoopCount", "LoopCount"),
    ("kCMFormatDescriptionColorPrimaries_P22", "P22"),
    // Files' extra facts
    ("NSMetadataItemPathKey", "kMDItemPath"),
    ("NSMetadataItemURLKey", "kMDItemURL"),
    ("NSMetadataItemFSNameKey", "kMDItemFSName"),
    ("NSMetadataItemDisplayNameKey", "kMDItemDisplayName"),
    ("kLSQuarantineTypeKey", "LSQuarantineType"),
    ("kLSQuarantineDataURLKey", "LSQuarantineDataURL"),
    ("kLSQuarantineOriginURLKey", "LSQuarantineOriginURL"),
    ("kLSQuarantineTypeWebDownload", "LSQuarantineTypeWebDownload"),
    ("kLSQuarantineTypeOtherDownload", "LSQuarantineTypeOtherDownload"),
    ("kSecAttrProtocolFTPProxy", "ftpx"),
    ("CBAdvertisementDataLocalNameKey", "kCBAdvDataLocalName"),
    ("CBAdvertisementDataManufacturerDataKey", "kCBAdvDataManufacturerData"),
    ("CBAdvertisementDataServiceDataKey", "kCBAdvDataServiceData"),
    ("CBAdvertisementDataServiceUUIDsKey", "kCBAdvDataServiceUUIDs"),
    ("CBAdvertisementDataTxPowerLevelKey", "kCBAdvDataTxPowerLevel"),
    ("CBCentralManagerScanOptionAllowDuplicatesKey", "kCBScanOptionAllowDuplicates"),
    // Accessibility names that do not follow the others
    ("NSAccessibilityMarkedMisspelledTextAttribute", "AXMarkedMisspelled"),
    ("NSAccessibilityFontSizeKey", "AXFontSize"),
    ("NSAccessibilityAnnouncementKey", "AXAnnouncementKey"),
    ("NSAccessibilityPriorityKey", "AXPriorityKey"),
    ("NSAccessibilityUIElementsKey", "AXUIElementsKey"),
    ("NSAccessibilitySelectedTextAttribute", "AXSelectedText"),
];

/// The text a constant holds when it is not its own name.
pub fn text_of(name: &str) -> Option<String> {
    if let Some((_, v)) = TEXTS.iter().find(|(n, _)| *n == name) {
        return Some((*v).into());
    }
    let between = |start: &str, end: &str| name.strip_prefix(start)?.strip_suffix(end).filter(|m| !m.is_empty());
    if let Some(rest) = name.strip_prefix("NSAccessibility") {
        // What it is is said last, and is not part of the text.
        let ends = ["ParameterizedAttribute", "TextAttribute", "Attribute", "Notification", "Subrole", "Role", "Action", "Value", "Key"];
        let short = ends.iter().find_map(|e| rest.strip_suffix(e)).filter(|s| !s.is_empty()).unwrap_or(rest);
        return Some(format!("AX{short}"));
    }
    if let Some(n) = name.strip_prefix("NSImageName") {
        return Some(format!("NS{n}"));
    }
    if let Some(style) = name.strip_prefix("NSFontTextStyle").filter(|s| !s.is_empty()) {
        let style = match style { "Subheadline" => "Subhead", "LargeTitle" => "Title0", s => s };
        return Some(format!("UICTFontTextStyle{style}"));
    }
    if let Some(n) = name.strip_prefix("kCFNetworkProxies").or_else(|| name.strip_prefix("kSCPropNetProxies")) {
        return Some(n.into());
    }
    if let Some(n) = between("kCFURL", "Key") {
        return Some(format!("NSURL{n}Key"));
    }
    between("NS", "BindingOption").map(|n| format!("NS{n}"))
}

/// The address of a constant that is a number or an object of its own.
pub fn other(name: &str) -> Option<usize> {
    let cell = |bits: u64| Box::leak(Box::new(bits)) as *const u64 as usize;
    Some(match name {
        "kCFNull" => cell(obuntu_abi_foundation::json::nsnull_singleton() as u64),
        // macOS 15.3's, the version apps are told they run on.
        "kCFCoreFoundationVersionNumber" => cell(3302.0f64.to_bits()),
        "NSURLSessionTaskPriorityDefault" => cell(0.5f32.to_bits() as u64),
        "NSURLSessionTaskPriorityLow" => cell(0.25f32.to_bits() as u64),
        "NSURLSessionTaskPriorityHigh" => cell(0.75f32.to_bits() as u64),
        "NSURLSessionTransferSizeUnknown" => cell(-1i64 as u64),
        _ => return None,
    })
}

/// A constant whose value is known to differ from its name.
pub fn known(name: &str) -> Option<usize> {
    other(name).or_else(|| {
        let text = nsstring_from_str(&text_of(name)?) as usize;
        Some(Box::leak(Box::new(text)) as *const usize as usize)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constants_hold_what_they_hold_on_a_mac() {
        for (name, text) in [
            ("NSAccessibilityButtonRole", "AXButton"), ("NSAccessibilityRoleDescriptionAttribute", "AXRoleDescription"),
            ("NSAccessibilityBoundsForRangeParameterizedAttribute", "AXBoundsForRange"), ("NSAccessibilityFontTextAttribute", "AXFont"),
            ("NSAccessibilityFocusedUIElementChangedNotification", "AXFocusedUIElementChanged"), ("NSAccessibilityVerticalOrientationValue", "AXVerticalOrientation"),
            ("NSAccessibilitySearchDirectionNext", "AXSearchDirectionNext"), ("NSImageNameAddTemplate", "NSAddTemplate"),
            ("kCFNetworkProxiesHTTPSProxy", "HTTPSProxy"), ("kCFURLIsHiddenKey", "NSURLIsHiddenKey"),
            ("NSNullPlaceholderBindingOption", "NSNullPlaceholder"), ("NSFontTextStyleSubheadline", "UICTFontTextStyleSubhead"),
        ] {
            assert_eq!(text_of(name).as_deref(), Some(text), "{name}");
        }
        assert_eq!(text_of("NSWindowWillMoveNotification"), None);
        let at = |n: &str| crate::abi_host::resolve_symbol(n).unwrap_or_else(|| panic!("{n}"));
        unsafe {
            assert_eq!(*(at("_kCFNull") as *const usize), obuntu_abi_foundation::json::nsnull_singleton() as usize);
            assert_eq!(*(at("_NSURLSessionTaskPriorityHigh") as *const f32), 0.75);
            assert_eq!(*(at("_NSURLSessionTransferSizeUnknown") as *const i64), -1);
            assert!(*(at("_kCFCoreFoundationVersionNumber") as *const f64) > 3000.0);
        }
        assert!(!crate::abi_host::is_guessed("_kCFNull"));
    }
}
