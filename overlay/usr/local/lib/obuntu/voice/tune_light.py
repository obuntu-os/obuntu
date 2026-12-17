#!/usr/bin/env python3
"""Light, on-device tuning of speech recognition to one person's voice (no PyTorch, no GPU needed).

    python3 voice/tune_light.py --profile ID [--min-gain 0.10]

Works with plain faster-whisper on the CPU. From the person's enrolment takes it learns
  * a personal vocabulary (words the stock model misses) used as Whisper's initial prompt, and
  * pronunciation corrections ("how it was heard" -> "what was said"),
using only the "train" prompts. Word error rate (WER) is then measured honestly on the HELD-OUT
prompts before and after. The result is ADOPTED ONLY IF it lowers WER by --min-gain (relative);
otherwise nothing changes (the profile is left exactly as it was: automatic rollback).

Progress: <profile>/tune/status.json (same shape as tune_asr.py). Audio never leaves the computer.
"""
from __future__ import annotations

import argparse
import collections
import difflib
import json
import pathlib
import re
import sys
import time

if not __package__:
    sys.path[0] = str(pathlib.Path(__file__).resolve().parents[1])
from voice import enrol as en  # noqa: E402
from voice import profiles as vp  # noqa: E402
from voice import tune_asr as ta  # noqa: E402

MAX_VOCAB = 40


def norm(t: str) -> list[str]:
    return " ".join(re.sub(r"[^a-z0-9' ]+", " ", t.lower()).split()).split()


def wer_of(refs, hyps) -> float:
    errs = words = 0
    for r, h in zip(refs, hyps):
        r, h = norm(r), norm(h)
        d = list(range(len(h) + 1))
        for i in range(1, len(r) + 1):
            prev, d[0] = d[0], i
            for j in range(1, len(h) + 1):
                cur = min(d[j] + 1, d[j - 1] + 1, prev + (r[i - 1] != h[j - 1]))
                prev, d[j] = d[j], cur
        errs += d[len(h)]
        words += len(r)
    return errs / max(1, words)


def learn(pairs, min_count: int = 2) -> tuple[list[str], dict]:
    """pairs = [(reference text, what the stock model heard)] -> (vocabulary, corrections)."""
    missed: collections.Counter = collections.Counter()
    swaps: collections.Counter = collections.Counter()
    for ref, hyp in pairs:
        r, h = norm(ref), norm(hyp)
        for op, i1, i2, j1, j2 in difflib.SequenceMatcher(a=r, b=h, autojunk=False).get_opcodes():
            if op in ("replace", "delete"):
                for w in r[i1:i2]:
                    missed[w] += 1
            if op == "replace" and i2 - i1 <= 3 and j2 - j1 <= 3:
                swaps[(" ".join(h[j1:j2]), " ".join(r[i1:i2]))] += 1
    corrections = {}
    for (heard, said), n in swaps.most_common():
        if n >= min_count and heard != said and heard not in corrections:
            corrections[heard] = said
    vocab = [w for w, _n in missed.most_common() if len(w) > 2][:MAX_VOCAB]
    return vocab, corrections


def make_transcriber(spec: str):
    """transcribe(wav_path, prompt) -> text, through faster-whisper on the CPU."""
    import wave
    import numpy as np
    from faster_whisper import WhisperModel
    fw = WhisperModel(spec, device="cpu", compute_type="int8", cpu_threads=2)

    def transcribe(path, prompt: str = "") -> str:
        with wave.open(str(path), "rb") as w:
            a = np.frombuffer(w.readframes(w.getnframes()), dtype=np.int16).astype(np.float32) / 32768.0
        segs, _ = fw.transcribe(a, beam_size=1, language="en", initial_prompt=prompt or None)
        return " ".join(s.text.strip() for s in segs)
    return transcribe


def run(pid: str, transcribe, min_gain: float = 0.10) -> dict:
    """Tune and judge. `transcribe(wav, prompt)` is injected (tests use a fake; no model, no network)."""
    rd = ta.readiness(pid)
    if not rd["ready"]:
        ta.write_status(pid, state="error", message=rd["message"], method="light")
        return {"state": "error", "message": rd["message"]}
    takes = en.good_takes(pid)
    train = [(w, p["text"]) for w, p in takes if p.get("split") != "heldout"]
    held = [(w, p["text"]) for w, p in takes if p.get("split") == "heldout"]
    ta.write_status(pid, state="running", message="Listening to your recordings with the normal model…", method="light")
    train_pairs = [(t, transcribe(w, "")) for w, t in train]
    base_hyps = [transcribe(w, "") for w, _t in held]
    refs = [t for _w, t in held]
    before = wer_of(refs, base_hyps)
    ta.write_status(pid, state="running", message=f"Learning this voice (word error rate now {before:.0%})…",
                    method="light", wer_before=before)
    vocab, corr = learn(train_pairs)
    cur = vp.get(pid)["asr"]
    prompt = ", ".join(vocab)
    cands = {"corrections": (base_hyps, "", corr),
             "vocabulary+corrections": ([transcribe(w, prompt) for w, _t in held], prompt, corr)}
    best = None
    for name, (hyps, _pr, c) in cands.items():
        w_after = wer_of(refs, [vp.apply_corrections(h, c) for h in hyps])
        if best is None or w_after < best[1]:
            best = (name, w_after)
    after = best[1]
    gain = (before - after) / before if before > 0 else 0.0
    better = after < before and gain >= min_gain
    result = {"method": "light", "wer_before": round(before, 4), "wer_after": round(after, 4),
              "relative_gain": round(gain, 4), "adopted": False, "heldout": len(held),
              "train_seconds": rd["train_seconds"], "learned": best[0]}
    if not better:
        ta.write_status(pid, state="not-better", message="Tuning didn't improve recognition for this voice, so nothing changed.",
                        **result)
        return {"state": "not-better", **result}
    use_vocab = best[0] == "vocabulary+corrections"
    out = vp._private_dir(vp._private_dir(ta.tune_dir(pid) / "adapters") / time.strftime("%Y%m%d-%H%M%S"))
    previous = {"vocab": list(cur["vocab"]), "corrections": dict(cur.get("corrections") or {})}
    vp._write_json(out / "eval.json", {**result, "adopted": True, "previous": previous})
    merged = list(previous["vocab"]) + [w for w in (vocab if use_vocab else []) if w not in previous["vocab"]]
    vp.update(pid, vocab=merged, corrections=corr)
    result.update(adopted=True)
    ta.write_status(pid, state="done", message=f"Done: recognition errors down {gain:.0%} for this voice.", **result)
    return {"state": "done", **result}


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--profile", required=True)
    ap.add_argument("--min-gain", type=float, default=0.10)
    a = ap.parse_args(argv)
    try:
        from voice import engine as ve
        res = run(a.profile, make_transcriber(ve.model_for("dictation") or "base.en"), a.min_gain)
    except SystemExit:
        raise
    except Exception as e:  # noqa: BLE001
        ta.write_status(a.profile, state="error", message=f"Tuning failed: {e}"[:300], method="light")
        raise
    return 0 if res["state"] in ("done", "not-better") else 2


if __name__ == "__main__":
    sys.exit(main())
