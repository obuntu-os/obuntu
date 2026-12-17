//! The local-AI bridge. `diagnose --ai/--preview` and `report --pr` need the Ask-AI router (which model may answer,
//! and where the text would go) and the chat call itself. Those live in Obuntu's Python AI package, so Doctor asks
//! `python3` for exactly those two things, and ONLY when the owner explicitly runs one of those commands: the
//! daemon, `list`, `status`, `fix`, ... never start Python.

use serde_json::{json, Value};
use std::path::PathBuf;
use std::time::Duration;

use crate::diagnose::Ai;
use crate::util::{self, RunErr};

const BRIDGE: &str = r#"
import json, os, sys
lib = sys.argv[2]
sys.path.insert(0, lib)
op = sys.argv[1]
from ai import explain as ex, providers as ap
if op == "route":
    out = ex.route_note(None)
else:
    req = json.load(sys.stdin)
    ans, backend = ap.chat_complete([{"role": "user", "content": req["prompt"]}], system_prompt=req["system"],
                                    cfg=ap.load_policy(), task="doctor", role="default",
                                    provider=req.get("provider"), model=req.get("model"))
    out = {"answer": ans or "", "backend": str(backend)}
print(json.dumps(out))
"#;

fn lib_dir() -> Option<PathBuf> {
    if let Some(d) = util::env_nonempty("OBUNTU_LIB") {
        return Some(PathBuf::from(d));
    }
    let sys = PathBuf::from("/usr/local/lib/obuntu");
    if sys.is_dir() {
        return Some(sys);
    }
    // a checkout: <root>/bin/obuntu-doctor next to <root>/lib/obuntu
    let exe = std::env::current_exe().ok()?;
    let alt = exe.parent()?.parent()?.join("lib").join("obuntu");
    alt.is_dir().then_some(alt)
}

pub struct PyAi;

impl PyAi {
    fn call(&self, op: &str, input: Option<&str>, secs: u64) -> Result<Value, String> {
        let lib = lib_dir().ok_or_else(|| "the Obuntu AI package (/usr/local/lib/obuntu/ai) was not found".to_string())?;
        let lib = lib.to_string_lossy().into_owned();
        let r = util::run_full(&["python3", "-I", "-c", BRIDGE, op, &lib], Duration::from_secs(secs), input, None, &[]).map_err(|e| match e {
            RunErr::NotFound => "python3 is not installed".to_string(),
            RunErr::Timeout => "the AI did not answer in time".to_string(),
            RunErr::Other(s) => s,
        })?;
        if r.code != 0 {
            let last = r.stderr.trim().lines().last().unwrap_or("").to_string();
            return Err(if last.is_empty() { format!("the AI helper failed ({})", r.code) } else { last });
        }
        serde_json::from_str(r.stdout.trim()).map_err(|_| "the AI helper gave an unreadable answer".to_string())
    }
}

impl Ai for PyAi {
    fn route_note(&self) -> Value {
        match self.call("route", None, 20) {
            Ok(v) => v,
            Err(e) => json!({"ok": false, "local": true, "provider": "", "model": null, "label": "", "mode": "local",
                             "note": format!("No AI is ready to answer ({e}).")}),
        }
    }

    fn chat(&self, prompt: &str, system: &str, provider: &str, model: &Value) -> Result<(String, String), String> {
        let req = json!({"prompt": prompt, "system": system, "provider": provider, "model": model});
        let v = self.call("chat", Some(&req.to_string()), 150)?;
        Ok((v["answer"].as_str().unwrap_or("").to_string(), v["backend"].as_str().unwrap_or("").to_string()))
    }
}
