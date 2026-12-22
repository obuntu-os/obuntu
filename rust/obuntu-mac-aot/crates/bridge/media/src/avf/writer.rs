//! `AVAssetWriter`, its inputs and the pixel buffer adaptor.

use super::asset;
use super::buffers::asbd_from_settings;
use super::mux::{pcm_codec, Aac, Mux, Packet, Params};
use super::renderers::MediaRequest;
use super::util::*;
use crate::time::{self, CMTime};
use crate::vt::{codec_index, compress as vt, ff_for_cv, props};
use crate::{block, cv, format, sample};
use obuntu_abi_foundation::url_date::nsurl_to_path;
use obuntu_bridge_audio::args::swift_entry_addr;
use obuntu_bridge_audio::cf::{self, CFTypeRef};
use obuntu_bridge_audio::converter::Conv;
use obuntu_bridge_audio::ff;
use obuntu_bridge_audio::types::*;
use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::{Arc, Mutex};

// AVAssetWriterStatus
const WRITING: i64 = 1;
const COMPLETED: i64 = 2;
const FAILED: i64 = 3;
const CANCELLED: i64 = 4;

const ERR_FILE_EXISTS: i64 = -11823;
const ERR_ENCODER_NOT_FOUND: i64 = -11834;

#[derive(Default)]
struct Writer {
    url: Strong,
    path: String,
    file_type: String,
    status: i64,
    error: Strong,
    inputs: Vec<Strong>,
    start: Option<CMTime>,
    end: Option<CMTime>,
    mux: Option<Mux>,
    for_network: bool,
    fragment: Option<CMTime>,
}
static WRITERS: States<Mutex<Writer>> = States::new();

/// libavformat's name for a file type.
fn container(file_type: &str) -> Option<&'static str> {
    Some(match file_type {
        "public.mpeg-4" => "mp4",
        "com.apple.quicktime-movie" => "mov",
        "com.apple.m4v-video" | "com.apple.m4a-audio" => "ipod",
        "public.3gpp" => "3gp",
        "com.microsoft.waveform-audio" => "wav",
        "public.aiff-audio" => "aiff",
        "com.apple.coreaudio-format" => "caf",
        _ => return None,
    })
}

/// Encoded frames a compression session handed back.
type Encoded = Mutex<Vec<usize>>;

/// How an input turns samples into packets.
#[derive(Default)]
enum Encoder {
    /// Chosen with the first sample.
    #[default]
    None,
    Passthrough,
    Video { session: usize, out: Arc<Encoded> },
    /// `at` is where the sound written so far ends.
    Audio { conv: Conv, aac: Option<Aac>, at: Option<CMTime>, frames: i64 },
}
impl Drop for Encoder {
    fn drop(&mut self) {
        if let Encoder::Video { session, out } = self {
            unsafe { vt::VTCompressionSessionInvalidate(*session as CFTypeRef) };
            cf::release(*session as CFTypeRef);
            lock(out).drain(..).for_each(|s| cf::release(s as CFTypeRef));
            // The reference the session's callback used.
            drop(unsafe { Arc::from_raw(Arc::as_ptr(out)) });
        }
    }
}

#[derive(Default)]
struct Input {
    media: String,
    settings: Strong,
    hint: usize,
    real_time: bool,
    writer: Weak,
    finished: bool,
    encoder: Encoder,
    /// Known once the first packet is.
    params: Option<Params>,
    ready: VecDeque<Packet>,
    stream: Option<usize>,
}
impl Drop for Input {
    fn drop(&mut self) {
        cf::release(self.hint as CFTypeRef);
    }
}
static INPUTS: States<Mutex<Input>> = States::new();
static REQUESTS: States<MediaRequest> = States::new();

type Failure = (i64, String);
fn failure(code: i64) -> impl Fn(String) -> Failure {
    move |why| (code, why)
}

impl Writer {
    fn fail(&mut self, (code, why): Failure) {
        trace(|| format!("asset writer: {why}"));
        self.status = FAILED;
        self.error = Strong::retain(error(code, &why));
        self.mux = None;
    }

    /// Moves finished packets to the file. Its header needs every input's format first.
    fn pump(&mut self, last: bool) -> Result<(), Failure> {
        let inputs: Vec<_> = self.inputs.iter().map(|i| INPUTS.of(i.id())).collect();
        if self.mux.is_none() {
            let mut params = Vec::new();
            for i in &inputs {
                let mut i = lock(i);
                match &i.params {
                    Some(p) => {
                        params.push(p.clone());
                        i.stream = Some(params.len() - 1);
                    }
                    // An input without samples gets no track.
                    None if i.finished || last => {}
                    None => return Ok(()),
                }
            }
            if params.is_empty() {
                return if last { Err((ERR_UNKNOWN, "No samples were written.".into())) } else { Ok(()) };
            }
            let format = container(&self.file_type).unwrap_or("mp4");
            let movie = matches!(format, "mp4" | "mov" | "ipod" | "3gp");
            let fragment = self.fragment.map(|t| ((t.seconds() * 1e6) as i64).to_string());
            let mut options = Vec::new();
            if self.for_network && movie {
                options.push(("movflags", "+faststart"));
            }
            if let (Some(f), true) = (&fragment, movie) {
                options.push(("frag_duration", f.as_str()));
            }
            self.mux = Some(Mux::create(&self.path, format, &options, &params).map_err(failure(ERR_UNKNOWN))?);
        }
        let Some(mux) = &mut self.mux else { return Ok(()) };
        for i in &inputs {
            let mut i = lock(i);
            let Some(stream) = i.stream else { continue };
            // The newest packet waits: the session's end sets the last one's duration.
            while i.ready.len() > !last as usize {
                let Some(mut p) = i.ready.pop_front() else { break };
                if let (true, Some(end), Some(start)) = (i.ready.is_empty() && last, self.end, self.start) {
                    let rest = time::CMTimeSubtract(time::CMTimeSubtract(end, start), p.pts);
                    if rest.is_numeric() && rest.value > 0 && !matches!(i.encoder, Encoder::Audio { .. }) {
                        p.duration = rest;
                    }
                }
                mux.write(stream, &p).map_err(failure(ERR_UNKNOWN))?;
            }
        }
        Ok(())
    }

    fn finish(&mut self) {
        if self.status != WRITING {
            return;
        }
        let mut result = Ok(());
        for i in &self.inputs {
            let i = INPUTS.of(i.id());
            let mut i = lock(&i);
            if !i.finished || !matches!(i.encoder, Encoder::None) {
                result = result.and(i.complete(self.start.unwrap_or(time::ZERO)));
            }
        }
        let result = result.and_then(|_| self.pump(true)).and_then(|_| match self.mux.take() {
            Some(m) => m.finish().map_err(failure(ERR_UNKNOWN)),
            None => Ok(()),
        });
        match result {
            Ok(()) => self.status = COMPLETED,
            Err(e) => self.fail(e),
        }
    }
}

extern "C" fn encoded(out: u64, _frame: u64, status: i32, _flags: u32, s: CFTypeRef) {
    if status == 0 && !s.is_null() {
        lock(unsafe { &*(out as *const Encoded) }).push(cf::retain(s) as usize);
    }
}

/// Stream parameters of a format description.
fn params_of(desc: CFTypeRef) -> Option<Params> {
    let f = format::fmt(desc)?;
    if let Some(a) = f.asbd {
        let codec = pcm_codec(&a).or_else(|| asset::codec_for(a.format_id))?;
        let extradata = ff::asc_from_esds(&f.cookie).unwrap_or_else(|| f.cookie.clone());
        let bit_rate = if a.is_pcm() { (a.rate * a.bytes_per_frame as f64) as i64 * 8 } else { 0 };
        return Some(Params { codec, extradata, rate: a.rate as i32, channels: a.channels as i32, frame_size: a.frames_per_packet as i32, bits: a.bits as i32, block_align: a.bytes_per_frame as i32, bit_rate, ..Params::default() });
    }
    let atom = ["avcC", "hvcC", "vpcC", "av1C"].iter().find_map(|a| format::atom_bytes(f.ext, a));
    Some(Params { video: true, codec: asset::codec_for(f.subtype)?, extradata: atom.map(|a| a.1).unwrap_or_default(), width: f.dims.0, height: f.dims.1, ..Params::default() })
}

fn is_key(s: CFTypeRef) -> bool {
    let list = unsafe { sample::CMSampleBufferGetSampleAttachmentsArray(s, 0) };
    !cf::bool_of(cf::dict_get_text(cf::arr_get(list, 0), "NotSync"))
}

impl Input {
    /// Packets of an already encoded sample buffer, with times from `start`.
    fn take_encoded(&mut self, s: CFTypeRef, start: CMTime) -> Result<(), Failure> {
        let bad = || (ERR_UNKNOWN, "The sample buffer cannot be written.".to_string());
        let desc = unsafe { sample::CMSampleBufferGetFormatDescription(s) };
        if self.params.is_none() {
            self.params = Some(params_of(if desc.is_null() { self.hint as CFTypeRef } else { desc }).ok_or_else(bad)?);
        }
        let (blk, n, timing, sizes) = sample::with(s, |b| (b.block, b.n, b.timing.clone(), b.sizes.clone())).ok_or_else(bad)?;
        let bytes = block::bytes(blk).ok_or_else(bad)?;
        let t = *timing.first().ok_or_else(bad)?;
        let from_start = |t: CMTime| time::CMTimeSubtract(t, start);
        let key = is_key(s);
        let pcm = self.params.as_ref().is_some_and(|p| !p.video && p.block_align > 0);
        if pcm || n <= 1 {
            let duration = if pcm { unsafe { sample::CMSampleBufferGetDuration(s) } } else { t.duration };
            self.ready.push_back(Packet { data: bytes.to_vec(), pts: from_start(t.pts), dts: from_start(t.dts), duration, key });
            return Ok(());
        }
        let mut at = 0;
        for i in 0..n {
            let size = if sizes.len() == 1 { sizes[0] } else { *sizes.get(i).ok_or_else(bad)? };
            let t = timing.get(i).copied().unwrap_or_else(|| sample::Timing { pts: time::CMTimeAdd(t.pts, time::CMTimeMultiply(t.duration, i as i32)), dts: time::INVALID, duration: t.duration });
            let data = bytes.get(at..at + size).ok_or_else(bad)?.to_vec();
            at += size;
            self.ready.push_back(Packet { data, pts: from_start(t.pts), dts: from_start(t.dts), duration: t.duration, key });
        }
        Ok(())
    }

    /// Collects what the video encoder has finished.
    fn take_video(&mut self, start: CMTime) -> Result<(), Failure> {
        let Encoder::Video { out, .. } = &self.encoder else { return Ok(()) };
        let done = std::mem::take(&mut *lock(out));
        let mut result = Ok(());
        for s in done {
            result = result.and_then(|_| self.take_encoded(s as CFTypeRef, start));
            cf::release(s as CFTypeRef);
        }
        result
    }

    fn open_video(&mut self, w: usize, h: usize) -> Result<(), Failure> {
        let codec = text(setting(self.settings.id(), &["AVVideoCodecKey"]));
        let code = <[u8; 4]>::try_from(codec.as_bytes()).map_or(0, u32::from_be_bytes);
        let size = |k: &str, own: usize| setting_i64(self.settings.id(), &[k]).filter(|v| *v > 0).unwrap_or(own as i64) as i32;
        let (w, h) = (size("AVVideoWidthKey", w), size("AVVideoHeightKey", h));
        let out: Arc<Encoded> = Arc::default();
        let refcon = Arc::into_raw(out.clone()) as u64;
        let mut session: CFTypeRef = std::ptr::null();
        let null = std::ptr::null();
        let r = unsafe { vt::VTCompressionSessionCreate(null, w, h, code, null, null, null, encoded as *const () as u64, refcon, &mut session) };
        if r != 0 {
            drop(unsafe { Arc::from_raw(refcon as *const Encoded) });
            return Err((ERR_ENCODER_NOT_FOUND, format!("There is no encoder for \"{codec}\" at {w}x{h}.")));
        }
        self.encoder = Encoder::Video { session: session as usize, out };
        let set = |k: CFTypeRef, v: CFTypeRef| {
            let r = unsafe { props::VTSessionSetProperty(session, k, v) };
            if r != 0 {
                trace(|| format!("asset writer: the encoder refused {} ({r})", cf::str_text(k).unwrap_or_default()));
            }
        };
        for (k, v) in cf::dict_pairs(setting(self.settings.id(), &["AVVideoCompressionPropertiesKey"]) as CFTypeRef) {
            set(k, v);
        }
        set(ns("RealTime") as CFTypeRef, boolean(self.real_time) as CFTypeRef);
        Ok(())
    }

    fn append_picture(&mut self, image: CFTypeRef, pts: CMTime, duration: CMTime, start: CMTime) -> Result<(), Failure> {
        if matches!(self.encoder, Encoder::None) {
            self.open_video(cv::width(image), cv::height(image))?;
        }
        let Encoder::Video { session, .. } = &self.encoder else { return Err((ERR_UNKNOWN, "This input takes compressed samples.".into())) };
        let r = unsafe { vt::VTCompressionSessionEncodeFrame(*session as CFTypeRef, image, pts, duration, std::ptr::null(), 0, 0, std::ptr::null_mut()) };
        if r != 0 {
            return Err((ERR_UNKNOWN, format!("The picture could not be encoded ({r}).")));
        }
        self.take_video(start)
    }

    fn open_audio(&mut self, src: Asbd, cookie: Vec<u8>) -> Result<(), Failure> {
        let unsupported = |why: String| (ERR_ENCODER_NOT_FOUND, why);
        let want = asbd_from_settings(self.settings.id()).ok_or_else(|| unsupported("The audio settings are not complete.".into()))?;
        let aac = match want.format_id {
            F_LPCM => None,
            F_AAC => {
                let per_channel = setting_i64(self.settings.id(), &["AVEncoderBitRatePerChannelKey"]).map(|b| b * want.channels as i64);
                let rate = setting_i64(self.settings.id(), &["AVEncoderBitRateKey"]).or(per_channel).unwrap_or(64_000 * want.channels as i64);
                Some(Aac::open(want.rate as u32, want.channels, rate).map_err(unsupported)?)
            }
            f => return Err(unsupported(format!("There is no encoder for \"{}\".", fourcc_str(f)))),
        };
        let dst = if aac.is_some() { Asbd::pcm_f32(want.rate, want.channels, true) } else { want };
        let mut conv = Conv::new(src, dst).map_err(|_| unsupported("The sound cannot be converted.".into()))?;
        conv.cookie = cookie;
        self.params = Some(match &aac {
            Some(a) => a.params.clone(),
            None => params_of_pcm(&dst).ok_or_else(|| unsupported("The PCM layout cannot be written.".into()))?,
        });
        self.encoder = Encoder::Audio { conv, aac, at: None, frames: 0 };
        Ok(())
    }

    fn append_sound(&mut self, s: CFTypeRef, start: CMTime) -> Result<(), Failure> {
        let bad = || (ERR_UNKNOWN, "The sample buffer holds no sound.".to_string());
        let (blk, desc, n, sizes) = sample::with(s, |b| (b.block, b.fmt, b.n, b.sizes.clone())).ok_or_else(bad)?;
        let f = format::fmt(desc).ok_or_else(bad)?;
        let src = f.asbd.ok_or_else(bad)?;
        if matches!(self.encoder, Encoder::None) {
            self.open_audio(src, f.cookie.clone())?;
        }
        let bytes = block::bytes(blk).ok_or_else(bad)?;
        let pts = time::CMTimeSubtract(sample::pts(s), start);
        let Encoder::Audio { conv, at, frames, .. } = &mut self.encoder else { return Err(bad()) };
        if conv.src != src {
            return Err((ERR_UNKNOWN, "The format of the sound changed.".into()));
        }
        // Encoded sound has no times of its own: fill a gap with silence.
        let first = *at.get_or_insert(pts);
        let gap = pts.seconds() - (first.seconds() + *frames as f64 / conv.dst.rate);
        const TOLERANCE: f64 = 0.04;
        if gap > TOLERANCE {
            let frames = (gap * src.rate) as usize;
            if src.is_pcm() && !src.non_interleaved() {
                let silence = vec![0u8; frames * src.bytes_per_frame as usize];
                conv.feed(&[AudioBuffer { channels: src.channels, size: silence.len() as u32, data: silence.as_ptr() as *mut u8 }], frames, &[]);
            }
        }
        if src.is_pcm() {
            let planes = src.n_buffers() as usize;
            let per = bytes.len() / planes;
            let bufs: Vec<AudioBuffer> = (0..planes).map(|i| AudioBuffer { channels: src.channels / planes as u32, size: per as u32, data: bytes[i * per..].as_ptr() as *mut u8 }).collect();
            conv.feed(&bufs, per / src.bytes_per_frame.max(1) as usize, &[]);
        } else {
            let mut at = 0;
            let packets: Vec<(usize, usize)> = (0..n)
                .map(|i| {
                    let size = if sizes.len() == 1 { sizes[0] } else { sizes.get(i).copied().unwrap_or(0) };
                    at += size;
                    (at - size, size)
                })
                .collect();
            conv.feed(&[AudioBuffer { channels: src.channels, size: bytes.len() as u32, data: bytes.as_ptr() as *mut u8 }], 0, &packets);
        }
        self.take_sound(false)
    }

    /// Encodes the sound the converter has ready.
    fn take_sound(&mut self, last: bool) -> Result<(), Failure> {
        let Encoder::Audio { conv, aac, at, frames } = &mut self.encoder else { return Ok(()) };
        let first = at.unwrap_or(time::ZERO);
        let (bytes, n) = super::reader::drain(conv);
        let Some(aac) = aac else {
            if n > 0 {
                let rate = conv.dst.rate as i32;
                let pts = time::CMTimeAdd(first, CMTime::new(*frames, rate));
                self.ready.push_back(Packet { data: bytes, pts, dts: pts, duration: CMTime::new(n as i64, rate), key: true });
                *frames += n as i64;
            }
            return Ok(());
        };
        *frames += n as i64;
        let samples: Vec<f32> = bytes.chunks_exact(4).map(|b| f32::from_ne_bytes([b[0], b[1], b[2], b[3]])).collect();
        let mut out = Vec::new();
        aac.encode(&samples, &mut out).map_err(failure(ERR_UNKNOWN))?;
        if last {
            aac.finish(&mut out).map_err(failure(ERR_UNKNOWN))?;
        }
        for mut p in out {
            p.pts = time::CMTimeAdd(first, p.pts);
            p.dts = time::CMTimeAdd(first, p.dts);
            self.ready.push_back(p);
        }
        Ok(())
    }

    /// Gets the last packets out of the encoder.
    fn complete(&mut self, start: CMTime) -> Result<(), Failure> {
        self.finished = true;
        let result = match &mut self.encoder {
            Encoder::Video { session, .. } => {
                unsafe { vt::VTCompressionSessionCompleteFrames(*session as CFTypeRef) };
                self.take_video(start)
            }
            Encoder::Audio { conv, .. } => {
                conv.flush_decoder();
                self.take_sound(true)
            }
            _ => Ok(()),
        };
        self.encoder = Encoder::None;
        result
    }
}
fn params_of_pcm(a: &Asbd) -> Option<Params> {
    Some(Params { codec: pcm_codec(a)?, rate: a.rate as i32, channels: a.channels as i32, bits: a.bits as i32, block_align: a.bytes_per_frame as i32, bit_rate: (a.rate * a.bytes_per_frame as f64) as i64 * 8, ..Params::default() })
}

/// Runs `f` for an input that may take samples; its failure fails the writer.
fn append_with(input: u64, pts: CMTime, f: impl FnOnce(&mut Input, CMTime) -> Result<(), Failure>) -> u64 {
    let i = INPUTS.of(input);
    let writer = lock(&i).writer.load();
    let Some(w) = WRITERS.get(writer.id()) else { return 0 };
    let mut w = lock(&w);
    let Some(start) = w.start.filter(|_| w.status == WRITING && !lock(&i).finished) else { return 0 };
    // Outside the session: accepted, but not part of the file.
    if time::CMTimeCompare(pts, start) < 0 || w.end.is_some_and(|e| time::CMTimeCompare(pts, e) >= 0) {
        return 1;
    }
    // `pump` looks at every input, so this one is let go first.
    let taken = f(&mut lock(&i), start);
    match taken.and_then(|_| w.pump(false)) {
        Ok(()) => 1,
        Err(e) => {
            w.fail(e);
            0
        }
    }
}

// --- AVAssetWriter ---

extern "C" fn writer_init(this: u64, _s: u64, url: u64, file_type: u64, err: u64) -> u64 {
    let (path, file_type) = (nsurl_to_path(url as *const c_void), text(file_type));
    let refused = match &path {
        None => Some((ERR_UNKNOWN, "Only local files can be written.")),
        Some(_) if container(&file_type).is_none() => Some((ERR_FILE_FORMAT, "This file type cannot be written.")),
        Some(_) => None,
    };
    if let Some((code, why)) = refused {
        set_error(err, code, why);
        release_self(this);
        return 0;
    }
    *lock(&WRITERS.of(this)) = Writer { url: Strong::retain(url), path: path.unwrap_or_default(), file_type, ..Writer::default() };
    this
}
extern "C" fn writer_make(cls: u64, s: u64, url: u64, file_type: u64, err: u64) -> u64 {
    autorelease(writer_init(alloc(cls), s, url, file_type, err))
}
extern "C" fn writer_url(this: u64, _s: u64) -> u64 {
    lock(&WRITERS.of(this)).url.id()
}
extern "C" fn writer_type(this: u64, _s: u64) -> u64 {
    ns(&lock(&WRITERS.of(this)).file_type)
}
extern "C" fn writer_status(this: u64, _s: u64) -> i64 {
    lock(&WRITERS.of(this)).status
}
extern "C" fn writer_error(this: u64, _s: u64) -> u64 {
    lock(&WRITERS.of(this)).error.id()
}
extern "C" fn writer_inputs(this: u64, _s: u64) -> u64 {
    array_of(&lock(&WRITERS.of(this)).inputs)
}
extern "C" fn for_network(this: u64, _s: u64) -> u64 {
    lock(&WRITERS.of(this)).for_network as u64
}
extern "C" fn set_for_network(this: u64, _s: u64, v: u64) {
    lock(&WRITERS.of(this)).for_network = v & 0xff != 0;
}
extern "C" fn can_apply(this: u64, _s: u64, settings: u64, media: u64) -> u64 {
    let audio_only = matches!(container(&lock(&WRITERS.of(this)).file_type), Some("wav" | "aiff" | "caf"));
    settings_work(&text(media), settings, audio_only) as u64
}
fn settings_work(media: &str, settings: u64, audio_only: bool) -> bool {
    if settings == 0 {
        return true;
    }
    match media {
        "vide" => {
            let codec = text(setting(settings, &["AVVideoCodecKey"]));
            let code = <[u8; 4]>::try_from(codec.as_bytes()).map_or(0, u32::from_be_bytes);
            !audio_only && codec_index(code).is_some()
        }
        "soun" => asbd_from_settings(settings).is_some_and(|a| if a.is_pcm() { pcm_codec(&a).is_some() } else { a.format_id == F_AAC && !audio_only }),
        _ => false,
    }
}
extern "C" fn can_add(this: u64, _s: u64, input: u64) -> u64 {
    let w = WRITERS.of(this);
    let w = lock(&w);
    let audio_only = matches!(container(&w.file_type), Some("wav" | "aiff" | "caf"));
    let Some(i) = INPUTS.get(input).filter(|_| w.status == 0) else { return 0 };
    let i = lock(&i);
    (i.writer.load().id() == 0 && settings_work(&i.media, i.settings.id(), audio_only)) as u64
}
extern "C" fn add_input(this: u64, s: u64, input: u64) {
    if can_add(this, s, input) != 0 {
        lock(&INPUTS.of(input)).writer = Weak::new(this);
        lock(&WRITERS.of(this)).inputs.push(Strong::retain(input));
    }
}
extern "C" fn start_writing(this: u64, _s: u64) -> u64 {
    let w = WRITERS.of(this);
    let mut w = lock(&w);
    if w.status != 0 {
        return 0;
    }
    // Never replaces a file.
    if std::path::Path::new(&w.path).exists() {
        w.fail((ERR_FILE_EXISTS, "The file already exists.".into()));
        return 0;
    }
    w.status = WRITING;
    1
}
extern "C" fn finish_writing(this: u64, _s: u64) -> u64 {
    let w = WRITERS.of(this);
    let mut w = lock(&w);
    w.finish();
    (w.status == COMPLETED) as u64
}
extern "C" fn finish_async(this: u64, s: u64, handler: u64) {
    let (this, handler) = (Strong::retain(this), Block::copy(handler));
    std::thread::spawn(move || {
        attach_thread();
        finish_writing(this.id(), s);
        handler.call(&[]);
    });
}
extern "C" fn cancel_writing(this: u64, _s: u64) {
    let w = WRITERS.of(this);
    let mut w = lock(&w);
    if w.status == WRITING {
        w.status = CANCELLED;
        // Ours to delete: writing never starts on an existing file.
        if w.mux.take().is_some() {
            let _ = std::fs::remove_file(&w.path);
        }
    }
}

// --- AVAssetWriterInput ---

extern "C" fn input_init_hint(this: u64, _s: u64, media: u64, settings: u64, hint: u64) -> u64 {
    let i = INPUTS.of(this);
    let mut i = lock(&i);
    (i.media, i.settings) = (text(media), Strong::retain(settings));
    i.hint = cf::retain(hint as CFTypeRef) as usize;
    drop(i);
    this
}
extern "C" fn input_init(this: u64, s: u64, media: u64, settings: u64) -> u64 {
    input_init_hint(this, s, media, settings, 0)
}
extern "C" fn input_make(cls: u64, s: u64, media: u64, settings: u64) -> u64 {
    autorelease(input_init(alloc(cls), s, media, settings))
}
extern "C" fn input_make_hint(cls: u64, s: u64, media: u64, settings: u64, hint: u64) -> u64 {
    autorelease(input_init_hint(alloc(cls), s, media, settings, hint))
}
extern "C" fn input_media(this: u64, _s: u64) -> u64 {
    ns(&lock(&INPUTS.of(this)).media)
}
extern "C" fn input_settings(this: u64, _s: u64) -> u64 {
    lock(&INPUTS.of(this)).settings.id()
}
extern "C" fn input_hint(this: u64, _s: u64) -> u64 {
    lock(&INPUTS.of(this)).hint as u64
}
extern "C" fn real_time(this: u64, _s: u64) -> u64 {
    lock(&INPUTS.of(this)).real_time as u64
}
extern "C" fn set_real_time(this: u64, _s: u64, v: u64) {
    lock(&INPUTS.of(this)).real_time = v & 0xff != 0;
}
/// Samples are encoded as they arrive, so an open input is always ready.
fn wants_more(input: u64) -> bool {
    let i = INPUTS.of(input);
    let (writer, finished) = {
        let i = lock(&i);
        (i.writer.load(), i.finished)
    };
    let writing = WRITERS.get(writer.id()).is_some_and(|w| lock(&w).status == WRITING);
    writing && !finished
}
extern "C" fn is_ready(this: u64, _s: u64) -> u64 {
    wants_more(this) as u64
}
extern "C" fn append(this: u64, _s: u64, s: u64) -> u64 {
    let s = s as CFTypeRef;
    let image = unsafe { sample::CMSampleBufferGetImageBuffer(s) };
    append_with(this, sample::pts(s), |i, start| {
        if i.settings.id() == 0 {
            i.encoder = Encoder::Passthrough;
            i.take_encoded(s, start)
        } else if !image.is_null() {
            i.append_picture(image, sample::pts(s), unsafe { sample::CMSampleBufferGetDuration(s) }, start)
        } else {
            i.append_sound(s, start)
        }
    })
}
extern "C" fn mark_finished(this: u64, _s: u64) {
    let i = INPUTS.of(this);
    let writer = lock(&i).writer.load();
    let Some(w) = WRITERS.get(writer.id()) else { return };
    let mut w = lock(&w);
    if w.status == WRITING && !lock(&i).finished {
        let start = w.start.unwrap_or(time::ZERO);
        let completed = lock(&i).complete(start);
        if let Err(e) = completed.and_then(|_| w.pump(false)) {
            w.fail(e);
        }
    }
    drop(w);
    REQUESTS.of(this).stop();
}
extern "C" fn request_data(this: u64, _s: u64, queue: u64, block: u64) {
    let input = Weak::new(this);
    REQUESTS.of(this).start(queue, block, move || {
        let i = input.load();
        (i.id() != 0).then(|| wants_more(i.id()))
    });
}

// --- AVAssetWriterInputPixelBufferAdaptor ---

#[derive(Default)]
struct Adaptor {
    input: Strong,
    attributes: Strong,
    pool: usize,
}
impl Drop for Adaptor {
    fn drop(&mut self) {
        cf::release(self.pool as CFTypeRef);
    }
}
static ADAPTORS: States<Mutex<Adaptor>> = States::new();

extern "C" fn adaptor_init(this: u64, _s: u64, input: u64, attributes: u64) -> u64 {
    *lock(&ADAPTORS.of(this)) = Adaptor { input: Strong::retain(input), attributes: Strong::retain(attributes), pool: 0 };
    this
}
extern "C" fn adaptor_make(cls: u64, s: u64, input: u64, attributes: u64) -> u64 {
    autorelease(adaptor_init(alloc(cls), s, input, attributes))
}
extern "C" fn adaptor_input(this: u64, _s: u64) -> u64 {
    lock(&ADAPTORS.of(this)).input.id()
}
extern "C" fn adaptor_attributes(this: u64, _s: u64) -> u64 {
    lock(&ADAPTORS.of(this)).attributes.id()
}
/// Pixel buffers of the size and format the app described; nil until writing has started.
extern "C" fn adaptor_pool(this: u64, _s: u64) -> u64 {
    let a = ADAPTORS.of(this);
    let mut a = lock(&a);
    if a.pool == 0 && wants_more(a.input.id()) {
        let settings = lock(&INPUTS.of(a.input.id())).settings.clone();
        let get = |key: &str, setting_key: &str| {
            let own = setting_i64(a.attributes.id(), &[key, &format!("kCVPixelBuffer{key}Key")]);
            own.or_else(|| setting_i64(settings.id(), &[setting_key]))
        };
        let format = setting_i64(a.attributes.id(), &["PixelFormatType", "kCVPixelBufferPixelFormatTypeKey"]).map_or(cv::PF_BGRA, |f| f as u32);
        if let (Some(w), Some(h), Some(_)) = (get("Width", "AVVideoWidthKey"), get("Height", "AVVideoHeightKey"), ff_for_cv(format)) {
            a.pool = cv::create_pool(w as usize, h as usize, format) as usize;
        }
    }
    a.pool as u64
}

obuntu_bridge_audio::by_value! { @method
    obuntu_av_writer_start_session: |a, this| {
        let t = a.val::<CMTime>();
        let w = WRITERS.of(this);
        let mut w = lock(&w);
        if w.status == WRITING && w.start.is_none() && t.is_numeric() {
            w.start = Some(t);
        }
    }
    obuntu_av_writer_end_session: |a, this| {
        let t = a.val::<CMTime>();
        lock(&WRITERS.of(this)).end = t.is_numeric().then_some(t);
    }
    obuntu_av_writer_set_fragment: |a, this| {
        let t = a.val::<CMTime>();
        lock(&WRITERS.of(this)).fragment = (t.is_numeric() && t.value > 0).then_some(t);
    }
    obuntu_av_adaptor_append: |a, this| {
        let (image, pts) = (a.int() as CFTypeRef, a.val::<CMTime>());
        let input = lock(&ADAPTORS.of(this)).input.clone();
        a.ret_int(append_with(input.id(), pts, |i, start| i.append_picture(image, pts, time::INVALID, start)));
    }
}

pub fn register() {
    crate::forget_on_dealloc!(WRITERS, INPUTS, REQUESTS, ADAPTORS);
    let entry = |addr: usize| addr as Imp;
    define(
        "AVAssetWriter",
        "NSObject",
        &[("assetWriterWithURL:fileType:error:", writer_make as Imp)],
        &[
            ("initWithURL:fileType:error:", writer_init as Imp),
            ("outputURL", writer_url as Imp),
            ("outputFileType", writer_type as Imp),
            ("status", writer_status as Imp),
            ("error", writer_error as Imp),
            ("inputs", writer_inputs as Imp),
            ("shouldOptimizeForNetworkUse", for_network as Imp),
            ("setShouldOptimizeForNetworkUse:", set_for_network as Imp),
            ("setMovieFragmentInterval:", entry(swift_entry_addr!(obuntu_av_writer_set_fragment))),
            ("canApplyOutputSettings:forMediaType:", can_apply as Imp),
            ("canAddInput:", can_add as Imp),
            ("addInput:", add_input as Imp),
            ("startWriting", start_writing as Imp),
            ("startSessionAtSourceTime:", entry(swift_entry_addr!(obuntu_av_writer_start_session))),
            ("endSessionAtSourceTime:", entry(swift_entry_addr!(obuntu_av_writer_end_session))),
            ("finishWriting", finish_writing as Imp),
            ("finishWritingWithCompletionHandler:", finish_async as Imp),
            ("cancelWriting", cancel_writing as Imp),
        ],
    );
    define(
        "AVAssetWriterInput",
        "NSObject",
        &[("assetWriterInputWithMediaType:outputSettings:", input_make as Imp), ("assetWriterInputWithMediaType:outputSettings:sourceFormatHint:", input_make_hint as Imp)],
        &[
            ("initWithMediaType:outputSettings:", input_init as Imp),
            ("initWithMediaType:outputSettings:sourceFormatHint:", input_init_hint as Imp),
            ("mediaType", input_media as Imp),
            ("outputSettings", input_settings as Imp),
            ("sourceFormatHint", input_hint as Imp),
            ("expectsMediaDataInRealTime", real_time as Imp),
            ("setExpectsMediaDataInRealTime:", set_real_time as Imp),
            ("isReadyForMoreMediaData", is_ready as Imp),
            ("appendSampleBuffer:", append as Imp),
            ("markAsFinished", mark_finished as Imp),
            ("requestMediaDataWhenReadyOnQueue:usingBlock:", request_data as Imp),
        ],
    );
    define(
        "AVAssetWriterInputPixelBufferAdaptor",
        "NSObject",
        &[("assetWriterInputPixelBufferAdaptorWithAssetWriterInput:sourcePixelBufferAttributes:", adaptor_make as Imp)],
        &[
            ("initWithAssetWriterInput:sourcePixelBufferAttributes:", adaptor_init as Imp),
            ("assetWriterInput", adaptor_input as Imp),
            ("sourcePixelBufferAttributes", adaptor_attributes as Imp),
            ("pixelBufferPool", adaptor_pool as Imp),
            ("appendPixelBuffer:withPresentationTime:", entry(swift_entry_addr!(obuntu_av_adaptor_append))),
        ],
    );
}
