//! `obuntu-ai-usage --json --paid`: one chip per paid account.
//!
//! The snapshot is `{generated_at, providers: [...]}` (a bare list is accepted
//! too). Each provider row may carry `account: {id, label, provider}`,
//! `remaining_pct`, `resets_in` (seconds), `resets_at`, `level`, `paid`,
//! `exact`, `rate_limited`, `tightest`.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UsageChip {
    /// Provider row id, e.g. "claude-sub" or "claude-sub@work".
    pub id: String,
    /// Short label: "Claude · Work".
    pub label: String,
    pub remaining_pct: Option<f64>,
    pub resets_in: Option<u64>,
    pub resets_at: Option<String>,
    /// "ok" | "warn" | "critical" | "none" (as the backend says), or derived.
    pub level: String,
    pub exact: bool,
    pub limited: bool,
    pub signed_in: bool,
    /// Which window is tightest ("5-hour", "Weekly"...).
    pub window: Option<String>,
}

fn rows(v: &Value) -> Vec<Value> {
    match v {
        Value::Array(a) => a.clone(),
        Value::Object(o) => o
            .get("providers")
            .or_else(|| o.get("rows"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// Parse a usage snapshot into chips: paid rows only (rows with `paid: false`,
/// `kind: "local"` or `unlimited: true` are dropped).
pub fn parse_usage(v: &Value) -> Vec<UsageChip> {
    let mut out = Vec::new();
    for r in rows(v) {
        let Some(o) = r.as_object() else { continue };
        let s = |k: &str| o.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        if o.get("paid").and_then(Value::as_bool) == Some(false)
            || s("kind") == "local"
            || o.get("unlimited").and_then(Value::as_bool) == Some(true)
        {
            continue;
        }
        let short = {
            let sh = s("short");
            if sh.is_empty() { s("label") } else { sh }
        };
        let acct = o.get("account").and_then(Value::as_object);
        let acct_label = acct.and_then(|a| a.get("label")).and_then(Value::as_str).unwrap_or("");
        let acct_default = acct.and_then(|a| a.get("default")).and_then(Value::as_bool).unwrap_or(true);
        let label = if !acct_label.is_empty() && !acct_default && !short.contains(acct_label) {
            format!("{short} · {acct_label}")
        } else if short.is_empty() {
            s("id")
        } else {
            short
        };
        let remaining_pct = o.get("remaining_pct").and_then(Value::as_f64);
        let level = {
            let l = s("level");
            if !l.is_empty() {
                l
            } else {
                match remaining_pct {
                    None => "none".into(),
                    Some(p) if p <= 10.0 => "critical".into(),
                    Some(p) if p <= 25.0 => "warn".into(),
                    Some(_) => "ok".into(),
                }
            }
        };
        let signed_in = o
            .get("signed_in")
            .and_then(Value::as_bool)
            .unwrap_or_else(|| o.get("available").and_then(Value::as_bool).unwrap_or(true));
        out.push(UsageChip {
            id: s("id"),
            label,
            remaining_pct,
            resets_in: o.get("resets_in").and_then(Value::as_f64).map(|f| f.max(0.0) as u64),
            resets_at: o.get("resets_at").and_then(Value::as_str).map(str::to_string),
            level,
            exact: o.get("exact").and_then(Value::as_bool).unwrap_or(false),
            limited: o.get("rate_limited").map_or(false, |v| !v.is_null() && v != &Value::Bool(false)),
            signed_in,
            window: o.get("tightest").and_then(Value::as_str).map(str::to_string),
        });
    }
    out
}

/// "3h 20m", "45m", "2d 4h", "now".
pub fn fmt_duration(secs: u64) -> String {
    if secs < 60 {
        return "now".into();
    }
    let m = secs / 60;
    let (d, h, mm) = (m / 1440, (m % 1440) / 60, m % 60);
    if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 {
        format!("{h}h {mm:02}m")
    } else {
        format!("{mm}m")
    }
}

impl UsageChip {
    /// "62% · resets 3h 20m" / "signed out" / "no data".
    pub fn summary(&self) -> String {
        if !self.signed_in {
            return "signed out".into();
        }
        let mut s = match self.remaining_pct {
            Some(p) => format!("{}{:.0}%", if self.exact { "" } else { "~" }, p),
            None => "no data".into(),
        };
        if let Some(r) = self.resets_in {
            s.push_str(" · resets ");
            s.push_str(&fmt_duration(r));
        }
        s
    }
}
