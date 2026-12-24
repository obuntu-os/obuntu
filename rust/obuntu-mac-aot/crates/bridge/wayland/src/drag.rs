//! Dragging between programs (`wl_data_device`): what is dragged over a window, and what is
//! dragged out of one. A program that drags over its own window is told of it the same way.

use crate::clipboard::Contents;
use crate::shm::ShmBuffer;
use crate::window::{NativeWaylandWindow, WaylandEvent};
use crate::wire::*;
use std::os::fd::{FromRawFd, OwnedFd};

const MANAGER_CREATE_SOURCE: u16 = 0;
const DEVICE_START_DRAG: u16 = 0;
const DEVICE_EV_ENTER: u16 = 1;
const DEVICE_EV_LEAVE: u16 = 2;
const DEVICE_EV_MOTION: u16 = 3;
const DEVICE_EV_DROP: u16 = 4;
const SOURCE_OFFER: u16 = 0;
const SOURCE_DESTROY: u16 = 1;
const SOURCE_SET_ACTIONS: u16 = 2;
const SOURCE_EV_SEND: u16 = 1;
const SOURCE_EV_CANCELLED: u16 = 2;
const SOURCE_EV_FINISHED: u16 = 4;
const SOURCE_EV_ACTION: u16 = 5;
const OFFER_ACCEPT: u16 = 0;
const OFFER_DESTROY: u16 = 2;
const OFFER_FINISH: u16 = 3;
const OFFER_SET_ACTIONS: u16 = 4;
pub(crate) const OFFER_EV_SOURCE_ACTIONS: u16 = 1;
/// The version of `wl_data_device_manager` that knows what dropping does.
const WITH_ACTIONS: u32 = 3;

/// What dropping does (`wl_data_device_manager.dnd_action`), several of which may be allowed.
pub const COPY: u32 = 1;
pub const MOVE: u32 = 2;

/// A picture that goes along with the pointer, and where the pointer is in it, in points.
pub struct Icon<'a> {
    pub rgba: &'a [u8],
    pub width: u32,
    pub height: u32,
    pub scale: u32,
    pub at: (i32, i32),
}
#[derive(Default)]
pub(crate) struct Drag {
    /// What is over the window now, and the serial it came with.
    pub offer: Option<u32>,
    serial: u32,
    dropped: bool,
    /// What each offer's program lets be done with it.
    pub allowed: u32,
    /// What this window drags, and what for.
    source: u32,
    given: Contents,
    action: u32,
    icon: Option<(u32, u32, u32, ShmBuffer)>,
}

impl NativeWaylandWindow {
    /// The kinds of content being dragged over the window.
    pub fn drag_types(&self) -> Vec<String> {
        self.drag.offer.and_then(|o| self.clipboard.offers.get(&o)).cloned().unwrap_or_default()
    }
    /// What the other program lets be done with it: [`COPY`], [`MOVE`].
    pub fn drag_allows(&self) -> u32 {
        if self.clipboard.version < WITH_ACTIONS { COPY } else { self.drag.allowed }
    }
    /// Whether this window is what is being dragged from.
    pub fn is_dragging(&self) -> bool {
        self.drag.source != 0
    }
    pub fn read_drag(&mut self, kind: &str) -> Option<Vec<u8>> {
        let offer = self.drag.offer?;
        self.read_offer(offer, kind)
    }

    /// Says whether what is dragged could be dropped where it is: as which kind, to do what.
    pub fn answer_drag(&mut self, kind: Option<&str>, action: u32) -> Result<(), String> {
        let Some(offer) = self.drag.offer else { return Ok(()) };
        let mut e = WireEncoder::new(offer, OFFER_ACCEPT);
        e.push_u32(self.drag.serial);
        match kind {
            Some(k) => e.push_string(k),
            None => e.push_u32(0),
        };
        self.send(e)?;
        if self.clipboard.version >= WITH_ACTIONS {
            let mut e = WireEncoder::new(offer, OFFER_SET_ACTIONS);
            e.push_u32(action).push_u32(action);
            self.send(e)?;
        }
        Ok(())
    }
    /// Lets go of what was dropped, once it is read; `taken` tells the other program that it
    /// was used, after which it may delete what was moved.
    pub fn end_drop(&mut self, taken: bool) -> Result<(), String> {
        let Some(offer) = self.drag.offer.take() else { return Ok(()) };
        self.drag.dropped = false;
        if taken && self.clipboard.version >= WITH_ACTIONS {
            self.send(WireEncoder::new(offer, OFFER_FINISH))?;
        }
        self.clipboard.offers.remove(&offer);
        self.send(WireEncoder::new(offer, OFFER_DESTROY))
    }

    /// Drags content from the press that is held. False when there is no such press.
    pub fn start_drag(&mut self, contents: Contents, actions: u32, icon: Option<Icon<'_>>) -> Result<bool, String> {
        let Some(serial) = self.button_serial.filter(|_| self.clipboard.device != 0 && self.drag.source == 0) else { return Ok(false) };
        let source = self.alloc_id();
        let mut e = WireEncoder::new(self.clipboard.manager, MANAGER_CREATE_SOURCE);
        e.push_u32(source);
        self.send(e)?;
        for (kind, _) in contents.iter() {
            let mut e = WireEncoder::new(source, SOURCE_OFFER);
            e.push_string(kind);
            self.send(e)?;
        }
        if self.clipboard.version >= WITH_ACTIONS {
            let mut e = WireEncoder::new(source, SOURCE_SET_ACTIONS);
            e.push_u32(actions);
            self.send(e)?;
        }
        let surface = if icon.is_some() { self.alloc_id() } else { 0 };
        if surface != 0 {
            let mut e = WireEncoder::new(self.ids.compositor, WL_COMPOSITOR_CREATE_SURFACE);
            e.push_u32(surface);
            self.send(e)?;
        }
        let from = if self.pointer_surface != 0 { self.pointer_surface } else { self.ids.surface };
        let mut e = WireEncoder::new(self.clipboard.device, DEVICE_START_DRAG);
        e.push_u32(source).push_u32(from).push_u32(surface).push_u32(serial);
        self.send(e)?;
        (self.drag.source, self.drag.given, self.drag.action) = (source, contents, 0);
        if let Some(i) = icon {
            self.show_icon(surface, i)?;
        }
        Ok(true)
    }
    fn show_icon(&mut self, surface: u32, i: Icon<'_>) -> Result<(), String> {
        self.drag.icon = Some(self.show_picture(surface, i)?);
        Ok(())
    }
    /// Fills a surface with a picture; what is given back has to stay as long as it is shown.
    pub(crate) fn show_picture(&mut self, surface: u32, i: Icon<'_>) -> Result<(u32, u32, u32, ShmBuffer), String> {
        let mut shm = ShmBuffer::new(i.width, i.height).map_err(|e| format!("memfd shm: {e}"))?;
        shm.write_rgba(i.rgba);
        let (pool, buffer) = (self.alloc_id(), self.alloc_id());
        let mut e = WireEncoder::new(self.ids.shm, WL_SHM_CREATE_POOL);
        e.push_u32(pool).push_i32(shm.byte_len() as i32).push_fd(shm.fd());
        self.send(e)?;
        let mut e = WireEncoder::new(pool, WL_SHM_POOL_CREATE_BUFFER);
        e.push_u32(buffer).push_i32(0).push_i32(i.width as i32).push_i32(i.height as i32).push_i32(shm.stride()).push_u32(WL_SHM_FORMAT_ARGB8888);
        self.send(e)?;
        let mut e = WireEncoder::new(surface, WL_SURFACE_SET_BUFFER_SCALE);
        e.push_i32(i.scale as i32);
        self.send(e)?;
        // The picture begins where the pointer is; attaching it elsewhere moves it.
        let mut e = WireEncoder::new(surface, WL_SURFACE_ATTACH);
        e.push_u32(buffer).push_i32(-i.at.0).push_i32(-i.at.1);
        self.send(e)?;
        let mut e = WireEncoder::new(surface, WL_SURFACE_DAMAGE_BUFFER);
        e.push_i32(0).push_i32(0).push_i32(i.width as i32).push_i32(i.height as i32);
        self.send(e)?;
        self.send(WireEncoder::new(surface, WL_SURFACE_COMMIT))?;
        Ok((surface, buffer, pool, shm))
    }
    fn end_drag(&mut self) -> Result<(), String> {
        let source = std::mem::take(&mut self.drag.source);
        self.drag.given = Contents::default();
        self.send(WireEncoder::new(source, SOURCE_DESTROY))?;
        if let Some((surface, buffer, pool, _shm)) = self.drag.icon.take() {
            for (id, op) in [(surface, WL_SURFACE_DESTROY), (buffer, WL_BUFFER_DESTROY), (pool, WL_SHM_POOL_DESTROY)] {
                self.send(WireEncoder::new(id, op))?;
            }
        }
        Ok(())
    }

    /// Takes a message about dragging; false if it is about something else.
    pub(crate) fn drag_message(&mut self, msg: &WireMessage, events: &mut Vec<WaylandEvent>) -> Result<bool, String> {
        let mut r = msg.reader();
        if self.clipboard.device != 0 && msg.object_id == self.clipboard.device {
            match msg.opcode {
                DEVICE_EV_ENTER => {
                    let (serial, surface) = (r.read_u32().unwrap_or(0), r.read_u32().unwrap_or(0));
                    let (x, y) = (r.read_fixed().unwrap_or(0.0), r.read_fixed().unwrap_or(0.0));
                    let offer = r.read_u32().filter(|&o| o != 0);
                    self.end_drop(false)?;
                    (self.drag.serial, self.drag.offer) = (serial, offer);
                    self.pointer_surface = surface;
                    let (left, top) = self.origin_of(surface);
                    events.push(WaylandEvent::DragEnter { x: x + left, y: y + top });
                }
                DEVICE_EV_MOTION => {
                    let _time = r.read_u32();
                    let (x, y) = (r.read_fixed().unwrap_or(0.0), r.read_fixed().unwrap_or(0.0));
                    let (left, top) = self.origin_of(self.pointer_surface);
                    events.push(WaylandEvent::DragMotion { x: x + left, y: y + top });
                }
                // What was dropped is still being read.
                DEVICE_EV_LEAVE if !self.drag.dropped => events.push(WaylandEvent::DragLeave),
                DEVICE_EV_DROP => {
                    self.drag.dropped = true;
                    events.push(WaylandEvent::DragDrop);
                }
                DEVICE_EV_LEAVE => {}
                _ => return Ok(false),
            }
            return Ok(true);
        }
        if self.drag.source != 0 && msg.object_id == self.drag.source {
            match msg.opcode {
                SOURCE_EV_SEND => {
                    let kind = r.read_string().unwrap_or_default();
                    if let Some(fd) = self.recv_fds.pop_front() {
                        crate::clipboard::hand_over(unsafe { OwnedFd::from_raw_fd(fd) }, self.drag.given.clone(), kind);
                    }
                }
                SOURCE_EV_ACTION => self.drag.action = r.read_u32().unwrap_or(0),
                SOURCE_EV_FINISHED => {
                    events.push(WaylandEvent::DragDone { action: self.drag.action.max(COPY) });
                    self.end_drag()?;
                }
                SOURCE_EV_CANCELLED => {
                    events.push(WaylandEvent::DragDone { action: 0 });
                    self.end_drag()?;
                }
                _ => {}
            }
            return Ok(true);
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clipboard::tests::{Compositor, OFFER};
    use crate::window::SizeLimits;
    use std::io::{Read, Write};
    use std::os::fd::AsRawFd;
    use std::os::unix::net::UnixStream;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    #[test]
    fn things_are_dragged_in_and_out() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let server = std::thread::spawn(move || {
            let mut c = Compositor::new(theirs);
            c.serve(Duration::from_millis(400));
            let (device, fixed) = (c.of("device"), |v: i32| v * 256);
            // Another program drags a file over the window, and drops it.
            c.say(device, 0, |e| {
                e.push_u32(OFFER);
            });
            c.say(OFFER, 0, |e| {
                e.push_string("text/uri-list");
            });
            c.say(OFFER, OFFER_EV_SOURCE_ACTIONS, |e| {
                e.push_u32(COPY | MOVE);
            });
            c.say(device, DEVICE_EV_ENTER, |e| {
                e.push_u32(9).push_u32(1).push_i32(fixed(10)).push_i32(fixed(20)).push_u32(OFFER);
            });
            // The clipboard changes meanwhile, which is none of the drag's business.
            c.say(device, 5, |e| {
                e.push_u32(0);
            });
            c.say(device, DEVICE_EV_MOTION, |e| {
                e.push_u32(0).push_i32(fixed(30)).push_i32(fixed(20));
            });
            c.say(device, DEVICE_EV_DROP, |_| ());
            c.serve(Duration::from_millis(400));
            let fd = c.fds.pop().expect("it was read");
            std::fs::File::from(unsafe { OwnedFd::from_raw_fd(fd) }).write_all(b"file:///a").unwrap();
            c.serve(Duration::from_millis(300));
            let offer: Vec<(u16, Vec<u32>)> = c.asked.iter().filter(|a| a.0 == "offer").map(|a| (a.1, a.2.clone())).collect();
            // A button is held, from which the window drags.
            let pointer = c.of("pointer");
            c.say(pointer, 3, |e| {
                e.push_u32(77).push_u32(0).push_u32(0x110).push_u32(1);
            });
            c.serve(Duration::from_millis(500));
            let started = c.asked.iter().find(|a| a.0 == "device" && a.1 == DEVICE_START_DRAG).map(|a| a.2.clone());
            let (from, to) = std::io::pipe().unwrap();
            c.say(c.source, SOURCE_EV_SEND, |e| {
                e.push_string("text/plain").push_fd(to.as_raw_fd());
            });
            drop(to);
            let (mut from, mut got) = (from, String::new());
            from.read_to_string(&mut got).unwrap();
            c.say(c.source, SOURCE_EV_ACTION, |e| {
                e.push_u32(MOVE);
            });
            c.say(c.source, SOURCE_EV_FINISHED, |_| ());
            c.serve(Duration::from_millis(100));
            (offer, started, got, c.source)
        });
        let mut w = NativeWaylandWindow::over(ours, "drag", 100, 50, SizeLimits::default()).unwrap();
        let mut seen = Vec::new();
        let mut until = |w: &mut NativeWaylandWindow, done: &dyn Fn(&[WaylandEvent], &NativeWaylandWindow) -> bool| {
            let end = Instant::now() + Duration::from_secs(3);
            while !done(&seen, w) && Instant::now() < end {
                seen.extend(w.pump_events(20).unwrap());
            }
            assert!(done(&seen, w), "{seen:?}");
            std::mem::take(&mut seen)
        };
        let first = until(&mut w, &|e, _| e.iter().any(|e| matches!(e, WaylandEvent::DragDrop)));
        assert!(first.iter().any(|e| matches!(e, WaylandEvent::DragEnter { x, y } if (*x, *y) == (10.0, 20.0))));
        assert!(first.iter().any(|e| matches!(e, WaylandEvent::DragMotion { x, .. } if *x == 30.0)));
        assert_eq!((w.drag_types(), w.drag_allows()), (vec!["text/uri-list".to_owned()], COPY | MOVE));
        w.answer_drag(Some("text/uri-list"), COPY).unwrap();
        assert_eq!(w.read_drag("text/uri-list").as_deref(), Some(&b"file:///a"[..]));
        w.end_drop(true).unwrap();
        let mine = Arc::new(vec![("text/plain".to_owned(), b"mine".to_vec())]);
        until(&mut w, &|_, w| w.button_serial.is_some());
        let dot = [255u8; 16];
        assert!(w.start_drag(mine, COPY | MOVE, Some(Icon { rgba: &dot, width: 2, height: 2, scale: 1, at: (1, 1) })).unwrap());
        let last = until(&mut w, &|_, w| !w.is_dragging());
        assert!(last.iter().any(|e| matches!(e, WaylandEvent::DragDone { action: MOVE })));
        let (offer, started, got, source) = server.join().unwrap();
        assert_eq!(offer.iter().map(|o| o.0).collect::<Vec<_>>(), [OFFER_ACCEPT, OFFER_SET_ACTIONS, 1, OFFER_FINISH, OFFER_DESTROY]);
        let started = started.expect("the drag was started");
        assert_eq!((started[0], started[3], got.as_str()), (source, 77, "mine"));
    }
}
