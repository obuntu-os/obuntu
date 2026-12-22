#!/usr/bin/env python3
"""Obuntu clipboard history & safe Taildrop clipboard sharing backend.

Pure Python stdlib backend for:
- CE+ local secret/PII scanning and redaction (single source of truth)
- RAM-only cliphist history listing, previewing, copying, deleting, and QR generation
- Safe Taildrop clipboard sending (RAM-only 0700/0600 staging, MIME allowlist, secret guard)
- Atomic TOCTOU-free Taildrop clipboard receiving & recovery inbox (Obuntu + Omarchy compatible)
"""
from __future__ import annotations

import argparse
import dataclasses
import errno
import fcntl
import hashlib
import html
import ipaddress
import json
import math
import os
import re
import shlex
import shutil
import stat
import subprocess
import sys
import tempfile
import time
import uuid
from pathlib import Path
from typing import Any, Callable, Mapping, Sequence

# ---------------------------------------------------------------------------
# CE+ secret & PII rules (shared with `obuntu-clipboard redact`)
# ---------------------------------------------------------------------------
SECRET_RULES: tuple[tuple[str, re.Pattern[str], str], ...] = (
    (
        "Private key",
        re.compile(r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z0-9 ]*PRIVATE KEY-----"),
        "[REDACTED_PRIVATE_KEY]",
    ),
    ("AWS key", re.compile(r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b"), "[REDACTED_AWS_KEY]"),
    ("GitHub token", re.compile(r"\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{20,}\b"), "[REDACTED_GH_TOKEN]"),
    ("GitHub PAT", re.compile(r"\bgithub_pat_[A-Za-z0-9_]{20,}\b"), "[REDACTED_GH_PAT]"),
    ("Anthropic key", re.compile(r"\bsk-ant-[A-Za-z0-9\-_]{20,}\b"), "[REDACTED_ANTHROPIC_KEY]"),
    ("API key", re.compile(r"\bsk-(?:proj-|live-|test-)?[A-Za-z0-9\-_]{20,}\b"), "[REDACTED_API_KEY]"),
    ("Stripe key", re.compile(r"\b(?:rk|pk)_live_[A-Za-z0-9]{16,}\b"), "[REDACTED_STRIPE_KEY]"),
    ("Slack token", re.compile(r"\bxox[baprs]-[A-Za-z0-9\-]{10,}\b"), "[REDACTED_SLACK_TOKEN]"),
    ("Google API key", re.compile(r"\bAIza[0-9A-Za-z\-_]{35}\b"), "[REDACTED_GOOGLE_KEY]"),
    ("JWT", re.compile(r"\beyJ[A-Za-z0-9_-]{8,}\.eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}"), "[REDACTED_JWT]"),
    (
        "Bearer token",
        re.compile(r"(?i)\b(Bearer\s+)[A-Za-z0-9\-_]+\.[A-Za-z0-9\-_]+\.[A-Za-z0-9\-_]+\b"),
        r"\1[REDACTED_JWT]",
    ),
    (
        "Database password",
        re.compile(r"\b((?:postgres(?:ql)?|mysql|mariadb|mongodb(?:\+srv)?|redis|amqp)://[^:\s/@]+:)([^@\s/]+)(@)"),
        r"\1[REDACTED_PASS]\3",
    ),
    (
        "Secret/password",
        re.compile(
            r"(?i)\b((?:api[_-]?key|secret(?:_key)?|access[_-]?token|auth[_-]?token|refresh[_-]?token|"
            r"token|password|passwd|client[_-]?secret)\s*[:=]\s*[\"\x27]?)([^\s\"\x27,;]{6,})([\"\x27]?)"
        ),
        r"\1[REDACTED_SECRET]\3",
    ),
    ("UK NINO", re.compile(r"\b[A-CEGHJ-PR-TW-Z]{2}\s?\d{2}\s?\d{2}\s?\d{2}\s?[A-D]\b"), "[REDACTED_UK_NINO]"),
    ("Email address", re.compile(r"\b[A-Za-z0-9._%+\-]+@[A-Za-z0-9.\-]+\.[A-Za-z]{2,}\b"), "[REDACTED_EMAIL]"),
    (
        "IP address",
        re.compile(
            r"\b(?!127\.0\.0\.1\b|0\.0\.0\.0\b)(?:(?:25[0-5]|2[0-4]\d|1?\d?\d)\.){3}(?:25[0-5]|2[0-4]\d|1?\d?\d)\b"
        ),
        "[REDACTED_IP]",
    ),
)

# Strict image MIME allowlist (fail-closed on SVG, HTML, executables, etc.)
ALLOWED_IMAGE_MIMES: dict[str, str] = {
    "image/png": "png",
    "image/jpeg": "jpeg",
    "image/webp": "webp",
    "image/gif": "gif",
    "image/bmp": "bmp",
    "image/tiff": "tiff",
}

EXT_TO_MIME: dict[str, str] = {
    "txt": "text/plain",
    "png": "image/png",
    "jpeg": "image/jpeg",
    "webp": "image/webp",
    "gif": "image/gif",
    "bmp": "image/bmp",
    "tiff": "image/tiff",
}

CLIPHIST_FMT_TO_MIME: dict[str, str] = {
    "png": "image/png",
    "jpeg": "image/jpeg",
    "jpg": "image/jpeg",
    "webp": "image/webp",
    "gif": "image/gif",
    "bmp": "image/bmp",
    "tiff": "image/tiff",
    "tif": "image/tiff",
}

# Cross-OS compatible Taildrop clipboard filename patterns (Obuntu + Omarchy)
TAILDROP_CLIPBOARD_RE = re.compile(
    r"^(?:obuntu|omarchy)-clipboard-[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}"
    r"(?: \([0-9]+\))?\.(txt|png|jpeg|webp|gif|bmp|tiff)$"
)
INBOX_CLIPBOARD_RE = re.compile(
    r"^(?:obuntu|omarchy)-clipboard-[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}"
    r"(?: \([0-9]+\))?(?:-[0-9]+)?\.(txt|png|jpeg|webp|gif|bmp|tiff)$"
)

BINARY_SUMMARY_RE = re.compile(r"^\[\[\s*binary data\s+(.+?)\s*\]\]$", re.IGNORECASE)
DIMS_RE = re.compile(r"\b(\d+x\d+)\b")
SIZE_RE = re.compile(r"\b(\d+(?:\.\d+)?\s*(?:B|KiB|MiB|GiB|KB|MB|GB|bytes?))\b", re.IGNORECASE)

MAX_PREVIEW_CHARS = 4000
MAX_NOTIFY_CHARS = 500
MAX_INBOX_PREVIEW_CHARS = 240
MAX_PREVIEW_FILES = 20
MAX_QR_BYTES = 2953
MAX_COLLISIONS = 1000

DEFAULT_SENSITIVE_TTL_SEC = 45
DEFAULT_OCR_SCAN_IMAGES = True
DEFAULT_TAILDROP_INBOX_TTL_SEC = 300
OCR_TIMEOUT_SEC = 2.0
LIVE_CLIPBOARD_KEY = "__live__"
SENSITIVE_TAILDROP_NOTICE = "Sensitive clipboard item received (API key / PII hidden)"

# Candidate 13-19 digit sequences optionally separated by single spaces or hyphens (validated with Luhn)
PAYMENT_CARD_RE = re.compile(r"(?<![0-9A-Za-z])(?:\d[ -]?){12,18}\d(?![0-9A-Za-z])")


def _luhn_valid(digits: str) -> bool:
    """Validate a 13-19 digit payment card number with the Luhn checksum."""
    if not digits.isdigit() or not (13 <= len(digits) <= 19):
        return False
    if len(set(digits)) == 1:
        return False
    total = 0
    for i, ch in enumerate(reversed(digits)):
        d = ord(ch) - 48
        if i % 2 == 1:
            d *= 2
            if d > 9:
                d -= 9
        total += d
    return (total % 10) == 0


def _redact_payment_cards(text: str) -> tuple[str, int]:
    """Redact Luhn-valid payment card numbers without false positives on arbitrary digit sequences."""
    count = 0

    def _repl(m: re.Match[str]) -> str:
        nonlocal count
        raw = m.group(0)
        if " " in raw and "-" in raw:
            return raw
        digits = raw.replace(" ", "").replace("-", "")
        if _luhn_valid(digits):
            count += 1
            return "[REDACTED_CARD]"
        return raw

    out = PAYMENT_CARD_RE.sub(_repl, text)
    return out, count


def redact_text(text: str) -> tuple[str, int]:
    """Redact secrets and UK/general PII from text. Returns (redacted_text, match_count)."""
    count = 0
    out = text
    for _label, pattern, repl in SECRET_RULES:
        out, n = pattern.subn(repl, out)
        count += n
    out, card_n = _redact_payment_cards(out)
    count += card_n
    return out, count


def scan_secrets(text: str) -> list[str]:
    """Return deduplicated labels of secret/PII categories matched in text (never echoing secret values)."""
    matched: list[str] = []
    out = text
    for label, pattern, repl in SECRET_RULES:
        out, n = pattern.subn(repl, out)
        if n > 0 and label not in matched:
            matched.append(label)
    _out, card_n = _redact_payment_cards(out)
    if card_n > 0 and "Payment card" not in matched:
        matched.append("Payment card")
    return matched


def load_clipboard_settings(env: Mapping[str, str] | None = None) -> dict[str, Any]:
    """Load optional ${XDG_CONFIG_HOME:-$HOME/.config}/obuntu/clipboard.json with safe CE+ defaults."""
    defaults: dict[str, Any] = {
        "sensitive_ttl_sec": DEFAULT_SENSITIVE_TTL_SEC,
        "ocr_scan_images": DEFAULT_OCR_SCAN_IMAGES,
        "taildrop_inbox_ttl_sec": DEFAULT_TAILDROP_INBOX_TTL_SEC,
    }
    e = os.environ if env is None else env
    home = e.get("HOME") or str(Path.home())
    xdg_config = e.get("XDG_CONFIG_HOME") or str(Path(home) / ".config")
    cfg_path = Path(xdg_config) / "obuntu" / "clipboard.json"
    try:
        if cfg_path.is_symlink() or not cfg_path.is_file():
            return defaults
        raw = json.loads(cfg_path.read_text(encoding="utf-8"))
        if not isinstance(raw, dict):
            return defaults
    except (OSError, ValueError):
        return defaults

    ttl = raw.get("sensitive_ttl_sec")
    if isinstance(ttl, int) and not isinstance(ttl, bool):
        defaults["sensitive_ttl_sec"] = max(0, ttl)

    ocr = raw.get("ocr_scan_images")
    if isinstance(ocr, bool):
        defaults["ocr_scan_images"] = ocr

    inbox_ttl = raw.get("taildrop_inbox_ttl_sec")
    if isinstance(inbox_ttl, int) and not isinstance(inbox_ttl, bool):
        defaults["taildrop_inbox_ttl_sec"] = max(0, inbox_ttl)

    return defaults


def _format_masked_summary(kind: str, categories: Sequence[str], source: str = "") -> str:
    cats = list(categories)
    if not cats:
        cat_label = "sensitive data"
    elif len(cats) <= 2:
        cat_label = ", ".join(cats)
    else:
        cat_label = f"{', '.join(cats[:2])} +{len(cats) - 2}"
    if kind == "image" or source == "ocr":
        return f"Sensitive image (OCR: {cat_label}) · hidden"
    return f"Sensitive text ({cat_label}) · hidden"


def detect_image_mime(data: bytes) -> str | None:
    """Detect allowlisted raster image MIME type from magic bytes."""
    if data.startswith(b"\x89PNG\r\n\x1a\n"):
        return "image/png"
    if data.startswith(b"\xff\xd8\xff"):
        return "image/jpeg"
    if len(data) >= 12 and data[:4] == b"RIFF" and data[8:12] == b"WEBP":
        return "image/webp"
    if data.startswith((b"GIF87a", b"GIF89a")):
        return "image/gif"
    if data.startswith(b"BM"):
        return "image/bmp"
    if data.startswith((b"II*\x00", b"MM\x00*")):
        return "image/tiff"
    return None


def validate_image_mime(mime: str) -> str:
    """Validate an image MIME type against the strict allowlist and return its file extension."""
    clean = mime.split(";", 1)[0].strip().lower()
    ext = ALLOWED_IMAGE_MIMES.get(clean)
    if not ext:
        raise ValueError(f"Unsupported or disallowed image MIME type: {mime}")
    return ext


def format_text_preview(raw: bytes, max_chars: int = MAX_NOTIFY_CHARS) -> str:
    """Build an HTML-escaped literal Pango/mako preview preserving newlines and stripping NUL bytes."""
    text = raw.decode("utf-8", "replace").replace("\x00", "")
    if len(text) > max_chars:
        text = text[:max_chars] + "…"
    return html.escape(text, quote=False)


def format_taildrop_target(peer: str) -> str:
    """Format a Tailscale peer address or hostname for `tailscale file cp`, bracketing IPv6 addresses."""
    p = peer.strip()
    if not p:
        raise ValueError("Peer address or name is required")
    if p.startswith("["):
        if p.endswith("]:"):
            return p
        if p.endswith("]"):
            return f"{p}:"
        raise ValueError(f"Malformed bracketed peer address: {peer}")
    try:
        addr = ipaddress.ip_address(p)
        if addr.version == 6:
            return f"[{p}]:"
        return f"{p}:"
    except ValueError:
        return f"{p.rstrip(':')}:"


def _format_age(mtime: float, now: float | None = None) -> str:
    delta = max(0, int((now if now is not None else time.time()) - mtime))
    if delta < 60:
        return "just now"
    if delta < 3600:
        return f"{delta // 60}m ago"
    if delta < 86400:
        return f"{delta // 3600}h ago"
    return f"{delta // 86400}d ago"


def ensure_private_dir(path: Path) -> Path:
    """Ensure a directory exists with 0700 permissions, refusing symlinks."""
    if path.is_symlink():
        raise PermissionError(f"Refusing symlink directory: {path}")
    path.mkdir(parents=True, exist_ok=True)
    if path.is_symlink() or not path.is_dir():
        raise PermissionError(f"Expected real directory at: {path}")
    os.chmod(path, 0o700)
    return path


@dataclasses.dataclass
class ClipboardConfig:
    """Injectable paths and binaries for hermetic unit testing."""

    cliphist_bin: str = "cliphist"
    wl_copy_bin: str = "wl-copy"
    wl_paste_bin: str = "wl-paste"
    tailscale_bin: str = "tailscale"
    qrencode_bin: str = "qrencode"
    notify_send_bin: str = "notify-send"
    tesseract_bin: str = "tesseract"
    downloads_dir: Path | None = None
    runtime_dir: Path | None = None
    env: Mapping[str, str] | None = None
    no_notify: bool = False
    sensitive_ttl_sec: int | None = None
    ocr_scan_images: bool | None = None
    taildrop_inbox_ttl_sec: int | None = None
    spawn_reaper: bool = True

    @classmethod
    def from_env(
        cls,
        env: Mapping[str, str] | None = None,
        *,
        downloads_dir: Path | None = None,
        runtime_dir: Path | None = None,
        no_notify: bool = False,
    ) -> "ClipboardConfig":
        e = dict(os.environ if env is None else env)
        dl = downloads_dir
        if dl is None and e.get("OBUNTU_TAILDROP_DOWNLOADS"):
            dl = Path(e["OBUNTU_TAILDROP_DOWNLOADS"])
        rt = runtime_dir
        if rt is None and e.get("OBUNTU_CLIPBOARD_RUNTIME_DIR"):
            rt = Path(e["OBUNTU_CLIPBOARD_RUNTIME_DIR"])
        return cls(
            cliphist_bin=e.get("OBUNTU_CLIPHIST_BIN", "cliphist"),
            wl_copy_bin=e.get("OBUNTU_WL_COPY_BIN", "wl-copy"),
            wl_paste_bin=e.get("OBUNTU_WL_PASTE_BIN", "wl-paste"),
            tailscale_bin=e.get("OBUNTU_TAILSCALE_BIN", "tailscale"),
            qrencode_bin=e.get("OBUNTU_QRENCODE_BIN", "qrencode"),
            notify_send_bin=e.get("OBUNTU_NOTIFY_SEND_BIN", "notify-send"),
            tesseract_bin=e.get("OBUNTU_TESSERACT_BIN", "tesseract"),
            downloads_dir=dl,
            runtime_dir=rt,
            env=e,
            no_notify=no_notify or bool(e.get("OBUNTU_NO_NOTIFY")),
            spawn_reaper=not bool(e.get("OBUNTU_CLIPBOARD_NO_REAPER")),
        )

    def base_env(self) -> dict[str, str]:
        return dict(os.environ if self.env is None else self.env)

    def get_sensitive_ttl_sec(self) -> int:
        if self.sensitive_ttl_sec is not None:
            return max(0, int(self.sensitive_ttl_sec))
        return int(load_clipboard_settings(self.base_env())["sensitive_ttl_sec"])

    def get_ocr_scan_images(self) -> bool:
        if self.ocr_scan_images is not None:
            return bool(self.ocr_scan_images)
        return bool(load_clipboard_settings(self.base_env())["ocr_scan_images"])

    def get_taildrop_inbox_ttl_sec(self) -> int:
        if self.taildrop_inbox_ttl_sec is not None:
            return max(0, int(self.taildrop_inbox_ttl_sec))
        return int(load_clipboard_settings(self.base_env())["taildrop_inbox_ttl_sec"])

    def keep_history_enabled(self) -> bool:
        env = self.base_env()
        home = env.get("HOME") or str(Path.home())
        xdg_config = env.get("XDG_CONFIG_HOME") or str(Path(home) / ".config")
        return (Path(xdg_config) / "obuntu" / "clipboard-keep-history").exists()

    def cliphist_env(self) -> dict[str, str]:
        """Match `obuntu_cliphist_env` from common.sh (RAM-only XDG_CACHE_HOME unless opted out)."""
        env = self.base_env()
        rt = env.get("XDG_RUNTIME_DIR", "")
        if not self.keep_history_enabled() and rt:
            cache = ensure_private_dir(Path(rt) / "obuntu-clipboard")
            env["XDG_CACHE_HOME"] = str(cache)
        return env

    def get_runtime_dir(self) -> Path:
        """Return RAM-only 0700 runtime directory (never disk /tmp)."""
        if self.runtime_dir is not None:
            return ensure_private_dir(self.runtime_dir)
        env = self.base_env()
        rt = env.get("XDG_RUNTIME_DIR", "")
        if rt:
            return ensure_private_dir(Path(rt) / "obuntu-clipboard")
        # Fallback to /dev/shm (tmpfs RAM), never /tmp on disk
        shm = Path("/dev/shm")
        if shm.is_dir():
            return ensure_private_dir(shm / f"obuntu-clipboard-{os.getuid()}")
        raise RuntimeError("XDG_RUNTIME_DIR is not set and /dev/shm is unavailable; refusing disk staging")

    def get_downloads_dir(self) -> Path:
        if self.downloads_dir is not None:
            return self.downloads_dir
        env = self.base_env()
        if env.get("OBUNTU_TAILDROP_DOWNLOADS"):
            return Path(env["OBUNTU_TAILDROP_DOWNLOADS"])
        xdg_user_dir = shutil.which("xdg-user-dir", path=env.get("PATH"))
        if xdg_user_dir:
            try:
                res = subprocess.run(
                    [xdg_user_dir, "DOWNLOAD"],
                    env=env,
                    capture_output=True,
                    text=True,
                    timeout=3,
                    check=False,
                )
                out = res.stdout.strip()
                if res.returncode == 0 and out and out != env.get("HOME"):
                    return Path(out)
            except OSError:
                pass
        home = env.get("HOME") or str(Path.home())
        return Path(home) / "Downloads"

    def inbox_dir(self) -> Path:
        """RAM-only ${XDG_RUNTIME_DIR}/obuntu-clipboard/inbox by default (CE+); disk only if opted in."""
        if self.keep_history_enabled():
            return self.get_downloads_dir() / "Taildrop Clipboard"
        return self.get_runtime_dir() / "inbox"

    def staging_dir(self) -> Path:
        return self.get_downloads_dir() / ".obuntu-taildrop"

    def regular_dest_dir(self) -> Path:
        return self.get_downloads_dir() / "Taildrop"

    def ephemeral_ledger_path(self) -> Path:
        return self.get_runtime_dir() / "ephemeral.json"

    def inbox_meta_path(self) -> Path:
        return self.get_runtime_dir() / "inbox_meta.json"


def scan_image_secrets(image_bytes: bytes, cfg: ClipboardConfig) -> list[str]:
    """Run local offline tesseract OCR strictly over stdin/stdout (zero disk temp files) and scan for secrets/PII."""
    if not image_bytes or not cfg.get_ocr_scan_images():
        return []
    try:
        res = subprocess.run(
            [cfg.tesseract_bin, "stdin", "stdout", "--psm", "6", "-l", "eng"],
            input=image_bytes,
            env=cfg.base_env(),
            capture_output=True,
            timeout=OCR_TIMEOUT_SEC,
            check=False,
        )
    except (FileNotFoundError, subprocess.TimeoutExpired, OSError, subprocess.SubprocessError):
        return []
    if res.returncode != 0 or not res.stdout:
        return []
    ocr_text = res.stdout.decode("utf-8", "replace")
    return scan_secrets(ocr_text)


def check_sensitive_mime(cfg: ClipboardConfig) -> bool:
    """Return True if the live Wayland clipboard carries x-kde-passwordManagerHint=secret."""
    try:
        types_res = subprocess.run(
            [cfg.wl_paste_bin, "--list-types"],
            env=cfg.base_env(),
            capture_output=True,
            timeout=1.5,
            check=False,
        )
    except (FileNotFoundError, subprocess.TimeoutExpired, OSError, subprocess.SubprocessError):
        return False
    if types_res.returncode != 0:
        return False
    types = [line.strip() for line in types_res.stdout.decode("utf-8", "replace").splitlines() if line.strip()]
    if "x-kde-passwordManagerHint" not in types:
        return False
    try:
        hint_res = subprocess.run(
            [cfg.wl_paste_bin, "--type", "x-kde-passwordManagerHint"],
            env=cfg.base_env(),
            capture_output=True,
            timeout=1.5,
            check=False,
        )
    except (FileNotFoundError, subprocess.TimeoutExpired, OSError, subprocess.SubprocessError):
        return False
    if hint_res.returncode != 0:
        return False
    return hint_res.stdout.decode("utf-8", "replace").strip().lower() == "secret"


def _send_notification(
    cfg: ClipboardConfig,
    title: str,
    body: str = "",
    *,
    urgency: str = "normal",
    app_name: str = "Obuntu",
    icon: str | None = None,
) -> None:
    if cfg.no_notify:
        return
    env = cfg.base_env()
    if not (env.get("WAYLAND_DISPLAY") or env.get("DISPLAY")):
        return
    cmd = [cfg.notify_send_bin, f"--app-name={app_name}", "-u", urgency]
    if icon:
        cmd.extend(["-i", icon])
    cmd.extend([title, body])
    try:
        subprocess.run(cmd, env=env, stdin=subprocess.DEVNULL, capture_output=True, timeout=5, check=False)
    except (OSError, subprocess.SubprocessError):
        pass


# ---------------------------------------------------------------------------
# RAM-only ephemeral metadata ledger & inbox metadata (never stores raw secrets)
# ---------------------------------------------------------------------------
def _load_json_dict(path: Path) -> dict[str, Any]:
    try:
        if path.is_symlink() or not path.is_file():
            return {}
        data = json.loads(path.read_text(encoding="utf-8"))
        return data if isinstance(data, dict) else {}
    except (OSError, ValueError):
        return {}


def _load_ephemeral_ledger(cfg: ClipboardConfig) -> dict[str, dict[str, Any]]:
    raw = _load_json_dict(cfg.ephemeral_ledger_path())
    out: dict[str, dict[str, Any]] = {}
    for k, v in raw.items():
        if isinstance(k, str) and isinstance(v, dict):
            out[k] = v
    return out


def _update_ephemeral_ledger(
    cfg: ClipboardConfig,
    mutator: Callable[[dict[str, dict[str, Any]]], bool],
) -> dict[str, dict[str, Any]]:
    """Atomically read-modify-write ephemeral.json under flock (0600 inside 0700 dir)."""
    rt_dir = cfg.get_runtime_dir()
    lock_path = rt_dir / ".ephemeral.lock"
    ledger_path = rt_dir / "ephemeral.json"
    fd = os.open(lock_path, os.O_RDWR | os.O_CREAT, 0o600)
    try:
        os.chmod(lock_path, 0o600)
        fcntl.flock(fd, fcntl.LOCK_EX)
        ledger = _load_ephemeral_ledger(cfg)
        changed = mutator(ledger)
        if changed:
            payload = json.dumps(ledger, ensure_ascii=False, sort_keys=True).encode("utf-8")
            _write_private_file(ledger_path, payload)
        return ledger
    finally:
        try:
            fcntl.flock(fd, fcntl.LOCK_UN)
        finally:
            os.close(fd)


def _record_ephemeral_entry(
    cfg: ClipboardConfig,
    entry_id: str,
    *,
    expires_at: float,
    categories: Sequence[str],
    source: str,
    sha256: str,
) -> None:
    record = {
        "expires_at": float(expires_at),
        "categories": list(dict.fromkeys(categories)),
        "source": source,
        "sha256": sha256,
    }

    def _mutate(ledger: dict[str, dict[str, Any]]) -> bool:
        ledger[str(entry_id)] = record
        return True

    _update_ephemeral_ledger(cfg, _mutate)


def _remove_ephemeral_entry(cfg: ClipboardConfig, entry_id: str) -> None:
    def _mutate(ledger: dict[str, dict[str, Any]]) -> bool:
        if entry_id in ledger:
            del ledger[entry_id]
            return True
        return False

    try:
        _update_ephemeral_ledger(cfg, _mutate)
    except OSError:
        pass


def _load_inbox_meta(cfg: ClipboardConfig) -> dict[str, dict[str, Any]]:
    raw = _load_json_dict(cfg.inbox_meta_path())
    return {k: v for k, v in raw.items() if isinstance(k, str) and isinstance(v, dict)}


def _update_inbox_meta(cfg: ClipboardConfig, mutator: Callable[[dict[str, dict[str, Any]]], bool]) -> None:
    try:
        rt_dir = cfg.get_runtime_dir()
        lock_path = rt_dir / ".inbox_meta.lock"
        meta_path = rt_dir / "inbox_meta.json"
        fd = os.open(lock_path, os.O_RDWR | os.O_CREAT, 0o600)
        try:
            os.chmod(lock_path, 0o600)
            fcntl.flock(fd, fcntl.LOCK_EX)
            meta = _load_inbox_meta(cfg)
            if mutator(meta):
                _write_private_file(meta_path, json.dumps(meta, ensure_ascii=False, sort_keys=True).encode("utf-8"))
        finally:
            try:
                fcntl.flock(fd, fcntl.LOCK_UN)
            finally:
                os.close(fd)
    except OSError:
        pass


def _spawn_expiry_reaper(cfg: ClipboardConfig, delay_sec: int) -> None:
    """Spawn a lightweight detached single-shot expiry reaper (`sleep <ttl>; obuntu-clipboard prune`)."""
    if not cfg.spawn_reaper:
        return
    env = cfg.base_env()
    if env.get("OBUNTU_CLIPBOARD_NO_REAPER"):
        return
    sleep_sec = max(1, int(delay_sec) + 1)
    clip_bin = shutil.which("obuntu-clipboard", path=env.get("PATH"))
    if clip_bin:
        prune_cmd = f"exec {shlex.quote(clip_bin)} prune"
    else:
        script_path = Path(__file__).resolve()
        prune_cmd = f"exec {shlex.quote(sys.executable)} {shlex.quote(str(script_path))} prune"
    try:
        subprocess.Popen(
            ["sh", "-c", f"sleep {sleep_sec} && {prune_cmd}"],
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            start_new_session=True,
        )
    except OSError:
        pass


def _remove_preview_files(cfg: ClipboardConfig, entry_id: str) -> None:
    try:
        previews_dir = cfg.get_runtime_dir() / "previews"
        if previews_dir.is_dir() and not previews_dir.is_symlink():
            safe_name = re.sub(r"[^A-Za-z0-9._-]", "_", entry_id)
            for p in previews_dir.glob(f"{safe_name}.*"):
                if p.is_file() and not p.is_symlink():
                    p.unlink(missing_ok=True)
    except OSError:
        pass


def _merge_categories(*lists: Sequence[str]) -> list[str]:
    merged: list[str] = []
    for seq in lists:
        for item in seq:
            if item and item not in merged:
                merged.append(str(item))
    return merged


def _remaining_ttl_sec(eph: Mapping[str, Any] | None, now: float) -> int | None:
    if not eph or eph.get("expires_at") is None:
        return None
    try:
        rem = float(eph["expires_at"]) - now
    except (TypeError, ValueError):
        return None
    return max(0, int(math.ceil(rem)))


# ---------------------------------------------------------------------------
# Cliphist operations
# ---------------------------------------------------------------------------
def _safe_entry_id(entry_id: str) -> str:
    clean = str(entry_id).strip()
    if not clean or "/" in clean or "\\" in clean or ".." in clean or "\n" in clean or "\t" in clean:
        raise ValueError(f"Invalid clipboard entry id: {entry_id!r}")
    return clean


def _decode_entry(cfg: ClipboardConfig, entry_id: str) -> bytes:
    eid = _safe_entry_id(entry_id)
    res = subprocess.run(
        [cfg.cliphist_bin, "decode"],
        input=f"{eid}\t".encode("utf-8"),
        env=cfg.cliphist_env(),
        capture_output=True,
        check=False,
    )
    if res.returncode != 0:
        err = res.stderr.decode("utf-8", "replace").strip() or f"cliphist decode failed ({res.returncode})"
        raise RuntimeError(err)
    return res.stdout


def _raw_cliphist_lines(cfg: ClipboardConfig) -> list[str]:
    try:
        res = subprocess.run(
            [cfg.cliphist_bin, "list"],
            env=cfg.cliphist_env(),
            capture_output=True,
            check=False,
        )
    except FileNotFoundError:
        return []
    if res.returncode != 0:
        return []
    return [line for line in res.stdout.decode("utf-8", "replace").splitlines() if line]


def _cliphist_store(cfg: ClipboardConfig, data: bytes) -> None:
    res = subprocess.run(
        [cfg.cliphist_bin, "-max-items", "300", "store"],
        input=data,
        env=cfg.cliphist_env(),
        capture_output=True,
        check=False,
    )
    if res.returncode != 0:
        err = res.stderr.decode("utf-8", "replace").strip() or f"cliphist store failed ({res.returncode})"
        raise RuntimeError(err)


def _find_stored_entry_id(cfg: ClipboardConfig, digest: str) -> str | None:
    lines = _raw_cliphist_lines(cfg)
    first_id: str | None = None
    for line in lines[:5]:
        if "\t" not in line:
            continue
        eid = line.split("\t", 1)[0].strip()
        if not eid:
            continue
        if first_id is None:
            first_id = eid
        try:
            decoded = _decode_entry(cfg, eid)
            if hashlib.sha256(decoded).hexdigest() == digest:
                return eid
        except Exception:
            continue
    return first_id


def _read_live_clipboard_bytes(cfg: ClipboardConfig) -> bytes | None:
    """Read current live Wayland clipboard bytes (supporting both text and image selections)."""
    img_mime = ""
    try:
        types_res = subprocess.run(
            [cfg.wl_paste_bin, "--list-types"],
            env=cfg.base_env(),
            capture_output=True,
            timeout=1.5,
            check=False,
        )
        if types_res.returncode == 0:
            for line in types_res.stdout.decode("utf-8", "replace").splitlines():
                clean = line.split(";", 1)[0].strip().lower()
                if clean in ALLOWED_IMAGE_MIMES:
                    img_mime = clean
                    break
    except (FileNotFoundError, subprocess.TimeoutExpired, OSError, subprocess.SubprocessError):
        return None

    cmd = [cfg.wl_paste_bin, "--type", img_mime] if img_mime else [cfg.wl_paste_bin, "--no-newline"]
    try:
        res = subprocess.run(cmd, env=cfg.base_env(), capture_output=True, timeout=2.0, check=False)
    except (FileNotFoundError, subprocess.TimeoutExpired, OSError, subprocess.SubprocessError):
        return None
    if res.returncode != 0:
        return None
    return res.stdout


def watch_store(
    cfg: ClipboardConfig,
    payload_type: str,
    data: bytes,
    *,
    now: float | None = None,
) -> dict[str, Any]:
    """Store clipboard payload with CE+ password-manager skip, secret/OCR detection, and ephemeral TTL."""
    if payload_type not in ("text", "image"):
        raise ValueError(f"Unsupported watch-store type: {payload_type!r}")

    cur_time = time.time() if now is None else now
    try:
        prune_expired(cfg, now=cur_time)
    except Exception:
        pass

    if not data:
        return {"ok": True, "stored": False, "skipped": False, "reason": "empty"}

    if check_sensitive_mime(cfg):
        return {"ok": True, "stored": False, "skipped": True, "reason": "password_manager"}

    digest = hashlib.sha256(data).hexdigest()
    ttl = cfg.get_sensitive_ttl_sec()

    if payload_type == "text":
        text = data.decode("utf-8", "replace")
        categories = scan_secrets(text)
        if not categories:
            _cliphist_store(cfg, data)
            return {"ok": True, "stored": True, "sensitive": False, "categories": [], "source": ""}

        if ttl == 0:
            _record_ephemeral_entry(
                cfg,
                LIVE_CLIPBOARD_KEY,
                expires_at=cur_time + DEFAULT_SENSITIVE_TTL_SEC,
                categories=categories,
                source="text",
                sha256=digest,
            )
            _spawn_expiry_reaper(cfg, DEFAULT_SENSITIVE_TTL_SEC)
            return {
                "ok": True,
                "stored": False,
                "sensitive": True,
                "categories": categories,
                "source": "text",
                "ttl_sec": 0,
                "live_clear_sec": DEFAULT_SENSITIVE_TTL_SEC,
            }

        _cliphist_store(cfg, data)
        entry_id = _find_stored_entry_id(cfg, digest)
        ledger_key = entry_id if entry_id is not None else LIVE_CLIPBOARD_KEY
        _record_ephemeral_entry(
            cfg,
            ledger_key,
            expires_at=cur_time + ttl,
            categories=categories,
            source="text",
            sha256=digest,
        )
        _spawn_expiry_reaper(cfg, ttl)
        return {
            "ok": True,
            "stored": True,
            "id": entry_id,
            "sensitive": True,
            "categories": categories,
            "source": "text",
            "ttl_sec": ttl,
        }

    # Image: store immediately in cliphist (zero copy lag), then run offline tesseract OCR in memory.
    _cliphist_store(cfg, data)
    entry_id = _find_stored_entry_id(cfg, digest)
    categories = scan_image_secrets(data, cfg)
    if not categories:
        return {"ok": True, "stored": True, "id": entry_id, "sensitive": False, "categories": [], "source": ""}

    if ttl == 0:
        if entry_id is not None:
            try:
                delete_entry(cfg, entry_id)
            except Exception:
                pass
        _record_ephemeral_entry(
            cfg,
            LIVE_CLIPBOARD_KEY,
            expires_at=cur_time + DEFAULT_SENSITIVE_TTL_SEC,
            categories=categories,
            source="ocr",
            sha256=digest,
        )
        _spawn_expiry_reaper(cfg, DEFAULT_SENSITIVE_TTL_SEC)
        return {
            "ok": True,
            "stored": False,
            "id": entry_id,
            "sensitive": True,
            "categories": categories,
            "source": "ocr",
            "ttl_sec": 0,
            "live_clear_sec": DEFAULT_SENSITIVE_TTL_SEC,
        }

    ledger_key = entry_id if entry_id is not None else LIVE_CLIPBOARD_KEY
    _record_ephemeral_entry(
        cfg,
        ledger_key,
        expires_at=cur_time + ttl,
        categories=categories,
        source="ocr",
        sha256=digest,
    )
    _spawn_expiry_reaper(cfg, ttl)
    return {
        "ok": True,
        "stored": True,
        "id": entry_id,
        "sensitive": True,
        "categories": categories,
        "source": "ocr",
        "ttl_sec": ttl,
    }


def _prune_expired_inbox(cfg: ClipboardConfig, now: float) -> int:
    inbox_ttl = cfg.get_taildrop_inbox_ttl_sec()
    if inbox_ttl <= 0:
        return 0
    inbox = cfg.inbox_dir()
    if inbox.is_symlink() or not inbox.is_dir():
        return 0
    removed_names: list[str] = []
    for entry in list(inbox.iterdir()):
        if entry.is_symlink() or not entry.is_file():
            continue
        if not INBOX_CLIPBOARD_RE.match(entry.name):
            continue
        try:
            st = entry.stat()
            if (now - st.st_mtime) >= inbox_ttl:
                entry.unlink(missing_ok=True)
                removed_names.append(entry.name)
        except OSError:
            continue
    if removed_names:
        def _clean(meta: dict[str, dict[str, Any]]) -> bool:
            changed = False
            for name in removed_names:
                if name in meta:
                    del meta[name]
                    changed = True
            return changed

        _update_inbox_meta(cfg, _clean)
    return len(removed_names)


def prune_expired(cfg: ClipboardConfig, *, now: float | None = None) -> dict[str, Any]:
    """Delete expired ephemeral secrets from cliphist/previews, clear matching live clipboard, and prune old inbox."""
    cur_time = time.time() if now is None else now
    expired_items: list[tuple[str, dict[str, Any]]] = []

    def _collect_and_remove(ledger: dict[str, dict[str, Any]]) -> bool:
        changed = False
        for eid in list(ledger.keys()):
            meta = ledger[eid]
            try:
                exp = float(meta.get("expires_at", 0))
            except (TypeError, ValueError):
                exp = 0.0
            if exp <= cur_time:
                expired_items.append((eid, dict(meta)))
                del ledger[eid]
                changed = True
        return changed

    _update_ephemeral_ledger(cfg, _collect_and_remove)

    pruned_entries: list[str] = []
    expired_hashes: set[str] = set()

    if expired_items:
        list_lines_by_id: dict[str, str] = {}
        need_cliphist = any(eid != LIVE_CLIPBOARD_KEY for eid, _ in expired_items)
        if need_cliphist:
            for line in _raw_cliphist_lines(cfg):
                if "\t" in line:
                    lid = line.split("\t", 1)[0].strip()
                    if lid:
                        list_lines_by_id[lid] = line

        for eid, meta in expired_items:
            sha = str(meta.get("sha256") or "")
            if sha:
                expired_hashes.add(sha)
            if eid == LIVE_CLIPBOARD_KEY:
                continue
            delete_line = list_lines_by_id.get(eid, f"{eid}\t")
            try:
                subprocess.run(
                    [cfg.cliphist_bin, "delete"],
                    input=(delete_line + "\n").encode("utf-8"),
                    env=cfg.cliphist_env(),
                    capture_output=True,
                    check=False,
                )
            except OSError:
                pass
            _remove_preview_files(cfg, eid)
            pruned_entries.append(eid)

    cleared_live = False
    if expired_hashes:
        live_bytes = _read_live_clipboard_bytes(cfg)
        if live_bytes is not None and hashlib.sha256(live_bytes).hexdigest() in expired_hashes:
            try:
                res = subprocess.run(
                    [cfg.wl_copy_bin, "--clear"],
                    env=cfg.base_env(),
                    capture_output=True,
                    timeout=2.0,
                    check=False,
                )
                cleared_live = res.returncode == 0
            except (OSError, subprocess.SubprocessError):
                cleared_live = False

    pruned_inbox = _prune_expired_inbox(cfg, cur_time)
    return {
        "ok": True,
        "pruned_entries": pruned_entries,
        "cleared_live_clipboard": cleared_live,
        "pruned_inbox": pruned_inbox,
    }


def parse_cliphist_line(line: str) -> dict[str, Any] | None:
    if "\t" not in line:
        return None
    entry_id, rest = line.split("\t", 1)
    entry_id = entry_id.strip()
    if not entry_id:
        return None
    m = BINARY_SUMMARY_RE.match(rest.strip())
    if m:
        inner = m.group(1).strip()
        tokens = [t.lower() for t in inner.split()]
        mime = ""
        ext_label = ""
        for tok in tokens:
            if tok in CLIPHIST_FMT_TO_MIME:
                mime = CLIPHIST_FMT_TO_MIME[tok]
                ext_label = ALLOWED_IMAGE_MIMES[mime].upper()
                break
        size_m = SIZE_RE.search(inner)
        dims_m = DIMS_RE.search(inner)
        parts = [p for p in (size_m.group(1) if size_m else "", dims_m.group(1) if dims_m else "") if p]
        size_hint = " · ".join(parts) if parts else inner
        if mime:
            summary = f"{ext_label} image ({size_hint})" if size_hint else f"{ext_label} image"
            return {
                "id": entry_id,
                "kind": "image",
                "summary": summary,
                "mime": mime,
                "size_hint": size_hint,
                "has_secrets": False,
                "secret_categories": [],
                "secret_source": "",
                "expires_in_sec": None,
            }
        return {
            "id": entry_id,
            "kind": "text",
            "summary": rest.strip()[:200],
            "mime": "application/octet-stream",
            "size_hint": size_hint,
            "has_secrets": False,
            "secret_categories": [],
            "secret_source": "",
            "expires_in_sec": None,
        }
    cats = scan_secrets(rest)
    has_sec = bool(cats)
    return {
        "id": entry_id,
        "kind": "text",
        "summary": _format_masked_summary("text", cats, "text") if has_sec else rest[:200],
        "mime": "text/plain",
        "size_hint": "",
        "has_secrets": has_sec,
        "secret_categories": cats,
        "secret_source": "text" if has_sec else "",
        "expires_in_sec": None,
    }


def list_history(cfg: ClipboardConfig) -> list[dict[str, Any]]:
    lines = _raw_cliphist_lines(cfg)
    if not lines:
        return []
    ledger = _load_ephemeral_ledger(cfg)
    now = time.time()
    entries: list[dict[str, Any]] = []
    for line in lines:
        parsed = parse_cliphist_line(line)
        if parsed is None:
            continue
        eph = ledger.get(parsed["id"])
        if eph:
            cats = _merge_categories(parsed.get("secret_categories") or [], eph.get("categories") or [])
            source = str(eph.get("source") or ("ocr" if parsed["kind"] == "image" else "text"))
            parsed["secret_categories"] = cats
            parsed["has_secrets"] = bool(cats) or bool(parsed.get("has_secrets"))
            parsed["secret_source"] = source if parsed["has_secrets"] else ""
            parsed["expires_in_sec"] = _remaining_ttl_sec(eph, now)
            if parsed["has_secrets"]:
                parsed["summary"] = _format_masked_summary(parsed["kind"], cats, source)
        entries.append(parsed)
    return entries


def _prune_previews(previews_dir: Path, keep: int = MAX_PREVIEW_FILES) -> None:
    try:
        files = [p for p in previews_dir.iterdir() if p.is_file() and not p.is_symlink()]
    except OSError:
        return
    if len(files) <= keep:
        return
    files.sort(key=lambda p: p.stat().st_mtime)
    for old in files[: len(files) - keep]:
        try:
            old.unlink()
        except OSError:
            pass


def _write_private_file(path: Path, data: bytes) -> None:
    tmp = path.with_name(f".{path.name}.{uuid.uuid4().hex[:8]}.tmp")
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    try:
        with os.fdopen(fd, "wb") as fh:
            fh.write(data)
        os.chmod(tmp, 0o600)
        os.replace(tmp, path)
    except BaseException:
        try:
            tmp.unlink()
        except OSError:
            pass
        raise


def preview_entry(cfg: ClipboardConfig, entry_id: str) -> dict[str, Any]:
    eid = _safe_entry_id(entry_id)
    raw = _decode_entry(cfg, eid)
    eph = _load_ephemeral_ledger(cfg).get(eid)
    now = time.time()
    expires_in = _remaining_ttl_sec(eph, now)
    img_mime = detect_image_mime(raw)
    if img_mime:
        ext = ALLOWED_IMAGE_MIMES[img_mime]
        previews_dir = ensure_private_dir(cfg.get_runtime_dir() / "previews")
        safe_name = re.sub(r"[^A-Za-z0-9._-]", "_", eid)
        out_path = previews_dir / f"{safe_name}.{ext}"
        _write_private_file(out_path, raw)
        _prune_previews(previews_dir)
        matches = list(eph.get("categories") or []) if eph else []
        source = str(eph.get("source") or "ocr") if (eph and matches) else ""
        return {
            "ok": True,
            "id": eid,
            "kind": "image",
            "path": str(out_path),
            "mime": img_mime,
            "byte_len": len(raw),
            "secret_matches": matches,
            "secret_source": source,
            "has_secrets": bool(matches),
            "expires_in_sec": expires_in,
        }
    full_text = raw.decode("utf-8", "replace")
    matches = _merge_categories(scan_secrets(full_text), (eph.get("categories") or []) if eph else [])
    source = str(eph.get("source") or "text") if (eph and matches) else ("text" if matches else "")
    truncated = len(full_text) > MAX_PREVIEW_CHARS
    return {
        "ok": True,
        "id": eid,
        "kind": "text",
        "text": full_text[:MAX_PREVIEW_CHARS],
        "truncated": truncated,
        "char_len": len(full_text),
        "byte_len": len(raw),
        "mime": "text/plain",
        "secret_matches": matches,
        "secret_source": source,
        "has_secrets": bool(matches),
        "expires_in_sec": expires_in,
    }


def _wl_copy(cfg: ClipboardConfig, raw: bytes, *args: str) -> tuple[int, str]:
    """Put `raw` on the clipboard: (exit code, error text). wl-copy leaves a child running to serve the clipboard, and that
    child keeps whatever pipes it was given: reading its output through a pipe would wait until something else is copied."""
    with tempfile.TemporaryFile() as err:
        res = subprocess.run([cfg.wl_copy_bin, *args], input=raw, env=cfg.base_env(), stdout=subprocess.DEVNULL, stderr=err, check=False)
        err.seek(0)
        return res.returncode, err.read(2000).decode("utf-8", "replace").strip()


def copy_entry(cfg: ClipboardConfig, entry_id: str) -> dict[str, Any]:
    eid = _safe_entry_id(entry_id)
    raw = _decode_entry(cfg, eid)
    img_mime = detect_image_mime(raw)
    rc, err = _wl_copy(cfg, raw, *(["--type", img_mime] if img_mime else []))
    if rc != 0:
        raise RuntimeError(err or f"wl-copy failed ({rc})")
    return {"ok": True, "id": eid, "mime": img_mime or "text/plain", "byte_len": len(raw)}


def delete_entry(cfg: ClipboardConfig, entry_id: str) -> dict[str, Any]:
    eid = _safe_entry_id(entry_id)
    res = subprocess.run(
        [cfg.cliphist_bin, "delete"],
        input=f"{eid}\t".encode("utf-8"),
        env=cfg.cliphist_env(),
        capture_output=True,
        check=False,
    )
    if res.returncode != 0:
        err = res.stderr.decode("utf-8", "replace").strip() or f"cliphist delete failed ({res.returncode})"
        raise RuntimeError(err)
    _remove_preview_files(cfg, eid)
    _remove_ephemeral_entry(cfg, eid)
    return {"ok": True, "id": eid}


def redact_entry(cfg: ClipboardConfig, entry_id: str) -> dict[str, Any]:
    eid = _safe_entry_id(entry_id)
    raw = _decode_entry(cfg, eid)
    if detect_image_mime(raw):
        return {"ok": False, "changed": False, "count": 0, "error": "Clipboard entry is an image, not text"}
    text = raw.decode("utf-8", "replace")
    redacted, count = redact_text(text)
    if count == 0:
        _send_notification(cfg, "Nothing to redact", "No secrets or personal details found")
        return {"ok": True, "changed": False, "count": 0}
    rc, err = _wl_copy(cfg, redacted.encode("utf-8"))
    if rc != 0:
        raise RuntimeError(err or f"wl-copy failed ({rc})")
    _send_notification(cfg, "Clipboard Redacted", f"Stripped {count} secret/PII match(es) locally")
    return {"ok": True, "changed": True, "count": count}


def qr_entry(cfg: ClipboardConfig, entry_id: str) -> dict[str, Any]:
    eid = _safe_entry_id(entry_id)
    raw = _decode_entry(cfg, eid)
    if detect_image_mime(raw):
        return {"ok": False, "error": "QR codes can only be generated for text entries"}
    if not raw:
        return {"ok": False, "error": "Clipboard entry is empty"}
    if len(raw) > MAX_QR_BYTES:
        return {"ok": False, "error": f"Text is too large for a QR code ({len(raw)} bytes, max {MAX_QR_BYTES})"}
    rt_dir = cfg.get_runtime_dir()
    out_path = rt_dir / "qr.png"
    tmp_path = rt_dir / f".qr-{uuid.uuid4().hex[:8]}.png"
    try:
        res = subprocess.run(
            [cfg.qrencode_bin, "-o", str(tmp_path), "-s", "6", "-m", "2", "--"],
            input=raw,
            env=cfg.base_env(),
            capture_output=True,
            check=False,
        )
    except FileNotFoundError:
        return {"ok": False, "error": "qrencode is not installed"}
    if res.returncode != 0 or not tmp_path.is_file():
        tmp_path.unlink(missing_ok=True)
        err = res.stderr.decode("utf-8", "replace").strip() or "qrencode failed"
        return {"ok": False, "error": err}
    os.chmod(tmp_path, 0o600)
    os.replace(tmp_path, out_path)
    return {"ok": True, "path": str(out_path)}


# ---------------------------------------------------------------------------
# Taildrop Sender
# ---------------------------------------------------------------------------
def list_targets(cfg: ClipboardConfig) -> dict[str, Any]:
    """List Taildrop targets sorted online-first alphabetically, keeping offline peers visible."""
    try:
        res = subprocess.run(
            [cfg.tailscale_bin, "file", "cp", "--targets"],
            env=cfg.base_env(),
            capture_output=True,
            text=True,
            timeout=10,
            check=False,
        )
    except FileNotFoundError:
        return {"ok": False, "error": "Tailscale is not installed", "peers": []}
    except subprocess.TimeoutExpired:
        return {"ok": False, "error": "Tailscale timed out listing peers", "peers": []}

    if res.returncode != 0:
        msg = (res.stderr or res.stdout or "Tailscale is not connected").strip()
        return {"ok": False, "error": msg, "peers": []}

    peers: list[dict[str, Any]] = []
    for line in res.stdout.splitlines():
        if not line.strip():
            continue
        parts = line.split("\t")
        addr = parts[0].strip()
        if not addr:
            continue
        name = parts[1].strip() if len(parts) > 1 and parts[1].strip() else addr
        raw_status = parts[2].strip() if len(parts) > 2 else ""
        online = raw_status == "" or raw_status.lower() == "online"
        status_label = "Online" if online else raw_status
        peers.append(
            {
                "address": addr,
                "name": name,
                "status": status_label,
                "raw_status": raw_status,
                "online": online,
            }
        )

    peers.sort(key=lambda p: (not p["online"], p["name"].lower(), p["address"]))
    return {"ok": True, "peers": peers, "error": ""}


def send_clipboard(
    cfg: ClipboardConfig,
    *,
    peer: str,
    entry_id: str | None = None,
    text_bytes: bytes | None = None,
    image_mime: str | None = None,
    image_path: Path | None = None,
    redact: bool = False,
    allow_secrets: bool = False,
) -> dict[str, Any]:
    """Stage clipboard payload in RAM-only 0700/0600 temp file and send via Taildrop."""
    sources = int(entry_id is not None) + int(text_bytes is not None) + int(image_path is not None)
    if sources != 1:
        raise ValueError("Specify exactly one of entry_id, text_bytes, or image_path")

    target = format_taildrop_target(peer)
    redacted_count = 0
    secret_matches: list[str] = []

    if entry_id is not None:
        raw = _decode_entry(cfg, entry_id)
        detected = detect_image_mime(raw)
        if detected:
            kind = "image"
            mime = detected
            ext = ALLOWED_IMAGE_MIMES[detected]
            payload = raw
        else:
            kind = "text"
            mime = "text/plain"
            ext = "txt"
            payload = raw
    elif image_path is not None:
        if not image_mime:
            raise ValueError("image_mime is required with image_path")
        ext = validate_image_mime(image_mime)
        if image_path.is_symlink() or not image_path.is_file():
            raise ValueError(f"Image path must be a regular non-symlink file: {image_path}")
        kind = "image"
        mime = image_mime.split(";", 1)[0].strip().lower()
        payload = image_path.read_bytes()
    else:
        assert text_bytes is not None
        kind = "text"
        mime = "text/plain"
        ext = "txt"
        payload = text_bytes

    if kind == "text":
        text = payload.decode("utf-8", "replace")
        secret_matches = scan_secrets(text)
        if secret_matches:
            if redact:
                text, redacted_count = redact_text(text)
                payload = text.encode("utf-8")
            elif not allow_secrets:
                return {
                    "ok": False,
                    "blocked": True,
                    "secret_matches": secret_matches,
                    "error": (
                        f"Blocked: detected {', '.join(secret_matches)}. "
                        "Pass --redact to strip secrets or --allow-secrets to send anyway."
                    ),
                }
    elif kind == "image" and not allow_secrets:
        eph = _load_ephemeral_ledger(cfg).get(entry_id) if entry_id is not None else None
        img_secrets = list(eph.get("categories") or []) if eph else scan_image_secrets(payload, cfg)
        if img_secrets:
            return {
                "ok": False,
                "blocked": True,
                "secret_matches": img_secrets,
                "error": (
                    f"Blocked: OCR detected {', '.join(img_secrets)} inside this image. "
                    "Pass --allow-secrets to send anyway."
                ),
            }

    send_dir = ensure_private_dir(cfg.get_runtime_dir() / "send")
    wire_name = f"obuntu-clipboard-{uuid.uuid4()}.{ext}"
    staged_path = send_dir / wire_name

    fd = os.open(staged_path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    try:
        with os.fdopen(fd, "wb") as fh:
            fh.write(payload)
        os.chmod(staged_path, 0o600)

        try:
            res = subprocess.run(
                [
                    cfg.tailscale_bin,
                    "file",
                    "cp",
                    "--update-interval=0",
                    f"--name={wire_name}",
                    str(staged_path),
                    target,
                ],
                env=cfg.base_env(),
                capture_output=True,
                text=True,
                check=False,
            )
        except FileNotFoundError:
            _send_notification(cfg, "Taildrop Failed", "Tailscale is not installed", urgency="critical")
            return {"ok": False, "error": "Tailscale is not installed"}

        if res.returncode != 0:
            err = (res.stderr or res.stdout or f"tailscale file cp failed ({res.returncode})").strip()
            _send_notification(cfg, "Taildrop Failed", err, urgency="critical")
            return {"ok": False, "error": err}

        peer_label = peer.strip().rstrip(":")
        if redacted_count > 0:
            body = f"Sent redacted clipboard ({redacted_count} match(es) stripped) to {peer_label}"
        elif kind == "image":
            body = f"Sent {ext.upper()} image to {peer_label}"
        else:
            body = f"Sent clipboard text to {peer_label}"
        _send_notification(cfg, "Taildrop Clipboard Sent", body, app_name="Taildrop")
        return {
            "ok": True,
            "peer": peer_label,
            "target": target,
            "name": wire_name,
            "kind": kind,
            "mime": mime,
            "byte_len": len(payload),
            "redacted_count": redacted_count,
        }
    finally:
        try:
            staged_path.unlink()
        except OSError:
            pass


# ---------------------------------------------------------------------------
# Atomic Taildrop Receiver & Recovery Inbox
# ---------------------------------------------------------------------------
def _copy_file_atomic_no_follow(src: Path, dest: Path, mode: int | None) -> None:
    """Copy a regular non-symlink file across filesystems using O_NOFOLLOW + O_EXCL."""
    src_fd = os.open(src, os.O_RDONLY | os.O_NOFOLLOW)
    try:
        st = os.fstat(src_fd)
        if not stat.S_ISREG(st.st_mode):
            raise ValueError(f"Refusing non-regular file: {src}")
        create_mode = mode if mode is not None else (stat.S_IMODE(st.st_mode) & 0o666)
        dst_fd = os.open(dest, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, create_mode)
        try:
            with os.fdopen(src_fd, "rb") as rf:
                src_fd = -1
                with os.fdopen(dst_fd, "wb") as wf:
                    dst_fd = -1
                    shutil.copyfileobj(rf, wf)
                    wf.flush()
                    if mode is not None:
                        os.fchmod(wf.fileno(), mode)
        except BaseException:
            if dst_fd >= 0:
                os.close(dst_fd)
            try:
                dest.unlink()
            except OSError:
                pass
            raise
    finally:
        if src_fd >= 0:
            os.close(src_fd)


def claim_path(src: Path, dest_dir: Path, filename: str, *, mode: int | None = None) -> Path:
    """Atomically move `src` into `dest_dir` via os.link + unlink (with cross-device EXDEV fallback).

    Refuses symlinks and non-regular files to avoid TOCTOU/symlink attacks.
    """
    if src.is_symlink() or not src.is_file():
        raise ValueError(f"Refusing non-regular or symlink file: {src}")
    if not filename or "/" in filename or "\\" in filename or filename in (".", ".."):
        raise ValueError(f"Invalid filename: {filename!r}")
    if dest_dir.is_symlink():
        raise PermissionError(f"Refusing symlink destination directory: {dest_dir}")

    stem, ext = os.path.splitext(filename)
    for i in range(0, MAX_COLLISIONS + 1):
        cand_name = filename if i == 0 else f"{stem}-{i}{ext}"
        cand = dest_dir / cand_name
        try:
            os.link(src, cand)
        except FileExistsError:
            continue
        except OSError as exc:
            if exc.errno != errno.EXDEV:
                raise
            try:
                _copy_file_atomic_no_follow(src, cand, mode)
            except FileExistsError:
                continue
            os.unlink(src)
            return cand
        if mode is not None:
            os.chmod(cand, mode)
        os.unlink(src)
        return cand
    raise RuntimeError(f"Exceeded {MAX_COLLISIONS} filename collisions for {filename}")


def _spawn_clipboard_notify_waiter(cfg: ClipboardConfig, payload_path: Path, ext: str) -> None:
    if cfg.no_notify:
        return
    env = cfg.base_env()
    if not env.get("WAYLAND_DISPLAY"):
        return
    script_path = Path(__file__).resolve()
    cmd = [
        sys.executable,
        str(script_path),
        "_notify-wait",
        "--downloads",
        str(cfg.get_downloads_dir()),
        "--ext",
        ext,
    ]
    if cfg.runtime_dir is not None:
        cmd.extend(["--runtime-dir", str(cfg.runtime_dir)])
    cmd.append(payload_path.name)
    try:
        subprocess.Popen(
            cmd,
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            start_new_session=True,
        )
    except OSError:
        pass


def _scan_inbox_payload(cfg: ClipboardConfig, path: Path, ext: str, *, use_cache: bool = True) -> tuple[list[str], str]:
    if ext == "txt":
        try:
            raw = path.read_bytes()
        except OSError:
            return [], ""
        cats = scan_secrets(raw.decode("utf-8", "replace").replace("\x00", ""))
        return cats, ("text" if cats else "")
    if use_cache:
        cached = _load_inbox_meta(cfg).get(path.name)
        if cached is not None:
            cats = list(cached.get("categories") or [])
            return cats, (str(cached.get("source") or "ocr") if cats else "")
    try:
        raw = path.read_bytes()
    except OSError:
        return [], ""
    cats = scan_image_secrets(raw, cfg)
    return cats, ("ocr" if cats else "")


def notify_wait_inbox_item(cfg: ClipboardConfig, filename: str, ext: str) -> int:
    """Wait for user interaction on an incoming Taildrop clipboard notification (never leaking secrets)."""
    path, verified_ext = validate_inbox_filename(cfg.inbox_dir(), filename)
    use_ext = verified_ext or ext
    secret_cats, _src = _scan_inbox_payload(cfg, path, use_ext, use_cache=True)
    is_sensitive = bool(secret_cats)

    if use_ext == "txt":
        title = "Taildrop Clipboard"
        body = (
            SENSITIVE_TAILDROP_NOTICE
            if is_sensitive
            else format_text_preview(path.read_bytes(), max_chars=MAX_NOTIFY_CHARS)
        )
        cmd = [
            cfg.notify_send_bin,
            "--app-name=Taildrop",
            "-u",
            "critical",
            "--action=copy=Put on clipboard",
            "--wait",
            title,
            body,
        ]
    else:
        title = f"Taildrop Clipboard ({use_ext.upper()} image)"
        if is_sensitive:
            body = SENSITIVE_TAILDROP_NOTICE
            cmd = [
                cfg.notify_send_bin,
                "--app-name=Taildrop",
                "-u",
                "critical",
                "--action=copy=Put on clipboard",
                "--wait",
                title,
                body,
            ]
        else:
            body = "Click 'Put on clipboard' to paste this image"
            cmd = [
                cfg.notify_send_bin,
                "--app-name=Taildrop",
                "-u",
                "critical",
                "-i",
                str(path),
                "--action=copy=Put on clipboard",
                "--wait",
                title,
                body,
            ]
    try:
        res = subprocess.run(
            cmd,
            env=cfg.base_env(),
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=900,
            check=False,
        )
    except (OSError, subprocess.SubprocessError):
        return 0
    if res.returncode == 0 and res.stdout.strip() == "copy":
        try:
            put_inbox_item(cfg, path.name)
        except Exception:
            return 1
    return 0


def receive_staged(
    cfg: ClipboardConfig,
    *,
    staging_dir: Path | None = None,
    files_dest: Path | None = None,
) -> dict[str, Any]:
    """Process staged Taildrop files into RAM-only clipboard inbox (0700/0600) or regular Taildrop dir."""
    staging = staging_dir or cfg.staging_dir()
    if staging.is_symlink():
        raise PermissionError(f"Refusing symlink staging directory: {staging}")
    if not staging.exists():
        return {"ok": True, "clipboard": [], "files": [], "skipped_symlinks": []}

    inbox = ensure_private_dir(cfg.inbox_dir())
    regular_dest = files_dest or cfg.regular_dest_dir()

    clipboard_items: list[dict[str, Any]] = []
    regular_files: list[str] = []
    skipped_symlinks: list[str] = []
    meta_updates: dict[str, dict[str, Any]] = {}

    for entry in sorted(staging.iterdir(), key=lambda p: p.name):
        if entry.is_symlink():
            skipped_symlinks.append(entry.name)
            continue
        if not entry.is_file():
            continue
        m = TAILDROP_CLIPBOARD_RE.match(entry.name)
        if m:
            ext = m.group(1)
            claimed = claim_path(entry, inbox, entry.name, mode=0o600)
            cats, src = _scan_inbox_payload(cfg, claimed, ext, use_cache=False)
            meta_updates[claimed.name] = {"categories": cats, "source": src}
            clipboard_items.append(
                {
                    "name": claimed.name,
                    "path": str(claimed),
                    "ext": ext,
                    "mime": EXT_TO_MIME[ext],
                    "has_secrets": bool(cats),
                    "secret_categories": cats,
                    "secret_source": src,
                }
            )
        else:
            if regular_dest.is_symlink():
                raise PermissionError(f"Refusing symlink destination directory: {regular_dest}")
            regular_dest.mkdir(parents=True, exist_ok=True)
            claimed = claim_path(entry, regular_dest, entry.name)
            regular_files.append(str(claimed))

    if meta_updates:
        def _save_meta(meta: dict[str, dict[str, Any]]) -> bool:
            meta.update(meta_updates)
            return True

        _update_inbox_meta(cfg, _save_meta)

    for item in clipboard_items:
        _spawn_clipboard_notify_waiter(cfg, Path(item["path"]), item["ext"])

    if regular_files:
        n = len(regular_files)
        label = "file" if n == 1 else "files"
        _send_notification(
            cfg,
            "Taildrop Received",
            f"Saved {n} incoming {label} to {regular_dest}",
            app_name="Taildrop",
        )

    return {
        "ok": True,
        "clipboard": clipboard_items,
        "files": regular_files,
        "skipped_symlinks": skipped_symlinks,
    }


def validate_inbox_filename(inbox_dir: Path, filename: str) -> tuple[Path, str]:
    """Strictly validate an inbox basename (no traversal, no symlinks, allowed clipboard filename)."""
    if not filename or "/" in filename or "\\" in filename or ".." in filename or filename in (".", ".."):
        raise ValueError(f"Invalid inbox filename: {filename!r}")
    if Path(filename).name != filename:
        raise ValueError(f"Invalid inbox filename: {filename!r}")
    m = INBOX_CLIPBOARD_RE.match(filename)
    if not m:
        raise ValueError(f"Unrecognized Taildrop clipboard filename: {filename!r}")
    ext = m.group(1)
    if inbox_dir.is_symlink():
        raise PermissionError(f"Refusing symlink inbox directory: {inbox_dir}")
    target = inbox_dir / filename
    if target.is_symlink():
        raise ValueError(f"Refusing symlink inbox entry: {filename!r}")
    if not target.is_file():
        raise FileNotFoundError(f"Inbox entry not found: {filename}")
    if target.resolve().parent != inbox_dir.resolve():
        raise ValueError(f"Path traversal blocked: {filename!r}")
    return target, ext


def list_inbox(cfg: ClipboardConfig) -> list[dict[str, Any]]:
    """List unclaimed Taildrop clipboard payloads (masking sensitive previews)."""
    now = time.time()
    _prune_expired_inbox(cfg, now)
    inbox = cfg.inbox_dir()
    if inbox.is_symlink() or not inbox.is_dir():
        return []
    cached_meta = _load_inbox_meta(cfg)
    items: list[dict[str, Any]] = []
    for entry in inbox.iterdir():
        if entry.is_symlink() or not entry.is_file():
            continue
        m = INBOX_CLIPBOARD_RE.match(entry.name)
        if not m:
            continue
        ext = m.group(1)
        mime = EXT_TO_MIME[ext]
        try:
            st = entry.stat()
        except OSError:
            continue
        if ext == "txt":
            try:
                raw = entry.read_bytes()
            except OSError:
                continue
            full_text = raw.decode("utf-8", "replace").replace("\x00", "")
            cats = scan_secrets(full_text)
            has_sec = bool(cats)
            if has_sec:
                preview = SENSITIVE_TAILDROP_NOTICE
            else:
                preview = full_text[:MAX_INBOX_PREVIEW_CHARS] + ("…" if len(full_text) > MAX_INBOX_PREVIEW_CHARS else "")
            items.append(
                {
                    "name": entry.name,
                    "kind": "text",
                    "mime": mime,
                    "size": st.st_size,
                    "mtime": st.st_mtime,
                    "age_label": _format_age(st.st_mtime, now),
                    "preview": preview,
                    "has_secrets": has_sec,
                    "secret_categories": cats,
                    "secret_source": "text" if has_sec else "",
                    "path": str(entry),
                }
            )
        else:
            meta_entry = cached_meta.get(entry.name)
            if meta_entry is not None:
                cats = list(meta_entry.get("categories") or [])
            else:
                cats, _src = _scan_inbox_payload(cfg, entry, ext, use_cache=False)
            has_sec = bool(cats)
            preview = SENSITIVE_TAILDROP_NOTICE if has_sec else f"{ext.upper()} image ({st.st_size} bytes)"
            items.append(
                {
                    "name": entry.name,
                    "kind": "image",
                    "mime": mime,
                    "size": st.st_size,
                    "mtime": st.st_mtime,
                    "age_label": _format_age(st.st_mtime, now),
                    "preview": preview,
                    "has_secrets": has_sec,
                    "secret_categories": cats,
                    "secret_source": "ocr" if has_sec else "",
                    "path": str(entry),
                }
            )
    items.sort(key=lambda x: x["mtime"], reverse=True)
    return items


def put_inbox_item(cfg: ClipboardConfig, filename: str) -> dict[str, Any]:
    """Copy exact inbox file bytes with exact MIME to Wayland clipboard, record ephemeral TTL if sensitive, and unlink."""
    target, ext = validate_inbox_filename(cfg.inbox_dir(), filename)
    mime = EXT_TO_MIME[ext]
    data = target.read_bytes()
    cats, src = _scan_inbox_payload(cfg, target, ext, use_cache=True)
    rc, err = _wl_copy(cfg, data, "--type", mime)
    if rc != 0:
        raise RuntimeError(err or f"wl-copy failed ({rc})")
    target.unlink()

    def _del_meta(meta: dict[str, dict[str, Any]]) -> bool:
        if filename in meta:
            del meta[filename]
            return True
        return False

    _update_inbox_meta(cfg, _del_meta)

    ttl_applied: int | None = None
    if cats:
        ttl = cfg.get_sensitive_ttl_sec()
        ttl_applied = ttl if ttl > 0 else DEFAULT_SENSITIVE_TTL_SEC
        digest = hashlib.sha256(data).hexdigest()
        _record_ephemeral_entry(
            cfg,
            LIVE_CLIPBOARD_KEY,
            expires_at=time.time() + ttl_applied,
            categories=cats,
            source=src or ("text" if ext == "txt" else "ocr"),
            sha256=digest,
        )
        _spawn_expiry_reaper(cfg, ttl_applied)

    return {
        "ok": True,
        "name": filename,
        "mime": mime,
        "byte_len": len(data),
        "has_secrets": bool(cats),
        "secret_categories": cats,
        "ttl_sec": ttl_applied,
    }


def dismiss_inbox_item(cfg: ClipboardConfig, filename: str) -> dict[str, Any]:
    """Safely delete an unclaimed Taildrop clipboard item without copying it."""
    target, _ext = validate_inbox_filename(cfg.inbox_dir(), filename)
    target.unlink()

    def _del_meta(meta: dict[str, dict[str, Any]]) -> bool:
        if filename in meta:
            del meta[filename]
            return True
        return False

    _update_inbox_meta(cfg, _del_meta)
    return {"ok": True, "name": filename}


def wipe_inbox(cfg: ClipboardConfig) -> dict[str, Any]:
    """Remove all unclaimed Taildrop clipboard inbox files, ephemeral ledger, and RAM preview/send/QR dirs."""
    removed = 0
    candidate_inboxes: list[Path] = [cfg.inbox_dir()]
    disk_inbox = cfg.get_downloads_dir() / "Taildrop Clipboard"
    if disk_inbox not in candidate_inboxes:
        candidate_inboxes.append(disk_inbox)

    for inbox in candidate_inboxes:
        if inbox.is_dir() and not inbox.is_symlink():
            for entry in list(inbox.iterdir()):
                try:
                    if entry.is_symlink() or entry.is_file():
                        entry.unlink()
                        removed += 1
                except OSError:
                    pass
    try:
        rt_dir = cfg.get_runtime_dir()
        for sub in ("previews", "send"):
            p = rt_dir / sub
            if p.is_dir() and not p.is_symlink():
                shutil.rmtree(p, ignore_errors=True)
        for fname in ("qr.png", "ephemeral.json", ".ephemeral.lock", "inbox_meta.json", ".inbox_meta.lock"):
            fp = rt_dir / fname
            if fp.is_file() or fp.is_symlink():
                fp.unlink(missing_ok=True)
    except OSError:
        pass
    return {"ok": True, "removed_inbox": removed}


# ---------------------------------------------------------------------------
# CLI entrypoint
# ---------------------------------------------------------------------------
def _print_json(data: Any) -> None:
    sys.stdout.write(json.dumps(data, ensure_ascii=False) + "\n")


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(prog="clipboard_share.py", description="Obuntu clipboard & Taildrop backend")
    sub = parser.add_subparsers(dest="cmd", required=True)

    p_list = sub.add_parser("list", help="List RAM-only cliphist history")
    p_list.add_argument("--json", action="store_true", dest="as_json")

    p_prev = sub.add_parser("preview", help="Preview a cliphist entry")
    p_prev.add_argument("id")
    p_prev.add_argument("--json", action="store_true", dest="as_json")

    p_copy = sub.add_parser("copy", help="Copy a cliphist entry to clipboard")
    p_copy.add_argument("id")
    p_copy.add_argument("--json", action="store_true", dest="as_json")

    p_del = sub.add_parser("delete", help="Delete a cliphist entry")
    p_del.add_argument("id")
    p_del.add_argument("--json", action="store_true", dest="as_json")

    p_red = sub.add_parser("redact-entry", help="Redact a text cliphist entry and copy to clipboard")
    p_red.add_argument("id")
    p_red.add_argument("--json", action="store_true", dest="as_json")
    p_red.add_argument("--no-notify", action="store_true")

    sub.add_parser("redact-stdin", help="Redact stdin text, writing redacted text to stdout and count to stderr")

    p_qr = sub.add_parser("qr", help="Render QR PNG for a text cliphist entry")
    p_qr.add_argument("id")
    p_qr.add_argument("--json", action="store_true", dest="as_json")

    p_targets = sub.add_parser("targets", help="List Taildrop targets")
    p_targets.add_argument("--json", action="store_true", dest="as_json")

    p_send = sub.add_parser("send", help="Send clipboard entry/text/image over Taildrop")
    p_send.add_argument("--id", dest="entry_id")
    p_send.add_argument("--text", action="store_true")
    p_send.add_argument("--image", nargs=2, metavar=("MIME", "PATH"))
    p_send.add_argument("--peer", required=True)
    p_send.add_argument("--redact", action="store_true")
    p_send.add_argument("--allow-secrets", action="store_true")
    p_send.add_argument("--no-notify", action="store_true")
    p_send.add_argument("--json", action="store_true", dest="as_json")

    p_recv = sub.add_parser("receive", help="Process staged Taildrop files")
    p_recv.add_argument("--staging", type=Path)
    p_recv.add_argument("--downloads", type=Path)
    p_recv.add_argument("--dest", type=Path)
    p_recv.add_argument("--no-notify", action="store_true")
    p_recv.add_argument("--json", action="store_true", dest="as_json")

    p_inbox = sub.add_parser("inbox", help="List unclaimed Taildrop clipboard inbox items")
    p_inbox.add_argument("--downloads", type=Path)
    p_inbox.add_argument("--json", action="store_true", dest="as_json")

    p_put = sub.add_parser("put", help="Copy an inbox item onto clipboard and unlink it")
    p_put.add_argument("filename")
    p_put.add_argument("--downloads", type=Path)
    p_put.add_argument("--json", action="store_true", dest="as_json")

    p_dismiss = sub.add_parser("dismiss", help="Discard an inbox item")
    p_dismiss.add_argument("filename")
    p_dismiss.add_argument("--downloads", type=Path)
    p_dismiss.add_argument("--json", action="store_true", dest="as_json")

    p_wipe = sub.add_parser("wipe-inbox", help="Wipe Taildrop clipboard inbox and RAM preview/send dirs")
    p_wipe.add_argument("--downloads", type=Path)
    p_wipe.add_argument("--json", action="store_true", dest="as_json")

    p_ws = sub.add_parser("watch-store", help="Store clipboard bytes from wl-paste --watch with CE+ secret/OCR TTL")
    p_ws.add_argument("--type", dest="payload_type", choices=("text", "image"), required=True)
    p_ws.add_argument("--json", action="store_true", dest="as_json")

    p_prune = sub.add_parser("prune", help="Prune expired sensitive clipboard entries and old Taildrop inbox items")
    p_prune.add_argument("--json", action="store_true", dest="as_json")

    p_nw = sub.add_parser("_notify-wait", help=argparse.SUPPRESS)
    p_nw.add_argument("--downloads", type=Path)
    p_nw.add_argument("--runtime-dir", type=Path, dest="runtime_dir")
    p_nw.add_argument("--ext", required=True)
    p_nw.add_argument("filename")

    return parser


def main(argv: Sequence[str] | None = None, cfg: ClipboardConfig | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(list(argv) if argv is not None else None)
    if cfg is None:
        cfg = ClipboardConfig.from_env(
            downloads_dir=getattr(args, "downloads", None),
            runtime_dir=getattr(args, "runtime_dir", None),
            no_notify=getattr(args, "no_notify", False),
        )

    try:
        if args.cmd == "watch-store":
            data = sys.stdin.buffer.read()
            res = watch_store(cfg, args.payload_type, data)
            if args.as_json:
                _print_json(res)
            return 0

        if args.cmd == "prune":
            res = prune_expired(cfg)
            if args.as_json:
                _print_json(res)
            return 0

        if args.cmd == "redact-stdin":
            text = sys.stdin.buffer.read().decode("utf-8", "replace")
            redacted, count = redact_text(text)
            sys.stdout.write(redacted)
            sys.stderr.write(f"{count}\n")
            return 0

        if args.cmd == "list":
            items = list_history(cfg)
            if args.as_json:
                _print_json(items)
            else:
                for it in items:
                    sys.stdout.write(f"{it['id']}\t{it['summary']}\n")
            return 0

        if args.cmd == "preview":
            res = preview_entry(cfg, args.id)
            if args.as_json:
                _print_json(res)
            else:
                sys.stdout.write(res.get("text", res.get("path", "")) + "\n")
            return 0

        if args.cmd == "copy":
            res = copy_entry(cfg, args.id)
            if args.as_json:
                _print_json(res)
            return 0

        if args.cmd == "delete":
            res = delete_entry(cfg, args.id)
            if args.as_json:
                _print_json(res)
            return 0

        if args.cmd == "redact-entry":
            res = redact_entry(cfg, args.id)
            if args.as_json:
                _print_json(res)
            return 0 if res.get("ok") else 1

        if args.cmd == "qr":
            res = qr_entry(cfg, args.id)
            if args.as_json:
                _print_json(res)
            elif res.get("ok"):
                sys.stdout.write(res["path"] + "\n")
            else:
                sys.stderr.write(res.get("error", "QR failed") + "\n")
            return 0 if res.get("ok") else 1

        if args.cmd == "targets":
            res = list_targets(cfg)
            if args.as_json:
                _print_json(res)
            else:
                if not res["ok"]:
                    sys.stderr.write(res["error"] + "\n")
                    return 1
                for p in res["peers"]:
                    sys.stdout.write(f"{p['address']}\t{p['name']}\t{p['status']}\n")
            return 0

        if args.cmd == "send":
            text_bytes = sys.stdin.buffer.read() if args.text else None
            img_mime = args.image[0] if args.image else None
            img_path = Path(args.image[1]) if args.image else None
            res = send_clipboard(
                cfg,
                peer=args.peer,
                entry_id=args.entry_id,
                text_bytes=text_bytes,
                image_mime=img_mime,
                image_path=img_path,
                redact=args.redact,
                allow_secrets=args.allow_secrets,
            )
            if args.as_json:
                _print_json(res)
            elif not res.get("ok"):
                sys.stderr.write(res.get("error", "Taildrop send failed") + "\n")
            if res.get("ok"):
                return 0
            return 2 if res.get("blocked") else 1

        if args.cmd == "receive":
            res = receive_staged(cfg, staging_dir=args.staging, files_dest=args.dest)
            if args.as_json:
                _print_json(res)
            return 0

        if args.cmd == "inbox":
            items = list_inbox(cfg)
            if args.as_json:
                _print_json(items)
            else:
                for it in items:
                    sys.stdout.write(f"{it['name']}\t{it['kind']}\t{it['age_label']}\n")
            return 0

        if args.cmd == "put":
            res = put_inbox_item(cfg, args.filename)
            if args.as_json:
                _print_json(res)
            return 0

        if args.cmd == "dismiss":
            res = dismiss_inbox_item(cfg, args.filename)
            if args.as_json:
                _print_json(res)
            return 0

        if args.cmd == "wipe-inbox":
            res = wipe_inbox(cfg)
            if args.as_json:
                _print_json(res)
            return 0

        if args.cmd == "_notify-wait":
            return notify_wait_inbox_item(cfg, args.filename, args.ext)

    except Exception as exc:
        if getattr(args, "as_json", False):
            _print_json({"ok": False, "error": str(exc)})
        else:
            sys.stderr.write(f"Error: {exc}\n")
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
