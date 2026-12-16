# AI latency: where the time goes, and what was changed

Measured on the development laptop (Intel 28-thread CPU, desktop idle, other background jobs running, so numbers are noisy by ±20%) with `python3 tools/bench/ai_latency.py` (reads only: no clicks, no keys, no screenshots of the real screen, no clipboard; the Pilot loop runs in a throw-away HOME with fake model/screen/actuator; the screen detector is timed on a synthetic picture). Medians.

| Step | Before | After | What changed |
|---|---|---|---|
| Voice command -> S1 decision, voice listener (model resident) | 4.4 ms | 4.5 ms | nothing needed: the listener already kept S1 loaded |
| S1 asked from a **new process** (Pilot CLI, AI task router, `obuntu-computer`, any script): binary `classify` | 395-415 ms | ~8 ms | shared per-user daemon `obuntu-s1 daemon` (started at login, or on demand; `classify` and the Python client use its private socket) |
| ... same, whole fresh Python process incl. imports | 473-484 ms | 110 ms | same (Python start-up + imports are now most of it) |
| Daemon start (once per login, off the hot path) | - | ~400 ms + ~70 MB; exits after 2 h idle | `exec-once = obuntu-s1 daemon --idle-exit 7200` |
| Screen element detector, per screen (1920x1080, 8 threads, warm) | 529 ms (329 ms in the controlled held-out run) | 269 ms (168 ms controlled; 95 ms at 768 px) | input no longer padded to a 1024x1024 square (fully convolutional net: same boxes, recall 0.670 vs 0.665 on 80 held-out screens), half the cores up to 8 threads (was 4); `OBUNTU_SCREEN_DET_SIZE=768` trades a little recall for another 1.7x |
| Perception snapshot, agent layer off | 85 ms | 85 ms | unchanged |
| Perception snapshot, agent layer on (own process, then stopped) | 59 ms | 59 ms | not made the default: saves ~25 ms of a 3-20 s step and costs ~36 MB plus toolkit accessibility switched on for every app |
| Obuntu UI self-description read (`qs ipc call ui describe`) | 57 ms | 57 ms | 49 ms of it is starting the `qs` client itself; it is the floor of every perception call |
| Pilot loop overhead per step (excluding model, screen, actuator) | 13.7 ms | 13.7 ms | nothing to win: the loop is not the bottleneck |
| Fixed waits per step | 250 ms after each action + settle (0 with the agent layer, 150-450 ms + captures without) | unchanged | removing them risks reading a half-updated screen |
| Model call per step | 8-20 s (`claude -p`), ~3 s local VLM | **skipped for every request S1 answers alone** | decision-model cascade, docs/models/cascade.md |
| Python start-up on hot paths | bare 27 ms; `voice.router` 57; `computer.perception` 176; `computer.agent` 195 | same | not touched (S1 / cascade import adds ~10 ms) |

## What dominates

A Pilot step is the model call (3-20 s) plus reading the screen (60-100 ms with the accessibility tree, +0.17-0.5 s with the detector or OCR, +~3 s for a local screenshot model). Everything on this page is below 1% of a step except the 400 ms model load that every new process used to pay, the detector and the LLM call itself. So the biggest wins are (1) the resident S1 and (2) not calling the LLM at all when the decision model is sure (about 57% of Obuntu's own one-step commands; about 1 in 50 of arbitrary real requests, which are mostly not Obuntu actions).

## GUI-Owl on the GPU (llama.cpp)

See the section below once measured (the GPU was busy with training during this task).
