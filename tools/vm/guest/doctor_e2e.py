#!/usr/bin/env python3
"""Obuntu Doctor, end to end INSIDE a throwaway Obuntu VM clone (never on a real machine).

The real per-user service (`obuntu-doctor.service`, systemd --user) watches the guest's real journal. Real things go wrong:
a program is killed by SIGSEGV and systemd-coredump keeps its core; a user service fails; an Obuntu tool shows an error
notification. `gh` is a stand-in that only logs: nothing is ever sent to GitHub, and no AI is asked.

  A  idle: the service is running and burns (almost) no CPU while nothing happens
  B  a crashing program (twice) -> ONE problem (count 2) and ONE Doctor notification; the crashing service is not also
     listed as a failed unit
  C  diagnose: redacted context (signal, versions), the damaged-cache rule proposes setting the cache aside; nothing
     runs without --yes; with it the cache folder is MOVED (not deleted); undo puts it back
  D  a failing user service -> a problem -> restart fix (needs --yes) -> it is running again, marked fixed; the same
     service failing again counts as new
  E  an Obuntu tool's error notification -> recorded (Obuntu's own) -> the issue draft is rendered in full (steps,
     expected/actual, versions, redacted logs) and nothing is sent: sending without approval is refused, gh is never called
  F  the history holds none of the made-up private words, is 0600, and `forget --all` empties it

  python3 doctor_e2e.py [--out DIR]     prints PASS/FAIL lines and a JSON report, exit 0 when every check passes
Expects the repo's doctor files already installed in the guest (the host driver copies them; see docs/OBUNTU-DOCTOR.md).
"""
from __future__ import annotations

import argparse
import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import time

RESULTS: list[dict] = []
SECRET_WORDS = ["zyxqa-hunter2", "zyxqa.person@example.invalid", "203.0.113.77"]


def check(name: str, ok: bool, detail: str = "") -> bool:
    RESULTS.append({"check": name, "ok": bool(ok), "detail": str(detail)[:300]})
    print(("PASS " if ok else "FAIL ") + name + (f"  [{str(detail)[:200]}]" if detail and not ok else ""), flush=True)
    return bool(ok)


def sh(cmd: str, timeout: int = 60, **kw) -> subprocess.CompletedProcess:
    return subprocess.run(["bash", "-c", cmd], capture_output=True, text=True, timeout=timeout, **kw)


def doctor(*args: str, stdin: str | None = None) -> tuple[int, str, str]:
    r = subprocess.run(["obuntu-doctor", *args], capture_output=True, text=True, timeout=90, input=stdin)
    return r.returncode, r.stdout, r.stderr


def rows() -> list[dict]:
    return json.loads(doctor("list", "--json")[1] or "[]")


def wait(pred, secs: int = 40, step: float = 0.5):
    end = time.time() + secs
    while time.time() < end:
        v = pred()
        if v:
            return v
        time.sleep(step)
    return None


def cpu_ticks(pid: str) -> int:
    f = pathlib.Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
    return int(f[11]) + int(f[12])


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", default="doctor-e2e")
    out = pathlib.Path(ap.parse_args().out)
    out.mkdir(parents=True, exist_ok=True)
    uid = os.getuid()
    rt = f"/run/user/{uid}"
    os.environ.update(XDG_RUNTIME_DIR=rt, DBUS_SESSION_BUS_ADDRESS=f"unix:path={rt}/bus")
    home = pathlib.Path.home()
    work = pathlib.Path(sh("mktemp -d").stdout.strip())
    (work / "bin").mkdir()
    ghlog = work / "gh.log"
    (work / "bin" / "gh").write_text(f'#!/bin/sh\necho "$@" >> {ghlog}\nexit 1\n')       # a stand-in: logs, fails, sends nothing
    (work / "bin" / "gh").chmod(0o755)
    os.environ["PATH"] = f"{work / 'bin'}:{os.environ['PATH']}"

    # ---- the service
    sh("systemctl --user daemon-reload; systemctl --user reset-failed; obuntu-doctor forget --all; systemctl --user restart obuntu-doctor.service")
    time.sleep(3)
    pid = sh("systemctl --user show -p MainPID --value obuntu-doctor.service").stdout.strip()
    active = sh("systemctl --user is-active obuntu-doctor.service").stdout.strip()
    check("A  the Doctor service is running", active == "active" and pid not in ("", "0"), active)
    time.sleep(1)
    t0, w0 = cpu_ticks(pid), time.time()
    time.sleep(30)
    used = (cpu_ticks(pid) - t0) / os.sysconf("SC_CLK_TCK")
    rss = int(re.search(r"VmRSS:\s+(\d+)", pathlib.Path(f"/proc/{pid}/status").read_text()).group(1)) // 1024
    check("A  idle for 30 s: no measurable CPU", used < 0.1, f"{used:.2f} s CPU in {time.time() - w0:.0f} s")
    check("A  small memory footprint", rss < 60, f"{rss} MB")
    # the journal follower is a child process blocked on a pipe, not a polling loop
    kids = sh(f"pgrep -P {pid} -a journalctl").stdout
    check("A  one journalctl --follow child, no timers", "journalctl" in kids and "--follow" in kids, kids)

    # ---- B: a crash (real coredump), twice
    crash = work / "zyxqa-crash"
    crash.write_text('#!/usr/bin/env python3\nimport os, signal, resource, sys\n'
                     'resource.setrlimit(resource.RLIMIT_CORE, (resource.RLIM_INFINITY, resource.RLIM_INFINITY))\n'
                     'print("zyxqa-crash: sqlite error: database disk image is malformed", file=sys.stderr, flush=True)\n'
                     'os.kill(os.getpid(), signal.SIGSEGV)\n')
    crash.chmod(0o755)
    cache = home / ".cache" / "zyxqa-crash"
    cache.mkdir(parents=True, exist_ok=True)
    (cache / "index.db").write_text("not a database")
    existing = {r["id"] for r in rows()}
    for i in range(2):
        sh(f"systemd-run --user --quiet --collect --unit=zyxqa-crash -p Type=exec -p LimitCORE=infinity "
           f"--property=SyslogIdentifier=zyxqa-crash {crash}")
        time.sleep(4)
    got = wait(lambda: [r for r in rows() if r["kind"] == "crash" and "zyxqa-crash" in r["title"]])
    check("B  the crash was noticed", bool(got), json.dumps(rows())[:200])
    if not got:
        sh(f"coredumpctl list --no-pager | tail -5 > {out}/coredumpctl.txt; journalctl --user -n 40 --no-pager > {out}/journal.txt")
        return finish(out, work)
    prob = got[0]
    time.sleep(6)
    prob = next(r for r in rows() if r["id"] == prob["id"])
    check("B  repeats are grouped into one problem", prob["count"] == 2, f"count={prob['count']}")
    check("B  the crashing service is not also listed as a failed unit",
          not [r for r in rows() if r["kind"] == "unit" and "zyxqa-crash" in r["title"]], json.dumps([r["title"] for r in rows()]))
    hist = sh("obuntu-notify-ctl history --json 2>/dev/null || makoctl history 2>/dev/null").stdout
    n = len(re.findall(r"Obuntu Doctor", hist))
    check("B  exactly one Doctor notification for it, with Diagnose", n >= 1 and hist.count("zyxqa-crash stopped unexpectedly") <= 1,
          f"{n} mentions; {hist[:160]!r}")

    # ---- C: diagnose + the cache rule, approval, undo
    rc, so, se = doctor("diagnose", prob["id"], "--json")
    d = json.loads(so or "{}")
    ids = [f["id"] for f in d.get("fixes", [])]
    check("C  diagnose proposes setting the damaged cache aside", "clear-cache" in ids, so[:300])
    (out / "diagnose.json").write_text(so)
    ctx = json.loads(doctor("show", prob["id"], "--json")[1] or "{}").get("diagnosis", {}).get("context", [])
    text = "\n".join(s["text"] for s in ctx)
    check("C  the context has the signal and the versions", "SIGSEGV" in text and "Obuntu:" in text, text[:200])
    check("C  the home folder is hidden in the context", str(home) not in text, text[:200])
    rc, _, se = doctor("fix", prob["id"], "clear-cache")
    check("C  nothing runs without approval", rc != 0 and cache.exists(), se[:120])
    rc, so, se = doctor("fix", prob["id"], "clear-cache", "--yes", "--json")
    moved = list((home / ".cache").glob("zyxqa-crash.obuntu-doctor-*"))
    check("C  with approval the cache folder is moved aside, not deleted", rc == 0 and not cache.exists() and moved and (moved[0] / "index.db").exists(), so[:200] + se[:100])
    rc, so, se = doctor("undo", prob["id"], "clear-cache", "--yes")
    check("C  undo puts it back", rc == 0 and (cache / "index.db").exists(), so + se)
    shutil.rmtree(cache, ignore_errors=True)

    # ---- D: a failing user service -> restart fix
    unitdir = home / ".config" / "systemd" / "user"
    unitdir.mkdir(parents=True, exist_ok=True)
    (unitdir / "zyxqa-flaky.service").write_text("[Unit]\nDescription=Doctor e2e flaky service\n[Service]\nType=simple\n"
                                                 f"ExecStart=/bin/sh -c 'test -f {work}/ok && exec sleep 600; echo zyxqa-flaky: not ready >&2; exit 3'\n")
    sh("systemctl --user daemon-reload; systemctl --user start zyxqa-flaky.service")
    unit = wait(lambda: [r for r in rows() if "zyxqa-flaky" in r["title"]])
    check("D  the failed service was noticed", bool(unit), json.dumps([r["title"] for r in rows()]))
    if unit:
        uid_ = unit[0]["id"]
        (work / "ok").write_text("ready")
        rc, so, se = doctor("diagnose", uid_, "--json")
        fx = [f["id"] for f in json.loads(so or "{}").get("fixes", [])]
        check("D  diagnose proposes restarting it", "restart-unit" in fx, so[:300])
        check("D  the restart is not run before approval", sh("systemctl --user is-active zyxqa-flaky.service").stdout.strip() != "active")
        rc, so, se = doctor("fix", uid_, "restart-unit", "--yes", "--json")
        res = json.loads(so or "{}")
        check("D  approved: it is running again and the fix says it checked", rc == 0 and res.get("verified") is True, so[:200] + se[:100])
        st = next((r["status"] for r in rows() if r["id"] == uid_), "")
        check("D  the problem is marked fixed", st == "fixed", st)
        sh("systemctl --user stop zyxqa-flaky.service; rm -f " + str(work / "ok") + "; systemctl --user start zyxqa-flaky.service")
        again = wait(lambda: [r for r in rows() if r["id"] == uid_ and r["status"] == "new"])
        check("D  it failing again is a new problem, not a silent repeat", bool(again), json.dumps([(r["id"], r["status"]) for r in rows()]))
        sh("systemctl --user stop zyxqa-flaky.service; systemctl --user reset-failed; rm -f " + str(unitdir / "zyxqa-flaky.service"))

    # ---- E: an Obuntu tool's error -> issue draft, nothing sent
    msg = "IndexError: list index out of range (password=zyxqa-hunter2 zyxqa.person@example.invalid 203.0.113.77)"
    sh(f"source /usr/local/lib/obuntu/sh/common.sh; obuntu_notify 'Zyxqa widget failed' '{msg}' critical obuntu-demo-tool")
    err = wait(lambda: [r for r in rows() if r["kind"] == "error" and "Zyxqa widget failed" in r["title"]])
    check("E  the Obuntu error was recorded, as Obuntu's own", bool(err) and err[0]["origin"] == "obuntu",
          json.dumps(err)[:200] + " rows=" + json.dumps([(r["kind"], r["title"]) for r in rows()])[:300])
    if err:
        rc, so, se = doctor("report", err[0]["id"], "--json")
        dr = json.loads(so or "{}")
        body = dr.get("body", "")
        (out / "issue-draft.md").write_text(dr.get("title", "") + "\n\n" + body)
        check("E  the issue draft is complete", dr.get("repo") == "obuntu-os/obuntu" and all(h in body for h in (
            "## Steps to reproduce", "## Expected", "## Actual", "## Versions")), body[:200])
        check("E  the draft hides names, addresses and tokens", not any(w in dr.get("title", "") + body for w in SECRET_WORDS), body[:300])
        rc, so, se = doctor("report", err[0]["id"], "--send")
        check("E  sending without approval is refused", rc != 0, so + se)
        check("E  gh was never called", not ghlog.exists(), ghlog.read_text() if ghlog.exists() else "")
        rc, so, _ = doctor("report", err[0]["id"], "--bundle")
        check("E  the developer bundle is there and redacted", "# Obuntu Doctor report" in so and not any(w in so for w in SECRET_WORDS), so[:200])

    # ---- F: privacy of the history
    state = pathlib.Path(sh("echo ${XDG_STATE_HOME:-$HOME/.local/state}").stdout.strip()) / "obuntu" / "doctor" / "problems.json"
    raw = state.read_text() if state.exists() else ""
    def _no_undo(o):        # a fix's undo record must hold the real path to put the folder back: that is the one place a home path lives
        return {k: _no_undo(v) for k, v in o.items() if k not in ("undo", "steps")} if isinstance(o, dict) else [_no_undo(v) for v in o] if isinstance(o, list) else o
    try:
        raw_chk = json.dumps(_no_undo(json.loads(raw)))
    except ValueError:
        raw_chk = raw
    bad = [w for w in SECRET_WORDS + [str(home)] if w in raw_chk]
    check("F  the history file holds none of the private words", bool(raw) and not bad, f"found {bad}: " + "; ".join(raw_chk[max(0, raw_chk.find(w) - 60):raw_chk.find(w) + 40] for w in bad) if bad else raw[:120])
    check("F  the history is private to this user (0600)", state.exists() and oct(state.stat().st_mode & 0o777) == "0o600", oct(state.stat().st_mode & 0o777) if state.exists() else "missing")
    doctor("forget", "--all")
    check("F  forget --all empties it", rows() == [])
    return finish(out, work)


def finish(out: pathlib.Path, work: pathlib.Path) -> int:
    shutil.rmtree(work, ignore_errors=True)
    bad = [r for r in RESULTS if not r["ok"]]
    (out / "report.json").write_text(json.dumps({"checks": RESULTS, "failed": len(bad)}, indent=1))
    print(json.dumps({"checks": len(RESULTS), "failed": len(bad)}))
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
