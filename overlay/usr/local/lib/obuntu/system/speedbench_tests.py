#!/usr/bin/env python3
import json
import os
import pathlib
import tempfile
import unittest
from unittest import mock

from system import speedbench as B


class FakeMachine(B.Machine):
    def __init__(self, files: dict[str, str], cmds: dict[str, tuple[int, str]] | None = None, env: dict[str, str] | None = None):
        super().__init__("/")
        self.files = files
        self.cmds = cmds or {}
        self.env_map = env or {"XDG_CURRENT_DESKTOP": "Hyprland"}
        self.stat_reads: dict[int, list[str]] = {}

    def read(self, p: str) -> str:
        if p.startswith("/proc/") and p.endswith("/stat"):
            pid = int(p.split("/")[2])
            seq = self.stat_reads.get(pid)
            if seq:
                return seq.pop(0) if len(seq) > 1 else seq[0]
        return self.files.get(p, "")

    def pids(self) -> list[int]:
        out = []
        for k in self.files:
            if k.startswith("/proc/") and k.endswith("/comm"):
                s = k.split("/")[2]
                if s.isdigit():
                    out.append(int(s))
        return sorted(out)

    def run(self, *cmd: str, timeout: float = 10) -> tuple[int, str]:
        return self.cmds.get(" ".join(cmd), (-1, ""))

    def env(self, key: str, default: str = "") -> str:
        return self.env_map.get(key, default)

    def which(self, name: str) -> str | None:
        return f"/usr/local/bin/{name}" if any(k.startswith(name) for k in self.cmds) else None

    def sleep(self, secs: float) -> None:
        pass


class SpeedBenchTests(unittest.TestCase):
    def setUp(self):
        self.m = FakeMachine(
            files={
                "/sys/class/dmi/id/sys_vendor": "Dell Inc.",
                "/sys/class/dmi/id/product_name": "Dell Precision 7680",
                "/proc/cpuinfo": "processor\t: 0\nmodel name\t: Intel(R) Core(TM) i7-13850HX\nprocessor\t: 1\n",
                "/proc/meminfo": "MemTotal:       65513984 kB\nMemAvailable:   45000000 kB\n",
                "/proc/swaps": "Filename\tType\tSize\tUsed\tPriority\n/dev/zram0\tpartition\t8388608\t102400\t100\n",
                "/proc/mounts": "/dev/nvme0n1p2 / ext4 rw,relatime 0 0\ntmpfs /tmp tmpfs rw 0 0\n",
                "/etc/os-release": 'PRETTY_NAME="Ubuntu 26.04.1 LTS"\n',
                "/etc/crypttab": "dm_crypt-0 UUID=abc none luks\n",
                "/proc/sys/kernel/osrelease": "7.0.0-10-generic",
                "/proc/100/comm": "Hyprland",
                "/proc/100/smaps_rollup": "Rss: 24576 kB\nPss: 15360 kB\n",
                "/proc/101/comm": "quickshell",
                "/proc/101/smaps_rollup": "Rss: 163840 kB\nPss: 102400 kB\n",
                "/proc/200/comm": "my-private-app",
                "/proc/200/smaps_rollup": "Rss: 500000 kB\nPss: 500000 kB\n",
            },
            cmds={
                "systemd-analyze time": (
                    0,
                    "Startup finished in 6.063s (firmware) + 3.400s (loader) + 4.710s (kernel) + 15.471s (initrd) + 14.850s (userspace) = 44.496s\n"
                    "graphical.target reached after 12.557s in userspace.\n",
                ),
                "obuntu-mem --json": (0, "{}"),
            },
        )
        self.m.stat_reads = {
            100: ["100 (Hyprland) S 1 1 1 0 -1 0 0 0 0 0 100 20 0 0 20 0", "100 (Hyprland) S 1 1 1 0 -1 0 0 0 0 0 102 21 0 0 20 0"],
            101: ["101 (quickshell) S 1 1 1 0 -1 0 0 0 0 0 50 10 0 0 20 0", "101 (quickshell) S 1 1 1 0 -1 0 0 0 0 0 51 11 0 0 20 0"],
        }

    def test_parse_boot_and_durations(self):
        self.assertEqual(B.parse_duration_s("1min 2.345s"), 62.34)
        self.assertEqual(B.parse_duration_s("842ms"), 0.84)
        b = B.parse_boot(self.m.cmds["systemd-analyze time"][1], encrypted=True)
        self.assertEqual(b["kernel_s"], 4.71)
        self.assertEqual(b["graphical_userspace_s"], 12.56)
        self.assertEqual(b["kernel_to_desktop_s"], 17.27)
        self.assertTrue(b["disk_encrypted"])

    def test_desktop_memory_allowlist_and_privacy(self):
        d = B.measure_desktop(self.m, cpu_window=0.0)
        self.assertEqual(d["desktop_processes"], 2)
        self.assertAlmostEqual(d["desktop_pss_mb"], 115.0, places=1)
        self.assertIn("Hyprland", d["components_mb"])
        self.assertIn("quickshell", d["components_mb"])
        self.assertNotIn("my-private-app", d["components_mb"])
        self.assertEqual(d["zram_used_mb"], 100)

    def test_clean_strips_identifiers(self):
        s = B.clean("Vendor 01:23:45:67:89:ab 10.0.0.5 user@example.com ABC123456789 (R) Inc.")
        self.assertEqual(s, "Vendor")

    def test_run_bench_end_to_end_and_cleanup(self):
        with tempfile.TemporaryDirectory() as tmp:
            r = B.run_bench(self.m, work_dir=pathlib.Path(tmp), cpu_window=0.0, file_count=100, disk_mb=2, sha_mb=2, zlib_mb=1)
            self.assertEqual(r["schema"], 1)
            self.assertEqual(r["machine"]["maker"], "Dell")
            self.assertEqual(r["machine"]["model"], "Precision 7680")
            self.assertEqual(r["results"]["files"]["file_count"], 100)
            self.assertGreater(r["results"]["disk"]["write_sync_mbs"], 0)
            self.assertGreater(r["results"]["cpu_ref"]["sha256_mbs"], 0)
            self.assertIn("obuntu_mem_ms", r["results"]["tools"])
            # All temporary files must be deleted after benchmark finishes.
            self.assertEqual(list(pathlib.Path(tmp).iterdir()), [])
            txt = B.format_text(r)
            self.assertIn("Dell Precision 7680", txt)
            self.assertNotIn("my-private-app", txt)

    def test_window_save_and_share_confirmation(self):
        with tempfile.TemporaryDirectory() as tmp:
            r = B.run_bench(self.m, work_dir=pathlib.Path(tmp), cpu_window=0.0, file_count=50, disk_mb=1, sha_mb=1, zlib_mb=1)
            forms, opened = [], []

            def fake_form(spec):
                forms.append(spec)
                return answers[len(forms) - 1]

            answers = [{"ok": True, "button": "share"}, {"ok": False}]
            with mock.patch.object(B, "form", fake_form), mock.patch.object(B.subprocess, "Popen", lambda a, **k: opened.append(a)):
                B.window(r)
                self.assertEqual(opened, [])
                self.assertIn("Dell Precision 7680", forms[1]["fields"][0]["value"])
                forms.clear()
                answers = [{"ok": True, "button": "share"}, {"ok": True}]
                B.window(r)
            self.assertEqual(opened[0][0], "xdg-open")
            self.assertIn("template=benchmark.yml", opened[0][1])
            state_dir = pathlib.Path(os.environ.get("XDG_STATE_HOME") or pathlib.Path.home() / ".local/state")
            saved = json.loads((state_dir / "obuntu/speed-bench.json").read_text())
            self.assertEqual(saved["machine"]["model"], "Precision 7680")


if __name__ == "__main__":
    unittest.main()
