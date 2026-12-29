//! Standalone cross-platform (Linux & Windows) `obuntu-mac-sdk` clean-room macOS SDK generator CLI.

use std::env;

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() < 2 {
        let _ = obuntu_mac_builder::cli_sdk(&[], None);
        std::process::exit(1);
    }
    if let Err(e) = obuntu_mac_builder::cli_sdk(&args[1..], None) {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
