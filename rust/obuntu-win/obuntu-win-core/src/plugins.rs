//! Portable Cross-Platform Obuntu Top Bar & Palette Plugin System.
//!
//! Uses the exact same directory layout (`<state>/plugins/<slug>/plugin.json`) and
//! 1-line JSON stdout contract on both Obuntu Linux and Obuntu for Windows, so
//! plugins written in Python, Rust, Node, PowerShell, Bash, or compiled binaries
//! transfer cleanly between Linux and Windows with zero boilerplate.
//!
//! Safety & Battery Invariants (mirroring `obuntu-make-plugin`):
//! - Polling intervals below 5000 ms are clamped to 5000 ms (unless `0` = click/event-only).
//! - Dropping a `disabled` file in a plugin folder disables it without deleting.
//! - Broken or crashing plugins are isolated and never crash the Top Bar.

use crate::theme::ThemeColors;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const MIN_POLL_INTERVAL_MS: u64 = 5_000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PluginPaletteAction {
    pub title: String,
    #[serde(default)]
    pub subtitle: String,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub command_windows: Option<String>,
    #[serde(default)]
    pub command_linux: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PluginManifest {
    pub id: String,
    pub name: String,
    #[serde(default = "default_slot")]
    pub slot: String,
    #[serde(default = "default_interval")]
    pub interval_ms: u64,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub command_windows: Option<String>,
    #[serde(default)]
    pub command_linux: Option<String>,
    #[serde(default)]
    pub on_click: Option<String>,
    #[serde(default)]
    pub on_click_windows: Option<String>,
    #[serde(default)]
    pub on_click_linux: Option<String>,
    #[serde(default)]
    pub palette_actions: Vec<PluginPaletteAction>,
}

fn default_slot() -> String {
    "right".into()
}

fn default_interval() -> u64 {
    MIN_POLL_INTERVAL_MS
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PluginOutput {
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub tooltip: Option<String>,
    #[serde(default = "default_true")]
    pub visible: bool,
    #[serde(default)]
    pub on_click: Option<String>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize)]
pub struct DiscoveredPlugin {
    pub dir: PathBuf,
    pub enabled: bool,
    pub manifest: PluginManifest,
}

impl PluginManifest {
    /// Clamps non-zero polling intervals to `>= 5000 ms` (battery & D3cold safety).
    pub fn effective_interval_ms(&self) -> u64 {
        if self.interval_ms == 0 {
            0
        } else {
            self.interval_ms.max(MIN_POLL_INTERVAL_MS)
        }
    }

    /// Resolves the best command for the current OS (`windows` vs `linux`).
    pub fn effective_command(&self) -> &str {
        #[cfg(windows)]
        {
            if let Some(ref w) = self.command_windows {
                if !w.trim().is_empty() {
                    return w.as_str();
                }
            }
        }
        #[cfg(not(windows))]
        {
            if let Some(ref l) = self.command_linux {
                if !l.trim().is_empty() {
                    return l.as_str();
                }
            }
        }
        self.command.as_str()
    }

    pub fn effective_on_click(&self) -> Option<&str> {
        #[cfg(windows)]
        {
            if let Some(ref w) = self.on_click_windows {
                if !w.trim().is_empty() {
                    return Some(w.as_str());
                }
            }
        }
        #[cfg(not(windows))]
        {
            if let Some(ref l) = self.on_click_linux {
                if !l.trim().is_empty() {
                    return Some(l.as_str());
                }
            }
        }
        self.on_click.as_deref().filter(|s| !s.trim().is_empty())
    }
}

impl PluginPaletteAction {
    pub fn effective_command(&self) -> &str {
        #[cfg(windows)]
        {
            if let Some(ref w) = self.command_windows {
                if !w.trim().is_empty() {
                    return w.as_str();
                }
            }
        }
        #[cfg(not(windows))]
        {
            if let Some(ref l) = self.command_linux {
                if !l.trim().is_empty() {
                    return l.as_str();
                }
            }
        }
        self.command.as_str()
    }
}

/// Maps a portable Obuntu semantic color token name onto the active 27-theme palette hex.
pub fn resolve_plugin_color<'a>(token: Option<&str>, colors: &'a ThemeColors) -> &'a str {
    match token.unwrap_or("muted").trim().to_ascii_lowercase().as_str() {
        "bg" => &colors.bg,
        "surface" => &colors.surface,
        "fg" => &colors.fg,
        "accent" => &colors.accent,
        "accent2" => &colors.accent2,
        "border" => &colors.border,
        "red" => &colors.red,
        "green" => &colors.green,
        "yellow" => &colors.yellow,
        "cyan" => &colors.cyan,
        _ => &colors.muted,
    }
}

/// Parses either a 1-line JSON `PluginOutput` object or a plain-text line from plugin stdout.
pub fn parse_plugin_stdout(raw: &str) -> PluginOutput {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return PluginOutput {
            text: String::new(),
            color: None,
            tooltip: None,
            visible: false,
            on_click: None,
        };
    }
    let first_line = trimmed.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    if first_line.starts_with('{') {
        if let Ok(parsed) = serde_json::from_str::<PluginOutput>(first_line) {
            return parsed;
        }
    }
    PluginOutput {
        text: first_line.chars().take(48).collect(),
        color: Some("muted".into()),
        tooltip: None,
        visible: true,
        on_click: None,
    }
}

pub fn slugify_plugin_name(name: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in name.trim().to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "custom-plugin".into()
    } else {
        trimmed
    }
}

pub fn default_plugins_dir() -> PathBuf {
    // Canonical Obuntu Linux Quickshell plugin directory (`~/.config/quickshell/obuntu/plugins`)
    crate::obuntu_config::quickshell_plugins_dir()
}

/// All Obuntu plugin directories searched on both Linux and Windows (canonical Quickshell
/// path first, then `~/.config/obuntu/plugins`, then `%LOCALAPPDATA%\Obuntu\plugins`).
pub fn all_plugin_search_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![
        crate::obuntu_config::quickshell_plugins_dir(),
        crate::obuntu_config::obuntu_config_dir().join("plugins"),
        crate::theme::default_state_root().join("plugins"),
    ];
    dirs.dedup();
    dirs
}

/// Parses a pure Linux Quickshell `shell.qml` plugin (created by `obuntu-scaffold plugin`)
/// into a `PluginManifest` when `plugin.json` is absent, extracting `Process { command: [...] }`
/// and `Timer { interval: ... }` so Linux plugins load cleanly on Windows too!
pub fn parse_quickshell_qml_fallback(dir: &Path, raw: &str) -> Option<PluginManifest> {
    let id = dir.file_name()?.to_str()?.to_string();
    let mut interval_ms = MIN_POLL_INTERVAL_MS;
    for line in raw.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("interval:") {
            if let Ok(ms) = rest.trim().trim_end_matches(';').parse::<u64>() {
                interval_ms = ms.max(MIN_POLL_INTERVAL_MS);
            }
        }
    }
    // Look for `command: ["...", "..."]`
    let mut command = String::new();
    if let Some(pos) = raw.find("command:") {
        let after = &raw[pos + "command:".len()..];
        if let (Some(lb), Some(rb)) = (after.find('['), after.find(']')) {
            if rb > lb {
                let items: Vec<String> = after[lb + 1..rb]
                    .split(',')
                    .map(|s| s.trim().trim_matches('"').trim_matches('\'').to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                if !items.is_empty() {
                    command = items.join(" ");
                }
            }
        }
    }
    Some(PluginManifest {
        id: id.clone(),
        name: id,
        slot: "right".into(),
        interval_ms,
        command,
        command_windows: None,
        command_linux: None,
        on_click: None,
        on_click_windows: None,
        on_click_linux: None,
        palette_actions: Vec::new(),
    })
}

/// Discovers all valid `plugin.json` (and Quickshell `shell.qml`) plugins inside `plugins_dir`.
/// Malformed manifests are skipped cleanly so they never crash the shell.
pub fn discover_plugins(plugins_dir: &Path) -> Vec<DiscoveredPlugin> {
    let Ok(rd) = std::fs::read_dir(plugins_dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in rd.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let manifest_path = dir.join("plugin.json");
        let manifest = if let Ok(raw) = std::fs::read_to_string(&manifest_path) {
            serde_json::from_str::<PluginManifest>(&raw).ok()
        } else if let Ok(qml_raw) = std::fs::read_to_string(dir.join("shell.qml")) {
            parse_quickshell_qml_fallback(&dir, &qml_raw)
        } else {
            None
        };
        let Some(manifest) = manifest else {
            continue;
        };
        let enabled = !dir.join("disabled").exists();
        out.push(DiscoveredPlugin {
            dir,
            enabled,
            manifest,
        });
    }
    out.sort_by(|a, b| a.manifest.id.cmp(&b.manifest.id));
    out
}

/// Discovers plugins across all Obuntu search directories (`~/.config/quickshell/obuntu/plugins`,
/// `~/.config/obuntu/plugins`, `%LOCALAPPDATA%\Obuntu\plugins`), deduplicated by `id`.
pub fn discover_all_plugins() -> Vec<DiscoveredPlugin> {
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for dir in all_plugin_search_dirs() {
        for p in discover_plugins(&dir) {
            if seen.insert(p.manifest.id.clone()) {
                out.push(p);
            }
        }
    }
    out.sort_by(|a, b| a.manifest.id.cmp(&b.manifest.id));
    out
}

/// Scaffolds a ready-to-run Obuntu plugin with BOTH `plugin.json` AND Quickshell
/// `shell.qml` so the exact same folder works identically on Obuntu Linux & Windows!
pub fn scaffold_portable_plugin(plugins_dir: &Path, name: &str) -> Result<PathBuf, String> {
    let slug = slugify_plugin_name(name);
    let root = plugins_dir.join(&slug);
    std::fs::create_dir_all(&root).map_err(|e| format!("create {}: {e}", root.display()))?;

    let manifest = PluginManifest {
        id: slug.clone(),
        name: name.trim().to_string(),
        slot: "right".into(),
        interval_ms: 10_000,
        command: "python3 plugin.py".into(),
        command_windows: Some("powershell -NoProfile -ExecutionPolicy Bypass -File plugin.ps1".into()),
        command_linux: Some("sh plugin.sh".into()),
        on_click: None,
        on_click_windows: None,
        on_click_linux: None,
        palette_actions: vec![PluginPaletteAction {
            title: format!("Plugin: {}", name.trim()),
            subtitle: format!("Run portable Obuntu plugin '{slug}'"),
            command: "python3 plugin.py".into(),
            command_windows: Some("powershell -NoProfile -ExecutionPolicy Bypass -File plugin.ps1".into()),
            command_linux: Some("sh plugin.sh".into()),
        }],
    };
    let manifest_json = serde_json::to_string_pretty(&manifest)
        .map_err(|e| format!("serialize plugin.json: {e}"))?;
    std::fs::write(root.join("plugin.json"), manifest_json)
        .map_err(|e| format!("write plugin.json: {e}"))?;

    let shell_qml = format!(
        "import Quickshell\nimport Quickshell.Io\nimport QtQuick\n\n// {slug}: cross-platform Obuntu plugin (Linux Quickshell + Windows native shell)\nScope {{\n    id: root\n    property string label: \"{slug}\"\n    Process {{\n        id: proc\n        command: [\"sh\", \"plugin.sh\"]\n        stdout: StdioCollector {{\n            onStreamFinished: {{\n                try {{ const j = JSON.parse(this.text.trim()); if (j && j.text) root.label = j.text; }} catch (e) {{}}\n            }}\n        }}\n    }}\n    Timer {{ interval: 10000; running: true; repeat: true; triggeredOnStart: true; onTriggered: if (!proc.running) proc.running = true }}\n}}\n"
    );
    std::fs::write(root.join("shell.qml"), shell_qml)
        .map_err(|e| format!("write shell.qml: {e}"))?;

    let py = format!(
        "#!/usr/bin/env python3\nimport json\nprint(json.dumps({{\"text\": \"{slug}\", \"color\": \"cyan\", \"visible\": True}}))\n"
    );
    let ps1 = format!(
        "Set-StrictMode -Version Latest\n@{{ text = '{slug}'; color = 'cyan'; visible = $true }} | ConvertTo-Json -Compress\n"
    );
    let sh = format!(
        "#!/usr/bin/env sh\nprintf '{{\"text\":\"%s\",\"color\":\"cyan\",\"visible\":true}}\\n' '{slug}'\n"
    );
    std::fs::write(root.join("plugin.py"), py).map_err(|e| format!("write plugin.py: {e}"))?;
    std::fs::write(root.join("plugin.ps1"), ps1).map_err(|e| format!("write plugin.ps1: {e}"))?;
    std::fs::write(root.join("plugin.sh"), sh).map_err(|e| format!("write plugin.sh: {e}"))?;

    Ok(root)
}

pub fn set_plugin_enabled(plugins_dir: &Path, id: &str, enabled: bool) -> Result<PathBuf, String> {
    let dir = plugins_dir.join(id);
    if !dir.join("plugin.json").is_file() {
        return Err(format!("plugin '{id}' not found in {}", plugins_dir.display()));
    }
    let marker = dir.join("disabled");
    if enabled {
        if marker.exists() {
            std::fs::remove_file(&marker).map_err(|e| format!("enable '{id}': {e}"))?;
        }
    } else {
        std::fs::write(&marker, b"disabled\n").map_err(|e| format!("disable '{id}': {e}"))?;
    }
    Ok(dir)
}
