use crate::runtime::{hypr_cursor_pos, is_regular_file, runtime_dir};
use std::collections::{HashMap, HashSet};
use std::env;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

const WL_DISPLAY_ID: u32 = 1;
const WL_DISPLAY_SYNC: u16 = 0;
const WL_DISPLAY_GET_REGISTRY: u16 = 1;
const WL_DISPLAY_ERROR_EV: u16 = 0;

const WL_REGISTRY_BIND: u16 = 0;
const WL_REGISTRY_GLOBAL_EV: u16 = 0;
const WL_CALLBACK_DONE_EV: u16 = 0;

const ZWLR_MGR_CREATE_VIRTUAL_POINTER: u16 = 0;
const ZWLR_MGR_DESTROY: u16 = 1;

const ZWLR_VP_MOTION_ABSOLUTE: u16 = 1;
const ZWLR_VP_BUTTON: u16 = 2;
const ZWLR_VP_FRAME: u16 = 4;
const ZWLR_VP_AXIS_SOURCE: u16 = 5;
const ZWLR_VP_AXIS_STOP: u16 = 6;
const ZWLR_VP_AXIS_DISCRETE: u16 = 7;
const ZWLR_VP_DESTROY: u16 = 8;

const STATE_RELEASED: u32 = 0;
const STATE_PRESSED: u32 = 1;

pub fn btn_code(name: &str) -> u32 {
    match name {
        "right" => 0x111,
        "middle" => 0x112,
        _ => 0x110,
    }
}

pub fn wl_str(s: &str) -> Vec<u8> {
    let raw = s.as_bytes();
    let len_with_nul = (raw.len() + 1) as u32;
    let pad = (4 - ((raw.len() + 1) % 4)) % 4;
    let mut out = Vec::with_capacity(4 + raw.len() + 1 + pad);
    out.extend_from_slice(&len_with_nul.to_ne_bytes());
    out.extend_from_slice(raw);
    out.push(0);
    out.resize(out.len() + pad, 0);
    out
}

pub fn wl_msg(obj_id: u32, opcode: u16, payload: &[u8]) -> Vec<u8> {
    let size = (8 + payload.len()) as u32;
    let size_op = (size << 16) | u32::from(opcode);
    let mut out = Vec::with_capacity(size as usize);
    out.extend_from_slice(&obj_id.to_ne_bytes());
    out.extend_from_slice(&size_op.to_ne_bytes());
    out.extend_from_slice(payload);
    out
}

pub fn wl_fixed(val: f64) -> i32 {
    (val * 256.0).round() as i32
}

pub fn wayland_socket_path() -> Option<PathBuf> {
    let disp = env::var("WAYLAND_DISPLAY").ok()?;
    let disp = disp.trim();
    if disp.is_empty() {
        return None;
    }
    let p = PathBuf::from(disp);
    if p.is_absolute() {
        return p.exists().then_some(p);
    }
    let xdg = env::var("XDG_RUNTIME_DIR").ok()?;
    let full = PathBuf::from(xdg.trim()).join(disp);
    full.exists().then_some(full)
}

pub struct WaylandVirtualPointer {
    stream: Option<UnixStream>,
    buf: Vec<u8>,
    next_id: u32,
    registry_id: u32,
    mgr_id: Option<u32>,
    vp_id: Option<u32>,
    held_buttons: HashSet<u32>,
    timeout: Duration,
}

impl WaylandVirtualPointer {
    pub fn connect(timeout: Duration) -> Result<Self, String> {
        let sock_path = wayland_socket_path().ok_or_else(|| "WAYLAND_DISPLAY socket not found".to_string())?;
        let stream = UnixStream::connect(&sock_path).map_err(|e| format!("connect wayland failed: {e}"))?;
        let _ = stream.set_read_timeout(Some(timeout));
        let _ = stream.set_write_timeout(Some(timeout));

        let mut this = Self {
            stream: Some(stream),
            buf: Vec::with_capacity(4096),
            next_id: 2,
            registry_id: 0,
            mgr_id: None,
            vp_id: None,
            held_buttons: HashSet::new(),
            timeout,
        };

        this.registry_id = this.alloc_id();
        let cb1 = this.alloc_id();
        let mut init = Vec::new();
        init.extend_from_slice(&wl_msg(WL_DISPLAY_ID, WL_DISPLAY_GET_REGISTRY, &this.registry_id.to_ne_bytes()));
        init.extend_from_slice(&wl_msg(WL_DISPLAY_ID, WL_DISPLAY_SYNC, &cb1.to_ne_bytes()));
        this.send(&init)?;

        let mut globals = HashMap::new();
        this.read_until_callback(cb1, Some(&mut globals))?;
        let &(g_name, g_ver) = globals
            .get("zwlr_virtual_pointer_manager_v1")
            .ok_or_else(|| "compositor does not advertise zwlr_virtual_pointer_manager_v1".to_string())?;

        let mgr_id = this.alloc_id();
        let vp_id = this.alloc_id();
        let cb2 = this.alloc_id();
        this.mgr_id = Some(mgr_id);
        this.vp_id = Some(vp_id);

        let mut bind_payload = Vec::new();
        bind_payload.extend_from_slice(&g_name.to_ne_bytes());
        bind_payload.extend_from_slice(&wl_str("zwlr_virtual_pointer_manager_v1"));
        bind_payload.extend_from_slice(&g_ver.min(2).to_ne_bytes());
        bind_payload.extend_from_slice(&mgr_id.to_ne_bytes());

        let mut create_payload = Vec::with_capacity(8);
        create_payload.extend_from_slice(&0u32.to_ne_bytes()); // seat = NULL
        create_payload.extend_from_slice(&vp_id.to_ne_bytes());

        let mut setup = Vec::new();
        setup.extend_from_slice(&wl_msg(this.registry_id, WL_REGISTRY_BIND, &bind_payload));
        setup.extend_from_slice(&wl_msg(mgr_id, ZWLR_MGR_CREATE_VIRTUAL_POINTER, &create_payload));
        setup.extend_from_slice(&wl_msg(WL_DISPLAY_ID, WL_DISPLAY_SYNC, &cb2.to_ne_bytes()));
        this.send(&setup)?;
        this.read_until_callback(cb2, None)?;
        Ok(this)
    }

    fn alloc_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// Event time: the system's monotonic clock, like a real mouse. Never relative to this connection: each click
    /// opens a new one, so every click would claim to come milliseconds after the last, and GTK menus then ignore it
    /// as part of the click that opened them.
    fn now_ms(&self) -> u32 {
        let t = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
        (t.tv_sec as u64 * 1000 + t.tv_nsec as u64 / 1_000_000) as u32
    }

    fn send(&mut self, data: &[u8]) -> Result<(), String> {
        let s = self.stream.as_mut().ok_or_else(|| "pointer socket closed".to_string())?;
        s.write_all(data).map_err(|e| format!("wayland write error: {e}"))
    }

    fn read_until_callback(
        &mut self,
        cb_id: u32,
        mut globals: Option<&mut HashMap<String, (u32, u32)>>,
    ) -> Result<(), String> {
        let deadline = Instant::now() + self.timeout;
        let mut tmp = [0u8; 4096];
        loop {
            while self.buf.len() >= 8 {
                let obj_id = u32::from_ne_bytes(self.buf[0..4].try_into().unwrap());
                let size_op = u32::from_ne_bytes(self.buf[4..8].try_into().unwrap());
                let size = (size_op >> 16) as usize;
                let opcode = (size_op & 0xFFFF) as u16;
                if size < 8 {
                    return Err("malformed wayland message header".into());
                }
                if self.buf.len() < size {
                    break;
                }
                let payload: Vec<u8> = self.buf[8..size].to_vec();
                self.buf.drain(..size);

                if obj_id == WL_DISPLAY_ID && opcode == WL_DISPLAY_ERROR_EV && payload.len() >= 12 {
                    let err_obj = u32::from_ne_bytes(payload[0..4].try_into().unwrap());
                    let err_code = u32::from_ne_bytes(payload[4..8].try_into().unwrap());
                    let slen = u32::from_ne_bytes(payload[8..12].try_into().unwrap()) as usize;
                    let end = (12 + slen.saturating_sub(1)).min(payload.len());
                    let msg = String::from_utf8_lossy(&payload[12..end]);
                    return Err(format!("wayland error obj={err_obj} code={err_code}: {msg}"));
                }

                if obj_id == self.registry_id && opcode == WL_REGISTRY_GLOBAL_EV && payload.len() >= 12 {
                    if let Some(ref mut gmap) = globals {
                        let g_name = u32::from_ne_bytes(payload[0..4].try_into().unwrap());
                        let slen = u32::from_ne_bytes(payload[4..8].try_into().unwrap()) as usize;
                        let end = (8 + slen.saturating_sub(1)).min(payload.len());
                        let iface = String::from_utf8_lossy(&payload[8..end]).into_owned();
                        let off = 8 + ((slen + 3) & !3);
                        if off + 4 <= payload.len() {
                            let g_ver = u32::from_ne_bytes(payload[off..off + 4].try_into().unwrap());
                            gmap.insert(iface, (g_name, g_ver));
                        }
                    }
                }

                if obj_id == cb_id && opcode == WL_CALLBACK_DONE_EV {
                    return Ok(());
                }
            }

            let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                return Err("timed out waiting for wayland roundtrip".into());
            };
            let s = self.stream.as_mut().ok_or_else(|| "pointer socket closed".to_string())?;
            let _ = s.set_read_timeout(Some(rem.max(Duration::from_millis(10))));
            let n = match s.read(&mut tmp) {
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(format!("wayland read error: {e}")),
            };
            if n == 0 {
                return Err("wayland compositor closed connection".into());
            }
            self.buf.extend_from_slice(&tmp[..n]);
        }
    }

    pub fn roundtrip(&mut self) -> Result<(), String> {
        let cb = self.alloc_id();
        let msg = wl_msg(WL_DISPLAY_ID, WL_DISPLAY_SYNC, &cb.to_ne_bytes());
        self.send(&msg)?;
        self.read_until_callback(cb, None)
    }

    pub fn button(&mut self, btn: &str, pressed: bool) -> Result<(), String> {
        let vp = self.vp_id.ok_or_else(|| "virtual pointer missing".to_string())?;
        let code = btn_code(btn);
        let state = if pressed { STATE_PRESSED } else { STATE_RELEASED };
        let mut p = Vec::with_capacity(12);
        p.extend_from_slice(&self.now_ms().to_ne_bytes());
        p.extend_from_slice(&code.to_ne_bytes());
        p.extend_from_slice(&state.to_ne_bytes());
        let mut out = wl_msg(vp, ZWLR_VP_BUTTON, &p);
        out.extend_from_slice(&wl_msg(vp, ZWLR_VP_FRAME, &[]));
        self.send(&out)?;
        if pressed {
            self.held_buttons.insert(code);
        } else {
            self.held_buttons.remove(&code);
        }
        Ok(())
    }

    pub fn motion_absolute(&mut self, x: i32, y: i32, x_extent: i32, y_extent: i32) -> Result<(), String> {
        let vp = self.vp_id.ok_or_else(|| "virtual pointer missing".to_string())?;
        let xe = x_extent.max(1) as u32;
        let ye = y_extent.max(1) as u32;
        let ax = x.clamp(0, xe as i32) as u32;
        let ay = y.clamp(0, ye as i32) as u32;
        let mut p = Vec::with_capacity(20);
        p.extend_from_slice(&self.now_ms().to_ne_bytes());
        p.extend_from_slice(&ax.to_ne_bytes());
        p.extend_from_slice(&ay.to_ne_bytes());
        p.extend_from_slice(&xe.to_ne_bytes());
        p.extend_from_slice(&ye.to_ne_bytes());
        let mut out = wl_msg(vp, ZWLR_VP_MOTION_ABSOLUTE, &p);
        out.extend_from_slice(&wl_msg(vp, ZWLR_VP_FRAME, &[]));
        self.send(&out)
    }

    pub fn scroll(&mut self, dy_steps: i32, dx_steps: i32) -> Result<(), String> {
        let vp = self.vp_id.ok_or_else(|| "virtual pointer missing".to_string())?;
        let t = self.now_ms();
        let mut out = wl_msg(vp, ZWLR_VP_AXIS_SOURCE, &0u32.to_ne_bytes());
        if dy_steps != 0 {
            let mut p = Vec::with_capacity(16);
            p.extend_from_slice(&t.to_ne_bytes());
            p.extend_from_slice(&0u32.to_ne_bytes());
            p.extend_from_slice(&wl_fixed((dy_steps as f64) * 15.0).to_ne_bytes());
            p.extend_from_slice(&dy_steps.to_ne_bytes());
            out.extend_from_slice(&wl_msg(vp, ZWLR_VP_AXIS_DISCRETE, &p));
            let mut st = Vec::with_capacity(8);
            st.extend_from_slice(&t.to_ne_bytes());
            st.extend_from_slice(&0u32.to_ne_bytes());
            out.extend_from_slice(&wl_msg(vp, ZWLR_VP_AXIS_STOP, &st));
        }
        if dx_steps != 0 {
            let mut p = Vec::with_capacity(16);
            p.extend_from_slice(&t.to_ne_bytes());
            p.extend_from_slice(&1u32.to_ne_bytes());
            p.extend_from_slice(&wl_fixed((dx_steps as f64) * 15.0).to_ne_bytes());
            p.extend_from_slice(&dx_steps.to_ne_bytes());
            out.extend_from_slice(&wl_msg(vp, ZWLR_VP_AXIS_DISCRETE, &p));
            let mut st = Vec::with_capacity(8);
            st.extend_from_slice(&t.to_ne_bytes());
            st.extend_from_slice(&1u32.to_ne_bytes());
            out.extend_from_slice(&wl_msg(vp, ZWLR_VP_AXIS_STOP, &st));
        }
        out.extend_from_slice(&wl_msg(vp, ZWLR_VP_FRAME, &[]));
        self.send(&out)?;
        self.roundtrip()
    }

    pub fn release_all(&mut self) {
        let Some(vp) = self.vp_id else { return };
        if self.held_buttons.is_empty() || self.stream.is_none() {
            return;
        }
        let t = self.now_ms();
        let mut out = Vec::new();
        for &code in &self.held_buttons {
            let mut p = Vec::with_capacity(12);
            p.extend_from_slice(&t.to_ne_bytes());
            p.extend_from_slice(&code.to_ne_bytes());
            p.extend_from_slice(&STATE_RELEASED.to_ne_bytes());
            out.extend_from_slice(&wl_msg(vp, ZWLR_VP_BUTTON, &p));
        }
        out.extend_from_slice(&wl_msg(vp, ZWLR_VP_FRAME, &[]));
        let _ = self.send(&out);
        self.held_buttons.clear();
        let _ = self.roundtrip();
    }
}

impl Drop for WaylandVirtualPointer {
    fn drop(&mut self) {
        self.release_all();
        if self.stream.is_some() {
            let mut bye = Vec::new();
            if let Some(vp) = self.vp_id {
                bye.extend_from_slice(&wl_msg(vp, ZWLR_VP_DESTROY, &[]));
            }
            if let Some(mgr) = self.mgr_id {
                bye.extend_from_slice(&wl_msg(mgr, ZWLR_MGR_DESTROY, &[]));
            }
            if !bye.is_empty() {
                let _ = self.send(&bye);
            }
        }
        self.stream = None;
    }
}

pub fn run_click(button: &str, count: u32) -> Result<(), String> {
    let mut vp = WaylandVirtualPointer::connect(Duration::from_millis(1200))?;
    let abort_path = runtime_dir(false).map(|d| d.join("abort"));
    let clicks = count.clamp(1, 3);
    for i in 0..clicks {
        if let Some(ref ap) = abort_path {
            if is_regular_file(ap) {
                return Err("aborted during click".into());
            }
        }
        vp.button(button, true)?;
        thread::sleep(Duration::from_millis(20));
        vp.button(button, false)?;
        vp.roundtrip()?;
        if i + 1 < clicks {
            thread::sleep(Duration::from_millis(70));
        }
    }
    Ok(())
}

pub fn run_drag(
    from: (i32, i32),
    to: (i32, i32),
    extent: (i32, i32, i32, i32),
    button: &str,
    duration_ms: u64,
    watch_takeover: bool,
    threshold_px: f64,
) -> Result<(), String> {
    let (sx, sy) = from;
    let (ex, ey) = to;
    let (gx0, gy0, gw, gh) = extent;
    let mut vp = WaylandVirtualPointer::connect(Duration::from_millis(1500))?;
    let abort_path = runtime_dir(false).map(|d| d.join("abort"));

    let span = (ex as i64 - sx as i64).abs().max((ey as i64 - sy as i64).abs());
    let steps = ((span / 25) + 10).clamp(10, 32) as usize;
    let step_ms = ((duration_ms.clamp(80, 2000)) / (steps as u64)).clamp(8, 40);

    vp.button(button, true)?;
    vp.roundtrip()?;
    thread::sleep(Duration::from_millis(50));

    let mut last_x = sx;
    let mut last_y = sy;
    let thresh = if threshold_px.is_finite() {
        threshold_px.max(16.0)
    } else {
        16.0
    };

    for i in 1..=steps {
        if let Some(ref ap) = abort_path {
            if is_regular_file(ap) {
                return Err("aborted during drag (mouse button safely released)".into());
            }
        }
        if watch_takeover {
            if let Some((cx, cy)) = hypr_cursor_pos() {
                let dist = (((cx as f64 - last_x as f64).powi(2)) + ((cy as f64 - last_y as f64).powi(2))).sqrt();
                if dist >= thresh {
                    return Err(format!("Physical mouse takeover during drag ({}px moved)", dist as i32));
                }
            }
        }
        let t = (i as f64) / (steps as f64);
        let e = t * t * (3.0 - 2.0 * t);
        let ix = (sx as f64 + ((ex as f64 - sx as f64) * e)).round() as i32;
        let iy = (sy as f64 + ((ey as f64 - sy as f64) * e)).round() as i32;
        vp.motion_absolute(ix - gx0, iy - gy0, gw, gh)?;
        last_x = ix;
        last_y = iy;
        thread::sleep(Duration::from_millis(step_ms));
    }

    // Final abort & takeover check after last glide sleep before releasing button
    if let Some(ref ap) = abort_path {
        if is_regular_file(ap) {
            return Err("aborted during drag (mouse button safely released)".into());
        }
    }
    if watch_takeover {
        if let Some((cx, cy)) = hypr_cursor_pos() {
            let dist = (((cx as f64 - last_x as f64).powi(2)) + ((cy as f64 - last_y as f64).powi(2))).sqrt();
            if dist >= thresh {
                return Err(format!("Physical mouse takeover during drag ({}px moved)", dist as i32));
            }
        }
    }

    vp.button(button, false)?;
    vp.roundtrip()?;
    Ok(())
}
