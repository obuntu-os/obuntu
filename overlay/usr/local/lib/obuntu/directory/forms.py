"""The guided policy form of Obuntu Directory: policy file <-> form values. Pure (no GUI calls), so it is unit-tested.

The form only touches the keys it lists. Every other key in the published policy (firewall rules, apt sources, 802.1X Wi-Fi,
browser policy, targets...) is carried over unchanged, so editing in the window never drops what was set by a file.
"""
from __future__ import annotations

import copy

from directory.core import DirectoryError

META = ("schema", "org", "serial", "issued", "expires", "targets", "description", "lock")

# (section, key, label, kind, options)
POLICY_FORM = [
    ("screen", "lock_after_seconds", "Lock the screen after (seconds, empty = leave alone)", "int", None),
    ("usb", "storage", "USB storage", "enum", ["allow", "audit", "block"]),
    ("ai", "mode", "AI", "enum", ["local", "hybrid", "cloud"]),
    ("ai", "allow_cloud_providers", "Cloud AI providers", "bool", ("Allow", "Block")),
    ("ai", "computer_control", "AI agents may control the desktop", "bool", ("Allow", "Block")),
    ("ai", "allow_secret_requests", "AI agents may ask for passwords privately", "bool", ("Allow", "Block")),
    ("ai", "allow_phone_companion", "Phone companion", "bool", ("Allow", "Block")),
    ("voice", "cloud_dictation", "Cloud voice dictation", "bool", ("Allow", "Block")),
    ("firewall", "enabled", "Firewall", "bool", ("On", "Off")),
]


def _opt(value, label, hint=""):
    return {"value": value, "label": label, "hint": hint}


def form_fields(cur: dict) -> list[dict]:
    """obuntu-form fields filled from the current policy (a parsed TOML dict, or {})."""
    out = []
    for sec, key, label, kind, opt in POLICY_FORM:
        val = (cur.get(sec) or {}).get(key)
        fid = f"{sec}.{key}"
        if kind == "int":
            out.append({"id": fid, "type": "text", "label": label, "value": "" if val is None else str(val),
                        "placeholder": "", "help": ""})
        elif kind == "enum":
            out.append({"id": fid, "type": "choice", "label": label, "value": "" if val is None else val,
                        "options": [_opt("", "Leave alone")] + [_opt(o, o) for o in opt]})
        else:
            out.append({"id": fid, "type": "choice", "label": label,
                        "value": "" if val is None else ("true" if val else "false"),
                        "options": [_opt("", "Leave alone"), _opt("true", opt[0]), _opt("false", opt[1])]})
    return out


def current_lock(cur: dict) -> bool:
    keys = (cur.get("lock") or {}).get("keys") or []
    sections = {s for s, *_ in POLICY_FORM}
    return bool(keys) and all(f"{s}.*" in keys for s in sections if s in cur)


def apply_form(cur: dict, v: dict) -> tuple[dict, list[str]]:
    """The form's values merged into the current policy: (settings, lock globs)."""
    settings = {k: copy.deepcopy(x) for k, x in cur.items() if k not in META}
    touched: set[str] = set()
    for sec, key, label, kind, opt in POLICY_FORM:
        raw = str(v.get(f"{sec}.{key}", "")).strip()
        touched.add(sec)
        if raw == "":
            if sec in settings:
                settings[sec].pop(key, None)
            continue
        if kind == "int":
            if not raw.isdigit():
                raise DirectoryError(f"{label}: use a whole number")
            val: object = int(raw)
        elif kind == "bool":
            val = raw == "true"
        else:
            val = raw
        settings.setdefault(sec, {})[key] = val
    settings = {s: kv for s, kv in settings.items() if kv}
    locks = [g for g in (cur.get("lock") or {}).get("keys", []) if g not in {f"{s}.*" for s in touched}]
    if v.get("lock"):
        locks += [f"{s}.*" for s in settings if s in touched and f"{s}.*" not in locks]
    return settings, locks
