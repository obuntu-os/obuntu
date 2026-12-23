#!/usr/bin/env python3
"""Offline tests for the voice model catalog additions: Parakeet TDT v3 (dictation alternative) and the optional
spoken-replies voice. No network, no download, no model."""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import pathlib
import re
import sys
import unittest
import unittest.mock

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))  # .../lib/obuntu

from voice import models as vm  # noqa: E402

NONCOMMERCIAL = re.compile(r"(?i)\bNC\b|non-?commercial|research only|cc-by-nc")


class CatalogTests(unittest.TestCase):
    def test_every_download_is_pinned_and_commercially_usable(self):
        for m in vm.CATALOG:
            self.assertFalse(NONCOMMERCIAL.search(m["licence"]), m["id"])
            for f in m["files"]:
                if f["name"].endswith((".bz2", ".gz", ".bin", ".gguf")):
                    self.assertRegex(f.get("sha256", ""), r"^[0-9a-f]{64}$", f"{m['id']}: {f['name']} must have a pinned sha256")

    def test_parakeet_is_a_cc_by_dictation_option_with_credit(self):
        m = vm.find_model("parakeet-tdt-0.6b-v3")
        self.assertEqual((m["role"], m["licence"], m["runtime"]), ("dictation", "CC-BY-4.0", "sherpa-onnx"))
        self.assertIn("NVIDIA", m["detail"])                     # CC-BY: the credit travels with the model entry
        self.assertEqual(m["files"][0]["sha256"], "a2bc508667e1016024d4a335627c1f3d866a0b9e70a2279fed299b18e756e3d1")

    def test_speech_is_an_optional_extra_never_part_of_setup_or_the_plan(self):
        self.assertNotIn("speech", vm.ROLES)
        self.assertIn("speech", vm.EXTRA_ROLES)
        k = vm.find_model("kokoro-v1.0-int8")
        self.assertEqual((k["role"], k["licence"]), ("speech", "Apache-2.0"))
        hw, rt = vm.probe_hardware(), vm.probe_runtimes()
        plan = vm.plan(hw, rt)
        self.assertNotIn("speech", plan)
        d = vm.list_models(hw, rt)
        self.assertIn("speech", d["roles"])
        # Kokoro stays first (the default) until Pokka Mini has had a listening check; Pokka is only used when chosen
        self.assertEqual([r["id"] for r in d["roles"]["speech"]], ["kokoro-v1.0-int8", "pokka-mini-q8"])
        self.assertFalse(d["roles"]["speech"][0]["installed"])

    def test_pokka_mini_is_pinned_file_by_file(self):
        m = vm.find_model("pokka-mini-q8")
        self.assertEqual((m["role"], m["runtime"]), ("speech", "pokka"))
        self.assertTrue(m["licence"].startswith("Apache-2.0") and not NONCOMMERCIAL.search(m["licence"]))
        names = [f["name"] for f in m["files"]]
        self.assertEqual(len(names), 44)
        for f in m["files"]:     # every file at one immutable revision, with its size and sha256
            self.assertIn(f"/resolve/{vm._POKKA_REV}/pokka-mini-q8/{f['name']}", f["url"])
            self.assertTrue(f["size"] > 0 and re.fullmatch(r"[0-9a-f]{64}", f["sha256"]), f["name"])
        for need in ("model.safetensors", "tokenizer-v5.json", "voices/voices.json", "voices/ATTRIBUTION.md",
                     "assets/LICENSES.md", "voices/presets/en-us-f.safetensors"):
            self.assertIn(need, names)
        self.assertEqual(sum(f["size"] for f in m["files"]), 162022722)
        self.assertRegex(vm._POKKA_RUNTIME, r"^pokka-tts==\d+\.\d+\.\d+$")    # an exact version, never a range

    def test_pokka_runtime_is_installed_into_the_voice_venv(self):
        m, calls = vm.find_model("pokka-mini-q8"), []
        rt = {**vm.probe_runtimes(), "pokka": False}
        with unittest.mock.patch.object(vm, "probe_runtimes", return_value=rt), \
             unittest.mock.patch.object(vm, "VENV_PY", pathlib.Path(sys.executable)), \
             unittest.mock.patch.object(vm.subprocess, "run",
                                        side_effect=lambda a, **k: calls.append(a) or unittest.mock.Mock(returncode=0)):
            self.assertTrue(vm.ensure_runtime(m, lambda s: None))
        self.assertEqual(calls[-1][-1], vm._POKKA_RUNTIME)
        self.assertTrue(vm._runtime_ready("pokka", {**rt, "pokka": True}))

    def test_a_finished_pokka_download_counts_as_installed(self):
        import tempfile
        m = vm.find_model("pokka-mini-q8")
        with tempfile.TemporaryDirectory() as td, unittest.mock.patch.object(vm, "MODELS_DIR", pathlib.Path(td)):
            d = vm._model_dir(m)
            d.mkdir(parents=True)
            (d / ".complete").write_text("{}")
            self.assertEqual(vm.installed_path(m)[0], None)          # no model file: not installed
            (d / "model.safetensors").write_text("x")
            self.assertEqual(vm.installed_path(m), (d, "obuntu"))

    def test_permissive_only_switches_the_pick_to_parakeet(self):
        hw, rt = vm.probe_hardware(), vm.probe_runtimes()
        rt = {**rt, "sherpa-onnx": True, "sherpa-onnx-installable": True}
        hw = {**hw, "languages": ["en"]}
        # Ribbon 1, or its Clean variant when this machine (e.g. a small VM) has no room for a cleanup model
        self.assertIn(vm.plan(hw, rt)["dictation"], ("openwhispr-ribbon-1", "openwhispr-ribbon-1-clean"))
        vm.save_config_keys(permissive_licences_only=True)
        self.assertEqual(vm.plan(hw, rt)["dictation"], "parakeet-tdt-0.6b-v3")

    def test_use_accepts_the_speech_role(self):
        with self.assertRaises(ValueError):
            vm.use("speech", "kokoro-v1.0-int8")                  # not downloaded: refused, but the role itself is known
        with self.assertRaises(ValueError) as cm:
            vm.use("nonsense", "x")
        self.assertIn("speech", str(cm.exception))


if __name__ == "__main__":
    unittest.main()
