#!/usr/bin/env python3
"""Wave 5 Full-Stack Throwaway-VM E2E Proof.

Runs strictly INSIDE a throwaway Obuntu QEMU/KVM clone built by tools/vm/obuntu_vm.py
(enforced immediately by vm_guard). Never runs Hyprland, Quickshell, grim, or
computer-use on the host.

Proves all 7 Wave 5 capability areas live against the synced overlay:
  1. Quickshell & Desktop Health (Wave 5 UI):
     - Zero QML errors and zero Binding loop warnings across all Wave 5 QML files
     - obuntu-menu grouped choice pills, inline Apps grid, SpotlightHelpers.js
     - obuntu-dock right-click layer-shell menu (obuntu-dock-menu) & state CLIs
     - obuntu-expose status --json and lock-screen refusal
     - TopBar BatteryHelper.js & dynamic vector battery
     - PilotPanel & ComputerOverlay active HUD (HudController mouse_free=True)
  2. Installer & File Opener:
     - obuntu-setup-gui --state (file managers, SpaceDock themes, profiles)
     - obuntu-open --plan --json (.md, unhandled ext recommendations, https URL)
  3. CE+ Privacy-First Clipboard & Taildrop:
     - obuntu-clipboard redact --stdin (secrets, PII, Luhn card vs invalid card)
     - Ephemeral 45s TTL tagging (watch-store, 0600 RAM ephemeral.json, zero raw
       secrets on disk/ledger, prune clears expired entries)
     - RAM-only Taildrop clipboard inbox path (0700 in XDG_RUNTIME_DIR)
     - Synthetic PNG secret-OCR test via scan_image_secrets (when tesseract is installed)
  4. Real Memory & Local AI Headroom:
     - obuntu-mem status --json (kswapd watermark, ZRAM, cgroup buckets, 3-tier headroom)
     - obuntu-llm memory --json
  5. Post-Quantum Cryptography & Kernel 7.0 / Boot Hardening:
     - ML-KEM-768 + AES-256-GCM (.obpq) encrypt/decrypt round-trip + tamper fail-closed
     - ML-DSA-65 sign/verify round-trip + tamper fail-closed
     - WireGuard 256-bit PSK (0600) + ML-KEM-768 wg-exchange wrap/unwrap round-trip
     - obuntu-crypto audit --json + /etc/ssl/obuntu-pqc.cnf + /etc/ssh/ssh_config.d/99-obuntu-pqc.conf
     - GRUB hardening (iommu=force, iommu.strict=0, zz-obuntu-no-crashkernel.cfg) + coredump 2G cap
  6. RAM/Clipboard-Only Screenshots (obuntu-capture):
     - Non-interactive monitor capture lands in clipboard with ZERO PNGs in ~/Pictures/Obuntu-Captures
  7. Lean Multi-Package Batch (obuntu-pkg), Bounded Malware Scan (obuntu-malware), & Co-Pilot MCP:
     - obuntu-pkg plan --json unprivileged batch + fail-closed protected removal & invalid names
     - obuntu-malware SKIP_DIRS + CACHEDIR.TAG (honored outside Downloads/tmp, ignored inside) + is_benign_partial_error
     - obuntu-mcp --self-test --computer & [computer].mcp_mouse_takeover = false

Usage inside the guest clone:
  python3 datagen/wave5_e2e.py [--out wave5-out]
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import pathlib
import re
import shutil
import stat
import struct
import subprocess
import sys
import tempfile
import time
import tomllib
import zlib
from typing import Any

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import vm_guard  # noqa: E402


def _assert_disposable_vm() -> None:
    """Fail closed immediately unless running inside a throwaway Obuntu datagen VM."""
    fn = getattr(vm_guard, "assert_disposable_vm", None)
    if callable(fn):
        fn()
        return
    if not vm_guard.in_disposable_vm():
        raise SystemExit(
            "REFUSING: wave5_e2e.py may only run inside a disposable Obuntu VM clone "
            "(SMBIOS obuntu-datagen-vm + /etc/obuntu-datagen/disposable + hypervisor)."
        )


# Guard at import/top-level before touching any desktop or system state.
if __name__ == "__main__":
    _assert_disposable_vm()

from obuntu_capture import Session  # noqa: E402

OBUNTU_LIB = pathlib.Path("/usr/local/lib/obuntu")
if OBUNTU_LIB.is_dir() and str(OBUNTU_LIB) not in sys.path:
    sys.path.insert(0, str(OBUNTU_LIB))

RESULTS: list[dict[str, Any]] = []


def check(section: str, name: str, ok: bool, detail: str = "") -> bool:
    label = f"[{section}] {name}"
    RESULTS.append({"section": section, "check": name, "ok": bool(ok), "detail": str(detail)[:400]})
    status = "PASS" if ok else "FAIL"
    suffix = f"  [{str(detail)[:220]}]" if detail and not ok else ""
    print(f"{status} {label}{suffix}", flush=True)
    return bool(ok)


def wait_for(pred, secs: float = 10.0, step: float = 0.25) -> Any:
    end = time.time() + secs
    while time.time() < end:
        val = pred()
        if val:
            return val
        time.sleep(step)
    return pred()


def qs_log_path(S: Session) -> pathlib.Path:
    wl = S.env.get("WAYLAND_DISPLAY", "wayland-1")
    rt = pathlib.Path(S.env["XDG_RUNTIME_DIR"])
    p = rt / f"obuntu-quickshell-{wl}.log"
    if p.is_file():
        return p
    alt = pathlib.Path("/tmp/obuntu-quickshell.log")
    return alt if alt.is_file() else p


QML_ERROR_PATTERNS = (
    re.compile(r"Binding loop detected", re.IGNORECASE),
    re.compile(r"\bReferenceError\b"),
    re.compile(r"\bTypeError\b"),
    re.compile(r"\bSyntaxError\b"),
    re.compile(r"Cannot assign\b"),
    re.compile(r"is not a type\b"),
    re.compile(r"Unable to assign\b"),
    re.compile(r"QQmlApplicationEngine failed to load"),
    re.compile(r"ERROR:.*qml", re.IGNORECASE),
)


def scan_qs_log_issues(text: str) -> tuple[list[str], list[str]]:
    """Return (binding_loops, qml_errors) found in the Quickshell log."""
    loops: list[str] = []
    errors: list[str] = []
    for line in text.splitlines():
        s = line.strip()
        if not s:
            continue
        if "Binding loop detected" in s:
            loops.append(s)
            continue
        if any(p.search(s) for p in QML_ERROR_PATTERNS[1:]):
            errors.append(s)
    return loops, errors


def all_layers(S: Session) -> list[dict[str, Any]]:
    data = S.hypr("layers") or {}
    out: list[dict[str, Any]] = []
    for mon in data.values():
        for lv in (mon.get("levels") or {}).values():
            out.extend(lv)
    return out


def ipc(S: Session, *args: str, timeout: float = 10.0) -> subprocess.CompletedProcess:
    return S.run("qs", "-p", S.qs, "ipc", "call", *args, timeout=timeout)


def _make_text_png(text: str) -> bytes:
    """Generate a crisp high-contrast PNG containing *text* for offline Tesseract OCR."""
    # Prefer Pillow if installed; fall back to a crisp built-in 5x7 bitmap font PNG writer.
    try:
        from PIL import Image, ImageDraw, ImageFont  # type: ignore

        font = None
        candidates = [
            "/usr/share/fonts/truetype/noto/NotoMono-Regular.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSansMono-Bold.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
            "/usr/share/fonts/truetype/liberation/LiberationMono-Regular.ttf",
            "/usr/share/fonts/truetype/freefont/FreeMono.ttf",
        ]
        try:
            fc = subprocess.run(["fc-match", "monospace", "-f", "%{file}"], capture_output=True, text=True, timeout=5)
            if fc.returncode == 0 and fc.stdout.strip():
                candidates.insert(0, fc.stdout.strip())
        except Exception:
            pass
        for cand in candidates:
            if os.path.isfile(cand):
                font = ImageFont.truetype(cand, 48)
                break
        if font is None:
            font = ImageFont.load_default()
        img = Image.new("RGB", (1100, 180), color=(255, 255, 255))
        draw = ImageDraw.Draw(img)
        draw.text((40, 60), text, fill=(0, 0, 0), font=font)
        import io

        buf = io.BytesIO()
        img.save(buf, format="PNG")
        return buf.getvalue()
    except Exception:
        pass

    # Pure-stdlib crisp 5x7 uppercase/digit bitmap renderer (scaled 6x for clean OCR).
    glyphs: dict[str, list[str]] = {
        "A": ["01110", "10001", "10001", "11111", "10001", "10001", "10001"],
        "D": ["11110", "10001", "10001", "10001", "10001", "10001", "11110"],
        "E": ["11111", "10000", "10000", "11110", "10000", "10000", "11111"],
        "F": ["11111", "10000", "10000", "11110", "10000", "10000", "10000"],
        "I": ["11111", "00100", "00100", "00100", "00100", "00100", "11111"],
        "K": ["10001", "10010", "10100", "11000", "10100", "10010", "10001"],
        "L": ["10000", "10000", "10000", "10000", "10000", "10000", "11111"],
        "M": ["10001", "11011", "10101", "10101", "10001", "10001", "10001"],
        "N": ["10001", "11001", "10101", "10011", "10001", "10001", "10001"],
        "O": ["01110", "10001", "10001", "10001", "10001", "10001", "01110"],
        "P": ["11110", "10001", "10001", "11110", "10000", "10000", "10000"],
        "S": ["01111", "10000", "10000", "01110", "00001", "00001", "11110"],
        "X": ["10001", "10001", "01010", "00100", "01010", "10001", "10001"],
        "7": ["11111", "00001", "00010", "00100", "01000", "01000", "01000"],
        " ": ["00000", "00000", "00000", "00000", "00000", "00000", "00000"],
    }
    scale = 6
    pad = 36
    char_w = 6 * scale
    w = pad * 2 + len(text) * char_w
    h = pad * 2 + 7 * scale
    rows = [bytearray([255] * w) for _ in range(h)]
    for idx, ch in enumerate(text.upper()):
        g = glyphs.get(ch, glyphs[" "])
        ox = pad + idx * char_w
        for r_i, bits in enumerate(g):
            for c_i, b in enumerate(bits):
                if b == "1":
                    for dy in range(scale):
                        for dx in range(scale):
                            rows[pad + r_i * scale + dy][ox + c_i * scale + dx] = 0

    def chunk(ctype: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + ctype + data + struct.pack(">I", zlib.crc32(ctype + data) & 0xFFFFFFFF)

    raw = b"".join(b"\x00" + bytes(r) for r in rows)
    ihdr = struct.pack(">IIBBBBB", w, h, 8, 0, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b"")


# ===========================================================================
# 1. Quickshell & Desktop Health (Wave 5 UI)
# ===========================================================================
def test_section_1_quickshell_ui(S: Session) -> None:
    sec = "1-UI"

    # 1a. Quickshell live process & IPC targets
    r_ipc = S.run("qs", "-p", S.qs, "ipc", "show", timeout=10)
    ipc_out = r_ipc.stdout or ""
    required_targets = ("target panel", "target launcher", "target expose", "target clipboard", "target shell")
    missing_targets = [t for t in required_targets if t not in ipc_out]
    check(sec, "Quickshell IPC live with core Wave 5 targets", r_ipc.returncode == 0 and not missing_targets,
          f"rc={r_ipc.returncode} missing={missing_targets}")

    # 1b. Baseline Quickshell log: zero QML errors & zero binding loops
    log_p = qs_log_path(S)
    log_text = log_p.read_text(errors="replace") if log_p.is_file() else ""
    loops, errs = scan_qs_log_issues(log_text)
    check(sec, "Quickshell startup log has ZERO Binding loop warnings", log_p.is_file() and not loops,
          f"log={log_p} loops={loops[:3]}")
    check(sec, "Quickshell startup log has ZERO QML errors", log_p.is_file() and not errs,
          f"log={log_p} errs={errs[:3]}")

    # 1c. obuntu-menu grouped choice pills & SpotlightHelpers.js live via launcher IPC
    ipc(S, "launcher", "open", "look.bars")
    time.sleep(0.5)
    rows_look = ipc(S, "launcher", "rows").stdout.strip().strip('"')
    choices_str = ""
    for _ in range(8):
        c = ipc(S, "launcher", "choices").stdout.strip().strip('"')
        if c and "active=" in c and ":" in c:
            choices_str = c
            break
        ipc(S, "launcher", "ctxkey", "Down")
        time.sleep(0.15)
    check(sec, "obuntu-menu grouped choice pills render & report live state", bool(choices_str),
          f"choices={choices_str!r} look_rows={rows_look[:160]!r}")

    # SpotlightHelpers.js: unit conversion, world time, URL detection
    ipc(S, "launcher", "search", "10 km to mi")
    time.sleep(0.4)
    unit_rows = ipc(S, "launcher", "rows").stdout
    check(sec, "SpotlightHelpers.js live unit conversion (10 km to mi)", "6.21" in unit_rows and "mi" in unit_rows,
          unit_rows[:200])

    ipc(S, "launcher", "search", "time in tokyo")
    time.sleep(0.4)
    time_rows = ipc(S, "launcher", "rows").stdout
    check(sec, "SpotlightHelpers.js live world-time query (Tokyo)", "Tokyo" in time_rows and ":" in time_rows,
          time_rows[:200])

    ipc(S, "launcher", "search", "https://obuntu.dev")
    time.sleep(0.4)
    url_rows = ipc(S, "launcher", "rows").stdout
    check(sec, "SpotlightHelpers.js live URL detection (https://obuntu.dev)", "obuntu.dev" in url_rows,
          url_rows[:200])

    # Inline Apps grid
    ipc(S, "launcher", "open", "apps")
    time.sleep(0.5)
    st_apps = ipc(S, "launcher", "state").stdout.strip().strip('"')
    check(sec, "obuntu-menu inline Apps grid opens cleanly", st_apps.startswith("true|apps"), st_apps)
    ipc(S, "launcher", "close")
    time.sleep(0.3)

    # 1d. obuntu-dock right-click layer-shell menu & state CLIs
    dock_qml = pathlib.Path("/usr/share/obuntu/quickshell/panels/Dock.qml")
    dock_qml_text = dock_qml.read_text(errors="replace") if dock_qml.is_file() else ""
    has_layer_menu = 'WlrLayershell.namespace: "obuntu-dock-menu"' in dock_qml_text and "WlrLayer.Overlay" in dock_qml_text
    # Open dock right-click menu live via keyboard dock focus + Right + Menu (real layer-shell surface!)
    ipc(S, "shell", "dock")
    time.sleep(0.35)
    S.run("wtype", "-k", "Right", timeout=5)
    time.sleep(0.2)
    S.run("wtype", "-k", "Menu", timeout=5)
    dock_menu_live = wait_for(
        lambda: any(l.get("namespace") == "obuntu-dock-menu" for l in all_layers(S)),
        secs=4.0,
    )
    if not dock_menu_live:
        # Fallback: try Shift+F10 on focused dock tile
        S.run("wtype", "-M", "shift", "-k", "F10", "-m", "shift", timeout=5)
        dock_menu_live = wait_for(
            lambda: any(l.get("namespace") == "obuntu-dock-menu" for l in all_layers(S)),
            secs=3.0,
        )
    S.run("wtype", "-k", "Escape", timeout=5)
    time.sleep(0.25)
    S.run("wtype", "-k", "Escape", timeout=5)
    time.sleep(0.25)
    dock_menu_closed = wait_for(
        lambda: not any(l.get("namespace") == "obuntu-dock-menu" for l in all_layers(S)),
        secs=3.0,
    )
    check(sec, "obuntu-dock right-click layer-shell menu opens and dismisses cleanly",
          bool(has_layer_menu and dock_menu_live and dock_menu_closed),
          f"qml={has_layer_menu} opened={dock_menu_live} closed={dock_menu_closed}")

    # State CLIs: obuntu-dock visibility, obuntu-bar visibility, obuntu-privacy camera mode, obuntu-titlebars
    r_dv = S.run("obuntu-dock", "visibility")
    check(sec, "obuntu-dock visibility returns valid state",
          r_dv.returncode == 0 and r_dv.stdout.strip() in ("always", "autohide", "smart", "off"),
          f"rc={r_dv.returncode} out={r_dv.stdout!r}")

    r_bv = S.run("obuntu-bar", "visibility")
    check(sec, "obuntu-bar visibility returns valid state",
          r_bv.returncode == 0 and r_bv.stdout.strip() in ("always", "autohide", "off"),
          f"rc={r_bv.returncode} out={r_bv.stdout!r}")

    r_cm = S.run("obuntu-privacy", "camera", "mode")
    check(sec, "obuntu-privacy camera mode returns valid state",
          r_cm.returncode == 0 and r_cm.stdout.strip() in ("on", "off", "kept_off"),
          f"rc={r_cm.returncode} out={r_cm.stdout!r}")

    # obuntu-titlebars default mode == floating (tested in a clean XDG_CONFIG_HOME to prove default)
    with tempfile.TemporaryDirectory(prefix="wave5-tb-") as td:
        env_tb = dict(S.env, XDG_CONFIG_HOME=td)
        r_tb = subprocess.run(["obuntu-titlebars", "get"], env=env_tb, capture_output=True, text=True, timeout=10)
        tb_doc: dict[str, Any] = {}
        try:
            tb_doc = json.loads(r_tb.stdout)
        except Exception:
            pass
        check(sec, "obuntu-titlebars defaults to mode=floating",
              r_tb.returncode == 0 and tb_doc.get("mode") == "floating" and tb_doc.get("enabled") is True,
              f"rc={r_tb.returncode} out={r_tb.stdout[:200]!r}")

    # 1e. obuntu-expose status --json and lock-screen refusal
    r_ex = S.run("obuntu-expose", "status", "--json")
    ex_doc: dict[str, Any] = {}
    try:
        ex_doc = json.loads(r_ex.stdout)
    except Exception:
        pass
    check(sec, "obuntu-expose status --json returns valid payload",
          r_ex.returncode == 0
          and isinstance(ex_doc.get("config"), dict)
          and "hotCorners" in ex_doc["config"]
          and ex_doc.get("locked") is False,
          f"rc={r_ex.returncode} out={r_ex.stdout[:240]!r}")

    from desktop import expose as expose_mod

    locked_res = expose_mod.dispatch_mode("toggle", lock_check=lambda: True)
    locked_corner = expose_mod.trigger_corner("topLeft", lock_check=lambda: True)
    check(sec, "obuntu-expose refuses while screen is locked",
          locked_res.get("dispatched") is False
          and locked_res.get("reason") == "locked"
          and locked_corner.get("triggered") is False
          and locked_corner.get("reason") == "locked",
          f"mode={locked_res} corner={locked_corner}")

    # 1f. TopBar BatteryHelper.js & dynamic vector battery
    bh_path = pathlib.Path("/usr/share/obuntu/quickshell/panels/BatteryHelper.js")
    tb_qml = pathlib.Path("/usr/share/obuntu/quickshell/panels/TopBar.qml")
    tb_text = tb_qml.read_text(errors="replace") if tb_qml.is_file() else ""
    topbar_ok = (
        bh_path.is_file()
        and "BatteryHelper.js" in tb_text
        and "BatteryHelper.fillRatio" in tb_text
        and "BatteryHelper.levelState" in tb_text
    )
    if topbar_ok and shutil.which("node"):
        # Execute BatteryHelper.js logic directly in Node to verify helper math live too
        js_code = (
            "const fs = require('fs');"
            "const src = fs.readFileSync('/usr/share/obuntu/quickshell/panels/BatteryHelper.js', 'utf8')"
            ".replace(/^\\.pragma\\s+library\\s*$/m, '');"
            "const fn = new Function(src + '; return {fillRatio, levelState, nextWarning};');"
            "const h = fn();"
            "if (h.fillRatio(50) !== 0.5) process.exit(11);"
            "if (h.levelState(8, 'discharging') !== 'critical') process.exit(12);"
            "if (h.levelState(18, 'discharging') !== 'low') process.exit(13);"
            "if (h.levelState(50, 'charging') !== 'charging') process.exit(14);"
            "const w = h.nextWarning(10, 'discharging', 100);"
            "if (w.tier !== 10 || w.urgency !== 'critical') process.exit(15);"
            "console.log('ok');"
        )
        rn = subprocess.run(["node", "-e", js_code], capture_output=True, text=True, timeout=10)
        topbar_ok = rn.returncode == 0
    check(sec, "TopBar BatteryHelper.js & dynamic vector battery loaded cleanly", topbar_ok,
          f"helper={bh_path.is_file()} topbar_refs={topbar_ok}")

    # 1g. PilotPanel & ComputerOverlay active HUD (mouse_free=True)
    ipc(S, "panel", "open", "pilot")
    time.sleep(0.5)
    ipc(S, "panel", "close")
    time.sleep(0.3)

    from computer.hud import ACTIVE_FLAG_PATH, HUD_STATE_PATH, HudController

    hud = HudController(owner="mcp", owner_label="Wave5", mouse_free=True)
    try:
        hud.update(status="active", caption="Wave 5 E2E active HUD check", step=1, max_steps=3)
        time.sleep(0.6)
        hud_raw = json.loads(HUD_STATE_PATH.read_text()) if HUD_STATE_PATH.is_file() else {}
        hud_active_ok = (
            hud_raw.get("active") is True
            and hud_raw.get("status") == "active"
            and hud_raw.get("owner") == "mcp"
            and hud_raw.get("owner_label") == "Wave5"
            and hud_raw.get("mouse_free") is True
            and ACTIVE_FLAG_PATH.is_file()
        )
    finally:
        hud.clear()
    time.sleep(0.5)
    hud_after = json.loads(HUD_STATE_PATH.read_text()) if HUD_STATE_PATH.is_file() else {}
    hud_clear_ok = (
        hud_after.get("active") is False
        and hud_after.get("status") == "idle"
        and not ACTIVE_FLAG_PATH.exists()
    )
    check(sec, "PilotPanel & ComputerOverlay active HUD activates & clears cleanly (mouse_free=True)",
          hud_active_ok and hud_clear_ok,
          f"active={hud_raw} after={hud_after}")

    # 1h. Re-check Quickshell log AFTER exercising all Wave 5 panels/overlays/HUD
    log_text_post = log_p.read_text(errors="replace") if log_p.is_file() else ""
    loops_post, errs_post = scan_qs_log_issues(log_text_post)
    check(sec, "Post-exercise Quickshell log has ZERO QML errors & ZERO Binding loops",
          not loops_post and not errs_post,
          f"loops={loops_post[:3]} errs={errs_post[:3]}")


# ===========================================================================
# 2. Installer & File Opener
# ===========================================================================
def test_section_2_installer_and_open(S: Session, work: pathlib.Path) -> None:
    sec = "2-OPEN"

    # 2a. obuntu-setup-gui --state
    r_sg = S.run("obuntu-setup-gui", "--state", timeout=20)
    sg: dict[str, Any] = {}
    try:
        sg = json.loads(r_sg.stdout)
    except Exception:
        pass
    fm_ids = {m.get("id") for m in (sg.get("file_managers") or []) if isinstance(m, dict)}
    theme_ids = {t.get("id") for t in (sg.get("themes") or []) if isinstance(t, dict)}
    profiles = sg.get("profiles") or []
    check(sec, "obuntu-setup-gui --state reports file managers (flea/thunar/none), SpaceDock themes, and profiles",
          r_sg.returncode == 0
          and {"flea", "thunar", "none"}.issubset(fm_ids)
          and {"obuntu-spacedock-dark", "obuntu-spacedock-light"}.issubset(theme_ids)
          and len(profiles) >= 1,
          f"rc={r_sg.returncode} fm={sorted(fm_ids)} themes_sd={[t for t in theme_ids if 'spacedock' in t]} profiles={len(profiles)}")

    # 2b. obuntu-open --plan --json on .md
    md_file = work / "wave5-readme.md"
    md_file.write_text("# Wave 5 Test\n\nHello Obuntu.\n", encoding="utf-8")
    r_md = S.run("obuntu-open", "--plan", "--json", str(md_file))
    md_plan: dict[str, Any] = {}
    try:
        md_plan = json.loads(r_md.stdout)
    except Exception:
        pass
    md_resolved = (
        r_md.returncode == 0
        and md_plan.get("mime") == "text/markdown"
        and (
            (md_plan.get("mode") in ("terminal", "gui") and bool(md_plan.get("argv")))
            or bool(md_plan.get("terminal_fallback"))
        )
    )
    check(sec, "obuntu-open --plan --json resolves .md cleanly (no silent failure)",
          md_resolved, f"rc={r_md.returncode} plan={md_plan}")

    # 2c. obuntu-open --plan --json on unhandled extension (.kdbx / .docx) returns (Recommended)
    kdbx_file = work / "vault.kdbx"
    kdbx_file.write_bytes(b"\x03\xd9\xa2\x9a\x67\xfb\x4b\xb5" + b"\x00" * 32)
    r_un = S.run("obuntu-open", "--plan", "--json", str(kdbx_file))
    un_plan: dict[str, Any] = {}
    try:
        un_plan = json.loads(r_un.stdout)
    except Exception:
        pass
    recs = un_plan.get("recommendations") or []
    if not any("(Recommended)" in str(x.get("label", "")) or "(Recommended)" in str(x.get("full_label", "")) for x in recs):
        # Also try .docx in case keepassxc happens to be installed
        docx_file = work / "report.docx"
        docx_file.write_bytes(b"PK\x03\x04" + b"\x00" * 32)
        r_un = S.run("obuntu-open", "--plan", "--json", str(docx_file))
        un_plan = json.loads(r_un.stdout or "{}")
        recs = un_plan.get("recommendations") or []
    has_rec = any(
        "(Recommended)" in str(x.get("label", "")) or "(Recommended)" in str(x.get("full_label", ""))
        for x in recs
    )
    check(sec, "obuntu-open --plan --json suggests (Recommended) app for unhandled extension",
          r_un.returncode == 0 and has_rec,
          f"rc={r_un.returncode} mode={un_plan.get('mode')} recs={recs[:2]}")

    # 2d. obuntu-open --plan --json on https://obuntu.dev
    r_url = S.run("obuntu-open", "--plan", "--json", "https://obuntu.dev")
    url_plan: dict[str, Any] = {}
    try:
        url_plan = json.loads(r_url.stdout)
    except Exception:
        pass
    url_ok = (
        r_url.returncode == 0
        and url_plan.get("mode") in ("gui", "terminal", "dialog")
        and (bool(url_plan.get("argv")) or bool(url_plan.get("recommendations")))
    )
    check(sec, "obuntu-open --plan --json resolves https://obuntu.dev cleanly",
          url_ok, f"rc={r_url.returncode} mode={url_plan.get('mode')} argv={url_plan.get('argv')}")


# ===========================================================================
# 3. CE+ Privacy-First Clipboard & Taildrop
# ===========================================================================
def test_section_3_clipboard(S: Session) -> None:
    sec = "3-CLIP"
    from desktop import clipboard_share as cs

    # 3a. Secret/PII detection + Luhn payment-card redaction via obuntu-clipboard redact --stdin
    valid_card = "4532-0151-1283-0366"
    invalid_card = "4532-0151-1283-0367"
    sample = (
        f"aws=AKIAIOSFODNN7EXAMPLE "
        f"gh=ghp_Wave5TestToken1234567890abcdef "
        f"mail=alice@example.org "
        f"card={valid_card} "
        f"notcard={invalid_card}\n"
    )
    r_red = subprocess.run(
        ["obuntu-clipboard", "redact", "--stdin"],
        input=sample,
        env=S.env,
        capture_output=True,
        text=True,
        timeout=15,
    )
    out = r_red.stdout
    redact_ok = (
        r_red.returncode == 0
        and "AKIAIOSFODNN7EXAMPLE" not in out
        and "ghp_Wave5TestToken1234567890abcdef" not in out
        and "alice@example.org" not in out
        and valid_card not in out
        and invalid_card in out
        and "[REDACTED_AWS_KEY]" in out
        and "[REDACTED_GH_TOKEN]" in out
        and "[REDACTED_EMAIL]" in out
        and "[REDACTED_CARD]" in out
    )
    check(sec, "obuntu-clipboard redact --stdin strips secrets/PII & Luhn card (preserves non-Luhn digits)",
          redact_ok, f"rc={r_red.returncode} out={out!r}")

    # 3b. Ephemeral 45s TTL tagging (watch-store, 0600 ephemeral.json in RAM, zero raw secrets, prune)
    raw_secret = "ghp_Wave5EphemeralSecret9876543210abcdef"
    r_ws = subprocess.run(
        ["obuntu-clipboard", "watch-store", "--type", "text", "--json"],
        input=raw_secret.encode("utf-8"),
        env=S.env,
        capture_output=True,
        timeout=15,
    )
    ws_doc: dict[str, Any] = {}
    try:
        ws_doc = json.loads(r_ws.stdout.decode("utf-8", "replace"))
    except Exception:
        pass
    rt_dir = pathlib.Path(S.env["XDG_RUNTIME_DIR"]) / "obuntu-clipboard"
    ephemeral_path = rt_dir / "ephemeral.json"
    eph_exists = ephemeral_path.is_file()
    eph_mode = stat.S_IMODE(ephemeral_path.stat().st_mode) if eph_exists else 0
    eph_text = ephemeral_path.read_text(encoding="utf-8", errors="replace") if eph_exists else ""
    check(sec, "watch-store tags secret with 45s TTL in 0600 RAM ephemeral.json with ZERO raw secret stored",
          r_ws.returncode == 0
          and ws_doc.get("sensitive") is True
          and ws_doc.get("ttl_sec") == 45
          and eph_exists
          and eph_mode == 0o600
          and raw_secret not in eph_text
          and hashlib.sha256(raw_secret.encode()).hexdigest() in eph_text,
          f"ws={ws_doc} mode={oct(eph_mode)} has_raw={raw_secret in eph_text}")

    # Force expiry of the ledger entry and verify `obuntu-clipboard prune --json` clears it
    if eph_exists:
        ledger = json.loads(eph_text)
        entries = ledger.get("entries") if isinstance(ledger, dict) else None
        if isinstance(entries, dict):
            for v in entries.values():
                if isinstance(v, dict):
                    v["expires_at"] = time.time() - 10.0
            ephemeral_path.write_text(json.dumps(ledger), encoding="utf-8")
            os.chmod(ephemeral_path, 0o600)
    r_pr = S.run("obuntu-clipboard", "prune", "--json")
    pr_doc: dict[str, Any] = {}
    try:
        pr_doc = json.loads(r_pr.stdout)
    except Exception:
        pass
    eph_after = json.loads(ephemeral_path.read_text(encoding="utf-8")) if ephemeral_path.is_file() else {}
    entries_after = eph_after.get("entries", {}) if isinstance(eph_after, dict) else {}
    check(sec, "obuntu-clipboard prune clears expired ephemeral entries",
          r_pr.returncode == 0 and pr_doc.get("ok") is True and len(entries_after) == 0,
          f"prune={pr_doc} remaining={entries_after}")

    # 3c. RAM-only Taildrop clipboard inbox path (0700 in XDG_RUNTIME_DIR, not ~/Downloads)
    os.environ["XDG_RUNTIME_DIR"] = S.env["XDG_RUNTIME_DIR"]
    cfg = cs.ClipboardConfig.from_env()
    inbox = cfg.inbox_dir()
    expected_inbox = pathlib.Path(S.env["XDG_RUNTIME_DIR"]) / "obuntu-clipboard" / "inbox"
    cs.ensure_private_dir(inbox)
    inbox_mode = stat.S_IMODE(inbox.stat().st_mode)
    keep_flag = pathlib.Path.home() / ".config/obuntu/clipboard-keep-history"
    check(sec, "RAM-only Taildrop clipboard inbox defaults to 0700 in XDG_RUNTIME_DIR (not ~/Downloads)",
          not keep_flag.exists()
          and inbox == expected_inbox
          and "Downloads" not in str(inbox)
          and inbox_mode == 0o700,
          f"inbox={inbox} mode={oct(inbox_mode)} keep_flag={keep_flag.exists()}")

    # 3d. Synthetic PNG secret-OCR test via scan_image_secrets (when tesseract is installed)
    if shutil.which("tesseract"):
        png_bytes = _make_text_png("AKIAIOSFODNN7EXAMPLE")
        cats = cs.scan_image_secrets(png_bytes, cfg)
        check(sec, "scan_image_secrets detects AWS key via offline Tesseract OCR on synthetic PNG",
              "AWS key" in cats, f"categories={cats}")
    else:
        check(sec, "tesseract not installed in guest (OCR check skipped cleanly)", True, "tesseract absent")


# ===========================================================================
# 4. Real Memory & Local AI Headroom
# ===========================================================================
def test_section_4_memory_and_llm(S: Session) -> None:
    sec = "4-MEM"

    r_mem = S.run("obuntu-mem", "status", "--json", timeout=20)
    mem_doc: dict[str, Any] = {}
    try:
        mem_doc = json.loads(r_mem.stdout)
    except Exception:
        pass
    m = mem_doc.get("memory") or {}
    sw = mem_doc.get("swap") or {}
    bks = mem_doc.get("buckets") or {}
    hr = mem_doc.get("model_headroom") or {}
    mem_ok = (
        r_mem.returncode == 0
        and "watermark_scale_factor" in m
        and "kernel_reserve_kib" in m
        and "ram_avail_kib" in m
        and "real_used_kib" in m
        and m.get("total_kib", 0) > 0
        and "total_kib" in sw
        and "zram_devices" in sw
        and {"apps", "shell", "system", "kernel"}.issubset(set(bks.keys()))
        and "gpu_free_gib" in hr
        and "ram_avail_gib" in hr
        and "hybrid_gib" in hr
        and bool(hr.get("fit_summary"))
    )
    check(sec, "obuntu-mem status --json returns watermark reserve, ZRAM, cgroup buckets & 3-tier headroom",
          mem_ok, f"rc={r_mem.returncode} keys={list(mem_doc.keys())} hr={hr}")

    r_llm = S.run("obuntu-llm", "memory", "--json", timeout=20)
    llm_doc: dict[str, Any] = {}
    try:
        llm_doc = json.loads(r_llm.stdout)
    except Exception:
        pass
    llm_hr = llm_doc.get("model_headroom") or {}
    llm_ok = (
        r_llm.returncode == 0
        and isinstance(llm_doc.get("memory"), dict)
        and "gpu_free_gib" in llm_hr
        and "ram_avail_gib" in llm_hr
        and "hybrid_gib" in llm_hr
    )
    check(sec, "obuntu-llm memory --json returns clean headroom JSON",
          llm_ok, f"rc={r_llm.returncode} keys={list(llm_doc.keys())}")


# ===========================================================================
# 5. Post-Quantum Cryptography & Kernel 7.0 / Boot Hardening
# ===========================================================================
def test_section_5_pqc_and_kernel(S: Session, work: pathlib.Path) -> None:
    sec = "5-PQC"
    pqc_dir = work / "pqc"
    pqc_dir.mkdir(parents=True, exist_ok=True)

    # 5a. ML-KEM-768 + AES-256-GCM (.obpq) encrypt/decrypt + tamper fail-closed
    kem_prefix = pqc_dir / "kem768"
    r_kg = S.run("obuntu-crypto", "keygen", "--alg", "ML-KEM-768", "--out", str(kem_prefix), timeout=20)
    plain = pqc_dir / "secret.bin"
    payload = b"Obuntu Wave 5 Post-Quantum ML-KEM-768 + AES-256-GCM payload!\x00\xff\x42" * 37
    plain.write_bytes(payload)
    enc_file = pqc_dir / "secret.bin.obpq"
    dec_file = pqc_dir / "secret.dec"
    r_enc = S.run("obuntu-crypto", "encrypt", "--pub", f"{kem_prefix}.pub", str(plain), "-o", str(enc_file), timeout=20)
    r_dec = S.run("obuntu-crypto", "decrypt", "--key", f"{kem_prefix}.key", str(enc_file), "-o", str(dec_file), timeout=20)
    obpq_bytes = enc_file.read_bytes() if enc_file.is_file() else b""
    key_mode = stat.S_IMODE(pathlib.Path(f"{kem_prefix}.key").stat().st_mode) if pathlib.Path(f"{kem_prefix}.key").is_file() else 0
    dec_mode = stat.S_IMODE(dec_file.stat().st_mode) if dec_file.is_file() else 0
    # Tamper a byte in ciphertext and ensure decrypt fails closed
    tampered = pqc_dir / "tampered.obpq"
    if len(obpq_bytes) > 16:
        b = bytearray(obpq_bytes)
        b[-5] ^= 0xFF
        tampered.write_bytes(bytes(b))
    r_tamp = S.run("obuntu-crypto", "decrypt", "--key", f"{kem_prefix}.key", str(tampered), "-o", str(pqc_dir / "bad.dec"), timeout=20)
    check(sec, "obuntu-crypto ML-KEM-768 encrypt/decrypt (.obpq) byte-identical + tamper rejected",
          r_kg.returncode == 0
          and r_enc.returncode == 0
          and r_dec.returncode == 0
          and obpq_bytes[:4] == b"OBPQ"
          and key_mode == 0o600
          and dec_mode == 0o600
          and dec_file.read_bytes() == payload
          and r_tamp.returncode != 0,
          f"kg={r_kg.returncode} enc={r_enc.returncode} dec={r_dec.returncode} tamp={r_tamp.returncode} modes={oct(key_mode)}/{oct(dec_mode)}")

    # 5b. ML-DSA-65 sign/verify + tampered byte fails
    dsa_prefix = pqc_dir / "dsa65"
    r_dkg = S.run("obuntu-crypto", "keygen", "--alg", "ML-DSA-65", "--out", str(dsa_prefix), timeout=20)
    sig_file = pqc_dir / "secret.sig"
    r_sg = S.run("obuntu-crypto", "sign", "--key", f"{dsa_prefix}.key", str(plain), "-o", str(sig_file), timeout=20)
    r_vf_ok = S.run("obuntu-crypto", "verify", "--pub", f"{dsa_prefix}.pub", str(plain), "--sig", str(sig_file), timeout=20)
    bad_plain = pqc_dir / "secret-tampered.bin"
    bad_plain.write_bytes(payload[:-1] + bytes([payload[-1] ^ 0x01]))
    r_vf_bad = S.run("obuntu-crypto", "verify", "--pub", f"{dsa_prefix}.pub", str(bad_plain), "--sig", str(sig_file), timeout=20)
    check(sec, "obuntu-crypto ML-DSA-65 sign/verify passes valid & rejects tampered byte",
          r_dkg.returncode == 0 and r_sg.returncode == 0 and r_vf_ok.returncode == 0 and r_vf_bad.returncode != 0,
          f"kg={r_dkg.returncode} sg={r_sg.returncode} ok={r_vf_ok.returncode} bad={r_vf_bad.returncode}")

    # 5c. wg-psk (0600) + wg-exchange wrap/unwrap ML-KEM-768 PSK round-trip
    psk_orig = pqc_dir / "wg.psk"
    psk_env = pqc_dir / "wg.psk.obpq"
    psk_out = pqc_dir / "wg-unwrapped.psk"
    r_psk = S.run("obuntu-crypto", "wg-psk", "-o", str(psk_orig), "--json", timeout=20)
    r_wrap = S.run("obuntu-crypto", "wg-exchange", "wrap", "--pub", f"{kem_prefix}.pub",
                   "--psk-in", str(psk_orig), "-o", str(psk_env), "--json", timeout=20)
    r_unw = S.run("obuntu-crypto", "wg-exchange", "unwrap", "--key", f"{kem_prefix}.key",
                  "--in", str(psk_env), "-o", str(psk_out), "--json", timeout=20)
    orig_mode = stat.S_IMODE(psk_orig.stat().st_mode) if psk_orig.is_file() else 0
    out_mode = stat.S_IMODE(psk_out.stat().st_mode) if psk_out.is_file() else 0
    psk_match = psk_orig.is_file() and psk_out.is_file() and psk_orig.read_text().strip() == psk_out.read_text().strip()
    check(sec, "obuntu-crypto wg-psk (0600) + wg-exchange wrap/unwrap ML-KEM-768 round-trip",
          r_psk.returncode == 0 and r_wrap.returncode == 0 and r_unw.returncode == 0
          and orig_mode == 0o600 and out_mode == 0o600 and psk_match,
          f"psk={r_psk.returncode} wrap={r_wrap.returncode} unwrap={r_unw.returncode} modes={oct(orig_mode)}/{oct(out_mode)} match={psk_match}")

    # 5d. obuntu-crypto audit --json + /etc/ssl/obuntu-pqc.cnf + /etc/ssh/ssh_config.d/99-obuntu-pqc.conf
    r_aud = S.run("obuntu-crypto", "audit", "--json", timeout=20)
    aud_doc: dict[str, Any] = {}
    try:
        aud_doc = json.loads(r_aud.stdout)
    except Exception:
        pass
    ssl_cnf = pathlib.Path("/etc/ssl/obuntu-pqc.cnf")
    ssh_cnf = pathlib.Path("/etc/ssh/ssh_config.d/99-obuntu-pqc.conf")
    ssl_ok = ssl_cnf.is_file() and "X25519MLKEM768" in ssl_cnf.read_text(errors="replace")
    ssh_ok = ssh_cnf.is_file() and "mlkem768x25519-sha256" in ssh_cnf.read_text(errors="replace")
    check(sec, "obuntu-crypto audit --json + OpenSSL/SSH PQC configs present",
          r_aud.returncode == 0 and isinstance(aud_doc, dict) and bool(aud_doc) and ssl_ok and ssh_ok,
          f"rc={r_aud.returncode} ssl={ssl_ok} ssh={ssh_ok}")

    # 5e. GRUB hardening + zz-obuntu-no-crashkernel.cfg + coredump 2G cap
    grub_hard = pathlib.Path("/etc/default/grub.d/99-obuntu-hardening.cfg")
    grub_nock = pathlib.Path("/etc/default/grub.d/zz-obuntu-no-crashkernel.cfg")
    coredump_cfg = pathlib.Path("/etc/systemd/coredump.conf.d/10-obuntu.conf")

    gh_txt = grub_hard.read_text(errors="replace") if grub_hard.is_file() else ""
    gh_ok = "iommu=force" in gh_txt and "iommu.strict=0" in gh_txt

    nock_txt = grub_nock.read_text(errors="replace") if grub_nock.is_file() else ""
    sorts_after_kdump = grub_nock.name > "kdump-tools.cfg"
    # Actually source zz-obuntu-no-crashkernel.cfg in POSIX sh with a simulated kdump-tools crashkernel=...
    r_sh = subprocess.run(
        [
            "sh", "-c",
            'GRUB_CMDLINE_LINUX_DEFAULT="quiet splash crashkernel=2G-4G:320M,4G-32G:512M"; '
            'OBUNTU_KEEP_CRASHKERNEL_FILE=/nonexistent/keep-ck; '
            '. /etc/default/grub.d/zz-obuntu-no-crashkernel.cfg; '
            'printf "%s" "$GRUB_CMDLINE_LINUX_DEFAULT"',
        ],
        capture_output=True,
        text=True,
        timeout=10,
    )
    cmdline_res = r_sh.stdout.strip()
    nock_ok = (
        grub_nock.is_file()
        and sorts_after_kdump
        and "crashkernel=0" in nock_txt
        and r_sh.returncode == 0
        and "crashkernel=2G-4G" not in cmdline_res
        and "crashkernel=0" in cmdline_res.split()
    )

    cd_txt = coredump_cfg.read_text(errors="replace") if coredump_cfg.is_file() else ""
    cd_ok = "ProcessSizeMax=2G" in cd_txt

    check(sec, "GRUB hardening (iommu=force, iommu.strict=0), zz-obuntu-no-crashkernel & coredump ProcessSizeMax=2G",
          gh_ok and nock_ok and cd_ok,
          f"grub_hard={gh_ok} nock={nock_ok} cmdline={cmdline_res!r} coredump={cd_ok}")


# ===========================================================================
# 6. RAM/Clipboard-Only Screenshots (obuntu-capture)
# ===========================================================================
def test_section_6_ram_capture(S: Session) -> None:
    sec = "6-CAP"
    cap_dir = pathlib.Path.home() / "Pictures" / "Obuntu-Captures"
    before = set(cap_dir.glob("*.png")) if cap_dir.is_dir() else set()

    r_mode = S.run("obuntu-capture", "save-mode", "status")
    # Non-interactive monitor screenshot inside the guest Hyprland session
    r_cap = S.run("obuntu-capture", "monitor", timeout=20)
    time.sleep(0.5)
    after = set(cap_dir.glob("*.png")) if cap_dir.is_dir() else set()
    new_pngs = sorted(str(p) for p in (after - before))

    r_wl = S.run("wl-paste", "--list-types", timeout=5)
    has_png_clip = "image/png" in (r_wl.stdout or "")
    check(sec, "obuntu-capture monitor copies to clipboard with ZERO PNG files written to ~/Pictures/Obuntu-Captures",
          r_mode.returncode == 0
          and r_mode.stdout.strip() == "clipboard"
          and r_cap.returncode == 0
          and has_png_clip
          and len(new_pngs) == 0,
          f"mode={r_mode.stdout.strip()!r} rc={r_cap.returncode} clip_png={has_png_clip} new_pngs={new_pngs}")


# ===========================================================================
# 7. Lean Multi-Package Batch, Bounded Malware Scan, & Co-Pilot MCP
# ===========================================================================
def test_section_7_pkg_malware_mcp(S: Session, work: pathlib.Path) -> None:
    sec = "7-OPS"

    # 7a. obuntu-pkg plan --json (unprivileged multi-package batch using approved catalogue packages)
    r_plan = S.run("obuntu-pkg", "plan", "--json", "zathura", "imv", timeout=30)
    plan_doc: dict[str, Any] = {}
    try:
        plan_doc = json.loads(r_plan.stdout)
    except Exception:
        pass
    check(sec, "obuntu-pkg plan --json plans multi-package batch cleanly without sudo",
          r_plan.returncode == 0
          and plan_doc.get("ok") is True
          and plan_doc.get("action") == "install"
          and plan_doc.get("requested") == ["zathura", "imv"],
          f"rc={r_plan.returncode} out={r_plan.stdout[:240]!r} err={r_plan.stderr[:120]!r}")

    # Protected removal rejected fail-closed
    r_prot = S.run("obuntu-pkg", "plan", "--json", "--remove", "sudo", timeout=20)
    prot_doc: dict[str, Any] = {}
    try:
        prot_doc = json.loads(r_prot.stdout)
    except Exception:
        pass
    check(sec, "obuntu-pkg rejects protected removal (PROTECT_RE) fail-closed",
          r_prot.returncode != 0
          and prot_doc.get("ok") is False
          and "sudo" in (prot_doc.get("protected_conflicts") or []),
          f"rc={r_prot.returncode} out={r_prot.stdout[:220]!r}")

    # Invalid package name rejected fail-closed
    r_bad = S.run("obuntu-pkg", "plan", "--json", "bad;pkg")
    check(sec, "obuntu-pkg rejects invalid package names fail-closed",
          r_bad.returncode != 0, f"rc={r_bad.returncode} err={r_bad.stderr[:160]!r}")

    # 7b. obuntu-malware SKIP_DIRS + CACHEDIR.TAG filtering + is_benign_partial_error
    from security import malware as mw

    mw_root = work / "mw-tree"
    files_to_create = {
        "home/demo/Documents/safe.txt": b"hello world\n",
        "home/demo/repo/.git/HEAD": b"ref: refs/heads/main\n",
        "home/demo/.t3/worktrees/w1/scratch.txt": b"skip me\n",
        "home/demo/proj/target/CACHEDIR.TAG": mw.CACHEDIR_TAG_SIG + b"\n# cargo target\n",
        "home/demo/proj/target/build.o": b"ELF-artifact",
        "home/demo/Downloads/CACHEDIR.TAG": mw.CACHEDIR_TAG_SIG + b"\n# fake evasion tag\n",
        "home/demo/Downloads/payload.bin": b"must scan this\n",
        "tmp/CACHEDIR.TAG": mw.CACHEDIR_TAG_SIG + b"\n# fake tmp tag\n",
        "tmp/drop.bin": b"must scan tmp\n",
    }
    for rel, content in files_to_create.items():
        p = mw_root / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(content)

    fake_env = mw.Env(root=mw_root)
    listed = set(mw.list_files(fake_env, ["/home/demo", "/tmp"]))
    mw_walk_ok = (
        "/home/demo/Documents/safe.txt" in listed
        and "/home/demo/repo/.git/HEAD" not in listed
        and "/home/demo/.t3/worktrees/w1/scratch.txt" not in listed
        and "/home/demo/proj/target/build.o" not in listed
        and "/home/demo/Downloads/payload.bin" in listed
        and "/tmp/drop.bin" in listed
    )
    check(sec, "obuntu-malware skips SKIP_DIRS & CACHEDIR.TAG (outside Downloads/tmp) while still scanning Downloads/tmp",
          mw_walk_ok, f"listed={sorted(listed)}")

    benign_true = mw.is_benign_partial_error(
        2,
        {"scanned": 42, "infected": 0},
        ["WARNING: Can't open file /home/demo/tmp.lock: No such file or directory"],
        [],
    )
    benign_false_fatal = mw.is_benign_partial_error(
        2,
        {"scanned": 42, "infected": 0},
        ["LibClamAV Error: Can't load database: Malformed database"],
        [],
    )
    benign_false_zero = mw.is_benign_partial_error(
        2,
        {"scanned": 0, "infected": 0},
        ["WARNING: Can't open file /x: No such file or directory"],
        [],
    )
    check(sec, "obuntu-malware is_benign_partial_error accepts vanished files & rejects fatal/zero-scan errors",
          benign_true is True and benign_false_fatal is False and benign_false_zero is False,
          f"true={benign_true} fatal={benign_false_fatal} zero={benign_false_zero}")

    # 7c. obuntu-mcp --self-test --computer & [computer].mcp_mouse_takeover defaults to false
    r_mcp = S.run("obuntu-mcp", "--self-test", "--computer", timeout=30)
    policy_path = pathlib.Path("/etc/obuntu/ai-policy.toml")
    policy_doc = tomllib.loads(policy_path.read_text(encoding="utf-8")) if policy_path.is_file() else {}
    mcp_takeover = policy_doc.get("computer", {}).get("mcp_mouse_takeover")
    check(sec, "obuntu-mcp --self-test --computer passes & [computer].mcp_mouse_takeover defaults to false",
          r_mcp.returncode == 0 and mcp_takeover is False,
          f"rc={r_mcp.returncode} mcp_mouse_takeover={mcp_takeover!r} err={r_mcp.stderr[:200]!r}")


def main() -> int:
    _assert_disposable_vm()
    ap = argparse.ArgumentParser(description="Wave 5 Full-Stack Throwaway-VM E2E Proof")
    ap.add_argument("--out", default="wave5-e2e-out", help="Directory for JSON summary report")
    args = ap.parse_args()

    out_dir = pathlib.Path(args.out)
    out_dir.mkdir(parents=True, exist_ok=True)

    t0 = time.time()
    S = Session()
    work = pathlib.Path(tempfile.mkdtemp(prefix="wave5-e2e-"))
    try:
        test_section_1_quickshell_ui(S)
        test_section_2_installer_and_open(S, work)
        test_section_3_clipboard(S)
        test_section_4_memory_and_llm(S)
        test_section_5_pqc_and_kernel(S, work)
        test_section_6_ram_capture(S)
        test_section_7_pkg_malware_mcp(S, work)
    finally:
        shutil.rmtree(work, ignore_errors=True)

    elapsed = round(time.time() - t0, 2)
    passed = sum(1 for r in RESULTS if r["ok"])
    failed = sum(1 for r in RESULTS if not r["ok"])
    report = {
        "passed": passed,
        "failed": failed,
        "total": len(RESULTS),
        "elapsed_seconds": elapsed,
        "results": RESULTS,
    }
    (out_dir / "report.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(f"\nSUMMARY: {passed}/{len(RESULTS)} PASSED, {failed} FAILED ({elapsed}s)", flush=True)
    return 0 if failed == 0 else 1


if __name__ == "__main__":
    raise SystemExit(main())
