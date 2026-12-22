//! CoreAudio value types and constants (layouts as in CoreAudioBaseTypes.h).

#![allow(dead_code)]

pub type OSStatus = i32;

pub const NO_ERR: OSStatus = 0;
pub const fn fourcc(s: &[u8; 4]) -> u32 {
    ((s[0] as u32) << 24) | ((s[1] as u32) << 16) | ((s[2] as u32) << 8) | (s[3] as u32)
}
pub fn fourcc_str(v: u32) -> String {
    let b = v.to_be_bytes();
    if b.iter().all(|c| (0x20..0x7f).contains(c)) {
        String::from_utf8_lossy(&b).into_owned()
    } else {
        format!("{v:#x}")
    }
}
pub fn err(s: &[u8; 4]) -> OSStatus {
    fourcc(s) as i32
}

// kAudioHardware*Error
pub const HW_NOT_RUNNING: OSStatus = fourcc(b"stop") as i32;
pub const HW_UNSPECIFIED: OSStatus = fourcc(b"what") as i32;
pub const HW_UNKNOWN_PROPERTY: OSStatus = fourcc(b"who?") as i32;
pub const HW_BAD_PROPERTY_SIZE: OSStatus = fourcc(b"!siz") as i32;
pub const HW_ILLEGAL_OPERATION: OSStatus = fourcc(b"nope") as i32;
pub const HW_BAD_OBJECT: OSStatus = fourcc(b"!obj") as i32;
pub const HW_BAD_DEVICE: OSStatus = fourcc(b"!dev") as i32;
pub const HW_BAD_STREAM: OSStatus = fourcc(b"!str") as i32;
pub const HW_UNSUPPORTED: OSStatus = fourcc(b"unop") as i32;
pub const HW_NOT_READY: OSStatus = fourcc(b"nrdy") as i32;
pub const HW_UNSUPPORTED_FORMAT: OSStatus = fourcc(b"!dat") as i32;
pub const HW_PERMISSIONS: OSStatus = fourcc(b"!hog") as i32;

// AudioUnit / AudioToolbox errors
pub const AU_INVALID_PROPERTY: OSStatus = -10879;
pub const AU_INVALID_PARAMETER: OSStatus = -10878;
pub const AU_INVALID_ELEMENT: OSStatus = -10877;
pub const AU_NO_CONNECTION: OSStatus = -10876;
pub const AU_FAILED_INIT: OSStatus = -10875;
pub const AU_TOO_MANY_FRAMES: OSStatus = -10874;
pub const AU_ILLEGAL_INSTRUMENT: OSStatus = -10873;
pub const AU_INVALID_FILE: OSStatus = -10871;
pub const AU_UNKNOWN_FILE_TYPE: OSStatus = -10870;
pub const AU_FILE_NOT_SPECIFIED: OSStatus = -10869;
pub const AU_FORMAT_NOT_SUPPORTED: OSStatus = -10868;
pub const AU_UNINITIALIZED: OSStatus = -10867;
pub const AU_INVALID_SCOPE: OSStatus = -10866;
pub const AU_PROPERTY_NOT_WRITABLE: OSStatus = -10865;
pub const AU_CANNOT_DO_IN_CURRENT_CONTEXT: OSStatus = -10863;
pub const AU_INVALID_PROPERTY_VALUE: OSStatus = -10851;
pub const AU_PROPERTY_NOT_IN_USE: OSStatus = -10850;
pub const AU_INITIALIZED: OSStatus = -10849;
pub const AU_INVALID_OFFLINE_RENDER: OSStatus = -10848;
pub const AU_UNAUTHORIZED: OSStatus = -10847;
pub const AU_RENDER_TIMEOUT: OSStatus = -66745;
pub const PARAM_ERR: OSStatus = -50;
pub const MEM_FULL: OSStatus = -108;
pub const FILE_NOT_FOUND: OSStatus = -43;

pub const AQ_INVALID_BUFFER: OSStatus = -66687;
pub const AQ_BUFFER_EMPTY: OSStatus = -66686;
pub const AQ_DISPOSAL_PENDING: OSStatus = -66685;
pub const AQ_INVALID_PROPERTY: OSStatus = -66684;
pub const AQ_INVALID_PROPERTY_SIZE: OSStatus = -66683;
pub const AQ_INVALID_PARAMETER: OSStatus = -66682;
pub const AQ_NOT_RUNNING: OSStatus = -66681;
pub const AQ_INVALID_DEVICE: OSStatus = -66680;
pub const AQ_INVALID_RUNLOOP: OSStatus = -66678;
pub const AQ_INVALID_QUEUE: OSStatus = -66632;
pub const AQ_PERMISSIONS: OSStatus = -66627;

pub const AFILE_UNSPECIFIED: OSStatus = fourcc(b"wht?") as i32;
pub const AFILE_UNSUPPORTED_FILE_TYPE: OSStatus = fourcc(b"typ?") as i32;
pub const AFILE_UNSUPPORTED_DATA_FORMAT: OSStatus = fourcc(b"fmt?") as i32;
pub const AFILE_UNSUPPORTED_PROPERTY: OSStatus = fourcc(b"pty?") as i32;
pub const AFILE_BAD_PROPERTY_SIZE: OSStatus = fourcc(b"!siz") as i32;
pub const AFILE_PERMISSIONS: OSStatus = fourcc(b"prm?") as i32;
pub const AFILE_NOT_OPTIMIZED: OSStatus = fourcc(b"optm") as i32;
pub const AFILE_INVALID_CHUNK: OSStatus = fourcc(b"chk?") as i32;
pub const AFILE_DOES_NOT_ALLOW_64: OSStatus = fourcc(b"off?") as i32;
pub const AFILE_INVALID_PACKET_OFFSET: OSStatus = fourcc(b"pck?") as i32;
pub const AFILE_INVALID_FILE: OSStatus = fourcc(b"dta?") as i32;
pub const AFILE_OPERATION_NOT_SUPPORTED: OSStatus = fourcc(b"op??") as i32;
pub const AFILE_NOT_OPEN: OSStatus = -38;
pub const AFILE_END_OF_FILE: OSStatus = -39;
pub const AFILE_POSITION: OSStatus = -40;
pub const AFILE_FILE_NOT_FOUND: OSStatus = -43;

pub const CONV_FORMAT_NOT_SUPPORTED: OSStatus = fourcc(b"fmt?") as i32;
pub const CONV_PROPERTY_NOT_SUPPORTED: OSStatus = fourcc(b"prop") as i32;
pub const CONV_INVALID_INPUT_SIZE: OSStatus = fourcc(b"insz") as i32;
pub const CONV_INVALID_OUTPUT_SIZE: OSStatus = fourcc(b"otsz") as i32;
pub const CONV_UNSPECIFIED: OSStatus = fourcc(b"what") as i32;
pub const CONV_BAD_PROPERTY_SIZE: OSStatus = fourcc(b"!siz") as i32;
pub const CONV_REQUIRES_PACKET_DESC: OSStatus = fourcc(b"!pkd") as i32;
pub const CONV_INPUT_SIZE_TOO_SMALL: OSStatus = fourcc(b"insz") as i32;
pub const CONV_NO_MORE_DATA: OSStatus = 1; // custom: callback "no more data"
pub const CONV_HARDWARE_IN_USE: OSStatus = fourcc(b"hwiu") as i32;

// ---- format ids
pub const F_LPCM: u32 = fourcc(b"lpcm");
pub const F_AAC: u32 = fourcc(b"aac ");
pub const F_AAC_HE: u32 = fourcc(b"aach");
pub const F_AAC_HE2: u32 = fourcc(b"aacp");
pub const F_AAC_LD: u32 = fourcc(b"aacl");
pub const F_AAC_ELD: u32 = fourcc(b"aace");
pub const F_MP3: u32 = fourcc(b".mp3");
pub const F_MP2: u32 = fourcc(b".mp2");
pub const F_MP1: u32 = fourcc(b".mp1");
pub const F_OPUS: u32 = fourcc(b"opus");
pub const F_ALAC: u32 = fourcc(b"alac");
pub const F_FLAC: u32 = fourcc(b"flac");
pub const F_AC3: u32 = fourcc(b"ac-3");
pub const F_EAC3: u32 = fourcc(b"ec-3");
pub const F_ULAW: u32 = fourcc(b"ulaw");
pub const F_ALAW: u32 = fourcc(b"alaw");
pub const F_IMA4: u32 = fourcc(b"ima4");
pub const F_AMR: u32 = fourcc(b"samr");
pub const F_MPEG4_AAC_ES: u32 = fourcc(b"mp4a");

// ---- format flags
pub const FF_FLOAT: u32 = 1;
pub const FF_BIG_ENDIAN: u32 = 2;
pub const FF_SIGNED_INT: u32 = 4;
pub const FF_PACKED: u32 = 8;
pub const FF_ALIGNED_HIGH: u32 = 16;
pub const FF_NON_INTERLEAVED: u32 = 32;
pub const FF_NON_MIXABLE: u32 = 64;
pub const FF_FLOAT_PACKED: u32 = FF_FLOAT | FF_PACKED;

/// AudioStreamBasicDescription (40 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Asbd {
    pub rate: f64,
    pub format_id: u32,
    pub flags: u32,
    pub bytes_per_packet: u32,
    pub frames_per_packet: u32,
    pub bytes_per_frame: u32,
    pub channels: u32,
    pub bits: u32,
    pub reserved: u32,
}

impl Asbd {
    pub fn pcm_f32(rate: f64, channels: u32, interleaved: bool) -> Asbd {
        let (bpf, flags) = if interleaved { (4 * channels, FF_FLOAT_PACKED) } else { (4, FF_FLOAT_PACKED | FF_NON_INTERLEAVED) };
        Asbd { rate, format_id: F_LPCM, flags, bytes_per_packet: bpf, frames_per_packet: 1, bytes_per_frame: bpf, channels, bits: 32, reserved: 0 }
    }
    pub fn pcm_s16(rate: f64, channels: u32, interleaved: bool) -> Asbd {
        let (bpf, flags) = if interleaved { (2 * channels, FF_SIGNED_INT | FF_PACKED) } else { (2, FF_SIGNED_INT | FF_PACKED | FF_NON_INTERLEAVED) };
        Asbd { rate, format_id: F_LPCM, flags, bytes_per_packet: bpf, frames_per_packet: 1, bytes_per_frame: bpf, channels, bits: 16, reserved: 0 }
    }
    pub fn is_pcm(&self) -> bool {
        self.format_id == F_LPCM
    }
    pub fn non_interleaved(&self) -> bool {
        self.flags & FF_NON_INTERLEAVED != 0
    }
    /// Number of AudioBuffers an AudioBufferList for this format needs.
    pub fn n_buffers(&self) -> u32 {
        if self.non_interleaved() { self.channels.max(1) } else { 1 }
    }
}

/// AudioBuffer (16 bytes).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct AudioBuffer {
    pub channels: u32,
    pub size: u32,
    pub data: *mut u8,
}

/// AudioBufferList header; `buffers` follow at offset 8.
#[repr(C)]
pub struct AudioBufferList {
    pub n: u32,
    pub pad: u32,
    pub first: AudioBuffer,
}

impl AudioBufferList {
    pub unsafe fn buffers<'a>(p: *const AudioBufferList) -> &'a mut [AudioBuffer] {
        if p.is_null() {
            return &mut [];
        }
        let n = (*p).n as usize;
        std::slice::from_raw_parts_mut((p as *mut u8).add(8) as *mut AudioBuffer, n.min(64))
    }
}

/// Owned AudioBufferList with its storage; used for scratch render buffers.
pub struct OwnedAbl {
    raw: Vec<u64>,
    bufs: Vec<Vec<u8>>,
}

impl OwnedAbl {
    pub fn new(n_buffers: u32, channels_per_buffer: u32, bytes_each: usize) -> OwnedAbl {
        let n = n_buffers.max(1) as usize;
        let mut raw = vec![0u64; 1 + 2 * n];
        let mut bufs = vec![vec![0u8; bytes_each.max(16)]; n];
        raw[0] = n as u64;
        for (i, b) in bufs.iter_mut().enumerate() {
            let base = 1 + 2 * i;
            raw[base] = (channels_per_buffer as u64) | ((bytes_each as u64) << 32);
            raw[base + 1] = b.as_mut_ptr() as u64;
        }
        OwnedAbl { raw, bufs }
    }
    pub fn as_ptr(&mut self) -> *mut AudioBufferList {
        self.raw.as_mut_ptr() as *mut AudioBufferList
    }
    pub fn reset_sizes(&mut self, bytes_each: usize, channels_per_buffer: u32) {
        let n = self.bufs.len();
        for i in 0..n {
            if self.bufs[i].len() < bytes_each {
                self.bufs[i].resize(bytes_each, 0);
            }
            let base = 1 + 2 * i;
            self.raw[base] = (channels_per_buffer as u64) | ((bytes_each as u64) << 32);
            self.raw[base + 1] = self.bufs[i].as_mut_ptr() as u64;
        }
    }
}

/// AudioTimeStamp (64 bytes).
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct AudioTimeStamp {
    pub sample_time: f64,
    pub host_time: u64,
    pub rate_scalar: f64,
    pub word_clock: u64,
    pub smpte: [u8; 24],
    pub flags: u32,
    pub reserved: u32,
}
pub const TS_SAMPLE_TIME_VALID: u32 = 1;
pub const TS_HOST_TIME_VALID: u32 = 2;
pub const TS_RATE_SCALAR_VALID: u32 = 4;

impl AudioTimeStamp {
    pub fn now(sample_time: f64) -> AudioTimeStamp {
        AudioTimeStamp { sample_time, host_time: super::backend::host_time_ns(), rate_scalar: 1.0, flags: TS_SAMPLE_TIME_VALID | TS_HOST_TIME_VALID | TS_RATE_SCALAR_VALID, ..Default::default() }
    }
}

/// AudioStreamPacketDescription (16 bytes).
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct PacketDesc {
    pub start_offset: i64,
    pub variable_frames: u32,
    pub data_byte_size: u32,
}

/// AudioValueRange (16 bytes).
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct ValueRange {
    pub min: f64,
    pub max: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct PropAddr {
    pub selector: u32,
    pub scope: u32,
    pub element: u32,
}

pub fn bytes_of<T: Copy>(v: &T) -> Vec<u8> {
    unsafe { std::slice::from_raw_parts(v as *const T as *const u8, std::mem::size_of::<T>()) }.to_vec()
}

pub fn read_struct<T: Copy>(p: *const u8, len: usize) -> Option<T> {
    if p.is_null() || len < std::mem::size_of::<T>() {
        return None;
    }
    Some(unsafe { (p as *const T).read_unaligned() })
}

pub fn u32_bytes(v: u32) -> Vec<u8> {
    v.to_ne_bytes().to_vec()
}
pub fn f64_bytes(v: f64) -> Vec<u8> {
    v.to_ne_bytes().to_vec()
}
pub fn f32_bytes(v: f32) -> Vec<u8> {
    v.to_ne_bytes().to_vec()
}
