use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const EMBEDDED_THEMES_JSON: &str = include_str!("../../../../windows/themes/themes.json");

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ThemeColors {
    pub bg: String,
    pub surface: String,
    pub fg: String,
    pub muted: String,
    pub accent: String,
    pub accent2: String,
    pub border: String,
    pub red: String,
    pub green: String,
    pub yellow: String,
    pub cyan: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Theme {
    pub id: String,
    pub name: String,
    pub mode: String,
    pub colors: ThemeColors,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThemeCatalog {
    pub default_theme: String,
    pub count: usize,
    pub themes: BTreeMap<String, Theme>,
}

impl ThemeCatalog {
    pub fn embedded() -> Result<Self, String> {
        serde_json::from_str(EMBEDDED_THEMES_JSON)
            .map_err(|e| format!("invalid embedded themes.json: {e}"))
    }

    pub fn get(&self, id: &str) -> Option<&Theme> {
        self.themes.get(id)
    }

    pub fn default_or_first(&self) -> Option<&Theme> {
        self.themes
            .get(&self.default_theme)
            .or_else(|| self.themes.values().next())
    }

    pub fn list_ids(&self) -> Vec<String> {
        self.themes.keys().cloned().collect()
    }
}

/// Parse `#rrggbb` into `(r, g, b)`.
pub fn parse_hex_rgb(hex: &str) -> Option<(u8, u8, u8)> {
    let h = hex.trim().trim_start_matches('#');
    if h.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&h[0..2], 16).ok()?;
    let g = u8::from_str_radix(&h[2..4], 16).ok()?;
    let b = u8::from_str_radix(&h[4..6], 16).ok()?;
    Some((r, g, b))
}

/// Win32 GDI `COLORREF` (`0x00BBGGRR`) used by `CreateSolidBrush`, `SetTextColor`, and `DWMWA_BORDER_COLOR`.
pub fn hex_to_colorref(hex: &str) -> u32 {
    let (r, g, b) = parse_hex_rgb(hex).unwrap_or((11, 14, 20));
    ((b as u32) << 16) | ((g as u32) << 8) | (r as u32)
}

/// Win32 DWM AccentColor DWORD (`0xAABBGGRR`).
pub fn hex_to_dwm_abgr(hex: &str) -> u32 {
    0xFF00_0000 | hex_to_colorref(hex)
}

/// Relative luminance (0.0..1.0) per WCAG 2.1.
pub fn relative_luminance(hex: &str) -> f64 {
    let (r, g, b) = parse_hex_rgb(hex).unwrap_or((0, 0, 0));
    let lin = |c: u8| {
        let s = c as f64 / 255.0;
        if s <= 0.03928 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
}

/// Returns high-contrast foreground `#ffffff` or `#0b0e14` for text placed on top of `fill_hex`.
pub fn on_color(fill_hex: &str) -> &'static str {
    if relative_luminance(fill_hex) > 0.36 {
        "#0b0e14"
    } else {
        "#ffffff"
    }
}

impl Theme {
    pub fn is_light(&self) -> bool {
        self.mode.eq_ignore_ascii_case("light")
    }

    /// Generates Obuntu's canonical `colors.toml` consumed by Flea / `obuntu-win-files`.
    pub fn to_flea_colors_toml(&self) -> String {
        let c = &self.colors;
        format!(
            "# Synced by Obuntu for Windows ({id})\n\
             [colors]\n\
             bg = \"{bg}\"\n\
             surface = \"{surface}\"\n\
             fg = \"{fg}\"\n\
             muted = \"{muted}\"\n\
             accent = \"{accent}\"\n\
             accent2 = \"{accent2}\"\n\
             border = \"{border}\"\n\
             red = \"{red}\"\n\
             green = \"{green}\"\n\
             yellow = \"{yellow}\"\n\
             cyan = \"{cyan}\"\n",
            id = self.id,
            bg = c.bg,
            surface = c.surface,
            fg = c.fg,
            muted = c.muted,
            accent = c.accent,
            accent2 = c.accent2,
            border = c.border,
            red = c.red,
            green = c.green,
            yellow = c.yellow,
            cyan = c.cyan,
        )
    }

    pub fn write_state_files(&self, state_dir: &Path, flea_dir: Option<&Path>) -> Result<(), String> {
        std::fs::create_dir_all(state_dir)
            .map_err(|e| format!("failed to create {}: {e}", state_dir.display()))?;
        let shell_json = serde_json::to_string_pretty(self)
            .map_err(|e| format!("serialize theme: {e}"))?;
        std::fs::write(state_dir.join("shell.json"), shell_json)
            .map_err(|e| format!("write shell.json: {e}"))?;
        std::fs::write(state_dir.join("theme-id"), format!("{}\n", self.id))
            .map_err(|e| format!("write theme-id: {e}"))?;

        if let Some(fd) = flea_dir {
            std::fs::create_dir_all(fd)
                .map_err(|e| format!("failed to create {}: {e}", fd.display()))?;
            std::fs::write(fd.join("colors.toml"), self.to_flea_colors_toml())
                .map_err(|e| format!("write colors.toml: {e}"))?;
        }
        Ok(())
    }
}

/// Loads the currently active theme from `%LOCALAPPDATA%\Obuntu\current\shell.json`
/// (or falls back to the embedded `obuntu-obsidian` default).
pub fn load_active_theme(state_dir: Option<&Path>) -> Theme {
    if let Some(dir) = state_dir {
        let p = dir.join("shell.json");
        if let Ok(raw) = std::fs::read_to_string(&p) {
            if let Ok(t) = serde_json::from_str::<Theme>(&raw) {
                return t;
            }
        }
    }
    ThemeCatalog::embedded()
        .ok()
        .and_then(|c| c.default_or_first().cloned())
        .expect("embedded obuntu-obsidian theme must exist")
}

/// Default Obuntu Windows state directory (`%LOCALAPPDATA%\Obuntu`).
pub fn default_state_root() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        PathBuf::from(local).join("Obuntu")
    } else if let Ok(home) = std::env::var("HOME") {
        PathBuf::from(home).join(".local/state/obuntu-win")
    } else {
        PathBuf::from(".obuntu-win")
    }
}
