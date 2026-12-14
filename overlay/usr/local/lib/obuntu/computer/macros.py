"""
User-Recorded & Trajectory-Saved Semantic Macro Engine for Obuntu Computer Control.

Lets ANY weak/local model (or Zero-LLM fast router saying `run macro <name>`) execute
multi-step desktop workflows reliably in 1 single action:
  - Stores durable SEMANTIC targets (e.g. button label "New pull request"), NOT brittle raw pixels!
  - Supports `{{param}}` placeholders for reusable parameterized workflows.
  - Zero `/dev/input` / root keylogger privileges required: record interactively via live
    hovered-window snapshots (`obuntu-computer macro record <name>`) OR save any
    successful agent session with `obuntu-computer macro save-last <name>` (or `--save-macro`)!
  - Security guarantees:
      * Strict slugified macro names + symlink rejection + `O_NOFOLLOW` atomic writes
      * Never stores password/sensitive text (scrubbed on save & interactive record)
      * Runs `classify_action_safety()` + HUD approval gate on EVERY replayed step
      * Respects physical mouse takeover, Double-Escape, and Pause between & during wait steps
      * No nested macro recursion (capped at 40 steps)
"""
from __future__ import annotations

import datetime
import json
import os
import pathlib
import re
import sys
import time
from typing import Any

from . import LAST_RUN_PATH, UIElement
from .actuator import WaylandActuator
from .browser_cdp import activate_tab
from .hypr_ipc import cursor_pos
from .perception import (
    cleanup_state_files,
    find_window_at,
    get_hyprland_context,
    observe_desktop,
    observe_window,
    resolve_target,
)
from .recipes import run_recipe
from .safety import HumanOverrideMonitor, classify_action_safety, is_sensitive_window, log_computer_audit

for _lib in (
    pathlib.Path("/usr/local/lib/obuntu"),
    pathlib.Path(__file__).resolve().parent.parent,
):
    if _lib.is_dir() and str(_lib) not in sys.path:
        sys.path.insert(0, str(_lib))

import ai_providers as ap  # noqa: E402

MACROS_DIR = pathlib.Path(os.environ.get("XDG_CONFIG_HOME", pathlib.Path.home() / ".config")) / "obuntu" / "computer-macros"

ALLOWED_MACRO_ACTIONS = frozenset({
    "open_app",
    "open_url",
    "focus_window",
    "switch_tab",
    "recipe",
    "click",
    "hover",
    "drag",
    "type",
    "key",
    "scroll",
    "wait",
})

PARAM_RE = re.compile(r"\{\{([a-zA-Z0-9_-]{1,32})\}\}")


def slugify_macro_name(name: str) -> str:
    slug = re.sub(r"[^a-z0-9_-]+", "-", (name or "").strip().lower()).strip("-_")
    return slug[:48]


def _macro_path(name: str, *, create_dir: bool = False) -> pathlib.Path | None:
    slug = slugify_macro_name(name)
    if not slug:
        return None
    if create_dir:
        MACROS_DIR.mkdir(parents=True, exist_ok=True)
        try:
            os.chmod(MACROS_DIR, 0o700)
        except Exception:
            pass
    raw_p = MACROS_DIR / f"{slug}.json"
    if raw_p.is_symlink():
        return None
    p = raw_p.resolve()
    if p.parent != MACROS_DIR.resolve():
        return None
    return p


def _atomic_write_json(path: pathlib.Path, data: dict[str, Any]) -> None:
    if path.is_symlink():
        raise OSError(f"Refusing to overwrite symlink: {path}")
    tmp = path.with_suffix(f".{os.getpid()}.tmp")
    flags = os.O_WRONLY | os.O_CREAT | os.O_TRUNC | getattr(os, "O_NOFOLLOW", 0)
    fd = os.open(tmp, flags, 0o600)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as f:
            f.write(json.dumps(data, indent=2) + "\n")
    except Exception:
        tmp.unlink(missing_ok=True)
        raise
    os.replace(tmp, path)


def list_macro_names() -> list[str]:
    if not MACROS_DIR.is_dir():
        return []
    return sorted(p.stem for p in MACROS_DIR.glob("*.json") if p.is_file() and not p.is_symlink())


def load_macro(name: str) -> dict[str, Any] | None:
    p = _macro_path(name, create_dir=False)
    if p is None or not p.is_file():
        return None
    try:
        data = json.loads(p.read_text(encoding="utf-8"))
        if isinstance(data, dict) and isinstance(data.get("steps"), list):
            return data
    except Exception:
        pass
    return None


def _extract_params(steps: list[dict[str, Any]]) -> list[str]:
    found: list[str] = []
    for st in steps:
        for v in st.values():
            if isinstance(v, str):
                for m in PARAM_RE.findall(v):
                    if m not in found:
                        found.append(m)
    return found


def save_macro(name: str, steps: list[dict[str, Any]], *, description: str = "") -> tuple[bool, str]:
    slug = slugify_macro_name(name)
    if not slug:
        return False, "invalid macro name (use letters, digits, hyphens, underscores)"
    clean_steps: list[dict[str, Any]] = []
    for st in steps[:40]:
        if not isinstance(st, dict):
            continue
        act = str(st.get("action") or "").strip().lower()
        if act not in ALLOWED_MACRO_ACTIONS:
            continue
        item: dict[str, Any] = {"action": act}
        for k in ("target", "to_target", "text", "direction"):
            if st.get(k):
                item[k] = str(st[k])[:300]
        for k in ("submit", "double", "right", "middle", "triple"):
            if st.get(k):
                item[k] = True
        if act == "scroll" and st.get("amount") is not None:
            try:
                item["amount"] = max(1, min(15, int(st["amount"])))
            except (ValueError, TypeError):
                item["amount"] = 4
        if act == "wait":
            try:
                item["seconds"] = max(0.1, min(10.0, float(st.get("seconds", 1.0))))
            except (ValueError, TypeError):
                item["seconds"] = 1.0
        clean_steps.append(item)

    if not clean_steps:
        return False, "macro has no valid replayable steps"

    p = _macro_path(slug, create_dir=True)
    if p is None:
        return False, "invalid macro storage path"
    payload = {
        "name": slug,
        "description": description.strip()[:200],
        "created_at": datetime.datetime.now(datetime.timezone.utc).isoformat(),
        "params": _extract_params(clean_steps),
        "steps": clean_steps,
    }
    _atomic_write_json(p, payload)
    return True, f"saved macro '{slug}' ({len(clean_steps)} steps) to {p}"


def delete_macro(name: str) -> tuple[bool, str]:
    p = _macro_path(name, create_dir=False)
    if p is None or not p.is_file():
        return False, f"macro '{name}' not found"
    p.unlink(missing_ok=True)
    return True, f"deleted macro '{slugify_macro_name(name)}'"


def save_last_run_trajectory(goal: str, steps: list[dict[str, Any]]) -> None:
    """Persists the last successful run's cleaned, non-sensitive semantic steps in 0700 runtime dir."""
    if not steps:
        return
    try:
        LAST_RUN_PATH.parent.mkdir(parents=True, exist_ok=True)
        _atomic_write_json(LAST_RUN_PATH, {
            "goal": goal[:200],
            "saved_at": datetime.datetime.now(datetime.timezone.utc).isoformat(),
            "steps": steps[:40],
        })
    except Exception:
        pass


def save_macro_from_last(name: str, *, description: str = "") -> tuple[bool, str]:
    if LAST_RUN_PATH.is_symlink() or not LAST_RUN_PATH.is_file():
        return False, "no recent successful computer-control session found to save"
    try:
        data = json.loads(LAST_RUN_PATH.read_text(encoding="utf-8"))
        steps = data.get("steps") or []
        desc = description or str(data.get("goal") or "")
        return save_macro(name, steps, description=desc)
    except Exception as e:
        return False, f"could not read last-run trajectory: {e}"


def parse_macro_params(raw: str | dict[str, str] | None, declared: list[str]) -> dict[str, str]:
    if isinstance(raw, dict):
        return {str(k).strip(): str(v) for k, v in raw.items()}
    s = (raw or "").strip()
    if not s:
        return {}
    out: dict[str, str] = {}
    if "=" in s:
        for chunk in re.split(r"[,;\n]+", s):
            if "=" in chunk:
                k, v = chunk.split("=", 1)
                if k.strip():
                    out[k.strip()] = v.strip()
    if not out:
        if declared:
            out[declared[0]] = s
        out["arg"] = s
    return out


def _subst(val: str, params: dict[str, str]) -> tuple[str, list[str]]:
    missing: list[str] = []
    def repl(m: re.Match[str]) -> str:
        k = m.group(1)
        if k in params:
            return params[k]
        if k not in missing:
            missing.append(k)
        return m.group(0)
    return PARAM_RE.sub(repl, val), missing


def _element_under_cursor(elements: list[UIElement], cx: int, cy: int) -> UIElement | None:
    hits = [
        el for el in elements
        if el.rect.x <= cx <= el.rect.x + el.rect.w and el.rect.y <= cy <= el.rect.y + el.rect.h
    ]
    if not hits:
        return None
    hits.sort(key=lambda e: (not e.clickable, e.rect.area))
    return hits[0]


def record_macro_interactive(name: str, *, description: str = "") -> tuple[bool, str]:
    """
    Zero-privilege interactive semantic macro recorder for Hyprland/Wayland.
    Identifies the actual window under the mouse cursor (NOT the recorder terminal!) and
    records durable semantic element labels while scrubbing password/sensitive inputs.
    """
    slug = slugify_macro_name(name)
    if not slug:
        return False, "invalid macro name"

    print(f"=== Recording Obuntu Macro '{slug}' (Semantic Targets, Zero Keylogger) ===")
    print("Commands (hover ANY control in ANY window before c / t / ts / d):")
    print("  c              snapshot CLICK on element under mouse cursor")
    print("  dc / rc        snapshot DOUBLE-CLICK / RIGHT-CLICK under cursor")
    print("  h              snapshot HOVER on element under cursor")
    print("  d              snapshot DRAG from cursor position -> second cursor position")
    print("  t <text>       snapshot TYPE into element under cursor (supports {{param}})")
    print("  ts <text>      snapshot TYPE + Enter into element under cursor")
    print("  k <combo>      add keyboard shortcut (e.g. k Ctrl+l)")
    print("  a <app>        add open_app (e.g. a brave)")
    print("  u <url>        add open_url (e.g. u https://github.com)")
    print("  tab <query>    add switch_tab (CDP browser tab)")
    print("  r <name> [arg] add built-in recipe (e.g. r new_tab)")
    print("  w [sec]        add wait (default 1.0s)")
    print("  undo | list | done | cancel\n")

    steps: list[dict[str, Any]] = []

    def snap_cursor_target() -> tuple[str, bool]:
        pos = cursor_pos()
        if pos is None:
            return "", False
        _, windows, active, _ = get_hyprland_context()
        hovered_win = find_window_at(pos[0], pos[1], windows, active_workspace=str(active.get("workspace", ""))) or active
        sens_win, _ = is_sensitive_window(hovered_win)
        shot = ""
        try:
            els, shot = observe_window(hovered_win, redact_pii=True)
            el = _element_under_cursor(els, pos[0], pos[1])
            if el is not None:
                return el.name, bool(el.sensitive or sens_win)
            return f"{pos[0]},{pos[1]}", bool(sens_win)
        finally:
            if shot:
                pathlib.Path(shot).unlink(missing_ok=True)

    while len(steps) < 40:
        try:
            line = input(f"[rec {slug} #{len(steps) + 1}]> ").strip()
        except (EOFError, KeyboardInterrupt):
            print("\nRecording cancelled.")
            return False, "cancelled"
        if not line:
            continue
        low = line.lower()
        if low in ("cancel", "abort", "q", "quit"):
            return False, "cancelled"
        if low in ("done", "save"):
            return save_macro(slug, steps, description=description)
        if low == "undo":
            if steps:
                popped = steps.pop()
                print(f"  removed: {popped}")
            else:
                print("  nothing to undo")
            continue
        if low == "list":
            for i, s in enumerate(steps, 1):
                print(f"  {i}. {s}")
            continue

        if low in ("c", "dc", "rc", "h"):
            tgt, _ = snap_cursor_target()
            if not tgt:
                print("  could not read cursor position (is Hyprland running?)")
                continue
            step: dict[str, Any] = {"action": "hover" if low == "h" else "click", "target": tgt}
            if low == "dc":
                step["double"] = True
            elif low == "rc":
                step["right"] = True
            steps.append(step)
            print(f"  + {step}")
            continue

        if low == "d":
            t1, _ = snap_cursor_target()
            if not t1:
                print("  could not capture start target")
                continue
            print(f"  start='{t1}'. Move cursor to DROP destination and press Enter...")
            try:
                input()
            except (EOFError, KeyboardInterrupt):
                print("\nDrag cancelled.")
                continue
            t2, _ = snap_cursor_target()
            if not t2:
                print("  could not capture end target")
                continue
            step = {"action": "drag", "target": t1, "to_target": t2}
            steps.append(step)
            print(f"  + {step}")
            continue

        parts = line.split(None, 1)
        cmd = parts[0].lower()
        rest = parts[1].strip() if len(parts) > 1 else ""

        if cmd in ("t", "ts") and rest:
            tgt, sens = snap_cursor_target()
            if sens:
                print("  [security] sensitive/password field detected — replacing literal text with {{secret}} placeholder!")
                rest = "{{secret}}"
            else:
                rest = ap.redact_text(rest)
            step = {"action": "type", "text": rest}
            if tgt:
                step["target"] = tgt
            if cmd == "ts":
                step["submit"] = True
            steps.append(step)
            print(f"  + {step}")
        elif cmd == "k" and rest:
            steps.append({"action": "key", "text": rest})
            print(f"  + key {rest}")
        elif cmd == "a" and rest:
            steps.append({"action": "open_app", "target": rest})
            print(f"  + open_app {rest}")
        elif cmd == "u" and rest:
            steps.append({"action": "open_url", "text": rest})
            print(f"  + open_url {rest}")
        elif cmd == "tab" and rest:
            steps.append({"action": "switch_tab", "target": rest})
            print(f"  + switch_tab {rest}")
        elif cmd == "r" and rest:
            rp = rest.split(None, 1)
            st_r: dict[str, Any] = {"action": "recipe", "target": rp[0]}
            if len(rp) > 1:
                st_r["text"] = rp[1]
            steps.append(st_r)
            print(f"  + {st_r}")
        elif cmd == "w":
            try:
                sec = max(0.1, min(10.0, float(rest or "1.0")))
            except ValueError:
                sec = 1.0
            steps.append({"action": "wait", "seconds": sec})
            print(f"  + wait {sec}s")
        else:
            print("  unrecognized command (use c, dc, rc, h, d, t <txt>, ts <txt>, k <key>, a <app>, u <url>, tab <q>, r <rec>, w, undo, done)")

    return save_macro(slug, steps, description=description)


def play_macro(
    name: str,
    raw_params: str | dict[str, str] | None = None,
    *,
    actuator: WaylandActuator,
    hud: Any = None,
    monitor: HumanOverrideMonitor | None = None,
    confirm_enabled: bool = True,
    redact_pii: bool = True,
    audit_source: str = "obuntu-computer",
    observe_override: Any = None,
) -> tuple[bool, str]:
    """
    Replays a user-saved macro step by step with FULL safety gating, live HUD highlights,
    physical mouse takeover / Double-Escape abort, and live semantic target re-resolution.
    """
    macro = load_macro(name)
    if macro is None:
        avail = list_macro_names()
        hint = f" (available: {', '.join(avail[:10])})" if avail else " (none saved yet — run `obuntu-computer macro record <name>`)"
        return False, f"macro '{name}' not found{hint}"

    steps = macro.get("steps") or []
    if not steps:
        return False, f"macro '{name}' has no steps"

    declared = [str(x) for x in (macro.get("params") or [])]
    params = parse_macro_params(raw_params, declared)

    # Pre-validate parameters before moving anything on screen
    resolved_steps: list[dict[str, Any]] = []
    missing_all: list[str] = []
    for raw_st in steps[:40]:
        if not isinstance(raw_st, dict):
            continue
        st_copy = dict(raw_st)
        for k in ("target", "to_target", "text"):
            if isinstance(st_copy.get(k), str):
                val, miss = _subst(st_copy[k], params)
                st_copy[k] = val
                for m in miss:
                    if m not in missing_all:
                        missing_all.append(m)
        resolved_steps.append(st_copy)
    if missing_all:
        return False, f"macro '{macro['name']}' missing required parameter(s): {', '.join(missing_all)}"

    obs_fn = observe_override or observe_desktop
    total = len(resolved_steps)
    done_count = 0

    for idx, step in enumerate(resolved_steps, 1):
        if monitor and monitor.aborted:
            return False, f"macro '{macro['name']}' aborted at step {idx}/{total}: {monitor.reason}"
        while monitor and monitor.is_paused() and not monitor.aborted:
            if hud:
                hud.update(status="paused", caption=f"Macro '{macro['name']}' paused ({idx}/{total})", step=idx, max_steps=total)
            time.sleep(0.2)
        if monitor and monitor.aborted:
            return False, f"macro '{macro['name']}' aborted at step {idx}/{total}: {monitor.reason}"

        act = str(step.get("action") or "").strip().lower()
        if act not in ALLOWED_MACRO_ACTIONS:
            return False, f"macro '{macro['name']}' contains unsupported action '{act}'"

        if act == "wait":
            try:
                sec = max(0.1, min(10.0, float(step.get("seconds", 1.0))))
            except (ValueError, TypeError):
                sec = 1.0
            if hud:
                hud.update(status="active", caption=f"Macro {macro['name']}: waiting {sec:.1f}s", step=idx, max_steps=total)
            if not actuator.dry_run:
                end_t = time.monotonic() + sec
                while time.monotonic() < end_t:
                    if monitor and monitor.aborted:
                        return False, f"macro '{macro['name']}' aborted during wait: {monitor.reason}"
                    time.sleep(min(0.1, max(0.01, end_t - time.monotonic())))
            done_count += 1
            continue

        obs_kw: dict[str, Any] = {"tier": "auto", "redact_pii": redact_pii}
        if observe_override is None and hud is not None:
            obs_kw["hud"] = hud
        st = obs_fn(**obs_kw)
        extra_states = []
        try:
            tgt = str(step.get("target") or "")
            to_tgt = str(step.get("to_target") or "")
            txt = str(step.get("text") or "")

            res = None
            res2 = None

            if act in ("click", "hover", "drag", "type", "scroll") and tgt:
                res = resolve_target(tgt, st)
            if act == "drag" and to_tgt:
                res2 = resolve_target(to_tgt, st)

            need_full = (
                (act in ("click", "hover", "drag", "type", "scroll") and bool(tgt) and res is None)
                or (act == "drag" and bool(to_tgt) and res2 is None)
            )
            if need_full and "ocr" not in st.tiers_used:
                kw_f: dict[str, Any] = {"tier": "full", "redact_pii": redact_pii}
                if observe_override is None and hud is not None:
                    kw_f["hud"] = hud
                st_f = obs_fn(**kw_f)
                extra_states.append(st)
                st = st_f
                if tgt:
                    res = resolve_target(tgt, st)
                if act == "drag" and to_tgt:
                    res2 = resolve_target(to_tgt, st)

            target_el = res[4] if res else (next((e for e in st.elements if e.focused), None) if act == "type" else None)
            dest_el = res2[4] if res2 else None

            # Full per-step safety gate (identical rules to autonomous agent!)
            confirmed = False
            if confirm_enabled:
                needs_c, reason = classify_action_safety(
                    act,
                    step,
                    active_window=st.active_window,
                    target_element=target_el,
                    dest_element=dest_el,
                )
                if needs_c:
                    if hud is None:
                        return False, f"macro '{macro['name']}' step {idx} requires confirmation ({reason}) but HUD unavailable"
                    summary = f"Macro {macro['name']} [{idx}/{total}]: {act} {tgt or txt[:40]}".strip()
                    if monitor:
                        monitor.suspend_mouse_takeover(True)
                    try:
                        dec = hud.request_confirmation(summary, reason, target_rect=(res[2] if res else None))
                    finally:
                        if monitor:
                            monitor.suspend_mouse_takeover(False)
                    if dec != "approve":
                        log_computer_audit("macro_step", step, source=audit_source, model=f"macro:{macro['name']}", status=f"user-{dec}", window=st.active_window.get("title", ""))
                        return False, f"macro '{macro['name']}' {dec} at step {idx}/{total} ({reason})"
                    confirmed = True

            addr = str(st.active_window.get("address", ""))
            ok = False
            detail = ""
            if act == "open_app":
                if hud:
                    hud.update(status="active", caption=f"Macro {macro['name']}: open {tgt}", step=idx, max_steps=total)
                ok, detail = actuator.open_app(tgt, st.windows)
            elif act == "open_url":
                if hud:
                    hud.update(status="active", caption=f"Macro {macro['name']}: open {txt[:40]}", step=idx, max_steps=total)
                ok, detail = actuator.open_url(txt)
            elif act == "focus_window":
                if hud:
                    hud.update(status="active", caption=f"Macro {macro['name']}: focus {tgt}", step=idx, max_steps=total)
                ok, detail = actuator.focus_window(tgt, st.windows)
            elif act == "switch_tab":
                if hud:
                    hud.update(status="active", caption=f"Macro {macro['name']}: tab {tgt}", step=idx, max_steps=total)
                ok, detail = (True, f"[dry-run] switch_tab({tgt})") if actuator.dry_run else activate_tab(tgt)
            elif act == "recipe":
                if hud:
                    hud.update(status="active", caption=f"Macro {macro['name']}: recipe {tgt}", step=idx, max_steps=total)
                ok, detail = run_recipe(tgt, txt, str(st.active_window.get("class", "")), actuator, expected_window_addr=addr, hud=hud)
            elif act == "click":
                if not res:
                    ok, detail = False, f"step {idx} click target '{tgt}' not found"
                else:
                    cx, cy, rect, lbl, el = res
                    if hud:
                        hud.update(status="active", caption=f"Macro {macro['name']}: click {lbl}", step=idx, max_steps=total, target_rect=rect, target_label=lbl, ripple=(cx, cy))
                    btn = "right" if step.get("right") else ("middle" if step.get("middle") else "left")
                    ok, detail = actuator.click_element(cx, cy, el=el, button=btn, double=bool(step.get("double")), triple=bool(step.get("triple")), expected_window_addr=addr)
            elif act == "hover":
                if not res:
                    ok, detail = False, f"step {idx} hover target '{tgt}' not found"
                else:
                    cx, cy, rect, lbl, _ = res
                    if hud:
                        hud.update(status="active", caption=f"Macro {macro['name']}: hover {lbl}", step=idx, max_steps=total, target_rect=rect, target_label=lbl)
                    ok, detail = actuator.hover(cx, cy)
            elif act == "drag":
                if not res or not res2:
                    ok, detail = False, f"step {idx} drag targets '{tgt}' -> '{to_tgt}' not found"
                else:
                    if hud:
                        hud.update(status="active", caption=f"Macro {macro['name']}: drag {res[3]} -> {res2[3]}", step=idx, max_steps=total, target_rect=res2[2], target_label=res2[3])
                    btn = "right" if step.get("right") else ("middle" if step.get("middle") else "left")
                    ok, detail = actuator.drag(res[0], res[1], res2[0], res2[1], button=btn, expected_window_addr=addr)
            elif act == "type":
                if tgt and not res:
                    ok, detail = False, f"step {idx} type target '{tgt}' not found"
                else:
                    pos = (res[0], res[1]) if res else None
                    if hud:
                        hud.update(status="active", caption=f"Macro {macro['name']}: type into {res[3] if res else 'field'}", step=idx, max_steps=total, target_rect=(res[2] if res else None))
                    ok, detail = actuator.type_into_element(txt, target_pos=pos, el=(res[4] if res else None), expected_window_addr=addr, submit=bool(step.get("submit")))
            elif act == "key":
                if hud:
                    hud.update(status="active", caption=f"Macro {macro['name']}: key {txt}", step=idx, max_steps=total)
                ok, detail = actuator.press_key(txt)
            elif act == "scroll":
                pos = (res[0], res[1]) if res else None
                try:
                    amt = max(1, min(15, int(step.get("amount", 4))))
                except (ValueError, TypeError):
                    amt = 4
                ok, detail = actuator.scroll(str(step.get("direction", "down")), amt, pos=pos)

            log_computer_audit("macro_step", step, source=audit_source, model=f"macro:{macro['name']}", status="ok" if ok else "err", window=st.active_window.get("title", ""), confirmed=confirmed)
            if not ok:
                return False, f"macro '{macro['name']}' failed at step {idx}/{total}: {detail}"
            done_count += 1
            if not actuator.dry_run and idx < total:
                time.sleep(0.25)
        finally:
            cleanup_state_files(st)
            for es in extra_states:
                cleanup_state_files(es)

    return True, f"completed macro '{macro['name']}' ({done_count}/{total} steps)"
