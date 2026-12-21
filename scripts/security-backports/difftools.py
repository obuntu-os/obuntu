#!/usr/bin/env python3
"""Small unified-diff helpers for backport recipes (no dependencies).

A recipe patch may list "exclude": ["test/*", ...]: file sections of the downloaded diff that
match are dropped before the patch goes into debian/patches. Upstream fixes usually touch the
test suite too, and the tests in the Ubuntu source (an older release) rarely match, while the
code fix applies cleanly. The recipe still pins the sha256 of the download; the filter is part
of the reviewed recipe, so the result is deterministic.
"""
import fnmatch
import re
import sys


def _split(text):
    """(header, [(path, section_text)]) for a unified or git-format diff."""
    lines = text.splitlines(keepends=True)
    git = any(l.startswith("diff --git ") for l in lines)
    starts = []
    for i, l in enumerate(lines):
        if git:
            m = re.match(r"diff --git a/(\S+) b/(\S+)", l)
            if m:
                starts.append((i, m.group(2)))
        elif l.startswith("--- ") and i + 1 < len(lines) and lines[i + 1].startswith("+++ "):
            p = lines[i + 1][4:].split("\t")[0].strip()
            starts.append((i, re.sub(r"^[ab]/", "", p)))
    if not starts:
        return text, []
    header = "".join(lines[:starts[0][0]])
    secs = []
    for n, (i, path) in enumerate(starts):
        j = starts[n + 1][0] if n + 1 < len(starts) else len(lines)
        secs.append((path, "".join(lines[i:j])))
    return header, secs


def files_in(text):
    return [p for p, _ in _split(text)[1]]


def filter_diff(text, exclude):
    """Drop every file section whose path matches one of the fnmatch patterns."""
    header, secs = _split(text)
    kept = [s for p, s in secs if not any(fnmatch.fnmatch(p, pat) for pat in exclude)]
    if secs and not kept:
        raise ValueError("every file in the patch is excluded")
    return header + "".join(kept)


def is_patch(data):
    """True for a unified diff (git format-patch or plain), False for an HTML page, a bot check or
    an error text: those must never be pinned as a fix patch."""
    head = data.lstrip()[:512].lower()
    if head.startswith(b"<") or b"<html" in head or b"<!doctype" in head:
        return False
    return (bool(re.search(rb"^(diff --git |--- \S)", data, re.M)) and bool(re.search(rb"^\+\+\+ \S", data, re.M))
            and bool(re.search(rb"^@@ ", data, re.M)))


def change_key(data):
    """What a patch changes (its added and removed lines), ignoring headers, hunk positions and
    context: the same fix cherry-picked to two branches has the same key."""
    import hashlib
    lines = [l for l in data.splitlines() if l[:1] in (b"+", b"-") and not l.startswith((b"+++ ", b"--- "))]
    return hashlib.sha256(b"\n".join(lines)).hexdigest()


if __name__ == "__main__":
    sys.stdout.write(filter_diff(sys.stdin.read(), sys.argv[1:]))
