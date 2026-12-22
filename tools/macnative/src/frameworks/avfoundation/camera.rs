//! Cameras: PipeWire video nodes (what the desktop's camera portal exposes) and plain V4L2 devices.
//! Frames come out as libav-style pictures (planes + pixel format) that capture.rs turns into
//! CVPixelBuffers / CMSampleBuffers.

#![allow(dead_code)]

use super::v4l2;
use crate::frameworks::audio::ff::{self, pix};
use crate::frameworks::audio::{pod, pw};
use crate::frameworks::videotoolbox::codec::{plane_dims, Frame, MjpegDecoder};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub struct CamFormat {
    pub w: u32,
    pub h: u32,
    pub fps_min: f64,
    pub fps_max: f64,
    /// libav pixel format the frames arrive in (MJPEG cameras decode to a YUVJ format).
    pub pix: i32,
    pub v4l2_fourcc: u32,
    pub spa_format: u32,
}

#[derive(Clone, Debug)]
pub enum Source {
    Pw { node: u32 },
    V4l2 { path: String },
    /// OBUNTU_MAC_CAMERA=test: a generated moving test picture, for tests and bring-up without a camera.
    Test,
}

pub fn test_camera() -> bool {
    std::env::var("OBUNTU_MAC_CAMERA").as_deref() == Ok("test")
}

/// Pixel (x, y) of test frame `n`: luma row gradient with the frame counter in the top-left pixel.
pub fn test_luma(n: u32, x: u32, y: u32, w: u32) -> u8 {
    if x == 0 && y == 0 {
        return (n & 0xff) as u8;
    }
    ((x * 255 / w.max(1)) as u8).wrapping_add((y * 3) as u8)
}

#[derive(Clone, Debug)]
pub struct Camera {
    pub uid: String,
    pub name: String,
    pub model: String,
    pub source: Source,
    pub formats: Vec<CamFormat>,
}

pub fn spa_to_pix(f: u32) -> Option<i32> {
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

/// All cameras: PipeWire nodes first; V4L2 devices PipeWire does not already publish after them.
pub fn list() -> Vec<Camera> {
    let mut out = Vec::new();
    let mut seen_paths: Vec<String> = Vec::new();
    if test_camera() {
        let formats = [(320, 240), (640, 480), (1280, 720)].iter().map(|(w, h)| CamFormat { w: *w, h: *h, fps_min: 1.0, fps_max: 30.0, pix: pix::NV12, v4l2_fourcc: 0, spa_format: pod::VF_NV12 }).collect();
        out.push(Camera { uid: "test:pattern".into(), name: "Obuntu test camera".into(), model: "Obuntu test camera".into(), source: Source::Test, formats });
    }
    if pw::get().is_some() && std::env::var("OBUNTU_MAC_AUDIO").as_deref() != Ok("null") {
        for n in pw::nodes() {
            if !n.is_camera() {
                continue;
            }
            let path = n.props.iter().find(|(k, _)| k == "api.v4l2.path").map(|(_, v)| v.clone());
            if let Some(p) = &path {
                seen_paths.push(p.clone());
            }
            let formats: Vec<CamFormat> = n
                .formats
                .iter()
                .filter_map(|f| spa_to_pix(f.spa_format).map(|px| CamFormat { w: f.width, h: f.height, fps_min: f.fps_min, fps_max: f.fps_max, pix: px, v4l2_fourcc: 0, spa_format: f.spa_format }))
                .collect();
            out.push(Camera { uid: format!("pw:{}", n.name), name: n.desc.clone(), model: n.props.iter().find(|(k, _)| k == "device.product.name").map(|(_, v)| v.clone()).unwrap_or_else(|| n.desc.clone()), source: Source::Pw { node: n.id }, formats });
        }
    }
    for d in v4l2::list() {
        if seen_paths.contains(&d.path) {
            continue;
        }
        let formats: Vec<CamFormat> = d
            .formats
            .iter()
            .filter_map(|f| {
                v4l2_to_pix(f.fourcc).map(|px| CamFormat { w: f.w, h: f.h, fps_min: f.fps.iter().cloned().fold(f64::MAX, f64::min).min(f64::MAX), fps_max: f.fps.iter().cloned().fold(0.0, f64::max), pix: px, v4l2_fourcc: f.fourcc, spa_format: 0 })
            })
            .map(|mut f| {
                if f.fps_min == f64::MAX {
                    f.fps_min = f.fps_max;
                }
                f
            })
            .collect();
        out.push(Camera { uid: format!("v4l2:{}", d.path), name: d.card.clone(), model: d.card.clone(), source: Source::V4l2 { path: d.path }, formats });
    }
    out
}

/// Frame bytes from a V4L2 buffer in `fourcc` as a picture.
fn v4l2_frame(f: &v4l2::Frame, mjpeg: &mut Option<MjpegDecoder>) -> Option<Frame> {
    let (w, h) = (f.w as usize, f.h as usize);
    if f.fourcc == v4l2::MJPEG {
        if mjpeg.is_none() {
            *mjpeg = MjpegDecoder::open();
        }
        return mjpeg.as_mut()?.decode(f.data);
    }
    let fmt = v4l2_to_pix(f.fourcc)?;
    let dims = plane_dims(fmt, w, h);
    if dims.is_empty() {
        return None;
    }
    let stride0 = if f.stride as usize >= dims[0].0 * dims[0].2 { f.stride as usize } else { dims[0].0 * dims[0].2 };
    let mut planes = Vec::new();
    let mut strides = Vec::new();
    let mut off = 0usize;
    for (i, (pw_, ph, bps)) in dims.iter().enumerate() {
        let row = pw_ * bps;
        let src_stride = if i == 0 { stride0 } else if fmt == pix::NV12 { stride0 } else { stride0 / 2 };
        let mut buf = vec![0u8; row * ph];
        for y in 0..*ph {
            let s = off + y * src_stride;
            let e = (s + row).min(f.data.len());
            if s >= e {
                break;
            }
            buf[y * row..y * row + (e - s)].copy_from_slice(&f.data[s..e]);
        }
        off += src_stride * ph;
        planes.push(buf);
        strides.push(row);
    }
    Some(Frame { tag: 0, w, h, fmt, planes, strides, key: true })
}

fn spa_frame(v: &pw::VideoFrame) -> Option<Frame> {
    let fmt = spa_to_pix(v.format)?;
    let (w, h) = (v.width as usize, v.height as usize);
    let dims = plane_dims(fmt, w, h);
    if dims.is_empty() {
        return None;
    }
    let stride0 = if v.stride > 0 { v.stride as usize } else { dims[0].0 * dims[0].2 };
    let mut planes = Vec::new();
    let mut strides = Vec::new();
    let mut off = 0usize;
    for (i, (pw_, ph, bps)) in dims.iter().enumerate() {
        let row = pw_ * bps;
        let src_stride = if i == 0 || fmt == pix::NV12 { stride0 } else { stride0 / 2 };
        let mut buf = vec![0u8; row * ph];
        for y in 0..*ph {
            let s = off + y * src_stride;
            let e = (s + row).min(v.data.len());
            if s >= e {
                break;
            }
            buf[y * row..y * row + (e - s)].copy_from_slice(&v.data[s..e]);
        }
        off += src_stride * ph;
        planes.push(buf);
        strides.push(row);
    }
    Some(Frame { tag: 0, w, h, fmt, planes, strides, key: true })
}

pub struct Running {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    _pw: Option<pw::PwStream>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Start delivering frames of about `w` x `h` at `fps` to `cb` (called on a capture thread).
pub fn start(cam: &Camera, w: u32, h: u32, fps: u32, mut cb: Box<dyn FnMut(Frame) + Send>) -> Result<Running, String> {
    match &cam.source {
        Source::Pw { node } => {
            let spa: Vec<u32> = [pod::VF_BGRA, pod::VF_BGRX, pod::VF_RGBA, pod::VF_NV12, pod::VF_I420, pod::VF_YUY2].to_vec();
            let io = pw::Io::Video(Box::new(move |v: &pw::VideoFrame| {
                if let Some(f) = spa_frame(v) {
                    cb(f);
                }
            }));
            let s = pw::PwStream::video("obuntu-mac camera", None, *node, &spa, (w, h, fps), 4096, 4096, io)?;
            Ok(Running { stop: Arc::new(AtomicBool::new(false)), thread: None, _pw: Some(s) })
        }
        Source::Test => {
            let stop = Arc::new(AtomicBool::new(false));
            let s2 = stop.clone();
            let t = std::thread::Builder::new()
                .name("obuntu-test-camera".into())
                .spawn(move || {
                    crate::frameworks::tsd::ensure();
                    let (w, h) = (w.max(2) as usize, h.max(2) as usize);
                    let period = std::time::Duration::from_secs_f64(1.0 / fps.max(1) as f64);
                    let mut n = 0u32;
                    let mut next = std::time::Instant::now();
                    while !s2.load(Ordering::SeqCst) {
                        let mut y = vec![0u8; w * h];
                        for yy in 0..h {
                            for xx in 0..w {
                                y[yy * w + xx] = test_luma(n, xx as u32, yy as u32, w as u32);
                            }
                        }
                        let uv = vec![128u8; w * h / 2];
                        cb(Frame { tag: n as i64, w, h, fmt: pix::NV12, planes: vec![y, uv], strides: vec![w, w], key: true });
                        n += 1;
                        next += period;
                        let now = std::time::Instant::now();
                        if next > now {
                            std::thread::sleep(next - now);
                        }
                    }
                })
                .map_err(|e| e.to_string())?;
            Ok(Running { stop, thread: Some(t), _pw: None })
        }
        Source::V4l2 { path } => {
            // best format: the requested size with a pixel format we handle, preferring uncompressed
            let want = cam.formats.iter().filter(|f| f.w == w && f.h == h).min_by_key(|f| match f.v4l2_fourcc {
                v4l2::NV12 => 0,
                v4l2::YUYV => 1,
                v4l2::UYVY => 2,
                v4l2::YUV420 => 3,
                v4l2::MJPEG => 4,
                _ => 5,
            });
            let f = want.or_else(|| cam.formats.first()).ok_or("camera offers no usable format")?.clone();
            let mut cap = v4l2::Capture::open(path, f.v4l2_fourcc, f.w, f.h, fps)?;
            let stop = Arc::new(AtomicBool::new(false));
            let s2 = stop.clone();
            let t = std::thread::Builder::new()
                .name("obuntu-v4l2".into())
                .spawn(move || {
                    crate::frameworks::tsd::ensure();
                    let mut mj: Option<MjpegDecoder> = None;
                    while !s2.load(Ordering::SeqCst) {
                        let r = cap.next(100, |fr| {
                            if let Some(pic) = v4l2_frame(fr, &mut mj) {
                                cb(pic);
                            }
                        });
                        if r.is_err() {
                            break;
                        }
                    }
                })
                .map_err(|e| e.to_string())?;
            let _ = ff::get();
            Ok(Running { stop, thread: Some(t), _pw: None })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yuyv_buffer_becomes_a_picture() {
        let (w, h) = (4usize, 2usize);
        let data: Vec<u8> = (0..(w * h * 2) as u8).collect();
        let f = v4l2::Frame { data: &data, w: w as u32, h: h as u32, fourcc: v4l2::YUYV, stride: (w * 2) as u32 };
        let pic = v4l2_frame(&f, &mut None).unwrap();
        assert_eq!((pic.w, pic.h, pic.fmt), (4, 2, pix::YUYV422));
        assert_eq!(pic.planes[0], data);
    }

    #[test]
    fn nv12_buffer_keeps_both_planes() {
        let (w, h) = (4usize, 4usize);
        let data: Vec<u8> = (0..(w * h * 3 / 2) as u8).collect();
        let f = v4l2::Frame { data: &data, w: w as u32, h: h as u32, fourcc: v4l2::NV12, stride: w as u32 };
        let pic = v4l2_frame(&f, &mut None).unwrap();
        assert_eq!(pic.planes.len(), 2);
        assert_eq!(pic.planes[0], data[..16]);
        assert_eq!(pic.planes[1], data[16..]);
    }
}
