//! `AVCapturePhotoOutput`: still pictures from a running session, as JPEG files or pixel buffers.

use super::capture::{init_photo, picture, OUTPUTS};
use super::util::*;
use crate::cv;
use crate::time::{self, CMTime};
use crate::vt::codec::{flip_horizontal, jpeg_encode, Frame, Scaler};
use obuntu_bridge_audio::args::swift_entry_addr;
use obuntu_bridge_audio::cf::CFTypeRef;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Mutex;

const JPEG: &str = "jpeg";

#[derive(Default)]
struct Settings {
    id: i64,
    format: Strong,
}
static SETTINGS: States<Mutex<Settings>> = States::new();

fn new_settings(cls: u64, format: u64) -> u64 {
    static NEXT: AtomicI64 = AtomicI64::new(1);
    let o = send(cls, "new", &[]);
    *lock(&SETTINGS.of(o)) = Settings { id: NEXT.fetch_add(1, Ordering::SeqCst), format: Strong::retain(format) };
    autorelease(o)
}
extern "C" fn settings_make(cls: u64, _s: u64) -> u64 {
    new_settings(cls, dict(&[("AVVideoCodecKey", ns(JPEG))]))
}
extern "C" fn settings_with_format(cls: u64, s: u64, format: u64) -> u64 {
    if format == 0 { settings_make(cls, s) } else { new_settings(cls, format) }
}
extern "C" fn settings_from(cls: u64, _s: u64, other: u64) -> u64 {
    let format = lock(&SETTINGS.of(other)).format.clone();
    new_settings(cls, format.id())
}
extern "C" fn settings_id(this: u64, _s: u64) -> i64 {
    lock(&SETTINGS.of(this)).id
}
extern "C" fn settings_format(this: u64, _s: u64) -> u64 {
    lock(&SETTINGS.of(this)).format.id()
}

/// What a finished photo reports about how it was taken: identifier, width and height.
static RESOLVED: States<Mutex<(i64, i32, i32)>> = States::new();
extern "C" fn resolved_id(this: u64, _s: u64) -> i64 {
    lock(&RESOLVED.of(this)).0
}
/// `CMVideoDimensions`, returned in one register.
extern "C" fn resolved_size(this: u64, _s: u64) -> u64 {
    let (_, w, h) = *lock(&RESOLVED.of(this));
    w as u32 as u64 | (h as u32 as u64) << 32
}

struct Request {
    settings: Strong,
    delegate: Strong,
}
static REQUESTS: States<Mutex<Vec<Request>>> = States::new();

#[derive(Default)]
struct Photo {
    file: Vec<u8>,
    picture: usize,
    at: Option<CMTime>,
    resolved: Strong,
}
impl Drop for Photo {
    fn drop(&mut self) {
        cv::release(self.picture as CFTypeRef);
    }
}
static PHOTOS: States<Mutex<Photo>> = States::new();

extern "C" fn capture(this: u64, _s: u64, settings: u64, delegate: u64) {
    let request = Request { settings: Strong::retain(settings), delegate: Strong::retain(delegate) };
    let session = lock(&OUTPUTS.of(this).session).load();
    if session.id() == 0 || send(session.id(), "isRunning", &[]) & 0xff == 0 {
        return finish(Strong::retain(this), request, Err((ERR_SESSION_NOT_RUNNING, "The capture session is not running.")), time::ZERO, (0, 0));
    }
    // Taken from the next frame the camera delivers.
    lock(&REQUESTS.of(this)).push(request);
}

/// A photo's contents, encoded or not, as its settings ask.
fn develop(settings: u64, frame: &Frame, scaler: &mut Scaler) -> Result<(Vec<u8>, CFTypeRef), (i64, &'static str)> {
    let failed = (ERR_UNKNOWN, "The photo could not be made.");
    let format = lock(&SETTINGS.of(settings)).format.clone();
    if let Some(f) = setting_i64(format.id(), &["PixelFormatType", "kCVPixelBufferPixelFormatTypeKey"]) {
        let p = picture(frame, false, f as u32, None, "Normal", scaler);
        return if p.is_null() { Err(failed) } else { Ok((Vec::new(), p)) };
    }
    match text(setting(format.id(), &["AVVideoCodecKey"])).as_str() {
        JPEG | "" => Ok((jpeg_encode(frame, 3, scaler).ok_or(failed)?, std::ptr::null())),
        _ => Err((ERR_UNKNOWN, "Photos can only be stored as JPEG.")),
    }
}

/// Takes the photos an output was asked for from this frame.
pub fn frame(output: Strong, frame: &Frame, at: CMTime) {
    let requests = REQUESTS.get(output.id()).map(|r| std::mem::take(&mut *lock(&r))).unwrap_or_default();
    if requests.is_empty() {
        return;
    }
    let mut frame = frame.clone();
    if OUTPUTS.of(output.id()).mirrored() {
        flip_horizontal(&mut frame);
    }
    let mut scaler = Scaler::new();
    for r in requests {
        let made = develop(r.settings.id(), &frame, &mut scaler).map(|(file, picture)| Photo { file, picture: picture as usize, at: Some(at), resolved: Strong::default() });
        finish(output.clone(), r, made, at, (frame.w as i32, frame.h as i32));
    }
}

fn finish(output: Strong, r: Request, made: Result<Photo, (i64, &'static str)>, at: CMTime, size: (i32, i32)) {
    run_on(0, move || {
        let resolved = new_object("AVCaptureResolvedPhotoSettings");
        let id = lock(&SETTINGS.of(r.settings.id())).id;
        *lock(&RESOLVED.of(resolved.id())) = (id, size.0, size.1);
        let tell = |selector: &str, args: &[u64]| {
            if responds(r.delegate.id(), selector) {
                send(r.delegate.id(), selector, args);
            }
        };
        let (out, how) = (output.id(), resolved.id());
        let err = match made {
            Ok(photo) => {
                tell("captureOutput:willBeginCaptureForResolvedSettings:", &[out, how]);
                tell("captureOutput:willCapturePhotoForResolvedSettings:", &[out, how]);
                tell("captureOutput:didCapturePhotoForResolvedSettings:", &[out, how]);
                let o = new_object("AVCapturePhoto");
                *lock(&PHOTOS.of(o.id())) = photo;
                lock(&PHOTOS.of(o.id())).resolved = resolved.clone();
                tell("captureOutput:didFinishProcessingPhoto:error:", &[out, o.id(), 0]);
                0
            }
            Err((code, why)) => {
                let err = error(code, why);
                // The parameter is not optional: an empty photo comes with the error.
                let o = new_object("AVCapturePhoto");
                *lock(&PHOTOS.of(o.id())) = Photo { file: Vec::new(), picture: 0, at: Some(at), resolved: resolved.clone() };
                tell("captureOutput:didFinishProcessingPhoto:error:", &[out, o.id(), err]);
                err
            }
        };
        tell("captureOutput:didFinishCaptureForResolvedSettings:error:", &[out, how, err]);
    });
}

extern "C" fn photo_file(this: u64, _s: u64) -> u64 {
    let p = PHOTOS.of(this);
    let p = lock(&p);
    if p.file.is_empty() { 0 } else { data(&p.file) }
}
extern "C" fn photo_picture(this: u64, _s: u64) -> u64 {
    lock(&PHOTOS.of(this)).picture as u64
}
extern "C" fn photo_count(_this: u64, _s: u64) -> i64 {
    // Bracketed captures are not offered, so every photo is the first of its request.
    1
}
extern "C" fn photo_resolved(this: u64, _s: u64) -> u64 {
    lock(&PHOTOS.of(this)).resolved.id()
}
extern "C" fn photo_metadata(this: u64, _s: u64) -> u64 {
    let resolved = lock(&PHOTOS.of(this)).resolved.clone();
    let (_, w, h) = *lock(&RESOLVED.of(resolved.id()));
    dict(&[("PixelWidth", number(w as i64)), ("PixelHeight", number(h as i64))])
}
obuntu_bridge_audio::by_value! { @method
    obuntu_av_photo_timestamp: big |a, this| {
        a.ret_val(lock(&PHOTOS.of(this)).at.unwrap_or(time::INVALID));
    }
}

extern "C" fn codecs(_this: u64, _s: u64) -> u64 {
    array(&[ns(JPEG)])
}
extern "C" fn pixel_formats(_this: u64, _s: u64) -> u64 {
    array(&[cv::PF_BGRA, cv::PF_NV12_VIDEO, cv::PF_NV12_FULL].into_iter().filter(|f| cv::supports(*f)).map(|f| number(f as i64)).collect::<Vec<_>>())
}

pub fn register() {
    crate::forget_on_dealloc!(SETTINGS, RESOLVED, REQUESTS, PHOTOS);
    define(
        "AVCapturePhotoSettings",
        "NSObject",
        &[
            ("photoSettings", settings_make as Imp),
            ("photoSettingsWithFormat:", settings_with_format as Imp),
            ("photoSettingsFromPhotoSettings:", settings_from as Imp),
        ],
        &[("uniqueID", settings_id as Imp), ("format", settings_format as Imp)],
    );
    define("AVCaptureResolvedPhotoSettings", "NSObject", &[], &[("uniqueID", resolved_id as Imp), ("photoDimensions", resolved_size as Imp)]);
    define(
        "AVCapturePhotoOutput",
        "AVCaptureOutput",
        &[],
        &[
            ("init", init_photo as Imp),
            ("capturePhotoWithSettings:delegate:", capture as Imp),
            ("availablePhotoCodecTypes", codecs as Imp),
            ("availablePhotoPixelFormatTypes", pixel_formats as Imp),
        ],
    );
    define(
        "AVCapturePhoto",
        "NSObject",
        &[],
        &[
            ("fileDataRepresentation", photo_file as Imp),
            ("pixelBuffer", photo_picture as Imp),
            ("photoCount", photo_count as Imp),
            ("resolvedSettings", photo_resolved as Imp),
            ("metadata", photo_metadata as Imp),
            ("timestamp", swift_entry_addr!(obuntu_av_photo_timestamp) as Imp),
        ],
    );
}
