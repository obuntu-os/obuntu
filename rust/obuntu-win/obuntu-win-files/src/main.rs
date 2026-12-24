#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod browser;
#[cfg(windows)]
mod win_gui;

use browser::{default_home_dir, list_directory};
use std::path::PathBuf;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("obuntu-win-files {}", env!("CARGO_PKG_VERSION"));
        return;
    }

    // Native lightweight Win32/GDI+ image viewer mode (replaces Windows Photos & Paint)
    if let Some(pos) = args.iter().position(|a| a == "--view") {
        let Some(img) = args.get(pos + 1).map(PathBuf::from) else {
            eprintln!("usage: obuntu-win-files --view <image-path>");
            std::process::exit(2);
        };
        #[cfg(windows)]
        {
            if let Err(e) = win_gui::run_image_viewer(img) {
                eprintln!("obuntu-win-files --view error: {e}");
                std::process::exit(1);
            }
        }
        #[cfg(not(windows))]
        {
            println!("obuntu-win-files --view {} (Windows native GDI+ image viewer)", img.display());
        }
        return;
    }

    // CLI inspection mode (also used by `obuntu-win vm-verify` to smoke-test Flea!)
    if let Some(pos) = args.iter().position(|a| a == "--list") {
        let dir = args
            .get(pos + 1)
            .map(PathBuf::from)
            .unwrap_or_else(default_home_dir);
        let hidden = args.iter().any(|a| a == "--all");
        let entries = list_directory(&dir, hidden);
        if args.iter().any(|a| a == "--json") {
            println!(
                "{}",
                serde_json::to_string_pretty(&entries).unwrap_or_else(|_| "[]".into())
            );
        } else {
            for e in entries {
                let kind = if e.is_dir { "DIR " } else { "FILE" };
                println!("{kind}  {:>10}  {}", browser::format_size(e.size_bytes), e.name);
            }
        }
        return;
    }

    let start_dir = args
        .iter()
        .skip(1)
        .find(|a| !a.starts_with('-'))
        .map(PathBuf::from)
        .unwrap_or_else(default_home_dir);

    #[cfg(windows)]
    {
        if let Err(e) = win_gui::run(start_dir) {
            eprintln!("obuntu-win-files error: {e}");
            std::process::exit(1);
        }
    }

    #[cfg(not(windows))]
    {
        let entries = list_directory(&start_dir, false);
        println!(
            "obuntu-win-files {} — {} ({} visible items; cross-compile to Windows for native GUI)",
            env!("CARGO_PKG_VERSION"),
            start_dir.display(),
            entries.len()
        );
    }
}
