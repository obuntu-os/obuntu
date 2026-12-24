#!/usr/bin/env python3
"""Ask AI about a problem: build a small, redacted "context pack" for it and say where it would go.

`obuntu-ai explain --from notification|task|check` calls this. Nothing here sends anything:
`build_pack` + `route_note` make the preview the user reads; `send` runs only after Send.

A pack is {id, kind, title, question, sections:[{name,text}], route, bytes, truncated}.
Sections (each redacted, each size-capped): the message, where it came from (component),
the recent output / task log, the matching obuntu-diag check, and a few journal lines of the
last minutes for that unit or program. Redaction hides: names (user, real name, computer),
e-mails, IPs/MACs, tokens/keys/passwords, URL credentials, Wi-Fi/VPN/connection names and the
home folder path. Stdlib only; every system call is injectable so the tests need no system.
"""
from __future__ import annotations

import json
import os
import pathlib
import pwd
import re
import secrets
import socket
import subprocess
import time
from typing import Any, Callable

KINDS = ("notification", "task", "check")
QUESTION = "What went wrong and how do I fix it?"
# Size caps: a pack is a few KB, never a log dump
CAP_MESSAGE = 600
CAP_COMPONENT = 120
CAP_OUTPUT_LINES = 40
CAP_OUTPUT_CHARS = 3000
CAP_CHECK = 800
CAP_JOURNAL_LINES = 25
CAP_JOURNAL_CHARS = 2800
CAP_LINE = 300
CAP_TOTAL = 8000
JOURNAL_MINUTES = 10
DIAG_FILE = pathlib.Path("/run/obuntu/diagnostics.json")
NOTIFY_CTL = "obuntu-notify-ctl"

# A notification from any app "looks like an error" when it is critical or says so. The same words are
# in the notification list (NotifyCenter.qml) and mako's right-click rule (mako/config); keep them in step.
ERROR_RX = re.compile(r"\b(stopped|stops|crash(?:ed|es)?|failed|failure|fail|errors?|exceptions?|terminat(?:ing|ed)|"
                      r"aborted|segfault|segmentation fault|fatal|panic|not responding|couldn'?t|unable to)\b", re.I)


def looks_like_error(app: str = "", summary: str = "", body: str = "", urgency: int = 1) -> bool:
    """Critical urgency, or the title or text names a failure ("X stopped", "libc++abi: terminating…")."""
    if int(urgency or 1) >= 2:
        return True
    return bool(ERROR_RX.search(f"{summary or ''}\n{re.sub(r'<[^>]*>', ' ', body or '')}"))


# obuntu-diag check -> the systemd units whose journal explains it (the check's own detail
# names the failed units for SY-01)
CHECK_UNITS = {
    "CE-02": ["unattended-upgrades", "obuntu-instant-update"],
    "CE-03": ["unattended-upgrades", "apt-daily-upgrade"],
    "CE-04": ["ufw"],
    "CE-05": ["apparmor"],
    "QL-01": ["qualys-cloud-agent"],
    "AV-01": ["clamav-freshclam", "clamav-daemon"],
    "PR-01": ["obuntu-privacy"],
}


# ---------------------------------------------------------------------------
# Redaction
# ---------------------------------------------------------------------------

def _base_redact(text: str) -> str:
    """Keys, tokens, e-mails, IPv4, "password=…": the shared redactor used for every AI call."""
    try:
        from ai import providers as ap  # lazy: a pack is built without any provider state
        return ap.redact_text(text)
    except Exception:
        return text


_RX = [
    (re.compile(r"-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?(?:-----END [A-Z ]*PRIVATE KEY-----|$)"), "<private key>"),
    (re.compile(r"\beyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{6,}\.[A-Za-z0-9_-]{6,}\b"), "<token>"),
    (re.compile(r"(?i)\b(authorization|cookie|set-cookie|x-api-key)\s*[:=]\s*[^\r\n]+"), r"\1: <hidden>"),
    (re.compile(r"(?i)\b(bearer|basic)\s+[A-Za-z0-9._~+/=-]{8,}"), r"\1 <hidden>"),
    (re.compile(r"(?i)([?&;](?:access_?token|token|key|apikey|api_key|auth|sig|signature|password|pass|secret)=)[^&\s\"']+"), r"\1<hidden>"),
    (re.compile(r"(?i)(\b[a-z][a-z0-9+.-]*://)[^/\s:@]+:[^/\s@]+@"), r"\1<user>@"),
    (re.compile(r"(?i)\b(password|passwd|passphrase|secret|token|api[_-]?key|psk|pin)\b(\s*[:=]\s*|\s+is\s+)['\"]?[^\s'\"]{3,}"), r"\1\2<hidden>"),
    (re.compile(r"\b[0-9A-Fa-f]{2}(?::[0-9A-Fa-f]{2}){5}\b"), "<mac>"),
    # IPv6: the "::" forms and the full 8-group form (never "10:00:35" clock times)
    (re.compile(r"(?<![\w:])(?=(?:[:0-9A-Fa-f]*[0-9A-Fa-f]){3})(?:[0-9A-Fa-f]{0,4}:){1,7}:[0-9A-Fa-f]{0,4}(?::[0-9A-Fa-f]{1,4}){0,6}(?![\w:])"), "<ip>"),
    (re.compile(r"(?<![\w:])(?:[0-9A-Fa-f]{1,4}:){7}[0-9A-Fa-f]{1,4}(?![\w:])"), "<ip>"),
    (re.compile(r"\b[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*\.(?:ts\.net|local|lan|home\.arpa|internal|corp|intranet)\b"), "<host>"),
    # a name quoted after Wi-Fi / VPN words: 'network "Home Wifi"', "ssid: X", "VPN 'Work'"
    (re.compile(r"(?i)\b(ssid|essid|wi-?fi|wlan|vpn|connection|network|hotspot|tailnet)(\s*(?:name|profile)?\s*[:=]?\s*)(['\"“‘])[^'\"”’\r\n]{1,64}(['\"”’])"), r"\1\2\3<network>\4"),
    (re.compile(r"(?i)\b(ssid|essid)\s*[:=]\s*[^\s,;'\"]+"), r"\1=<network>"),
    # long unbroken secrets: hex/base64/base58-ish runs
    (re.compile(r"(?<![\w/.-])(?=[A-Za-z0-9_+/=-]*\d)(?=[A-Za-z0-9_+/=-]*[A-Za-z])[A-Za-z0-9_+/=-]{40,}(?![\w/.-])"), "<token>"),
    (re.compile(r"\b[0-9a-fA-F]{32,}\b"), "<token>"),
    # any user's home folder -> ~
    (re.compile(r"/home/[^/\s:\"']+"), "~"),
    (re.compile(r"/root\b"), "~"),
    (re.compile(r"/run/user/\d+"), "/run/user/<uid>"),
]


def private_names(extra: list[str] | None = None, nm_names: Callable[[], list[str]] | None = None) -> list[str]:
    """Words that identify this person or their computer: user and real name, the computer's
    name, and the saved Wi-Fi/VPN names. Longest first, so "John Smith" goes before "John"."""
    names: list[str] = list(extra or [])
    try:
        names.append(socket.gethostname())
    except Exception:
        pass
    try:
        names.append(pathlib.Path("/etc/hostname").read_text().strip())
    except Exception:
        pass
    try:
        pw = pwd.getpwuid(os.getuid())
        names.append(pw.pw_name)
        gecos = pw.pw_gecos.split(",")[0].strip()
        names.append(gecos)
        names.extend(gecos.split())
    except Exception:
        pass
    for v in ("USER", "LOGNAME"):
        names.append(os.environ.get(v, ""))
    try:
        names.extend((nm_names or _nm_names)())
    except Exception:
        pass
    out = []
    for n in names:
        n = (n or "").strip()
        # 3+ characters: shorter words would wreck ordinary text ("a", "to", "on")
        if len(n) >= 3 and n.lower() not in ("root", "localhost", "ubuntu", "obuntu", "user", "admin", "nobody") and n not in out:
            out.append(n)
    return sorted(out, key=len, reverse=True)


def _nm_names() -> list[str]:
    try:
        r = subprocess.run(["nmcli", "-t", "-f", "NAME", "connection", "show"], capture_output=True, text=True, timeout=3)
    except Exception:
        return []
    if r.returncode != 0:
        return []
    return [ln.replace("\\:", ":").strip() for ln in r.stdout.splitlines() if ln.strip() and not ln.startswith(("lo", "docker", "virbr"))]


def _redact_home(text: str) -> str:
    """The active home folder (wherever it is, even under /tmp) becomes ~ before anything else."""
    try:
        home = str(pathlib.Path.home()).rstrip("/")
    except Exception:
        return text
    if len(home) > 1 and home != "/root":
        text = re.sub(re.escape(home) + r"(?![A-Za-z0-9_.-])", "~", text)
    return text


def redact(text: str, names: list[str] | None = None) -> str:
    """Shared redactor first, then the extra patterns, then the personal names."""
    out = _redact_home(text or "")
    out = _base_redact(out)
    for rx, repl in _RX:
        out = rx.sub(repl, out)
    for n in (names if names is not None else private_names()):
        out = re.sub(r"(?i)(?<![A-Za-z0-9])" + re.escape(n) + r"(?![A-Za-z0-9])", "<name>", out)
    return out


def _cap_lines(text: str, max_lines: int, max_chars: int) -> tuple[str, bool]:
    """Keep the LAST lines (the end of a log is where it failed), each at most CAP_LINE long."""
    lines = [ln[:CAP_LINE] + ("…" if len(ln) > CAP_LINE else "") for ln in (text or "").splitlines() if ln.strip()]
    cut = len(lines) > max_lines
    lines = lines[-max_lines:]
    out = "\n".join(lines)
    if len(out) > max_chars:
        out, cut = "…" + out[-max_chars:], True
    return out, cut


# ---------------------------------------------------------------------------
# Sources
# ---------------------------------------------------------------------------

def _run(argv: list[str], timeout: int = 5) -> str:
    try:
        r = subprocess.run(argv, capture_output=True, text=True, timeout=timeout)
        return r.stdout if r.returncode == 0 else ""
    except Exception:
        return ""


_WRAPPERS = {"bash", "sh", "env", "pkexec", "sudo", "python3", "python", "nohup", "timeout", "setsid", "-lc", "-c", "-lic"}


def component_name(command: str) -> str:
    """The program a command line is about: skip wrappers (bash -lc, env X=1, pkexec), options and VAR=values."""
    for tok in (command or "").replace(";", " ").split():
        if tok in _WRAPPERS or tok.startswith("-") or "=" in tok:
            continue
        return os.path.basename(tok)
    return ""


def app_names(app: str) -> list[str]:
    """How a program's name may appear in the journal, from an app's display name ("Zyxqa App" ->
    zyxqa-app, zyxqa_app, zyxqaapp, zyxqa): the process name, a desktop-entry name or a unit prefix."""
    words = re.findall(r"[A-Za-z0-9+]+", (app or "").lower())
    if not words:
        return []
    cands = ["-".join(words), "_".join(words), "".join(words), words[0]]
    out: list[str] = []
    for c in cands:
        if len(c) >= 3 and re.fullmatch(r"[a-z0-9_+-]{3,60}", c) and c not in out and c not in ("obuntu", "app", "the"):
            out.append(c)
    return out


def journal_lines(units: list[str], component: str, runner: Callable[[list[str]], str] = _run,
                  minutes: int = JOURNAL_MINUTES, app: bool = False) -> str:
    """The last minutes of the journal for those units, or lines that name the program. `app`: the
    component is another app's display name (a notification), looked up in your own session's
    journal as well as the system's, by process name and then by a text match."""
    since = f"{int(minutes)} min ago"
    out: list[str] = []
    for u in units:
        if re.fullmatch(r"[A-Za-z0-9@_.:-]{1,80}", u):
            out += runner(["journalctl", "-u", u, "--since", since, "-n", str(CAP_JOURNAL_LINES), "--no-pager", "-o", "short"]).splitlines()
    if app:
        names = app_names(component)[:3]
        for scope in (["--user"], []):
            for nm in names:
                if not out:
                    out += runner(["journalctl", *scope, "-t", nm, "--since", since, "-n", str(CAP_JOURNAL_LINES), "--no-pager", "-o", "short"]).splitlines()
        if not out and names:
            for scope in (["--user"], []):
                allj = runner(["journalctl", *scope, "--since", since, "-n", "1500", "--no-pager", "-o", "short"]).splitlines()
                out += [ln for ln in allj if any(nm in ln.lower() for nm in names)][-CAP_JOURNAL_LINES:]
        comp = ""
    else:
        comp = component_name(component)
    if comp and re.fullmatch(r"[A-Za-z0-9@_.+-]{2,60}", comp):
        out += runner(["journalctl", "-t", comp, "--since", since, "-n", str(CAP_JOURNAL_LINES), "--no-pager", "-o", "short"]).splitlines()
        if not out:
            allj = runner(["journalctl", "--since", since, "-n", "1500", "--no-pager", "-o", "short", "-p", "warning"]).splitlines()
            out += [ln for ln in allj if comp in ln]
    out = [ln for ln in out if ln.strip() and not ln.startswith("-- ")]
    return "\n".join(out)


_BARE_UNIT_RX = re.compile(r"(?<![\w/.-])([A-Za-z0-9@_][A-Za-z0-9@_.:-]{1,78})\s+(?:service\s+)?(?:failed|stopped|crashed|exited)\b", re.I)
_BARE_UNIT_SKIP = {"app", "service", "it", "this", "that", "one", "process", "task", "sync", "check", "update",
                   "backup", "capture", "download", "system", "network", "connection", "job"}


def _unit_candidates(text: str) -> list[str]:
    units = list(dict.fromkeys(re.findall(r"(?<![\w/])[A-Za-z0-9@_][A-Za-z0-9@_.:-]{1,78}\.service\b", text)))
    for m in _BARE_UNIT_RX.finditer(text):
        name = m.group(1).strip(".:-")
        if not name or "." in name or name.lower() in _BARE_UNIT_SKIP:
            continue
        cand = name + ".service"
        if cand not in units:
            units.append(cand)
    return units


def unit_log(title: str, body: str, component: str, runner: Callable[[list[str]], str] = _run) -> str:
    """What the services named in the problem last said, system-wide or in your own session, however long ago that was."""
    out: list[str] = []
    for u in _unit_candidates("\n".join((component or "", title or "", body or "")))[:3]:
        for scope in ([], ["--user"]):
            got = [ln for ln in runner(["journalctl", *scope, "-u", u, "-n", str(CAP_JOURNAL_LINES), "--no-pager", "-o", "short"]).splitlines()
                   if ln.strip() and not ln.startswith("-- ")]
            if got:
                out += got
                break
    return "\n".join(out)


def find_check(check_id: str, diag_file: pathlib.Path = DIAG_FILE) -> dict[str, Any] | None:
    try:
        data = json.loads(pathlib.Path(diag_file).read_text())
    except Exception:
        return None
    for c in data.get("checks", []):
        if c.get("id") == check_id:
            return c
    return None


def find_notification(nid: str, runner: Callable[[list[str]], str] = _run) -> dict[str, Any] | None:
    try:
        items = json.loads(runner([NOTIFY_CTL, "history", "--json"]) or "[]")
    except Exception:
        return None
    for n in items if isinstance(items, list) else []:
        if str(n.get("id")) == str(nid):
            return n
    return None


# ---------------------------------------------------------------------------
# The pack
# ---------------------------------------------------------------------------

def short_title(text: str) -> str:
    t = re.sub(r"\s+", " ", text or "").strip(" .:") or "a problem"
    return t[:60].rstrip() + ("…" if len(t) > 60 else "")


def build_pack(kind: str, ident: str = "", *, title: str = "", body: str = "", component: str = "",
               log: str = "", diag_file: pathlib.Path = DIAG_FILE,
               runner: Callable[[list[str]], str] = _run, names: list[str] | None = None) -> dict[str, Any]:
    """Collect and redact what the AI needs. `runner` runs journalctl / obuntu-notify-ctl."""
    if kind not in KINDS:
        raise ValueError("--from is notification, task or check")
    names = names if names is not None else private_names()
    body = (body or "").replace("Click to ask AI what went wrong", "").strip()   # the hint obuntu_notify appends
    units: list[str] = []
    check_text = ""
    if kind == "notification" and ident and not (title or body):
        n = find_notification(ident, runner)
        if n:
            title, body = str(n.get("summary") or ""), str(n.get("body") or "")
            component = component or str(n.get("app") or "")
    if kind == "check":
        c = find_check(ident, diag_file)
        if c:
            title = title or str(c.get("fail_name") or c.get("name") or ident)
            check_text = "\n".join(f"{k}: {c.get(k)}" for k in ("id", "area", "name", "detail") if c.get(k)) \
                         + f"\nresult: {'passed' if c.get('pass') else 'FAILED'}"
            units = list(CHECK_UNITS.get(ident, []))
            if ident == "SY-01":
                units += [u.strip() for u in str(c.get("detail") or "").split(",")
                          if re.fullmatch(r"[A-Za-z0-9@_.:-]{3,80}", u.strip())][:3]
            body = body or str(c.get("detail") or "")
        else:
            check_text = f"id: {ident}\n(no result found for this check)"
    # A notification from another app: its name is a display name ("Zyxqa App"), not one of our commands
    comp_l = (component or "").strip().lower()
    foreign = kind == "notification" and bool(comp_l) and not comp_l.startswith("obuntu")
    sections: list[dict[str, str]] = []
    truncated = False

    def add(name: str, text: str, lines: int = 0, chars: int = 0) -> None:
        nonlocal truncated
        text = redact(text, names).strip()
        if lines:
            text, cut = _cap_lines(text, lines, chars)
            truncated = truncated or cut
        elif len(text) > (chars or CAP_MESSAGE):
            text, truncated = text[:(chars or CAP_MESSAGE)] + "…", True
        if text:
            sections.append({"name": name, "text": text})

    add("Problem", (title + ("\n" + body if body else "")).strip() or "(no message)", chars=CAP_MESSAGE)
    add("Where it came from", ("App: " + component) if foreign else component, chars=CAP_COMPONENT)
    add("Recent output", log, CAP_OUTPUT_LINES, CAP_OUTPUT_CHARS)
    add("Check result", check_text, chars=CAP_CHECK)
    ul = unit_log(title, body, component, runner) if kind != "check" else ""
    add("Log of the service", ul, CAP_JOURNAL_LINES, CAP_JOURNAL_CHARS)
    jr = "" if ul else journal_lines(units, component, runner, app=foreign)
    add(f"System log (last {JOURNAL_MINUTES} min)", jr, CAP_JOURNAL_LINES, CAP_JOURNAL_CHARS)
    # Total cap: trim the biggest sections (the end of a log is kept) until it fits
    while sum(len(s["text"]) for s in sections) > CAP_TOTAL:
        big = max(sections, key=lambda s: len(s["text"]))
        big["text"], truncated = "…" + big["text"][-max(200, len(big["text"]) // 2):], True
    pack = {
        "id": secrets.token_hex(6), "kind": kind, "ref": ident, "ts": int(time.time()),
        "title": "Fix: " + short_title(redact(title or body or component or "a problem", names)),
        "question": QUESTION, "sections": sections, "truncated": truncated,
    }
    pack["bytes"] = len(render(pack).encode())
    return pack


def render(pack: dict[str, Any]) -> str:
    """The exact text that is sent (and shown in the preview)."""
    parts = [f"{s['name']}:\n{s['text']}" for s in pack.get("sections", [])]
    return "\n\n".join(parts) + f"\n\nQuestion: {pack.get('question') or QUESTION}"


# ---------------------------------------------------------------------------
# Where it would go (the AI policy decides; the preview says it)
# ---------------------------------------------------------------------------

def route_note(cfg: dict[str, Any] | None = None) -> dict[str, Any]:
    """{ok, local, provider, model, label, note}: the first provider the policy lets this use.
    Local when a local model is ready; in hybrid/cloud mode a cloud or subscription AI only when
    no local one is. `send` is pinned to exactly this provider, so the preview is the truth."""
    from ai import providers as ap
    cfg = cfg or ap.load_policy()
    mode = str(cfg.get("mode", "local")).lower()
    try:
        chain = ap.build_candidate_chain(cfg, role="default")
    except Exception:
        chain = []
    for pid, model in chain:
        meta = ap.PROVIDER_CATALOG.get(pid, {})
        allowed, why = ap.policy_allows(pid, cfg, custom_url=cfg.get("openai_compat_url", "") if pid == "custom" else "")
        if not allowed:
            continue
        local = meta.get("kind") == "local" or why in ("local", "local-custom")
        label = str(meta.get("label") or pid)
        mshow = f" ({model})" if model and model != "auto" else ""
        if local:
            note = f"Stays on this computer: answered by your local model{mshow}."
        else:
            note = (f"Leaves this computer: sent to {label}{mshow}. "
                    + ("Your AI policy allows it because no local model is ready." if mode != "local" else ""))
        return {"ok": True, "local": local, "provider": pid, "model": model, "label": label, "mode": mode, "note": note.strip()}
    hint = ("Set up a local model in the AI Hub, or allow a cloud AI there." if mode == "local"
            else "Connect an AI in the AI Hub.")
    return {"ok": False, "local": True, "provider": "", "model": None, "label": "", "mode": mode,
            "note": "No AI is ready to answer. " + hint}


# ---------------------------------------------------------------------------
# Hand-over files (the quick-ask panel reads these; 0600 in the runtime dir)
# ---------------------------------------------------------------------------

def pack_dir() -> pathlib.Path:
    base = os.environ.get("XDG_RUNTIME_DIR") or os.path.join(os.path.expanduser("~"), ".cache")
    return pathlib.Path(base) / "obuntu" / "explain"


def _safe_id(pid: str) -> str:
    if not re.fullmatch(r"[0-9a-f]{12}", pid or ""):
        raise ValueError("unknown pack id")
    return pid


def save_pack(pack: dict[str, Any]) -> pathlib.Path:
    d = pack_dir()
    d.mkdir(parents=True, exist_ok=True, mode=0o700)
    os.chmod(d, 0o700)
    for old in d.glob("*.json"):           # packs are throwaway: drop anything over an hour old
        try:
            if time.time() - old.stat().st_mtime > 3600:
                old.unlink()
        except OSError:
            pass
    p = d / f"{_safe_id(pack['id'])}.json"
    fd = os.open(p, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, "w") as f:
        json.dump(pack, f)
    return p


def load_pack(pid: str) -> dict[str, Any]:
    return json.loads((pack_dir() / f"{_safe_id(pid)}.json").read_text())


def discard_pack(pid: str) -> None:
    try:
        (pack_dir() / f"{_safe_id(pid)}.json").unlink()
    except (OSError, ValueError):
        pass


def preview(pack: dict[str, Any], cfg: dict[str, Any] | None = None) -> dict[str, Any]:
    """What the card shows: the title, where it goes, and the exact text."""
    r = route_note(cfg)
    return {"id": pack["id"], "title": pack["title"], "route": r, "bytes": pack.get("bytes", 0),
            "truncated": bool(pack.get("truncated")), "sections": [s["name"] for s in pack["sections"]],
            "text": render(pack)}


SYSTEM_PROMPT = ("You are Obuntu's helper on Ubuntu 26.04 LTS + Hyprland. The user pressed 'Ask AI' on a problem. "
                 "Explain in plain words what went wrong, then give the safest fix as short numbered steps. "
                 "Prefer Obuntu's menu/panel actions; give a shell command only if needed, and never a destructive one. "
                 "Names and addresses in the context are hidden on purpose. At most 120 words.")


# Small local models think out loud when they may write freely: a form to fill in keeps the answer short and to the point
FORM = {"type": "object", "additionalProperties": False, "required": ["what_went_wrong", "steps"], "properties": {
    "what_went_wrong": {"type": "string", "maxLength": 320}, "steps": {"type": "array", "maxItems": 5, "items": {"type": "string", "maxLength": 200}}}}


def from_form(ans: str) -> str:
    """The filled-in form as Markdown; anything else as it is."""
    try:
        d = json.loads(ans[ans.index("{"):ans.rindex("}") + 1])
        what, steps = str(d["what_went_wrong"]).strip(), [re.sub(r"^\s*(?:\d+[.)]|[-*])\s+", "", str(x)).strip() for x in d["steps"]]
    except (ValueError, KeyError, TypeError):
        return ans
    return "\n\n".join(x for x in (what, "\n".join("%d. %s" % (i, x) for i, x in enumerate((x for x in steps if x), 1))) if x)


def send(text: str, cfg: dict[str, Any] | None = None, infer: Callable[..., tuple[str, str]] | None = None) -> dict[str, Any]:
    """Send the (possibly edited) text. Redacts and caps it again, because the user could have
    typed a secret into it, then asks the first provider the policy allows: no fallback to another."""
    from ai import providers as ap
    cfg = cfg or ap.load_policy()
    r = route_note(cfg)
    if not r["ok"]:
        return {"ok": False, "error": r["note"], "route": r}
    clean = redact(text)[:CAP_TOTAL + 400]
    fn = infer or (lambda p, s, **kw: ap.chat_complete([{"role": "user", "content": p}], system_prompt=s, cfg=cfg, task="explain", timeout=300, max_tokens=500 if r["local"] else None,
                                                                    **({"think": False, "json_schema": FORM} if r["local"] else {}), **kw))
    ans, backend = fn(clean, SYSTEM_PROMPT, role="default", provider=r["provider"], model=r["model"])
    if not (ans or "").strip() or ans.startswith("[AI unavailable"):          # its long help text is no answer
        slow = "timed out" in (ans or "")
        return {"ok": False, "route": r, "error": "The AI took too long: this computer is very busy. Try again in a while." if slow
                else "The AI did not answer. Look in the AI Hub whether it is ready."}
    ans = from_form(ans) if r["local"] else ans
    return {"ok": True, "backend": backend, "response": ans, "route": r, "sent_chars": len(clean)}
