//! `obuntu-mac-aot store` — Native Linux Mac App Store & Catalog CLI.

use obuntu_macho::assets::inspect_app_bundle;
use obuntu_macho::cache::BundleCacheWriter;
use obuntu_macho::fat::ArchPreference;
use obuntu_mac_pkg::brew::{
    download_brew_artifact, extract_bundle_icon_png, write_app_desktop_entry_with_category,
    xdg_categories_from_apple,
};
use obuntu_mac_pkg::extract_package;
use obuntu_mac_pkg::store::{
    default_mac_apps_dir, entry_to_json, extract_apple_store_id, featured_apps, installed_to_json,
    json_escape, load_cask_catalog, lookup_mas_by_id, resolve_install_spec, scan_installed_apps,
    search_catalog, search_mas_metadata, CompatTier, StoreEntry, CATEGORIES,
};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

fn store_usage() {
    eprintln!(
        "obuntu-mac-aot store — Linux-Native Mac App Store & Catalog\n\n\
         Usage:\n  \
           obuntu-mac-aot store featured [--category <name>] [--json]\n  \
           obuntu-mac-aot store categories [--json]\n  \
           obuntu-mac-aot store search <query> [--mas] [--limit N] [--refresh] [--json]\n  \
           obuntu-mac-aot store info <token|name|apple-store-url|id> [--mas] [--json]\n  \
           obuntu-mac-aot store install <token|apple-store-url|id> [--arch auto|arm64|x86_64] [--apps-dir <dir>] [--desktop-dir <dir>] [--dry-run]\n  \
           obuntu-mac-aot store installed [--apps-dir <dir>] [--check-updates] [--json]\n  \
           obuntu-mac-aot store update [<token>] [--apps-dir <dir>] [--desktop-dir <dir>] [--dry-run]\n  \
           obuntu-mac-aot store remove <name|bundle-id> [--apps-dir <dir>] [--desktop-dir <dir>]"
    );
}

fn default_desktop_dir() -> PathBuf {
    let base = env::var("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            PathBuf::from(env::var("HOME").unwrap_or_else(|_| "/tmp".into())).join(".local/share")
        });
    base.join("applications")
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    use std::os::unix::fs::symlink;
    let meta = fs::symlink_metadata(src).map_err(|e| format!("{}: {e}", src.display()))?;
    if meta.is_symlink() {
        let target = fs::read_link(src).map_err(|e| e.to_string())?;
        return symlink(target, dst).map_err(|e| e.to_string());
    }
    if meta.is_dir() {
        fs::create_dir_all(dst).map_err(|e| format!("{}: {e}", dst.display()))?;
        for entry in fs::read_dir(src).map_err(|e| e.to_string())?.flatten() {
            copy_dir_recursive(&entry.path(), &dst.join(entry.file_name()))?;
        }
    } else {
        fs::copy(src, dst).map_err(|e| format!("{} -> {}: {e}", src.display(), dst.display()))?;
    }
    Ok(())
}

fn move_bundle(src: &Path, dst: &Path) -> Result<(), String> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let backup = dst.with_extension("app.old");
    let _ = fs::remove_dir_all(&backup);
    let had_existing = dst.exists();
    if had_existing {
        fs::rename(dst, &backup).map_err(|e| format!("backup existing {}: {e}", dst.display()))?;
    }
    let moved = fs::rename(src, dst).or_else(|_| copy_dir_recursive(src, dst));
    if let Err(e) = moved {
        if had_existing {
            let _ = fs::rename(&backup, dst);
        }
        return Err(e);
    }
    let _ = fs::remove_dir_all(&backup);
    Ok(())
}

fn print_entries_table(entries: &[StoreEntry]) {
    if entries.is_empty() {
        println!("No matching macOS apps found.");
        return;
    }
    println!(
        "{:<24} {:<24} {:<14} {:<14} {}",
        "TOKEN", "NAME", "VERSION", "STATUS", "DESCRIPTION"
    );
    println!("{}", "-".repeat(104));
    for e in entries {
        let rating = match (e.rating, e.rating_count) {
            (Some(r), Some(n)) if n > 0 => format!(" [{r:.1}★/{n}]"),
            _ => String::new(),
        };
        let desc = if e.description.len() > 54 {
            format!("{}…", e.description.chars().take(53).collect::<String>())
        } else {
            e.description.clone()
        };
        println!(
            "{:<24} {:<24} {:<14} {:<14} {}{}",
            e.token.chars().take(23).collect::<String>(),
            e.name.chars().take(23).collect::<String>(),
            e.version.chars().take(13).collect::<String>(),
            e.tier.as_str(),
            desc,
            rating
        );
    }
}

pub fn cmd_store(args: &[String], cache_dir: &Path, parse_arch: fn(&str) -> ArchPreference) -> Result<(), String> {
    let Some(sub) = args.first().map(String::as_str) else {
        store_usage();
        return Ok(());
    };
    let rest = &args[1..];
    match sub {
        "-h" | "--help" | "help" => {
            store_usage();
            Ok(())
        }
        "categories" => {
            let as_json = rest.iter().any(|a| a == "--json");
            if as_json {
                let items = CATEGORIES.iter().map(|c| json_escape(c)).collect::<Vec<_>>().join(",");
                println!("[{items}]");
            } else {
                for cat in CATEGORIES {
                    let count = featured_apps(Some(cat)).len();
                    println!("{cat:<18} ({count} verified)");
                }
            }
            Ok(())
        }
        "featured" => {
            let mut category: Option<&str> = None;
            let mut as_json = false;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--category" if i + 1 < rest.len() => {
                        category = Some(rest[i + 1].as_str());
                        i += 2;
                    }
                    "--json" => {
                        as_json = true;
                        i += 1;
                    }
                    _ => i += 1,
                }
            }
            let entries = featured_apps(category);
            if as_json {
                let body = entries.iter().map(entry_to_json).collect::<Vec<_>>().join(",");
                println!("[{body}]");
            } else {
                print_entries_table(&entries);
            }
            Ok(())
        }
        "search" => {
            let mut query_parts = Vec::new();
            let mut include_mas = false;
            let mut refresh = false;
            let mut as_json = false;
            let mut limit = 25usize;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--mas" | "--apple-store" => {
                        include_mas = true;
                        i += 1;
                    }
                    "--refresh" => {
                        refresh = true;
                        i += 1;
                    }
                    "--json" => {
                        as_json = true;
                        i += 1;
                    }
                    "--limit" if i + 1 < rest.len() => {
                        limit = rest[i + 1].parse().unwrap_or(25).clamp(1, 100);
                        i += 2;
                    }
                    other if !other.starts_with("--") => {
                        query_parts.push(other);
                        i += 1;
                    }
                    _ => i += 1,
                }
            }
            let query = query_parts.join(" ");
            if query.is_empty() {
                return Err("store search requires <query>".into());
            }
            let casks = load_cask_catalog(cache_dir, refresh).unwrap_or_default();
            let mas = if include_mas {
                search_mas_metadata(&query, limit.min(20)).unwrap_or_default()
            } else {
                Vec::new()
            };
            let results = search_catalog(&query, &casks, &mas, limit);
            if as_json {
                let body = results.iter().map(entry_to_json).collect::<Vec<_>>().join(",");
                println!("[{body}]");
            } else {
                print_entries_table(&results);
                if !include_mas {
                    eprintln!("\nTip: pass --mas to include live Apple Mac App Store ratings & listings.");
                }
            }
            Ok(())
        }
        "info" => {
            let target = rest.first().ok_or("store info requires <token|name|apple-store-url|id>")?;
            let as_json = rest.iter().any(|a| a == "--json");
            let include_mas = rest.iter().any(|a| a == "--mas" || a == "--apple-store")
                || extract_apple_store_id(target).is_some();
            let casks = load_cask_catalog(cache_dir, false).unwrap_or_default();
            let mas = if let Some(id) = extract_apple_store_id(target) {
                lookup_mas_by_id(id).ok().flatten().into_iter().collect()
            } else if include_mas {
                search_mas_metadata(target, 5).unwrap_or_default()
            } else {
                Vec::new()
            };
            let entry = if let Some(hit) = search_catalog(target, &casks, &mas, 5).into_iter().next() {
                hit
            } else {
                let (e, _) = resolve_install_spec(target, false, cache_dir)?;
                e
            };
            if as_json {
                println!("{}", entry_to_json(&entry));
            } else {
                println!("Name:        {}", entry.name);
                println!("Token:       {}", entry.token);
                println!("Version:     {}", entry.version);
                println!("Status:      {}", entry.tier.as_str());
                println!("Category:    {}", entry.category);
                if let Some(bid) = &entry.bundle_id {
                    println!("Bundle ID:   {bid}");
                }
                if !entry.description.is_empty() {
                    println!("Description: {}", entry.description);
                }
                if !entry.homepage.is_empty() {
                    println!("Homepage:    {}", entry.homepage);
                }
                if let Some(seller) = &entry.seller {
                    println!("Developer:   {seller}");
                }
                if let Some(price) = &entry.price {
                    println!("Price:       {price}");
                }
                if let (Some(r), Some(n)) = (entry.rating, entry.rating_count) {
                    if n > 0 {
                        println!("App Store:   {r:.2} / 5.0 ({n} ratings)");
                    }
                }
                if let Some(url) = &entry.app_store_url {
                    println!("Store URL:   {url}");
                }
                if let Some(url) = &entry.download_url {
                    println!("Installer:   {url}");
                }
                if let Some(sha) = &entry.sha256 {
                    println!("SHA-256:     {sha}");
                }
                if entry.tier == CompatTier::AppStoreOnly {
                    println!("Note:        Distributed only via Apple's encrypted Mac App Store (no direct vendor installer found).");
                } else {
                    println!("\nInstall with: obuntu-mac-aot store install {}", entry.token);
                }
            }
            Ok(())
        }
        "install" => {
            let target = rest.first().ok_or("store install requires <token|apple-store-url|id>")?;
            let mut pref = ArchPreference::Auto;
            let mut apps_dir = default_mac_apps_dir();
            let mut desktop_dir = Some(default_desktop_dir());
            let mut dry_run = false;
            let mut i = 1;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--arch" if i + 1 < rest.len() => {
                        pref = parse_arch(&rest[i + 1]);
                        i += 2;
                    }
                    "--apps-dir" if i + 1 < rest.len() => {
                        apps_dir = PathBuf::from(&rest[i + 1]);
                        i += 2;
                    }
                    "--desktop-dir" if i + 1 < rest.len() => {
                        desktop_dir = Some(PathBuf::from(&rest[i + 1]));
                        i += 2;
                    }
                    "--no-desktop" => {
                        desktop_dir = None;
                        i += 1;
                    }
                    "--dry-run" => {
                        dry_run = true;
                        i += 1;
                    }
                    _ => i += 1,
                }
            }
            install_store_app(target, pref, cache_dir, &apps_dir, desktop_dir.as_deref(), dry_run)
        }
        "installed" | "list" => {
            let mut apps_dir = default_mac_apps_dir();
            let mut check_updates = false;
            let mut as_json = false;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--apps-dir" if i + 1 < rest.len() => {
                        apps_dir = PathBuf::from(&rest[i + 1]);
                        i += 2;
                    }
                    "--check-updates" | "--updates" => {
                        check_updates = true;
                        i += 1;
                    }
                    "--json" => {
                        as_json = true;
                        i += 1;
                    }
                    _ => i += 1,
                }
            }
            let casks = if check_updates {
                load_cask_catalog(cache_dir, false).ok()
            } else {
                None
            };
            let apps = scan_installed_apps(&apps_dir, casks.as_deref());
            if as_json {
                let body = apps.iter().map(installed_to_json).collect::<Vec<_>>().join(",");
                println!("[{body}]");
            } else if apps.is_empty() {
                println!("No Mac apps installed in {}.", apps_dir.display());
            } else {
                println!(
                    "{:<26} {:<32} {:<14} {:<16} {}",
                    "NAME", "BUNDLE ID", "VERSION", "ARCH", "STATUS"
                );
                println!("{}", "-".repeat(104));
                for a in &apps {
                    let status = if a.update_available {
                        format!("update -> {}", a.available_version.as_deref().unwrap_or("newer"))
                    } else if check_updates {
                        "up to date".into()
                    } else {
                        a.matched_token.clone().unwrap_or_else(|| "installed".into())
                    };
                    println!(
                        "{:<26} {:<32} {:<14} {:<16} {}",
                        a.name.chars().take(25).collect::<String>(),
                        a.bundle_id.chars().take(31).collect::<String>(),
                        a.version.chars().take(13).collect::<String>(),
                        a.architectures.join(","),
                        status
                    );
                }
            }
            Ok(())
        }
        "update" => {
            let mut target_filter: Option<&str> = None;
            let mut apps_dir = default_mac_apps_dir();
            let mut desktop_dir = Some(default_desktop_dir());
            let mut dry_run = false;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--apps-dir" if i + 1 < rest.len() => {
                        apps_dir = PathBuf::from(&rest[i + 1]);
                        i += 2;
                    }
                    "--desktop-dir" if i + 1 < rest.len() => {
                        desktop_dir = Some(PathBuf::from(&rest[i + 1]));
                        i += 2;
                    }
                    "--dry-run" => {
                        dry_run = true;
                        i += 1;
                    }
                    other if !other.starts_with("--") && target_filter.is_none() => {
                        target_filter = Some(other);
                        i += 1;
                    }
                    _ => i += 1,
                }
            }
            let casks = load_cask_catalog(cache_dir, true)?;
            let installed = scan_installed_apps(&apps_dir, Some(&casks));
            let mut updated = 0usize;
            for app in installed {
                if !app.update_available {
                    continue;
                }
                let Some(tok) = app.matched_token.as_deref() else { continue };
                if let Some(f) = target_filter {
                    if !tok.eq_ignore_ascii_case(f) && !app.name.eq_ignore_ascii_case(f) {
                        continue;
                    }
                }
                println!(
                    "Updating {} ({} -> {})...",
                    app.name,
                    app.version,
                    app.available_version.as_deref().unwrap_or("latest")
                );
                install_store_app(tok, ArchPreference::Auto, cache_dir, &apps_dir, desktop_dir.as_deref(), dry_run)?;
                updated += 1;
            }
            if updated == 0 {
                println!("All installed Mac apps are up to date.");
            }
            Ok(())
        }
        "remove" | "uninstall" => {
            let target = rest.first().ok_or("store remove requires <name|bundle-id>")?;
            let mut apps_dir = default_mac_apps_dir();
            let mut desktop_dir = default_desktop_dir();
            let mut i = 1;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--apps-dir" if i + 1 < rest.len() => {
                        apps_dir = PathBuf::from(&rest[i + 1]);
                        i += 2;
                    }
                    "--desktop-dir" if i + 1 < rest.len() => {
                        desktop_dir = PathBuf::from(&rest[i + 1]);
                        i += 2;
                    }
                    _ => i += 1,
                }
            }
            let apps = scan_installed_apps(&apps_dir, None);
            let q = target.to_ascii_lowercase();
            let found = apps
                .into_iter()
                .find(|a| {
                    a.name.to_ascii_lowercase() == q
                        || a.bundle_id.to_ascii_lowercase() == q
                        || a.matched_token.as_deref().is_some_and(|t| t.eq_ignore_ascii_case(&q))
                })
                .ok_or_else(|| format!("no installed Mac app matches '{target}' in {}", apps_dir.display()))?;
            fs::remove_dir_all(&found.path).map_err(|e| format!("remove {}: {e}", found.path.display()))?;
            let slug = crate::sanitize_path_component(&found.bundle_id, "unknown.app");
            let desktop = desktop_dir.join(format!("obuntu-mac-aot-{slug}.desktop"));
            let _ = fs::remove_file(&desktop);
            println!("Removed {} ({}). User data in ~/Library was preserved.", found.name, found.bundle_id);
            Ok(())
        }
        other => Err(format!("unknown store subcommand: {other}")),
    }
}

fn install_store_app(
    target: &str,
    pref: ArchPreference,
    cache_dir: &Path,
    apps_dir: &Path,
    desktop_dir: Option<&Path>,
    dry_run: bool,
) -> Result<(), String> {
    let prefer_arm64 = matches!(pref, ArchPreference::Arm64);
    let (entry, spec) = resolve_install_spec(target, prefer_arm64, cache_dir)?;
    println!(
        "Mac App Store -> {} ({}) [{}]",
        entry.name,
        spec.version,
        entry.tier.as_str()
    );
    println!("  Download: {}", spec.download_url);
    if let Some(sha) = &spec.sha256 {
        println!("  SHA-256:  {sha}");
    }
    if dry_run {
        println!("  (dry-run: not downloading or installing)");
        return Ok(());
    }

    let dl_dir = cache_dir.join("store-downloads");
    let artifact = download_brew_artifact(&spec, &dl_dir)?;
    let safe_token = crate::sanitize_path_component(&spec.token, "pkg");
    let staging_guard = crate::StagingGuard(
        cache_dir.join("store-staging").join(format!("{safe_token}-{}", std::process::id())),
    );
    let _ = fs::remove_dir_all(&staging_guard.0);
    let extracted = extract_package(&artifact, &staging_guard.0)?;
    if extracted.discovered_apps.is_empty() {
        return Err(format!(
            "downloaded {} ({}) did not contain a macOS .app bundle",
            artifact.display(),
            extracted.format.as_str()
        ));
    }

    let self_exe = env::current_exe().unwrap_or_else(|_| PathBuf::from("obuntu-mac-aot"));
    let arch_str = match pref {
        ArchPreference::Arm64 => "arm64",
        ArchPreference::X86_64 => "x86_64",
        ArchPreference::Auto => "auto",
    };

    for src_app in &extracted.discovered_apps {
        let app_file_name = src_app
            .file_name()
            .ok_or("invalid .app bundle path")?;
        let dest_app = apps_dir.join(app_file_name);
        move_bundle(src_app, &dest_app)?;
        let insp = inspect_app_bundle(&dest_app).map_err(|e| e.to_string())?;

        // Pre-index Info.plist + nibs + Assets.car + frameworks into zero-copy bundle.omc
        let safe_id = crate::sanitize_path_component(&insp.bundle_id, "unknown.app");
        let app_cache_dir = crate::safe_cache_child(cache_dir, &safe_id, "unknown.app")?;
        fs::create_dir_all(&app_cache_dir).map_err(|e| e.to_string())?;
        let cache_bytes = BundleCacheWriter::from_inspection(&insp).finish();
        fs::write(app_cache_dir.join("bundle.omc"), &cache_bytes).map_err(|e| e.to_string())?;

        println!(
            "Installed {} {} ({}) -> {}",
            insp.bundle_name,
            insp.short_version,
            insp.bundle_id,
            dest_app.display()
        );
        if let Some(ddir) = desktop_dir {
            let ls_cat = insp.plist_strings.get("LSApplicationCategoryType").map(String::as_str);
            let categories = xdg_categories_from_apple(ls_cat, &insp.bundle_id);
            let icon_out = ddir
                .parent()
                .unwrap_or(ddir)
                .join("obuntu/mac-icons")
                .join(format!("{safe_id}.png"));
            let icon = extract_bundle_icon_png(
                &dest_app,
                insp.plist_strings.get("CFBundleIconFile").map(String::as_str),
                &icon_out,
            );
            let desktop = write_app_desktop_entry_with_category(
                ddir,
                &insp.bundle_id,
                &insp.bundle_name,
                &self_exe,
                &dest_app,
                arch_str,
                icon.as_deref(),
                categories,
            )?;
            println!("  Launcher: {}", desktop.display());
        }
    }

    drop(staging_guard);
    Ok(())
}
