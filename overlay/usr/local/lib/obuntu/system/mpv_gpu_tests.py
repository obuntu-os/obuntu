"""Tests for system/mpv_gpu.py: the managed mpv block that keeps hybrid-GPU laptops from showing green video."""
import pathlib as _pl  # noqa: E402
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401  sandbox HOME / XDG dirs

import os
import pathlib
import shutil
import tempfile
import unittest
from unittest import mock

from system import mpv_gpu


class MpvGpu(unittest.TestCase):
    def setUp(self):
        d = pathlib.Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, d, True)
        p = mock.patch.dict(os.environ, {"XDG_CONFIG_HOME": str(d / "cfg"), "XDG_STATE_HOME": str(d / "state")})
        p.start()
        self.addCleanup(p.stop)
        self.conf = d / "cfg" / "mpv" / "mpv.conf"

    def test_hybrid_gets_the_block_once(self):
        self.assertEqual(mpv_gpu.apply(True), "add")
        text = self.conf.read_text()
        self.assertIn("gpu-api=opengl", text)
        self.assertEqual(mpv_gpu.apply(True), "keep")
        self.assertEqual(self.conf.read_text(), text, "idempotent")

    def test_single_gpu_gets_nothing(self):
        self.assertEqual(mpv_gpu.apply(False), "none")
        self.assertFalse(self.conf.exists())

    def test_existing_settings_are_kept(self):
        self.conf.parent.mkdir(parents=True)
        self.conf.write_text("volume=80\nsub-auto=fuzzy")
        mpv_gpu.apply(True)
        text = self.conf.read_text()
        self.assertTrue(text.startswith("volume=80\nsub-auto=fuzzy\n"))
        self.assertIn("gpu-api=opengl", text)
        self.assertEqual(mpv_gpu.apply(False), "remove", "no longer hybrid (e.g. dGPU removed): the block goes")
        self.assertEqual(self.conf.read_text(), "volume=80\nsub-auto=fuzzy\n")

    def test_own_renderer_choice_is_respected(self):
        self.conf.parent.mkdir(parents=True)
        self.conf.write_text("vulkan-device=NVIDIA RTX\n")
        self.assertEqual(mpv_gpu.apply(True), "user")
        self.assertEqual(self.conf.read_text(), "vulkan-device=NVIDIA RTX\n")
        # set after Obuntu wrote its block: Obuntu takes its block away instead of fighting them
        self.conf.write_text("hwdec=auto\n")
        mpv_gpu.apply(True)
        self.conf.write_text(self.conf.read_text() + "gpu-api=vulkan\n")
        self.assertEqual(mpv_gpu.apply(True), "remove")
        self.assertNotIn("opengl", self.conf.read_text())
        self.assertIn("gpu-api=vulkan", self.conf.read_text())

    def test_removing_the_block_opts_out_for_good(self):
        mpv_gpu.apply(True)
        text, _ = mpv_gpu._strip_block(self.conf.read_text())
        self.conf.write_text(text)
        self.assertEqual(mpv_gpu.apply(True), "opted-out")
        self.assertNotIn("gpu-api", self.conf.read_text())

    def test_only_the_block_is_removed_when_it_was_alone(self):
        mpv_gpu.apply(True)
        self.assertEqual(mpv_gpu.apply(False), "remove")
        self.assertFalse(self.conf.exists())


if __name__ == "__main__":
    unittest.main()
