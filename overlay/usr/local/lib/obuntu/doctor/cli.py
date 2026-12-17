"""obuntu-doctor command line (also what the Problems panel runs)."""
from __future__ import annotations

import argparse
import json
import os
import pathlib
import subprocess
import sys
import time
from typing import Any

from . import core, daemon, diagnose as dg, fixes, report
from . import context as cx
from .store import Store, load_config, save_config

runner = core._run     # replaced by the tests

USAGE = """obuntu-doctor: notices problems, explains them, and offers safe fixes. Nothing changes without your approval.
  list [--json]                       problems seen so far (newest first)
  show ID [--json|--markdown]         one problem with its context
  diagnose ID [--ai] [--allow-cloud]  collect context, run the known-fix rules; --ai adds a local AI explanation
  fix ID [FIXID] [--yes]              show the proposed fixes; run one after you approve it
  undo ID FIXID                       put a fix back (when it can be undone)
  report ID [--upstream|--pr|--bundle|--send ...]   draft a report (shown in full; nothing is sent without your OK)
  forget ID | --all                   delete from the history
  record --source notification|task ...   add a problem by hand (Obuntu's own tools do this)
  open [ID]                           show the Problems panel
  status | pause | resume             the service
  daemon                              the watcher (a user service, started at login)"""


def out(obj: Any, as_json: bool, text: str = "") -> None:
    print(json.dumps(obj) if as_json else (text or json.dumps(obj, indent=1)))


def public(p: dict[str, Any]) -> dict[str, Any]:
    """The list row (the panel): no evidence or context blobs."""
    d = p.get("diagnosis") or {}
    return {k: p.get(k) for k in ("id", "title", "kind", "subject", "status", "count", "first_seen", "last_seen", "source", "regressed")} | {
        "origin": (p.get("origin") or {}).get("origin"), "component": (p.get("origin") or {}).get("component"),
        "diagnosed": bool(d), "fixes": len(d.get("fixes", [])), "applied": len(p.get("fixes_applied", [])),
        "reports": p.get("reports", [])}


def need(store: Store, pid: str) -> dict[str, Any]:
    p = store.get(pid or "")
    if not p:
        print(f"obuntu-doctor: no problem '{pid}' (see: obuntu-doctor list)", file=sys.stderr)
        raise SystemExit(1)
    return p


def confirm(question: str) -> bool:
    return sys.stdin.isatty() and input(question + " [y/N] ").strip().lower() == "y"


def cmd_list(store, a):
    rows = [public(p) for p in store.all()]
    if a.json:
        print(json.dumps(rows))
        return 0
    if not rows:
        print("No problems recorded.")
    for r in rows:
        print(f"{r['id']}  {r['status']:<9} x{r['count']:<3} {r['origin'] or '?':<11} {r['title']}")
    return 0


def cmd_show(store, a):
    p = need(store, a.id)
    if a.markdown:
        print(report.bundle(p))
    else:
        out(p, True if a.json else False)
    return 0


def cmd_diagnose(store, a):
    p = need(store, a.id)
    diag = dg.diagnose(p, store, runner)
    p = store.get(p["id"])
    res: dict[str, Any] = {"id": p["id"], "fixes": [{k: f[k] for k in ("id", "title", "why", "root", "reversible", "risk")} | {"command": fixes.describe(f)} for f in diag["fixes"]],
                           "advice": diag["advice"], "origin": (p.get("origin") or {}).get("origin")}
    if a.ai or a.preview:
        pv = dg.ai_preview(p, diag["context"])
        res["ai_preview"] = pv
        if a.ai:
            r = dg.ai_explain(p, store, allow_cloud=a.allow_cloud, text=a.text)
            res["ai"] = r
    if a.json:
        print(json.dumps(res))
        return 0
    print(p["title"])
    for s in diag["context"][:1]:
        print(s["text"])
    for adv in diag["advice"]:
        print("•", adv)
    if not diag["fixes"]:
        print("\nNo known fix matches. Try: obuntu-doctor diagnose", p["id"], "--ai   or   obuntu-doctor report", p["id"])
    for f in res["fixes"]:
        print(f"\nFix {f['id']}: {f['title']}\n  {f['why']}\n  runs: {f['command']}" + ("" if not f["reversible"] else "\n  can be undone"))
    if a.ai:
        r = res.get("ai", {})
        print("\nAI:", r.get("answer") or r.get("error"))
    return 0


def cmd_fix(store, a):
    p = need(store, a.id)
    dg.diagnose(p, store, runner) if not p.get("diagnosis") else None
    p = store.get(p["id"])
    diag = p["diagnosis"]
    if not a.fixid:
        rows = [{k: f[k] for k in ("id", "title", "why", "root", "reversible", "risk")} | {"command": fixes.describe(f)} for f in diag["fixes"]]
        out(rows, a.json, "\n".join(f"{r['id']}: {r['title']}\n   runs: {r['command']}" for r in rows) or "No fixes proposed.")
        return 0
    # regenerate from the rules (never run stored commands) and refuse if it changed since it was shown
    ctx = cx.build_context(p, runner)
    now = diag.get("ts")
    fresh = {f["id"]: f for f in fixes.propose(p, ctx, runner, now=now)}
    shown = next((f for f in diag["fixes"] if f["id"] == a.fixid), None)
    f = fresh.get(a.fixid)
    if not f or not shown or shown["steps"] != f["steps"]:
        print("That fix is no longer offered, or changed since it was shown. Run diagnose again.", file=sys.stderr)
        return 1
    approved = a.yes or confirm(f"Run this?\n{fixes.describe(f)}\n")
    if not approved:
        print("Not approved: nothing was changed.")
        return 1
    res = fixes.apply(f, approved=True)
    ok = res["ok"]
    verified = None
    if ok:
        time.sleep(float(os.environ.get("OBUNTU_DOCTOR_VERIFY_WAIT", "2")))
        verified = fixes.verify(f, ctx, runner)
    item = {"fix": f["id"], "title": f["title"], "ts": int(time.time()), "ok": ok and verified is not False,
            "verified": {True: "(verified: running again)", False: "(still not running)", None: ""}[verified],
            "undo": f.get("undo")}
    store.append(p["id"], "fixes_applied", item)
    if item["ok"]:
        store.update(p["id"], status="fixed")
    out({"ok": item["ok"], "ran": ok, "verified": verified, "output": res["output"], "can_undo": bool(f.get("undo"))}, a.json,
        ("Done. " if item["ok"] else "It did not work. ") + res["output"])
    return 0 if item["ok"] else 1


def cmd_undo(store, a):
    p = need(store, a.id)
    item = next((x for x in reversed(p.get("fixes_applied", [])) if x.get("fix") == a.fixid and x.get("undo")), None)
    steps = fixes.undo_steps(item.get("undo") if item else None)
    if not steps:
        print("Nothing to undo for that fix.", file=sys.stderr)
        return 1
    if not (a.yes or confirm("Undo: " + "; ".join(" ".join(s) for s in steps))):
        return 1
    for s in steps:
        code, text = fixes._exec(s)
        if code != 0:
            print("Undo failed: " + text, file=sys.stderr)
            return 1
    item["undone"] = int(time.time())
    store.update(p["id"], fixes_applied=p["fixes_applied"], status="diagnosed")
    print("Undone.")
    return 0


def cmd_report(store, a):
    p = need(store, a.id)
    if not p.get("diagnosis"):
        dg.diagnose(p, store, runner)
    p = store.get(p["id"])
    diag = p["diagnosis"]
    obuntu = (p.get("origin") or {}).get("origin") == "obuntu"
    allowed, why = report.reporting_allowed()
    if a.bundle:
        text = report.bundle(p, diag, report.upstream_target(p, runner) if not obuntu else None)
        if a.out:
            path = pathlib.Path(a.out)
            fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
            with os.fdopen(fd, "w") as f:
                f.write(text)
            print(str(path))
        else:
            print(text)
        return 0
    if a.send or a.send_pr:
        if not allowed:
            print(why, file=sys.stderr)
            return 1
        if not obuntu:
            print("Only problems in Obuntu's own code are reported to the Obuntu project. Use --upstream for the text to file with the app's maker.", file=sys.stderr)
            return 1
        data = json.loads(sys.stdin.read()) if a.stdin else None      # the text the owner saw / edited
        if a.send_pr:
            draft = json.loads(store.load_draft(p["id"], "pr.json") or "null")
            if not draft:
                print("No pull request draft: run report ID --pr first.", file=sys.stderr)
                return 1
            res = report.submit_pr(draft, approved=a.yes, shown_hash=a.hash or "")
        else:
            title, body = (data["title"], data["body"]) if data else (None, None)
            if title is None:
                d = report.draft_issue(p, diag)
                title, body = d["title"], d["body"]
                if not a.yes and confirm(f"Send this issue to {report.REPO}?\n\n{title}\n\n{body}"):
                    a.yes, a.hash = True, d["hash"]
            res = report.submit_issue(title, body, approved=a.yes, shown_hash=a.hash or report.text_hash(title + "\n" + body))
        if res.get("ok"):
            store.append(p["id"], "reports", {"kind": "pr" if a.send_pr else "issue", "url": res["url"], "ts": int(time.time())})
            store.update(p["id"], status="reported")
        out(res, a.json, res.get("url") or res.get("error", ""))
        return 0 if res.get("ok") else 1
    if not obuntu or a.upstream:
        d = report.draft_upstream(p, runner, diag=diag)
        store.save_draft(p["id"], "upstream.md", d["body"])
        out({**d, "origin": "third-party" if not obuntu else "obuntu"}, a.json,
            f"File this with {d['target']['where']}: {d['target']['url'] or '(no known address)'}\n{d['target']['how']}\n\n# {d['title']}\n\n{d['body']}")
        return 0
    d = report.draft_issue(p, diag)
    store.save_draft(p["id"], "issue.md", d["title"] + "\n\n" + d["body"])
    res: dict[str, Any] = {**d, "allowed": allowed, "why": why, "origin": "obuntu"}
    if a.pr and allowed:
        from ai import explain as ex
        from ai import providers as ap
        cfg = ap.load_policy()
        infer = lambda pr, sy, **kw: ap.chat_complete([{"role": "user", "content": pr}], system_prompt=sy, cfg=cfg, task="doctor", **kw)
        pat = report.ai_patch(p, route_ok=lambda: ex.route_note(cfg), infer=infer, allow_cloud=a.allow_cloud)
        res["patch"] = pat
        if pat.get("ok"):
            pr = report.draft_pr(p, pat, d)
            store.save_draft(p["id"], "pr.json", json.dumps(pr))
            res["pr"] = pr
    if a.json:
        print(json.dumps(res))
    else:
        print(f"{'(Reporting is switched off: ' + why + ')' if not allowed else 'Draft issue for ' + d['repo'] + ' (nothing is sent until you approve it)'}\n\n# {d['title']}\n\n{d['body']}")
        if res.get("pr"):
            print("\n--- Draft pull request (always a draft) ---\n" + res["pr"]["title"] + "\n\n" + res["pr"]["patch"])
        elif a.pr:
            print("\nNo pull request:", res["patch"].get("error"))
    return 0


def cmd_forget(store, a):
    if not a.all and not a.id:
        print("obuntu-doctor forget ID | --all", file=sys.stderr)
        return 2
    n = store.forget(None if a.all else need(store, a.id)["id"])
    print(f"Forgot {n} problem(s).")
    return 0


def cmd_record(store, a):
    if a.source == "task":
        ev = core.event_from_task(a.title, a.log or "", a.code)
    else:
        ev = core.event_from_notification(a.title, a.body or "", a.component or "")
    p = core.ingest(ev, store, core.Notifier(store))
    print(p["id"] if p else "")
    return 0


def cmd_open(store, a):
    for cfg in (os.path.expanduser("~/.config/quickshell/obuntu/shell.qml"), "/usr/share/obuntu/quickshell/shell.qml"):
        if os.path.isfile(cfg):
            if a.id:
                try:
                    pathlib.Path(os.environ.get("XDG_RUNTIME_DIR", "/tmp"), "obuntu").mkdir(parents=True, exist_ok=True)
                    pathlib.Path(os.environ["XDG_RUNTIME_DIR"], "obuntu", "doctor-focus").write_text(a.id)
                except (OSError, KeyError):
                    pass
            return subprocess.run(["qs", "-p", cfg, "ipc", "call", "panel", "open", "problems"], capture_output=True).returncode
    print("The Problems panel is not available here. Use: obuntu-doctor list", file=sys.stderr)
    return 1


def cmd_focus(store, a):
    """The problem the notification's Diagnose click asked for (printed once, then forgotten)."""
    f = pathlib.Path(os.environ.get("XDG_RUNTIME_DIR", "/tmp"), "obuntu", "doctor-focus")
    try:
        pid = f.read_text().strip()
        f.unlink()
    except OSError:
        return 0
    print(pid)
    return 0


def cmd_status(store, a):
    allowed, why = report.reporting_allowed()
    cfg = load_config()
    rows = store.all()
    res = {"enabled": cfg["enabled"], "notify": cfg["notify"], "problems": len(rows), "open": sum(r["status"] in ("new", "diagnosed") for r in rows),
           "reporting_allowed": allowed, "reporting_note": why}
    out(res, a.json, "Obuntu Doctor is " + ("on" if cfg["enabled"] else "paused") + f": {res['open']} open of {res['problems']} problems.")
    return 0


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(prog="obuntu-doctor", usage=USAGE, add_help=False)
    ap.add_argument("-h", "--help", action="store_true")
    sub = ap.add_subparsers(dest="cmd")
    def sp(name, *args, flags=()):
        s = sub.add_parser(name, add_help=False)
        for x in args:
            s.add_argument(x, nargs="?")
        for fl in flags:
            s.add_argument(fl, action="store_true")
        return s
    sp("list", flags=("--json",))
    s = sp("show", "id", flags=("--json", "--markdown"))
    s = sp("diagnose", "id", flags=("--ai", "--allow-cloud", "--preview", "--json")); s.add_argument("--text")
    s = sp("fix", "id", "fixid", flags=("--yes", "--json"))
    s = sp("undo", "id", "fixid", flags=("--yes",))
    s = sp("report", "id", flags=("--upstream", "--pr", "--bundle", "--send", "--send-pr", "--yes", "--stdin", "--json", "--allow-cloud"))
    s.add_argument("--out"); s.add_argument("--hash")
    s = sp("forget", "id", flags=("--all",))
    s = sp("record", flags=()); s.add_argument("--source", default="notification", choices=["notification", "task"])
    for o in ("--title", "--body", "--component", "--log"):
        s.add_argument(o)
    s.add_argument("--code", type=int)
    sp("open", "id")
    sp("focus")
    sp("status", flags=("--json",))
    sp("pause"); sp("resume"); sp("daemon")
    a = ap.parse_args(argv)
    if a.help or not a.cmd:
        print(USAGE)
        return 0 if a.help else 2
    store = Store()
    if a.cmd in ("pause", "resume"):
        cfg = load_config()
        cfg["enabled"] = a.cmd == "resume"
        save_config(cfg)
        print("Obuntu Doctor " + ("is watching again." if cfg["enabled"] else "is paused: nothing new is recorded."))
        return 0
    if a.cmd == "daemon":
        return daemon.serve(store)
    return {"list": cmd_list, "show": cmd_show, "diagnose": cmd_diagnose, "fix": cmd_fix, "undo": cmd_undo, "report": cmd_report,
            "forget": cmd_forget, "record": cmd_record, "open": cmd_open, "focus": cmd_focus, "status": cmd_status}[a.cmd](store, a)
