#!/usr/bin/env python3
"""webapp_icon: which icon a site's page names, and what counts as a picture. No network."""
from __future__ import annotations

import pathlib
import tempfile
import unittest
from unittest import mock

from desktop import webapp_icon as wi

PNG = b"\x89PNG\r\n\x1a\n123"
PAGE = b"""<html><head><link rel="icon" href="/f16.ico" sizes="16x16"><link rel=mask-icon href="/mask.svg">
<link rel="shortcut icon" type="image/svg+xml" href="/v.svg"><LINK REL="apple-touch-icon" href="touch.png"></head>"""


class WebappIcon(unittest.TestCase):
    def test_touch_icon_first_then_svg_then_small_favicon(self):
        self.assertEqual(wi.links(PAGE.decode()), ["touch.png", "/v.svg", "/f16.ico"])

    def test_only_real_pictures_count(self):
        self.assertEqual(wi.kind(PNG), ".png")
        self.assertEqual(wi.kind(b"\x00\x00\x01\x00xx"), ".png")
        self.assertEqual(wi.kind(b'<?xml version="1.0"?><svg/>'), ".svg")
        self.assertEqual(wi.kind(b"<!doctype html><svg>"), "")
        self.assertEqual(wi.kind(b""), "")

    def fetch(self, answers):
        def get(url, _limit):
            if url not in answers:
                raise OSError(url)
            return answers[url]
        with tempfile.TemporaryDirectory() as t, mock.patch.object(wi, "get", side_effect=get):
            out = wi.fetch("https://a.example/app", pathlib.Path(t) / "x" / "slug")
            return (out.name, out.read_bytes()) if out else None

    def test_named_icon_is_found_relative_to_where_the_page_ended_up(self):
        self.assertEqual(self.fetch({"https://a.example/app": (PAGE, "https://b.example/in/"),
                                     "https://b.example/in/touch.png": (PNG, "")}), ("slug.png", PNG))

    def test_error_pages_are_skipped_and_the_fixed_address_is_tried(self):
        self.assertEqual(self.fetch({"https://a.example/app": (b"<html>", "https://a.example/app"),
                                     "https://a.example/apple-touch-icon.png": (b"<html>not found", ""),
                                     "https://a.example/favicon.ico": (b"\0\0\1\0i", "")}), ("slug.png", b"\0\0\1\0i"))
        self.assertIsNone(self.fetch({}))

    def test_other_schemes_are_refused(self):
        with self.assertRaises(ValueError):
            wi.get("file:///etc/passwd", 10)


if __name__ == "__main__":
    unittest.main()
