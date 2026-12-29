#!/usr/bin/env python3
"""Enterprise Center data: one JSON document per section, built from the existing enterprise CLIs.

The Enterprise Center window (Quickshell) only draws what this module returns; it calls
`obuntu-enterprise center data SECTION [--admin] --json`. Nothing here changes the system: every row that does
something carries an action (an argv, whether it needs the Admin view, an optional confirmation text) and the
window runs it, through pkexec when it needs root, so the polkit card asks for approval.

Section document:
  {"id","title","state","summary","needs","hidden_admin","groups":[{"title","admin","rows":[row]}],"actions":[action]}
  row    = {"label","value","state","detail","actions":[action]}        state: ok | warn | bad | info | ""
  action = {"id","label","argv","admin","confirm","kind","show"}        kind: primary | secondary | danger
A backend that is not installed yet says "Needs the <name> update" instead of showing rows.
Without --admin the admin groups and admin actions are left out (hidden_admin counts them).
"""
from __future__ import annotations

import datetime as dt
import json
import os
import pathlib
import re
import shutil
import socket
import subprocess
import tarfile
import tempfile

SECTIONS = [
    ("overview", "Overview"), ("join", "Join or leave"), ("policy", "Policy and permissions"),
    ("compliance", "Compliance"), ("devices", "Devices"), ("users", "Users and groups"), ("updates", "Updates"),
    ("network", "Network and access"), ("remote", "Remote support"), ("apps", "Apps"), ("diagnostics", "Diagnostics"),
]
ADMIN_GROUPS = ("sudo", "admin", "wheel")
CE_THEMES = [
    ("firewalls", "Firewalls", "Boundary firewalls and internet gateways"),
    ("config", "Secure configuration", "Settings that harden the computer"),
    ("updates", "Security update management", "Patches installed within 14 days, supported software"),
    ("access", "User access control", "Who can sign in, administrator rights"),
    ("malware", "Malware protection", "Anti-malware, sandboxing and application control"),
]
CE_BY_ID = {"CE-04": "firewalls", "CE-01": "updates", "CE-02": "updates", "CE-03": "updates", "QL-01": "updates",
            "CE-08": "access", "DIR-01": "access", "DIR-02": "access", "CE-05": "malware", "AV-01": "malware"}
CE_BY_AREA = {"Updates": "updates", "Vulnerabilities": "updates", "Qualys": "updates", "Firewall": "firewalls",
              "Privilege": "access", "Malware": "malware", "MAC": "malware"}
REDACT = [  # applied in order to everything that goes into a support bundle
    (re.compile(r"-----BEGIN [A-Z ]*PRIVATE KEY-----.*?-----END [A-Z ]*PRIVATE KEY-----", re.S), "[private key removed]"),
    (re.compile(r"(?i)\b(password|passwd|secret|token|api[_-]?key|authorization|bearer|psk)\b(\s*[=:]\s*|\s+)\S+"), r"\1\2[removed]"),
    (re.compile(r"[\w.+-]+@[\w-]+(\.[\w-]+)+"), "[email]"),
    (re.compile(r"\b(?:[0-9A-Fa-f]{2}[:-]){5}[0-9A-Fa-f]{2}\b"), "[mac]"),
    (re.compile(r"\b(?:\d{1,3}\.){3}\d{1,3}\b"), "[ip]"),
    (re.compile(r"(?i)\b(?:[0-9a-f]{1,4}:){2,7}[0-9a-f]{0,4}\b"), "[ip6]"),
    (re.compile(r"\b[A-Za-z0-9+/_-]{40,}={0,2}"), "[long-secret]"),
]


# --------------------------------------------------------------------------- context (injectable for tests)


class Ctx:
    """Everything the builders read from the machine, so tests can replace it."""

    def __init__(self, run=None, which=None, root: str = "/", home: str | None = None, env: dict | None = None,
                 admin: bool = False):
        self._run = run or self._real_run
        self.which = which or shutil.which
        self.root = pathlib.Path(root)
        self.home = pathlib.Path(home or os.path.expanduser("~"))
        self.env = env if env is not None else dict(os.environ)
        self.admin = admin

    @staticmethod
    def _real_run(argv: list[str], timeout: int = 20) -> tuple[int, str]:
        try:
            p = subprocess.run(argv, capture_output=True, text=True, timeout=timeout)
            return p.returncode, p.stdout
        except (OSError, subprocess.TimeoutExpired):
            return 127, ""

    def run(self, argv: list[str], timeout: int = 20) -> tuple[int, str]:
        if not self.which(argv[0]):
            return 127, ""
        return self._run(argv, timeout)

    def json(self, argv: list[str], timeout: int = 20):
        rc, out = self.run(argv, timeout)
        if rc == 127 or not out.strip():
            return None
        starts = [i for i in (out.find("{"), out.find("[")) if i >= 0]
        try:
            return json.loads(out[min(starts):]) if starts else None
        except ValueError:
            return None

    def read(self, path: str) -> str | None:
        try:
            return (self.root / path.lstrip("/")).read_text(errors="replace")
        except OSError:
            return None

    def exists(self, path: str) -> bool:
        return (self.root / path.lstrip("/")).exists()

    def listdir(self, path: str) -> list[str]:
        try:
            return sorted(p.name for p in (self.root / path.lstrip("/")).iterdir())
        except OSError:
            return []


# --------------------------------------------------------------------------- small builders


def act(id_: str, label: str, argv: list[str], admin: bool = False, confirm: str = "", kind: str = "secondary",
        show: str = "card", ask: str = "") -> dict:
    """show: card (run, show the output) | none | refresh (run, then reload the section). ask: a question for one extra
    argument typed by the person (never a password) and appended to argv."""
    return {"id": id_, "label": label, "argv": argv, "admin": admin, "confirm": confirm, "kind": kind, "show": show, "ask": ask}


def row(label: str, value="", state: str = "", detail: str = "", actions: list | None = None) -> dict:
    return {"label": label, "value": str(value), "state": state, "detail": detail, "actions": actions or []}


def group(title: str, rows: list, admin: bool = False) -> dict:
    return {"title": title, "admin": admin, "rows": rows}


def section(id_: str, summary: str = "", state: str = "", groups: list | None = None, actions: list | None = None,
            needs: str = "") -> dict:
    return {"id": id_, "title": dict(SECTIONS).get(id_, id_), "state": state, "summary": summary, "needs": needs,
            "hidden_admin": 0, "groups": groups or [], "actions": actions or []}


def ago(iso: str, now: dt.datetime | None = None) -> str:
    if not iso:
        return "never"
    try:
        t = dt.datetime.fromisoformat(str(iso).replace("Z", "+00:00"))
        if t.tzinfo is None:
            t = t.replace(tzinfo=dt.timezone.utc)
    except ValueError:
        return str(iso)
    s = int(((now or dt.datetime.now(dt.timezone.utc)) - t).total_seconds())
    if s < 90:
        return "just now"
    if s < 5400:
        return f"{s // 60} minutes ago"
    if s < 172800:
        return f"{s // 3600} hours ago"
    return f"{s // 86400} days ago"


def yesno(v) -> str:
    return "Yes" if v else "No"


def allowed(v) -> str:
    return "Allowed" if v else "Blocked"


# --------------------------------------------------------------------------- shared reads


def is_admin(ctx: Ctx) -> bool:
    rc, out = ctx.run(["id", "-nG"], 5)
    return rc == 0 and any(g in out.split() for g in ADMIN_GROUPS)


def enterprise_status(ctx: Ctx) -> dict:
    """The join state: Obuntu Cloud when enrolled there, else the directory/policy join."""
    s = ctx.json(["obuntu-enterprise", "status", "--json"], 30) or {}
    cloud = bool(s.get("enrolled")) and "url" in s and "kind" not in s
    return {"raw": s, "cloud": cloud, "enrolled": bool(s.get("enrolled")), "org": s.get("org", ""),
            "kind": "cloud" if cloud else s.get("kind", ""),
            "kind_label": "Obuntu Cloud" if cloud else (s.get("kind_label") or s.get("kind", "")),
            "domain": s.get("url", "") if cloud else s.get("domain", "")}


def diag_cached(ctx: Ctx) -> dict | None:
    t = ctx.read("/run/obuntu/diagnostics.json")
    try:
        return json.loads(t) if t else None
    except ValueError:
        return None


def theme_of(c: dict) -> str:
    return CE_BY_ID.get(c.get("id", "")) or CE_BY_AREA.get(c.get("area", "")) or "config"


def themes(checks: list[dict]) -> list[dict]:
    out = []
    for tid, name, what in CE_THEMES:
        mine = [c for c in checks if theme_of(c) == tid]
        passed = sum(1 for c in mine if c.get("pass"))
        out.append({"id": tid, "name": name, "what": what, "passed": passed, "total": len(mine),
                    "pass": bool(mine) and passed == len(mine), "checks": mine})
    return out


def policy_status(ctx: Ctx) -> dict:
    return ctx.json(["obuntu-policy", "status", "--json"], 30) or {}


def policy_flat(ctx: Ctx) -> tuple[dict, str]:
    doc = ctx.json(["obuntu-policy", "show", "--json"]) or {}
    flat = {f"{sec}.{k}": v for sec, body in (doc.get("settings") or {}).items() if isinstance(body, dict) for k, v in body.items()}
    return flat, doc.get("org", "")


# --------------------------------------------------------------------------- sections


def sec_overview(ctx: Ctx) -> dict:
    st = enterprise_status(ctx)
    pol = policy_status(ctx)
    diag = diag_cached(ctx)
    managed = st["enrolled"] or bool(pol.get("managed"))
    org = st["org"] or pol.get("org", "")
    problems: list[str] = []
    rows = [row("Managed", f"Yes, by {org}" if managed and org else ("Yes" if managed else "No"), "ok" if managed else "info",
                "" if managed else "This computer follows no organisation. Join one from Join or leave.")]
    if st["enrolled"]:
        raw = st["raw"]
        health, hstate = "Connected", "ok"
        if st["cloud"]:
            if raw.get("revoked"):
                health, hstate = "This device was revoked by your administrator", "bad"
                problems.append(health)
            elif (raw.get("last_checkin") or {}).get("ok") is False:
                health, hstate = "The last check-in failed", "warn"
                problems.append("Obuntu Cloud could not be reached at the last check-in")
        else:
            if raw.get("kind") in ("ad", "obuntu", "ipa", "ldap") and raw.get("sssd") not in (None, "active"):
                health, hstate = f"Sign-in service is {raw.get('sssd', 'unknown')}", "warn"
                problems.append("The directory sign-in service is not running")
            if raw.get("greetd_pam") and not raw["greetd_pam"].get("ok", True):
                problems.append("The login screen cannot sign directory users in")
        rows.append(row("Joined to", st["kind_label"] + (f" ({st['domain']})" if st["domain"] else ""), hstate, health))
    else:
        rows.append(row("Joined to", "Nothing", "info"))
    if pol.get("stale"):
        problems.append("The organisation policy has expired (it is still enforced; ask IT to re-sign it)")
    last = ((st["raw"].get("last_sync") or {}).get("at", "") if st["cloud"] else "") or \
        (pol.get("last_apply") or {}).get("at", "") or (pol.get("last_fetch") or {}).get("at", "")
    if pol.get("managed") or st["cloud"]:
        rows.append(row("Last policy sync", ago(last), "warn" if pol.get("stale") else "ok",
                        f"Serial {pol.get('serial', 0)}" + (f", expires {pol['expires'][:10]}" if pol.get("expires") else "")))
    else:
        rows.append(row("Last policy sync", "No policy", "info"))
    if diag:
        checks = diag.get("checks", [])
        bad = [c for c in checks if not c.get("pass")]
        rows.append(row("Compliance score", f"{len(checks) - len(bad)} of {len(checks)} checks pass", "ok" if not bad else "warn",
                        "Cyber Essentials Plus: " + str(diag.get("ce_status", "unknown"))))
        problems += [str(c.get("name") or c.get("id")) for c in bad[:6]]
    else:
        rows.append(row("Compliance score", "Not checked yet", "info", "Run the checks in Compliance"))
    if pol.get("pending_changes"):
        problems.append(f"{pol['pending_changes']} policy change(s) are waiting to be applied")
    probs = [row(p, "", "warn") for p in problems] or [row("No problems found", "", "ok")]
    return section("overview", (f"Managed by {org}" if managed and org else "Not managed") +
                   (f", {len(problems)} problem(s)" if problems else ""), "warn" if problems else ("ok" if managed else "info"),
                   [group("This computer", rows), group("Problems", probs)])


def sec_join(ctx: Ctx) -> dict:
    st = enterprise_status(ctx)
    rows, acts = [], []
    if st["enrolled"]:
        rows.append(row("Joined to", st["kind_label"] or "an organisation", "ok", f"Managed by {st['org']}" if st["org"] else ""))
        if st["domain"]:
            rows.append(row("Address", st["domain"]))
        if st["raw"].get("joined_at"):
            rows.append(row("Joined", ago(st["raw"]["joined_at"])))
        if st["cloud"]:
            acts.append(act("sync", "Check in now", ["obuntu-enterprise", "cloud", "sync"], admin=True))
        acts.append(act("leave", "Leave the organisation…", ["obuntu-enterprise", "leave", "--yes"], admin=True, kind="danger",
                        confirm="Leave the organisation? Directory users can no longer sign in here and the managed policy "
                                "is removed. Local accounts and files are kept."))
        return section("join", f"Joined to {st['kind_label']}", "ok", [group("This computer", rows)], acts)
    rows.append(row("Joined to", "Nothing", "info", "Join with a code from your IT team, or pick a directory."))
    acts.append(act("join", "Join an organisation…", ["obuntu-enterprise", "join"], kind="primary", show="none"))
    kinds = [row("Obuntu Cloud", "A service your organisation runs, joined with a one-time code"),
             row("Obuntu Directory", "Your organisation's own server, joined with one join code"),
             row("Active Directory, Samba AD, FreeIPA, LDAP", "Existing company directories: the wizard asks for the details")]
    return section("join", "Not joined", "info", [group("This computer", rows), group("What you can join", kinds)], acts)


POLICY_WORDS = {
    "screen.lock_after_seconds": ("Screen locks after", lambda v: f"{int(v) // 60} minutes" if int(v) % 60 == 0 else f"{v} seconds"),
    "screen.require_password_on_resume": ("Password needed after the screen locks", yesno),
    "usb.storage": ("USB storage", lambda v: "Blocked" if v == "block" else "Allowed"),
    "firewall.enabled": ("Firewall forced on", yesno),
    "firewall.default_incoming": ("Incoming connections", lambda v: "Blocked by default" if v == "deny" else "Allowed"),
    "ai.mode": ("AI runs", lambda v: {"local": "Allowed on this computer only", "hybrid": "Allowed, in the cloud too"}.get(v, str(v))),
    "ai.allow_cloud_providers": ("Cloud AI providers", allowed),
    "ai.allow_subscriptions": ("AI accounts (subscriptions)", allowed),
    "ai.computer_control": ("AI may control the computer", allowed),
    "ai.allow_mcp_control": ("Other AI agents may control the computer", allowed),
    "ai.allow_phone_companion": ("Phone companion", allowed),
    "ai.allow_phone_polkit": ("Root and permission prompts on phone", allowed),
    "ai.allow_phone_admin_commands": ("Admin commands (sudo / pkexec) on phone", allowed),
    "ai.allow_phone_view": ("This screen on phone", allowed),
    "ai.allow_phone_while_locked": ("Phone prompts while screen is locked", allowed),
    "ai.phone_require_post_quantum": ("Post-quantum phone passwords required", yesno),
    "ai.phone_polkit_min_pair_hours": ("Phone pairing cooling-off (hours)", str),
    "ai.phone_require_webauthn_uv": ("Biometric check before phone root passwords", yesno),
    "ai.allow_cloud_screenshots": ("Screenshots may go to cloud AI", allowed),
    "ai.allow_problem_reports": ("Problem reports may be sent", allowed),
    "voice.cloud_dictation": ("Cloud voice typing", allowed),
    "browser.homepage": ("Browser home page", str),
    "browser.block_other_extensions": ("Other browser extensions", lambda v: "Blocked" if v else "Allowed"),
}


def sec_policy(ctx: Ctx) -> dict:
    pol = policy_status(ctx)
    perm = ctx.json(["obuntu-enterprise", "permissions", "show", "--json"], 15) or {}
    perm_managed = bool(perm.get("managed"))
    if not pol.get("enrolled") and not pol.get("managed") and not perm_managed:
        return section("policy", "No organisation policy", "info",
                       [group("What this means", [row("Nothing is locked", "You choose every setting on this computer.", "info")])])
    flat, org = policy_flat(ctx)
    org = org or pol.get("org") or perm.get("org") or "your organisation"
    why = f"Set by {org}"
    yes_, no_, other = [], [], []
    for key, (label, fmt) in POLICY_WORDS.items():
        if key not in flat:
            continue
        try:
            txt = fmt(flat[key])
        except (TypeError, ValueError):
            txt = str(flat[key])
        (no_ if txt.startswith(("Blocked", "No")) else yes_ if txt.startswith(("Allowed", "Yes")) else other).append(row(label, txt, "", why))
    if flat.get("firewall.allow"):
        other.append(row("Firewall exceptions", f"{len(flat['firewall.allow'])} rule(s)", "", why))
    perm_groups, role_groups = [], []
    if perm_managed and isinstance(perm.get("effective"), dict):
        eff = perm["effective"]
        sudo_lv = eff.get("sudo", "none")
        sudo_txt = {"full": "Allowed (full)", "approved": "Approved actions only", "none": "Blocked"}.get(sudo_lv, str(sudo_lv))
        sudo_why = (", ".join(eff.get("helpdesk_actions") or [])) if sudo_lv == "approved" else ""
        prows = [row("Your role", eff.get("role_label") or eff.get("role", ""), "ok", eff.get("via", "")),
                 row("Administrator rights (sudo)", sudo_txt, "ok" if sudo_lv in ("full", "approved") else "info", sudo_why)]
        policy_empty = not yes_ and not no_
        for cap in (eff.get("caps") or {}).values():
            if not isinstance(cap, dict):
                continue
            ok = bool(cap.get("allowed"))
            r = row(cap.get("label", ""), allowed(ok), "ok" if ok else "warn", cap.get("why", ""))
            prows.append(r)
            if policy_empty:
                (yes_ if ok else no_).append(r)
        perm_groups.append(group("Your permissions", prows))
    if perm_managed and isinstance(perm.get("model"), dict):
        m = perm["model"]
        mg, mm, mr = m.get("groups") or {}, m.get("members") or {}, m.get("roles") or {}
        rrows = []
        for rid, rlabel in (("admin", "Administrator"), ("helpdesk", "Helpdesk"), ("user", "User")):
            gname = mg.get(rid, rid)
            extra = mm.get(rid) or []
            who = gname + (f" (+ {', '.join(extra)})" if extra else "")
            rrows.append(row(rlabel, who, "", f"sudo: {(mr.get(rid) or {}).get('sudo', 'none')}"))
        role_groups.append(group("Role groups", rrows, admin=True))
    status_rows = [row("Organisation", org, "ok"),
                   row("Serial", pol.get("serial", perm.get("serial", 0)), "", f"Expires {(pol.get('expires') or 'unknown')[:10]}"),
                   row("Last applied", ago((pol.get("last_apply") or {}).get("at", "")), "warn" if pol.get("stale") else "ok",
                       "The policy has expired and is still enforced" if pol.get("stale") else ""),
                   row("Waiting to apply", f"{pol.get('pending_changes') or 0} change(s)", "warn" if pol.get("pending_changes") else "ok")]
    status_rows += [row("Note", n, "warn") for n in pol.get("notes", [])]
    admin_rows = [
        row("Plan", "See what an apply would change", "", "Nothing is changed",
            [act("plan", "Plan", ["obuntu-policy", "apply", "--dry-run"])]),
        row("Permissions plan", "See what role and permission files would change", "", "Nothing is changed",
            [act("perm-plan", "Plan permissions", ["obuntu-enterprise", "permissions", "plan"])]),
        row("Check for drift", "Compare this computer with the stored policy", "", "",
            [act("drift", "Check", ["obuntu-policy", "verify"])]),
        row("Apply", "Fetch the latest policy and enforce it", "", "Needs your approval",
            [act("apply", "Apply", ["pkexec", "obuntu-policy", "sync"], admin=True, kind="primary",
                 confirm="Apply the organisation policy now? Every change is backed up first and can be rolled back.")]),
        row("Roll back", "Put back the files the last apply changed", "", "Needs your approval",
            [act("rollback", "Roll back", ["pkexec", "obuntu-policy", "rollback", "last"], admin=True, kind="danger",
                 confirm="Put back the files the last policy apply changed? The next sync applies the policy again.")])]
    groups = ([group("Policy", status_rows)] + perm_groups
              + [group(t, r) for t, r in (("Allowed", yes_), ("Blocked", no_), ("Other settings", other)) if r]
              + role_groups + [group("Admin", admin_rows, admin=True)])
    return section("policy", f"Managed by {org}", "warn" if pol.get("stale") else "ok", groups)


def sec_compliance(ctx: Ctx) -> dict:
    diag = diag_cached(ctx)
    acts = [act("evidence", "Export evidence", ["obuntu-enterprise", "center", "evidence"], kind="primary",
                confirm="Export the compliance evidence (the Cyber Essentials Plus report, software list and these themes) "
                        "to a new folder in your home folder?"),
            act("run", "Run the checks now", ["obuntu-diag", "--refresh"], show="refresh")]
    if not diag:
        return section("compliance", "Not checked yet", "info",
                       [group("Cyber Essentials", [row("No results yet", "Run the checks to see each theme", "info")])], acts)
    ths = themes(diag.get("checks", []))
    groups = [group("Cyber Essentials themes", [row(t["name"], f"{t['passed']} of {t['total']} pass" if t["total"] else "No checks yet",
                                                    "ok" if t["pass"] else ("warn" if t["total"] else "info"), t["what"]) for t in ths])]
    for t in ths:
        if t["checks"]:
            groups.append(group(t["name"], [row(c.get("name", c.get("id", "")), "Pass" if c.get("pass") else "Fail",
                                                "ok" if c.get("pass") else "bad", f"{c.get('id', '')}: {c.get('detail', '')}")
                                            for c in t["checks"]]))
    p, n = sum(t["passed"] for t in ths), sum(t["total"] for t in ths)
    return section("compliance", f"{p} of {n} checks pass. Status: {diag.get('ce_status', 'unknown')}",
                   "ok" if p == n else "warn", groups, acts)


def sec_devices(ctx: Ctx) -> dict:
    osr = dict(ln.split("=", 1) for ln in (ctx.read("/etc/os-release") or "").splitlines() if "=" in ln)
    mem = re.search(r"MemTotal:\s+(\d+)", ctx.read("/proc/meminfo") or "")
    cpu = re.search(r"model name\s*:\s*(.+)", ctx.read("/proc/cpuinfo") or "")
    up = (ctx.read("/proc/uptime") or "0").split()[0]
    luks = any("crypt" in ln for ln in ctx.run(["lsblk", "-no", "TYPE"], 5)[1].splitlines())
    disk = shutil.disk_usage(str(ctx.root)) if ctx.root.exists() else None
    this = [row("Name", socket.gethostname()), row("System", osr.get("PRETTY_NAME", "unknown").strip('"')),
            row("Kernel", ctx.run(["uname", "-r"], 5)[1].strip() or "unknown"),
            row("Processor", cpu.group(1).strip() if cpu else "unknown"),
            row("Memory", f"{round(int(mem.group(1)) / 1048576, 1)} GB" if mem else "unknown"),
            row("Disk", f"{round(disk.used / 1e9)} of {round(disk.total / 1e9)} GB used" if disk else "unknown"),
            row("Disk encryption", "On" if luks else "Not detected", "ok" if luks else "warn"),
            row("Up for", f"{int(float(up) // 3600)} hours"),
            row("Device id", (ctx.read("/etc/machine-id") or "").strip()[:8] or "unknown", "", "First 8 characters only")]
    groups = [group("This computer", this)]
    if ctx.admin:
        st, rows = enterprise_status(ctx), []
        if st["cloud"]:
            rows.append(row("Obuntu Cloud", "Your devices are listed in your organisation's Cloud console", "info", st["domain"]))
        if not ctx.which("obuntu-directory"):
            rows.append(row("Directory computers", "Needs the Obuntu Directory update", "warn"))
        elif not ctx.exists(DIRECTORY_SERVER_JSON):
            rows.append(row("Directory computers", "This computer is not an Obuntu Directory server", "info"))
        else:
            res = ctx.json(["obuntu-directory", "computers", "--json"], 120)
            if isinstance(res, list):
                for c in res:
                    parts = [p for p in (c.get("dns", ""), c.get("os", ""), f"joined {str(c.get('created', ''))[:10]}" if c.get("created") else "") if p]
                    rows.append(row(c.get("name", ""), "Enabled" if c.get("enabled") else "Disabled",
                                    "ok" if c.get("enabled") else "warn", ", ".join(parts)))
                if not res:
                    rows.append(row("No computers have joined this directory yet", "", "info"))
            else:
                rows.append(row("Directory computers", "This computer is not an Obuntu Directory server, or the approval was declined", "info"))
        groups.append(group("Organisation devices", rows, admin=True))
    return section("devices", socket.gethostname(), "ok", groups)


def sec_users(ctx: Ctx) -> dict:
    mine = [row("Signed in as", ctx.env.get("USER") or os.environ.get("USER", "unknown")),
            row("Groups", ", ".join(sorted(ctx.run(["id", "-nG"], 5)[1].split())) or "none", "", "Your groups decide what you may do here")]
    perm = ctx.json(["obuntu-enterprise", "permissions", "mine", "--json"], 15) or {}
    if perm.get("managed") and isinstance(perm.get("effective"), dict):
        eff = perm["effective"]
        mine.append(row("Organisation role", eff.get("role_label") or eff.get("role", ""), "ok", eff.get("via", "")))
    st = enterprise_status(ctx)
    if st["enrolled"] and st["kind"] in ("ad", "obuntu", "ipa", "ldap"):
        mine.append(row("Directory", st["domain"] or st["kind_label"], "info", "Directory accounts sign in with their domain name"))
    groups = [group("Your account", mine)]
    acts = [act("lookup", "Look up a person or group", ["obuntu-enterprise", "center", "lookup"], ask="Name of a person or group")]
    if not ctx.admin:
        return section("users", "Your account", "ok", groups, acts)
    if not ctx.which("obuntu-directory"):
        groups.append(group("Directory users and groups", [row("Needs the Obuntu Directory update", "", "warn")], admin=True))
        return section("users", "Your account", "ok", groups, acts)
    if not ctx.exists(DIRECTORY_SERVER_JSON):
        groups.append(group("Directory users and groups", [row("This computer is not an Obuntu Directory server", "", "info")], admin=True))
        return section("users", "Your account", "ok", groups, acts)
    users = ctx.json(["obuntu-directory", "users", "--json"], 120)
    gr = ctx.json(["obuntu-directory", "groups", "--json"], 120)
    if not isinstance(users, list):
        groups.append(group("Directory users and groups", [row("This computer is not an Obuntu Directory server", "",
                                                                "info", "Or the approval was declined")], admin=True))
        return section("users", "Your account", "ok", groups, acts)
    urows = []
    for u in users:
        n, on, locked = u.get("name", ""), bool(u.get("enabled")), bool(u.get("locked"))
        status = "Locked" if (on and locked) else ("Enabled" if on else "Disabled")
        state = "warn" if (not on or locked) else "ok"
        detail = " · ".join(p for p in (u.get("display", ""), u.get("mail", ""), ", ".join(u.get("groups", []))) if p)
        urows.append(row(n, status, state, detail,
                         [act(f"pw-{n}", "Reset password", ["obuntu-directory", "user", "passwd", n], admin=True,
                              confirm=f"Reset the password for {n}? You will be asked for the new one in a private box."),
                          act(f"tog-{n}", "Disable" if on else "Enable", ["obuntu-directory", "user", "disable" if on else "enable", n],
                              admin=True, confirm=f"{'Disable' if on else 'Enable'} the account {n}?")]))
    grows = [row(g.get("name", ""), f"{len(g.get('members', []))} member(s)", "", ", ".join(g.get("members", []))) for g in (gr or [])]
    groups += [group("Directory users", urows or [row("No users yet", "", "info")], admin=True),
               group("Directory groups", grows or [row("No groups yet", "", "info")], admin=True)]
    acts.append(act("newuser", "New user…", ["obuntu-directory", "user", "add"], admin=True, kind="primary", ask="New user name",
                    confirm="Create the user? You will be asked for their password in a private box."))
    return section("users", f"{len(users)} directory user(s)", "ok", groups, acts)


def sec_updates(ctx: Ctx) -> dict:
    chk = {c.get("id"): c for c in (diag_cached(ctx) or {}).get("checks", [])}
    rows = []
    for cid, label in (("CE-01", "Ubuntu security updates source"), ("CE-02", "Automatic security updates"), ("CE-03", "Security patches waiting")):
        c = chk.get(cid)
        rows.append(row(label, "Pass" if c and c.get("pass") else ("Fail" if c else "Not checked"),
                        "ok" if c and c.get("pass") else ("bad" if c else "info"), (c or {}).get("detail", "")))
    reboot = ctx.exists("/var/run/reboot-required")
    rows.append(row("Restart needed", yesno(reboot), "warn" if reboot else "ok", "Finish installing updates by restarting"))
    st = enterprise_status(ctx)
    ring = (st["raw"].get("ring") or "") if st["cloud"] else ""
    rows.append(row("Update ring", ring.capitalize() if ring else "Set by you", "ok" if ring else "info",
                    "Your organisation decides when this computer gets updates" if ring else "Obuntu follows the Ubuntu security archive directly"))
    bp = ctx.json(["obuntu-security", "backports", "status", "--json", "--offline"], 60)
    if isinstance(bp, dict):
        notes, by = bp.get("notices", []), {}
        for n in notes:
            by[n.get("state", "unknown")] = by.get(n.get("state", "unknown"), 0) + 1
        brows = [row("Obuntu security backports", "On" if bp.get("backports_suite_enabled") else "Off",
                     "ok" if bp.get("backports_suite_enabled") else "warn", str(bp.get("index", ""))),
                 row("Fixes Ubuntu keeps for Pro", f"{len(notes)} package(s) affected", "warn" if notes else "ok",
                     ", ".join(f"{v} {k.replace('-', ' ')}" for k, v in sorted(by.items())))]
    else:
        brows = [row("Obuntu security backports", "Not available on this computer", "info")]
    acts = [act("update", "Update now", ["obuntu-update"], kind="primary", show="none",
                confirm="Download and install all updates now? It may ask for your approval.")]
    return section("updates", "Restart needed" if reboot else "Updates", "warn" if reboot else "ok",
                   [group("Security updates", rows), group("Backports", brows)], acts)


def sec_network(ctx: Ctx) -> dict:
    vpn = ctx.json(["obuntu-vpn", "status", "--json"], 15)
    vrows = ([row(v.get("name", ""), "Connected" if v.get("active") else "Off", "ok" if v.get("active") else "info", v.get("type", ""))
              for v in vpn.get("all", [])] or [row("No VPNs set up", "", "info")]) if isinstance(vpn, dict) else \
        [row("VPN", "Not available on this computer", "info")]
    env = (ctx.read("/etc/environment") or "") + "\n" + "\n".join(
        ctx.read(f"/etc/apt/apt.conf.d/{n}") or "" for n in ctx.listdir("/etc/apt/apt.conf.d") if "proxy" in n.lower())
    prox = re.findall(r"(?im)^\s*(?:export\s+)?(?:https?_proxy|Acquire::https?::Proxy)\b[\s=\"]*([^\"\s;]+)", env)
    prows = [row("System proxy", re.sub(r"//[^/@]*@", "//", prox[0]) if prox else "None", "ok" if prox else "info",
                 "Set in /etc/environment or APT" if prox else "Connections go out directly")]
    bm = []
    for p in (ctx.home / ".config/gtk-3.0/bookmarks", ctx.home / ".gtk-bookmarks"):
        try:
            bm += [ln.split(" ", 1) for ln in p.read_text().splitlines() if ln.startswith(("smb://", "nfs://", "sftp://"))]
        except OSError:
            pass
    srows = [row(b[1] if len(b) > 1 else b[0], b[0], "info", "Open it in Files") for b in bm] or [row("No network folders saved", "", "info")]
    lp = ctx.run(["lpstat", "-p", "-d"], 8)[1]
    pr = [row(m.group(1), m.group(2).strip().capitalize(), "ok" if "idle" in m.group(2) or "enabled" in m.group(2) else "warn")
          for m in re.finditer(r"^printer (\S+) (.+?)\.?\s*(?:since|$)", lp, re.M)]
    dflt = re.search(r"system default destination: (\S+)", lp)
    certs = []
    for d, label in (("/usr/local/share/ca-certificates", "Installed"), ("/etc/obuntu/managed", "From your organisation")):
        for n in ctx.listdir(d):
            if n.endswith((".crt", ".pem")):
                info = ctx.run(["openssl", "x509", "-noout", "-subject", "-enddate", "-in", str(ctx.root / d.lstrip("/") / n)], 8)[1]
                sub, end = re.search(r"subject=.*?CN\s*=\s*([^\n,]+)", info), re.search(r"notAfter=(.+)", info)
                certs.append(row(sub.group(1).strip() if sub else n, label, "ok", f"Expires {end.group(1).strip()}" if end else n))
    admin = [row("Install an organisation certificate (CA)", "Trust a certificate authority on this computer", "", "Needs your approval",
                 [act("installca", "Choose a file…", ["pkexec", CA_HELPER, "install-ca"], admin=True, kind="primary", ask="Path to the certificate file (.crt or .pem)",
                      confirm="Install this certificate authority? Anything it signs will be trusted by this computer.")])]
    return section("network", "Proxy, VPN, folders, printers, certificates", "ok",
                   [group("Proxy", prows), group("VPN", vrows), group("Network folders", srows),
                    group("Printers" + (f" (default: {dflt.group(1)})" if dflt else ""), pr or [row("No printers set up", "", "info")]),
                    group("Certificates", certs or [row("No extra certificates installed", "", "info")]), group("Admin", admin, admin=True)])


def sec_remote(ctx: Ctx) -> dict:
    ssh = ctx.run(["systemctl", "is-active", "ssh"], 5)[1].strip() or ctx.run(["systemctl", "is-active", "sshd"], 5)[1].strip() or "unknown"
    cfg = (ctx.read("/etc/ssh/sshd_config") or "") + "\n" + "\n".join(
        ctx.read(f"/etc/ssh/sshd_config.d/{n}") or "" for n in ctx.listdir("/etc/ssh/sshd_config.d") if n.endswith(".conf"))
    ag, pw = re.findall(r"(?im)^\s*AllowGroups\s+(.+)$", cfg), re.findall(r"(?im)^\s*PasswordAuthentication\s+(\w+)", cfg)
    on = ssh == "active"
    pwok = not pw or pw[0].lower() == "yes"
    rows = [row("SSH server", "On" if on else "Off", "warn" if on else "ok", "Others can open a terminal here" if on else "Nobody can sign in over SSH"),
            row("Groups allowed over SSH", ag[0].strip() if ag else ("Everyone with an account" if on else "Not applicable"),
                "ok" if ag else "info", "Set in /etc/ssh/sshd_config"),
            row("Password sign-in over SSH", "Allowed" if pwok else "Keys only", "warn" if pwok and on else "ok")]
    rem = ctx.json(["obuntu-remote", "status", "--json"], 10)
    rem_on = isinstance(rem, dict) and rem.get("active")
    flat, org = policy_flat(ctx)
    ph = ctx.json(["obuntu-phone", "status", "--json"], 10)
    pol = flat.get("ai.allow_phone_companion")
    prow = [row("Phone companion", "On" if isinstance(ph, dict) and ph.get("enabled") else "Off", "ok",
                f"{len(ph.get('devices', []))} paired phone(s)" if isinstance(ph, dict) else ""),
            row("Allowed by policy", "Not set by an organisation" if pol is None else allowed(pol), "info" if pol is None else ("ok" if pol else "warn"),
                f"Set by {org}" if pol is not None and org else "")]
    return section("remote", "SSH is on" if on else "Nobody can connect remotely", "warn" if on else "ok",
                   [group("Secure Shell (SSH)", rows),
                    group("Remote dev mode", [row("Remote phone dev mode", "On" if rem_on else "Off", "warn" if rem_on else "ok",
                                                  "Keeps this computer awake and locked for remote work")]),
                    group("Phone companion", prow)])


def winapp_rows(ctx: Ctx, policy_doc: dict, org: str) -> list[dict]:
    if not ctx.which("obuntu-winapp"):
        return [row("Needs the Windows apps update", "", "warn")]
    pol = {"enabled": True, "allow_wine": True, "allow_vm": True, "allow_own_installers": True,
           "allowed_apps": [], "blocked_apps": []}
    managed, porg = False, org
    sources = [((policy_doc.get("settings") or {}).get("windows_apps"), policy_doc.get("org", ""))]
    raw_wa = ctx.read("/etc/obuntu/managed/windows-apps.json")
    if raw_wa is not None:
        try:
            wdoc = json.loads(raw_wa)
            if not isinstance(wdoc, dict):
                raise ValueError("not an object")
            sources.append((wdoc.get("windows_apps", wdoc), wdoc.get("org", "")))
        except ValueError:
            return [row("Windows apps", "Blocked", "bad", "Obuntu could not read your organisation's Windows apps policy.")]
    for sec, sorg in sources:
        if not isinstance(sec, dict):
            continue
        managed = True
        porg = porg or (sorg if isinstance(sorg, str) else "")
        for k in ("enabled", "allow_wine", "allow_vm", "allow_own_installers"):
            if isinstance(sec.get(k), bool):
                pol[k] = sec[k]
        for k in ("allowed_apps", "blocked_apps"):
            if isinstance(sec.get(k), list) and all(isinstance(x, str) for x in sec[k]):
                pol[k] = list(sec[k])
    why = f"Set by {porg}" if porg else "Set by your organisation"
    rows: list[dict] = []
    if managed:
        for k, label in (("enabled", "Windows apps"), ("allow_wine", "Wine backend"),
                         ("allow_vm", "Windows VM backend"), ("allow_own_installers", "Own .exe / .msi installers")):
            ok = bool(pol[k])
            rows.append(row(label, allowed(ok), "ok" if ok else "warn", why))
        if pol["allowed_apps"]:
            rows.append(row("Approved Windows apps", ", ".join(pol["allowed_apps"]), "", why))
        if pol["blocked_apps"]:
            rows.append(row("Blocked Windows apps", ", ".join(pol["blocked_apps"]), "warn", why))
    else:
        rows.append(row("Windows apps policy", "No restrictions from an organisation", "info"))
    installed = ctx.json(["obuntu-winapp", "list", "--json"], 15)
    if isinstance(installed, list):
        names = ", ".join(a.get("name") or a.get("id", "") for a in installed[:6] if isinstance(a, dict))
        rows.append(row("Installed Windows apps", f"{len(installed)} app(s)", "info", names))
    doc_checks = ctx.json(["obuntu-winapp", "doctor", "--json"], 15)
    if isinstance(doc_checks, list):
        labels = {"wine": "Wine", "vm": "Windows VM", "vm-config": "Windows VM", "vm-state": "Windows VM state"}
        states = {"ok": "ok", "warn": "warn", "fail": "bad", "info": "info"}
        for c in doc_checks:
            if isinstance(c, dict) and c.get("id") in labels:
                rows.append(row(labels[c["id"]], c.get("message", ""), states.get(c.get("status", ""), "info"), c.get("fix", "")))
    return rows


def sec_apps(ctx: Ctx) -> dict:
    doc = ctx.json(["obuntu-policy", "show", "--json"]) or {}
    flat = {f"{sec}.{k}": v for sec, body in (doc.get("settings") or {}).items() if isinstance(body, dict) for k, v in body.items()}
    org = doc.get("org", "")
    why = f"Set by {org}" if org else ""
    rows = []
    if "apt.allowed_origins" in flat:
        rows.append(row("Software may come from", ", ".join(flat["apt.allowed_origins"]) or "nowhere", "", why))
    if "apt.sources" in flat:
        rows.append(row("Extra software sources", f"{len(flat['apt.sources'])} added by your organisation", "", why))
    for k, label in (("browser.chromium_extension_allowlist", "Allowed Chromium extensions"), ("browser.firefox_extension_allowlist", "Allowed Firefox extensions")):
        if k in flat:
            rows.append(row(label, ", ".join(flat[k]) or "none", "", why))
    if "browser.block_other_extensions" in flat:
        rows.append(row("Other browser extensions", "Blocked" if flat["browser.block_other_extensions"] else "Allowed", "", why))
    if "usb.storage" in flat:
        rows.append(row("USB storage", "Blocked" if flat["usb.storage"] == "block" else "Allowed", "", why))
    groups = [group("Software and browser", rows or [row("No app restrictions from an organisation", "", "info")]),
              group("AI apps", [row("AI may control the computer", allowed(flat.get("ai.computer_control", True)), "",
                                    why if "ai.computer_control" in flat else "")]),
              group("Windows apps", winapp_rows(ctx, doc, org))]
    acts = [act("winapp", "Open Windows apps…", ["obuntu-winapp"], show="none")] if ctx.which("obuntu-winapp") else []
    return section("apps", "Allowed and blocked apps", "ok", groups, acts)


def sec_diagnostics(ctx: Ctx) -> dict:
    diag = diag_cached(ctx)
    bad = [c for c in (diag or {}).get("checks", []) if not c.get("pass")]
    rows = [row("Last check", ago(diag.get("timestamp", "")) if diag else "Not run", "ok" if diag else "info", f"{len(bad)} failing" if diag else "")]
    acts = [act("run", "Run the checks", ["obuntu-diag", "--refresh"], kind="primary", show="refresh"),
            act("bundle", "Export a support bundle", ["obuntu-enterprise", "center", "bundle"],
                confirm="Export a support bundle to your home folder? Names, addresses, e-mails, keys and tokens are removed "
                        "first. Nothing is sent anywhere.")]
    groups = [group("Checks", rows)] + ([group("Failing checks", [row(c.get("name", ""), "Fail", "bad", c.get("detail", "")) for c in bad])] if bad else [])
    return section("diagnostics", "Run checks or export a support bundle", "ok", groups, acts)


BUILDERS = {"overview": sec_overview, "join": sec_join, "policy": sec_policy, "compliance": sec_compliance,
            "devices": sec_devices, "users": sec_users, "updates": sec_updates, "network": sec_network,
            "remote": sec_remote, "apps": sec_apps, "diagnostics": sec_diagnostics}


def build(id_: str, ctx: Ctx | None = None) -> dict:
    ctx = ctx or Ctx()
    if id_ not in BUILDERS:
        raise KeyError(id_)
    try:
        d = BUILDERS[id_](ctx)
    except Exception as e:                       # one section must never break the window
        d = section(id_, f"Could not read this section: {e}", "bad")
    hidden = [g for g in d["groups"] if g["admin"]]
    acts_hidden = sum(1 for a in d["actions"] if a["admin"])
    if not ctx.admin:
        d["groups"] = [g for g in d["groups"] if not g["admin"]]
        d["actions"] = [a for a in d["actions"] if not a["admin"]]
        for g in d["groups"]:
            for r in g["rows"]:
                r["actions"] = [a for a in r["actions"] if not a["admin"]]
        d["hidden_admin"] = len(hidden) + acts_hidden
    d["is_admin"] = is_admin(ctx)
    return d


def index(ctx: Ctx | None = None) -> dict:
    return {"sections": [{"id": i, "title": t} for i, t in SECTIONS], "is_admin": is_admin(ctx or Ctx())}


# --------------------------------------------------------------------------- evidence and support bundle


def redact(text: str, names: list[str] | None = None) -> str:
    for pat, rep in REDACT:
        text = pat.sub(rep, text)
    for w in sorted({n for n in (names or []) if n and len(n) > 2}, key=len, reverse=True):
        text = re.sub(re.escape(w), "[name]", text)
    return text


def themes_markdown(diag: dict, org: str = "") -> str:
    out = [f"# Cyber Essentials themes{' for ' + org if org else ''}", "",
           f"Generated {dt.datetime.now(dt.timezone.utc):%Y-%m-%d %H:%M UTC} from the Obuntu checks. "
           "This is evidence, not a certificate: only a Cyber Essentials assessor certifies.", ""]
    for t in themes(diag.get("checks", [])):
        out += [f"## {t['name']}: {'PASS' if t['pass'] else 'FAIL' if t['total'] else 'no checks'}", t["what"], ""]
        out += [f"- [{'x' if c.get('pass') else ' '}] {c.get('id')} {c.get('name')}: {c.get('detail', '')}" for c in t["checks"]] + [""]
    return "\n".join(out)


def export_evidence(ctx: Ctx, out_dir: pathlib.Path | None = None) -> pathlib.Path:
    diag = diag_cached(ctx) or ctx.json(["obuntu-diag", "--json"], 180)
    if not isinstance(diag, dict):
        raise RuntimeError("the checks have not run yet; run them in Compliance first")
    if out_dir is None:
        o = ctx.run(["obuntu-diag", "--evidence"], 180)[1]
        m = re.search(r"to: (\S+)", o)
        out_dir = pathlib.Path(m.group(1)) if m else ctx.home / f"obuntu-evidence-{dt.datetime.now(dt.timezone.utc):%Y%m%d-%H%M%S}"
    out_dir.mkdir(parents=True, exist_ok=True)
    (out_dir / "CE-THEMES.md").write_text(themes_markdown(diag, enterprise_status(ctx)["org"]))
    (out_dir / "organisation-policy.json").write_text(json.dumps(ctx.json(["obuntu-policy", "show", "--json"]) or {}, indent=2) + "\n")
    return out_dir


def export_bundle(ctx: Ctx, dest: pathlib.Path | None = None) -> pathlib.Path:
    dest = dest or ctx.home / f"obuntu-support-bundle-{dt.datetime.now(dt.timezone.utc):%Y%m%d-%H%M%S}.tar.gz"
    parts = {
        "diagnostics.json": json.dumps(diag_cached(ctx) or ctx.json(["obuntu-diag", "--json"], 180) or {}, indent=2),
        "enterprise-status.json": json.dumps(enterprise_status(ctx)["raw"], indent=2),
        "policy-status.json": json.dumps(policy_status(ctx), indent=2),
        "os-release.txt": ctx.read("/etc/os-release") or "",
        "kernel.txt": ctx.run(["uname", "-a"], 5)[1],
        "failed-units.txt": ctx.run(["systemctl", "--failed", "--no-legend", "--plain"], 10)[1],
        "journal-errors.txt": ctx.run(["journalctl", "-p", "3", "-b", "-n", "200", "--no-pager", "-q"], 20)[1],
    }
    names = [socket.gethostname(), ctx.env.get("USER", ""), ctx.home.name]
    with tempfile.TemporaryDirectory() as td:
        d = pathlib.Path(td) / "obuntu-support-bundle"
        d.mkdir()
        for n, t in parts.items():
            (d / n).write_text(redact(t, names))
        (d / "README.txt").write_text("Obuntu support bundle. Host and user names, e-mail addresses, IP and MAC addresses, keys "
                                      "and tokens were removed. Nothing was sent anywhere; share the file yourself.\n")
        with tarfile.open(dest, "w:gz") as tf:
            tf.add(d, arcname=d.name)
    return dest


CA_HELPER = "/usr/local/lib/obuntu/enterprise/center-apply"
DIRECTORY_SERVER_JSON = "/etc/obuntu/directory/server.json"
