#!/usr/bin/env python3
"""A web app's own icon, from the site itself (never from an icon service).

  webapp_icon.py URL STEM     saves STEM.png / STEM.svg and prints its path; exit 1 when the site has none

First what the page names in its <link rel="icon"> / apple-touch-icon lines, then the usual fixed addresses.
"""
from __future__ import annotations

import html.parser
import pathlib
import re
import sys
import urllib.parse
import urllib.request

AGENT = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0 Safari/537.36"
FIXED = ("/apple-touch-icon.png", "/apple-touch-icon-precomposed.png", "/favicon.svg", "/favicon.ico")
PAGE_MAX, ICON_MAX = 600_000, 2_000_000


class _Links(html.parser.HTMLParser):
    def __init__(self) -> None:
        super().__init__()
        self.found: list[tuple[int, str]] = []

    def handle_starttag(self, tag: str, attrs: list[tuple[str, str | None]]) -> None:
        a = {k: v or "" for k, v in attrs}
        rel = a.get("rel", "").lower().split()
        if tag != "link" or not a.get("href") or "mask-icon" in rel or not ({"icon", "apple-touch-icon"} & set(rel)):
            return
        sizes = [int(n) for n in re.findall(r"(\d+)x\d+", a.get("sizes", ""))]
        svg = a.get("type", "") == "image/svg+xml" or a["href"].split("?")[0].endswith(".svg")
        # a touch icon is a full, square app icon; favicons are often a bare mark
        size = max(sizes, default=180 if "apple-touch-icon" in rel else 128 if svg else 16)
        self.found.append((size + (1000 if "apple-touch-icon" in rel else 0), a["href"]))


def links(page: str) -> list[str]:
    """Icon addresses the page names, best first."""
    p = _Links()
    p.feed(page)
    return [href for _, href in sorted(p.found, key=lambda x: -x[0])]


def kind(data: bytes) -> str:
    """The file ending for a real picture, or "" (sites answer a missing icon with a web page)."""
    if data.startswith((b"\x89PNG", b"\x00\x00\x01\x00")):
        return ".png"           # Qt looks at the content, so an .ico is fine under this name
    head = data[:600].lstrip(b"\xef\xbb\xbf \t\r\n").lower()
    return ".svg" if head.startswith((b"<svg", b"<?xml", b"<!--")) and b"<svg" in data[:4000].lower() else ""


def get(url: str, limit: int) -> tuple[bytes, str]:
    if urllib.parse.urlsplit(url).scheme not in ("http", "https"):
        raise ValueError(url)
    with urllib.request.urlopen(urllib.request.Request(url, headers={"User-Agent": AGENT}), timeout=6) as r:
        data = r.read(limit + 1)
        return (data[:limit], r.geturl())


def fetch(url: str, stem: pathlib.Path) -> pathlib.Path | None:
    base, named = url, []
    try:
        page, base = get(url, PAGE_MAX)
        named = links(page.decode("utf-8", "replace"))
    except (OSError, ValueError):
        pass
    fixed = [urllib.parse.urljoin(u, f) for u in dict.fromkeys((url, base)) for f in FIXED]
    for icon in dict.fromkeys([urllib.parse.urljoin(base, h) for h in named[:6]] + fixed):
        try:
            data, _ = get(icon, ICON_MAX)
        except (OSError, ValueError):
            continue
        if kind(data) and len(data) < ICON_MAX:
            out = stem.with_name(stem.name + kind(data))
            out.parent.mkdir(parents=True, exist_ok=True)
            tmp = out.with_name(out.name + ".tmp")
            tmp.write_bytes(data)
            tmp.replace(out)
            return out
    return None


def main() -> int:
    if len(sys.argv) != 3:
        print(__doc__, file=sys.stderr)
        return 2
    out = fetch(sys.argv[1], pathlib.Path(sys.argv[2]))
    if out:
        print(out)
    return 0 if out else 1


if __name__ == "__main__":
    sys.exit(main())
