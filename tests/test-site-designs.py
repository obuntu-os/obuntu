#!/usr/bin/env python3
"""Every page has the same look: it loads design.js and design.css (last, so it wins),
has the shared menu with the same links, and the site build ships both files."""
import pathlib
import re

SITE = pathlib.Path(__file__).resolve().parent.parent / "site"
pages = [p for p in sorted(SITE.rglob("*.html")) if not p.name.startswith("google")]
menus = {}
for page in pages:
    html, name = page.read_text(encoding="utf-8"), str(page.relative_to(SITE))
    head = html.split("</head>")[0]
    up = "/" if name == "404.html" else "../" * (len(page.relative_to(SITE).parts) - 1)
    assert f'<script src="{up}design.js"></script>' in head, f"{name}: design.js is not loaded in <head>"
    assert head.index("theme-color") < head.index("design.js"), f"{name}: design.js must come after theme-color"
    assert re.findall(r'<link rel="stylesheet" href="([^"]+)"', head)[-1] == f"{up}design.css", f"{name}: design.css must be the last stylesheet"
    assert "<footer" not in html or 'about/">About</a>' in html.split("<footer")[1], f"{name}: no About link in the footer"
    if name == "try/index.html":  # has its own bar above the live desktop
        continue
    menu = re.search(r'<nav class="top".*?</nav>', html, re.S)
    assert menu and 'class="menu"' in menu[0], f"{name}: no shared menu"
    menus[name] = [h[len(up):] for h in re.findall(r'<a (?:class="get" )?href="([^"]+)"', menu[0].split('id="site-links"')[1])]
assert len({tuple(m) for m in menus.values()}) == 1, f"menus differ: {menus}"
js, css = (SITE / "design.js").read_text(encoding="utf-8"), (SITE / "design.css").read_text(encoding="utf-8")
assert "prefers-color-scheme: dark" in js and 'toggle("dark"' in js and "html.dark{" in css, "dark mode does not follow the system"
for name in ("hero-light.svg", "hero-dark.svg"):
    svg = (SITE / "img" / name).read_text(encoding="utf-8")
    assert name in css and "<image" not in svg and "<rect" not in svg, f"{name}: must be used, all vector, and without a background"
for picture in set(re.findall(r"url\((img/[^)]+)\)", css)):
    assert (SITE / picture).is_file(), f"design.css uses {picture}, which does not exist"
build = (SITE.parent / "scripts/build-site.sh").read_text(encoding="utf-8")
assert "site/design.css" in build and "site/design.js" in build, "build-site.sh does not ship the design files"
print(f"ok: {len(pages)} pages share one design")
