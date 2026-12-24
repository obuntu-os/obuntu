#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(windows)]
mod win_wm;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("obuntu-win-wm {}", env!("CARGO_PKG_VERSION"));
        return;
    }

    #[cfg(windows)]
    {
        if let Err(e) = win_wm::run() {
            eprintln!("obuntu-win-wm error: {e}");
            std::process::exit(1);
        }
    }

    #[cfg(not(windows))]
    {
        println!(
            "obuntu-win-wm {} (Win32/DWM tiling WM — cross-compile with --target x86_64-pc-windows-gnullvm to run on Windows)",
            env!("CARGO_PKG_VERSION")
        );
    }
}
