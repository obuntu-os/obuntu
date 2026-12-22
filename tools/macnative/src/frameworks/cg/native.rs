//! dlopen of the Ubuntu libraries CoreGraphics and CoreText are allowed to use.
//! Bitmap contexts rasterise on the CPU. Vulkan is probed so a later surface
//! backend can take the same paths; there is no swapchain for a bitmap.

use std::ffi::{c_void, CString};
use std::sync::OnceLock;

extern "C" {
    fn dlopen(path: *const i8, mode: i32) -> *mut c_void;
    fn dlsym(handle: *mut c_void, name: *const i8) -> *mut c_void;
}

fn open(name: &str) -> *mut c_void {
    let c = CString::new(name).unwrap();
    unsafe { dlopen(c.as_ptr(), 2) }
}

fn sym<T>(lib: *mut c_void, name: &str) -> Option<T> {
    if lib.is_null() {
        return None;
    }
    let c = CString::new(name).ok()?;
    let p = unsafe { dlsym(lib, c.as_ptr()) };
    if p.is_null() {
        None
    } else {
        Some(unsafe { std::mem::transmute_copy::<*mut c_void, T>(&p) })
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct FtVec {
    pub x: i64,
    pub y: i64,
}

#[repr(C)]
pub struct OutlineFuncs {
    pub move_to: unsafe extern "C" fn(*const FtVec, *mut c_void) -> i32,
    pub line_to: unsafe extern "C" fn(*const FtVec, *mut c_void) -> i32,
    pub conic_to: unsafe extern "C" fn(*const FtVec, *const FtVec, *mut c_void) -> i32,
    pub cubic_to: unsafe extern "C" fn(*const FtVec, *const FtVec, *const FtVec, *mut c_void) -> i32,
    pub shift: i32,
    pub delta: i64,
}

pub type FtInit = unsafe extern "C" fn(*mut *mut c_void) -> i32;
pub type FtNewMem = unsafe extern "C" fn(*mut c_void, *const u8, i64, i64, *mut *mut c_void) -> i32;
pub type FtNewFace = unsafe extern "C" fn(*mut c_void, *const i8, i64, *mut *mut c_void) -> i32;
pub type FtDoneFace = unsafe extern "C" fn(*mut c_void) -> i32;
pub type FtSetSize = unsafe extern "C" fn(*mut c_void, i64, i64, u32, u32) -> i32;
pub type FtCharIndex = unsafe extern "C" fn(*mut c_void, u64) -> u32;
pub type FtLoad = unsafe extern "C" fn(*mut c_void, u32, i32) -> i32;
pub type FtRender = unsafe extern "C" fn(*mut c_void, i32) -> i32;
pub type FtDecompose = unsafe extern "C" fn(*mut c_void, *const OutlineFuncs, *mut c_void) -> i32;
pub type FtNameIndex = unsafe extern "C" fn(*mut c_void, *const i8) -> u32;
pub type FtGlyphName = unsafe extern "C" fn(*mut c_void, u32, *mut i8, u32) -> i32;
pub type FtPsName = unsafe extern "C" fn(*mut c_void) -> *const i8;

pub type HbBufCreate = unsafe extern "C" fn() -> *mut c_void;
pub type HbBufDestroy = unsafe extern "C" fn(*mut c_void);
pub type HbAddUtf16 = unsafe extern "C" fn(*mut c_void, *const u16, i32, u32, i32);
pub type HbSetDir = unsafe extern "C" fn(*mut c_void, i32);
pub type HbGuess = unsafe extern "C" fn(*mut c_void);
pub type HbShape = unsafe extern "C" fn(*mut c_void, *mut c_void, *const u8, u32);
pub type HbInfos = unsafe extern "C" fn(*mut c_void, *mut u32) -> *mut u8;
pub type HbFontCreate = unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void;
pub type HbFontDestroy = unsafe extern "C" fn(*mut c_void);

pub type FcInit = unsafe extern "C" fn() -> i32;
pub type FcPatCreate = unsafe extern "C" fn() -> *mut c_void;
pub type FcPatDestroy = unsafe extern "C" fn(*mut c_void);
pub type FcAddStr = unsafe extern "C" fn(*mut c_void, *const i8, *const u8) -> i32;
pub type FcAddInt = unsafe extern "C" fn(*mut c_void, *const i8, i32) -> i32;
pub type FcDefSub = unsafe extern "C" fn(*mut c_void);
pub type FcCfgSub = unsafe extern "C" fn(*mut c_void, *mut c_void, i32) -> i32;
pub type FcMatch = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut i32) -> *mut c_void;
pub type FcGetStr = unsafe extern "C" fn(*const c_void, *const i8, i32, *mut *mut u8) -> i32;
pub type FcGetInt = unsafe extern "C" fn(*const c_void, *const i8, i32, *mut i32) -> i32;

pub type PngBegin = unsafe extern "C" fn(*mut u8, *const u8, usize) -> i32;
pub type PngFinish = unsafe extern "C" fn(*mut u8, *const u8, *mut u8, i32, *mut u8) -> i32;
pub type PngFree = unsafe extern "C" fn(*mut u8);
pub type PngWrite = unsafe extern "C" fn(*mut u8, *mut u8, *mut usize, i32, *const u8, i32, *const u8) -> i32;

pub type JpegCreate = unsafe extern "C" fn(*mut u8, i32, usize);
pub type JpegStdErr = unsafe extern "C" fn(*mut u8) -> *mut u8;
pub type JpegMemSrc = unsafe extern "C" fn(*mut u8, *const u8, u64);
pub type JpegMemDst = unsafe extern "C" fn(*mut u8, *mut *mut u8, *mut u64);
pub type JpegReadHdr = unsafe extern "C" fn(*mut u8, i32) -> i32;
pub type JpegStartDec = unsafe extern "C" fn(*mut u8) -> i32;
pub type JpegReadRows = unsafe extern "C" fn(*mut u8, *mut *mut u8, u32) -> u32;
pub type JpegFinishDec = unsafe extern "C" fn(*mut u8) -> i32;
pub type JpegDestroy = unsafe extern "C" fn(*mut u8);
pub type JpegSetDef = unsafe extern "C" fn(*mut u8);
pub type JpegSetQual = unsafe extern "C" fn(*mut u8, i32, i32);
pub type JpegStartEnc = unsafe extern "C" fn(*mut u8, i32);
pub type JpegWriteRows = unsafe extern "C" fn(*mut u8, *mut *mut u8, u32) -> u32;
pub type JpegFinishEnc = unsafe extern "C" fn(*mut u8);

pub struct Native {
    pub ft: *mut c_void,
    pub ft_init: Option<FtInit>,
    pub ft_new_mem: Option<FtNewMem>,
    pub ft_new_face: Option<FtNewFace>,
    pub ft_done_face: Option<FtDoneFace>,
    pub ft_set_size: Option<FtSetSize>,
    pub ft_char_index: Option<FtCharIndex>,
    pub ft_load: Option<FtLoad>,
    pub ft_render: Option<FtRender>,
    pub ft_decompose: Option<FtDecompose>,
    pub ft_name_index: Option<FtNameIndex>,
    pub ft_glyph_name: Option<FtGlyphName>,
    pub ft_ps_name: Option<FtPsName>,
    pub hb_buf_create: Option<HbBufCreate>,
    pub hb_buf_destroy: Option<HbBufDestroy>,
    pub hb_add_utf16: Option<HbAddUtf16>,
    pub hb_set_dir: Option<HbSetDir>,
    pub hb_guess: Option<HbGuess>,
    pub hb_shape: Option<HbShape>,
    pub hb_infos: Option<HbInfos>,
    pub hb_positions: Option<HbInfos>,
    pub hb_ft_font: Option<HbFontCreate>,
    pub hb_font_destroy: Option<HbFontDestroy>,
    pub fc_init: Option<FcInit>,
    pub fc_create: Option<FcPatCreate>,
    pub fc_destroy: Option<FcPatDestroy>,
    pub fc_add_str: Option<FcAddStr>,
    pub fc_add_int: Option<FcAddInt>,
    pub fc_defsub: Option<FcDefSub>,
    pub fc_cfgsub: Option<FcCfgSub>,
    pub fc_match: Option<FcMatch>,
    pub fc_get_str: Option<FcGetStr>,
    pub fc_get_int: Option<FcGetInt>,
    pub png_begin: Option<PngBegin>,
    pub png_finish: Option<PngFinish>,
    pub png_free: Option<PngFree>,
    pub png_write: Option<PngWrite>,
    pub jpg_create_dec: Option<JpegCreate>,
    pub jpg_create_enc: Option<JpegCreate>,
    pub jpg_std_err: Option<JpegStdErr>,
    pub jpg_mem_src: Option<JpegMemSrc>,
    pub jpg_mem_dst: Option<JpegMemDst>,
    pub jpg_read_hdr: Option<JpegReadHdr>,
    pub jpg_start_dec: Option<JpegStartDec>,
    pub jpg_read_rows: Option<JpegReadRows>,
    pub jpg_finish_dec: Option<JpegFinishDec>,
    pub jpg_destroy_dec: Option<JpegDestroy>,
    pub jpg_destroy_enc: Option<JpegDestroy>,
    pub jpg_set_def: Option<JpegSetDef>,
    pub jpg_set_qual: Option<JpegSetQual>,
    pub jpg_start_enc: Option<JpegStartEnc>,
    pub jpg_write_rows: Option<JpegWriteRows>,
    pub jpg_finish_enc: Option<JpegFinishEnc>,
    pub vulkan: bool,
}

unsafe impl Send for Native {}
unsafe impl Sync for Native {}

fn build() -> Native {
    let ft = open("libfreetype.so.6");
    let hb = open("libharfbuzz.so.0");
    let fc = open("libfontconfig.so.1");
    let png = open("libpng16.so.16");
    let jpg = open("libjpeg.so.8");
    let vk = open("libvulkan.so.1");
    let vulkan = !vk.is_null() && sym::<*mut c_void>(vk, "vkGetInstanceProcAddr").is_some();
    Native {
        ft,
        ft_init: sym(ft, "FT_Init_FreeType"),
        ft_new_mem: sym(ft, "FT_New_Memory_Face"),
        ft_new_face: sym(ft, "FT_New_Face"),
        ft_done_face: sym(ft, "FT_Done_Face"),
        ft_set_size: sym(ft, "FT_Set_Char_Size"),
        ft_char_index: sym(ft, "FT_Get_Char_Index"),
        ft_load: sym(ft, "FT_Load_Glyph"),
        ft_render: sym(ft, "FT_Render_Glyph"),
        ft_decompose: sym(ft, "FT_Outline_Decompose"),
        ft_name_index: sym(ft, "FT_Get_Name_Index"),
        ft_glyph_name: sym(ft, "FT_Get_Glyph_Name"),
        ft_ps_name: sym(ft, "FT_Get_Postscript_Name"),
        hb_buf_create: sym(hb, "hb_buffer_create"),
        hb_buf_destroy: sym(hb, "hb_buffer_destroy"),
        hb_add_utf16: sym(hb, "hb_buffer_add_utf16"),
        hb_set_dir: sym(hb, "hb_buffer_set_direction"),
        hb_guess: sym(hb, "hb_buffer_guess_segment_properties"),
        hb_shape: sym(hb, "hb_shape"),
        hb_infos: sym(hb, "hb_buffer_get_glyph_infos"),
        hb_positions: sym(hb, "hb_buffer_get_glyph_positions"),
        hb_ft_font: sym(hb, "hb_ft_font_create"),
        hb_font_destroy: sym(hb, "hb_font_destroy"),
        fc_init: sym(fc, "FcInit"),
        fc_create: sym(fc, "FcPatternCreate"),
        fc_destroy: sym(fc, "FcPatternDestroy"),
        fc_add_str: sym(fc, "FcPatternAddString"),
        fc_add_int: sym(fc, "FcPatternAddInteger"),
        fc_defsub: sym(fc, "FcDefaultSubstitute"),
        fc_cfgsub: sym(fc, "FcConfigSubstitute"),
        fc_match: sym(fc, "FcFontMatch"),
        fc_get_str: sym(fc, "FcPatternGetString"),
        fc_get_int: sym(fc, "FcPatternGetInteger"),
        png_begin: sym(png, "png_image_begin_read_from_memory"),
        png_finish: sym(png, "png_image_finish_read"),
        png_free: sym(png, "png_image_free"),
        png_write: sym(png, "png_image_write_to_memory"),
        jpg_create_dec: sym(jpg, "jpeg_CreateDecompress"),
        jpg_create_enc: sym(jpg, "jpeg_CreateCompress"),
        jpg_std_err: sym(jpg, "jpeg_std_error"),
        jpg_mem_src: sym(jpg, "jpeg_mem_src"),
        jpg_mem_dst: sym(jpg, "jpeg_mem_dest"),
        jpg_read_hdr: sym(jpg, "jpeg_read_header"),
        jpg_start_dec: sym(jpg, "jpeg_start_decompress"),
        jpg_read_rows: sym(jpg, "jpeg_read_scanlines"),
        jpg_finish_dec: sym(jpg, "jpeg_finish_decompress"),
        jpg_destroy_dec: sym(jpg, "jpeg_destroy_decompress"),
        jpg_destroy_enc: sym(jpg, "jpeg_destroy_compress"),
        jpg_set_def: sym(jpg, "jpeg_set_defaults"),
        jpg_set_qual: sym(jpg, "jpeg_set_quality"),
        jpg_start_enc: sym(jpg, "jpeg_start_compress"),
        jpg_write_rows: sym(jpg, "jpeg_write_scanlines"),
        jpg_finish_enc: sym(jpg, "jpeg_finish_compress"),
        vulkan,
    }
}

pub fn native() -> &'static Native {
    static N: OnceLock<Native> = OnceLock::new();
    N.get_or_init(build)
}

/// Bitmap paints stay on the SIMD rasteriser. Vulkan is recorded when the loader
/// is present so a window-surface backend can replace the same entry points later.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaintRoute {
    CpuSimd,
    VulkanWhenSurfaced,
}

pub fn paint_route() -> PaintRoute {
    if native().vulkan {
        PaintRoute::VulkanWhenSurfaced
    } else {
        PaintRoute::CpuSimd
    }
}

static FT_LIB: OnceLock<usize> = OnceLock::new();
static FT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn ft_library() -> Option<*mut c_void> {
    let n = native();
    let init = n.ft_init?;
    let p = FT_LIB.get_or_init(|| {
        let mut lib = std::ptr::null_mut();
        let rc = unsafe { init(&mut lib) };
        if rc == 0 { lib as usize } else { 0 }
    });
    if *p == 0 {
        None
    } else {
        Some(*p as *mut c_void)
    }
}

pub fn with_ft<R>(f: impl FnOnce() -> R) -> R {
    let _g = FT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    f()
}
