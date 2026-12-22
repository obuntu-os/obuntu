#!/usr/bin/env python3
"""Write the real ISO sizes and the current Obuntu version into the built site.

Usage: stamp-site.py SITE_DIR

The version comes from overlay/etc/obuntu/release (kept current by release-please) and goes into
every <... data-obuntu-version>...</...> and "softwareVersion" in the structured data.

Fills every <... data-iso-size="FILE">...</...> from the Content-Length of
https://assets.obuntu.dev/iso/latest/FILE. A size that can't be read is left as
it is and reported, so an outage never blocks the site build.
"""
import pathlib
import re
import sys
import urllib.request

BASE = "https://assets.obuntu.dev/iso/latest/"
RELEASE = pathlib.Path(__file__).resolve().parent.parent / "overlay/etc/obuntu/release"
TAG = re.compile(r'(data-iso-size="([^"]+)">)[^<]*(<)')


def human(size: int) -> str:
    return f"{size / 1e9:.1f}&nbsp;GB"


def remote_size(name: str) -> int:
    req = urllib.request.Request(BASE + name, method="HEAD", headers={"User-Agent": "obuntu-site-build"})
    with urllib.request.urlopen(req, timeout=20) as res:
        return int(res.headers["Content-Length"])


def stamp(html: str, sizes: dict) -> str:
    return TAG.sub(lambda m: f"{m[1]}{human(sizes[m[2]])}{m[3]}" if m[2] in sizes else m[0], html)


def stamp_version(html: str, version: str) -> str:
    html = re.sub(r"(data-obuntu-version>)[^<]*(<)", rf"\g<1>{version}\g<2>", html)
    return re.sub(r'("softwareVersion": ")[^"]*', rf"\g<1>{version}", html)


def main() -> int:
    version = re.search(r'^OBUNTU_VERSION="([^"]+)"', RELEASE.read_text(encoding="utf-8"), re.M)[1]
    pages = {p: p.read_text(encoding="utf-8") for p in pathlib.Path(sys.argv[1]).rglob("*.html")}
    sizes = {}
    for name in sorted({m[2] for html in pages.values() for m in TAG.finditer(html)}):
        try:
            sizes[name] = remote_size(name)
            print(f"{name}: {sizes[name]} bytes")
        except (OSError, TypeError, ValueError) as err:
            print(f"WARNING: size of {name} not updated: {err}", file=sys.stderr)
    for path, html in pages.items():
        new = stamp_version(stamp(html, sizes), version)
        if new != html:
            path.write_text(new, encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main())
