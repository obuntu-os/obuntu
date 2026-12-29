#!/usr/bin/env python3
"""Offline unit tests for system.boot_optimize and Obuntu fast-boot drop-ins."""
from __future__ import annotations

import pathlib as _pl
import sys as _sys

_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import pathlib
import shutil
import tempfile
import unittest

from system import boot_optimize as bo

REPO_OVERLAY = pathlib.Path(__file__).resolve().parents[5]

SAMPLE_FSTAB = """# /etc/fstab: static file system information.
/dev/disk/by-id/dm-uuid-LVM-root / ext4 defaults 0 1
/dev/disk/by-uuid/boot-uuid /boot ext4 defaults 0 1
/dev/disk/by-uuid/efi-uuid /boot/efi vfat defaults 0 1
/swap.img none swap sw 0 0
"""


class FstabAutomountTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = pathlib.Path(tempfile.mkdtemp(prefix="bootopt-"))
        self.addCleanup(shutil.rmtree, self.tmp, True)
        self.fstab = self.tmp / "fstab"
        self.backup = self.tmp / "fstab.bak"
        self.fstab.write_text(SAMPLE_FSTAB, encoding="utf-8")

    def test_enables_automount_idempotently_and_reverts(self) -> None:
        calls: list[list[str]] = []

        def fake_run(argv: list[str], timeout: int = 30) -> tuple[int, str]:
            calls.append(argv)
            return 0, "0 errors"

        ch, msg = bo.apply_fstab_automount(enable=True, fstab_path=self.fstab, backup_path=self.backup, run_=fake_run)
        self.assertTrue(ch)
        self.assertIn("/boot", msg)
        self.assertIn("/boot/efi", msg)
        self.assertTrue(self.backup.is_file())
        self.assertEqual(self.backup.read_text("utf-8"), SAMPLE_FSTAB)
        updated = self.fstab.read_text("utf-8")
        self.assertIn("/boot ext4 defaults,noauto,x-systemd.automount,x-systemd.idle-timeout=300 0 1", updated)
        self.assertIn("/boot/efi vfat defaults,noauto,x-systemd.automount,x-systemd.idle-timeout=300 0 1", updated)
        self.assertIn("/ ext4 defaults 0 1", updated)
        self.assertIn("/swap.img none swap sw 0 0", updated)
        self.assertTrue(any(c[:2] == ["findmnt", "--verify"] for c in calls))

        # Second apply is a no-op
        ch2, _ = bo.apply_fstab_automount(enable=True, fstab_path=self.fstab, backup_path=self.backup, run_=fake_run)
        self.assertFalse(ch2)

        # Revert restores original options cleanly
        ch3, _ = bo.apply_fstab_automount(enable=False, fstab_path=self.fstab, backup_path=self.backup, run_=fake_run)
        self.assertTrue(ch3)
        self.assertEqual(self.fstab.read_text("utf-8"), SAMPLE_FSTAB)

    def test_leaves_network_and_unknown_boot_mounts_untouched(self) -> None:
        raw = "server:/boot /boot nfs defaults 0 0\nUUID=1 /boot/efi vfat defaults,_netdev 0 1\n"
        out, touched = bo.transform_fstab_text(raw, enable=True)
        self.assertEqual(out, raw)
        self.assertEqual(touched, [])

    def test_findmnt_failure_aborts_without_modifying_fstab(self) -> None:
        def fail_verify(argv: list[str], timeout: int = 30) -> tuple[int, str]:
            return (1, "parse error") if argv[0] == "findmnt" else (0, "")

        with self.assertRaises(RuntimeError):
            bo.apply_fstab_automount(enable=True, fstab_path=self.fstab, backup_path=self.backup, run_=fail_verify)
        self.assertEqual(self.fstab.read_text("utf-8"), SAMPLE_FSTAB)
        self.assertFalse(self.backup.exists())


class DracutHostonlyTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = pathlib.Path(tempfile.mkdtemp(prefix="dracutopt-"))
        self.addCleanup(shutil.rmtree, self.tmp, True)
        self.dropin = self.tmp / "dracut.conf.d" / "55-obuntu-hostonly.conf"
        self.keep = self.tmp / "keep-generic"
        self.fstab = self.tmp / "fstab"
        self.cmdline = self.tmp / "cmdline"
        self.dockerenv = self.tmp / "dockerenv"
        self.live = self.tmp / "live-iso"
        self.fstab.write_text(SAMPLE_FSTAB, encoding="utf-8")
        self.cmdline.write_text("root=/dev/mapper/vg-lv ro quiet splash\n", encoding="utf-8")

    def _host_run(self, argv: list[str], timeout: int = 30) -> tuple[int, str]:
        return 1, "none"

    def test_writes_hostonly_on_normal_installed_host_and_reverts(self) -> None:
        ch, _ = bo.apply_dracut_hostonly(
            dropin=self.dropin, keep_generic=self.keep, fstab_path=self.fstab, cmdline_path=self.cmdline,
            live_markers=(self.live,), dockerenv=self.dockerenv, run_=self._host_run,
        )
        self.assertTrue(ch)
        txt = self.dropin.read_text("utf-8")
        self.assertIn('hostonly="yes"', txt)
        self.assertIn('hostonly_mode="sloppy"', txt)
        self.assertIn('hostonly_cmdline="no"', txt)
        self.assertIn("omit_dracutmodules+=", txt)

        ch2, _ = bo.apply_dracut_hostonly(
            dropin=self.dropin, keep_generic=self.keep, fstab_path=self.fstab, cmdline_path=self.cmdline,
            live_markers=(self.live,), dockerenv=self.dockerenv, run_=self._host_run,
        )
        self.assertFalse(ch2)

        ch3, _ = bo.revert_dracut_hostonly(dropin=self.dropin)
        self.assertTrue(ch3)
        self.assertFalse(self.dropin.exists())

    def test_skipped_on_live_media_container_or_keep_flag(self) -> None:
        for marker in (self.live, self.dockerenv, self.keep):
            marker.write_text("1", encoding="utf-8")
            ch, _ = bo.apply_dracut_hostonly(
                dropin=self.dropin, keep_generic=self.keep, fstab_path=self.fstab, cmdline_path=self.cmdline,
                live_markers=(self.live,), dockerenv=self.dockerenv, run_=self._host_run,
            )
            self.assertFalse(ch)
            self.assertFalse(self.dropin.exists())
            marker.unlink()

    def test_keeps_network_modules_when_iscsi_or_nfs_root_used(self) -> None:
        self.cmdline.write_text("root=/dev/nfs nfsroot=10.0.0.1:/srv/root ip=dhcp\n", encoding="utf-8")
        ch, msg = bo.apply_dracut_hostonly(
            dropin=self.dropin, keep_generic=self.keep, fstab_path=self.fstab, cmdline_path=self.cmdline,
            live_markers=(self.live,), dockerenv=self.dockerenv, run_=self._host_run,
        )
        self.assertTrue(ch)
        self.assertIn("kept network modules", msg)
        self.assertNotIn("omit_dracutmodules", self.dropin.read_text("utf-8"))


class StatusAndDropinTests(unittest.TestCase):
    def test_parses_systemd_analyze_output(self) -> None:
        sample = (
            "Startup finished in 6.063s (firmware) + 3.400s (loader) + 4.710s (kernel) "
            "+ 15.471s (initrd) + 14.850s (userspace) = 44.496s \n"
            "graphical.target reached after 12.557s in userspace.\n"
        )
        t = bo.parse_systemd_analyze(sample)
        self.assertEqual(t["firmware"], 6.063)
        self.assertEqual(t["initrd"], 15.471)
        self.assertEqual(t["total"], 44.496)
        self.assertEqual(t["graphical_userspace"], 12.557)

    def test_overlay_boot_dropins_contain_required_directives(self) -> None:
        greetd = (REPO_OVERLAY / "etc/systemd/system/greetd.service.d/10-obuntu-vt1.conf").read_text("utf-8")
        self.assertIn("After=\n", greetd)
        self.assertIn("plymouth-quit-wait.service", greetd)
        self.assertIn("plymouth quit --retain-splash", greetd)

        kdump = (REPO_OVERLAY / "etc/systemd/system/kdump-tools.service.d/10-obuntu-no-crashkernel.conf").read_text("utf-8")
        self.assertIn("ConditionKernelCommandLine=!crashkernel=0", kdump)

        dracut = (REPO_OVERLAY / "etc/dracut.conf.d/50-obuntu-fastboot.conf").read_text("utf-8")
        self.assertIn('compress="zstd"', dracut)
        self.assertIn('compress_level_zstd="3"', dracut)
        self.assertNotIn("hostonly", dracut)


if __name__ == "__main__":
    unittest.main()
