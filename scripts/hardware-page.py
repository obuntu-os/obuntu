#!/usr/bin/env python3
"""The public hardware page, made from the reports in docs/hardware/*.json.

    python3 scripts/hardware-page.py              write site/hardware/index.html
    python3 scripts/hardware-page.py --check      exit 1 when the page is out of date or a report is not valid
    python3 scripts/hardware-page.py add FILE|-   check one shared report (JSON, or the text of a GitHub issue) and add it
"""
import html
import importlib.util
import json
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
DIR, PAGE = ROOT / "docs/hardware", ROOT / "site/hardware/index.html"
START, END = "<!-- hardware:start -->", "<!-- hardware:end -->"
spec = importlib.util.spec_from_file_location("hwcheck", ROOT / "overlay/usr/local/lib/obuntu/system/hwcheck.py")
sys.dont_write_bytecode = True
H = importlib.util.module_from_spec(spec)
spec.loader.exec_module(H)
TEXT = {"maker": 60, "model": 60, "processor": 90, "system": 60, "kernel": 12}
esc = html.escape


def validate(r: object) -> dict:
    """Reports come from strangers: keep only known fields, short and plain."""
    if not isinstance(r, dict) or r.get("schema") != 1 or not isinstance(r.get("parts"), dict):
        raise ValueError("this is not a hardware report")
    out = {"schema": 1}
    for k, n in TEXT.items():
        v = r.get(k, "")
        if not isinstance(v, str) or len(v) > n or H.clean(v, n) != v.strip():
            raise ValueError(f"{k} is not valid: {str(v)[:60]!r}")
        out[k] = v.strip()
    if not out["maker"] or not out["model"] or out["model"] == "Unknown":
        raise ValueError("the make or model is missing")
    out["kind"] = r["kind"] if r.get("kind") in ("laptop", "desktop") else "desktop"
    out["memory_gb"] = r["memory_gb"] if isinstance(r.get("memory_gb"), int) and 0 < r["memory_gb"] < 10000 else 0
    if not re.fullmatch(r"20\d\d-\d\d-\d\d", str(r.get("checked"))):
        raise ValueError("the date is not valid")
    out["checked"], out["parts"] = r["checked"], {}
    for k in H.PARTS:
        p = r["parts"].get(k)
        if p is None:
            continue
        if not isinstance(p, dict) or p.get("status") not in H.STATUS:
            raise ValueError(f"{k} has no valid status")
        q = {"status": p["status"]}
        for f, n in (("note", 160), ("chip", 200), ("driver", 60)):
            if p.get(f):
                q[f] = re.sub(r"[^\w .,:;'+()/&\[\]-]", "", str(p[f]))[:n]
        if p.get("by") == "person":
            q["by"] = "person"
        out["parts"][k] = q
    return out


def slug(r: dict) -> str:
    return re.sub(r"[^a-z0-9]+", "-", f"{r['maker']} {r['model']}".lower()).strip("-")[:80]


def reports() -> list[dict]:
    out = []
    for f in sorted(DIR.glob("*.json")):
        r = validate(json.loads(f.read_text(encoding="utf-8")))
        if slug(r) != f.stem:
            sys.exit(f"hardware: {f.name} should be called {slug(r)}.json")
        out.append({**r, "id": f.stem})
    return sorted(out, key=lambda r: (r["maker"].lower(), r["model"].lower()))


def verdict(r: dict) -> str:
    bad = [H.PARTS[k] for k, p in r["parts"].items() if p["status"] in ("no", "partly")]
    todo = sum(p["status"] == "untested" for p in r["parts"].values())
    low = lambda xs: ", ".join(x if x.startswith(("Wi-Fi", "Bluetooth", "Secure")) else x[0].lower() + x[1:] for x in xs)
    return ("Everything that was tried works" if not bad else "Works, except: " + low(bad)) + (f". {todo} parts not tried yet" if todo > 1 else ". One part not tried yet" if todo else "") + "."


def page_block(rs: list[dict]) -> str:
    n = len(rs)
    out = [START, f'<p class="hw-count" id="hw-count">{n} {"computer" if n == 1 else "computers"} so far.</p>']
    for r in rs:
        rows = []
        for k, p in r["parts"].items():
            if p["status"] == "absent":
                continue
            more = ". ".join(esc(x) for x in (p.get("note"), p.get("chip")) if x)
            rows.append(f'<li><span class="hw-s hw-{p["status"]}">{H.STATUS[p["status"]]}</span><span><b>{esc(H.PARTS[k])}</b>{f"<small>{more}</small>" if more else ""}</span></li>')
        facts = ", ".join(esc(x) for x in (r["processor"], f"{r['memory_gb']} GB memory" if r["memory_gb"] else "", r["system"], f"Linux {r['kernel']}" if r["kernel"] else "") if x)
        out.append(f'<details class="hw" id="{r["id"]}" data-find="{esc((r["maker"] + " " + r["model"] + " " + r["processor"]).lower())}"{" open" if n <= 3 else ""}><summary><h2>{esc(r["maker"])} {esc(r["model"])}</h2><p>{esc(verdict(r))}</p></summary>'
                   f'<p class="hw-facts">{facts}. Checked on {r["checked"]}.</p><ul class="hw-parts">{"".join(rows)}</ul></details>')
    return "\n".join(out + [END])


def build(rs: list[dict]) -> str:
    s = PAGE.read_text(encoding="utf-8")
    a, b = s.index(START), s.index(END) + len(END)
    return s[:a] + page_block(rs) + s[b:]


def add(src: str) -> None:
    t = sys.stdin.read() if src == "-" else pathlib.Path(src).read_text(encoding="utf-8")
    m = re.search(r"```json\s*(\{.*?\})\s*```", t, re.S)
    r = validate(json.loads(m[1] if m else t))
    f = DIR / f"{slug(r)}.json"
    if f.exists():
        old = validate(json.loads(f.read_text(encoding="utf-8")))
        if old["checked"] > r["checked"]:
            sys.exit(f"hardware: {f.name} already has a newer report")
        for k, p in old["parts"].items():                 # don't lose what somebody tried before
            if p["status"] in ("works", "partly", "no") and r["parts"].get(k, {}).get("status") == "untested":
                r["parts"][k] = p
    f.write_text(json.dumps(r, indent=1, ensure_ascii=False) + "\n", encoding="utf-8")
    print(f"{f.relative_to(ROOT)}: {verdict(r)}")


if __name__ == "__main__":
    a = sys.argv[1:]
    try:
        if a[:1] == ["add"] and len(a) == 2:
            add(a[1])
        new = build(reports())
    except (ValueError, OSError) as e:
        sys.exit(f"hardware: {e}")
    if a[:1] == ["--check"]:
        if new != PAGE.read_text(encoding="utf-8"):
            sys.exit("hardware: the page is out of date. Run: python3 scripts/hardware-page.py")
        print("hardware: up to date")
    else:
        PAGE.write_text(new, encoding="utf-8")
