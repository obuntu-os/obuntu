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
            self.assertTrue((home / "Projects" / "acme-api" / "Cargo.toml").is_file())
            self.assertTrue((home / "Projects" / "acme-api" / "README.md").is_file())
            self.assertTrue((home / "Projects" / "acme-api" / "src" / "main.rs").is_file())
            self.assertTrue((home / ".config" / "user-dirs.dirs").is_file())
            demo_term = pathlib.Path(info["demo_terminal"]).read_text()
            self.assertIn("alex@obuntu", demo_term)
            self.assertEqual(guest.check_text_neutral(demo_term), [])
            inc = (home / ".local" / "share" / "obuntu" / "doctor" / "incidents.json").read_text()
            self.assertEqual(guest.check_text_neutral(inc), [])
            prompt = (home / ".config" / "obuntu" / "demo-prompt.sh").read_text()
            self.assertEqual(guest.check_text_neutral(prompt), [])
            self.assertEqual(guest.check_text_neutral("demo6966 on obuntu-datagen-vm"), ["demo6966", "obuntu-datagen-vm"])
            self.assertTrue(pathlib.Path(info["doctor_incidents"]).is_file())
            self.assertIn("desktop", guest.SHOT_SPECS)
            self.assertEqual(guest.SHOT_SPECS["desktop"]["filename"], "obuntu-desktop.webp")
            self.assertEqual(guest.SHOT_SPECS["desktop"]["png_filename"], "obuntu-desktop.png")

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

    def test_run_capture_waits_for_session_syncs_overlay_and_always_destroys(self):
        import contextlib
        import json
        from PIL import Image, ImageDraw

        calls: list[str] = []

        @contextlib.contextmanager
        def fake_lock(_vdir):
            calls.append("lock")
            yield

        def fake_ssh(_vdir, _name, cmd, **kwargs):
            calls.append(f"ssh:{cmd[0]}")
            if cmd[0] == "env":
                out = json.dumps({
                    "results": [
                        {"name": "phone", "ok": True, "png": "/tmp/site-shots/out/phone.png", "filename": "obuntu-phone.webp", "title": "Phone"}
                    ]
                })
                return mock.Mock(returncode=0, stdout=out, stderr="")
            return mock.Mock(returncode=0, stdout="", stderr="")

        def fake_pull_tar(_vdir, _name, _guest_dir, dest):
            calls.append("pull_tar")
            im = Image.new("RGB", (1280, 720), (14, 18, 26))
            ImageDraw.Draw(im).rectangle((80, 60, 800, 540), fill=(180, 230, 90))
            im.save(pathlib.Path(dest) / "phone.png")

        with tempfile.TemporaryDirectory() as td:
            out_dir = pathlib.Path(td) / "out"
            with mock.patch.object(host.VM, "clone", side_effect=lambda *a, **k: calls.append("clone")), \
                 mock.patch.object(host.VM, "vm_lock", side_effect=fake_lock), \
                 mock.patch.object(host.VM, "boot", side_effect=lambda *a, **k: calls.append("boot")), \
                 mock.patch.object(host.VM, "wait_for_session", side_effect=lambda *a, **k: calls.append("wait_for_session")), \
                 mock.patch.object(host.VM, "sync_overlay", side_effect=lambda *a, **k: calls.append("sync_overlay")), \
                 mock.patch.object(host.VM, "ssh", side_effect=fake_ssh), \
                 mock.patch.object(host.VM, "push", side_effect=lambda *a, **k: calls.append("push")), \
                 mock.patch.object(host.VM, "pull_tar", side_effect=fake_pull_tar), \
                 mock.patch.object(host.VM, "destroy", side_effect=lambda *a, **k: calls.append("destroy")):
                res = host.run_capture("site-shots-demo", ["phone"], out_dir, 4, 4096, vm_dir=pathlib.Path(td))
            self.assertTrue(res["ok"])
            self.assertTrue((out_dir / "obuntu-phone.webp").is_file())
            self.assertEqual(
                calls,
                ["clone", "lock", "boot", "wait_for_session", "sync_overlay", "ssh:mkdir", "push", "ssh:env", "pull_tar", "destroy"],
            )

    def test_run_capture_copies_png_when_png_filename_present(self):
        import contextlib
        import json
        from PIL import Image, ImageDraw

        @contextlib.contextmanager
        def fake_lock(_vdir):
            yield

        def fake_ssh(_vdir, _name, cmd, **kwargs):
            if cmd[0] == "env":
                out = json.dumps({
                    "results": [
                        {
                            "name": "desktop",
                            "ok": True,
                            "png": "/tmp/site-shots/out/desktop.png",
                            "filename": "obuntu-desktop.webp",
                            "png_filename": "obuntu-desktop.png",
                            "title": "Obuntu desktop with Flea file manager and Ghostty terminal",
                            "file_manager": "flea",
                            "terminal": "ghostty",
                        }
                    ]
                })
                return mock.Mock(returncode=0, stdout=out, stderr="")
            return mock.Mock(returncode=0, stdout="", stderr="")

        def fake_pull_tar(_vdir, _name, _guest_dir, dest):
            im = Image.new("RGB", (1920, 1080), (11, 14, 20))
            ImageDraw.Draw(im).rectangle((64, 92, 952, 746), fill=(20, 26, 36))
            ImageDraw.Draw(im).rectangle((968, 212, 1872, 862), fill=(59, 109, 255))
            im.save(pathlib.Path(dest) / "desktop.png")

        with tempfile.TemporaryDirectory() as td:
            out_dir = pathlib.Path(td) / "out"
            with mock.patch.object(host.VM, "clone"), \
                 mock.patch.object(host.VM, "vm_lock", side_effect=fake_lock), \
                 mock.patch.object(host.VM, "boot"), \
                 mock.patch.object(host.VM, "wait_for_session"), \
                 mock.patch.object(host.VM, "sync_overlay"), \
                 mock.patch.object(host.VM, "ssh", side_effect=fake_ssh), \
                 mock.patch.object(host.VM, "push"), \
                 mock.patch.object(host.VM, "pull_tar", side_effect=fake_pull_tar), \
                 mock.patch.object(host.VM, "destroy"):
                res = host.run_capture("siteshots", ["desktop"], out_dir, 4, 4096, vm_dir=pathlib.Path(td))
            self.assertTrue(res["ok"])
            self.assertTrue((out_dir / "obuntu-desktop.webp").is_file())
            self.assertTrue((out_dir / "obuntu-desktop.png").is_file())
            self.assertEqual(res["converted"][0]["file_manager"], "flea")
            self.assertEqual(res["converted"][0]["terminal"], "ghostty")


if __name__ == "__main__":
    unittest.main()
