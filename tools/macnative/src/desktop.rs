//! Obuntu desktop integration for Mac programs.

/// Open a URL or file the way Obuntu's own apps do: web links in the user's default
/// browser (set in Obuntu's Default apps panel), other targets in their default app.
pub fn open(target: &str) {
    let t = target.trim();
    if t.is_empty() {
        return;
    }
    let is_web = t.starts_with("http://") || t.starts_with("https://");
    let launcher = if is_web { default_browser_cmd() } else { None };
    let mut cmd = match launcher {
        Some((exe, mut args)) => {
            args.push(t.to_string());
            let mut c = std::process::Command::new(exe);
            c.args(args);
            c
        }
        None => {
            let mut c = std::process::Command::new("xdg-open");
            c.arg(t);
            c
        }
    };
    // Whatever opens (browser, another app, another Mac app) is a separate app: it must
    // not inherit this app's private Mach broker.
    for k in ["OBUNTU_MAC_IPC_RUNTIME_DIR", "OBUNTU_MAC_BROKER_FD", "OBUNTU_MAC_SPECIAL_BOOTSTRAP"] {
        cmd.env_remove(k);
    }
    let _ = cmd.stdin(std::process::Stdio::null()).spawn();
}

/// The default browser's command, from Obuntu's defaults (falls back to xdg-open).
pub fn default_browser_command() -> Option<(String, Vec<String>)> {
    default_browser_cmd()
}

fn default_browser_cmd() -> Option<(String, Vec<String>)> {
    if let Ok(out) = std::process::Command::new("obuntu-default-apps").args(["get", "browser"]).output() {
        let desktop = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if let Ok(text) = std::fs::read_to_string(&desktop) {
            let mut in_entry = false;
            for line in text.lines() {
                let l = line.trim();
                if l.starts_with('[') {
                    in_entry = l == "[Desktop Entry]";
                    continue;
                }
                if in_entry {
                    if let Some(exec) = l.strip_prefix("Exec=") {
                        let parts: Vec<String> = exec.split_whitespace().filter(|p| !p.starts_with('%')).map(String::from).collect();
                        if let Some((exe, args)) = parts.split_first() {
                            return Some((exe.clone(), args.to_vec()));
                        }
                    }
                }
            }
        }
    }
    for cand in ["/usr/local/bin/zen", "/usr/bin/zen-browser", "/usr/bin/firefox", "/usr/bin/chromium"] {
        if std::path::Path::new(cand).is_file() {
            return Some((cand.to_string(), Vec::new()));
        }
    }
    None
}
