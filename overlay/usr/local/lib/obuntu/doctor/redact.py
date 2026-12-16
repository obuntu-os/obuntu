"""Redaction for everything Doctor stores or shows: the Ask-AI redactor (names, e-mails, addresses,
tokens, Wi-Fi/VPN names, home folder) plus ids that identify one machine. Applied BEFORE anything is
written to the history, so the history on disk is already safe to read aloud."""
from __future__ import annotations

import re

from ai import explain as _ex

_EXTRA = [
    (re.compile(r"\b[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}\b"), "<uuid>"),
    (re.compile(r"(?i)\b(machine-?id|boot_?id|serial(?: number)?)\s*[:=]\s*[0-9A-Za-z-]{8,}"), r"\1=<id>"),
    (re.compile(r"(?i)(\bUSER|LOGNAME|HOSTNAME)=\S+"), r"\1=<name>"),
]
_names_cache: list[str] | None = None


def names() -> list[str]:
    global _names_cache
    if _names_cache is None:
        _names_cache = _ex.private_names()
    return _names_cache


def redact(text: str, extra_names: list[str] | None = None) -> str:
    out = _ex.redact(text or "", (extra_names or []) + names())
    for rx, repl in _EXTRA:
        out = rx.sub(repl, out)
    return out


def cap(text: str, lines: int = 40, chars: int = 3000) -> str:
    """Keep the LAST lines (the end of a log is where it failed)."""
    out, _ = _ex._cap_lines(text or "", lines, chars)
    return out
