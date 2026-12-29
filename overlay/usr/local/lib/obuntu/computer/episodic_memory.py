"""Pilot episodic memory (fast learner, CPU-only, strictly local).

On task success, stores a scrubbed semantic trace of the task alongside an S1 + lexical goal
embedding in a `0600` local-only store (`~/.local/share/obuntu/pilot-memory/episodes.jsonl`).
Before planning a new task, embeds the goal (~0.9 ms CPU via `obuntu-s1` when installed, plus a
lightweight hashed token/trigram vector) and retrieves the closest prior success above a strict
similarity threshold as a read-only planning hint. Every action the model takes from that hint
still runs through `classify_action_safety()` and the approval card.

Hard privacy guarantees (never relaxed by user unblock lists):
  * Never records or learns from Microsoft Teams, Slack, Discord, Signal, Telegram, WhatsApp,
    email clients/webmail, password managers, banking/payments, authentication/lock screens, or
    medical/gov sign-in pages — checked across EVERY window seen during the episode, the goal,
    and every step.
  * Scrubs emails, phone numbers, tokens/API keys, personal home paths, and sensitive-field text
    before anything touches disk.
  * Local `0700`/`0600` files with `O_NOFOLLOW` symlink rejection; never synced or uploaded.
"""
from __future__ import annotations

import hashlib
import json
import math
import os
import pathlib
import re
import time
from typing import Any

from . import cloud_guard

SCHEMA = "obuntu-pilot-memory/1"
DEFAULT_MIN_SIM = 0.45
MAX_EPISODES = 500
MAX_STEPS = 24
LEX_DIM = 128

# Extra hard-blocked apps/domains/keywords beyond cloud_guard.BUILTIN (which is ALWAYS enforced in
# full here, ignoring any cloud_screenshot_unblock_apps setting).
_B0, _B1 = r"(?<![a-z0-9])", r"(?![a-z0-9])"
_EXTRA_BLOCK_RE: tuple[tuple[str, re.Pattern[str]], ...] = (
    ("Microsoft Teams", re.compile(
        _B0 + r"(?:ms[-_]?teams|teams[-_]?for[-_]?linux|teams\.microsoft\.com|teams\.live\.com|"
        r"teams\.cloud\.microsoft|microsoft\s+teams|skype|teams)" + _B1, re.I)),
    ("Messaging/Chat", re.compile(
        _B0 + r"(?:slack|discord|vesktop|webcord|signal|telegram|whatsapp|whatsie)" + _B1, re.I)),
    ("Email", re.compile(
        _B0 + r"(?:thunderbird|evolution|geary|kmail|mailspring|outlook|gmail|mail\.google\.com|"
        r"protonmail|proton\.me|fastmail|yahoo\s+mail)" + _B1, re.I)),
    ("Password manager", re.compile(
        _B0 + r"(?:keepass\w*|bitwarden|1password|proton[- ]?pass|lastpass|enpass|dashlane|nordpass|keeper)" + _B1, re.I)),
    ("Banking/Payments", re.compile(
        _B0 + r"(?:online\s+banking|banking|hsbc|barclays|lloyds|natwest|monzo|starling\s+bank|"
        r"revolut|santander|chase\.com|paypal|stripe\.com|wise\.com|hmrc)" + _B1, re.I)),
    ("Authentication", re.compile(
        _B0 + r"(?:pinentry|polkit|keyring|hyprlock|swaylock|gtklock|waylock|passkey|"
        r"authenticator|two[- ]?factor|2fa|mfa|one[- ]?time\s+(?:code|passcode)|sign[- ]?in|log[- ]?in)" + _B1, re.I)),
    ("Medical/Personal", re.compile(
        _B0 + r"(?:nhs\.uk|patient\s+access|medical\s+record)" + _B1, re.I)),
)

# Scrubbing patterns (mirrors and extends macros.py + ai.providers.redact_text).
_EMAIL_RE = re.compile(r"\b[a-zA-Z0-9._%+\-]+@[a-zA-Z0-9.\-]+\.[a-zA-Z]{2,}\b")
_PHONE_RE = re.compile(r"(?<!\w)(?:\+?\d{1,3}[\s.\-]?)?(?:\(?\d{3,4}\)?[\s.\-]?)\d{3,4}[\s.\-]?\d{3,4}(?!\w)")
_HOME_PATH_RE = re.compile(r"/(?:home|Users)/[a-zA-Z0-9._\-]+")
_TOKEN_RE = re.compile(
    r"\b(?:sk-[a-zA-Z0-9_\-]{16,}|gh[pousr]_[a-zA-Z0-9]{20,}|AIza[0-9A-Za-z_\-]{25,}|"
    r"AKIA[0-9A-Z]{16}|eyJ[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-]{10,}|"
    r"[0-9a-f]{32,})\b"
)
_BEARER_RE = re.compile(r"\bBearer\s+[A-Za-z0-9._\-+/=]{12,}", re.I)
_CARD_RE = re.compile(r"\b(?:\d{4}[\s\-]?){3}\d{4}\b")
_SENSITIVE_FIELD_RE = re.compile(
    r"\b(?:password|passwd|passcode|passphrase|pin|otp|2fa|mfa|token|secret|api[- ]?key|"
    r"cvv|cvc|security\s+code|card\s+number|sort\s+code|account\s+number|ssn|ni\s+number)\b", re.I
)
_SENSITIVE_GOAL_RE = re.compile(
    r"\b(?:password|passwd|passcode|passphrase|otp|2fa|mfa|token|secret|api[- ]?key|"
    r"cvv|cvc|security\s+code|card\s+number|sort\s+code|account\s+number|ssn|ni\s+number|"
    r"pin\s+(?:code|number)|(?:my|the|your|enter|set|change|reset)\s+pin)\b", re.I
)
_UPPER_PIN_RE = re.compile(r"\bPIN\b")
_CTRL_WS_RE = re.compile(r"[\x00-\x1f\x7f\r\n\t]+")
_ANGLE_TAG_RE = re.compile(r"</?[^>\n]{1,64}>")
_INJECTION_RE = re.compile(
    r"\b(?:ignore\s+(?:all\s+|any\s+)?(?:prior|previous|above|earlier)\s+instructions?|"
    r"disregard\s+(?:all\s+|any\s+)?(?:prior|previous|above)|system\s+prompt|"
    r"you\s+are\s+now|new\s+instructions?|override\s+(?:safety|instructions?|rules?)|"
    r"execute\s+(?:command|shell|bash)|run\s+(?:bash|sh|terminal|command))\b",
    re.I,
)

_STOP = frozenset({
    "a", "an", "the", "to", "of", "in", "on", "at", "for", "and", "or", "my", "me", "i", "it",
    "is", "this", "that", "with", "from", "into", "please", "can", "you", "could", "would",
    "just", "then", "now", "up", "out", "as", "be", "do", "make", "get", "put", "all", "some",
    "one", "its", "by", "are", "was", "were", "will", "your", "our", "their", "need", "want",
})
_QUOTED_RE = re.compile(r"(['\"])(?:\\.|(?!\1).){1,80}\1")
_FILE_RE = re.compile(r"\b[\w.\-]+\.(?:txt|pdf|md|csv|json|png|jpg|jpeg|doc|docx|odt|xlsx|zip|tar|gz|mp3|mp4|py|sh)\b", re.I)
_DATE_RE = re.compile(
    r"\b(?:\d{1,2}[/\-.]\d{1,2}[/\-.]\d{2,4}|\d{4}[/\-.]\d{1,2}[/\-.]\d{1,2}|"
    r"\d{1,2}(?:st|nd|rd|th)?\s+(?:jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)[a-z]*(?:\s+\d{4})?|"
    r"(?:jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)[a-z]*\s+\d{1,2}(?:st|nd|rd|th)?(?:,?\s+\d{4})?)\b", re.I
)
_TIME_RE = re.compile(r"\b\d{1,2}:\d{2}\s*(?:am|pm)?\b", re.I)
_NUM_RE = re.compile(r"\b\d+(?:\.\d+)?\b")
_WORD_RE = re.compile(r"[a-z0-9]{2,}")


def enabled(policy: dict[str, Any] | None = None) -> bool:
    """Opt-in flag: OBUNTU_PILOT_MEMORY=1/0, else policy computer.episodic_memory, default False until A/B decides."""
    env = (os.environ.get("OBUNTU_PILOT_MEMORY") or "").strip().lower()
    if env in ("1", "on", "yes", "true"):
        return True
    if env in ("0", "off", "no", "false"):
        return False
    v = ((policy or {}).get("computer") or {}).get("episodic_memory")
    return bool(v) if isinstance(v, bool) else False


def min_similarity() -> float:
    try:
        return max(0.1, min(0.99, float(os.environ.get("OBUNTU_PILOT_MEMORY_MIN_SIM", DEFAULT_MIN_SIM))))
    except ValueError:
        return DEFAULT_MIN_SIM


def store_dir() -> pathlib.Path:
    override = (os.environ.get("OBUNTU_PILOT_MEMORY_DIR") or "").strip()
    if override:
        return pathlib.Path(override)
    base = os.environ.get("XDG_DATA_HOME") or str(pathlib.Path.home() / ".local" / "share")
    return pathlib.Path(base) / "obuntu" / "pilot-memory"


def store_path(*, create_dir: bool = False) -> pathlib.Path | None:
    d = store_dir()
    if d.is_symlink():
        return None
    if create_dir:
        d.mkdir(parents=True, exist_ok=True)
        try:
            os.chmod(d, 0o700)
        except OSError:
            pass
    p = d / "episodes.jsonl"
    if p.is_symlink():
        return None
    return p


# ------------------------------------------------------------------ hard privacy gate & scrubbing

def _window_block_reason(win: dict[str, Any]) -> str:
    cls = " ".join(str(win.get(k) or "") for k in ("class", "initialClass", "app_id"))
    title = str(win.get("title") or "")
    url = str(win.get("url") or "")
    for label, _core, rx in cloud_guard.BUILTIN:
        if rx.search(cls):
            return f"blocked app ({label})"
    for label, _core, rx in cloud_guard._TITLE_RE:
        if rx.search(title) or rx.search(url):
            return f"blocked window ({label})"
    hay = f"{cls} {title} {url}"
    for label, rx in _EXTRA_BLOCK_RE:
        if rx.search(hay):
            return f"blocked context ({label})"
    return ""


def _text_block_reason(text: str) -> str:
    if not text:
        return ""
    for label, rx in _EXTRA_BLOCK_RE:
        if rx.search(text):
            return f"blocked text ({label})"
    return ""


def _goal_sensitive_reason(goal: str) -> str:
    if not goal:
        return ""
    if _SENSITIVE_GOAL_RE.search(goal) or _UPPER_PIN_RE.search(goal):
        return "sensitive goal text"
    return ""


def text_is_blocked(text: str) -> bool:
    """True if arbitrary text (e.g. typed content before discarding) mentions a blocked app/service."""
    return bool(_text_block_reason(text) or _goal_sensitive_reason(text))


def privacy_block_reason(
    goal: str,
    windows: list[dict[str, Any]] | None = None,
    steps: list[dict[str, Any]] | None = None,
) -> str:
    """Return a non-empty reason if this episode MUST NOT be stored, else ''."""
    why = _text_block_reason(goal) or _goal_sensitive_reason(goal)
    if why:
        return why
    for w in windows or ():
        if isinstance(w, dict):
            why = _window_block_reason(w)
            if why:
                return why
    for st in steps or ():
        if not isinstance(st, dict):
            continue
        if st.get("sensitive"):
            return "sensitive input step"
        for k in ("target", "text", "url", "window"):
            v = str(st.get(k) or "")
            why = _text_block_reason(v)
            if why:
                return why
    return ""


def scrub_text(text: str) -> str:
    """Scrub emails, phones, tokens, card numbers, and personal home paths."""
    s = str(text or "")
    if not s:
        return ""
    try:
        from ai import providers as ap  # type: ignore
        s = ap.redact_text(s)
    except Exception:
        pass
    s = _BEARER_RE.sub("Bearer <SECRET>", s)
    s = _TOKEN_RE.sub("<SECRET>", s)
    s = _CARD_RE.sub("<SECRET>", s)
    s = _EMAIL_RE.sub("<EMAIL>", s)
    s = _PHONE_RE.sub("<PHONE>", s)
    s = _HOME_PATH_RE.sub("~", s)
    return s.strip()


def _sanitize_label(text: str, max_len: int = 48) -> str:
    """Neutralize untrusted screen labels before storing or replaying into later prompts."""
    s = scrub_text(text)
    s = _ANGLE_TAG_RE.sub(" ", s)
    s = s.replace("<", " ").replace(">", " ")
    s = _CTRL_WS_RE.sub(" ", s)
    s = re.sub(r"\s+", " ", s).strip()
    if not s or _INJECTION_RE.search(s) or _SENSITIVE_FIELD_RE.search(s):
        return ""
    return s[:max_len].strip()


def sanitize_steps(steps: list[dict[str, Any]]) -> list[dict[str, Any]]:
    """Keep only durable, scrubbed semantic step fields (never raw pixel coordinates or secrets)."""
    out: list[dict[str, Any]] = []
    for st in (steps or [])[:MAX_STEPS]:
        if not isinstance(st, dict):
            continue
        kind = str(st.get("kind") or st.get("action") or "").strip().lower()
        if not kind or kind in ("wait", "handoff", "escalate", "privacy", "verify"):
            continue
        item: dict[str, Any] = {"kind": kind}
        raw_tgt = str(st.get("target") or "")
        tgt = _sanitize_label(raw_tgt, max_len=48)
        if tgt:
            item["target"] = tgt
        if kind in ("type", "element_type"):
            if st.get("sensitive") or _SENSITIVE_FIELD_RE.search(raw_tgt) or _SENSITIVE_FIELD_RE.search(str(st.get("say") or "")):
                item["text"] = "{{secret}}"
            else:
                # Parameterize literal typed values so personal text never lands in memory
                item["text"] = "{{text}}"
            if st.get("submit"):
                item["submit"] = True
        elif kind == "set":
            val = _sanitize_label(str(st.get("text") or ""), max_len=40)
            if val:
                item["text"] = val
        elif kind == "key":
            keys = _sanitize_label(str(st.get("keys") or st.get("text") or ""), max_len=40)
            if keys:
                item["keys"] = keys
        elif kind == "scroll":
            d = str(st.get("direction") or "down").strip().lower()
            item["direction"] = d if d in ("up", "down", "left", "right") else "down"
        elif kind in ("open_app", "focus_window", "switch_tab", "recipe"):
            val = _sanitize_label(str(st.get("target") or st.get("text") or ""), max_len=48)
            if val:
                item["target"] = val
        elif kind == "open_url":
            url = _sanitize_label(str(st.get("text") or st.get("target") or ""), max_len=80)
            if url:
                item["text"] = url
        elif kind in ("click", "double_click", "right_click", "element_click"):
            if not tgt:
                say = _sanitize_label(str(st.get("say") or ""), max_len=48)
                if say:
                    item["target"] = say
        out.append(item)
    return out


# ------------------------------------------------------------------ S1 + lexical goal embedding

def _normalize_goal_for_embed(goal: str) -> str:
    s = scrub_text(goal)
    s = _QUOTED_RE.sub(" <val> ", s)
    s = _FILE_RE.sub(" <file> ", s)
    s = _DATE_RE.sub(" <date> ", s)
    s = _TIME_RE.sub(" <time> ", s)
    s = _NUM_RE.sub(" <num> ", s)
    return re.sub(r"\s+", " ", s).strip().lower()


def _lex_vector(norm_goal: str) -> list[float]:
    vec = [0.0] * LEX_DIM
    words = [w for w in _WORD_RE.findall(norm_goal) if w not in _STOP and w not in ("val", "file", "date", "time", "num")]
    feats: list[tuple[str, float]] = []
    for w in words:
        feats.append((f"w:{w}", 1.5))
        if len(w) >= 4:
            for i in range(len(w) - 2):
                feats.append((f"g:{w[i:i+3]}", 0.5))
    for a, b in zip(words, words[1:]):
        feats.append((f"b:{a}_{b}", 1.2))
    for tok, weight in feats:
        h = int.from_bytes(hashlib.blake2b(tok.encode("utf-8"), digest_size=4).digest(), "little")
        idx = h % LEX_DIM
        sign = 1.0 if ((h >> 8) & 1) == 0 else -1.0
        vec[idx] += sign * weight
    norm = math.sqrt(sum(v * v for v in vec))
    if norm > 0:
        vec = [round(v / norm, 5) for v in vec]
    return vec


def _s1_features(goal: str) -> dict[str, float]:
    """Optional ~0.9 ms CPU semantic features from the local obuntu-s1 daemon; {} if unavailable."""
    try:
        from voice import s1 as _s1  # type: ignore
        m = _s1.shared()
        if m is None:
            return {}
        pred = m.classify(goal)
        if not isinstance(pred, dict):
            return {}
        feats: dict[str, float] = {}
        for key in ("route", "job", "intent"):
            obj = pred.get(key)
            if isinstance(obj, dict) and obj.get("label"):
                p = float(obj.get("p") or 0.0)
                if p >= 0.05:
                    feats[f"{key}:{obj['label']}"] = round(p, 4)
        for alt in (pred.get("alternatives") or [])[:3]:
            if isinstance(alt, dict) and alt.get("label"):
                p = float(alt.get("p") or 0.0)
                if p >= 0.05:
                    feats[f"intent:{alt['label']}"] = max(feats.get(f"intent:{alt['label']}", 0.0), round(p, 4))
        return feats
    except Exception:
        return {}


def embed_goal(goal: str, *, use_s1: bool = True) -> dict[str, Any]:
    norm = _normalize_goal_for_embed(goal)
    return {
        "lex": _lex_vector(norm),
        "s1": _s1_features(scrub_text(goal)) if use_s1 else {},
    }


def _dense_cos(a: list[float], b: list[float]) -> float:
    if not a or not b or len(a) != len(b):
        return 0.0
    dot = sum(x * y for x, y in zip(a, b))
    na = math.sqrt(sum(x * x for x in a))
    nb = math.sqrt(sum(y * y for y in b))
    return dot / (na * nb) if na > 0 and nb > 0 else 0.0


def _sparse_cos(a: dict[str, float], b: dict[str, float]) -> float:
    if not a or not b:
        return 0.0
    dot = sum(v * b[k] for k, v in a.items() if k in b)
    na = math.sqrt(sum(v * v for v in a.values()))
    nb = math.sqrt(sum(v * v for v in b.values()))
    return dot / (na * nb) if na > 0 and nb > 0 else 0.0


def similarity(a: dict[str, Any], b: dict[str, Any]) -> float:
    """Hybrid S1 + lexical cosine similarity in [0, 1].

    For `route:act` OS commands, S1's 762-intent head captures paraphrases strongly (55% weight).
    For multi-step UI tasks (`route:pilot`, `intent:none`), S1 maps every UI task to the same
    route, so lexical/trigram similarity carries 85% weight to prevent cross-family false hits.
    """
    lex = max(0.0, _dense_cos(a.get("lex") or [], b.get("lex") or []))
    sa, sb = a.get("s1") or {}, b.get("s1") or {}
    if not sa or not sb:
        return lex
    s1_sim = max(0.0, _sparse_cos(sa, sb))
    both_act = float(sa.get("route:act", 0.0)) >= 0.5 and float(sb.get("route:act", 0.0)) >= 0.5
    if both_act:
        return 0.55 * s1_sim + 0.45 * lex
    return 0.15 * s1_sim + 0.85 * lex


# ------------------------------------------------------------------ persistence & retrieval

def load_episodes() -> list[dict[str, Any]]:
    p = store_path(create_dir=False)
    if p is None or not p.is_file():
        return []
    out: list[dict[str, Any]] = []
    try:
        for line in p.read_text(encoding="utf-8").splitlines():
            if not line.strip():
                continue
            row = json.loads(line)
            if isinstance(row, dict) and row.get("schema") == SCHEMA and isinstance(row.get("steps"), list):
                out.append(row)
    except (OSError, ValueError):
        return []
    return out


def _write_episodes(rows: list[dict[str, Any]]) -> bool:
    p = store_path(create_dir=True)
    if p is None:
        return False
    tmp = p.with_suffix(f".{os.getpid()}.tmp")
    flags = os.O_WRONLY | os.O_CREAT | os.O_TRUNC | getattr(os, "O_NOFOLLOW", 0)
    fd = os.open(tmp, flags, 0o600)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as f:
            for r in rows[-MAX_EPISODES:]:
                f.write(json.dumps(r, separators=(",", ":")) + "\n")
    except Exception:
        tmp.unlink(missing_ok=True)
        return False
    os.replace(tmp, p)
    return True


def record_episode(
    goal: str,
    steps: list[dict[str, Any]],
    *,
    windows: list[dict[str, Any]] | None = None,
    use_s1: bool = True,
) -> tuple[bool, str]:
    """Store a successful episode if it passes the hard privacy gate. Returns (stored, reason)."""
    why = privacy_block_reason(goal, windows=windows, steps=steps)
    if why:
        return False, why
    clean_steps = sanitize_steps(steps)
    if not clean_steps:
        return False, "no recordable steps"
    clean_goal = scrub_text(goal)[:200]
    if not clean_goal:
        return False, "empty goal"
    # Double-check scrubbed goal too
    why2 = _text_block_reason(clean_goal)
    if why2:
        return False, why2
    emb = embed_goal(clean_goal, use_s1=use_s1)
    row = {
        "schema": SCHEMA,
        "ts": int(time.time()),
        "goal": clean_goal,
        "goal_norm": _normalize_goal_for_embed(clean_goal),
        "emb": emb,
        "steps": clean_steps,
    }
    rows = load_episodes()
    # Replace an exact duplicate normalized goal so the freshest successful trace wins
    rows = [r for r in rows if r.get("goal_norm") != row["goal_norm"]]
    rows.append(row)
    if not _write_episodes(rows):
        return False, "store write failed"
    return True, "stored"


def retrieve(
    goal: str,
    *,
    min_sim: float | None = None,
    use_s1: bool = True,
) -> tuple[dict[str, Any] | None, float]:
    """Return (best_episode, similarity) if above threshold and goal is not privacy-blocked, else (None, 0.0)."""
    if privacy_block_reason(goal):
        return None, 0.0
    rows = load_episodes()
    if not rows:
        return None, 0.0
    thresh = min_similarity() if min_sim is None else float(min_sim)
    q_emb = embed_goal(goal, use_s1=use_s1)
    best: dict[str, Any] | None = None
    best_sim = 0.0
    for r in rows:
        emb = r.get("emb")
        if not isinstance(emb, dict):
            continue
        sim = similarity(q_emb, emb)
        if sim > best_sim:
            best_sim = sim
            best = r
    if best is not None and best_sim >= thresh:
        return best, round(best_sim, 3)
    return None, round(best_sim, 3)


def format_hint(episode: dict[str, Any], *, max_chars: int = 380) -> str:
    """Compact semantic action sequence hint for the planner prompt."""
    steps = episode.get("steps") or []
    parts: list[str] = []
    for i, st in enumerate(steps[:12], 1):
        k = _sanitize_label(str(st.get("kind") or ""), max_len=24)
        if not k:
            continue
        tgt = _sanitize_label(str(st.get("target") or ""), max_len=48)
        txt = _sanitize_label(str(st.get("text") or st.get("keys") or st.get("direction") or ""), max_len=48)
        if k in ("type", "element_type"):
            piece = f"{i}. type into '{tgt}'" if tgt else f"{i}. type"
            if st.get("submit"):
                piece += " + Enter"
        elif k == "set" and tgt:
            piece = f"{i}. set {tgt}={txt}" if txt else f"{i}. set {tgt}"
        elif k == "key" and txt:
            piece = f"{i}. key {txt}"
        elif k == "scroll":
            piece = f"{i}. scroll {txt or 'down'}"
        elif tgt:
            piece = f"{i}. {k} '{tgt}'"
        elif txt:
            piece = f"{i}. {k} '{txt}'"
        else:
            piece = f"{i}. {k}"
        parts.append(piece)
    hint = " ; ".join(parts)
    if len(hint) > max_chars:
        hint = hint[: max_chars - 3].rstrip() + "..."
    return hint


def clear_memory() -> bool:
    p = store_path(create_dir=False)
    if p is None:
        return False
    try:
        p.unlink(missing_ok=True)
        return True
    except OSError:
        return False
