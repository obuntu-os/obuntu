#!/usr/bin/env python3
"""Tune speech recognition to one person's voice (voice profiles; opt-in, local, background).

    python3 voice/tune_asr.py --profile ID [--base openai/whisper-small.en] [--min-gain 0.10]

Started by `obuntu-voice profile tune ID` (the Voices panel's "Tune speech recognition to this
voice" button) with a Python that has torch + transformers + peft (+ ctranslate2), at nice 19,
on the NVIDIA GPU only (CUDA_VISIBLE_DEVICES=0 and the device name is checked; never an iGPU).
Same method as tools/training/train_asr_adapter.py: LoRA (r=8, alpha=16) on Whisper's attention
(top-4 encoder layers + all decoder layers), trained on the person's enrolment takes whose
prompt is in the "train" split; word error rate (WER) measured on the held-out prompts before
and after. The tuned model is merged, converted for faster-whisper (CTranslate2) and ADOPTED
ONLY IF it beats the base by --min-gain relative WER and is no worse than the dictation model
in use now (when faster-whisper is importable to measure it). Otherwise it is discarded.

Progress: <profile>/tune/status.json {"state": "running|done|not-better|error", "message", ...}.
Audio never leaves the computer; nothing is uploaded.
"""
from __future__ import annotations

import argparse
import json
import os
import pathlib
import shutil
import sys
import time
import wave

if not __package__:
    sys.path[0] = str(pathlib.Path(__file__).resolve().parents[1])
from voice import enrol as en  # noqa: E402
from voice import profiles as vp  # noqa: E402

MIN_TRAIN_SECONDS = 120
MIN_HELDOUT = 6


def tune_dir(pid: str) -> pathlib.Path:
    return vp._private_dir(vp.profile_dir(pid) / "tune")


def write_status(pid: str, **kw) -> None:
    if not (vp.profile_dir(pid) / "profile.json").exists():
        raise SystemExit("the voice was deleted: stopping")   # "Delete this voice" while tuning
    vp._write_json(tune_dir(pid) / "status.json", {**kw, "ts": time.time()})


def status(pid: str) -> dict:
    return vp._read_json(vp.profile_dir(pid) / "tune/status.json", {}) or {}


def readiness(pid: str) -> dict:
    """Is there enough speech to tune? {"ready", "train_seconds", "heldout", "message"}."""
    takes = en.good_takes(pid)
    secs = 0.0
    held = 0
    for wav, p in takes:
        if p.get("split") == "heldout":
            held += 1
            continue
        try:
            with wave.open(str(wav), "rb") as w:
                secs += w.getnframes() / w.getframerate()
        except (OSError, wave.Error):
            pass
    ready = secs >= MIN_TRAIN_SECONDS and held >= MIN_HELDOUT
    msg = "" if ready else (f"Needs about {MIN_TRAIN_SECONDS // 60} minutes of recordings: "
                            f"{secs / 60:.1f} so far. Record more prompts first.")
    return {"ready": ready, "train_seconds": round(secs, 1), "heldout": held, "message": msg}


def base_for_runtime() -> str:
    """Hugging Face Whisper matching the dictation model in use (what the adapter replaces)."""
    try:
        from voice import engine as ve
        name = os.path.basename(str(ve.model_for("dictation") or "").rstrip("/")).lower()
    except Exception:  # noqa: BLE001
        name = ""
    for key, hf in (("distil-large-v3", "distil-whisper/distil-large-v3"), ("large-v3-turbo", "openai/whisper-large-v3-turbo"),
                    ("medium.en", "openai/whisper-medium.en"), ("small.en", "openai/whisper-small.en"),
                    ("base.en", "openai/whisper-base.en"), ("tiny.en", "openai/whisper-tiny.en"),
                    ("small", "openai/whisper-small"), ("base", "openai/whisper-base")):
        if key in name:
            return hf
    return "openai/whisper-small.en"


def find_python() -> str | None:
    """A Python with the tuning tools (torch, transformers, peft), or None."""
    import subprocess
    cands = [os.environ.get("OBUNTU_TUNE_PYTHON", ""),
             str(pathlib.Path.home() / ".local/share/obuntu/tune-venv/bin/python3"),
             str(pathlib.Path.home() / ".local/share/obuntu/dictate-venv/bin/python3")]
    for py in cands:
        if py and pathlib.Path(py).exists():
            r = subprocess.run([py, "-c", "import importlib.util as u, sys; sys.exit(0 if all(u.find_spec(m) for m in "
                                "('torch','transformers','peft')) else 1)"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            if r.returncode == 0:
                return py
    return None


def nvidia_available() -> bool:
    return pathlib.Path("/proc/driver/nvidia/version").exists()


def launch(pid: str) -> dict:
    """Start tuning in the background (LoRA on an NVIDIA GPU when PyTorch+PEFT exist, else the light CPU path). Returns {"ok", "message"}."""
    import subprocess
    vp.get(pid)
    cur = status(pid)
    if cur.get("state") == "running" and time.time() - float(cur.get("ts") or 0) < 3 * 3600:
        return {"ok": True, "message": "Already tuning this voice"}
    rd = readiness(pid)
    if not rd["ready"]:
        return {"ok": False, "message": rd["message"]}
    py = find_python() if nvidia_available() else None
    if not py:
        return launch_light(pid)
    write_status(pid, state="running", message="Starting…", base=base_for_runtime())
    log = open(tune_dir(pid) / "tune.log", "ab")
    os.chmod(tune_dir(pid) / "tune.log", 0o600)
    env = {**os.environ, "CUDA_VISIBLE_DEVICES": "0", "OMP_NUM_THREADS": "2", "PYTHONPATH": str(pathlib.Path(__file__).resolve().parents[1])}
    argv = [py, str(pathlib.Path(__file__).resolve()), "--profile", pid]
    if shutil.which("nice"):
        argv = ["nice", "-n", "19"] + argv
    subprocess.Popen(argv, stdout=log, stderr=subprocess.STDOUT, env=env, start_new_session=True)
    return {"ok": True, "message": "Tuning in the background on the NVIDIA GPU. You can keep using the computer."}


def find_light_python() -> str | None:
    """A Python with faster-whisper (CPU tuning, no PyTorch), or None."""
    import subprocess
    import sys
    cands = [os.environ.get("OBUNTU_TUNE_PYTHON", ""), str(pathlib.Path.home() / ".local/share/obuntu/dictate-venv/bin/python3"), sys.executable]
    for py in cands:
        if py and pathlib.Path(py).exists():
            r = subprocess.run([py, "-c", "import importlib.util as u, sys; sys.exit(0 if u.find_spec('faster_whisper') and u.find_spec('numpy') else 1)"],
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            if r.returncode == 0:
                return py
    return None


def launch_light(pid: str) -> dict:
    """The CPU path (vocabulary + pronunciation corrections, voice/tune_light.py), used when LoRA can't run."""
    import subprocess
    py = find_light_python()
    if not py:
        return {"ok": False, "message": "Tuning needs the speech engine (faster-whisper), which isn't installed on this computer."}
    write_status(pid, state="running", message="Starting…", method="light")
    log = open(tune_dir(pid) / "tune.log", "ab")
    os.chmod(tune_dir(pid) / "tune.log", 0o600)
    env = {**os.environ, "PYTHONPATH": str(pathlib.Path(__file__).resolve().parents[1])}
    argv = [py, str(pathlib.Path(__file__).with_name("tune_light.py")), "--profile", pid]
    if shutil.which("nice"):
        argv = ["nice", "-n", "19"] + argv
    subprocess.Popen(argv, stdout=log, stderr=subprocess.STDOUT, env=env, start_new_session=True)
    return {"ok": True, "message": "Tuning in the background. You can keep using the computer."}


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--profile", required=True)
    ap.add_argument("--base", default="")
    ap.add_argument("--epochs", type=int, default=4)
    ap.add_argument("--min-gain", type=float, default=0.10)
    a = ap.parse_args(argv)
    pid = a.profile
    base = a.base or base_for_runtime()
    try:
        return run(pid, base, a.epochs, a.min_gain)
    except Exception as e:  # noqa: BLE001
        write_status(pid, state="error", message=f"Tuning failed: {e}"[:300], base=base)
        raise


def run(pid: str, base: str, epochs: int, min_gain: float) -> int:
    rd = readiness(pid)
    if not rd["ready"]:
        write_status(pid, state="error", message=rd["message"], base=base)
        return 2
    takes = en.good_takes(pid)
    train = [(w, p["text"]) for w, p in takes if p.get("split") != "heldout"]
    held = [(w, p["text"]) for w, p in takes if p.get("split") == "heldout"]

    import numpy as np
    import torch
    from peft import LoraConfig, get_peft_model
    from transformers import WhisperForConditionalGeneration, WhisperProcessor

    if os.environ.get("CUDA_VISIBLE_DEVICES") != "0" or not torch.cuda.is_available() \
            or "NVIDIA" not in torch.cuda.get_device_name(0).upper():
        write_status(pid, state="error", message="Tuning runs only on the NVIDIA GPU, which isn't available now.", base=base)
        return 3
    dev = torch.device("cuda:0")
    write_status(pid, state="running", message="Loading the speech model…", base=base)
    proc = WhisperProcessor.from_pretrained(base)
    model = WhisperForConditionalGeneration.from_pretrained(base).to(dev)
    english_only = base.endswith(".en")

    def audio(path):
        with wave.open(str(path), "rb") as w:
            return np.frombuffer(w.readframes(w.getnframes()), dtype=np.int16).astype(np.float32) / 32768.0

    def norm(t: str) -> str:
        import re
        return " ".join(re.sub(r"[^a-z0-9' ]+", " ", t.lower()).split())

    def wer_of(refs, hyps) -> float:
        errs = words = 0
        for r, h in zip(refs, hyps):
            r, h = norm(r).split(), norm(h).split()
            d = list(range(len(h) + 1))
            for i in range(1, len(r) + 1):
                prev, d[0] = d[0], i
                for j in range(1, len(h) + 1):
                    cur = min(d[j] + 1, d[j - 1] + 1, prev + (r[i - 1] != h[j - 1]))
                    prev, d[j] = d[j], cur
            errs += d[len(h)]
            words += len(r)
        return errs / max(1, words)

    def wer(m) -> float:
        m.eval()
        hyps = []
        with torch.no_grad():
            for w, _t in held:
                feats = proc(audio(w), sampling_rate=16000, return_tensors="pt").input_features.to(dev)
                kw = {} if english_only else {"language": "en", "task": "transcribe"}
                ids = m.generate(feats, max_new_tokens=64, **kw)
                hyps.append(proc.batch_decode(ids, skip_special_tokens=True)[0])
        return wer_of([t for _w, t in held], hyps)

    before = wer(model)
    runtime_wer = None
    try:  # the dictation model in use now, through faster-whisper: the tuned model must not be worse
        from voice import engine as ve
        from faster_whisper import WhisperModel
        spec = ve.model_for("dictation")
        if spec:
            fw = WhisperModel(spec, device="cpu", compute_type="int8", cpu_threads=2)
            hyps = [" ".join(s.text for s in fw.transcribe(audio(w), beam_size=1, language="en" if english_only else None)[0])
                    for w, _t in held]
            runtime_wer = wer_of([t for _w, t in held], hyps)
            del fw
    except Exception:  # noqa: BLE001
        runtime_wer = None
    write_status(pid, state="running", message=f"Learning this voice (word error rate now {before:.0%})…", base=base,
                 wer_before=before)
    n_enc = model.config.encoder_layers
    targets = [f"model.encoder.layers.{i}.self_attn.{p}" for i in range(n_enc - 4, n_enc) for p in ("q_proj", "k_proj", "v_proj", "out_proj")]
    targets += [f"model.decoder.layers.{i}.{blk}.{p}" for i in range(model.config.decoder_layers)
                for blk in ("self_attn", "encoder_attn") for p in ("q_proj", "k_proj", "v_proj", "out_proj")]
    model = get_peft_model(model, LoraConfig(r=8, lora_alpha=16, lora_dropout=0.05, target_modules=targets))
    opt = torch.optim.AdamW([p for p in model.parameters() if p.requires_grad], lr=1e-4)
    for ep in range(epochs):
        model.train()
        for w, text in train:
            feats = proc(audio(w), sampling_rate=16000, return_tensors="pt").input_features.to(dev)
            labels = proc.tokenizer(text, return_tensors="pt").input_ids.to(dev)
            loss = model(input_features=feats, labels=labels).loss
            opt.zero_grad()
            loss.backward()
            opt.step()
        write_status(pid, state="running", message=f"Learning this voice: round {ep + 1} of {epochs}…", base=base,
                     wer_before=before)
    after = wer(model)
    gain = (before - after) / max(before, 1e-6)
    better = gain >= min_gain and (runtime_wer is None or after <= runtime_wer)
    ts = time.strftime("%Y%m%d-%H%M%S")
    result = {"base": base, "wer_before": round(before, 4), "wer_after": round(after, 4), "relative_gain": round(gain, 4),
              "wer_in_use": None if runtime_wer is None else round(runtime_wer, 4), "adopted": False,
              "train_seconds": rd["train_seconds"], "heldout": len(held)}
    if not better:
        write_status(pid, state="not-better", message="Tuning didn't improve recognition for this voice, so nothing changed.",
                     **result)
        return 0
    out = vp._private_dir(tune_dir(pid) / "adapters") / ts
    merged = out / "hf"
    model = model.merge_and_unload()
    model.save_pretrained(merged)
    proc.save_pretrained(merged)
    try:
        import ctranslate2.converters as cv
        cv.TransformersConverter(str(merged), copy_files=["tokenizer.json", "preprocessor_config.json"]).convert(
            str(out / "ct2"), quantization="float16", force=True)
    except Exception as e:  # noqa: BLE001
        write_status(pid, state="error", message=f"Tuned, but converting it for dictation failed: {e}"[:300], **result)
        return 4
    shutil.rmtree(merged, ignore_errors=True)
    vp._write_json(out / "eval.json", {**result, "adopted": True})
    prev = vp.get(pid)["asr"]["adapter"]
    vp.update(pid, adapter=str(out / "ct2"))
    result.update(adopted=True, previous=prev)
    write_status(pid, state="done", message=f"Done: recognition errors down {gain:.0%} for this voice.", **result)
    return 0


if __name__ == "__main__":
    sys.exit(main())
