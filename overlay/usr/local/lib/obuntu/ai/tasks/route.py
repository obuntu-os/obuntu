#!/usr/bin/env python3
"""Obuntu AI threads: routing. Which provider and account takes the next run.

`decide()` is a pure function of its inputs (no I/O): provider readiness, policy and
routes, the usage snapshot, active rate limits, runs in progress, accounts and which
CLIs are installed. `gather()` collects those inputs from the machine. Ranking of
providers comes from ai.orchestrator.choose(); this module expands each provider into
its accounts (most quota left first), so a second account of the same provider is
tried before moving to another provider, and applies reserve, slot and pin rules.

Config (all optional), ~/.config/obuntu/ai-usage.toml:
  [tasks]
  max_parallel = 4        # runs at once, all providers together
  reserve_pct = 10        # new runs avoid an account below this % left; running ones move on
  max_handoffs = 3        # automatic moves per run
  default_mode = "edit"   # edit = may change files | plan = read-only
  default_workspace = "sandbox"   # sandbox | direct
  sandbox_max_mb = 2048   # largest non-git folder copied into a sandbox
  watch_interval = 60     # seconds between quota checks while running
  timeout_min = 120
  notify = true           # desktop notification when a thread needs you / is ready
  default_tier = "off"    # off | auto: which model size top-level threads start on (sub-threads use auto)
  max_children = 8        # sub-threads one thread may start
  max_depth = 3           # how deep sub-threads may nest
  [tasks.per_provider]    # runs at once per account of a provider (1 while below 25 % left)
  claude-sub = 2
  [tasks.tiers.claude-sub]   # model per size, cheapest capable first (local -> small -> medium -> large)
  small = "haiku"
  large = "opus"
"""
from __future__ import annotations

import json
import os
import pathlib
import re
import shutil
import time
from typing import Any

from ai import usage as au

DEFAULTS: dict[str, Any] = {
    "max_parallel": 4, "reserve_pct": 10.0, "max_handoffs": 3, "default_mode": "edit",
    "default_workspace": "sandbox", "sandbox_max_mb": 2048, "watch_interval": 60.0, "timeout_min": 120.0,
    "notify": True, "default_tier": "off", "max_children": 8, "max_depth": 3,
    "per_provider": {"claude-sub": 2, "codex-sub": 2, "gemini-sub": 2, "antigravity-sub": 1,
                     "opencode-sub": 2, "ollama": 1, "grok-sub": 2, "openai": 2},
}

# Model per size and provider ("cheapest capable first"). None = the CLI's own default.
# Override or extend in ai-usage.toml: [tasks.tiers.<provider>] small = "…" medium = "…" large = "…"
TIERS_ORDER = ("local", "small", "medium", "large")
TIER_MODELS: dict[str, dict[str, str]] = {
    "claude-sub": {"small": "haiku", "medium": "sonnet", "large": "opus"},
    "gemini-sub": {"small": "gemini-2.5-flash", "large": "gemini-2.5-pro"},
    "grok-sub": {},
    "codex-sub": {},
    "openai": {},
}

# Providers that can run a thread headless in a folder, and the CLI each one needs.
HARNESS: dict[str, dict[str, str]] = {
    "claude-sub":      {"bin": "claude",   "label": "Claude Code"},
    "codex-sub":       {"bin": "codex",    "label": "Codex"},
    "gemini-sub":      {"bin": "gemini",   "label": "Gemini CLI"},
    "antigravity-sub": {"bin": "agy",      "label": "Antigravity"},
    "opencode-sub":    {"bin": "opencode", "label": "OpenCode"},
    "ollama":          {"bin": "ollama",   "label": "Local (Ollama)"},
    # Grok Build (xAI): browser sign-in like the others; XAI_API_KEY from the keyring as a fallback
    "grok-sub":        {"bin": "grok",     "label": "Grok"},
    # OpenAI with an API key (pay per use): runs through the Codex CLI with CODEX_API_KEY from the
    # keyring. ChatGPT Plus/Pro sign-in is "codex-sub".
    "openai":          {"bin": "codex",    "label": "OpenAI (API key)"},
}


def cfg() -> dict[str, Any]:
    raw = au.load_config().get("tasks") or {}
    out = dict(DEFAULTS)
    out["per_provider"] = dict(DEFAULTS["per_provider"])
    for k, v in raw.items():
        if k == "tiers" and isinstance(v, dict):
            continue
        if k == "per_provider" and isinstance(v, dict):
            out["per_provider"].update({str(a): int(b) for a, b in v.items() if str(b).lstrip("-").isdigit()})
        elif k in DEFAULTS:
            try:
                out[k] = type(DEFAULTS[k])(v)
            except (TypeError, ValueError):
                pass
    return out


# ---- keys: a usage id, "claude-sub" (default account) or "claude-sub@work" --------------

def split_key(key: str | None) -> tuple[str | None, str | None]:
    if not key:
        return None, None
    k = str(key)
    for sep in ("@", ":"):                   # ":" accepted from older callers
        if sep in k:
            pid, acct = k.split(sep, 1)
            return pid, (acct if acct and acct != "default" else None)
    return k, None


def make_key(pid: str, acct: str | None) -> str:
    return f"{pid}@{acct}" if acct and acct != "default" else pid


def provider_label(key: str | None) -> str:
    if not key:
        return "Auto"
    pid, acct = split_key(key)
    lab = HARNESS.get(pid or "", {}).get("label") or str(pid)
    if acct:
        a = next((x for x in accounts(pid or "") if x["id"] == acct), None)
        return f"{lab} · {(a or {}).get('label') or acct}"
    return lab


def guess_job(prompt: str) -> str:
    p = (prompt or "").lower()
    if re.search(r"\b(summari[sz]e|tl;?dr|translate|quick(?:ly)?|one.liner|rename)\b", p):
        return "fast"
    if re.search(r"\b(plan|design|architect\w*|research|analy[sz]e|investigate|review|audit|explain why|root cause)\b", p):
        return "deep"
    if re.search(r"\b(code|coding|bug|fix|refactor|test|function|class|module|compile|build|commit|repo)\b", p):
        return "coding"
    # No rule matched: ask the on-device S1 model (Experimental, ~5 ms; off when not installed).
    j = s1_job(prompt)
    if j in ("fast", "summarize", "chat"):
        return "fast"
    if j in ("deep", "smart"):
        return "deep"
    return "coding"


def s1_job(prompt: str) -> str | None:
    if os.environ.get("OBUNTU_S1_OFF"):
        return None
    try:
        from voice import s1 as _s1  # type: ignore
        return _s1.job(prompt)
    except Exception:  # noqa: BLE001
        return None


# ---- accounts (ai/accounts.py: several subscriptions per provider) ---------------------

# harness provider -> ai.accounts provider
ACCOUNT_PROVIDER = {"claude-sub": "claude", "codex-sub": "codex", "gemini-sub": "gemini",
                    "antigravity-sub": "antigravity"}


def _accounts_mod():
    try:
        from ai import accounts as ai_accounts  # type: ignore
        return ai_accounts
    except Exception:
        return None


def accounts(pid: str) -> list[dict[str, Any]]:
    """[{id (slug, None = default), ref ("claude@work"), label, short}] for one provider.
    Without ai.accounts (or for providers it doesn't cover) the provider has one account:
    its CLI's own sign-in."""
    aa = _accounts_mod()
    prov = ACCOUNT_PROVIDER.get(pid)
    if aa is not None and prov:
        try:
            out = []
            for a in aa.list_accounts(prov):
                slug = None if a.get("default") else str(a["id"]).split("@", 1)[-1]
                out.append({"id": slug, "ref": a["id"], "label": a.get("label") or ("Default" if slug is None else slug),
                            "short": a.get("short") or "", "usage_id": a.get("usage_id") or make_key(pid, slug),
                            "plan": a.get("plan"), "capacity": a.get("capacity")})
            if out:
                return out
        except Exception:
            pass
    return [{"id": None, "ref": None, "label": "Default", "short": "", "usage_id": pid}]


def normalize_account(pid: str, account: str | None) -> str | None:
    """'work', 'claude@work', 'claude-sub@work', 'default', None -> slug or None."""
    if account in (None, "", "default", "auto"):
        return None
    a = str(account)
    if "@" in a:
        a = a.split("@", 1)[1]
    elif ACCOUNT_PROVIDER.get(pid) == a or a == pid:
        return None
    if not any(x["id"] == a for x in accounts(pid)):
        raise ValueError(f"no {HARNESS.get(pid, {}).get('label', pid)} account {account!r}; "
                         "see obuntu-ai accounts --json")
    return a


def account_env(pid: str, acct: str | None, base: dict[str, str]) -> dict[str, str]:
    """Full environment that runs the CLI as this account (ai.accounts.apply_env)."""
    aa = _accounts_mod()
    prov = ACCOUNT_PROVIDER.get(pid)
    if aa is None or not prov:
        return dict(base)
    try:
        return aa.apply_env(f"{prov}@{acct}" if acct else prov, base)
    except Exception:
        if acct:
            raise
        return dict(base)


# ---- inputs ----------------------------------------------------------------------------

def _fake() -> dict[str, Any] | None:
    f = os.environ.get("OBUNTU_AI_TASKS_STATE")    # tests: synthetic providers/usage
    if not f:
        return None
    try:
        return json.loads(pathlib.Path(f).read_text())
    except (OSError, ValueError):
        return None


def usage_snapshot() -> dict[str, Any]:
    fake = _fake()
    if fake is not None:
        return fake.get("usage", {"providers": []})
    try:
        return au.snapshot()
    except Exception:
        return {"providers": []}


def harness_installed(pid: str) -> bool:
    if pid == "ollama":
        return bool(shutil.which("claude") or shutil.which("ollama"))
    b = HARNESS.get(pid, {}).get("bin")
    return bool(b and shutil.which(b))


def gather(exclude: str = "") -> dict[str, Any]:
    """Everything decide() needs, read from this machine."""
    from ai.tasks import store
    fake = _fake()
    if fake is not None:
        st = {"providers": fake.get("providers", []), "policy": fake.get("policy", {"mode": "hybrid"}),
              "routes": fake.get("routes", {})}
    else:
        from ai import orchestrator as ao
        st = ao.gather_state()
    return {"providers_status": st["providers"], "policy": st["policy"], "routes": st["routes"],
            "usage": usage_snapshot(), "limits": au.active_limits(), "counts": store.running_counts(exclude),
            "accounts": {p: [a["id"] for a in accounts(p)] for p in HARNESS},
            "account_info": {a["usage_id"]: {k: a.get(k) for k in ("plan", "capacity")}
                             for p in HARNESS for a in accounts(p)},
            "installed": {p: harness_installed(p) for p in HARNESS}, "now": time.time(), "cfg": cfg()}


# ---- pure decisions --------------------------------------------------------------------

def usage_entry(key: str, snap: dict[str, Any]) -> dict[str, Any]:
    rows = {p.get("id"): p for p in snap.get("providers", [])}
    pid, acct = split_key(key)
    return rows.get(key) or (rows.get(pid) if not acct else None) or {}


def limited_why(key: str, snap: dict[str, Any], limits: dict[str, Any], now: float) -> str:
    lim = limits.get(key)
    if lim:
        return f"{str(lim.get('reason', 'rate_limit')).replace('_', ' ')}, resets in " \
               f"{au.fmt_duration(float(lim['until']) - now)}"
    rl = usage_entry(key, snap).get("rate_limited")
    if rl:
        return f"{rl.get('reason') or 'rate-limited'}, resets in {au.fmt_duration(rl.get('resets_in'))}"
    return ""


def slot_limit(key: str, snap: dict[str, Any], c: dict[str, Any]) -> int:
    """Runs allowed at once on one account: configured count, 1 below 25 % left, 0 below the reserve."""
    pid, _ = split_key(key)
    n = int(c["per_provider"].get(pid, 1))
    u = usage_entry(key, snap)
    rem = u.get("remaining_pct")
    if rem is not None and not u.get("unlimited"):
        if rem < float(c["reserve_pct"]):
            return 0
        if rem < 25:
            n = min(n, 1)
    return max(0, n)


# Relative size of a plan when the usage row has no numeric "capacity" (Pro = 1)
PLAN_CAPACITY = (("max20", 20.0), ("max 20", 20.0), ("20x", 20.0), ("max5", 5.0), ("max 5", 5.0), ("5x", 5.0),
                 ("max", 5.0), ("ultra", 10.0), ("enterprise", 8.0), ("team", 2.0), ("business", 2.0),
                 ("pro", 1.0), ("plus", 1.0), ("premium", 1.0), ("free", 0.3))


def plan_capacity(key: str, snap: dict[str, Any], info: dict[str, Any] | None = None) -> float | None:
    """Relative capacity of an account's plan: the row's numeric capacity, else from its
    plan name (Max 20x > Max 5x > Pro > free). None when unknown."""
    u = usage_entry(key, snap)
    srcs = [u, u.get("account") if isinstance(u.get("account"), dict) else {}, (info or {}).get(key) or {}]
    for s in srcs:                       # the usage row first: it has the live plan
        cap, plan = s.get("capacity"), str(s.get("plan") or "").lower()
        if plan:
            if isinstance(cap, (int, float)) and cap > 0:
                return float(cap)
            return next((c for name, c in PLAN_CAPACITY if name in plan), 1.0)
    for s in srcs:
        cap = s.get("capacity")
        if isinstance(cap, (int, float)) and cap > 0:
            return float(cap)
    return None


def task_weight(job: str, est_tokens: int) -> str:
    """light | heavy. Light jobs stay on the smaller plan so the big one is free for big work."""
    if job in ("fast", "summarize", "chat", "default") and est_tokens < 1500:
        return "light"
    return "heavy"


def order_accounts(pid: str, accs: list[str | None], snap: dict[str, Any], weight: str,
                   info: dict[str, Any] | None = None) -> list[str | None]:
    """Heavy work: most remaining capacity first (capacity x % left, so Max before Pro).
    Light work: smallest plan first (that still has quota). Unknown plans count as 1."""
    def left(a):
        k = make_key(pid, a)
        return (plan_capacity(k, snap, info) or 1.0) * _rem(k, snap) / 100.0
    if weight == "light":
        return sorted(accs, key=lambda a: (plan_capacity(make_key(pid, a), snap, info) or 1.0, -_rem(make_key(pid, a), snap)))
    return sorted(accs, key=lambda a: -left(a))


def _rem(key: str, snap: dict[str, Any]) -> float:
    r = usage_entry(key, snap).get("remaining_pct")
    return 100.0 if r is None else float(r)


def _choose_usage(snap: dict[str, Any], inp: dict[str, Any], avoid: set[str]) -> dict[str, Any]:
    """Provider rows for ai.orchestrator.choose(): with several accounts a provider is as
    good as its best usable account, so one limited account doesn't sink the provider."""
    rows = [dict(p) for p in snap.get("providers", [])]
    by = {p.get("id"): p for p in rows}
    for pid, accs in inp["accounts"].items():
        if accs == [None]:
            continue
        ok = [make_key(pid, a) for a in accs if make_key(pid, a) not in avoid
              and not limited_why(make_key(pid, a), snap, inp["limits"], inp["now"])]
        if not ok:
            continue
        row = dict(usage_entry(max(ok, key=lambda k: _rem(k, snap)), snap))
        row["id"] = pid
        row.pop("rate_limited", None)
        if pid in by:
            by[pid].clear()
            by[pid].update(row)
        else:
            rows.append(row)
    return {**snap, "providers": rows}


# ---- model size per thread: cheapest capable first --------------------------------------

def tier_models() -> dict[str, dict[str, str]]:
    """TIER_MODELS merged with [tasks.tiers.<provider>] from ai-usage.toml."""
    out = {k: dict(v) for k, v in TIER_MODELS.items()}
    raw = (au.load_config().get("tasks") or {}).get("tiers") or {}
    if isinstance(raw, dict):
        for pid, d in raw.items():
            if isinstance(d, dict):
                out.setdefault(str(pid), {}).update({str(k): str(v) for k, v in d.items()
                                                     if k in TIERS_ORDER and v})
    return out


def pick_tier(job: str, est_tokens: int, prompt: str = "") -> str:
    """The smallest model size that can do the job. local: quick chat/summaries; small: short
    routine coding; large: planning, research, review; medium: everything else."""
    p = (prompt or "").lower()
    big = bool(re.search(r"\b(architect\w*|design|plan|research|audit|review|root cause|migrat\w+|rewrite)\b", p))
    if job in ("fast", "summarize", "chat", "default") and est_tokens < 1500 and not big:
        return "local"
    if job == "deep" or big or est_tokens > 12000:
        return "large"
    if job in ("fast", "summarize", "chat", "default") or (job in ("coding", "code") and est_tokens < 2500):
        return "small"
    return "medium"


def resolve_tier(t: dict[str, Any]) -> str | None:
    """The model size for a thread's next run: its own setting, else the default ([tasks]
    default_tier). off -> None: the router's usual choice."""
    tier = t.get("tier") or cfg().get("default_tier") or "off"
    if tier in TIERS_ORDER:
        return tier
    if tier == "auto":
        return pick_tier(t.get("job") or "coding", au.estimate_tokens(t.get("prompt", "")), t.get("prompt", ""))
    return None


def next_tier(tier: str) -> str:
    """One size up (for a retry after a failure). Already the largest -> the same."""
    i = TIERS_ORDER.index(tier) if tier in TIERS_ORDER else 1
    return TIERS_ORDER[min(len(TIERS_ORDER) - 1, i + 1)]


def cost_rank(pid: str, tier: str, tm: dict[str, dict[str, str]]) -> int:
    """Lower = cheaper to use for this size: 0 on this computer, 1 a plan with a model made for
    that size, 2 a plan's default model, 3 pay-per-use API keys."""
    if pid == "ollama":
        return 0 if tier == "local" else (2 if tier in ("small", "medium") else 4)
    if pid == "openai":
        return 3
    if tier in ("small", "medium", "large") and tm.get(pid, {}).get(tier):
        return 1
    return 2


def decide(job: str, est_tokens: int, inp: dict[str, Any], *, avoid: set[str] | None = None,
           force: str | None = None, prefer: str | None = None, pinned: str | None = None,
           model_pref: dict[str, Any] | None = None, tier: str | None = None) -> dict[str, Any]:
    """Pick the next (provider, account, model). Returns {pick: key|None, provider, account,
    model, why, queue_reason, candidates:[{key, provider, account, model, ok, why, waiting}]}.
    pick None + queue_reason: something could take it once a slot frees; else nothing can."""
    from ai import orchestrator as ao
    avoid = set(avoid or ())
    c, snap, now = inp["cfg"], inp["usage"], inp["now"]
    want = force or pinned
    want_pid, want_acct = split_key(want)
    accs_of = inp["accounts"]
    avoid_pids = {p for p, accs in accs_of.items() if all(make_key(p, a) in avoid for a in accs)}
    choice = ao.choose(job or "coding", est_tokens, providers_status=inp["providers_status"],
                       usage=_choose_usage(snap, inp, avoid), policy=inp["policy"], routes=inp["routes"],
                       avoid=avoid_pids - ({want_pid} if want_pid else set()))
    ranked = ([{"provider": choice["provider"], "model": choice["model"], "notes": [], "reason": choice["reason"],
                "last_resort": "last resort" in str(choice.get("reason"))}]
              if choice.get("provider") else []) + list(choice.get("alternatives") or [])
    ranked = [r for r in ranked if r["provider"] in HARNESS]
    tm = tier_models() if tier in TIERS_ORDER else {}
    if tier in TIERS_ORDER:    # cheapest capable first; the router's quota-aware order breaks ties
        ranked = sorted(ranked, key=lambda r: (bool(r.get("last_resort")), cost_rank(r["provider"], tier, tm)))
    if want_pid:
        hit = [r for r in ranked if r["provider"] == want_pid]
        if not hit:
            why = next((e["why"] for e in choice.get("excluded", []) if e["provider"] == want_pid), "")
            hit = [{"provider": want_pid, "model": None, "blocked": why or "not available"}]
        ranked = hit
    counts = inp["counts"]
    total = sum(counts.values())
    mp = model_pref or {}
    cands, queue_reason = [], ""
    for r in ranked:
        pid = r["provider"]
        model = mp["model"] if mp.get("provider") == pid and mp.get("model") else r.get("model")
        if model in ("auto", "default"):
            model = None
        if tier in TIERS_ORDER and not (mp.get("provider") == pid and mp.get("model")):
            model = (tm.get(pid) or {}).get("small" if tier == "local" and pid != "ollama" else tier) or \
                (None if pid != "ollama" else model)
        accs = list(accs_of.get(pid) or [None])
        if want_pid == pid and want_acct:
            accs = [want_acct]
        accs = order_accounts(pid, accs, snap, task_weight(job, est_tokens), inp.get("account_info"))
        for acct in accs:
            key = make_key(pid, acct)
            why = r.get("blocked") or ""
            if not why and key in avoid and key != want:
                why = "hit its limit in this run"
            if not why and not inp["installed"].get(pid):
                why = f"{HARNESS[pid]['bin']} is not installed"
            if not why:
                why = limited_why(key, snap, inp["limits"], now)
            u = usage_entry(key, snap)
            if not why and u:
                if u.get("installed") and u.get("signed_in") is False:
                    why = "signed out: sign in first"
            full = ""
            if not why:
                n = slot_limit(key, snap, c)
                if n == 0 and want_pid == pid:
                    n = 1                  # you picked it: your reserve is yours to spend
                if n == 0:
                    rem = u.get("remaining_pct")
                    why = f"below your {c['reserve_pct']:.0f}% reserve ({rem:.0f}% left)" if rem is not None else "no slots"
                elif counts.get(key, 0) >= n:
                    full = f"{provider_label(key)} already runs {counts[key]} thread{'s' if counts[key] != 1 else ''}"
                elif total >= int(c["max_parallel"]):
                    full = f"{total} threads already running (max {c['max_parallel']})"
            cands.append({"key": key, "provider": pid, "account": acct, "model": model, "ok": not why and not full,
                          "why": why or full, "waiting": bool(full), "notes": r.get("notes") or [],
                          "reason": r.get("reason")})
            if full and not queue_reason:
                queue_reason = full
    pick = next((x for x in cands if x["ok"] and x["key"] == prefer), None) if prefer else None
    pick = pick or next((x for x in cands if x["ok"]), None)
    if not pick:
        nothing = "; ".join(f"{provider_label(x['key'])}: {x['why']}" for x in cands[:4]) or \
            (choice.get("reason") or "no AI coding tool is signed in")
        return {"pick": None, "provider": None, "account": None, "model": None, "why": nothing,
                "queue_reason": queue_reason, "candidates": cands}
    if force and not pinned:
        reason = f"you switched it to {provider_label(force)}"
    elif pinned:
        reason = f"pinned to {provider_label(pinned)}"
    elif prefer and pick["key"] == prefer:
        reason = f"continuing on {provider_label(prefer)}"
    else:
        notes = pick["notes"]
        reason = pick.get("reason") or (provider_label(pick["key"]) + (" (" + ", ".join(notes) + ")" if notes else ""))
    skipped = [f"{provider_label(x['key'])}: {x['why']}" for x in cands[:cands.index(pick)] if x["key"] != prefer]
    if skipped:
        reason += "; skipped " + "; ".join(skipped[:4])
    return {"pick": pick["key"], "provider": pick["provider"], "account": pick["account"], "model": pick["model"],
            "why": reason, "queue_reason": "", "candidates": cands}


def should_move_on(key: str, pinned: str | None, snap: dict[str, Any], limits: dict[str, Any],
                   c: dict[str, Any], now: float) -> str:
    """While running: a reason to hand off now (rate-limited, or below the reserve), or ''."""
    if limited_why(key, snap, limits, now):
        return "rate limit (usage data)"
    u = usage_entry(key, snap)
    rem = u.get("remaining_pct")
    if rem is not None and not u.get("unlimited") and rem < float(c["reserve_pct"]) and pinned != key:
        return f"usage limit reached: {rem:.0f}% left, below your {c['reserve_pct']:.0f}% reserve"
    return ""
