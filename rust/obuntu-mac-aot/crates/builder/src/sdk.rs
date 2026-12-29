//! Clean-room macOS 14.0 SDK generator (`ObuntuMacOSX.sdk`).
//!
//! Auto-generates Apple TBD v4 link stubs (`.tbd`) directly from `obuntu-mac-aot`'s live
//! ABI symbol table and registered Objective-C class registry (or a serialized inventory file
//! for standalone cross-platform use on Windows/Linux), paired with clean-room C/ObjC/Metal
//! headers and Clang/Swift module maps.

use crate::headers;
use crate::sha256::{hex_lower, sha256};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::Path;

pub const SDK_VERSION: &str = "14.0";
const SDK_STAMP_FILE: &str = ".obuntu-sdk-stamp";

/// Read the cached SDK fingerprint stamp (used by `driver.rs` for fast cache invalidation).
pub fn read_sdk_stamp(sdk_dir: &Path) -> String {
    fs::read_to_string(sdk_dir.join(SDK_STAMP_FILE))
        .unwrap_or_else(|_| SDK_VERSION.to_string())
}

/// Raw ABI symbol and Objective-C class inventory fed into the SDK generator.
#[derive(Debug, Clone, Default)]
pub struct SymbolInventory {
    pub symbols: BTreeSet<String>,
    pub objc_classes: BTreeSet<String>,
}

impl SymbolInventory {
    /// Construct from iterators (e.g. `abi_host::symbol_table().keys()` and `all_registered_classes()`).
    pub fn from_live<S, C, SStr, CStr>(symbols: S, classes: C) -> Self
    where
        S: IntoIterator<Item = SStr>,
        C: IntoIterator<Item = CStr>,
        SStr: Into<String>,
        CStr: Into<String>,
    {
        let mut inv = Self::default();
        for s in symbols {
            let name = s.into();
            if !name.is_empty() {
                inv.symbols.insert(name);
            }
        }
        for c in classes {
            let name = c.into();
            if !name.is_empty() {
                inv.objc_classes.insert(name);
            }
        }
        inv
    }

    /// Load a previously saved `abi-inventory.txt` file (cross-platform Windows/Linux SDK rebuilds).
    pub fn load_from_file(path: &Path) -> Result<Self, String> {
        let text = fs::read_to_string(path)
            .map_err(|e| format!("failed to read inventory {}: {e}", path.display()))?;
        let mut inv = Self::default();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(cls) = line.strip_prefix("CLASS:") {
                inv.objc_classes.insert(cls.to_string());
            } else if let Some(sym) = line.strip_prefix("SYM:") {
                inv.symbols.insert(sym.to_string());
            } else {
                inv.symbols.insert(line.to_string());
            }
        }
        Ok(inv)
    }

    /// Save this inventory to `abi-inventory.txt` so it can be reused on Windows or CI hosts.
    pub fn save_to_file(&self, path: &Path) -> Result<(), String> {
        let mut out = String::with_capacity((self.symbols.len() + self.objc_classes.len()) * 32);
        out.push_str("# Obuntu Mac AOT ABI Symbol & Objective-C Class Inventory\n");
        for c in &self.objc_classes {
            out.push_str("CLASS:");
            out.push_str(c);
            out.push('\n');
        }
        for s in &self.symbols {
            out.push_str("SYM:");
            out.push_str(s);
            out.push('\n');
        }
        fs::write(path, out)
            .map_err(|e| format!("failed to write inventory {}: {e}", path.display()))
    }

    /// Baseline clean-room inventory used when `obuntu-mac-sdk` is invoked standalone without a live runtime.
    pub fn builtin_baseline() -> Self {
        let mut inv = Self::default();
        for &s in BASELINE_LIBSYSTEM_SYMBOLS {
            inv.symbols.insert(s.to_string());
        }
        for &s in BASELINE_LIBOBJC_SYMBOLS {
            inv.symbols.insert(s.to_string());
        }
        for &s in BASELINE_FRAMEWORK_SYMBOLS {
            inv.symbols.insert(s.to_string());
        }
        for &c in BASELINE_OBJC_CLASSES {
            inv.objc_classes.insert(c.to_string());
        }
        inv
    }
}

/// Statistics returned after generating an `ObuntuMacOSX.sdk` directory.
#[derive(Debug, Clone)]
pub struct SdkSummary {
    pub total_symbols: usize,
    pub total_objc_classes: usize,
    pub tbd_files: usize,
    pub header_files: usize,
    pub frameworks: Vec<String>,
}

#[derive(Debug, Default)]
struct LibraryBucket<'a> {
    install_name: String,
    rel_paths: Vec<String>,
    symbols: Vec<&'a str>,
    objc_classes: Vec<&'a str>,
    reexports: Vec<String>,
}

fn compute_sdk_stamp(merged: &SymbolInventory) -> String {
    let hdr_fp = headers::headers_fingerprint_bytes();
    let mut buf = Vec::with_capacity(
        64 + merged.symbols.len() * 20 + merged.objc_classes.len() * 16,
    );
    buf.extend_from_slice(b"obuntu-sdk-v2:");
    buf.extend_from_slice(SDK_VERSION.as_bytes());
    buf.extend_from_slice(&hdr_fp);
    for c in &merged.objc_classes {
        buf.extend_from_slice(c.as_bytes());
        buf.push(0);
    }
    buf.push(1);
    for s in &merged.symbols {
        buf.extend_from_slice(s.as_bytes());
        buf.push(0);
    }
    hex_lower(&sha256(&buf))
}

/// Generate a complete clean-room `ObuntuMacOSX.sdk` at `out_dir`.
pub fn generate_sdk(out_dir: &Path, live_inventory: &SymbolInventory) -> Result<SdkSummary, String> {
    fs::create_dir_all(out_dir)
        .map_err(|e| format!("failed to create SDK dir {}: {e}", out_dir.display()))?;

    // Merge live inventory with baseline C11/POSIX/libm/Darwin/Rust-std exports that
    // `obuntu-mac-aot` resolves natively through `abi_host` + host libc/libm/libc++.
    let mut merged = SymbolInventory::builtin_baseline();
    for s in &live_inventory.symbols {
        merged.symbols.insert(s.clone());
    }
    for c in &live_inventory.objc_classes {
        merged.objc_classes.insert(c.clone());
    }

    // Extract any `_OBJC_CLASS_$_*` entries from symbols into `objc_classes` so ld64.lld exports
    // class, metaclass, and EH type symbols cleanly from TBD `objc-classes:`.
    let class_syms: Vec<String> = merged
        .symbols
        .iter()
        .filter_map(|s| {
            s.strip_prefix("_OBJC_CLASS_$_")
                .or_else(|| s.strip_prefix("_OBJC_METACLASS_$_"))
                .map(|c| c.to_string())
        })
        .collect();
    for c in class_syms {
        if !c.is_empty() {
            merged.objc_classes.insert(c);
        }
    }

    let mut buckets = build_standard_buckets();
    let mut frameworks = Vec::new();
    let mut tbd_files = 0usize;
    for (key, bucket) in &buckets {
        if bucket.install_name.starts_with("/System/Library/Frameworks/") {
            frameworks.push(key.clone());
        }
        tbd_files += bucket.rel_paths.len();
    }

    // Ultra-fast warm check: if `.obuntu-sdk-stamp` matches and sentinel files exist, skip all 189 disk I/Os!
    let stamp = compute_sdk_stamp(&merged);
    let stamp_path = out_dir.join(SDK_STAMP_FILE);
    if out_dir.join("SDKSettings.json").is_file()
        && out_dir.join("usr").join("lib").join("libSystem.B.tbd").is_file()
    {
        if let Ok(existing_stamp) = fs::read_to_string(&stamp_path) {
            if existing_stamp.trim() == stamp {
                return Ok(SdkSummary {
                    total_symbols: merged.symbols.len(),
                    total_objc_classes: merged.objc_classes.len(),
                    tbd_files,
                    header_files: headers::all_header_entries().len(),
                    frameworks,
                });
            }
        }
    }

    // Partition symbols across dylibs and frameworks by borrowing `&str` (zero String clones!).
    // Because `merged.symbols` is a BTreeSet, pushing preserves strict sorted order with O(1) appends!
    for sym in &merged.symbols {
        if sym.starts_with("_OBJC_CLASS_$_")
            || sym.starts_with("_OBJC_METACLASS_$_")
            || sym.starts_with("_OBJC_EHTYPE_$_")
        {
            continue;
        }
        let target = classify_symbol(sym);
        if let Some(b) = buckets.get_mut(target) {
            b.symbols.push(sym.as_str());
        } else if let Some(b) = buckets.get_mut("libSystem.B") {
            b.symbols.push(sym.as_str());
        }
    }

    for cls in &merged.objc_classes {
        let target = classify_objc_class(cls);
        if let Some(b) = buckets.get_mut(target) {
            b.objc_classes.push(cls.as_str());
        } else if let Some(b) = buckets.get_mut("Foundation") {
            b.objc_classes.push(cls.as_str());
        }
    }

    if let Some(sys) = buckets.get_mut("libSystem.B") {
        if sys.symbols.binary_search(&"dyld_stub_binder").is_err() {
            sys.symbols.push("dyld_stub_binder");
            sys.symbols.sort_unstable();
        }
    }

    // Pre-create all unique TBD parent directories once on main thread
    let mut dirs = HashSet::new();
    for bucket in buckets.values() {
        for rel in &bucket.rel_paths {
            if let Some(p) = Path::new(rel).parent() {
                if !p.as_os_str().is_empty() && dirs.insert(p.to_path_buf()) {
                    fs::create_dir_all(out_dir.join(p))
                        .map_err(|e| format!("failed to create {}: {e}", p.display()))?;
                }
            }
        }
    }

    let bucket_list: Vec<&LibraryBucket<'_>> = buckets.values().collect();
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .min(8);
    let chunk_sz = bucket_list.len().div_ceil(threads).max(1);

    // Render + write all TBD v4 files AND all headers + metadata CONCURRENTLY!
    let merged_ref = &merged;
    let stamp_ref = &stamp;
    let header_files = std::thread::scope(|scope| -> Result<usize, String> {
        let h_headers = scope.spawn(|| headers::emit_all_headers(out_dir));
        let h_meta = scope.spawn(move || -> Result<(), String> {
            fs::write(out_dir.join("SDKSettings.json"), SDK_SETTINGS_JSON)
                .map_err(|e| format!("failed to write SDKSettings.json: {e}"))?;
            fs::write(out_dir.join("SDKSettings.plist"), SDK_SETTINGS_PLIST)
                .map_err(|e| format!("failed to write SDKSettings.plist: {e}"))?;
            merged_ref.save_to_file(&out_dir.join("abi-inventory.txt"))?;
            Ok(())
        });

        let tbd_handles: Vec<_> = bucket_list
            .chunks(chunk_sz)
            .map(|batch| {
                scope.spawn(move || -> Result<(), String> {
                    for bucket in batch {
                        let content = render_tbd_v4(bucket);
                        let bytes = content.as_bytes();
                        for rel in &bucket.rel_paths {
                            let full = out_dir.join(rel);
                            fs::write(&full, bytes)
                                .map_err(|e| format!("failed to write {}: {e}", full.display()))?;
                        }
                    }
                    Ok(())
                })
            })
            .collect();

        for h in tbd_handles {
            h.join().unwrap()?;
        }
        h_meta.join().unwrap()?;
        let hdr_count = h_headers.join().unwrap()?;
        fs::write(&stamp_path, stamp_ref)
            .map_err(|e| format!("failed to write SDK stamp: {e}"))?;
        Ok(hdr_count)
    })?;

    Ok(SdkSummary {
        total_symbols: merged.symbols.len(),
        total_objc_classes: merged.objc_classes.len(),
        tbd_files,
        header_files,
        frameworks,
    })
}

#[inline(always)]
fn push_yaml_single_quoted(out: &mut String, s: &str) {
    out.push('\'');
    if !s.as_bytes().contains(&b'\'') {
        out.push_str(s);
    } else {
        for ch in s.chars() {
            if ch == '\'' {
                out.push_str("''");
            } else {
                out.push(ch);
            }
        }
    }
    out.push('\'');
}

fn render_tbd_v4(bucket: &LibraryBucket<'_>) -> String {
    let mut out = String::with_capacity(512 + bucket.symbols.len() * 28 + bucket.objc_classes.len() * 22);
    out.push_str("--- !tapi-tbd\n");
    out.push_str("tbd-version:     4\n");
    out.push_str("targets:         [ x86_64-macos, arm64-macos ]\n");
    out.push_str("install-name:    ");
    push_yaml_single_quoted(&mut out, &bucket.install_name);
    out.push('\n');

    if !bucket.reexports.is_empty() {
        out.push_str("reexported-libraries:\n");
        out.push_str("  - targets:     [ x86_64-macos, arm64-macos ]\n");
        out.push_str("    libraries:   [ ");
        for (i, lib) in bucket.reexports.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            push_yaml_single_quoted(&mut out, lib);
        }
        out.push_str(" ]\n");
    }

    if !bucket.symbols.is_empty() || !bucket.objc_classes.is_empty() {
        out.push_str("exports:\n");
        out.push_str("  - targets:     [ x86_64-macos, arm64-macos ]\n");
        if !bucket.symbols.is_empty() {
            out.push_str("    symbols:     [\n");
            let len = bucket.symbols.len();
            for (i, sym) in bucket.symbols.iter().enumerate() {
                out.push_str("      ");
                push_yaml_single_quoted(&mut out, sym);
                if i + 1 < len {
                    out.push(',');
                }
                out.push('\n');
            }
            out.push_str("    ]\n");
        }
        if !bucket.objc_classes.is_empty() {
            out.push_str("    objc-classes: [\n");
            let len = bucket.objc_classes.len();
            for (i, cls) in bucket.objc_classes.iter().enumerate() {
                out.push_str("      ");
                push_yaml_single_quoted(&mut out, cls);
                if i + 1 < len {
                    out.push(',');
                }
                out.push('\n');
            }
            out.push_str("    ]\n");
        }
    }

    out.push_str("...\n");
    out
}

fn add_dylib<'a>(
    map: &mut BTreeMap<String, LibraryBucket<'a>>,
    key: &str,
    install_name: &str,
    rels: &[&str],
    reexports: &[&str],
) {
    map.insert(
        key.to_string(),
        LibraryBucket {
            install_name: install_name.to_string(),
            rel_paths: rels.iter().map(|s| s.to_string()).collect(),
            symbols: Vec::new(),
            objc_classes: Vec::new(),
            reexports: reexports.iter().map(|s| s.to_string()).collect(),
        },
    );
}

fn add_framework<'a>(
    map: &mut BTreeMap<String, LibraryBucket<'a>>,
    name: &str,
    version: &str,
    reexports: &[&str],
) {
    let install_name =
        format!("/System/Library/Frameworks/{name}.framework/Versions/{version}/{name}");
    let rel_top = format!("System/Library/Frameworks/{name}.framework/{name}.tbd");
    let rel_ver =
        format!("System/Library/Frameworks/{name}.framework/Versions/{version}/{name}.tbd");
    map.insert(
        name.to_string(),
        LibraryBucket {
            install_name,
            rel_paths: vec![rel_top, rel_ver],
            symbols: Vec::new(),
            objc_classes: Vec::new(),
            reexports: reexports.iter().map(|s| s.to_string()).collect(),
        },
    );
}

fn build_standard_buckets<'a>() -> BTreeMap<String, LibraryBucket<'a>> {
    let mut m = BTreeMap::new();

    // System dylibs (on macOS, libc/libm/libpthread/libdl/libunwind are re-exports of libSystem.B)
    add_dylib(
        &mut m,
        "libSystem.B",
        "/usr/lib/libSystem.B.dylib",
        &[
            "usr/lib/libSystem.B.tbd",
            "usr/lib/libSystem.tbd",
            "usr/lib/libc.tbd",
            "usr/lib/libm.tbd",
            "usr/lib/libpthread.tbd",
            "usr/lib/libdl.tbd",
            "usr/lib/libinfo.tbd",
        ],
        &["/usr/lib/libc++abi.dylib"],
    );
    add_dylib(
        &mut m,
        "libobjc.A",
        "/usr/lib/libobjc.A.dylib",
        &["usr/lib/libobjc.A.tbd", "usr/lib/libobjc.tbd"],
        &[],
    );
    add_dylib(
        &mut m,
        "libc++.1",
        "/usr/lib/libc++.1.dylib",
        &["usr/lib/libc++.1.tbd", "usr/lib/libc++.tbd"],
        &["/usr/lib/libc++abi.dylib"],
    );
    add_dylib(
        &mut m,
        "libc++abi",
        "/usr/lib/libc++abi.dylib",
        &["usr/lib/libc++abi.tbd"],
        &[],
    );
    add_dylib(
        &mut m,
        "libz.1",
        "/usr/lib/libz.1.dylib",
        &["usr/lib/libz.1.tbd", "usr/lib/libz.tbd"],
        &[],
    );
    add_dylib(
        &mut m,
        "libsqlite3",
        "/usr/lib/libsqlite3.dylib",
        &["usr/lib/libsqlite3.tbd"],
        &[],
    );
    add_dylib(
        &mut m,
        "libiconv.2",
        "/usr/lib/libiconv.2.dylib",
        &["usr/lib/libiconv.2.tbd", "usr/lib/libiconv.tbd"],
        &[],
    );
    add_dylib(
        &mut m,
        "libbz2.1.0",
        "/usr/lib/libbz2.1.0.dylib",
        &["usr/lib/libbz2.1.0.tbd", "usr/lib/libbz2.tbd"],
        &[],
    );
    add_dylib(
        &mut m,
        "libxml2.2",
        "/usr/lib/libxml2.2.dylib",
        &["usr/lib/libxml2.2.tbd", "usr/lib/libxml2.tbd"],
        &[],
    );
    add_dylib(
        &mut m,
        "libicucore.A",
        "/usr/lib/libicucore.A.dylib",
        &["usr/lib/libicucore.A.tbd", "usr/lib/libicucore.tbd"],
        &[],
    );
    add_dylib(
        &mut m,
        "libncurses.5.4",
        "/usr/lib/libncurses.5.4.dylib",
        &["usr/lib/libncurses.5.4.tbd", "usr/lib/libncurses.tbd"],
        &[],
    );

    // Swift runtime dylibs
    for swift_lib in [
        "libswiftCore",
        "libswift_Concurrency",
        "libswiftFoundation",
        "libswiftDarwin",
        "libswiftDispatch",
        "libswiftObjectiveC",
        "libswiftAppKit",
        "libswiftMetal",
        "libswiftSwiftUI",
    ] {
        let inst = format!("/usr/lib/swift/{swift_lib}.dylib");
        let rel = format!("usr/lib/swift/{swift_lib}.tbd");
        add_dylib(&mut m, swift_lib, &inst, &[&rel], &[]);
    }

    // Core & Apple frameworks
    add_framework(&mut m, "CoreFoundation", "A", &[]);
    add_framework(
        &mut m,
        "Foundation",
        "C",
        &[
            "/System/Library/Frameworks/CoreFoundation.framework/Versions/A/CoreFoundation",
            "/usr/lib/libobjc.A.dylib",
        ],
    );
    add_framework(
        &mut m,
        "CoreGraphics",
        "A",
        &["/System/Library/Frameworks/CoreFoundation.framework/Versions/A/CoreFoundation"],
    );
    add_framework(
        &mut m,
        "CoreText",
        "A",
        &[
            "/System/Library/Frameworks/CoreFoundation.framework/Versions/A/CoreFoundation",
            "/System/Library/Frameworks/CoreGraphics.framework/Versions/A/CoreGraphics",
        ],
    );
    add_framework(&mut m, "ImageIO", "A", &[]);
    add_framework(
        &mut m,
        "QuartzCore",
        "A",
        &[
            "/System/Library/Frameworks/CoreGraphics.framework/Versions/A/CoreGraphics",
            "/System/Library/Frameworks/Foundation.framework/Versions/C/Foundation",
        ],
    );
    add_framework(&mut m, "UniformTypeIdentifiers", "A", &[]);
    add_framework(&mut m, "CoreData", "A", &[]);
    add_framework(
        &mut m,
        "AppKit",
        "C",
        &[
            "/System/Library/Frameworks/Foundation.framework/Versions/C/Foundation",
            "/System/Library/Frameworks/CoreGraphics.framework/Versions/A/CoreGraphics",
            "/System/Library/Frameworks/CoreText.framework/Versions/A/CoreText",
            "/System/Library/Frameworks/QuartzCore.framework/Versions/A/QuartzCore",
            "/System/Library/Frameworks/UniformTypeIdentifiers.framework/Versions/A/UniformTypeIdentifiers",
        ],
    );
    add_framework(
        &mut m,
        "Cocoa",
        "A",
        &[
            "/System/Library/Frameworks/Foundation.framework/Versions/C/Foundation",
            "/System/Library/Frameworks/AppKit.framework/Versions/C/AppKit",
            "/System/Library/Frameworks/CoreData.framework/Versions/A/CoreData",
        ],
    );
    add_framework(
        &mut m,
        "Metal",
        "A",
        &[
            "/System/Library/Frameworks/Foundation.framework/Versions/C/Foundation",
            "/System/Library/Frameworks/QuartzCore.framework/Versions/A/QuartzCore",
        ],
    );
    add_framework(
        &mut m,
        "MetalKit",
        "A",
        &[
            "/System/Library/Frameworks/Metal.framework/Versions/A/Metal",
            "/System/Library/Frameworks/AppKit.framework/Versions/C/AppKit",
        ],
    );
    add_framework(&mut m, "CoreAudio", "A", &[]);
    add_framework(&mut m, "AudioToolbox", "A", &[]);
    add_framework(&mut m, "CoreMedia", "A", &[]);
    add_framework(&mut m, "CoreVideo", "A", &[]);
    add_framework(&mut m, "VideoToolbox", "A", &[]);
    add_framework(&mut m, "AVFoundation", "A", &[]);
    add_framework(&mut m, "Security", "A", &[]);
    add_framework(&mut m, "WebKit", "A", &[]);
    add_framework(&mut m, "SwiftUI", "A", &[]);
    add_framework(&mut m, "Accelerate", "A", &[]);
    add_framework(&mut m, "CoreServices", "A", &[]);
    add_framework(&mut m, "IOKit", "A", &[]);
    add_framework(&mut m, "Network", "A", &[]);
    add_framework(&mut m, "UserNotifications", "A", &[]);
    add_framework(&mut m, "MediaPlayer", "A", &[]);
    add_framework(&mut m, "CoreImage", "A", &[]);
    add_framework(&mut m, "PDFKit", "A", &[]);
    add_framework(
        &mut m,
        "ApplicationServices",
        "A",
        &[
            "/System/Library/Frameworks/CoreGraphics.framework/Versions/A/CoreGraphics",
            "/System/Library/Frameworks/CoreText.framework/Versions/A/CoreText",
            "/System/Library/Frameworks/ImageIO.framework/Versions/A/ImageIO",
        ],
    );
    add_framework(&mut m, "OpenGL", "A", &[]);
    add_framework(&mut m, "SystemConfiguration", "A", &[]);
    add_framework(&mut m, "CFNetwork", "A", &[]);
    add_framework(&mut m, "CoreLocation", "A", &[]);
    add_framework(&mut m, "GameController", "A", &[]);
    add_framework(&mut m, "LocalAuthentication", "A", &[]);
    add_framework(&mut m, "Combine", "A", &[]);

    m
}

fn classify_symbol(sym: &str) -> &'static str {
    let s = sym.strip_prefix('_').unwrap_or(sym);

    // Objective-C runtime
    if s.starts_with("objc_")
        || s.starts_with("_objc_")
        || s.starts_with("class_")
        || s.starts_with("method_")
        || s.starts_with("ivar_")
        || s.starts_with("object_")
        || s.starts_with("protocol_")
        || s.starts_with("_protocol_")
        || s.starts_with("property_")
        || s.starts_with("sel_")
        || s.starts_with("imp_")
        || s == "OBJC_EHTYPE_id"
    {
        return "libobjc.A";
    }

    // Swift runtime & SwiftUI
    if s.starts_with("$s7SwiftUI") || s.starts_with("swiftui_") {
        return "SwiftUI";
    }
    if s.starts_with("$s6AppKit") {
        return "libswiftAppKit";
    }
    if s.starts_with("$s10Foundation") {
        return "libswiftFoundation";
    }
    if s.starts_with("$s5Metal") {
        return "libswiftMetal";
    }
    if s.starts_with("$sSc") || s.starts_with("swift_task_") || s.starts_with("swift_continuation_") {
        return "libswift_Concurrency";
    }
    if s.starts_with("$s") || s.starts_with("swift_") || s.starts_with("_swift_") {
        return "libswiftCore";
    }

    // C++ / C++ABI
    if s.starts_with("__cxa_") || s.starts_with("__gxx_personality") || s.starts_with("_Unwind_") {
        return "libc++abi";
    }
    if s.starts_with("_ZNSt3__1") || s.starts_with("_ZNKSt3__1") || s.starts_with("_ZTI") || s.starts_with("_ZTV") || s.starts_with("_Zdl") || s.starts_with("_Znw") {
        return "libc++.1";
    }

    // Frameworks by canonical Apple prefix
    if s.starts_with("MTL") {
        return "Metal";
    }
    if s.starts_with("MTK") {
        return "MetalKit";
    }
    if s.starts_with("CA") && s.chars().nth(2).is_some_and(|c| c.is_ascii_uppercase()) {
        return "QuartzCore";
    }
    if s.starts_with("CGImageSource") || s.starts_with("CGImageDestination") || s.starts_with("kCGImageProperty") {
        return "ImageIO";
    }
    if s.starts_with("CG") || s.starts_with("kCG") || s.starts_with("CGAffineTransform") {
        return "CoreGraphics";
    }
    if s.starts_with("CT") || s.starts_with("kCT") {
        return "CoreText";
    }
    if s.starts_with("CI") && s.chars().nth(2).is_some_and(|c| c.is_ascii_uppercase()) {
        return "CoreImage";
    }
    if s.starts_with("CFNet") || s.starts_with("CFHTTP") || s.starts_with("CFReadStreamCreateForHTTP") {
        return "CFNetwork";
    }
    if s.starts_with("CF") || s.starts_with("kCF") || s == "__CFConstantStringClassReference" {
        return "CoreFoundation";
    }
    if s.starts_with("Sec") || s.starts_with("kSec") || s.starts_with("CSSM") {
        return "Security";
    }
    if s.starts_with("AudioObject") || s.starts_with("AudioDevice") || s.starts_with("AudioHardware") {
        return "CoreAudio";
    }
    if s.starts_with("Audio") || s.starts_with("ExtAudio") || s.starts_with("AUGraph") || s.starts_with("Music") {
        return "AudioToolbox";
    }
    if s.starts_with("CM") && s.chars().nth(2).is_some_and(|c| c.is_ascii_uppercase()) {
        return "CoreMedia";
    }
    if s.starts_with("CV") && s.chars().nth(2).is_some_and(|c| c.is_ascii_uppercase()) {
        return "CoreVideo";
    }
    if s.starts_with("VT") && s.chars().nth(2).is_some_and(|c| c.is_ascii_uppercase()) {
        return "VideoToolbox";
    }
    if s.starts_with("AV") && s.chars().nth(2).is_some_and(|c| c.is_ascii_uppercase()) {
        return "AVFoundation";
    }
    if s.starts_with("WK") || s.starts_with("JS") {
        return "WebKit";
    }
    if s.starts_with("vDSP_") || s.starts_with("vImage") || s.starts_with("cblas_") || s.starts_with("BNNS") || s.starts_with("vForce") {
        return "Accelerate";
    }
    if s.starts_with("UTType") || s.starts_with("kUTType") || s.starts_with("kUTTag") {
        return "UniformTypeIdentifiers";
    }
    if s.starts_with("IO") && s.chars().nth(2).is_some_and(|c| c.is_ascii_uppercase()) {
        return "IOKit";
    }
    if s.starts_with("nw_") || s.starts_with("_nw_") {
        return "Network";
    }
    if s.starts_with("SC") && s.chars().nth(2).is_some_and(|c| c.is_ascii_uppercase()) {
        return "SystemConfiguration";
    }
    if s.starts_with("LS") || s.starts_with("FS") || s.starts_with("MD") || s.starts_with("PM") {
        return "CoreServices";
    }
    if s.starts_with("CGL") || s.starts_with("gl") {
        return "OpenGL";
    }
    if s.starts_with("NSApp")
        || s.starts_with("NSFont")
        || s.starts_with("NSForeground")
        || s.starts_with("NSBackground")
        || s.starts_with("NSUnderline")
        || s.starts_with("NSStrikethrough")
        || s.starts_with("NSParagraph")
        || s.starts_with("NSWindow")
        || s.starts_with("NSView")
        || s.starts_with("NSPasteboard")
        || s.starts_with("NSAccessibility")
        || s.starts_with("NSRectFill")
        || s.starts_with("NSBeep")
        || s.starts_with("NSAppearance")
    {
        return "AppKit";
    }
    if s.starts_with("NS") && s.chars().nth(2).is_some_and(|c| c.is_ascii_uppercase()) {
        return "Foundation";
    }
    if s.starts_with("sqlite3_") {
        return "libsqlite3";
    }
    if s.starts_with("xml") || s.starts_with("html") {
        return "libxml2.2";
    }
    if s.starts_with("BZ2_") {
        return "libbz2.1.0";
    }
    if s.starts_with("iconv") {
        return "libiconv.2";
    }
    if s == "deflate" || s == "inflate" || s == "crc32" || s == "compress" || s == "uncompress" || s.starts_with("gz") {
        return "libz.1";
    }

    "libSystem.B"
}

fn classify_objc_class(cls: &str) -> &'static str {
    if cls.starts_with("MTL") || cls.starts_with("ObuntuMTL") {
        return "Metal";
    }
    if cls.starts_with("MTK") {
        return "MetalKit";
    }
    if cls.starts_with("CA") {
        return "QuartzCore";
    }
    if cls.starts_with("CI") {
        return "CoreImage";
    }
    if cls.starts_with("WK") || cls.starts_with("JS") {
        return "WebKit";
    }
    if cls.starts_with("AV") {
        return "AVFoundation";
    }
    if cls.starts_with("UN") {
        return "UserNotifications";
    }
    if cls.starts_with("MP") {
        return "MediaPlayer";
    }
    if cls.starts_with("PDF") {
        return "PDFKit";
    }
    if cls.starts_with("UT") {
        return "UniformTypeIdentifiers";
    }
    if cls.starts_with("CL") {
        return "CoreLocation";
    }
    if cls.starts_with("GC") {
        return "GameController";
    }
    if cls.starts_with("LA") {
        return "LocalAuthentication";
    }
    if cls.starts_with("NSManaged") || cls.starts_with("NSPersistent") || cls.starts_with("NSFetch") || cls.starts_with("NSEntity") {
        return "CoreData";
    }
    if cls.starts_with("SwiftUI") || cls.contains("HostingView") || cls.contains("HostingController") {
        return "SwiftUI";
    }
    if is_appkit_class(cls) {
        return "AppKit";
    }
    if cls == "NSObject" || cls == "NSProxy" || cls.starts_with("NS") || cls.starts_with("__NS") || cls.starts_with("OS_") {
        return "Foundation";
    }
    "Foundation"
}

fn is_appkit_class(cls: &str) -> bool {
    const APPKIT_EXACT: &[&str] = &[
        "NSApplication", "NSWindow", "NSPanel", "NSView", "NSViewController", "NSWindowController",
        "NSResponder", "NSControl", "NSButton", "NSButtonCell", "NSPopUpButton", "NSSegmentedControl",
        "NSSlider", "NSStepper", "NSSwitch", "NSTextField", "NSSecureTextField", "NSSearchField",
        "NSTextView", "NSText", "NSTextStorage", "NSLayoutManager", "NSTextContainer",
        "NSProgressIndicator", "NSBox", "NSStackView", "NSScrollView", "NSClipView", "NSScroller",
        "NSSplitView", "NSSplitViewController", "NSSplitViewItem", "NSTabView", "NSTabViewItem",
        "NSTableView", "NSTableColumn", "NSTableHeaderView", "NSTableRowView", "NSTableCellView",
        "NSOutlineView", "NSCollectionView", "NSCollectionViewItem", "NSCollectionViewLayout",
        "NSCollectionViewFlowLayout", "NSCollectionViewCompositionalLayout",
        "NSCollectionLayoutDimension", "NSCollectionLayoutSize", "NSCollectionLayoutItem",
        "NSCollectionLayoutGroup", "NSCollectionLayoutSection", "NSCollectionLayoutBoundarySupplementaryItem",
        "NSMenu", "NSMenuItem", "NSStatusBar", "NSStatusItem", "NSToolbar", "NSToolbarItem",
        "NSMenuToolbarItem", "NSSearchToolbarItem", "NSPopover", "NSAlert", "NSOpenPanel", "NSSavePanel",
        "NSColor", "NSColorSpace", "NSFont", "NSFontManager", "NSFontDescriptor", "NSImage", "NSImageView",
        "NSBitmapImageRep", "NSBezierPath", "NSGraphicsContext", "NSGradient", "NSShadow",
        "NSParagraphStyle", "NSMutableParagraphStyle", "NSEvent", "NSCursor", "NSScreen",
        "NSPasteboard", "NSPasteboardItem", "NSDraggingItem", "NSWorkspace", "NSRunningApplication",
        "NSAppearance", "NSVisualEffectView", "NSAnimationContext", "NSLayoutConstraint",
        "NSLayoutAnchor", "NSLayoutXAxisAnchor", "NSLayoutYAxisAnchor", "NSLayoutDimension",
        "NSOpenGLView", "NSOpenGLContext", "NSOpenGLPixelFormat", "NSPrintInfo", "NSPrintOperation",
        "NSPrintPanel", "NSPageLayout", "NSDocument", "NSDocumentController", "NSNib", "NSStoryboard",
    ];
    APPKIT_EXACT.contains(&cls)
}

const SDK_SETTINGS_JSON: &str = r#"{
  "CanonicalName": "macosx14.0",
  "DisplayName": "Obuntu Clean-Room macOS 14.0 SDK",
  "IsBaseSDK": "YES",
  "MinimalDisplayName": "macOS 14.0 (Obuntu)",
  "Version": "14.0",
  "MaximumDeploymentTarget": "14.0",
  "DefaultProperties": {
    "MACOSX_DEPLOYMENT_TARGET": "14.0"
  },
  "SupportedTargets": {
    "macosx": {
      "Archs": ["arm64", "x86_64"],
      "DefaultDeploymentTarget": "14.0",
      "MaximumDeploymentTarget": "14.0",
      "MinimumDeploymentTarget": "11.0",
      "ValidDeploymentTargets": ["11.0", "12.0", "13.0", "14.0"]
    }
  }
}
"#;

const SDK_SETTINGS_PLIST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CanonicalName</key>
    <string>macosx14.0</string>
    <key>DisplayName</key>
    <string>Obuntu Clean-Room macOS 14.0 SDK</string>
    <key>IsBaseSDK</key>
    <string>YES</string>
    <key>Version</key>
    <string>14.0</string>
</dict>
</plist>
"#;

/// Standard C11, POSIX, Darwin, libm, GCD, Blocks, and Rust `std` imports resolved by
/// `obuntu-mac-aot` via `obuntu-abi-darwin` + host `libc.so.6`/`libm.so.6`.
const BASELINE_LIBSYSTEM_SYMBOLS: &[&str] = &[
    "dyld_stub_binder",
    // Stack protector / compiler runtime / Blocks / GCD
    "___stack_chk_fail", "___stack_chk_guard", "___bzero", "___error", "___assert_rtn",
    "___memcpy_chk", "___memmove_chk", "___memset_chk", "___strcpy_chk", "___strncpy_chk",
    "___strcat_chk", "___sprintf_chk", "___snprintf_chk", "___vsnprintf_chk",
    "___strlcpy_chk", "___strlcat_chk",
    "__NSConcreteGlobalBlock", "__NSConcreteStackBlock", "__Block_copy", "__Block_release",
    "__Block_object_assign", "__Block_object_dispose",
    "__dispatch_main_q", "__dispatch_queue_attr_concurrent",
    "_dispatch_queue_create", "_dispatch_get_global_queue", "_dispatch_async", "_dispatch_sync",
    "_dispatch_async_f", "_dispatch_sync_f", "_dispatch_after", "_dispatch_once", "_dispatch_once_f",
    "_dispatch_apply", "_dispatch_time", "_dispatch_group_create", "_dispatch_group_enter",
    "_dispatch_group_leave", "_dispatch_group_wait", "_dispatch_group_async",
    "_dispatch_semaphore_create", "_dispatch_semaphore_wait", "_dispatch_semaphore_signal",
    "_dispatch_barrier_async", "_dispatch_set_target_queue", "_dispatch_queue_set_specific",
    "_dispatch_get_specific", "_dispatch_retain", "_dispatch_release",
    // stdio
    "___stdinp", "___stdoutp", "___stderrp",
    "_printf", "_fprintf", "_sprintf", "_snprintf", "_vprintf", "_vfprintf", "_vsprintf", "_vsnprintf",
    "_asprintf", "_vasprintf", "_sscanf", "_fscanf", "_puts", "_fputs", "_putchar", "_fputc",
    "_putc", "_getc", "_fgetc", "_ungetc", "_fgets", "_fopen", "_fdopen", "_freopen", "_fclose",
    "_fread", "_fwrite", "_fseek", "_fseeko", "_ftell", "_ftello", "_rewind", "_fflush",
    "_feof", "_ferror", "_clearerr", "_fileno", "_remove", "_rename", "_perror", "_setvbuf",
    "_flockfile", "_funlockfile",
    // stdlib / memory
    "_malloc", "_calloc", "_realloc", "_reallocf", "_free", "_posix_memalign", "_aligned_alloc",
    "_valloc", "_malloc_size", "_abort", "_exit", "__exit", "__Exit", "_atexit", "___cxa_atexit",
    "___cxa_finalize", "_getenv", "_setenv", "_unsetenv", "_putenv", "_environ", "__NSGetEnviron",
    "_atoi", "_atol", "_atoll", "_atof", "_strtol", "_strtoul", "_strtoll", "_strtoull",
    "_strtod", "_strtof", "_abs", "_labs", "_llabs", "_qsort", "_bsearch",
    "_arc4random", "_arc4random_uniform", "_arc4random_buf", "_getentropy",
    "_realpath", "_realpath$DARWIN_EXTSN",
    // string / ctype
    "_memcpy", "_memmove", "_memset", "_memset_pattern16", "_memcmp", "_memchr", "_memrchr",
    "_strlen", "_strnlen", "_strcpy", "_strncpy", "_strlcpy", "_strcat", "_strncat", "_strlcat",
    "_strcmp", "_strncmp", "_strcasecmp", "_strncasecmp", "_strchr", "_strrchr", "_strstr",
    "_strdup", "_strndup", "_strerror", "_strerror_r", "_bzero", "_bcmp",
    "_isalnum", "_isalpha", "_iscntrl", "_isdigit", "_isgraph", "_islower", "_isprint",
    "_ispunct", "_isspace", "_isupper", "_isxdigit", "_tolower", "_toupper",
    // math
    "_sin", "_cos", "_tan", "_asin", "_acos", "_atan", "_atan2", "_sinh", "_cosh", "_tanh",
    "_exp", "_exp2", "_expm1", "_log", "_log2", "_log10", "_log1p", "_pow", "_sqrt", "_cbrt",
    "_hypot", "_ceil", "_floor", "_round", "_trunc", "_fabs", "_fmod", "_remainder", "_fmin",
    "_fmax", "_copysign", "_ldexp", "_frexp", "_modf", "_fma",
    "_sinf", "_cosf", "_tanf", "_asinf", "_acosf", "_atanf", "_atan2f", "_sinhf", "_coshf", "_tanhf",
    "_expf", "_exp2f", "_expm1f", "_logf", "_log2f", "_log10f", "_log1pf", "_powf", "_sqrtf",
    "_cbrtf", "_hypotf", "_ceilf", "_floorf", "_roundf", "_truncf", "_fabsf", "_fmodf",
    "_fminf", "_fmaxf", "_copysignf", "_ldexpf", "_frexpf", "_modff", "_fmaf",
    // POSIX / Darwin syscalls & Rust stdlib requirements
    "_open", "_open$NOCANCEL", "_openat", "_close", "_close$NOCANCEL", "_read", "_read$NOCANCEL",
    "_write", "_write$NOCANCEL", "_pread", "_pwrite", "_readv", "_writev", "_lseek",
    "_fcntl", "_fcntl$NOCANCEL", "_ioctl", "_fsync", "_ftruncate", "_truncate",
    "_stat", "_stat$INODE64", "_fstat", "_fstat$INODE64", "_lstat", "_lstat$INODE64",
    "_fstatat", "_fstatat$INODE64", "_statfs", "_statfs$INODE64", "_fstatfs", "_fstatfs$INODE64",
    "_statvfs", "_fstatvfs", "_access", "_unlink", "_rmdir", "_mkdir", "_chmod", "_fchmod",
    "_chown", "_lchown", "_symlink", "_readlink", "_link", "_chdir", "_fchdir", "_getcwd",
    "_opendir", "_opendir$INODE64", "_readdir", "_readdir$INODE64", "_readdir_r", "_readdir_r$INODE64",
    "_closedir", "_dup", "_dup2", "_pipe", "_isatty", "_ttyname_r", "_umask",
    "_getpid", "_getppid", "_getuid", "_geteuid", "_getgid", "_getegid", "_getpgrp", "_setpgid",
    "_setsid", "_fork", "_execve", "_execvp", "_waitpid", "_waitpid$NOCANCEL", "_kill",
    "_posix_spawn", "_posix_spawnp", "_posix_spawn_file_actions_init",
    "_posix_spawn_file_actions_destroy", "_posix_spawn_file_actions_adddup2",
    "_posix_spawn_file_actions_addclose", "_posix_spawn_file_actions_addopen",
    "_posix_spawn_file_actions_addchdir_np", "_posix_spawnattr_init", "_posix_spawnattr_destroy",
    "_posix_spawnattr_setflags", "_posix_spawnattr_setsigmask", "_posix_spawnattr_setsigdefault",
    "_posix_spawnattr_setpgroup",
    "_mmap", "_munmap", "_mprotect", "_madvise", "_msync",
    "_socket", "_socketpair", "_bind", "_listen", "_accept", "_connect", "_send", "_sendto",
    "_sendmsg", "_recv", "_recvfrom", "_recvmsg", "_shutdown", "_getsockname", "_getpeername",
    "_getsockopt", "_setsockopt", "_select", "_poll", "_kqueue", "_kevent", "_kevent64",
    "_getaddrinfo", "_freeaddrinfo", "_gai_strerror", "_getnameinfo", "_inet_pton", "_inet_ntop",
    "_htons", "_htonl", "_ntohs", "_ntohl", "_gethostname",
    "_time", "_gettimeofday", "_clock_gettime", "_nanosleep", "_nanosleep$NOCANCEL",
    "_sleep", "_usleep", "_localtime_r", "_gmtime_r", "_mktime", "_strftime",
    "_signal", "_sigaction", "_sigprocmask", "_sigemptyset", "_sigaddset", "_sigaltstack", "_raise", "_pause",
    "_setjmp", "_longjmp", "_sigsetjmp", "_siglongjmp",
    "_sysconf", "_getpagesize", "_sysctl", "_sysctlbyname", "_uname", "_confstr",
    "_dlopen", "_dlsym", "_dlclose", "_dladdr", "_dlerror",
    "__NSGetExecutablePath", "__NSGetMachExecuteHeader", "__dyld_image_count",
    "__dyld_get_image_name", "__dyld_get_image_header", "__dyld_get_image_vmaddr_slide",
    "__dyld_register_func_for_add_image", "__dyld_register_func_for_remove_image",
    // pthread / mach / os_lock / TLV / backtrace
    "_pthread_create", "_pthread_join", "_pthread_detach", "_pthread_self", "_pthread_equal",
    "_pthread_exit", "_pthread_attr_init", "_pthread_attr_destroy", "_pthread_attr_setstacksize",
    "_pthread_attr_getstacksize", "_pthread_attr_setdetachstate", "_pthread_get_stackaddr_np",
    "_pthread_get_stacksize_np", "_pthread_main_np", "_pthread_setname_np", "_pthread_sigmask",
    "_pthread_mutex_init", "_pthread_mutex_destroy", "_pthread_mutex_lock", "_pthread_mutex_trylock",
    "_pthread_mutex_unlock", "_pthread_mutexattr_init", "_pthread_mutexattr_destroy",
    "_pthread_mutexattr_settype", "_pthread_cond_init", "_pthread_cond_destroy",
    "_pthread_cond_wait", "_pthread_cond_timedwait", "_pthread_cond_signal",
    "_pthread_cond_broadcast", "_pthread_rwlock_init", "_pthread_rwlock_destroy",
    "_pthread_rwlock_rdlock", "_pthread_rwlock_wrlock", "_pthread_rwlock_tryrdlock",
    "_pthread_rwlock_trywrlock", "_pthread_rwlock_unlock", "_pthread_once",
    "_pthread_key_create", "_pthread_key_delete", "_pthread_getspecific", "_pthread_setspecific",
    "_sched_yield", "_os_unfair_lock_lock", "_os_unfair_lock_trylock", "_os_unfair_lock_unlock",
    "_mach_absolute_time", "_mach_continuous_time", "_mach_timebase_info", "_mach_task_self_",
    "_mach_thread_self", "_mach_port_deallocate", "_task_info", "_vm_allocate", "_vm_deallocate",
    "_vm_protect", "_vm_page_size", "_semaphore_create", "_semaphore_signal", "_semaphore_wait",
    "_semaphore_destroy", "_backtrace", "_backtrace_symbols", "__tlv_bootstrap",
    "_notify_register_check", "_notify_check", "_notify_post", "_cc_clear",
    "_copyfile", "_clonefile", "_fcopyfile", "_getattrlist", "_setattrlist",
    "_getpwuid_r", "_getpwnam_r", "_getrlimit", "_setrlimit", "_getrusage", "_umask",
    "_os_log_create", "__os_log_default", "__os_log_impl", "_os_log_type_enabled",
    "_kdebug_trace", "_os_signpost_enabled",
    "__Unwind_Resume", "__Unwind_RaiseException", "__Unwind_GetIP", "__Unwind_SetIP",
    "__Unwind_GetGR", "__Unwind_SetGR", "__Unwind_GetLanguageSpecificData",
    "__Unwind_GetRegionStart", "__Unwind_Backtrace", "__Unwind_DeleteException",
    "__Unwind_GetIPInfo", "__Unwind_GetDataRelBase", "__Unwind_GetTextRelBase",
    "_rust_eh_personality", "___gxx_personality_v0", "___cxa_begin_catch", "___cxa_end_catch",
    "___cxa_throw", "___cxa_rethrow", "___cxa_allocate_exception", "___cxa_free_exception",
    "___cxa_guard_acquire", "___cxa_guard_release", "___cxa_guard_abort",
];

const BASELINE_LIBOBJC_SYMBOLS: &[&str] = &[
    "_objc_msgSend", "_objc_msgSend_stret", "_objc_msgSend_fpret", "_objc_msgSendSuper",
    "_objc_msgSendSuper2", "_objc_alloc", "_objc_alloc_init", "_objc_opt_new", "_objc_opt_class",
    "_objc_opt_isKindOfClass", "_objc_opt_respondsToSelector", "_objc_opt_self",
    "_objc_retain", "_objc_release", "_objc_autorelease", "_objc_autoreleaseReturnValue",
    "_objc_retainAutoreleasedReturnValue", "_objc_retainAutorelease",
    "_objc_retainAutoreleaseReturnValue", "_objc_unsafeClaimAutoreleasedReturnValue",
    "_objc_autoreleasePoolPush", "_objc_autoreleasePoolPop", "_objc_storeStrong",
    "_objc_storeWeak", "_objc_loadWeakRetained", "_objc_initWeak", "_objc_destroyWeak",
    "_objc_copyWeak", "_objc_moveWeak", "_objc_enumerationMutation",
    "_objc_getClass", "_objc_lookUpClass", "_objc_getMetaClass", "_objc_allocateClassPair",
    "_objc_registerClassPair", "_objc_sync_enter", "_objc_sync_exit",
    "_objc_exception_throw", "_objc_exception_rethrow", "_objc_begin_catch", "_objc_end_catch",
    "_objc_setAssociatedObject", "_objc_getAssociatedObject",
    "_class_getName", "_class_getSuperclass", "_class_addMethod", "_class_getInstanceMethod",
    "_class_getClassMethod", "_class_getMethodImplementation", "_method_getImplementation",
    "_method_setImplementation", "_method_exchangeImplementations", "_object_getClass",
    "_object_getClassName", "_sel_registerName", "_sel_getName",
    "_imp_implementationWithBlock", "_imp_getBlock", "_imp_removeBlock",
    "__objc_empty_cache", "_OBJC_EHTYPE_id",
];

const BASELINE_FRAMEWORK_SYMBOLS: &[&str] = &[
    "___CFConstantStringClassReference",
    "_kCFAllocatorDefault", "_kCFRunLoopCommonModes", "_kCFRunLoopDefaultMode",
    "_CFRetain", "_CFRelease", "_CFGetRetainCount", "_CFRunLoopGetMain", "_CFRunLoopGetCurrent",
    "_CFRunLoopRun", "_CFRunLoopStop", "_CFAbsoluteTimeGetCurrent",
    "_NSLog", "_NSApp", "_NSApplicationMain", "_NSDefaultRunLoopMode", "_NSRunLoopCommonModes",
    "_NSFontAttributeName", "_NSForegroundColorAttributeName", "_NSBackgroundColorAttributeName",
    "_NSUnderlineStyleAttributeName", "_NSStrikethroughStyleAttributeName",
    "_CGColorSpaceCreateDeviceRGB", "_CGColorSpaceRelease", "_CGColorCreate",
    "_CGColorCreateGenericRGB", "_CGColorRelease",
    "_CGGradientCreateWithColors",
    "_CGPathCreateMutable", "_CGPathCreateWithRect", "_CGPathCreateWithEllipseInRect",
    "_CGPathCreateWithRoundedRect", "_CGPathMoveToPoint", "_CGPathAddLineToPoint",
    "_CGPathAddArc", "_CGPathCloseSubpath", "_CGPathRelease",
    "_CGContextSaveGState", "_CGContextRestoreGState", "_CGContextTranslateCTM",
    "_CGContextScaleCTM", "_CGContextRotateCTM", "_CGContextSetRGBFillColor",
    "_CGContextSetRGBStrokeColor", "_CGContextSetFillColorWithColor",
    "_CGContextSetStrokeColorWithColor", "_CGContextSetLineWidth", "_CGContextSetLineCap",
    "_CGContextSetLineJoin", "_CGContextSetAlpha", "_CGContextBeginPath",
    "_CGContextMoveToPoint", "_CGContextAddLineToPoint", "_CGContextAddCurveToPoint",
    "_CGContextAddArc", "_CGContextAddRect", "_CGContextAddEllipseInRect", "_CGContextAddPath",
    "_CGContextClosePath", "_CGContextFillPath", "_CGContextStrokePath", "_CGContextFillRect",
    "_CGContextStrokeRect", "_CGContextStrokeRectWithWidth", "_CGContextFillEllipseInRect",
    "_CGContextStrokeEllipseInRect", "_CGContextClearRect", "_CGContextClip",
    "_CGContextClipToRect", "_CGContextDrawLinearGradient", "_CGContextDrawRadialGradient",
    "_CGContextDrawImage", "_CGContextSetTextPosition", "_CGContextFlush", "_CGContextRelease",
    "_CATransform3DMakeRotation", "_CATransform3DMakeScale", "_CATransform3DMakeTranslation",
    "_CACurrentMediaTime",
    "_MTLCreateSystemDefaultDevice",
    "_SecRandomCopyBytes",
];

const BASELINE_OBJC_CLASSES: &[&str] = &[
    "NSObject", "NSString", "NSConstantString", "NSMutableString", "NSNumber", "NSValue",
    "NSArray", "NSMutableArray", "NSDictionary", "NSMutableDictionary", "NSSet", "NSMutableSet",
    "NSData", "NSMutableData", "NSDate", "NSError", "NSURL", "NSURLRequest", "NSURLResponse",
    "NSHTTPURLResponse", "NSURLSession", "NSURLSessionTask", "NSURLSessionDataTask",
    "NSTimer", "NSRunLoop", "NSBundle", "NSProcessInfo", "NSThread", "NSNotification",
    "NSNotificationCenter", "NSAttributedString", "NSMutableAttributedString",
    "NSAutoreleasePool", "NSJSONSerialization", "NSFileManager", "NSException", "NSIndexPath",
    "NSApplication", "NSWindow", "NSPanel", "NSView", "NSViewController", "NSResponder",
    "NSControl", "NSButton", "NSTextField", "NSSlider", "NSSegmentedControl", "NSProgressIndicator",
    "NSStackView", "NSScrollView", "NSBox", "NSMenu", "NSMenuItem", "NSColor", "NSFont",
    "NSGraphicsContext", "NSBezierPath", "NSEvent", "NSScreen", "NSImage", "NSAnimationContext",
    "CALayer", "CAMetalLayer", "CAGradientLayer", "CAShapeLayer", "CATextLayer",
    "CAAnimation", "CABasicAnimation",
    "MTLRenderPipelineDescriptor", "MTLRenderPipelineColorAttachmentDescriptor",
    "MTLRenderPassDescriptor", "MTLRenderPassColorAttachmentDescriptor", "MTLTextureDescriptor",
    "MTKView", "WKWebView", "WKWebViewConfiguration",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_complete_clean_room_sdk() {
        let dir = std::env::temp_dir().join(format!(
            "obuntu_mac_sdk_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let live = SymbolInventory::from_live(
            ["_custom_darwin_fn", "_MTLCreateSystemDefaultDevice", "_$s7SwiftUI4TextVMn"],
            ["NSWindow", "CAMetalLayer", "MTKView"],
        );
        let summary = generate_sdk(&dir, &live).expect("SDK generation must succeed");
        assert!(summary.tbd_files >= 40);
        assert!(summary.header_files >= 45);
        assert!(dir.join("usr/lib/libSystem.B.tbd").exists());
        assert!(dir.join("usr/lib/libobjc.A.tbd").exists());
        assert!(dir.join("System/Library/Frameworks/Cocoa.framework/Cocoa.tbd").exists());
        assert!(dir.join("System/Library/Frameworks/Metal.framework/Metal.tbd").exists());
        assert!(dir.join("System/Library/Frameworks/AppKit.framework/Headers/AppKit.h").exists());
        assert!(dir.join("System/Library/Frameworks/Metal.framework/Headers/Metal.h").exists());
        assert!(dir.join("SDKSettings.json").exists());

        // Inventory roundtrip check
        let reloaded = SymbolInventory::load_from_file(&dir.join("abi-inventory.txt")).unwrap();
        assert!(reloaded.symbols.contains("_custom_darwin_fn"));
        assert!(reloaded.objc_classes.contains("CAMetalLayer"));

        let _ = fs::remove_dir_all(&dir);
    }
}
