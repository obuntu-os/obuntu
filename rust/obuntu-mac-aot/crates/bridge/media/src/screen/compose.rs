//! Fits what is on a screen into the picture an app wants.

use super::source::Picture;
use crate::cv;
use crate::obj::lock;
use crate::vt::codec::Scaler;
use crate::vt::ff_for_cv;
use obuntu_bridge_audio::cf::CFTypeRef;
use obuntu_bridge_audio::ff::pix;
use obuntu_bridge_cg::CGRect;
use std::sync::Mutex;

/// How an app wants its pictures.
#[derive(Clone, Debug)]
pub struct Shape {
    pub width: usize,
    pub height: usize,
    pub format: u32,
    /// The part to show, in points; all of it when it is empty.
    pub part: CGRect,
    /// Where to, in points of the picture; all of it when it is empty.
    pub place: CGRect,
    /// Whether what is smaller than the picture grows to fill it.
    pub grows: bool,
    pub keeps_shape: bool,
}
/// Where in the picture it is, in pixels, and how much smaller than it was.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
    pub scale: f64,
}

/// From where in the frame (x, y, w, h), and to where.
fn fit(s: &Shape, frame: (usize, usize), per_point: f64) -> ((usize, usize, usize, usize), Placed) {
    let within = |r: CGRect, w: usize, h: usize| {
        if r.size.width <= 0.0 || r.size.height <= 0.0 {
            return (0, 0, w, h);
        }
        let x = (r.origin.x * per_point).round().clamp(0.0, w as f64 - 1.0) as usize;
        let y = (r.origin.y * per_point).round().clamp(0.0, h as f64 - 1.0) as usize;
        let size = |n: f64, most: usize| ((n * per_point).round() as usize).clamp(1, most);
        (x, y, size(r.size.width, w - x), size(r.size.height, h - y))
    };
    let from = within(s.part, frame.0, frame.1);
    let to = within(s.place, s.width, s.height);
    let (kx, ky) = (to.2 as f64 / from.2 as f64, to.3 as f64 / from.3 as f64);
    let (mut kx, mut ky) = if s.keeps_shape { (kx.min(ky), kx.min(ky)) } else { (kx, ky) };
    if !s.grows {
        (kx, ky) = (kx.min(1.0), ky.min(1.0));
    }
    // Colours of two pixels are one in some formats, so all is even.
    let even = |n: f64, most: usize| ((n.round() as usize).clamp(1, most) + 1) & !1;
    let (w, h) = (even(from.2 as f64 * kx, to.2).min(to.2), even(from.3 as f64 * ky, to.3).min(to.3));
    // What grew is in the middle; what did not begins at the corner.
    let middle = |room: usize, n: usize| if s.grows { (room - n) / 2 & !1 } else { 0 };
    (from, Placed { x: (to.0 & !1) + middle(to.2, w), y: (to.1 & !1) + middle(to.3, h), w, h, scale: kx })
}

/// A pixel buffer with a picture in it (+1), or null.
pub fn buffer(p: &Picture, s: &Shape, per_point: f64, scaler: &Mutex<Scaler>) -> (CFTypeRef, Placed) {
    let f = &p.frame;
    let ((x, y, w, h), placed) = fit(s, (f.w, f.h), per_point);
    let nothing = (std::ptr::null(), placed);
    let Some((to_format, full)) = ff_for_cv(s.format) else { return nothing };
    let b = cv::create(s.width, s.height, s.format);
    if b.is_null() || !cv::lock_base(b, true) {
        cv::release(b);
        return nothing;
    }
    let mut to = Vec::new();
    for i in 0..cv::planes_of(s.format) {
        let (base, row, rows) = (cv::base(b, i), cv::bytes_per_row(b, i), cv::plane_height(b, i));
        if (placed.w, placed.h) != (s.width, s.height) {
            let all = unsafe { std::slice::from_raw_parts_mut(base, row * rows) };
            match (to_format, i) {
                (pix::NV12 | pix::YUV420P, 0) => all.fill(if full { 0 } else { 16 }),
                (pix::NV12 | pix::YUV420P, _) => all.fill(128),
                (pix::P010LE, i) => all.chunks_exact_mut(2).for_each(|c| c.copy_from_slice(&if i > 0 { 0x8000u16 } else if full { 0 } else { 0x1000 }.to_le_bytes())),
                (pix::BGRA | pix::RGBA, _) => all.chunks_exact_mut(4).for_each(|c| c.copy_from_slice(&[0, 0, 0, 255])),
                _ => all.fill(0),
            }
        }
        // Bytes across for a pixel of the picture, and how much lower the plane is.
        let (across, down) = match (to_format, i) {
            (pix::NV12, _) => (placed.x, if i > 0 { 2 } else { 1 }),
            (pix::P010LE, _) => (placed.x * 2, if i > 0 { 2 } else { 1 }),
            (pix::YUV420P, 0) => (placed.x, 1),
            (pix::YUV420P, _) => (placed.x / 2, 2),
            (pix::UYVY422 | pix::YUYV422, _) => (placed.x * 2, 1),
            _ => (placed.x * 4, 1),
        };
        to.push((unsafe { base.add(placed.y / down * row + across) }, row));
    }
    // What screens show is in one piece, four bytes a pixel.
    let from = [(unsafe { f.planes[0].as_ptr().add(y * f.strides[0] + x * 4) }, f.strides[0])];
    let done = lock(scaler).convert(&from, f.fmt, w, h, &to, to_format, placed.w, placed.h, full);
    cv::unlock_base(b, true);
    if !done {
        cv::release(b);
        return nothing;
    }
    (b, placed)
}

/// A `CGImage` of a picture, or of the part of it in `part` (points), for the caller to release.
pub fn image(p: &Picture, part: CGRect, size: Option<(usize, usize)>, per_point: f64) -> *mut std::ffi::c_void {
    let all = Shape { width: p.frame.w, height: p.frame.h, format: cv::PF_32RGBA, part, place: CGRect::new(0.0, 0.0, 0.0, 0.0), grows: size.is_some(), keeps_shape: true };
    let ((_, _, w, h), _) = fit(&all, (p.frame.w, p.frame.h), per_point);
    let (width, height) = size.unwrap_or((w, h));
    let (b, _) = buffer(p, &Shape { width, height, ..all }, per_point, &Mutex::new(Scaler::new()));
    if b.is_null() || !cv::lock_base(b, false) {
        return std::ptr::null_mut();
    }
    let (base, row) = (cv::base(b, 0), cv::bytes_per_row(b, 0));
    let rgba = (0..height).flat_map(|y| unsafe { std::slice::from_raw_parts(base.add(y * row), width * 4) }.iter().copied()).collect();
    cv::unlock_base(b, false);
    cv::release(b);
    Box::into_raw(Box::new(obuntu_bridge_cg::CGImage { width: width as u32, height: height as u32, rgba })) as *mut _
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape(width: usize, height: usize, grows: bool) -> Shape {
        let none = CGRect::new(0.0, 0.0, 0.0, 0.0);
        Shape { width, height, format: cv::PF_BGRA, part: none, place: none, grows, keeps_shape: true }
    }

    #[test]
    fn a_screen_fits_where_an_app_wants_it() {
        let to = |s: &Shape, f| fit(s, f, 2.0).1;
        assert_eq!(to(&shape(1920, 1080, false), (3840, 2160)), Placed { x: 0, y: 0, w: 1920, h: 1080, scale: 0.5 });
        // A smaller one stays as it is, unless it is to grow.
        assert_eq!(to(&shape(800, 600, false), (400, 200)), Placed { x: 0, y: 0, w: 400, h: 200, scale: 1.0 });
        assert_eq!(to(&shape(800, 600, true), (400, 200)), Placed { x: 0, y: 100, w: 800, h: 400, scale: 2.0 });
        let part = Shape { part: CGRect::new(10.0, 20.0, 100.0, 50.0), ..shape(200, 100, false) };
        assert_eq!(fit(&part, (3840, 2160), 2.0).0, (20, 40, 200, 100));
        // What is asked for beyond the edge is cut.
        let part = Shape { part: CGRect::new(1900.0, 0.0, 100.0, 50.0), ..shape(200, 100, false) };
        assert_eq!(fit(&part, (3840, 2160), 2.0).0, (3800, 0, 40, 100));
    }
}
