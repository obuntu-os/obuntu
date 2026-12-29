//! Standalone cross-platform (Linux & Windows) `obuntu-mac-build` CLI.
//!
//! Subcommands:
//!   obuntu-mac-build probe
//!   obuntu-mac-build sdk generate --out <ObuntuMacOSX.sdk> [--inventory <file>]
//!   obuntu-mac-build build --name <App> --sdk <dir> --out <dir> [opts] <sources...>
//!   obuntu-mac-build lipo -o <universal> <slice1> <slice2> [...]
//!   obuntu-mac-build codesign [--verify] [--identifier <id>] [opts] <macho-or-app>
//!   obuntu-mac-build dmg --app <App.app> -o <Out.dmg> [--volume-name <Name>]
//!   obuntu-mac-build pkg --app <App.app> -o <Out.pkg> [--bundle-id <id>] [--version <ver>]
//!   obuntu-mac-build validate [--store|--notarize] <App.app|App.dmg|App.pkg>
//!   obuntu-mac-build notarize <submit|status> --issuer-id <UUID> --key-id <KID> --key-p8 <file> <arg>
//!   obuntu-mac-build staple --ticket <ticket.der> <App.app|App.dmg>

use std::env;

fn main() {
    obuntu_mac_builder::driver::check_darwin_ld_trampoline();

    let args: Vec<String> = env::args().collect();
    if args.len() < 2 || matches!(args[1].as_str(), "-h" | "--help" | "help") {
        eprintln!(
            "obuntu-mac-build — Apple-Free Cross-Platform macOS App Builder (Linux & Windows)\n\n\
             Usage:\n  \
               obuntu-mac-build probe\n  \
               obuntu-mac-build sdk generate --out <ObuntuMacOSX.sdk> [--inventory <abi-inventory.txt>]\n  \
               obuntu-mac-build build --name <App> --sdk <dir> --out <dir> [opts] <sources...>\n  \
               obuntu-mac-build lipo -o <universal> <slice1> <slice2> [...]\n  \
               obuntu-mac-build codesign [--verify] [--identifier <id>] [opts] <macho-or-app>\n  \
               obuntu-mac-build dmg --app <App.app> -o <Out.dmg> [--volume-name <Name>]\n  \
               obuntu-mac-build pkg --app <App.app> -o <Out.pkg> [--bundle-id <id>] [--version <ver>]\n  \
               obuntu-mac-build validate [--store|--notarize] <App.app|App.dmg|App.pkg>\n  \
               obuntu-mac-build notarize <submit|status> --issuer-id <UUID> --key-id <KID> --key-p8 <file> <arg>\n  \
               obuntu-mac-build staple --ticket <ticket.der> <App.app|App.dmg|App.pkg>"
        );
        std::process::exit(if args.len() < 2 { 1 } else { 0 });
    }

    let res = match args[1].as_str() {
        "probe" => obuntu_mac_builder::cli_probe(),
        "sdk" => obuntu_mac_builder::cli_sdk(&args[2..], None),
        "build" => obuntu_mac_builder::cli_build(&args[2..]),
        "lipo" => obuntu_mac_builder::cli_lipo(&args[2..]),
        "codesign" => obuntu_mac_builder::cli_codesign(&args[2..]),
        "dmg" => obuntu_mac_builder::cli_dmg(&args[2..]),
        "pkg" => obuntu_mac_builder::cli_pkg(&args[2..]),
        "validate" => obuntu_mac_builder::cli_validate(&args[2..]),
        "notarize" => obuntu_mac_builder::cli_notarize(&args[2..]),
        "staple" => obuntu_mac_builder::cli_staple(&args[2..]),
        other => Err(format!("unknown subcommand: {other}")),
    };

    if let Err(e) = res {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
