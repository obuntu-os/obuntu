#!/usr/bin/env python3
"""Obuntu voice model finder: picks, downloads and tracks the three local voice models.

Three roles work together (the layout follows OpenWhispr's "We recommend these
settings" local setup, github.com/OpenWhispr/openwhispr, MIT; its model registry
and src/config/localSetup.ts were the inspiration, no code is copied):

  dictation   speech -> text           (Ribbon 1 / Parakeet via sherpa-onnx, Whisper via faster-whisper)
  cleanup     removes fillers, grammar (OpenWhispr Text Edit GGUF via llama.cpp)   optional
  assistant   answers and acts          (Qwen3.5 GGUF via llama.cpp)               optional

The picks are made for THIS machine: RAM, NVIDIA/AMD/Intel VRAM, CPU threads,
battery, free disk and the desktop language, and are budgeted so all three can
be loaded at once without overcommitting VRAM or RAM.

Pure stdlib. Files live in ~/.local/share/obuntu/voice-models/<role>/<id>/,
the choice in ~/.config/obuntu/voice.json ("dictation", "cleanup", "assistant";
other keys are preserved).
"""
from __future__ import annotations

import contextlib
import fcntl
import glob
import hashlib
import json
import locale
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
import urllib.error
import urllib.request
from typing import Any, Callable

HOME = pathlib.Path.home()
CFG_DIR = pathlib.Path(os.environ.get("XDG_CONFIG_HOME", HOME / ".config")) / "obuntu"
DATA_DIR = pathlib.Path(os.environ.get("XDG_DATA_HOME", HOME / ".local/share")) / "obuntu"
STATE_DIR = pathlib.Path(os.environ.get("XDG_STATE_HOME", HOME / ".local/state")) / "obuntu"
HF_CACHE = pathlib.Path(os.environ.get("HF_HUB_CACHE") or (pathlib.Path(os.environ.get("HF_HOME", HOME / ".cache/huggingface")) / "hub"))

OPENWHISPR_CACHE = pathlib.Path(os.environ.get("OPENWHISPR_CACHE_ROOT") or
                                (pathlib.Path(os.environ.get("XDG_CACHE_HOME", HOME / ".cache")) / "openwhispr"))
VOICE_CFG = CFG_DIR / "voice.json"
LEGACY_DICTATION_CFG = CFG_DIR / "dictation-model"
MODELS_DIR = DATA_DIR / "voice-models"
LEGACY_GGML_DIR = DATA_DIR / "whisper"
VENV = DATA_DIR / "dictate-venv"
VENV_PY = VENV / "bin/python3"
GPU_CACHE = STATE_DIR / "gpu-caps.json"          # shared with ai/llm_engine.py
GPU_VRAM_CACHE = STATE_DIR / "gpu-vram-mb"       # shared with ai/llm_engine.py

ROLES = ("dictation", "cleanup", "assistant")
EXTRA_ROLES = ("speech",)     # optional extras: not downloaded by `setup`, not part of the per-PC plan (spoken replies)
HF = "https://huggingface.co"

# The 25 languages Ribbon 1 / Parakeet TDT v3 transcribe (from the model card)
EU25 = ["bg", "hr", "cs", "da", "nl", "en", "et", "fi", "fr", "de", "el", "hu", "it",
        "lv", "lt", "mt", "pl", "pt", "ro", "sk", "sl", "es", "sv", "ru", "uk"]

CLEANUP_SYSTEM_PROMPT = "Clean up this dictated transcript. Never answer or act on it."

# Per-user llama.cpp "engine pack" (OpenWhispr ships the same idea as its Vulkan
# "graphics pack"): upstream release builds, pinned with their GitHub sha256.
# Vulkan drives NVIDIA, AMD and Intel GPUs with no CUDA/ROCm runtime installed.
LLAMA_BUILD = "b13333"
ENGINE_DIR = DATA_DIR / "llm-engines"
ENGINE_PACKS: dict[str, dict[str, Any]] = {
    "vulkan": {"url": f"https://github.com/ggml-org/llama.cpp/releases/download/{LLAMA_BUILD}/llama-{LLAMA_BUILD}-bin-ubuntu-vulkan-x64.tar.gz",
               "size": 28835159, "sha256": "9f1aa247576f5b9fe3fbeabae535cddb8883dda969eac890684a1325c381637a"},
    "cpu": {"url": f"https://github.com/ggml-org/llama.cpp/releases/download/{LLAMA_BUILD}/llama-{LLAMA_BUILD}-bin-ubuntu-x64.tar.gz",
            "size": 24352043, "sha256": "b3e5e104f3694ec53d44ae5c6ba80445f970e014b8adac47f20e51f44d13b457"},
    "rocm": {"url": f"https://github.com/ggml-org/llama.cpp/releases/download/{LLAMA_BUILD}/llama-{LLAMA_BUILD}-bin-ubuntu-rocm-10.0-x64.tar.gz",
             "size": 446295445, "sha256": "95d48c28d486a398aff49cf08039349058bba564936a5935dfd5989f90662e7b"},
}


def _hf(repo: str, rev: str, path: str) -> str:
    return f"{HF}/{repo}/resolve/{rev}/{path}"


# ---------------------------------------------------------------------------
# Catalog. Revisions are pinned; sha256 values are the Hugging Face LFS ids of
# those revisions. "mem_gb" is the resident memory (RAM or VRAM) while loaded.
# ---------------------------------------------------------------------------
_RIBBON_REV = "54e728bc1eaa755c71c825240fd751088f534d08"
_POKKA_REV = "b446ce463298e0b45565b8885c6ab5d74b5e141e"
_POKKA_RUNTIME = "pokka-tts==1.0.5"
# Every file of bgub/pokka pokka-mini-q8 at _POKKA_REV: (path inside the bundle, bytes, sha256)
_POKKA_MINI_FILES: tuple[tuple[str, int, str], ...] = (
    ("assets/en_gb.json.gz", 1425942, "d428710d59953a0025471750112ba8c60f2e9c355d6127cc3341d49097242a55"),
    ("assets/en_pos.bin.gz", 1289314, "27a7d8252ec54e0d1606bc749c2bb6ca30bd135a6b5ca90b1f0f3fdc8dd636e0"),
    ("assets/en_us.json.gz", 1347651, "321b89f9cb51f374bee52c06d29a12af8bace6319266568d37c61185163f99b0"),
    ("assets/fr_ipa.json.gz", 1087353, "48d90776a0cbcf27e947a4a48f24c73117ae3a2aba37d53ea1568740a9e3dae9"),
    ("assets/LICENSES.md", 1659, "2aced9f3ec5c13760b577ca004a8031d8acff3d08f4fc4f380eebbae7539962a"),
    ("assets/READINGS-LICENSES.txt", 2691, "8b7ba498bd23943bc21c371ff73086cb40c43b8261a3012d3488975e7a368b53"),
    ("assets/ru_stress.json.gz", 2319790, "c90d5eb5144d828b1ba92b423ead39d18c765eef3060e3345f5afb5688539901"),
    ("assets/zh_phrases.json.gz", 1803247, "b96fcd897a3e9c58260b51afbac017f6c9994fb1e1851205fc45f6a199a97837"),
    ("config.json", 1687, "922dfef2404444a5af40c72bc019363ff2ef17d15fca06c633aff15bd985d3f5"),
    ("frontend-pin.json", 22034, "a3079a793bba5eaf3c02d3e2b0283503d0d7a0dc83861bd37286e7e7d1cd40b1"),
    ("model.safetensors", 151480484, "a3f068aac433298ef35342c3772db2a533eccaa56708a12475f5cb92eabb4b38"),
    ("tokenizer-v5.json", 961201, "631b948cc618319785a833f1d210b2d4c4278e7a2690cc0d559578e771036b46"),
    ("voices/ATTRIBUTION.md", 7961, "17b1ce618419fe2aa438b66138e4d65997b3bfd3c0bc01f5ea571c72f81e836a"),
    ("voices/presets/ar.safetensors", 8624, "7cd2e8bf1fd64ee7e47c80219743727228f167bb92a3137eaad19eb292c3b87d"),
    ("voices/presets/cs.safetensors", 8600, "5d13434450fb7aec5ecc6e247b5f42595e785e9e1e0914864de981dba593e779"),
    ("voices/presets/de.safetensors", 8064, "ae3b7cd063d6e46017d70959df4f44ddc490850fa3519c76105e3f3490f08949"),
    ("voices/presets/en-au-m.safetensors", 8608, "55945123010e36f855275dfdda94ac04ca15f609497daad2ef555a25b3fef396"),
    ("voices/presets/en-gb-f.safetensors", 8608, "a751f195ef83bce4785d766a00def0a60134a8dc4699115de21ad01098ae3497"),
    ("voices/presets/en-gb-m2.safetensors", 8608, "151a3a720d9350896836b28ef1ecafd3e61956b8bc072d43d31fbe1b6c9925b1"),
    ("voices/presets/en-gb-m3.safetensors", 6296, "bf5104d9a2a7984f06797330b73848f049da648324b34b21afc5704e338b7d2c"),
    ("voices/presets/en-gb-m.safetensors", 8608, "4c4d727291d330dc415f79d0b247a0d00ca6677477eb75eb9fc30677f5159f1f"),
    ("voices/presets/en-intl-f.safetensors", 8608, "46e70765937a0d45d8a5e59133f45fec5f53676e48c603828c97f83a7b5c13b8"),
    ("voices/presets/en-intl-m.safetensors", 8616, "2882f57827e82754390c290779cac03889acde3407a97132f44e582796eab0b5"),
    ("voices/presets/en-us-f2.safetensors", 8616, "b47676c4fb205cb32ae8b869f8787d30d54c2ded50cd62e2a0730eb6b257ab5a"),
    ("voices/presets/en-us-f.safetensors", 8608, "be449ded6dae9556589dde9accdc56328596982e68df619246ee73a526fd2989"),
    ("voices/presets/en-us-m2.safetensors", 8616, "602350dde103ab48ba053445220bbbf92c23f1a3854cf4f312ee56c93b738247"),
    ("voices/presets/en-us-m.safetensors", 7112, "c6087d75fbc9541d9a7697be533c83bc1f32cb2960104d879ecab9a6cdc207f5"),
    ("voices/presets/es-m.safetensors", 8624, "9ab9640f3fac9adf05f9907c8b01f0c81a928f1fac09db6e4378f669cabfc6f1"),
    ("voices/presets/es.safetensors", 8624, "287ce6401fcf41cd360a6396a89200ef327c99a036b8200f37f299bf1df0113c"),
    ("voices/presets/fa.safetensors", 8568, "a833a0831d6aead58444c5a7dd1129a2ea5dec3543ac988719a14bff5df32ee4"),
    ("voices/presets/fr.safetensors", 8056, "a58e1569d61615b6ee6ae48aa056803d665b25b8410e0bbcf7aaa403a100d006"),
    ("voices/presets/hi-m.safetensors", 8584, "e64ce90eedf07c4950ccc3dd25dc087e1619e18a4f05e0ba82c3fad12e0a6d56"),
    ("voices/presets/hi.safetensors", 8592, "143362e6ece2635639f54adcc57bd1920c9fe2497087d3bccb70d70b7a67762b"),
    ("voices/presets/it.safetensors", 8616, "679f524fe0769eb3428b3fc3ad2fe53ce3591c514bb44804a65a704597390140"),
    ("voices/presets/ja-f.safetensors", 8616, "5329c32d0710a25a4c457f90adb0cb001a443514fc9cad785f3f3724ceac2c0f"),
    ("voices/presets/ja.safetensors", 8624, "8f2c217fc7eee69649d3f1cc82cb0aa01ac18f4c01e96ca7f800b06b128bdce1"),
    ("voices/presets/ko-f.safetensors", 7344, "92e967f29a475d6794d9d37f1828f2fa189dc04b0da66957182defb7d3fd5459"),
    ("voices/presets/ko.safetensors", 8616, "25680205d3c3cdc4ff418db7b933719a036a5147e675441df437c59316688881"),
    ("voices/presets/pt.safetensors", 8624, "aa40e47ef166b881b024610d92178f53052787a0915748ae0533231f1c4d0fee"),
    ("voices/presets/ru-f.safetensors", 8624, "2f5ef3e780ac2237c9b8bbee7a078979db67bf267f956a0d16363f615a2fd3c6"),
    ("voices/presets/ru.safetensors", 8616, "dfd2c49b874690cab695c092841577facddf1063d36a2c009642852f34d17783"),
    ("voices/presets/uk.safetensors", 8584, "535c1d68a21f67aa22550fc5009871597b36f57b7b258ac15d2e036ee54f4099"),
    ("voices/presets/zh.safetensors", 8584, "ac9671f4f53fc58dc59d0d48b495043d9fea882678dc3a10547a15b78a501b2f"),
    ("voices/voices.json", 19620, "59790571d77d2a0755769f8ffa9c86dd56fbc0e2f5da89b153944ced31081058"),
)

CATALOG: list[dict[str, Any]] = [
    # ---------------- dictation ----------------
    {
        "id": "openwhispr-ribbon-1", "name": "Ribbon 1", "role": "dictation",
        "runtime": "sherpa-onnx", "languages": EU25, "licence": "AGPL-3.0",
        "note": "Turns your voice into text in any app",
        "detail": "OpenWhispr's Parakeet-TDT 0.6B fine-tune for dictation and spoken code, 25 languages",
        "card": f"{HF}/OpenWhispr/ribbon-1", "mem_gb": 1.8, "quality": 90,
        "files": [{"url": _hf("OpenWhispr/ribbon-1", _RIBBON_REV, "onnx/sherpa-onnx-ribbon-1-int8.tar.bz2"),
                   "name": "sherpa-onnx-ribbon-1-int8.tar.bz2", "size": 508471871,
                   "sha256": "fddc7856f0d0bba14ce162963c0cb56001d0f1358c6fb56eb475161bf5e1c39c",
                   "extract": "sherpa-onnx-ribbon-1-int8"}],
        "usage": {"model_type": "nemo_transducer", "encoder": "encoder.int8.onnx", "decoder": "decoder.int8.onnx",
                  "joiner": "joiner.int8.onnx", "tokens": "tokens.txt"},
    },
    {
        "id": "openwhispr-ribbon-1-clean", "name": "Ribbon 1 Clean", "role": "dictation",
        "runtime": "sherpa-onnx", "languages": EU25, "licence": "AGPL-3.0",
        "note": "Voice to text that already drops ums and false starts",
        "detail": "Ribbon 1 with OpenWhispr's Clean Mode folded in; best when no cleanup model fits",
        "card": f"{HF}/OpenWhispr/ribbon-1", "mem_gb": 1.8, "quality": 88,
        "files": [{"url": _hf("OpenWhispr/ribbon-1", _RIBBON_REV, "onnx/sherpa-onnx-ribbon-1-clean-hybrid-int8.tar.bz2"),
                   "name": "sherpa-onnx-ribbon-1-clean-hybrid-int8.tar.bz2", "size": 508476137,
                   "sha256": "a54417bd25b97572cf54699f306ad8e3cbddd0d3fb33dbc5ef271eb912e9e44e",
                   "extract": "sherpa-onnx-ribbon-1-clean-hybrid-int8"}],
        "usage": {"model_type": "nemo_transducer", "encoder": "encoder.int8.onnx", "decoder": "decoder.int8.onnx",
                  "joiner": "joiner.int8.onnx", "tokens": "tokens.txt"},
    },
    {
        "id": "parakeet-tdt-0.6b-v3", "name": "Parakeet TDT 0.6B v3", "role": "dictation",
        "runtime": "sherpa-onnx", "languages": EU25, "licence": "CC-BY-4.0",
        "note": "Fast speech to text in 25 European languages (NVIDIA Parakeet, no copyleft licence)",
        "detail": "NVIDIA Parakeet-TDT 0.6B v3, int8 export by k2-fsa/sherpa-onnx. Licence CC-BY-4.0: credit NVIDIA "
                  "(huggingface.co/nvidia/parakeet-tdt-0.6b-v3). The same engine as Ribbon 1 (which is a fine-tune of it).",
        "card": f"{HF}/nvidia/parakeet-tdt-0.6b-v3", "mem_gb": 1.8, "quality": 89,
        "files": [{"url": "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8.tar.bz2",
                   "name": "sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8.tar.bz2", "size": 488251891,
                   "sha256": "a2bc508667e1016024d4a335627c1f3d866a0b9e70a2279fed299b18e756e3d1",
                   "extract": "sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8"}],
        "usage": {"model_type": "nemo_transducer", "encoder": "encoder.int8.onnx", "decoder": "decoder.int8.onnx",
                  "joiner": "joiner.int8.onnx", "tokens": "tokens.txt"},
    },
    {
        "id": "fw-large-v3-turbo", "name": "Whisper Large v3 Turbo", "role": "dictation",
        "runtime": "faster-whisper", "languages": ["multi"], "licence": "MIT",
        "note": "Voice to text in 99 languages; needs an NVIDIA GPU to be quick",
        "detail": "OpenAI Whisper large-v3-turbo, CTranslate2 conversion", "fw_name": "large-v3-turbo",
        "card": f"{HF}/mobiuslabsgmbh/faster-whisper-large-v3-turbo", "mem_gb": 1.8, "cpu_mem_gb": 1.2,
        "quality": 85, "needs_gpu": True, "hf_repo": "mobiuslabsgmbh/faster-whisper-large-v3-turbo",
        "files": [
            {"url": _hf("mobiuslabsgmbh/faster-whisper-large-v3-turbo", "0a363e9161cbc7ed1431c9597a8ceaf0c4f78fcf", "model.bin"),
             "name": "model.bin", "size": 1617884929, "sha256": "e76620f83d5f5b69efd3d87e3dc180c1bd21df9fbebacfd4335e5e1efcc018da"},
            {"url": _hf("mobiuslabsgmbh/faster-whisper-large-v3-turbo", "0a363e9161cbc7ed1431c9597a8ceaf0c4f78fcf", "config.json"), "name": "config.json", "size": 2263},
            {"url": _hf("mobiuslabsgmbh/faster-whisper-large-v3-turbo", "0a363e9161cbc7ed1431c9597a8ceaf0c4f78fcf", "preprocessor_config.json"), "name": "preprocessor_config.json", "size": 340},
            {"url": _hf("mobiuslabsgmbh/faster-whisper-large-v3-turbo", "0a363e9161cbc7ed1431c9597a8ceaf0c4f78fcf", "tokenizer.json"), "name": "tokenizer.json", "size": 2710337},
            {"url": _hf("mobiuslabsgmbh/faster-whisper-large-v3-turbo", "0a363e9161cbc7ed1431c9597a8ceaf0c4f78fcf", "vocabulary.json"), "name": "vocabulary.json", "size": 1068114},
        ],
    },
    {
        "id": "fw-distil-large-v3", "name": "Distil-Whisper Large v3", "role": "dictation",
        "runtime": "faster-whisper", "languages": ["en"], "licence": "MIT",
        "note": "Accurate English voice to text on an NVIDIA GPU",
        "detail": "Distil-Whisper large-v3, CTranslate2 conversion (Systran)", "fw_name": "distil-large-v3",
        "card": f"{HF}/Systran/faster-distil-whisper-large-v3", "mem_gb": 1.6, "cpu_mem_gb": 1.1,
        "quality": 80, "needs_gpu": True, "hf_repo": "Systran/faster-distil-whisper-large-v3",
        "files": [
            {"url": _hf("Systran/faster-distil-whisper-large-v3", "c3058b475261292e64a0412df1d2681c06260fab", "model.bin"),
             "name": "model.bin", "size": 1512927867, "sha256": "b79368e19b6623813609431a6e5ee309a71506701ebc49fd7820e692dec7c5f5"},
            {"url": _hf("Systran/faster-distil-whisper-large-v3", "c3058b475261292e64a0412df1d2681c06260fab", "config.json"), "name": "config.json", "size": 2690},
            {"url": _hf("Systran/faster-distil-whisper-large-v3", "c3058b475261292e64a0412df1d2681c06260fab", "preprocessor_config.json"), "name": "preprocessor_config.json", "size": 340},
            {"url": _hf("Systran/faster-distil-whisper-large-v3", "c3058b475261292e64a0412df1d2681c06260fab", "tokenizer.json"), "name": "tokenizer.json", "size": 2480617},
            {"url": _hf("Systran/faster-distil-whisper-large-v3", "c3058b475261292e64a0412df1d2681c06260fab", "vocabulary.json"), "name": "vocabulary.json", "size": 1068114},
        ],
    },
    {
        "id": "fw-small", "name": "Whisper Small", "role": "dictation",
        "runtime": "faster-whisper", "languages": ["multi"], "licence": "MIT",
        "note": "Voice to text in 99 languages on any processor",
        "detail": "OpenAI Whisper small, CTranslate2 conversion (Systran)", "fw_name": "small",
        "card": f"{HF}/Systran/faster-whisper-small", "mem_gb": 0.7, "quality": 60, "hf_repo": "Systran/faster-whisper-small",
        "files": [
            {"url": _hf("Systran/faster-whisper-small", "536b0662742c02347bc0e980a01041f333bce120", "model.bin"),
             "name": "model.bin", "size": 483546902, "sha256": "3e305921506d8872816023e4c273e75d2419fb89b24da97b4fe7bce14170d671"},
            {"url": _hf("Systran/faster-whisper-small", "536b0662742c02347bc0e980a01041f333bce120", "config.json"), "name": "config.json", "size": 2370},
            {"url": _hf("Systran/faster-whisper-small", "536b0662742c02347bc0e980a01041f333bce120", "tokenizer.json"), "name": "tokenizer.json", "size": 2203239},
            {"url": _hf("Systran/faster-whisper-small", "536b0662742c02347bc0e980a01041f333bce120", "vocabulary.txt"), "name": "vocabulary.txt", "size": 459861},
        ],
    },
    {
        "id": "fw-small.en", "name": "Whisper Small (English)", "role": "dictation",
        "runtime": "faster-whisper", "languages": ["en"], "licence": "MIT",
        "note": "English voice to text on any processor",
        "detail": "OpenAI Whisper small.en, CTranslate2 conversion (Systran)", "fw_name": "small.en",
        "card": f"{HF}/Systran/faster-whisper-small.en", "mem_gb": 0.7, "quality": 62, "hf_repo": "Systran/faster-whisper-small.en",
        "files": [
            {"url": _hf("Systran/faster-whisper-small.en", "d1d751a5f8271d482d14ca55d9e2deeebbae577f", "model.bin"),
             "name": "model.bin", "size": 483545366, "sha256": "62b2a45b05ee59acb4a5341b33ee35e041395d378d418a18acfe4c9e768ee37a"},
            {"url": _hf("Systran/faster-whisper-small.en", "d1d751a5f8271d482d14ca55d9e2deeebbae577f", "config.json"), "name": "config.json", "size": 2657},
            {"url": _hf("Systran/faster-whisper-small.en", "d1d751a5f8271d482d14ca55d9e2deeebbae577f", "tokenizer.json"), "name": "tokenizer.json", "size": 2128466},
            {"url": _hf("Systran/faster-whisper-small.en", "d1d751a5f8271d482d14ca55d9e2deeebbae577f", "vocabulary.txt"), "name": "vocabulary.txt", "size": 422309},
        ],
    },
    {
        "id": "fw-base.en", "name": "Whisper Base (English)", "role": "dictation",
        "runtime": "faster-whisper", "languages": ["en"], "licence": "MIT",
        "note": "Fastest English voice to text, for older or low-memory PCs",
        "detail": "OpenAI Whisper base.en, CTranslate2 conversion (Systran)", "fw_name": "base.en",
        "card": f"{HF}/Systran/faster-whisper-base.en", "mem_gb": 0.3, "quality": 40, "hf_repo": "Systran/faster-whisper-base.en",
        "files": [
            {"url": _hf("Systran/faster-whisper-base.en", "3d3d5dee26484f91867d81cb899cfcf72b96be6c", "model.bin"),
             "name": "model.bin", "size": 145216508, "sha256": "2a166925539a16005f14ff328359f9b9adb9dc4fb631bb3b227526862e93e2ef"},
            {"url": _hf("Systran/faster-whisper-base.en", "3d3d5dee26484f91867d81cb899cfcf72b96be6c", "config.json"), "name": "config.json", "size": 2227},
            {"url": _hf("Systran/faster-whisper-base.en", "3d3d5dee26484f91867d81cb899cfcf72b96be6c", "tokenizer.json"), "name": "tokenizer.json", "size": 2128466},
            {"url": _hf("Systran/faster-whisper-base.en", "3d3d5dee26484f91867d81cb899cfcf72b96be6c", "vocabulary.txt"), "name": "vocabulary.txt", "size": 422309},
        ],
    },
    # ---------------- cleanup ----------------
    {
        "id": "openwhispr-text-edit-0.8b", "name": "OpenWhispr Text Edit 0.8B", "role": "cleanup",
        "runtime": "llama.cpp", "languages": ["multi"], "licence": "AGPL-3.0",
        "note": "Removes filler words and fixes grammar (fastest)",
        "detail": "Qwen3.5-0.8B fine-tuned for dictation cleanup, Q8_0 GGUF",
        "card": f"{HF}/OpenWhispr/openwhispr-text-edit-0.8b-GGUF", "ctx": 4096, "quality": 70,
        "files": [{"url": _hf("OpenWhispr/openwhispr-text-edit-0.8b-GGUF", "10d3c105d746f24f3ea7e18b151fef77ef62a39b", "openwhispr-text-edit-0.8b-v1-Q8_0.gguf"),
                   "name": "openwhispr-text-edit-0.8b-v1-Q8_0.gguf", "size": 811843616,
                   "sha256": "679ae96080489d6f97fd50222d59f9b25a7401973325ae383e700e127ecf989b"}],
        "usage": {"system_prompt": CLEANUP_SYSTEM_PROMPT, "user_wrap": "<transcript>\n{text}\n</transcript>",
                  "temperature": 0, "chat_template_kwargs": {"enable_thinking": False}},
    },
    {
        "id": "openwhispr-text-edit-2b", "name": "OpenWhispr Text Edit 2B", "role": "cleanup",
        "runtime": "llama.cpp", "languages": ["multi"], "licence": "AGPL-3.0",
        "note": "Removes filler words and fixes grammar",
        "detail": "Qwen3.5-2B fine-tuned for dictation cleanup, Q4_K_M GGUF (OpenWhispr's default)",
        "card": f"{HF}/OpenWhispr/openwhispr-text-edit-2b-GGUF", "ctx": 4096, "quality": 80,
        "files": [{"url": _hf("OpenWhispr/openwhispr-text-edit-2b-GGUF", "c4bd05d030210d4da0389a15e17e991e0d932c1b", "openwhispr-text-edit-2b-v1-Q4_K_M.gguf"),
                   "name": "openwhispr-text-edit-2b-v1-Q4_K_M.gguf", "size": 1274396960,
                   "sha256": "2e5df29a27a68d005b2fc32cc65c879f36b0f3cedf1d38f2e82bc838b6723f98"}],
        "usage": {"system_prompt": CLEANUP_SYSTEM_PROMPT, "user_wrap": "<transcript>\n{text}\n</transcript>",
                  "temperature": 0, "chat_template_kwargs": {"enable_thinking": False}},
    },
    {
        "id": "openwhispr-text-edit-4b", "name": "OpenWhispr Text Edit 4B", "role": "cleanup",
        "runtime": "llama.cpp", "languages": ["multi"], "licence": "AGPL-3.0",
        "note": "Removes filler words and fixes grammar (most accurate, best with code)",
        "detail": "Qwen3.5-4B fine-tuned for dictation cleanup, Q4_K_M GGUF",
        "card": f"{HF}/OpenWhispr/openwhispr-text-edit-4b-GGUF", "ctx": 4096, "quality": 90,
        "files": [{"url": _hf("OpenWhispr/openwhispr-text-edit-4b-GGUF", "eb4ff9bb5187ff4f2b29f2fd26b8d2096a773d80", "openwhispr-text-edit-4b-v1-Q4_K_M.gguf"),
                   "name": "openwhispr-text-edit-4b-v1-Q4_K_M.gguf", "size": 2708804800,
                   "sha256": "a277a013b8861eca54726d38bb5bfa81e1f6aebeb8318e0e73cec3e9a66bdc86"}],
        "usage": {"system_prompt": CLEANUP_SYSTEM_PROMPT, "user_wrap": "<transcript>\n{text}\n</transcript>",
                  "temperature": 0, "chat_template_kwargs": {"enable_thinking": False}},
    },
    # ---------------- assistant ----------------
    {
        "id": "qwen3.5-0.8b", "name": "Qwen3.5 0.8B", "role": "assistant",
        "runtime": "llama.cpp", "languages": ["multi"], "licence": "Apache-2.0",
        "note": "Answers short questions (tiny, for low-memory PCs)",
        "detail": "Qwen3.5-0.8B Q4_K_M GGUF (bartowski)", "card": f"{HF}/bartowski/Qwen_Qwen3.5-0.8B-GGUF",
        "ctx": 8192, "quality": 40,
        "files": [{"url": _hf("bartowski/Qwen_Qwen3.5-0.8B-GGUF", "f36b1ea49a332ede8fe5f389bbf5b3575ef71f48", "Qwen_Qwen3.5-0.8B-Q4_K_M.gguf"),
                   "name": "Qwen_Qwen3.5-0.8B-Q4_K_M.gguf", "size": 579615840,
                   "sha256": "fb044e93939a70469c905781334f5de1e6c8b608ced6cbc8c9249bd4127d9526"}],
    },
    {
        "id": "qwen3.5-2b", "name": "Qwen3.5 2B", "role": "assistant",
        "runtime": "llama.cpp", "languages": ["multi"], "licence": "Apache-2.0",
        "note": "Answers questions and acts on your requests (light)",
        "detail": "Qwen3.5-2B Q4_K_M GGUF (bartowski)", "card": f"{HF}/bartowski/Qwen_Qwen3.5-2B-GGUF",
        "ctx": 8192, "quality": 60,
        "files": [{"url": _hf("bartowski/Qwen_Qwen3.5-2B-GGUF", "7d26695454df6de5fbcce2e58681e62dae06ce43", "Qwen_Qwen3.5-2B-Q4_K_M.gguf"),
                   "name": "Qwen_Qwen3.5-2B-Q4_K_M.gguf", "size": 1396198496,
                   "sha256": "57a1085840f497d764a7fc5d346922dbde961efb54cc792ea81d694fd846a1d8"}],
    },
    {
        "id": "qwen3.5-4b", "name": "Qwen3.5 4B", "role": "assistant",
        "runtime": "llama.cpp", "languages": ["multi"], "licence": "Apache-2.0",
        "note": "Answers questions and acts on your requests",
        "detail": "Qwen3.5-4B Q4_K_M GGUF (bartowski); OpenWhispr's assistant pick", "card": f"{HF}/bartowski/Qwen_Qwen3.5-4B-GGUF",
        "ctx": 8192, "quality": 80,
        "files": [{"url": _hf("bartowski/Qwen_Qwen3.5-4B-GGUF", "4168f45a16a1290d65a4ec0fa312ae917a4c15d6", "Qwen_Qwen3.5-4B-Q4_K_M.gguf"),
                   "name": "Qwen_Qwen3.5-4B-Q4_K_M.gguf", "size": 3013027808,
                   "sha256": "13c16f426047e2de38cd075bdade4a7bcbc8c774384876f677740cda65f8a983"}],
    },
    {
        "id": "qwen3.5-9b", "name": "Qwen3.5 9B", "role": "assistant",
        "runtime": "llama.cpp", "languages": ["multi"], "licence": "Apache-2.0",
        "note": "Answers questions and acts on your requests (smartest, needs a big GPU)",
        "detail": "Qwen3.5-9B Q4_K_M GGUF (bartowski)", "card": f"{HF}/bartowski/Qwen_Qwen3.5-9B-GGUF",
        "ctx": 8192, "quality": 95,
        "files": [{"url": _hf("bartowski/Qwen_Qwen3.5-9B-GGUF", "182be2fd6c7bc44887d88a91cb03ff009cc9f549", "Qwen_Qwen3.5-9B-Q4_K_M.gguf"),
                   "name": "Qwen_Qwen3.5-9B-Q4_K_M.gguf", "size": 6169341984,
                   "sha256": "d784ce9eda1a5a7b51e8f705a9e6310844bf4f173654d115823c775fdea56d43"}],
    },
    # ---------------- speech (spoken replies; optional) ----------------
    {
        "id": "kokoro-v1.0-int8", "name": "Kokoro 82M (spoken replies)", "role": "speech",
        "runtime": "sherpa-onnx", "languages": ["en"], "licence": "Apache-2.0",
        "note": "A natural voice for the assistant's answers, made on this computer (off until you turn it on)",
        "detail": "Kokoro-82M v1.0 (hexgrad, Apache-2.0), int8 export for sherpa-onnx; 15 English voices to choose from",
        "card": f"{HF}/hexgrad/Kokoro-82M", "mem_gb": 0.6, "quality": 85,
        "files": [{"url": "https://github.com/k2-fsa/sherpa-onnx/releases/download/tts-models/kokoro-int8-multi-lang-v1_0.tar.bz2",
                   "name": "kokoro-int8-multi-lang-v1_0.tar.bz2", "size": 132353410,
                   "sha256": "72c347230107ef8a31098ec4d468a605244beef5f1ed00db97efa13518800653",
                   "extract": "kokoro-int8-multi-lang-v1_0"}],
        "usage": {"kind": "tts", "model": "model.int8.onnx", "voices": "voices.bin", "tokens": "tokens.txt"},
    },
    {
        "id": "pokka-mini-q8", "name": "Pokka Mini (spoken replies)", "role": "speech",
        "runtime": "pokka", "languages": ["en", "fr", "de", "es", "it", "pt", "ru", "ar", "zh", "ja", "ko", "hi", "cs", "uk", "fa"],
        "licence": "Apache-2.0 (Kyutai Mimi CC-BY-4.0; voices CC0-1.0 / CC-BY-4.0, credited in voices/ATTRIBUTION.md)",
        "note": "A faster, clearer voice for the assistant's answers, made on this computer (off until you turn it on)",
        "detail": "Pokka Mini 1.0 (bgub, Apache-2.0), 91M + vocoder, q8; 11 English voices. On the test laptop: 13x real "
                  "time on 4 CPU threads, first audio after ~60 ms, no skipped words",
        "card": f"{HF}/bgub/pokka", "mem_gb": 0.25, "quality": 84,
        "files": [{"url": _hf("bgub/pokka", _POKKA_REV, f"pokka-mini-q8/{path}"), "name": path, "size": size, "sha256": sha}
                  for path, size, sha in _POKKA_MINI_FILES],
        "usage": {"kind": "tts", "model": "model.safetensors", "tokenizer": "tokenizer-v5.json", "voices": "voices/voices.json"},
    },
]


def _size_bytes(m: dict[str, Any]) -> int:
    return sum(int(f.get("size", 0)) for f in m.get("files", []))


for _m in CATALOG:
    _m.setdefault("size_mb", round(_size_bytes(_m) / 1e6))
    if "mem_gb" not in _m:   # GGUF: weights + compute buffers + KV cache for its context
        _m["mem_gb"] = round(_size_bytes(_m) / 1e9 * 1.1 + (0.35 if _m.get("ctx", 4096) <= 4096 else 0.6), 2)


def _read(path: pathlib.Path | str, default: str = "") -> str:
    try:
        return pathlib.Path(path).read_text().strip()
    except Exception:
        return default


def _run(cmd: list[str], timeout: float = 5) -> tuple[int, str]:
    try:
        r = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout)
        return r.returncode, r.stdout
    except Exception:
        return 1, ""


# ---------------------------------------------------------------------------
# Hardware & runtimes
# ---------------------------------------------------------------------------
def _on_battery() -> tuple[bool, bool]:
    """(on_battery, is_laptop). Desktops (no battery) are never on battery."""
    supplies = list(pathlib.Path("/sys/class/power_supply").glob("*"))
    laptop = any(_read(p / "type") == "Battery" and _read(p / "scope", "System") != "Device" for p in supplies)
    if not laptop:
        return False, False
    for p in supplies:
        if _read(p / "type") == "Mains":
            return _read(p / "online") != "1", True
    # No mains supply listed: trust the battery status
    for p in supplies:
        if _read(p / "type") == "Battery":
            return _read(p / "status") == "Discharging", True
    return False, True


def _vulkan_icds() -> set[str]:
    names = set()
    for d in ("/usr/share/vulkan/icd.d", "/etc/vulkan/icd.d", str(HOME / ".local/share/vulkan/icd.d")):
        for f in glob.glob(d + "/*.json"):
            names.add(pathlib.Path(f).name.split("_")[0])
    return names


def _pci_name(vendor: str, device: str) -> str:
    """Marketing name from pci.ids, e.g. 'AD107GLM [RTX 2000 Ada Generation Laptop GPU]' -> the bracket part."""
    v, d = vendor.lower().replace("0x", ""), device.lower().replace("0x", "")
    for ids in ("/usr/share/hwdata/pci.ids", "/usr/share/misc/pci.ids"):
        try:
            with open(ids, encoding="utf-8", errors="replace") as f:
                in_vendor = False
                for ln in f:
                    if not ln.startswith("\t"):
                        in_vendor = ln.startswith(v + "  ")
                    elif in_vendor and ln.startswith("\t" + d + "  "):
                        name = ln.strip()[len(d):].strip()
                        m = re.search(r"\[(.+)\]", name)
                        brand = {"10de": "NVIDIA", "1002": "AMD", "8086": "Intel"}.get(v, "")
                        return (brand + " " + m.group(1)) if m else (brand + " " + name).strip()
        except OSError:
            continue
    return ""


def _probe_gpus(wake_gpu: bool = False) -> list[dict[str, Any]]:
    """Every display GPU. Never wakes a sleeping (D3cold) NVIDIA GPU unless asked:
    its VRAM then comes from the cache ai.llm_engine/obuntu-hardware keep."""
    icds = _vulkan_icds()
    gpus: list[dict[str, Any]] = []
    for dev in sorted(pathlib.Path("/sys/bus/pci/devices").glob("*")):
        cls = _read(dev / "class")
        if not cls.startswith(("0x0300", "0x0302", "0x0380")):
            continue
        vendor = _read(dev / "vendor")
        g: dict[str, Any] = {"pci": dev.name, "vram_gb": 0.0, "discrete": False, "name": "", "asleep": False}
        boot_vga = _read(dev / "boot_vga") == "1"
        if vendor == "0x10de":
            g.update(vendor="nvidia", discrete=True, driver=pathlib.Path(os.path.realpath(dev / "driver")).name)
            g["asleep"] = _read(dev / "power/runtime_status") == "suspended"
            cached = {}
            with contextlib.suppress(Exception):
                cached = json.loads(GPU_CACHE.read_text())
            # VRAM never changes: once cached, don't run nvidia-smi (it keeps the GPU out of D3cold)
            if cached.get("vram_total_mib") and not wake_gpu:
                g["vram_gb"] = round(cached["vram_total_mib"] / 1024, 1)
                g["name"] = cached.get("name", "")
            # Asleep and never measured: read it once (then cached), or every pick would be CPU-only
            elif g["driver"] == "nvidia" and shutil.which("nvidia-smi"):
                rc, out = _run(["nvidia-smi", "--query-gpu=name,memory.total", "--format=csv,noheader,nounits"])
                if rc == 0 and out.strip():
                    name, _, mib = out.strip().splitlines()[0].rpartition(",")
                    g["name"] = name.strip()
                    with contextlib.suppress(ValueError):
                        g["vram_gb"] = round(float(mib) / 1024, 1)
                    with contextlib.suppress(Exception):
                        STATE_DIR.mkdir(parents=True, exist_ok=True)
                        GPU_VRAM_CACHE.write_text(str(int(float(mib))))
                        caps = {}
                        with contextlib.suppress(Exception):
                            caps = json.loads(GPU_CACHE.read_text())
                        caps.update({"name": g["name"], "vram_total_mib": int(float(mib))})
                        GPU_CACHE.write_text(json.dumps(caps))
            if not g["vram_gb"]:
                caps = {}
                with contextlib.suppress(Exception):
                    caps = json.loads(GPU_CACHE.read_text())
                mib = caps.get("vram_total_mib") or (int(_read(GPU_VRAM_CACHE, "0")) if _read(GPU_VRAM_CACHE).isdigit() else 0)
                g["vram_gb"] = round(mib / 1024, 1) if mib else 0.0
                g["name"] = g["name"] or caps.get("name", "")
                g["vram_from_cache"] = bool(mib)
            g["cuda"] = g.get("driver") == "nvidia"
            g["vulkan"] = "nvidia" in icds and g.get("driver") == "nvidia"
        elif vendor == "0x1002":
            vram = _read(dev / "mem_info_vram_total")
            vram_gb = int(vram) / 2**30 if vram.isdigit() else 0.0
            g.update(vendor="amd", vram_gb=round(vram_gb, 1), discrete=vram_gb >= 2 and not boot_vga or vram_gb >= 4,
                     vulkan="radeon" in icds, rocm=bool(shutil.which("rocminfo") or shutil.which("rocm-smi")))
        elif vendor == "0x8086":
            vram = _read(dev / "mem_info_vram_total") or _read(dev / "tile0/vram0/size")
            vram_gb = int(vram) / 2**30 if vram.isdigit() else 0.0
            g.update(vendor="intel", vram_gb=round(vram_gb, 1), discrete=vram_gb >= 2, vulkan="intel" in icds)
        else:
            continue
        if not g["name"]:
            # pci.ids, not lspci: reading config space could wake a sleeping GPU
            g["name"] = _pci_name(vendor, _read(dev / "device")) or (g["vendor"].upper() + " GPU")
        gpus.append(g)
    gpus.sort(key=lambda x: (x["discrete"], x["vram_gb"]), reverse=True)
    return gpus


def _venv_site() -> pathlib.Path | None:
    for p in sorted((VENV / "lib").glob("python3*/site-packages")):
        return p
    return None


def _llama_server() -> str | None:
    # The pinned engine pack first: distro llama.cpp can be too old for Qwen3.5
    for cand in (str(ENGINE_DIR / "bin/llama-server"), shutil.which("llama-server"),
                 str(HOME / ".local/bin/llama-server")):
        if cand and os.access(cand, os.X_OK):
            return cand
    return None


def _ggml_backends(binary: str | None) -> set[str]:
    """Which ggml backends a llama.cpp/whisper.cpp install can load: cuda, vulkan, hip, sycl, cpu."""
    found: set[str] = set()
    dirs = ["/usr/lib/x86_64-linux-gnu/ggml", "/usr/lib/x86_64-linux-gnu", "/usr/local/lib",
            "/usr/lib/x86_64-linux-gnu/ggml/backends0", "/usr/libexec/ggml"]
    if binary:
        b = pathlib.Path(os.path.realpath(binary)).parent
        dirs += [str(b), str(b.parent / "lib")]
        rc, out = _run(["ldd", binary], timeout=3)
        for k in ("cuda", "vulkan", "hip", "sycl"):
            if f"ggml-{k}" in out or f"libggml-{k}" in out:
                found.add(k)
        if "libcublas" in out:
            found.add("cuda")
    for d in dirs:
        for k in ("cuda", "vulkan", "hip", "sycl"):
            if glob.glob(f"{d}/libggml-{k}*.so*") or glob.glob(f"{d}/*/libggml-{k}*.so*"):
                found.add(k)
    return found


VK_DEV_CACHE = STATE_DIR / "voice-llama-devices.json"


def llama_devices(binary: str | None = None, refresh: bool = False, allow_wake: bool = False) -> list[dict[str, Any]]:
    """llama.cpp's device list ([{"id": "Vulkan1", "name": ..., "mib": ...}]), cached per binary:
    listing initialises every GPU, so it only runs when asked or when the GPU is awake."""
    binary = binary or _llama_server()
    if not binary:
        return []
    key = os.path.realpath(binary)
    cache: dict[str, Any] = {}
    with contextlib.suppress(Exception):
        cache = json.loads(VK_DEV_CACHE.read_text())
    if key in cache and not refresh:
        return cache[key]
    gpus = _probe_gpus()
    if any(g.get("asleep") for g in gpus) and not allow_wake:
        return []
    rc, out = _run([binary, "--list-devices"], timeout=20)
    devs = []
    for ln in out.splitlines():
        m = re.match(r"\s*(\w+\d+):\s*(.+?)\s*\((\d+) MiB", ln)
        if m:
            devs.append({"id": m.group(1), "name": m.group(2), "mib": int(m.group(3))})
    if rc == 0:
        cache[key] = devs
        with contextlib.suppress(Exception):
            STATE_DIR.mkdir(parents=True, exist_ok=True)
            VK_DEV_CACHE.write_text(json.dumps(cache))
    return devs


def llama_device_for(gpu: dict[str, Any] | None, binary: str | None = None) -> str | None:
    """The llama.cpp device id of the discrete GPU (so an integrated GPU is not used too)."""
    if not gpu:
        return None
    words = {"nvidia": ["nvidia", "geforce", "rtx", "quadro"], "amd": ["amd", "radeon"], "intel": ["arc"]}[gpu["vendor"]]
    for d in llama_devices(binary):
        if any(w in d["name"].lower() for w in words):
            return d["id"]
    return None


def probe_runtimes() -> dict[str, Any]:
    site = _venv_site()
    fw = bool(site and (site / "faster_whisper").is_dir())
    sherpa = bool(site and (site / "sherpa_onnx").is_dir())
    sherpa_cuda = bool(site and glob.glob(str(site / "sherpa_onnx/lib/*providers_cuda*")))
    cuda_libs = bool(site and (site / "nvidia/cublas").is_dir() and (site / "nvidia/cudnn").is_dir())
    if not cuda_libs:
        rc, out = _run(["ldconfig", "-p"], timeout=3)
        cuda_libs = "libcublas.so.12" in out and "libcudnn" in out
    llama = _llama_server()
    ollama = shutil.which("ollama")
    wcli = shutil.which("whisper-cli")
    return {
        "python_venv": str(VENV_PY) if VENV_PY.exists() else None,
        "faster-whisper": fw,
        "faster-whisper-cuda": fw and cuda_libs,
        "sherpa-onnx": sherpa,
        "pokka": bool(site and glob.glob(str(site / "pokka/_native*.so"))),
        "sherpa-onnx-cuda": sherpa_cuda,
        "sherpa-onnx-installable": sherpa or VENV_PY.exists() or bool(shutil.which("python3")),
        "llama.cpp": llama,
        "llama.cpp-backends": sorted(_ggml_backends(llama)) if llama else [],
        "whisper.cpp": wcli,
        "whisper.cpp-backends": sorted(_ggml_backends(wcli)) if wcli else [],
        "ollama": ollama,
    }


def _system_languages() -> list[str]:
    cfg = load_config()
    langs = cfg.get("languages") or cfg.get("language")
    if isinstance(langs, str):
        langs = [langs]
    if not langs:
        raw = ":".join(filter(None, [os.environ.get("LANGUAGE", ""), os.environ.get("LC_ALL", ""),
                                     os.environ.get("LC_MESSAGES", ""), os.environ.get("LANG", "")]))
        if not raw:
            raw = _read("/etc/default/locale")
            m = re.search(r"LANG=\"?([^\s\"]+)", raw)
            raw = m.group(1) if m else ""
        langs = [p for p in re.split(r"[:]", raw) if p]
    out: list[str] = []
    for l in langs:
        base = re.split(r"[_.@-]", str(l))[0].lower()
        if base in ("c", "posix", "", "auto"):
            base = "en"
        base = {"nb": "no", "nn": "no", "fil": "tl"}.get(base, base)
        if base not in out:
            out.append(base)
    return out or ["en"]


def probe_hardware(wake_gpu: bool = False) -> dict[str, Any]:
    mem = {}
    for ln in _read("/proc/meminfo").splitlines():
        k, _, v = ln.partition(":")
        if v.strip().split()[:1] and v.strip().split()[0].isdigit():
            mem[k] = int(v.split()[0])
    ram_gb = round(mem.get("MemTotal", 0) / 2**20, 1)
    cpu_model = ""
    flags = ""
    for ln in _read("/proc/cpuinfo").splitlines():
        if ln.startswith("model name") and not cpu_model:
            cpu_model = ln.split(":", 1)[1].strip()
        elif ln.startswith("flags") and not flags:
            flags = ln
    gpus = _probe_gpus(wake_gpu)
    best = next((g for g in gpus if g["discrete"]), gpus[0] if gpus else None)
    on_batt, laptop = _on_battery()
    MODELS_DIR.mkdir(parents=True, exist_ok=True)
    du = shutil.disk_usage(MODELS_DIR)
    return {
        "ram_gb": ram_gb,
        "ram_available_gb": round(mem.get("MemAvailable", 0) / 2**20, 1),
        "vram_gb": best["vram_gb"] if best and best["discrete"] else 0.0,
        "gpu": best["name"] if best else "",
        "gpu_vendor": best["vendor"] if best else "",
        "gpu_asleep": bool(best and best.get("asleep")),
        "gpus": gpus,
        "cpu": cpu_model,
        "cpu_threads": os.cpu_count() or 1,
        "avx2": " avx2" in flags,
        "avx512": " avx512f" in flags,
        "laptop": laptop,
        "on_battery": on_batt,
        "disk_free_gb": round(du.free / 1e9, 1),
        "languages": _system_languages(),
    }


# ---------------------------------------------------------------------------
# Accelerator per runtime
# ---------------------------------------------------------------------------
def _gpu_backend_for(runtime: str, hw: dict[str, Any], rt: dict[str, Any], planned: bool = True) -> tuple[str, str]:
    """Best accelerator a runtime can use on this hardware, ignoring battery.
    planned=True also counts backends that installing the runtime would bring."""
    gpu = next((g for g in hw["gpus"] if g["discrete"]), None)
    if runtime == "faster-whisper":
        if gpu and gpu["vendor"] == "nvidia" and gpu.get("cuda") and (rt["faster-whisper-cuda"] or (planned and not rt["faster-whisper"])):
            return "cuda", "CTranslate2 on CUDA"
        return "cpu", "CTranslate2 int8 on the processor" + ("" if not gpu else " (it has no ROCm/Vulkan build)")
    if runtime == "sherpa-onnx":
        if gpu and gpu["vendor"] == "nvidia" and rt["sherpa-onnx-cuda"]:
            return "cuda", "ONNX Runtime CUDA"
        return "cpu", "ONNX Runtime int8 on the processor (~50x real time, keeps the GPU free)"
    if runtime == "whisper.cpp":
        be = set(rt["whisper.cpp-backends"])
        if gpu and gpu["vendor"] == "nvidia" and "cuda" in be:
            return "cuda", "whisper.cpp CUDA"
        if gpu and "vulkan" in be and gpu.get("vulkan"):
            return "vulkan", "whisper.cpp Vulkan"
        return "cpu", "whisper.cpp on the processor"
    if runtime == "llama.cpp":
        be = set(rt["llama.cpp-backends"])
        if not rt["llama.cpp"] and planned:
            # What `setup` installs: the Vulkan engine pack (or ROCm on AMD with ROCm)
            be = {"vulkan", "hip"}
        if gpu:
            if gpu["vendor"] == "nvidia" and "cuda" in be:
                return "cuda", "llama.cpp CUDA"
            if gpu["vendor"] == "amd" and "hip" in be and gpu.get("rocm"):
                return "rocm", "llama.cpp ROCm/HIP"
            if gpu.get("vulkan") and "vulkan" in be:
                return "vulkan", f"llama.cpp Vulkan on the {gpu['vendor'].upper() if gpu['vendor'] != 'nvidia' else 'NVIDIA'} GPU"
            if gpu["vendor"] == "intel" and "sycl" in be:
                return "sycl", "llama.cpp SYCL"
        return "cpu", "llama.cpp on the processor"
    return "cpu", ""


def _runtime_ready(runtime: str, rt: dict[str, Any]) -> bool:
    return {"sherpa-onnx": rt["sherpa-onnx"], "faster-whisper": rt["faster-whisper"], "pokka": rt.get("pokka", False),
            "llama.cpp": bool(rt["llama.cpp"]), "whisper.cpp": bool(rt["whisper.cpp"])}.get(runtime, False)


def _runtime_possible(runtime: str, rt: dict[str, Any]) -> bool:
    if runtime == "sherpa-onnx":
        return rt["sherpa-onnx"] or rt["sherpa-onnx-installable"]
    if runtime == "faster-whisper":
        return rt["faster-whisper"] or bool(rt["python_venv"]) or bool(shutil.which("python3"))
    if runtime == "llama.cpp":
        return True    # apt: llama.cpp-tools (+ libggml0-backend-vulkan)
    if runtime == "whisper.cpp":
        return bool(rt["whisper.cpp"])
    if runtime == "pokka":        # a wheel for x86_64 / aarch64 Linux, Python 3.12+ (abi3)
        return rt.get("pokka", False) or bool(rt["python_venv"]) or bool(shutil.which("python3"))
    return False


# ---------------------------------------------------------------------------
# Config
# ---------------------------------------------------------------------------
def load_config() -> dict[str, Any]:
    try:
        d = json.loads(VOICE_CFG.read_text())
        return d if isinstance(d, dict) else {}
    except Exception:
        return {}


def save_config_keys(**keys: Any) -> dict[str, Any]:
    """Update only the given keys of voice.json, atomically; other keys are kept."""
    CFG_DIR.mkdir(parents=True, exist_ok=True)
    with open(CFG_DIR / ".voice.json.lock", "w") as lk:
        fcntl.flock(lk, fcntl.LOCK_EX)
        cfg = load_config()
        cfg.update(keys)
        fd, tmp = tempfile.mkstemp(dir=CFG_DIR, prefix=".voice.json.")
        with os.fdopen(fd, "w") as f:
            json.dump(cfg, f, indent=2)
            f.write("\n")
        os.replace(tmp, VOICE_CFG)
    return cfg


# ---------------------------------------------------------------------------
# Installed models
# ---------------------------------------------------------------------------
def _model_dir(m: dict[str, Any]) -> pathlib.Path:
    return MODELS_DIR / m["role"] / m["id"]


def _hf_cache_snapshot(repo: str) -> pathlib.Path | None:
    base = HF_CACHE / ("models--" + repo.replace("/", "--")) / "snapshots"
    for snap in sorted(base.glob("*"), key=lambda p: p.stat().st_mtime, reverse=True):
        if (snap / "model.bin").exists() and (snap / "config.json").exists():
            return snap
    return None


def _legacy_ggml_models() -> list[dict[str, Any]]:
    """whisper.cpp ggml files already on disk (Obuntu's old dir, then OpenWhispr's)."""
    out: list[dict[str, Any]] = []
    seen: set[str] = set()
    for d, src in ((LEGACY_GGML_DIR, "legacy"), (OPENWHISPR_CACHE / "whisper-models", "openwhispr")):
        for f in sorted(d.glob("ggml-*.bin")):
            name = f.name[len("ggml-"):-len(".bin")]
            if name in seen or not f.is_file():
                continue
            seen.add(name)
            out.append({
                "id": f"ggml-{name}", "name": f"Whisper {name} (whisper.cpp)", "role": "dictation",
                "runtime": "whisper.cpp", "languages": ["en"] if name.endswith(".en") else ["multi"],
                "licence": "MIT", "note": "Voice to text with whisper.cpp (already on this PC)",
                "detail": str(f), "size_mb": round(f.stat().st_size / 1e6), "mem_gb": round(f.stat().st_size / 1e9 * 1.3, 2),
                "quality": 50, "files": [], "legacy_path": str(f), "legacy_source": src, "fw_name": name,
            })
    return out


# ---------------------------------------------------------------------------
# Models other apps already downloaded: reuse them instead of downloading twice
#   OpenWhispr  ~/.cache/openwhispr/{models/*.gguf, parakeet-models/<id>/, whisper-models/ggml-*.bin}
#               (OPENWHISPR_CACHE_ROOT / $XDG_CACHE_HOME/openwhispr, see its src/helpers/modelDirUtils.js)
#   Hugging Face hub cache, Ollama blobs (named sha256-<hex>, i.e. by their checksum)
# ---------------------------------------------------------------------------
VERIFIED_CACHE = STATE_DIR / "voice-verified.json"


def _verified_sha(path: pathlib.Path, expect: str | None, hash_now: bool) -> bool | None:
    """True/False once hashed (cached by path+size+mtime); None if not hashed yet."""
    if not expect:
        return True
    try:
        st = path.stat()
    except OSError:
        return False
    key = f"{os.path.realpath(path)}|{st.st_size}|{int(st.st_mtime)}"
    cache: dict[str, str] = {}
    with contextlib.suppress(Exception):
        cache = json.loads(VERIFIED_CACHE.read_text())
    if key in cache:
        return cache[key] == expect
    if not hash_now:
        return None
    got = _sha256(path)
    cache[key] = got
    with contextlib.suppress(Exception):
        STATE_DIR.mkdir(parents=True, exist_ok=True)
        VERIFIED_CACHE.write_text(json.dumps(cache))
    return got == expect


def _ollama_blob_dirs() -> list[pathlib.Path]:
    dirs = [pathlib.Path(os.environ["OLLAMA_MODELS"]) / "blobs"] if os.environ.get("OLLAMA_MODELS") else []
    return dirs + [HOME / ".ollama/models/blobs", pathlib.Path("/usr/share/ollama/.ollama/models/blobs"),
                   pathlib.Path("/var/lib/ollama/.ollama/models/blobs")]


def external_copy(m: dict[str, Any], verify: bool = False) -> tuple[pathlib.Path | None, str]:
    """Where another app already keeps this exact model: (path, source).
    Matches by checksum (or by file name + exact size until it is hashed).
    verify=True hashes unhashed candidates (once; the result is cached)."""
    files = m.get("files") or []
    if not files:
        return None, ""
    f0 = files[0]
    if m["runtime"] == "llama.cpp":
        sha, size, name = f0.get("sha256"), f0.get("size"), f0["name"]
        for d in _ollama_blob_dirs():
            blob = d / f"sha256-{sha}"
            if sha and blob.is_file() and blob.stat().st_size == size:
                return blob, "ollama"
        cands: list[tuple[pathlib.Path, str]] = [(OPENWHISPR_CACHE / "models" / name, "openwhispr")]
        repo = re.match(r"https://huggingface.co/([^/]+/[^/]+)/resolve/", f0["url"])
        if repo:
            base = HF_CACHE / ("models--" + repo.group(1).replace("/", "--")) / "snapshots"
            cands += [(p, "huggingface-cache") for p in sorted(base.glob(f"*/{name}"))]
        for c, src in cands:
            if c.is_file() and c.stat().st_size == size:
                ok = _verified_sha(c, sha, verify)
                if ok or (ok is None and not verify):
                    return c, src
        return None, ""
    if m["runtime"] == "sherpa-onnx" and f0.get("extract"):
        # OpenWhispr unpacks into parakeet-models/<dir>/ and records the archive checksum
        root = OPENWHISPR_CACHE / "parakeet-models"
        for d in sorted(root.glob("*/")):
            receipt = {}
            with contextlib.suppress(Exception):
                receipt = json.loads((d / ".install-receipt.json").read_text())
            if receipt.get("sha256") == f0.get("sha256") and all((d / x).is_file() for x in
                                                                   ("encoder.int8.onnx", "decoder.int8.onnx", "joiner.int8.onnx", "tokens.txt")):
                return d, "openwhispr"
    return None, ""


def _link(src: pathlib.Path, dst: pathlib.Path) -> str:
    """Hard link when on the same filesystem, else a symlink. Never copies."""
    dst.unlink(missing_ok=True)
    try:
        os.link(os.path.realpath(src), dst)
        return "hardlink"
    except OSError:
        dst.symlink_to(os.path.realpath(src))
        return "symlink"


def adopt(m: dict[str, Any], out: Callable[[str], None] | None = None) -> pathlib.Path | None:
    """Link another app's copy of m into voice-models/<role>/<id>/ (checksum-verified first)."""
    src, where = external_copy(m, verify=True)
    if not src:
        return None
    d = _model_dir(m)
    d.mkdir(parents=True, exist_ok=True)
    kinds = set()
    if src.is_dir():
        for f in src.iterdir():
            if f.is_file() and not f.name.startswith("."):
                kinds.add(_link(f, d / f.name))
    else:
        kinds.add(_link(src, d / m["files"][0]["name"]))
    (d / ".complete").write_text(json.dumps({"id": m["id"], "time": int(time.time()), "source": where,
                                             "linked_from": str(src), "link": sorted(kinds)}))
    for f in m["files"]:      # a half-finished download of our own is now pointless
        (d / (f["name"] + ".part")).unlink(missing_ok=True)
    if out:
        out(f"PROGRESS 100 {m['id']} found in {where}: linked, nothing to download")
    return installed_path(m)[0]


def dedupe(out: Callable[[str], None] | None = None) -> int:
    """Replace our own downloads that another app also has with links to its copy. Returns bytes saved."""
    out = out or (lambda s: print(s, flush=True))
    saved = 0
    for m in CATALOG:
        d = _model_dir(m)
        info = {}
        with contextlib.suppress(Exception):
            info = json.loads((d / ".complete").read_text())
        if not info or info.get("source", "obuntu") != "obuntu":
            continue
        src, where = external_copy(m, verify=True)
        if not src:
            continue
        before = _own_bytes(d)
        if src.is_dir():
            # Unpacked archives: only identical files can be shared
            for f in src.iterdir():
                mine = d / f.name
                if f.is_file() and mine.is_file() and not os.path.samefile(f, mine) \
                        and f.stat().st_size == mine.stat().st_size and _sha256(f) == _sha256(mine):
                    _link(f, mine)
        else:
            mine = d / m["files"][0]["name"]
            if mine.is_file() and not os.path.samefile(src, mine):
                _link(src, mine)
        info.update(source=where, linked_from=str(src))
        (d / ".complete").write_text(json.dumps(info))
        gain = before - _own_bytes(d)
        if gain > 0:
            saved += gain
            out(f"{m['name']}: now shared with {where} ({src}), saved {gain/1e9:.2f} GB")
    return saved


def _own_bytes(d: pathlib.Path) -> int:
    """Bytes in d that nobody else links to (symlinks and multi-linked files excluded)."""
    total = 0
    for f in d.iterdir():
        if f.is_file() and not f.is_symlink() and f.stat().st_nlink == 1:
            total += f.stat().st_size
    return total


def all_models() -> list[dict[str, Any]]:
    return CATALOG + _legacy_ggml_models()


def find_model(mid: str) -> dict[str, Any] | None:
    return next((m for m in all_models() if m["id"] == mid), None)


def installed_path(m: dict[str, Any]) -> tuple[pathlib.Path | None, str]:
    """(path, source) of an installed model.
    source: obuntu (ours, or ours linked to another app's copy: then that app's name)
            | openwhispr | huggingface-cache | ollama | legacy (found, not linked yet)."""
    if m.get("legacy_path"):
        return pathlib.Path(m["legacy_path"]), m.get("legacy_source", "legacy")
    d = _model_dir(m)
    if (d / ".complete").exists():
        info = {}
        with contextlib.suppress(Exception):
            info = json.loads((d / ".complete").read_text())
        p = d / m["files"][0]["name"] if m["runtime"] == "llama.cpp" else d
        probe = p if m["runtime"] == "llama.cpp" else d / {"sherpa-onnx": "tokens.txt", "pokka": "model.safetensors"}.get(
            m["runtime"], "model.bin")
        if probe.exists():          # a symlink whose target app deleted its copy is gone
            return p, info.get("source", "obuntu")
    if m["runtime"] == "faster-whisper" and m.get("hf_repo"):
        snap = _hf_cache_snapshot(m["hf_repo"])
        if snap:
            return snap, "huggingface-cache"
    return external_copy(m)


# ---------------------------------------------------------------------------
# Recommendation
# ---------------------------------------------------------------------------
VRAM_RESERVE_GB = 0.6      # desktop / driver headroom on the GPU
RAM_SHARE = 0.5            # voice models may use at most half of the RAM


def _ids(role: str) -> list[dict[str, Any]]:
    return [m for m in CATALOG if m["role"] == role]


def _speaks(m: dict[str, Any], langs: list[str]) -> bool:
    return "multi" in m["languages"] or all(l in m["languages"] for l in langs)


def _cpu_strong(hw: dict[str, Any]) -> bool:
    return hw["cpu_threads"] >= 8 and hw["avx2"]


def plan(hw: dict[str, Any] | None = None, rt: dict[str, Any] | None = None) -> dict[str, Any]:
    """The best model per role for this machine, budgeted so all three load together.
    Returns {"dictation","cleanup","assistant","why","placement","budget"}."""
    hw = hw or probe_hardware()
    rt = rt or probe_runtimes()
    langs = hw["languages"]
    gpu = next((g for g in hw["gpus"] if g["discrete"]), None)
    llama_acc, _ = _gpu_backend_for("llama.cpp", hw, rt)
    vram_left = max(0.0, (hw["vram_gb"] or 0) - VRAM_RESERVE_GB) if llama_acc != "cpu" else 0.0
    ram_left = hw["ram_gb"] * RAM_SHARE
    disk_left = hw["disk_free_gb"] - 2.0
    why: dict[str, str] = {}
    placement: dict[str, dict[str, Any]] = {}
    gpu_desc = (f"{gpu['name']} ({gpu['vram_gb']:g} GB)" if gpu else "no dedicated GPU")

    def disk_cost(m: dict[str, Any]) -> float:
        p, _ = installed_path(m)
        return 0.0 if p else _size_bytes(m) / 1e9 * (2.0 if m["files"] and m["files"][0].get("extract") else 1.0)

    # ---- dictation ----
    eu = all(l in EU25 for l in langs)
    dict_pick = None
    if eu and _runtime_possible("sherpa-onnx", rt):
        # Ribbon 1 (a Parakeet fine-tune, AGPL-3.0) by default; the plain NVIDIA Parakeet (CC-BY-4.0) when the user or an
        # organisation wants permissive licences only ("permissive_licences_only": true in the voice-models config)
        permissive = bool(load_config().get("permissive_licences_only"))
        dict_pick = find_model("parakeet-tdt-0.6b-v3" if permissive else "openwhispr-ribbon-1")
        why["dictation"] = (f"{'Parakeet TDT v3 (permissive licence)' if permissive else 'Ribbon 1'} covers your language ({', '.join(langs)}); it is OpenWhispr's pick for every PC "
                            "and transcribes ~50x real time on the processor, leaving the GPU to the text models")
    else:
        fw_cuda = _gpu_backend_for("faster-whisper", hw, rt)[0] == "cuda" and (gpu or {}).get("vram_gb", 0) >= 4
        english = all(l == "en" for l in langs)
        if fw_cuda:
            dict_pick = find_model("fw-distil-large-v3" if english else "fw-large-v3-turbo")
            why["dictation"] = f"Whisper on CUDA ({gpu_desc}) for {', '.join(langs)}"
        elif hw["ram_gb"] >= 6:
            dict_pick = find_model("fw-small.en" if english else "fw-small")
            why["dictation"] = f"Whisper Small runs on the processor for {', '.join(langs)}"
        else:
            dict_pick = find_model("fw-base.en")
            why["dictation"] = "little memory: the smallest Whisper model"
    d_acc, d_how = _gpu_backend_for(dict_pick["runtime"], hw, rt)
    d_mem = dict_pick["mem_gb"]
    if d_acc == "cuda" and hw["vram_gb"]:
        vram_left -= d_mem
        placement["dictation"] = {"accel": "cuda", "where": "gpu", "gb": d_mem}
    else:
        d_mem = dict_pick.get("cpu_mem_gb", d_mem)
        ram_left -= d_mem
        placement["dictation"] = {"accel": "cpu", "where": "cpu", "gb": d_mem}
    disk_left -= disk_cost(dict_pick)

    # ---- cleanup then assistant, largest that fits the remaining budget ----
    def pick_text(role: str, gpu_order: list[str], cpu_order: list[str], cpu_min_ram: float) -> dict[str, Any] | None:
        nonlocal vram_left, ram_left, disk_left
        if llama_acc != "cpu" and vram_left > 0:
            for mid in gpu_order:
                m = find_model(mid)
                if m["mem_gb"] <= vram_left and disk_cost(m) <= disk_left:
                    vram_left -= m["mem_gb"]
                    disk_left -= disk_cost(m)
                    placement[role] = {"accel": llama_acc, "where": "gpu", "gb": m["mem_gb"], "gpu_layers": 999}
                    return m
            # Partial offload: the best model whose rest fits in RAM
            for mid in gpu_order:
                m = find_model(mid)
                if vram_left >= 1.0 and m["mem_gb"] - vram_left <= ram_left and disk_cost(m) <= disk_left \
                        and m["mem_gb"] <= vram_left * 1.6:
                    frac = vram_left / m["mem_gb"]
                    ram_left -= m["mem_gb"] - vram_left
                    placement[role] = {"accel": llama_acc, "where": "split", "gb": m["mem_gb"],
                                       "gpu_fraction": round(frac, 2), "gpu_layers": max(1, int(frac * 32))}
                    vram_left = 0
                    disk_left -= disk_cost(m)
                    return m
        if hw["ram_gb"] < cpu_min_ram:
            return None
        for mid in cpu_order:
            m = find_model(mid)
            if m["mem_gb"] <= ram_left and disk_cost(m) <= disk_left:
                ram_left -= m["mem_gb"]
                disk_left -= disk_cost(m)
                placement[role] = {"accel": "cpu", "where": "cpu", "gb": m["mem_gb"], "gpu_layers": 0}
                return m
        return None

    big_gpu = hw["vram_gb"] >= 12
    cleanup = pick_text(
        "cleanup",
        (["openwhispr-text-edit-4b"] if big_gpu else []) + ["openwhispr-text-edit-2b", "openwhispr-text-edit-0.8b"],
        (["openwhispr-text-edit-2b"] if hw["ram_gb"] >= 16 and _cpu_strong(hw) else []) + ["openwhispr-text-edit-0.8b"],
        cpu_min_ram=8)
    if cleanup:
        where = placement["cleanup"]
        why["cleanup"] = (f"{cleanup['name']} fits in {gpu_desc} next to the other models ({where['accel']})"
                          if where["where"] == "gpu" else
                          f"{cleanup['name']} on the processor ({hw['cpu_threads']} threads, {hw['ram_gb']:g} GB RAM); adds a second or two")
    else:
        why["cleanup"] = f"skipped: needs 8 GB RAM or a GPU (this PC has {hw['ram_gb']:g} GB)"

    assistant = pick_text(
        "assistant",
        ["qwen3.5-9b", "qwen3.5-4b", "qwen3.5-2b"],
        (["qwen3.5-2b"] if _cpu_strong(hw) else []) + ["qwen3.5-0.8b"],
        cpu_min_ram=16 if not _cpu_strong(hw) else 12)
    if assistant:
        where = placement["assistant"]
        if where["where"] == "gpu":
            why["assistant"] = f"{assistant['name']} is the largest that still fits in {gpu_desc} with the cleanup model loaded"
        elif where["where"] == "split":
            why["assistant"] = f"{assistant['name']} split: {int(where['gpu_fraction']*100)}% on the GPU, rest in RAM"
        else:
            why["assistant"] = f"{assistant['name']} on the processor; bigger models answer too slowly without a GPU"
    else:
        why["assistant"] = f"skipped: needs 16 GB RAM or a GPU with spare memory"

    # With no cleanup model, the Clean variant of Ribbon removes fillers by itself
    if not cleanup and dict_pick["id"] == "openwhispr-ribbon-1":
        dict_pick = find_model("openwhispr-ribbon-1-clean")
        why["dictation"] += "; the Clean variant removes filler words because no cleanup model fits"

    if hw["on_battery"]:
        why["battery"] = "on battery: everything runs on the processor until you plug in (the GPU stays asleep)"
    return {
        "dictation": dict_pick["id"],
        "cleanup": cleanup["id"] if cleanup else None,
        "assistant": assistant["id"] if assistant else None,
        "why": why,
        "placement": placement,
        "budget": {"vram_left_gb": round(vram_left, 2), "ram_left_gb": round(ram_left, 2),
                   "disk_left_gb": round(disk_left, 1)},
    }


def accel_for(m: dict[str, Any], hw: dict[str, Any], rt: dict[str, Any], rec: dict[str, Any] | None = None) -> dict[str, Any]:
    """Backend to use right now for model m (battery -> cpu), with llama.cpp layer offload."""
    acc, how = _gpu_backend_for(m["runtime"], hw, rt, planned=not _runtime_ready(m["runtime"], rt))
    out: dict[str, Any] = {"accel": acc, "how": how}
    if m["runtime"] == "llama.cpp":
        pl = (rec or {}).get("placement", {}).get(m["role"]) if rec and rec.get(m["role"]) == m["id"] else None
        if acc == "cpu":
            out["gpu_layers"] = 0
        elif pl:
            out["gpu_layers"] = pl.get("gpu_layers", 999)
        else:
            vram = max(0.0, hw["vram_gb"] - VRAM_RESERVE_GB)
            out["gpu_layers"] = 999 if m["mem_gb"] <= vram else max(0, int(32 * vram / m["mem_gb"]))
    if hw["on_battery"] and acc != "cpu":
        out.update(accel="cpu", how="on battery: processor only (the GPU stays asleep)", plugged_in=acc)
        if "gpu_layers" in out:
            out["gpu_layers"] = 0
    out["device"] = "cuda" if out["accel"] == "cuda" else ("cpu" if out["accel"] == "cpu" else out["accel"])
    if m["runtime"] == "llama.cpp":
        # Ready-to-use llama-server flags; --device keeps it off an integrated GPU
        gpu = next((g for g in hw["gpus"] if g["discrete"]), None)
        dev = llama_device_for(gpu) if out["accel"] != "cpu" else None
        if dev:
            out["device"] = dev
        out["llama_args"] = (["-ngl", str(out["gpu_layers"])] + (["--device", dev] if dev else [])
                             if out["accel"] != "cpu" else ["-ngl", "0", "--device", "none"])
        out["llama_args"] += ["-c", str(m.get("ctx", 4096)), "--jinja"]
        if m["role"] == "cleanup":
            out["llama_args"] += ["--spec-type", "ngram-cache", "--spec-draft-n-max", "32"]
    out["threads"] = max(1, min(8, (hw["cpu_threads"] or 2) // 2))
    return out


def _fits(m: dict[str, Any], hw: dict[str, Any], rt: dict[str, Any]) -> tuple[bool, str]:
    if not _runtime_possible(m["runtime"], rt):
        return False, f"needs {m['runtime']}"
    langs = hw["languages"]
    if m["role"] == "dictation" and not _speaks(m, langs):
        return False, "does not speak " + ", ".join(l for l in langs if l not in m["languages"])
    acc, _ = _gpu_backend_for(m["runtime"], hw, rt)
    vram = max(0.0, hw["vram_gb"] - VRAM_RESERVE_GB) if acc != "cpu" else 0.0
    if m.get("needs_gpu") and acc == "cpu":
        return (hw["ram_gb"] >= 8 and _cpu_strong(hw)), "slow without an NVIDIA GPU"
    if m["mem_gb"] <= vram:
        return True, f"runs on the GPU ({acc})"
    if m["mem_gb"] <= hw["ram_gb"] * RAM_SHARE:
        if m["runtime"] == "llama.cpp" and m["role"] == "assistant" and not vram and m["mem_gb"] > 2.5:
            return False, "too slow on the processor alone"
        return True, "runs on the processor" if not vram else "split between GPU and RAM"
    return False, f"needs {m['mem_gb']:g} GB memory"


def list_models(hw: dict[str, Any] | None = None, rt: dict[str, Any] | None = None) -> dict[str, Any]:
    hw = hw or probe_hardware()
    rt = rt or probe_runtimes()
    rec = plan(hw, rt)
    chosen = effective_choice()
    roles: dict[str, list] = {r: [] for r in ROLES + EXTRA_ROLES}
    for m in all_models():
        p, src = installed_path(m)
        fits, why = _fits(m, hw, rt)
        acc = accel_for(m, hw, rt, rec)
        roles[m["role"]].append({
            "id": m["id"], "name": m["name"], "role": m["role"], "size_mb": m["size_mb"],
            "runtime": m["runtime"], "languages": m["languages"], "installed": p is not None,
            "recommended": rec.get(m["role"]) == m["id"], "fits": fits, "note": m["note"],
            "licence": m["licence"],
            # extras
            "detail": m.get("detail", ""), "fit_reason": why, "accel": acc["accel"],
            "runtime_ready": _runtime_ready(m["runtime"], rt), "in_use": chosen.get(m["role"]) == m["id"],
            "path": str(p) if p else None, "source": src or None, "card": m.get("card", ""),
            "removable": bool(m.get("files")) and (_model_dir(m) / ".complete").exists(),
            "mem_gb": m["mem_gb"], "optional": m["role"] != "dictation",
            "downloading": _download_progress(m["id"]),
        })
    for r in ROLES:
        roles[r].sort(key=lambda x: (not x["recommended"], not x["installed"], -find_model(x["id"]).get("quality", 0)))
    hw_out = {k: hw[k] for k in ("ram_gb", "vram_gb", "gpu", "cpu_threads", "on_battery", "disk_free_gb",
                                 "gpu_vendor", "gpu_asleep", "cpu", "laptop", "languages")}
    return {"hardware": hw_out, "roles": roles, "recommended": {r: rec[r] for r in ROLES}, "why": rec["why"],
            "chosen": chosen, "runtimes": rt}


# ---------------------------------------------------------------------------
# Choice
# ---------------------------------------------------------------------------
def _legacy_dictation_id() -> str | None:
    """The model the older obuntu-dictate uses: ~/.config/obuntu/dictation-model, else its
    default (distil-large-v3 when nvidia-smi exists, base.en otherwise), if it is on disk."""
    name = _read(LEGACY_DICTATION_CFG) or ("distil-large-v3" if shutil.which("nvidia-smi") else "base.en")
    if name.startswith("/"):
        for m in all_models():
            p, _ = installed_path(m)
            if m["role"] == "dictation" and p and str(p) == name.rstrip("/"):
                return m["id"]
        return None
    for m in all_models():
        if m["role"] == "dictation" and (m.get("fw_name") == name or m["id"] == name):
            if installed_path(m)[0]:
                return m["id"]
    return None


def effective_choice() -> dict[str, str | None]:
    cfg = load_config()
    out: dict[str, str | None] = {}
    for r in ROLES:
        v = cfg.get(r)
        out[r] = v if isinstance(v, str) and v and v != "none" else None
    for r in EXTRA_ROLES:
        v = cfg.get(r)
        out[r] = v if isinstance(v, str) and v and v != "none" else None
    if not out["dictation"]:
        out["dictation"] = _legacy_dictation_id()
    return out


def role_path(role: str) -> str | None:
    mid = effective_choice().get(role)
    m = find_model(mid) if mid else None
    if not m:
        # A legacy dictation-model name that faster-whisper resolves from its HF cache
        return None
    p, _ = installed_path(m)
    return str(p) if p else None


def use(role: str, mid: str) -> str:
    if role not in ROLES + EXTRA_ROLES:
        raise ValueError(f"unknown role {role!r} (dictation|cleanup|assistant|speech)")
    if mid in ("none", "", "off"):
        if role == "dictation":
            raise ValueError("dictation cannot be turned off; pick another model")
        save_config_keys(**{role: None})
        return f"{role}: off"
    m = find_model(mid)
    if not m:
        raise ValueError(f"unknown model {mid!r}")
    if m["role"] != role:
        raise ValueError(f"{mid} is for {m['role']}, not {role}")
    p, src = installed_path(m)
    if not p:
        raise ValueError(f"{m['name']} is not downloaded yet (obuntu-voice-models download {mid})")
    if src in ("openwhispr", "ollama") and not (_model_dir(m) / ".complete").exists():
        p = adopt(m) or p
    save_config_keys(**{role: mid})
    # Keep the older obuntu-dictate (faster-whisper / whisper.cpp) path working
    if role == "dictation" and m["runtime"] in ("faster-whisper", "whisper.cpp"):
        val = m["fw_name"] if src in ("huggingface-cache", "legacy") else str(p)
        with contextlib.suppress(Exception):
            LEGACY_DICTATION_CFG.write_text(val + "\n")
    return f"{role}: {m['name']} ({p})"


# ---------------------------------------------------------------------------
# Downloads
# ---------------------------------------------------------------------------
UA = "obuntu-voice-models/1"
_PROGRESS_DIR = pathlib.Path(os.environ.get("XDG_RUNTIME_DIR", "/tmp")) / "obuntu"


def _progress_file(mid: str) -> pathlib.Path:
    return _PROGRESS_DIR / f"voice-dl-{mid}.json"


def _download_progress(mid: str) -> int | None:
    f = _progress_file(mid)
    try:
        d = json.loads(f.read_text())
        if os.path.exists(f"/proc/{d['pid']}"):
            return int(d["pct"])
    except Exception:
        pass
    return None


class Reporter:
    """Prints 'PROGRESS <pct> <id> <text>' lines (at most ~1 per percent / 2 s)."""

    def __init__(self, mid: str, total: int, out: Callable[[str], None] | None = None):
        self.mid, self.total, self.done_before = mid, max(1, total), 0
        self.last_pct, self.last_t = -1, 0.0
        self.out = out or (lambda s: print(s, flush=True))
        self.t0, self.bytes0 = time.time(), -1

    def update(self, file_done: int, force: bool = False, text: str = "") -> None:
        done = self.done_before + file_done
        if self.bytes0 < 0:
            self.bytes0, self.t0 = done, time.time()
        pct = min(100, int(done * 100 / self.total))
        now = time.time()
        if not force and pct == self.last_pct and now - self.last_t < 2:
            return
        self.last_pct, self.last_t = pct, now
        rate = (done - self.bytes0) / max(0.5, now - self.t0) if now - self.t0 > 1 else 0
        msg = text or f"{done/1e6:.0f}/{self.total/1e6:.0f} MB" + (f" · {rate/1e6:.1f} MB/s" if rate > 0 else "")
        self.out(f"PROGRESS {pct} {self.mid} {msg}")
        with contextlib.suppress(Exception):
            _PROGRESS_DIR.mkdir(parents=True, exist_ok=True)
            _progress_file(self.mid).write_text(json.dumps({"pid": os.getpid(), "pct": pct}))


def _sha256(path: pathlib.Path, rep: Reporter | None = None) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        while True:
            b = f.read(4 << 20)
            if not b:
                break
            h.update(b)
    return h.hexdigest()


def fetch(url: str, dest: pathlib.Path, size: int | None, sha256: str | None,
          rep: Reporter | None = None, retries: int = 4, timeout: float = 30) -> None:
    """Download url to dest, resuming dest.part; checks size and sha256."""
    part = dest.with_name(dest.name + ".part")
    dest.parent.mkdir(parents=True, exist_ok=True)
    attempt = 0
    while True:
        have = part.stat().st_size if part.exists() else 0
        if size and have > size:
            part.unlink()
            have = 0
        if size and have == size:
            break
        req = urllib.request.Request(url, headers={"User-Agent": UA, **({"Range": f"bytes={have}-"} if have else {})})
        try:
            with urllib.request.urlopen(req, timeout=timeout) as r:
                if have and r.status != 206:
                    have = 0                       # server ignored Range: start over
                mode = "ab" if have else "wb"
                with open(part, mode) as f:
                    got = have
                    while True:
                        chunk = r.read(1 << 20)
                        if not chunk:
                            break
                        f.write(chunk)
                        got += len(chunk)
                        if rep:
                            rep.update(got)
            if size is None or part.stat().st_size >= size:
                break
            raise urllib.error.URLError("connection closed early")
        except urllib.error.HTTPError as e:
            if e.code == 416:
                if size and have == size:
                    break
                part.unlink(missing_ok=True)
                raise RuntimeError(f"size mismatch for {dest.name}: the server has {have} bytes, expected {size}") from e
            if e.code in (401, 403, 404):
                raise RuntimeError(f"download refused ({e.code}) for {url}") from e
            attempt += 1
            if attempt > retries:
                raise RuntimeError(f"download failed: {e}") from e
        except (urllib.error.URLError, TimeoutError, ConnectionError, OSError) as e:
            attempt += 1
            if attempt > retries:
                raise RuntimeError(f"download failed after {retries} retries: {e} (run it again to resume)") from e
            if rep:
                rep.out(f"PROGRESS {rep.last_pct if rep.last_pct >= 0 else 0} {rep.mid} network hiccup, resuming ({attempt}/{retries})…")
            time.sleep(min(30, 2 ** attempt))
    real = part.stat().st_size
    if size is not None and real != size:
        part.unlink(missing_ok=True)
        raise RuntimeError(f"size mismatch for {dest.name}: got {real}, expected {size}")
    if sha256:
        if rep:
            rep.update(real, force=True, text="checking the download…")
        got = _sha256(part)
        if got != sha256:
            part.unlink(missing_ok=True)
            raise RuntimeError(f"checksum mismatch for {dest.name} (got {got[:12]}…, expected {sha256[:12]}…); deleted, try again")
    os.replace(part, dest)


def download(mid: str, out: Callable[[str], None] | None = None) -> pathlib.Path:
    m = find_model(mid)
    if not m or not m.get("files"):
        raise ValueError(f"unknown or non-downloadable model {mid!r}")
    out = out or (lambda s: print(s, flush=True))
    if (_model_dir(m) / ".complete").exists() and installed_path(m)[0]:
        out(f"PROGRESS 100 {mid} already downloaded")
        return installed_path(m)[0]
    p, src = installed_path(m)
    if p and src == "huggingface-cache":
        out(f"PROGRESS 100 {mid} already in the Hugging Face cache ({p})")
        return p
    linked = adopt(m, out)          # OpenWhispr / HF cache / Ollama copy: link, don't download
    if linked:
        return linked
    d = _model_dir(m)
    d.mkdir(parents=True, exist_ok=True)
    total = _size_bytes(m)
    need = total * (2 if m["files"][0].get("extract") else 1)
    free = shutil.disk_usage(d).free
    if free < need - sum((d / (f["name"] + ".part")).stat().st_size for f in m["files"] if (d / (f["name"] + ".part")).exists()):
        raise RuntimeError(f"not enough disk space: {m['name']} needs {need/1e9:.1f} GB, {free/1e9:.1f} GB free")
    with open(d / ".lock", "w") as lk:
        try:
            fcntl.flock(lk, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise RuntimeError(f"{m['name']} is already downloading")
        rep = Reporter(mid, total, out)
        rep.update(0, force=True, text=f"starting {m['name']} ({total/1e6:.0f} MB)")
        try:
            for f in m["files"]:
                target = d / f["name"]
                if not target.exists():
                    fetch(f["url"], target, f.get("size"), f.get("sha256"), rep)
                rep.done_before += f.get("size", 0)
                if f.get("extract"):
                    rep.update(0, force=True, text="unpacking…")
                    _extract(target, d, f["extract"])
                    target.unlink()
            (d / ".complete").write_text(json.dumps({"id": mid, "time": int(time.time()),
                                                      "files": [{k: f.get(k) for k in ("name", "size", "sha256")} for f in m["files"]]}))
            rep.update(0, force=True, text="done")
        finally:
            _progress_file(mid).unlink(missing_ok=True)
    return installed_path(m)[0]


def _extract(archive: pathlib.Path, d: pathlib.Path, top: str) -> None:
    tmp = pathlib.Path(tempfile.mkdtemp(dir=d, prefix=".x-"))
    try:
        with tarfile.open(archive) as t:
            t.extractall(tmp, filter="data")
        src = tmp / top if (tmp / top).is_dir() else tmp
        for item in src.iterdir():
            dst = d / item.name
            if dst.exists():
                shutil.rmtree(dst) if dst.is_dir() else dst.unlink()
            shutil.move(str(item), dst)
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


def remove(mid: str) -> str:
    m = find_model(mid)
    if not m:
        raise ValueError(f"unknown model {mid!r}")
    p, src = installed_path(m)
    d = _model_dir(m)
    if src and not (d / ".complete").exists():
        raise ValueError(f"{m['name']} belongs to {src} ({p}); remove it there")
    if not d.exists():
        return f"{m['name']} was not downloaded"
    shutil.rmtree(d)
    if _read(LEGACY_DICTATION_CFG).rstrip("/") == str(d):
        LEGACY_DICTATION_CFG.unlink(missing_ok=True)
    cfg = load_config()
    if cfg.get(m["role"]) == mid:
        save_config_keys(**{m["role"]: None})
    return f"removed {m['name']}"


def ensure_runtime(m: dict[str, Any], out: Callable[[str], None]) -> bool:
    """Install the user-level Python runtime a model needs (pip into dictate-venv).
    System runtimes (llama.cpp) are only reported."""
    rt = probe_runtimes()
    if _runtime_ready(m["runtime"], rt):
        return True
    if m["runtime"] == "sherpa-onnx":
        if not VENV_PY.exists():
            out(f"PROGRESS 0 {m['id']} creating the voice Python environment…")
            subprocess.run([sys.executable if sys.executable else "python3", "-m", "venv", str(VENV)], check=True)
        out(f"PROGRESS 0 {m['id']} installing sherpa-onnx (speech runtime, ~30 MB)…")
        r = subprocess.run([str(VENV_PY), "-m", "pip", "install", "--quiet", "--disable-pip-version-check",
                            "sherpa-onnx>=1.12"], capture_output=True, text=True)
        if r.returncode != 0:
            out(f"ERROR could not install sherpa-onnx: {(r.stderr or r.stdout).strip().splitlines()[-1:]}")
            return False
        return True
    if m["runtime"] == "pokka":
        if not VENV_PY.exists():
            out(f"PROGRESS 0 {m['id']} creating the voice Python environment…")
            subprocess.run([sys.executable if sys.executable else "python3", "-m", "venv", str(VENV)], check=True)
        out(f"PROGRESS 0 {m['id']} installing {_POKKA_RUNTIME} (speech runtime, ~20 MB)…")
        r = subprocess.run([str(VENV_PY), "-m", "pip", "install", "--quiet", "--disable-pip-version-check", _POKKA_RUNTIME],
                           capture_output=True, text=True)
        if r.returncode != 0:
            out(f"ERROR could not install {_POKKA_RUNTIME}: {(r.stderr or r.stdout).strip().splitlines()[-1:]}")
            return False
        return True
    if m["runtime"] == "faster-whisper":
        out(f"NOTE {m['name']} needs faster-whisper: run `obuntu-dictate install`")
        return False
    if m["runtime"] == "llama.cpp":
        return install_engine(m["id"], out)
    return False


def install_engine(tag: str, out: Callable[[str], None], kind: str | None = None) -> bool:
    """Download the pinned llama.cpp build for this GPU into ~/.local/share/obuntu/llm-engines
    and link bin/llama-server (the path ai/llm_engine.py and ai/providers.py also search)."""
    hw = probe_hardware()
    gpu = next((g for g in hw["gpus"] if g["discrete"] or g.get("vulkan")), None)
    if not kind:
        kind = "rocm" if gpu and gpu["vendor"] == "amd" and gpu.get("rocm") and gpu["discrete"] else \
               ("vulkan" if gpu and gpu.get("vulkan") else "cpu")
    pack = ENGINE_PACKS[kind]
    dest = ENGINE_DIR / f"llama.cpp-{LLAMA_BUILD}-{kind}"
    link = ENGINE_DIR / "bin/llama-server"
    if not (dest / ".complete").exists():
        dest.mkdir(parents=True, exist_ok=True)
        arc = dest / pathlib.Path(pack["url"]).name
        rep = Reporter(tag, pack["size"], out)
        rep.update(0, force=True, text=f"getting the llama.cpp {kind} engine ({pack['size']/1e6:.0f} MB)")
        fetch(pack["url"], arc, pack["size"], pack["sha256"], rep)
        with tarfile.open(arc) as t:
            t.extractall(dest, filter="data")
        arc.unlink()
        (dest / ".complete").write_text(LLAMA_BUILD)
    found = sorted(dest.rglob("llama-server"), key=lambda p: len(p.parts))
    if not found:
        out(f"ERROR llama-server missing from the {kind} engine pack")
        return False
    link.parent.mkdir(parents=True, exist_ok=True)
    tmp = link.with_name(".llama-server.new")
    tmp.unlink(missing_ok=True)
    tmp.symlink_to(found[0])
    os.replace(tmp, link)
    (ENGINE_DIR / "bin/llama-server.kind").write_text(kind + "\n")
    if kind != "cpu":
        llama_devices(str(link), refresh=True, allow_wake=True)
    out(f"PROGRESS 100 {tag} llama.cpp {LLAMA_BUILD} ({kind}) ready")
    return True


def setup(out: Callable[[str], None] | None = None, roles: list[str] | None = None) -> int:
    out = out or (lambda s: print(s, flush=True))
    hw, rt = probe_hardware(), probe_runtimes()
    rec = plan(hw, rt)
    rc = 0
    for role in roles or ROLES:
        mid = rec.get(role)
        if not mid:
            out(f"{role}: skipped ({rec['why'].get(role, '')})")
            continue
        m = find_model(mid)
        out(f"{role}: {m['name']} · {m['size_mb']} MB: {rec['why'].get(role, '')}")
        try:
            download(mid, out)
            ensure_runtime(m, out)
            out(use(role, mid))
        except Exception as e:  # noqa: BLE001 - keep going with the other roles
            out(f"ERROR {role}: {e}")
            rc = 1
    saved = dedupe(out)
    if saved:
        out(f"Shared {saved/1e9:.2f} GB with models other apps had already downloaded")
    return rc


def status() -> dict[str, Any]:
    hw, rt = probe_hardware(), probe_runtimes()
    rec = plan(hw, rt)
    chosen = effective_choice()
    roles = {}
    for r in ROLES:
        mid = chosen.get(r)
        m = find_model(mid) if mid else None
        if not m:
            roles[r] = {"id": None, "recommended": rec[r]}
            continue
        p, src = installed_path(m)
        a = accel_for(m, hw, rt, rec)
        roles[r] = {"id": mid, "name": m["name"], "installed": p is not None, "path": str(p) if p else None,
                    "runtime": m["runtime"], "runtime_ready": _runtime_ready(m["runtime"], rt),
                    "accel": a["accel"], "gpu_layers": a.get("gpu_layers"), "recommended": rec[r],
                    "usage": m.get("usage")}
    downloading = {m["id"]: pct for m in CATALOG if (pct := _download_progress(m["id"])) is not None}
    return {"roles": roles, "downloading": downloading, "runtimes": rt,
            "hardware": {k: hw[k] for k in ("ram_gb", "vram_gb", "gpu", "cpu_threads", "on_battery", "disk_free_gb")}}
