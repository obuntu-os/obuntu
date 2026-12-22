//! `AVSampleBufferDisplayLayer` and `AVSampleBufferVideoRenderer`: decodes queued video and
//! shows each picture as the layer's contents when its time comes.

use super::renderers::{follow, timebase_of, MediaRequest, Timebase, STATUS_FAILED, STATUS_RENDERING};
use super::util::*;
use crate::time::CMTime;
use crate::vt::codec::Scaler;
use crate::vt::{decompress as vt, transfer};
use crate::{cv, format, obj, sample};
use obuntu_bridge_audio::cf::{self, CFTypeRef};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// A retained pixel buffer the compositor can show.
pub struct Picture(usize);
impl Picture {
    /// Takes over a reference.
    pub fn owned(b: CFTypeRef) -> Option<Picture> {
        (!b.is_null()).then_some(Picture(b as usize))
    }
    /// `image` itself when layers can draw its format, otherwise a BGRA copy.
    pub fn showing(image: CFTypeRef, scaler: &mut Scaler) -> Option<Picture> {
        if matches!(cv::pixel_format(image), cv::PF_BGRA | cv::PF_32RGBA) && !cv::iosurface(image).is_null() {
            return Picture::owned(cv::retain(image));
        }
        let p = Picture::owned(cv::create(cv::width(image), cv::height(image), cv::PF_BGRA))?;
        (transfer::transfer(scaler, image, p.buffer(), "") == 0).then_some(p)
    }
    pub fn buffer(&self) -> CFTypeRef {
        self.0 as CFTypeRef
    }
}
impl Drop for Picture {
    fn drop(&mut self) {
        cv::release(self.buffer());
    }
}

/// Makes `picture` a layer's contents. The layer does not own it, so the caller keeps the
/// picture until the next one is shown or the contents are cleared.
pub fn show(layer: u64, picture: Option<&Picture>) {
    let surface = picture.map_or(0, |p| cv::iosurface(p.buffer()) as u64);
    send(layer, "setContents:", &[surface]);
    if surface != 0 {
        send(layer, "setNeedsDisplay", &[]);
    }
    send(class("CATransaction"), "flush", &[]);
}

struct Queued {
    pts: f64,
    picture: Picture,
}

#[derive(Default)]
struct Session {
    session: usize,
    desc: usize,
}
impl Session {
    fn close(&mut self) {
        if self.session != 0 {
            unsafe { vt::VTDecompressionSessionInvalidate(self.session as CFTypeRef) };
            cf::release(self.session as CFTypeRef);
            cf::release(self.desc as CFTypeRef);
        }
        (self.session, self.desc) = (0, 0);
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.close();
    }
}

#[derive(Default)]
struct Display {
    layer: Mutex<Weak>,
    queue: Mutex<VecDeque<Queued>>,
    shown: Mutex<Option<Picture>>,
    session: Mutex<Session>,
    scaler: Mutex<Option<Scaler>>,
    status: Mutex<(i64, Strong)>,
    needs_flush: AtomicBool,
    presenting: AtomicBool,
    request: MediaRequest,
    renderer: Mutex<Strong>,
    flags: Mutex<[bool; 3]>,
}
static DISPLAYS: States<Display> = States::new();
/// The layer behind each `AVSampleBufferVideoRenderer`.
static RENDERS_FOR: States<Mutex<Weak>> = States::new();

/// Pictures held before the app is asked to wait (they are uncompressed).
const ENOUGH_PICTURES: usize = 12;

/// The display behind a layer or a layer's renderer, and the layer.
fn display(this: u64) -> (Arc<Display>, u64) {
    let layer = RENDERS_FOR.get(this).map_or(this, |l| lock(&l).load().id());
    let d = DISPLAYS.of(layer);
    let mut known = lock(&d.layer);
    if known.load().id() == 0 {
        *known = Weak::new(layer);
    }
    drop(known);
    (d, layer)
}

impl Display {
    fn fail(&self, layer: u64, code: i64, why: &str) {
        let err = error(code, why);
        *lock(&self.status) = (STATUS_FAILED, Strong::retain(err));
        if !self.needs_flush.swap(true, Ordering::SeqCst) {
            notify("AVSampleBufferDisplayLayerRequiresFlushToResumeDecodingDidChangeNotification", layer, 0);
        }
        notify("AVSampleBufferDisplayLayerFailedToDecodeNotification", layer, dict(&[("AVSampleBufferDisplayLayerFailedToDecodeNotificationErrorKey", err)]));
    }

    fn show(&self, layer: u64, picture: Picture) {
        show(layer, Some(&picture));
        let old = lock(&self.shown).replace(picture);
        drop(old);
    }

    fn picture(&self, image: CFTypeRef) -> Option<Picture> {
        Picture::showing(image, lock(&self.scaler).get_or_insert_with(Scaler::new))
    }

    fn push(&self, pts: f64, picture: Picture) {
        let mut q = lock(&self.queue);
        let at = q.iter().position(|x| x.pts > pts).unwrap_or(q.len());
        q.insert(at, Queued { pts, picture });
    }

    /// Shows queued pictures as they fall due, until none are left.
    fn present(self: &Arc<Self>) {
        if self.presenting.swap(true, Ordering::SeqCst) {
            return;
        }
        let state = Arc::downgrade(self);
        std::thread::Builder::new()
            .name("av-display".into())
            .spawn(move || {
                attach_thread();
                while let Some(d) = state.upgrade() {
                    let layer = lock(&d.layer).load();
                    if layer.id() == 0 {
                        return;
                    }
                    if let Some(p) = d.next_due(timebase_of(layer.id())) {
                        d.show(layer.id(), p);
                    }
                    let idle = {
                        let q = lock(&d.queue);
                        // Decided under the queue lock, so a new picture restarts the thread.
                        q.is_empty() && {
                            d.presenting.store(false, Ordering::SeqCst);
                            true
                        }
                    };
                    if idle {
                        return;
                    }
                    drop((layer, d));
                    std::thread::sleep(Duration::from_millis(3));
                }
            })
            .ok();
    }

    /// The newest picture whose time has come; older ones are dropped.
    fn next_due(&self, tb: Option<Timebase>) -> Option<Picture> {
        let now = match tb {
            Some(t) if t.rate() == 0.0 => return None,
            Some(t) => t.now().seconds(),
            None => f64::INFINITY,
        };
        let mut q = lock(&self.queue);
        let due = q.iter().take_while(|x| x.pts <= now || x.pts.is_nan()).count();
        // Without a timebase pictures are shown in turn, not all at once.
        let take = if now.is_infinite() { due.min(1) } else { due };
        let newest = q.drain(..take).next_back();
        newest.map(|x| x.picture)
    }

    fn decode(&self, layer: u64, s: CFTypeRef) -> Result<(), (i64, &'static str)> {
        let desc = unsafe { sample::CMSampleBufferGetFormatDescription(s) };
        let session = {
            let mut g = lock(&self.session);
            if g.session == 0 || (desc as usize != g.desc && !format::equal_fmt(desc, g.desc as CFTypeRef)) {
                g.close();
                let attrs = cf::dict_owned(vec![("PixelFormatType", cf::num_i64(cv::PF_BGRA as i64))]);
                let record = vt::CallbackRecord { func: decoded as *const () as u64, refcon: layer };
                let mut session: CFTypeRef = std::ptr::null();
                let r = unsafe { vt::VTDecompressionSessionCreate(std::ptr::null(), desc, std::ptr::null(), attrs, &record, &mut session) };
                cf::release(attrs);
                if r != 0 {
                    return Err((ERR_DECODER_NOT_FOUND, "There is no decoder for this video format."));
                }
                *g = Session { session: session as usize, desc: cf::retain(desc) as usize };
            }
            cf::retain(g.session as CFTypeRef)
        };
        let r = unsafe { vt::VTDecompressionSessionDecodeFrame(session, s, 0, 0, std::ptr::null_mut()) };
        cf::release(session);
        if r == 0 { Ok(()) } else { Err((ERR_DECODE_FAILED, "The video could not be decoded.")) }
    }
}

extern "C" fn decoded(layer: u64, _frame: u64, status: i32, _flags: u32, image: CFTypeRef, pts: CMTime, _dur: CMTime) {
    let Some(d) = DISPLAYS.get(layer).filter(|_| status == 0) else { return };
    if let Some(p) = Picture::owned(cv::retain(image)) {
        d.push(pts.seconds(), p);
        d.present();
    }
}

fn wants_immediate_display(s: CFTypeRef) -> bool {
    let list = unsafe { sample::CMSampleBufferGetSampleAttachmentsArray(s, 0) };
    cf::bool_of(cf::dict_get_text(cf::arr_get(list, 0), "DisplayImmediately"))
}

pub extern "C" fn enqueue(this: u64, _s: u64, s: u64) {
    let (d, layer) = display(this);
    let s = s as CFTypeRef;
    if layer == 0 || d.needs_flush.load(Ordering::SeqCst) {
        return;
    }
    if obj::get_attachment(s, "ResetDecoderBeforeDecoding").is_some_and(|(v, _)| cf::bool_of(v)) {
        lock(&d.session).close();
    }
    let image = unsafe { sample::CMSampleBufferGetImageBuffer(s) };
    if image.is_null() {
        if let Err((code, why)) = d.decode(layer, s) {
            return d.fail(layer, code, why);
        }
    } else {
        let Some(p) = d.picture(image) else {
            return d.fail(layer, ERR_DECODE_FAILED, "The picture's pixel format cannot be shown.");
        };
        if wants_immediate_display(s) {
            lock(&d.queue).clear();
            d.show(layer, p);
        } else {
            d.push(sample::pts(s).seconds(), p);
            d.present();
        }
    }
    let mut g = lock(&d.status);
    if g.0 != STATUS_FAILED {
        g.0 = STATUS_RENDERING;
    }
}

pub extern "C" fn flush(this: u64, _s: u64) {
    let (d, layer) = display(this);
    lock(&d.queue).clear();
    lock(&d.session).close();
    *lock(&d.status) = (0, Strong::default());
    if d.needs_flush.swap(false, Ordering::SeqCst) {
        notify("AVSampleBufferDisplayLayerRequiresFlushToResumeDecodingDidChangeNotification", layer, 0);
    }
}
extern "C" fn flush_and_remove(this: u64, s: u64) {
    flush(this, s);
    let (d, layer) = display(this);
    show(layer, None);
    let old = lock(&d.shown).take();
    drop(old);
}
extern "C" fn flush_removing(this: u64, s: u64, remove: u64, handler: u64) {
    if remove & 0xff != 0 {
        flush_and_remove(this, s);
    } else {
        flush(this, s);
    }
    call_block(handler, &[]);
}
extern "C" fn status(this: u64, _s: u64) -> i64 {
    lock(&display(this).0.status).0
}
extern "C" fn last_error(this: u64, _s: u64) -> u64 {
    lock(&display(this).0.status).1.id()
}
extern "C" fn ready(this: u64, _s: u64) -> u64 {
    (lock(&display(this).0.queue).len() < ENOUGH_PICTURES) as u64
}
extern "C" fn sufficient(this: u64, _s: u64) -> u64 {
    !lock(&display(this).0.queue).is_empty() as u64
}
extern "C" fn requires_flush(this: u64, _s: u64) -> u64 {
    display(this).0.needs_flush.load(Ordering::SeqCst) as u64
}
extern "C" fn timebase(this: u64, _s: u64) -> u64 {
    timebase_of(display(this).1).map_or(0, |t| t.raw() as u64)
}
extern "C" fn set_timebase(this: u64, _s: u64, tb: u64) {
    follow(display(this).1, Timebase::retained(tb as CFTypeRef));
}
extern "C" fn renderer(this: u64, _s: u64) -> u64 {
    let (d, layer) = display(this);
    let mut g = lock(&d.renderer);
    if g.id() == 0 {
        *g = new_object("AVSampleBufferVideoRenderer");
        *lock(&RENDERS_FOR.of(g.id())) = Weak::new(layer);
    }
    g.id()
}
extern "C" fn displayed(this: u64, _s: u64) -> u64 {
    lock(&display(this).0.shown).as_ref().map_or(0, |p| cv::retain(p.buffer()) as u64)
}
extern "C" fn request(this: u64, _s: u64, queue: u64, block: u64) {
    let (d, _) = display(this);
    let state = Arc::downgrade(&d);
    d.request.start(queue, block, move || state.upgrade().map(|d| lock(&d.queue).len() < ENOUGH_PICTURES));
}
extern "C" fn stop_request(this: u64, _s: u64) {
    display(this).0.request.stop();
}

/// `AVLayerVideoGravity*` and the `CALayer` contents gravity that draws the same way.
const GRAVITIES: [(&str, &str); 3] = [
    ("AVLayerVideoGravityResizeAspect", "resizeAspect"),
    ("AVLayerVideoGravityResizeAspectFill", "resizeAspectFill"),
    ("AVLayerVideoGravityResize", "resize"),
];
pub extern "C" fn gravity(this: u64, _s: u64) -> u64 {
    let g = text(send(this, "contentsGravity", &[]));
    ns(GRAVITIES.iter().find(|(_, ca)| *ca == g).map_or(GRAVITIES[0].0, |(av, _)| av))
}
pub extern "C" fn set_gravity(this: u64, _s: u64, g: u64) {
    let g = text(g);
    if let Some((_, ca)) = GRAVITIES.iter().find(|(av, _)| *av == g) {
        send(this, "setContentsGravity:", &[ns(ca)]);
    }
}
/// Video layers keep the picture's shape until told otherwise.
pub extern "C" fn init_layer(this: u64, _s: u64) -> u64 {
    let sup = class("CALayer") as *const obuntu_abi_objc::runtime::ObjcClass;
    let init = obuntu_abi_objc::selector::intern_sel("init");
    let imp = obuntu_abi_objc::runtime::class_getMethodImplementation(sup, init);
    let f: extern "C" fn(u64, *const std::ffi::c_char) -> u64 = unsafe { std::mem::transmute(imp) };
    let this = f(this, init);
    send(this, "setContentsGravity:", &[ns(GRAVITIES[0].1)]);
    this
}

/// Settings of the layer that other parts of the system act on; the values are kept for the
/// app. (Wayland offers no way to hide one layer from screen capture.)
macro_rules! flag {
    ($get:ident, $set:ident, $i:literal) => {
        extern "C" fn $get(this: u64, _s: u64) -> u64 {
            lock(&display(this).0.flags)[$i] as u64
        }
        extern "C" fn $set(this: u64, _s: u64, v: u64) {
            lock(&display(this).0.flags)[$i] = v & 0xff != 0;
        }
    };
}
flag!(prevents_capture, set_prevents_capture, 0);
flag!(prevents_sleep, set_prevents_sleep, 1);
flag!(prevents_background, set_prevents_background, 2);

pub fn register() {
    crate::forget_on_dealloc!(DISPLAYS, RENDERS_FOR);
    let common: &[(&str, Imp)] = &[
        ("enqueueSampleBuffer:", enqueue as Imp),
        ("flush", flush as Imp),
        ("flushWithRemovalOfDisplayedImage:completionHandler:", flush_removing as Imp),
        ("status", status as Imp),
        ("error", last_error as Imp),
        ("isReadyForMoreMediaData", ready as Imp),
        ("hasSufficientMediaDataForReliablePlaybackStart", sufficient as Imp),
        ("requiresFlushToResumeDecoding", requires_flush as Imp),
        ("timebase", timebase as Imp),
        ("copyDisplayedPixelBuffer", displayed as Imp),
        ("requestMediaDataWhenReadyOnQueue:usingBlock:", request as Imp),
        ("stopRequestingMediaData", stop_request as Imp),
    ];
    define("AVSampleBufferVideoRenderer", "NSObject", &[], common);
    let mut layer = common.to_vec();
    layer.extend([
        ("init", init_layer as Imp),
        ("sampleBufferRenderer", renderer as Imp),
        ("flushAndRemoveImage", flush_and_remove as Imp),
        ("controlTimebase", timebase as Imp),
        ("setControlTimebase:", set_timebase as Imp),
        ("videoGravity", gravity as Imp),
        ("setVideoGravity:", set_gravity as Imp),
        ("preventsCapture", prevents_capture as Imp),
        ("setPreventsCapture:", set_prevents_capture as Imp),
        ("preventsDisplaySleepDuringVideoPlayback", prevents_sleep as Imp),
        ("setPreventsDisplaySleepDuringVideoPlayback:", set_prevents_sleep as Imp),
        ("preventsAutomaticBackgroundingDuringVideoPlayback", prevents_background as Imp),
        ("setPreventsAutomaticBackgroundingDuringVideoPlayback:", set_prevents_background as Imp),
    ]);
    define("AVSampleBufferDisplayLayer", "CALayer", &[], &layer);
}
