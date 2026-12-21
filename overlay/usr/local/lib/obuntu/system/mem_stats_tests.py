"""Unit tests for system.mem_stats, obuntu-mem, obuntu-llm memory, and perf_snapshot."""
from __future__ import annotations

import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402

_sys.path.insert(
    0,
    str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())),
)
import obuntu_testenv  # noqa: E402,F401

import json
import os
import pathlib
import subprocess
import tempfile
import unittest

from system import mem_stats, perf_snapshot

BIN = pathlib.Path(__file__).resolve().parents[2].parent / "bin"


def _mk_proc(
    proc_root: pathlib.Path,
    pid: int,
    comm: str,
    rss_anon_kib: int,
    cgroup: str,
    cmdline: list[str] | None = None,
) -> None:
    d = proc_root / str(pid)
    d.mkdir(parents=True, exist_ok=True)
    (d / "status").write_text(
        f"Name:\t{comm}\nState:\tS (sleeping)\nVmRSS:\t{rss_anon_kib + 1024} kB\nRssAnon:\t{rss_anon_kib} kB\n"
    )
    (d / "cgroup").write_text(f"0::{cgroup}\n")
    if cmdline is not None:
        (d / "cmdline").write_bytes(b"\0".join(a.encode() for a in cmdline) + b"\0")


def _mk_drm_card(
    sys_root: pathlib.Path,
    num: int,
    vendor_id: str,
    pci: str,
    *,
    driver: str = "",
    runtime_status: str = "active",
    dev_files: dict[str, str | int] | None = None,
) -> pathlib.Path:
    pci_dev = sys_root / "bus" / "pci" / "devices" / pci
    pci_dev.mkdir(parents=True, exist_ok=True)
    (pci_dev / "vendor").write_text(vendor_id + "\n")
    (pci_dev / "device").write_text("0x0001\n")
    (pci_dev / "uevent").write_text(f"PCI_SLOT_NAME={pci}\n")
    (pci_dev / "power").mkdir(parents=True, exist_ok=True)
    (pci_dev / "power" / "runtime_status").write_text(runtime_status + "\n")
    if driver:
        drv_dir = sys_root / "bus" / "pci" / "drivers" / driver
        drv_dir.mkdir(parents=True, exist_ok=True)
        os.symlink(drv_dir, pci_dev / "driver")
    for rel, val in (dev_files or {}).items():
        p = pci_dev / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(str(val) + "\n")

    card = sys_root / "class" / "drm" / f"card{num}"
    card.mkdir(parents=True, exist_ok=True)
    os.symlink(pci_dev, card / "device")
    # Also create a connector directory that must be skipped
    (sys_root / "class" / "drm" / f"card{num}-eDP-1").mkdir(parents=True, exist_ok=True)
    return card


class MemStatsTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = pathlib.Path(self.tmp.name)
        self.proc = self.root / "proc"
        self.sys = self.root / "sys"
        self.state = self.root / "state"
        self.proc.mkdir()
        self.sys.mkdir()
        self.state.mkdir()

    def tearDown(self):
        self.tmp.cleanup()

    def _write_meminfo(self, fields: dict[str, int], watermark: int | None = 125) -> None:
        lines = [f"{k}: {v} kB" for k, v in fields.items()]
        (self.proc / "meminfo").write_text("\n".join(lines) + "\n")
        if watermark is not None:
            wm = self.proc / "sys" / "vm" / "watermark_scale_factor"
            wm.parent.mkdir(parents=True, exist_ok=True)
            wm.write_text(f"{watermark}\n")

    def test_watermark_reserve_and_gpu_reclaim_math(self):
        gib = 1048576
        self._write_meminfo(
            {
                "MemTotal": 64 * gib,
                "MemFree": 6 * gib,
                "MemAvailable": 36 * gib,
                "Active(file)": 20 * gib,
                "Inactive(file)": 10 * gib,
                "KReclaimable": 4 * gib,
                "SReclaimable": 3 * gib,
                "SUnreclaim": 1 * gib,
                "Shmem": 2 * gib,
                "VmallocUsed": 512 * 1024,
                "GPUActive": 2 * gib,
                "GPUReclaim": 3 * gib,
                "SwapTotal": 16 * gib,
                "SwapFree": 14 * gib,
            },
            watermark=125,
        )
        data = mem_stats.collect(
            proc_root=self.proc,
            sys_root=self.sys,
            state_dir=self.state,
            gpu_probe_fn=lambda: ([], {}),
            models_probe_fn=lambda: [],
        )
        m = data["memory"]
        # kernel_reserve = 6 + 30 + 4 - 36 = 4 GiB
        self.assertEqual(m["kernel_reserve_kib"], 4 * gib)
        self.assertEqual(m["watermark_scale_factor"], 125)
        # ram_avail = MemAvailable (36) + GPUReclaim (3) = 39 GiB
        self.assertEqual(m["ram_avail_kib"], 39 * gib)
        # reclaimable_and_free = 39 + 4 = 43 GiB
        self.assertEqual(m["reclaimable_and_free_kib"], 43 * gib)
        # real_used = 64 - 43 = 21 GiB (much lower than classic 64 - 36 = 28 GiB!)
        self.assertEqual(m["real_used_kib"], 21 * gib)
        self.assertEqual(m["classic_used_kib"], 28 * gib)
        # GPU active bucket present
        self.assertEqual(data["buckets"]["gpu_active"]["kib"], 2 * gib)
        # Kernel residual = 21 - 2 (gpu_active) = 19 GiB; breakdown matches
        kb = m["kernel_breakdown"]
        self.assertEqual(kb["total_kib"], 19 * gib)
        self.assertEqual(kb["slab_kib"], 1 * gib)
        self.assertEqual(kb["shmem_kib"], 2 * gib)
        self.assertEqual(kb["vmalloc_kib"], 512 * 1024)
        self.assertEqual(kb["other_kib"], 19 * gib - 1 * gib - 2 * gib - 512 * 1024)

        report = mem_stats.format_report(data)
        self.assertIn("Kernel reserve", report)
        self.assertIn("scale 125", report)
        self.assertIn("GPU reclaimable", report)
        self.assertIn("GPU active", report)

    def test_unified_intel_and_amd_gpu_cap_vs_ram_limit(self):
        gib = 1048576
        # Case 1: Intel iGPU with TTM pages_limit = 6 GiB (1572864 4K pages), RAM avail = 20 GiB -> GPU free limited by cap (6 - 1 active = 5 GiB)
        self._write_meminfo(
            {
                "MemTotal": 32 * gib,
                "MemFree": 4 * gib,
                "MemAvailable": 20 * gib,
                "Active(file)": 10 * gib,
                "Inactive(file)": 6 * gib,
                "SReclaimable": 1 * gib,
                "GPUActive": 1 * gib,
            }
        )
        _mk_drm_card(self.sys, 0, "0x8086", "0000:00:02.0", driver="i915")
        ttm = self.sys / "module" / "ttm" / "parameters" / "pages_limit"
        ttm.parent.mkdir(parents=True, exist_ok=True)
        ttm.write_text(str((6 * gib) // 4) + "\n")

        data = mem_stats.collect(
            proc_root=self.proc,
            sys_root=self.sys,
            state_dir=self.state,
            models_probe_fn=lambda: [],
        )
        hr = data["model_headroom"]
        self.assertEqual(hr["mode"], "unified")
        self.assertEqual(hr["gpu_total_kib"], 6 * gib)
        self.assertEqual(hr["gpu_free_kib"], 5 * gib)  # cap (6) - gpu_active (1) < ram_avail (20)
        self.assertEqual(hr["hybrid_avail_kib"], 20 * gib)

        # Case 2: AMD unified APU where cap (18 GiB) > ram_avail (10 GiB) -> GPU free limited by ram_avail (10 GiB)
        sys_amd = self.root / "sys_amd"
        sys_amd.mkdir()
        self._write_meminfo(
            {
                "MemTotal": 32 * gib,
                "MemFree": 2 * gib,
                "MemAvailable": 10 * gib,
                "Active(file)": 5 * gib,
                "Inactive(file)": 3 * gib,
                "KReclaimable": 1 * gib,
            }
        )
        _mk_drm_card(
            sys_amd,
            0,
            "0x1002",
            "0000:c4:00.0",
            driver="amdgpu",
            dev_files={
                "mem_info_vram_total": 2 * 1024**3,  # 2 GiB carveout
                "mem_info_vram_used": 256 * 1024**2,
                "mem_info_gtt_total": 16 * 1024**3,  # 16 GiB GTT -> 18 GiB unified cap
                "mem_info_gtt_used": 256 * 1024**2,
            },
        )
        data_amd = mem_stats.collect(
            proc_root=self.proc,
            sys_root=sys_amd,
            state_dir=self.state,
            models_probe_fn=lambda: [],
        )
        hr_amd = data_amd["model_headroom"]
        self.assertEqual(hr_amd["mode"], "unified")
        self.assertEqual(hr_amd["gpu_total_kib"], 18 * gib)
        self.assertEqual(hr_amd["gpu_free_kib"], 10 * gib)  # capped by ram_avail!

    def test_nvidia_d3cold_suspended_never_calls_nvidia_smi(self):
        gib = 1048576
        self._write_meminfo(
            {
                "MemTotal": 64 * gib,
                "MemFree": 10 * gib,
                "MemAvailable": 48 * gib,
                "Active(file)": 20 * gib,
                "Inactive(file)": 18 * gib,
                "KReclaimable": 2 * gib,
            }
        )
        _mk_drm_card(
            self.sys,
            0,
            "0x10de",
            "0000:01:00.0",
            driver="nvidia",
            runtime_status="suspended",
        )
        (self.state / "gpu-caps.json").write_text(
            json.dumps({"name": "NVIDIA RTX 3500 Ada Generation Laptop GPU", "vram_total_mib": 12288})
        )

        called = []

        def fake_smi():
            called.append(True)
            return (
                {
                    "0000:01:00.0": {
                        "name": "NVIDIA RTX 3500 Ada Generation Laptop GPU",
                        "vram_total_kib": 12 * gib,
                        "vram_used_kib": 1 * gib,
                        "vram_free_kib": 11 * gib,
                    }
                },
                {},
            )

        # wake_gpu=False -> MUST NOT call nvidia-smi
        data_asleep = mem_stats.collect(
            proc_root=self.proc,
            sys_root=self.sys,
            state_dir=self.state,
            wake_gpu=False,
            nvidia_smi_fn=fake_smi,
            models_probe_fn=lambda: [],
        )
        self.assertEqual(called, [])
        hr = data_asleep["model_headroom"]
        self.assertEqual(hr["mode"], "discrete")
        self.assertTrue(hr["gpu_asleep"])
        self.assertEqual(hr["gpu_total_kib"], 12 * gib)
        self.assertEqual(hr["gpu_free_kib"], 12 * gib)
        self.assertEqual(hr["gpu_name"], "RTX 3500 Ada")
        # Hybrid = 12 VRAM + (48 RAM - 2 OS margin) = 58 GiB
        self.assertEqual(hr["hybrid_avail_kib"], 58 * gib)

        # wake_gpu=True -> MAY call nvidia-smi
        data_woken = mem_stats.collect(
            proc_root=self.proc,
            sys_root=self.sys,
            state_dir=self.state,
            wake_gpu=True,
            nvidia_smi_fn=fake_smi,
            models_probe_fn=lambda: [],
        )
        self.assertEqual(len(called), 1)
        self.assertFalse(data_woken["model_headroom"]["gpu_asleep"])
        self.assertEqual(data_woken["model_headroom"]["gpu_free_kib"], 11 * gib)

    def test_nvidia_awake_matches_compute_apps_vram_to_models(self):
        gib = 1048576
        self._write_meminfo(
            {
                "MemTotal": 64 * gib,
                "MemFree": 10 * gib,
                "MemAvailable": 44 * gib,
                "Active(file)": 20 * gib,
                "Inactive(file)": 14 * gib,
                "KReclaimable": 2 * gib,
            }
        )
        _mk_drm_card(
            self.sys,
            0,
            "0x10de",
            "0000:01:00.0",
            driver="nvidia",
            runtime_status="active",
        )
        _mk_proc(
            self.proc,
            4200,
            "llama-server",
            2 * gib,
            "/user.slice/user-1000.slice/app-models.slice/llama.service",
            cmdline=["/usr/local/bin/llama-server", "-m", "/models/Qwen3-30B-A3B-Q4_K_M.gguf", "--port", "8080"],
        )

        def fake_smi():
            return (
                {
                    "0000:01:00.0": {
                        "name": "NVIDIA RTX 3500 Ada",
                        "vram_total_kib": 12 * gib,
                        "vram_used_kib": 8 * gib,
                        "vram_free_kib": 4 * gib,
                    }
                },
                {4200: {"pid": 4200, "process_name": "/usr/local/bin/llama-server", "vram_kib": 8 * gib}},
            )

        data = mem_stats.collect(
            proc_root=self.proc,
            sys_root=self.sys,
            state_dir=self.state,
            nvidia_smi_fn=fake_smi,
            models_probe_fn=lambda: [],
        )
        self.assertEqual(len(data["running_models"]), 1)
        rm = data["running_models"][0]
        self.assertEqual(rm["name"], "Qwen3-30B-A3B-Q4_K_M")
        self.assertEqual(rm["engine"], "llama.cpp")
        self.assertEqual(rm["ram_kib"], 2 * gib)
        self.assertEqual(rm["vram_kib"], 8 * gib)
        self.assertEqual(data["model_headroom"]["running_count"], 1)
        self.assertEqual(data["model_headroom"]["running_label"], "Qwen3-30B-A3B-Q4_K_M")

    def test_smart_obuntu_cgroup_classification(self):
        gib = 1048576
        mib = 1024
        self._write_meminfo(
            {
                "MemTotal": 32 * gib,
                "MemFree": 4 * gib,
                "MemAvailable": 16 * gib,
                "Active(file)": 8 * gib,
                "Inactive(file)": 4 * gib,
                "KReclaimable": 1 * gib,
            }
        )
        # VMs & Heavy
        _mk_proc(
            self.proc,
            101,
            "qemu-system-x86",
            4096 * mib,
            "/user.slice/user-1000.slice/user@1000.service/obuntu-heavy.slice/vm.scope",
        )
        # AI Models (via comm + --alias)
        _mk_proc(
            self.proc,
            102,
            "llama-server",
            1500 * mib,
            "/user.slice/user-1000.slice/session-3.scope",
            cmdline=["llama-server", "--alias", "qwen3-coder", "-m", "/tmp/x.gguf"],
        )
        # Apps in session-3.scope (MUST be classified as apps, NOT shell!)
        _mk_proc(
            self.proc,
            201,
            "zen",
            1200 * mib,
            "/user.slice/user-1000.slice/session-3.scope",
            cmdline=["/opt/zen/zen"],
        )
        _mk_proc(
            self.proc,
            202,
            "Isolated Web Co",
            800 * mib,
            "/user.slice/user-1000.slice/session-3.scope",
            cmdline=["/opt/zen/zen-bin", "-contentproc"],
        )
        _mk_proc(
            self.proc,
            203,
            "CrBrowserMain",
            900 * mib,
            "/user.slice/user-1000.slice/session-3.scope",
            cmdline=["/opt/t3code/t3code", "--type=browser"],
        )
        _mk_proc(
            self.proc,
            204,
            "t3code",
            600 * mib,
            "/user.slice/user-1000.slice/app-t3code.slice/app.scope",
            cmdline=["/opt/t3code/t3code"],
        )
        # Desktop Shell daemons
        _mk_proc(self.proc, 301, "Hyprland", 180 * mib, "/user.slice/user-1000.slice/session-3.scope")
        _mk_proc(self.proc, 302, "quickshell", 220 * mib, "/user.slice/user-1000.slice/session-3.scope")
        _mk_proc(
            self.proc,
            303,
            "pipewire",
            40 * mib,
            "/user.slice/user-1000.slice/user@1000.service/session.slice/pipewire.service",
        )
        # System daemon
        _mk_proc(self.proc, 401, "tailscaled", 90 * mib, "/system.slice/tailscaled.service")

        data = mem_stats.collect(
            proc_root=self.proc,
            sys_root=self.sys,
            state_dir=self.state,
            gpu_probe_fn=lambda: ([], {}),
            models_probe_fn=lambda: [],
        )
        b = data["buckets"]
        self.assertEqual(b["vms"]["kib"], 4096 * mib)
        self.assertEqual(b["models"]["kib"], 1500 * mib)
        self.assertEqual(b["models"]["top"][0]["name"], "qwen3-coder")
        # Apps = 1200 + 800 (Zen) + 900 + 600 (T3 Code) = 3500 MiB
        self.assertEqual(b["apps"]["kib"], 3500 * mib)
        app_names = {t["name"]: t["kib"] for t in b["apps"]["top"]}
        self.assertEqual(app_names["Zen"], 2000 * mib)
        self.assertEqual(app_names["T3 Code"], 1500 * mib)
        # Shell = 180 + 220 + 40 = 440 MiB (no browsers/IDEs leaked into shell!)
        self.assertEqual(b["shell"]["kib"], 440 * mib)
        # System = 90 MiB
        self.assertEqual(b["system"]["kib"], 90 * mib)

    def test_zram_mm_stat_savings(self):
        gib = 1048576
        self._write_meminfo(
            {
                "MemTotal": 16 * gib,
                "MemFree": 2 * gib,
                "MemAvailable": 8 * gib,
                "Active(file)": 4 * gib,
                "Inactive(file)": 2 * gib,
                "SwapTotal": 8 * gib,
                "SwapFree": 4 * gib,
            }
        )
        z0 = self.sys / "block" / "zram0"
        z0.mkdir(parents=True)
        # orig = 4 GiB, compr = 1 GiB, mem_used_total = 1.1 GiB
        (z0 / "mm_stat").write_text(
            f"{4 * 1024**3} {1 * 1024**3} {int(1.1 * 1024**3)} 0 0 0 0 0\n"
        )
        data = mem_stats.collect(
            proc_root=self.proc,
            sys_root=self.sys,
            state_dir=self.state,
            gpu_probe_fn=lambda: ([], {}),
            models_probe_fn=lambda: [],
        )
        sw = data["swap"]
        self.assertEqual(sw["zram_devices"], 1)
        self.assertEqual(sw["zram_orig_kib"], 4 * gib)
        self.assertEqual(sw["zram_compr_kib"], 1 * gib)
        self.assertEqual(sw["zram_saved_kib"], 3 * gib)
        self.assertEqual(sw["zram_ratio"], 4.0)
        self.assertIn("4.00x", mem_stats.format_report(data))

    def test_model_fit_summary_across_hardware_classes(self):
        # Tiny 8 GB unified/CPU host (~4.5 GiB avail)
        tiny_full, tiny_short = mem_stats.compute_fit_summary("unified", 4.0, 4.5, 4.5)
        self.assertIn("Unified GPU", tiny_full)
        self.assertIn("4B", tiny_full)
        self.assertIn("4B", tiny_short)

        # Mid 16 GB RAM + 8 GB VRAM (~7.5 GiB VRAM free, 15.5 GiB hybrid)
        mid_full, mid_short = mem_stats.compute_fit_summary("discrete", 7.5, 10.0, 15.5)
        self.assertIn("Full GPU", mid_full)
        self.assertIn("Hybrid GPU+RAM", mid_full)
        self.assertIn("8B", mid_short)

        # Workstation 64 GB RAM + 12 GB VRAM (~11.4 GiB VRAM free, 57.4 GiB hybrid)
        ws_full, ws_short = mem_stats.compute_fit_summary("discrete", 11.4, 48.0, 57.4)
        self.assertIn("Full GPU", ws_full)
        self.assertIn("70B", ws_full)
        self.assertIn("100B", ws_full)
        self.assertIn("14B", ws_short)

        # CPU-only 32 GB RAM (~26 GiB avail)
        cpu_full, cpu_short = mem_stats.compute_fit_summary("cpu", 0.0, 26.0, 26.0)
        self.assertIn("CPU RAM", cpu_full)
        self.assertIn("32B", cpu_full)
        self.assertIn("32B", cpu_short)

    def test_ollama_ps_deduplicates_runner_processes(self):
        gib = 1048576
        self._write_meminfo({"MemTotal": 32 * gib, "MemFree": 8 * gib, "MemAvailable": 20 * gib})
        _mk_proc(
            self.proc,
            500,
            "ollama",
            40 * 1024,
            "/system.slice/ollama.service",
            cmdline=["/usr/local/bin/ollama", "serve"],
        )
        _mk_proc(
            self.proc,
            501,
            "ollama_llama_se",
            2 * gib,
            "/system.slice/ollama.service",
            cmdline=["/usr/local/bin/ollama", "runner", "--model", "/blobs/sha256-abc"],
        )
        ollama_ps = [
            {
                "name": "qwen2.5:14b",
                "engine": "ollama",
                "pid": None,
                "ram_kib": 1 * gib,
                "vram_kib": 8 * gib,
                "source": "ollama-api",
            }
        ]
        data = mem_stats.collect(
            proc_root=self.proc,
            sys_root=self.sys,
            state_dir=self.state,
            gpu_probe_fn=lambda: ([], {}),
            models_probe_fn=lambda: ollama_ps,
        )
        self.assertEqual(len(data["running_models"]), 1)
        self.assertEqual(data["running_models"][0]["name"], "qwen2.5:14b")
        self.assertEqual(data["running_models"][0]["vram_kib"], 8 * gib)

    def test_cli_entrypoints_and_perf_snapshot_schema(self):
        # obuntu-mem status
        r_txt = subprocess.run([str(BIN / "obuntu-mem"), "status"], capture_output=True, text=True, timeout=10)
        self.assertEqual(r_txt.returncode, 0, r_txt.stderr)
        self.assertIn("Available for local models", r_txt.stdout)
        self.assertIn("Reclaimable & free", r_txt.stdout)

        # obuntu-mem status --json
        r_json = subprocess.run(
            [str(BIN / "obuntu-mem"), "status", "--json"], capture_output=True, text=True, timeout=10
        )
        self.assertEqual(r_json.returncode, 0, r_json.stderr)
        parsed = json.loads(r_json.stdout)
        for key in ("memory", "swap", "buckets", "buckets_sorted", "gpus", "running_models", "model_headroom"):
            self.assertIn(key, parsed)

        # obuntu-llm memory --json
        r_llm = subprocess.run(
            [str(BIN / "obuntu-llm"), "memory", "--json"], capture_output=True, text=True, timeout=10
        )
        self.assertEqual(r_llm.returncode, 0, r_llm.stderr)
        parsed_llm = json.loads(r_llm.stdout)
        self.assertIn("model_headroom", parsed_llm)
        self.assertIn("fit_summary", parsed_llm["model_headroom"])

        # perf_snapshot.meminfo() preserves legacy keys + adds new real memory & headroom keys
        m = perf_snapshot.meminfo()
        for legacy in ("total_mb", "used_mb", "pct", "swap_total_mb", "swap_used_mb"):
            self.assertIn(legacy, m)
        for added in ("real_used_mb", "real_pct", "reserve_mb", "watermark_scale", "gpu_reclaim_mb", "zram_saved_mb", "model_headroom"):
            self.assertIn(added, m)
        hr = m["model_headroom"]
        for hk in ("mode", "gpu_free_gib", "gpu_total_gib", "gpu_asleep", "ram_avail_gib", "hybrid_gib", "fit_summary", "running_count", "running_label"):
            self.assertIn(hk, hr)


if __name__ == "__main__":
    unittest.main()
