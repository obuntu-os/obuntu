//! Extended Audio File Services (`ExtAudioFile*`) C ABI.

use crate::coreaudio::AudioStreamBasicDescription;
use crate::coreaudio_ext::{extract_path_from_url_or_str, parse_wav_data, AudioBufferList};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Mutex;

const fn fourcc(b: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*b)
}

pub const K_EXT_AUDIO_FILE_PROP_FILE_DATA_FORMAT: u32 = fourcc(b"ffmt");
pub const K_EXT_AUDIO_FILE_PROP_CLIENT_DATA_FORMAT: u32 = fourcc(b"cfmt");
pub const K_EXT_AUDIO_FILE_PROP_FILE_LENGTH_FRAMES: u32 = fourcc(b"#frm");
pub const K_EXT_AUDIO_FILE_PROP_AUDIO_CONVERTER: u32 = fourcc(b"acnv");

struct ExtAudioFileState {
    file_format: AudioStreamBasicDescription,
    client_format: AudioStreamBasicDescription,
    data: Vec<u8>,
    frame_offset: u64,
    total_frames: i64,
    properties: HashMap<u32, Vec<u8>>,
}

struct ExtAudioFileHandle {
    state: Mutex<ExtAudioFileState>,
}

pub extern "C" fn ext_audio_file_open_url(
    in_url: *const c_void,
    out_ext_audio_file: *mut *mut c_void,
) -> i32 {
    if in_url.is_null() || out_ext_audio_file.is_null() {
        return -50;
    }
    let Some(path) = extract_path_from_url_or_str(in_url) else {
        return -50;
    };
    let Ok(bytes) = std::fs::read(&path) else {
        return -43; // fnfErr
    };
    let (file_format, data) = parse_wav_data(&bytes)
        .unwrap_or_else(|| (AudioStreamBasicDescription::default(), bytes));
    let bpf = file_format.bytes_per_frame.max(1) as u64;
    let total_frames = (data.len() as u64 / bpf) as i64;
    let handle = Box::new(ExtAudioFileHandle {
        state: Mutex::new(ExtAudioFileState {
            file_format,
            client_format: file_format,
            data,
            frame_offset: 0,
            total_frames,
            properties: HashMap::new(),
        }),
    });
    unsafe {
        *out_ext_audio_file = Box::into_raw(handle) as *mut c_void;
    }
    0
}

pub extern "C" fn ext_audio_file_dispose(in_ext_audio_file: *mut c_void) -> i32 {
    if !in_ext_audio_file.is_null() {
        drop(unsafe { Box::from_raw(in_ext_audio_file as *mut ExtAudioFileHandle) });
    }
    0
}

pub extern "C" fn ext_audio_file_get_property(
    in_ext_audio_file: *mut c_void,
    in_property_id: u32,
    io_property_data_size: *mut u32,
    out_property_data: *mut c_void,
) -> i32 {
    if in_ext_audio_file.is_null()
        || io_property_data_size.is_null()
        || out_property_data.is_null()
    {
        return -50;
    }
    let st = unsafe { &*(in_ext_audio_file as *const ExtAudioFileHandle) }
        .state
        .lock()
        .unwrap();
    let cap = unsafe { *io_property_data_size } as usize;
    match in_property_id {
        K_EXT_AUDIO_FILE_PROP_FILE_DATA_FORMAT
            if cap >= std::mem::size_of::<AudioStreamBasicDescription>() =>
        {
            unsafe {
                *(out_property_data as *mut AudioStreamBasicDescription) = st.file_format;
                *io_property_data_size = std::mem::size_of::<AudioStreamBasicDescription>() as u32;
            }
            0
        }
        K_EXT_AUDIO_FILE_PROP_CLIENT_DATA_FORMAT
            if cap >= std::mem::size_of::<AudioStreamBasicDescription>() =>
        {
            unsafe {
                *(out_property_data as *mut AudioStreamBasicDescription) = st.client_format;
                *io_property_data_size = std::mem::size_of::<AudioStreamBasicDescription>() as u32;
            }
            0
        }
        K_EXT_AUDIO_FILE_PROP_FILE_LENGTH_FRAMES if cap >= 8 => {
            unsafe {
                *(out_property_data as *mut i64) = st.total_frames;
                *io_property_data_size = 8;
            }
            0
        }
        K_EXT_AUDIO_FILE_PROP_AUDIO_CONVERTER if cap >= std::mem::size_of::<*mut c_void>() => {
            unsafe {
                *(out_property_data as *mut *mut c_void) = std::ptr::null_mut();
                *io_property_data_size = std::mem::size_of::<*mut c_void>() as u32;
            }
            0
        }
        _ => {
            if let Some(bytes) = st.properties.get(&in_property_id) {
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

pub extern "C" fn ext_audio_file_set_property(
    in_ext_audio_file: *mut c_void,
    in_property_id: u32,
    in_property_data_size: u32,
    in_property_data: *const c_void,
) -> i32 {
    if in_ext_audio_file.is_null() || in_property_data.is_null() {
        return -50;
    }
    let mut st = unsafe { &*(in_ext_audio_file as *const ExtAudioFileHandle) }
        .state
        .lock()
        .unwrap();
    let bytes = unsafe {
        std::slice::from_raw_parts(in_property_data as *const u8, in_property_data_size as usize)
    };
    if in_property_id == K_EXT_AUDIO_FILE_PROP_CLIENT_DATA_FORMAT
        && in_property_data_size as usize >= std::mem::size_of::<AudioStreamBasicDescription>()
    {
        st.client_format = unsafe { *(in_property_data as *const AudioStreamBasicDescription) };
    }
    st.properties.insert(in_property_id, bytes.to_vec());
    0
}

pub extern "C" fn ext_audio_file_read(
    in_ext_audio_file: *mut c_void,
    io_number_frames: *mut u32,
    io_data: *mut AudioBufferList,
) -> i32 {
    if in_ext_audio_file.is_null() || io_number_frames.is_null() || io_data.is_null() {
        return -50;
    }
    let mut st = unsafe { &*(in_ext_audio_file as *const ExtAudioFileHandle) }
        .state
        .lock()
        .unwrap();
    let req_frames = unsafe { *io_number_frames } as usize;
    let remaining_frames = (st.total_frames.max(0) as u64).saturating_sub(st.frame_offset) as usize;
    if req_frames == 0 || remaining_frames == 0 {
        unsafe { *io_number_frames = 0; }
        return 0;
    }
    let num_bufs = unsafe { (*io_data).number_buffers } as usize;
    if num_bufs == 0 {
        unsafe { *io_number_frames = 0; }
        return 0;
    }
    let src_bpf = st.file_format.bytes_per_frame.max(1) as usize;
    let src_ch = st.file_format.channels_per_frame.max(1) as usize;
    let dst_ch = st.client_format.channels_per_frame.max(1) as usize;
    let src_off = (st.frame_offset as usize).saturating_mul(src_bpf);
    let bufs_ptr = unsafe { (*io_data).buffers.as_mut_ptr() };
    let first_buf = unsafe { &mut *bufs_ptr };
    if first_buf.data.is_null() {
        unsafe { *io_number_frames = 0; }
        return -50;
    }

    let frames_read = if st.file_format.bits_per_channel == 16 && st.client_format.bits_per_channel == 32 {
        let non_interleaved = (st.client_format.format_flags & 0x20) != 0 && num_bufs >= dst_ch;
        let cap_frames = if non_interleaved {
            (first_buf.data_byte_size as usize) / 4
        } else {
            (first_buf.data_byte_size as usize) / (4 * dst_ch)
        };
        let n_frames = req_frames.min(remaining_frames).min(cap_frames);
        for f in 0..n_frames {
            for c in 0..dst_ch {
                let sc = c.min(src_ch - 1);
                let byte_idx = src_off + f * src_bpf + sc * 2;
                let sample = if byte_idx + 2 <= st.data.len() {
                    let s = i16::from_le_bytes([st.data[byte_idx], st.data[byte_idx + 1]]);
                    (s as f32) / 32768.0
                } else {
                    0.0f32
                };
                if non_interleaved {
                    let ch_buf = unsafe { &mut *bufs_ptr.add(c) };
                    if !ch_buf.data.is_null() {
                        unsafe { *(ch_buf.data as *mut f32).add(f) = sample; }
                    }
                } else {
                    unsafe { *(first_buf.data as *mut f32).add(f * dst_ch + c) = sample; }
                }
            }
        }
        if non_interleaved {
            for c in 0..dst_ch {
                unsafe { (*bufs_ptr.add(c)).data_byte_size = (n_frames * 4) as u32; }
            }
        } else {
            first_buf.data_byte_size = (n_frames * dst_ch * 4) as u32;
        }
        n_frames
    } else {
        let cap_frames = (first_buf.data_byte_size as usize) / src_bpf;
        let n_frames = req_frames.min(remaining_frames).min(cap_frames);
        let nbytes = n_frames * src_bpf;
        if nbytes > 0 && src_off + nbytes <= st.data.len() {
            unsafe {
                std::ptr::copy_nonoverlapping(
                    st.data.as_ptr().add(src_off),
                    first_buf.data as *mut u8,
                    nbytes,
                );
            }
        }
        first_buf.data_byte_size = nbytes as u32;
        n_frames
    };

    st.frame_offset += frames_read as u64;
    unsafe { *io_number_frames = frames_read as u32; }
    0
}

pub fn register_ext_audio_file_symbols(syms: &mut HashMap<&'static str, usize>) {
    let entries: [(&'static str, usize); 5] = [
        ("_ExtAudioFileOpenURL", ext_audio_file_open_url as *const () as usize),
        ("_ExtAudioFileDispose", ext_audio_file_dispose as *const () as usize),
        ("_ExtAudioFileGetProperty", ext_audio_file_get_property as *const () as usize),
        ("_ExtAudioFileSetProperty", ext_audio_file_set_property as *const () as usize),
        ("_ExtAudioFileRead", ext_audio_file_read as *const () as usize),
    ];
    for (k, v) in entries {
        syms.insert(k, v);
    }
}
