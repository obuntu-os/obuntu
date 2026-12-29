#!/usr/bin/env python3
"""
Obuntu Universal AI Provider, Subscription, Keyring & Smart Routing Library
- Zero heavy third-party SDK dependencies: pure Python stdlib HTTP/JSON + system keyring (`secret-tool`).
- Supports ALL three provider classes seamlessly:
    1. Local engines: Ollama (native + Anthropic/OpenAI local bridges), llama.cpp / vLLM / LM Studio
    2. Direct Cloud APIs: Anthropic, OpenAI, Google Gemini, OpenRouter, xAI (Grok), Groq, DeepSeek,
       Mistral, Fireworks, Together, and any custom OpenAI- or Anthropic-compatible endpoint
    3. Subscription CLI / OAuth harnesses (no separate API key needed when logged in):
       Claude Code (Claude Pro/Max), OpenAI Codex (ChatGPT Plus/Pro), Google Gemini CLI,
       OpenCode, GitHub Copilot CLI
- Smart task-based routing ("best model for the job"):
    roles: default, fast, smart, code, vision, computer, grounder
- Strict data-boundary enforcement via /etc/obuntu/ai-policy.toml + automatic PII redaction + audit log.
"""
from __future__ import annotations

import datetime
import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile
import time
import tomllib
import urllib.error
import urllib.parse
import urllib.request
from typing import Any

try:  # usage tracking + quota-aware ordering; never fatal
    from ai import usage as _au
    from ai import orchestrator as _ao
except Exception:  # pragma: no cover
    _au = _ao = None


def _ensure_user_bin_on_path() -> None:
    """Subscription CLIs (codex, gemini, opencode...) install into ~/.local/bin, but the
    desktop shell (Quickshell) often starts without it on PATH: the Hub then said
    "installed" while every call failed with "not found"."""
    home = pathlib.Path.home()
    parts = os.environ.get("PATH", "").split(os.pathsep)
    extra = [str(d) for d in (home / ".local/bin", home / ".npm-global/bin", home / ".bun/bin",
                              home / ".opencode/bin", home / ".cargo/bin")
             if d.is_dir() and str(d) not in parts]
    if extra:
        os.environ["PATH"] = os.pathsep.join([p for p in parts if p] + extra)


_ensure_user_bin_on_path()

POLICY_PATH = pathlib.Path("/etc/obuntu/ai-policy.toml")
USER_CFG_DIR = pathlib.Path(os.environ.get("XDG_CONFIG_HOME", pathlib.Path.home() / ".config")) / "obuntu"
USER_STATE_DIR = pathlib.Path(os.environ.get("XDG_STATE_HOME", pathlib.Path.home() / ".local/state")) / "obuntu"
PROVIDERS_CFG_PATH = USER_CFG_DIR / "ai-providers.toml"
FALLBACK_SECRETS_PATH = USER_CFG_DIR / ".ai-secrets.json"
USER_MODEL_FILE = USER_CFG_DIR / "ai-model"
BENCH_FILE = USER_STATE_DIR / "ai-benchmarks.json"
AUDIT_LOG = USER_STATE_DIR / "ai-audit.jsonl"

KEYRING_SERVICE = "obuntu-ai"

TASK_ROLES = ("default", "fast", "smart", "code", "vision", "computer", "grounder")

# Registry of all built-in providers (local, direct API, subscription CLI)
PROVIDER_CATALOG: dict[str, dict[str, Any]] = {
    # --- Local (100% private, on-device, zero cloud egress) ---
    "ollama": {
        "kind": "local",
        "protocol": "ollama",
        "label": "Ollama (Local GPU/CPU)",
        "default_url": "http://127.0.0.1:11434",
        "default_model": "auto",
        "supports_vision": True,
        "supports_json_schema": True,
        "env_key": "",
        "docs": "https://ollama.com",
    },
    "local-openai": {
        "kind": "local",
        "protocol": "openai",
        "label": "Local OpenAI-Compat (llama-server / vLLM / LM Studio)",
        "default_url": "http://127.0.0.1:8080/v1",
        "default_model": "default",
        "supports_vision": True,
        "supports_json_schema": True,
        "env_key": "OBUNTU_LOCAL_API_KEY",
        "probe_urls": [
            "http://127.0.0.1:8080/v1",
            "http://127.0.0.1:1234/v1",
            "http://127.0.0.1:8000/v1",
        ],
    },
    # --- Subscriptions (OAuth / CLI-backed — uses existing subscription directly!) ---
    "claude-sub": {
        "kind": "subscription",
        "protocol": "cli",
        "cli": "claude",
        "install_item": "claude-code",
        "label": "Claude Pro / Max (via Claude Code CLI)",
        "default_model": "sonnet",
        "fast_model": "haiku",           # quick / summarise jobs: the plan's smallest model
        "supports_vision": False,
        "supports_json_schema": False,
        "login_cmd": ["claude", "auth", "login"],
        "auth_files": ["~/.claude/.credentials.json"],
    },
    "codex-sub": {
        "kind": "subscription",
        "protocol": "cli",
        "cli": "codex",
        "install_item": "codex-cli",
        "label": "ChatGPT Plus / Pro (via Codex CLI)",
        "default_model": "auto",
        "supports_vision": False,
        "supports_json_schema": False,
        "login_cmd": ["codex", "login"],
        "auth_files": ["~/.codex/auth.json"],
    },
    "gemini-sub": {
        "kind": "subscription",
        "protocol": "cli",
        "cli": "gemini",
        "install_item": "gemini-cli",
        "label": "Google Gemini (via Gemini CLI login)",
        "default_model": "auto",
        "supports_vision": False,
        "supports_json_schema": False,
        "login_cmd": ["gemini"],
        "auth_files": ["~/.gemini/oauth_creds.json"],
    },
    "opencode-sub": {
        "kind": "subscription",
        "protocol": "cli",
        "cli": "opencode",
        "install_item": "opencode",
        "label": "OpenCode (Multi-Provider / Local / Zen)",
        "default_model": "auto",
        "supports_vision": False,
        "supports_json_schema": False,
        "login_cmd": ["opencode", "auth", "login"],
        "auth_files": ["~/.local/share/opencode/auth.json"],
    },
    "grok-sub": {
        "kind": "subscription",
        "protocol": "cli",
        "cli": "grok",
        "install_item": "grok-cli",
        "label": "xAI Grok (via Grok Build CLI sign-in)",
        "default_model": "auto",
        "supports_vision": False,
        "supports_json_schema": False,
        "login_cmd": ["grok", "login"],
        "auth_files": ["~/.grok/auth.json"],
    },
    "antigravity-sub": {
        "kind": "subscription",
        "protocol": "cli",
        "cli": "agy",
        "install_item": "antigravity",
        "label": "Google Antigravity (via agy CLI login)",
        "default_model": "auto",
        "supports_vision": False,
        "supports_json_schema": True,
        "login_cmd": ["agy", "login"],
        "auth_files": [],
        # Antigravity 2.0 desktop app / IDE (agent manager); opened for coding tasks if present
        "app_bins": ["antigravity", "agy-app", "agy-ide", "/opt/antigravity/antigravity",
                     "/usr/share/antigravity/bin/antigravity"],
        "docs": "https://antigravity.google/docs/cli/reference/",
    },
    "cursor-sub": {
        "kind": "subscription",
        "protocol": "cli",
        "cli": "cursor-agent",
        "fallback_cli": "agent",
        "install_item": "cursor-cli",
        "label": "Cursor Subscription (via cursor-agent CLI)",
        "default_model": "auto",
        "supports_vision": False,
        "supports_json_schema": False,
        "login_cmd": ["cursor-agent", "login"],
        "auth_files": ["~/.cursor/auth.json", "~/.config/cursor/auth.json"],
    },
    "kiro-sub": {
        "kind": "subscription",
        "protocol": "cli",
        "cli": "kiro-cli",
        "install_item": "kiro-cli",
        "label": "AWS Kiro Subscription (via kiro-cli)",
        "default_model": "auto",
        "supports_vision": False,
        "supports_json_schema": False,
        "login_cmd": ["kiro-cli", "login"],
        "auth_files": ["~/.local/share/kiro-cli/data.sqlite3"],
    },
    "pi-sub": {
        "kind": "subscription",
        "protocol": "cli",
        "cli": "pi",
        "install_item": "pi-agent",
        "label": "Pi Coding Agent (Multi-Provider CLI)",
        "default_model": "auto",
        "supports_vision": False,
        "supports_json_schema": False,
        "login_cmd": ["pi", "--help"],
        "auth_files": ["~/.pi/agent/auth.json"],
    },
    "copilot-sub": {
        "kind": "subscription",
        "protocol": "cli",
        "cli": "copilot",
        "fallback_cli": "gh",
        "install_item": "copilot-cli",
        "label": "GitHub Copilot Subscription",
        "default_model": "auto",
        "supports_vision": False,
        "supports_json_schema": False,
        "login_cmd": ["gh", "auth", "login"],
        "auth_files": ["~/.config/gh/hosts.yml", "~/.config/github-copilot/hosts.json"],
    },
    # --- Direct Cloud APIs (pure Python stdlib, keys in Secret Service keyring) ---
    "anthropic": {
        "kind": "cloud",
        "protocol": "anthropic",
        "label": "Anthropic API (Claude)",
        "default_url": "https://api.anthropic.com/v1/messages",
        "default_model": "claude-sonnet-4-5",
        "fast_model": "claude-haiku-4-5",
        "supports_vision": True,
        "supports_json_schema": False,
        "env_key": "ANTHROPIC_API_KEY",
    },
    "openai": {
        "kind": "cloud",
        "protocol": "openai",
        "label": "OpenAI API (GPT)",
        "default_url": "https://api.openai.com/v1",
        "default_model": "gpt-4.1",
        "fast_model": "gpt-4.1-mini",
        "supports_vision": True,
        "supports_json_schema": True,
        "env_key": "OPENAI_API_KEY",
    },
    "gemini": {
        "kind": "cloud",
        "protocol": "gemini",
        "label": "Google Gemini API",
        "default_url": "https://generativelanguage.googleapis.com/v1beta",
        "default_model": "gemini-2.5-flash",
        "fast_model": "gemini-2.5-flash",
        "supports_vision": True,
        "supports_json_schema": True,
        "env_key": "GEMINI_API_KEY",
        "alt_env_keys": ["GOOGLE_API_KEY"],
    },
    "openrouter": {
        "kind": "cloud",
        "protocol": "openai",
        "label": "OpenRouter (300+ Models & Free Tiers)",
        "default_url": "https://openrouter.ai/api/v1",
        "default_model": "anthropic/claude-sonnet-4.5",
        "fast_model": "google/gemini-2.5-flash",
        "supports_vision": True,
        "supports_json_schema": True,
        "env_key": "OPENROUTER_API_KEY",
        "extra_headers": {"HTTP-Referer": "https://obuntu.local", "X-Title": "Obuntu AI"},
    },
    "opencode-zen": {
        "kind": "cloud",
        "protocol": "openai",
        "label": "OpenCode Zen (Curated Multi-Model API)",
        "default_url": "https://opencode.ai/zen/v1",
        "default_model": "big-pickle",
        "fast_model": "grok-code",
        "supports_vision": False,
        "supports_json_schema": True,
        "env_key": "OPENCODE_API_KEY",
    },
    "xai": {
        "kind": "cloud",
        "protocol": "openai",
        "label": "xAI API (Grok)",
        "default_url": "https://api.x.ai/v1",
        "default_model": "grok-3",
        "fast_model": "grok-3-mini",
        "supports_vision": True,
        "supports_json_schema": True,
        "env_key": "XAI_API_KEY",
    },
    "groq": {
        "kind": "cloud",
        "protocol": "openai",
        "label": "Groq API (Ultra-Fast Open Models)",
        "default_url": "https://api.groq.com/openai/v1",
        "default_model": "llama-3.3-70b-versatile",
        "fast_model": "llama-3.1-8b-instant",
        "supports_vision": False,
        "supports_json_schema": True,
        "env_key": "GROQ_API_KEY",
    },
    "deepseek": {
        "kind": "cloud",
        "protocol": "openai",
        "label": "DeepSeek API",
        "default_url": "https://api.deepseek.com/v1",
        "default_model": "deepseek-chat",
        "fast_model": "deepseek-chat",
        "supports_vision": False,
        "supports_json_schema": False,
        "env_key": "DEEPSEEK_API_KEY",
    },
    "mistral": {
        "kind": "cloud",
        "protocol": "openai",
        "label": "Mistral API",
        "default_url": "https://api.mistral.ai/v1",
        "default_model": "mistral-large-latest",
        "fast_model": "mistral-small-latest",
        "supports_vision": True,
        "supports_json_schema": True,
        "env_key": "MISTRAL_API_KEY",
    },
    "fireworks": {
        "kind": "cloud",
        "protocol": "openai",
        "label": "Fireworks AI API",
        "default_url": "https://api.fireworks.ai/inference/v1",
        "default_model": "accounts/fireworks/models/llama-v3p3-70b-instruct",
        "supports_vision": False,
        "supports_json_schema": True,
        "env_key": "FIREWORKS_API_KEY",
    },
    "together": {
        "kind": "cloud",
        "protocol": "openai",
        "label": "Together AI API",
        "default_url": "https://api.together.xyz/v1",
        "default_model": "meta-llama/Llama-3.3-70B-Instruct-Turbo",
        "supports_vision": False,
        "supports_json_schema": True,
        "env_key": "TOGETHER_API_KEY",
    },
    "custom": {
        "kind": "cloud",
        "protocol": "openai",
        "label": "Custom OpenAI/Anthropic-Compatible Endpoint",
        "default_url": "",
        "default_model": "default",
        "supports_vision": True,
        "supports_json_schema": True,
        "env_key": "OBUNTU_AI_API_KEY",
    },
}


# ---------------------------------------------------------------------------
# Policy, Redaction & Audit Helpers
# ---------------------------------------------------------------------------

MANAGED_AI_PATH = pathlib.Path("/etc/obuntu/managed/ai.json")   # written by obuntu-policy (enterprise/enforcers.py)

# managed key -> (section, key) in the effective policy
_MANAGED_MAP = {
    "mode": ("ai", "mode"),
    "allow_cloud_providers": ("ai", "allow_cloud_providers"),
    "allow_subscriptions": ("ai", "allow_subscriptions"),
    "approved_cloud_providers": ("ai", "approved_cloud_providers"),
    "allow_cloud_screenshots": ("computer", "allow_cloud_screenshots"),
    "cloud_screenshot_block_apps": ("computer", "cloud_screenshot_block_apps"),
    "computer_control": ("computer", "enabled"),
    "allow_mcp_control": ("computer", "allow_mcp_control"),
    "allow_remembered_grants": ("computer", "allow_remembered_grants"),
    "allow_secret_requests": ("computer", "allow_secret_requests"),
    "allow_phone_companion": ("computer", "allow_phone_companion"),
    "allow_phone_polkit": ("computer", "allow_phone_polkit"),
    "allow_phone_admin_commands": ("computer", "allow_phone_admin_commands"),
    "allow_phone_view": ("computer", "allow_phone_view"),
    "allow_phone_while_locked": ("computer", "allow_phone_while_locked"),
    "phone_require_post_quantum": ("computer", "phone_require_post_quantum"),
    "phone_polkit_min_pair_hours": ("computer", "phone_polkit_min_pair_hours"),
    "phone_require_webauthn_uv": ("computer", "phone_require_webauthn_uv"),
}


def load_managed() -> dict[str, Any] | None:
    """The organisation's AI / voice settings (None when the machine isn't managed)."""
    try:
        d = json.loads(MANAGED_AI_PATH.read_text())
    except (OSError, ValueError):
        return None
    d = d if isinstance(d, dict) and d.get("managed") else None
    try:                                  # a role (helpdesk, user...) can only be limited further, never loosened
        from enterprise import permissions
        return permissions.narrow_ai(d)
    except Exception:
        return d


def apply_managed(pol: dict[str, Any], managed: dict[str, Any] | None) -> dict[str, Any]:
    """Organisation settings win over /etc/obuntu/ai-policy.toml and anything the user picked.
    pol["managed"] = {"org": ..., "keys": ["ai.mode", ...]} so panels can say who set what."""
    pol.setdefault("voice", {"cloud_allowed": True})
    if not managed:
        pol["managed"] = None
        return pol
    keys: list[str] = []
    for k, v in (managed.get("ai") or {}).items():
        if k in _MANAGED_MAP and v is not None:
            sec, key = _MANAGED_MAP[k]
            pol[sec][key] = v
            keys.append(f"ai.{k}")
    vc = (managed.get("voice") or {}).get("cloud_dictation")
    if vc is not None:
        pol["voice"]["cloud_allowed"] = bool(vc)
        keys.append("voice.cloud_dictation")
    pol["managed"] = {"org": str(managed.get("org") or "your organisation"), "keys": sorted(keys)}
    return pol


def managed_label(key: str, pol: dict[str, Any] | None = None) -> str:
    """'Set by Example Ltd' when the organisation sets `key` (e.g. 'ai.mode'), else ''."""
    m = (pol or load_full_policy()).get("managed")
    return f"Set by {m['org']}" if m and key in m.get("keys", []) else ""


def load_full_policy() -> dict[str, Any]:
    ai = {
        "mode": "local",
        "backend": "auto",
        "ollama_url": "http://127.0.0.1:11434",
        "openai_compat_url": "",
        "openai_compat_api_key_env": "OBUNTU_AI_API_KEY",
        "model": "auto",
        "ollama_model": "auto",
        "vision_model": "auto",
        "auto_unload_minutes": 5,
        "redact_pii": True,
        "allow_cloud_providers": False,
        "allow_subscriptions": False,
        "approved_cloud_providers": [],
        "log_audit_trail": True,
    }
    computer = {
        "enabled": True,
        "require_confirmation": True,
        "mouse_takeover": True,
        "mcp_mouse_takeover": False,
        "allow_cloud_screenshots": False,
        "cloud_screenshot_block_apps": [],
        "allow_clipboard_read": False,
        "max_steps": 20,
        "allow_mcp_control": True,
        "remember_grants": True,
        "allow_remembered_grants": True,
        "allow_secret_requests": True,
        "allow_phone_companion": True,
        "allow_phone_polkit": True,
        "allow_phone_admin_commands": True,
        "allow_phone_view": True,
        "allow_phone_while_locked": True,
        "phone_require_post_quantum": False,
        "phone_polkit_min_pair_hours": 0,
        "phone_require_webauthn_uv": False,
        "browser_cdp": "auto",
    }
    if POLICY_PATH.is_file():
        try:
            raw = tomllib.loads(POLICY_PATH.read_text())
            ai.update(raw.get("ai", {}))
            computer.update(raw.get("computer", {}))
        except Exception:
            pass
    return apply_managed({"ai": ai, "computer": computer, "voice": {"cloud_allowed": True}}, load_managed())


def voice_cloud_allowed() -> bool:
    return bool(load_full_policy().get("voice", {}).get("cloud_allowed", True))


def load_policy() -> dict[str, Any]:
    return load_full_policy()["ai"]


def load_computer_policy() -> dict[str, Any]:
    return load_full_policy()["computer"]


def redact_text(text: str) -> str:
    patterns = [
        (r"-----BEGIN [A-Z ]+ PRIVATE KEY-----[\s\S]*?-----END [A-Z ]+ PRIVATE KEY-----", "<REDACTED_PRIVATE_KEY>"),
        (r"\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9_]{20,}\b", "<REDACTED_GH_TOKEN>"),
        (r"\b(?:sk-ant-|sk-proj-|sk-or-|sk-)[A-Za-z0-9_-]{16,}\b", "<REDACTED_API_KEY>"),
        (r"\bAIza[0-9A-Za-z_-]{30,}\b", "<REDACTED_GOOGLE_KEY>"),
        (r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b", "<REDACTED_AWS_KEY>"),
        (r"\b[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}\b", "<REDACTED_EMAIL>"),
        (r"\b(?:[0-9]{1,3}\.){3}[0-9]{1,3}\b", "<REDACTED_IP>"),
        (r"(?i)\b(password|passwd|secret|token|api[_-]?key|bearer)\s*[:=]\s*['\"]?[^\s'\"]{6,}", r"\1=<REDACTED>"),
    ]
    out = text
    for pat, repl in patterns:
        out = re.sub(pat, repl, out)
    return out


def audit_log(action: str, provider: str, model: str, chars_in: int, chars_out: int, cfg: dict[str, Any]) -> None:
    if not cfg.get("log_audit_trail", True):
        return
    try:
        USER_STATE_DIR.mkdir(parents=True, exist_ok=True)
        with AUDIT_LOG.open("a") as f:
            f.write(json.dumps({
                "ts": datetime.datetime.now(datetime.timezone.utc).isoformat(),
                "action": action,
                "provider": provider,
                "model": model,
                "chars_in": chars_in,
                "chars_out": chars_out,
                "redacted": bool(cfg.get("redact_pii", True)),
            }) + "\n")
    except Exception:
        pass


# ---------------------------------------------------------------------------
# User Provider Config (~/.config/obuntu/ai-providers.toml) & Secret Keyring
# ---------------------------------------------------------------------------

def load_user_providers() -> dict[str, Any]:
    data: dict[str, Any] = {"routes": {}, "providers": {}}
    if PROVIDERS_CFG_PATH.is_file():
        try:
            raw = tomllib.loads(PROVIDERS_CFG_PATH.read_text())
            data["routes"] = dict(raw.get("routes", {}))
            data["providers"] = {k: dict(v) for k, v in raw.get("providers", {}).items() if isinstance(v, dict)}
        except Exception:
            pass
    return data


def _toml_val(v: Any) -> str:
    if isinstance(v, bool):
        return "true" if v else "false"
    if isinstance(v, (int, float)):
        return str(v)
    if isinstance(v, list):
        return "[" + ", ".join(_toml_val(x) for x in v) + "]"
    s = str(v).replace("\\", "\\\\").replace('"', '\\"')
    return f'"{s}"'


def _sanitize_providers_data(data: dict[str, Any]) -> dict[str, Any]:
    """Never serialize raw API keys, secrets, or tokens into plaintext TOML."""
    clean_provs: dict[str, dict[str, Any]] = {}
    for pid, pcfg in (data.get("providers") or {}).items():
        if isinstance(pcfg, dict):
            clean_provs[pid] = {k: v for k, v in pcfg.items() if k not in ("api_key", "secret", "token")}
    return {
        "routes": {k: v for k, v in (data.get("routes") or {}).items() if v},
        "providers": clean_provs,
    }


def save_user_providers(data: dict[str, Any]) -> None:
    USER_CFG_DIR.mkdir(parents=True, exist_ok=True)
    clean = _sanitize_providers_data(data)
    try:
        import tomli_w  # type: ignore
        PROVIDERS_CFG_PATH.write_text(tomli_w.dumps(clean))
        return
    except Exception:
        pass

    lines = [
        "# Obuntu User AI Providers & Task Routing (API keys live in system keyring, never here!)",
        "",
        "[routes]",
    ]
    for k, v in sorted(clean["routes"].items()):
        lines.append(f"{k} = {_toml_val(v)}")
    lines.append("")
    for pid, pcfg in sorted(clean["providers"].items()):
        lines.append(f'[providers."{pid}"]')
        for k, v in sorted(pcfg.items()):
            lines.append(f"{k} = {_toml_val(v)}")
        lines.append("")
    PROVIDERS_CFG_PATH.write_text("\n".join(lines).rstrip() + "\n")


def _keyring_available() -> bool:
    return bool(shutil.which("secret-tool") and os.environ.get("DBUS_SESSION_BUS_ADDRESS"))


def _write_fallback_secrets(sec: dict[str, str]) -> None:
    USER_CFG_DIR.mkdir(parents=True, exist_ok=True)
    tmp = FALLBACK_SECRETS_PATH.with_suffix(f".{os.getpid()}.tmp")
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as f:
            f.write(json.dumps(sec, indent=2) + "\n")
    except Exception:
        tmp.unlink(missing_ok=True)
        raise
    os.replace(tmp, FALLBACK_SECRETS_PATH)


def get_api_key_with_source(provider_id: str) -> tuple[str, str]:
    meta = PROVIDER_CATALOG.get(provider_id, {})
    env_names = []
    if meta.get("env_key"):
        env_names.append(meta["env_key"])
    env_names.extend(meta.get("alt_env_keys") or [])
    for env_name in env_names:
        val = os.environ.get(env_name, "").strip()
        if val:
            return val, "env"

    if _keyring_available():
        try:
            r = subprocess.run(
                ["secret-tool", "lookup", "service", KEYRING_SERVICE, "provider", provider_id],
                capture_output=True, text=True, timeout=3,
            )
            if r.returncode == 0 and r.stdout.strip():
                return r.stdout.strip(), "keyring"
        except Exception:
            pass

    if FALLBACK_SECRETS_PATH.is_file():
        try:
            sec = json.loads(FALLBACK_SECRETS_PATH.read_text())
            val = str(sec.get(provider_id, "")).strip()
            if val:
                return val, "file-0600"
        except Exception:
            pass

    return "", "none"


def get_api_key(provider_id: str) -> str:
    return get_api_key_with_source(provider_id)[0]


def store_api_key(provider_id: str, api_key: str) -> str:
    """Stores API key in system keyring (or atomic 0600 fallback if headless). Returns storage backend name."""
    api_key = api_key.strip()
    if not api_key:
        return "none"
    if _keyring_available():
        try:
            r = subprocess.run(
                [
                    "secret-tool", "store",
                    f"--label=Obuntu AI ({provider_id})",
                    "service", KEYRING_SERVICE,
                    "provider", provider_id,
                ],
                input=api_key, text=True, capture_output=True, timeout=5,
            )
            if r.returncode == 0:
                return "keyring"
        except Exception:
            pass

    sec: dict[str, str] = {}
    if FALLBACK_SECRETS_PATH.is_file():
        try:
            sec = json.loads(FALLBACK_SECRETS_PATH.read_text())
        except Exception:
            sec = {}
    sec[provider_id] = api_key
    _write_fallback_secrets(sec)
    return "file-0600 (headless fallback — unlock keyring for encrypted Secret Service)"


def delete_api_key(provider_id: str) -> None:
    if _keyring_available():
        try:
            subprocess.run(
                ["secret-tool", "clear", "service", KEYRING_SERVICE, "provider", provider_id],
                capture_output=True, timeout=3,
            )
        except Exception:
            pass
    if FALLBACK_SECRETS_PATH.is_file():
        try:
            sec = json.loads(FALLBACK_SECRETS_PATH.read_text())
            if provider_id in sec:
                del sec[provider_id]
                _write_fallback_secrets(sec)
        except Exception:
            pass


# ---------------------------------------------------------------------------
# Provider Discovery, Auth Inspection & Policy Checks
# ---------------------------------------------------------------------------

def is_local_url(url: str) -> bool:
    u = (url or "").strip()
    if not u:
        return False
    try:
        parsed = urllib.parse.urlparse(u)
        return parsed.scheme in ("http", "https") and (parsed.hostname or "").lower() in ("127.0.0.1", "localhost", "::1")
    except Exception:
        return False


_OLLAMA_SHOW_CACHE: dict[tuple[str, str], tuple[float, dict[str, Any]]] = {}
_CLOUD_TAG_RE = re.compile(r"(?:^|[-:/.])cloud(?:$|[:/.-])", re.IGNORECASE)


def is_ollama_cloud_tag(name: str) -> bool:
    return bool(_CLOUD_TAG_RE.search((name or "").strip()))


def _b64_image_mime(img_b64: str) -> str:
    s = (img_b64 or "").lstrip()
    if s.startswith("/9j/"):
        return "image/jpeg"
    if s.startswith("UklGR"):
        return "image/webp"
    return "image/png"


def _ollama_info_is_remote(info: dict[str, Any] | None) -> bool:
    if not isinstance(info, dict):
        return False
    details = info.get("details") if isinstance(info.get("details"), dict) else {}
    return bool(
        info.get("remote_host")
        or info.get("remote_model")
        or details.get("remote_host")
        or details.get("remote_model")
    )


def ollama_show_model(model: str, ollama_url: str = "http://127.0.0.1:11434") -> dict[str, Any] | None:
    """Queries Ollama `/api/show` (cached 30s) to inspect real capabilities & remote-proxy metadata. Returns None on failure."""
    base = ollama_url.rstrip("/")
    key = (base, model)
    now = time.monotonic()
    cached = _OLLAMA_SHOW_CACHE.get(key)
    if cached is not None and (now - cached[0]) < 30.0:
        return cached[1]
    try:
        info = _http_post_json(f"{base}/api/show", {"model": model}, {}, timeout=4)
        if isinstance(info, dict):
            _OLLAMA_SHOW_CACHE[key] = (now, info)
            return info
    except Exception:
        pass
    return None


def ollama_list_models(ollama_url: str = "http://127.0.0.1:11434", *, exclude_cloud: bool = False) -> list[dict[str, Any]]:
    try:
        with urllib.request.urlopen(f"{ollama_url.rstrip('/')}/api/tags", timeout=2) as resp:
            raw_models = json.loads(resp.read().decode()).get("models")
            models = raw_models if isinstance(raw_models, list) else []
    except Exception:
        return []
    if not exclude_cloud:
        return [m for m in models if isinstance(m, dict)]
    out: list[dict[str, Any]] = []
    for m in models:
        if not isinstance(m, dict):
            continue
        nm = str(m.get("name", ""))
        mdl_field = str(m.get("model", ""))
        if _ollama_info_is_remote(m) or is_ollama_cloud_tag(nm) or is_ollama_cloud_tag(mdl_field):
            continue
        out.append(m)
    return out


def probe_local_openai(user_url: str = "") -> tuple[str, list[str]]:
    urls = []
    if user_url:
        urls.append(user_url.rstrip("/"))
    for u in PROVIDER_CATALOG["local-openai"].get("probe_urls", []):
        if u not in urls:
            urls.append(u)
    for base in urls:
        try:
            with urllib.request.urlopen(f"{base}/models", timeout=1.2) as resp:
                data = json.loads(resp.read().decode())
                models = [m.get("id", "") for m in data.get("data", []) if m.get("id")]
                return base, models
        except Exception:
            pass
    return "", []


_CLI_AUTH_CACHE: dict[str, tuple[float, bool]] = {}
STRICT_AUTH_CLIS = ("claude", "codex", "gemini", "agy", "grok")


def _gemini_account_active() -> bool:
    try:
        data = json.loads((pathlib.Path.home() / ".gemini/google_accounts.json").read_text())
        return bool(data.get("active"))
    except Exception:
        return False


def _sub_auth_detected(meta: dict[str, Any]) -> tuple[bool, bool]:
    """Returns (cli_installed, auth_likely_present)."""
    cli = meta.get("cli", "")
    fb = meta.get("fallback_cli", "")
    installed = bool((cli and shutil.which(cli)) or (fb and shutil.which(fb)))
    if installed and fb == "gh" and not (cli and shutil.which(cli)):
        # `gh` alone is not Copilot: it needs the gh-copilot extension
        ext = pathlib.Path(os.path.expanduser("~/.local/share/gh/extensions/gh-copilot"))
        installed = ext.exists()
    if not installed:
        return False, False
    for p in meta.get("auth_files", []):
        fp = pathlib.Path(os.path.expanduser(p))
        if fp.is_file() and fp.stat().st_size > 2:
            return True, True
    if cli == "gemini" and _gemini_account_active():
        return True, True
    if cli == "codex":
        now = time.monotonic()
        cached = _CLI_AUTH_CACHE.get("codex")
        if cached is not None and (now - cached[0]) < 30.0:
            if cached[1]:
                return True, True
        else:
            authed = False
            try:
                r = subprocess.run([shutil.which(cli) or cli, "login", "status"], capture_output=True, text=True, timeout=3)
                authed = r.returncode == 0 and "not logged in" not in (r.stdout + r.stderr).lower()
            except Exception:
                authed = False
            _CLI_AUTH_CACHE["codex"] = (now, authed)
            if authed:
                return True, True
    if cli == "agy":
        # Fast local auth status check (`agy login --status` exits 0 if signed in), cached 30s per process
        now = time.monotonic()
        cached = _CLI_AUTH_CACHE.get("agy")
        if cached is not None and (now - cached[0]) < 30.0:
            return True, cached[1]
        authed = False
        try:
            r = subprocess.run(["agy", "login", "--status"], capture_output=True, text=True, timeout=4,
                               stdin=subprocess.DEVNULL)
            authed = (r.returncode == 0)
        except Exception:
            authed = False
        _CLI_AUTH_CACHE["agy"] = (now, authed)
        return True, authed
    # Check env var fallbacks for subscription CLIs
    if cli == "claude" and os.environ.get("ANTHROPIC_API_KEY"):
        return True, True
    if cli == "codex" and (os.environ.get("OPENAI_API_KEY") or os.environ.get("CODEX_API_KEY")):
        return True, True
    if cli == "gemini" and (os.environ.get("GEMINI_API_KEY") or os.environ.get("GOOGLE_API_KEY")):
        return True, True
    if cli == "grok" and os.environ.get("XAI_API_KEY"):
        return True, True
    if cli == "cursor-agent" and os.environ.get("CURSOR_API_KEY"):
        return True, True
    if cli == "pi" and any(os.environ.get(k) for k in ("ANTHROPIC_API_KEY", "OPENAI_API_KEY", "GEMINI_API_KEY", "OPENROUTER_API_KEY")):
        return True, True
    return True, False


def policy_allows(provider_id: str, cfg: dict[str, Any], custom_url: str = "") -> tuple[bool, str]:
    meta = PROVIDER_CATALOG.get(provider_id)
    if not meta:
        return False, f"Unknown provider: {provider_id}"
    kind = meta["kind"]
    if kind == "local":
        return True, "local"
    if provider_id == "custom" and is_local_url(custom_url):
        return True, "local-custom"

    mode = str(cfg.get("mode", "local")).lower()
    if mode == "local":
        return False, (
            f"Blocked by /etc/obuntu/ai-policy.toml (mode=local). "
            f"Enable hybrid mode with: sudo obuntu-ai policy hybrid"
        )

    if kind == "subscription":
        if not (cfg.get("allow_subscriptions", False) or cfg.get("allow_cloud_providers", False)):
            return False, (
                f"Subscription provider '{provider_id}' blocked by policy (allow_subscriptions=false). "
                f"Run: sudo obuntu-ai policy hybrid"
            )
    elif kind == "cloud":
        if not cfg.get("allow_cloud_providers", False):
            return False, (
                f"Cloud API '{provider_id}' blocked by policy (allow_cloud_providers=false). "
                f"Run: sudo obuntu-ai policy hybrid"
            )

    approved = cfg.get("approved_cloud_providers") or []
    if approved and provider_id not in approved:
        return False, f"Provider '{provider_id}' is not in approved_cloud_providers ({', '.join(approved)})."
    return True, "allowed"


def inspect_all_providers(cfg: dict[str, Any] | None = None, *, local_only: bool = False) -> list[dict[str, Any]]:
    cfg = cfg or load_policy()
    ucfg = load_user_providers()
    mode_low = str(cfg.get("mode", "local")).lower()
    ollama_models = [
        m["name"]
        for m in ollama_list_models(cfg.get("ollama_url", "http://127.0.0.1:11434"), exclude_cloud=(mode_low == "local"))
        if m.get("name")
    ]
    local_oai_cfg_url = (ucfg.get("providers", {}).get("local-openai", {}).get("base_url") or
                         (cfg.get("openai_compat_url", "") if is_local_url(cfg.get("openai_compat_url", "")) else ""))
    local_oai_url, local_oai_models = probe_local_openai(local_oai_cfg_url)

    out = []
    for pid, meta in PROVIDER_CATALOG.items():
        kind = meta["kind"]
        if local_only and kind != "local":
            continue
        up = ucfg.get("providers", {}).get(pid, {})
        custom_url = up.get("base_url", meta.get("default_url", ""))
        allowed, policy_reason = policy_allows(pid, cfg, custom_url=custom_url)

        configured = False
        ready = False
        sub_installed = True
        detail = ""
        models: list[str] = []

        if pid == "ollama":
            configured = bool(shutil.which("ollama") or ollama_models)
            ready = bool(ollama_models)
            models = ollama_models
            detail = f"{len(ollama_models)} model(s)" if ollama_models else ("installed, pull a model" if shutil.which("ollama") else "not installed")
        elif pid == "local-openai":
            configured = bool(local_oai_url)
            ready = bool(local_oai_url)
            models = local_oai_models
            detail = f"{local_oai_url} ({len(local_oai_models)} models)" if local_oai_url else "no local server on :8080/:1234/:8000"
        elif kind == "subscription":
            cli_ok, auth_ok = _sub_auth_detected(meta)
            sub_installed = cli_ok
            # CLIs whose sign-in we can actually detect must really be signed in: a stale
            # `enabled = true` from an abandoned sign-in made the Hub offer a model that
            # then failed (or popped a browser login) on first use.
            strict = meta.get("cli") in STRICT_AUTH_CLIS
            configured = cli_ok and (auth_ok or (not strict and bool(up.get("enabled"))))
            ready = configured and allowed
            if not cli_ok:
                detail = f"CLI '{meta['cli']}' not installed (obuntu-install-item {meta['install_item']})"
            elif auth_ok:
                detail = "CLI installed & signed in"
            else:
                detail = f"CLI installed (run: {' '.join(meta['login_cmd'])})"
        else:
            key, src = get_api_key_with_source(pid)
            has_url = bool(custom_url)
            configured = bool(key and has_url)
            ready = configured and allowed
            if key:
                detail = f"API key ({src})"
                if pid == "custom" and not has_url:
                    detail = "API key set, needs base_url"
            else:
                detail = f"not connected (obuntu-ai connect {pid})"

        out.append({
            "id": pid,
            "kind": kind,
            "protocol": meta["protocol"],
            "label": meta["label"],
            "model": up.get("model") or meta.get("default_model", "auto"),
            "base_url": custom_url,
            "configured": configured,
            "policy_allowed": allowed,
            "policy_reason": policy_reason,
            "ready": ready,
            "supports_vision": bool(meta.get("supports_vision", False)),
            "supports_json_schema": bool(meta.get("supports_json_schema", False)),
            "models": models[:12],
            "detail": detail,
            # Lets the AI Hub offer a one-click install before sign-in
            "installed": ((bool(shutil.which("ollama")) or bool(ollama_models)) if pid == "ollama" else
                          sub_installed),
            "signed_in": (kind != "subscription") or configured,
            "install_item": meta.get("install_item", ""),
            # Desktop app / agent manager to hand coding tasks to (Antigravity)
            "app": antigravity_app() if pid == "antigravity-sub" else "",
        })
    return out


# ---------------------------------------------------------------------------
# Smart Model Resolution & Task Routing ("Best Model for the Job")
# ---------------------------------------------------------------------------

VISION_MODEL_HINTS = (
    "gui-owl", "ui-tars", "fara", "mai-ui", "holo2", "qwen3-vl", "qwen2.5vl",
    "qwen2-vl", "gemma3", "gemma4", "llama3.2-vision", "minicpm-v",
    "pixtral", "llava", "moondream", "vision", "vl",
)


def is_vision_model_name(name: str) -> bool:
    low = (name or "").lower()
    return any(hint in low for hint in VISION_MODEL_HINTS)


def resolve_ollama_model(cfg: dict[str, Any], explicit: str | None = None, require_vision: bool = False, prefer_computer: bool = False) -> str | None:
    ollama_url = cfg.get("ollama_url", "http://127.0.0.1:11434")
    is_local_mode = str(cfg.get("mode", "local")).lower() == "local"
    installed = ollama_list_models(ollama_url, exclude_cloud=is_local_mode)
    names = [m["name"] for m in installed if m.get("name")]
    if explicit and explicit != "auto":
        if is_local_mode and is_ollama_cloud_tag(explicit):
            return None
        return explicit

    if require_vision:
        pol_v = cfg.get("vision_model", "auto")
        if pol_v and pol_v != "auto" and not (is_local_mode and is_ollama_cloud_tag(pol_v)) and (not names or pol_v in names):
            return pol_v
        for hint in VISION_MODEL_HINTS:
            for n in names:
                if hint in n.lower():
                    return n
        # Fallback: inspect real Ollama /api/show capabilities for custom/renamed vision models
        for n in names[:8]:
            info = ollama_show_model(n, ollama_url)
            if is_local_mode and _ollama_info_is_remote(info):
                continue
            caps = (info or {}).get("capabilities") or []
            if isinstance(caps, list) and "vision" in [str(c).lower() for c in caps]:
                return n
        return None

    if prefer_computer:
        for pref in ("obuntu-pilot:latest", "obuntu-pilot"):
            if pref in names:
                return pref

    if USER_MODEL_FILE.is_file():
        u = USER_MODEL_FILE.read_text().strip()
        if u and not (is_local_mode and is_ollama_cloud_tag(u)) and (not names or u in names or f"{u}:latest" in names):
            return u

    pol_m = cfg.get("model", cfg.get("ollama_model", "auto"))
    if pol_m and pol_m != "auto" and not (is_local_mode and is_ollama_cloud_tag(pol_m)):
        return pol_m

    for pref in ("obuntu-sys:latest", "obuntu-sys"):
        if pref in names:
            return pref

    if BENCH_FILE.is_file():
        try:
            best = json.loads(BENCH_FILE.read_text()).get("recommended")
            if best and best in names:
                return best
        except Exception:
            pass

    # Prefer strong instruction/tool-following local models for computer/general tasks
    tool_hints = ("qwen3", "qwen2.5", "gemma4", "gemma3", "llama3.3", "llama3.2", "mistral", "phi4", "deepseek", "glm")
    for hint in tool_hints:
        for n in names:
            if hint in n.lower() and "embed" not in n.lower():
                return n

    for n in names:
        if "embed" not in n.lower():
            return n
    return None


def parse_target_spec(spec: str) -> tuple[str, str | None]:
    """Parses 'anthropic:claude-sonnet-4-5', 'ollama:qwen3:8b', or 'claude-sub'."""
    spec = (spec or "").strip()
    if not spec:
        return "", None
    if spec in PROVIDER_CATALOG:
        return spec, None
    for pid in sorted(PROVIDER_CATALOG.keys(), key=len, reverse=True):
        if spec.startswith(pid + ":"):
            return pid, spec[len(pid) + 1:].strip() or None
    # Bare model name -> assume ollama unless an explicit provider was set
    return "ollama", spec


def build_candidate_chain(
    cfg: dict[str, Any],
    role: str = "default",
    explicit_provider: str | None = None,
    explicit_model: str | None = None,
    require_vision: bool = False,
    providers_status: list[dict[str, Any]] | None = None,
) -> list[tuple[str, str | None]]:
    """
    Returns ordered list of (provider_id, model_or_none) candidates respecting
    policy mode (local / hybrid / cloud) and user task routes.
    Short-circuits explicit provider/model overrides without invoking keyring/HTTP probes.
    """
    candidates: list[tuple[str, str | None]] = []

    def add(pid: str, mdl: str | None) -> None:
        if not pid or pid not in PROVIDER_CATALOG:
            return
        if require_vision and not PROVIDER_CATALOG[pid].get("supports_vision", False):
            return
        pair = (pid, mdl)
        if pair not in candidates:
            candidates.append(pair)

    # 1. Explicit CLI overrides (zero unnecessary keyring/HTTP probing!)
    if explicit_provider:
        p, m = parse_target_spec(explicit_provider)
        add(p, explicit_model or m)
        return candidates

    if explicit_model and ":" in explicit_model:
        for pid in sorted(PROVIDER_CATALOG.keys(), key=len, reverse=True):
            if explicit_model.startswith(pid + ":"):
                add(pid, explicit_model[len(pid) + 1:].strip() or None)
                return candidates

    ucfg = load_user_providers()
    routes = ucfg.get("routes", {})
    mode = str(cfg.get("mode", "local")).lower()
    # In mode=local, avoid probing cloud keyrings / subscription CLI subprocesses on every step!
    status_list = (
        providers_status
        if providers_status is not None
        else inspect_all_providers(cfg, local_only=(mode == "local"))
    )
    status_map = {p["id"]: p for p in status_list}

    # 2. User-configured route for this role, then 'default' route
    for rk in (role, "default"):
        spec = routes.get(rk, "")
        if spec:
            p, m = parse_target_spec(spec)
            st = status_map.get(p)
            if st and st["ready"]:
                add(p, explicit_model or m or st["model"])

    # 3. Mode-based automatic ordering
    ready_local = [p for p in status_map.values() if p["kind"] == "local" and p["ready"]]
    ready_cloud = [p for p in status_map.values() if p["kind"] == "cloud" and p["ready"]]
    ready_subs = [p for p in status_map.values() if p["kind"] == "subscription" and p["ready"]]

    # Prefer smart/fast model variants when role == 'fast'
    def pick_model(pinfo: dict[str, Any]) -> str | None:
        if explicit_model:
            return explicit_model
        meta = PROVIDER_CATALOG[pinfo["id"]]
        if role == "fast" and meta.get("fast_model") and not ucfg.get("providers", {}).get(pinfo["id"], {}).get("model"):
            return meta["fast_model"]
        return pinfo["model"]

    if mode == "local":
        for p in ready_local:
            add(p["id"], pick_model(p))
    elif mode == "cloud":
        for p in ready_cloud + ready_subs + ready_local:
            add(p["id"], pick_model(p))
    else:
        # hybrid: for smart/computer/code/vision prefer configured cloud/sub if ready, else local;
        # for default/fast try local first if fast model installed, then cloud/sub!
        if role in ("smart", "code", "vision", "computer"):
            for p in ready_cloud + ready_subs + ready_local:
                add(p["id"], pick_model(p))
        else:
            for p in ready_local + ready_cloud + ready_subs:
                add(p["id"], pick_model(p))

    # 4. Legacy policy openai_compat_url fallback
    oai_url = cfg.get("openai_compat_url", "").strip()
    if oai_url and ("custom", None) not in candidates:
        allowed, _ = policy_allows("custom", cfg, custom_url=oai_url)
        if allowed:
            add("custom", explicit_model or "default")

    return candidates


# ---------------------------------------------------------------------------
# Protocol Drivers (Pure Stdlib — Zero External SDK Dependencies)
# ---------------------------------------------------------------------------

def _http_post_json(url: str, payload: dict[str, Any], headers: dict[str, str], timeout: int = 90) -> dict[str, Any]:
    req = urllib.request.Request(
        url,
        data=json.dumps(payload).encode("utf-8"),
        headers={"Content-Type": "application/json", **headers},
        method="POST",
    )
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            return json.loads(resp.read().decode("utf-8"))
    except urllib.error.HTTPError as e:
        body = ""
        try:
            body = e.read().decode("utf-8", errors="ignore")[:400]
        except Exception:
            pass
        raise RuntimeError(f"HTTP {e.code}: {body or e.reason}") from e


def _call_ollama(
    messages: list[dict[str, str]],
    system_prompt: str,
    cfg: dict[str, Any],
    model: str | None,
    images_b64: list[str] | None,
    json_schema: dict[str, Any] | None,
    temperature: float,
    timeout: int,
    prefer_computer: bool = False,
    think: bool | None = None,
    max_tokens: int | None = None,
    allow_cloud_screenshots: bool = False,
    task: str = "",
) -> tuple[str, str]:
    ollama_url = cfg.get("ollama_url", "http://127.0.0.1:11434").rstrip("/")
    mode = str(cfg.get("mode", "local")).lower()
    if mode == "local" and model and model != "auto" and is_ollama_cloud_tag(model):
        raise RuntimeError(f"Blocked Ollama cloud-proxied model '{model}' in mode=local (switch policy to hybrid to allow cloud).")
    chosen = resolve_ollama_model(cfg, explicit=model, require_vision=bool(images_b64), prefer_computer=prefer_computer)
    if not chosen:
        if images_b64:
            raise RuntimeError("No local Ollama vision model installed (e.g. `obuntu-computer models --pull qwen3-vl-2b`)")
        raise RuntimeError("No local Ollama model installed (run `obuntu-ai discover` then `ollama pull <model>`)")

    # Enforce strict local-only & computer-screenshot data boundaries across local, hybrid, and cloud policies!
    approved = [str(p).lower() for p in (cfg.get("approved_cloud_providers") or [])]
    cloud_allowed_by_policy = (
        mode != "local"
        and bool(cfg.get("allow_cloud_providers", False))
        and (not approved or "ollama" in approved or "ollama-cloud" in approved)
    )
    screenshot_blocks_cloud = bool(images_b64) and task.startswith("computer") and not allow_cloud_screenshots
    forbid_cloud = (not cloud_allowed_by_policy) or screenshot_blocks_cloud

    info: dict[str, Any] | None = None
    if forbid_cloud:
        block_reason = (
            "[computer].allow_cloud_screenshots=false"
            if screenshot_blocks_cloud and cloud_allowed_by_policy
            else f"policy mode={mode} / cloud disabled"
        )
        if is_ollama_cloud_tag(chosen):
            raise RuntimeError(f"Blocked Ollama cloud-proxied model '{chosen}' ({block_reason}).")
        info = ollama_show_model(chosen, ollama_url)
        if info is None:
            raise RuntimeError(
                f"Could not verify Ollama model '{chosen}' via /api/show while remote/cloud proxying is blocked ({block_reason})."
            )
        if _ollama_info_is_remote(info):
            raise RuntimeError(f"Blocked Ollama remote/cloud model '{chosen}' ({block_reason}).")
    elif images_b64:
        info = ollama_show_model(chosen, ollama_url)

    if images_b64 and isinstance(info, dict) and isinstance(info.get("capabilities"), list):
        caps_low = [str(c).lower() for c in info["capabilities"]]
        if caps_low and "vision" not in caps_low:
            raise RuntimeError(f"Ollama model '{chosen}' does not advertise vision capability (pick a vision model via `obuntu-computer models --pick`).")

    chat_msgs: list[dict[str, Any]] = []
    if system_prompt:
        chat_msgs.append({"role": "system", "content": system_prompt})
    for idx, m in enumerate(messages):
        item: dict[str, Any] = {"role": m["role"], "content": m["content"]}
        if images_b64 and idx == len(messages) - 1 and m["role"] == "user":
            item["images"] = images_b64
        chat_msgs.append(item)

    opts: dict[str, Any] = {"temperature": temperature}
    if max_tokens is not None and max_tokens > 0:
        opts["num_predict"] = int(max_tokens)

    payload: dict[str, Any] = {
        "model": chosen,
        "messages": chat_msgs,
        "stream": False,
        "options": opts,
    }
    if think is not None:
        payload["think"] = bool(think)
    if json_schema:
        # Native Ollama GBNF grammar-constrained JSON output — guarantees valid JSON even on 3B-8B local models!
        payload["format"] = json_schema

    url = f"{ollama_url}/api/chat"
    try:
        data = _http_post_json(url, payload, {}, timeout=timeout)
    except RuntimeError as e:
        # Older Ollama builds or models that reject the `think` flag fall back cleanly
        if "think" in payload and str(e).startswith(("HTTP 400:", "HTTP 422:")):
            payload.pop("think", None)
            data = _http_post_json(url, payload, {}, timeout=timeout)
        else:
            raise
    ans = (data.get("message", {}).get("content") or data.get("response") or "").strip()
    return ans, f"ollama:{chosen}"


def _call_openai_compat(
    provider_id: str,
    base_url: str,
    api_key: str,
    messages: list[dict[str, str]],
    system_prompt: str,
    model: str,
    images_b64: list[str] | None,
    json_schema: dict[str, Any] | None,
    temperature: float,
    timeout: int,
    extra_headers: dict[str, str] | None = None,
    think: bool | None = None,
    max_tokens: int | None = None,
) -> tuple[str, str]:
    headers = dict(extra_headers or {})
    if api_key:
        headers["Authorization"] = f"Bearer {api_key}"

    oai_msgs: list[dict[str, Any]] = []
    if system_prompt:
        oai_msgs.append({"role": "system", "content": system_prompt})
    for idx, m in enumerate(messages):
        if images_b64 and idx == len(messages) - 1 and m["role"] == "user":
            parts: list[dict[str, Any]] = [{"type": "text", "text": m["content"]}]
            for img in images_b64:
                mime = _b64_image_mime(img)
                parts.append({"type": "image_url", "image_url": {"url": f"data:{mime};base64,{img}"}})
            oai_msgs.append({"role": "user", "content": parts})
        else:
            oai_msgs.append({"role": m["role"], "content": m["content"]})

    body: dict[str, Any] = {
        "model": model,
        "messages": oai_msgs,
        "temperature": temperature,
    }
    if max_tokens is not None and max_tokens > 0:
        body["max_tokens"] = int(max_tokens)
    if think is False and (provider_id == "local-openai" or is_local_url(base_url)):
        body["chat_template_kwargs"] = {"enable_thinking": False}
    if json_schema and PROVIDER_CATALOG.get(provider_id, {}).get("supports_json_schema", False):
        body["response_format"] = {
            "type": "json_schema",
            "json_schema": {"name": "obuntu_response", "strict": False, "schema": json_schema},
        }
    elif json_schema:
        body["response_format"] = {"type": "json_object"}

    url = base_url.rstrip("/")
    if not url.endswith("/chat/completions"):
        if not url.endswith("/v1") and "/v1/" not in url:
            url += "/v1"
        url += "/chat/completions"

    try:
        data = _http_post_json(url, body, headers, timeout=timeout)
    except RuntimeError as e:
        # Stage fallbacks cleanly: drop chat_template_kwargs first while preserving response_format!
        if str(e).startswith(("HTTP 400:", "HTTP 422:")) and "chat_template_kwargs" in body:
            body.pop("chat_template_kwargs", None)
            try:
                data = _http_post_json(url, body, headers, timeout=timeout)
            except RuntimeError as e2:
                if "response_format" in body and str(e2).startswith(("HTTP 400:", "HTTP 422:")):
                    body.pop("response_format", None)
                    data = _http_post_json(url, body, headers, timeout=timeout)
                else:
                    raise
        elif "response_format" in body and str(e).startswith(("HTTP 400:", "HTTP 422:")):
            body.pop("response_format", None)
            data = _http_post_json(url, body, headers, timeout=timeout)
        else:
            raise

    content = data["choices"][0]["message"]["content"]
    if isinstance(content, list):
        content = "\n".join(p.get("text", "") for p in content if isinstance(p, dict))
    return str(content or "").strip(), f"{provider_id}:{model}"


def _call_anthropic(
    base_url: str,
    api_key: str,
    messages: list[dict[str, str]],
    system_prompt: str,
    model: str,
    images_b64: list[str] | None,
    json_schema: dict[str, Any] | None,
    temperature: float,
    timeout: int,
    max_tokens: int | None = None,
) -> tuple[str, str]:
    headers = {
        "x-api-key": api_key,
        "anthropic-version": "2023-06-01",
    }
    sys_p = system_prompt
    if json_schema:
        sys_p = (sys_p + "\n\nRespond with ONLY valid JSON matching this schema (no markdown fences):\n" +
                 json.dumps(json_schema)).strip()

    ant_msgs: list[dict[str, Any]] = []
    for idx, m in enumerate(messages):
        if images_b64 and idx == len(messages) - 1 and m["role"] == "user":
            parts: list[dict[str, Any]] = []
            for img in images_b64:
                parts.append({
                    "type": "image",
                    "source": {"type": "base64", "media_type": _b64_image_mime(img), "data": img},
                })
            parts.append({"type": "text", "text": m["content"]})
            ant_msgs.append({"role": "user", "content": parts})
        else:
            ant_msgs.append({"role": m["role"], "content": m["content"]})

    body: dict[str, Any] = {
        "model": model,
        "max_tokens": int(max_tokens) if (max_tokens is not None and max_tokens > 0) else 2048,
        "temperature": temperature,
        "messages": ant_msgs,
    }
    if sys_p:
        body["system"] = sys_p

    url = base_url.rstrip("/")
    if not url.endswith("/messages"):
        url += "/messages"
    data = _http_post_json(url, body, headers, timeout=timeout)
    blocks = data.get("content", [])
    text = "\n".join(b.get("text", "") for b in blocks if isinstance(b, dict) and b.get("type") == "text").strip()
    return text, f"anthropic:{model}"


def _call_gemini(
    base_url: str,
    api_key: str,
    messages: list[dict[str, str]],
    system_prompt: str,
    model: str,
    images_b64: list[str] | None,
    json_schema: dict[str, Any] | None,
    temperature: float,
    timeout: int,
    max_tokens: int | None = None,
) -> tuple[str, str]:
    contents: list[dict[str, Any]] = []
    for idx, m in enumerate(messages):
        role = "model" if m["role"] == "assistant" else "user"
        parts: list[dict[str, Any]] = [{"text": m["content"]}]
        if images_b64 and idx == len(messages) - 1 and role == "user":
            for img in images_b64:
                parts.append({"inlineData": {"mimeType": _b64_image_mime(img), "data": img}})
        contents.append({"role": role, "parts": parts})

    gen_cfg: dict[str, Any] = {"temperature": temperature}
    if max_tokens is not None and max_tokens > 0:
        gen_cfg["maxOutputTokens"] = int(max_tokens)
    if json_schema:
        gen_cfg["responseMimeType"] = "application/json"
        gen_cfg["responseSchema"] = json_schema

    body: dict[str, Any] = {
        "contents": contents,
        "generationConfig": gen_cfg,
    }
    if system_prompt:
        body["systemInstruction"] = {"parts": [{"text": system_prompt}]}

    url = f"{base_url.rstrip('/')}/models/{model}:generateContent"
    try:
        data = _http_post_json(url, body, {"x-goog-api-key": api_key}, timeout=timeout)
    except RuntimeError as e:
        if "responseSchema" in gen_cfg and str(e).startswith(("HTTP 400:", "HTTP 422:")):
            gen_cfg.pop("responseSchema", None)
            data = _http_post_json(url, body, {"x-goog-api-key": api_key}, timeout=timeout)
        else:
            raise
    cands = data.get("candidates") or []
    parts = (cands[0].get("content", {}).get("parts") or []) if cands else []
    text = "\n".join(p.get("text", "") for p in parts if isinstance(p, dict) and "text" in p).strip()
    return text, f"gemini:{model}"


def _call_subscription_cli(
    provider_id: str,
    messages: list[dict[str, str]],
    system_prompt: str,
    model: str | None,
    json_schema: dict[str, Any] | None,
    timeout: int,
) -> tuple[str, str]:
    """
    Invokes the user's logged-in subscription CLI (Claude Code, Codex, Gemini CLI, OpenCode, Copilot)
    non-interactively — uses their existing subscription without needing a separate API key!
    """
    prompt_parts = []
    if system_prompt:
        prompt_parts.append(f"SYSTEM INSTRUCTIONS:\n{system_prompt}\n")
    if json_schema:
        prompt_parts.append(f"OUTPUT FORMAT: Return ONLY valid JSON matching:\n{json.dumps(json_schema)}\n")
    for m in messages:
        prefix = "USER" if m["role"] == "user" else "ASSISTANT"
        prompt_parts.append(f"{prefix}:\n{m['content']}")
    full_prompt = "\n\n".join(prompt_parts).strip()

    if provider_id == "claude-sub":
        cmd = ["claude", "-p", "--output-format", "json"]
        if model and model != "auto":
            cmd.extend(["--model", model])
        r = subprocess.run(cmd, input=full_prompt, capture_output=True, text=True, timeout=timeout)
        if r.returncode != 0:
            raise RuntimeError((r.stderr or r.stdout or "claude CLI failed").strip()[:300])
        raw = r.stdout.strip()
        try:
            obj = json.loads(raw)
            text = str(obj.get("result") or obj.get("text") or raw).strip()
            if obj.get("is_error"):
                raise RuntimeError(text[:300] or "claude CLI reported an error")
        except json.JSONDecodeError:
            text = raw
        except AttributeError:
            text = raw
        return text, f"claude-sub:{model or 'default'}"

    if provider_id == "codex-sub":
        fd, out_path = tempfile.mkstemp(prefix="obuntu-codex-", suffix=".txt")
        os.close(fd)
        try:
            cmd = ["codex", "exec", "--output-last-message", out_path]
            if model and model != "auto":
                cmd.extend(["-m", model])
            cmd.append("-")
            r = subprocess.run(cmd, input=full_prompt, capture_output=True, text=True, timeout=timeout)
            if r.returncode != 0:
                raise RuntimeError((r.stderr or r.stdout or "codex CLI failed").strip()[:300])
            text = pathlib.Path(out_path).read_text().strip() if pathlib.Path(out_path).is_file() else r.stdout.strip()
            return text or r.stdout.strip(), f"codex-sub:{model or 'default'}"
        finally:
            pathlib.Path(out_path).unlink(missing_ok=True)

    if provider_id == "gemini-sub":
        # Headless needs -p (stdin is prepended to it) and --skip-trust: without it Gemini CLI
        # refuses to run outside a "trusted folder" (exit 55) when called from the desktop.
        cmd = ["gemini", "--output-format", "json", "--skip-trust", "-p", "Answer the request above."]
        if model and model != "auto":
            cmd.extend(["-m", model])
        r = subprocess.run(cmd, input=full_prompt, capture_output=True, text=True, timeout=timeout)
        if r.returncode != 0:
            raise RuntimeError((r.stderr or r.stdout or "gemini CLI failed").strip()[:300])
        raw = r.stdout.strip()
        try:
            obj = json.loads(raw)
            text = str(obj.get("response") or obj.get("text") or raw).strip()
        except Exception:
            text = raw
        return text, f"gemini-sub:{model or 'default'}"

    if provider_id == "grok-sub":
        # Grok Build headless: -p reads the prompt from stdin; plan mode = read-only, no edits
        cmd = ["grok", "-p", "--permission-mode", "plan"]
        if model and model != "auto":
            cmd.extend(["-m", model])
        with tempfile.TemporaryDirectory(prefix="obuntu-grok-") as wd:
            r = subprocess.run(cmd, input=full_prompt, capture_output=True, text=True, timeout=timeout, cwd=wd)
        if r.returncode != 0:
            raise RuntimeError((r.stderr or r.stdout or "grok CLI failed").strip()[:300])
        return r.stdout.strip(), f"grok-sub:{model or 'default'}"

    if provider_id == "antigravity-sub":
        # Antigravity CLI headless mode (antigravity.google/docs/cli/reference): `-p` runs one
        # prompt and prints the answer. --mode plan + --disable-slash-commands keep untrusted
        # prompts from editing files or expanding skills; it runs in an empty temp folder so
        # the agent has no workspace to touch. JSON envelope: {status, response, error, ...}.
        cmd = ["agy", "--mode", "plan", "--output-format", "json", "--disable-slash-commands",
               "--print-timeout", f"{max(10, int(timeout) - 5)}s"]
        if model and model != "auto":
            cmd.extend(["--model", model])
        if json_schema:
            cmd.extend(["--json-schema", json.dumps(json_schema)])
        cmd.extend(["-p", full_prompt])
        with tempfile.TemporaryDirectory(prefix="obuntu-agy-") as wd:
            r = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout, cwd=wd, stdin=subprocess.DEVNULL)
        if r.returncode != 0:
            raise RuntimeError((r.stderr or r.stdout or "agy CLI failed").strip()[:300])
        raw = r.stdout.strip()
        if not raw:
            # Known agy bug: no output when stdout isn't a terminal (upstream issue #76)
            raise RuntimeError("agy returned no output (empty response when run without a terminal; "
                               "update Antigravity CLI with `agy update`). " + (r.stderr or "").strip()[:160])
        try:
            obj = json.loads(raw)
        except Exception:
            return raw, f"antigravity-sub:{model or 'default'}"
        if isinstance(obj, dict):
            status = str(obj.get("status") or "SUCCESS").upper()
            if status not in ("SUCCESS", "OK", "COMPLETED") or obj.get("error"):
                raise RuntimeError(str(obj.get("error") or f"agy finished with status {status}")[:300])
            res = obj.get("structured_output") or obj.get("response") or obj.get("result") or obj.get("text")
        else:
            res = obj
        text = json.dumps(res) if isinstance(res, (dict, list)) else str(res or "").strip()
        if not text:
            raise RuntimeError("agy returned an empty answer.")
        return text, f"antigravity-sub:{model or 'default'}"

    if provider_id == "cursor-sub":
        exe = shutil.which("cursor-agent") or shutil.which("agent")
        if not exe:
            raise RuntimeError("Cursor Agent CLI (`cursor-agent`) not installed.")
        cmd = [exe, "-p", "--output-format", "json"]
        if model and model != "auto":
            cmd.extend(["--model", model])
        r = subprocess.run(cmd, input=full_prompt, capture_output=True, text=True, timeout=timeout)
        if r.returncode != 0:
            raise RuntimeError((r.stderr or r.stdout or "cursor-agent CLI failed").strip()[:300])
        raw = r.stdout.strip()
        try:
            obj = json.loads(raw)
            text = str(obj.get("result") or obj.get("text") or raw).strip()
        except Exception:
            text = raw
        return text, f"cursor-sub:{model or 'default'}"

    if provider_id == "kiro-sub":
        # Never pass --trust-all-tools when completing untrusted prompts
        cmd = ["kiro-cli", "chat", "--no-interactive"]
        if model and model != "auto":
            cmd.extend(["--model", model])
        r = subprocess.run(cmd, input=full_prompt, capture_output=True, text=True, timeout=timeout)
        if r.returncode != 0:
            raise RuntimeError((r.stderr or r.stdout or "kiro-cli failed").strip()[:300])
        clean_out = re.sub(r"\x1b\[[0-9;]*[A-Za-z]", "", r.stdout).strip()
        return clean_out, f"kiro-sub:{model or 'default'}"

    if provider_id == "pi-sub":
        # --no-tools & --no-session keep single-shot completions strictly read-only and stateless
        cmd = ["pi", "-p", "--no-tools", "--no-session"]
        if model and model != "auto":
            cmd.extend(["--model", model])
        r = subprocess.run(cmd, input=full_prompt, capture_output=True, text=True, timeout=timeout)
        if r.returncode != 0:
            raise RuntimeError((r.stderr or r.stdout or "pi CLI failed").strip()[:300])
        return r.stdout.strip(), f"pi-sub:{model or 'default'}"

    if provider_id == "opencode-sub":
        cmd = ["opencode", "run"]
        if model and model != "auto":
            cmd.extend(["-m", model])
        r = subprocess.run(cmd, input=full_prompt, capture_output=True, text=True, timeout=timeout)
        if r.returncode != 0:
            err_low = (r.stderr or r.stdout or "").lower()
            # Only retry positional prompt if this opencode version rejects stdin-only invocation
            if any(tok in err_low for tok in ("usage", "missing", "argument", "message", "prompt")):
                r = subprocess.run([*cmd, "--", full_prompt], capture_output=True, text=True, timeout=timeout)
        if r.returncode != 0:
            raise RuntimeError((r.stderr or r.stdout or "opencode CLI failed").strip()[:300])
        return r.stdout.strip(), f"opencode-sub:{model or 'default'}"

    if provider_id == "copilot-sub":
        if shutil.which("copilot"):
            cmd = ["copilot", "-p", full_prompt]
        elif shutil.which("gh"):
            cmd = ["gh", "copilot", "explain", full_prompt]
        else:
            raise RuntimeError("Neither `copilot` nor `gh` CLI is installed.")
        r = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout)
        if r.returncode != 0:
            raise RuntimeError((r.stderr or r.stdout or "copilot CLI failed").strip()[:300])
        return r.stdout.strip(), "copilot-sub:default"

    raise RuntimeError(f"Unsupported subscription CLI provider: {provider_id}")


# ---------------------------------------------------------------------------
# Unified Inference Entrypoint (with Fallback, PII Redaction & Audit Trail)
# ---------------------------------------------------------------------------

def chat_complete(
    messages: list[dict[str, str]],
    system_prompt: str = "",
    cfg: dict[str, Any] | None = None,
    *,
    role: str = "default",
    provider: str | None = None,
    model: str | None = None,
    images_b64: list[str] | None = None,
    json_schema: dict[str, Any] | None = None,
    temperature: float = 0.2,
    timeout: int = 90,
    task: str = "ask",
    think: bool | None = None,
    max_tokens: int | None = None,
) -> tuple[str, str]:
    """
    Universal inference across local Ollama, local OpenAI-compat, all major direct APIs,
    and subscription CLIs. Respects /etc/obuntu/ai-policy.toml and automatically falls back.
    Returns (response_text, backend_label).
    """
    cfg = cfg or load_policy()
    ucfg = load_user_providers()
    comp_pol = load_computer_policy()

    # Apply PII redaction before sending to any backend when enabled
    clean_msgs = []
    for m in messages:
        c = redact_text(m["content"]) if cfg.get("redact_pii", True) else m["content"]
        clean_msgs.append({"role": m["role"], "content": c})
    total_in = sum(len(m["content"]) for m in clean_msgs)

    candidates = build_candidate_chain(
        cfg,
        role=role,
        explicit_provider=provider,
        explicit_model=model,
        require_vision=bool(images_b64),
    )

    # Ensure Ollama is always tried last as offline fallback if nothing else is listed
    if not candidates and not provider:
        candidates = [("ollama", model)]

    # Quota-aware ordering: keep the user's order but push rate-limited / <10%-left providers
    # to the back (they are still tried as a last resort). Explicit --provider is never reordered.
    if _ao and not provider and len(candidates) > 1:
        try:
            candidates, _usage_notes = _ao.rank_candidates(candidates, role, est_tokens=total_in // 4)
        except Exception:
            pass

    errors: list[str] = []
    for pid, mdl in candidates:
        meta = PROVIDER_CATALOG.get(pid, {})
        up = ucfg.get("providers", {}).get(pid, {})
        base_url = up.get("base_url") or (cfg.get("openai_compat_url", "") if pid == "custom" else meta.get("default_url", ""))

        # Policy gate check
        allowed, reason = policy_allows(pid, cfg, custom_url=base_url)
        if not allowed:
            errors.append(f"{pid}: {reason}")
            continue

        # Organisation: voice text may not go to cloud AI (managed voice.cloud_dictation = false)
        if task.startswith("voice") and meta.get("kind") != "local" and not (pid == "custom" and is_local_url(base_url)) \
                and not voice_cloud_allowed():
            errors.append(f"{pid}: voice may not use cloud AI (set by your organisation)")
            continue

        # Privacy gate: never send desktop screenshots to cloud unless explicitly allowed
        if images_b64 and meta.get("kind") != "local" and task.startswith("computer") and not comp_pol.get("allow_cloud_screenshots", False):
            errors.append(f"{pid}: cloud screenshots disabled by [computer].allow_cloud_screenshots=false")
            continue

        use_model = mdl or up.get("model") or meta.get("default_model") or "auto"
        _t0 = time.monotonic()
        try:
            if pid == "ollama":
                ans, label = _call_ollama(
                    clean_msgs, system_prompt, cfg, use_model, images_b64, json_schema,
                    temperature, timeout, prefer_computer=(role == "computer"),
                    think=think, max_tokens=max_tokens,
                    allow_cloud_screenshots=bool(comp_pol.get("allow_cloud_screenshots", False)),
                    task=task,
                )
            elif pid == "local-openai":
                probe_url, probe_models = probe_local_openai(base_url)
                if not probe_url:
                    raise RuntimeError("no local OpenAI-compatible server reachable")
                m_use = use_model if use_model not in ("auto", "default") else (probe_models[0] if probe_models else "default")
                ans, label = _call_openai_compat(
                    pid, probe_url, get_api_key(pid), clean_msgs, system_prompt, m_use,
                    images_b64, json_schema, temperature, timeout,
                    think=think, max_tokens=max_tokens,
                )
            elif meta.get("protocol") == "cli":
                ans, label = _call_subscription_cli(pid, clean_msgs, system_prompt, use_model, json_schema, timeout)
            elif meta.get("protocol") == "anthropic":
                key = get_api_key(pid)
                if not key:
                    raise RuntimeError(f"missing API key (run: obuntu-ai connect {pid})")
                ans, label = _call_anthropic(
                    base_url, key, clean_msgs, system_prompt, use_model,
                    images_b64, json_schema, temperature, timeout,
                    max_tokens=max_tokens,
                )
            elif meta.get("protocol") == "gemini":
                key = get_api_key(pid)
                if not key:
                    raise RuntimeError(f"missing API key (run: obuntu-ai connect {pid})")
                ans, label = _call_gemini(
                    base_url, key, clean_msgs, system_prompt, use_model,
                    images_b64, json_schema, temperature, timeout,
                    max_tokens=max_tokens,
                )
            else:
                key = get_api_key(pid)
                if not key and not is_local_url(base_url):
                    raise RuntimeError(f"missing API key (run: obuntu-ai connect {pid})")
                if not base_url:
                    raise RuntimeError(f"missing base_url (run: obuntu-ai connect {pid})")
                ans, label = _call_openai_compat(
                    pid, base_url, key, clean_msgs, system_prompt, use_model,
                    images_b64, json_schema, temperature, timeout,
                    extra_headers=meta.get("extra_headers"),
                    think=think if is_local_url(base_url) else None,
                    max_tokens=max_tokens,
                )

            audit_log(task, pid, label, total_in, len(ans), cfg)
            if _au:
                _au.record(pid, use_model, total_in // 4, len(ans) // 4,
                           int((time.monotonic() - _t0) * 1000), True, job=task)
            return ans, label
        except Exception as e:
            errors.append(f"{pid}: {e}")
            if _au:
                _au.record(pid, use_model, 0, 0, int((time.monotonic() - _t0) * 1000), False,
                           job=task, error=e)

    err_summary = "; ".join(errors) if errors else "No AI providers configured."
    return (
        f"[AI unavailable: {err_summary}]\n"
        "Local AI:      obuntu-ai discover && ollama pull <model>\n"
        "Connect API:   obuntu-ai connect anthropic|openai|gemini|openrouter|opencode-zen|xai|groq\n"
        "Subscription:  obuntu-ai connect antigravity-sub|claude-sub|codex-sub|gemini-sub|opencode-sub|cursor-sub|kiro-sub\n"
        "Enable cloud:  sudo obuntu-ai policy hybrid"
    ), "offline"


# ---------------------------------------------------------------------------
# Agent CLI Local-Ollama Bridge & Automatic MCP Registration
# ---------------------------------------------------------------------------

def run_agent_with_ollama(agent: str, model: str | None = None, extra_args: list[str] | None = None) -> int:
    """
    Launches Claude Code, Codex, or OpenCode directly against local Ollama
    (using Ollama's native Anthropic /v1/messages & OpenAI /v1 endpoints) — 100% offline!
    """
    cfg = load_policy()
    ollama_url = cfg.get("ollama_url", "http://127.0.0.1:11434").rstrip("/")
    chosen = resolve_ollama_model(cfg, explicit=model)
    if not chosen:
        print("No local Ollama model installed. Run `obuntu-ai discover` then `ollama pull <model>`.", file=sys.stderr)
        return 1

    env = os.environ.copy()
    extra = extra_args or []

    if agent in ("claude", "claude-code"):
        if not shutil.which("claude"):
            print("Claude Code not installed. Install with: obuntu-install-item claude-code", file=sys.stderr)
            return 1
        env["ANTHROPIC_BASE_URL"] = ollama_url
        env["ANTHROPIC_AUTH_TOKEN"] = "ollama"
        env["ANTHROPIC_API_KEY"] = "ollama"
        cmd = ["claude", "--model", chosen, *extra]
        print(f"[obuntu-ai] Launching Claude Code locally via Ollama ({chosen} @ {ollama_url})")
        return subprocess.call(cmd, env=env)

    if agent in ("codex", "codex-cli"):
        if not shutil.which("codex"):
            print("Codex CLI not installed. Install with: obuntu-install-item codex-cli", file=sys.stderr)
            return 1
        env["OPENAI_BASE_URL"] = f"{ollama_url}/v1"
        env["OPENAI_API_KEY"] = "ollama"
        cmd = ["codex", "-m", chosen, *extra]
        print(f"[obuntu-ai] Launching Codex CLI locally via Ollama ({chosen} @ {ollama_url}/v1)")
        return subprocess.call(cmd, env=env)

    if agent == "opencode":
        if not shutil.which("opencode"):
            print("OpenCode not installed. Install with: obuntu-install-item opencode", file=sys.stderr)
            return 1
        env["OPENAI_BASE_URL"] = f"{ollama_url}/v1"
        env["OPENAI_API_KEY"] = "ollama"
        cmd = ["opencode", *extra]
        print(f"[obuntu-ai] Launching OpenCode locally via Ollama ({chosen} @ {ollama_url}/v1)")
        return subprocess.call(cmd, env=env)

    if agent == "aider":
        if not shutil.which("aider"):
            print("Aider not installed. Install with: obuntu-install-item aider", file=sys.stderr)
            return 1
        env["OLLAMA_API_BASE"] = ollama_url
        cmd = ["aider", "--model", f"ollama_chat/{chosen}", *extra]
        print(f"[obuntu-ai] Launching Aider locally via Ollama ({chosen})")
        return subprocess.call(cmd, env=env)

    print(f"Unsupported local-bridge agent: {agent} (use claude, codex, opencode, or aider)", file=sys.stderr)
    return 1


def sync_mcp_configs(include_computer: bool = True) -> list[str]:
    """
    Safely wires `obuntu-local` (and optionally `obuntu-computer`) MCP servers into
    installed AI agent configs without clobbering existing user servers.
    """
    home = pathlib.Path.home()
    updated: list[str] = []

    mcp_entries: dict[str, dict[str, Any]] = {
        "obuntu-local": {"command": "/usr/local/bin/obuntu-mcp", "args": []},
    }
    if include_computer:
        mcp_entries["obuntu-computer"] = {"command": "/usr/local/bin/obuntu-mcp", "args": ["--computer"]}

    def upsert_json(path: pathlib.Path, key: str = "mcpServers", opencode_fmt: bool = False) -> None:
        if not path.parent.exists():
            return
        data: dict[str, Any] = {}
        if path.is_file():
            try:
                data = json.loads(path.read_text())
            except Exception:
                return
        if not isinstance(data, dict):
            return
        bucket = data.setdefault(key, {})
        if not isinstance(bucket, dict):
            return
        changed = False
        for name, spec in mcp_entries.items():
            target = (
                {"type": "local", "command": [spec["command"], *spec["args"]], "enabled": True}
                if opencode_fmt else spec
            )
            if bucket.get(name) != target:
                bucket[name] = target
                changed = True
        if changed:
            path.write_text(json.dumps(data, indent=2) + "\n")
            updated.append(str(path))

    # Claude Code (~/.claude.json)
    if shutil.which("claude") or (home / ".claude").exists() or (home / ".claude.json").is_file():
        upsert_json(home / ".claude.json", "mcpServers")

    # Gemini CLI (~/.gemini/settings.json) — never trigger solely on ~/.gemini/skills created by obuntu-skills
    if shutil.which("gemini") or (home / ".gemini/oauth_creds.json").is_file() or (home / ".gemini/settings.json").is_file():
        (home / ".gemini").mkdir(parents=True, exist_ok=True)
        upsert_json(home / ".gemini/settings.json", "mcpServers")

    # Antigravity (~/.gemini/config/mcp_config.json) — gate on agy binary or ~/.gemini/antigravity-cli
    if shutil.which("agy") or (home / ".gemini/antigravity-cli").exists():
        (home / ".gemini/config").mkdir(parents=True, exist_ok=True)
        upsert_json(home / ".gemini/config/mcp_config.json", "mcpServers")

    # Cursor (~/.cursor/mcp.json)
    if shutil.which("cursor") or shutil.which("cursor-agent") or (home / ".cursor").exists():
        (home / ".cursor").mkdir(parents=True, exist_ok=True)
        upsert_json(home / ".cursor/mcp.json", "mcpServers")

    # Kiro (~/.kiro/settings/mcp.json)
    if shutil.which("kiro-cli") or (home / ".kiro").exists():
        (home / ".kiro/settings").mkdir(parents=True, exist_ok=True)
        upsert_json(home / ".kiro/settings/mcp.json", "mcpServers")

    # OpenCode (~/.config/opencode/opencode.json)
    oc_dir = pathlib.Path(os.environ.get("XDG_CONFIG_HOME", home / ".config")) / "opencode"
    if shutil.which("opencode") or oc_dir.exists():
        oc_dir.mkdir(parents=True, exist_ok=True)
        upsert_json(oc_dir / "opencode.json", "mcp", opencode_fmt=True)

    # Codex CLI (~/.codex/config.toml)
    codex_dir = home / ".codex"
    if shutil.which("codex") or codex_dir.exists():
        codex_dir.mkdir(parents=True, exist_ok=True)
        cpath = codex_dir / "config.toml"
        existing = cpath.read_text() if cpath.is_file() else ""
        added = []
        if "[mcp_servers.obuntu-local]" not in existing:
            added.append('\n[mcp_servers.obuntu-local]\ncommand = "/usr/local/bin/obuntu-mcp"\nargs = []\n')
        if include_computer and "[mcp_servers.obuntu-computer]" not in existing:
            added.append('\n[mcp_servers.obuntu-computer]\ncommand = "/usr/local/bin/obuntu-mcp"\nargs = ["--computer"]\n')
        if added:
            cpath.write_text(existing.rstrip() + "\n" + "".join(added))
            updated.append(str(cpath))

    return updated


# ---------------------------------------------------------------------------
# Model choices per job (AI Hub "Who does what"): what will actually work,
# plain-language status, one-click fixes, recommendations and validation.
# ---------------------------------------------------------------------------

ROLE_NAMES = {
    "default": "Everyday assistant", "fast": "Fast answers", "smart": "Deep thinking",
    "code": "Coding", "vision": "Seeing the screen", "computer": "Computer control",
    "grounder": "Finding things",
}
VISION_ROLES = ("vision", "grounder")
SETUP_TOOL = "/usr/local/bin/obuntu-ai-setup"
_SETUP_TOOLS = {"claude-sub": "claude", "codex-sub": "codex", "gemini-sub": "gemini", "copilot-sub": "copilot",
                "cursor-sub": "cursor", "opencode-sub": "opencode", "antigravity-sub": "antigravity", "kiro-sub": "kiro"}
PROVIDER_SHORT = {"claude-sub": "Claude", "codex-sub": "ChatGPT", "gemini-sub": "Gemini", "opencode-sub": "OpenCode",
                  "antigravity-sub": "Antigravity", "cursor-sub": "Cursor", "kiro-sub": "Kiro", "pi-sub": "Pi",
                  "copilot-sub": "Copilot", "anthropic": "Anthropic API", "openai": "OpenAI API", "gemini": "Gemini API",
                  "openrouter": "OpenRouter", "opencode-zen": "OpenCode Zen", "xai": "Grok API", "groq": "Groq",
                  "deepseek": "DeepSeek", "mistral": "Mistral", "fireworks": "Fireworks", "together": "Together",
                  "custom": "Custom API", "ollama": "Local", "local-openai": "Local server"}

# Claude Code accepts these aliases (claude --help: "Use an alias for the latest model (e.g.
# 'fable', 'opus', or 'sonnet') or a model's full name").
_CLAUDE_MODELS = [
    {"id": "sonnet", "label": "Sonnet", "note": "Balanced: everyday work and coding",
     "score": {"default": 85, "code": 90, "smart": 75, "computer": 70, "fast": 45}},
    {"id": "opus", "label": "Opus", "note": "Most capable Claude; slower, uses more of your plan",
     "score": {"smart": 92, "code": 80, "default": 60, "computer": 55}},
    {"id": "haiku", "label": "Haiku", "note": "Fastest Claude for quick answers",
     "score": {"fast": 90, "default": 55, "computer": 40, "code": 40}},
    {"id": "fable", "label": "Fable", "note": "Newest Claude family",
     "score": {"smart": 85, "code": 82, "default": 62, "computer": 50}},
]
_GEMINI_FALLBACK = ["auto", "gemini-2.5-pro", "gemini-3.5-flash", "gemini-3.1-flash-lite"]
_CODEX_FALLBACK = [{"slug": "auto", "display_name": "Default", "description": "Codex's own default model", "priority": 0}]
# Antigravity CLI model slugs as documented (Dec 2026). The real list comes from `agy models`
# once signed in; plans differ (free: Hydrogen only; Claude models need a paid plan).
_AGY_FALLBACK = ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon", "gemini-pro-orchestrator",
                 "claude-sonnet-5-5", "claude-opus-5-5"]
_AGY_EFFORTS = ("low", "medium", "high", "xhigh", "max")
_CLI_MODELS_CACHE = pathlib.Path(os.environ.get("XDG_CACHE_HOME", pathlib.Path.home() / ".cache")) / "obuntu" / "ai-cli-models.json"

# Local models to suggest (downloaded on demand) per job and hardware tier.
_LOCAL_SUGGEST = {
    "fast":     {"light": "qwen3:4b", "mid": "qwen3:4b", "high": "qwen3:8b"},
    "default":  {"light": "qwen3:4b", "mid": "qwen3:8b", "high": "qwen3:14b"},
    "smart":    {"light": "qwen3:8b", "mid": "qwen3:8b", "high": "qwen3:14b"},
    "code":     {"light": "qwen2.5-coder:3b", "mid": "qwen2.5-coder:7b", "high": "qwen2.5-coder:14b"},
    "vision":   {"light": "qwen3-vl:2b-instruct", "mid": "qwen3-vl:8b", "high": "qwen3-vl:8b"},
    "computer": {"light": "qwen3:4b", "mid": "qwen3:8b", "high": "qwen3:14b"},
    "grounder": {"light": "qwen3-vl:2b-instruct", "mid": "qwen3-vl:4b", "high": "qwen3-vl:8b"},
}
_LOCAL_SIZES_GB = {"qwen3:4b": 2.5, "qwen3:8b": 5.2, "qwen3:14b": 9.3, "qwen2.5-coder:3b": 1.9,
                   "qwen2.5-coder:7b": 4.7, "qwen2.5-coder:14b": 9.0, "qwen3-vl:2b-instruct": 1.9,
                   "qwen3-vl:4b": 3.3, "qwen3-vl:8b": 6.1}


def _cli_models_cached(key: str, loader, ttl: float = 12 * 3600):
    try:
        cache = json.loads(_CLI_MODELS_CACHE.read_text())
    except Exception:
        cache = {}
    ent = cache.get(key)
    if isinstance(ent, dict) and time.time() - float(ent.get("ts", 0)) < ttl and ent.get("models"):
        return ent["models"]
    try:
        models = loader()
    except Exception:
        models = None
    if models:
        cache[key] = {"ts": time.time(), "models": models}
        try:
            _CLI_MODELS_CACHE.parent.mkdir(parents=True, exist_ok=True)
            _CLI_MODELS_CACHE.write_text(json.dumps(cache))
        except Exception:
            pass
    return models


def _load_gemini_models() -> list[str]:
    r = subprocess.run(["gemini", "--list-models"], capture_output=True, text=True, timeout=15, stdin=subprocess.DEVNULL)
    out = []
    for ln in r.stdout.splitlines():
        m = re.match(r"^([a-z0-9][a-z0-9._-]*) \(", ln)
        if m:
            out.append(m.group(1))
    return out


def _load_codex_models() -> list[dict[str, Any]]:
    r = subprocess.run(["codex", "debug", "models"], capture_output=True, text=True, timeout=15, stdin=subprocess.DEVNULL)
    data = json.loads(r.stdout)
    rows = [m for m in data.get("models", []) if m.get("visibility") == "list" and m.get("slug")]
    rows.sort(key=lambda m: m.get("priority", 99))
    return [{"slug": m["slug"], "display_name": m.get("display_name") or m["slug"],
             "description": (m.get("description") or "").strip(), "priority": m.get("priority", 99)} for m in rows]


def _load_agy_models() -> list[str]:
    """`agy models` prints one model per line: a slug, optionally followed by its effort
    levels separated by '|' (e.g. `gemini-4-neon  low|medium|high`). Effort is part of the
    slug passed to --model (`claude-opus-5-5-medium`)."""
    r = subprocess.run(["agy", "models"], capture_output=True, text=True, timeout=20, stdin=subprocess.DEVNULL)
    if r.returncode != 0:
        return []
    out: list[str] = []
    for ln in re.sub(r"\x1b\[[0-9;]*[A-Za-z]", "", r.stdout).splitlines():
        m = re.match(r"^\s*[*>-]?\s*([a-z0-9][a-z0-9._-]{2,})\b(.*)$", ln)
        if not m or m.group(1) in ("available", "models", "model", "usage", "error"):
            continue
        slug, rest = m.group(1), m.group(2)
        efforts = [e for e in re.findall(r"[a-z]+", re.sub(r"\(.*?\)", " ", rest).lower()) if e in _AGY_EFFORTS] if "|" in rest else []
        if efforts and not any(slug.endswith("-" + e) for e in _AGY_EFFORTS):
            out.extend(f"{slug}-{e}" for e in efforts)
        else:
            out.append(slug)
    return list(dict.fromkeys(out))


def _antigravity_models(pinfo: dict[str, Any] | None = None) -> list[dict[str, Any]]:
    signed = bool((pinfo or {}).get("signed_in")) and bool(shutil.which("agy"))
    names = (_cli_models_cached("agy", _load_agy_models) if signed else None) or []
    from_cli = bool(names)
    if not names:
        names = [f"{n}-medium" if n.startswith(("gemini-4", "claude-")) else n for n in _AGY_FALLBACK]
    out = [{"id": "auto", "label": "Default", "note": "Antigravity's own default model",
            "score": {"default": 62, "code": 72, "smart": 60}, "tags": ["agent", "coding"]}]
    for n in names:
        low = n.lower()
        effort = next((e for e in _AGY_EFFORTS if low.endswith("-" + e)), "")
        base = low[: -(len(effort) + 1)] if effort else low
        label = base.replace("-", " ").title().replace("Claude ", "Claude ").replace(" 5 5", " 5.5")
        if effort:
            label += f" ({effort})"
        boost = {"low": -8, "medium": 0, "high": 4, "xhigh": 6, "max": 7}.get(effort, 0)
        if "orchestrator" in low:
            sc, note = {"code": 84, "smart": 82}, "Plans and runs several agents (paid plans)"
        elif "opus" in low:
            sc, note = {"smart": 88, "code": 86, "default": 55}, "Claude Opus through Antigravity (paid plans)"
        elif "sonnet" in low:
            sc, note = {"code": 85, "default": 70, "smart": 76}, "Claude Sonnet through Antigravity (paid plans)"
        elif "hydrogen" in low or "flash" in low or "lite" in low:
            sc, note = {"fast": 80, "default": 70, "code": 66}, "Fast Gemini; included on the free plan" if "hydrogen" in low else "Fast Gemini"
        elif "carbon" in low or "pro" in low:
            sc, note = {"smart": 84, "code": 80, "default": 60}, "Most capable Gemini (paid plans)"
        else:
            sc, note = {"code": 76, "default": 66, "smart": 70}, "Gemini via Antigravity"
        sc = {k: max(5, min(99, v + (boost if k != "fast" else -boost))) for k, v in sc.items()}
        tags = ["agent", "coding"] + (["fast"] if sc.get("fast", 0) >= 70 else []) + (["reasoning"] if sc.get("smart", 0) >= 80 else [])
        out.append({"id": n, "label": label, "note": note if from_cli else note + " · from Google's docs; sign in to see yours",
                    "score": sc, "tags": tags})
    return out


def provider_models(pid: str, pinfo: dict[str, Any] | None = None) -> list[dict[str, Any]]:
    """Models a provider can run, as [{id, label, note, score{role: 0-100}}]. Only names the
    provider really accepts: CLI catalogs come from the CLIs themselves where possible."""
    meta = PROVIDER_CATALOG.get(pid, {})
    if pid == "claude-sub":
        return [dict(m) for m in _CLAUDE_MODELS]
    if pid == "gemini-sub":
        names = (_cli_models_cached("gemini", _load_gemini_models) if shutil.which("gemini") else None) or _GEMINI_FALLBACK
        out = []
        for n in names:
            low = n.lower()
            if n == "auto":
                out.append({"id": "auto", "label": "Auto", "note": "Gemini picks per request", "score": {"default": 70, "code": 60, "smart": 60}})
            elif "lite" in low:
                out.append({"id": n, "label": n.replace("gemini-", "").replace("-", " ").title(), "note": "Fastest Gemini", "score": {"fast": 85, "default": 45}})
            elif "flash" in low:
                out.append({"id": n, "label": n.replace("gemini-", "").replace("-", " ").title(), "note": "Fast and capable", "score": {"fast": 75, "default": 72, "code": 60, "computer": 55}})
            elif "pro" in low:
                out.append({"id": n, "label": n.replace("gemini-", "").replace("-", " ").title(), "note": "Most capable Gemini", "score": {"smart": 82, "code": 75, "default": 55}})
            else:
                out.append({"id": n, "label": n, "note": "", "score": {}})
        return out
    if pid == "codex-sub":
        rows = (_cli_models_cached("codex", _load_codex_models) if shutil.which("codex") else None) or _CODEX_FALLBACK
        out = []
        for i, m in enumerate(rows):
            desc = m.get("description", "")
            low = desc.lower()
            score: dict[str, int] = {}
            if "legacy" in low or "previous generation" in low:
                score = {"default": 10}
            elif i == 0 and m["slug"] != "auto":
                score = {"smart": 86, "code": 80, "default": 60}
            elif "coding" in low or "everyday" in low:
                score = {"code": 86, "default": 74, "computer": 55}
            elif "fast" in low or "affordable" in low:
                score = {"fast": 80, "default": 50}
            elif m["slug"] == "auto":
                score = {"default": 60, "code": 60}
            out.append({"id": m["slug"], "label": m.get("display_name") or m["slug"], "note": desc, "score": score,
                        "legacy": score == {"default": 10}})
        current = [m for m in out if not m.pop("legacy")]
        return current or out
    if pid == "antigravity-sub":
        return _antigravity_models(pinfo)
    if meta.get("kind") == "subscription":
        return [{"id": "auto", "label": "Default", "note": "The CLI's own default model", "score": {"default": 50, "code": 50, "smart": 45}}]
    if meta.get("kind") == "cloud":
        cfg_model = (pinfo or {}).get("model") or meta.get("default_model", "default")
        out = [{"id": cfg_model, "label": cfg_model, "note": "Your default model for this key",
                "score": {"smart": 70, "code": 70, "default": 68, "computer": 50, "vision": 65 if meta.get("supports_vision") else 0}}]
        fm = meta.get("fast_model")
        if fm and fm != cfg_model:
            out.append({"id": fm, "label": fm, "note": "Faster, cheaper", "score": {"fast": 75, "default": 50}})
        return out
    return []


def _local_model_entry(name: str) -> dict[str, Any]:
    low = name.lower()
    vision = is_vision_model_name(name)
    m = re.search(r"(\d+(?:\.\d+)?)b\b", low)
    size_b = float(m.group(1)) if m else 7.0
    score: dict[str, int] = {}
    if vision:
        score = {"vision": 82, "grounder": 82 - int(min(size_b, 30)), "computer": 60, "default": 40}
    elif "coder" in low or "code" in low:
        score = {"code": 80, "default": 50, "fast": 40}
    elif "embed" in low:
        score = {}
    else:
        score = {"default": 78, "fast": int(max(40, 85 - size_b * 2)), "smart": int(min(80, 55 + size_b)),
                 "code": 60, "computer": 80 if "pilot" in low else 72}
    note = "Runs on this computer · private"
    return {"id": name, "label": name, "note": note, "score": score, "vision": vision}


def _fix(label: str, argv: list[str], kind: str = "run") -> dict[str, Any]:
    return {"label": label, "argv": argv, "kind": kind}


def explain_ai_error(pid: str, raw: str) -> tuple[str, dict[str, Any] | None]:
    """Turns a provider/CLI error into one plain sentence plus a one-click fix."""
    name = PROVIDER_SHORT.get(pid, pid)
    low = (raw or "").lower()
    tool = _SETUP_TOOLS.get(pid)
    if pid == "ollama" and not shutil.which("ollama"):
        return ("No model is available for this: Ollama (local AI) isn't installed, and no cloud model is allowed.",
                _fix("Install Ollama", ["obuntu-ai", "pull"], "run"))
    if pid == "ollama" and ("no local ollama model" in low or "pull a model" in low):
        return ("No local model is downloaded yet. Download one below.", None)
    if "blocked by" in low and "policy" in low or "mode=local" in low:
        return (f"Cloud AI is switched off (Local only), so {name} can't be used.",
                _fix("Allow cloud", ["obuntu-ai", "policy", "hybrid"], "policy"))
    if "unrecognized_model" in low or "unknown model" in low or "model not found" in low or "invalid model" in low \
            or ("model" in low and ("not found" in low or "does not exist" in low or "not supported" in low or "not available" in low)):
        if pid == "ollama":
            return ("That model isn't downloaded on this computer.", None)
        return (f"{name} doesn't offer that model on your account. Pick another one.", None)
    if any(t in low for t in ("not logged in", "login", "log in", "sign in", "signin", "unauthorized", "authenticat",
                               "oauth", "401", "credentials", "api key", "invalid_api_key", "403")):
        if tool:
            return (f"You're not signed in to {name} (or the sign-in expired).", _fix("Sign in", [SETUP_TOOL, tool], "setup"))
        return (f"{name} rejected the key. Add a new one.", _fix("Add key", ["obuntu-ai", "connect", pid], "connect"))
    if any(t in low for t in ("rate limit", "usage limit", "quota", "429", "too many requests", "limit reached", "credit")):
        return (f"You've hit {name}'s usage limit for now. Try again later or pick another model.", None)
    if "trusted" in low and "folder" in low or "trusted directory" in low:
        return (f"{name} refused to run outside a trusted folder. Update Obuntu and try again.", None)
    if any(t in low for t in ("no such file", "not installed", "filenotfound", "command not found", "errno 2")):
        if tool:
            return (f"{name}'s app isn't installed.", _fix("Install", [SETUP_TOOL, tool], "setup"))
        if pid == "ollama":
            return ("Ollama (local AI) isn't installed.", _fix("Install", ["obuntu-ai", "pull"], "run"))
    if pid in ("ollama", "local-openai") and any(t in low for t in ("connection refused", "urlopen error", "timed out", "unreachable", "no local")):
        return ("The local AI engine isn't running.", _fix("Start", ["obuntu-ai", "pull"], "run") if pid == "ollama" else None)
    if pid == "antigravity-sub" and ("no output" in low or "empty answer" in low):
        return ("Antigravity ran but printed nothing (a known agy bug outside a terminal). Update it and try again.",
                _fix("Update", ["obuntu-install-item", "antigravity", "--inline"], "run"))
    if "timed out" in low or "timeout" in low:
        return (f"{name} took too long to answer. Check your connection and try again.", None)
    first = (raw or "").strip().splitlines()[0] if (raw or "").strip() else "unknown error"
    return (f"{name} failed: {first[:160]}", None)


def route_options(cfg: dict[str, Any] | None = None, *, hw_tier: str = "mid",
                  providers_status: list[dict[str, Any]] | None = None) -> dict[str, Any]:
    """Everything the AI Hub needs to let people pick a model per job safely."""
    cfg = cfg or load_policy()
    mode = str(cfg.get("mode", "local")).lower()
    items = providers_status if providers_status is not None else inspect_all_providers(cfg)
    by_id = {p["id"]: p for p in items}
    ucfg = load_user_providers()
    routes = ucfg.get("routes", {})
    options: list[dict[str, Any]] = []
    setup: list[dict[str, Any]] = []
    cloud_blocked: list[str] = []

    def add_opt(pid: str, m: dict[str, Any], ok: bool, status: str, status_text: str, fix: dict | None, vision: bool) -> None:
        pmeta = PROVIDER_CATALOG.get(pid, {})
        spec = f"{pid}:{m['id']}"
        score = dict(m.get("score") or {})
        if pmeta.get("kind") == "local":
            score = {k: v + (20 if mode == "local" else (8 if k in ("default", "fast", "computer", "grounder") else 0)) for k, v in score.items()}
        roles = [r for r in TASK_ROLES if (vision or r not in VISION_ROLES)]
        options.append({
            "spec": spec, "provider": pid, "model": m["id"],
            "label": (PROVIDER_SHORT.get(pid, pid) + " · " + m["label"]) if pmeta.get("kind") != "local" else m["label"],
            "group": pmeta.get("kind", "local"), "note": m.get("note", ""), "vision": vision,
            "ok": ok, "status": status, "status_text": status_text, "fix": fix,
            "roles": roles, "score": score,
        })

    # --- Local: Ollama ---
    ol = by_id.get("ollama", {})
    ol_installed = bool(ol.get("installed"))
    ol_models = [n for n in (ol.get("models") or []) if "embed" not in n.lower()]
    if ol_models:
        # full list (inspect_all_providers truncates to 12)
        full = [m["name"] for m in ollama_list_models(cfg.get("ollama_url", "http://127.0.0.1:11434"),
                                                        exclude_cloud=(mode == "local")) if m.get("name")]
        ol_models = [n for n in (full or ol_models) if "embed" not in n.lower()]
    for n in ol_models:
        e = _local_model_entry(n)
        add_opt("ollama", e, True, "ready", "Ready · on this computer", None, e["vision"])
    have = set(ol_models) | {n.removesuffix(":latest") for n in ol_models}
    suggested: set[str] = set()
    for role in TASK_ROLES:
        tag = _LOCAL_SUGGEST[role].get(hw_tier) or _LOCAL_SUGGEST[role]["mid"]
        if tag in have or tag in suggested:
            continue
        suggested.add(tag)
        e = _local_model_entry(tag)
        size = _LOCAL_SIZES_GB.get(tag)
        e["note"] = f"Free download{f' · {size} GB' if size else ''} · runs privately on this computer"
        e["score"] = {k: v - 6 for k, v in e["score"].items()}
        txt = "Not downloaded" if ol_installed else "Needs Ollama (free, local)"
        add_opt("ollama", e, False, "download", txt, _fix("Download", ["obuntu-ai", "pull", tag], "download"), e["vision"])
    # Local OpenAI-compatible server
    lo = by_id.get("local-openai", {})
    if lo.get("ready"):
        for n in (lo.get("models") or [])[:8]:
            e = _local_model_entry(n)
            add_opt("local-openai", e, True, "ready", "Ready · local server", None, e["vision"])

    # --- Subscriptions & API keys ---
    for p in items:
        pid, kind = p["id"], p["kind"]
        if kind not in ("subscription", "cloud"):
            continue
        meta = PROVIDER_CATALOG[pid]
        vision = bool(meta.get("supports_vision"))
        name = PROVIDER_SHORT.get(pid, pid)
        if kind == "subscription":
            if not p.get("installed"):
                continue
            if not p.get("signed_in"):
                tool = _SETUP_TOOLS.get(pid)
                if tool:
                    setup.append({"id": pid, "title": f"{name} isn't signed in",
                                  "note": f"Sign in once to use your {name} plan here.",
                                  "fix": _fix("Sign in", [SETUP_TOOL, tool], "setup")})
                continue
        elif not p.get("configured"):
            continue
        models = provider_models(pid, p)
        if p.get("ready"):
            for m in models:
                add_opt(pid, m, True, "ready", "Ready", None, vision)
        else:
            if not p.get("policy_allowed"):
                cloud_blocked.append(name)
                for m in models:
                    add_opt(pid, m, False, "blocked", "Cloud AI is off",
                            _fix("Allow cloud", ["obuntu-ai", "policy", "hybrid"], "policy"), vision)
    if cloud_blocked:
        setup.insert(0, {"id": "policy", "title": "Cloud AI is switched off",
                         "note": f"{', '.join(cloud_blocked)} {'is' if len(cloud_blocked) == 1 else 'are'} connected but "
                                 "Obuntu is set to Local only. Allow cloud to use " + ("it." if len(cloud_blocked) == 1 else "them."),
                         "fix": _fix("Allow cloud", ["obuntu-ai", "policy", "hybrid"], "policy")})
    if not ol_installed:
        setup.append({"id": "ollama", "title": "No local AI engine yet",
                      "note": "Install Ollama (free) to run models privately on this computer.",
                      "fix": _fix("Install", ["obuntu-ai", "pull"], "run")})

    # --- Per-job summary ---
    def label_for(spec: str) -> str:
        if not spec or spec == "auto":
            return "Automatic"
        for o in options:
            if o["spec"] == spec:
                return o["label"]
        pid, mdl = parse_target_spec(spec)
        pinfo = by_id.get(pid, {})
        mdl = mdl or pinfo.get("model") or PROVIDER_CATALOG.get(pid, {}).get("default_model", "")
        if pid == "ollama":
            return mdl or spec
        return PROVIDER_SHORT.get(pid, pid) + (f" · {mdl}" if mdl and mdl not in ("auto", "default") else "")

    roles_out: dict[str, Any] = {}
    for role in TASK_ROLES:
        cur = routes.get(role, "") or "auto"
        ok, msg, fix = (True, "", None)
        if cur != "auto":
            ok, msg, fix = validate_route(role, cur, cfg, providers_status=items, options=options)
        chain = build_candidate_chain(cfg, role=role, require_vision=(role in VISION_ROLES), providers_status=items)
        active = f"{chain[0][0]}:{chain[0][1]}" if chain and chain[0][1] else (chain[0][0] if chain else "")
        cands = [o for o in options if role in o["roles"] and o["score"].get(role, 0) > 0]
        good = sorted([o for o in cands if o["ok"]], key=lambda o: -o["score"].get(role, 0))
        anyc = sorted(cands, key=lambda o: -o["score"].get(role, 0))
        rec = (good or anyc or [None])[0]
        roles_out[role] = {
            "name": ROLE_NAMES[role], "current": cur, "current_label": label_for(cur),
            "current_ok": ok, "problem": msg, "fix": fix,
            "active": active, "active_label": label_for(active) if active else "Nothing available",
            "recommended": rec["spec"] if rec else "", "recommended_label": rec["label"] if rec else "",
            "recommended_ok": bool(rec and rec["ok"]),
        }
    return {"policy": mode, "cloud_allowed": mode != "local", "hw_tier": hw_tier,
            "roles": roles_out, "options": options, "setup": setup}


def validate_route(role: str, spec: str, cfg: dict[str, Any] | None = None, *,
                   providers_status: list[dict[str, Any]] | None = None,
                   options: list[dict[str, Any]] | None = None) -> tuple[bool, str, dict[str, Any] | None]:
    """(ok, plain-language problem, one-click fix) for putting `spec` on `role`."""
    cfg = cfg or load_policy()
    job = ROLE_NAMES.get(role, role)
    spec = (spec or "").strip()
    if not spec or spec.lower() in ("auto", "clear", "none"):
        return True, "", None
    pid, mdl = parse_target_spec(spec)
    if pid not in PROVIDER_CATALOG:
        return False, f"'{spec}' isn't a model Obuntu knows.", None
    meta = PROVIDER_CATALOG[pid]
    name = PROVIDER_SHORT.get(pid, pid)
    items = providers_status if providers_status is not None else inspect_all_providers(cfg)
    p = next((x for x in items if x["id"] == pid), {})
    if role in VISION_ROLES:
        if not meta.get("supports_vision"):
            return False, f"{name} can't look at images, so it can't do “{job}”. Pick a vision model.", None
        if pid == "ollama" and mdl and not is_vision_model_name(mdl):
            info = ollama_show_model(mdl, cfg.get("ollama_url", "http://127.0.0.1:11434")) or {}
            if "vision" not in [str(c).lower() for c in (info.get("capabilities") or [])]:
                return False, f"{mdl} can't look at images, so it can't do “{job}”. Pick a vision model.", None
    if pid == "ollama":
        if not p.get("installed"):
            return False, "Ollama (local AI) isn't installed yet.", _fix("Install", ["obuntu-ai", "pull"] + ([mdl, "--role", role] if mdl and mdl != "auto" else []), "download")
        url = cfg.get("ollama_url", "http://127.0.0.1:11434")
        try:
            with urllib.request.urlopen(f"{url.rstrip('/')}/api/version", timeout=1.5):
                pass
        except Exception:
            return False, "The local AI engine (Ollama) isn't running.", _fix("Start", ["obuntu-ai", "pull"], "run")
        names = [m["name"] for m in ollama_list_models(url, exclude_cloud=str(cfg.get("mode", "local")).lower() == "local")]
        if not mdl or mdl == "auto":
            if not names:
                return False, "No local models are downloaded yet.", None
            return True, "", None
        if mdl not in names and f"{mdl}:latest" not in names:
            if str(cfg.get("mode", "local")).lower() == "local" and is_ollama_cloud_tag(mdl):
                return False, f"{mdl} runs in the cloud, but Obuntu is set to Local only.", _fix("Allow cloud", ["obuntu-ai", "policy", "hybrid"], "policy")
            return False, f"{mdl} isn't downloaded on this computer yet.", _fix("Download", ["obuntu-ai", "pull", mdl, "--role", role], "download")
        return True, "", None
    if pid == "local-openai":
        if not p.get("ready"):
            return False, "No local model server is running (llama-server / LM Studio / vLLM).", None
        return True, "", None
    if meta["kind"] == "subscription":
        tool = _SETUP_TOOLS.get(pid)
        if not p.get("installed"):
            return False, f"{name}'s app isn't installed.", (_fix("Install", [SETUP_TOOL, tool], "setup") if tool else None)
        if not p.get("signed_in"):
            return False, f"You're not signed in to {name}.", (_fix("Sign in", [SETUP_TOOL, tool], "setup") if tool else None)
    elif not p.get("configured"):
        return False, f"{name} isn't connected: add an API key first.", _fix("Add key", ["obuntu-ai", "connect", pid], "connect")
    if meta["kind"] == "subscription" and mdl and mdl != "auto":
        pm = provider_models(pid, p)
        known = [m["id"] for m in pm]
        # Antigravity's list is only authoritative when it came from `agy models`
        agy_guess = pid == "antigravity-sub" and all("sign in to see yours" in m.get("note", "") for m in pm if m["id"] != "auto")
        full_name_ok = (pid == "claude-sub" and mdl.startswith("claude-")) or agy_guess
        if known and mdl not in known and not full_name_ok:
            return False, f"{name} doesn't have a model called “{mdl}”. Choose one of: {', '.join(k for k in known if k != 'auto')}.", None
    if not p.get("policy_allowed"):
        return False, f"Cloud AI is switched off (Local only), so {name} can't be used.", _fix("Allow cloud", ["obuntu-ai", "policy", "hybrid"], "policy")
    return True, "", None


# ---------------------------------------------------------------------------
# Model search: every model Obuntu knows (local library, CLIs, API keys, voice)
# ---------------------------------------------------------------------------

# Curated Ollama library: (tag, download GB, capability tags, one-line note).
# Sizes are the default Q4 downloads from ollama.com/library.
OLLAMA_LIBRARY: list[tuple[str, float, tuple[str, ...], str]] = [
    ("qwen3:0.6b", 0.5, ("fast", "tiny"), "Tiny Qwen 3 for quick, simple replies"),
    ("qwen3:1.7b", 1.4, ("fast",), "Small Qwen 3, fast on any PC"),
    ("qwen3:4b", 2.5, ("fast", "reasoning", "tools"), "Small all-rounder with thinking mode"),
    ("qwen3:8b", 5.2, ("reasoning", "tools"), "Balanced everyday model with thinking mode"),
    ("qwen3:14b", 9.3, ("reasoning", "tools"), "Stronger Qwen 3 for harder questions"),
    ("qwen3:30b", 19.0, ("reasoning", "tools", "moe"), "Mixture-of-experts: fast for its size"),
    ("qwen3:32b", 20.0, ("reasoning", "tools"), "Largest dense Qwen 3"),
    ("qwen3-coder:30b", 19.0, ("coding", "tools", "moe"), "Qwen's agentic coding model"),
    ("qwen2.5-coder:1.5b", 1.0, ("coding", "fast"), "Tiny code completion model"),
    ("qwen2.5-coder:3b", 1.9, ("coding", "fast"), "Small coding model"),
    ("qwen2.5-coder:7b", 4.7, ("coding",), "Solid coding model for most GPUs"),
    ("qwen2.5-coder:14b", 9.0, ("coding",), "Strong coding model"),
    ("qwen2.5-coder:32b", 20.0, ("coding",), "Best Qwen 2.5 coder"),
    ("qwen3-vl:2b-instruct", 1.9, ("vision", "fast"), "Small vision model: reads the screen"),
    ("qwen3-vl:4b", 3.3, ("vision",), "Vision model for screenshots and UI"),
    ("qwen3-vl:8b", 6.1, ("vision",), "Accurate vision model for screenshots and UI"),
    ("qwen3-vl:30b", 20.0, ("vision", "moe"), "Large vision model"),
    ("gemma3:1b", 0.8, ("fast", "tiny"), "Google's tiny Gemma 3"),
    ("gemma3:4b", 3.3, ("vision", "fast"), "Gemma 3 with image input"),
    ("gemma3:12b", 8.1, ("vision",), "Gemma 3 with image input, stronger"),
    ("gemma3:27b", 17.0, ("vision",), "Largest Gemma 3"),
    ("gemma3n:e4b", 7.5, ("fast",), "Gemma 3n, built for laptops and phones"),
    ("llama3.2:1b", 1.3, ("fast", "tiny"), "Meta's tiny Llama"),
    ("llama3.2:3b", 2.0, ("fast", "tools"), "Small Llama with tool use"),
    ("llama3.1:8b", 4.9, ("tools",), "Meta's popular 8B model"),
    ("llama3.2-vision:11b", 7.8, ("vision",), "Llama with image input"),
    ("mistral:7b", 4.4, ("tools",), "Mistral's classic 7B"),
    ("mistral-small3.2:24b", 15.0, ("vision", "tools"), "Mistral Small with image input"),
    ("phi4-mini:3.8b", 2.5, ("fast", "tools"), "Microsoft's small reasoning model"),
    ("phi4:14b", 9.1, ("reasoning",), "Microsoft's strong 14B model"),
    ("deepseek-r1:1.5b", 1.1, ("reasoning", "fast"), "Tiny reasoning model"),
    ("deepseek-r1:8b", 5.2, ("reasoning",), "Reasoning model that thinks step by step"),
    ("deepseek-r1:14b", 9.0, ("reasoning",), "Stronger reasoning model"),
    ("deepseek-r1:32b", 20.0, ("reasoning",), "Large reasoning model"),
    ("gpt-oss:20b", 14.0, ("reasoning", "tools", "moe"), "OpenAI's open-weight model"),
    ("gpt-oss:120b", 65.0, ("reasoning", "tools", "moe"), "OpenAI's large open-weight model"),
    ("devstral:24b", 14.0, ("coding", "tools"), "Mistral's agentic coding model"),
    ("granite3.3:8b", 4.9, ("tools",), "IBM Granite, good at following instructions"),
    ("minicpm-v:8b", 5.5, ("vision",), "Vision model, strong at text in images"),
    ("moondream:1.8b", 1.7, ("vision", "fast", "tiny"), "Tiny vision model"),
    ("llava:7b", 4.7, ("vision",), "Classic open vision model"),
]

_SEARCH_SYNONYMS = {
    "image": "vision", "images": "vision", "see": "vision", "screen": "vision", "picture": "vision",
    "code": "coding", "coder": "coding", "programming": "coding", "dev": "coding",
    "quick": "fast", "small": "fast", "offline": "local", "private": "local", "think": "reasoning",
    "thinking": "reasoning", "smart": "reasoning", "speech": "dictation", "transcribe": "dictation",
    "whisper": "dictation", "stt": "dictation", "google": "gemini antigravity", "chatgpt": "codex openai",
    "anthropic": "claude", "gpt": "codex openai gpt", "agy": "antigravity",
}
_STATUS_RANK = {"in_use": 0, "ready": 0, "sign_in": 1, "download": 1, "blocked": 1, "setup": 1,
                "install": 2, "add_key": 2, "too_big": 3}
VOICE_ROLES = ("dictation", "cleanup", "assistant")
VOICE_ROLE_NAMES = {"dictation": "Dictation", "cleanup": "Dictation cleanup", "assistant": "Voice assistant"}
OPENWHISPR_BIN = "/opt/OpenWhispr/open-whispr"


def _fit_for(size_gb: float, hw: dict[str, Any]) -> tuple[str, str]:
    """(fit, text) for a local model of `size_gb` on this hardware: gpu | hybrid | cpu | too_big."""
    need = size_gb * 1.2 + 0.5
    vram = float(hw.get("vram_gb") or 0)
    ram = float(hw.get("ram_gb") or 0)
    if vram and vram >= need:
        return "gpu", "Fits your GPU"
    if ram >= need + 4:
        return ("hybrid", "Fits GPU + memory (slower)") if vram else ("cpu", "Runs on the processor (slower)")
    return "too_big", f"Too big for this PC (needs ~{need:.0f} GB memory)"


def _basic_hw() -> dict[str, Any]:
    ram = 0.0
    try:
        for ln in pathlib.Path("/proc/meminfo").read_text().splitlines():
            if ln.startswith("MemTotal:"):
                ram = round(int(ln.split()[1]) / 1048576, 1)
                break
    except Exception:
        pass
    vram = 0.0
    try:
        vram = round(int((USER_STATE_DIR / "gpu-vram-mb").read_text().strip()) / 1024, 1)
    except Exception:
        pass
    return {"ram_gb": ram, "vram_gb": vram}


def _proc_running(needle: str) -> bool:
    for d in pathlib.Path("/proc").iterdir():
        if not d.name.isdigit():
            continue
        try:
            if needle.encode() in (d / "cmdline").read_bytes():
                return True
        except Exception:
            continue
    return False


def antigravity_app() -> str:
    """Path of the Antigravity desktop app / IDE (agent manager) if installed, else ''."""
    for b in PROVIDER_CATALOG["antigravity-sub"].get("app_bins", []):
        p = b if b.startswith("/") else shutil.which(b)
        if p and os.access(p, os.X_OK):
            return p
    return ""


def openwhispr_status() -> dict[str, Any]:
    """Read-only look at the OpenWhispr desktop app: installed, running, first-run setup
    finished, chosen engines and the models it has downloaded."""
    home = pathlib.Path.home()
    cfg_dir = pathlib.Path(os.environ.get("XDG_CONFIG_HOME", home / ".config")) / "open-whispr"
    cache = pathlib.Path(os.environ.get("XDG_CACHE_HOME", home / ".cache")) / "openwhispr"
    installed = os.access(OPENWHISPR_BIN, os.X_OK)
    set_up = False
    ldb = cfg_dir / "Local Storage" / "leveldb"
    if ldb.is_dir():
        pat = re.compile(rb"onboardingCompleted.{0,4}true")
        for f in list(ldb.glob("*.log")) + list(ldb.glob("*.ldb")):
            try:
                if pat.search(f.read_bytes()):
                    set_up = True
                    break
            except Exception:
                continue
    # Only these non-secret settings are read from its .env (never *_KEY / API keys)
    env: dict[str, str] = {}
    allow = ("LOCAL_TRANSCRIPTION_PROVIDER", "PARAKEET_MODEL", "WHISPER_MODEL", "LOCAL_WHISPER_MODEL",
             "DICTATION_LANGUAGE", "CLEANUP_PROVIDER", "LOCAL_CLEANUP_MODEL", "DICTATION_AGENT_PROVIDER",
             "LOCAL_DICTATION_AGENT_MODEL", "LLAMA_VULKAN_ENABLED")
    try:
        for ln in (cfg_dir / ".env").read_text().splitlines():
            k, _, v = ln.partition("=")
            if k.strip() in allow:
                env[k.strip()] = v.strip().strip('"')
    except Exception:
        pass
    chosen = {"dictation": env.get("PARAKEET_MODEL") or env.get("WHISPER_MODEL") or env.get("LOCAL_WHISPER_MODEL") or "",
              "cleanup": env.get("LOCAL_CLEANUP_MODEL", "") if env.get("CLEANUP_PROVIDER", "local") == "local" else "",
              "assistant": env.get("LOCAL_DICTATION_AGENT_MODEL", "") if env.get("DICTATION_AGENT_PROVIDER", "local") == "local" else ""}
    models: list[dict[str, Any]] = []
    seen_files: set[str] = set()
    try:
        reg = json.loads((cfg_dir / "installed-models.json").read_text())
    except Exception:
        reg = {}
    for key, m in (reg.items() if isinstance(reg, dict) else []):
        try:
            cat, _prov, mid = json.loads(key)
        except Exception:
            continue
        if not isinstance(m, dict):
            continue
        mid = m.get("id") or mid
        if cat == "parakeetModels":
            path = cache / "parakeet-models" / mid
            kind, role, runtime = "speech", "dictation", "sherpa-onnx"
        elif cat == "whisperModels":
            path = cache / "whisper-models" / (m.get("fileName") or f"ggml-{mid}.bin")
            kind, role, runtime = "speech", "dictation", "whisper.cpp"
        else:
            path = cache / "models" / (m.get("fileName") or "")
            kind, runtime = "llm", "llama.cpp"
            role = "cleanup" if mid == chosen["cleanup"] or "text-edit" in mid or "cleanup" in mid else "assistant"
        seen_files.add(str(path))
        size = m.get("sizeBytes") or m.get("expectedSizeBytes") or (float(m.get("sizeMb") or 0) * 1e6)
        roles_in_use = [r for r, v in chosen.items() if v and v == mid]
        models.append({"id": mid, "name": m.get("name") or mid, "kind": kind, "role": role, "runtime": runtime,
                       "note": m.get("description", ""), "size_gb": round(float(size or 0) / 1e9, 1),
                       "downloaded": path.exists() and bool(m.get("fileName") or cat != "localProviders"),
                       "in_use": roles_in_use, "path": str(path)})
    # Files on disk that the registry doesn't list
    for f in sorted(list((cache / "models").glob("*.gguf")) + list((cache / "whisper-models").glob("*.bin")) +
                    [d for d in (cache / "parakeet-models").glob("*") if d.is_dir()]):
        if str(f) in seen_files:
            continue
        is_llm = f.suffix == ".gguf"
        try:
            sz = f.stat().st_size if f.is_file() else sum(x.stat().st_size for x in f.rglob("*") if x.is_file())
        except Exception:
            sz = 0
        models.append({"id": f.stem if f.is_file() else f.name, "name": f.stem if f.is_file() else f.name,
                       "kind": "llm" if is_llm else "speech", "role": "assistant" if is_llm else "dictation",
                       "runtime": "llama.cpp" if is_llm else ("whisper.cpp" if f.suffix == ".bin" else "sherpa-onnx"),
                       "note": "Found in OpenWhispr's model folder", "size_gb": round(sz / 1e9, 1),
                       "downloaded": True, "in_use": [], "path": str(f)})
    backend = dictation_engine()
    if backend != "openwhispr":
        # OpenWhispr isn't what Alt+Space runs: its models are available, not "in use"
        for m in models:
            m["in_use"] = []
    return {"installed": installed, "running": installed and _proc_running("/opt/OpenWhispr/open-whispr"),
            "set_up": set_up, "dictation_engine": backend, "is_dictation_engine": installed and backend == "openwhispr",
            "transcription": env.get("LOCAL_TRANSCRIPTION_PROVIDER", ""), "language": env.get("DICTATION_LANGUAGE", ""),
            "chosen": chosen, "models": models,
            "actions": {"setup": [OPENWHISPR_BIN], "use": ["obuntu-dictate", "backend", "openwhispr"]}}


def dictation_engine() -> str:
    """The engine Alt+Space really uses: voice | openwhispr | builtin. Asks obuntu-dictate
    (explicit choice, then Obuntu Voice once its models are set up, then OpenWhispr,
    then the built-in Whisper) so the AI Hub never disagrees with the hotkey."""
    exe = shutil.which("obuntu-dictate")
    if exe:
        try:
            r = subprocess.run([exe, "backend"], capture_output=True, text=True, timeout=10, stdin=subprocess.DEVNULL)
            b = r.stdout.strip().splitlines()[-1].strip() if r.stdout.strip() else ""
            if r.returncode == 0 and b in ("voice", "openwhispr", "builtin"):
                return b
        except Exception:
            pass
    # Same order as obuntu-dictate's dictation_backend()
    home = pathlib.Path.home()
    try:
        b = (pathlib.Path(os.environ.get("XDG_CONFIG_HOME", home / ".config")) / "obuntu" / "dictation-backend").read_text().strip()
    except Exception:
        b = ""
    has_voice = bool(shutil.which("obuntu-voice"))
    ow = os.access(OPENWHISPR_BIN, os.X_OK)
    if b == "builtin":
        return "builtin"
    if b == "voice" and has_voice:
        return "voice"
    if b == "openwhispr" and ow:
        return "openwhispr"
    return "voice" if has_voice and not ow else ("openwhispr" if ow else "builtin")


def obuntu_voice_models(what: str = "list") -> dict[str, Any] | None:
    """`obuntu-voice-models <list|status> --json`, or None if it isn't there."""
    exe = shutil.which("obuntu-voice-models")
    if not exe:
        return None
    try:
        r = subprocess.run([exe, what, "--json"], capture_output=True, text=True, timeout=25, stdin=subprocess.DEVNULL)
        return json.loads(r.stdout) if r.returncode == 0 and r.stdout.strip() else None
    except Exception:
        return None


def voice_status() -> dict[str, Any]:
    ow = openwhispr_status()
    return {"engine": ow["dictation_engine"], "openwhispr": ow, "obuntu": obuntu_voice_models("status"),
            "actions": {"setup_recommended": ["obuntu-voice-models", "setup"], "open_panel": ["obuntu-voice-models"]}}


def _ollama_installed_names(cfg: dict[str, Any]) -> list[str]:
    url = cfg.get("ollama_url", "http://127.0.0.1:11434")
    names = [m["name"] for m in ollama_list_models(url, exclude_cloud=str(cfg.get("mode", "local")).lower() == "local") if m.get("name")]
    if names or not shutil.which("ollama"):
        return names
    try:  # engine stopped: `ollama list` still reads the local store
        r = subprocess.run(["ollama", "list"], capture_output=True, text=True, timeout=5, stdin=subprocess.DEVNULL)
        return [ln.split()[0] for ln in r.stdout.splitlines()[1:] if ln.strip()]
    except Exception:
        return []


def _tags_from_score(score: dict[str, int], vision: bool) -> list[str]:
    t = []
    if score.get("code", 0) >= 70:
        t.append("coding")
    if score.get("fast", 0) >= 70:
        t.append("fast")
    if score.get("smart", 0) >= 75:
        t.append("reasoning")
    if vision:
        t.append("vision")
    return t


def model_catalog(cfg: dict[str, Any] | None = None, *, hw: dict[str, Any] | None = None,
                  include_voice: bool = True) -> dict[str, Any]:
    """Every model Obuntu knows, with status (ready / sign in / download / install …) and the
    one-click action that makes it usable. Backs `obuntu-ai models --json` and the Hub search."""
    cfg = cfg or load_policy()
    hw = hw or _basic_hw()
    mode = str(cfg.get("mode", "local")).lower()
    items = inspect_all_providers(cfg)
    by_id = {p["id"]: p for p in items}
    routes = load_user_providers().get("routes", {})
    out: list[dict[str, Any]] = []

    def add(e: dict[str, Any]) -> None:
        e.setdefault("tags", [])
        e.setdefault("score", {})
        e.setdefault("size_gb", None)
        e.setdefault("fit", "")
        e["ok"] = e["status"] in ("ready", "in_use")
        e["current_for"] = [r for r in TASK_ROLES if e.get("spec") and routes.get(r) == e["spec"]]
        e["tags"] = list(dict.fromkeys(e["tags"]))
        out.append(e)

    # --- Local: installed Ollama models + curated library ---
    ol = by_id.get("ollama", {})
    ol_installed = bool(ol.get("installed"))
    have = [n for n in _ollama_installed_names(cfg) if "embed" not in n.lower()]
    have_set = set(have) | {n.removesuffix(":latest") for n in have}
    lib = {t: (gb, tags, note) for t, gb, tags, note in OLLAMA_LIBRARY}
    for n in have:
        e = _local_model_entry(n)
        gb, tags, note = lib.get(n.removesuffix(":latest"), (None, (), ""))
        vision = e["vision"] or "vision" in tags
        add({"spec": f"ollama:{n}", "provider": "ollama", "provider_name": "Ollama", "kind": "local", "model": n,
             "label": n, "note": note or "Downloaded · runs privately on this computer", "size_gb": gb,
             "tags": ["local", "private", "installed", *tags, *_tags_from_score(e["score"], vision)],
             "roles": [r for r in TASK_ROLES if vision or r not in VISION_ROLES], "score": e["score"],
             "status": "ready", "status_text": "Ready · on this computer", "action": None})
    for tag, gb, tags, note in OLLAMA_LIBRARY:
        if tag in have_set:
            continue
        e = _local_model_entry(tag)
        vision = "vision" in tags   # curated: trust the library, not the name heuristic
        score = dict(e["score"])
        if not vision and e["vision"]:
            score = {"default": 72, "fast": 70 if gb < 3 else 50, "smart": 60, "code": 55, "computer": 60}
        if "coding" in tags:
            score["code"] = max(score.get("code", 0), 82)
        if "reasoning" in tags:
            score["smart"] = max(score.get("smart", 0), 70)
        fit, fit_txt = _fit_for(gb, hw)
        status = "too_big" if fit == "too_big" else "download"
        txt = fit_txt if fit == "too_big" else (f"Free download · {fit_txt}" if ol_installed else f"Needs Ollama (free) · {fit_txt}")
        add({"spec": f"ollama:{tag}", "provider": "ollama", "provider_name": "Ollama library", "kind": "local", "model": tag,
             "label": tag, "note": note, "size_gb": gb, "fit": fit,
             "tags": ["local", "private", *tags, *_tags_from_score(score, vision), "fits" if fit != "too_big" else "too big"],
             "roles": [r for r in TASK_ROLES if vision or r not in VISION_ROLES], "score": score,
             "status": status, "status_text": txt, "action": _fix("Download", ["obuntu-ai", "pull", tag], "download")})
    lo = by_id.get("local-openai", {})
    if lo.get("ready"):
        for n in lo.get("models") or []:
            e = _local_model_entry(n)
            add({"spec": f"local-openai:{n}", "provider": "local-openai", "provider_name": "Local server", "kind": "local",
                 "model": n, "label": n, "note": "Served by your local model server", "tags": ["local", "private"],
                 "roles": [r for r in TASK_ROLES if e["vision"] or r not in VISION_ROLES], "score": e["score"],
                 "status": "ready", "status_text": "Ready · local server", "action": None})

    # --- Subscriptions & API keys (including ones not set up yet) ---
    for p in items:
        pid, kind = p["id"], p["kind"]
        if kind not in ("subscription", "cloud"):
            continue
        meta = PROVIDER_CATALOG[pid]
        name = PROVIDER_SHORT.get(pid, pid)
        vision = bool(meta.get("supports_vision"))
        tool = _SETUP_TOOLS.get(pid)
        if kind == "subscription":
            if not p.get("installed"):
                status, txt = "install", f"Install {name} and sign in"
                act = _fix("Install", [SETUP_TOOL, tool], "setup") if tool else \
                    _fix("Install", ["obuntu-ai", "agents", "install", meta.get("install_item", "")], "run")
            elif not p.get("signed_in"):
                status, txt = "sign_in", f"Sign in to {name}"
                act = _fix("Sign in", [SETUP_TOOL, tool], "setup") if tool else None
            elif not p.get("policy_allowed"):
                status, txt, act = "blocked", "Cloud AI is off", _fix("Allow cloud", ["obuntu-ai", "policy", "hybrid"], "policy")
            else:
                status, txt, act = "ready", "Ready · your plan", None
        else:
            if not p.get("configured"):
                status, txt, act = "add_key", f"Add your {name} key", _fix("Add key", ["obuntu-ai", "connect", pid], "connect")
            elif not p.get("policy_allowed"):
                status, txt, act = "blocked", "Cloud AI is off", _fix("Allow cloud", ["obuntu-ai", "policy", "hybrid"], "policy")
            else:
                status, txt, act = "ready", "Ready · API key", None
        try:
            models = provider_models(pid, p)
        except Exception:
            models = []
        for m in models:
            score = dict(m.get("score") or {})
            add({"spec": f"{pid}:{m['id']}", "provider": pid, "provider_name": name, "kind": kind, "model": m["id"],
                 "label": f"{name} · {m['label']}", "note": m.get("note", ""),
                 "tags": [kind if kind == "cloud" else "subscription", "cloud", *(m.get("tags") or []),
                          *_tags_from_score(score, vision)],
                 "roles": [r for r in TASK_ROLES if vision or r not in VISION_ROLES], "score": score,
                 "status": status, "status_text": txt, "action": act})

    # --- Voice: Obuntu's own voice models + OpenWhispr's ---
    voice: dict[str, Any] = {}
    if include_voice:
        vl = obuntu_voice_models("list") or {}
        for role, rows in (vl.get("roles") or {}).items():
            for v in rows or []:
                llm = v.get("runtime") == "llama.cpp" or role in ("cleanup", "assistant")
                gb = round(float(v.get("size_mb") or 0) / 1000, 1)
                if v.get("in_use"):
                    status, txt, act = "in_use", f"In use for {VOICE_ROLE_NAMES.get(role, role).lower()}", None
                elif v.get("installed"):
                    status, txt = "ready", "Downloaded · " + (v.get("fit_reason") or "on this computer")
                    act = _fix(f"Use for {VOICE_ROLE_NAMES.get(role, role).lower()}", ["obuntu-voice-models", "use", role, v["id"]], "voice")
                elif v.get("fits") is False:
                    status, txt = "too_big", "Too big for this PC" + (f" ({v.get('fit_reason')})" if v.get("fit_reason") else "")
                    act = _fix("Download", ["obuntu-voice-models", "download", v["id"]], "download")
                else:
                    status, txt = "download", "Free download · " + (v.get("fit_reason") or "runs on this computer")
                    act = _fix("Download", ["obuntu-voice-models", "download", v["id"]], "download")
                if v.get("downloading") is not None:
                    txt = f"Downloading… {v.get('downloading')}%"
                add({"spec": "", "voice_spec": f"{role}:{v['id']}", "provider": "obuntu-voice", "provider_name": "Obuntu voice",
                     "kind": "voice", "model": v["id"], "label": v.get("name") or v["id"],
                     "note": v.get("detail") or v.get("note", ""), "size_gb": gb,
                     "tags": ["voice", role, "local", "private", v.get("runtime", ""), *(["gguf", "llm"] if llm else ["speech"]),
                              *(["recommended"] if v.get("recommended") else []), *(["installed"] if v.get("installed") else [])],
                     "roles": [role], "score": {role: 80 if v.get("recommended") else 60},
                     "status": status, "status_text": txt, "action": act})
        ow = openwhispr_status()
        voice = {"engine": ow["dictation_engine"],
                 "openwhispr": {k: ow[k] for k in ("installed", "running", "set_up", "is_dictation_engine", "dictation_engine", "transcription")}}
        if ow["installed"]:
            for m in ow["models"]:
                status = "in_use" if m["in_use"] else ("ready" if m["downloaded"] else "setup")
                txt = ("In use in OpenWhispr" if m["in_use"] else
                       "Downloaded in OpenWhispr" + ("" if ow["is_dictation_engine"] else " (OpenWhispr isn't the dictation engine)")) \
                    if m["downloaded"] else "Not downloaded"
                add({"spec": "", "provider": "openwhispr", "provider_name": "OpenWhispr", "kind": "voice", "model": m["id"],
                     "label": m["name"], "note": m["note"], "size_gb": m["size_gb"] or None,
                     "tags": ["voice", "openwhispr", m["role"], "local", "private", m["runtime"],
                              *(["gguf", "llm"] if m["kind"] == "llm" else ["speech"])],
                     "roles": [m["role"]], "score": {m["role"]: 70},
                     "status": status, "status_text": txt,
                     "action": None if m["in_use"] else _fix("Open OpenWhispr", [OPENWHISPR_BIN], "app")})
    return {"policy": mode, "hardware": {k: hw.get(k) for k in ("ram_gb", "vram_gb", "gpu_name") if k in hw},
            "voice": voice, "models": out}


def search_models(entries: list[dict[str, Any]], text: str = "", role: str = "") -> list[dict[str, Any]]:
    """Filter catalog entries: every word must match name, provider, tags, note or size.
    `role` keeps models that can do that job (a TASK_ROLE) or voice role."""
    q = (text or "").lower().strip()
    # "under 5 gb", "<5gb", "5gb": a size limit rather than words to match
    max_gb = None
    m = re.search(r"(?:<|under|below|max)?\s*(\d+(?:\.\d+)?)\s*gb\b", q)
    if m:
        max_gb = float(m.group(1))
        q = (q[:m.start()] + " " + q[m.end():]).strip()
    words = [w for w in re.split(r"\s+", q) if w]
    res = []
    for e in entries:
        if role:
            if role not in (e.get("roles") or []):
                continue
            if role in TASK_ROLES and e.get("score") and (e["score"].get(role, 0) or 0) <= 0:
                continue
        if max_gb is not None and not (e.get("size_gb") and e["size_gb"] <= max_gb):
            continue
        if words:
            hay = " ".join([e.get("label", ""), e.get("model", ""), e.get("provider", ""), e.get("provider_name", ""),
                            e.get("note", ""), e.get("kind", ""), e.get("status_text", ""),
                            " ".join(e.get("tags") or []),
                            " ".join(r for r in (e.get("roles") or []) if r in VOICE_ROLES)]).lower()
            if not all(w in hay or any(s in hay for s in _SEARCH_SYNONYMS.get(w, "").split()) for w in words):
                continue
        res.append(e)
    key_role = role if role in TASK_ROLES or role in VOICE_ROLES else "default"
    res.sort(key=lambda e: (_STATUS_RANK.get(e.get("status", ""), 4), -(e.get("score") or {}).get(key_role, 0),
                            e.get("size_gb") or 0, e.get("label", "")))
    return res
