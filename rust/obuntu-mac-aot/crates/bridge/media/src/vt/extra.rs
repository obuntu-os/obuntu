//! Additional CoreMedia & VideoToolbox symbols (`CMMemoryPool*`, `VTCreateCGImageFromCVPixelBuffer`,
//! `VTPixelRotationSession*`, `VTMultiPassStorage*`, `VTCompressionSession{Begin,End,GetTimeRangesForNext}Pass`).

use crate::cv;
use crate::obj::{self, Kind};
use crate::time::CMTimeRange;
use obuntu_abi_darwin::cf_extra::K_CF_ALLOCATOR_DEFAULT;
use obuntu_bridge_audio::cf::CFTypeRef;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};

// --- CMMemoryPool ---

struct MemoryPool {
    invalidated: bool,
}

pub unsafe extern "C" fn CMMemoryPoolCreate(_options: CFTypeRef) -> CFTypeRef {
    obj::new(Kind::MemoryPool, Mutex::new(MemoryPool { invalidated: false }))
}

pub unsafe extern "C" fn CMMemoryPoolGetAllocator(_pool: CFTypeRef) -> CFTypeRef {
    K_CF_ALLOCATOR_DEFAULT.0
}

pub unsafe extern "C" fn CMMemoryPoolInvalidate(pool: CFTypeRef) {
    if let Some(p) = obj::get::<Mutex<MemoryPool>>(pool) {
        p.lock().unwrap().invalidated = true;
    }
}

// --- VTCreateCGImageFromCVPixelBuffer ---

pub unsafe extern "C" fn VTCreateCGImageFromCVPixelBuffer(
    pixel_buffer: CFTypeRef,
    _options: CFTypeRef,
    image_out: *mut *mut c_void,
) -> i32 {
    if pixel_buffer.is_null() || image_out.is_null() {
        return -12902; // kVTParameterErr
    }
    *image_out = std::ptr::null_mut();
    let w = cv::width(pixel_buffer);
    let h = cv::height(pixel_buffer);
    if w == 0 || h == 0 {
        return -12902;
    }
    if !cv::lock_base(pixel_buffer, false) {
        return -12902;
    }
    let fmt = cv::pixel_format(pixel_buffer);
    let base = cv::base(pixel_buffer, 0);
    let bpr = cv::bytes_per_row(pixel_buffer, 0);
    let mut rgba = vec![0u8; w * h * 4];
    if !base.is_null() && bpr >= w * 4 {
        for y in 0..h {
            let src = std::slice::from_raw_parts(base.add(y * bpr), w * 4);
            let dst = &mut rgba[y * w * 4..(y + 1) * w * 4];
            match fmt {
                0x42475241 /* BGRA */ => {
                    for (s, d) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
                        d[0] = s[2];
                        d[1] = s[1];
                        d[2] = s[0];
                        d[3] = s[3];
                    }
                }
                0x00000020 /* 32ARGB */ => {
                    for (s, d) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
                        d[0] = s[1];
                        d[1] = s[2];
                        d[2] = s[3];
                        d[3] = s[0];
                    }
                }
                _ => dst.copy_from_slice(src),
            }
        }
    }
    cv::unlock_base(pixel_buffer, false);
    let img = obuntu_bridge_cg::CGImage { width: w as u32, height: h as u32, rgba };
    *image_out = obuntu_abi_darwin::counted::own(img) as *mut c_void;
    0
}

// --- VTPixelRotationSession ---

struct RotationSession {
    degrees: i32,
    invalidated: bool,
}

pub unsafe extern "C" fn VTPixelRotationSessionCreate(
    _allocator: CFTypeRef,
    session_out: *mut CFTypeRef,
) -> i32 {
    if session_out.is_null() {
        return -12902;
    }
    *session_out = obj::new(Kind::PixelRotationSession, Mutex::new(RotationSession { degrees: 0, invalidated: false }));
    0
}

pub unsafe extern "C" fn VTPixelRotationSessionInvalidate(session: CFTypeRef) {
    if let Some(s) = obj::get::<Mutex<RotationSession>>(session) {
        s.lock().unwrap().invalidated = true;
    }
}

pub unsafe extern "C" fn VTPixelRotationSessionRotateImage(
    session: CFTypeRef,
    src_buf: CFTypeRef,
    dst_buf: CFTypeRef,
) -> i32 {
    let Some(s) = obj::get::<Mutex<RotationSession>>(session) else {
        return -12902;
    };
    let (deg, inv) = {
        let g = s.lock().unwrap();
        (g.degrees, g.invalidated)
    };
    if inv || src_buf.is_null() || dst_buf.is_null() {
        return -12902;
    }
    let sw = cv::width(src_buf);
    let sh = cv::height(src_buf);
    let dw = cv::width(dst_buf);
    let dh = cv::height(dst_buf);
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 {
        return -12902;
    }
    if !cv::lock_base(src_buf, false) {
        return -12902;
    }
    if !cv::lock_base(dst_buf, true) {
        cv::unlock_base(src_buf, false);
        return -12902;
    }
    let sb = cv::base(src_buf, 0);
    let db = cv::base(dst_buf, 0);
    let sbpr = cv::bytes_per_row(src_buf, 0);
    let dbpr = cv::bytes_per_row(dst_buf, 0);
    if !sb.is_null() && !db.is_null() {
        for y in 0..sh {
            for x in 0..sw {
                let (dx, dy) = match deg.rem_euclid(360) {
                    90 => (sh - 1 - y, x),
                    180 => (sw - 1 - x, sh - 1 - y),
                    270 => (y, sw - 1 - x),
                    _ => (x, y),
                };
                if dx < dw && dy < dh {
                    std::ptr::copy_nonoverlapping(sb.add(y * sbpr + x * 4), db.add(dy * dbpr + dx * 4), 4);
                }
            }
        }
    }
    cv::unlock_base(dst_buf, true);
    cv::unlock_base(src_buf, false);
    0
}

// --- VTMultiPassStorage & Compression multipass ---

struct MultiPassStorage {
    closed: bool,
}

static PASS_COUNT: OnceLock<Mutex<HashMap<usize, u32>>> = OnceLock::new();

fn pass_count() -> &'static Mutex<HashMap<usize, u32>> {
    PASS_COUNT.get_or_init(|| Mutex::new(HashMap::new()))
}

pub unsafe extern "C" fn VTMultiPassStorageCreate(
    _allocator: CFTypeRef,
    _file_url: CFTypeRef,
    _time_range: CMTimeRange,
    _options: CFTypeRef,
    storage_out: *mut CFTypeRef,
) -> i32 {
    if storage_out.is_null() {
        return -12902;
    }
    *storage_out = obj::new(Kind::MultiPassStorage, Mutex::new(MultiPassStorage { closed: false }));
    0
}

pub unsafe extern "C" fn VTMultiPassStorageClose(storage: CFTypeRef) -> i32 {
    if let Some(s) = obj::get::<Mutex<MultiPassStorage>>(storage) {
        s.lock().unwrap().closed = true;
        return 0;
    }
    -12902
}

pub unsafe extern "C" fn VTCompressionSessionBeginPass(
    session: CFTypeRef,
    _flags: u32,
    _reserved: *mut u32,
) -> i32 {
    if session.is_null() {
        return -12902;
    }
    *pass_count().lock().unwrap().entry(session as usize).or_insert(0) += 1;
    0
}

pub unsafe extern "C" fn VTCompressionSessionEndPass(
    session: CFTypeRef,
    further_passes_requested_out: *mut u8,
    _reserved: *mut u32,
) -> i32 {
    if session.is_null() {
        return -12902;
    }
    if !further_passes_requested_out.is_null() {
        *further_passes_requested_out = 0; // Single pass complete.
    }
    0
}

pub unsafe extern "C" fn VTCompressionSessionGetTimeRangesForNextPass(
    session: CFTypeRef,
    time_range_count_out: *mut isize,
    time_range_array_out: *mut *const c_void,
) -> i32 {
    if session.is_null() {
        return -12902;
    }
    if !time_range_count_out.is_null() {
        *time_range_count_out = 0;
    }
    if !time_range_array_out.is_null() {
        *time_range_array_out = std::ptr::null();
    }
    0
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    for (name, addr) in [
        ("_CMMemoryPoolCreate", CMMemoryPoolCreate as *const () as usize),
        ("_CMMemoryPoolGetAllocator", CMMemoryPoolGetAllocator as *const () as usize),
        ("_CMMemoryPoolInvalidate", CMMemoryPoolInvalidate as *const () as usize),
        ("_VTCreateCGImageFromCVPixelBuffer", VTCreateCGImageFromCVPixelBuffer as *const () as usize),
        ("_VTPixelRotationSessionCreate", VTPixelRotationSessionCreate as *const () as usize),
        ("_VTPixelRotationSessionInvalidate", VTPixelRotationSessionInvalidate as *const () as usize),
        ("_VTPixelRotationSessionRotateImage", VTPixelRotationSessionRotateImage as *const () as usize),
        ("_VTMultiPassStorageCreate", VTMultiPassStorageCreate as *const () as usize),
        ("_VTMultiPassStorageClose", VTMultiPassStorageClose as *const () as usize),
        ("_VTCompressionSessionBeginPass", VTCompressionSessionBeginPass as *const () as usize),
        ("_VTCompressionSessionEndPass", VTCompressionSessionEndPass as *const () as usize),
        ("_VTCompressionSessionGetTimeRangesForNextPass", VTCompressionSessionGetTimeRangesForNextPass as *const () as usize),
    ] {
        syms.insert(name, addr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_pool_multipass_and_rotation_session_work() {
        unsafe {
            let pool = CMMemoryPoolCreate(std::ptr::null());
            assert!(!pool.is_null());
            assert_eq!(CMMemoryPoolGetAllocator(pool), K_CF_ALLOCATOR_DEFAULT.0);
            CMMemoryPoolInvalidate(pool);

            let mut rot = std::ptr::null();
            assert_eq!(VTPixelRotationSessionCreate(std::ptr::null(), &mut rot), 0);
            assert!(!rot.is_null());
            VTPixelRotationSessionInvalidate(rot);

            let mut store = std::ptr::null();
            let range = CMTimeRange { start: crate::time::ZERO, duration: crate::time::ZERO };
            assert_eq!(VTMultiPassStorageCreate(std::ptr::null(), std::ptr::null(), range, std::ptr::null(), &mut store), 0);
            assert_eq!(VTMultiPassStorageClose(store), 0);

            let fake_sess = 0x1000usize as CFTypeRef;
            assert_eq!(VTCompressionSessionBeginPass(fake_sess, 0, std::ptr::null_mut()), 0);
            let mut more = 1u8;
            assert_eq!(VTCompressionSessionEndPass(fake_sess, &mut more, std::ptr::null_mut()), 0);
            assert_eq!(more, 0);
        }
    }
}
