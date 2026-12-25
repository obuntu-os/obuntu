//! Surfaces that belong to a window and go over it, such as menus (`xdg_popup`). They share
//! their window's connection and its pointer and keyboard.

use crate::shm::ShmBuffer;
use crate::window::{NativeWaylandWindow, WaylandEvent};
use crate::wire::*;
use std::time::{Duration, Instant};

const XDG_WM_BASE_CREATE_POSITIONER: u16 = 1;
const POSITIONER_DESTROY: u16 = 0;
const POSITIONER_SET_SIZE: u16 = 1;
const POSITIONER_SET_ANCHOR_RECT: u16 = 2;
const POSITIONER_SET_ANCHOR: u16 = 3;
const POSITIONER_SET_GRAVITY: u16 = 4;
const POSITIONER_SET_CONSTRAINT_ADJUSTMENT: u16 = 5;
const POSITIONER_SET_OFFSET: u16 = 6;
const XDG_SURFACE_GET_POPUP: u16 = 2;
const POPUP_DESTROY: u16 = 0;
const POPUP_GRAB: u16 = 1;
const POPUP_EV_CONFIGURE: u16 = 0;
const POPUP_EV_DONE: u16 = 1;
/// `xdg_positioner` anchors and gravities.
const TOP_LEFT: u32 = 5;
const TOP_RIGHT: u32 = 7;
const BOTTOM_RIGHT: u32 = 8;

pub(crate) struct Popup {
    surface: u32,
    xdg_surface: u32,
    popup: u32,
    pool: u32,
    buffer: u32,
    shm: Option<ShmBuffer>,
    scale: u32,
    configured: bool,
    /// Where it is, from the top left of its window, in points.
    at: (i32, i32),
    parent: Option<u32>,
    grabs: bool,
}

impl Popup {
    pub(crate) fn surface(&self) -> u32 {
        self.surface
    }
}

/// Where a popup goes.
#[derive(Clone, Copy, Debug)]
pub struct Place {
    /// What it belongs to, in points from the top left of the window, or of the popup that
    /// this one opens from.
    pub beside: (i32, i32, i32, i32),
    /// Moved by this from where it would be.
    pub offset: (i32, i32),
    /// Goes to the right of `beside`, or the left where there is no room, like a submenu.
    pub to_the_side: bool,
    pub size: (u32, u32),
    /// It takes the keys, and a click elsewhere ends it.
    pub grab: bool,
}

impl NativeWaylandWindow {
    fn request(&self, id: u32, op: u16, args: &[i32]) -> Result<(), String> {
        let mut e = WireEncoder::new(id, op);
        args.iter().for_each(|&a| {
            e.push_i32(a);
        });
        self.send(e)
    }

    /// Opens a popup and waits until the compositor has put it somewhere. Its number names it
    /// in the other calls and in events.
    pub fn open_popup(&mut self, parent: Option<u32>, place: Place) -> Result<(u32, (i32, i32)), String> {
        let positioner = self.alloc_id();
        self.request(self.ids.xdg_wm_base, XDG_WM_BASE_CREATE_POSITIONER, &[positioner as i32])?;
        let (x, y, w, h) = place.beside;
        let (anchor, gravity) = if place.to_the_side { (TOP_RIGHT, BOTTOM_RIGHT) } else { (TOP_LEFT, BOTTOM_RIGHT) };
        const SLIDE_X: i32 = 1;
        const SLIDE_Y: i32 = 2;
        const FLIP_X: i32 = 4;
        for (op, args) in [
            (POSITIONER_SET_SIZE, vec![place.size.0.max(1) as i32, place.size.1.max(1) as i32]),
            (POSITIONER_SET_ANCHOR_RECT, vec![x, y, w.max(1), h.max(1)]),
            (POSITIONER_SET_ANCHOR, vec![anchor as i32]),
            (POSITIONER_SET_GRAVITY, vec![gravity as i32]),
            (POSITIONER_SET_CONSTRAINT_ADJUSTMENT, vec![if place.to_the_side { FLIP_X | SLIDE_X | SLIDE_Y } else { SLIDE_X | SLIDE_Y }]),
            (POSITIONER_SET_OFFSET, vec![place.offset.0, place.offset.1]),
        ] {
            self.request(positioner, op, &args)?;
        }
        let (surface, xdg_surface, popup) = (self.alloc_id(), self.alloc_id(), self.alloc_id());
        self.request(self.ids.compositor, WL_COMPOSITOR_CREATE_SURFACE, &[surface as i32])?;
        self.request(self.ids.xdg_wm_base, XDG_WM_BASE_GET_XDG_SURFACE, &[xdg_surface as i32, surface as i32])?;
        let above = parent.and_then(|p| self.popups.iter().find(|o| o.surface == p)).map_or(self.ids.xdg_surface, |o| o.xdg_surface);
        self.request(xdg_surface, XDG_SURFACE_GET_POPUP, &[popup as i32, above as i32, positioner as i32])?;
        self.request(positioner, POSITIONER_DESTROY, &[])?;
        // With the press that opened it, the keys go to it and a click elsewhere ends it.
        // One that opens from another may only take them if that one has.
        let may = parent.and_then(|p| self.popups.iter().find(|o| o.surface == p)).is_none_or(|o| o.grabs);
        let serial = self.press_serial.filter(|_| self.ids.seat != 0 && place.grab && may);
        if let Some(serial) = serial {
            self.request(popup, POPUP_GRAB, &[self.ids.seat as i32, serial as i32])?;
        }
        self.request(surface, WL_SURFACE_COMMIT, &[])?;
        self.popups.push(Popup { surface, xdg_surface, popup, pool: 0, buffer: 0, shm: None, scale: 1, configured: false, at: (x, y), parent, grabs: serial.is_some() });
        let deadline = Instant::now() + Duration::from_millis(1000);
        while Instant::now() < deadline {
            let early = self.pump_events(50)?;
            let gone = early.iter().any(|e| matches!(e, WaylandEvent::PopupDone { popup } if *popup == surface));
            self.waiting.extend(early);
            match self.popups.iter().find(|p| p.surface == surface) {
                Some(p) if p.configured => return Ok((surface, p.at)),
                Some(_) if !gone => {}
                _ => break,
            }
        }
        self.close_popup(surface);
        Err("the compositor did not show the popup".into())
    }

    /// Shows a frame in a popup, `scale` pixels to a point.
    pub fn present_popup(&mut self, popup: u32, rgba: &[u8], width: u32, height: u32, scale: u32) -> Result<(), String> {
        let Some(i) = self.popups.iter().position(|p| p.surface == popup) else { return Err("no such popup".into()) };
        if !self.popups[i].shm.as_ref().is_some_and(|s| s.width == width && s.height == height) {
            let shm = ShmBuffer::new(width, height).map_err(|e| format!("memfd shm: {e}"))?;
            let (pool, buffer) = (self.alloc_id(), self.alloc_id());
            let mut e = WireEncoder::new(self.ids.shm, WL_SHM_CREATE_POOL);
            e.push_u32(pool).push_i32(shm.byte_len() as i32).push_fd(shm.fd());
            self.send(e)?;
            self.request(pool, WL_SHM_POOL_CREATE_BUFFER, &[buffer as i32, 0, width as i32, height as i32, shm.stride(), WL_SHM_FORMAT_ARGB8888 as i32])?;
            self.free_buffer(i)?;
            let p = &mut self.popups[i];
            (p.pool, p.buffer, p.shm) = (pool, buffer, Some(shm));
        }
        let p = &mut self.popups[i];
        if let Some(s) = &mut p.shm {
            s.write_rgba(rgba);
        }
        let (surface, buffer, rescale) = (p.surface, p.buffer, p.scale != scale);
        p.scale = scale;
        if rescale {
            self.request(surface, WL_SURFACE_SET_BUFFER_SCALE, &[scale as i32])?;
        }
        self.request(surface, WL_SURFACE_ATTACH, &[buffer as i32, 0, 0])?;
        self.request(surface, WL_SURFACE_DAMAGE_BUFFER, &[0, 0, width as i32, height as i32])?;
        self.request(surface, WL_SURFACE_COMMIT, &[])
    }

    fn free_buffer(&self, i: usize) -> Result<(), String> {
        let p = &self.popups[i];
        for (id, op) in [(p.buffer, WL_BUFFER_DESTROY), (p.pool, WL_SHM_POOL_DESTROY)] {
            if id != 0 {
                self.request(id, op, &[])?;
            }
        }
        Ok(())
    }

    /// Closes a popup, and first those that opened from it.
    pub fn close_popup(&mut self, popup: u32) {
        while let Some(child) = self.popups.iter().rev().find(|p| p.parent == Some(popup)).map(|p| p.surface) {
            self.close_popup(child);
        }
        let Some(i) = self.popups.iter().position(|p| p.surface == popup) else { return };
        let _ = self.free_buffer(i);
        let p = self.popups.remove(i);
        for (id, op) in [(p.popup, POPUP_DESTROY), (p.xdg_surface, XDG_SURFACE_DESTROY), (p.surface, WL_SURFACE_DESTROY)] {
            let _ = self.request(id, op, &[]);
        }
    }

    /// Takes a message for a popup; false if it is for something else.
    pub(crate) fn popup_message(&mut self, msg: &WireMessage, events: &mut Vec<WaylandEvent>) -> Result<bool, String> {
        let Some(i) = self.popups.iter().position(|p| [p.popup, p.xdg_surface, p.surface, p.buffer].contains(&msg.object_id)) else { return Ok(false) };
        let mut r = msg.reader();
        let p = &mut self.popups[i];
        if msg.object_id == p.popup && msg.opcode == POPUP_EV_CONFIGURE {
            let at = (r.read_i32().unwrap_or(0), r.read_i32().unwrap_or(0));
            // It is told from what it opened from; ours is from the window.
            let parent = p.parent;
            let from = parent.and_then(|q| self.popups.iter().find(|o| o.surface == q)).map_or((0, 0), |o| o.at);
            self.popups[i].at = (from.0 + at.0, from.1 + at.1);
        } else if msg.object_id == p.popup && msg.opcode == POPUP_EV_DONE {
            events.push(WaylandEvent::PopupDone { popup: p.surface });
        } else if msg.object_id == p.xdg_surface && msg.opcode == XDG_SURFACE_EV_CONFIGURE {
            p.configured = true;
            let (id, serial) = (p.xdg_surface, r.read_u32().unwrap_or(0));
            self.request(id, XDG_SURFACE_ACK_CONFIGURE, &[serial as i32])?;
        }
        Ok(true)
    }

    /// How far the surface the pointer is in is from the top left of the window.
    pub(crate) fn origin_of(&self, surface: u32) -> (f64, f64) {
        self.popups.iter().find(|p| p.surface == surface).map_or((0.0, 0.0), |p| (p.at.0 as f64, p.at.1 as f64))
    }
}
