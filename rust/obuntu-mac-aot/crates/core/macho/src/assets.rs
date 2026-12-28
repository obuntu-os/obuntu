//! `.app` bundle inspector and `.nib` / `.storyboardc` / `Assets.car` (BOM) pre-indexer.

use crate::fat::{parse_head, FatSlice};
use crate::plist::{parse_plist, PlistValue};
use crate::{read_u32_be, read_u32_le, MachoError, Result};
use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct NibSummary {
    pub relative_path: String,
    pub format: String,
    pub object_count: u32,
    pub key_count: u32,
    pub class_count: u32,
    pub size_bytes: u64,
}

#[derive(Debug, Clone)]
pub struct AssetCatalogSummary {
    pub relative_path: String,
    pub version: u32,
    pub block_count: u32,
    pub var_count: u32,
    pub var_names: Vec<String>,
    pub size_bytes: u64,
}

#[derive(Debug, Clone)]
pub struct BundleBinary {
    pub relative_path: String,
    pub full_path: PathBuf,
    pub slices: Vec<FatSlice>,
    pub size_bytes: u64,
}

#[derive(Debug, Clone)]
pub struct BundleInspection {
    pub bundle_path: PathBuf,
    pub bundle_id: String,
    pub bundle_name: String,
    pub executable_name: String,
    pub short_version: String,
    pub min_macos: String,
    pub main_executable: PathBuf,
    pub main_slices: Vec<FatSlice>,
    pub frameworks_and_dylibs: Vec<BundleBinary>,
    pub nibs: Vec<NibSummary>,
    pub asset_catalogs: Vec<AssetCatalogSummary>,
    pub plist_strings: BTreeMap<String, String>,
}

/// Inspect a macOS `.app` bundle at install time: Info.plist, executables, embedded frameworks,
/// `.nib`/`.storyboardc`, and `Assets.car` catalogs.
pub fn inspect_app_bundle(bundle_path: &Path) -> Result<BundleInspection> {
    let contents = bundle_path.join("Contents");
    let plist_path = contents.join("Info.plist");
    let plist_bytes = fs::read(&plist_path)?;
    let plist = parse_plist(&plist_bytes)?;

    let bundle_id = plist
        .get_str("CFBundleIdentifier")
        .unwrap_or("unknown.bundle")
        .to_owned();
    let bundle_name = plist
        .get_str("CFBundleDisplayName")
        .filter(|n| !n.is_empty())
        .or_else(|| plist.get_str("CFBundleName").filter(|n| !n.is_empty()))
        .or_else(|| bundle_path.file_stem().and_then(|s| s.to_str()))
        .unwrap_or("Unknown")
        .to_owned();
    // Without a name for it (or with an empty one) the program is named like the app.
    let file_name = bundle_path.file_stem().and_then(|s| s.to_str()).unwrap_or(&bundle_name);
    let executable_name = plist.get_str("CFBundleExecutable").filter(|n| !n.is_empty()).unwrap_or(file_name).to_owned();
    let short_version = plist
        .get_str("CFBundleShortVersionString")
        .or_else(|| plist.get_str("CFBundleVersion"))
        .unwrap_or("0.0")
        .to_owned();
    let min_macos = plist
        .get_str("LSMinimumSystemVersion")
        .unwrap_or("11.0")
        .to_owned();

    let mut plist_strings = BTreeMap::new();
    if let Some(dict) = plist.as_dict() {
        for (k, v) in dict {
            match v {
                PlistValue::String(s) => {
                    plist_strings.insert(k.clone(), s.clone());
                }
                PlistValue::Integer(n) => {
                    plist_strings.insert(k.clone(), n.to_string());
                }
                PlistValue::Bool(b) => {
                    plist_strings.insert(k.clone(), b.to_string());
                }
                _ => {}
            }
        }
    }

    let main_executable = contents.join("MacOS").join(&executable_name);
    let main_slices = slices_of(&main_executable)?;

    let mut frameworks_and_dylibs = Vec::new();
    let fw_dir = contents.join("Frameworks");
    if fw_dir.is_dir() {
        scan_frameworks_dir(bundle_path, &fw_dir, &mut frameworks_and_dylibs);
    }

    let mut nibs = Vec::new();
    let mut asset_catalogs = Vec::new();
    let res_dir = contents.join("Resources");
    if res_dir.is_dir() {
        scan_resources_dir(bundle_path, &res_dir, &mut nibs, &mut asset_catalogs, 0);
    }

    Ok(BundleInspection {
        bundle_path: bundle_path.to_path_buf(),
        bundle_id,
        bundle_name,
        executable_name,
        short_version,
        min_macos,
        main_executable,
        main_slices,
        frameworks_and_dylibs,
        nibs,
        asset_catalogs,
        plist_strings,
    })
}

fn scan_frameworks_dir(root: &Path, dir: &Path, out: &mut Vec<BundleBinary>) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if path.is_file() && name.ends_with(".dylib") {
            if let Some(bin) = probe_macho_file(root, &path) {
                out.push(bin);
            }
        } else if path.is_dir() && name.ends_with(".framework") {
            let stem = name.trim_end_matches(".framework");
            let candidates = [
                path.join(stem),
                path.join("Versions").join("Current").join(stem),
                path.join("Versions").join("A").join(stem),
            ];
            for cand in candidates {
                if cand.is_file() {
                    if let Some(bin) = probe_macho_file(root, &cand) {
                        out.push(bin);
                        break;
                    }
                }
            }
        }
    }
}

/// The first 4 KiB say which architectures a file holds.
fn slices_of(path: &Path) -> Result<Vec<FatSlice>> {
    let file = fs::File::open(path)?;
    let whole = file.metadata()?.len();
    let mut head = Vec::with_capacity(4096);
    file.take(4096).read_to_end(&mut head)?;
    parse_head(&head, whole as usize)
}

fn probe_macho_file(root: &Path, path: &Path) -> Option<BundleBinary> {
    let meta = fs::metadata(path).ok()?;
    let slices = slices_of(path).ok()?;
    let rel = path
        .strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .into_owned();
    Some(BundleBinary {
        relative_path: rel,
        full_path: path.to_path_buf(),
        slices,
        size_bytes: meta.len(),
    })
}

fn scan_resources_dir(
    root: &Path,
    dir: &Path,
    nibs: &mut Vec<NibSummary>,
    cars: &mut Vec<AssetCatalogSummary>,
    depth: usize,
) {
    if depth > 4 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if path.is_dir() {
            if name.ends_with(".storyboardc") || name.ends_with(".nib") || name.ends_with(".lproj") {
                scan_resources_dir(root, &path, nibs, cars, depth + 1);
            }
        } else if path.is_file() {
            if name.ends_with(".nib") {
                if let Ok(summary) = index_nib_file(root, &path) {
                    nibs.push(summary);
                }
            } else if name.ends_with(".car") {
                if let Ok(summary) = index_car_file(root, &path) {
                    cars.push(summary);
                }
            }
        }
    }
}

/// Pre-index a compiled Apple `.nib` (`NIBArchive` or `bplist00` keyedarchive).
pub fn index_nib_file(root: &Path, path: &Path) -> Result<NibSummary> {
    let data = fs::read(path)?;
    let rel = path
        .strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .into_owned();
    if data.starts_with(b"NIBArchive") && data.len() >= 48 {
        let object_count = read_u32_le(&data, 18)?;
        let key_count = read_u32_le(&data, 26)?;
        let class_count = read_u32_le(&data, 42)?;
        return Ok(NibSummary {
            relative_path: rel,
            format: "NIBArchive".into(),
            object_count,
            key_count,
            class_count,
            size_bytes: data.len() as u64,
        });
    }
    if data.starts_with(b"bplist00") {
        let plist = parse_plist(&data)?;
        let obj_count = plist
            .as_dict()
            .and_then(|d| d.get("$objects"))
            .and_then(|v| if let PlistValue::Array(a) = v { Some(a.len() as u32) } else { None })
            .unwrap_or(0);
        return Ok(NibSummary {
            relative_path: rel,
            format: "NSKeyedArchiver".into(),
            object_count: obj_count,
            key_count: 0,
            class_count: 0,
            size_bytes: data.len() as u64,
        });
    }
    Err(MachoError::CorruptPlist(format!("unrecognized nib format: {rel}")))
}

/// Pre-index an Apple `Assets.car` (BOMStore v1) header and named variable table.
pub fn index_car_file(root: &Path, path: &Path) -> Result<AssetCatalogSummary> {
    let data = fs::read(path)?;
    let rel = path
        .strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .into_owned();
    if data.len() < 32 || !data.starts_with(b"BOMStore") {
        return Err(MachoError::CorruptPlist(format!("not a BOMStore Assets.car: {rel}")));
    }
    let version = read_u32_be(&data, 8)?;
    let block_count = read_u32_be(&data, 12)?;
    let vars_offset = read_u32_be(&data, 24)? as usize;
    let vars_length = read_u32_be(&data, 28)? as usize;

    let mut var_count = 0u32;
    let mut var_names = Vec::new();
    if vars_offset + 4 <= data.len() && vars_offset + vars_length <= data.len() {
        var_count = read_u32_be(&data, vars_offset)?;
        let mut cur = vars_offset + 4;
        let end = vars_offset + vars_length;
        for _ in 0..var_count.min(256) {
            if cur + 5 > end {
                break;
            }
            cur += 4; // block index
            let name_len = data[cur] as usize;
            cur += 1;
            if cur + name_len > end {
                break;
            }
            var_names.push(String::from_utf8_lossy(&data[cur..cur + name_len]).into_owned());
            cur += name_len;
        }
    }

    Ok(AssetCatalogSummary {
        relative_path: rel,
        version,
        block_count,
        var_count,
        var_names,
        size_bytes: data.len() as u64,
    })
}
