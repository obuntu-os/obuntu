//! Pure-Rust macOS `.app` bundle packager (cross-platform Linux & Windows).
//!
//! Creates complete, Apple App Store & Notarization–ready `.app` bundles:
//! - `Contents/Info.plist` (including `LSApplicationCategoryType`, `ITSAppUsesNonExemptEncryption`,
//!   `NSHumanReadableCopyright`, and `DTPlatform*`/`DTSDK*`/`DTXcode*` store metadata)
//! - `Contents/PkgInfo` (`APPL????`)
//! - `Contents/MacOS/<Name>` (ad-hoc or Apple CMS-signed Universal Fat Mach-O with XML+DER entitlements)
//! - `Contents/Resources/` + App Store multi-resolution `AppIcon.icns` (16/32/128/256/512/1024px `ic10`)
//! - `Contents/_CodeSignature/CodeResources` (Apple Code Signing Seal v2 bound into slot `-3`)
//! - Optional `<AppName>.app.dSYM` debug bundle

use crate::codesign::{self, AdHocSignOptions, CmsSigningIdentity, SliceSignatureInfo};
use crate::deflate::{crc32_update, zlib_compress_parallel};
use std::fs;
use std::path::{Path, PathBuf};

/// Configuration for packaging a macOS `.app` bundle.
#[derive(Debug, Clone)]
pub struct BundleConfig {
    pub app_name: String,
    pub bundle_id: String,
    pub version: String,
    pub short_version: String,
    pub min_macos: String,
    /// `LSApplicationCategoryType` (required for Mac App Store, e.g. `public.app-category.utilities`).
    pub category: String,
    pub copyright: String,
    /// Emit full Mac App Store metadata (`DTPlatform*`, `DTSDK*`, `ITSAppUsesNonExemptEncryption`),
    /// App Sandbox entitlements, Hardened Runtime (`CS_RUNTIME`), and 1024x1024 `ic10` `.icns`.
    pub app_store_mode: bool,
    pub hardened_runtime: bool,
    pub sandbox: bool,
    pub icon_path: Option<PathBuf>,
    pub cache_dir: Option<PathBuf>,
    pub resources: Vec<PathBuf>,
    /// Embedded `.dylib` / `.framework` libraries copied into `Contents/Frameworks/` and signed.
    pub embedded_dylibs: Vec<PathBuf>,
    pub adhoc_sign: bool,
    pub entitlements: Option<Vec<u8>>,
    pub cms_identity: Option<CmsSigningIdentity>,
    /// Optional unstripped Mach-O binary to store in `<AppName>.app.dSYM/Contents/Resources/DWARF/<Name>`.
    pub dsym_binary: Option<Vec<u8>>,
}

impl BundleConfig {
    pub fn new(app_name: impl Into<String>, bundle_id: impl Into<String>) -> Self {
        let name = app_name.into();
        Self {
            copyright: format!("Copyright © 2026 {name}. All rights reserved."),
            app_name: name,
            bundle_id: bundle_id.into(),
            version: "1".to_string(),
            short_version: "1.0.0".to_string(),
            min_macos: "14.0".to_string(),
            category: "public.app-category.utilities".to_string(),
            app_store_mode: false,
            hardened_runtime: true,
            sandbox: false,
            icon_path: None,
            cache_dir: None,
            resources: Vec::new(),
            embedded_dylibs: Vec::new(),
            adhoc_sign: true,
            entitlements: None,
            cms_identity: None,
            dsym_binary: None,
        }
    }
}

/// Result of packaging a `.app` bundle.
#[derive(Debug, Clone)]
pub struct BundleOutput {
    pub app_dir: PathBuf,
    pub executable_path: PathBuf,
    pub info_plist_path: PathBuf,
    pub code_resources_path: Option<PathBuf>,
    pub dsym_dir: Option<PathBuf>,
    pub signatures: Vec<SliceSignatureInfo>,
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Generate a valid Apple XML `Info.plist` compliant with Mac App Store & Gatekeeper rules.
pub fn render_info_plist(cfg: &BundleConfig, icon_file: Option<&str>) -> String {
    let icon_entry = match icon_file {
        Some(icon) => format!(
            "    <key>CFBundleIconFile</key>\n    <string>{}</string>\n",
            xml_escape(icon)
        ),
        None => String::new(),
    };
    let store_meta = if cfg.app_store_mode {
        format!(
            "    <key>BuildMachineOSBuild</key>\n    <string>23A344</string>\n\
             \x20   <key>DTCompiler</key>\n    <string>com.apple.compilers.llvm.clang.1_0</string>\n\
             \x20   <key>DTPlatformBuild</key>\n    <string>23A344</string>\n\
             \x20   <key>DTPlatformName</key>\n    <string>macosx</string>\n\
             \x20   <key>DTPlatformVersion</key>\n    <string>{min}</string>\n\
             \x20   <key>DTSDKBuild</key>\n    <string>23A344</string>\n\
             \x20   <key>DTSDKName</key>\n    <string>macosx{min}</string>\n\
             \x20   <key>DTXcode</key>\n    <string>1500</string>\n\
             \x20   <key>DTXcodeBuild</key>\n    <string>15A240d</string>\n\
             \x20   <key>ITSAppUsesNonExemptEncryption</key>\n    <false/>\n",
            min = xml_escape(&cfg.min_macos),
        )
    } else {
        "    <key>ITSAppUsesNonExemptEncryption</key>\n    <false/>\n".to_string()
    };

    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key>
    <string>en</string>
    <key>CFBundleDisplayName</key>
    <string>{name}</string>
    <key>CFBundleExecutable</key>
    <string>{name}</string>
    <key>CFBundleIdentifier</key>
    <string>{id}</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleName</key>
    <string>{name}</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>{short_ver}</string>
    <key>CFBundleSignature</key>
    <string>????</string>
    <key>CFBundleVersion</key>
    <string>{ver}</string>
{icon_entry}    <key>LSApplicationCategoryType</key>
    <string>{cat}</string>
    <key>LSMinimumSystemVersion</key>
    <string>{min_macos}</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>NSHumanReadableCopyright</key>
    <string>{copyright}</string>
    <key>NSPrincipalClass</key>
    <string>NSApplication</string>
{store_meta}</dict>
</plist>
"#,
        name = xml_escape(&cfg.app_name),
        id = xml_escape(&cfg.bundle_id),
        short_ver = xml_escape(&cfg.short_version),
        ver = xml_escape(&cfg.version),
        cat = xml_escape(&cfg.category),
        min_macos = xml_escape(&cfg.min_macos),
        copyright = xml_escape(&cfg.copyright),
    )
}

/// Package a compiled Mach-O executable (thin or Universal Fat) into `<out_dir>/<AppName>.app`.
pub fn package_app_bundle(
    out_dir: &Path,
    macho_bytes: &[u8],
    cfg: &BundleConfig,
) -> Result<BundleOutput, String> {
    let app_dir = out_dir.join(format!("{}.app", cfg.app_name));
    let contents = app_dir.join("Contents");
    let macos_dir = contents.join("MacOS");
    let resources_dir = contents.join("Resources");

    fs::create_dir_all(&macos_dir)
        .map_err(|e| format!("failed to create {}: {e}", macos_dir.display()))?;
    fs::create_dir_all(&resources_dir)
        .map_err(|e| format!("failed to create {}: {e}", resources_dir.display()))?;

    // Copy or synthesize multi-resolution App Store `.icns` icon (including 1024x1024 `ic10`)
    let icon_filename = if let Some(ref icon_src) = cfg.icon_path {
        let fname = icon_src
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("AppIcon.icns")
            .to_string();
        fs::copy(icon_src, resources_dir.join(&fname))
            .map_err(|e| format!("failed to copy icon {}: {e}", icon_src.display()))?;
        fname
    } else {
        let cached_icns = cfg
            .cache_dir
            .as_ref()
            .map(|c| c.join(format!("icns_{}.icns", cfg.app_name)));
        let icns = if let Some(ref cp) = cached_icns {
            if let Ok(existing) = fs::read(cp) {
                existing
            } else {
                let fresh = generate_default_icns(&cfg.app_name);
                let _ = fs::write(cp, &fresh);
                fresh
            }
        } else {
            generate_default_icns(&cfg.app_name)
        };
        fs::write(resources_dir.join("AppIcon.icns"), icns)
            .map_err(|e| format!("failed to write AppIcon.icns: {e}"))?;
        "AppIcon.icns".to_string()
    };

    for res in &cfg.resources {
        copy_resource_entry(res, &resources_dir)?;
    }

    // Copy & sign any embedded dylibs under Contents/Frameworks/
    if !cfg.embedded_dylibs.is_empty() {
        let fw_dir = contents.join("Frameworks");
        fs::create_dir_all(&fw_dir)
            .map_err(|e| format!("failed to create {}: {e}", fw_dir.display()))?;
        for lib_src in &cfg.embedded_dylibs {
            let fname = lib_src
                .file_name()
                .and_then(|s| s.to_str())
                .ok_or_else(|| format!("invalid embedded dylib path: {}", lib_src.display()))?;
            let dst = fw_dir.join(fname);
            let raw = fs::read(lib_src)
                .map_err(|e| format!("failed to read embedded dylib {}: {e}", lib_src.display()))?;
            if cfg.adhoc_sign || cfg.cms_identity.is_some() {
                let dylib_id = format!("{}.{}", cfg.bundle_id, fname.trim_end_matches(".dylib"));
                let opts = AdHocSignOptions {
                    identifier: &dylib_id,
                    info_plist: None,
                    code_resources: None,
                    entitlements: None,
                    hardened_runtime: cfg.hardened_runtime || cfg.app_store_mode,
                    cms_identity: cfg.cms_identity.as_ref(),
                };
                let (signed, _) = codesign::sign_macho_adhoc(&raw, &opts)?;
                fs::write(&dst, &signed)
                    .map_err(|e| format!("failed to write signed dylib {}: {e}", dst.display()))?;
            } else {
                fs::write(&dst, &raw)
                    .map_err(|e| format!("failed to copy dylib {}: {e}", dst.display()))?;
            }
            set_executable_bit(&dst)?;
        }
    }

    let info_plist = render_info_plist(cfg, Some(&icon_filename));
    let info_plist_path = contents.join("Info.plist");
    fs::write(&info_plist_path, info_plist.as_bytes())
        .map_err(|e| format!("failed to write Info.plist: {e}"))?;
    fs::write(contents.join("PkgInfo"), b"APPL????")
        .map_err(|e| format!("failed to write PkgInfo: {e}"))?;

    // Build CodeResources v2 seal and effective entitlements (App Sandbox in store/sandbox mode)
    let default_ent_bytes = if cfg.entitlements.is_none() && (cfg.app_store_mode || cfg.sandbox) {
        Some(codesign::default_app_store_entitlements(true, true).into_bytes())
    } else {
        None
    };
    let effective_ent = cfg
        .entitlements
        .as_deref()
        .or(default_ent_bytes.as_deref());

    let (final_macho, signatures, code_resources_path) = if cfg.adhoc_sign || cfg.cms_identity.is_some() {
        let cr_bytes = codesign::generate_code_resources_v2(&app_dir)?;
        let opts = AdHocSignOptions {
            identifier: &cfg.bundle_id,
            info_plist: Some(info_plist.as_bytes()),
            code_resources: Some(&cr_bytes),
            entitlements: effective_ent,
            hardened_runtime: cfg.hardened_runtime || cfg.app_store_mode,
            cms_identity: cfg.cms_identity.as_ref(),
        };
        let (signed, infos) = codesign::sign_macho_adhoc(macho_bytes, &opts)?;
        codesign::verify_macho_signature(&signed)?;
        (
            signed,
            infos,
            Some(contents.join("_CodeSignature").join("CodeResources")),
        )
    } else {
        (macho_bytes.to_vec(), Vec::new(), None)
    };

    let executable_path = macos_dir.join(&cfg.app_name);
    fs::write(&executable_path, &final_macho)
        .map_err(|e| format!("failed to write executable {}: {e}", executable_path.display()))?;
    set_executable_bit(&executable_path)?;

    let dsym_dir = if let Some(ref dsym_bytes) = cfg.dsym_binary {
        let dsym_root = out_dir.join(format!("{}.app.dSYM", cfg.app_name));
        let dwarf_dir = dsym_root.join("Contents").join("Resources").join("DWARF");
        fs::create_dir_all(&dwarf_dir)
            .map_err(|e| format!("failed to create dSYM dir {}: {e}", dwarf_dir.display()))?;
        let dsym_plist = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
             <plist version=\"1.0\"><dict>\n\
             <key>CFBundleDevelopmentRegion</key><string>English</string>\n\
             <key>CFBundleIdentifier</key><string>com.apple.xcode.dsym.{}</string>\n\
             <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>\n\
             <key>CFBundlePackageType</key><string>dSYM</string>\n\
             <key>CFBundleSignature</key><string>????</string>\n\
             <key>CFBundleShortVersionString</key><string>{}</string>\n\
             <key>CFBundleVersion</key><string>{}</string>\n\
             </dict></plist>\n",
            xml_escape(&cfg.bundle_id),
            xml_escape(&cfg.short_version),
            xml_escape(&cfg.version),
        );
        fs::write(dsym_root.join("Contents").join("Info.plist"), dsym_plist)
            .map_err(|e| format!("failed to write dSYM Info.plist: {e}"))?;
        fs::write(dwarf_dir.join(&cfg.app_name), dsym_bytes)
            .map_err(|e| format!("failed to write dSYM DWARF payload: {e}"))?;
        Some(dsym_root)
    } else {
        None
    };

    Ok(BundleOutput {
        app_dir,
        executable_path,
        info_plist_path,
        code_resources_path,
        dsym_dir,
        signatures,
    })
}

fn copy_resource_entry(src: &Path, dst_dir: &Path) -> Result<(), String> {
    let name = src
        .file_name()
        .ok_or_else(|| format!("resource path has no file name: {}", src.display()))?;
    let dst = dst_dir.join(name);
    if src.is_dir() {
        fs::create_dir_all(&dst)
            .map_err(|e| format!("failed to create resource subdir {}: {e}", dst.display()))?;
        let entries = fs::read_dir(src)
            .map_err(|e| format!("failed to read resource dir {}: {e}", src.display()))?;
        for entry in entries.flatten() {
            copy_resource_entry(&entry.path(), &dst)?;
        }
    } else {
        fs::copy(src, &dst)
            .map_err(|e| format!("failed to copy resource {} -> {}: {e}", src.display(), dst.display()))?;
    }
    Ok(())
}

#[cfg(unix)]
fn set_executable_bit(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let mut perms = fs::metadata(path)
        .map_err(|e| format!("metadata failed for {}: {e}", path.display()))?
        .permissions();
    perms.set_mode(0o755);
    fs::set_permissions(path, perms)
        .map_err(|e| format!("chmod failed for {}: {e}", path.display()))
}

#[cfg(not(unix))]
fn set_executable_bit(_path: &Path) -> Result<(), String> {
    Ok(())
}

/// Generate a full Apple App Store–compliant multi-resolution `.icns` container containing
/// 16x16 (`icp4`), 32x32 (`icp5`), 128x128 (`ic07`), 256x256 (`ic08`), 512x512 (`ic09`),
/// and 1024x1024 (`ic10`) compressed RGBA PNG icons in parallel (zero `sqrt`, zero external crates).
pub fn generate_default_icns(seed_name: &str) -> Vec<u8> {
    let mut hash: u32 = 2166136261;
    for b in seed_name.as_bytes() {
        hash ^= *b as u32;
        hash = hash.wrapping_mul(16777619);
    }
    let r0 = 40u8.wrapping_add((hash & 0x7f) as u8) as f32;
    let g0 = 90u8.wrapping_add(((hash >> 8) & 0x7f) as u8) as f32;
    let b0 = 150u8.wrapping_add(((hash >> 16) & 0x5f) as u8) as f32;

    const SLOTS: &[(&[u8; 4], u32)] = &[
        (b"icp4", 16),
        (b"icp5", 32),
        (b"ic07", 128),
        (b"ic08", 256),
        (b"ic09", 512),
        (b"ic10", 1024),
    ];

    let rendered: Vec<(&[u8; 4], Vec<u8>)> = std::thread::scope(|scope| {
        let handles: Vec<_> = SLOTS
            .iter()
            .map(|&(tag, size)| {
                scope.spawn(move || (tag, render_icon_png_fast(size, r0, g0, b0)))
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });

    let payload_len: usize = rendered.iter().map(|(_, p)| 8 + p.len()).sum();
    let total_len = (8 + payload_len) as u32;
    let mut out = Vec::with_capacity(total_len as usize);
    out.extend_from_slice(b"icns");
    out.extend_from_slice(&total_len.to_be_bytes());
    for (tag, png) in rendered {
        let chunk_len = (8 + png.len()) as u32;
        out.extend_from_slice(tag);
        out.extend_from_slice(&chunk_len.to_be_bytes());
        out.extend_from_slice(&png);
    }
    out
}

/// Ultra-fast integer-math rounded-squircle RGBA icon renderer with transparent-row fast-skip,
/// PNG Paeth filtering, and parallel Dynamic-Huffman zlib compression.
fn render_icon_png_fast(size: u32, r0: f32, g0: f32, b0: f32) -> Vec<u8> {
    let s = size as usize;
    let row_bytes = s * 4;
    let mut raw = vec![0u8; s * (1 + row_bytes)];
    let mut prev_row = vec![0u8; row_bytes];
    let mut cur_row = vec![0u8; row_bytes];

    // Fixed-point coordinates in [-1024, +1024] (10-bit fractional precision, zero per-pixel floats!)
    const SCALE: i64 = 1024;
    const LIMIT: i64 = 901; // 0.88 * 1024
    const CORNER: i64 = 635; // 0.62 * 1024
    const CORNER_R2: i64 = (LIMIT - CORNER) * (LIMIT - CORNER);
    const RING_IN2: i64 = 338 * 338; // (0.33 * 1024)^2
    const RING_OUT2: i64 = 522 * 522; // (0.51 * 1024)^2

    let s_minus_1 = (size.saturating_sub(1)).max(1) as i64;
    let r0_i = (r0 * 256.0) as i32;
    let g0_i = (g0 * 256.0) as i32;
    let b0_i = (b0 * 256.0) as i32;

    // Precompute horizontal dx (fixed-point) and fx (0..=256) once!
    let mut dx_lut = vec![0i64; s];
    let mut fx_lut = vec![0i32; s];
    for x in 0..s {
        let num = (2 * (x as i64) - s_minus_1).abs();
        dx_lut[x] = (num * SCALE) / s_minus_1;
        fx_lut[x] = (((x as i64) * 256) / s_minus_1) as i32;
    }

    let mut prev_all_zero = true;
    for y in 0..s {
        let row_out = y * (1 + row_bytes);
        let dy = ((2 * (y as i64) - s_minus_1).abs() * SCALE) / s_minus_1;
        if dy > LIMIT {
            if prev_all_zero {
                // `raw` is already zero-initialized -> filter 0 (None) + all-zero scanline in O(1)!
                continue;
            }
            // Transition row back to transparent: filter 0 + zeros, clear prev_row
            prev_row.fill(0);
            prev_all_zero = true;
            continue;
        }
        prev_all_zero = false;
        let dy2 = dy * dy;
        let dy_corner = dy > CORNER;
        let dy_c2 = if dy_corner { (dy - CORNER) * (dy - CORNER) } else { 0 };
        let fy = (((y as i64) * 256) / s_minus_1) as i32; // 0..=256
        let r_base = r0_i - ((r0_i * fy * 90) >> 16); // r0 * (1 - 0.35*fy)
        let g_add = 55 * fy; // 55 * fy in 8.8 fixed point

        for x in 0..s {
            let o = x * 4;
            let dx = dx_lut[x];
            if dx > LIMIT || (dy_corner && dx > CORNER && ((dx - CORNER) * (dx - CORNER) + dy_c2) > CORNER_R2) {
                cur_row[o..o + 4].copy_from_slice(&[0, 0, 0, 0]);
                continue;
            }
            let dist2 = dx * dx + dy2;
            if (RING_IN2..=RING_OUT2).contains(&dist2) {
                cur_row[o..o + 4].copy_from_slice(&[240, 246, 255, 255]);
            } else {
                let fx = fx_lut[x];
                let r = ((r_base + 45 * fx) >> 8).clamp(0, 255) as u8;
                let g = ((g0_i - ((g0_i * fx) >> 10) + g_add) >> 8).clamp(0, 255) as u8;
                let b = (((b0_i * (218 + ((38 * fx) >> 8))) >> 16)).clamp(0, 255) as u8;
                cur_row[o] = r;
                cur_row[o + 1] = g;
                cur_row[o + 2] = b;
                cur_row[o + 3] = 255;
            }
        }

        // PNG Filter 4 (Paeth) — collapses 2D linear gradients to near-zero residuals!
        raw[row_out] = 4;
        let dst = &mut raw[row_out + 1..row_out + 1 + row_bytes];
        for i in 0..4 {
            dst[i] = cur_row[i].wrapping_sub(prev_row[i]);
        }
        for i in 4..row_bytes {
            let a = cur_row[i - 4];
            let b = prev_row[i];
            let c = prev_row[i - 4];
            dst[i] = cur_row[i].wrapping_sub(paeth_predictor(a, b, c));
        }
        std::mem::swap(&mut prev_row, &mut cur_row);
    }

    let zlib = zlib_compress_parallel(&raw);
    let mut png = Vec::with_capacity(zlib.len() + 64);
    png.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&size.to_be_bytes());
    ihdr.extend_from_slice(&size.to_be_bytes());
    ihdr.push(8);
    ihdr.push(6);
    ihdr.push(0);
    ihdr.push(0);
    ihdr.push(0);
    push_png_chunk(&mut png, b"IHDR", &ihdr);
    push_png_chunk(&mut png, b"IDAT", &zlib);
    push_png_chunk(&mut png, b"IEND", &[]);
    png
}

#[inline(always)]
fn paeth_predictor(a: u8, b: u8, c: u8) -> u8 {
    let p = (a as i32) + (b as i32) - (c as i32);
    let pa = (p - (a as i32)).abs();
    let pb = (p - (b as i32)).abs();
    let pc = (p - (c as i32)).abs();
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

fn push_png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc = crc32_update(0xffff_ffff, kind);
    crc = crc32_update(crc, data) ^ 0xffff_ffff;
    out.extend_from_slice(&crc.to_be_bytes());
}
