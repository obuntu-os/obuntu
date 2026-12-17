"""Unit tests for the neutral website demo-screenshot VM harness (no VM started)."""
from __future__ import annotations

import os
import pathlib
import sys
import tempfile
import unittest
from unittest import mock

VM_DIR = pathlib.Path(__file__).resolve().parents[1]
sys.path.insert(0, str(VM_DIR))
sys.path.insert(0, str(VM_DIR / "guest"))

import site_demo_shots as guest  # noqa: E402
import site_shots as host  # noqa: E402


class SiteDemoShotsTests(unittest.TestCase):
    def test_refuses_without_disposable_vm_guard(self):
        with mock.patch.dict(os.environ, {}, clear=False):
            os.environ.pop("OBUNTU_DATAGEN_DISPOSABLE", None)
            self.assertIn("--disposable-vm", guest.refusal(False))
            self.assertIn("OBUNTU_DATAGEN_DISPOSABLE=1", guest.refusal(True))
        with mock.patch.dict(os.environ, {"OBUNTU_DATAGEN_DISPOSABLE": "1"}), \
             mock.patch.object(guest.G, "in_disposable_vm", return_value=False):
            self.assertIn("refusing", guest.refusal(True))
        with mock.patch.dict(os.environ, {"OBUNTU_DATAGEN_DISPOSABLE": "1"}), \
             mock.patch.object(guest.G, "in_disposable_vm", return_value=True):
            self.assertEqual(guest.refusal(True), "")

    def test_seed_neutral_demo_is_clean_and_leak_free(self):
        with tempfile.TemporaryDirectory() as td:
            home = pathlib.Path(td)
            info = guest.seed_neutral_demo(home)
            self.assertTrue((home / ".hidden").is_file())
            self.assertIn("datagen", (home / ".hidden").read_text())
            self.assertTrue((home / "projects" / "obuntu-demo" / "src" / "main.rs").is_file())
            inc = (home / ".local" / "share" / "obuntu" / "doctor" / "incidents.json").read_text()
            self.assertEqual(guest.check_text_neutral(inc), [])
            prompt = (home / ".config" / "obuntu" / "demo-prompt.sh").read_text()
            self.assertEqual(guest.check_text_neutral(prompt), [])
            self.assertEqual(guest.check_text_neutral("demo6966 on obuntu-datagen-vm"), ["demo6966", "obuntu-datagen-vm"])
            self.assertTrue(pathlib.Path(info["doctor_incidents"]).is_file())

    def test_convert_and_validate_rejects_blank_and_converts_real_image(self):
        from PIL import Image, ImageDraw

        with tempfile.TemporaryDirectory() as td:
            d = pathlib.Path(td)
            blank = d / "blank.png"
            Image.new("RGB", (1280, 720), (10, 10, 10)).save(blank)
            with self.assertRaises(ValueError):
                host.convert_and_validate_png(blank, d / "blank.webp")

            small = d / "small.png"
            Image.new("RGB", (200, 100), (20, 40, 80)).save(small)
            with self.assertRaises(ValueError):
                host.convert_and_validate_png(small, d / "small.webp")

            real = d / "panel.png"
            im = Image.new("RGB", (1280, 720), (12, 16, 24))
            draw = ImageDraw.Draw(im)
            draw.rectangle((100, 80, 900, 620), fill=(200, 245, 96))
            im.save(real)
            meta = host.convert_and_validate_png(real, d / "panel.webp")
            self.assertEqual((meta["width"], meta["height"]), (1280, 720))
            self.assertGreater(meta["bytes"], 100)
            self.assertTrue((d / "panel.webp").is_file())

    def test_host_dry_run_plan_uses_boot_and_mem_mb(self):
        plan = host.build_plan("site-shots-demo", ["phone", "doctor"], pathlib.Path("/tmp/out"), 4, 4096)
        self.assertEqual(plan["clone"], "site-shots-demo")
        self.assertIn("boot", plan["commands"][1])
        self.assertIn("--mem-mb", plan["commands"][1])
        self.assertIn("destroy", plan["commands"][2])


if __name__ == "__main__":
    unittest.main()
