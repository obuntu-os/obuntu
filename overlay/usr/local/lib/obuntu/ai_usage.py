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
import subprocess
import time
import tomllib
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
    "antigravity-sub": "Antigravity", "opencode-sub": "OpenCode", "cursor-sub": "Cursor",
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
    cfg: dict[str, Any] = {"thresholds": {}, "claude": {}, "gemini": {}, "codex": {}, "budgets": {}}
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


def parse_retry_after(text: str | BaseException | None) -> float | None:
    """Best-effort reset time (epoch) from a provider error message."""
    s = str(text or "")
    m = re.search(r"limit reached\|(\d{9,13})", s)            # Claude Code: "...|<epoch>"
    if m:
        return parse_ts(int(m.group(1)))
    m = re.search(r"retry[- ]after[:= ]+(\d+)", s, re.I)
    if m:
        return now() + int(m.group(1))
    m = re.search(r"try again in\s+(?:(\d+)\s*h)?\s*(?:(\d+)\s*m(?:in)?)?\s*(?:(\d+(?:\.\d+)?)\s*s)?", s, re.I)
    if m and any(m.groups()):
        h, mi, se = (float(g) if g else 0.0 for g in m.groups())
        return now() + h * 3600 + mi * 60 + se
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
    return {"id": pid, "label": label, "short": SHORT.get(pid, pid), "kind": kind,
            "available": False, "windows": [], "tokens": {}, "models": {}, "notes": [],
            "remaining_pct": None, "resets_in": None, "resets_at": None, "exact": False,
            "rate_limited": None, "plan": None, "obuntu": None}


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
    cred = _read_json(HOME / ".claude/.credentials.json") or {}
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
    if (cfg.get(name) or {}).get("live") is False:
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
    cred = _read_json(HOME / ".claude/.credentials.json") or {}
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
        "claude", cfg, ttl=CLAUDE_LIVE_TTL, backoff=CLAUDE_LIVE_BACKOFF, creds=_claude_creds,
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
    cj = _read_json(HOME / ".claude.json") or {}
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
    t3 = _read_json(HOME / ".t3/caches/claudeAgent.json") or {}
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
    root = HOME / ".claude/projects"
    installed = bool(shutil.which("claude")) or (HOME / ".claude").is_dir()
    signed_in = (HOME / ".claude/.credentials.json").is_file() or bool(os.environ.get("ANTHROPIC_API_KEY"))
    p.update(installed=installed, signed_in=signed_in, available=installed and signed_in)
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
    root = pathlib.Path(os.environ.get("CODEX_HOME", HOME / ".codex"))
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
        "codex", cfg, ttl=CODEX_LIVE_TTL, backoff=CODEX_LIVE_BACKOFF, creds=_codex_creds,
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
    root = pathlib.Path(os.environ.get("CODEX_HOME", HOME / ".codex"))
    installed = bool(shutil.which("codex")) or (HOME / ".local/bin/codex").exists()
    signed_in = (root / "auth.json").is_file() or bool(os.environ.get("OPENAI_API_KEY"))
    p.update(installed=installed, signed_in=signed_in, available=installed and signed_in)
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
        t3 = _read_json(HOME / ".t3/caches/codex.json") or {}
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
    if not project:
        meta = {"ideType": "IDE_UNSPECIFIED", "platform": "PLATFORM_UNSPECIFIED", "pluginType": "GEMINI"}
        r = _http_json(f"{GEMINI_CODE_ASSIST}:loadCodeAssist", h, {"metadata": meta})
        cp = r.get("cloudaicompanionProject") if isinstance(r, dict) else None
        project = str((cp.get("id") if isinstance(cp, dict) else cp) or "")
        if not project:
            raise ValueError("no Code Assist project")
    return _http_json(f"{GEMINI_CODE_ASSIST}:retrieveUserQuota", h, {"project": project})


def _gemini_creds() -> tuple[tuple[str, str] | None, str]:
    c = _read_json(HOME / ".gemini/oauth_creds.json") or {}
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
    return {"buckets": out} if out else {}


def _gemini_live_windows(cfg: dict[str, Any]) -> tuple[list[dict[str, Any]], str]:
    """Live per-model daily quota from Google Code Assist (what Gemini CLI's /stats shows),
    using Gemini CLI's own Google sign-in in ~/.gemini/oauth_creds.json, sent only to
    cloudcode-pa.googleapis.com. Off with [gemini] live = false."""
    data, as_of, err = _live_usage(
        "gemini", cfg, ttl=GEMINI_LIVE_TTL, backoff=GEMINI_LIVE_BACKOFF, creds=_gemini_creds,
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
    root = HOME / ".gemini"
    settings = _read_json(root / "settings.json") or {}
    auth = ""
    try:
        auth = str(((settings.get("security") or {}).get("auth") or {}).get("selectedType")
                   or settings.get("selectedAuthType") or "")
    except AttributeError:
        pass
    accounts = _read_json(root / "google_accounts.json") or {}
    signed_in = bool(accounts.get("active") if isinstance(accounts, dict) else accounts) or \
        (root / "oauth_creds.json").is_file() or bool(os.environ.get("GEMINI_API_KEY"))
    installed = bool(shutil.which("gemini"))
    p.update(installed=installed, signed_in=signed_in, available=installed and signed_in)
    rows: list[list[Any]] = []
    for f in _recent_files(str(root / "tmp/*/chats/*.json")) + _recent_files(str(root / "tmp/*/chats/*.jsonl")):
        r = idx.get(f, _parse_gemini_chat)
        if r:
            rows.extend(r.get("rows") or [])
    rows.sort(key=lambda r: r[0])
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


def collect_api_and_others(cfg: dict[str, Any], rows: list[dict[str, Any]], done: set[str]) -> list[dict[str, Any]]:
    out = []
    try:
        import ai_providers as ap  # type: ignore
        catalog = ap.PROVIDER_CATALOG
    except Exception:
        catalog = {}
    budgets = cfg.get("budgets") or {}
    pids = {e.get("provider") for e in rows} | set(budgets)
    for pid in sorted(x for x in pids if x and x not in done):
        meta = catalog.get(pid, {})
        kind = meta.get("kind", "cloud")
        p = _base(pid, meta.get("label", pid), kind)
        p.update(installed=True, signed_in=True, available=True)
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
                                                                           "live quota unavailable", "live usage unavailable"))]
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


def snapshot(*, fresh: bool = False, include_local: bool = True) -> dict[str, Any]:
    """All providers' usage. Cached for SNAPSHOT_TTL seconds in $XDG_RUNTIME_DIR."""
    cache = _runtime_snapshot_path()
    if not fresh:
        try:
            if now() - cache.stat().st_mtime < SNAPSHOT_TTL:
                data = _read_json(cache)
                if isinstance(data, dict) and data.get("providers") is not None:
                    return data
        except OSError:
            pass
    cfg = load_config()
    _apply_thresholds(cfg)
    rows = read_log(since=now() - 7 * DAY)
    idx = _Index()
    providers: list[dict[str, Any]] = []
    for fn in (collect_claude, collect_codex, collect_gemini):
        try:
            p = fn(cfg, idx, rows)
        except Exception as e:  # one broken log must not hide the others
            p = _finish(_base(fn.__name__.replace("collect_", "") + "-sub", fn.__name__, "subscription"))
            p["notes"].append(f"could not read logs: {type(e).__name__}")
        providers.append(p)
    idx.save((str(HOME / ".claude"), str(HOME / ".codex"), str(HOME / ".gemini")))
    for p in providers:
        if p.get("installed") and not p.get("signed_in") and not any(n.startswith("signed out") for n in p["notes"]):
            p["notes"].insert(0, "signed out: sign in to use it (not used for routing)")
    if include_local:
        try:
            providers.extend(collect_local(cfg, rows))
        except Exception:
            pass
    providers.extend(collect_api_and_others(cfg, rows, {p["id"] for p in providers}))
    shown = [p for p in providers if p.get("installed") or p.get("obuntu") or p["windows"]]
    data = {"generated_at": iso(now()), "thresholds": {"warn": WARN_PCT, "critical": CRIT_PCT},
            "providers": shown, "worst": worst(shown)}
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
    if not w:
        return {"show": False, "text": "", "pct": None, "level": "none", "items": items,
                "tooltip": "No AI usage limits known", "generated_at": snap.get("generated_at")}
    return {"show": True, "text": f"{w['remaining_pct']:.0f}%", "pct": w["remaining_pct"],
            "level": w["level"], "provider": w["provider"], "short": w["short"],
            "resets_in": w.get("resets_in"), "resets_in_text": fmt_duration(w.get("resets_in")),
            "exact": w.get("exact", False), "items": items, "tooltip": "\n".join(tips),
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
