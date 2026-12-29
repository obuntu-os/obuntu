#!/usr/bin/env python3
"""Design-token lint for the Obuntu shell QML (no display, no Qt needed).

Fails when a panel, overlay or control hard-codes a value that has a design token in
theme/Theme.qml: a hex colour, a font family, a radius / text size / animation time
that equals a token, or Easing.OutCubic. A line (or the line above it) containing
`lint-ok` is exempt, with the reason in the comment (e.g. white over a photo).
The Dock keeps its own thin metrics: its radii and sizes are exempt, colours and fonts are not.
Also checks every shipped theme can meet WCAG AA for text (the shell nudges `muted`).
"""
import glob, re, sys, tomllib, pathlib

ROOT = pathlib.Path(__file__).resolve().parents[1]
QS = ROOT / "overlay/usr/share/obuntu/quickshell"
THEMES = ROOT / "overlay/usr/share/obuntu/themes"
SIZE = {10: "textXs", 11: "textSm", 12: "textMd", 13: "text", 15: "textLg", 20: "textXl"}
RAD = {4: "radiusXs", 6: "radiusSm", 8: "radiusMd", 10: "radius", 14: "radiusLg"}
DUR = {80: "fast", 90: "fast", 100: "fast", 110: "fast", 120: "fast", 140: "fast",
       160: "normal", 180: "normal", 250: "normal", 280: "slow", 300: "slow"}
RULES = [
    (re.compile(r'"#[0-9a-fA-F]{3,8}"'), "hard-coded colour: use Theme.c.* / Theme.onAccent / Theme.onRed", False),
    (re.compile(r'font\.family:\s*"(?:Inter|JetBrains Mono)"'), "hard-coded font: use Theme.font / Theme.mono (they follow the user's pick)", False),
    (re.compile(r'easing\.type:\s*Easing\.OutCubic'), "use easing.type: Theme.easing", False),
    (re.compile(r'Theme\.text(?:Xs|Sm)\s*\+\s*\d'), "off-scale text size: use the next token (textSm / textMd / text)", False),
    (re.compile(r'implicitWidth:\s*(?:300|340|360|380|400|440)\s*(?=[;}\n]|$)'), "panel width: use Theme.panelNarrow / panelW / panelWide", False),
    (re.compile(r'(?<![.\w])radius:\s*(\d+)\s*(?=[;}\n]|$)'), "radius", True),
    (re.compile(r'pixelSize:\s*(\d+)\s*(?=[;}\n]|$)'), "pixelSize", True),
    (re.compile(r'duration:\s*(\d+)\s*(?=[;}\n]|$)'), "duration", False),
]
EXEMPT_FILES = {"UiDescribe.qml", "FocusGuard.qml", "PopupDismiss.qml"}

def lint():
    bad = []
    for f in sorted(glob.glob(str(QS / "*/*.qml"))):
        p = pathlib.Path(f)
        if p.parent.name == "theme" or p.name in EXEMPT_FILES:
            continue
        lines = p.read_text().split("\n")
        for i, line in enumerate(lines):
            if "lint-ok" in line or (i and "lint-ok" in lines[i - 1]):
                continue
            code = line.split("//")[0]
            for rx, msg, dock_exempt in RULES:
                if dock_exempt and p.name == "Dock.qml":
                    continue
                for m in rx.finditer(code):
                    if msg == "radius":
                        n = int(m.group(1))
                        if n in RAD: bad.append((p, i + 1, f"radius: {n} -> Theme.{RAD[n]}"))
                    elif msg == "pixelSize":
                        n = int(m.group(1))
                        if n in SIZE: bad.append((p, i + 1, f"pixelSize: {n} -> Theme.{SIZE[n]}"))
                    elif msg == "duration":
                        n = int(m.group(1))
                        if n in DUR: bad.append((p, i + 1, f"duration: {n} -> Theme.{DUR[n]}"))
                    else:
                        bad.append((p, i + 1, msg))
    return bad

def missing_wayland_import():
    """`w.WlrLayershell` without `import Quickshell.Wayland` is silently undefined (no QML error), which once
    made every Obuntu window anonymous to AI agents. The offscreen smoke tests swap these lines out, so check here."""
    bad = []
    for f in sorted(glob.glob(str(QS / "**/*.qml"), recursive=True)):
        p = pathlib.Path(f)
        code = "\n".join(line.split("//")[0] for line in p.read_text().split("\n"))
        if "WlrLayershell" in code and not re.search(r"^import Quickshell\.Wayland\b", code, re.M):
            bad.append((p, 1, "uses WlrLayershell but does not import Quickshell.Wayland"))
    return bad

def lum(h):
    h = h.lstrip("#"); r, g, b = [int(h[i:i + 2], 16) / 255 for i in (0, 2, 4)]
    f = lambda v: v / 12.92 if v <= 0.03928 else ((v + 0.055) / 1.055) ** 2.4
    return .2126 * f(r) + .7152 * f(g) + .0722 * f(b)

def cr(a, b):
    la, lb = lum(a), lum(b)
    return (max(la, lb) + .05) / (min(la, lb) + .05)

def themes():
    bad = []
    for p in sorted(THEMES.glob("*/colors.toml")):
        c = tomllib.loads(p.read_text())["colors"]
        for pair in (("fg", "bg"), ("fg", "surface")):
            r = cr(c[pair[0]], c[pair[1]])
            if r < 4.5:
                bad.append(f"{p.parent.name}: {pair[0]} on {pair[1]} is {r:.1f}:1 (needs 4.5:1)")
    return bad

def glass():
    """Text on a see-through panel must stay readable whatever is behind it: white behind a dark theme (dimmed by
    the blur's brightness), black behind a light one, both for the panel itself and for a card on it."""
    bad = []
    px = lambda h: [int(h[i:i + 2], 16) for i in (1, 3, 5)]
    over = lambda top, a, under: [t * a + u * (1 - a) for t, u in zip(top, under)]
    hx = lambda c: "#" + "".join(f"{round(v):02x}" for v in c)
    for p in sorted(THEMES.glob("*/theme.toml")):
        info = tomllib.loads(p.read_text())
        g = info.get("glass")
        if not g:
            continue
        c = tomllib.loads((p.parent / "colors.toml").read_text())["colors"]
        dark = info["theme"].get("appearance", "dark") != "light"
        back = [255 * min(1, g["blur_brightness"])] * 3 if dark else [0] * 3
        for where in ("panel_opacity", "bar_opacity"):
            panel = over(px(c["bg"]), g[where], back)
            panel = over([255] * 3, 0.14 * g["edge"], panel)      # GlassRim's sheen at its brightest
            for what, surface in (("panel", panel), ("card", over(px(c["surface"]), g["card_opacity"], panel))):
                for ink in ("fg", "muted"):
                    r = cr(c[ink], hx(surface))
                    if r < 4.5:
                        bad.append(f"{p.parent.name}: {ink} on a {what} ({where}) can drop to {r:.1f}:1 (needs 4.5:1)")
    return bad

def tokens_present():
    t = (QS / "theme/Theme.qml").read_text()
    need = ["space1", "space2", "space3", "space4", "space5", "radiusXs", "radiusMd", "textMd", "textDisplay",
            "controlH", "chipH", "panelNarrow", "panelW", "panelWide", "reduceMotion", "slow", "pulse", "easing", "hoverAlpha", "pressAlpha",
            "function onColor", "onAccent", "reduce_motion"]
    return [f"Theme.qml is missing `{n}`" for n in need if n not in t]

if __name__ == "__main__":
    problems = [f"{p.relative_to(ROOT)}:{n}: {m}" for p, n, m in lint() + missing_wayland_import()] + themes() + glass() + tokens_present()
    if problems:
        print("Design-token lint failed:")
        for x in problems[:60]: print("  -", x)
        if len(problems) > 60: print(f"  ... and {len(problems) - 60} more")
        sys.exit(1)
    print("design tokens ok")
