"""Reports: a GitHub issue (and, when a confident small patch exists, a DRAFT pull request) for problems in
Obuntu's own code, an upstream report text for everything else, and a developer bundle. Drafts are always
shown in full; nothing is sent except by `submit_*` with the owner's explicit approval, and organisation
policy can switch reporting off."""
from __future__ import annotations

import hashlib
import json
import os
import pathlib
import re
import shutil
import subprocess
import tempfile
import time
from typing import Any, Callable

from . import classify as cl
from . import context as cx
from . import core
from .redact import cap, redact
from .store import Store

REPO = "obuntu-os/obuntu"
MAX_PATCH_FILES = 3
MAX_PATCH_LINES = 60
PATCH_ROOTS = ("overlay/", "tests/")
FOOTER = "_Prepared by Obuntu Doctor on the reporter's computer. Logs are redacted (names, addresses, tokens, home folder). The reporter read and approved this text before it was sent._"


def reporting_allowed() -> tuple[bool, str]:
    """Organisation policy can disable reporting: ai.allow_problem_reports = false in the managed policy."""
    try:
        from ai import providers as ap
        m = ap.load_managed() or {}
    except Exception:
        return True, ""
    if (m.get("ai") or {}).get("allow_problem_reports") is False:
        return False, f"{m.get('org') or 'Your organisation'} has turned off problem reporting."
    return True, ""


def text_hash(text: str) -> str:
    return hashlib.sha256(text.encode()).hexdigest()[:16]


# ---------------------------------------------------------------------------- issue text

def _steps(p: dict[str, Any]) -> tuple[str, str]:
    ev = p.get("evidence") or {}
    k = p.get("kind")
    hint = "<!-- Reporter: add what you were doing when it happened. -->"
    if k == "crash":
        cmd = ev.get("command line") or ev.get("executable") or p.get("subject")
        return (f"1. Start `{cmd}`.\n2. Use it as you normally would. {hint}\n3. It ends with {ev.get('signal') or 'a crash'}.",
                "The program keeps running.")
    if k == "unit":
        u = p.get("unit") or p.get("subject")
        scope = "--user " if ev.get("scope") == "user" else ""
        return (f"1. Run `systemctl {scope}restart {u}` (or log in / boot, if it starts by itself).\n2. Run `systemctl {scope}status {u}`. {hint}",
                "The service starts and stays active.")
    if k == "task":
        return (f"1. In Obuntu, run: {ev.get('task') or p.get('subject')}.\n2. Wait for it to finish. {hint}", "The task finishes without an error.")
    return (f"1. Do what shows the message \"{p.get('title')}\". {hint}", "The action completes without an error message.")


def draft_issue(p: dict[str, Any], diag: dict[str, Any] | None = None) -> dict[str, Any]:
    """{repo, title, body, hash}: the full issue text, redacted. The owner edits it before it goes anywhere."""
    diag = diag or p.get("diagnosis") or {}
    ev = p.get("evidence") or {}
    org = p.get("origin") or {}
    steps, expected = _steps(p)
    title = redact(f"{org.get('component') or p.get('subject')}: {p.get('title')}")[:100]
    versions = (diag.get("facts") or {}).get("versions") or {}
    vtxt = "\n".join(f"- {k}: {v}" for k, v in versions.items()) or "- (not collected)"
    actual = [p.get("title", "")]
    for k in ("signal", "result", "exit code", "message"):
        if ev.get(k):
            actual.append(f"{k}: {ev[k]}")
    tried = [f"- {f['title']}: {'worked' if f.get('ok') else 'did not work'}" for f in p.get("fixes_applied", [])]
    ai = diag.get("ai") or {}
    logs = "\n\n".join(f"**{s['name']}**\n```\n{s['text']}\n```" for s in diag.get("context", [])
                       if s["name"] in ("Backtrace (top frames)", "Recent log", "What was recorded", "Service state"))
    body = (f"## Summary\nObuntu Doctor recorded this problem {p.get('count', 1)} time(s) (first seen {time.strftime('%Y-%m-%d %H:%M', time.localtime(p.get('first_seen', 0)))}).\n"
            f"Component: `{org.get('component') or p.get('subject')}`{' (package `' + org['package'] + '`)' if org.get('package') else ''}\n\n"
            f"## Steps to reproduce\n{steps}\n\n## Expected\n{expected}\n\n## Actual\n" + "\n".join(f"- {a}" for a in actual if a) + "\n\n"
            f"## Versions\n{vtxt}\n\n"
            + (f"## What I tried\n" + "\n".join(tried) + "\n\n" if tried else "")
            + (f"## Local AI analysis (unverified)\n{ai['answer']}\n\n" if ai.get("answer") else "")
            + (f"## Logs (redacted)\n{logs}\n\n" if logs else "") + FOOTER + "\n")
    body = redact(body)
    return {"repo": REPO, "title": title, "body": body, "hash": text_hash(title + "\n" + body)}


def upstream_target(p: dict[str, Any], runner: Callable[[list[str]], str] = core._run) -> dict[str, str]:
    """Where a third-party problem is reported: Launchpad for Ubuntu/Debian packages, the app's homepage otherwise."""
    pkg = (p.get("origin") or {}).get("package") or ""
    exe = (p.get("evidence") or {}).get("executable", "")
    if pkg and re.fullmatch(r"[a-z0-9][a-z0-9.+-]*", pkg):
        raw = runner(["dpkg-query", "-W", "-f=${Source}\t${Homepage}\t${Maintainer}\n", pkg]).strip().split("\t")
        src = (raw[0].split(" ")[0] if raw and raw[0] else pkg) or pkg
        home, maint = (raw[1] if len(raw) > 1 else ""), (raw[2] if len(raw) > 2 else "")
        if re.search(r"ubuntu|debian", maint, re.I) or not home:
            return {"where": "Launchpad (Ubuntu)", "url": f"https://bugs.launchpad.net/ubuntu/+source/{src}/+filebug",
                    "how": f"Run `ubuntu-bug {pkg}` or open the link and paste this text."}
        return {"where": "the app's own project", "url": home, "how": "Look for an Issues / Bug tracker link there and paste this text."}
    if "/flatpak/" in exe or "/snap/" in exe or exe.endswith(".AppImage"):
        return {"where": "the app's own project", "url": "", "how": "Open the app's Help or About page for its bug tracker and paste this text."}
    return {"where": "the app's maker", "url": "", "how": "Check the app's website or Help menu for where to report bugs, then paste this text."}


def draft_upstream(p: dict[str, Any], runner: Callable[[list[str]], str] = core._run, diag: dict[str, Any] | None = None) -> dict[str, Any]:
    d = draft_issue(p, diag)
    d["repo"] = ""
    t = upstream_target(p, runner)
    d.update(target=t, body=d["body"].replace("Obuntu Doctor recorded this problem", "This problem was recorded on Ubuntu 26.04 (Obuntu)").replace(
        "Prepared by Obuntu Doctor", "Prepared locally"), )
    d["hash"] = text_hash(d["title"] + "\n" + d["body"])
    return d


def bundle(p: dict[str, Any], diag: dict[str, Any] | None = None, upstream: dict | None = None) -> str:
    """Everything a developer needs, as one redacted Markdown document."""
    diag = diag or p.get("diagnosis") or {}
    org = p.get("origin") or {}
    L = [f"# Obuntu Doctor report: {p.get('title')}", "",
         f"- id: `{p.get('id')}`  kind: {p.get('kind')}  status: {p.get('status')}",
         f"- seen {p.get('count', 1)}x, first {time.strftime('%Y-%m-%d %H:%M', time.localtime(p.get('first_seen', 0)))}, last {time.strftime('%Y-%m-%d %H:%M', time.localtime(p.get('last_seen', 0)))}"
         + (f", came back after a fix {p['regressed']}x" if p.get("regressed") else ""),
         f"- belongs to: {'Obuntu' if org.get('origin') == 'obuntu' else 'third party'}: `{org.get('component')}` path `{org.get('path')}` package `{org.get('package') or '-'}`",
         f"- source: {p.get('source')}", ""]
    for s in diag.get("context", []):
        L += [f"## {s['name']}", "```", s["text"], "```", ""]
    if diag.get("fixes"):
        L += ["## Known fixes proposed", ""] + [f"- **{f['title']}** ({f['rule']}): {f['why']}\n  `{fixes_text(f)}`" for f in diag["fixes"]] + [""]
    if p.get("fixes_applied"):
        L += ["## Fixes tried", ""] + [f"- {f['title']}: {'ok' if f.get('ok') else 'failed'} {f.get('verified', '')}" for f in p["fixes_applied"]] + [""]
    if (diag.get("ai") or {}).get("answer"):
        L += ["## Local AI analysis (unverified)", diag["ai"]["answer"], ""]
    if upstream:
        L += ["## Where to report", f"{upstream.get('where')}: {upstream.get('url') or '-'}", ""]
    L += ["_Redacted on the reporter's computer: names, addresses, tokens, Wi-Fi/VPN names and the home folder are hidden._", ""]
    return redact("\n".join(L))


def fixes_text(f: dict[str, Any]) -> str:
    from .fixes import describe
    return describe(f).replace("\n", "; ")


# ---------------------------------------------------------------------------- patch (draft PR)

def validate_patch(diff: str) -> tuple[bool, str, list[str]]:
    """A patch is acceptable only if it is small, text-only and stays inside overlay/ or tests/."""
    files, changed = [], 0
    for ln in diff.splitlines():
        if ln.startswith(("--- ", "+++ ")):
            path = ln[4:].split("\t")[0].strip()
            if path == "/dev/null":
                return False, "new or deleted files are not allowed in an automatic patch", []
            path = re.sub(r"^[ab]/", "", path)
            if ".." in path.split("/") or path.startswith("/") or not path.startswith(PATCH_ROOTS):
                return False, f"{path}: only files under overlay/ or tests/ may change", []
            if ln.startswith("+++ "):
                files.append(path)
        elif ln.startswith(("GIT binary patch", "old mode", "new mode", "rename ", "copy ", "deleted file", "new file")):
            return False, "binary, mode or rename changes are not allowed", []
        elif ln[:1] in "+-" and not ln.startswith(("+++", "---")):
            changed += 1
    if not files:
        return False, "no file changes found", []
    if len(set(files)) > MAX_PATCH_FILES or changed > MAX_PATCH_LINES:
        return False, f"too big for an automatic patch ({len(set(files))} files, {changed} lines)", []
    return True, "", sorted(set(files))


def patch_applies(diff: str, files: list[str], source_root: pathlib.Path | None = None) -> tuple[bool, str]:
    """git apply --check in a scratch folder holding the installed copies of those files at their repo paths."""
    tmp = pathlib.Path(tempfile.mkdtemp(prefix="doctor-patch-"))
    try:
        for f in files:
            src = (source_root or pathlib.Path("/")) / f.removeprefix("overlay/")
            if not src.is_file():
                return False, f"{f}: the installed file was not found"
            dst = tmp / f
            dst.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(src, dst)
        r = subprocess.run(["git", "apply", "--check", "-"], input=diff, cwd=tmp, capture_output=True, text=True, timeout=20)
        return r.returncode == 0, (r.stderr or "").strip()[-300:]
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


PATCH_PROMPT = ('You fix bugs in Obuntu (Ubuntu + Hyprland + Quickshell; scripts in Python/bash/QML). Below are a problem and the '
                'installed source of the file that most likely has the bug. Reply with ONLY JSON: {"confidence":"high|medium|low",'
                '"explanation":"one or two sentences","patch":"a unified diff, paths like a/overlay/usr/local/bin/NAME"}. '
                'Only give confidence "high" when you can see the exact bug and the patch is small (under 40 changed lines). '
                'Otherwise use "low" and an empty patch.')


def source_candidates(p: dict[str, Any]) -> list[str]:
    ev = p.get("evidence") or {}
    org = p.get("origin") or {}
    found = []
    for tok in re.split(r"\s+", f"{org.get('path','')} {ev.get('command line','')} {ev.get('executable','')} {ev.get('unit file','')}"):
        if tok and cl.obuntu_path(tok) and tok not in found and tok.startswith(("/usr/local/bin/", "/usr/local/lib/obuntu/", "/usr/share/obuntu/")):
            found.append(tok)
    for m in re.findall(r'File "(/usr/local/lib/obuntu/[^"]+|/usr/local/bin/obuntu-[^"]+)", line (\d+)', json.dumps(p.get("evidence") or {}).replace("\\n", "\n").replace('\\"', '"')):
        if m[0] not in found:
            found.append(m[0])
    return found[:2]


def ai_patch(p: dict[str, Any], *, route_ok: Callable[[], dict[str, Any]], infer: Callable[..., tuple[str, str]],
             allow_cloud: bool = False, root: pathlib.Path | None = None) -> dict[str, Any]:
    """Ask the AI for a small patch for an Obuntu problem. Returns {ok, patch, files, explanation} only when the
    AI is confident AND the patch is small, stays in overlay/ or tests/ and applies to the installed file."""
    if (p.get("origin") or {}).get("origin") != "obuntu":
        return {"ok": False, "error": "Only problems in Obuntu's own code get a patch."}
    route = route_ok()
    if not route.get("ok"):
        return {"ok": False, "error": route.get("note", "No AI is ready.")}
    if not route.get("local") and not allow_cloud:
        return {"ok": False, "needs_consent": True, "error": route.get("note", ""), "route": route}
    srcs = source_candidates(p)
    base = root or pathlib.Path("/")
    texts = []
    for s in srcs[:1]:
        try:
            texts.append(f"FILE {'overlay' + s}:\n" + cap((base / s.lstrip('/')).read_text(errors="replace"), 400, 7000))
        except OSError:
            pass
    if not texts:
        return {"ok": False, "error": "The Obuntu file for this problem was not found, so no patch can be checked."}
    diag = p.get("diagnosis") or {}
    prompt = redact(cx.render({"sections": diag.get("context", [])}) + "\n\n" + "\n\n".join(texts))
    ans, _backend = infer(prompt, PATCH_PROMPT, role="default", provider=route["provider"], model=route["model"])
    try:
        data = json.loads(re.search(r"\{[\s\S]*\}", ans or "").group(0))
    except Exception:
        return {"ok": False, "error": "The AI's answer could not be read as a patch."}
    if str(data.get("confidence")) != "high" or not str(data.get("patch") or "").strip():
        return {"ok": False, "error": "The AI is not confident enough in a small patch; the issue draft alone is better."}
    diff = str(data["patch"]).rstrip("\n") + "\n"
    ok, why, files = validate_patch(diff)
    if not ok:
        return {"ok": False, "error": why}
    ok, why = patch_applies(diff, files, base)
    if not ok:
        return {"ok": False, "error": "The patch does not apply to the installed file: " + why}
    return {"ok": True, "patch": diff, "files": files, "explanation": redact(str(data.get("explanation") or ""))[:400]}


def draft_pr(p: dict[str, Any], patch: dict[str, Any], issue: dict[str, Any]) -> dict[str, Any]:
    title = redact(f"Fix {((p.get('origin') or {}).get('component') or p.get('subject'))}: {p.get('title')}")[:90]
    body = redact(f"{patch.get('explanation','')}\n\nFound by Obuntu Doctor. Files: {', '.join(patch['files'])}\n\n"
                  f"Details are in the linked issue draft below.\n\n---\n\n{issue['body']}")
    return {"repo": REPO, "title": title, "body": body, "patch": patch["patch"], "files": patch["files"],
            "branch": f"doctor/{p['id']}", "hash": text_hash(title + "\n" + body + "\n" + patch["patch"])}


# ---------------------------------------------------------------------------- sending (owner-approved only)

def _gh(argv: list[str], cwd: str | None = None, timeout: int = 90) -> tuple[int, str]:
    env = dict(os.environ, GIT_TERMINAL_PROMPT="0", GH_PROMPT_DISABLED="1")
    try:
        r = subprocess.run(argv, cwd=cwd, capture_output=True, text=True, timeout=timeout, env=env)
        return r.returncode, (r.stdout + r.stderr).strip()
    except FileNotFoundError:
        return 127, f"{argv[0]}: not found"
    except subprocess.TimeoutExpired:
        return 124, "timed out"


def submit_issue(title: str, body: str, *, approved: bool, shown_hash: str, run: Callable[..., tuple[int, str]] = _gh) -> dict[str, Any]:
    """Create the GitHub issue. `title`/`body` are EXACTLY the text the owner saw and approved (shown_hash must match)."""
    ok, why = reporting_allowed()
    if not ok:
        return {"ok": False, "error": why}
    if not approved or shown_hash != text_hash(title + "\n" + body):
        return {"ok": False, "error": "The owner has not approved exactly this text."}
    code, out = run(["gh", "auth", "status"])
    if code != 0:
        return {"ok": False, "error": "GitHub is not signed in. Sign in with `gh auth login`, or copy the report and file it by hand."}
    tmp = tempfile.NamedTemporaryFile("w", suffix=".md", delete=False)
    try:
        tmp.write(body)
        tmp.close()
        code, out = run(["gh", "issue", "create", "-R", REPO, "--title", title, "--body-file", tmp.name])
    finally:
        os.unlink(tmp.name)
    m = re.search(r"https://\S+", out)
    return {"ok": code == 0 and bool(m), "url": m.group(0) if m else "", "error": "" if code == 0 else out[-300:]}


def submit_pr(draft: dict[str, Any], *, approved: bool, shown_hash: str, run: Callable[..., tuple[int, str]] = _gh) -> dict[str, Any]:
    """Fork, branch, commit the approved patch, push to the owner's fork and open a DRAFT pull request."""
    ok, why = reporting_allowed()
    if not ok:
        return {"ok": False, "error": why}
    if not approved or shown_hash != draft.get("hash"):
        return {"ok": False, "error": "The owner has not approved exactly this pull request."}
    ok, why, files = validate_patch(draft["patch"])
    if not ok:
        return {"ok": False, "error": why}
    if run(["gh", "auth", "status"])[0] != 0:
        return {"ok": False, "error": "GitHub is not signed in."}
    work = tempfile.mkdtemp(prefix="doctor-pr-")
    try:
        code, login = run(["gh", "api", "user", "-q", ".login"])
        login = login.strip().splitlines()[-1] if login.strip() else ""
        if code != 0 or not re.fullmatch(r"[A-Za-z0-9-]{1,39}", login):
            return {"ok": False, "error": "Could not find your GitHub account."}
        run(["gh", "repo", "fork", REPO, "--clone=false"])
        repo = os.path.join(work, "repo")
        steps = [["git", "clone", "--depth", "1", f"https://github.com/{REPO}.git", repo]]
        for argv in steps:
            code, out = run(argv)
            if code != 0:
                return {"ok": False, "error": "Could not download the Obuntu source: " + out[-200:]}
        pf = os.path.join(work, "fix.patch")
        pathlib.Path(pf).write_text(draft["patch"])
        for argv in (["git", "checkout", "-b", draft["branch"]], ["git", "apply", pf],
                     ["git", "add", "--"] + files,
                     ["git", "commit", "-q", "-m", draft["title"]],
                     ["git", "remote", "add", "fork", f"https://github.com/{login}/{REPO.split('/')[1]}.git"],
                     ["git", "push", "-q", "fork", draft["branch"]]):
            code, out = run(argv, cwd=repo)
            if code != 0:
                return {"ok": False, "error": f"{argv[1]} failed: {out[-200:]}"}
        bf = os.path.join(work, "body.md")
        pathlib.Path(bf).write_text(draft["body"])
        code, out = run(["gh", "pr", "create", "-R", REPO, "--draft", "--head", f"{login}:{draft['branch']}",
                         "--title", draft["title"], "--body-file", bf])
        m = re.search(r"https://\S+", out)
        return {"ok": code == 0 and bool(m), "url": m.group(0) if m else "", "error": "" if code == 0 else out[-300:]}
    finally:
        shutil.rmtree(work, ignore_errors=True)
