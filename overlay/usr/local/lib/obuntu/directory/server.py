"""Obuntu Directory, the server half: provision a Samba AD DC, manage it, publish signed policy.

Runs as root through the `directory-admin` helper (pkexec). Every command is a list built by directory.core;
passwords only travel on stdin. All paths live under a Root so the unit tests can run in a temporary folder
with a recording runner and no Samba at all.
"""
from __future__ import annotations

import dataclasses
import datetime as dt
import json
import os
import pathlib
import re
import shutil
import tarfile
import time

from directory import core
from directory.core import Cmd, DirectoryError
from enterprise import policy as op
from enterprise.join import Root, run

KEEP_BACKUPS = 8
RENEW_WITHIN_DAYS = 10


DC_ROLE_RX = re.compile(r"^\s*server\s+role\s*=\s*(active\s+directory\s+domain\s+controller|domain\s+controller|dc)\s*$", re.I | re.M)


def is_dc_conf(text: str) -> bool:
    """True only when smb.conf SETS the domain-controller role. Ubuntu's stock smb.conf merely MENTIONS it in a
    comment ('Running as "active directory domain controller" will require ...'), which is not a DC."""
    return bool(DC_ROLE_RX.search(text))


@dataclasses.dataclass
class Step:
    id: str
    label: str
    argv: list = dataclasses.field(default_factory=list)
    func: str = ""
    secret: bool = False
    optional: bool = False

    def describe(self) -> str:
        what = " ".join(self.argv) if self.argv else f"[{self.func}]"
        return f"{self.label}: {what}" + ("  (password on stdin)" if self.secret else "")


def missing_packages(root: Root, pkgs: list[str], runner) -> list[str]:
    if not root.is_real:
        return list(pkgs)
    rc, out = runner(["dpkg-query", "-W", "-f", "${Package} ${db:Status-Status}\n", *pkgs], timeout=30)
    have = {ln.split()[0] for ln in out.splitlines() if ln.endswith(" installed")}
    return [p for p in pkgs if p not in have]


def setup_steps(p: dict, root: Root, runner=run) -> list[Step]:
    """The exact setup plan. The root helper rebuilds it from the validated form; it never reads commands from a file."""
    s: list[Step] = []
    miss = missing_packages(root, core.SERVER_PACKAGES, runner)
    if miss:
        s.append(Step("packages", "Install the directory server packages",
                      ["apt-get", "-o", "DPkg::Lock::Timeout=300", "install", "-y", "--no-install-recommends", *miss]))
    opt = missing_packages(root, core.OPTIONAL_PACKAGES, runner)
    if opt:
        s.append(Step("qr", "Install the QR code maker (optional)", ["apt-get", "-o", "DPkg::Lock::Timeout=300", "install", "-y", "--no-install-recommends", *opt],
                      optional=True))
    s.append(Step("services", "Turn off the file-server daemons (a domain controller runs only samba-ad-dc)",
                  ["systemctl", "mask", "--now", "smbd", "nmbd", "winbind"], optional=True))
    s.append(Step("prep", "Set the computer name, hosts entry and DNS", func="prep"))
    s.append(Step("dns", "Use this server's own DNS", ["systemctl", "restart", "systemd-resolved"], optional=True))
    s.append(Step("provision", f"Create the domain {p['realm']}", core.provision_argv(p)))
    s.append(Step("adminpw", "Set the Administrator password", ["samba-tool", "user", "setpassword", "Administrator"], secret=True))
    s.append(Step("tls", "Make the directory's own certificate authority and the LDAPS certificate", func="tls"))
    s.append(Step("harden", "Write the hardened Samba and Kerberos configuration", func="harden"))
    s.append(Step("time", "Serve time to the domain (chrony)", func="chrony"))
    if p.get("firewall", True):
        s.append(Step("firewall", "Open only the domain controller's ports, only for " + p["lan"], func="firewall"))
    s.append(Step("start", "Start the directory", ["systemctl", "enable", "--now", "samba-ad-dc"]))
    s.append(Step("ready", "Wait until the directory answers", func="ready"))
    s.append(Step("passwords", "Set the password rules", func="passwords"))
    s.append(Step("groups", "Create the groups 'Obuntu Users' and 'Obuntu Admins'", func="groups"))
    s.append(Step("joiners", "Let the one-time join accounts add computers to the domain, and nothing else", func="joiners"))
    s.append(Step("keys", "Make the organisation's policy signing key and publish the first policy", func="keys"))
    s.append(Step("timers", "Switch on the nightly backup, policy renewal and join-code clean-up", func="timers"))
    s.append(Step("state", "Record the setup", func="state"))
    return s


class Server:
    def __init__(self, root: Root | None = None, runner=None, log=print, now=None):
        self.root = root or Root()
        self.runner = runner or (run if self.root.is_real else self._fake_runner)
        self.log = log
        self.now = now or (lambda: time.time())
        self.calls: list[tuple[list[str], str | None]] = []

    # -- plumbing
    def _fake_runner(self, argv, stdin=None, **kw):
        self.calls.append((list(argv), stdin))
        return 0, ""

    def sh(self, argv: list[str], stdin: str | None = None, timeout: int = 900) -> tuple[int, str]:
        return self.runner(argv, stdin=stdin, timeout=timeout)

    def p(self, path: str) -> pathlib.Path:
        return self.root.p(path)

    def write(self, path: str, data, mode: int = 0o644):
        op.atomic_write(self.p(path), data, mode)

    def read_json(self, path: str, default=None):
        return op.read_json(self.p(path), default)

    @property
    def info(self) -> dict:
        return self.read_json(core.SERVER_JSON, {}) or {}

    def require_server(self) -> dict:
        i = self.info
        if not i.get("domain"):
            raise DirectoryError("This computer is not an Obuntu Directory server yet. Run the setup first.")
        return i

    # ------------------------------------------------------------------ setup
    def preflight(self, p: dict) -> list[dict]:
        out = []

        def chk(cid, label, status, detail=""):
            out.append({"id": cid, "label": label, "status": status, "detail": detail})
        if self.info.get("domain"):
            chk("fresh", "No directory here yet", "fail", f"already a server for {self.info['domain']}")
        else:
            chk("fresh", "No directory here yet", "ok")
        conf = self.p("/etc/samba/smb.conf")
        if conf.exists() and is_dc_conf(conf.read_text(errors="replace")):
            chk("smbconf", "No other Samba domain controller", "fail", "/etc/samba/smb.conf is already a DC")
        if self.root.is_real:
            rc, o = run(["ip", "-4", "-o", "addr", "show"], timeout=10)
            line = next((ln for ln in o.splitlines() if f" {p['ip']}/" in ln), "")
            chk("ip", "The server has this address", "ok" if line else "fail",
                "" if line else f"{p['ip']} is not on any network card of this computer")
            if line and "dynamic" in line:
                chk("static", "The address is fixed", "warn", "it comes from DHCP: give the server a fixed address "
                    "or a DHCP reservation, or clients will lose it")
            rc, o = run(["ss", "-H", "-lntu", "sport = :53"], timeout=10)
            other = [ln for ln in o.splitlines() if "127.0.0.53" not in ln and ln.strip()]
            chk("port53", "DNS port 53 is free", "warn" if other else "ok",
                "something else is listening on port 53 (a DNS server?): it must be stopped" if other else "")
            rc, o = run(["timedatectl", "show", "-p", "NTPSynchronized", "--value"], timeout=5)
            chk("clock", "This computer's clock is synchronised", "ok" if o.strip() == "yes" else "warn",
                "" if o.strip() == "yes" else "set the time first: every client trusts this server's clock")
            if os.geteuid() == 0:
                st = os.statvfs("/var/lib")
                free = st.f_bavail * st.f_frsize // 2**20
                chk("space", "Disk space", "ok" if free > 1500 else "warn", f"{free} MiB free in /var/lib")
        chk("backup-warning", "Plan for backups", "ok", "a weekly backup is switched on; copy the backups off this machine")
        return out

    def plan_text(self, p: dict, checks: list[dict]) -> str:
        lines = [f"Create an Obuntu Directory for {p['org']}",
                 f"  domain         {p['domain']}  (short name {p['netbios']}, realm {p['realm']})",
                 f"  this server    {p['fqdn']} at {p['ip']}",
                 f"  clients        {p['lan']}", "  DNS            Samba's own DNS" +
                 (f", forwarding to {p['dns_forwarder']}" if p["dns_forwarder"] else ", no forwarding"),
                 f"  password rules at least {p['min_pwd_length']} characters, complexity on, lockout after 10 tries",
                 "", "Pre-flight:"]
        for c in checks:
            lines.append(f"  [{ {'ok': 'ok  ', 'warn': 'warn', 'fail': 'FAIL'}[c['status']] }] {c['label']}"
                         + (f": {c['detail']}" if c["detail"] else ""))
        lines += ["", "Steps (as root):"]
        for i, st in enumerate(setup_steps(p, self.root, self.runner), 1):
            lines.append(f"  {i:>2}. {st.describe()}")
        lines += ["", "Hardening: SMB 3 only with mandatory signing, no NTLMv1/LM, LDAPS with your own CA, a firewall that",
                  "opens only the directory's ports for your network."]
        return "\n".join(lines)

    def setup(self, p: dict, admin_password: str, dry_run: bool = False) -> bool:
        p = core.validate_setup(p)
        core.check_password(admin_password, "Administrator password")
        if os.geteuid() != 0 and self.root.is_real and not dry_run:
            raise DirectoryError("setup must run as root (pkexec)")
        fails = [c for c in self.preflight(p) if c["status"] == "fail"]
        if fails and not dry_run:
            raise DirectoryError("pre-flight failed: " + "; ".join(f"{c['label']}: {c['detail']}" for c in fails))
        steps = setup_steps(p, self.root, self.runner)
        self.p_ = p
        self.admin_pw = admin_password
        self.log(("Dry run: " if dry_run else "") + f"{len(steps)} steps")
        self.moved: list[tuple[str, str]] = []
        try:
            for i, st in enumerate(steps, 1):
                self.log(f"[{i}/{len(steps)}] {st.label}")
                if dry_run:
                    self.log(f"    would: {st.describe()}")
                    continue
                if st.func:
                    getattr(self, "f_" + st.func)()
                else:
                    rc, out = self.sh(st.argv, stdin=(admin_password + "\n" + admin_password + "\n") if st.secret else None,
                                      timeout=1800)
                    for ln in self._scrub(out).splitlines()[-8:]:
                        self.log(f"    {ln}")
                    if rc and not st.optional:
                        raise DirectoryError(f"{st.label} failed (exit {rc})")
            self.log("Done." if not dry_run else "Dry run finished: nothing was changed.")
            return True
        except Exception as e:                                      # noqa: BLE001: undo, then report
            self.log(f"FAILED: {self._scrub(str(e))}")
            if not dry_run:
                self.undo_setup()
            return False

    def _scrub(self, text: str) -> str:
        pw = getattr(self, "admin_pw", "")
        text = text.replace(pw, "********") if pw else text
        return "\n".join(ln for ln in text.splitlines() if "assword" not in ln)

    def undo_setup(self):
        self.log("Undoing the setup...")
        self.sh(["systemctl", "disable", "--now", "samba-ad-dc"])
        stamp = time.strftime("%Y%m%dT%H%M%S", time.gmtime(self.now()))
        aside = self.p(f"{core.STATE_DIR}/failed-setup-{stamp}")
        for src in ("/var/lib/samba/private", "/var/lib/samba/sysvol", "/etc/samba/smb.conf"):
            sp = self.p(src)
            if sp.exists():
                aside.mkdir(parents=True, exist_ok=True, mode=0o700)
                shutil.move(str(sp), str(aside / src.strip("/").replace("/", "_")))
                self.log(f"    moved {src} to {aside}")
        orig = self.p("/etc/samba/smb.conf.obuntu-orig")
        if orig.exists():
            shutil.move(str(orig), str(self.p("/etc/samba/smb.conf")))
        self.p(core.SERVER_JSON).unlink(missing_ok=True)
        self.p(core.PUBLIC_JSON).unlink(missing_ok=True)
        self.log("Undone. Installed packages were left in place; your settings were kept for another try.")

    # -- setup steps in process
    def f_prep(self):
        p = self.p_
        conf = self.p("/etc/samba/smb.conf")
        if conf.exists():
            shutil.move(str(conf), str(conf) + ".obuntu-orig")      # provisioning refuses an existing smb.conf
        rc, _ = self.sh(["hostnamectl", "set-hostname", p["dc_name"]])
        if rc:
            raise DirectoryError("could not set the computer name")
        hosts = self.p("/etc/hosts")
        self.write("/etc/hosts", core.hosts_text(hosts.read_text() if hosts.exists() else "", p))
        self.write("/etc/systemd/resolved.conf.d/50-obuntu-directory.conf", core.resolved_dropin(p))
        self.write("/etc/samba/obuntu-extra.conf", "# local additions to the domain controller's Samba settings\n")

    def f_tls(self):
        p = self.p_
        ca_key, ca_crt = core.make_ca(p["org"])
        names, ips = core.tls_names(p)
        key, crt = core.make_server_cert(ca_key, ca_crt, names, ips)
        self.write(core.CA_DIR + "/ca.key", ca_key, 0o600)
        self.write(core.CA_DIR + "/ca.pem", ca_crt, 0o644)
        self.write(core.TLS_DIR + "/key.pem", key, 0o600)
        self.write(core.TLS_DIR + "/cert.pem", crt, 0o644)
        self.write(core.TLS_DIR + "/ca.pem", ca_crt, 0o644)

    def f_harden(self):
        p = self.p_
        self.write("/etc/samba/smb.conf", core.smb_conf(p), 0o644)
        krb = self.p(core.SAMBA_PRIVATE + "/krb5.conf")
        if krb.exists():
            self.write("/etc/krb5.conf", krb.read_text())

    def f_chrony(self):
        self.write("/etc/chrony/conf.d/50-obuntu-directory.conf", core.chrony_conf(self.p_))
        self.sh(["systemctl", "restart", "chrony"])

    def f_firewall(self):
        for argv in core.ufw_commands(self.p_):
            rc, out = self.sh(argv)
            if rc:
                raise DirectoryError(f"firewall rule failed: {' '.join(argv[:9])}: {out[-200:]}")
        rc, out = self.sh(["ufw", "--force", "enable"])
        if rc:
            raise DirectoryError(f"could not switch the firewall on: {out[-200:]}")

    def f_ready(self):
        if not self.root.is_real:
            return
        for _ in range(40):
            rc, _ = run(["samba-tool", "domain", "level", "show"], timeout=30)
            if rc == 0 and self.srv_ok(self.p_["domain"], "127.0.0.1"):
                break
            time.sleep(3)
        else:
            raise DirectoryError("the directory did not start answering in two minutes (see journalctl -u samba-ad-dc)")
        self.wait_signins()

    def wait_signins(self, tries: int = 60, pause: float = 4, sleep=time.sleep) -> None:
        """DNS and LDAP answer well before Samba can sign anyone in: for the first half minute or so after it starts,
        every SMB/RPC session (even Administrator's) is refused with NT_STATUS_INVALID_SID, and a PC that joins in that
        window fails with "failed to lookup DC info ... SID structure is not valid". So setup is not finished until a
        real, signed, authenticated SMB session works (the password goes on stdin, never in an argument)."""
        last = ""
        for _ in range(tries):
            rc, last = self.sh(["smbclient", "//127.0.0.1/IPC$", "-U", "Administrator", "-c", "quit"],
                               stdin=self.admin_pw + "\n", timeout=60)
            if rc == 0:
                return
            sleep(pause)
        raise DirectoryError("the directory answers but refuses sign-ins (" + self._scrub(last.strip().splitlines()[-1][:160]
                                                                               if last.strip() else "no output") + ")")

    @staticmethod
    def srv_ok(domain: str, server: str) -> bool:
        rc, out = run(["dig", "+short", "+time=3", "+tries=1", "SRV", f"_ldap._tcp.dc._msdcs.{domain}", f"@{server}"], timeout=15)
        return rc == 0 and bool(out.strip())

    def f_passwords(self):
        rc, out = self.sh(core.build_command("passwordsettings", {"min_length": self.p_["min_pwd_length"]}).argv)
        if rc:
            raise DirectoryError(f"password rules not set: {out[-200:]}")

    def f_groups(self):
        for g in core.DEFAULT_GROUPS:
            rc, out = self.sh(core.build_command("group_create", {"group": g}).argv)
            if rc and "already exists" not in out:
                raise DirectoryError(f"could not create group {g}: {out[-200:]}")

    def f_joiners(self):
        """The group the one-time join accounts belong to, with the right to add computers (see core.JOINERS_GROUP)."""
        g = core.JOINERS_GROUP
        rc, out = self.sh(core.build_command("group_create", {"group": g, "description": "One-time join accounts that may add computers"}).argv)
        if rc and "already exists" not in out:
            raise DirectoryError(f"could not create group {g}: {out[-200:]}")
        rc, out = self.sh([core.SAMBA_TOOL, "group", "show", g, "--attributes=objectSid"])
        m = re.search(r"objectSid:\s*(S-1-5-21-[\d-]+)", out)
        sid = m.group(1) if m else ("S-1-5-21-1-2-3-1100" if not self.root.is_real else "")
        acl, grant = core.joiners_commands(self.p_, sid)
        for cmd, label in ((acl, "the right to create computers"), (grant, "the 'add workstations' privilege")):
            rc, out = self.sh(cmd.argv, stdin=(self.admin_pw + "\n") if cmd is grant else None)
            if rc:
                raise DirectoryError(f"could not give the join group {label}: {self._scrub(out.strip()[-200:])}")

    def f_keys(self):
        p = self.p_
        pub, key = core.generate_org_key(p["org"])
        self.write(core.KEY_DIR + "/obuntu-policy.pub", pub, 0o644)
        self.write(core.KEY_DIR + "/obuntu-policy.key", key, 0o600)
        base = f"{core.SYSVOL}/{p['domain']}/obuntu"
        self.write(f"{base}/org.json", core.org_info_json(p["org"], p["domain"], pub))
        self.write(f"{base}/ca.pem", (self.p(core.CA_DIR + "/ca.pem")).read_text())
        for d in (base, f"{base}/policy", f"{base}/policy/groups"):
            self.p(d).mkdir(parents=True, exist_ok=True)
            os.chmod(self.p(d), 0o755)
        self.info_stub = {"domain": p["domain"], "org": p["org"]}
        self.write(core.SERVER_JSON, op.dumps({**self.info_stub, "partial": True}), 0o600)
        text = core.policy_toml(p["org"], {}, [], serial=1, days=30)
        self.publish_policy("default", text)

    def f_timers(self):
        self.sh(["systemctl", "enable", "--now", "obuntu-directory-maintenance.timer", "obuntu-directory-sweep.timer"])

    def f_state(self):
        p = self.p_
        pub = self.p(core.KEY_DIR + "/obuntu-policy.pub").read_text()
        st = {"domain": p["domain"], "realm": p["realm"], "netbios": p["netbios"], "dc": p["fqdn"], "dc_name": p["dc_name"],
              "ip": p["ip"], "lan": p["lan"], "org": p["org"], "created": op.now_utc().isoformat(),
              "key_fingerprint": op.key_fingerprint(pub), "min_pwd_length": p["min_pwd_length"],
              "dns_forwarder": p["dns_forwarder"], "firewall": p["firewall"], "ssh_from": p["ssh_from"]}
        self.write(core.SERVER_JSON, op.dumps(st), 0o600)
        self.write(core.PUBLIC_JSON, op.dumps({k: st[k] for k in ("domain", "realm", "dc", "ip", "org", "key_fingerprint")}))

    # ------------------------------------------------------------------ management
    def _ldb(self, kind: str) -> list[dict]:
        i = self.require_server()
        rc, out = self.sh(core.ldbsearch_argv(kind, i["domain"]), timeout=60)
        if rc:
            raise DirectoryError(f"could not read the directory: {out[-300:]}")
        return core.summarise(kind, core.parse_ldif(out))

    def listing(self, kind: str) -> list[dict]:
        if kind not in ("users", "groups", "computers"):
            raise DirectoryError("unknown list")
        return self._ldb(kind)

    def call(self, opname: str, args: dict | None = None) -> dict:
        """One management operation. Returns {'ok': True, 'message': ..., ...}."""
        args = args or {}
        self.require_server()
        if opname in ("list_users", "list_groups", "list_computers"):
            return {"ok": True, "items": self.listing(opname.split("_", 1)[1])}
        if opname == "user_create" and not args.get("password"):
            raise DirectoryError("A password is required")
        cmd = core.build_command(opname, args)
        rc, out = self.sh(cmd.argv, stdin=cmd.stdin, timeout=120)
        out = self._scrub_pw(out, args)
        if rc:
            raise DirectoryError(self._friendly(out) or f"{opname} failed (exit {rc})")
        return {"ok": True, "message": self._done(opname, args), "output": out[-1500:]}

    @staticmethod
    def _scrub_pw(out: str, args: dict) -> str:
        pw = args.get("password") or ""
        return out.replace(pw, "********") if pw else out

    @staticmethod
    def _friendly(out: str) -> str:
        for ln in reversed(out.strip().splitlines()):
            if "ERROR" in ln or "rror" in ln:
                m = re.search(r"\(([^()]{5,200})\)\s*$", ln)
                return (m.group(1) if m else ln.strip())[:300]
        return out.strip()[-300:]

    @staticmethod
    def _done(opname: str, a: dict) -> str:
        who = a.get("user") or a.get("group") or a.get("computer") or ""
        return {"user_create": f"User {who} created", "user_setpassword": f"Password for {who} changed"
                + (" (they must choose a new one at next sign-in)" if a.get("must_change", True) else ""),
                "user_enable": f"{who} can sign in again", "user_disable": f"{who} can no longer sign in",
                "user_delete": f"{who} deleted", "group_create": f"Group {who} created", "group_delete": f"Group {who} deleted",
                "group_addmembers": f"Added to {who}", "group_removemembers": f"Removed from {who}",
                "computer_delete": f"Computer {who} removed", "passwordsettings": "Password rules updated"}.get(opname, "Done")

    # ------------------------------------------------------------------ join codes
    def tokens(self) -> dict:
        return self.read_json(core.TOKENS_JSON, {}) or {}

    def save_tokens(self, t: dict):
        self.write(core.TOKENS_JSON, op.dumps(t), 0o600)

    def token_create(self, minutes: int = 30, group: str = "", label: str = "") -> dict:
        i = self.require_server()
        if not 5 <= int(minutes) <= core.TOKEN_MAX_MINUTES:
            raise DirectoryError("A join code lasts 5 minutes to 24 hours")
        if group:
            core.need(group, core.SCOPE_RE, "The host group", "letters, digits, - and _")
        if label and not core.TEXT_RE.match(label):
            raise DirectoryError("The label has characters that are not allowed")
        if len([t for t in self.tokens().values() if t["status"] == "active"]) >= 10:
            raise DirectoryError("There are already 10 unused join codes; revoke some first")
        sec = core.new_join_secret()
        c1 = core.build_command("token_user_create", {"user": sec["user"], "password": sec["password"]})
        rc, out = self.sh(c1.argv, stdin=c1.stdin)
        if rc:
            raise DirectoryError("could not create the join account: " + self._friendly(self._scrub_pw(out, sec)))
        self.sh(core.build_command("token_user_expiry", {"user": sec["user"]}).argv)
        rc, out = self.sh(core.build_command("token_user_group", {"user": sec["user"]}).argv)
        if rc:
            self.sh(core.build_command("token_user_delete", {"user": sec["user"]}).argv)
            raise DirectoryError(f"the join account cannot be allowed to add computers (is the 'Obuntu Joiners' group missing? see docs/OBUNTU-DIRECTORY.md): {out.strip()[-160:]}")
        now = int(self.now())
        base = []
        try:
            base = [c["name"] for c in self._ldb("computers")]
        except DirectoryError:
            pass
        t = self.tokens()
        t[sec["id"]] = {"user": sec["user"], "created": now, "expires": now + int(minutes) * 60, "group": group,
                        "label": label, "status": "active", "baseline": base}
        self.save_tokens(t)
        pubf = self.p(core.KEY_DIR + "/obuntu-policy.pub")
        pub = ""
        if pubf.exists():
            pub = [ln for ln in pubf.read_text().splitlines() if not ln.startswith("untrusted comment:")][0].strip()
        long = core.encode_long_code({"domain": i["domain"], "dc": i["dc"], "ip": i["ip"], "user": sec["user"],
                                      "password": sec["password"], "pubkey": pub, "org": i["org"], "group": group,
                                      "expires": now + int(minutes) * 60})
        return {"ok": True, "id": sec["id"], "short": sec["short"], "long": long, "expires": now + int(minutes) * 60,
                "message": f"Join code valid for {int(minutes)} minutes. It works for one computer."}

    def token_list(self) -> list[dict]:
        now = int(self.now())
        return sorted(({"id": k, "user": v["user"], "status": v["status"], "group": v.get("group", ""),
                        "label": v.get("label", ""), "minutes_left": max(0, (v["expires"] - now) // 60)
                        if v["status"] == "active" else 0, "computer": v.get("computer", "")}
                       for k, v in self.tokens().items()), key=lambda r: r["id"])

    def token_revoke(self, tid: str) -> dict:
        core.need(tid, re.compile(r"^[a-z2-9]{4}$"), "The join code id")
        t = self.tokens()
        if tid not in t:
            raise DirectoryError("No such join code")
        self.sh(core.build_command("token_user_delete", {"user": t[tid]["user"]}).argv)
        t[tid]["status"] = "revoked"
        self.save_tokens(t)
        return {"ok": True, "message": "Join code revoked"}

    def token_sweep(self) -> dict:
        """Run every few seconds by a timer: expire old codes, and retire a code the moment a new computer joins."""
        t = self.tokens()
        if not any(v["status"] == "active" for v in t.values()):
            self._clean_orphans(t)
            return {"ok": True, "changed": 0}
        now = int(self.now())
        changed = 0
        try:
            current = {c["name"]: c.get("created", "") for c in self._ldb("computers")}
        except DirectoryError:
            current = None
        claimed = {v.get("computer") for v in t.values() if v.get("computer")}
        for tid, v in sorted(t.items(), key=lambda kv: kv[1]["created"]):
            if v["status"] != "active":
                continue
            new = sorted(n for n in (current or {}) if n not in v["baseline"] and n not in claimed)
            if new:
                v.update(status="used", computer=new[0])
                claimed.add(new[0])
            elif v["expires"] <= now:
                v["status"] = "expired"
            else:
                continue
            self.sh(core.build_command("token_user_delete", {"user": v["user"]}).argv)
            changed += 1
        self.save_tokens(t)
        self._clean_orphans(t)
        return {"ok": True, "changed": changed}

    def _clean_orphans(self, t: dict):
        """Delete join-xxxx accounts that no active code owns (a crash between 'create' and 'record')."""
        if not self.root.is_real:
            return
        i = self.info
        if not i.get("domain"):
            return
        rc, out = run(["ldbsearch", "-H", core.SAM_LDB, "-b", core.base_dn(i["domain"]), "-s", "sub",
                       "(&(objectClass=user)(sAMAccountName=join-*))", "sAMAccountName"], timeout=30)
        active = {v["user"] for v in t.values() if v["status"] == "active"}
        for e in core.parse_ldif(out) if rc == 0 else []:
            n = e.get("sAMAccountName", "")
            if core.JOINUSER_RE.match(n) and n not in active:
                self.sh(core.build_command("token_user_delete", {"user": n}).argv)

    # ------------------------------------------------------------------ policy
    def _sysvol_base(self) -> str:
        return f"{core.SYSVOL}/{self.require_server()['domain']}/obuntu"

    def org_pub(self) -> str:
        f = self.p(core.KEY_DIR + "/obuntu-policy.pub")
        if not f.exists():
            raise DirectoryError("this server has no organisation key")
        return f.read_text()

    def publish_policy(self, scope: str, text: str, sig: str | None = None, bump_days: int = 0,
                       passphrase: str | None = None) -> dict:
        """Check, sign (with the organisation key held here, unless a signature made elsewhere is given) and
        publish a policy into SYSVOL. Clients refuse anything that does not verify, so a wrong file does no harm."""
        info = self.info or getattr(self, "info_stub", {})
        rel = core.policy_scope_path(scope)
        org = info.get("org", "")
        if bump_days:
            text = core.bump_policy_text(text, int(bump_days))
        raw = text.encode()
        pol, warnings = op.validate(op.parse_bundle(raw, "policy.toml"), op.now_utc())
        if org and pol["org"] != org:
            raise DirectoryError(f"The policy is for {pol['org']!r}, this directory belongs to {org!r}")
        dest = self.p(f"{core.SYSVOL}/{info['domain']}/obuntu/{rel}")
        if dest.exists():
            try:
                prev = op.validate(op.parse_bundle(dest.read_bytes()))[0]
                if pol["serial"] <= prev["serial"] and dest.read_bytes() != raw:
                    raise DirectoryError(f"The serial must go up (published: {prev['serial']}); use 'bump' to do it for you")
            except op.PolicyError:
                pass
        if sig is None:
            kf = self.p(core.KEY_DIR + "/obuntu-policy.key")
            if not kf.exists():
                raise DirectoryError("This server holds no signing key: sign the policy elsewhere and give the signature")
            sig = core.sign_policy(raw, "policy.toml", kf.read_text(), passphrase)
        try:
            op.verify_signature(raw, sig, [self.org_pub()])
        except op.PolicyError as e:
            raise DirectoryError(f"The signature does not verify against this organisation's key: {e}") from None
        dest.parent.mkdir(parents=True, exist_ok=True)
        os.chmod(dest.parent, 0o755)
        op.atomic_write(dest, raw, 0o644)
        op.atomic_write(dest.with_name(dest.name + ".minisig"), sig, 0o644)       # signature last: clients retry on a mismatch
        hist = self.p(f"{core.STATE_DIR}/policy-history/{scope.replace(':', '-')}-{pol['serial']}.toml")
        op.atomic_write(hist, raw, 0o600)
        return {"ok": True, "scope": scope, "serial": pol["serial"], "expires": pol["expires"],
                "warnings": warnings, "message": f"Published {scope} policy, serial {pol['serial']}"}

    def policy_status(self) -> list[dict]:
        i = self.require_server()
        base = self.p(f"{core.SYSVOL}/{i['domain']}/obuntu/policy")
        pub = self.org_pub() if self.p(core.KEY_DIR + "/obuntu-policy.pub").exists() else ""
        out = []
        files = ([base / "default.toml"] if (base / "default.toml").exists() else []) + sorted((base / "groups").glob("*.toml"))
        for f in files:
            scope = "default" if f.name == "default.toml" and f.parent == base else f"group:{f.stem}"
            row = {"scope": scope, "ok": False}
            try:
                raw = f.read_bytes()
                pol, _ = op.validate(op.parse_bundle(raw, f.name))
                left = (op._when(pol["expires"], "expires") - op.now_utc()).days
                row.update(serial=pol["serial"], expires=pol["expires"], days_left=left, targets=pol.get("targets", []))
                if pub:
                    op.verify_signature(raw, f.with_name(f.name + ".minisig").read_text(), [pub])
                row["ok"] = left >= 0
            except (OSError, op.PolicyError) as e:
                row["error"] = str(e)
            out.append(row)
        return out

    def policy_text(self, scope: str) -> str:
        f = self.p(f"{core.SYSVOL}/{self.require_server()['domain']}/obuntu/{core.policy_scope_path(scope)}")
        return f.read_text() if f.exists() else ""

    def policy_remove(self, scope: str) -> dict:
        if scope == "default":
            raise DirectoryError("The default policy cannot be removed (publish an empty one instead)")
        f = self.p(f"{core.SYSVOL}/{self.require_server()['domain']}/obuntu/{core.policy_scope_path(scope)}")
        for x in (f, f.with_name(f.name + ".minisig")):
            x.unlink(missing_ok=True)
        return {"ok": True, "message": f"Removed the {scope} policy"}

    def policy_renew(self, within_days: int = RENEW_WITHIN_DAYS, days: int = 30) -> list[str]:
        """Re-issue (same settings, serial+1, new dates) every policy that is close to expiring. Needs the key here."""
        done = []
        if not self.p(core.KEY_DIR + "/obuntu-policy.key").exists():
            return done
        for row in self.policy_status():
            if "serial" in row and row["days_left"] < within_days:
                self.publish_policy(row["scope"], self.policy_text(row["scope"]), bump_days=days)
                done.append(row["scope"])
        return done

    # ------------------------------------------------------------------ backup
    def backup(self) -> dict:
        i = self.require_server()
        d = self.p(core.BACKUP_DIR)
        d.mkdir(parents=True, exist_ok=True)
        os.chmod(d, 0o700)
        rc, out = self.sh(["samba-tool", "domain", "backup", "offline", f"--targetdir={core.BACKUP_DIR}"], timeout=1800)
        if rc:
            raise DirectoryError("The domain backup failed: " + self._friendly(out))
        stamp = time.strftime("%Y%m%dT%H%M%SZ", time.gmtime(self.now()))
        state = d / f"obuntu-directory-state-{stamp}.tar.gz"
        with tarfile.open(state, "w:gz") as tf:
            sd = self.p(core.STATE_DIR)
            for item in sd.iterdir() if sd.exists() else []:
                if item.name.startswith("failed-setup"):
                    continue
                tf.add(item, arcname=f"obuntu-directory/{item.name}")
        os.chmod(state, 0o600)
        self._prune(d)
        return {"ok": True, "dir": core.BACKUP_DIR, "state": state.name, "domain": i["domain"],
                "message": f"Backup written to {core.BACKUP_DIR}. Copy it to another computer: it holds your keys."}

    def _prune(self, d: pathlib.Path):
        for pat in ("samba-backup-*.tar.bz2", "obuntu-directory-state-*.tar.gz"):
            files = sorted(d.glob(pat), key=lambda f: f.stat().st_mtime)
            for f in files[:-KEEP_BACKUPS]:
                f.unlink(missing_ok=True)

    def backups(self) -> list[dict]:
        d = self.p(core.BACKUP_DIR)
        out = []
        for f in sorted(d.glob("*"), key=lambda f: f.stat().st_mtime, reverse=True) if d.is_dir() else []:
            out.append({"name": f.name, "size": f.stat().st_size, "age_days": int((self.now() - f.stat().st_mtime) // 86400)})
        return out

    # ------------------------------------------------------------------ health
    def health(self) -> list[dict]:
        checks: list[dict] = []

        def chk(cid, label, status, detail=""):
            checks.append({"id": cid, "label": label, "status": status, "detail": detail})
        i = self.info
        if not i.get("domain"):
            chk("server", "This is a directory server", "fail", "setup has not been run")
            return checks
        r = self.root.is_real
        rc, o = self.sh(["systemctl", "is-active", "samba-ad-dc"]) if r else (0, "active")
        chk("service", "Directory service (samba-ad-dc)", "ok" if o.strip() == "active" else "fail", o.strip())
        if r:
            ok = self.srv_ok(i["domain"], i["ip"])
            chk("dns", "DNS answers for the domain controllers", "ok" if ok else "fail", "" if ok else "no SRV answer from this server")
            rc, o = self.sh(["samba-tool", "domain", "level", "show"], timeout=60)
            chk("level", "Domain answers to administration", "ok" if rc == 0 else "fail", "" if rc == 0 else o[-200:])
            rc, o = self.sh(["chronyc", "tracking"], timeout=10)
            m = re.search(r"System time\s*:\s*([\d.]+) seconds (fast|slow)", o)
            if m:
                off = float(m.group(1))
                chk("time", "Clock", "ok" if off < 1 else ("warn" if off < 60 else "fail"), f"{off:.3f}s off")
            else:
                chk("time", "Clock", "warn", "chrony is not answering")
            rc, o = self.sh(["ufw", "status"], timeout=10)
            chk("firewall", "Firewall is on", "ok" if "Status: active" in o else "warn", "" if "Status: active" in o else "off")
        try:
            crt = self.p(core.TLS_DIR + "/cert.pem").read_text()
            days = core.cert_days_left(crt)
            chk("ldaps", "LDAPS certificate", "ok" if days > 60 else ("warn" if days > 14 else "fail"), f"{days} days left")
        except (OSError, ValueError) as e:
            chk("ldaps", "LDAPS certificate", "fail", str(e)[:100])
        pol = self.policy_status() if self.p(core.KEY_DIR + "/obuntu-policy.pub").exists() else []
        for row in pol:
            if "serial" not in row:
                chk(f"policy-{row['scope']}", f"Policy '{row['scope']}'", "fail", row.get("error", ""))
            else:
                d = row["days_left"]
                chk(f"policy-{row['scope']}", f"Policy '{row['scope']}' (serial {row['serial']})",
                    "ok" if d > RENEW_WITHIN_DAYS else ("warn" if d >= 0 else "fail"),
                    f"{d} days left" + ("" if row["ok"] else "; signature does not verify" if "error" not in row else ""))
        bks = [b for b in self.backups() if b["name"].startswith("samba-backup")]
        if not bks:
            chk("backup", "Backup", "warn", "no backup yet: run one now")
        else:
            a = bks[0]["age_days"]
            chk("backup", "Backup", "ok" if a < 9 else "warn", f"last backup {a} days ago (copy it off this computer)")
        act = [t for t in self.token_list() if t["status"] == "active"]
        chk("codes", "Unused join codes", "ok" if len(act) < 4 else "warn", f"{len(act)} active")
        return checks
