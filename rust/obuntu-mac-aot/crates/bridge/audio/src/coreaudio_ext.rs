//! CoreMedia (`CMTime`), AudioConverter, CoreAudio HAL (`AudioObject*`), `AudioUnitSetParameter`,
//! `AudioFile*`, `AudioFormatGetProperty`, and `CAClock*` C ABI implementations.

use crate::coreaudio::{AudioStreamBasicDescription, CoreAudioUnit, K_AUDIO_FORMAT_LINEAR_PCM};
use obuntu_abi_foundation::init_foundation_classes;
use obuntu_abi_foundation::strings::{nsstring_from_str, nsstring_to_string};
use obuntu_abi_objc::runtime::{is_objc_object, objc_msgSend};
use obuntu_abi_objc::selector::intern_sel;
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

// --- CoreMedia CMTime ---

pub const K_CM_TIME_FLAGS_VALID: u32 = 1 << 0;
pub const K_CM_TIME_FLAGS_HAS_BEEN_ROUNDED: u32 = 1 << 1;
pub const K_CM_TIME_FLAGS_POSITIVE_INFINITY: u32 = 1 << 2;
pub const K_CM_TIME_FLAGS_NEGATIVE_INFINITY: u32 = 1 << 3;
pub const K_CM_TIME_FLAGS_INDEFINITE: u32 = 1 << 4;

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CMTime {
    pub value: i64,
    pub timescale: i32,
    pub flags: u32,
    pub epoch: i64,
}

pub static K_CM_TIME_ZERO: CMTime = CMTime {
    value: 0,
    timescale: 1,
    flags: K_CM_TIME_FLAGS_VALID,
    epoch: 0,
};

pub static K_CM_TIME_INVALID: CMTime = CMTime {
    value: 0,
    timescale: 0,
    flags: 0,
    epoch: 0,
};

fn is_numeric(t: CMTime) -> bool {
    (t.flags & K_CM_TIME_FLAGS_VALID) != 0
        && (t.flags
            & (K_CM_TIME_FLAGS_INDEFINITE
                | K_CM_TIME_FLAGS_POSITIVE_INFINITY
                | K_CM_TIME_FLAGS_NEGATIVE_INFINITY))
            == 0
        && t.timescale != 0
}

fn gcd_i128(mut a: i128, mut b: i128) -> i128 {
    a = a.abs();
    b = b.abs();
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    a.max(1)
}

pub extern "C" fn cm_time_make(value: i64, timescale: i32) -> CMTime {
    if timescale == 0 {
        return K_CM_TIME_INVALID;
    }
    if timescale < 0 {
        CMTime {
            value: value.saturating_neg(),
            timescale: timescale.saturating_neg(),
            flags: K_CM_TIME_FLAGS_VALID,
            epoch: 0,
        }
    } else {
        CMTime {
            value,
            timescale,
            flags: K_CM_TIME_FLAGS_VALID,
            epoch: 0,
        }
    }
}

pub extern "C" fn cm_time_get_seconds(time: CMTime) -> f64 {
    if (time.flags & K_CM_TIME_FLAGS_VALID) == 0 || (time.flags & K_CM_TIME_FLAGS_INDEFINITE) != 0 {
        return f64::NAN;
    }
    if (time.flags & K_CM_TIME_FLAGS_POSITIVE_INFINITY) != 0 {
        return f64::INFINITY;
    }
    if (time.flags & K_CM_TIME_FLAGS_NEGATIVE_INFINITY) != 0 {
        return f64::NEG_INFINITY;
    }
    if time.timescale == 0 {
        return f64::NAN;
    }
    (time.value as f64) / (time.timescale as f64)
}

pub extern "C" fn cm_time_add(lhs: CMTime, rhs: CMTime) -> CMTime {
    if !is_numeric(lhs) || !is_numeric(rhs) {
        return K_CM_TIME_INVALID;
    }
    let s1 = lhs.timescale as i128;
    let s2 = rhs.timescale as i128;
    let g = gcd_i128(s1, s2);
    let common = (s1 / g) * s2;
    let num = (lhs.value as i128) * (s2 / g) + (rhs.value as i128) * (s1 / g);
    let rg = gcd_i128(num, common);
    let r_num = num / rg;
    let r_den = common / rg;
    if r_den <= i32::MAX as i128 && r_num >= i64::MIN as i128 && r_num <= i64::MAX as i128 {
        CMTime {
            value: r_num as i64,
            timescale: r_den as i32,
            flags: K_CM_TIME_FLAGS_VALID,
            epoch: lhs.epoch.max(rhs.epoch),
        }
    } else {
        let secs = cm_time_get_seconds(lhs) + cm_time_get_seconds(rhs);
        let scale = lhs.timescale.max(rhs.timescale).max(1);
        CMTime {
            value: (secs * scale as f64).round() as i64,
            timescale: scale,
            flags: K_CM_TIME_FLAGS_VALID | K_CM_TIME_FLAGS_HAS_BEEN_ROUNDED,
            epoch: lhs.epoch.max(rhs.epoch),
        }
    }
}

pub extern "C" fn cm_time_subtract(lhs: CMTime, rhs: CMTime) -> CMTime {
    let neg_rhs = CMTime {
        value: rhs.value.saturating_neg(),
        ..rhs
    };
    cm_time_add(lhs, neg_rhs)
}

pub extern "C" fn cm_time_compare(t1: CMTime, t2: CMTime) -> i32 {
    if !is_numeric(t1) || !is_numeric(t2) {
        let a = cm_time_get_seconds(t1);
        let b = cm_time_get_seconds(t2);
        return if a < b { -1 } else if a > b { 1 } else { 0 };
    }
    if t1.epoch != t2.epoch {
        return if t1.epoch < t2.epoch { -1 } else { 1 };
    }
    let lhs = (t1.value as i128) * (t2.timescale as i128);
    let rhs = (t2.value as i128) * (t1.timescale as i128);
    if lhs < rhs { -1 } else if lhs > rhs { 1 } else { 0 }
}

// --- AudioConverter ---

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AudioBuffer {
    pub number_channels: u32,
    pub data_byte_size: u32,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct AudioBufferList {
    pub number_buffers: u32,
    pub buffers: [AudioBuffer; 1],
}

pub struct AudioConverterHandle {
    pub src_format: AudioStreamBasicDescription,
    pub dst_format: AudioStreamBasicDescription,
    pub properties: Mutex<HashMap<u32, Vec<u8>>>,
}

type AudioConverterComplexInputDataProc = extern "C" fn(
    in_converter: *mut c_void,
    io_number_data_packets: *mut u32,
    io_data: *mut AudioBufferList,
    out_data_packet_description: *mut *mut c_void,
    in_user_data: *mut c_void,
) -> i32;

pub extern "C" fn audio_converter_new(
    in_source_format: *const AudioStreamBasicDescription,
    in_destination_format: *const AudioStreamBasicDescription,
    out_converter: *mut *mut c_void,
) -> i32 {
    if in_source_format.is_null() || in_destination_format.is_null() || out_converter.is_null() {
        return -50;
    }
    let handle = Box::new(AudioConverterHandle {
        src_format: unsafe { *in_source_format },
        dst_format: unsafe { *in_destination_format },
        properties: Mutex::new(HashMap::new()),
    });
    unsafe { *out_converter = Box::into_raw(handle) as *mut c_void; }
    0
}

pub extern "C" fn audio_converter_dispose(in_converter: *mut c_void) -> i32 {
    if !in_converter.is_null() {
        drop(unsafe { Box::from_raw(in_converter as *mut AudioConverterHandle) });
    }
    0
}

pub extern "C" fn audio_converter_reset(in_converter: *mut c_void) -> i32 {
    if in_converter.is_null() { -50 } else { 0 }
}

pub extern "C" fn audio_converter_set_property(
    in_converter: *mut c_void,
    in_property_id: u32,
    in_property_data_size: u32,
    in_property_data: *const c_void,
) -> i32 {
    if in_converter.is_null() || in_property_data.is_null() {
        return -50;
    }
    let conv = unsafe { &*(in_converter as *const AudioConverterHandle) };
    let data = unsafe { std::slice::from_raw_parts(in_property_data as *const u8, in_property_data_size as usize) };
    conv.properties.lock().unwrap().insert(in_property_id, data.to_vec());
    0
}

const AC_PROP_CURRENT_INPUT_STREAM_DESC: u32 = fourcc(b"acis");
const AC_PROP_CURRENT_OUTPUT_STREAM_DESC: u32 = fourcc(b"acos");
const AC_PROP_MAX_OUTPUT_PACKET_SIZE: u32 = fourcc(b"xops");
const AC_PROP_PRIME_INFO: u32 = fourcc(b"prim");

pub extern "C" fn audio_converter_get_property_info(
    in_converter: *mut c_void,
    in_property_id: u32,
    out_size: *mut u32,
    out_writable: *mut u8,
) -> i32 {
    if in_converter.is_null() {
        return -50;
    }
    let conv = unsafe { &*(in_converter as *const AudioConverterHandle) };
    let (sz, writable) = match in_property_id {
        AC_PROP_CURRENT_INPUT_STREAM_DESC | AC_PROP_CURRENT_OUTPUT_STREAM_DESC => {
            (std::mem::size_of::<AudioStreamBasicDescription>() as u32, 0u8)
        }
        AC_PROP_MAX_OUTPUT_PACKET_SIZE => (4u32, 0u8),
        AC_PROP_PRIME_INFO => (8u32, 0u8),
        _ => {
            let props = conv.properties.lock().unwrap();
            if let Some(v) = props.get(&in_property_id) {
                (v.len() as u32, 1u8)
            } else {
                return 0x7074793f; // 'pty?'
            }
        }
    };
    if !out_size.is_null() {
        unsafe { *out_size = sz; }
    }
    if !out_writable.is_null() {
        unsafe { *out_writable = writable; }
    }
    0
}

pub extern "C" fn audio_converter_get_property(
    in_converter: *mut c_void,
    in_property_id: u32,
    io_property_data_size: *mut u32,
    out_property_data: *mut c_void,
) -> i32 {
    if in_converter.is_null() || io_property_data_size.is_null() || out_property_data.is_null() {
        return -50;
    }
    let conv = unsafe { &*(in_converter as *const AudioConverterHandle) };
    let cap = unsafe { *io_property_data_size } as usize;
    match in_property_id {
        AC_PROP_CURRENT_INPUT_STREAM_DESC
            if cap >= std::mem::size_of::<AudioStreamBasicDescription>() =>
        {
            unsafe {
                *(out_property_data as *mut AudioStreamBasicDescription) = conv.src_format;
                *io_property_data_size = std::mem::size_of::<AudioStreamBasicDescription>() as u32;
            }
            0
        }
        AC_PROP_CURRENT_OUTPUT_STREAM_DESC
            if cap >= std::mem::size_of::<AudioStreamBasicDescription>() =>
        {
            unsafe {
                *(out_property_data as *mut AudioStreamBasicDescription) = conv.dst_format;
                *io_property_data_size = std::mem::size_of::<AudioStreamBasicDescription>() as u32;
            }
            0
        }
        AC_PROP_MAX_OUTPUT_PACKET_SIZE if cap >= 4 => {
            let sz = conv.dst_format.bytes_per_packet.max(conv.dst_format.bytes_per_frame).max(4);
            unsafe {
                *(out_property_data as *mut u32) = sz;
                *io_property_data_size = 4;
            }
            0
        }
        AC_PROP_PRIME_INFO if cap >= 8 => {
            unsafe {
                *(out_property_data as *mut [u32; 2]) = [0, 0];
                *io_property_data_size = 8;
            }
            0
        }
        _ => {
            let props = conv.properties.lock().unwrap();
            if let Some(bytes) = props.get(&in_property_id) {
                let n = bytes.len().min(cap);
                unsafe {
                    std::ptr::copy_nonoverlapping(bytes.as_ptr(), out_property_data as *mut u8, n);
                    *io_property_data_size = n as u32;
                }
                0
            } else {
                0x7074793f // 'pty?'
            }
        }
    }
}

pub extern "C" fn audio_converter_fill_complex_buffer(
    in_converter: *mut c_void,
    in_input_data_proc: *const c_void,
    in_input_data_proc_user_data: *mut c_void,
    io_output_data_packet_size: *mut u32,
    out_output_data: *mut AudioBufferList,
    _out_packet_description: *mut c_void,
) -> i32 {
    if in_converter.is_null() || io_output_data_packet_size.is_null() || out_output_data.is_null() {
        return -50;
    }
    if in_input_data_proc.is_null() {
        unsafe { *io_output_data_packet_size = 0; }
        return 0;
    }
    let conv = unsafe { &*(in_converter as *const AudioConverterHandle) };
    let mut packets = unsafe { *io_output_data_packet_size };
    let mut in_abl = AudioBufferList {
        number_buffers: 1,
        buffers: [AudioBuffer {
            number_channels: conv.src_format.channels_per_frame.max(1),
            data_byte_size: 0,
            data: std::ptr::null_mut(),
        }],
    };
    let mut pkt_desc: *mut c_void = std::ptr::null_mut();
    let proc_fn: AudioConverterComplexInputDataProc = unsafe { std::mem::transmute(in_input_data_proc) };
    let status = proc_fn(in_converter, &mut packets, &mut in_abl, &mut pkt_desc, in_input_data_proc_user_data);
    if status != 0 {
        unsafe { *io_output_data_packet_size = 0; }
        return status;
    }
    let in_buf = in_abl.buffers[0];
    let out_buf = unsafe { &mut (*out_output_data).buffers[0] };
    if in_buf.data.is_null() || out_buf.data.is_null() || in_buf.data_byte_size == 0 {
        unsafe { *io_output_data_packet_size = 0; }
        out_buf.data_byte_size = 0;
        return 0;
    }
    let src_bytes = unsafe { std::slice::from_raw_parts(in_buf.data as *const u8, in_buf.data_byte_size as usize) };
    let dst_cap = out_buf.data_byte_size as usize;
    let dst_bytes = unsafe { std::slice::from_raw_parts_mut(out_buf.data as *mut u8, dst_cap) };

    if conv.src_format.bits_per_channel == 16 && conv.dst_format.bits_per_channel == 32 {
        // Convert signed 16-bit PCM to 32-bit IEEE float PCM
        let max_samples = (src_bytes.len() / 2).min(dst_bytes.len() / 4);
        for i in 0..max_samples {
            let s = i16::from_le_bytes([src_bytes[i * 2], src_bytes[i * 2 + 1]]);
            let f = (s as f32) / 32768.0;
            dst_bytes[i * 4..i * 4 + 4].copy_from_slice(&f.to_le_bytes());
        }
        out_buf.data_byte_size = (max_samples * 4) as u32;
        let ch = conv.dst_format.channels_per_frame.max(1) as usize;
        unsafe { *io_output_data_packet_size = (max_samples / ch) as u32; }
    } else if conv.src_format.bits_per_channel == 32 && conv.dst_format.bits_per_channel == 16 {
        // Convert 32-bit float PCM to signed 16-bit PCM
        let max_samples = (src_bytes.len() / 4).min(dst_bytes.len() / 2);
        for i in 0..max_samples {
            let f = f32::from_le_bytes([src_bytes[i * 4], src_bytes[i * 4 + 1], src_bytes[i * 4 + 2], src_bytes[i * 4 + 3]]);
            let s = (f.clamp(-1.0, 1.0) * 32767.0).round() as i16;
            dst_bytes[i * 2..i * 2 + 2].copy_from_slice(&s.to_le_bytes());
        }
        out_buf.data_byte_size = (max_samples * 2) as u32;
        let ch = conv.dst_format.channels_per_frame.max(1) as usize;
        unsafe { *io_output_data_packet_size = (max_samples / ch) as u32; }
    } else {
        let n = src_bytes.len().min(dst_cap);
        dst_bytes[..n].copy_from_slice(&src_bytes[..n]);
        out_buf.data_byte_size = n as u32;
        unsafe { *io_output_data_packet_size = packets; }
    }
    0
}

// --- CoreAudio HAL AudioObject* ---

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AudioObjectPropertyAddress {
    pub selector: u32,
    pub scope: u32,
    pub element: u32,
}

#[derive(Default)]
struct HalState {
    sample_rate: f64,
    buffer_frame_size: u32,
    custom_props: HashMap<(u32, u32), Vec<u8>>,
    listeners: Vec<(u32, u32, usize, usize)>,
}

static HAL: OnceLock<Mutex<HalState>> = OnceLock::new();
fn hal() -> &'static Mutex<HalState> {
    HAL.get_or_init(|| Mutex::new(HalState {
        sample_rate: 48_000.0,
        buffer_frame_size: 512,
        custom_props: HashMap::new(),
        listeners: Vec::new(),
    }))
}

const fn fourcc(b: &[u8; 4]) -> u32 { u32::from_be_bytes(*b) }

const SEL_DEFAULT_OUTPUT: u32 = fourcc(b"dOut");
const SEL_DEFAULT_SYS_OUTPUT: u32 = fourcc(b"sOut");
const SEL_DEFAULT_INPUT: u32 = fourcc(b"dIn ");
const SEL_DEVICES: u32 = fourcc(b"dev#");
const SEL_NOMINAL_RATE: u32 = fourcc(b"nsrt");
const SEL_BUFFER_FRAMES: u32 = fourcc(b"fsiz");
const SEL_LATENCY: u32 = fourcc(b"ltnc");
const SEL_SAFETY_OFFSET: u32 = fourcc(b"saft");
const SEL_STREAM_CONFIG: u32 = fourcc(b"slay");
const SEL_DEVICE_NAME: u32 = fourcc(b"lnam");

pub extern "C" fn audio_object_has_property(
    in_object_id: u32,
    in_address: *const AudioObjectPropertyAddress,
) -> u8 {
    if in_address.is_null() {
        return 0;
    }
    let addr = unsafe { *in_address };
    let known = matches!(
        addr.selector,
        SEL_DEFAULT_OUTPUT
            | SEL_DEFAULT_SYS_OUTPUT
            | SEL_DEFAULT_INPUT
            | SEL_DEVICES
            | SEL_NOMINAL_RATE
            | SEL_BUFFER_FRAMES
            | SEL_LATENCY
            | SEL_SAFETY_OFFSET
            | SEL_STREAM_CONFIG
            | SEL_DEVICE_NAME
    );
    if known {
        return 1;
    }
    let has_custom = hal()
        .lock()
        .unwrap()
        .custom_props
        .contains_key(&(in_object_id, addr.selector));
    u8::from(has_custom)
}

pub extern "C" fn audio_object_get_property_data_size(
    in_object_id: u32,
    in_address: *const AudioObjectPropertyAddress,
    _in_qualifier_data_size: u32,
    _in_qualifier_data: *const c_void,
    out_data_size: *mut u32,
) -> i32 {
    if in_address.is_null() || out_data_size.is_null() {
        return -50;
    }
    let addr = unsafe { *in_address };
    let sz: u32 = match addr.selector {
        SEL_DEFAULT_OUTPUT | SEL_DEFAULT_SYS_OUTPUT | SEL_DEFAULT_INPUT | SEL_BUFFER_FRAMES
        | SEL_LATENCY | SEL_SAFETY_OFFSET => 4,
        SEL_DEVICES => 8,
        SEL_NOMINAL_RATE => 8,
        SEL_DEVICE_NAME => std::mem::size_of::<*mut c_void>() as u32,
        SEL_STREAM_CONFIG => std::mem::size_of::<AudioBufferList>() as u32,
        _ => hal()
            .lock()
            .unwrap()
            .custom_props
            .get(&(in_object_id, addr.selector))
            .map(|v| v.len() as u32)
            .unwrap_or(4),
    };
    unsafe { *out_data_size = sz; }
    0
}

pub extern "C" fn audio_object_get_property_data(
    in_object_id: u32,
    in_address: *const AudioObjectPropertyAddress,
    _in_qualifier_data_size: u32,
    _in_qualifier_data: *const c_void,
    io_data_size: *mut u32,
    out_data: *mut c_void,
) -> i32 {
    if in_address.is_null() || io_data_size.is_null() || out_data.is_null() {
        return -50;
    }
    let addr = unsafe { *in_address };
    let cap = unsafe { *io_data_size } as usize;
    let st = hal().lock().unwrap();
    match addr.selector {
        SEL_DEFAULT_OUTPUT | SEL_DEFAULT_SYS_OUTPUT if cap >= 4 => {
            unsafe { *(out_data as *mut u32) = 1; *io_data_size = 4; }
            0
        }
        SEL_DEFAULT_INPUT if cap >= 4 => {
            unsafe { *(out_data as *mut u32) = 2; *io_data_size = 4; }
            0
        }
        SEL_DEVICES if cap >= 8 => {
            unsafe {
                let p = out_data as *mut u32;
                *p = 1;
                *p.add(1) = 2;
                *io_data_size = 8;
            }
            0
        }
        SEL_NOMINAL_RATE if cap >= 8 => {
            unsafe { *(out_data as *mut f64) = st.sample_rate; *io_data_size = 8; }
            0
        }
        SEL_BUFFER_FRAMES if cap >= 4 => {
            unsafe { *(out_data as *mut u32) = st.buffer_frame_size; *io_data_size = 4; }
            0
        }
        SEL_LATENCY | SEL_SAFETY_OFFSET if cap >= 4 => {
            unsafe { *(out_data as *mut u32) = 0; *io_data_size = 4; }
            0
        }
        SEL_DEVICE_NAME if cap >= std::mem::size_of::<*mut c_void>() => {
            drop(st);
            init_foundation_classes();
            let s = nsstring_from_str("Obuntu PipeWire Audio");
            unsafe {
                *(out_data as *mut *mut c_void) = s;
                *io_data_size = std::mem::size_of::<*mut c_void>() as u32;
            }
            0
        }
        SEL_STREAM_CONFIG if cap >= std::mem::size_of::<AudioBufferList>() => {
            unsafe {
                *(out_data as *mut AudioBufferList) = AudioBufferList {
                    number_buffers: 1,
                    buffers: [AudioBuffer { number_channels: 2, data_byte_size: 0, data: std::ptr::null_mut() }],
                };
                *io_data_size = std::mem::size_of::<AudioBufferList>() as u32;
            }
            0
        }
        _ => {
            if let Some(bytes) = st.custom_props.get(&(in_object_id, addr.selector)) {
                let n = bytes.len().min(cap);
                unsafe {
                    std::ptr::copy_nonoverlapping(bytes.as_ptr(), out_data as *mut u8, n);
                    *io_data_size = n as u32;
                }
                0
            } else {
                unsafe { std::ptr::write_bytes(out_data as *mut u8, 0, cap.min(4)); *io_data_size = cap.min(4) as u32; }
                0
            }
        }
    }
}

pub extern "C" fn audio_object_set_property_data(
    in_object_id: u32,
    in_address: *const AudioObjectPropertyAddress,
    _in_qualifier_data_size: u32,
    _in_qualifier_data: *const c_void,
    in_data_size: u32,
    in_data: *const c_void,
) -> i32 {
    if in_address.is_null() || in_data.is_null() {
        return -50;
    }
    let addr = unsafe { *in_address };
    let mut st = hal().lock().unwrap();
    if addr.selector == SEL_NOMINAL_RATE && in_data_size >= 8 {
        st.sample_rate = unsafe { *(in_data as *const f64) };
    } else if addr.selector == SEL_BUFFER_FRAMES && in_data_size >= 4 {
        st.buffer_frame_size = unsafe { *(in_data as *const u32) };
    } else {
        let slice = unsafe { std::slice::from_raw_parts(in_data as *const u8, in_data_size as usize) };
        st.custom_props.insert((in_object_id, addr.selector), slice.to_vec());
    }
    0
}

pub extern "C" fn audio_object_add_property_listener(
    in_object_id: u32,
    in_address: *const AudioObjectPropertyAddress,
    in_listener: *const c_void,
    in_client_data: *mut c_void,
) -> i32 {
    if in_address.is_null() {
        return -50;
    }
    let addr = unsafe { *in_address };
    hal().lock().unwrap().listeners.push((in_object_id, addr.selector, in_listener as usize, in_client_data as usize));
    0
}

pub extern "C" fn audio_object_remove_property_listener(
    in_object_id: u32,
    in_address: *const AudioObjectPropertyAddress,
    in_listener: *const c_void,
    in_client_data: *mut c_void,
) -> i32 {
    if in_address.is_null() {
        return -50;
    }
    let addr = unsafe { *in_address };
    hal().lock().unwrap().listeners.retain(|&(id, sel, cb, ud)| {
        !(id == in_object_id && sel == addr.selector && cb == in_listener as usize && ud == in_client_data as usize)
    });
    0
}

// --- AudioUnitSetParameter ---

pub extern "C" fn audio_unit_set_parameter(
    in_unit: *mut c_void,
    in_id: u32,
    in_scope: u32,
    in_element: u32,
    in_value: f32,
    _in_buffer_offset_in_frames: u32,
) -> i32 {
    if in_unit.is_null() {
        return -50;
    }
    let u = unsafe { &*(in_unit as *const CoreAudioUnit) };
    if let Ok(mut params) = u.parameters.lock() {
        params.insert((in_id, in_scope, in_element), in_value);
    }
    0
}

// --- AudioFile* & AudioFormatGetProperty ---

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct AudioStreamPacketDescription {
    pub start_offset: i64,
    pub variable_frames_in_packet: u32,
    pub data_byte_size: u32,
}

struct AudioFileState {
    path: Option<String>,
    file_type: u32,
    writable: bool,
    format: AudioStreamBasicDescription,
    data: Vec<u8>,
    data_byte_count: u64,
    packet_count: u64,
    estimated_duration: f64,
    properties: HashMap<u32, Vec<u8>>,
}

struct AudioFileHandle {
    state: Mutex<AudioFileState>,
}

pub(crate) fn extract_path_from_url_or_str(ptr: *const c_void) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    if is_objc_object(ptr) {
        if let Some(s) = nsstring_to_string(ptr) {
            return Some(s);
        }
        let path_obj = objc_msgSend(ptr as *mut c_void, intern_sel("path"), 0, 0, 0, 0);
        if let Some(s) = nsstring_to_string(path_obj) {
            return Some(s);
        }
    }
    let s = unsafe { CStr::from_ptr(ptr as *const c_char).to_string_lossy().into_owned() };
    Some(s.strip_prefix("file://").unwrap_or(&s).to_owned())
}

pub(crate) fn parse_wav_data(data: &[u8]) -> Option<(AudioStreamBasicDescription, Vec<u8>)> {
    if data.len() < 44 || &data[0..4] != b"RIFF" || &data[8..12] != b"WAVE" {
        return None;
    }
    let mut off = 12usize;
    let mut fmt = AudioStreamBasicDescription::default();
    let mut payload = Vec::new();
    while off + 8 <= data.len() {
        let id = &data[off..off + 4];
        let sz = u32::from_le_bytes([data[off + 4], data[off + 5], data[off + 6], data[off + 7]]) as usize;
        let payload_start = off + 8;
        if payload_start + sz > data.len() {
            break;
        }
        if id == b"fmt " && sz >= 16 {
            let audio_fmt = u16::from_le_bytes([data[payload_start], data[payload_start + 1]]);
            let channels = u16::from_le_bytes([data[payload_start + 2], data[payload_start + 3]]) as u32;
            let sample_rate = u32::from_le_bytes([
                data[payload_start + 4], data[payload_start + 5], data[payload_start + 6], data[payload_start + 7],
            ]) as f64;
            let block_align = u16::from_le_bytes([data[payload_start + 12], data[payload_start + 13]]) as u32;
            let bits = u16::from_le_bytes([data[payload_start + 14], data[payload_start + 15]]) as u32;
            fmt = AudioStreamBasicDescription {
                sample_rate,
                format_id: K_AUDIO_FORMAT_LINEAR_PCM,
                format_flags: if audio_fmt == 3 { 0x9 } else { 0xc }, // float vs signed-int packed
                bytes_per_packet: block_align,
                frames_per_packet: 1,
                bytes_per_frame: block_align,
                channels_per_frame: channels.max(1),
                bits_per_channel: bits,
                reserved: 0,
            };
        } else if id == b"data" {
            payload = data[payload_start..payload_start + sz].to_vec();
        }
        off = payload_start + sz + (sz & 1);
    }
    Some((fmt, payload))
}

fn encode_wav_file(fmt: &AudioStreamBasicDescription, payload: &[u8]) -> Vec<u8> {
    let channels = fmt.channels_per_frame.max(1) as u16;
    let sample_rate = if fmt.sample_rate > 0.0 { fmt.sample_rate.round() as u32 } else { 48_000 };
    let bits = if fmt.bits_per_channel > 0 { fmt.bits_per_channel as u16 } else { 16 };
    let is_float = (fmt.format_flags & 0x1) != 0 || bits == 32;
    let audio_fmt: u16 = if is_float { 3 } else { 1 };
    let block_align: u16 = if fmt.bytes_per_frame > 0 {
        fmt.bytes_per_frame as u16
    } else {
        channels.saturating_mul((bits + 7) / 8)
    };
    let byte_rate = sample_rate.saturating_mul(block_align as u32);
    let data_sz = payload.len() as u32;
    let riff_sz = 36u32.saturating_add(data_sz);
    let mut out = Vec::with_capacity(44 + payload.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_sz.to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&audio_fmt.to_le_bytes());
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&bits.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_sz.to_le_bytes());
    out.extend_from_slice(payload);
    out
}

pub extern "C" fn audio_file_open_url(
    in_file_ref: *const c_void,
    in_permissions: i8,
    in_file_type_hint: u32,
    out_audio_file: *mut *mut c_void,
) -> i32 {
    if in_file_ref.is_null() || out_audio_file.is_null() {
        return -50;
    }
    let Some(path) = extract_path_from_url_or_str(in_file_ref) else {
        return -50;
    };
    let Ok(bytes) = std::fs::read(&path) else {
        return -43; // fnfErr
    };
    let (format, data) = parse_wav_data(&bytes)
        .unwrap_or_else(|| (AudioStreamBasicDescription::default(), bytes));
    let data_byte_count = data.len() as u64;
    let bpf = format.bytes_per_frame.max(1) as u64;
    let packet_count = data_byte_count / bpf;
    let estimated_duration = if format.sample_rate > 0.0 {
        (packet_count as f64) / format.sample_rate
    } else {
        0.0
    };
    let handle = Box::new(AudioFileHandle {
        state: Mutex::new(AudioFileState {
            path: Some(path),
            file_type: if in_file_type_hint != 0 { in_file_type_hint } else { fourcc(b"WAVE") },
            writable: in_permissions >= 2,
            format,
            data,
            data_byte_count,
            packet_count,
            estimated_duration,
            properties: HashMap::new(),
        }),
    });
    unsafe { *out_audio_file = Box::into_raw(handle) as *mut c_void; }
    0
}

pub extern "C" fn audio_file_create_with_url(
    in_file_ref: *const c_void,
    in_file_type: u32,
    in_format: *const AudioStreamBasicDescription,
    _in_flags: u32,
    out_audio_file: *mut *mut c_void,
) -> i32 {
    if in_file_ref.is_null() || in_format.is_null() || out_audio_file.is_null() {
        return -50;
    }
    let Some(path) = extract_path_from_url_or_str(in_file_ref) else {
        return -50;
    };
    let format = unsafe { *in_format };
    let initial = if in_file_type == fourcc(b"WAVE") || in_file_type == 0 {
        encode_wav_file(&format, &[])
    } else {
        Vec::new()
    };
    if std::fs::write(&path, &initial).is_err() {
        return -36; // ioErr
    }
    let handle = Box::new(AudioFileHandle {
        state: Mutex::new(AudioFileState {
            path: Some(path),
            file_type: in_file_type,
            writable: true,
            format,
            data: Vec::new(),
            data_byte_count: 0,
            packet_count: 0,
            estimated_duration: 0.0,
            properties: HashMap::new(),
        }),
    });
    unsafe { *out_audio_file = Box::into_raw(handle) as *mut c_void; }
    0
}

pub extern "C" fn audio_file_close(in_audio_file: *mut c_void) -> i32 {
    if !in_audio_file.is_null() {
        let handle = unsafe { Box::from_raw(in_audio_file as *mut AudioFileHandle) };
        if let Ok(st) = handle.state.into_inner() {
            if st.writable {
                if let Some(ref path) = st.path {
                    let out = if st.file_type == fourcc(b"WAVE") || st.file_type == 0 {
                        encode_wav_file(&st.format, &st.data)
                    } else {
                        st.data
                    };
                    let _ = std::fs::write(path, out);
                }
            }
        }
    }
    0
}

const AF_PROP_DATA_FORMAT: u32 = fourcc(b"dfmt");
const AF_PROP_DATA_BYTE_COUNT: u32 = fourcc(b"bcnt");
const AF_PROP_DATA_PACKET_COUNT: u32 = fourcc(b"pcnt");
const AF_PROP_ESTIMATED_DURATION: u32 = fourcc(b"edur");
const AF_PROP_PACKET_SIZE_UPPER_BOUND: u32 = fourcc(b"pkub");

pub extern "C" fn audio_file_get_property_info(
    in_audio_file: *mut c_void,
    in_property_id: u32,
    out_data_size: *mut u32,
    is_writable: *mut u32,
) -> i32 {
    if in_audio_file.is_null() {
        return -50;
    }
    let h = unsafe { &*(in_audio_file as *const AudioFileHandle) };
    let st = h.state.lock().unwrap();
    let (sz, wr): (u32, u32) = match in_property_id {
        AF_PROP_DATA_FORMAT => (std::mem::size_of::<AudioStreamBasicDescription>() as u32, u32::from(st.writable)),
        AF_PROP_DATA_BYTE_COUNT | AF_PROP_DATA_PACKET_COUNT | AF_PROP_ESTIMATED_DURATION => (8, 0),
        AF_PROP_PACKET_SIZE_UPPER_BOUND => (4, 0),
        _ => {
            if let Some(v) = st.properties.get(&in_property_id) {
                (v.len() as u32, 1)
            } else {
                return 0x7074793f; // 'pty?'
            }
        }
    };
    if !out_data_size.is_null() { unsafe { *out_data_size = sz; } }
    if !is_writable.is_null() { unsafe { *is_writable = wr; } }
    0
}

pub extern "C" fn audio_file_get_property(
    in_audio_file: *mut c_void,
    in_property_id: u32,
    io_data_size: *mut u32,
    out_property_data: *mut c_void,
) -> i32 {
    if in_audio_file.is_null() || io_data_size.is_null() || out_property_data.is_null() {
        return -50;
    }
    let h = unsafe { &*(in_audio_file as *const AudioFileHandle) }.state.lock().unwrap();
    let cap = unsafe { *io_data_size } as usize;
    match in_property_id {
        AF_PROP_DATA_FORMAT if cap >= std::mem::size_of::<AudioStreamBasicDescription>() => {
            unsafe {
                *(out_property_data as *mut AudioStreamBasicDescription) = h.format;
                *io_data_size = std::mem::size_of::<AudioStreamBasicDescription>() as u32;
            }
            0
        }
        AF_PROP_DATA_BYTE_COUNT if cap >= 8 => {
            unsafe { *(out_property_data as *mut u64) = h.data_byte_count; *io_data_size = 8; }
            0
        }
        AF_PROP_DATA_PACKET_COUNT if cap >= 8 => {
            unsafe { *(out_property_data as *mut u64) = h.packet_count; *io_data_size = 8; }
            0
        }
        AF_PROP_ESTIMATED_DURATION if cap >= 8 => {
            unsafe { *(out_property_data as *mut f64) = h.estimated_duration; *io_data_size = 8; }
            0
        }
        AF_PROP_PACKET_SIZE_UPPER_BOUND if cap >= 4 => {
            unsafe { *(out_property_data as *mut u32) = h.format.bytes_per_packet.max(4); *io_data_size = 4; }
            0
        }
        _ => {
            if let Some(bytes) = h.properties.get(&in_property_id) {
                let n = bytes.len().min(cap);
                unsafe {
                    std::ptr::copy_nonoverlapping(bytes.as_ptr(), out_property_data as *mut u8, n);
                    *io_data_size = n as u32;
                }
                0
            } else {
                0x7074793f
            }
        }
    }
}

pub extern "C" fn audio_file_set_property(
    in_audio_file: *mut c_void,
    in_property_id: u32,
    in_data_size: u32,
    in_property_data: *const c_void,
) -> i32 {
    if in_audio_file.is_null() || in_property_data.is_null() {
        return -50;
    }
    let mut h = unsafe { &*(in_audio_file as *const AudioFileHandle) }.state.lock().unwrap();
    let bytes = unsafe { std::slice::from_raw_parts(in_property_data as *const u8, in_data_size as usize) };
    if in_property_id == AF_PROP_DATA_FORMAT
        && in_data_size as usize >= std::mem::size_of::<AudioStreamBasicDescription>()
    {
        h.format = unsafe { *(in_property_data as *const AudioStreamBasicDescription) };
    }
    h.properties.insert(in_property_id, bytes.to_vec());
    0
}

pub extern "C" fn audio_file_read_packet_data(
    in_audio_file: *mut c_void,
    _in_use_cache: u8,
    io_num_bytes: *mut u32,
    out_packet_descriptions: *mut AudioStreamPacketDescription,
    in_starting_packet: i64,
    io_num_packets: *mut u32,
    out_buffer: *mut c_void,
) -> i32 {
    if in_audio_file.is_null()
        || io_num_bytes.is_null()
        || io_num_packets.is_null()
        || out_buffer.is_null()
    {
        return -50;
    }
    let h = unsafe { &*(in_audio_file as *const AudioFileHandle) }.state.lock().unwrap();
    let bpp = h.format.bytes_per_packet.max(h.format.bytes_per_frame).max(1) as usize;
    let start_pkt = in_starting_packet.max(0) as usize;
    let byte_off = start_pkt.saturating_mul(bpp);
    if byte_off >= h.data.len() {
        unsafe {
            *io_num_bytes = 0;
            *io_num_packets = 0;
        }
        return 0;
    }
    let avail = h.data.len() - byte_off;
    let req_bytes = unsafe { *io_num_bytes } as usize;
    let req_pkts = unsafe { *io_num_packets } as usize;
    let max_pkts = req_pkts.min(req_bytes / bpp).min(avail / bpp);
    let to_read = max_pkts * bpp;
    if to_read > 0 {
        unsafe {
            std::ptr::copy_nonoverlapping(
                h.data.as_ptr().add(byte_off),
                out_buffer as *mut u8,
                to_read,
            );
        }
        if !out_packet_descriptions.is_null() {
            for i in 0..max_pkts {
                unsafe {
                    *out_packet_descriptions.add(i) = AudioStreamPacketDescription {
                        start_offset: (i * bpp) as i64,
                        variable_frames_in_packet: 0,
                        data_byte_size: bpp as u32,
                    };
                }
            }
        }
    }
    unsafe {
        *io_num_bytes = to_read as u32;
        *io_num_packets = max_pkts as u32;
    }
    0
}

pub extern "C" fn audio_file_write_packets(
    in_audio_file: *mut c_void,
    _in_use_cache: u8,
    in_num_bytes: u32,
    _in_packet_descriptions: *const AudioStreamPacketDescription,
    in_starting_packet: i64,
    io_num_packets: *mut u32,
    in_buffer: *const c_void,
) -> i32 {
    if in_audio_file.is_null() || io_num_packets.is_null() || in_buffer.is_null() {
        return -50;
    }
    let mut h = unsafe { &*(in_audio_file as *const AudioFileHandle) }.state.lock().unwrap();
    let bpp = h.format.bytes_per_packet.max(h.format.bytes_per_frame).max(1) as usize;
    let start_pkt = in_starting_packet.max(0) as usize;
    let byte_off = start_pkt.saturating_mul(bpp);
    let nbytes = in_num_bytes as usize;
    let end = byte_off.saturating_add(nbytes);
    if h.data.len() < end {
        h.data.resize(end, 0);
    }
    if nbytes > 0 {
        let src = unsafe { std::slice::from_raw_parts(in_buffer as *const u8, nbytes) };
        h.data[byte_off..end].copy_from_slice(src);
    }
    h.data_byte_count = h.data.len() as u64;
    h.packet_count = h.data_byte_count / (bpp as u64);
    h.estimated_duration = if h.format.sample_rate > 0.0 {
        (h.packet_count as f64) / h.format.sample_rate
    } else {
        0.0
    };
    unsafe {
        *io_num_packets = (nbytes / bpp) as u32;
    }
    0
}

pub extern "C" fn audio_file_get_global_info(
    _in_property_id: u32,
    _in_specifier_size: u32,
    _in_specifier: *const c_void,
    io_data_size: *mut u32,
    out_property_data: *mut c_void,
) -> i32 {
    if io_data_size.is_null() || out_property_data.is_null() {
        return -50;
    }
    let types: [u32; 4] = [fourcc(b"WAVE"), fourcc(b"AIFF"), fourcc(b"caff"), fourcc(b"m4af")];
    let cap = (unsafe { *io_data_size } as usize) / 4;
    let n = cap.min(types.len());
    unsafe {
        std::ptr::copy_nonoverlapping(types.as_ptr(), out_property_data as *mut u32, n);
        *io_data_size = (n * 4) as u32;
    }
    0
}

pub extern "C" fn audio_format_get_property(
    in_property_id: u32,
    _in_specifier_size: u32,
    _in_specifier: *const c_void,
    io_property_data_size: *mut u32,
    out_property_data: *mut c_void,
) -> i32 {
    if io_property_data_size.is_null() || out_property_data.is_null() {
        return -50;
    }
    if in_property_id == fourcc(b"fmti")
        && (unsafe { *io_property_data_size } as usize) >= std::mem::size_of::<AudioStreamBasicDescription>()
    {
        let asbd = unsafe { &mut *(out_property_data as *mut AudioStreamBasicDescription) };
        if asbd.format_id == K_AUDIO_FORMAT_LINEAR_PCM {
            if asbd.frames_per_packet == 0 { asbd.frames_per_packet = 1; }
            if asbd.bytes_per_frame == 0 && asbd.bits_per_channel > 0 {
                let bytes_per_sample = (asbd.bits_per_channel + 7) / 8;
                let non_interleaved = (asbd.format_flags & 0x20) != 0;
                asbd.bytes_per_frame = if non_interleaved {
                    bytes_per_sample
                } else {
                    bytes_per_sample * asbd.channels_per_frame.max(1)
                };
            }
            if asbd.bytes_per_packet == 0 {
                asbd.bytes_per_packet = asbd.bytes_per_frame * asbd.frames_per_packet;
            }
        }
        return 0;
    }
    0
}

// --- CoreAudio Clock (CAClock*) ---

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct CAClockTime {
    pub format: u32,
    pub reserved: u32,
    pub time_u64: u64,
}

struct CAClockState {
    running: bool,
    started_at: Option<Instant>,
    base_seconds: f64,
    start_seconds: f64,
    sample_rate: f64,
    properties: HashMap<u32, Vec<u8>>,
}

impl CAClockState {
    fn current_seconds(&self) -> f64 {
        if self.running {
            if let Some(t0) = self.started_at {
                return self.base_seconds + t0.elapsed().as_secs_f64();
            }
        }
        self.base_seconds
    }
}

const CLOCK_FMT_SECONDS: u32 = fourcc(b"secs");
const CLOCK_FMT_HOST: u32 = fourcc(b"host");
const CLOCK_FMT_SAMPLES: u32 = fourcc(b"smpl");

fn encode_clock_time(format: u32, secs: f64, sample_rate: f64) -> CAClockTime {
    let time_u64 = match format {
        CLOCK_FMT_HOST => (secs.max(0.0) * 1_000_000_000.0) as u64,
        CLOCK_FMT_SAMPLES => (secs * sample_rate).round() as i64 as u64,
        _ => secs.to_bits(),
    };
    CAClockTime { format: if format == 0 { CLOCK_FMT_SECONDS } else { format }, reserved: 0, time_u64 }
}

pub extern "C" fn ca_clock_new(_flags: u32, out_clock: *mut *mut c_void) -> i32 {
    if out_clock.is_null() { return -50; }
    let st = Box::new(Mutex::new(CAClockState {
        running: false,
        started_at: None,
        base_seconds: 0.0,
        start_seconds: 0.0,
        sample_rate: 48_000.0,
        properties: HashMap::new(),
    }));
    unsafe { *out_clock = Box::into_raw(st) as *mut c_void; }
    0
}

pub extern "C" fn ca_clock_dispose(in_clock: *mut c_void) -> i32 {
    if !in_clock.is_null() {
        drop(unsafe { Box::from_raw(in_clock as *mut Mutex<CAClockState>) });
    }
    0
}

pub extern "C" fn ca_clock_start(in_clock: *mut c_void) -> i32 {
    if in_clock.is_null() { return -50; }
    let mut g = unsafe { &*(in_clock as *const Mutex<CAClockState>) }.lock().unwrap();
    if !g.running {
        g.running = true;
        g.started_at = Some(Instant::now());
        g.start_seconds = g.base_seconds;
    }
    0
}

pub extern "C" fn ca_clock_stop(in_clock: *mut c_void) -> i32 {
    if in_clock.is_null() { return -50; }
    let mut g = unsafe { &*(in_clock as *const Mutex<CAClockState>) }.lock().unwrap();
    if g.running {
        g.base_seconds = g.current_seconds();
        g.running = false;
        g.started_at = None;
    }
    0
}

pub extern "C" fn ca_clock_get_current_time(
    in_clock: *mut c_void,
    in_time_format: u32,
    out_time: *mut CAClockTime,
) -> i32 {
    if in_clock.is_null() || out_time.is_null() { return -50; }
    let g = unsafe { &*(in_clock as *const Mutex<CAClockState>) }.lock().unwrap();
    unsafe { *out_time = encode_clock_time(in_time_format, g.current_seconds(), g.sample_rate); }
    0
}

pub extern "C" fn ca_clock_set_current_time(
    in_clock: *mut c_void,
    in_time: *const CAClockTime,
) -> i32 {
    if in_clock.is_null() || in_time.is_null() { return -50; }
    let t = unsafe { *in_time };
    let mut g = unsafe { &*(in_clock as *const Mutex<CAClockState>) }.lock().unwrap();
    let secs = match t.format {
        CLOCK_FMT_HOST => (t.time_u64 as f64) / 1_000_000_000.0,
        CLOCK_FMT_SAMPLES => (t.time_u64 as i64 as f64) / g.sample_rate,
        _ => f64::from_bits(t.time_u64),
    };
    g.base_seconds = secs;
    if g.running { g.started_at = Some(Instant::now()); }
    0
}

pub extern "C" fn ca_clock_get_start_time(
    in_clock: *mut c_void,
    in_time_format: u32,
    out_time: *mut CAClockTime,
) -> i32 {
    if in_clock.is_null() || out_time.is_null() { return -50; }
    let g = unsafe { &*(in_clock as *const Mutex<CAClockState>) }.lock().unwrap();
    unsafe { *out_time = encode_clock_time(in_time_format, g.start_seconds, g.sample_rate); }
    0
}

pub extern "C" fn ca_clock_set_property(
    in_clock: *mut c_void,
    in_property_id: u32,
    in_property_data_size: u32,
    in_property_data: *const c_void,
) -> i32 {
    if in_clock.is_null() || in_property_data.is_null() { return -50; }
    let mut g = unsafe { &*(in_clock as *const Mutex<CAClockState>) }.lock().unwrap();
    let bytes = unsafe { std::slice::from_raw_parts(in_property_data as *const u8, in_property_data_size as usize) };
    g.properties.insert(in_property_id, bytes.to_vec());
    0
}

pub fn register_coreaudio_ext_symbols(syms: &mut HashMap<&'static str, usize>) {
    let entries: [(&'static str, usize); 39] = [
        ("_kCMTimeZero", (&K_CM_TIME_ZERO as *const CMTime) as usize),
        ("_kCMTimeInvalid", (&K_CM_TIME_INVALID as *const CMTime) as usize),
        ("_CMTimeMake", cm_time_make as *const () as usize),
        ("_CMTimeGetSeconds", cm_time_get_seconds as *const () as usize),
        ("_CMTimeAdd", cm_time_add as *const () as usize),
        ("_CMTimeSubtract", cm_time_subtract as *const () as usize),
        ("_CMTimeCompare", cm_time_compare as *const () as usize),
        ("_AudioConverterNew", audio_converter_new as *const () as usize),
        ("_AudioConverterDispose", audio_converter_dispose as *const () as usize),
        ("_AudioConverterReset", audio_converter_reset as *const () as usize),
        ("_AudioConverterSetProperty", audio_converter_set_property as *const () as usize),
        ("_AudioConverterGetProperty", audio_converter_get_property as *const () as usize),
        ("_AudioConverterGetPropertyInfo", audio_converter_get_property_info as *const () as usize),
        ("_AudioConverterFillComplexBuffer", audio_converter_fill_complex_buffer as *const () as usize),
        ("_AudioObjectHasProperty", audio_object_has_property as *const () as usize),
        ("_AudioObjectGetPropertyData", audio_object_get_property_data as *const () as usize),
        ("_AudioObjectGetPropertyDataSize", audio_object_get_property_data_size as *const () as usize),
        ("_AudioObjectSetPropertyData", audio_object_set_property_data as *const () as usize),
        ("_AudioObjectAddPropertyListener", audio_object_add_property_listener as *const () as usize),
        ("_AudioObjectRemovePropertyListener", audio_object_remove_property_listener as *const () as usize),
        ("_AudioUnitSetParameter", audio_unit_set_parameter as *const () as usize),
        ("_AudioFileOpenURL", audio_file_open_url as *const () as usize),
        ("_AudioFileCreateWithURL", audio_file_create_with_url as *const () as usize),
        ("_AudioFileClose", audio_file_close as *const () as usize),
        ("_AudioFileGetProperty", audio_file_get_property as *const () as usize),
        ("_AudioFileSetProperty", audio_file_set_property as *const () as usize),
        ("_AudioFileGetPropertyInfo", audio_file_get_property_info as *const () as usize),
        ("_AudioFileGetGlobalInfo", audio_file_get_global_info as *const () as usize),
        ("_AudioFileReadPacketData", audio_file_read_packet_data as *const () as usize),
        ("_AudioFileWritePackets", audio_file_write_packets as *const () as usize),
        ("_AudioFormatGetProperty", audio_format_get_property as *const () as usize),
        ("_CAClockNew", ca_clock_new as *const () as usize),
        ("_CAClockDispose", ca_clock_dispose as *const () as usize),
        ("_CAClockStart", ca_clock_start as *const () as usize),
        ("_CAClockStop", ca_clock_stop as *const () as usize),
        ("_CAClockGetCurrentTime", ca_clock_get_current_time as *const () as usize),
        ("_CAClockSetCurrentTime", ca_clock_set_current_time as *const () as usize),
        ("_CAClockGetStartTime", ca_clock_get_start_time as *const () as usize),
        ("_CAClockSetProperty", ca_clock_set_property as *const () as usize),
    ];
    for (k, v) in entries {
        syms.insert(k, v);
    }
}
