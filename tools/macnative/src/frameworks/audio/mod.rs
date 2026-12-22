//! Audio for Mac apps: CoreAudio HAL, AudioUnit, AudioToolbox, CoreMIDI on PipeWire & ALSA Sequencer.
//! Extension CF type slots 192..=255 are shared with coremedia/videotoolbox/avfoundation.

#![allow(non_snake_case, dead_code)]

pub mod backend;
pub mod consts;
pub mod midi;
pub mod convert;
pub mod converter;
pub mod dl;
pub mod ff;
pub mod file;
pub mod hal;
pub mod pod;
pub mod pw;
pub mod queue;
pub mod services;
pub mod types;
pub mod unit;

fn fp(f: *const ()) -> u64 {
    f as u64
}

pub fn resolve(name: &str) -> Option<u64> {
    let n = name.strip_prefix('_').unwrap_or(name);
    lookup(n)
}

fn lookup(n: &str) -> Option<u64> {
    use hal::*;
    use unit::*;
    Some(match n {
        "AudioObjectHasProperty" => fp(AudioObjectHasProperty as *const ()),
        "AudioGetCurrentHostTime" => fp(audio_get_current_host_time as *const ()),
        "AudioConvertHostTimeToNanos" | "AudioConvertNanosToHostTime" => fp(audio_host_time_id as *const ()),
        "AudioHardwareUnload" => fp(audio_hardware_unload as *const ()),
        "AVAudioTimePitchAlgorithmSpectral" => av_audio_const("Spectral"),
        "AVAudioTimePitchAlgorithmTimeDomain" => av_audio_const("TimeDomain"),
        "AVAudioTimePitchAlgorithmVarispeed" => av_audio_const("Varispeed"),
        "AudioObjectIsPropertySettable" => fp(AudioObjectIsPropertySettable as *const ()),
        "AudioObjectGetPropertyDataSize" => fp(AudioObjectGetPropertyDataSize as *const ()),
        "AudioObjectGetPropertyData" => fp(AudioObjectGetPropertyData as *const ()),
        "AudioObjectSetPropertyData" => fp(AudioObjectSetPropertyData as *const ()),
        "AudioObjectAddPropertyListener" => fp(AudioObjectAddPropertyListener as *const ()),
        "AudioObjectRemovePropertyListener" => fp(AudioObjectRemovePropertyListener as *const ()),
        "AudioObjectAddPropertyListenerBlock" => fp(AudioObjectAddPropertyListenerBlock as *const ()),
        "AudioObjectRemovePropertyListenerBlock" => fp(AudioObjectRemovePropertyListenerBlock as *const ()),
        "AudioDeviceCreateIOProcID" => fp(AudioDeviceCreateIOProcID as *const ()),
        "AudioDeviceCreateIOProcIDWithBlock" => fp(AudioDeviceCreateIOProcIDWithBlock as *const ()),
        "AudioDeviceDestroyIOProcID" => fp(AudioDeviceDestroyIOProcID as *const ()),
        "AudioDeviceStart" => fp(AudioDeviceStart as *const ()),
        "AudioDeviceStop" => fp(AudioDeviceStop as *const ()),
        "AudioDeviceDuck" => fp(AudioDeviceDuck as *const ()),
        "AudioDeviceGetCurrentTime" => fp(AudioDeviceGetCurrentTime as *const ()),
        "AudioDeviceTranslateTime" => fp(AudioDeviceTranslateTime as *const ()),
        "AudioHardwareCreateAggregateDevice" => fp(AudioHardwareCreateAggregateDevice as *const ()),
        "AudioHardwareDestroyAggregateDevice" => fp(AudioHardwareDestroyAggregateDevice as *const ()),
        "AudioHardwareCreateProcessTap" => fp(AudioHardwareCreateProcessTap as *const ()),
        "AudioHardwareDestroyProcessTap" => fp(AudioHardwareDestroyProcessTap as *const ()),
        "AudioComponentFindNext" => fp(AudioComponentFindNext as *const ()),
        "AudioComponentGetDescription" => fp(AudioComponentGetDescription as *const ()),
        "AudioComponentGetVersion" => fp(AudioComponentGetVersion as *const ()),
        "AudioComponentCopyName" => fp(AudioComponentCopyName as *const ()),
        "AudioComponentCount" => fp(AudioComponentCount as *const ()),
        "AudioComponentInstanceNew" => fp(AudioComponentInstanceNew as *const ()),
        "AudioComponentInstanceDispose" => fp(AudioComponentInstanceDispose as *const ()),
        "AudioComponentInstanceGetComponent" => fp(AudioComponentInstanceGetComponent as *const ()),
        "AudioUnitGetPropertyInfo" => fp(AudioUnitGetPropertyInfo as *const ()),
        "AudioUnitGetProperty" => fp(AudioUnitGetProperty as *const ()),
        "AudioUnitSetProperty" => fp(AudioUnitSetProperty as *const ()),
        "AudioUnitAddPropertyListener" => fp(AudioUnitAddPropertyListener as *const ()),
        "AudioUnitRemovePropertyListenerWithUserData" => fp(AudioUnitRemovePropertyListenerWithUserData as *const ()),
        "AudioUnitSetParameter" => fp(AudioUnitSetParameter as *const ()),
        "AudioUnitGetParameter" => fp(AudioUnitGetParameter as *const ()),
        "AudioUnitAddRenderNotify" => fp(AudioUnitAddRenderNotify as *const ()),
        "AudioUnitRemoveRenderNotify" => fp(AudioUnitRemoveRenderNotify as *const ()),
        "AudioUnitInitialize" => fp(AudioUnitInitialize as *const ()),
        "AudioUnitUninitialize" => fp(AudioUnitUninitialize as *const ()),
        "AudioUnitReset" => fp(AudioUnitReset as *const ()),
        "AudioUnitRender" => fp(AudioUnitRender as *const ()),
        "AudioOutputUnitStart" => fp(AudioOutputUnitStart as *const ()),
        "AudioOutputUnitStop" => fp(AudioOutputUnitStop as *const ()),
        _ => return lookup2(n),
    })
}

fn lookup2(n: &str) -> Option<u64> {
    use converter::*;
    Some(match n {
        "AudioConverterNew" => fp(AudioConverterNew as *const ()),
        "AudioConverterNewSpecific" => fp(AudioConverterNewSpecific as *const ()),
        "AudioConverterDispose" => fp(AudioConverterDispose as *const ()),
        "AudioConverterReset" => fp(AudioConverterReset as *const ()),
        "AudioConverterFillComplexBuffer" => fp(AudioConverterFillComplexBuffer as *const ()),
        "AudioConverterConvertComplexBuffer" => fp(AudioConverterConvertComplexBuffer as *const ()),
        "AudioConverterConvertBuffer" => fp(AudioConverterConvertBuffer as *const ()),
        "AudioConverterGetPropertyInfo" => fp(AudioConverterGetPropertyInfo as *const ()),
        "AudioConverterGetProperty" => fp(AudioConverterGetProperty as *const ()),
        "AudioConverterSetProperty" => fp(AudioConverterSetProperty as *const ()),
        "AudioFormatGetPropertyInfo" => fp(AudioFormatGetPropertyInfo as *const ()),
        "AudioFormatGetProperty" => fp(AudioFormatGetProperty as *const ()),
        _ => return lookup3(n),
    })
}

fn lookup3(n: &str) -> Option<u64> {
    use file::*;
    Some(match n {
        "AudioFileOpenURL" => fp(AudioFileOpenURL as *const ()),
        "AudioFileOpenWithCallbacks" => fp(AudioFileOpenWithCallbacks as *const ()),
        "AudioFileCreateWithURL" => fp(AudioFileCreateWithURL as *const ()),
        "AudioFileInitializeWithCallbacks" => fp(AudioFileInitializeWithCallbacks as *const ()),
        "AudioFileClose" => fp(AudioFileClose as *const ()),
        "AudioFileOptimize" => fp(AudioFileOptimize as *const ()),
        "AudioFileReadPacketData" => fp(AudioFileReadPacketData as *const ()),
        "AudioFileReadPackets" => fp(AudioFileReadPackets as *const ()),
        "AudioFileReadBytes" => fp(AudioFileReadBytes as *const ()),
        "AudioFileWriteBytes" => fp(AudioFileWriteBytes as *const ()),
        "AudioFileWritePackets" => fp(AudioFileWritePackets as *const ()),
        "AudioFileGetPropertyInfo" => fp(AudioFileGetPropertyInfo as *const ()),
        "AudioFileGetProperty" => fp(AudioFileGetProperty as *const ()),
        "AudioFileSetProperty" => fp(AudioFileSetProperty as *const ()),
        "AudioFileGetGlobalInfoSize" => fp(AudioFileGetGlobalInfoSize as *const ()),
        "AudioFileGetGlobalInfo" => fp(AudioFileGetGlobalInfo as *const ()),
        "ExtAudioFileOpenURL" => fp(ExtAudioFileOpenURL as *const ()),
        "ExtAudioFileWrapAudioFileID" => fp(ExtAudioFileWrapAudioFileID as *const ()),
        "ExtAudioFileCreateWithURL" => fp(ExtAudioFileCreateWithURL as *const ()),
        "ExtAudioFileDispose" => fp(ExtAudioFileDispose as *const ()),
        "ExtAudioFileSetProperty" => fp(ExtAudioFileSetProperty as *const ()),
        "ExtAudioFileGetPropertyInfo" => fp(ExtAudioFileGetPropertyInfo as *const ()),
        "ExtAudioFileGetProperty" => fp(ExtAudioFileGetProperty as *const ()),
        "ExtAudioFileRead" => fp(ExtAudioFileRead as *const ()),
        "ExtAudioFileSeek" => fp(ExtAudioFileSeek as *const ()),
        "ExtAudioFileTell" => fp(ExtAudioFileTell as *const ()),
        "ExtAudioFileWrite" => fp(ExtAudioFileWrite as *const ()),
        "ExtAudioFileWriteAsync" => fp(ExtAudioFileWriteAsync as *const ()),
        _ => return lookup4(n),
    })
}

fn lookup4(n: &str) -> Option<u64> {
    use queue::*;
    Some(match n {
        "AudioQueueNewOutput" => fp(AudioQueueNewOutput as *const ()),
        "AudioQueueNewInput" => fp(AudioQueueNewInput as *const ()),
        "AudioQueueNewOutputWithDispatchQueue" => fp(AudioQueueNewOutputWithDispatchQueue as *const ()),
        "AudioQueueNewInputWithDispatchQueue" => fp(AudioQueueNewInputWithDispatchQueue as *const ()),
        "AudioQueueAllocateBuffer" => fp(AudioQueueAllocateBuffer as *const ()),
        "AudioQueueAllocateBufferWithPacketDescriptions" => fp(AudioQueueAllocateBufferWithPacketDescriptions as *const ()),
        "AudioQueueFreeBuffer" => fp(AudioQueueFreeBuffer as *const ()),
        "AudioQueueEnqueueBuffer" => fp(AudioQueueEnqueueBuffer as *const ()),
        "AudioQueueEnqueueBufferWithParameters" => fp(AudioQueueEnqueueBufferWithParameters as *const ()),
        "AudioQueueStart" => fp(AudioQueueStart as *const ()),
        "AudioQueuePrime" => fp(AudioQueuePrime as *const ()),
        "AudioQueueStop" => fp(AudioQueueStop as *const ()),
        "AudioQueuePause" => fp(AudioQueuePause as *const ()),
        "AudioQueueFlush" => fp(AudioQueueFlush as *const ()),
        "AudioQueueReset" => fp(AudioQueueReset as *const ()),
        "AudioQueueDispose" => fp(AudioQueueDispose as *const ()),
        "AudioQueueSetParameter" => fp(AudioQueueSetParameter as *const ()),
        "AudioQueueGetParameter" => fp(AudioQueueGetParameter as *const ()),
        "AudioQueueGetPropertySize" => fp(AudioQueueGetPropertySize as *const ()),
        "AudioQueueGetProperty" => fp(AudioQueueGetProperty as *const ()),
        "AudioQueueSetProperty" => fp(AudioQueueSetProperty as *const ()),
        "AudioQueueAddPropertyListener" => fp(AudioQueueAddPropertyListener as *const ()),
        "AudioQueueRemovePropertyListener" => fp(AudioQueueRemovePropertyListener as *const ()),
        "AudioQueueGetCurrentTime" => fp(AudioQueueGetCurrentTime as *const ()),
        "AudioQueueDeviceGetCurrentTime" => fp(AudioQueueDeviceGetCurrentTime as *const ()),
        "AudioQueueDeviceGetNearestStartTime" => fp(AudioQueueDeviceGetNearestStartTime as *const ()),
        "AudioQueueDeviceTranslateTime" => fp(AudioQueueDeviceTranslateTime as *const ()),
        "AudioQueueCreateTimeline" => fp(AudioQueueCreateTimeline as *const ()),
        "AudioQueueDisposeTimeline" => fp(AudioQueueDisposeTimeline as *const ()),
        _ => return lookup5(n),
    })
}

fn lookup5(n: &str) -> Option<u64> {
    use services::*;
    Some(match n {
        "AudioServicesCreateSystemSoundID" => fp(AudioServicesCreateSystemSoundID as *const ()),
        "AudioServicesDisposeSystemSoundID" => fp(AudioServicesDisposeSystemSoundID as *const ()),
        "AudioServicesPlaySystemSound" => fp(AudioServicesPlaySystemSound as *const ()),
        "AudioServicesPlaySystemSoundWithCompletion" => fp(AudioServicesPlaySystemSoundWithCompletion as *const ()),
        "AudioServicesPlayAlertSound" => fp(AudioServicesPlayAlertSound as *const ()),
        "AudioServicesPlayAlertSoundWithCompletion" => fp(AudioServicesPlayAlertSoundWithCompletion as *const ()),
        "AudioServicesAddSystemSoundCompletion" => fp(AudioServicesAddSystemSoundCompletion as *const ()),
        "AudioServicesRemoveSystemSoundCompletion" => fp(AudioServicesRemoveSystemSoundCompletion as *const ()),
        "AudioServicesGetPropertyInfo" => fp(AudioServicesGetPropertyInfo as *const ()),
        "AudioServicesGetProperty" => fp(AudioServicesGetProperty as *const ()),
        "AudioServicesSetProperty" => fp(AudioServicesSetProperty as *const ()),
        "CAClockNew" => fp(CAClockNew as *const ()),
        "CAClockDispose" => fp(CAClockDispose as *const ()),
        "CAClockSetProperty" => fp(CAClockSetProperty as *const ()),
        "CAClockGetProperty" => fp(CAClockGetProperty as *const ()),
        "CAClockGetPropertyInfo" => fp(CAClockGetPropertyInfo as *const ()),
        "CAClockStart" => fp(CAClockStart as *const ()),
        "CAClockStop" => fp(CAClockStop as *const ()),
        "CAClockGetCurrentTime" => fp(CAClockGetCurrentTime as *const ()),
        "CAClockSetCurrentTime" => fp(CAClockSetCurrentTime as *const ()),
        "CAClockGetStartTime" => fp(CAClockGetStartTime as *const ()),
        _ => return midi::lookup(n).or_else(|| lookup_openal(n)),
    })
}

/// Forward OpenAL (`al*` / `alc*`) symbols directly to host `libopenal.so.1` via `dlopen`/`dlsym`.
fn lookup_openal(n: &str) -> Option<u64> {
    let rest = n.strip_prefix("alc").or_else(|| n.strip_prefix("al"))?;
    if !rest.as_bytes().first().is_some_and(|b| b.is_ascii_uppercase()) {
        return None;
    }
    use std::ffi::{c_char, c_void, CString};
    use std::sync::OnceLock;
    extern "C" {
        fn dlopen(name: *const c_char, flags: i32) -> *mut c_void;
        fn dlsym(h: *mut c_void, name: *const c_char) -> *mut c_void;
    }
    static OPENAL: OnceLock<usize> = OnceLock::new();
    let h = *OPENAL.get_or_init(|| unsafe {
        for cand in [c"libopenal.so.1", c"libopenal.so"] {
            let p = dlopen(cand.as_ptr(), 0x102);
            if !p.is_null() {
                return p as usize;
            }
        }
        0
    });
    if h == 0 {
        return None;
    }
    let cname = CString::new(n).ok()?;
    let sym = unsafe { dlsym(h as *mut c_void, cname.as_ptr()) } as u64;
    (sym != 0).then_some(sym)
}

extern "C" fn audio_get_current_host_time() -> u64 {
    crate::frameworks::mach::absolute_time()
}

extern "C" fn audio_host_time_id(t: u64) -> u64 {
    t
}

extern "C" fn audio_hardware_unload() -> i32 {
    0
}

fn av_audio_const(name: &'static str) -> u64 {
    consts::str_cell(name, name)
}
