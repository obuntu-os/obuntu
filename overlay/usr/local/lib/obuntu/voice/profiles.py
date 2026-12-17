"""Obuntu Voice profiles: several people, each recognised by voice and answered their way.

Store (private: folders 0700, files 0600, never uploaded):
  ~/.local/share/obuntu/voice-profiles/<id>/
     profile.json     {id, display_name, created, role: owner|member|guest,
                       respond: {address_as, style: short|friendly|detailed, language},
                       permissions: {allow_sensitive, allow_pilot, allow_settings},
                       asr: {vocab: [...], adapter: path|null}, enrolled: bool}
     embeddings.json  {"model": "...", "vectors": [[...256 floats], ...], "mean": [...],
                       "self_mean": x, "self_std": y}   (from the enrolment takes)
     enrol/           prompts.jsonl, takes.jsonl, recordings/<prompt>.wav (voice/enrol.py)
     tune/            speech-recognition tuning (voice/tune_asr.py), adapters/<ts>/, status.json
The first profile created is the owner. "Delete this voice" (delete()) wipes the folder.

Who is speaking: identify(embedding) compares the phrase's speaker embedding (voice/speaker.py)
with each enrolled profile's mean embedding (cosine). The best match is accepted only when its
score clears that profile's threshold (calibrated at enrolment: self-score mean - 3 std, kept
between THRESHOLD_MIN and THRESHOLD_MAX) and beats the runner-up by MARGIN. Anything else is
an unknown speaker, who gets guest behaviour.

Permissions: requests from the owner always run. Others (members per their switches, guests,
unknown voices) need the owner's OK for sensitive actions (send / buy / post / delete), Pilot
tasks and settings changes: check() says "allow" or "approve" (the voice pill shows an approval
card; declined or ignored = not done, with a clear message). With no profiles at all, or no
speaker model, nothing is gated: Obuntu Voice works exactly as before.

The current speaker is published for Pilot / the planner in $XDG_RUNTIME_DIR/obuntu/voice-speaker.json
    {id, display_name, address_as, role, p, known, style, language, permissions, ts}
Pure stdlib (no numpy): tests use synthetic embeddings and a fake backend.
"""
from __future__ import annotations

import json
import math
import os
import pathlib
import re
import secrets
import shutil
import threading
import time

ROOT = pathlib.Path(os.environ.get("XDG_DATA_HOME", str(pathlib.Path.home() / ".local/share"))) / "obuntu/voice-profiles"
RUNTIME = pathlib.Path(os.environ.get("XDG_RUNTIME_DIR", "/tmp")) / "obuntu"
SPEAKER_FILE = RUNTIME / "voice-speaker.json"

ROLES = ("owner", "member", "guest")
STYLES = ("short", "friendly", "detailed")
PERMS = ("allow_sensitive", "allow_pilot", "allow_settings")
DEFAULT_PERMS = {
    "owner": {"allow_sensitive": True, "allow_pilot": True, "allow_settings": True},
    "member": {"allow_sensitive": False, "allow_pilot": True, "allow_settings": True},
    "guest": {"allow_sensitive": False, "allow_pilot": False, "allow_settings": False},
}
THRESHOLD = 0.45            # default cosine threshold (WeSpeaker ResNet34, 1-4 s phrases)
THRESHOLD_MIN = 0.40
THRESHOLD_MAX = 0.60
MARGIN = 0.08               # best match must beat the runner-up by this much
MIN_EMBEDDINGS = 3          # enrolment takes needed before a profile is used for recognition
_ID_RE = re.compile(r"^[a-z0-9][a-z0-9-]{0,40}$")
_lock = threading.RLock()

# Test hook / alternative embedder: an object with .embed(float_audio) -> list[float] | None.
# None = voice/speaker.py's ONNX backend.
BACKEND = None


# ---------------------------------------------------------------- files
def _private_dir(p: pathlib.Path) -> pathlib.Path:
    if p.is_symlink():
        raise PermissionError(f"{p} is a symlink")
    p.mkdir(parents=True, exist_ok=True)
    os.chmod(p, 0o700)
    return p


def _write_json(path: pathlib.Path, data) -> None:
    tmp = path.with_name(f".{path.name}.{os.getpid()}.{threading.get_ident()}.tmp")
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC | getattr(os, "O_NOFOLLOW", 0), 0o600)
    with os.fdopen(fd, "w", encoding="utf-8") as f:
        json.dump(data, f, ensure_ascii=False, indent=1)
    os.chmod(tmp, 0o600)
    os.replace(tmp, path)


def _read_json(path: pathlib.Path, default=None):
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return default


def profile_dir(pid: str) -> pathlib.Path:
    if not _ID_RE.match(pid or ""):
        raise KeyError(f"no voice profile {pid!r}")
    return ROOT / pid


def _slug(name: str) -> str:
    s = re.sub(r"[^a-z0-9]+", "-", name.lower()).strip("-")[:24] or "voice"
    return s


# ---------------------------------------------------------------- CRUD
def list_profiles() -> list[dict]:
    out = []
    if ROOT.is_dir():
        for d in sorted(ROOT.iterdir()):
            p = _read_json(d / "profile.json") if d.is_dir() and not d.is_symlink() else None
            if isinstance(p, dict) and p.get("id") == d.name:
                out.append(_normalise(p))
    out.sort(key=lambda p: (ROLES.index(p["role"]), p.get("created", 0)))
    return out


def get(pid: str) -> dict:
    p = _read_json(profile_dir(pid) / "profile.json")
    if not isinstance(p, dict):
        raise KeyError(f"no voice profile {pid!r}")
    return _normalise(p)


def _clean_corrections(c) -> dict:
    """{"how it was heard": "what was said"}: learned by light tuning (voice/tune_light.py)."""
    if not isinstance(c, dict):
        return {}
    out = {}
    for k, v in c.items():
        k, v = " ".join(str(k).lower().split())[:60], " ".join(str(v).split())[:60]
        if k and v and k != v.lower():
            out[k] = v
    return dict(list(out.items())[:200])


def apply_corrections(text: str, corrections: dict | None) -> str:
    """Whole-word, case-insensitive replacements; longest phrase first."""
    import re
    for k in sorted((corrections or {}), key=len, reverse=True):
        text = re.sub(r"(?<![\w'])" + re.escape(k) + r"(?![\w'])", lambda _m, v=corrections[k]: v, text, flags=re.I)
    return text


def _normalise(p: dict) -> dict:
    role = p.get("role") if p.get("role") in ROLES else "guest"
    resp = p.get("respond") if isinstance(p.get("respond"), dict) else {}
    perms = dict(DEFAULT_PERMS[role])
    if role != "owner" and isinstance(p.get("permissions"), dict):
        perms.update({k: bool(v) for k, v in p["permissions"].items() if k in PERMS})
    asr = p.get("asr") if isinstance(p.get("asr"), dict) else {}
    return {
        "id": p["id"], "display_name": str(p.get("display_name") or p["id"])[:40], "created": p.get("created", 0),
        "role": role,
        "respond": {"address_as": str(resp.get("address_as") or "")[:40],
                    "style": resp.get("style") if resp.get("style") in STYLES else "short",
                    "language": str(resp.get("language") or "auto")[:12]},
        "permissions": perms,
        "asr": {"vocab": [str(w)[:80] for w in (asr.get("vocab") or []) if str(w).strip()][:200],
                "adapter": asr.get("adapter") or None,
                "corrections": _clean_corrections(asr.get("corrections"))},
        "enrolled": bool(p.get("enrolled")),
    }


def _save(p: dict) -> dict:
    p = _normalise(p)
    d = _private_dir(_private_dir(ROOT) / p["id"])
    _write_json(d / "profile.json", p)
    return p


def create(display_name: str, role: str | None = None) -> dict:
    """New profile. The first one is always the owner; later ones default to member."""
    name = " ".join(str(display_name or "").split())[:40]
    if not name:
        raise ValueError("give the voice a name")
    with _lock:
        existing = list_profiles()
        if any(p["display_name"].lower() == name.lower() for p in existing):
            raise ValueError(f"there is already a voice called {name}")
        if not any(p["role"] == "owner" for p in existing):
            role = "owner"
        role = role or "member"
        if role not in ROLES:
            raise ValueError(f"role must be one of: {', '.join(ROLES)}")
        base = _slug(name)
        pid = base
        while (ROOT / pid).exists():
            pid = f"{base}-{secrets.token_hex(2)}"
        return _save({"id": pid, "display_name": name, "created": time.time(), "role": role,
                      "respond": {"address_as": name.split()[0], "style": "short", "language": "auto"},
                      "permissions": dict(DEFAULT_PERMS[role]), "asr": {"vocab": [], "adapter": None},
                      "enrolled": False})


def _bool(v) -> bool:
    if isinstance(v, bool):
        return v
    s = str(v).strip().lower()
    if s in ("1", "true", "on", "yes"):
        return True
    if s in ("0", "false", "off", "no"):
        return False
    raise ValueError("takes on/off")


SETTABLE = ("display_name", "name", "role", "address_as", "style", "language", "vocab", "adapter", *PERMS)


def update(pid: str, **changes) -> dict:
    """Change some fields. Keys: name/display_name, role, address_as, style, language,
    vocab (list or comma text), allow_sensitive, allow_pilot, allow_settings, adapter."""
    with _lock:
        p = get(pid)
        for k, v in changes.items():
            if k in ("name", "display_name"):
                name = " ".join(str(v).split())[:40]
                if not name:
                    raise ValueError("the name can't be empty")
                if any(o["id"] != pid and o["display_name"].lower() == name.lower() for o in list_profiles()):
                    raise ValueError(f"there is already a voice called {name}")
                p["display_name"] = name
            elif k == "role":
                if v not in ROLES:
                    raise ValueError(f"role must be one of: {', '.join(ROLES)}")
                if p["role"] == "owner" and v != "owner" and \
                        not any(o["role"] == "owner" and o["id"] != pid for o in list_profiles()):
                    raise ValueError("there must always be an owner: make someone else the owner first")
                if v != p["role"]:
                    p["permissions"] = dict(DEFAULT_PERMS[v])
                p["role"] = v
            elif k == "address_as":
                p["respond"]["address_as"] = " ".join(str(v).split())[:40]
            elif k == "style":
                if v not in STYLES:
                    raise ValueError(f"style must be one of: {', '.join(STYLES)}")
                p["respond"]["style"] = v
            elif k == "language":
                v = str(v).strip() or "auto"
                if not re.fullmatch(r"auto|[a-z]{2,3}(?:-[A-Za-z]{2,4})?", v):
                    raise ValueError("language must be auto or a code like en, de, pt-BR")
                p["respond"]["language"] = v
            elif k == "vocab":
                words = v if isinstance(v, list) else str(v).split(",")
                p["asr"]["vocab"] = [" ".join(str(w).split())[:80] for w in words if str(w).strip()][:200]
            elif k == "corrections":
                p["asr"]["corrections"] = _clean_corrections(v)
            elif k == "adapter":
                p["asr"]["adapter"] = str(v) if v else None
            elif k in PERMS:
                if p["role"] == "owner":
                    raise ValueError("the owner can always do everything")
                p["permissions"][k] = _bool(v)
            elif k == "enrolled":
                p["enrolled"] = bool(v)
            else:
                raise KeyError(f"unknown field {k!r} (known: {', '.join(SETTABLE)})")
        return _save(p)


def delete(pid: str) -> bool:
    """'Delete this voice': profile, embeddings, recordings, tuned model: everything."""
    with _lock:
        d = profile_dir(pid)
        if not d.exists() and not d.is_symlink():
            return False
        p = _read_json(d / "profile.json") or {}
        if p.get("role") == "owner" and any(o["id"] != pid for o in list_profiles()) \
                and not any(o["role"] == "owner" and o["id"] != pid for o in list_profiles()):
            # deleting the only owner while others remain: the oldest member becomes the owner
            rest = [o for o in list_profiles() if o["id"] != pid]
            rest.sort(key=lambda o: (o["role"] != "member", o.get("created", 0)))
            heir = rest[0]
            heir["role"], heir["permissions"] = "owner", dict(DEFAULT_PERMS["owner"])
            _save(heir)
        if d.is_symlink():
            d.unlink()
        else:
            shutil.rmtree(d)
        cur = _read_json(SPEAKER_FILE) or {}
        if cur.get("id") == pid:
            clear_speaker()
        _mean_cache.clear()
        return True


# ---------------------------------------------------------------- embeddings
def cosine(a, b) -> float:
    dot = sum(x * y for x, y in zip(a, b))
    na = math.sqrt(sum(x * x for x in a)) or 1.0
    nb = math.sqrt(sum(y * y for y in b)) or 1.0
    return dot / (na * nb)


def _unit(v):
    n = math.sqrt(sum(x * x for x in v)) or 1.0
    return [x / n for x in v]


def mean_vector(vectors: list) -> list[float]:
    if not vectors:
        return []
    n = len(vectors[0])
    return _unit([sum(v[i] for v in vectors) / len(vectors) for i in range(n)])


def set_embeddings(pid: str, vectors: list, model: str = "") -> dict:
    """Store enrolment embeddings, their mean and the self-similarity used for calibration."""
    vectors = [_unit([float(x) for x in v]) for v in vectors if v]
    if not vectors:
        raise ValueError("no usable recordings")
    m = mean_vector(vectors)
    selfs = [cosine(v, m) for v in vectors]
    mu = sum(selfs) / len(selfs)
    sd = math.sqrt(sum((s - mu) ** 2 for s in selfs) / len(selfs))
    data = {"model": model, "vectors": vectors, "mean": m, "self_mean": round(mu, 4), "self_std": round(sd, 4),
            "updated": time.time()}
    with _lock:
        _write_json(_private_dir(profile_dir(pid)) / "embeddings.json", data)
        _mean_cache.clear()
    return {"count": len(vectors), "threshold": round(threshold_for(data), 3), "self_mean": data["self_mean"]}


def embeddings(pid: str) -> dict:
    d = _read_json(profile_dir(pid) / "embeddings.json", {})
    return d if isinstance(d, dict) else {}


def threshold_for(emb: dict) -> float:
    mu, sd = emb.get("self_mean"), emb.get("self_std")
    if mu is None or sd is None:
        return THRESHOLD
    # Enrolment crops are a little cleaner than live phrases: the threshold sits well below the
    # self-similarity, never above THRESHOLD_MAX nor below THRESHOLD_MIN.
    return max(THRESHOLD_MIN, min(THRESHOLD_MAX, THRESHOLD, float(mu) - 3.0 * float(sd)))


_mean_cache: dict = {}


def enrolled_means() -> list[tuple[dict, list[float], float]]:
    """(profile, mean embedding, threshold) for every profile with enough enrolment takes."""
    key = tuple((p["id"], (ROOT / p["id"] / "embeddings.json").stat().st_mtime if (ROOT / p["id"] / "embeddings.json").exists() else 0,
                 (ROOT / p["id"] / "profile.json").stat().st_mtime) for p in list_profiles())
    if _mean_cache.get("key") == key:
        return _mean_cache["val"]
    out = []
    for p in list_profiles():
        e = embeddings(p["id"])
        if len(e.get("vectors") or []) >= MIN_EMBEDDINGS and e.get("mean"):
            out.append((p, e["mean"], threshold_for(e)))
    _mean_cache.update(key=key, val=out)
    return out


def active() -> bool:
    """Speaker recognition is in use: someone is enrolled, it isn't switched off and the model runs."""
    try:
        from voice import store as vs
        if vs.get("speaker_id") is False:
            return False
    except Exception:  # noqa: BLE001
        pass
    # no speaker model / onnxruntime here: recognition is off and nothing is gated (works as before)
    return bool(enrolled_means()) and bool(backend_status().get("available"))


def unknown(score: float = 0.0, reason: str = "unknown voice") -> dict:
    return {"id": "", "display_name": "", "address_as": "", "role": "guest", "known": False, "p": 0.0,
            "score": round(score, 3), "margin": 0.0, "reason": reason,
            "style": "short", "language": "auto", "permissions": dict(DEFAULT_PERMS["guest"])}


def _speaker_from(p: dict, score: float, margin: float, thr: float) -> dict:
    prob = 1.0 / (1.0 + math.exp(-(score - thr) / 0.04))
    return {"id": p["id"], "display_name": p["display_name"], "address_as": p["respond"]["address_as"] or p["display_name"],
            "role": p["role"], "known": True, "p": round(prob, 3), "score": round(score, 3), "margin": round(margin, 3),
            "reason": "", "style": p["respond"]["style"], "language": p["respond"]["language"],
            "permissions": dict(p["permissions"]), "vocab": list(p["asr"]["vocab"]), "adapter": p["asr"]["adapter"],
            "corrections": dict(p["asr"].get("corrections") or {})}


def identify(embedding, candidates: list | None = None, margin: float = MARGIN) -> dict:
    """Best matching profile for one embedding, or an unknown speaker (guest behaviour)."""
    cands = enrolled_means() if candidates is None else candidates
    if not embedding or not cands:
        return unknown(reason="no voices enrolled" if not cands else "too short to recognise")
    scored = sorted(((cosine(embedding, m), p, thr) for p, m, thr in cands), key=lambda x: -x[0])
    best, p, thr = scored[0]
    second = scored[1][0] if len(scored) > 1 else -1.0
    if best < thr:
        return unknown(best, "voice not recognised")
    if best - second < margin:
        return unknown(best, f"sounds like {p['display_name']} or {scored[1][1]['display_name']}: not sure")
    return _speaker_from(p, best, best - second, thr)


def embed_pcm(pcm: bytes):
    """Speaker embedding of 16 kHz s16 mono audio; None when unavailable or too short."""
    b = BACKEND
    if b is None:
        from voice import speaker as sp
        b = sp.backend()
        if b is None:
            return None
        audio = sp.pcm_to_float(pcm)
    else:
        audio = pcm
    try:
        return b.embed(audio)
    except Exception:  # noqa: BLE001
        return None


def backend_status() -> dict:
    if BACKEND is not None:
        return {"available": True, "model": getattr(BACKEND, "name", "test backend"), "path": "", "reason": ""}
    try:
        from voice import speaker as sp
        return sp.status()
    except Exception as e:  # noqa: BLE001
        return {"available": False, "model": "", "path": "", "reason": str(e)[:200]}


class Tracker:
    """Per-session speaker tracking: identify each phrase (cheap), keep the last confident
    answer for phrases too short to recognise. Several people in one session are fine."""

    def __init__(self):
        self.current: dict | None = None
        self.on = active()

    def phrase(self, pcm: bytes) -> dict | None:
        if not self.on:
            return None
        emb = embed_pcm(pcm)
        if emb is None:
            if self.current is None:
                self.current = unknown(reason="too short to recognise")
            return self.current
        self.current = identify(emb)
        publish(self.current)
        return self.current


# ---------------------------------------------------------------- permissions
SENSITIVE_RE = re.compile(
    r"\b(?:send|sends|sending|e-?mail|message|messages|text|reply|respond|dm|whatsapp|post|publish|tweet|share|upload|"
    r"buy|purchase|order|pay|payment|checkout|check out|transfer|donate|subscribe|book|"
    r"delete|remove|erase|wipe|uninstall|format|empty (?:the )?(?:trash|bin)|discard|unsubscribe|cancel my)\b", re.I)
SETTINGS_ARGV = {"obuntu-theme-set", "obuntu-toggle", "bluetoothctl", "nmcli", "obuntu-notify-ctl", "systemctl",
                 "obuntu-settings", "obuntu-bar", "hyprctl-keyword", "powerprofilesctl", "tailscale"}
NEEDS_TEXT = {"sensitive": "send, buy, post or delete things", "pilot": "start Pilot tasks",
              "settings": "change settings"}


def categories(route: dict) -> list[str]:
    """What a command route would do, for the permission check: sensitive / pilot / settings."""
    if (route or {}).get("kind") != "command":
        return []
    a = route.get("action") or {}
    payload = str(route.get("payload") or "")
    out = []
    if a.get("type") == "quick":
        argv = [str(x) for x in a.get("argv") or []]
        if argv and (argv[0] in SETTINGS_ARGV or (argv[:2] == ["hyprctl", "keyword"])):
            out.append("settings")
        if argv[:2] == ["obuntu-ai", "threads"]:
            out.append("pilot")
        if SENSITIVE_RE.search(payload) and argv and argv[0] not in ("wpctl", "playerctl", "obuntu-osd", "hyprctl"):
            out.append("sensitive")
        return out
    if a.get("type") == "ask":
        return []
    out.append("pilot")
    if SENSITIVE_RE.search(str(a.get("goal") or payload)):
        out.append("sensitive")
    if re.search(r"\b(?:setting|settings|wi-?fi|bluetooth|vpn|password|account|theme|dark mode|update|install)\b", payload, re.I):
        out.append("settings")
    return out


def check(speaker: dict | None, route: dict) -> dict:
    """{"decision": "allow" | "approve", "needs": [...], "message": "..."}.
    speaker None = recognition not in use: never gated."""
    cats = categories(route)
    if speaker is None or not cats:
        return {"decision": "allow", "needs": [], "message": ""}
    if speaker.get("known") and speaker.get("role") == "owner":
        return {"decision": "allow", "needs": [], "message": ""}
    perms = speaker.get("permissions") or DEFAULT_PERMS["guest"]
    if not speaker.get("known"):
        perms = DEFAULT_PERMS["guest"]
    needs = [c for c in cats if not perms.get(f"allow_{c}")]
    if not needs:
        return {"decision": "allow", "needs": [], "message": ""}
    who = speaker.get("display_name") if speaker.get("known") else "This voice"
    what = " or ".join(NEEDS_TEXT[c] for c in needs)
    return {"decision": "approve", "needs": needs,
            "message": f"{who} needs the owner's OK to {what}"}


STOP_ONLY_RE = re.compile(r"^(?:(?:hey |ok(?:ay)? )?obuntu[, ]+)?(?:stop|stop it|stop that|stop now|please stop|stop please)[.! ]*$", re.I)


def may_amend(speaker: dict | None, task_owner: dict | None, text: str = "") -> bool:
    """May this speaker change or cancel a running Pilot task? Anyone may say "stop". The owner
    may change any task; others only the task they asked for themselves."""
    if speaker is None or task_owner is None or STOP_ONLY_RE.match((text or "").strip()):
        return True
    if speaker.get("known") and speaker.get("role") == "owner":
        return True
    return (speaker.get("id") or "") == (task_owner.get("id") or "") and \
        bool(speaker.get("known")) == bool(task_owner.get("known"))


TASK_OWNER_FILE = RUNTIME / "voice-task-owner.json"


def set_task_owner(speaker: dict | None) -> None:
    """Remember who asked for the Pilot task voice just started (for may_amend)."""
    if speaker is None:
        try:
            TASK_OWNER_FILE.unlink()
        except OSError:
            pass
        return
    try:
        RUNTIME.mkdir(parents=True, exist_ok=True)
        _write_json(TASK_OWNER_FILE, {"id": speaker.get("id") or "", "known": bool(speaker.get("known")),
                                      "display_name": speaker.get("display_name") or "", "ts": time.time()})
    except OSError:
        pass


def task_owner(max_age: float = 4 * 3600) -> dict | None:
    d = _read_json(TASK_OWNER_FILE)
    if not isinstance(d, dict) or time.time() - float(d.get("ts") or 0) > max_age:
        return None
    return d


def resolve(claim: dict | None) -> dict | None:
    """Turn a speaker claimed by the wake listener ({id, score, margin, p}) into the full speaker,
    read again from disk: permissions always come from the profile, never from the message."""
    if not isinstance(claim, dict):
        return None
    pid = str(claim.get("id") or "")
    score = float(claim.get("score") or 0.0)
    if pid:
        try:
            p = get(pid)
        except KeyError:
            return unknown(score, "voice not recognised")
        thr = next((t for q, _m, t in enrolled_means() if q["id"] == pid), THRESHOLD)
        return _speaker_from(p, score, float(claim.get("margin") or 0.0), thr)
    return unknown(score, str(claim.get("reason") or "voice not recognised"))


def owner_name() -> str:
    o = next((p for p in list_profiles() if p["role"] == "owner"), None)
    return o["display_name"] if o else "the owner"


# ---------------------------------------------------------------- approvals (owner's OK)
class Approval:
    """One pending owner approval. The voice pill shows a card with a random token; Approve
    is pointer-only (obuntu-voice approve TOKEN), or the owner's recognised voice saying
    "approve" / "yes, go ahead"."""

    def __init__(self, speaker: dict, route: dict, message: str):
        self.token = secrets.token_hex(16)
        self.speaker = speaker
        self.route = route
        self.message = message
        self.event = threading.Event()
        self.decision = ""

    def decide(self, decision: str) -> None:
        if not self.event.is_set():
            self.decision = decision
            self.event.set()

    def wait(self, timeout: float) -> str:
        self.event.wait(timeout)
        return self.decision or "timeout"


APPROVE_RE = re.compile(r"^(?:yes|yeah|yep|ok(?:ay)?|sure|approve[d]?|go ahead|allow(?: it)?|do it|that'?s fine)"
                        r"(?:[ ,]+(?:go ahead|approve[d]?|do it|please|that'?s fine|it'?s fine))*[.! ]*$", re.I)
DENY_RE = re.compile(r"^(?:no|nope|don'?t|deny|denied|decline|cancel(?: that)?|stop|not now|no way)(?:[ ,]+\w+)*[.! ]*$", re.I)


def spoken_decision(text: str, speaker: dict | None, min_p: float = 0.9) -> str:
    """'approve' / 'deny' when the owner's recognised voice answers a pending approval, else ''."""
    from voice import router as vr
    _w, rest = vr.strip_wake(text or "")
    t = (rest or text or "").strip()
    if not speaker or not speaker.get("known") or speaker.get("role") != "owner" or float(speaker.get("p") or 0) < min_p:
        return ""
    if APPROVE_RE.match(t):
        return "approve"
    if DENY_RE.match(t):
        return "deny"
    return ""


# ---------------------------------------------------------------- responding
def address(speaker: dict | None) -> str:
    if not speaker or not speaker.get("known"):
        return ""
    return speaker.get("address_as") or speaker.get("display_name") or ""


def personalise(message: str, speaker: dict | None, ok: bool = True, kind: str = "quick") -> str:
    """HUD wording for this person: "Done, Priya", in their style. Unknown voices: unchanged."""
    name = address(speaker)
    msg = (message or "").strip()
    if not name or not msg:
        return msg
    style = speaker.get("style") or "short"
    if not ok:
        return f"Sorry {name}: {msg[0].lower() + msg[1:]}" if style != "short" else f"{msg} ({name})"
    if kind == "answer":
        return msg                    # the answer itself was written for them (see persona_prompt)
    if style == "short":
        return f"{msg.rstrip('.')}, {name}" if len(msg) < 40 else msg
    if style == "friendly":
        return f"{msg.rstrip('.')}. All done, {name}!"
    return f"{msg.rstrip('.')}. Done, {name}."


def done_word(speaker: dict | None) -> str:
    name = address(speaker)
    return f"Done, {name}" if name else "Done"


def persona_prompt(speaker: dict | None) -> str:
    """Extra system-prompt line for assistant answers to this person."""
    if not speaker or not speaker.get("known"):
        return ""
    style = speaker.get("style") or "short"
    how = {"short": "Answer in one short sentence.",
           "friendly": "Answer warmly and briefly, like a helpful friend.",
           "detailed": "Give a fuller answer of up to five sentences."}[style]
    lang = speaker.get("language") or "auto"
    lang_line = f" Answer in the language with code '{lang}'." if lang and lang != "auto" else ""
    return f"You are talking to {address(speaker)}. {how}{lang_line}"


def vocab_for(speaker: dict | None) -> list[str]:
    return list((speaker or {}).get("vocab") or [])


# ---------------------------------------------------------------- current speaker (for Pilot / planner)
def publish(speaker: dict | None) -> None:
    """Write $XDG_RUNTIME_DIR/obuntu/voice-speaker.json (0600) for Pilot / the planner."""
    if speaker is None:
        return
    data = {k: speaker.get(k) for k in ("id", "display_name", "address_as", "role", "p", "known", "style",
                                        "language", "permissions")}
    data["ts"] = time.time()
    try:
        _private_dir(RUNTIME) if not RUNTIME.exists() else None
        _write_json(SPEAKER_FILE, data)
    except OSError:
        pass


def current_speaker(max_age: float = 600.0) -> dict | None:
    d = _read_json(SPEAKER_FILE)
    if not isinstance(d, dict) or time.time() - float(d.get("ts") or 0) > max_age:
        return None
    return d


def clear_speaker() -> None:
    try:
        SPEAKER_FILE.unlink()
    except OSError:
        pass


def speaker_env(speaker: dict | None) -> dict:
    """Environment for a Pilot task started by voice: who asked, and whether the owner approved."""
    if not speaker:
        return {}
    return {"OBUNTU_VOICE_SPEAKER": str(SPEAKER_FILE), "OBUNTU_VOICE_SPEAKER_ID": speaker.get("id") or "",
            "OBUNTU_VOICE_SPEAKER_NAME": speaker.get("display_name") or "",
            "OBUNTU_VOICE_SPEAKER_ROLE": (speaker.get("role") or "guest") if speaker.get("known") else "unknown"}


def history_tag(speaker: dict | None) -> dict:
    if not speaker:
        return {}
    return {"speaker": speaker.get("id") or "unknown", "speaker_name": speaker.get("display_name") or "",
            "speaker_p": speaker.get("p", 0.0)}


def view() -> dict:
    """What the Voices panel shows."""
    profs = []
    means = {p["id"]: thr for p, _m, thr in enrolled_means()}
    for p in list_profiles():
        e = embeddings(p["id"])
        try:
            from voice import enrol as en
            prog = en.progress(p["id"])
        except Exception:  # noqa: BLE001
            prog = {"total": 0, "done": 0}
        tune = _read_json(profile_dir(p["id"]) / "tune/status.json", {}) or {}
        profs.append({**p, "samples": len(e.get("vectors") or []), "recognised": p["id"] in means,
                      "threshold": round(means.get(p["id"], 0.0), 3), "progress": prog, "tune": tune})
    return {"profiles": profs, "backend": backend_status(), "owner": owner_name(),
            "speaker": current_speaker(), "active": active()}
