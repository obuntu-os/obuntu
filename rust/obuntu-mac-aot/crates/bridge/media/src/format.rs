//! CMFormatDescription (audio, video, other): codec fourcc, extensions (avcC/hvcC atoms), dimensions.


use super::cv;
use super::obj::{self, Kind};
use obuntu_bridge_audio::args::swift_entry_addr;
use obuntu_bridge_audio::consts;
use obuntu_bridge_audio::types::Asbd;
use obuntu_bridge_audio::cf::{self, CFTypeRef};
use std::collections::HashMap;

pub const ERR_INVALID_PARAMETER: i32 = -12710;
pub const ERR_ALLOC: i32 = -12711;
pub const ERR_VALUE_NOT_AVAILABLE: i32 = -12718;

pub const fn fcc(s: &[u8; 4]) -> u32 {
    ((s[0] as u32) << 24) | ((s[1] as u32) << 16) | ((s[2] as u32) << 8) | (s[3] as u32)
}
pub const MEDIA_VIDEO: u32 = fcc(b"vide");
pub const MEDIA_AUDIO: u32 = fcc(b"soun");
pub const MEDIA_MUXED: u32 = fcc(b"muxx");
pub const CODEC_H264: u32 = fcc(b"avc1");
pub const CODEC_HEVC: u32 = fcc(b"hvc1");
pub const CODEC_HEVC_HEV1: u32 = fcc(b"hev1");
pub const CODEC_VP9: u32 = fcc(b"vp09");
pub const CODEC_AV1: u32 = fcc(b"av01");
pub const CODEC_JPEG: u32 = fcc(b"jpeg");
pub const CODEC_VP8: u32 = fcc(b"vp08");

pub struct Fmt {
    pub media: u32,
    pub subtype: u32,
    /// CFDictionary (retained) or null.
    pub ext: CFTypeRef,
    pub asbd: Option<Asbd>,
    pub cookie: Vec<u8>,
    pub layout: Vec<u8>,
    pub dims: (i32, i32),
}
unsafe impl Send for Fmt {}
unsafe impl Sync for Fmt {}

impl Drop for Fmt {
    fn drop(&mut self) {
        cf::release(self.ext);
    }
}
/// Deep comparison of two extension dictionaries.
fn ext_equal(a: CFTypeRef, b: CFTypeRef) -> bool {
    if a == b {
        return true;
    }
    if cf::is_dict(a) && cf::is_dict(b) {
        let (x, y) = (cf::dict_pairs(a), cf::dict_pairs(b));
        return x.len() == y.len() && x.iter().all(|(k, v)| {
            let other = cf::dict_get(b, *k);
            !other.is_null() && ext_equal(*v, other)
        });
    }
    if let (Some(x), Some(y)) = (cf::data_bytes(a), cf::data_bytes(b)) {
        return x == y;
    }
    if let (Some(x), Some(y)) = (cf::str_text(a), cf::str_text(b)) {
        return x == y;
    }
    matches!((cf::num_as_f64(a), cf::num_as_f64(b)), (Some(x), Some(y)) if x == y)
}
fn equal(a: CFTypeRef, b: CFTypeRef) -> bool {
    match (obj::get::<Fmt>(a), obj::get::<Fmt>(b)) {
        (Some(x), Some(y)) => x.media == y.media && x.subtype == y.subtype && x.dims == y.dims && x.asbd == y.asbd && x.cookie == y.cookie && ext_equal(x.ext, y.ext),
        _ => false,
    }
}
pub fn fcc_str(v: u32) -> String {
    String::from_utf8_lossy(&v.to_be_bytes()).into_owned()
}
pub fn type_id() -> usize {
    Kind::FormatDescription.type_id()
}

pub fn equal_fmt(a: CFTypeRef, b: CFTypeRef) -> bool {
    equal(a, b)
}

pub fn fmt<'a>(p: CFTypeRef) -> Option<&'a Fmt> {
    obj::get::<Fmt>(p)
}

fn make(f: Fmt) -> CFTypeRef {
    obj::new(Kind::FormatDescription, f)
}

pub fn new_video(codec: u32, w: i32, h: i32, ext: CFTypeRef) -> CFTypeRef {
    cf::retain(ext);
    make(Fmt { media: MEDIA_VIDEO, subtype: codec, ext, asbd: None, cookie: Vec::new(), layout: Vec::new(), dims: (w, h) })
}
pub fn new_audio(asbd: Asbd, cookie: &[u8], layout: &[u8], ext: CFTypeRef) -> CFTypeRef {
    cf::retain(ext);
    make(Fmt { media: MEDIA_AUDIO, subtype: asbd.format_id, ext, asbd: Some(asbd), cookie: cookie.to_vec(), layout: layout.to_vec(), dims: (0, 0) })
}

// ---- extension helpers

fn k(s: &str) -> CFTypeRef {
    cf::str_new(s)
}

/// Colour description keys shared by format descriptions and image buffers.
const COLOR_KEYS: [&str; 3] = ["CVImageBufferColorPrimaries", "CVImageBufferTransferFunction", "CVImageBufferYCbCrMatrix"];

/// Look up `ext[key]` (borrowed).
pub fn ext_get(ext: CFTypeRef, key: &str) -> CFTypeRef {
    if ext.is_null() {
        return std::ptr::null();
    }
    let kk = k(key);
    let v = cf::dict_get(ext, kk);
    cf::release(kk);
    v
}

/// avcC/hvcC bytes from SampleDescriptionExtensionAtoms.
pub fn atom_bytes(ext: CFTypeRef, name: &str) -> Option<(CFTypeRef, Vec<u8>)> {
    let atoms = ext_get(ext, "SampleDescriptionExtensionAtoms");
    if atoms.is_null() {
        return None;
    }
    let d = ext_get(atoms, name);
    if d.is_null() {
        return None;
    }
    Some((d, cf::data_bytes(d)?))
}

fn dict_with(entries: &[(&str, CFTypeRef)]) -> CFTypeRef {
    let ks: Vec<CFTypeRef> = entries.iter().map(|(n, _)| k(n)).collect();
    let vs: Vec<CFTypeRef> = entries.iter().map(|(_, v)| *v).collect();
    let d = cf::dict_from(&ks, &vs);
    for x in ks {
        cf::release(x);
    }
    d
}

fn ext_with_atom(name: &str, bytes: &[u8]) -> CFTypeRef {
    let data = cf::data_new(bytes);
    let atoms = dict_with(&[(name, data)]);
    let ext = dict_with(&[("SampleDescriptionExtensionAtoms", atoms)]);
    cf::release(data);
    cf::release(atoms);
    ext
}

// ---- NAL helpers

pub fn unescape_rbsp(nal: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(nal.len());
    let mut zeros = 0;
    for &b in nal {
        if zeros >= 2 && b == 3 {
            zeros = 0;
            continue;
        }
        out.push(b);
        zeros = if b == 0 { zeros + 1 } else { 0 };
    }
    out
}

pub fn avcc_from_sets(sps: &[&[u8]], pps: &[&[u8]], nal_len: u8) -> Option<Vec<u8>> {
    let s0 = sps.first()?;
    if s0.len() < 4 {
        return None;
    }
    let mut v = vec![1, s0[1], s0[2], s0[3], 0xFC | (nal_len.saturating_sub(1) & 3), 0xE0 | (sps.len() as u8 & 0x1F)];
    for s in sps {
        v.extend_from_slice(&(s.len() as u16).to_be_bytes());
        v.extend_from_slice(s);
    }
    v.push(pps.len() as u8);
    for p in pps {
        v.extend_from_slice(&(p.len() as u16).to_be_bytes());
        v.extend_from_slice(p);
    }
    Some(v)
}

pub fn hvcc_from_sets(sets: &[&[u8]], nal_len: u8) -> Option<Vec<u8>> {
    // classify by type: 32 VPS, 33 SPS, 34 PPS, 39/40 SEI
    let ty = |n: &[u8]| (n.first().copied().unwrap_or(0) >> 1) & 0x3f;
    let sps = sets.iter().find(|s| ty(s) == 33)?;
    let info = hevc_sps(sps)?;
    let rbsp = unescape_rbsp(sps);
    if rbsp.len() < 15 {
        return None;
    }
    let ptl = &rbsp[3..]; // after 2-byte NAL header and 1 byte (vps id, max sub layers, nesting)
    let mut v = Vec::new();
    v.push(1);
    v.push(ptl[0]); // profile space, tier, profile idc
    v.extend_from_slice(&ptl[1..5]); // compat flags
    v.extend_from_slice(&ptl[5..11]); // constraint flags
    v.push(ptl[11]); // level idc
    v.extend_from_slice(&0xF000u16.to_be_bytes());
    v.push(0xFC);
    v.push(0xFC | info.chroma as u8);
    v.push(0xF8 | info.bit_depth_luma.saturating_sub(8) as u8);
    v.push(0xF8 | info.bit_depth_chroma.saturating_sub(8) as u8);
    v.extend_from_slice(&0u16.to_be_bytes());
    v.push((info.temporal_layers as u8 & 7) << 3 | (info.nested as u8) << 2 | (nal_len.saturating_sub(1) & 3));
    let types = [32u8, 33, 34];
    let present: Vec<u8> = types.iter().copied().filter(|t| sets.iter().any(|s| ty(s) == *t)).collect();
    v.push(present.len() as u8);
    for t in present {
        let group: Vec<&&[u8]> = sets.iter().filter(|s| ty(s) == t).collect();
        v.push(0x80 | t);
        v.extend_from_slice(&(group.len() as u16).to_be_bytes());
        for s in group {
            v.extend_from_slice(&(s.len() as u16).to_be_bytes());
            v.extend_from_slice(s);
        }
    }
    Some(v)
}

/// Parameter sets (in order) and the NAL length size out of an avcC.
pub fn parse_avcc(b: &[u8]) -> Option<(Vec<(usize, usize)>, u8)> {
    if b.len() < 7 {
        return None;
    }
    let nal_len = (b[4] & 3) + 1;
    let mut out = Vec::new();
    let mut p = 6;
    let n_sps = (b[5] & 0x1f) as usize;
    for _ in 0..n_sps {
        let l = u16::from_be_bytes([*b.get(p)?, *b.get(p + 1)?]) as usize;
        out.push((p + 2, l));
        p += 2 + l;
    }
    let n_pps = *b.get(p)? as usize;
    p += 1;
    for _ in 0..n_pps {
        let l = u16::from_be_bytes([*b.get(p)?, *b.get(p + 1)?]) as usize;
        out.push((p + 2, l));
        p += 2 + l;
    }
    Some((out, nal_len))
}
pub fn parse_hvcc(b: &[u8]) -> Option<(Vec<(usize, usize)>, u8)> {
    if b.len() < 23 {
        return None;
    }
    let nal_len = (b[21] & 3) + 1;
    let n_arrays = b[22] as usize;
    let mut p = 23;
    let mut out = Vec::new();
    for _ in 0..n_arrays {
        let n = u16::from_be_bytes([*b.get(p + 1)?, *b.get(p + 2)?]) as usize;
        p += 3;
        for _ in 0..n {
            let l = u16::from_be_bytes([*b.get(p)?, *b.get(p + 1)?]) as usize;
            out.push((p + 2, l));
            p += 2 + l;
        }
    }
    Some((out, nal_len))
}

/// Annex-B parameter sets for decoders: from avcC/hvcC, each prefixed with 00 00 00 01.
pub fn annexb_headers(desc: CFTypeRef) -> Vec<u8> {
    let Some(f) = fmt(desc) else { return Vec::new() };
    let name = if f.subtype == CODEC_H264 { "avcC" } else { "hvcC" };
    let Some((_, bytes)) = atom_bytes(f.ext, name) else { return Vec::new() };
    let parsed = if f.subtype == CODEC_H264 { parse_avcc(&bytes) } else { parse_hvcc(&bytes) };
    let mut out = Vec::new();
    if let Some((sets, _)) = parsed {
        for (o, l) in sets {
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(&bytes[o..o + l]);
        }
    }
    out
}
pub fn nal_length_size(desc: CFTypeRef) -> u8 {
    let Some(f) = fmt(desc) else { return 4 };
    let name = if f.subtype == CODEC_H264 { "avcC" } else { "hvcC" };
    atom_bytes(f.ext, name).and_then(|(_, b)| if f.subtype == CODEC_H264 { parse_avcc(&b) } else { parse_hvcc(&b) }).map(|(_, n)| n).unwrap_or(4)
}

// ---- exported functions

pub unsafe extern "C" fn CMFormatDescriptionGetTypeID() -> usize {
    type_id()
}
pub unsafe extern "C" fn CMFormatDescriptionGetMediaType(d: CFTypeRef) -> u32 {
    fmt(d).map(|f| f.media).unwrap_or(0)
}
pub unsafe extern "C" fn CMFormatDescriptionGetMediaSubType(d: CFTypeRef) -> u32 {
    fmt(d).map(|f| f.subtype).unwrap_or(0)
}
pub unsafe extern "C" fn CMFormatDescriptionGetExtensions(d: CFTypeRef) -> CFTypeRef {
    fmt(d).map(|f| f.ext).unwrap_or(std::ptr::null())
}
pub unsafe extern "C" fn CMFormatDescriptionGetExtension(d: CFTypeRef, key: CFTypeRef) -> CFTypeRef {
    let Some(f) = fmt(d) else { return std::ptr::null() };
    if f.ext.is_null() {
        return std::ptr::null();
    }
    cf::dict_get(f.ext, key)
}
pub unsafe extern "C" fn CMFormatDescriptionEqual(a: CFTypeRef, b: CFTypeRef) -> u8 {
    u8::from(equal(a, b))
}
pub unsafe extern "C" fn CMFormatDescriptionCreate(_a: CFTypeRef, media: u32, sub: u32, ext: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    if out.is_null() {
        return ERR_INVALID_PARAMETER;
    }
    cf::retain(ext);
    *out = make(Fmt { media, subtype: sub, ext, asbd: None, cookie: Vec::new(), layout: Vec::new(), dims: (0, 0) });
    0
}

pub unsafe extern "C" fn CMAudioFormatDescriptionCreate(_a: CFTypeRef, asbd: *const Asbd, layout_size: usize, layout: *const u8, cookie_size: usize, cookie: *const u8, ext: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    if asbd.is_null() || out.is_null() {
        return ERR_INVALID_PARAMETER;
    }
    let l = if layout.is_null() { &[][..] } else { std::slice::from_raw_parts(layout, layout_size) };
    let c = if cookie.is_null() { &[][..] } else { std::slice::from_raw_parts(cookie, cookie_size) };
    *out = new_audio(*asbd, c, l, ext);
    0
}
pub unsafe extern "C" fn CMAudioFormatDescriptionGetStreamBasicDescription(d: CFTypeRef) -> *const Asbd {
    match fmt(d).and_then(|f| f.asbd.as_ref()) {
        Some(a) => a as *const Asbd,
        None => std::ptr::null(),
    }
}
pub unsafe extern "C" fn CMAudioFormatDescriptionGetMagicCookie(d: CFTypeRef, size: *mut usize) -> *const u8 {
    match fmt(d) {
        Some(f) if !f.cookie.is_empty() => {
            if !size.is_null() {
                *size = f.cookie.len();
            }
            f.cookie.as_ptr()
        }
        _ => {
            if !size.is_null() {
                *size = 0;
            }
            std::ptr::null()
        }
    }
}
pub unsafe extern "C" fn CMAudioFormatDescriptionGetChannelLayout(d: CFTypeRef, size: *mut usize) -> *const u8 {
    match fmt(d) {
        Some(f) if !f.layout.is_empty() => {
            if !size.is_null() {
                *size = f.layout.len();
            }
            f.layout.as_ptr()
        }
        _ => {
            if !size.is_null() {
                *size = 0;
            }
            std::ptr::null()
        }
    }
}
pub unsafe extern "C" fn CMVideoFormatDescriptionCreate(_a: CFTypeRef, codec: u32, w: i32, h: i32, ext: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    if out.is_null() || w < 0 || h < 0 {
        return ERR_INVALID_PARAMETER;
    }
    *out = new_video(codec, w, h, ext);
    0
}
pub unsafe extern "C" fn CMVideoFormatDescriptionCreateForImageBuffer(_a: CFTypeRef, img: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    if out.is_null() || img.is_null() {
        return ERR_INVALID_PARAMETER;
    }
    let (w, h) = (cv::width(img) as i32, cv::height(img) as i32);
    let colors: Vec<_> = COLOR_KEYS.iter().filter_map(|k| Some((*k, cf::retain(cv::get_attachment(img, k)?.0)))).collect();
    let ext = if colors.is_empty() { std::ptr::null() } else { cf::dict_owned(colors) };
    *out = new_video(cv::pixel_format(img), w, h, ext);
    cf::release(ext);
    0
}
pub unsafe extern "C" fn CMVideoFormatDescriptionMatchesImageBuffer(d: CFTypeRef, img: CFTypeRef) -> u8 {
    match fmt(d) {
        Some(f) => u8::from(f.subtype == cv::pixel_format(img) && f.dims == (cv::width(img) as i32, cv::height(img) as i32)),
        None => 0,
    }
}

pub unsafe extern "C" fn CMVideoFormatDescriptionCreateFromH264ParameterSets(_a: CFTypeRef, count: usize, ptrs: *const *const u8, sizes: *const usize, nal_len: i32, out: *mut CFTypeRef) -> i32 {
    if out.is_null() || ptrs.is_null() || sizes.is_null() || count < 2 || !(1..=4).contains(&nal_len) {
        return ERR_INVALID_PARAMETER;
    }
    let mut sps: Vec<&[u8]> = Vec::new();
    let mut pps: Vec<&[u8]> = Vec::new();
    for i in 0..count {
        let s = std::slice::from_raw_parts(*ptrs.add(i), *sizes.add(i));
        match s.first().map(|b| b & 0x1f) {
            Some(7) => sps.push(s),
            Some(8) => pps.push(s),
            _ => {}
        }
    }
    let Some(avcc) = avcc_from_sets(&sps, &pps, nal_len as u8) else { return ERR_INVALID_PARAMETER };
    let (w, h) = h264_dims(sps[0]).unwrap_or((0, 0));
    let ext = ext_with_atom("avcC", &avcc);
    *out = new_video(CODEC_H264, w, h, ext);
    cf::release(ext);
    0
}
pub unsafe extern "C" fn CMVideoFormatDescriptionCreateFromHEVCParameterSets(_a: CFTypeRef, count: usize, ptrs: *const *const u8, sizes: *const usize, nal_len: i32, ext_in: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    if out.is_null() || ptrs.is_null() || sizes.is_null() || count < 3 || !(1..=4).contains(&nal_len) {
        return ERR_INVALID_PARAMETER;
    }
    let sets: Vec<&[u8]> = (0..count).map(|i| std::slice::from_raw_parts(*ptrs.add(i), *sizes.add(i))).collect();
    let Some(hvcc) = hvcc_from_sets(&sets, nal_len as u8) else { return ERR_INVALID_PARAMETER };
    let info = sets.iter().find_map(|s| hevc_sps(s));
    let Some(info) = info else { return ERR_INVALID_PARAMETER };
    let atoms = ext_with_atom("hvcC", &hvcc);
    let ext = cf::dict_new();
    for (k, v) in cf::dict_pairs(ext_in).into_iter().chain(cf::dict_pairs(atoms)) {
        cf::dict_set(ext, k, v);
    }
    cf::release(atoms);
    *out = new_video(CODEC_HEVC, info.width, info.height, ext);
    cf::release(ext);
    0
}

unsafe fn param_set_at(d: CFTypeRef, idx: usize, name: &str, hevc: bool, ptr_out: *mut *const u8, size_out: *mut usize, count_out: *mut usize, nal_out: *mut i32) -> i32 {
    let Some(f) = fmt(d) else { return ERR_INVALID_PARAMETER };
    let Some((data, bytes)) = atom_bytes(f.ext, name) else { return ERR_VALUE_NOT_AVAILABLE };
    let parsed = if hevc { parse_hvcc(&bytes) } else { parse_avcc(&bytes) };
    let Some((sets, nal)) = parsed else { return ERR_VALUE_NOT_AVAILABLE };
    if !count_out.is_null() {
        *count_out = sets.len();
    }
    if !nal_out.is_null() {
        *nal_out = nal as i32;
    }
    let Some(&(o, l)) = sets.get(idx) else { return ERR_INVALID_PARAMETER };
    let base = obuntu_abi_darwin::sysctl::cf_data_get_byte_ptr(data);
    if base.is_null() {
        return ERR_VALUE_NOT_AVAILABLE;
    }
    if !ptr_out.is_null() {
        *ptr_out = base.add(o);
    }
    if !size_out.is_null() {
        *size_out = l;
    }
    0
}
pub unsafe extern "C" fn CMVideoFormatDescriptionGetH264ParameterSetAtIndex(d: CFTypeRef, idx: usize, p: *mut *const u8, s: *mut usize, c: *mut usize, n: *mut i32) -> i32 {
    param_set_at(d, idx, "avcC", false, p, s, c, n)
}
pub unsafe extern "C" fn CMVideoFormatDescriptionGetHEVCParameterSetAtIndex(d: CFTypeRef, idx: usize, p: *mut *const u8, s: *mut usize, c: *mut usize, n: *mut i32) -> i32 {
    param_set_at(d, idx, "hvcC", true, p, s, c, n)
}

#[repr(C)]
pub struct Dimensions {
    pub width: i32,
    pub height: i32,
}
pub unsafe extern "C" fn CMVideoFormatDescriptionGetDimensions(d: CFTypeRef) -> Dimensions {
    let (w, h) = fmt(d).map(|f| f.dims).unwrap_or((0, 0));
    Dimensions { width: w, height: h }
}
#[repr(C)]
pub struct Size {
    pub w: f64,
    pub h: f64,
}
pub unsafe fn CMVideoFormatDescriptionGetPresentationDimensions(d: CFTypeRef, use_par: u8, use_clean: u8) -> Size {
    let Some(f) = fmt(d) else { return Size { w: 0.0, h: 0.0 } };
    let (mut w, mut h) = (f.dims.0 as f64, f.dims.1 as f64);
    let num = |dict: CFTypeRef, key: &str| -> Option<f64> {
        let v = ext_get(dict, key);
        if v.is_null() { None } else { cf::num_as_f64(v) }
    };
    if use_clean != 0 {
        let clean = ext_get(f.ext, "CVCleanAperture");
        if !clean.is_null() {
            if let (Some(cw), Some(ch)) = (num(clean, "Width"), num(clean, "Height")) {
                w = cw;
                h = ch;
            }
        }
    }
    if use_par != 0 {
        let par = ext_get(f.ext, "CVPixelAspectRatio");
        if !par.is_null() {
            if let (Some(hs), Some(vs)) = (num(par, "HorizontalSpacing"), num(par, "VerticalSpacing")) {
                if hs > 0.0 && vs > 0.0 {
                    w = w * hs / vs;
                }
            }
        }
    }
    Size { w, h }
}
pub unsafe extern "C" fn CMVideoFormatDescriptionGetCodecType(d: CFTypeRef) -> u32 {
    CMFormatDescriptionGetMediaSubType(d)
}

/// Coded width/height from an H.264 SPS NAL (with header byte), cropping applied.
pub fn h264_dims(sps: &[u8]) -> Option<(i32, i32)> {
    let r = unescape_rbsp(sps);
    let mut br = Bits { d: &r, p: 8 };
    let profile = *r.get(1)?;
    br.p += 24; // profile, constraints, level
    br.ue()?;
    let mut chroma = 1;
    if matches!(profile, 100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135) {
        chroma = br.ue()?;
        if chroma == 3 {
            br.u(1)?;
        }
        br.ue()?;
        br.ue()?;
        br.u(1)?;
        if br.u(1)? == 1 {
            let n = if chroma != 3 { 8 } else { 12 };
            for i in 0..n {
                if br.u(1)? == 1 {
                    let size = if i < 6 { 16 } else { 64 };
                    let (mut last, mut next) = (8i32, 8i32);
                    for _ in 0..size {
                        if next != 0 {
                            let delta = br.se()?;
                            next = (last + delta + 256) % 256;
                        }
                        if next != 0 {
                            last = next;
                        }
                    }
                }
            }
        }
    }
    br.ue()?; // log2_max_frame_num
    let poc_type = br.ue()?;
    if poc_type == 0 {
        br.ue()?;
    } else if poc_type == 1 {
        br.u(1)?;
        br.se()?;
        br.se()?;
        let n = br.ue()?;
        for _ in 0..n {
            br.se()?;
        }
    }
    br.ue()?; // max_num_ref_frames
    br.u(1)?;
    let w_mbs = br.ue()? + 1;
    let h_map = br.ue()? + 1;
    let frame_mbs_only = br.u(1)?;
    if frame_mbs_only == 0 {
        br.u(1)?;
    }
    br.u(1)?;
    let (mut cl, mut cr, mut ct, mut cb) = (0, 0, 0, 0);
    if br.u(1)? == 1 {
        cl = br.ue()?;
        cr = br.ue()?;
        ct = br.ue()?;
        cb = br.ue()?;
    }
    let (sub_w, sub_h) = match chroma {
        0 => (1, 1),
        1 => (2, 2),
        2 => (2, 1),
        _ => (1, 1),
    };
    let crop_unit_x = if chroma == 0 { 1 } else { sub_w };
    let crop_unit_y = (if chroma == 0 { 1 } else { sub_h }) * (2 - frame_mbs_only);
    let w = w_mbs * 16 - (cl + cr) * crop_unit_x;
    let h = (2 - frame_mbs_only) * h_map * 16 - (ct + cb) * crop_unit_y;
    Some((w as i32, h as i32))
}

/// What a decoder configuration and a format description need from an HEVC SPS.
#[derive(Debug, PartialEq)]
pub struct HevcSps {
    pub width: i32,
    pub height: i32,
    pub chroma: u32,
    pub bit_depth_luma: u32,
    pub bit_depth_chroma: u32,
    pub temporal_layers: u32,
    pub nested: u32,
}

/// Parses an HEVC SPS NAL unit (with its two header bytes); `None` for other NAL types.
pub fn hevc_sps(nal: &[u8]) -> Option<HevcSps> {
    if (nal.first()? >> 1) & 0x3f != 33 {
        return None;
    }
    let r = unescape_rbsp(nal);
    let mut br = Bits { d: &r, p: 16 };
    br.u(4)?; // VPS id
    let sub_layers = br.u(3)?;
    let nested = br.u(1)?;
    br.p += 88 + 8; // general profile, tier and constraint flags; level
    let mut present = Vec::new();
    for _ in 0..sub_layers {
        present.push((br.u(1)?, br.u(1)?));
    }
    if sub_layers > 0 {
        br.p += 2 * (8 - sub_layers as usize);
    }
    for (profile, level) in present {
        br.p += profile as usize * 88 + level as usize * 8;
    }
    br.ue()?; // SPS id
    let chroma = br.ue()?;
    let separate_planes = if chroma == 3 { br.u(1)? } else { 0 };
    let (mut w, mut h) = (br.ue()?, br.ue()?);
    if br.u(1)? == 1 {
        let crop = [br.ue()?, br.ue()?, br.ue()?, br.ue()?];
        let (sub_w, sub_h) = match (chroma, separate_planes) {
            (1, _) => (2, 2),
            (2, _) => (2, 1),
            _ => (1, 1),
        };
        w = w.checked_sub((crop[0] + crop[1]) * sub_w)?;
        h = h.checked_sub((crop[2] + crop[3]) * sub_h)?;
    }
    let (bit_depth_luma, bit_depth_chroma) = (br.ue()? + 8, br.ue()? + 8);
    Some(HevcSps { width: w as i32, height: h as i32, chroma, bit_depth_luma, bit_depth_chroma, temporal_layers: sub_layers + 1, nested })
}

struct Bits<'a> {
    d: &'a [u8],
    p: usize,
}
impl Bits<'_> {
    fn u(&mut self, n: usize) -> Option<u32> {
        let mut v = 0u32;
        for _ in 0..n {
            let byte = *self.d.get(self.p / 8)?;
            v = (v << 1) | ((byte >> (7 - self.p % 8)) & 1) as u32;
            self.p += 1;
        }
        Some(v)
    }
    fn ue(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while self.u(1)? == 0 {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        Some((1u32 << zeros) - 1 + if zeros > 0 { self.u(zeros)? } else { 0 })
    }
    fn se(&mut self) -> Option<i32> {
        let v = self.ue()?;
        Some(if v & 1 == 1 { v.div_ceil(2) as i32 } else { -((v / 2) as i32) })
    }
}

const STRINGS: &[(&str, &str)] = &[
    ("_kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms", "SampleDescriptionExtensionAtoms"),
    ("_kCMFormatDescriptionExtension_FormatName", "FormatName"),
    ("_kCMFormatDescriptionExtension_Depth", "Depth"),
    ("_kCMFormatDescriptionExtension_FullRangeVideo", "FullRangeVideo"),
    ("_kCMFormatDescriptionExtension_MasteringDisplayColorVolume", "MasteringDisplayColorVolume"),
    ("_kCMFormatDescriptionExtension_ContentLightLevelInfo", "ContentLightLevelInfo"),
    ("_kCMFormatDescriptionExtension_ColorPrimaries", "CVImageBufferColorPrimaries"),
    ("_kCMFormatDescriptionExtension_TransferFunction", "CVImageBufferTransferFunction"),
    ("_kCMFormatDescriptionExtension_YCbCrMatrix", "CVImageBufferYCbCrMatrix"),
    ("_kCMFormatDescriptionExtension_VerbatimSampleDescription", "VerbatimSampleDescription"),
    ("_kCMFormatDescriptionExtension_OriginalCompressionSettings", "OriginalCompressionSettings"),
    ("_kCMFormatDescriptionColorPrimaries_ITU_R_709_2", "ITU_R_709_2"),
    ("_kCMFormatDescriptionColorPrimaries_P3_D65", "P3_D65"),
    ("_kCMFormatDescriptionColorPrimaries_DCI_P3", "DCI_P3"),
    ("_kCMFormatDescriptionColorPrimaries_ITU_R_2020", "ITU_R_2020"),
    ("_kCMFormatDescriptionColorPrimaries_SMPTE_C", "SMPTE_C"),
    ("_kCMFormatDescriptionColorPrimaries_EBU_3213", "EBU_3213"),
    ("_kCMFormatDescriptionTransferFunction_ITU_R_709_2", "ITU_R_709_2"),
    ("_kCMFormatDescriptionTransferFunction_ITU_R_2020", "ITU_R_2020"),
    ("_kCMFormatDescriptionTransferFunction_ITU_R_2100_HLG", "ITU_R_2100_HLG"),
    ("_kCMFormatDescriptionTransferFunction_SMPTE_ST_2084_PQ", "SMPTE_ST_2084_PQ"),
    ("_kCMFormatDescriptionTransferFunction_SMPTE_ST_428_1", "SMPTE_ST_428_1"),
    ("_kCMFormatDescriptionTransferFunction_sRGB", "IEC_sRGB"),
    ("_kCMFormatDescriptionTransferFunction_Linear", "Linear"),
    ("_kCMFormatDescriptionTransferFunction_UseGamma", "UseGamma"),
    ("_kCMFormatDescriptionYCbCrMatrix_ITU_R_709_2", "ITU_R_709_2"),
    ("_kCMFormatDescriptionYCbCrMatrix_ITU_R_601_4", "ITU_R_601_4"),
    ("_kCMFormatDescriptionYCbCrMatrix_ITU_R_2020", "ITU_R_2020"),
    ("_kCMFormatDescriptionExtension_PixelAspectRatio", "CVPixelAspectRatio"),
    ("_kCMFormatDescriptionExtension_CleanAperture", "CVCleanAperture"),
    ("_kCMFormatDescriptionExtension_FieldCount", "CVFieldCount"),
    ("_kCMFormatDescriptionExtension_GammaLevel", "CVImageBufferGammaLevel"),
];

obuntu_bridge_audio::by_value! {
    obuntu_cmvideo_presentation_dimensions: |a| { let (d, par, clean) = (a.int() as CFTypeRef, a.int() as u8, a.int() as u8); let s = unsafe { CMVideoFormatDescriptionGetPresentationDimensions(d, par, clean) }; a.ret_f64(&[s.w, s.h]); }
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    consts::register_strings(syms, STRINGS);
    let entries: &[(&'static str, *const ())] = &[
        ("_CMFormatDescriptionGetTypeID", CMFormatDescriptionGetTypeID as *const ()),
        ("_CMFormatDescriptionGetMediaType", CMFormatDescriptionGetMediaType as *const ()),
        ("_CMFormatDescriptionGetMediaSubType", CMFormatDescriptionGetMediaSubType as *const ()),
        ("_CMFormatDescriptionGetExtensions", CMFormatDescriptionGetExtensions as *const ()),
        ("_CMFormatDescriptionGetExtension", CMFormatDescriptionGetExtension as *const ()),
        ("_CMFormatDescriptionEqual", CMFormatDescriptionEqual as *const ()),
        ("_CMFormatDescriptionCreate", CMFormatDescriptionCreate as *const ()),
        ("_CMAudioFormatDescriptionCreate", CMAudioFormatDescriptionCreate as *const ()),
        ("_CMAudioFormatDescriptionGetStreamBasicDescription", CMAudioFormatDescriptionGetStreamBasicDescription as *const ()),
        ("_CMAudioFormatDescriptionGetMagicCookie", CMAudioFormatDescriptionGetMagicCookie as *const ()),
        ("_CMAudioFormatDescriptionGetChannelLayout", CMAudioFormatDescriptionGetChannelLayout as *const ()),
        ("_CMVideoFormatDescriptionCreate", CMVideoFormatDescriptionCreate as *const ()),
        ("_CMVideoFormatDescriptionCreateForImageBuffer", CMVideoFormatDescriptionCreateForImageBuffer as *const ()),
        ("_CMVideoFormatDescriptionMatchesImageBuffer", CMVideoFormatDescriptionMatchesImageBuffer as *const ()),
        ("_CMVideoFormatDescriptionCreateFromH264ParameterSets", CMVideoFormatDescriptionCreateFromH264ParameterSets as *const ()),
        ("_CMVideoFormatDescriptionCreateFromHEVCParameterSets", CMVideoFormatDescriptionCreateFromHEVCParameterSets as *const ()),
        ("_CMVideoFormatDescriptionGetH264ParameterSetAtIndex", CMVideoFormatDescriptionGetH264ParameterSetAtIndex as *const ()),
        ("_CMVideoFormatDescriptionGetHEVCParameterSetAtIndex", CMVideoFormatDescriptionGetHEVCParameterSetAtIndex as *const ()),
        ("_CMVideoFormatDescriptionGetDimensions", CMVideoFormatDescriptionGetDimensions as *const ()),
        ("_CMVideoFormatDescriptionGetCodecType", CMVideoFormatDescriptionGetCodecType as *const ()),
    ];
    syms.extend(entries.iter().map(|&(name, f)| (name, f as usize)));
    syms.insert("_CMVideoFormatDescriptionGetPresentationDimensions", swift_entry_addr!(obuntu_cmvideo_presentation_dimensions));
}

#[cfg(test)]
mod tests {
    use super::*;

    // SPS/PPS of a 320x240 Baseline stream (x264).
    const SPS: [u8; 24] = [0x67, 0x42, 0xc0, 0x0b, 0xd9, 0x01, 0x41, 0xfb, 0x01, 0x10, 0x00, 0x00, 0x03, 0x00, 0x10, 0x00, 0x00, 0x03, 0x01, 0x40, 0xf1, 0x42, 0xa4, 0x80];
    const PPS: [u8; 5] = [0x68, 0xcb, 0x83, 0xcb, 0x20];

    #[test]
    fn h264_parameter_sets_round_trip() {
        let ptrs = [SPS.as_ptr(), PPS.as_ptr()];
        let sizes = [SPS.len(), PPS.len()];
        let mut d = std::ptr::null();
        unsafe {
            assert_eq!(CMVideoFormatDescriptionCreateFromH264ParameterSets(std::ptr::null(), 2, ptrs.as_ptr(), sizes.as_ptr(), 4, &mut d), 0);
            assert_eq!(CMFormatDescriptionGetMediaType(d), MEDIA_VIDEO);
            assert_eq!(CMFormatDescriptionGetMediaSubType(d), CODEC_H264);
            let (mut p, mut s, mut c, mut n) = (std::ptr::null(), 0usize, 0usize, 0i32);
            assert_eq!(CMVideoFormatDescriptionGetH264ParameterSetAtIndex(d, 1, &mut p, &mut s, &mut c, &mut n), 0);
            assert_eq!((s, c, n), (5, 2, 4));
            assert_eq!(std::slice::from_raw_parts(p, s), &PPS);
            assert_eq!(CMVideoFormatDescriptionGetH264ParameterSetAtIndex(d, 5, &mut p, &mut s, &mut c, &mut n), ERR_INVALID_PARAMETER);
            let dim = CMVideoFormatDescriptionGetDimensions(d);
            assert_eq!((dim.width, dim.height), (320, 240));
            let ah = annexb_headers(d);
            assert_eq!(&ah[..5], &[0, 0, 0, 1, 0x67]);
            assert_eq!(nal_length_size(d), 4);
            cf::release(d);
        }
    }

    #[test]
    fn audio_description_keeps_asbd_and_cookie() {
        let a = Asbd::pcm_f32(48000.0, 2, true);
        let mut d = std::ptr::null();
        unsafe {
            assert_eq!(CMAudioFormatDescriptionCreate(std::ptr::null(), &a, 0, std::ptr::null(), 3, [1u8, 2, 3].as_ptr(), std::ptr::null(), &mut d), 0);
            assert_eq!(CMFormatDescriptionGetMediaType(d), MEDIA_AUDIO);
            assert_eq!(CMFormatDescriptionGetMediaSubType(d), obuntu_bridge_audio::types::F_LPCM);
            let got = *CMAudioFormatDescriptionGetStreamBasicDescription(d);
            assert_eq!(got, a);
            let mut n = 0usize;
            let c = CMAudioFormatDescriptionGetMagicCookie(d, &mut n);
            assert_eq!((n, *c.add(2)), (3, 3));
            cf::release(d);
        }
    }
}
