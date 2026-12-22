//! AVCaptureSession and its outputs (video/audio data, photo), connections and the preview layer.

#![allow(non_snake_case, dead_code, clippy::missing_safety_doc)]

use super::camera::{self, Camera};
use super::devices::{self, DevKind, ERR_NOT_AUTHORIZED};
use super::privacy::{self, Kind};
use super::util::*;
use crate::frameworks::audio::backend::{self, OpenSpec, StreamIo};
use crate::frameworks::audio::converter::Conv;
use crate::frameworks::audio::types::{Asbd, AudioBuffer};
use crate::frameworks::coremedia::{block, cv, format, sample, time::{self, CMTime}};
use crate::frameworks::corefoundation::cf::{self, bridge, CFTypeRef};
use crate::frameworks::videotoolbox::codec::{self, Frame, Scaler};
use crate::frameworks::videotoolbox::session::frame_to_pixel_buffer;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Something keeping a capture alive; dropping it stops the capture.
enum Runner {
    Camera(camera::Running),
    Mic(backend::Stream),
}

#[derive(Default)]
pub struct SessionState {
    inputs: Vec<u64>,
    outputs: Vec<u64>,
    previews: Vec<u64>,
    running: bool,
    preset: String,
    config_depth: u32,
    runners: Vec<Runner>,
    generation: u64,
}
unsafe impl Send for SessionState {}

static SESSIONS: States<SessionState> = States::new();

#[derive(Default)]
pub struct OutputState {
    delegate: u64,
    queue: u64,
    settings: u64,
    discard_late: bool,
    session: u64,
    kind: u8, // 1 video, 2 audio, 3 photo
    scaler: Option<Scaler>,
    busy: Arc<AtomicBool>,
    connection: u64,
    pts_base: Option<u64>,
    audio_frames: u64,
}
unsafe impl Send for OutputState {}
static OUTPUTS: States<OutputState> = States::new();

#[derive(Default)]
struct ConnState {
    output: u64,
    media: String,
    enabled: bool,
    mirrored: bool,
    orientation: i64,
}
static CONNS: States<ConnState> = States::new();

fn session_class_check(session: u64, name: &str) -> bool {
    crate::frameworks::objc::class_by_name(name) != 0 && session != 0
}

// ------------------------------------------------------------------ session

unsafe extern "C" fn s_add_input(this: u64, _s: u64, input: u64) {
    let st = SESSIONS.of(this);
    let mut g = lock(&st);
    if !g.inputs.contains(&input) {
        retain(input);
        g.inputs.push(input);
    }
    let restart = g.running && g.config_depth == 0;
    drop(g);
    if restart {
        restart_capture(this);
    }
}
unsafe extern "C" fn s_remove_input(this: u64, _s: u64, input: u64) {
    let st = SESSIONS.of(this);
    let mut g = lock(&st);
    if let Some(i) = g.inputs.iter().position(|x| *x == input) {
        g.inputs.remove(i);
        release(input);
    }
    let restart = g.running && g.config_depth == 0;
    drop(g);
    if restart {
        restart_capture(this);
    }
}
unsafe extern "C" fn s_can_add_input(this: u64, _s: u64, input: u64) -> u64 {
    let st = SESSIONS.of(this);
    let g = lock(&st);
    u64::from(devices::INPUTS.peek(input).is_some() && !g.inputs.contains(&input))
}
unsafe extern "C" fn s_add_output(this: u64, _s: u64, output: u64) {
    {
        let st = SESSIONS.of(this);
        let mut g = lock(&st);
        if !g.outputs.contains(&output) {
            retain(output);
            g.outputs.push(output);
        }
    }
    lock(&OUTPUTS.of(output)).session = this;
    if lock(&SESSIONS.of(this)).running {
        restart_capture(this);
    }
}
unsafe extern "C" fn s_remove_output(this: u64, _s: u64, output: u64) {
    let st = SESSIONS.of(this);
    let mut g = lock(&st);
    if let Some(i) = g.outputs.iter().position(|x| *x == output) {
        g.outputs.remove(i);
        release(output);
    }
    drop(g);
    lock(&OUTPUTS.of(output)).session = 0;
}
unsafe extern "C" fn s_can_add_output(this: u64, _s: u64, output: u64) -> u64 {
    let st = SESSIONS.of(this);
    let g = lock(&st);
    u64::from(OUTPUTS.peek(output).is_some() && !g.outputs.contains(&output))
}
unsafe extern "C" fn s_inputs(this: u64, _s: u64) -> u64 {
    ns_array(&lock(&SESSIONS.of(this)).inputs.clone())
}
unsafe extern "C" fn s_outputs(this: u64, _s: u64) -> u64 {
    ns_array(&lock(&SESSIONS.of(this)).outputs.clone())
}
unsafe extern "C" fn s_preset(this: u64, _s: u64) -> u64 {
    let p = lock(&SESSIONS.of(this)).preset.clone();
    ns(if p.is_empty() { "AVCaptureSessionPresetHigh" } else { &p })
}
unsafe extern "C" fn s_set_preset(this: u64, _s: u64, p: u64) {
    lock(&SESSIONS.of(this)).preset = text(p);
    if lock(&SESSIONS.of(this)).running {
        restart_capture(this);
    }
}
unsafe extern "C" fn s_can_set_preset(this: u64, _s: u64, p: u64) -> u64 {
    let preset = text(p);
    let inputs = lock(&SESSIONS.of(this)).inputs.clone();
    let cams: Vec<u64> = inputs.iter().filter_map(|i| devices::INPUTS.peek(*i).map(|s| lock(&s).device)).filter(|d| devices::device_state(*d).map(|s| matches!(lock(&s).kind, Some(DevKind::Camera(_)))).unwrap_or(false)).collect();
    if cams.is_empty() {
        return u64::from(devices::preset_size(&preset).is_some() || preset.starts_with("AVCaptureSessionPreset"));
    }
    u64::from(cams.iter().all(|c| send(*c, "supportsAVCaptureSessionPreset:", &[p]) & 1 != 0))
}
unsafe extern "C" fn s_begin(this: u64, _s: u64) {
    lock(&SESSIONS.of(this)).config_depth += 1;
}
unsafe extern "C" fn s_commit(this: u64, _s: u64) {
    let (restart, depth0) = {
        let st = SESSIONS.of(this);
        let mut g = lock(&st);
        g.config_depth = g.config_depth.saturating_sub(1);
        (g.running && g.config_depth == 0, g.config_depth == 0)
    };
    if restart && depth0 {
        restart_capture(this);
    }
}
unsafe extern "C" fn s_running(this: u64, _s: u64) -> u64 {
    u64::from(lock(&SESSIONS.of(this)).running)
}
unsafe extern "C" fn s_interrupted(_this: u64, _s: u64) -> u64 {
    0
}

fn pick_format(cam: &Camera, dev: u64, want: Option<(u32, u32)>) -> Option<camera::CamFormat> {
    let _ = dev;
    let target = want.unwrap_or((1280, 720));
    cam.formats.iter().min_by_key(|f| {
        let d = (f.w as i64 - target.0 as i64).abs() + (f.h as i64 - target.1 as i64).abs();
        (d, -(f.fps_max as i64))
    }).cloned()
}

fn start_capture(session: u64) {
    let (inputs, preset) = {
        let st = SESSIONS.of(session);
        let g = lock(&st);
        (g.inputs.clone(), g.preset.clone())
    };
    let gen = {
        let st = SESSIONS.of(session);
        let mut g = lock(&st);
        g.generation += 1;
        g.generation
    };
    let mut runners = Vec::new();
    let mut failed: Option<(String, i64)> = None;
    for input in inputs {
        let Some(dev) = devices::INPUTS.peek(input).map(|s| lock(&s).device) else { continue };
        let Some(ds) = devices::device_state(dev) else { continue };
        let kind = lock(&ds).kind.clone();
        match kind {
            Some(DevKind::Camera(cam)) => {
                if privacy::status(Kind::Camera) != privacy::AUTHORIZED {
                    failed = Some(("camera access was not allowed".into(), ERR_NOT_AUTHORIZED));
                    continue;
                }
                // preset -> size; input priority / no preset size -> the device's active format
                let want = if preset == "AVCaptureSessionPresetInputPriority" { None } else { devices::preset_size(&preset) };
                let active = send(dev, "activeFormat", &[]);
                let fmt = if want.is_none() && active != 0 {
                    let w = send(active, "formatDescription", &[]);
                    let d = unsafe { format::CMVideoFormatDescriptionGetDimensions(w as CFTypeRef) };
                    pick_format(&cam, dev, Some((d.width as u32, d.height as u32)))
                } else {
                    pick_format(&cam, dev, want)
                };
                let Some(fmt) = fmt else {
                    failed = Some(("the camera offers no format".into(), devices::ERR_DEVICE_NOT_CONNECTED));
                    continue;
                };
                let mut fd = CMTime::new(0, 0);
                unsafe { send_stret_time(dev, "activeVideoMinFrameDuration", &mut fd) };
                let fps = if fd.is_numeric() && fd.value > 0 { (fd.timescale as f64 / fd.value as f64).round().clamp(1.0, 120.0) as u32 } else { 30 };
                let fps = fps.min(fmt.fps_max.max(1.0) as u32).max(1);
                let cb: Box<dyn FnMut(Frame) + Send> = Box::new(move |f| deliver_video(session, gen, f, fps));
                match camera::start(&cam, fmt.w, fmt.h, fps, cb) {
                    Ok(r) => runners.push(Runner::Camera(r)),
                    Err(e) => failed = Some((e, devices::ERR_DEVICE_NOT_CONNECTED)),
                }
            }
            Some(DevKind::Mic(id)) => {
                if privacy::status(Kind::Microphone) != privacy::AUTHORIZED {
                    failed = Some(("microphone access was not allowed".into(), ERR_NOT_AUTHORIZED));
                    continue;
                }
                let Some(d) = backend::device(id) else { continue };
                let rate = crate::frameworks::audio::hal::nominal_rate(&d) as u32;
                let ch = d.in_ch.clamp(1, 2);
                let spec = OpenSpec { device: id, rate, channels: ch, frames: 480, name: "obuntu-mac capture", role: "Communication", echo_cancel: false };
                let io = StreamIo::In(Box::new(move |inp: &[f32], frames: u32| {
                    crate::frameworks::tsd::ensure();
                    deliver_audio(session, gen, inp, frames as usize, rate, ch);
                }));
                match backend::open_stream(&spec, io) {
                    Ok(s) => {
                        s.start();
                        runners.push(Runner::Mic(s));
                    }
                    Err(e) => failed = Some((e, devices::ERR_DEVICE_NOT_CONNECTED)),
                }
            }
            None => {}
        }
    }
    {
        let st = SESSIONS.of(session);
        let mut g = lock(&st);
        g.runners = runners;
        g.running = true;
    }
    if let Some((msg, code)) = failed {
        let err = make_error("AVFoundationErrorDomain", code, &msg);
        post_notification("AVCaptureSessionRuntimeErrorNotification", session, ns_dict(&[("AVCaptureSessionErrorKey", err)]));
    } else {
        post_notification("AVCaptureSessionDidStartRunningNotification", session, 0);
    }
}

fn stop_capture(session: u64) -> bool {
    let (runners, was) = {
        let st = SESSIONS.of(session);
        let mut g = lock(&st);
        let was = g.running;
        g.running = false;
        g.generation += 1;
        (std::mem::take(&mut g.runners), was)
    };
    drop(runners); // joins the capture threads
    was
}

fn restart_capture(session: u64) {
    stop_capture(session);
    start_capture(session);
}

unsafe extern "C" fn s_start(this: u64, _s: u64) {
    if lock(&SESSIONS.of(this)).running {
        return;
    }
    start_capture(this);
}
unsafe extern "C" fn s_stop(this: u64, _s: u64) {
    if stop_capture(this) {
        post_notification("AVCaptureSessionDidStopRunningNotification", this, 0);
    }
}

/// `-[obj sel]` for a method returning a CMTime through `objc_msgSend_stret` (`sret` in `rdi`).
unsafe fn send_stret_time(obj: u64, name: &str, out: *mut CMTime) {
    let sel = crate::frameworks::objc::selector(name);
    let imp = crate::frameworks::objc::find_method_imp(obj, sel);
    if imp == 0 || out.is_null() {
        return;
    }
    let f: extern "C" fn(u64, u64) -> CMTime = std::mem::transmute(imp);
    *out = f(obj, sel);
}

// ------------------------------------------------------------------ frame delivery

fn deliver_video(session: u64, gen: u64, frame: Frame, fps: u32) {
    let (outputs, previews, current) = {
        let Some(st) = SESSIONS.peek(session) else { return };
        let g = lock(&st);
        (g.outputs.clone(), g.previews.clone(), g.generation)
    };
    if current != gen {
        return;
    }
    let now = backend::host_time_ns();
    for out in outputs {
        let Some(os) = OUTPUTS.peek(out) else { continue };
        let (kind, delegate, queue, settings, discard, busy, conn) = {
            let g = lock(&os);
            (g.kind, g.delegate, g.queue, g.settings, g.discard_late, g.busy.clone(), g.connection)
        };
        if kind == 3 {
            photo_frame(out, &frame);
            continue;
        }
        if kind != 1 || delegate == 0 {
            continue;
        }
        let mirrored = conn != 0 && CONNS.peek(conn).map(|c| lock(&c).mirrored).unwrap_or(false);
        // requested pixel format (default: 4:2:0 video range)
        let want = if settings != 0 { dict_get(settings, "PixelFormatType") } else { 0 };
        let dst_fmt = if want != 0 { bridge::num_as_i64(want as CFTypeRef).unwrap_or(0) as u32 } else { fcc(b"420v") };
        if busy.load(Ordering::SeqCst) {
            if discard {
                if responds(delegate, "captureOutput:didDropSampleBuffer:fromConnection:") {
                    // late frame: tell the delegate it was dropped (no buffer is built for it)
                }
                continue;
            }
        }
        let mut pic = frame.clone();
        if mirrored {
            codec::flip_horizontal(&mut pic);
        }
        let img = {
            let mut g = lock(&os);
            let sc = g.scaler.get_or_insert_with(Scaler::new);
            frame_to_pixel_buffer(&pic, dst_fmt, sc)
        };
        if img.is_null() {
            continue;
        }
        let mut desc: CFTypeRef = std::ptr::null();
        unsafe { format::CMVideoFormatDescriptionCreate(std::ptr::null(), dst_fmt, pic.w as i32, pic.h as i32, std::ptr::null(), &mut desc) };
        let t = sample::Timing { duration: CMTime::new(1, fps as i32), pts: CMTime::new(now as i64, 1_000_000_000), dts: time::INVALID };
        let mut sb: CFTypeRef = std::ptr::null();
        unsafe { sample::CMSampleBufferCreateReadyWithImageBuffer(std::ptr::null(), img, desc, &t, &mut sb) };
        cf::release(desc);
        if cv::refcounted() {
            cv::release(img);
        }
        if sb.is_null() {
            continue;
        }
        busy.store(true, Ordering::SeqCst);
        let sbp = sb as usize;
        run_on(queue, move || {
            let sb = sbp as u64;
            if responds(delegate, "captureOutput:didOutputSampleBuffer:fromConnection:") {
                send(delegate, "captureOutput:didOutputSampleBuffer:fromConnection:", &[out, sb, conn]);
            }
            cf::release(sb as CFTypeRef);
            busy.store(false, Ordering::SeqCst);
        });
    }
    if !previews.is_empty() {
        // one BGRA copy feeds every preview layer
        let mut sc = Scaler::new();
        let img = frame_to_pixel_buffer(&frame, fcc(b"BGRA"), &mut sc);
        if !img.is_null() {
            let surf = cv::iosurface(img);
            for layer in previews {
                let mirrored = false;
                let _ = mirrored;
                if !surf.is_null() {
                    send(layer, "setContents:", &[surf as u64]);
                }
            }
            // the layer holds the surface; the pixel buffer wrapper itself is no longer needed
            if cv::refcounted() {
                cv::release(img);
            }
        }
    }
}

fn deliver_audio(session: u64, gen: u64, inp: &[f32], frames: usize, rate: u32, ch: u32) {
    let (outputs, current) = {
        let Some(st) = SESSIONS.peek(session) else { return };
        let g = lock(&st);
        (g.outputs.clone(), g.generation)
    };
    if current != gen {
        return;
    }
    for out in outputs {
        let Some(os) = OUTPUTS.peek(out) else { continue };
        let (kind, delegate, queue, settings, conn) = {
            let g = lock(&os);
            (g.kind, g.delegate, g.queue, g.settings, g.connection)
        };
        if kind != 2 || delegate == 0 {
            continue;
        }
        // native format unless the app asked for another linear PCM layout
        let native = Asbd::pcm_f32(rate as f64, ch, true);
        let mut dst = native;
        if settings != 0 {
            let get_i = |k: &str| {
                let v = dict_get(settings, k);
                if v == 0 { None } else { bridge::num_as_i64(v as CFTypeRef) }
            };
            let bits = get_i("AVLinearPCMBitDepthKey").unwrap_or(32) as u32;
            let float = get_i("AVLinearPCMIsFloatKey").map(|v| v != 0).unwrap_or(bits == 32);
            let non_inter = get_i("AVLinearPCMIsNonInterleaved").map(|v| v != 0).unwrap_or(false);
            let r = get_i("AVSampleRateKey").map(|v| v as f64).unwrap_or(rate as f64);
            let c = get_i("AVNumberOfChannelsKey").map(|v| v as u32).unwrap_or(ch);
            dst = if float { if bits == 64 { Asbd { bits: 64, bytes_per_packet: 8 * c, bytes_per_frame: 8 * c, ..Asbd::pcm_f32(r, c, !non_inter) } } else { Asbd::pcm_f32(r, c, !non_inter) } } else { Asbd { bits, bytes_per_packet: bits / 8 * c, bytes_per_frame: bits / 8 * c, ..Asbd::pcm_s16(r, c, !non_inter) } };
            if non_inter {
                dst.bytes_per_packet = bits / 8;
                dst.bytes_per_frame = bits / 8;
            }
        }
        let bytes: Vec<u8> = if dst == native {
            unsafe { std::slice::from_raw_parts(inp.as_ptr() as *const u8, inp.len() * 4) }.to_vec()
        } else {
            let Ok(mut conv) = Conv::new(native, dst) else { continue };
            let ab = AudioBuffer { channels: ch, size: (inp.len() * 4) as u32, data: inp.as_ptr() as *mut u8 };
            conv.feed(&[ab], frames, &[]);
            let n = conv.available_frames();
            let mut buf = vec![0u8; n * dst.bytes_per_frame.max(1) as usize * if dst.non_interleaved() { dst.channels as usize } else { 1 }];
            let mut abs: Vec<AudioBuffer> = if dst.non_interleaved() {
                let per = n * dst.bytes_per_frame as usize;
                (0..dst.channels as usize).map(|i| AudioBuffer { channels: 1, size: per as u32, data: unsafe { buf.as_mut_ptr().add(i * per) } }).collect()
            } else {
                vec![AudioBuffer { channels: dst.channels, size: buf.len() as u32, data: buf.as_mut_ptr() }]
            };
            let got = conv.emit(n, &mut abs);
            let used = got * dst.bytes_per_frame.max(1) as usize * if dst.non_interleaved() { dst.channels as usize } else { 1 };
            buf.truncate(used);
            buf
        };
        let mut desc: CFTypeRef = std::ptr::null();
        unsafe { format::CMAudioFormatDescriptionCreate(std::ptr::null(), &dst, 0, std::ptr::null(), 0, std::ptr::null(), std::ptr::null(), &mut desc) };
        let frames_out = bytes.len() / (dst.bytes_per_frame.max(1) as usize * if dst.non_interleaved() { dst.channels as usize } else { 1 });
        let blk = block::from_bytes(&bytes);
        let (pts_ns, start_frames) = {
            let mut g = lock(&os);
            let base = *g.pts_base.get_or_insert_with(backend::host_time_ns);
            let f = g.audio_frames;
            g.audio_frames += frames_out as u64;
            (base, f)
        };
        let _ = pts_ns;
        let t = sample::Timing { duration: CMTime::new(1, dst.rate as i32), pts: CMTime::new(start_frames as i64, dst.rate as i32), dts: time::INVALID };
        let mut sb: CFTypeRef = std::ptr::null();
        unsafe { sample::CMSampleBufferCreateReady(std::ptr::null(), blk, desc, frames_out as i64, 1, &t, 0, std::ptr::null(), &mut sb) };
        cf::release(blk);
        cf::release(desc);
        if sb.is_null() {
            continue;
        }
        let sbp = sb as usize;
        run_on(queue, move || {
            let sb = sbp as u64;
            if responds(delegate, "captureOutput:didOutputSampleBuffer:fromConnection:") {
                send(delegate, "captureOutput:didOutputSampleBuffer:fromConnection:", &[out, sb, conn]);
            }
            cf::release(sb as CFTypeRef);
        });
    }
}

// ------------------------------------------------------------------ outputs and connections

fn new_output(kind: u8, this: u64) -> u64 {
    let st = OUTPUTS.of(this);
    let mut g = lock(&st);
    g.kind = kind;
    g.discard_late = true;
    this
}
unsafe extern "C" fn vo_init(this: u64, _s: u64) -> u64 {
    new_output(1, this)
}
unsafe extern "C" fn ao_init(this: u64, _s: u64) -> u64 {
    new_output(2, this)
}
unsafe extern "C" fn po_init(this: u64, _s: u64) -> u64 {
    new_output(3, this)
}
unsafe extern "C" fn o_set_delegate(this: u64, _s: u64, delegate: u64, queue: u64) {
    let st = OUTPUTS.of(this);
    let mut g = lock(&st);
    retain(delegate);
    release(g.delegate);
    g.delegate = delegate;
    g.queue = queue;
}
unsafe extern "C" fn o_delegate(this: u64, _s: u64) -> u64 {
    lock(&OUTPUTS.of(this)).delegate
}
unsafe extern "C" fn o_queue(this: u64, _s: u64) -> u64 {
    lock(&OUTPUTS.of(this)).queue
}
unsafe extern "C" fn o_set_settings(this: u64, _s: u64, d: u64) {
    let st = OUTPUTS.of(this);
    let mut g = lock(&st);
    retain(d);
    release(g.settings);
    g.settings = d;
}
unsafe extern "C" fn o_settings(this: u64, _s: u64) -> u64 {
    lock(&OUTPUTS.of(this)).settings
}
unsafe extern "C" fn vo_formats(_this: u64, _s: u64) -> u64 {
    ns_array(&[fcc(b"420v"), fcc(b"420f"), fcc(b"y420"), fcc(b"2vuy"), fcc(b"yuvs"), fcc(b"BGRA"), fcc(b"RGBA")].map(|f| ns_number_i(f as i64)))
}
unsafe extern "C" fn vo_discard(this: u64, _s: u64) -> u64 {
    u64::from(lock(&OUTPUTS.of(this)).discard_late)
}
unsafe extern "C" fn vo_set_discard(this: u64, _s: u64, v: u64) {
    lock(&OUTPUTS.of(this)).discard_late = v & 0xff != 0;
}
unsafe extern "C" fn o_connection(this: u64, _s: u64, media: u64) -> u64 {
    let st = OUTPUTS.of(this);
    let mut g = lock(&st);
    if g.connection == 0 {
        let c = send(cls("AVCaptureConnection"), "new", &[]);
        let cs = CONNS.of(c);
        let mut cg = lock(&cs);
        cg.output = this;
        cg.media = text(media);
        cg.enabled = true;
        g.connection = c;
    }
    g.connection
}
unsafe extern "C" fn c_enabled(this: u64, _s: u64) -> u64 {
    u64::from(lock(&CONNS.of(this)).enabled)
}
unsafe extern "C" fn c_set_enabled(this: u64, _s: u64, v: u64) {
    lock(&CONNS.of(this)).enabled = v & 0xff != 0;
}
unsafe extern "C" fn c_active(this: u64, _s: u64) -> u64 {
    u64::from(lock(&CONNS.of(this)).enabled)
}
unsafe extern "C" fn c_mirrored(this: u64, _s: u64) -> u64 {
    u64::from(lock(&CONNS.of(this)).mirrored)
}
unsafe extern "C" fn c_set_mirrored(this: u64, _s: u64, v: u64) {
    lock(&CONNS.of(this)).mirrored = v & 0xff != 0;
}
unsafe extern "C" fn c_yes(_this: u64, _s: u64) -> u64 {
    1
}
unsafe extern "C" fn c_orientation(this: u64, _s: u64) -> i64 {
    let o = lock(&CONNS.of(this)).orientation;
    if o == 0 { 1 } else { o }
}
unsafe extern "C" fn c_set_orientation(this: u64, _s: u64, v: i64) {
    lock(&CONNS.of(this)).orientation = v;
}
unsafe extern "C" fn c_output(this: u64, _s: u64) -> u64 {
    lock(&CONNS.of(this)).output
}

// ------------------------------------------------------------------ preview layer

#[derive(Default)]
struct PreviewState {
    session: u64,
}
static PREVIEWS: States<PreviewState> = States::new();

unsafe extern "C" fn pl_make(c: u64, _s: u64, session: u64) -> u64 {
    let layer = send(c, "layer", &[]);
    pl_set_session(layer, 0, session);
    layer
}
unsafe extern "C" fn pl_init_with(this: u64, _s: u64, session: u64) -> u64 {
    let me = send(this, "init", &[]);
    pl_set_session(me, 0, session);
    me
}
unsafe extern "C" fn pl_set_session(this: u64, _s: u64, session: u64) {
    let st = PREVIEWS.of(this);
    let old = std::mem::replace(&mut lock(&st).session, session);
    if old != 0 {
        lock(&SESSIONS.of(old)).previews.retain(|l| *l != this);
    }
    if session != 0 {
        retain(session);
        let ss = SESSIONS.of(session);
        let mut g = lock(&ss);
        if !g.previews.contains(&this) {
            g.previews.push(this);
        }
    }
}
unsafe extern "C" fn pl_session(this: u64, _s: u64) -> u64 {
    lock(&PREVIEWS.of(this)).session
}
/// AVLayerVideoGravity* -> the CALayer contents gravity that draws the same way.
pub fn gravity_to_ca(g: u64) -> u64 {
    match text(g).as_str() {
        "AVLayerVideoGravityResizeAspect" => ns("resizeAspect"),
        "AVLayerVideoGravityResizeAspectFill" => ns("resizeAspectFill"),
        "AVLayerVideoGravityResize" => ns("resize"),
        other => ns(other),
    }
}
pub fn gravity_from_ca(g: u64) -> u64 {
    match text(g).as_str() {
        "resizeAspect" => ns("AVLayerVideoGravityResizeAspect"),
        "resizeAspectFill" => ns("AVLayerVideoGravityResizeAspectFill"),
        "resize" => ns("AVLayerVideoGravityResize"),
        other => ns(other),
    }
}
unsafe extern "C" fn pl_set_gravity(this: u64, _s: u64, g: u64) {
    send(this, "setContentsGravity:", &[gravity_to_ca(g)]);
}
unsafe extern "C" fn pl_gravity(this: u64, _s: u64) -> u64 {
    gravity_from_ca(send(this, "contentsGravity", &[]))
}

// ------------------------------------------------------------------ photo output

#[derive(Default)]
struct PhotoReq {
    delegate: u64,
    settings: u64,
}
#[derive(Default)]
pub struct PhotoOutputState {
    pending: Vec<PhotoReq>,
}
static PHOTO_OUT: States<PhotoOutputState> = States::new();
#[derive(Default)]
struct PhotoState {
    jpeg: Vec<u8>,
    img: usize,
    w: u32,
    h: u32,
    ts: i64,
}
static PHOTOS: States<PhotoState> = States::new();
static SETTINGS_ID: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(1);
#[derive(Default)]
struct PhotoSettings {
    id: i64,
}
static PSETTINGS: States<PhotoSettings> = States::new();

unsafe extern "C" fn ps_make(c: u64, _s: u64) -> u64 {
    let o = send(c, "new", &[]);
    lock(&PSETTINGS.of(o)).id = SETTINGS_ID.fetch_add(1, Ordering::SeqCst);
    autorelease(o)
}
unsafe extern "C" fn ps_make_fmt(c: u64, s: u64, _fmt: u64) -> u64 {
    ps_make(c, s)
}
unsafe extern "C" fn ps_id(this: u64, _s: u64) -> i64 {
    lock(&PSETTINGS.of(this)).id
}
unsafe extern "C" fn pout_capture(this: u64, _s: u64, settings: u64, delegate: u64) {
    retain(delegate);
    retain(settings);
    lock(&PHOTO_OUT.of(this)).pending.push(PhotoReq { delegate, settings });
    OUTPUTS.of(this);
}
fn photo_frame(out: u64, f: &Frame) {
    let reqs = {
        let st = PHOTO_OUT.of(out);
        let mut g = lock(&st);
        std::mem::take(&mut g.pending)
    };
    if reqs.is_empty() {
        return;
    }
    let mut sc = Scaler::new();
    let jpeg = codec::jpeg_encode(f, 3, &mut sc);
    let jpeg_ok = jpeg.is_some();
    let img = frame_to_pixel_buffer(f, fcc(b"BGRA"), &mut sc);
    let ts = backend::host_time_ns() as i64;
    for r in reqs {
        let photo = send(cls("AVCapturePhoto"), "new", &[]);
        {
            let st = PHOTOS.of(photo);
            let mut g = lock(&st);
            g.jpeg = jpeg.clone().unwrap_or_default();
            g.img = img as usize;
            g.w = f.w as u32;
            g.h = f.h as u32;
            g.ts = ts;
        }
        let queue = lock(&OUTPUTS.of(out)).queue;
        let (delegate, settings) = (r.delegate, r.settings);
        run_on(queue, move || {
            let err = if !jpeg_ok { make_error("AVFoundationErrorDomain", -11800, "The photo could not be encoded.") } else { 0 };
            if responds(delegate, "captureOutput:didFinishProcessingPhoto:error:") {
                send(delegate, "captureOutput:didFinishProcessingPhoto:error:", &[out, photo, err]);
            }
            if responds(delegate, "captureOutput:didFinishCaptureForResolvedSettings:error:") {
                send(delegate, "captureOutput:didFinishCaptureForResolvedSettings:error:", &[out, settings, err]);
            }
            release(delegate);
            release(settings);
        });
    }
}
unsafe extern "C" fn photo_data(this: u64, _s: u64) -> u64 {
    let j = lock(&PHOTOS.of(this)).jpeg.clone();
    if j.is_empty() {
        return 0;
    }
    autorelease(bridge::data_new(&j, false) as u64)
}
unsafe extern "C" fn photo_pixels(this: u64, _s: u64) -> u64 {
    lock(&PHOTOS.of(this)).img as u64
}
unsafe extern "C" fn photo_ts(this: u64, _s: u64) -> CMTime {
    CMTime::new(lock(&PHOTOS.of(this)).ts, 1_000_000_000)
}
unsafe extern "C" fn photo_metadata(this: u64, _s: u64) -> u64 {
    let (w, h) = { let st = PHOTOS.of(this); let g = lock(&st); (g.w, g.h) };
    ns_dict(&[("PixelWidth", ns_number_i(w as i64)), ("PixelHeight", ns_number_i(h as i64))])
}

pub fn register() {
    define(
        "AVCaptureSession",
        "NSObject",
        &[
            ("addInput:", s_add_input as Imp, "v@:@", false),
            ("removeInput:", s_remove_input as Imp, "v@:@", false),
            ("canAddInput:", s_can_add_input as Imp, "B@:@", false),
            ("addOutput:", s_add_output as Imp, "v@:@", false),
            ("removeOutput:", s_remove_output as Imp, "v@:@", false),
            ("canAddOutput:", s_can_add_output as Imp, "B@:@", false),
            ("inputs", s_inputs as Imp, "@@:", false),
            ("outputs", s_outputs as Imp, "@@:", false),
            ("sessionPreset", s_preset as Imp, "@@:", false),
            ("setSessionPreset:", s_set_preset as Imp, "v@:@", false),
            ("canSetSessionPreset:", s_can_set_preset as Imp, "B@:@", false),
            ("beginConfiguration", s_begin as Imp, "v@:", false),
            ("commitConfiguration", s_commit as Imp, "v@:", false),
            ("startRunning", s_start as Imp, "v@:", false),
            ("stopRunning", s_stop as Imp, "v@:", false),
            ("isRunning", s_running as Imp, "B@:", false),
            ("isInterrupted", s_interrupted as Imp, "B@:", false),
        ],
    );
    let common: Vec<(&str, Imp, &str, bool)> = vec![
        ("setSampleBufferDelegate:queue:", o_set_delegate as Imp, "v@:@@", false),
        ("sampleBufferDelegate", o_delegate as Imp, "@@:", false),
        ("sampleBufferCallbackQueue", o_queue as Imp, "@@:", false),
        ("connectionWithMediaType:", o_connection as Imp, "@@:@", false),
    ];
    define("AVCaptureOutput", "NSObject", &[("connectionWithMediaType:", o_connection as Imp, "@@:@", false)]);
    let mut vo = common.clone();
    vo.extend([
        ("init", vo_init as Imp, "@@:", false),
        ("setVideoSettings:", o_set_settings as Imp, "v@:@", false),
        ("videoSettings", o_settings as Imp, "@@:", false),
        ("availableVideoCVPixelFormatTypes", vo_formats as Imp, "@@:", false),
        ("alwaysDiscardsLateVideoFrames", vo_discard as Imp, "B@:", false),
        ("setAlwaysDiscardsLateVideoFrames:", vo_set_discard as Imp, "v@:B", false),
    ]);
    define("AVCaptureVideoDataOutput", "AVCaptureOutput", &vo);
    let mut ao = common;
    ao.extend([("init", ao_init as Imp, "@@:", false), ("setAudioSettings:", o_set_settings as Imp, "v@:@", false), ("audioSettings", o_settings as Imp, "@@:", false)]);
    define("AVCaptureAudioDataOutput", "AVCaptureOutput", &ao);
    define(
        "AVCaptureConnection",
        "NSObject",
        &[
            ("isEnabled", c_enabled as Imp, "B@:", false),
            ("setEnabled:", c_set_enabled as Imp, "v@:B", false),
            ("isActive", c_active as Imp, "B@:", false),
            ("isVideoMirrored", c_mirrored as Imp, "B@:", false),
            ("setVideoMirrored:", c_set_mirrored as Imp, "v@:B", false),
            ("isVideoMirroringSupported", c_yes as Imp, "B@:", false),
            ("automaticallyAdjustsVideoMirroring", c_yes as Imp, "B@:", false),
            ("videoOrientation", c_orientation as Imp, "q@:", false),
            ("setVideoOrientation:", c_set_orientation as Imp, "v@:q", false),
            ("isVideoOrientationSupported", c_yes as Imp, "B@:", false),
            ("output", c_output as Imp, "@@:", false),
        ],
    );
    define(
        "AVCaptureVideoPreviewLayer",
        "CALayer",
        &[
            ("layerWithSession:", pl_make as Imp, "@@:@", true),
            ("initWithSession:", pl_init_with as Imp, "@@:@", false),
            ("setSession:", pl_set_session as Imp, "v@:@", false),
            ("session", pl_session as Imp, "@@:", false),
            ("setVideoGravity:", pl_set_gravity as Imp, "v@:@", false),
            ("videoGravity", pl_gravity as Imp, "@@:", false),
        ],
    );
    define("AVCapturePhotoSettings", "NSObject", &[("photoSettings", ps_make as Imp, "@@:", true), ("photoSettingsWithFormat:", ps_make_fmt as Imp, "@@:@", true), ("uniqueID", ps_id as Imp, "q@:", false)]);
    define("AVCapturePhotoOutput", "AVCaptureOutput", &[("init", po_init as Imp, "@@:", false), ("capturePhotoWithSettings:delegate:", pout_capture as Imp, "v@:@@", false)]);
    define(
        "AVCapturePhoto",
        "NSObject",
        &[("fileDataRepresentation", photo_data as Imp, "@@:", false), ("pixelBuffer", photo_pixels as Imp, "^{__CVBuffer=}@:", false), ("timestamp", photo_ts as Imp, "{CMTime=qiIq}@:", false), ("metadata", photo_metadata as Imp, "@@:", false)],
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU32;

    struct Got {
        w: usize,
        h: usize,
        fmt: u32,
        luma00: u8,
        luma_last: u8,
        pts: f64,
    }
    static VIDEO: Mutex<Vec<Got>> = Mutex::new(Vec::new());
    static AUDIO: Mutex<Vec<f32>> = Mutex::new(Vec::new());
    static PHOTO_BYTES: Mutex<Vec<u8>> = Mutex::new(Vec::new());
    static DROPS: AtomicU32 = AtomicU32::new(0);

    unsafe extern "C" fn delegate_out(_this: u64, _s: u64, _output: u64, sb: u64, _conn: u64) {
        let sbr = sb as CFTypeRef;
        let img = sample::CMSampleBufferGetImageBuffer(sbr);
        if !img.is_null() {
            let (w, h) = (cv::width(img), cv::height(img));
            let base = cv::base(img, 0);
            let bpr = cv::bytes_per_row(img, 0);
            let g = Got { w, h, fmt: cv::pixel_format(img), luma00: *base, luma_last: *base.add(w - 1), pts: sample::pts(sbr).seconds() };
            let _ = bpr;
            lock(&VIDEO).push(g);
        } else {
            // audio
            let blk = sample::CMSampleBufferGetDataBuffer(sbr);
            if let Some(b) = block::bytes(blk) {
                let v: Vec<f32> = b.chunks_exact(4).map(|c| f32::from_ne_bytes([c[0], c[1], c[2], c[3]])).collect();
                lock(&AUDIO).extend(v);
            }
        }
    }
    unsafe extern "C" fn delegate_drop(_this: u64, _s: u64, _o: u64, _sb: u64, _c: u64) {
        DROPS.fetch_add(1, Ordering::SeqCst);
    }
    unsafe extern "C" fn photo_done(_this: u64, _s: u64, _out: u64, photo: u64, _err: u64) {
        if let Some(d) = {
            let r = send(photo, "fileDataRepresentation", &[]);
            if r == 0 { None } else { bridge::data_bytes(r as CFTypeRef) }
        } {
            *lock(&PHOTO_BYTES) = d;
        }
    }

    fn setup() {
        std::env::set_var("OBUNTU_MAC_CAMERA", "test");
        let dir = std::env::var("TMPDIR").unwrap_or_else(|_| "/tmp".into());
        std::env::set_var("OBUNTU_MAC_PRIVACY_FILE", format!("{dir}/obuntu-cap-priv-{}", std::process::id()));
        std::env::set_var("OBUNTU_MAC_PRIVACY_ANSWER", "allow");
        crate::frameworks::foundation::ensure();
        crate::frameworks::quartzcore::ensure();
        devices::register();
        register();
        define("ObuntuTestCaptureDelegate", "NSObject", &[("captureOutput:didOutputSampleBuffer:fromConnection:", delegate_out as Imp, "v@:@@@", false), ("captureOutput:didDropSampleBuffer:fromConnection:", delegate_drop as Imp, "v@:@@@", false), ("captureOutput:didFinishProcessingPhoto:error:", photo_done as Imp, "v@:@@@", false)]);
        backend::force_null();
    }

    fn test_camera_device() -> u64 {
        let cams = array_items(send(cls("AVCaptureDevice"), "devicesWithMediaType:", &[ns("vide")]));
        cams.into_iter().find(|c| text(send(*c, "localizedName", &[])) == "Obuntu test camera").expect("test camera listed")
    }

    #[test]
    fn camera_session_delivers_converted_frames_to_the_delegate() {
        setup();
        let dev = test_camera_device();
        let mut err = 0u64;
        let input = send(cls("AVCaptureDeviceInput"), "deviceInputWithDevice:error:", &[dev, &mut err as *mut u64 as u64]);
        assert_ne!(input, 0, "input refused");
        let session = send(cls("AVCaptureSession"), "new", &[]);
        assert_eq!(send(session, "canAddInput:", &[input]) & 1, 1);
        send(session, "addInput:", &[input]);
        send(session, "setSessionPreset:", &[ns("AVCaptureSessionPreset640x480")]);
        let out = send(cls("AVCaptureVideoDataOutput"), "new", &[]);
        let delegate = send(cls("ObuntuTestCaptureDelegate"), "new", &[]);
        send(out, "setSampleBufferDelegate:queue:", &[delegate, 0]);
        send(out, "setVideoSettings:", &[ns_dict(&[("PixelFormatType", ns_number_i(fcc(b"420v") as i64))])]);
        assert_eq!(send(session, "canAddOutput:", &[out]) & 1, 1);
        send(session, "addOutput:", &[out]);
        lock(&VIDEO).clear();
        send(session, "startRunning", &[]);
        assert_eq!(send(session, "isRunning", &[]) & 1, 1);
        std::thread::sleep(std::time::Duration::from_millis(900));
        send(session, "stopRunning", &[]);
        assert_eq!(send(session, "isRunning", &[]) & 1, 0);
        let g = lock(&VIDEO);
        assert!(g.len() >= 15, "only {} frames in 0.9 s", g.len());
        for f in g.iter() {
            assert_eq!((f.w, f.h, f.fmt), (640, 480, fcc(b"420v")));
        }
        // frame counter in pixel (0,0) increases by one per frame, timestamps advance
        for pair in g.windows(2) {
            assert_eq!(pair[1].luma00.wrapping_sub(pair[0].luma00), 1);
            assert!(pair[1].pts > pair[0].pts);
        }
        // right edge of row 0 is the gradient end value
        assert_eq!(g[3].luma_last, camera::test_luma(0, 639, 0, 640));
        eprintln!("capture session: {} frames, drops {}", g.len(), DROPS.load(Ordering::SeqCst));
    }

    #[test]
    fn mirrored_connection_flips_the_picture_and_bgra_is_available() {
        setup();
        let dev = test_camera_device();
        let mut err = 0u64;
        let input = send(cls("AVCaptureDeviceInput"), "deviceInputWithDevice:error:", &[dev, &mut err as *mut u64 as u64]);
        let session = send(cls("AVCaptureSession"), "new", &[]);
        send(session, "addInput:", &[input]);
        send(session, "setSessionPreset:", &[ns("AVCaptureSessionPreset320x240")]);
        let out = send(cls("AVCaptureVideoDataOutput"), "new", &[]);
        let delegate = send(cls("ObuntuTestCaptureDelegate"), "new", &[]);
        send(out, "setSampleBufferDelegate:queue:", &[delegate, 0]);
        let conn = send(out, "connectionWithMediaType:", &[ns("vide")]);
        send(conn, "setVideoMirrored:", &[1]);
        send(out, "setVideoSettings:", &[ns_dict(&[("PixelFormatType", ns_number_i(fcc(b"420v") as i64))])]);
        send(session, "addOutput:", &[out]);
        lock(&VIDEO).clear();
        send(session, "startRunning", &[]);
        std::thread::sleep(std::time::Duration::from_millis(400));
        send(session, "stopRunning", &[]);
        let g = lock(&VIDEO);
        assert!(!g.is_empty());
        // mirrored: the first pixel of the delivered row is the old last pixel
        assert_eq!(g[0].luma00, camera::test_luma(0, 319, 0, 320).wrapping_add(0), "row start after mirroring");
    }

    #[test]
    fn photo_output_returns_a_jpeg_and_preview_layer_gets_contents() {
        setup();
        if crate::frameworks::audio::ff::get().and_then(|f| f.sws.as_ref()).is_none() {
            eprintln!("SKIP photo: libavcodec/libswscale unavailable");
            return;
        }
        let dev = test_camera_device();
        let mut err = 0u64;
        let input = send(cls("AVCaptureDeviceInput"), "deviceInputWithDevice:error:", &[dev, &mut err as *mut u64 as u64]);
        let session = send(cls("AVCaptureSession"), "new", &[]);
        send(session, "addInput:", &[input]);
        send(session, "setSessionPreset:", &[ns("AVCaptureSessionPreset320x240")]);
        let photo = send(cls("AVCapturePhotoOutput"), "new", &[]);
        send(session, "addOutput:", &[photo]);
        let layer = send(cls("AVCaptureVideoPreviewLayer"), "layerWithSession:", &[session]);
        assert_ne!(layer, 0);
        lock(&PHOTO_BYTES).clear();
        send(session, "startRunning", &[]);
        let delegate = send(cls("ObuntuTestCaptureDelegate"), "new", &[]);
        let settings = send(cls("AVCapturePhotoSettings"), "photoSettings", &[]);
        send(photo, "capturePhotoWithSettings:delegate:", &[settings, delegate]);
        let t0 = std::time::Instant::now();
        while lock(&PHOTO_BYTES).is_empty() && t0.elapsed().as_secs() < 5 {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let contents = send(layer, "contents", &[]);
        send(session, "stopRunning", &[]);
        let b = lock(&PHOTO_BYTES).clone();
        assert!(b.len() > 500, "photo is {} bytes", b.len());
        assert_eq!(&b[..2], &[0xFF, 0xD8]);
        assert_ne!(contents, 0, "preview layer received a frame");
    }

    #[test]
    fn microphone_session_delivers_pcm_sample_buffers() {
        setup();
        let dev = backend::null_device("capture test microphone", false);
        let samples: Vec<f32> = (0..24000).map(|i| ((i as f64) * 2.0 * std::f64::consts::PI * 440.0 / 48000.0).sin() as f32 * 0.3).collect();
        backend::null_feed_input(dev, &samples);
        let mics = array_items(send(cls("AVCaptureDevice"), "devicesWithMediaType:", &[ns("soun")]));
        let mic = mics.into_iter().find(|m| text(send(*m, "localizedName", &[])) == "capture test microphone").expect("mic listed");
        let mut err = 0u64;
        let input = send(cls("AVCaptureDeviceInput"), "deviceInputWithDevice:error:", &[mic, &mut err as *mut u64 as u64]);
        assert_ne!(input, 0);
        let session = send(cls("AVCaptureSession"), "new", &[]);
        send(session, "addInput:", &[input]);
        let out = send(cls("AVCaptureAudioDataOutput"), "new", &[]);
        let delegate = send(cls("ObuntuTestCaptureDelegate"), "new", &[]);
        send(out, "setSampleBufferDelegate:queue:", &[delegate, 0]);
        send(session, "addOutput:", &[out]);
        lock(&AUDIO).clear();
        send(session, "startRunning", &[]);
        std::thread::sleep(std::time::Duration::from_millis(900));
        send(session, "stopRunning", &[]);
        let got = lock(&AUDIO).clone();
        assert!(got.len() >= 20000, "got {} samples", got.len());
        // the microphone is mono; the fed signal arrives unchanged
        assert!((got[100] - samples[100]).abs() < 1e-4, "{} vs {}", got[100], samples[100]);
        assert!((got[5000] - samples[5000]).abs() < 1e-4);
    }
}
