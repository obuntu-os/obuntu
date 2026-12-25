//! Cameras: PipeWire video nodes and V4L2 devices PipeWire does not publish. Frames come out
//! as pictures in the camera's own pixel format.

use super::util::{attach_thread, trace};
use super::v4l2;
use crate::vt::codec::{plane_dims, Frame, MjpegDecoder};
use obuntu_bridge_audio::ff::pix;
use obuntu_bridge_audio::{pod, pw};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq)]
pub struct CamFormat {
    pub w: u32,
    pub h: u32,
    pub fps_min: f64,
    pub fps_max: f64,
    /// libav pixel format of the frames (MJPEG cameras decode to a YUVJ format).
    pub pix: i32,
    pub v4l2_fourcc: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    PipeWire { node: u32 },
    V4l2,
    /// `OBUNTU_MAC_CAMERA=test`: a generated moving picture, for tests.
    Test,
}

/// Where a camera sits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// Part of the computer, facing the user if known.
    BuiltIn { front: Option<bool> },
    External,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Camera {
    pub uid: String,
    pub name: String,
    pub model: String,
    pub maker: String,
    pub place: Place,
    pub source: Source,
    /// The V4L2 device node, when there is one.
    pub path: Option<String>,
    pub formats: Vec<CamFormat>,
}

/// Pixel (x, y) of test frame `n`: a gradient with the frame counter in the top-left pixel.
pub fn test_luma(n: u32, x: u32, y: u32, w: u32) -> u8 {
    if x == 0 && y == 0 {
        return n as u8;
    }
    16 + (x * 180 / w.max(1)) as u8 + (y % 8) as u8 * 3
}

fn spa_to_pix(f: u32) -> Option<i32> {
    Some(match f {
        pod::VF_BGRA => pix::BGRA,
        pod::VF_BGRX => pix::BGR0,
        pod::VF_RGBA => pix::RGBA,
        pod::VF_RGBX => pix::RGB0,
        pod::VF_NV12 => pix::NV12,
        pod::VF_I420 => pix::YUV420P,
        pod::VF_YUY2 => pix::YUYV422,
        _ => return None,
    })
}
const SPA_FORMATS: [u32; 7] = [pod::VF_NV12, pod::VF_YUY2, pod::VF_I420, pod::VF_BGRA, pod::VF_BGRX, pod::VF_RGBA, pod::VF_RGBX];

fn v4l2_to_pix(f: u32) -> Option<i32> {
    Some(match f {
        v4l2::YUYV => pix::YUYV422,
        v4l2::UYVY => pix::UYVY422,
        v4l2::NV12 => pix::NV12,
        v4l2::YUV420 => pix::YUV420P,
        v4l2::MJPEG => pix::YUVJ422P,
        v4l2::BGR24 => pix::BGR24,
        v4l2::RGB24 => pix::RGB24,
        v4l2::BGR32 => pix::BGR0,
        _ => return None,
    })
}

/// The USB or PCI device behind `/dev/videoN`: its directory in sysfs.
fn sysfs_device(path: &str) -> Option<PathBuf> {
    let node = Path::new("/sys/class/video4linux").join(Path::new(path).file_name()?).join("device");
    let interface = std::fs::canonicalize(node).ok()?;
    // The function's own directory, or its parent for a USB interface.
    let usb = interface.parent().filter(|p| p.join("idVendor").exists());
    Some(usb.map_or_else(|| interface.clone(), Path::to_path_buf))
}
fn place_and_maker(path: Option<&str>) -> (Place, Option<String>) {
    let Some(dir) = path.and_then(sysfs_device) else { return (Place::External, None) };
    let read = |f: &str| std::fs::read_to_string(dir.join(f)).ok().map(|s| s.trim().to_string());
    // The firmware marks ports nothing can be plugged into as fixed; anything not on USB is wired in.
    let fixed = !dir.join("idVendor").exists() || read("removable").as_deref() == Some("fixed");
    (if fixed { Place::BuiltIn { front: None } } else { Place::External }, read("manufacturer").filter(|m| !m.is_empty()))
}

/// All cameras.
pub fn list() -> Vec<Camera> {
    if std::env::var("OBUNTU_MAC_CAMERA").as_deref() == Ok("test") {
        let format = |(w, h)| CamFormat { w, h, fps_min: 1.0, fps_max: 30.0, pix: pix::NV12, v4l2_fourcc: 0 };
        let formats = [(320, 240), (640, 480), (1280, 720)].map(format).to_vec();
        let name = "Obuntu test camera".to_string();
        return vec![Camera { uid: "test:pattern".into(), name: name.clone(), model: name, maker: "Obuntu".into(), place: Place::External, source: Source::Test, path: None, formats }];
    }
    let mut out = Vec::new();
    if pw::get().is_some() {
        for n in pw::nodes().into_iter().filter(|n| n.is_camera()) {
            let prop = |k: &str| n.props.iter().find(|(p, _)| p == k).map(|(_, v)| v.clone());
            let formats: Vec<CamFormat> = n.formats.iter().filter_map(|f| Some(CamFormat { w: f.width, h: f.height, fps_min: f.fps_min, fps_max: f.fps_max, pix: spa_to_pix(f.spa_format)?, v4l2_fourcc: 0 })).collect();
            if formats.is_empty() {
                continue;
            }
            let path = prop("api.v4l2.path");
            let (place, maker) = place_and_maker(path.as_deref());
            let place = match prop("api.libcamera.location").as_deref() {
                Some("front") => Place::BuiltIn { front: Some(true) },
                Some("back") => Place::BuiltIn { front: Some(false) },
                Some("external") => Place::External,
                _ => place,
            };
            out.push(Camera {
                uid: format!("pw:{}", n.name),
                name: n.desc.clone(),
                model: prop("device.product.name").unwrap_or_else(|| n.desc.clone()),
                maker: maker.or_else(|| prop("device.vendor.name")).unwrap_or_default(),
                place,
                source: Source::PipeWire { node: n.id },
                path,
                formats,
            });
        }
    }
    for d in v4l2::list() {
        if out.iter().any(|c| c.path.as_ref() == Some(&d.path)) {
            continue;
        }
        let format = |f: &v4l2::Format| {
            let fps_max = f.fps.iter().copied().fold(0.0, f64::max);
            Some(CamFormat { w: f.w, h: f.h, fps_min: f.fps.iter().copied().fold(fps_max, f64::min), fps_max, pix: v4l2_to_pix(f.fourcc)?, v4l2_fourcc: f.fourcc })
        };
        let formats: Vec<CamFormat> = d.formats.iter().filter_map(format).collect();
        if formats.is_empty() {
            continue;
        }
        let (place, maker) = place_and_maker(Some(&d.path));
        out.push(Camera { uid: format!("v4l2:{}", d.path), name: d.card.clone(), model: d.card, maker: maker.unwrap_or_default(), place, source: Source::V4l2, path: Some(d.path), formats });
    }
    out
}

/// Copies a picture out of a capture buffer with `stride` bytes per row of the first plane
/// (0: no padding).
fn picture(data: &[u8], w: usize, h: usize, fmt: i32, stride: usize) -> Option<Frame> {
    let dims = plane_dims(fmt, w, h);
    let (first_w, _, first_bytes) = *dims.first()?;
    let stride = stride.max(first_w * first_bytes);
    let (mut planes, mut strides, mut at) = (Vec::new(), Vec::new(), 0);
    for (i, (pw, ph, bytes)) in dims.into_iter().enumerate() {
        let row = pw * bytes;
        let src_stride = if i == 0 || fmt == pix::NV12 { stride } else { stride / 2 };
        let mut plane = Vec::with_capacity(row * ph);
        for y in 0..ph {
            // A short buffer is a frame the camera did not finish.
            plane.extend_from_slice(data.get(at + y * src_stride..at + y * src_stride + row)?);
        }
        at += src_stride * ph;
        planes.push(plane);
        strides.push(row);
    }
    Some(Frame { tag: 0, w, h, fmt, planes, strides, key: true })
}

fn v4l2_picture(f: &v4l2::Frame, jpeg: &mut Option<MjpegDecoder>) -> Option<Frame> {
    if f.fourcc == v4l2::MJPEG {
        if jpeg.is_none() {
            *jpeg = MjpegDecoder::open();
        }
        return jpeg.as_mut()?.decode(f.data);
    }
    picture(f.data, f.w as usize, f.h as usize, v4l2_to_pix(f.fourcc)?, f.stride as usize)
}

/// What a PipeWire stream shows, copied.
pub(crate) fn spa_frame(v: &pw::VideoFrame) -> Option<Frame> {
    picture(v.data, v.width as usize, v.height as usize, spa_to_pix(v.format)?, v.stride.max(0) as usize)
}

/// What a running camera reports.
pub enum Event {
    Frame(Frame),
    /// The camera stopped by itself (unplugged).
    Lost(String),
}

/// A running camera; dropping it stops the capture and waits for its thread.
pub struct Running {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    _stream: Option<pw::PwStream>,
}
impl Drop for Running {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn capture_thread(body: impl FnOnce(&AtomicBool) + Send + 'static) -> Result<Running, String> {
    let stop = Arc::new(AtomicBool::new(false));
    let stopping = stop.clone();
    let thread = std::thread::Builder::new().name("obuntu-camera".into()).spawn(move || {
        attach_thread();
        body(&stopping);
    });
    Ok(Running { stop, thread: Some(thread.map_err(|e| e.to_string())?), _stream: None })
}

/// Starts delivering frames in `format` at up to `fps` to `each`, called on a capture thread.
pub fn start(cam: &Camera, format: &CamFormat, fps: u32, mut each: Box<dyn FnMut(Event) + Send>) -> Result<Running, String> {
    trace(|| format!("camera {}: {}x{} at {fps} fps", cam.uid, format.w, format.h));
    match (&cam.source, &cam.path) {
        (Source::PipeWire { node }, _) => {
            let io = pw::Io::Video(Box::new(move |v: &pw::VideoFrame| {
                if let Some(f) = spa_frame(v) {
                    each(Event::Frame(f));
                }
            }));
            let stream = pw::PwStream::video("camera", "Camera", None, *node, &SPA_FORMATS, (format.w, format.h, fps), 4096, 4096, io)?;
            Ok(Running { stop: Arc::default(), thread: None, _stream: Some(stream) })
        }
        (Source::Test, _) => {
            let (w, h) = (format.w, format.h);
            capture_thread(move |stop| {
                let period = Duration::from_secs_f64(1.0 / fps.max(1) as f64);
                let mut next = Instant::now();
                for n in 0u32.. {
                    if stop.load(Ordering::SeqCst) {
                        return;
                    }
                    let y = (0..h).flat_map(|y| (0..w).map(move |x| test_luma(n, x, y, w))).collect();
                    let uv = vec![128u8; (w * h / 2) as usize];
                    each(Event::Frame(Frame { tag: 0, w: w as usize, h: h as usize, fmt: pix::NV12, planes: vec![y, uv], strides: vec![w as usize; 2], key: true }));
                    next += period;
                    std::thread::sleep(next.saturating_duration_since(Instant::now()));
                }
            })
        }
        (Source::V4l2, Some(path)) => {
            let mut capture = v4l2::Capture::open(path, format.v4l2_fourcc, format.w, format.h, fps)?;
            capture_thread(move |stop| {
                let mut jpeg = None;
                while !stop.load(Ordering::SeqCst) {
                    let next = capture.next(100, |f| {
                        if let Some(f) = v4l2_picture(f, &mut jpeg) {
                            each(Event::Frame(f));
                        }
                    });
                    if let Err(e) = next {
                        return each(Event::Lost(e));
                    }
                }
            })
        }
        (Source::V4l2, None) => Err("the camera has no device node".into()),
    }
}

/// Whether another process has the camera's device open.
pub fn in_use_by_another(cam: &Camera) -> bool {
    let Some(path) = &cam.path else { return false };
    let me = std::process::id().to_string();
    let holds = |pid: &Path| std::fs::read_dir(pid.join("fd")).is_ok_and(|fds| fds.flatten().any(|fd| std::fs::read_link(fd.path()).is_ok_and(|to| to == Path::new(path))));
    let Ok(all) = std::fs::read_dir("/proc") else { return false };
    all.flatten().filter(|p| p.file_name().to_str().is_some_and(|n| n != me && n.bytes().all(|c| c.is_ascii_digit()))).any(|p| holds(&p.path()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_buffers_become_pictures_without_their_padding() {
        // NV12, 4x4, 6 bytes per row.
        let data: Vec<u8> = (0..36).collect();
        let f = v4l2_picture(&v4l2::Frame { data: &data, w: 4, h: 4, fourcc: v4l2::NV12, stride: 6 }, &mut None).unwrap();
        assert_eq!(f.planes, [vec![0, 1, 2, 3, 6, 7, 8, 9, 12, 13, 14, 15, 18, 19, 20, 21], vec![24, 25, 26, 27, 30, 31, 32, 33]]);
        // YUYV, tightly packed.
        let f = v4l2_picture(&v4l2::Frame { data: &data[..16], w: 4, h: 2, fourcc: v4l2::YUYV, stride: 0 }, &mut None).unwrap();
        assert_eq!((f.fmt, &f.planes[0][..]), (pix::YUYV422, &data[..16]));
        assert!(picture(&data[..20], 4, 4, pix::NV12, 6).is_none(), "unfinished frame");
    }
}
