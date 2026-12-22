//! VideoToolbox: VTDecompressionSession, VTCompressionSession, VTPixelTransferSession on NVDEC /
//! NVENC / VA-API with libavcodec software fallbacks (see codec.rs, hw.rs).

#![allow(non_snake_case, dead_code)]

pub mod codec;
pub mod hw;
pub mod session;

use crate::frameworks::audio::consts;

fn fp(f: *const ()) -> u64 {
    f as u64
}

pub fn resolve(name: &str) -> Option<u64> {
    let n = name.strip_prefix('_').unwrap_or(name);
    if let Some(c) = n.strip_prefix("OBJC_CLASS_$_") {
        if c.starts_with("VT") {
            session::ensure_classes();
            let cls = crate::frameworks::objc::class_by_name(c);
            return (cls != 0).then_some(cls);
        }
        return None;
    }
    if !n.starts_with("VT") && !n.starts_with("kVT") {
        return None;
    }
    if n.starts_with("kVT") {
        // kVT<Group>_<Name> -> "<Name>" (what the SDK headers define the constants as)
        let text = n.find('_').map(|i| &n[i + 1..])?;
        return Some(consts::str_cell(n, text));
    }
    use session::*;
    Some(match n {
        "VTDecompressionSessionCreate" => fp(VTDecompressionSessionCreate as *const ()),
        "VTDecompressionSessionDecodeFrame" => fp(VTDecompressionSessionDecodeFrame as *const ()),
        "VTDecompressionSessionDecodeFrameWithOutputHandler" => fp(VTDecompressionSessionDecodeFrameWithOutputHandler as *const ()),
        "VTDecompressionSessionWaitForAsynchronousFrames" => fp(VTDecompressionSessionWaitForAsynchronousFrames as *const ()),
        "VTDecompressionSessionFinishDelayedFrames" => fp(VTDecompressionSessionFinishDelayedFrames as *const ()),
        "VTDecompressionSessionCanAcceptFormatDescription" => fp(VTDecompressionSessionCanAcceptFormatDescription as *const ()),
        "VTDecompressionSessionInvalidate" => fp(VTDecompressionSessionInvalidate as *const ()),
        "VTDecompressionSessionGetTypeID" => fp(VTDecompressionSessionGetTypeID as *const ()),
        "VTIsHardwareDecodeSupported" => fp(VTIsHardwareDecodeSupported as *const ()),
        "VTRegisterSupplementalVideoDecoderIfAvailable" => fp(VTRegisterSupplementalVideoDecoderIfAvailable as *const ()),
        "VTRegisterProfessionalVideoWorkflowVideoDecoders" => fp(VTRegisterSupplementalVideoDecoderIfAvailable as *const ()),
        "VTCompressionSessionCreate" => fp(VTCompressionSessionCreate as *const ()),
        "VTCompressionSessionEncodeFrame" => fp(VTCompressionSessionEncodeFrame as *const ()),
        "VTCompressionSessionEncodeFrameWithOutputHandler" => fp(VTCompressionSessionEncodeFrameWithOutputHandler as *const ()),
        "VTCompressionSessionCompleteFrames" => fp(VTCompressionSessionCompleteFrames as *const ()),
        "VTCompressionSessionPrepareToEncodeFrames" => fp(VTCompressionSessionPrepareToEncodeFrames as *const ()),
        "VTCompressionSessionGetPixelBufferPool" => fp(VTCompressionSessionGetPixelBufferPool as *const ()),
        "VTCompressionSessionInvalidate" => fp(VTCompressionSessionInvalidate as *const ()),
        "VTCompressionSessionGetTypeID" => fp(VTCompressionSessionGetTypeID as *const ()),
        "VTPixelTransferSessionCreate" => fp(VTPixelTransferSessionCreate as *const ()),
        "VTPixelTransferSessionTransferImage" => fp(VTPixelTransferSessionTransferImage as *const ()),
        "VTPixelTransferSessionInvalidate" => fp(VTPixelTransferSessionInvalidate as *const ()),
        "VTPixelTransferSessionGetTypeID" => fp(VTPixelTransferSessionGetTypeID as *const ()),
        "VTSessionSetProperty" => fp(VTSessionSetProperty as *const ()),
        "VTSessionSetProperties" => fp(VTSessionSetProperties as *const ()),
        "VTSessionCopyProperty" => fp(VTSessionCopyProperty as *const ()),
        "VTSessionCopySerializableProperties" => fp(VTSessionCopySerializableProperties as *const ()),
        "VTSessionCopySupportedPropertyDictionary" => fp(VTSessionCopySupportedPropertyDictionary as *const ()),
        _ => return None,
    })
}
