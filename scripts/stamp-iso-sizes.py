#!/usr/bin/env python3
"""Write the real size of each published ISO into the built site.

Usage: stamp-iso-sizes.py SITE_DIR

Fills every <... data-iso-size="FILE">...</...> from the Content-Length of
https://assets.obuntu.dev/iso/latest/FILE. A size that can't be read is left as
it is and reported, so an outage never blocks the site build.
"""
import pathlib
import re
import sys
import urllib.request

BASE = "https://assets.obuntu.dev/iso/latest/"
TAG = re.compile(r'(data-iso-size="([^"]+)">)[^<]*(<)')


def human(size: int) -> str:
    return f"{size / 1e9:.1f}&nbsp;GB"


def remote_size(name: str) -> int:
    req = urllib.request.Request(BASE + name, method="HEAD", headers={"User-Agent": "obuntu-site-build"})
    with urllib.request.urlopen(req, timeout=20) as res:
        return int(res.headers["Content-Length"])


def stamp(html: str, sizes: dict) -> str:
    return TAG.sub(lambda m: f"{m[1]}{human(sizes[m[2]])}{m[3]}" if m[2] in sizes else m[0], html)


def main() -> int:
    pages = {p: p.read_text(encoding="utf-8") for p in pathlib.Path(sys.argv[1]).rglob("*.html")}
    sizes = {}
    for name in sorted({m[2] for html in pages.values() for m in TAG.finditer(html)}):
        try:
            sizes[name] = remote_size(name)
            print(f"{name}: {sizes[name]} bytes")
        except (OSError, TypeError, ValueError) as err:
            print(f"WARNING: size of {name} not updated: {err}", file=sys.stderr)
    for path, html in pages.items():
        new = stamp(html, sizes)
        if new != html:
            path.write_text(new, encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main())
