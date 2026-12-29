//! The desktop's portals: what an app asks of them they answer later, when the person has
//! chosen. Works the same on every desktop that has them.

use crate::bus::{Bus, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

const PORTAL: &str = "org.freedesktop.portal.Desktop";
const PATH: &str = "/org/freedesktop/portal/desktop";
const REQUEST: &str = "org.freedesktop.portal.Request";
const SESSION: &str = "org.freedesktop.portal.Session";
/// How long an answer may take that nobody has to give.
pub const SOON: Option<Duration> = Some(Duration::from_secs(20));

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Clone, Debug, PartialEq)]
pub enum Refused {
    ByPerson,
    Failed(String),
}

/// Something that goes on, such as sharing a screen. It ends when this goes.
pub struct Session {
    bus: Arc<Bus>,
    pub path: String,
}
impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.bus.call(PORTAL, &self.path, SESSION, "Close", vec![]);
        lock(&HEARD).ended.remove(&self.path);
    }
}
impl Session {
    pub fn new(bus: &Arc<Bus>, interface: &str) -> Result<Session, Refused> {
        let made = ask(bus, interface, "CreateSession", vec![], vec![("session_handle_token", name().as_str().into())], SOON)?;
        let path = made.get("session_handle").and_then(Value::text).ok_or_else(|| Refused::Failed("the desktop made no session".into()))?;
        Ok(Session { bus: bus.clone(), path: path.to_owned() })
    }
    /// Whether the desktop or the person ended it.
    pub fn is_over(&self) -> bool {
        lock(&HEARD).ended.contains(&self.path)
    }
}
/// A number a portal tells of itself; 0 if it is not there.
pub fn property(bus: &Bus, interface: &str, name: &str) -> u32 {
    let r = bus.call(PORTAL, PATH, "org.freedesktop.DBus.Properties", "Get", vec![interface.into(), name.into()]);
    r.ok().and_then(|b| b.first()?.number()).unwrap_or(0) as u32
}

/// What the desktop said, by the path of what it is about; it may come before that is known.
struct Heard {
    answers: BTreeMap<String, (i64, Value)>,
    ended: BTreeSet<String>,
    /// The bus that is listened to.
    bus: usize,
}
static HEARD: Mutex<Heard> = Mutex::new(Heard { answers: BTreeMap::new(), ended: BTreeSet::new(), bus: 0 });
static CAME: Condvar = Condvar::new();

fn listen(bus: &Arc<Bus>) -> Result<(), String> {
    let this = Arc::as_ptr(bus) as usize;
    if std::mem::replace(&mut lock(&HEARD).bus, this) == this {
        return Ok(());
    }
    bus.hear(REQUEST, |m| {
        if let (Some(how), Some(what)) = (m.body.first().and_then(Value::number), m.body.get(1)) {
            lock(&HEARD).answers.insert(m.path.clone(), (how, what.clone()));
            CAME.notify_all();
        }
    })?;
    bus.hear(SESSION, |m| {
        if m.member == "Closed" {
            lock(&HEARD).ended.insert(m.path.clone());
        }
    })?;
    Ok(())
}
fn name() -> String {
    static N: AtomicU32 = AtomicU32::new(0);
    format!("obuntu_mac_{}_{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed))
}
/// Asks for something the desktop answers later, and waits until it does.
pub fn ask(bus: &Arc<Bus>, interface: &str, member: &str, mut before: Vec<Value>, mut options: Vec<(&str, Value)>, most: Option<Duration>) -> Result<Value, Refused> {
    listen(bus).map_err(Refused::Failed)?;
    let token = name();
    options.push(("handle_token", token.as_str().into()));
    before.push(Value::table(options));
    let answer = bus.call(PORTAL, PATH, interface, member, before).map_err(Refused::Failed)?;
    let path = answer.first().and_then(Value::text).ok_or_else(|| Refused::Failed("the desktop gave no request".into()))?.to_owned();
    let mut heard = lock(&HEARD);
    let from = std::time::Instant::now();
    let (how, what) = loop {
        if let Some(a) = heard.answers.remove(&path) {
            break a;
        }
        if most.is_some_and(|m| from.elapsed() > m) {
            return Err(Refused::Failed(format!("the desktop did not answer {member}")));
        }
        heard = CAME.wait_timeout(heard, Duration::from_secs(1)).unwrap_or_else(|e| e.into_inner()).0;
    };
    match how {
        0 => Ok(what),
        1 => Err(Refused::ByPerson),
        n => Err(Refused::Failed(format!("the desktop ended {member} ({n})"))),
    }
}
