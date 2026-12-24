#!/usr/bin/env python3
"""Sync Obuntu's 25 canonical themes from overlay/usr/share/obuntu/themes/*/colors.toml
into windows/themes/themes.json so Obuntu Linux and Obuntu for Windows share one
exact source of truth for all 11 palette tokens.

Usage:
  python3 windows/scripts/sync-themes.py           # regenerate windows/themes/themes.json
  python3 windows/scripts/sync-themes.py --check   # exit non-zero if out of sync
"""
from __future__ import annotations

import argparse
import json
import pathlib
import sys

try:
    import tomllib  # Python 3.11+
except ImportError:  # pragma: no cover
    import tomli as tomllib  # type: ignore

REQUIRED_KEYS = (
    "bg",
    "surface",
    "fg",
    "muted",
    "accent",
    "accent2",
    "border",
    "red",
    "green",
    "yellow",
    "cyan",
)


def _hex_luma(hex_color: str) -> float:
    h = hex_color.lstrip("#")
    r, g, b = int(h[0:2], 16) / 255.0, int(h[2:4], 16) / 255.0, int(h[4:6], 16) / 255.0
    return 0.2126 * r + 0.7152 * g + 0.0722 * b


def collect_themes(repo_root: pathlib.Path) -> dict:
    themes_dir = repo_root / "overlay" / "usr" / "share" / "obuntu" / "themes"
    if not themes_dir.is_dir():
        raise FileNotFoundError(f"Canonical Obuntu themes directory missing: {themes_dir}")

    themes: dict[str, dict] = {}
    for entry in sorted(themes_dir.iterdir()):
        colors_file = entry / "colors.toml"
        if not entry.is_dir() or not colors_file.is_file():
            continue
        parsed = tomllib.loads(colors_file.read_text(encoding="utf-8"))
        colors = parsed.get("colors", {})
        missing = [k for k in REQUIRED_KEYS if k not in colors]
        if missing:
            raise ValueError(f"Theme {entry.name} missing required keys: {missing}")

        meta_file = entry / "theme.toml"
        display_name = entry.name.replace("-", " ").title()
        if meta_file.is_file():
            meta = tomllib.loads(meta_file.read_text(encoding="utf-8"))
            display_name = (
                meta.get("name")
                or meta.get("theme", {}).get("name")
                or display_name
            )

        bg_hex = str(colors["bg"]).lower()
        mode = "light" if _hex_luma(bg_hex) > 0.5 else "dark"
        themes[entry.name] = {
            "id": entry.name,
            "name": display_name,
            "mode": mode,
            "colors": {k: str(colors[k]).lower() for k in REQUIRED_KEYS},
        }

    return {
        "_generated_by": "windows/scripts/sync-themes.py",
        "_source": "overlay/usr/share/obuntu/themes/*/colors.toml",
        "default_theme": "obuntu-obsidian",
        "count": len(themes),
        "themes": themes,
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="Fail if windows/themes/themes.json is stale")
    args = parser.parse_args()

    repo_root = pathlib.Path(__file__).resolve().parents[2]
    out_path = repo_root / "windows" / "themes" / "themes.json"
    payload = collect_themes(repo_root)
    rendered = json.dumps(payload, indent=2) + "\n"

    if args.check:
        if not out_path.is_file():
            print(f"MISSING: {out_path}", file=sys.stderr)
            return 1
        current = out_path.read_text(encoding="utf-8")
        if current != rendered:
            print(f"STALE: {out_path} differs from overlay themes. Run: python3 windows/scripts/sync-themes.py", file=sys.stderr)
            return 1
        print(f"OK: {out_path} matches all {payload['count']} Obuntu themes")
        return 0

    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(rendered, encoding="utf-8")
    print(f"Wrote {out_path} ({payload['count']} themes)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
