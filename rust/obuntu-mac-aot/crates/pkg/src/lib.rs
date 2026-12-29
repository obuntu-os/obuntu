//! Unified macOS package format detector, extractor (`.dmg`, `.pkg`, `.zip`, `.tar.*`, `.app`,
//! universal Mach-O), and Homebrew (`brew` / Cask & Formula) resolver for Obuntu's install-time AOT pipeline.

pub mod apfs;
pub mod archive;
pub mod brew;
pub mod compress;
pub mod decmpfs;
pub mod dmg;
pub mod hfs;
pub mod lzfse;
pub mod pkg;
pub mod store;

use obuntu_macho::fat::parse_slices;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackageFormat {
    AppBundle,
    MachO,
    Dmg,
    Pkg,
    Zip,
    Tar,
    Unknown,
}

impl PackageFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AppBundle => "app-bundle",
            Self::MachO => "mach-o",
            Self::Dmg => "dmg",
            Self::Pkg => "pkg",
            Self::Zip => "zip",
            Self::Tar => "tar",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ExtractedPayload {
    pub format: PackageFormat,
    pub staging_dir: PathBuf,
    pub discovered_apps: Vec<PathBuf>,
    pub discovered_machos: Vec<PathBuf>,
}

/// Safely join an archive member path inside `root`, rejecting directory traversal (`..`).
pub fn safe_join(root: &Path, member: &str) -> Result<PathBuf, String> {
    let mut p = root.to_path_buf();
    for comp in Path::new(member).components() {
        match comp {
            Component::Normal(seg) => p.push(seg),
            Component::CurDir | Component::RootDir => {}
            _ => return Err(format!("refusing unsafe archive path: {member}")),
        }
    }
    Ok(p)
}

/// Write a file, directory, or symlink entry safely under `root`.
pub fn safe_write_entry(root: &Path, member: &str, mode: u32, body: &[u8]) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::{symlink, OpenOptionsExt, PermissionsExt};
    #[cfg(target_arch = "aarch64")]
    const O_NOFOLLOW: i32 = 0o100000;
    #[cfg(not(target_arch = "aarch64"))]
    const O_NOFOLLOW: i32 = 0o400000;

    let dest = safe_join(root, member)?;
    // A link from the package must not lead a later file out of `root`.
    let mut up = dest.parent();
    while let Some(dir) = up.filter(|d| *d != root && d.starts_with(root)) {
        if fs::symlink_metadata(dir).is_ok_and(|m| m.is_symlink()) {
            return Err(format!("refusing to write through a link: {member}"));
        }
        up = dir.parent();
    }
    match mode & 0o170000 {
        0o040000 => {
            if fs::symlink_metadata(&dest).is_ok_and(|m| m.is_symlink()) {
                return Err(format!("refusing to write through a link: {member}"));
            }
            fs::create_dir_all(&dest).map_err(|e| format!("{}: {e}", dest.display()))?;
        }
        0o120000 => {
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            if fs::symlink_metadata(&dest).is_err() {
                let target = String::from_utf8_lossy(body);
                symlink(target.as_ref(), &dest).map_err(|e| format!("{}: {e}", dest.display()))?;
            }
        }
        _ => {
            if fs::symlink_metadata(&dest).is_ok_and(|m| m.is_symlink()) {
                return Err(format!("refusing to write through a link: {member}"));
            }
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .custom_flags(O_NOFOLLOW)
                .open(&dest)
                .map_err(|e| format!("{}: {e}", dest.display()))?;
            file.write_all(body).map_err(|e| format!("{}: {e}", dest.display()))?;
            let perms = fs::Permissions::from_mode((mode & 0o755) | 0o600);
            let _ = file.set_permissions(perms);
        }
    }
    Ok(())
}

/// Auto-detect macOS distribution format from magic bytes + path structure (never guessing by extension alone).
pub fn detect_format(path: &Path) -> PackageFormat {
    if path.is_dir() {
        if path.join("Contents").join("Info.plist").is_file() {
            return PackageFormat::AppBundle;
        }
        return PackageFormat::Unknown;
    }
    let Ok(mut f) = File::open(path) else {
        return PackageFormat::Unknown;
    };
    // A disk image is known by its last 512 bytes. It starts with its first compressed piece, which
    // looks like a compressed archive, so this comes first.
    if f.seek(SeekFrom::End(-512)).is_ok() {
        let mut tail = [0u8; 4];
        if f.read_exact(&mut tail).is_ok() && &tail == b"koly" {
            return PackageFormat::Dmg;
        }
    }
    if f.rewind().is_err() {
        return PackageFormat::Unknown;
    }
    let mut head = [0u8; 512];
    let n = f.read(&mut head).unwrap_or(0);
    if n >= 4 {
        if &head[0..4] == b"xar!" {
            return PackageFormat::Pkg;
        }
        if &head[0..4] == b"PK\x03\x04" {
            return PackageFormat::Zip;
        }
        // Check Mach-O / Fat Universal magic
        let magic_be = u32::from_be_bytes([head[0], head[1], head[2], head[3]]);
        let magic_le = u32::from_le_bytes([head[0], head[1], head[2], head[3]]);
        if magic_le == 0xfeed_facf || magic_be == 0xcafe_babe || magic_be == 0xcafe_babf {
            if let Ok(all) = fs::read(path) {
                if parse_slices(&all).is_ok() {
                    return PackageFormat::MachO;
                }
            }
        }
        // Compressed tar or uncompressed ustar tar
        if head.starts_with(&[0x1f, 0x8b])
            || head.starts_with(b"BZh")
            || head.starts_with(&[0xfd, b'7', b'z', b'X', b'Z', 0])
            || head.starts_with(&[0x28, 0xb5, 0x2f, 0xfd])
            || (n >= 263 && &head[257..262] == b"ustar")
        {
            return PackageFormat::Tar;
        }
    }
    // Fallback check for extension `.dmg` raw HFS+/APFS
    if path.extension().and_then(|e| e.to_str()).map(|s| s.eq_ignore_ascii_case("dmg")).unwrap_or(false) {
        return PackageFormat::Dmg;
    }
    PackageFormat::Unknown
}

/// Extract any supported macOS distribution format into `staging_dir` and discover all `.app` bundles
/// and standalone Mach-O executables ready for install-time AOT compilation.
pub fn extract_package(input: &Path, staging_dir: &Path) -> Result<ExtractedPayload, String> {
    let format = detect_format(input);
    match format {
        PackageFormat::AppBundle => Ok(ExtractedPayload {
            format,
            staging_dir: input.to_path_buf(),
            discovered_apps: vec![input.to_path_buf()],
            discovered_machos: Vec::new(),
        }),
        PackageFormat::MachO => Ok(ExtractedPayload {
            format,
            staging_dir: input.parent().unwrap_or(Path::new(".")).to_path_buf(),
            discovered_apps: Vec::new(),
            discovered_machos: vec![input.to_path_buf()],
        }),
        PackageFormat::Dmg => {
            dmg::extract_dmg(input, staging_dir)?;
            let (apps, machos) = discover_targets(staging_dir);
            Ok(ExtractedPayload {
                format,
                staging_dir: staging_dir.to_path_buf(),
                discovered_apps: apps,
                discovered_machos: machos,
            })
        }
        PackageFormat::Pkg => {
            pkg::extract_pkg(input, staging_dir)?;
            let (apps, machos) = discover_targets(staging_dir);
            Ok(ExtractedPayload {
                format,
                staging_dir: staging_dir.to_path_buf(),
                discovered_apps: apps,
                discovered_machos: machos,
            })
        }
        PackageFormat::Zip => {
            archive::extract_zip(input, staging_dir)?;
            let (apps, machos) = discover_targets(staging_dir);
            Ok(ExtractedPayload {
                format,
                staging_dir: staging_dir.to_path_buf(),
                discovered_apps: apps,
                discovered_machos: machos,
            })
        }
        PackageFormat::Tar => {
            archive::extract_tar(input, staging_dir)?;
            let (apps, machos) = discover_targets(staging_dir);
            Ok(ExtractedPayload {
                format,
                staging_dir: staging_dir.to_path_buf(),
                discovered_apps: apps,
                discovered_machos: machos,
            })
        }
        PackageFormat::Unknown => Err(format!("unsupported macOS package format: {}", input.display())),
    }
}

fn discover_targets(dir: &Path) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let mut apps = Vec::new();
    let mut machos = Vec::new();
    walk_discover(dir, &mut apps, &mut machos, 0);
    (apps, machos)
}

fn walk_discover(dir: &Path, apps: &mut Vec<PathBuf>, machos: &mut Vec<PathBuf>, depth: usize) {
    if depth > 6 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            if p.extension().and_then(|e| e.to_str()) == Some("app") && p.join("Contents/Info.plist").is_file() {
                apps.push(p);
            } else {
                walk_discover(&p, apps, machos, depth + 1);
            }
        } else if p.is_file() && detect_format(&p) == PackageFormat::MachO {
            machos.push(p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brew::{parse_cask_json, parse_formula_json, sha256_bytes_hex};
    use crate::compress::{compress_zlib, decompress_zlib};

    #[test]
    fn a_disk_image_that_starts_like_an_archive_is_a_disk_image() {
        let tmp = std::env::temp_dir().join(format!("obuntu-detect-test-{}", std::process::id()));
        fs::create_dir_all(&tmp).unwrap();
        for magic in [&b"BZh9"[..], &[0x1f, 0x8b, 8, 0], b"PK\x03\x04", &[0xfd, b'7', b'z', b'X', b'Z', 0]] {
            let mut file = magic.to_vec();
            file.resize(2048, 0);
            let path = tmp.join("a");
            fs::write(&path, &file).unwrap();
            assert_ne!(detect_format(&path), PackageFormat::Dmg);
            file[2048 - 512..][..4].copy_from_slice(b"koly");
            fs::write(&path, &file).unwrap();
            assert_eq!(detect_format(&path), PackageFormat::Dmg);
        }
        fs::remove_dir_all(&tmp).unwrap();
    }

    #[test]
    fn nothing_is_written_through_a_link() {
        let tmp = std::env::temp_dir().join(format!("obuntu-link-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let (root, outside) = (tmp.join("root"), tmp.join("outside"));
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();
        safe_write_entry(&root, "out", 0o120777, outside.to_str().unwrap().as_bytes()).unwrap();
        assert!(safe_write_entry(&root, "out/file", 0o100644, b"x").is_err());
        assert!(!outside.join("file").exists());
        let victim = outside.join("victim.txt");
        fs::write(&victim, b"safe").unwrap();
        safe_write_entry(&root, "direct", 0o120777, victim.to_str().unwrap().as_bytes()).unwrap();
        assert!(safe_write_entry(&root, "direct", 0o100644, b"overwritten").is_err());
        assert_eq!(fs::read(&victim).unwrap(), b"safe");
        safe_write_entry(&root, "in/file", 0o100644, b"x").unwrap();
        assert_eq!(fs::read(root.join("in/file")).unwrap(), b"x");
        fs::remove_dir_all(&tmp).unwrap();
    }

    #[test]
    fn zlib_compress_roundtrip_and_cpio_extract_work() {
        let orig = b"Obuntu Mac AOT package pipeline zlib test payload";
        let comp = compress_zlib(orig).expect("compress");
        assert_eq!(decompress_zlib(&comp).expect("decompress"), orig);

        // Build a real ODC 070707 CPIO stream with a file + TRAILER!!!
        let mut cpio = Vec::new();
        let name = b"hello.txt\0";
        let body = b"from-pkg";
        let hdr = format!(
            "07070700000100000110064400000000000000000100000000000000000{:06o}{:011o}",
            name.len(),
            body.len()
        );
        cpio.extend_from_slice(hdr.as_bytes());
        cpio.extend_from_slice(name);
        cpio.extend_from_slice(body);
        let trailer = b"TRAILER!!!\0";
        let thdr = format!(
            "07070700000000000000000000000000000000000100000000000000000{:06o}{:011o}",
            trailer.len(),
            0
        );
        cpio.extend_from_slice(thdr.as_bytes());
        cpio.extend_from_slice(trailer);

        let tmp = std::env::temp_dir().join(format!("obuntu-cpio-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let n = pkg::extract_cpio(&cpio, &tmp).expect("extract cpio");
        assert_eq!(n, 1);
        assert_eq!(fs::read_to_string(tmp.join("hello.txt")).unwrap(), "from-pkg");
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn homebrew_cask_and_formula_json_parsing_resolves_arch_variations() {
        let cask_json = r#"{
            "token": "raycast",
            "name": ["Raycast"],
            "version": "1.90.0",
            "url": "https://releases.raycast.com/Raycast-x86_64.dmg",
            "sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "artifacts": [{"app": ["Raycast.app"]}],
            "variations": {
                "arm64_sequoia": {
                    "url": "https://releases.raycast.com/Raycast-arm64.dmg",
                    "sha256": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
                }
            }
        }"#;
        let arm_spec = parse_cask_json(cask_json, true).expect("arm64 cask");
        assert_eq!(arm_spec.token, "raycast");
        assert_eq!(arm_spec.download_url, "https://releases.raycast.com/Raycast-arm64.dmg");
        assert_eq!(arm_spec.artifacts, vec!["app:Raycast.app"]);

        let x64_spec = parse_cask_json(cask_json, false).expect("x64 cask");
        assert_eq!(x64_spec.download_url, "https://releases.raycast.com/Raycast-x86_64.dmg");

        let formula_json = r#"{
            "name": "jq",
            "versions": {"stable": "1.7.1"},
            "bottle": {
                "stable": {
                    "files": {
                        "arm64_sequoia": {
                            "url": "https://ghcr.io/v2/homebrew/core/jq/blobs/sha256:1234",
                            "sha256": "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"
                        }
                    }
                }
            }
        }"#;
        let fspec = parse_formula_json(formula_json, true).expect("formula");
        assert_eq!(fspec.token, "jq");
        assert!(fspec.download_url.contains("ghcr.io"));
        assert_eq!(sha256_bytes_hex(b"abc").len(), 64);
    }
}
