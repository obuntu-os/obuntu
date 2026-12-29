//! Pure-Rust parallel, incremental, optimized Apple-free macOS cross-compiler & linker driver.
//!
//! Compiles C, C++, Objective-C, Objective-C++, Rust (single file & full `Cargo.toml` projects),
//! and Swift sources in parallel across CPU cores to optimized native `arm64-apple-macosx`
//! (Apple Silicon) and `x86_64-apple-macosx` (Intel) Mach-O executables or `.dylib`s,
//! merges Universal Fat binaries via pure-Rust `lipo`, signs with `LC_CODE_SIGNATURE` v0x20500,
//! and packages complete `.app`, `.dmg`, and `.pkg` deliverables on both Linux and Windows hosts.

use crate::bundle::{self, BundleConfig, BundleOutput};
use crate::codesign::{self, AdHocSignOptions, CmsSigningIdentity, SliceSignatureInfo};
use crate::dmg::{self, DmgOptions};
use crate::lipo::{self, MacArch};
use crate::pkg_writer::{self, PkgOptions};
use crate::sdk;
use crate::sha256::{hex_lower, sha256};
use crate::toolchain::HostToolchain;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// Target architecture set for a build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchTarget {
    Arm64,
    X86_64,
    Universal,
}

impl ArchTarget {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "arm64" | "aarch64" => Ok(Self::Arm64),
            "x86_64" | "x64" | "intel" => Ok(Self::X86_64),
            "universal" | "fat" | "all" | "both" => Ok(Self::Universal),
            other => Err(format!("unknown target arch '{other}' (expected arm64|x86_64|universal)")),
        }
    }

    pub fn slices(self) -> Vec<MacArch> {
        match self {
            Self::Arm64 => vec![MacArch::Arm64],
            Self::X86_64 => vec![MacArch::X86_64],
            Self::Universal => vec![MacArch::X86_64, MacArch::Arm64],
        }
    }
}

/// Optimization profile for native macOS codegen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildProfile {
    Debug,
    Release,
    ReleaseSmall,
}

/// Link-Time Optimization mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LtoMode {
    None,
    Thin,
    Full,
}

impl LtoMode {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "none" | "off" | "false" => Ok(Self::None),
            "thin" => Ok(Self::Thin),
            "full" | "fat" | "on" | "true" => Ok(Self::Full),
            other => Err(format!("unknown LTO mode '{other}' (expected none|thin|full)")),
        }
    }
}

/// Detailed wall-clock stage timings (ms).
#[derive(Debug, Clone, Default)]
pub struct BuildTimings {
    pub compile_link_ms: u64,
    pub lipo_ms: u64,
    pub bundle_sign_ms: u64,
    pub dmg_ms: u64,
    pub pkg_ms: u64,
    pub total_ms: u64,
    pub cache_hits: usize,
    pub cache_misses: usize,
}

/// Full configuration for building a macOS Mach-O executable, `.dylib`, or `.app` bundle.
#[derive(Debug, Clone)]
pub struct BuildRequest {
    pub name: String,
    pub bundle_id: String,
    pub version: String,
    pub short_version: String,
    pub sdk_dir: PathBuf,
    pub out_dir: PathBuf,
    pub sources: Vec<PathBuf>,
    /// Optional `Cargo.toml` manifest path for cross-building multi-file Rust/Cargo crates.
    pub cargo_manifest: Option<PathBuf>,
    /// Optional Cargo binary name when `cargo_manifest` has multiple `[[bin]]` targets.
    pub cargo_bin: Option<String>,
    /// Optional SHA-256 content-addressed object/artifact cache directory for incremental builds.
    pub cache_dir: Option<PathBuf>,
    pub include_dirs: Vec<PathBuf>,
    pub defines: Vec<String>,
    pub frameworks: Vec<String>,
    pub libraries: Vec<String>,
    /// Embedded `.dylib` files linked into the executable and bundled under `Contents/Frameworks/`.
    pub embedded_dylibs: Vec<PathBuf>,
    pub resources: Vec<PathBuf>,
    pub icon_path: Option<PathBuf>,
    pub arch: ArchTarget,
    pub profile: BuildProfile,
    pub opt_level: Option<String>,
    pub lto: Option<LtoMode>,
    pub dead_strip: Option<bool>,
    pub strip_symbols: bool,
    pub emit_dsym: bool,
    pub arm64_cpu: String,
    pub x86_64_cpu: String,
    pub min_macos: String,
    pub enable_arc: bool,
    pub make_bundle: bool,
    /// Build a macOS `.dylib` shared library (`-dylib`) instead of an executable.
    pub build_dylib: bool,
    pub install_name: Option<String>,
    pub adhoc_sign: bool,
    pub app_store_mode: bool,
    pub hardened_runtime: bool,
    pub sandbox: bool,
    pub category: String,
    pub copyright: Option<String>,
    pub entitlements_path: Option<PathBuf>,
    pub cms_identity: Option<CmsSigningIdentity>,
    pub installer_identity: Option<CmsSigningIdentity>,
    pub emit_dmg: bool,
    pub emit_pkg: bool,
    pub extra_cflags: Vec<String>,
    pub extra_ldflags: Vec<String>,
    pub print_timings: bool,
    pub verbose: bool,
}

impl BuildRequest {
    pub fn new(name: impl Into<String>, sdk_dir: PathBuf, out_dir: PathBuf) -> Self {
        let name = name.into();
        let bundle_id = format!(
            "org.obuntu.{}",
            name.chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .collect::<String>()
                .to_ascii_lowercase()
        );
        Self {
            name,
            bundle_id,
            version: "1".to_string(),
            short_version: "1.0.0".to_string(),
            sdk_dir,
            out_dir,
            sources: Vec::new(),
            cargo_manifest: None,
            cargo_bin: None,
            cache_dir: None,
            include_dirs: Vec::new(),
            defines: Vec::new(),
            frameworks: Vec::new(),
            libraries: Vec::new(),
            embedded_dylibs: Vec::new(),
            resources: Vec::new(),
            icon_path: None,
            arch: ArchTarget::Universal,
            profile: BuildProfile::Release,
            opt_level: None,
            lto: None,
            dead_strip: None,
            strip_symbols: false,
            emit_dsym: false,
            arm64_cpu: "apple-m1".to_string(),
            x86_64_cpu: "haswell".to_string(),
            min_macos: "14.0".to_string(),
            enable_arc: false,
            make_bundle: true,
            build_dylib: false,
            install_name: None,
            adhoc_sign: true,
            app_store_mode: false,
            hardened_runtime: true,
            sandbox: false,
            category: "public.app-category.utilities".to_string(),
            copyright: None,
            entitlements_path: None,
            cms_identity: None,
            installer_identity: None,
            emit_dmg: false,
            emit_pkg: false,
            extra_cflags: Vec::new(),
            extra_ldflags: Vec::new(),
            print_timings: false,
            verbose: false,
        }
    }

    pub fn effective_opt_level(&self) -> &str {
        if let Some(ref o) = self.opt_level {
            return o.as_str();
        }
        match self.profile {
            BuildProfile::Debug => "0",
            BuildProfile::Release => "3",
            BuildProfile::ReleaseSmall => "z",
        }
    }

    pub fn effective_lto(&self) -> LtoMode {
        if let Some(l) = self.lto {
            return l;
        }
        match self.profile {
            BuildProfile::Debug => LtoMode::None,
            BuildProfile::Release | BuildProfile::ReleaseSmall => LtoMode::Thin,
        }
    }

    pub fn effective_dead_strip(&self) -> bool {
        self.dead_strip
            .unwrap_or(!matches!(self.profile, BuildProfile::Debug))
    }
}

/// Summary returned after a successful build.
#[derive(Debug, Clone)]
pub struct BuildReport {
    pub output_path: PathBuf,
    pub executable_path: PathBuf,
    pub dsym_dir: Option<PathBuf>,
    pub dmg_path: Option<PathBuf>,
    pub pkg_path: Option<PathBuf>,
    pub slices: Vec<(String, usize)>,
    pub signatures: Vec<SliceSignatureInfo>,
    pub timings: BuildTimings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SourceKind {
    C,
    Cpp,
    ObjC,
    ObjCpp,
    Rust,
    Swift,
    MetalShader,
    Object,
}

fn classify_source(path: &Path) -> Result<SourceKind, String> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "c" => Ok(SourceKind::C),
        "cc" | "cpp" | "cxx" => Ok(SourceKind::Cpp),
        "m" => Ok(SourceKind::ObjC),
        "mm" => Ok(SourceKind::ObjCpp),
        "rs" => Ok(SourceKind::Rust),
        "swift" => Ok(SourceKind::Swift),
        "metal" => Ok(SourceKind::MetalShader),
        "o" | "a" | "dylib" => Ok(SourceKind::Object),
        other => Err(format!(
            "unsupported source file extension '.{other}' for {}",
            path.display()
        )),
    }
}

fn make_temp_workdir(tag: &str) -> Result<PathBuf, String> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = env::temp_dir().join(format!(
        "obuntu_mac_build_{tag}_{}_{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir)
        .map_err(|e| format!("failed to create temp workdir {}: {e}", dir.display()))?;
    Ok(dir)
}

fn run_checked(cmd: &mut Command, label: &str, verbose: bool) -> Result<(), String> {
    if verbose {
        eprintln!("[obuntu-mac-build] {label}: {cmd:?}");
    }
    let output = cmd
        .output()
        .map_err(|e| format!("failed to launch {label}: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        return Err(format!(
            "{label} failed (status {}):\n{stdout}{stderr}",
            output.status
        ));
    }
    Ok(())
}

/// Compute a deterministic SHA-256 cache key for a source file + compiler flags + local headers.
fn compute_unit_cache_key(
    compiler_ver: &str,
    arch: MacArch,
    flags_sig: &str,
    src: &Path,
    include_dirs: &[PathBuf],
) -> Option<String> {
    let src_bytes = fs::read(src).ok()?;
    let mut key_buf = Vec::with_capacity(src_bytes.len() + 256);
    key_buf.extend_from_slice(compiler_ver.as_bytes());
    key_buf.push(0);
    key_buf.extend_from_slice(arch.as_str().as_bytes());
    key_buf.push(0);
    key_buf.extend_from_slice(flags_sig.as_bytes());
    key_buf.push(0);
    key_buf.extend_from_slice(&src_bytes);

    // Include mtime+size of sibling `.h` headers in the source's directory and `-I` dirs so
    // editing a local header invalidates the cached object cleanly!
    let mut header_dirs = include_dirs.to_vec();
    if let Some(p) = src.parent() {
        if !p.as_os_str().is_empty() {
            header_dirs.push(p.to_path_buf());
        }
    }
    for dir in header_dirs {
        if let Ok(rd) = fs::read_dir(&dir) {
            let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
            entries.sort();
            for p in entries {
                if p.extension().and_then(|e| e.to_str()) == Some("h") {
                    if let Ok(m) = fs::metadata(&p) {
                        let mtime = m
                            .modified()
                            .ok()
                            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                            .map(|d| d.as_nanos())
                            .unwrap_or(0);
                        key_buf.extend_from_slice(p.to_string_lossy().as_bytes());
                        key_buf.extend_from_slice(&m.len().to_le_bytes());
                        key_buf.extend_from_slice(&mtime.to_le_bytes());
                    }
                }
            }
        }
    }

    Some(hex_lower(&sha256(&key_buf)))
}

/// Recursively hash all `.rs` source files under `dir` into `buf` (deterministic sorted order).
fn hash_rs_tree(dir: &Path, buf: &mut Vec<u8>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            if p.file_name().and_then(|s| s.to_str()) != Some("target") {
                hash_rs_tree(&p, buf);
            }
        } else if p.extension().and_then(|s| s.to_str()) == Some("rs") {
            if let Ok(bytes) = fs::read(&p) {
                buf.extend_from_slice(p.to_string_lossy().as_bytes());
                buf.push(0);
                buf.extend_from_slice(&bytes);
                buf.push(0);
            }
        }
    }
}

/// Compute a deterministic SHA-256 cache key for a Cargo project slice.
fn compute_cargo_cache_key(
    req: &BuildRequest,
    tc: &HostToolchain,
    arch: MacArch,
    manifest: &Path,
) -> Option<String> {
    let manifest_bytes = fs::read(manifest).ok()?;
    let mut buf = Vec::with_capacity(manifest_bytes.len() + 4096);
    buf.extend_from_slice(b"cargo-v2|");
    buf.extend_from_slice(tc.rustc_version.as_deref().unwrap_or("rustc").as_bytes());
    buf.push(0);
    buf.extend_from_slice(arch.rust_triple().as_bytes());
    buf.push(0);
    buf.extend_from_slice(req.effective_opt_level().as_bytes());
    buf.push(0);
    buf.extend_from_slice(format!("{:?}|{}|{}|{}|{}|{:?}|{:?}|{:?}",
        req.effective_lto(),
        req.effective_dead_strip(),
        req.min_macos,
        req.arm64_cpu,
        req.x86_64_cpu,
        req.cargo_bin,
        req.frameworks,
        req.libraries,
    ).as_bytes());
    buf.push(0);
    buf.extend_from_slice(sdk::read_sdk_stamp(&req.sdk_dir).as_bytes());
    buf.push(0);
    buf.extend_from_slice(&manifest_bytes);
    if let Some(root) = manifest.parent() {
        if let Ok(lock) = fs::read(root.join("Cargo.lock")) {
            buf.extend_from_slice(&lock);
        }
        hash_rs_tree(&root.join("src"), &mut buf);
    }
    Some(hex_lower(&sha256(&buf)))
}

/// Precompute source file content hashes + header directory fingerprint ONCE (shared across arm64 & x86_64!).
fn precompute_c_source_hashes(
    sources: &[(PathBuf, SourceKind)],
    include_dirs: &[PathBuf],
) -> (Vec<[u8; 32]>, [u8; 32]) {
    let mut header_dirs: Vec<PathBuf> = include_dirs.to_vec();
    for (src, _) in sources {
        if let Some(p) = src.parent() {
            if !p.as_os_str().is_empty() && !header_dirs.iter().any(|d| d == p) {
                header_dirs.push(p.to_path_buf());
            }
        }
    }
    header_dirs.sort();
    let mut hbuf = Vec::with_capacity(512);
    for dir in &header_dirs {
        if let Ok(rd) = fs::read_dir(dir) {
            let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
            entries.sort();
            for p in entries {
                if p.extension().and_then(|e| e.to_str()) == Some("h") {
                    if let Ok(m) = fs::metadata(&p) {
                        let mtime = m
                            .modified()
                            .ok()
                            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                            .map(|d| d.as_nanos())
                            .unwrap_or(0);
                        hbuf.extend_from_slice(p.to_string_lossy().as_bytes());
                        hbuf.extend_from_slice(&m.len().to_le_bytes());
                        hbuf.extend_from_slice(&mtime.to_le_bytes());
                    }
                }
            }
        }
    }
    let headers_hash = sha256(&hbuf);
    let src_hashes: Vec<[u8; 32]> = sources
        .iter()
        .map(|(src, _)| fs::read(src).map(|b| sha256(&b)).unwrap_or([0u8; 32]))
        .collect();
    (src_hashes, headers_hash)
}

struct SliceBuildOutput {
    arch: MacArch,
    bytes: Vec<u8>,
    dsym_bytes: Option<Vec<u8>>,
    cache_hits: usize,
    cache_misses: usize,
}

/// Execute a full Apple-free cross-build (single arch or Universal Fat, thin binary / `.dylib` / `.app`).
pub fn build_app(req: &BuildRequest) -> Result<BuildReport, String> {
    if req.sources.is_empty() && req.cargo_manifest.is_none() {
        return Err("no source files or --cargo manifest provided".into());
    }
    if !req.sdk_dir.join("usr").join("lib").is_dir() {
        return Err(format!(
            "SDK directory {} is missing usr/lib — run `obuntu-mac-aot sdk generate --out {}` first",
            req.sdk_dir.display(),
            req.sdk_dir.display()
        ));
    }
    if let Some(ref cdir) = req.cache_dir {
        fs::create_dir_all(cdir)
            .map_err(|e| format!("failed to create cache dir {}: {e}", cdir.display()))?;
    }

    let tc = HostToolchain::discover_fast();
    let work = make_temp_workdir(&req.name)?;
    let result = build_app_in_workdir(req, &tc, &work);
    let _ = fs::remove_dir_all(&work);
    result
}

fn build_app_in_workdir(
    req: &BuildRequest,
    tc: &HostToolchain,
    work: &Path,
) -> Result<BuildReport, String> {
    let t_total = Instant::now();
    let mut timings = BuildTimings::default();

    let mut compiled_sources = Vec::new();
    let mut resources = req.resources.clone();
    let mut has_rust = false;
    let mut has_swift = false;
    let mut has_c_family = false;

    for src in &req.sources {
        let kind = classify_source(src)?;
        match kind {
            SourceKind::MetalShader => {
                if !resources.iter().any(|r| r == src) {
                    resources.push(src.clone());
                }
            }
            SourceKind::Rust => {
                has_rust = true;
                compiled_sources.push((src.clone(), kind));
            }
            SourceKind::Swift => {
                has_swift = true;
                compiled_sources.push((src.clone(), kind));
            }
            _ => {
                has_c_family = true;
                compiled_sources.push((src.clone(), kind));
            }
        }
    }

    if req.cargo_manifest.is_none() && compiled_sources.is_empty() {
        return Err("only shader/resource files were given; at least one code source or --cargo is required".into());
    }

    // Precompute C/C++/ObjC/ObjC++ source & header hashes + SDK stamp ONCE across both arches!
    let t_compile = Instant::now();
    let sdk_stamp = sdk::read_sdk_stamp(&req.sdk_dir);
    let c_precomputed = if req.cache_dir.is_some() && has_c_family && req.cargo_manifest.is_none() {
        Some(precompute_c_source_hashes(&compiled_sources, &req.include_dirs))
    } else {
        None
    };

    // 1. Build ALL target architecture slices IN PARALLEL (`x86_64` + `arm64`)!
    let target_slices = req.arch.slices();
    let slice_results: Vec<Result<SliceBuildOutput, String>> = std::thread::scope(|scope| {
        let handles: Vec<_> = target_slices
            .iter()
            .map(|&arch| {
                let compiled_ref = &compiled_sources;
                let precomp_ref = c_precomputed.as_ref();
                let sdk_stamp_ref = sdk_stamp.as_str();
                scope.spawn(move || -> Result<SliceBuildOutput, String> {
                    let arch_dir = work.join(arch.as_str());
                    fs::create_dir_all(&arch_dir)
                        .map_err(|e| format!("failed to create arch dir: {e}"))?;
                    if let Some(ref manifest) = req.cargo_manifest {
                        compile_and_link_cargo(req, tc, arch, manifest, &arch_dir)
                    } else if has_rust && !has_c_family && !has_swift {
                        if compiled_ref.len() != 1 {
                            return Err("direct Rust build expects a single crate root `.rs` file (or use --cargo Cargo.toml)".into());
                        }
                        compile_and_link_rust(req, tc, arch, &compiled_ref[0].0, &arch_dir)
                    } else if has_swift && !has_c_family && !has_rust {
                        compile_and_link_swift(req, tc, arch, compiled_ref, &arch_dir)
                    } else {
                        compile_and_link_clang(req, tc, arch, compiled_ref, &arch_dir, precomp_ref, sdk_stamp_ref)
                    }
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });

    let mut built_slices: Vec<(MacArch, Vec<u8>)> = Vec::with_capacity(target_slices.len());
    let mut unstripped_slices: Vec<(MacArch, Vec<u8>)> = Vec::new();
    for res in slice_results {
        let s = res?;
        timings.cache_hits += s.cache_hits;
        timings.cache_misses += s.cache_misses;
        if let Some(unstripped) = s.dsym_bytes {
            unstripped_slices.push((s.arch, unstripped));
        }
        built_slices.push((s.arch, s.bytes));
    }
    timings.compile_link_ms = t_compile.elapsed().as_millis() as u64;

    let slice_sizes: Vec<(String, usize)> = built_slices
        .iter()
        .map(|(a, b)| (a.as_str().to_string(), b.len()))
        .collect();

    // 2. Universal Fat Mach-O merge via pure-Rust lipo
    let t_lipo = Instant::now();
    let combined_macho = if built_slices.len() == 1 {
        built_slices.into_iter().next().unwrap().1
    } else {
        let refs: Vec<&[u8]> = built_slices.iter().map(|(_, b)| b.as_slice()).collect();
        lipo::create_universal(&refs)?
    };
    let combined_dsym = if unstripped_slices.is_empty() {
        None
    } else if unstripped_slices.len() == 1 {
        Some(unstripped_slices.into_iter().next().unwrap().1)
    } else {
        let refs: Vec<&[u8]> = unstripped_slices.iter().map(|(_, b)| b.as_slice()).collect();
        Some(lipo::create_universal(&refs)?)
    };
    timings.lipo_ms = t_lipo.elapsed().as_millis() as u64;

    fs::create_dir_all(&req.out_dir)
        .map_err(|e| format!("failed to create output dir {}: {e}", req.out_dir.display()))?;

    // 3. Bundle (.app) OR standalone binary / `.dylib` + sign + parallel `.dmg` & `.pkg`
    if req.make_bundle && !req.build_dylib {
        let t_bundle = Instant::now();
        let mut bcfg = BundleConfig::new(&req.name, &req.bundle_id);
        bcfg.version = req.version.clone();
        bcfg.short_version = req.short_version.clone();
        bcfg.min_macos = req.min_macos.clone();
        bcfg.category = req.category.clone();
        if let Some(ref c) = req.copyright {
            bcfg.copyright = c.clone();
        }
        bcfg.app_store_mode = req.app_store_mode;
        bcfg.hardened_runtime = req.hardened_runtime || req.app_store_mode;
        bcfg.sandbox = req.sandbox || req.app_store_mode;
        bcfg.icon_path = req.icon_path.clone();
        bcfg.cache_dir = req.cache_dir.clone();
        bcfg.resources = resources;
        bcfg.embedded_dylibs = req.embedded_dylibs.clone();
        bcfg.adhoc_sign = req.adhoc_sign;
        if let Some(ref ep) = req.entitlements_path {
            bcfg.entitlements = Some(
                fs::read(ep)
                    .map_err(|e| format!("failed to read entitlements {}: {e}", ep.display()))?,
            );
        }
        bcfg.cms_identity = req.cms_identity.clone();
        bcfg.dsym_binary = combined_dsym;

        let out: BundleOutput = bundle::package_app_bundle(&req.out_dir, &combined_macho, &bcfg)?;
        timings.bundle_sign_ms = t_bundle.elapsed().as_millis() as u64;

        // Build .dmg and .pkg IN PARALLEL when both are requested!
        let app_dir_ref = &out.app_dir;
        let (dmg_res, pkg_res): (
            Result<Option<(PathBuf, u64)>, String>,
            Result<Option<(PathBuf, u64)>, String>,
        ) = std::thread::scope(|scope| {
            let h_dmg = scope.spawn(move || -> Result<Option<(PathBuf, u64)>, String> {
                if !req.emit_dmg {
                    return Ok(None);
                }
                let t0 = Instant::now();
                let p = req.out_dir.join(format!("{}.dmg", req.name));
                dmg::create_dmg_from_app(app_dir_ref, &p, &DmgOptions::new(&req.name))?;
                Ok(Some((p, t0.elapsed().as_millis() as u64)))
            });
            let h_pkg = scope.spawn(move || -> Result<Option<(PathBuf, u64)>, String> {
                if !req.emit_pkg {
                    return Ok(None);
                }
                let t0 = Instant::now();
                let p = req.out_dir.join(format!("{}.pkg", req.name));
                let mut popts = PkgOptions::new(&req.name, &req.bundle_id, &req.short_version);
                popts.min_macos = req.min_macos.clone();
                popts.installer_identity = req.installer_identity.clone();
                pkg_writer::create_pkg_from_app(app_dir_ref, &p, &popts)?;
                Ok(Some((p, t0.elapsed().as_millis() as u64)))
            });
            (h_dmg.join().unwrap(), h_pkg.join().unwrap())
        });

        let dmg_path = match dmg_res? {
            Some((p, ms)) => {
                timings.dmg_ms = ms;
                Some(p)
            }
            None => None,
        };
        let pkg_path = match pkg_res? {
            Some((p, ms)) => {
                timings.pkg_ms = ms;
                Some(p)
            }
            None => None,
        };
        timings.total_ms = t_total.elapsed().as_millis() as u64;

        Ok(BuildReport {
            output_path: out.app_dir,
            executable_path: out.executable_path,
            dsym_dir: out.dsym_dir,
            dmg_path,
            pkg_path,
            slices: slice_sizes,
            signatures: out.signatures,
            timings,
        })
    } else {
        let t_sign = Instant::now();
        let ent_bytes = match &req.entitlements_path {
            Some(ep) => Some(
                fs::read(ep)
                    .map_err(|e| format!("failed to read entitlements {}: {e}", ep.display()))?,
            ),
            None => None,
        };
        let (final_bytes, sigs) = if req.adhoc_sign || req.cms_identity.is_some() {
            let opts = AdHocSignOptions {
                identifier: &req.bundle_id,
                info_plist: None,
                code_resources: None,
                entitlements: ent_bytes.as_deref(),
                hardened_runtime: req.hardened_runtime || req.app_store_mode,
                cms_identity: req.cms_identity.as_ref(),
            };
            let (signed, infos) = codesign::sign_macho_adhoc(&combined_macho, &opts)?;
            codesign::verify_macho_signature(&signed)?;
            (signed, infos)
        } else {
            (combined_macho, Vec::new())
        };
        let fname = if req.build_dylib && !req.name.ends_with(".dylib") {
            if req.name.starts_with("lib") {
                format!("{}.dylib", req.name)
            } else {
                format!("lib{}.dylib", req.name)
            }
        } else {
            req.name.clone()
        };
        let exe_path = req.out_dir.join(&fname);
        fs::write(&exe_path, &final_bytes)
            .map_err(|e| format!("failed to write {}: {e}", exe_path.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut p = fs::metadata(&exe_path)
                .map_err(|e| e.to_string())?
                .permissions();
            p.set_mode(0o755);
            let _ = fs::set_permissions(&exe_path, p);
        }
        timings.bundle_sign_ms = t_sign.elapsed().as_millis() as u64;
        timings.total_ms = t_total.elapsed().as_millis() as u64;

        Ok(BuildReport {
            output_path: exe_path.clone(),
            executable_path: exe_path,
            dsym_dir: None,
            dmg_path: None,
            pkg_path: None,
            slices: slice_sizes,
            signatures: sigs,
            timings,
        })
    }
}

fn compile_and_link_clang(
    req: &BuildRequest,
    tc: &HostToolchain,
    arch: MacArch,
    sources: &[(PathBuf, SourceKind)],
    arch_dir: &Path,
    precomputed: Option<&(Vec<[u8; 32]>, [u8; 32])>,
    sdk_stamp: &str,
) -> Result<SliceBuildOutput, String> {
    let clang = tc
        .clang
        .as_ref()
        .ok_or_else(|| "clang not found on host; install LLVM/Clang".to_string())?;
    let clangxx = tc.clangxx.as_ref().unwrap_or(clang);
    let clang_ver = tc.clang_version.as_deref().unwrap_or("clang");

    let triple = arch.clang_triple(&req.min_macos);
    let opt_flag = format!("-O{}", req.effective_opt_level());
    let lto = req.effective_lto();

    let needs_objc = sources
        .iter()
        .any(|(_, k)| matches!(k, SourceKind::ObjC | SourceKind::ObjCpp));
    let needs_cxx = sources
        .iter()
        .any(|(_, k)| matches!(k, SourceKind::Cpp | SourceKind::ObjCpp));

    let flags_sig = format!(
        "v2|{triple}|{opt_flag}|{lto:?}|{}|{}|{}|{}|{}|{:?}|{:?}",
        req.arm64_cpu,
        req.x86_64_cpu,
        req.enable_arc,
        req.emit_dsym,
        req.build_dylib,
        req.defines,
        req.extra_cflags
    );
    let target_cpu = match arch {
        MacArch::Arm64 => req.arm64_cpu.as_str(),
        MacArch::X86_64 => req.x86_64_cpu.as_str(),
    };

    // Derive deterministic per-unit keys directly from precomputed source + header hashes (ZERO disk I/O!)
    let unit_keys: Vec<String> = match precomputed {
        Some((src_hashes, hdr_hash)) => src_hashes
            .iter()
            .map(|sh| {
                let mut kb = Vec::with_capacity(128 + flags_sig.len());
                kb.extend_from_slice(clang_ver.as_bytes());
                kb.push(0);
                kb.extend_from_slice(arch.as_str().as_bytes());
                kb.push(0);
                kb.extend_from_slice(flags_sig.as_bytes());
                kb.push(0);
                kb.extend_from_slice(sh);
                kb.extend_from_slice(hdr_hash);
                hex_lower(&sha256(&kb))
            })
            .collect(),
        None => vec![String::new(); sources.len()],
    };

    // Check full Linked Mach-O Slice Cache UP FRONT before touching any `.o` files or spawning threads!
    let link_cache_paths: Option<(PathBuf, Option<PathBuf>)> = req.cache_dir.as_ref().map(|cdir| {
        let mut lbuf = Vec::with_capacity(1024);
        lbuf.extend_from_slice(
            format!(
                "link-v2|{}|{}|{:?}|{}|{}|{}|{}|{:?}|{}|{:?}|{:?}|{:?}|",
                arch.as_str(),
                req.min_macos,
                req.profile,
                req.effective_dead_strip(),
                req.strip_symbols,
                req.emit_dsym,
                req.build_dylib,
                req.install_name,
                target_cpu,
                req.frameworks,
                req.libraries,
                req.extra_ldflags,
            )
            .as_bytes(),
        );
        lbuf.extend_from_slice(sdk_stamp.as_bytes());
        for k in &unit_keys {
            lbuf.push(0);
            lbuf.extend_from_slice(k.as_bytes());
        }
        for dylib in &req.embedded_dylibs {
            if let Ok(b) = fs::read(dylib) {
                lbuf.push(0);
                lbuf.extend_from_slice(&sha256(&b));
            }
        }
        let lkey = hex_lower(&sha256(&lbuf));
        let main_p = cdir.join(format!("link_{}_{lkey}.macho", arch.as_str()));
        let dsym_p = if req.emit_dsym {
            Some(cdir.join(format!("link_{}_{lkey}.dsym", arch.as_str())))
        } else {
            None
        };
        (main_p, dsym_p)
    });

    if let Some((ref main_p, ref dsym_p)) = link_cache_paths {
        let dsym_ok = dsym_p.as_ref().is_none_or(|p| p.is_file());
        if main_p.is_file() && dsym_ok {
            let bytes = fs::read(main_p).map_err(|e| e.to_string())?;
            let dsym_bytes = match dsym_p {
                Some(p) => Some(fs::read(p).map_err(|e| e.to_string())?),
                None => None,
            };
            return Ok(SliceBuildOutput {
                arch,
                bytes,
                dsym_bytes,
                cache_hits: sources.len() + 1,
                cache_misses: 0,
            });
        }
    }

    // Compile all C/C++/ObjC/ObjC++ translation units IN PARALLEL across CPU cores!
    // Zero-copy cache hits pass the cached `.o` path directly to `ld64.lld`!
    let unit_results: Vec<Result<(PathBuf, bool), String>> = std::thread::scope(|scope| {
        let max_jobs = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(2)
            .min(sources.len().max(1))
            .min(8);
        let chunk_sz = sources.len().div_ceil(max_jobs).max(1);
        let handles: Vec<_> = sources
            .chunks(chunk_sz)
            .enumerate()
            .map(|(batch_idx, batch)| {
                let triple_ref = &triple;
                let opt_flag_ref = &opt_flag;
                let unit_keys_ref = &unit_keys;
                scope.spawn(move || -> Vec<Result<(PathBuf, bool), String>> {
                    batch
                        .iter()
                        .enumerate()
                        .map(|(local_i, (src, kind))| {
                            let idx = batch_idx * chunk_sz + local_i;
                            if *kind == SourceKind::Object {
                                return Ok((src.clone(), false));
                            }
                            let obj = arch_dir.join(format!("obj_{idx}.o"));

                            let cache_path = req.cache_dir.as_ref().and_then(|cdir| {
                                let k = &unit_keys_ref[idx];
                                if k.is_empty() {
                                    None
                                } else {
                                    Some(cdir.join(format!("o_{}_{k}.o", arch.as_str())))
                                }
                            });
                            if let Some(ref cp) = cache_path {
                                if cp.is_file() {
                                    return Ok((cp.clone(), true));
                                }
                            }

                            let compiler = match kind {
                                SourceKind::Cpp | SourceKind::ObjCpp => clangxx,
                                _ => clang,
                            };
                            let mut cmd = Command::new(compiler);
                            cmd.args(["-target", triple_ref]);
                            cmd.arg("-isysroot").arg(&req.sdk_dir);
                            cmd.arg("-F")
                                .arg(req.sdk_dir.join("System").join("Library").join("Frameworks"));
                            cmd.arg(opt_flag_ref);

                            match arch {
                                MacArch::Arm64 => {
                                    cmd.arg(format!("-mcpu={}", req.arm64_cpu));
                                }
                                MacArch::X86_64 => {
                                    cmd.arg(format!("-march={}", req.x86_64_cpu));
                                }
                            }

                            if matches!(req.profile, BuildProfile::Debug) || req.emit_dsym {
                                cmd.arg("-g");
                            }
                            if !matches!(req.profile, BuildProfile::Debug) {
                                cmd.args(["-ffunction-sections", "-fdata-sections"]);
                            }
                            match lto {
                                LtoMode::None => {}
                                LtoMode::Thin => {
                                    cmd.arg("-flto=thin");
                                }
                                LtoMode::Full => {
                                    cmd.arg("-flto");
                                }
                            }

                            match kind {
                                SourceKind::ObjC => {
                                    cmd.args(["-fobjc-runtime=macosx-14.0", "-fblocks"]);
                                    if req.enable_arc {
                                        cmd.arg("-fobjc-arc");
                                    } else {
                                        cmd.arg("-fno-objc-arc");
                                    }
                                }
                                SourceKind::ObjCpp => {
                                    cmd.args(["-std=c++17", "-nostdinc++", "-fobjc-runtime=macosx-14.0", "-fblocks"]);
                                    cmd.arg("-isystem")
                                        .arg(req.sdk_dir.join("usr").join("include").join("c++").join("v1"));
                                    if req.enable_arc {
                                        cmd.arg("-fobjc-arc");
                                    } else {
                                        cmd.arg("-fno-objc-arc");
                                    }
                                }
                                SourceKind::Cpp => {
                                    cmd.args(["-std=c++17", "-nostdinc++"]);
                                    cmd.arg("-isystem")
                                        .arg(req.sdk_dir.join("usr").join("include").join("c++").join("v1"));
                                }
                                SourceKind::C => {
                                    cmd.args(["-std=c11", "-fblocks"]);
                                }
                                _ => {}
                            }

                            if req.build_dylib {
                                cmd.arg("-fPIC");
                            }
                            for inc in &req.include_dirs {
                                cmd.arg("-I").arg(inc);
                            }
                            for def in &req.defines {
                                cmd.arg(format!("-D{def}"));
                            }
                            for flag in &req.extra_cflags {
                                cmd.arg(flag);
                            }

                            cmd.arg("-c").arg(src).arg("-o").arg(&obj);
                            run_checked(
                                &mut cmd,
                                &format!("clang {} {}", arch.as_str(), src.display()),
                                req.verbose,
                            )?;

                            if let Some(ref cp) = cache_path {
                                let _ = fs::copy(&obj, cp);
                            }
                            Ok((obj, false))
                        })
                        .collect()
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap())
            .collect()
    });

    let mut objects = Vec::with_capacity(sources.len());
    let mut cache_hits = 0usize;
    let mut cache_misses = 0usize;
    for r in unit_results {
        let (o, hit) = r?;
        if hit {
            cache_hits += 1;
        } else {
            cache_misses += 1;
        }
        objects.push(o);
    }

    // Link with ld64.lld / rust-lld -flavor darwin (with --icf=safe, --deduplicate-strings,
    // --lto-O3/--lto-CGO3, -mcpu, and incremental -cache_path_lto!)
    let unstripped_path = arch_dir.join(format!("{}_unstripped", req.name));
    let mut link = tc.darwin_linker_command()?;
    link.args([
        "-arch",
        arch.as_str(),
        "-platform_version",
        "macos",
        &req.min_macos,
        &req.min_macos,
        "-headerpad",
        "0x100",
    ]);
    if !matches!(req.profile, BuildProfile::Debug) {
        link.args(["--icf=safe", "--deduplicate-strings", "-mcpu", target_cpu]);
        if lto != LtoMode::None {
            match req.profile {
                BuildProfile::Release => {
                    link.args(["--lto-O3", "--lto-CGO3"]);
                }
                BuildProfile::ReleaseSmall => {
                    link.args(["--lto-O2", "--lto-CGO2"]);
                }
                BuildProfile::Debug => {}
            }
        }
        if lto == LtoMode::Thin {
            if let Some(ref cdir) = req.cache_dir {
                let lto_cache = cdir.join(format!("thinlto-{}", arch.as_str()));
                let _ = fs::create_dir_all(&lto_cache);
                link.arg("-cache_path_lto").arg(&lto_cache);
            }
        }
    }
    if req.build_dylib {
        let inst = req.install_name.clone().unwrap_or_else(|| {
            let stem = req.name.trim_end_matches(".dylib");
            if stem.starts_with("lib") {
                format!("@rpath/{stem}.dylib")
            } else {
                format!("@rpath/lib{stem}.dylib")
            }
        });
        link.args(["-dylib", "-install_name", &inst]);
    }
    if !req.embedded_dylibs.is_empty() {
        link.args(["-rpath", "@executable_path/../Frameworks"]);
    }
    link.arg("-syslibroot").arg(&req.sdk_dir);
    link.arg("-L").arg(req.sdk_dir.join("usr").join("lib"));
    link.arg("-F")
        .arg(req.sdk_dir.join("System").join("Library").join("Frameworks"));

    if req.effective_dead_strip() {
        link.arg("-dead_strip");
    }
    if req.strip_symbols && !req.emit_dsym {
        link.arg("-S");
    }

    for obj in &objects {
        link.arg(obj);
    }
    for dylib in &req.embedded_dylibs {
        link.arg(dylib);
    }

    link.arg("-lSystem");
    if needs_objc || !req.frameworks.is_empty() {
        link.arg("-lobjc");
    }
    if needs_cxx {
        link.arg("-lc++");
    }
    for lib in &req.libraries {
        link.arg(format!("-l{lib}"));
    }
    for fw in &req.frameworks {
        link.args(["-framework", fw]);
    }
    for flag in &req.extra_ldflags {
        link.arg(flag);
    }
    link.arg("-o").arg(&unstripped_path);

    run_checked(&mut link, &format!("ld64.lld {}", arch.as_str()), req.verbose)?;

    let unstripped_bytes = fs::read(&unstripped_path)
        .map_err(|e| format!("failed to read linked Mach-O: {e}"))?;

    let (final_bytes, final_dsym) = if req.strip_symbols && req.emit_dsym {
        // Fast path: strip with `llvm-strip -S -x` in ~2 ms instead of re-running ThinLTO!
        let stripped_path = arch_dir.join(format!("{}_stripped", req.name));
        let fast_stripped = if let Some(ref strip_bin) = tc.llvm_strip {
            fs::copy(&unstripped_path, &stripped_path).ok().and_then(|_| {
                let mut scmd = Command::new(strip_bin);
                scmd.args(["-S", "-x"]).arg(&stripped_path);
                if run_checked(&mut scmd, &format!("llvm-strip {}", arch.as_str()), req.verbose).is_ok() {
                    fs::read(&stripped_path).ok()
                } else {
                    None
                }
            })
        } else {
            None
        };

        let stripped = match fast_stripped {
            Some(bytes) => bytes,
            None => {
                // Fallback: re-link with -S -x when llvm-strip is unavailable
                let mut strip_link = tc.darwin_linker_command()?;
                strip_link.args([
                    "-arch",
                    arch.as_str(),
                    "-platform_version",
                    "macos",
                    &req.min_macos,
                    &req.min_macos,
                    "-headerpad",
                    "0x100",
                    "-S",
                    "-x",
                ]);
                strip_link.arg("-syslibroot").arg(&req.sdk_dir);
                strip_link.arg("-L").arg(req.sdk_dir.join("usr").join("lib"));
                strip_link
                    .arg("-F")
                    .arg(req.sdk_dir.join("System").join("Library").join("Frameworks"));
                if req.effective_dead_strip() {
                    strip_link.arg("-dead_strip");
                }
                for obj in &objects {
                    strip_link.arg(obj);
                }
                for dylib in &req.embedded_dylibs {
                    strip_link.arg(dylib);
                }
                strip_link.arg("-lSystem");
                if needs_objc || !req.frameworks.is_empty() {
                    strip_link.arg("-lobjc");
                }
                if needs_cxx {
                    strip_link.arg("-lc++");
                }
                for lib in &req.libraries {
                    strip_link.arg(format!("-l{lib}"));
                }
                for fw in &req.frameworks {
                    strip_link.args(["-framework", fw]);
                }
                for flag in &req.extra_ldflags {
                    strip_link.arg(flag);
                }
                strip_link.arg("-o").arg(&stripped_path);
                run_checked(
                    &mut strip_link,
                    &format!("ld64.lld (stripped) {}", arch.as_str()),
                    req.verbose,
                )?;
                fs::read(&stripped_path)
                    .map_err(|e| format!("failed to read stripped Mach-O: {e}"))?
            }
        };

        (stripped, Some(unstripped_bytes))
    } else {
        let dsym = if req.emit_dsym {
            Some(unstripped_bytes.clone())
        } else {
            None
        };
        (unstripped_bytes, dsym)
    };

    // Populate linked Mach-O slice cache for sub-millisecond warm rebuilds!
    if let Some((ref main_p, ref dsym_p)) = link_cache_paths {
        let _ = fs::write(main_p, &final_bytes);
        if let (Some(p), Some(db)) = (dsym_p, final_dsym.as_ref()) {
            let _ = fs::write(p, db);
        }
    }

    Ok(SliceBuildOutput {
        arch,
        bytes: final_bytes,
        dsym_bytes: final_dsym,
        cache_hits,
        cache_misses,
    })
}

fn compile_and_link_rust(
    req: &BuildRequest,
    tc: &HostToolchain,
    arch: MacArch,
    src: &Path,
    arch_dir: &Path,
) -> Result<SliceBuildOutput, String> {
    let rustc = tc.rustc_for_arch(arch).ok_or_else(|| {
        format!(
            "Rust stdlib for target '{}' not found — install with `rustup target add {}`",
            arch.rust_triple(),
            arch.rust_triple()
        )
    })?;
    let lld = tc
        .lld
        .as_ref()
        .ok_or_else(|| "ld64.lld / rust-lld not found for Rust Darwin link".to_string())?;
    let self_exe = env::current_exe()
        .map_err(|e| format!("failed to locate current executable for Darwin linker trampoline: {e}"))?;

    // Check content-addressed cache for single-file Rust builds
    let flags_sig = format!(
        "rust|{}|{}|{:?}|{}|{}|{:?}|{:?}",
        arch.rust_triple(),
        req.effective_opt_level(),
        req.effective_lto(),
        req.arm64_cpu,
        req.x86_64_cpu,
        req.frameworks,
        req.libraries
    );
    let cache_path = req.cache_dir.as_ref().and_then(|cdir| {
        let ver = tc.rustc_version.as_deref().unwrap_or("rustc");
        let key = compute_unit_cache_key(ver, arch, &flags_sig, src, &[])?;
        Some(cdir.join(format!("rs_{}_{key}.macho", arch.as_str())))
    });
    if let Some(ref cp) = cache_path {
        if cp.is_file() {
            let bytes = fs::read(cp).map_err(|e| e.to_string())?;
            let dsym = if req.emit_dsym { Some(bytes.clone()) } else { None };
            return Ok(SliceBuildOutput {
                arch,
                bytes,
                dsym_bytes: dsym,
                cache_hits: 1,
                cache_misses: 0,
            });
        }
    }

    let out_bin = arch_dir.join(format!("{}_rust", req.name));
    let mut cmd = Command::new(rustc);
    cmd.args(["--edition", "2021", "--target", arch.rust_triple()]);
    cmd.arg("-C").arg(format!("opt-level={}", req.effective_opt_level()));

    match req.effective_lto() {
        LtoMode::None => {}
        LtoMode::Thin => {
            cmd.args(["-C", "lto=thin", "-C", "codegen-units=1"]);
        }
        LtoMode::Full => {
            cmd.args(["-C", "lto=fat", "-C", "codegen-units=1"]);
        }
    }

    match arch {
        MacArch::Arm64 => {
            cmd.arg("-C").arg(format!("target-cpu={}", req.arm64_cpu));
        }
        MacArch::X86_64 => {
            cmd.arg("-C").arg(format!("target-cpu={}", req.x86_64_cpu));
        }
    }

    if matches!(req.profile, BuildProfile::Debug) || req.emit_dsym {
        cmd.args(["-C", "debuginfo=2"]);
    }
    if req.strip_symbols && !req.emit_dsym {
        cmd.args(["-C", "strip=symbols"]);
    }

    cmd.env("SDKROOT", &req.sdk_dir);
    cmd.arg("-C")
        .arg(format!("linker={}", self_exe.display()));
    cmd.env("OBUNTU_MAC_DARWIN_LD_MODE", "1");
    cmd.env("OBUNTU_MAC_DARWIN_LD_BIN", lld);
    cmd.env(
        "OBUNTU_MAC_DARWIN_LD_FLAVOR",
        if tc.lld_is_rust_lld { "rust-lld" } else { "ld64" },
    );
    cmd.env("OBUNTU_MAC_DARWIN_LD_SDK", &req.sdk_dir);
    cmd.env("OBUNTU_MAC_DARWIN_LD_ARCH", arch.as_str());
    cmd.env("OBUNTU_MAC_DARWIN_LD_MIN_MACOS", &req.min_macos);
    cmd.env(
        "OBUNTU_MAC_DARWIN_LD_DEAD_STRIP",
        if req.effective_dead_strip() { "1" } else { "0" },
    );
    cmd.env(
        "OBUNTU_MAC_DARWIN_LD_OPT",
        if matches!(req.profile, BuildProfile::Debug) { "debug" } else { "release" },
    );
    cmd.env(
        "OBUNTU_MAC_DARWIN_LD_CPU",
        match arch {
            MacArch::Arm64 => &req.arm64_cpu,
            MacArch::X86_64 => &req.x86_64_cpu,
        },
    );
    cmd.env("OBUNTU_MAC_DARWIN_LD_FRAMEWORKS", req.frameworks.join(","));
    cmd.env("OBUNTU_MAC_DARWIN_LD_LIBS", req.libraries.join(","));
    if !req.embedded_dylibs.is_empty() {
        let joined = env::join_paths(&req.embedded_dylibs)
            .map_err(|e| format!("invalid embedded dylib path: {e}"))?;
        cmd.env("OBUNTU_MAC_DARWIN_LD_EMBED", joined);
    }

    cmd.arg(src).arg("-o").arg(&out_bin);

    run_checked(
        &mut cmd,
        &format!("rustc {} {}", arch.rust_triple(), src.display()),
        req.verbose,
    )?;

    let bytes = fs::read(&out_bin)
        .map_err(|e| format!("failed to read Rust Mach-O {}: {e}", out_bin.display()))?;
    if let Some(ref cp) = cache_path {
        let _ = fs::write(cp, &bytes);
    }
    let dsym = if req.emit_dsym {
        Some(bytes.clone())
    } else {
        None
    };
    Ok(SliceBuildOutput {
        arch,
        bytes,
        dsym_bytes: dsym,
        cache_hits: 0,
        cache_misses: 1,
    })
}

/// Cross-compile a full multi-file Cargo project (`Cargo.toml`) to `aarch64-apple-darwin` or
/// `x86_64-apple-darwin` using our pure-Rust `__darwin-ld` trampoline + clean-room SDK.
fn compile_and_link_cargo(
    req: &BuildRequest,
    tc: &HostToolchain,
    arch: MacArch,
    manifest: &Path,
    arch_dir: &Path,
) -> Result<SliceBuildOutput, String> {
    let rustc = tc.rustc_for_arch(arch).ok_or_else(|| {
        format!(
            "Rust stdlib for target '{}' not found — install with `rustup target add {}`",
            arch.rust_triple(),
            arch.rust_triple()
        )
    })?;
    let cargo = rustc
        .parent()
        .map(|d| d.join(if cfg!(windows) { "cargo.exe" } else { "cargo" }))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from(if cfg!(windows) { "cargo.exe" } else { "cargo" }));
    let lld = tc
        .lld
        .as_ref()
        .ok_or_else(|| "ld64.lld / rust-lld not found for Cargo Darwin link".to_string())?;
    let self_exe = env::current_exe()
        .map_err(|e| format!("failed to locate current executable: {e}"))?;

    // Fast Cargo Content-Hash Slice Cache: skips spawning `cargo` completely when Cargo.toml,
    // Cargo.lock, src/**/*.rs, SDK, and flags are unchanged!
    let cargo_cache_path = req.cache_dir.as_ref().and_then(|cdir| {
        let key = compute_cargo_cache_key(req, tc, arch, manifest)?;
        Some(cdir.join(format!("cargo_{}_{key}.macho", arch.as_str())))
    });
    if let Some(ref cp) = cargo_cache_path {
        if cp.is_file() {
            let bytes = fs::read(cp).map_err(|e| e.to_string())?;
            let dsym = if req.emit_dsym { Some(bytes.clone()) } else { None };
            return Ok(SliceBuildOutput {
                arch,
                bytes,
                dsym_bytes: dsym,
                cache_hits: 1,
                cache_misses: 0,
            });
        }
    }

    // Separate per-arch target dir (inside cache_dir when incremental!) so arm64 & x86_64 run in parallel!
    let target_dir = match &req.cache_dir {
        Some(cdir) => cdir.join(format!("cargo-target-{}", arch.as_str())),
        None => arch_dir.join("cargo-target"),
    };

    let mut cmd = Command::new(&cargo);
    cmd.args(["build", "--manifest-path"])
        .arg(manifest)
        .args(["--target", arch.rust_triple(), "--target-dir"])
        .arg(&target_dir);
    if !matches!(req.profile, BuildProfile::Debug) {
        cmd.arg("--release");
        match req.effective_lto() {
            LtoMode::None => {}
            LtoMode::Thin => {
                cmd.args(["--config", "profile.release.lto=\"thin\""]);
            }
            LtoMode::Full => {
                cmd.args(["--config", "profile.release.lto=\"fat\""]);
            }
        }
    }
    if let Some(ref bin) = req.cargo_bin {
        cmd.args(["--bin", bin]);
    }

    let linker_env = match arch {
        MacArch::Arm64 => "CARGO_TARGET_AARCH64_APPLE_DARWIN_LINKER",
        MacArch::X86_64 => "CARGO_TARGET_X86_64_APPLE_DARWIN_LINKER",
    };
    let cpu = match arch {
        MacArch::Arm64 => &req.arm64_cpu,
        MacArch::X86_64 => &req.x86_64_cpu,
    };
    let mut rflags = vec![format!("-Ctarget-cpu={cpu}")];
    if !matches!(req.profile, BuildProfile::Debug) {
        rflags.push(format!("-Copt-level={}", req.effective_opt_level()));
    }

    cmd.env("RUSTC", rustc);
    cmd.env("SDKROOT", &req.sdk_dir);
    cmd.env(linker_env, &self_exe);
    cmd.env("CARGO_ENCODED_RUSTFLAGS", rflags.join("\x1f"));
    cmd.env("OBUNTU_MAC_DARWIN_LD_MODE", "1");
    cmd.env("OBUNTU_MAC_DARWIN_LD_BIN", lld);
    cmd.env(
        "OBUNTU_MAC_DARWIN_LD_FLAVOR",
        if tc.lld_is_rust_lld { "rust-lld" } else { "ld64" },
    );
    cmd.env("OBUNTU_MAC_DARWIN_LD_SDK", &req.sdk_dir);
    cmd.env("OBUNTU_MAC_DARWIN_LD_ARCH", arch.as_str());
    cmd.env("OBUNTU_MAC_DARWIN_LD_MIN_MACOS", &req.min_macos);
    cmd.env(
        "OBUNTU_MAC_DARWIN_LD_DEAD_STRIP",
        if req.effective_dead_strip() { "1" } else { "0" },
    );
    cmd.env(
        "OBUNTU_MAC_DARWIN_LD_OPT",
        if matches!(req.profile, BuildProfile::Debug) { "debug" } else { "release" },
    );
    cmd.env(
        "OBUNTU_MAC_DARWIN_LD_CPU",
        match arch {
            MacArch::Arm64 => &req.arm64_cpu,
            MacArch::X86_64 => &req.x86_64_cpu,
        },
    );
    cmd.env("OBUNTU_MAC_DARWIN_LD_FRAMEWORKS", req.frameworks.join(","));
    cmd.env("OBUNTU_MAC_DARWIN_LD_LIBS", req.libraries.join(","));
    if !req.embedded_dylibs.is_empty() {
        let joined = env::join_paths(&req.embedded_dylibs)
            .map_err(|e| format!("invalid embedded dylib path: {e}"))?;
        cmd.env("OBUNTU_MAC_DARWIN_LD_EMBED", joined);
    }

    run_checked(
        &mut cmd,
        &format!("cargo build {}", arch.rust_triple()),
        req.verbose,
    )?;

    let prof_dir = if matches!(req.profile, BuildProfile::Debug) {
        "debug"
    } else {
        "release"
    };
    let bin_dir = target_dir.join(arch.rust_triple()).join(prof_dir);
    let bin_path = if let Some(ref b) = req.cargo_bin {
        bin_dir.join(b)
    } else {
        // Auto-detect the single Mach-O executable produced in bin_dir
        let named = bin_dir.join(&req.name);
        if named.is_file() {
            named
        } else {
            fs::read_dir(&bin_dir)
                .map_err(|e| format!("failed to scan {}: {e}", bin_dir.display()))?
                .flatten()
                .map(|e| e.path())
                .find(|p| {
                    p.is_file()
                        && p.extension().is_none()
                        && fs::read(p)
                            .map(|b| b.len() >= 4 && &b[0..4] == &[0xcf, 0xfa, 0xed, 0xfe])
                            .unwrap_or(false)
                })
                .ok_or_else(|| {
                    format!(
                        "could not find compiled Mach-O binary under {} (pass --bin <name>)",
                        bin_dir.display()
                    )
                })?
        }
    };

    let bytes = fs::read(&bin_path)
        .map_err(|e| format!("failed to read Cargo Mach-O {}: {e}", bin_path.display()))?;
    if let Some(ref cp) = cargo_cache_path {
        let _ = fs::write(cp, &bytes);
    }
    let dsym = if req.emit_dsym {
        Some(bytes.clone())
    } else {
        None
    };
    Ok(SliceBuildOutput {
        arch,
        bytes,
        dsym_bytes: dsym,
        cache_hits: 0,
        cache_misses: 1,
    })
}

fn compile_and_link_swift(
    req: &BuildRequest,
    tc: &HostToolchain,
    arch: MacArch,
    sources: &[(PathBuf, SourceKind)],
    arch_dir: &Path,
) -> Result<SliceBuildOutput, String> {
    let swiftc = tc.swiftc.as_ref().ok_or_else(|| {
        "swiftc is not installed on this host (set OBUNTU_MAC_SWIFTC or install Swift toolchain)"
            .to_string()
    })?;
    let out_bin = arch_dir.join(format!("{}_swift", req.name));
    let mut cmd = Command::new(swiftc);
    cmd.args(["-target", &arch.clang_triple(&req.min_macos)]);
    cmd.arg("-sdk").arg(&req.sdk_dir);
    match req.profile {
        BuildProfile::Debug => {
            cmd.arg("-Onone");
        }
        BuildProfile::Release => {
            cmd.args(["-O", "-whole-module-optimization"]);
        }
        BuildProfile::ReleaseSmall => {
            cmd.args(["-Osize", "-whole-module-optimization"]);
        }
    }
    for (src, _) in sources {
        cmd.arg(src);
    }
    for fw in &req.frameworks {
        cmd.args(["-framework", fw]);
    }
    cmd.arg("-o").arg(&out_bin);
    run_checked(&mut cmd, &format!("swiftc {}", arch.as_str()), req.verbose)?;
    let bytes = fs::read(&out_bin).map_err(|e| format!("failed to read Swift Mach-O: {e}"))?;
    let dsym = if req.emit_dsym {
        Some(bytes.clone())
    } else {
        None
    };
    Ok(SliceBuildOutput {
        arch,
        bytes,
        dsym_bytes: dsym,
        cache_hits: 0,
        cache_misses: 1,
    })
}

/// Pure-Rust Darwin linker trampoline invoked by `rustc -C linker=<self>` when
/// `OBUNTU_MAC_DARWIN_LD_MODE=1` is set in the environment.
pub fn maybe_run_darwin_ld_trampoline() -> ! {
    let lld_bin = env::var("OBUNTU_MAC_DARWIN_LD_BIN").unwrap_or_else(|_| "rust-lld".to_string());
    let flavor = env::var("OBUNTU_MAC_DARWIN_LD_FLAVOR").unwrap_or_else(|_| "rust-lld".to_string());
    let sdk = PathBuf::from(env::var("OBUNTU_MAC_DARWIN_LD_SDK").unwrap_or_default());
    let arch = env::var("OBUNTU_MAC_DARWIN_LD_ARCH").unwrap_or_else(|_| "arm64".to_string());
    let min_macos = env::var("OBUNTU_MAC_DARWIN_LD_MIN_MACOS").unwrap_or_else(|_| "14.0".to_string());
    let dead_strip = env::var("OBUNTU_MAC_DARWIN_LD_DEAD_STRIP").unwrap_or_default() == "1";
    let opt_release = env::var("OBUNTU_MAC_DARWIN_LD_OPT").unwrap_or_default() == "release";
    let cpu = env::var("OBUNTU_MAC_DARWIN_LD_CPU").unwrap_or_default();
    let extra_fws = env::var("OBUNTU_MAC_DARWIN_LD_FRAMEWORKS").unwrap_or_default();
    let extra_libs = env::var("OBUNTU_MAC_DARWIN_LD_LIBS").unwrap_or_default();
    let embed_paths: Vec<PathBuf> = env::var_os("OBUNTU_MAC_DARWIN_LD_EMBED")
        .map(|v| env::split_paths(&v).filter(|p| !p.as_os_str().is_empty()).collect())
        .unwrap_or_default();

    let mut cmd = Command::new(&lld_bin);
    if flavor == "rust-lld" {
        cmd.args(["-flavor", "darwin"]);
    }
    cmd.args([
        "-arch",
        &arch,
        "-platform_version",
        "macos",
        &min_macos,
        &min_macos,
        "-headerpad",
        "0x100",
    ]);
    if opt_release {
        cmd.args(["--icf=safe", "--deduplicate-strings"]);
        if !cpu.is_empty() {
            cmd.args(["-mcpu", &cpu]);
        }
    }
    if !embed_paths.is_empty() {
        cmd.args(["-rpath", "@executable_path/../Frameworks"]);
    }
    cmd.arg("-syslibroot").arg(&sdk);
    cmd.arg("-L").arg(sdk.join("usr").join("lib"));
    cmd.arg("-F")
        .arg(sdk.join("System").join("Library").join("Frameworks"));
    if dead_strip {
        cmd.arg("-dead_strip");
    }

    let raw_args: Vec<String> = env::args().skip(1).collect();
    let mut i = 0usize;
    let mut has_system = false;
    let mut has_objc = false;
    while i < raw_args.len() {
        let a = &raw_args[i];
        if a == "-arch" || a == "-target" {
            i += 2;
            continue;
        }
        if a == "-m64"
            || a == "-nodefaultlibs"
            || a.starts_with("-mmacosx-version-min")
            || a.starts_with("-mcpu=")
            || a.starts_with("-march=")
            || a == "-Wl,-dead_strip"
        {
            if a == "-Wl,-dead_strip" && !dead_strip {
                cmd.arg("-dead_strip");
            }
            i += 1;
            continue;
        }
        if let Some(wl) = a.strip_prefix("-Wl,") {
            for part in wl.split(',') {
                if !part.is_empty() && part != "-dead_strip" {
                    cmd.arg(part);
                }
            }
            i += 1;
            continue;
        }
        if a == "-lSystem" {
            has_system = true;
        }
        if a == "-lobjc" {
            has_objc = true;
        }
        if a == "-framework" && i + 1 < raw_args.len() {
            cmd.arg("-framework").arg(&raw_args[i + 1]);
            i += 2;
            continue;
        }
        cmd.arg(a);
        i += 1;
    }

    if !has_system {
        cmd.arg("-lSystem");
    }
    let fws: Vec<&str> = extra_fws
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if !fws.is_empty() && !has_objc {
        cmd.arg("-lobjc");
    }
    for fw in fws {
        cmd.args(["-framework", fw]);
    }
    for lib in extra_libs
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        cmd.arg(format!("-l{lib}"));
    }
    for dylib in &embed_paths {
        cmd.arg(dylib);
    }

    match cmd.status() {
        Ok(st) => std::process::exit(st.code().unwrap_or(1)),
        Err(e) => {
            eprintln!("obuntu-mac-build __darwin-ld failed to execute {lld_bin}: {e}");
            std::process::exit(1);
        }
    }
}

/// Check if the current process was spawned as the pure-Rust Darwin linker trampoline.
pub fn check_darwin_ld_trampoline() {
    if env::var_os("OBUNTU_MAC_DARWIN_LD_MODE").is_some() {
        maybe_run_darwin_ld_trampoline();
    }
}
