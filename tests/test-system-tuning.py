#!/usr/bin/env python3
"""Unit tests for Obuntu system tuning drop-ins and their package assignment."""

import ast
import configparser
import pathlib
import re
import stat
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[1]
COREDUMP_REL = "etc/systemd/coredump.conf.d/10-obuntu.conf"
COREDUMP_CONF = ROOT / "overlay" / COREDUMP_REL
BUILD_DEBS = ROOT / "scripts/build-obuntu-debs.sh"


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


if __name__ == "__main__":
    unittest.main()
