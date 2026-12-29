//! Cross-platform (Linux & Windows) native toolchain discovery for Apple-free macOS cross-builds.
//!
//! Discovers `clang`, `clang++`, `rust-lld` / `ld64.lld`, `rustc`, `swiftc`, `llvm-strip`, and
//! Rust Apple Darwin stdlib toolchains cleanly on both Unix and Windows hosts with zero shell deps.

use crate::lipo::MacArch;
use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone)]
pub struct HostToolchain {
    pub clang: Option<PathBuf>,
    pub clang_version: Option<String>,
    pub clangxx: Option<PathBuf>,
    pub lld: Option<PathBuf>,
    pub lld_is_rust_lld: bool,
    pub lld_version: Option<String>,
    pub rustc: Option<PathBuf>,
    pub rustc_version: Option<String>,
    pub rust_arm64_toolchain: Option<PathBuf>,
    pub rust_x86_64_toolchain: Option<PathBuf>,
    pub swiftc: Option<PathBuf>,
    pub swiftc_version: Option<String>,
    pub llvm_strip: Option<PathBuf>,
    pub llvm_nm: Option<PathBuf>,
}

fn exe_names(base: &str) -> Vec<String> {
    if cfg!(windows) {
        vec![format!("{base}.exe"), base.to_string()]
    } else {
        vec![base.to_string()]
    }
}

fn find_in_path(base: &str) -> Option<PathBuf> {
    let path_var = env::var_os("PATH")?;
    let names = exe_names(base);
    for dir in env::split_paths(&path_var) {
        for name in &names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn find_in_dirs(dirs: &[PathBuf], base: &str) -> Option<PathBuf> {
    let names = exe_names(base);
    for dir in dirs {
        for name in &names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn first_line_output(bin: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new(bin).args(args).output().ok()?;
    let text = if !out.stdout.is_empty() {
        String::from_utf8_lossy(&out.stdout)
    } else {
        String::from_utf8_lossy(&out.stderr)
    };
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(|s| s.to_string())
}

fn rustc_sysroot(rustc: &Path) -> Option<PathBuf> {
    let out = Command::new(rustc)
        .args(["--print", "sysroot"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(PathBuf::from(s))
    }
}

fn rustup_home() -> Option<PathBuf> {
    if let Ok(h) = env::var("RUSTUP_HOME") {
        let p = PathBuf::from(h);
        if p.is_dir() {
            return Some(p);
        }
    }
    let home = env::var_os("HOME").or_else(|| env::var_os("USERPROFILE"))?;
    let p = PathBuf::from(home).join(".rustup");
    if p.is_dir() {
        Some(p)
    } else {
        None
    }
}

fn host_triple_dir(sysroot: &Path) -> Option<PathBuf> {
    let rustlib = sysroot.join("lib").join("rustlib");
    let entries = std::fs::read_dir(&rustlib).ok()?;
    for entry in entries.flatten() {
        let bin_dir = entry.path().join("bin");
        if bin_dir.is_dir() {
            return Some(bin_dir);
        }
    }
    None
}

fn sysroot_has_target(sysroot: &Path, target: &str) -> bool {
    sysroot
        .join("lib")
        .join("rustlib")
        .join(target)
        .join("lib")
        .is_dir()
}

/// Zero-subprocess lookup of the default rustup toolchain directory via `settings.toml`.
fn fast_default_sysroot() -> Option<PathBuf> {
    let home = rustup_home()?;
    let settings = std::fs::read_to_string(home.join("settings.toml")).ok()?;
    for line in settings.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("default_toolchain") {
            if let Some((_, val)) = rest.split_once('=') {
                let name = val.trim().trim_matches('"').trim_matches('\'');
                let p = home.join("toolchains").join(name);
                if p.is_dir() {
                    return Some(p);
                }
            }
        }
    }
    None
}

fn find_rustc_for_target_fast(
    active_rustc: Option<&Path>,
    active_sysroot: Option<&Path>,
    target: &str,
) -> Option<PathBuf> {
    if let (Some(r), Some(sr)) = (active_rustc, active_sysroot) {
        if sysroot_has_target(sr, target) {
            return Some(r.to_path_buf());
        }
    }
    // Scan installed rustup toolchains (Linux & Windows) with zero subprocesses!
    let home = rustup_home()?;
    let tc_dir = home.join("toolchains");
    let mut toolchains: Vec<PathBuf> = std::fs::read_dir(tc_dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    toolchains.sort();
    toolchains.reverse();
    for tc in toolchains {
        if sysroot_has_target(&tc, target) {
            for name in exe_names("rustc") {
                let bin = tc.join("bin").join(name);
                if bin.is_file() {
                    return Some(bin);
                }
            }
        }
    }
    None
}

impl HostToolchain {
    /// Fast toolchain discovery for `build`: resolves paths without spawning unnecessary `--version` subprocesses.
    pub fn discover_fast() -> Self {
        Self::discover_inner(false)
    }

    /// Full toolchain discovery for `probe`: resolves paths and queries all tool versions in parallel.
    pub fn discover() -> Self {
        Self::discover_inner(true)
    }

    fn discover_inner(probe_versions: bool) -> Self {
        let extra_llvm_dirs = platform_llvm_dirs();

        let clang = env::var_os("OBUNTU_MAC_CLANG")
            .map(PathBuf::from)
            .filter(|p| p.is_file())
            .or_else(|| find_in_path("clang"))
            .or_else(|| find_in_dirs(&extra_llvm_dirs, "clang"));

        let clangxx = env::var_os("OBUNTU_MAC_CLANGXX")
            .map(PathBuf::from)
            .filter(|p| p.is_file())
            .or_else(|| find_in_path("clang++"))
            .or_else(|| find_in_dirs(&extra_llvm_dirs, "clang++"))
            .or_else(|| {
                clang.as_ref().and_then(|c| {
                    let parent = c.parent()?;
                    find_in_dirs(&[parent.to_path_buf()], "clang++")
                })
            });

        let rustc = env::var_os("OBUNTU_MAC_RUSTC")
            .map(PathBuf::from)
            .filter(|p| p.is_file())
            .or_else(|| find_in_path("rustc"));

        // Fast sysroot lookup: check rustup's default toolchain directory directly before spawning `rustc --print sysroot`.
        let rust_sysroot = fast_default_sysroot()
            .or_else(|| rustc.as_deref().and_then(rustc_sysroot));
        let rust_bin_dir = rust_sysroot.as_deref().and_then(host_triple_dir);

        // Locate ld64.lld or rust-lld (checking env override, rust sysroot, PATH, and LLVM dirs).
        let mut lld: Option<PathBuf> = None;
        let mut lld_is_rust_lld = false;

        if let Some(p) = env::var_os("OBUNTU_MAC_LD64")
            .map(PathBuf::from)
            .filter(|p| p.is_file())
        {
            lld_is_rust_lld = p
                .file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.eq_ignore_ascii_case("rust-lld"));
            lld = Some(p);
        }
        if lld.is_none() {
            if let Some(p) = find_in_path("ld64.lld")
                .or_else(|| find_in_dirs(&extra_llvm_dirs, "ld64.lld"))
            {
                lld = Some(p);
            }
        }
        if lld.is_none() {
            if let Some(ref bdir) = rust_bin_dir {
                if let Some(p) = find_in_dirs(&[bdir.clone()], "rust-lld") {
                    lld = Some(p);
                    lld_is_rust_lld = true;
                } else if let Some(p) = find_in_dirs(&[bdir.join("gcc-ld")], "ld64.lld") {
                    lld = Some(p);
                }
            }
        }
        if lld.is_none() {
            if let Some(p) = find_in_path("lld") {
                lld = Some(p);
                lld_is_rust_lld = true;
            }
        }

        let rust_arm64_toolchain =
            find_rustc_for_target_fast(rustc.as_deref(), rust_sysroot.as_deref(), MacArch::Arm64.rust_triple());
        let rust_x86_64_toolchain =
            find_rustc_for_target_fast(rustc.as_deref(), rust_sysroot.as_deref(), MacArch::X86_64.rust_triple());

        let swiftc = env::var_os("OBUNTU_MAC_SWIFTC")
            .map(PathBuf::from)
            .filter(|p| p.is_file())
            .or_else(|| find_in_path("swiftc"));

        let mut tool_dirs = extra_llvm_dirs;
        if let Some(bdir) = rust_bin_dir {
            tool_dirs.insert(0, bdir);
        }
        let llvm_strip = find_in_path("llvm-strip").or_else(|| find_in_dirs(&tool_dirs, "llvm-strip"));
        let llvm_nm = find_in_path("llvm-nm").or_else(|| find_in_dirs(&tool_dirs, "llvm-nm"));

        let (clang_version, lld_version, rustc_version, swiftc_version) = if probe_versions {
            std::thread::scope(|s| {
                let h_c = s.spawn(|| clang.as_deref().and_then(|c| first_line_output(c, &["--version"])));
                let h_l = s.spawn(|| {
                    lld.as_deref().and_then(|l| {
                        if lld_is_rust_lld {
                            first_line_output(l, &["-flavor", "darwin", "--version"])
                        } else {
                            first_line_output(l, &["--version"])
                        }
                    })
                });
                let h_r = s.spawn(|| rustc.as_deref().and_then(|r| first_line_output(r, &["--version"])));
                let h_s = s.spawn(|| swiftc.as_deref().and_then(|w| first_line_output(w, &["--version"])));
                (
                    h_c.join().unwrap(),
                    h_l.join().unwrap(),
                    h_r.join().unwrap(),
                    h_s.join().unwrap(),
                )
            })
        } else {
            (None, None, None, None)
        };

        Self {
            clang,
            clang_version,
            clangxx,
            lld,
            lld_is_rust_lld,
            lld_version,
            rustc,
            rustc_version,
            rust_arm64_toolchain,
            rust_x86_64_toolchain,
            swiftc,
            swiftc_version,
            llvm_strip,
            llvm_nm,
        }
    }

    /// Return the `rustc` binary capable of building for `arch`.
    pub fn rustc_for_arch(&self, arch: MacArch) -> Option<&Path> {
        match arch {
            MacArch::Arm64 => self.rust_arm64_toolchain.as_deref(),
            MacArch::X86_64 => self.rust_x86_64_toolchain.as_deref(),
        }
    }

    /// Create a `Command` configured to invoke the Darwin Mach-O linker (`ld64.lld`).
    pub fn darwin_linker_command(&self) -> Result<Command, String> {
        let lld = self.lld.as_ref().ok_or_else(|| {
            "Mach-O linker (ld64.lld / rust-lld) not found; install LLVM lld or a Rust toolchain"
                .to_string()
        })?;
        let mut cmd = Command::new(lld);
        if self.lld_is_rust_lld {
            cmd.args(["-flavor", "darwin"]);
        }
        Ok(cmd)
    }

    /// Format a human-readable summary of host cross-build capabilities.
    pub fn report(&self) -> String {
        let fmt_opt = |p: &Option<PathBuf>, v: &Option<String>| -> String {
            match (p, v) {
                (Some(path), Some(ver)) => format!("{} ({ver})", path.display()),
                (Some(path), None) => path.display().to_string(),
                (None, _) => "not found".to_string(),
            }
        };
        format!(
            "=== Obuntu Apple-Free macOS Cross-Build Toolchain ({} / {}) ===\n\
             clang:           {}\n\
             clang++:         {}\n\
             ld64.lld:        {}\n\
             rustc:           {}\n\
               arm64 target:  {}\n\
               x86_64 target: {}\n\
             swiftc:          {}\n\
             llvm-strip:      {}\n\
             llvm-nm:         {}\n\
             fat lipo:        built-in pure Rust (FAT_MAGIC / FAT_MAGIC_64)\n\
             codesign:        built-in pure Rust (SHA-256 LC_CODE_SIGNATURE v0x20500, CS_RUNTIME, DER entitlements, CMS/RFC3161)",
            env::consts::OS,
            env::consts::ARCH,
            fmt_opt(&self.clang, &self.clang_version),
            fmt_opt(&self.clangxx, &None),
            fmt_opt(&self.lld, &self.lld_version),
            fmt_opt(&self.rustc, &self.rustc_version),
            self.rust_arm64_toolchain
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "missing (run: rustup target add aarch64-apple-darwin)".into()),
            self.rust_x86_64_toolchain
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "missing (run: rustup target add x86_64-apple-darwin)".into()),
            fmt_opt(&self.swiftc, &self.swiftc_version),
            fmt_opt(&self.llvm_strip, &None),
            fmt_opt(&self.llvm_nm, &None),
        )
    }
}

/// Locate `openssl` / `openssl.exe` on Linux or Windows (including Git for Windows & OpenSSL-Win64).
pub fn find_openssl_bin() -> PathBuf {
    if let Some(p) = env::var_os("OBUNTU_MAC_OPENSSL")
        .map(PathBuf::from)
        .filter(|p| p.is_file())
    {
        return p;
    }
    if let Some(p) = find_in_path("openssl") {
        return p;
    }
    if cfg!(windows) {
        let mut win_dirs = vec![
            PathBuf::from(r"C:\Program Files\Git\usr\bin"),
            PathBuf::from(r"C:\Program Files\Git\mingw64\bin"),
            PathBuf::from(r"C:\Program Files\OpenSSL-Win64\bin"),
        ];
        if let Ok(pf) = env::var("ProgramFiles") {
            win_dirs.push(PathBuf::from(&pf).join("Git").join("usr").join("bin"));
            win_dirs.push(PathBuf::from(&pf).join("OpenSSL-Win64").join("bin"));
        }
        if let Some(p) = find_in_dirs(&win_dirs, "openssl") {
            return p;
        }
        return PathBuf::from("openssl.exe");
    }
    PathBuf::from("openssl")
}

fn platform_llvm_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if cfg!(windows) {
        if let Ok(pf) = env::var("ProgramFiles") {
            dirs.push(PathBuf::from(&pf).join("LLVM").join("bin"));
        }
        if let Ok(pf86) = env::var("ProgramFiles(x86)") {
            dirs.push(PathBuf::from(&pf86).join("LLVM").join("bin"));
        }
        dirs.push(PathBuf::from(r"C:\Program Files\LLVM\bin"));
    } else {
        for ver in (16..=24).rev() {
            let p = PathBuf::from(format!("/usr/lib/llvm-{ver}/bin"));
            if p.is_dir() {
                dirs.push(p);
            }
        }
        dirs.push(PathBuf::from("/usr/local/bin"));
        dirs.push(PathBuf::from("/usr/bin"));
    }
    dirs
}
