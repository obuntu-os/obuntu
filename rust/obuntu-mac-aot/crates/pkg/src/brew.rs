//! First-class Homebrew (`brew` / Cask & Formula Bottle) resolver, SHA-256 verifier (OpenSSL 3),
//! and native XDG `.desktop` launcher generator.

use obuntu_bridge_security::cc_sha256;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrewKind {
    Cask,
    Formula,
}

#[derive(Debug, Clone)]
pub struct BrewSpec {
    pub kind: BrewKind,
    pub token: String,
    pub name: String,
    pub version: String,
    pub download_url: String,
    pub sha256: Option<String>,
    pub artifacts: Vec<String>,
    pub dependencies: Vec<String>,
}

/// Resolve a Homebrew Cask or Formula JSON spec via `https://formulae.brew.sh/api/`.
pub fn fetch_brew_spec(token: &str, prefer_arm64: bool) -> Result<BrewSpec, String> {
    // Try Cask first (GUI macOS apps), then Formula (CLI bottles/tarballs)
    let cask_url = format!("https://formulae.brew.sh/api/cask/{token}.json");
    if let Ok(json) = http_get_text(&cask_url) {
        if json.trim_start().starts_with('{') && json.contains("\"token\"") {
            return parse_cask_json(&json, prefer_arm64);
        }
    }
    let formula_url = format!("https://formulae.brew.sh/api/formula/{token}.json");
    let json = http_get_text(&formula_url)?;
    parse_formula_json(&json, prefer_arm64)
}

/// Parse a Homebrew Cask API JSON document (`formulae.brew.sh/api/cask/<token>.json`).
pub fn parse_cask_json(json: &str, prefer_arm64: bool) -> Result<BrewSpec, String> {
    let token = extract_json_str(json, "token").ok_or("missing cask token")?;
    let version = extract_json_str(json, "version").unwrap_or_else(|| "latest".into());
    let name = extract_first_array_str(json, "name").unwrap_or_else(|| token.clone());

    // Check macOS architecture variations first (`arm64_sequoia`, `arm64_sonoma`, `sequoia`, `sonoma`)
    let mut url = extract_json_str(json, "url").ok_or("missing cask url")?;
    let mut sha256 = extract_json_str(json, "sha256").filter(|s| s != "no_check" && s.len() == 64);

    let pref_keys: &[&str] = if prefer_arm64 {
        &["arm64_sequoia", "arm64_sonoma", "arm64_ventura"]
    } else {
        &["sequoia", "sonoma", "ventura"]
    };
    if let Some(vars_pos) = json.find("\"variations\"") {
        let vars_slice = &json[vars_pos..];
        for key in pref_keys {
            let needle = format!("\"{key}\"");
            if let Some(kp) = vars_slice.find(&needle) {
                let sub = &vars_slice[kp..];
                let block = extract_braced_object(sub).unwrap_or(sub);
                if let Some(vurl) = extract_json_str(block, "url") {
                    url = vurl;
                    if let Some(vsha) = extract_json_str(block, "sha256") {
                        sha256 = if vsha == "no_check" || vsha.len() != 64 { None } else { Some(vsha) };
                    }
                    break;
                }
            }
        }
    }

    let mut artifacts = Vec::new();
    for key in ["app", "pkg", "binary"] {
        if let Some(val) = extract_first_array_str(json, key) {
            artifacts.push(format!("{key}:{val}"));
        }
    }

    Ok(BrewSpec {
        kind: BrewKind::Cask,
        token,
        name,
        version,
        download_url: url,
        sha256,
        artifacts,
        dependencies: Vec::new(),
    })
}

/// Parse a Homebrew Formula API JSON document (`formulae.brew.sh/api/formula/<token>.json`).
pub fn parse_formula_json(json: &str, prefer_arm64: bool) -> Result<BrewSpec, String> {
    let token = extract_json_str(json, "name").ok_or("missing formula name")?;
    let version = extract_json_str(json, "stable").unwrap_or_else(|| "latest".into());

    let pref_keys: &[&str] = if prefer_arm64 {
        &["arm64_sequoia", "arm64_sonoma", "arm64_ventura", "all"]
    } else {
        &["sequoia", "sonoma", "ventura", "all"]
    };

    let mut url = None;
    let mut sha256 = None;
    if let Some(files_pos) = json.find("\"files\"") {
        let files_slice = &json[files_pos..];
        for key in pref_keys {
            let needle = format!("\"{key}\"");
            if let Some(kp) = files_slice.find(&needle) {
                let sub = &files_slice[kp..];
                let block = extract_braced_object(sub).unwrap_or(sub);
                if let Some(u) = extract_json_str(block, "url") {
                    url = Some(u);
                    sha256 = extract_json_str(block, "sha256").filter(|s| s.len() == 64);
                    break;
                }
            }
        }
    }
    let download_url = url
        .or_else(|| extract_json_str(json, "url"))
        .ok_or("formula has no bottle or source url")?;

    let dependencies = extract_string_array(json, "dependencies");
    Ok(BrewSpec {
        kind: BrewKind::Formula,
        name: token.clone(),
        token,
        version,
        download_url,
        sha256,
        artifacts: vec!["bottle".into()],
        dependencies,
    })
}

/// Download a Homebrew artifact to `dest_dir` and verify SHA-256 via OpenSSL 3 if specified.
pub fn download_brew_artifact(spec: &BrewSpec, dest_dir: &Path) -> Result<PathBuf, String> {
    fs::create_dir_all(dest_dir).map_err(|e| e.to_string())?;
    let fname = spec
        .download_url
        .split('?')
        .next()
        .and_then(|u| u.rsplit('/').next())
        .filter(|s| !s.is_empty())
        .unwrap_or("artifact.bin");
    let dest = dest_dir.join(format!("{}-{}-{}", spec.token, spec.version, fname));

    let mut cmd = Command::new("curl");
    cmd.args(["-fsSL", "--retry", "2"]);
    if spec.download_url.contains("ghcr.io/") {
        cmd.args(["-H", "Authorization: Bearer QQ=="]);
    }
    let status = cmd
        .arg("-o")
        .arg(&dest)
        .arg(&spec.download_url)
        .status()
        .map_err(|e| format!("failed to invoke curl: {e}"))?;
    if !status.success() {
        return Err(format!("curl download failed for {}", spec.download_url));
    }

    if let Some(expected) = &spec.sha256 {
        let actual = sha256_file_hex(&dest)?;
        if !actual.eq_ignore_ascii_case(expected) {
            let _ = fs::remove_file(&dest);
            return Err(format!(
                "SHA-256 mismatch for {}: expected {expected}, got {actual}",
                spec.token
            ));
        }
    }
    Ok(dest)
}

/// Compute lowercase hex SHA-256 of a file using OpenSSL 3 hardware SHA-NI (`obuntu-bridge-security`).
pub fn sha256_file_hex(path: &Path) -> Result<String, String> {
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    Ok(sha256_bytes_hex(&bytes))
}

pub fn sha256_bytes_hex(bytes: &[u8]) -> String {
    let mut digest = [0u8; 32];
    cc_sha256(bytes.as_ptr(), bytes.len() as u32, digest.as_mut_ptr());
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(hex, "{b:02x}");
    }
    hex
}

/// Generate a native Linux XDG `.desktop` entry for an installed AOT macOS `.app` bundle
/// that launches cleanly via `obuntu-mac-aot exec "<app_path>" --arch <arch>`.
/// Map Apple's `LSApplicationCategoryType` (and bundle ID fallback) to standard
/// Freedesktop / Obuntu Apps menu categories so installed Mac apps land in the
/// right Apps section automatically.
pub fn xdg_categories_from_apple(ls_category: Option<&str>, bundle_id: &str) -> &'static str {
    if let Some(cat) = ls_category {
        let lower = cat.to_ascii_lowercase();
        let suffix = lower.strip_prefix("public.app-category.").unwrap_or(&lower);
        match suffix {
            "graphics-design" | "photography" => return "Graphics;",
            "video" => return "AudioVideo;Video;",
            "music" => return "AudioVideo;Audio;Music;",
            "developer-tools" => return "Development;",
            "productivity" | "business" | "finance" => return "Office;",
            "social-networking" | "news" => return "Network;",
            "education" | "reference" | "books" => return "Education;",
            "utilities" | "weather" | "lifestyle" | "travel" | "healthcare-fitness" | "medical" | "sports" => {
                return "Utility;";
            }
            s if s.contains("game") => return "Game;",
            _ => {}
        }
    }
    let bid = bundle_id.to_ascii_lowercase();
    if bid.contains("sketch") || bid.contains("blender") || bid.contains("figma") || bid.contains("affinity") {
        "Graphics;"
    } else if bid.contains("iina") || bid.contains("vlc") || bid.contains("handbrake") || bid.contains("obs") {
        "AudioVideo;Video;"
    } else if bid.contains("spotify") || bid.contains("audacity") || bid.contains("music") {
        "AudioVideo;Audio;"
    } else if bid.contains("teams") || bid.contains("slack") || bid.contains("discord") || bid.contains("transmission") || bid.contains("zoom") {
        "Network;"
    } else if bid.contains("coteditor") || bid.contains("vim") || bid.contains("xcode") || bid.contains("alacritty") || bid.contains("sqlite") || bid.contains("code") {
        "Development;"
    } else if bid.contains("love") || bid.contains("steam") || bid.contains("game") {
        "Game;"
    } else {
        "Utility;"
    }
}

/// Extract the largest embedded PNG image from a macOS `.app` bundle's `.icns` icon file.
pub fn extract_bundle_icon_png(app_bundle: &Path, icon_file: Option<&str>, out_png: &Path) -> Option<PathBuf> {
    let res_dir = app_bundle.join("Contents/Resources");
    let mut candidates = Vec::<PathBuf>::new();
    if let Some(name) = icon_file.filter(|s| !s.is_empty()) {
        let p = res_dir.join(name);
        if p.is_file() {
            candidates.push(p);
        }
        if !name.ends_with(".icns") {
            let p2 = res_dir.join(format!("{name}.icns"));
            if p2.is_file() {
                candidates.push(p2);
            }
        }
    }
    if candidates.is_empty() {
        if let Ok(rd) = fs::read_dir(&res_dir) {
            for ent in rd.flatten() {
                let p = ent.path();
                if p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("icns")) {
                    candidates.push(p);
                }
            }
        }
    }
    const PNG_SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    let mut best: Option<Vec<u8>> = None;
    for icns_path in candidates {
        let Ok(bytes) = fs::read(&icns_path) else { continue };
        if bytes.starts_with(PNG_SIG) {
            best = Some(bytes);
            break;
        }
        if bytes.len() < 8 || &bytes[0..4] != b"icns" {
            continue;
        }
        let mut off = 8usize;
        while off + 8 <= bytes.len() {
            let chunk_len = u32::from_be_bytes([bytes[off + 4], bytes[off + 5], bytes[off + 6], bytes[off + 7]]) as usize;
            if chunk_len < 8 || off + chunk_len > bytes.len() {
                break;
            }
            let payload = &bytes[off + 8..off + chunk_len];
            if payload.starts_with(PNG_SIG) && best.as_ref().map_or(true, |b| payload.len() > b.len()) {
                best = Some(payload.to_vec());
            }
            off += chunk_len;
        }
        if best.is_some() {
            break;
        }
    }
    let png = best?;
    if let Some(parent) = out_png.parent() {
        let _ = fs::create_dir_all(parent);
    }
    fs::write(out_png, &png).ok()?;
    Some(out_png.to_path_buf())
}

/// Generate a native Linux XDG `.desktop` entry pointing directly at `obuntu-mac-aot exec <app>`,
/// with the app's real Freedesktop category so it appears in the right Apps section.
#[allow(clippy::too_many_arguments)]
pub fn write_app_desktop_entry_with_category(
    apps_dir: &Path,
    bundle_id: &str,
    display_name: &str,
    launcher_bin: &Path,
    app_bundle_path: &Path,
    arch: &str,
    icon_path: Option<&Path>,
    categories: &str,
) -> Result<PathBuf, String> {
    fs::create_dir_all(apps_dir).map_err(|e| e.to_string())?;
    let safe_id: String = bundle_id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' })
        .collect();
    let desktop_path = apps_dir.join(format!("obuntu-mac-aot-{safe_id}.desktop"));
    let icon_line = icon_path
        .map(|p| format!("Icon={}\n", p.display()))
        .unwrap_or_else(|| "Icon=application-x-executable\n".to_owned());
    let cats = if categories.is_empty() { "Utility;" } else { categories };
    let body = format!(
        "[Desktop Entry]\nType=Application\nName={display_name}\nComment={display_name} for Mac, running natively on Obuntu ({arch}, {bundle_id})\nExec=\"{}\" exec \"{}\" --arch {arch}\n{icon_line}Terminal=false\nCategories={cats}\nStartupWMClass={bundle_id}\nX-Obuntu-MacAOT=true\n",
        launcher_bin.display(),
        app_bundle_path.display(),
    );
    fs::write(&desktop_path, body).map_err(|e| e.to_string())?;
    Ok(desktop_path)
}

/// Generate a native Linux XDG `.desktop` entry pointing directly at `obuntu-mac-aot exec <app>`.
pub fn write_app_desktop_entry(
    apps_dir: &Path,
    bundle_id: &str,
    display_name: &str,
    launcher_bin: &Path,
    app_bundle_path: &Path,
    arch: &str,
    icon_path: Option<&Path>,
) -> Result<PathBuf, String> {
    let cats = xdg_categories_from_apple(None, bundle_id);
    write_app_desktop_entry_with_category(
        apps_dir,
        bundle_id,
        display_name,
        launcher_bin,
        app_bundle_path,
        arch,
        icon_path,
        cats,
    )
}

/// Generate a native Linux XDG `.desktop` entry for an installed AOT macOS app.
pub fn write_desktop_entry(
    apps_dir: &Path,
    bundle_id: &str,
    display_name: &str,
    launcher_bin: &Path,
    aot_elf_path: &Path,
    bundle_cache_path: &Path,
) -> Result<PathBuf, String> {
    fs::create_dir_all(apps_dir).map_err(|e| e.to_string())?;
    let safe_id: String = bundle_id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' })
        .collect();
    let desktop_path = apps_dir.join(format!("obuntu-mac-aot-{safe_id}.desktop"));
    let body = format!(
        "[Desktop Entry]\nType=Application\nName={display_name}\nComment=Native AOT macOS App on Obuntu ({bundle_id})\nExec={} run --elf {} --cache {}\nTerminal=false\nCategories=Utility;\nStartupWMClass={bundle_id}\n",
        launcher_bin.display(),
        aot_elf_path.display(),
        bundle_cache_path.display(),
    );
    fs::write(&desktop_path, body).map_err(|e| e.to_string())?;
    Ok(desktop_path)
}

fn http_get_text(url: &str) -> Result<String, String> {
    let out = Command::new("curl")
        .args(["-fsSL", "--max-time", "15", url])
        .output()
        .map_err(|e| format!("curl failed: {e}"))?;
    if !out.status.success() {
        return Err(format!("HTTP fetch failed for {url}"));
    }
    String::from_utf8(out.stdout).map_err(|e| e.to_string())
}

fn extract_braced_object(s: &str) -> Option<&str> {
    let start = s.find('{')?;
    let mut depth = 0usize;
    let mut in_str = false;
    let mut esc = false;
    for (idx, b) in s[start..].bytes().enumerate() {
        if in_str {
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == b'"' {
                in_str = false;
            }
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&s[start..=start + idx]);
                }
            }
            _ => {}
        }
    }
    None
}

fn extract_json_str(json: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let pos = json.find(&needle)?;
    let rest = &json[pos + needle.len()..];
    let colon = rest.find(':')?;
    let after = rest[colon + 1..].trim_start();
    if !after.starts_with('"') {
        return None;
    }
    parse_json_quoted(&after[1..])
}

fn extract_first_array_str(json: &str, key: &str) -> Option<String> {
    extract_string_array(json, key).into_iter().next()
}

fn extract_string_array(json: &str, key: &str) -> Vec<String> {
    let needle = format!("\"{key}\"");
    let Some(pos) = json.find(&needle) else { return Vec::new(); };
    let rest = &json[pos + needle.len()..];
    let Some(colon) = rest.find(':') else { return Vec::new(); };
    let after_colon = rest[colon + 1..].trim_start();
    if !after_colon.starts_with('[') {
        return Vec::new();
    }
    let mut cur = &after_colon[1..];
    let mut out = Vec::new();
    loop {
        cur = cur.trim_start();
        if cur.is_empty() || cur.starts_with(']') {
            break;
        }
        if cur.starts_with(',') {
            cur = &cur[1..];
            continue;
        }
        if let Some(stripped) = cur.strip_prefix('"') {
            if let Some(val) = parse_json_quoted(stripped) {
                // advance past closing quote
                let mut esc = false;
                let mut skip = 0;
                for (idx, b) in stripped.bytes().enumerate() {
                    if esc { esc = false; continue; }
                    if b == b'\\' { esc = true; continue; }
                    if b == b'"' { skip = idx + 1; break; }
                }
                cur = &stripped[skip..];
                out.push(val);
                continue;
            }
        }
        break;
    }
    out
}

fn parse_json_quoted(s: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                '/' => out.push('/'),
                'n' => out.push('\n'),
                't' => out.push('\t'),
                other => out.push(other),
            },
            other => out.push(other),
        }
    }
    None
}

#[cfg(test)]
mod desktop_category_tests {
    use super::*;

    #[test]
    fn apple_category_maps_to_freedesktop_apps_section() {
        assert_eq!(xdg_categories_from_apple(Some("public.app-category.graphics-design"), "com.ex.a"), "Graphics;");
        assert_eq!(xdg_categories_from_apple(Some("public.app-category.video"), "com.ex.v"), "AudioVideo;Video;");
        assert_eq!(xdg_categories_from_apple(Some("public.app-category.music"), "com.ex.m"), "AudioVideo;Audio;Music;");
        assert_eq!(xdg_categories_from_apple(Some("public.app-category.developer-tools"), "com.ex.d"), "Development;");
        assert_eq!(xdg_categories_from_apple(Some("public.app-category.action-games"), "com.ex.g"), "Game;");
        assert_eq!(xdg_categories_from_apple(Some("public.app-category.productivity"), "com.ex.p"), "Office;");
        assert_eq!(xdg_categories_from_apple(None, "com.colliderli.iina"), "AudioVideo;Video;");
        assert_eq!(xdg_categories_from_apple(None, "com.bohemiancoding.sketch3"), "Graphics;");
        assert_eq!(xdg_categories_from_apple(None, "com.unknown.tool"), "Utility;");
    }

    #[test]
    fn extract_bundle_icon_png_reads_embedded_icns_png() {
        let dir = std::env::temp_dir().join(format!("obuntu-icns-test-{}", std::process::id()));
        let res = dir.join("Demo.app/Contents/Resources");
        fs::create_dir_all(&res).unwrap();
        // Minimal valid icns wrapper containing a synthetic PNG payload.
        let fake_png = b"\x89PNG\r\n\x1a\nhello-icon";
        let chunk_len = (8 + fake_png.len()) as u32;
        let total_len = 8 + chunk_len;
        let mut icns = Vec::new();
        icns.extend_from_slice(b"icns");
        icns.extend_from_slice(&total_len.to_be_bytes());
        icns.extend_from_slice(b"ic10");
        icns.extend_from_slice(&chunk_len.to_be_bytes());
        icns.extend_from_slice(fake_png);
        fs::write(res.join("AppIcon.icns"), &icns).unwrap();
        let out_png = dir.join("out.png");
        let extracted = extract_bundle_icon_png(&dir.join("Demo.app"), Some("AppIcon"), &out_png);
        assert_eq!(extracted.as_deref(), Some(out_png.as_path()));
        assert_eq!(fs::read(&out_png).unwrap(), fake_png);
        let _ = fs::remove_dir_all(&dir);
    }
}
