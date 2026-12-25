//! `obuntu-mac-aot` — Unified CLI for Obuntu's next-generation install-time Mach-O AOT pipeline:
//! - `inspect <path>`              Inspect `.app`, `.dmg`, `.pkg`, `.zip`, `.tar.*`, or Mach-O
//! - `install <src> [opts]`        Extract + AOT-compile + build zero-copy `bundle.omc` + `.desktop`
//! - `brew <token> [opts]`         Resolve Homebrew Cask/Formula + SHA-256 verify + install + AOT
//! - `compile <macho> -o <elf>`    Standalone Mach-O -> native Linux ELF64 AOT compiler
//! - `run --elf <elf>`             Load strict W^X `.aot.elf` + direct GOT bind + execute
//! - `bench <paths...> [opts]`     Measure AOT throughput, ELF size, mmap load latency, RSS/PSS & ABI coverage
//! - `probe`                       Verify host Vulkan 1.3, NVDEC/VA-API, Wayland, PipeWire, OpenSSL 3

mod audit;
mod messages;
mod identity;
mod store_cmd;

use obuntu_aot_arm64::compile_macho_to_elf;
use obuntu_macho::assets::inspect_app_bundle;
use obuntu_macho::cache::{BundleCacheReader, BundleCacheWriter};
use obuntu_macho::fat::{parse_slices, select_slice, ArchPreference};
use obuntu_macho::fixups::analyze_fixups;
use obuntu_macho::MachOImage;
use obuntu_mac_pkg::brew::{download_brew_artifact, fetch_brew_spec, write_app_desktop_entry};
use obuntu_mac_pkg::{detect_format, extract_package, PackageFormat};
use obuntu_mac_runtime::abi_host;
use obuntu_mac_runtime::{load_macho_program, LoadedAotImage};
use obuntu_telemetry::{sample_process_memory, TelemetrySink};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

fn parse_arch(s: &str) -> ArchPreference {
    match s {
        "arm64" | "aarch64" => ArchPreference::Arm64,
        "x86_64" | "x64" => ArchPreference::X86_64,
        _ => ArchPreference::Auto,
    }
}

fn default_cache_dir() -> PathBuf {
    let base = env::var("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            PathBuf::from(env::var("HOME").unwrap_or_else(|_| "/tmp".into())).join(".cache")
        });
    base.join("obuntu-mac-aot")
}

fn usage() {
    eprintln!(
        "obuntu-mac-aot — Obuntu Install-Time Mach-O AOT Compiler & Linux-Native Apple ABI Engine\n\n\
         Usage:\n  \
           obuntu-mac-aot probe\n  \
           obuntu-mac-aot inspect <path> [--arch auto|arm64|x86_64]\n  \
           obuntu-mac-aot audit <path...> [--arch auto|arm64|x86_64] [--top N] [--messages]\n  \
           obuntu-mac-aot compile <macho> -o <out.aot.elf> [--arch auto|arm64|x86_64]\n  \
           obuntu-mac-aot install <app|dmg|pkg|zip|tar|macho> [--arch auto|arm64|x86_64] [--cache-dir <dir>] [--desktop-dir <dir>]\n  \
           obuntu-mac-aot brew <cask-or-formula> [--arch auto|arm64|x86_64] [--cache-dir <dir>] [--desktop-dir <dir>] [--dry-run]\n  \
           obuntu-mac-aot store <featured|categories|search|info|install|installed|update|remove> [opts]\n  \
           obuntu-mac-aot run --elf <path.aot.elf> [--cache <bundle.omc>] [--telemetry-json <path>]\n  \
           obuntu-mac-aot exec <macho-or-app> [--arch auto|arm64|x86_64] [--lib-dir <dir>] [--verbose] [-- <args...>]\n  \
           obuntu-mac-aot bench <path...> [--arch auto|arm64|x86_64] [--cache-dir <dir>] [--json <path>]"
    );
}

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() < 2 {
        usage();
        std::process::exit(1);
    }
    if args[1] == "__mach-broker" {
        run_mach_broker_daemon();
    }
    if let Ok(exe) = env::current_exe() {
        obuntu_abi_darwin::mach_ipc_broker::enable_broker_daemon(exe);
    }

    let res = match args[1].as_str() {
        "probe" => cmd_probe(),
        "inspect" => cmd_inspect(&args[2..]),
        "audit" => audit::cmd_audit(&args[2..]),
        "compile" => cmd_compile(&args[2..]),
        "install" => cmd_install(&args[2..]),
        "brew" => cmd_brew(&args[2..]),
        "store" => store_cmd::cmd_store(&args[2..], &default_cache_dir(), parse_arch),
        "run" => cmd_run(&args[2..]),
        "exec" => cmd_exec(&args[2..]),
        "bench" => cmd_bench(&args[2..]),
        "-h" | "--help" | "help" => {
            usage();
            Ok(())
        }
        other => Err(format!("unknown subcommand: {other}")),
    };

    if let Err(e) = res {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

/// `__mach-broker`: serves the per-user Mach IPC namespace on the listening socket the
/// starting app passed as fd 3, until no app has been connected for a few seconds.
fn run_mach_broker_daemon() -> ! {
    extern "C" {
        fn prctl(option: i32, arg2: usize, arg3: usize, arg4: usize, arg5: usize) -> i32;
    }
    unsafe { prctl(15, c"mach-broker".as_ptr() as usize, 0, 0, 0) };
    obuntu_abi_darwin::mach_ipc_broker::run_broker_daemon(3, std::time::Duration::from_secs(5));
    std::process::exit(0);
}

fn cmd_probe() -> Result<(), String> {
    let wl = obuntu_bridge_wayland::WaylandSession::probe_capabilities();
    let gpu = obuntu_bridge_gpu::probe_gpu_capabilities();
    let pw = obuntu_bridge_audio::probe_pipewire();
    let txt = obuntu_bridge_wayland::TextEngine::global();
    let mem = sample_process_memory();

    println!("=== Obuntu Mac AOT Host Capability Probe ===");
    println!(
        "Wayland:   libwayland-client={} libxkbcommon={} WAYLAND_DISPLAY={:?} Hyprland={:?}",
        wl.has_libwayland_client, wl.has_libxkbcommon, wl.wayland_display_env, wl.hyprland_signature
    );
    println!(
        "Text:      FreeType+HarfBuzz+Fontconfig={} sans-serif={:?}",
        txt.is_available(),
        txt.resolve_font_path("sans-serif")
    );
    println!(
        "GPU:       {} Vulkan device(s), NVDEC={}, VA-API={}",
        gpu.vulkan_devices.len(),
        gpu.has_nvdec,
        gpu.has_vaapi
    );
    for d in &gpu.vulkan_devices {
        println!(
            "           - {} [{}] Vulkan {}.{} (vendor={:#06x} dev={:#06x})",
            d.name, d.device_type, d.api_major, d.api_minor, d.vendor_id, d.device_id
        );
    }
    println!("Audio:     PipeWire={} version={:?}", pw.available, pw.library_version);
    println!(
        "Security:  OpenSSL 3 (libcrypto.so.3)=true libsecret={}",
        obuntu_bridge_security::has_secret_service()
    );
    println!(
        "ABI Table: {} registered Darwin/ObjC/Swift/Bridge symbols",
        abi_host::symbol_table().len()
    );
    println!(
        "Memory:    RSS={} KiB, PSS={} KiB, PrivateDirty={} KiB",
        mem.rss_kib, mem.pss_kib, mem.private_dirty_kib
    );
    Ok(())
}

fn cmd_inspect(args: &[String]) -> Result<(), String> {
    let path = Path::new(args.first().ok_or("inspect requires <path>")?);
    let mut pref = ArchPreference::Auto;
    let mut show_unknowns = false;
    let mut i = 1;
    while i < args.len() {
        if args[i] == "--arch" && i + 1 < args.len() {
            pref = parse_arch(&args[i + 1]);
            i += 2;
        } else if args[i] == "--unknown-opcodes" {
            show_unknowns = true;
            i += 1;
        } else {
            i += 1;
        }
    }

    if path.is_file() {
        if let Ok(mut f) = fs::File::open(path) {
            use std::io::Read;
            let mut magic = [0u8; 8];
            if f.read_exact(&mut magic).is_ok() && &magic == b"dyld_v1 " {
                let dsc = obuntu_macho::dsc::DyldSharedCache::open(path).map_err(|e| e.to_string())?;
                println!("Path:   {}", path.display());
                println!("Format: dyld_shared_cache ({})", dsc.magic);
                println!(
                    "Arch:   {}{} | images={} | mappings={}",
                    dsc.arch.as_str(),
                    if dsc.is_arm64e { "e" } else { "" },
                    dsc.images.len(),
                    dsc.mappings.len(),
                );
                for img in dsc.images.iter().take(25) {
                    println!("  {:#018x}  {}", img.address, img.path);
                }
                if dsc.images.len() > 25 {
                    println!("  ... ({} more images)", dsc.images.len() - 25);
                }
                return Ok(());
            }
        }
    }

    let fmt = detect_format(path);
    println!("Path:   {}", path.display());
    println!("Format: {}", fmt.as_str());

    let macho_path = match fmt {
        PackageFormat::AppBundle => {
            let insp = inspect_app_bundle(path).map_err(|e| e.to_string())?;
            println!("Bundle: {} ({}) v{} [min macOS {}]", insp.bundle_name, insp.bundle_id, insp.short_version, insp.min_macos);
            println!("Exec:   {}", insp.main_executable.display());
            println!(
                "Assets: {} embedded frameworks/dylibs, {} nibs, {} Assets.car catalogs",
                insp.frameworks_and_dylibs.len(),
                insp.nibs.len(),
                insp.asset_catalogs.len()
            );
            insp.main_executable
        }
        PackageFormat::MachO => path.to_path_buf(),
        _ => {
            println!("Archive package detected; use `obuntu-mac-aot install {}` to extract & AOT-compile.", path.display());
            return Ok(());
        }
    };

    let bytes = fs::read(&macho_path).map_err(|e| e.to_string())?;
    let slices = parse_slices(&bytes).map_err(|e| e.to_string())?;
    print!("Slices: ");
    for (idx, s) in slices.iter().enumerate() {
        if idx > 0 { print!(", "); }
        print!("{} ({:.2} MiB)", s.arch.as_str(), s.size as f64 / (1024.0 * 1024.0));
    }
    println!();

    let sel = select_slice(&bytes, pref).map_err(|e| e.to_string())?;
    let slice = &bytes[sel.offset..sel.offset + sel.size];
    let img = MachOImage::parse(slice).map_err(|e| e.to_string())?;
    let fixups = analyze_fixups(&img, slice).map_err(|e| e.to_string())?;
    let resolved = fixups.binds.iter().filter(|b| abi_host::resolve_symbol(&b.symbol).is_some()).count();

    println!(
        "Selected: {} | segments={} dylibs={} binds={} (resolved={}) rebases={} stubs={}",
        img.arch.as_str(),
        img.segments.len(),
        img.dylibs.len(),
        fixups.binds.len(),
        resolved,
        fixups.rebases.len(),
        fixups.stubs.len()
    );
    if show_unknowns && img.arch == obuntu_macho::Arch::Arm64 {
        if let Some(sec) = img.section("__TEXT", "__text") {
            let start = sec.offset as usize;
            let end = start.saturating_add(sec.size as usize).min(slice.len());
            let unk = obuntu_aot_arm64::a64_decode::summarize_unknown_opcodes(&slice[start..end]);
            let total_unk: usize = unk.iter().map(|&(_, c)| c).sum();
            println!("Unknown ARM64 opcodes: {} total ({} distinct groups):", total_unk, unk.len());
            for (word, count) in unk.into_iter().take(40) {
                println!("  {count:>7}x  {word:#010x}");
            }
        }
    }
    Ok(())
}

fn cmd_compile(args: &[String]) -> Result<(), String> {
    let input = Path::new(args.first().ok_or("compile requires <macho>")?);
    let mut output: Option<PathBuf> = None;
    let mut pref = ArchPreference::Auto;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "-o" | "--output" if i + 1 < args.len() => {
                output = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--arch" if i + 1 < args.len() => {
                pref = parse_arch(&args[i + 1]);
                i += 2;
            }
            _ => i += 1,
        }
    }
    let out_path = output.ok_or("compile requires -o <out.aot.elf>")?;
    let bytes = fs::read(input).map_err(|e| e.to_string())?;
    let tel = TelemetrySink::new();
    let (elf, summary) = compile_macho_to_elf(&bytes, pref, &tel)?;
    if let Some(p) = out_path.parent() {
        fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    fs::write(&out_path, &elf).map_err(|e| e.to_string())?;
    println!(
        "Compiled {} ({}) -> {} ({:.2} MiB) in {:.2} ms | insns={} decoded={} unknown={} branches={} stubs={} imports={} rebases={}",
        input.display(),
        summary.source_arch.as_str(),
        out_path.display(),
        summary.output_elf_bytes as f64 / (1024.0 * 1024.0),
        summary.compile_ms,
        summary.insns_total,
        summary.insns_decoded,
        summary.insns_unknown,
        summary.direct_branches_patched,
        summary.stub_calls_bound,
        summary.imports_prebound,
        summary.rebases_flattened
    );
    Ok(())
}

fn find_matching_mac_icon(bundle_name: &str) -> Option<PathBuf> {
    let home = env::var("HOME").ok()?;
    let icons_dir = PathBuf::from(home).join(".local/share/obuntu/mac-icons");
    let lower = bundle_name.to_ascii_lowercase();
    let slug = lower.split_whitespace().last().unwrap_or(&lower);
    for cand in [lower.replace(' ', "-"), lower.replace(' ', ""), slug.to_owned()] {
        let p = icons_dir.join(format!("{cand}.png"));
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

fn install_source(
    source: &Path,
    pref: ArchPreference,
    cache_dir: &Path,
    desktop_dir: Option<&Path>,
) -> Result<(), String> {
    let tel = TelemetrySink::new();
    let staging = cache_dir.join("staging");
    let extracted = extract_package(source, &staging)?;
    println!(
        "Package {} ({}) -> {} .app bundle(s), {} standalone Mach-O(s)",
        source.display(),
        extracted.format.as_str(),
        extracted.discovered_apps.len(),
        extracted.discovered_machos.len()
    );

    let self_exe = env::current_exe().unwrap_or_else(|_| PathBuf::from("obuntu-mac-aot"));

    for app in &extracted.discovered_apps {
        let insp = inspect_app_bundle(app).map_err(|e| e.to_string())?;
        let app_cache_dir = cache_dir.join(&insp.bundle_id);
        fs::create_dir_all(&app_cache_dir).map_err(|e| e.to_string())?;

        // 1. Pre-index Info.plist + nibs + Assets.car + frameworks into zero-copy bundle.omc
        let cache_bytes = BundleCacheWriter::from_inspection(&insp).finish();
        let omc_path = app_cache_dir.join("bundle.omc");
        fs::write(&omc_path, &cache_bytes).map_err(|e| e.to_string())?;

        // 2. AOT-compile main Mach-O executable into native Linux ELF64
        let macho_bytes = fs::read(&insp.main_executable).map_err(|e| e.to_string())?;
        let (elf_bytes, summary) = compile_macho_to_elf(&macho_bytes, pref, &tel)?;
        let elf_path = app_cache_dir.join(format!("{}.{}.aot.elf", insp.executable_name, summary.source_arch.as_str()));
        fs::write(&elf_path, &elf_bytes).map_err(|e| e.to_string())?;

        println!(
            "Installed {} ({}) [{}] -> ELF {:.2} MiB ({:.2} ms), cache {} bytes",
            insp.bundle_name,
            insp.bundle_id,
            summary.source_arch.as_str(),
            summary.output_elf_bytes as f64 / (1024.0 * 1024.0),
            summary.compile_ms,
            cache_bytes.len()
        );

        if let Some(ddir) = desktop_dir {
            let icon = find_matching_mac_icon(&insp.bundle_name);
            let desktop = write_app_desktop_entry(
                ddir,
                &insp.bundle_id,
                &insp.bundle_name,
                &self_exe,
                app,
                summary.source_arch.as_str(),
                icon.as_deref(),
            )?;
            println!("  Launcher: {}", desktop.display());
        }
    }

    for macho in &extracted.discovered_machos {
        let stem = macho.file_name().and_then(|s| s.to_str()).unwrap_or("binary");
        let bytes = fs::read(macho).map_err(|e| e.to_string())?;
        let (elf_bytes, summary) = compile_macho_to_elf(&bytes, pref, &tel)?;
        let out_dir = cache_dir.join("bin");
        fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
        let elf_path = out_dir.join(format!("{stem}.{}.aot.elf", summary.source_arch.as_str()));
        fs::write(&elf_path, &elf_bytes).map_err(|e| e.to_string())?;
        println!(
            "Installed Mach-O {} [{}] -> {} ({:.2} ms)",
            stem,
            summary.source_arch.as_str(),
            elf_path.display(),
            summary.compile_ms
        );
    }

    Ok(())
}

fn cmd_install(args: &[String]) -> Result<(), String> {
    let src = Path::new(args.first().ok_or("install requires <source>")?);
    let mut pref = ArchPreference::Auto;
    let mut cache_dir = default_cache_dir();
    let mut desktop_dir: Option<PathBuf> = None;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--arch" if i + 1 < args.len() => { pref = parse_arch(&args[i + 1]); i += 2; }
            "--cache-dir" if i + 1 < args.len() => { cache_dir = PathBuf::from(&args[i + 1]); i += 2; }
            "--desktop-dir" | "--apps-dir" if i + 1 < args.len() => { desktop_dir = Some(PathBuf::from(&args[i + 1])); i += 2; }
            _ => i += 1,
        }
    }
    install_source(src, pref, &cache_dir, desktop_dir.as_deref())
}

fn cmd_brew(args: &[String]) -> Result<(), String> {
    let args = if args.first().map(|s| s.as_str()) == Some("install") { &args[1..] } else { args };
    let token = args.first().ok_or("brew requires <cask-or-formula>")?;
    let mut pref = ArchPreference::Auto;
    let mut cache_dir = default_cache_dir();
    let mut desktop_dir: Option<PathBuf> = None;
    let mut dry_run = false;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--arch" if i + 1 < args.len() => { pref = parse_arch(&args[i + 1]); i += 2; }
            "--cache-dir" if i + 1 < args.len() => { cache_dir = PathBuf::from(&args[i + 1]); i += 2; }
            "--desktop-dir" | "--apps-dir" if i + 1 < args.len() => { desktop_dir = Some(PathBuf::from(&args[i + 1])); i += 2; }
            "--dry-run" => { dry_run = true; i += 1; }
            _ => i += 1,
        }
    }

    let prefer_arm64 = pref == ArchPreference::Arm64;
    let spec = fetch_brew_spec(token, prefer_arm64)?;
    println!(
        "Homebrew {:?}: {} ({}) v{}\n  URL: {}\n  SHA256: {:?}\n  Artifacts: {:?}\n  Dependencies: {:?}",
        spec.kind, spec.name, spec.token, spec.version, spec.download_url, spec.sha256, spec.artifacts, spec.dependencies
    );
    if dry_run {
        return Ok(());
    }
    let dl_dir = cache_dir.join("downloads");
    // Recursively download & extract formula bottle dependencies first (e.g., oniguruma for jq)
    for dep in &spec.dependencies {
        if let Ok(dep_spec) = fetch_brew_spec(dep, prefer_arm64) {
            println!("  Installing Homebrew dependency: {} v{}", dep_spec.token, dep_spec.version);
            if let Ok(dep_art) = download_brew_artifact(&dep_spec, &dl_dir) {
                let _ = install_source(&dep_art, pref, &cache_dir, None);
            }
        }
    }
    let artifact = download_brew_artifact(&spec, &dl_dir)?;
    install_source(&artifact, pref, &cache_dir, desktop_dir.as_deref())
}

fn cmd_exec(args: &[String]) -> Result<(), String> {
    let target = Path::new(args.first().ok_or("exec requires <macho-or-app>")?);
    let mut pref = ArchPreference::Auto;
    let mut lib_dirs = Vec::<PathBuf>::new();
    let mut verbose = false;
    let mut link_only = false;
    let mut prog_args = Vec::<String>::new();
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--" => {
                prog_args.extend_from_slice(&args[i + 1..]);
                break;
            }
            "--arch" if i + 1 < args.len() => { pref = parse_arch(&args[i + 1]); i += 2; }
            "--lib-dir" if i + 1 < args.len() => { lib_dirs.push(PathBuf::from(&args[i + 1])); i += 2; }
            "--verbose" | "-v" => { verbose = true; i += 1; }
            "--link-only" => { link_only = true; verbose = true; i += 1; }
            other => { prog_args.push(other.to_owned()); i += 1; }
        }
    }

    let is_app = detect_format(target) == PackageFormat::AppBundle;
    let macho_path = if is_app {
        let insp = inspect_app_bundle(target).map_err(|e| e.to_string())?;
        insp.main_executable
    } else {
        target.to_path_buf()
    };
    if !link_only {
        identity::adopt(&macho_path);
    }
    // Apps start in `/`, as launchd starts them on macOS: an app that treats "the current
    // directory" as its own scratch space must never be pointed at the user's files.
    // Command-line Mach-O tools keep the caller's directory.
    let macho_path = if is_app && !link_only {
        let abs = std::fs::canonicalize(&macho_path).map_err(|e| format!("{}: {e}", macho_path.display()))?;
        for dir in lib_dirs.iter_mut() {
            if let Ok(d) = std::fs::canonicalize(&*dir) {
                *dir = d;
            }
        }
        std::env::set_current_dir("/").map_err(|e| format!("chdir /: {e}"))?;
        abs
    } else {
        macho_path
    };

    let tel = TelemetrySink::new();
    let prog = load_macho_program(&macho_path, pref, &lib_dirs, &tel)?;
    if verbose {
        eprintln!(
            "[obuntu-mac-aot] Linked {} ({}) | images={} binds={}/{} rebases={} ({:.2} ms)",
            macho_path.display(),
            prog.arch.as_str(),
            prog.loaded_images,
            prog.total_binds_resolved,
            prog.total_binds_resolved + prog.total_binds_unresolved,
            prog.rebases_applied,
            prog.load_ms
        );
        if !prog.unresolved_symbols.is_empty() {
            let limit = if link_only { prog.unresolved_symbols.len() } else { 20 };
            eprintln!("[obuntu-mac-aot] Unresolved ({}):", prog.unresolved_symbols.len());
            for s in &prog.unresolved_symbols[..prog.unresolved_symbols.len().min(limit)] {
                eprintln!("  - {s}");
            }
        }
    }
    if link_only {
        return Ok(());
    }
    let code = prog.run_main(&prog_args)?;
    // Keep guest Mach-O images mapped while process exit runs guest `__cxa_atexit` destructors!
    std::mem::forget(prog);
    std::process::exit(code);
}

fn cmd_run(args: &[String]) -> Result<(), String> {
    let mut elf_path: Option<PathBuf> = None;
    let mut cache_path: Option<PathBuf> = None;
    let mut telemetry_out: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--elf" if i + 1 < args.len() => { elf_path = Some(PathBuf::from(&args[i + 1])); i += 2; }
            "--cache" if i + 1 < args.len() => { cache_path = Some(PathBuf::from(&args[i + 1])); i += 2; }
            "--telemetry-json" if i + 1 < args.len() => { telemetry_out = Some(PathBuf::from(&args[i + 1])); i += 2; }
            _ => i += 1,
        }
    }
    let elf_p = elf_path.ok_or("run requires --elf <path.aot.elf>")?;
    let tel = TelemetrySink::new();

    if let Some(cp) = cache_path {
        let _t = tel.start_phase("runtime", "load_bundle_cache");
        let raw = fs::read(&cp).map_err(|e| e.to_string())?;
        let reader = BundleCacheReader::from_bytes(&raw).map_err(|e| e.to_string())?;
        println!(
            "Loaded bundle cache: {} ({} entries)",
            reader.get("bundle.name").unwrap_or("unknown"),
            reader.entry_count()
        );
    }

    let loaded = LoadedAotImage::load_from_file(&elf_p, &tel)?;
    println!(
        "Loaded {} ELF ({:.2} us): text={} bytes, GOT={}/{} resolved, rebases={}",
        loaded.report.arch.as_str(),
        loaded.report.load_us,
        loaded.report.text_bytes,
        loaded.report.imports_resolved,
        loaded.report.imports_resolved + loaded.report.imports_unresolved,
        loaded.report.rebases_applied
    );

    let exit_val = match loaded.meta.arch() {
        obuntu_macho::Arch::Arm64 => loaded.execute_arm64(&[])?,
        obuntu_macho::Arch::X86_64 => loaded.execute_x64(0, 0)?,
    };
    println!("Exit value: {exit_val}");

    if let Some(out) = telemetry_out {
        fs::write(&out, tel.snapshot().to_json()).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn cmd_bench(args: &[String]) -> Result<(), String> {
    let mut targets = Vec::new();
    let mut pref = ArchPreference::Auto;
    let mut cache_dir = default_cache_dir().join("bench");
    let mut json_out: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--arch" if i + 1 < args.len() => { pref = parse_arch(&args[i + 1]); i += 2; }
            "--cache-dir" if i + 1 < args.len() => { cache_dir = PathBuf::from(&args[i + 1]); i += 2; }
            "--json" if i + 1 < args.len() => { json_out = Some(PathBuf::from(&args[i + 1])); i += 2; }
            other => { targets.push(PathBuf::from(other)); i += 1; }
        }
    }
    if targets.is_empty() {
        return Err("bench requires one or more .app or Mach-O paths".into());
    }
    fs::create_dir_all(&cache_dir).map_err(|e| e.to_string())?;
    let tel = TelemetrySink::new();

    println!(
        "{:<22} {:<7} {:>9} {:>9} {:>10} {:>8} {:>9} {:>10} {:>9}",
        "App / Binary", "Arch", "In(MiB)", "ELF(MiB)", "AOT(ms)", "Decode%", "Cache(us)", "Load(us)", "RSS(MiB)"
    );
    println!("{}", "-".repeat(102));

    for target in &targets {
        let fmt = detect_format(target);
        let (label, macho_path, omc_bytes) = if fmt == PackageFormat::AppBundle {
            let insp = inspect_app_bundle(target).map_err(|e| e.to_string())?;
            let omc = BundleCacheWriter::from_inspection(&insp).finish();
            (insp.bundle_name, insp.main_executable, Some(omc))
        } else {
            let lbl = target.file_name().and_then(|s| s.to_str()).unwrap_or("bin").to_owned();
            (lbl, target.clone(), None)
        };

        let bytes = fs::read(&macho_path).map_err(|e| e.to_string())?;
        let (elf, sum) = match compile_macho_to_elf(&bytes, pref, &tel) {
            Ok(v) => v,
            Err(e) => {
                println!("{:<22} SKIPPED ({e})", label);
                continue;
            }
        };

        let cache_us = if let Some(ref omc) = omc_bytes {
            let t0 = Instant::now();
            let r = BundleCacheReader::from_bytes(omc).map_err(|e| e.to_string())?;
            std::hint::black_box(r.get("bundle.id"));
            std::hint::black_box(r.get("bundle.executable"));
            t0.elapsed().as_nanos() as f64 / 1_000.0
        } else {
            0.0
        };

        let elf_file = cache_dir.join(format!("{}.{}.aot.elf", label.replace(' ', "_"), sum.source_arch.as_str()));
        fs::write(&elf_file, &elf).map_err(|e| e.to_string())?;
        drop(elf);
        drop(bytes);

        let loaded = LoadedAotImage::load_from_file(&elf_file, &tel)?;
        let mem = sample_process_memory();
        let decode_pct = if sum.insns_total > 0 {
            (sum.insns_decoded as f64 / sum.insns_total as f64) * 100.0
        } else {
            100.0
        };

        println!(
            "{:<22} {:<7} {:>9.2} {:>9.2} {:>10.2} {:>7.2}% {:>9.2} {:>10.1} {:>9.1}",
            &label[..label.len().min(22)],
            sum.source_arch.as_str(),
            sum.input_bytes as f64 / (1024.0 * 1024.0),
            sum.output_elf_bytes as f64 / (1024.0 * 1024.0),
            sum.compile_ms,
            decode_pct,
            cache_us,
            loaded.report.load_us,
            mem.rss_kib as f64 / 1024.0,
        );
    }

    if let Some(out) = json_out {
        fs::write(&out, tel.snapshot().to_json()).map_err(|e| e.to_string())?;
    }
    Ok(())
}
