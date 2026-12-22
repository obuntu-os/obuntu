//! `org.freedesktop.portal.ScreenCast` client + PipeWire video stream (plus headless off-screen
//! test source so unit tests never pop up portal dialogs or screenshot the user's real desktop).
//!
//! On Obuntu's Hyprland desktop, `SelectSources` / `Start` on `org.freedesktop.portal.ScreenCast`
//! delegates to `xdg-desktop-portal-hyprland`, which launches `/usr/local/bin/obuntu-share-picker`.

#![allow(dead_code)]

use crate::frameworks::audio::ff::pix;
use crate::frameworks::audio::{pod, pw};
use crate::frameworks::mediaplayer::dbus::{self, Conn, Msg, R, V};
use crate::frameworks::videotoolbox::codec::{plane_dims, Frame};
use std::ffi::c_int;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

extern "C" {
    fn close(fd: c_int) -> c_int;
    fn getpid() -> c_int;
}

pub const SOURCE_MONITOR: u32 = 1;
pub const SOURCE_WINDOW: u32 = 2;

const PORTAL_DEST: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const IFACE_SCREENCAST: &str = "org.freedesktop.portal.ScreenCast";
const IFACE_REQUEST: &str = "org.freedesktop.portal.Request";
const IFACE_SESSION: &str = "org.freedesktop.portal.Session";

static PORTAL_BUS_OVERRIDE: Mutex<Option<String>> = Mutex::new(None);
static NEXT_TOK: AtomicU64 = AtomicU64::new(1);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Override the D-Bus address used by the portal client (used by private `dbus-daemon` tests).
pub fn set_portal_bus_for_test(addr: Option<String>) {
    *lock(&PORTAL_BUS_OVERRIDE) = addr;
}

pub fn portal_bus_address() -> Option<String> {
    if let Some(a) = lock(&PORTAL_BUS_OVERRIDE).clone() {
        return Some(a);
    }
    std::env::var("OBUNTU_MAC_PORTAL_BUS").ok().filter(|s| !s.is_empty())
}

pub fn is_headless() -> bool {
    if portal_bus_address().is_some() {
        return false;
    }
    if cfg!(test) {
        return true;
    }
    std::env::var("OBUNTU_MAC_OFFSCREEN").as_deref() == Ok("1")
        || std::env::var("OBUNTU_MAC_SCREENCAPTURE").as_deref() == Ok("test")
}

fn next_token(prefix: &str) -> String {
    let n = NEXT_TOK.fetch_add(1, Ordering::Relaxed);
    let pid = unsafe { getpid() }.unsigned_abs();
    format!("obuntu_{prefix}_{pid}_{n}")
}

#[derive(Clone, Debug)]
struct PortalResponse {
    path: String,
    code: u32,
    results: Vec<(String, R)>,
}

pub struct PortalSession {
    conn: Box<Conn>,
    pub session_handle: String,
    pub node_id: u32,
    pub size: Option<(u32, u32)>,
    pw_fd: Option<i32>,
}

impl PortalSession {
    pub fn take_fd(&mut self) -> Option<i32> {
        self.pw_fd.take()
    }

    /// Run the full `org.freedesktop.portal.ScreenCast` handshake:
    /// `CreateSession` -> `SelectSources` -> `Start` -> `OpenPipeWireRemote`.
    pub fn negotiate(source_types: u32, show_cursor: bool) -> Result<Self, String> {
        let addr = portal_bus_address();
        if addr.is_none() && is_headless() {
            return Err("ScreenCast portal disabled in offscreen/test mode".into());
        }
        let conn = Conn::open(addr.as_deref())?;
        let responses: Arc<Mutex<Vec<PortalResponse>>> = Arc::new(Mutex::new(Vec::new()));
        let r_clone = responses.clone();

        conn.set_handler(Box::new(move |_c: &Conn, msg: &Msg| -> bool {
            if msg.kind() == dbus::TYPE_SIGNAL
                && msg.interface() == IFACE_REQUEST
                && msg.member() == "Response"
            {
                let args = msg.args();
                let code = match args.first() {
                    Some(R::U32(c)) => *c,
                    _ => 2,
                };
                let results = match args.get(1) {
                    Some(R::Dict(d)) => d.clone(),
                    _ => Vec::new(),
                };
                lock(&r_clone).push(PortalResponse {
                    path: msg.path(),
                    code,
                    results,
                });
                return true;
            }
            false
        }));
        conn.add_match("type='signal',interface='org.freedesktop.portal.Request',member='Response'");

        let wait_response = |req_path: &str, token: &str, timeout_ms: u64| -> Result<Vec<(String, R)>, String> {
            let deadline = Instant::now() + Duration::from_millis(timeout_ms);
            loop {
                {
                    let mut q = lock(&responses);
                    if let Some(pos) = q.iter().position(|r| {
                        (!req_path.is_empty() && r.path == req_path) || r.path.ends_with(token)
                    }) {
                        let hit = q.remove(pos);
                        return match hit.code {
                            0 => Ok(hit.results),
                            1 => Err("User cancelled screen share".into()),
                            c => Err(format!("Portal request failed with status {c}")),
                        };
                    }
                }
                if Instant::now() >= deadline {
                    return Err(format!("Timed out waiting for portal Response on {req_path}"));
                }
                if !conn.pump(25) {
                    return Err("D-Bus connection closed during portal handshake".into());
                }
            }
        };

        // 1. CreateSession
        let tok_create = next_token("req");
        let sess_tok = next_token("sess");
        let create_opts = V::Dict(vec![
            ("handle_token".into(), V::Str(tok_create.clone())),
            ("session_handle_token".into(), V::Str(sess_tok.clone())),
        ]);
        let create_ret = conn.call(PORTAL_DEST, PORTAL_PATH, IFACE_SCREENCAST, "CreateSession", &[create_opts], 5000)?;
        let req1 = extract_obj_or_str(create_ret.first());
        let res1 = wait_response(&req1, &tok_create, 15_000)?;
        let session_handle = res1
            .iter()
            .find(|(k, _)| k == "session_handle")
            .and_then(|(_, v)| obj_or_str(v))
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Portal CreateSession did not return session_handle".to_string())?;

        // 2. SelectSources
        let tok_sel = next_token("sel");
        let cursor_mode: u32 = if show_cursor { 2 } else { 1 };
        let types_mask = if source_types == 0 { SOURCE_MONITOR | SOURCE_WINDOW } else { source_types };
        let sel_opts = V::Dict(vec![
            ("handle_token".into(), V::Str(tok_sel.clone())),
            ("types".into(), V::U32(types_mask)),
            ("multiple".into(), V::Bool(false)),
            ("cursor_mode".into(), V::U32(cursor_mode)),
        ]);
        let sel_ret = conn.call(
            PORTAL_DEST,
            PORTAL_PATH,
            IFACE_SCREENCAST,
            "SelectSources",
            &[V::Obj(session_handle.clone()), sel_opts],
            5000,
        )?;
        let req2 = extract_obj_or_str(sel_ret.first());
        let _ = wait_response(&req2, &tok_sel, 60_000)?;

        // 3. Start (invokes Obuntu's picker on real desktop)
        let tok_start = next_token("start");
        let start_opts = V::Dict(vec![
            ("handle_token".into(), V::Str(tok_start.clone())),
        ]);
        let start_ret = conn.call(
            PORTAL_DEST,
            PORTAL_PATH,
            IFACE_SCREENCAST,
            "Start",
            &[V::Obj(session_handle.clone()), V::Str(String::new()), start_opts],
            5000,
        )?;
        let req3 = extract_obj_or_str(start_ret.first());
        let res3 = wait_response(&req3, &tok_start, 60_000)?;
        let (node_id, size) = parse_portal_streams(&res3).ok_or_else(|| "Portal Start returned no PipeWire streams".to_string())?;

        // 4. OpenPipeWireRemote -> unix fd
        let pw_ret = conn.call(
            PORTAL_DEST,
            PORTAL_PATH,
            IFACE_SCREENCAST,
            "OpenPipeWireRemote",
            &[V::Obj(session_handle.clone()), V::Dict(Vec::new())],
            5000,
        )?;
        let pw_fd = match pw_ret.first() {
            Some(R::Fd(fd)) if *fd >= 0 => *fd,
            _ => return Err("Portal OpenPipeWireRemote did not return a valid file descriptor".into()),
        };

        Ok(PortalSession {
            conn,
            session_handle,
            node_id,
            size,
            pw_fd: Some(pw_fd),
        })
    }
}

impl Drop for PortalSession {
    fn drop(&mut self) {
        if let Some(fd) = self.pw_fd.take() {
            if fd >= 0 {
                unsafe { close(fd) };
            }
        }
        if !self.session_handle.is_empty() {
            let _ = self.conn.call(PORTAL_DEST, &self.session_handle, IFACE_SESSION, "Close", &[], 500);
        }
    }
}

fn unvar(mut r: &R) -> &R {
    while let R::Variant(inner) = r {
        r = inner;
    }
    r
}

fn obj_or_str(r: &R) -> Option<String> {
    match unvar(r) {
        R::Obj(s) | R::Str(s) => Some(s.clone()),
        _ => None,
    }
}

fn extract_obj_or_str(r: Option<&R>) -> String {
    r.and_then(obj_or_str).unwrap_or_default()
}

fn parse_portal_streams(results: &[(String, R)]) -> Option<(u32, Option<(u32, u32)>)> {
    let (_, streams) = results.iter().find(|(k, _)| k == "streams")?;
    let R::Array(items) = unvar(streams) else { return None };
    let R::Struct(fields) = unvar(items.first()?) else { return None };
    let R::U32(node_id) = unvar(fields.first()?) else { return None };
    let mut size = None;
    if let Some(R::Dict(props)) = fields.get(1).map(unvar) {
        for (k, v) in props {
            if k == "size" {
                if let R::Struct(wh) = unvar(v) {
                    let w = match wh.first().map(unvar) {
                        Some(R::I32(x)) if *x > 0 => *x as u32,
                        Some(R::U32(x)) if *x > 0 => *x,
                        _ => 0,
                    };
                    let h = match wh.get(1).map(unvar) {
                        Some(R::I32(y)) if *y > 0 => *y as u32,
                        Some(R::U32(y)) if *y > 0 => *y,
                        _ => 0,
                    };
                    if w > 0 && h > 0 {
                        size = Some((w, h));
                    }
                }
            }
        }
    }
    Some((*node_id, size))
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

fn spa_video_to_frame(v: &pw::VideoFrame) -> Option<Frame> {
    let fmt = spa_to_pix(v.format)?;
    let (w, h) = (v.width as usize, v.height as usize);
    if w == 0 || h == 0 {
        return None;
    }
    let dims = plane_dims(fmt, w, h);
    if dims.is_empty() {
        return None;
    }
    let stride0 = if v.stride > 0 { v.stride as usize } else { dims[0].0 * dims[0].2 };
    let mut planes = Vec::with_capacity(dims.len());
    let mut strides = Vec::with_capacity(dims.len());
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

/// Deterministic off-screen BGRA frame generator used when `OBUNTU_MAC_OFFSCREEN=1` or in unit tests.
pub fn synthetic_frame(seq: u32, w: usize, h: usize, show_cursor: bool) -> Frame {
    let w = w.max(2);
    let h = h.max(2);
    let stride = w * 4;
    let mut bgra = vec![0u8; stride * h];
    let bar_x = ((seq as usize) * 7) % w;
    let cur_x = (w / 3 + ((seq as usize) * 5) % (w / 2).max(1)).min(w - 1);
    let cur_y = (h / 3 + ((seq as usize) * 3) % (h / 2).max(1)).min(h - 1);

    for y in 0..h {
        let gy = ((y * 200) / h.max(1)) as u8;
        for x in 0..w {
            let gx = ((x * 200) / w.max(1)) as u8;
            let off = y * stride + x * 4;
            let on_bar = x.abs_diff(bar_x) <= 2;
            let on_cursor = show_cursor && (x.abs_diff(cur_x) <= 3 && y.abs_diff(cur_y) <= 3);
            if on_cursor {
                bgra[off] = 255;
                bgra[off + 1] = 255;
                bgra[off + 2] = 255;
                bgra[off + 3] = 255;
            } else if on_bar {
                bgra[off] = 40;
                bgra[off + 1] = 220;
                bgra[off + 2] = 250;
                bgra[off + 3] = 255;
            } else {
                bgra[off] = 48u8.saturating_add(gx / 2); // B
                bgra[off + 1] = 32u8.saturating_add(gy / 2); // G
                bgra[off + 2] = 24u8.saturating_add(((seq & 0x3f) as u8) * 2); // R
                bgra[off + 3] = 255; // A
            }
        }
    }
    // Encode low byte of sequence number in pixel (0, 0) blue channel for deterministic frame checks.
    bgra[0] = (seq & 0xff) as u8;
    bgra[3] = 255;
    Frame {
        tag: seq as i64,
        w,
        h,
        fmt: pix::BGRA,
        planes: vec![bgra],
        strides: vec![stride],
        key: true,
    }
}

pub struct VideoCapture {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    _pw: Option<pw::PwStream>,
    _portal: Option<PortalSession>,
}

impl Drop for VideoCapture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        // Drop PipeWire stream before closing the portal session.
        let _ = self._pw.take();
        let _ = self._portal.take();
    }
}

pub fn start_video(
    source_types: u32,
    show_cursor: bool,
    want_w: u32,
    want_h: u32,
    fps: u32,
    mut cb: Box<dyn FnMut(Frame) + Send>,
) -> Result<VideoCapture, String> {
    let want_w = want_w.clamp(2, 8192);
    let want_h = want_h.clamp(2, 8192);
    let fps = fps.clamp(1, 240);

    if is_headless() {
        let stop = Arc::new(AtomicBool::new(false));
        let s2 = stop.clone();
        let handle = std::thread::Builder::new()
            .name("obuntu-screencast-offscreen".into())
            .spawn(move || {
                crate::frameworks::tsd::ensure();
                let period = Duration::from_secs_f64(1.0 / fps as f64);
                let mut next = Instant::now();
                let mut seq = 0u32;
                while !s2.load(Ordering::SeqCst) {
                    let frame = synthetic_frame(seq, want_w as usize, want_h as usize, show_cursor);
                    cb(frame);
                    seq = seq.wrapping_add(1);
                    next += period;
                    let now = Instant::now();
                    if next > now {
                        std::thread::sleep(next - now);
                    } else if now - next > period * 10 {
                        next = now;
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        return Ok(VideoCapture {
            stop,
            thread: Some(handle),
            _pw: None,
            _portal: None,
        });
    }

    let mut session = PortalSession::negotiate(source_types, show_cursor)?;
    let (pw_w, pw_h) = session.size.unwrap_or((want_w, want_h));
    let fd = session.take_fd();
    let node_id = session.node_id;
    let formats = [
        pod::VF_BGRA,
        pod::VF_BGRX,
        pod::VF_RGBA,
        pod::VF_RGBX,
        pod::VF_NV12,
        pod::VF_I420,
        pod::VF_YUY2,
    ];
    let io = pw::Io::Video(Box::new(move |vf: &pw::VideoFrame| {
        crate::frameworks::tsd::ensure();
        if let Some(frame) = spa_video_to_frame(vf) {
            cb(frame);
        }
    }));
    let stream = pw::PwStream::video(
        "obuntu-mac screencast",
        fd,
        node_id,
        &formats,
        (pw_w.max(2), pw_h.max(2), fps),
        8192,
        8192,
        io,
    )?;
    Ok(VideoCapture {
        stop: Arc::new(AtomicBool::new(false)),
        thread: None,
        _pw: Some(stream),
        _portal: Some(session),
    })
}
