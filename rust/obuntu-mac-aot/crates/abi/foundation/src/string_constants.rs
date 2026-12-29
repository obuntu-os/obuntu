//! Exported framework constants that are plain values: `NSString * const` / `CFStringRef`
//! keys and names, and `double` constants. Each symbol resolves to a slot holding an
//! immortal string (or the number), exactly what the framework's own data symbol holds.
//! Values are Apple's.

use crate::strings::nsstring_from_str;
use crate::payload::pin_immortal;
use std::collections::HashMap;
use std::sync::atomic::AtomicUsize;
use std::sync::OnceLock;

/// `(symbol, value)` for string constants across frameworks.
const STRINGS: &[(&str, &str)] = &[
    // QuartzCore
    ("_CADynamicRangeAutomatic", "automatic"),
    ("_CADynamicRangeStandard", "standard"),
    ("_CADynamicRangeConstrainedHigh", "constrainedHigh"),
    ("_CADynamicRangeHigh", "high"),
    // AVFoundation
    ("_AVLayerVideoGravityResize", "AVLayerVideoGravityResize"),
    ("_AVLayerVideoGravityResizeAspect", "AVLayerVideoGravityResizeAspect"),
    ("_AVLayerVideoGravityResizeAspectFill", "AVLayerVideoGravityResizeAspectFill"),
    // CFNetwork
    ("_kCFProxyAutoConfigurationURLKey", "kCFProxyAutoConfigurationURLKey"),
    ("_kCFProxyAutoConfigurationJavaScriptKey", "kCFProxyAutoConfigurationJavaScriptKey"),
    ("_kCFProxyAutoConfigurationHTTPResponseKey", "kCFProxyAutoConfigurationHTTPResponseKey"),
    ("_kCFProxyUsernameKey", "kCFProxyUsernameKey"),
    ("_kCFProxyPasswordKey", "kCFProxyPasswordKey"),
    ("_kCFProxyTypeFTP", "kCFProxyTypeFTP"),
    ("_kCFHTTPVersion1_0", "HTTP/1.0"),
    ("_kCFHTTPVersion1_1", "HTTP/1.1"),
    ("_kCFHTTPVersion2_0", "HTTP/2.0"),
    // CoreImage detectors and filter keys
    ("_CIDetectorAccuracy", "CIDetectorAccuracy"),
    ("_CIDetectorAccuracyHigh", "CIDetectorAccuracyHigh"),
    ("_CIDetectorAccuracyLow", "CIDetectorAccuracyLow"),
    ("_CIDetectorTypeFace", "CIDetectorTypeFace"),
    ("_CIDetectorTypeRectangle", "CIDetectorTypeRectangle"),
    ("_CIDetectorTypeQRCode", "CIDetectorTypeQRCode"),
    ("_CIDetectorTypeText", "CIDetectorTypeText"),
    ("_kCIInputImageKey", "inputImage"),
    ("_kCIInputAngleKey", "inputAngle"),
    ("_kCIInputBrightnessKey", "inputBrightness"),
    ("_kCIInputColorKey", "inputColor"),
    ("_kCIInputContrastKey", "inputContrast"),
    ("_kCIInputExtentKey", "inputExtent"),
    ("_kCIInputSaturationKey", "inputSaturation"),
    ("_kCIInputRadiusKey", "inputRadius"),
    ("_kCIInputScaleKey", "inputScale"),
    ("_kCIOutputImageKey", "outputImage"),
    // GameController
    ("_GCControllerDidConnectNotification", "GCControllerDidConnectNotification"),
    ("_GCControllerDidDisconnectNotification", "GCControllerDidDisconnectNotification"),
    ("_GCHapticsLocalityDefault", "Default"),
    ("_GCHapticsLocalityAll", "All"),
    ("_GCHapticsLocalityHandles", "Handles"),
    ("_GCHapticsLocalityLeftHandle", "LeftHandle"),
    ("_GCHapticsLocalityRightHandle", "RightHandle"),
    ("_GCHapticsLocalityTriggers", "Triggers"),
    ("_GCHapticsLocalityLeftTrigger", "LeftTrigger"),
    ("_GCHapticsLocalityRightTrigger", "RightTrigger"),
    // DiskArbitration description keys
    ("_kDADiskDescriptionDeviceModelKey", "DADeviceModel"),
    ("_kDADiskDescriptionDeviceRevisionKey", "DADeviceRevision"),
    ("_kDADiskDescriptionDeviceVendorKey", "DADeviceVendor"),
    ("_kDADiskDescriptionMediaBSDNameKey", "DAMediaBSDName"),
    ("_kDADiskDescriptionMediaRemovableKey", "DAMediaRemovable"),
    ("_kDADiskDescriptionMediaSizeKey", "DAMediaSize"),
    ("_kDADiskDescriptionVolumeNameKey", "DAVolumeName"),
    ("_kDADiskDescriptionVolumePathKey", "DAVolumePath"),
    ("_kDADiskDescriptionVolumeUUIDKey", "DAVolumeUUID"),
    // IOSurface
    ("_kIOSurfaceColorSpace", "IOSurfaceColorSpace"),
    // OpenDirectory
    ("_kODRecordTypeUsers", "dsRecTypeStandard:Users"),
    ("_kODRecordTypeGroups", "dsRecTypeStandard:Groups"),
    ("_kODAttributeTypeStandardOnly", "dsAttrTypeStandard:StandardOnly"),
    ("_kODAttributeTypeUniqueID", "dsAttrTypeStandard:UniqueID"),
    ("_kODAttributeTypeRecordName", "dsAttrTypeStandard:RecordName"),
    // Text Input Sources
    ("_kTISPropertyInputSourceID", "TISPropertyInputSourceID"),
    ("_kTISPropertyInputSourceLanguages", "TISPropertyInputSourceLanguages"),
    ("_kTISPropertyLocalizedName", "TISPropertyLocalizedName"),
    ("_kTISPropertyUnicodeKeyLayoutData", "TISPropertyUnicodeKeyLayoutData"),
    ("_kTISNotifySelectedKeyboardInputSourceChanged", "AppleSelectedInputSourcesChangedNotification"),
    // Uniform Type Identifiers (CoreServices)
    ("_UTTagClassFilenameExtension", "public.filename-extension"),
    ("_UTTagClassMIMEType", "public.mime-type"),
    ("_kUTTagClassFilenameExtension", "public.filename-extension"),
    ("_kUTTagClassMIMEType", "public.mime-type"),
    // VideoToolbox: each key's value is its name without the `kVT..._` prefix.
    ("_kVTCompressionPropertyKey_AllowFrameReordering", "AllowFrameReordering"),
    ("_kVTCompressionPropertyKey_AverageBitRate", "AverageBitRate"),
    ("_kVTCompressionPropertyKey_BaseLayerFrameRateFraction", "BaseLayerFrameRateFraction"),
    ("_kVTCompressionPropertyKey_CalculateMeanSquaredError", "CalculateMeanSquaredError"),
    ("_kVTCompressionPropertyKey_ColorPrimaries", "ColorPrimaries"),
    ("_kVTCompressionPropertyKey_ContentLightLevelInfo", "ContentLightLevelInfo"),
    ("_kVTCompressionPropertyKey_DataRateLimits", "DataRateLimits"),
    ("_kVTCompressionPropertyKey_EncoderID", "EncoderID"),
    ("_kVTCompressionPropertyKey_ExpectedFrameRate", "ExpectedFrameRate"),
    ("_kVTCompressionPropertyKey_HDRMetadataInsertionMode", "HDRMetadataInsertionMode"),
    ("_kVTCompressionPropertyKey_MasteringDisplayColorVolume", "MasteringDisplayColorVolume"),
    ("_kVTCompressionPropertyKey_MaxFrameDelayCount", "MaxFrameDelayCount"),
    ("_kVTCompressionPropertyKey_MaxKeyFrameInterval", "MaxKeyFrameInterval"),
    ("_kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration", "MaxKeyFrameIntervalDuration"),
    ("_kVTCompressionPropertyKey_OutputBitDepth", "OutputBitDepth"),
    ("_kVTCompressionPropertyKey_PixelTransferProperties", "PixelTransferProperties"),
    ("_kVTCompressionPropertyKey_ProfileLevel", "ProfileLevel"),
    ("_kVTCompressionPropertyKey_RealTime", "RealTime"),
    ("_kVTCompressionPropertyKey_ReferenceBufferCount", "ReferenceBufferCount"),
    ("_kVTCompressionPropertyKey_TransferFunction", "TransferFunction"),
    ("_kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder", "UsingHardwareAcceleratedVideoEncoder"),
    ("_kVTCompressionPropertyKey_YCbCrMatrix", "YCbCrMatrix"),
    ("_kVTEncodeFrameOptionKey_BaseFrameQP", "BaseFrameQP"),
    ("_kVTEncodeFrameOptionKey_ForceKeyFrame", "ForceKeyFrame"),
    ("_kVTHDRMetadataInsertionMode_Auto", "Auto"),
    ("_kVTHDRMetadataInsertionMode_None", "None"),
    ("_kVTPixelTransferPropertyKey_DestinationColorPrimaries", "DestinationColorPrimaries"),
    ("_kVTPixelTransferPropertyKey_DestinationYCbCrMatrix", "DestinationYCbCrMatrix"),
    ("_kVTPixelTransferPropertyKey_DestinationTransferFunction", "DestinationTransferFunction"),
    // Foundation & AppKit standard domains, notifications, exceptions, URL resource keys
    ("_NSURLErrorDomain", "NSURLErrorDomain"),
    ("_NSURLErrorNetworkUnavailableReasonKey", "NSURLErrorNetworkUnavailableReasonKey"),
    ("_NSOSStatusErrorDomain", "NSOSStatusErrorDomain"),
    ("_NSMachErrorDomain", "NSMachErrorDomain"),
    ("_NSMultipleUnderlyingErrorsKey", "NSMultipleUnderlyingErrorsKey"),
    ("_NSFileTypeRegular", "NSFileTypeRegular"),
    ("_NSFileHandleOperationException", "NSFileHandleOperationException"),
    ("_NSRangeException", "NSRangeException"),
    ("_NSArgumentDomain", "NSArgumentDomain"),
    ("_NSLocaleCalendar", "calendar"),
    ("_NSCalendarDayChangedNotification", "NSCalendarDayChangedNotification"),
    ("_NSBundleDidLoadNotification", "NSBundleDidLoadNotification"),
    ("_NSBundleResourceRequestLowDiskSpaceNotification", "NSBundleResourceRequestLowDiskSpaceNotification"),
    ("_NSUserDefaultsDidChangeNotification", "NSUserDefaultsDidChangeNotification"),
    ("_NSConnectionDidDieNotification", "NSConnectionDidDieNotification"),
    ("_NSConnectionReplyMode", "NSConnectionReplyMode"),
    ("_NSMetadataQueryDidFinishGatheringNotification", "NSMetadataQueryDidFinishGatheringNotification"),
    ("_NSUbiquitousKeyValueStoreChangedKeysKey", "NSUbiquitousKeyValueStoreChangedKeysKey"),
    ("_NSUbiquitousKeyValueStoreDidChangeExternallyNotification", "NSUbiquitousKeyValueStoreDidChangeExternallyNotification"),
    ("_NSProcessInfoThermalStateDidChangeNotification", "NSProcessInfoThermalStateDidChangeNotification"),
    ("_NSProcessInfoPowerStateDidChangeNotification", "NSProcessInfoPowerStateDidChangeNotification"),
    ("_NSProcessInfoPerformanceProfileDidChangeNotification", "NSProcessInfoPerformanceProfileDidChangeNotification"),
    ("_NSFileProtectionKey", "NSFileProtectionKey"),
    ("_NSFileProtectionComplete", "NSFileProtectionComplete"),
    ("_NSFileProtectionCompleteUntilFirstUserAuthentication", "NSFileProtectionCompleteUntilFirstUserAuthentication"),
    ("_NSStringEncodingDetectionAllowLossyKey", "NSStringEncodingDetectionAllowLossyKey"),
    ("_NSStringEncodingDetectionLikelyLanguageKey", "NSStringEncodingDetectionLikelyLanguageKey"),
    ("_NSMarkdownSourcePositionAttributeName", "NSMarkdownSourcePosition"),
    ("_NSURLTagNamesKey", "NSURLTagNamesKey"),
    ("_NSURLVolumeIdentifierKey", "NSURLVolumeIdentifierKey"),
    ("_NSURLQuarantinePropertiesKey", "NSURLQuarantinePropertiesKey"),
    ("_NSURLLocalizedNameKey", "NSURLLocalizedNameKey"),
    ("_NSURLEffectiveIconKey", "NSURLEffectiveIconKey"),
    ("_NSURLTypeIdentifierKey", "NSURLTypeIdentifierKey"),
    ("_NSURLAttributeModificationDateKey", "NSURLAttributeModificationDateKey"),
    ("_NSURLContentAccessDateKey", "NSURLContentAccessDateKey"),
    ("_NSURLCanonicalPathKey", "NSURLCanonicalPathKey"),
    ("_NSURLPathKey", "NSURLPathKey"),
    ("_NSURLHasHiddenExtensionKey", "NSURLHasHiddenExtensionKey"),
    ("_NSURLIsPackageKey", "NSURLIsPackageKey"),
    ("_NSURLIsVolumeKey", "NSURLIsVolumeKey"),
    ("_NSURLFileSecurityKey", "NSURLFileSecurityKey"),
    ("_NSURLFileProtectionKey", "NSURLFileProtectionKey"),
    ("_NSURLFileProtectionComplete", "NSURLFileProtectionComplete"),
    ("_NSURLFileProtectionCompleteUnlessOpen", "NSURLFileProtectionCompleteUnlessOpen"),
    ("_NSURLFileProtectionCompleteUntilFirstUserAuthentication", "NSURLFileProtectionCompleteUntilFirstUserAuthentication"),
    ("_NSURLVolumeAvailableCapacityKey", "NSURLVolumeAvailableCapacityKey"),
    ("_NSURLVolumeAvailableCapacityForImportantUsageKey", "NSURLVolumeAvailableCapacityForImportantUsageKey"),
    ("_NSURLVolumeIsLocalKey", "NSURLVolumeIsLocalKey"),
    ("_NSURLVolumeIsReadOnlyKey", "NSURLVolumeIsReadOnlyKey"),
    ("_NSURLVolumeIsRemovableKey", "NSURLVolumeIsRemovableKey"),
    ("_NSURLVolumeLocalizedNameKey", "NSURLVolumeLocalizedNameKey"),
    ("_NSURLVolumeNameKey", "NSURLVolumeNameKey"),
    ("_NSURLVolumeURLKey", "NSURLVolumeURLKey"),
    ("_NSURLAuthenticationMethodClientCertificate", "NSURLAuthenticationMethodClientCertificate"),
    ("_NSURLAuthenticationMethodNTLM", "NSURLAuthenticationMethodNTLM"),
    ("_NSURLAuthenticationMethodNegotiate", "NSURLAuthenticationMethodNegotiate"),
    ("_NSURLAuthenticationMethodServerTrust", "NSURLAuthenticationMethodServerTrust"),
    ("_NSURLSessionDownloadTaskResumeData", "NSURLSessionDownloadTaskResumeData"),
    // AppKit notifications & keys
    ("_NSApplicationLaunchIsDefaultLaunchKey", "NSApplicationLaunchIsDefaultLaunchKey"),
    ("_NSApplicationLaunchUserNotificationKey", "NSApplicationLaunchUserNotificationKey"),
    ("_NSApplicationWillHideNotification", "NSApplicationWillHideNotification"),
    ("_NSApplicationWillUnhideNotification", "NSApplicationWillUnhideNotification"),
    ("_NSApplicationWillUpdateNotification", "NSApplicationWillUpdateNotification"),
    ("_NSBackingPropertyOldScaleFactorKey", "NSBackingPropertyOldScaleFactorKey"),
    ("_NSColorPanelColorDidChangeNotification", "NSColorPanelColorDidChangeNotification"),
    ("_NSControlTextDidChangeNotification", "NSControlTextDidChangeNotification"),
    ("_NSDeviceCMYKColorSpace", "NSDeviceCMYKColorSpace"),
    ("_NSFontSetChangedNotification", "NSFontSetChangedNotification"),
    ("_NSFontVisibleNameAttribute", "NSFontVisibleNameAttribute"),
    ("_NSImageCompressionFactor", "NSImageCompressionFactor"),
    ("_NSInkTextPboardType", "NSInkTextPboardType"),
    ("_NSMultipleTextSelectionPboardType", "NSMultipleTextSelectionPboardType"),
    ("_NSMenuDidBeginTrackingNotification", "NSMenuDidBeginTrackingNotification"),
    ("_NSMenuDidEndTrackingNotification", "NSMenuDidEndTrackingNotification"),
    ("_NSMenuDidSendActionNotification", "NSMenuDidSendActionNotification"),
    ("_NSOutlineViewDisclosureButtonKey", "NSOutlineViewDisclosureButtonKey"),
    ("_NSOutlineViewItemDidCollapseNotification", "NSOutlineViewItemDidCollapseNotification"),
    ("_NSOutlineViewItemDidExpandNotification", "NSOutlineViewItemDidExpandNotification"),
    ("_NSOutlineViewSelectionDidChangeNotification", "NSOutlineViewSelectionDidChangeNotification"),
    ("_NSPrintAllPages", "NSPrintAllPages"),
    ("_NSPrintFirstPage", "NSPrintFirstPage"),
    ("_NSPrintLastPage", "NSPrintLastPage"),
    ("_NSScreenColorSpaceDidChangeNotification", "NSScreenColorSpaceDidChangeNotification"),
    ("_NSScrollViewDidEndLiveScrollNotification", "NSScrollViewDidEndLiveScrollNotification"),
    ("_NSScrollViewDidLiveScrollNotification", "NSScrollViewDidLiveScrollNotification"),
    ("_NSScrollViewWillStartLiveScrollNotification", "NSScrollViewWillStartLiveScrollNotification"),
    ("_NSTableViewColumnDidResizeNotification", "NSTableViewColumnDidResizeNotification"),
    ("_NSViewAnimationEffectKey", "NSViewAnimationEffectKey"),
    ("_NSViewAnimationEndFrameKey", "NSViewAnimationEndFrameKey"),
    ("_NSViewAnimationStartFrameKey", "NSViewAnimationStartFrameKey"),
    ("_NSViewAnimationTargetKey", "NSViewAnimationTargetKey"),
    ("_NSViewGlobalFrameDidChangeNotification", "NSViewGlobalFrameDidChangeNotification"),
    ("_NSWindowDidChangeScreenNotification", "NSWindowDidChangeScreenNotification"),
    ("_NSWindowDidChangeScreenProfileNotification", "NSWindowDidChangeScreenProfileNotification"),
    ("_NSWindowDidEndLiveResizeNotification", "NSWindowDidEndLiveResizeNotification"),
    ("_NSWindowWillEnterFullScreenNotification", "NSWindowWillEnterFullScreenNotification"),
    ("_NSWindowWillExitFullScreenNotification", "NSWindowWillExitFullScreenNotification"),
    ("_NSWindowWillMiniaturizeNotification", "NSWindowWillMiniaturizeNotification"),
    ("_NSWindowWillMoveNotification", "NSWindowWillMoveNotification"),
    ("_NSWindowWillStartLiveResizeNotification", "NSWindowWillStartLiveResizeNotification"),
    // MediaPlayer / AuthServices / CoreSpotlight / CoreBluetooth / Accessibility
    ("_ASAuthorizationOperationLogin", "login"),
    ("_ASAuthorizationOperationRefresh", "refresh"),
    ("_ASAuthorizationScopeEmail", "email"),
    ("_ASAuthorizationScopeFullName", "full_name"),
    ("_AXPrefersNonBlinkingTextInsertionIndicatorDidChangeNotification", "AXPrefersNonBlinkingTextInsertionIndicatorDidChangeNotification"),
    ("_CBAdvertisementDataOverflowServiceUUIDsKey", "kCBAdvDataOverflowServiceUUIDs"),
    ("_CSSearchableItemActionType", "com.apple.corespotlightitem"),
    ("_CSSearchableItemActivityIdentifier", "kCSSearchableItemActivityIdentifier"),
    ("_MPMediaItemPropertyDiscCount", "discCount"),
    ("_MPMediaItemPropertyDiscNumber", "discNumber"),
    ("_MPNowPlayingInfoPropertyAssetURL", "MPNowPlayingInfoPropertyAssetURL"),
    ("_MPNowPlayingInfoPropertyChapterCount", "MPNowPlayingInfoPropertyChapterCount"),
    ("_MPNowPlayingInfoPropertyChapterNumber", "MPNowPlayingInfoPropertyChapterNumber"),
    ("_MPNowPlayingInfoPropertyCurrentPlaybackDate", "MPNowPlayingInfoPropertyCurrentPlaybackDate"),
    ("_MPNowPlayingInfoPropertyDefaultPlaybackRate", "MPNowPlayingInfoPropertyDefaultPlaybackRate"),
    ("_MPNowPlayingInfoPropertyMediaType", "MPNowPlayingInfoPropertyMediaType"),
    ("_MPNowPlayingInfoPropertyPlaybackQueueCount", "MPNowPlayingInfoPropertyPlaybackQueueCount"),
    ("_MPNowPlayingInfoPropertyPlaybackQueueIndex", "MPNowPlayingInfoPropertyPlaybackQueueIndex"),
    ("_kVTPixelTransferPropertyKey_RealTime", "RealTime"),
    ("_kVTPixelTransferPropertyKey_ScalingMode", "ScalingMode"),
    ("_kVTProfileLevel_H264_Baseline_AutoLevel", "H264_Baseline_AutoLevel"),
    ("_kVTProfileLevel_H264_Main_AutoLevel", "H264_Main_AutoLevel"),
    ("_kVTProfileLevel_H264_High_AutoLevel", "H264_High_AutoLevel"),
    ("_kVTProfileLevel_H264_ConstrainedBaseline_AutoLevel", "H264_ConstrainedBaseline_AutoLevel"),
    ("_kVTProfileLevel_H264_ConstrainedHigh_AutoLevel", "H264_ConstrainedHigh_AutoLevel"),
    ("_kVTProfileLevel_HEVC_Main_AutoLevel", "HEVC_Main_AutoLevel"),
    ("_kVTProfileLevel_HEVC_Main10_AutoLevel", "HEVC_Main10_AutoLevel"),
    ("_kVTProfileLevel_HEVC_Main42210_AutoLevel", "HEVC_Main42210_AutoLevel"),
    ("_kVTSampleAttachmentKey_QualityMetrics", "QualityMetrics"),
    ("_kVTSampleAttachmentQualityMetricsKey_LumaMeanSquaredError", "LumaMeanSquaredError"),
    ("_kVTSampleAttachmentQualityMetricsKey_ChromaBlueMeanSquaredError", "ChromaBlueMeanSquaredError"),
    ("_kVTSampleAttachmentQualityMetricsKey_ChromaRedMeanSquaredError", "ChromaRedMeanSquaredError"),
    ("_kVTScalingMode_Normal", "Normal"),
    ("_kVTScalingMode_CropSourceToCleanAperture", "CropSourceToCleanAperture"),
    ("_kVTScalingMode_Letterbox", "Letterbox"),
    ("_kVTScalingMode_Trim", "Trim"),
    ("_kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder", "EnableHardwareAcceleratedVideoDecoder"),
    ("_kVTVideoDecoderSpecification_RequireHardwareAcceleratedVideoDecoder", "RequireHardwareAcceleratedVideoDecoder"),
    ("_kVTVideoEncoderSpecification_EnableHardwareAcceleratedVideoEncoder", "EnableHardwareAcceleratedVideoEncoder"),
    ("_kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder", "RequireHardwareAcceleratedVideoEncoder"),
    ("_kVTVideoEncoderSpecification_EnableLowLatencyRateControl", "EnableLowLatencyRateControl"),
    // Vision barcode symbologies
    ("_VNBarcodeSymbologyAztec", "VNBarcodeSymbologyAztec"),
    ("_VNBarcodeSymbologyCode39", "VNBarcodeSymbologyCode39"),
    ("_VNBarcodeSymbologyCode39Checksum", "VNBarcodeSymbologyCode39Checksum"),
    ("_VNBarcodeSymbologyCode39FullASCII", "VNBarcodeSymbologyCode39FullASCII"),
    ("_VNBarcodeSymbologyCode39FullASCIIChecksum", "VNBarcodeSymbologyCode39FullASCIIChecksum"),
    ("_VNBarcodeSymbologyCode93", "VNBarcodeSymbologyCode93"),
    ("_VNBarcodeSymbologyCode93i", "VNBarcodeSymbologyCode93i"),
    ("_VNBarcodeSymbologyCode128", "VNBarcodeSymbologyCode128"),
    ("_VNBarcodeSymbologyDataMatrix", "VNBarcodeSymbologyDataMatrix"),
    ("_VNBarcodeSymbologyEAN8", "VNBarcodeSymbologyEAN8"),
    ("_VNBarcodeSymbologyEAN13", "VNBarcodeSymbologyEAN13"),
    ("_VNBarcodeSymbologyI2of5", "VNBarcodeSymbologyI2of5"),
    ("_VNBarcodeSymbologyI2of5Checksum", "VNBarcodeSymbologyI2of5Checksum"),
    ("_VNBarcodeSymbologyITF14", "VNBarcodeSymbologyITF14"),
    ("_VNBarcodeSymbologyPDF417", "VNBarcodeSymbologyPDF417"),
    ("_VNBarcodeSymbologyQR", "VNBarcodeSymbologyQR"),
    ("_VNBarcodeSymbologyUPCE", "VNBarcodeSymbologyUPCE"),
];

/// `(symbol, value)` for `double` constants.
const DOUBLES: &[(&str, f64)] = &[
    ("_kCLLocationAccuracyBestForNavigation", -2.0),
    ("_kCLLocationAccuracyBest", -1.0),
    ("_kCLLocationAccuracyNearestTenMeters", 10.0),
    ("_kCLLocationAccuracyHundredMeters", 100.0),
    ("_kCLLocationAccuracyKilometer", 1000.0),
    ("_kCLLocationAccuracyThreeKilometers", 3000.0),
    ("_kCLDistanceFilterNone", -1.0),
];

struct Slots {
    strings: Vec<AtomicUsize>,
    doubles: Vec<f64>,
}

fn slots() -> &'static Slots {
    static S: OnceLock<Slots> = OnceLock::new();
    S.get_or_init(|| Slots {
        strings: STRINGS
            .iter()
            .map(|&(_, v)| AtomicUsize::new(pin_immortal(nsstring_from_str(v)) as usize))
            .collect(),
        doubles: DOUBLES.iter().map(|&(_, v)| v).collect(),
    })
}

/// The string value a constant symbol holds, if it is one of these constants.
pub fn string_value(sym: &str) -> Option<&'static str> {
    STRINGS.iter().find(|(s, _)| *s == sym).map(|(_, v)| *v)
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let s = slots();
    for (i, &(sym, _)) in STRINGS.iter().enumerate() {
        syms.entry(sym).or_insert(&s.strings[i] as *const AtomicUsize as usize);
    }
    for (i, &(sym, _)) in DOUBLES.iter().enumerate() {
        syms.entry(sym).or_insert(&s.doubles[i] as *const f64 as usize);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constants_resolve_to_strings_and_numbers() {
        crate::init_foundation_classes();
        let mut syms = HashMap::new();
        register_symbols(&mut syms);
        let slot = syms["_CADynamicRangeHigh"] as *const usize;
        let s = unsafe { *slot } as *const std::ffi::c_void;
        assert_eq!(crate::strings::nsstring_to_string(s).as_deref(), Some("high"));
        let d = syms["_kCLLocationAccuracyHundredMeters"] as *const f64;
        assert_eq!(unsafe { *d }, 100.0);
        let mut names: Vec<&str> = STRINGS.iter().map(|(s, _)| *s).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), STRINGS.len(), "duplicate constant symbols");
    }
}
