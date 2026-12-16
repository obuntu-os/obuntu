# Model card: Obuntu S1 (System-1 router + voice intent)

Status: **v1 trained here; v2 and later are shipped and wired into voice, Pilot and the AI router** (feature `obuntu-model-router`, Experimental). The numbers below are for v1; later versions are published as `model-s1-vN` releases. Weights are not in git.

| | |
|---|---|
| What it does | Reads every typed or spoken request first and returns `route` (act / type / answer / describe / ground / pilot / escalate / stop), `perception` (none / atspi / vision; `needs_screen = perception != none`), `job` (for `ai.orchestrator.choose`) and, for `act`, one of 760 Obuntu actions. Slots (workspace number, volume, app, URL, query, theme…) are filled deterministically by `tools/training/s1_slots.py`. |
| Base | `sentence-transformers/all-MiniLM-L6-v2` @ `1110a243fdf4706b3f48f1d95db1a4f5529b4d41`, **Apache-2.0** (22 M parameters, 6 layers). Mean pooling + 4 linear heads. |
| Training data | Synthetic only, generated from the repo (no personal data): `gen_actions.py` (menu, binds, CLI usage → 8,145 utterances with paraphrase/ASR-noise templates) + `gen_router.py` (dictation, questions, describe/ground/escalate/stop sets, 804 multi-step chains). 13,645 training rows after oversampling non-act rows ×6. Splits are by template family, so test phrasings are unseen templates. |
| Training | Full fine-tune, 8 epochs, AdamW + one-cycle, batch 64, on the NVIDIA RTX 2000 Ada (8 GB): **105 s**. `nice -n 19 ionice -c3`. |
| Files | `s1.int8.onnx` **23.2 MB** (dynamic int8), `s1.onnx` 91.6 MB (fp32), `tokenizer.json` 0.7 MB, `labels.json`. sha256 in `export.json`. |
| Latency | **p50 2.3 ms, p95 3.1 ms** per request on CPU (2 threads, onnxruntime 1.32, tokenisation included). RAM < 150 MB. |

## Evaluation (int8 ONNX, held-out test split, 1,002 rows)

| Confidence gate (act) | Route acc | Act precision (argv) | Act recall (argv) | Abstained |
|---|---|---|---|---|
| none | 98.4 % | 96.6 % | 97.6 % | 0 |
| **0.5 (recommended)** | 96.5 % | **98.8 %** | 97.3 % | 22 |
| 0.7 | 93.5 % | 99.6 % | 94.1 % | 56 |
| 0.9 | 88.5 % | 100 % | 88.3 % | 108 |

Per route (fp32, no gate): act 100 %, type 100 %, answer 100 %, describe 100 %, ground 100 %,
escalate 100 %, stop 100 %, **pilot 85.3 %** (unseen multi-step chains sometimes look like a single
action; the confidence gate catches most). Perception 98.4 %. Confirm-class actions predicted as a
safe action: **0**.

Obuntu eval set (`gen_eval.py`, balanced router items + intent test items), vs today's rules:

| | voice.router rules (today) | S1 int8 |
|---|---|---|
| Intent: exact argv | 1.7 % (covers 24 %) | **97.7 %** |
| Router: route | 46.9 % | **96.9 %** |

## Limits (honest)

- All data is templated. Real people phrase things differently; expect lower accuracy until real
  (opt-in) and LLM-paraphrased data are added. The numbers above measure generalisation to unseen
  templates, not to real speech.
- English only. ASR errors are simulated with a small mis-hearing list.
- Abstain (gate) must fall back to today's `voice.router` rules or ask the person; never guess.

## Plugging it in (next)

- Runtime: Rust `obuntu-s1` (crates `ort` + `tokenizers`), JSON line in → JSON line out, model from the
  `obuntu-model-router` package (download on demand, sha256 pinned).
- Voice: `voice.router.route(text, ctx, classify=s1)`; S1's `act` + argv replaces `quick_action()` when
  confidence ≥ 0.5; otherwise today's rules run unchanged.
- Pilot: before `pilot_loop.run_native_task()`, `act` → run the action (no loop), `ground` → single
  grounding step, `pilot` → loop; `needs_screen`/`perception` decide whether the first observation
  takes a screenshot.
- Escalation: `escalate` + `job` → `ai.orchestrator.choose(job)`.
- Every action still goes through Obuntu's safety classifier; `confirm`-class actions always show the
  approval card.
