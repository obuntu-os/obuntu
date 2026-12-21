#!/usr/bin/env python3
"""Unit tests for Obuntu system tuning drop-ins and their package assignment."""

import ast
import configparser
import os
import pathlib
import re
import shutil
import stat
import subprocess
import tempfile
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[1]
COREDUMP_REL = "etc/systemd/coredump.conf.d/10-obuntu.conf"
COREDUMP_CONF = ROOT / "overlay" / COREDUMP_REL
GRUB_HARDENING_REL = "etc/default/grub.d/99-obuntu-hardening.cfg"
GRUB_HARDENING_CFG = ROOT / "overlay" / GRUB_HARDENING_REL
GRUB_NO_CRASHKERNEL_REL = "etc/default/grub.d/zz-obuntu-no-crashkernel.cfg"
GRUB_NO_CRASHKERNEL_CFG = ROOT / "overlay" / GRUB_NO_CRASHKERNEL_REL
BUILD_DEBS = ROOT / "scripts/build-obuntu-debs.sh"

EXPECTED_HARDENING_FLAGS = (
    "init_on_alloc=1",
    "slab_nomerge",
    "page_alloc.shuffle=1",
    "randomize_kstack_offset=on",
    "vsyscall=none",
    "efi=disable_early_pci_dma",
    "iommu=force",
    "iommu.strict=0",
)

UBUNTU_KDUMP_CRASHKERNEL = "crashkernel=2G-4G:320M,4G-32G:512M,32G-64G:1024M,64G-128G:2048M,128G-:4096M"


def _load_deb_classifier():
    """Extract and load POSTINST_MANAGED + classify() from scripts/build-obuntu-debs.sh."""
    text = BUILD_DEBS.read_text(encoding="utf-8")
    m = re.search(r"<<'PY'\n(.*?)\nPY\s*$", text, re.S)
    assert m is not None, "embedded Python block not found in scripts/build-obuntu-debs.sh"
    tree = ast.parse(m.group(1), filename=str(BUILD_DEBS))
    selected = []
    for node in tree.body:
        if isinstance(node, ast.Assign) and any(
            isinstance(t, ast.Name) and t.id == "POSTINST_MANAGED" for t in node.targets
        ):
            selected.append(node)
        elif isinstance(node, ast.FunctionDef) and node.name == "classify":
            selected.append(node)
    mod = ast.Module(body=selected, type_ignores=[])
    ns: dict[str, object] = {}
    exec(compile(mod, str(BUILD_DEBS), "exec"), ns)
    classify = ns.get("classify")
    assert callable(classify), "classify() not found in scripts/build-obuntu-debs.sh"
    return classify


class SystemdCoredumpBoundsTest(unittest.TestCase):
    def test_coredump_dropin_exists_and_mode_0644(self):
        self.assertTrue(COREDUMP_CONF.is_file(), f"missing {COREDUMP_CONF}")
        mode = stat.S_IMODE(COREDUMP_CONF.stat().st_mode)
        self.assertEqual(mode & 0o111, 0, f"{COREDUMP_CONF} should not be executable (mode {oct(mode)})")
        self.assertEqual(mode & 0o755, 0o644, f"{COREDUMP_CONF} should have 0644 permissions (got {oct(mode)})")

    def test_coredump_dropin_bounded_values(self):
        parser = configparser.ConfigParser(interpolation=None)
        parser.optionxform = str  # preserve systemd key casing
        read_ok = parser.read(COREDUMP_CONF, encoding="utf-8")
        self.assertEqual(read_ok, [str(COREDUMP_CONF)])
        self.assertTrue(parser.has_section("Coredump"), "missing [Coredump] section")

        expected = {
            "Storage": "external",
            "Compress": "yes",
            "ProcessSizeMax": "2G",
            "ExternalSizeMax": "2G",
            "JournalSizeMax": "64M",
            "MaxUse": "2G",
            "KeepFree": "2G",
        }
        section = dict(parser.items("Coredump"))
        for key, value in expected.items():
            with self.subTest(key=key):
                self.assertEqual(section.get(key), value)

    def test_coredump_dropin_packaged_in_obuntu_core(self):
        classify = _load_deb_classifier()
        self.assertEqual(
            classify(COREDUMP_REL),
            "obuntu-core",
            f"{COREDUMP_REL} must land in obuntu-core",
        )


class GrubCrashkernelAndIommuTest(unittest.TestCase):
    def test_grub_dropins_exist_syntax_and_packaging(self):
        classify = _load_deb_classifier()
        for rel, path in (
            (GRUB_HARDENING_REL, GRUB_HARDENING_CFG),
            (GRUB_NO_CRASHKERNEL_REL, GRUB_NO_CRASHKERNEL_CFG),
        ):
            with self.subTest(file=rel):
                self.assertTrue(path.is_file(), f"missing {path}")
                mode = stat.S_IMODE(path.stat().st_mode)
                self.assertEqual(mode & 0o111, 0, f"{path} should not be executable (mode {oct(mode)})")
                self.assertEqual(mode & 0o755, 0o644, f"{path} should have 0644 permissions (got {oct(mode)})")
                for shell in ("sh", "bash"):
                    r = subprocess.run([shell, "-n", str(path)], capture_output=True, text=True)
                    self.assertEqual(r.returncode, 0, f"{shell} -n failed on {path}: {r.stderr}")
                self.assertEqual(classify(rel), "obuntu-core", f"{rel} must land in obuntu-core")

    def test_hardening_cfg_strips_crashkernel_and_sets_lazy_iommu(self):
        with tempfile.TemporaryDirectory(prefix="obuntu-grub-test-") as td:
            absent_marker = pathlib.Path(td) / "keep-crashkernel"
            env = dict(os.environ, OBUNTU_KEEP_CRASHKERNEL_FILE=str(absent_marker))
            for shell in ("sh", "bash"):
                with self.subTest(shell=shell):
                    r = subprocess.run(
                        [
                            shell,
                            "-c",
                            (
                                'GRUB_CMDLINE_LINUX_DEFAULT="quiet splash crashkernel=32G-64G:1024M acpi_osi=*"; '
                                f'. "{GRUB_HARDENING_CFG}"; . "{GRUB_HARDENING_CFG}"; '
                                'printf "%s" "$GRUB_CMDLINE_LINUX_DEFAULT"'
                            ),
                        ],
                        env=env,
                        capture_output=True,
                        text=True,
                    )
                    self.assertEqual(r.returncode, 0, r.stderr)
                    tokens = r.stdout.split()
                    self.assertIn("quiet", tokens)
                    self.assertIn("splash", tokens)
                    self.assertIn("acpi_osi=*", tokens)
                    for flag in EXPECTED_HARDENING_FLAGS:
                        self.assertEqual(tokens.count(flag), 1, f"expected {flag} once in {tokens}")
                    ck_tokens = [t for t in tokens if t.startswith("crashkernel=")]
                    self.assertEqual(ck_tokens, ["crashkernel=0"], f"unexpected crashkernel tokens: {ck_tokens}")

    def test_hardening_cfg_respects_keep_crashkernel_opt_out(self):
        with tempfile.TemporaryDirectory(prefix="obuntu-grub-keep-") as td:
            marker = pathlib.Path(td) / "keep-crashkernel"
            marker.write_text("", encoding="utf-8")
            env = dict(os.environ, OBUNTU_KEEP_CRASHKERNEL_FILE=str(marker))
            for shell in ("sh", "bash"):
                with self.subTest(shell=shell):
                    r = subprocess.run(
                        [
                            shell,
                            "-c",
                            (
                                'GRUB_CMDLINE_LINUX_DEFAULT="quiet splash crashkernel=32G-64G:1024M"; '
                                f'. "{GRUB_HARDENING_CFG}"; '
                                'printf "%s" "$GRUB_CMDLINE_LINUX_DEFAULT"'
                            ),
                        ],
                        env=env,
                        capture_output=True,
                        text=True,
                    )
                    self.assertEqual(r.returncode, 0, r.stderr)
                    tokens = r.stdout.split()
                    for flag in EXPECTED_HARDENING_FLAGS:
                        self.assertEqual(tokens.count(flag), 1, f"expected {flag} once in {tokens}")
                    ck_tokens = [t for t in tokens if t.startswith("crashkernel=")]
                    self.assertEqual(
                        ck_tokens,
                        ["crashkernel=32G-64G:1024M"],
                        f"keep-crashkernel should preserve crashkernel=..., got {ck_tokens}",
                    )

    def test_grub_d_glob_order_reclaims_ubuntu_kdump_tools_reservation(self):
        """Simulate grub-mkconfig sourcing /etc/default/grub.d/*.cfg with Ubuntu's kdump-tools.cfg."""
        with tempfile.TemporaryDirectory(prefix="obuntu-grub-d-") as td:
            grub_d = pathlib.Path(td) / "grub.d"
            grub_d.mkdir()
            shutil.copy2(GRUB_HARDENING_CFG, grub_d / "99-obuntu-hardening.cfg")
            shutil.copy2(GRUB_NO_CRASHKERNEL_CFG, grub_d / "zz-obuntu-no-crashkernel.cfg")
            (grub_d / "kdump-tools.cfg").write_text(
                f'GRUB_CMDLINE_LINUX_DEFAULT="$GRUB_CMDLINE_LINUX_DEFAULT {UBUNTU_KDUMP_CRASHKERNEL}"\n',
                encoding="utf-8",
            )

            absent_marker = pathlib.Path(td) / "keep-crashkernel"
            for locale in ("C", "C.UTF-8"):
                with self.subTest(mode="default", locale=locale):
                    env = dict(os.environ, LC_ALL=locale, OBUNTU_KEEP_CRASHKERNEL_FILE=str(absent_marker))
                    r = subprocess.run(
                        [
                            "sh",
                            "-c",
                            (
                                'GRUB_CMDLINE_LINUX_DEFAULT="quiet splash"; '
                                f'for x in "{grub_d}"/*.cfg; do . "$x"; done; '
                                'printf "%s" "$GRUB_CMDLINE_LINUX_DEFAULT"'
                            ),
                        ],
                        env=env,
                        capture_output=True,
                        text=True,
                    )
                    self.assertEqual(r.returncode, 0, r.stderr)
                    tokens = r.stdout.split()
                    for flag in EXPECTED_HARDENING_FLAGS:
                        self.assertEqual(tokens.count(flag), 1, f"expected {flag} once in {tokens}")
                    ck_tokens = [t for t in tokens if t.startswith("crashkernel=")]
                    self.assertEqual(ck_tokens, ["crashkernel=0"], f"kdump-tools reservation leaked: {ck_tokens}")

            # Opt-out preserves kdump-tools.cfg's crashkernel reservation
            absent_marker.write_text("", encoding="utf-8")
            env = dict(os.environ, LC_ALL="C", OBUNTU_KEEP_CRASHKERNEL_FILE=str(absent_marker))
            r = subprocess.run(
                [
                    "sh",
                    "-c",
                    (
                        'GRUB_CMDLINE_LINUX_DEFAULT="quiet splash"; '
                        f'for x in "{grub_d}"/*.cfg; do . "$x"; done; '
                        'printf "%s" "$GRUB_CMDLINE_LINUX_DEFAULT"'
                    ),
                ],
                env=env,
                capture_output=True,
                text=True,
            )
            self.assertEqual(r.returncode, 0, r.stderr)
            tokens = r.stdout.split()
            ck_tokens = [t for t in tokens if t.startswith("crashkernel=")]
            self.assertEqual(ck_tokens, [UBUNTU_KDUMP_CRASHKERNEL])


if __name__ == "__main__":
    unittest.main()
