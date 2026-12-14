use std::collections::HashSet;
use std::env;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

// Linux O_NOFOLLOW constant (arch-specific: x86_64 = 0o400000, aarch64 = 0o100000).
#[cfg(target_arch = "aarch64")]
pub const O_NOFOLLOW: i32 = 0o100000;
#[cfg(not(target_arch = "aarch64"))]
pub const O_NOFOLLOW: i32 = 0o400000;

/// Resolves the private 0700 per-user runtime directory matching Python `get_runtime_dir()`.
pub fn runtime_dir(create: bool) -> Option<PathBuf> {
    let base = if let Ok(xdg) = env::var("XDG_RUNTIME_DIR") {
        let p = PathBuf::from(xdg.trim());
        if !xdg.trim().is_empty() && p.is_dir() {
            Some(p.join("obuntu").join("computer"))
        } else {
            None
        }
    } else {
        None
    };

    let dir = base.or_else(|| {
        let uid = current_uid()?;
        let ru = PathBuf::from(format!("/run/user/{uid}"));
        if ru.is_dir() {
            return Some(ru.join("obuntu").join("computer"));
        }
        let state_base = env::var("XDG_STATE_HOME")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                env::var("HOME")
                    .ok()
                    .filter(|s| !s.trim().is_empty())
                    .map(|h| PathBuf::from(h).join(".local/state"))
            })?;
        Some(state_base.join("obuntu").join("computer-run"))
    })?;

    if create {
        let _ = fs::create_dir_all(&dir);
        let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    }
    Some(dir)
}

pub fn current_uid() -> Option<u32> {
    let status = fs::read_to_string("/proc/self/status").ok()?;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("Uid:") {
            return rest.split_whitespace().next()?.parse::<u32>().ok();
        }
    }
    None
}

pub fn is_regular_file(path: &Path) -> bool {
    match fs::symlink_metadata(path) {
        Ok(m) => m.file_type().is_file(),
        Err(_) => false,
    }
}

pub fn atomic_write_0600(dest: &Path, content: &[u8]) -> io::Result<()> {
    let pid = std::process::id();
    let tid = format!("{:?}", std::thread::current().id())
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>();
    let name = dest
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    let tmp = dest.with_file_name(format!(".{name}.{pid}.{tid}.tmp"));
    let _ = fs::remove_file(&tmp);

    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(O_NOFOLLOW)
        .open(&tmp)?;
    if let Err(e) = file.write_all(content) {
        drop(file);
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    drop(file);
    if let Err(e) = fs::rename(&tmp, dest) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

pub fn is_quickshell_pid(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    fs::read_to_string(format!("/proc/{pid}/comm"))
        .map(|s| s.trim() == "quickshell")
        .unwrap_or(false)
}

pub fn quickshell_pids() -> HashSet<u32> {
    let mut out = HashSet::new();
    let Ok(entries) = fs::read_dir("/proc") else {
        return out;
    };
    for ent in entries.flatten() {
        let name = ent.file_name();
        let Some(s) = name.to_str() else { continue };
        if let Ok(pid) = s.parse::<u32>() {
            if is_quickshell_pid(pid) {
                out.insert(pid);
            }
        }
    }
    out
}

pub fn hypr_socket_path() -> Option<PathBuf> {
    let sig = env::var("HYPRLAND_INSTANCE_SIGNATURE").ok()?;
    let sig = sig.trim();
    if sig.is_empty() {
        return None;
    }
    let xdg = env::var("XDG_RUNTIME_DIR").unwrap_or_default();
    if !xdg.trim().is_empty() {
        let p = PathBuf::from(xdg.trim()).join("hypr").join(sig).join(".socket.sock");
        if p.exists() {
            return Some(p);
        }
    }
    let fallback = PathBuf::from("/tmp/hypr").join(sig).join(".socket.sock");
    fallback.exists().then_some(fallback)
}

pub fn hypr_request(cmd: &str) -> Option<String> {
    let sock = hypr_socket_path()?;
    let mut stream = UnixStream::connect(sock).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(350)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(350)));
    stream.write_all(cmd.as_bytes()).ok()?;
    let mut buf = String::new();
    let _ = stream.read_to_string(&mut buf);
    Some(buf)
}

pub fn hypr_cursor_pos() -> Option<(i32, i32)> {
    let raw = hypr_request("j/cursorpos")?;
    let val: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let x = val.get("x")?.as_i64()? as i32;
    let y = val.get("y")?.as_i64()? as i32;
    Some((x, y))
}
