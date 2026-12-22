//! AVFoundation: sample-buffer rendering, assets and playback, capture, audio engine and
//! speech, as Objective-C classes.

#[macro_use]
pub mod util;

pub mod asset;
pub mod audioapp;
pub mod constants;
pub mod display;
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
];

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        audioapp::register();
        renderers::register();
        display::register();
        asset::register();
        reader::register();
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
}
