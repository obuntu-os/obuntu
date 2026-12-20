//! Native CoreAudio / AudioToolbox / AudioQueue -> PipeWire (`libpipewire-0.3.so.0`)
//! real-time lock-free ring-buffer audio bridge.

pub mod avfoundation;
pub mod coreaudio;
pub mod coreaudio_ext;
pub mod coremedia;
pub mod coremidi;
pub mod ext_audio_file;
pub mod pipewire;
pub mod ringbuf;

use std::collections::HashMap;

pub use coreaudio::{
    audio_component_find_next, audio_component_instance_dispose, audio_component_instance_new,
    audio_output_unit_start, audio_output_unit_stop, audio_queue_allocate_buffer,
    audio_queue_dispose, audio_queue_enqueue_buffer, audio_queue_free_buffer,
    audio_queue_new_output, audio_queue_pause, audio_queue_set_parameter, audio_queue_start,
    audio_queue_stop, audio_unit_get_property, audio_unit_initialize, audio_unit_render,
    audio_unit_reset, audio_unit_set_property, audio_unit_uninitialize, AURenderCallbackStruct,
    AudioComponentDescription, AudioComponentHandle, AudioQueue, AudioQueueBuffer,
    AudioStreamBasicDescription, CoreAudioUnit, K_AUDIO_FORMAT_LINEAR_PCM,
    K_AUDIO_UNIT_PROPERTY_SET_RENDER_CALLBACK, K_AUDIO_UNIT_PROPERTY_STREAM_FORMAT,
};
pub use coreaudio_ext::{
    AudioBuffer, AudioBufferList, AudioObjectPropertyAddress, AudioStreamPacketDescription,
    CAClockTime, CMTime, K_CM_TIME_INVALID, K_CM_TIME_ZERO,
};
pub use coremedia::{CMBlockBuffer, CMSampleBuffer};
pub use coremidi::{MIDIEventList, MIDIEventPacket};
pub use pipewire::{probe_pipewire, PipeWireInfo, PipeWireRuntime};
pub use ringbuf::AudioRingBuffer;

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let entries: [(&'static str, usize); 20] = [
        ("_AudioComponentFindNext", audio_component_find_next as *const () as usize),
        ("_AudioComponentInstanceNew", audio_component_instance_new as *const () as usize),
        ("_AudioComponentInstanceDispose", audio_component_instance_dispose as *const () as usize),
        ("_AudioUnitInitialize", audio_unit_initialize as *const () as usize),
        ("_AudioUnitUninitialize", audio_unit_uninitialize as *const () as usize),
        ("_AudioUnitSetProperty", audio_unit_set_property as *const () as usize),
        ("_AudioUnitGetProperty", audio_unit_get_property as *const () as usize),
        ("_AudioUnitRender", audio_unit_render as *const () as usize),
        ("_AudioUnitReset", audio_unit_reset as *const () as usize),
        ("_AudioOutputUnitStart", audio_output_unit_start as *const () as usize),
        ("_AudioOutputUnitStop", audio_output_unit_stop as *const () as usize),
        ("_AudioQueueNewOutput", audio_queue_new_output as *const () as usize),
        ("_AudioQueueAllocateBuffer", audio_queue_allocate_buffer as *const () as usize),
        ("_AudioQueueFreeBuffer", audio_queue_free_buffer as *const () as usize),
        ("_AudioQueueEnqueueBuffer", audio_queue_enqueue_buffer as *const () as usize),
        ("_AudioQueueStart", audio_queue_start as *const () as usize),
        ("_AudioQueuePause", audio_queue_pause as *const () as usize),
        ("_AudioQueueStop", audio_queue_stop as *const () as usize),
        ("_AudioQueueDispose", audio_queue_dispose as *const () as usize),
        ("_AudioQueueSetParameter", audio_queue_set_parameter as *const () as usize),
    ];
    for (k, v) in entries {
        syms.insert(k, v);
    }
    coreaudio_ext::register_coreaudio_ext_symbols(syms);
    ext_audio_file::register_ext_audio_file_symbols(syms);
    coremedia::register_coremedia_symbols(syms);
    coremidi::register_coremidi_symbols(syms);
    avfoundation::register_avfoundation_symbols(syms);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::c_void;
    use std::sync::atomic::Ordering;

    #[test]
    fn pipewire_host_probe_and_rt_ring_buffer_work() {
        let info = probe_pipewire();
        assert!(info.available, "libpipewire-0.3.so.0 must be available on Obuntu");
        assert!(info.library_version.is_some());
        assert!(info.has_main_loop && info.has_stream_api);

        let mut rb = AudioRingBuffer::new(512);
        let input = [0.25f32, -0.5, 0.75, 1.0];
        assert_eq!(rb.push(&input), 4);
        assert_eq!(rb.available_read(), 4);
        let mut out = [0.0f32; 4];
        assert_eq!(rb.pop(&mut out), 4);
        assert_eq!(out, input);

        // Verify wrap-around across ring boundary
        let block = [0.125f32; 128];
        let mut recv = [0.0f32; 128];
        for _ in 0..8 {
            assert_eq!(rb.push_shared(&block), 128);
            assert_eq!(rb.pop(&mut recv), 128);
            assert_eq!(recv[0], 0.125);
            assert_eq!(recv[127], 0.125);
        }
    }

    #[test]
    fn coreaudio_component_unit_and_audio_queue_lifecycle_work() {
        let mut syms = HashMap::new();
        register_symbols(&mut syms);
        assert!(syms.len() >= 18 + 32 + 7 + 36);

        // AudioComponent -> AudioUnit lifecycle
        let desc = AudioComponentDescription::default();
        let comp = audio_component_find_next(std::ptr::null(), &desc);
        assert!(!comp.is_null());
        let mut unit: *mut c_void = std::ptr::null_mut();
        assert_eq!(audio_component_instance_new(comp, &mut unit), 0);
        assert!(!unit.is_null());

        let mut fmt = AudioStreamBasicDescription::default();
        fmt.sample_rate = 44_100.0;
        fmt.channels_per_frame = 2;
        assert_eq!(
            audio_unit_set_property(
                unit,
                K_AUDIO_UNIT_PROPERTY_STREAM_FORMAT,
                0,
                0,
                &fmt as *const _ as *const c_void,
                std::mem::size_of::<AudioStreamBasicDescription>() as u32,
            ),
            0
        );
        let mut out_fmt = AudioStreamBasicDescription::default();
        let mut out_sz = std::mem::size_of::<AudioStreamBasicDescription>() as u32;
        assert_eq!(
            audio_unit_get_property(
                unit,
                K_AUDIO_UNIT_PROPERTY_STREAM_FORMAT,
                0,
                0,
                &mut out_fmt as *mut _ as *mut c_void,
                &mut out_sz,
            ),
            0
        );
        assert_eq!(out_fmt.sample_rate, 44_100.0);

        assert_eq!(audio_unit_initialize(unit), 0);
        assert_eq!(audio_output_unit_start(unit), 0);
        assert!(unsafe { (*(unit as *const CoreAudioUnit)).running.load(Ordering::Acquire) });
        assert_eq!(audio_output_unit_stop(unit), 0);
        assert_eq!(audio_unit_uninitialize(unit), 0);
        assert_eq!(audio_component_instance_dispose(unit), 0);
        drop(unsafe { Box::from_raw(comp as *mut AudioComponentHandle) });

        // AudioQueue lifecycle with real PCM ring-buffer enqueue
        let mut aq: *mut c_void = std::ptr::null_mut();
        assert_eq!(
            audio_queue_new_output(
                &fmt,
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
                0,
                &mut aq,
            ),
            0
        );
        let mut buf: *mut AudioQueueBuffer = std::ptr::null_mut();
        assert_eq!(audio_queue_allocate_buffer(aq, 256, &mut buf), 0);
        unsafe {
            let pcm = [0.5f32, -0.25, 0.75, -1.0];
            std::ptr::copy_nonoverlapping(pcm.as_ptr() as *const u8, (*buf).audio_data as *mut u8, 16);
            (*buf).audio_data_byte_size = 16;
        }
        assert_eq!(audio_queue_enqueue_buffer(aq, buf, 0, std::ptr::null()), 0);
        assert_eq!(audio_queue_start(aq, std::ptr::null()), 0);
        let mut popped = [0.0f32; 4];
        let n = unsafe { (*(aq as *const AudioQueue)).ring_buffer.pop(&mut popped) };
        assert_eq!(n, 4);
        assert_eq!(popped, [0.5, -0.25, 0.75, -1.0]);
        assert_eq!(audio_queue_stop(aq, 1), 0);
        assert_eq!(audio_queue_free_buffer(aq, buf), 0);
        assert_eq!(audio_queue_dispose(aq, 1), 0);
    }

    #[test]
    fn coremedia_cmtime_converter_hal_file_clock_and_avfoundation_work() {
        use obuntu_abi_foundation::strings::nsstring_to_string;
        use obuntu_abi_objc::runtime::{objc_alloc_init, objc_msgSend, ObjcClass};
        use obuntu_abi_objc::selector::intern_sel;

        let mut syms = HashMap::new();
        register_symbols(&mut syms);

        // CMTime exact rational math
        let half = coreaudio_ext::cm_time_make(1, 2);
        let third = coreaudio_ext::cm_time_make(1, 3);
        let sum = coreaudio_ext::cm_time_add(half, third);
        assert_eq!((sum.value, sum.timescale), (5, 6));
        assert!((coreaudio_ext::cm_time_get_seconds(sum) - 5.0 / 6.0).abs() < 1e-12);
        let diff = coreaudio_ext::cm_time_subtract(sum, third);
        assert_eq!(coreaudio_ext::cm_time_compare(diff, half), 0);
        assert_eq!(coreaudio_ext::cm_time_compare(half, third), 1);
        assert!(coreaudio_ext::cm_time_get_seconds(K_CM_TIME_INVALID).is_nan());
        assert_eq!(coreaudio_ext::cm_time_get_seconds(K_CM_TIME_ZERO), 0.0);

        // AudioConverter i16 -> f32 PCM conversion
        let mut src_fmt = AudioStreamBasicDescription::default();
        src_fmt.bits_per_channel = 16;
        src_fmt.channels_per_frame = 1;
        src_fmt.bytes_per_frame = 2;
        src_fmt.bytes_per_packet = 2;
        let mut dst_fmt = AudioStreamBasicDescription::default();
        dst_fmt.bits_per_channel = 32;
        dst_fmt.channels_per_frame = 1;
        dst_fmt.bytes_per_frame = 4;
        dst_fmt.bytes_per_packet = 4;
        let mut conv: *mut c_void = std::ptr::null_mut();
        assert_eq!(coreaudio_ext::audio_converter_new(&src_fmt, &dst_fmt, &mut conv), 0);
        assert_eq!(coreaudio_ext::audio_converter_reset(conv), 0);

        let in_pcm: [i16; 2] = [16384, -16384];
        extern "C" fn feed_i16(
            _: *mut c_void,
            io_pkts: *mut u32,
            io_data: *mut AudioBufferList,
            _: *mut *mut c_void,
            ud: *mut c_void,
        ) -> i32 {
            unsafe {
                *io_pkts = 2;
                (*io_data).buffers[0].data = ud;
                (*io_data).buffers[0].data_byte_size = 4;
            }
            0
        }
        let mut out_pcm = [0.0f32; 2];
        let mut out_abl = AudioBufferList {
            number_buffers: 1,
            buffers: [AudioBuffer {
                number_channels: 1,
                data_byte_size: 8,
                data: out_pcm.as_mut_ptr() as *mut c_void,
            }],
        };
        let mut pkts = 2u32;
        assert_eq!(
            coreaudio_ext::audio_converter_fill_complex_buffer(
                conv,
                feed_i16 as *const c_void,
                in_pcm.as_ptr() as *mut c_void,
                &mut pkts,
                &mut out_abl,
                std::ptr::null_mut(),
            ),
            0
        );
        assert_eq!(pkts, 2);
        assert!((out_pcm[0] - 0.5).abs() < 1e-4);
        assert!((out_pcm[1] + 0.5).abs() < 1e-4);
        assert_eq!(coreaudio_ext::audio_converter_dispose(conv), 0);

        // AudioObject HAL queries
        let addr_out = AudioObjectPropertyAddress {
            selector: u32::from_be_bytes(*b"dOut"),
            scope: 0,
            element: 0,
        };
        let mut sz = 0u32;
        assert_eq!(coreaudio_ext::audio_object_get_property_data_size(1, &addr_out, 0, std::ptr::null(), &mut sz), 0);
        assert_eq!(sz, 4);
        let mut dev_id = 0u32;
        assert_eq!(
            coreaudio_ext::audio_object_get_property_data(1, &addr_out, 0, std::ptr::null(), &mut sz, &mut dev_id as *mut u32 as *mut c_void),
            0
        );
        assert_eq!(dev_id, 1);

        // AudioFormatGetProperty Linear PCM derivation
        let mut partial = AudioStreamBasicDescription {
            sample_rate: 44_100.0,
            format_id: K_AUDIO_FORMAT_LINEAR_PCM,
            format_flags: 0x0c,
            bytes_per_packet: 0,
            frames_per_packet: 0,
            bytes_per_frame: 0,
            channels_per_frame: 2,
            bits_per_channel: 16,
            reserved: 0,
        };
        let mut fmt_sz = std::mem::size_of::<AudioStreamBasicDescription>() as u32;
        assert_eq!(
            coreaudio_ext::audio_format_get_property(
                u32::from_be_bytes(*b"fmti"),
                0,
                std::ptr::null(),
                &mut fmt_sz,
                &mut partial as *mut _ as *mut c_void,
            ),
            0
        );
        assert_eq!(partial.bytes_per_frame, 4);
        assert_eq!(partial.frames_per_packet, 1);

        // AudioFileOpenURL with a real temporary WAV file
        let wav_path = std::env::temp_dir().join("obuntu_audio_file_test.wav");
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&44u32.to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
        wav.extend_from_slice(&2u16.to_le_bytes()); // stereo
        wav.extend_from_slice(&48_000u32.to_le_bytes());
        wav.extend_from_slice(&192_000u32.to_le_bytes());
        wav.extend_from_slice(&4u16.to_le_bytes()); // block align
        wav.extend_from_slice(&16u16.to_le_bytes()); // bits
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&8u32.to_le_bytes());
        wav.extend_from_slice(&[0u8; 8]);
        std::fs::write(&wav_path, &wav).unwrap();
        let cpath = std::ffi::CString::new(wav_path.to_str().unwrap()).unwrap();
        let mut af: *mut c_void = std::ptr::null_mut();
        assert_eq!(coreaudio_ext::audio_file_open_url(cpath.as_ptr() as *const c_void, 1, 0, &mut af), 0);
        let mut byte_cnt = 0u64;
        let mut bc_sz = 8u32;
        assert_eq!(
            coreaudio_ext::audio_file_get_property(af, u32::from_be_bytes(*b"bcnt"), &mut bc_sz, &mut byte_cnt as *mut u64 as *mut c_void),
            0
        );
        assert_eq!(byte_cnt, 8);
        assert_eq!(coreaudio_ext::audio_file_close(af), 0);
        let _ = std::fs::remove_file(&wav_path);

        // CAClock start / set / get / stop
        let mut clk: *mut c_void = std::ptr::null_mut();
        assert_eq!(coreaudio_ext::ca_clock_new(0, &mut clk), 0);
        let set_t = CAClockTime { format: u32::from_be_bytes(*b"secs"), reserved: 0, time_u64: 12.5f64.to_bits() };
        assert_eq!(coreaudio_ext::ca_clock_set_current_time(clk, &set_t), 0);
        assert_eq!(coreaudio_ext::ca_clock_start(clk), 0);
        let mut cur_t = CAClockTime::default();
        assert_eq!(coreaudio_ext::ca_clock_get_current_time(clk, u32::from_be_bytes(*b"secs"), &mut cur_t), 0);
        assert!(f64::from_bits(cur_t.time_u64) >= 12.5);
        assert_eq!(coreaudio_ext::ca_clock_stop(clk), 0);
        assert_eq!(coreaudio_ext::ca_clock_dispose(clk), 0);

        // AVFoundation constants & ObjC classes
        let key_ptr = unsafe { *(syms["_AVSampleRateKey"] as *const *const c_void) };
        assert_eq!(nsstring_to_string(key_ptr).as_deref(), Some("AVSampleRateKey"));

        let engine = objc_alloc_init(syms["_OBJC_CLASS_$_AVAudioEngine"] as *const ObjcClass);
        assert_eq!(objc_msgSend(engine, intern_sel("startAndReturnError:"), 0, 0, 0, 0) as usize, 1);
        assert_eq!(objc_msgSend(engine, intern_sel("isRunning"), 0, 0, 0, 0) as usize, 1);
        objc_msgSend(engine, intern_sel("stop"), 0, 0, 0, 0);
        assert_eq!(objc_msgSend(engine, intern_sel("isRunning"), 0, 0, 0, 0) as usize, 0);

        let pcm = objc_alloc_init(syms["_OBJC_CLASS_$_AVAudioPCMBuffer"] as *const ObjcClass);
        objc_msgSend(pcm, intern_sel("initWithPCMFormat:frameCapacity:"), 0, 256, 0, 0);
        assert_eq!(objc_msgSend(pcm, intern_sel("frameCapacity"), 0, 0, 0, 0) as usize, 256);
        assert!(!objc_msgSend(pcm, intern_sel("floatChannelData"), 0, 0, 0, 0).is_null());

        let arbiter = objc_msgSend(
            syms["_OBJC_CLASS_$_AVAudioRoutingArbiter"] as *mut c_void,
            intern_sel("sharedRoutingArbiter"),
            0, 0, 0, 0,
        );
        assert!(!arbiter.is_null());
    }

    #[test]
    fn extended_coreaudio_extaudiofile_coremedia_coremidi_and_avfoundation_work() {
        use obuntu_abi_foundation::strings::{nsstring_from_str, nsstring_to_string};
        use obuntu_abi_objc::runtime::{objc_alloc_init, objc_msgSend, ObjcClass};
        use obuntu_abi_objc::selector::intern_sel;

        let mut syms = HashMap::new();
        register_symbols(&mut syms);

        // Verify every single audited symbol is registered
        let required = [
            "_AudioUnitRender", "_AudioUnitReset",
            "_AudioObjectHasProperty", "_AudioObjectAddPropertyListener", "_AudioObjectRemovePropertyListener",
            "_AudioConverterNew", "_AudioConverterDispose", "_AudioConverterGetProperty",
            "_AudioConverterGetPropertyInfo", "_AudioConverterFillComplexBuffer",
            "_AudioFileOpenURL", "_AudioFileCreateWithURL", "_AudioFileClose",
            "_AudioFileGetProperty", "_AudioFileSetProperty", "_AudioFileReadPacketData", "_AudioFileWritePackets",
            "_ExtAudioFileOpenURL", "_ExtAudioFileDispose", "_ExtAudioFileGetProperty",
            "_ExtAudioFileSetProperty", "_ExtAudioFileRead",
            "_CMBlockBufferCreateWithMemoryBlock", "_CMBlockBufferCreateContiguous",
            "_CMBlockBufferGetDataLength", "_CMBlockBufferGetDataPointer",
            "_CMBlockBufferIsRangeContiguous", "_CMBlockBufferCopyDataBytes",
            "_CMSampleBufferGetDataBuffer", "_CMSampleBufferGetTotalSampleSize",
            "_CMSampleBufferGetNumSamples", "_CMTimeMake", "_CMTimeGetSeconds",
            "_MIDIClientCreate", "_MIDIClientDispose", "_MIDIGetNumberOfSources",
            "_MIDIGetNumberOfDestinations", "_MIDIGetSource", "_MIDIGetDestination",
            "_MIDIInputPortCreateWithProtocol", "_MIDIOutputPortCreate", "_MIDIPortConnectSource",
            "_MIDIEventListInit", "_MIDIEventListAdd", "_MIDISendEventList",
            "_MIDIObjectGetIntegerProperty", "_MIDIObjectGetStringProperty",
            "_AVCaptureDeviceTypeBuiltInWideAngleCamera", "_AVCaptureDeviceTypeExternal",
            "_AVCaptureDeviceTypeExternalUnknown", "_AVCaptureDeviceTypeContinuityCamera",
            "_AVCaptureDeviceTypeDeskViewCamera",
            "_OBJC_CLASS_$_AVAudioPlayer", "_OBJC_CLASS_$_AVAudioRecorder",
            "_OBJC_CLASS_$_AVAudioConverter", "_OBJC_CLASS_$_AVAudioFile",
            "_OBJC_CLASS_$_AVAudioMixerNode", "_OBJC_CLASS_$_AVAudioSinkNode",
            "_OBJC_CLASS_$_AVAudioSourceNode", "_OBJC_CLASS_$_AVAudioUnitTimePitch",
            "_OBJC_CLASS_$_AVAssetImageGenerator", "_OBJC_CLASS_$_AVAssetExportSession",
            "_OBJC_CLASS_$_AVCaptureDeviceDiscoverySession", "_OBJC_CLASS_$_AVCaptureDeviceFormat",
            "_OBJC_CLASS_$_AVCaptureDeviceInput",
        ];
        for sym in required {
            assert!(syms.contains_key(sym), "missing audio symbol {sym}");
        }

        // AudioUnitRender + AudioUnitReset
        let desc = AudioComponentDescription::default();
        let comp = audio_component_find_next(std::ptr::null(), &desc);
        let mut unit: *mut c_void = std::ptr::null_mut();
        assert_eq!(audio_component_instance_new(comp, &mut unit), 0);
        unsafe { (*(unit as *const CoreAudioUnit)).ring_buffer.push_shared(&[0.25f32, -0.75]); }
        let mut out_samples = [1.0f32; 2];
        let mut abl = AudioBufferList {
            number_buffers: 1,
            buffers: [AudioBuffer {
                number_channels: 1,
                data_byte_size: 8,
                data: out_samples.as_mut_ptr() as *mut c_void,
            }],
        };
        let mut flags = 0u32;
        assert_eq!(audio_unit_render(unit, &mut flags, std::ptr::null(), 0, 2, &mut abl), 0);
        assert_eq!(out_samples, [0.25f32, -0.75]);
        assert_eq!(audio_unit_reset(unit, 0, 0), 0);
        assert_eq!(audio_unit_render(unit, &mut flags, std::ptr::null(), 0, 2, &mut abl), 0);
        assert_eq!(out_samples, [0.0f32, 0.0]);
        assert_eq!(audio_component_instance_dispose(unit), 0);
        drop(unsafe { Box::from_raw(comp as *mut AudioComponentHandle) });

        // AudioObjectHasProperty
        let addr_out = AudioObjectPropertyAddress { selector: u32::from_be_bytes(*b"dOut"), scope: 0, element: 0 };
        let addr_unknown = AudioObjectPropertyAddress { selector: u32::from_be_bytes(*b"nope"), scope: 0, element: 0 };
        assert_eq!(coreaudio_ext::audio_object_has_property(1, &addr_out), 1);
        assert_eq!(coreaudio_ext::audio_object_has_property(1, &addr_unknown), 0);

        // AudioConverterGetPropertyInfo + AudioConverterGetProperty
        let src_fmt = AudioStreamBasicDescription::default();
        let dst_fmt = AudioStreamBasicDescription::default();
        let mut conv: *mut c_void = std::ptr::null_mut();
        assert_eq!(coreaudio_ext::audio_converter_new(&src_fmt, &dst_fmt, &mut conv), 0);
        let mut psize = 0u32;
        let mut pwr = 0u8;
        assert_eq!(coreaudio_ext::audio_converter_get_property_info(conv, u32::from_be_bytes(*b"xops"), &mut psize, &mut pwr), 0);
        assert_eq!(psize, 4);
        let mut max_pkt = 0u32;
        assert_eq!(coreaudio_ext::audio_converter_get_property(conv, u32::from_be_bytes(*b"xops"), &mut psize, &mut max_pkt as *mut u32 as *mut c_void), 0);
        assert!(max_pkt >= 4);
        assert_eq!(coreaudio_ext::audio_converter_dispose(conv), 0);

        // AudioFileCreateWithURL -> WritePackets -> Close -> OpenURL -> ReadPacketData -> ExtAudioFileRead
        let wav_path = std::env::temp_dir().join("obuntu_audio_rw_ext_test.wav");
        let cpath = std::ffi::CString::new(wav_path.to_str().unwrap()).unwrap();
        let wav_fmt = AudioStreamBasicDescription {
            sample_rate: 48_000.0,
            format_id: K_AUDIO_FORMAT_LINEAR_PCM,
            format_flags: 0x0c,
            bytes_per_packet: 4,
            frames_per_packet: 1,
            bytes_per_frame: 4,
            channels_per_frame: 2,
            bits_per_channel: 16,
            reserved: 0,
        };
        let mut af_w: *mut c_void = std::ptr::null_mut();
        assert_eq!(
            coreaudio_ext::audio_file_create_with_url(
                cpath.as_ptr() as *const c_void,
                u32::from_be_bytes(*b"WAVE"),
                &wav_fmt,
                1,
                &mut af_w,
            ),
            0
        );
        let samples_i16: [i16; 4] = [16384, -16384, 8192, -8192]; // 2 stereo frames
        let mut pkts_written = 2u32;
        assert_eq!(
            coreaudio_ext::audio_file_write_packets(
                af_w,
                0,
                8,
                std::ptr::null(),
                0,
                &mut pkts_written,
                samples_i16.as_ptr() as *const c_void,
            ),
            0
        );
        assert_eq!(pkts_written, 2);
        let custom_tag = 0x1234_5678u32;
        assert_eq!(
            coreaudio_ext::audio_file_set_property(
                af_w,
                u32::from_be_bytes(*b"ctag"),
                4,
                &custom_tag as *const u32 as *const c_void,
            ),
            0
        );
        let mut tag_out = 0u32;
        let mut tag_sz = 4u32;
        assert_eq!(
            coreaudio_ext::audio_file_get_property(
                af_w,
                u32::from_be_bytes(*b"ctag"),
                &mut tag_sz,
                &mut tag_out as *mut u32 as *mut c_void,
            ),
            0
        );
        assert_eq!(tag_out, custom_tag);
        assert_eq!(coreaudio_ext::audio_file_close(af_w), 0);

        let mut af_r: *mut c_void = std::ptr::null_mut();
        assert_eq!(coreaudio_ext::audio_file_open_url(cpath.as_ptr() as *const c_void, 1, 0, &mut af_r), 0);
        let mut read_i16 = [0i16; 4];
        let mut rbytes = 8u32;
        let mut rpkts = 2u32;
        assert_eq!(
            coreaudio_ext::audio_file_read_packet_data(
                af_r,
                0,
                &mut rbytes,
                std::ptr::null_mut(),
                0,
                &mut rpkts,
                read_i16.as_mut_ptr() as *mut c_void,
            ),
            0
        );
        assert_eq!((rbytes, rpkts, read_i16), (8, 2, samples_i16));
        assert_eq!(coreaudio_ext::audio_file_close(af_r), 0);

        // ExtAudioFileOpenURL + SetProperty (f32 client format) + Read
        let mut eaf: *mut c_void = std::ptr::null_mut();
        assert_eq!(ext_audio_file::ext_audio_file_open_url(cpath.as_ptr() as *const c_void, &mut eaf), 0);
        let mut total_frames = 0i64;
        let mut tf_sz = 8u32;
        assert_eq!(
            ext_audio_file::ext_audio_file_get_property(
                eaf,
                ext_audio_file::K_EXT_AUDIO_FILE_PROP_FILE_LENGTH_FRAMES,
                &mut tf_sz,
                &mut total_frames as *mut i64 as *mut c_void,
            ),
            0
        );
        assert_eq!(total_frames, 2);
        let client_f32 = AudioStreamBasicDescription {
            sample_rate: 48_000.0,
            format_id: K_AUDIO_FORMAT_LINEAR_PCM,
            format_flags: 0x09, // float interleaved
            bytes_per_packet: 8,
            frames_per_packet: 1,
            bytes_per_frame: 8,
            channels_per_frame: 2,
            bits_per_channel: 32,
            reserved: 0,
        };
        assert_eq!(
            ext_audio_file::ext_audio_file_set_property(
                eaf,
                ext_audio_file::K_EXT_AUDIO_FILE_PROP_CLIENT_DATA_FORMAT,
                std::mem::size_of::<AudioStreamBasicDescription>() as u32,
                &client_f32 as *const _ as *const c_void,
            ),
            0
        );
        let mut ext_f32 = [0.0f32; 4];
        let mut ext_abl = AudioBufferList {
            number_buffers: 1,
            buffers: [AudioBuffer {
                number_channels: 2,
                data_byte_size: 16,
                data: ext_f32.as_mut_ptr() as *mut c_void,
            }],
        };
        let mut nframes = 2u32;
        assert_eq!(ext_audio_file::ext_audio_file_read(eaf, &mut nframes, &mut ext_abl), 0);
        assert_eq!(nframes, 2);
        assert!((ext_f32[0] - 0.5).abs() < 1e-4 && (ext_f32[1] + 0.5).abs() < 1e-4);
        assert_eq!(ext_audio_file::ext_audio_file_dispose(eaf), 0);
        let _ = std::fs::remove_file(&wav_path);

        // CoreMedia CMBlockBuffer & CMSampleBuffer
        let mut payload = [10u8, 20, 30, 40, 50, 60];
        let mut bb: *mut c_void = std::ptr::null_mut();
        assert_eq!(
            coremedia::cm_block_buffer_create_with_memory_block(
                std::ptr::null(),
                payload.as_mut_ptr() as *mut c_void,
                payload.len(),
                std::ptr::null(),
                std::ptr::null(),
                1,
                4,
                0,
                &mut bb,
            ),
            0
        );
        assert_eq!(coremedia::cm_block_buffer_get_data_length(bb), 4);
        assert_eq!(coremedia::cm_block_buffer_is_range_contiguous(bb, 0, 4), 1);
        assert_eq!(coremedia::cm_block_buffer_is_range_contiguous(bb, 2, 5), 0);
        let mut len_at = 0usize;
        let mut total_len = 0usize;
        let mut dptr: *mut std::ffi::c_char = std::ptr::null_mut();
        assert_eq!(coremedia::cm_block_buffer_get_data_pointer(bb, 1, &mut len_at, &mut total_len, &mut dptr), 0);
        assert_eq!((len_at, total_len), (3, 4));
        assert_eq!(unsafe { *(dptr as *const u8) }, 30);
        let mut copied = [0u8; 4];
        assert_eq!(coremedia::cm_block_buffer_copy_data_bytes(bb, 0, 4, copied.as_mut_ptr() as *mut c_void), 0);
        assert_eq!(copied, [20, 30, 40, 50]);

        let mut bb2: *mut c_void = std::ptr::null_mut();
        assert_eq!(
            coremedia::cm_block_buffer_create_contiguous(
                std::ptr::null(), bb, std::ptr::null(), std::ptr::null(), 1, 2, 0, &mut bb2,
            ),
            0
        );
        assert_eq!(coremedia::cm_block_buffer_get_data_length(bb2), 2);
        let sbuf = CMSampleBuffer::new(bb2, 2, 1);
        assert_eq!(coremedia::cm_sample_buffer_get_data_buffer(sbuf), bb2);
        assert_eq!(coremedia::cm_sample_buffer_get_total_sample_size(sbuf), 2);
        assert_eq!(coremedia::cm_sample_buffer_get_num_samples(sbuf), 1);

        // CoreMIDI lifecycle + EventList
        let mut client = 0u32;
        assert_eq!(coremidi::midi_client_create(nsstring_from_str("TestMIDI"), std::ptr::null(), std::ptr::null_mut(), &mut client), 0);
        assert!(client != 0);
        assert!(coremidi::midi_get_number_of_sources() >= 1);
        assert!(coremidi::midi_get_number_of_destinations() >= 1);
        let src = coremidi::midi_get_source(0);
        let dst = coremidi::midi_get_destination(0);
        assert!(src != 0 && dst != 0);
        let mut in_port = 0u32;
        let mut out_port = 0u32;
        assert_eq!(coremidi::midi_input_port_create_with_protocol(client, nsstring_from_str("In"), 1, &mut in_port, std::ptr::null()), 0);
        assert_eq!(coremidi::midi_output_port_create(client, nsstring_from_str("Out"), &mut out_port), 0);
        assert_eq!(coremidi::midi_port_connect_source(in_port, src, std::ptr::null_mut()), 0);

        let mut uid = 0i32;
        assert_eq!(coremidi::midi_object_get_integer_property(src, nsstring_from_str("uniqueID"), &mut uid), 0);
        assert_eq!(uid, src as i32);
        let mut name_ptr: *mut c_void = std::ptr::null_mut();
        assert_eq!(coremidi::midi_object_get_string_property(src, nsstring_from_str("name"), &mut name_ptr), 0);
        assert!(nsstring_to_string(name_ptr).unwrap().contains("MIDI"));

        let mut evt_list = MIDIEventList {
            protocol: 0,
            num_packets: 0,
            packet: [MIDIEventPacket { time_stamp: 0, word_count: 0, words: [0; 64] }],
        };
        let pkt = coremidi::midi_event_list_init(&mut evt_list, coremidi::K_MIDI_PROTOCOL_1_0);
        let words = [0x2090_3C64u32]; // UMP MIDI 1.0 Note On
        let next = coremidi::midi_event_list_add(
            &mut evt_list,
            std::mem::size_of::<MIDIEventList>(),
            pkt,
            12345,
            1,
            words.as_ptr(),
        );
        assert!(!next.is_null());
        assert_eq!(evt_list.num_packets, 1);
        assert_eq!(evt_list.packet[0].words[0], 0x2090_3C64);
        assert_eq!(coremidi::midi_send_event_list(out_port, dst, &evt_list), 0);
        assert_eq!(coremidi::midi_client_dispose(client), 0);

        // AVFoundation new string constants & ObjC classes
        let cam_ptr = unsafe { *(syms["_AVCaptureDeviceTypeBuiltInWideAngleCamera"] as *const *const c_void) };
        assert_eq!(nsstring_to_string(cam_ptr).as_deref(), Some("AVCaptureDeviceTypeBuiltInWideAngleCamera"));

        let ap = objc_alloc_init(syms["_OBJC_CLASS_$_AVAudioPlayer"] as *const ObjcClass);
        assert_eq!(objc_msgSend(ap, intern_sel("play"), 0, 0, 0, 0) as usize, 1);
        assert_eq!(objc_msgSend(ap, intern_sel("isPlaying"), 0, 0, 0, 0) as usize, 1);
        objc_msgSend(ap, intern_sel("stop"), 0, 0, 0, 0);
        assert_eq!(objc_msgSend(ap, intern_sel("isPlaying"), 0, 0, 0, 0) as usize, 0);

        let rec = objc_alloc_init(syms["_OBJC_CLASS_$_AVAudioRecorder"] as *const ObjcClass);
        assert_eq!(objc_msgSend(rec, intern_sel("record"), 0, 0, 0, 0) as usize, 1);
        assert_eq!(objc_msgSend(rec, intern_sel("isRecording"), 0, 0, 0, 0) as usize, 1);

        let disc = objc_msgSend(
            syms["_OBJC_CLASS_$_AVCaptureDeviceDiscoverySession"] as *mut c_void,
            intern_sel("discoverySessionWithDeviceTypes:mediaType:position:"),
            0, 0, 0, 0,
        );
        assert!(!disc.is_null());
        let devs = objc_msgSend(disc, intern_sel("devices"), 0, 0, 0, 0);
        assert!(!devs.is_null());

        let auth = objc_msgSend(
            syms["_OBJC_CLASS_$_AVCaptureDevice"] as *mut c_void,
            intern_sel("authorizationStatusForMediaType:"),
            nsstring_from_str("vide") as usize,
            0, 0, 0,
        ) as usize;
        assert_eq!(auth, 3);
    }
}
