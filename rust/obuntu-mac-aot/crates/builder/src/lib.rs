//! `obuntu-mac-builder` — Apple-Free Cross-Platform (Linux & Windows) macOS Cross-Build Toolchain.
//!
//! Pure Rust (`std`-only, zero external crates, zero Unix shell dependencies):
//! - [`sdk`]: Clean-room macOS 14.0 SDK generator (Apple TBD v4 stubs + C/ObjC/Metal headers + Swift modulemaps)
//! - [`toolchain`]: Linux & Windows native discovery of `clang`, `ld64.lld`/`rust-lld`, `rustc`, `swiftc`
//! - [`driver`]: Optimized C/C++/ObjC/ObjC++/Rust/Swift cross-compiler driver (`-O3`, ThinLTO, `-dead_strip`, `apple-m1` / `haswell`, `.dSYM` split)
//! - [`lipo`]: Pure-Rust Universal Fat Mach-O (`FAT_MAGIC` / `FAT_MAGIC_64`) creator & extractor
//! - [`codesign`]: Pure-Rust SHA-256 `LC_CODE_SIGNATURE` (`v0x20500`, `CS_RUNTIME`, Requirements, `CodeResources` v2, XML+DER entitlements, ad-hoc & Apple Developer ID/Store CMS `.p12`/PEM signing + RFC 3161 TSA)
//! - [`bundle`]: Complete macOS `.app` bundle packager (`Info.plist`, `PkgInfo`, 1024px `ic10` `.icns`, `CodeResources` v2, `.dSYM`)
//! - [`dmg`]: Pure-Rust Apple UDIF `UDZO` (`.dmg`) disk image creator (GPT + HFS+ + `/Applications` symlink)
//! - [`pkg_writer`]: Pure-Rust Apple Mac App Store flat Product Archive (`.pkg`) creator (`xar!` + `Distribution` + `Bom` + CPIO/gzip + XAR CMS `productsign`)
//! - [`store`]: Apple Mac App Store & Gatekeeper Notarization preflight compliance validator
//! - [`notary`]: Apple Notary API v2 client & `.app`/`.dmg` notarization ticket stapler

pub mod bundle;
pub mod codesign;
pub mod deflate;
pub mod dmg;
pub mod driver;
pub mod headers;
pub mod lipo;
pub mod notary;
pub mod pkg_writer;
pub mod sdk;
pub mod sha256;
pub mod store;
pub mod toolchain;

use crate::codesign::{AdHocSignOptions, CmsSigningIdentity};
use crate::dmg::DmgOptions;
use crate::driver::{ArchTarget, BuildProfile, BuildRequest, LtoMode};
use crate::lipo::MacArch;
use crate::notary::NotaryCredentials;
use crate::pkg_writer::PkgOptions;
use crate::sdk::SymbolInventory;
use crate::toolchain::HostToolchain;
use std::fs;
use std::path::{Path, PathBuf};

/// Run `probe` subcommand printing host cross-build toolchain details.
pub fn cli_probe() -> Result<(), String> {
    let tc = HostToolchain::discover();
    println!("{}", tc.report());
    Ok(())
}

/// Run `sdk generate` subcommand with an optional live symbol inventory.
pub fn cli_sdk(args: &[String], live_inventory: Option<&SymbolInventory>) -> Result<(), String> {
    if args.is_empty() || matches!(args[0].as_str(), "-h" | "--help" | "help") {
        eprintln!(
            "Usage:\n  \
             sdk generate --out <ObuntuMacOSX.sdk> [--inventory <abi-inventory.txt>]\n  \
             sdk probe"
        );
        return Ok(());
    }

    match args[0].as_str() {
        "probe" => cli_probe(),
        "generate" => {
            let mut out_dir: Option<PathBuf> = None;
            let mut inv_file: Option<PathBuf> = None;
            let mut i = 1usize;
            while i < args.len() {
                match args[i].as_str() {
                    "--out" | "-o" if i + 1 < args.len() => {
                        out_dir = Some(PathBuf::from(&args[i + 1]));
                        i += 2;
                    }
                    "--inventory" if i + 1 < args.len() => {
                        inv_file = Some(PathBuf::from(&args[i + 1]));
                        i += 2;
                    }
                    other if out_dir.is_none() && !other.starts_with('-') => {
                        out_dir = Some(PathBuf::from(other));
                        i += 1;
                    }
                    other => return Err(format!("unknown sdk generate flag: {other}")),
                }
            }
            let out = out_dir.ok_or("sdk generate requires --out <dir>")?;
            let loaded;
            let inv = if let Some(ref f) = inv_file {
                loaded = SymbolInventory::load_from_file(f)?;
                &loaded
            } else if let Some(live) = live_inventory {
                live
            } else {
                loaded = SymbolInventory::builtin_baseline();
                &loaded
            };
            let summary = sdk::generate_sdk(&out, inv)?;
            println!(
                "Generated clean-room macOS {} SDK at {}",
                sdk::SDK_VERSION,
                out.display()
            );
            println!(
                "  symbols={} objc_classes={} tbd_files={} headers={} frameworks={}",
                summary.total_symbols,
                summary.total_objc_classes,
                summary.tbd_files,
                summary.header_files,
                summary.frameworks.len()
            );
            Ok(())
        }
        other => Err(format!("unknown sdk subcommand: {other}")),
    }
}

/// Run `lipo` subcommand (pure-Rust Universal Fat Mach-O merger / inspector / extractor).
pub fn cli_lipo(args: &[String]) -> Result<(), String> {
    if args.is_empty() || matches!(args[0].as_str(), "-h" | "--help" | "help") {
        eprintln!(
            "Usage:\n  \
             lipo -o <universal> <slice1> <slice2> [...]\n  \
             lipo --info <macho>\n  \
             lipo --extract <arm64|x86_64> -o <out> <universal>"
        );
        return Ok(());
    }

    let mut out_path: Option<PathBuf> = None;
    let mut info_path: Option<PathBuf> = None;
    let mut extract_arch: Option<MacArch> = None;
    let mut inputs: Vec<PathBuf> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "-o" | "--out" | "-output" if i + 1 < args.len() => {
                out_path = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--info" | "-info" if i + 1 < args.len() => {
                info_path = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--extract" | "-thin" if i + 1 < args.len() => {
                extract_arch = Some(match args[i + 1].as_str() {
                    "arm64" | "aarch64" => MacArch::Arm64,
                    "x86_64" | "x64" => MacArch::X86_64,
                    other => return Err(format!("unknown arch for extract: {other}")),
                });
                i += 2;
            }
            "-create" => {
                i += 1;
            }
            other => {
                inputs.push(PathBuf::from(other));
                i += 1;
            }
        }
    }

    if let Some(p) = info_path {
        let data = fs::read(&p).map_err(|e| format!("failed to read {}: {e}", p.display()))?;
        let slices = lipo::inspect_slices(&data)?;
        println!("{} ({} slice(s)):", p.display(), slices.len());
        for s in slices {
            println!(
                "  arch={:<7} cpu={:#010x} subtype={:#x} offset={:#x} size={} align=2^{}",
                s.arch_name(),
                s.cpu_type,
                s.cpu_subtype,
                s.offset,
                s.size,
                s.align
            );
        }
        return Ok(());
    }

    if let Some(arch) = extract_arch {
        let inp = inputs.first().ok_or("lipo --extract requires an input binary")?;
        let out = out_path.ok_or("lipo --extract requires -o <out>")?;
        let data = fs::read(inp).map_err(|e| format!("failed to read {}: {e}", inp.display()))?;
        let slice = lipo::extract_slice(&data, arch)?;
        fs::write(&out, &slice).map_err(|e| format!("failed to write {}: {e}", out.display()))?;
        println!("Extracted {} slice ({} bytes) -> {}", arch.as_str(), slice.len(), out.display());
        return Ok(());
    }

    let out = out_path.ok_or("lipo requires -o <output>")?;
    let refs: Vec<&Path> = inputs.iter().map(|p| p.as_path()).collect();
    let slices = lipo::create_universal_files(&refs, &out)?;
    println!("Created Universal Fat Mach-O {} ({} slices):", out.display(), slices.len());
    for s in slices {
        println!("  {} offset={:#x} size={} bytes", s.arch_name(), s.offset, s.size);
    }
    Ok(())
}

/// Run `codesign` subcommand (ad-hoc OR Apple Developer ID / Store CMS `.p12`/PEM signing & verification).
pub fn cli_codesign(args: &[String]) -> Result<(), String> {
    if args.is_empty() || matches!(args[0].as_str(), "-h" | "--help" | "help") {
        eprintln!(
            "Usage:\n  \
             codesign [--identifier <id>] [--hardened-runtime] [--sandbox] [--entitlements <plist>]\n           \
                      [--sign-cert <cert.pem|cert.p12> --sign-key <key.pem> [--p12-pass <pass>] [--sign-chain <wwdr.pem>] [--team-id <TEAM>] [--timestamp-url <url>]]\n           \
                      <macho-or-app>\n  \
             codesign --verify <macho-or-app>"
        );
        return Ok(());
    }

    let mut verify = false;
    let mut identifier: Option<String> = None;
    let mut info_plist_path: Option<PathBuf> = None;
    let mut entitlements_path: Option<PathBuf> = None;
    let mut hardened_runtime = true;
    let mut sandbox = false;
    let mut sign_cert: Option<PathBuf> = None;
    let mut sign_key: Option<PathBuf> = None;
    let mut sign_chain: Option<PathBuf> = None;
    let mut p12_pass: Option<String> = None;
    let mut team_id: Option<String> = None;
    let mut timestamp_url: Option<String> = None;
    let mut target: Option<PathBuf> = None;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--verify" | "-v" => {
                verify = true;
                i += 1;
            }
            "--identifier" | "-i" if i + 1 < args.len() => {
                identifier = Some(args[i + 1].clone());
                i += 2;
            }
            "--info-plist" if i + 1 < args.len() => {
                info_plist_path = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--entitlements" if i + 1 < args.len() => {
                entitlements_path = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--hardened-runtime" => {
                hardened_runtime = true;
                i += 1;
            }
            "--no-hardened-runtime" => {
                hardened_runtime = false;
                i += 1;
            }
            "--sandbox" => {
                sandbox = true;
                i += 1;
            }
            "--sign-cert" | "--p12" if i + 1 < args.len() => {
                sign_cert = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--sign-key" if i + 1 < args.len() => {
                sign_key = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--sign-chain" if i + 1 < args.len() => {
                sign_chain = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--p12-pass" if i + 1 < args.len() => {
                p12_pass = Some(args[i + 1].clone());
                i += 2;
            }
            "--team-id" if i + 1 < args.len() => {
                team_id = Some(args[i + 1].clone());
                i += 2;
            }
            "--timestamp-url" if i + 1 < args.len() => {
                timestamp_url = Some(args[i + 1].clone());
                i += 2;
            }
            other if target.is_none() && !other.starts_with('-') => {
                target = Some(PathBuf::from(other));
                i += 1;
            }
            other => return Err(format!("unknown codesign flag: {other}")),
        }
    }

    let path = target.ok_or("codesign requires <macho-or-app>")?;
    let (macho_path, auto_plist, app_root) = resolve_sign_target(&path)?;
    let bytes = fs::read(&macho_path)
        .map_err(|e| format!("failed to read {}: {e}", macho_path.display()))?;

    if verify {
        let infos = codesign::verify_macho_signature(&bytes)?;
        println!(
            "VALID signature ({} slice(s)) for {}:",
            infos.len(),
            macho_path.display()
        );
        for info in infos {
            println!(
                "  arch={:<7} id={} cdhash={} pages={} special={} flags={:#x} ver={:#x} cms={} ent_xml={} ent_der={}",
                info.arch,
                info.identifier,
                info.cdhash_hex,
                info.code_slots,
                info.special_slots,
                info.flags,
                info.version,
                info.has_cms_signature,
                info.has_entitlements_xml,
                info.has_entitlements_der
            );
        }
        return Ok(());
    }

    let plist_bytes = match info_plist_path.or(auto_plist) {
        Some(p) if p.is_file() => Some(fs::read(&p).map_err(|e| format!("failed to read plist: {e}"))?),
        _ => None,
    };
    let plist_id = plist_bytes
        .as_deref()
        .and_then(|b| read_plist_string(&String::from_utf8_lossy(b), "CFBundleIdentifier"));
    let id = identifier.or(plist_id).unwrap_or_else(|| {
        macho_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("org.obuntu.app")
            .to_string()
    });
    let cms_identity = sign_cert.map(|cert_pem| CmsSigningIdentity {
        key_pem: sign_key.unwrap_or_else(|| cert_pem.clone()),
        cert_pem,
        chain_pem: sign_chain,
        p12_password: p12_pass,
        team_id,
        timestamp_url,
    });

    // Sign all nested Contents/Frameworks/*.dylib BEFORE sealing CodeResources v2 (Apple codesign --deep order!)
    if let Some(ref root) = app_root {
        let fw_dir = root.join("Contents").join("Frameworks");
        if fw_dir.is_dir() {
            if let Ok(rd) = fs::read_dir(&fw_dir) {
                for entry in rd.flatten() {
                    let lib_path = entry.path();
                    if lib_path.extension().and_then(|s| s.to_str()) == Some("dylib") && lib_path.is_file() {
                        let lib_bytes = fs::read(&lib_path)
                            .map_err(|e| format!("failed to read {}: {e}", lib_path.display()))?;
                        let stem = lib_path
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or("dylib");
                        let lib_id = format!("{id}.{stem}");
                        let lib_opts = AdHocSignOptions {
                            identifier: &lib_id,
                            info_plist: None,
                            code_resources: None,
                            entitlements: None,
                            hardened_runtime,
                            cms_identity: cms_identity.as_ref(),
                        };
                        let (signed_lib, _) = codesign::sign_macho_adhoc(&lib_bytes, &lib_opts)?;
                        codesign::verify_macho_signature(&signed_lib)?;
                        fs::write(&lib_path, &signed_lib)
                            .map_err(|e| format!("failed to write signed {}: {e}", lib_path.display()))?;
                    }
                }
            }
        }
    }

    let cr_bytes = match app_root {
        Some(ref root) => Some(codesign::generate_code_resources_v2(root)?),
        None => None,
    };
    let ent_bytes = match entitlements_path {
        Some(p) => Some(fs::read(&p).map_err(|e| format!("failed to read entitlements: {e}"))?),
        None if sandbox => Some(codesign::default_app_store_entitlements(true, true).into_bytes()),
        None => None,
    };
    let opts = AdHocSignOptions {
        identifier: &id,
        info_plist: plist_bytes.as_deref(),
        code_resources: cr_bytes.as_deref(),
        entitlements: ent_bytes.as_deref(),
        hardened_runtime,
        cms_identity: cms_identity.as_ref(),
    };
    let (signed, infos) = codesign::sign_macho_adhoc(&bytes, &opts)?;
    codesign::verify_macho_signature(&signed)?;
    fs::write(&macho_path, &signed)
        .map_err(|e| format!("failed to write signed binary {}: {e}", macho_path.display()))?;
    println!("Signed {} ({} slice(s)):", macho_path.display(), infos.len());
    for info in infos {
        println!(
            "  arch={:<7} id={} cdhash={} pages={} sig={} bytes cms={} flags={:#x} ver={:#x}",
            info.arch,
            info.identifier,
            info.cdhash_hex,
            info.code_slots,
            info.signature_size,
            info.has_cms_signature,
            info.flags,
            info.version
        );
    }
    Ok(())
}

/// Run `dmg` subcommand (pure-Rust UDIF `UDZO` + GPT + HFS+ `.dmg` creator).
pub fn cli_dmg(args: &[String]) -> Result<(), String> {
    if args.is_empty() || matches!(args[0].as_str(), "-h" | "--help" | "help") {
        eprintln!(
            "Usage:\n  \
             dmg --app <App.app> -o <Out.dmg> [--volume-name <Name>] [--no-applications-link] [--extra <path>]"
        );
        return Ok(());
    }
    let mut app_dir: Option<PathBuf> = None;
    let mut out_dmg: Option<PathBuf> = None;
    let mut vol_name: Option<String> = None;
    let mut include_apps_link = true;
    let mut extras = Vec::new();

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--app" | "-i" if i + 1 < args.len() => {
                app_dir = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "-o" | "--out" if i + 1 < args.len() => {
                out_dmg = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--volume-name" | "--name" if i + 1 < args.len() => {
                vol_name = Some(args[i + 1].clone());
                i += 2;
            }
            "--no-applications-link" => {
                include_apps_link = false;
                i += 1;
            }
            "--extra" if i + 1 < args.len() => {
                extras.push(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            other if app_dir.is_none() && !other.starts_with('-') => {
                app_dir = Some(PathBuf::from(other));
                i += 1;
            }
            other => return Err(format!("unknown dmg flag: {other}")),
        }
    }
    let app = app_dir.ok_or("dmg requires --app <App.app>")?;
    let default_name = app
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("ObuntuApp")
        .to_string();
    let vname = vol_name.unwrap_or_else(|| default_name.clone());
    let out = out_dmg.unwrap_or_else(|| app.with_extension("dmg"));
    let mut opts = DmgOptions::new(&vname);
    opts.include_applications_symlink = include_apps_link;
    opts.extra_files = extras;

    let rep = dmg::create_dmg_from_app(&app, &out, &opts)?;
    println!("Created UDIF .dmg: {}", rep.dmg_path.display());
    println!(
        "  volume=\"{}\" files={} folders={} raw={} bytes -> compressed={} bytes ({:.1}%)",
        rep.volume_name,
        rep.file_count,
        rep.folder_count,
        rep.raw_disk_bytes,
        rep.compressed_dmg_bytes,
        100.0 * (rep.compressed_dmg_bytes as f64) / (rep.raw_disk_bytes.max(1) as f64)
    );
    Ok(())
}

/// Run `pkg` subcommand (pure-Rust Apple Mac App Store flat Product Archive `.pkg` creator).
pub fn cli_pkg(args: &[String]) -> Result<(), String> {
    if args.is_empty() || matches!(args[0].as_str(), "-h" | "--help" | "help") {
        eprintln!(
            "Usage:\n  \
             pkg --app <App.app> -o <Out.pkg> [--bundle-id <id>] [--version <ver>] [--min-macos <14.0>]\n      \
                 [--installer-cert <cert.pem> --installer-key <key.pem> [--installer-chain <wwdr.pem>]]"
        );
        return Ok(());
    }
    let mut app_dir: Option<PathBuf> = None;
    let mut out_pkg: Option<PathBuf> = None;
    let mut bundle_id: Option<String> = None;
    let mut version: Option<String> = None;
    let mut min_macos = "14.0".to_string();
    let mut inst_cert: Option<PathBuf> = None;
    let mut inst_key: Option<PathBuf> = None;
    let mut inst_chain: Option<PathBuf> = None;
    let mut inst_p12_pass: Option<String> = None;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--app" | "-i" if i + 1 < args.len() => {
                app_dir = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "-o" | "--out" if i + 1 < args.len() => {
                out_pkg = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--bundle-id" if i + 1 < args.len() => {
                bundle_id = Some(args[i + 1].clone());
                i += 2;
            }
            "--version" if i + 1 < args.len() => {
                version = Some(args[i + 1].clone());
                i += 2;
            }
            "--min-macos" if i + 1 < args.len() => {
                min_macos = args[i + 1].clone();
                i += 2;
            }
            "--installer-cert" | "--installer-p12" if i + 1 < args.len() => {
                inst_cert = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--installer-key" if i + 1 < args.len() => {
                inst_key = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--installer-chain" if i + 1 < args.len() => {
                inst_chain = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--p12-pass" | "--installer-p12-pass" if i + 1 < args.len() => {
                inst_p12_pass = Some(args[i + 1].clone());
                i += 2;
            }
            other if app_dir.is_none() && !other.starts_with('-') => {
                app_dir = Some(PathBuf::from(other));
                i += 1;
            }
            other => return Err(format!("unknown pkg flag: {other}")),
        }
    }

    let app = app_dir.ok_or("pkg requires --app <App.app>")?;
    let title = app
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("ObuntuApp")
        .to_string();
    let plist_text = fs::read_to_string(app.join("Contents").join("Info.plist")).ok();
    let bid = bundle_id
        .or_else(|| plist_text.as_deref().and_then(|t| read_plist_string(t, "CFBundleIdentifier")))
        .unwrap_or_else(|| format!("org.obuntu.{}", title.to_ascii_lowercase()));
    let ver = version
        .or_else(|| {
            plist_text
                .as_deref()
                .and_then(|t| read_plist_string(t, "CFBundleShortVersionString"))
        })
        .unwrap_or_else(|| "1.0.0".to_string());
    let out = out_pkg.unwrap_or_else(|| app.with_extension("pkg"));
    let mut opts = PkgOptions::new(&title, &bid, &ver);
    opts.min_macos = min_macos;
    opts.installer_identity = inst_cert.map(|cert_pem| CmsSigningIdentity {
        key_pem: inst_key.unwrap_or_else(|| cert_pem.clone()),
        cert_pem,
        chain_pem: inst_chain,
        p12_password: inst_p12_pass,
        team_id: None,
        timestamp_url: None,
    });

    let rep = pkg_writer::create_pkg_from_app(&app, &out, &opts)?;
    println!("Created Apple flat Product Archive .pkg: {}", rep.pkg_path.display());
    println!(
        "  payload_files={} uncompressed={} bytes pkg_size={} bytes signed={}",
        rep.payload_files, rep.payload_uncompressed_bytes, rep.pkg_bytes, rep.signed
    );
    Ok(())
}

/// Run `validate` subcommand (Apple Mac App Store & Gatekeeper Notarization preflight audit).
pub fn cli_validate(args: &[String]) -> Result<(), String> {
    if args.is_empty() || matches!(args[0].as_str(), "-h" | "--help" | "help") {
        eprintln!(
            "Usage:\n  \
             validate [--store] <App.app | App.dmg | App.pkg>"
        );
        return Ok(());
    }
    let mut store_mode = true;
    let mut target: Option<PathBuf> = None;
    for a in args {
        match a.as_str() {
            "--store" | "--app-store" => store_mode = true,
            "--notarize" | "--gatekeeper" => store_mode = false,
            other if !other.starts_with('-') => target = Some(PathBuf::from(other)),
            other => return Err(format!("unknown validate flag: {other}")),
        }
    }
    let path = target.ok_or("validate requires <App.app|App.dmg|App.pkg>")?;
    let report = store::validate_artifact(&path, store_mode)?;
    print!("{}", report.render());
    if report.failures() > 0 {
        return Err(format!(
            "Apple compliance validation failed with {} failure(s)",
            report.failures()
        ));
    }
    Ok(())
}

/// Run `notarize` subcommand (Apple Notary API v2 submit / status / log / ticket).
pub fn cli_notarize(args: &[String]) -> Result<(), String> {
    if args.is_empty() || matches!(args[0].as_str(), "-h" | "--help" | "help") {
        eprintln!(
            "Usage:\n  \
             notarize submit [--wait] [--staple] --issuer-id <UUID> --key-id <KID> --key-p8 <AuthKey.p8> <App.dmg|App.pkg>\n  \
             notarize status --issuer-id <UUID> --key-id <KID> --key-p8 <AuthKey.p8> <submission-id>\n  \
             notarize log --issuer-id <UUID> --key-id <KID> --key-p8 <AuthKey.p8> <submission-id>\n  \
             notarize ticket [-o <out.ticket>] [--staple] <App.app|App.dmg|App.pkg>"
        );
        return Ok(());
    }
    let sub = args[0].as_str();
    let mut issuer = None;
    let mut key_id = None;
    let mut key_p8 = None;
    let mut wait = false;
    let mut auto_staple = false;
    let mut out_ticket: Option<PathBuf> = None;
    let mut pos_arg = None;
    let mut i = 1usize;
    while i < args.len() {
        match args[i].as_str() {
            "--issuer-id" if i + 1 < args.len() => {
                issuer = Some(args[i + 1].clone());
                i += 2;
            }
            "--key-id" if i + 1 < args.len() => {
                key_id = Some(args[i + 1].clone());
                i += 2;
            }
            "--key-p8" if i + 1 < args.len() => {
                key_p8 = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--wait" => {
                wait = true;
                i += 1;
            }
            "--staple" => {
                auto_staple = true;
                i += 1;
            }
            "-o" | "--out" if i + 1 < args.len() => {
                out_ticket = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            other if !other.starts_with('-') => {
                pos_arg = Some(other.to_string());
                i += 1;
            }
            other => return Err(format!("unknown notarize flag: {other}")),
        }
    }
    let target = pos_arg.ok_or("notarize requires target artifact or submission ID")?;
    if sub == "ticket" {
        let p = Path::new(&target);
        let der = notary::fetch_cloudkit_ticket(p)?;
        if let Some(ref out) = out_ticket {
            fs::write(out, &der).map_err(|e| format!("failed to write {}: {e}", out.display()))?;
            println!("Fetched CloudKit ticket ({} bytes) -> {}", der.len(), out.display());
        } else {
            println!("Fetched CloudKit ticket ({} bytes) for {}", der.len(), p.display());
        }
        if auto_staple {
            let rep = notary::staple_ticket(p, &der)?;
            println!("Stapled ticket -> {} [{}]", rep.target.display(), rep.format);
        }
        return Ok(());
    }
    let creds = NotaryCredentials {
        issuer_id: issuer.ok_or("notarize requires --issuer-id <UUID>")?,
        key_id: key_id.ok_or("notarize requires --key-id <KID>")?,
        key_p8_path: key_p8.ok_or("notarize requires --key-p8 <AuthKey.p8>")?,
    };
    let resp = match sub {
        "submit" => notary::submit_and_notarize(Path::new(&target), &creds, wait, auto_staple)?,
        "status" => notary::check_notary_status(&target, &creds)?,
        "log" | "logs" => notary::fetch_notary_log(&target, &creds)?,
        other => return Err(format!("unknown notarize subcommand: {other}")),
    };
    println!("{resp}");
    Ok(())
}

/// Run `staple` subcommand (embed Apple notarization ticket onto `.app`, `.dmg`, or `.pkg`).
pub fn cli_staple(args: &[String]) -> Result<(), String> {
    if args.is_empty() || matches!(args[0].as_str(), "-h" | "--help" | "help") {
        eprintln!("Usage:\n  staple --ticket <ticket.der> <App.app | App.dmg | App.pkg>");
        return Ok(());
    }
    let mut ticket_path: Option<PathBuf> = None;
    let mut target: Option<PathBuf> = None;
    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--ticket" | "-t" if i + 1 < args.len() => {
                ticket_path = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            other if !other.starts_with('-') => {
                target = Some(PathBuf::from(other));
                i += 1;
            }
            other => return Err(format!("unknown staple flag: {other}")),
        }
    }
    let tp = ticket_path.ok_or("staple requires --ticket <ticket.der>")?;
    let tgt = target.ok_or("staple requires <App.app|App.dmg|App.pkg>")?;
    let ticket_bytes =
        fs::read(&tp).map_err(|e| format!("failed to read ticket {}: {e}", tp.display()))?;
    let rep = notary::staple_ticket(&tgt, &ticket_bytes)?;
    println!(
        "Stapled ticket ({} bytes, sha256={}) -> {} [{}]",
        rep.ticket_bytes,
        rep.ticket_sha256,
        rep.target.display(),
        rep.format
    );
    Ok(())
}

fn read_plist_string(plist_xml: &str, key: &str) -> Option<String> {
    let needle = format!("<key>{key}</key>");
    let pos = plist_xml.find(&needle)?;
    let rest = plist_xml[pos + needle.len()..].trim_start();
    let after = rest.strip_prefix("<string>")?;
    let end = after.find("</string>")?;
    Some(after[..end].trim().to_string())
}

fn resolve_sign_target(path: &Path) -> Result<(PathBuf, Option<PathBuf>, Option<PathBuf>), String> {
    if path.is_dir() && path.extension().and_then(|e| e.to_str()) == Some("app") {
        let macos = path.join("Contents").join("MacOS");
        let plist = path.join("Contents").join("Info.plist");
        if plist.is_file() {
            if let Ok(txt) = fs::read_to_string(&plist) {
                if let Some(exe_name) = read_plist_string(&txt, "CFBundleExecutable") {
                    let cand = macos.join(&exe_name);
                    if cand.is_file() {
                        return Ok((cand, Some(plist), Some(path.to_path_buf())));
                    }
                }
            }
        }
        let entries = fs::read_dir(&macos)
            .map_err(|e| format!("failed to inspect {}: {e}", macos.display()))?;
        for entry in entries.flatten() {
            if entry.path().is_file() {
                return Ok((
                    entry.path(),
                    plist.is_file().then_some(plist),
                    Some(path.to_path_buf()),
                ));
            }
        }
        return Err(format!("no executable found under {}", macos.display()));
    }
    Ok((path.to_path_buf(), None, None))
}

/// Run `build` subcommand (optimized Apple-free C/C++/ObjC/ObjC++/Rust/Swift cross-build).
pub fn cli_build(args: &[String]) -> Result<(), String> {
    if args.is_empty() || matches!(args[0].as_str(), "-h" | "--help" | "help") {
        eprintln!(
            "Usage:\n  \
             build --name <AppName> --sdk <ObuntuMacOSX.sdk> --out <dir> [options] <sources...>\n\n\
             Options:\n  \
               --bundle-id <id>         CFBundleIdentifier (default: org.obuntu.<name>)\n  \
               --version <ver>          CFBundleVersion (default: 1)\n  \
               --short-version <ver>    CFBundleShortVersionString (default: 1.0.0)\n  \
               --category <uti>         LSApplicationCategoryType (default: public.app-category.utilities)\n  \
               --copyright <text>       NSHumanReadableCopyright\n  \
               --arch <arm64|x86_64|universal>  Target architecture(s) (default: universal)\n  \
               --debug | --release | --release-small  Optimization profile (default: --release)\n  \
               --opt-level <0|1|2|3|s|z> Override optimization level\n  \
               --lto <none|thin|full>   Override LTO mode (default: thin in release)\n  \
               --dead-strip | --no-dead-strip\n  \
               --strip                  Strip local/debug symbols\n  \
               --dsym                   Emit separate <AppName>.app.dSYM debug bundle\n  \
               --app-store              Enable Mac App Store metadata, Sandbox XML+DER, Hardened Runtime\n  \
               --hardened-runtime       Enable CS_RUNTIME flag (default: on)\n  \
               --sandbox                Embed Mac App Store App Sandbox entitlements\n  \
               --entitlements <plist>   Custom entitlements plist (embedded as XML + DER)\n  \
               --sign-cert <pem|p12>    Apple Distribution / Developer ID certificate\n  \
               --sign-key <key.pem>     Matching private key PEM\n  \
               --p12-pass <pass>        PKCS#12 password\n  \
               --sign-chain <wwdr.pem>  Apple WWDR intermediate cert chain\n  \
               --team-id <TEAMID>       10-char Apple Team ID\n  \
               --timestamp-url <url>    RFC 3161 timestamp authority URL\n  \
               --dmg                    Also emit compressed Apple UDIF <AppName>.dmg\n  \
               --pkg                    Also emit Mac App Store flat Product Archive <AppName>.pkg\n  \
               --cargo <Cargo.toml>     Cross-build a multi-file Rust/Cargo crate\n  \
               --bin <name>             Cargo binary target name (with --cargo)\n  \
               --cache-dir <dir>        SHA-256 content-addressed incremental build cache\n  \
               --dylib                  Build a Universal/thin Mach-O .dylib shared library\n  \
               --install-name <name>    Custom LC_ID_DYLIB install name (with --dylib)\n  \
               --embed <lib.dylib>      Link & embed signed .dylib into Contents/Frameworks/ (repeatable)\n  \
               --timings                Print detailed wall-clock build stage breakdown\n  \
               --arm64-cpu <cpu>        ARM64 CPU target (default: apple-m1)\n  \
               --x86-64-cpu <cpu>       x86_64 CPU target (default: haswell)\n  \
               --min-macos <ver>        Minimum macOS version (default: 14.0)\n  \
               --arc                    Enable Objective-C ARC (-fobjc-arc)\n  \
               --no-bundle              Emit raw Mach-O binary instead of .app bundle\n  \
               --no-sign                Skip embedded LC_CODE_SIGNATURE\n  \
               --framework <Name>       Link Apple framework (repeatable)\n  \
               -l <lib> | --lib <lib>   Link dylib (repeatable)\n  \
               -I <dir>                 Add include search path (repeatable)\n  \
               -D <macro>               Define preprocessor macro (repeatable)\n  \
               --resource <path>        Bundle file/dir into Contents/Resources/ (repeatable)\n  \
               --icon <path.icns>       Custom app icon\n  \
               --cflag <flag>           Extra compiler flag (repeatable)\n  \
               --ldflag <flag>          Extra linker flag (repeatable)\n  \
               --verbose                Print full compiler & linker invocations"
        );
        return Ok(());
    }

    let mut name: Option<String> = None;
    let mut sdk_dir: Option<PathBuf> = None;
    let mut out_dir: Option<PathBuf> = None;
    let mut bundle_id: Option<String> = None;
    let mut version: Option<String> = None;
    let mut short_version: Option<String> = None;
    let mut category: Option<String> = None;
    let mut copyright: Option<String> = None;
    let mut arch = ArchTarget::Universal;
    let mut profile = BuildProfile::Release;
    let mut opt_level: Option<String> = None;
    let mut lto: Option<LtoMode> = None;
    let mut dead_strip: Option<bool> = None;
    let mut strip_symbols = false;
    let mut emit_dsym = false;
    let mut app_store_mode = false;
    let mut hardened_runtime = true;
    let mut sandbox = false;
    let mut entitlements_path: Option<PathBuf> = None;
    let mut sign_cert: Option<PathBuf> = None;
    let mut sign_key: Option<PathBuf> = None;
    let mut sign_chain: Option<PathBuf> = None;
    let mut p12_pass: Option<String> = None;
    let mut team_id: Option<String> = None;
    let mut timestamp_url: Option<String> = None;
    let mut inst_cert: Option<PathBuf> = None;
    let mut inst_key: Option<PathBuf> = None;
    let mut inst_chain: Option<PathBuf> = None;
    let mut inst_p12_pass: Option<String> = None;
    let mut emit_dmg = false;
    let mut emit_pkg = false;
    let mut cargo_manifest: Option<PathBuf> = None;
    let mut cargo_bin: Option<String> = None;
    let mut cache_dir: Option<PathBuf> = None;
    let mut build_dylib = false;
    let mut install_name: Option<String> = None;
    let mut embedded_dylibs: Vec<PathBuf> = Vec::new();
    let mut print_timings = false;
    let mut arm64_cpu: Option<String> = None;
    let mut x86_64_cpu: Option<String> = None;
    let mut min_macos: Option<String> = None;
    let mut enable_arc = false;
    let mut make_bundle = true;
    let mut adhoc_sign = true;
    let mut frameworks = Vec::new();
    let mut libraries = Vec::new();
    let mut include_dirs = Vec::new();
    let mut defines = Vec::new();
    let mut resources = Vec::new();
    let mut icon_path = None;
    let mut extra_cflags = Vec::new();
    let mut extra_ldflags = Vec::new();
    let mut verbose = false;
    let mut sources = Vec::new();

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--name" | "-n" if i + 1 < args.len() => {
                name = Some(args[i + 1].clone());
                i += 2;
            }
            "--sdk" if i + 1 < args.len() => {
                sdk_dir = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--out" | "-o" if i + 1 < args.len() => {
                out_dir = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--bundle-id" if i + 1 < args.len() => {
                bundle_id = Some(args[i + 1].clone());
                i += 2;
            }
            "--version" if i + 1 < args.len() => {
                version = Some(args[i + 1].clone());
                i += 2;
            }
            "--short-version" if i + 1 < args.len() => {
                short_version = Some(args[i + 1].clone());
                i += 2;
            }
            "--category" if i + 1 < args.len() => {
                category = Some(args[i + 1].clone());
                i += 2;
            }
            "--copyright" if i + 1 < args.len() => {
                copyright = Some(args[i + 1].clone());
                i += 2;
            }
            "--arch" if i + 1 < args.len() => {
                arch = ArchTarget::parse(&args[i + 1])?;
                i += 2;
            }
            "--debug" => {
                profile = BuildProfile::Debug;
                i += 1;
            }
            "--release" => {
                profile = BuildProfile::Release;
                i += 1;
            }
            "--release-small" => {
                profile = BuildProfile::ReleaseSmall;
                i += 1;
            }
            "--opt-level" if i + 1 < args.len() => {
                opt_level = Some(args[i + 1].clone());
                i += 2;
            }
            "--lto" if i + 1 < args.len() => {
                lto = Some(LtoMode::parse(&args[i + 1])?);
                i += 2;
            }
            "--dead-strip" => {
                dead_strip = Some(true);
                i += 1;
            }
            "--no-dead-strip" => {
                dead_strip = Some(false);
                i += 1;
            }
            "--strip" => {
                strip_symbols = true;
                i += 1;
            }
            "--dsym" => {
                emit_dsym = true;
                i += 1;
            }
            "--app-store" | "--store" => {
                app_store_mode = true;
                hardened_runtime = true;
                sandbox = true;
                i += 1;
            }
            "--hardened-runtime" => {
                hardened_runtime = true;
                i += 1;
            }
            "--no-hardened-runtime" => {
                hardened_runtime = false;
                i += 1;
            }
            "--sandbox" => {
                sandbox = true;
                i += 1;
            }
            "--entitlements" if i + 1 < args.len() => {
                entitlements_path = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--sign-cert" | "--p12" if i + 1 < args.len() => {
                sign_cert = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--sign-key" if i + 1 < args.len() => {
                sign_key = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--sign-chain" if i + 1 < args.len() => {
                sign_chain = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--p12-pass" if i + 1 < args.len() => {
                p12_pass = Some(args[i + 1].clone());
                i += 2;
            }
            "--team-id" if i + 1 < args.len() => {
                team_id = Some(args[i + 1].clone());
                i += 2;
            }
            "--timestamp-url" if i + 1 < args.len() => {
                timestamp_url = Some(args[i + 1].clone());
                i += 2;
            }
            "--installer-cert" | "--installer-p12" if i + 1 < args.len() => {
                inst_cert = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--installer-key" if i + 1 < args.len() => {
                inst_key = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--installer-chain" if i + 1 < args.len() => {
                inst_chain = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--installer-p12-pass" if i + 1 < args.len() => {
                inst_p12_pass = Some(args[i + 1].clone());
                i += 2;
            }
            "--dmg" => {
                emit_dmg = true;
                i += 1;
            }
            "--pkg" => {
                emit_pkg = true;
                i += 1;
            }
            "--cargo" if i + 1 < args.len() => {
                cargo_manifest = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--bin" if i + 1 < args.len() => {
                cargo_bin = Some(args[i + 1].clone());
                i += 2;
            }
            "--cache-dir" if i + 1 < args.len() => {
                cache_dir = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--dylib" => {
                build_dylib = true;
                make_bundle = false;
                i += 1;
            }
            "--install-name" if i + 1 < args.len() => {
                install_name = Some(args[i + 1].clone());
                i += 2;
            }
            "--embed" if i + 1 < args.len() => {
                embedded_dylibs.push(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--timings" => {
                print_timings = true;
                i += 1;
            }
            "--arm64-cpu" if i + 1 < args.len() => {
                arm64_cpu = Some(args[i + 1].clone());
                i += 2;
            }
            "--x86-64-cpu" if i + 1 < args.len() => {
                x86_64_cpu = Some(args[i + 1].clone());
                i += 2;
            }
            "--min-macos" if i + 1 < args.len() => {
                min_macos = Some(args[i + 1].clone());
                i += 2;
            }
            "--arc" => {
                enable_arc = true;
                i += 1;
            }
            "--no-arc" => {
                enable_arc = false;
                i += 1;
            }
            "--no-bundle" => {
                make_bundle = false;
                i += 1;
            }
            "--no-sign" => {
                adhoc_sign = false;
                i += 1;
            }
            "--framework" | "-framework" if i + 1 < args.len() => {
                frameworks.push(args[i + 1].clone());
                i += 2;
            }
            "-l" | "--lib" if i + 1 < args.len() => {
                libraries.push(args[i + 1].clone());
                i += 2;
            }
            "-I" if i + 1 < args.len() => {
                include_dirs.push(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "-D" if i + 1 < args.len() => {
                defines.push(args[i + 1].clone());
                i += 2;
            }
            "--resource" if i + 1 < args.len() => {
                resources.push(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--icon" if i + 1 < args.len() => {
                icon_path = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--cflag" if i + 1 < args.len() => {
                extra_cflags.push(args[i + 1].clone());
                i += 2;
            }
            "--ldflag" if i + 1 < args.len() => {
                extra_ldflags.push(args[i + 1].clone());
                i += 2;
            }
            "--verbose" | "-v" => {
                verbose = true;
                i += 1;
            }
            other if other.starts_with("-I") => {
                include_dirs.push(PathBuf::from(&other[2..]));
                i += 1;
            }
            other if other.starts_with("-D") => {
                defines.push(other[2..].to_string());
                i += 1;
            }
            other if other.starts_with("-l") => {
                libraries.push(other[2..].to_string());
                i += 1;
            }
            other if !other.starts_with('-') => {
                sources.push(PathBuf::from(other));
                i += 1;
            }
            other => return Err(format!("unknown build flag: {other}")),
        }
    }

    let app_name = name.ok_or("build requires --name <AppName>")?;
    let sdk = sdk_dir.ok_or("build requires --sdk <ObuntuMacOSX.sdk>")?;
    let out = out_dir.unwrap_or_else(|| PathBuf::from("."));

    let mut req = BuildRequest::new(app_name, sdk, out);
    if let Some(id) = bundle_id {
        req.bundle_id = id;
    }
    if let Some(v) = version {
        req.version = v;
    }
    if let Some(sv) = short_version {
        req.short_version = sv;
    }
    if let Some(cat) = category {
        req.category = cat;
    }
    req.copyright = copyright;
    req.arch = arch;
    req.profile = profile;
    req.opt_level = opt_level;
    req.lto = lto;
    req.dead_strip = dead_strip;
    req.strip_symbols = strip_symbols;
    req.emit_dsym = emit_dsym;
    req.app_store_mode = app_store_mode;
    req.hardened_runtime = hardened_runtime;
    req.sandbox = sandbox;
    req.entitlements_path = entitlements_path;
    req.cms_identity = sign_cert.map(|cert_pem| CmsSigningIdentity {
        key_pem: sign_key.unwrap_or_else(|| cert_pem.clone()),
        cert_pem,
        chain_pem: sign_chain,
        p12_password: p12_pass,
        team_id,
        timestamp_url,
    });
    req.installer_identity = inst_cert.map(|cert_pem| CmsSigningIdentity {
        key_pem: inst_key.unwrap_or_else(|| cert_pem.clone()),
        cert_pem,
        chain_pem: inst_chain,
        p12_password: inst_p12_pass,
        team_id: None,
        timestamp_url: None,
    });
    req.emit_dmg = emit_dmg;
    req.emit_pkg = emit_pkg;
    req.cargo_manifest = cargo_manifest;
    req.cargo_bin = cargo_bin;
    req.cache_dir = cache_dir;
    req.build_dylib = build_dylib;
    req.install_name = install_name;
    req.embedded_dylibs = embedded_dylibs;
    req.print_timings = print_timings;
    if let Some(c) = arm64_cpu {
        req.arm64_cpu = c;
    }
    if let Some(c) = x86_64_cpu {
        req.x86_64_cpu = c;
    }
    if let Some(m) = min_macos {
        req.min_macos = m;
    }
    req.enable_arc = enable_arc;
    req.make_bundle = make_bundle;
    req.adhoc_sign = adhoc_sign;
    req.frameworks = frameworks;
    req.libraries = libraries;
    req.include_dirs = include_dirs;
    req.defines = defines;
    req.resources = resources;
    req.icon_path = icon_path;
    req.extra_cflags = extra_cflags;
    req.extra_ldflags = extra_ldflags;
    req.verbose = verbose;
    req.sources = sources;

    let report = driver::build_app(&req)?;
    println!("Built {}", report.output_path.display());
    println!("  executable: {}", report.executable_path.display());
    for (arch_name, sz) in &report.slices {
        println!("  slice[{arch_name}]: {sz} bytes");
    }
    for sig in &report.signatures {
        println!(
            "  codesign[{}]: SHA-256 valid (id={} cdhash={} pages={} ver={:#x} flags={:#x} cms={} sandbox={})",
            sig.arch,
            sig.identifier,
            sig.cdhash_hex,
            sig.code_slots,
            sig.version,
            sig.flags,
            sig.has_cms_signature,
            sig.has_entitlements_xml && sig.has_entitlements_der
        );
    }
    if let Some(dsym) = &report.dsym_dir {
        println!("  dSYM: {}", dsym.display());
    }
    if let Some(dmg) = &report.dmg_path {
        println!("  dmg:  {}", dmg.display());
    }
    if let Some(pkg) = &report.pkg_path {
        println!("  pkg:  {}", pkg.display());
    }
    if req.print_timings || req.verbose {
        let t = &report.timings;
        println!(
            "  timings: total={}ms (compile+link={}ms lipo={}ms bundle+sign={}ms dmg={}ms pkg={}ms | cache hits={} misses={})",
            t.total_ms, t.compile_link_ms, t.lipo_ms, t.bundle_sign_ms, t.dmg_ms, t.pkg_ms, t.cache_hits, t.cache_misses
        );
    }
    Ok(())
}
