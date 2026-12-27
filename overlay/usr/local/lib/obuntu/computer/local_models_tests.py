#!/usr/bin/env python3
"""Unit tests for computer/local_models.py, COMPUTER_MODEL_CATALOG entries, obuntu-computer vision/pilot-model CLI,
and obuntu-model-fetch vision/pilot local installation (CPU-only, sandboxed, zero network or GPU access)."""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import json
import os
import pathlib
import stat
import subprocess
import sys
import tarfile
import tempfile
import unittest
import unittest.mock

LIB_DIR = pathlib.Path(__file__).resolve().parents[1]  # .../overlay/usr/local/lib/obuntu
BIN_DIR = LIB_DIR.parents[1] / "bin"                   # .../overlay/usr/local/bin
sys.path.insert(0, str(LIB_DIR))

from computer import Rect, UIElement, local_models, models, screen_det, screen_ocr  # noqa: E402


class VisionHelperTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.base = pathlib.Path(self.tmp.name)
        self.home = self.base / "home"
        self.xdg_data = self.base / "data"
        self.sys_models = self.base / "sys-models"
        for d in (self.home, self.xdg_data, self.sys_models):
            d.mkdir(parents=True, exist_ok=True)
        self.env_patch = unittest.mock.patch.dict(
            os.environ,
            {
                "HOME": str(self.home),
                "XDG_DATA_HOME": str(self.xdg_data),
                "OBUNTU_SYSTEM_MODELS_DIR": str(self.sys_models),
                "OBUNTU_SCREEN_DET": "",
                "OBUNTU_SCREEN_OCR": "",
            },
        )
        self.env_patch.start()
        screen_det._shared, screen_det._failed = None, ""
        screen_ocr._shared, screen_ocr._failed = None, ""

    def tearDown(self) -> None:
        screen_det._shared, screen_det._failed = None, ""
        screen_ocr._shared, screen_ocr._failed = None, ""
        self.env_patch.stop()
        self.tmp.cleanup()

    def _install_dummy_vision_files(self, target_dir: pathlib.Path) -> None:
        target_dir.mkdir(parents=True, exist_ok=True)
        (target_dir / "obuntu-screen-det-v1.onnx").write_bytes(b"ONNX-DET")
        (target_dir / "obuntu-screen-det-v1.json").write_text('{"size": 1024, "stride": 4, "thresh": 0.34}')
        (target_dir / "obuntu-ocr-rec-v1.onnx").write_bytes(b"ONNX-OCR")
        (target_dir / "obuntu-ocr-rec-v1.json").write_text('{"height": 32, "charset": "abc ", "mean": 0.5, "std": 0.25}')

    def test_vision_status_missing_and_installed(self) -> None:
        st_missing = local_models.vision_status()
        self.assertFalse(st_missing["ready"])
        self.assertFalse(st_missing["detector"]["available"])
        self.assertFalse(st_missing["ocr"]["available"])
        self.assertIn("not installed", st_missing["hint"])

        screen_dir = self.xdg_data / "obuntu/models/screen"
        self._install_dummy_vision_files(screen_dir)

        with unittest.mock.patch.object(
            local_models,
            "_runtime_readiness",
            return_value={"onnxruntime": True, "numpy": True, "pil": True, "ready": True},
        ):
            st_ok = local_models.vision_status()
            self.assertTrue(st_ok["ready"])
            self.assertTrue(st_ok["detector"]["ready"])
            self.assertTrue(st_ok["ocr"]["ready"])
            self.assertEqual(st_ok["detector"]["path"], str(screen_dir / "obuntu-screen-det-v1.onnx"))
            self.assertEqual(st_ok["ocr"]["path"], str(screen_dir / "obuntu-ocr-rec-v1.onnx"))
            self.assertTrue(st_ok["onnxruntime"])
            self.assertTrue(st_ok["numpy"])
            self.assertTrue(st_ok["pil"])

        with unittest.mock.patch.object(
            local_models,
            "_runtime_readiness",
            return_value={"onnxruntime": False, "numpy": True, "pil": True, "ready": False},
        ):
            st_no_ort = local_models.vision_status()
            self.assertFalse(st_no_ort["ready"])
            self.assertIn("python3-onnxruntime", st_no_ort["hint"])

    def test_vision_analyze_missing_file_and_missing_model_fallback(self) -> None:
        res_no_img = local_models.vision_analyze(str(self.base / "missing.png"))
        self.assertFalse(res_no_img["ok"])
        self.assertIn("not found", res_no_img["error"].lower())
        self.assertEqual(res_no_img["elements"], [])

        shot = self.base / "shot.png"
        shot.write_bytes(b"\x89PNG\r\n\x1a\nfakepng")
        res_no_model = local_models.vision_analyze(str(shot))
        self.assertFalse(res_no_model["ok"])
        self.assertFalse(res_no_model["ready"])
        self.assertTrue(res_no_model["error"])
        self.assertEqual(res_no_model["elements"], [])

    def test_vision_analyze_with_synthetic_detector_output(self) -> None:
        shot = self.base / "shot.png"
        shot.write_bytes(b"\x89PNG\r\n\x1a\nfakepng")
        synthetic = [
            UIElement(
                id="d1",
                role="push button",
                name="Save Changes",
                rect=Rect(120, 80, 140, 36),
                source="detector",
                clickable=True,
                editable=False,
                score=0.942,
            ),
            UIElement(
                id="d2",
                role="entry",
                name="Filter settings",
                rect=Rect(300, 80, 240, 34),
                source="detector",
                clickable=True,
                editable=True,
                score=0.881,
            ),
            UIElement(
                id="d3",
                role="label",
                name="Network connected",
                rect=Rect(120, 150, 200, 22),
                source="detector",
                clickable=False,
                editable=False,
                score=0.775,
            ),
        ]
        with unittest.mock.patch.object(screen_det, "detect_image", return_value=synthetic):
            res = local_models.vision_analyze(str(shot))

        self.assertTrue(res["ok"])
        self.assertEqual(res["error"], "")
        self.assertEqual(len(res["elements"]), 3)
        b0 = res["elements"][0]
        self.assertEqual(b0["role"], "push button")
        self.assertEqual(b0["name"], "Save Changes")
        self.assertEqual(b0["bbox"], [120, 80, 260, 116])
        self.assertAlmostEqual(b0["score"], 0.942, places=3)
        self.assertTrue(b0["clickable"])
        self.assertIn("3 element(s)", res["summary"])
        self.assertIn("Save Changes", res["summary"])
        self.assertIn("Network connected", res["summary"])


class PilotDiscoveryTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.base = pathlib.Path(self.tmp.name)
        self.home = self.base / "home"
        self.xdg_data = self.base / "data"
        self.sys_models = self.base / "sys-models"
        for d in (self.home, self.xdg_data, self.sys_models):
            d.mkdir(parents=True, exist_ok=True)
        self.env_patch = unittest.mock.patch.dict(
            os.environ,
            {
                "HOME": str(self.home),
                "XDG_DATA_HOME": str(self.xdg_data),
                "OBUNTU_SYSTEM_MODELS_DIR": str(self.sys_models),
                "OBUNTU_PILOT_MODEL": "",
                "OBUNTU_PILOT_MMPROJ": "",
                "OBUNTU_S2_MODEL": "",
                "OBUNTU_PILOT_TIER": "gpu",
            },
        )
        self.env_patch.start()

    def tearDown(self) -> None:
        self.env_patch.stop()
        self.tmp.cleanup()

    def _populate_pilot_dir(self, d: pathlib.Path, *, with_mmproj: bool = True, with_s2: bool = False) -> tuple[pathlib.Path, pathlib.Path]:
        d.mkdir(parents=True, exist_ok=True)
        actor = d / "obuntu-actor-Q8_0.gguf"
        actor.write_bytes(b"GGUF-ACTOR")
        mmproj = d / "obuntu-actor-mmproj-f16.gguf"
        if with_mmproj:
            mmproj.write_bytes(b"GGUF-MMPROJ")
        if with_s2:
            (d / "obuntu-s2-Q4_K_M.gguf").write_bytes(b"GGUF-S2")
        return actor, mmproj

    def test_missing_case(self) -> None:
        info = local_models.find_pilot_model()
        self.assertFalse(info["ready"])
        self.assertEqual(info["actor_gguf"], "")
        self.assertEqual(info["mmproj_gguf"], "")
        self.assertEqual(info["s2_gguf"], "")
        with self.assertRaises(FileNotFoundError):
            local_models.pilot_server_argv()

    def test_mixed_2b_and_4b_dir_pairs_matching_mmproj(self) -> None:
        d = self.xdg_data / "obuntu/models/pilot"
        d.mkdir(parents=True, exist_ok=True)
        for name in (
            "obuntu-actor-Q5_K_M.gguf",
            "obuntu-actor-mmproj-q8_0.gguf",
            "obuntu-actor-pro-IQ4_XS.gguf",
            "obuntu-actor-pro-mmproj-q8_0.gguf",
        ):
            (d / name).write_bytes(b"GGUF")
        info = local_models.find_pilot_model()
        self.assertTrue(info["ready"])
        self.assertTrue(info["actor_gguf"].endswith("obuntu-actor-pro-IQ4_XS.gguf"))
        self.assertTrue(info["mmproj_gguf"].endswith("obuntu-actor-pro-mmproj-q8_0.gguf"))

    def test_small_machines_get_2b_actor_and_matching_mmproj(self) -> None:
        d = self.xdg_data / "obuntu/models/pilot"
        d.mkdir(parents=True, exist_ok=True)
        for name in ("obuntu-actor-Q5_K_M.gguf", "obuntu-actor-mmproj-q8_0.gguf",
                     "obuntu-actor-pro-IQ4_XS.gguf", "obuntu-actor-pro-mmproj-q8_0.gguf"):
            (d / name).write_bytes(b"GGUF")
        for tier in ("small-gpu", "cpu"):
            with unittest.mock.patch.dict(os.environ, {"OBUNTU_PILOT_TIER": tier}):
                info = local_models.find_pilot_model()
                self.assertTrue(info["actor_gguf"].endswith("obuntu-actor-Q5_K_M.gguf"), tier)
                self.assertTrue(info["mmproj_gguf"].endswith("obuntu-actor-mmproj-q8_0.gguf"), tier)

    def test_pilot_profile_tiers_from_hardware(self) -> None:
        with unittest.mock.patch.dict(os.environ, {"OBUNTU_PILOT_TIER": ""}):
            self.assertEqual(local_models.pilot_profile(vram_gb=8.0, ram_gb=32, cpus=8)["tier"], "gpu")
            self.assertEqual(local_models.pilot_profile(vram_gb=4.0, ram_gb=16, cpus=8)["tier"], "small-gpu")
            cpu = local_models.pilot_profile(vram_gb=0.0, ram_gb=8, cpus=6)
        self.assertEqual(cpu["tier"], "cpu")
        self.assertEqual(cpu["gpu_layers"], 0)
        self.assertEqual(cpu["threads"], 6)
        self.assertFalse(cpu["prefer_pro"])
        self.assertLess(cpu["image_max_tokens"], 1024)

    def test_server_argv_follows_profile(self) -> None:
        actor, mm = self._populate_pilot_dir(self.xdg_data / "obuntu/models/pilot")
        with unittest.mock.patch.dict(os.environ, {"OBUNTU_PILOT_TIER": "cpu"}):
            cpu = local_models.pilot_profile(vram_gb=0.0, ram_gb=8, cpus=6)
            argv = local_models.pilot_server_argv(port=8123, profile=cpu)
        self.assertEqual(argv[argv.index("--n-gpu-layers") + 1], "0")
        self.assertEqual(argv[argv.index("--threads") + 1], "6")
        self.assertEqual(argv[argv.index("--image-max-tokens") + 1], str(cpu["image_max_tokens"]))
        self.assertNotIn("--flash-attn", argv)
        gpu = local_models.pilot_profile(vram_gb=8.0, ram_gb=32, cpus=8)
        argv = local_models.pilot_server_argv(port=8123, threads=3, profile=gpu)
        self.assertEqual(argv[argv.index("--n-gpu-layers") + 1], "99")
        self.assertEqual(argv[argv.index("--threads") + 1], "3")
        self.assertIn("--flash-attn", argv)
        self.assertEqual(argv.count("--image-min-tokens"), 1)

    def test_actor_never_paired_with_other_family_mmproj(self) -> None:
        d = self.xdg_data / "obuntu/models/pilot"
        d.mkdir(parents=True, exist_ok=True)
        (d / "obuntu-actor-pro-IQ4_XS.gguf").write_bytes(b"GGUF")
        (d / "obuntu-actor-mmproj-q8_0.gguf").write_bytes(b"GGUF")
        self.assertIsNone(local_models._pick_mmproj_in_dir(d, d / "obuntu-actor-pro-IQ4_XS.gguf"))

    def test_partial_actor_without_mmproj_not_ready(self) -> None:
        self._populate_pilot_dir(self.xdg_data / "obuntu/models/pilot", with_mmproj=False)
        info = local_models.find_pilot_model()
        self.assertFalse(info["ready"])
        self.assertTrue(info["actor_gguf"].endswith("obuntu-actor-Q8_0.gguf"))
        self.assertEqual(info["mmproj_gguf"], "")
        self.assertIn("mmproj", info["hint"])

    def test_priority_env_over_user_over_system_and_loopback_argv(self) -> None:
        # 1. System dir
        sys_actor, sys_mm = self._populate_pilot_dir(self.sys_models / "pilot", with_s2=True)
        info_sys = local_models.find_pilot_model()
        self.assertTrue(info_sys["ready"])
        self.assertEqual(info_sys["source"], "system")
        self.assertEqual(info_sys["actor_gguf"], str(sys_actor))
        self.assertEqual(info_sys["mmproj_gguf"], str(sys_mm))
        self.assertTrue(info_sys["s2_gguf"].endswith("obuntu-s2-Q4_K_M.gguf"))

        # 2. User dir overrides system dir
        usr_actor, usr_mm = self._populate_pilot_dir(self.xdg_data / "obuntu/models/pilot")
        info_usr = local_models.find_pilot_model()
        self.assertTrue(info_usr["ready"])
        self.assertEqual(info_usr["source"], "user")
        self.assertEqual(info_usr["actor_gguf"], str(usr_actor))
        self.assertEqual(info_usr["mmproj_gguf"], str(usr_mm))
        # S2 still discovered from system dir fallback
        self.assertTrue(info_usr["s2_gguf"].endswith("obuntu-s2-Q4_K_M.gguf"))

        # 3. OBUNTU_PILOT_MODEL env override (file path) overrides user & system
        env_dir = self.base / "custom-pilot"
        env_actor, env_mm = self._populate_pilot_dir(env_dir)
        with unittest.mock.patch.dict(os.environ, {"OBUNTU_PILOT_MODEL": str(env_actor)}):
            info_env = local_models.find_pilot_model()
            self.assertTrue(info_env["ready"])
            self.assertEqual(info_env["source"], "env")
            self.assertEqual(info_env["actor_gguf"], str(env_actor))
            self.assertEqual(info_env["mmproj_gguf"], str(env_mm))

            argv = local_models.pilot_server_argv(port=8123, threads=6)
            self.assertEqual(argv[0], "llama-server")
            self.assertIn("--host", argv)
            host_val = argv[argv.index("--host") + 1]
            self.assertEqual(host_val, "127.0.0.1")
            self.assertNotIn("0.0.0.0", argv)
            self.assertEqual(argv[argv.index("-m") + 1], str(env_actor))
            self.assertEqual(argv[argv.index("--mmproj") + 1], str(env_mm))
            self.assertEqual(argv[argv.index("--port") + 1], "8123")
            self.assertEqual(argv[argv.index("--threads") + 1], "6")

        with self.assertRaises(ValueError):
            local_models.pilot_server_argv(port=80, info=info_usr)
        with self.assertRaises(ValueError):
            local_models.pilot_server_argv(port=8099, threads=0, info=info_usr)


class ModelFetchAndCliTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.base = pathlib.Path(self.tmp.name)
        self.home = self.base / "home"
        self.xdg_data = self.base / "xdg-data"
        self.sys_models = self.base / "sys-models"
        for d in (self.home, self.xdg_data, self.sys_models):
            d.mkdir(parents=True, exist_ok=True)
        self.fetch_bin = str(BIN_DIR / "obuntu-model-fetch")
        self.comp_bin = str(BIN_DIR / "obuntu-computer")

    def tearDown(self) -> None:
        self.tmp.cleanup()

    def _env(self) -> dict[str, str]:
        return {
            **os.environ,
            "HOME": str(self.home),
            "XDG_DATA_HOME": str(self.xdg_data),
            "OBUNTU_SYSTEM_MODELS_DIR": str(self.sys_models),
        }

    def test_model_fetch_vision_downloads_the_pinned_release_and_refuses_a_wrong_file(self) -> None:
        # A stand-in curl: records the address and "downloads" a file whose checksum cannot match.
        fake = self.base / "bin"
        fake.mkdir()
        curl = fake / "curl"
        curl.write_text(f'#!/bin/bash\nwhile [[ $# -gt 0 ]]; do [[ $1 == -o ]] && out=$2; url=$1; shift; done\n'
                        f'echo "$url" > "{self.base}/url"; echo wrong > "$out"\n')
        curl.chmod(0o755)
        existing = self.xdg_data / "obuntu/models/screen"
        existing.mkdir(parents=True)
        (existing / "keep").write_text("old")
        env = {**self._env(), "PATH": f"{fake}:{os.environ['PATH']}"}
        res = subprocess.run(["bash", self.fetch_bin, "screen"], capture_output=True, text=True, env=env)
        self.assertNotEqual(res.returncode, 0)
        self.assertIn("checksum mismatch", res.stderr)
        self.assertRegex((self.base / "url").read_text(), r"^https://github\.com/obuntu-os/obuntu/releases/download/model-vision-v\d")
        self.assertEqual((existing / "keep").read_text(), "old")

    def test_model_fetch_vision_and_pilot_from_local_list_and_remove(self) -> None:
        # Build ~/obuntu-models-style source layout (screen/, ocr/, release/obuntu-actor/, release/obuntu-s2/)
        src_tree = self.base / "obuntu-models"
        (src_tree / "screen").mkdir(parents=True)
        (src_tree / "ocr").mkdir(parents=True)
        (src_tree / "release/obuntu-actor").mkdir(parents=True)
        (src_tree / "release/obuntu-s2").mkdir(parents=True)

        (src_tree / "screen/obuntu-screen-det-v1.onnx").write_bytes(b"DET-ONNX-BYTES")
        (src_tree / "screen/obuntu-screen-det-v1.json").write_text('{"size": 1024}')
        (src_tree / "ocr/obuntu-ocr-rec-v1.onnx").write_bytes(b"OCR-ONNX-BYTES")
        (src_tree / "ocr/obuntu-ocr-rec-v1.json").write_text('{"height": 32, "charset": "abc"}')

        (src_tree / "release/obuntu-actor/obuntu-actor-Q8_0.gguf").write_bytes(b"ACTOR-GGUF-BYTES")
        (src_tree / "release/obuntu-actor/obuntu-actor-mmproj-f16.gguf").write_bytes(b"MMPROJ-GGUF-BYTES")
        (src_tree / "release/obuntu-actor/export.json").write_text('{"name": "obuntu-actor"}')
        (src_tree / "release/obuntu-s2/obuntu-s2-Q4_K_M.gguf").write_bytes(b"S2-GGUF-BYTES")

        # 1. Install vision via --from-local on ~/obuntu-models layout
        r_vis = subprocess.run(
            ["bash", self.fetch_bin, "vision", "--from-local", str(src_tree)],
            env=self._env(), capture_output=True, text=True, timeout=15,
        )
        self.assertEqual(r_vis.returncode, 0, r_vis.stderr)
        screen_dest = self.xdg_data / "obuntu/models/screen"
        for fname in (
            "obuntu-screen-det-v1.onnx",
            "obuntu-screen-det-v1.json",
            "obuntu-ocr-rec-v1.onnx",
            "obuntu-ocr-rec-v1.json",
        ):
            fp = screen_dest / fname
            self.assertTrue(fp.is_file(), f"Missing {fp}")
            mode = stat.S_IMODE(fp.stat().st_mode)
            self.assertEqual(mode & (stat.S_IWGRP | stat.S_IWOTH), 0, f"Group/other writable: {oct(mode)}")
            self.assertTrue(mode & stat.S_IROTH, f"Not world-readable: {oct(mode)}")
        self.assertFalse((self.xdg_data / "obuntu/models/screen.new").exists())

        # Also test vision install from a single flat directory containing both detector + OCR files
        flat_dir = self.base / "vision-flat"
        flat_dir.mkdir(parents=True)
        for fname in (
            "obuntu-screen-det-v1.onnx",
            "obuntu-screen-det-v1.json",
            "obuntu-ocr-rec-v1.onnx",
            "obuntu-ocr-rec-v1.json",
        ):
            (flat_dir / fname).write_bytes((screen_dest / fname).read_bytes())
        r_flat = subprocess.run(
            ["bash", self.fetch_bin, "vision", "--from-local", str(flat_dir)],
            env=self._env(), capture_output=True, text=True, timeout=15,
        )
        self.assertEqual(r_flat.returncode, 0, r_flat.stderr)

        # Also test vision install from a .tar.gz bundle via 'screen' alias
        tar_path = self.base / "vision-bundle.tar.gz"
        with tarfile.open(tar_path, "w:gz") as tf:
            for fname in (
                "obuntu-screen-det-v1.onnx",
                "obuntu-screen-det-v1.json",
                "obuntu-ocr-rec-v1.onnx",
                "obuntu-ocr-rec-v1.json",
            ):
                tf.add(screen_dest / fname, arcname=fname)
        r_tar = subprocess.run(
            ["bash", self.fetch_bin, "screen", "--from-local", str(tar_path)],
            env=self._env(), capture_output=True, text=True, timeout=15,
        )
        self.assertEqual(r_tar.returncode, 0, r_tar.stderr)

        # 2. Install pilot via --from-local
        r_pil = subprocess.run(
            ["bash", self.fetch_bin, "pilot", "--from-local", str(src_tree)],
            env=self._env(), capture_output=True, text=True, timeout=15,
        )
        self.assertEqual(r_pil.returncode, 0, r_pil.stderr)
        pilot_dest = self.xdg_data / "obuntu/models/pilot"
        for fname in ("obuntu-actor-Q8_0.gguf", "obuntu-actor-mmproj-f16.gguf", "obuntu-s2-Q4_K_M.gguf", "export.json"):
            fp = pilot_dest / fname
            self.assertTrue(fp.is_file(), f"Missing {fp}")
            mode = stat.S_IMODE(fp.stat().st_mode)
            self.assertEqual(mode & (stat.S_IWGRP | stat.S_IWOTH), 0)

        # 3. `obuntu-model-fetch list` reports s1, speaker, turn, vision (screen), and pilot status + sizes
        r_list = subprocess.run(
            ["bash", self.fetch_bin, "list"],
            env=self._env(), capture_output=True, text=True, timeout=10,
        )
        self.assertEqual(r_list.returncode, 0, r_list.stderr)
        out = r_list.stdout
        for target in ("s1", "speaker", "turn", "vision (screen)", "pilot"):
            self.assertIn(target, out)
        self.assertIn(str(screen_dest), out)
        self.assertIn(str(pilot_dest), out)

        # 4. CLI `obuntu-computer pilot-model status --json` and `pilot-model command --port 8111`
        r_pm_st = subprocess.run(
            [sys.executable, self.comp_bin, "pilot-model", "status", "--json"],
            env=self._env(), capture_output=True, text=True, timeout=15,
        )
        self.assertEqual(r_pm_st.returncode, 0, r_pm_st.stderr)
        pm_json = json.loads(r_pm_st.stdout)
        self.assertTrue(pm_json["ready"])
        self.assertTrue(pm_json["actor_gguf"].endswith("obuntu-actor-Q8_0.gguf"))
        self.assertTrue(pm_json["mmproj_gguf"].endswith("obuntu-actor-mmproj-f16.gguf"))
        self.assertTrue(pm_json["s2_gguf"].endswith("obuntu-s2-Q4_K_M.gguf"))

        r_pm_cmd = subprocess.run(
            [sys.executable, self.comp_bin, "pilot-model", "command", "--port", "8111"],
            env=self._env(), capture_output=True, text=True, timeout=15,
        )
        self.assertEqual(r_pm_cmd.returncode, 0, r_pm_cmd.stderr)
        self.assertIn("--host 127.0.0.1", r_pm_cmd.stdout)
        self.assertIn("--port 8111", r_pm_cmd.stdout)
        self.assertIn("--mmproj", r_pm_cmd.stdout)
        self.assertNotIn("0.0.0.0", r_pm_cmd.stdout)

        # 5. CLI `obuntu-computer vision status --json`
        r_vis_st = subprocess.run(
            [sys.executable, self.comp_bin, "vision", "status", "--json"],
            env=self._env(), capture_output=True, text=True, timeout=15,
        )
        self.assertEqual(r_vis_st.returncode, 0, r_vis_st.stderr)
        vis_json = json.loads(r_vis_st.stdout)
        self.assertTrue(vis_json["detector"]["available"])
        self.assertTrue(vis_json["ocr"]["available"])

        # 6. `--remove` removes both cleanly
        r_rm_vis = subprocess.run(
            ["bash", self.fetch_bin, "vision", "--remove"],
            env=self._env(), capture_output=True, text=True, timeout=10,
        )
        self.assertEqual(r_rm_vis.returncode, 0, r_rm_vis.stderr)
        self.assertFalse(screen_dest.exists())

        r_rm_pil = subprocess.run(
            ["bash", self.fetch_bin, "pilot", "--remove"],
            env=self._env(), capture_output=True, text=True, timeout=10,
        )
        self.assertEqual(r_rm_pil.returncode, 0, r_rm_pil.stderr)
        self.assertFalse(pilot_dest.exists())

        # 7. CLI `obuntu-computer vision read IMAGE.png --json` when uninstalled gives clean JSON error
        dummy_img = self.base / "empty.png"
        dummy_img.write_bytes(b"\x89PNG\r\n\x1a\nfakepng")
        r_vis_rd = subprocess.run(
            [sys.executable, self.comp_bin, "vision", "read", str(dummy_img), "--json"],
            env=self._env(), capture_output=True, text=True, timeout=15,
        )
        self.assertEqual(r_vis_rd.returncode, 1)
        rd_json = json.loads(r_vis_rd.stdout)
        self.assertFalse(rd_json["ok"])
        self.assertTrue(rd_json["error"])

        # 8. `obuntu-model-fetch pilot --from-local` rejects directory with only mmproj (no actor weights)
        only_mm = self.base / "only-mmproj"
        only_mm.mkdir()
        (only_mm / "obuntu-actor-mmproj-f16.gguf").write_bytes(b"MMPROJ-ONLY")
        r_bad_pil = subprocess.run(
            ["bash", self.fetch_bin, "pilot", "--from-local", str(only_mm)],
            env=self._env(), capture_output=True, text=True, timeout=10,
        )
        self.assertNotEqual(r_bad_pil.returncode, 0)
        self.assertFalse(pilot_dest.exists())


class CatalogIntegrationTests(unittest.TestCase):
    def test_catalog_contains_obuntu_pilot_and_obuntu_vision(self) -> None:
        ids = {m["id"] for m in models.COMPUTER_MODEL_CATALOG}
        self.assertIn("obuntu-pilot", ids)
        self.assertIn("obuntu-vision", ids)

        pilot_entry = models.lookup_catalog_model("obuntu-pilot")
        self.assertIsNotNone(pilot_entry)
        assert pilot_entry is not None
        # The entry describes what `obuntu-model-fetch pilot` downloads: Actor Pro 4B, for GPUs of 6 GB and up.
        self.assertEqual(pilot_entry["license"], "MIT")
        self.assertIn("4B", pilot_entry["name"])
        self.assertEqual(models._fit_badge(pilot_entry, {"vram_gb": 8.0, "ram_gb": 32.0, "recommended_tier": "mid"}),
                         "RECOMMENDED")
        self.assertNotIn("RECOMMENDED", models._fit_badge(
            pilot_entry, {"vram_gb": 0.0, "ram_gb": 16.0, "recommended_tier": "light"}))
        self.assertTrue(pilot_entry["vision"])

        vision_entry = models.lookup_catalog_model("obuntu-vision")
        self.assertIsNotNone(vision_entry)
        assert vision_entry is not None
        self.assertLess(vision_entry["size_gb"] * 1024, 15.0)
        self.assertEqual(vision_entry["min_vram_gb"], 0.0)

        with (
            unittest.mock.patch.object(models.ap, "ollama_list_models", return_value=[]),
            unittest.mock.patch.object(
                models,
                "detect_local_hardware",
                return_value={"ram_gb": 16.0, "vram_gb": 0.0, "gpu_name": "CPU", "recommended_tier": "light"},
            ),
        ):
            rep = models.build_model_catalog_report({"mode": "local"})
        rep_ids = {m["id"] for m in rep["models"]}
        self.assertIn("obuntu-pilot", rep_ids)
        self.assertIn("obuntu-vision", rep_ids)


if __name__ == "__main__":
    unittest.main()
