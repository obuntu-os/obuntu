//! Obuntu Browser Picker & Edge/IE replacement catalog for Windows.
//!
//! Lets the user select their preferred lightweight/privacy browser (Zen, Brave,
//! Firefox, LibreWolf, Vivaldi, Ungoogled Chromium, or Chrome) and records it in
//! `%LOCALAPPDATA%\Obuntu\current\browser.json` so the Obuntu dock, `Alt+B`,
//! and `obuntu-win open <url>` launch it directly — enabling safe removal of
//! Microsoft Edge & legacy Internet Explorer once an alternative is confirmed.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize)]
pub struct BrowserSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub winget_id: &'static str,
    pub description: &'static str,
    /// Candidate executable paths relative to `%ProgramFiles%`, `%ProgramFiles(x86)%`, or `%LOCALAPPDATA%`.
    pub rel_paths: &'static [&'static str],
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ActiveBrowser {
    pub id: String,
    pub name: String,
    pub exe_path: String,
}

pub const BROWSER_CATALOG: &[BrowserSpec] = &[
    BrowserSpec {
        id: "zen",
        name: "Zen Browser",
        winget_id: "Zen-Team.Zen-Browser",
        description: "Lightweight, privacy-first Firefox-based browser (Obuntu default)",
        rel_paths: &[r"Zen Browser\zen.exe"],
    },
    BrowserSpec {
        id: "brave",
        name: "Brave Browser",
        winget_id: "Brave.Brave",
        description: "Chromium-based browser with built-in ad & tracker shield",
        rel_paths: &[r"BraveSoftware\Brave-Browser\Application\brave.exe"],
    },
    BrowserSpec {
        id: "firefox",
        name: "Mozilla Firefox",
        winget_id: "Mozilla.Firefox",
        description: "Open-source Gecko browser with strong privacy defaults",
        rel_paths: &[r"Mozilla Firefox\firefox.exe"],
    },
    BrowserSpec {
        id: "librewolf",
        name: "LibreWolf",
        winget_id: "LibreWolf.LibreWolf",
        description: "Hardened, zero-telemetry Firefox fork",
        rel_paths: &[r"LibreWolf\librewolf.exe"],
    },
    BrowserSpec {
        id: "vivaldi",
        name: "Vivaldi",
        winget_id: "Vivaldi.Vivaldi",
        description: "Power-user Chromium browser with tiling & workspaces",
        rel_paths: &[r"Vivaldi\Application\vivaldi.exe"],
    },
    BrowserSpec {
        id: "chromium",
        name: "Ungoogled Chromium",
        winget_id: "eloston.ungoogled-chromium",
        description: "Minimal Chromium with Google integration stripped out",
        rel_paths: &[r"Chromium\Application\chrome.exe"],
    },
    BrowserSpec {
        id: "chrome",
        name: "Google Chrome",
        winget_id: "Google.Chrome",
        description: "Standard Chromium browser",
        rel_paths: &[r"Google\Chrome\Application\chrome.exe"],
    },
];

pub fn find_browser_spec(id: &str) -> Option<&'static BrowserSpec> {
    let needle = id.trim().to_ascii_lowercase();
    BROWSER_CATALOG.iter().find(|b| b.id == needle)
}

/// Checks standard Windows install directories for a browser's executable.
pub fn find_installed_exe(spec: &BrowserSpec) -> Option<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    for env_key in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
        if let Ok(v) = std::env::var(env_key) {
            if !v.is_empty() {
                roots.push(PathBuf::from(v));
            }
        }
    }
    // Also check %LOCALAPPDATA%\Programs for per-user installers
    if let Ok(la) = std::env::var("LOCALAPPDATA") {
        if !la.is_empty() {
            roots.push(PathBuf::from(la).join("Programs"));
        }
    }
    for root in &roots {
        for rel in spec.rel_paths {
            let cand = root.join(rel);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

/// Detects all installed non-Edge browsers from `BROWSER_CATALOG`, in preference order.
pub fn detect_installed_browsers() -> Vec<ActiveBrowser> {
    let mut found = Vec::new();
    for spec in BROWSER_CATALOG {
        if let Some(path) = find_installed_exe(spec) {
            found.push(ActiveBrowser {
                id: spec.id.to_string(),
                name: spec.name.to_string(),
                exe_path: path.display().to_string(),
            });
        }
    }
    found
}

pub fn save_active_browser(state_current_dir: &Path, browser: &ActiveBrowser) -> Result<(), String> {
    std::fs::create_dir_all(state_current_dir)
        .map_err(|e| format!("create {}: {e}", state_current_dir.display()))?;
    let path = state_current_dir.join("browser.json");
    let json = serde_json::to_string_pretty(browser)
        .map_err(|e| format!("serialize browser.json: {e}"))?;
    std::fs::write(&path, json).map_err(|e| format!("write {}: {e}", path.display()))
}

pub fn load_active_browser(state_current_dir: &Path) -> Option<ActiveBrowser> {
    let path = state_current_dir.join("browser.json");
    let raw = std::fs::read_to_string(path).ok()?;
    let b: ActiveBrowser = serde_json::from_str(&raw).ok()?;
    if Path::new(&b.exe_path).is_file() {
        return Some(b);
    }
    // Fallback to auto-detect if path moved
    detect_installed_browsers().into_iter().next()
}

/// Resolves the best available non-Edge browser: saved `browser.json`, else first detected.
pub fn resolve_preferred_browser(state_current_dir: &Path) -> Option<ActiveBrowser> {
    load_active_browser(state_current_dir)
        .or_else(|| detect_installed_browsers().into_iter().next())
}
