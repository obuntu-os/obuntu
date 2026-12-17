#!/usr/bin/env python3
"""
Obuntu AI usage tracker: tokens used and quota left for every AI provider.

Reads what each tool already writes on this machine, plus one live usage check per
CLI provider using that CLI's own sign-in (see "Live usage checks" below). The only
other probe is Ollama's /api/ps on 127.0.0.1.

  Claude Code (Pro/Max)  live from api.anthropic.com/api/oauth/usage (Claude Code's own
                         sign-in), else ~/.claude.json "cachedUsageUtilization", T3 Code's
                         ~/.t3/caches/claudeAgent.json; token counts from
                         ~/.claude/projects/**/*.jsonl (assistant message usage only).
  Codex CLI (ChatGPT)    live from chatgpt.com/backend-api/wham/usage (~/.codex/auth.json),
                         else ~/.codex/sessions/**/rollout-*.jsonl token_count events
                         (tokens plus the primary/secondary rate-limit windows).
  Gemini CLI             live per-model quota from cloudcode-pa.googleapis.com
                         (~/.gemini/oauth_creds.json), else a labelled estimate of the
                         free daily request limit; tokens from ~/.gemini/tmp/*/chats.
  Antigravity (agy)      live per-group 5-hour / weekly quota from agy's own `agy usage --json`
                         (agy fetches it from Google with its own sign-in; we never read the token).
  Copilot                live monthly premium requests from api.github.com/copilot_internal/user
                         (gh / Copilot CLI sign-in saved in a file). Experimental.
  Grok CLI (Grok Build)  plan usage from `grok usage --json` when available; token counts and
                         models from ~/.grok/sessions/*/*/signals.json; else Obuntu's call log
                         + active rate limits ("no live quota from Grok").
  Cursor (cursor-agent)  sign-in status (auth files, CURSOR_API_KEY, `cursor-agent status`),
                         cached windows from ~/.t3/caches/cursor.json when present, token counts
                         and rate-limit errors from ~/.cursor/projects/*/sdk-agent-store/*/*.db;
                         else Obuntu's call log + active rate limits ("no live quota from Cursor").
  Kiro, OpenCode, Pi     sign-in status and Obuntu's own calls; OpenCode token counts from
                         ~/.local/share/opencode/storage; "no live quota from <provider>".
  Extra accounts         one row per account from ai/accounts.py ("claude-sub@work"), each
                         reading its own config dir with its own live cache and back-off.
  Sign-in changes        re-checked every snapshot (file mtimes; status commands cached 10 s);
                         a change drops that provider's live cache and error back-off.
  Local (Ollama, llama)  unlimited; reports loaded models, RAM and GPU load
                         (never wakes a sleeping D3cold NVIDIA GPU).
  API keys / others      Obuntu's own call log (~/.local/state/obuntu/ai-usage.jsonl),
                         with an optional daily token budget from ai-usage.toml.

Privacy: only counts, model names and timestamps are read from the logs. Prompt
and response text is never stored, returned or printed.

Every figure carries "exact": true only when the provider itself reported it.
Everything else is an estimate and is labelled so.
"""
from __future__ import annotations

import datetime as _dt
import glob
import json
import os
import pathlib
import re
import shutil
import sqlite3
import subprocess
import time
import tomllib
import urllib.parse
import urllib.request
from typing import Any, Callable

HOME = pathlib.Path.home()
STATE_DIR = pathlib.Path(os.environ.get("XDG_STATE_HOME", HOME / ".local/state")) / "obuntu"
CONFIG_DIR = pathlib.Path(os.environ.get("XDG_CONFIG_HOME", HOME / ".config")) / "obuntu"
CACHE_DIR = pathlib.Path(os.environ.get("XDG_CACHE_HOME", HOME / ".cache")) / "obuntu"
USAGE_LOG = STATE_DIR / "ai-usage.jsonl"
LIMITS_FILE = STATE_DIR / "ai-ratelimits.json"
CONFIG_FILE = CONFIG_DIR / "ai-usage.toml"
INDEX_FILE = CACHE_DIR / "ai-usage-index.json"
SNAPSHOT_TTL = 20.0

WARN_PCT = 25.0
CRIT_PCT = 10.0
LOG_MAX_BYTES = 4 * 1024 * 1024
SCAN_DAYS = 8
DAY = 86400

# Rough Claude subscription budgets per 5-hour block, in tokens (input + output +
# cache writes; cache reads excluded). Community-measured, NOT published by
# Anthropic; only used when Claude Code has no cached utilisation to report.
CLAUDE_BLOCK_ESTIMATES = {"pro": 19_000, "max5": 88_000, "max20": 220_000}
# Gemini CLI free tier with a personal Google account: 60 requests/min, 1000/day
# (Google's published Code Assist free limits; may change).
GEMINI_FREE_DAILY_REQUESTS = 1000

SHORT = {
    "claude-sub": "Claude", "codex-sub": "Codex", "gemini-sub": "Gemini",
    "antigravity-sub": "Antigravity", "grok-sub": "Grok", "opencode-sub": "OpenCode", "cursor-sub": "Cursor",
    "kiro-sub": "Kiro", "pi-sub": "Pi", "copilot-sub": "Copilot", "ollama": "Ollama",
    "local-openai": "Local", "anthropic": "Anthropic API", "openai": "OpenAI API",
    "gemini": "Gemini API", "openrouter": "OpenRouter", "opencode-zen": "OpenCode Zen",
    "xai": "Grok API", "groq": "Groq", "deepseek": "DeepSeek", "mistral": "Mistral",
    "fireworks": "Fireworks", "together": "Together", "custom": "Custom",
}
LOCAL_PROVIDERS = ("ollama", "local-openai")


# ---------------------------------------------------------------------------
# Small helpers
# ---------------------------------------------------------------------------

def now() -> float:
    return time.time()


def iso(ts: float | None) -> str | None:
    if ts is None:
        return None
    return _dt.datetime.fromtimestamp(ts, _dt.timezone.utc).isoformat(timespec="seconds")


def parse_ts(v: Any) -> float | None:
    """ISO-8601 string, epoch seconds or epoch milliseconds -> epoch seconds."""
    if v is None or v == "":
        return None
    if isinstance(v, (int, float)):
        return float(v) / 1000.0 if v > 1e11 else float(v)
    try:
        s = str(v).strip()
        if s.isdigit():
            return parse_ts(int(s))
        d = _dt.datetime.fromisoformat(s.replace("Z", "+00:00"))
        if d.tzinfo is None:
            d = d.replace(tzinfo=_dt.timezone.utc)
        return d.timestamp()
    except Exception:
        return None


def local_midnight(ts: float | None = None) -> float:
    d = _dt.datetime.fromtimestamp(ts if ts is not None else now()).astimezone()
    return d.replace(hour=0, minute=0, second=0, microsecond=0).timestamp()


def fmt_duration(secs: float | None) -> str:
    if secs is None:
        return "-"
    secs = max(0, int(secs))
    d, r = divmod(secs, DAY)
    h, r = divmod(r, 3600)
    m = r // 60
    if d:
        return f"{d}d {h}h"
    if h:
        return f"{h}h {m:02d}m"
    return f"{m}m" if m else f"{secs}s"


def fmt_tokens(n: float | int | None) -> str:
    if not n:
        return "0"
    n = float(n)
    for unit, div in (("B", 1e9), ("M", 1e6), ("k", 1e3)):
        if n >= div:
            return f"{n / div:.1f}{unit}"
    return str(int(n))


def level_for(remaining: float | None) -> str:
    if remaining is None:
        return "none"
    if remaining < CRIT_PCT:
        return "crit"
    if remaining < WARN_PCT:
        return "warn"
    return "ok"


def estimate_tokens(text_or_chars: str | int | None) -> int:
    """Roughly 4 characters per token for English and code."""
    if text_or_chars is None:
        return 0
    n = text_or_chars if isinstance(text_or_chars, int) else len(text_or_chars)
    return max(0, (n + 3) // 4)


def _read_json(path: pathlib.Path) -> Any:
    try:
        with open(path, encoding="utf-8") as f:
            return json.load(f)
    except Exception:
        return None


def _write_json_atomic(path: pathlib.Path, data: Any) -> None:
    try:
        path.parent.mkdir(parents=True, exist_ok=True)
        tmp = path.with_name(f".{path.name}.{os.getpid()}.tmp")
        tmp.write_text(json.dumps(data, separators=(",", ":")))
        os.replace(tmp, path)
    except Exception:
        pass


def load_config() -> dict[str, Any]:
    """~/.config/obuntu/ai-usage.toml (all keys optional):

    [thresholds]
    warn = 25            # % remaining: top-bar gauge turns yellow below this
    critical = 10        # % remaining: red, and the orchestrator avoids the provider

    [claude]
    plan = "auto"        # auto | pro | max5 | max20 (auto reads Claude Code's sign-in)
    block_token_limit = 0   # override the 5-hour estimate (tokens), 0 = built-in
    live = true          # live % from Anthropic with Claude Code's sign-in (false = off)

    [codex]
    live = true          # live % from ChatGPT with Codex's sign-in

    [gemini]
    daily_requests = 1000   # 0 = unknown / paid
    live = true          # live quota from Google with Gemini CLI's sign-in

    [budgets]            # optional daily token budgets for pay-as-you-go API keys
    anthropic = 2000000
    openai = 1000000
    """
    cfg: dict[str, Any] = {"thresholds": {}, "claude": {}, "gemini": {}, "codex": {},
                           "cursor": {}, "grok": {}, "budgets": {}}
    try:
        raw = tomllib.loads(CONFIG_FILE.read_text())
        for k, v in raw.items():
            if isinstance(v, dict):
                cfg.setdefault(k, {}).update(v)
    except Exception:
        pass
    return cfg


def _apply_thresholds(cfg: dict[str, Any]) -> None:
    global WARN_PCT, CRIT_PCT
    t = cfg.get("thresholds") or {}
    try:
        WARN_PCT = float(t.get("warn", WARN_PCT))
        CRIT_PCT = float(t.get("critical", CRIT_PCT))
    except (TypeError, ValueError):
        pass


# ---------------------------------------------------------------------------
# Obuntu's own call log + rate-limit memory
# ---------------------------------------------------------------------------

ERROR_PATTERNS = (
    ("quota", r"insufficient_quota|exceeded your current quota|billing|out of credits|credit balance|spend limit"),
    ("rate_limit", r"\b429\b|rate.?limit|too many requests|usage limit|limit reached|resource_exhausted|"
                   r"quota exceeded|exhausted your|hit your limit|try again (?:in|at|later)"),
    ("overloaded", r"\b529\b|overloaded|\b503\b|service unavailable|capacity"),
    ("auth", r"\b401\b|\b403\b|unauthori[sz]ed|not logged in|please (?:log|sign) ?in|invalid api key|"
             r"authentication|missing api key|credentials"),
    ("timeout", r"timed? ?out|timeout"),
    ("unavailable", r"connection refused|not installed|not found|no local|unreachable|name or service"),
)


def classify_error(text: str | BaseException | None) -> str:
    """Map an error message to: rate_limit | quota | overloaded | auth | timeout | unavailable | other."""
    s = str(text or "").lower()
    for kind, pat in ERROR_PATTERNS:
        if re.search(pat, s):
            return kind
    return "other"


def parse_retry_after(text: str | BaseException | None, base_ts: float | None = None) -> float | None:
    """Best-effort reset time (epoch) from a provider error message."""
    s = str(text or "")
    ref = base_ts if base_ts is not None else now()
    m = re.search(r"limit reached\|(\d{9,13})", s)            # Claude Code: "...|<epoch>"
    if m:
        return parse_ts(int(m.group(1)))
    m = re.search(r"retry[- ]after[:= ]+(\d+)", s, re.I)
    if m:
        return ref + int(m.group(1))
    for m in re.finditer(
        r"(?:try again|resets?) in\s+"
        r"(?:(\d+(?:\.\d+)?)\s*d(?:ays?)?\s*)?"
        r"(?:(\d+(?:\.\d+)?)\s*h(?:ours?|rs?)?\s*)?"
        r"(?:(\d+(?:\.\d+)?)\s*m(?:in(?:ute)?s?)?\s*)?"
        r"(?:(\d+(?:\.\d+)?)\s*s(?:ec(?:ond)?s?)?)?",
        s, re.I,
    ):
        if any(m.groups()):
            d, h, mi, se = (float(g) if g else 0.0 for g in m.groups())
            return ref + d * DAY + h * 3600 + mi * 60 + se
    m = re.search(r"resets?(?: at)?\s+(\d{4}-\d\d-\d\dT[\d:.]+(?:Z|[+-]\d\d:?\d\d)?)", s, re.I)
    if m:
        return parse_ts(m.group(1))
    return None


def _rotate_log() -> None:
    try:
        if USAGE_LOG.stat().st_size > LOG_MAX_BYTES:
            lines = USAGE_LOG.read_text(errors="replace").splitlines()[-5000:]
            tmp = USAGE_LOG.with_suffix(".tmp")
            tmp.write_text("\n".join(lines) + "\n")
            os.replace(tmp, USAGE_LOG)
    except Exception:
        pass


def record(provider: str, model: str | None = None, in_tokens: int = 0, out_tokens: int = 0,
           ms: int | float = 0, ok: bool = True, job: str = "", *, error: str | BaseException | None = None,
           estimated: bool = True, session: str = "", source: str = "obuntu") -> dict[str, Any]:
    """Append one AI call to ~/.local/state/obuntu/ai-usage.jsonl. Never raises.

    Pass the raw error on failure: only its *kind* (rate_limit, auth...) is stored,
    never its text. A rate_limit/quota failure also marks the provider as limited
    so the orchestrator stops picking it until the reset time (or 15 minutes)."""
    entry: dict[str, Any] = {
        "ts": round(now(), 3), "provider": provider, "model": model or "", "job": job or "",
        "in": int(in_tokens or 0), "out": int(out_tokens or 0), "ms": int(ms or 0),
        "ok": bool(ok), "est": bool(estimated), "src": source,
    }
    if session:
        entry["session"] = session
    if not ok:
        kind = classify_error(error)
        entry["err"] = kind
        if kind in ("rate_limit", "quota"):
            mark_limited(provider, until=parse_retry_after(error), reason=kind, model=model)
    try:
        STATE_DIR.mkdir(parents=True, exist_ok=True)
        with open(USAGE_LOG, "a", encoding="utf-8") as f:
            f.write(json.dumps(entry, separators=(",", ":")) + "\n")
        _rotate_log()
        _invalidate_snapshot()
    except Exception:
        pass
    return entry


def read_log(since: float = 0.0) -> list[dict[str, Any]]:
    out: list[dict[str, Any]] = []
    try:
        with open(USAGE_LOG, encoding="utf-8", errors="replace") as f:
            for line in f:
                try:
                    e = json.loads(line)
                except Exception:
                    continue
                if isinstance(e, dict) and float(e.get("ts", 0)) >= since:
                    out.append(e)
    except OSError:
        pass
    return out


def task_costs(since: float = 0.0, limit: int = 30, rows: list[dict[str, Any]] | None = None) -> list[dict[str, Any]]:
    """What each task cost: usage-log rows grouped by their task/session id (Pilot tasks, AI
    Threads, orchestrated jobs), newest first. Counts only: tokens, calls, time, providers."""
    by: dict[str, dict[str, Any]] = {}
    for e in rows if rows is not None else read_log(since):
        sid = str(e.get("session") or "")
        if not sid:
            continue
        t = by.setdefault(sid, {"id": sid, "source": e.get("src", ""), "job": e.get("job", ""), "in": 0, "out": 0,
                                "calls": 0, "failed": 0, "ms": 0, "estimated": False, "providers": [],
                                "first": e.get("ts", 0), "last": e.get("ts", 0)})
        t["in"] += int(e.get("in") or 0)
        t["out"] += int(e.get("out") or 0)
        t["calls"] += 1
        t["failed"] += 0 if e.get("ok", True) else 1
        t["ms"] += int(e.get("ms") or 0)
        t["estimated"] = t["estimated"] or bool(e.get("est"))
        pm = f"{e.get('provider', '')}:{e.get('model') or 'default'}"
        if pm not in t["providers"]:
            t["providers"].append(pm)
        t["first"] = min(t["first"], e.get("ts", 0))
        t["last"] = max(t["last"], e.get("ts", 0))
    out = sorted(by.values(), key=lambda t: -float(t["last"] or 0))[:max(1, limit)]
    for t in out:
        t["total"] = t["in"] + t["out"]
    return out


def mark_limited(provider: str, until: float | None = None, reason: str = "rate_limit",
                 model: str | None = None, cooldown: float = 900.0) -> None:
    data = _read_json(LIMITS_FILE) or {}
    data[provider] = {"until": float(until) if until else now() + cooldown, "reason": reason,
                      "at": now(), "model": model or ""}
    _write_json_atomic(LIMITS_FILE, data)
    _invalidate_snapshot()


def clear_limited(provider: str) -> None:
    data = _read_json(LIMITS_FILE) or {}
    if data.pop(provider, None) is not None:
        _write_json_atomic(LIMITS_FILE, data)
        _invalidate_snapshot()


def active_limits() -> dict[str, dict[str, Any]]:
    data = _read_json(LIMITS_FILE) or {}
    t = now()
    return {k: v for k, v in data.items() if isinstance(v, dict) and float(v.get("until", 0)) > t}


# ---------------------------------------------------------------------------
# Per-file parse index (counts only) so repeated scans stay cheap
# ---------------------------------------------------------------------------

class _Index:
    def __init__(self) -> None:
        raw = _read_json(INDEX_FILE)
        self.data: dict[str, Any] = raw if isinstance(raw, dict) and raw.get("v") == 2 else {"v": 2, "files": {}}
        self.seen: set[str] = set()
        self.dirty = False

    def get(self, path: str, parser: Callable[[str], Any]) -> Any:
        self.seen.add(path)
        try:
            st = os.stat(path)
        except OSError:
            return None
        key = [int(st.st_mtime), st.st_size]
        ent = self.data["files"].get(path)
        if ent and ent.get("k") == key:
            return ent.get("r")
        try:
            res = parser(path)
        except Exception:
            res = None
        self.data["files"][path] = {"k": key, "r": res}
        self.dirty = True
        return res

    def save(self, prefixes: tuple[str, ...]) -> None:
        files = self.data["files"]
        for p in [p for p in files if p.startswith(prefixes) and p not in self.seen]:
            del files[p]
            self.dirty = True
        if self.dirty:
            _write_json_atomic(INDEX_FILE, self.data)


def _recent_files(pattern: str, days: int = SCAN_DAYS) -> list[str]:
    cutoff = now() - days * DAY
    out = []
    for p in glob.glob(pattern, recursive=True):
        try:
            if os.path.getmtime(p) >= cutoff:
                out.append(p)
        except OSError:
            pass
    return out


def _json_lines(path: str):
    with open(path, encoding="utf-8", errors="replace") as f:
        for line in f:
            if not line.strip():
                continue
            try:
                yield json.loads(line)
            except Exception:
                continue


def _sum_tokens(rows: list[list[Any]], since: float, until: float | None = None) -> dict[str, int]:
    """rows: [ts, model, in, out, cache_read, cache_write]."""
    t = {"in": 0, "out": 0, "cache_read": 0, "cache_write": 0, "requests": 0}
    for r in rows:
        if r[0] < since or (until is not None and r[0] >= until):
            continue
        t["in"] += r[2]
        t["out"] += r[3]
        t["cache_read"] += r[4]
        t["cache_write"] += r[5]
        t["requests"] += 1
    t["total"] = t["in"] + t["out"] + t["cache_write"]          # cache reads are cheap; shown apart
    return t


def _by_model(rows: list[list[Any]], since: float) -> dict[str, int]:
    out: dict[str, int] = {}
    for r in rows:
        if r[0] >= since:
            out[r[1] or "?"] = out.get(r[1] or "?", 0) + r[2] + r[3] + r[5]
    return dict(sorted(out.items(), key=lambda kv: -kv[1]))


def _window(wid: str, label: str, used: float | None, resets_at: float | None, mins: int | None,
            exact: bool, source: str, as_of: float | None, scope: str = "") -> dict[str, Any]:
    t = now()
    note = ""
    if used is not None and resets_at and resets_at <= t:
        # The window rolled over after the provider's last report.
        used, note = 0.0, "window reset since last report"
        exact = False
        resets_at = resets_at + (mins or 0) * 60 if mins else None
    used_c = None if used is None else max(0.0, min(100.0, float(used)))
    w = {
        "id": wid, "label": label,
        "used_pct": None if used_c is None else round(used_c, 1),
        "remaining_pct": None if used_c is None else round(100.0 - used_c, 1),
        "resets_at": iso(resets_at), "resets_in": None if not resets_at else max(0, int(resets_at - t)),
        "window_mins": mins, "exact": exact, "source": source,
        "as_of": iso(as_of), "age_secs": None if as_of is None else max(0, int(t - as_of)),
    }
    if scope:
        w["scope"] = scope
    if note:
        w["note"] = note
    return w


def _base(pid: str, label: str, kind: str) -> dict[str, Any]:
    short = SHORT.get(pid, pid)
    if _ACCT.get("usage_id") and _ACCT["usage_id"].split("@", 1)[0] == pid:
        pid, short = _ACCT["usage_id"], _ACCT.get("short") or short
    return {"id": pid, "label": label, "short": short, "kind": kind,
            "available": False, "windows": [], "tokens": {}, "models": {}, "notes": [],
            "remaining_pct": None, "resets_in": None, "resets_at": None, "exact": False,
            "rate_limited": None, "plan": None, "obuntu": None}


# ---------------------------------------------------------------------------
# Accounts: more than one subscription per provider (ai/accounts.py)
# ---------------------------------------------------------------------------
# Collectors read paths through these helpers. While an extra account is being
# collected, _ACCT holds it, so the same code reads that account's own config dir and
# keeps its own live cache, back-off and sign-in state ("claude@work").

_ACCT: dict[str, Any] = {}


def _acct_dir(provider: str) -> pathlib.Path | None:
    if _ACCT.get("provider") == provider and _ACCT.get("dir"):
        return pathlib.Path(_ACCT["dir"])
    return None


def _live_name(base: str) -> str:
    return f"{base}@{_ACCT['id'].split('@', 1)[1]}" if _ACCT.get("id") and "@" in _ACCT["id"] else base


def _claude_dir() -> pathlib.Path:
    return _acct_dir("claude") or HOME / ".claude"


def _claude_json() -> pathlib.Path:
    d = _acct_dir("claude")
    return d / ".claude.json" if d else HOME / ".claude.json"


def _codex_root() -> pathlib.Path:
    return _acct_dir("codex") or pathlib.Path(os.environ.get("CODEX_HOME", HOME / ".codex"))


def _gemini_root() -> pathlib.Path:
    d = _acct_dir("gemini")
    return d / ".gemini" if d else HOME / ".gemini"


def _agy_home() -> pathlib.Path:
    return _acct_dir("antigravity") or HOME


def _acct_env() -> dict[str, str] | None:
    """Environment for running the CLI as the current account (None = as is)."""
    if not _ACCT.get("id") or _ACCT.get("default"):
        return None
    from ai import accounts as aa
    return aa.apply_env(_ACCT["id"])


# ---------------------------------------------------------------------------
# Claude Code
# ---------------------------------------------------------------------------

def _parse_claude_jsonl(path: str) -> dict[str, Any]:
    rows: dict[str, list[Any]] = {}
    limits: list[list[Any]] = []
    cutoff = now() - SCAN_DAYS * DAY
    for d in _json_lines(path):
        if not isinstance(d, dict) or d.get("type") != "assistant":
            continue
        ts = parse_ts(d.get("timestamp"))
        if ts is None or ts < cutoff:
            continue
        msg = d.get("message") if isinstance(d.get("message"), dict) else {}
        if d.get("isApiErrorMessage") or d.get("apiErrorStatus"):
            status = d.get("apiErrorStatus")
            etype = str(d.get("apiErrorType") or d.get("error") or "")
            text_hint = ""
            # Look only for Claude Code's machine marker "limit reached|<epoch>"; nothing else is kept.
            for c in msg.get("content") or []:
                if isinstance(c, dict) and isinstance(c.get("text"), str):
                    m = re.search(r"limit reached\|(\d{9,13})", c["text"])
                    if m:
                        text_hint = m.group(1)
            if status == 429 or "rate_limit" in etype or text_hint:
                limits.append([ts, parse_ts(int(text_hint)) if text_hint else None])
            continue
        u = msg.get("usage")
        model = msg.get("model") or ""
        if not isinstance(u, dict) or model == "<synthetic>":
            continue
        key = f"{msg.get('id')}:{d.get('requestId')}" if msg.get("id") else f"{ts}:{len(rows)}"
        rows[key] = [ts, model, int(u.get("input_tokens") or 0), int(u.get("output_tokens") or 0),
                     int(u.get("cache_read_input_tokens") or 0), int(u.get("cache_creation_input_tokens") or 0)]
    return {"rows": list(rows.values()), "limits": limits}


def _claude_plan(cfg: dict[str, Any]) -> tuple[str, str]:
    plan = str((cfg.get("claude") or {}).get("plan", "auto")).lower()
    if plan != "auto":
        return plan, "ai-usage.toml"
    cred = _read_json(_claude_dir() / ".credentials.json") or {}
    oa = cred.get("claudeAiOauth") or {}
    tier = str(oa.get("rateLimitTier") or "")
    sub = str(oa.get("subscriptionType") or "")
    if "20x" in tier:
        return "max20", "Claude Code sign-in"
    if "5x" in tier or sub == "max":
        return "max5", "Claude Code sign-in"
    if sub:
        return sub, "Claude Code sign-in"
    return "unknown", ""


CLAUDE_LIMIT_LABELS = {"session": "5-hour", "weekly_all": "Weekly", "weekly_scoped": "Weekly"}


# ---------------------------------------------------------------------------
# Live usage checks (shared by every CLI provider)
# ---------------------------------------------------------------------------
# Each check uses the user's own CLI sign-in, sends it only to that provider's own
# host, never stores or logs the token or the response body (only the parsed usage
# figures are cached), never refreshes a token (that would rotate the user's
# sign-in), checks at most once per TTL and backs off after an error.
# Off per provider with  [<provider>] live = false  in ai-usage.toml.

LIVE_USER_AGENT = "obuntu-ai-usage/1.0"
LIVE_TIMEOUT = 5.0


def _http_json(url: str, headers: dict[str, str], body: Any = None) -> Any:
    h = {"User-Agent": LIVE_USER_AGENT, "Accept": "application/json", **headers}
    data = None
    if body is not None:
        data = json.dumps(body).encode()
        h["Content-Type"] = "application/json"
    req = urllib.request.Request(url, data=data, headers=h, method="POST" if data is not None else "GET")
    with urllib.request.urlopen(req, timeout=LIVE_TIMEOUT) as r:
        return json.load(r)


def _jwt_exp(token: str) -> float:
    """The exp claim of a JWT access token (read only to skip expired tokens; not verified)."""
    import base64
    try:
        part = token.split(".")[1]
        claims = json.loads(base64.urlsafe_b64decode(part + "=" * (-len(part) % 4)))
        return float(claims.get("exp") or 0)
    except Exception:
        return 0.0


def _live_usage(name: str, cfg: dict[str, Any], *, ttl: float, backoff: float,
                creds: Callable[[], tuple[Any, str]], fetch: Callable[[Any], Any],
                host: str, refused: str) -> tuple[Any, float, str]:
    """Cached live usage for one provider -> (parsed data | None, as_of, plain-English error).

    creds() returns (credentials | None, reason); a reason with no credentials (expired,
    missing) is shown but not cached, so a fresh sign-in is picked up at once.
    fetch(credentials) returns the parsed figures to cache (never the raw body)."""
    if (cfg.get(name.split("@", 1)[0]) or {}).get("live") is False:
        return None, 0.0, ""
    cache = CACHE_DIR / f"{name}-live-usage.json"

    def cached() -> tuple[Any, float, str] | None:
        c = _read_json(cache) or {}
        if not isinstance(c, dict):
            return None
        t = now()
        if c.get("data") and t - float(c.get("fetched_at") or 0) < ttl:
            return c["data"], float(c["fetched_at"]), ""
        if c.get("error_at") and t - float(c["error_at"]) < float(c.get("backoff") or backoff):
            # Keep showing the last live figures (with their real age) instead of
            # falling back to an hours-old local snapshot while the host is throttling.
            if c.get("data") and c.get("fetched_at"):
                return c["data"], float(c["fetched_at"]), str(c.get("error") or "")
            return None, 0.0, str(c.get("error") or "")
        return None

    hit = cached()
    if hit is not None:
        return hit
    cred, why = creds()
    if not cred:
        return None, 0.0, why
    # One fetch at a time across every caller (usage tab, top bar, router):
    # parallel misses were what tripped the provider's rate limit.
    import fcntl
    CACHE_DIR.mkdir(parents=True, exist_ok=True)
    with open(CACHE_DIR / f".{name}-live.lock", "w") as lk:
        try:
            fcntl.flock(lk, fcntl.LOCK_EX)
        except OSError:
            pass
        hit = cached()
        if hit is not None:
            return hit
        prev = _read_json(cache) or {}
        prev = prev if isinstance(prev, dict) else {}
        t = now()
        try:
            data = fetch(cred)
            if not data:
                raise ValueError("empty usage")
            _write_json_atomic(cache, {"fetched_at": t, "data": data})
            return data, t, ""
        except Exception as e:  # never include the token or response body
            code = getattr(e, "code", None)
            msg = f"{host} is throttling usage checks" if code == 429 else (
                refused if code in (401, 403) else f"couldn't reach {host} for live usage")
            wait = backoff
            try:
                ra = float((getattr(e, "headers", None) or {}).get("Retry-After") or 0)
                wait = max(backoff, min(ra, 3600.0))
            except (TypeError, ValueError):
                pass
            rec = {"error_at": t, "error": msg, "backoff": wait}
            if prev.get("data") and prev.get("fetched_at"):
                rec.update(data=prev["data"], fetched_at=prev["fetched_at"])
            _write_json_atomic(cache, rec)
            if rec.get("data"):
                return rec["data"], float(rec["fetched_at"]), msg
            return None, 0.0, msg


CLAUDE_USAGE_URL = "https://api.anthropic.com/api/oauth/usage"
CLAUDE_LIVE_TTL = 60.0          # the endpoint is throttled; never ask more than once a minute
CLAUDE_LIVE_BACKOFF = 300.0     # after a 429 / error


def _claude_live_fetch(token: str) -> dict[str, Any]:   # separated so tests can replace it
    return _http_json(CLAUDE_USAGE_URL, {"Authorization": f"Bearer {token}",
                                         "anthropic-beta": "oauth-2025-04-20"})


CLAUDE_LIVE_KEYS = ("five_hour", "seven_day", "seven_day_opus", "seven_day_sonnet", "limits")


def _only(data: Any, keys: tuple[str, ...]) -> dict[str, Any]:
    """Keep only the usage figures we show; the rest of a response is never cached."""
    return {k: data[k] for k in keys if isinstance(data, dict) and data.get(k) is not None}


def _claude_creds() -> tuple[str | None, str]:
    cred = _read_json(_claude_dir() / ".credentials.json") or {}
    oa = cred.get("claudeAiOauth") if isinstance(cred, dict) else None
    token = oa.get("accessToken") if isinstance(oa, dict) else None
    exp = float(oa.get("expiresAt") or 0) / 1000 if isinstance(oa, dict) else 0
    if not token:
        return None, ""
    if exp and exp < now():
        return None, "Claude Code sign-in has expired; open Claude Code once to refresh it"
    return str(token).strip(), ""


def _claude_live_windows(cfg: dict[str, Any]) -> tuple[list[dict[str, Any]], str]:
    """Live 5-hour / weekly utilisation straight from Anthropic, the same source Claude
    Code's /usage and T3 Code use. Uses the user's own Claude Code sign-in token, sends it
    only to api.anthropic.com, never stores it. Off with [claude] live = false."""
    data, as_of, err = _live_usage(
        _live_name("claude"), cfg, ttl=CLAUDE_LIVE_TTL, backoff=CLAUDE_LIVE_BACKOFF, creds=_claude_creds,
        fetch=lambda tok: _only(_claude_live_fetch(tok), CLAUDE_LIVE_KEYS), host="Anthropic",
        refused="Claude sign-in was refused (open Claude Code to sign in again)")
    if not isinstance(data, dict):
        return [], err
    wins = []
    for wid, label, mins in (("five_hour", "5-hour", 300), ("seven_day", "Weekly", 10080),
                             ("seven_day_opus", "Weekly (Opus)", 10080),
                             ("seven_day_sonnet", "Weekly (Sonnet)", 10080)):
        w = data.get(wid)
        if isinstance(w, dict) and w.get("utilization") is not None:
            scope = label[8:-1] if "(" in label else ""
            wins.append(_window(wid, label, w.get("utilization"), parse_ts(w.get("resets_at")),
                                mins, True, "Anthropic (live)", as_of, scope))
    for lim in data.get("limits") or []:
        if not isinstance(lim, dict) or lim.get("kind") != "weekly_scoped":
            continue
        sc = lim.get("scope") if isinstance(lim.get("scope"), dict) else {}
        m = sc.get("model") if isinstance(sc.get("model"), dict) else {}
        name = str(m.get("display_name") or m.get("id") or "")
        if not name or lim.get("percent") is None:
            continue
        wins.append(_window(f"weekly_scoped:{name.lower()}", f"Weekly ({name})",
                            lim.get("percent_precise", lim.get("percent")), parse_ts(lim.get("resets_at")),
                            10080, True, "Anthropic (live)", as_of, name))
    return wins, ""


def _claude_exact_windows(cfg: dict[str, Any] | None = None) -> list[dict[str, Any]]:
    """Exact utilisation: live from Anthropic when possible, else as last saved by
    Claude Code (or T3 Code), newest wins."""
    live, _err = _claude_live_windows(cfg or {})
    if live:
        return live
    best: list[dict[str, Any]] = []
    best_ts = -1.0
    cj = _read_json(_claude_json()) or {}
    cu = cj.get("cachedUsageUtilization") if isinstance(cj, dict) else None
    if isinstance(cu, dict) and isinstance(cu.get("utilization"), dict):
        u = cu["utilization"]
        as_of = parse_ts(cu.get("fetchedAtMs"))
        wins = []
        for lim in u.get("limits") or []:
            if not isinstance(lim, dict):
                continue
            kind = str(lim.get("kind") or "")
            scope = ""
            sc = lim.get("scope") or {}
            if isinstance(sc, dict) and isinstance(sc.get("model"), dict):
                scope = str(sc["model"].get("display_name") or sc["model"].get("id") or "")
            label = CLAUDE_LIMIT_LABELS.get(kind, kind.replace("_", " ").title())
            if scope:
                label = f"{label} ({scope})"
            used = lim.get("percent_precise", lim.get("percent"))
            mins = 300 if lim.get("group") == "session" else 10080 if lim.get("group") == "weekly" else None
            wins.append(_window(kind + (f":{scope.lower()}" if scope else ""), label, used,
                                parse_ts(lim.get("resets_at")), mins, True, "Claude Code", as_of, scope))
        if not wins:
            for wid, label, mins in (("five_hour", "5-hour", 300), ("seven_day", "Weekly", 10080),
                                     ("seven_day_opus", "Weekly (Opus)", 10080),
                                     ("seven_day_sonnet", "Weekly (Sonnet)", 10080)):
                w = u.get(wid)
                if isinstance(w, dict) and w.get("utilization") is not None:
                    scope = label[8:-1] if "(" in label else ""
                    wins.append(_window(wid, label, w.get("utilization_precise") or w.get("utilization"),
                                        parse_ts(w.get("resets_at")), mins, True, "Claude Code", as_of, scope))
        if wins and (as_of or 0) > best_ts:
            best, best_ts = wins, as_of or 0
    t3 = (_read_json(HOME / ".t3/caches/claudeAgent.json") or {}) if not _ACCT.get("dir") else {}
    ul = t3.get("usageLimits") if isinstance(t3, dict) else None
    if isinstance(ul, dict) and ul.get("windows"):
        as_of = parse_ts(ul.get("checkedAt"))
        wins = []
        for w in ul["windows"]:
            if not isinstance(w, dict):
                continue
            wid = str(w.get("id") or "")
            label = str(w.get("label") or wid)
            scope = "" if wid in ("five_hour", "seven_day") else label
            if label == "Session":
                label = "5-hour"
            elif scope:
                label = f"Weekly ({scope})"
            wins.append(_window(wid, label, w.get("usedPercent"), parse_ts(w.get("resetsAt")),
                                w.get("windowDurationMins"), True, "T3 Code", as_of, scope))
        # T3 may report a check time newer than the data it got (known T3 bug when the
        # usage endpoint is throttled), so it only wins when clearly newer.
        if wins and (as_of or 0) > best_ts + 120:
            best, best_ts = wins, as_of or 0
    return best


def collect_claude(cfg: dict[str, Any], idx: _Index, obuntu_rows: list[dict[str, Any]]) -> dict[str, Any]:
    p = _base("claude-sub", "Claude (Claude Code)", "subscription")
    root = _claude_dir() / "projects"
    installed = bool(_which("claude")) or (not _ACCT.get("dir") and (HOME / ".claude").is_dir())
    signed_in = (_claude_dir() / ".credentials.json").is_file() or (
        not _ACCT.get("dir") and bool(os.environ.get("ANTHROPIC_API_KEY")))
    p.update(installed=installed, signed_in=signed_in, available=installed and signed_in, signin_tool="claude")
    if installed:
        _signin_changed(_live_name("claude"), signed_in)
    plan, plan_src = _claude_plan(cfg)
    p["plan"] = plan
    rows: list[list[Any]] = []
    limit_events: list[list[Any]] = []
    for f in _recent_files(str(root / "**/*.jsonl")):
        r = idx.get(f, _parse_claude_jsonl)
        if r:
            rows.extend(r.get("rows") or [])
            limit_events.extend(r.get("limits") or [])
    rows.sort(key=lambda r: r[0])
    p["last_used"] = rows[-1][0] if rows else None
    t = now()
    mid = local_midnight()
    p["tokens"] = {"today": _sum_tokens(rows, mid), "week": _sum_tokens(rows, t - 7 * DAY)}
    p["models"] = _by_model(rows, mid)

    wins = _claude_exact_windows(cfg)
    if not any(w.get("source") == "Anthropic (live)" for w in wins):
        _live_err = _claude_live_windows(cfg)[1]
        if _live_err:
            p["notes"].append(f"live usage unavailable: {_live_err}; showing Claude Code's last saved figures")
    session_win = next((w for w in wins if w["id"] in ("session", "five_hour")), None)
    # Current 5-hour block: from the exact reset time when known, else ccusage-style blocks.
    if session_win and session_win.get("resets_at") and not session_win.get("note"):
        bstart = parse_ts(session_win["resets_at"]) - 5 * 3600
        bend = bstart + 5 * 3600
    else:
        bstart, bend, last = None, None, None
        for r in rows:
            if bstart is None or r[0] >= bend or (last is not None and r[0] - last >= 5 * 3600):
                bstart = r[0] - (r[0] % 3600)
                bend = bstart + 5 * 3600
            last = r[0]
        if bend is not None and bend <= t:
            bstart = bend = None
    p["tokens"]["block"] = _sum_tokens(rows, bstart, bend) if bstart else _sum_tokens([], 0)
    p["tokens"]["block"]["start"] = iso(bstart)
    p["tokens"]["block"]["end"] = iso(bend)

    if wins:
        p["windows"] = wins
        p["exact"] = True
        if session_win and session_win.get("age_secs") and session_win["age_secs"] > 600 and bstart:
            # Claude Code only refreshes the % when it runs. Project tokens used since then
            # at this block's own tokens-per-% rate, so routing is not fooled by a stale figure.
            since = parse_ts(session_win["as_of"]) or t
            newer = _sum_tokens(rows, max(since, bstart), bend)["total"]
            before = _sum_tokens(rows, bstart, since)["total"]
            used = session_win.get("used_pct") or 0.0
            if newer and before and used >= 3:
                now_used = min(100.0, used + newer * used / before)
                session_win["remaining_now_est"] = round(100.0 - now_used, 1)
                p["notes"].append(f"5-hour % is {fmt_duration(session_win['age_secs'])} old; with "
                                  f"{fmt_tokens(newer)} tokens since, about {100 - now_used:.0f}% left now (est.)")
            elif newer:
                p["notes"].append(f"5-hour % is {fmt_duration(session_win['age_secs'])} old; "
                                  f"{fmt_tokens(newer)} tokens used since")
    else:
        limit = int((cfg.get("claude") or {}).get("block_token_limit") or 0) or CLAUDE_BLOCK_ESTIMATES.get(plan)
        if limit and bstart:
            used = 100.0 * p["tokens"]["block"]["total"] / limit
            p["windows"].append(_window("five_hour", "5-hour (est.)", used, bend, 300, False,
                                        f"estimate: {fmt_tokens(limit)} tokens/5h for {plan}", t))
            p["notes"].append("no cached utilisation from Claude Code yet; % is a rough estimate "
                              "(set [claude] block_token_limit in ~/.config/obuntu/ai-usage.toml)")
        elif limit:
            p["windows"].append(_window("five_hour", "5-hour (est.)", 0.0, None, 300, False,
                                        "estimate: no active block", t))
    if plan_src:
        p["notes"].append(f"plan {plan} ({plan_src})")
    recent = [e for e in limit_events if e[0] > t - 5 * 3600]
    if recent:
        last = max(recent, key=lambda e: e[0])
        until = last[1] or (last[0] + 900)
        if until > t:
            p["rate_limited"] = {"until": iso(until), "reason": "Claude Code hit a usage limit",
                                 "resets_in": int(until - t)}
    _attach_obuntu(p, obuntu_rows)
    return _finish(p)


# ---------------------------------------------------------------------------
# Codex CLI
# ---------------------------------------------------------------------------

def _parse_codex_rollout(path: str) -> dict[str, Any]:
    rows: list[list[Any]] = []
    rl = None
    model = ""
    cutoff = now() - SCAN_DAYS * DAY
    for d in _json_lines(path):
        if not isinstance(d, dict):
            continue
        pl = d.get("payload") if isinstance(d.get("payload"), dict) else {}
        typ = d.get("type")
        if typ == "turn_context" and pl.get("model"):
            model = str(pl["model"])
            continue
        if typ == "session_meta" and pl.get("model"):
            model = str(pl["model"])
        if not (typ == "event_msg" and pl.get("type") == "token_count"):
            continue
        ts = parse_ts(d.get("timestamp"))
        if ts is None:
            continue
        info = pl.get("info") if isinstance(pl.get("info"), dict) else {}
        last = info.get("last_token_usage") if isinstance(info.get("last_token_usage"), dict) else None
        if last and ts >= cutoff:
            cached = int(last.get("cached_input_tokens") or 0)
            rows.append([ts, model, max(0, int(last.get("input_tokens") or 0) - cached),
                         int(last.get("output_tokens") or 0), cached, 0])
        lims = pl.get("rate_limits") or info.get("rate_limits")
        if isinstance(lims, dict) and (lims.get("primary") or lims.get("secondary")):
            rl = {"ts": ts, "limits": {k: lims.get(k) for k in ("primary", "secondary", "plan_type", "credits")}}
    return {"rows": rows, "rl": rl}


def _codex_windows(rl: dict[str, Any]) -> list[dict[str, Any]]:
    wins = []
    ts = rl["ts"]
    for key in ("primary", "secondary"):
        w = rl["limits"].get(key)
        if not isinstance(w, dict) or w.get("used_percent") is None:
            continue
        mins = w.get("window_minutes")
        reset = None
        if w.get("resets_at") is not None:
            reset = parse_ts(w["resets_at"])
        elif w.get("resets_in_seconds") is not None:
            reset = ts + float(w["resets_in_seconds"])
        label = {300: "5-hour", 10080: "Weekly"}.get(int(mins or 0), key.title())
        wins.append(_window(key, label, w.get("used_percent"), reset, mins, True, "Codex CLI", ts))
    return wins


CODEX_USAGE_URL = "https://chatgpt.com/backend-api/wham/usage"
CODEX_LIVE_TTL = 60.0
CODEX_LIVE_BACKOFF = 300.0


def _codex_live_fetch(token: str, account_id: str) -> dict[str, Any]:   # replaced in tests
    h = {"Authorization": f"Bearer {token}"}
    if account_id:
        h["ChatGPT-Account-Id"] = account_id
    return _http_json(CODEX_USAGE_URL, h)


def _codex_creds() -> tuple[tuple[str, str] | None, str]:
    root = _codex_root()
    auth = _read_json(root / "auth.json") or {}
    tok = auth.get("tokens") if isinstance(auth, dict) else None
    access = tok.get("access_token") if isinstance(tok, dict) else None
    if not access:
        return None, ""         # API-key sign-in or credentials kept in the system keyring
    exp = _jwt_exp(str(access))
    if exp and exp < now():
        return None, "Codex sign-in has expired; run Codex once (or codex login) to refresh it"
    return (str(access).strip(), str(tok.get("account_id") or "").strip()), ""


def _codex_live_parse(r: Any) -> dict[str, Any]:
    rl = r.get("rate_limit") if isinstance(r, dict) and isinstance(r.get("rate_limit"), dict) else {}
    out: dict[str, Any] = {}
    for key in ("primary", "secondary"):
        w = rl.get(f"{key}_window")
        if isinstance(w, dict) and w.get("used_percent") is not None:
            secs = w.get("limit_window_seconds")
            out[key] = {"used_percent": w.get("used_percent"), "resets_at": w.get("reset_at"),
                        "window_minutes": int(secs) // 60 if secs else None}
    if out and isinstance(r, dict):
        if r.get("plan_type"):
            out["plan_type"] = str(r["plan_type"])
        cr = r.get("credits")
        if isinstance(cr, dict) and cr.get("has_credits") is not None:
            out["credits"] = {"has_credits": bool(cr.get("has_credits"))}
    return out


def _codex_live_windows(cfg: dict[str, Any]) -> tuple[list[dict[str, Any]], dict[str, Any], str]:
    """Live 5-hour / weekly windows from ChatGPT (what Codex's /status and T3 Code show),
    using Codex's own ChatGPT sign-in in ~/.codex/auth.json, sent only to chatgpt.com.
    Off with [codex] live = false."""
    data, as_of, err = _live_usage(
        _live_name("codex"), cfg, ttl=CODEX_LIVE_TTL, backoff=CODEX_LIVE_BACKOFF, creds=_codex_creds,
        fetch=lambda c: _codex_live_parse(_codex_live_fetch(*c)), host="ChatGPT",
        refused="ChatGPT refused Codex's sign-in (run codex login to sign in again)")
    if not isinstance(data, dict):
        return [], {}, err
    wins = _codex_windows({"ts": as_of, "limits": data})
    for w in wins:
        w["source"] = "ChatGPT (live)"
    return wins, data, ""


def collect_codex(cfg: dict[str, Any], idx: _Index, obuntu_rows: list[dict[str, Any]]) -> dict[str, Any]:
    p = _base("codex-sub", "Codex (ChatGPT)", "subscription")
    root = _codex_root()
    installed = bool(_which("codex"))
    signed_in = (root / "auth.json").is_file() or (not _ACCT.get("dir") and bool(os.environ.get("OPENAI_API_KEY")))
    p.update(installed=installed, signed_in=signed_in, available=installed and signed_in, signin_tool="codex")
    if installed:
        _signin_changed(_live_name("codex"), signed_in)
    rows: list[list[Any]] = []
    newest_rl = None
    files = _recent_files(str(root / "sessions/**/rollout-*.jsonl")) + \
        _recent_files(str(root / "archived_sessions/**/rollout-*.jsonl"))
    for f in files:
        r = idx.get(f, _parse_codex_rollout)
        if not r:
            continue
        rows.extend(r.get("rows") or [])
        if r.get("rl") and (newest_rl is None or r["rl"]["ts"] > newest_rl["ts"]):
            newest_rl = r["rl"]
    rows.sort(key=lambda r: r[0])
    p["last_used"] = rows[-1][0] if rows else None
    t = now()
    p["tokens"] = {"today": _sum_tokens(rows, local_midnight()), "week": _sum_tokens(rows, t - 7 * DAY)}
    p["models"] = _by_model(rows, local_midnight())
    live, live_data, live_err = _codex_live_windows(cfg) if signed_in else ([], {}, "")
    if live:
        newest_rl = {"ts": 0, "limits": live_data}     # plan + credits below come from the live check
    if newest_rl:
        p["windows"] = live or _codex_windows(newest_rl)
        p["exact"] = bool(p["windows"])
        pt = newest_rl["limits"].get("plan_type")
        if pt:
            p["plan"] = str(pt)
        cr = newest_rl["limits"].get("credits")
        if isinstance(cr, dict) and cr.get("has_credits"):
            p["notes"].append("account has credits: work can continue past 100% (billed)")
    else:
        t3 = (_read_json(HOME / ".t3/caches/codex.json") or {}) if not _ACCT.get("dir") else {}
        ul = t3.get("usageLimits") if isinstance(t3, dict) else None
        if isinstance(ul, dict) and ul.get("windows"):
            as_of = parse_ts(ul.get("checkedAt"))
            for w in ul["windows"]:
                if isinstance(w, dict):
                    p["windows"].append(_window(str(w.get("id")), str(w.get("label") or w.get("id")),
                                                w.get("usedPercent"), parse_ts(w.get("resetsAt")),
                                                w.get("windowDurationMins"), True, "T3 Code", as_of))
            p["exact"] = bool(p["windows"])
        elif installed:
            p["notes"].append("no Codex session logs yet: limits appear after the first Codex run")
    if live_err:
        p["notes"].append(f"live usage unavailable: {live_err}; showing Codex's last saved figures")
    _attach_obuntu(p, obuntu_rows)
    return _finish(p)


# ---------------------------------------------------------------------------
# Gemini CLI
# ---------------------------------------------------------------------------

def _parse_gemini_chat(path: str) -> dict[str, Any]:
    rows: list[list[Any]] = []
    msgs: list[Any] = []
    if path.endswith(".jsonl"):
        msgs = list(_json_lines(path))
    else:
        d = _read_json(pathlib.Path(path))
        if isinstance(d, dict):
            msgs = d.get("messages") or []
        elif isinstance(d, list):
            msgs = d
    for m in msgs:
        if not isinstance(m, dict) or m.get("type") not in ("gemini", "model", "assistant"):
            continue
        ts = parse_ts(m.get("timestamp"))
        tok = m.get("tokens") if isinstance(m.get("tokens"), dict) else {}
        if ts is None:
            continue
        cached = int(tok.get("cached") or 0)
        rows.append([ts, str(m.get("model") or ""), max(0, int(tok.get("input") or 0) - cached),
                     int(tok.get("output") or 0) + int(tok.get("thoughts") or 0), cached, 0])
    return {"rows": rows}


def _pacific_midnight_next() -> float:
    try:
        from zoneinfo import ZoneInfo
        tz = ZoneInfo("America/Los_Angeles")
    except Exception:
        tz = _dt.timezone(_dt.timedelta(hours=-8))
    d = _dt.datetime.now(tz)
    nxt = (d + _dt.timedelta(days=1)).replace(hour=0, minute=0, second=0, microsecond=0)
    return nxt.timestamp()


GEMINI_CODE_ASSIST = "https://cloudcode-pa.googleapis.com/v1internal"
GEMINI_LIVE_TTL = 300.0         # daily quota: every 5 minutes is plenty
GEMINI_LIVE_BACKOFF = 600.0


def _gemini_live_fetch(token: str, project: str) -> dict[str, Any]:   # replaced in tests
    """Gemini CLI's own quota check (what /stats shows): find the Code Assist project the
    sign-in uses (unless GOOGLE_CLOUD_PROJECT names it), then ask for its quota buckets."""
    h = {"Authorization": f"Bearer {token}"}
    tier = ""
    if not project:
        meta = {"ideType": "IDE_UNSPECIFIED", "platform": "PLATFORM_UNSPECIFIED", "pluginType": "GEMINI"}
        r = _http_json(f"{GEMINI_CODE_ASSIST}:loadCodeAssist", h, {"metadata": meta})
        cp = r.get("cloudaicompanionProject") if isinstance(r, dict) else None
        project = str((cp.get("id") if isinstance(cp, dict) else cp) or "")
        ct = r.get("currentTier") if isinstance(r, dict) else None
        tier = str(ct.get("id") or "") if isinstance(ct, dict) else ""     # e.g. free-tier, g1-pro-tier
        if not project:
            raise ValueError("no Code Assist project")
    q = _http_json(f"{GEMINI_CODE_ASSIST}:retrieveUserQuota", h, {"project": project})
    if tier and isinstance(q, dict):
        q = dict(q, tier=tier)
    return q


def _gemini_creds() -> tuple[tuple[str, str] | None, str]:
    c = _read_json(_gemini_root() / "oauth_creds.json") or {}
    token = c.get("access_token") if isinstance(c, dict) else None
    if not token:
        return None, ""         # API key, Vertex, or credentials kept in the system keyring
    exp = float(c.get("expiry_date") or 0) / 1000
    if exp and exp < now():
        return None, "Gemini CLI's sign-in token has expired; run Gemini CLI once (or sign in again) to refresh it"
    project = os.environ.get("GOOGLE_CLOUD_PROJECT") or os.environ.get("GOOGLE_CLOUD_PROJECT_ID") or ""
    return (str(token).strip(), project), ""


def _gemini_live_parse(r: Any) -> dict[str, Any]:
    out = []
    for b in (r.get("buckets") if isinstance(r, dict) else None) or []:
        if not isinstance(b, dict) or b.get("remainingFraction") is None or not b.get("modelId"):
            continue
        try:
            frac = float(b["remainingFraction"])
        except (TypeError, ValueError):
            continue
        out.append({"model": str(b["modelId"]), "remaining": frac, "resets_at": b.get("resetTime"),
                    "type": str(b.get("tokenType") or "")})
    if out and isinstance(r, dict) and r.get("tier"):
        return {"buckets": out, "tier": str(r["tier"])[:40]}
    return {"buckets": out} if out else {}


def _gemini_live_windows(cfg: dict[str, Any]) -> tuple[list[dict[str, Any]], str]:
    """Live per-model daily quota from Google Code Assist (what Gemini CLI's /stats shows),
    using Gemini CLI's own Google sign-in in ~/.gemini/oauth_creds.json, sent only to
    cloudcode-pa.googleapis.com. Off with [gemini] live = false."""
    data, as_of, err = _live_usage(
        _live_name("gemini"), cfg, ttl=GEMINI_LIVE_TTL, backoff=GEMINI_LIVE_BACKOFF, creds=_gemini_creds,
        fetch=lambda c: _gemini_live_parse(_gemini_live_fetch(*c)), host="Google",
        refused="Google refused Gemini CLI's sign-in (run gemini to sign in again)")
    if not isinstance(data, dict):
        return [], err
    wins = []
    seen: set[str] = set()
    for b in data.get("buckets") or []:
        wid = f"daily:{b['model']}" + (f":{b['type'].lower()}" if b.get("type") and b["type"] != "REQUESTS" else "")
        if wid in seen:
            continue
        seen.add(wid)
        wins.append(_window(wid, f"Daily ({b['model']})", 100.0 * (1.0 - b["remaining"]),
                            parse_ts(b.get("resets_at")), 1440, True, "Google (live)", as_of, b["model"]))
    if wins:
        # Gemini CLI falls back to another model when one runs out, so the provider as a
        # whole has as much left as its best model.
        best = min(wins, key=lambda w: w["used_pct"])
        overall = _window("daily", "Daily (best model)", best["used_pct"], parse_ts(best["resets_at"]),
                          1440, True, "Google (live)", as_of)
        wins.insert(0, overall)
    return wins, ""


def collect_gemini(cfg: dict[str, Any], idx: _Index, obuntu_rows: list[dict[str, Any]]) -> dict[str, Any]:
    p = _base("gemini-sub", "Gemini (Gemini CLI)", "subscription")
    root = _gemini_root()
    settings = _read_json(root / "settings.json") or {}
    auth = ""
    try:
        auth = str(((settings.get("security") or {}).get("auth") or {}).get("selectedType")
                   or settings.get("selectedAuthType") or "")
    except AttributeError:
        pass
    accounts = _read_json(root / "google_accounts.json") or {}
    signed_in = bool(accounts.get("active") if isinstance(accounts, dict) else accounts) or \
        (root / "oauth_creds.json").is_file() or (not _ACCT.get("dir") and bool(os.environ.get("GEMINI_API_KEY")))
    installed = bool(_which("gemini"))
    p.update(installed=installed, signed_in=signed_in, available=installed and signed_in, signin_tool="gemini")
    if installed:
        _signin_changed(_live_name("gemini"), signed_in)
    rows: list[list[Any]] = []
    for f in _recent_files(str(root / "tmp/*/chats/*.json")) + _recent_files(str(root / "tmp/*/chats/*.jsonl")):
        r = idx.get(f, _parse_gemini_chat)
        if r:
            rows.extend(r.get("rows") or [])
    rows.sort(key=lambda r: r[0])
    p["last_used"] = rows[-1][0] if rows else None
    t = now()
    # Google's daily quota resets at midnight Pacific time.
    reset = _pacific_midnight_next()
    day_start = reset - DAY
    p["tokens"] = {"today": _sum_tokens(rows, local_midnight()), "week": _sum_tokens(rows, t - 7 * DAY),
                   "quota_day": _sum_tokens(rows, day_start)}
    p["models"] = _by_model(rows, local_midnight())
    obu_reqs = sum(1 for e in obuntu_rows if e.get("provider") == "gemini-sub" and float(e.get("ts", 0)) >= day_start)
    requests = max(p["tokens"]["quota_day"]["requests"], obu_reqs)
    limit_cfg = (cfg.get("gemini") or {}).get("daily_requests")
    limit = int(limit_cfg) if limit_cfg is not None else (GEMINI_FREE_DAILY_REQUESTS if auth in ("oauth-personal", "") else 0)
    p["plan"] = {"oauth-personal": "free (Google account)", "gemini-api-key": "API key",
                 "vertex-ai": "Vertex AI"}.get(auth, auth or None)
    live, live_err = _gemini_live_windows(cfg) if auth in ("oauth-personal", "") else ([], "")
    if live:
        p["windows"] = live
        p["exact"] = True
    elif limit:
        if live_err:
            p["notes"].append(f"live quota unavailable: {live_err}; showing an estimate")
        p["windows"].append(_window("daily", "Daily requests (est.)", 100.0 * requests / limit, reset, 1440, False,
                                    f"estimate: {requests}/{limit} model requests (Gemini CLI free tier)", t))
        p["notes"].append("daily % is an estimate: it counts model requests against the published free "
                          "limit (one prompt can make several requests); Google's live quota is shown once "
                          "Gemini CLI is signed in with a Google account")
    _attach_obuntu(p, obuntu_rows)
    return _finish(p)


# ---------------------------------------------------------------------------
# Sign-in detection shared by every CLI (fresh, cheap, never cached stale)
# ---------------------------------------------------------------------------
# File checks are a stat() each. CLIs whose sign-in lives in the keyring are asked
# with their own status command (no network for agy), cached SIGNIN_TTL seconds and
# re-asked at once when any of their watched files changes, so a sign-in shows up
# within one Usage-tab refresh.

SIGNIN_TTL = 10.0
SIGNIN_STATE = CACHE_DIR / "ai-usage-signin.json"
USER_BIN_DIRS = (".local/bin", ".grok/bin", ".cursor/bin", ".opencode/bin", ".cargo/bin",
                 ".npm-global/bin", ".bun/bin")


def _which(*names: str) -> str:
    for n in names:
        if not n:
            continue
        hit = shutil.which(n)
        if hit:
            return hit
        for d in USER_BIN_DIRS:
            f = HOME / d / n
            if f.is_file() and os.access(f, os.X_OK):
                return str(f)
    return ""


def _mtimes(paths: tuple[pathlib.Path, ...]) -> list[float]:
    out = []
    for p in paths:
        try:
            out.append(p.stat().st_mtime)
        except OSError:
            out.append(0.0)
    return out


def _nonempty(path: pathlib.Path) -> bool:
    try:
        return path.is_file() and path.stat().st_size > 2
    except OSError:
        return False


def _cmd_signed_in(name: str, argv: list[str], watch: tuple[pathlib.Path, ...],
                   ok: Callable[[int, str], bool], env: dict[str, str] | None = None) -> bool:
    """A CLI's own sign-in status command, cached SIGNIN_TTL s (and while none of
    `watch` changed). Only the yes/no answer is kept; the output is never stored."""
    cache = CACHE_DIR / f".{name}-signin.json"
    fp = _mtimes(watch)
    c = _read_json(cache) or {}
    if isinstance(c, dict) and c.get("fp") == fp and now() - float(c.get("at") or 0) < SIGNIN_TTL:
        return bool(c.get("signed_in"))
    try:
        r = subprocess.run(argv, capture_output=True, text=True, timeout=6, stdin=subprocess.DEVNULL, env=env)
        res = ok(r.returncode, (r.stdout or "") + (r.stderr or ""))
    except Exception:
        res = False
    try:
        _write_json_atomic(cache, {"at": now(), "fp": fp, "signed_in": res})
    except OSError:
        pass
    return res


def _signin_changed(name: str, signed_in: bool) -> bool:
    """Remember each provider's sign-in. On a change (signed in, out, or back in) drop
    that provider's live cache: its error back-off and any figures from the old sign-in,
    so the new account's usage is fetched at once. Returns True on a change."""
    st = _read_json(SIGNIN_STATE) or {}
    st = st if isinstance(st, dict) else {}
    if name in st and bool(st[name]) == bool(signed_in):
        return False
    first = name not in st
    st[name] = bool(signed_in)
    try:
        _write_json_atomic(SIGNIN_STATE, st)
    except OSError:
        pass
    if first and not signed_in:
        return False
    (CACHE_DIR / f"{name}-live-usage.json").unlink(missing_ok=True)
    return True


def _keyring_mtimes() -> list[float]:
    return _mtimes((HOME / ".local/share/keyrings/login.keyring",
                    HOME / ".local/share/keyrings/Default_Keyring.keyring"))


# ---------------------------------------------------------------------------
# Google Antigravity (agy)
# ---------------------------------------------------------------------------
# `agy usage --json` is Antigravity's own quota report (what its /usage shows): per
# model group a 5-hour and a weekly bucket with remaining_fraction and reset_time,
# fetched by agy itself from Google (cloudcode-pa) with its own sign-in. Obuntu never
# touches the token: it runs agy and keeps only the parsed figures. No prompt is sent.

ANTIGRAVITY_LIVE_TTL = 120.0
ANTIGRAVITY_LIVE_BACKOFF = 300.0


def _agy_watch() -> tuple[pathlib.Path, ...]:
    h = _agy_home()
    return (HOME / ".local/share/keyrings/login.keyring", h / ".config/antigravity/plugin-secrets.json",
            h / ".gemini/antigravity-cli/jetski_state.pbtxt", h / ".gemini/antigravity-unified-session")


def _antigravity_signed_in(agy: str) -> bool:
    return bool(agy) and _cmd_signed_in(_live_name("antigravity"), [agy, "login", "--status"], _agy_watch(),
                                        lambda rc, out: rc == 0, _acct_env())


def _antigravity_live_fetch(agy: str) -> Any:   # replaced in tests
    r = subprocess.run([agy, "usage", "--json"], capture_output=True, text=True, timeout=25,
                       stdin=subprocess.DEVNULL, cwd=str(_agy_home()), env=_acct_env())
    if r.returncode != 0:
        raise RuntimeError(f"agy usage exited {r.returncode}")
    return json.loads(r.stdout)


def _group_short(name: str) -> str:
    s = re.sub(r"\s+models?$", "", str(name or "").strip(), flags=re.I)
    return re.sub(r"\s+and\s+", "/", s) or "Models"


def _antigravity_live_parse(r: Any) -> dict[str, Any]:
    """Keep only group names and bucket figures (no descriptions, ids or account data)."""
    data = ((r.get("command") or {}).get("data") or {}) if isinstance(r, dict) else {}
    groups = []
    for g in data.get("groups") or []:
        if not isinstance(g, dict):
            continue
        buckets = []
        for b in g.get("buckets") or []:
            if not isinstance(b, dict):
                continue
            win = str(b.get("window") or "").lower()
            mins = 300 if win in ("5h", "five_hour", "5-hour") else 10080 if win in ("weekly", "week", "7d") else \
                1440 if win in ("daily", "day", "24h") else None
            frac = b.get("remaining_fraction")
            if b.get("disabled") or frac is None:
                buckets.append({"window": win, "mins": mins, "disabled": True})
                continue
            try:
                frac = max(0.0, min(1.0, float(frac)))
            except (TypeError, ValueError):
                continue
            buckets.append({"window": win, "mins": mins, "remaining": frac, "resets_at": b.get("reset_time")})
        if buckets:
            groups.append({"name": _group_short(g.get("name")), "buckets": buckets})
    return {"groups": groups} if groups else {}


def _antigravity_live_windows(cfg: dict[str, Any], agy: str) -> tuple[list[dict[str, Any]], str]:
    """Per-group 5-hour / weekly quota from Antigravity itself. The group with the most
    left is unscoped (Antigravity can switch to it); the others are scoped to their
    group. Off with [antigravity] live = false."""
    data, as_of, err = _live_usage(
        _live_name("antigravity"), cfg, ttl=ANTIGRAVITY_LIVE_TTL, backoff=ANTIGRAVITY_LIVE_BACKOFF,
        creds=lambda: ((agy, "") if agy else (None, "")),
        fetch=lambda a: _antigravity_live_parse(_antigravity_live_fetch(a)), host="Google",
        refused="Google refused Antigravity's sign-in (sign in to Antigravity again)")
    if not isinstance(data, dict) or not data.get("groups"):
        return [], err
    per_group = []
    for g in data["groups"]:
        wins = []
        for b in g["buckets"]:
            if b.get("disabled"):
                continue
            label = {300: "5-hour", 10080: "Weekly", 1440: "Daily"}.get(b.get("mins") or 0, b["window"] or "Limit")
            wins.append(_window(f"{g['name'].lower()}:{b['window']}", f"{label} ({g['name']})",
                                100.0 * (1.0 - b["remaining"]), parse_ts(b.get("resets_at")), b.get("mins"),
                                True, "Antigravity (live)", as_of, g["name"]))
        if wins:
            per_group.append(wins)
    if not per_group:
        return [], err
    best = max(per_group, key=lambda ws: min(w["remaining_pct"] for w in ws))
    for w in best:
        w.pop("scope", None)
    return [w for ws in [best] + [x for x in per_group if x is not best] for w in ws], err


def collect_antigravity(cfg: dict[str, Any], idx: _Index, obuntu_rows: list[dict[str, Any]]) -> dict[str, Any]:
    p = _base("antigravity-sub", "Google Antigravity (agy)", "subscription")
    agy = _which("agy")
    signed_in = _antigravity_signed_in(agy) if agy else False
    p.update(installed=bool(agy), signed_in=signed_in, available=bool(agy) and signed_in, signin_tool="antigravity")
    if agy:
        _signin_changed(_live_name("antigravity"), signed_in)
    if signed_in:
        live, err = _antigravity_live_windows(cfg, agy)
        if live:
            p["windows"] = live
            p["exact"] = True
            if err:
                p["notes"].append(f"live usage unavailable: {err}; showing the last figures")
            scoped = [w for w in live if w.get("scope") and (w.get("remaining_pct") or 0) <= 0]
            for w in scoped:
                p["notes"].append(f"{w['scope']} models: {w['label'].split(' (')[0].lower()} limit used up; "
                                  f"resets in {fmt_duration(w.get('resets_in'))}")
        elif (cfg.get("antigravity") or {}).get("live") is False:
            p["notes"].append("live quota check is off ([antigravity] live = false)")
        else:
            p["notes"].append("no live quota from Antigravity" + (f": {err}" if err else ""))
    _attach_obuntu(p, obuntu_rows)
    return _finish(p)


# ---------------------------------------------------------------------------
# GitHub Copilot
# ---------------------------------------------------------------------------
# Copilot's own entitlement endpoint (what VS Code's Copilot menu and `copilot`'s
# /usage show): monthly premium requests and chat/completions quotas. Uses the GitHub
# sign-in the Copilot / gh CLI saved in a file, sent only to api.github.com.
# Experimental: not tested against a real account yet. Off with [copilot] live = false.

COPILOT_USAGE_URL = "https://api.github.com/copilot_internal/user"
COPILOT_LIVE_TTL = 300.0
COPILOT_LIVE_BACKOFF = 600.0


def _copilot_auth_files() -> tuple[pathlib.Path, ...]:
    cfgd = pathlib.Path(os.environ.get("XDG_CONFIG_HOME", HOME / ".config"))
    return (HOME / ".copilot/config.json", cfgd / "github-copilot/apps.json",
            cfgd / "github-copilot/hosts.json", cfgd / "gh/hosts.yml")


def _copilot_creds() -> tuple[str | None, str]:
    cfgd = pathlib.Path(os.environ.get("XDG_CONFIG_HOME", HOME / ".config"))
    for f in (cfgd / "github-copilot/apps.json", cfgd / "github-copilot/hosts.json"):
        d = _read_json(f)
        if isinstance(d, dict):
            for k, v in d.items():
                if "github.com" in str(k) and isinstance(v, dict) and v.get("oauth_token"):
                    return str(v["oauth_token"]).strip(), ""
    try:
        txt = (cfgd / "gh/hosts.yml").read_text()
        m = re.search(r"^github\.com:\s*\n((?:[ \t]+.*\n?)*)", txt, re.M)
        tok = re.search(r"^\s+oauth_token:\s*(\S+)", m.group(1), re.M) if m else None
        if tok:
            return tok.group(1).strip().strip("'\""), ""
    except OSError:
        pass
    return None, ""     # token kept in the system keyring: no live check


def _copilot_live_fetch(token: str) -> Any:   # replaced in tests
    return _http_json(COPILOT_USAGE_URL, {"Authorization": f"token {token}",
                                          "X-GitHub-Api-Version": "2025-04-01"})


def _copilot_live_parse(r: Any) -> dict[str, Any]:
    if not isinstance(r, dict):
        return {}
    out: dict[str, Any] = {"quotas": []}
    qs = r.get("quota_snapshots") if isinstance(r.get("quota_snapshots"), dict) else {}
    for key, q in qs.items():
        if not isinstance(q, dict) or q.get("unlimited") or q.get("percent_remaining") is None:
            continue
        try:
            out["quotas"].append({"id": str(key), "remaining_pct": float(q["percent_remaining"])})
        except (TypeError, ValueError):
            continue
    if r.get("quota_reset_date"):
        out["resets_at"] = str(r["quota_reset_date"])
    if r.get("copilot_plan"):
        out["plan"] = str(r["copilot_plan"])
    return out if (out["quotas"] or out.get("plan")) else {}


def collect_copilot(cfg: dict[str, Any], idx: _Index, obuntu_rows: list[dict[str, Any]]) -> dict[str, Any]:
    p = _base("copilot-sub", "GitHub Copilot", "subscription")
    exe = _which("copilot")
    installed = bool(exe) or (bool(_which("gh")) and (HOME / ".local/share/gh/extensions/gh-copilot").exists())
    signed_in = any(_nonempty(f) for f in _copilot_auth_files()) or bool(
        os.environ.get("COPILOT_GITHUB_TOKEN") or os.environ.get("GH_TOKEN"))
    p.update(installed=installed, signed_in=signed_in, available=installed and signed_in, signin_tool="copilot")
    if installed:
        _signin_changed("copilot", signed_in)
    if installed and signed_in:
        data, as_of, err = _live_usage(
            "copilot", cfg, ttl=COPILOT_LIVE_TTL, backoff=COPILOT_LIVE_BACKOFF, creds=_copilot_creds,
            fetch=lambda tok: _copilot_live_parse(_copilot_live_fetch(tok)), host="GitHub",
            refused="GitHub refused the Copilot sign-in (sign in to Copilot again)")
        if isinstance(data, dict) and data:
            p["plan"] = data.get("plan")
            reset = parse_ts(data.get("resets_at"))
            names = {"premium_interactions": "Premium requests", "chat": "Chat", "completions": "Completions"}
            for q in data.get("quotas") or []:
                p["windows"].append(_window(q["id"], f"{names.get(q['id'], q['id'].replace('_', ' ').title())} (month)",
                                            100.0 - q["remaining_pct"], reset, None, True, "GitHub (live)", as_of))
            p["exact"] = bool(p["windows"])
            if not p["windows"]:
                p["notes"].append("unlimited on this plan")
        else:
            p["notes"].append("no live quota from GitHub" + (f": {err}" if err else
                              " (sign-in kept in the keyring)" if (cfg.get("copilot") or {}).get("live") is not False
                              else " (live check off)"))
    _attach_obuntu(p, obuntu_rows)
    return _finish(p)


# ---------------------------------------------------------------------------
# Cursor, Grok, Kiro, OpenCode, Pi: sign-in status, plan if known, local token counts
# ---------------------------------------------------------------------------
# Grok uses `grok usage --json` when its background service exposes plan limits, plus
# local session token totals under ~/.grok/sessions. Cursor reads local run token totals
# and rate-limit events from ~/.cursor/projects/*/sdk-agent-store/*/*.db (and cached
# T3 Code windows in ~/.t3/caches/cursor.json when present). When no live quota endpoint
# is available, every CLI reports installed / signed-in status, local + Obuntu token
# logs, active rate-limit windows, and "no live quota from <provider>".

_KNOWN_PLAN_RE = re.compile(
    r"^(?:free|hobby|pro|ultra|business|team|teams|enterprise|edu|plus|max|supergrok|premium|standard)"
    r"(?:[-_ +]?(?:plus|heavy|tier|\d+x))?$"
)
_AUTH_TOKEN_KEYS = ("accessToken", "access_token", "refreshToken", "refresh_token",
                    "apiKey", "api_key", "idToken", "id_token", "oauth_token", "token", "sessionToken")
_PLAN_KEYS = ("plan", "plan_type", "planType", "membershipType", "membership_type",
              "subscriptionType", "subscription_type", "subscription_tier", "subscriptionTier", "tier")


def _clean_plan(val: Any) -> str | None:
    """Allow-listed subscription plan slug only (never emails, account IDs, or names)."""
    if not isinstance(val, str):
        return None
    s = " ".join(val.strip().lower().split())
    return s if _KNOWN_PLAN_RE.fullmatch(s) else None


def _extract_plan_from_dict(d: Any) -> str | None:
    if not isinstance(d, dict):
        return None
    for k in _PLAN_KEYS:
        p = _clean_plan(d.get(k))
        if p:
            return p
    for sub in ("subscription", "account", "auth", "billing", "usage"):
        if isinstance(d.get(sub), dict):
            for k in _PLAN_KEYS:
                p = _clean_plan(d[sub].get(k))
                if p:
                    return p
    return None


def _json_auth_info(path: pathlib.Path, *, strict_keys: bool = False) -> tuple[bool, str | None]:
    """Check whether a JSON credential/config file carries an active sign-in (and optional safe plan).
    Never returns or logs tokens, emails, account IDs, or names."""
    if not _nonempty(path):
        return False, None
    d = _read_json(path)
    if d is None:
        return (False if strict_keys else True), None
    if not isinstance(d, dict):
        return (False if strict_keys else bool(d)), None
    plan = _extract_plan_from_dict(d)
    for k in _AUTH_TOKEN_KEYS:
        v = d.get(k)
        if isinstance(v, str) and v.strip():
            return True, plan
        if isinstance(v, dict) and any(isinstance(x, str) and x.strip() for x in v.values()):
            return True, plan
    for sub in ("auth", "tokens", "credentials", "session", "oauth"):
        sd = d.get(sub)
        if isinstance(sd, dict):
            for k in _AUTH_TOKEN_KEYS:
                v = sd.get(k)
                if isinstance(v, str) and v.strip():
                    return True, plan
    if strict_keys:
        return False, plan
    # Generic auth.json: any truthy credential value counts, empty {} or blank strings do not.
    has_val = any(
        (bool(v.strip()) if isinstance(v, str) else bool(v))
        for k, v in d.items()
        if k not in ("version", "schemaVersion", "schema_version", "updatedAt", "updated_at")
    )
    return has_val, plan


def _status_signed_in(rc: int, out: str) -> bool:
    """Parse JSON or plain-text CLI auth status (`cursor-agent status`, `grok whoami --format json`).
    Only returns a bool; raw output is never stored."""
    s = (out or "").strip()
    if s.startswith("{"):
        try:
            d = json.loads(s)
        except ValueError:
            d = None
        if isinstance(d, dict):
            for k in ("isAuthenticated", "loggedIn", "authenticated", "signedIn"):
                if isinstance(d.get(k), bool):
                    return d[k]
            st = str(d.get("status") or "").strip().lower()
            if st in ("authenticated", "logged_in", "signed_in", "active"):
                return True
            if st in ("unauthenticated", "logged_out", "signed_out", "none", "expired"):
                return False
    low = s.lower()
    if any(bad in low for bad in ("not logged in", "not signed in", "unauthenticated", "logged out", "sign in to")):
        return False
    return rc == 0 and any(ok in low for ok in ("logged in", "signed in", "authenticated"))


def _t3_cache_windows(cache_file: str, *, overall_ids: tuple[str, ...] = ()) -> list[dict[str, Any]]:
    """Read cached usageLimits windows from ~/.t3/caches/<driver>.json (never reads auth/email fields)."""
    if _ACCT.get("dir"):
        return []
    t3 = _read_json(HOME / ".t3/caches" / cache_file)
    ul = t3.get("usageLimits") if isinstance(t3, dict) else None
    raw_wins = ul.get("windows") if isinstance(ul, dict) else None
    if not isinstance(raw_wins, list) or not raw_wins:
        return []
    as_of = parse_ts(ul.get("checkedAt"))
    has_overall = bool(overall_ids) and any(
        isinstance(w, dict) and str(w.get("id") or "").lower() in overall_ids
        and w.get("usedPercent") is not None
        for w in raw_wins
    )
    overall: list[dict[str, Any]] = []
    scoped: list[dict[str, Any]] = []
    for w in raw_wins:
        if not isinstance(w, dict) or w.get("usedPercent") is None:
            continue
        wid = str(w.get("id") or "limit")[:48]
        raw_label = str(w.get("label") or wid).strip()[:48]
        label = wid if "@" in raw_label else (raw_label or wid)
        mins = w.get("windowDurationMins")
        mins_i = int(mins) if isinstance(mins, (int, float)) and mins > 0 else None
        is_overall = str(wid).lower() in overall_ids
        scope = "" if (not has_overall or is_overall) else label
        win = _window(wid, label, w.get("usedPercent"), parse_ts(w.get("resetsAt")),
                      mins_i, True, "T3 Code", as_of, scope)
        (overall if is_overall else scoped).append(win)
    return overall + scoped


def _split_cached_input(raw_in: int, raw_out: int, cache_read: int, cache_write: int, total: int = 0) -> int:
    """Return uncached input tokens when raw_in includes cache_read (Cursor/Codex/Grok convention)."""
    if cache_read > 0 and raw_in >= cache_read + cache_write:
        if not total or raw_in + raw_out == total:
            return max(0, raw_in - cache_read - cache_write)
    return max(0, raw_in)


def _merge_local_and_obuntu_tokens(p: dict[str, Any], cli_rows: list[list[Any]],
                                   obuntu_rows: list[dict[str, Any]]) -> str:
    """Populate p['tokens'] and p['models'] from local CLI logs and/or Obuntu's own call log.
    Returns 'cli' when local CLI token logs exist, 'obuntu' when only Obuntu's log has calls, else ''."""
    t = now()
    mid = local_midnight()
    obu_rows = [
        [float(e.get("ts", 0)), str(e.get("model") or ""), int(e.get("in") or 0), int(e.get("out") or 0), 0, 0]
        for e in obuntu_rows
        if e.get("provider") == p["id"] and (e.get("in") or e.get("out") or e.get("ok", True))
    ]
    if cli_rows:
        today = _sum_tokens(cli_rows, mid)
        week = _sum_tokens(cli_rows, t - 7 * DAY)
        models = _by_model(cli_rows, mid)
        if obu_rows:
            obu_today = _sum_tokens(obu_rows, mid)
            obu_week = _sum_tokens(obu_rows, t - 7 * DAY)
            for dst, src in ((today, obu_today), (week, obu_week)):
                for k in ("in", "out", "cache_read", "cache_write", "requests"):
                    dst[k] = max(dst[k], src[k])
                dst["total"] = dst["in"] + dst["out"] + dst["cache_write"]
            for m, cnt in _by_model(obu_rows, mid).items():
                models[m] = max(models.get(m, 0), cnt)
            models = dict(sorted(models.items(), key=lambda kv: -kv[1]))
        p["tokens"] = {"today": today, "week": week}
        p["models"] = models
        return "cli"
    if obu_rows:
        p["tokens"] = {"today": _sum_tokens(obu_rows, mid), "week": _sum_tokens(obu_rows, t - 7 * DAY)}
        p["models"] = _by_model(obu_rows, mid)
        return "obuntu"
    return ""


def _cursor_root() -> pathlib.Path:
    d = _acct_dir("cursor")
    if d:
        return d / ".cursor" if (d / ".cursor").is_dir() else d
    return pathlib.Path(os.environ.get("CURSOR_HOME") or HOME / ".cursor")


def _cursor_auth_files() -> tuple[pathlib.Path, ...]:
    d = _acct_dir("cursor")
    if d:
        cands = [d / "auth.json", d / ".cursor/auth.json", d / ".config/cursor/auth.json"]
    else:
        cfgd = pathlib.Path(os.environ.get("XDG_CONFIG_HOME") or HOME / ".config")
        datad = pathlib.Path(os.environ.get("XDG_DATA_HOME") or HOME / ".local/share")
        cands = [
            HOME / ".config/cursor/auth.json",
            cfgd / "cursor/auth.json",
            _cursor_root() / "auth.json",
            HOME / ".local/share/cursor-agent/auth.json",
            datad / "cursor-agent/auth.json",
        ]
    out: list[pathlib.Path] = []
    for p in cands:
        if p not in out:
            out.append(p)
    return tuple(out)


def _cursor_cli_configs() -> tuple[pathlib.Path, ...]:
    d = _acct_dir("cursor")
    if d:
        return (d / "cli-config.json", d / ".config/cursor/cli-config.json")
    cfgd = pathlib.Path(os.environ.get("XDG_CONFIG_HOME") or HOME / ".config")
    out = [HOME / ".config/cursor/cli-config.json"]
    if cfgd / "cursor/cli-config.json" not in out:
        out.append(cfgd / "cursor/cli-config.json")
    return tuple(out)


def _cursor_exe() -> str:
    exe = _which("cursor-agent")
    if exe:
        return exe
    for base in (HOME / ".local/share/cursor-agent",
                 pathlib.Path(os.environ.get("XDG_DATA_HOME") or HOME / ".local/share") / "cursor-agent"):
        cand = base / "cursor-agent"
        if cand.is_file() and os.access(cand, os.X_OK):
            return str(cand)
        for v in sorted(base.glob("versions/*/cursor-agent"), reverse=True):
            if v.is_file() and os.access(v, os.X_OK):
                return str(v)
    # Fallback binary `agent`: skip if it is Grok Build's ~/.grok/bin/agent symlink.
    agent = _which("agent")
    if agent:
        try:
            rp = os.path.realpath(agent)
        except OSError:
            rp = agent
        if "/.grok/" not in rp.replace("\\", "/") and not rp.endswith(("/grok", "/gork")):
            return agent
    return ""


def _parse_cursor_store_db(path: str) -> dict[str, Any]:
    """Read token counts and usage-limit errors from Cursor's sdk-agent-store SQLite `runs` table.
    Read-only URI; prompts, results, workspace paths and error prose are never stored."""
    rows: dict[str, list[Any]] = {}
    limits: list[list[Any]] = []
    cutoff = now() - SCAN_DAYS * DAY
    if not os.path.isfile(path) or os.path.islink(path):
        return {"rows": [], "limits": []}
    uri = f"file:{urllib.parse.quote(os.path.abspath(path), safe='/')}?mode=ro"
    con = None
    try:
        con = sqlite3.connect(uri, uri=True, timeout=1.0)
        tbl = con.execute("SELECT 1 FROM sqlite_master WHERE type='table' AND name='runs'").fetchone()
        if not tbl:
            return {"rows": [], "limits": []}
        cols = {str(r[1]) for r in con.execute("PRAGMA table_info(runs)").fetchall()}
        want = [c for c in ("run_id", "model", "status", "error_code", "usage_json",
                            "created_at", "updated_at", "started_at", "finished_at") if c in cols]
        if "usage_json" not in cols and "error_code" not in cols:
            return {"rows": [], "limits": []}
        q = "SELECT " + ", ".join(want) + " FROM runs"
        for rec in con.execute(q):
            row = dict(zip(want, rec))
            ts = (parse_ts(row.get("finished_at")) or parse_ts(row.get("updated_at"))
                  or parse_ts(row.get("started_at")) or parse_ts(row.get("created_at")))
            if ts is None or ts < cutoff:
                continue
            err = row.get("error_code")
            if isinstance(err, str) and err and classify_error(err) in ("rate_limit", "quota"):
                limits.append([ts, parse_retry_after(err, base_ts=ts)])
            uj = row.get("usage_json")
            if not isinstance(uj, str) or not uj.strip():
                continue
            try:
                u = json.loads(uj)
            except ValueError:
                continue
            if not isinstance(u, dict):
                continue
            raw_in = int(u.get("inputTokens") or u.get("input_tokens") or u.get("prompt_tokens") or 0)
            raw_out = int(u.get("outputTokens") or u.get("output_tokens") or u.get("completion_tokens") or 0)
            cr = int(u.get("cacheReadTokens") or u.get("cache_read_input_tokens") or u.get("cached_input_tokens") or 0)
            cw = int(u.get("cacheWriteTokens") or u.get("cache_creation_input_tokens") or 0)
            tot = int(u.get("totalTokens") or u.get("total_tokens") or 0)
            if not (raw_in or raw_out or cr or cw):
                continue
            in_tok = _split_cached_input(raw_in, raw_out, cr, cw, tot)
            key = str(row.get("run_id") or f"{ts}:{len(rows)}")
            rows[key] = [ts, str(row.get("model") or ""), in_tok, raw_out, cr, cw]
    except sqlite3.Error:
        return {"rows": [], "limits": []}
    finally:
        if con is not None:
            try:
                con.close()
            except sqlite3.Error:
                pass
    return {"rows": list(rows.values()), "limits": limits}


def _parse_cursor_meta(path: str) -> dict[str, Any]:
    """Optional token counts and activity timestamp from ~/.cursor/chats/*/*/meta.json."""
    d = _read_json(pathlib.Path(path))
    if not isinstance(d, dict):
        return {"rows": [], "last_ts": None}
    ts = (parse_ts(d.get("updatedAtMs")) or parse_ts(d.get("lastUpdatedAt"))
          or parse_ts(d.get("updated_at_ms")) or parse_ts(d.get("createdAt")))
    u = d.get("usage") if isinstance(d.get("usage"), dict) else (
        d.get("tokens") if isinstance(d.get("tokens"), dict) else None)
    rows: list[list[Any]] = []
    if isinstance(u, dict) and ts is not None:
        raw_in = int(u.get("inputTokens") or u.get("input_tokens") or u.get("input") or 0)
        raw_out = int(u.get("outputTokens") or u.get("output_tokens") or u.get("output") or 0)
        cr = int(u.get("cacheReadTokens") or u.get("cache_read_input_tokens") or u.get("cached") or 0)
        cw = int(u.get("cacheWriteTokens") or u.get("cache_creation_input_tokens") or 0)
        tot = int(u.get("totalTokens") or u.get("total_tokens") or 0)
        if raw_in or raw_out or cr or cw:
            rows.append([ts, str(d.get("model") or ""), _split_cached_input(raw_in, raw_out, cr, cw, tot),
                         raw_out, cr, cw])
    return {"rows": rows, "last_ts": ts}


def collect_cursor(cfg: dict[str, Any], idx: _Index, obuntu_rows: list[dict[str, Any]]) -> dict[str, Any]:
    p = _base("cursor-sub", "Cursor (cursor-agent)", "subscription")
    exe = _cursor_exe()
    auth_files = _cursor_auth_files()
    cli_cfgs = _cursor_cli_configs()
    signed_in = False
    plan: str | None = None
    for f in auth_files:
        ok, pl = _json_auth_info(f)
        plan = plan or pl
        if ok:
            signed_in = True
    for f in cli_cfgs:
        ok, pl = _json_auth_info(f, strict_keys=True)
        plan = plan or pl
        if ok:
            signed_in = True
    if not signed_in and not _ACCT.get("dir") and os.environ.get("CURSOR_API_KEY"):
        signed_in = True
    if exe and not signed_in:
        watch = auth_files + cli_cfgs + (HOME / ".config/cursor",
                                         HOME / ".local/share/keyrings/login.keyring",
                                         HOME / ".local/share/keyrings/Default_Keyring.keyring")
        signed_in = _cmd_signed_in(_live_name("cursor"), [exe, "status"], watch, _status_signed_in, _acct_env())
    p.update(installed=bool(exe), signed_in=signed_in, available=bool(exe) and signed_in, signin_tool="cursor")
    if plan:
        p["plan"] = plan
    if exe:
        _signin_changed(_live_name("cursor"), signed_in)

    root = _cursor_root()
    rows: list[list[Any]] = []
    limit_events: list[list[Any]] = []
    activity_ts: list[float] = []
    for f in _recent_files(str(root / "projects/*/sdk-agent-store/*/*.db")):
        r = idx.get(f, _parse_cursor_store_db)
        if r:
            rows.extend(r.get("rows") or [])
            limit_events.extend(r.get("limits") or [])
    for f in _recent_files(str(root / "chats/*/*/meta.json")):
        r = idx.get(f, _parse_cursor_meta)
        if r:
            rows.extend(r.get("rows") or [])
            if r.get("last_ts"):
                activity_ts.append(float(r["last_ts"]))
    for f in _recent_files(str(root / "projects/*/agent-transcripts/*/*.jsonl")):
        try:
            activity_ts.append(os.path.getmtime(f))
        except OSError:
            pass
    rows.sort(key=lambda r: r[0])
    if rows:
        activity_ts.append(rows[-1][0])
    p["last_used"] = max(activity_ts) if activity_ts else None
    tok_src = _merge_local_and_obuntu_tokens(p, rows, obuntu_rows)

    t = now()
    if signed_in:
        wins = _t3_cache_windows("cursor.json", overall_ids=("totalpercentused", "total", "overall", "plan"))
        if wins:
            p["windows"] = wins
            p["exact"] = True
        recent_lim = [e for e in limit_events if e[0] > t - 7 * DAY]
        if recent_lim:
            last_lim = max(recent_lim, key=lambda e: e[0])
            latest_ok = rows[-1][0] if rows else 0.0
            until = last_lim[1] or (last_lim[0] + 900)
            if last_lim[0] >= latest_ok and until > t:
                p["rate_limited"] = {"until": iso(until), "reason": "Cursor hit a usage limit",
                                     "resets_in": int(until - t)}
    if exe and signed_in and not p["windows"]:
        p["notes"].append("no live quota from Cursor: signed in; "
                          + ("token counts from Cursor's own logs" if tok_src == "cli" else
                             "only calls made through Obuntu are counted"))
    _attach_obuntu(p, obuntu_rows)
    return _finish(p)


def _grok_root() -> pathlib.Path:
    d = _acct_dir("grok")
    if d:
        return d / ".grok" if (d / ".grok").is_dir() else d
    return pathlib.Path(os.environ.get("GROK_HOME") or HOME / ".grok")


def _grok_auth_files() -> tuple[pathlib.Path, ...]:
    root = _grok_root()
    out = [root / "auth.json", root / "auth-xai-subscription-token.json"]
    if not _ACCT.get("dir") and os.environ.get("GROK_AUTH_PATH"):
        ap = pathlib.Path(os.environ["GROK_AUTH_PATH"]).expanduser()
        if ap not in out:
            out.insert(0, ap)
    return tuple(out)


def _extract_grok_token_tuple(obj: Any) -> tuple[int, int, int, int] | None:
    if not isinstance(obj, dict):
        return None
    flat: dict[str, Any] = {}
    for src in (obj,
                obj.get("tokens") if isinstance(obj.get("tokens"), dict) else {},
                obj.get("usage") if isinstance(obj.get("usage"), dict) else {},
                obj.get("session") if isinstance(obj.get("session"), dict) else {}):
        for k, v in src.items():
            if isinstance(v, (int, float)) and not isinstance(v, bool):
                flat[k] = v
    raw_in = int(flat.get("input_tokens") or flat.get("inputTokens")
                 or flat.get("prompt_tokens") or flat.get("promptTokens") or 0)
    raw_out = int(flat.get("output_tokens") or flat.get("outputTokens")
                  or flat.get("completion_tokens") or flat.get("completionTokens") or 0)
    cr = int(flat.get("cache_read_input_tokens") or flat.get("cacheReadTokens")
             or flat.get("cached_input_tokens") or flat.get("cachedTokens") or flat.get("cache_read") or 0)
    cw = int(flat.get("cache_creation_input_tokens") or flat.get("cacheWriteTokens")
             or flat.get("cache_write") or 0)
    tot = int(flat.get("total_tokens") or flat.get("totalTokens") or 0)
    if not (raw_in or raw_out or cr or cw):
        return None
    return _split_cached_input(raw_in, raw_out, cr, cw, tot), raw_out, cr, cw


def _parse_grok_signals(path: str) -> dict[str, Any]:
    """Read persisted token counts and model from ~/.grok/sessions/*/*/signals.json (+ summary.json).
    Only counts, timestamps and model IDs are kept; titles, cwds and conversation text are ignored."""
    p = pathlib.Path(path)
    sig = _read_json(p)
    if not isinstance(sig, dict):
        return {"rows": [], "last_ts": None}
    summary = _read_json(p.parent / "summary.json")
    summary = summary if isinstance(summary, dict) else {}
    info = summary.get("info") if isinstance(summary.get("info"), dict) else {}
    model = str(summary.get("current_model_id") or summary.get("model_id") or summary.get("model")
                or info.get("model") or sig.get("model") or "")
    ts = (parse_ts(summary.get("last_active_at")) or parse_ts(summary.get("updated_at"))
          or parse_ts(sig.get("updated_at")) or parse_ts(sig.get("updatedAt"))
          or parse_ts(summary.get("created_at")))
    if ts is None:
        try:
            ts = p.stat().st_mtime
        except OSError:
            return {"rows": [], "last_ts": None}
    rows: list[list[Any]] = []
    turns = sig.get("turns")
    if isinstance(turns, list) and turns:
        for tr in turns:
            if not isinstance(tr, dict):
                continue
            tok = _extract_grok_token_tuple(tr)
            if not tok:
                continue
            tts = (parse_ts(tr.get("timestamp")) or parse_ts(tr.get("updatedAt"))
                   or parse_ts(tr.get("created_at")) or ts)
            tmodel = str(tr.get("model") or tr.get("modelId") or tr.get("model_id") or model)
            rows.append([tts, tmodel, *tok])
    if not rows:
        tok = _extract_grok_token_tuple(sig)
        if tok:
            rows.append([ts, model, *tok])
    return {"rows": rows, "last_ts": ts}


def _parse_grok_summary_only(path: str) -> dict[str, Any]:
    """Fallback for Grok sessions that have summary.json without signals.json."""
    p = pathlib.Path(path)
    summary = _read_json(p)
    if not isinstance(summary, dict):
        return {"rows": [], "last_ts": None}
    ts = (parse_ts(summary.get("last_active_at")) or parse_ts(summary.get("updated_at"))
          or parse_ts(summary.get("created_at")))
    if ts is None:
        try:
            ts = p.stat().st_mtime
        except OSError:
            ts = None
    rows: list[list[Any]] = []
    tok = _extract_grok_token_tuple(summary)
    if tok and ts is not None:
        model = str(summary.get("current_model_id") or summary.get("model_id") or summary.get("model") or "")
        rows.append([ts, model, *tok])
    return {"rows": rows, "last_ts": ts}


OTHER_CLIS = {
    # pid: (label, executables, sign-in files, provider name, tool for obuntu-ai-setup)
    "cursor-sub": ("Cursor (cursor-agent)", ("cursor-agent", "agent"),
                   (".config/cursor/auth.json", ".cursor/auth.json",
                    ".local/share/cursor-agent/auth.json", ".config/cursor/cli-config.json"), "Cursor", "cursor"),
    "kiro-sub": ("AWS Kiro (kiro-cli)", ("kiro-cli",),
                 (".local/share/kiro-cli/data.sqlite3",), "Kiro", "kiro"),
    "opencode-sub": ("OpenCode", ("opencode",), (".local/share/opencode/auth.json",), "OpenCode", "opencode"),
    "grok-sub": ("Grok (Grok Build)", ("grok",),
                 (".grok/auth.json", ".grok/auth-xai-subscription-token.json"), "Grok", "grok"),
    "pi-sub": ("Pi coding agent", ("pi",), (".pi/agent/auth.json",), "Pi", ""),
}


GROK_USAGE_TTL = 300.0


def _grok_usage_parse(text: str) -> float | None:
    """Percent of the plan used from `grok usage` (JSON or plain text); None when unclear.
    Only an explicit "N% used" / "N% left|remaining" or a used/remaining percent key counts."""
    try:
        d = json.loads(text)
    except ValueError:
        d = None
    if isinstance(d, dict):
        flat: dict[str, Any] = {}

        def walk(o: Any, depth: int = 0) -> None:
            if isinstance(o, dict) and depth < 4:
                for k, v in o.items():
                    if isinstance(v, (dict, list)):
                        walk(v, depth + 1)
                    else:
                        flat.setdefault(str(k).lower(), v)
            elif isinstance(o, list) and depth < 4:
                for v in o[:5]:
                    walk(v, depth + 1)
        walk(d)
        for k in ("used_percent", "usedpercent", "percent_used", "percentused", "used_pct"):
            if isinstance(flat.get(k), (int, float)) and not isinstance(flat.get(k), bool):
                return float(flat[k])
        for k in ("remaining_percent", "remainingpercent", "percent_remaining", "remaining_pct"):
            if isinstance(flat.get(k), (int, float)) and not isinstance(flat.get(k), bool):
                return 100.0 - float(flat[k])
        return None
    m = re.search(r"(\d{1,3}(?:\.\d+)?)\s*%\s*(used|left|remaining)", text, re.I)
    if m:
        v = float(m.group(1))
        return v if m.group(2).lower() == "used" else 100.0 - v
    return None


def _grok_live_fetch(exe: str) -> str:   # separated so tests can replace it
    r = subprocess.run([exe, "usage", "--json"], capture_output=True, text=True, timeout=8,
                       stdin=subprocess.DEVNULL, env=_acct_env())
    if r.returncode == 0 and (r.stdout or "").strip():
        return r.stdout
    err = (r.stderr or "").lower()
    if "unexpected argument '--json'" in err or "unknown option '--json'" in err:
        r2 = subprocess.run([exe, "usage"], capture_output=True, text=True, timeout=8,
                            stdin=subprocess.DEVNULL, env=_acct_env())
        if r2.returncode == 0:
            return r2.stdout or ""
    return ""


def _grok_live_parse(text: str, as_of: float) -> dict[str, Any]:
    """Extract only safe usage figures (windows + optional plan slug) from `grok usage` output."""
    if not text or not text.strip():
        return {}
    out: dict[str, Any] = {"windows": []}
    try:
        d = json.loads(text)
    except ValueError:
        d = None
    if isinstance(d, dict):
        plan = _extract_plan_from_dict(d)
        if plan:
            out["plan"] = plan
        raw_list = d.get("windows") if isinstance(d.get("windows"), list) else (
            d.get("limits") if isinstance(d.get("limits"), list) else None)
        if isinstance(raw_list, list):
            for i, w in enumerate(raw_list):
                if not isinstance(w, dict):
                    continue
                used = None
                for k in ("usedPercent", "used_percent", "percent_used", "used_pct", "utilization"):
                    if isinstance(w.get(k), (int, float)) and not isinstance(w.get(k), bool):
                        used = float(w[k])
                        break
                if used is None:
                    for k in ("remainingPercent", "remaining_percent", "percent_remaining", "remaining_pct"):
                        if isinstance(w.get(k), (int, float)) and not isinstance(w.get(k), bool):
                            used = 100.0 - float(w[k])
                            break
                if used is None and isinstance(w.get("remaining_fraction"), (int, float)):
                    used = 100.0 * (1.0 - float(w["remaining_fraction"]))
                if used is None:
                    continue
                wid = str(w.get("id") or w.get("kind") or f"window_{i}")[:48]
                raw_label = str(w.get("label") or w.get("name") or wid).strip()[:48]
                label = wid if "@" in raw_label else (raw_label or "Plan usage")
                reset = parse_ts(w.get("resetsAt") or w.get("resets_at") or w.get("reset_time"))
                mins = w.get("windowDurationMins") or w.get("window_minutes")
                mins_i = int(mins) if isinstance(mins, (int, float)) and mins > 0 else None
                out["windows"].append({"id": wid, "label": label, "used": used,
                                       "resets_at": reset, "mins": mins_i})
        if not out["windows"]:
            used = _grok_usage_parse(text)
            if used is not None:
                reset = parse_ts(d.get("resetsAt") or d.get("resets_at") or d.get("reset_time"))
                mins = d.get("windowDurationMins") or d.get("window_minutes")
                mins_i = int(mins) if isinstance(mins, (int, float)) and mins > 0 else None
                out["windows"].append({"id": "plan", "label": "Plan usage", "used": used,
                                       "resets_at": reset, "mins": mins_i})
        return out if (out["windows"] or out.get("plan")) else {}

    used = _grok_usage_parse(text)
    if used is not None:
        reset = parse_retry_after(text, base_ts=as_of)
        out["windows"].append({"id": "plan", "label": "Plan usage", "used": used,
                               "resets_at": reset, "mins": None})
        return out
    return {}


def _grok_usage_windows(exe: str, cfg: dict[str, Any] | None = None) -> tuple[list[dict[str, Any]], str | None]:
    """Plan usage from the Grok CLI's own `grok usage --json` (reads the signed-in plan;
    tokens, emails and raw output are never printed or cached). Cached; any failure means no figure."""
    if ((cfg or {}).get("grok") or {}).get("live") is False:
        return [], None
    cache = CACHE_DIR / f"{_live_name('grok')}-live-usage.json"
    c = _read_json(cache) or {}
    t = now()
    if isinstance(c, dict) and c.get("at") and t - float(c.get("at") or 0) < GROK_USAGE_TTL:
        data = c.get("data") if isinstance(c.get("data"), dict) else {}
        at = float(c["at"])
    else:
        at = t
        try:
            data = _grok_live_parse(_grok_live_fetch(exe), at)
        except Exception:
            data = {}
        try:
            _write_json_atomic(cache, {"at": at, "data": data})
        except OSError:
            pass
    wins = [
        _window(str(w.get("id") or "plan"), str(w.get("label") or "Plan usage"),
                w.get("used"), w.get("resets_at"), w.get("mins"), True, "Grok CLI", at)
        for w in (data.get("windows") or []) if isinstance(w, dict) and w.get("used") is not None
    ]
    return wins, _clean_plan(data.get("plan"))


def collect_grok(cfg: dict[str, Any], idx: _Index, obuntu_rows: list[dict[str, Any]]) -> dict[str, Any]:
    p = _base("grok-sub", "Grok (Grok Build)", "subscription")
    exe = _which("grok")
    auth_files = _grok_auth_files()
    signed_in = False
    plan: str | None = None
    for f in auth_files:
        ok, pl = _json_auth_info(f)
        plan = plan or pl
        if ok:
            signed_in = True
    if not signed_in and not _ACCT.get("dir") and (os.environ.get("XAI_API_KEY") or os.environ.get("GROK_AUTH")):
        signed_in = True
    root = _grok_root()
    if exe and not signed_in:
        watch = auth_files + (root / "config.toml",
                              HOME / ".local/share/keyrings/login.keyring",
                              HOME / ".local/share/keyrings/Default_Keyring.keyring")
        signed_in = _cmd_signed_in(_live_name("grok"), [exe, "whoami", "--format", "json"],
                                   watch, _status_signed_in, _acct_env())
    p.update(installed=bool(exe), signed_in=signed_in, available=bool(exe) and signed_in, signin_tool="grok")
    if exe:
        _signin_changed(_live_name("grok"), signed_in)

    rows: list[list[Any]] = []
    activity_ts: list[float] = []
    sig_dirs: set[str] = set()
    for f in _recent_files(str(root / "sessions/*/*/signals.json")):
        sig_dirs.add(str(pathlib.Path(f).parent))
        r = idx.get(f, _parse_grok_signals)
        if r:
            rows.extend(r.get("rows") or [])
            if r.get("last_ts"):
                activity_ts.append(float(r["last_ts"]))
    for f in _recent_files(str(root / "sessions/*/*/summary.json")):
        if str(pathlib.Path(f).parent) in sig_dirs:
            continue
        r = idx.get(f, _parse_grok_summary_only)
        if r:
            rows.extend(r.get("rows") or [])
            if r.get("last_ts"):
                activity_ts.append(float(r["last_ts"]))
    for f in _recent_files(str(root / "sessions/*/*/updates.jsonl")):
        try:
            activity_ts.append(os.path.getmtime(f))
        except OSError:
            pass
    rows.sort(key=lambda r: r[0])
    if rows:
        activity_ts.append(rows[-1][0])
    p["last_used"] = max(activity_ts) if activity_ts else None
    tok_src = _merge_local_and_obuntu_tokens(p, rows, obuntu_rows)

    if exe and signed_in:
        wins, live_plan = _grok_usage_windows(exe, cfg)
        plan = live_plan or plan
        if not wins:
            wins = _t3_cache_windows("grok.json", overall_ids=("totalpercentused", "total", "overall", "plan"))
        if wins:
            p["windows"] = wins
            p["exact"] = True
    if plan:
        p["plan"] = plan
    if exe and signed_in and not p["windows"]:
        p["notes"].append("no live quota from Grok: signed in; "
                          + ("token counts from Grok's own logs" if tok_src == "cli" else
                             "only calls made through Obuntu are counted"))
        if (cfg.get("grok") or {}).get("live") is False:
            p["notes"].append("live quota check is off ([grok] live = false)")
    _attach_obuntu(p, obuntu_rows)
    return _finish(p)


def _parse_opencode_message(path: str) -> dict[str, Any]:
    d = _read_json(pathlib.Path(path))
    if not isinstance(d, dict) or d.get("role") != "assistant":
        return {"rows": []}
    tok = d.get("tokens") if isinstance(d.get("tokens"), dict) else {}
    tm = d.get("time") if isinstance(d.get("time"), dict) else {}
    ts = parse_ts(tm.get("created"))
    if ts is None or not tok:
        return {"rows": []}
    cache = tok.get("cache") if isinstance(tok.get("cache"), dict) else {}
    model = str(d.get("modelID") or "")
    if d.get("providerID"):
        model = f"{d['providerID']}/{model}"
    return {"rows": [[ts, model, int(tok.get("input") or 0), int(tok.get("output") or 0) + int(tok.get("reasoning") or 0),
                      int(cache.get("read") or 0), int(cache.get("write") or 0)]]}


def collect_other_cli(pid: str, cfg: dict[str, Any], idx: _Index, obuntu_rows: list[dict[str, Any]]) -> dict[str, Any]:
    if pid == "cursor-sub":
        return collect_cursor(cfg, idx, obuntu_rows)
    if pid == "grok-sub":
        return collect_grok(cfg, idx, obuntu_rows)
    label, exes, files, who, tool = OTHER_CLIS[pid]
    p = _base(pid, label, "subscription")
    exe = _which(*exes)
    paths = tuple(HOME / f for f in files)
    signed_in = any(_nonempty(f) for f in paths)
    if exe and not signed_in and pid == "kiro-sub":
        signed_in = _cmd_signed_in("kiro", [exe, "whoami"], paths, lambda rc, out: rc == 0)
    p.update(installed=bool(exe), signed_in=signed_in, available=bool(exe) and signed_in)
    if tool:
        p["signin_tool"] = tool
    if exe:
        _signin_changed(pid.replace("-sub", ""), signed_in)
    tok_src = ""
    if pid == "opencode-sub":
        rows: list[list[Any]] = []
        for f in _recent_files(str(HOME / ".local/share/opencode/storage/message/*/*.json")):
            r = idx.get(f, _parse_opencode_message)
            if r:
                rows.extend(r.get("rows") or [])
        rows.sort(key=lambda r: r[0])
        p["last_used"] = rows[-1][0] if rows else None
        tok_src = _merge_local_and_obuntu_tokens(p, rows, obuntu_rows)
    else:
        tok_src = _merge_local_and_obuntu_tokens(p, [], obuntu_rows)
    if exe and signed_in and not p["windows"]:
        p["notes"].append(f"no live quota from {who}: signed in; "
                          + (f"token counts from {who}'s own logs" if tok_src == "cli" else
                             "only calls made through Obuntu are counted"))
    _attach_obuntu(p, obuntu_rows)
    return _finish(p)


# ---------------------------------------------------------------------------
# Local engines (unlimited) + machine load
# ---------------------------------------------------------------------------

def _meminfo() -> dict[str, int]:
    out = {}
    try:
        for line in open("/proc/meminfo"):
            k, v = line.split(":", 1)
            out[k] = int(v.split()[0]) // 1024
    except Exception:
        pass
    return out


def gpu_load() -> dict[str, Any] | None:
    """NVIDIA load without waking a D3cold-sleeping GPU (nvidia-smi only when awake)."""
    status = ""
    for p in glob.glob("/sys/bus/pci/drivers/nvidia/0000:*/power/runtime_status"):
        try:
            status = open(p).read().strip()
        except OSError:
            pass
    if not status:
        return None
    g: dict[str, Any] = {"name": "NVIDIA", "asleep": status == "suspended"}
    if not g["asleep"] and shutil.which("nvidia-smi"):
        try:
            r = subprocess.run(["nvidia-smi", "--query-gpu=name,utilization.gpu,memory.used,memory.total",
                                "--format=csv,noheader,nounits"], capture_output=True, text=True, timeout=2)
            f = [x.strip() for x in r.stdout.splitlines()[0].split(",")]
            g.update(name=f[0].replace("NVIDIA ", ""), util_pct=int(f[1]), vram_used_mb=int(f[2]),
                     vram_total_mb=int(f[3]))
        except Exception:
            pass
    return g


def _ollama_ps(url: str = "http://127.0.0.1:11434") -> list[dict[str, Any]] | None:
    try:
        with urllib.request.urlopen(url.rstrip("/") + "/api/ps", timeout=0.5) as r:
            data = json.loads(r.read())
        return [{"name": m.get("name"), "size_mb": int(m.get("size") or 0) // 2**20,
                 "vram_mb": int(m.get("size_vram") or 0) // 2**20,
                 "expires_at": m.get("expires_at")} for m in data.get("models") or []]
    except Exception:
        return None


def collect_local(cfg: dict[str, Any], obuntu_rows: list[dict[str, Any]]) -> list[dict[str, Any]]:
    out = []
    mem = _meminfo()
    machine = {"ram_total_mb": mem.get("MemTotal"), "ram_available_mb": mem.get("MemAvailable"),
               "gpu": gpu_load()}
    try:
        machine["load1"] = round(os.getloadavg()[0], 2)
        machine["cpus"] = os.cpu_count()
    except OSError:
        pass
    p = _base("ollama", "Ollama (local)", "local")
    loaded = _ollama_ps()
    p.update(installed=bool(shutil.which("ollama")) or loaded is not None, signed_in=True)
    p["available"] = loaded is not None
    p["running"] = loaded is not None
    p["loaded_models"] = loaded or []
    p["machine"] = machine
    p["remaining_pct"] = 100.0 if p["available"] else None
    p["unlimited"] = True
    if not p["available"] and p["installed"]:
        p["notes"].append("Ollama is installed but not running (starts on demand)")
    _attach_obuntu(p, obuntu_rows)
    out.append(p)
    lo = _base("local-openai", "Local server (llama.cpp / vLLM / LM Studio)", "local")
    lo.update(unlimited=True, machine=machine, installed=True, signed_in=True)
    _attach_obuntu(lo, obuntu_rows)
    if lo["obuntu"]:
        lo["available"] = True
        lo["remaining_pct"] = 100.0
        out.append(lo)
    return out


# ---------------------------------------------------------------------------
# Obuntu's own calls (API keys and anything without its own log)
# ---------------------------------------------------------------------------

def _obuntu_stats(rows: list[dict[str, Any]], pid: str) -> dict[str, Any] | None:
    mine = [e for e in rows if e.get("provider") == pid]
    if not mine:
        return None
    mid = local_midnight()
    today = [e for e in mine if float(e.get("ts", 0)) >= mid]
    fails = [e for e in mine if not e.get("ok")]
    last_fail = max(fails, key=lambda e: e["ts"]) if fails else None
    ok_ms = [e.get("ms", 0) for e in mine if e.get("ok") and e.get("ms")]
    return {
        "calls_today": len(today),
        "fails_today": sum(1 for e in today if not e.get("ok")),
        "in_today": sum(int(e.get("in") or 0) for e in today),
        "out_today": sum(int(e.get("out") or 0) for e in today),
        "calls_week": len(mine),
        "tokens_week": sum(int(e.get("in") or 0) + int(e.get("out") or 0) for e in mine),
        "avg_ms": int(sum(ok_ms) / len(ok_ms)) if ok_ms else None,
        "last_error": last_fail.get("err") if last_fail else None,
        "last_error_at": iso(last_fail["ts"]) if last_fail else None,
        "recent_fails": sum(1 for e in fails if float(e["ts"]) > now() - 1800),
        "estimated": any(e.get("est") for e in mine),
    }


def _attach_obuntu(p: dict[str, Any], rows: list[dict[str, Any]]) -> None:
    p["obuntu"] = _obuntu_stats(rows, p["id"])


API_KEYS_TTL = 300.0


def _api_keys_present(catalog: dict[str, Any]) -> set[str]:
    """Which API providers have a key (env, keyring or Obuntu's 0600 file). Only yes/no is
    cached (5 min, or until the keyring / key file changes); keys are never kept."""
    cache = CACHE_DIR / ".ai-usage-apikeys.json"
    cfgd = pathlib.Path(os.environ.get("XDG_CONFIG_HOME", HOME / ".config"))
    fp = _keyring_mtimes() + _mtimes((cfgd / "obuntu/.ai-secrets.json", cfgd / "obuntu/ai-providers.toml"))
    env_hit = {pid for pid, m in catalog.items() if m.get("kind") == "cloud"
               and any(os.environ.get(k) for k in [m.get("env_key")] + list(m.get("alt_env_keys") or []) if k)}
    c = _read_json(cache) or {}
    if isinstance(c, dict) and c.get("fp") == fp and now() - float(c.get("at") or 0) < API_KEYS_TTL:
        return set(c.get("pids") or []) | env_hit
    found: set[str] = set()
    try:
        from ai import providers as ap  # type: ignore
        for pid, m in catalog.items():
            if m.get("kind") == "cloud" and ap.get_api_key_with_source(pid)[0]:
                found.add(pid)
    except Exception:
        pass
    found -= env_hit
    try:
        _write_json_atomic(cache, {"at": now(), "fp": fp, "pids": sorted(found)})
    except OSError:
        pass
    return found | env_hit


def collect_api_and_others(cfg: dict[str, Any], rows: list[dict[str, Any]], done: set[str]) -> list[dict[str, Any]]:
    out = []
    try:
        from ai import providers as ap  # type: ignore
        catalog = ap.PROVIDER_CATALOG
    except Exception:
        catalog = {}
    budgets = cfg.get("budgets") or {}
    keyed = _api_keys_present(catalog) if catalog else set()
    pids = {e.get("provider") for e in rows} | set(budgets) | keyed
    pids = {x for x in pids if x and x.split("@", 1)[0] not in done and x not in LOCAL_PROVIDERS}
    for pid in sorted(x for x in pids if x and x not in done):
        meta = catalog.get(pid, {})
        kind = meta.get("kind", "cloud")
        p = _base(pid, meta.get("label", pid), kind)
        p.update(installed=True, signed_in=True, available=True, api_key=pid in keyed)
        _attach_obuntu(p, rows)
        st = p["obuntu"] or {}
        used = int(st.get("in_today", 0)) + int(st.get("out_today", 0))
        p["tokens"] = {"today": {"in": st.get("in_today", 0), "out": st.get("out_today", 0), "total": used,
                                 "requests": st.get("calls_today", 0)}}
        budget = budgets.get(pid)
        if budget:
            p["windows"].append(_window("daily_budget", "Daily budget", 100.0 * used / float(budget),
                                        local_midnight() + DAY, 1440, False,
                                        f"your budget: {fmt_tokens(budget)} tokens/day (ai-usage.toml)", now()))
        elif kind == "cloud":
            p["notes"].append("pay-as-you-go: no quota known (set a daily budget in ai-usage.toml)")
        if kind == "subscription":
            p["notes"].append("this tool keeps no local usage log; only calls made through Obuntu are counted")
        out.append(_finish(p))
    return out


# ---------------------------------------------------------------------------
# Snapshot
# ---------------------------------------------------------------------------

def _finish(p: dict[str, Any]) -> dict[str, Any]:
    """Provider-level remaining % = tightest unscoped window; apply rate-limit memory.
    A signed-out provider has no usable quota: no %, no windows, level "none"."""
    if p.get("installed") and p.get("signed_in") is False and not p.get("unlimited"):
        p.update(windows=[], remaining_pct=None, resets_in=None, resets_at=None, exact=False,
                 rate_limited=None, available=False, level="none")
        p.pop("tightest", None)
        note = "signed out: sign in to use it (not used for routing)"
        p["notes"] = [note] + [n for n in p["notes"] if not n.startswith(("signed out", "daily % is an estimate",
                                                                           "live quota unavailable", "live usage unavailable",
                                                                           "no Codex session logs", "no live quota from"))]
        return p
    unscoped = [w for w in p["windows"] if w.get("remaining_pct") is not None and not w.get("scope")]
    if unscoped:
        def eff(w: dict[str, Any]) -> float:
            return min(w["remaining_pct"], w.get("remaining_now_est", 100.0))
        tight = min(unscoped, key=eff)
        p["remaining_pct"] = eff(tight)
        p["resets_in"] = tight["resets_in"]
        p["resets_at"] = tight["resets_at"]
        p["tightest"] = tight["label"]
        p["exact"] = bool(tight.get("exact")) and "remaining_now_est" not in tight
        if tight["remaining_pct"] <= 0 and not p.get("rate_limited") and tight.get("resets_in"):
            p["rate_limited"] = {"until": tight["resets_at"], "reason": f"{tight['label']} limit used up",
                                 "resets_in": tight["resets_in"]}
    lim = active_limits().get(p["id"])
    if lim and not p.get("rate_limited"):
        p["rate_limited"] = {"until": iso(lim["until"]), "reason": f"Obuntu saw a {lim.get('reason')} error",
                             "resets_in": int(float(lim["until"]) - now())}
    if p.get("rate_limited"):
        p["remaining_pct"] = 0.0 if p["remaining_pct"] is None else min(p["remaining_pct"], 0.0)
    p["level"] = "ok" if p.get("unlimited") and p.get("available") else level_for(p["remaining_pct"])
    return p


def _runtime_snapshot_path() -> pathlib.Path:
    rd = os.environ.get("XDG_RUNTIME_DIR") or str(CACHE_DIR)
    return pathlib.Path(rd) / "obuntu-ai-usage.json"


def _invalidate_snapshot() -> None:
    try:
        _runtime_snapshot_path().unlink()
    except OSError:
        pass


def _signin_fingerprint() -> list[float]:
    """mtimes of every sign-in file we know (a stat each): a change means someone signed
    in or out, so a cached snapshot is stale even if it is only seconds old."""
    cfgd = pathlib.Path(os.environ.get("XDG_CONFIG_HOME", HOME / ".config"))
    paths = [HOME / ".claude/.credentials.json", pathlib.Path(os.environ.get("CODEX_HOME", HOME / ".codex")) / "auth.json",
             HOME / ".gemini/oauth_creds.json", HOME / ".gemini/google_accounts.json",
             HOME / ".gemini/antigravity-cli/jetski_state.pbtxt", HOME / ".gemini/antigravity-unified-session",
             cfgd / "antigravity/plugin-secrets.json", cfgd / "obuntu/ai-accounts.toml",
             cfgd / "obuntu/ai-providers.toml", cfgd / "obuntu/.ai-secrets.json"]
    paths += list(_copilot_auth_files()) + list(_cursor_auth_files()) + list(_cursor_cli_configs()) + list(_grok_auth_files())
    for _l, _e, files, _w, _t in OTHER_CLIS.values():
        paths += [HOME / x for x in files]
    for a in _accounts():
        d = pathlib.Path(a["dir"])
        paths += [d / ".credentials.json", d / "auth.json", d / ".gemini/oauth_creds.json",
                  d / ".gemini/antigravity-cli/jetski_state.pbtxt", d / ".config/antigravity/plugin-secrets.json"]
    return _mtimes(tuple(paths)) + _keyring_mtimes()


def _accounts() -> list[dict[str, Any]]:
    try:
        from ai import accounts as aa
        return aa.extra_accounts()
    except Exception:
        return []


def _account_fields(p: dict[str, Any], aa: Any, acct: dict[str, Any]) -> None:
    """Account, plan and a rough capacity weight on a usage row ("Claude · Max 5x").
    A plan the live check reported (Codex plan_type, Google tier) wins over the files."""
    plan = dict((acct.get("plan") and acct) or {})
    live_plan = p.get("plan") if p.get("plan") not in (None, "unknown") else None
    if p["id"].startswith("gemini-sub") and str(live_plan or "").startswith(("free (", "API", "Vertex")):
        live_plan = None            # Gemini's auth type, not a plan
    if live_plan and not plan.get("plan"):
        plan = aa.plan_info(acct.get("provider") or "", live_plan)
    p["plan_label"] = plan.get("plan_label")
    p["capacity"] = plan.get("capacity", 1.0)
    label = acct.get("label") if acct.get("custom_label") else (plan.get("plan_label") or acct.get("label"))
    if label == "Default" and acct.get("default"):
        label = ""
    p["account"] = {"id": acct.get("id"), "label": label or "Default", "default": bool(acct.get("default")),
                    "provider": acct.get("provider"), "plan": plan.get("plan"),
                    "plan_label": plan.get("plan_label"), "capacity": p["capacity"]}
    name = aa.PROVIDERS.get(acct.get("provider"), {}).get("name") or p["short"].split(" · ")[0]
    p["short"] = name + (f" · {label}" if label else "")


ACCOUNT_COLLECTORS = {"claude": "collect_claude", "codex": "collect_codex", "gemini": "collect_gemini",
                      "antigravity": "collect_antigravity", "cursor": "collect_cursor", "grok": "collect_grok"}


def _collect_safe(fn: Callable[..., dict[str, Any]], pid: str, *args: Any) -> dict[str, Any]:
    try:
        return fn(*args)
    except Exception as e:  # one broken log must not hide the others
        p = _finish(_base(pid, SHORT.get(pid, pid), "subscription"))
        p["notes"].append(f"could not read logs: {type(e).__name__}")
        return p


def snapshot(*, fresh: bool = False, include_local: bool = True) -> dict[str, Any]:
    """All providers' usage. Cached for SNAPSHOT_TTL seconds in $XDG_RUNTIME_DIR, and
    recomputed at once when any sign-in file changed."""
    global _ACCT
    cache = _runtime_snapshot_path()
    fp = _signin_fingerprint()
    if not fresh:
        try:
            if now() - cache.stat().st_mtime < SNAPSHOT_TTL:
                data = _read_json(cache)
                if isinstance(data, dict) and data.get("providers") is not None and data.get("signin_fp") == fp:
                    return data
        except OSError:
            pass
    cfg = load_config()
    _apply_thresholds(cfg)
    rows = read_log(since=now() - 7 * DAY)
    idx = _Index()
    providers: list[dict[str, Any]] = []
    for pid, fn in (("claude-sub", collect_claude), ("codex-sub", collect_codex), ("gemini-sub", collect_gemini),
                    ("antigravity-sub", collect_antigravity), ("copilot-sub", collect_copilot)):
        providers.append(_collect_safe(fn, pid, cfg, idx, rows))
    for pid in OTHER_CLIS:
        providers.append(_collect_safe(collect_other_cli, pid, pid, cfg, idx, rows))
    try:
        from ai import accounts as aa
        for p in providers:
            prov = next((k for k, v in aa.PROVIDERS.items() if v["usage"] == p["id"]), None)
            if prov:
                _account_fields(p, aa, aa.get_account(prov) or {"id": prov, "provider": prov, "default": True})
    except Exception:
        pass
    # Extra accounts: one row each ("Claude · Work"), with its own config dir, live
    # cache, back-off and sign-in state.
    prefixes = [str(HOME / ".claude"), str(HOME / ".codex"), str(HOME / ".gemini"),
                str(HOME / ".local/share/opencode"), str(_cursor_root()), str(_grok_root())]
    for a in _accounts():
        fn = globals().get(ACCOUNT_COLLECTORS.get(a["provider"], ""))
        if not fn:
            continue
        _ACCT = a
        try:
            p = _collect_safe(fn, a["usage_id"], cfg, idx, rows)
        finally:
            _ACCT = {}
        try:
            from ai import accounts as aa
            _account_fields(p, aa, aa.get_account(a["id"]) or a)
        except Exception:
            p["account"] = {"id": a["id"], "label": a["label"], "default": False, "provider": a["provider"]}
        providers.append(p)
        prefixes.append(a["dir"])
    idx.save(tuple(prefixes))
    for p in providers:
        if p.get("installed") and not p.get("signed_in") and not any(n.startswith("signed out") for n in p["notes"]):
            p["notes"].insert(0, "signed out: sign in to use it (not used for routing)")
    if include_local:
        try:
            providers.extend(collect_local(cfg, rows))
        except Exception:
            pass
    providers.extend(collect_api_and_others(cfg, rows, {p["id"] for p in providers}))
    for p in providers:
        # Local engines run on this machine: no quota. They stay in the JSON for the
        # router; the Usage tab and top-bar gauge show only paid rows.
        p["paid"] = p.get("kind") != "local" and not p.get("unlimited")
        ob = [float(e.get("ts", 0)) for e in rows if e.get("provider") == p["id"]]
        last = max([x for x in [p.get("last_used")] + ob if x] or [0]) or None
        p["last_used"] = iso(last) if last else None
    shown = [p for p in providers if p.get("installed") or p.get("obuntu") or p["windows"]]
    data = {"generated_at": iso(now()), "thresholds": {"warn": WARN_PCT, "critical": CRIT_PCT},
            "providers": shown, "worst": worst(shown), "signin_fp": fp}
    _write_json_atomic(cache, data)
    return data


def worst(providers: list[dict[str, Any]]) -> dict[str, Any] | None:
    cand = [p for p in providers if p.get("available") and not p.get("unlimited")
            and p.get("remaining_pct") is not None]
    if not cand:
        return None
    p = min(cand, key=lambda x: x["remaining_pct"])
    return {"provider": p["id"], "short": p["short"], "remaining_pct": p["remaining_pct"],
            "resets_in": p.get("resets_in"), "window": p.get("tightest"), "level": p["level"],
            "exact": p.get("exact", False)}


def get_provider(pid: str, snap: dict[str, Any] | None = None) -> dict[str, Any] | None:
    snap = snap or snapshot()
    return next((p for p in snap["providers"] if p["id"] == pid), None)


IN_USE_SECS = 600


def bar_summary(snap: dict[str, Any] | None = None) -> dict[str, Any]:
    """Compact JSON for the top-bar gauge."""
    snap = snap or snapshot()
    w = snap.get("worst")
    items = []
    tips = []
    for p in snap["providers"]:
        if p.get("unlimited") or not p.get("available") or p.get("remaining_pct") is None:
            continue
        items.append({"id": p["id"], "short": p["short"], "pct": p["remaining_pct"], "level": p["level"],
                      "resets_in": p.get("resets_in"), "exact": p.get("exact", False),
                      "limited": bool(p.get("rate_limited"))})
        tip = f"{p['short']}: {p['remaining_pct']:.0f}% left"
        if p.get("tightest"):
            tip += f" ({p['tightest']}"
            tip += f", resets in {fmt_duration(p['resets_in'])})" if p.get("resets_in") is not None else ")"
        if not p.get("exact"):
            tip += " est."
        tips.append(tip)
    # The provider in use (activity in the last IN_USE_SECS) wins over the tightest one,
    # unless the tightest is critical: then that is what needs attention.
    active = [p for p in snap["providers"] if p.get("available") and not p.get("unlimited")
              and p.get("remaining_pct") is not None and p.get("last_used")
              and now() - (parse_ts(p["last_used"]) or 0) < IN_USE_SECS]
    in_use = False
    if active and (not w or w.get("level") != "crit"):
        p = max(active, key=lambda x: parse_ts(x["last_used"]) or 0)
        w = {"provider": p["id"], "short": p["short"], "remaining_pct": p["remaining_pct"],
             "resets_in": p.get("resets_in"), "window": p.get("tightest"), "level": p["level"],
             "exact": p.get("exact", False)}
        in_use = True
    signed_out = [p["short"] for p in snap["providers"] if p.get("paid", True) and p.get("installed")
                  and p.get("signed_in") is False and not p.get("unlimited")]
    if signed_out:
        tips.append("Not signed in: " + ", ".join(signed_out))
    if not w:
        return {"show": False, "text": "", "pct": None, "level": "none", "items": items,
                "tooltip": "\n".join(tips) or "No AI usage limits known", "generated_at": snap.get("generated_at")}
    return {"show": True, "text": f"{w['remaining_pct']:.0f}%", "pct": w["remaining_pct"],
            "level": w["level"], "provider": w["provider"], "short": w["short"],
            "resets_in": w.get("resets_in"), "resets_in_text": fmt_duration(w.get("resets_in")),
            "exact": w.get("exact", False), "in_use": in_use, "items": items, "tooltip": "\n".join(tips),
            "generated_at": snap.get("generated_at")}


def can_run(pid: str, est_tokens: int = 0, snap: dict[str, Any] | None = None) -> tuple[bool, str]:
    """Quota-only check for one provider (readiness/sign-in is the orchestrator's job)."""
    snap = snap or snapshot()
    p = get_provider(pid, snap)
    if p is None:
        lim = active_limits().get(pid)
        if lim:
            return False, f"rate-limited until {iso(lim['until'])}"
        return True, "no usage data: assuming available"
    if p.get("unlimited"):
        return (True, "local: unlimited") if p.get("available") else (False, "local engine not running")
    if p.get("installed") and p.get("signed_in") is False:
        return False, "signed out: sign in first"
    if p.get("rate_limited"):
        rl = p["rate_limited"]
        return False, f"{rl['reason']}; resets in {fmt_duration(rl.get('resets_in'))}"
    rem = p.get("remaining_pct")
    if rem is None:
        return True, "no quota known"
    if rem < CRIT_PCT:
        return False, f"only {rem:.0f}% left ({p.get('tightest')}), below {CRIT_PCT:.0f}%"
    if est_tokens and p["id"] == "claude-sub":
        # Tokens per % from this block's history: refuse tasks that would clearly overrun.
        blk = (p.get("tokens") or {}).get("block") or {}
        used_pct = 100.0 - rem
        if blk.get("total") and used_pct >= 5:
            per_pct = blk["total"] / used_pct
            if est_tokens > per_pct * rem:
                return False, f"~{fmt_tokens(est_tokens)} tokens needs more than the {rem:.0f}% left"
    return True, f"{rem:.0f}% left" + ("" if p.get("exact") else " (est.)")
