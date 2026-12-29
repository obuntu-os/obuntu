//! The desktop's clipboard (`wl_data_device`): what other programs copied, and what this one
//! has for them.

use crate::window::NativeWaylandWindow;
use crate::wire::*;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::Arc;
use std::time::{Duration, Instant};

const MANAGER_CREATE_SOURCE: u16 = 0;
const MANAGER_GET_DEVICE: u16 = 1;
const DEVICE_SET_SELECTION: u16 = 1;
const DEVICE_EV_OFFER: u16 = 0;
const DEVICE_EV_SELECTION: u16 = 5;
const SOURCE_OFFER: u16 = 0;
const SOURCE_DESTROY: u16 = 1;
const SOURCE_EV_SEND: u16 = 1;
const SOURCE_EV_CANCELLED: u16 = 2;
const OFFER_RECEIVE: u16 = 1;
const OFFER_DESTROY: u16 = 2;
const OFFER_EV_OFFER: u16 = 0;

/// Kinds of content, by their MIME type, with what they are.
pub type Contents = Arc<Vec<(String, Vec<u8>)>>;

#[derive(Default)]
pub(crate) struct Clipboard {
    pub manager: u32,
    pub version: u32,
    pub device: u32,
    pub offers: HashMap<u32, Vec<String>>,
    selection: Option<u32>,
    source: u32,
    given: Contents,
    /// When the desktop's clipboard last became another program's, among all windows.
    changed: u64,
}
static CHANGES: AtomicU64 = AtomicU64::new(0);

impl NativeWaylandWindow {
    pub(crate) fn open_clipboard(&mut self) -> Result<(), String> {
        if self.clipboard.manager == 0 || self.ids.seat == 0 {
            return Ok(());
        }
        self.clipboard.device = self.alloc_id();
        let mut e = WireEncoder::new(self.clipboard.manager, MANAGER_GET_DEVICE);
        e.push_u32(self.clipboard.device).push_u32(self.ids.seat);
        self.send(e)
    }

    /// Whether what is on the clipboard is what this window gave it.
    pub fn owns_clipboard(&self) -> bool {
        self.clipboard.source != 0
    }
    /// Grows each time another program copies something; 0 if none did yet.
    pub fn clipboard_change(&self) -> u64 {
        self.clipboard.changed
    }
    /// What kinds of content another program has on the clipboard.
    pub fn clipboard_types(&self) -> Vec<String> {
        self.clipboard.selection.and_then(|s| self.clipboard.offers.get(&s)).cloned().unwrap_or_default()
    }

    /// Puts content on the clipboard. The compositor takes it only from a program that was
    /// just used, so this says false when no key or button was pressed yet.
    pub fn set_clipboard(&mut self, contents: Contents) -> Result<bool, String> {
        let Some(serial) = self.press_serial.filter(|_| self.clipboard.device != 0) else { return Ok(false) };
        let source = self.alloc_id();
        let mut e = WireEncoder::new(self.clipboard.manager, MANAGER_CREATE_SOURCE);
        e.push_u32(source);
        self.send(e)?;
        for (kind, _) in contents.iter() {
            let mut e = WireEncoder::new(source, SOURCE_OFFER);
            e.push_string(kind);
            self.send(e)?;
        }
        let mut e = WireEncoder::new(self.clipboard.device, DEVICE_SET_SELECTION);
        e.push_u32(source).push_u32(serial);
        self.send(e)?;
        let old = std::mem::replace(&mut self.clipboard.source, source);
        if old != 0 {
            self.send(WireEncoder::new(old, SOURCE_DESTROY))?;
        }
        self.clipboard.given = contents;
        Ok(true)
    }

    /// Non-blockingly drains pending Wayland socket events so clipboard selection updates
    /// already sitting on the wire are visible immediately without blocking.
    pub fn refresh_clipboard(&mut self) {
        if let Ok(early) = self.pump_events(0) {
            self.waiting.extend(early);
        }
    }

    /// Reads content from the program that has it, waiting up to three seconds per chunk.
    pub fn read_clipboard(&mut self, kind: &str) -> Option<Vec<u8>> {
        let offer = self.clipboard.selection?;
        self.read_offer(offer, kind)
    }
    pub(crate) fn read_offer(&mut self, offer: u32, kind: &str) -> Option<Vec<u8>> {
        let (from, to) = pipe().ok()?;
        let mut e = WireEncoder::new(offer, OFFER_RECEIVE);
        e.push_string(kind).push_fd(to.as_raw_fd());
        self.send(e).ok()?;
        drop(to);
        let mut file = std::fs::File::from(from);
        let (mut out, mut part) = (Vec::new(), vec![0u8; 65536]);
        const MOST: usize = 256 << 20;
        let mut deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline && out.len() < MOST {
            if !poll_readable(file.as_raw_fd(), 20).ok()? {
                // The program that has it may be this one, which then has to be asked.
                if let Ok(early) = self.pump_events(0) {
                    self.waiting.extend(early);
                }
                continue;
            }
            match file.read(&mut part) {
                Ok(0) => return Some(out),
                Ok(n) => {
                    out.extend_from_slice(&part[..n]);
                    deadline = Instant::now() + Duration::from_secs(3);
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        None
    }

    /// Takes a message about the clipboard; false if it is about something else.
    pub(crate) fn clipboard_message(&mut self, msg: &WireMessage) -> Result<bool, String> {
        let c = &mut self.clipboard;
        let mut r = msg.reader();
        if c.device != 0 && msg.object_id == c.device {
            match msg.opcode {
                DEVICE_EV_OFFER => {
                    if let Some(id) = r.read_u32() {
                        c.offers.insert(id, Vec::new());
                    }
                }
                DEVICE_EV_SELECTION => {
                    let new = r.read_u32().filter(|&id| id != 0);
                    // What is being dragged is not the clipboard's.
                    let dragged = self.drag.offer;
                    let gone: Vec<u32> = c.offers.keys().copied().filter(|&o| Some(o) != new && Some(o) != dragged).collect();
                    c.selection = new;
                    if c.source == 0 {
                        c.changed = CHANGES.fetch_add(1, SeqCst) + 1;
                    }
                    for o in gone {
                        self.clipboard.offers.remove(&o);
                        self.send(WireEncoder::new(o, OFFER_DESTROY))?;
                    }
                }
                _ => {}
            }
            return Ok(true);
        }
        if let Some(kinds) = c.offers.get_mut(&msg.object_id) {
            match msg.opcode {
                OFFER_EV_OFFER => kinds.extend(r.read_string()),
                crate::drag::OFFER_EV_SOURCE_ACTIONS => self.drag.allowed = r.read_u32().unwrap_or(0),
                _ => {}
            }
            return Ok(true);
        }
        if c.source != 0 && msg.object_id == c.source {
            match msg.opcode {
                SOURCE_EV_SEND => {
                    let kind = r.read_string().unwrap_or_default();
                    if let Some(fd) = self.recv_fds.pop_front() {
                        hand_over(unsafe { OwnedFd::from_raw_fd(fd) }, self.clipboard.given.clone(), kind);
                    }
                }
                SOURCE_EV_CANCELLED => {
                    let source = std::mem::take(&mut c.source);
                    c.given = Contents::default();
                    c.changed = CHANGES.fetch_add(1, SeqCst) + 1;
                    self.send(WireEncoder::new(source, SOURCE_DESTROY))?;
                }
                _ => {}
            }
            return Ok(true);
        }
        Ok(false)
    }
}

/// Writes what was asked for. Whoever reads it may be slow, or be waiting for this program.
pub(crate) fn hand_over(to: OwnedFd, given: Contents, kind: String) {
    let mut file = std::fs::File::from(to);
    std::thread::spawn(move || {
        if let Some((_, data)) = given.iter().find(|c| c.0 == kind) {
            let _ = file.write_all(data);
        }
    });
}

fn pipe() -> std::io::Result<(OwnedFd, OwnedFd)> {
    extern "C" {
        fn pipe2(fds: *mut i32, flags: i32) -> i32;
    }
    const O_CLOEXEC: i32 = 0o2000000;
    let mut fds = [0i32; 2];
    if unsafe { pipe2(fds.as_mut_ptr(), O_CLOEXEC) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::window::SizeLimits;
    use std::os::unix::net::UnixStream;

    /// The part of a compositor a window and the clipboard need: it says what there is, gives
    /// the window a size, and passes content on.
    pub(crate) struct Compositor {
        stream: UnixStream,
        buf: Vec<u8>,
        /// What each object the client made is.
        pub(crate) made: HashMap<u32, &'static str>,
        pub(crate) fds: Vec<i32>,
        pub(crate) offered: Vec<String>,
        pub(crate) source: u32,
        /// What else was asked for: of what, which request, and its numbers.
        pub(crate) asked: Vec<(&'static str, u16, Vec<u32>)>,
    }
    pub(crate) const OFFER: u32 = 0xff00_0001;
    impl Compositor {
        pub(crate) fn new(stream: UnixStream) -> Compositor {
            Compositor { stream, buf: Vec::new(), made: HashMap::new(), fds: Vec::new(), offered: Vec::new(), source: 0, asked: Vec::new() }
        }
        pub(crate) fn say(&self, id: u32, op: u16, f: impl FnOnce(&mut WireEncoder)) {
            let mut e = WireEncoder::new(id, op);
            f(&mut e);
            let (bytes, fd) = e.finish();
            send_wire(self.stream.as_raw_fd(), &bytes, fd).unwrap();
        }
        pub(crate) fn of(&self, what: &str) -> u32 {
            *self.made.iter().find(|m| *m.1 == what).unwrap_or_else(|| panic!("no {what}")).0
        }
        /// Answers what was asked for in a while.
        pub(crate) fn serve(&mut self, time: Duration) {
            const NAMES: [&str; 5] = ["wl_compositor", "wl_shm", "xdg_wm_base", "wl_seat", "wl_data_device_manager"];
            let until = Instant::now() + time;
            while Instant::now() < until {
                if !poll_readable(self.stream.as_raw_fd(), 10).unwrap() || recv_wire_fds(self.stream.as_raw_fd(), &mut self.buf, &mut self.fds).unwrap() == 0 {
                    continue;
                }
                for m in WireMessage::parse_stream(&mut self.buf) {
                    let mut r = m.reader();
                    let what = if m.object_id == 1 { "display" } else { self.made.get(&m.object_id).copied().unwrap_or("") };
                    match (what, m.opcode) {
                        ("display", 1) => {
                            let id = r.read_u32().unwrap();
                            self.made.insert(id, "registry");
                            for (i, n) in NAMES.iter().enumerate() {
                                self.say(id, 0, |e| {
                                    e.push_u32(i as u32 + 1).push_string(n).push_u32(5);
                                });
                            }
                        }
                        ("display", 0) => self.say(r.read_u32().unwrap(), 0, |e| {
                            e.push_u32(0);
                        }),
                        ("registry", 0) => {
                            let name = NAMES[r.read_u32().unwrap() as usize - 1];
                            let _ = (r.read_string(), r.read_u32());
                            let id = r.read_u32().unwrap();
                            self.made.insert(id, name);
                            if name == "wl_seat" {
                                self.say(id, 0, |e| {
                                    e.push_u32(1);
                                });
                            }
                        }
                        ("wl_compositor", 0) => drop(self.made.insert(r.read_u32().unwrap(), "surface")),
                        ("wl_seat", 0) => drop(self.made.insert(r.read_u32().unwrap(), "pointer")),
                        ("xdg_wm_base", 2) => {
                            let id = r.read_u32().unwrap();
                            self.made.insert(id, "xdg_surface");
                            self.say(id, 0, |e| {
                                e.push_u32(7);
                            });
                        }
                        ("wl_data_device_manager", 0) => {
                            self.source = r.read_u32().unwrap();
                            self.made.insert(self.source, "source");
                        }
                        ("wl_data_device_manager", 1) => drop(self.made.insert(r.read_u32().unwrap(), "device")),
                        ("source", 0) => self.offered.push(r.read_string().unwrap()),
                        ("", _) if m.object_id != OFFER => {}
                        _ => {
                            let what = if m.object_id == OFFER { "offer" } else { what };
                            let mut n = Vec::new();
                            while let Some(v) = r.read_u32() {
                                n.push(v);
                            }
                            self.asked.push((what, m.opcode, n));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn content_goes_to_other_programs_and_comes_from_them() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let server = std::thread::spawn(move || {
            let mut c = Compositor::new(theirs);
            c.serve(Duration::from_millis(400));
            // Another program copied something.
            let device = c.of("device");
            c.say(device, 0, |e| {
                e.push_u32(OFFER);
            });
            for k in ["text/plain", "text/html"] {
                c.say(OFFER, 0, |e| {
                    e.push_string(k);
                });
            }
            c.say(device, 5, |e| {
                e.push_u32(OFFER);
            });
            c.serve(Duration::from_millis(300));
            // It writes what it was asked for.
            let fd = c.fds.pop().expect("the content was asked for");
            std::fs::File::from(unsafe { OwnedFd::from_raw_fd(fd) }).write_all(b"from them").unwrap();
            // A button is pressed, after which the window may copy.
            let pointer = c.of("pointer");
            c.say(pointer, 3, |e| {
                e.push_u32(42).push_u32(0).push_u32(0x110).push_u32(1);
            });
            c.serve(Duration::from_millis(500));
            let (from, to) = pipe().unwrap();
            c.say(c.source, 1, |e| {
                e.push_string("text/plain").push_fd(to.as_raw_fd());
            });
            drop(to);
            let mut got = String::new();
            std::fs::File::from(from).read_to_string(&mut got).unwrap();
            c.say(c.source, 2, |_| ());
            c.serve(Duration::from_millis(100));
            (got, c.offered)
        });
        let mut w = NativeWaylandWindow::over(ours, "clipboard", 100, 50, SizeLimits::default()).unwrap();
        let wait = |w: &mut NativeWaylandWindow, done: &dyn Fn(&NativeWaylandWindow) -> bool| {
            let until = Instant::now() + Duration::from_secs(3);
            while !done(w) && Instant::now() < until {
                w.pump_events(20).unwrap();
            }
            assert!(done(w));
        };
        wait(&mut w, &|w| w.clipboard_change() > 0);
        assert_eq!(w.clipboard_types(), ["text/plain", "text/html"]);
        assert_eq!(w.read_clipboard("text/plain").as_deref(), Some(&b"from them"[..]));
        let ours = Arc::new(vec![("text/plain".to_owned(), b"from us".to_vec())]);
        assert!(!w.set_clipboard(ours.clone()).unwrap() || w.press_serial.is_some());
        wait(&mut w, &|w| w.press_serial.is_some());
        assert!(w.set_clipboard(ours).unwrap() && w.owns_clipboard());
        let before = w.clipboard_change();
        wait(&mut w, &|w| !w.owns_clipboard());
        assert!(w.clipboard_change() > before, "what another program copies takes its place");
        let (got, offered) = server.join().unwrap();
        assert_eq!((got.as_str(), offered), ("from us", vec!["text/plain".to_owned()]));
    }
}
