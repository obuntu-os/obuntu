#!/usr/bin/env python3
"""Offline tests for the hardware check: made-up computers in a temporary folder, no real devices."""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import json
import os
import pathlib
import sys
import tempfile
import unittest
from unittest import mock

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
from system import hwcheck as H  # noqa: E402

LSPCI = """Slot:\t0000:00:02.0
Class:\tVGA compatible controller [0300]
Vendor:\tIntel Corporation [8086]
Device:\tUHD Graphics [a788]
Driver:\ti915

Slot:\t0000:00:14.3
Class:\tNetwork controller [0280]
Vendor:\tIntel Corporation [8086]
Device:\tCNVi WiFi [7a70]
{wifi}
Slot:\t0000:00:1f.3
Class:\tAudio device [0403]
Vendor:\tIntel Corporation [8086]
Device:\tHD Audio [7a50]
Driver:\tsnd_hda_intel

Slot:\t0000:00:0a.0
Class:\tSignal processing controller [1180]
Vendor:\tIntel Corporation [8086]
Device:\tTelemetry [a77d]
"""


class Fake(H.Machine):
    def __init__(self, root, out=None):
        super().__init__(root)
        self.out = out or {}

    def run(self, *cmd, timeout=8):
        return next((v for k, v in self.out.items() if " ".join(cmd).startswith(k)), "")

    def put(self, path, text="", driver=None):
        f = self.path(path)
        f.parent.mkdir(parents=True, exist_ok=True)
        f.write_text(text)
        if driver:
            (self.root / "drivers" / driver).mkdir(parents=True, exist_ok=True)
            link = f.parent / "driver"
            link.exists() or link.symlink_to(self.root / "drivers" / driver)
        return self


class HardwareCheck(unittest.TestCase):
    def setUp(self):
        t = tempfile.TemporaryDirectory()
        self.addCleanup(t.cleanup)
        self.m = Fake(t.name, {"lspci": LSPCI.format(wifi="Driver:\tiwlwifi\n"), "vainfo": "VAProfileH264Main : VAEntrypointVLD\nVAProfileAV1Profile0 : VAEntrypointVLD\nVAProfileHEVCMain : VAEntrypointEncSlice\n"})
        self.m.put("/sys/class/dmi/id/sys_vendor", "LENOVO").put("/sys/class/dmi/id/product_name", "21ABCDEF").put("/sys/class/dmi/id/product_version", "ThinkPad X1 Gen 9").put("/sys/class/dmi/id/product_serial", "PF3SECRET").put("/sys/class/dmi/id/chassis_type", "10")
        self.m.put("/sys/class/drm/card1/dev").put("/sys/class/drm/card1-eDP-1/status", "connected").put("/sys/class/backlight/intel/x")
        self.m.put("/proc/cpuinfo", "model name\t: 13th Gen Intel(R) Core(TM) i7-1370P CPU @ 1.9GHz\n").put("/proc/meminfo", "MemTotal:  32600000 kB\n").put("/etc/os-release", 'PRETTY_NAME="Ubuntu 26.04.1 LTS"\n')

    def parts(self):
        return H.check(self.m)["parts"]

    def test_name_and_parts(self):
        r = H.check(self.m)
        self.assertEqual((r["maker"], r["model"], r["kind"], r["memory_gb"]), ("LENOVO", "ThinkPad X1 Gen 9", "laptop", 32))
        self.assertEqual(r["processor"], "Intel Core i7-1370P")
        self.assertEqual(r["parts"]["graphics"]["status"], "works")
        self.assertEqual(r["parts"]["video"]["note"], "H.264, AV1")            # encoding alone is not playback
        self.assertEqual(r["parts"]["touchscreen"]["status"], "absent")
        self.assertNotIn("other", r["parts"], "a telemetry function without driver is normal")

    def test_nothing_that_identifies_one_computer(self):
        self.m.put("/sys/class/net/wlan0/wireless/x").put("/sys/class/net/wlan0/operstate", "up").put("/sys/class/net/wlan0/address", "aa:bb:cc:dd:ee:ff").put("/etc/hostname", "my-secret-host")
        self.m.out["nmcli"] = "80"
        self.m.out["fwupdmgr"] = json.dumps({"Devices": [{"Name": "UEFI", "Serial": "SER123", "DeviceId": "abc", "Flags": ["updatable", "supported"]}]})
        with mock.patch.object(os, "uname", return_value=mock.Mock(release="7.0.0-48-generic")):
            t = json.dumps(H.check(self.m)) + H.text(H.check(self.m)) + H.share_url(H.check(self.m))
        for bad in ("PF3SECRET", "aa:bb", "aa%3A", "my-secret-host", "SER123", "21ABCDEF"):
            self.assertNotIn(bad, t)
        self.assertEqual(H.clean("Foo aa:bb:cc:dd:ee:ff 10.0.0.1 me@x.org <b>"), "Foo b")
        self.assertEqual(H.clean("CKFLF10U042420003450 Integrated Webcam RTX2000 AD107GLM"), "Integrated Webcam RTX2000 AD107GLM")

    def test_wifi(self):
        self.m.out["lspci"] = LSPCI.format(wifi="")
        p = self.parts()["wifi"]
        self.assertEqual((p["status"], p["note"]), ("no", "No driver"))
        self.m.out["lspci"] = LSPCI.format(wifi="Driver:\tiwlwifi\n")
        self.assertIn("doesn't start", self.parts()["wifi"]["note"])
        self.m.put("/sys/class/net/wlan0/wireless/x").put("/sys/class/net/wlan0/operstate", "down")
        self.assertEqual(self.parts()["wifi"]["status"], "untested")
        self.m.out["nmcli"] = "70\n"
        self.assertEqual(self.parts()["wifi"]["status"], "works")

    def test_graphics_without_driver(self):
        self.m.out["eglinfo"] = "OpenGL renderer: llvmpipe"
        self.assertEqual(self.parts()["graphics"]["status"], "partly")
        self.m.out["lspci"] = LSPCI.format(wifi="").replace("Driver:\ti915\n", "")
        self.assertEqual(self.parts()["graphics"]["status"], "no")

    def test_camera_off_is_not_broken(self):
        self.m.put("/sys/bus/usb/devices/1-3/bDeviceClass", "ef").put("/sys/bus/usb/devices/1-3/product", "Integrated_Webcam").put("/sys/bus/usb/devices/1-3/manufacturer", "CKFLF10U042420003450").put("/sys/bus/usb/devices/1-3/serial", "200901010001").put("/sys/bus/usb/devices/1-3/1-3:1.0/bInterfaceClass", "0e")
        p = self.parts()["camera"]
        self.assertEqual((p["status"], p["chip"]), ("no", "Integrated Webcam"))
        self.m.out["obuntu-privacy camera status"] = "off\n"
        p = self.parts()["camera"]
        self.assertEqual(p["status"], "untested"); self.assertIn("Switched off", p["note"])

    def test_usb_part_without_driver(self):
        self.m.put("/sys/bus/usb/devices/1-5/bDeviceClass", "ff").put("/sys/bus/usb/devices/1-5/product", "Reader").put("/sys/bus/usb/devices/1-5/1-5:1.0/bInterfaceClass", "ff")
        self.assertIn("Reader", self.parts()["other"]["note"])
        self.m.out["busctl"] = 'ao 1 "/net/reactivated/Fprint/Device/0"'
        self.assertNotIn("other", self.parts())
        self.assertEqual(self.parts()["fingerprint"]["status"], "untested")

    def test_unknown_maker(self):
        self.m.put("/sys/class/dmi/id/sys_vendor", "System manufacturer").put("/sys/class/dmi/id/product_name", "System Product Name").put("/sys/class/dmi/id/board_vendor", "ASUSTeK COMPUTER INC.").put("/sys/class/dmi/id/board_name", "PRIME B550").put("/sys/class/dmi/id/chassis_type", "3")
        r = H.check(self.m)
        self.assertEqual((r["model"], r["kind"]), ("PRIME B550", "desktop"))
        self.assertEqual(r["parts"]["brightness"]["status"], "absent")

    def test_window_asks_only_what_is_there_and_shares_only_on_yes(self):
        self.m.out["pactl list short sinks"] = "1 speakers\n"
        r, forms, opened = H.check(self.m), [], []

        def form(spec):
            forms.append(spec)
            return answers[len(forms) - 1]
        answers = [{"ok": True, "button": "share", "values": {"speakers": "works", "sleep": "junk"}}, {"ok": False}]
        with mock.patch.object(H, "form", form), mock.patch.object(H.subprocess, "Popen", lambda a, **k: opened.append(a)):
            H.window(r)
            self.assertEqual([f["id"] for f in forms[0]["fields"]], ["found", "speakers", "external_screen"])
            self.assertNotIn("camera", [f["id"] for f in forms[0]["fields"]])
            self.assertEqual(opened, [], "not shared without a yes")
            self.assertIn("LENOVO ThinkPad", forms[1]["fields"][0]["value"], "the whole report is shown first")
            forms.clear(); answers = [{"ok": True, "button": "share", "values": {"speakers": "works"}}, {"ok": True}]
            H.window(r)
        self.assertEqual(opened[0][0], "xdg-open"); self.assertTrue(opened[0][1].startswith("https://github.com/obuntu-os/obuntu/issues/new?template=hardware.yml&"))
        state_dir = pathlib.Path(os.environ.get("XDG_STATE_HOME") or pathlib.Path.home() / ".local/state")
        saved = json.loads((state_dir / "obuntu/hardware-check.json").read_text())
        self.assertEqual(saved["parts"]["speakers"], {**r["parts"]["speakers"], "status": "works", "by": "person"})


if __name__ == "__main__":
    unittest.main()
