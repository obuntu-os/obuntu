//! Canonical Obuntu Linux configuration paths & schemas (`~/.config/obuntu/`,
//! `~/.config/hypr/`, `~/.config/flea/`, `~/.config/quickshell/obuntu/plugins/`).
//!
//! Uses the exact same customization files and JSON/TOML/Hyprland formats on
//! Windows as Obuntu Linux so users can copy or edit `~/.config/obuntu/bar.json`,
//! `dock.json`, `dock-settings.json`, `appearance.json`, `current/shell.json`,
//! `~/.config/hypr/hyprland.conf`, `~/.config/hypr/user.conf`, and
//! `~/.config/flea/{colors,config,keys}.toml` identically on both OSes.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Resolves the user's home directory across Windows (`USERPROFILE`) and Unix (`HOME`).
pub fn user_home_dir() -> PathBuf {
    if let Ok(up) = std::env::var("USERPROFILE") {
        if !up.trim().is_empty() {
            return PathBuf::from(up);
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        if !home.trim().is_empty() {
            return PathBuf::from(home);
        }
    }
    PathBuf::from(".")
}

/// Canonical XDG-style `~/.config` root (`%USERPROFILE%\.config` on Windows,
/// `$XDG_CONFIG_HOME` or `$HOME/.config` on Linux).
pub fn xdg_config_root() -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.trim().is_empty() {
            return PathBuf::from(xdg);
        }
    }
    user_home_dir().join(".config")
}

/// `~/.config/obuntu`
pub fn obuntu_config_dir() -> PathBuf {
    xdg_config_root().join("obuntu")
}

/// `~/.config/obuntu/current`
pub fn obuntu_current_dir() -> PathBuf {
    obuntu_config_dir().join("current")
}

/// `~/.config/hypr`
pub fn hypr_config_dir() -> PathBuf {
    xdg_config_root().join("hypr")
}

/// `~/.config/quickshell/obuntu/plugins`
pub fn quickshell_plugins_dir() -> PathBuf {
    xdg_config_root().join("quickshell").join("obuntu").join("plugins")
}

/// `~/.config/flea`
pub fn flea_config_dir() -> PathBuf {
    xdg_config_root().join("flea")
}

/// Exact schema of Obuntu Linux `~/.config/obuntu/bar.json` (`TopBar.qml`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BarConfig {
    #[serde(default = "default_true")]
    pub visible: bool,
    #[serde(default)]
    pub autohide: bool,
    /// `"24h"` or `"12h"`
    #[serde(default = "default_clock")]
    pub clock: String,
    #[serde(default)]
    pub seconds: bool,
    /// `"long"` (`ddd dd MMM`), `"short"` (`ddd d`), or `"off"`
    #[serde(default = "default_date")]
    pub date: String,
    #[serde(default = "default_true")]
    pub battery_pct: bool,
    #[serde(default)]
    pub world_tz: String,
    #[serde(default)]
    pub world_label: String,
    #[serde(default = "default_true")]
    pub notifications: bool,
}

fn default_true() -> bool {
    true
}
fn default_clock() -> String {
    "24h".into()
}
fn default_date() -> String {
    "long".into()
}

impl Default for BarConfig {
    fn default() -> Self {
        Self {
            visible: true,
            autohide: false,
            clock: default_clock(),
            seconds: false,
            date: default_date(),
            battery_pct: true,
            world_tz: String::new(),
            world_label: String::new(),
            notifications: true,
        }
    }
}

impl BarConfig {
    pub fn load_from(dir: &Path) -> Self {
        let path = dir.join("bar.json");
        if let Ok(raw) = std::fs::read_to_string(&path) {
            if let Ok(cfg) = serde_json::from_str::<Self>(&raw) {
                return cfg;
            }
        }
        Self::default()
    }

    pub fn load() -> Self {
        let cfg_dir = obuntu_config_dir();
        if cfg_dir.join("bar.json").is_file() {
            return Self::load_from(&cfg_dir);
        }
        Self::load_from(&crate::theme::default_state_root())
    }
}

/// Exact schema of Obuntu Linux `~/.config/obuntu/dock-settings.json` (`Dock.qml`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DockSettings {
    /// `"small"` (36px) | `"medium"` (45px) | `"large"` (56px)
    #[serde(default = "default_dock_size")]
    pub size: String,
    /// `"off"` | `"on"` | `"smart"`
    #[serde(default = "default_dock_autohide")]
    pub autohide: String,
    /// `"on"` | `"off"`
    #[serde(default = "default_dock_previews")]
    pub previews: String,
    /// `"obuntu"` | `"spacedock"`
    #[serde(default = "default_dock_style")]
    pub style: String,
}

fn default_dock_size() -> String {
    "small".into()
}
fn default_dock_autohide() -> String {
    "off".into()
}
fn default_dock_previews() -> String {
    "on".into()
}
fn default_dock_style() -> String {
    "obuntu".into()
}

impl Default for DockSettings {
    fn default() -> Self {
        Self {
            size: default_dock_size(),
            autohide: default_dock_autohide(),
            previews: default_dock_previews(),
            style: default_dock_style(),
        }
    }
}

impl DockSettings {
    pub fn load_from(dir: &Path) -> Self {
        let path = dir.join("dock-settings.json");
        if let Ok(raw) = std::fs::read_to_string(&path) {
            if let Ok(cfg) = serde_json::from_str::<Self>(&raw) {
                return cfg;
            }
        }
        Self::default()
    }

    pub fn load() -> Self {
        let cfg_dir = obuntu_config_dir();
        if cfg_dir.join("dock-settings.json").is_file() {
            return Self::load_from(&cfg_dir);
        }
        Self::load_from(&crate::theme::default_state_root())
    }

    /// Exact scale factor `k` from `Dock.qml` (`small=1.0`, `medium=1.25`, `large=1.55`).
    pub fn scale_factor(&self) -> f32 {
        match self.size.trim().to_ascii_lowercase().as_str() {
            "large" => 1.55,
            "medium" => 1.25,
            _ => 1.0,
        }
    }

    pub fn pixel_height(&self) -> i32 {
        (36.0 * self.scale_factor()).ceil() as i32
    }

    pub fn is_hidden_by_file(dir: &Path) -> bool {
        std::fs::read_to_string(dir.join("dock-hidden"))
            .map(|s| s.trim() == "1")
            .unwrap_or(false)
    }

    pub fn is_hidden() -> bool {
        Self::is_hidden_by_file(&obuntu_config_dir())
            || Self::is_hidden_by_file(&crate::theme::default_state_root())
    }
}

/// Exact schema of Obuntu Linux `~/.config/obuntu/dock.json` (`Dock.qml`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DockPin {
    pub name: String,
    #[serde(default)]
    pub hint: String,
    #[serde(default)]
    pub glyph: String,
    #[serde(default)]
    pub cmd: String,
    #[serde(default, rename = "appIds", alias = "app_ids")]
    pub app_ids: Vec<String>,
}

/// Exact 6 canonical Obuntu Linux bottom dock pins from `Dock.qml`.
pub fn default_dock_pins() -> Vec<DockPin> {
    vec![
        DockPin {
            name: "Terminal".into(),
            hint: "Alt+Enter".into(),
            glyph: "terminal".into(),
            cmd: "obuntu-launch terminal".into(),
            app_ids: vec![
                "windowsterminal".into(),
                "wt".into(),
                "powershell".into(),
                "pwsh".into(),
                "ghostty".into(),
                "foot".into(),
            ],
        },
        DockPin {
            name: "Browser".into(),
            hint: "Alt+Shift+W".into(),
            glyph: "browser".into(),
            cmd: "obuntu-launch browser".into(),
            app_ids: vec![
                "zen".into(),
                "brave".into(),
                "firefox".into(),
                "librewolf".into(),
                "vivaldi".into(),
                "chrome".into(),
                "chromium".into(),
            ],
        },
        DockPin {
            name: "Files".into(),
            hint: "Alt+E".into(),
            glyph: "files".into(),
            cmd: "obuntu-launch files".into(),
            app_ids: vec![
                "obuntu-win-files".into(),
                "flea".into(),
                "flea-gui".into(),
                "com.thisisgm.flea".into(),
            ],
        },
        DockPin {
            name: "Monitor".into(),
            hint: "Alt+Shift+P".into(),
            glyph: "monitor".into(),
            cmd: "obuntu-launch monitor".into(),
            app_ids: vec!["obuntu-perf".into(), "btop".into()],
        },
        DockPin {
            name: "AI".into(),
            hint: "Alt+Shift+A".into(),
            glyph: "ai".into(),
            cmd: "obuntu-ai panel".into(),
            app_ids: vec!["obuntu-ai".into(), "dev.obuntu.ai".into()],
        },
        DockPin {
            name: "Setup".into(),
            hint: "Alt+F1".into(),
            glyph: "settings".into(),
            cmd: "obuntu-menu setup".into(),
            app_ids: vec![],
        },
    ]
}

pub fn load_dock_pins() -> Vec<DockPin> {
    for dir in [obuntu_config_dir(), crate::theme::default_state_root()] {
        let p = dir.join("dock.json");
        if let Ok(raw) = std::fs::read_to_string(&p) {
            if let Ok(pins) = serde_json::from_str::<Vec<DockPin>>(&raw) {
                if !pins.is_empty() {
                    return pins;
                }
            }
        }
    }
    default_dock_pins()
}

pub fn save_dock_pins(pins: &[DockPin]) -> Result<PathBuf, String> {
    let dir = obuntu_config_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    let path = dir.join("dock.json");
    let json = serde_json::to_string_pretty(pins).map_err(|e| format!("serialize dock.json: {e}"))?;
    std::fs::write(&path, json).map_err(|e| format!("write {}: {e}", path.display()))?;
    Ok(path)
}

/// Exact schema of Obuntu Linux `~/.config/obuntu/appearance.json` (`Theme.qml`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AppearanceConfig {
    #[serde(default = "default_ui_font")]
    pub ui_font: String,
    #[serde(default = "default_mono_font")]
    pub mono_font: String,
    #[serde(default)]
    pub reduce_motion: bool,
}

fn default_ui_font() -> String {
    "Inter".into()
}
fn default_mono_font() -> String {
    "JetBrains Mono".into()
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            ui_font: default_ui_font(),
            mono_font: default_mono_font(),
            reduce_motion: false,
        }
    }
}

impl AppearanceConfig {
    pub fn load() -> Self {
        for dir in [obuntu_config_dir(), crate::theme::default_state_root()] {
            let p = dir.join("appearance.json");
            if let Ok(raw) = std::fs::read_to_string(&p) {
                if let Ok(cfg) = serde_json::from_str::<Self>(&raw) {
                    return cfg;
                }
            }
        }
        Self::default()
    }
}

/// Seeds starter Obuntu Linux config files under `~/.config/obuntu/` & `~/.config/hypr/`
/// if they don't already exist (never overwrites existing user customizations).
pub fn ensure_default_obuntu_configs() {
    let ob_dir = obuntu_config_dir();
    let _ = std::fs::create_dir_all(ob_dir.join("current"));
    let _ = std::fs::create_dir_all(quickshell_plugins_dir());
    let _ = std::fs::create_dir_all(flea_config_dir().join("plugins"));
    let _ = std::fs::create_dir_all(hypr_config_dir());

    let bar_path = ob_dir.join("bar.json");
    if !bar_path.exists() {
        if let Ok(j) = serde_json::to_string_pretty(&BarConfig::default()) {
            let _ = std::fs::write(bar_path, j);
        }
    }
    let dock_settings_path = ob_dir.join("dock-settings.json");
    if !dock_settings_path.exists() {
        if let Ok(j) = serde_json::to_string_pretty(&DockSettings::default()) {
            let _ = std::fs::write(dock_settings_path, j);
        }
    }
    let dock_path = ob_dir.join("dock.json");
    if !dock_path.exists() {
        if let Ok(j) = serde_json::to_string_pretty(&default_dock_pins()) {
            let _ = std::fs::write(dock_path, j);
        }
    }
    let appearance_path = ob_dir.join("appearance.json");
    if !appearance_path.exists() {
        if let Ok(j) = serde_json::to_string_pretty(&AppearanceConfig::default()) {
            let _ = std::fs::write(appearance_path, j);
        }
    }
}
