//! obuntu-ai-studio: the optional native "Obuntu AI" window (Rust + GPUI).
//!
//! A front end only: every bit of state, routing and sandboxing lives in the
//! backend (`obuntu-ai threads ...`, docs/AI-THREADS-API.md).
//!
//!   obuntu-ai-studio                 open (or focus the open window)
//!   obuntu-ai-studio --thread ID     open a thread
//!   obuntu-ai-studio --self-test     check the backend contract without a window
//!   obuntu-ai-studio --version

mod app;
mod input;
mod rich;
mod single;
mod theme;

use gpui::{px, size, App, AppContext, Bounds, KeyBinding, WindowBounds, WindowDecorations, WindowOptions};
use obuntu_ai_core::cli::Backend;

const APP_ID: &str = "obuntu-ai-studio";

fn usage() -> ! {
    println!(
        "Usage: obuntu-ai-studio [--thread ID]\n       obuntu-ai-studio --self-test\n       obuntu-ai-studio --version\n\n\
         Obuntu AI: threads across Claude, Codex, Gemini, Antigravity, OpenCode and local models.\n\
         Needs the obuntu-ai backend. OBUNTU_AI_BIN / OBUNTU_AI_USAGE_BIN override the backend commands."
    );
    std::process::exit(0)
}

/// Non-graphical check of every read-only contract command. Exit 0 when all parse.
fn self_test() -> i32 {
    let b = Backend::from_env();
    let mut bad = 0;
    let mut report = |name: &str, r: Result<String, String>| match r {
        Ok(s) => println!("ok    {name}: {s}"),
        Err(e) => {
            bad += 1;
            println!("FAIL  {name}: {e}")
        }
    };
    let threads = b.list_threads().map_err(|e| e.to_string());
    report("threads list", threads.as_ref().map(|t| format!("{} threads", t.len())).map_err(Clone::clone));
    if let Ok(Some(first)) = threads.as_ref().map(|t| t.first().cloned()) {
        report(
            "threads show",
            b.show_thread(&first.id).map(|t| format!("{} events in {}", t.events.len(), t.summary.id)).map_err(|e| e.to_string()),
        );
        report("threads diff", b.diff(&first.id).map(|d| format!("{} files", d.files.len())).map_err(|e| e.to_string()));
    }
    report("accounts", b.accounts().map(|a| format!("{} accounts", a.len())).map_err(|e| e.to_string()));
    match b.providers() {
        Ok(p) => println!("ok    threads providers: {} choices", p.len()),
        Err(e) => println!("info  threads providers: {e} (optional; picker falls back to accounts)"),
    }
    report(
        "usage --paid",
        b.usage_raw().map(|v| format!("{} paid chips", obuntu_ai_core::usage::parse_usage(&v).len())).map_err(|e| e.to_string()),
    );
    match b.watch() {
        Ok(mut c) => {
            println!("ok    threads watch: started");
            let _ = c.kill();
            let _ = c.wait();
        }
        Err(e) => report("threads watch", Err(e.to_string())),
    }
    if bad == 0 { 0 } else { 1 }
}

fn main() {
    let mut thread: Option<String> = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--version" | "-V" => {
                println!("obuntu-ai-studio {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            "--self-test" => std::process::exit(self_test()),
            "--thread" => thread = args.next().filter(|s| !s.is_empty()),
            s if s.starts_with("--thread=") => thread = Some(s["--thread=".len()..].to_string()),
            "-h" | "--help" => usage(),
            other => {
                eprintln!("obuntu-ai-studio: unknown option {other} (try --help)");
                std::process::exit(2);
            }
        }
    }

    let request = match &thread {
        Some(id) => single::Request::Thread(id.clone()),
        None => single::Request::Focus,
    };
    if single::forward(&request) {
        return; // the running window took it
    }
    let (tx, rx) = async_channel::unbounded::<single::Request>();
    if let Err(e) = single::listen(move |r| {
        let _ = tx.send_blocking(r);
    }) {
        if e.kind() == std::io::ErrorKind::AddrInUse && single::forward(&request) {
            return;
        }
        eprintln!("obuntu-ai-studio: single-instance socket unavailable ({e}); continuing");
    }

    gpui_platform::application().run(move |cx: &mut App| {
        cx.bind_keys(input::bindings());
        cx.bind_keys([
            KeyBinding::new("ctrl-n", app::NewThread, None),
            KeyBinding::new("ctrl-enter", app::SendNow, None),
            KeyBinding::new("enter", app::Submit, Some(input::CONTEXT)),
            KeyBinding::new("ctrl-k", app::SwitchModel, None),
            KeyBinding::new("escape", app::Dismiss, None),
            KeyBinding::new("tab", app::FocusNext, None),
            KeyBinding::new("shift-tab", app::FocusPrev, None),
            KeyBinding::new("ctrl-r", app::Refresh, None),
            KeyBinding::new("ctrl-q", app::Quit, None),
        ]);
        cx.on_action(|_: &app::Quit, cx| cx.quit());
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                single::cleanup();
                cx.quit();
            }
        })
        .detach();

        let theme = app::load_theme(cx);
        let bounds = Bounds::centered(None, size(px(1180.), px(760.)), cx);
        let opening = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                app_id: Some(APP_ID.into()),
                titlebar: Some(gpui::TitlebarOptions { title: Some("Obuntu AI".into()), ..Default::default() }),
                window_decorations: Some(WindowDecorations::Server),
                window_min_size: Some(size(px(720.), px(440.))),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| app::Studio::new(Backend::from_env(), theme, window, cx)),
        );
        cx.activate(true);

        cx.spawn(async move |cx| {
            let window = match opening.await {
                Ok(w) => w,
                Err(e) => {
                    eprintln!("obuntu-ai-studio: could not open a window: {e:#}");
                    single::cleanup();
                    cx.update(|cx| cx.quit());
                    return;
                }
            };
            if let Some(id) = thread {
                let _ = window.update(cx, |studio, _, cx| studio.open_thread(id, cx));
            }
            // Later launches: focus this window and maybe open a thread.
            while let Ok(req) = rx.recv().await {
                let _ = window.update(cx, |studio, w, cx| {
                    w.activate_window();
                    if let single::Request::Thread(id) = req {
                        studio.open_thread(id, cx);
                    }
                });
                // Hyprland ignores activation requests without a fresh input
                // serial (misc:focus_on_activate); ask it directly.
                if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some() {
                    let _ = std::process::Command::new("hyprctl")
                        .args(["dispatch", "focuswindow", &format!("class:^({APP_ID})$")])
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null())
                        .status();
                }
            }
        })
        .detach();
    });
    single::cleanup();
}
