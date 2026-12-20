//! CoreAudio, AudioComponent, AudioUnit, and AudioQueue C ABI backed by PipeWire + lock-free ring buffer.

use crate::coreaudio_ext::AudioBufferList;
use crate::pipewire::PipeWireRuntime;
use crate::ringbuf::AudioRingBuffer;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

pub const K_AUDIO_UNIT_PROPERTY_STREAM_FORMAT: u32 = 8;
pub const K_AUDIO_UNIT_PROPERTY_SET_RENDER_CALLBACK: u32 = 23;
pub const K_AUDIO_FORMAT_LINEAR_PCM: u32 = u32::from_be_bytes(*b"lpcm");

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct AudioComponentDescription {
    pub component_type: u32,
    pub component_sub_type: u32,
    pub component_manufacturer: u32,
    pub component_flags: u32,
    pub component_flags_mask: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AudioStreamBasicDescription {
    pub sample_rate: f64,
    pub format_id: u32,
    pub format_flags: u32,
    pub bytes_per_packet: u32,
    pub frames_per_packet: u32,
    pub bytes_per_frame: u32,
    pub channels_per_frame: u32,
    pub bits_per_channel: u32,
    pub reserved: u32,
}

impl Default for AudioStreamBasicDescription {
    fn default() -> Self {
        Self {
            sample_rate: 48_000.0,
            format_id: K_AUDIO_FORMAT_LINEAR_PCM,
            format_flags: 0x29, // float | packed | non-interleaved
            bytes_per_packet: 4,
            frames_per_packet: 1,
            bytes_per_frame: 4,
            channels_per_frame: 2,
            bits_per_channel: 32,
            reserved: 0,
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AudioComponentHandle {
    pub desc: AudioComponentDescription,
}

#[repr(C)]
pub struct CoreAudioUnit {
    pub sample_rate: f64,
    pub channels: u32,
    pub running: AtomicBool,
    pub initialized: AtomicBool,
    pub pipewire_backed: bool,
    pub format: Mutex<AudioStreamBasicDescription>,
    pub properties: Mutex<HashMap<u32, Vec<u8>>>,
    pub parameters: Mutex<HashMap<(u32, u32, u32), f32>>,
    pub ring_buffer: Arc<AudioRingBuffer>,
}

impl CoreAudioUnit {
    pub fn new(sample_rate: f64, channels: u32) -> Self {
        let pw = PipeWireRuntime::global();
        let mut fmt = AudioStreamBasicDescription::default();
        fmt.sample_rate = sample_rate;
        fmt.channels_per_frame = channels.max(1);
        Self {
            sample_rate,
            channels: channels.max(1),
            running: AtomicBool::new(false),
            initialized: AtomicBool::new(false),
            pipewire_backed: pw.is_available(),
            format: Mutex::new(fmt),
            properties: Mutex::new(HashMap::new()),
            parameters: Mutex::new(HashMap::new()),
            ring_buffer: Arc::new(AudioRingBuffer::new(16384)),
        }
    }
}

#[repr(C)]
pub struct AudioQueueBuffer {
    pub audio_data_bytes_capacity: u32,
    pub audio_data: *mut c_void,
    pub audio_data_byte_size: u32,
    pub user_data: *mut c_void,
    pub packet_description_capacity: u32,
    pub packet_descriptions: *mut c_void,
    pub packet_description_count: u32,
    backing: Vec<u8>,
}

pub struct AudioQueue {
    pub format: AudioStreamBasicDescription,
    pub running: AtomicBool,
    pub paused: AtomicBool,
    pub volume: Mutex<f32>,
    pub frames_enqueued: AtomicU64,
    pub pipewire_backed: bool,
    pub ring_buffer: Arc<AudioRingBuffer>,
}

// --- AudioComponent & AudioUnit C ABI ---

pub extern "C" fn audio_component_find_next(
    in_component: *const c_void,
    in_desc: *const AudioComponentDescription,
) -> *mut c_void {
    if !in_component.is_null() {
        return std::ptr::null_mut(); // end of enumeration after first match
    }
    let desc = if in_desc.is_null() {
        AudioComponentDescription::default()
    } else {
        unsafe { *in_desc }
    };
    Box::into_raw(Box::new(AudioComponentHandle { desc })) as *mut c_void
}

pub extern "C" fn audio_component_instance_new(
    _in_component: *const c_void,
    out_instance: *mut *mut c_void,
) -> i32 {
    if out_instance.is_null() { return -50; }
    let unit = Box::into_raw(Box::new(CoreAudioUnit::new(48_000.0, 2)));
    unsafe { *out_instance = unit as *mut c_void; }
    0
}

pub extern "C" fn audio_component_instance_dispose(in_instance: *mut c_void) -> i32 {
    if !in_instance.is_null() {
        drop(unsafe { Box::from_raw(in_instance as *mut CoreAudioUnit) });
    }
    0
}

pub extern "C" fn audio_unit_initialize(unit: *mut c_void) -> i32 {
    if unit.is_null() { return -50; }
    unsafe { (*(unit as *const CoreAudioUnit)).initialized.store(true, Ordering::Release); }
    0
}

pub extern "C" fn audio_unit_uninitialize(unit: *mut c_void) -> i32 {
    if unit.is_null() { return -50; }
    let u = unsafe { &*(unit as *const CoreAudioUnit) };
    u.running.store(false, Ordering::Release);
    u.initialized.store(false, Ordering::Release);
    0
}

pub extern "C" fn audio_unit_set_property(
    unit: *mut c_void,
    prop_id: u32,
    _scope: u32,
    _element: u32,
    data: *const c_void,
    data_size: u32,
) -> i32 {
    if unit.is_null() || data.is_null() || data_size == 0 { return -50; }
    let u = unsafe { &*(unit as *const CoreAudioUnit) };
    let slice = unsafe { std::slice::from_raw_parts(data as *const u8, data_size as usize) };
    if prop_id == K_AUDIO_UNIT_PROPERTY_STREAM_FORMAT
        && data_size as usize >= std::mem::size_of::<AudioStreamBasicDescription>()
    {
        let asbd = unsafe { *(data as *const AudioStreamBasicDescription) };
        if let Ok(mut f) = u.format.lock() { *f = asbd; }
    }
    if let Ok(mut props) = u.properties.lock() {
        props.insert(prop_id, slice.to_vec());
    }
    0
}

pub extern "C" fn audio_unit_get_property(
    unit: *mut c_void,
    prop_id: u32,
    _scope: u32,
    _element: u32,
    out_data: *mut c_void,
    io_data_size: *mut u32,
) -> i32 {
    if unit.is_null() || out_data.is_null() || io_data_size.is_null() { return -50; }
    let u = unsafe { &*(unit as *const CoreAudioUnit) };
    let cap = unsafe { *io_data_size } as usize;
    if prop_id == K_AUDIO_UNIT_PROPERTY_STREAM_FORMAT && cap >= std::mem::size_of::<AudioStreamBasicDescription>() {
        if let Ok(f) = u.format.lock() {
            unsafe {
                *(out_data as *mut AudioStreamBasicDescription) = *f;
                *io_data_size = std::mem::size_of::<AudioStreamBasicDescription>() as u32;
            }
            return 0;
        }
    }
    if let Ok(props) = u.properties.lock() {
        if let Some(bytes) = props.get(&prop_id) {
            let n = bytes.len().min(cap);
            unsafe {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), out_data as *mut u8, n);
                *io_data_size = n as u32;
            }
            return 0;
        }
    }
    -10879 // kAudioUnitErr_InvalidProperty
}

pub extern "C" fn audio_output_unit_start(unit: *mut c_void) -> i32 {
    if !unit.is_null() {
        unsafe { (*(unit as *const CoreAudioUnit)).running.store(true, Ordering::Release); }
    }
    0
}

pub extern "C" fn audio_output_unit_stop(unit: *mut c_void) -> i32 {
    if !unit.is_null() {
        unsafe { (*(unit as *const CoreAudioUnit)).running.store(false, Ordering::Release); }
    }
    0
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AURenderCallbackStruct {
    pub input_proc: *const c_void,
    pub input_proc_ref_con: *mut c_void,
}

type AuRenderCallbackFn = extern "C" fn(
    in_ref_con: *mut c_void,
    io_action_flags: *mut u32,
    in_time_stamp: *const c_void,
    in_bus_number: u32,
    in_number_frames: u32,
    io_data: *mut AudioBufferList,
) -> i32;

pub extern "C" fn audio_unit_render(
    unit: *mut c_void,
    io_action_flags: *mut u32,
    in_time_stamp: *const c_void,
    in_output_bus_number: u32,
    in_number_frames: u32,
    io_data: *mut AudioBufferList,
) -> i32 {
    if unit.is_null() || io_data.is_null() {
        return -50;
    }
    let u = unsafe { &*(unit as *const CoreAudioUnit) };
    let cb_opt = u.properties.lock().ok().and_then(|props| {
        props.get(&K_AUDIO_UNIT_PROPERTY_SET_RENDER_CALLBACK).and_then(|bytes| {
            if bytes.len() >= std::mem::size_of::<AURenderCallbackStruct>() {
                let mut cb = AURenderCallbackStruct {
                    input_proc: std::ptr::null(),
                    input_proc_ref_con: std::ptr::null_mut(),
                };
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        bytes.as_ptr(),
                        &mut cb as *mut AURenderCallbackStruct as *mut u8,
                        std::mem::size_of::<AURenderCallbackStruct>(),
                    );
                }
                if !cb.input_proc.is_null() {
                    return Some(cb);
                }
            }
            None
        })
    });
    if let Some(cb) = cb_opt {
        let mut fallback_flags = 0u32;
        let flags_ptr = if io_action_flags.is_null() { &mut fallback_flags } else { io_action_flags };
        let func: AuRenderCallbackFn = unsafe { std::mem::transmute(cb.input_proc) };
        return func(
            cb.input_proc_ref_con,
            flags_ptr,
            in_time_stamp,
            in_output_bus_number,
            in_number_frames,
            io_data,
        );
    }
    let num_bufs = unsafe { (*io_data).number_buffers } as usize;
    let bufs_ptr = unsafe { (*io_data).buffers.as_mut_ptr() };
    for i in 0..num_bufs {
        let buf = unsafe { &mut *bufs_ptr.add(i) };
        if !buf.data.is_null() && buf.data_byte_size > 0 {
            let nbytes = buf.data_byte_size as usize;
            let sample_count = nbytes / 4;
            if sample_count > 0 && u.ring_buffer.available_read() > 0 {
                let mut tmp = vec![0.0f32; sample_count];
                let popped = u.ring_buffer.pop(&mut tmp);
                if popped > 0 {
                    unsafe {
                        std::ptr::copy_nonoverlapping(
                            tmp.as_ptr() as *const u8,
                            buf.data as *mut u8,
                            popped * 4,
                        );
                        if popped * 4 < nbytes {
                            std::ptr::write_bytes(
                                (buf.data as *mut u8).add(popped * 4),
                                0,
                                nbytes - popped * 4,
                            );
                        }
                    }
                    continue;
                }
            }
            unsafe {
                std::ptr::write_bytes(buf.data as *mut u8, 0, nbytes);
            }
        }
    }
    0
}

pub extern "C" fn audio_unit_reset(
    unit: *mut c_void,
    _scope: u32,
    _element: u32,
) -> i32 {
    if unit.is_null() {
        return -50;
    }
    let u = unsafe { &*(unit as *const CoreAudioUnit) };
    u.ring_buffer.clear();
    0
}

// --- AudioQueue C ABI ---

pub extern "C" fn audio_queue_new_output(
    in_format: *const AudioStreamBasicDescription,
    _cb: *const c_void,
    _user_data: *mut c_void,
    _run_loop: *mut c_void,
    _run_loop_mode: *const c_void,
    _flags: u32,
    out_aq: *mut *mut c_void,
) -> i32 {
    if out_aq.is_null() { return -50; }
    let fmt = if in_format.is_null() { AudioStreamBasicDescription::default() } else { unsafe { *in_format } };
    let pw = PipeWireRuntime::global();
    let aq = Box::into_raw(Box::new(AudioQueue {
        format: fmt,
        running: AtomicBool::new(false),
        paused: AtomicBool::new(false),
        volume: Mutex::new(1.0),
        frames_enqueued: AtomicU64::new(0),
        pipewire_backed: pw.is_available(),
        ring_buffer: Arc::new(AudioRingBuffer::new(32768)),
    }));
    unsafe { *out_aq = aq as *mut c_void; }
    0
}

pub extern "C" fn audio_queue_allocate_buffer(
    _in_aq: *mut c_void,
    byte_size: u32,
    out_buf: *mut *mut AudioQueueBuffer,
) -> i32 {
    if out_buf.is_null() { return -50; }
    let cap = byte_size.max(64) as usize;
    let mut backing = vec![0u8; cap];
    let data_ptr = backing.as_mut_ptr() as *mut c_void;
    let buf = Box::into_raw(Box::new(AudioQueueBuffer {
        audio_data_bytes_capacity: cap as u32,
        audio_data: data_ptr,
        audio_data_byte_size: 0,
        user_data: std::ptr::null_mut(),
        packet_description_capacity: 0,
        packet_descriptions: std::ptr::null_mut(),
        packet_description_count: 0,
        backing,
    }));
    unsafe { *out_buf = buf; }
    0
}

pub extern "C" fn audio_queue_free_buffer(_in_aq: *mut c_void, in_buf: *mut AudioQueueBuffer) -> i32 {
    if !in_buf.is_null() { drop(unsafe { Box::from_raw(in_buf) }); }
    0
}

pub extern "C" fn audio_queue_enqueue_buffer(
    in_aq: *mut c_void,
    in_buf: *mut AudioQueueBuffer,
    _num_packet_descs: u32,
    _packet_descs: *const c_void,
) -> i32 {
    if in_aq.is_null() || in_buf.is_null() { return -50; }
    let aq = unsafe { &*(in_aq as *const AudioQueue) };
    let buf = unsafe { &*in_buf };
    let nbytes = (buf.audio_data_byte_size as usize).min(buf.backing.len());
    let sample_count = nbytes / 4;
    if sample_count > 0 {
        let mut floats = Vec::with_capacity(sample_count);
        for chunk in buf.backing[..sample_count * 4].chunks_exact(4) {
            floats.push(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
        }
        let pushed = aq.ring_buffer.push_shared(&floats);
        aq.frames_enqueued.fetch_add(pushed as u64, Ordering::Relaxed);
    }
    0
}

pub extern "C" fn audio_queue_start(in_aq: *mut c_void, _start_time: *const c_void) -> i32 {
    if in_aq.is_null() { return -50; }
    let aq = unsafe { &*(in_aq as *const AudioQueue) };
    aq.paused.store(false, Ordering::Release);
    aq.running.store(true, Ordering::Release);
    0
}

pub extern "C" fn audio_queue_pause(in_aq: *mut c_void) -> i32 {
    if in_aq.is_null() { return -50; }
    unsafe { (*(in_aq as *const AudioQueue)).paused.store(true, Ordering::Release); }
    0
}

pub extern "C" fn audio_queue_stop(in_aq: *mut c_void, immediate: u8) -> i32 {
    if in_aq.is_null() { return -50; }
    let aq = unsafe { &*(in_aq as *const AudioQueue) };
    aq.running.store(false, Ordering::Release);
    if immediate != 0 { aq.ring_buffer.clear(); }
    0
}

pub extern "C" fn audio_queue_dispose(in_aq: *mut c_void, _immediate: u8) -> i32 {
    if !in_aq.is_null() { drop(unsafe { Box::from_raw(in_aq as *mut AudioQueue) }); }
    0
}

pub extern "C" fn audio_queue_set_parameter(in_aq: *mut c_void, _param_id: u32, value: f32) -> i32 {
    if in_aq.is_null() { return -50; }
    if let Ok(mut v) = unsafe { (*(in_aq as *const AudioQueue)).volume.lock() } { *v = value; }
    0
}
