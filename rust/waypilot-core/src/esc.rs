use crate::runtime::{O_NOFOLLOW, atomic_write_0600, is_regular_file, runtime_dir};
use std::fs::{self, OpenOptions};
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// True while `agent-typing` (an expiry in ms since the epoch, written by Pilot's actuator) is in the future.
fn agent_typing(dir: &Path, now_ms: u64) -> bool {
    let p = dir.join("agent-typing");
    if !is_regular_file(&p) {
        return false;
    }
    let mut s = String::new();
    let ok = OpenOptions::new()
        .read(true)
        .custom_flags(O_NOFOLLOW)
        .open(&p)
        .and_then(|mut f| f.read_to_string(&mut s))
        .is_ok();
    ok && s.trim().parse::<u64>().map(|until| now_ms <= until).unwrap_or(false)
}

fn trigger_stop(dir: &Path, reason: &str) -> Result<(), String> {
    let ms = now_unix_ms();
    let ts_sec = (ms as f64) / 1000.0;

    let abort_json = serde_json::json!({
        "ts": ts_sec,
        "reason": reason,
    })
    .to_string()
        + "\n";
    atomic_write_0600(&dir.join("abort"), abort_json.as_bytes())
        .map_err(|e| format!("write abort failed: {e}"))?;

    for f in [
        "last-esc",
        "pause",
        "active",
        "confirm.req.json",
        "confirm.resp.json",
    ] {
        let _ = fs::remove_file(dir.join(f));
    }

    let hud_json = serde_json::json!({
        "ts": ts_sec,
        "active": false,
        "status": "idle",
        "capturing": false,
        "model": "",
        "caption": "",
        "step": 0,
        "max_steps": 0,
        "target": null,
        "target_label": "",
        "ripple": null,
        "confirm": null,
    })
    .to_string();
    atomic_write_0600(&dir.join("hud.json"), hud_json.as_bytes())
        .map_err(|e| format!("write hud.json failed: {e}"))?;
    Ok(())
}

fn acquire_lock_bounded(lock_file: &fs::File, max_wait: Duration) {
    let deadline = Instant::now() + max_wait;
    loop {
        if lock_file.try_lock().is_ok() {
            return;
        }
        if Instant::now() >= deadline {
            // Emergency stop must never deadlock if another holder stalls
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
}

pub fn run_esc(stop_only: bool) -> Result<(), String> {
    let Some(dir) = runtime_dir(stop_only) else {
        return Ok(());
    };

    // Fast lockless no-op whenever no computer-control session is active
    if !stop_only && !is_regular_file(&dir.join("active")) {
        return Ok(());
    }

    let dir = if stop_only {
        dir
    } else {
        runtime_dir(true).ok_or_else(|| "cannot resolve runtime dir".to_string())?
    };

    let lock_path = dir.join(".esc.lock");
    let lock_file = OpenOptions::new()
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(O_NOFOLLOW)
        .open(&lock_path)
        .map_err(|e| format!("open .esc.lock failed: {e}"))?;
    acquire_lock_bounded(&lock_file, Duration::from_millis(500));

    if stop_only {
        return trigger_stop(&dir, "Emergency stop (Super+Shift+Escape)");
    }

    // Re-check active inside lock so triple-Escape never leaves a stale last-esc after stop
    if !is_regular_file(&dir.join("active")) {
        return Ok(());
    }

    let now_ms = now_unix_ms();
    // Pilot's own wtype keystrokes: wtype's keymap puts the first typed key on keycode 9, which
    // Hyprland's `bindn = , Escape` reports as Escape. Ignore Escape until agent-typing expires.
    if agent_typing(&dir, now_ms) {
        return Ok(());
    }
    let last_path = dir.join("last-esc");
    let prev_ms: u64 = OpenOptions::new()
        .read(true)
        .custom_flags(O_NOFOLLOW)
        .open(&last_path)
        .ok()
        .and_then(|mut f| {
            let mut s = String::new();
            f.read_to_string(&mut s).ok()?;
            let t = s.trim();
            if t.is_ascii() && !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()) {
                t.parse::<u64>().ok()
            } else {
                t.parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite() && *v >= 0.0)
                    .map(|v| (v * 1000.0) as u64)
            }
        })
        .unwrap_or(0);

    if prev_ms > 0 && now_ms >= prev_ms && (now_ms - prev_ms) <= 600 {
        trigger_stop(&dir, "Double-Escape (Esc Esc) emergency stop")
    } else {
        atomic_write_0600(&last_path, format!("{now_ms}\n").as_bytes())
            .map_err(|e| format!("write last-esc failed: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_typing_expiry() {
        let d = std::env::temp_dir().join(format!("wp-esc-test-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        assert!(!agent_typing(&d, 1000));
        fs::write(d.join("agent-typing"), "2000\n").unwrap();
        assert!(agent_typing(&d, 1500));
        assert!(agent_typing(&d, 2000));
        assert!(!agent_typing(&d, 2001));
        fs::write(d.join("agent-typing"), "garbage").unwrap();
        assert!(!agent_typing(&d, 1));
        let _ = fs::remove_dir_all(&d);
    }
}
