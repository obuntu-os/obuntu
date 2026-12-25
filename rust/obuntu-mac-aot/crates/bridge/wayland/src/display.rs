//! The displays the compositor has: position, size, scale, refresh rate and name.

use crate::wire::*;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// One display. Positions and sizes are in points, the units windows are measured in.
#[derive(Debug, Clone, PartialEq)]
pub struct Display {
    /// 1 for the main display, which is first in [`displays`].
    pub id: u32,
    pub name: String,
    pub description: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub pixel_width: u32,
    pub pixel_height: u32,
    pub refresh_hz: f64,
    /// Physical size in millimetres; 0 when unknown.
    pub mm: (u32, u32),
}

impl Display {
    /// How many pixels apps draw per point. Macs have whole scales only: a display between
    /// two is drawn at the larger and scaled down by the compositor.
    pub fn backing_scale(&self) -> u32 {
        let exact = self.pixel_width as f64 / self.width.max(1) as f64;
        ((exact - 0.05).ceil() as u32).clamp(1, 4)
    }

    pub fn is_built_in(&self) -> bool {
        ["eDP", "LVDS", "DSI"].iter().any(|p| self.name.starts_with(p))
    }
}

const WL_OUTPUT_EV_GEOMETRY: u16 = 0;
const WL_OUTPUT_EV_MODE: u16 = 1;
const WL_OUTPUT_EV_SCALE: u16 = 3;
const WL_OUTPUT_EV_NAME: u16 = 4;
const WL_OUTPUT_EV_DESCRIPTION: u16 = 5;
const XDG_OUTPUT_MANAGER_GET_XDG_OUTPUT: u16 = 1;
const XDG_OUTPUT_EV_LOGICAL_POSITION: u16 = 0;
const XDG_OUTPUT_EV_LOGICAL_SIZE: u16 = 1;
const XDG_OUTPUT_EV_NAME: u16 = 3;
const XDG_OUTPUT_EV_DESCRIPTION: u16 = 4;
const MODE_CURRENT: u32 = 1;

#[derive(Default)]
struct Output {
    id: u32,
    xdg: u32,
    position: (i32, i32),
    pixels: (u32, u32),
    refresh: f64,
    mm: (u32, u32),
    turned: bool,
    scale: u32,
    logical: Option<(u32, u32)>,
    name: String,
    description: String,
}

/// The displays, main first. Without a compositor (tests and off-screen runs) there is one
/// 1920 by 1080 display, at the scale `OBUNTU_SCALE` gives.
pub fn displays() -> Vec<Display> {
    static CACHE: Mutex<Option<(Instant, Vec<Display>)>> = Mutex::new(None);
    let mut cache = CACHE.lock().unwrap();
    if let Some((at, list)) = &*cache {
        if at.elapsed() < Duration::from_secs(5) {
            return list.clone();
        }
    }
    let previous = cache.take().map(|(_, l)| l);
    let list = if std::env::var_os("WAYLAND_DISPLAY").is_some() { query().ok().filter(|l| !l.is_empty()).or(previous) } else { None };
    let list = list.unwrap_or_else(|| vec![virtual_display()]);
    *cache = Some((Instant::now(), list.clone()));
    list
}

pub fn main_display() -> Display {
    displays().swap_remove(0)
}

/// The scale windows draw at: the sharpest display's, so moving between displays never
/// blurs them.
pub fn window_scale() -> u32 {
    displays().iter().map(Display::backing_scale).max().unwrap_or(1)
}

fn virtual_display() -> Display {
    let scale = std::env::var("OBUNTU_SCALE").ok().and_then(|s| s.parse::<u32>().ok()).unwrap_or(1).clamp(1, 4);
    Display {
        id: 1,
        name: "Virtual-1".into(),
        description: "Virtual display".into(),
        x: 0,
        y: 0,
        width: 1920,
        height: 1080,
        pixel_width: 1920 * scale,
        pixel_height: 1080 * scale,
        refresh_hz: 60.0,
        mm: (0, 0),
    }
}

fn query() -> Result<Vec<Display>, String> {
    let path = crate::window::NativeWaylandWindow::socket_path()?;
    let stream = UnixStream::connect(&path).map_err(|e| format!("wayland connect: {e}"))?;
    let send = |enc: WireEncoder| {
        let (bytes, fd) = enc.finish();
        send_wire(stream.as_raw_fd(), &bytes, fd).map_err(|e| format!("wayland send: {e}"))
    };
    let (registry, mut next) = (2u32, 3u32);
    let mut take = || {
        next += 1;
        next - 1
    };
    let mut reg = WireEncoder::new(WL_DISPLAY_ID, WL_DISPLAY_GET_REGISTRY);
    reg.push_u32(registry);
    send(reg)?;
    let mut outputs: Vec<Output> = Vec::new();
    let mut manager = 0;
    let mut buf = Vec::new();
    // First what there is, then what is known about each.
    for round in 0..2 {
        if round == 1 && manager != 0 {
            for o in &mut outputs {
                o.xdg = take();
                let mut get = WireEncoder::new(manager, XDG_OUTPUT_MANAGER_GET_XDG_OUTPUT);
                get.push_u32(o.xdg).push_u32(o.id);
                send(get)?;
            }
        }
        let callback = take();
        let mut sync = WireEncoder::new(WL_DISPLAY_ID, WL_DISPLAY_SYNC);
        sync.push_u32(callback);
        send(sync)?;
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut done = false;
        while !done {
            if Instant::now() > deadline {
                return Err("the compositor did not answer".into());
            }
            if !poll_readable(stream.as_raw_fd(), 200).unwrap_or(false) {
                continue;
            }
            if recv_wire(stream.as_raw_fd(), &mut buf).map_err(|e| format!("wayland recv: {e}"))? == 0 {
                return Err("wayland connection closed".into());
            }
            for msg in WireMessage::parse_stream(&mut buf) {
                let mut r = msg.reader();
                if msg.object_id == callback && msg.opcode == WL_CALLBACK_EV_DONE {
                    done = true;
                } else if msg.object_id == registry && msg.opcode == WL_REGISTRY_EV_GLOBAL {
                    let (Some(name), Some(iface), Some(version)) = (r.read_u32(), r.read_string(), r.read_u32()) else { continue };
                    let most = match iface.as_str() {
                        "wl_output" => 4,
                        "zxdg_output_manager_v1" => 3,
                        _ => continue,
                    };
                    let id = take();
                    let mut bind = WireEncoder::new(registry, WL_REGISTRY_BIND);
                    bind.push_u32(name).push_string(&iface).push_u32(version.min(most)).push_u32(id);
                    send(bind)?;
                    if most == 4 {
                        outputs.push(Output { id, scale: 1, ..Default::default() });
                    } else {
                        manager = id;
                    }
                } else if let Some(o) = outputs.iter_mut().find(|o| o.id == msg.object_id) {
                    match msg.opcode {
                        WL_OUTPUT_EV_GEOMETRY => {
                            let v: Vec<i32> = (0..5).map(|_| r.read_i32().unwrap_or(0)).collect();
                            o.position = (v[0], v[1]);
                            o.mm = (v[2].max(0) as u32, v[3].max(0) as u32);
                            let (make, model) = (r.read_string().unwrap_or_default(), r.read_string().unwrap_or_default());
                            if o.description.is_empty() {
                                o.description = format!("{make} {model}").trim().to_string();
                            }
                            // Turned a quarter either way, width and height trade places.
                            o.turned = r.read_i32().unwrap_or(0) & 1 != 0;
                        }
                        WL_OUTPUT_EV_MODE => {
                            let v: Vec<u32> = (0..4).map(|_| r.read_u32().unwrap_or(0)).collect();
                            if v[0] & MODE_CURRENT != 0 {
                                o.pixels = (v[1], v[2]);
                                o.refresh = v[3] as f64 / 1000.0;
                            }
                        }
                        WL_OUTPUT_EV_SCALE => o.scale = r.read_u32().unwrap_or(1).max(1),
                        WL_OUTPUT_EV_NAME => o.name = r.read_string().unwrap_or_default(),
                        WL_OUTPUT_EV_DESCRIPTION => o.description = r.read_string().unwrap_or_default(),
                        _ => {}
                    }
                } else if let Some(o) = outputs.iter_mut().find(|o| o.xdg != 0 && o.xdg == msg.object_id) {
                    match msg.opcode {
                        XDG_OUTPUT_EV_LOGICAL_POSITION => o.position = (r.read_i32().unwrap_or(0), r.read_i32().unwrap_or(0)),
                        XDG_OUTPUT_EV_LOGICAL_SIZE => o.logical = Some((r.read_u32().unwrap_or(0), r.read_u32().unwrap_or(0))),
                        XDG_OUTPUT_EV_NAME if o.name.is_empty() => o.name = r.read_string().unwrap_or_default(),
                        XDG_OUTPUT_EV_DESCRIPTION if o.description.is_empty() => o.description = r.read_string().unwrap_or_default(),
                        _ => {}
                    }
                }
            }
        }
    }
    outputs.retain(|o| o.pixels.0 > 0 && o.pixels.1 > 0);
    // Wayland has no main display; the one at the origin is it, as on a Mac.
    outputs.sort_by_key(|o| (o.position != (0, 0), o.position));
    Ok(outputs.into_iter().enumerate().map(|(i, o)| o.into_display(i as u32 + 1)).collect())
}

impl Output {
    fn into_display(self, id: u32) -> Display {
        let turn = |(w, h): (u32, u32)| if self.turned { (h, w) } else { (w, h) };
        let pixels = turn(self.pixels);
        let size = self.logical.filter(|l| l.0 > 0 && l.1 > 0).unwrap_or((pixels.0 / self.scale, pixels.1 / self.scale));
        Display {
            id,
            x: self.position.0,
            y: self.position.1,
            width: size.0,
            height: size.1,
            pixel_width: pixels.0,
            pixel_height: pixels.1,
            refresh_hz: if self.refresh > 0.0 { self.refresh } else { 60.0 },
            mm: turn(self.mm),
            name: self.name,
            description: self.description,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fractional_displays_draw_at_the_next_whole_scale() {
        let at = |pixels: u32, points: u32| Display { pixel_width: pixels, width: points, ..virtual_display() }.backing_scale();
        assert_eq!(at(1920, 1920), 1);
        assert_eq!(at(1920, 1536), 2);
        assert_eq!(at(3840, 1920), 2);
        assert_eq!(at(3840, 1707), 3);
    }

    #[test]
    fn a_turned_display_is_taller_than_wide() {
        let d = Output { pixels: (3840, 2160), turned: true, scale: 2, ..Default::default() }.into_display(1);
        assert_eq!((d.width, d.height, d.pixel_width, d.pixel_height), (1080, 1920, 2160, 3840));
        assert_eq!(d.backing_scale(), 2);
    }

    /// With a compositor running, what it says is what apps see.
    #[test]
    fn displays_come_from_the_compositor() {
        if std::env::var_os("WAYLAND_DISPLAY").is_none() {
            return;
        }
        let Ok(found) = query() else { return };
        assert!(!found.is_empty());
        for d in &found {
            assert!(d.width > 0 && d.pixel_width >= d.width && !d.name.is_empty(), "{d:?}");
        }
    }
}
