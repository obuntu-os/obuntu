#!/usr/bin/env python3
"""The public hardware page matches docs/hardware, every report is valid, and bad reports are refused."""
import importlib.util
import json
import pathlib
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
sys.dont_write_bytecode = True
s = importlib.util.spec_from_file_location("page", ROOT / "scripts/hardware-page.py")
P = importlib.util.module_from_spec(s)
s.loader.exec_module(P)
subprocess.run([sys.executable, ROOT / "scripts/hardware-page.py", "--check"], check=True)
good = json.loads(next((ROOT / "docs/hardware").glob("*.json")).read_text())
P.validate(good)
for change in ({"schema": 2}, {"maker": "<b>x"}, {"maker": ""}, {"model": "x" * 99}, {"checked": "soon"}, {"parts": []}, {"parts": {"wifi": {"status": "great"}}}, {"processor": 5}):
    try:
        P.validate({**good, **change})
    except ValueError:
        continue
    sys.exit(f"accepted a bad report: {change}")
r = P.validate({**good, "extra": "x", "parts": {**good["parts"], "wifi": {"status": "works", "note": "<img src=x onerror=1>", "mac": "aa"}, "bomb": {"status": "works"}}})
block = P.page_block([{**r, "id": "x"}])
assert "extra" not in r and "bomb" not in r["parts"] and "mac" not in r["parts"]["wifi"] and "<img" not in block
print("ok: hardware page")
