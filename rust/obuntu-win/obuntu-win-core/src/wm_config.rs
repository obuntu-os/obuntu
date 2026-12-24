//! Hyprland-parity user configuration (`%LOCALAPPDATA%\Obuntu\current\wm.json`)
//! for `obuntu-win-wm.exe`: gaps, master split ratio, default layout, floating
//! window rules, and workspace assignment rules. Reloaded live via `Alt+Shift+R`.

use crate::layout::{LayoutConfig, LayoutMode, DEFAULT_GAPS_IN, DEFAULT_TOP_BAR_HEIGHT};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WmUserConfig {
    #[serde(default = "default_gap")]
    pub gap_px: i32,
    #[serde(default = "default_gap")]
    pub outer_gap_px: i32,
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
}

fn default_gap() -> i32 {
    DEFAULT_GAPS_IN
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
    ]
}

impl Default for WmUserConfig {
    fn default() -> Self {
        Self {
            gap_px: default_gap(),
            outer_gap_px: default_gap(),
            top_bar_height: default_top_bar(),
            bottom_dock_height: default_bottom_dock(),
            master_ratio_pct: default_master_pct(),
            default_layout: default_layout_name(),
            floating_rules: default_floating_rules(),
            workspace_rules: BTreeMap::new(),
        }
    }
}

impl WmUserConfig {
    pub fn load_or_create(state_current_dir: &Path) -> Self {
        let path = state_current_dir.join("wm.json");
        if let Ok(raw) = std::fs::read_to_string(&path) {
            if let Ok(cfg) = serde_json::from_str::<Self>(&raw) {
                return cfg;
            }
        }
        let def = Self::default();
        let _ = std::fs::create_dir_all(state_current_dir);
        if let Ok(json) = serde_json::to_string_pretty(&def) {
            let _ = std::fs::write(&path, json);
        }
        def
    }

    pub fn to_layout_config(&self) -> LayoutConfig {
        LayoutConfig {
            gaps_in: self.gap_px.clamp(0, 48),
            gaps_out: self.outer_gap_px.clamp(0, 48),
            master_ratio_pct: self.master_ratio_pct.clamp(25, 80),
            top_bar_height: self.top_bar_height.clamp(20, 48),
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
