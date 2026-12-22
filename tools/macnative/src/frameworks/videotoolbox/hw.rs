//! Which video codecs this machine accelerates, probed once: NVDEC through libnvcuvid
//! (cuvidGetDecoderCaps), VA-API through libva (profile/entrypoint lists), NVENC by opening the
//! encoder.  VTIsHardwareDecodeSupported and the encoder choice use these answers.

#![allow(dead_code, non_snake_case)]

use crate::frameworks::audio::dl::Lib;
use std::ffi::{c_char, c_int, c_void, CString};
use std::sync::OnceLock;

pub const H264: usize = 0;
pub const HEVC: usize = 1;
pub const VP9: usize = 2;
pub const AV1: usize = 3;
pub const NAMES: [&str; 4] = ["h264", "hevc", "vp9", "av1"];

#[derive(Debug, Default, Clone)]
pub struct Caps {
    pub nvdec: [bool; 4],
    pub vaapi_dec: [bool; 4],
    pub nvenc: [bool; 4],
    pub vaapi_enc: [bool; 4],
    pub vaapi_node: Option<String>,
    pub nvdec_max: [(u32, u32); 4],
}

impl Caps {
    pub fn hw_decode(&self, c: usize) -> bool {
        self.nvdec[c] || self.vaapi_dec[c]
    }
    pub fn hw_encode(&self, c: usize) -> bool {
        self.nvenc[c] || self.vaapi_enc[c]
    }
}

pub fn caps() -> &'static Caps {
    static C: OnceLock<Caps> = OnceLock::new();
    C.get_or_init(probe)
}

fn probe() -> Caps {
    let mut c = Caps::default();
    if std::env::var_os("OBUNTU_MAC_NO_HW_VIDEO").is_some() {
        return c;
    }
    probe_nvdec(&mut c);
    probe_vaapi(&mut c);
    probe_nvenc(&mut c);
    if std::env::var_os("OBUNTU_MAC_DEBUG").is_some() {
        eprintln!("obuntu-mac video hardware: {c:?}");
    }
    c
}

fn probe_nvdec(c: &mut Caps) {
    let (Some(cuda), Some(cuvid)) = (Lib::open(&["libcuda.so.1"]), Lib::open(&["libnvcuvid.so.1", "libnvcuvid.so"])) else { return };
    let cu_init = cuda.sym("cuInit");
    let cu_dev_get = cuda.sym("cuDeviceGet");
    let cu_retain = cuda.sym("cuDevicePrimaryCtxRetain");
    let cu_release = cuda.sym("cuDevicePrimaryCtxRelease_v2");
    let cu_set = cuda.sym("cuCtxSetCurrent");
    let caps_fn = cuvid.sym("cuvidGetDecoderCaps");
    if [cu_init, cu_dev_get, cu_retain, cu_set, caps_fn].iter().any(|p| p.is_null()) {
        return;
    }
    unsafe {
        let init: unsafe extern "C" fn(u32) -> c_int = std::mem::transmute(cu_init);
        let dev_get: unsafe extern "C" fn(*mut c_int, c_int) -> c_int = std::mem::transmute(cu_dev_get);
        let retain: unsafe extern "C" fn(*mut *mut c_void, c_int) -> c_int = std::mem::transmute(cu_retain);
        let set: unsafe extern "C" fn(*mut c_void) -> c_int = std::mem::transmute(cu_set);
        let getcaps: unsafe extern "C" fn(*mut u8) -> c_int = std::mem::transmute(caps_fn);
        if init(0) != 0 {
            return;
        }
        let mut dev = 0;
        if dev_get(&mut dev, 0) != 0 {
            return;
        }
        let mut ctx: *mut c_void = std::ptr::null_mut();
        if retain(&mut ctx, dev) != 0 || set(ctx) != 0 {
            return;
        }
        // cudaVideoCodec: H264=4, HEVC=8, VP9=10, AV1=11; chroma 4:2:0, 8-bit
        for (i, code) in [4u32, 8, 10, 11].iter().enumerate() {
            let mut b = [0u8; 88];
            b[0..4].copy_from_slice(&code.to_ne_bytes());
            b[4..8].copy_from_slice(&1u32.to_ne_bytes());
            if getcaps(b.as_mut_ptr()) == 0 && b[24] != 0 {
                c.nvdec[i] = true;
                let w = u32::from_ne_bytes([b[28], b[29], b[30], b[31]]);
                let h = u32::from_ne_bytes([b[32], b[33], b[34], b[35]]);
                c.nvdec_max[i] = (w, h);
            }
        }
        if !cu_release.is_null() {
            let rel: unsafe extern "C" fn(c_int) -> c_int = std::mem::transmute(cu_release);
            set(std::ptr::null_mut());
            rel(dev);
        }
    }
    // the decoder must also exist in libavcodec to be usable
    if let Some(ff) = crate::frameworks::audio::ff::get() {
        for (i, n) in ["h264_cuvid", "hevc_cuvid", "vp9_cuvid", "av1_cuvid"].iter().enumerate() {
            if ff.find_decoder_by_name(n).is_null() {
                c.nvdec[i] = false;
            }
        }
    } else {
        c.nvdec = [false; 4];
    }
}

fn probe_vaapi(c: &mut Caps) {
    let (Some(va), Some(vadrm)) = (Lib::open(&["libva.so.2"]), Lib::open(&["libva-drm.so.2"])) else { return };
    let get_display = vadrm.sym("vaGetDisplayDRM");
    let initialize = va.sym("vaInitialize");
    let terminate = va.sym("vaTerminate");
    let max_profiles = va.sym("vaMaxNumProfiles");
    let query_profiles = va.sym("vaQueryConfigProfiles");
    let max_entry = va.sym("vaMaxNumEntrypoints");
    let query_entry = va.sym("vaQueryConfigEntrypoints");
    if [get_display, initialize, terminate, max_profiles, query_profiles, max_entry, query_entry].iter().any(|p| p.is_null()) {
        return;
    }
    let mut best: Option<(usize, String, [bool; 4], [bool; 4])> = None;
    let req_drv = std::env::var("LIBVA_DRIVER_NAME").unwrap_or_default();
    let skip_nvidia = matches!(req_drv.as_str(), "iHD" | "i965" | "radeonsi");
    let mut nodes: Vec<String> = std::fs::read_dir("/dev/dri")
        .map(|d| {
            d.flatten()
                .map(|e| e.path().display().to_string())
                .filter(|p| {
                    if !p.contains("renderD") {
                        return false;
                    }
                    if skip_nvidia {
                        if let Some(name) = std::path::Path::new(p).file_name().and_then(|s| s.to_str()) {
                            let uevent = std::fs::read_to_string(format!("/sys/class/drm/{name}/device/uevent")).unwrap_or_default();
                            if uevent.lines().any(|l| l == "DRIVER=nvidia") {
                                return false;
                            }
                        }
                    }
                    true
                })
                .collect()
        })
        .unwrap_or_default();
    nodes.sort();
    for node in nodes {
        let Ok(cpath) = CString::new(node.clone()) else { continue };
        extern "C" {
            fn open(p: *const c_char, flags: c_int, ...) -> c_int;
            fn close(fd: c_int) -> c_int;
        }
        let fd = unsafe { open(cpath.as_ptr(), 2) };
        if fd < 0 {
            continue;
        }
        let mut dec = [false; 4];
        let mut enc = [false; 4];
        unsafe {
            let gd: unsafe extern "C" fn(c_int) -> *mut c_void = std::mem::transmute(get_display);
            let init: unsafe extern "C" fn(*mut c_void, *mut c_int, *mut c_int) -> c_int = std::mem::transmute(initialize);
            let term: unsafe extern "C" fn(*mut c_void) -> c_int = std::mem::transmute(terminate);
            let mp: unsafe extern "C" fn(*mut c_void) -> c_int = std::mem::transmute(max_profiles);
            let qp: unsafe extern "C" fn(*mut c_void, *mut c_int, *mut c_int) -> c_int = std::mem::transmute(query_profiles);
            let me: unsafe extern "C" fn(*mut c_void) -> c_int = std::mem::transmute(max_entry);
            let qe: unsafe extern "C" fn(*mut c_void, c_int, *mut c_int, *mut c_int) -> c_int = std::mem::transmute(query_entry);
            let dpy = gd(fd);
            let (mut maj, mut min) = (0, 0);
            if !dpy.is_null() && init(dpy, &mut maj, &mut min) == 0 {
                let mut profiles = vec![0 as c_int; mp(dpy).max(1) as usize];
                let mut n = 0;
                if qp(dpy, profiles.as_mut_ptr(), &mut n) == 0 {
                    for &p in &profiles[..n.max(0) as usize] {
                        let codec = match p {
                            6 | 7 | 13 => Some(H264),
                            17 | 18 => Some(HEVC),
                            19..=22 => Some(VP9),
                            32 | 33 => Some(AV1),
                            _ => None,
                        };
                        let Some(codec) = codec else { continue };
                        let mut eps = vec![0 as c_int; me(dpy).max(1) as usize];
                        let mut ne = 0;
                        if qe(dpy, p, eps.as_mut_ptr(), &mut ne) == 0 {
                            for &e in &eps[..ne.max(0) as usize] {
                                match e {
                                    1 => dec[codec] = true,
                                    6..=8 => enc[codec] = true,
                                    _ => {}
                                }
                            }
                        }
                    }
                }
                term(dpy);
            }
            close(fd);
        }
        let score = dec.iter().filter(|b| **b).count() * 2 + enc.iter().filter(|b| **b).count();
        if score > 0 && best.as_ref().map(|b| score > b.0).unwrap_or(true) {
            best = Some((score, node, dec, enc));
        }
    }
    if let Some((_, node, dec, enc)) = best {
        c.vaapi_node = Some(node);
        if let Some(ff) = crate::frameworks::audio::ff::get() {
            // decoding goes through libavcodec's software decoders with a VAAPI device
            c.vaapi_dec = dec;
            for (i, n) in ["h264_vaapi", "hevc_vaapi", "vp9_vaapi", "av1_vaapi"].iter().enumerate() {
                c.vaapi_enc[i] = enc[i] && !ff.find_encoder_by_name(n).is_null();
            }
        }
    }
}

fn probe_nvenc(c: &mut Caps) {
    use crate::frameworks::audio::ff::{self, cc};
    let Some(ff) = ff::get() else { return };
    for (i, n) in ["h264_nvenc", "hevc_nvenc", "", "av1_nvenc"].iter().enumerate() {
        if n.is_empty() {
            continue;
        }
        let codec = ff.find_encoder_by_name(n);
        if codec.is_null() {
            continue;
        }
        unsafe {
            let mut ctx = (ff.avc.avcodec_alloc_context3)(codec);
            if ctx.is_null() {
                continue;
            }
            ff::set_i32(ctx, cc::WIDTH, 256);
            ff::set_i32(ctx, cc::HEIGHT, 256);
            ff::set_i32(ctx, cc::PIX_FMT, ff::pix::NV12);
            ff::set_i32(ctx, cc::TIME_BASE, 1);
            ff::set_i32(ctx, cc::TIME_BASE + 4, 30);
            ff::set_i32(ctx, cc::FRAMERATE, 30);
            ff::set_i32(ctx, cc::FRAMERATE + 4, 1);
            ff::set_i64(ctx, cc::BIT_RATE, 1_000_000);
            if (ff.avc.avcodec_open2)(ctx, codec, std::ptr::null_mut()) >= 0 {
                c.nvenc[i] = true;
            }
            (ff.avc.avcodec_free_context)(&mut ctx);
        }
    }
}
