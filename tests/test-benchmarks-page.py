#!/usr/bin/env python3
"""The public speed tests page matches docs/benchmarks and obuntu-bench.py, and refuses bad reports."""
import importlib.util
import json
import pathlib
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
sys.dont_write_bytecode = True
s = importlib.util.spec_from_file_location("benchmarks_page", ROOT / "scripts/benchmarks-page.py")
P = importlib.util.module_from_spec(s)
s.loader.exec_module(P)

subprocess.run([sys.executable, ROOT / "scripts/benchmarks-page.py", "--check"], check=True)
good = json.loads(next((ROOT / "docs/benchmarks").glob("*.json")).read_text(encoding="utf-8"))
P.validate(good)

bad_cases = [
    {"schema": 2},
    {"checked": "soon"},
    {"machine": {**good["machine"], "maker": "<b>x"}},
    {"machine": {**good["machine"], "model": ""}},
    {"results": {**good["results"], "desktop": {**good["results"]["desktop"], "components_mb": {"secret-user-app": 10.0}}}},
    {"results": {**good["results"], "disk": {**good["results"]["disk"], "write_sync_mbs": -5}}},
]
for change in bad_cases:
    try:
        P.validate({**good, **change})
    except ValueError:
        continue
    sys.exit(f"accepted a bad benchmark report: {change}")

r = P.validate({**good, "extra": "drop-me", "note": "<script>alert(1)</script>AC power"})
block = P.page_block([{**r, "id": "x"}])
assert "extra" not in r and "<script" not in block
print("ok: benchmarks page")
