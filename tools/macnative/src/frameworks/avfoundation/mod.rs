//! AVFoundation (capture, sample-buffer rendering, audio engine, player, asset reader/writer,
//! speech synthesis) and CoreMediaIO device list.

#![allow(non_snake_case, dead_code)]

pub mod audioapp;
pub mod camera;
pub mod capture;
pub mod devices;
pub mod engine;
pub mod player;
pub mod privacy;
pub mod sbuf;
pub mod speech;
pub mod util;
pub mod v4l2;

use crate::frameworks::audio::consts;
use crate::frameworks::coregraphics::cg::geom::{CGPoint, CGRect, CGSize};
use crate::frameworks::objc;
use std::sync::Once;

pub fn ensure() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        crate::frameworks::foundation::ensure();
        crate::frameworks::quartzcore::ensure();
        audioapp::register();
        devices::register();
        capture::register();
        sbuf::register();
        engine::register();
        player::register();
        speech::register();
    });
}

fn fp(f: *const ()) -> u64 {
    f as u64
}

fn f32_cell(key: &str, v: f32) -> u64 {
    consts::data_cell(key, &v.to_ne_bytes())
}

/// Fit a rectangle of `aspect` inside `bounds`, centred.
pub unsafe extern "C" fn AVMakeRectWithAspectRatioInsideRect(aspect: CGSize, bounds: CGRect) -> CGRect {
    if aspect.width <= 0.0 || aspect.height <= 0.0 || bounds.size.width <= 0.0 || bounds.size.height <= 0.0 {
        return CGRect { origin: bounds.origin, size: CGSize { width: 0.0, height: 0.0 } };
    }
    let scale = (bounds.size.width / aspect.width).min(bounds.size.height / aspect.height);
    let w = aspect.width * scale;
    let h = aspect.height * scale;
    CGRect {
        origin: CGPoint {
            x: bounds.origin.x + (bounds.size.width - w) * 0.5,
            y: bounds.origin.y + (bounds.size.height - h) * 0.5,
        },
        size: CGSize { width: w, height: h },
    }
}

pub fn resolve(name: &str) -> Option<u64> {
    let raw = name.strip_prefix('_').unwrap_or(name);
    if let Some(c) = raw.strip_prefix("OBJC_CLASS_$_") {
        if c.starts_with("AV") {
            ensure();
            let cls = objc::class_by_name(c);
            return (cls != 0).then_some(cls);
        }
        return None;
    }
    if let Some(c) = raw.strip_prefix("OBJC_METACLASS_$_") {
        if c.starts_with("AV") {
            ensure();
            let cls = objc::class_by_name(c);
            return (cls != 0).then_some(objc::class_metaclass(cls));
        }
        return None;
    }
    if !(raw.starts_with("AV") || raw.starts_with("CMIO")) {
        return None;
    }
    ensure();
    match raw {
        // CoreMediaIO functions
        "CMIOObjectGetPropertyData" => return Some(fp(devices::CMIOObjectGetPropertyData as *const ())),
        "CMIOObjectGetPropertyDataSize" => return Some(fp(devices::CMIOObjectGetPropertyDataSize as *const ())),
        "CMIOObjectHasProperty" => return Some(fp(devices::CMIOObjectHasProperty as *const ())),
        "CMIOObjectIsPropertySettable" => return Some(fp(devices::CMIOObjectIsPropertySettable as *const ())),
        "CMIOObjectSetPropertyData" => return Some(fp(devices::CMIOObjectSetPropertyData as *const ())),
        "CMIOObjectAddPropertyListener" => return Some(fp(devices::CMIOObjectAddPropertyListener as *const ())),
        "CMIOObjectRemovePropertyListener" => return Some(fp(devices::CMIOObjectRemovePropertyListener as *const ())),
        "CMIOObjectAddPropertyListenerBlock" => return Some(fp(devices::CMIOObjectAddPropertyListenerBlock as *const ())),
        "CMIOObjectRemovePropertyListenerBlock" => return Some(fp(devices::CMIOObjectRemovePropertyListenerBlock as *const ())),
        "CMIOObjectShow" => return Some(fp(devices::CMIOObjectShow as *const ())),
        // AVFoundation C functions
        "AVMakeRectWithAspectRatioInsideRect" => return Some(fp(AVMakeRectWithAspectRatioInsideRect as *const ())),
        // Float constants
        "AVSpeechUtteranceMinimumSpeechRate" => return Some(f32_cell(raw, speech::RATE_MIN)),
        "AVSpeechUtteranceDefaultSpeechRate" => return Some(f32_cell(raw, speech::RATE_DEFAULT)),
        "AVSpeechUtteranceMaximumSpeechRate" => return Some(f32_cell(raw, speech::RATE_MAX)),
        _ => {}
    }
    constant(raw)
}

fn constant(n: &str) -> Option<u64> {
    let text = match n {
        // Media types
        "AVMediaTypeVideo" => "vide",
        "AVMediaTypeAudio" => "soun",
        "AVMediaTypeText" => "text",
        "AVMediaTypeClosedCaption" => "clcp",
        "AVMediaTypeSubtitle" => "sbtl",
        "AVMediaTypeTimecode" => "tmcd",
        "AVMediaTypeMetadata" => "meta",
        "AVMediaTypeMuxed" => "muxx",
        "AVMediaTypeDepthData" => "dpth",
        "AVMediaTypeAuxiliaryPicture" => "auxv",

        // Capture device types
        "AVCaptureDeviceTypeBuiltInWideAngleCamera"
        | "AVCaptureDeviceTypeBuiltInTelephotoCamera"
        | "AVCaptureDeviceTypeBuiltInUltraWideCamera"
        | "AVCaptureDeviceTypeBuiltInDualCamera"
        | "AVCaptureDeviceTypeBuiltInDualWideCamera"
        | "AVCaptureDeviceTypeBuiltInTripleCamera"
        | "AVCaptureDeviceTypeBuiltInTrueDepthCamera"
        | "AVCaptureDeviceTypeBuiltInMicrophone"
        | "AVCaptureDeviceTypeMicrophone"
        | "AVCaptureDeviceTypeExternal"
        | "AVCaptureDeviceTypeExternalUnknown"
        | "AVCaptureDeviceTypeContinuityCamera"
        | "AVCaptureDeviceTypeDeskViewCamera" => n,

        // Capture session presets
        "AVCaptureSessionPresetPhoto"
        | "AVCaptureSessionPresetHigh"
        | "AVCaptureSessionPresetMedium"
        | "AVCaptureSessionPresetLow"
        | "AVCaptureSessionPreset320x240"
        | "AVCaptureSessionPreset352x288"
        | "AVCaptureSessionPreset640x480"
        | "AVCaptureSessionPreset960x540"
        | "AVCaptureSessionPreset1280x720"
        | "AVCaptureSessionPreset1920x1080"
        | "AVCaptureSessionPreset3840x2160"
        | "AVCaptureSessionPresetInputPriority" => n,

        // Notifications and userInfo keys
        "AVCaptureDeviceWasConnectedNotification"
        | "AVCaptureDeviceWasDisconnectedNotification"
        | "AVCaptureDeviceSubjectAreaDidChangeNotification"
        | "AVCaptureSessionRuntimeErrorNotification"
        | "AVCaptureSessionErrorKey"
        | "AVCaptureSessionDidStartRunningNotification"
        | "AVCaptureSessionDidStopRunningNotification"
        | "AVCaptureSessionWasInterruptedNotification"
        | "AVCaptureSessionInterruptionEndedNotification"
        | "AVCaptureSessionInterruptionReasonKey"
        | "AVAudioApplicationInputMuteStateChangeNotification"
        | "AVAudioApplicationMuteStateKey"
        | "AVAudioEngineConfigurationChangeNotification"
        | "AVSampleBufferDisplayLayerFailedToDecodeNotification"
        | "AVSampleBufferDisplayLayerFailedToDecodeNotificationErrorKey"
        | "AVSampleBufferDisplayLayerRequiresFlushToResumeDecodingDidChangeNotification"
        | "AVSampleBufferVideoRendererDidFailToDecodeNotification"
        | "AVSampleBufferVideoRendererDidFailToDecodeNotificationErrorKey"
        | "AVSampleBufferVideoRendererRequiresFlushToResumeDecodingDidChangeNotification"
        | "AVSampleBufferAudioRendererWasFlushedAutomaticallyNotification"
        | "AVSampleBufferAudioRendererFlushTimeKey"
        | "AVSampleBufferAudioRendererOutputConfigurationDidChangeNotification"
        | "AVPlayerItemDidPlayToEndTimeNotification"
        | "AVPlayerItemFailedToPlayToEndTimeNotification"
        | "AVPlayerItemFailedToPlayToEndTimeErrorKey"
        | "AVPlayerItemTimeJumpedNotification"
        | "AVPlayerItemPlaybackStalledNotification"
        | "AVPlayerItemNewAccessLogEntryNotification"
        | "AVPlayerItemNewErrorLogEntryNotification" => n,

        // Layer video gravity
        "AVLayerVideoGravityResizeAspect"
        | "AVLayerVideoGravityResizeAspectFill"
        | "AVLayerVideoGravityResize" => n,

        // Audio format settings keys
        "AVFormatIDKey"
        | "AVSampleRateKey"
        | "AVNumberOfChannelsKey"
        | "AVLinearPCMBitDepthKey"
        | "AVLinearPCMIsBigEndianKey"
        | "AVLinearPCMIsFloatKey"
        | "AVLinearPCMIsNonInterleaved"
        | "AVEncoderAudioQualityKey"
        | "AVEncoderBitRateKey"
        | "AVEncoderBitRatePerChannelKey"
        | "AVEncoderBitDepthHintKey"
        | "AVSampleRateConverterAudioQualityKey"
        | "AVChannelLayoutKey" => n,
        "AVLinearPCMIsNonInterleavedKey" => "AVLinearPCMIsNonInterleaved",

        // Video settings keys & values
        "AVVideoCodecKey"
        | "AVVideoWidthKey"
        | "AVVideoHeightKey"
        | "AVVideoScalingModeKey"
        | "AVVideoScalingModeFit"
        | "AVVideoScalingModeResize"
        | "AVVideoScalingModeResizeAspect"
        | "AVVideoScalingModeResizeAspectFill"
        | "AVVideoCompressionPropertiesKey"
        | "AVVideoColorPropertiesKey"
        | "AVVideoCleanApertureKey"
        | "AVVideoPixelAspectRatioKey" => n,
        "AVVideoCodecTypeH264" | "AVVideoCodecH264" => "avc1",
        "AVVideoCodecTypeHEVC" | "AVVideoCodecHEVC" => "hvc1",
        "AVVideoCodecTypeJPEG" | "AVVideoCodecJPEG" => "jpeg",
        "AVVideoCodecTypeAppleProRes422" | "AVVideoCodecAppleProRes422" => "apcn",
        "AVVideoCodecTypeAppleProRes4444" | "AVVideoCodecAppleProRes4444" => "ap4h",
        "AVVideoAverageBitRateKey" => "AverageBitRate",
        "AVVideoQualityKey" => "Quality",
        "AVVideoMaxKeyFrameIntervalKey" => "MaxKeyFrameInterval",
        "AVVideoMaxKeyFrameIntervalDurationKey" => "MaxKeyFrameIntervalDuration",
        "AVVideoAllowFrameReorderingKey" => "AllowFrameReordering",
        "AVVideoProfileLevelKey" => "ProfileLevel",
        "AVVideoExpectedSourceFrameRateKey" => "ExpectedFrameRate",
        "AVVideoAverageNonDroppableFrameRateKey" => "AverageNonDroppableFrameRate",
        "AVVideoH264EntropyModeKey" => "H264EntropyMode",
        "AVVideoH264EntropyModeCAVLC" => "CAVLC",
        "AVVideoH264EntropyModeCABAC" => "CABAC",
        "AVVideoProfileLevelH264Baseline30" => "H264_Baseline_3_0",
        "AVVideoProfileLevelH264Baseline31" => "H264_Baseline_3_1",
        "AVVideoProfileLevelH264Baseline41" => "H264_Baseline_4_1",
        "AVVideoProfileLevelH264BaselineAutoLevel" => "H264_Baseline_AutoLevel",
        "AVVideoProfileLevelH264Main30" => "H264_Main_3_0",
        "AVVideoProfileLevelH264Main31" => "H264_Main_3_1",
        "AVVideoProfileLevelH264Main32" => "H264_Main_3_2",
        "AVVideoProfileLevelH264Main41" => "H264_Main_4_1",
        "AVVideoProfileLevelH264MainAutoLevel" => "H264_Main_AutoLevel",
        "AVVideoProfileLevelH264High40" => "H264_High_4_0",
        "AVVideoProfileLevelH264High41" => "H264_High_4_1",
        "AVVideoProfileLevelH264HighAutoLevel" => "H264_High_AutoLevel",

        // File types, errors, asset options
        "AVFoundationErrorDomain" => "AVFoundationErrorDomain",
        "AVFileTypeQuickTimeMovie" => "com.apple.quicktime-movie",
        "AVFileTypeMPEG4" => "public.mpeg-4",
        "AVFileTypeAppleM4V" => "com.apple.m4v-video",
        "AVFileTypeAppleM4A" => "com.apple.m4a-audio",
        "AVFileType3GPP" => "public.3gpp",
        "AVFileTypeWAVE" => "com.microsoft.waveform-audio",
        "AVFileTypeAIFF" => "public.aiff-audio",
        "AVFileTypeAIFC" => "public.aifc-audio",
        "AVFileTypeAMR" => "org.3gpp.adaptive-multi-rate-audio",
        "AVFileTypeMPEGLayer3" => "public.mp3",
        "AVFileTypeCoreAudioFormat" => "com.apple.coreaudio-format",
        "AVURLAssetPreferPreciseDurationAndTimingKey"
        | "AVURLAssetReferenceRestrictionsKey"
        | "AVURLAssetHTTPCookiesKey" => n,
        _ => return None,
    };
    Some(consts::str_cell(n, text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frameworks::corefoundation::cf::{self, CFTypeRef};
    use crate::frameworks::coremedia::{cv, sample, time::CMTime};
    use util::*;

    #[test]
    fn avfoundation_classes_and_symbols_resolve() {
        ensure();
        for cls_name in [
            "AVCaptureDevice",
            "AVCaptureDeviceFormat",
            "AVFrameRateRange",
            "AVCaptureDeviceDiscoverySession",
            "AVCaptureDeviceInput",
            "AVCaptureSession",
            "AVCaptureVideoDataOutput",
            "AVCaptureAudioDataOutput",
            "AVCapturePhotoOutput",
            "AVCapturePhotoSettings",
            "AVCaptureVideoPreviewLayer",
            "AVAudioApplication",
            "AVAudioRoutingArbiter",
            "AVAudioEngine",
            "AVAudioPlayerNode",
            "AVAudioMixerNode",
            "AVAudioOutputNode",
            "AVAudioInputNode",
            "AVAudioFormat",
            "AVAudioPCMBuffer",
            "AVAudioFile",
            "AVAsset",
            "AVURLAsset",
            "AVAssetTrack",
            "AVPlayer",
            "AVQueuePlayer",
            "AVPlayerItem",
            "AVPlayerLayer",
            "AVAssetReader",
            "AVAssetReaderTrackOutput",
            "AVAssetWriter",
            "AVAssetWriterInput",
            "AVAssetWriterInputPixelBufferAdaptor",
            "AVSampleBufferDisplayLayer",
            "AVSampleBufferVideoRenderer",
            "AVSampleBufferAudioRenderer",
            "AVSampleBufferRenderSynchronizer",
            "AVSpeechSynthesizer",
            "AVSpeechUtterance",
            "AVSpeechSynthesisVoice",
        ] {
            let c = objc::class_by_name(cls_name);
            assert_ne!(c, 0, "class {cls_name} not registered");
            assert_eq!(resolve(&format!("_OBJC_CLASS_$_{cls_name}")), Some(c));
        }

        for sym in [
            "_AVMediaTypeVideo",
            "_AVMediaTypeAudio",
            "_AVMediaTypeMuxed",
            "_AVCaptureDeviceTypeBuiltInWideAngleCamera",
            "_AVCaptureDeviceTypeExternalUnknown",
            "_AVCaptureDeviceWasConnectedNotification",
            "_AVCaptureDeviceWasDisconnectedNotification",
            "_AVCaptureSessionRuntimeErrorNotification",
            "_AVCaptureSessionErrorKey",
            "_AVVideoScalingModeResizeAspectFill",
            "_AVVideoScalingModeKey",
            "_AVVideoCodecTypeJPEG",
            "_AVVideoCodecTypeH264",
            "_AVVideoCodecKey",
            "_AVVideoWidthKey",
            "_AVVideoHeightKey",
            "_AVVideoAverageBitRateKey",
            "_AVVideoProfileLevelH264BaselineAutoLevel",
            "_AVLayerVideoGravityResize",
            "_AVFormatIDKey",
            "_AVSampleRateKey",
            "_AVNumberOfChannelsKey",
            "_AVLinearPCMBitDepthKey",
            "_AVLinearPCMIsBigEndianKey",
            "_AVLinearPCMIsFloatKey",
            "_AVLinearPCMIsNonInterleaved",
            "_AVSampleBufferAudioRendererFlushTimeKey",
            "_AVSampleBufferAudioRendererWasFlushedAutomaticallyNotification",
            "_AVSampleBufferDisplayLayerFailedToDecodeNotification",
            "_AVSampleBufferDisplayLayerFailedToDecodeNotificationErrorKey",
            "_AVSampleBufferDisplayLayerRequiresFlushToResumeDecodingDidChangeNotification",
            "_AVFileTypeMPEG4",
            "_AVSpeechUtteranceDefaultSpeechRate",
            "_AVSpeechUtteranceMaximumSpeechRate",
            "_CMIOObjectGetPropertyData",
            "_AVMakeRectWithAspectRatioInsideRect",
        ] {
            assert!(resolve(sym).is_some(), "symbol {sym} did not resolve");
        }

        let v_cell = resolve("_AVMediaTypeVideo").unwrap() as *const u64;
        assert_eq!(text(unsafe { *v_cell }), "vide");
        let r_cell = resolve("_AVSpeechUtteranceDefaultSpeechRate").unwrap() as *const f32;
        assert!((unsafe { *r_cell } - 0.5).abs() < 1e-6);

        let r = unsafe {
            AVMakeRectWithAspectRatioInsideRect(
                CGSize { width: 16.0, height: 9.0 },
                CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 160.0, height: 160.0 } },
            )
        };
        assert!((r.size.width - 160.0).abs() < 1e-6 && (r.size.height - 90.0).abs() < 1e-6 && (r.origin.y - 35.0).abs() < 1e-6);
    }

    #[test]
    fn asset_writer_reader_and_player_round_trip_mp4() {
        ensure();
        crate::frameworks::audio::backend::force_null();
        if crate::frameworks::audio::ff::fmt().is_none() {
            eprintln!("SKIP asset writer/reader: libavformat.so.62 not installed");
            return;
        }
        let dir = std::env::var("TMPDIR").unwrap_or_else(|_| "/tmp".into());
        let mp4 = format!("{dir}/obuntu-writer-{}.mp4", std::process::id());
        let url = send(cls("NSURL"), "fileURLWithPath:", &[ns(&mp4)]);
        let mut err = 0u64;
        let writer = send(
            cls("AVAssetWriter"),
            "assetWriterWithURL:fileType:error:",
            &[url, ns("public.mpeg-4"), &mut err as *mut u64 as u64],
        );
        assert_ne!(writer, 0);
        let settings = ns_dict(&[
            ("AVVideoCodecKey", ns("avc1")),
            ("AVVideoWidthKey", ns_number_i(64)),
            ("AVVideoHeightKey", ns_number_i(48)),
        ]);
        let input = send(cls("AVAssetWriterInput"), "assetWriterInputWithMediaType:outputSettings:", &[ns("vide"), settings]);
        let adaptor = send(
            cls("AVAssetWriterInputPixelBufferAdaptor"),
            "assetWriterInputPixelBufferAdaptorWithAssetWriterInput:sourcePixelBufferAttributes:",
            &[input, 0],
        );
        assert_eq!(send(writer, "canAddInput:", &[input]) & 1, 1);
        send(writer, "addInput:", &[input]);
        assert_eq!(send(writer, "startWriting", &[]) & 1, 1);

        let mut frame_bytes = vec![0u8; 64 * 48 * 4];
        for px in frame_bytes.chunks_exact_mut(4) {
            px.copy_from_slice(&[30, 180, 40, 255]);
        }
        let pb = cv::create_bgra(64, 48, &frame_bytes, 64 * 4);
        assert!(!pb.is_null());
        let append_sel = objc::selector("appendPixelBuffer:withPresentationTime:");
        let append_imp = objc::find_method_imp(adaptor, append_sel);
        let append_fn: extern "C" fn(u64, u64, u64, CMTime) -> u64 = unsafe { std::mem::transmute(append_imp) };
        for i in 0..12 {
            assert_eq!(append_fn(adaptor, append_sel, pb as u64, CMTime::new(i, 10)) & 1, 1);
        }
        cv::release(pb);
        send(input, "markAsFinished", &[]);
        assert_eq!(send(writer, "finishWriting", &[]) & 1, 1);

        // Read back with AVURLAsset + AVAssetReaderTrackOutput (decoded BGRA frames).
        let asset = send(cls("AVURLAsset"), "URLAssetWithURL:options:", &[url, 0]);
        assert_eq!(send(asset, "isPlayable", &[]) & 1, 1);
        let vtracks = array_items(send(asset, "tracksWithMediaType:", &[ns("vide")]));
        assert_eq!(vtracks.len(), 1);
        let reader = send(cls("AVAssetReader"), "assetReaderWithAsset:error:", &[asset, 0]);
        assert_ne!(reader, 0);
        let out_settings = ns_dict(&[("PixelFormatType", ns_number_i(cv::PF_BGRA as i64))]);
        let out = send(
            cls("AVAssetReaderTrackOutput"),
            "assetReaderTrackOutputWithTrack:outputSettings:",
            &[vtracks[0], out_settings],
        );
        send(reader, "addOutput:", &[out]);
        assert_eq!(send(reader, "startReading", &[]) & 1, 1);
        let mut count = 0;
        loop {
            let sb = send(out, "copyNextSampleBuffer", &[]);
            if sb == 0 {
                break;
            }
            let img = unsafe { sample::CMSampleBufferGetImageBuffer(sb as CFTypeRef) };
            assert!(!img.is_null());
            assert_eq!((cv::width(img), cv::height(img)), (64, 48));
            cf::release(sb as CFTypeRef);
            count += 1;
        }
        assert!(count >= 8, "decoded {count} frames from written MP4");

        // Play through AVPlayer + AVPlayerLayer and check the layer gets an IOSurface frame.
        let player = send(cls("AVPlayer"), "playerWithURL:", &[url]);
        let layer = send(cls("AVPlayerLayer"), "playerLayerWithPlayer:", &[player]);
        send(player, "play", &[]);
        let t0 = std::time::Instant::now();
        while send(layer, "contents", &[]) == 0 && t0.elapsed().as_millis() < 2000 {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_ne!(send(layer, "contents", &[]), 0, "AVPlayerLayer received decoded frame");
        send(player, "pause", &[]);
        let _ = std::fs::remove_file(&mp4);
    }
}
