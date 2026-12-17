"""Obuntu policy enforcers and the apply engine (receipts, backups, rollback).

Each enforcer is a pure planning function: (settings, ctx) -> (actions, notes).
It never touches the system itself, so `--dry-run` is exactly the plan. The
engine then performs the actions, skipping any whose result already exists
(idempotent), backing up every file it changes into a receipt so the change
can be rolled back.

Enforcement points are system-level where one exists (logind, usbguard or
modprobe.d, ufw, apt sources, root-owned files). Files under /etc/obuntu/managed/
are only as strong as the tools that read them: see docs/ENTERPRISE.md.
"""
from __future__ import annotations

import dataclasses
import datetime as dt
import json
import os
import pathlib
import re
import shutil
import subprocess
import uuid

from enterprise import policy as op

TAG = "obuntu-policy"


@dataclasses.dataclass
class Action:
    kind: str                       # write | remove | move | run
    path: str = ""                  # absolute path on the real system ("/etc/...")
    content: str = ""
    mode: int = 0o644
    argv: list = dataclasses.field(default_factory=list)
    dest: str = ""
    why: str = ""

    def describe(self) -> str:
        if self.kind == "write":
            return f"write  {self.path}" + (f"  ({self.why})" if self.why else "")
        if self.kind == "remove":
            return f"remove {self.path}" + (f"  ({self.why})" if self.why else "")
        if self.kind == "move":
            return f"move   {self.path} -> {self.dest}" + (f"  ({self.why})" if self.why else "")
        return "run    " + " ".join(self.argv) + (f"  ({self.why})" if self.why else "")


@dataclasses.dataclass
class Context:
    paths: op.Paths
    org: str = ""
    serial: int = 0
    state: dict = dataclasses.field(default_factory=dict)       # per-enforcer state from state.json
    which: object = shutil.which
    locks: list = dataclasses.field(default_factory=list)

    def real(self, path: str) -> pathlib.Path:
        return self.paths.p(path)

    def header(self, comment: str = "#") -> str:
        return (f"{comment} Managed by obuntu-policy for {self.org or 'your organisation'} "
                f"(serial {self.serial}). Do not edit: changes are overwritten.\n")


def _w(path: str, content: str, why: str = "", mode: int = 0o644) -> Action:
    return Action("write", path=path, content=content, why=why, mode=mode)


def _rm(path: str, why: str = "") -> Action:
    return Action("remove", path=path, why=why)


# --------------------------------------------------------------------------- screen lock

LOGIND_DROPIN = "/etc/systemd/logind.conf.d/50-obuntu-policy.conf"
HYPRIDLE_MANAGED = "/etc/obuntu/managed/hypridle.conf"


def plan_screen(settings: dict, ctx: Context):
    s = settings.get("screen") or {}
    secs = s.get("lock_after_seconds")
    notes = []
    if secs is None:
        return [_rm(LOGIND_DROPIN, "screen lock no longer managed"),
                _w(HYPRIDLE_MANAGED, "# No managed screen-lock policy.\n")], notes
    logind = (ctx.header() + "[Login]\nIdleAction=lock\n" f"IdleActionSec={int(secs)}s\n")
    hypr = (ctx.header() + "# Sourced by the Obuntu hypridle.conf. Lock after the organisation's timeout.\n"
            "listener {\n" f"    timeout = {int(secs)}\n" "    on-timeout = loginctl lock-session\n}\n")
    if s.get("require_password_on_resume") is False:
        notes.append("screen.require_password_on_resume=false is ignored: hyprlock always asks for a password")
    return [_w(LOGIND_DROPIN, logind, f"logind locks idle sessions after {secs}s"),
            _w(HYPRIDLE_MANAGED, hypr, "hypridle listener"),
            Action("run", argv=["systemctl", "kill", "-s", "HUP", "--kill-whom=main", "systemd-logind"],
                   why="reload logind settings (only if the drop-in changed)", dest=LOGIND_DROPIN)], notes


# --------------------------------------------------------------------------- USB

USBGUARD_RULES = "/etc/usbguard/rules.d/50-obuntu-policy.conf"
MODPROBE_USB = "/etc/modprobe.d/obuntu-policy-usb-storage.conf"


def plan_usb(settings: dict, ctx: Context):
    u = settings.get("usb") or {}
    mode = u.get("storage")
    notes = []
    if mode in (None, "allow", "audit"):
        if mode == "audit":
            notes.append("usb.storage=audit: devices are listed in the compliance report, nothing is blocked")
        acts = [_rm(USBGUARD_RULES, "USB storage not blocked"), _rm(MODPROBE_USB, "USB storage not blocked")]
        if ctx.which("usbguard") and ctx.real(USBGUARD_RULES).exists():
            acts.append(Action("run", argv=["systemctl", "try-restart", "usbguard"], why="reload rules",
                               dest=USBGUARD_RULES))
        return acts, notes
    allow = sorted({a.lower() for a in u.get("allow", [])})
    if ctx.which("usbguard"):
        body = ctx.header()
        body += "".join(f"allow id {a}\n" for a in allow)
        body += "block with-interface one-of { 08:*:* }\n"
        return [_w(USBGUARD_RULES, body, "usbguard: block mass storage, allow listed IDs"),
                _rm(MODPROBE_USB, "usbguard handles USB storage"),
                Action("run", argv=["systemctl", "try-restart", "usbguard"], why="load the new rules",
                       dest=USBGUARD_RULES)], notes
    if allow:
        notes.append("usbguard is not installed: the usb.allow list cannot be applied, ALL USB storage is blocked "
                     "(install usbguard for per-device rules)")
    body = (ctx.header() + "# Fallback without usbguard: never load the USB storage drivers.\n"
            "blacklist usb_storage\nblacklist uas\ninstall usb_storage /bin/false\ninstall uas /bin/false\n")
    notes.append("modprobe.d block applies to newly plugged devices; drives already mounted stay until unplugged")
    return [_w(MODPROBE_USB, body, "block USB storage drivers"), _rm(USBGUARD_RULES)], notes


# --------------------------------------------------------------------------- firewall (ufw)


def ufw_spec(rule: dict) -> list[str]:
    spec = ["allow"]
    if rule["proto"] != "any":
        spec += ["proto", rule["proto"]]
    spec += ["from", rule["from"], "to", "any", "port", rule["port"]]
    return spec


def plan_firewall(settings: dict, ctx: Context):
    f = settings.get("firewall") or {}
    prev = [tuple(x) for x in ctx.state.get("rules", [])]
    want = [tuple(ufw_spec(op.firewall_rule(r))) for r in f.get("allow", [])]
    notes, acts = [], []
    if not ctx.which("ufw"):
        if f:
            notes.append("ufw is not installed: firewall policy not applied")
        return acts, notes
    for spec in prev:
        if spec not in want:
            acts.append(Action("run", argv=["ufw", "delete", *spec], why="rule no longer in policy"))
    if f.get("default_incoming") and ctx.state.get("default_incoming") != f["default_incoming"]:
        acts.append(Action("run", argv=["ufw", "default", f["default_incoming"], "incoming"]))
    for spec in want:
        if spec not in prev:
            acts.append(Action("run", argv=["ufw", *spec, "comment", TAG], why="tagged obuntu-policy"))
    if f.get("enabled") is True and not ctx.state.get("enabled"):
        acts.append(Action("run", argv=["ufw", "--force", "enable"]))
    elif f.get("enabled") is False:
        notes.append("firewall.enabled=false is ignored: policy never turns the firewall off")
    return acts, notes


def firewall_state(settings: dict) -> dict:
    f = settings.get("firewall") or {}
    return {"rules": [ufw_spec(op.firewall_rule(r)) for r in f.get("allow", [])],
            "default_incoming": f.get("default_incoming"), "enabled": f.get("enabled") is True}


# --------------------------------------------------------------------------- apt sources

APT_SOURCES = "/etc/apt/sources.list.d/obuntu-policy.sources"
DISABLED_SUFFIX = ".disabled"       # in apt's Dir::Ignore-Files-Silently list


def _source_uris(path: pathlib.Path) -> list[str]:
    uris = []
    try:
        text = path.read_text(errors="replace")
    except OSError:
        return uris
    if path.suffix == ".sources":
        for stanza in re.split(r"\n\s*\n", text):
            if re.search(r"^Enabled:\s*no\s*$", stanza, re.M | re.I):
                continue
            m = re.search(r"^URIs:\s*(.+)$", stanza, re.M)
            if m:
                uris += m.group(1).split()
    else:
        for ln in text.splitlines():
            ln = ln.split("#", 1)[0].strip()
            if ln.startswith(("deb ", "deb-src ")):
                parts = [p for p in ln.split() if not p.startswith("[") and not p.endswith("]") and "=" not in p]
                if len(parts) > 1:
                    uris.append(parts[1])
    return uris


def plan_apt(settings: dict, ctx: Context):
    a = settings.get("apt") or {}
    notes, acts = [], []
    srcs = [op.apt_source(s) for s in a.get("sources", [])]
    if srcs:
        body = ctx.header()
        for s in srcs:
            body += "\nTypes: deb\n" f"URIs: {s['uri']}\n" f"Suites: {' '.join(s['suites'])}\n"
            if s["components"]:
                body += f"Components: {' '.join(s['components'])}\n"
            body += f"Signed-By: {s['signed_by'] or '/usr/share/keyrings/ubuntu-archive-keyring.gpg'}\n"
        acts.append(_w(APT_SOURCES, body, "managed package sources"))
    else:
        acts.append(_rm(APT_SOURCES, "no managed sources"))
    allowed = [x.rstrip("/") for x in a.get("allowed_origins", [])] + [s["uri"].rstrip("/") for s in srcs]
    if a.get("allowed_origins"):
        files = []
        main = ctx.real("/etc/apt/sources.list")
        if main.exists():
            files.append(main)
        d = ctx.real("/etc/apt/sources.list.d")
        if d.is_dir():
            files += sorted(p for p in d.iterdir() if p.suffix in (".list", ".sources") and p.name != "obuntu-policy.sources")
        for p in files:
            uris = _source_uris(p)
            bad = [u for u in uris if not any(u.rstrip("/") == ok or u.startswith(ok + "/") for ok in allowed)]
            if not bad:
                continue
            rel = "/" + str(p.relative_to(ctx.paths.root))
            if a.get("remove_unlisted") and len(bad) == len(uris) and rel != "/etc/apt/sources.list":
                acts.append(Action("move", path=rel, dest=rel + DISABLED_SUFFIX,
                                   why="every source in it is outside the allow-list"))
            else:
                notes.append(f"{rel}: not on the allow-list: {', '.join(bad)}"
                             + ("" if a.get("remove_unlisted") else " (report only; set apt.remove_unlisted)"))
    return acts, notes


# --------------------------------------------------------------------------- AI / voice

AI_MANAGED = "/etc/obuntu/managed/ai.json"


def plan_ai(settings: dict, ctx: Context):
    ai = settings.get("ai") or {}
    voice = settings.get("voice") or {}
    if not ai and not voice:
        return [_rm(AI_MANAGED, "AI not managed")], []
    locks = ctx.locks
    doc = {"schema": 1, "managed": True, "org": ctx.org, "serial": ctx.serial,
           "ai": ai, "voice": voice,
           "locked": sorted(k for k in [f"ai.{x}" for x in ai] + [f"voice.{x}" for x in voice]
                            if op.is_locked(k, locks))}
    # Effective booleans tools can read without re-implementing the rules.
    doc["effective"] = {
        "cloud_allowed": bool(ai.get("allow_cloud_providers", True)) and ai.get("mode", "hybrid") != "local",
        "approved_cloud_providers": ai.get("approved_cloud_providers"),
        "subscriptions_allowed": ai.get("allow_subscriptions"),
        "computer_control_allowed": ai.get("computer_control"),
        "mcp_control_allowed": ai.get("allow_mcp_control"),
        "remembered_grants_allowed": ai.get("allow_remembered_grants"),
        "secret_requests_allowed": ai.get("allow_secret_requests"),
        "phone_companion_allowed": ai.get("allow_phone_companion"),
        "cloud_screenshots_allowed": ai.get("allow_cloud_screenshots"),
        "cloud_voice_allowed": voice.get("cloud_dictation"),
    }
    return [_w(AI_MANAGED, op.dumps(doc), "read by obuntu-ai / obuntu-computer / obuntu-dictate")], []


# --------------------------------------------------------------------------- browsers

CHROMIUM_DIRS = ("/etc/chromium/policies/managed", "/etc/opt/chrome/policies/managed",
                 "/etc/opt/edge/policies/managed", "/etc/brave/policies/managed",
                 "/etc/vivaldi/policies/managed")
CHROMIUM_FILE = "50-obuntu-policy.json"
FIREFOX = "/etc/firefox/policies/policies.json"
FIREFOX_ORIG = "/var/lib/obuntu/policy/firefox-policies.orig.json"


def chromium_policy(b: dict) -> dict:
    out = {}
    if b.get("homepage"):
        out.update({"HomepageLocation": b["homepage"], "HomepageIsNewTabPage": False,
                    "RestoreOnStartup": 4, "RestoreOnStartupURLs": [b["homepage"]], "ShowHomeButton": True})
    if b.get("chromium_extension_allowlist") is not None:
        out["ExtensionInstallAllowlist"] = list(b["chromium_extension_allowlist"])
    if b.get("block_other_extensions"):
        out["ExtensionInstallBlocklist"] = ["*"]
    out.update(b.get("chromium_policies") or {})
    return out


def firefox_policy(b: dict) -> dict:
    out = {}
    if b.get("homepage"):
        out["Homepage"] = {"URL": b["homepage"], "Locked": True, "StartPage": "homepage"}
    ext = {}
    if b.get("block_other_extensions"):
        ext["*"] = {"installation_mode": "blocked"}
    for e in b.get("firefox_extension_allowlist") or []:
        ext[e] = {"installation_mode": "allowed"}
    if ext:
        out["ExtensionSettings"] = ext
    out.update(b.get("firefox_policies") or {})
    return out


def plan_browser(settings: dict, ctx: Context):
    b = settings.get("browser") or {}
    acts, notes = [], []
    chrom = chromium_policy(b)
    for d in CHROMIUM_DIRS:
        path = f"{d}/{CHROMIUM_FILE}"
        if not chrom:
            acts.append(_rm(path, "browser not managed"))
        elif ctx.real(d).parent.is_dir():
            acts.append(_w(path, json.dumps(chrom, indent=2, sort_keys=True) + "\n", "Chromium-family policy"))
    # Firefox reads a single policies.json: keep a pristine copy and layer managed keys on top.
    ff = firefox_policy(b)
    orig_p, live_p = ctx.real(FIREFOX_ORIG), ctx.real(FIREFOX)
    if ff:
        base = op.read_json(orig_p, None)
        if base is None:
            base = op.read_json(live_p, {"policies": {}}) or {"policies": {}}
            acts.append(_w(FIREFOX_ORIG, json.dumps(base, indent=2) + "\n", "pristine copy of the shipped file"))
        merged = dict(base)
        merged["policies"] = {**base.get("policies", {}), **ff}
        acts.append(_w(FIREFOX, json.dumps(merged, indent=2) + "\n", "Firefox policy"))
    elif orig_p.exists():
        acts.append(_w(FIREFOX, orig_p.read_text(), "restore the shipped Firefox policy"))
        acts.append(_rm(FIREFOX_ORIG))
    return acts, notes


# --------------------------------------------------------------------------- 802.1X Wi-Fi

NM_DIR = "/etc/NetworkManager/system-connections"
WIFI_KEYFILE = NM_DIR + "/obuntu-policy-wifi.nmconnection"
WIFI_CA = "/etc/obuntu/managed/8021x-ca.pem"


def plan_wifi_8021x(settings: dict, ctx: Context):
    """A managed enterprise Wi-Fi profile. The password is not stored: NetworkManager asks the user
    (password-flags=1) and its secret agent keeps it in the user's keyring."""
    w = settings.get("wifi_8021x") or {}
    reload_cmd = Action("run", argv=["nmcli", "connection", "reload"], dest=WIFI_KEYFILE,
                        why="NetworkManager reads the new profile")
    if not w:
        return [_rm(WIFI_KEYFILE, "enterprise Wi-Fi no longer managed"), _rm(WIFI_CA), reload_cmd], []
    eap = w.get("eap", "peap")
    phase2 = w.get("phase2", "mschapv2")
    ssid = w["ssid"]
    key = [
        ctx.header(),
        "[connection]\n",
        f"id={ctx.org or 'Organisation'} Wi-Fi ({ssid})\n",
        "type=wifi\nautoconnect=true\nautoconnect-priority=10\n",
        f"\n[wifi]\nmode=infrastructure\nssid={ssid}\n",
        "\n[wifi-security]\nkey-mgmt=wpa-eap\n",
        f"\n[802-1x]\neap={eap};\nphase2-auth={phase2}\n",
        f"ca-cert={WIFI_CA}\ndomain-suffix-match={w['server_name']}\n",
    ]
    if w.get("anonymous_identity"):
        key.append(f"anonymous-identity={w['anonymous_identity']}\n")
    key.append("password-flags=1\n\n[ipv4]\nmethod=auto\n\n[ipv6]\nmethod=auto\n")
    pem = w["ca_cert_pem"].replace("\r\n", "\n")
    if not pem.endswith("\n"):
        pem += "\n"
    return [_w(WIFI_CA, pem, "the CA certificate that must have signed the RADIUS server's certificate"),
            _w(WIFI_KEYFILE, "".join(key), f"enterprise Wi-Fi '{ssid}' ({eap.upper()}/{phase2})", 0o600),
            reload_cmd], ["the user is asked for their username and password the first time they connect"]


def plan_permissions(settings: dict, ctx: Context):
    from enterprise import permissions          # roles from domain groups / Cloud assignment: see permissions.py
    return permissions.plan(settings, ctx)


ENFORCERS = {
    "screen": plan_screen,
    "usb": plan_usb,
    "firewall": plan_firewall,
    "apt": plan_apt,
    "ai": plan_ai,
    "browser": plan_browser,
    "wifi_8021x": plan_wifi_8021x,
    "permissions": plan_permissions,
}


# --------------------------------------------------------------------------- engine


class Engine:
    """Apply actions with backups. `runner(argv) -> (rc, output)` is injectable for tests."""

    def __init__(self, paths: op.Paths, dry_run: bool = True, runner=None):
        self.paths = paths
        self.dry_run = dry_run
        # Never run real commands (ufw, systemctl...) when working on a copy of the filesystem.
        if runner is None and str(paths.root) != "/":
            runner = self._skip
        self.runner = runner or self._run
        self.receipt = None
        self.changed: set[str] = set()
        self._planned: set[str] = set()

    @staticmethod
    def _skip(argv):
        return 0, "not run: OBUNTU_POLICY_ROOT is a test root"

    @staticmethod
    def _run(argv):
        try:
            r = subprocess.run(argv, capture_output=True, text=True, timeout=300,
                               env=dict(os.environ, LC_ALL="C"))
            return r.returncode, (r.stdout + r.stderr).strip()
        except (OSError, subprocess.TimeoutExpired) as e:
            return 127, str(e)

    def needed(self, a: Action) -> bool:
        p = self.paths.p(a.path) if a.path else None
        if a.kind == "write":
            try:
                return p.read_text() != a.content or (p.stat().st_mode & 0o7777) != a.mode
            except OSError:
                return True
        if a.kind in ("remove", "move"):
            return p.exists() or p.is_symlink()
        if a.kind == "run" and a.dest:            # only when the file it reloads changed
            return a.dest in self.changed or self.dry_run and a.dest in self._planned
        return True

    def begin(self, label: str):
        rid = dt.datetime.now(dt.timezone.utc).strftime("%Y%m%dT%H%M%S.%fZ") + "-" + uuid.uuid4().hex[:6]
        self.receipt = {"id": rid, "label": label, "started": op.now_utc().isoformat(),
                        "files": [], "commands": [], "ok": None}
        self._dir = self.paths.receipts / rid
        self._planned: set[str] = set()

    def _backup(self, path: str):
        if any(f["path"] == path for f in self.receipt["files"]):
            return
        src = self.paths.p(path)
        entry = {"path": path, "existed": src.exists()}
        if src.exists() and not self.dry_run:
            dst = self._dir / "files" / path.lstrip("/")
            dst.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(src, dst)
            entry["mode"] = src.stat().st_mode & 0o7777
        self.receipt["files"].append(entry)

    def run(self, actions: list[Action]) -> list[str]:
        """Perform (or, in dry-run, list) the actions that are needed. Returns describe() lines."""
        done = []
        self._planned = {a.path for a in actions if a.kind in ("write", "remove", "move") and self.needed(a)}
        for a in actions:
            if not self.needed(a):
                continue
            done.append(a.describe())
            if self.dry_run:
                continue
            if a.kind in ("write", "remove", "move"):
                self._backup(a.path)
                if a.kind == "move":
                    self._backup(a.dest)
                p = self.paths.p(a.path)
                if a.kind == "write":
                    op.atomic_write(p, a.content, a.mode)
                elif a.kind == "remove":
                    p.unlink(missing_ok=True)
                else:
                    os.replace(p, self.paths.p(a.dest))
                    self.changed.add(a.dest)
                self.changed.add(a.path)
            else:
                rc, out = self.runner(a.argv)
                self.receipt["commands"].append({"argv": a.argv, "rc": rc, "output": out[-2000:]})
                if rc != 0:
                    raise RuntimeError(f"{' '.join(a.argv)} failed ({rc}): {out[-400:]}")
        return done

    def finish(self, ok: bool, extra: dict | None = None, keep: int = 50) -> bool:
        """Write the receipt if anything was touched (or it failed). Old receipts are pruned."""
        if self.dry_run or not self.receipt:
            return False
        if ok and not self.receipt["files"] and not self.receipt["commands"]:
            return False
        self.receipt.update(ok=ok, finished=op.now_utc().isoformat(), **(extra or {}))
        op.atomic_write(self._dir / "receipt.json", op.dumps(self.receipt), 0o600)
        old = sorted(d for d in self.paths.receipts.iterdir() if d.is_dir())[:-keep]
        for d in old:
            shutil.rmtree(d, ignore_errors=True)
        return True


def rollback(paths: op.Paths, receipt_id: str, dry_run: bool = True) -> list[str]:
    """Put every file a receipt touched back how it was. Commands are not undone (reported)."""
    d = paths.receipts / receipt_id
    rec = op.read_json(d / "receipt.json")
    if not rec:
        raise op.PolicyError(f"no receipt {receipt_id}")
    out = []
    for f in rec["files"]:
        p = paths.p(f["path"])
        if f["existed"]:
            out.append(f"restore {f['path']}")
            if not dry_run:
                op.atomic_write(p, (d / "files" / f["path"].lstrip("/")).read_bytes(), f.get("mode", 0o644))
        elif p.exists():
            out.append(f"remove  {f['path']} (did not exist before)")
            if not dry_run:
                p.unlink()
    for c in rec.get("commands", []):
        out.append("note: not undone: " + " ".join(c["argv"]))
    return out


def plan_all(settings: dict, ctx_for) -> dict[str, tuple[list[Action], list[str]]]:
    """ctx_for(name) -> Context. Returns {enforcer: (actions, notes)}."""
    return {name: fn(settings, ctx_for(name)) for name, fn in ENFORCERS.items()}
