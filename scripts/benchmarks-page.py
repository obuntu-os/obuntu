#!/usr/bin/env python3
"""The public speed tests page, made from docs/benchmarks/*.json and overlay/.../speedbench.py.

    python3 scripts/benchmarks-page.py              write site/benchmarks/index.html and copy obuntu-bench.py
    python3 scripts/benchmarks-page.py --check      exit 1 when the page, script copy, or any report is out of date/invalid
    python3 scripts/benchmarks-page.py add FILE|-   validate one shared report (JSON or GitHub issue text) and add it
"""
import html
import importlib.util
import json
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
DIR = ROOT / "docs/benchmarks"
PAGE = ROOT / "site/benchmarks/index.html"
SRC_SCRIPT = ROOT / "overlay/usr/local/lib/obuntu/system/speedbench.py"
PUB_SCRIPT = ROOT / "site/benchmarks/obuntu-bench.py"
START, END = "<!-- benchmarks:start -->", "<!-- benchmarks:end -->"

spec = importlib.util.spec_from_file_location("speedbench", SRC_SCRIPT)
sys.dont_write_bytecode = True
B = importlib.util.module_from_spec(spec)
spec.loader.exec_module(B)

TEXT_LIMITS = {
    "maker": 60, "model": 60, "processor": 90,
    "system": 60, "desktop": 40, "kernel": 12,
}
esc = html.escape


def _num(v: object, lo: float, hi: float, name: str) -> float:
    if isinstance(v, bool) or not isinstance(v, (int, float)) or not (lo <= float(v) <= hi):
        raise ValueError(f"{name} is not a valid number: {v!r}")
    return round(float(v), 2)


def validate(r: object) -> dict:
    """Reports come from strangers: keep only known fields, bounded numbers, plain text."""
    if not isinstance(r, dict) or r.get("schema") != 1:
        raise ValueError("this is not a speed test report")
    if not re.fullmatch(r"20\d\d-\d\d-\d\d", str(r.get("checked"))):
        raise ValueError("the date is not valid")
    mi = r.get("machine")
    res = r.get("results")
    if not isinstance(mi, dict) or not isinstance(res, dict):
        raise ValueError("machine or results block is missing")

    out_m: dict = {}
    for k, n in TEXT_LIMITS.items():
        v = mi.get(k, "")
        if not isinstance(v, str) or len(v) > n or B.clean(v, n) != v.strip():
            raise ValueError(f"machine.{k} is not valid: {str(v)[:60]!r}")
        out_m[k] = v.strip()
    if not out_m["maker"] or not out_m["model"] or out_m["model"] == "Unknown":
        raise ValueError("the make or model is missing")
    out_m["threads"] = int(_num(mi.get("threads", 0), 0, 2048, "machine.threads"))
    out_m["memory_gb"] = int(_num(mi.get("memory_gb", 0), 0, 10000, "machine.memory_gb"))

    out_r: dict = {}
    boot = res.get("boot") or {}
    if not isinstance(boot, dict):
        raise ValueError("results.boot must be an object")
    out_b: dict = {}
    for k in ("firmware_s", "loader_s", "kernel_s", "initrd_s", "userspace_s", "graphical_userspace_s", "kernel_to_desktop_s", "total_s"):
        if k in boot:
            out_b[k] = _num(boot[k], 0.0, 3600.0, f"boot.{k}")
    if boot.get("disk_encrypted") is True:
        out_b["disk_encrypted"] = True
    out_r["boot"] = out_b

    desk = res.get("desktop")
    if not isinstance(desk, dict):
        raise ValueError("results.desktop is missing")
    out_d: dict = {
        "desktop_pss_mb": _num(desk.get("desktop_pss_mb"), 0.0, 100000.0, "desktop.desktop_pss_mb"),
        "desktop_processes": int(_num(desk.get("desktop_processes"), 0, 1000, "desktop.desktop_processes")),
        "components_mb": {},
        "system_used_mb": int(_num(desk.get("system_used_mb"), 0, 10_000_000, "desktop.system_used_mb")),
        "system_total_mb": int(_num(desk.get("system_total_mb"), 0, 10_000_000, "desktop.system_total_mb")),
    }
    comps = desk.get("components_mb") or {}
    if not isinstance(comps, dict):
        raise ValueError("desktop.components_mb must be an object")
    for name, val in list(comps.items())[:10]:
        if not isinstance(name, str) or not B.is_desktop_proc(name):
            raise ValueError(f"disallowed desktop component name: {name!r}")
        out_d["components_mb"][name] = _num(val, 0.0, 100000.0, f"components_mb.{name}")
    if "zram_used_mb" in desk:
        out_d["zram_used_mb"] = int(_num(desk["zram_used_mb"], 0, 10_000_000, "desktop.zram_used_mb"))
    if "desktop_idle_cpu_pct" in desk:
        out_d["desktop_idle_cpu_pct"] = _num(desk["desktop_idle_cpu_pct"], 0.0, 10000.0, "desktop.desktop_idle_cpu_pct")
    out_r["desktop"] = out_d

    files = res.get("files")
    if not isinstance(files, dict):
        raise ValueError("results.files is missing")
    out_r["files"] = {
        "file_count": int(_num(files.get("file_count"), 1, 100000, "files.file_count")),
        "create_ms": _num(files.get("create_ms"), 0.0, 600000.0, "files.create_ms"),
        "list_stat_median_ms": _num(files.get("list_stat_median_ms"), 0.0, 600000.0, "files.list_stat_median_ms"),
        "files_per_sec": int(_num(files.get("files_per_sec"), 1, 100_000_000, "files.files_per_sec")),
    }

    disk = res.get("disk")
    if not isinstance(disk, dict):
        raise ValueError("results.disk is missing")
    out_dk: dict = {
        "size_mb": int(_num(disk.get("size_mb"), 1, 4096, "disk.size_mb")),
        "write_sync_mbs": _num(disk.get("write_sync_mbs"), 0.1, 100000.0, "disk.write_sync_mbs"),
        "read_cached_mbs": _num(disk.get("read_cached_mbs"), 0.1, 200000.0, "disk.read_cached_mbs"),
    }
    if disk.get("filesystem"):
        fs = B.clean(str(disk["filesystem"]), 20)
        if not fs:
            raise ValueError("disk.filesystem is not valid")
        out_dk["filesystem"] = fs
    out_r["disk"] = out_dk

    cpu = res.get("cpu_ref")
    if not isinstance(cpu, dict):
        raise ValueError("results.cpu_ref is missing")
    out_r["cpu_ref"] = {
        "sha256_mbs": _num(cpu.get("sha256_mbs"), 0.1, 100000.0, "cpu_ref.sha256_mbs"),
        "zlib_mbs": _num(cpu.get("zlib_mbs"), 0.1, 100000.0, "cpu_ref.zlib_mbs"),
    }

    tools = res.get("tools")
    if tools is not None:
        if not isinstance(tools, dict):
            raise ValueError("results.tools must be an object")
        out_t = {}
        for k in ("obuntu_mem_ms", "obuntu_hwcheck_ms"):
            if k in tools:
                out_t[k] = _num(tools[k], 0.1, 60000.0, f"tools.{k}")
        if out_t:
            out_r["tools"] = out_t

    out = {"schema": 1, "checked": r["checked"], "machine": out_m, "results": out_r}
    if r.get("note"):
        out["note"] = re.sub(r"[^\w .,:;'+()/&\[\]-]", "", str(r["note"]))[:220]
    return out


def slug(r: dict) -> str:
    mi = r["machine"]
    return re.sub(r"[^a-z0-9]+", "-", f"{mi['maker']} {mi['model']}".lower()).strip("-")[:80]


def reports() -> list[dict]:
    out = []
    for f in sorted(DIR.glob("*.json")):
        r = validate(json.loads(f.read_text(encoding="utf-8")))
        if slug(r) != f.stem:
            sys.exit(f"benchmarks: {f.name} should be called {slug(r)}.json")
        out.append({**r, "id": f.stem})
    return sorted(out, key=lambda r: (r["machine"]["maker"].lower(), r["machine"]["model"].lower()))


def page_block(rs: list[dict]) -> str:
    n = len(rs)
    out = [START, f'<p class="bm-count">{n} {"computer" if n == 1 else "computers"} measured so far.</p>']
    for r in rs:
        mi, res = r["machine"], r["results"]
        boot, desk, files, disk, cpu = res["boot"], res["desktop"], res["files"], res["disk"], res["cpu_ref"]
        tools = res.get("tools") or {}

        facts = ", ".join(esc(x) for x in (
            mi["processor"],
            f"{mi['threads']} threads" if mi["threads"] else "",
            f"{mi['memory_gb']} GB memory" if mi["memory_gb"] else "",
            mi["system"],
            f"Linux {mi['kernel']}" if mi["kernel"] else "",
        ) if x)

        cards = []
        if "kernel_to_desktop_s" in boot:
            sub = f"Kernel {boot.get('kernel_s', '?')} s + userspace {boot.get('graphical_userspace_s', boot.get('userspace_s', '?'))} s"
            if boot.get("disk_encrypted") and "initrd_s" in boot:
                sub += f" (initrd {boot['initrd_s']} s includes disk password)"
            cards.append(("Boot to desktop", f"{boot['kernel_to_desktop_s']} s", sub))
        top_comps = ", ".join(f"{esc(k)} {v} MB" for k, v in list(desk["components_mb"].items())[:4])
        cards.append(("Desktop memory", f"{desk['desktop_pss_mb']} MB", f"PSS across {desk['desktop_processes']} processes: {top_comps}"))
        if "desktop_idle_cpu_pct" in desk:
            cards.append(("Idle desktop CPU", f"{desk['desktop_idle_cpu_pct']}%", "Of one CPU core over a 2-second window"))
        cards.append(("List 2,000 files", f"{files['list_stat_median_ms']} ms", f"Median scandir + stat ({files['files_per_sec']:,} files/s)"))
        fs = f" on {esc(disk['filesystem'])}" if disk.get("filesystem") else ""
        cards.append(("Synced disk write", f"{disk['write_sync_mbs']} MB/s", f"{disk['size_mb']} MiB incompressible{fs}; cached read {disk['read_cached_mbs']} MB/s"))
        cards.append(("CPU reference (1 core)", f"{cpu['sha256_mbs']} MB/s", f"SHA-256; zlib compression {cpu['zlib_mbs']} MB/s"))
        if tools:
            names = {"obuntu_mem_ms": "obuntu-mem", "obuntu_hwcheck_ms": "obuntu-hardware"}
            tline = ", ".join(f"{names.get(k, k)} {v} ms" for k, v in tools.items())
            cards.append(("Obuntu checks", f"{next(iter(tools.values()))} ms", tline))

        grid = "".join(
            f'<div class="bm-card"><span class="bm-k">{esc(k)}</span><strong class="bm-v">{esc(v)}</strong><small>{esc(s)}</small></div>'
            for k, v, s in cards
        )
        note_html = f'<p class="bm-note">{esc(r["note"])}</p>' if r.get("note") else ""
        sys_ram = f"Whole system at time of run: {desk['system_used_mb']:,} / {desk['system_total_mb']:,} MB used (includes open apps)"
        if desk.get("zram_used_mb"):
            sys_ram += f", {desk['zram_used_mb']:,} MB in ZRAM"
        out.append(
            f'<article class="bm-run" id="{esc(r["id"])}">'
            f'<h2>{esc(mi["maker"])} {esc(mi["model"])} <span class="bm-de">{esc(mi["desktop"])}</span></h2>'
            f'<p class="bm-facts">{facts}. Measured on {esc(r["checked"])}.</p>'
            f'<div class="bm-grid">{grid}</div>'
            f'<p class="bm-sys">{esc(sys_ram)}.</p>'
            f'{note_html}</article>'
        )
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
    f.write_text(json.dumps(r, indent=1, ensure_ascii=False) + "\n", encoding="utf-8")
    print(f"{f.relative_to(ROOT)}: {B.summary_line(r)}")


if __name__ == "__main__":
    a = sys.argv[1:]
    try:
        if a[:1] == ["add"] and len(a) == 2:
            add(a[1])
        new = build(reports())
        src_bytes = SRC_SCRIPT.read_bytes()
    except (ValueError, OSError) as e:
        sys.exit(f"benchmarks: {e}")

    if a[:1] == ["--check"]:
        if new != PAGE.read_text(encoding="utf-8"):
            sys.exit("benchmarks: site/benchmarks/index.html is out of date. Run: python3 scripts/benchmarks-page.py")
        if not PUB_SCRIPT.is_file() or PUB_SCRIPT.read_bytes() != src_bytes:
            sys.exit("benchmarks: site/benchmarks/obuntu-bench.py does not match speedbench.py. Run: python3 scripts/benchmarks-page.py")
        print("benchmarks: up to date")
    else:
        PAGE.write_text(new, encoding="utf-8")
        PUB_SCRIPT.write_bytes(src_bytes)
