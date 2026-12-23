#!/usr/bin/env python3
"""Site downloads point at the right server, sizes and versions update themselves, and search data is sound."""
import importlib.util
import json
import pathlib
import re
import unittest
from html import unescape

ROOT = pathlib.Path(__file__).resolve().parent.parent
spec = importlib.util.spec_from_file_location("stamp", ROOT / "scripts" / "stamp-site.py")
stamp = importlib.util.module_from_spec(spec)
spec.loader.exec_module(stamp)
PAGES = [ROOT / "site/download/index.html"]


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

    def test_version_is_stamped(self):
        self.assertEqual(stamp.stamp_version('<b data-obuntu-version>1.0.0</b> "softwareVersion": "1.0.0"', "2.3.4"),
                         '<b data-obuntu-version>2.3.4</b> "softwareVersion": "2.3.4"')

    def test_search_data(self):
        """Unique titles, sane lengths, real share cards, valid structured data, canonical pages in the sitemap."""
        sitemap = (ROOT / "site/sitemap.xml").read_text()
        titles = set()
        for page in sorted((ROOT / "site").glob("**/index.html")):
            rel = page.relative_to(ROOT / "site").parent.as_posix()
            url = "https://obuntu.dev/" + ("" if rel == "." else rel + "/")
            html = page.read_text()
            with self.subTest(page=rel):
                title = unescape(re.search(r"<title>(.*?)</title>", html)[1])
                desc = unescape(re.search(r'<meta name="description" content="([^"]*)"', html)[1])
                self.assertNotIn(title, titles)
                titles.add(title)
                self.assertLessEqual(len(title), 62)
                self.assertTrue(70 <= len(desc) <= 175, len(desc))
                self.assertEqual(html.count("<h1"), 1)
                card = re.search(r'property="og:image" content="https://obuntu\.dev/([^"]+)"', html)[1]
                self.assertTrue((ROOT / "site" / card).is_file(), card)
                for block in re.findall(r'<script type="application/ld\+json">(.*?)</script>', html, re.S):
                    json.loads(block)
                canonical = re.search(r'rel="canonical" href="([^"]+)"', html)[1]
                self.assertEqual(f"<loc>{url}</loc>" in sitemap, canonical == url)

    def test_google_ownership_proof_stays(self):
        """Search Console drops the site if the tag or the file goes away."""
        self.assertRegex((ROOT / "site/index.html").read_text(), r'<meta name="google-site-verification" content="[\w-]{43}">')
        name = "googleabf537489c67afd3.html"
        self.assertEqual((ROOT / "site" / name).read_text(), f"google-site-verification: {name}")
        self.assertIn(name, (ROOT / "scripts/build-site.sh").read_text())

    def test_licence_is_named_as_in_the_licence_file(self):
        """Obuntu itself is MITNC-1.0, which is not plain MIT and does not meet the open source definition."""
        self.assertIn("MITNC-1.0", (ROOT / "LICENSE").read_text()[:200])
        for page in [ROOT / "README.md", ROOT / "site/404.html", *(ROOT / "site").glob("**/index.html")]:
            text = page.read_text()
            self.assertNotRegex(text, r"(?i)obuntu is (free and )?open source|MIT Licen[cs]e\b", page)

    def test_fonts_reach_visitors(self):
        """/fonts/ is cached for a year, so only font files may live there, never the stylesheet that lists them."""
        site = ROOT / "site"
        self.assertEqual([f.name for f in (site / "fonts").iterdir() if f.suffix not in (".woff2", ".txt")], [])
        css = (site / "fonts.css").read_text()
        for src in re.findall(r"url\(([^)]+)\)", css):
            self.assertTrue((site / src).is_file(), src)
        for family in ("Onest", "Geologica", "Martian Mono"):
            self.assertIn(f"font-family: '{family}'", css)
        for page in [site / "404.html", *site.glob("**/index.html")]:
            href = re.search(r'<link rel="stylesheet" href="([^"]*fonts[^"]*)"', page.read_text())[1]
            target = site / href.lstrip("/") if href.startswith("/") else (page.parent / href).resolve()
            self.assertEqual(target, site / "fonts.css", page)
        self.assertIn("site/fonts.css", (ROOT / "scripts/build-site.sh").read_text())


if __name__ == "__main__":
    unittest.main()
