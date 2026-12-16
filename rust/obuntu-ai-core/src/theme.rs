//! The Obuntu palette, read the same way the shell's Theme.qml does:
//! colours from `$XDG_CONFIG_HOME/obuntu/current/shell.json` (`colors`,
//! `appearance`), fonts from `$XDG_CONFIG_HOME/obuntu/appearance.json`
//! (`ui_font`, `mono_font`). Missing or broken files give the dark default.

use std::path::PathBuf;

use serde_json::Value;

/// 0xRRGGBB colours.
#[derive(Debug, Clone, PartialEq)]
pub struct Palette {
    pub bg: u32,
    pub surface: u32,
    pub fg: u32,
    pub muted: u32,
    pub accent: u32,
    pub accent2: u32,
    pub border: u32,
    pub red: u32,
    pub green: u32,
    pub yellow: u32,
    pub cyan: u32,
    pub dark: bool,
    pub font: String,
    pub mono: String,
    pub name: String,
}

impl Default for Palette {
    /// Same defaults as Theme.qml.
    fn default() -> Self {
        Palette {
            bg: 0x0b0e14,
            surface: 0x141a24,
            fg: 0xedf2f7,
            muted: 0x8b98ad,
            accent: 0x3b6dff,
            accent2: 0xc8f560,
            border: 0x263145,
            red: 0xf43f5e,
            green: 0xc8f560,
            yellow: 0xf59e0b,
            cyan: 0x22d3ee,
            dark: true,
            font: "Inter".into(),
            mono: "JetBrains Mono".into(),
            name: "default".into(),
        }
    }
}

pub fn parse_hex(s: &str) -> Option<u32> {
    let h = s.trim().trim_start_matches('#');
    let h = match h.len() {
        3 => h.chars().flat_map(|c| [c, c]).collect::<String>(),
        6 => h.to_string(),
        8 => h[h.len() - 6..].to_string(), // #AARRGGBB (Qt) -> RRGGBB
        _ => return None,
    };
    u32::from_str_radix(&h, 16).ok()
}

pub fn config_dir() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from("/nonexistent"))
        .join("obuntu")
}

fn luminance(c: u32) -> f64 {
    let f = |v: u32| {
        let v = v as f64 / 255.0;
        if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * f((c >> 16) & 0xff) + 0.7152 * f((c >> 8) & 0xff) + 0.0722 * f(c & 0xff)
}

pub fn contrast(a: u32, b: u32) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// Mix a toward b by k (0..1).
pub fn mix(a: u32, b: u32, k: f64) -> u32 {
    let ch = |s: u32| {
        let x = ((a >> s) & 0xff) as f64;
        let y = ((b >> s) & 0xff) as f64;
        ((x + (y - x) * k).round() as u32) & 0xff
    };
    (ch(16) << 16) | (ch(8) << 8) | ch(0)
}

impl Palette {
    /// Apply a shell.json / appearance.json pair (either may be None).
    pub fn from_values(shell: Option<&Value>, appearance: Option<&Value>) -> Self {
        let mut p = Palette::default();
        if let Some(sh) = shell {
            if let Some(c) = sh.get("colors").and_then(Value::as_object) {
                let get = |k: &str, d: u32| c.get(k).and_then(Value::as_str).and_then(parse_hex).unwrap_or(d);
                p.bg = get("bg", p.bg);
                p.surface = get("surface", p.surface);
                p.fg = get("fg", p.fg);
                p.muted = get("muted", p.muted);
                p.accent = get("accent", p.accent);
                p.accent2 = get("accent2", p.accent2);
                p.border = get("border", p.border);
                p.red = get("red", p.red);
                p.green = get("green", p.green);
                p.yellow = get("yellow", p.yellow);
                p.cyan = get("cyan", p.cyan);
            }
            if let Some(a) = sh.get("appearance").and_then(Value::as_str) {
                p.dark = a != "light";
            }
            if let Some(n) = sh.get("name").and_then(Value::as_str) {
                p.name = n.to_string();
            }
        }
        if let Some(ap) = appearance {
            if let Some(f) = ap.get("ui_font").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                p.font = f.to_string();
            }
            if let Some(f) = ap.get("mono_font").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                p.mono = f.to_string();
            }
        }
        // Same rule as Theme.qml's readable(): keep muted text at >= 4.5:1.
        if contrast(p.muted, p.bg) < 4.5 {
            let mut k = 0.05;
            while k <= 1.0001 {
                let c = mix(p.muted, p.fg, k);
                p.muted = c;
                if contrast(c, p.bg) >= 4.5 {
                    break;
                }
                k += 0.05;
            }
        }
        p
    }

    pub fn load() -> Self {
        let dir = config_dir();
        let read = |name: &str| -> Option<Value> {
            let s = std::fs::read_to_string(dir.join(name)).ok()?;
            serde_json::from_str(&s).ok()
        };
        Palette::from_values(read("current/shell.json").as_ref(), read("appearance.json").as_ref())
    }
}
