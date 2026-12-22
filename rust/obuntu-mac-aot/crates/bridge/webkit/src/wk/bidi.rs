//! WebDriver BiDi client: one connection to one browser process.
//!
//! Requests can be waited for (`call`) or only sent (`tell`, for replies made on the reader thread,
//! which must not wait for itself). Events go to the handler of their browsing context;
//! messages from injected scripts go to the handler of their channel, because they may come
//! from any frame inside a web view.

use super::driver::json::Json;
use super::driver::ws::{self, Message, WsWriter};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

pub fn debug() -> bool {
    static D: OnceLock<bool> = OnceLock::new();
    *D.get_or_init(|| std::env::var_os("OBUNTU_MAC_WEB_DEBUG").is_some())
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

type Handler = Arc<dyn Fn(&str, &Json) + Send + Sync>;
/// Sent to every handler when the browser goes away.
pub const DISCONNECTED: &str = "obuntu.disconnected";

pub struct Bidi {
    writer: WsWriter,
    next: AtomicU64,
    pending: Mutex<HashMap<u64, Sender<Result<Json, String>>>>,
    /// By browsing context id, and by script channel name.
    handlers: Mutex<HashMap<String, Handler>>,
    pub alive: AtomicBool,
}

pub fn context_target(context: &str) -> Json {
    Json::obj().with("context", context)
}

impl Bidi {
    pub fn connect(url: &str) -> Result<Arc<Bidi>, String> {
        let (mut reader, writer) = ws::connect(url, Duration::from_secs(10))?;
        let b = Arc::new(Bidi {
            writer,
            next: AtomicU64::new(1),
            pending: Mutex::default(),
            handlers: Mutex::default(),
            alive: AtomicBool::new(true),
        });
        let me = b.clone();
        std::thread::Builder::new()
            .name("bidi-reader".into())
            .spawn(move || {
                while let Ok(m) = reader.read_message() {
                    match m {
                        Message::Text(t) => me.received(&t),
                        Message::Binary(_) => {}
                        Message::Close(..) => break,
                    }
                }
                me.alive.store(false, Ordering::SeqCst);
                for (_, tx) in lock(&me.pending).drain() {
                    let _ = tx.send(Err("browser connection closed".into()));
                }
                let all: Vec<Handler> = lock(&me.handlers).values().cloned().collect();
                for h in all {
                    h(DISCONNECTED, &Json::Null);
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(b)
    }

    fn received(&self, text: &str) {
        if debug() {
            eprintln!("bidi <- {}", text.chars().take(600).collect::<String>());
        }
        let Ok(j) = Json::parse(text) else { return };
        if let Some(id) = j.get("id").and_then(|v| v.as_f64()) {
            if let Some(tx) = lock(&self.pending).remove(&(id as u64)) {
                let failed = j.str_of("type") == "error" || j.get("error").is_some();
                let _ = tx.send(if failed { Err(format!("{}: {}", j.str_of("error"), j.str_of("message"))) } else { Ok(j.at("result").clone()) });
            }
            return;
        }
        if j.str_of("type") != "event" {
            return;
        }
        let (method, p) = (j.str_of("method"), j.at("params"));
        let handler = |key: &str| lock(&self.handlers).get(key).cloned();
        if method == "script.message" {
            if let Some(h) = handler(&p.str_of("channel")) {
                h(&method, p);
            }
            return;
        }
        // A window opened by a page belongs to the web view that shows the page.
        let key = match p.at("originalOpener").as_str() {
            Some(opener) if method == "browsingContext.contextCreated" => opener.to_owned(),
            _ => p.str_of("context"),
        };
        match handler(&key) {
            Some(h) => h(&method, p),
            // An intercepted request nobody else will answer (made by a frame, for example).
            None if p.at("isBlocked").as_bool() == Some(true) => self.let_through(&method, p),
            None => {}
        }
    }

    /// Lets a blocked request or response continue unchanged.
    pub fn let_through(&self, event: &str, p: &Json) {
        let method = match event {
            "network.beforeRequestSent" => "network.continueRequest",
            "network.responseStarted" => "network.continueResponse",
            _ => return,
        };
        self.tell(method, Json::obj().with("request", p.at("request").str_of("request")));
    }

    /// Routes the events of a browsing context, or the messages of a channel, to `f`.
    pub fn route(&self, key: &str, f: impl Fn(&str, &Json) + Send + Sync + 'static) {
        lock(&self.handlers).insert(key.to_owned(), Arc::new(f));
    }
    pub fn unroute(&self, key: &str) {
        lock(&self.handlers).remove(key);
    }

    fn send(&self, id: u64, method: &str, params: Json) -> Result<(), String> {
        let msg = Json::obj().with("id", id).with("method", method).with("params", params).to_string();
        if debug() {
            eprintln!("bidi -> {}", msg.chars().take(600).collect::<String>());
        }
        self.writer.send_text(&msg)
    }

    /// Sends a command without waiting for its result.
    pub fn tell(&self, method: &str, params: Json) {
        let _ = self.send(self.next.fetch_add(1, Ordering::SeqCst), method, params);
    }

    pub fn call_timeout(&self, method: &str, params: Json, timeout: Duration) -> Result<Json, String> {
        if !self.alive.load(Ordering::SeqCst) {
            return Err("browser connection closed".into());
        }
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = channel();
        lock(&self.pending).insert(id, tx);
        let result = self.send(id, method, params).and_then(|_| rx.recv_timeout(timeout).unwrap_or_else(|_| Err(format!("{method}: timed out"))));
        lock(&self.pending).remove(&id);
        result
    }

    pub fn call(&self, method: &str, params: Json) -> Result<Json, String> {
        self.call_timeout(method, params, Duration::from_secs(60))
    }

    /// Evaluates an expression in a page and returns its result value.
    pub fn evaluate(&self, context: &str, expression: &str) -> Result<Json, String> {
        let p = Json::obj().with("expression", expression).with("target", context_target(context)).with("awaitPromise", false);
        Ok(self.call("script.evaluate", p)?.at("result").at("value").clone())
    }
}
