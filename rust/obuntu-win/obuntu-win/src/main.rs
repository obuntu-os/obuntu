//! `obuntu-win` — Native Rust CLI Orchestrator for Obuntu for Windows.

#[cfg(windows)]
mod win_ai;
#[cfg(windows)]
mod win_linux;
#[cfg(windows)]
mod win_ops;

#[cfg(not(windows))]
use obuntu_win_core::manifests::{
    BloatAppxManifest, CePlusManifest, PrivacyManifest, ServicesManifest,
};
use obuntu_win_core::manifests::Profile;
use obuntu_win_core::replacements::REPLACED_COMPONENTS;
use obuntu_win_core::theme::ThemeCatalog;

fn print_help() {
    println!(
        "obuntu-win {} — Native Rust Lightweight Windows Orchestrator (Zero ISO Redistribution)

USAGE:
  obuntu-win audit [--json]
  obuntu-win debloat [--profile minimal|workstation|enterprise] [--keep-xbox] [--keep-onedrive] [--dry-run]
  obuntu-win harden [--dry-run]
  obuntu-win apply [--profile workstation] [--shell replace|overlay] [--theme obuntu-obsidian] [--browser auto|zen|...] [--with-linux] [--purge-wsl] [--keep-xbox] [--keep-onedrive] [--dry-run]
  obuntu-win deb|dpkg -l|-I <file.deb>|-i <file.deb>|-r <pkg>   (native zero-WSL Obuntu .deb engine)
  obuntu-win apt update|search [q]|list|install <pkg|file.deb>|remove <pkg>
  obuntu-win linux status|install-shims|remove-shims|purge-wsl|cmd <name> [--dry-run] [--json]
  obuntu-win browser list|auto|pick|set <id>|purge-edge [--force] [--no-install] [--dry-run]
  obuntu-win doctor [--fix] [--json]
  obuntu-win open <path-or-url>
  obuntu-win shell status|replace|overlay|restore [--kill-waste] [--dry-run]
  obuntu-win theme list|set <theme-id> [--dry-run]
  obuntu-win snapshot create [label]|restore <latest|path> [--dry-run]
  obuntu-win kill-waste [--dry-run]
  obuntu-win trim-ram [--dry-run]
  obuntu-win capture [--save <path.bmp>]
  obuntu-win clean-disk [--dry-run]
  obuntu-win purge-replaced [--include-capabilities] [--dry-run]
  obuntu-win ai status|models|enable [--mcp]|disable|pause|resume|stop|purge-windows-ai|diagnose [--ask] [--dry-run] [--json]
  obuntu-win computer observe|click|hover|drag|type|key|scroll|focus|open-app|open-url|screenshot|stop [--json]
  obuntu-win mcp [--computer] [--print-config] [--self-test]
  obuntu-win plugin list|new <name>|enable <id>|disable <id>|test <id>|dir [--json]
  obuntu-win elevate [args...]   (triggers official Windows UAC consent prompt for admin apply/shell)
  obuntu-win replacements [--json]
  obuntu-win vm-verify [--json]",
        env!("CARGO_PKG_VERSION")
    );
}

fn flag_val(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

fn has_flag(args: &[String], flag: &str) -> bool {
    args.iter().any(|a| a == flag)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || has_flag(&args, "-h") || has_flag(&args, "--help") {
        print_help();
        return;
    }
    if has_flag(&args, "-V") || has_flag(&args, "--version") {
        println!("obuntu-win {}", env!("CARGO_PKG_VERSION"));
        return;
    }

    let dry_run = has_flag(&args, "--dry-run");
    let as_json = has_flag(&args, "--json");
    let keep_xbox = has_flag(&args, "--keep-xbox");
    let _keep_onedrive = has_flag(&args, "--keep-onedrive");
    let profile = flag_val(&args, "--profile")
        .as_deref()
        .and_then(Profile::parse)
        .unwrap_or(Profile::Workstation);

    match args[0].as_str() {
        "theme" => {
            let sub = args.get(1).map(String::as_str).unwrap_or("list");
            if sub == "list" {
                let cat = ThemeCatalog::embedded().expect("embedded themes");
                for id in cat.list_ids() {
                    if let Some(t) = cat.get(&id) {
                        println!("{:<24} {:<6} {}", t.id, t.mode, t.name);
                    }
                }
                return;
            }
            if sub == "set" {
                let id = args.get(2).map(String::as_str).unwrap_or("obuntu-obsidian");
                #[cfg(windows)]
                {
                    if let Err(e) = win_ops::apply_theme(id, dry_run) {
                        eprintln!("error: {e}");
                        std::process::exit(1);
                    }
                }
                #[cfg(not(windows))]
                {
                    let cat = ThemeCatalog::embedded().expect("themes");
                    match cat.get(id) {
                        Some(t) => println!("[linux-preview] Theme '{}' ({}) valid (accent {})", t.name, t.id, t.colors.accent),
                        None => {
                            eprintln!("error: unknown theme '{id}'");
                            std::process::exit(1);
                        }
                    }
                }
            }
        }
        "audit" => {
            #[cfg(windows)]
            {
                let fp = win_ops::collect_footprint();
                let checks = win_ops::run_audit();
                if as_json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "footprint": fp,
                            "checks": checks
                        }))
                        .unwrap()
                    );
                } else {
                    println!("=== Obuntu for Windows — Footprint ===");
                    println!("  OS:             {}", fp.os_name);
                    println!(
                        "  RAM Used/Total: {} MB / {} MB ({} MB free)",
                        fp.used_ram_mb, fp.total_ram_mb, fp.free_ram_mb
                    );
                    println!(
                        "  Processes:      {} (explorer.exe: {} MB, desktop waste: {} MB)",
                        fp.process_count, fp.explorer_ram_mb, fp.waste_ram_mb
                    );
                    println!("  C: Free Disk:   {:.2} GB", fp.c_free_gb);
                    println!("  Active Shell:   {}", fp.active_shell);
                    println!("\n=== Security, Privacy & Update Integrity ===");
                    for c in checks {
                        println!("  [{:<4}] {:<26} {}", c.status, c.id, c.detail);
                    }
                }
            }
            #[cfg(not(windows))]
            {
                let appx = BloatAppxManifest::embedded().unwrap();
                let svcs = ServicesManifest::embedded().unwrap();
                let priv_m = PrivacyManifest::embedded().unwrap();
                let ce = CePlusManifest::embedded().unwrap();
                println!(
                    "obuntu-win audit (Linux host check): {} protected AppX guards, {} protected service guards, {} privacy policies, {} CE+ rules",
                    appx.protected_never_remove.len(),
                    svcs.protected_never_touch.len(),
                    priv_m.registry_policies.len(),
                    ce.registry_hardening.len()
                );
            }
        }
        "debloat" => {
            #[cfg(windows)]
            {
                if let Err(e) = win_ops::run_debloat(profile, keep_xbox, _keep_onedrive, dry_run) {
                    eprintln!("error: {e}");
                    std::process::exit(1);
                }
            }
            #[cfg(not(windows))]
            {
                let appx = BloatAppxManifest::embedded().unwrap();
                let svcs = ServicesManifest::embedded().unwrap();
                println!(
                    "[linux-dry-run] Profile {}: {} removable AppX, {} tunable services, {} tasks",
                    profile.as_str(),
                    appx.removable_for_profile(profile, keep_xbox).len(),
                    svcs.tunable_services(profile, keep_xbox, true).len(),
                    svcs.scheduled_tasks_disable.len()
                );
            }
        }
        "harden" => {
            #[cfg(windows)]
            {
                if let Err(e) = win_ops::run_privacy_and_hardening(false, dry_run) {
                    eprintln!("error: {e}");
                    std::process::exit(1);
                }
            }
            #[cfg(not(windows))]
            {
                let _ = (dry_run, as_json);
                println!("[linux-dry-run] Windows privacy & CE+ hardening requires Windows host");
            }
        }
        "kill-waste" => {
            #[cfg(windows)]
            {
                let (n, mb) = win_ops::kill_ram_waste_processes(dry_run);
                println!("[ram] Terminated {n} desktop waste processes (~{mb} MB reclaimed).");
            }
            #[cfg(not(windows))]
            {
                println!("[linux] kill-waste runs on Windows");
            }
        }
        "trim-ram" => {
            #[cfg(windows)]
            {
                let before = win_ops::collect_footprint();
                let n = win_ops::trim_working_sets(dry_run);
                let after = win_ops::collect_footprint();
                let delta = after.diff_since(&before);
                println!(
                    "[ram] Trimmed working sets on {n} processes (used RAM: {} MB -> {} MB, delta {} MB).",
                    before.used_ram_mb, after.used_ram_mb, delta.ram_freed_mb
                );
            }
            #[cfg(not(windows))]
            {
                println!("[linux] trim-ram runs on Windows");
            }
        }
        "capture" => {
            let save = flag_val(&args, "--save");
            #[cfg(windows)]
            {
                let path = save.as_deref().map(std::path::Path::new);
                match win_ops::capture_screenshot(path) {
                    Ok((w, h, bytes)) => {
                        if let Some(p) = save {
                            println!("[capture] Captured {w}x{h} ({} KB) to RAM clipboard and saved -> {p}", bytes / 1024);
                        } else {
                            println!("[capture] Captured {w}x{h} ({} KB) to RAM clipboard (zero disk files written).", bytes / 1024);
                        }
                    }
                    Err(e) => {
                        eprintln!("capture error: {e}");
                        std::process::exit(1);
                    }
                }
            }
            #[cfg(not(windows))]
            {
                let _ = save;
                println!("[linux] capture runs on Windows");
            }
        }
        "clean-disk" => {
            #[cfg(windows)]
            {
                let (files, mb) = win_ops::clean_disk_caches(dry_run);
                println!("[clean-disk] {} {files} cache files (~{mb} MB reclaimed).", if dry_run { "Would remove" } else { "Removed" });
            }
            #[cfg(not(windows))]
            {
                println!("[linux] clean-disk runs on Windows");
            }
        }
        "purge-replaced" => {
            let include_caps = has_flag(&args, "--include-capabilities");
            #[cfg(windows)]
            {
                if let Err(e) = win_ops::run_purge_replaced(include_caps, dry_run) {
                    eprintln!("purge-replaced error: {e}");
                    std::process::exit(1);
                }
            }
            #[cfg(not(windows))]
            {
                println!(
                    "[linux-dry-run] purge-replaced covers {} replacement groups (include_capabilities={include_caps})",
                    REPLACED_COMPONENTS.len()
                );
            }
        }
        "browser" => {
            let sub = args.get(1).map(String::as_str).unwrap_or("list");
            #[cfg(windows)]
            {
                let force = has_flag(&args, "--force");
                let no_install = has_flag(&args, "--no-install");
                let res = match sub {
                    "list" => {
                        win_ops::list_browsers();
                        Ok(())
                    }
                    "auto" => win_ops::select_browser("auto", false, true, dry_run).map(|_| ()),
                    "pick" => win_ops::pick_browser_interactive(dry_run),
                    "set" => {
                        let id = args.get(2).map(String::as_str).unwrap_or("zen");
                        win_ops::select_browser(id, !no_install, id != "keep-edge", dry_run).map(|_| ())
                    }
                    "purge-edge" => win_ops::purge_microsoft_edge(force, dry_run),
                    _ => {
                        print_help();
                        Ok(())
                    }
                };
                if let Err(e) = res {
                    eprintln!("browser error: {e}");
                    std::process::exit(1);
                }
            }
            #[cfg(not(windows))]
            {
                for b in obuntu_win_core::browsers::BROWSER_CATALOG {
                    println!("{:<12} {:<20} {}", b.id, b.name, b.description);
                }
                let _ = sub;
            }
        }
        "doctor" => {
            let fix = has_flag(&args, "--fix");
            #[cfg(windows)]
            {
                let rep = win_ops::run_doctor(fix);
                if as_json {
                    println!("{}", serde_json::to_string_pretty(&rep).unwrap());
                } else {
                    println!("=== Obuntu Doctor for Windows ===");
                    println!("  OS:                {}", rep.footprint.os_name);
                    println!(
                        "  RAM Used / Total:  {} MB / {} MB ({} MB free)",
                        rep.footprint.used_ram_mb, rep.footprint.total_ram_mb, rep.footprint.free_ram_mb
                    );
                    println!(
                        "  Explorer / Waste:  explorer={} MB, waste={} MB",
                        rep.footprint.explorer_ram_mb, rep.footprint.waste_ram_mb
                    );
                    println!(
                        "  Chosen Browser:    {} (Edge present: {})",
                        rep.active_browser
                            .as_ref()
                            .map(|b| format!("{} ({})", b.name, b.exe_path))
                            .unwrap_or_else(|| "none selected — run `obuntu-win browser pick`".into()),
                        if rep.edge_still_present { "yes" } else { "no" }
                    );
                    println!(
                        "  Reclaimable Disk:  {} files (~{} MB)",
                        rep.reclaimable_cache_files, rep.reclaimable_cache_mb
                    );
                    println!("  Replaced Groups:   {} native Rust replacements", rep.replaced_groups);
                    println!("\n=== Security & Integrity ===");
                    for c in &rep.security_checks {
                        println!("  [{:<4}] {:<26} {}", c.status, c.id, c.detail);
                    }
                }
            }
            #[cfg(not(windows))]
            {
                println!("[linux] doctor (fix={fix}) runs on Windows");
            }
        }
        "open" => {
            let Some(target) = args.get(1) else {
                eprintln!("usage: obuntu-win open <path-or-url>");
                std::process::exit(2);
            };
            #[cfg(windows)]
            {
                if let Err(e) = win_ops::smart_open(target) {
                    eprintln!("open error: {e}");
                    std::process::exit(1);
                }
            }
            #[cfg(not(windows))]
            {
                println!("[linux] open '{target}' runs on Windows");
            }
        }
        "ai" => {
            #[cfg(windows)]
            {
                if let Err(e) = win_ai::ai_cli(&args, dry_run, as_json) {
                    eprintln!("ai error: {e}");
                    std::process::exit(1);
                }
            }
            #[cfg(not(windows))]
            {
                println!("[linux] ai control CLI runs on Windows");
            }
        }
        "computer" => {
            #[cfg(windows)]
            {
                if let Err(e) = win_ai::computer_cli(&args, as_json) {
                    eprintln!("computer error: {e}");
                    std::process::exit(1);
                }
            }
            #[cfg(not(windows))]
            {
                println!("[linux] computer control CLI runs on Windows");
            }
        }
        "mcp" => {
            let include_computer = has_flag(&args, "--computer");
            #[cfg(windows)]
            {
                if has_flag(&args, "--print-config") {
                    win_ai::print_mcp_config(include_computer);
                } else if has_flag(&args, "--self-test") {
                    match win_ai::run_mcp_self_test(include_computer) {
                        Ok(msg) => println!("{msg}"),
                        Err(e) => {
                            eprintln!("mcp self-test failed: {e}");
                            std::process::exit(1);
                        }
                    }
                } else if let Err(e) = win_ai::run_mcp_stdio(include_computer) {
                    eprintln!("mcp error: {e}");
                    std::process::exit(1);
                }
            }
            #[cfg(not(windows))]
            {
                let tools = obuntu_win_core::ai_control::mcp_tools_list(include_computer);
                println!("[linux] obuntu-win mcp exposes {} tools (computer={include_computer})", tools.len());
            }
        }
        "plugin" => {
            #[cfg(windows)]
            {
                if let Err(e) = win_ai::plugin_cli(&args, as_json) {
                    eprintln!("plugin error: {e}");
                    std::process::exit(1);
                }
            }
            #[cfg(not(windows))]
            {
                println!("[linux] plugin CLI manages portable plugins in ~/.config/obuntu/plugins/");
            }
        }
        "deb" | "dpkg" => {
            #[cfg(windows)]
            {
                if let Err(e) = win_linux::dpkg_cli(&args[1..]) {
                    eprintln!("dpkg error: {e}");
                    std::process::exit(1);
                }
            }
            #[cfg(not(windows))]
            {
                println!("[linux] native Obuntu .deb engine runs on Windows");
            }
        }
        "apt" | "apt-get" => {
            #[cfg(windows)]
            {
                if let Err(e) = win_linux::apt_cli(&args[1..]) {
                    eprintln!("apt error: {e}");
                    std::process::exit(1);
                }
            }
            #[cfg(not(windows))]
            {
                println!(
                    "[linux] Obuntu zero-WSL apt bridge ({} packages)",
                    obuntu_win_core::linux_compat::UBUNTU_PACKAGE_BRIDGE.len()
                );
            }
        }
        "linux" => {
            #[cfg(windows)]
            {
                if let Err(e) = win_linux::linux_cli(&args, dry_run, as_json) {
                    eprintln!("linux error: {e}");
                    std::process::exit(1);
                }
            }
            #[cfg(not(windows))]
            {
                println!(
                    "[linux] Obuntu native zero-WSL layer ({} command shims)",
                    obuntu_win_core::linux_compat::NATIVE_LINUX_SHIMS.len()
                );
            }
        }
        "elevate" => {
            #[cfg(windows)]
            {
                let pass_args = if args.len() > 1 {
                    args[1..].join(" ")
                } else {
                    "apply --profile workstation --shell replace --theme obuntu-obsidian --browser auto".into()
                };
                if let Err(e) = win_ops::launch_elevated_uac(&pass_args) {
                    eprintln!("elevate error: {e}");
                    std::process::exit(1);
                }
            }
            #[cfg(not(windows))]
            {
                println!("[linux] elevate triggers official Windows UAC consent prompt on Windows");
            }
        }
        "replacements" => {
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(REPLACED_COMPONENTS).unwrap_or_else(|_| "[]".into())
                );
            } else {
                println!("=== Windows Components Natively Replaced by Obuntu Rust ===");
                for c in REPLACED_COMPONENTS {
                    println!("  {:<28} -> {}", c.id, c.obuntu_replacement);
                    println!("      Replaces: {}", c.windows_component);
                }
            }
        }
        "shell" => {
            let sub = args.get(1).map(String::as_str).unwrap_or("status");
            #[cfg(windows)]
            {
                match sub {
                    "restore" => {
                        if let Err(e) = win_ops::restore_shell_only(dry_run) {
                            eprintln!("error: {e}");
                            std::process::exit(1);
                        }
                    }
                    "replace" | "overlay" => {
                        let bin_dir = win_ops::install_native_binaries(dry_run).unwrap();
                        let kill_now = has_flag(&args, "--kill-waste");
                        if let Err(e) = win_ops::configure_shell_mode(sub, &bin_dir, kill_now, dry_run) {
                            eprintln!("error: {e}");
                            std::process::exit(1);
                        }
                    }
                    _ => {
                        let fp = win_ops::collect_footprint();
                        println!(
                            "shell={} explorer_running={} explorer_ram_mb={}",
                            fp.active_shell, fp.explorer_running, fp.explorer_ram_mb
                        );
                    }
                }
            }
            #[cfg(not(windows))]
            {
                println!("[linux] shell {sub} runs on Windows");
            }
        }
        "snapshot" => {
            let sub = args.get(1).map(String::as_str).unwrap_or("create");
            #[cfg(windows)]
            {
                match sub {
                    "create" => {
                        let label = args.get(2).map(String::as_str).unwrap_or("manual");
                        if let Err(e) = win_ops::create_snapshot(label, dry_run) {
                            eprintln!("error: {e}");
                            std::process::exit(1);
                        }
                    }
                    "restore" => {
                        let target = args.get(2).map(String::as_str).unwrap_or("latest");
                        if let Err(e) = win_ops::restore_snapshot(target, dry_run) {
                            eprintln!("error: {e}");
                            std::process::exit(1);
                        }
                    }
                    _ => print_help(),
                }
            }
            #[cfg(not(windows))]
            {
                println!("[linux] snapshot {sub} runs on Windows");
            }
        }
        "apply" => {
            let shell_mode = flag_val(&args, "--shell").unwrap_or_else(|| "replace".into());
            let theme_id = flag_val(&args, "--theme").unwrap_or_else(|| "obuntu-obsidian".into());
            let browser_choice = flag_val(&args, "--browser").unwrap_or_else(|| "auto".into());
            #[cfg(windows)]
            {
                let before = win_ops::collect_footprint();
                if let Err(e) = win_ops::create_snapshot("pre-apply", dry_run) {
                    eprintln!("snapshot error: {e}");
                    std::process::exit(1);
                }
                let bin_dir = match win_ops::install_native_binaries(dry_run) {
                    Ok(d) => d,
                    Err(e) => {
                        eprintln!("install error: {e}");
                        std::process::exit(1);
                    }
                };
                let with_linux = has_flag(&args, "--with-linux");
                let do_purge_wsl = has_flag(&args, "--purge-wsl");
                let _ = win_ops::run_debloat(profile, keep_xbox, _keep_onedrive, dry_run);
                let _ = win_ops::run_purge_replaced(true, dry_run);
                let _ = win_ai::purge_windows_builtin_ai(dry_run);
                let _ = win_ops::select_browser(&browser_choice, browser_choice != "auto", browser_choice != "keep-edge", dry_run);
                if with_linux {
                    let _ = win_linux::install_linux_shims(dry_run);
                }
                if do_purge_wsl {
                    let _ = win_linux::purge_wsl(dry_run);
                }
                let _ = win_ops::run_privacy_and_hardening(false, dry_run);
                let _ = win_ops::apply_theme(&theme_id, dry_run);
                let kill_now = shell_mode == "replace";
                if let Err(e) = win_ops::configure_shell_mode(&shell_mode, &bin_dir, kill_now, dry_run) {
                    eprintln!("shell error: {e}");
                    std::process::exit(1);
                }
                let after = win_ops::collect_footprint();
                let delta = after.diff_since(&before);
                println!("\n=== Obuntu for Windows Applied ({shell_mode} mode, theme: {theme_id}) ===");
                println!(
                    "  RAM freed now:       {} MB (explorer freed: {} MB, desktop waste freed: {} MB)",
                    delta.ram_freed_mb, delta.explorer_ram_freed_mb, delta.waste_ram_freed_mb
                );
                println!("  Processes reduced:   {}", delta.processes_reduced);
                println!("  Restore shell:       obuntu-win shell restore");
                println!("  Full rollback:       obuntu-win snapshot restore latest");
            }
            #[cfg(not(windows))]
            {
                println!("[linux-dry-run] apply profile={} shell={} theme={} browser={}", profile.as_str(), shell_mode, theme_id, browser_choice);
            }
        }
        "vm-verify" => {
            #[cfg(windows)]
            {
                let (ok, steps) = win_ops::run_vm_verify();
                if as_json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "passed": ok,
                            "steps": steps
                        }))
                        .unwrap()
                    );
                } else {
                    for s in &steps {
                        let tag = if s.passed { "PASS" } else { "FAIL" };
                        println!("  [{tag}] {:<28} {}", s.name, s.detail);
                    }
                }
                if !ok {
                    std::process::exit(1);
                }
            }
            #[cfg(not(windows))]
            {
                println!("[linux] vm-verify executes inside a Windows VM");
            }
        }
        _ => {
            print_help();
            std::process::exit(2);
        }
    }
}
