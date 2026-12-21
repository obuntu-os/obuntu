"""Tests for system/mic_level.py (Keep my microphone level steady). Fake /proc/asound,
/sys/class/sound and udev data; never touches real audio, amixer or WirePlumber."""
import json
import os
import pathlib
import struct
import sys
import tempfile
import unittest
from unittest import mock

TMP = pathlib.Path(tempfile.mkdtemp(prefix="mic-level-"))
os.environ["OBUNTU_ASOUND_ROOT"] = str(TMP / "asound")
os.environ["OBUNTU_SYS_SOUND_ROOT"] = str(TMP / "sys/class/sound")
os.environ["OBUNTU_UDEV_DATA"] = str(TMP / "udev")
os.environ["XDG_CONFIG_HOME"] = str(TMP / "config")
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent.parent))

from system import mic_level as ml  # noqa: E402


def card(n, cid, desc, bus, codecs=(), capture=True, id_path="", dev="116:%d"):
    a = TMP / "asound" / f"card{n}"
    a.mkdir(parents=True, exist_ok=True)
    (a / "id").write_text(cid + "\n")
    if capture:
        (a / "pcm0c").mkdir(exist_ok=True)
    (a / "pcm0p").mkdir(exist_ok=True)
    for i, c in enumerate(codecs):
        (a / f"codec#{i}").write_text(f"Codec: {c}\nAddress: {i}\n")
    with open(TMP / "asound" / "cards", "a") as f:
        f.write(f"{n:2d} [{cid:<15}]: X - {desc}\n                      {desc} at 0x1\n")
    s = TMP / "sys/class/sound" / f"card{n}"
    (s / "device").mkdir(parents=True, exist_ok=True)
    sub = TMP / "sys/bus" / bus
    sub.mkdir(parents=True, exist_ok=True)
    link = s / "device" / "subsystem"
    if not link.exists():
        link.symlink_to(sub)
    if id_path:
        major_minor = dev % (n * 32)
        (s / "dev").write_text(major_minor + "\n")
        (TMP / "udev").mkdir(exist_ok=True)
        (TMP / "udev" / f"c{major_minor}").write_text(f"E:ID_PATH={id_path}\nE:SOUND_INITIALIZED=1\n")


class MicLevel(unittest.TestCase):
    def setUp(self):
        import shutil
        for d in ("asound", "sys", "udev", "config"):
            shutil.rmtree(TMP / d, ignore_errors=True)
        (TMP / "asound").mkdir(parents=True)

    def laptop(self):
        card(0, "NVidia", "HDA NVidia", "pci", ["Nvidia GPU 9a HDMI/DP"], capture=False, id_path="pci-0000:01:00.1")
        card(1, "PCH", "HDA Intel PCH", "pci", ["Realtek ALC289", "Intel Alderlake HDMI"], id_path="pci-0000:00:1f.3")
        card(2, "Headset", "USB Headset", "usb", [], id_path="pci-0000:00:14.0-usb-0:2:1.0")

    def test_finds_builtin_mic_not_hdmi_or_usb(self):
        self.laptop()
        cards = ml.builtin_cards()
        self.assertEqual([c["card"] for c in cards], [1])
        c = cards[0]
        self.assertEqual(c["codec"], "Realtek ALC289")
        self.assertEqual(c["name"], "HDA Intel PCH")
        self.assertEqual(c["device_name"], "alsa_card.pci-0000_00_1f.3")   # WirePlumber's name
        self.assertEqual(c["gain_db"], 9.0)

    def test_codec_gains(self):
        self.assertEqual(ml.gain_for_codec("Realtek ALC257"), 9.0)
        self.assertEqual(ml.gain_for_codec("Conexant CX8070"), 6.0)
        self.assertEqual(ml.gain_for_codec("Something New"), ml.DEFAULT_GAIN_DB)

    def test_dropin_matches_only_that_card(self):
        self.laptop()
        txt = ml.render_dropin(ml.builtin_cards())
        self.assertIn('device.bus-path = "pci-0000:00:1f.3"', txt)
        self.assertIn('device.name = "alsa_card.pci-0000_00_1f.3"', txt)
        self.assertIn("api.alsa.soft-mixer = true", txt)
        self.assertNotIn("01:00.1", txt)
        self.assertNotIn("usb", txt.lower().split("monitor.alsa.rules")[1])
        self.assertEqual(txt.count("{"), txt.count("}"))

    def test_hardware_plan(self):
        c = {"card": 1, "gain_db": 9.0}
        steps = ml.plan_hardware(c, ["Master", "Headphone", "Speaker", "PCM", "Capture", "Internal Mic Boost",
                                     "Headset Mic Boost", "Auto-Mute Mode"])
        self.assertIn(["Capture", "9dB", "cap"], steps)
        self.assertIn(["Internal Mic Boost", "0"], steps)
        self.assertIn(["Headset Mic Boost", "0"], steps)
        self.assertIn(["Master", "100%"], steps)
        self.assertIn(["PCM", "100%"], steps)
        flat = [s[0] for s in steps]
        self.assertNotIn("Speaker", flat)            # output switches/levels left alone
        self.assertNotIn("Auto-Mute Mode", flat)

    def test_on_off_and_login_never_reenables(self):
        self.laptop()
        with mock.patch.object(ml, "restart_wireplumber") as rw, mock.patch.object(ml, "apply_hardware", return_value=[]):
            r = ml.turn_on()
            self.assertTrue(r["ok"] and r["enabled"])
            self.assertTrue(ml.dropin_path().is_file())
            self.assertEqual(rw.call_count, 1)
            ml.turn_on()                                       # unchanged drop-in: no restart
            self.assertEqual(rw.call_count, 1)
            r = ml.turn_off()
            self.assertFalse(r["enabled"])
            self.assertFalse(ml.dropin_path().exists())
            self.assertTrue(ml.off_marker().exists())
            r = ml.apply_login()
            self.assertFalse(r["enabled"])
            self.assertFalse(ml.dropin_path().exists())       # stays off
            ml.turn_on()
            self.assertFalse(ml.off_marker().exists())

    def test_default_on_at_login(self):
        self.laptop()
        with mock.patch.object(ml, "restart_wireplumber"), mock.patch.object(ml, "apply_hardware", return_value=["x"]):
            r = ml.apply_login()
        self.assertTrue(r["enabled"])
        self.assertTrue(ml.dropin_path().is_file())

    def test_no_builtin_mic(self):
        card(0, "Headset", "USB Headset", "usb", [], id_path="pci-0000:00:14.0-usb-0:2:1.0")
        self.assertEqual(ml.builtin_cards(), [])
        with mock.patch.object(ml, "restart_wireplumber") as rw:
            r = ml.apply_login()
        self.assertFalse(ml.dropin_path().exists())
        rw.assert_not_called()
        self.assertTrue(r["ok"])

    def test_analyse_and_verdict(self):
        quiet = struct.pack("<4h", 100, -100, 50, 0)
        s = ml.analyse(quiet)
        self.assertEqual(s["clipped"], 0)
        self.assertLess(s["peak_db"], -40)
        self.assertIn("quiet", ml.verdict(s))
        clip = struct.pack("<4h", 32767, -32768, 1000, 0)
        s = ml.analyse(clip)
        self.assertEqual(s["clipped"], 2)
        self.assertEqual(s["peak_db"], 0.0)
        self.assertIn("clipping", ml.verdict(s))
        good = struct.pack("<2h", 7000, -6000)
        self.assertIn("Good", ml.verdict(ml.analyse(good)))
        self.assertIn("No sound", ml.verdict(ml.analyse(b"")))

    def test_status_json(self):
        self.laptop()
        st = ml.status()
        json.dumps(st)
        self.assertTrue(st["available"] and st["enabled"])


if __name__ == "__main__":
    unittest.main()
