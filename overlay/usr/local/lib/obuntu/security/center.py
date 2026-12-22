#!/usr/bin/env python3
"""obuntu-security center: everything the Security Center shows, in plain words.

One report built from the checks Obuntu already runs (obuntu-diag), malware protection, Trivy and the background update
timer. Every finding says what it means, whether Obuntu is already handling it in the background, and, when there is a
fix, exactly what the fix changes (sentences for people, the commands for those who want them). Nothing here changes
the computer: fixes run through `obuntu-security fix-all` (or one fix with `--only ID`) after the person approves.

  obuntu-security center [--json] [--cached]   the report (read-only); --cached uses the last background check (instant)
  obuntu-security center open [AREA]       open the Security Center window on an area (overview, updates, malware, ...)
  obuntu-security center notify            (root, after the background update check) notify only when something needs you
"""
from __future__ import annotations

import datetime
import json
import os
import pathlib
import subprocess
import sys
import time
from typing import Any, Callable

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent.parent))
from security import fix_all  # noqa: E402

REBOOT_PKGS = pathlib.Path("/run/reboot-required.pkgs")
NOTIFY_STATE = pathlib.Path("/var/lib/obuntu/security-notify.json")
BOOT_ID = pathlib.Path("/proc/sys/kernel/random/boot_id")

# Areas, in the order they are shown. Each check id belongs to one.
AREAS = [
    ("updates", "Updates", "󰚰", ("CE-01", "CE-02", "CE-03", "VS-01", "VS-02", "VS-03", "VS-04", "VS-05")),
    ("malware", "Malware & rootkits", "󰯙", ("AV-01",)),
    ("vulns", "Known vulnerabilities", "󰒃", ("TRIVY",)),
    ("firewall", "Firewall & network", "󰒄", ("CE-04", "PR-01")),
    ("system", "App & system protection", "󰌾", ("CE-05", "CE-08", "SY-01", "SY-02")),
    ("device", "Disk & start-up", "󰋊", ("CE-06", "CE-07")),
    ("org", "Organisation checks", "󰒔", ("QL-01", "OS-01", "OS-02", "DE-01")),
]

# What each check is about, for someone who is not a security expert: (title, why it matters)
PLAIN = {
    "OS-01": ("Ubuntu base", "Obuntu's protections assume the official Ubuntu base."),
    "OS-02": ("Leftover desktops", "Unused GNOME/XFCE parts would only add things to patch."),
    "CE-01": ("Update source", "Security fixes arrive without a mirror's delay."),
    "CE-02": ("Automatic security updates", "Fixes install on their own, every 4 hours, without you doing anything."),
    "CE-03": ("Security updates", "Known holes stay open until the fix is installed."),
    "CE-04": ("Firewall", "Blocks connections from other computers that you did not allow."),
    "CE-05": ("App confinement (AppArmor)", "Limits what a compromised app can reach."),
    "CE-06": ("Secure Boot", "Stops tampered start-up software from loading before Obuntu."),
    "CE-07": ("Disk encryption", "A lost or stolen laptop does not give away your files."),
    "CE-08": ("Admin password", "Nothing can become admin without your password."),
    "QL-01": ("Qualys agent (organisation)", "Your organisation's vulnerability scanner reports this computer."),
    "PR-01": ("Telemetry", "Ubuntu, browser and tool telemetry is blocked."),
    "DE-01": ("Obuntu desktop", "The Obuntu desktop and shell are installed."),
    "SY-01": ("System services", "A stopped service can mean a protection is not running."),
    "SY-02": ("Obuntu install", "Every optional install step completed."),
    "AV-01": ("Malware protection", "Signatures are fresh and the scanner runs."),
    "VS-01": ("Fixes only in Ubuntu Pro", "Some fixes ship only in Ubuntu Pro; Obuntu backports them."),
    "VS-02": ("App sources", "Apps from other repositories get their updates too."),
    "VS-03": ("Held-back packages", "A held package never receives its fixes."),
    "VS-04": ("Old kernels", "Kernels you no longer boot still count as exposed."),
    "VS-05": ("Hand-installed packages", "Hand-installed packages are never patched by apt."),
    "TRIVY": ("Vulnerability scan (Trivy)", "Known weaknesses in installed software, checked against public lists."),
}

# What each fix changes, in sentences. The commands come from fix_all's plan.
CHANGES = {
    "CE-02": ["Turns on Ubuntu's automatic security updates.", "Turns on Obuntu's update check every 4 hours."],
    "CE-04": ["Blocks incoming connections you have not allowed.", "Outgoing connections keep working.",
              "Rules you already added (for example the phone companion) stay."],
    "CE-05": ["Starts AppArmor app confinement.", "Applies Obuntu's confinement profiles to its own apps."],
    "VS-01": ["Turns on Obuntu's signed security backports (fixes Ubuntu otherwise ships only in Ubuntu Pro).",
              "Downloads the latest list of backports."],
    "VS-04": ["Removes old kernels you no longer start from. The running kernel and the newest one stay."],
    "AV-01": ["Downloads the newest malware signatures."],
    "TRIVY": ["Updates the packages that have a Critical or High vulnerability with a fix available."],
}


def _run(argv: list[str], timeout: int = 60) -> str:
    try:
        r = subprocess.run(argv, capture_output=True, text=True, timeout=timeout)
        return r.stdout if r.returncode == 0 else ""
    except (OSError, subprocess.SubprocessError):
        return ""


def _json(text: str) -> Any:
    try:
        return json.loads(text) if text.strip() else None
    except ValueError:
        return None


def next_update_run(run: Callable[[list[str]], str] = _run) -> int | None:
    """When the background update check runs next (epoch seconds), or None when its timer is off."""
    out = run(["systemctl", "show", "obuntu-instant-update.timer", "-p", "ActiveState", "-p", "NextElapseUSecRealtime",
               "--timestamp=unix"])
    vals = dict(line.split("=", 1) for line in out.splitlines() if "=" in line)
    if vals.get("ActiveState") != "active":
        return None
    raw = vals.get("NextElapseUSecRealtime", "").strip().lstrip("@")
    try:
        return int(float(raw))
    except ValueError:
        return None


def _hhmm(ts: int | None) -> str:
    return datetime.datetime.fromtimestamp(ts).strftime("%H:%M") if ts else ""


def _fix_for(cid: str, steps: list[dict], diag: dict) -> dict | None:
    mine = [s for s in steps if s["id"] == cid]
    if not mine:
        return None
    changes = list(CHANGES.get(cid, []))
    if cid == "SY-01":
        units = [u for u in (diag.get("failed_units") or [])]
        for s in mine:
            if "reset-failed" in s["cmd"]:
                changes.append("Clears leftover crash-report entries. Nothing is restarted.")
            else:
                changes.append("Restarts the system services that stopped" + (": " + ", ".join(units[:6]) if units else "."))
    if cid == "CE-03":
        pk = list(diag.get("pending_security_pkgs") or [])
        n_sec, n_all = int(diag.get("pending_security") or 0), int(diag.get("pending_total") or 0)
        changes.append("Installs %d waiting update%s (%d security)%s." % (
            n_all, "" if n_all == 1 else "s", n_sec, (": " + ", ".join(pk[:8]) + ("..." if len(pk) > 8 else "")) if pk else ""))
        changes.append("Apps keep running; a restart may be asked for afterwards if the kernel or a core library changed.")
    return {"id": cid, "label": mine[0]["label"], "changes": changes or [s["label"] for s in mine],
            "commands": [" ".join(s["cmd"]) for s in mine], "needs_admin": True}


def _plural(n: int, one: str, many: str) -> str:
    return "%d %s" % (n, one if n == 1 else many)


def _pro_only_text(waiting: list[dict]) -> str:
    """Fixes Ubuntu ships only in Ubuntu Pro, counted by what Obuntu can do about each: never promise a backport
    that cannot be built yet. Kept to two lines in the window; the packages and reasons are in the details."""
    by: dict[str, int] = {}
    for o in waiting:
        st = (o.get("progress") or {}).get("state") or ""
        kind = {"no-public-fix": "nofix", "newer-release-only": "nofix", "blocked": "held",
                "build-failed": "hand", "no-route": "hand", "": "unknown"}.get(st, "coming")
        by[kind] = by.get(kind, 0) + 1
    head = _plural(len(waiting), "fix exists", "fixes exist") + " only in Ubuntu Pro so far"
    if by.get("unknown") == len(waiting):                 # the published list does not say yet: promise nothing
        return head + ". Obuntu publishes its own signed copies where it can; they install automatically."
    parts = [t % by[k] for k, t in (("coming", "%d on the way as signed Obuntu copies"), ("nofix", "%d with no public patch for this version yet"),
                                    ("hand", "%d needing work by hand"), ("held", "%d held back"), ("unknown", "%d not looked at yet")) if by.get(k)]
    return "%s: %s. Nothing for you to do; copies install automatically when ready." % (head, ", ".join(parts))


def _pro_only_detail(waiting: list[dict]) -> str:
    lines = [_pro_only_line(o) for o in waiting[:20]]
    if len(waiting) > 20:
        lines.append("... and %d more (obuntu-security backports status)" % (len(waiting) - 20))
    confined = sorted({o.get("source", "") for o in waiting if o.get("confined_by")})
    if confined:
        lines.append("Limited by AppArmor meanwhile: %s." % ", ".join(confined))
    return "\n".join(lines)


def _pro_only_line(o: dict) -> str:
    n = int(o.get("cves") or 0)
    line = "%s (%s): %s" % (o.get("usn", ""), o.get("source", ""), _plural(n, "CVE", "CVEs"))
    note = (o.get("progress") or {}).get("note")
    return line + (": " + note if note else "")


def _finding(c: dict, steps: list[dict], manual: dict[str, str], diag: dict, auto_by: int | None) -> dict:
    cid = c.get("id", "")
    title, why = PLAIN.get(cid, (c.get("name") or cid, ""))
    ok = bool(c.get("pass"))
    detail = str(c.get("detail") or "")
    f: dict[str, Any] = {"id": cid, "title": title, "why": why, "detail": detail[:300],
                         "state": "ok" if ok else "action", "text": "" if ok else (c.get("fail_name") or c.get("name") or ""),
                         "fix": None, "manual": ""}
    if ok:
        return f
    # Waiting security updates with the background updater on: Obuntu is handling it, nothing for the person to do
    if cid == "CE-03" and auto_by:
        f.update(state="auto", text="Installing automatically by %s." % _hhmm(auto_by))
    f["fix"] = _fix_for(cid, steps, diag)
    if not f["fix"]:
        f["manual"] = manual.get(cid, "")
    if cid == "QL-01" and "needs root" in detail:
        f.update(state="info", text="Running; whether it is activated can only be read as admin.")
    if cid == "VS-01":
        po = ((diag.get("vulnscan") or {}).get("pro_only") or {})
        waiting = [o for o in po.get("open") or [] if o.get("state") == "no-backport-yet"]
        ready = [o for o in po.get("open") or [] if o.get("state") != "no-backport-yet"]
        names = lambda items: ", ".join(sorted({o.get("source", "") for o in items if o.get("source")})[:6]) or "some packages"  # noqa: E731
        if po.get("suite_enabled") and ready:
            # Obuntu's own signed copy is published: the background updater installs it like any other update
            n = len(ready)
            rest = " %d more %s waiting for a copy." % (len(waiting), "is" if len(waiting) == 1 else "are") if waiting else ""
            detail = "\n".join("%s (%s): %s" % (o.get("usn", ""), o.get("source", ""), "ready" if o in ready else "waiting") for o in (ready + waiting)[:20])
            f.update(manual="", detail=detail, text="Obuntu's own signed %s for %s %s ready.%s" % ("fix" if n == 1 else "fixes", names(ready), "is" if n == 1 else "are", rest))
            if auto_by:
                f.update(state="auto", text=f["text"].replace(" ready.", " ready and installs automatically by %s." % _hhmm(auto_by), 1))
        elif po.get("suite_enabled"):
            # Backports are on and nothing is ready to install: say, per package, what Obuntu is doing about it
            f.update(state="auto", fix=None, manual="", text=_pro_only_text(waiting),
                     detail=_pro_only_detail(waiting))
    if cid == "VS-05":
        pk = ((diag.get("vulnscan") or {}).get("local_debs") or [])
        versions = diag.get("_pkg_versions") or {}
        # An Obuntu test build installed to try a change on this computer is replaced by the next normal update
        test = [p for p in pk if p.startswith("obuntu-") and "~test" in str(versions.get(p, ""))]
        rest = [p for p in pk if p not in test]
        if rest:
            f.update(state="info", text="Installed by hand, so they are not updated automatically: %s. Update them from "
                                        "where they came from." % ", ".join(rest[:6]))
        elif test:
            f.update(state="info", text="An Obuntu test build is installed (%s); the next normal update replaces it."
                                        % ", ".join(test[:6]))
    return f


def _malware_finding(mw: dict | None) -> list[dict]:
    if not mw or mw.get("mode") in (None, "off"):
        return [{"id": "AV-MODE", "title": "Malware protection is off", "why": "Optional: scans files on this computer, never uploads them.",
                 "state": "info", "text": "Turn it on in Malware protection if you want scans.", "detail": "", "fix": None, "manual": ""}]
    out = []
    rk = mw.get("last_rootkit") or {}
    for e in rk.get("explained") or []:
        out.append({"id": "RK", "title": e.get("title", ""), "why": "From the weekly rootkit check.",
                    "state": {"look": "action", "usual": "info"}.get(e.get("level"), "ok"),
                    "text": e.get("text", ""), "detail": "\n".join(e.get("detail") or []), "fix": None, "manual": ""})
    q = int(mw.get("quarantine_count") or 0)
    if q:
        out.append({"id": "AV-Q", "title": "%d file%s in quarantine" % (q, "" if q == 1 else "s"), "why": "Moved away so they cannot run.",
                    "state": "info", "text": "Restore or delete them in Malware protection.", "detail": "", "fix": None, "manual": ""})
    return out


def _trivy_finding(tv: dict | None, steps: list[dict]) -> dict | None:
    if not tv or not tv.get("installed"):
        return None
    crit_high, kev = int(tv.get("critical") or 0) + int(tv.get("high") or 0), int(tv.get("kev") or 0)
    unfixable = int(tv.get("unfixable_critical_high") or 0)
    title, why = PLAIN["TRIVY"]
    f = {"id": "TRIVY", "title": title, "why": why, "detail": "Last scan: %s" % str(tv.get("timestamp", ""))[:16].replace("T", " "),
         "state": "ok", "text": "", "fix": None, "manual": ""}
    if kev:
        f.update(state="action", text="%d actively exploited (CISA KEV) issue%s with a fix available." % (kev, "" if kev == 1 else "s"))
    elif crit_high:
        f.update(state="action", text="%d Critical/High issue%s with a fix available." % (crit_high, "" if crit_high == 1 else "s"))
    else:
        f["text"] = "Nothing Critical or High that can be fixed now."
        if unfixable:
            f["text"] += " %d have no fix from Ubuntu yet; they install automatically when one ships." % unfixable
    if f["state"] == "action":
        f["fix"] = _fix_for("TRIVY", steps, {})
    return f


def build(diag: dict, malware: dict | None = None, trivy: dict | None = None, auto_by: int | None = None,
          reboot_pkgs: list[str] | None = None) -> dict:
    """The whole report from already-gathered inputs (pure: the tests call it directly)."""
    tv_n = (int((trivy or {}).get("critical") or 0) + int((trivy or {}).get("high") or 0)) if (trivy or {}).get("installed") else 0
    steps, manual_items = fix_all.build_plan(diag, tv_n)
    manual = {m["id"]: m["hint"] for m in manual_items}
    manual.update({k: v for k, v in fix_all.MANUAL_HINTS.items() if k not in manual})
    checks = {c.get("id"): c for c in diag.get("checks") or []}
    areas = []
    for aid, title, icon, ids in AREAS:
        items = [_finding(checks[i], steps, manual, diag, auto_by) for i in ids if i in checks]
        if aid == "malware":
            items += _malware_finding(malware)
        if aid == "vulns":
            t = _trivy_finding(trivy, steps)
            if t:
                items.append(t)
        if not items:
            continue
        states = [i["state"] for i in items]
        state = "action" if "action" in states else "auto" if "auto" in states else "ok"
        n_act, n_info = states.count("action"), states.count("info")
        summary = ("%d to look at" % n_act if n_act else "Being handled in the background" if state == "auto"
                   else "All good, %d note%s" % (n_info, "" if n_info == 1 else "s") if n_info else "All good")
        areas.append({"id": aid, "title": title, "icon": icon, "state": state, "summary": summary, "findings": items})
    reboot = bool(diag.get("reboot_required"))
    actions = sum(1 for a in areas for f in a["findings"] if f["state"] == "action")
    fixable = sum(1 for a in areas for f in a["findings"] if f["state"] == "action" and f["fix"])
    handling = sum(1 for a in areas for f in a["findings"] if f["state"] == "auto")
    if actions:
        headline = "%d thing%s need%s you" % (actions, "" if actions == 1 else "s", "s" if actions == 1 else "")
    elif reboot:
        headline = "Restart to finish updates"
    else:
        headline = "This computer is protected"
    everything = "Everything else is good." if actions else "Save your work first." if reboot else "Everything is up to date."
    sub = ("Obuntu is handling %d thing%s in the background." % (handling, "" if handling == 1 else "s")) if handling else \
          everything
    return {"headline": headline, "subline": sub, "state": "action" if actions else "reboot" if reboot else "ok",
            "actions": actions, "fixable": fixable, "score_pct": diag.get("score_pct"),
            "reboot": {"required": reboot, "packages": list(reboot_pkgs or [])[:12]},
            "background": {"updates_auto": "CE-02" in checks and bool(checks["CE-02"].get("pass")), "next_run": auto_by,
                           "next_run_text": _hhmm(auto_by)},
            "areas": areas, "checked": int(time.time())}


DIAG_CACHE = pathlib.Path("/run/obuntu/diagnostics.json")


def _cached_diag(max_age: float = 1800.0) -> dict | None:
    """The system check the background timers keep fresh: opening the window does not wait ~6 s for a new one."""
    try:
        if time.time() - DIAG_CACHE.stat().st_mtime > max_age:
            return None
        d = json.loads(DIAG_CACHE.read_text())
        return d if isinstance(d, dict) and d.get("checks") else None
    except (OSError, ValueError):
        return None


def _pkg_versions(names: list[str]) -> dict[str, str]:
    if not names:
        return {}
    out = _run(["dpkg-query", "-W", "-f=${Package} ${Version}\\n", *names], timeout=10)
    return dict(line.split(" ", 1) for line in out.splitlines() if " " in line)


def collect(cached: bool = False) -> dict:
    diag = (cached and _cached_diag()) or fix_all.load_diag()
    diag["_pkg_versions"] = _pkg_versions([p for p in ((diag.get("vulnscan") or {}).get("local_debs") or []) if p.startswith("obuntu-")])
    try:
        from security import malware as mw
        malware = mw.status(mw.Env(), False)
    except Exception:
        malware = None
    trivy = _json(_run(["obuntu-trivy", "status", "--json"], timeout=30))
    auto_by = next_update_run()
    try:
        reboot_pkgs = REBOOT_PKGS.read_text().split()
    except OSError:
        reboot_pkgs = []
    ce02 = next((c for c in diag.get("checks") or [] if c.get("id") == "CE-02"), {})
    return build(diag, malware, trivy, auto_by if ce02.get("pass") else None, reboot_pkgs)


QML = pathlib.Path(os.environ.get("OBUNTU_SECURITY_QML") or "/usr/share/obuntu/quickshell/security-center.qml")


def open_window(area: str = "") -> int:
    """Bring the window up (or start it: its own Quickshell process that ends when the window closes)."""
    area = area or "overview"
    try:
        if subprocess.run(["qs", "-p", str(QML), "ipc", "call", "security", "open", area], capture_output=True, timeout=5).returncode == 0:
            return 0
        subprocess.Popen(["qs", "-p", str(QML)], env=dict(os.environ, OBUNTU_SECURITY_AREA=area, OBUNTU_SECURITY_QUIT_ON_CLOSE="1"),
                         stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
    except (OSError, subprocess.SubprocessError) as e:
        print("obuntu-security center: cannot start the window: %s" % e, file=sys.stderr)
        return 1
    return 0


def to_notify(rep: dict, seen: dict, boot: str) -> tuple[list[tuple[str, str]], dict]:
    """What to tell the person after a background run, and the new memory. Quiet unless something needs them: a restart
    that became necessary (once per boot), or a finding that newly needs them (once, until it is fixed and comes back).
    Things Obuntu is handling itself (updates installing, backports pending) never notify."""
    msgs: list[tuple[str, str]] = []
    acts = {f["id"] + "|" + f["title"]: f for a in rep["areas"] for f in a["findings"] if f["state"] == "action"}
    new = [f for k, f in acts.items() if k not in set(seen.get("actions") or [])]
    if new:
        f = new[0]
        more = len(new) - 1
        msgs.append(("Security: %s needs you" % f["title"] if not more else "Security: %d things need you" % len(new),
                     (f["text"] + ". " if f["text"] and not more else "") + "Open the Security Center to see the fix and what it changes."))
    if rep["reboot"]["required"] and seen.get("reboot_boot") != boot:
        pk = rep["reboot"]["packages"]
        msgs.append(("Restart to finish security updates",
                     "Installed updates%s take effect after a restart. Save your work, then restart when it suits you."
                     % ((" for " + ", ".join(pk[:3])) if pk else "")))
    return msgs, {"actions": sorted(acts), "reboot_boot": boot if rep["reboot"]["required"] else seen.get("reboot_boot", "")}


def notify(say=print) -> int:
    """Run as root after the background update check (obuntu-instant-update.service)."""
    rep = collect()
    try:
        seen = json.loads(NOTIFY_STATE.read_text())
    except (OSError, ValueError):
        seen = {}
    try:
        boot = BOOT_ID.read_text().strip()
    except OSError:
        boot = ""
    msgs, new_seen = to_notify(rep, seen if isinstance(seen, dict) else {}, boot)
    for title, body in msgs:
        _notify_users(title, body)
        say(title)
    try:
        NOTIFY_STATE.parent.mkdir(parents=True, exist_ok=True)
        NOTIFY_STATE.write_text(json.dumps(new_seen))
    except OSError:
        pass
    return 0


def _notify_users(title: str, body: str) -> None:
    """A notification for everyone logged in that opens the Security Center when clicked."""
    try:
        from security import malware as mw
        env = mw.Env()
        names = {u["uid"]: u["name"] for u in mw.human_users(env)}
        dirs = sorted(pathlib.Path("/run/user").iterdir())
    except Exception:
        return
    for d in dirs:
        try:
            uid = int(d.name)
        except ValueError:
            continue
        if uid in names and (d / "bus").exists():
            _run(["runuser", "-u", names[uid], "--", "env", "DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/%d/bus" % uid,
                  "notify-send", "-a", "Obuntu Security", "-u", "normal", "-i", "security-high",
                  "-h", "string:desktop-entry:dev.obuntu.security", title, body], timeout=15)


def main(argv: list[str]) -> int:
    if argv[:1] == ["open"]:
        return open_window(argv[1] if len(argv) > 1 else "")
    if argv[:1] == ["notify"]:
        return notify()
    rep = collect(cached="--cached" in argv)
    rep["cached"] = "--cached" in argv
    if "--json" in argv:
        print(json.dumps(rep))
        return 0
    print(rep["headline"])
    for a in rep["areas"]:
        print("\n%s %s: %s" % (a["icon"], a["title"], a["summary"]))
        for f in a["findings"]:
            if f["state"] == "ok":
                continue
            print("  [%s] %s: %s" % (f["state"], f["title"], f["text"]))
            if f["fix"]:
                for c in f["fix"]["changes"]:
                    print("      fix: " + c)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
