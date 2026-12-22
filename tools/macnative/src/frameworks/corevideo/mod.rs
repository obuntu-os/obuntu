//! CoreVideo. Pixel buffers sit on an IOSurface (memfd). Display link uses the
//! same refresh clock as Core Animation.

#![allow(non_snake_case, dead_code)]

use crate::frameworks::corefoundation::cf::{self, bridge, CFTypeRef};
use crate::frameworks::coremedia::obj;
use crate::frameworks::iokit::{self, bytes_of};
use crate::frameworks::metal;
use crate::frameworks::objc;
use crate::frameworks::quartzcore::anim;
use std::sync::{Mutex, OnceLock};

const OK: i32 = 0;
const ERR: i32 = -6660;
const BAD: i32 = -6661;

// CF extension type ID slots (CoreMedia/VT/ScreenCapture occupy 192..=202).
const SLOT_PIXEL_BUFFER: u16 = 203;
const SLOT_PIXEL_BUFFER_POOL: u16 = 204;
const SLOT_DISPLAY_LINK: u16 = 205;
const SLOT_METAL_TEX_CACHE: u16 = 206;
const SLOT_METAL_TEX: u16 = 207;

struct Plane {
    surface: CFTypeRef,
    base: *mut u8,
    owned: Vec<u8>,
    bpr: usize,
    width: usize,
    height: usize,
}
unsafe impl Send for Plane {}

struct Pixel {
    format: u32,
    planes: Vec<Plane>,
    attachments: Vec<(String, CFTypeRef)>,
}
unsafe impl Send for Pixel {}
impl Drop for Pixel {
    fn drop(&mut self) {
        for pl in self.planes.drain(..) {
            cf::release(pl.surface);
        }
        for (_, v) in self.attachments.drain(..) {
            cf::release(v);
        }
    }
}

struct Pool {
    width: u32,
    height: u32,
    format: u32,
    bpr: u32,
}

struct Link {
    display: u32,
    running: bool,
}

struct TexCache {
    device: u64,
}

struct MetalTex {
    tex: u64,
    buf: CFTypeRef,
}
unsafe impl Send for MetalTex {}
impl Drop for MetalTex {
    fn drop(&mut self) {
        if !self.buf.is_null() {
            cf::release(self.buf);
            self.buf = std::ptr::null();
        }
        if self.tex != 0 {
            objc::release_object(self.tex);
            self.tex = 0;
        }
    }
}

fn pixel_tid() -> u16 {
    crate::cg_type_id!(SLOT_PIXEL_BUFFER, pixel_destroy, obj::ptr_equal, obj::ptr_hash, pixel_desc)
}
fn pool_tid() -> u16 {
    crate::cg_type_id!(SLOT_PIXEL_BUFFER_POOL, pool_destroy, obj::ptr_equal, obj::ptr_hash, pool_desc)
}
fn link_tid() -> u16 {
    crate::cg_type_id!(SLOT_DISPLAY_LINK, link_destroy, obj::ptr_equal, obj::ptr_hash, link_desc)
}
fn cache_tid() -> u16 {
    crate::cg_type_id!(SLOT_METAL_TEX_CACHE, cache_destroy, obj::ptr_equal, obj::ptr_hash, cache_desc)
}
fn mtex_tid() -> u16 {
    crate::cg_type_id!(SLOT_METAL_TEX, mtex_destroy, obj::ptr_equal, obj::ptr_hash, mtex_desc)
}

fn pixel_desc(p: CFTypeRef) -> String { format!("<CVPixelBuffer {:p}>", p) }
fn pool_desc(p: CFTypeRef) -> String { format!("<CVPixelBufferPool {:p}>", p) }
fn link_desc(p: CFTypeRef) -> String { format!("<CVDisplayLink {:p}>", p) }
fn cache_desc(p: CFTypeRef) -> String { format!("<CVMetalTextureCache {:p}>", p) }
fn mtex_desc(p: CFTypeRef) -> String { format!("<CVMetalTexture {:p}>", p) }

fn pixel_destroy(p: CFTypeRef) {
    unsafe { obj::free::<Mutex<Pixel>>(p) }
}
fn pool_destroy(p: CFTypeRef) {
    unsafe { obj::free::<Pool>(p) }
}
fn link_destroy(p: CFTypeRef) {
    anim::set_cv_running(p as u64, false);
    anim::set_cv_callback(p as u64, 0, 0);
    unsafe { obj::free::<Mutex<Link>>(p) }
}
fn cache_destroy(p: CFTypeRef) {
    unsafe { obj::free::<TexCache>(p) }
}
fn mtex_destroy(p: CFTypeRef) {
    unsafe { obj::free::<MetalTex>(p) }
}

pub fn resolve(name: &str) -> Option<u64> {
    let n = name.strip_prefix('_').unwrap_or(name);
    lookup(n)
}

fn lookup(n: &str) -> Option<u64> {
    Some(match n {
        "CVPixelBufferCreate" => CVPixelBufferCreate as u64,
        "CVPixelBufferCreateWithBytes" => CVPixelBufferCreateWithBytes as u64,
        "CVPixelBufferCreateWithPlanarBytes" => CVPixelBufferCreateWithPlanarBytes as u64,
        "CVPixelBufferCreateWithIOSurface" => CVPixelBufferCreateWithIOSurface as u64,
        "CVPixelBufferGetBaseAddress" => CVPixelBufferGetBaseAddress as u64,
        "CVPixelBufferGetBaseAddressOfPlane" => CVPixelBufferGetBaseAddressOfPlane as u64,
        "CVPixelBufferGetBytesPerRow" => CVPixelBufferGetBytesPerRow as u64,
        "CVPixelBufferGetBytesPerRowOfPlane" => CVPixelBufferGetBytesPerRowOfPlane as u64,
        "CVPixelBufferGetWidth" => CVPixelBufferGetWidth as u64,
        "CVPixelBufferGetHeight" => CVPixelBufferGetHeight as u64,
        "CVPixelBufferGetWidthOfPlane" => CVPixelBufferGetWidthOfPlane as u64,
        "CVPixelBufferGetHeightOfPlane" => CVPixelBufferGetHeightOfPlane as u64,
        "CVPixelBufferGetDataSize" => CVPixelBufferGetDataSize as u64,
        "CVPixelBufferGetPixelFormatType" => CVPixelBufferGetPixelFormatType as u64,
        "CVPixelBufferGetPlaneCount" => CVPixelBufferGetPlaneCount as u64,
        "CVPixelBufferGetTypeID" => CVPixelBufferGetTypeID as u64,
        "CVPixelBufferIsPlanar" => CVPixelBufferIsPlanar as u64,
        "CVPixelBufferLockBaseAddress" => CVPixelBufferLockBaseAddress as u64,
        "CVPixelBufferUnlockBaseAddress" => CVPixelBufferUnlockBaseAddress as u64,
        "CVPixelBufferGetIOSurface" => CVPixelBufferGetIOSurface as u64,
        "CVPixelBufferPoolCreate" => CVPixelBufferPoolCreate as u64,
        "CVPixelBufferPoolCreatePixelBuffer" => CVPixelBufferPoolCreatePixelBuffer as u64,
        "CVPixelBufferPoolCreatePixelBufferWithAuxAttributes" => CVPixelBufferPoolCreatePixelBuffer as u64,
        "CVPixelBufferPoolFlush" => CVPixelBufferPoolFlush as u64,
        "CVPixelBufferPoolGetPixelBufferAttributes" => CVPixelBufferPoolGetPixelBufferAttributes as u64,
        "CVPixelBufferPoolGetTypeID" => CVPixelBufferPoolGetTypeID as u64,
        "CVPixelBufferPoolRetain" => CVPixelBufferRetain as u64,
        "CVPixelBufferPoolRelease" => CVPixelBufferRelease as u64,
        "CVPixelBufferRelease" => CVPixelBufferRelease as u64,
        "CVPixelBufferRetain" => CVPixelBufferRetain as u64,
        "CVBufferRetain" => CVPixelBufferRetain as u64,
        "CVBufferRelease" => CVPixelBufferRelease as u64,
        "CVBufferSetAttachment" => CVBufferSetAttachment as u64,
        "CVBufferSetAttachments" => CVBufferSetAttachments as u64,
        "CVBufferGetAttachment" => CVBufferGetAttachment as u64,
        "CVBufferCopyAttachment" => CVBufferCopyAttachment as u64,
        "CVBufferCopyAttachments" => CVBufferCopyAttachments as u64,
        "CVBufferHasAttachment" => CVBufferHasAttachment as u64,
        "CVBufferRemoveAttachment" => CVBufferRemoveAttachment as u64,
        "CVImageBufferGetColorSpace" => CVImageBufferGetColorSpace as u64,
        "CVPixelBufferGetExtendedPixels" => CVPixelBufferGetExtendedPixels as u64,
        "CVDisplayLinkCreateWithCGDisplay" => CVDisplayLinkCreateWithCGDisplay as u64,
        "CVDisplayLinkCreateWithActiveCGDisplays" => CVDisplayLinkCreateWithActiveCGDisplays as u64,
        "CVDisplayLinkGetCurrentCGDisplay" => CVDisplayLinkGetCurrentCGDisplay as u64,
        "CVDisplayLinkGetCurrentTime" => CVDisplayLinkGetCurrentTime as u64,
        "CVDisplayLinkGetNominalOutputVideoRefreshPeriod" => CVDisplayLinkGetNominalOutputVideoRefreshPeriod as u64,
        "CVDisplayLinkGetTypeID" => CVDisplayLinkGetTypeID as u64,
        "CVDisplayLinkIsRunning" => CVDisplayLinkIsRunning as u64,
        "CVDisplayLinkRelease" => CVDisplayLinkRelease as u64,
        "CVDisplayLinkRetain" => CVDisplayLinkRetain as u64,
        "CVDisplayLinkSetOutputCallback" => CVDisplayLinkSetOutputCallback as u64,
        "CVDisplayLinkSetOutputHandler" => CVDisplayLinkSetOutputHandler as u64,
        "CVDisplayLinkSetCurrentCGDisplay" => CVDisplayLinkSetCurrentCGDisplay as u64,
        "CVDisplayLinkStart" => CVDisplayLinkStart as u64,
        "CVDisplayLinkStop" => CVDisplayLinkStop as u64,
        "CVMetalTextureCacheCreate" => CVMetalTextureCacheCreate as u64,
        "CVMetalTextureCacheCreateTextureFromImage" => CVMetalTextureCacheCreateTextureFromImage as u64,
        "CVMetalTextureCacheFlush" => CVMetalTextureCacheFlush as u64,
        "CVMetalTextureCacheGetTypeID" => CVMetalTextureCacheGetTypeID as u64,
        "CVMetalTextureGetTexture" => CVMetalTextureGetTexture as u64,
        "CVMetalTextureGetTypeID" => CVMetalTextureGetTypeID as u64,
        "CVPixelFormatDescriptionCreateWithPixelFormatType" => CVPixelFormatDescriptionCreateWithPixelFormatType as u64,
        "CVImageBufferGetCleanRect" => CVImageBufferGetCleanRect as u64,
        "CVIsCompressedPixelFormatAvailable" => CVIsCompressedPixelFormatAvailable as u64,
        _ => return const_sym(n),
    })
}

fn const_sym(n: &str) -> Option<u64> {
    let text = match n {
        "kCVPixelBufferWidthKey" => "Width",
        "kCVPixelBufferHeightKey" => "Height",
        "kCVPixelBufferPixelFormatTypeKey" => "PixelFormatType",
        "kCVPixelBufferBytesPerRowAlignmentKey" => "BytesPerRowAlignment",
        "kCVPixelBufferIOSurfacePropertiesKey" => "IOSurfaceProperties",
        "kCVPixelBufferMetalCompatibilityKey" => "MetalCompatibility",
        "kCVPixelBufferOpenGLCompatibilityKey" => "OpenGLCompatibility",
        "kCVMetalTextureCacheMaximumTextureAgeKey" => "CVMetalTextureCacheMaximumTextureAgeKey",
        "kCVMetalTextureUsage" => "CVMetalTextureUsage",
        "kCVMetalTextureStorageMode" => "CVMetalTextureStorageMode",
        "kCVPixelBufferPoolAllocationThresholdKey" => "AllocationThreshold",
        "kCVPixelBufferPoolMinimumBufferCountKey" => "MinimumBufferCount",
        "kCVPixelBufferPoolMaximumBufferAgeKey" => "MaximumBufferAge",
        "kCVPixelFormatComponentRange" => "ComponentRange",
        "kCVPixelFormatComponentRange_FullRange" => "FullRange",
        "kCVImageBufferCleanApertureKey" => "CVImageBufferCleanAperture",
        "kCVImageBufferCGColorSpaceKey" => "CVImageBufferCGColorSpace",
        "kCVImageBufferCleanApertureWidthKey" => "Width",
        "kCVImageBufferCleanApertureHeightKey" => "Height",
        "kCVImageBufferCleanApertureHorizontalOffsetKey" => "HorizontalOffset",
        "kCVImageBufferCleanApertureVerticalOffsetKey" => "VerticalOffset",
        "kCVImageBufferColorPrimariesKey" => "CVImageBufferColorPrimaries",
        "kCVImageBufferColorPrimaries_ITU_R_709_2" => "ITU_R_709_2",
        "kCVImageBufferColorPrimaries_P3_D65" => "P3_D65",
        "kCVImageBufferColorPrimaries_DCI_P3" => "DCI_P3",
        "kCVImageBufferColorPrimaries_ITU_R_2020" => "ITU_R_2020",
        "kCVImageBufferColorPrimaries_EBU_3213" => "EBU_3213",
        "kCVImageBufferColorPrimaries_SMPTE_C" => "SMPTE_C",
        "kCVImageBufferTransferFunctionKey" => "CVImageBufferTransferFunction",
        "kCVImageBufferTransferFunction_ITU_R_709_2" => "ITU_R_709_2",
        "kCVImageBufferTransferFunction_sRGB" => "IEC_sRGB",
        "kCVImageBufferTransferFunction_Linear" => "Linear",
        "kCVImageBufferTransferFunction_ITU_R_2020" => "ITU_R_2020",
        "kCVImageBufferTransferFunction_ITU_R_2100_HLG" => "ITU_R_2100_HLG",
        "kCVImageBufferTransferFunction_SMPTE_ST_2084_PQ" => "SMPTE_ST_2084_PQ",
        "kCVImageBufferTransferFunction_SMPTE_ST_428_1" => "SMPTE_ST_428_1",
        "kCVImageBufferTransferFunction_SMPTE_240M_1995" => "SMPTE_240M_1995",
        "kCVImageBufferTransferFunction_UseGamma" => "UseGamma",
        "kCVImageBufferYCbCrMatrixKey" => "CVImageBufferYCbCrMatrix",
        "kCVImageBufferYCbCrMatrix_ITU_R_709_2" => "ITU_R_709_2",
        "kCVImageBufferYCbCrMatrix_ITU_R_601_4" => "ITU_R_601_4",
        "kCVImageBufferYCbCrMatrix_ITU_R_2020" => "ITU_R_2020",
        "kCVImageBufferYCbCrMatrix_SMPTE_240M_1995" => "SMPTE_240M_1995",
        "kCVImageBufferGammaLevelKey" => "CVImageBufferGammaLevel",
        "kCVImageBufferMasteringDisplayColorVolumeKey" => "MasteringDisplayColorVolume",
        "kCVImageBufferContentLightLevelInfoKey" => "ContentLightLevelInfo",
        "kCVImageBufferAmbientViewingEnvironmentKey" => "AmbientViewingEnvironment",
        _ => return None,
    };
    Some(cell(text))
}

fn cell(text: &'static str) -> u64 {
    use std::sync::atomic::AtomicU64;
    static MAP: OnceLock<Mutex<Vec<(&'static str, u64)>>> = OnceLock::new();
    let mut g = MAP.get_or_init(|| Mutex::new(Vec::new())).lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, a)) = g.iter().find(|(s, _)| *s == text) { return *a; }
    let c: &'static AtomicU64 = Box::leak(Box::new(AtomicU64::new(bridge::str_immortal(text) as u64)));
    let addr = c as *const AtomicU64 as u64;
    g.push((text, addr));
    addr
}

fn dict_i64(d: CFTypeRef, key: &str) -> Option<i64> {
    let k = bridge::str_new(key, false);
    let v = bridge::num_as_i64(bridge::dict_get(d, k));
    cf::release(k);
    v
}

fn planes_from_surface(s: CFTypeRef, w: usize, h: usize) -> Vec<Plane> {
    let Some(view) = bytes_of(s) else {
        return vec![Plane { surface: s, base: std::ptr::null_mut(), owned: Vec::new(), bpr: w.saturating_mul(4), width: w, height: h }];
    };
    if view.plane_count >= 2 && !view.ptr.is_null() {
        let pc = view.plane_count.min(4);
        let mut out = Vec::with_capacity(pc);
        for i in 0..pc {
            if i > 0 {
                cf::retain(s);
            }
            let pw = if i == 0 { view.width } else { view.width.saturating_add(1) / 2 };
            let ph = if i == 0 { view.height } else { view.height.saturating_add(1) / 2 };
            let off = view.plane_offsets[i].min(view.len);
            let bpr = if view.plane_bprs[i] > 0 { view.plane_bprs[i] } else { view.bpr };
            let base = unsafe { view.ptr.add(off) };
            out.push(Plane { surface: s, base, owned: Vec::new(), bpr, width: pw, height: ph });
        }
        return out;
    }
    vec![Plane { surface: s, base: view.ptr, owned: Vec::new(), bpr: view.bpr, width: view.width, height: view.height }]
}

fn new_planes(w: usize, h: usize, format: u32) -> Vec<Plane> {
    let is_planar = matches!(format, 0x34323076 | 0x34323066 | 0x78343230 | 0x78663230 | 0x70343230 | 0x79343230 | 0x66343230);
    let s = if is_planar {
        iokit::create_surface(w, h, 0, 0, format)
    } else {
        let bpr = w.saturating_mul(4).saturating_add(15) & !15;
        iokit::create_surface(w, h, 4, bpr, format)
    };
    planes_from_surface(s, w, h)
}

fn new_surface(w: usize, h: usize, format: u32) -> Plane {
    new_planes(w, h, format).into_iter().next().unwrap_or(Plane {
        surface: std::ptr::null(),
        base: std::ptr::null_mut(),
        owned: Vec::new(),
        bpr: w.saturating_mul(4),
        width: w,
        height: h,
    })
}

fn surface_align_fallback(n: usize) -> usize { (n + 15) & !15 }

fn adopt(p: Pixel) -> *mut u8 {
    obj::new(pixel_tid(), Mutex::new(p)) as *mut u8
}

unsafe extern "C" fn CVPixelBufferCreate(_a: *mut u8, w: usize, h: usize, fmt: u32, attrs: CFTypeRef, out: *mut *mut u8) -> i32 {
    if out.is_null() || w == 0 || h == 0 { return BAD; }
    let _ = attrs;
    let ps = new_planes(w, h, fmt);
    unsafe { *out = adopt(Pixel { format: fmt, planes: ps, attachments: Vec::new() }) };
    OK
}
unsafe extern "C" fn CVPixelBufferCreateWithBytes(_a: *mut u8, w: usize, h: usize, fmt: u32, base: *mut u8, bpr: usize, _rel: usize, _info: *mut u8, _attrs: *mut u8, out: *mut *mut u8) -> i32 {
    if out.is_null() || w == 0 || h == 0 { return BAD; }
    let plane = new_surface(w, h, fmt);
    if !base.is_null() && !plane.base.is_null() {
        let rows = h;
        let n = bpr.min(plane.bpr);
        for y in 0..rows {
            unsafe { std::ptr::copy_nonoverlapping(base.add(y * bpr), plane.base.add(y * plane.bpr), n) };
        }
    }
    unsafe { *out = adopt(Pixel { format: fmt, planes: vec![plane], attachments: Vec::new() }) };
    OK
}
unsafe extern "C" fn CVPixelBufferCreateWithPlanarBytes(_a: *mut u8, w: usize, h: usize, fmt: u32, _base: *mut u8, _size: usize, planes: usize, bases: *mut *mut u8, widths: *const usize, heights: *const usize, bprs: *const usize, _rel: usize, _info: *mut u8, _attrs: *mut u8, out: *mut *mut u8) -> i32 {
    if out.is_null() { return BAD; }
    let n = planes.max(1);
    let mut ps = new_planes(w.max(1), h.max(1), fmt);
    if ps.len() == n {
        // Multi-plane IOSurface: copy each plane into its exact plane offset in the shared IOSurface.
        for i in 0..n {
            let ph = if heights.is_null() { ps[i].height } else { unsafe { *heights.add(i) } };
            let pb = if bprs.is_null() { ps[i].bpr } else { unsafe { *bprs.add(i) } };
            if !bases.is_null() {
                let src = unsafe { *bases.add(i) };
                if !src.is_null() && !ps[i].base.is_null() {
                    let rows = ph.min(ps[i].height);
                    let ncopy = pb.min(ps[i].bpr);
                    for y in 0..rows {
                        unsafe { std::ptr::copy_nonoverlapping(src.add(y * pb.max(1)), ps[i].base.add(y * ps[i].bpr), ncopy) };
                    }
                }
            }
        }
    } else {
        for pl in ps.drain(..) {
            cf::release(pl.surface);
        }
        for i in 0..n {
            let pw = if widths.is_null() { w } else { unsafe { *widths.add(i) } };
            let ph = if heights.is_null() { h } else { unsafe { *heights.add(i) } };
            let pb = if bprs.is_null() { pw.saturating_mul(4) } else { unsafe { *bprs.add(i) } };
            let plane = new_surface(pw.max(1), ph.max(1), fmt);
            if !bases.is_null() {
                let src = unsafe { *bases.add(i) };
                if !src.is_null() && !plane.base.is_null() {
                    let rows = ph.max(1);
                    let ncopy = pb.min(plane.bpr);
                    for y in 0..rows {
                        unsafe { std::ptr::copy_nonoverlapping(src.add(y * pb.max(1)), plane.base.add(y * plane.bpr), ncopy) };
                    }
                }
            }
            ps.push(plane);
        }
    }
    unsafe { *out = adopt(Pixel { format: fmt, planes: ps, attachments: Vec::new() }) };
    OK
}
unsafe extern "C" fn CVPixelBufferCreateWithIOSurface(_a: *mut u8, surface: CFTypeRef, _attrs: CFTypeRef, out: *mut *mut u8) -> i32 {
    let Some(s) = bytes_of(surface) else { return BAD };
    if out.is_null() { return BAD; }
    cf::retain(surface);
    let ps = planes_from_surface(surface, s.width, s.height);
    unsafe { *out = adopt(Pixel { format: s.format, planes: ps, attachments: Vec::new() }) };
    OK
}

fn with_pixel<R>(buf: *mut u8, f: impl FnOnce(&Pixel) -> R) -> Option<R> {
    let m = obj::get::<Mutex<Pixel>>(buf as CFTypeRef, pixel_tid())?;
    let g = m.lock().unwrap_or_else(|e| e.into_inner());
    Some(f(&g))
}
fn with_pixel_mut<R>(buf: *mut u8, f: impl FnOnce(&mut Pixel) -> R) -> Option<R> {
    let m = obj::get::<Mutex<Pixel>>(buf as CFTypeRef, pixel_tid())?;
    let mut g = m.lock().unwrap_or_else(|e| e.into_inner());
    Some(f(&mut g))
}

unsafe extern "C" fn CVPixelBufferGetBaseAddress(buf: *mut u8) -> *mut u8 {
    with_pixel(buf, |p| p.planes.first().map(|pl| pl.base).unwrap_or(std::ptr::null_mut())).unwrap_or(std::ptr::null_mut())
}
unsafe extern "C" fn CVPixelBufferGetBaseAddressOfPlane(buf: *mut u8, plane: usize) -> *mut u8 {
    with_pixel(buf, |p| p.planes.get(plane).map(|pl| pl.base).unwrap_or(std::ptr::null_mut())).unwrap_or(std::ptr::null_mut())
}
unsafe extern "C" fn CVPixelBufferGetBytesPerRow(buf: *mut u8) -> usize {
    with_pixel(buf, |p| p.planes.first().map(|pl| pl.bpr).unwrap_or(0)).unwrap_or(0)
}
unsafe extern "C" fn CVPixelBufferGetBytesPerRowOfPlane(buf: *mut u8, plane: usize) -> usize {
    with_pixel(buf, |p| p.planes.get(plane).map(|pl| pl.bpr).unwrap_or(0)).unwrap_or(0)
}
unsafe extern "C" fn CVPixelBufferGetWidth(buf: *mut u8) -> usize {
    with_pixel(buf, |p| p.planes.first().map(|pl| pl.width).unwrap_or(0)).unwrap_or(0)
}
unsafe extern "C" fn CVPixelBufferGetHeight(buf: *mut u8) -> usize {
    with_pixel(buf, |p| p.planes.first().map(|pl| pl.height).unwrap_or(0)).unwrap_or(0)
}
unsafe extern "C" fn CVPixelBufferGetWidthOfPlane(buf: *mut u8, plane: usize) -> usize {
    with_pixel(buf, |p| p.planes.get(plane).map(|pl| pl.width).unwrap_or(0)).unwrap_or(0)
}
unsafe extern "C" fn CVPixelBufferGetHeightOfPlane(buf: *mut u8, plane: usize) -> usize {
    with_pixel(buf, |p| p.planes.get(plane).map(|pl| pl.height).unwrap_or(0)).unwrap_or(0)
}
unsafe extern "C" fn CVPixelBufferGetDataSize(buf: *mut u8) -> usize {
    with_pixel(buf, |p| p.planes.iter().map(|pl| pl.bpr.saturating_mul(pl.height)).sum()).unwrap_or(0)
}
unsafe extern "C" fn CVPixelBufferGetPixelFormatType(buf: *mut u8) -> u32 {
    with_pixel(buf, |p| p.format).unwrap_or(0)
}
unsafe extern "C" fn CVPixelBufferGetPlaneCount(buf: *mut u8) -> usize {
    with_pixel(buf, |p| p.planes.len()).unwrap_or(0)
}
unsafe extern "C" fn CVPixelBufferGetTypeID() -> usize { pixel_tid() as usize }
unsafe extern "C" fn CVPixelBufferPoolGetTypeID() -> usize { pool_tid() as usize }
unsafe extern "C" fn CVDisplayLinkGetTypeID() -> usize { link_tid() as usize }
unsafe extern "C" fn CVMetalTextureCacheGetTypeID() -> usize { cache_tid() as usize }
unsafe extern "C" fn CVMetalTextureGetTypeID() -> usize { mtex_tid() as usize }
unsafe extern "C" fn CVPixelBufferIsPlanar(buf: *mut u8) -> u8 {
    u8::from(with_pixel(buf, |p| p.planes.len() > 1).unwrap_or(false))
}
unsafe extern "C" fn CVPixelBufferLockBaseAddress(buf: *mut u8, _flags: u64) -> i32 {
    let surf = CVPixelBufferGetIOSurface(buf);
    if !surf.is_null() {
        metal::obj::ensure_iosurface_synced(surf as u64);
    }
    OK
}
unsafe extern "C" fn CVPixelBufferUnlockBaseAddress(buf: *mut u8, flags: u64) -> i32 {
    if (flags & 1) == 0 {
        let surf = CVPixelBufferGetIOSurface(buf);
        if !surf.is_null() {
            iokit::bump_surface_seed(surf);
            metal::obj::clear_iosurface_dirty(surf as u64);
            metal::obj::reupload_iosurface_textures(surf as u64);
        }
    }
    OK
}
unsafe extern "C" fn CVPixelBufferGetIOSurface(buf: *mut u8) -> CFTypeRef {
    with_pixel(buf, |p| p.planes.first().map(|pl| pl.surface).unwrap_or(std::ptr::null())).unwrap_or(std::ptr::null())
}
unsafe extern "C" fn CVPixelBufferRetain(buf: *mut u8) -> *mut u8 {
    cf::retain(buf as CFTypeRef) as *mut u8
}
unsafe extern "C" fn CVPixelBufferRelease(buf: *mut u8) {
    cf::release(buf as CFTypeRef);
}

pub(crate) fn create_pixel_buffer_pool(width: u32, height: u32, format: u32) -> CFTypeRef {
    obj::new(pool_tid(), Pool { width, height, format, bpr: 0 })
}

unsafe extern "C" fn CVPixelBufferPoolCreate(_a: *mut u8, _attr: CFTypeRef, spec: CFTypeRef, out: *mut *mut u8) -> i32 {
    if out.is_null() { return BAD; }
    let w = dict_i64(spec, "Width").unwrap_or(0).max(0) as u32;
    let h = dict_i64(spec, "Height").unwrap_or(0).max(0) as u32;
    let fmt = dict_i64(spec, "PixelFormatType").unwrap_or(0x42475241) as u32;
    let p = obj::new(pool_tid(), Pool { width: w, height: h, format: fmt, bpr: 0 });
    unsafe { *out = p as *mut u8 };
    OK
}
unsafe extern "C" fn CVPixelBufferPoolCreatePixelBuffer(_a: *mut u8, pool: *mut u8, out: *mut *mut u8) -> i32 {
    let Some(p) = obj::get::<Pool>(pool as CFTypeRef, pool_tid()) else { return BAD };
    CVPixelBufferCreate(std::ptr::null_mut(), p.width as usize, p.height as usize, p.format, std::ptr::null(), out)
}
unsafe extern "C" fn CVPixelBufferPoolFlush(_pool: *mut u8, _opts: u64) {}
unsafe extern "C" fn CVPixelBufferPoolGetPixelBufferAttributes(pool: *mut u8) -> CFTypeRef {
    let Some(p) = obj::get::<Pool>(pool as CFTypeRef, pool_tid()) else { return std::ptr::null() };
    let kw = bridge::str_new("Width", false);
    let kh = bridge::str_new("Height", false);
    let kf = bridge::str_new("PixelFormatType", false);
    let vw = bridge::num_i64(p.width as i64);
    let vh = bridge::num_i64(p.height as i64);
    let vf = bridge::num_i64(p.format as i64);
    let d = bridge::dict_from(&[kw, kh, kf], &[vw, vh, vf], false);
    cf::release(kw); cf::release(kh); cf::release(kf);
    cf::release(vw); cf::release(vh); cf::release(vf);
    d
}

fn key_of(key: CFTypeRef) -> String { bridge::str_text(key).unwrap_or_default() }
unsafe extern "C" fn CVBufferSetAttachment(buf: *mut u8, key: CFTypeRef, value: CFTypeRef, _mode: u32) {
    let name = key_of(key);
    with_pixel_mut(buf, |p| {
        if let Some((_, old)) = p.attachments.iter().find(|(k, _)| k == &name) { cf::release(*old); }
        p.attachments.retain(|(k, _)| k != &name);
        p.attachments.push((name, cf::retain(value)));
    });
}
unsafe extern "C" fn CVBufferSetAttachments(buf: *mut u8, dict: CFTypeRef, mode: u32) {
    if buf.is_null() || dict.is_null() { return; }
    for (k, v) in bridge::dict_pairs(dict) {
        CVBufferSetAttachment(buf, k, v, mode);
    }
}
unsafe extern "C" fn CVBufferCopyAttachments(buf: *mut u8, _mode: u32) -> CFTypeRef {
    with_pixel(buf, |p| {
        let ks: Vec<CFTypeRef> = p.attachments.iter().map(|(k, _)| bridge::str_new(k, false)).collect();
        let vs: Vec<CFTypeRef> = p.attachments.iter().map(|(_, v)| *v).collect();
        let d = bridge::dict_from(&ks, &vs, false);
        for k in ks { cf::release(k); }
        d
    }).unwrap_or_else(|| bridge::dict_new(false))
}
unsafe extern "C" fn CVImageBufferGetColorSpace(_buf: *mut u8) -> CFTypeRef {
    std::ptr::null()
}
unsafe extern "C" fn CVPixelBufferGetExtendedPixels(_buf: *mut u8, left: *mut usize, right: *mut usize, top: *mut usize, bottom: *mut usize) {
    if !left.is_null() { *left = 0; }
    if !right.is_null() { *right = 0; }
    if !top.is_null() { *top = 0; }
    if !bottom.is_null() { *bottom = 0; }
}
unsafe extern "C" fn CVBufferGetAttachment(buf: *mut u8, key: CFTypeRef, _mode: *mut u32) -> CFTypeRef {
    let name = key_of(key);
    with_pixel(buf, |p| p.attachments.iter().find(|(k, _)| k == &name).map(|(_, v)| *v).unwrap_or(std::ptr::null())).unwrap_or(std::ptr::null())
}
unsafe extern "C" fn CVBufferCopyAttachment(buf: *mut u8, key: CFTypeRef, mode: *mut u32) -> CFTypeRef {
    let v = CVBufferGetAttachment(buf, key, mode);
    if !v.is_null() {
        cf::retain(v);
    }
    v
}
unsafe extern "C" fn CVBufferHasAttachment(buf: *mut u8, key: CFTypeRef) -> u8 {
    u8::from(!CVBufferGetAttachment(buf, key, std::ptr::null_mut()).is_null())
}
unsafe extern "C" fn CVBufferRemoveAttachment(buf: *mut u8, key: CFTypeRef) {
    let name = key_of(key);
    with_pixel_mut(buf, |p| {
        let old: Vec<_> = p.attachments.drain(..).collect();
        for (k, v) in old {
            if k == name { cf::release(v); } else { p.attachments.push((k, v)); }
        }
    });
}

unsafe extern "C" fn CVDisplayLinkCreateWithCGDisplay(display: u32, out: *mut *mut u8) -> i32 {
    if out.is_null() { return BAD; }
    let p = obj::new(link_tid(), Mutex::new(Link { display, running: false }));
    anim::set_cv_callback(p as u64, 0, 0);
    unsafe { *out = p as *mut u8 };
    OK
}
unsafe extern "C" fn CVDisplayLinkCreateWithActiveCGDisplays(out: *mut *mut u8) -> i32 {
    unsafe { CVDisplayLinkCreateWithCGDisplay(1, out) }
}
unsafe extern "C" fn CVDisplayLinkGetCurrentCGDisplay(link: *mut u8) -> u32 {
    obj::get::<Mutex<Link>>(link as CFTypeRef, link_tid())
        .map(|m| m.lock().unwrap_or_else(|e| e.into_inner()).display)
        .unwrap_or(1)
}
#[repr(C)]
struct CVTime { time: i64, scale: i32, flags: i32 }
unsafe extern "C" fn CVDisplayLinkGetNominalOutputVideoRefreshPeriod(_link: *mut u8) -> CVTime {
    let hz = anim::refresh_hz().round().max(1.0) as i32;
    // flags == 0 means definite time (kCVTimeIsIndefinite is 1).
    CVTime { time: 1, scale: hz, flags: 0 }
}
unsafe extern "C" fn CVDisplayLinkGetCurrentTime(_link: *mut u8, out: *mut anim::CVTimeStamp) -> i32 {
    if out.is_null() { return BAD; }
    unsafe { *out = anim::make_cv_timestamp(0) };
    OK
}
unsafe extern "C" fn CVDisplayLinkIsRunning(link: *mut u8) -> u8 {
    u8::from(
        obj::get::<Mutex<Link>>(link as CFTypeRef, link_tid())
            .map(|m| m.lock().unwrap_or_else(|e| e.into_inner()).running)
            .unwrap_or(false),
    )
}
unsafe extern "C" fn CVDisplayLinkSetOutputCallback(link: *mut u8, cb: u64, user: u64) -> i32 {
    anim::set_cv_callback(link as u64, cb, user);
    OK
}
unsafe extern "C" fn CVDisplayLinkSetOutputHandler(link: *mut u8, block: *mut u8) -> i32 {
    if block.is_null() {
        anim::set_cv_callback(link as u64, 0, 0);
        return OK;
    }
    let copied = crate::frameworks::blocks::copy(block) as u64;
    let invoke = unsafe { *((copied as *const u8).add(16) as *const u64) };
    anim::set_cv_callback(link as u64, invoke, copied);
    OK
}
unsafe extern "C" fn CVDisplayLinkSetCurrentCGDisplay(link: *mut u8, display: u32) -> i32 {
    if let Some(m) = obj::get::<Mutex<Link>>(link as CFTypeRef, link_tid()) {
        m.lock().unwrap_or_else(|e| e.into_inner()).display = display;
    }
    OK
}
unsafe extern "C" fn CVDisplayLinkStart(link: *mut u8) -> i32 {
    if let Some(m) = obj::get::<Mutex<Link>>(link as CFTypeRef, link_tid()) {
        m.lock().unwrap_or_else(|e| e.into_inner()).running = true;
    }
    anim::set_cv_running(link as u64, true);
    OK
}
unsafe extern "C" fn CVDisplayLinkStop(link: *mut u8) -> i32 {
    if let Some(m) = obj::get::<Mutex<Link>>(link as CFTypeRef, link_tid()) {
        m.lock().unwrap_or_else(|e| e.into_inner()).running = false;
    }
    anim::set_cv_running(link as u64, false);
    OK
}
unsafe extern "C" fn CVDisplayLinkRetain(link: *mut u8) -> *mut u8 {
    cf::retain(link as CFTypeRef) as *mut u8
}
unsafe extern "C" fn CVDisplayLinkRelease(link: *mut u8) {
    cf::release(link as CFTypeRef);
}

unsafe extern "C" fn CVMetalTextureCacheCreate(_a: *mut u8, _attr: CFTypeRef, device: u64, _tex_attr: CFTypeRef, out: *mut *mut u8) -> i32 {
    if out.is_null() { return BAD; }
    metal::ensure();
    let p = obj::new(cache_tid(), TexCache { device });
    unsafe { *out = p as *mut u8 };
    OK
}
unsafe extern "C" fn CVMetalTextureCacheCreateTextureFromImage(_a: *mut u8, cache: *mut u8, buf: *mut u8, _attr: CFTypeRef, fmt: u64, w: usize, h: usize, plane: usize, out: *mut *mut u8) -> i32 {
    if out.is_null() { return BAD; }
    let _ = cache;
    let surf = CVPixelBufferGetIOSurface(buf);
    let tex = if !surf.is_null() {
        metal::obj::make_tex_iosurface_plane(w.max(1) as u32, h.max(1) as u32, fmt, surf as u64, plane)
    } else {
        let t = metal::obj::make_tex(w.max(1) as u32, h.max(1) as u32, fmt);
        let src = if plane == 0 { CVPixelBufferGetBaseAddress(buf) } else { CVPixelBufferGetBaseAddressOfPlane(buf, plane) };
        let bpr = if plane == 0 { CVPixelBufferGetBytesPerRow(buf) } else { CVPixelBufferGetBytesPerRowOfPlane(buf, plane) };
        if !src.is_null() {
            metal::obj::texture_write(t, src, bpr, w as u32, h as u32);
        }
        t
    };
    let p = obj::new(mtex_tid(), MetalTex { tex, buf: cf::retain(buf as CFTypeRef) });
    unsafe { *out = p as *mut u8 };
    OK
}
unsafe extern "C" fn CVMetalTextureCacheFlush(_c: *mut u8, _opts: u64) {}
unsafe extern "C" fn CVMetalTextureGetTexture(tex: *mut u8) -> u64 {
    obj::get::<MetalTex>(tex as CFTypeRef, mtex_tid()).map(|t| t.tex).unwrap_or(0)
}

unsafe extern "C" fn CVPixelFormatDescriptionCreateWithPixelFormatType(_a: *mut u8, fmt: u32) -> CFTypeRef {
    let k = bridge::str_new("PixelFormat", false);
    let v = bridge::num_i64(fmt as i64);
    let d = bridge::dict_from(&[k], &[v], false);
    cf::release(k);
    cf::release(v);
    d
}
#[repr(C)]
struct CGRect { x: f64, y: f64, w: f64, h: f64 }
unsafe extern "C" fn CVImageBufferGetCleanRect(buf: *mut u8) -> CGRect {
    CGRect { x: 0.0, y: 0.0, w: CVPixelBufferGetWidth(buf) as f64, h: CVPixelBufferGetHeight(buf) as f64 }
}
unsafe extern "C" fn CVIsCompressedPixelFormatAvailable(_fmt: u32) -> u8 { 0 }

// helpers expected from iokit / metal that may need adding
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixel_buffer_is_an_iosurface_and_display_link_matches_panel() {
        let mut buf = std::ptr::null_mut();
        let rc = unsafe { CVPixelBufferCreate(std::ptr::null_mut(), 8, 4, 0x42475241, std::ptr::null(), &mut buf) };
        assert_eq!(rc, 0);
        assert_eq!(unsafe { CVPixelBufferGetWidth(buf) }, 8);
        assert_eq!(unsafe { CVPixelBufferGetHeight(buf) }, 4);
        let surface = unsafe { CVPixelBufferGetIOSurface(buf) };
        assert!(!surface.is_null());
        let base = unsafe { CVPixelBufferGetBaseAddress(buf) };
        assert!(!base.is_null());
        unsafe { *base = 0x3c };
        assert_eq!(unsafe { *bytes_of(surface).unwrap().ptr }, 0x3c);
        let mut pool = std::ptr::null_mut();
        let w = bridge::str_new("Width", false);
        let h = bridge::str_new("Height", false);
        let nw = bridge::num_i64(4);
        let nh = bridge::num_i64(2);
        let spec = bridge::dict_from(&[w, h], &[nw, nh], false);
        assert_eq!(unsafe { CVPixelBufferPoolCreate(std::ptr::null_mut(), std::ptr::null(), spec, &mut pool) }, 0);
        let mut pooled = std::ptr::null_mut();
        assert_eq!(unsafe { CVPixelBufferPoolCreatePixelBuffer(std::ptr::null_mut(), pool, &mut pooled) }, 0);
        assert_eq!(unsafe { CVPixelBufferGetWidth(pooled) }, 4);
        let mut link = std::ptr::null_mut();
        assert_eq!(unsafe { CVDisplayLinkCreateWithCGDisplay(1, &mut link) }, 0);
        let period = unsafe { CVDisplayLinkGetNominalOutputVideoRefreshPeriod(link) };
        assert!(period.scale == 60 || period.scale == 48 || period.scale >= 30, "refresh {}", period.scale);

        // Verify CoreVideo handles are real CoreFoundation objects compatible with CFRetain/CFRelease/CFGetTypeID.
        assert_eq!(cf::type_id(buf as CFTypeRef), unsafe { CVPixelBufferGetTypeID() });
        assert_eq!(cf::type_id(pool as CFTypeRef), unsafe { CVPixelBufferPoolGetTypeID() });
        assert_eq!(cf::type_id(link as CFTypeRef), unsafe { CVDisplayLinkGetTypeID() });
        assert_eq!(cf::retain(buf as CFTypeRef), buf as CFTypeRef);
        unsafe { CVPixelBufferRelease(buf) }; // rc 2 -> 1 (must still be alive!)
        assert_eq!(unsafe { CVPixelBufferGetWidth(buf) }, 8);
        cf::release(buf as CFTypeRef); // rc 1 -> 0
        // Verify 15-arg Apple ABI for CVPixelBufferCreateWithPlanarBytes (including pixelBufferAttributes).
        let mut y_plane = [0x11u8; 8 * 4];
        let mut uv_plane = [0x22u8; 8 * 2];
        let mut bases = [y_plane.as_mut_ptr(), uv_plane.as_mut_ptr()];
        let widths = [8usize, 4];
        let heights = [4usize, 2];
        let bprs = [8usize, 8];
        let mut planar = std::ptr::null_mut();
        assert_eq!(
            unsafe {
                CVPixelBufferCreateWithPlanarBytes(
                    std::ptr::null_mut(), 8, 4, 0x34323076,
                    std::ptr::null_mut(), 0, 2,
                    bases.as_mut_ptr(), widths.as_ptr(), heights.as_ptr(), bprs.as_ptr(),
                    0, std::ptr::null_mut(), std::ptr::null_mut(), &mut planar,
                )
            },
            0
        );
        assert!(!planar.is_null());
        assert_eq!(unsafe { CVPixelBufferGetPlaneCount(planar) }, 2);
        assert_eq!(unsafe { CVPixelBufferGetWidth(planar) }, 8);
        cf::release(planar as CFTypeRef);
        cf::release(pooled as CFTypeRef);
        cf::release(pool as CFTypeRef);
        cf::release(link as CFTypeRef);
        cf::release(spec);
        cf::release(w);
        cf::release(h);
        cf::release(nw);
        cf::release(nh);
    }
}

fn _align_note() {
    let _ = surface_align_fallback(0);
    let _ = ERR;
}
