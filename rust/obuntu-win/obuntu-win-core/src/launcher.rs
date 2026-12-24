//! Fast fuzzy launcher scoring, built-in Obuntu actions, and safe expression calculator
//! (`= 12 * 34 + 5`) for `obuntu-win-shell.exe`'s native `Alt+Space` command palette.

use crate::theme::ThemeCatalog;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteAction {
    LaunchFile(String),
    SwitchTheme(String),
    BuiltIn(String),
    CopyCalcResult(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteItem {
    pub title: String,
    pub subtitle: String,
    pub category: String,
    pub action: PaletteAction,
}

/// Returns a subsequence fuzzy score (higher is better), or `None` if no match.
pub fn fuzzy_score(query: &str, candidate: &str) -> Option<i32> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return Some(1);
    }
    let c = candidate.to_ascii_lowercase();
    if c == q {
        return Some(10_000);
    }
    if c.starts_with(&q) {
        return Some(5_000 - c.len() as i32);
    }
    if let Some(pos) = c.find(&q) {
        return Some(2_500 - pos as i32 * 10 - c.len() as i32);
    }

    let mut score = 0i32;
    let mut prev_match: Option<usize> = None;
    let mut c_chars = c.char_indices();
    for qc in q.chars() {
        let mut found = None;
        for (idx, cc) in c_chars.by_ref() {
            if cc == qc {
                found = Some(idx);
                break;
            }
        }
        let idx = found?;
        score += 10;
        if let Some(prev) = prev_match {
            if idx == prev + 1 {
                score += 15; // consecutive run bonus
            }
        }
        if idx == 0 || matches!(c.as_bytes().get(idx.wrapping_sub(1)), Some(b' ' | b'-' | b'_' | b':')) {
            score += 20; // word boundary bonus
        }
        prev_match = Some(idx);
    }
    Some(score - c.len() as i32)
}

/// Safe recursive-descent arithmetic evaluator for `=2+2*10` calculator queries.
pub fn eval_calc(expr: &str) -> Option<f64> {
    let s = expr.trim().strip_prefix('=').unwrap_or(expr.trim());
    if s.is_empty() {
        return None;
    }
    let tokens = tokenize(s)?;
    let mut pos = 0usize;
    let val = parse_expr(&tokens, &mut pos)?;
    if pos == tokens.len() && val.is_finite() {
        Some(val)
    } else {
        None
    }
}

#[derive(Debug, Clone, Copy)]
enum Tok {
    Num(f64),
    Plus,
    Minus,
    Star,
    Slash,
    LParen,
    RParen,
}

fn tokenize(s: &str) -> Option<Vec<Tok>> {
    let bytes = s.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();
    while i < bytes.len() {
        match bytes[i] {
            b' ' | b'\t' => i += 1,
            b'+' => {
                out.push(Tok::Plus);
                i += 1;
            }
            b'-' => {
                out.push(Tok::Minus);
                i += 1;
            }
            b'*' => {
                out.push(Tok::Star);
                i += 1;
            }
            b'/' => {
                out.push(Tok::Slash);
                i += 1;
            }
            b'(' => {
                out.push(Tok::LParen);
                i += 1;
            }
            b')' => {
                out.push(Tok::RParen);
                i += 1;
            }
            b'0'..=b'9' | b'.' => {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                    i += 1;
                }
                let n: f64 = s[start..i].parse().ok()?;
                out.push(Tok::Num(n));
            }
            _ => return None,
        }
    }
    Some(out)
}

fn parse_expr(t: &[Tok], pos: &mut usize) -> Option<f64> {
    let mut left = parse_term(t, pos)?;
    while let Some(tok) = t.get(*pos) {
        match tok {
            Tok::Plus => {
                *pos += 1;
                left += parse_term(t, pos)?;
            }
            Tok::Minus => {
                *pos += 1;
                left -= parse_term(t, pos)?;
            }
            _ => break,
        }
    }
    Some(left)
}

fn parse_term(t: &[Tok], pos: &mut usize) -> Option<f64> {
    let mut left = parse_factor(t, pos)?;
    while let Some(tok) = t.get(*pos) {
        match tok {
            Tok::Star => {
                *pos += 1;
                left *= parse_factor(t, pos)?;
            }
            Tok::Slash => {
                *pos += 1;
                let rhs = parse_factor(t, pos)?;
                if rhs == 0.0 {
                    return None;
                }
                left /= rhs;
            }
            _ => break,
        }
    }
    Some(left)
}

fn parse_factor(t: &[Tok], pos: &mut usize) -> Option<f64> {
    match t.get(*pos)? {
        Tok::Minus => {
            *pos += 1;
            Some(-parse_factor(t, pos)?)
        }
        Tok::Plus => {
            *pos += 1;
            parse_factor(t, pos)
        }
        Tok::Num(n) => {
            *pos += 1;
            Some(*n)
        }
        Tok::LParen => {
            *pos += 1;
            let v = parse_expr(t, pos)?;
            match t.get(*pos) {
                Some(Tok::RParen) => {
                    *pos += 1;
                    Some(v)
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// Returns built-in Obuntu system & theme actions for the native command palette.
pub fn builtin_palette_items() -> Vec<PaletteItem> {
    let mut items = vec![
        PaletteItem {
            title: "Web Browser (Obuntu Choice)".into(),
            subtitle: "Launch your chosen non-Edge browser (Alt+B)".into(),
            category: "Apps".into(),
            action: PaletteAction::BuiltIn("browser".into()),
        },
        PaletteItem {
            title: "Files (Obuntu Flea)".into(),
            subtitle: "Open native Rust file manager & image viewer (Alt+E)".into(),
            category: "Apps".into(),
            action: PaletteAction::BuiltIn("files".into()),
        },
        PaletteItem {
            title: "Notes & Scratchpad (Obuntu)".into(),
            subtitle: "Native Rust text/Markdown editor — replaces Notepad (Alt+Shift+N)".into(),
            category: "Apps".into(),
            action: PaletteAction::BuiltIn("notes".into()),
        },
        PaletteItem {
            title: "Terminal".into(),
            subtitle: "Open terminal window (Alt+Enter)".into(),
            category: "Apps".into(),
            action: PaletteAction::BuiltIn("terminal".into()),
        },
        PaletteItem {
            title: "Performance & Process Killer (Obuntu)".into(),
            subtitle: "Native Rust live RAM/process monitor — replaces Task Manager (Alt+Shift+P)".into(),
            category: "System".into(),
            action: PaletteAction::BuiltIn("perf".into()),
        },
        PaletteItem {
            title: "Shortcut Cheat Sheet (Obuntu)".into(),
            subtitle: "Live keybinding reference overlay (Alt+K)".into(),
            category: "Help".into(),
            action: PaletteAction::BuiltIn("cheatsheet".into()),
        },
        PaletteItem {
            title: "Power & Session Menu (Obuntu)".into(),
            subtitle: "Lock, Sleep, Sign Out, Restart, Shut Down, Restore Explorer (Alt+Shift+E)".into(),
            category: "Session".into(),
            action: PaletteAction::BuiltIn("power".into()),
        },
        PaletteItem {
            title: "AI Control, Pilot & Local MCP (Obuntu)".into(),
            subtitle: "Toggle Computer Control, pause/stop agents, purge Windows AI (Alt+Shift+A)".into(),
            category: "AI".into(),
            action: PaletteAction::BuiltIn("ai_control".into()),
        },
        PaletteItem {
            title: "AI Crash & System Diagnostic (Obuntu Diagnose)".into(),
            subtitle: "Inspect redacted Windows Event Log crashes, shell/watchdog health & RAM".into(),
            category: "AI".into(),
            action: PaletteAction::BuiltIn("ai_diagnose".into()),
        },
        PaletteItem {
            title: "Purge Windows Built-in AI (Copilot/Recall/ClickToDo)".into(),
            subtitle: "Strip all Microsoft AI bloat while keeping Defender & updates intact".into(),
            category: "AI".into(),
            action: PaletteAction::BuiltIn("purge_windows_ai".into()),
        },
        PaletteItem {
            title: "Portable Top Bar Plugins (List / Scaffold)".into(),
            subtitle: "Manage Linux-compatible Obuntu plugins in %LOCALAPPDATA%\\Obuntu\\plugins".into(),
            category: "Plugins".into(),
            action: PaletteAction::BuiltIn("plugins".into()),
        },
        PaletteItem {
            title: "Obuntu Doctor (Health & Bloat Check)".into(),
            subtitle: "Security, RAM, browser & bloat report — replaces Get Help".into(),
            category: "Security".into(),
            action: PaletteAction::BuiltIn("doctor".into()),
        },
        PaletteItem {
            title: "Choose Browser & Purge Microsoft Edge".into(),
            subtitle: "Interactive browser selector (Zen/Brave/Firefox/LibreWolf/Chromium)".into(),
            category: "Apps".into(),
            action: PaletteAction::BuiltIn("browser_pick".into()),
        },
        PaletteItem {
            title: "Clipboard Privacy & Redactor (RAM-only)".into(),
            subtitle: "Inspect, redact secrets, or wipe clipboard (Alt+Shift+V)".into(),
            category: "Security".into(),
            action: PaletteAction::BuiltIn("clipboard".into()),
        },
        PaletteItem {
            title: "Screenshot to Clipboard (RAM-only)".into(),
            subtitle: "Capture full screen directly to RAM (replaces Snipping Tool)".into(),
            category: "Capture".into(),
            action: PaletteAction::BuiltIn("capture".into()),
        },
        PaletteItem {
            title: "Window Switcher (All Workspaces)".into(),
            subtitle: "Jump to any window across workspaces 1-9 (Alt+Tab)".into(),
            category: "Windows".into(),
            action: PaletteAction::BuiltIn("switcher".into()),
        },
        PaletteItem {
            title: "Trim Idle RAM (EmptyWorkingSet)".into(),
            subtitle: "Reclaim standby working-set RAM immediately".into(),
            category: "System".into(),
            action: PaletteAction::BuiltIn("trim_ram".into()),
        },
        PaletteItem {
            title: "Purge Replaced Windows Bloat & Caches".into(),
            subtitle: "Remove replaced Windows apps & reclaim temp/thumb caches".into(),
            category: "System".into(),
            action: PaletteAction::BuiltIn("purge_replaced".into()),
        },
        PaletteItem {
            title: "Audit: RAM Footprint & CE+ Security".into(),
            subtitle: "Run obuntu-win audit in terminal".into(),
            category: "Security".into(),
            action: PaletteAction::BuiltIn("audit".into()),
        },
        PaletteItem {
            title: "Cycle Window Layout (Dwindle / Master / Float)".into(),
            subtitle: "Switch active tiling layout".into(),
            category: "Windows".into(),
            action: PaletteAction::BuiltIn("cycle_layout".into()),
        },
        PaletteItem {
            title: "Restore Windows Explorer Shell".into(),
            subtitle: "Immediately restore explorer.exe as shell".into(),
            category: "Recovery".into(),
            action: PaletteAction::BuiltIn("restore_shell".into()),
        },
        PaletteItem {
            title: "Lock Screen".into(),
            subtitle: "Lock workstation immediately".into(),
            category: "Session".into(),
            action: PaletteAction::BuiltIn("lock".into()),
        },
        PaletteItem {
            title: "Sign Out".into(),
            subtitle: "Log off current Windows session".into(),
            category: "Session".into(),
            action: PaletteAction::BuiltIn("logoff".into()),
        },
        PaletteItem {
            title: "Restart".into(),
            subtitle: "Reboot Windows".into(),
            category: "Session".into(),
            action: PaletteAction::BuiltIn("reboot".into()),
        },
        PaletteItem {
            title: "Shut Down".into(),
            subtitle: "Power off computer".into(),
            category: "Session".into(),
            action: PaletteAction::BuiltIn("shutdown".into()),
        },
    ];

    if let Ok(catalog) = ThemeCatalog::embedded() {
        for (id, t) in catalog.themes {
            items.push(PaletteItem {
                title: format!("Theme: {}", t.name),
                subtitle: format!("Switch live Obuntu theme ({id}, {})", t.mode),
                category: "Theme".into(),
                action: PaletteAction::SwitchTheme(id),
            });
        }
    }
    items
}

/// Queries `items` and prepends a live calculator result when `query` starts with `=`.
pub fn search_palette(query: &str, items: &[PaletteItem], limit: usize) -> Vec<PaletteItem> {
    let mut results = Vec::new();
    if query.trim_start().starts_with('=') {
        if let Some(val) = eval_calc(query) {
            let formatted = if (val.fract()).abs() < 1e-9 {
                format!("{}", val as i64)
            } else {
                format!("{:.6}", val)
                    .trim_end_matches('0')
                    .trim_end_matches('.')
                    .to_string()
            };
            results.push(PaletteItem {
                title: format!("= {formatted}"),
                subtitle: "Calculator result (Enter to copy)".into(),
                category: "Calc".into(),
                action: PaletteAction::CopyCalcResult(formatted),
            });
        }
    }

    let mut scored: Vec<(i32, &PaletteItem)> = items
        .iter()
        .filter_map(|item| {
            let best = fuzzy_score(query, &item.title)
                .into_iter()
                .chain(fuzzy_score(query, &item.subtitle).map(|s| s - 50))
                .chain(fuzzy_score(query, &item.category).map(|s| s - 80))
                .max()?;
            Some((best, item))
        })
        .collect();

    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.title.cmp(&b.1.title)));
    for (_, item) in scored.into_iter().take(limit.saturating_sub(results.len())) {
        results.push(item.clone());
    }
    results
}
