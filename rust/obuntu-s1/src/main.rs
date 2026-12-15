//! obuntu-s1: Obuntu's tiny on-device router and voice-command classifier.
//!
//! One MiniLM encoder, four heads: route (act/type/answer/…), perception (none/atspi/vision),
//! job (which bigger model to escalate to) and intent (~760 Obuntu actions). Runs on the CPU in a
//! few milliseconds through the system ONNX Runtime. Slot filling (numbers, app names…) stays in
//! deterministic code on the caller's side.
//!
//!   obuntu-s1 classify "turn the volume up to 40"     one JSON line
//!   obuntu-s1 serve                                    JSON line per stdin line (keeps the model loaded)
//!   obuntu-s1 info                                     where the model is and whether it loads
//!
//! Model dir: $OBUNTU_S1_DIR, else /usr/share/obuntu/models/s1 (s1.int8.onnx, tokenizer.json, labels.json).
//! Runtime: $ORT_DYLIB_PATH, else the system libonnxruntime.so.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use ort::session::{builder::GraphOptimizationLevel, Session};
use ort::value::Tensor;
use serde::{Deserialize, Serialize};
use tokenizers::Tokenizer;

const DEFAULT_DIR: &str = "/usr/share/obuntu/models/s1";
const ORT_CANDIDATES: &[&str] = &[
    "/usr/lib/x86_64-linux-gnu/libonnxruntime.so",
    "/usr/lib/aarch64-linux-gnu/libonnxruntime.so",
    "/usr/lib/x86_64-linux-gnu/libonnxruntime.so.1.23",
    "/usr/lib/aarch64-linux-gnu/libonnxruntime.so.1.23",
    "/usr/lib/libonnxruntime.so",
];

#[derive(Deserialize)]
struct Labels {
    route: Vec<String>,
    perception: Vec<String>,
    job: Vec<String>,
    intent: Vec<String>,
    max_len: usize,
}

#[derive(Serialize, Debug, PartialEq)]
struct Pick {
    label: String,
    p: f32,
}

#[derive(Serialize, Debug)]
struct Output {
    text: String,
    route: Pick,
    perception: Pick,
    needs_screen: bool,
    job: Pick,
    intent: Pick,
    alternatives: Vec<Pick>,
    ms: f64,
}

struct S1 {
    session: Session,
    tok: Tokenizer,
    labels: Labels,
    _env: ort::environment::Environment,
}

fn model_dir() -> PathBuf {
    std::env::var_os("OBUNTU_S1_DIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(DEFAULT_DIR))
}

fn ort_library() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("ORT_DYLIB_PATH") {
        return Some(PathBuf::from(p));
    }
    ORT_CANDIDATES.iter().map(PathBuf::from).find(|p| p.exists())
}

/// Highest-probability entry, or None for an empty/mismatched head.
fn top(probs: &[f32], names: &[String]) -> Option<Pick> {
    let (i, p) = probs
        .iter()
        .take(names.len())
        .enumerate()
        .max_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(std::cmp::Ordering::Equal))?;
    Some(Pick { label: names[i].clone(), p: *p })
}

fn top_n(probs: &[f32], names: &[String], n: usize) -> Vec<Pick> {
    let mut idx: Vec<usize> = (0..probs.len().min(names.len())).collect();
    idx.sort_by(|a, b| probs[*b].partial_cmp(&probs[*a]).unwrap_or(std::cmp::Ordering::Equal));
    idx.into_iter().take(n).map(|i| Pick { label: names[i].clone(), p: probs[i] }).collect()
}

/// Ubuntu's libonnxruntime registers the ONNX operator schemas twice and prints ~1,250
/// "Schema error" lines to stderr on every load. Silence stderr while loading only.
struct QuietStderr(i32);

impl QuietStderr {
    fn new() -> Self {
        // SAFETY: plain fd juggling on our own process; restored in Drop.
        unsafe {
            let saved = libc::dup(2);
            let null = libc::open(c"/dev/null".as_ptr(), libc::O_WRONLY);
            if saved >= 0 && null >= 0 {
                libc::dup2(null, 2);
            }
            if null >= 0 {
                libc::close(null);
            }
            QuietStderr(saved)
        }
    }
}

impl Drop for QuietStderr {
    fn drop(&mut self) {
        if self.0 >= 0 {
            // SAFETY: restores the descriptor saved in new().
            unsafe {
                libc::dup2(self.0, 2);
                libc::close(self.0);
            }
        }
    }
}

impl S1 {
    fn load(dir: &Path) -> Result<Self, String> {
        let _quiet = if std::env::var_os("OBUNTU_S1_DEBUG").is_some() { None } else { Some(QuietStderr::new()) };
        let lib = ort_library().ok_or("ONNX Runtime not found: install libonnxruntime1.23 (or set ORT_DYLIB_PATH)")?;
        let env = ort::init_from(&lib)
            .map_err(|e| format!("could not load ONNX Runtime from {}: {e}", lib.display()))?
            .with_name("obuntu-s1")
            .build()
            .map_err(|e| format!("ONNX Runtime: {e}"))?;
        let labels: Labels = serde_json::from_slice(
            &std::fs::read(dir.join("labels.json")).map_err(|e| format!("{}: {e}", dir.join("labels.json").display()))?,
        )
        .map_err(|e| format!("labels.json: {e}"))?;
        // tokenizer.json carries its own truncation (max_len) and no padding for a single input.
        let tok = tokenizers::from_file(dir.join("tokenizer.json")).map_err(|e| format!("tokenizer.json: {e}"))?;
        let s = |e: ort::Error<ort::session::builder::SessionBuilder>| e.to_string();
        let session = Session::builder(&env)
            .map_err(|e| e.to_string())?
            .with_optimization_level(GraphOptimizationLevel::Level3)
            .map_err(s)?
            .with_intra_threads(2)
            .map_err(s)?
            .with_inter_threads(1)
            .map_err(s)?
            .commit_from_file(dir.join("s1.int8.onnx"))
            .map_err(|e| format!("s1.int8.onnx: {e}"))?;
        Ok(S1 { session, tok, labels, _env: env })
    }

    fn classify(&mut self, text: &str) -> Result<Output, String> {
        let t0 = Instant::now();
        let enc = self
            .tok
            .encode(text, &tokenizers::EncodeOptions::default())
            .wait()
            .map_err(|e| format!("tokenize: {e}"))?
            .pop()
            .ok_or("tokenize: no output")?;
        let ids: Vec<i64> = enc.ids().iter().take(self.labels.max_len).map(|&x| x as i64).collect();
        let n = ids.len();
        let mask: Vec<i64> = vec![1; n]; // one unpadded input: every token is real
        let ids = Tensor::from_array(([1usize, n], ids)).map_err(|e| e.to_string())?;
        let mask = Tensor::from_array(([1usize, n], mask)).map_err(|e| e.to_string())?;
        let out = self
            .session
            .run(ort::inputs!["input_ids" => ids, "attention_mask" => mask])
            .map_err(|e| format!("inference: {e}"))?;
        let head = |name: &str| -> Result<Vec<f32>, String> {
            let (_shape, data) = out[name].try_extract_tensor::<f32>().map_err(|e| format!("{name}: {e}"))?;
            Ok(data.to_vec())
        };
        let (r, p, j, i) = (head("route")?, head("perception")?, head("job")?, head("intent")?);
        let l = &self.labels;
        let perception = top(&p, &l.perception).ok_or("empty perception head")?;
        Ok(Output {
            text: text.to_string(),
            route: top(&r, &l.route).ok_or("empty route head")?,
            needs_screen: perception.label != "none",
            perception,
            job: top(&j, &l.job).ok_or("empty job head")?,
            intent: top(&i, &l.intent).ok_or("empty intent head")?,
            alternatives: top_n(&i, &l.intent, 3).into_iter().skip(1).collect(),
            ms: t0.elapsed().as_secs_f64() * 1000.0,
        })
    }
}

fn fail(msg: &str) -> ! {
    let _ = writeln!(std::io::stderr(), "obuntu-s1: {msg}");
    std::process::exit(2)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("help");
    match cmd {
        "--version" | "-V" => println!("obuntu-s1 {}", env!("CARGO_PKG_VERSION")),
        "info" => {
            let dir = model_dir();
            let lib = ort_library();
            let loaded = S1::load(&dir).map(|_| "ok".to_string()).unwrap_or_else(|e| e);
            println!(
                "{}",
                serde_json::json!({"model_dir": dir, "onnxruntime": lib, "load": loaded})
            );
        }
        "classify" => {
            let text = args[1..].join(" ");
            if text.trim().is_empty() {
                fail("usage: obuntu-s1 classify TEXT");
            }
            let mut s1 = S1::load(&model_dir()).unwrap_or_else(|e| fail(&e));
            let out = s1.classify(&text).unwrap_or_else(|e| fail(&e));
            println!("{}", serde_json::to_string(&out).expect("json"));
        }
        "serve" => {
            let mut s1 = S1::load(&model_dir()).unwrap_or_else(|e| fail(&e));
            let stdin = std::io::stdin();
            let mut stdout = std::io::stdout().lock();
            for line in stdin.lock().lines() {
                let Ok(line) = line else { break };
                if line.trim().is_empty() {
                    continue;
                }
                let reply = match s1.classify(line.trim()) {
                    Ok(o) => serde_json::to_string(&o).expect("json"),
                    Err(e) => serde_json::json!({"error": e}).to_string(),
                };
                if writeln!(stdout, "{reply}").and_then(|_| stdout.flush()).is_err() {
                    break;
                }
            }
        }
        _ => {
            println!("obuntu-s1 classify TEXT | serve | info | --version");
            if cmd != "help" && cmd != "--help" && cmd != "-h" {
                std::process::exit(2);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn top_picks_highest_and_ignores_extra_logits() {
        let n = names(&["a", "b", "c"]);
        assert_eq!(top(&[0.1, 0.7, 0.2, 0.99], &n), Some(Pick { label: "b".into(), p: 0.7 }));
        assert_eq!(top(&[], &n), None);
    }

    #[test]
    fn top_n_is_sorted() {
        let n = names(&["a", "b", "c"]);
        let t = top_n(&[0.2, 0.5, 0.3], &n, 2);
        assert_eq!(t.iter().map(|p| p.label.as_str()).collect::<Vec<_>>(), ["b", "c"]);
    }

    /// Runs only where the trained model and the system ONNX Runtime are present (never in CI).
    #[test]
    fn real_model_when_available() {
        let dir = std::env::var_os("OBUNTU_S1_TEST_DIR").map(PathBuf::from);
        let Some(dir) = dir.filter(|d| d.join("s1.int8.onnx").exists()) else { return };
        if ort_library().is_none() {
            return;
        }
        let mut s1 = S1::load(&dir).expect("load");
        let o = s1.classify("turn the volume up").expect("classify");
        assert_eq!(o.route.label, "act");
        assert!(o.intent.label.contains("volume"), "{:?}", o.intent);
        let o = s1.classify("open firefox and then find my last invoice email and reply to it").expect("classify");
        assert_ne!(o.route.label, "act", "multi-step should not be a single action: {:?}", o.route);
    }
}
