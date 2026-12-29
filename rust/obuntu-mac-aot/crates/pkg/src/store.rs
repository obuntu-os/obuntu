//! Native Linux Mac App Store & Catalog engine for Obuntu Mac AOT.
//!
//! Combines three legal, sanctioned sources into one unified macOS app catalog:
//! 1. **Obuntu Verified Catalog**: macOS apps tested and verified natively on `obuntu-mac-aot`.
//! 2. **Homebrew Cask Catalog** (`https://formulae.brew.sh/api/cask.json`, cached locally):
//!    7,000+ macOS desktop apps with official vendor HTTPS `.dmg`/`.pkg`/`.zip` downloads and
//!    OpenSSL 3 SHA-256 verification.
//! 3. **Apple Mac App Store Metadata** (`https://itunes.apple.com/search?entity=macSoftware` and
//!    `https://itunes.apple.com/lookup?id=...`): public App Store ratings, descriptions,
//!    developer info, and bundle IDs, automatically cross-matched to official direct vendor
//!    installers when available (never bypassing FairPlay DRM or Apple access controls).

use crate::brew::{fetch_brew_spec, BrewSpec};
use obuntu_macho::assets::inspect_app_bundle;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

const CASK_INDEX_URL: &str = "https://formulae.brew.sh/api/cask.json";
const CASK_CACHE_TTL: Duration = Duration::from_secs(24 * 3600);

// ---------------------------------------------------------------- Curated Verified Catalog

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompatTier {
    Verified,
    Catalog,
    AppStoreOnly,
}

impl CompatTier {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Verified => "verified",
            Self::Catalog => "catalog",
            Self::AppStoreOnly => "app-store-only",
        }
    }
}

#[derive(Debug, Clone)]
pub struct VerifiedApp {
    pub token: &'static str,
    pub name: &'static str,
    pub bundle_id: &'static str,
    pub category: &'static str,
    pub description: &'static str,
    pub homepage: &'static str,
    pub direct_url: Option<&'static str>,
    pub architectures: &'static str,
}

/// Curated macOS apps tested natively on `obuntu-mac-aot`.
pub const VERIFIED_APPS: &[VerifiedApp] = &[
    VerifiedApp {
        token: "sketch",
        name: "Sketch",
        bundle_id: "com.bohemiancoding.sketch3",
        category: "Design",
        description: "Vector graphics, UI design, and prototyping tool for macOS",
        homepage: "https://www.sketch.com/",
        direct_url: Some("https://download.sketch.com/sketch.zip"),
        architectures: "universal",
    },
    VerifiedApp {
        token: "spotify",
        name: "Spotify",
        bundle_id: "com.spotify.client",
        category: "Media",
        description: "Music and podcast streaming desktop client",
        homepage: "https://www.spotify.com/",
        direct_url: Some("https://download.scdn.co/Spotify.dmg"),
        architectures: "x86_64,arm64",
    },
    VerifiedApp {
        token: "microsoft-teams",
        name: "Microsoft Teams",
        bundle_id: "com.microsoft.teams2",
        category: "Communication",
        description: "Team chat, meetings, and collaboration client",
        homepage: "https://www.microsoft.com/en-us/microsoft-teams/group-chat-software",
        direct_url: Some("https://go.microsoft.com/fwlink/?linkid=2249065"),
        architectures: "universal",
    },
    VerifiedApp {
        token: "chatgpt",
        name: "ChatGPT",
        bundle_id: "com.openai.chat",
        category: "Productivity",
        description: "OpenAI native desktop assistant for macOS",
        homepage: "https://chatgpt.com/",
        direct_url: Some("https://persistent.oaistatic.com/sidekick/public/ChatGPT_Desktop_public_latest.dmg"),
        architectures: "universal",
    },
    VerifiedApp {
        token: "blender",
        name: "Blender",
        bundle_id: "org.blenderfoundation.blender",
        category: "Design",
        description: "Open-source 3D creation suite with Metal/Vulkan viewport",
        homepage: "https://www.blender.org/",
        direct_url: None,
        architectures: "x86_64,arm64",
    },
    VerifiedApp {
        token: "coteditor",
        name: "CotEditor",
        bundle_id: "com.coteditor.CotEditor",
        category: "Developer",
        description: "Lightweight plain-text and code editor written in Swift",
        homepage: "https://coteditor.com/",
        direct_url: None,
        architectures: "universal",
    },
    VerifiedApp {
        token: "transmission",
        name: "Transmission",
        bundle_id: "org.m0k.transmission",
        category: "Utilities",
        description: "Fast, lightweight open-source BitTorrent client",
        homepage: "https://transmissionbt.com/",
        direct_url: None,
        architectures: "universal",
    },
    VerifiedApp {
        token: "handbrake",
        name: "HandBrake",
        bundle_id: "fr.handbrake.HandBrake",
        category: "Media",
        description: "Open-source video transcoder",
        homepage: "https://handbrake.fr/",
        direct_url: None,
        architectures: "universal",
    },
    VerifiedApp {
        token: "keepassxc",
        name: "KeePassXC",
        bundle_id: "org.keepassxc.keepassxc",
        category: "Utilities",
        description: "Cross-platform offline password manager",
        homepage: "https://keepassxc.org/",
        direct_url: None,
        architectures: "x86_64,arm64",
    },
    VerifiedApp {
        token: "db-browser-for-sqlite",
        name: "DB Browser for SQLite",
        bundle_id: "net.sourceforge.sqlitebrowser",
        category: "Developer",
        description: "Visual tool to create, design, and edit SQLite databases",
        homepage: "https://sqlitebrowser.org/",
        direct_url: None,
        architectures: "universal",
    },
    VerifiedApp {
        token: "audacity",
        name: "Audacity",
        bundle_id: "org.audacityteam.audacity",
        category: "Media",
        description: "Multi-track audio editor and recorder",
        homepage: "https://www.audacityteam.org/",
        direct_url: None,
        architectures: "universal",
    },
    VerifiedApp {
        token: "drawio",
        name: "draw.io",
        bundle_id: "com.jgraph.drawio.desktop",
        category: "Productivity",
        description: "Diagramming and flowchart desktop application",
        homepage: "https://www.drawio.com/",
        direct_url: None,
        architectures: "universal",
    },
    VerifiedApp {
        token: "alacritty",
        name: "Alacritty",
        bundle_id: "org.alacritty",
        category: "Developer",
        description: "GPU-accelerated terminal emulator",
        homepage: "https://alacritty.org/",
        direct_url: None,
        architectures: "universal",
    },
    VerifiedApp {
        token: "macvim",
        name: "MacVim",
        bundle_id: "org.vim.MacVim",
        category: "Developer",
        description: "Native macOS GUI for Vim",
        homepage: "https://macvim.org/",
        direct_url: None,
        architectures: "universal",
    },
    VerifiedApp {
        token: "love",
        name: "LÖVE",
        bundle_id: "org.love2d.love",
        category: "Games",
        description: "2D game engine and runner powered by LuaJIT and OpenGL/Metal",
        homepage: "https://love2d.org/",
        direct_url: None,
        architectures: "universal",
    },
    VerifiedApp {
        token: "stats",
        name: "Stats",
        bundle_id: "eu.exelban.Stats",
        category: "Utilities",
        description: "macOS system monitor in the menu bar",
        homepage: "https://github.com/exelban/stats",
        direct_url: None,
        architectures: "universal",
    },
    VerifiedApp {
        token: "maccy",
        name: "Maccy",
        bundle_id: "org.p0deje.Maccy",
        category: "Utilities",
        description: "Lightweight clipboard manager for macOS",
        homepage: "https://maccy.app/",
        direct_url: None,
        architectures: "universal",
    },
    VerifiedApp {
        token: "iina",
        name: "IINA",
        bundle_id: "com.colliderli.iina",
        category: "Media",
        description: "Modern media player for macOS powered by mpv",
        homepage: "https://iina.io/",
        direct_url: None,
        architectures: "universal",
    },
];

pub const CATEGORIES: &[&str] = &[
    "Design",
    "Productivity",
    "Communication",
    "Developer",
    "Media",
    "Utilities",
    "Games",
];

// ---------------------------------------------------------------- Data Models

#[derive(Debug, Clone)]
pub struct StoreEntry {
    pub token: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub homepage: String,
    pub category: String,
    pub bundle_id: Option<String>,
    pub tier: CompatTier,
    pub download_url: Option<String>,
    pub sha256: Option<String>,
    pub app_store_id: Option<u64>,
    pub app_store_url: Option<String>,
    pub rating: Option<f64>,
    pub rating_count: Option<u64>,
    pub seller: Option<String>,
    pub price: Option<String>,
}

#[derive(Debug, Clone)]
pub struct InstalledMacApp {
    pub name: String,
    pub bundle_id: String,
    pub version: String,
    pub path: PathBuf,
    pub architectures: Vec<String>,
    pub matched_token: Option<String>,
    pub available_version: Option<String>,
    pub update_available: bool,
}

#[derive(Debug, Clone)]
pub struct MasMetadata {
    pub track_id: u64,
    pub name: String,
    pub bundle_id: String,
    pub version: String,
    pub seller: String,
    pub genre: String,
    pub description: String,
    pub price: String,
    pub rating: Option<f64>,
    pub rating_count: u64,
    pub store_url: String,
    pub seller_url: Option<String>,
}

// ---------------------------------------------------------------- Minimal RFC-8259 JSON Parser

#[derive(Debug, Clone, PartialEq)]
pub enum JsonVal {
    Null,
    Bool(bool),
    Number(f64),
    Str(String),
    Array(Vec<JsonVal>),
    Object(Vec<(String, JsonVal)>),
}

impl JsonVal {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Number(n) => Some(*n),
            _ => None,
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Number(n) if *n >= 0.0 => Some(*n as u64),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[JsonVal]> {
        match self {
            Self::Array(a) => Some(a.as_slice()),
            _ => None,
        }
    }

    pub fn get(&self, key: &str) -> Option<&JsonVal> {
        match self {
            Self::Object(pairs) => pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
}

pub fn parse_json(input: &str) -> Result<JsonVal, String> {
    let mut p = JsonParser { bytes: input.as_bytes(), pos: 0 };
    let v = p.parse_value()?;
    p.skip_ws();
    Ok(v)
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && matches!(self.bytes[self.pos], b' ' | b'\t' | b'\r' | b'\n') {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn parse_value(&mut self) -> Result<JsonVal, String> {
        self.skip_ws();
        match self.peek() {
            Some(b'"') => self.parse_string().map(JsonVal::Str),
            Some(b'{') => self.parse_object(),
            Some(b'[') => self.parse_array(),
            Some(b't') => self.expect_lit(b"true").map(|()| JsonVal::Bool(true)),
            Some(b'f') => self.expect_lit(b"false").map(|()| JsonVal::Bool(false)),
            Some(b'n') => self.expect_lit(b"null").map(|()| JsonVal::Null),
            Some(b'-' | b'0'..=b'9') => self.parse_number(),
            Some(c) => Err(format!("unexpected JSON byte '{}' at {}", c as char, self.pos)),
            None => Err("unexpected end of JSON input".into()),
        }
    }

    fn expect_lit(&mut self, lit: &[u8]) -> Result<(), String> {
        if self.bytes[self.pos..].starts_with(lit) {
            self.pos += lit.len();
            Ok(())
        } else {
            Err(format!("invalid JSON literal at {}", self.pos))
        }
    }

    fn parse_number(&mut self) -> Result<JsonVal, String> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        while let Some(b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-') = self.peek() {
            self.pos += 1;
        }
        let s = std::str::from_utf8(&self.bytes[start..self.pos]).map_err(|e| e.to_string())?;
        let n: f64 = s.parse().map_err(|_| format!("invalid JSON number '{s}'"))?;
        Ok(JsonVal::Number(n))
    }

    fn parse_hex4(&mut self) -> Result<u16, String> {
        if self.pos + 4 > self.bytes.len() {
            return Err("truncated \\u escape".into());
        }
        let s = std::str::from_utf8(&self.bytes[self.pos..self.pos + 4]).map_err(|e| e.to_string())?;
        self.pos += 4;
        u16::from_str_radix(s, 16).map_err(|_| format!("invalid \\u escape '{s}'"))
    }

    fn parse_string(&mut self) -> Result<String, String> {
        if self.peek() != Some(b'"') {
            return Err(format!("expected '\"' at {}", self.pos));
        }
        self.pos += 1;
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b == b'"' {
                self.pos += 1;
                return Ok(out);
            }
            if b == b'\\' {
                self.pos += 1;
                let esc = *self.bytes.get(self.pos).ok_or("truncated string escape")?;
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{0008}'),
                    b'f' => out.push('\u{000C}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let code = self.parse_hex4()?;
                        if (0xD800..=0xDBFF).contains(&code)
                            && self.bytes.get(self.pos..self.pos + 2) == Some(b"\\u")
                        {
                            self.pos += 2;
                            let low = self.parse_hex4()?;
                            if (0xDC00..=0xDFFF).contains(&low) {
                                let cp = 0x10000 + (((code as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
                                if let Some(ch) = char::from_u32(cp) {
                                    out.push(ch);
                                }
                            }
                        } else if let Some(ch) = char::from_u32(code as u32) {
                            out.push(ch);
                        }
                    }
                    other => out.push(other as char),
                }
            } else {
                let rest = &self.bytes[self.pos..];
                let end = rest.iter().position(|&c| c == b'"' || c == b'\\').unwrap_or(rest.len());
                let chunk = std::str::from_utf8(&rest[..end])
                    .map(str::to_owned)
                    .unwrap_or_else(|_| String::from_utf8_lossy(&rest[..end]).into_owned());
                out.push_str(&chunk);
                self.pos += end;
            }
        }
        Err("unterminated JSON string".into())
    }

    fn parse_array(&mut self) -> Result<JsonVal, String> {
        self.pos += 1; // '['
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(JsonVal::Array(items));
        }
        loop {
            items.push(self.parse_value()?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(JsonVal::Array(items));
                }
                _ => return Err(format!("expected ',' or ']' at {}", self.pos)),
            }
        }
    }

    fn parse_object(&mut self) -> Result<JsonVal, String> {
        self.pos += 1; // '{'
        let mut pairs = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(JsonVal::Object(pairs));
        }
        loop {
            self.skip_ws();
            let k = self.parse_string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(format!("expected ':' at {}", self.pos));
            }
            self.pos += 1;
            let v = self.parse_value()?;
            pairs.push((k, v));
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(JsonVal::Object(pairs));
                }
                _ => return Err(format!("expected ',' or '}}' at {}", self.pos)),
            }
        }
    }
}

pub fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                use std::fmt::Write;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub fn entry_to_json(e: &StoreEntry) -> String {
    let opt_str = |v: &Option<String>| v.as_deref().map(json_escape).unwrap_or_else(|| "null".into());
    let opt_u64 = |v: Option<u64>| v.map(|n| n.to_string()).unwrap_or_else(|| "null".into());
    let opt_f64 = |v: Option<f64>| v.map(|n| format!("{n:.2}")).unwrap_or_else(|| "null".into());
    format!(
        "{{\"token\":{},\"name\":{},\"version\":{},\"description\":{},\"homepage\":{},\"category\":{},\"bundle_id\":{},\"tier\":{},\"download_url\":{},\"sha256\":{},\"app_store_id\":{},\"app_store_url\":{},\"rating\":{},\"rating_count\":{},\"seller\":{},\"price\":{}}}",
        json_escape(&e.token),
        json_escape(&e.name),
        json_escape(&e.version),
        json_escape(&e.description),
        json_escape(&e.homepage),
        json_escape(&e.category),
        opt_str(&e.bundle_id),
        json_escape(e.tier.as_str()),
        opt_str(&e.download_url),
        opt_str(&e.sha256),
        opt_u64(e.app_store_id),
        opt_str(&e.app_store_url),
        opt_f64(e.rating),
        opt_u64(e.rating_count),
        opt_str(&e.seller),
        opt_str(&e.price),
    )
}

pub fn installed_to_json(a: &InstalledMacApp) -> String {
    let archs = a.architectures.iter().map(|s| json_escape(s)).collect::<Vec<_>>().join(",");
    let tok = a.matched_token.as_deref().map(json_escape).unwrap_or_else(|| "null".into());
    let avail = a.available_version.as_deref().map(json_escape).unwrap_or_else(|| "null".into());
    format!(
        "{{\"name\":{},\"bundle_id\":{},\"version\":{},\"path\":{},\"architectures\":[{archs}],\"token\":{tok},\"available_version\":{avail},\"update_available\":{}}}",
        json_escape(&a.name),
        json_escape(&a.bundle_id),
        json_escape(&a.version),
        json_escape(&a.path.display().to_string()),
        a.update_available,
    )
}

// ---------------------------------------------------------------- Network & Caching Helpers

fn http_get(url: &str, timeout_secs: u32) -> Result<String, String> {
    if !url.starts_with("https://") {
        return Err(format!("refusing non-HTTPS URL: {url}"));
    }
    let out = Command::new("curl")
        .args([
            "-fsSL",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--max-time",
            &timeout_secs.to_string(),
            "--retry",
            "1",
            url,
        ])
        .output()
        .map_err(|e| format!("failed to invoke curl: {e}"))?;
    if !out.status.success() {
        return Err(format!("HTTP request failed for {url}"));
    }
    String::from_utf8(out.stdout).map_err(|e| e.to_string())
}

fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            other => {
                use std::fmt::Write;
                let _ = write!(out, "%{other:02X}");
            }
        }
    }
    out
}

/// Extract an Apple App Store numeric track ID from URLs like
/// `https://apps.apple.com/us/app/coteditor/id1024640650?mt=12`, `mas:1024640650`, or `"1024640650"`.
pub fn extract_apple_store_id(input: &str) -> Option<u64> {
    let trimmed = input.trim();
    if let Some(rest) = trimmed.strip_prefix("mas:") {
        return rest.trim().parse().ok();
    }
    if trimmed.len() >= 6 && trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return trimmed.parse().ok();
    }
    if trimmed.contains("apps.apple.com") || trimmed.contains("itunes.apple.com") {
        for seg in trimmed.split(['/', '?', '&']) {
            if let Some(digits) = seg.strip_prefix("id") {
                if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                    return digits.parse().ok();
                }
            }
        }
    }
    None
}

// ---------------------------------------------------------------- Homebrew Cask Catalog

/// Compact entry extracted from Homebrew's `cask.json` catalog.
#[derive(Debug, Clone)]
pub struct CaskSummary {
    pub token: String,
    pub name: String,
    pub desc: String,
    pub version: String,
    pub homepage: String,
    pub url: String,
    pub sha256: Option<String>,
    pub has_app_or_pkg: bool,
}

/// Load (and cache for 24h) the Homebrew Cask index JSON.
pub fn load_cask_catalog(cache_dir: &Path, refresh: bool) -> Result<Vec<CaskSummary>, String> {
    let store_dir = cache_dir.join("store");
    let index_path = store_dir.join("cask-index.json");
    let fresh = !refresh
        && index_path.is_file()
        && fs::metadata(&index_path)
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| SystemTime::now().duration_since(t).ok())
            .is_some_and(|age| age < CASK_CACHE_TTL);

    let json = if fresh {
        fs::read_to_string(&index_path).map_err(|e| e.to_string())?
    } else {
        let fetched = http_get(CASK_INDEX_URL, 25)?;
        let _ = fs::create_dir_all(&store_dir);
        let _ = fs::write(&index_path, &fetched);
        fetched
    };
    parse_cask_catalog_json(&json)
}

/// Parse Homebrew's `api/cask.json` array into compact summaries.
pub fn parse_cask_catalog_json(json: &str) -> Result<Vec<CaskSummary>, String> {
    let root = parse_json(json)?;
    let arr = root.as_array().ok_or("cask catalog JSON is not an array")?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(token) = item.get("token").and_then(JsonVal::as_str) else { continue };
        let name = item
            .get("name")
            .and_then(JsonVal::as_array)
            .and_then(|a| a.first())
            .and_then(JsonVal::as_str)
            .unwrap_or(token);
        let desc = item.get("desc").and_then(JsonVal::as_str).unwrap_or("");
        let version = item.get("version").and_then(JsonVal::as_str).unwrap_or("latest");
        let homepage = item.get("homepage").and_then(JsonVal::as_str).unwrap_or("");
        let url = item.get("url").and_then(JsonVal::as_str).unwrap_or("");
        let sha256 = item
            .get("sha256")
            .and_then(JsonVal::as_str)
            .filter(|s| *s != "no_check" && s.len() == 64)
            .map(str::to_owned);
        let has_app_or_pkg = item
            .get("artifacts")
            .and_then(JsonVal::as_array)
            .is_some_and(|arts| {
                arts.iter().any(|a| a.get("app").is_some() || a.get("pkg").is_some() || a.get("suite").is_some())
            });
        out.push(CaskSummary {
            token: token.to_owned(),
            name: name.to_owned(),
            desc: desc.to_owned(),
            version: version.to_owned(),
            homepage: homepage.to_owned(),
            url: url.to_owned(),
            sha256,
            has_app_or_pkg,
        });
    }
    Ok(out)
}

// ---------------------------------------------------------------- Apple Mac App Store (iTunes API)

/// Query Apple's public iTunes Search API for macOS software (`entity=macSoftware`).
pub fn search_mas_metadata(query: &str, limit: usize) -> Result<Vec<MasMetadata>, String> {
    let encoded = url_encode(query);
    let url = format!(
        "https://itunes.apple.com/search?entity=macSoftware&term={encoded}&limit={}",
        limit.clamp(1, 50)
    );
    let json = http_get(&url, 15)?;
    parse_itunes_response(&json)
}

/// Look up a single Mac App Store item by Apple numeric track ID (`adamId`).
pub fn lookup_mas_by_id(track_id: u64) -> Result<Option<MasMetadata>, String> {
    let url = format!("https://itunes.apple.com/lookup?id={track_id}&entity=macSoftware");
    let json = http_get(&url, 15)?;
    Ok(parse_itunes_response(&json)?.into_iter().next())
}

pub fn parse_itunes_response(json: &str) -> Result<Vec<MasMetadata>, String> {
    let root = parse_json(json)?;
    let results = root
        .get("results")
        .and_then(JsonVal::as_array)
        .ok_or("iTunes API response missing 'results' array")?;
    let mut out = Vec::with_capacity(results.len());
    for item in results {
        let Some(track_id) = item.get("trackId").and_then(JsonVal::as_u64) else { continue };
        let name = item.get("trackName").and_then(JsonVal::as_str).unwrap_or("").to_owned();
        if name.is_empty() {
            continue;
        }
        let bundle_id = item.get("bundleId").and_then(JsonVal::as_str).unwrap_or("").to_owned();
        let version = item.get("version").and_then(JsonVal::as_str).unwrap_or("").to_owned();
        let seller = item.get("sellerName").and_then(JsonVal::as_str).unwrap_or("").to_owned();
        let genre = item.get("primaryGenreName").and_then(JsonVal::as_str).unwrap_or("Apps").to_owned();
        let description = item
            .get("description")
            .and_then(JsonVal::as_str)
            .unwrap_or("")
            .lines()
            .next()
            .unwrap_or("")
            .trim()
            .to_owned();
        let price = item
            .get("formattedPrice")
            .and_then(JsonVal::as_str)
            .unwrap_or("Free")
            .to_owned();
        let rating = item.get("averageUserRating").and_then(JsonVal::as_f64);
        let rating_count = item.get("userRatingCount").and_then(JsonVal::as_u64).unwrap_or(0);
        let store_url = item.get("trackViewUrl").and_then(JsonVal::as_str).unwrap_or("").to_owned();
        let seller_url = item.get("sellerUrl").and_then(JsonVal::as_str).map(str::to_owned);
        out.push(MasMetadata {
            track_id,
            name,
            bundle_id,
            version,
            seller,
            genre,
            description,
            price,
            rating,
            rating_count,
            store_url,
            seller_url,
        });
    }
    Ok(out)
}

// ---------------------------------------------------------------- Unified Store Operations

pub fn verified_entry(v: &VerifiedApp) -> StoreEntry {
    StoreEntry {
        token: v.token.to_owned(),
        name: v.name.to_owned(),
        version: "latest".to_owned(),
        description: v.description.to_owned(),
        homepage: v.homepage.to_owned(),
        category: v.category.to_owned(),
        bundle_id: Some(v.bundle_id.to_owned()),
        tier: CompatTier::Verified,
        download_url: v.direct_url.map(str::to_owned),
        sha256: None,
        app_store_id: None,
        app_store_url: None,
        rating: None,
        rating_count: None,
        seller: None,
        price: Some("Free / Vendor".to_owned()),
    }
}

pub fn featured_apps(category: Option<&str>) -> Vec<StoreEntry> {
    let cat_lc = category.map(str::to_ascii_lowercase);
    VERIFIED_APPS
        .iter()
        .filter(|v| {
            cat_lc
                .as_deref()
                .is_none_or(|c| v.category.to_ascii_lowercase() == c)
        })
        .map(verified_entry)
        .collect()
}

fn normalize_key(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Search Verified apps + Homebrew Cask catalog (and optionally enrich with Apple Mac App Store metadata).
pub fn search_catalog(
    query: &str,
    casks: &[CaskSummary],
    mas_results: &[MasMetadata],
    limit: usize,
) -> Vec<StoreEntry> {
    let q = query.trim().to_ascii_lowercase();
    let q_norm = normalize_key(&q);
    let verified_by_token: HashMap<&str, &VerifiedApp> =
        VERIFIED_APPS.iter().map(|v| (v.token, v)).collect();

    let mut scored: Vec<(i32, StoreEntry)> = Vec::new();
    let mut seen_tokens: HashMap<String, usize> = HashMap::new();

    // 1. Curated verified apps first (so offline search works immediately even without cask index)
    for v in VERIFIED_APPS {
        let score = match_score(&q, &q_norm, v.token, v.name, v.description, Some(v.bundle_id), true);
        if score > 0 {
            let idx = scored.len();
            seen_tokens.insert(v.token.to_owned(), idx);
            scored.push((score, verified_entry(v)));
        }
    }

    // 2. Homebrew Cask catalog
    for c in casks {
        let verified = verified_by_token.get(c.token.as_str()).copied();
        if let Some(&idx) = seen_tokens.get(&c.token) {
            // Enrich existing verified entry with live cask version/url/sha256
            let e = &mut scored[idx].1;
            e.version = c.version.clone();
            if e.download_url.is_none() && !c.url.is_empty() {
                e.download_url = Some(c.url.clone());
            }
            if e.sha256.is_none() {
                e.sha256 = c.sha256.clone();
            }
            continue;
        }
        let score = match_score(
            &q,
            &q_norm,
            &c.token,
            &c.name,
            &c.desc,
            None,
            verified.is_some(),
        );
        if score > 0 {
            let bonus = if c.has_app_or_pkg { 15 } else { 0 };
            let idx = scored.len();
            seen_tokens.insert(c.token.clone(), idx);
            scored.push((
                score + bonus,
                StoreEntry {
                    token: c.token.clone(),
                    name: c.name.clone(),
                    version: c.version.clone(),
                    description: c.desc.clone(),
                    homepage: c.homepage.clone(),
                    category: "Catalog".to_owned(),
                    bundle_id: None,
                    tier: CompatTier::Catalog,
                    download_url: (!c.url.is_empty()).then(|| c.url.clone()),
                    sha256: c.sha256.clone(),
                    app_store_id: None,
                    app_store_url: None,
                    rating: None,
                    rating_count: None,
                    seller: None,
                    price: None,
                },
            ));
        }
    }

    // 3. Cross-match Apple Mac App Store results to direct installers, or list as AppStoreOnly
    for m in mas_results {
        let m_norm = normalize_key(&m.name);
        if let Some(existing) = scored.iter_mut().find(|(_, e)| {
            e.bundle_id.as_deref() == Some(m.bundle_id.as_str())
                || normalize_key(&e.name) == m_norm
                || normalize_key(&e.token) == m_norm
        }) {
            let e = &mut existing.1;
            e.app_store_id = Some(m.track_id);
            e.app_store_url = Some(m.store_url.clone());
            e.rating = m.rating;
            e.rating_count = Some(m.rating_count);
            e.seller = Some(m.seller.clone());
            e.price = Some(m.price.clone());
            if e.bundle_id.is_none() && !m.bundle_id.is_empty() {
                e.bundle_id = Some(m.bundle_id.clone());
            }
            existing.0 += 20;
            continue;
        }
        // Check if a verified app or cask matches this MAS app even if it wasn't in top search hits
        let matched_verified = VERIFIED_APPS
            .iter()
            .find(|v| v.bundle_id.eq_ignore_ascii_case(&m.bundle_id) || normalize_key(v.name) == m_norm);
        let matched_cask = casks.iter().find(|c| {
            matched_verified.is_some_and(|v| v.token == c.token)
                || normalize_key(&c.name) == m_norm
                || normalize_key(&c.token) == m_norm
        });
        let (token, tier, url, sha, homepage) = match (matched_verified, matched_cask) {
            (Some(v), Some(c)) => (
                v.token.to_owned(),
                CompatTier::Verified,
                (!c.url.is_empty()).then(|| c.url.clone()).or_else(|| v.direct_url.map(str::to_owned)),
                c.sha256.clone(),
                v.homepage.to_owned(),
            ),
            (Some(v), None) => (
                v.token.to_owned(),
                CompatTier::Verified,
                v.direct_url.map(str::to_owned),
                None,
                v.homepage.to_owned(),
            ),
            (None, Some(c)) => (
                c.token.clone(),
                CompatTier::Catalog,
                (!c.url.is_empty()).then(|| c.url.clone()),
                c.sha256.clone(),
                c.homepage.clone(),
            ),
            (None, None) => (
                format!("mas:{}", m.track_id),
                CompatTier::AppStoreOnly,
                None,
                None,
                m.seller_url.clone().unwrap_or_else(|| m.store_url.clone()),
            ),
        };
        scored.push((
            60 + if matched_cask.is_some() { 30 } else { 0 },
            StoreEntry {
                token,
                name: m.name.clone(),
                version: m.version.clone(),
                description: m.description.clone(),
                homepage,
                category: m.genre.clone(),
                bundle_id: (!m.bundle_id.is_empty()).then(|| m.bundle_id.clone()),
                tier,
                download_url: url,
                sha256: sha,
                app_store_id: Some(m.track_id),
                app_store_url: Some(m.store_url.clone()),
                rating: m.rating,
                rating_count: Some(m.rating_count),
                seller: Some(m.seller.clone()),
                price: Some(m.price.clone()),
            },
        ));
    }

    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
    scored.into_iter().take(limit).map(|(_, e)| e).collect()
}

fn match_score(
    q: &str,
    q_norm: &str,
    token: &str,
    name: &str,
    desc: &str,
    bundle_id: Option<&str>,
    verified: bool,
) -> i32 {
    if q.is_empty() {
        return if verified { 100 } else { 10 };
    }
    let tok_lc = token.to_ascii_lowercase();
    let name_lc = name.to_ascii_lowercase();
    let desc_lc = desc.to_ascii_lowercase();
    let mut score = 0;
    if tok_lc == q || name_lc == q || bundle_id.is_some_and(|b| b.eq_ignore_ascii_case(q)) {
        score = 200;
    } else if !q_norm.is_empty() && (normalize_key(token) == q_norm || normalize_key(name) == q_norm) {
        score = 180;
    } else if tok_lc.starts_with(q) || name_lc.starts_with(q) {
        score = 120;
    } else if tok_lc.contains(q) || name_lc.contains(q) {
        score = 80;
    } else if desc_lc.contains(q) {
        score = 40;
    }
    if score > 0 && verified {
        score += 50;
    }
    score
}

/// Resolve an arbitrary user query (verified token, Homebrew cask token, Apple App Store URL/ID)
/// into a downloadable `BrewSpec` ready for `download_brew_artifact` + native installation.
pub fn resolve_install_spec(
    query: &str,
    prefer_arm64: bool,
    cache_dir: &Path,
) -> Result<(StoreEntry, BrewSpec), String> {
    // 1. Apple App Store URL or numeric track ID (`https://apps.apple.com/.../id1024640650` or `mas:1024640650`)
    if let Some(track_id) = extract_apple_store_id(query) {
        let mas = lookup_mas_by_id(track_id)?
            .ok_or_else(|| format!("Mac App Store item id{track_id} not found via Apple lookup API"))?;
        let m_norm = normalize_key(&mas.name);
        if let Some(v) = VERIFIED_APPS
            .iter()
            .find(|v| v.bundle_id.eq_ignore_ascii_case(&mas.bundle_id) || normalize_key(v.name) == m_norm)
        {
            return resolve_verified_or_cask(v.token, Some(&mas), prefer_arm64);
        }
        if let Ok(casks) = load_cask_catalog(cache_dir, false) {
            if let Some(c) = casks
                .iter()
                .find(|c| normalize_key(&c.name) == m_norm || normalize_key(&c.token) == m_norm)
            {
                return resolve_verified_or_cask(&c.token, Some(&mas), prefer_arm64);
            }
        }
        return Err(format!(
            "'{}' (Mac App Store id{}, bundle {}) is distributed exclusively through Apple's FairPlay-encrypted Mac App Store and has no direct vendor installer in the catalog. Official page: {}",
            mas.name, mas.track_id, mas.bundle_id, mas.store_url
        ));
    }

    // 2. Verified app alias (e.g. "teams" -> "microsoft-teams", "db-browser" -> "db-browser-for-sqlite")
    let q_lc = query.trim().to_ascii_lowercase();
    let token = match q_lc.as_str() {
        "teams" => "microsoft-teams",
        "db-browser" | "sqlitebrowser" => "db-browser-for-sqlite",
        other => other,
    };
    resolve_verified_or_cask(token, None, prefer_arm64)
}

fn resolve_verified_or_cask(
    token: &str,
    mas: Option<&MasMetadata>,
    prefer_arm64: bool,
) -> Result<(StoreEntry, BrewSpec), String> {
    let verified = VERIFIED_APPS.iter().find(|v| v.token == token);
    match fetch_brew_spec(token, prefer_arm64) {
        Ok(spec) => {
            let mut entry = verified.map(verified_entry).unwrap_or_else(|| StoreEntry {
                token: spec.token.clone(),
                name: spec.name.clone(),
                version: spec.version.clone(),
                description: String::new(),
                homepage: String::new(),
                category: "Catalog".to_owned(),
                bundle_id: None,
                tier: CompatTier::Catalog,
                download_url: Some(spec.download_url.clone()),
                sha256: spec.sha256.clone(),
                app_store_id: None,
                app_store_url: None,
                rating: None,
                rating_count: None,
                seller: None,
                price: None,
            });
            entry.version = spec.version.clone();
            entry.download_url = Some(spec.download_url.clone());
            entry.sha256 = spec.sha256.clone();
            if let Some(m) = mas {
                entry.app_store_id = Some(m.track_id);
                entry.app_store_url = Some(m.store_url.clone());
                entry.rating = m.rating;
                entry.rating_count = Some(m.rating_count);
                entry.seller = Some(m.seller.clone());
                if entry.bundle_id.is_none() && !m.bundle_id.is_empty() {
                    entry.bundle_id = Some(m.bundle_id.clone());
                }
            }
            Ok((entry, spec))
        }
        Err(brew_err) => {
            if let Some(v) = verified {
                if let Some(url) = v.direct_url {
                    let entry = verified_entry(v);
                    let spec = BrewSpec {
                        kind: crate::brew::BrewKind::Cask,
                        token: v.token.to_owned(),
                        name: v.name.to_owned(),
                        version: "latest".to_owned(),
                        download_url: url.to_owned(),
                        sha256: None,
                        artifacts: Vec::new(),
                        dependencies: Vec::new(),
                    };
                    return Ok((entry, spec));
                }
            }
            Err(format!("could not resolve '{token}' from Homebrew Cask/Formula API: {brew_err}"))
        }
    }
}

// ---------------------------------------------------------------- Installed App Scanning & Updates

pub fn default_mac_apps_dir() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
    PathBuf::from(home).join("Applications").join("Mac")
}

/// Scan `apps_dir` for installed `.app` bundles and optionally compare versions against `casks`.
pub fn scan_installed_apps(apps_dir: &Path, casks: Option<&[CaskSummary]>) -> Vec<InstalledMacApp> {
    let Ok(rd) = fs::read_dir(apps_dir) else {
        return Vec::new();
    };
    let mut apps = Vec::new();
    for entry in rd.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("app") || !path.is_dir() {
            continue;
        }
        let Ok(insp) = inspect_app_bundle(&path) else {
            continue;
        };
        let archs: Vec<String> = insp.main_slices.iter().map(|s| s.arch.as_str().to_owned()).collect();
        let norm_name = normalize_key(&insp.bundle_name);
        let matched_token = VERIFIED_APPS
            .iter()
            .find(|v| v.bundle_id.eq_ignore_ascii_case(&insp.bundle_id) || normalize_key(v.name) == norm_name)
            .map(|v| v.token.to_owned())
            .or_else(|| {
                casks.and_then(|cs| {
                    cs.iter()
                        .find(|c| normalize_key(&c.name) == norm_name || normalize_key(&c.token) == norm_name)
                        .map(|c| c.token.clone())
                })
            });
        let available_version = matched_token.as_deref().and_then(|tok| {
            casks.and_then(|cs| cs.iter().find(|c| c.token == tok).map(|c| c.version.clone()))
        });
        let update_available = available_version
            .as_deref()
            .is_some_and(|avail| is_newer_version(&insp.short_version, avail));
        apps.push(InstalledMacApp {
            name: insp.bundle_name,
            bundle_id: insp.bundle_id,
            version: insp.short_version,
            path,
            architectures: archs,
            matched_token,
            available_version,
            update_available,
        });
    }
    apps.sort_by(|a, b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()));
    apps
}

/// Returns `true` when `available` is strictly newer than `installed` by numeric dotted components.
pub fn is_newer_version(installed: &str, available: &str) -> bool {
    fn clean(s: &str) -> &str {
        s.split([',', '-', '+'])
            .next()
            .unwrap_or(s)
            .trim()
            .trim_start_matches('v')
    }
    let (a, b) = (clean(installed), clean(available));
    if b.is_empty() || b.eq_ignore_ascii_case("latest") || a == b {
        return false;
    }
    let parse_parts = |s: &str| -> Vec<u64> {
        s.split('.')
            .filter_map(|p| p.chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse::<u64>().ok())
            .collect()
    };
    let (pa, pb) = (parse_parts(a), parse_parts(b));
    if pa.is_empty() || pb.is_empty() {
        return false;
    }
    let max_len = pa.len().max(pb.len());
    for i in 0..max_len {
        let va = pa.get(i).copied().unwrap_or(0);
        let vb = pb.get(i).copied().unwrap_or(0);
        if vb > va {
            return true;
        }
        if vb < va {
            return false;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_parser_handles_escapes_surrogates_and_nested_objects() {
        let raw = r#"{"name":"L\u00d6VE \uD83D\uDE80","count":42,"ok":true,"arr":[1,null,"a\"b\\c"]}"#;
        let v = parse_json(raw).expect("valid JSON");
        assert_eq!(v.get("name").and_then(JsonVal::as_str), Some("LÖVE 🚀"));
        assert_eq!(v.get("count").and_then(JsonVal::as_u64), Some(42));
        assert_eq!(v.get("ok"), Some(&JsonVal::Bool(true)));
        let arr = v.get("arr").and_then(JsonVal::as_array).unwrap();
        assert_eq!(arr.len(), 3);
        assert_eq!(arr[2].as_str(), Some("a\"b\\c"));
    }

    #[test]
    fn extract_apple_store_id_from_urls_and_tokens() {
        assert_eq!(
            extract_apple_store_id("https://apps.apple.com/us/app/coteditor/id1024640650?mt=12"),
            Some(1024640650)
        );
        assert_eq!(extract_apple_store_id("mas:497799835"), Some(497799835));
        assert_eq!(extract_apple_store_id("1024640650"), Some(1024640650));
        assert_eq!(extract_apple_store_id("coteditor"), None);
    }

    #[test]
    fn search_ranks_verified_and_cross_matches_mas_metadata() {
        let casks_json = r#"[
            {"token":"coteditor","name":["CotEditor"],"desc":"Plain-text editor","version":"5.1.2","homepage":"https://coteditor.com/","url":"https://example.com/CotEditor.dmg","sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","artifacts":[{"app":["CotEditor.app"]}]},
            {"token":"some-editor","name":["Some Editor"],"desc":"Another editor","version":"1.0","homepage":"https://example.org/","url":"https://example.org/app.dmg","sha256":"no_check","artifacts":[{"app":["Some.app"]}]}
        ]"#;
        let casks = parse_cask_catalog_json(casks_json).unwrap();
        assert_eq!(casks.len(), 2);
        assert!(casks[0].has_app_or_pkg);
        assert!(casks[0].sha256.is_some());
        assert!(casks[1].sha256.is_none());

        let itunes_json = r#"{
            "resultCount": 2,
            "results": [
                {"trackId":1024640650,"trackName":"CotEditor","bundleId":"com.coteditor.CotEditor","version":"5.1.2","sellerName":"1024jp","primaryGenreName":"Developer Tools","description":"Lightweight text editor","formattedPrice":"Free","averageUserRating":4.9,"userRatingCount":420,"trackViewUrl":"https://apps.apple.com/us/app/coteditor/id1024640650"},
                {"trackId":999999999,"trackName":"MasOnlyApp","bundleId":"com.example.masonly","version":"2.0","sellerName":"Example","primaryGenreName":"Utilities","description":"App Store exclusive","formattedPrice":"$4.99","averageUserRating":4.5,"userRatingCount":10,"trackViewUrl":"https://apps.apple.com/us/app/id999999999"}
            ]
        }"#;
        let mas = parse_itunes_response(itunes_json).unwrap();
        assert_eq!(mas.len(), 2);

        let hits = search_catalog("coteditor", &casks, &mas, 10);
        assert!(!hits.is_empty());
        assert_eq!(hits[0].token, "coteditor");
        assert_eq!(hits[0].tier, CompatTier::Verified);
        assert_eq!(hits[0].version, "5.1.2");
        assert_eq!(hits[0].app_store_id, Some(1024640650));
        assert!(hits[0].rating.unwrap() > 4.8);
        assert!(hits.iter().any(|e| e.token == "mas:999999999" && e.tier == CompatTier::AppStoreOnly));
    }

    #[test]
    fn version_comparison_detects_real_updates() {
        assert!(is_newer_version("1.2.3", "1.2.4"));
        assert!(is_newer_version("1.2.3", "1.10.0"));
        assert!(is_newer_version("4.5.18", "4.5.19,2026"));
        assert!(!is_newer_version("5.1.2", "5.1.2"));
        assert!(!is_newer_version("5.2.0", "5.1.9"));
        assert!(!is_newer_version("1.0", "latest"));
    }

    #[test]
    fn scan_installed_apps_reads_info_plist_and_matches_catalog() {
        let dir = std::env::temp_dir().join(format!("obuntu-store-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let app = dir.join("CotEditor.app");
        fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        fs::write(
            app.join("Contents/Info.plist"),
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>com.coteditor.CotEditor</string>
  <key>CFBundleName</key><string>CotEditor</string>
  <key>CFBundleExecutable</key><string>CotEditor</string>
  <key>CFBundleShortVersionString</key><string>5.0.0</string>
</dict></plist>"#,
        )
        .unwrap();
        // Minimal valid 64-bit x86_64 Mach-O header so inspect_app_bundle succeeds
        let mut macho = vec![0u8; 32];
        macho[0..4].copy_from_slice(&0xfeedfacfu32.to_le_bytes());
        macho[4..8].copy_from_slice(&0x01000007u32.to_le_bytes());
        fs::write(app.join("Contents/MacOS/CotEditor"), &macho).unwrap();

        let casks = vec![CaskSummary {
            token: "coteditor".into(),
            name: "CotEditor".into(),
            desc: "Text editor".into(),
            version: "5.1.2".into(),
            homepage: "https://coteditor.com/".into(),
            url: "https://example.com/CotEditor.dmg".into(),
            sha256: None,
            has_app_or_pkg: true,
        }];
        let found = scan_installed_apps(&dir, Some(&casks));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].bundle_id, "com.coteditor.CotEditor");
        assert_eq!(found[0].matched_token.as_deref(), Some("coteditor"));
        assert!(found[0].update_available);
        let _ = fs::remove_dir_all(&dir);
    }
}
