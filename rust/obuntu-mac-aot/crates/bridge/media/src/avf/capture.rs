//! `AVCaptureSession`, its connections, the video and audio data outputs and the preview layer.

use super::camera::{self, Event};
use super::devices::{self, Hardware};
use super::display::{gravity, init_layer, set_gravity, show, Picture};
use super::privacy::{self, Kind};
use super::reader::{pcm_from_settings, pcm_sample};
use super::util::*;
use super::photo;
use crate::sample::Timing;
use crate::time::{self, CMTime};
use crate::vt::codec::{flip_horizontal, Frame, Scaler};
use crate::vt::{ff_for_cv, frame_to_pixel_buffer, transfer};
use crate::{clock, cv, format, obj, sample};
use obuntu_bridge_audio::args::swift_entry_addr;
use obuntu_bridge_audio::backend::{self, OpenSpec, StreamIo};
use obuntu_bridge_audio::cf::{self, CFTypeRef};
use obuntu_bridge_audio::converter::Conv;
use obuntu_bridge_audio::hal;
use obuntu_bridge_audio::types::{Asbd, AudioBuffer};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

// --- the session ---

/// Something capturing; dropping it stops the capture.
#[allow(dead_code)]
enum Runner {
    Camera(camera::Running),
    Microphone(backend::Stream),
}

#[derive(Default)]
struct Setup {
    inputs: Vec<Strong>,
    outputs: Vec<Strong>,
    previews: Vec<u64>,
    preset: String,
    running: bool,
    /// Nesting of `beginConfiguration`, and whether something changed inside.
    configuring: u32,
    changed: bool,
}

#[derive(Default)]
struct Session {
    set: Mutex<Setup>,
    runners: Mutex<Vec<(u64, Runner)>>,
    /// Held while the capture is started or stopped.
    switching: Mutex<()>,
    /// Changes with every start and stop: frames of an earlier run are not delivered.
    run: AtomicU64,
}
static SESSIONS: States<Session> = States::new();

const HIGH: &str = "AVCaptureSessionPresetHigh";

/// Whether a running session captures from this device.
pub fn uses(device: u64) -> bool {
    SESSIONS.all().iter().any(|(_, s)| lock(&s.runners).iter().any(|(d, _)| *d == device))
}
pub fn uses_camera(uid: &str) -> bool {
    let is = |d: u64| matches!(devices::hardware(d), Some(Hardware::Camera(c)) if c.uid == uid);
    SESSIONS.all().iter().any(|(_, s)| lock(&s.runners).iter().any(|(d, _)| is(*d)))
}
/// Applies a device's new configuration to the sessions using it.
pub fn device_changed(device: u64) {
    for (session, s) in SESSIONS.all() {
        let used = lock(&s.runners).iter().any(|(d, _)| *d == device);
        if used {
            s.restart(session);
        }
    }
}

impl Session {
    fn inputs(&self) -> Vec<u64> {
        lock(&self.set).inputs.iter().map(|i| devices::input_source(i.id())).filter(|d| *d != 0).collect()
    }

    /// Changes the session's parts, restarting a running capture unless a configuration is open.
    fn change(self: &Arc<Self>, session: u64, f: impl FnOnce(&mut Setup)) {
        let restart = {
            let mut g = lock(&self.set);
            f(&mut g);
            g.changed |= g.configuring > 0;
            g.running && g.configuring == 0
        };
        if restart {
            self.restart(session);
        }
    }

    fn restart(self: &Arc<Self>, session: u64) {
        let result = {
            let _switching = lock(&self.switching);
            if !lock(&self.set).running {
                return;
            }
            self.close();
            self.open(session)
        };
        if let Err((code, why)) = result {
            self.failed(session, code, &why);
        }
    }

    fn failed(&self, session: u64, code: i64, why: &str) {
        trace(|| format!("capture session: {why}"));
        notify("AVCaptureSessionRuntimeErrorNotification", session, dict(&[("AVCaptureSessionErrorKey", error(code, why))]));
    }

    /// Stops the capture threads. After this no more frames are handed out.
    fn close(&self) {
        self.run.fetch_add(1, Ordering::SeqCst);
        let old = std::mem::take(&mut *lock(&self.runners));
        drop(old);
    }

    fn open(self: &Arc<Self>, session: u64) -> Result<(), (i64, String)> {
        let run = self.run.fetch_add(1, Ordering::SeqCst) + 1;
        let mut result = Ok(());
        for device in self.inputs() {
            let Some(kind) = devices::kind(device) else { continue };
            match privacy::status(kind) {
                privacy::AUTHORIZED => match self.start_device(session, run, device) {
                    Ok(r) => lock(&self.runners).push((device, r)),
                    Err(e) => result = Err((ERR_DEVICE_NOT_CONNECTED, e)),
                },
                privacy::DENIED => result = Err((ERR_NOT_AUTHORIZED, "Access to the device was not allowed.".into())),
                _ => self.ask(session, kind),
            }
        }
        result
    }

    /// Asks the user, and starts the input once they agree.
    fn ask(self: &Arc<Self>, session: u64, kind: Kind) {
        let (state, session) = (Arc::downgrade(self), Weak::new(session));
        std::thread::spawn(move || {
            attach_thread();
            let allowed = privacy::request(kind);
            let session = session.load();
            if let (true, Some(s)) = (session.id() != 0, state.upgrade()) {
                if allowed {
                    s.restart(session.id());
                } else {
                    s.failed(session.id(), ERR_NOT_AUTHORIZED, "Access to the device was not allowed.");
                }
            }
        });
    }

    fn start_device(self: &Arc<Self>, session: u64, run: u64, device: u64) -> Result<Runner, String> {
        let state = Arc::downgrade(self);
        match devices::hardware(device).ok_or("the device is gone")? {
            Hardware::Camera(cam) => {
                let format = match devices::chosen_format(device) {
                    Some(f) => f,
                    None => {
                        let (w, h) = devices::preset_size(&lock(&self.set).preset).unwrap_or((1280, 720));
                        devices::closest(&cam.formats, w, h).cloned().ok_or("the camera offers no format")?
                    }
                };
                let fps = devices::frame_rate(device, &format);
                let session = Weak::new(session);
                let each = move |event| {
                    let Some(s) = state.upgrade() else { return };
                    match event {
                        Event::Frame(f) => s.deliver_video(run, f, fps),
                        Event::Lost(why) => {
                            let session = session.load();
                            if session.id() != 0 {
                                s.failed(session.id(), ERR_DEVICE_NOT_CONNECTED, &why);
                            }
                        }
                    }
                };
                camera::start(&cam, &format, fps, Box::new(each)).map(Runner::Camera)
            }
            Hardware::Microphone(id) => {
                let d = backend::device(id).ok_or("the microphone is not connected")?;
                let (rate, channels) = (hal::nominal_rate(&d) as u32, d.in_ch.clamp(1, 2));
                let spec = OpenSpec { device: id, rate, channels, frames: 480, name: backend::app_name(), role: "Communication", echo_cancel: false };
                let started = backend::host_time_ns();
                let mut frames = 0u64;
                let io = StreamIo::In(Box::new(move |pcm: &[f32], n: u32| {
                    attach_thread();
                    let at = started + frames * 1_000_000_000 / rate as u64;
                    frames += n as u64;
                    if let Some(s) = state.upgrade() {
                        s.deliver_audio(run, pcm, n as usize, rate, channels, at);
                    }
                }));
                let stream = backend::open_stream(&spec, io)?;
                stream.start();
                Ok(Runner::Microphone(stream))
            }
        }
    }

    fn current(&self, run: u64) -> bool {
        self.run.load(Ordering::SeqCst) == run
    }

    fn deliver_video(self: &Arc<Self>, run: u64, frame: Frame, fps: u32) {
        let now = CMTime::new(backend::host_time_ns() as i64, 1_000_000_000);
        let (outputs, previews) = {
            let g = lock(&self.set);
            (g.outputs.clone(), g.previews.clone())
        };
        if !self.current(run) {
            return;
        }
        for output in outputs {
            let o = OUTPUTS.of(output.id());
            match o.kind() {
                Role::Video => o.video(self, run, output, &frame, fps, now),
                Role::Photo => photo::frame(output, &frame, now),
                Role::Audio | Role::None => {}
            }
        }
        for layer in previews {
            preview(layer, &frame);
        }
    }

    fn deliver_audio(self: &Arc<Self>, run: u64, pcm: &[f32], frames: usize, rate: u32, channels: u32, at_ns: u64) {
        let outputs = lock(&self.set).outputs.clone();
        for output in outputs.into_iter().filter(|_| self.current(run)) {
            let o = OUTPUTS.of(output.id());
            if o.kind() == Role::Audio {
                o.audio(self, run, output, pcm, frames, Asbd::pcm_f32(rate as f64, channels, true), at_ns);
            }
        }
    }
}

extern "C" fn add_input(this: u64, _s: u64, input: u64) {
    if can_add_input(this, 0, input) != 0 {
        SESSIONS.of(this).change(this, |g| g.inputs.push(Strong::retain(input)));
    }
}
extern "C" fn can_add_input(this: u64, _s: u64, input: u64) -> u64 {
    let device = devices::input_source(input);
    (device != 0 && !SESSIONS.of(this).inputs().contains(&device)) as u64
}
extern "C" fn remove_input(this: u64, _s: u64, input: u64) {
    SESSIONS.of(this).change(this, |g| g.inputs.retain(|i| i.id() != input));
}
extern "C" fn can_add_output(this: u64, _s: u64, output: u64) -> u64 {
    OUTPUTS.get(output).is_some_and(|o| o.kind() != Role::None && lock(&o.session).load().id() == 0 && this != 0) as u64
}
extern "C" fn add_output(this: u64, _s: u64, output: u64) {
    if can_add_output(this, 0, output) != 0 {
        *lock(&OUTPUTS.of(output).session) = Weak::new(this);
        // A running capture picks up new outputs with its next frame.
        lock(&SESSIONS.of(this).set).outputs.push(Strong::retain(output));
    }
}
extern "C" fn remove_output(this: u64, _s: u64, output: u64) {
    let s = SESSIONS.of(this);
    let mut g = lock(&s.set);
    let gone = g.outputs.iter().position(|o| o.id() == output).map(|i| g.outputs.remove(i));
    drop(g);
    if gone.is_some() {
        *lock(&OUTPUTS.of(output).session) = Weak::default();
    }
}
extern "C" fn inputs(this: u64, _s: u64) -> u64 {
    array_of(&lock(&SESSIONS.of(this).set).inputs)
}
extern "C" fn outputs(this: u64, _s: u64) -> u64 {
    array_of(&lock(&SESSIONS.of(this).set).outputs)
}
extern "C" fn session_connections(this: u64, _s: u64) -> u64 {
    let outputs = lock(&SESSIONS.of(this).set).outputs.clone();
    array(&outputs.iter().map(|o| connection_of(o.id())).filter(|c| *c != 0).collect::<Vec<_>>())
}
extern "C" fn preset(this: u64, _s: u64) -> u64 {
    let s = SESSIONS.of(this);
    let p = lock(&s.set).preset.clone();
    ns(if p.is_empty() { HIGH } else { &p })
}
extern "C" fn set_preset(this: u64, s: u64, preset: u64) {
    if can_set_preset(this, s, preset) == 0 {
        return trace(|| format!("capture session: preset {} is not supported", text(preset)));
    }
    let preset = text(preset);
    let s = SESSIONS.of(this);
    if preset != "AVCaptureSessionPresetInputPriority" {
        s.inputs().into_iter().for_each(devices::forget_format);
    }
    s.change(this, |g| g.preset = preset);
}
extern "C" fn can_set_preset(this: u64, _s: u64, preset: u64) -> u64 {
    let preset = text(preset);
    let known = preset == "AVCaptureSessionPresetInputPriority" || devices::preset_size(&preset).is_some();
    let cameras = SESSIONS.of(this).inputs().into_iter().filter(|d| devices::kind(*d) == Some(Kind::Camera));
    (known && cameras.into_iter().all(|d| devices::supports_preset(d, &preset))) as u64
}
extern "C" fn begin_configuration(this: u64, _s: u64) {
    lock(&SESSIONS.of(this).set).configuring += 1;
}
extern "C" fn commit_configuration(this: u64, _s: u64) {
    let s = SESSIONS.of(this);
    let restart = {
        let mut g = lock(&s.set);
        g.configuring = g.configuring.saturating_sub(1);
        g.configuring == 0 && std::mem::take(&mut g.changed) && g.running
    };
    if restart {
        s.restart(this);
    }
}
extern "C" fn start_running(this: u64, _s: u64) {
    let s = SESSIONS.of(this);
    let result = {
        let _switching = lock(&s.switching);
        if std::mem::replace(&mut lock(&s.set).running, true) {
            return;
        }
        let result = s.open(this);
        if result.is_err() {
            // Other inputs may have started.
            let any = !lock(&s.runners).is_empty();
            lock(&s.set).running = any;
        }
        result
    };
    // Told without the lock: observers may start or stop the session.
    match result {
        Ok(()) => notify("AVCaptureSessionDidStartRunningNotification", this, 0),
        Err((code, why)) => s.failed(this, code, &why),
    }
}
extern "C" fn stop_running(this: u64, _s: u64) {
    let s = SESSIONS.of(this);
    let stopped = {
        let _switching = lock(&s.switching);
        let was = std::mem::take(&mut lock(&s.set).running);
        if was {
            s.close();
        }
        was
    };
    if stopped {
        notify("AVCaptureSessionDidStopRunningNotification", this, 0);
    }
}
extern "C" fn is_running(this: u64, _s: u64) -> u64 {
    lock(&SESSIONS.of(this).set).running as u64
}
/// Nothing on Linux takes a camera or microphone away from an app and gives it back.
extern "C" fn is_interrupted(_this: u64, _s: u64) -> u64 {
    0
}
extern "C" fn host_clock(_this: u64, _s: u64) -> u64 {
    unsafe { clock::CMClockGetHostTimeClock() as u64 }
}

// --- outputs ---

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Role {
    #[default]
    None,
    Video,
    Audio,
    Photo,
}

/// A PCM converter to the layout an audio output asked for.
struct Pcm {
    conv: Conv,
    desc: usize,
}
impl Drop for Pcm {
    fn drop(&mut self) {
        cf::release(self.desc as CFTypeRef);
    }
}

#[derive(Default)]
pub struct Output {
    role: Mutex<Role>,
    pub session: Mutex<Weak>,
    delegate: Mutex<Weak>,
    queue: Mutex<Strong>,
    settings: Mutex<Strong>,
    keep_late: AtomicBool,
    connection: Mutex<Strong>,
    scaler: Mutex<Option<Scaler>>,
    pcm: Mutex<Option<Pcm>>,
    /// Sample buffers on their way to the delegate.
    in_flight: Arc<AtomicUsize>,
    last: Mutex<Option<f64>>,
}
pub static OUTPUTS: States<Output> = States::new();

/// Buffers waiting for a slow delegate that keeps late frames; more are dropped.
const MAX_WAITING: usize = 8;

/// Picture formats a video output can produce, best first.
fn picture_formats() -> Vec<u32> {
    let all = [cv::PF_NV12_VIDEO, cv::PF_NV12_FULL, cv::PF_I420, cv::PF_2VUY, cv::PF_YUY2, cv::PF_BGRA, cv::PF_32RGBA];
    all.into_iter().filter(|f| cv::supports(*f)).collect()
}

/// `frame` as a pixel buffer in `format`, `size` or its own size, or null.
pub fn picture(frame: &Frame, mirrored: bool, format: u32, size: Option<(usize, usize)>, mode: &str, scaler: &mut Scaler) -> CFTypeRef {
    let flipped = mirrored.then(|| {
        let mut f = frame.clone();
        flip_horizontal(&mut f);
        f
    });
    let own = frame_to_pixel_buffer(flipped.as_ref().unwrap_or(frame), format, scaler);
    let Some((w, h)) = size.filter(|s| *s != (frame.w, frame.h) && !own.is_null()) else { return own };
    let scaled = cv::create(w, h, format);
    let ok = !scaled.is_null() && transfer::transfer(scaler, own, scaled, mode) == 0;
    cv::release(own);
    if ok {
        return scaled;
    }
    cv::release(scaled);
    std::ptr::null()
}

impl Output {
    fn kind(&self) -> Role {
        *lock(&self.role)
    }
    pub fn mirrored(&self) -> bool {
        CONNECTIONS.get(lock(&self.connection).id()).is_some_and(|c| lock(&c).mirrored)
    }
    fn enabled(&self) -> bool {
        CONNECTIONS.get(lock(&self.connection).id()).is_none_or(|c| !lock(&c).disabled)
    }

    /// Skips frames that come faster than the connection's minimum frame duration.
    fn too_soon(&self, now: f64) -> bool {
        let min = CONNECTIONS.get(lock(&self.connection).id()).and_then(|c| lock(&c).min_duration).map_or(0.0, |d| d.seconds());
        let mut last = lock(&self.last);
        // Allow for the camera's own jitter.
        if last.is_some_and(|t| now - t < min * 0.9) {
            return true;
        }
        *last = Some(now);
        false
    }

    fn video(&self, session: &Arc<Session>, run: u64, output: Strong, frame: &Frame, fps: u32, pts: CMTime) {
        let delegate = lock(&self.delegate).load();
        if delegate.id() == 0 || !self.enabled() || self.too_soon(pts.seconds()) {
            return;
        }
        let settings = lock(&self.settings).clone();
        let wanted = setting_i64(settings.id(), &["PixelFormatType", "kCVPixelBufferPixelFormatTypeKey"]).map(|f| f as u32);
        let size = |k: &str| setting_i64(settings.id(), &[k, &format!("kCVPixelBuffer{k}Key")]).filter(|v| *v > 0).map(|v| v as usize);
        let size = size("Width").zip(size("Height"));
        let Some(format) = wanted.or_else(|| picture_formats().first().copied()) else { return };
        let timing = Timing { duration: CMTime::new(1, fps as i32), pts, dts: time::INVALID };
        let limit = if self.keep_late.load(Ordering::SeqCst) { MAX_WAITING } else { 1 };
        if self.in_flight.load(Ordering::SeqCst) >= limit {
            let (w, h) = size.unwrap_or((frame.w, frame.h));
            let desc = format::new_video(format, w as i32, h as i32, std::ptr::null());
            let s = sample::create(std::ptr::null(), std::ptr::null(), desc, 1, vec![timing], vec![], true, (0, 0));
            cf::release(desc);
            let reason = cf::str_new(if limit == 1 { "FrameWasLate" } else { "OutOfBuffers" });
            obj::set_attachment(s, "DroppedFrameReason", reason, 1);
            cf::release(reason);
            return self.send(session, run, output, delegate, "captureOutput:didDropSampleBuffer:fromConnection:", s);
        }
        let mode = match text(setting(settings.id(), &["AVVideoScalingModeKey"])).as_str() {
            "AVVideoScalingModeResizeAspect" => "Letterbox",
            "AVVideoScalingModeResizeAspectFill" => "Trim",
            _ => "Normal",
        };
        let image = picture(frame, self.mirrored(), format, size, mode, lock(&self.scaler).get_or_insert_with(Scaler::new));
        if image.is_null() {
            return trace(|| format!("video output: no {} picture could be made", format::fcc_str(format)));
        }
        let (mut desc, mut s): (CFTypeRef, CFTypeRef) = (std::ptr::null(), std::ptr::null());
        unsafe {
            format::CMVideoFormatDescriptionCreateForImageBuffer(std::ptr::null(), image, &mut desc);
            sample::CMSampleBufferCreateReadyWithImageBuffer(std::ptr::null(), image, desc, &timing, &mut s);
        }
        cf::release(desc);
        cv::release(image);
        self.send(session, run, output, delegate, "captureOutput:didOutputSampleBuffer:fromConnection:", s);
    }

    fn audio(&self, session: &Arc<Session>, run: u64, output: Strong, samples: &[f32], frames: usize, native: Asbd, at_ns: u64) {
        let delegate = lock(&self.delegate).load();
        if delegate.id() == 0 || !self.enabled() {
            return;
        }
        let mut pcm = lock(&self.pcm);
        if pcm.as_ref().is_none_or(|p| p.conv.src != native) {
            let settings = lock(&self.settings).clone();
            let wanted = pcm_from_settings(settings.id(), native).and_then(|dst| Conv::new(native, dst).ok());
            let Some(conv) = wanted else {
                return trace(|| "audio output: only linear PCM can be delivered".into());
            };
            let desc = format::new_audio(conv.dst, &[], &[], std::ptr::null()) as usize;
            *pcm = Some(Pcm { conv, desc });
        }
        let Some(p) = pcm.as_mut() else { return };
        let buf = AudioBuffer { channels: native.channels, size: std::mem::size_of_val(samples) as u32, data: samples.as_ptr() as *mut u8 };
        p.conv.feed(&[buf], frames, &[]);
        let made = pcm_sample(&mut p.conv, p.desc as CFTypeRef, CMTime::new(at_ns as i64, 1_000_000_000));
        drop(pcm);
        if let Some((s, _)) = made {
            self.send(session, run, output, delegate, "captureOutput:didOutputSampleBuffer:fromConnection:", s);
        }
    }

    /// Hands a sample buffer (taking over the reference) to the delegate on its queue.
    fn send(&self, session: &Arc<Session>, run: u64, output: Strong, delegate: Strong, selector: &'static str, s: CFTypeRef) {
        let (connection, queue) = (Strong::retain(connection_of(output.id())), lock(&self.queue).id());
        let (session, in_flight, s) = (session.clone(), self.in_flight.clone(), s as usize);
        in_flight.fetch_add(1, Ordering::SeqCst);
        run_on(queue, move || {
            if session.current(run) && responds(delegate.id(), selector) {
                super::util::send(delegate.id(), selector, &[output.id(), s as u64, connection.id()]);
            }
            cf::release(s as CFTypeRef);
            in_flight.fetch_sub(1, Ordering::SeqCst);
        });
    }
}

fn init_output(this: u64, role: Role) -> u64 {
    *lock(&OUTPUTS.of(this).role) = role;
    this
}
extern "C" fn init_video(this: u64, _s: u64) -> u64 {
    init_output(this, Role::Video)
}
extern "C" fn init_audio(this: u64, _s: u64) -> u64 {
    init_output(this, Role::Audio)
}
pub extern "C" fn init_photo(this: u64, _s: u64) -> u64 {
    init_output(this, Role::Photo)
}
extern "C" fn set_delegate(this: u64, _s: u64, delegate: u64, queue: u64) {
    let o = OUTPUTS.of(this);
    *lock(&o.delegate) = Weak::new(delegate);
    *lock(&o.queue) = Strong::retain(queue);
}
extern "C" fn delegate(this: u64, _s: u64) -> u64 {
    autorelease(lock(&OUTPUTS.of(this).delegate).load().into_owned())
}
extern "C" fn callback_queue(this: u64, _s: u64) -> u64 {
    lock(&OUTPUTS.of(this).queue).id()
}
extern "C" fn settings(this: u64, _s: u64) -> u64 {
    lock(&OUTPUTS.of(this).settings).id()
}
extern "C" fn set_video_settings(this: u64, _s: u64, d: u64) {
    let wanted = setting_i64(d, &["PixelFormatType", "kCVPixelBufferPixelFormatTypeKey"]);
    if wanted.is_some_and(|f| ff_for_cv(f as u32).is_none() || !cv::supports(f as u32)) {
        return trace(|| format!("video output: pixel format {} is not available", format::fcc_str(wanted.unwrap_or(0) as u32)));
    }
    *lock(&OUTPUTS.of(this).settings) = Strong::retain(d);
}
extern "C" fn set_audio_settings(this: u64, _s: u64, d: u64) {
    let o = OUTPUTS.of(this);
    *lock(&o.settings) = Strong::retain(d);
    *lock(&o.pcm) = None;
}
extern "C" fn available_formats(_this: u64, _s: u64) -> u64 {
    array(&picture_formats().into_iter().map(|f| number(f as i64)).collect::<Vec<_>>())
}
extern "C" fn discards_late(this: u64, _s: u64) -> u64 {
    !OUTPUTS.of(this).keep_late.load(Ordering::SeqCst) as u64
}
extern "C" fn set_discards_late(this: u64, _s: u64, v: u64) {
    OUTPUTS.of(this).keep_late.store(v & 0xff == 0, Ordering::SeqCst);
}

// --- connections ---

#[derive(Default)]
struct Connection {
    output: Weak,
    layer: Weak,
    media: &'static str,
    disabled: bool,
    mirrored: bool,
    manual_mirroring: bool,
    min_duration: Option<CMTime>,
}
static CONNECTIONS: States<Mutex<Connection>> = States::new();

/// An output's connection once it belongs to a session, or nil.
fn connection_of(output: u64) -> u64 {
    let Some(o) = OUTPUTS.get(output) else { return 0 };
    if lock(&o.session).load().id() == 0 {
        return 0;
    }
    let mut c = lock(&o.connection);
    if c.id() == 0 {
        *c = new_object("AVCaptureConnection");
        let state = CONNECTIONS.of(c.id());
        let mut state = lock(&state);
        state.output = Weak::new(output);
        state.media = if o.kind() == Role::Audio { devices::AUDIO } else { devices::VIDEO };
    }
    c.id()
}
extern "C" fn connection_with_media(this: u64, _s: u64, media: u64) -> u64 {
    let c = connection_of(this);
    let fits = CONNECTIONS.get(c).is_some_and(|c| lock(&c).media == text(media));
    if fits { c } else { 0 }
}
extern "C" fn connections(this: u64, _s: u64) -> u64 {
    let c = connection_of(this);
    if c == 0 { array(&[]) } else { array(&[c]) }
}
extern "C" fn is_enabled(this: u64, _s: u64) -> u64 {
    !lock(&CONNECTIONS.of(this)).disabled as u64
}
extern "C" fn set_enabled(this: u64, _s: u64, v: u64) {
    lock(&CONNECTIONS.of(this)).disabled = v & 0xff == 0;
}
/// Active while it is enabled and its session has an input of its media type.
extern "C" fn is_active(this: u64, _s: u64) -> u64 {
    let c = CONNECTIONS.of(this);
    let (output, layer, media, enabled) = {
        let g = lock(&c);
        (g.output.load(), g.layer.load(), g.media, !g.disabled)
    };
    let session = match OUTPUTS.get(output.id()) {
        Some(o) => lock(&o.session).load(),
        None => PREVIEWS.get(layer.id()).map(|p| lock(&p.session).clone()).unwrap_or_default(),
    };
    let kind = if media == devices::AUDIO { Kind::Microphone } else { Kind::Camera };
    let fed = SESSIONS.get(session.id()).is_some_and(|s| s.inputs().into_iter().any(|d| devices::kind(d) == Some(kind)));
    (enabled && fed) as u64
}
extern "C" fn is_video(this: u64, _s: u64) -> u64 {
    (lock(&CONNECTIONS.of(this)).media == devices::VIDEO) as u64
}
extern "C" fn is_mirrored(this: u64, _s: u64) -> u64 {
    lock(&CONNECTIONS.of(this)).mirrored as u64
}
extern "C" fn set_mirrored(this: u64, _s: u64, v: u64) {
    lock(&CONNECTIONS.of(this)).mirrored = v & 0xff != 0;
}
/// Automatic mirroring applies to cameras facing the user of a phone, so it never mirrors here.
extern "C" fn mirrors_automatically(this: u64, _s: u64) -> u64 {
    !lock(&CONNECTIONS.of(this)).manual_mirroring as u64
}
extern "C" fn set_mirrors_automatically(this: u64, _s: u64, v: u64) {
    let c = CONNECTIONS.of(this);
    let mut c = lock(&c);
    c.manual_mirroring = v & 0xff == 0;
    if !c.manual_mirroring {
        c.mirrored = false;
    }
}
extern "C" fn not_supported(_this: u64, _s: u64) -> u64 {
    0
}
extern "C" fn connection_output(this: u64, _s: u64) -> u64 {
    autorelease(lock(&CONNECTIONS.of(this)).output.load().into_owned())
}
extern "C" fn connection_layer(this: u64, _s: u64) -> u64 {
    autorelease(lock(&CONNECTIONS.of(this)).layer.load().into_owned())
}
obuntu_bridge_audio::by_value! { @method
    obuntu_av_connection_min_duration: big |a, this| {
        a.ret_val(lock(&CONNECTIONS.of(this)).min_duration.unwrap_or(NO_LIMIT));
    }
    obuntu_av_connection_set_min_duration: |a, this| {
        let t = a.val::<CMTime>();
        lock(&CONNECTIONS.of(this)).min_duration = (t.is_numeric() && t.value > 0).then_some(t);
    }
}
const NO_LIMIT: CMTime = time::INVALID;

// --- the preview layer ---

#[derive(Default)]
struct Preview {
    session: Mutex<Strong>,
    layer: Mutex<Weak>,
    shown: Mutex<Option<Picture>>,
    scaler: Mutex<Option<Scaler>>,
    connection: Mutex<Strong>,
}
static PREVIEWS: States<Preview> = States::new();

fn preview(layer: u64, frame: &Frame) {
    let Some(p) = PREVIEWS.get(layer) else { return };
    // Keeps the layer alive while it is drawn into.
    let layer = lock(&p.layer).load();
    let (mirrored, enabled) = CONNECTIONS.get(lock(&p.connection).id()).map_or((false, true), |c| {
        let c = lock(&c);
        (c.mirrored, !c.disabled)
    });
    if layer.id() == 0 || !enabled {
        return;
    }
    let image = picture(frame, mirrored, cv::PF_BGRA, None, "Normal", lock(&p.scaler).get_or_insert_with(Scaler::new));
    if let Some(image) = Picture::owned(image) {
        show(layer.id(), Some(&image));
        let old = lock(&p.shown).replace(image);
        drop(old);
    }
}
extern "C" fn preview_make(cls: u64, _s: u64, session: u64) -> u64 {
    let layer = send(alloc(cls), "init", &[]);
    set_preview_session(layer, 0, session);
    autorelease(layer)
}
extern "C" fn preview_init(this: u64, _s: u64, session: u64) -> u64 {
    let this = send(this, "init", &[]);
    set_preview_session(this, 0, session);
    this
}
extern "C" fn set_preview_session(this: u64, _s: u64, session: u64) {
    let p = PREVIEWS.of(this);
    *lock(&p.layer) = Weak::new(this);
    let old = std::mem::replace(&mut *lock(&p.session), Strong::retain(session));
    detach(this, old.id());
    if session != 0 {
        lock(&SESSIONS.of(session).set).previews.push(this);
    }
}
fn detach(layer: u64, session: u64) {
    if let Some(s) = SESSIONS.get(session) {
        lock(&s.set).previews.retain(|l| *l != layer);
    }
}
extern "C" fn preview_session(this: u64, _s: u64) -> u64 {
    lock(&PREVIEWS.of(this).session).id()
}
extern "C" fn preview_connection(this: u64, _s: u64) -> u64 {
    let p = PREVIEWS.of(this);
    if lock(&p.session).id() == 0 {
        return 0;
    }
    let mut c = lock(&p.connection);
    if c.id() == 0 {
        *c = new_object("AVCaptureConnection");
        let state = CONNECTIONS.of(c.id());
        let mut state = lock(&state);
        state.layer = Weak::new(this);
        state.media = devices::VIDEO;
    }
    c.id()
}

pub fn register() {
    on_dealloc(|this| {
        if let Some(s) = SESSIONS.get(this) {
            // Outputs may outlive the session; its threads must not.
            s.close();
        }
        if let Some(p) = PREVIEWS.get(this) {
            let session = lock(&p.session).id();
            detach(this, session);
        }
    });
    crate::forget_on_dealloc!(SESSIONS, OUTPUTS, CONNECTIONS, PREVIEWS);
    let entry = |addr: usize| addr as Imp;
    define(
        "AVCaptureSession",
        "NSObject",
        &[],
        &[
            ("addInput:", add_input as Imp),
            ("canAddInput:", can_add_input as Imp),
            ("removeInput:", remove_input as Imp),
            ("addOutput:", add_output as Imp),
            ("canAddOutput:", can_add_output as Imp),
            ("removeOutput:", remove_output as Imp),
            ("inputs", inputs as Imp),
            ("outputs", outputs as Imp),
            ("connections", session_connections as Imp),
            ("sessionPreset", preset as Imp),
            ("setSessionPreset:", set_preset as Imp),
            ("canSetSessionPreset:", can_set_preset as Imp),
            ("beginConfiguration", begin_configuration as Imp),
            ("commitConfiguration", commit_configuration as Imp),
            ("startRunning", start_running as Imp),
            ("stopRunning", stop_running as Imp),
            ("isRunning", is_running as Imp),
            ("isInterrupted", is_interrupted as Imp),
            ("masterClock", host_clock as Imp),
            ("synchronizationClock", host_clock as Imp),
        ],
    );
    define(
        "AVCaptureOutput",
        "NSObject",
        &[],
        &[("connectionWithMediaType:", connection_with_media as Imp), ("connections", connections as Imp)],
    );
    let data: &[(&str, Imp)] = &[
        ("setSampleBufferDelegate:queue:", set_delegate as Imp),
        ("sampleBufferDelegate", delegate as Imp),
        ("sampleBufferCallbackQueue", callback_queue as Imp),
    ];
    let mut video = data.to_vec();
    video.extend([
        ("init", init_video as Imp),
        ("videoSettings", settings as Imp),
        ("setVideoSettings:", set_video_settings as Imp),
        ("availableVideoCVPixelFormatTypes", available_formats as Imp),
        ("alwaysDiscardsLateVideoFrames", discards_late as Imp),
        ("setAlwaysDiscardsLateVideoFrames:", set_discards_late as Imp),
    ]);
    define("AVCaptureVideoDataOutput", "AVCaptureOutput", &[], &video);
    let mut audio = data.to_vec();
    audio.extend([("init", init_audio as Imp), ("audioSettings", settings as Imp), ("setAudioSettings:", set_audio_settings as Imp)]);
    define("AVCaptureAudioDataOutput", "AVCaptureOutput", &[], &audio);
    define(
        "AVCaptureConnection",
        "NSObject",
        &[],
        &[
            ("isEnabled", is_enabled as Imp),
            ("setEnabled:", set_enabled as Imp),
            ("isActive", is_active as Imp),
            ("isVideoMirroringSupported", is_video as Imp),
            ("isVideoMirrored", is_mirrored as Imp),
            ("setVideoMirrored:", set_mirrored as Imp),
            ("automaticallyAdjustsVideoMirroring", mirrors_automatically as Imp),
            ("setAutomaticallyAdjustsVideoMirroring:", set_mirrors_automatically as Imp),
            ("isVideoMinFrameDurationSupported", is_video as Imp),
            ("videoMinFrameDuration", entry(swift_entry_addr!(obuntu_av_connection_min_duration))),
            ("setVideoMinFrameDuration:", entry(swift_entry_addr!(obuntu_av_connection_set_min_duration))),
            // A camera cannot be made to deliver frames faster, and pictures are not rotated.
            ("isVideoMaxFrameDurationSupported", not_supported as Imp),
            ("isVideoOrientationSupported", not_supported as Imp),
            ("output", connection_output as Imp),
            ("videoPreviewLayer", connection_layer as Imp),
        ],
    );
    define(
        "AVCaptureVideoPreviewLayer",
        "CALayer",
        &[("layerWithSession:", preview_make as Imp)],
        &[
            ("init", init_layer as Imp),
            ("initWithSession:", preview_init as Imp),
            ("session", preview_session as Imp),
            ("setSession:", set_preview_session as Imp),
            ("connection", preview_connection as Imp),
            ("videoGravity", gravity as Imp),
            ("setVideoGravity:", set_gravity as Imp),
        ],
    );
}
