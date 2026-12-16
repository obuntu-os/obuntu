//! The Obuntu AI window: work list (left), the open thread (right), the
//! composer, and the paid-allowance strip along the bottom.
//!
//! All state lives in the backend; this view only mirrors it. Every backend
//! call runs on the background executor; the live view is one
//! `threads watch --jsonl` child, stopped while the window is hidden.

use std::collections::{BTreeMap, HashSet};
use std::io::BufReader;
use std::process::Child;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    actions, deferred, div, prelude::*, px, AnyElement, App, ClickEvent, Context, Entity, FocusHandle,
    Focusable, FontWeight, PathPromptOptions, ScrollHandle, SharedString, Task, Window, WindowVisibility,
};
use obuntu_ai_core::cli::{Backend, BackendError};
use obuntu_ai_core::stream::{StreamItem, WatchReader};
use obuntu_ai_core::theme::Palette;
use obuntu_ai_core::usage::{parse_usage, UsageChip};
use obuntu_ai_core::*;

use crate::input::{InputColors, TextInput};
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
    route: Route,
    sandbox: bool,
    new_mode: bool,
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
        let composer = cx.new(|cx| TextInput::new(cx, "Describe the job  ·  Alt+Space to speak", ic));
        let model_input = cx.new(|cx| TextInput::new(cx, "default model", ic));
        let folder_input = cx.new(|cx| TextInput::new(cx, "project folder", ic));
        let start_dir = std::env::current_dir()
            .ok()
            .map(|p| p.display().to_string())
            .filter(|p| p != "/")
            .unwrap_or_else(home);
        folder_input.update(cx, |i, cx| i.set_text(tilde(&start_dir), cx));

        let subs = vec![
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
            route: Route::auto(),
            sandbox: true,
            new_mode: false,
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
        for i in [&self.composer, &self.model_input, &self.folder_input] {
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
                    if s.selected.is_none() && !s.new_mode && s.current.is_none() {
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
            self.busy = Some("Sending…".into());
            self.bg(cx, move |b| b.send(&id, &prompt), |s, r, cx| {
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
                "stop" => "Stopping…",
                "apply" => "Applying changes…",
                "discard" => "Discarding…",
                _ => "Working…",
            }
            .into(),
        );
        self.bg(cx, move |b| b.simple(verb, &id), move |s, r, cx| {
            s.busy = None;
            match r {
                Ok(()) => {
                    s.notice = Some(Notice::Info(
                        match verb {
                            "apply" => "Changes applied to your project folder.",
                            "discard" => "Sandbox changes discarded.",
                            "stop" => "Stopped.",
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

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let now = now_epoch();
        let mut groups: BTreeMap<String, Vec<&ThreadSummary>> = BTreeMap::new();
        for th in &self.threads {
            groups.entry(th.project.clone()).or_default().push(th);
        }
        // Most recently active project first.
        let mut groups: Vec<_> = groups.into_iter().collect();
        groups.sort_by(|a, b| {
            let ma = a.1.iter().map(|x| x.updated_at.as_str()).max().unwrap_or("");
            let mb = b.1.iter().map(|x| x.updated_at.as_str()).max().unwrap_or("");
            mb.cmp(ma)
        });
        let waiting: Vec<&ThreadSummary> = self.threads.iter().filter(|x| x.needs_user.on).collect();

        let row = |th: &ThreadSummary, key: &str, cx: &mut Context<Self>| -> AnyElement {
            let sel = self.selected.as_deref() == Some(th.id.as_str()) && !self.new_mode;
            let id = th.id.clone();
            let hover = t.hover();
            div()
                .id(SharedString::from(format!("{key}-{}", th.id)))
                .tab_index(0)
                .flex()
                .items_center()
                .gap_2()
                .h(px(30.))
                .px(px(10.))
                .mx(px(6.))
                .rounded(px(6.))
                .border_1()
                .border_color(gpui::transparent_black())
                .when(sel, |d| d.bg(t.selected()))
                .hover(move |s| s.bg(hover))
                .focus_visible({
                    let a = t.accent;
                    move |s| s.border_color(a)
                })
                .cursor_pointer()
                .on_click(cx.listener(move |s, _: &ClickEvent, _, cx| s.open_thread(id.clone(), cx)))
                .child(t.dot(t.status(th.status_class())))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.5))
                        .text_color(if sel { t.fg } else { t.fg.opacity(0.86) })
                        .child(th.display_title().to_string()),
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

        let mut list = div().id("thread-list").flex().flex_col().flex_1().min_h_0().overflow_y_scroll().pb(px(8.));
        if !waiting.is_empty() {
            list = list.child(self.section_label("Needs you", None));
            for th in &waiting {
                list = list.child(row(th, "w", cx));
            }
        }
        for (project, items) in &groups {
            list = list.child(self.section_label(project_name(project), Some(tilde(project))));
            for th in items {
                list = list.child(row(th, "t", cx));
            }
        }
        if self.threads.is_empty() && self.backend_problem.is_none() && self.loaded_once {
            list = list.child(
                div().px(px(16.)).py(px(12.)).text_size(px(12.)).text_color(t.muted).child("No threads yet. Start one with New."),
            );
        }

        div()
            .flex()
            .flex_col()
            .w(px(272.))
            .flex_none()
            .h_full()
            .border_r_1()
            .border_color(t.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(px(48.))
                    .px(px(14.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().size(px(8.)).rounded(px(2.)).border_1().border_color(t.fg))
                            .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child("Obuntu AI")),
                    )
                    .child(
                        t.button("new-thread", "New")
                            .child(t.kbd("Ctrl+N"))
                            .on_click(cx.listener(|s, _: &ClickEvent, w, cx| s.new_thread(&NewThread, w, cx))),
                    ),
            )
            .child(list)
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
        let bar = div().flex().items_center().gap_3().h(px(56.)).px(px(20.)).border_b_1().border_color(t.border).flex_none();
        if self.new_mode || self.current.is_none() {
            let title = if self.new_mode { "New thread" } else if self.selected.is_some() { "Loading…" } else { "Obuntu AI" };
            return bar
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child(title))
                        .child(div().text_size(px(11.)).text_color(t.muted).child(
                            "Describe the job. Auto picks the provider and account with the most allowance left; sandboxed work comes back as a diff to apply.",
                        )),
                )
                .into_any_element();
        }
        let th = &self.current.as_ref().unwrap().summary;
        let sandboxed = th.sandbox.is_isolated();
        let working = th.status_class() == StatusClass::Working;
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
                        .child(t.dot(t.status(th.status_class())))
                        .child(div().min_w_0().truncate().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child(th.display_title().to_string()))
                        .child(div().flex_none().text_size(px(11.)).text_color(t.muted).child(th.status.replace('_', " "))),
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
        let mut col = div().flex().flex_col().gap(px(14.)).px(px(28.)).py(px(20.)).max_w(px(860.)).w_full();
        if let Some(th) = &self.current {
            let who = if th.summary.provider_label.is_empty() { provider_name(&th.summary.provider) } else { th.summary.provider_label.clone() };
            for ev in &th.events {
                col = col.child(self.render_event(ev, &who, cx));
            }
            if th.events.is_empty() {
                col = col.child(div().text_color(t.muted).text_size(px(12.)).child("Nothing here yet."));
            }
        } else if self.new_mode {
            col = col.child(self.render_new_hints());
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

    fn render_new_hints(&self) -> impl IntoElement {
        let t = &self.theme;
        let item = |k: &'static str, v: &'static str| {
            div()
                .flex()
                .gap_3()
                .child(div().w(px(130.)).flex_none().text_size(px(12.)).text_color(t.fg).child(k))
                .child(div().text_size(px(12.)).text_color(t.muted).child(v))
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .pt(px(24.))
            .child(item("Auto routing", "Uses the account with the most allowance left, across every provider and account you've signed in."))
            .child(item("Sandbox", "Works on a copy or git worktree. You review the diff, then Apply or Discard."))
            .child(item("Direct", "Works straight in the folder. For quick, trusted edits."))
            .child(item("Local models", "Pick Ollama or another engine on this computer: private, no quota."))
            .child(item("Voice", "Alt+Space, then speak: your words land here."))
            .child(item("Hand-offs", "When the Pilot or a tool needs you, the thread moves to Needs you."))
    }

    fn render_event(&self, ev: &Event, who: &str, cx: &mut Context<Self>) -> AnyElement {
        let t = &self.theme;
        let label = |s: String| div().text_size(px(10.5)).font_weight(FontWeight::SEMIBOLD).text_color(t.muted).child(s.to_uppercase());
        match &ev.kind {
            EventKind::User => div()
                .flex()
                .flex_col()
                .gap_1()
                .pl(px(12.))
                .border_l_2()
                .border_color(t.fg.opacity(0.5))
                .child(label("You".into()))
                .child(self.render_text(&ev.text))
                .into_any_element(),
            EventKind::Assistant => {
                let name = ev.data.get("provider").and_then(|v| v.as_str()).map(provider_name).unwrap_or_else(|| who.to_string());
                div().flex().flex_col().gap_1().pl(px(14.)).child(label(name)).child(self.render_text(&ev.text)).into_any_element()
            }
            EventKind::Tool => div()
                .flex()
                .gap_2()
                .pl(px(14.))
                .font_family(t.mono.clone())
                .text_size(px(11.5))
                .text_color(t.muted)
                .child("›")
                .child(div().min_w_0().truncate().child(ev.text.clone()))
                .into_any_element(),
            EventKind::Status => {
                div().pl(px(14.)).text_size(px(11.5)).text_color(t.muted).child(ev.text.clone()).into_any_element()
            }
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
                    .rounded(px(8.))
                    .border_1()
                    .border_color(t.yellow.opacity(0.6))
                    .bg(t.yellow.opacity(0.06))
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
                    .child(self.render_text(&ev.text))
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
                .rounded(px(6.))
                .border_1()
                .border_color(t.red.opacity(0.6))
                .text_size(px(12.))
                .child(t.dot(t.red))
                .child(div().flex_1().child(ev.text.clone()))
                .into_any_element(),
            EventKind::Diff => self.render_diff(ev, cx),
            EventKind::Other(k) => div()
                .pl(px(14.))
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

    /// Markdown-ish: ``` fences (mono block), # headings, - bullets, paragraphs.
    fn render_text(&self, text: &str) -> AnyElement {
        let t = &self.theme;
        let mut out = div().flex().flex_col().gap(px(4.)).text_size(px(13.)).text_color(t.fg);
        let mut in_code = false;
        let mut code: Vec<String> = Vec::new();
        let flush_code = |code: &mut Vec<String>| {
            let mut b = div()
                .flex()
                .flex_col()
                .my(px(2.))
                .px(px(12.))
                .py(px(8.))
                .rounded(px(6.))
                .bg(t.surface)
                .border_1()
                .border_color(t.border)
                .font_family(t.mono.clone())
                .text_size(px(12.));
            for l in code.drain(..) {
                b = b.child(div().whitespace_nowrap().child(if l.is_empty() { " ".into() } else { l.replace('\t', "    ") }));
            }
            b
        };
        for line in text.lines() {
            if line.trim_start().starts_with("```") {
                if in_code {
                    out = out.child(flush_code(&mut code));
                }
                in_code = !in_code;
                continue;
            }
            if in_code {
                code.push(line.to_string());
                continue;
            }
            let l = line.trim_end();
            if l.is_empty() {
                out = out.child(div().h(px(4.)));
            } else if let Some(h) = l.strip_prefix("### ").or(l.strip_prefix("## ")).or(l.strip_prefix("# ")) {
                out = out.child(div().pt(px(4.)).font_weight(FontWeight::SEMIBOLD).child(h.to_string()));
            } else if let Some(b) = l.strip_prefix("- ").or(l.strip_prefix("* ")) {
                out = out.child(
                    div().flex().gap_2().pl(px(4.)).child(div().text_color(t.muted).child("•")).child(div().flex_1().child(b.to_string())),
                );
            } else {
                out = out.child(div().child(l.to_string()));
            }
        }
        if in_code && !code.is_empty() {
            out = out.child(flush_code(&mut code));
        }
        out.into_any_element()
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
        let can_send = self.busy.is_none();
        div()
            .flex_none()
            .flex()
            .flex_col()
            .items_center()
            .px(px(20.))
            .pb(px(14.))
            .pt(px(6.))
            .child(
                div()
                    .w_full()
                    .max_w(px(860.))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p(px(10.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(t.border)
                    .bg(t.surface)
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
                            .min_h(px(28.))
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
                                    .child(div().text_color(t.muted).child("▾"))
                                    .child(t.kbd("Ctrl+K"))
                                    .on_click(cx.listener(|s, _: &ClickEvent, w, cx| s.switch_model(&SwitchModel, w, cx))),
                            )
                            .when(fresh, |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .w(px(130.))
                                        .h(px(26.))
                                        .px(px(8.))
                                        .rounded(px(6.))
                                        .border_1()
                                        .border_color(t.border)
                                        .text_size(px(12.))
                                        .child(self.model_input.clone()),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .rounded(px(6.))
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
                                        .min_w(px(160.))
                                        .h(px(26.))
                                        .px(px(8.))
                                        .gap_2()
                                        .rounded(px(6.))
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
                            .child(
                                t.primary("send", if fresh { "Start" } else { "Send" })
                                    .when(!can_send, |b| b.opacity(0.5))
                                    .child(div().text_size(px(10.)).opacity(0.7).child("Ctrl+↵"))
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
                .child(self.render_timeline(cx))
                .child(self.render_composer(cx))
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

    fn mock_backend(tag: &str) -> Option<Backend> {
        if std::process::Command::new("python3").arg("-c").arg("pass").status().map(|s| !s.success()).unwrap_or(true) {
            return None;
        }
        let dev = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("dev");
        let state = std::env::temp_dir().join(format!("obuntu-ai-studio-ui-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&state);
        std::env::set_var("OBUNTU_AI_MOCK_DIR", &state);
        Some(Backend {
            ai_bin: dev.join("obuntu-ai").display().to_string(),
            usage_bin: dev.join("obuntu-ai-usage").display().to_string(),
            accounts_bin: dev.join("obuntu-ai-accounts").display().to_string(),
        })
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
        let Some(backend) = mock_backend("render") else { return };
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
