//! Diagnosis = context pack + known-fix rules (always) + a local AI explanation (only when asked).
//! The AI only ever EXPLAINS in words; it never runs anything. Fixes come from the rules, and each one needs approval.

use serde_json::{json, Value};
use std::path::Path;

use crate::context::{self, build_context, Context};
use crate::fixes;
use crate::redact::redact;
use crate::store::Store;
use crate::util::{self, gs, head, Runner};

/// What `ex.CAP_TOTAL` is in the Ask-AI module.
const AI_CAP_TOTAL: usize = 8000;

pub const SYSTEM_PROMPT: &str = "You are Obuntu Doctor on Ubuntu 26.04 LTS + Hyprland. Something went wrong on this computer. \
Explain the most likely cause in plain words (2-4 sentences), say how sure you are, and what the \
person could safely try next. Prefer Obuntu's own menu/panel actions; never suggest a destructive \
command. If a known fix is listed, say whether it fits. Names and addresses were hidden on purpose.";

/// The local AI (python3 + /usr/local/lib/obuntu/ai in the real program; a fake in the tests).
pub trait Ai {
    /// {ok, local, provider, model, label, mode, note}
    fn route_note(&self) -> Value;
    /// (answer, backend)
    fn chat(&self, prompt: &str, system: &str, provider: &str, model: &Value) -> Result<(String, String), String>;
}

pub struct Opts<'a> {
    pub history: &'a Path,
    pub release: &'a Path,
    pub home: Option<&'a Path>,
    pub now: Option<f64>,
}

impl Opts<'static> {
    pub fn system() -> Opts<'static> {
        Opts { history: Path::new(context::APT_HISTORY), release: Path::new(context::RELEASE), home: None, now: None }
    }
}

/// Build the context, run the rules, keep the result with the problem. Changes nothing on the system.
/// Returns the stored diagnosis plus the live context.
pub fn diagnose(p: &Value, store: &Store, run: Runner, o: &Opts) -> (Value, Context) {
    let ctx = build_context(p, run, o.history, o.release, o.now);
    let fx = fixes::propose(p, &ctx, run, o.home, o.now);
    let rules: Vec<Value> = fx.iter().map(|f| f["rule"].clone()).collect();
    let ai = p.get("diagnosis").and_then(|d| d.get("ai")).cloned().unwrap_or(Value::Null);
    let diag = json!({
        "ts": util::now() as i64, "fixes": fx, "advice": fixes::advice(&ctx), "rules": rules,
        "context": ctx.sections_json(),
        "facts": {"unit_state": ctx.facts.unit_state.clone().map(Value::Object).unwrap_or(Value::Null), "package": ctx.facts.package, "versions": ctx.facts.versions},
        "ai": ai,
    });
    let mut fields = vec![("diagnosis", diag.clone())];
    if gs(p, "status") == "new" {
        fields.push(("status", json!("diagnosed")));
    }
    store.update(gs(p, "id"), fields);
    (diag, ctx)
}

fn preview_text(sections: &Value) -> String {
    redact(&context::render_json(sections)) + "\n\nQuestion: What most likely went wrong, and what should I try?"
}

/// What the AI would be given and where it goes (the owner sees this first).
pub fn ai_preview(sections: &Value, ai: &dyn Ai) -> Value {
    let text = preview_text(sections);
    let bytes = text.len();
    json!({"route": ai.route_note(), "text": text, "bytes": bytes})
}

/// Ask the AI the policy allows. A cloud route needs allow_cloud (the owner agreed in the preview); the local
/// model is the default. `text` is the (possibly edited) preview text and is redacted again.
pub fn ai_explain(p: &Value, store: &Store, ai: &dyn Ai, allow_cloud: bool, text: Option<&str>) -> Value {
    let mut diag = p.get("diagnosis").cloned().filter(|d| util::truthy(d)).unwrap_or(Value::Null);
    if diag.is_null() {
        return json!({"ok": false, "error": "Diagnose first."});
    }
    let route = ai.route_note();
    if !route.get("ok").map(util::truthy).unwrap_or(false) {
        return json!({"ok": false, "error": route["note"], "route": route});
    }
    let local = route.get("local").map(util::truthy).unwrap_or(false);
    if !local && !allow_cloud {
        return json!({"ok": false, "needs_consent": true, "error": route["note"], "route": route});
    }
    let raw = match text {
        Some(t) => t.to_string(),
        None => preview_text(diag.get("context").unwrap_or(&json!([]))),
    };
    let prompt = head(&redact(&raw), AI_CAP_TOTAL + 600);
    let provider = gs(&route, "provider").to_string();
    let (ans, backend) = match ai.chat(&prompt, SYSTEM_PROMPT, &provider, &route["model"]) {
        Ok(r) => r,
        Err(e) => return json!({"ok": false, "error": e, "route": route}),
    };
    let rec = json!({"ts": util::now() as i64, "answer": head(&redact(&ans), 3000), "backend": backend, "local": local});
    diag["ai"] = rec.clone();
    store.update(gs(p, "id"), vec![("diagnosis", diag)]);
    let mut out = json!({"ok": true});
    for (k, v) in rec.as_object().unwrap() {
        out[k] = v.clone();
    }
    out["route"] = route;
    out
}
