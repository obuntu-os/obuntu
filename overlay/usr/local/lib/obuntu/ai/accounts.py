#!/usr/bin/env python3
"""
Obuntu AI accounts: more than one subscription per provider (e.g. two Claude plans).

Each extra account is its own config directory, so its sign-in, history and usage
never mix with another's. Shared settings, skills and agents are symlinked in from
the default config; credentials never are.

  provider     how the CLI is pointed at the account's dir
  claude       CLAUDE_CONFIG_DIR=<dir>   (the default account leaves it unset: any
                                          value, even ~/.claude, is a different account)
  codex        CODEX_HOME=<dir>
  gemini       GEMINI_CLI_HOME=<dir>     (Gemini CLI then uses <dir>/.gemini)
  antigravity  HOME=<dir> and no D-Bus   (agy has no config-dir variable and keeps its
                                          sign-in in the keyring, which is per user, so
                                          an extra account runs with a private HOME and
                                          agy's file token store. Experimental.)

Registry: ~/.config/obuntu/ai-accounts.toml   Profiles: ~/.local/share/obuntu/ai-accounts/

API (stable; other modules use these):
  list_accounts(provider=None) -> list[dict]   default account first, then extras
  get_account(ref) -> dict | None              ref: "claude", "claude@work", "claude-sub@work"
  add_account(provider, label="") -> dict
  rename_account(ref, label) -> dict
  remove_account(ref) -> None                  deletes only Obuntu's own profile dir
  env_for(ref) -> dict[str, str | None]        env changes to run the CLI as that account
                                               (None = unset the variable)
  apply_env(ref, base=None) -> dict[str, str]  a full environment for subprocess
  usage_id(ref) -> str                         its row id in obuntu-ai-usage ("claude-sub@work")
  detect_plan(ref) -> dict                     {"plan", "plan_label", "capacity"} from that
                                               account's own sign-in files (no network)
  plan_info(provider, plan) -> dict            the same for a plan name a usage check reported

An account dict: {"id", "provider", "label", "dir", "default", "usage_id", "short",
"plan", "plan_label", "capacity"}. With no label set, the label is the plan ("Max 5x").
capacity is a rough weight relative to the provider's base paid plan (Claude Pro =
ChatGPT Plus = Google AI Pro = 1): a hint for routing, not a published figure.
"""
from __future__ import annotations

import os
import pathlib
import re
import shutil
import tomllib
from typing import Any

HOME = pathlib.Path.home()
CONFIG_DIR = pathlib.Path(os.environ.get("XDG_CONFIG_HOME", HOME / ".config")) / "obuntu"
DATA_DIR = pathlib.Path(os.environ.get("XDG_DATA_HOME", HOME / ".local/share")) / "obuntu"
ACCOUNTS_FILE = CONFIG_DIR / "ai-accounts.toml"
PROFILES_DIR = DATA_DIR / "ai-accounts"

# provider: display name, usage row id, CLI, files/dirs shared from the default config
# (relative to the default config dir -> same path in the profile). Credentials are
# never in this list.
PROVIDERS: dict[str, dict[str, Any]] = {
    "claude": {"name": "Claude", "usage": "claude-sub", "cli": "claude",
               "shared": ["settings.json", "CLAUDE.md", "skills", "agents", "commands", "plugins",
                          "hooks", "output-styles"]},
    "codex": {"name": "Codex", "usage": "codex-sub", "cli": "codex",
              "shared": ["config.toml", "AGENTS.md", "prompts", "skills", "rules"]},
    "gemini": {"name": "Gemini", "usage": "gemini-sub", "cli": "gemini",
               "shared": [".gemini/settings.json", ".gemini/GEMINI.md", ".gemini/extensions",
                          ".gemini/commands", ".gemini/skills"]},
    "antigravity": {"name": "Antigravity", "usage": "antigravity-sub", "cli": "agy",
                    "shared": [".gemini/settings.json", ".gemini/GEMINI.md", ".gemini/skills",
                               ".gemini/config/mcp_config.json", ".gemini/config/skills",
                               ".gitconfig", ".config/git"]},
}


# plan key -> (label, rough capacity vs the base paid plan). Community-observed ratios,
# not published limits; good enough to prefer the bigger plan when both have room.
PLANS: dict[str, dict[str, tuple[str, float]]] = {
    "claude": {"free": ("Free", 0.2), "pro": ("Pro", 1.0), "max5": ("Max 5x", 5.0), "max20": ("Max 20x", 20.0),
               "max": ("Max", 5.0), "team": ("Team", 1.25), "enterprise": ("Enterprise", 1.25)},
    "codex": {"free": ("Free", 0.2), "go": ("Go", 0.5), "plus": ("Plus", 1.0), "pro": ("Pro", 6.0),
              "team": ("Team", 1.0), "business": ("Business", 1.0), "edu": ("Edu", 1.0),
              "enterprise": ("Enterprise", 1.0)},
    "gemini": {"free-tier": ("Free", 0.5), "free": ("Free", 0.5), "standard-tier": ("Standard", 1.0),
               "g1-pro-tier": ("AI Pro", 1.0), "g1-ultra-tier": ("AI Ultra", 4.0)},
    "antigravity": {"free-tier": ("Free", 0.5), "free": ("Free", 0.5), "g1-pro-tier": ("AI Pro", 1.0),
                    "g1-ultra-tier": ("AI Ultra", 4.0)},
}


def plan_info(provider: str, plan: str | None) -> dict[str, Any]:
    key = str(plan or "").lower().strip()
    if provider == "claude":
        key = {"claude_pro": "pro", "claude_max": "max"}.get(key, key)
    lab = PLANS.get(provider, {}).get(key)
    if lab:
        return {"plan": key, "plan_label": lab[0], "capacity": lab[1]}
    return {"plan": key or None, "plan_label": key.replace("-", " ").title() if key and key != "unknown" else None,
            "capacity": 1.0}


def _jwt_claims(token: str) -> dict[str, Any]:
    import base64
    import json
    try:
        part = token.split(".")[1]
        return json.loads(base64.urlsafe_b64decode(part + "=" * (-len(part) % 4)))
    except Exception:
        return {}


def _read_json(path: pathlib.Path) -> Any:
    import json
    try:
        return json.loads(path.read_text())
    except (OSError, ValueError):
        return None


def _detect_plan(provider: str, d: str, default: bool) -> dict[str, Any]:
    """The plan this account is signed in with, read from its own sign-in files only.
    Nothing is sent anywhere; only the plan name is kept."""
    plan = None
    if provider == "claude":
        root = pathlib.Path(d) if d else HOME / ".claude"
        oa = (_read_json(root / ".credentials.json") or {}).get("claudeAiOauth") or {}
        tier, sub = str(oa.get("rateLimitTier") or ""), str(oa.get("subscriptionType") or "").lower()
        plan = "max20" if "20x" in tier else "max5" if ("5x" in tier or sub == "max") else (sub or None)
    elif provider == "codex":
        root = pathlib.Path(d) if d else pathlib.Path(os.environ.get("CODEX_HOME") or HOME / ".codex")
        tok = (_read_json(root / "auth.json") or {}).get("tokens") or {}
        for t in (tok.get("id_token"), tok.get("access_token")):
            auth = _jwt_claims(str(t or "")).get("https://api.openai.com/auth") or {}
            if isinstance(auth, dict) and auth.get("chatgpt_plan_type"):
                plan = str(auth["chatgpt_plan_type"])
                break
    elif provider in ("gemini", "antigravity"):
        # Google's tier only comes with a live check; obuntu-ai-usage records it there.
        cache = pathlib.Path(os.environ.get("XDG_CACHE_HOME", HOME / ".cache")) / "obuntu"
        slug = "" if default else "@" + _slug(pathlib.Path(d).name.split("-", 1)[-1])
        live = _read_json(cache / f"{provider}{slug}-live-usage.json") or {}
        plan = ((live.get("data") or {}) if isinstance(live, dict) else {}).get("tier")
    return plan_info(provider, plan) if plan else {"plan": None, "plan_label": None, "capacity": 1.0}


def detect_plan(ref: str | dict[str, Any]) -> dict[str, Any]:
    acct = get_account(ref)
    if not acct:
        raise KeyError(f"no account {ref}")
    return {k: acct[k] for k in ("plan", "plan_label", "capacity")}


def _default_root(provider: str) -> pathlib.Path:
    """Where the shared files of the default account live (the link sources)."""
    if provider == "claude":
        return HOME / ".claude"
    if provider == "codex":
        return pathlib.Path(os.environ.get("CODEX_HOME") or HOME / ".codex")
    return HOME     # gemini / antigravity paths are relative to HOME


def _slug(text: str) -> str:
    s = re.sub(r"[^a-z0-9]+", "-", str(text).lower()).strip("-")
    return s[:24] or "account"


def _q(v: str) -> str:
    return '"' + str(v).replace("\\", "\\\\").replace('"', '\\"').replace("\n", " ") + '"'


def _load() -> dict[str, Any]:
    try:
        with open(ACCOUNTS_FILE, "rb") as f:
            d = tomllib.load(f)
    except (OSError, tomllib.TOMLDecodeError):
        d = {}
    accts = [a for a in d.get("account") or [] if isinstance(a, dict)
             and a.get("provider") in PROVIDERS and a.get("id") and a.get("dir")]
    labels = d.get("default_labels") if isinstance(d.get("default_labels"), dict) else {}
    return {"account": accts, "default_labels": {k: str(v) for k, v in labels.items() if k in PROVIDERS}}


def _save(d: dict[str, Any]) -> None:
    lines = ["# Obuntu AI accounts (managed by obuntu-ai-accounts / the AI Hub Usage tab).",
             "# Each extra account is its own config dir; credentials stay inside it.", ""]
    if d.get("default_labels"):
        lines.append("[default_labels]")
        lines += [f"{k} = {_q(v)}" for k, v in sorted(d["default_labels"].items())]
        lines.append("")
    for a in d.get("account") or []:
        lines += ["[[account]]", f"id = {_q(a['id'])}", f"provider = {_q(a['provider'])}",
                  f"label = {_q(a.get('label') or '')}", f"dir = {_q(a['dir'])}", ""]
    CONFIG_DIR.mkdir(parents=True, exist_ok=True)
    tmp = ACCOUNTS_FILE.with_suffix(".tmp")
    tmp.write_text("\n".join(lines))
    os.replace(tmp, ACCOUNTS_FILE)


def _public(a: dict[str, Any], default: bool = False) -> dict[str, Any]:
    prov = PROVIDERS[a["provider"]]
    slug = a["id"].split("@", 1)[1] if "@" in a["id"] else ""
    plan = _detect_plan(a["provider"], a.get("dir") or "", default)
    # No name given: call it by its plan ("Claude · Max 5x"), else "Account 2".
    shown = a.get("label") or plan["plan_label"] or ("" if default else slug.replace("-", " ").capitalize())
    return {"id": a["id"], "provider": a["provider"], "label": a.get("label") or shown or "Default",
            "custom_label": bool(a.get("label")), "dir": a.get("dir") or "",
            "default": default, "usage_id": prov["usage"] + (f"@{slug}" if slug else ""),
            "short": prov["name"] + (f" · {shown}" if shown else ""), **plan}


def list_accounts(provider: str | None = None) -> list[dict[str, Any]]:
    d = _load()
    out = []
    for p in PROVIDERS:
        if provider and p != provider:
            continue
        out.append(_public({"id": p, "provider": p, "label": d["default_labels"].get(p, "")}, default=True))
        out += [_public(a) for a in d["account"] if a["provider"] == p]
    return out


def extra_accounts(provider: str | None = None) -> list[dict[str, Any]]:
    return [a for a in list_accounts(provider) if not a["default"]]


def get_account(ref: str | dict[str, Any]) -> dict[str, Any] | None:
    if isinstance(ref, dict):
        ref = str(ref.get("id") or "")
    ref = str(ref or "").strip()
    if not ref:
        return None
    # "claude-sub@work" (usage id) or "claude-sub" -> "claude@work" / "claude"
    for p, meta in PROVIDERS.items():
        if ref == meta["usage"] or ref.startswith(meta["usage"] + "@"):
            ref = p + ref[len(meta["usage"]):]
            break
    return next((a for a in list_accounts() if a["id"] == ref), None)


def _link_shared(provider: str, profile: pathlib.Path) -> None:
    src_root = _default_root(provider)
    for rel in PROVIDERS[provider]["shared"]:
        src, dst = src_root / rel, profile / rel
        if not src.exists() or dst.exists() or dst.is_symlink():
            continue
        dst.parent.mkdir(parents=True, exist_ok=True)
        try:
            dst.symlink_to(src)
        except OSError:
            pass


def add_account(provider: str, label: str = "") -> dict[str, Any]:
    if provider not in PROVIDERS:
        raise ValueError(f"accounts aren't supported for {provider} (supported: {', '.join(PROVIDERS)})")
    d = _load()
    mine = [a for a in d["account"] if a["provider"] == provider]
    label = (label or "").strip()[:40]     # empty: shown by its plan once signed in
    base = _slug(label or f"account {len(mine) + 2}")
    taken = {a["id"] for a in d["account"]}
    slug, n = base, 2
    while f"{provider}@{slug}" in taken or (PROFILES_DIR / f"{provider}-{slug}").exists():
        slug, n = f"{base}-{n}", n + 1
    profile = PROFILES_DIR / f"{provider}-{slug}"
    profile.mkdir(parents=True, mode=0o700)
    os.chmod(PROFILES_DIR, 0o700)
    _link_shared(provider, profile)
    a = {"id": f"{provider}@{slug}", "provider": provider, "label": label, "dir": str(profile)}
    d["account"].append(a)
    _save(d)
    return _public(a)


def rename_account(ref: str, label: str) -> dict[str, Any]:
    acct = get_account(ref)
    if not acct:
        raise KeyError(f"no account {ref}")
    label = (label or "").strip()[:40]
    d = _load()
    if acct["default"]:
        if label:
            d["default_labels"][acct["provider"]] = label
        else:
            d["default_labels"].pop(acct["provider"], None)
    else:
        for a in d["account"]:
            if a["id"] == acct["id"]:
                a["label"] = label          # empty: back to the plan name
    _save(d)
    return get_account(acct["id"]) or acct


def remove_account(ref: str) -> None:
    """Forget an extra account and delete its profile dir. Only a dir inside Obuntu's
    own profiles folder is ever deleted (symlinked shared files are unlinked, not followed)."""
    acct = get_account(ref)
    if not acct:
        raise KeyError(f"no account {ref}")
    if acct["default"]:
        raise ValueError("the default account can't be removed (sign out in the CLI instead)")
    d = _load()
    d["account"] = [a for a in d["account"] if a["id"] != acct["id"]]
    _save(d)
    prof = pathlib.Path(acct["dir"]).resolve()
    root = PROFILES_DIR.resolve()
    if prof.parent == root and prof.is_dir() and not prof.is_symlink():
        shutil.rmtree(prof, ignore_errors=True)


def env_for(ref: str | dict[str, Any]) -> dict[str, str | None]:
    """Environment changes that make the provider's CLI run as this account.
    None means "unset this variable". The default account clears any override."""
    acct = get_account(ref)
    if not acct:
        raise KeyError(f"no account {ref}")
    p, d = acct["provider"], acct["dir"]
    if p == "claude":
        return {"CLAUDE_CONFIG_DIR": None if acct["default"] else d}
    if p == "codex":
        return {"CODEX_HOME": None if acct["default"] else d}
    if p == "gemini":
        return {"GEMINI_CLI_HOME": None if acct["default"] else d}
    if p == "antigravity":
        if acct["default"]:
            return {}
        return {"HOME": d, "XDG_CONFIG_HOME": f"{d}/.config", "XDG_DATA_HOME": f"{d}/.local/share",
                "XDG_STATE_HOME": f"{d}/.local/state", "XDG_CACHE_HOME": f"{d}/.cache",
                # no Secret Service: agy keeps this account's token in its file store
                # inside the profile instead of the per-user keyring entry
                "DBUS_SESSION_BUS_ADDRESS": "disabled:"}
    return {}


def apply_env(ref: str | dict[str, Any], base: dict[str, str] | None = None) -> dict[str, str]:
    env = dict(os.environ if base is None else base)
    for k, v in env_for(ref).items():
        if v is None:
            env.pop(k, None)
        else:
            env[k] = v
    # agy and other CLIs live in the real ~/.local/bin even when HOME is redirected
    bins = f"{HOME}/.local/bin"
    if bins not in env.get("PATH", "").split(":"):
        env["PATH"] = bins + ":" + env.get("PATH", "/usr/bin:/bin")
    return env


def usage_id(ref: str | dict[str, Any]) -> str:
    acct = get_account(ref)
    if not acct:
        raise KeyError(f"no account {ref}")
    return acct["usage_id"]
