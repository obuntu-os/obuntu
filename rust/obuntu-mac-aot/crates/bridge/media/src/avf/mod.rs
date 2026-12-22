//! AVFoundation: sample-buffer rendering, assets and playback, capture, audio engine and
//! speech, as Objective-C classes.

#[macro_use]
pub mod util;
pub mod v4l2;

pub mod asset;
pub mod audioapp;
pub mod camera;
pub mod capture;
pub mod cmio;
pub mod constants;
pub mod devices;
pub mod display;
pub mod photo;
pub mod privacy;
pub mod reader;
pub mod renderers;

use obuntu_abi_objc::runtime::object_getClass;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Once;

/// Classes apps can link against.
const CLASSES: &[(&str, &str)] = &[
    ("_OBJC_CLASS_$_AVAudioApplication", "_OBJC_METACLASS_$_AVAudioApplication"),
    ("_OBJC_CLASS_$_AVAudioRoutingArbiter", "_OBJC_METACLASS_$_AVAudioRoutingArbiter"),
    ("_OBJC_CLASS_$_AVSampleBufferRenderSynchronizer", "_OBJC_METACLASS_$_AVSampleBufferRenderSynchronizer"),
    ("_OBJC_CLASS_$_AVSampleBufferAudioRenderer", "_OBJC_METACLASS_$_AVSampleBufferAudioRenderer"),
    ("_OBJC_CLASS_$_AVSampleBufferVideoRenderer", "_OBJC_METACLASS_$_AVSampleBufferVideoRenderer"),
    ("_OBJC_CLASS_$_AVSampleBufferDisplayLayer", "_OBJC_METACLASS_$_AVSampleBufferDisplayLayer"),
    ("_OBJC_CLASS_$_AVAsset", "_OBJC_METACLASS_$_AVAsset"),
    ("_OBJC_CLASS_$_AVURLAsset", "_OBJC_METACLASS_$_AVURLAsset"),
    ("_OBJC_CLASS_$_AVAssetTrack", "_OBJC_METACLASS_$_AVAssetTrack"),
    ("_OBJC_CLASS_$_AVAssetReader", "_OBJC_METACLASS_$_AVAssetReader"),
    ("_OBJC_CLASS_$_AVAssetReaderOutput", "_OBJC_METACLASS_$_AVAssetReaderOutput"),
    ("_OBJC_CLASS_$_AVAssetReaderTrackOutput", "_OBJC_METACLASS_$_AVAssetReaderTrackOutput"),
    ("_OBJC_CLASS_$_AVCaptureDevice", "_OBJC_METACLASS_$_AVCaptureDevice"),
    ("_OBJC_CLASS_$_AVCaptureDeviceFormat", "_OBJC_METACLASS_$_AVCaptureDeviceFormat"),
    ("_OBJC_CLASS_$_AVFrameRateRange", "_OBJC_METACLASS_$_AVFrameRateRange"),
    ("_OBJC_CLASS_$_AVCaptureDeviceDiscoverySession", "_OBJC_METACLASS_$_AVCaptureDeviceDiscoverySession"),
    ("_OBJC_CLASS_$_AVCaptureInput", "_OBJC_METACLASS_$_AVCaptureInput"),
    ("_OBJC_CLASS_$_AVCaptureDeviceInput", "_OBJC_METACLASS_$_AVCaptureDeviceInput"),
    ("_OBJC_CLASS_$_AVCaptureSession", "_OBJC_METACLASS_$_AVCaptureSession"),
    ("_OBJC_CLASS_$_AVCaptureConnection", "_OBJC_METACLASS_$_AVCaptureConnection"),
    ("_OBJC_CLASS_$_AVCaptureOutput", "_OBJC_METACLASS_$_AVCaptureOutput"),
    ("_OBJC_CLASS_$_AVCaptureVideoDataOutput", "_OBJC_METACLASS_$_AVCaptureVideoDataOutput"),
    ("_OBJC_CLASS_$_AVCaptureAudioDataOutput", "_OBJC_METACLASS_$_AVCaptureAudioDataOutput"),
    ("_OBJC_CLASS_$_AVCapturePhotoOutput", "_OBJC_METACLASS_$_AVCapturePhotoOutput"),
    ("_OBJC_CLASS_$_AVCapturePhotoSettings", "_OBJC_METACLASS_$_AVCapturePhotoSettings"),
    ("_OBJC_CLASS_$_AVCaptureResolvedPhotoSettings", "_OBJC_METACLASS_$_AVCaptureResolvedPhotoSettings"),
    ("_OBJC_CLASS_$_AVCapturePhoto", "_OBJC_METACLASS_$_AVCapturePhoto"),
    ("_OBJC_CLASS_$_AVCaptureVideoPreviewLayer", "_OBJC_METACLASS_$_AVCaptureVideoPreviewLayer"),
];

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        audioapp::register();
        renderers::register();
        display::register();
        asset::register();
        reader::register();
        devices::register();
        capture::register();
        photo::register();
    });
    for (class_symbol, metaclass_symbol) in CLASSES {
        let name = class_symbol.trim_start_matches("_OBJC_CLASS_$_");
        let cls = util::class(name) as usize;
        if cls != 0 {
            syms.insert(class_symbol, cls);
            syms.insert(metaclass_symbol, object_getClass(cls as *const c_void) as usize);
        }
    }
    constants::register_symbols(syms);
    cmio::register_symbols(syms);
}
