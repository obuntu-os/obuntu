"""Computer-control access for outside AI agents (MCP clients): scopes and remembered grants.

Works like OAuth consent: the agent asks for what it needs in one go, the person ticks the
scopes on one card and chooses Allow once (this session) / Always allow for this app / Deny.
"Always" is stored per person in ~/.config/obuntu/computer-grants.json (0600) against the app's
identity (its MCP client name + the program that started it), so a different program cannot use
another app's grant.

What a grant NEVER covers: the per-action safety cards (send, buy, post, delete, sign in, sudo,
sensitive windows, confirm-class settings) in obuntu-mcp's check_safety / _set. Those ask every
time, whatever is remembered. Esc Esc and mouse takeover also stay.

Organisation policy wins: [computer] enabled / allow_mcp_control off blocks everything,
allow_remembered_grants = false (or the person's own "Always ask") means no grant is stored or used.
"""
from __future__ import annotations

import datetime
import hashlib
import json
import os
import pathlib
import re
import tempfile
from typing import Any

SCOPES: dict[str, dict[str, str]] = {
    "read_screen": {
        "label": "See your screen",
        "detail": "Look at open windows and read text on screen. Password fields stay hidden.",
    },
    "control_input": {
        "label": "Click, type and press keys",
        "detail": "Move the pointer, click, drag, scroll and type into the app that has focus.",
    },
    "open_apps_urls": {
        "label": "Open apps and web addresses",
        "detail": "Start or switch to an app or window, and open a link.",
    },
    "browser": {
        "label": "Control your web browser",
        "detail": "Open, switch and close tabs, and read pages in Chromium-based browsers.",
    },
    "change_settings": {
        "label": "Change Obuntu settings",
        "detail": "Change things like theme, volume or Wi-Fi. Risky ones still ask you every time.",
    },
    "macros": {
        "label": "Play and save macros",
        "detail": "Replay or save a saved sequence of steps.",
    },
    "secrets": {
        "label": "Ask you for a password privately",
        "detail": "Shows a private card every time. The AI never sees what you type.",
    },
}
SCOPE_ORDER = list(SCOPES)
# Never remembered and never ticked on the access card: the private card itself is the permission, every single time.
PER_REQUEST = frozenset({"secrets"})

_READ_ONLY_BROWSER = ("status", "tabs")
_TOOL_SCOPE = {
    "computer_observe": "read_screen", "computer_extract_text": "read_screen",
    "computer_locate_visual": "read_screen", "computer_annotate": "read_screen",
    "computer_click": "control_input", "computer_hover": "control_input", "computer_drag": "control_input",
    "computer_type": "control_input", "computer_key": "control_input", "computer_scroll": "control_input",
    "computer_focus_window": "control_input", "computer_recipe": "control_input",
    "computer_request_secret": "secrets", "computer_run_with_secret": "secrets", "computer_type_secret": "control_input",
    "computer_open_app": "open_apps_urls", "computer_open_url": "open_apps_urls",
    "obuntu_set": "change_settings",
}


def scope_for(tool: str, args: dict | None = None) -> str | None:
    """The scope a tool call needs, None for tools that need none (computer_stop, unknown)."""
    args = args or {}
    if tool == "computer_browser":
        return "read_screen" if str(args.get("action", "")) in _READ_ONLY_BROWSER else "browser"
    if tool == "computer_macro":
        return "macros" if str(args.get("action", "")) in ("play", "save_last") else "read_screen"
    return _TOOL_SCOPE.get(tool)


def clean_scopes(raw: Any) -> list[str]:
    """Known scope ids only, in a fixed order, no repeats (a client's list is never trusted)."""
    if isinstance(raw, str):
        raw = re.split(r"[\s,]+", raw)
    want = {str(s).strip() for s in raw or []} if isinstance(raw, (list, tuple, set)) else set()
    return [s for s in SCOPE_ORDER if s in want]


def card_scopes(scope_ids: list[str], checked: list[str] | None = None) -> list[dict]:
    chk = set(scope_ids if checked is None else checked)
    return [{"id": s, "label": SCOPES[s]["label"], "detail": SCOPES[s]["detail"], "checked": s in chk}
            for s in scope_ids if s in SCOPES]


# --------------------------------------------------------------------------- who is asking

_INTERPRETERS = {"node", "nodejs", "bun", "deno", "python", "python3", "sh", "bash", "dash", "ruby", "java", "npm", "npx", "uv"}


def _safe_text(s: Any, n: int = 48) -> str:
    return re.sub(r"[^\w .@+/:-]", "", str(s or ""))[:n].strip()


def _proc_info(pid: int) -> tuple[str, str]:
    """(executable path, script path when the program is an interpreter running one)."""
    exe = script = ""
    try:
        exe = os.readlink(f"/proc/{pid}/exe")
    except OSError:
        return "", ""
    if re.sub(r"[\d.]+$", "", pathlib.Path(exe).name) in _INTERPRETERS:
        try:
            argv = pathlib.Path(f"/proc/{pid}/cmdline").read_bytes().split(b"\0")
            for a in argv[1:]:
                s = a.decode("utf-8", "replace")
                if s and not s.startswith("-"):
                    script = s
                    break
        except OSError:
            pass
    return exe, script


def identify_client(client_info: dict | None, ppid: int | None = None) -> dict:
    """{name, version, exe, script, key}: the MCP clientInfo name plus the program that started us.
    `key` is what a grant is matched on; a different name OR a different program is a different app."""
    ci = client_info if isinstance(client_info, dict) else {}
    name = _safe_text(ci.get("title") or ci.get("name"), 40) or "An AI agent"
    cname = _safe_text(ci.get("name"), 64)
    exe, script = _proc_info(os.getppid() if ppid is None else ppid)
    key = hashlib.sha256("\0".join([cname, exe, script]).encode()).hexdigest()[:20]
    return {"name": name, "client": cname, "version": _safe_text(ci.get("version"), 24),
            "exe": exe, "script": script, "key": key}


# --------------------------------------------------------------------------- the store

def grants_path() -> pathlib.Path:
    base = os.environ.get("XDG_CONFIG_HOME") or str(pathlib.Path.home() / ".config")
    return pathlib.Path(base) / "obuntu" / "computer-grants.json"


def _now() -> datetime.datetime:
    return datetime.datetime.now(datetime.timezone.utc)


def _iso(t: datetime.datetime) -> str:
    return t.replace(microsecond=0).isoformat()


def _parse(s: Any) -> datetime.datetime | None:
    try:
        return datetime.datetime.fromisoformat(str(s))
    except ValueError:
        return None


def load() -> dict:
    try:
        d = json.loads(grants_path().read_text())
    except (OSError, ValueError):
        d = {}
    if not isinstance(d, dict):
        d = {}
    gl = [g for g in (d.get("grants") or []) if isinstance(g, dict) and g.get("key")]
    return {"version": 1, "always_ask": bool(d.get("always_ask", False)), "grants": gl}


def save(d: dict) -> None:
    p = grants_path()
    p.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp = tempfile.mkstemp(dir=str(p.parent), prefix=".grants-")
    try:
        os.fchmod(fd, 0o600)
        with os.fdopen(fd, "w") as f:
            json.dump(d, f, indent=1)
            f.write("\n")
        os.replace(tmp, p)
    except BaseException:
        pathlib.Path(tmp).unlink(missing_ok=True)
        raise


def expired(g: dict, now: datetime.datetime | None = None) -> bool:
    ex = g.get("expires")
    if not ex:
        return False
    t = _parse(ex)
    return t is None or t <= (now or _now())


def remembering_allowed(cpol: dict | None = None, store: dict | None = None) -> tuple[bool, str]:
    """(allowed, why not). The organisation, the machine policy and the person's own Always ask."""
    cpol = cpol or {}
    if not cpol.get("allow_remembered_grants", True):
        return False, "Your organisation does not allow remembered permissions."
    if not cpol.get("remember_grants", True):
        return False, "Remembering is turned off in the AI policy."
    if (store if store is not None else load()).get("always_ask"):
        return False, "You chose Always ask."
    return True, ""


def granted_scopes(client_key: str, now: datetime.datetime | None = None, store: dict | None = None) -> set[str]:
    """Scopes remembered for exactly this app (identity must match; expired grants count for nothing)."""
    out: set[str] = set()
    for g in (store if store is not None else load())["grants"]:
        if g.get("key") == client_key and not expired(g, now):
            out |= set(clean_scopes(g.get("scopes"))) - PER_REQUEST
    return out


def remember(client: dict, scopes: list[str], days: int | None = None) -> dict:
    """Store (merge) a grant for this app; days=None means no expiry."""
    store = load()
    now = _now()
    store["grants"] = [g for g in store["grants"] if not expired(g, now)]
    cur = next((g for g in store["grants"] if g.get("key") == client["key"]), None)
    if cur is None:
        cur = {"key": client["key"], "name": client["name"], "client": client.get("client", ""),
               "exe": client.get("exe", ""), "script": client.get("script", ""), "scopes": []}
        store["grants"].append(cur)
    cur["name"] = client["name"]
    cur["scopes"] = [s for s in clean_scopes(set(cur.get("scopes") or []) | set(scopes)) if s not in PER_REQUEST]
    cur["granted"] = _iso(now)
    cur["expires"] = _iso(now + datetime.timedelta(days=days)) if days else None
    save(store)
    return cur


def set_scope(app: str, scope: str, on: bool) -> int:
    """Turn one remembered scope of an app on or off (the Connected apps toggles). Returns apps changed."""
    if scope not in SCOPES or scope in PER_REQUEST:
        return 0
    if not on:
        return revoke(app, scope)
    app = (app or "").strip().lower()
    store = load()
    n = 0
    for g in store["grants"]:
        if app in {str(g.get("name", "")).lower(), str(g.get("client", "")).lower(), str(g.get("key", "")).lower()}:
            g["scopes"] = clean_scopes(set(g.get("scopes") or []) | {scope})
            n += 1
    if n:
        save(store)
    return n


def shared_answer(client_key: str, scopes: list[str], ask) -> dict:
    """One card per request, however many MCP processes the same app started. The first caller shows
    the card; callers asking for the same app + scopes meanwhile wait on a lock and then reuse its
    answer (approve/deny, never an abort). Only callers that were already waiting reuse it; a later,
    separate request asks again. `ask()` returns the answer dict."""
    import fcntl
    import hashlib
    import time as _t
    from . import get_runtime_dir
    d = get_runtime_dir()
    h = hashlib.sha256((client_key + "|" + ",".join(sorted(scopes))).encode()).hexdigest()[:20]
    lock, res = d / f"access-{h}.lock", d / f"access-{h}.json"
    fd = os.open(lock, os.O_RDWR | os.O_CREAT, 0o600)
    t0 = _t.time()
    try:
        fcntl.flock(fd, fcntl.LOCK_EX)          # waits for the first card's answer
        try:
            r = json.loads(res.read_text())
            if float(r.get("ts", 0)) >= t0 and isinstance(r.get("answer"), dict):
                return r["answer"]
        except (OSError, ValueError, TypeError):
            pass
        ans = ask()
        if str(ans.get("decision")) in ("approve", "deny"):
            try:
                tmp = res.with_suffix(".tmp")
                tmp.write_text(json.dumps({"ts": _t.time(), "answer": ans}))
                os.chmod(tmp, 0o600)
                os.replace(tmp, res)
            except OSError:
                pass
        return ans
    finally:
        os.close(fd)


def set_always_ask(on: bool) -> None:
    store = load()
    store["always_ask"] = bool(on)
    save(store)


def list_grants() -> list[dict]:
    now = _now()
    out = []
    for g in load()["grants"]:
        if expired(g, now):
            continue
        out.append({"key": g["key"], "name": g.get("name", "?"), "exe": g.get("exe", ""), "script": g.get("script", ""),
                    "scopes": [s for s in clean_scopes(g.get("scopes")) if s not in PER_REQUEST], "granted": g.get("granted", ""), "expires": g.get("expires")})
    return out


def revoke(app: str, scope: str = "") -> int:
    """Remove an app (match on name, client name or key), or just one scope of it. Returns how many apps changed."""
    app = (app or "").strip().lower()
    store = load()
    n = 0
    keep = []
    for g in store["grants"]:
        hit = app and app in {str(g.get("name", "")).lower(), str(g.get("client", "")).lower(), str(g.get("key", "")).lower()}
        if not hit:
            keep.append(g)
            continue
        n += 1
        if scope in SCOPES:
            g["scopes"] = [s for s in clean_scopes(g.get("scopes")) if s != scope]
            if g["scopes"]:
                keep.append(g)
    store["grants"] = keep
    if n:
        save(store)
    return n


def revoke_all() -> int:
    store = load()
    n = len(store["grants"])
    store["grants"] = []
    save(store)
    return n


# --------------------------------------------------------------------------- the card

def access_card(client: dict, scope_ids: list[str], reason: str, can_remember: bool, why_not: str = "") -> dict:
    """Extra fields for the approval card (hud.request_confirmation(extra=...))."""
    scope_ids = [s for s in clean_scopes(scope_ids) if s not in PER_REQUEST]
    return {"kind": "access", "client": client["name"], "scopes": card_scopes(scope_ids),
            "can_remember": bool(can_remember), "remember_note": why_not, "agent_reason": _safe_text(reason, 200)}


def read_decision(resp: dict, offered: list[str], can_remember: bool) -> dict:
    """What the person chose, made safe: only offered scopes, 'always' only when remembering is allowed."""
    dec = str(resp.get("decision", "deny")).lower()
    if dec not in ("approve", "deny", "abort"):
        dec = "deny"
    ticked = [s for s in clean_scopes(resp.get("scopes")) if s in offered and s not in PER_REQUEST]
    if dec == "approve" and not ticked:
        dec = "deny"
    rem = str(resp.get("remember", "once")).lower()
    if rem not in ("once", "always", "30d") or not can_remember:
        rem = "once"
    return {"decision": dec, "scopes": ticked, "remember": rem}
