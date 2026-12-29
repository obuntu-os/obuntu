//! vImage buffers and ARGB8888 fill, box convolution and histogram.

use std::ffi::c_void;

/// `vImage_Buffer`.
#[repr(C)]
pub struct Buffer {
    pub data: *mut c_void,
    pub height: usize,
    pub width: usize,
    pub row_bytes: usize,
}

pub type VImageError = isize;
pub const NO_ERROR: VImageError = 0;
pub const INVALID_KERNEL_SIZE: VImageError = -21767;
pub const INVALID_EDGE_STYLE: VImageError = -21768;
pub const MEMORY_ALLOCATION_ERROR: VImageError = -21771;
pub const NULL_POINTER_ARGUMENT: VImageError = -21772;
pub const INVALID_PARAMETER: VImageError = -21773;

pub const LEAVE_ALPHA_UNCHANGED: u32 = 1;
pub const COPY_IN_PLACE: u32 = 2;
pub const BACKGROUND_COLOR_FILL: u32 = 4;
pub const EDGE_EXTEND: u32 = 8;
pub const TRUNCATE_KERNEL: u32 = 64;
pub const GET_TEMP_BUFFER_SIZE: u32 = 128;
pub const NO_ALLOCATE: u32 = 512;

/// Row alignment used for buffers this library allocates.
const ROW_ALIGN: usize = 64;

/// `vImageBuffer_Init(buf, height, width, pixelBits, flags)`.
pub extern "C" fn vimage_buffer_init(buf: *mut Buffer, height: usize, width: usize, pixel_bits: u32, flags: u32) -> VImageError {
    extern "C" {
        fn posix_memalign(out: *mut *mut c_void, align: usize, size: usize) -> i32;
    }
    let Some(b) = (unsafe { buf.as_mut() }) else { return NULL_POINTER_ARGUMENT };
    if pixel_bits == 0 || height == 0 || width == 0 {
        return INVALID_PARAMETER;
    }
    let Some(bits) = width.checked_mul(pixel_bits as usize) else {
        return MEMORY_ALLOCATION_ERROR;
    };
    let min_row = bits.div_ceil(8);
    let Some(row_bytes) = min_row.checked_next_multiple_of(ROW_ALIGN) else {
        return MEMORY_ALLOCATION_ERROR;
    };
    let Some(total_bytes) = row_bytes.checked_mul(height) else {
        return MEMORY_ALLOCATION_ERROR;
    };
    if total_bytes > isize::MAX as usize {
        return MEMORY_ALLOCATION_ERROR;
    }
    if flags & NO_ALLOCATE != 0 {
        b.height = height;
        b.width = width;
        b.row_bytes = row_bytes;
        return ROW_ALIGN as VImageError;
    }
    let mut data = std::ptr::null_mut();
    if unsafe { posix_memalign(&mut data, ROW_ALIGN, total_bytes) } != 0 {
        return MEMORY_ALLOCATION_ERROR;
    }
    b.data = data;
    b.height = height;
    b.width = width;
    b.row_bytes = row_bytes;
    NO_ERROR
}

fn pixel(b: &Buffer, x: usize, y: usize) -> *mut [u8; 4] {
    unsafe { (b.data as *mut u8).add(y * b.row_bytes + x * 4) as *mut [u8; 4] }
}

/// `vImageBufferFill_ARGB8888(dest, color, flags)`.
pub extern "C" fn vimage_buffer_fill_argb8888(dest: *const Buffer, color: *const u8, _flags: u32) -> VImageError {
    let (Some(d), false) = (unsafe { dest.as_ref() }, color.is_null()) else { return NULL_POINTER_ARGUMENT };
    let c = unsafe { *(color as *const [u8; 4]) };
    for y in 0..d.height {
        for x in 0..d.width {
            unsafe { *pixel(d, x, y) = c };
        }
    }
    NO_ERROR
}

/// `vImageBoxConvolve_ARGB8888(src, dest, temp, roiX, roiY, kh, kw, background, flags)`.
#[allow(clippy::too_many_arguments)]
pub extern "C" fn vimage_box_convolve_argb8888(
    src: *const Buffer, dest: *const Buffer, _temp: *mut c_void, roi_x: usize, roi_y: usize,
    kh: u32, kw: u32, background: *const u8, flags: u32,
) -> VImageError {
    if flags & GET_TEMP_BUFFER_SIZE != 0 {
        return 0; // this implementation needs no temporary buffer
    }
    let (Some(s), Some(d)) = (unsafe { src.as_ref() }, unsafe { dest.as_ref() }) else { return NULL_POINTER_ARGUMENT };
    if kh % 2 == 0 || kw % 2 == 0 {
        return INVALID_KERNEL_SIZE;
    }
    let edge = flags & (COPY_IN_PLACE | BACKGROUND_COLOR_FILL | EDGE_EXTEND | TRUNCATE_KERNEL);
    if edge.count_ones() != 1 || (edge == BACKGROUND_COLOR_FILL && background.is_null()) {
        return INVALID_EDGE_STYLE;
    }
    let bg = if background.is_null() { [0u8; 4] } else { unsafe { *(background as *const [u8; 4]) } };
    let (rh, rw) = ((kh / 2) as isize, (kw / 2) as isize);
    let (sw, sh) = (s.width as isize, s.height as isize);
    let mut out = vec![[0u8; 4]; d.width * d.height];
    for y in 0..d.height {
        for x in 0..d.width {
            let (cx, cy) = ((x + roi_x) as isize, (y + roi_y) as isize);
            let inside = cx - rw >= 0 && cy - rh >= 0 && cx + rw < sw && cy + rh < sh;
            let center = if cx < sw && cy < sh { unsafe { *pixel(s, cx as usize, cy as usize) } } else { bg };
            let result = if edge == COPY_IN_PLACE && !inside {
                center
            } else {
                let (mut sum, mut n) = ([0u32; 4], 0u32);
                for ky in -rh..=rh {
                    for kx in -rw..=rw {
                        let (px, py) = (cx + kx, cy + ky);
                        let in_bounds = px >= 0 && py >= 0 && px < sw && py < sh;
                        let v = match (in_bounds, edge) {
                            (true, _) => unsafe { *pixel(s, px as usize, py as usize) },
                            (false, EDGE_EXTEND) => unsafe { *pixel(s, px.clamp(0, sw - 1) as usize, py.clamp(0, sh - 1) as usize) },
                            (false, BACKGROUND_COLOR_FILL) => bg,
                            _ => continue, // TRUNCATE_KERNEL: average only what exists
                        };
                        for c in 0..4 {
                            sum[c] += v[c] as u32;
                        }
                        n += 1;
                    }
                }
                let mut p = [0u8; 4];
                for c in 0..4 {
                    p[c] = if n == 0 { 0 } else { ((sum[c] + n / 2) / n) as u8 };
                }
                p
            };
            out[y * d.width + x] = if flags & LEAVE_ALPHA_UNCHANGED != 0 { [center[0], result[1], result[2], result[3]] } else { result };
        }
    }
    for y in 0..d.height {
        for x in 0..d.width {
            unsafe { *pixel(d, x, y) = out[y * d.width + x] };
        }
    }
    NO_ERROR
}

/// `vImageHistogramCalculation_ARGB8888(src, histogram[4], flags)`: 256 bins per channel.
pub extern "C" fn vimage_histogram_calculation_argb8888(src: *const Buffer, histogram: *const *mut usize, _flags: u32) -> VImageError {
    let (Some(s), false) = (unsafe { src.as_ref() }, histogram.is_null()) else { return NULL_POINTER_ARGUMENT };
    let bins: Vec<&mut [usize]> = (0..4).map(|c| unsafe { std::slice::from_raw_parts_mut(*histogram.add(c), 256) }).collect();
    let mut bins = bins;
    bins.iter_mut().for_each(|b| b.fill(0));
    for y in 0..s.height {
        for x in 0..s.width {
            let p = unsafe { *pixel(s, x, y) };
            for c in 0..4 {
                bins[c][p[c] as usize] += 1;
            }
        }
    }
    NO_ERROR
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new_buf(w: usize, h: usize) -> Buffer {
        let mut b = Buffer { data: std::ptr::null_mut(), height: 0, width: 0, row_bytes: 0 };
        assert_eq!(vimage_buffer_init(&mut b, h, w, 32, 0), NO_ERROR);
        assert!(b.row_bytes >= w * 4 && b.row_bytes % ROW_ALIGN == 0);
        b
    }

    #[test]
    fn fill_blur_edges_and_histogram() {
        let src = new_buf(3, 3);
        vimage_buffer_fill_argb8888(&src, [255, 0, 0, 0].as_ptr(), 0);
        unsafe { *pixel(&src, 1, 1) = [255, 90, 90, 90] };
        let dst = new_buf(3, 3);
        assert_eq!(vimage_box_convolve_argb8888(&src, &dst, std::ptr::null_mut(), 0, 0, 3, 3, std::ptr::null(), EDGE_EXTEND), NO_ERROR);
        assert_eq!(unsafe { *pixel(&dst, 1, 1) }, [255, 10, 10, 10]);
        assert_eq!(vimage_box_convolve_argb8888(&src, &dst, std::ptr::null_mut(), 0, 0, 3, 3, std::ptr::null(), TRUNCATE_KERNEL), NO_ERROR);
        assert_eq!(unsafe { *pixel(&dst, 0, 0) }, [255, 23, 23, 23]); // 90 / 4, rounded
        assert_eq!(vimage_box_convolve_argb8888(&src, &dst, std::ptr::null_mut(), 0, 0, 2, 3, std::ptr::null(), EDGE_EXTEND), INVALID_KERNEL_SIZE);
        assert_eq!(vimage_box_convolve_argb8888(&src, &dst, std::ptr::null_mut(), 0, 0, 3, 3, std::ptr::null(), 0), INVALID_EDGE_STYLE);
        let mut h = vec![vec![0usize; 256]; 4];
        let ptrs: Vec<*mut usize> = h.iter_mut().map(|v| v.as_mut_ptr()).collect();
        vimage_histogram_calculation_argb8888(&src, ptrs.as_ptr(), 0);
        assert_eq!((h[0][255], h[1][0], h[1][90]), (9, 8, 1));
        extern "C" {
            fn free(p: *mut c_void);
        }
        unsafe {
            free(src.data);
            free(dst.data);
        }
    }

    #[test]
    fn buffer_init_rejects_overflow_without_mutating_buffer() {
        let mut b = Buffer { data: std::ptr::null_mut(), height: 7, width: 9, row_bytes: 11 };
        // width * pixel_bits overflow
        assert_eq!(vimage_buffer_init(&mut b, 1, usize::MAX / 2, 32, 0), MEMORY_ALLOCATION_ERROR);
        assert_eq!((b.height, b.width, b.row_bytes), (7, 9, 11));
        assert!(b.data.is_null());
        // row_bytes * height overflow
        assert_eq!(vimage_buffer_init(&mut b, usize::MAX / 4, 64, 32, 0), MEMORY_ALLOCATION_ERROR);
        assert_eq!((b.height, b.width, b.row_bytes), (7, 9, 11));
        assert!(b.data.is_null());
        // row_bytes alignment overflow
        assert_eq!(vimage_buffer_init(&mut b, 1, usize::MAX - 1, 8, NO_ALLOCATE), MEMORY_ALLOCATION_ERROR);
        assert_eq!((b.height, b.width, b.row_bytes), (7, 9, 11));
    }
}
