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
    assert!(toml.contains("[colors]"));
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
