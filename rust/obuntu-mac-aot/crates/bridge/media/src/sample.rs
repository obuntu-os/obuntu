//! CMSampleBuffer: data buffer or image buffer + format description + timing + attachments.


use super::block;
use super::cv;
use super::format;
use super::obj::{self, lock, Kind};
use obuntu_bridge_audio::args::swift_entry_addr;
use obuntu_bridge_audio::guest;
use std::collections::HashMap;
use super::time::{self, CMTime};
use obuntu_bridge_audio::consts;
use obuntu_bridge_audio::types::{AudioBuffer, AudioBufferList};
use obuntu_bridge_audio::cf::{self, CFTypeRef};
use std::sync::Mutex;

pub const ERR_ALLOC: i32 = -12730;
pub const ERR_REQUIRED_PARAM: i32 = -12731;
pub const ERR_ALREADY_HAS_DATA: i32 = -12732;
pub const ERR_NOT_READY: i32 = -12733;
pub const ERR_INDEX_RANGE: i32 = -12734;
pub const ERR_NO_SIZES: i32 = -12735;
pub const ERR_NO_TIMING: i32 = -12736;
pub const ERR_ARRAY_TOO_SMALL: i32 = -12737;
pub const ERR_INVALID_ENTRY_COUNT: i32 = -12738;
pub const ERR_BAD_TIMING: i32 = -12740;
pub const ERR_INVALID_MEDIA_TYPE: i32 = -12741;
pub const ERR_INVALID_SAMPLE_DATA: i32 = -12742;
pub const ERR_INVALIDATED: i32 = -12744;

/// CMSampleTimingInfo: duration, presentationTimeStamp, decodeTimeStamp.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Timing {
    pub duration: CMTime,
    pub pts: CMTime,
    pub dts: CMTime,
}

pub struct Body {
    pub block: CFTypeRef,
    pub image: CFTypeRef,
    pub fmt: CFTypeRef,
    pub n: usize,
    pub timing: Vec<Timing>,
    pub sizes: Vec<usize>,
    pub ready: bool,
    pub valid: bool,
    pub attach: CFTypeRef,
    pub out_pts: Option<CMTime>,
    pub make_ready: (u64, u64),
}
pub struct Sample {
    pub b: Mutex<Body>,
}
unsafe impl Send for Sample {}
unsafe impl Sync for Sample {}

impl Drop for Sample {
    fn drop(&mut self) {
        let b = self.b.get_mut().unwrap_or_else(|e| e.into_inner());
        b.release_data();
        cf::release(b.fmt);
        cf::release(b.attach);
    }
}
impl Body {
    fn release_data(&mut self) {
        cf::release(std::mem::replace(&mut self.block, std::ptr::null()));
        cv::release(std::mem::replace(&mut self.image, std::ptr::null()));
    }
}
pub fn type_id() -> usize {
    Kind::SampleBuffer.type_id()
}

pub fn with<R>(p: CFTypeRef, f: impl FnOnce(&mut Body) -> R) -> Option<R> {
    obj::get::<Sample>(p).map(|s| f(&mut lock(&s.b)))
}

#[allow(clippy::too_many_arguments)]
pub fn create(block: CFTypeRef, image: CFTypeRef, fmt: CFTypeRef, n: usize, timing: Vec<Timing>, sizes: Vec<usize>, ready: bool, make_ready: (u64, u64)) -> CFTypeRef {
    cf::retain(block);
    cf::retain(fmt);
    if !image.is_null() {
        cv::retain(image);
    }
    obj::new(Kind::SampleBuffer, Sample { b: Mutex::new(Body { block, image, fmt, n, timing, sizes, ready, valid: true, attach: std::ptr::null(), out_pts: None, make_ready }) })
}

pub fn pts(p: CFTypeRef) -> CMTime {
    with(p, |b| sample_timing(b, 0).map(|t| t.pts)).flatten().unwrap_or(time::INVALID)
}

fn sample_timing(b: &Body, idx: usize) -> Option<Timing> {
    if b.timing.is_empty() {
        return None;
    }
    if b.timing.len() == 1 {
        let t = b.timing[0];
        if idx == 0 || b.n <= 1 {
            return Some(t);
        }
        let step = time::CMTimeMultiply(t.duration, idx as i32);
        return Some(Timing { duration: t.duration, pts: time::CMTimeAdd(t.pts, step), dts: if t.dts.is_valid() { time::CMTimeAdd(t.dts, step) } else { t.dts } });
    }
    b.timing.get(idx).copied()
}

// ---- creation

unsafe fn read_timing(count: i64, p: *const Timing) -> Vec<Timing> {
    if p.is_null() || count <= 0 {
        return Vec::new();
    }
    (0..count as usize).map(|i| *p.add(i)).collect()
}
unsafe fn read_sizes(count: i64, p: *const usize) -> Vec<usize> {
    if p.is_null() || count <= 0 {
        return Vec::new();
    }
    (0..count as usize).map(|i| *p.add(i)).collect()
}

pub unsafe extern "C" fn CMSampleBufferCreate(_a: CFTypeRef, data: CFTypeRef, ready: u8, cb: u64, refcon: u64, fmt: CFTypeRef, n: i64, nt: i64, timing: *const Timing, ns: i64, sizes: *const usize, out: *mut CFTypeRef) -> i32 {
    if out.is_null() || n < 0 {
        return ERR_REQUIRED_PARAM;
    }
    if nt != 0 && nt != 1 && nt != n {
        return ERR_INVALID_ENTRY_COUNT;
    }
    if ns != 0 && ns != 1 && ns != n {
        return ERR_INVALID_ENTRY_COUNT;
    }
    *out = create(data, std::ptr::null(), fmt, n as usize, read_timing(nt, timing), read_sizes(ns, sizes), ready != 0, (cb, refcon));
    0
}
pub unsafe extern "C" fn CMSampleBufferCreateReady(a: CFTypeRef, data: CFTypeRef, fmt: CFTypeRef, n: i64, nt: i64, timing: *const Timing, ns: i64, sizes: *const usize, out: *mut CFTypeRef) -> i32 {
    CMSampleBufferCreate(a, data, 1, 0, 0, fmt, n, nt, timing, ns, sizes, out)
}
pub unsafe extern "C" fn CMSampleBufferCreateForImageBuffer(_a: CFTypeRef, img: CFTypeRef, ready: u8, cb: u64, refcon: u64, fmt: CFTypeRef, timing: *const Timing, out: *mut CFTypeRef) -> i32 {
    if out.is_null() || img.is_null() || timing.is_null() {
        return ERR_REQUIRED_PARAM;
    }
    *out = create(std::ptr::null(), img, fmt, 1, vec![*timing], Vec::new(), ready != 0, (cb, refcon));
    0
}
pub unsafe extern "C" fn CMSampleBufferCreateReadyWithImageBuffer(a: CFTypeRef, img: CFTypeRef, fmt: CFTypeRef, timing: *const Timing, out: *mut CFTypeRef) -> i32 {
    CMSampleBufferCreateForImageBuffer(a, img, 1, 0, 0, fmt, timing, out)
}
/// Copies share the source's buffer-level and per-sample attachments.
fn copy_attachments(src: CFTypeRef, dst: CFTypeRef) {
    obj::copy_attachments(src, dst);
    let list = with(src, |b| b.attach).unwrap_or(std::ptr::null());
    if list.is_null() {
        return;
    }
    let dicts: Vec<CFTypeRef> = cf::arr_values(list)
        .into_iter()
        .map(|d| {
            let copy = cf::dict_new();
            for (k, v) in cf::dict_pairs(d) {
                cf::dict_set(copy, k, v);
            }
            copy
        })
        .collect();
    let arr = cf::arr_new(&dicts);
    for d in dicts {
        cf::release(d);
    }
    with(dst, |b| b.attach = arr);
}

pub unsafe extern "C" fn CMSampleBufferCreateCopy(_a: CFTypeRef, src: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    if out.is_null() {
        return ERR_REQUIRED_PARAM;
    }
    let Some((blk, img, fmt, n, t, s, r)) = with(src, |b| (b.block, b.image, b.fmt, b.n, b.timing.clone(), b.sizes.clone(), b.ready)) else { return ERR_REQUIRED_PARAM };
    *out = create(blk, img, fmt, n, t, s, r, (0, 0));
    copy_attachments(src, *out);
    0
}
pub unsafe extern "C" fn CMSampleBufferCreateCopyWithNewTiming(_a: CFTypeRef, src: CFTypeRef, nt: i64, timing: *const Timing, out: *mut CFTypeRef) -> i32 {
    if out.is_null() {
        return ERR_REQUIRED_PARAM;
    }
    let Some((blk, img, fmt, n, s, r)) = with(src, |b| (b.block, b.image, b.fmt, b.n, b.sizes.clone(), b.ready)) else { return ERR_REQUIRED_PARAM };
    *out = create(blk, img, fmt, n, read_timing(nt, timing), s, r, (0, 0));
    copy_attachments(src, *out);
    0
}

pub unsafe extern "C" fn CMSampleBufferGetTypeID() -> usize {
    type_id()
}
pub unsafe extern "C" fn CMSampleBufferGetDataBuffer(p: CFTypeRef) -> CFTypeRef {
    with(p, |b| b.block).unwrap_or(std::ptr::null())
}
pub unsafe extern "C" fn CMSampleBufferSetDataBuffer(p: CFTypeRef, blk: CFTypeRef) -> i32 {
    match with(p, |b| {
        if !b.block.is_null() {
            return ERR_ALREADY_HAS_DATA;
        }
        cf::retain(blk);
        b.block = blk;
        b.ready = true;
        0
    }) {
        Some(r) => r,
        None => ERR_REQUIRED_PARAM,
    }
}
pub unsafe extern "C" fn CMSampleBufferGetImageBuffer(p: CFTypeRef) -> CFTypeRef {
    with(p, |b| b.image).unwrap_or(std::ptr::null())
}
pub unsafe extern "C" fn CMSampleBufferGetFormatDescription(p: CFTypeRef) -> CFTypeRef {
    with(p, |b| b.fmt).unwrap_or(std::ptr::null())
}
pub unsafe extern "C" fn CMSampleBufferGetNumSamples(p: CFTypeRef) -> i64 {
    with(p, |b| b.n as i64).unwrap_or(0)
}
pub unsafe extern "C" fn CMSampleBufferDataIsReady(p: CFTypeRef) -> u8 {
    with(p, |b| u8::from(b.ready)).unwrap_or(0)
}
pub unsafe extern "C" fn CMSampleBufferSetDataReady(p: CFTypeRef) -> i32 {
    with(p, |b| b.ready = true).map_or(ERR_REQUIRED_PARAM, |_| 0)
}
pub unsafe extern "C" fn CMSampleBufferMakeDataReady(p: CFTypeRef) -> i32 {
    let cb = with(p, |b| (b.ready, b.make_ready)).unwrap_or((false, (0, 0)));
    if cb.0 {
        return 0;
    }
    if (cb.1).0 != 0 {
        let r = guest::call((cb.1).0, &[p as u64, (cb.1).1]) as i32;
        if r == 0 {
            with(p, |b| b.ready = true);
        }
        return r;
    }
    ERR_NOT_READY
}
pub unsafe extern "C" fn CMSampleBufferIsValid(p: CFTypeRef) -> u8 {
    with(p, |b| u8::from(b.valid)).unwrap_or(0)
}
pub unsafe extern "C" fn CMSampleBufferInvalidate(p: CFTypeRef) -> i32 {
    // The buffer gives up its data at once instead of when its last reference goes.
    with(p, |b| {
        b.valid = false;
        b.release_data();
    })
    .map_or(ERR_REQUIRED_PARAM, |_| 0)
}
pub unsafe extern "C" fn CMSampleBufferGetTotalSampleSize(p: CFTypeRef) -> usize {
    with(p, |b| {
        if b.sizes.is_empty() {
            if b.block.is_null() { 0 } else { block::len(b.block) }
        } else if b.sizes.len() == 1 && b.n > 1 {
            b.sizes[0] * b.n
        } else {
            b.sizes.iter().sum()
        }
    })
    .unwrap_or(0)
}
pub unsafe extern "C" fn CMSampleBufferGetSampleSize(p: CFTypeRef, idx: i64) -> usize {
    with(p, |b| {
        if idx < 0 || idx as usize >= b.n.max(1) {
            return 0;
        }
        if b.sizes.is_empty() {
            return if b.n <= 1 && !b.block.is_null() { block::len(b.block) } else { 0 };
        }
        if b.sizes.len() == 1 { b.sizes[0] } else { b.sizes[idx as usize] }
    })
    .unwrap_or(0)
}
pub unsafe extern "C" fn CMSampleBufferGetSampleSizeArray(p: CFTypeRef, cap: i64, out: *mut usize, needed: *mut i64) -> i32 {
    let Some(s) = with(p, |b| b.sizes.clone()) else { return ERR_REQUIRED_PARAM };
    if !needed.is_null() {
        *needed = s.len() as i64;
    }
    if s.is_empty() {
        return ERR_NO_SIZES;
    }
    if out.is_null() {
        return 0;
    }
    if (cap as usize) < s.len() {
        return ERR_ARRAY_TOO_SMALL;
    }
    for (i, v) in s.iter().enumerate() {
        *out.add(i) = *v;
    }
    0
}
pub unsafe fn CMSampleBufferGetPresentationTimeStamp(p: CFTypeRef) -> CMTime {
    pts(p)
}
pub unsafe fn CMSampleBufferGetDecodeTimeStamp(p: CFTypeRef) -> CMTime {
    with(p, |b| sample_timing(b, 0).map(|t| t.dts)).flatten().unwrap_or(time::INVALID)
}
pub unsafe fn CMSampleBufferGetDuration(p: CFTypeRef) -> CMTime {
    with(p, |b| {
        if b.timing.is_empty() {
            return time::INVALID;
        }
        if b.timing.len() == 1 {
            return time::CMTimeMultiply(b.timing[0].duration, b.n.max(1) as i32);
        }
        b.timing.iter().fold(time::ZERO, |acc, t| time::CMTimeAdd(acc, t.duration))
    })
    .unwrap_or(time::INVALID)
}
pub unsafe fn CMSampleBufferGetOutputPresentationTimeStamp(p: CFTypeRef) -> CMTime {
    with(p, |b| b.out_pts.or_else(|| sample_timing(b, 0).map(|t| t.pts))).flatten().unwrap_or(time::INVALID)
}
pub unsafe fn CMSampleBufferSetOutputPresentationTimeStamp(p: CFTypeRef, t: CMTime) -> i32 {
    with(p, |b| b.out_pts = Some(t)).map_or(ERR_REQUIRED_PARAM, |_| 0)
}
pub unsafe fn CMSampleBufferGetOutputDuration(p: CFTypeRef) -> CMTime {
    CMSampleBufferGetDuration(p)
}
pub unsafe extern "C" fn CMSampleBufferGetSampleTimingInfo(p: CFTypeRef, idx: i64, out: *mut Timing) -> i32 {
    if out.is_null() {
        return ERR_REQUIRED_PARAM;
    }
    match with(p, |b| {
        if idx < 0 || idx as usize >= b.n.max(1) {
            return Err(ERR_INDEX_RANGE);
        }
        sample_timing(b, idx as usize).ok_or(ERR_NO_TIMING)
    }) {
        Some(Ok(t)) => {
            *out = t;
            0
        }
        Some(Err(e)) => e,
        None => ERR_REQUIRED_PARAM,
    }
}
pub unsafe extern "C" fn CMSampleBufferGetNumSampleTimingEntries(p: CFTypeRef, needed: *mut i64) -> i32 {
    if let Some(n) = with(p, |b| b.timing.len()) {
        if !needed.is_null() {
            *needed = n as i64;
        }
        return 0;
    }
    ERR_REQUIRED_PARAM
}
pub unsafe extern "C" fn CMSampleBufferGetSampleTimingInfoArray(p: CFTypeRef, cap: i64, out: *mut Timing, needed: *mut i64) -> i32 {
    let Some(t) = with(p, |b| b.timing.clone()) else { return ERR_REQUIRED_PARAM };
    if !needed.is_null() {
        *needed = t.len() as i64;
    }
    if t.is_empty() {
        return ERR_NO_TIMING;
    }
    if out.is_null() {
        return 0;
    }
    if (cap as usize) < t.len() {
        return ERR_ARRAY_TOO_SMALL;
    }
    for (i, v) in t.iter().enumerate() {
        *out.add(i) = *v;
    }
    0
}

pub unsafe extern "C" fn CMSampleBufferGetSampleAttachmentsArray(p: CFTypeRef, create_if: u8) -> CFTypeRef {
    let Some((existing, n)) = with(p, |b| (b.attach, b.n.max(1))) else { return std::ptr::null() };
    if !existing.is_null() {
        return existing;
    }
    if create_if == 0 {
        return std::ptr::null();
    }
    let dicts: Vec<CFTypeRef> = (0..n).map(|_| cf::dict_new()).collect();
    let arr = cf::arr_new(&dicts);
    for d in dicts {
        cf::release(d);
    }
    with(p, |b| b.attach = arr);
    arr
}

pub unsafe extern "C" fn CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer(p: CFTypeRef, needed: *mut usize, abl: *mut AudioBufferList, abl_size: usize, _a1: CFTypeRef, _a2: CFTypeRef, _flags: u32, blk_out: *mut CFTypeRef) -> i32 {
    let Some((blk, fmt)) = with(p, |b| (b.block, b.fmt)) else { return ERR_REQUIRED_PARAM };
    let Some(f) = format::fmt(fmt) else { return ERR_INVALID_MEDIA_TYPE };
    let Some(a) = f.asbd else { return ERR_INVALID_MEDIA_TYPE };
    if blk.is_null() {
        return ERR_NOT_READY;
    }
    let nbuf = if a.flags & obuntu_bridge_audio::types::FF_NON_INTERLEAVED != 0 { a.channels.max(1) as usize } else { 1 };
    let need = 8 + 16 * nbuf;
    if !needed.is_null() {
        *needed = need;
    }
    if abl.is_null() {
        return 0;
    }
    if abl_size < need {
        return ERR_ARRAY_TOO_SMALL;
    }
    // contiguous data
    let total = block::len(blk);
    let (ptr, avail) = match block::pointer_at(blk, 0) {
        Some(x) => x,
        None => return ERR_NOT_READY,
    };
    let (data, keep) = if avail >= total {
        cf::retain(blk);
        (ptr, blk)
    } else {
        let mut c = std::ptr::null();
        block::CMBlockBufferCreateContiguous(std::ptr::null(), blk, std::ptr::null(), std::ptr::null(), 0, 0, 0, &mut c);
        match block::pointer_at(c, 0) {
            Some((p2, _)) => (p2, c),
            None => return ERR_NOT_READY,
        }
    };
    (*abl).n = nbuf as u32;
    let bufs = AudioBufferList::buffers(abl);
    let per = total / nbuf;
    for (i, b) in bufs.iter_mut().enumerate() {
        *b = AudioBuffer { channels: if nbuf == 1 { a.channels } else { 1 }, size: per as u32, data: data.add(i * per) };
    }
    if !blk_out.is_null() {
        *blk_out = keep;
    } else {
        cf::release(keep);
    }
    0
}

pub unsafe extern "C" fn CMSampleBufferCopyPCMDataIntoAudioBufferList(p: CFTypeRef, frame_off: i32, n_frames: i32, abl: *mut AudioBufferList) -> i32 {
    let Some((blk, fmt)) = with(p, |b| (b.block, b.fmt)) else { return ERR_REQUIRED_PARAM };
    let Some(a) = format::fmt(fmt).and_then(|f| f.asbd) else { return ERR_INVALID_MEDIA_TYPE };
    let Some(data) = block::bytes(blk) else { return ERR_NOT_READY };
    let bpf = a.bytes_per_frame.max(1) as usize;
    let nbuf = if a.flags & obuntu_bridge_audio::types::FF_NON_INTERLEAVED != 0 { a.channels.max(1) as usize } else { 1 };
    let total_frames = data.len() / (bpf * nbuf);
    if frame_off < 0 || n_frames < 0 || frame_off as usize + n_frames as usize > total_frames {
        return ERR_INDEX_RANGE;
    }
    let bufs = AudioBufferList::buffers(abl);
    for (i, b) in bufs.iter_mut().enumerate().take(nbuf) {
        let per_plane = total_frames * bpf;
        let src = &data[i * per_plane + frame_off as usize * bpf..i * per_plane + (frame_off as usize + n_frames as usize) * bpf];
        if (b.size as usize) < src.len() || b.data.is_null() {
            return ERR_ARRAY_TOO_SMALL;
        }
        std::ptr::copy_nonoverlapping(src.as_ptr(), b.data, src.len());
        b.size = src.len() as u32;
    }
    0
}

const STRINGS: &[(&str, &str)] = &[
    ("_kCMSampleAttachmentKey_NotSync", "NotSync"),
    ("_kCMSampleAttachmentKey_PartialSync", "PartialSync"),
    ("_kCMSampleAttachmentKey_HasRedundantCoding", "HasRedundantCoding"),
    ("_kCMSampleAttachmentKey_IsDependedOnByOthers", "IsDependedOnByOthers"),
    ("_kCMSampleAttachmentKey_DependsOnOthers", "DependsOnOthers"),
    ("_kCMSampleAttachmentKey_EarlierDisplayTimesAllowed", "EarlierDisplayTimesAllowed"),
    ("_kCMSampleAttachmentKey_DisplayImmediately", "DisplayImmediately"),
    ("_kCMSampleAttachmentKey_DoNotDisplay", "DoNotDisplay"),
    ("_kCMSampleBufferAttachmentKey_ResetDecoderBeforeDecoding", "ResetDecoderBeforeDecoding"),
    ("_kCMSampleBufferAttachmentKey_DrainAfterDecoding", "DrainAfterDecoding"),
    ("_kCMSampleBufferAttachmentKey_PostNotificationWhenConsumed", "PostNotificationWhenConsumed"),
    ("_kCMSampleBufferAttachmentKey_ResumeOutput", "ResumeOutput"),
    ("_kCMSampleBufferAttachmentKey_TransitionID", "TransitionID"),
    ("_kCMSampleBufferAttachmentKey_TrimDurationAtStart", "TrimDurationAtStart"),
    ("_kCMSampleBufferAttachmentKey_TrimDurationAtEnd", "TrimDurationAtEnd"),
    ("_kCMSampleBufferAttachmentKey_SpeedMultiplier", "SpeedMultiplier"),
    ("_kCMSampleBufferAttachmentKey_Reverse", "Reverse"),
    ("_kCMSampleBufferAttachmentKey_FillDiscontinuitiesWithSilence", "FillDiscontinuitiesWithSilence"),
    ("_kCMSampleBufferAttachmentKey_EmptyMedia", "EmptyMedia"),
    ("_kCMSampleBufferAttachmentKey_PermanentEmptyMedia", "PermanentEmptyMedia"),
    ("_kCMSampleBufferAttachmentKey_DisplayEmptyMediaImmediately", "DisplayEmptyMediaImmediately"),
    ("_kCMSampleBufferAttachmentKey_EndsPreviousSampleDuration", "EndsPreviousSampleDuration"),
    ("_kCMSampleBufferAttachmentKey_SampleReferenceURL", "SampleReferenceURL"),
    ("_kCMSampleBufferAttachmentKey_StillImageLensStabilizationInfo", "StillImageLensStabilizationInfo"),
    ("_kCMSampleBufferAttachmentKey_GradualDecoderRefresh", "GradualDecoderRefresh"),
    ("_kCMSampleBufferConduitNotification_InhibitOutputUntil", "InhibitOutputUntil"),
    ("_kCMSampleBufferConduitNotification_ResetOutput", "ResetOutput"),
    ("_kCMSampleBufferConduitNotification_UpcomingOutputPTSRangeChanged", "UpcomingOutputPTSRangeChanged"),
    ("_kCMSampleBufferConsumerNotification_BufferConsumed", "BufferConsumed"),
    ("_kCMSampleBufferNotification_DataBecameReady", "DataBecameReady"),
    ("_kCMSampleBufferNotification_DataFailed", "DataFailed"),
];

obuntu_bridge_audio::by_value! {
    obuntu_cmsbuf_get_presentation_time_stamp: big |a| { unsafe { let x = a.int() as CFTypeRef; a.ret_val(CMSampleBufferGetPresentationTimeStamp(x)); } }
    obuntu_cmsbuf_get_decode_time_stamp: big |a| { unsafe { let x = a.int() as CFTypeRef; a.ret_val(CMSampleBufferGetDecodeTimeStamp(x)); } }
    obuntu_cmsbuf_get_duration: big |a| { unsafe { let x = a.int() as CFTypeRef; a.ret_val(CMSampleBufferGetDuration(x)); } }
    obuntu_cmsbuf_get_output_presentation_time_stamp: big |a| { unsafe { let x = a.int() as CFTypeRef; a.ret_val(CMSampleBufferGetOutputPresentationTimeStamp(x)); } }
    obuntu_cmsbuf_get_output_duration: big |a| { unsafe { let x = a.int() as CFTypeRef; a.ret_val(CMSampleBufferGetOutputDuration(x)); } }
    obuntu_cmsbuf_set_output_presentation_time_stamp: |a| { unsafe { let (x, y) = (a.int() as CFTypeRef, a.val::<CMTime>()); a.ret_int(CMSampleBufferSetOutputPresentationTimeStamp(x, y) as u32 as u64); } }
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    consts::register_strings(syms, STRINGS);
    let entries: &[(&'static str, *const ())] = &[
        ("_CMSampleBufferCreate", CMSampleBufferCreate as *const ()),
        ("_CMSampleBufferCreateReady", CMSampleBufferCreateReady as *const ()),
        ("_CMSampleBufferCreateForImageBuffer", CMSampleBufferCreateForImageBuffer as *const ()),
        ("_CMSampleBufferCreateReadyWithImageBuffer", CMSampleBufferCreateReadyWithImageBuffer as *const ()),
        ("_CMSampleBufferCreateCopy", CMSampleBufferCreateCopy as *const ()),
        ("_CMSampleBufferCreateCopyWithNewTiming", CMSampleBufferCreateCopyWithNewTiming as *const ()),
        ("_CMSampleBufferGetTypeID", CMSampleBufferGetTypeID as *const ()),
        ("_CMSampleBufferGetDataBuffer", CMSampleBufferGetDataBuffer as *const ()),
        ("_CMSampleBufferSetDataBuffer", CMSampleBufferSetDataBuffer as *const ()),
        ("_CMSampleBufferGetImageBuffer", CMSampleBufferGetImageBuffer as *const ()),
        ("_CMSampleBufferGetFormatDescription", CMSampleBufferGetFormatDescription as *const ()),
        ("_CMSampleBufferGetNumSamples", CMSampleBufferGetNumSamples as *const ()),
        ("_CMSampleBufferDataIsReady", CMSampleBufferDataIsReady as *const ()),
        ("_CMSampleBufferSetDataReady", CMSampleBufferSetDataReady as *const ()),
        ("_CMSampleBufferMakeDataReady", CMSampleBufferMakeDataReady as *const ()),
        ("_CMSampleBufferIsValid", CMSampleBufferIsValid as *const ()),
        ("_CMSampleBufferInvalidate", CMSampleBufferInvalidate as *const ()),
        ("_CMSampleBufferGetTotalSampleSize", CMSampleBufferGetTotalSampleSize as *const ()),
        ("_CMSampleBufferGetSampleSize", CMSampleBufferGetSampleSize as *const ()),
        ("_CMSampleBufferGetSampleSizeArray", CMSampleBufferGetSampleSizeArray as *const ()),
        ("_CMSampleBufferGetSampleTimingInfo", CMSampleBufferGetSampleTimingInfo as *const ()),
        ("_CMSampleBufferGetNumSampleTimingEntries", CMSampleBufferGetNumSampleTimingEntries as *const ()),
        ("_CMSampleBufferGetSampleTimingInfoArray", CMSampleBufferGetSampleTimingInfoArray as *const ()),
        ("_CMSampleBufferGetOutputSampleTimingInfoArray", CMSampleBufferGetSampleTimingInfoArray as *const ()),
        ("_CMSampleBufferGetSampleAttachmentsArray", CMSampleBufferGetSampleAttachmentsArray as *const ()),
        ("_CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer", CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer as *const ()),
        ("_CMSampleBufferCopyPCMDataIntoAudioBufferList", CMSampleBufferCopyPCMDataIntoAudioBufferList as *const ()),
    ];
    syms.extend(entries.iter().map(|&(name, f)| (name, f as usize)));
    syms.insert("_CMSampleBufferGetPresentationTimeStamp", swift_entry_addr!(obuntu_cmsbuf_get_presentation_time_stamp));
    syms.insert("_CMSampleBufferGetDecodeTimeStamp", swift_entry_addr!(obuntu_cmsbuf_get_decode_time_stamp));
    syms.insert("_CMSampleBufferGetDuration", swift_entry_addr!(obuntu_cmsbuf_get_duration));
    syms.insert("_CMSampleBufferGetOutputPresentationTimeStamp", swift_entry_addr!(obuntu_cmsbuf_get_output_presentation_time_stamp));
    syms.insert("_CMSampleBufferGetOutputDuration", swift_entry_addr!(obuntu_cmsbuf_get_output_duration));
    syms.insert("_CMSampleBufferSetOutputPresentationTimeStamp", swift_entry_addr!(obuntu_cmsbuf_set_output_presentation_time_stamp));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_sample_buffer_round_trip() {
        // 4 PCM frames, float32 stereo interleaved, one timing entry covering all
        let samples: [f32; 8] = [0.1, -0.1, 0.2, -0.2, 0.3, -0.3, 0.4, -0.4];
        let bytes: Vec<u8> = samples.iter().flat_map(|f| f.to_ne_bytes()).collect();
        let blk = block::from_bytes(&bytes);
        let asbd = obuntu_bridge_audio::types::Asbd::pcm_f32(48000.0, 2, true);
        let mut fmt = std::ptr::null();
        let mut sb = std::ptr::null();
        unsafe {
            format::CMAudioFormatDescriptionCreate(std::ptr::null(), &asbd, 0, std::ptr::null(), 0, std::ptr::null(), std::ptr::null(), &mut fmt);
            let t = Timing { duration: CMTime::new(1, 48000), pts: CMTime::new(96000, 48000), dts: time::INVALID };
            assert_eq!(CMSampleBufferCreateReady(std::ptr::null(), blk, fmt, 4, 1, &t, 0, std::ptr::null(), &mut sb), 0);
            assert_eq!(CMSampleBufferGetNumSamples(sb), 4);
            assert_eq!(CMSampleBufferDataIsReady(sb), 1);
            assert_eq!(CMSampleBufferGetTotalSampleSize(sb), 32);
            assert_eq!(CMSampleBufferGetPresentationTimeStamp(sb).value, 96000);
            assert_eq!(CMSampleBufferGetDuration(sb).value, 4);
            let mut t2 = std::mem::zeroed::<Timing>();
            assert_eq!(CMSampleBufferGetSampleTimingInfo(sb, 2, &mut t2), 0);
            assert_eq!(t2.pts.value, 96002);
            assert_eq!(CMSampleBufferGetSampleTimingInfo(sb, 9, &mut t2), ERR_INDEX_RANGE);
            let mut needed = 0usize;
            let mut raw = [0u64; 3];
            let mut out_blk = std::ptr::null();
            assert_eq!(CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer(sb, &mut needed, raw.as_mut_ptr() as *mut AudioBufferList, 24, std::ptr::null(), std::ptr::null(), 0, &mut out_blk), 0);
            assert_eq!(needed, 24);
            let b = AudioBufferList::buffers(raw.as_mut_ptr() as *mut AudioBufferList);
            assert_eq!((b.len(), b[0].channels, b[0].size), (1, 2, 32));
            let first = std::slice::from_raw_parts(b[0].data as *const f32, 8);
            assert_eq!(first, &samples);
            cf::release(out_blk);
            // attachments array: one dictionary per sample, mutable
            let arr = CMSampleBufferGetSampleAttachmentsArray(sb, 1);
            assert!(!arr.is_null());
            let d = cf::arr_get(arr, 0);
            let k = cf::str_new("DisplayImmediately");
            cf::dict_set(d, k, cf::num_bool(true));
            assert!(cf::bool_of(cf::dict_get(cf::arr_get(CMSampleBufferGetSampleAttachmentsArray(sb, 0), 0), k)));
            cf::release(k);
            // copy PCM
            let mut dst = OwnedAbl2::new(8);
            assert_eq!(CMSampleBufferCopyPCMDataIntoAudioBufferList(sb, 1, 2, dst.p()), 0);
            let v = std::slice::from_raw_parts(AudioBufferList::buffers(dst.p())[0].data as *const f32, 4);
            assert_eq!(v, &samples[2..6]);
            cf::release(sb);
            cf::release(fmt);
            cf::release(blk);
        }
    }

    struct OwnedAbl2 {
        raw: [u64; 3],
        _buf: Vec<u8>,
    }
    impl OwnedAbl2 {
        fn new(n: usize) -> Self {
            let mut buf = vec![0u8; n * 4];
            let mut raw = [0u64; 3];
            raw[0] = 1;
            raw[1] = 2 | (((n * 4) as u64) << 32);
            raw[2] = buf.as_mut_ptr() as u64;
            OwnedAbl2 { raw, _buf: buf }
        }
        fn p(&mut self) -> *mut AudioBufferList {
            self.raw.as_mut_ptr() as *mut AudioBufferList
        }
    }
}
