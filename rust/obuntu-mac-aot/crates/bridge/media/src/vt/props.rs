//! `VTSession` properties. Only properties that change what a session does are accepted;
//! apps ask for the supported list and work without the rest.

use super::{compress, decompress, transfer, ERR_INVALID_SESSION, ERR_PARAMETER, ERR_PROPERTY_NOT_SUPPORTED, ERR_PROPERTY_READ_ONLY};
use crate::obj::{self, lock};
use obuntu_bridge_audio::cf::{self, CFTypeRef};
use obuntu_bridge_audio::consts;
use std::collections::HashMap;
use std::sync::Mutex;

/// A property's name, CoreFoundation type and whether apps may set it.
pub type Spec = (&'static str, &'static str, bool);

#[derive(Default)]
pub struct Props(Mutex<Vec<(String, usize)>>);

impl Props {
    /// Stores a value; null puts the property back to its default.
    fn set(&self, k: &str, v: CFTypeRef) {
        let mut g = lock(&self.0);
        let old = g.iter().position(|(name, _)| name == k).map(|i| g.remove(i));
        if !v.is_null() {
            g.push((k.to_string(), cf::retain(v) as usize));
        }
        drop(g);
        if let Some((_, old)) = old {
            cf::release(old as CFTypeRef);
        }
    }
    /// The value (a new reference), or null.
    fn copy(&self, k: &str) -> CFTypeRef {
        lock(&self.0).iter().find(|(name, _)| name == k).map_or(std::ptr::null(), |(_, v)| cf::retain(*v as CFTypeRef))
    }
    fn read<T>(&self, k: &str, f: impl FnOnce(CFTypeRef) -> Option<T>) -> Option<T> {
        let v = self.copy(k);
        let r = if v.is_null() { None } else { f(v) };
        cf::release(v);
        r
    }
    pub fn f64(&self, k: &str) -> Option<f64> {
        self.read(k, cf::num_as_f64)
    }
    pub fn bool(&self, k: &str) -> Option<bool> {
        self.read(k, |v| Some(cf::bool_of(v)))
    }
    pub fn text(&self, k: &str) -> Option<String> {
        self.read(k, cf::str_text)
    }
    pub fn numbers(&self, k: &str) -> Option<Vec<f64>> {
        self.read(k, |v| cf::arr_values(v).into_iter().map(cf::num_as_f64).collect())
    }
}
impl Drop for Props {
    fn drop(&mut self) {
        for (_, v) in self.0.get_mut().unwrap_or_else(|e| e.into_inner()).drain(..) {
            cf::release(v as CFTypeRef);
        }
    }
}

const DECOMPRESSION: &[Spec] = &[("UsingHardwareAcceleratedVideoDecoder", "CFBoolean", false)];

enum Session<'a> {
    Dec(&'a decompress::Session),
    Comp(&'a compress::Session),
    Xfer(&'a transfer::Session),
}

fn session<'a>(s: CFTypeRef) -> Option<Session<'a>> {
    if let Some(d) = obj::get(s) {
        return Some(Session::Dec(d));
    }
    if let Some(c) = obj::get(s) {
        return Some(Session::Comp(c));
    }
    obj::get(s).map(Session::Xfer)
}

impl Session<'_> {
    fn props(&self) -> &Props {
        match self {
            Session::Dec(d) => &d.props,
            Session::Comp(c) => &c.props,
            Session::Xfer(x) => &x.props,
        }
    }
    fn specs(&self) -> &'static [Spec] {
        match self {
            Session::Dec(_) => DECOMPRESSION,
            Session::Comp(_) => compress::PROPERTIES,
            Session::Xfer(_) => transfer::PROPERTIES,
        }
    }
    /// Whether the session can honour this value.
    fn accepts(&self, key: &str, value: CFTypeRef) -> bool {
        match self {
            Session::Dec(_) => true,
            Session::Comp(c) => c.accepts(key, value),
            Session::Xfer(_) => transfer::accepts(key, value),
        }
    }
    /// Properties whose value is the session's state (a new reference).
    fn live(&self, key: &str) -> Option<CFTypeRef> {
        match (self, key) {
            (Session::Dec(d), "UsingHardwareAcceleratedVideoDecoder") => Some(cf::num_bool(d.hardware)),
            (Session::Comp(c), _) => c.live(key),
            _ => None,
        }
    }
}

pub unsafe extern "C" fn VTSessionSetProperty(s: CFTypeRef, key: CFTypeRef, value: CFTypeRef) -> i32 {
    let Some(sess) = session(s) else { return ERR_INVALID_SESSION };
    let Some(k) = cf::str_text(key) else { return ERR_PARAMETER };
    let Some((_, _, writable)) = sess.specs().iter().find(|p| p.0 == k) else { return ERR_PROPERTY_NOT_SUPPORTED };
    if !writable {
        return ERR_PROPERTY_READ_ONLY;
    }
    if !value.is_null() && !sess.accepts(&k, value) {
        return ERR_PROPERTY_NOT_SUPPORTED;
    }
    sess.props().set(&k, value);
    if let Session::Comp(c) = sess {
        c.property_changed(&k);
    }
    0
}
pub unsafe extern "C" fn VTSessionSetProperties(s: CFTypeRef, dict: CFTypeRef) -> i32 {
    if session(s).is_none() {
        return ERR_INVALID_SESSION;
    }
    cf::dict_pairs(dict).into_iter().map(|(k, v)| VTSessionSetProperty(s, k, v)).find(|r| *r != 0).unwrap_or(0)
}
pub unsafe extern "C" fn VTSessionCopyProperty(s: CFTypeRef, key: CFTypeRef, _a: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    let Some(sess) = session(s) else { return ERR_INVALID_SESSION };
    let Some(k) = cf::str_text(key).filter(|_| !out.is_null()) else { return ERR_PARAMETER };
    if !sess.specs().iter().any(|p| p.0 == k) {
        return ERR_PROPERTY_NOT_SUPPORTED;
    }
    // A supported property that was never set has no value to report.
    *out = sess.live(&k).unwrap_or_else(|| sess.props().copy(&k));
    0
}
pub unsafe extern "C" fn VTSessionCopySerializableProperties(s: CFTypeRef, _a: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    let Some(sess) = session(s) else { return ERR_INVALID_SESSION };
    if out.is_null() {
        return ERR_PARAMETER;
    }
    let g = lock(&sess.props().0);
    *out = cf::dict_owned(g.iter().map(|(k, v)| (k.as_str(), cf::retain(*v as CFTypeRef))).collect());
    0
}
pub unsafe extern "C" fn VTSessionCopySupportedPropertyDictionary(s: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    let Some(sess) = session(s) else { return ERR_INVALID_SESSION };
    if out.is_null() {
        return ERR_PARAMETER;
    }
    let describe = |(name, ty, rw): &Spec| {
        let status = if *rw { "ReadWrite" } else { "ReadOnly" };
        (*name, cf::dict_owned(vec![("PropertyType", cf::str_new(ty)), ("ReadWriteStatus", cf::str_new(status))]))
    };
    *out = cf::dict_owned(sess.specs().iter().map(describe).collect());
    0
}

/// Constants whose text is their name after the first underscore, as the framework defines them.
const NAMES: &[&str] = &[
    "_kVTCompressionPropertyKey_AllowTemporalCompression",
    "_kVTCompressionPropertyKey_FieldCount",
    "_kVTCompressionPropertyKey_FieldDetail",
    "_kVTCompressionPropertyKey_H264EntropyMode",
    "_kVTCompressionPropertyKey_MaxH264SliceBytes",
    "_kVTCompressionPropertyKey_MultiPassStorage",
    "_kVTCompressionPropertyKey_PixelAspectRatio",
    "_kVTCompressionPropertyKey_PreserveDynamicHDRMetadata",
    "_kVTCompressionPropertyKey_Quality",
    "_kVTCompressionPropertyKey_SpatialAdaptiveQPLevel",
    "_kVTCompressionPropertyKey_SuggestedLookAheadFrameCount",
    "_kVTDownsamplingMode_Average",
    "_kVTDownsamplingMode_Decimate",
    "_kVTH264EntropyMode_CABAC",
    "_kVTH264EntropyMode_CAVLC",
    "_kVTPixelRotationPropertyKey_FlipHorizontalOrientation",
    "_kVTPixelRotationPropertyKey_FlipVerticalOrientation",
    "_kVTPixelRotationPropertyKey_Rotation",
    "_kVTPixelTransferPropertyKey_DestinationCleanAperture",
    "_kVTPixelTransferPropertyKey_DownsamplingMode",
    "_kVTVideoEncoderSpecification_RequiredEncoderGPURegistryID",
    "_kVTCompressionPropertyKey_AllowFrameReordering",
    "_kVTCompressionPropertyKey_AverageBitRate",
    "_kVTCompressionPropertyKey_BaseLayerBitRateFraction",
    "_kVTCompressionPropertyKey_BaseLayerFrameRateFraction",
    "_kVTCompressionPropertyKey_CalculateMeanSquaredError",
    "_kVTCompressionPropertyKey_ColorPrimaries",
    "_kVTCompressionPropertyKey_ContentLightLevelInfo",
    "_kVTCompressionPropertyKey_DataRateLimits",
    "_kVTCompressionPropertyKey_EnableLTR",
    "_kVTCompressionPropertyKey_EncoderID",
    "_kVTCompressionPropertyKey_ExpectedFrameRate",
    "_kVTCompressionPropertyKey_HDRMetadataInsertionMode",
    "_kVTCompressionPropertyKey_MasteringDisplayColorVolume",
    "_kVTCompressionPropertyKey_MaxAllowedFrameQP",
    "_kVTCompressionPropertyKey_MaxFrameDelayCount",
    "_kVTCompressionPropertyKey_MaxKeyFrameInterval",
    "_kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration",
    "_kVTCompressionPropertyKey_MinAllowedFrameQP",
    "_kVTCompressionPropertyKey_OutputBitDepth",
    "_kVTCompressionPropertyKey_PixelTransferProperties",
    "_kVTCompressionPropertyKey_PrioritizeEncodingSpeedOverQuality",
    "_kVTCompressionPropertyKey_ProfileLevel",
    "_kVTCompressionPropertyKey_RealTime",
    "_kVTCompressionPropertyKey_ReferenceBufferCount",
    "_kVTCompressionPropertyKey_SupportsBaseFrameQP",
    "_kVTCompressionPropertyKey_TransferFunction",
    "_kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder",
    "_kVTCompressionPropertyKey_YCbCrMatrix",
    "_kVTDecompressionPropertyKey_RealTime",
    "_kVTDecompressionPropertyKey_UsingHardwareAcceleratedVideoDecoder",
    "_kVTEncodeFrameOptionKey_AcknowledgedLTRTokens",
    "_kVTEncodeFrameOptionKey_BaseFrameQP",
    "_kVTEncodeFrameOptionKey_ForceKeyFrame",
    "_kVTEncodeFrameOptionKey_ForceLTRRefresh",
    "_kVTHDRMetadataInsertionMode_Auto",
    "_kVTHDRMetadataInsertionMode_None",
    "_kVTPixelTransferPropertyKey_DestinationColorPrimaries",
    "_kVTPixelTransferPropertyKey_DestinationTransferFunction",
    "_kVTPixelTransferPropertyKey_DestinationYCbCrMatrix",
    "_kVTPixelTransferPropertyKey_RealTime",
    "_kVTPixelTransferPropertyKey_ScalingMode",
    "_kVTProfileLevel_H264_Baseline_3_0",
    "_kVTProfileLevel_H264_Baseline_3_1",
    "_kVTProfileLevel_H264_Baseline_3_2",
    "_kVTProfileLevel_H264_Baseline_4_0",
    "_kVTProfileLevel_H264_Baseline_4_1",
    "_kVTProfileLevel_H264_Baseline_4_2",
    "_kVTProfileLevel_H264_Baseline_5_0",
    "_kVTProfileLevel_H264_Baseline_5_1",
    "_kVTProfileLevel_H264_Baseline_5_2",
    "_kVTProfileLevel_H264_Baseline_AutoLevel",
    "_kVTProfileLevel_H264_ConstrainedBaseline_AutoLevel",
    "_kVTProfileLevel_H264_ConstrainedHigh_AutoLevel",
    "_kVTProfileLevel_H264_High_3_0",
    "_kVTProfileLevel_H264_High_3_1",
    "_kVTProfileLevel_H264_High_3_2",
    "_kVTProfileLevel_H264_High_4_0",
    "_kVTProfileLevel_H264_High_4_1",
    "_kVTProfileLevel_H264_High_4_2",
    "_kVTProfileLevel_H264_High_5_0",
    "_kVTProfileLevel_H264_High_5_1",
    "_kVTProfileLevel_H264_High_5_2",
    "_kVTProfileLevel_H264_High_AutoLevel",
    "_kVTProfileLevel_H264_Main_3_0",
    "_kVTProfileLevel_H264_Main_3_1",
    "_kVTProfileLevel_H264_Main_3_2",
    "_kVTProfileLevel_H264_Main_4_0",
    "_kVTProfileLevel_H264_Main_4_1",
    "_kVTProfileLevel_H264_Main_4_2",
    "_kVTProfileLevel_H264_Main_5_0",
    "_kVTProfileLevel_H264_Main_5_1",
    "_kVTProfileLevel_H264_Main_5_2",
    "_kVTProfileLevel_H264_Main_AutoLevel",
    "_kVTProfileLevel_HEVC_Main10_AutoLevel",
    "_kVTProfileLevel_HEVC_Main42210_AutoLevel",
    "_kVTProfileLevel_HEVC_Main_AutoLevel",
    "_kVTSampleAttachmentKey_QualityMetrics",
    "_kVTSampleAttachmentKey_RequireLTRAcknowledgementToken",
    "_kVTSampleAttachmentQualityMetricsKey_ChromaBlueMeanSquaredError",
    "_kVTSampleAttachmentQualityMetricsKey_ChromaRedMeanSquaredError",
    "_kVTSampleAttachmentQualityMetricsKey_LumaMeanSquaredError",
    "_kVTScalingMode_CropSourceToCleanAperture",
    "_kVTScalingMode_Letterbox",
    "_kVTScalingMode_Normal",
    "_kVTScalingMode_Trim",
    "_kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder",
    "_kVTVideoDecoderSpecification_RequireHardwareAcceleratedVideoDecoder",
    "_kVTVideoEncoderSpecification_EnableHardwareAcceleratedVideoEncoder",
    "_kVTVideoEncoderSpecification_EnableLowLatencyRateControl",
    "_kVTVideoEncoderSpecification_EncoderID",
    "_kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder",
];

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    for name in NAMES {
        let text = name[1..].split_once('_').map_or(*name, |(_, t)| t);
        syms.insert(name, consts::str_cell(text));
    }
    // What describes a property, and the turns a picture can make.
    for (name, text) in [
        ("_kVTPropertyTypeKey", "PropertyType"),
        ("_kVTPropertyReadWriteStatusKey", "ReadWriteStatus"),
        ("_kVTPropertyShouldBeSerializedKey", "ShouldBeSerialized"),
        ("_kVTPropertySupportedValueMinimumKey", "SupportedValueMinimum"),
        ("_kVTPropertySupportedValueMaximumKey", "SupportedValueMaximum"),
        ("_kVTPropertySupportedValueListKey", "SupportedValueList"),
        ("_kVTPropertyDocumentationKey", "Documentation"),
        ("_kVTRotation_0", "0"),
        ("_kVTRotation_CW90", "CW90"),
        ("_kVTRotation_180", "180"),
        ("_kVTRotation_CCW90", "CCW90"),
    ] {
        syms.insert(name, consts::str_cell(text));
    }
    let entries: &[(&'static str, *const ())] = &[
        ("_VTSessionSetProperty", VTSessionSetProperty as *const ()),
        ("_VTSessionSetProperties", VTSessionSetProperties as *const ()),
        ("_VTSessionCopyProperty", VTSessionCopyProperty as *const ()),
        ("_VTSessionCopySerializableProperties", VTSessionCopySerializableProperties as *const ()),
        ("_VTSessionCopySupportedPropertyDictionary", VTSessionCopySupportedPropertyDictionary as *const ()),
    ];
    syms.extend(entries.iter().map(|&(name, f)| (name, f as usize)));
}
