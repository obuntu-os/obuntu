use crate::footprint::SystemFootprint;
use crate::ipc::{decode_line, encode_line, WmCommand, WmResponse, WmStateSnapshot, WorkspaceInfo};
use crate::launcher::{builtin_palette_items, eval_calc, fuzzy_score, search_palette};
use crate::layout::{
    find_neighbor, solve_dwindle, solve_master, Direction, LayoutConfig, LayoutMode, Rect,
    WorkspaceManager,
};
use crate::manifests::{
    BloatAppxManifest, CePlusManifest, PackagesManifest, PrivacyManifest, Profile, ServicesManifest,
};
use crate::theme::{hex_to_colorref, hex_to_dwm_abgr, on_color, ThemeCatalog};

#[test]
fn embedded_themes_load_all_27_with_obsidian_default() {
    let cat = ThemeCatalog::embedded().expect("embedded themes");
    assert_eq!(cat.count, 27);
    assert_eq!(cat.themes.len(), 27);
    let obs = cat.get("obuntu-obsidian").expect("obuntu-obsidian");
    assert_eq!(obs.colors.bg, "#0b0e14");
    assert_eq!(obs.colors.accent, "#3b6dff");
    assert!(!obs.is_light());
    assert_eq!(hex_to_colorref("#3b6dff"), 0x00FF_6D3B);
    assert_eq!(hex_to_dwm_abgr("#3b6dff"), 0xFFFF_6D3B);
    assert_eq!(on_color("#0b0e14"), "#ffffff");
    assert_eq!(on_color("#c8f560"), "#0b0e14");

    let toml = obs.to_flea_colors_toml();
    assert!(toml.contains("background = \"#0b0e14\""));
    assert!(toml.contains("accent = \"#3b6dff\""));
}

#[test]
fn embedded_manifests_enforce_all_safety_guards() {
    let appx = BloatAppxManifest::embedded().expect("bloat-appx");
    assert!(appx.is_protected("Microsoft.SecHealthUI"));
    assert!(appx.is_protected("Microsoft.VCLibs.140.00"));
    assert!(appx.is_protected("Microsoft.WindowsAppRuntime.1.5"));
    assert!(!appx.is_protected("Microsoft.BingNews"));

    let removable = appx.removable_for_profile(Profile::Enterprise, true);
    assert!(removable.iter().any(|p| p == "Microsoft.Copilot"));
    assert!(removable.iter().any(|p| p == "Microsoft.XboxApp"));
    for p in &removable {
        assert!(!appx.is_protected(p), "protected leaked into removable: {p}");
    }

    let svcs = ServicesManifest::embedded().expect("services");
    for critical in ["wuauserv", "UsoSvc", "WinDefend", "mpssvc", "BDESVC"] {
        assert!(svcs.is_protected(critical), "{critical} must be protected");
    }
    assert!(svcs
        .ram_waste_processes_kill_in_shell_replace
        .iter()
        .any(|p| p == "explorer"));
    let tuned = svcs.tunable_services(Profile::Workstation, false, true);
    assert!(tuned.iter().any(|s| s.name == "DiagTrack"));
    assert!(tuned.iter().any(|s| s.name == "WSearch"));
    for s in &tuned {
        assert!(!svcs.is_protected(&s.name));
    }

    let priv_m = PrivacyManifest::embedded().expect("privacy");
    assert!(priv_m.cli_env_optouts.len() >= 17);
    assert_eq!(priv_m.cli_env_optouts.get("DO_NOT_TRACK").map(String::as_str), Some("1"));

    let ce = CePlusManifest::embedded().expect("ceplus");
    assert!(ce.registry_hardening.iter().any(|r| r.id == "uac-secure-desktop"));
    let pkgs = PackagesManifest::embedded().expect("packages");
    assert!(pkgs.packages.contains_key("ripgrep"));
}

#[test]
fn dwindle_and_master_tiling_geometry_is_non_overlapping() {
    let screen = Rect::new(0, 24, 1920, 1056);
    let cfg = LayoutConfig::default();

    let d3 = solve_dwindle(&[1, 2, 3], screen, cfg);
    assert_eq!(d3.len(), 3);
    // Window 1 on left half, windows 2 and 3 stacked on right half
    assert!(d3[0].1.x < d3[1].1.x);
    assert_eq!(d3[1].1.x, d3[2].1.x);
    assert!(d3[1].1.y < d3[2].1.y);
    assert_eq!(find_neighbor(&d3, 1, Direction::Right), Some(2));
    assert_eq!(find_neighbor(&d3, 2, Direction::Down), Some(3));
    assert_eq!(find_neighbor(&d3, 3, Direction::Left), Some(1));

    let m3 = solve_master(&[10, 20, 30], screen, cfg);
    assert_eq!(m3.len(), 3);
    assert!(m3[0].1.width > m3[1].1.width);
    assert_eq!(m3[1].1.x, m3[2].1.x);
}

#[test]
fn workspace_manager_switches_floats_and_swaps_cleanly() {
    let mut wm = WorkspaceManager::default();
    wm.add_window(100);
    wm.add_window(200);
    assert_eq!(wm.active_workspace, 1);
    assert_eq!(wm.active_tiled_windows(), vec![100, 200]);

    assert!(wm.toggle_floating(200));
    assert_eq!(wm.active_tiled_windows(), vec![100]);

    assert!(wm.move_window_to_workspace(100, 3));
    assert_eq!(wm.active_workspace, 3);
    assert_eq!(wm.active_workspace_windows(), vec![100]);
    assert_eq!(wm.hidden_workspace_windows(), vec![200]);

    wm.layout = wm.layout.next();
    assert_eq!(wm.layout, LayoutMode::Master);
}

#[test]
fn ipc_and_footprint_and_launcher_work() {
    let cmd = WmCommand::FocusWorkspace { workspace: 4 };
    let wire = encode_line(&cmd).unwrap();
    let back: WmCommand = decode_line(&wire).unwrap();
    assert_eq!(back, cmd);

    let resp = WmResponse::Ok {
        state: Some(WmStateSnapshot {
            active_workspace: 4,
            layout: LayoutMode::Dwindle,
            focused_title: "Terminal".into(),
            focused_hwnd: 42,
            managed_count: 2,
            theme_id: "obuntu-obsidian".into(),
            workspaces: vec![WorkspaceInfo {
                id: 4,
                active: true,
                window_count: 2,
            }],
            windows: Vec::new(),
        }),
    };
    let wire2 = encode_line(&resp).unwrap();
    let back2: WmResponse = decode_line(&wire2).unwrap();
    assert_eq!(back2, resp);

    let before = SystemFootprint {
        timestamp_utc: "2026-12-24T00:00:00Z".into(),
        os_name: "Windows 11".into(),
        total_ram_mb: 16384,
        used_ram_mb: 4200,
        free_ram_mb: 12184,
        process_count: 185,
        running_services: 95,
        explorer_running: true,
        explorer_ram_mb: 180,
        waste_ram_mb: 950,
        c_free_gb: 80.0,
        active_shell: "explorer.exe".into(),
    };
    let after = SystemFootprint {
        used_ram_mb: 2400,
        free_ram_mb: 13984,
        process_count: 112,
        running_services: 72,
        explorer_running: false,
        explorer_ram_mb: 0,
        waste_ram_mb: 0,
        c_free_gb: 84.5,
        active_shell: "obuntu-win-shell.exe --supervisor".into(),
        ..before.clone()
    };
    let delta = after.diff_since(&before);
    assert_eq!(delta.ram_freed_mb, 1800);
    assert_eq!(delta.processes_reduced, 73);
    assert_eq!(delta.explorer_ram_freed_mb, 180);
    assert_eq!(delta.disk_freed_gb, 4.5);

    assert_eq!(eval_calc("= (2 + 3) * 10 / 2"), Some(25.0));
    assert!(fuzzy_score("obs", "Theme: Obuntu Obsidian").is_some());
    let items = builtin_palette_items();
    let res = search_palette("= 6 * 7", &items, 5);
    assert_eq!(res[0].title, "= 42");
    let themes = search_palette("tokyo", &items, 5);
    assert!(themes
        .iter()
        .any(|i| i.title.to_ascii_lowercase().contains("tokyo")));
}

#[test]
fn redactor_masks_tokens_passwords_emails_and_luhn_cards() {
    use crate::redact::redact_secrets;
    let sample = "token=supersecret1234 sk-ant-api03-abcdefghijklmno Bearer eyJhbGciOiJIUzI1NiJ9 test@example.com 4532-0151-1283-0366";
    let (out, n) = redact_secrets(sample);
    assert!(n >= 4, "expected >=4 redactions, got {n}: {out}");
    assert!(!out.contains("supersecret1234"));
    assert!(!out.contains("sk-ant-api03-abcdefghijklmno"));
    assert!(!out.contains("test@example.com"));
    assert!(!out.contains("4532-0151-1283-0366"));
}

#[test]
fn scratchpad_and_master_resize_and_replacement_guards_hold() {
    use crate::replacements::{all_replaced_appx, REPLACED_COMPONENTS};

    let mut wm = WorkspaceManager::default();
    wm.add_window(1);
    wm.add_window(2);
    wm.send_to_scratchpad(2);
    assert!(!wm.active_workspace_windows().contains(&2));
    assert!(wm.hidden_workspace_windows().contains(&2));
    assert!(wm.toggle_scratchpad());
    assert!(wm.active_workspace_windows().contains(&2));
    wm.resize_master(10);
    assert_eq!(wm.config.master_ratio_pct, 65);

    let appx = BloatAppxManifest::embedded().unwrap();
    let svcs = ServicesManifest::embedded().unwrap();
    for pkg in all_replaced_appx() {
        assert!(
            !appx.is_protected(pkg),
            "Replaced AppX '{pkg}' collides with protected_never_remove!"
        );
    }
    for comp in REPLACED_COMPONENTS {
        for svc in comp.disable_services {
            assert!(
                !svcs.is_protected(svc),
                "Replaced service '{svc}' collides with protected_never_touch!"
            );
        }
    }
}

#[test]
fn browser_catalog_and_state_roundtrip_work() {
    use crate::browsers::{find_browser_spec, load_active_browser, save_active_browser, ActiveBrowser, BROWSER_CATALOG};

    assert!(BROWSER_CATALOG.len() >= 7);
    let zen = find_browser_spec("zen").expect("zen browser spec");
    assert_eq!(zen.winget_id, "Zen-Team.Zen-Browser");
    assert!(find_browser_spec("brave").is_some());
    assert!(find_browser_spec("firefox").is_some());
    assert!(find_browser_spec("librewolf").is_some());
    assert!(find_browser_spec("chromium").is_some());

    let tmp = std::env::temp_dir().join(format!("obuntu-browser-test-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&tmp);
    let fake_exe = tmp.join("zen.exe");
    std::fs::write(&fake_exe, b"MZ").unwrap();
    let active = ActiveBrowser {
        id: "zen".into(),
        name: "Zen Browser".into(),
        exe_path: fake_exe.display().to_string(),
    };
    save_active_browser(&tmp, &active).unwrap();
    let loaded = load_active_browser(&tmp).expect("loaded browser");
    assert_eq!(loaded, active);
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn portable_plugins_scaffold_discover_clamp_and_toggle_work() {
    use crate::plugins::{
        discover_plugins, parse_plugin_stdout, resolve_plugin_color, scaffold_portable_plugin,
        set_plugin_enabled, MIN_POLL_INTERVAL_MS,
    };

    let tmp = std::env::temp_dir().join(format!("obuntu-plugin-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let dir = scaffold_portable_plugin(&tmp, "Git Branch").expect("scaffold");
    assert!(dir.join("plugin.json").is_file());
    assert!(dir.join("plugin.py").is_file());
    assert!(dir.join("plugin.ps1").is_file());
    assert!(dir.join("plugin.sh").is_file());

    let found = discover_plugins(&tmp);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].manifest.id, "git-branch");
    assert!(found[0].enabled);
    assert!(found[0].manifest.effective_interval_ms() >= MIN_POLL_INTERVAL_MS);

    // Battery/D3cold clamp check
    let mut fast = found[0].manifest.clone();
    fast.interval_ms = 500;
    assert_eq!(fast.effective_interval_ms(), MIN_POLL_INTERVAL_MS);
    fast.interval_ms = 0;
    assert_eq!(fast.effective_interval_ms(), 0);

    // Disable without deleting (`touch disabled`)
    set_plugin_enabled(&tmp, "git-branch", false).unwrap();
    let found2 = discover_plugins(&tmp);
    assert!(!found2[0].enabled);
    set_plugin_enabled(&tmp, "git-branch", true).unwrap();
    assert!(discover_plugins(&tmp)[0].enabled);

    // JSON & plain-text stdout parsing + theme token color binding
    let parsed = parse_plugin_stdout(r#"{"text":"main*","color":"cyan","visible":true}"#);
    assert_eq!(parsed.text, "main*");
    assert!(parsed.visible);
    let cat = ThemeCatalog::embedded().unwrap();
    let obs = cat.get("obuntu-obsidian").unwrap();
    assert_eq!(resolve_plugin_color(parsed.color.as_deref(), &obs.colors), obs.colors.cyan);

    let plain = parse_plugin_stdout("42C");
    assert_eq!(plain.text, "42C");
    assert!(plain.visible);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn ai_control_policy_mcp_schemas_and_windows_ai_purge_guards_hold() {
    use crate::ai_control::{
        append_audit_entry, detect_sensitive_action, load_ai_policy, mcp_tools_list,
        render_mcp_client_config, save_ai_policy, AiPolicy, WINDOWS_AI_APPX_PACKAGES,
        WINDOWS_AI_POLICIES,
    };

    // Policy opt-in defaults
    let def = AiPolicy::default();
    assert!(!def.enabled);
    assert!(!def.allow_mcp_control);
    assert!(!def.allow_clipboard_read);
    assert!(def.mouse_yank_override);

    let tmp = std::env::temp_dir().join(format!("obuntu-ai-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    save_ai_policy(&tmp, &def).unwrap();
    assert_eq!(load_ai_policy(&tmp), def);

    // Sensitive action guard & redacted audit log
    assert!(detect_sensitive_action("type", "rm -rf /important").is_some());
    assert!(detect_sensitive_action("type", "enter password here").is_some());
    assert!(detect_sensitive_action("click", "Settings").is_none());

    append_audit_entry(&tmp, "computer_type", "ok", "token=supersecret999 user@example.com");
    let log = std::fs::read_to_string(tmp.join("audit.jsonl")).unwrap();
    assert!(!log.contains("supersecret999"));
    assert!(!log.contains("user@example.com"));

    // MCP schemas & client config
    let ro = mcp_tools_list(false);
    let cu = mcp_tools_list(true);
    assert_eq!(ro.len(), 8);
    assert!(cu.len() >= 19);
    let cfg = render_mcp_client_config(r"C:\Users\You\AppData\Local\Obuntu\bin\obuntu-win.exe", true);
    assert!(cfg.contains("obuntu-computer"));

    // Windows AI purge catalog never collides with security guards
    let appx = BloatAppxManifest::embedded().unwrap();
    assert!(WINDOWS_AI_POLICIES.len() >= 20);
    for pkg in WINDOWS_AI_APPX_PACKAGES {
        assert!(!appx.is_protected(pkg), "Windows AI pkg '{pkg}' collided with protected guard!");
    }

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn wm_user_config_rules_and_roundtrip_work() {
    use crate::wm_config::{parse_hyprland_conf_str, WmUserConfig};
    use std::collections::HashSet;
    let tmp = std::env::temp_dir().join(format!("obuntu-wmcfg-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let mut cfg = WmUserConfig::default();
    assert!(cfg.should_float("Obuntu Power", "ObuntuPowerClass"));
    assert!(!cfg.should_float("Visual Studio Code", "Chrome_WidgetWin_1"));
    cfg.workspace_rules.insert("zen".into(), 2);
    assert_eq!(cfg.workspace_rule_for("Zen Browser", "MozillaWindowClass"), Some(2));

    // Exact Hyprland 0.53 .conf syntax parsing parity
    let hypr_sample = r#"
general {
    gaps_in = 6
    gaps_out = 12
    border_size = 3
    layout = master
}
decoration {
    rounding = 10
}
master {
    mfact = 0.62
}
windowrule {
    name = float-calc
    match:title = ^(Calculator|Bitwarden)$
    float = yes
    workspace = 4
}
bind = $mod, Return, exec, obuntu-launch terminal
"#;
    let mut visited = HashSet::new();
    parse_hyprland_conf_str(&mut cfg, hypr_sample, &mut visited);
    assert_eq!(cfg.gap_px, 6);
    assert_eq!(cfg.outer_gap_px, 12);
    assert_eq!(cfg.border_size, 3);
    assert_eq!(cfg.rounding, 10);
    assert_eq!(cfg.master_ratio_pct, 62);
    assert_eq!(cfg.default_layout, "master");
    assert!(cfg.should_float("Calculator", ""));
    assert_eq!(cfg.workspace_rule_for("Bitwarden", ""), Some(4));
    assert_eq!(cfg.custom_binds.len(), 1);
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn obuntu_config_and_flea_plugin_protocol_v1_work() {
    use crate::flea_compat::{
        add_flea_plugin, apply_flea_colors_toml, disable_flea_plugin, enable_flea_plugin,
        list_flea_plugins, menu_action_matches, validate_flea_plugin, FleaConfig, FleaMenuWhen,
        FleaViewMode,
    };
    use crate::obuntu_config::{default_dock_pins, BarConfig, DockSettings};
    use crate::plugins::parse_quickshell_qml_fallback;
    use crate::theme::ThemeCatalog;
    use std::path::PathBuf;

    // 1. Exact Obuntu Linux TopBar & Dock config schemas
    let bar = BarConfig::default();
    assert!(bar.visible && !bar.autohide && bar.clock == "24h" && bar.date == "long");
    let dock = DockSettings::default();
    assert_eq!(dock.pixel_height(), 36);
    assert_eq!(default_dock_pins().len(), 6);

    // 2. Exact Flea 0.6.0 flat colors.toml + config.toml
    let base = ThemeCatalog::embedded().unwrap().default_or_first().unwrap().clone();
    let flat_toml = base.to_flea_colors_toml();
    assert!(flat_toml.contains("background = "));
    assert!(flat_toml.contains("dark_background = "));
    let overridden = apply_flea_colors_toml(&base, "background = \"#010203\"\naccent = \"#00ff9c\"\n");
    assert_eq!(overridden.colors.bg, "#010203");
    assert_eq!(overridden.colors.accent, "#00ff9c");

    let fcfg = FleaConfig::parse_toml("default_view = \"dual\"\nshow_hidden = true\nshow_preview = false\n");
    assert_eq!(fcfg.default_view, FleaViewMode::Dual);
    assert!(fcfg.show_hidden);
    assert!(!fcfg.show_preview);

    // 3. Exact Flea Plugin Protocol v1 lifecycle (validate -> add -> enable -> disable -> list)
    let tmp = std::env::temp_dir().join(format!("obuntu-flea-proto-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let src = tmp.join("src-plugin");
    let store = tmp.join("plugins");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(
        src.join("manifest.json"),
        r#"{
          "schemaVersion": 1,
          "id": "example.hello",
          "name": "Hello",
          "version": "0.1.0",
          "kinds": ["menu-action"],
          "entryPoints": {"run": "run.py"},
          "menuActions": [{"id": "ping", "label": "Ping", "when": {"minItems": 1, "folders": false, "extensions": ["txt"]}}]
        }"#,
    )
    .unwrap();
    std::fs::write(src.join("run.py"), "#!/usr/bin/env python3\n").unwrap();
    assert!(validate_flea_plugin(&src).is_ok());
    add_flea_plugin(&store, &src).unwrap();
    let list = list_flea_plugins(&store);
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].state, "disabled");
    enable_flea_plugin(&store, "example.hello").unwrap();
    assert_eq!(list_flea_plugins(&store)[0].state, "enabled");
    disable_flea_plugin(&store, "example.hello").unwrap();
    assert_eq!(list_flea_plugins(&store)[0].state, "disabled");

    let when = FleaMenuWhen {
        min_items: Some(1),
        max_items: Some(2),
        folders: Some(false),
        mime: vec![],
        extensions: vec!["txt".into()],
    };
    assert!(menu_action_matches(&when, &[(PathBuf::from("a.txt"), false)]));
    assert!(!menu_action_matches(&when, &[(PathBuf::from("dir"), true)]));

    // 4. Quickshell shell.qml fallback parser
    let qml_dir = tmp.join("my-widget");
    std::fs::create_dir_all(&qml_dir).unwrap();
    let parsed = parse_quickshell_qml_fallback(
        &qml_dir,
        "Process { command: [\"python3\", \"status.py\"] }\nTimer { interval: 2000 }\n",
    )
    .unwrap();
    assert_eq!(parsed.id, "my-widget");
    assert_eq!(parsed.command, "python3 status.py");
    assert_eq!(parsed.effective_interval_ms(), 5_000);
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn native_deb_ar_parser_control_elf_and_dpkg_db_work() {
    use crate::linux_compat::{
        build_ar_archive, detect_shebang_interpreter, is_elf_binary, load_dpkg_db,
        lookup_ubuntu_pkg, parse_ar_archive, parse_deb_control, save_dpkg_db, InstalledDeb,
        NATIVE_LINUX_SHIMS,
    };
    use std::collections::BTreeMap;

    let ctrl_raw = "Package: obuntu-hello\nVersion: 1.2.3\nArchitecture: all\nMaintainer: Obuntu\nDepends: python3\nDescription: Native test package\n Multi-line desc\n";
    let deb = build_ar_archive(&[
        ("debian-binary", b"2.0\n"),
        ("control.tar", ctrl_raw.as_bytes()),
        ("data.tar", b"payload"),
    ]);
    let members = parse_ar_archive(&deb).expect("parse ar");
    assert_eq!(members.len(), 3);
    assert_eq!(members[0].name, "debian-binary");
    assert_eq!(members[0].data, b"2.0\n");

    let ctrl = parse_deb_control(ctrl_raw);
    assert_eq!(ctrl.package, "obuntu-hello");
    assert_eq!(ctrl.version, "1.2.3");
    assert!(ctrl.description.contains("Multi-line desc"));

    assert!(is_elf_binary(b"\x7fELF\x02\x01\x01\x00"));
    assert!(!is_elf_binary(b"#!/usr/bin/env python3\nprint(1)\n"));
    assert_eq!(
        detect_shebang_interpreter(b"#!/usr/bin/env python3\nprint(1)\n").as_deref(),
        Some("python3")
    );
    assert_eq!(
        detect_shebang_interpreter(b"#!/bin/sh\necho hi\n").as_deref(),
        Some("sh")
    );

    assert!(lookup_ubuntu_pkg("ripgrep").is_some());
    assert!(lookup_ubuntu_pkg("busybox").is_some());
    assert!(NATIVE_LINUX_SHIMS.len() >= 30);

    let tmp = std::env::temp_dir().join(format!("obuntu-dpkg-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let mut db = BTreeMap::new();
    db.insert(
        ctrl.package.clone(),
        InstalledDeb {
            control: ctrl.clone(),
            installed_files: vec!["usr/bin/obuntu-hello".into()],
            shims: vec!["obuntu-hello.cmd".into()],
            elf_binaries: Vec::new(),
        },
    );
    save_dpkg_db(&tmp, &db).unwrap();
    let back = load_dpkg_db(&tmp);
    assert_eq!(back.get("obuntu-hello").unwrap().control.version, "1.2.3");
    assert!(tmp.join("var/lib/dpkg/status").is_file());
    let _ = std::fs::remove_dir_all(&tmp);
}
