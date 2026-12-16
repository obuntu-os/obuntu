# Voice: end-of-turn, talk-over, spoken replies, faster speech-to-text (Experimental)

Ideas taken from Omarchy's voice assistant (omacom/omarchy PR 22028, MIT) and built the Obuntu way: optional, local, off or "auto when installed", nothing in git that is a model. Status of every part: **Experimental** (feature `voice-duplex`). Nothing here has been tried with the owner's real voice on the real desktop; tests use synthetic audio only.

## 1. Know when you have finished speaking (`voice/turn.py`)

A fixed pause ends a request too early when you stop to think and too late when you are plainly done. Two small models fix that:

| Model | Job | Licence | Size | Cost here (28-thread laptop, busy: load average ~20) |
|---|---|---|---|---|
| Silero VAD v5.1.2 | is it speech right now (32 ms frames) | MIT, Silero Team | 2.3 MB | 0.27 ms per frame |
| Smart Turn v3.2 (CPU, int8) | has the speaker finished their turn (listens to the last 8 s: tone, trailing "and", fillers) | BSD-2-Clause, Daily / pipecat-ai | 8.7 MB | ~75 ms per pause (+3 ms our log-mel front end) |

Policy (`turn.policy`, pure): after 0.3 s of quiet, a turn judged finished with p >= 0.8 ends now (instead of the 0.45 s fixed pause, and instead of waiting 1.2 s before a multi-phrase request is sent); judged clearly unfinished (p < 0.3) is waited for up to 2.1 s; anything in between keeps exactly the old fixed pause, so it is never worse than before. Short phrases that are not instant commands are already stitched into one request (`pending`), so a request spoken in pieces runs once, after the real end. Settings (`obuntu-voice set turn_detection auto|off`): auto = used when the models are installed, otherwise the fixed pause.

Install: `obuntu-model-fetch turn` (two files, upstream pinned revisions, sha256 checked, `LICENSE-NOTES.txt` next to them). Removing the folder switches it off. The Whisper log-mel front end is our own numpy code, checked against the reference extractor: max difference 1.7e-5 on 3 test signals.

**Measured** (`tools/bench/turn_bench.py`, synthetic Kokoro speech + 4 test clips; no microphone): finished sentences are judged finished 24/24 (mean p 0.96). Unfinished fragments are **not** reliably detected on synthetic speech (4/20 below 0.6): a text-to-speech voice always ends a fragment like the end of a sentence, so this set cannot show Smart Turn's real strength (human trailing-off, hesitation sounds). I did not record anyone to measure it; this part needs the owner's own speech to be called accurate. What the numbers do show: finished speech is never held back, the time cost is small, and a doubtful judgement falls back to the old pause.

## 2. Talk over the assistant (`voice/duplex.py`, `obuntu-voice-duplex`) and media ducking (`voice/duck.py`)

**Echo cancellation.** `obuntu-voice-duplex on` starts PipeWire's WebRTC echo canceller (`libpipewire-module-echo-cancel`, monitor mode, so it cancels whatever really comes out of the speakers: the assistant's voice, music, a video) as a small background `pipewire -c` client (a transient systemd user unit, so `off` stops it cleanly; `--persistent` also writes `~/.config/pipewire/pipewire.conf.d/70-obuntu-echo-cancel.conf` so it is loaded at every login). It adds **one** extra microphone, "Obuntu echo-free mic" (`obuntu_echo_free_mic`), and Obuntu Voice records from it only while the setting `talk_over` is on and that node really exists (never a dead target).

What it deliberately does not touch, for the owner's audio setup:
- the **hardware microphone gain**: the canceller runs with WebRTC gain control, noise suppression and high-pass all OFF, so it cannot move the level that `obuntu-mic-level` and the WirePlumber soft-mixer drop-in (`51-obuntu-mic-level.conf`) hold fixed;
- the **default microphone**: the new node has a low priority (100), so nothing else switches to it;
- the **"Voice Mic" filter chain** (`voice_mic`, high-pass 90 Hz): when that node exists the canceller is pinned to listen to it, so its filtering stays in front. The canceller's own reference is the speaker monitor.

Tested in a **private PipeWire daemon with null devices** (no sound card, no microphone): the module arguments load, the extra source appears next to an untouched fake "voice_mic", and `off` removes it. Not tested: how well it cancels real room echo on the real laptop (needs a real speaker + microphone test with the owner). It is off by default.

**Media ducking.** With `duck_media` on, other apps' streams are turned to 25% while a voice session listens and put back **exactly** when it ends: per channel, raw volume numbers (so a 100% / 80% balance comes back as 100% / 80%, not 100% / 100%). If you move a stream's slider yourself meanwhile, your value is kept; streams that start while ducked are ducked too; the assistant's own streams, paused and muted streams are never touched; a crash leaves a small state file in the runtime folder and the next start restores from it. Off by default.
