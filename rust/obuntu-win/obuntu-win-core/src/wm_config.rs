//! Hyprland-parity user configuration for `obuntu-win-wm.exe`.
//!
//! Reads the EXACT same Hyprland customization files as Obuntu Linux:
//!   - `~/.config/hypr/hyprland.conf` (and `source = ...` includes)
//!   - `~/.config/hypr/windowrules.conf`
//!   - `~/.config/hypr/bindings.conf`
//!   - `~/.config/obuntu/window-layout.conf`
//!   - `~/.config/hypr/user.conf` (user overrides always win)
//! Falls back to legacy `%LOCALAPPDATA%\Obuntu\current\wm.json` if present.
//! Reloaded live via `Alt+Shift+R`.

use crate::layout::{LayoutConfig, LayoutMode, DEFAULT_GAPS_IN, DEFAULT_GAPS_OUT, DEFAULT_TOP_BAR_HEIGHT};
use crate::obuntu_config::{hypr_config_dir, obuntu_config_dir, user_home_dir};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

/// Parsed Hyprland `bind = MOD, KEY, dispatcher, arg` entry.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HyprBind {
    pub mods: String,
    pub key: String,
    pub dispatcher: String,
    pub arg: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WmUserConfig {
    #[serde(default = "default_gap_in")]
    pub gap_px: i32,
    #[serde(default = "default_gap_out")]
    pub outer_gap_px: i32,
    #[serde(default = "default_border_size")]
    pub border_size: i32,
    #[serde(default = "default_rounding")]
    pub rounding: i32,
    #[serde(default = "default_top_bar")]
    pub top_bar_height: i32,
    #[serde(default = "default_bottom_dock")]
    pub bottom_dock_height: i32,
    #[serde(default = "default_master_pct")]
    pub master_ratio_pct: i32,
    #[serde(default = "default_layout_name")]
    pub default_layout: String,
    #[serde(default = "default_floating_rules")]
    pub floating_rules: Vec<String>,
    #[serde(default)]
    pub workspace_rules: BTreeMap<String, u8>,
    #[serde(default)]
    pub custom_binds: Vec<HyprBind>,
}

fn default_gap_in() -> i32 {
    DEFAULT_GAPS_IN
}
fn default_gap_out() -> i32 {
    DEFAULT_GAPS_OUT
}
fn default_border_size() -> i32 {
    2
}
fn default_rounding() -> i32 {
    8
}
fn default_top_bar() -> i32 {
    DEFAULT_TOP_BAR_HEIGHT
}
fn default_bottom_dock() -> i32 {
    36
}
fn default_master_pct() -> i32 {
    55
}
fn default_layout_name() -> String {
    "dwindle".into()
}
fn default_floating_rules() -> Vec<String> {
    vec![
        "Obuntu".into(),
        "Properties".into(),
        "Dialog".into(),
        "Run".into(),
        "1Password".into(),
        "Bitwarden".into(),
        "KeePass".into(),
        "Picture-in-Picture".into(),
    ]
}

impl Default for WmUserConfig {
    fn default() -> Self {
        Self {
            gap_px: default_gap_in(),
            outer_gap_px: default_gap_out(),
            border_size: default_border_size(),
            rounding: default_rounding(),
            top_bar_height: default_top_bar(),
            bottom_dock_height: default_bottom_dock(),
            master_ratio_pct: default_master_pct(),
            default_layout: default_layout_name(),
            floating_rules: default_floating_rules(),
            workspace_rules: BTreeMap::new(),
            custom_binds: Vec::new(),
        }
    }
}

fn expand_tilde(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("~/").or_else(|| trimmed.strip_prefix("~\\")) {
        return user_home_dir().join(rest);
    }
    PathBuf::from(trimmed)
}

fn clean_regex_pattern(raw: &str) -> String {
    let s = raw.trim().trim_start_matches('^').trim_end_matches('$');
    let s = s.trim_start_matches('(').trim_end_matches(')');
    s.replace("\\.", ".").replace(".*", "")
}

/// Starter `~/.config/hypr/hyprland.conf` mirroring Obuntu Linux's canonical file.
pub const DEFAULT_HYPRLAND_CONF: &str = "\
# Obuntu Hyprland Configuration (shared syntax with Obuntu Linux)
# Put your personal overrides in ~/.config/hypr/user.conf

source = ~/.config/obuntu/current/hyprland.conf

general {
    gaps_in = 4
    gaps_out = 8
    border_size = 2
    layout = dwindle
}

decoration {
    rounding = 8
    active_opacity = 1.0
    inactive_opacity = 1.0
}

master {
    mfact = 0.55
}

source = ~/.config/obuntu/window-layout.conf
source = ~/.config/hypr/windowrules.conf
source = ~/.config/hypr/bindings.conf
source = ~/.config/hypr/user.conf
";

pub const DEFAULT_HYPR_USER_CONF: &str = "\
# Obuntu User Hyprland Overrides (preserved across updates; press Alt+Shift+R to reload live)
# Examples:
# general {
#     gaps_in = 6
#     gaps_out = 10
#     layout = master
# }
# windowrule {
#     name = float-calc
#     match:title = Calculator
#     float = yes
# }
";

/// Parses Hyprland `.conf` syntax (including `source = ...`, `general { ... }`,
/// `decoration { ... }`, `master { ... }`, Hyprland 0.53 `windowrule { ... }`,
/// legacy `windowrulev2 = ...`, and `bind = ...`) directly into `WmUserConfig`.
pub fn parse_hyprland_conf_str(cfg: &mut WmUserConfig, raw: &str, visited: &mut HashSet<PathBuf>) {
    let mut section_stack: Vec<String> = Vec::new();
    let mut pending_rule_match: Option<String> = None;
    let mut pending_rule_float = false;
    let mut pending_rule_ws: Option<u8> = None;

    for raw_line in raw.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if line.ends_with('{') {
            let name = line.trim_end_matches('{').trim().to_ascii_lowercase();
            if name == "windowrule" {
                pending_rule_match = None;
                pending_rule_float = false;
                pending_rule_ws = None;
            }
            section_stack.push(name);
            continue;
        }
        if line == "}" {
            if let Some(sec) = section_stack.pop() {
                if sec == "windowrule" {
                    if let Some(pat) = pending_rule_match.take() {
                        for part in pat.split('|') {
                            let cleaned = clean_regex_pattern(part);
                            if cleaned.is_empty() || cleaned == "." {
                                continue;
                            }
                            if pending_rule_float && !cfg.floating_rules.iter().any(|r| r.eq_ignore_ascii_case(&cleaned)) {
                                cfg.floating_rules.push(cleaned.clone());
                            }
                            if let Some(ws) = pending_rule_ws {
                                cfg.workspace_rules.insert(cleaned, ws);
                            }
                        }
                    }
                    pending_rule_float = false;
                    pending_rule_ws = None;
                }
            }
            continue;
        }

        let Some((k_raw, v_raw)) = line.split_once('=') else {
            continue;
        };
        let key = k_raw.trim().to_ascii_lowercase();
        let val = v_raw.trim();
        let cur_sec = section_stack.last().map(|s| s.as_str()).unwrap_or("");

        match (cur_sec, key.as_str()) {
            ("", "source") => {
                let p = expand_tilde(val);
                if p.is_file() && visited.insert(p.clone()) {
                    if let Ok(sub) = std::fs::read_to_string(&p) {
                        parse_hyprland_conf_str(cfg, &sub, visited);
                    }
                }
            }
            ("general", "gaps_in") => {
                if let Ok(n) = val.parse::<i32>() {
                    cfg.gap_px = n.clamp(0, 48);
                }
            }
            ("general", "gaps_out") => {
                if let Ok(n) = val.parse::<i32>() {
                    cfg.outer_gap_px = n.clamp(0, 48);
                }
            }
            ("general", "border_size") => {
                if let Ok(n) = val.parse::<i32>() {
                    cfg.border_size = n.clamp(0, 8);
                }
            }
            ("general", "layout") => {
                cfg.default_layout = val.to_ascii_lowercase();
            }
            ("decoration", "rounding") => {
                if let Ok(n) = val.parse::<i32>() {
                    cfg.rounding = n.clamp(0, 24);
                }
            }
            ("master", "mfact") => {
                if let Ok(f) = val.parse::<f32>() {
                    cfg.master_ratio_pct = (f * 100.0).round() as i32;
                }
            }
            ("windowrule", "match:class" | "match:title") => {
                pending_rule_match = Some(val.to_string());
            }
            ("windowrule", "float") => {
                pending_rule_float = matches!(val.to_ascii_lowercase().as_str(), "yes" | "true" | "1" | "on");
            }
            ("windowrule", "workspace") => {
                if let Some(first) = val.split_whitespace().next() {
                    if let Ok(ws) = first.parse::<u8>() {
                        if (1..=9).contains(&ws) {
                            pending_rule_ws = Some(ws);
                        }
                    }
                }
            }
            ("", "windowrulev2") => {
                // Legacy format: `windowrulev2 = float, class:^(foo)$` or `workspace 2, title:foo`
                let mut parts = val.splitn(2, ',');
                let action = parts.next().unwrap_or("").trim().to_ascii_lowercase();
                let matcher = parts.next().unwrap_or("").trim();
                let pat = matcher
                    .split_once(':')
                    .map(|(_, p)| clean_regex_pattern(p))
                    .unwrap_or_default();
                if !pat.is_empty() {
                    if action == "float" && !cfg.floating_rules.iter().any(|r| r.eq_ignore_ascii_case(&pat)) {
                        cfg.floating_rules.push(pat);
                    } else if let Some(ws_str) = action.strip_prefix("workspace ") {
                        if let Ok(ws) = ws_str.trim().parse::<u8>() {
                            if (1..=9).contains(&ws) {
                                cfg.workspace_rules.insert(pat, ws);
                            }
                        }
                    }
                }
            }
            ("", "bind" | "binde" | "bindl") => {
                let parts: Vec<&str> = val.splitn(4, ',').map(|s| s.trim()).collect();
                if parts.len() >= 3 {
                    cfg.custom_binds.push(HyprBind {
                        mods: parts[0].to_string(),
                        key: parts[1].to_string(),
                        dispatcher: parts[2].to_string(),
                        arg: parts.get(3).copied().unwrap_or("").to_string(),
                    });
                }
            }
            _ => {}
        }
    }
}

/// Ensures `~/.config/hypr/hyprland.conf` and `~/.config/hypr/user.conf` exist
/// (never overwrites existing user customizations).
pub fn ensure_default_hypr_configs() {
    let dir = hypr_config_dir();
    let _ = std::fs::create_dir_all(&dir);
    let main_conf = dir.join("hyprland.conf");
    if !main_conf.exists() {
        let _ = std::fs::write(&main_conf, DEFAULT_HYPRLAND_CONF);
    }
    let user_conf = dir.join("user.conf");
    if !user_conf.exists() {
        let _ = std::fs::write(&user_conf, DEFAULT_HYPR_USER_CONF);
    }
}

impl WmUserConfig {
    /// Loads Hyprland configs (`~/.config/hypr/hyprland.conf` + sourced `user.conf` /
    /// `windowrules.conf` / `bindings.conf` / `~/.config/obuntu/window-layout.conf`)
    /// layered over optional `%LOCALAPPDATA%\Obuntu\current\wm.json`.
    pub fn load_or_create(state_current_dir: &Path) -> Self {
        ensure_default_hypr_configs();

        let mut cfg = Self::default();
        // 1. Optional legacy wm.json base
        let json_path = state_current_dir.join("wm.json");
        if let Ok(raw) = std::fs::read_to_string(&json_path) {
            if let Ok(parsed) = serde_json::from_str::<Self>(&raw) {
                cfg = parsed;
            }
        }

        // 2. Canonical Obuntu Linux Hyprland `.conf` files always take precedence!
        let hypr_dir = hypr_config_dir();
        let mut visited = HashSet::new();
        for p in [
            hypr_dir.join("hyprland.conf"),
            obuntu_config_dir().join("window-layout.conf"),
            hypr_dir.join("windowrules.conf"),
            hypr_dir.join("bindings.conf"),
            hypr_dir.join("user.conf"),
        ] {
            if p.is_file() && visited.insert(p.clone()) {
                if let Ok(raw) = std::fs::read_to_string(&p) {
                    parse_hyprland_conf_str(&mut cfg, &raw, &mut visited);
                }
            }
        }

        // Keep top_bar / bottom_dock in sync with `~/.config/obuntu/bar.json` & `dock-settings.json`
        let bar_cfg = crate::obuntu_config::BarConfig::load();
        cfg.top_bar_height = if bar_cfg.visible && !bar_cfg.autohide {
            DEFAULT_TOP_BAR_HEIGHT
        } else {
            0
        };
        let dock_cfg = crate::obuntu_config::DockSettings::load();
        cfg.bottom_dock_height = if !crate::obuntu_config::DockSettings::is_hidden()
            && dock_cfg.autohide.eq_ignore_ascii_case("off")
        {
            dock_cfg.pixel_height() + 6
        } else {
            0
        };

        cfg
    }

    pub fn to_layout_config(&self) -> LayoutConfig {
        LayoutConfig {
            gaps_in: self.gap_px.clamp(0, 48),
            gaps_out: self.outer_gap_px.clamp(0, 48),
            master_ratio_pct: self.master_ratio_pct.clamp(25, 80),
            top_bar_height: self.top_bar_height.clamp(0, 48),
        }
    }

    pub fn parsed_layout_mode(&self) -> LayoutMode {
        match self.default_layout.trim().to_ascii_lowercase().as_str() {
            "master" => LayoutMode::Master,
            "float" | "floating" => LayoutMode::Floating,
            _ => LayoutMode::Dwindle,
        }
    }

    /// Returns true if a window's title or class matches a configured floating rule.
    pub fn should_float(&self, title: &str, class_name: &str) -> bool {
        let tl = title.to_ascii_lowercase();
        let cl = class_name.to_ascii_lowercase();
        self.floating_rules.iter().any(|rule| {
            let r = rule.trim().to_ascii_lowercase();
            !r.is_empty() && (tl.contains(&r) || cl.contains(&r))
        })
    }

    /// Returns a configured workspace (1..=9) if title or class matches `workspace_rules`.
    pub fn workspace_rule_for(&self, title: &str, class_name: &str) -> Option<u8> {
        let tl = title.to_ascii_lowercase();
        let cl = class_name.to_ascii_lowercase();
        for (pattern, &ws) in &self.workspace_rules {
            let p = pattern.trim().to_ascii_lowercase();
            if !p.is_empty() && (1..=9).contains(&ws) && (tl.contains(&p) || cl.contains(&p)) {
                return Some(ws);
            }
        }
        None
    }
}
