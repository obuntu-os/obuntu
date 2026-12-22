#!/usr/bin/env python3
"""ISO links on the site point at the server that hosts them, and sizes are never typed in by hand."""
import importlib.util
import pathlib
import re
import unittest

ROOT = pathlib.Path(__file__).resolve().parent.parent
spec = importlib.util.spec_from_file_location("stamp", ROOT / "scripts" / "stamp-iso-sizes.py")
stamp = importlib.util.module_from_spec(spec)
spec.loader.exec_module(stamp)
PAGES = [ROOT / "site/index.html", ROOT / "site/download/index.html"]


class SiteDownloads(unittest.TestCase):
    def test_script_uses_the_iso_server(self):
        js = (ROOT / "site/theme.js").read_text()
        self.assertIn(f'var D = "{stamp.BASE}"', js)
        self.assertNotRegex(js, r"github\.com/[^\"]*releases/latest/download")

    def test_every_iso_link_size_is_live(self):
        for page in PAGES:
            html = page.read_text()
            links = re.findall(r'<a [^>]*href="([^"]+\.iso)"[^>]*>(.*?)</a>', html)
            self.assertTrue(links, page)
            for href, label in links:
                self.assertTrue(href.startswith(stamp.BASE), href)
                self.assertIn(f'data-iso-size="{href.rsplit("/", 1)[1]}"', label)

    def test_stamp_replaces_known_and_keeps_unknown(self):
        html = '<i data-iso-size="a.iso">1.9&nbsp;GB</i><i data-iso-size="b.iso">2.0&nbsp;GB</i>'
        self.assertEqual(stamp.stamp(html, {"a.iso": 4_160_000_000}),
                         '<i data-iso-size="a.iso">4.2&nbsp;GB</i><i data-iso-size="b.iso">2.0&nbsp;GB</i>')


if __name__ == "__main__":
    unittest.main()
