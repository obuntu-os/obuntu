#!/usr/bin/env python3
"""Obuntu AI threads: import sessions you already have in other AI CLIs.

Read-only and owner-triggered (AI Hub > Threads > "Import from…", or
`obuntu-ai threads import --from claude|codex|gemini|grok|opencode`). Nothing is read until you
ask, the CLIs' files are only ever opened for reading, and nothing is sent anywhere.

  1. `list_sessions(src)` gives a preview (title, project, dates, message count): no message
     text beyond the first line of the title.
  2. `import_session(src, id)` turns one session into an Obuntu thread (status "done", so you
     can continue it on any provider; the conversation replays as context): title, project,
     user/assistant messages with their timestamps, provider, model and token counts.
     Tool calls and tool output are left out. API keys, tokens, passwords and private keys
     are redacted on the way in.

Where each CLI keeps its sessions (formats as documented / observed; a session that doesn't
parse is skipped with a note, never guessed):
  claude    ~/.claude/projects/<folder>/<session>.jsonl         (CLAUDE_CONFIG_DIR)
  codex     ~/.codex/sessions/YYYY/MM/DD/rollout-*.jsonl        (CODEX_HOME)
  gemini    ~/.gemini/tmp/<project>/chats/session-*.json[l]     (GEMINI_CLI_HOME)
  grok      ~/.grok/sessions/<folder>/<session>/{summary.json,updates.jsonl}   (GROK_HOME)
  opencode  ~/.local/share/opencode/storage/{session,message,part}/…
"""
from __future__ import annotations

import contextlib
import json
import os
import pathlib
import re
import time
import urllib.parse
from datetime import datetime, timezone
from typing import Any, Iterator

from ai import usage as au
from ai.tasks import store

MAX_FILE = 80 * 1024 * 1024          # skip bigger session files
MAX_MESSAGES = 3000
MAX_TEXT = 20000
PROVIDER = {"claude": "claude-sub", "codex": "codex-sub", "gemini": "gemini-sub", "grok": "grok-sub",
            "opencode": "opencode-sub"}
LABEL = {"claude": "Claude Code", "codex": "OpenAI Codex", "gemini": "Gemini CLI", "grok": "Grok", "opencode": "OpenCode"}

# ---- secrets ----------------------------------------------------------------------------

EXTRA_SECRETS = [
    re.compile(r"-----BEGIN [A-Z ]*PRIVATE KEY-----.*?(?:-----END [A-Z ]*PRIVATE KEY-----|\Z)", re.S),
    re.compile(r"\bxai-[A-Za-z0-9]{20,}"),
    re.compile(r"\bAKIA[0-9A-Z]{16}\b"),
    re.compile(r"\bglpat-[A-Za-z0-9_\-]{16,}"),
    re.compile(r"\bxox[abprs]-[A-Za-z0-9\-]{10,}"),
    re.compile(r"(?i)\bBearer\s+[A-Za-z0-9._~+/=\-]{20,}"),
    re.compile(r"(?i)\b(?:authorization|x-api-key)\s*[:=]\s*\S{12,}"),
    re.compile(r"(?i)[\"']?\b[A-Z0-9_]*(?:API[_-]?KEY|TOKEN|SECRET|PASSWORD|PASSWD|CREDENTIAL)[A-Z0-9_]*[\"']?\s*[:=]\s*"
               r"[\"']?[^\s\"',;]{6,}"),
]


def redact(s: str, counter: list[int] | None = None) -> str:
    """store.redact plus the extra patterns above. `counter[0]` counts the replacements."""
    n = 0
    for rx in EXTRA_SECRETS:
        s, k = rx.subn("[redacted]", s or "")
        n += k
    s, k = store.SECRET_RX.subn("[redacted]", s)
    n += k
    if counter is not None:
        counter[0] += n
    return s


# ---- helpers ----------------------------------------------------------------------------

def _home() -> pathlib.Path:
    return pathlib.Path(os.environ.get("HOME") or pathlib.Path.home())


def _iso(v: Any) -> str | None:
    """ISO text, epoch seconds or epoch milliseconds -> our ISO format."""
    if v in (None, ""):
        return None
    try:
        if isinstance(v, (int, float)) or (isinstance(v, str) and re.fullmatch(r"\d+(?:\.\d+)?", v)):
            x = float(v)
            return au.iso(x / 1000.0 if x > 1e11 else x)
        d = datetime.fromisoformat(str(v).replace("Z", "+00:00"))
        if d.tzinfo is None:
            d = d.replace(tzinfo=timezone.utc)
        return au.iso(d.timestamp())
    except (ValueError, OverflowError, OSError):
        return None


def _jsonl(path: pathlib.Path) -> Iterator[dict[str, Any]]:
    """Objects of a JSONL file, read-only; bad lines are skipped."""
    with open(path, "rb") as f:
        for raw in f:
            try:
                d = json.loads(raw)
            except ValueError:
                continue
            if isinstance(d, dict):
                yield d


def _json(path: pathlib.Path) -> Any:
    try:
        with open(path, "rb") as f:
            return json.loads(f.read(MAX_FILE))
    except (OSError, ValueError):
        return None


def _text_of(content: Any) -> str:
    """Plain text of a message body: a string, or content blocks (only the text ones)."""
    if isinstance(content, str):
        return content
    if isinstance(content, dict):
        content = [content]
    out = []
    if isinstance(content, list):
        for b in content:
            if isinstance(b, str):
                out.append(b)
            elif isinstance(b, dict) and b.get("type") in (None, "text", "input_text", "output_text") \
                    and isinstance(b.get("text"), str):
                out.append(b["text"])
    return "\n".join(x for x in out if x)


NOISE = re.compile(r"^\s*(<command-|<local-command|<environment_context|<user_instructions|<system-reminder|"
                   r"<user_info|# AGENTS\.md instructions|Caveat: The messages below|\[Request interrupted)", re.I)


def _title_from(msgs: list[dict[str, Any]]) -> str:
    for m in msgs:
        if m["role"] == "user" and m["text"].strip():
            return " ".join(m["text"].split())[:80]
    return "Imported thread"


def _file_ok(p: pathlib.Path) -> bool:
    try:
        return p.is_file() and 0 < p.stat().st_size <= MAX_FILE
    except OSError:
        return False


def _count(path: pathlib.Path, needles: tuple[bytes, ...]) -> int:
    """Rough message count without parsing: occurrences of the needles, chunk by chunk."""
    n, tail = 0, b""
    with open(path, "rb") as f:
        while True:
            chunk = f.read(1 << 20)
            if not chunk:
                break
            buf = tail + chunk
            n += sum(buf.count(x) for x in needles)
            tail = buf[-64:]
    return n


# ---- one reader per CLI -----------------------------------------------------------------
# A reader yields "source records": {id, path, mtime} for listing (cheap) and parses one
# session fully into {id, source, title, project, started, updated, model, tokens, messages}.

def _roots(src: str, root: str | None) -> pathlib.Path:
    if root:
        return pathlib.Path(root).expanduser()
    h = _home()
    env = os.environ
    return {"claude": pathlib.Path(env.get("CLAUDE_CONFIG_DIR") or h / ".claude"),
            "codex": pathlib.Path(env.get("CODEX_HOME") or h / ".codex"),
            "gemini": pathlib.Path(env.get("GEMINI_CLI_HOME") or h / ".gemini"),
            "grok": pathlib.Path(env.get("GROK_HOME") or h / ".grok"),
            "opencode": pathlib.Path(env.get("XDG_DATA_HOME") or h / ".local/share") / "opencode"}[src]


def _files(src: str, base: pathlib.Path) -> list[pathlib.Path]:
    """Session files (or folders for grok / opencode) under the CLI's folder."""
    out: list[pathlib.Path] = []
    with contextlib.suppress(OSError):
        if src == "claude":
            out = [p for p in (base / "projects").glob("*/*.jsonl")]
        elif src == "codex":
            out = [p for d in ("sessions", "archived_sessions") for p in (base / d).rglob("rollout-*.jsonl")]
        elif src == "gemini":
            out = [p for p in (base / "tmp").glob("*/chats/session-*.json*")]
        elif src == "grok":
            out = [p.parent for p in (base / "sessions").glob("*/*/summary.json")]
        elif src == "opencode":
            out = [p for p in (base / "storage" / "session").glob("*/*.json")]
    return out


def _mtime(p: pathlib.Path) -> float:
    with contextlib.suppress(OSError):
        return p.stat().st_mtime
    return 0.0


def _sid(src: str, p: pathlib.Path) -> str:
    return p.name if src == "grok" else p.stem


# -- Claude Code ---

def _parse_claude(p: pathlib.Path, light: bool = False) -> dict[str, Any]:
    msgs: list[dict[str, Any]] = []
    title = project = model = sid = started = updated = None
    tin = tout = 0
    seen_usage: set[str] = set()
    last_key = None
    for o in _jsonl(p):
        t = o.get("type")
        sid = sid or o.get("sessionId")
        project = project or o.get("cwd")
        ts = _iso(o.get("timestamp"))
        if ts:
            started, updated = started or ts, ts
        if t == "summary" and isinstance(o.get("summary"), str):
            title = title or o["summary"]
            continue
        if t not in ("user", "assistant") or o.get("isSidechain") or o.get("isMeta"):
            continue
        m = o.get("message") or {}
        role = m.get("role") or t
        text = _text_of(m.get("content")).strip()
        if t == "assistant":
            model = model or m.get("model")
            mid = m.get("id") or o.get("uuid")
            u = m.get("usage") or {}
            if mid and mid not in seen_usage and u:
                seen_usage.add(mid)
                tin += int(u.get("input_tokens") or 0) + int(u.get("cache_creation_input_tokens") or 0)
                tout += int(u.get("output_tokens") or 0)
            key = ("assistant", mid)
        else:
            key = None
        if not text or (role == "user" and NOISE.match(text)):
            continue
        if key and msgs and last_key == key:            # one reply written as several lines
            msgs[-1]["text"] += "\n" + text
        else:
            msgs.append({"role": role, "text": text, "ts": ts})
        last_key = key
        if light and len(msgs) >= 3:
            break
    return {"id": sid or p.stem, "title": title or _title_from(msgs), "project": project or "", "started": started,
            "updated": updated, "model": model, "tokens": {"in": tin, "out": tout}, "messages": msgs}


# -- OpenAI Codex ---

def _parse_codex(p: pathlib.Path, light: bool = False) -> dict[str, Any]:
    msgs: list[dict[str, Any]] = []
    alt: list[dict[str, Any]] = []                      # event_msg copies, used only if there are no response items
    sid = project = model = started = updated = None
    tokens = {"in": 0, "out": 0}
    for o in _jsonl(p):
        ts = _iso(o.get("timestamp"))
        if ts:
            started, updated = started or ts, ts
        pl = o.get("payload") if isinstance(o.get("payload"), dict) else o
        typ, otyp = pl.get("type"), o.get("type")
        if otyp == "session_meta" or ("id" in o and "instructions" in o and "payload" not in o):
            sid = sid or pl.get("id") or o.get("id")
            project = project or pl.get("cwd")
            started = _iso(pl.get("timestamp") or o.get("timestamp")) or started
        elif otyp == "turn_context":
            project = project or pl.get("cwd")
            model = pl.get("model") or model
        elif otyp == "event_msg" and typ == "token_count":
            u = ((pl.get("info") or {}).get("total_token_usage") or {})
            if u:
                tokens = {"in": int(u.get("input_tokens") or 0), "out": int(u.get("output_tokens") or 0)}
        elif otyp == "event_msg" and typ in ("user_message", "agent_message") and isinstance(pl.get("message"), str):
            alt.append({"role": "user" if typ == "user_message" else "assistant", "text": pl["message"].strip(), "ts": ts})
        elif (otyp == "response_item" or otyp is None or otyp == "message") and (typ == "message" or o.get("type") == "message"):
            role = pl.get("role")
            if role not in ("user", "assistant"):
                continue
            text = _text_of(pl.get("content")).strip()
            if text and not (role == "user" and NOISE.match(text)):
                msgs.append({"role": role, "text": text, "ts": ts})
        if light and len(msgs) >= 3:
            break
    msgs = msgs or [m for m in alt if m["text"] and not NOISE.match(m["text"])]
    return {"id": sid or p.stem, "title": _title_from(msgs), "project": project or "", "started": started,
            "updated": updated, "model": model, "tokens": tokens, "messages": msgs}


# -- Gemini CLI ---

def _gemini_project(p: pathlib.Path) -> str:
    d = p.parent.parent                                  # tmp/<project>/
    for name in (".project_root", "project_root"):
        with contextlib.suppress(OSError):
            return (d / name).read_text(encoding="utf-8", errors="replace").strip().splitlines()[0]
    return ""


def _parse_gemini(p: pathlib.Path, light: bool = False) -> dict[str, Any]:
    recs: list[dict[str, Any]] = []
    meta: dict[str, Any] = {}
    if p.suffix == ".jsonl":
        for o in _jsonl(p):
            if "sessionId" in o and "messages" not in o and o.get("type") not in ("user", "gemini"):
                meta = {**meta, **o}
            elif isinstance(o.get("messages"), list):
                meta, recs = o, o["messages"]
            else:
                recs.append(o)
    else:
        d = _json(p)
        if isinstance(d, dict):
            meta, recs = d, [m for m in d.get("messages", []) if isinstance(m, dict)]
        elif isinstance(d, list):
            recs = [m for m in d if isinstance(m, dict)]
    msgs: list[dict[str, Any]] = []
    model = None
    tin = tout = 0
    for m in recs:
        role = {"user": "user", "gemini": "assistant", "model": "assistant", "assistant": "assistant"}.get(m.get("type") or m.get("role"))
        if not role:
            continue
        text = _text_of(m.get("content") if m.get("content") is not None else m.get("parts")).strip()
        if role == "assistant":
            model = model or m.get("model")
            k = m.get("tokens") or {}
            tin += int(k.get("input") or 0)
            tout += int(k.get("output") or 0)
        if text:
            msgs.append({"role": role, "text": text, "ts": _iso(m.get("timestamp"))})
    ts = [m["ts"] for m in msgs if m["ts"]]
    return {"id": str(meta.get("sessionId") or p.stem), "title": _title_from(msgs), "project": _gemini_project(p),
            "started": _iso(meta.get("startTime")) or (ts[0] if ts else None),
            "updated": _iso(meta.get("lastUpdated")) or (ts[-1] if ts else None), "model": model,
            "tokens": {"in": tin, "out": tout}, "messages": msgs}


# -- Grok Build ---

def _grok_cwd(d: pathlib.Path, info: dict[str, Any]) -> str:
    for k in ("cwd", "working_directory", "workingDirectory", "working_dir"):
        if isinstance(info.get(k), str) and info[k]:
            return info[k]
    with contextlib.suppress(OSError):
        return (d.parent / ".cwd").read_text(encoding="utf-8", errors="replace").strip()
    return urllib.parse.unquote(d.parent.name)


def _parse_grok(d: pathlib.Path, light: bool = False) -> dict[str, Any]:
    s = _json(d / "summary.json") or {}
    info = s.get("info") if isinstance(s.get("info"), dict) else {}
    sid = str(info.get("session_id") or info.get("sessionId") or info.get("id") or s.get("session_id") or d.name)
    msgs: list[dict[str, Any]] = []
    cur: dict[str, Any] | None = None
    updates = d / "updates.jsonl"
    if _file_ok(updates):
        for o in _jsonl(updates):
            pr = o.get("params") if isinstance(o.get("params"), dict) else {}
            u = pr.get("update") if isinstance(pr.get("update"), dict) else pr
            kind = u.get("sessionUpdate")
            if kind not in ("user_message_chunk", "agent_message_chunk"):
                if kind in ("tool_call", "tool_call_update"):
                    cur = None
                continue
            role = "user" if kind == "user_message_chunk" else "assistant"
            text = _text_of(u.get("content"))
            if cur is None or cur["role"] != role:
                cur = {"role": role, "text": "", "ts": _iso(o.get("timestamp_us") and float(o["timestamp_us"]) / 1e6
                                                            or o.get("timestamp"))}
                msgs.append(cur)
            cur["text"] += text
            if light and len(msgs) >= 3:
                break
    msgs = [m for m in msgs if m["text"].strip() and not (m["role"] == "user" and NOISE.match(m["text"]))]
    for m in msgs:
        m["text"] = m["text"].strip()
    sig = _json(d / "signals.json") or {}
    flat = {}
    for src in (sig, sig.get("tokens") if isinstance(sig.get("tokens"), dict) else {},
                sig.get("usage") if isinstance(sig.get("usage"), dict) else {}):
        flat.update({k: v for k, v in src.items() if isinstance(v, (int, float))})
    tin = int(flat.get("input_tokens") or flat.get("inputTokens") or flat.get("prompt_tokens") or 0)
    tout = int(flat.get("output_tokens") or flat.get("outputTokens") or flat.get("completion_tokens") or 0)
    title = s.get("generated_title") or s.get("session_summary") or _title_from(msgs)
    return {"id": sid, "title": " ".join(str(title).split())[:80], "project": _grok_cwd(d, info),
            "started": _iso(s.get("created_at")), "updated": _iso(s.get("updated_at")),
            "model": s.get("current_model_id"), "tokens": {"in": tin, "out": tout}, "messages": msgs}


# -- OpenCode ---

def _parse_opencode(p: pathlib.Path, light: bool = False) -> dict[str, Any]:
    s = _json(p) or {}
    sid = str(s.get("id") or p.stem)
    store_dir = p.parent.parent.parent                       # …/storage
    mdir = store_dir / "message" / sid
    recs = []
    with contextlib.suppress(OSError):
        for mp in mdir.glob("*.json"):
            m = _json(mp)
            if isinstance(m, dict):
                recs.append(m)
    recs.sort(key=lambda m: ((m.get("time") or {}).get("created") or 0, str(m.get("id"))))
    msgs: list[dict[str, Any]] = []
    model = None
    tin = tout = 0
    for m in recs:
        role = m.get("role")
        if role not in ("user", "assistant"):
            continue
        parts = []
        with contextlib.suppress(OSError):
            for pp in (store_dir / "part" / str(m.get("id"))).glob("*.json"):
                x = _json(pp)
                if isinstance(x, dict) and x.get("type") == "text" and isinstance(x.get("text"), str):
                    parts.append((str(x.get("id")), x["text"]))
        text = "\n".join(t for _i, t in sorted(parts)).strip()
        if role == "assistant":
            md = m.get("model") if isinstance(m.get("model"), dict) else {}
            model = model or m.get("modelID") or md.get("modelID")
            k = m.get("tokens") or {}
            tin += int(k.get("input") or 0)
            tout += int(k.get("output") or 0)
        if text:
            msgs.append({"role": role, "text": text, "ts": _iso((m.get("time") or {}).get("created"))})
    tm = s.get("time") or {}
    return {"id": sid, "title": " ".join(str(s.get("title") or _title_from(msgs)).split())[:80],
            "project": s.get("directory") or "", "started": _iso(tm.get("created")), "updated": _iso(tm.get("updated")),
            "model": model, "tokens": {"in": tin, "out": tout}, "messages": msgs}


PARSERS = {"claude": _parse_claude, "codex": _parse_codex, "gemini": _parse_gemini, "grok": _parse_grok,
           "opencode": _parse_opencode}
COUNT_NEEDLES = {"claude": (b'"type":"user"', b'"type":"assistant"', b'"type": "user"', b'"type": "assistant"'),
                 "codex": (b'"type":"message"', b'"type": "message"')}


# ---- public API -------------------------------------------------------------------------

def imported_ids() -> set[tuple[str, str]]:
    return {((t.get("imported") or {}).get("from"), (t.get("imported") or {}).get("id"))
            for t in store.all_tasks() if t.get("imported")}


def installed(src: str, root: str | None = None) -> bool:
    return _roots(src, root).is_dir()


def list_sessions(src: str, limit: int = 200, project: str | None = None, root: str | None = None
                  ) -> list[dict[str, Any]]:
    """Preview of what can be imported, newest first. Reads only the start of each session."""
    if src not in PARSERS:
        raise ValueError(f"can't import from {src!r}; choose: {', '.join(PARSERS)}")
    base = _roots(src, root)
    have = imported_ids()
    out = []
    items = sorted(_files(src, base), key=_mtime, reverse=True)
    want = os.path.realpath(os.path.expanduser(project)) if project else None
    for p in items:
        if len(out) >= limit:
            break
        probe = p / "updates.jsonl" if src == "grok" else p
        if src != "grok" and not _file_ok(p):
            continue
        if src == "grok" and not (p / "summary.json").is_file():
            continue
        try:
            s = PARSERS[src](p, light=True)
            n = _count(probe, COUNT_NEEDLES[src]) if src in COUNT_NEEDLES and _file_ok(probe) else len(s["messages"])
        except (OSError, ValueError, KeyError, TypeError):
            continue
        if want and os.path.realpath(s["project"] or "/nonexistent") != want:
            continue
        sid = s["id"]
        upd = s["updated"] if src in ("grok", "opencode", "gemini") else None   # claude/codex: only the start was read
        out.append({"id": _sid(src, p), "source": src, "title": redact(s["title"]),
                    "project": s["project"], "started": s["started"], "updated": upd or au.iso(_mtime(p)),
                    "messages": n, "model": s["model"], "provider": PROVIDER[src], "imported": (src, sid) in have,
                    "path": str(p)})
    out.sort(key=lambda r: r["updated"] or "", reverse=True)
    return out


def read_session(src: str, sid: str, root: str | None = None) -> dict[str, Any]:
    """One session fully parsed (messages redacted). Raises ValueError when not found."""
    base = _roots(src, root)
    for p in _files(src, base):
        if sid in (_sid(src, p), p.stem, p.name) or (p.stem.endswith(sid) and len(sid) >= 8):
            s = PARSERS[src](p)
            break
    else:
        raise ValueError(f"no {LABEL.get(src, src)} session {sid!r} found")
    cnt = [0]
    s["title"] = redact(s["title"], cnt)
    s["messages"] = [{"role": m["role"], "text": redact(m["text"][:MAX_TEXT], cnt), "ts": m["ts"]}
                     for m in s["messages"][:MAX_MESSAGES]]
    s["redacted"] = cnt[0]
    s["source"] = src
    return s


def import_session(src: str, sid: str, root: str | None = None, group: str | None = "Imported") -> dict[str, Any]:
    """Make an Obuntu thread from one CLI session. Returns {id, title, messages, redacted}."""
    s = read_session(src, sid, root)
    if (src, s["id"]) in imported_ids():
        raise ValueError(f"“{s['title']}” is already imported")
    if not s["messages"]:
        raise ValueError(f"“{s['title']}” has no messages to import")
    from ai.tasks import cli
    tid = cli._new_id(s["title"])
    key = PROVIDER[src]
    first = next((m["text"] for m in s["messages"] if m["role"] == "user"), s["title"])
    t: dict[str, Any] = {
        "id": tid, "title": s["title"], "prompt": first[:4000], "project": s["project"] or str(au.HOME),
        "cwd": s["project"] or str(au.HOME), "workspace_mode": "sandbox", "workspace": None, "job": "coding",
        "mode": "edit", "pinned": None, "force_key": None, "model_pref": None, "status": "done",
        "reason": f"imported from {LABEL[src]}", "key": key, "provider": key, "account": None, "model": s["model"],
        "created": s["started"] or au.iso(time.time()), "ended": s["updated"], "attempts": [], "handoffs": 0,
        "sessions": {}, "needs_user": None, "seq": 0, "events": [], "tier": "off",
        "tokens": {"in": int(s["tokens"]["in"]), "out": int(s["tokens"]["out"]), "estimated": False},
        "imported": {"from": src, "id": s["id"], "label": LABEL[src], "at": au.iso(time.time()),
                     "messages": len(s["messages"]), "redacted": s["redacted"]},
    }
    if group:
        t["group"] = group
    for m in s["messages"]:
        e = store.add_event(t, m["role"], m["text"], key=key, model=s["model"], imported=True)
        if m["ts"]:
            e["ts"] = m["ts"]
    t["attempts"].append({"key": key, "provider": key, "account": None, "model": s["model"], "started": t["created"],
                          "ended": t["ended"], "exit": 0, "kind": "ok", "result": "", "resumed": False})
    store.TASKS_DIR.mkdir(parents=True, exist_ok=True, mode=0o700)
    store.task_dir(tid).mkdir(mode=0o700)
    t["updated"] = s["updated"] or au.iso(time.time())      # keep the original order in the list
    store.write_private(store.task_dir(tid) / "task.json", json.dumps(t, indent=1))
    store.append_private(store.task_dir(tid) / "output.log", "")
    return {"id": tid, "title": s["title"], "messages": len(s["messages"]), "redacted": s["redacted"], "source": src}


def run_cli(src: str, list_only: bool = False, ids: list[str] | None = None, import_all: bool = False,
            project: str | None = None, limit: int = 200, root: str | None = None) -> dict[str, Any]:
    """`obuntu-ai threads import …`. Listing never imports; importing needs --id or --all."""
    sess = list_sessions(src, limit=limit, project=project, root=root)
    view = [{k: v for k, v in x.items() if k != "path"} for x in sess]
    if list_only:
        return {"source": src, "label": LABEL[src], "found": installed(src, root), "sessions": view}
    chosen = [x["id"] for x in sess if not x["imported"]] if import_all else list(ids or [])
    if not chosen:
        raise ValueError("choose what to import: --id SESSION (see --list) or --all")
    done, failed = [], []
    for sid in chosen:
        try:
            done.append(import_session(src, sid, root))
        except (ValueError, OSError) as e:
            failed.append({"id": sid, "error": str(e)})
    return {"source": src, "imported": done, "failed": failed}
