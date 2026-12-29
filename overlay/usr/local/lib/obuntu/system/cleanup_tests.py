"""Offline unit tests for obuntu-cleanup and obuntu-monitor disk guardrails."""
from __future__ import annotations

import importlib.machinery
import importlib.util
import json
import os
import pathlib
import subprocess
import sys
import tempfile
import unittest

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))

from system import cleanup as cl  # noqa: E402


def _git(cwd: pathlib.Path, *args: str) -> str:
    r = subprocess.run(
        ["git", "-C", str(cwd), *args],
        check=True,
        capture_output=True,
        text=True,
        env={
            **os.environ,
            "GIT_AUTHOR_NAME": "Test",
            "GIT_AUTHOR_EMAIL": "test@example.com",
            "GIT_COMMITTER_NAME": "Test",
            "GIT_COMMITTER_EMAIL": "test@example.com",
        },
    )
    return r.stdout.strip()


def _load_monitor():
    path = HERE.parents[2] / "bin" / "obuntu-monitor"
    loader = importlib.machinery.SourceFileLoader("obuntu_monitor_mod", str(path))
    spec = importlib.util.spec_from_loader(loader.name, loader)
    mod = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = mod
    loader.exec_module(mod)
    return mod


class CleanupWorktreeTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = pathlib.Path(self.tmp.name)
        self.home = self.root / "home"
        self.home.mkdir()
        self.var_tmp = self.root / "var_tmp"
        self.var_tmp.mkdir()
        self.proc = self.root / "proc"
        self.proc.mkdir()

        # Bare origin + cloned parent repo
        self.origin = self.root / "origin.git"
        _git(self.root, "init", "--bare", str(self.origin))
        self.repo = self.root / "repo"
        _git(self.root, "clone", str(self.origin), str(self.repo))
        (self.repo / "README.md").write_text("hello\n")
        _git(self.repo, "add", "README.md")
        _git(self.repo, "commit", "-m", "init")
        _git(self.repo, "branch", "-M", "master")
        _git(self.repo, "push", "-u", "origin", "master")
        _git(self.repo, "remote", "set-head", "origin", "master")

        self.wt_root = self.home / ".t3" / "worktrees" / "repo"
        self.wt_root.mkdir(parents=True)

    def tearDown(self):
        self.tmp.cleanup()

    def _age(self, p: pathlib.Path, hours_ago: float, now: float):
        ts = now - hours_ago * 3600.0
        os.utime(p, (ts, ts))
        if (p / ".git").exists():
            os.utime(p / ".git", (ts, ts))

    def test_worktree_safety_invariants(self):
        now = 1_800_000_000.0

        # 1. Clean, merged, OLD -> MUST be removed and merged branch deleted
        wt_old = self.wt_root / "wt-old-merged"
        _git(self.repo, "worktree", "add", "-b", "feat/old-merged", str(wt_old), "origin/master")
        self._age(wt_old, 48.0, now)

        # 2. Clean, merged, FRESH (< 24h grace window) -> MUST be kept
        wt_fresh = self.wt_root / "wt-fresh-merged"
        _git(self.repo, "worktree", "add", "-b", "feat/fresh-merged", str(wt_fresh), "origin/master")
        self._age(wt_fresh, 2.0, now)

        # 3. Merged, OLD, but DIRTY -> MUST be kept
        wt_dirty = self.wt_root / "wt-dirty"
        _git(self.repo, "worktree", "add", "-b", "feat/dirty", str(wt_dirty), "origin/master")
        (wt_dirty / "untracked.txt").write_text("keep me\n")
        self._age(wt_dirty, 72.0, now)

        # 4. Clean, OLD, but UNMERGED commit -> MUST be kept
        wt_unmerged = self.wt_root / "wt-unmerged"
        _git(self.repo, "worktree", "add", "-b", "feat/unmerged", str(wt_unmerged), "origin/master")
        (wt_unmerged / "work.txt").write_text("in progress\n")
        _git(wt_unmerged, "add", "work.txt")
        _git(wt_unmerged, "commit", "-m", "wip")
        self._age(wt_unmerged, 72.0, now)

        # 5. Clean, merged, OLD, but ACTIVE process cwd inside it -> MUST be kept
        wt_active = self.wt_root / "wt-active"
        _git(self.repo, "worktree", "add", "-b", "feat/active", str(wt_active), "origin/master")
        self._age(wt_active, 72.0, now)
        fake_pid = self.proc / "4242"
        fake_pid.mkdir()
        (fake_pid / "cwd").symlink_to(wt_active)

        # Dry-run sees ONLY wt_old
        dry = cl.run_cleanup(dry_run=True, auto=True, home=self.home, var_tmp=self.var_tmp,
                             proc_root=self.proc, now=now)
        self.assertEqual([w["path"] for w in dry["worktrees_removed"]], [str(wt_old)])
        self.assertTrue(wt_old.exists())

        # Real run deletes ONLY wt_old and its merged branch; keeps all 4 protected worktrees
        res = cl.run_cleanup(dry_run=False, auto=True, home=self.home, var_tmp=self.var_tmp,
                             proc_root=self.proc, now=now)
        self.assertEqual(res["errors"], [])
        self.assertEqual([w["path"] for w in res["worktrees_removed"]], [str(wt_old)])
        self.assertEqual(res["branches_deleted"], [f"{self.repo}:feat/old-merged"])
        self.assertFalse(wt_old.exists())
        self.assertTrue(wt_fresh.exists())
        self.assertTrue(wt_dirty.exists())
        self.assertTrue(wt_unmerged.exists())
        self.assertTrue(wt_active.exists())
        self.assertTrue(cl.receipt_path(self.home).is_file())

    def test_scratch_and_pressure_caches(self):
        now = 1_800_000_000.0
        old_scratch = self.var_tmp / "obuntu-test-old"
        old_scratch.mkdir()
        (old_scratch / "data.bin").write_bytes(b"x" * 4096)
        os.utime(old_scratch, (now - 48 * 3600, now - 48 * 3600))

        fresh_scratch = self.var_tmp / "obuntu-test-fresh"
        fresh_scratch.mkdir()
        os.utime(fresh_scratch, (now - 600, now - 600))

        pip_cache = self.home / ".cache" / "pip"
        pip_cache.mkdir(parents=True)
        (pip_cache / "pkg.whl").write_bytes(b"y" * 8192)

        # Normal --auto cleans old_scratch only; leaves fresh_scratch & pip_cache intact
        r1 = cl.run_cleanup(dry_run=False, auto=True, pressure=False, home=self.home,
                            var_tmp=self.var_tmp, proc_root=self.proc, now=now)
        self.assertEqual([x["path"] for x in r1["scratch_removed"]], [str(old_scratch)])
        self.assertEqual(r1["caches_cleared"], [])
        self.assertFalse(old_scratch.exists())
        self.assertTrue(fresh_scratch.exists())
        self.assertTrue((pip_cache / "pkg.whl").exists())

        # --pressure clears regenerable pip cache too
        r2 = cl.run_cleanup(dry_run=False, auto=True, pressure=True, home=self.home,
                            var_tmp=self.var_tmp, proc_root=self.proc, now=now)
        self.assertEqual(len(r2["caches_cleared"]), 1)
        self.assertFalse((pip_cache / "pkg.whl").exists())
        self.assertTrue(pip_cache.is_dir())


class MonitorDiskGuardTests(unittest.TestCase):
    def test_thresholds_and_rate_limiting(self):
        mon = _load_monitor()
        self.assertIsNone(mon.disk_guard_level({"disk_root_pct": 70.0, "disk_free_gb": 400.0}))
        self.assertEqual(mon.disk_guard_level({"disk_root_pct": 86.0, "disk_free_gb": 100.0}), "warn")
        self.assertEqual(mon.disk_guard_level({"disk_root_pct": 91.0, "disk_free_gb": 80.0}), "critical")
        self.assertEqual(mon.disk_guard_level({"disk_root_pct": 80.0, "disk_free_gb": 10.0}), "critical")

        with tempfile.TemporaryDirectory() as d:
            st = pathlib.Path(d) / "disk-guard.json"
            notes, cleans = [], []
            r1 = mon.run_disk_guard(
                {"disk_root_pct": 92.0, "disk_free_gb": 12.0},
                state_file=st, now=1000.0,
                notify_fn=lambda lvl, s, b: notes.append((lvl, s)),
                cleanup_fn=lambda: cleans.append(True),
            )
            self.assertEqual(r1, {"level": "critical", "throttled": False, "ran_cleanup": True})
            self.assertEqual(len(notes), 1)
            self.assertEqual(len(cleans), 1)

            # Second tick 5 minutes later is rate-limited
            r2 = mon.run_disk_guard(
                {"disk_root_pct": 93.0, "disk_free_gb": 11.0},
                state_file=st, now=1300.0,
                notify_fn=lambda lvl, s, b: notes.append((lvl, s)),
                cleanup_fn=lambda: cleans.append(True),
            )
            self.assertEqual(r2, {"level": "critical", "throttled": True})
            self.assertEqual(len(notes), 1)
            self.assertEqual(len(cleans), 1)

            # After 30 minutes cooldown, fires again
            r3 = mon.run_disk_guard(
                {"disk_root_pct": 93.0, "disk_free_gb": 11.0},
                state_file=st, now=3000.0,
                notify_fn=lambda lvl, s, b: notes.append((lvl, s)),
                cleanup_fn=lambda: cleans.append(True),
            )
            self.assertEqual(r3["throttled"], False)
            self.assertEqual(len(notes), 2)
            self.assertEqual(len(cleans), 2)


if __name__ == "__main__":
    unittest.main()
