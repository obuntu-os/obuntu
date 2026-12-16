#!/usr/bin/env python3
"""
Obuntu AI orchestrator and harness: pick the best model for a job, given what is
signed in, what the user routed, and how much quota each provider has left.

  choose(job, est_tokens)        -> {provider, model, reason, score, alternatives, excluded}
  rank_candidates(cands, role)   -> reorder ai.providers.build_candidate_chain() output
  run(job, call, est_tokens)     -> call the chosen model; on a rate-limit/quota error retry
                                    once on the next best and record why (a "switch")
  Session                        -> one record per task in ~/.local/state/obuntu/ai-sessions/

Inspired by T3 Code's harness (threads -> runs -> attempts, an append-only event log
with a projected summary, and falling back to another model when a usage window is
exhausted), written from scratch for Obuntu. Pure stdlib.

Everything external is injectable (providers_status, usage, policy, routes) so the
decision logic can be tested without touching the machine.
"""
from __future__ import annotations

import re
import secrets
import time
from typing import Any, Callable

from ai import usage as au

SESSIONS_DIR = au.STATE_DIR / "ai-sessions"
MAX_SESSIONS = 300

# job -> ai.providers role, capability needs and what matters most
JOBS: dict[str, dict[str, Any]] = {
    "fast":      {"role": "fast",     "latency": 3.0, "quality": 0.6},
    "chat":      {"role": "default",  "latency": 1.5, "quality": 1.0},
    "default":   {"role": "default",  "latency": 1.5, "quality": 1.0},
    "summarize": {"role": "fast",     "latency": 2.0, "quality": 0.8},
    "smart":     {"role": "smart",    "latency": 0.5, "quality": 1.3},
    "deep":      {"role": "smart",    "latency": 0.0, "quality": 1.6, "big": True},
    "coding":    {"role": "code",     "latency": 0.5, "quality": 1.4},
    "code":      {"role": "code",     "latency": 0.5, "quality": 1.4},
    "vision":    {"role": "vision",   "latency": 1.0, "quality": 1.0, "vision": True},
    "computer":  {"role": "computer", "latency": 2.0, "quality": 1.0, "vision": True},
    "grounder":  {"role": "grounder", "latency": 2.0, "quality": 0.8, "vision": True},
}
JOB_ALIASES = {"coder": "coding", "programming": "coding", "reason": "deep", "reasoning": "deep",
               "quick": "fast", "ask": "default", "image": "vision", "screen": "computer"}

# Rough quality per provider and job class (0-10). Local models are scored by size.
QUALITY: dict[str, dict[str, float]] = {
    "claude-sub":      {"*": 9.5, "coding": 10, "deep": 10, "fast": 7},
    "codex-sub":       {"*": 9.0, "coding": 10, "deep": 9.5, "fast": 6.5},
    "gemini-sub":      {"*": 8.5, "coding": 8.5, "deep": 9, "fast": 7.5},
    "antigravity-sub": {"*": 8.5, "coding": 9},
    "grok-sub":        {"*": 8.5, "coding": 9, "deep": 9},
    "opencode-sub":    {"*": 7.5, "coding": 8},
    "cursor-sub":      {"*": 7.5, "coding": 8.5},
    "kiro-sub":        {"*": 7.5, "coding": 8},
    "pi-sub":          {"*": 7.0},
    "copilot-sub":     {"*": 7.5, "coding": 8.5},
    "anthropic":       {"*": 9.5, "coding": 10, "deep": 10, "fast": 8.5, "vision": 9},
    "openai":          {"*": 9.0, "coding": 9.5, "fast": 8.5, "vision": 9},
    "gemini":          {"*": 8.5, "fast": 9, "vision": 9},
    "openrouter":      {"*": 8.5},
    "opencode-zen":    {"*": 8.0},
    "xai":             {"*": 8.5},
    "groq":            {"*": 6.5, "fast": 9.5},
    "deepseek":        {"*": 8.0, "coding": 8.5},
    "mistral":         {"*": 7.0},
    "fireworks":       {"*": 7.0},
    "together":        {"*": 7.0},
    "custom":          {"*": 6.0},
}
# Typical time to first answer: 1 = local warm, 2 = HTTP API, 3 = CLI process spawn
LATENCY_CLASS = {"local": 1, "cloud": 2, "subscription": 3}
CRITICAL = 10.0
LOW = 25.0


def _norm_job(job: str) -> str:
    j = (job or "default").lower().strip()
    j = JOB_ALIASES.get(j, j)
    return j if j in JOBS else "default"


def _local_size_b(name: str) -> float | None:
    m = re.search(r"(\d+(?:\.\d+)?)\s*b\b", (name or "").lower().replace("-", " ").replace(":", " "))
    if m:
        return float(m.group(1))
    m = re.search(r"e(\d+)b", (name or "").lower())
    return float(m.group(1)) if m else None


def _local_quality(model: str) -> float:
    b = _local_size_b(model)
    if b is None:
        return 5.5
    for limit, q in ((2, 3.5), (5, 5.0), (10, 6.0), (16, 7.0), (40, 8.0)):
        if b <= limit:
            return q
    return 8.5


def _quality(pid: str, kind: str, job: str, model: str) -> float:
    if kind == "local":
        q = _local_quality(model)
        return q + (0.5 if job == "fast" else 0.0)
    t = QUALITY.get(pid, {"*": 7.0})
    return float(t.get(job, t.get("*", 7.0)))


def _is_vision_model(name: str) -> bool:
    try:
        from ai import providers as ap  # type: ignore
        return ap.is_vision_model_name(name)
    except Exception:
        return bool(re.search(r"vl|vision|llava|gemma3|gemma4|pixtral|minicpm-v|moondream", name or "", re.I))


def _pick_local_model(pinfo: dict[str, Any], job: str, require_vision: bool) -> str:
    want = pinfo.get("model") or "auto"
    models = [m for m in pinfo.get("models") or [] if m]
    if want not in ("auto", "default", "") or not models:
        return want
    if require_vision:
        models = [m for m in models if _is_vision_model(m)] or models
    sized = sorted(models, key=lambda m: _local_size_b(m) or 7.0)
    return sized[0] if job in ("fast", "summarize") else sized[-1]


def _catalog() -> dict[str, Any]:
    try:
        from ai import providers as ap  # type: ignore
        return ap.PROVIDER_CATALOG
    except Exception:
        return {}


def _parse_spec(spec: str) -> tuple[str, str | None]:
    try:
        from ai import providers as ap  # type: ignore
        return ap.parse_target_spec(spec)
    except Exception:
        p, _, m = (spec or "").partition(":")
        return p, (m or None)


def gather_state(local_only: bool | None = None) -> dict[str, Any]:
    """Live inputs: policy, routes and provider readiness from ai.providers (read only)."""
    from ai import providers as ap  # type: ignore
    policy = ap.load_policy()
    mode = str(policy.get("mode", "local")).lower()
    routes = ap.load_user_providers().get("routes", {})
    status = ap.inspect_all_providers(policy, local_only=(mode == "local") if local_only is None else local_only)
    return {"policy": policy, "routes": routes, "providers": status}


def choose(job: str = "default", est_tokens: int = 0, *, require_vision: bool | None = None,
           providers_status: list[dict[str, Any]] | None = None, usage: dict[str, Any] | None = None,
           policy: dict[str, Any] | None = None, routes: dict[str, str] | None = None,
           avoid: set[str] | None = None) -> dict[str, Any]:
    """Pick the best (provider, model) for a job. Returns the choice, a plain-language
    reason, the ranked alternatives and every excluded provider with why."""
    job = _norm_job(job)
    spec = JOBS[job]
    role = spec["role"]
    need_vision = spec.get("vision", False) if require_vision is None else require_vision
    if providers_status is None or policy is None or routes is None:
        st = gather_state()
        providers_status = st["providers"] if providers_status is None else providers_status
        policy = st["policy"] if policy is None else policy
        routes = st["routes"] if routes is None else routes
    usage = usage if usage is not None else au.snapshot()
    umap = {p["id"]: p for p in usage.get("providers", [])}
    mode = str(policy.get("mode", "local")).lower()
    catalog = _catalog()
    avoid = avoid or set()

    route_spec = routes.get(role) or ""
    default_spec = routes.get("default") or ""
    rp, rm = _parse_spec(route_spec) if route_spec else ("", None)
    dp, dm = _parse_spec(default_spec) if default_spec else ("", None)

    cands: list[dict[str, Any]] = []
    excluded: list[dict[str, str]] = []
    for pinfo in providers_status:
        pid = pinfo["id"]
        kind = pinfo.get("kind", "cloud")
        meta = catalog.get(pid, {})
        why = None
        if pid in avoid:
            why = "already failed in this task"
        elif mode == "local" and kind != "local":
            why = "policy is local-only"
        elif not pinfo.get("policy_allowed", True):
            why = "blocked by policy: " + str(pinfo.get("policy_reason") or "").split(". ")[0][:90]
        elif kind == "subscription" and not pinfo.get("installed", True):
            why = "CLI not installed"
        elif kind == "subscription" and not pinfo.get("signed_in", pinfo.get("configured")):
            why = "not signed in"
        elif kind == "subscription" and (umap.get(pid) or {}).get("installed") \
                and (umap.get(pid) or {}).get("signed_in") is False:
            why = "not signed in"      # usage data says signed out: no quota to use
        elif not pinfo.get("ready"):
            why = "not set up" if kind != "local" else "not running / no models"
        elif need_vision and not pinfo.get("supports_vision", meta.get("supports_vision", False)):
            why = "no image input"
        if why:
            excluded.append({"provider": pid, "why": why})
            continue

        # model
        if pid == rp and rm:
            model = rm
        elif pid == dp and dm and not rp:
            model = dm
        elif kind == "local":
            model = _pick_local_model(pinfo, job, need_vision)
        elif job in ("fast", "summarize") and meta.get("fast_model") and pinfo.get("model") == meta.get("default_model"):
            model = meta["fast_model"]
        else:
            model = pinfo.get("model") or meta.get("default_model") or "auto"
        if need_vision and kind == "local" and not _is_vision_model(model):
            excluded.append({"provider": pid, "why": f"local model {model} has no vision"})
            continue

        u = umap.get(pid) or {}
        rem = u.get("remaining_pct")
        if u.get("unlimited") or kind == "local":
            rem = None
        score = _quality(pid, kind, job, model) * 10 * spec["quality"]
        notes: list[str] = []
        if pid == rp:
            score += 35
            notes.append(f"your {role} route")
        elif pid == dp:
            score += 15
            notes.append("your default route")
        lat = LATENCY_CLASS.get(kind, 2)
        score -= lat * 4 * spec["latency"]
        if spec["latency"] >= 2 and kind == "local":
            notes.append("low latency")

        rl = u.get("rate_limited")
        if rl:
            excluded.append({"provider": pid, "why": f"rate-limited: {rl.get('reason')}, resets in "
                                                     f"{au.fmt_duration(rl.get('resets_in'))}"})
            continue
        # A model-scoped window (e.g. Claude's weekly Fable limit) only blocks that model.
        for w in u.get("windows") or []:
            sc = (w.get("scope") or "").lower()
            if sc and sc in (model or "").lower() and (100 if w.get("remaining_pct") is None else w["remaining_pct"]) < CRITICAL:
                rem = 0.0
                notes.append(f"{w['label']} used up")
        last_resort = False
        if rem is not None:
            if rem < CRITICAL:
                last_resort = True
                score -= 200
                notes.append(f"only {rem:.0f}% left")
            elif rem < LOW:
                score -= 25
                notes.append(f"{rem:.0f}% left")
            elif rem < 50:
                score -= 8
                notes.append(f"{rem:.0f}% left")
            else:
                notes.append(f"{rem:.0f}% left" + ("" if u.get("exact") else " est."))
        if est_tokens:
            ok, why_q = au.can_run(pid, est_tokens, usage) if u else (True, "")
            if not ok and not last_resort:
                last_resort = True
                score -= 150
                notes.append(why_q)
            if kind == "local" and est_tokens > 24000 and _local_quality(model) < 8:
                score -= 20
                notes.append("big task for a small local model")
        if spec.get("big") and kind == "local":
            score -= 10
        ob = u.get("obuntu") or {}
        if ob.get("recent_fails", 0) >= 2:
            score -= 15
            notes.append(f"{ob['recent_fails']} recent failures")
        # Mirror ai.providers' hybrid ordering as a gentle preference.
        if mode == "hybrid":
            if role in ("smart", "code", "vision", "computer"):
                score += 5 if kind != "local" else 0
            else:
                score += 10 if kind == "local" else 0
        elif mode == "cloud" and kind != "local":
            score += 5
        cands.append({"provider": pid, "model": model, "kind": kind, "score": round(score, 1),
                      "remaining_pct": rem, "notes": notes, "last_resort": last_resort})

    # When every cloud option is low, local wins on purpose.
    cloud = [c for c in cands if c["kind"] != "local"]
    if cloud and all(c["remaining_pct"] is not None and c["remaining_pct"] < LOW for c in cloud):
        for c in cands:
            if c["kind"] == "local":
                c["score"] += 40
                c["notes"].append("cloud quota low: using local")

    cands.sort(key=lambda c: (c["last_resort"], -c["score"]))
    if not cands:
        return {"job": job, "role": role, "provider": None, "model": None, "score": 0,
                "reason": "no usable model: " + ("; ".join(f"{e['provider']}: {e['why']}" for e in excluded[:6])
                                                 or "nothing configured"),
                "alternatives": [], "excluded": excluded, "mode": mode}
    best = cands[0]
    reason = f"{best['provider']}:{best['model']} for {job}"
    if best["notes"]:
        reason += " (" + ", ".join(best["notes"]) + ")"
    if best["last_resort"]:
        reason += "; last resort, every option is low on quota"
    return {"job": job, "role": role, "provider": best["provider"], "model": best["model"],
            "score": best["score"], "reason": reason, "alternatives": cands[1:], "excluded": excluded,
            "mode": mode, "est_tokens": est_tokens}


def rank_candidates(candidates: list[tuple[str, str | None]], role: str = "default", est_tokens: int = 0,
                    usage: dict[str, Any] | None = None) -> tuple[list[tuple[str, str | None]], list[str]]:
    """Light-touch integration for ai.providers.chat_complete: keep the user's order but
    move rate-limited / nearly exhausted providers to the back. Returns (ordered, notes)."""
    try:
        usage = usage if usage is not None else au.snapshot()
    except Exception:
        return candidates, []
    good, late, notes = [], [], []
    for pid, mdl in candidates:
        ok, why = au.can_run(pid, est_tokens, usage)
        (good if ok else late).append((pid, mdl))
        if not ok:
            notes.append(f"{pid}: {why}")
    return good + late, notes


# ---------------------------------------------------------------------------
# Harness: sessions (one per task) with an append-only event list
# ---------------------------------------------------------------------------

class Session:
    """A task record: id, job, chosen model, attempts, switches, tokens, status.

    Events are appended (created, chosen, attempt, switch, finished); the summary
    fields are a projection of them, rewritten atomically on every event."""

    def __init__(self, job: str, est_tokens: int = 0, source: str = "", sid: str | None = None):
        self.data: dict[str, Any] = {
            "id": sid or time.strftime("%Y%m%d-%H%M%S") + "-" + secrets.token_hex(3),
            "job": _norm_job(job), "source": source, "est_tokens": est_tokens,
            "created": au.iso(time.time()), "updated": None, "status": "running",
            "provider": None, "model": None, "switches": 0, "attempts": 0,
            "tokens": {"in": 0, "out": 0}, "ms": 0, "reason": "", "error": None, "events": [],
        }
        self.event("created", job=self.data["job"], est_tokens=est_tokens)

    @property
    def id(self) -> str:
        return self.data["id"]

    def event(self, kind: str, **kw: Any) -> None:
        self.data["events"].append({"at": au.iso(time.time()), "kind": kind, **kw})
        self.data["updated"] = au.iso(time.time())
        self.save()

    def chosen(self, provider: str, model: str | None, reason: str) -> None:
        self.data.update(provider=provider, model=model, reason=reason)
        self.event("chosen", provider=provider, model=model, reason=reason)

    def attempt(self, provider: str, model: str | None, ok: bool, ms: int, in_tok: int, out_tok: int,
                error_kind: str | None = None) -> None:
        self.data["attempts"] += 1
        self.data["tokens"]["in"] += in_tok
        self.data["tokens"]["out"] += out_tok
        self.data["ms"] += ms
        self.event("attempt", provider=provider, model=model, ok=ok, ms=ms, in_tokens=in_tok,
                   out_tokens=out_tok, error=error_kind)

    def switch(self, frm: str, to: str, why: str) -> None:
        self.data["switches"] += 1
        self.event("switch", frm=frm, to=to, why=why)

    def finish(self, status: str, error: str | None = None) -> None:
        self.data["status"] = status
        self.data["error"] = error
        self.event("finished", status=status, error=error)

    def save(self) -> None:
        au._write_json_atomic(SESSIONS_DIR / f"{self.id}.json", self.data)


def list_sessions(limit: int = 20) -> list[dict[str, Any]]:
    try:
        files = sorted(SESSIONS_DIR.glob("*.json"), key=lambda p: p.stat().st_mtime, reverse=True)
    except OSError:
        return []
    for old in files[MAX_SESSIONS:]:
        try:
            old.unlink()
        except OSError:
            pass
    out = []
    for f in files[:limit]:
        d = au._read_json(f)
        if isinstance(d, dict):
            out.append(d)
    return out


def get_session(sid: str) -> dict[str, Any] | None:
    p = SESSIONS_DIR / f"{sid}.json"
    if not p.is_file():
        m = sorted(SESSIONS_DIR.glob(f"*{sid}*.json"))
        if len(m) != 1:
            return None
        p = m[0]
    return au._read_json(p)


SWITCH_ON = ("rate_limit", "quota", "overloaded", "auth", "unavailable", "timeout")


def run(job: str, call: Callable[[str, str | None], Any], est_tokens: int = 0, *, source: str = "",
        max_switches: int = 1, in_tokens: int | None = None, **choose_kw: Any) -> tuple[Any, dict[str, Any]]:
    """Run a task on the best model; on a quota/rate-limit (or similar) error retry once
    on the next best. `call(provider, model)` returns either the answer text or
    (text, info) where info may carry 'in_tokens'/'out_tokens'/'label'.
    Returns (answer, session_dict). Raises the last error if every attempt fails."""
    sess = Session(job, est_tokens, source)
    tried: set[str] = set()
    pick = choose(job, est_tokens, **choose_kw)
    if not pick["provider"]:
        sess.finish("failed", pick["reason"])
        raise RuntimeError(pick["reason"])
    sess.chosen(pick["provider"], pick["model"], pick["reason"])
    queue = [(pick["provider"], pick["model"])] + [(a["provider"], a["model"]) for a in pick["alternatives"]]
    last_err: BaseException | None = None
    switches = 0
    for i, (pid, model) in enumerate(queue):
        if pid in tried:
            continue
        tried.add(pid)
        t0 = time.monotonic()
        try:
            res = call(pid, model)
            text, info = (res if isinstance(res, tuple) and len(res) == 2 and isinstance(res[1], dict)
                          else (res, {}))
            ms = int((time.monotonic() - t0) * 1000)
            tin = int(info.get("in_tokens") or in_tokens or est_tokens or 0)
            tout = int(info.get("out_tokens") or au.estimate_tokens(str(text or "")))
            exact = bool(info.get("in_tokens") and info.get("out_tokens"))
            au.record(pid, model, tin, tout, ms, True, sess.data["job"], estimated=not exact,
                      session=sess.id, source=source or "obuntu")
            sess.attempt(pid, model, True, ms, tin, tout)
            if pid != pick["provider"]:
                sess.data.update(provider=pid, model=model)
            sess.finish("done")
            return text, sess.data
        except Exception as e:  # noqa: BLE001 - every provider error is a candidate for fallback
            ms = int((time.monotonic() - t0) * 1000)
            kind = au.classify_error(e)
            au.record(pid, model, 0, 0, ms, False, sess.data["job"], error=e, session=sess.id,
                      source=source or "obuntu")
            sess.attempt(pid, model, False, ms, 0, 0, kind)
            last_err = e
            nxt = next(((p, m) for p, m in queue[i + 1:] if p not in tried), None)
            if kind not in SWITCH_ON or switches >= max_switches or not nxt:
                break
            switches += 1
            sess.switch(pid, nxt[0], kind)
    sess.finish("failed", au.classify_error(last_err))
    raise last_err if last_err else RuntimeError("no model could run this task")
