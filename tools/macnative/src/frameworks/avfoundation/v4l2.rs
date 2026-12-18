//! Video4Linux2 capture (mmap streaming) and device enumeration, with ioctl numbers and struct
//! layouts taken from <linux/videodev2.h> on this machine's headers.

#![allow(dead_code)]

use std::ffi::{c_char, c_int, c_ulong, c_void, CString};

extern "C" {
    fn open(path: *const c_char, flags: c_int, ...) -> c_int;
    fn close(fd: c_int) -> c_int;
    fn ioctl(fd: c_int, req: c_ulong, ...) -> c_int;
    fn mmap(addr: *mut c_void, len: usize, prot: c_int, flags: c_int, fd: c_int, off: i64) -> *mut c_void;
    fn munmap(addr: *mut c_void, len: usize) -> c_int;
    fn poll(fds: *mut PollFd, n: u64, timeout: c_int) -> c_int;
}
#[repr(C)]
struct PollFd {
    fd: c_int,
    events: i16,
    revents: i16,
}

const QUERYCAP: c_ulong = 0x80685600;
const ENUM_FMT: c_ulong = 0xc0405602;
const S_FMT: c_ulong = 0xc0d05605;
const ENUM_FRAMESIZES: c_ulong = 0xc02c564a;
const ENUM_FRAMEINTERVALS: c_ulong = 0xc034564b;
const S_PARM: c_ulong = 0xc0cc5616;
const REQBUFS: c_ulong = 0xc0145608;
const QUERYBUF: c_ulong = 0xc0585609;
const QBUF: c_ulong = 0xc058560f;
const DQBUF: c_ulong = 0xc0585611;
const STREAMON: c_ulong = 0x40045612;
const STREAMOFF: c_ulong = 0x40045613;

const O_RDWR: c_int = 2;
const O_NONBLOCK: c_int = 0o4000;
const BUF_VIDEO_CAPTURE: u32 = 1;
const MEMORY_MMAP: u32 = 1;
const CAP_VIDEO_CAPTURE: u32 = 1;
const CAP_STREAMING: u32 = 0x0400_0000;
const CAP_DEVICE_CAPS: u32 = 0x8000_0000;

pub const fn fcc(s: &[u8; 4]) -> u32 {
    u32::from_le_bytes(*s)
}
pub const YUYV: u32 = fcc(b"YUYV");
pub const UYVY: u32 = fcc(b"UYVY");
pub const MJPEG: u32 = fcc(b"MJPG");
pub const NV12: u32 = fcc(b"NV12");
pub const YUV420: u32 = fcc(b"YU12");
pub const BGR24: u32 = fcc(b"BGR3");
pub const RGB24: u32 = fcc(b"RGB3");
pub const BGR32: u32 = fcc(b"BGR4");

#[derive(Clone, Debug)]
pub struct Format {
    pub fourcc: u32,
    pub w: u32,
    pub h: u32,
    /// Supported frame rates (frames per second).
    pub fps: Vec<f64>,
}

#[derive(Clone, Debug)]
pub struct Device {
    pub path: String,
    pub card: String,
    pub bus: String,
    pub formats: Vec<Format>,
}

fn cstr_at(b: &[u8], off: usize, max: usize) -> String {
    let s = &b[off..off + max];
    let n = s.iter().position(|c| *c == 0).unwrap_or(max);
    String::from_utf8_lossy(&s[..n]).into_owned()
}
fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_ne_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}
fn put_u32(b: &mut [u8], o: usize, v: u32) {
    b[o..o + 4].copy_from_slice(&v.to_ne_bytes());
}

fn open_dev(path: &str, nonblock: bool) -> Option<c_int> {
    let c = CString::new(path).ok()?;
    let fd = unsafe { open(c.as_ptr(), O_RDWR | if nonblock { O_NONBLOCK } else { 0 }) };
    if fd < 0 { None } else { Some(fd) }
}

/// Capture devices (video capture + streaming) with the formats they offer.
pub fn list() -> Vec<Device> {
    let mut paths: Vec<String> = std::fs::read_dir("/dev").map(|d| d.flatten().map(|e| e.path().display().to_string()).filter(|p| p.starts_with("/dev/video")).collect()).unwrap_or_default();
    paths.sort_by_key(|p| p.trim_start_matches("/dev/video").parse::<u32>().unwrap_or(999));
    let mut out = Vec::new();
    for p in paths {
        let Some(fd) = open_dev(&p, true) else { continue };
        let mut cap = [0u8; 104];
        let ok = unsafe { ioctl(fd, QUERYCAP, cap.as_mut_ptr()) } == 0;
        let caps = if ok { if u32_at(&cap, 84) & CAP_DEVICE_CAPS != 0 { u32_at(&cap, 88) } else { u32_at(&cap, 84) } } else { 0 };
        if ok && caps & CAP_VIDEO_CAPTURE != 0 && caps & CAP_STREAMING != 0 {
            let mut formats = Vec::new();
            let mut i = 0;
            loop {
                let mut fd_ = [0u8; 64];
                put_u32(&mut fd_, 0, i);
                put_u32(&mut fd_, 4, BUF_VIDEO_CAPTURE);
                if unsafe { ioctl(fd, ENUM_FMT, fd_.as_mut_ptr()) } != 0 {
                    break;
                }
                let fcc_v = u32_at(&fd_, 44);
                // sizes
                let mut si = 0;
                loop {
                    let mut fs = [0u8; 44];
                    put_u32(&mut fs, 0, si);
                    put_u32(&mut fs, 4, fcc_v);
                    if unsafe { ioctl(fd, ENUM_FRAMESIZES, fs.as_mut_ptr()) } != 0 {
                        break;
                    }
                    let ty = u32_at(&fs, 8);
                    let mut sizes = Vec::new();
                    if ty == 1 {
                        sizes.push((u32_at(&fs, 12), u32_at(&fs, 16)));
                    } else {
                        // stepwise/continuous: min_w, max_w, step_w, min_h, max_h, step_h at 12..36
                        let (minw, maxw, minh, maxh) = (u32_at(&fs, 12), u32_at(&fs, 16), u32_at(&fs, 24), u32_at(&fs, 28));
                        for (w, h) in [(320, 240), (640, 480), (1280, 720), (1920, 1080)] {
                            if w >= minw && w <= maxw && h >= minh && h <= maxh {
                                sizes.push((w, h));
                            }
                        }
                    }
                    for (w, h) in sizes {
                        let mut fps = Vec::new();
                        let mut fi = 0;
                        loop {
                            let mut iv = [0u8; 52];
                            put_u32(&mut iv, 0, fi);
                            put_u32(&mut iv, 4, fcc_v);
                            put_u32(&mut iv, 8, w);
                            put_u32(&mut iv, 12, h);
                            if unsafe { ioctl(fd, ENUM_FRAMEINTERVALS, iv.as_mut_ptr()) } != 0 {
                                break;
                            }
                            if u32_at(&iv, 16) == 1 {
                                let (num, den) = (u32_at(&iv, 20), u32_at(&iv, 24));
                                if num > 0 {
                                    fps.push(den as f64 / num as f64);
                                }
                            }
                            fi += 1;
                            if fi > 32 {
                                break;
                            }
                        }
                        formats.push(Format { fourcc: fcc_v, w, h, fps });
                    }
                    si += 1;
                    if si > 64 {
                        break;
                    }
                }
                i += 1;
                if i > 32 {
                    break;
                }
            }
            if !formats.is_empty() {
                out.push(Device { path: p.clone(), card: cstr_at(&cap, 16, 32), bus: cstr_at(&cap, 48, 32), formats });
            }
        }
        unsafe { close(fd) };
    }
    out
}

pub struct Frame<'a> {
    pub data: &'a [u8],
    pub w: u32,
    pub h: u32,
    pub fourcc: u32,
    pub stride: u32,
}

pub struct Capture {
    fd: c_int,
    bufs: Vec<(*mut c_void, usize)>,
    pub w: u32,
    pub h: u32,
    pub fourcc: u32,
    pub stride: u32,
    on: bool,
}
unsafe impl Send for Capture {}

impl Capture {
    /// Open `path`, ask for `fourcc` at w x h (the driver may adjust), set the frame rate and map 4 buffers.
    pub fn open(path: &str, fourcc_v: u32, w: u32, h: u32, fps: u32) -> Result<Capture, String> {
        let fd = open_dev(path, false).ok_or_else(|| format!("cannot open {path}"))?;
        let mut fmt = [0u8; 208];
        put_u32(&mut fmt, 0, BUF_VIDEO_CAPTURE);
        put_u32(&mut fmt, 8, w);
        put_u32(&mut fmt, 12, h);
        put_u32(&mut fmt, 16, fourcc_v);
        put_u32(&mut fmt, 20, 1); // V4L2_FIELD_NONE
        if unsafe { ioctl(fd, S_FMT, fmt.as_mut_ptr()) } != 0 {
            unsafe { close(fd) };
            return Err("VIDIOC_S_FMT failed".into());
        }
        let (gw, gh, gf, stride) = (u32_at(&fmt, 8), u32_at(&fmt, 12), u32_at(&fmt, 16), u32_at(&fmt, 24));
        if fps > 0 {
            let mut parm = [0u8; 204];
            put_u32(&mut parm, 0, BUF_VIDEO_CAPTURE);
            put_u32(&mut parm, 12, 1); // timeperframe numerator
            put_u32(&mut parm, 16, fps); // denominator
            unsafe { ioctl(fd, S_PARM, parm.as_mut_ptr()) };
        }
        let mut rb = [0u8; 20];
        put_u32(&mut rb, 0, 4);
        put_u32(&mut rb, 4, BUF_VIDEO_CAPTURE);
        put_u32(&mut rb, 8, MEMORY_MMAP);
        if unsafe { ioctl(fd, REQBUFS, rb.as_mut_ptr()) } != 0 {
            unsafe { close(fd) };
            return Err("VIDIOC_REQBUFS failed".into());
        }
        let n = u32_at(&rb, 0);
        let mut bufs = Vec::new();
        for i in 0..n {
            let mut b = [0u8; 88];
            put_u32(&mut b, 0, i);
            put_u32(&mut b, 4, BUF_VIDEO_CAPTURE);
            put_u32(&mut b, 60, MEMORY_MMAP);
            if unsafe { ioctl(fd, QUERYBUF, b.as_mut_ptr()) } != 0 {
                break;
            }
            let len = u32_at(&b, 72) as usize;
            let off = u32_at(&b, 64) as i64;
            let p = unsafe { mmap(std::ptr::null_mut(), len, 3, 1, fd, off) };
            if p as isize == -1 {
                break;
            }
            bufs.push((p, len));
            if unsafe { ioctl(fd, QBUF, b.as_mut_ptr()) } != 0 {
                break;
            }
        }
        if bufs.is_empty() {
            unsafe { close(fd) };
            return Err("no capture buffers".into());
        }
        let mut t = BUF_VIDEO_CAPTURE;
        if unsafe { ioctl(fd, STREAMON, &mut t as *mut u32) } != 0 {
            unsafe { close(fd) };
            return Err("VIDIOC_STREAMON failed".into());
        }
        Ok(Capture { fd, bufs, w: gw, h: gh, fourcc: gf, stride, on: true })
    }

    /// Wait up to `ms` for a frame and hand it to `f`; Ok(false) on timeout.
    pub fn next(&mut self, ms: i32, f: impl FnOnce(&Frame)) -> Result<bool, String> {
        let mut p = PollFd { fd: self.fd, events: 1, revents: 0 };
        let r = unsafe { poll(&mut p, 1, ms) };
        if r < 0 {
            return Err("poll failed".into());
        }
        if r == 0 {
            return Ok(false);
        }
        let mut b = [0u8; 88];
        put_u32(&mut b, 4, BUF_VIDEO_CAPTURE);
        put_u32(&mut b, 60, MEMORY_MMAP);
        if unsafe { ioctl(self.fd, DQBUF, b.as_mut_ptr()) } != 0 {
            return Ok(false);
        }
        let idx = u32_at(&b, 0) as usize;
        let used = u32_at(&b, 8) as usize;
        if let Some((ptr, len)) = self.bufs.get(idx) {
            let n = if used > 0 { used.min(*len) } else { *len };
            let data = unsafe { std::slice::from_raw_parts(*ptr as *const u8, n) };
            f(&Frame { data, w: self.w, h: self.h, fourcc: self.fourcc, stride: self.stride });
        }
        unsafe { ioctl(self.fd, QBUF, b.as_mut_ptr()) };
        Ok(true)
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        if self.on {
            let mut t = BUF_VIDEO_CAPTURE;
            unsafe { ioctl(self.fd, STREAMOFF, &mut t as *mut u32) };
        }
        for (p, l) in &self.bufs {
            unsafe { munmap(*p, *l) };
        }
        unsafe { close(self.fd) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_cc_values_match_the_kernel_headers() {
        assert_eq!(YUYV, 0x56595559);
        assert_eq!(MJPEG, 0x47504a4d);
        assert_eq!(NV12, 0x3231564e);
        assert_eq!(BGR32, 0x34524742);
    }

    /// Reads device names and formats only (VIDIOC_QUERYCAP / ENUM_*); never starts a stream.
    #[test]
    fn enumerates_capture_devices() {
        let devs = list();
        eprintln!("v4l2: {} capture device(s): {:?}", devs.len(), devs.iter().map(|d| (&d.path, &d.card, d.formats.len())).collect::<Vec<_>>());
        for d in &devs {
            assert!(d.path.starts_with("/dev/video"));
            assert!(!d.card.is_empty());
            assert!(d.formats.iter().all(|f| f.w > 0 && f.h > 0));
        }
    }
}
