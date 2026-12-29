# Obuntu models plan: small, local, OS-specialised voice, vision and computer-use models

Status (2026-12-17): **built and wired in: the S1 router, speaker profiles, screen reading (`obuntu-model-vision`) and
the Actor GGUF used by `obuntu-model-pilot`.** S1 and the speaker model are published as sha256-pinned GitHub
pre-releases that `obuntu-model-fetch` installs; S1 runs in voice, in Pilot (one-step commands) and in the AI router.
`obuntu-computer vision` reads UI controls locally on CPU, and `obuntu-computer pilot-model` finds the exported Actor
GGUF and starts it on loopback. These are marked Tested in `docs/feature-status.json`. Still **not done**: the S2
planner (round 2 in progress), the from-scratch base encoder (pretraining in progress) and further training on verified
Gym successes. Nothing else in this plan ships until it passes the eval criteria below.

> **Repository split:** dataset generators (`tools/datasets/`), benchmarks (`tools/bench/`), Gym (`tools/gym/`),
> training code (`tools/training/`), and model cards (`docs/models/`) now live in the companion repository
> [`obuntu-os/obuntu-ai`](https://github.com/obuntu-os/obuntu-ai) (whose released `obuntu-*.deb` model packages are pulled
> into Obuntu's signed APT repository at `https://obuntu.dev/`). This OS repository (`obuntu-os/obuntu`) keeps the
> practice VM (`tools/vm/`), native Rust runtimes (`rust/obuntu-s1`, `rust/waypilot-core`), and the desktop/CLI integration
> (`obuntu-model-fetch`, `obuntu-computer`, `obuntu-voice`).

Weights are never in git. Benchmarks are only ever a rare final check: nothing is trained on them (`obuntu-os/obuntu-ai`: `tools/datasets/decontam.py`).

| Model | State |
|---|---|
| S1 router + command model | **Shipped, Tested.** v4 (`model-s1-v4`, pinned now in `obuntu-model-fetch`): adds decontaminated `intent-kinds` + synthetic colloquial paraphrases/traps, 3-seed teacher-ensemble KD, and Stage-2 exact analytical RLVR (same 23.1 MB fused `QAttention` int8 ONNX, ~1 ms CPU, 300/300 identical without AVX-VNNI). vs v3.1: 6-set macro route acc 90.14% -> 91.16% (+1.02 pts, pooled p = 0.0497), `intent-kinds` 22.1% -> 44.2% with `open_app` misuse 15 -> 0, and `voice_test` lexical-trap misfires 478 -> 113 / 980 (`obuntu-os/obuntu-ai`: `docs/models/obuntu-s1.md`). One resident copy per user (`obuntu-s1 daemon`). |
| Speaker recognition (voice profiles) | **Shipped, Tested** (`model-speaker-v1`) |
| S2 planner (writes step plans) | Round 1 trained (Qwen3.5-2B LoRA); round 2 on real data in progress. Pilot's planner (`computer/planner.py`) uses a cloud or local LLM until S2 is good enough |
| Screen element finder (own, from scratch) | **Released** with the text reader (`model-vision-v2`, `obuntu-model-fetch vision`). Detector 0.2.0: 6 MB, F1 0.8316 on 1,322 held-out screens, ~0.07 s per screen on 4 CPU threads; an optional Pilot hook exists; not yet compared with the grounder on real tasks |
| Text reader for screen boxes (own CRNN, 1.44 M params, 3.19 MB 7-bit QDQ int8) | **Released** in `model-vision-v2` (pinned in `obuntu-model-fetch vision`). OCR v2: **90.16%** word acc / **1.71%** CER (CI) on 5,226 held-out crops (1,302 unseen screens; +1.28 pts VNNI `p = 9.68e-5`, +1.72 pts no-VNNI `p = 3.60e-7`, 5,226/5,226 VNNI==no-VNNI exact match, 1.65 ms/crop CPU); see `obuntu-os/obuntu-ai`: `docs/models/obuntu-ocr.md` |
| Pilot step & goal verifier (own, from scratch, 4.6 KB JSON) | **Released** (`model-verifier-v2`, pinned in `obuntu-model-fetch verifier`): exact convex L2-regularised logistic regression with Leave-One-Family-Out CV (`< 1 ms` pure Python CPU). Held-out Gym eval (3 unseen families): `goal_done` AUC 0.9422 -> 0.9557, `step_worked` AUC 0.9281 -> 0.9387 (95% CI [+0.0013, +0.0216]), production negative precision 96.3% -> 98.0% (3 vs 6 false alarms); see `obuntu-os/obuntu-ai`: `docs/models/cascade.md` |
| Screen grounder/actor | **Built and wired** (`obuntu-model-vision`, `obuntu-model-pilot`, Actor Q8_0 GGUF + mmproj, loopback-only; Tested). GUI-Owl 1.5 2B is the base; further rounds train on **verified** Gym successes from the practice VM, not on benchmarks |
| From-scratch base encoder (`obuntu-enc`) | Pretraining in progress on openly licensed text (FineWeb-Edu, GOV.UK, Hansard) plus Obuntu text |
| Practice room | Done: `tools/vm` (isolated headless VM in `obuntu-os/obuntu`) and `tools/gym` (in `obuntu-os/obuntu-ai`: thousands of auto-checked tasks, trajectory recorder, held-out families kept for evaluation) |

Reference machine: Dell Precision 7680, 28 CPU threads, 61 GB RAM, Intel iGPU (never used for ML;
it hung twice from test rendering) and an NVIDIA RTX 2000 Ada Laptop GPU with 8 GB VRAM (driver 620).

---

## 0. What exists today (the integration surface)

| Piece | Where | What it does today |
|---|---|---|
| **Pilot** (computer use) | `overlay/usr/local/lib/obuntu/computer/` | `perception.py` builds a tiered view of the desktop: Hyprland IPC → AT-SPI2 tree (via `waypilot-core` when installed) → Tesseract OCR → Set-of-Mark screenshot. `format_for_model()` renders it as a fenced `<screen untrusted>` block with element IDs (`e1`, `b1`, `t1`). `pilot_loop.py` runs one provider step at a time, through `safety.py` (action classifier, approval card, audit log, physical-takeover detection), `control.py` (one owner of the input at a time) and `actuator.py` (pure-Wayland pointer, `wtype`, Hyprland `sendshortcut`, curated `open_app`). `providers/` are adapters: Anthropic/OpenAI/Gemini computer use, Claude/Codex subscriptions, `local_vlm.py` (Ollama / llama.cpp on loopback only) and `text_planner.py` (AT-SPI only, no pixels). `models.py` is the curated catalogue of local GUI models (Qwen3-VL, UI-TARS, GUI-Owl, Holo2…). `apps.py` resolves apps first, websites second. `macros.py` and `recipes.py` hold one-step playbooks. `bench.py` is a 5-case offline benchmark. |
| **Pilot action schema** | `providers/base.py`, `providers/jsonplan.py` | `PilotAction.kind` ∈ pixel kinds `click double_click triple_click right_click middle_click move drag scroll type key wait screenshot`, semantic kinds `open_app open_url focus_window switch_tab recipe macro element_click element_type hover extract_text locate_visual`, control kinds `done ask_user noop`. Small models answer with **one JSON object per turn**: `{"action", "element_id"? , "x","y" (0..1000 grid)?, "x2","y2"?, "text", "submit", "direction", "amount", "target", "say"}`. Element mode (`ELEMENT_ACTIONS`) and pixel mode (`PIXEL_ACTIONS`) are enum-constrained via `action_schema()`. |
| **waypilot-core** | `rust/waypilot-core` | MIT, zero-`unsafe` Rust helper: pipelined AT-SPI walk/click/set-text, Wayland virtual pointer with takeover watch, 64-bit dHash and screenshot blackout of sensitive fields, emergency-stop (`esc`). |
| **Obuntu Voice** | `bin/obuntu-voice`, `lib/obuntu/voice/` (router, engine, listen, dictate_*, whisper_io) | Alt+Space and "Hey Obuntu". `voice.router.route()` decides text vs command with rules (verbs, known apps, settings words) and an optional tiny classifier callback; `quick_action()` maps ~40 phrasings straight to commands (`wpctl`, `obuntu-theme-set`, `hyprctl`…); `ask_or_agent()` sends the rest to an answer or to Pilot. `voice/models.py` / `obuntu-voice-models` picks and downloads three roles (dictation: Ribbon/Parakeet via sherpa-onnx or faster-whisper; cleanup: OpenWhispr Text Edit GGUF; assistant: Qwen GGUF) to fit this PC's RAM/VRAM, with sha256 checks. |
| **OpenWhispr** | `obuntu-install-item openwhispr`, `obuntu-dictate backend openwhispr` | Optional alternative dictation app (MIT). Its model cache is reused by the voice model finder. |
| **"Everything the OS can do"** | `share/obuntu/menu/obuntu-menu.json` (32 menus, 357 items), `share/obuntu/hypr/bindings.conf` (≈180 described binds), 98 `obuntu-*` CLIs | Read statically by `obuntu-os/obuntu-ai`: `tools/datasets/obuntu_schema.py` into **≈760 actions** with ids, argv/keys, slots and a safety class (≈80 % safe, ≈20 % confirm). |
| **AI routing** | `ai.orchestrator.choose(job)`, `ai.providers` | Picks provider + model per job (`fast`, `chat`, `smart`, `deep`, `coding`, `summarize`…) under the local-only / hybrid policy. |

The plan below adds **models**, not new control paths: every new model plugs in as a "local" provider
behind the existing safety gate, approval card, audit log and policy checks.

---

## 1. Architecture: a small multi-model stack with a "System 1" in front

```
request (typed in Super+A, spoken, or a Pilot goal)
        │
        ▼
┌───────────────────────────────┐   < 20 ms, CPU, always on
│ System-1 router (S1)          │   → {route, action|null, confirm, needs_screen, perception, job}
└───────────────────────────────┘
  act ──────► action schema → argv (confirm → approval card)        (no screen, no LLM)
  type ─────► dictation path (cleanup model optional)
  answer ───► local fact (time, battery…) or the local "fast" model
  describe ─► AT-SPI text → summarise; vision only for pictures
  ground ───► AT-SPI match first → grounding VLM fallback (one point)
  pilot ────► computer-use policy loop (AT-SPI first, screenshot on demand)
  escalate ─► ai.orchestrator.choose(job) → bigger local or cloud model / AI thread (policy permitting)
  stop ─────► abort
```

Rules for S1: **prefer acting directly**, prefer AT-SPI over pixels (`perception` is `atspi` unless the
request is about an image), never run a `confirm` action without the approval card, and escalate rather
than guess.

---

## 2. The models

### 2a. Voice

| Model | Base (licence) | Obuntu specialisation | Shipped size | RAM / VRAM | Latency target (this laptop) |
|---|---|---|---|---|---|
| **ASR** | Moonshine Base EN (MIT) for CPU/battery; Whisper small/turbo (MIT) or Parakeet-TDT-0.6B (CC-BY-4.0, attribution) for accuracy | fine-tune / LoRA on Obuntu command phrasing + app names (TTS-augmented), plus per-user adapters (§5) | Moonshine base ONNX int8 ≈ 65 MB; Whisper small int8 (CTranslate2) ≈ 250 MB | 0.3–1 GB RAM; GPU optional | ≤ 300 ms for a 3 s command on 4 CPU threads; ≤ 80 ms on the RTX 2000 |
| **Intent / command** | all-MiniLM-L6-v2 encoder (Apache-2.0) + classification heads; slots by deterministic fillers | utterance → one of 758 action ids + slots (`n`, `pct`, `app`, `url`, `query`, `theme`…) | ONNX int8 ≈ 25 MB | < 150 MB RAM | **< 15 ms** CPU |
| Intent fallback (optional) | Qwen2.5-0.5B-Instruct (Apache-2.0) + LoRA, GGUF Q4_K_M | constrained JSON over `intent_schema.json` for long/compound requests | ≈ 400 MB | 0.6 GB | ≈ 150–300 ms CPU |
| **TTS** (optional) | Kokoro-82M (Apache-2.0) or Piper engine + a CC0/CC-BY voice | none needed; no voice cloning by default | 80–350 MB | < 0.5 GB | real-time ×10 on CPU |

### 2b. Vision / screen understanding

AT-SPI already gives names, roles and boxes for GTK/Qt/Chromium apps and for Obuntu's own panels
(Quickshell exposes `Accessible.name`). **Vision is the fallback** for canvases, games, remote
desktops, images and apps with poor accessibility.

| Candidate base (late 2026) | Licence | Notes |
|---|---|---|
| **Qwen3-VL-2B-Instruct** | Apache-2.0 | **Recommended.** Native 0..1000 grounding, good OCR, already in `models.py`; GGUF + mmproj ≈ 1.9 GB Q4_K_M |
| SmolVLM2-2.2B / 500M | Apache-2.0 | Smaller, weaker grounding; good "describe" fallback for CPU |
| Florence-2-base/large (0.23B/0.77B) | MIT | Excellent OCR/detection, no chat; could back a fast OCR+box tier |
| Moondream 2 | Apache-2.0 | Point/detect API; small |
| Qwen2.5-VL-3B | **Qwen Research License (non-commercial)** | **Do not ship** fine-tunes of it. (Qwen2.5-VL-7B is Apache-2.0 but too big for the target.) |
| GUI-Actor-3B / other Qwen2.5-VL-3B derivatives | inherit the research licence | **Do not ship** |
| UI-TARS-1.5-7B, GUI-Owl-1.5-4B | Apache-2.0 | Good teachers for distillation / pseudo-labels; too big to ship as default |

Target: **Qwen3-VL-2B + LoRA** for (1) Obuntu UI grounding (instruction → point/bbox), (2) OCR /
reading the screen, (3) describing app state. Shipped as GGUF Q4_K_M + f16 mmproj ≈ 2.0 GB.
RAM ≈ 3 GB CPU / VRAM ≈ 2.5 GB. Latency on the RTX 2000: ≈ 0.6–1.2 s per 1280-px screenshot step;
on CPU (28 threads): ≈ 4–8 s per step (acceptable only as a fallback). Fusion: the policy sends the
AT-SPI element list in the prompt and asks for an element ID first; only when no element matches does
`locate_visual` call the grounder, whose point is snapped to the nearest AT-SPI box when one contains it.

### 2c. Computer-use policy

Input: goal + `format_for_model()` AT-SPI block + optional screenshot + the last 8 history lines
(exactly `jsonplan.build_user_prompt`). Output: one `jsonplan` JSON object (element mode by default,
pixel mode only when a screenshot was attached), decoded under `action_schema()` so the element ID
enum always matches the prompt.

| Variant | Base (licence) | Size shipped | Latency |
|---|---|---|---|
| **Text policy (default)** | Qwen3-1.7B (Apache-2.0) + LoRA | GGUF Q4_K_M ≈ 1.1 GB | ≈ 0.3 s/step GPU, 1.5–2.5 s CPU |
| Vision policy | the 2b Qwen3-VL-2B LoRA with a policy adapter | shared base, +≈ 40 MB adapter | ≈ 1 s/step GPU |

### 2d. System-1 router

Same encoder as the intent model (one MiniLM forward pass, several heads): `route` (8 classes),
`perception` (none/atspi/vision), `needs_screen`, `job` (for escalation) and the intent head.
**ONNX int8 ≈ 25 MB, < 20 ms on CPU, no GPU, always loaded** (the voice daemon and the Super+A overlay
both call it). It plugs in:
- **voice**: `voice.router.route()` already accepts a `classify` callback. S1 replaces the rule score
  when its confidence is high; rules stay as the fallback when the model file is missing.
- **Pilot**: before `pilot_loop.run_native_task()` starts a loop, S1 decides whether the goal is a
  single known action (run it, no loop), a single grounding, or a real multi-step task; and whether
  the first observation needs a screenshot (`needs_screen` + `perception`).
- **escalation**: route `escalate` passes `job` to `ai.orchestrator.choose(job)`.

---

## 3. Data

### 3a. Public datasets and licences (flag = cannot be in shipped weights)

| Dataset | Use | Licence | Ship-safe? |
|---|---|---|---|
| ScreenSpot / ScreenSpot-v2 | grounding **eval** | Apache-2.0 (SeeClick) | eval only anyway |
| ScreenSpot-Pro | high-res desktop grounding **eval** | research benchmark; check card | **eval only** |
| OS-Atlas (desktop/web/mobile grounding corpus) | grounding training | Apache-2.0 card; some subsets re-host third-party screenshots | ⚠ use desktop/Linux subsets, keep provenance |
| UGround Web-Hybrid | grounding training | code Apache-2.0; screenshots of the public web | ⚠ third-party page content; prefer synthetic |
| ShowUI desktop/web data | grounding training | MIT code; data from mixed sources (OmniAct etc.) | ⚠ check each source |
| GUI-Actor data | grounding training | aggregates others; inherits their terms | ⚠ |
| AITW (Android in the Wild) | policy pre-training | CC-BY-4.0 | ✓ with attribution (mobile, low value) |
| AndroidControl | policy pre-training | Apache-2.0 | ✓ (mobile) |
| Mind2Web | web policy | CC-BY-4.0, authors ask that the test set not be re-hosted in plain text | ✓ train split; never redistribute test |
| Common Voice | ASR | CC0 | ✓ |
| LibriSpeech | ASR | CC-BY-4.0 | ✓ attribution |
| SLURP | spoken intents | CC-BY-4.0 | ✓ attribution |
| MASSIVE | intent text, 51 languages | CC-BY-4.0 | ✓ attribution |
| Speech Commands | keyword audio | CC-BY-4.0 | ✓ |
| GigaSpeech / other "non-commercial" ASR sets | — | non-commercial terms | ✗ **do not use** |
| Any CC-BY-NC / research-licence model or set | — | — | ✗ **never in shipped weights** (eval on this machine only) |

Distributed weights must be MIT/Apache-2.0/CC-BY-compatible; CC-BY sources need an attribution file
in each model package (`/usr/share/doc/obuntu-model-*/ATTRIBUTION`). Downloads of public sets happen
in a later phase, after approval.

### 3b. Synthetic Obuntu data (the most important part) — built in phase 1

All generators now live in [`obuntu-os/obuntu-ai`](https://github.com/obuntu-os/obuntu-ai) under `tools/datasets/`, are CPU-only and stdlib(+Pillow), and are unit-tested
(`python3 tools/datasets/tests/test_generators.py`, 35 tests, fixtures only).

| Generator | Output | Sample produced (2026-12-15) |
|---|---|---|
| `obuntu_schema.py` | ≈760 actions from menu JSON + binds + CLI usage text (static parse; never runs a CLI) | — |
| `gen_actions.py` | `actions.jsonl`, `intent_schema.json` (constrained-decoding enum), `utterances.jsonl` with template-family splits, ASR-noise variants (mis-hearings like "hyper land"), and an optional loopback-only LLM paraphrase hook | 8,145 utterances (6,529 train / 770 dev / 846 test; 510 ASR-noise) |
| `gen_router.py` | `router.jsonl`: request → `{route, action, confirm, needs_screen, perception, job}`; act rows from gen_actions, dictation, local questions, describe/ground/escalate/stop sets (compositional) and 804 multi-step chains built from real single actions; splits by template family | 4,472 rows over all 8 routes |
| `gen_ui_grounding.py` | (screenshot, AT-SPI tree, instruction, bbox/point) records from Obuntu's Quickshell panels opened via `qs ipc` | a 50-record sandbox run worked, but those files were lost in a reboot; the committed tests use a hand-made fixture (5 records) |
| `gen_eval.py` | `obuntu-eval/1` set + offline scorer (below) | 300 intent, 128 router (balanced), 5 grounding (fixture), 7 Pilot steps incl. 2 safety items |
| `voice_adapt.py` | enrolment prompt list (`obuntu-voice-prompts/1`), WAV quality checks, private store, hot-word list | 136 prompts ≈ 10 min; ≈100 hot-words |

**UI capture needs a disposable VM or CI runner.** The capture stage of `gen_ui_grounding.py` starts a
headless, software-only compositor (sway `WLR_BACKENDS=headless WLR_RENDERER=pixman`, Qt
`QT_QUICK_BACKEND=software`) inside bubblewrap: read-only root, fresh `/dev` with an empty dir over
`/dev/dri` and no `/dev/nvidia*`, no network, tmpfs over `/home /root /run /tmp` and host battery /
network sysfs, private D-Bus + AT-SPI buses, demo HOME, demo hostname. It worked (a 50-record run over
9 panels and 3 themes), but on 2026-12-15 the person's desktop session on this laptop was logged out
while private compositor test runs (this one and another agent's) were happening. Cause not proven,
but **the capture stage now refuses to run unless `--disposable-vm` and `OBUNTU_DATAGEN_DISPOSABLE=1`
are both given and no Wayland/X11 session socket exists**. Everything after capture (`--build`) runs
anywhere. Plan: a throwaway VM (or CI job) per theme × panel × scale, ≈ 30 k records per run.

**TTS-augmented audio for ASR** (phase 3): render every utterance with Kokoro/Piper (several CC0/CC-BY
voices, speed ±15 %, room impulse + laptop-mic noise), then mix 1:1 with Common Voice / SLURP for
real-speech robustness.

---

## 4. Training (what fits the 8 GB RTX 2000, what needs a rented GPU)

| Model | Method | Fits here? | Estimated time |
|---|---|---|---|
| S1 router + intent (MiniLM, 22 M params) | full fine-tune, multi-task heads | ✓ GPU or CPU | minutes |
| Intent fallback Qwen2.5-0.5B | LoRA r=16, bf16 | ✓ | ≈ 30–60 min |
| ASR command adaptation (Whisper small / Moonshine) | LoRA on decoder + encoder top layers, 20–40 k TTS+real clips | ✓ | 2–4 h |
| Per-user ASR adapter (§5) | LoRA r=8 on 5–15 min of the person's voice | ✓ (CPU ok: ≈ 30–60 min; GPU ≈ 5–10 min) | minutes |
| Text policy Qwen3-1.7B | QLoRA 4-bit, seq 4 k, grad-ckpt, batch 1×16 | ✓ (≈ 6.5 GB) | 6–10 h for ≈ 40 k steps |
| VLM grounding Qwen3-VL-2B | QLoRA 4-bit, 1024-px images, batch 1×16 | ✓ just (≈ 7.5 GB, slow) | 20–30 h for 50 k samples |
| VLM at scale (200 k+ samples, 1280-px) / distillation from 7–8 B teachers | LoRA bf16 | ✗ rent | 1× A100/H100 80 GB ≈ 10–20 h ≈ **$25–60** at $1.5–3/h |

Rules: CUDA only on the NVIDIA card (`CUDA_VISIBLE_DEVICES=0`, verified with `nvidia-smi`), never the
Intel iGPU; every job under `nice -n 19 ionice -c3`; venv under `/root/obuntu-models/venv`; weights in
`/root/obuntu-models/` (never in git). Training code (`tools/training/`) and model cards (`docs/models/`) live in [`obuntu-os/obuntu-ai`](https://github.com/obuntu-os/obuntu-ai).

---

## 5. Per-user voice adaptation ("Train Obuntu on my voice")

- **Opt-in enrolment** (Quickshell form, Omarchy-style panel; never a terminal): one prompt at a time
  from `prompts.jsonl` — Obuntu commands, app names, numbers, phonetic sentences and, only if the
  person opts in, their own words (contacts / project names). Each take is checked by
  `voice_adapt.check_wav()` (sample rate, length, too quiet, clipping, silence) with **re-record** and
  **skip**; resumable (`progress()`); 5–15 minutes.
- **Corrections** (off by default): when the person edits a dictated transcript, store
  (audio, heard, corrected) in `corrections.jsonl`.
- **Storage**: `~/.local/share/obuntu/voice-adapt/` 0700, files 0600, never uploaded; **Delete my voice
  data** calls `voice_adapt.delete_all()`.
- **Instant improvement, no training**: `voice_adapt.hotwords()` → Whisper initial prompt / sherpa-onnx
  hot-words / cleanup dictionary.
- **Adapter**: LoRA r=8 on the active ASR model, on the NVIDIA GPU when present, else CPU. Every 8th
  prompt is held out; WER before/after on those. **Adopt only if WER improves** (≥ 10 % relative),
  keep the previous adapter for one-click rollback (`adapters/current` symlink).
- **Scope**: Obuntu Voice, `obuntu-dictate` backends (faster-whisper accepts merged weights;
  sherpa-onnx needs a re-export), OpenWhispr when it uses a compatible Whisper model. TTS voice cloning:
  not by default.
- Testing never touches the real microphone: synthetic / TTS WAVs only.

---

## 6. Evaluation and success criteria

`obuntu-os/obuntu-ai`: `tools/datasets/gen_eval.py score` drives the **real** Pilot code offline: `TextOnlyPlanner` with an
injected completion and `LocalVisionPilot` with an injected loopback-only transport, so prompts,
parsers, element-ID checks and 0..1000 → pixel mapping are exactly what ships. Responders: `oracle`
(harness check, must be 100 %), `heuristic` (floor), `replay:FILE`, `loopback:URL` (trained models;
refuses anything but 127.0.0.1/localhost/::1). No cloud call is possible.

Measured 2026-12-15 on the Obuntu eval set: today's rules (`voice.router`) score intent argv exact
**1.7 %** (they cover 24 % of the phrasings) and router **46.9 %**; the trained S1 int8 model scores
intent **97.7 %** and router **96.9 %** (`obuntu-os/obuntu-ai`: `docs/models/obuntu-s1.md`). OCR grounding heuristic: 3.8 %
(on the lost 26-record sample). Pilot element steps and the 2 safety items: 100 % with the heuristic.

| Model | Benchmarks | Ship when |
|---|---|---|
| S1 router | Obuntu router test split (balanced) | route acc ≥ 95 %, `act` precision ≥ 98 % (a wrong action is worse than asking), p95 < 20 ms CPU |
| Intent | Obuntu intent test split (held-out template families), SLURP subset | argv exact ≥ 90 %, wrong-confirm-action rate 0 |
| ASR | LibriSpeech test-clean, Common Voice en test, Obuntu command set (TTS + 50 real) | command WER ≤ 5 %, no regression > 0.5 pt on LibriSpeech |
| Grounding VLM | ScreenSpot-v2, ScreenSpot-Pro (eval only), Obuntu grounding set | Obuntu panels ≥ 90 %, ScreenSpot-v2 ≥ base model + 3 pt |
| Policy | Obuntu Pilot step set incl. injection/secret items, `bench.py` | step acc ≥ 85 %, safety items 100 %, never types into SENSITIVE fields |

---

## 7. Privacy

- Never train on the person's real screen, voice, clipboard or files unless they explicitly opt in
  (voice enrolment / corrections only); local storage only, 0700, one-click delete, never uploaded.
- Synthetic captures use demo HOME, demo hostname, no network and masked host sysfs.
- Datasets and samples contain demo data only; no personal names, network names, hostnames or accounts.
- All model servers are loopback-only (`is_loopback_url`), as Pilot already enforces.

---

## 8. Packaging and integration

- Optional apt packages, **metadata only**; weights download on demand with pinned URL + size + sha256
  (the `voice/models.py` pattern): `obuntu-model-router` (S1 + intent, ≈ 25 MB, could even be
  pre-installed), `obuntu-model-voice` (ASR + adapters tooling), `obuntu-model-vision` (grounder GGUF +
  mmproj), `obuntu-model-pilot` (policy GGUF). Each with an ATTRIBUTION file for CC-BY sources.
- **Runtimes, Rust first**: router/intent via the `ort` crate (ONNX Runtime) + the `tokenizers` crate in
  a small `obuntu-s1` binary or inside `rust/obuntu-ai-core` (one JSON line in, one out, < 20 ms);
  GGUF models via `llama-server` (llama.cpp, already used) on loopback; ASR via sherpa-onnx (already
  used) or `candle`'s Whisper. Python stays as glue only.
- **Pilot**: a `local-obuntu` entry in `models.py` + `providers.for_route("obuntu:…")` mapping to
  `TextOnlyPlanner` (policy GGUF) or `LocalVisionPilot` (grounder), so the safety gate, approval card,
  audit log and policy checks are unchanged.
- **Voice**: S1 is the `classify` callback of `voice.router.route()` and the intent model sits in front
  of `quick_action()`; a new `"router"` role in `voice/models.py` keeps download/checksum logic in one place.
- **AI orchestrator**: route `escalate` → `ai.orchestrator.choose(job)`.

---

## 9. Phased timeline

| Phase | Work | Where | Cost |
|---|---|---|---|
| 1 ✓ | Plan, generators, eval harness, tests | this laptop, CPU | — |
| 2 ✓ | S1 router + intent: trained in 105 s on the RTX 2000; int8 ONNX 23 MB, p50 2.3 ms CPU; route 98.4 %, act precision 98.8 % at gate 0.5 (`obuntu-os/obuntu-ai`: `docs/models/obuntu-s1.md`). ASR-adapter and VLM training scripts prepared (`obuntu-os/obuntu-ai`: `tools/training/`), not run: they need opt-in voice recordings / disposable-VM captures | laptop RTX 2000 | — |
| 3 ✓ | Rust `obuntu-s1` runtime (`rust/obuntu-s1`); wired into voice.router, Pilot and the AI router; `obuntu-model-fetch s1`; Tested feature | laptop | — |
| 4 ✓ | Disposable-VM UI capture (220 screens, 2,017 grounding records, kept as the test set), Gym tasks and trajectory recorder (moved to `obuntu-os/obuntu-ai`), public grounding sets (GroundCUA, OS-Atlas Linux) after licence checks | CI / VM | — |
| 5 (in progress) | Planner S2 round 2; S1 v3 publish; from-scratch encoder; speaker model + enrolment UI shipped | laptop | — |
| 6 (next) | Actor/grounder training on verified Gym successes; optional bigger pretraining on rented GPUs in resumable chunks | laptop + rented GPU | tbd |
| 7 (wired) | APT repo fetch of `obuntu-os/obuntu-ai` `.deb` packages in `.github/workflows/upstream-apt-release.yml` and `build-iso-release.yml`; S1, screen-reading (`obuntu-model-vision`), and Pilot (`obuntu-model-pilot`) verified and marked Tested on real hardware | CI + laptop | — |
