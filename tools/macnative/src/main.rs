//! obuntu-mac: Obuntu's own native macOS app layer (no third-party code).
//!
//!   obuntu-mac extract <file.pkg|file.dmg> <outdir>
//!   obuntu-mac inspect <dir|binary>
//!   obuntu-mac run <mach-o binary> [args...]

mod archive;
mod bzip2;
mod desktop;
mod frameworks;
mod inflate;
mod libsystem;
mod loader;
mod macho;
mod rosetta;
mod telemetry;
mod trace;
mod unwind_mac;
mod wx;
mod xnu_syscall;
mod xz;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

fn walk(root: &Path, out: &mut Vec<PathBuf>) {
    if let Ok(rd) = fs::read_dir(root) {
        for e in rd.flatten() {
            let p = e.path();
            match fs::symlink_metadata(&p) {
                Ok(m) if m.is_dir() => walk(&p, out),
                Ok(m) if m.is_file() => out.push(p),
                _ => {}
            }
        }
    }
}

fn inspect(root: &Path) -> Result<(), String> {
    let mut files = Vec::new();
    if root.is_file() {
        files.push(root.to_path_buf());
    } else {
        walk(root, &mut files);
    }
    let mut archs: BTreeMap<String, usize> = BTreeMap::new();
    let mut minos: BTreeMap<String, usize> = BTreeMap::new();
    let mut apple: BTreeMap<String, usize> = BTreeMap::new();
    let mut mains = Vec::new();
    let mut syms: std::collections::BTreeSet<String> = Default::default();
    let mut nbin = 0;
    let mut x86_only = 0;
    let mut arm_only = 0;
    for f in &files {
        let Ok(d) = fs::read(f) else { continue };
        let sl = macho::slices(&d);
        if sl.is_empty() {
            continue;
        }
        nbin += 1;
        let cpus: Vec<u32> = sl.iter().map(|s| s.0).collect();
        if !cpus.contains(&macho::CPU_X86_64) {
            arm_only += 1;
        }
        if !cpus.contains(&macho::CPU_ARM64) {
            x86_only += 1;
        }
        for &(cpu, ..) in &sl {
            *archs.entry(macho::cpu_name(cpu).into()).or_default() += 1;
        }
        let pick = sl.iter().find(|s| s.0 == macho::CPU_X86_64).or(sl.first()).unwrap();
        let Ok(m) = macho::parse(&d[pick.1..pick.1 + pick.2]) else { continue };
        if let Some(v) = &m.min_macos {
            *minos.entry(v.clone()).or_default() += 1;
        }
        for l in &m.dylibs {
            if l.starts_with("/System/") || l.starts_with("/usr/lib/") {
                *apple.entry(l.clone()).or_default() += 1;
            }
        }
        let sd = &d[pick.1..pick.1 + pick.2];
        if m.dylibs.iter().any(|l| l.starts_with("/System/") || l.starts_with("/usr/lib/")) {
            syms.extend(macho::imports(sd, &m));
        }
        let rel = f.strip_prefix(root).unwrap_or(f).display().to_string();
        if m.filetype == 2 && rel.contains("/Contents/MacOS/") {
            mains.push(rel);
        }
    }
    println!("Mac binaries: {nbin} (x86_64-capable: {}, arm64-only: {arm_only}, x86_64-only: {x86_only})", nbin - arm_only);
    println!("Architectures: {archs:?}");
    println!("Minimum macOS: {minos:?}");
    println!("App executables:");
    for m in &mains {
        println!("  {m}");
    }
    let classes = syms.iter().filter(|s| s.starts_with("_OBJC_CLASS_$_")).count();
    println!("Imported symbols (distinct): {} functions/data + {} Objective-C classes", syms.len() - classes, classes);
    if std::env::var_os("OBUNTU_MAC_SYMS").is_some() {
        for s in &syms {
            println!("SYM {s}");
        }
    }
    println!("Apple system libraries needed ({}):", apple.len());
    for (l, n) in &apple {
        let short = l.rsplit('/').next().unwrap_or(l);
        println!("  {n:4}  {short:40} {l}");
    }
    Ok(())
}

/// Authoritative symbol + ObjC-class audit using obuntu-mac's own live resolvers across
/// every Mach-O binary under `root`. Excludes symbols exported by sibling bundle dylibs.
fn audit(root: &Path) -> Result<(), String> {
    let _ = frameworks::resolve("");
    let show_all = std::env::var_os("OBUNTU_MAC_AUDIT_ALL").is_some();
    let mut files = Vec::new();
    if root.is_file() {
        files.push(root.to_path_buf());
    } else {
        walk(root, &mut files);
    }
    let mut exported: std::collections::HashSet<String> = Default::default();
    let mut imports_by_sym: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut nbin = 0usize;
    for f in &files {
        let Ok(d) = fs::read(f) else { continue };
        let sl = macho::slices(&d);
        if sl.is_empty() { continue; }
        let pick = sl.iter().find(|s| s.0 == macho::CPU_X86_64).or(sl.first()).unwrap();
        let sd = &d[pick.1..pick.1 + pick.2];
        let Ok(m) = macho::parse(sd) else { continue };
        nbin += 1;
        for name in macho::defined_symbols(sd, &m) {
            exported.insert(name);
        }
        let short = f.file_name().and_then(|s| s.to_str()).unwrap_or("?").to_string();
        for sym in macho::imports(sd, &m) {
            imports_by_sym.entry(sym).or_default().push(short.clone());
        }
    }
    let mut miss_c = Vec::new();
    let mut miss_objc = Vec::new();
    let mut miss_swift = Vec::new();
    let mut miss_cpp = Vec::new();
    for (sym, mut bins) in imports_by_sym {
        if exported.contains(&sym) {
            continue;
        }
        bins.sort();
        bins.dedup();
        if let Some(cls) = sym.strip_prefix("_OBJC_CLASS_$_").or_else(|| sym.strip_prefix("_OBJC_METACLASS_$_")) {
            if frameworks::objc::class_by_name(cls) == 0 {
                miss_objc.push((sym, bins));
            }
            continue;
        }
        if sym.starts_with("_OBJC_IVAR_$_") || sym.starts_with("_OBJC_EHTYPE_$_") {
            continue;
        }
        let mut dummy = Vec::new();
        let addr = libsystem::resolve(&sym, false, &mut dummy);
        if addr == 0 || !dummy.is_empty() {
            if sym.starts_with("_$s") || sym.starts_with("_$S") || sym.starts_with("__swift_") {
                miss_swift.push((sym, bins));
            } else if sym.starts_with("__Z") || sym.starts_with("__T") {
                miss_cpp.push((sym, bins));
            } else {
                miss_c.push((sym, bins));
            }
        }
    }
    println!("Audited {nbin} Mach-O binaries under {}", root.display());
    println!("Missing non-Swift C/Apple symbols: {}", miss_c.len());
    for (s, b) in &miss_c {
        println!("  C     {s:60} ({})", b.iter().take(3).cloned().collect::<Vec<_>>().join(", "));
    }
    println!("Missing ObjC classes: {}", miss_objc.len());
    for (s, b) in &miss_objc {
        println!("  OBJC  {s:60} ({})", b.iter().take(3).cloned().collect::<Vec<_>>().join(", "));
    }
    println!("Missing C++ symbols: {}", miss_cpp.len());
    for (s, b) in miss_cpp.iter().take(if show_all { usize::MAX } else { 50 }) {
        println!("  CPP   {s:60} ({})", b.iter().take(3).cloned().collect::<Vec<_>>().join(", "));
    }
    let mut swift_mods: BTreeMap<String, usize> = BTreeMap::new();
    for (s, _) in &miss_swift {
        let rest = s.strip_prefix("_$s").or_else(|| s.strip_prefix("_$S")).unwrap_or(s);
        let mod_name = if let Some(digits_end) = rest.find(|c: char| !c.is_ascii_digit()) {
            if digits_end > 0 {
                let n: usize = rest[..digits_end].parse().unwrap_or(0);
                rest.get(digits_end..digits_end + n).unwrap_or("?").to_string()
            } else if rest.starts_with('s') {
                "Swift".to_string()
            } else if rest.starts_with("Sc") {
                "_Concurrency".to_string()
            } else if rest.starts_with("So") {
                "ObjC-Bridge".to_string()
            } else {
                rest.chars().take(12).collect()
            }
        } else {
            s.chars().take(16).collect()
        };
        *swift_mods.entry(mod_name).or_insert(0) += 1;
    }
    println!("Missing Swift symbols: {}", miss_swift.len());
    if !swift_mods.is_empty() {
        let mut sorted: Vec<_> = swift_mods.into_iter().collect();
        sorted.sort_by(|a, b| b.1.cmp(&a.1));
        for (m, n) in sorted.iter().take(25) {
            println!("  SWIFT_MOD  {n:5}  {m}");
        }
    }
    for (s, b) in miss_swift.iter().take(if show_all { usize::MAX } else { 40 }) {
        println!("  SWIFT {s:60} ({})", b.iter().take(3).cloned().collect::<Vec<_>>().join(", "));
    }
    Ok(())
}

/// Info.plist of a `.app` bundle (`X.app/Contents/Info.plist`).
fn bundle_plist(app: &Path) -> Result<Vec<u8>, String> {
    fs::read(app.join("Contents/Info.plist")).map_err(|e| format!("{}: not a Mac app bundle ({e})", app.display()))
}

fn bundle_value(app: &Path, key: &str) -> Result<Option<String>, String> {
    Ok(frameworks::corefoundation::cf::plist_top_string(&bundle_plist(app)?, key))
}

/// The main executable of `X.app`, from CFBundleExecutable (falls back to the bundle name).
fn bundle_executable(app: &Path) -> Result<PathBuf, String> {
    let name = bundle_value(app, "CFBundleExecutable")?
        .unwrap_or_else(|| app.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default());
    let exe = app.join("Contents/MacOS").join(name);
    if exe.is_file() { Ok(exe) } else { Err(format!("{}: main executable missing", exe.display())) }
}

/// `key=value` lines describing a bundle, for Obuntu's installer scripts.
fn bundle_info(app: &Path) -> Result<(), String> {
    let exe = bundle_executable(app)?;
    let get = |k: &str| bundle_value(app, k).ok().flatten().unwrap_or_default();
    let name = [get("CFBundleDisplayName"), get("CFBundleName")].into_iter().find(|s| !s.is_empty())
        .unwrap_or_else(|| app.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default());
    let mut icon = get("CFBundleIconFile");
    if !icon.is_empty() && !icon.ends_with(".icns") { icon.push_str(".icns"); }
    println!("name={name}");
    println!("bundle_id={}", get("CFBundleIdentifier"));
    println!("version={}", get("CFBundleShortVersionString"));
    println!("executable={}", exe.display());
    println!("min_macos={}", get("LSMinimumSystemVersion"));
    if !icon.is_empty() { println!("icon={}", app.join("Contents/Resources").join(icon).display()); }
    Ok(())
}

/// Write the largest PNG image inside an Apple `.icns` file to `out`.
fn icns_to_png(src: &Path, out: &Path) -> Result<(), String> {
    let d = fs::read(src).map_err(|e| format!("{}: {e}", src.display()))?;
    if d.get(..4) != Some(b"icns") { return Err(format!("{}: not an .icns file", src.display())); }
    let (mut off, mut best): (usize, &[u8]) = (8, &[]);
    while off + 8 <= d.len() {
        let len = u32::from_be_bytes([d[off + 4], d[off + 5], d[off + 6], d[off + 7]]) as usize;
        if len < 8 || off + len > d.len() { break; }
        let body = &d[off + 8..off + len];
        if body.starts_with(b"\x89PNG") && body.len() > best.len() { best = body; }
        off += len;
    }
    if best.is_empty() { return Err(format!("{}: no PNG image inside", src.display())); }
    fs::write(out, best).map_err(|e| format!("{}: {e}", out.display()))
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let r = match a.get(1).map(String::as_str) {
        Some("extract") if a.len() >= 4 => {
            let (src, out) = (Path::new(&a[2]), Path::new(&a[3]));
            let magic = fs::read(src).map(|d| d.get(..4).map(|m| m.to_vec()).unwrap_or_default()).unwrap_or_default();
            if magic == b"xar!" {
                archive::pkg_extract(src, out).map(|n| println!("pkg: {n} entries -> {}", out.display()))
            } else if magic == b"PK\x03\x04" {
                archive::zip_extract(src, out).map(|n| println!("zip: {n} entries -> {}", out.display()))
            } else {
                archive::dmg_extract(src, out).map(|s| println!("dmg: {s} -> {}", out.display()))
            }
        }
        Some("inspect") if a.len() >= 3 => inspect(Path::new(&a[2])),
        Some("audit") if a.len() >= 3 => audit(Path::new(&a[2])),
        Some("bootstrapd") => frameworks::ipc::serve(),
        Some("diag") => telemetry::cli(&a[2..]),
        Some("bundle-info") if a.len() >= 3 => bundle_info(Path::new(&a[2])),
        Some("icon") if a.len() >= 4 => icns_to_png(Path::new(&a[2]), Path::new(&a[3])),
        Some("open") if a.len() >= 3 => bundle_executable(Path::new(&a[2])).and_then(|exe| {
            loader::run(&exe.to_string_lossy(), &a[3..]).map(|rc| {
                extern "C" {
                    fn exit(c: i32) -> !;
                }
                unsafe { exit(rc) }
            })
        }),
        Some("run") if a.len() >= 3 => loader::run(&a[2], &a[3..]).map(|rc| {
            extern "C" {
                fn exit(c: i32) -> !;
            }
            unsafe { exit(rc) } // flushes the Mac program's stdio buffers
        }),
        _ => Err("usage: obuntu-mac extract <pkg|dmg> <outdir> | inspect <path> | open <App.app> [args] | run <binary> [args] | bundle-info <App.app> | icon <file.icns> <out.png> | bootstrapd | diag <ps|watch|events|inspect|views|trace>".into()),
    };
    if let Err(e) = r {
        eprintln!("obuntu-mac: {e}");
        std::process::exit(1);
    }
}
