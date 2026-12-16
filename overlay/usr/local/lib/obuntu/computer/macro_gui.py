"""Macro recorder in native Obuntu forms (no terminal).

`obuntu-computer macro record [NAME] --gui` runs a loop of obuntu-form steps:
  1. "What should happen next?" in plain words ("click Night Light in Settings",
     "type hello into Search and press Enter", "press Ctrl+L", "open firefox",
     "go to github.com", "wait 2") or "click" + "under the pointer".
  2. The step is resolved against the app's accessibility tree (no screenshots for
     word targets) and shown as one line, so the user can add it or try again.
  3. Finish saves and shows the numbered step list; Discard throws everything away.

Typed text into a password/sensitive field is replaced with {{secret}}; other text
goes through ai.providers.redact_text. Nothing is typed or clicked while recording.
"""
from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import time
from typing import Any, Callable

from .macros import save_macro, slugify_macro_name

MAX_STEPS = 40
EXAMPLES = ("click Night Light in Settings · type hello into Search and press Enter · "
            "press Ctrl+L · open firefox · go to github.com · scroll down · wait 2")

AskFn = Callable[[dict[str, Any]], "dict[str, Any] | None"]


def form_ask(spec: dict[str, Any]) -> dict[str, Any] | None:
    """Show an obuntu-form. Returns its JSON ({"ok":bool,"values":{}}), or None if no shell is running."""
    exe = shutil.which("obuntu-form")
    if not exe:
        return None
    r = subprocess.run([exe, json.dumps(spec)], capture_output=True, text=True)
    if r.returncode == 2:
        return None
    try:
        out = json.loads(r.stdout.strip() or "{}")
    except ValueError:
        out = {}
    out.setdefault("ok", r.returncode == 0)
    out.setdefault("values", {})
    return out


# ---------------------------------------------------------------- words -> step

_URL_RE = re.compile(r"^(https?://\S+|[\w-]+(\.[\w-]+)+(/\S*)?)$", re.I)
_SUBMIT_RE = re.compile(r"\s*(,?\s*(and|then)\s+)?(press|hit)\s+(enter|return)\s*$", re.I)


def _unquote(s: str) -> str:
    s = s.strip()
    if len(s) >= 2 and s[0] == s[-1] and s[0] in "\"'“”‘’":
        return s[1:-1]
    if len(s) >= 2 and s[0] in "“‘" and s[-1] in "”’":
        return s[1:-1]
    return s


def parse_step_words(text: str) -> dict[str, Any] | None:
    """Turn one plain-language step into a macro step dict (target may be "" = fill from pointer).

    Adds "app" (a window hint from a trailing "in <app>") which is resolved and removed later."""
    t = " ".join(str(text or "").split())
    if not t:
        return None
    low = t.lower()

    m = re.fullmatch(r"(wait|pause|sleep)(\s+for)?(\s+([\d.]+))?(\s*(s|sec|secs|seconds?))?", low)
    if m:
        try:
            sec = float(m.group(4) or 1.0)
        except ValueError:
            sec = 1.0
        return {"action": "wait", "seconds": max(0.1, min(10.0, sec))}

    m = re.fullmatch(r"(press|key|shortcut|hit)\s+(.+)", t, re.I)
    if m and not low.startswith("press on "):
        return {"action": "key", "text": _unquote(m.group(2))}

    m = re.fullmatch(r"scroll(\s+(up|down|left|right))?(\s+(\d+))?(\s+(in|on)\s+(.+))?", t, re.I)
    if m:
        st: dict[str, Any] = {"action": "scroll", "direction": (m.group(2) or "down").lower()}
        if m.group(4):
            st["amount"] = int(m.group(4))
        if m.group(7):
            st["target"] = _unquote(m.group(7))
        return st

    m = re.fullmatch(r"(go to|visit|browse to|open url|open)\s+(\S+)", t, re.I)
    if m and _URL_RE.match(m.group(2)) and (m.group(1).lower() != "open" or "." in m.group(2)):
        url = m.group(2)
        if not re.match(r"https?://", url, re.I):
            url = "https://" + url
        return {"action": "open_url", "text": url}

    m = re.fullmatch(r"(switch to|go to)\s+(the\s+)?tab\s+(.+)", t, re.I)
    if m:
        return {"action": "switch_tab", "target": _unquote(m.group(3))}

    m = re.fullmatch(r"(focus|switch to)\s+(the\s+)?(window\s+)?(.+)", t, re.I)
    if m:
        return {"action": "focus_window", "target": _unquote(m.group(4))}

    m = re.fullmatch(r"(open app|open|launch|start|run)\s+(the\s+)?(app\s+)?(.+?)(\s+app)?", t, re.I)
    if m:
        return {"action": "open_app", "target": _unquote(m.group(4))}

    m = re.fullmatch(r"recipe\s+(\S+)(\s+(.+))?", t, re.I)
    if m:
        st = {"action": "recipe", "target": m.group(1)}
        if m.group(3):
            st["text"] = m.group(3)
        return st

    m = re.fullmatch(r"(drag)\s+(.+?)\s+(to|onto|into)\s+(.+)", t, re.I)
    if m:
        return {"action": "drag", "target": _unquote(m.group(2)), "to_target": _unquote(m.group(4))}

    m = re.fullmatch(r"(type|enter|write|fill in)\s+(.*)", t, re.I)
    if m:
        body = m.group(2)
        submit = False
        sm = _SUBMIT_RE.search(body)
        if sm:
            submit = True
            body = body[:sm.start()]
        target = ""
        qm = re.fullmatch(r"([\"'“‘].*?[\"'”’])\s+(into|in|on)\s+(.+)", body)
        if qm:
            text_part, target = qm.group(1), qm.group(3)
        else:
            parts = re.split(r"\s+into\s+", body, maxsplit=1)
            text_part = parts[0]
            if len(parts) > 1:
                target = parts[1]
        st = {"action": "type", "text": _unquote(text_part)}
        if target:
            st["target"] = _unquote(re.sub(r"^the\s+", "", target.strip(), flags=re.I))
        if submit:
            st["submit"] = True
        if not st["text"]:
            return None
        return st

    m = re.fullmatch(r"(double[- ]?click|right[- ]?click|middle[- ]?click|click( on)?|tap|press on|select|choose|hover( over)?|point at)(\s+(.+))?", t, re.I)
    if m:
        verb = m.group(1).lower()
        st = {"action": "hover" if verb.startswith(("hover", "point")) else "click",
              "target": _unquote(re.sub(r"^the\s+", "", (m.group(4) or "").strip(), flags=re.I))}
        if verb.startswith("double"):
            st["double"] = True
        elif verb.startswith("right"):
            st["right"] = True
        elif verb.startswith("middle"):
            st["middle"] = True
        return st
    return None


def split_app_hint(target: str, window_names: list[str]) -> tuple[str, str]:
    """'Night Light in Settings' -> ('Night Light', 'Settings') when a window matches 'Settings'."""
    m = re.fullmatch(r"(.+?)\s+(in|on)\s+(the\s+)?(.+?)(\s+(app|window))?", target or "", re.I)
    if not m:
        return target, ""
    app = m.group(4).strip()
    al = app.lower()
    if any(al in n.lower() for n in window_names if n):
        return m.group(1).strip(), app
    return target, ""


def describe_step(st: dict[str, Any]) -> str:
    a = st.get("action")
    tgt = st.get("target", "")
    if a == "click":
        verb = "Double-click" if st.get("double") else "Right-click" if st.get("right") else "Middle-click" if st.get("middle") else "Click"
        return f"{verb} “{tgt}”"
    if a == "hover":
        return f"Point at “{tgt}”"
    if a == "type":
        s = f"Type “{st.get('text', '')}”" + (f" into “{tgt}”" if tgt else "")
        return s + (", then press Enter" if st.get("submit") else "")
    if a == "key":
        return f"Press {st.get('text', '')}"
    if a == "open_app":
        return f"Open {tgt}"
    if a == "open_url":
        return f"Go to {st.get('text', '')}"
    if a == "switch_tab":
        return f"Switch to the “{tgt}” tab"
    if a == "focus_window":
        return f"Switch to {tgt}"
    if a == "drag":
        return f"Drag “{tgt}” to “{st.get('to_target', '')}”"
    if a == "scroll":
        return f"Scroll {st.get('direction', 'down')}" + (f" in “{tgt}”" if tgt else "")
    if a == "wait":
        return f"Wait {st.get('seconds', 1.0):g} s"
    if a == "recipe":
        return f"Run the {tgt} shortcut" + (f" ({st['text']})" if st.get("text") else "")
    return str(a)


# ---------------------------------------------------------------- resolving targets (live desktop)

def _app_name(win: dict[str, Any]) -> str:
    cls = str(win.get("class") or win.get("initialClass") or "")
    title = str(win.get("title") or "")
    if cls:
        short = cls.split(".")[-1]
        return short[:1].upper() + short[1:]
    return title[:40] or "the active window"


class DesktopResolver:
    """Finds a named control (accessibility tree only, no screenshot) or the control under the pointer."""

    def windows(self) -> tuple[list[dict[str, Any]], dict[str, Any], list[dict[str, Any]]]:
        # Outside a desktop session AT-SPI aborts the whole process (dbind), so bail out first.
        if not os.environ.get("HYPRLAND_INSTANCE_SIGNATURE") or not os.environ.get("DBUS_SESSION_BUS_ADDRESS"):
            raise RuntimeError("no desktop session")
        from .perception import get_hyprland_context
        mons, wins, active, _ = get_hyprland_context()
        return wins, active, mons

    def window_names(self) -> list[str]:
        try:
            wins, _, _ = self.windows()
        except Exception:
            return []
        out = []
        for w in wins:
            out += [str(w.get("class") or ""), str(w.get("title") or ""), str(w.get("initialClass") or "")]
        return out

    def find(self, target: str, app: str = "") -> dict[str, Any]:
        """-> {found, name, role, app, sensitive}"""
        from . import ScreenState
        from .perception import collect_atspi_elements, resolve_target
        from .safety import is_sensitive_window
        try:
            wins, active, mons = self.windows()
        except Exception:
            return {"found": False, "app": "", "error": "Can't see the desktop (is Hyprland running?)"}
        win = active
        if app:
            al = app.lower()
            for w in wins:
                if al in str(w.get("class", "")).lower() or al in str(w.get("title", "")).lower():
                    win = w
                    break
        els = []
        try:
            from .browser_cdp import collect_cdp_elements, is_chromium_window
            if is_chromium_window(str(win.get("class", ""))):
                els, _ = collect_cdp_elements(win, max_elements=60, redact_pii=True)
        except Exception:
            els = []
        try:
            els = els + collect_atspi_elements(win, max_elements=120, redact_pii=True)
        except Exception:
            pass
        state = ScreenState(timestamp=time.time(), monitors=mons, windows=wins, active_window=win,
                            cursor=(0, 0), elements=els, tiers_used=["atspi"])
        hit = resolve_target(target, state) if els else None
        sens_win, _ = is_sensitive_window(win)
        if not hit or hit[4] is None:
            return {"found": False, "app": _app_name(win), "sensitive": bool(sens_win)}
        el = hit[4]
        return {"found": True, "name": el.name, "role": el.role, "app": _app_name(win),
                "sensitive": bool(el.sensitive or sens_win)}

    def under_pointer(self, delay_s: float = 3.0) -> dict[str, Any]:
        from .hypr_ipc import cursor_pos
        from .macros import _element_under_cursor
        from .perception import find_window_at, observe_window
        from .safety import is_sensitive_window
        import pathlib
        if not os.environ.get("HYPRLAND_INSTANCE_SIGNATURE"):
            return {"found": False, "app": "", "error": "Can't see the desktop (is Hyprland running?)"}
        time.sleep(delay_s)
        pos = cursor_pos()
        if pos is None:
            return {"found": False, "app": "", "error": "Couldn't read the pointer position."}
        try:
            wins, active, _ = self.windows()
        except Exception:
            return {"found": False, "app": "", "error": "Can't see the desktop (is Hyprland running?)"}
        win = find_window_at(pos[0], pos[1], wins, active_workspace=str(active.get("workspace", ""))) or active
        sens_win, _ = is_sensitive_window(win)
        shot = ""
        try:
            els, shot = observe_window(win, redact_pii=True)
            el = _element_under_cursor(els, pos[0], pos[1])
        finally:
            if shot:
                pathlib.Path(shot).unlink(missing_ok=True)
        if el is None or not el.name:
            return {"found": False, "app": _app_name(win), "sensitive": bool(sens_win),
                    "error": "Nothing with a name is under the pointer there."}
        return {"found": True, "name": el.name, "role": el.role, "app": _app_name(win),
                "sensitive": bool(el.sensitive or sens_win)}


# ---------------------------------------------------------------- the form loop

def _redact(text: str) -> str:
    try:
        from ai import providers as ap
        return ap.redact_text(text)
    except Exception:
        return text


def _steps_text(steps: list[dict[str, Any]], limit: int = 10) -> str:
    if not steps:
        return "No steps yet. Describe the first thing to do, in your own words."
    shown = steps[-limit:]
    start = len(steps) - len(shown) + 1
    lines = [f"{i}. {describe_step(s)}" for i, s in enumerate(shown, start)]
    if start > 1:
        lines.insert(0, f"… {start - 1} earlier")
    return "\n".join(lines)


def record_macro_gui(name: str = "", *, description: str = "", ask: AskFn = form_ask,
                     resolver: Any = None) -> tuple[bool, str]:
    """Run the recorder in forms. Returns (ok, message); message "no-gui" when no Obuntu shell is running."""
    resolver = resolver or DesktopResolver()
    slug = slugify_macro_name(name) if name else ""
    if not slug:
        r = ask({"title": "Record a macro", "icon": "󰑋",
                 "text": "A macro is a list of steps Pilot can replay later. Give it a short name.",
                 "ok": "Start recording",
                 "fields": [{"id": "name", "type": "text", "label": "Name", "placeholder": "e.g. night-light", "value": name},
                            {"id": "desc", "type": "text", "label": "What it does (optional)", "value": description}]})
        if r is None:
            return False, "no-gui"
        if not r.get("ok"):
            return False, "cancelled"
        vals = r.get("values") or {}
        slug = slugify_macro_name(str(vals.get("name") or ""))
        description = str(vals.get("desc") or description)
        if not slug:
            ask({"title": "That name won't work", "text": "Use letters, digits and hyphens, for example night-light.",
                 "ok": "OK", "cancel": ""})
            return False, "invalid macro name"

    steps: list[dict[str, Any]] = []
    last_text, last_source, hint = "", "words", ""
    while True:
        nxt = [{"value": "add", "label": "Add this step"}]
        if steps:
            nxt += [{"value": "finish", "label": "Finish and save", "hint": f"{len(steps)} step{'s' if len(steps) != 1 else ''}"},
                    {"value": "undo", "label": "Remove the last step"}]
        spec = {
            "title": f"Recording “{slug}”", "icon": "󰑋",
            "text": (hint + "\n\n" if hint else "") + _steps_text(steps),
            "ok": "Continue", "cancel": "Discard",
            "fields": [
                {"id": "step", "type": "text", "label": "What should happen next?", "value": last_text,
                 "placeholder": "click Night Light in Settings", "help": "Examples: " + EXAMPLES},
                {"id": "source", "type": "choice", "label": "Find the control", "value": last_source, "options": [
                    {"value": "words", "label": "From my words"},
                    {"value": "pointer", "label": "Under the pointer",
                     "hint": "Write just “click” or “type hello”, press Continue, then point at the control within 3 seconds"}]},
                {"id": "next", "type": "choice", "label": "Then", "value": "add", "options": nxt},
            ],
        }
        r = ask(spec)
        if r is None:
            return False, "no-gui"
        if not r.get("ok"):
            if steps:
                c = ask({"title": "Discard this recording?", "text": f"The {len(steps)} recorded steps will be thrown away.",
                         "ok": "Discard", "cancel": "Keep recording", "danger": True})
                if c is not None and not c.get("ok"):
                    hint = ""
                    continue
            return False, "cancelled"
        vals = r.get("values") or {}
        action = str(vals.get("next") or "add")
        text = str(vals.get("step") or "").strip()
        source = str(vals.get("source") or "words")
        last_source = source
        if action == "undo" and steps:
            gone = steps.pop()
            hint, last_text = f"Removed: {describe_step(gone)}", ""
            continue
        if action == "finish" or (not text and steps and action != "add"):
            break
        if not text:
            hint = ("Describe a step first, or choose “Finish and save”." if steps
                    else "Describe a step first, for example: " + EXAMPLES.split(" · ")[0])
            continue
        step = parse_step_words(text)
        if step is None:
            hint, last_text = f"I didn't understand “{text}”. Try one of: {EXAMPLES}", text
            continue

        info, sensitive = "", False
        needs_target = step["action"] in ("click", "hover", "type", "scroll", "drag")
        if needs_target and (source == "pointer" or not step.get("target")) and step["action"] != "drag":
            if step["action"] == "type" and not step.get("target") and source != "pointer":
                info = "Pilot will type into whatever has the keyboard focus when the macro plays."
            else:
                res = resolver.under_pointer()
                if not res.get("found"):
                    hint, last_text = (res.get("error") or "Nothing under the pointer.") + " Try again.", text
                    continue
                step["target"] = res["name"]
                sensitive = bool(res.get("sensitive"))
                info = f"Found “{res['name']}” ({res.get('role') or 'control'}) in {res.get('app') or 'the window'}."
        elif needs_target and step.get("target"):
            tgt, app = split_app_hint(step["target"], resolver.window_names())
            step["target"] = tgt
            res = resolver.find(tgt, app)
            sensitive = bool(res.get("sensitive"))
            if res.get("found"):
                info = f"Found “{res['name']}” ({res.get('role') or 'control'}) in {res.get('app') or 'the window'}."
                step["target"] = res["name"]
            else:
                where = res.get("app") or app or "the active window"
                info = (res.get("error") or f"Couldn't see “{tgt}” in {where} right now.") + \
                    " You can add it anyway; Pilot looks for it again when the macro plays."
            if step["action"] == "drag":
                res2 = resolver.find(step["to_target"], app)
                if res2.get("found"):
                    step["to_target"] = res2["name"]
        elif step["action"] == "open_app":
            info = "Pilot opens this app by name when the macro plays."

        if step["action"] == "type":
            if sensitive:
                step["text"] = "{{secret}}"
                info += " This is a password or private field, so the text is replaced with {{secret}}; you'll be asked for it each time."
            else:
                step["text"] = _redact(step["text"])

        c = ask({"title": "Add this step?", "icon": "󰑋",
                 "text": f"{len(steps) + 1}. {describe_step(step)}\n\n{info}".strip(),
                 "ok": "Add step", "cancel": "Try again"})
        if c is None:
            return False, "no-gui"
        if c.get("ok"):
            steps.append(step)
            hint, last_text = f"Added: {describe_step(step)}", ""
            if len(steps) >= MAX_STEPS:
                hint = f"That's the limit of {MAX_STEPS} steps."
                break
        else:
            hint, last_text = "Not added. Change the words or point at the control again.", text

    ok, msg = save_macro(slug, steps, description=description)
    if ok:
        listing = "\n".join(f"{i}. {describe_step(s)}" for i, s in enumerate(steps, 1))
        ask({"title": f"Saved “{slug}”", "icon": "󰄬",
             "text": f"{listing}\n\nRun it any time: ask Pilot to “run macro {slug}”.",
             "ok": "Done", "cancel": ""})
    else:
        ask({"title": "Couldn't save the macro", "text": msg, "ok": "OK", "cancel": ""})
    return ok, msg
