//! What is shown by the desktop's notification service, and what the person does with it.

use crate::bus::{Bus, Value};
use obuntu_abi_darwin::queues;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

const SERVICE: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";

#[derive(Default, Clone)]
pub struct Post {
    pub title: String,
    pub body: String,
    /// By name, with what is on the button.
    pub actions: Vec<(String, String)>,
    /// 0, 1 or 2.
    pub urgency: u8,
    pub silent: bool,
    /// Width, height and its dots.
    pub picture: Option<(u32, u32, Vec<u8>)>,
    pub picture_file: Option<String>,
    /// The number of one that this takes the place of, or 0.
    pub replaces: u32,
}
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Action(String),
    /// With what was written.
    Reply(String),
    /// By the person, not because its time was up.
    Dismissed,
}
type Hear = Arc<dyn Fn(Event) + Send + Sync>;

fn shown() -> MutexGuard<'static, HashMap<u32, Hear>> {
    static SHOWN: OnceLock<Mutex<HashMap<u32, Hear>>> = OnceLock::new();
    SHOWN.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// Does something in turn, away from the thread that asks: the service may take its time.
pub fn later(f: impl FnOnce() + Send + 'static) {
    static QUEUE: OnceLock<usize> = OnceLock::new();
    type Job = Box<dyn FnOnce() + Send>;
    extern "C" fn go(job: *mut c_void) {
        let job = unsafe { Box::from_raw(job as *mut Job) };
        job();
    }
    let q = *QUEUE.get_or_init(|| queues::dispatch_queue_create(c"org.obuntu.desktop".as_ptr(), std::ptr::null()) as usize);
    let job: Job = Box::new(f);
    queues::dispatch_async_f(q as *mut c_void, Box::into_raw(Box::new(job)) as *mut c_void, go);
}

fn hear_from(bus: &Bus) {
    let _ = bus.hear(SERVICE, |m| {
        let Some(n) = m.body.first().and_then(Value::number) else { return };
        let what = m.body.get(1);
        let event = match m.member.as_str() {
            // Comes right before what the person did.
            "ActivationToken" => {
                if shown().contains_key(&(n as u32)) {
                    *crate::TOKEN.lock().unwrap_or_else(|e| e.into_inner()) = what.and_then(Value::text).map(str::to_owned);
                }
                return;
            }
            "ActionInvoked" => Event::Action(what.and_then(Value::text).unwrap_or_default().into()),
            "NotificationReplied" => Event::Reply(what.and_then(Value::text).unwrap_or_default().into()),
            "NotificationClosed" => {
                const BY_THE_PERSON: i64 = 2;
                let hear = shown().remove(&(n as u32));
                if let Some(f) = hear.filter(|_| what.and_then(Value::number) == Some(BY_THE_PERSON)) {
                    f(Event::Dismissed);
                }
                return;
            }
            _ => return,
        };
        // It is answered once: the service says next that it was closed.
        let hear = shown().remove(&(n as u32));
        if let Some(f) = hear {
            f(event);
        }
    });
}
/// The bus, once what is said there is heard.
fn service() -> Option<Arc<Bus>> {
    static HEARD: Mutex<usize> = Mutex::new(0);
    let bus = Bus::session()?;
    let mut heard = HEARD.lock().unwrap_or_else(|e| e.into_inner());
    if *heard != Arc::as_ptr(&bus) as usize {
        hear_from(&bus);
        *heard = Arc::as_ptr(&bus) as usize;
    }
    Some(bus)
}
/// What the service can do, or `None` if there is none.
pub fn abilities() -> Option<Vec<String>> {
    static KNOWN: Mutex<Option<Vec<String>>> = Mutex::new(None);
    let mut k = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    if k.is_none() {
        let answer = service()?.call(SERVICE, PATH, SERVICE, "GetCapabilities", vec![]).ok()?;
        *k = Some(answer.first()?.items().iter().filter_map(|v| v.text().map(str::to_owned)).collect());
    }
    k.clone()
}
fn escaped(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Shows it, and has `hear` hear what comes of it. Gives its number.
pub fn show(p: Post, hear: impl Fn(Event) + Send + Sync + 'static) -> Result<u32, String> {
    let can = abilities().ok_or("there is no notification service")?;
    let has = |a: &str| can.iter().any(|c| c == a);
    let bus = service().ok_or("there is no notification service")?;
    let id = crate::app_id();
    let mut hints = vec![("urgency", Value::Byte(p.urgency)), ("desktop-entry", format!("obuntu-mac-aot-{id}").as_str().into())];
    if p.silent {
        hints.push(("suppress-sound", Value::Bool(true)));
    } else {
        hints.push(("sound-name", "message-new-instant".into()));
    }
    if let Some((w, h, dots)) = p.picture {
        let dots = dots.into_iter().map(Value::Byte).collect();
        let whole = [w as i32, h as i32, w as i32 * 4].map(Value::I32);
        let kind = [Value::Bool(true), Value::I32(8), Value::I32(4), Value::Array("y".into(), dots)];
        hints.push(("image-data", Value::Struct(whole.into_iter().chain(kind).collect())));
    } else if let Some(f) = p.picture_file {
        hints.push(("image-path", f.as_str().into()));
    }
    let mut actions: Vec<&str> = Vec::new();
    if has("actions") {
        for (name, title) in p.actions.iter().filter(|a| a.0 != "inline-reply" || has("inline-reply")) {
            actions.extend([name.as_str(), title.as_str()]);
        }
    }
    let body = if has("body-markup") { escaped(&p.body) } else { p.body };
    let body = vec![
        crate::app_name().as_str().into(),
        Value::U32(p.replaces),
        crate::app_icon().as_str().into(),
        p.title.as_str().into(),
        body.as_str().into(),
        Value::strings(&actions),
        Value::table(hints),
        Value::I32(-1),
    ];
    let answer = bus.call(SERVICE, PATH, SERVICE, "Notify", body)?;
    let n = answer.first().and_then(Value::number).ok_or("no number")? as u32;
    shown().insert(n, Arc::new(hear));
    Ok(n)
}
pub fn close(n: u32) {
    shown().remove(&n);
    later(move || {
        if let Some(b) = service() {
            let _ = b.call(SERVICE, PATH, SERVICE, "CloseNotification", vec![Value::U32(n)]);
        }
    });
}
