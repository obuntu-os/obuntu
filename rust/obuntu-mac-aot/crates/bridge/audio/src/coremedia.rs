//! CoreMedia (`CMBlockBuffer` and `CMSampleBuffer`) C ABI backed by real contiguous heap buffers.

use std::collections::HashMap;
use std::ffi::{c_char, c_void};

const CM_BLOCK_BUFFER_MAGIC: u64 = 0x434d_424c_4b42_5546; // "CMBLKBUF"
const CM_SAMPLE_BUFFER_MAGIC: u64 = 0x434d_534d_5042_5546; // "CMSMPBUF"

pub const K_CM_BLOCK_BUFFER_NO_ERR: i32 = 0;
pub const K_CM_BLOCK_BUFFER_BAD_LENGTH_PARAMETER_ERR: i32 = -12701;
pub const K_CM_BLOCK_BUFFER_BAD_OFFSET_PARAMETER_ERR: i32 = -12702;
pub const K_CM_BLOCK_BUFFER_BAD_POINTER_PARAMETER_ERR: i32 = -12703;

/// Real heap-backed CoreMedia block buffer.
pub struct CMBlockBuffer {
    magic: u64,
    data: Vec<u8>,
}

impl CMBlockBuffer {
    pub fn from_bytes(bytes: Vec<u8>) -> *mut c_void {
        Box::into_raw(Box::new(Self {
            magic: CM_BLOCK_BUFFER_MAGIC,
            data: bytes,
        })) as *mut c_void
    }

    fn from_ptr<'a>(ptr: *mut c_void) -> Option<&'a mut Self> {
        if ptr.is_null() {
            return None;
        }
        let buf = unsafe { &mut *(ptr as *mut Self) };
        if buf.magic == CM_BLOCK_BUFFER_MAGIC {
            Some(buf)
        } else {
            None
        }
    }
}

/// CoreMedia sample buffer wrapping an optional `CMBlockBuffer`.
pub struct CMSampleBuffer {
    magic: u64,
    data_buffer: *mut c_void,
    total_sample_size: usize,
    num_samples: isize,
}

impl CMSampleBuffer {
    pub fn new(data_buffer: *mut c_void, total_sample_size: usize, num_samples: isize) -> *mut c_void {
        Box::into_raw(Box::new(Self {
            magic: CM_SAMPLE_BUFFER_MAGIC,
            data_buffer,
            total_sample_size,
            num_samples,
        })) as *mut c_void
    }

    fn from_ptr<'a>(ptr: *mut c_void) -> Option<&'a Self> {
        if ptr.is_null() {
            return None;
        }
        let sb = unsafe { &*(ptr as *const Self) };
        if sb.magic == CM_SAMPLE_BUFFER_MAGIC {
            Some(sb)
        } else {
            None
        }
    }
}

pub extern "C" fn cm_block_buffer_create_with_memory_block(
    _structure_allocator: *const c_void,
    memory_block: *mut c_void,
    block_length: usize,
    _block_allocator: *const c_void,
    _custom_block_source: *const c_void,
    offset_to_data: usize,
    data_length: usize,
    _flags: u32,
    block_buffer_out: *mut *mut c_void,
) -> i32 {
    if block_buffer_out.is_null() {
        return K_CM_BLOCK_BUFFER_BAD_POINTER_PARAMETER_ERR;
    }
    let effective_len = if data_length > 0 {
        data_length
    } else {
        block_length.saturating_sub(offset_to_data)
    };
    let bytes = if !memory_block.is_null() && effective_len > 0 {
        if block_length > 0 && offset_to_data.saturating_add(effective_len) > block_length {
            return K_CM_BLOCK_BUFFER_BAD_LENGTH_PARAMETER_ERR;
        }
        let src = unsafe {
            std::slice::from_raw_parts((memory_block as *const u8).add(offset_to_data), effective_len)
        };
        src.to_vec()
    } else {
        vec![0u8; effective_len]
    };
    unsafe {
        *block_buffer_out = CMBlockBuffer::from_bytes(bytes);
    }
    K_CM_BLOCK_BUFFER_NO_ERR
}

pub extern "C" fn cm_block_buffer_create_contiguous(
    _structure_allocator: *const c_void,
    source_buffer: *mut c_void,
    _block_allocator: *const c_void,
    _custom_block_source: *const c_void,
    offset_to_data: usize,
    data_length: usize,
    _flags: u32,
    block_buffer_out: *mut *mut c_void,
) -> i32 {
    if block_buffer_out.is_null() {
        return K_CM_BLOCK_BUFFER_BAD_POINTER_PARAMETER_ERR;
    }
    let bytes = if let Some(src) = CMBlockBuffer::from_ptr(source_buffer) {
        if offset_to_data > src.data.len() {
            return K_CM_BLOCK_BUFFER_BAD_OFFSET_PARAMETER_ERR;
        }
        let avail = src.data.len() - offset_to_data;
        let len = if data_length == 0 { avail } else { data_length };
        if len > avail {
            return K_CM_BLOCK_BUFFER_BAD_LENGTH_PARAMETER_ERR;
        }
        src.data[offset_to_data..offset_to_data + len].to_vec()
    } else {
        vec![0u8; data_length]
    };
    unsafe {
        *block_buffer_out = CMBlockBuffer::from_bytes(bytes);
    }
    K_CM_BLOCK_BUFFER_NO_ERR
}

pub extern "C" fn cm_block_buffer_get_data_length(the_buffer: *mut c_void) -> usize {
    CMBlockBuffer::from_ptr(the_buffer).map(|b| b.data.len()).unwrap_or(0)
}

pub extern "C" fn cm_block_buffer_get_data_pointer(
    the_buffer: *mut c_void,
    offset: usize,
    length_at_offset_out: *mut usize,
    total_length_out: *mut usize,
    data_pointer_out: *mut *mut c_char,
) -> i32 {
    let Some(buf) = CMBlockBuffer::from_ptr(the_buffer) else {
        return K_CM_BLOCK_BUFFER_BAD_POINTER_PARAMETER_ERR;
    };
    if offset > buf.data.len() {
        return K_CM_BLOCK_BUFFER_BAD_OFFSET_PARAMETER_ERR;
    }
    let total = buf.data.len();
    let at_offset = total - offset;
    if !length_at_offset_out.is_null() {
        unsafe { *length_at_offset_out = at_offset; }
    }
    if !total_length_out.is_null() {
        unsafe { *total_length_out = total; }
    }
    if !data_pointer_out.is_null() {
        let ptr = if total == 0 {
            std::ptr::null_mut()
        } else {
            unsafe { buf.data.as_mut_ptr().add(offset) as *mut c_char }
        };
        unsafe { *data_pointer_out = ptr; }
    }
    K_CM_BLOCK_BUFFER_NO_ERR
}

pub extern "C" fn cm_block_buffer_is_range_contiguous(
    the_buffer: *mut c_void,
    offset: usize,
    length: usize,
) -> u8 {
    let Some(buf) = CMBlockBuffer::from_ptr(the_buffer) else {
        return 0;
    };
    let ok = offset
        .checked_add(length)
        .map(|end| end <= buf.data.len())
        .unwrap_or(false);
    u8::from(ok)
}

pub extern "C" fn cm_block_buffer_copy_data_bytes(
    the_source_buffer: *mut c_void,
    offset_to_data: usize,
    data_length: usize,
    destination: *mut c_void,
) -> i32 {
    if destination.is_null() {
        return K_CM_BLOCK_BUFFER_BAD_POINTER_PARAMETER_ERR;
    }
    let Some(buf) = CMBlockBuffer::from_ptr(the_source_buffer) else {
        return K_CM_BLOCK_BUFFER_BAD_POINTER_PARAMETER_ERR;
    };
    let Some(end) = offset_to_data.checked_add(data_length) else {
        return K_CM_BLOCK_BUFFER_BAD_LENGTH_PARAMETER_ERR;
    };
    if end > buf.data.len() {
        return K_CM_BLOCK_BUFFER_BAD_LENGTH_PARAMETER_ERR;
    }
    if data_length > 0 {
        unsafe {
            std::ptr::copy_nonoverlapping(
                buf.data.as_ptr().add(offset_to_data),
                destination as *mut u8,
                data_length,
            );
        }
    }
    K_CM_BLOCK_BUFFER_NO_ERR
}

pub extern "C" fn cm_sample_buffer_get_data_buffer(sbuf: *mut c_void) -> *mut c_void {
    CMSampleBuffer::from_ptr(sbuf)
        .map(|sb| sb.data_buffer)
        .unwrap_or(std::ptr::null_mut())
}

pub extern "C" fn cm_sample_buffer_get_total_sample_size(sbuf: *mut c_void) -> usize {
    let Some(sb) = CMSampleBuffer::from_ptr(sbuf) else {
        return 0;
    };
    if sb.total_sample_size > 0 {
        sb.total_sample_size
    } else {
        cm_block_buffer_get_data_length(sb.data_buffer)
    }
}

pub extern "C" fn cm_sample_buffer_get_num_samples(sbuf: *mut c_void) -> isize {
    CMSampleBuffer::from_ptr(sbuf).map(|sb| sb.num_samples).unwrap_or(0)
}

pub fn register_coremedia_symbols(syms: &mut HashMap<&'static str, usize>) {
    let entries: [(&'static str, usize); 9] = [
        ("_CMBlockBufferCreateWithMemoryBlock", cm_block_buffer_create_with_memory_block as *const () as usize),
        ("_CMBlockBufferCreateContiguous", cm_block_buffer_create_contiguous as *const () as usize),
        ("_CMBlockBufferGetDataLength", cm_block_buffer_get_data_length as *const () as usize),
        ("_CMBlockBufferGetDataPointer", cm_block_buffer_get_data_pointer as *const () as usize),
        ("_CMBlockBufferIsRangeContiguous", cm_block_buffer_is_range_contiguous as *const () as usize),
        ("_CMBlockBufferCopyDataBytes", cm_block_buffer_copy_data_bytes as *const () as usize),
        ("_CMSampleBufferGetDataBuffer", cm_sample_buffer_get_data_buffer as *const () as usize),
        ("_CMSampleBufferGetTotalSampleSize", cm_sample_buffer_get_total_sample_size as *const () as usize),
        ("_CMSampleBufferGetNumSamples", cm_sample_buffer_get_num_samples as *const () as usize),
    ];
    for (k, v) in entries {
        syms.insert(k, v);
    }
}
