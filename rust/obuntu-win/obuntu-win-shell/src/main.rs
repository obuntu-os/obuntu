#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(windows)]
mod win_shell;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("obuntu-win-shell {}", env!("CARGO_PKG_VERSION"));
        return;
    }

    #[cfg(windows)]
    {
        win_shell::enable_dpi_awareness();
        let res = if args.iter().any(|a| a == "--supervisor") {
            win_shell::run_supervisor()
        } else if args.iter().any(|a| a == "--palette") {
            win_shell::run_palette()
        } else if args.iter().any(|a| a == "--dock") {
            win_shell::run_dock()
        } else if args.iter().any(|a| a == "--perf") {
            win_shell::run_perf_overlay()
        } else if args.iter().any(|a| a == "--clipboard") {
            win_shell::run_clipboard_overlay()
        } else if args.iter().any(|a| a == "--switcher") {
            win_shell::run_switcher_overlay()
        } else if args.iter().any(|a| a == "--ai") {
            win_shell::run_ai_overlay()
        } else if let Some(pos) = args.iter().position(|a| a == "--notes") {
            let file = args.get(pos + 1).filter(|a| !a.starts_with('-')).map(std::path::PathBuf::from);
            win_shell::run_notes_overlay(file)
        } else if args.iter().any(|a| a == "--cheatsheet") {
            win_shell::run_cheatsheet_overlay()
        } else if args.iter().any(|a| a == "--power") {
            win_shell::run_power_overlay()
        } else {
            win_shell::run_topbar()
        };
        if let Err(e) = res {
            eprintln!("obuntu-win-shell error: {e}");
            std::process::exit(1);
        }
    }

    #[cfg(not(windows))]
    {
        println!(
            "obuntu-win-shell {} (Native Win32 AppBar top bar + Alt+Space palette + Explorer-free supervisor)",
            env!("CARGO_PKG_VERSION")
        );
    }
}
