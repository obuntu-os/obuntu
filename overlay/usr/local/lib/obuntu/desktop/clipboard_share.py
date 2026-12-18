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
import html
import ipaddress
import json
import os
import re
import shutil
import subprocess
import sys
import time
import uuid
from pathlib import Path
from typing import Any, Mapping, Sequence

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


def redact_text(text: str) -> tuple[str, int]:
    """Redact secrets and UK/general PII from text. Returns (redacted_text, match_count)."""
    count = 0
    out = text
    for _label, pattern, repl in SECRET_RULES:
        out, n = pattern.subn(repl, out)
        count += n
    return out, count


def scan_secrets(text: str) -> list[str]:
    """Return deduplicated labels of secret/PII categories matched in text (never echoing secret values)."""
    matched: list[str] = []
    out = text
    for label, pattern, repl in SECRET_RULES:
        out, n = pattern.subn(repl, out)
        if n > 0 and label not in matched:
            matched.append(label)
    return matched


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
    downloads_dir: Path | None = None
    runtime_dir: Path | None = None
    env: Mapping[str, str] | None = None
    no_notify: bool = False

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
            downloads_dir=dl,
            runtime_dir=rt,
            env=e,
            no_notify=no_notify or bool(e.get("OBUNTU_NO_NOTIFY")),
        )

    def base_env(self) -> dict[str, str]:
        return dict(os.environ if self.env is None else self.env)

    def cliphist_env(self) -> dict[str, str]:
        """Match `obuntu_cliphist_env` from common.sh (RAM-only XDG_CACHE_HOME unless opted out)."""
        env = self.base_env()
        home = env.get("HOME") or str(Path.home())
        xdg_config = env.get("XDG_CONFIG_HOME") or str(Path(home) / ".config")
        keep_flag = Path(xdg_config) / "obuntu" / "clipboard-keep-history"
        rt = env.get("XDG_RUNTIME_DIR", "")
        if not keep_flag.exists() and rt:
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
        return self.get_downloads_dir() / "Taildrop Clipboard"

    def staging_dir(self) -> Path:
        return self.get_downloads_dir() / ".obuntu-taildrop"

    def regular_dest_dir(self) -> Path:
        return self.get_downloads_dir() / "Taildrop"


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
            }
        return {
            "id": entry_id,
            "kind": "text",
            "summary": rest.strip()[:200],
            "mime": "application/octet-stream",
            "size_hint": size_hint,
            "has_secrets": False,
        }
    return {
        "id": entry_id,
        "kind": "text",
        "summary": rest[:200],
        "mime": "text/plain",
        "size_hint": "",
        "has_secrets": bool(scan_secrets(rest)),
    }


def list_history(cfg: ClipboardConfig) -> list[dict[str, Any]]:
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
    entries: list[dict[str, Any]] = []
    text = res.stdout.decode("utf-8", "replace")
    for line in text.splitlines():
        if not line:
            continue
        parsed = parse_cliphist_line(line)
        if parsed is not None:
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
    img_mime = detect_image_mime(raw)
    if img_mime:
        ext = ALLOWED_IMAGE_MIMES[img_mime]
        previews_dir = ensure_private_dir(cfg.get_runtime_dir() / "previews")
        safe_name = re.sub(r"[^A-Za-z0-9._-]", "_", eid)
        out_path = previews_dir / f"{safe_name}.{ext}"
        _write_private_file(out_path, raw)
        _prune_previews(previews_dir)
        return {
            "ok": True,
            "id": eid,
            "kind": "image",
            "path": str(out_path),
            "mime": img_mime,
            "byte_len": len(raw),
            "secret_matches": [],
        }
    full_text = raw.decode("utf-8", "replace")
    matches = scan_secrets(full_text)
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
    }


def copy_entry(cfg: ClipboardConfig, entry_id: str) -> dict[str, Any]:
    eid = _safe_entry_id(entry_id)
    raw = _decode_entry(cfg, eid)
    img_mime = detect_image_mime(raw)
    cmd = [cfg.wl_copy_bin]
    if img_mime:
        cmd.extend(["--type", img_mime])
    res = subprocess.run(cmd, input=raw, env=cfg.base_env(), capture_output=True, check=False)
    if res.returncode != 0:
        err = res.stderr.decode("utf-8", "replace").strip() or f"wl-copy failed ({res.returncode})"
        raise RuntimeError(err)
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
    try:
        previews_dir = cfg.get_runtime_dir() / "previews"
        if previews_dir.is_dir() and not previews_dir.is_symlink():
            safe_name = re.sub(r"[^A-Za-z0-9._-]", "_", eid)
            for p in previews_dir.glob(f"{safe_name}.*"):
                if p.is_file() and not p.is_symlink():
                    p.unlink(missing_ok=True)
    except OSError:
        pass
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
    res = subprocess.run(
        [cfg.wl_copy_bin],
        input=redacted.encode("utf-8"),
        env=cfg.base_env(),
        capture_output=True,
        check=False,
    )
    if res.returncode != 0:
        err = res.stderr.decode("utf-8", "replace").strip() or f"wl-copy failed ({res.returncode})"
        raise RuntimeError(err)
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
def claim_path(src: Path, dest_dir: Path, filename: str, *, mode: int | None = None) -> Path:
    """Atomically move `src` into `dest_dir` via os.link + unlink with -1/-2 collision suffixes.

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
        payload_path.name,
    ]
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


def notify_wait_inbox_item(cfg: ClipboardConfig, filename: str, ext: str) -> int:
    """Wait for user interaction on an incoming Taildrop clipboard notification."""
    path, verified_ext = validate_inbox_filename(cfg.inbox_dir(), filename)
    use_ext = verified_ext or ext
    if use_ext == "txt":
        title = "Taildrop Clipboard"
        body = format_text_preview(path.read_bytes(), max_chars=MAX_NOTIFY_CHARS)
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
    """Process staged Taildrop files into Taildrop Clipboard inbox (0700/0600) or regular Taildrop dir."""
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
            clipboard_items.append(
                {
                    "name": claimed.name,
                    "path": str(claimed),
                    "ext": ext,
                    "mime": EXT_TO_MIME[ext],
                }
            )
            _spawn_clipboard_notify_waiter(cfg, claimed, ext)
        else:
            if regular_dest.is_symlink():
                raise PermissionError(f"Refusing symlink destination directory: {regular_dest}")
            regular_dest.mkdir(parents=True, exist_ok=True)
            claimed = claim_path(entry, regular_dest, entry.name)
            regular_files.append(str(claimed))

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
    """List unclaimed Taildrop clipboard payloads in ~/Downloads/Taildrop Clipboard."""
    inbox = cfg.inbox_dir()
    if inbox.is_symlink() or not inbox.is_dir():
        return []
    now = time.time()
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
            excerpt = full_text[:MAX_INBOX_PREVIEW_CHARS] + ("…" if len(full_text) > MAX_INBOX_PREVIEW_CHARS else "")
            items.append(
                {
                    "name": entry.name,
                    "kind": "text",
                    "mime": mime,
                    "size": st.st_size,
                    "mtime": st.st_mtime,
                    "age_label": _format_age(st.st_mtime, now),
                    "preview": excerpt,
                    "has_secrets": bool(scan_secrets(full_text)),
                    "path": str(entry),
                }
            )
        else:
            items.append(
                {
                    "name": entry.name,
                    "kind": "image",
                    "mime": mime,
                    "size": st.st_size,
                    "mtime": st.st_mtime,
                    "age_label": _format_age(st.st_mtime, now),
                    "preview": f"{ext.upper()} image ({st.st_size} bytes)",
                    "has_secrets": False,
                    "path": str(entry),
                }
            )
    items.sort(key=lambda x: x["mtime"], reverse=True)
    return items


def put_inbox_item(cfg: ClipboardConfig, filename: str) -> dict[str, Any]:
    """Copy exact inbox file bytes with exact MIME to Wayland clipboard and unlink on success."""
    target, ext = validate_inbox_filename(cfg.inbox_dir(), filename)
    mime = EXT_TO_MIME[ext]
    data = target.read_bytes()
    res = subprocess.run(
        [cfg.wl_copy_bin, "--type", mime],
        input=data,
        env=cfg.base_env(),
        capture_output=True,
        check=False,
    )
    if res.returncode != 0:
        err = res.stderr.decode("utf-8", "replace").strip() or f"wl-copy failed ({res.returncode})"
        raise RuntimeError(err)
    target.unlink()
    return {"ok": True, "name": filename, "mime": mime, "byte_len": len(data)}


def dismiss_inbox_item(cfg: ClipboardConfig, filename: str) -> dict[str, Any]:
    """Safely delete an unclaimed Taildrop clipboard item without copying it."""
    target, _ext = validate_inbox_filename(cfg.inbox_dir(), filename)
    target.unlink()
    return {"ok": True, "name": filename}


def wipe_inbox(cfg: ClipboardConfig) -> dict[str, Any]:
    """Remove all unclaimed Taildrop clipboard inbox files and RAM-staged previews/sends/QR."""
    removed = 0
    inbox = cfg.inbox_dir()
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
        qr = rt_dir / "qr.png"
        if qr.is_file() or qr.is_symlink():
            qr.unlink(missing_ok=True)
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

    p_nw = sub.add_parser("_notify-wait", help=argparse.SUPPRESS)
    p_nw.add_argument("--downloads", type=Path)
    p_nw.add_argument("--ext", required=True)
    p_nw.add_argument("filename")

    return parser


def main(argv: Sequence[str] | None = None, cfg: ClipboardConfig | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(list(argv) if argv is not None else None)
    if cfg is None:
        cfg = ClipboardConfig.from_env(
            downloads_dir=getattr(args, "downloads", None),
            no_notify=getattr(args, "no_notify", False),
        )

    try:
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
