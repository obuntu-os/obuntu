#!/usr/bin/env python3
"""Verify website feature badges only appear for Experimental or VM-tested features.

Marketing pages must never show visible "Tested" pills for features verified on real hardware:
- Real-hardware tested features keep hidden tracking markers (fs-hidden + hidden attribute)
- VM-only tested features (hardware == "obuntu-vm") show "VM tested" (fs-vm)
- Experimental features show "Experimental" (fs-experimental)
- scripts/gen-feature-status.py --check passes cleanly
"""
import json
import pathlib
import re
import subprocess
import sys
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[1]
STATUS_JSON = ROOT / "docs" / "feature-status.json"
STYLE_CSS = ROOT / "site" / "style.css"

MARKETING_PAGES = [
    "site/index.html",
    "site/desktop/index.html",
    "site/windows/index.html",
    "site/security/index.html",
    "site/enterprise/index.html",
    "site/download/index.html",
]
ALL_BADGE_PAGES = MARKETING_PAGES + ["site/status/index.html"]

BADGE_RE = re.compile(
    r'<span class="(fs-badge[^"]*)" data-feature="([a-z0-9-]+)"([^>]*)>([^<]*)</span>'
)
VISIBLE_TESTED_RE = re.compile(
    r'<span\s+class="fs-badge[^"]*"[^>]*>\s*Tested\s*</span>'
)


class SiteBadgeVisibilityTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.data = json.loads(STATUS_JSON.read_text(encoding="utf-8"))
        cls.by_id = {f["id"]: f for f in cls.data["features"]}

    def test_zero_visible_tested_badges_on_marketing_pages(self):
        for rel in ALL_BADGE_PAGES:
            with self.subTest(page=rel):
                text = (ROOT / rel).read_text(encoding="utf-8")
                matches = VISIBLE_TESTED_RE.findall(text)
                self.assertEqual(
                    matches,
                    [],
                    f"{rel} must not render visible 'Tested' badges, found: {matches[:3]}",
                )

    def test_hardware_tested_markers_are_hidden_on_marketing_pages(self):
        hidden_count = 0
        for rel in MARKETING_PAGES:
            text = (ROOT / rel).read_text(encoding="utf-8")
            for classes, fid, attrs, label in BADGE_RE.findall(text):
                f = self.by_id[fid]
                if f["status"] == "tested" and f["hardware"] != "obuntu-vm":
                    hidden_count += 1
                    with self.subTest(page=rel, feature=fid):
                        self.assertIn("fs-hidden", classes.split())
                        self.assertIn("hidden", attrs)
                        self.assertEqual(label, "")
        self.assertGreater(hidden_count, 0, "Expected hidden hardware-tested markers on marketing pages")

    def test_vm_only_features_render_vm_tested_badges(self):
        vm_ids = {
            f["id"]
            for f in self.data["features"]
            if f["status"] == "tested" and f["hardware"] == "obuntu-vm"
        }
        self.assertGreater(len(vm_ids), 0, "Expected at least one obuntu-vm feature")

        marketing_vm = 0
        status_vm = set()
        for rel in ALL_BADGE_PAGES:
            text = (ROOT / rel).read_text(encoding="utf-8")
            for classes, fid, attrs, label in BADGE_RE.findall(text):
                if fid in vm_ids:
                    with self.subTest(page=rel, feature=fid):
                        cls_set = set(classes.split())
                        self.assertIn("fs-vm", cls_set)
                        self.assertNotIn("fs-hidden", cls_set)
                        self.assertEqual(label, "VM tested")
                    if rel == "site/status/index.html":
                        status_vm.add(fid)
                    else:
                        marketing_vm += 1
        self.assertGreater(marketing_vm, 0, "Expected VM tested badges on marketing pages")
        self.assertEqual(status_vm, vm_ids, "Every obuntu-vm feature must show VM tested on site/status/index.html")

    def test_experimental_features_render_experimental_badges(self):
        exp_ids = {
            f["id"]
            for f in self.data["features"]
            if f["status"] == "experimental"
        }
        self.assertGreater(len(exp_ids), 0, "Expected at least one experimental feature")

        marketing_exp = 0
        status_exp = set()
        for rel in ALL_BADGE_PAGES:
            text = (ROOT / rel).read_text(encoding="utf-8")
            for classes, fid, attrs, label in BADGE_RE.findall(text):
                if fid in exp_ids:
                    with self.subTest(page=rel, feature=fid):
                        cls_set = set(classes.split())
                        self.assertIn("fs-experimental", cls_set)
                        self.assertNotIn("fs-hidden", cls_set)
                        self.assertEqual(label, "Experimental")
                    if rel == "site/status/index.html":
                        status_exp.add(fid)
                    else:
                        marketing_exp += 1
        self.assertGreater(marketing_exp, 0, "Expected Experimental badges on marketing pages")
        self.assertEqual(
            status_exp,
            exp_ids,
            "Every experimental feature must show Experimental on site/status/index.html",
        )

    def test_css_rules_for_hidden_and_vm_badges(self):
        css = STYLE_CSS.read_text(encoding="utf-8")
        self.assertRegex(
            css,
            r"\.fs-badge\.fs-hidden[^{]*\{[^}]*display:\s*none\s*!important",
            "site/style.css must hide .fs-badge.fs-hidden with display: none !important",
        )
        self.assertRegex(
            css,
            r"\.fs-vm\s*\{",
            "site/style.css must style .fs-vm badges",
        )

    def test_gen_feature_status_check_passes(self):
        res = subprocess.run(
            [sys.executable, str(ROOT / "scripts" / "gen-feature-status.py"), "--check"],
            cwd=ROOT,
            capture_output=True,
            text=True,
        )
        self.assertEqual(
            res.returncode,
            0,
            f"gen-feature-status.py --check failed:\n{res.stdout}\n{res.stderr}",
        )


if __name__ == "__main__":
    unittest.main()
