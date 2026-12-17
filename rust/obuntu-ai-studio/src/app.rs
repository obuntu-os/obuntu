//! The Obuntu AI window: work list (left), the open thread (right), the
//! composer, and the paid-allowance strip along the bottom.
//!
//! All state lives in the backend; this view only mirrors it. Every backend
//! call runs on the background executor; the live view is one
//! `threads watch --jsonl` child, stopped while the window is hidden.

use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::BufReader;
use std::ops::Range;
use std::process::Child;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    actions, deferred, div, prelude::*, px, AnyElement, App, ClickEvent, ClipboardItem, Context,
    Entity, FocusHandle, Focusable, FontStyle, FontWeight, HighlightStyle, InteractiveText,
    PathPromptOptions, ScrollHandle, SharedString, StrikethroughStyle, StyledText, Task,
    UnderlineStyle, Window, WindowVisibility,
};
use obuntu_ai_core::cli::{Backend, BackendError};
use obuntu_ai_core::stream::{StreamItem, WatchReader};
use obuntu_ai_core::theme::Palette;
use obuntu_ai_core::usage::{parse_usage, UsageChip};
use obuntu_ai_core::*;

use crate::input::{InputColors, TextInput};
use crate::rich::{self, Block, InlineSpan, TableAlign};
use crate::theme::Theme;

actions!(
    obuntu_ai,
    [NewThread, Submit, SendNow, SwitchModel, Dismiss, FocusNext, FocusPrev, Refresh, Quit]
);

const USAGE_EVERY: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PickerFor {
    Composer,
    Switch,
    Pin,
}

/// The Import panel: sessions another AI tool has, picked one by one (read-only, nothing is changed there).
struct ImportState {
    source: &'static str,
    loading: bool,
    importing: bool,
    list: Option<ImportList>,
    error: Option<String>,
    picked: HashSet<String>,
}

#[derive(Clone)]
enum Notice {
    Info(String),
    Error(String),
}

pub struct Studio {
    backend: Arc<Backend>,
    theme: Theme,
    focus: FocusHandle,

    threads: Vec<ThreadSummary>,
    selected: Option<String>,
    current: Option<Thread>,
    open_diffs: HashSet<u64>,
    accounts: Vec<Account>,
    providers: Vec<ProviderChoice>,
    usage: Vec<UsageChip>,
    usage_note: Option<String>,

    /// Set when the backend is missing or `threads list` fails.
    backend_problem: Option<BackendError>,
    notice: Option<Notice>,
    busy: Option<String>,
    confirm_discard: bool,
    loaded_once: bool,

    composer: Entity<TextInput>,
    model_input: Entity<TextInput>,
    folder_input: Entity<TextInput>,
    search_input: Entity<TextInput>,
    route: Route,
    sandbox: bool,
    new_mode: bool,
    sidebar_open: bool,
    html_toggles: HashSet<String>,
    copied_key: Option<String>,
    import: Option<ImportState>,
    picker: Option<PickerFor>,
    picker_focus: FocusHandle,

    visible: bool,
    watch: Option<Child>,
    watch_task: Option<Task<()>>,
    watch_retry: Option<Task<()>>,
    usage_task: Option<Task<()>>,
    list_refresh: Option<Task<()>>,
    scroll: ScrollHandle,
    _subs: Vec<gpui::Subscription>,
}

fn input_colors(t: &Theme) -> InputColors {
    InputColors { fg: t.fg, placeholder: t.muted.opacity(0.75), caret: t.accent, selection: t.accent.opacity(0.3) }
}

pub fn load_theme(cx: &App) -> Theme {
    let names: HashSet<String> = cx.text_system().all_font_names().into_iter().collect();
    Theme::from_palette(&Palette::load(), |f| names.contains(f))
}

fn now_epoch() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn home() -> String {
    std::env::var("HOME").unwrap_or_else(|_| "/".into())
}

/// "/home/u/src/app" -> "~/src/app".
fn tilde(path: &str) -> String {
    let h = home();
    match path.strip_prefix(&h) {
        Some(rest) if !h.is_empty() && h != "/" => format!("~{rest}"),
        _ => path.to_string(),
    }
}

fn untilde(path: &str) -> String {
    let p = path.trim();
    match p.strip_prefix('~') {
        Some(rest) => format!("{}{rest}", home()),
        None => p.to_string(),
    }
}

fn provider_name(p: &str) -> String {
    match provider_family(p) {
        "claude" => "Claude".into(),
        "codex" => "Codex".into(),
        "gemini" => "Gemini".into(),
        "antigravity" | "agy" => "Antigravity".into(),
        "opencode" => "OpenCode".into(),
        "ollama" => "Ollama".into(),
        "" => "Auto".into(),
        other => {
            let mut c = other.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        }
    }
}

impl Studio {
    pub fn new(backend: Backend, theme: Theme, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let ic = input_colors(&theme);
        let composer = cx.new(|cx| TextInput::new(cx, "Ask anything or describe a task  ·  Alt+Space to speak", ic));
        let model_input = cx.new(|cx| TextInput::new(cx, "default model", ic));
        let folder_input = cx.new(|cx| TextInput::new(cx, "project folder", ic));
        let search_input = cx.new(|cx| TextInput::new(cx, "Search threads…", ic));
        let start_dir = std::env::current_dir()
            .ok()
            .map(|p| p.display().to_string())
            .filter(|p| p != "/")
            .unwrap_or_else(home);
        folder_input.update(cx, |i, cx| i.set_text(tilde(&start_dir), cx));

        let subs = vec![
            cx.observe(&search_input, |_, _, cx| cx.notify()),
            cx.observe_window_visibility(window, |this, vis, _w, cx| this.set_visible(vis == WindowVisibility::Visible, cx)),
            cx.observe_window_activation(window, |this, w, cx| {
                if w.is_window_active() {
                    // Theme changes (obuntu-theme-set) are picked up on focus: no file watcher.
                    this.reload_theme(cx);
                    if !this.visible {
                        this.set_visible(true, cx);
                    }
                }
            }),
        ];
        let quit = cx.on_app_quit(|this: &mut Self, _cx| {
            this.stop_watch();
            async {}
        });
        let mut subs = subs;
        subs.push(quit);
        let focus = cx.focus_handle();
        let mut this = Studio {
            backend: Arc::new(backend),
            theme,
            focus,
            threads: Vec::new(),
            selected: None,
            current: None,
            open_diffs: HashSet::new(),
            accounts: Vec::new(),
            providers: Vec::new(),
            usage: Vec::new(),
            usage_note: None,
            backend_problem: None,
            notice: None,
            busy: None,
            confirm_discard: false,
            loaded_once: false,
            composer,
            model_input,
            folder_input,
            search_input,
            route: Route::auto(),
            sandbox: true,
            new_mode: false,
            sidebar_open: true,
            html_toggles: HashSet::new(),
            copied_key: None,
            import: None,
            picker: None,
            picker_focus: cx.focus_handle(),
            visible: true,
            watch: None,
            watch_task: None,
            watch_retry: None,
            usage_task: None,
            list_refresh: None,
            scroll: ScrollHandle::new(),
            _subs: subs,
        };
        this.wake(cx);
        let ch = this.composer.read(cx).focus_handle.clone();
        window.focus(&ch, cx);
        this
    }

    // ------------------------------------------------------------ lifecycle

    fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if visible == self.visible {
            return;
        }
        self.visible = visible;
        if visible {
            self.wake(cx);
        } else {
            // Hidden: no polling, no live stream. Everything is re-read on return.
            self.stop_watch();
            self.usage_task = None;
            self.watch_retry = None;
        }
    }

    fn wake(&mut self, cx: &mut Context<Self>) {
        self.refresh_list(cx);
        self.load_accounts(cx);
        self.reload_current(cx);
        self.start_watch(cx);
        self.start_usage(cx);
    }

    fn reload_theme(&mut self, cx: &mut Context<Self>) {
        let t = load_theme(cx);
        let ic = input_colors(&t);
        for i in [&self.composer, &self.model_input, &self.folder_input, &self.search_input] {
            i.update(cx, |i, cx| {
                i.colors = ic;
                cx.notify();
            });
        }
        self.theme = t;
        cx.notify();
    }

    /// Run `job` on the background executor, then `done` on the UI thread.
    fn bg<T: Send + 'static>(
        &self,
        cx: &mut Context<Self>,
        job: impl FnOnce(&Backend) -> T + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) {
        let be = self.backend.clone();
        let task = cx.background_spawn(async move { job(&be) });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |s, cx| {
                done(s, r, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_list(&mut self, cx: &mut Context<Self>) {
        self.bg(cx, |b| b.list_threads(), |s, r, cx| {
            s.loaded_once = true;
            match r {
                Ok(mut list) => {
                    list.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
                    s.threads = list;
                    s.backend_problem = None;
                    if s.selected.is_none() && !s.new_mode && s.import.is_none() && s.current.is_none() {
                        if let Some(first) = s.threads.iter().find(|t| t.needs_user.on).or(s.threads.first()) {
                            let id = first.id.clone();
                            s.open_thread(id, cx);
                        } else {
                            s.new_mode = true;
                        }
                    }
                }
                Err(e) => s.backend_problem = Some(e),
            }
        });
    }

    /// Coalesce bursts of live events into one list refresh.
    fn refresh_list_soon(&mut self, cx: &mut Context<Self>) {
        if self.list_refresh.is_some() {
            return;
        }
        self.list_refresh = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(300)).await;
            let _ = this.update(cx, |s, cx| {
                s.list_refresh = None;
                s.refresh_list(cx);
            });
        }));
    }

    fn load_accounts(&mut self, cx: &mut Context<Self>) {
        self.bg(cx, |b| (b.providers(), b.accounts()), |s, (p, a), _| {
            if let Ok(p) = p {
                s.providers = p;
            }
            if let Ok(a) = a {
                s.accounts = a;
            }
        });
    }

    fn start_usage(&mut self, cx: &mut Context<Self>) {
        let be = self.backend.clone();
        self.usage_task = Some(cx.spawn(async move |this, cx| loop {
            let b = be.clone();
            let r = cx.background_spawn(async move { b.usage_raw() }).await;
            let keep = this
                .update(cx, |s, cx| {
                    match r {
                        Ok(v) => {
                            s.usage = parse_usage(&v);
                            s.usage_note = None;
                        }
                        Err(BackendError::NotInstalled(_)) => s.usage_note = Some("Usage: obuntu-ai-usage not installed".into()),
                        Err(e) => s.usage_note = Some(format!("Usage unavailable: {e}")),
                    }
                    cx.notify();
                    s.visible
                })
                .unwrap_or(false);
            if !keep {
                break;
            }
            cx.background_executor().timer(USAGE_EVERY).await;
        }));
    }

    // ------------------------------------------------------------ live view

    fn start_watch(&mut self, cx: &mut Context<Self>) {
        // GPUI's deterministic test scheduler rejects wake-ups from a real OS
        // thread, so unit tests never start the live `obuntu-ai watch` reader
        // (the stream parser is covered by WatchReader's own tests).
        if self.watch.is_some() || cfg!(test) {
            return;
        }
        let child = match self.backend.watch() {
            Ok(c) => c,
            Err(_) => return, // list refresh reports the problem
        };
        let mut child = child;
        let Some(stdout) = child.stdout.take() else { return };
        let (tx, rx) = async_channel::unbounded::<StreamItem>();
        let _ = std::thread::Builder::new().name("watch".into()).spawn(move || {
            for item in WatchReader::new(BufReader::new(stdout)) {
                if tx.send_blocking(item).is_err() {
                    break;
                }
            }
        });
        self.watch = Some(child);
        self.watch_task = Some(cx.spawn(async move |this, cx| {
            while let Ok(item) = rx.recv().await {
                if this.update(cx, |s, cx| s.on_watch(item, cx)).is_err() {
                    return;
                }
            }
            let _ = this.update(cx, |s, cx| s.on_watch_ended(cx));
        }));
    }

    fn stop_watch(&mut self) {
        if let Some(mut c) = self.watch.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        self.watch_task = None;
    }

    fn on_watch(&mut self, item: StreamItem, cx: &mut Context<Self>) {
        let StreamItem::Line(w) = item else { return };
        if let Some(cur) = self.current.as_mut() {
            if cur.summary.id == w.thread_id {
                let last = cur.events.last().map(|e| e.seq).unwrap_or(0);
                if w.event.seq == 0 || w.event.seq > last {
                    cur.events.push(w.event);
                    self.scroll.scroll_to_bottom();
                }
            }
        }
        self.refresh_list_soon(cx);
        cx.notify();
    }

    fn on_watch_ended(&mut self, cx: &mut Context<Self>) {
        self.stop_watch();
        if !self.visible {
            return;
        }
        // Backend restarted or crashed: try again shortly, without spinning.
        self.watch_retry = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(5)).await;
            let _ = this.update(cx, |s, cx| {
                s.watch_retry = None;
                if s.visible {
                    s.start_watch(cx);
                }
            });
        }));
    }

    // ------------------------------------------------------------ actions

    pub fn open_thread(&mut self, id: String, cx: &mut Context<Self>) {
        self.import = None;
        if self.selected.as_deref() != Some(&id) {
            self.open_diffs.clear();
            self.confirm_discard = false;
            self.current = None;
        }
        self.selected = Some(id);
        self.new_mode = false;
        self.picker = None;
        self.composer.update(cx, |i, cx| i.set_placeholder("Reply, or ask for a follow-up  ·  Alt+Space to speak", cx));
        self.reload_current(cx);
        cx.notify();
    }

    fn reload_current(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else { return };
        let want = id.clone();
        self.bg(cx, move |b| b.show_thread(&id), move |s, r, _| {
            if s.selected.as_deref() != Some(want.as_str()) {
                return;
            }
            match r {
                Ok(t) => {
                    // Open the newest diff so the result is visible at once.
                    if s.current.is_none() {
                        if let Some(e) = t.events.iter().rev().find(|e| e.kind == EventKind::Diff) {
                            s.open_diffs.insert(e.seq);
                        }
                    }
                    s.current = Some(t);
                    s.scroll.scroll_to_bottom();
                }
                Err(e) => s.notice = Some(Notice::Error(e.to_string())),
            }
        });
    }

    fn new_thread(&mut self, _: &NewThread, window: &mut Window, cx: &mut Context<Self>) {
        self.import = None;
        self.new_mode = true;
        self.selected = None;
        self.current = None;
        self.picker = None;
        self.notice = None;
        self.route = Route::auto();
        self.composer.update(cx, |i, cx| i.set_placeholder("Describe the job  ·  Alt+Space to speak", cx));
        let fh = self.composer.read(cx).focus_handle.clone();
        window.focus(&fh, cx);
        cx.notify();
    }

    fn submit(&mut self, _: &Submit, window: &mut Window, cx: &mut Context<Self>) {
        // Enter in the composer sends; in the side fields it jumps back to the composer.
        let composer_focused = self.composer.read(cx).focus_handle.is_focused(window);
        if composer_focused {
            self.send(window, cx);
        } else {
            let fh = self.composer.read(cx).focus_handle.clone();
            window.focus(&fh, cx);
        }
    }

    fn send_now(&mut self, _: &SendNow, window: &mut Window, cx: &mut Context<Self>) {
        self.send(window, cx);
    }

    fn send(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let prompt = self.composer.read(cx).text().trim().to_string();
        if prompt.is_empty() || self.busy.is_some() {
            return;
        }
        let model = self.model_input.read(cx).text().trim().to_string();
        let mut route = self.route.clone();
        if !model.is_empty() {
            route.model = Some(model);
        }
        if self.new_mode || self.selected.is_none() {
            let folder = untilde(self.folder_input.read(cx).text());
            if folder.is_empty() || !std::path::Path::new(&folder).is_dir() {
                self.notice = Some(Notice::Error(format!("Pick a project folder that exists (\"{}\" doesn't).", tilde(&folder))));
                cx.notify();
                return;
            }
            let sandbox = self.sandbox;
            self.busy = Some("Starting…".into());
            self.bg(cx, move |b| b.new_thread(&folder, &prompt, &route, sandbox), |s, r, cx| {
                s.busy = None;
                match r {
                    Ok(n) if !n.id.is_empty() => {
                        s.composer.update(cx, |i, cx| i.set_text("", cx));
                        s.notice = None;
                        s.open_thread(n.id, cx);
                        s.refresh_list(cx);
                    }
                    Ok(_) => s.notice = Some(Notice::Error("The backend didn't return a thread id.".into())),
                    Err(e) => s.notice = Some(Notice::Error(e.to_string())),
                }
            });
        } else if let Some(id) = self.selected.clone() {
            // A thread that is working takes the message after its current run (Steer interrupts instead).
            let working = self.current.as_ref().map(|c| c.summary.state_class() == StatusClass::Working).unwrap_or(false);
            self.busy = Some(if working { "Queueing…" } else { "Sending…" }.into());
            self.bg(cx, move |b| if working { b.queue_or_steer("queue", &id, &prompt) } else { b.send(&id, &prompt) }, |s, r, cx| {
                s.busy = None;
                match r {
                    Ok(()) => {
                        s.composer.update(cx, |i, cx| i.set_text("", cx));
                        s.notice = None;
                        s.reload_current(cx);
                    }
                    Err(e) => s.notice = Some(Notice::Error(e.to_string())),
                }
            });
        }
        cx.notify();
    }

    fn switch_model(&mut self, _: &SwitchModel, window: &mut Window, cx: &mut Context<Self>) {
        let mode = if self.selected.is_some() && !self.new_mode { PickerFor::Switch } else { PickerFor::Composer };
        self.toggle_picker(mode, window, cx);
    }

    fn toggle_picker(&mut self, mode: PickerFor, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker == Some(mode) {
            self.picker = None;
        } else {
            self.picker = Some(mode);
            if self.accounts.is_empty() && self.providers.is_empty() {
                self.load_accounts(cx);
            }
            window.focus(&self.picker_focus, cx);
            // First tab stop inside the picker.
            window.focus_next(cx);
        }
        cx.notify();
    }

    fn dismiss(&mut self, _: &Dismiss, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker.take().is_some() || self.confirm_discard {
            self.confirm_discard = false;
            let fh = self.composer.read(cx).focus_handle.clone();
            window.focus(&fh, cx);
        } else if self.notice.take().is_some() {
        } else if self.new_mode && !self.threads.is_empty() {
            self.new_mode = false;
            if let Some(t) = self.threads.first() {
                let id = t.id.clone();
                self.open_thread(id, cx);
            }
        } else {
            // Nothing open: Esc closes the window. Threads keep running in the backend.
            window.remove_window();
        }
        cx.notify();
    }

    fn focus_next(&mut self, _: &FocusNext, window: &mut Window, cx: &mut Context<Self>) {
        window.focus_next(cx);
    }
    fn focus_prev(&mut self, _: &FocusPrev, window: &mut Window, cx: &mut Context<Self>) {
        window.focus_prev(cx);
    }
    fn refresh(&mut self, _: &Refresh, _: &mut Window, cx: &mut Context<Self>) {
        self.notice = None;
        self.wake(cx);
    }

    fn pick_route(&mut self, route: Route, window: &mut Window, cx: &mut Context<Self>) {
        let mode = self.picker.take().unwrap_or(PickerFor::Composer);
        let model = self.model_input.read(cx).text().trim().to_string();
        let mut r = route;
        if r.model.is_none() && !model.is_empty() && !r.is_auto() {
            r.model = Some(model);
        }
        match (mode, self.selected.clone()) {
            (PickerFor::Switch, Some(id)) => {
                self.busy = Some("Switching…".into());
                self.bg(cx, move |b| b.switch(&id, &r), |s, res, cx| {
                    s.busy = None;
                    match res {
                        Ok(()) => s.reload_current(cx),
                        Err(e) => s.notice = Some(Notice::Error(e.to_string())),
                    }
                    s.refresh_list_soon(cx);
                });
            }
            (PickerFor::Pin, Some(id)) => {
                self.bg(cx, move |b| if r.is_auto() { b.unpin(&id) } else { b.pin(&id, &r) }, |s, res, cx| {
                    match res {
                        Ok(()) => s.notice = Some(Notice::Info("Route updated.".into())),
                        Err(e) => s.notice = Some(Notice::Error(e.to_string())),
                    }
                    s.reload_current(cx);
                    s.refresh_list_soon(cx);
                });
            }
            _ => self.route = r,
        }
        let fh = self.composer.read(cx).focus_handle.clone();
        window.focus(&fh, cx);
        cx.notify();
    }

    fn thread_verb(&mut self, verb: &'static str, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else { return };
        if verb == "discard" && !self.confirm_discard {
            self.confirm_discard = true;
            cx.notify();
            return;
        }
        self.confirm_discard = false;
        self.busy = Some(
            match verb {
                "cancel" => "Cancelling…",
                "settle" => "Settling…",
                "retry" => "Retrying on a larger model…",
                "stop" => "Stopping…",
                "apply" => "Applying changes…",
                "discard" => "Discarding…",
                _ => "Working…",
            }
            .into(),
        );
        self.bg(cx, move |b| if matches!(verb, "cancel" | "settle" | "retry" | "archive" | "unarchive") { b.orchestrate(verb, &id) } else { b.simple(verb, &id) }, move |s, r, cx| {
            s.busy = None;
            match r {
                Ok(()) => {
                    s.notice = Some(Notice::Info(
                        match verb {
                            "apply" => "Changes applied to your project folder.",
                            "discard" => "Sandbox changes discarded.",
                            "stop" => "Stopped.",
                            "cancel" => "Cancelled the thread and its sub-threads.",
                            "settle" => "Settled: archived, sandbox freed.",
                            "retry" => "Running again on a larger model.",
                            _ => "Done.",
                        }
                        .into(),
                    ))
                }
                Err(e) => s.notice = Some(Notice::Error(e.to_string())),
            }
            s.reload_current(cx);
            s.refresh_list_soon(cx);
        });
        cx.notify();
    }

    /// Composer text -> a sub-thread of the open thread (cheapest model that can do it).
    fn delegate_composer(&mut self, cx: &mut Context<Self>) {
        let prompt = self.composer.read(cx).text().trim().to_string();
        let Some(id) = self.selected.clone() else { return };
        if prompt.is_empty() || self.busy.is_some() {
            self.notice = Some(Notice::Error("Write the sub-task in the box below first.".into()));
            cx.notify();
            return;
        }
        self.busy = Some("Starting the sub-thread…".into());
        self.bg(cx, move |b| b.delegate(&id, &prompt, "auto"), |s, r, cx| {
            s.busy = None;
            match r {
                Ok(_) => {
                    s.composer.update(cx, |i, cx| i.set_text("", cx));
                    s.notice = Some(Notice::Info("Sub-thread started. Its report comes back to this thread.".into()));
                    s.reload_current(cx);
                    s.refresh_list_soon(cx);
                }
                Err(e) => s.notice = Some(Notice::Error(e.to_string())),
            }
        });
        cx.notify();
    }

    /// Composer text -> interrupt the running thread now and continue with it.
    fn steer_composer(&mut self, cx: &mut Context<Self>) {
        let prompt = self.composer.read(cx).text().trim().to_string();
        let Some(id) = self.selected.clone() else { return };
        if prompt.is_empty() || self.busy.is_some() {
            return;
        }
        self.busy = Some("Steering…".into());
        self.bg(cx, move |b| b.queue_or_steer("steer", &id, &prompt), |s, r, cx| {
            s.busy = None;
            match r {
                Ok(()) => {
                    s.composer.update(cx, |i, cx| i.set_text("", cx));
                    s.notice = None;
                    s.reload_current(cx);
                }
                Err(e) => s.notice = Some(Notice::Error(e.to_string())),
            }
        });
        cx.notify();
    }

    fn open_import(&mut self, cx: &mut Context<Self>) {
        self.new_mode = false;
        self.selected = None;
        self.current = None;
        self.picker = None;
        self.notice = None;
        self.load_import(IMPORT_SOURCES[0].0, cx);
    }

    fn load_import(&mut self, source: &'static str, cx: &mut Context<Self>) {
        self.import = Some(ImportState { source, loading: true, importing: false, list: None, error: None, picked: HashSet::new() });
        self.bg(cx, move |b| b.import_list(source), move |s, r, _cx| {
            if let Some(im) = s.import.as_mut().filter(|im| im.source == source) {
                im.loading = false;
                match r {
                    Ok(l) => im.list = Some(l),
                    Err(e) => im.error = Some(e.to_string()),
                }
            }
        });
        cx.notify();
    }

    fn run_import(&mut self, cx: &mut Context<Self>) {
        let Some(im) = self.import.as_mut() else { return };
        if im.picked.is_empty() || im.importing {
            return;
        }
        im.importing = true;
        let source = im.source;
        let mut ids: Vec<String> = im.picked.iter().cloned().collect();
        ids.sort();
        self.bg(cx, move |b| b.import_sessions(source, &ids), |s, r, cx| match r {
            Ok(res) => {
                let first = res.imported.first().and_then(|v| v.get("id")).and_then(|v| v.as_str()).map(str::to_string);
                let redacted: u64 = res.imported.iter().filter_map(|v| v.get("redacted").and_then(|x| x.as_u64())).sum();
                let msg = format!(
                    "Imported {} thread{}{}{}",
                    res.imported.len(),
                    if res.imported.len() == 1 { "" } else { "s" },
                    if redacted > 0 { format!(" ({redacted} secrets removed)") } else { String::new() },
                    if res.failed.is_empty() { String::new() } else { format!("; {} could not be imported", res.failed.len()) },
                );
                s.import = None;
                s.notice = Some(if res.failed.is_empty() { Notice::Info(msg) } else { Notice::Error(msg) });
                s.refresh_list(cx);
                if let Some(id) = first {
                    s.open_thread(id, cx);
                }
            }
            Err(e) => {
                if let Some(im) = s.import.as_mut() {
                    im.importing = false;
                }
                s.notice = Some(Notice::Error(e.to_string()));
            }
        });
        cx.notify();
    }

    fn browse_folder(&mut self, cx: &mut Context<Self>) {
        // xdg-desktop-portal file chooser (no terminal); the text field still works without it.
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Use this folder".into()),
        });
        cx.spawn(async move |this, cx| {
            let res = rx.await;
            let _ = this.update(cx, |s, cx| match res {
                Ok(Ok(Some(paths))) => {
                    if let Some(p) = paths.first() {
                        let t = tilde(&p.display().to_string());
                        s.folder_input.update(cx, |i, cx| i.set_text(t, cx));
                    }
                }
                Ok(Err(e)) => s.notice = Some(Notice::Error(format!("Folder picker unavailable ({e}); type the path instead."))),
                _ => {}
            });
        })
        .detach();
    }

    fn open_folder(&mut self, cx: &mut Context<Self>) {
        if let Some(t) = &self.current {
            let p = std::path::PathBuf::from(&t.summary.project);
            if p.is_dir() {
                cx.open_with_system(&p);
            } else {
                self.notice = Some(Notice::Error(format!("{} isn't there any more.", tilde(&t.summary.project))));
            }
        }
    }

    fn sign_in(&mut self, id: String, cx: &mut Context<Self>) {
        self.picker = None;
        self.notice = Some(Notice::Info("Sign-in started in the top-bar panel.".into()));
        self.bg(cx, move |b| b.signin_account(&id), |s, r, cx| {
            if let Err(e) = r {
                s.notice = Some(Notice::Error(e.to_string()));
            }
            s.load_accounts(cx);
        });
    }

    fn add_account(&mut self, provider: String, cx: &mut Context<Self>) {
        self.picker = None;
        self.notice = Some(Notice::Info(format!("Adding another {} account: finish sign-in in the top-bar panel.", provider_name(&provider))));
        self.bg(cx, move |b| b.add_account(&provider), |s, r, cx| {
            if let Err(e) = r {
                s.notice = Some(Notice::Error(e.to_string()));
            }
            s.load_accounts(cx);
        });
    }

    // ------------------------------------------------------------ rendering

    fn route_label(&self, r: &Route) -> String {
        if r.is_auto() {
            return "Auto (recommended)".into();
        }
        let acct = r
            .account
            .as_ref()
            .and_then(|a| self.accounts.iter().find(|x| &x.id == a))
            .map(|a| a.label.clone())
            .unwrap_or_else(|| provider_name(r.provider.as_deref().unwrap_or("")));
        match &r.model {
            Some(m) if !m.is_empty() => format!("{acct} · {m}"),
            _ => acct,
        }
    }

    fn copy_text(&mut self, key: String, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.copied_key = Some(key.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(1600)).await;
            let _ = this.update(cx, |s, cx| {
                if s.copied_key.as_deref() == Some(key.as_str()) {
                    s.copied_key = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    #[cfg(test)]
    fn toggle_html_mode(&mut self, key: String, cx: &mut Context<Self>) {
        if !self.html_toggles.remove(&key) {
            self.html_toggles.insert(key);
        }
        cx.notify();
    }

    fn open_html_preview(&mut self, raw_html: &str, cx: &mut Context<Self>) {
        let doc = rich::build_standalone_html_preview(
            raw_html,
            &self.theme.bg_hex,
            &self.theme.fg_hex,
            &self.theme.surface_hex,
            &self.theme.border_hex,
            &self.theme.accent_hex,
        );
        let mut hasher = DefaultHasher::new();
        doc.hash(&mut hasher);
        let path = std::env::temp_dir().join(format!("obuntu-ai-studio-preview-{:016x}.html", hasher.finish()));
        if let Err(e) = std::fs::write(&path, doc) {
            self.notice = Some(Notice::Error(format!("Couldn't save HTML preview: {e}")));
            cx.notify();
            return;
        }
        cx.open_with_system(&path);
    }

    fn filtered_threads(&self, cx: &App) -> Vec<ThreadSummary> {
        let needle = self.search_input.read(cx).text().trim().to_ascii_lowercase();
        if needle.is_empty() {
            return self.threads.clone();
        }
        self.threads
            .iter()
            .filter(|th| {
                th.display_title().to_ascii_lowercase().contains(&needle)
                    || th.project.to_ascii_lowercase().contains(&needle)
                    || th.group.to_ascii_lowercase().contains(&needle)
                    || th.provider_label.to_ascii_lowercase().contains(&needle)
                    || th.model.to_ascii_lowercase().contains(&needle)
                    || th.state_label().to_ascii_lowercase().contains(&needle)
            })
            .cloned()
            .collect()
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.sidebar_open {
            return div().into_any_element();
        }
        let t = &self.theme;
        let now = now_epoch();
        let filtered = self.filtered_threads(cx);
        let query = self.search_input.read(cx).text().trim().to_string();
        let tree = thread_tree(&filtered);
        let waiting: Vec<&ThreadSummary> = filtered.iter().filter(|x| x.needs_user.on).collect();

        let row = |th: &ThreadSummary, key: &str, depth: usize, cx: &mut Context<Self>| -> AnyElement {
            let sel = self.selected.as_deref() == Some(th.id.as_str()) && !self.new_mode;
            let id = th.id.clone();
            let hover = t.hover();
            div()
                .id(SharedString::from(format!("{key}-{}", th.id)))
                .tab_index(0)
                .relative()
                .flex()
                .items_center()
                .gap_2()
                .h(px(42.))
                .px(px(10.))
                .ml(px(8. + 12. * depth.min(3) as f32))
                .mr(px(8.))
                .rounded(px(8.))
                .border_1()
                .border_color(if sel { t.accent.opacity(0.32) } else { gpui::transparent_black() })
                .when(sel, |d| d.bg(t.selected()))
                .hover(move |s| s.bg(hover))
                .focus_visible({
                    let a = t.accent;
                    move |s| s.border_color(a)
                })
                .cursor_pointer()
                .on_click(cx.listener(move |s, _: &ClickEvent, _, cx| s.open_thread(id.clone(), cx)))
                .when(sel, |d| {
                    d.child(
                        div()
                            .absolute()
                            .left(px(2.))
                            .top(px(8.))
                            .bottom(px(8.))
                            .w(px(3.))
                            .rounded(px(2.))
                            .bg(t.accent),
                    )
                })
                .child(t.dot(t.status(th.state_class())))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.5))
                                .when(sel, |d| d.font_weight(FontWeight::SEMIBOLD))
                                .text_color(if sel { t.fg } else { t.fg.opacity(0.86) })
                                .child(format!("{}{}", if depth > 0 { "↳ " } else { "" }, th.display_title())),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(10.5))
                                .text_color(t.muted)
                                .child(format!(
                                    "{}{}",
                                    th.state_label(),
                                    if th.detail_line().is_empty() { String::new() } else { format!(" · {}", th.detail_line()) }
                                )),
                        ),
                )
                .when(th.needs_user.on, |d| {
                    d.child(
                        div()
                            .flex_none()
                            .px(px(5.))
                            .rounded(px(4.))
                            .bg(t.yellow.opacity(0.16))
                            .text_color(t.yellow)
                            .text_size(px(10.))
                            .child("you"),
                    )
                })
                .child(div().flex_none().text_size(px(10.5)).text_color(t.muted).child(age(&th.updated_at, now)))
                .into_any_element()
        };

        let mut list = div().id("thread-list").flex().flex_col().flex_1().min_h_0().overflow_y_scroll().pb(px(10.));
        if !waiting.is_empty() {
            list = list.child(self.section_label("Needs you", None));
            for th in &waiting {
                list = list.child(row(th, "w", 0, cx));
            }
        }
        for r in &tree {
            match r {
                TreeRow::Group { name, is_project, count, running } => {
                    let label = if *is_project { project_name(name).to_string() } else { name.clone() };
                    let path = if *is_project {
                        Some(tilde(name))
                    } else {
                        Some(format!(
                            "{count} thread{}{}",
                            if *count == 1 { "" } else { "s" },
                            if *running > 0 { format!(" · {running} running") } else { String::new() }
                        ))
                    };
                    list = list.child(self.section_label(&label, path));
                }
                TreeRow::Thread { index, depth } => list = list.child(row(&filtered[*index], "t", *depth, cx)),
            }
        }
        if self.threads.is_empty() && self.backend_problem.is_none() && self.loaded_once {
            list = list.child(
                div().px(px(16.)).py(px(12.)).text_size(px(12.)).text_color(t.muted).child("No threads yet. Start a new chat above."),
            );
        } else if !query.is_empty() && filtered.is_empty() {
            list = list.child(
                div()
                    .px(px(16.))
                    .py(px(12.))
                    .text_size(px(12.))
                    .text_color(t.muted)
                    .child(format!("No threads match \"{query}\".")),
            );
        }

        div()
            .flex()
            .flex_col()
            .w(px(276.))
            .flex_none()
            .h_full()
            .bg(t.surface.opacity(if t.is_dark { 0.45 } else { 0.65 }))
            .border_r_1()
            .border_color(t.border)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .px(px(12.))
                    .pt(px(12.))
                    .pb(px(10.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(div().text_size(px(13.5)).text_color(t.accent).child("✦"))
                                    .child(div().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).child("Obuntu AI")),
                            )
                            .child(t.ghost("import-open", "Import").on_click(cx.listener(|s, _: &ClickEvent, _, cx| s.open_import(cx)))),
                    )
                    .child(
                        t.primary("new-thread", "+ New chat")
                            .w_full()
                            .h(px(32.))
                            .justify_center()
                            .rounded(px(8.))
                            .child(div().text_size(px(10.)).opacity(0.75).child("Ctrl+N"))
                            .on_click(cx.listener(|s, _: &ClickEvent, w, cx| s.new_thread(&NewThread, w, cx))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .h(px(30.))
                            .px(px(10.))
                            .rounded(px(8.))
                            .bg(t.bg.opacity(0.75))
                            .border_1()
                            .border_color(t.border)
                            .text_size(px(12.))
                            .child(div().text_color(t.muted).child("⌕"))
                            .child(self.search_input.clone()),
                    ),
            )
            .child(list)
            .into_any_element()
    }

    fn section_label(&self, text: &str, path: Option<String>) -> impl IntoElement {
        let t = &self.theme;
        div()
            .flex()
            .items_baseline()
            .gap_2()
            .px(px(16.))
            .pt(px(14.))
            .pb(px(4.))
            .child(div().text_size(px(10.5)).font_weight(FontWeight::SEMIBOLD).text_color(t.muted).child(text.to_uppercase()))
            .when_some(path, |d, p| d.child(div().min_w_0().truncate().text_size(px(10.)).text_color(t.muted.opacity(0.7)).child(p)))
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let toggle_btn = t
            .ghost("sidebar-toggle", if self.sidebar_open { "◧" } else { "☰" })
            .px(px(8.))
            .on_click(cx.listener(|s, _: &ClickEvent, _, cx| {
                s.sidebar_open = !s.sidebar_open;
                cx.notify();
            }));
        let bar = div()
            .flex()
            .items_center()
            .gap_3()
            .h(px(54.))
            .px(px(18.))
            .border_b_1()
            .border_color(t.border)
            .flex_none()
            .child(toggle_btn);
        if self.import.is_some() {
            return bar
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child("Import from another AI tool"))
                        .child(div().text_size(px(11.)).text_color(t.muted).child(
                            "Read-only: nothing in those tools' folders is changed. API keys and tokens are removed, tool output is left out.",
                        )),
                )
                .into_any_element();
        }
        if self.new_mode || self.current.is_none() {
            let title = if self.new_mode { "New chat" } else if self.selected.is_some() { "Loading…" } else { "Obuntu AI" };
            return bar
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child(title))
                        .child(div().text_size(px(11.)).text_color(t.muted).child(
                            "Auto picks the best ready AI; sandboxed edits return as a reviewable diff.",
                        )),
                )
                .into_any_element();
        }
        let th = &self.current.as_ref().unwrap().summary;
        let sandboxed = th.sandbox.is_isolated();
        let working = th.state_class() == StatusClass::Working;
        let route = {
            let mut s = if th.provider_label.is_empty() { provider_name(&th.provider) } else { th.provider_label.clone() };
            if !th.account.is_empty() && th.account != th.provider {
                s = self.accounts.iter().find(|a| a.id == th.account).map(|a| a.label.clone()).unwrap_or(s + " · " + &th.account);
            }
            if !th.model.is_empty() {
                s.push_str(" · ");
                s.push_str(&th.model);
            }
            s
        };
        let meta = format!(
            "{} · {} · {}{}",
            tilde(&th.project),
            route,
            if sandboxed { format!("sandbox ({})", th.sandbox.label()) } else { "direct".into() },
            if th.pinned.on { " · pinned" } else { "" }
        );
        let meta = {
            let mut m = meta;
            let own = th.tokens.label();
            if !own.is_empty() {
                m.push_str(&format!(" · {own}"));
            }
            if !th.children.is_empty() {
                m.push_str(&format!(" · {} sub-thread{} ({} in total)", th.children.len(), if th.children.len() == 1 { "" } else { "s" }, th.tokens_total.label()));
            }
            if !th.parent.is_empty() {
                m.push_str(" · sub-thread");
            }
            m
        };
        let discard_label = if self.confirm_discard { "Discard? Click again" } else { "Discard" };
        bar.child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(t.dot(t.status(th.state_class())))
                        .child(div().min_w_0().truncate().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child(th.display_title().to_string()))
                        .child(div().flex_none().text_size(px(11.)).text_color(t.muted).child(th.state_label())),
                )
                .child(div().min_w_0().truncate().text_size(px(11.)).text_color(t.muted).child(meta))
                .when(th.needs_user.on && !th.needs_user.reason.is_empty(), |d| {
                    d.child(div().min_w_0().truncate().text_size(px(11.)).text_color(t.yellow).child(th.needs_user.reason.clone()))
                }),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_1()
                .when(working, |d| d.child(t.ghost("h-stop", "Stop").on_click(cx.listener(|s, _: &ClickEvent, _, cx| s.thread_verb("stop", cx)))))
                .when(working, |d| d.child(t.ghost("h-steer", "Steer").on_click(cx.listener(|s, _: &ClickEvent, _, cx| s.steer_composer(cx)))))
                .when(working || th.status == "waiting" || !th.children.is_empty(), |d| {
                    d.child(t.ghost("h-cancel-all", "Cancel all").on_click(cx.listener(|s, _: &ClickEvent, _, cx| s.thread_verb("cancel", cx))))
                })
                .child(t.ghost("h-subthread", "Sub-thread").on_click(cx.listener(|s, _: &ClickEvent, _, cx| s.delegate_composer(cx))))
                .when(!working && th.status != "waiting", |d| {
                    d.child(t.ghost("h-settle", "Settle").on_click(cx.listener(|s, _: &ClickEvent, _, cx| s.thread_verb("settle", cx))))
                })
                .when(th.state_class() == StatusClass::Failed || th.status == "stopped", |d| {
                    d.child(t.ghost("h-retry", "Retry bigger").on_click(cx.listener(|s, _: &ClickEvent, _, cx| s.thread_verb("retry", cx))))
                })
                .child(
                    t.ghost("h-switch", "Switch")
                        .child(t.kbd("Ctrl+K"))
                        .on_click(cx.listener(|s, _: &ClickEvent, w, cx| s.toggle_picker(PickerFor::Switch, w, cx))),
                )
                .child(t.ghost("h-pin", if th.pinned.on { "Unpin" } else { "Pin" }).on_click(cx.listener(|s, _: &ClickEvent, w, cx| {
                    let pinned = s.current.as_ref().map(|c| c.summary.pinned.on).unwrap_or(false);
                    if pinned {
                        s.pick_route_for_pin_off(cx);
                    } else {
                        s.toggle_picker(PickerFor::Pin, w, cx);
                    }
                })))
                .child(t.ghost("h-folder", "Open folder").on_click(cx.listener(|s, _: &ClickEvent, _, cx| s.open_folder(cx))))
                .when(sandboxed, |d| {
                    d.child(div().w(px(1.)).h(px(18.)).mx(px(4.)).bg(t.border))
                        .child(
                            t.button("h-discard", discard_label)
                                .when(self.confirm_discard, |b| b.border_color(t.red).text_color(t.red))
                                .on_click(cx.listener(|s, _: &ClickEvent, _, cx| s.thread_verb("discard", cx))),
                        )
                        .child(t.primary("h-apply", "Apply").on_click(cx.listener(|s, _: &ClickEvent, _, cx| s.thread_verb("apply", cx))))
                }),
        )
        .into_any_element()
    }

    fn pick_route_for_pin_off(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else { return };
        self.bg(cx, move |b| b.unpin(&id), |s, r, cx| {
            if let Err(e) = r {
                s.notice = Some(Notice::Error(e.to_string()));
            }
            s.reload_current(cx);
            s.refresh_list_soon(cx);
        });
    }

    fn render_problem(&self, e: &BackendError, cx: &mut Context<Self>) -> AnyElement {
        let t = &self.theme;
        let (title, body) = match e {
            BackendError::NotInstalled(_) => (
                "The Obuntu AI backend isn't installed",
                "This window is only the front end. Turn on AI tools in Setup > Apps (or install the obuntu-ai package), then press Retry.".to_string(),
            ),
            other => ("The Obuntu AI backend isn't answering", other.to_string()),
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .items_center()
            .justify_center()
            .gap_3()
            .p(px(32.))
            .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(title))
            .child(div().max_w(px(520.)).text_size(px(12.5)).text_color(t.muted).text_center().child(body))
            .child(t.button("retry", "Retry").child(t.kbd("Ctrl+R")).on_click(cx.listener(|s, _: &ClickEvent, _, cx| {
                s.backend_problem = None;
                s.wake(cx);
            })))
            .into_any_element()
    }

    fn render_timeline(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = &self.theme;
        let mut col = div().flex().flex_col().gap(px(16.)).px(px(28.)).py(px(22.)).max_w(px(800.)).w_full();
        if let Some(th) = &self.current {
            let who = if th.summary.provider_label.is_empty() { provider_name(&th.summary.provider) } else { th.summary.provider_label.clone() };
            for ev in &th.events {
                col = col.child(self.render_event(ev, &who, cx));
            }
            if th.events.is_empty() {
                col = col.child(div().text_color(t.muted).text_size(px(12.)).child("Nothing here yet."));
            }
        } else if self.new_mode {
            col = col.child(self.render_new_hints(cx));
        }
        div()
            .id("timeline")
            .flex()
            .flex_col()
            .items_center()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(col)
            .into_any_element()
    }

    fn render_import(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = &self.theme;
        let Some(im) = &self.import else { return div().into_any_element() };
        let mut srcs = div().flex().flex_wrap().gap_2().pb(px(8.));
        for (id, label) in IMPORT_SOURCES {
            let on = im.source == id;
            srcs = srcs.child(
                t.button(SharedString::from(format!("imp-src-{id}")), label)
                    .when(on, |b| b.border_color(t.accent).text_color(t.accent))
                    .on_click(cx.listener(move |s, _: &ClickEvent, _, cx| s.load_import(id, cx))),
            );
        }
        let mut col = div().flex().flex_col().gap_1().px(px(28.)).py(px(20.)).max_w(px(860.)).w_full().child(srcs);
        if im.loading {
            col = col.child(div().text_size(px(12.)).text_color(t.muted).child("Looking…"));
        }
        if let Some(e) = &im.error {
            col = col.child(div().text_size(px(12.)).text_color(t.red).child(e.clone()));
        }
        if let Some(l) = &im.list {
            if l.sessions.is_empty() && !im.loading {
                col = col.child(div().text_size(px(12.)).text_color(t.muted).child(if l.found {
                    "No sessions found."
                } else {
                    "Not installed here, or no sessions yet."
                }));
            }
            for ss in &l.sessions {
                let picked = im.picked.contains(&ss.id);
                let id = ss.id.clone();
                let done = ss.imported;
                col = col.child(
                    div()
                        .id(SharedString::from(format!("imp-{}", ss.id)))
                        .tab_index(if done { -1 } else { 0 })
                        .flex()
                        .items_center()
                        .gap_3()
                        .h(px(44.))
                        .px(px(10.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(gpui::transparent_black())
                        .when(picked, |d| d.bg(t.selected()))
                        .when(done, |d| d.opacity(0.55))
                        .hover({
                            let h = t.hover();
                            move |s| s.bg(h)
                        })
                        .focus_visible({
                            let a = t.accent;
                            move |s| s.border_color(a)
                        })
                        .cursor_pointer()
                        .child(
                            div()
                                .flex_none()
                                .size(px(14.))
                                .rounded(px(3.))
                                .border_1()
                                .border_color(if picked { t.accent } else { t.border })
                                .when(picked, |d| d.bg(t.accent)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(div().min_w_0().truncate().text_size(px(12.5)).child(if ss.title.is_empty() { "Untitled".to_string() } else { ss.title.clone() }))
                                .child(div().min_w_0().truncate().text_size(px(10.5)).text_color(t.muted).child(format!(
                                    "{} · {} messages{}{}",
                                    project_name(&ss.project),
                                    ss.messages,
                                    if ss.model.is_empty() { String::new() } else { format!(" · {}", ss.model) },
                                    if ss.updated.is_empty() { String::new() } else { format!(" · {} ago", age(&ss.updated, now_epoch())) },
                                ))),
                        )
                        .when(done, |d| d.child(div().flex_none().text_size(px(10.5)).text_color(t.green).child("already imported")))
                        .on_click(cx.listener(move |s, _: &ClickEvent, _, cx| {
                            if done {
                                return;
                            }
                            if let Some(im) = s.import.as_mut() {
                                if !im.picked.remove(&id) {
                                    im.picked.insert(id.clone());
                                }
                            }
                            cx.notify();
                        })),
                );
            }
        }
        let n = im.picked.len();
        let label = if im.importing {
            "Importing…".to_string()
        } else if n == 0 {
            "Import".to_string()
        } else {
            format!("Import {n} thread{}", if n == 1 { "" } else { "s" })
        };
        col = col.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .pt(px(12.))
                .child(t.primary("imp-run", label).on_click(cx.listener(|s, _: &ClickEvent, _, cx| s.run_import(cx))))
                .child(t.ghost("imp-cancel", "Cancel").on_click(cx.listener(|s, _: &ClickEvent, _, cx| {
                    s.import = None;
                    cx.notify();
                }))),
        );
        div()
            .id("import-panel")
            .flex()
            .flex_col()
            .items_center()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .child(col)
            .into_any_element()
    }

    fn render_new_hints(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        const STARTERS: &[(&str, &str, &str)] = &[
            ("starter-explain", "Explain this codebase", "Explain the structure of this project and where the main entry points live."),
            ("starter-test", "Fix a failing test", "Run the test suite, diagnose any failing tests, and fix the root cause."),
            ("starter-diff", "Review my recent diff", "Review my uncommitted changes for bugs, edge cases, and clarity."),
            ("starter-html", "Build an HTML summary", "Create a clean HTML status table summarizing recent commits and open TODOs."),
        ];

        let mut grid = div().flex().flex_wrap().gap(px(10.)).w_full().max_w(px(680.));
        for (id, title, prompt) in STARTERS {
            let prompt_str = (*prompt).to_string();
            let hover = t.accent.opacity(0.08);
            let hover_border = t.accent.opacity(0.45);
            grid = grid.child(
                div()
                    .id(*id)
                    .tab_index(0)
                    .flex()
                    .flex_col()
                    .gap_1()
                    .w(px(330.))
                    .px(px(14.))
                    .py(px(11.))
                    .rounded(px(10.))
                    .bg(t.surface)
                    .border_1()
                    .border_color(t.border)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover).border_color(hover_border))
                    .focus_visible({
                        let a = t.accent;
                        move |s| s.border_color(a)
                    })
                    .on_click(cx.listener(move |s, _: &ClickEvent, w, cx| {
                        let txt = prompt_str.clone();
                        s.composer.update(cx, |i, cx| i.set_text(txt, cx));
                        let fh = s.composer.read(cx).focus_handle.clone();
                        w.focus(&fh, cx);
                        cx.notify();
                    }))
                    .child(div().text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).text_color(t.fg).child(*title))
                    .child(div().text_size(px(11.)).text_color(t.muted).truncate().child(*prompt)),
            );
        }

        let item = |k: &'static str, v: &'static str| {
            div()
                .flex()
                .gap_3()
                .child(div().w(px(110.)).flex_none().text_size(px(11.5)).font_weight(FontWeight::MEDIUM).text_color(t.fg).child(k))
                .child(div().text_size(px(11.5)).text_color(t.muted).child(v))
        };
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(20.))
            .pt(px(32.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(42.))
                            .rounded(px(12.))
                            .bg(t.accent.opacity(0.14))
                            .border_1()
                            .border_color(t.accent.opacity(0.35))
                            .text_size(px(18.))
                            .text_color(t.accent)
                            .child("✦"),
                    )
                    .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child("How can I help you today?"))
                    .child(
                        div()
                            .max_w(px(520.))
                            .text_center()
                            .text_size(px(12.5))
                            .text_color(t.muted)
                            .child("Auto picks the provider and account with the most allowance left; sandboxed edits come back as a diff to apply."),
                    ),
            )
            .child(grid)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .w_full()
                    .max_w(px(680.))
                    .pt(px(6.))
                    .child(item("Sandbox", "Works on a copy or git worktree. Review the diff, then Apply or Discard."))
                    .child(item("Local models", "Pick Ollama on this computer: private, no quota."))
                    .child(item("Voice", "Alt+Space, then speak directly into the composer.")),
            )
    }

    fn render_event(&self, ev: &Event, who: &str, cx: &mut Context<Self>) -> AnyElement {
        let t = &self.theme;
        match &ev.kind {
            // RIGHT-ALIGNED user bubble (T3 Chat style)
            EventKind::User => {
                let queued = ev.data.get("queued").and_then(|v| v.as_bool()).unwrap_or(false);
                div()
                    .w_full()
                    .flex()
                    .justify_end()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_end()
                            .gap_1()
                            .max_w(px(560.))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.muted)
                                    .child(if queued { "You · queued" } else { "You" }),
                            )
                            .child(
                                div()
                                    .px(px(14.))
                                    .py(px(10.))
                                    .rounded(px(14.))
                                    .rounded_br(px(4.))
                                    .bg(t.user_bubble_bg())
                                    .border_1()
                                    .border_color(t.user_bubble_border())
                                    .child(self.render_rich_text(&ev.text, &format!("u-{}", ev.seq), cx)),
                            ),
                    )
                    .into_any_element()
            }
            // LEFT-ALIGNED AI prose layout (clean full readable width, no heavy frame)
            EventKind::Assistant => {
                let name = ev.data.get("provider").and_then(|v| v.as_str()).map(provider_name).unwrap_or_else(|| who.to_string());
                let model = ev.data.get("model").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let copy_id = format!("copy-msg-{}", ev.seq);
                let copied = self.copied_key.as_deref() == Some(copy_id.as_str());
                let raw_text = ev.text.clone();
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(22.))
                                    .rounded(px(6.))
                                    .bg(t.accent.opacity(0.14))
                                    .border_1()
                                    .border_color(t.accent.opacity(0.32))
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.accent)
                                    .child("✦"),
                            )
                            .child(div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(t.fg).child(name))
                            .when(!model.is_empty(), |d| {
                                d.child(
                                    div()
                                        .px(px(6.))
                                        .py(px(1.))
                                        .rounded(px(99.))
                                        .bg(t.surface)
                                        .border_1()
                                        .border_color(t.border)
                                        .text_size(px(10.))
                                        .text_color(t.muted)
                                        .child(model),
                                )
                            })
                            .child(div().flex_1())
                            .child(
                                t.mini_action(
                                    SharedString::from(copy_id.clone()),
                                    if copied { "Copied" } else { "Copy" },
                                    copied,
                                )
                                .on_click(cx.listener(move |s, _: &ClickEvent, _, cx| {
                                    s.copy_text(copy_id.clone(), raw_text.clone(), cx);
                                })),
                            ),
                    )
                    .child(div().pl(px(30.)).child(self.render_rich_text(&ev.text, &format!("a-{}", ev.seq), cx)))
                    .into_any_element()
            }
            EventKind::Child => div()
                .flex()
                .flex_col()
                .gap_1()
                .p(px(12.))
                .rounded(px(10.))
                .border_1()
                .border_color(t.accent.opacity(0.38))
                .bg(t.accent.opacity(0.07))
                .child(div().text_size(px(11.)).font_weight(FontWeight::SEMIBOLD).text_color(t.accent).child("Sub-thread report"))
                .child(self.render_rich_text(&ev.text, &format!("c-{}", ev.seq), cx))
                .into_any_element(),
            EventKind::Tool => div()
                .flex()
                .gap_2()
                .pl(px(30.))
                .font_family(t.mono.clone())
                .text_size(px(11.5))
                .text_color(t.muted)
                .child("›")
                .child(div().min_w_0().truncate().child(ev.text.clone()))
                .into_any_element(),
            EventKind::Status => div()
                .w_full()
                .flex()
                .justify_center()
                .child(
                    div()
                        .px(px(10.))
                        .py(px(3.))
                        .rounded(px(99.))
                        .bg(t.surface.opacity(0.7))
                        .border_1()
                        .border_color(t.border)
                        .text_size(px(11.))
                        .text_color(t.muted)
                        .child(ev.text.clone()),
                )
                .into_any_element(),
            EventKind::Swap => {
                let (from, to, why) = ev.swap().unwrap_or_default();
                let line = || div().flex_1().h(px(1.)).bg(t.border);
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .py(px(4.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(line())
                            .child(
                                div()
                                    .flex()
                                    .gap_2()
                                    .text_size(px(11.5))
                                    .child(div().text_color(t.muted).child("Context moved"))
                                    .child(div().text_color(t.fg).child(format!("{}  →  {}", from.label(), to.label()))),
                            )
                            .child(line()),
                    )
                    .when(!why.is_empty() || !ev.text.is_empty(), |d| {
                        d.child(
                            div()
                                .text_center()
                                .text_size(px(11.))
                                .text_color(t.muted)
                                .child(if why.is_empty() { ev.text.clone() } else { why }),
                        )
                    })
                    .into_any_element()
            }
            EventKind::NeedsUser => {
                let pilot = ev.data.get("source").and_then(|v| v.as_str()) == Some("pilot");
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p(px(12.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(t.yellow.opacity(0.6))
                    .bg(t.yellow.opacity(0.08))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(t.dot(t.yellow))
                            .child(div().text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).child(if pilot {
                                "Something needs you · Pilot paused"
                            } else {
                                "Something needs you"
                            })),
                    )
                    .child(self.render_rich_text(&ev.text, &format!("nu-{}", ev.seq), cx))
                    .child(
                        div().flex().gap_2().child(
                            t.button(SharedString::from(format!("reply-{}", ev.seq)), "Reply")
                                .on_click(cx.listener(|s, _: &ClickEvent, w, cx| {
                                    let fh = s.composer.read(cx).focus_handle.clone();
                                    w.focus(&fh, cx);
                                })),
                        ),
                    )
                    .into_any_element()
            }
            EventKind::Error => div()
                .flex()
                .gap_2()
                .items_center()
                .p(px(10.))
                .rounded(px(8.))
                .border_1()
                .border_color(t.red.opacity(0.6))
                .bg(t.red.opacity(0.08))
                .text_size(px(12.))
                .child(t.dot(t.red))
                .child(div().flex_1().child(ev.text.clone()))
                .into_any_element(),
            EventKind::Diff => self.render_diff(ev, cx),
            EventKind::Other(k) => div()
                .pl(px(30.))
                .text_size(px(11.5))
                .text_color(t.muted)
                .child(format!("{k}: {}", ev.text))
                .into_any_element(),
        }
    }

    fn render_diff(&self, ev: &Event, cx: &mut Context<Self>) -> AnyElement {
        let t = &self.theme;
        let files = ev.diff_files();
        let open = self.open_diffs.contains(&ev.seq);
        let (add, del) = files.iter().fold((0, 0), |(a, d), f| {
            let (x, y) = f.counts();
            (a + x, d + y)
        });
        let seq = ev.seq;
        let header = div()
            .id(SharedString::from(format!("diff-{seq}")))
            .tab_index(0)
            .flex()
            .items_center()
            .gap_3()
            .px(px(12.))
            .h(px(34.))
            .cursor_pointer()
            .border_1()
            .border_color(gpui::transparent_black())
            .rounded(px(8.))
            .hover({
                let h = t.hover();
                move |s| s.bg(h)
            })
            .focus_visible({
                let a = t.accent;
                move |s| s.border_color(a)
            })
            .on_click(cx.listener(move |s, _: &ClickEvent, _, cx| {
                if !s.open_diffs.remove(&seq) {
                    s.open_diffs.insert(seq);
                }
                cx.notify();
            }))
            .child(div().w(px(10.)).text_color(t.muted).child(if open { "▾" } else { "▸" }))
            .child(div().text_size(px(12.)).child(format!(
                "{} file{} changed",
                files.len(),
                if files.len() == 1 { "" } else { "s" }
            )))
            .child(div().text_size(px(11.)).text_color(t.green).font_family(t.mono.clone()).child(format!("+{add}")))
            .child(div().text_size(px(11.)).text_color(t.red).font_family(t.mono.clone()).child(format!("−{del}")))
            .child(div().flex_1())
            .child(div().text_size(px(11.)).text_color(t.muted).child(if ev.text.is_empty() { String::new() } else { ev.text.clone() }));
        let mut body = div().flex().flex_col();
        if open {
            for f in &files {
                let (a, d) = f.counts();
                body = body.child(
                    div()
                        .flex()
                        .gap_2()
                        .px(px(12.))
                        .py(px(6.))
                        .border_t_1()
                        .border_color(t.border)
                        .text_size(px(11.5))
                        .child(div().font_family(t.mono.clone()).child(f.path.clone()))
                        .child(div().text_color(t.muted).child(f.status.clone()))
                        .child(div().flex_1())
                        .child(div().text_color(t.muted).font_family(t.mono.clone()).child(format!("+{a} −{d}"))),
                );
                let mut code = div().flex().flex_col().py(px(4.)).font_family(t.mono.clone()).text_size(px(11.5));
                for l in f.patch.lines().filter(|l| {
                    !(l.starts_with("diff --git") || l.starts_with("+++") || l.starts_with("---") || l.starts_with("index ") || l.starts_with("new file"))
                }) {
                    let (fg, bg) = if l.starts_with('+') {
                        (t.fg, Some(t.green.opacity(0.10)))
                    } else if l.starts_with('-') {
                        (t.fg, Some(t.red.opacity(0.10)))
                    } else if l.starts_with("@@") {
                        (t.muted, None)
                    } else {
                        (t.fg.opacity(0.75), None)
                    };
                    code = code.child(
                        div()
                            .px(px(12.))
                            .whitespace_nowrap()
                            .text_color(fg)
                            .when_some(bg, |d, b| d.bg(b))
                            .child(if l.is_empty() { " ".to_string() } else { l.replace('\t', "    ") }),
                    );
                }
                body = body.child(code);
            }
        }
        div()
            .flex()
            .flex_col()
            .rounded(px(8.))
            .border_1()
            .border_color(t.border)
            .overflow_hidden()
            .child(header)
            .child(body)
            .into_any_element()
    }

    /// Full Markdown + sanitized HTML renderer using [`crate::rich`].
    fn render_rich_text(&self, text: &str, prefix: &str, cx: &mut Context<Self>) -> AnyElement {
        let blocks = rich::parse_markdown(text);
        self.render_blocks(&blocks, prefix, cx)
    }

    fn render_blocks(&self, blocks: &[Block], prefix: &str, cx: &mut Context<Self>) -> AnyElement {
        let t = &self.theme;
        let mut out = div().flex().flex_col().gap(px(8.)).text_size(px(13.5)).text_color(t.fg);
        for (idx, blk) in blocks.iter().enumerate() {
            let key = format!("{prefix}-b{idx}");
            let el: AnyElement = match blk {
                Block::Heading { level, spans } => {
                    let sz = match level {
                        1 => px(18.5),
                        2 => px(16.0),
                        3 => px(14.5),
                        _ => px(13.5),
                    };
                    div()
                        .pt(px(4.))
                        .text_size(sz)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.fg)
                        .child(self.render_spans(spans, &key))
                        .into_any_element()
                }
                Block::Paragraph(spans) => div().child(self.render_spans(spans, &key)).into_any_element(),
                Block::BulletList(items) => {
                    let mut ul = div().flex().flex_col().gap(px(4.)).pl(px(4.));
                    for (li, spans) in items.iter().enumerate() {
                        ul = ul.child(
                            div()
                                .flex()
                                .items_start()
                                .gap_2()
                                .child(div().flex_none().text_color(t.muted).child("•"))
                                .child(div().flex_1().min_w_0().child(self.render_spans(spans, &format!("{key}-l{li}")))),
                        );
                    }
                    ul.into_any_element()
                }
                Block::OrderedList(items) => {
                    let mut ol = div().flex().flex_col().gap(px(4.)).pl(px(4.));
                    for (li, (num, spans)) in items.iter().enumerate() {
                        ol = ol.child(
                            div()
                                .flex()
                                .items_start()
                                .gap_2()
                                .child(div().flex_none().min_w(px(18.)).text_color(t.muted).child(format!("{num}.")))
                                .child(div().flex_1().min_w_0().child(self.render_spans(spans, &format!("{key}-o{li}")))),
                        );
                    }
                    ol.into_any_element()
                }
                Block::Blockquote(lines) => {
                    let mut bq = div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .pl(px(12.))
                        .pr(px(10.))
                        .py(px(8.))
                        .rounded(px(6.))
                        .bg(t.surface.opacity(0.55))
                        .border_l_2()
                        .border_color(t.accent.opacity(0.65))
                        .text_color(t.muted);
                    for (qi, spans) in lines.iter().enumerate() {
                        bq = bq.child(self.render_spans(spans, &format!("{key}-q{qi}")));
                    }
                    bq.into_any_element()
                }
                Block::HorizontalRule => div().my(px(4.)).h(px(1.)).w_full().bg(t.border).into_any_element(),
                Block::Table { headers, alignments, rows } => {
                    let mut card = div()
                        .flex()
                        .flex_col()
                        .w_full()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(t.border)
                        .overflow_hidden();
                    let mut hdr = div().flex().w_full().bg(t.surface).px(px(10.)).py(px(7.)).gap_2();
                    for (ci, spans) in headers.iter().enumerate() {
                        let al = alignments.get(ci).copied().unwrap_or(TableAlign::Left);
                        let mut cell = div().flex_1().min_w_0().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(t.fg);
                        if al == TableAlign::Center {
                            cell = cell.text_center();
                        } else if al == TableAlign::Right {
                            cell = cell.text_right();
                        }
                        hdr = hdr.child(cell.child(self.render_spans(spans, &format!("{key}-th{ci}"))));
                    }
                    card = card.child(hdr);
                    for (ri, r) in rows.iter().enumerate() {
                        let mut row_el = div()
                            .flex()
                            .w_full()
                            .px(px(10.))
                            .py(px(6.))
                            .gap_2()
                            .border_t_1()
                            .border_color(t.border)
                            .when(ri % 2 == 1, |d| d.bg(t.surface.opacity(0.38)));
                        for (ci, spans) in r.iter().enumerate() {
                            let al = alignments.get(ci).copied().unwrap_or(TableAlign::Left);
                            let mut cell = div().flex_1().min_w_0().text_size(px(12.)).text_color(t.fg);
                            if al == TableAlign::Center {
                                cell = cell.text_center();
                            } else if al == TableAlign::Right {
                                cell = cell.text_right();
                            }
                            row_el = row_el.child(cell.child(self.render_spans(spans, &format!("{key}-td{ri}-{ci}"))));
                        }
                        card = card.child(row_el);
                    }
                    card.into_any_element()
                }
                Block::CodeBlock { lang, code, is_html } => {
                    let preview_on = *is_html && self.html_toggles.contains(&key);
                    let copy_key = format!("cp-{key}");
                    let copied = self.copied_key.as_deref() == Some(copy_key.as_str());
                    let code_for_copy = code.clone();
                    let code_for_browser = code.clone();
                    let key_for_code = key.clone();
                    let key_for_prev = key.clone();

                    let mut header = div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .h(px(30.))
                        .px(px(12.))
                        .bg(t.bg.opacity(0.45))
                        .border_b_1()
                        .border_color(t.border)
                        .child(
                            div()
                                .font_family(t.mono.clone())
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.muted)
                                .child(if lang.is_empty() { "CODE".to_string() } else { lang.to_uppercase() }),
                        )
                        .child(div().flex_1());

                    if *is_html {
                        header = header
                            .child(
                                t.mini_action(SharedString::from(format!("code-{key}")), "Code", !preview_on).on_click(
                                    cx.listener(move |s, _: &ClickEvent, _, cx| {
                                        if s.html_toggles.remove(&key_for_code) {
                                            cx.notify();
                                        }
                                    }),
                                ),
                            )
                            .child(
                                t.mini_action(SharedString::from(format!("prev-{key}")), "Preview", preview_on).on_click(
                                    cx.listener(move |s, _: &ClickEvent, _, cx| {
                                        if s.html_toggles.insert(key_for_prev.clone()) {
                                            cx.notify();
                                        }
                                    }),
                                ),
                            )
                            .child(
                                t.mini_action(SharedString::from(format!("brw-{key}")), "Browser", false).on_click(cx.listener(
                                    move |s, _: &ClickEvent, _, cx| {
                                        s.open_html_preview(&code_for_browser, cx);
                                    },
                                )),
                            );
                    }

                    header = header.child(
                        t.mini_action(SharedString::from(copy_key.clone()), if copied { "Copied" } else { "Copy" }, copied).on_click(
                            cx.listener(move |s, _: &ClickEvent, _, cx| {
                                s.copy_text(copy_key.clone(), code_for_copy.clone(), cx);
                            }),
                        ),
                    );

                    let body: AnyElement = if preview_on {
                        let safe = rich::sanitize_html(code);
                        let parsed = rich::parse_html_to_blocks(&safe);
                        div().p(px(12.)).child(self.render_blocks(&parsed, &format!("{key}-hp"), cx)).into_any_element()
                    } else {
                        let mut lines_div = div()
                            .flex()
                            .flex_col()
                            .px(px(12.))
                            .py(px(10.))
                            .font_family(t.mono.clone())
                            .text_size(px(12.))
                            .text_color(t.fg);
                        for l in code.lines() {
                            lines_div = lines_div.child(div().whitespace_nowrap().child(if l.is_empty() {
                                " ".to_string()
                            } else {
                                l.replace('\t', "    ")
                            }));
                        }
                        lines_div.into_any_element()
                    };

                    div()
                        .flex()
                        .flex_col()
                        .w_full()
                        .rounded(px(8.))
                        .bg(t.surface)
                        .border_1()
                        .border_color(t.border)
                        .overflow_hidden()
                        .child(header)
                        .child(body)
                        .into_any_element()
                }
                Block::HtmlBlock { raw, sanitized: _, blocks: inner, is_complex } => {
                    let show_source = self.html_toggles.contains(&key);
                    if !is_complex {
                        self.render_blocks(inner, &format!("{key}-hi"), cx)
                    } else {
                        let copy_key = format!("cp-{key}");
                        let copied = self.copied_key.as_deref() == Some(copy_key.as_str());
                        let raw_copy = raw.clone();
                        let raw_browser = raw.clone();
                        let k_prev = key.clone();
                        let k_src = key.clone();

                        let header = div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .h(px(28.))
                            .px(px(12.))
                            .bg(t.bg.opacity(0.4))
                            .border_b_1()
                            .border_color(t.border)
                            .child(div().font_family(t.mono.clone()).text_size(px(10.5)).font_weight(FontWeight::SEMIBOLD).text_color(t.muted).child("HTML"))
                            .child(div().flex_1())
                            .child(
                                t.mini_action(SharedString::from(format!("hprev-{key}")), "Preview", !show_source).on_click(
                                    cx.listener(move |s, _: &ClickEvent, _, cx| {
                                        if s.html_toggles.remove(&k_prev) {
                                            cx.notify();
                                        }
                                    }),
                                ),
                            )
                            .child(
                                t.mini_action(SharedString::from(format!("hsrc-{key}")), "Source", show_source).on_click(
                                    cx.listener(move |s, _: &ClickEvent, _, cx| {
                                        if s.html_toggles.insert(k_src.clone()) {
                                            cx.notify();
                                        }
                                    }),
                                ),
                            )
                            .child(
                                t.mini_action(SharedString::from(format!("hbrw-{key}")), "Browser", false).on_click(cx.listener(
                                    move |s, _: &ClickEvent, _, cx| {
                                        s.open_html_preview(&raw_browser, cx);
                                    },
                                )),
                            )
                            .child(
                                t.mini_action(SharedString::from(copy_key.clone()), if copied { "Copied" } else { "Copy" }, copied)
                                    .on_click(cx.listener(move |s, _: &ClickEvent, _, cx| {
                                        s.copy_text(copy_key.clone(), raw_copy.clone(), cx);
                                    })),
                            );

                        let body: AnyElement = if show_source {
                            let mut src_div = div()
                                .flex()
                                .flex_col()
                                .px(px(12.))
                                .py(px(10.))
                                .font_family(t.mono.clone())
                                .text_size(px(12.))
                                .text_color(t.fg);
                            for l in raw.lines() {
                                src_div = src_div.child(div().whitespace_nowrap().child(if l.is_empty() { " ".to_string() } else { l.to_string() }));
                            }
                            src_div.into_any_element()
                        } else {
                            div().p(px(12.)).child(self.render_blocks(inner, &format!("{key}-hb"), cx)).into_any_element()
                        };

                        div()
                            .flex()
                            .flex_col()
                            .w_full()
                            .rounded(px(8.))
                            .bg(t.surface.opacity(0.55))
                            .border_1()
                            .border_color(t.border)
                            .overflow_hidden()
                            .child(header)
                            .child(body)
                            .into_any_element()
                    }
                }
            };
            out = out.child(el);
        }
        out.into_any_element()
    }

    fn render_spans(&self, spans: &[InlineSpan], id: &str) -> AnyElement {
        let t = &self.theme;
        if spans.is_empty() {
            return div().into_any_element();
        }
        let mut full = String::new();
        let mut highlights: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
        let mut link_ranges: Vec<Range<usize>> = Vec::new();
        let mut link_urls: Vec<String> = Vec::new();

        for sp in spans {
            let start = full.len();
            if sp.code {
                full.push(' ');
                full.push_str(&sp.text);
                full.push(' ');
            } else {
                full.push_str(&sp.text);
            }
            let end = full.len();
            if start == end {
                continue;
            }
            let mut hs = HighlightStyle::default();
            let mut styled = false;
            if sp.bold {
                hs.font_weight = Some(FontWeight::SEMIBOLD);
                styled = true;
            }
            if sp.italic {
                hs.font_style = Some(FontStyle::Italic);
                styled = true;
            }
            if sp.underline || sp.link.is_some() {
                hs.underline = Some(UnderlineStyle {
                    thickness: px(1.0),
                    color: if sp.link.is_some() { Some(t.accent) } else { None },
                    wavy: false,
                });
                styled = true;
            }
            if sp.strike {
                hs.strikethrough = Some(StrikethroughStyle { thickness: px(1.0), color: None });
                styled = true;
            }
            if sp.code {
                hs.background_color = Some(t.surface);
                styled = true;
            }
            if let Some(url) = &sp.link {
                hs.color = Some(t.accent);
                styled = true;
                link_ranges.push(start..end);
                link_urls.push(url.clone());
            }
            if styled {
                highlights.push((start..end, hs));
            }
        }

        let styled_text = StyledText::new(full).with_highlights(highlights);
        if link_ranges.is_empty() {
            styled_text.into_any_element()
        } else {
            InteractiveText::new(SharedString::from(id.to_string()), styled_text)
                .on_click(link_ranges, move |ix, _w, cx| {
                    if let Some(url) = link_urls.get(ix) {
                        if rich::is_browser_safe_url(url) {
                            cx.open_url(url);
                        }
                    }
                })
                .into_any_element()
        }
    }

    fn render_composer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let fresh = self.new_mode || self.current.is_none();
        let route_text = if fresh {
            self.route_label(&self.route)
        } else {
            let th = &self.current.as_ref().unwrap().summary;
            if th.pinned.on { format!("Pinned: {}", th.pinned.label) } else { "Auto routing".into() }
        };
        let seg = |id: &'static str, label: &'static str, on: bool, val: bool, cx: &mut Context<Self>| {
            let fg = t.fg;
            t.button(id, label)
                .rounded(px(0.))
                .border_0()
                .h(px(24.))
                .when(on, move |b| b.bg(fg.opacity(0.12)))
                .text_color(if on { t.fg } else { t.muted })
                .on_click(cx.listener(move |s, _: &ClickEvent, _, cx| {
                    s.sandbox = val;
                    cx.notify();
                }))
        };
        let working = !fresh && self.current.as_ref().map(|c| c.summary.state_class() == StatusClass::Working).unwrap_or(false);
        let can_send = self.busy.is_none();
        div()
            .flex_none()
            .flex()
            .flex_col()
            .items_center()
            .px(px(20.))
            .pb(px(14.))
            .pt(px(8.))
            .child(
                div()
                    .w_full()
                    .max_w(px(800.))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .p(px(12.))
                    .rounded(px(14.))
                    .border_1()
                    .border_color(t.border)
                    .bg(t.surface)
                    .shadow_sm()
                    .when_some(self.notice.clone(), |d, n| {
                        let (txt, col) = match n {
                            Notice::Info(s) => (s, t.muted),
                            Notice::Error(s) => (s, t.red),
                        };
                        d.child(div().text_size(px(11.5)).text_color(col).child(txt))
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_h(px(30.))
                            .px(px(4.))
                            .text_size(px(13.5))
                            .child(self.composer.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .flex_wrap()
                            .child(
                                t.button("route", route_text)
                                    .rounded(px(99.))
                                    .child(div().text_color(t.muted).child("▾"))
                                    .child(t.kbd("Ctrl+K"))
                                    .on_click(cx.listener(|s, _: &ClickEvent, w, cx| s.switch_model(&SwitchModel, w, cx))),
                            )
                            .when(fresh, |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .w(px(126.))
                                        .h(px(26.))
                                        .px(px(8.))
                                        .rounded(px(8.))
                                        .border_1()
                                        .border_color(t.border)
                                        .text_size(px(12.))
                                        .child(self.model_input.clone()),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .rounded(px(8.))
                                        .border_1()
                                        .border_color(t.border)
                                        .overflow_hidden()
                                        .child(seg("mode-sandbox", "Sandbox", self.sandbox, true, cx))
                                        .child(seg("mode-direct", "Direct", !self.sandbox, false, cx)),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .flex_1()
                                        .min_w(px(150.))
                                        .h(px(26.))
                                        .px(px(8.))
                                        .gap_2()
                                        .rounded(px(8.))
                                        .border_1()
                                        .border_color(t.border)
                                        .text_size(px(12.))
                                        .child(div().text_color(t.muted).child("in"))
                                        .child(self.folder_input.clone()),
                                )
                                .child(t.ghost("browse", "Browse…").on_click(cx.listener(|s, _: &ClickEvent, _, cx| s.browse_folder(cx))))
                            })
                            .when(!fresh, |d| d.child(div().flex_1()))
                            .child(
                                div().flex().items_center().gap_2().when_some(self.busy.clone(), |d, b| {
                                    d.child(div().text_size(px(11.)).text_color(t.muted).child(b))
                                }),
                            )
                            .when(working, |d| {
                                d.child(
                                    t.button("c-stop", "Stop")
                                        .border_color(t.red.opacity(0.6))
                                        .text_color(t.red)
                                        .on_click(cx.listener(|s, _: &ClickEvent, _, cx| s.thread_verb("stop", cx))),
                                )
                            })
                            .child(
                                t.primary("send", if fresh { "Start" } else if working { "Queue" } else { "Send" })
                                    .rounded(px(99.))
                                    .px(px(14.))
                                    .when(!can_send, |b| b.opacity(0.5))
                                    .child(div().text_size(px(10.)).opacity(0.75).child("↵"))
                                    .on_click(cx.listener(|s, _: &ClickEvent, w, cx| s.send(w, cx))),
                            ),
                    ),
            )
    }

    fn render_picker(&self, mode: PickerFor, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let title = match mode {
            PickerFor::Composer => "Who does this",
            PickerFor::Switch => "Move this thread to… (context comes along)",
            PickerFor::Pin => "Pin this thread to…",
        };
        let item = |id: String, label: String, hint: String, enabled: bool| {
            let hover = t.hover();
            div()
                .id(SharedString::from(id))
                .tab_index(0)
                .flex()
                .items_center()
                .gap_2()
                .h(px(28.))
                .px(px(10.))
                .rounded(px(6.))
                .border_1()
                .border_color(gpui::transparent_black())
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .focus_visible({
                    let a = t.accent;
                    move |s| s.border_color(a)
                })
                .text_size(px(12.5))
                .child(div().flex_1().min_w_0().truncate().text_color(if enabled { t.fg } else { t.muted }).child(label))
                .child(div().flex_none().text_size(px(11.)).text_color(t.muted).child(hint))
        };
        let mut list = div().id("picker-list").flex().flex_col().gap(px(1.)).max_h(px(340.)).overflow_y_scroll();
        list = list.child(
            item("pick-auto".into(), "Auto (recommended)".into(), "best fit, most allowance".into(), true)
                .on_click(cx.listener(|s, _: &ClickEvent, w, cx| s.pick_route(Route::auto(), w, cx))),
        );
        // Rows: (family, id, label, hint, usable, route, account id for sign-in)
        struct Row {
            family: String,
            id: String,
            label: String,
            hint: String,
            usable: bool,
            signin: Option<String>,
            local: bool,
            route: Route,
        }
        let mut rows: Vec<Row> = Vec::new();
        if !self.providers.is_empty() {
            for p in &self.providers {
                let signed_out = !p.ready && p.why.to_lowercase().contains("sign");
                let hint = if !p.ready && !p.why.is_empty() {
                    p.why.clone()
                } else if p.is_local() {
                    "this computer · no quota".into()
                } else {
                    p.remaining_pct.map(|x| format!("{x:.0}% left")).unwrap_or_default()
                };
                rows.push(Row {
                    family: p.family().to_string(),
                    id: p.id.clone(),
                    label: if p.label.is_empty() { provider_name(&p.provider) } else { p.label.clone() },
                    hint,
                    usable: p.ready,
                    signin: signed_out.then(|| if p.account.is_empty() { p.family().to_string() } else { p.account.clone() }),
                    local: p.is_local(),
                    route: Route {
                        provider: Some(p.provider.clone()),
                        account: (!p.account.is_empty()).then(|| p.account.clone()),
                        model: None,
                    },
                });
            }
        } else {
            // Older backend without `threads providers`: accounts + usage.
            for a in &self.accounts {
                let pct = self
                    .usage
                    .iter()
                    .find(|u| u.label == a.label)
                    .and_then(|u| u.remaining_pct.map(|p| format!("{p:.0}% left")))
                    .unwrap_or_default();
                rows.push(Row {
                    family: provider_family(&a.provider).to_string(),
                    id: a.id.clone(),
                    label: a.label.clone(),
                    hint: if !a.signed_in { "signed out · Sign in".into() } else if a.is_local() { "this computer · no quota".into() } else { pct },
                    usable: a.signed_in,
                    signin: (!a.signed_in).then(|| a.id.clone()),
                    local: a.is_local(),
                    route: Route { provider: Some(a.provider.clone()), account: Some(a.id.clone()), model: None },
                });
            }
        }
        let mut families: Vec<String> = Vec::new();
        for r in &rows {
            if !families.contains(&r.family) {
                families.push(r.family.clone());
            }
        }
        // Cloud first, this computer last.
        families.sort_by_key(|f| rows.iter().any(|r| &r.family == f && r.local));
        for fam in families {
            let fam_rows: Vec<&Row> = rows.iter().filter(|r| r.family == fam).collect();
            let local = fam_rows.iter().all(|r| r.local);
            list = list.child(
                div()
                    .px(px(10.))
                    .pt(px(8.))
                    .text_size(px(10.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.muted)
                    .child(format!("{}{}", provider_name(&fam).to_uppercase(), if local { " · THIS COMPUTER" } else { "" })),
            );
            for r in fam_rows {
                let el = item(format!("pick-{}", r.id), r.label.clone(), r.hint.clone(), r.usable);
                list = list.child(match r.signin.clone() {
                    Some(acct) => el.on_click(cx.listener(move |s, _: &ClickEvent, _, cx| s.sign_in(acct.clone(), cx))),
                    None => {
                        let route = r.route.clone();
                        el.on_click(cx.listener(move |s, _: &ClickEvent, w, cx| s.pick_route(route.clone(), w, cx)))
                    }
                });
            }
            if matches!(fam.as_str(), "claude" | "codex" | "gemini" | "antigravity") {
                let p = fam.clone();
                list = list.child(
                    item(format!("add-{fam}"), format!("+ Add another {} account", provider_name(&fam)), String::new(), false)
                        .on_click(cx.listener(move |s, _: &ClickEvent, _, cx| s.add_account(p.clone(), cx))),
                );
            }
        }
        if rows.is_empty() {
            list = list.child(div().px(px(10.)).py(px(6.)).text_size(px(11.5)).text_color(t.muted).child("No accounts yet (or the backend is unavailable)."));
        }
        deferred(
            div()
                .absolute()
                .left(px(20.))
                .bottom(px(104.))
                .w(px(380.))
                .flex()
                .flex_col()
                .gap_1()
                .p(px(8.))
                .rounded(px(10.))
                .border_1()
                .border_color(t.border)
                .bg(t.bg)
                .shadow_lg()
                .track_focus(&self.picker_focus)
                .tab_group()
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .px(px(10.))
                        .py(px(4.))
                        .text_size(px(11.))
                        .text_color(t.muted)
                        .child(title)
                        .child(t.kbd("Esc")),
                )
                .child(list)
                .when(mode != PickerFor::Pin, |d| {
                    d.child(div().px(px(10.)).pt(px(4.)).text_size(px(10.5)).text_color(t.muted).child(
                        "Model: type one in the composer's model box, or leave it empty for the account's default.",
                    ))
                }),
        )
        .with_priority(1)
    }

    fn render_usage(&self) -> impl IntoElement {
        let t = &self.theme;
        let mut strip = div()
            .flex_none()
            .flex()
            .items_center()
            .gap_4()
            .h(px(30.))
            .px(px(14.))
            .border_t_1()
            .border_color(t.border)
            .text_size(px(11.))
            .child(div().text_color(t.muted).child("Allowance"));
        if let Some(n) = &self.usage_note {
            return strip.child(div().text_color(t.muted).child(n.clone()));
        }
        if self.usage.is_empty() {
            return strip.child(div().text_color(t.muted).child("No paid accounts signed in."));
        }
        for u in &self.usage {
            let col = match u.level.as_str() {
                "critical" => t.red,
                "warn" => t.yellow,
                _ => t.fg.opacity(0.8),
            };
            let pct = u.remaining_pct.unwrap_or(0.0).clamp(0.0, 100.0) as f32;
            strip = strip.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().text_color(t.fg).child(u.label.clone()))
                    .child(
                        div()
                            .w(px(36.))
                            .h(px(3.))
                            .rounded(px(2.))
                            .bg(t.border)
                            .child(div().h_full().rounded(px(2.)).bg(col).w(px(36. * pct / 100.))),
                    )
                    .child(div().text_color(if u.limited { t.red } else { t.muted }).child(u.summary())),
            );
        }
        strip
    }
}

impl Focusable for Studio {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Studio {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme.clone();
        let main: AnyElement = if let Some(p) = self.backend_problem.clone() {
            self.render_problem(&p, cx)
        } else {
            div()
                .relative()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(self.render_header(cx))
                .child(if self.import.is_some() { self.render_import(cx) } else { self.render_timeline(cx) })
                .when(self.import.is_none(), |d| d.child(self.render_composer(cx)))
                .when_some(self.picker, |d, m| d.child(self.render_picker(m, cx)))
                .into_any_element()
        };
        div()
            .id("studio")
            .key_context("Studio")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::new_thread))
            .on_action(cx.listener(Self::submit))
            .on_action(cx.listener(Self::send_now))
            .on_action(cx.listener(Self::switch_model))
            .on_action(cx.listener(Self::dismiss))
            .on_action(cx.listener(Self::focus_next))
            .on_action(cx.listener(Self::focus_prev))
            .on_action(cx.listener(Self::refresh))
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .text_color(t.fg)
            .font_family(t.font.clone())
            .text_size(px(13.))
            .child(div().flex().flex_1().min_h_0().child(self.render_sidebar(cx)).child(main))
            .child(self.render_usage())
    }
}

impl Drop for Studio {
    fn drop(&mut self) {
        self.stop_watch();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    /// The mock backend's state dir comes from the process environment, which parallel tests would
    /// overwrite under each other: a test that uses it holds this lock until it ends.
    static MOCK_ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn mock_backend(tag: &str) -> Option<(Backend, std::sync::MutexGuard<'static, ()>)> {
        let guard = MOCK_ENV.lock().unwrap_or_else(|e| e.into_inner());
        if std::process::Command::new("python3").arg("-c").arg("pass").status().map(|s| !s.success()).unwrap_or(true) {
            return None;
        }
        let dev = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("dev");
        let state = std::env::temp_dir().join(format!("obuntu-ai-studio-ui-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&state);
        std::env::set_var("OBUNTU_AI_MOCK_DIR", &state);
        Some((
            Backend {
                ai_bin: dev.join("obuntu-ai").display().to_string(),
                usage_bin: dev.join("obuntu-ai-usage").display().to_string(),
                accounts_bin: dev.join("obuntu-ai-accounts").display().to_string(),
            },
            guard,
        ))
    }

    fn bind(cx: &mut TestAppContext) {
        cx.update(|cx| {
            cx.bind_keys(crate::input::bindings());
            cx.bind_keys([
                gpui::KeyBinding::new("ctrl-n", NewThread, None),
                gpui::KeyBinding::new("ctrl-k", SwitchModel, None),
                gpui::KeyBinding::new("escape", Dismiss, None),
                gpui::KeyBinding::new("enter", Submit, Some(crate::input::CONTEXT)),
            ]);
        });
    }

    /// Builds and renders the whole window against the mock backend, headless.
    #[gpui::test]
    fn renders_mock_threads_and_keyboard_flow(cx: &mut TestAppContext) {
        let Some((backend, _env)) = mock_backend("render") else { return };
        bind(cx);
        let theme = Theme::from_palette(&Palette::default(), |_| true);
        let (view, cx) = cx.add_window_view(|w, cx| Studio::new(backend, theme, w, cx));
        cx.run_until_parked();
        view.update(cx, |s, _| {
            assert_eq!(s.threads.len(), 4, "list loaded");
            assert!(s.backend_problem.is_none());
            // The thread that needs you opens first.
            assert_eq!(s.selected.as_deref(), Some("th-21c9"));
            assert!(s.current.as_ref().map(|t| !t.events.is_empty()).unwrap_or(false));
            assert!(!s.providers.is_empty());
            assert_eq!(s.usage.len(), 4);
        });
        cx.simulate_keystrokes("ctrl-k");
        cx.run_until_parked();
        view.update(cx, |s, _| assert_eq!(s.picker, Some(PickerFor::Switch)));
        cx.simulate_keystrokes("escape");
        view.update(cx, |s, _| assert_eq!(s.picker, None));
        cx.simulate_keystrokes("ctrl-n");
        cx.run_until_parked();
        view.update(cx, |s, _| {
            assert!(s.new_mode);
            assert!(s.current.is_none());
        });
        // Open the sandboxed thread: diff block opens by default and renders.
        view.update(cx, |s, cx| s.open_thread("th-7f3a".into(), cx));
        cx.run_until_parked();
        view.update(cx, |s, _| {
            assert!(!s.open_diffs.is_empty());
            assert!(s.current.as_ref().unwrap().summary.sandbox.is_isolated());
        });
        view.update(cx, |s, _| s.stop_watch());
        cx.update(|_, cx| cx.quit());
    }

    /// Sub-threads nest under their parent, the Import panel opens and picks, all headless.
    #[gpui::test]
    fn sub_threads_nest_and_import_panel_works(cx: &mut TestAppContext) {
        let Some((backend, _env)) = mock_backend("subs") else { return };
        bind(cx);
        let theme = Theme::from_palette(&Palette::default(), |_| true);
        let (view, cx) = cx.add_window_view(|w, cx| Studio::new(backend, theme, w, cx));
        cx.run_until_parked();
        view.update(cx, |s, cx| {
            s.open_thread("th-7f3a".into(), cx);
        });
        cx.run_until_parked();
        view.update(cx, |s, cx| {
            s.composer.update(cx, |i, cx| i.set_text("update the changelog", cx));
            s.delegate_composer(cx);
        });
        cx.run_until_parked();
        view.update(cx, |s, cx| s.refresh_list(cx));
        cx.run_until_parked();
        view.update(cx, |s, _| {
            assert_eq!(s.threads.len(), 5, "the sub-thread is in the list");
            let kid = s.threads.iter().find(|t| t.parent == "th-7f3a").expect("sub-thread");
            assert_eq!(kid.state_class(), StatusClass::Working);
            let rows = thread_tree(&s.threads);
            let at = |id: &str| rows.iter().position(|r| matches!(r, TreeRow::Thread { index, .. } if s.threads[*index].id == id)).unwrap();
            assert_eq!(at(&kid.id), at("th-7f3a") + 1);
        });
        view.update(cx, |s, cx| s.open_import(cx));
        cx.run_until_parked();
        view.update(cx, |s, cx| {
            let im = s.import.as_mut().expect("import panel is open");
            assert_eq!(im.source, "claude");
            assert_eq!(im.list.as_ref().map(|l| l.sessions.len()), Some(2));
            im.picked.insert("imp-1".into());
            s.run_import(cx);
        });
        cx.run_until_parked();
        view.update(cx, |s, _| {
            assert!(s.import.is_none(), "the panel closes after importing");
            assert!(s.threads.iter().any(|t| t.group == "Imported"), "the imported thread is listed");
            assert!(matches!(s.notice, Some(Notice::Info(_))));
        });
        view.update(cx, |s, _| s.stop_watch());
        cx.update(|_, cx| cx.quit());
    }

    #[gpui::test]
    fn sidebar_search_collapse_and_rich_html_render(cx: &mut TestAppContext) {
        let Some((backend, _env)) = mock_backend("rich") else { return };
        bind(cx);
        let theme = Theme::from_palette(&Palette::default(), |_| true);
        let (view, cx) = cx.add_window_view(|w, cx| Studio::new(backend, theme, w, cx));
        cx.run_until_parked();
        view.update(cx, |s, cx| {
            assert_eq!(s.filtered_threads(cx).len(), 4);
            s.search_input.update(cx, |i, cx| i.set_text("dentist", cx));
            assert_eq!(s.filtered_threads(cx).len(), 1);
            assert_eq!(s.filtered_threads(cx)[0].id, "th-21c9");
            s.search_input.update(cx, |i, cx| i.set_text("", cx));

            // Inject a rich Markdown + HTML assistant event and toggle its preview mode.
            if let Some(cur) = s.current.as_mut() {
                cur.events.push(Event {
                    seq: 99,
                    ts: "2026-12-15T17:00:00Z".into(),
                    kind: EventKind::Assistant,
                    text: "## Summary\n\n| Key | Val |\n| --- | --- |\n| Safe | **Yes** |\n\n```html\n<div><b>Preview</b><script>alert(1)</script></div>\n```\n\n<table><tr><th>A</th></tr><tr><td>1</td></tr></table>".into(),
                    data: Default::default(),
                });
            }
            s.toggle_html_mode("a-99-b2".into(), cx);
            assert!(s.html_toggles.contains("a-99-b2"));
            s.sidebar_open = false;
            cx.notify();
        });
        cx.run_until_parked();
        view.update(cx, |s, _| {
            assert!(!s.sidebar_open);
            s.stop_watch();
        });
        cx.update(|_, cx| cx.quit());
    }

    #[gpui::test]
    fn missing_backend_shows_message(cx: &mut TestAppContext) {
        let backend = Backend { ai_bin: "/nonexistent/obuntu-ai".into(), usage_bin: "/nonexistent/u".into(), accounts_bin: "/nonexistent/a".into() };
        let theme = Theme::from_palette(&Palette::default(), |_| true);
        let (view, cx) = cx.add_window_view(|w, cx| Studio::new(backend, theme, w, cx));
        cx.run_until_parked();
        view.update(cx, |s, _| {
            assert!(matches!(s.backend_problem, Some(BackendError::NotInstalled(_))));
            assert!(s.usage_note.is_some());
        });
    }
}
