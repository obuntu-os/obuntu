//! `AVAudioFormat`, `AVAudioChannelLayout`, `AVAudioPCMBuffer`, `AVAudioTime` and
//! `AVAudioConverter`.

use super::reader::pcm_from_settings;
use super::util::*;
use crate::format;
use obuntu_bridge_audio::args::swift_entry_addr;
use obuntu_bridge_audio::backend::host_time_ns;
use obuntu_bridge_audio::cf::{self, CFTypeRef};
use obuntu_bridge_audio::convert::{self, Pcm};
use obuntu_bridge_audio::converter::{layout_channels, Conv};
use obuntu_bridge_audio::types::*;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

// --- AVAudioChannelLayout ---

static LAYOUTS: States<Mutex<Vec<u8>>> = States::new();

extern "C" fn layout_with_tag(this: u64, _s: u64, tag: u32) -> u64 {
    const USE_DESCRIPTIONS: u32 = 0;
    const USE_BITMAP: u32 = 0x1_0000;
    if matches!(tag, USE_DESCRIPTIONS | USE_BITMAP) {
        release_self(this);
        return 0;
    }
    *lock(&LAYOUTS.of(this)) = [tag, 0, 0].iter().flat_map(|v| v.to_ne_bytes()).collect();
    this
}
unsafe extern "C" fn layout_with_struct(this: u64, _s: u64, p: *const u8) -> u64 {
    if p.is_null() {
        release_self(this);
        return 0;
    }
    let n = (p.add(8) as *const u32).read_unaligned() as usize;
    *lock(&LAYOUTS.of(this)) = std::slice::from_raw_parts(p, 12 + 20 * n).to_vec();
    this
}
extern "C" fn layout_make_tag(cls: u64, s: u64, tag: u32) -> u64 {
    autorelease(layout_with_tag(alloc(cls), s, tag))
}
unsafe extern "C" fn layout_make_struct(cls: u64, s: u64, p: *const u8) -> u64 {
    autorelease(layout_with_struct(alloc(cls), s, p))
}
fn layout_bytes(o: u64) -> Vec<u8> {
    LAYOUTS.get(o).map(|l| lock(&l).clone()).unwrap_or_default()
}
extern "C" fn layout_tag(this: u64, _s: u64) -> u32 {
    layout_bytes(this).get(..4).map_or(0, |b| u32::from_ne_bytes([b[0], b[1], b[2], b[3]]))
}
extern "C" fn layout_count(this: u64, _s: u64) -> u32 {
    layout_channels(&layout_bytes(this)).unwrap_or(0)
}
extern "C" fn layout_struct(this: u64, _s: u64) -> *const u8 {
    // The bytes stay put: they are only written by the initializer.
    lock(&LAYOUTS.of(this)).as_ptr()
}

// --- AVAudioFormat ---

#[derive(Default)]
struct Format {
    asbd: Box<Asbd>,
    layout: Strong,
    cookie: Vec<u8>,
}
static FORMATS: States<Mutex<Format>> = States::new();

// AVAudioCommonFormat
const OTHER: u64 = 0;
const FLOAT32: u64 = 1;
const FLOAT64: u64 = 2;
const INT16: u64 = 3;
const INT32: u64 = 4;

pub fn asbd(format: u64) -> Option<Asbd> {
    FORMATS.get(format).map(|f| *lock(&f).asbd)
}
/// A new `AVAudioFormat`.
pub fn new_format(a: Asbd) -> Strong {
    let o = new_object("AVAudioFormat");
    lock(&FORMATS.of(o.id())).asbd = Box::new(a);
    o
}
fn init_format(this: u64, a: Option<Asbd>, layout: u64) -> u64 {
    let channels = |a: &Asbd| if layout == 0 { a.channels } else { layout_count(layout, 0) };
    match a.filter(|a| a.channels > 0 && channels(a) == a.channels) {
        Some(a) => {
            *lock(&FORMATS.of(this)) = Format { asbd: Box::new(a), layout: Strong::retain(layout), cookie: Vec::new() };
            this
        }
        None => {
            release_self(this);
            0
        }
    }
}
fn common(kind: u64, rate: f64, channels: u32, interleaved: bool) -> Option<Asbd> {
    let (bits, flags) = match kind {
        FLOAT32 => (32, FF_FLOAT),
        FLOAT64 => (64, FF_FLOAT),
        INT16 => (16, FF_SIGNED_INT),
        INT32 => (32, FF_SIGNED_INT),
        _ => return None,
    };
    let frame = bits / 8 * if interleaved { channels } else { 1 };
    let planar = if interleaved { 0 } else { FF_NON_INTERLEAVED };
    Some(Asbd { rate, format_id: F_LPCM, flags: flags | FF_PACKED | planar, bytes_per_packet: frame, frames_per_packet: 1, bytes_per_frame: frame, channels, bits, reserved: 0 })
}
pub fn standard(rate: f64, channels: u32) -> Asbd {
    Asbd::pcm_f32(rate, channels, false)
}
obuntu_bridge_audio::by_value! { @method
    obuntu_av_format_standard: |a, this| {
        let (rate, channels) = (a.f64(), a.int() as u32);
        a.ret_int(init_format(this, Some(standard(rate, channels)), 0));
    }
    obuntu_av_format_standard_layout: |a, this| {
        let (rate, layout) = (a.f64(), a.int());
        a.ret_int(init_format(this, Some(standard(rate, layout_count(layout, 0))), layout));
    }
    obuntu_av_format_common: |a, this| {
        let (kind, rate, channels, interleaved) = (a.int(), a.f64(), a.int() as u32, a.int() & 0xff != 0);
        a.ret_int(init_format(this, common(kind, rate, channels, interleaved), 0));
    }
    obuntu_av_format_common_layout: |a, this| {
        let (kind, rate, interleaved, layout) = (a.int(), a.f64(), a.int() & 0xff != 0, a.int());
        a.ret_int(init_format(this, common(kind, rate, layout_count(layout, 0), interleaved), layout));
    }
}
unsafe extern "C" fn format_asbd(this: u64, _s: u64, p: *const Asbd) -> u64 {
    init_format(this, p.as_ref().copied(), 0)
}
unsafe extern "C" fn format_asbd_layout(this: u64, _s: u64, p: *const Asbd, layout: u64) -> u64 {
    init_format(this, p.as_ref().copied(), layout)
}
/// The stream format an audio settings dictionary describes.
pub fn asbd_from_settings(settings: u64) -> Option<Asbd> {
    let native = Asbd::pcm_s16(44100.0, 2, true);
    if let Some(pcm) = pcm_from_settings(settings, native) {
        return Some(pcm);
    }
    let format_id = setting_i64(settings, &["AVFormatIDKey"])? as u32;
    let rate = cf::num_as_f64(setting(settings, &["AVSampleRateKey"]) as CFTypeRef)?;
    let channels = setting_i64(settings, &["AVNumberOfChannelsKey"])? as u32;
    let frames_per_packet = match format_id {
        F_AAC => 1024,
        F_ALAC | F_FLAC => 4096,
        F_OPUS => 960,
        F_MP3 => 1152,
        _ => 0,
    };
    Some(Asbd { rate, format_id, frames_per_packet, channels, ..Asbd::default() })
}
extern "C" fn format_settings(this: u64, _s: u64, settings: u64) -> u64 {
    init_format(this, asbd_from_settings(settings), 0)
}
extern "C" fn format_cm(this: u64, _s: u64, desc: u64) -> u64 {
    let f = format::fmt(desc as CFTypeRef);
    let made = init_format(this, f.and_then(|f| f.asbd), 0);
    if let (true, Some(f)) = (made != 0, f) {
        lock(&FORMATS.of(made)).cookie = f.cookie.clone();
    }
    made
}
fn of(this: u64) -> Asbd {
    asbd(this).unwrap_or_default()
}
extern "C" fn format_rate(this: u64, _s: u64) -> f64 {
    of(this).rate
}
extern "C" fn format_channels(this: u64, _s: u64) -> u32 {
    of(this).channels
}
fn common_kind(a: &Asbd) -> u64 {
    if !a.is_pcm() || a.flags & FF_BIG_ENDIAN != 0 {
        return OTHER;
    }
    match (a.flags & FF_FLOAT != 0, a.bits) {
        (true, 32) => FLOAT32,
        (true, 64) => FLOAT64,
        (false, 16) => INT16,
        (false, 32) => INT32,
        _ => OTHER,
    }
}
extern "C" fn format_common(this: u64, _s: u64) -> u64 {
    common_kind(&of(this))
}
extern "C" fn format_interleaved(this: u64, _s: u64) -> u64 {
    !of(this).non_interleaved() as u64
}
extern "C" fn format_standard(this: u64, _s: u64) -> u64 {
    let a = of(this);
    (common_kind(&a) == FLOAT32 && a.non_interleaved()) as u64
}
extern "C" fn format_description(this: u64, _s: u64) -> *const Asbd {
    &*lock(&FORMATS.of(this)).asbd
}
extern "C" fn format_layout(this: u64, _s: u64) -> u64 {
    lock(&FORMATS.of(this)).layout.id()
}
extern "C" fn format_cookie(this: u64, _s: u64) -> u64 {
    let f = FORMATS.of(this);
    let f = lock(&f);
    if f.cookie.is_empty() { 0 } else { data(&f.cookie) }
}
extern "C" fn format_get_settings(this: u64, _s: u64) -> u64 {
    settings_of(&of(this))
}
pub fn settings_of(a: &Asbd) -> u64 {
    let mut d = vec![("AVFormatIDKey", number(a.format_id as i64)), ("AVSampleRateKey", number_f(a.rate)), ("AVNumberOfChannelsKey", number(a.channels as i64))];
    if a.is_pcm() {
        d.extend([
            ("AVLinearPCMBitDepthKey", number(a.bits as i64)),
            ("AVLinearPCMIsFloatKey", boolean(a.flags & FF_FLOAT != 0)),
            ("AVLinearPCMIsBigEndianKey", boolean(a.flags & FF_BIG_ENDIAN != 0)),
            ("AVLinearPCMIsNonInterleaved", boolean(a.non_interleaved())),
        ]);
    }
    dict(&d)
}
extern "C" fn format_equal(this: u64, _s: u64, other: u64) -> u64 {
    let same = asbd(this).is_some() && asbd(this) == asbd(other);
    (same && layout_bytes(format_layout(this, 0)) == layout_bytes(format_layout(other, 0))) as u64
}

// --- AVAudioPCMBuffer ---

/// Sample memory with its buffer list and channel pointers.
struct Memory {
    list: *mut AudioBufferList,
    channels: Vec<*mut u8>,
    /// What owns the memory: ours, or the app's with its deallocator.
    _own: Option<OwnedAbl>,
    release: Block,
}
unsafe impl Send for Memory {}

#[derive(Default)]
pub struct Buffer {
    format: Mutex<Strong>,
    asbd: Mutex<Asbd>,
    memory: Mutex<Option<Memory>>,
    capacity: AtomicU32,
    length: AtomicU32,
}
impl Drop for Memory {
    fn drop(&mut self) {
        if self.release.id() != 0 {
            self.release.call(&[self.list as u64]);
        }
    }
}
static BUFFERS: States<Buffer> = States::new();

pub fn buffer(o: u64) -> Option<Arc<Buffer>> {
    BUFFERS.get(o)
}

/// A new buffer for `frames` of `format`; nil when it is not linear PCM.
pub fn new_buffer(format: u64, frames: u32) -> Strong {
    Strong::owned(buffer_init(alloc(class("AVAudioPCMBuffer")), 0, format, frames))
}
extern "C" fn buffer_init(this: u64, _s: u64, format: u64, capacity: u32) -> u64 {
    let Some(a) = asbd(format).filter(|a| Pcm::from_asbd(a).is_some()) else {
        release_self(this);
        return 0;
    };
    let mut own = OwnedAbl::new(a.n_buffers(), a.channels / a.n_buffers(), capacity as usize * a.bytes_per_frame as usize);
    let list = own.as_ptr();
    install(this, format, a, capacity, list, Some(own), Block::default());
    set_length(&BUFFERS.of(this), 0);
    this
}
unsafe extern "C" fn buffer_no_copy(this: u64, _s: u64, format: u64, list: *mut AudioBufferList, deallocator: u64) -> u64 {
    let a = asbd(format).filter(|a| Pcm::from_asbd(a).is_some() && !list.is_null() && (*list).n == a.n_buffers());
    let Some(a) = a else {
        release_self(this);
        return 0;
    };
    let frames = AudioBufferList::buffers(list)[0].size / a.bytes_per_frame.max(1);
    install(this, format, a, frames, list, None, Block::copy(deallocator));
    BUFFERS.of(this).length.store(frames, Ordering::SeqCst);
    this
}
fn install(this: u64, format: u64, a: Asbd, capacity: u32, list: *mut AudioBufferList, own: Option<OwnedAbl>, release: Block) {
    let bufs = unsafe { AudioBufferList::buffers(list) };
    let bytes = (a.bits / 8) as usize;
    let channels = (0..a.channels as usize).map(|c| if a.non_interleaved() { bufs[c].data } else { bufs[0].data.wrapping_add(c * bytes) }).collect();
    let b = BUFFERS.of(this);
    *lock(&b.format) = Strong::retain(format);
    *lock(&b.asbd) = a;
    *lock(&b.memory) = Some(Memory { list, channels, _own: own, release });
    b.capacity.store(capacity, Ordering::SeqCst);
}
fn set_length(b: &Buffer, frames: u32) {
    let frames = frames.min(b.capacity.load(Ordering::SeqCst));
    b.length.store(frames, Ordering::SeqCst);
    let size = frames * lock(&b.asbd).bytes_per_frame;
    if let Some(m) = lock(&b.memory).as_ref() {
        for buf in unsafe { AudioBufferList::buffers(m.list) } {
            buf.size = size;
        }
    }
}
impl Buffer {
    pub fn asbd(&self) -> Asbd {
        *lock(&self.asbd)
    }
    pub fn capacity(&self) -> usize {
        self.capacity.load(Ordering::SeqCst) as usize
    }
    pub fn frames(&self) -> usize {
        self.length.load(Ordering::SeqCst) as usize
    }
    pub fn set_frames(&self, n: usize) {
        set_length(self, n as u32);
    }
    pub fn list(&self) -> *mut AudioBufferList {
        lock(&self.memory).as_ref().map_or(std::ptr::null_mut(), |m| m.list)
    }
    fn bufs(&self) -> &mut [AudioBuffer] {
        let l = self.list();
        if l.is_null() { &mut [] } else { unsafe { AudioBufferList::buffers(l) } }
    }
    /// The valid frames as interleaved floats.
    pub fn to_f32(&self) -> Vec<f32> {
        let mut v = Vec::new();
        if let Some(p) = Pcm::from_asbd(&self.asbd()) {
            unsafe { convert::to_f32(self.bufs(), &p, self.frames(), &mut v) };
        }
        v
    }
    /// Replaces the contents with interleaved floats of the same channel count.
    pub fn fill_f32(&self, samples: &[f32]) {
        let a = self.asbd();
        let frames = (samples.len() / a.channels.max(1) as usize).min(self.capacity());
        set_length(self, frames as u32);
        if let Some(p) = Pcm::from_asbd(&a) {
            unsafe { convert::from_f32(&samples[..frames * a.channels as usize], &p, frames, self.bufs()) };
        }
    }
    /// Takes what a converter has ready, up to the capacity.
    fn fill_from(&self, conv: &mut Conv, already: usize) -> usize {
        let frame = self.asbd().bytes_per_frame as usize;
        let room = self.capacity() - already;
        let mut bufs: Vec<AudioBuffer> = self.bufs().iter().map(|b| AudioBuffer { channels: b.channels, size: (room * frame) as u32, data: b.data.wrapping_add(already * frame) }).collect();
        conv.emit(room, &mut bufs)
    }
}
extern "C" fn buffer_format(this: u64, _s: u64) -> u64 {
    lock(&BUFFERS.of(this).format).id()
}
extern "C" fn buffer_list(this: u64, _s: u64) -> *mut AudioBufferList {
    BUFFERS.of(this).list()
}
extern "C" fn buffer_capacity(this: u64, _s: u64) -> u32 {
    BUFFERS.of(this).capacity() as u32
}
extern "C" fn buffer_length(this: u64, _s: u64) -> u32 {
    BUFFERS.of(this).frames() as u32
}
extern "C" fn buffer_set_length(this: u64, _s: u64, frames: u32) {
    set_length(&BUFFERS.of(this), frames);
}
extern "C" fn buffer_stride(this: u64, _s: u64) -> u64 {
    let a = BUFFERS.of(this).asbd();
    if a.non_interleaved() { 1 } else { a.channels as u64 }
}
/// Channel pointers, when the samples are of this kind.
fn channel_data(this: u64, kind: u64) -> *const *mut u8 {
    let b = BUFFERS.of(this);
    let fits = common_kind(&b.asbd()) == kind;
    let m = lock(&b.memory);
    m.as_ref().filter(|_| fits).map_or(std::ptr::null(), |m| m.channels.as_ptr())
}
extern "C" fn float_data(this: u64, _s: u64) -> *const *mut u8 {
    channel_data(this, FLOAT32)
}
extern "C" fn int16_data(this: u64, _s: u64) -> *const *mut u8 {
    channel_data(this, INT16)
}
extern "C" fn int32_data(this: u64, _s: u64) -> *const *mut u8 {
    channel_data(this, INT32)
}

// --- AVAudioTime ---

#[derive(Clone, Copy, Default)]
struct Time {
    host: Option<u64>,
    sample: Option<i64>,
    rate: f64,
}
static TIMES: States<Mutex<Time>> = States::new();

pub fn new_time(host: Option<u64>, sample: Option<i64>, rate: f64) -> Strong {
    let o = new_object("AVAudioTime");
    *lock(&TIMES.of(o.id())) = Time { host, sample, rate };
    o
}
/// When a time falls on the host clock, for one given in host time, in nanoseconds.
pub fn host_of(t: u64) -> Option<u64> {
    TIMES.get(t).and_then(|t| lock(&t).host)
}
/// Sample time and rate of a time.
pub fn sample_of(t: u64) -> Option<(i64, f64)> {
    let t = *lock(&*TIMES.get(t)?);
    Some((t.sample?, t.rate))
}
fn set_time(this: u64, t: Time) -> u64 {
    *lock(&TIMES.of(this)) = t;
    this
}
extern "C" fn time_with_host(this: u64, _s: u64, host: u64) -> u64 {
    set_time(this, Time { host: Some(host), sample: None, rate: 0.0 })
}
extern "C" fn time_make_host(cls: u64, s: u64, host: u64) -> u64 {
    autorelease(time_with_host(alloc(cls), s, host))
}
obuntu_bridge_audio::by_value! { @method
    obuntu_av_time_sample: |a, this| {
        let (sample, rate) = (a.int() as i64, a.f64());
        a.ret_int(set_time(this, Time { host: None, sample: Some(sample), rate }));
    }
    obuntu_av_time_make_sample: |a, cls| {
        let (sample, rate) = (a.int() as i64, a.f64());
        a.ret_int(autorelease(set_time(alloc(cls), Time { host: None, sample: Some(sample), rate })));
    }
    obuntu_av_time_both: |a, this| {
        let (host, sample, rate) = (a.int(), a.int() as i64, a.f64());
        a.ret_int(set_time(this, Time { host: Some(host), sample: Some(sample), rate }));
    }
    obuntu_av_time_make_both: |a, cls| {
        let (host, sample, rate) = (a.int(), a.int() as i64, a.f64());
        a.ret_int(autorelease(set_time(alloc(cls), Time { host: Some(host), sample: Some(sample), rate })));
    }
    obuntu_av_time_host_for_seconds: |a, _cls| {
        let seconds = a.f64();
        a.ret_int((seconds * 1e9) as u64);
    }
}
extern "C" fn time_seconds(_cls: u64, _s: u64, host: u64) -> f64 {
    host as f64 / 1e9
}
extern "C" fn time_host(this: u64, _s: u64) -> u64 {
    lock(&TIMES.of(this)).host.unwrap_or(0)
}
extern "C" fn time_sample(this: u64, _s: u64) -> i64 {
    lock(&TIMES.of(this)).sample.unwrap_or(0)
}
extern "C" fn time_rate(this: u64, _s: u64) -> f64 {
    lock(&TIMES.of(this)).rate
}
extern "C" fn time_has_host(this: u64, _s: u64) -> u64 {
    lock(&TIMES.of(this)).host.is_some() as u64
}
extern "C" fn time_has_sample(this: u64, _s: u64) -> u64 {
    lock(&TIMES.of(this)).sample.is_some() as u64
}
/// Fills in the kind of time that is missing from an anchor that has both.
extern "C" fn time_extrapolate(this: u64, _s: u64, anchor: u64) -> u64 {
    let (t, a) = (*lock(&TIMES.of(this)), *lock(&TIMES.of(anchor)));
    let (Some(host), Some(sample), true) = (a.host, a.sample, a.rate > 0.0) else { return 0 };
    let full = match (t.host, t.sample) {
        (Some(h), None) => Time { host: Some(h), sample: Some(sample + ((h as f64 - host as f64) / 1e9 * a.rate).round() as i64), rate: a.rate },
        (None, Some(s)) if t.rate == a.rate => Time { host: Some((host as f64 + (s - sample) as f64 / a.rate * 1e9) as u64), sample: Some(s), rate: a.rate },
        _ => return 0,
    };
    autorelease(new_time(full.host, full.sample, full.rate).into_owned())
}
pub fn now(sample: i64, rate: f64) -> Strong {
    new_time(Some(host_time_ns()), Some(sample), rate)
}

// --- AVAudioConverter ---

#[derive(Default)]
struct Converter {
    from: Strong,
    to: Strong,
    conv: Option<Conv>,
    ended: bool,
}
static CONVERTERS: States<Mutex<Converter>> = States::new();

const ERR_FORMAT: i64 = -10868; // kAudioUnitErr_FormatNotSupported

/// An error from the audio system.
pub fn os_error(slot: u64, code: i64) {
    if slot != 0 {
        let e = send(class("NSError"), "errorWithDomain:code:userInfo:", &[ns("NSOSStatusErrorDomain"), code as u64, 0]);
        unsafe { *(slot as *mut u64) = e };
    }
}
extern "C" fn converter_init(this: u64, _s: u64, from: u64, to: u64) -> u64 {
    // Between linear PCM formats: encoders are reached through `AVAudioFile` and `AVAssetWriter`.
    let pcm = |f: u64| asbd(f).filter(Asbd::is_pcm);
    let conv = pcm(from).zip(pcm(to)).and_then(|(a, b)| Conv::new(a, b).ok());
    if conv.is_none() {
        release_self(this);
        return 0;
    }
    *lock(&CONVERTERS.of(this)) = Converter { from: Strong::retain(from), to: Strong::retain(to), conv, ended: false };
    this
}
extern "C" fn converter_from(this: u64, _s: u64) -> u64 {
    lock(&CONVERTERS.of(this)).from.id()
}
extern "C" fn converter_to(this: u64, _s: u64) -> u64 {
    lock(&CONVERTERS.of(this)).to.id()
}
extern "C" fn converter_reset(this: u64, _s: u64) {
    let c = CONVERTERS.of(this);
    let mut c = lock(&c);
    c.ended = false;
    if let Some(conv) = &mut c.conv {
        conv.reset();
    }
}
extern "C" fn converter_map(this: u64, _s: u64) -> u64 {
    let c = CONVERTERS.of(this);
    let c = lock(&c);
    let conv = c.conv.as_ref();
    let map = conv.and_then(|c| c.channel_map.clone()).unwrap_or_else(|| (0..conv.map_or(0, |c| c.dst.channels as i32)).collect());
    array(&map.into_iter().map(|i| number(i as i64)).collect::<Vec<_>>())
}
extern "C" fn converter_set_map(this: u64, _s: u64, map: u64) {
    let map: Vec<i32> = array_items(map).into_iter().filter_map(|n| cf::num_as_i64(n as CFTypeRef)).map(|n| n as i32).collect();
    if let Some(conv) = &mut lock(&CONVERTERS.of(this)).conv {
        if map.len() == conv.dst.channels as usize {
            conv.channel_map = Some(map);
        }
    }
}
fn feed(conv: &mut Conv, b: &Buffer) {
    conv.feed(b.bufs(), b.frames(), &[]);
}
/// Both buffers belong to the converter's formats.
fn fits(c: &Converter, to: &Buffer, from: Option<&Buffer>) -> bool {
    c.conv.as_ref().is_some_and(|v| to.asbd() == v.dst && from.is_none_or(|f| f.asbd() == v.src))
}
extern "C" fn converter_simple(this: u64, _s: u64, to: u64, from: u64, err: u64) -> u64 {
    let c = CONVERTERS.of(this);
    let mut c = lock(&c);
    let (Some(to), Some(from)) = (buffer(to), buffer(from)) else {
        os_error(err, ERR_FORMAT);
        return 0;
    };
    // This call cannot change the sample rate: it has no way to ask for more input.
    let same_rate = c.conv.as_ref().is_some_and(|v| v.src.rate == v.dst.rate);
    if !same_rate || !fits(&c, &to, Some(&from)) || to.capacity() < from.frames() {
        os_error(err, ERR_FORMAT);
        return 0;
    }
    let Some(conv) = c.conv.as_mut() else { return 0 };
    feed(conv, &from);
    let n = to.fill_from(conv, 0);
    to.set_frames(n);
    1
}
extern "C" fn converter_block(this: u64, _s: u64, to: u64, err: u64, input: u64) -> i64 {
    const HAVE_DATA: i64 = 0;
    const RAN_DRY: i64 = 1;
    const END: i64 = 2;
    const ERROR: i64 = 3;
    let c = CONVERTERS.of(this);
    let mut c = lock(&c);
    let Some(to) = buffer(to).filter(|b| fits(&c, b, None)) else {
        os_error(err, ERR_FORMAT);
        return ERROR;
    };
    let mut done = 0;
    let status = loop {
        let Converter { conv: Some(conv), ended, .. } = &mut *c else { break ERROR };
        done += to.fill_from(conv, done);
        if done == to.capacity() {
            break HAVE_DATA;
        }
        if *ended {
            break if done == 0 { END } else { HAVE_DATA };
        }
        let want = ((to.capacity() - done) as f64 * conv.src.rate / conv.dst.rate).ceil() as u64;
        let mut status = HAVE_DATA;
        let from = call_block(input, &[want, &mut status as *mut i64 as u64]);
        match (status, buffer(from)) {
            (HAVE_DATA, Some(b)) if b.asbd() == conv.src && b.frames() > 0 => feed(conv, &b),
            (HAVE_DATA, Some(b)) if b.frames() > 0 => {
                os_error(err, ERR_FORMAT);
                break ERROR;
            }
            (END, _) => *ended = true,
            _ => break if done == 0 { RAN_DRY } else { HAVE_DATA },
        }
    };
    to.set_frames(done);
    status
}

pub fn register() {
    crate::forget_on_dealloc!(LAYOUTS, FORMATS, BUFFERS, TIMES, CONVERTERS);
    let entry = |addr: usize| addr as Imp;
    define(
        "AVAudioChannelLayout",
        "NSObject",
        &[("layoutWithLayoutTag:", layout_make_tag as Imp), ("layoutWithLayout:", layout_make_struct as Imp)],
        &[
            ("initWithLayoutTag:", layout_with_tag as Imp),
            ("initWithLayout:", layout_with_struct as Imp),
            ("layoutTag", layout_tag as Imp),
            ("channelCount", layout_count as Imp),
            ("layout", layout_struct as Imp),
        ],
    );
    define(
        "AVAudioFormat",
        "NSObject",
        &[],
        &[
            ("initStandardFormatWithSampleRate:channels:", entry(swift_entry_addr!(obuntu_av_format_standard))),
            ("initStandardFormatWithSampleRate:channelLayout:", entry(swift_entry_addr!(obuntu_av_format_standard_layout))),
            ("initWithCommonFormat:sampleRate:channels:interleaved:", entry(swift_entry_addr!(obuntu_av_format_common))),
            ("initWithCommonFormat:sampleRate:interleaved:channelLayout:", entry(swift_entry_addr!(obuntu_av_format_common_layout))),
            ("initWithStreamDescription:", format_asbd as Imp),
            ("initWithStreamDescription:channelLayout:", format_asbd_layout as Imp),
            ("initWithSettings:", format_settings as Imp),
            ("initWithCMAudioFormatDescription:", format_cm as Imp),
            ("sampleRate", format_rate as Imp),
            ("channelCount", format_channels as Imp),
            ("commonFormat", format_common as Imp),
            ("isInterleaved", format_interleaved as Imp),
            ("isStandard", format_standard as Imp),
            ("streamDescription", format_description as Imp),
            ("channelLayout", format_layout as Imp),
            ("magicCookie", format_cookie as Imp),
            ("settings", format_get_settings as Imp),
            ("isEqual:", format_equal as Imp),
        ],
    );
    define(
        "AVAudioBuffer",
        "NSObject",
        &[],
        &[("format", buffer_format as Imp), ("audioBufferList", buffer_list as Imp), ("mutableAudioBufferList", buffer_list as Imp)],
    );
    define(
        "AVAudioPCMBuffer",
        "AVAudioBuffer",
        &[],
        &[
            ("initWithPCMFormat:frameCapacity:", buffer_init as Imp),
            ("initWithPCMFormat:bufferListNoCopy:deallocator:", buffer_no_copy as Imp),
            ("frameCapacity", buffer_capacity as Imp),
            ("frameLength", buffer_length as Imp),
            ("setFrameLength:", buffer_set_length as Imp),
            ("stride", buffer_stride as Imp),
            ("floatChannelData", float_data as Imp),
            ("int16ChannelData", int16_data as Imp),
            ("int32ChannelData", int32_data as Imp),
        ],
    );
    define(
        "AVAudioTime",
        "NSObject",
        &[
            ("timeWithHostTime:", time_make_host as Imp),
            ("timeWithSampleTime:atRate:", entry(swift_entry_addr!(obuntu_av_time_make_sample))),
            ("timeWithHostTime:sampleTime:atRate:", entry(swift_entry_addr!(obuntu_av_time_make_both))),
            ("secondsForHostTime:", time_seconds as Imp),
            ("hostTimeForSeconds:", entry(swift_entry_addr!(obuntu_av_time_host_for_seconds))),
        ],
        &[
            ("initWithHostTime:", time_with_host as Imp),
            ("initWithSampleTime:atRate:", entry(swift_entry_addr!(obuntu_av_time_sample))),
            ("initWithHostTime:sampleTime:atRate:", entry(swift_entry_addr!(obuntu_av_time_both))),
            ("extrapolateTimeFromAnchor:", time_extrapolate as Imp),
            ("hostTime", time_host as Imp),
            ("sampleTime", time_sample as Imp),
            ("sampleRate", time_rate as Imp),
            ("isHostTimeValid", time_has_host as Imp),
            ("isSampleTimeValid", time_has_sample as Imp),
        ],
    );
    define(
        "AVAudioConverter",
        "NSObject",
        &[],
        &[
            ("initFromFormat:toFormat:", converter_init as Imp),
            ("inputFormat", converter_from as Imp),
            ("outputFormat", converter_to as Imp),
            ("reset", converter_reset as Imp),
            ("channelMap", converter_map as Imp),
            ("setChannelMap:", converter_set_map as Imp),
            ("convertToBuffer:fromBuffer:error:", converter_simple as Imp),
            ("convertToBuffer:error:withInputFromBlock:", converter_block as Imp),
        ],
    );
}
