//! JSON models for the threads contract. Every field is defaulted so an older
//! or newer backend never makes a front end fail to parse; unknown event kinds
//! are kept as [`EventKind::Other`].

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

/// Accept a string, number or null and keep it as a string ("" for null).
pub(crate) fn de_stringish<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Null => String::new(),
        Value::String(s) => s,
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    })
}

fn de_bool_lenient<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Bool(b) => b,
        Value::Number(n) => n.as_f64().unwrap_or(0.0) != 0.0,
        Value::String(s) => !matches!(s.as_str(), "" | "0" | "false" | "no"),
        Value::Null => false,
        _ => true,
    })
}

fn de_u64_lenient<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Number(n) => n.as_u64().or_else(|| n.as_f64().map(|f| f.max(0.0) as u64)).unwrap_or(0),
        Value::String(s) => s.trim().parse().unwrap_or(0),
        _ => 0,
    })
}

/// `needs_user`: null/false, true, or a plain-English reason
/// ("review 2 changed files", "Something needs you: ...").
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NeedsUser {
    pub on: bool,
    pub reason: String,
}

impl<'de> Deserialize<'de> for NeedsUser {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(match Value::deserialize(d)? {
            Value::String(s) if !s.trim().is_empty() => NeedsUser { on: true, reason: s },
            Value::Bool(b) => NeedsUser { on: b, reason: String::new() },
            Value::Number(n) => NeedsUser { on: n.as_f64().unwrap_or(0.0) != 0.0, reason: String::new() },
            Value::Object(o) => NeedsUser {
                on: true,
                reason: o.get("reason").or(o.get("text")).and_then(Value::as_str).unwrap_or("").to_string(),
            },
            _ => NeedsUser::default(),
        })
    }
}

impl Serialize for NeedsUser {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match (self.on, self.reason.is_empty()) {
            (false, _) => s.serialize_none(),
            (true, true) => s.serialize_bool(true),
            (true, false) => s.serialize_str(&self.reason),
        }
    }
}

/// `pinned`: null/false, true, or {provider, account, label, model}.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pinned {
    pub on: bool,
    pub label: String,
}

impl<'de> Deserialize<'de> for Pinned {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(match Value::deserialize(d)? {
            Value::Bool(b) => Pinned { on: b, label: String::new() },
            Value::String(s) if !s.is_empty() => Pinned { on: true, label: s },
            Value::Object(o) => {
                let g = |k: &str| o.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                let mut label = g("label");
                if label.is_empty() {
                    label = [g("provider"), g("account"), g("model")].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
                }
                Pinned { on: true, label }
            }
            _ => Pinned::default(),
        })
    }
}

impl Serialize for Pinned {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if !self.on {
            s.serialize_none()
        } else if self.label.is_empty() {
            s.serialize_bool(true)
        } else {
            s.serialize_str(&self.label)
        }
    }
}

/// Where a thread's work happens.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Sandbox {
    /// Isolated copy or git worktree; changes come back as a diff to Apply or Discard.
    Isolated(String),
    /// Works straight in the project folder.
    #[default]
    Direct,
}

impl Sandbox {
    pub fn is_isolated(&self) -> bool {
        matches!(self, Sandbox::Isolated(_))
    }
    pub fn label(&self) -> &str {
        match self {
            Sandbox::Isolated(k) if !k.is_empty() => k,
            Sandbox::Isolated(_) => "sandbox",
            Sandbox::Direct => "direct",
        }
    }
}

impl<'de> Deserialize<'de> for Sandbox {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(match Value::deserialize(d)? {
            Value::Bool(true) => Sandbox::Isolated(String::new()),
            Value::String(s) => match s.as_str() {
                "" | "direct" | "none" | "off" | "false" => Sandbox::Direct,
                "true" | "sandbox" => Sandbox::Isolated(String::new()),
                _ => Sandbox::Isolated(s),
            },
            Value::Object(o) => {
                let kind = o.get("kind").or(o.get("mode")).and_then(Value::as_str).unwrap_or("");
                if kind == "direct" { Sandbox::Direct } else { Sandbox::Isolated(kind.to_string()) }
            }
            _ => Sandbox::Direct,
        })
    }
}

impl Serialize for Sandbox {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Sandbox::Isolated(k) if !k.is_empty() => s.serialize_str(k),
            Sandbox::Isolated(_) => s.serialize_bool(true),
            Sandbox::Direct => s.serialize_bool(false),
        }
    }
}

/// Coarse status buckets a front end colours by. The backend's own word is
/// kept in [`ThreadSummary::status`] and shown as is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusClass {
    Working,
    NeedsYou,
    Done,
    Failed,
    Idle,
    /// Finished its own turn and waits for its sub-threads to report back.
    Waiting,
}

pub fn status_class(status: &str, needs_user: bool) -> StatusClass {
    if needs_user {
        return StatusClass::NeedsYou;
    }
    match status {
        "queued" | "preparing" | "starting" | "running" | "handing_off" | "switching" | "working" | "thinking" => {
            StatusClass::Working
        }
        // "limited": pinned and out of quota; the user has to unpin or wait.
        "needs_user" | "waiting_user" | "needs_you" | "limited" => StatusClass::NeedsYou,
        "waiting" => StatusClass::Waiting,
        "done" | "applied" | "finished" | "ok" => StatusClass::Done,
        "failed" | "error" | "unavailable" | "timeout" => StatusClass::Failed,
        _ => StatusClass::Idle,
    }
}

/// One row of `obuntu-ai threads list --json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThreadSummary {
    #[serde(deserialize_with = "de_stringish")]
    pub id: String,
    #[serde(deserialize_with = "de_stringish")]
    pub title: String,
    #[serde(deserialize_with = "de_stringish")]
    pub project: String,
    #[serde(deserialize_with = "de_stringish")]
    pub provider: String,
    #[serde(deserialize_with = "de_stringish")]
    pub account: String,
    #[serde(deserialize_with = "de_stringish")]
    pub model: String,
    #[serde(deserialize_with = "de_stringish")]
    pub status: String,
    #[serde(deserialize_with = "de_stringish")]
    pub updated_at: String,
    pub sandbox: Sandbox,
    pub needs_user: NeedsUser,
    /// Pinned route (`threads pin`); null when Auto routes.
    pub pinned: Pinned,
    /// Optional extras (backend details): display label for the provider,
    /// worktree|copy|direct, routing note.
    #[serde(deserialize_with = "de_stringish", skip_serializing_if = "String::is_empty")]
    pub provider_label: String,
    #[serde(deserialize_with = "de_stringish", skip_serializing_if = "String::is_empty")]
    pub sandbox_kind: String,
    #[serde(deserialize_with = "de_stringish", skip_serializing_if = "String::is_empty")]
    pub reason: String,
    /// Orchestration: running | waiting | done | failed.
    #[serde(deserialize_with = "de_stringish", skip_serializing_if = "String::is_empty")]
    pub state: String,
    /// The thread that started this one (sub-thread), "" for top-level threads.
    #[serde(deserialize_with = "de_stringish", skip_serializing_if = "String::is_empty")]
    pub parent: String,
    #[serde(deserialize_with = "de_string_list")]
    pub children: Vec<String>,
    #[serde(deserialize_with = "de_stringish", skip_serializing_if = "String::is_empty")]
    pub group: String,
    #[serde(deserialize_with = "de_bool_lenient")]
    pub archived: bool,
    /// Model size: off | auto | local | small | medium | large.
    #[serde(deserialize_with = "de_stringish", skip_serializing_if = "String::is_empty")]
    pub tier: String,
    /// This thread's token counts (counts only) and with all its sub-threads.
    pub tokens: TokenCount,
    pub tokens_total: TokenCount,
    /// Messages waiting to be sent when the current run ends.
    #[serde(deserialize_with = "de_u64_lenient")]
    pub queued: u64,
}

/// Token counts (counts only; `estimated` when the AI tool didn't report them).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TokenCount {
    #[serde(rename = "in", deserialize_with = "de_u64_lenient")]
    pub input: u64,
    #[serde(deserialize_with = "de_u64_lenient")]
    pub out: u64,
    #[serde(deserialize_with = "de_bool_lenient")]
    pub estimated: bool,
}

impl TokenCount {
    pub fn total(&self) -> u64 {
        self.input + self.out
    }
    /// "12k tokens", "~1.2M tokens"; "" when nothing was counted.
    pub fn label(&self) -> String {
        let n = self.total();
        if n == 0 {
            return String::new();
        }
        let short = if n >= 1_000_000 {
            format!("{:.1}M", n as f64 / 1e6)
        } else if n >= 10_000 {
            format!("{}k", n / 1000)
        } else if n >= 1000 {
            format!("{:.1}k", n as f64 / 1e3)
        } else {
            n.to_string()
        };
        format!("{}{} tokens", if self.estimated { "~" } else { "" }, short)
    }
}

fn de_string_list<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Array(a) => a.into_iter().filter_map(|v| v.as_str().map(str::to_string)).collect(),
        _ => Vec::new(),
    })
}

impl ThreadSummary {
    /// The four states a front end shows as a dot: running | waiting | done | failed.
    pub fn state_class(&self) -> StatusClass {
        if self.needs_user.on {
            return StatusClass::NeedsYou;
        }
        match self.state.as_str() {
            "running" => StatusClass::Working,
            "done" => StatusClass::Done,
            "failed" => StatusClass::Failed,
            "waiting" if self.status == "waiting" => StatusClass::Waiting,
            "waiting" => StatusClass::Idle,
            _ => self.status_class(),
        }
    }
    /// "Working", "Waiting for sub-threads", ...
    pub fn state_label(&self) -> &'static str {
        match (self.state_class(), self.status.as_str()) {
            (StatusClass::NeedsYou, _) => "Needs you",
            (StatusClass::Waiting, _) => "Waiting for sub-threads",
            (StatusClass::Working, _) => "Working",
            (StatusClass::Done, _) => "Done",
            (StatusClass::Failed, _) => "Failed",
            (_, "queued") => "Queued",
            (_, "stopped") => "Stopped",
            (_, "limited") => "Out of quota",
            _ => "Idle",
        }
    }
    /// Second line of a list row: model and token count.
    pub fn detail_line(&self) -> String {
        let mut parts = Vec::new();
        if !self.provider_label.is_empty() {
            parts.push(self.provider_label.clone());
        }
        if !self.model.is_empty() {
            parts.push(self.model.clone());
        }
        let t = if self.children.is_empty() { self.tokens.label() } else { self.tokens_total.label() };
        if !t.is_empty() {
            parts.push(t);
        }
        parts.join(" · ")
    }
}

/// One line of the thread list: a group heading, or a thread at a nesting depth.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeRow {
    Group { name: String, is_project: bool, count: usize, running: usize },
    Thread { index: usize, depth: usize },
}

/// Groups (yours, else the project folder; most recently active first) with sub-threads
/// nested under their parent. `index` points into `threads`. A sub-thread whose parent
/// isn't in the list is shown as a top-level thread.
pub fn thread_tree(threads: &[ThreadSummary]) -> Vec<TreeRow> {
    use std::collections::HashMap;
    let by_id: HashMap<&str, usize> = threads.iter().enumerate().map(|(i, t)| (t.id.as_str(), i)).collect();
    let mut kids: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut roots: Vec<usize> = Vec::new();
    for (i, t) in threads.iter().enumerate() {
        match by_id.get(t.parent.as_str()).filter(|_| !t.parent.is_empty()) {
            Some(&p) if p != i => kids.entry(p).or_default().push(i),
            _ => roots.push(i),
        }
    }
    let mut groups: Vec<(String, bool, Vec<usize>)> = Vec::new();
    for &i in &roots {
        let t = &threads[i];
        let (name, is_project) = if t.group.is_empty() { (t.project.clone(), true) } else { (t.group.clone(), false) };
        match groups.iter_mut().find(|g| g.0 == name && g.1 == is_project) {
            Some(g) => g.2.push(i),
            None => groups.push((name, is_project, vec![i])),
        }
    }
    let newest = |g: &(String, bool, Vec<usize>)| g.2.iter().map(|&i| threads[i].updated_at.as_str()).max().unwrap_or("").to_string();
    groups.sort_by(|a, b| newest(b).cmp(&newest(a)));
    fn walk(i: usize, depth: usize, kids: &HashMap<usize, Vec<usize>>, out: &mut Vec<TreeRow>, seen: &mut Vec<usize>) {
        if seen.contains(&i) {
            return;
        }
        seen.push(i);
        out.push(TreeRow::Thread { index: i, depth });
        for &c in kids.get(&i).map(|v| v.as_slice()).unwrap_or(&[]) {
            walk(c, depth + 1, kids, out, seen);
        }
    }
    let mut out = Vec::new();
    for (name, is_project, items) in groups {
        let at = out.len();
        out.push(TreeRow::Group { name, is_project, count: 0, running: 0 });
        let mut seen = Vec::new();
        for i in items {
            walk(i, 0, &kids, &mut out, &mut seen);
        }
        let (mut count, mut running) = (0, 0);
        for r in &out[at + 1..] {
            if let TreeRow::Thread { index, .. } = r {
                count += 1;
                if threads[*index].state_class() == StatusClass::Working {
                    running += 1;
                }
            }
        }
        out[at] = TreeRow::Group { name: match &out[at] { TreeRow::Group { name, .. } => name.clone(), _ => String::new() }, is_project, count, running };
    }
    out
}

impl ThreadSummary {
    pub fn status_class(&self) -> StatusClass {
        status_class(&self.status, self.needs_user.on)
    }
    /// Project folder's last path component, for grouping and labels.
    pub fn project_name(&self) -> &str {
        project_name(&self.project)
    }
    pub fn display_title(&self) -> &str {
        if self.title.trim().is_empty() { "Untitled" } else { self.title.trim() }
    }
}

pub fn project_name(path: &str) -> &str {
    let p = path.trim_end_matches('/');
    if p.is_empty() {
        return "No folder";
    }
    p.rsplit('/').next().filter(|s| !s.is_empty()).unwrap_or(p)
}

/// `obuntu-ai threads show <id> --json`: summary fields plus events.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Thread {
    #[serde(flatten)]
    pub summary: ThreadSummary,
    pub events: Vec<Event>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventKind {
    User,
    Assistant,
    Tool,
    Diff,
    Swap,
    NeedsUser,
    Status,
    Error,
    /// A sub-thread's report handed back to the thread that started it.
    Child,
    Other(String),
}

impl EventKind {
    pub fn as_str(&self) -> &str {
        match self {
            EventKind::User => "user",
            EventKind::Assistant => "assistant",
            EventKind::Tool => "tool",
            EventKind::Diff => "diff",
            EventKind::Swap => "swap",
            EventKind::NeedsUser => "needs_user",
            EventKind::Status => "status",
            EventKind::Error => "error",
            EventKind::Child => "child",
            EventKind::Other(s) => s,
        }
    }
    pub fn parse(s: &str) -> Self {
        match s {
            "user" => EventKind::User,
            "assistant" => EventKind::Assistant,
            "tool" => EventKind::Tool,
            "diff" => EventKind::Diff,
            "swap" => EventKind::Swap,
            "needs_user" => EventKind::NeedsUser,
            "status" => EventKind::Status,
            "error" => EventKind::Error,
            "child" => EventKind::Child,
            other => EventKind::Other(other.to_string()),
        }
    }
}

impl Default for EventKind {
    fn default() -> Self {
        EventKind::Other(String::new())
    }
}

impl<'de> Deserialize<'de> for EventKind {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(EventKind::parse(&de_stringish(d)?))
    }
}

impl Serialize for EventKind {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

/// `{seq, ts, kind, text, data}`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Event {
    #[serde(deserialize_with = "de_u64_lenient")]
    pub seq: u64,
    #[serde(deserialize_with = "de_stringish")]
    pub ts: String,
    pub kind: EventKind,
    #[serde(deserialize_with = "de_stringish")]
    pub text: String,
    pub data: Value,
}

/// A route endpoint inside a `swap` event's data.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RouteRef {
    pub provider: String,
    pub account: String,
    pub model: String,
}

impl RouteRef {
    fn from_value(v: Option<&Value>) -> Option<Self> {
        let v = v?;
        if let Some(s) = v.as_str() {
            return Some(RouteRef { provider: s.to_string(), ..Default::default() });
        }
        let o = v.as_object()?;
        let g = |k: &str| o.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        Some(RouteRef { provider: g("provider"), account: g("account"), model: g("model") })
    }
    pub fn label(&self) -> String {
        let mut s = self.provider.clone();
        if !self.account.is_empty() && self.account != self.provider {
            s.push_str(" · ");
            s.push_str(&self.account);
        }
        if !self.model.is_empty() {
            s.push_str(" · ");
            s.push_str(&self.model);
        }
        if s.is_empty() { "?".into() } else { s }
    }
}

impl Event {
    /// For `swap` events: (from, to, reason). Reads `data.from`/`data.to`
    /// (objects or strings) and `data.reason`; falls back to the text.
    pub fn swap(&self) -> Option<(RouteRef, RouteRef, String)> {
        if self.kind != EventKind::Swap {
            return None;
        }
        let from = RouteRef::from_value(self.data.get("from").or(self.data.get("frm"))).unwrap_or_default();
        let mut to = RouteRef::from_value(self.data.get("to")).unwrap_or_default();
        if to.model.is_empty() {
            to.model = self.data.get("model").and_then(Value::as_str).unwrap_or("").to_string();
        }
        let reason = self.data.get("reason").and_then(Value::as_str).unwrap_or("").to_string();
        Some((from, to, reason))
    }

    /// For `diff` events: files listed in `data.files`, or one pseudo-file
    /// holding `data.patch` / the event text.
    pub fn diff_files(&self) -> Vec<DiffFile> {
        if let Some(files) = self.data.get("files") {
            if let Ok(f) = serde_json::from_value::<Vec<DiffFile>>(files.clone()) {
                return f;
            }
        }
        let patch = self.data.get("patch").and_then(Value::as_str).unwrap_or(&self.text);
        if patch.is_empty() {
            return Vec::new();
        }
        split_unified_diff(patch)
    }
}

/// Split a multi-file unified diff into files (`diff --git` / `--- a/ +++ b/` headers).
pub fn split_unified_diff(patch: &str) -> Vec<DiffFile> {
    let mut out: Vec<DiffFile> = Vec::new();
    for line in patch.lines() {
        let starts_file = line.starts_with("diff --git ")
            || (line.starts_with("--- ") && out.last().map_or(true, |f| f.patch.contains("\n@@")));
        if starts_file || out.is_empty() {
            out.push(DiffFile { path: String::new(), status: "modified".into(), ..Default::default() });
        }
        let f = out.last_mut().unwrap();
        if let Some(rest) = line.strip_prefix("+++ ") {
            let p = rest.trim_start_matches("b/");
            if p != "/dev/null" {
                f.path = p.to_string();
            }
        } else if let Some(rest) = line.strip_prefix("--- ") {
            if f.path.is_empty() && rest != "/dev/null" {
                f.path = rest.trim_start_matches("a/").to_string();
            }
            if rest == "/dev/null" {
                f.status = "added".into();
            }
        } else if line.starts_with("deleted file") {
            f.status = "deleted".into();
        } else if line.starts_with("new file") {
            f.status = "added".into();
        } else if let Some(rest) = line.strip_prefix("diff --git a/") {
            if let Some((a, _)) = rest.split_once(" b/") {
                f.path = a.to_string();
            }
        }
        f.patch.push_str(line);
        f.patch.push('\n');
    }
    out
}

/// `obuntu-ai threads diff <id> --json` -> `{files: [...]}`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Diff {
    pub files: Vec<DiffFile>,
    #[serde(deserialize_with = "de_bool_lenient")]
    pub truncated: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiffFile {
    #[serde(deserialize_with = "de_stringish")]
    pub path: String,
    #[serde(deserialize_with = "de_stringish")]
    pub status: String,
    #[serde(deserialize_with = "de_stringish")]
    pub patch: String,
    /// Line counts when the backend sends them (`add`/`del`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub add: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub del: Option<usize>,
}

impl DiffFile {
    /// (+added, -removed) line counts: the backend's, else counted from the patch.
    pub fn counts(&self) -> (usize, usize) {
        if let (Some(a), Some(d)) = (self.add, self.del) {
            return (a, d);
        }
        let mut a = 0;
        let mut r = 0;
        for l in self.patch.lines() {
            if l.starts_with("+++") || l.starts_with("---") {
                continue;
            }
            if l.starts_with('+') {
                a += 1;
            } else if l.starts_with('-') {
                r += 1;
            }
        }
        (a, r)
    }
}

/// `obuntu-ai accounts --json` row.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Account {
    #[serde(deserialize_with = "de_stringish")]
    pub id: String,
    #[serde(deserialize_with = "de_stringish")]
    pub provider: String,
    #[serde(deserialize_with = "de_stringish")]
    pub label: String,
    #[serde(deserialize_with = "de_bool_lenient")]
    pub signed_in: bool,
    /// Optional extras some backends add ("local", "subscription", "api").
    #[serde(deserialize_with = "de_stringish", skip_serializing_if = "String::is_empty")]
    pub kind: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<String>,
}

impl Account {
    pub fn is_local(&self) -> bool {
        self.kind == "local"
            || matches!(provider_family(&self.provider), "ollama" | "llama-server" | "llama.cpp" | "vllm" | "lmstudio" | "local")
    }
}

/// `obuntu-ai threads providers --json` row: one per provider/account, for pickers.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProviderChoice {
    /// Usage key, e.g. "claude-sub@work".
    #[serde(deserialize_with = "de_stringish")]
    pub id: String,
    #[serde(deserialize_with = "de_stringish")]
    pub provider: String,
    #[serde(deserialize_with = "de_stringish")]
    pub account: String,
    #[serde(deserialize_with = "de_stringish")]
    pub account_label: String,
    #[serde(deserialize_with = "de_stringish")]
    pub label: String,
    #[serde(deserialize_with = "de_bool_lenient")]
    pub ready: bool,
    #[serde(deserialize_with = "de_stringish")]
    pub why: String,
    #[serde(deserialize_with = "de_bool_lenient")]
    pub limited: bool,
    pub remaining_pct: Option<f64>,
    #[serde(deserialize_with = "de_stringish")]
    pub model: String,
    #[serde(deserialize_with = "de_stringish")]
    pub kind: String,
}

impl ProviderChoice {
    pub fn is_local(&self) -> bool {
        self.kind == "local" || matches!(self.provider.as_str(), "ollama" | "llama-server" | "vllm" | "lmstudio" | "local")
    }
    /// Provider family without the "-sub" suffix ("claude-sub" -> "claude").
    pub fn family(&self) -> &str {
        provider_family(&self.provider)
    }
}

pub fn provider_family(p: &str) -> &str {
    p.strip_suffix("-sub").unwrap_or(p)
}

/// `{id}` from `threads new`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NewThread {
    #[serde(deserialize_with = "de_stringish")]
    pub id: String,
}

/// One line of `threads watch --jsonl`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WatchLine {
    #[serde(deserialize_with = "de_stringish")]
    pub thread_id: String,
    pub event: Event,
}

/// What the user picked in the route picker. `Auto` lets the backend route.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Route {
    pub provider: Option<String>,
    pub account: Option<String>,
    pub model: Option<String>,
}

impl Route {
    pub fn auto() -> Self {
        Route::default()
    }
    pub fn is_auto(&self) -> bool {
        self.provider.is_none() && self.account.is_none() && self.model.is_none()
    }
    /// CLI flags (`--provider P --account A --model M`); Auto adds `--provider auto`
    /// only when `explicit_auto` is set (for `threads new`).
    pub fn flags(&self, explicit_auto: bool) -> Vec<String> {
        let mut v = Vec::new();
        match &self.provider {
            Some(p) => {
                v.push("--provider".into());
                v.push(p.clone());
            }
            None if explicit_auto => {
                v.push("--provider".into());
                v.push("auto".into());
            }
            None => {}
        }
        if let Some(a) = &self.account {
            v.push("--account".into());
            v.push(a.clone());
        }
        if let Some(m) = &self.model {
            if !m.trim().is_empty() {
                v.push("--model".into());
                v.push(m.trim().to_string());
            }
        }
        v
    }
}

/// Seconds since the Unix epoch for "2026-12-15T16:40:00Z" / "+01:00" /
/// fractional seconds / a bare epoch number. None if unparseable.
pub fn parse_ts(ts: &str) -> Option<i64> {
    let t = ts.trim();
    if t.is_empty() {
        return None;
    }
    if let Ok(n) = t.parse::<f64>() {
        return Some(n as i64);
    }
    let b = t.as_bytes();
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || (b[10] != b'T' && b[10] != b' ') {
        return None;
    }
    let num = |r: std::ops::Range<usize>| t.get(r)?.parse::<i64>().ok();
    let (y, mo, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (h, mi, s) = (num(11..13)?, num(14..16)?, num(17..19)?);
    let mut rest = &t[19..];
    if let Some(r) = rest.strip_prefix('.') {
        rest = r.trim_start_matches(|c: char| c.is_ascii_digit());
    }
    let offset = match rest {
        "" | "Z" | "z" => 0,
        r if r.len() >= 3 && (r.starts_with('+') || r.starts_with('-')) => {
            let sign = if r.starts_with('-') { -1 } else { 1 };
            let r = r[1..].replace(':', "");
            let oh: i64 = r.get(0..2)?.parse().ok()?;
            let om: i64 = r.get(2..4).and_then(|x| x.parse().ok()).unwrap_or(0);
            sign * (oh * 3600 + om * 60)
        }
        _ => return None,
    };
    // Days from civil (Howard Hinnant's algorithm).
    let y2 = if mo <= 2 { y - 1 } else { y };
    let era = if y2 >= 0 { y2 } else { y2 - 399 } / 400;
    let yoe = y2 - era * 400;
    let mp = (mo + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some(days * 86400 + h * 3600 + mi * 60 + s - offset)
}

/// "now", "5m", "3h", "2d" since `ts`.
pub fn age(ts: &str, now_epoch: i64) -> String {
    let Some(t) = parse_ts(ts) else { return String::new() };
    let d = (now_epoch - t).max(0);
    match d {
        0..=59 => "now".into(),
        60..=3599 => format!("{}m", d / 60),
        3600..=86399 => format!("{}h", d / 3600),
        _ => format!("{}d", d / 86400),
    }
}


/// One session another AI tool has (`obuntu-ai threads import --from X --list`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ImportSession {
    #[serde(deserialize_with = "de_stringish")]
    pub id: String,
    #[serde(deserialize_with = "de_stringish")]
    pub title: String,
    #[serde(deserialize_with = "de_stringish")]
    pub project: String,
    #[serde(deserialize_with = "de_stringish")]
    pub updated: String,
    #[serde(deserialize_with = "de_u64_lenient")]
    pub messages: u64,
    #[serde(deserialize_with = "de_stringish")]
    pub model: String,
    #[serde(deserialize_with = "de_bool_lenient")]
    pub imported: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ImportList {
    #[serde(deserialize_with = "de_stringish")]
    pub source: String,
    #[serde(deserialize_with = "de_stringish")]
    pub label: String,
    #[serde(deserialize_with = "de_bool_lenient")]
    pub found: bool,
    pub sessions: Vec<ImportSession>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ImportResult {
    pub imported: Vec<Value>,
    pub failed: Vec<Value>,
}

/// The tools sessions can be imported from: (id for `--from`, label).
pub const IMPORT_SOURCES: [(&str, &str); 5] =
    [("claude", "Claude Code"), ("codex", "OpenAI Codex"), ("gemini", "Gemini CLI"), ("grok", "Grok"), ("opencode", "OpenCode")];

/// Model sizes for a sub-thread, cheapest first.
pub const SIZES: [(&str, &str); 5] = [("auto", "Auto"), ("local", "Local"), ("small", "Small"), ("medium", "Medium"), ("large", "Large")];
