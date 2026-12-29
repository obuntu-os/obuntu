//! What the person let the app see, as pictures: the desktop's PipeWire stream of it.

use super::portal::{self, Chosen, Refused};
use crate::avf::camera;
use crate::obj::lock;
use crate::vt::codec::Frame;
use obuntu_bridge_audio::{backend, pod, pw};
use obuntu_bridge_desktop::bus::Bus;
use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

pub struct Picture {
    /// Counts from 1.
    pub number: u64,
    pub frame: Frame,
    /// When it was taken, in the host's time.
    pub at: u64,
}
#[derive(Default)]
struct Latest {
    picture: Mutex<Option<Arc<Picture>>>,
    came: Condvar,
}
pub struct Source {
    chosen: Chosen,
    latest: Arc<Latest>,
    stream: Mutex<Option<pw::PwStream>>,
}
impl Drop for Source {
    fn drop(&mut self) {
        // Before the desktop takes the stream away.
        drop(lock(&self.stream).take());
    }
}

const FORMATS: [u32; 4] = [pod::VF_BGRX, pod::VF_BGRA, pod::VF_RGBX, pod::VF_RGBA];
const LARGEST: u32 = 16384;

impl Source {
    pub fn new(chosen: Chosen) -> Result<Arc<Source>, Refused> {
        let latest = Arc::new(Latest::default());
        let own = latest.clone();
        let io = pw::Io::Video(Box::new(move |v: &pw::VideoFrame| {
            let Some(frame) = camera::spa_frame(v) else { return };
            let mut p = lock(&own.picture);
            let number = p.as_ref().map_or(0, |p| p.number) + 1;
            *p = Some(Arc::new(Picture { number, frame, at: backend::host_time_ns() }));
            own.came.notify_all();
        }));
        let (w, h) = chosen.size.unwrap_or((1920, 1080));
        let stream = pw::PwStream::video("screen", "Screen", None, chosen.node, &FORMATS, (w, h, 60), LARGEST, LARGEST, io).map_err(Refused::Failed)?;
        Ok(Arc::new(Source { chosen, latest, stream: Mutex::new(Some(stream)) }))
    }
    pub fn is_window(&self) -> bool {
        self.chosen.is_window
    }
    pub fn is_over(&self) -> bool {
        self.chosen.is_over() || lock(&self.stream).as_ref().is_none_or(|s| matches!(s.state(), pw::ST_ERROR | pw::ST_UNCONNECTED))
    }
    pub fn latest(&self) -> Option<Arc<Picture>> {
        lock(&self.latest.picture).clone()
    }
    /// A picture after the one with a number; none if there is none in this time. The desktop
    /// makes one only when something changes.
    pub fn after(&self, number: u64, most: Duration) -> Option<Arc<Picture>> {
        let until = Instant::now() + most;
        let mut p = lock(&self.latest.picture);
        loop {
            if let Some(new) = p.as_ref().filter(|p| p.number > number) {
                return Some(new.clone());
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            p = self.latest.came.wait_timeout(p, left).unwrap_or_else(|e| e.into_inner()).0;
        }
    }
    /// Its size in points, and pixels per point.
    pub fn size(&self) -> (f64, f64, f64) {
        let picture = self.latest().map(|p| (p.frame.w as f64, p.frame.h as f64));
        match (self.chosen.size, picture) {
            (Some((w, h)), Some((pw, _))) => (w as f64, h as f64, (pw / w as f64).max(0.1)),
            (Some((w, h)), None) => (w as f64, h as f64, 1.0),
            (None, Some((w, h))) => (w, h, 1.0),
            (None, None) => (0.0, 0.0, 1.0),
        }
    }
}

/// What is asked for: what is shown for it stays the same.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Wish {
    Display(u32),
    Window(u32),
}
type Then = Box<dyn FnOnce(Result<Arc<Source>, Refused>) + Send>;
enum Known {
    Asking(Vec<Then>),
    Open(Arc<Source>, Instant),
    Refused(Refused, Instant),
}
#[derive(Default)]
struct All {
    known: HashMap<Wish, Known>,
    tokens: HashMap<Wish, String>,
    watched: bool,
}
static ALL: Mutex<Option<All>> = Mutex::new(None);
fn all<R>(f: impl FnOnce(&mut All) -> R) -> R {
    f(lock(&ALL).get_or_insert_with(All::default))
}

/// How long what nobody looks at any more stays open: apps take pictures one by one.
const KEPT: Duration = Duration::from_secs(10);
/// How long a no is a no, for apps that ask again and again.
const REFUSED: Duration = Duration::from_secs(10);

/// Closes what nobody looks at.
fn watch() {
    if all(|a| std::mem::replace(&mut a.watched, true)) {
        return;
    }
    let work = || loop {
        std::thread::sleep(Duration::from_secs(1));
        let (more, gone) = all(|a| {
            let mut gone = Vec::new();
            for (wish, k) in a.known.iter_mut() {
                if let Known::Open(s, used) = k {
                    if Arc::strong_count(s) > 1 {
                        *used = Instant::now();
                    } else if used.elapsed() > KEPT || s.is_over() {
                        gone.push(*wish);
                    }
                }
            }
            let gone: Vec<Known> = gone.iter().filter_map(|w| a.known.remove(w)).collect();
            a.watched = a.known.values().any(|k| matches!(k, Known::Open(..)));
            (a.watched, gone)
        });
        // Those that are gone take their time to go, without the lock.
        drop(gone);
        if !more {
            return;
        }
    };
    if obuntu_abi_darwin::gs_tls::spawn_named("screen watch", work).is_err() {
        all(|a| a.watched = false);
    }
}

/// Finds what is wished for, asking the person if they were not; `then` is called with it, on
/// another thread or this one.
pub fn find(wish: Wish, cursor: bool, then: Then) {
    let now = all(|a| {
        match a.known.get_mut(&wish) {
            Some(Known::Asking(waiting)) => {
                waiting.push(then);
                return None;
            }
            Some(Known::Open(s, used)) if !s.is_over() => {
                *used = Instant::now();
                return Some((then, Some(Ok(s.clone())), None));
            }
            Some(Known::Refused(why, at)) if at.elapsed() < REFUSED => return Some((then, Some(Err(why.clone())), None)),
            _ => {}
        }
        let old = a.known.insert(wish, Known::Asking(Vec::new()));
        Some((then, None, old))
    });
    let Some((then, known, old)) = now else { return };
    drop(old);
    if let Some(r) = known {
        return then(r);
    }
    all(|a| if let Some(Known::Asking(w)) = a.known.get_mut(&wish) { w.push(then) });
    let work = move || {
        let token = all(|a| a.tokens.get(&wish).cloned());
        let kinds = if matches!(wish, Wish::Display(_)) { portal::SCREENS } else { portal::WINDOWS };
        tell(wish, open(kinds, cursor, token.as_deref()));
    };
    if obuntu_abi_darwin::gs_tls::spawn_named("screen", work).is_err() {
        tell(wish, Err(Refused::Failed("no thread to ask on".into())));
    }
}
fn tell(wish: Wish, r: Result<Arc<Source>, Refused>) {
    let new = match &r {
        Ok(s) => Known::Open(s.clone(), Instant::now()),
        Err(why) => Known::Refused(why.clone(), Instant::now()),
    };
    let was = all(|a| {
        if let Some(t) = r.as_ref().ok().and_then(|s| s.chosen.token.clone()) {
            a.tokens.insert(wish, t);
        }
        a.known.insert(wish, new)
    });
    if r.is_ok() {
        watch();
    }
    if let Some(Known::Asking(waiting)) = was {
        waiting.into_iter().for_each(|t| t(r.clone()));
    }
}
/// Has the person choose, now. Waits for them and then for the first picture.
pub fn open(kinds: u32, cursor: bool, token: Option<&str>) -> Result<Arc<Source>, Refused> {
    let bus = Bus::session().ok_or_else(|| Refused::Failed("there is no desktop bus".into()))?;
    let s = Source::new(portal::choose(bus, kinds, cursor, token)?)?;
    // Its size is not known before.
    s.after(0, Duration::from_secs(3));
    Ok(s)
}
/// One picture of what is wished for, if the person already let the app see it; otherwise they
/// are asked, and it is there next time.
pub fn still(wish: Wish) -> Option<Arc<Picture>> {
    let (tell, hear) = std::sync::mpsc::channel();
    find(wish, false, Box::new(move |r| {
        let _ = tell.send(r.ok());
    }));
    // With leave there is no dialog, so this is soon.
    let known = all(|a| a.tokens.contains_key(&wish) || !matches!(a.known.get(&wish), Some(Known::Asking(_))));
    let s = hear.recv_timeout(if known { Duration::from_secs(4) } else { Duration::ZERO }).ok()??;
    s.after(0, Duration::from_secs(2))
}
