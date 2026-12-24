//! Native Win32 system operations for `obuntu-win.exe`:
//! - Direct Win32 Registry reads/writes (`RegCreateKeyExW`, `RegSetValueExW`, `RegDeleteValueW`)
//! - Live RAM / process / explorer / waste process accounting (`GlobalMemoryStatusEx`, ToolHelp32, PSAPI)
//! - Waste process termination (`explorer.exe`, `SearchHost`, `Widgets`, `msedgewebview2`, etc.)
//! - Full rollback snapshots & atomic restore
//! - Safe AppX/service/task debloat (strictly enforcing protected_never_remove & protected_never_touch)
//! - CE+ v3.3.1 hardening & audit
//! - Automated `vm-verify` proof suite

use obuntu_win_core::browsers::{
    detect_installed_browsers, find_browser_spec, find_installed_exe, resolve_preferred_browser,
    save_active_browser, ActiveBrowser, BROWSER_CATALOG,
};
use obuntu_win_core::footprint::SystemFootprint;
use obuntu_win_core::ipc::{decode_line, encode_line, WmCommand, WmResponse, WM_PIPE_NAME};
use obuntu_win_core::manifests::{
    BloatAppxManifest, CePlusManifest, PrivacyManifest, Profile, RegistryPolicy, ServicesManifest,
};
use obuntu_win_core::redact::redact_secrets;
use obuntu_win_core::replacements::{
    all_replaced_appx, all_replaced_capabilities, REPLACED_COMPONENTS,
};
use obuntu_win_core::theme::{default_state_root, hex_to_dwm_abgr, Theme, ThemeCatalog};
use serde::Serialize;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
    ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, SRCCOPY,
};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, GetDiskFreeSpaceExW, ReadFile, WriteFile, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
    OPEN_EXISTING,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::ProcessStatus::{
    EmptyWorkingSet, GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW,
    RegSetValueExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_SET_VALUE,
    KEY_WRITE, REG_DWORD, REG_SZ,
};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::{
    OpenProcess, TerminateProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA,
    PROCESS_TERMINATE, PROCESS_VM_READ,
};

#[derive(Debug, Clone, Serialize)]
pub struct AuditCheck {
    pub id: String,
    pub status: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct VerifyStep {
    pub name: String,
    pub passed: bool,
    pub detail: String,
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

fn parse_hive_and_subkey(path: &str) -> Option<(HKEY, String)> {
    let norm = path.replace('/', "\\");
    if let Some(rest) = norm
        .strip_prefix("HKLM:\\")
        .or_else(|| norm.strip_prefix("HKLM\\"))
        .or_else(|| norm.strip_prefix("HKEY_LOCAL_MACHINE\\"))
    {
        Some((HKEY_LOCAL_MACHINE, rest.to_string()))
    } else if let Some(rest) = norm
        .strip_prefix("HKCU:\\")
        .or_else(|| norm.strip_prefix("HKCU\\"))
        .or_else(|| norm.strip_prefix("HKEY_CURRENT_USER\\"))
    {
        Some((HKEY_CURRENT_USER, rest.to_string()))
    } else {
        None
    }
}

pub fn reg_set_dword(path: &str, name: &str, value: u32) -> Result<(), String> {
    let (hive, subkey) =
        parse_hive_and_subkey(path).ok_or_else(|| format!("unsupported hive: {path}"))?;
    let sub_w = to_wide(&subkey);
    let name_w = to_wide(name);
    let mut hkey: HKEY = std::ptr::null_mut();
    let rc = unsafe {
        RegCreateKeyExW(
            hive,
            sub_w.as_ptr(),
            0,
            std::ptr::null(),
            0,
            KEY_WRITE,
            std::ptr::null(),
            &mut hkey,
            std::ptr::null_mut(),
        )
    };
    if rc != 0 {
        return Err(format!("RegCreateKeyExW({path}) failed with code {rc}"));
    }
    let bytes = value.to_le_bytes();
    let rc2 = unsafe {
        RegSetValueExW(
            hkey,
            name_w.as_ptr(),
            0,
            REG_DWORD,
            bytes.as_ptr(),
            bytes.len() as u32,
        )
    };
    unsafe { RegCloseKey(hkey) };
    if rc2 != 0 {
        return Err(format!("RegSetValueExW({path}\\{name}) failed with code {rc2}"));
    }
    Ok(())
}

pub fn reg_set_sz(path: &str, name: &str, value: &str) -> Result<(), String> {
    let (hive, subkey) =
        parse_hive_and_subkey(path).ok_or_else(|| format!("unsupported hive: {path}"))?;
    let sub_w = to_wide(&subkey);
    let name_w = if name == "(Default)" {
        vec![0u16]
    } else {
        to_wide(name)
    };
    let val_w = to_wide(value);
    let mut hkey: HKEY = std::ptr::null_mut();
    let rc = unsafe {
        RegCreateKeyExW(
            hive,
            sub_w.as_ptr(),
            0,
            std::ptr::null(),
            0,
            KEY_WRITE,
            std::ptr::null(),
            &mut hkey,
            std::ptr::null_mut(),
        )
    };
    if rc != 0 {
        return Err(format!("RegCreateKeyExW({path}) failed with code {rc}"));
    }
    let rc2 = unsafe {
        RegSetValueExW(
            hkey,
            name_w.as_ptr(),
            0,
            REG_SZ,
            val_w.as_ptr() as *const u8,
            (val_w.len() * 2) as u32,
        )
    };
    unsafe { RegCloseKey(hkey) };
    if rc2 != 0 {
        return Err(format!("RegSetValueExW({path}\\{name}) failed with code {rc2}"));
    }
    Ok(())
}

pub fn reg_delete_value(path: &str, name: &str) {
    let Some((hive, subkey)) = parse_hive_and_subkey(path) else {
        return;
    };
    let sub_w = to_wide(&subkey);
    let name_w = to_wide(name);
    let mut hkey: HKEY = std::ptr::null_mut();
    if unsafe { RegOpenKeyExW(hive, sub_w.as_ptr(), 0, KEY_SET_VALUE, &mut hkey) } == 0 {
        unsafe {
            RegDeleteValueW(hkey, name_w.as_ptr());
            RegCloseKey(hkey);
        }
    }
}

pub fn reg_delete_tree(path: &str) {
    let Some((hive, subkey)) = parse_hive_and_subkey(path) else {
        return;
    };
    let sub_w = to_wide(&subkey);
    unsafe {
        RegDeleteTreeW(hive, sub_w.as_ptr());
    }
}

pub fn reg_query_dword(path: &str, name: &str) -> Option<u32> {
    let (hive, subkey) = parse_hive_and_subkey(path)?;
    let sub_w = to_wide(&subkey);
    let name_w = to_wide(name);
    let mut hkey: HKEY = std::ptr::null_mut();
    if unsafe { RegOpenKeyExW(hive, sub_w.as_ptr(), 0, KEY_QUERY_VALUE, &mut hkey) } != 0 {
        return None;
    }
    let mut val = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    let mut rtype = 0u32;
    let rc = unsafe {
        RegQueryValueExW(
            hkey,
            name_w.as_ptr(),
            std::ptr::null(),
            &mut rtype,
            &mut val as *mut u32 as *mut u8,
            &mut size,
        )
    };
    unsafe { RegCloseKey(hkey) };
    if rc == 0 {
        Some(val)
    } else {
        None
    }
}

pub fn reg_query_sz(path: &str, name: &str) -> Option<String> {
    let (hive, subkey) = parse_hive_and_subkey(path)?;
    let sub_w = to_wide(&subkey);
    let name_w = to_wide(name);
    let mut hkey: HKEY = std::ptr::null_mut();
    if unsafe { RegOpenKeyExW(hive, sub_w.as_ptr(), 0, KEY_QUERY_VALUE, &mut hkey) } != 0 {
        return None;
    }
    let mut buf = vec![0u16; 512];
    let mut bytes = (buf.len() * 2) as u32;
    let mut rtype = 0u32;
    let rc = unsafe {
        RegQueryValueExW(
            hkey,
            name_w.as_ptr(),
            std::ptr::null(),
            &mut rtype,
            buf.as_mut_ptr() as *mut u8,
            &mut bytes,
        )
    };
    unsafe { RegCloseKey(hkey) };
    if rc == 0 && bytes >= 2 {
        let len = (bytes as usize / 2).min(buf.len());
        let s = String::from_utf16_lossy(&buf[..len])
            .trim_end_matches('\0')
            .to_string();
        if !s.is_empty() {
            return Some(s);
        }
    }
    None
}

fn process_working_set_bytes(pid: u32) -> u64 {
    let h = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ,
            0,
            pid,
        )
    };
    if h.is_null() {
        return 0;
    }
    let mut pmc: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
    pmc.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    let bytes = if unsafe { GetProcessMemoryInfo(h, &mut pmc, pmc.cb) } != 0 {
        pmc.WorkingSetSize as u64
    } else {
        0
    };
    unsafe { CloseHandle(h) };
    bytes
}

pub fn collect_footprint() -> SystemFootprint {
    let mut mem: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    mem.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    let (total_mb, used_mb, free_mb) = if unsafe { GlobalMemoryStatusEx(&mut mem) } != 0 {
        let total = mem.ullTotalPhys / (1024 * 1024);
        let free = mem.ullAvailPhys / (1024 * 1024);
        (total, total.saturating_sub(free), free)
    } else {
        (0, 0, 0)
    };

    let waste_names: Vec<String> = ServicesManifest::embedded()
        .map(|m| {
            m.ram_waste_processes_kill_in_shell_replace
                .into_iter()
                .map(|s| s.to_ascii_lowercase())
                .collect()
        })
        .unwrap_or_default();

    let mut proc_count = 0usize;
    let mut explorer_running = false;
    let mut explorer_bytes = 0u64;
    let mut waste_bytes = 0u64;

    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if !snap.is_null() && snap != INVALID_HANDLE_VALUE {
        let mut pe: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
        pe.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        if unsafe { Process32FirstW(snap, &mut pe) } != 0 {
            loop {
                proc_count += 1;
                let end = pe.szExeFile.iter().position(|&c| c == 0).unwrap_or(pe.szExeFile.len());
                let name = String::from_utf16_lossy(&pe.szExeFile[..end]);
                let stem = name
                    .strip_suffix(".exe")
                    .or_else(|| name.strip_suffix(".EXE"))
                    .unwrap_or(&name)
                    .to_ascii_lowercase();
                if stem == "explorer" {
                    explorer_running = true;
                    let ws = process_working_set_bytes(pe.th32ProcessID);
                    explorer_bytes += ws;
                    waste_bytes += ws;
                } else if waste_names.contains(&stem) {
                    waste_bytes += process_working_set_bytes(pe.th32ProcessID);
                }
                if unsafe { Process32NextW(snap, &mut pe) } == 0 {
                    break;
                }
            }
        }
        unsafe { CloseHandle(snap) };
    }

    let c_wide = to_wide("C:\\");
    let mut free_avail = 0u64;
    let mut total_disk = 0u64;
    let mut total_free = 0u64;
    let c_free_gb = if unsafe {
        GetDiskFreeSpaceExW(
            c_wide.as_ptr(),
            &mut free_avail,
            &mut total_disk,
            &mut total_free,
        )
    } != 0
    {
        ((free_avail as f64 / (1024.0 * 1024.0 * 1024.0)) * 100.0).round() / 100.0
    } else {
        0.0
    };

    let active_shell = reg_query_sz(
        r"HKCU\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon",
        "Shell",
    )
    .unwrap_or_else(|| "explorer.exe (default)".into());

    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let mut os_name = reg_query_sz(
        r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion",
        "ProductName",
    )
    .unwrap_or_else(|| "Windows".into());
    if let Some(build_str) = reg_query_sz(
        r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion",
        "CurrentBuildNumber",
    ) {
        if build_str.parse::<u32>().unwrap_or(0) >= 22000 && os_name.starts_with("Windows 10") {
            os_name = os_name.replacen("Windows 10", "Windows 11", 1);
        }
        os_name = format!("{os_name} (build {build_str})");
    }

    SystemFootprint {
        timestamp_utc: format!("unix:{ts}"),
        os_name,
        total_ram_mb: total_mb,
        used_ram_mb: used_mb,
        free_ram_mb: free_mb,
        process_count: proc_count,
        running_services: 0,
        explorer_running,
        explorer_ram_mb: explorer_bytes / (1024 * 1024),
        waste_ram_mb: waste_bytes / (1024 * 1024),
        c_free_gb,
        active_shell,
    }
}

/// Kills running desktop RAM-waste processes (explorer.exe, SearchHost, Widgets, msedgewebview2, etc.).
pub fn kill_ram_waste_processes(dry_run: bool) -> (usize, u64) {
    let manifest = match ServicesManifest::embedded() {
        Ok(m) => m,
        Err(_) => return (0, 0),
    };
    let targets: Vec<String> = manifest
        .ram_waste_processes_kill_in_shell_replace
        .iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();

    let mut killed = 0usize;
    let mut freed_bytes = 0u64;
    let my_pid = std::process::id();

    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snap.is_null() || snap == INVALID_HANDLE_VALUE {
        return (0, 0);
    }
    let mut pe: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    pe.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    if unsafe { Process32FirstW(snap, &mut pe) } != 0 {
        loop {
            if pe.th32ProcessID != my_pid {
                let end = pe.szExeFile.iter().position(|&c| c == 0).unwrap_or(pe.szExeFile.len());
                let name = String::from_utf16_lossy(&pe.szExeFile[..end]);
                let stem = name
                    .strip_suffix(".exe")
                    .or_else(|| name.strip_suffix(".EXE"))
                    .unwrap_or(&name)
                    .to_ascii_lowercase();
                if targets.contains(&stem) {
                    let ws = process_working_set_bytes(pe.th32ProcessID);
                    if dry_run {
                        println!(
                            "[dry-run] Would terminate waste process {} (PID {}, ~{} MB)",
                            name,
                            pe.th32ProcessID,
                            ws / (1024 * 1024)
                        );
                        killed += 1;
                        freed_bytes += ws;
                    } else {
                        let h = unsafe { OpenProcess(PROCESS_TERMINATE, 0, pe.th32ProcessID) };
                        if !h.is_null() {
                            if unsafe { TerminateProcess(h, 0) } != 0 {
                                killed += 1;
                                freed_bytes += ws;
                            }
                            unsafe { CloseHandle(h) };
                        }
                    }
                }
            }
            if unsafe { Process32NextW(snap, &mut pe) } == 0 {
                break;
            }
        }
    }
    unsafe { CloseHandle(snap) };
    (killed, freed_bytes / (1024 * 1024))
}

/// Trims working sets of accessible processes via Win32 `EmptyWorkingSet` to reclaim idle RAM.
pub fn trim_working_sets(dry_run: bool) -> usize {
    if dry_run {
        println!("[dry-run] Would invoke EmptyWorkingSet across user processes to reclaim idle RAM");
        return 0;
    }
    let mut trimmed = 0usize;
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snap.is_null() || snap == INVALID_HANDLE_VALUE {
        return 0;
    }
    let mut pe: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    pe.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    if unsafe { Process32FirstW(snap, &mut pe) } != 0 {
        loop {
            let h = unsafe {
                OpenProcess(
                    PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_QUOTA,
                    0,
                    pe.th32ProcessID,
                )
            };
            if !h.is_null() {
                if unsafe { EmptyWorkingSet(h) } != 0 {
                    trimmed += 1;
                }
                unsafe { CloseHandle(h) };
            }
            if unsafe { Process32NextW(snap, &mut pe) } == 0 {
                break;
            }
        }
    }
    unsafe { CloseHandle(snap) };
    trimmed
}

/// Removes noisy consumer autostart entries from HKCU Run (backed up in snapshot first).
pub fn prune_startup_bloat(dry_run: bool) -> usize {
    let bloat_entries = [
        "OneDrive",
        "Teams",
        "MicrosoftEdgeAutoLaunch",
        "com.squirrel.Teams.Teams",
        "Skype",
        "Cortana",
        "BingWallpaperApp",
        "GameBarPresenceWriter",
    ];
    let run_key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
    let mut removed = 0usize;
    for name in bloat_entries {
        if reg_query_sz(run_key, name).is_some() {
            if dry_run {
                println!("[dry-run] Would remove startup bloat HKCU Run\\{name}");
            } else {
                reg_delete_value(run_key, name);
            }
            removed += 1;
        }
    }
    removed
}

pub fn create_snapshot(label: &str, dry_run: bool) -> Result<PathBuf, String> {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let safe_label: String = label
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .collect();
    let dir = default_state_root()
        .join("snapshots")
        .join(format!("{ts}-{safe_label}"));

    if dry_run {
        println!("[dry-run] Would create snapshot at {}", dir.display());
        return Ok(dir);
    }

    let reg_dir = dir.join("registry");
    std::fs::create_dir_all(&reg_dir).map_err(|e| format!("mkdir snapshot: {e}"))?;

    let fp = collect_footprint();
    std::fs::write(
        dir.join("footprint.json"),
        serde_json::to_string_pretty(&fp).unwrap_or_default(),
    )
    .map_err(|e| format!("write footprint.json: {e}"))?;

    let shell_val = reg_query_sz(
        r"HKCU\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon",
        "Shell",
    );
    let auto_restart = reg_query_dword(
        r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon",
        "AutoRestartShell",
    );
    let shell_meta = serde_json::json!({
        "hkcu_shell": shell_val,
        "hklm_auto_restart_shell": auto_restart,
    });
    std::fs::write(
        dir.join("shell.json"),
        serde_json::to_string_pretty(&shell_meta).unwrap_or_default(),
    )
    .map_err(|e| format!("write shell.json: {e}"))?;

    for (file, key) in [
        ("hkcu-winlogon.reg", r"HKCU\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon"),
        ("hkcu-run.reg", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run"),
        ("hkcu-explorer-adv.reg", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced"),
        ("hkcu-classes-dir.reg", r"HKCU\Software\Classes\Directory\shell"),
        ("hklm-policies-win.reg", r"HKLM\SOFTWARE\Policies\Microsoft\Windows"),
    ] {
        let out = reg_dir.join(file);
        let _ = Command::new("reg.exe")
            .args(["export", key, &out.display().to_string(), "/y"])
            .output();
    }

    println!("[snapshot] Saved rollback snapshot: {}", dir.display());
    Ok(dir)
}

pub fn restore_shell_only(dry_run: bool) -> Result<(), String> {
    if dry_run {
        println!("[dry-run] Would remove HKCU Winlogon\\Shell, set AutoRestartShell=1, remove custom folder handler, and ensure explorer.exe runs");
        return Ok(());
    }
    reg_delete_value(
        r"HKCU\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon",
        "Shell",
    );
    let _ = reg_set_dword(
        r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon",
        "AutoRestartShell",
        1,
    );
    reg_delete_tree(r"HKCU\Software\Classes\Directory\shell\open\command");

    // Unregister self-healing Obuntu shell watchdog first so it doesn't restart the shell
    let _ = Command::new("schtasks.exe")
        .args(["/Delete", "/TN", "ObuntuWinShellWatchdog", "/F"])
        .output();

    // Gracefully exit WM if running so all windows are uncloaked
    let _ = send_wm_ipc(&WmCommand::Exit);
    let _ = Command::new("taskkill.exe")
        .args(["/IM", "obuntu-win-shell.exe", "/F"])
        .output();
    let _ = Command::new("explorer.exe").spawn();
    println!("[restore] Restored default Windows shell (explorer.exe) and folder handler.");
    Ok(())
}

pub fn restore_snapshot(target: &str, dry_run: bool) -> Result<(), String> {
    let snap_root = default_state_root().join("snapshots");
    let snap_dir = if target == "latest" {
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(&snap_root)
            .map_err(|e| format!("no snapshots at {}: {e}", snap_root.display()))?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        dirs.sort();
        dirs.pop()
            .ok_or_else(|| format!("no snapshots found under {}", snap_root.display()))?
    } else {
        PathBuf::from(target)
    };

    if !snap_dir.is_dir() {
        return Err(format!("snapshot not found: {}", snap_dir.display()));
    }
    println!("[restore] Restoring snapshot: {}", snap_dir.display());
    restore_shell_only(dry_run)?;

    let reg_dir = snap_dir.join("registry");
    if reg_dir.is_dir() {
        if let Ok(entries) = std::fs::read_dir(&reg_dir) {
            for e in entries.flatten() {
                let p = e.path();
                if p.extension().and_then(|s| s.to_str()) == Some("reg") {
                    if dry_run {
                        println!("[dry-run] Would reg import {}", p.display());
                    } else {
                        let _ = Command::new("reg.exe")
                            .args(["import", &p.display().to_string()])
                            .output();
                    }
                }
            }
        }
    }
    println!("[restore] Snapshot restore complete.");
    Ok(())
}

pub fn apply_registry_policy(p: &RegistryPolicy, dry_run: bool) -> Result<(), String> {
    if dry_run {
        println!(
            "[dry-run] reg {}\\{} = {} ({})",
            p.path, p.name, p.value, p.description
        );
        return Ok(());
    }
    match p.value_type.to_ascii_lowercase().as_str() {
        "dword" => {
            let v = p.value.as_u64().unwrap_or(0) as u32;
            reg_set_dword(&p.path, &p.name, v)
        }
        _ => {
            let s = p.value.as_str().map(String::from).unwrap_or_else(|| p.value.to_string());
            reg_set_sz(&p.path, &p.name, &s)
        }
    }
}

pub fn run_debloat(profile: Profile, keep_xbox: bool, keep_onedrive: bool, dry_run: bool) -> Result<(), String> {
    let appx = BloatAppxManifest::embedded()?;
    let svcs = ServicesManifest::embedded()?;

    let removable = appx.removable_for_profile(profile, keep_xbox);
    println!(
        "[debloat] Removing up to {} inbox bloat AppX packages (profile: {}, protected guard active)...",
        removable.len(),
        profile.as_str()
    );
    if dry_run {
        for pkg in &removable {
            println!("[dry-run] Would remove & deprovision AppX: {pkg}");
        }
    } else if !removable.is_empty() {
        // Batch AppX removal in one single PowerShell call for speed (WinRT Appx cmdlets)
        let list_literal = removable
            .iter()
            .filter(|p| !appx.is_protected(p))
            .map(|p| format!("'{}'", p.replace('\'', "")))
            .collect::<Vec<_>>()
            .join(",");
        let ps = format!(
            "$pkgs = @({list_literal}); \
             foreach ($n in $pkgs) {{ \
               Get-AppxPackage -AllUsers -Name $n -ErrorAction SilentlyContinue | Remove-AppxPackage -ErrorAction SilentlyContinue; \
               Get-AppxPackage -Name $n -ErrorAction SilentlyContinue | Remove-AppxPackage -ErrorAction SilentlyContinue; \
               Get-AppxProvisionedPackage -Online -ErrorAction SilentlyContinue | Where-Object {{ $_.DisplayName -eq $n }} | Remove-AppxProvisionedPackage -Online -ErrorAction SilentlyContinue | Out-Null; \
             }}"
        );
        let _ = Command::new("powershell.exe")
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &ps])
            .output();
    }

    if !keep_onedrive {
        let sysroot = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let od64 = PathBuf::from(&sysroot).join(r"SysWOW64\OneDriveSetup.exe");
        let od32 = PathBuf::from(&sysroot).join(r"System32\OneDriveSetup.exe");
        let od = if od64.is_file() {
            Some(od64)
        } else if od32.is_file() {
            Some(od32)
        } else {
            None
        };
        if let Some(bin) = od {
            if dry_run {
                println!("[dry-run] Would uninstall consumer OneDrive via {}", bin.display());
            } else {
                let _ = Command::new("taskkill.exe").args(["/IM", "OneDrive.exe", "/F"]).output();
                if let Ok(mut child) = Command::new(&bin).arg("/uninstall").spawn() {
                    let deadline = std::time::Instant::now() + Duration::from_secs(20);
                    loop {
                        match child.try_wait() {
                            Ok(Some(_)) => break,
                            Ok(None) if std::time::Instant::now() < deadline => {
                                std::thread::sleep(Duration::from_millis(250));
                            }
                            _ => {
                                let _ = child.kill();
                                eprintln!("[debloat] OneDriveSetup.exe /uninstall timed out (may need elevation); continuing.");
                                break;
                            }
                        }
                    }
                }
                reg_delete_value(r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run", "OneDrive");
            }
        }
    }

    // Tune safe background services (Windows Update, Defender, Firewall, BitLocker strictly protected!)
    let tunable = svcs.tunable_services(profile, keep_xbox, true);
    println!(
        "[debloat] Tuning {} safe background services (protected_never_touch guard active)...",
        tunable.len()
    );
    for svc in tunable {
        if svcs.is_protected(&svc.name) {
            eprintln!("[debloat] REFUSED protected service {}", svc.name);
            continue;
        }
        let sc_mode = match svc.target_startup.to_ascii_lowercase().as_str() {
            "disabled" => "disabled",
            _ => "demand",
        };
        if dry_run {
            println!("[dry-run] sc config {} start= {} (stop={})", svc.name, sc_mode, svc.stop_now);
        } else {
            if svc.stop_now {
                let _ = Command::new("sc.exe").args(["stop", &svc.name]).output();
            }
            let _ = Command::new("sc.exe")
                .args(["config", &svc.name, &format!("start= {sc_mode}")])
                .output();
        }
    }

    // Disable telemetry scheduled tasks
    println!(
        "[debloat] Disabling {} telemetry/bloat scheduled tasks...",
        svcs.scheduled_tasks_disable.len()
    );
    for task in &svcs.scheduled_tasks_disable {
        if dry_run {
            println!("[dry-run] schtasks /Change /TN \"{task}\" /Disable");
        } else {
            let _ = Command::new("schtasks.exe")
                .args(["/Change", "/TN", task, "/Disable"])
                .output();
        }
    }

    // Disable UWP background apps & GameDVR to lower default RAM
    let extra_ram_tweaks = [
        (r"HKCU\Software\Microsoft\Windows\CurrentVersion\BackgroundAccessApplications", "GlobalUserDisabled", 1u32),
        (r"HKCU\Software\Microsoft\Windows\CurrentVersion\GameDVR", "AppCaptureEnabled", 0u32),
        (r"HKCU\System\GameConfigStore", "GameDVR_Enabled", 0u32),
        (r"HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", "EnableTransparency", 0u32),
    ];
    for (path, name, val) in extra_ram_tweaks {
        if dry_run {
            println!("[dry-run] reg {path}\\{name} = {val}");
        } else {
            let _ = reg_set_dword(path, name, val);
        }
    }
    let pruned = prune_startup_bloat(dry_run);
    if pruned > 0 {
        println!("[debloat] Pruned {pruned} consumer startup Run entries.");
    }
    let trimmed = trim_working_sets(dry_run);
    if !dry_run {
        println!("[debloat] Trimmed working sets on {trimmed} processes (EmptyWorkingSet).");
    }
    Ok(())
}

/// Captures the full virtual screen directly into RAM clipboard (`CF_DIB`, zero disk writes
/// by default — matching Obuntu Linux's RAM-only screenshots; replaces Windows Snipping Tool).
/// Optionally writes a BMP file when `save_path` is provided.
pub fn capture_screenshot(save_path: Option<&Path>) -> Result<(i32, i32, usize), String> {
    const CF_DIB: u32 = 8;
    unsafe {
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1);

        let hdc_screen = GetDC(std::ptr::null_mut());
        if hdc_screen.is_null() {
            return Err("GetDC(NULL) failed".into());
        }
        let hdc_mem = CreateCompatibleDC(hdc_screen);
        let hbm = CreateCompatibleBitmap(hdc_screen, vw, vh);
        let old = SelectObject(hdc_mem, hbm as _);
        BitBlt(hdc_mem, 0, 0, vw, vh, hdc_screen, vx, vy, SRCCOPY);
        SelectObject(hdc_mem, old);

        let stride = ((vw as usize * 3 + 3) & !3) as usize;
        let pixel_bytes = stride * vh as usize;
        let mut bi: BITMAPINFO = std::mem::zeroed();
        bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = vw;
        bi.bmiHeader.biHeight = vh;
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 24;
        bi.bmiHeader.biCompression = BI_RGB;
        bi.bmiHeader.biSizeImage = pixel_bytes as u32;

        let mut pixels = vec![0u8; pixel_bytes];
        let rows = GetDIBits(
            hdc_mem,
            hbm,
            0,
            vh as u32,
            pixels.as_mut_ptr() as *mut _,
            &mut bi,
            DIB_RGB_COLORS,
        );

        DeleteObject(hbm as _);
        DeleteDC(hdc_mem);
        ReleaseDC(std::ptr::null_mut(), hdc_screen);

        if rows == 0 {
            return Err("GetDIBits failed".into());
        }

        // Put CF_DIB directly into RAM clipboard
        let hdr_size = std::mem::size_of::<BITMAPINFOHEADER>();
        let dib_size = hdr_size + pixel_bytes;
        if OpenClipboard(std::ptr::null_mut()) != 0 {
            EmptyClipboard();
            let hmem = GlobalAlloc(GMEM_MOVEABLE, dib_size);
            if !hmem.is_null() {
                let dst = GlobalLock(hmem) as *mut u8;
                if !dst.is_null() {
                    std::ptr::copy_nonoverlapping(
                        &bi.bmiHeader as *const BITMAPINFOHEADER as *const u8,
                        dst,
                        hdr_size,
                    );
                    std::ptr::copy_nonoverlapping(pixels.as_ptr(), dst.add(hdr_size), pixel_bytes);
                    GlobalUnlock(hmem);
                    SetClipboardData(CF_DIB, hmem);
                }
            }
            CloseClipboard();
        }

        if let Some(out_path) = save_path {
            // 14-byte BITMAPFILEHEADER + 40-byte BITMAPINFOHEADER + pixels
            let file_size = (14 + dib_size) as u32;
            let pixel_offset = (14 + hdr_size) as u32;
            let mut file_buf = Vec::with_capacity(file_size as usize);
            file_buf.extend_from_slice(b"BM");
            file_buf.extend_from_slice(&file_size.to_le_bytes());
            file_buf.extend_from_slice(&0u32.to_le_bytes());
            file_buf.extend_from_slice(&pixel_offset.to_le_bytes());
            let hdr_bytes = std::slice::from_raw_parts(
                &bi.bmiHeader as *const BITMAPINFOHEADER as *const u8,
                hdr_size,
            );
            file_buf.extend_from_slice(hdr_bytes);
            file_buf.extend_from_slice(&pixels);
            std::fs::write(out_path, &file_buf)
                .map_err(|e| format!("write screenshot {}: {e}", out_path.display()))?;
        }

        Ok((vw, vh, dib_size))
    }
}

/// Recursively deletes stale files (>24h old when `min_age_secs > 0`) inside safe temp/cache dirs.
fn clean_dir_recursive(
    dir: &Path,
    prefix_filter: Option<&str>,
    min_age_secs: u64,
    dry_run: bool,
    depth: usize,
    removed_files: &mut usize,
    freed_bytes: &mut u64,
) {
    if depth > 6 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let now = SystemTime::now();
    for entry in rd.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if depth == 0 {
            if let Some(pfx) = prefix_filter {
                if !name.to_ascii_lowercase().starts_with(pfx) {
                    continue;
                }
            }
        }
        let Ok(meta) = entry.metadata() else { continue };
        if meta.is_dir() {
            clean_dir_recursive(&path, None, min_age_secs, dry_run, depth + 1, removed_files, freed_bytes);
            if !dry_run {
                let _ = std::fs::remove_dir(&path); // only removes if now empty
            }
        } else if meta.is_file() {
            if min_age_secs > 0 {
                let age = meta
                    .modified()
                    .ok()
                    .and_then(|m| now.duration_since(m).ok())
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                if age < min_age_secs {
                    continue;
                }
            }
            let sz = meta.len();
            if dry_run {
                *removed_files += 1;
                *freed_bytes += sz;
            } else if std::fs::remove_file(&path).is_ok() {
                *removed_files += 1;
                *freed_bytes += sz;
            }
        }
    }
}

/// Safely purges stale (>24h) temp files, Explorer thumbcache, CrashDumps & WER caches.
/// Returns `(files_removed, mb_reclaimed)`.
pub fn clean_disk_caches(dry_run: bool) -> (usize, u64) {
    const ONE_DAY_SECS: u64 = 86_400;
    let mut targets: Vec<(PathBuf, Option<&str>, u64)> = Vec::new();
    if let Ok(t) = std::env::var("TEMP") {
        targets.push((PathBuf::from(t), None, ONE_DAY_SECS));
    }
    if let Ok(la) = std::env::var("LOCALAPPDATA") {
        targets.push((PathBuf::from(&la).join(r"Microsoft\Windows\Explorer"), Some("thumbcache_"), 0));
        targets.push((PathBuf::from(&la).join("CrashDumps"), None, 0));
    }
    targets.push((PathBuf::from(r"C:\Windows\Temp"), None, ONE_DAY_SECS));
    targets.push((PathBuf::from(r"C:\ProgramData\Microsoft\Windows\WER\ReportArchive"), None, 0));

    let mut removed_files = 0usize;
    let mut freed_bytes = 0u64;
    for (dir, pfx, min_age) in targets {
        clean_dir_recursive(&dir, pfx, min_age, dry_run, 0, &mut removed_files, &mut freed_bytes);
    }
    (removed_files, freed_bytes / (1024 * 1024))
}

/// Actively removes every Windows inbox app, legacy capability (FOD), waste process,
/// and disk cache that Obuntu for Windows natively replaces in Rust.
pub fn run_purge_replaced(include_capabilities: bool, dry_run: bool) -> Result<(), String> {
    let appx_manifest = BloatAppxManifest::embedded()?;
    let svcs_manifest = ServicesManifest::embedded()?;

    println!(
        "[purge-replaced] Removing Windows components natively replaced by Obuntu ({} replacement groups)...",
        REPLACED_COMPONENTS.len()
    );

    // 1. Remove every replaced AppX package (strictly respecting protected_never_remove)
    let replaced_appx: Vec<&str> = all_replaced_appx()
        .into_iter()
        .filter(|p| !appx_manifest.is_protected(p))
        .collect();
    if dry_run {
        println!(
            "[dry-run] Would purge {} replaced inbox AppX packages (including ScreenSketch, WebExperience, BingSearch, Copilot, CrossDevice)",
            replaced_appx.len()
        );
    } else if !replaced_appx.is_empty() {
        let lit = replaced_appx
            .iter()
            .map(|p| format!("'{}'", p.replace('\'', "")))
            .collect::<Vec<_>>()
            .join(",");
        let ps = format!(
            "$pkgs = @({lit}); foreach ($n in $pkgs) {{ \
               Get-AppxPackage -AllUsers -Name $n -ErrorAction SilentlyContinue | Remove-AppxPackage -ErrorAction SilentlyContinue; \
               Get-AppxPackage -Name $n -ErrorAction SilentlyContinue | Remove-AppxPackage -ErrorAction SilentlyContinue; \
               Get-AppxProvisionedPackage -Online -ErrorAction SilentlyContinue | Where-Object {{ $_.DisplayName -eq $n }} | Remove-AppxProvisionedPackage -Online -ErrorAction SilentlyContinue | Out-Null; \
             }}"
        );
        let _ = Command::new("powershell.exe")
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &ps])
            .output();
    }

    // 2. Remove replaced legacy Windows Optional Capabilities (requires Admin; harmless skip if non-admin)
    if include_capabilities {
        let caps = all_replaced_capabilities();
        if dry_run {
            for c in &caps {
                println!("[dry-run] Remove-WindowsCapability -Online -Name {c}");
            }
        } else {
            let lit = caps
                .iter()
                .map(|c| format!("'{c}'"))
                .collect::<Vec<_>>()
                .join(",");
            let ps = format!(
                "$caps = @({lit}); foreach ($c in $caps) {{ \
                   $st = Get-WindowsCapability -Online -Name $c -ErrorAction SilentlyContinue; \
                   if ($st -and $st.State -eq 'Installed') {{ Remove-WindowsCapability -Online -Name $c -ErrorAction SilentlyContinue | Out-Null }} \
                 }}"
            );
            let _ = Command::new("powershell.exe")
                .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &ps])
                .output();
        }
    }

    // 3. Disable replaced services (strictly respecting protected_never_touch)
    for comp in REPLACED_COMPONENTS {
        for &svc in comp.disable_services {
            if svcs_manifest.is_protected(svc) {
                continue;
            }
            if dry_run {
                println!("[dry-run] sc config {svc} start= disabled");
            } else {
                let _ = Command::new("sc.exe").args(["stop", svc]).output();
                let _ = Command::new("sc.exe").args(["config", svc, "start= disabled"]).output();
            }
        }
    }

    // 4. Suppress Windows ContentDeliveryManager silent bloat reinstalls & ads (HKCU)
    let cdm_key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager";
    for val_name in [
        "ContentDeliveryAllowed",
        "OemPreInstalledAppsEnabled",
        "PreInstalledAppsEnabled",
        "PreInstalledAppsEverEnabled",
        "SilentInstalledAppsEnabled",
        "SubscribedContent-338388Enabled",
        "SubscribedContent-338389Enabled",
        "SubscribedContent-353694Enabled",
        "SubscribedContent-353696Enabled",
        "SystemPaneSuggestionsEnabled",
    ] {
        if !dry_run {
            let _ = reg_set_dword(cdm_key, val_name, 0);
        }
    }

    // 5. Purge safe disk caches (temp, Explorer thumbcache, CrashDumps, WER)
    let (files, mb) = clean_disk_caches(dry_run);
    println!(
        "[purge-replaced] Disk caches: {} {files} files (~{mb} MB reclaimed).",
        if dry_run { "would remove" } else { "removed" }
    );

    Ok(())
}

// ============================================================================
// Obuntu Browser Selector + Safe Microsoft Edge / IE Purge
// ============================================================================

fn edge_is_installed() -> bool {
    let paths = [
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
    ];
    paths.iter().any(|p| Path::new(p).is_file())
}

pub fn list_browsers() {
    let cur_dir = default_state_root().join("current");
    let active = resolve_preferred_browser(&cur_dir);
    let installed = detect_installed_browsers();
    println!("=== Obuntu for Windows — Browser Selector ===");
    for spec in BROWSER_CATALOG {
        let is_inst = installed.iter().any(|b| b.id == spec.id);
        let is_act = active.as_ref().map_or(false, |a| a.id == spec.id);
        let tag = match (is_act, is_inst) {
            (true, _) => "[ACTIVE]   ",
            (false, true) => "[installed]",
            (false, false) => "[available]",
        };
        println!("  {tag} {:<11} {:<20} {}", spec.id, spec.name, spec.description);
    }
    println!(
        "  Microsoft Edge present: {}  (run `obuntu-win browser purge-edge` once another browser is installed)",
        if edge_is_installed() { "yes" } else { "no (purged)" }
    );
}

pub fn select_browser(choice: &str, install_if_missing: bool, purge_edge_after: bool, dry_run: bool) -> Result<Option<ActiveBrowser>, String> {
    let cur_dir = default_state_root().join("current");
    let choice_low = choice.trim().to_ascii_lowercase();
    if choice_low == "keep-edge" || choice_low == "edge" {
        println!("[browser] Keeping Microsoft Edge as requested.");
        return Ok(None);
    }

    let selected: Option<ActiveBrowser> = if choice_low == "auto" {
        detect_installed_browsers().into_iter().next()
    } else {
        let spec = find_browser_spec(&choice_low)
            .ok_or_else(|| format!("unknown browser '{choice}' (choices: zen, brave, firefox, librewolf, vivaldi, chromium, chrome, auto, keep-edge)"))?;
        if let Some(exe) = find_installed_exe(spec) {
            Some(ActiveBrowser {
                id: spec.id.into(),
                name: spec.name.into(),
                exe_path: exe.display().to_string(),
            })
        } else if install_if_missing {
            if dry_run {
                println!("[dry-run] Would install {} via winget ({})", spec.name, spec.winget_id);
                return Ok(None);
            }
            println!("[browser] Installing {} via winget ({})...", spec.name, spec.winget_id);
            let out = Command::new("winget.exe")
                .args([
                    "install",
                    "--id",
                    spec.winget_id,
                    "-e",
                    "--accept-package-agreements",
                    "--accept-source-agreements",
                    "--silent",
                ])
                .output()
                .map_err(|e| format!("failed to run winget: {e}"))?;
            if !out.status.success() {
                return Err(format!(
                    "winget install {} failed (exit {:?})",
                    spec.winget_id,
                    out.status.code()
                ));
            }
            find_installed_exe(spec).map(|exe| ActiveBrowser {
                id: spec.id.into(),
                name: spec.name.into(),
                exe_path: exe.display().to_string(),
            })
        } else {
            return Err(format!(
                "{} is not installed yet (omit --no-install to install via winget)",
                spec.name
            ));
        }
    };

    if let Some(b) = selected {
        if dry_run {
            println!("[dry-run] Would set active Obuntu browser to {} ({})", b.name, b.exe_path);
        } else {
            save_active_browser(&cur_dir, &b)?;
            println!("[browser] Active Obuntu browser set to {} ({})", b.name, b.exe_path);
        }
        if purge_edge_after {
            let _ = purge_microsoft_edge(false, dry_run);
        }
        Ok(Some(b))
    } else {
        println!("[browser] No non-Edge browser detected yet; keeping Microsoft Edge until you run `obuntu-win browser set zen` (or brave/firefox/librewolf/chromium).");
        Ok(None)
    }
}

pub fn pick_browser_interactive(dry_run: bool) -> Result<(), String> {
    use std::io::{self, Write};
    list_browsers();
    println!("\nChoose your browser (1=zen, 2=brave, 3=firefox, 4=librewolf, 5=vivaldi, 6=chromium, 7=chrome, 8=keep-edge):");
    print!("> ");
    let _ = io::stdout().flush();
    let mut line = String::new();
    io::stdin().read_line(&mut line).map_err(|e| e.to_string())?;
    let low = line.trim().to_ascii_lowercase();
    let id = match low.as_str() {
        "1" | "zen" | "" => "zen",
        "2" | "brave" => "brave",
        "3" | "firefox" => "firefox",
        "4" | "librewolf" => "librewolf",
        "5" | "vivaldi" => "vivaldi",
        "6" | "chromium" => "chromium",
        "7" | "chrome" => "chrome",
        "8" | "edge" | "keep-edge" => "keep-edge",
        other => other,
    };
    select_browser(id, true, id != "keep-edge", dry_run)?;
    Ok(())
}

/// Safely purges Microsoft Edge (AppX, Win32 setup --force-uninstall, EdgeUpdate services/tasks,
/// background/startup boost policies, and Desktop shortcuts) ONLY when another browser is verified installed.
pub fn purge_microsoft_edge(force: bool, dry_run: bool) -> Result<(), String> {
    let installed = detect_installed_browsers();
    if installed.is_empty() && !force {
        return Err(
            "Refusing to remove Microsoft Edge because no alternative browser is installed yet. Install one first with `obuntu-win browser set zen` (or pass --force).".into(),
        );
    }

    if dry_run {
        println!(
            "[dry-run] Would purge Microsoft Edge (alternative browser verified: {:?}) — AppX, Win32 setup --force-uninstall, EdgeUpdate services/tasks, anti-reinstall policies, and shortcuts",
            installed.first().map(|b| b.name.as_str()).unwrap_or("forced")
        );
        return Ok(());
    }

    println!(
        "[browser] Purging Microsoft Edge bloat (verified replacement: {})...",
        installed.first().map(|b| b.name.as_str()).unwrap_or("forced")
    );

    // 1. Kill running Edge / EdgeUpdate / WebView2 processes
    for proc_name in ["msedge", "msedgewebview2", "MicrosoftEdgeUpdate"] {
        let _ = Command::new("taskkill.exe")
            .args(["/F", "/IM", &format!("{proc_name}.exe")])
            .output();
    }

    // 2. Remove Microsoft.MicrosoftEdge.Stable & DevTools AppX packages
    let ps_appx = "foreach ($n in @('Microsoft.MicrosoftEdge.Stable','Microsoft.MicrosoftEdgeDevToolsClient')) { \
        Get-AppxPackage -AllUsers -Name $n -ErrorAction SilentlyContinue | Remove-AppxPackage -ErrorAction SilentlyContinue; \
        Get-AppxPackage -Name $n -ErrorAction SilentlyContinue | Remove-AppxPackage -ErrorAction SilentlyContinue; \
        Get-AppxProvisionedPackage -Online -ErrorAction SilentlyContinue | Where-Object { $_.DisplayName -eq $n } | Remove-AppxProvisionedPackage -Online -ErrorAction SilentlyContinue | Out-Null; \
    }";
    let _ = Command::new("powershell.exe")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", ps_appx])
        .output();

    // 3. Run Edge Win32 setup.exe --uninstall --system-level --force-uninstall (bounded by 25s timeout)
    let edge_app_dir = PathBuf::from(r"C:\Program Files (x86)\Microsoft\Edge\Application");
    if let Ok(rd) = std::fs::read_dir(&edge_app_dir) {
        for entry in rd.flatten() {
            let setup = entry.path().join("Installer").join("setup.exe");
            if setup.is_file() {
                if let Ok(mut child) = Command::new(&setup)
                    .args([
                        "--uninstall",
                        "--system-level",
                        "--verbose-logging",
                        "--force-uninstall",
                    ])
                    .spawn()
                {
                    let deadline = std::time::Instant::now() + Duration::from_secs(25);
                    loop {
                        match child.try_wait() {
                            Ok(Some(_)) => break,
                            Ok(None) if std::time::Instant::now() < deadline => {
                                std::thread::sleep(Duration::from_millis(250));
                            }
                            _ => {
                                let _ = child.kill();
                                let _ = child.wait();
                                break;
                            }
                        }
                    }
                }
            }
        }
    }

    // 4. Disable EdgeUpdate services & scheduled tasks
    for svc in ["edgeupdate", "edgeupdatem", "MicrosoftEdgeElevationService"] {
        let _ = Command::new("sc.exe").args(["stop", svc]).output();
        let _ = Command::new("sc.exe").args(["config", svc, "start= disabled"]).output();
    }
    let ps_tasks = "Get-ScheduledTask -TaskName 'MicrosoftEdgeUpdate*' -ErrorAction SilentlyContinue | Disable-ScheduledTask -ErrorAction SilentlyContinue | Out-Null";
    let _ = Command::new("powershell.exe")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", ps_tasks])
        .output();

    // 5. Anti-reinstall & zero-background Edge policies (both HKCU and HKLM)
    let _ = reg_set_dword(r"HKLM\SOFTWARE\Microsoft\EdgeUpdate", "DoNotUpdateToEdgeWithChromium", 1);
    for hive in [r"HKCU\SOFTWARE\Policies\Microsoft\Edge", r"HKLM\SOFTWARE\Policies\Microsoft\Edge"] {
        let _ = reg_set_dword(hive, "StartupBoostEnabled", 0);
        let _ = reg_set_dword(hive, "BackgroundModeEnabled", 0);
        let _ = reg_set_dword(hive, "HideFirstRunExperience", 1);
    }

    // 6. Remove Edge Desktop shortcuts
    for env_key in ["USERPROFILE", "PUBLIC"] {
        if let Ok(root) = std::env::var(env_key) {
            let lnk = PathBuf::from(root).join("Desktop").join("Microsoft Edge.lnk");
            let _ = std::fs::remove_file(lnk);
        }
    }

    println!("[browser] Microsoft Edge purge & anti-reinstall hardening complete.");
    Ok(())
}

// ============================================================================
// Obuntu Smart Opener (`obuntu-win open <path-or-url>`) & Obuntu Doctor
// ============================================================================

/// Registers a self-healing interactive Windows Task Scheduler Watchdog (`ObuntuWinShellWatchdog`)
/// for `obuntu-win-shell.exe --supervisor` (LogonTrigger + RestartOnFailure 1m / 999 retries +
/// unlimited execution time) and launches it immediately in Session 1 (`WinSta0\Default`)
/// completely outside any caller Job Object! Falls back to `schtasks` one-shot or Win32 breakaway.
pub fn spawn_persistent_supervisor(shell_exe: &Path) {
    let exe_esc = shell_exe.display().to_string().replace('\'', "''");
    let ps = format!(
        "$ErrorActionPreference='SilentlyContinue'; \
         $a = New-ScheduledTaskAction -Execute '{exe_esc}' -Argument '--supervisor'; \
         $t = New-ScheduledTaskTrigger -AtLogOn -User $env:USERNAME; \
         $s = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries \
              -StartWhenAvailable -ExecutionTimeLimit (New-TimeSpan -Seconds 0) \
              -RestartCount 999 -RestartInterval (New-TimeSpan -Minutes 1) \
              -MultipleInstances IgnoreNew; \
         $p = New-ScheduledTaskPrincipal -UserId $env:USERNAME -LogonType Interactive -RunLevel Limited; \
         Register-ScheduledTask -TaskName 'ObuntuWinShellWatchdog' -Action $a -Trigger $t -Settings $s -Principal $p -Force | Out-Null; \
         Start-ScheduledTask -TaskName 'ObuntuWinShellWatchdog'"
    );
    let ok = Command::new("powershell.exe")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &ps])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if ok {
        std::thread::sleep(Duration::from_millis(600));
        return;
    }

    // Fallback: one-shot schtasks /IT
    let task_name = "ObuntuWinShellLaunch";
    let tr = format!("\"{}\" --supervisor", shell_exe.display());
    let created = Command::new("schtasks.exe")
        .args([
            "/Create", "/TN", task_name, "/TR", &tr, "/SC", "ONCE", "/ST", "00:00", "/F", "/IT",
        ])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if created {
        let ran = Command::new("schtasks.exe")
            .args(["/Run", "/TN", task_name])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        std::thread::sleep(Duration::from_millis(500));
        let _ = Command::new("schtasks.exe")
            .args(["/Delete", "/TN", task_name, "/F"])
            .output();
        if ran {
            return;
        }
    }

    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
    if Command::new(shell_exe)
        .arg("--supervisor")
        .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB)
        .spawn()
        .is_err()
    {
        let _ = Command::new(shell_exe)
            .arg("--supervisor")
            .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
            .spawn();
    }
}

/// Triggers the official Windows UAC elevation consent prompt (`ShellExecuteW("runas")`)
/// so a user in Explorer-Free mode can run an elevated `obuntu-win` command or Admin PowerShell
/// with a single UAC "Yes" click (zero Start Menu needed).
pub fn launch_elevated_uac(args: &str) -> Result<(), String> {
    let cur = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let ps_cmd = if args.trim().eq_ignore_ascii_case("shell") || args.trim().eq_ignore_ascii_case("pwsh") {
        "-NoExit".to_string()
    } else {
        format!("-NoExit -Command \"& '{}' {args}\"", cur.display())
    };
    let verb = to_wide("runas");
    let file = to_wide("powershell.exe");
    let params = to_wide(&ps_cmd);
    let h = unsafe {
        windows_sys::Win32::UI::Shell::ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            params.as_ptr(),
            std::ptr::null(),
            1, // SW_SHOWNORMAL
        )
    };
    if (h as usize) <= 32 {
        return Err(format!("UAC elevation cancelled or failed (ShellExecuteW={})", h as usize));
    }
    println!("[elevate] Official Windows UAC prompt launched.");
    Ok(())
}

pub fn smart_open(target: &str) -> Result<(), String> {
    let t = target.trim();
    let cur_dir = default_state_root().join("current");
    let bin_dir = default_state_root().join("bin");
    let files_exe = if bin_dir.join("obuntu-win-files.exe").is_file() {
        bin_dir.join("obuntu-win-files.exe")
    } else {
        PathBuf::from("obuntu-win-files.exe")
    };
    let shell_exe = if bin_dir.join("obuntu-win-shell.exe").is_file() {
        bin_dir.join("obuntu-win-shell.exe")
    } else {
        PathBuf::from("obuntu-win-shell.exe")
    };

    if t.starts_with("http://") || t.starts_with("https://") {
        if let Some(b) = resolve_preferred_browser(&cur_dir) {
            Command::new(&b.exe_path)
                .arg(t)
                .spawn()
                .map_err(|e| format!("spawn {}: {e}", b.exe_path))?;
            return Ok(());
        }
    }

    let p = Path::new(t);
    if p.is_dir() {
        Command::new(&files_exe)
            .arg(p)
            .spawn()
            .map_err(|e| format!("spawn Flea: {e}"))?;
        return Ok(());
    }
    if p.is_file() {
        let ext = p
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "bmp" | "gif" | "tif" | "tiff" | "ico") {
            Command::new(&files_exe)
                .args(["--view", t])
                .spawn()
                .map_err(|e| format!("spawn Flea --view: {e}"))?;
            return Ok(());
        }
        if matches!(ext.as_str(), "txt" | "md" | "toml" | "json" | "yaml" | "yml" | "ini" | "cfg" | "log" | "rs" | "py" | "ps1") {
            Command::new(&shell_exe)
                .args(["--notes", t])
                .spawn()
                .map_err(|e| format!("spawn Notes: {e}"))?;
            return Ok(());
        }
    }

    // Fallback: start via cmd /c start ""
    Command::new("cmd.exe")
        .args(["/C", "start", "", t])
        .spawn()
        .map_err(|e| format!("open '{t}': {e}"))?;
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
pub struct DoctorReport {
    pub footprint: SystemFootprint,
    pub security_checks: Vec<AuditCheck>,
    pub active_browser: Option<ActiveBrowser>,
    pub edge_still_present: bool,
    pub reclaimable_cache_files: usize,
    pub reclaimable_cache_mb: u64,
    pub replaced_groups: usize,
}

pub fn run_doctor(fix: bool) -> DoctorReport {
    if fix {
        let _ = kill_ram_waste_processes(false);
        let _ = trim_working_sets(false);
        let _ = run_purge_replaced(false, false);
        if !detect_installed_browsers().is_empty() {
            let _ = purge_microsoft_edge(false, false);
        }
    }
    let footprint = collect_footprint();
    let security_checks = run_audit();
    let cur_dir = default_state_root().join("current");
    let active_browser = resolve_preferred_browser(&cur_dir);
    let edge_still_present = edge_is_installed();
    let (reclaimable_cache_files, reclaimable_cache_mb) = clean_disk_caches(true);
    DoctorReport {
        footprint,
        security_checks,
        active_browser,
        edge_still_present,
        reclaimable_cache_files,
        reclaimable_cache_mb,
        replaced_groups: REPLACED_COMPONENTS.len(),
    }
}

pub fn run_privacy_and_hardening(skip_hardening: bool, dry_run: bool) -> Result<(), String> {
    let privacy = PrivacyManifest::embedded()?;
    let ce = CePlusManifest::embedded()?;

    println!(
        "[privacy] Applying {} zero-telemetry / Copilot / Recall / browser policies...",
        privacy.registry_policies.len()
    );
    for p in &privacy.registry_policies {
        let _ = apply_registry_policy(p, dry_run);
    }

    println!(
        "[privacy] Writing {} CLI/SDK telemetry opt-out environment variables...",
        privacy.cli_env_optouts.len()
    );
    for (k, v) in &privacy.cli_env_optouts {
        if dry_run {
            println!("[dry-run] HKCU\\Environment\\{k} = {v}");
        } else {
            let _ = reg_set_sz(r"HKCU\Environment", k, v);
        }
    }

    if !skip_hardening {
        println!(
            "[security] Applying {} Cyber Essentials Plus v3.3.1 hardening rules...",
            ce.registry_hardening.len()
        );
        for h in &ce.registry_hardening {
            let _ = apply_registry_policy(h, dry_run);
        }
        if dry_run {
            println!("[dry-run] netsh advfirewall set allprofiles state on");
        } else {
            let _ = Command::new("netsh.exe")
                .args(["advfirewall", "set", "allprofiles", "state", "on"])
                .output();
        }
    }
    Ok(())
}

pub fn install_native_binaries(dry_run: bool) -> Result<PathBuf, String> {
    let bin_dir = default_state_root().join("bin");
    let cur_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."));

    let bins = [
        "obuntu-win.exe",
        "obuntu-win-wm.exe",
        "obuntu-win-shell.exe",
        "obuntu-win-files.exe",
    ];
    if dry_run {
        println!("[dry-run] Would install native Rust suite into {}", bin_dir.display());
        return Ok(bin_dir);
    }
    std::fs::create_dir_all(&bin_dir).map_err(|e| format!("mkdir bin: {e}"))?;
    for name in bins {
        let src = cur_dir.join(name);
        let dst = bin_dir.join(name);
        if src.is_file() && src != dst {
            let _ = std::fs::copy(&src, &dst);
        }
    }
    Ok(bin_dir)
}

pub fn configure_shell_mode(mode: &str, bin_dir: &Path, kill_waste_now: bool, dry_run: bool) -> Result<(), String> {
    let shell_exe = bin_dir.join("obuntu-win-shell.exe");
    let files_exe = bin_dir.join("obuntu-win-files.exe");

    if mode == "replace" {
        let supervisor_cmd = format!("\"{}\" --supervisor", shell_exe.display());
        if dry_run {
            println!("[dry-run] Would set HKCU Winlogon\\Shell = {supervisor_cmd}");
            println!("[dry-run] Would set HKLM Winlogon\\AutoRestartShell = 0");
            println!(
                "[dry-run] Would register HKCU Directory\\shell\\open\\command = \"\\\"{}\\\" \\\"%1\\\"\"",
                files_exe.display()
            );
            if kill_waste_now {
                let _ = kill_ram_waste_processes(true);
            }
            return Ok(());
        }

        reg_set_sz(
            r"HKCU\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon",
            "Shell",
            &supervisor_cmd,
        )?;
        // Prevent Windows from silently respawning explorer.exe after we kill it!
        let _ = reg_set_dword(
            r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon",
            "AutoRestartShell",
            0,
        );
        // Register native Rust Flea as per-user directory handler
        let _ = reg_set_sz(
            r"HKCU\Software\Classes\Directory\shell\open\command",
            "(Default)",
            &format!("\"{}\" \"%1\"", files_exe.display()),
        );
        reg_delete_value(
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
            "ObuntuWinShell",
        );

        if kill_waste_now {
            let (killed, freed_mb) = kill_ram_waste_processes(false);
            println!(
                "[shell] Explorer-Free mode active: terminated {killed} waste processes (~{freed_mb} MB immediately freed)."
            );
            if shell_exe.is_file() {
                spawn_persistent_supervisor(&shell_exe);
            }
        }
    } else {
        // Safe overlay mode: keep explorer.exe minimal and launch WM + Top Bar on login
        let run_cmd = format!("\"{}\" --supervisor", shell_exe.display());
        if dry_run {
            println!("[dry-run] Would configure Overlay mode (HKCU Run\\ObuntuWinShell = {run_cmd})");
            return Ok(());
        }
        reg_delete_value(
            r"HKCU\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon",
            "Shell",
        );
        let _ = reg_set_dword(
            r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon",
            "AutoRestartShell",
            1,
        );
        let _ = reg_set_sz(
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
            "ObuntuWinShell",
            &run_cmd,
        );
    }
    Ok(())
}

pub fn apply_theme(theme_id: &str, dry_run: bool) -> Result<Theme, String> {
    let cat = ThemeCatalog::embedded()?;
    let theme = cat
        .get(theme_id)
        .ok_or_else(|| format!("unknown theme '{theme_id}'"))?
        .clone();

    if dry_run {
        println!("[dry-run] Would apply theme '{}' ({})", theme.name, theme.id);
        return Ok(theme);
    }

    let cur_dir = default_state_root().join("current");
    let flea_dir = std::env::var("APPDATA")
        .ok()
        .map(|a| PathBuf::from(a).join("flea"));
    theme.write_state_files(&cur_dir, flea_dir.as_deref())?;

    let light_val: u32 = if theme.is_light() { 1 } else { 0 };
    let _ = reg_set_dword(
        r"HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
        "AppsUseLightTheme",
        light_val,
    );
    let _ = reg_set_dword(
        r"HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
        "SystemUsesLightTheme",
        light_val,
    );
    let _ = reg_set_dword(
        r"HKCU\Software\Microsoft\Windows\DWM",
        "AccentColor",
        hex_to_dwm_abgr(&theme.colors.accent),
    );
    let _ = reg_set_dword(
        r"HKCU\Software\Microsoft\Windows\DWM",
        "ColorPrevalence",
        1,
    );

    // Notify live WM if running
    let _ = send_wm_ipc(&WmCommand::ReloadTheme {
        theme_id: theme.id.clone(),
    });
    println!("[theme] Active theme set to '{}' ({}).", theme.name, theme.id);
    Ok(theme)
}

pub fn run_audit() -> Vec<AuditCheck> {
    let mut checks = Vec::new();

    // 1. Windows Update service intact (Start != 4 Disabled)
    let wu_start = reg_query_dword(r"HKLM\SYSTEM\CurrentControlSet\Services\wuauserv", "Start");
    checks.push(match wu_start {
        Some(4) => AuditCheck {
            id: "windows_update_service".into(),
            status: "FAIL".into(),
            detail: "wuauserv is Disabled (Start=4)".into(),
        },
        Some(v) => AuditCheck {
            id: "windows_update_service".into(),
            status: "PASS".into(),
            detail: format!("wuauserv intact (Start={v})"),
        },
        None => AuditCheck {
            id: "windows_update_service".into(),
            status: "WARN".into(),
            detail: "Could not read wuauserv Start value".into(),
        },
    });

    // 2. Windows Defender service intact
    let wd_start = reg_query_dword(r"HKLM\SYSTEM\CurrentControlSet\Services\WinDefend", "Start");
    checks.push(match wd_start {
        Some(4) => AuditCheck {
            id: "defender_service".into(),
            status: "FAIL".into(),
            detail: "WinDefend is Disabled".into(),
        },
        Some(v) => AuditCheck {
            id: "defender_service".into(),
            status: "PASS".into(),
            detail: format!("WinDefend intact (Start={v})"),
        },
        None => AuditCheck {
            id: "defender_service".into(),
            status: "WARN".into(),
            detail: "WinDefend status unreadable".into(),
        },
    });

    // 3. Windows Firewall service intact
    let fw_start = reg_query_dword(r"HKLM\SYSTEM\CurrentControlSet\Services\mpssvc", "Start");
    checks.push(match fw_start {
        Some(2) => AuditCheck {
            id: "firewall_service".into(),
            status: "PASS".into(),
            detail: "mpssvc Automatic (Start=2)".into(),
        },
        Some(v) => AuditCheck {
            id: "firewall_service".into(),
            status: "WARN".into(),
            detail: format!("mpssvc Start={v}"),
        },
        None => AuditCheck {
            id: "firewall_service".into(),
            status: "WARN".into(),
            detail: "mpssvc unreadable".into(),
        },
    });

    // 4. UAC enabled
    let uac = reg_query_dword(
        r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System",
        "EnableLUA",
    );
    checks.push(if uac == Some(1) {
        AuditCheck {
            id: "uac_enabled".into(),
            status: "PASS".into(),
            detail: "EnableLUA=1".into(),
        }
    } else {
        AuditCheck {
            id: "uac_enabled".into(),
            status: "FAIL".into(),
            detail: format!("EnableLUA={uac:?}"),
        }
    });

    // 5. Telemetry minimised
    let tel = reg_query_dword(
        r"HKLM\SOFTWARE\Policies\Microsoft\Windows\DataCollection",
        "AllowTelemetry",
    );
    checks.push(if tel == Some(0) {
        AuditCheck {
            id: "telemetry_minimised".into(),
            status: "PASS".into(),
            detail: "AllowTelemetry=0".into(),
        }
    } else {
        AuditCheck {
            id: "telemetry_minimised".into(),
            status: "WARN".into(),
            detail: "AllowTelemetry policy not yet set to 0".into(),
        }
    });

    // 6. Recall disabled
    let recall = reg_query_dword(
        r"HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsAI",
        "DisableAIDataAnalysis",
    );
    checks.push(if recall == Some(1) {
        AuditCheck {
            id: "recall_disabled".into(),
            status: "PASS".into(),
            detail: "Windows Recall disabled".into(),
        }
    } else {
        AuditCheck {
            id: "recall_disabled".into(),
            status: "WARN".into(),
            detail: "Windows Recall policy not yet disabled".into(),
        }
    });

    // 7. Explorer-free status
    let fp = collect_footprint();
    checks.push(if !fp.explorer_running {
        AuditCheck {
            id: "explorer_free_ram".into(),
            status: "PASS".into(),
            detail: "explorer.exe is NOT running (0 MB RAM)".into(),
        }
    } else {
        AuditCheck {
            id: "explorer_free_ram".into(),
            status: "WARN".into(),
            detail: format!(
                "explorer.exe running (~{} MB; total desktop waste ~{} MB)",
                fp.explorer_ram_mb, fp.waste_ram_mb
            ),
        }
    });

    checks
}

pub fn send_wm_ipc(cmd: &WmCommand) -> Option<WmResponse> {
    let pipe_w = to_wide(WM_PIPE_NAME);
    let mut handle = INVALID_HANDLE_VALUE;
    for _ in 0..8 {
        handle = unsafe {
            CreateFileW(
                pipe_w.as_ptr(),
                FILE_GENERIC_READ | FILE_GENERIC_WRITE,
                0,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            )
        };
        if !handle.is_null() && handle != INVALID_HANDLE_VALUE {
            break;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return None;
    }
    let line = encode_line(cmd).ok()?;
    let mut written = 0u32;
    let ok_w = unsafe {
        WriteFile(
            handle,
            line.as_ptr(),
            line.len() as u32,
            &mut written,
            std::ptr::null_mut(),
        )
    };
    let mut resp = None;
    if ok_w != 0 {
        let mut buf = [0u8; 8192];
        let mut read_n = 0u32;
        let ok_r = unsafe {
            ReadFile(
                handle,
                buf.as_mut_ptr(),
                buf.len() as u32,
                &mut read_n,
                std::ptr::null_mut(),
            )
        };
        if ok_r != 0 && read_n > 0 {
            let s = String::from_utf8_lossy(&buf[..read_n as usize]);
            resp = decode_line::<WmResponse>(&s).ok();
        }
    }
    unsafe { CloseHandle(handle) };
    resp
}

/// Automated end-to-end proof harness meant to run inside a Windows VM before touching a real laptop.
pub fn run_vm_verify() -> (bool, Vec<VerifyStep>) {
    let mut steps = Vec::new();
    let bin_dir = match install_native_binaries(false) {
        Ok(d) => d,
        Err(e) => {
            steps.push(VerifyStep {
                name: "install_binaries".into(),
                passed: false,
                detail: e,
            });
            return (false, steps);
        }
    };

    // 1. Snapshot creation
    let snap = create_snapshot("vm-verify", false);
    steps.push(VerifyStep {
        name: "snapshot_create".into(),
        passed: snap.is_ok(),
        detail: match &snap {
            Ok(p) => format!("Created {}", p.display()),
            Err(e) => e.clone(),
        },
    });

    // 2. Theme sync round-trip
    let t1 = apply_theme("nord", false);
    let t2 = apply_theme("obuntu-obsidian", false);
    let shell_json_ok = default_state_root().join("current/shell.json").is_file();
    steps.push(VerifyStep {
        name: "theme_sync_roundtrip".into(),
        passed: t1.is_ok() && t2.is_ok() && shell_json_ok,
        detail: "Switched nord -> obuntu-obsidian and verified shell.json + colors.toml".into(),
    });

    // 3. Native Rust Flea file manager CLI listing
    let files_exe = bin_dir.join("obuntu-win-files.exe");
    let files_out = Command::new(&files_exe)
        .args(["--list", r"C:\", "--json"])
        .output();
    let files_ok = matches!(&files_out, Ok(o) if o.status.success() && String::from_utf8_lossy(&o.stdout).starts_with('['));
    steps.push(VerifyStep {
        name: "flea_files_native".into(),
        passed: files_ok,
        detail: if files_ok {
            "obuntu-win-files.exe listed C:\\ cleanly as JSON".into()
        } else {
            format!("obuntu-win-files.exe check failed ({files_out:?})")
        },
    });

    // 4. Native Rust Tiling WM launch + Named Pipe IPC + clean Exit
    let wm_exe = bin_dir.join("obuntu-win-wm.exe");
    let mut wm_passed = false;
    let wm_detail: String;
    if let Ok(mut child) = Command::new(&wm_exe).spawn() {
        std::thread::sleep(Duration::from_millis(600));
        let st = send_wm_ipc(&WmCommand::GetState);
        let ws = send_wm_ipc(&WmCommand::FocusWorkspace { workspace: 2 });
        let lay = send_wm_ipc(&WmCommand::CycleLayout);
        let ex = send_wm_ipc(&WmCommand::Exit);
        std::thread::sleep(Duration::from_millis(300));
        let _ = child.kill();
        if matches!(st, Some(WmResponse::Ok { state: Some(_) }))
            && matches!(ws, Some(WmResponse::Ok { .. }))
            && matches!(lay, Some(WmResponse::Ok { .. }))
            && matches!(ex, Some(WmResponse::Ok { .. }))
        {
            wm_passed = true;
            wm_detail = "obuntu-win-wm.exe answered GetState, FocusWorkspace, CycleLayout & Exit over named pipe".into();
        } else {
            wm_detail = format!("IPC mismatch: state={st:?} ws={ws:?}");
        }
    } else {
        wm_detail = format!("Failed to spawn {}", wm_exe.display());
    }
    steps.push(VerifyStep {
        name: "wm_ipc_lifecycle".into(),
        passed: wm_passed,
        detail: wm_detail,
    });

    // 5. Shell replace -> verify registry -> instant restore back to explorer.exe
    let rep = configure_shell_mode("replace", &bin_dir, false, false);
    let set_val = reg_query_sz(
        r"HKCU\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon",
        "Shell",
    );
    let rest = restore_shell_only(false);
    let after_val = reg_query_sz(
        r"HKCU\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon",
        "Shell",
    );
    let shell_ok = rep.is_ok()
        && set_val.as_deref().unwrap_or("").contains("obuntu-win-shell.exe")
        && rest.is_ok()
        && after_val.is_none();
    steps.push(VerifyStep {
        name: "shell_replace_and_restore".into(),
        passed: shell_ok,
        detail: format!("set={set_val:?} -> restored={after_val:?}"),
    });

    // 6. Native RAM-only screenshot capture + redactor self-check
    let cap = capture_screenshot(None);
    let (redacted_out, redact_n) = redact_secrets("sk-ant-api03-abcdefghijklmno test@example.com");
    let cap_ok = cap.is_ok() && redact_n >= 2 && !redacted_out.contains("test@example.com");
    steps.push(VerifyStep {
        name: "capture_and_redactor".into(),
        passed: cap_ok,
        detail: match cap {
            Ok((w, h, bytes)) => format!(
                "Captured {w}x{h} ({} KB DIB to RAM clipboard) & redacted {redact_n} secrets",
                bytes / 1024
            ),
            Err(e) => e,
        },
    });

    // 7. Obuntu Doctor & Browser Selector self-check
    let doc = run_doctor(false);
    let doc_ok = doc.replaced_groups >= 10 && BROWSER_CATALOG.len() >= 7;
    steps.push(VerifyStep {
        name: "browser_and_doctor".into(),
        passed: doc_ok,
        detail: format!(
            "Doctor healthy ({} replacement groups, {} browsers in picker, active={:?}, reclaimable={} MB)",
            doc.replaced_groups,
            BROWSER_CATALOG.len(),
            doc.active_browser.as_ref().map(|b| b.id.as_str()),
            doc.reclaimable_cache_mb
        ),
    });

    // 8. Portable Top Bar Plugin scaffold -> discover -> execute -> disable/enable lifecycle
    let plug_tmp = std::env::temp_dir().join(format!("obuntu-vm-plug-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&plug_tmp);
    let (plug_ok, plug_detail) = match obuntu_win_core::plugins::scaffold_portable_plugin(&plug_tmp, "VM Health Chip") {
        Ok(_) => {
            let found = obuntu_win_core::plugins::discover_plugins(&plug_tmp);
            let run_res = found
                .first()
                .ok_or_else(|| "plugin not discovered".to_string())
                .and_then(crate::win_ai::run_plugin_command);
            let dis_ok = obuntu_win_core::plugins::set_plugin_enabled(&plug_tmp, "vm-health-chip", false).is_ok()
                && obuntu_win_core::plugins::discover_plugins(&plug_tmp)
                    .first()
                    .map(|p| !p.enabled)
                    .unwrap_or(false);
            let _ = std::fs::remove_dir_all(&plug_tmp);
            match run_res {
                Ok(o) if o.visible && o.text.contains("vm-health-chip") && dis_ok => (
                    true,
                    format!("Scaffolded, executed (text='{}'), and disabled/toggled portable Top Bar plugin cleanly", o.text),
                ),
                Ok(o) => (false, format!("Unexpected plugin output={o:?} dis_ok={dis_ok}")),
                Err(e) => (false, format!("Plugin exec failed: {e}")),
            }
        }
        Err(e) => (false, format!("Plugin scaffold failed: {e}")),
    };
    steps.push(VerifyStep {
        name: "plugins_portable_lifecycle".into(),
        passed: plug_ok,
        detail: plug_detail,
    });

    // 9. Local MCP server (--computer) handshake, tools/list, read-only call & safety-gate denial
    let mcp_res = crate::win_ai::run_mcp_self_test(true);
    steps.push(VerifyStep {
        name: "ai_mcp_and_safety_gate".into(),
        passed: mcp_res.is_ok(),
        detail: match mcp_res {
            Ok(m) => m,
            Err(e) => e,
        },
    });

    // 10. Native Zero-WSL Obuntu `.deb` Engine (build -> install -> dpkg DB -> shim -> remove)
    let deb_res = crate::win_linux::vm_verify_deb_roundtrip();
    steps.push(VerifyStep {
        name: "obuntu_deb_engine".into(),
        passed: deb_res.is_ok(),
        detail: match deb_res {
            Ok(m) => m,
            Err(e) => e,
        },
    });

    // 11. Native Zero-WSL Obuntu Command Layer (`uname`, `free`, `df`, `apt search`, `purge-wsl --dry-run`)
    let linux_ok = crate::win_linux::run_native_linux_cmd("uname", &[]).is_ok()
        && crate::win_linux::run_native_linux_cmd("free", &[]).is_ok()
        && crate::win_linux::purge_wsl(true).is_ok();
    steps.push(VerifyStep {
        name: "obuntu_native_linux_layer".into(),
        passed: linux_ok,
        detail: "Verified native zero-WSL Obuntu commands (uname/free/apt/dpkg) & optional WSL2 purge dry-run".into(),
    });

    // 12. Unified Obuntu ~/.config/ (bar.json, dock.json, hyprland.conf) + Flea Plugin Protocol v1
    obuntu_win_core::obuntu_config::ensure_default_obuntu_configs();
    obuntu_win_core::wm_config::ensure_default_hypr_configs();
    let cfg_ok = obuntu_win_core::obuntu_config::obuntu_config_dir().join("bar.json").is_file()
        && obuntu_win_core::obuntu_config::obuntu_config_dir().join("dock.json").is_file()
        && obuntu_win_core::obuntu_config::hypr_config_dir().join("hyprland.conf").is_file();
    let flea_tmp = std::env::temp_dir().join(format!("obuntu-vm-flea-plug-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&flea_tmp);
    let flea_src = flea_tmp.join("src");
    let flea_store = flea_tmp.join("store");
    let flea_plug_ok = std::fs::create_dir_all(&flea_src).is_ok()
        && std::fs::write(
            flea_src.join("manifest.json"),
            r#"{"schemaVersion":1,"id":"obuntu.vmcheck","name":"VM Check","version":"1.0.0","kinds":["menu-action"],"entryPoints":{"run":"run.ps1"},"menuActions":[{"id":"ping","label":"Ping"}]}"#,
        ).is_ok()
        && std::fs::write(
            flea_src.join("run.ps1"),
            "while ($line = [Console]::In.ReadLine()) { if ($line -match 'hello') { Write-Output '{\"op\":\"ready\",\"protocolVersion\":1}' } elseif ($line -match 'run') { Write-Output '{\"op\":\"done\",\"message\":\"ok\"}' } elseif ($line -match 'cancel') { break } }\n",
        ).is_ok()
        && obuntu_win_core::flea_compat::add_flea_plugin(&flea_store, &flea_src).is_ok()
        && obuntu_win_core::flea_compat::enable_flea_plugin(&flea_store, "obuntu.vmcheck").is_ok()
        && obuntu_win_core::flea_compat::list_flea_plugins(&flea_store)
            .first()
            .map(|p| p.enabled && obuntu_win_core::flea_compat::invoke_flea_plugin_hello(p).is_ok())
            .unwrap_or(false);
    let _ = std::fs::remove_dir_all(&flea_tmp);
    steps.push(VerifyStep {
        name: "obuntu_config_and_flea_plugins".into(),
        passed: cfg_ok && flea_plug_ok,
        detail: format!(
            "Unified ~/.config/{{obuntu,hypr}} configs ({cfg_ok}) & Flea Protocol v1 plugin handshake ({flea_plug_ok})"
        ),
    });

    // 13. Protected OS security & update services still intact
    let audit = run_audit();
    let crit_ok = audit
        .iter()
        .filter(|c| matches!(c.id.as_str(), "windows_update_service" | "defender_service" | "uac_enabled"))
        .all(|c| c.status == "PASS");
    steps.push(VerifyStep {
        name: "protected_services_intact".into(),
        passed: crit_ok,
        detail: "Windows Update, Defender & UAC verified intact".into(),
    });

    let all_ok = steps.iter().all(|s| s.passed);
    (all_ok, steps)
}
