//! Comprehensive static ABI & ARM64 instruction coverage auditor for `.app` bundles.

use obuntu_macho::assets::inspect_app_bundle;
use obuntu_macho::fat::{select_slice, ArchPreference};
use obuntu_macho::fixups::analyze_fixups;
use obuntu_macho::{Arch, MachOImage};
use obuntu_mac_runtime::abi_host;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

fn classify_symbol(sym: &str) -> &'static str {
    if sym.starts_with("_OBJC_CLASS_$_") || sym.starts_with("_OBJC_METACLASS_$_") || sym.starts_with("_OBJC_IVAR_$_") || sym.starts_with("_OBJC_EHTYPE_$_") {
        "ObjC-Class"
    } else if sym.starts_with("_$s") || sym.starts_with("_$S") || sym.starts_with("_swift_") || sym.starts_with("__swift_") {
        "Swift/SwiftUI"
    } else if sym.starts_with("__Z") || sym.starts_with("___cxa_") || sym.starts_with("___gxx_") {
        "C++/libc++"
    } else if sym.starts_with("_CF") || sym.starts_with("_kCF") {
        "CoreFoundation"
    } else if sym.starts_with("_CG") || sym.starts_with("_CT") || sym.starts_with("_CA") || sym.starts_with("_CV") || sym.starts_with("_kCG") || sym.starts_with("_kCT") || sym.starts_with("_kCA") || sym.starts_with("_kCV") || sym.starts_with("_IOSurface") {
        "Graphics/CG/CT/CA"
    } else if sym.starts_with("_MTL") || sym.starts_with("_CGL") || sym.starts_with("_gl") {
        "Metal/OpenGL"
    } else if sym.starts_with("_NS") || sym.starts_with("_objc_") || sym.starts_with("_class_") || sym.starts_with("_method_") || sym.starts_with("_object_") || sym.starts_with("_protocol_") || sym.starts_with("_sel_") {
        "Foundation/AppKit/ObjC"
    } else if sym.starts_with("_Audio") || sym.starts_with("_AV") || sym.starts_with("_CM") || sym.starts_with("_VT") || sym.starts_with("_MT") || sym.starts_with("_MIDI") || sym.starts_with("_MP") || sym.starts_with("_kCM") || sym.starts_with("_kVT") {
        "Audio/Video/Media"
    } else if sym.starts_with("_Sec") || sym.starts_with("_kSec") || sym.starts_with("_CC") || sym.starts_with("_SSL") || sym.starts_with("_Authorization") {
        "Security/Crypto"
    } else if sym.starts_with("_IO") || sym.starts_with("_kIO") || sym.starts_with("_SC") || sym.starts_with("_kSC") || sym.starts_with("_LS") || sym.starts_with("_kLS") || sym.starts_with("_SM") || sym.starts_with("_AX") || sym.starts_with("_MD") || sym.starts_with("_OD") || sym.starts_with("_UT") || sym.starts_with("_kUT") {
        "IOKit/SysCfg/LS/AX"
    } else if sym.starts_with("_mach_") || sym.starts_with("_vm_") || sym.starts_with("_task_") || sym.starts_with("_thread_") || sym.starts_with("_host_") || sym.starts_with("_bootstrap_") || sym.starts_with("_dispatch_") || sym.starts_with("_os_") || sym.starts_with("_pthread_") || sym.starts_with("_proc_") || sym.starts_with("_sandbox_") || sym.starts_with("_xpc_") || sym.starts_with("_nw_") || sym.starts_with("_notify_") {
        "Darwin/Mach/GCD"
    } else {
        "POSIX/LibSystem/Other"
    }
}

/// Every Mach-O file below a folder that is not known yet.
fn add_programs_in(folder: &Path, known: &mut Vec<PathBuf>) {
    for e in fs::read_dir(folder).into_iter().flatten().flatten() {
        let p = e.path();
        // Links lead to what is there under its own name.
        let Ok(kind) = e.file_type() else { continue };
        if kind.is_dir() {
            add_programs_in(&p, known);
        } else if kind.is_file() && !known.contains(&p) {
            let mut head = [0u8; 4];
            let read = fs::File::open(&p).and_then(|mut f| std::io::Read::read_exact(&mut f, &mut head));
            if read.is_ok() && matches!(u32::from_le_bytes(head), 0xfeed_facf | 0xbeba_feca) && !known.iter().any(|k| fs::canonicalize(k).ok() == fs::canonicalize(&p).ok()) {
                known.push(p);
            }
        }
    }
}
fn collect_macho_paths(app_path: &Path) -> Result<(String, Vec<PathBuf>), String> {
    if app_path.is_dir() && app_path.extension().and_then(|e| e.to_str()) == Some("app") {
        let insp = inspect_app_bundle(app_path).map_err(|e| e.to_string())?;
        let mut paths = vec![insp.main_executable];
        for fw in insp.frameworks_and_dylibs {
            if fw.full_path.is_file() && !paths.contains(&fw.full_path) {
                paths.push(fw.full_path);
            }
        }
        // Plug-ins and helpers are programs of the app's too.
        add_programs_in(app_path, &mut paths);
        Ok((insp.bundle_name, paths))
    } else {
        Ok((
            app_path.file_name().and_then(|n| n.to_str()).unwrap_or("binary").to_owned(),
            vec![app_path.to_path_buf()],
        ))
    }
}

pub fn cmd_audit(args: &[String]) -> Result<(), String> {
    let mut pref = ArchPreference::Auto;
    let mut top_n: usize = 25;
    let mut messages = false;
    let mut targets: Vec<PathBuf> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--arch" if i + 1 < args.len() => {
                pref = super::parse_arch(&args[i + 1]);
                i += 2;
            }
            "--messages" => {
                messages = true;
                i += 1;
            }
            "--top" if i + 1 < args.len() => {
                top_n = args[i + 1].parse().unwrap_or(25);
                i += 2;
            }
            p => {
                targets.push(PathBuf::from(p));
                i += 1;
            }
        }
    }
    if targets.is_empty() {
        return Err("audit requires one or more <app-or-macho> paths".into());
    }

    if messages {
        let all: Vec<_> = targets.iter().map(|t| collect_macho_paths(t)).collect::<Result<_, _>>()?;
        abi_host::resolve_symbol("_NSLog"); // has every class made
        crate::messages::report(&all, pref);
        return Ok(());
    }

    let mut guesses: BTreeMap<String, usize> = BTreeMap::new();
    let mut global_by_cat: BTreeMap<&'static str, HashMap<String, usize>> = BTreeMap::new();

    for target in &targets {
        let (app_name, paths) = collect_macho_paths(target)?;
        let mut bundle_exports: HashSet<String> = HashSet::new();
        let mut parsed_images: Vec<(String, Vec<String>, Option<(usize, usize)>)> = Vec::new();

        for p in &paths {
            let Ok(raw) = fs::read(p) else { continue; };
            let Ok(sel) = select_slice(&raw, pref) else { continue; };
            let slice = &raw[sel.offset..sel.offset + sel.size];
            let Ok(img) = MachOImage::parse(slice) else { continue; };
            for exp in obuntu_macho::exports::parse_exports(&img, slice) {
                if !exp.name.is_empty() {
                    bundle_exports.insert(exp.name);
                }
            }
            let Ok(fix) = analyze_fixups(&img, slice) else { continue; };
            abi_host::note_called(fix.stubs.iter().map(|s| s.symbol.as_str()));
            let mut syms: Vec<String> = Vec::new();
            let mut seen: HashSet<String> = HashSet::new();
            for b in &fix.binds {
                if seen.insert(b.symbol.clone()) {
                    syms.push(b.symbol.clone());
                }
            }
            let arm64_cov = if img.arch == Arch::Arm64 {
                if let Some(sec) = img.section("__TEXT", "__text") {
                    let start = sec.offset as usize;
                    let end = start.saturating_add(sec.size as usize).min(slice.len());
                    let text = &slice[start..end];
                    let total = text.len() / 4;
                    let unk = obuntu_aot_arm64::a64_decode::summarize_unknown_opcodes(text);
                    let unk_cnt: usize = unk.iter().map(|&(_, c)| c).sum();
                    Some((total.saturating_sub(unk_cnt), total))
                } else {
                    None
                }
            } else {
                None
            };
            let label = p.file_name().and_then(|s| s.to_str()).unwrap_or("?").to_owned();
            parsed_images.push((label, syms, arm64_cov));
        }

        let mut unique_imports: HashSet<String> = HashSet::new();
        let mut resolved_sys = 0usize;
        let mut resolved_bundle = 0usize;
        let mut unresolved_sys: Vec<String> = Vec::new();
        let mut cat_counts: BTreeMap<&'static str, usize> = BTreeMap::new();
        let mut arm_dec = 0usize;
        let mut arm_tot = 0usize;

        for (_, syms, cov) in &parsed_images {
            if let Some((d, t)) = cov {
                arm_dec += *d;
                arm_tot += *t;
            }
            for sym in syms {
                if !unique_imports.insert(sym.clone()) {
                    continue;
                }
                if bundle_exports.contains(sym) {
                    resolved_bundle += 1;
                } else if abi_host::resolve_symbol(sym).is_some() {
                    resolved_sys += 1;
                    if abi_host::is_guessed(sym) {
                        *guesses.entry(sym.clone()).or_insert(0) += 1;
                    }
                } else {
                    unresolved_sys.push(sym.clone());
                    let cat = classify_symbol(sym);
                    *cat_counts.entry(cat).or_insert(0) += 1;
                    *global_by_cat.entry(cat).or_default().entry(sym.clone()).or_insert(0) += 1;
                }
            }
        }

        let sys_total = resolved_sys + unresolved_sys.len();
        let sys_pct = if sys_total == 0 { 100.0 } else { (resolved_sys as f64) * 100.0 / (sys_total as f64) };
        println!(
            "=== {app_name} ({} images) | unique imports={} (bundle={}, sys={resolved_sys}/{sys_total} = {sys_pct:.1}% resolved, missing={}) ===",
            parsed_images.len(),
            unique_imports.len(),
            resolved_bundle,
            unresolved_sys.len()
        );
        if arm_tot > 0 {
            println!(
                "  ARM64 decode: {arm_dec}/{arm_tot} ({:.2}%)",
                (arm_dec as f64) * 100.0 / (arm_tot as f64)
            );
        }
        for (cat, cnt) in &cat_counts {
            println!("  {cat:<24} missing={cnt}");
        }
    }

    if !guesses.is_empty() {
        println!("\n=== CONSTANTS KNOWN ONLY BY NAME: {} (each stands for its own name) ===", guesses.len());
        for (sym, cnt) in guesses.iter().take(top_n) {
            println!("  {cnt}x  {sym}");
        }
    }
    println!("\n=== TOP MISSING SYSTEM SYMBOLS BY CATEGORY (ACROSS ALL TARGETS) ===");
    for (cat, map) in &global_by_cat {
        let mut items: Vec<(&String, &usize)> = map.iter().collect();
        items.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
        println!("\n[{cat}] ({} unique missing):", items.len());
        for (sym, cnt) in items.into_iter().take(top_n) {
            println!("  {cnt}x  {sym}");
        }
    }
    Ok(())
}
