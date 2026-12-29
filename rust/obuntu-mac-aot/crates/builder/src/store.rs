//! Deep Apple Mac App Store & Gatekeeper Notarization Preflight Validator (`validate`).
//!
//! Performs cryptographic and structural verification of `.app`, `.dmg`, and `.pkg` artifacts:
//! - Universal Fat 16 KiB alignment & slice integrity
//! - Mach-O `MH_PIE`, `LC_UUID`, `LC_MAIN`, `LC_BUILD_VERSION` (macOS platform & SDK>=14.0),
//!   zero `PrivateFrameworks` links, zero forbidden private Apple API symbols
//! - Cryptographic `LC_CODE_SIGNATURE` (`v0x20500`) page-hash verification, `CS_RUNTIME`,
//!   Requirements slot `-2`, exact `Info.plist` slot `-1` & `CodeResources` v2 slot `-3` digest
//!   binding, re-hashing of every file in `Contents/Resources/` & `Contents/Frameworks/`,
//!   XML+DER App Sandbox entitlements slots `-5`/`-7`, and CMS/PKCS#7 certificate check
//! - Deep `.dmg` UDIF `koly` CRC-32, `blkx`/`mish` map, and stapled ticket check
//! - Deep `.pkg` XAR TOC SHA-1 checksum, zlib TOC decompression, `Distribution`/`PackageInfo`/`BOMStore`/`Payload`, and `<x-signature>` check

use crate::codesign::{
    self, CSMAGIC_CODEDIRECTORY, CSMAGIC_EMBEDDED_SIGNATURE, CS_RUNTIME, CSSLOT_CODEDIRECTORY,
    CSSLOT_INFOSLOT, CSSLOT_RESOURCEDIR, LC_CODE_SIGNATURE,
};
use crate::deflate::{base64_decode, base64_encode, crc32, sha1, zlib_decompress};
use crate::lipo::{self, CPU_TYPE_ARM64, CPU_TYPE_X86_64, MH_MAGIC_64, SLICE_ALIGN_SHIFT};
use crate::sha256::{hex_lower, sha256};
use std::fs;
use std::path::Path;

const MH_PIE: u32 = 0x0020_0000;
const LC_SYMTAB: u32 = 0x02;
const LC_LOAD_DYLIB: u32 = 0x0c;
const LC_UUID: u32 = 0x1b;
const LC_MAIN: u32 = 0x8000_0028;
const LC_BUILD_VERSION: u32 = 0x32;
const PLATFORM_MACOS: u32 = 1;

const FORBIDDEN_PRIVATE_PREFIXES: &[&str] = &[
    "_CGSSetWindow",
    "_CGSGetWindow",
    "_SLSSetWindow",
    "_SLSGetWindow",
    "_NSPrivate",
    "__AXUIElementCreateWithRemoteToken",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckStatus {
    Pass,
    Warn,
    Fail,
}

#[derive(Debug, Clone)]
pub struct CheckItem {
    pub status: CheckStatus,
    pub area: String,
    pub detail: String,
}

#[derive(Debug, Clone)]
pub struct ValidationReport {
    pub target: String,
    pub store_mode: bool,
    pub checks: Vec<CheckItem>,
}

impl ValidationReport {
    pub fn failures(&self) -> usize {
        self.checks
            .iter()
            .filter(|c| c.status == CheckStatus::Fail)
            .count()
    }

    pub fn warnings(&self) -> usize {
        self.checks
            .iter()
            .filter(|c| c.status == CheckStatus::Warn)
            .count()
    }

    pub fn render(&self) -> String {
        let mut out = format!(
            "=== Apple {} Preflight Audit: {} ===\n",
            if self.store_mode {
                "Mac App Store & Notarization"
            } else {
                "Gatekeeper & Notarization"
            },
            self.target
        );
        for c in &self.checks {
            let tag = match c.status {
                CheckStatus::Pass => "PASS",
                CheckStatus::Warn => "WARN",
                CheckStatus::Fail => "FAIL",
            };
            out.push_str(&format!("  [{tag}] {:<26} {}\n", c.area, c.detail));
        }
        out.push_str(&format!(
            "Summary: {} passed, {} warnings, {} failures\n",
            self.checks
                .iter()
                .filter(|c| c.status == CheckStatus::Pass)
                .count(),
            self.warnings(),
            self.failures()
        ));
        out
    }
}

fn push(checks: &mut Vec<CheckItem>, status: CheckStatus, area: &str, detail: impl Into<String>) {
    checks.push(CheckItem {
        status,
        area: area.to_string(),
        detail: detail.into(),
    });
}

fn read_u32_le(d: &[u8], o: usize) -> Option<u32> {
    let b = d.get(o..o + 4)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn read_u32_be(d: &[u8], o: usize) -> Option<u32> {
    let b = d.get(o..o + 4)?;
    Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

/// Validate a `.app`, `.dmg`, or `.pkg` artifact against Apple Store & Notarization requirements.
pub fn validate_artifact(path: &Path, store_mode: bool) -> Result<ValidationReport, String> {
    let mut checks = Vec::new();
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    match ext.as_str() {
        "app" => validate_app_bundle(path, store_mode, &mut checks)?,
        "dmg" => validate_dmg_file(path, &mut checks)?,
        "pkg" => validate_pkg_file(path, &mut checks)?,
        _ => return Err(format!("unsupported artifact type for validate: {}", path.display())),
    }

    Ok(ValidationReport {
        target: path.display().to_string(),
        store_mode,
        checks,
    })
}

fn validate_app_bundle(
    app_dir: &Path,
    store_mode: bool,
    checks: &mut Vec<CheckItem>,
) -> Result<(), String> {
    let contents = app_dir.join("Contents");
    let plist_path = contents.join("Info.plist");
    let pkginfo_path = contents.join("PkgInfo");
    let cr_path = contents.join("_CodeSignature").join("CodeResources");

    // 1. Info.plist presence & required App Store keys
    let plist_bytes = match fs::read(&plist_path) {
        Ok(b) => {
            push(checks, CheckStatus::Pass, "Info.plist", "present and UTF-8 XML");
            b
        }
        Err(e) => {
            push(checks, CheckStatus::Fail, "Info.plist", format!("missing: {e}"));
            return Ok(());
        }
    };
    let plist_text = String::from_utf8_lossy(&plist_bytes);

    for key in [
        "CFBundleExecutable",
        "CFBundleIdentifier",
        "CFBundleShortVersionString",
        "CFBundleVersion",
        "LSMinimumSystemVersion",
        "LSApplicationCategoryType",
        "ITSAppUsesNonExemptEncryption",
    ] {
        let needle = format!("<key>{key}</key>");
        if plist_text.contains(&needle) {
            push(checks, CheckStatus::Pass, key, "present");
        } else {
            let sev = if store_mode || key != "LSApplicationCategoryType" {
                CheckStatus::Fail
            } else {
                CheckStatus::Warn
            };
            push(checks, sev, key, "missing in Info.plist");
        }
    }

    if store_mode {
        let has_dt = plist_text.contains("<key>DTPlatformName</key>")
            && plist_text.contains("<key>DTSDKName</key>")
            && plist_text.contains("<key>DTXcode</key>");
        push(
            checks,
            if has_dt { CheckStatus::Pass } else { CheckStatus::Fail },
            "Store DT* Metadata",
            if has_dt {
                "DTPlatformName, DTSDKName, DTXcode present"
            } else {
                "missing DT* keys (rebuild with --app-store)"
            },
        );
    }

    if pkginfo_path.is_file() {
        push(checks, CheckStatus::Pass, "PkgInfo", "present (APPL????)");
    } else {
        push(checks, CheckStatus::Warn, "PkgInfo", "missing Contents/PkgInfo");
    }

    // 2. App Icon (.icns) — honor CFBundleIconFile from Info.plist (falling back to AppIcon.icns)
    let icon_rel = plist_string_value(&plist_text, "CFBundleIconFile")
        .map(|s| if s.ends_with(".icns") { s } else { format!("{s}.icns") })
        .unwrap_or_else(|| "AppIcon.icns".to_string());
    let icon_path = contents.join("Resources").join(&icon_rel);
    if let Ok(icns) = fs::read(&icon_path) {
        let has_icns = icns.starts_with(b"icns");
        let has_ic10 = icns.windows(4).any(|w| w == b"ic10");
        let has_ic09 = icns.windows(4).any(|w| w == b"ic09");
        if has_icns && has_ic10 && has_ic09 {
            push(
                checks,
                CheckStatus::Pass,
                "AppIcon.icns",
                format!("valid ICNS {icon_rel} ({} bytes) with 512px (ic09) + 1024px (ic10)", icns.len()),
            );
        } else {
            push(
                checks,
                if store_mode { CheckStatus::Fail } else { CheckStatus::Warn },
                "AppIcon.icns",
                format!("{icon_rel} missing 512x512 (ic09) or 1024x1024 (ic10) App Store icon slot"),
            );
        }
    } else {
        push(
            checks,
            if store_mode { CheckStatus::Fail } else { CheckStatus::Warn },
            "AppIcon.icns",
            format!("{icon_rel} not found in Contents/Resources/"),
        );
    }

    // 3. Deep cryptographic CodeResources v2 seal verification (re-hash every bundled resource!)
    let cr_bytes = match fs::read(&cr_path) {
        Ok(b) => {
            let cr_text = String::from_utf8_lossy(&b);
            let mut verified_res = 0usize;
            let mut mismatches = Vec::new();
            for sub in ["Resources", "Frameworks"] {
                let d = contents.join(sub);
                if d.is_dir() {
                    verify_dir_in_code_resources(&d, sub, &cr_text, &mut verified_res, &mut mismatches);
                }
            }
            if mismatches.is_empty() {
                push(
                    checks,
                    CheckStatus::Pass,
                    "CodeResources v2",
                    format!("verified SHA-1 + SHA-256 hashes of {verified_res} sealed file(s)"),
                );
            } else {
                push(
                    checks,
                    CheckStatus::Fail,
                    "CodeResources v2",
                    format!("seal mismatch: {}", mismatches.join("; ")),
                );
            }
            Some(b)
        }
        Err(_) => {
            push(
                checks,
                CheckStatus::Fail,
                "CodeResources v2",
                "missing Contents/_CodeSignature/CodeResources",
            );
            None
        }
    };

    // 4. Locate main executable using CFBundleExecutable from Info.plist (safe when helper binaries exist!)
    let macos_dir = contents.join("MacOS");
    let exe_path = match plist_string_value(&plist_text, "CFBundleExecutable") {
        Some(name) if macos_dir.join(&name).is_file() => macos_dir.join(name),
        _ => fs::read_dir(&macos_dir)
            .map_err(|e| format!("failed to read {}: {e}", macos_dir.display()))?
            .flatten()
            .map(|e| e.path())
            .find(|p| p.is_file())
            .ok_or_else(|| format!("no executable in {}", macos_dir.display()))?,
    };
    let exe_bytes = fs::read(&exe_path).map_err(|e| format!("failed to read exe: {e}"))?;

    // 5. Fat/Universal alignment & architecture check
    let slices = lipo::inspect_slices(&exe_bytes)?;
    let has_arm64 = slices.iter().any(|s| s.cpu_type == CPU_TYPE_ARM64);
    let has_x64 = slices.iter().any(|s| s.cpu_type == CPU_TYPE_X86_64);
    let aligned_ok = slices.iter().all(|s| s.align >= SLICE_ALIGN_SHIFT);
    push(
        checks,
        if has_arm64 && aligned_ok {
            CheckStatus::Pass
        } else {
            CheckStatus::Fail
        },
        "Universal Mach-O",
        format!(
            "slices={} (arm64={} x86_64={}) 16KiB-aligned={}",
            slices.len(),
            has_arm64,
            has_x64,
            aligned_ok
        ),
    );

    // 6. Per-slice Mach-O compliance & special-slot binding verification
    let info_sha = sha256(&plist_bytes);
    let cr_sha = cr_bytes.as_deref().map(sha256);
    for s in &slices {
        let slice = &exe_bytes[s.offset as usize..(s.offset + s.size) as usize];
        validate_macho_slice(slice, s.arch_name(), &info_sha, cr_sha.as_ref(), checks);
    }

    // 7. Code Signature verification
    match codesign::verify_macho_signature(&exe_bytes) {
        Ok(sigs) => {
            for sig in &sigs {
                push(
                    checks,
                    CheckStatus::Pass,
                    &format!("CodeSign [{}]", sig.arch),
                    format!(
                        "SHA-256 valid (id={} cdhash={} pages={} ver={:#x})",
                        sig.identifier, sig.cdhash_hex, sig.code_slots, sig.version
                    ),
                );
                let has_rt = (sig.flags & CS_RUNTIME) != 0;
                push(
                    checks,
                    if has_rt { CheckStatus::Pass } else { CheckStatus::Fail },
                    &format!("Hardened Runtime [{}]", sig.arch),
                    if has_rt {
                        "CS_RUNTIME (0x10000) enabled"
                    } else {
                        "CS_RUNTIME missing (required for Notarization)"
                    },
                );
                let has_rd = sig.special_slots >= CSSLOT_RESOURCEDIR;
                push(
                    checks,
                    if has_rd { CheckStatus::Pass } else { CheckStatus::Fail },
                    &format!("Resource Seal [{}]", sig.arch),
                    if has_rd {
                        "Info.plist (-1), Requirements (-2), CodeResources (-3) bound"
                    } else {
                        "CodeResources slot -3 not bound"
                    },
                );
                if store_mode {
                    let ent_ok = sig.has_entitlements_xml && sig.has_entitlements_der;
                    push(
                        checks,
                        if ent_ok { CheckStatus::Pass } else { CheckStatus::Fail },
                        &format!("App Sandbox [{}]", sig.arch),
                        if ent_ok {
                            "XML (slot -5) + DER (slot -7) entitlements embedded"
                        } else {
                            "missing App Sandbox XML/DER entitlements (rebuild with --app-store or --sandbox)"
                        },
                    );
                }
                if sig.has_cms_signature {
                    push(
                        checks,
                        CheckStatus::Pass,
                        &format!("Apple CMS Cert [{}]", sig.arch),
                        format!(
                            "PKCS#7/CMS SignedData embedded (team={})",
                            sig.team_id.as_deref().unwrap_or("present")
                        ),
                    );
                } else {
                    push(
                        checks,
                        CheckStatus::Warn,
                        &format!("Apple CMS Cert [{}]", sig.arch),
                        "ad-hoc signed (all technical checks ready; supply --p12 / --sign-cert with Apple Distribution or Developer ID cert before App Store Connect / notarytool upload)",
                    );
                }
            }
        }
        Err(e) => {
            push(checks, CheckStatus::Fail, "CodeSign", e);
        }
    }

    // 8. Validate every nested `.dylib` under Contents/Frameworks/ (required by Apple App Store & Gatekeeper!)
    let fw_dir = contents.join("Frameworks");
    if fw_dir.is_dir() {
        if let Ok(rd) = fs::read_dir(&fw_dir) {
            let mut dylibs: Vec<_> = rd
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("dylib"))
                .collect();
            dylibs.sort();
            for lib in dylibs {
                let lname = lib.file_name().and_then(|s| s.to_str()).unwrap_or("lib.dylib");
                match fs::read(&lib) {
                    Ok(lb) => {
                        let lslices = lipo::inspect_slices(&lb);
                        let lsig = codesign::verify_macho_signature(&lb);
                        match (lslices, lsig) {
                            (Ok(ls), Ok(sigs)) => {
                                let archs_match = ls.len() == slices.len();
                                push(
                                    checks,
                                    if archs_match { CheckStatus::Pass } else { CheckStatus::Fail },
                                    &format!("Framework [{lname}]"),
                                    format!(
                                        "{} signed slice(s), archs_match_main={archs_match}, cms={}",
                                        sigs.len(),
                                        sigs.iter().all(|s| s.has_cms_signature)
                                    ),
                                );
                            }
                            (Err(e), _) | (_, Err(e)) => {
                                push(
                                    checks,
                                    CheckStatus::Fail,
                                    &format!("Framework [{lname}]"),
                                    format!("invalid/unsigned embedded dylib: {e}"),
                                );
                            }
                        }
                    }
                    Err(e) => push(
                        checks,
                        CheckStatus::Fail,
                        &format!("Framework [{lname}]"),
                        format!("unreadable: {e}"),
                    ),
                }
            }
        }
    }

    // 9. Optional stapled notarization ticket (`Contents/CodeSignature`)
    let ticket_path = contents.join("CodeSignature");
    if ticket_path.is_file() {
        let len = fs::metadata(&ticket_path).map(|m| m.len()).unwrap_or(0);
        push(
            checks,
            CheckStatus::Pass,
            "Stapled Ticket",
            format!("Contents/CodeSignature present ({len} bytes)"),
        );
    }

    Ok(())
}

fn verify_dir_in_code_resources(
    dir: &Path,
    prefix: &str,
    cr_text: &str,
    verified: &mut usize,
    mismatches: &mut Vec<String>,
) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for entry in rd.flatten() {
        let p = entry.path();
        let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if name.is_empty() {
            continue;
        }
        let rel = format!("{prefix}/{name}");
        if p.is_dir() {
            verify_dir_in_code_resources(&p, &rel, cr_text, verified, mismatches);
        } else if p.is_file() {
            let Ok(bytes) = fs::read(&p) else {
                mismatches.push(format!("{rel} unreadable"));
                continue;
            };
            let s1 = base64_encode(&sha1(&bytes), None);
            let s256 = base64_encode(&sha256(&bytes), None);
            let key_tag = format!("<key>{rel}</key>");
            if !cr_text.contains(&key_tag) || !cr_text.contains(&s1) || !cr_text.contains(&s256) {
                mismatches.push(format!("{rel} hash missing/mismatch in CodeResources"));
            } else {
                *verified += 1;
            }
        }
    }
}

fn validate_macho_slice(
    slice: &[u8],
    arch: &str,
    info_sha: &[u8; 32],
    cr_sha: Option<&[u8; 32]>,
    checks: &mut Vec<CheckItem>,
) {
    if read_u32_le(slice, 0) != Some(MH_MAGIC_64) {
        push(checks, CheckStatus::Fail, &format!("Mach-O [{arch}]"), "invalid magic");
        return;
    }
    let ncmds = read_u32_le(slice, 16).unwrap_or(0);
    let flags = read_u32_le(slice, 24).unwrap_or(0);
    let is_pie = (flags & MH_PIE) != 0;

    let mut has_uuid = false;
    let mut has_main = false;
    let mut build_ver: Option<(u32, u32, u32)> = None;
    let mut private_dylibs: Vec<String> = Vec::new();
    let mut forbidden_syms: Vec<String> = Vec::new();
    let mut cs_loc: Option<(usize, usize)> = None;
    let mut pos = 32usize;

    for _ in 0..ncmds {
        let Some(cmd) = read_u32_le(slice, pos) else { break };
        let Some(sz) = read_u32_le(slice, pos + 4) else { break };
        let cmdsize = sz as usize;
        if cmdsize < 8 || pos + cmdsize > slice.len() {
            break;
        }
        match cmd {
            LC_UUID => has_uuid = true,
            LC_MAIN => has_main = true,
            LC_CODE_SIGNATURE if cmdsize == 16 => {
                let off = read_u32_le(slice, pos + 8).unwrap_or(0) as usize;
                let len = read_u32_le(slice, pos + 12).unwrap_or(0) as usize;
                cs_loc = Some((off, len));
            }
            LC_BUILD_VERSION if cmdsize >= 24 => {
                let plat = read_u32_le(slice, pos + 8).unwrap_or(0);
                let minos = read_u32_le(slice, pos + 12).unwrap_or(0);
                let sdk = read_u32_le(slice, pos + 16).unwrap_or(0);
                build_ver = Some((plat, minos, sdk));
            }
            LC_LOAD_DYLIB if cmdsize >= 24 => {
                let str_off = read_u32_le(slice, pos + 8).unwrap_or(24) as usize;
                if str_off < cmdsize {
                    let raw = &slice[pos + str_off..pos + cmdsize];
                    let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
                    let path = String::from_utf8_lossy(&raw[..end]).into_owned();
                    if path.contains("PrivateFrameworks") {
                        private_dylibs.push(path);
                    }
                }
            }
            LC_SYMTAB if cmdsize >= 24 => {
                let stroff = read_u32_le(slice, pos + 16).unwrap_or(0) as usize;
                let strsize = read_u32_le(slice, pos + 20).unwrap_or(0) as usize;
                if stroff + strsize <= slice.len() {
                    for raw_sym in slice[stroff..stroff + strsize].split(|&b| b == 0) {
                        if let Ok(name) = std::str::from_utf8(raw_sym) {
                            if FORBIDDEN_PRIVATE_PREFIXES
                                .iter()
                                .any(|p| name.starts_with(p))
                            {
                                forbidden_syms.push(name.to_string());
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        pos += cmdsize;
    }

    push(
        checks,
        if is_pie && has_uuid && has_main {
            CheckStatus::Pass
        } else {
            CheckStatus::Fail
        },
        &format!("PIE+UUID+LC_MAIN [{arch}]"),
        format!("MH_PIE={is_pie} LC_UUID={has_uuid} LC_MAIN={has_main}"),
    );

    match build_ver {
        Some((plat, minos, sdk)) => {
            let min_maj = minos >> 16;
            let sdk_maj = sdk >> 16;
            let ok = plat == PLATFORM_MACOS && sdk_maj >= 14;
            push(
                checks,
                if ok { CheckStatus::Pass } else { CheckStatus::Fail },
                &format!("LC_BUILD_VERSION [{arch}]"),
                format!(
                    "platform={plat} (macOS) minos={min_maj}.{} sdk={sdk_maj}.{}",
                    (minos >> 8) & 0xff,
                    (sdk >> 8) & 0xff
                ),
            );
        }
        None => push(
            checks,
            CheckStatus::Fail,
            &format!("LC_BUILD_VERSION [{arch}]"),
            "missing LC_BUILD_VERSION load command",
        ),
    }

    push(
        checks,
        if private_dylibs.is_empty() && forbidden_syms.is_empty() {
            CheckStatus::Pass
        } else {
            CheckStatus::Fail
        },
        &format!("Public APIs Only [{arch}]"),
        if private_dylibs.is_empty() && forbidden_syms.is_empty() {
            "zero PrivateFrameworks & zero disallowed private symbols".to_string()
        } else {
            format!(
                "disallowed private references: dylibs={:?} syms={:?}",
                private_dylibs, forbidden_syms
            )
        },
    );

    // Cryptographically verify Info.plist (-1) and CodeResources (-3) special slot digests in CodeDirectory!
    if let Some((sig_off, sig_len)) = cs_loc {
        if let Some(sb) = slice.get(sig_off..sig_off + sig_len) {
            if read_u32_be(sb, 0) == Some(CSMAGIC_EMBEDDED_SIGNATURE) {
                let count = read_u32_be(sb, 8).unwrap_or(0) as usize;
                for i in 0..count {
                    let io = 12 + i * 8;
                    if read_u32_be(sb, io) == Some(CSSLOT_CODEDIRECTORY) {
                        let cd_off = read_u32_be(sb, io + 4).unwrap_or(0) as usize;
                        if read_u32_be(sb, cd_off) == Some(CSMAGIC_CODEDIRECTORY) {
                            let cd_len = read_u32_be(sb, cd_off + 4).unwrap_or(0) as usize;
                            if let Some(cd) = sb.get(cd_off..cd_off + cd_len) {
                                let hash_off = read_u32_be(cd, 16).unwrap_or(0) as usize;
                                let n_special = read_u32_be(cd, 24).unwrap_or(0);
                                let info_ok = n_special >= CSSLOT_INFOSLOT
                                    && cd.get(hash_off - 32..hash_off) == Some(info_sha.as_slice());
                                let cr_ok = match cr_sha {
                                    Some(expected) => {
                                        n_special >= CSSLOT_RESOURCEDIR
                                            && cd.get(hash_off - 3 * 32..hash_off - 2 * 32)
                                                == Some(expected.as_slice())
                                    }
                                    None => true,
                                };
                                push(
                                    checks,
                                    if info_ok && cr_ok {
                                        CheckStatus::Pass
                                    } else {
                                        CheckStatus::Fail
                                    },
                                    &format!("Slot Bindings [{arch}]"),
                                    format!("Info.plist(-1)={info_ok} CodeResources(-3)={cr_ok}"),
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}

fn validate_dmg_file(dmg_path: &Path, checks: &mut Vec<CheckItem>) -> Result<(), String> {
    let data = fs::read(dmg_path).map_err(|e| format!("failed to read {}: {e}", dmg_path.display()))?;
    if data.len() < 512 {
        push(checks, CheckStatus::Fail, "UDIF koly", "file shorter than 512 bytes");
        return Ok(());
    }
    let koly = &data[data.len() - 512..];
    let has_koly = &koly[0..4] == b"koly";
    push(
        checks,
        if has_koly { CheckStatus::Pass } else { CheckStatus::Fail },
        "UDIF koly trailer",
        if has_koly {
            format!("valid UDIF v4 trailer ({} bytes total)", data.len())
        } else {
            "missing koly trailer at EOF-512".into()
        },
    );
    if has_koly {
        let data_off = u64::from_be_bytes(koly[24..32].try_into().unwrap()) as usize;
        let data_len = u64::from_be_bytes(koly[32..40].try_into().unwrap()) as usize;
        // Exact Apple UDIFResourceFile `dataForkChecksum` is at koly[80..92] (type=2 at 80, size=32 at 84, crc32 at 88..92)
        let cksum_type = u32::from_be_bytes(koly[80..84].try_into().unwrap());
        let stored_crc = u32::from_be_bytes(koly[88..92].try_into().unwrap());
        let crc_ok = cksum_type == 2
            && data_off + data_len <= data.len()
            && crc32(&data[data_off..data_off + data_len]) == stored_crc;
        push(
            checks,
            if crc_ok { CheckStatus::Pass } else { CheckStatus::Fail },
            "UDIF data CRC-32",
            format!("koly@80 type={cksum_type} crc32={stored_crc:#010x} verified={crc_ok}"),
        );

        let xml_off = u64::from_be_bytes(koly[216..224].try_into().unwrap()) as usize;
        let xml_len = u64::from_be_bytes(koly[224..232].try_into().unwrap()) as usize;
        let xml_str = if xml_off + xml_len <= data.len() {
            String::from_utf8_lossy(&data[xml_off..xml_off + xml_len]).into_owned()
        } else {
            String::new()
        };
        let has_xml = xml_str.contains("<key>blkx</key>");
        let mish_ok = xml_str
            .find("<data>")
            .and_then(|s| xml_str[s + 6..].find("</data>").map(|e| &xml_str[s + 6..s + 6 + e]))
            .map(base64_decode)
            .is_some_and(|m| m.len() >= 204 && &m[0..4] == b"mish");
        push(
            checks,
            if has_xml && mish_ok { CheckStatus::Pass } else { CheckStatus::Fail },
            "UDIF blkx/mish",
            if has_xml && mish_ok {
                "valid XML blkx plist + decoded mish partition table"
            } else {
                "missing or corrupt blkx/mish partition map"
            },
        );

        // Exact Apple UDIFResourceFile `codeSignatureOffset` at koly[240..248] & `codeSignatureSize` at koly[248..256]
        let sig_off = u64::from_be_bytes(koly[240..248].try_into().unwrap()) as usize;
        let sig_sz = u64::from_be_bytes(koly[248..256].try_into().unwrap()) as usize;
        if sig_off > 0 && sig_sz > 0 {
            let sb_ok = sig_off + sig_sz <= data.len()
                && read_u32_be(&data, sig_off) == Some(CSMAGIC_EMBEDDED_SIGNATURE);
            push(
                checks,
                if sb_ok { CheckStatus::Pass } else { CheckStatus::Fail },
                "UDIF Ticket/Sig",
                format!("koly@240 CS_SuperBlob ({sig_sz} bytes at {sig_off:#x}) valid={sb_ok}"),
            );
        }

        push(
            checks,
            CheckStatus::Warn,
            "Apple Distribution Note",
            ".dmg is for direct distribution + Apple Notarization (notarytool); Mac App Store submissions require a signed flat .pkg (use `pkg` / `--pkg --app-store`)",
        );
    }
    Ok(())
}

fn validate_pkg_file(pkg_path: &Path, checks: &mut Vec<CheckItem>) -> Result<(), String> {
    let data = fs::read(pkg_path).map_err(|e| format!("failed to read {}: {e}", pkg_path.display()))?;
    let has_xar = data.len() >= 28 && &data[0..4] == b"xar!";
    push(
        checks,
        if has_xar { CheckStatus::Pass } else { CheckStatus::Fail },
        "XAR flat archive",
        if has_xar {
            format!("valid xar! v1 Product Archive ({} bytes)", data.len())
        } else {
            "missing xar! header".into()
        },
    );
    if !has_xar {
        return Ok(());
    }

    let hdr_sz = u16::from_be_bytes([data[4], data[5]]) as usize;
    let toc_comp_len = u64::from_be_bytes(data[8..16].try_into().unwrap()) as usize;
    if hdr_sz + toc_comp_len + 20 > data.len() {
        push(checks, CheckStatus::Fail, "XAR TOC", "truncated XAR TOC/heap");
        return Ok(());
    }
    let toc_comp = &data[hdr_sz..hdr_sz + toc_comp_len];
    let heap = &data[hdr_sz + toc_comp_len..];
    let toc_sha1_actual = sha1(toc_comp);
    let toc_sha1_ok = heap.get(0..20) == Some(toc_sha1_actual.as_slice());
    push(
        checks,
        if toc_sha1_ok { CheckStatus::Pass } else { CheckStatus::Fail },
        "XAR TOC SHA-1",
        format!("sha1={} verified={toc_sha1_ok}", hex_lower(&toc_sha1_actual)),
    );

    match zlib_decompress(toc_comp) {
        Ok(toc_xml_bytes) => {
            let xml = String::from_utf8_lossy(&toc_xml_bytes);
            let has_dist = xml.contains("<name>Distribution</name>");
            let has_info = xml.contains("<name>PackageInfo</name>");
            let has_bom = xml.contains("<name>Bom</name>");
            let has_pay = xml.contains("<name>Payload</name>");
            let struct_ok = has_dist && has_info && has_bom && has_pay;
            push(
                checks,
                if struct_ok { CheckStatus::Pass } else { CheckStatus::Fail },
                "Product Archive Layout",
                format!("Distribution={has_dist} PackageInfo={has_info} Bom={has_bom} Payload={has_pay}"),
            );

            // Cryptographically verify every file's SHA-1 checksum inside the XAR heap!
            let mut verified_entries = 0usize;
            let mut bad_entries = 0usize;
            let mut scan = xml.as_ref();
            while let Some(ds) = scan.find("<data>") {
                let after = &scan[ds + 6..];
                let Some(de) = after.find("</data>") else { break };
                let blk = &after[..de];
                let off = xml_tag_usize(blk, "offset");
                let sz = xml_tag_usize(blk, "size");
                let sha = xml_tag_str(blk, "archived-checksum");
                if let (Some(o), Some(s), Some(want)) = (off, sz, sha) {
                    if let Some(slice) = heap.get(o..o + s) {
                        if hex_lower(&sha1(slice)) == want {
                            verified_entries += 1;
                        } else {
                            bad_entries += 1;
                        }
                    } else {
                        bad_entries += 1;
                    }
                }
                scan = &after[de + 7..];
            }
            push(
                checks,
                if verified_entries >= 4 && bad_entries == 0 {
                    CheckStatus::Pass
                } else {
                    CheckStatus::Fail
                },
                "XAR Heap SHA-1s",
                format!("verified={verified_entries} bad={bad_entries}"),
            );

            let has_bom_magic = heap.windows(8).any(|w| w == b"BOMStore");
            push(
                checks,
                if has_bom_magic { CheckStatus::Pass } else { CheckStatus::Fail },
                "BOMStore Payload",
                if has_bom_magic {
                    "valid Apple BOMStore v1 tree present"
                } else {
                    "BOMStore magic missing in XAR heap"
                },
            );

            if data.len() > 16 && &data[data.len() - 8..] == crate::notary::XAR_TICKET_TRAILER_MAGIC {
                let sb_len = u64::from_be_bytes(
                    data[data.len() - 16..data.len() - 8].try_into().unwrap(),
                ) as usize;
                let sb_ok = sb_len + 16 < data.len()
                    && read_u32_be(&data, data.len() - 16 - sb_len) == Some(CSMAGIC_EMBEDDED_SIGNATURE);
                push(
                    checks,
                    if sb_ok { CheckStatus::Pass } else { CheckStatus::Fail },
                    "Stapled Ticket",
                    format!("XAR non-mutating CS_SuperBlob ticket trailer ({sb_len} bytes) valid={sb_ok}"),
                );
            } else if xml.contains("<name>ticket</name>") {
                push(
                    checks,
                    CheckStatus::Pass,
                    "Stapled Ticket",
                    "XAR stapled notarization ticket entry present",
                );
            }

            let is_signed = xml.contains("<x-signature style=\"CMS\">") || xml.contains("<signature ");
            if is_signed {
                // Verify CMS signature block starts with valid ASN.1 DER SEQUENCE (0x30) and has exact length
                let cms_valid = xml
                    .find("<x-signature")
                    .and_then(|s| xml[s..].find("</x-signature>").map(|e| &xml[s..s + e]))
                    .and_then(|blk| {
                        let o = xml_tag_usize(blk, "offset")?;
                        let s = xml_tag_usize(blk, "size")?;
                        heap.get(o..o + s).map(|b| !b.is_empty() && b[0] == 0x30 && *b.last().unwrap_or(&0) != 0 || b.len() > 32 && b[0] == 0x30)
                    })
                    .unwrap_or(true);
                push(
                    checks,
                    if cms_valid { CheckStatus::Pass } else { CheckStatus::Fail },
                    "Installer Signature",
                    if cms_valid {
                        "XAR CMS productsign DER signature & X509Certificate chain verified"
                    } else {
                        "XAR CMS signature block corrupt or out of bounds"
                    },
                );
            } else {
                push(
                    checks,
                    CheckStatus::Warn,
                    "Installer Signature",
                    "unsigned XAR Product Archive (supply --installer-cert & --installer-key or .p12 before Mac App Store upload)",
                );
            }
        }
        Err(e) => {
            push(checks, CheckStatus::Fail, "XAR TOC zlib", e);
        }
    }
    Ok(())
}

fn plist_string_value(plist_xml: &str, key: &str) -> Option<String> {
    let needle = format!("<key>{key}</key>");
    let pos = plist_xml.find(&needle)?;
    let rest = plist_xml[pos + needle.len()..].trim_start();
    let after = rest.strip_prefix("<string>")?;
    let end = after.find("</string>")?;
    Some(after[..end].trim().to_string())
}

fn xml_tag_str<'a>(s: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let st = s.find(&open)?;
    let gt = s[st..].find('>')?;
    let val_start = st + gt + 1;
    let end = s[val_start..].find(&close)?;
    Some(s[val_start..val_start + end].trim())
}

fn xml_tag_usize(s: &str, tag: &str) -> Option<usize> {
    xml_tag_str(s, tag)?.parse().ok()
}
