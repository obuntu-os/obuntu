"""gpustat: every vendor, never wakes a sleeping dGPU, decimal nvidia-smi values."""
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401
import os
import pathlib
import tempfile
import unittest
from unittest import mock

from system import gpustat


def card(root, n, vendor, pci, files):
    dev = root / "pci" / pci
    dev.mkdir(parents=True)
    (dev / "vendor").write_text(vendor + "\n")
    c = root / "drm" / f"card{n}"
    c.mkdir(parents=True)
    os.symlink(dev, c / "device")
    (root / "drm" / f"card{n}-eDP-1").mkdir()          # connector: must be skipped
    for rel, val in files.items():
        p = (dev if rel.startswith("dev/") else c) / rel.removeprefix("dev/")
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(str(val))
    return c


class GpuStat(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = pathlib.Path(self.tmp.name)
        self.p = [mock.patch.object(gpustat, "DRM", self.root / "drm"),
                  mock.patch.object(gpustat, "_pretty_name", lambda pci, v: v + "-gpu")]
        for x in self.p:
            x.start()

    def tearDown(self):
        for x in self.p:
            x.stop()
        self.tmp.cleanup()

    def test_intel_busy_from_rc6(self):
        c = card(self.root, 1, "0x8086", "0000:00:02.0",
                 {"gt/gt0/rc6_residency_ms": 1000, "gt_act_freq_mhz": 700, "gt_max_freq_mhz": 1600})
        s = gpustat.Sampler()
        t = [100.0]
        with mock.patch.object(gpustat.time, "monotonic", lambda: t[0]):
            first = s.read()
            self.assertIsNone(first[0]["util"])            # needs two samples
            t[0] = 101.0                                    # 1000 ms later, 250 ms idle -> 75 % busy
            (c / "gt/gt0/rc6_residency_ms").write_text("1250")
            g = s.read()[0]
        self.assertEqual((g["vendor"], g["kind"], g["util"], g["freq_mhz"], g["max_freq_mhz"]),
                         ("intel", "integrated", 75, 700, 1600))

    def test_intel_xe_idle_residency(self):
        card(self.root, 0, "0x8086", "0000:00:02.0", {"dev/tile0/gt0/gtidle/idle_residency_ms": 5})
        self.assertEqual(gpustat._intel_idle_ms(gpustat.cards()[0]), 5.0)

    def test_amd(self):
        card(self.root, 0, "0x1002", "0000:03:00.0",
             {"dev/gpu_busy_percent": 42, "dev/mem_info_vram_used": 2 * 2**30, "dev/mem_info_vram_total": 8 * 2**30,
              "dev/hwmon/hwmon3/temp1_input": 55000, "dev/power/runtime_status": "active"})
        g = gpustat.Sampler().read()[0]
        self.assertEqual((g["util"], g["mem_used_mb"], g["mem_total_mb"], g["temp_c"]), (42, 2048, 8192, 55))

    def test_nvidia_asleep_is_not_woken(self):
        card(self.root, 2, "0x10de", "0000:01:00.0", {"dev/power/runtime_status": "suspended"})
        with mock.patch.object(gpustat, "_nvidia_smi", side_effect=AssertionError("woke the dGPU")):
            g = gpustat.Sampler().read()[0]
        self.assertTrue(g["asleep"])
        self.assertIsNone(g["util"])

    def test_nvidia_decimal_temperature_and_order(self):
        card(self.root, 1, "0x8086", "0000:00:02.0", {"gt/gt0/rc6_residency_ms": 1})
        card(self.root, 2, "0x10de", "0000:01:00.0", {"dev/power/runtime_status": "active"})
        out = "00000000:01:00.0, NVIDIA RTX 2000 Ada Generation Laptop GPU, 100, 6539, 8188, 63.11\n"
        with mock.patch.object(gpustat.shutil, "which", return_value="/usr/bin/nvidia-smi"), \
             mock.patch.object(gpustat.subprocess, "run", return_value=mock.Mock(stdout=out)):
            gs = gpustat.Sampler().read()
        self.assertEqual([g["vendor"] for g in gs], ["nvidia", "intel"])   # discrete first
        n = gs[0]
        self.assertEqual((n["util"], n["mem_used_mb"], n["mem_total_mb"], n["temp_c"], n["name"]),
                         (100, 6539, 8188, 63, "RTX 2000 Ada Laptop GPU"))

    def test_no_gpus(self):
        (self.root / "drm").mkdir()
        self.assertEqual(gpustat.Sampler().read(), [])


if __name__ == "__main__":
    unittest.main()
