"""Obuntu Enterprise: join a directory (AD / Samba AD, FreeIPA, LDAP) or a policy server.

Experimental. The flow is: validate the form -> pre-flight checks -> plan -> apply as root
(enterprise-apply, via pkexec) with backups and a receipt -> roll back on failure.

Design rules:
  * The root helper never trusts a plan file's commands: it rebuilds the steps from the
    validated parameters with the same code the GUI used to show the plan.
  * Secrets (join password, LDAP bind password) only travel on stdin and are never logged.
  * Local accounts are never touched; pre-flight refuses to join without a local admin.
  * AD logins start with ad_gpo_access_control = permissive unless the admin opts in.

Every path can be moved under a test root with OBUNTU_ENTERPRISE_ROOT; commands then only
get recorded, never run.
"""
from __future__ import annotations

import configparser
import dataclasses
import datetime as dt
import io
import ipaddress
import json
import os
import pathlib
import re
import shlex
import shutil
import socket
import ssl
import struct
import subprocess
import time
import uuid

from enterprise import policy as op

KINDS = {
    "ad": "Microsoft Active Directory / Samba AD",
    "ipa": "FreeIPA / Red Hat IdM",
    "ldap": "LDAP directory (OpenLDAP, 389-DS, LLDAP, Kanidm)",
    "policy": "Obuntu policy server only (no directory)",
    "obuntu": "Obuntu Directory (your organisation's own Samba AD)",
}
PACKAGES = {
    "ad": ["realmd", "sssd", "sssd-ad", "sssd-tools", "libnss-sss", "libpam-sss", "adcli",
           "samba-common-bin", "krb5-user"],
    "ipa": ["freeipa-client", "sssd-ipa", "libnss-sss", "libpam-sss"],
    "ldap": ["sssd", "sssd-ldap", "sssd-tools", "libnss-sss", "libpam-sss", "ldap-utils"],
    "policy": [],
    "obuntu": ["realmd", "sssd", "sssd-ad", "sssd-tools", "libnss-sss", "libpam-sss", "adcli",
               "samba-common-bin", "krb5-user", "smbclient"],
}
GPO_PREVIEW_PACKAGES = ["python3-samba"]
BACKUP_COMMON = [
    "/etc/sssd/sssd.conf", "/etc/krb5.conf", "/etc/nsswitch.conf",
    "/etc/pam.d/common-auth", "/etc/pam.d/common-account", "/etc/pam.d/common-session",
    "/etc/pam.d/common-session-noninteractive", "/etc/pam.d/common-password", "/etc/pam.d/greetd",
    "/var/lib/pam/seen", "/etc/hostname", "/etc/hosts",
    "/etc/sudoers.d/obuntu-enterprise", "/etc/polkit-1/rules.d/50-obuntu-enterprise-admins.rules",
    "/etc/obuntu/enterprise/state.json", "/etc/obuntu/enterprise/policy-source.json",
]
BACKUP_EXTRA = {
    "ad": ["/etc/samba/smb.conf", "/etc/krb5.keytab"],
    "ipa": ["/etc/ipa/default.conf", "/etc/krb5.keytab", "/etc/chrony/chrony.conf",
            "/etc/ssh/ssh_config", "/etc/ssh/sshd_config"],
    "ldap": ["/etc/obuntu/enterprise/ldap-ca.pem"],
    "policy": [],
    "obuntu": ["/etc/samba/smb.conf", "/etc/krb5.keytab", "/etc/systemd/resolved.conf.d/50-obuntu-directory.conf",
               "/etc/chrony/conf.d/50-obuntu-directory.conf", "/etc/obuntu/directory/org.json",
               "/etc/obuntu/directory/ca.pem"],
}
DIR_DNS = "/etc/systemd/resolved.conf.d/50-obuntu-directory.conf"
DIR_TIME = "/etc/chrony/conf.d/50-obuntu-directory.conf"
DIR_ORG = "/etc/obuntu/directory/org.json"
DIR_CA = "/etc/obuntu/directory/ca.pem"
STATE = "/etc/obuntu/enterprise/state.json"
SUDOERS = "/etc/sudoers.d/obuntu-enterprise"
POLKIT = "/etc/polkit-1/rules.d/50-obuntu-enterprise-admins.rules"
LDAP_CA = "/etc/obuntu/enterprise/ldap-ca.pem"
SSSD_CONF = "/etc/sssd/sssd.conf"
PAM_NEEDED = ("common-auth", "common-account", "common-session")

FQDN = re.compile(r"^(?=.{3,253}$)([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}$")
GROUP = re.compile(r"^[^\s,:\"'\\/@][^,:\"'\\/]{0,63}(@[A-Za-z0-9.-]+)?$|^[A-Za-z0-9.-]+\\[^,:\"'\\/]{1,63}$")
USERNAME = re.compile(r"^[A-Za-z0-9._$-]{1,64}(@[A-Za-z0-9.-]{1,253})?$")


class EnterpriseError(Exception):
    pass


# --------------------------------------------------------------------------- paths + runner


class Root:
    def __init__(self, root: str | os.PathLike | None = None):
        self.root = pathlib.Path(root or os.environ.get("OBUNTU_ENTERPRISE_ROOT") or "/")

    @property
    def is_real(self) -> bool:
        return str(self.root) == "/"

    def p(self, path: str) -> pathlib.Path:
        return self.root / path.lstrip("/")

    @property
    def receipts(self) -> pathlib.Path:
        return self.p("/var/lib/obuntu/enterprise/receipts")


def run(argv: list[str], stdin: str | None = None, timeout: int = 900, env: dict | None = None) -> tuple[int, str]:
    try:
        r = subprocess.run(argv, input=stdin, capture_output=True, text=True, timeout=timeout,
                           env=dict(os.environ, LC_ALL="C", DEBIAN_FRONTEND="noninteractive", **(env or {})))
        return r.returncode, (r.stdout + r.stderr).strip()
    except (OSError, subprocess.TimeoutExpired) as e:
        return 127, str(e)


# --------------------------------------------------------------------------- parameters


def _list(v) -> list[str]:
    if v is None:
        return []
    if isinstance(v, str):
        v = [x.strip() for x in re.split(r"[,;\n]", v)]
    return [x for x in v if x]


def validate_params(kind: str, p: dict) -> dict:
    """Normalise form/CLI values. Raises EnterpriseError with a readable message."""
    if kind not in KINDS:
        raise EnterpriseError(f"unknown kind {kind!r}")
    out: dict = {"kind": kind}
    errs: list[str] = []

    def need(key, rx=None, msg=None, lower=False):
        v = str(p.get(key) or "").strip()
        v = v.lower() if lower else v
        if not v or (rx and not rx.match(v)):
            errs.append(msg or f"{key} is required")
        out[key] = v
        return v

    def groups(key):
        vals = _list(p.get(key))
        for g in vals:
            if not GROUP.match(g):
                errs.append(f"{key}: {g!r} is not a group name")
        out[key] = vals

    if kind == "ad":
        need("domain", FQDN, "domain must look like corp.example.com", lower=True)
        need("admin_user", USERNAME, "admin user must be a user name like Administrator")
        out["ou"] = str(p.get("ou") or "").strip()
        if out["ou"] and not re.fullmatch(r"(OU|CN|DC)=[^,=]+(,(OU|CN|DC)=[^,=]+)*", out["ou"], re.I):
            errs.append("OU must look like OU=Laptops,DC=corp,DC=example,DC=com")
        cn = str(p.get("computer_name") or "").strip()
        if cn and not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9-]{0,14}", cn):
            errs.append("computer name: up to 15 letters, digits or '-' (Windows NetBIOS limit)")
        out["computer_name"] = cn
        out["membership"] = p.get("membership") or "samba"
        if out["membership"] not in ("samba", "adcli"):
            errs.append("membership must be samba or adcli")
        groups("login_groups")
        groups("admin_groups")
        out["gpo_enforce"] = bool(p.get("gpo_enforce"))
        out["fq_names"] = bool(p.get("fq_names"))
        out["gpo_preview"] = bool(p.get("gpo_preview")) and out["membership"] == "samba"
    elif kind == "obuntu":
        need("domain", FQDN, "domain must look like corp.example", lower=True)
        need("dc", FQDN, "the directory server must be a full name like dc1.corp.example", lower=True)
        ip = str(p.get("dc_ip") or "").strip()
        if ip:
            try:
                ipaddress.ip_address(ip)
            except ValueError:
                errs.append("the server address is not an IP address")
        out["dc_ip"] = ip
        need("admin_user", re.compile(r"^[A-Za-z0-9._-]{1,64}$"), "the join account is not valid")
        cn = str(p.get("computer_name") or "").strip()
        if cn and not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9-]{0,14}", cn):
            errs.append("computer name: up to 15 letters, digits or '-'")
        out["computer_name"] = cn
        out.update(ou="", membership="samba", gpo_enforce=False, fq_names=False, gpo_preview=False)
        out["login_groups"] = _list(p["login_groups"]) if p.get("login_groups") is not None else ["Obuntu Users"]
        out["admin_groups"] = _list(p["admin_groups"]) if p.get("admin_groups") is not None else ["Obuntu Admins"]
        for g in out["login_groups"] + out["admin_groups"]:
            if not GROUP.match(g):
                errs.append(f"{g!r} is not a group name")
        code = str(p.get("code") or "").strip()
        if code:
            try:
                op.key_fingerprint(code)
            except op.PolicyError:
                errs.append("the organisation key in the code is not valid")
        out["code"] = code
        out["host_groups"] = [g for g in _list(p.get("host_groups")) if re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_-]{0,62}", g)]
    elif kind == "ipa":
        need("domain", FQDN, "domain must look like ipa.example.com", lower=True)
        need("principal", USERNAME, "principal must be a user like admin")
        out["server"] = str(p.get("server") or "").strip().lower()
        if out["server"] and not FQDN.match(out["server"]):
            errs.append("server must be a host name")
        out["realm"] = str(p.get("realm") or "").strip().upper() or out["domain"].upper()
        host = str(p.get("hostname") or "").strip().lower()
        if host and not FQDN.match(host):
            errs.append("hostname must be a full name like pc1.ipa.example.com")
        out["hostname"] = host
        groups("admin_groups")
    elif kind == "ldap":
        uri = need("uri", re.compile(r"^ldaps?://[A-Za-z0-9.-]+(:\d{1,5})?/?$"), "URI must be ldaps://host or ldap://host")
        out["starttls"] = bool(p.get("starttls"))
        if uri.startswith("ldap://") and not out["starttls"]:
            errs.append("plain ldap:// needs StartTLS: cleartext directory logins are refused")
        need("base_dn", re.compile(r"^[A-Za-z]+=[^,=]+(,[A-Za-z]+=[^,=]+)*$"), "base DN must look like dc=example,dc=com")
        ca = need("ca_file", None, "the directory's CA certificate file is required")
        if ca and not ca.startswith("/"):
            errs.append("CA file must be an absolute path")
        out["bind_dn"] = str(p.get("bind_dn") or "").strip()
        if out["bind_dn"] and not re.fullmatch(r"[A-Za-z]+=[^,=]+(,[A-Za-z]+=[^,=]+)*", out["bind_dn"]):
            errs.append("bind DN must look like uid=reader,ou=services,dc=example,dc=com")
        groups("login_groups")
        groups("admin_groups")
    elif kind == "policy":
        url = str(p.get("url") or "").strip()
        if url and not re.fullmatch(r"https://[^\s]+", url):
            errs.append("policy URL must be https://")
        out["url"] = url
        code = str(p.get("code") or "").strip()
        try:
            out["fingerprint"] = op.key_fingerprint(code)
        except op.PolicyError:
            errs.append("enrolment code must be the organisation's policy key (starts with RW...)")
        out["code"] = code
        need("org", re.compile(r"^.{1,80}$"), "organisation name is required")
        out["host_groups"] = [g for g in _list(p.get("host_groups")) if re.fullmatch(r"[A-Za-z0-9._-]{1,64}", g)]
    out["org"] = str(p.get("org") or out.get("domain") or "").strip()[:80]
    if errs:
        raise EnterpriseError("; ".join(errs))
    return out


def needs_secret(params: dict) -> bool:
    return params["kind"] in ("ad", "ipa", "obuntu") or (params["kind"] == "ldap" and bool(params.get("bind_dn")))


# --------------------------------------------------------------------------- probes (pre-flight)


def srv_lookup(name: str) -> list[tuple[str, int]]:
    """SRV targets as (host, port), sorted by priority. Uses resolvectl, dig or host (whichever exists)."""
    cmds = [["resolvectl", "query", "--legend=no", "-t", "SRV", name], ["dig", "+short", "SRV", name],
            ["host", "-t", "SRV", name]]
    for argv in cmds:
        if not shutil.which(argv[0]):
            continue
        rc, out = run(argv, timeout=10)
        recs = parse_srv(out)
        if recs:
            return recs
    return []


def parse_srv(text: str) -> list[tuple[str, int]]:
    recs = []
    for m in re.finditer(r"(\d+)\s+(\d+)\s+(\d+)\s+([A-Za-z0-9.-]+?)\.?(?:\s|$)", text):
        recs.append((int(m.group(1)), -int(m.group(2)), m.group(4).lower(), int(m.group(3))))
    return [(h, port) for _, _, h, port in sorted(set(recs)) if h and h != "."]


def tcp_ok(host: str, port: int, timeout: float = 3.0) -> bool:
    try:
        with socket.create_connection((host, port), timeout=timeout):
            return True
    except OSError:
        return False


NTP_EPOCH = 2208988800


def sntp_offset(host: str, timeout: float = 2.0) -> float | None:
    """Clock offset in seconds against an NTP server (AD DCs serve NTP). None if no answer."""
    pkt = b"\x23" + 47 * b"\0"       # LI=0, VN=4, Mode=3 (client)
    try:
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
            s.settimeout(timeout)
            t0 = time.time()
            s.sendto(pkt, (host, 123))
            data, _ = s.recvfrom(512)
            t3 = time.time()
    except OSError:
        return None
    return parse_sntp(data, t0, t3)


def parse_sntp(data: bytes, t0: float, t3: float) -> float | None:
    if len(data) < 48:
        return None
    def ts(off):
        sec, frac = struct.unpack("!II", data[off:off + 8])
        return sec - NTP_EPOCH + frac / 2 ** 32
    t1, t2 = ts(32), ts(40)
    if t1 <= 0 or t2 <= 0:
        return None
    return ((t1 - t0) + (t2 - t3)) / 2


STARTTLS = bytes.fromhex("301d02010177188016") + b"1.3.6.1.4.1.1466.20037"


def ldap_tls_check(uri: str, starttls: bool, ca_file: str, timeout: float = 5.0) -> tuple[bool, str]:
    """Connect and verify the server certificate against the given CA (LDAPS or StartTLS)."""
    m = re.match(r"^ldaps?://([^:/]+)(?::(\d+))?", uri)
    if not m:
        return False, "bad URI"
    host = m.group(1)
    port = int(m.group(2) or (636 if uri.startswith("ldaps://") else 389))
    try:
        ctx = ssl.create_default_context(cafile=ca_file)
    except (OSError, ssl.SSLError) as e:
        return False, f"cannot read CA file: {e}"
    try:
        raw = socket.create_connection((host, port), timeout=timeout)
    except OSError as e:
        return False, f"cannot reach {host}:{port}: {e}"
    try:
        if starttls:
            raw.sendall(STARTTLS)
            resp = raw.recv(256)
            # ExtendedResponse: ... 0x78 len 0x0a 0x01 <resultCode>
            i = resp.find(b"\x78")
            if i < 0 or resp.find(b"\x0a\x01\x00", i) < 0:
                return False, "server refused StartTLS"
        with ctx.wrap_socket(raw, server_hostname=host) as tls:
            cert = tls.getpeercert()
            return True, f"{tls.version()} certificate for {dict(x[0] for x in cert.get('subject', ())).get('commonName', host)} verified"
    except (OSError, ssl.SSLError) as e:
        return False, f"TLS failed: {e}"
    finally:
        try:
            raw.close()
        except OSError:
            pass


# --------------------------------------------------------------------------- PAM / local admin


def pam_includes(root: Root, name: str, seen: set | None = None) -> set[str]:
    """All PAM files reachable from /etc/pam.d/<name> through @include / include / substack."""
    seen = seen if seen is not None else set()
    if name in seen:
        return seen
    seen.add(name)
    try:
        text = root.p(f"/etc/pam.d/{name}").read_text()
    except OSError:
        return seen
    for ln in text.splitlines():
        ln = ln.split("#", 1)[0].strip()
        m = re.match(r"^@include\s+(\S+)", ln) or re.match(r"^-?\w+\s+(?:include|substack)\s+(\S+)", ln)
        if m:
            pam_includes(root, m.group(1), seen)
    return seen


def greetd_pam(root: Root) -> dict:
    if not root.p("/etc/pam.d/greetd").exists():
        return {"ok": False, "exists": False, "missing": list(PAM_NEEDED)}
    reach = pam_includes(root, "greetd")
    missing = [x for x in PAM_NEEDED if x not in reach]
    return {"ok": not missing, "exists": True, "missing": missing}


def greetd_pam_fixed(text: str, missing: list[str]) -> str:
    """Add the missing common-* includes in the right PAM type order, keeping every existing line."""
    add = {"common-auth": "@include common-auth", "common-account": "@include common-account",
           "common-session": "@include common-session"}
    lines = text.rstrip("\n").split("\n")
    if lines and lines[0].startswith("#%PAM"):
        head, body = lines[:1], lines[1:]
    else:
        head, body = ["#%PAM-1.0"], lines
    first = [add[m] for m in ("common-auth", "common-account") if m in missing]
    last = [add["common-session"]] if "common-session" in missing else []
    return "\n".join(head + ["# Added by obuntu-enterprise so directory users can sign in"] + first + body
                     + last) + "\n"


def local_admins(root: Root) -> list[str]:
    """Local (in /etc/passwd) human users in the sudo or admin group."""
    try:
        users = {ln.split(":")[0]: ln.split(":") for ln in root.p("/etc/passwd").read_text().splitlines() if ln.count(":") >= 6}
        groups = [ln.split(":") for ln in root.p("/etc/group").read_text().splitlines() if ln.count(":") >= 3]
    except OSError:
        return []
    out = []
    for g in groups:
        if g[0] in ("sudo", "admin"):
            for u in filter(None, g[3].split(",")):
                f = users.get(u)
                if f and f[2].isdigit() and 1000 <= int(f[2]) < 60000 and u not in out:
                    out.append(u)
    for u, f in users.items():                       # primary group sudo (rare)
        if f[2].isdigit() and 1000 <= int(f[2]) < 60000 and any(g[0] == "sudo" and g[2] == f[3] for g in groups) and u not in out:
            out.append(u)
    return out


def current_join(root: Root) -> dict:
    st = op.read_json(root.p(STATE), {}) or {}
    if not st and root.is_real and shutil.which("realm"):
        rc, out = run(["realm", "list", "--name-only"], timeout=20)
        if rc == 0 and out.strip():
            st = {"kind": "ad", "domain": out.split()[0], "external": True}
    return st


# --------------------------------------------------------------------------- pre-flight


@dataclasses.dataclass
class Probes:
    srv: object = srv_lookup
    tcp: object = tcp_ok
    ntp: object = sntp_offset
    tls: object = ldap_tls_check
    which: object = shutil.which
    hostname: object = socket.gethostname
    fetch: object = op.fetch
    ntp_synced: object = None

    def synced(self) -> bool | None:
        if self.ntp_synced is not None:
            return self.ntp_synced()
        rc, out = run(["timedatectl", "show", "-p", "NTPSynchronized", "--value"], timeout=5)
        return None if rc else out.strip() == "yes"


def _chk(cid, label, status, detail=""):
    return {"id": cid, "label": label, "status": status, "detail": detail}


def preflight(params: dict, root: Root | None = None, probes: Probes | None = None) -> list[dict]:
    """Read-only checks. status: ok | warn | fail. Any fail blocks the join."""
    root = root or Root()
    pr = probes or Probes()
    kind = params["kind"]
    checks = []
    admins = local_admins(root)
    checks.append(_chk("local-admin", "A local administrator stays available",
                       "ok" if admins else "fail",
                       ", ".join(admins) if admins else "no local user is in the sudo group: create one first, "
                       "or a directory outage could lock everyone out"))
    cur = current_join(root)
    if cur:
        checks.append(_chk("not-joined", "Not already joined", "fail",
                           f"already joined to {cur.get('domain') or cur.get('org')}; leave first"))
    if kind == "policy":
        return checks + _preflight_policy(params, pr)
    if kind == "obuntu":
        return checks + _preflight_obuntu(params, pr, root)
    host = pr.hostname().split(".")[0]
    hn_ok = re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9-]*", host) and host.lower() not in ("localhost", "ubuntu", "obuntu")
    if kind == "ad":
        name = params.get("computer_name") or host
        status = "ok" if hn_ok and len(name) <= 15 else ("warn" if hn_ok else "fail")
        checks.append(_chk("hostname", "Computer name", status,
                           f"{name}" + ("" if len(name) <= 15 else " is longer than 15 characters: set a computer name")
                           + ("" if hn_ok else " (pick a unique name, not localhost/ubuntu)")))
    else:
        checks.append(_chk("hostname", "Computer name", "ok" if hn_ok else "warn", host))
    if kind in ("ad", "ipa"):
        dom = params["domain"]
        name = f"_ldap._tcp.dc._msdcs.{dom}" if kind == "ad" else f"_ldap._tcp.{dom}"
        dcs = pr.srv(name)
        if kind == "ipa" and params.get("server"):
            dcs = [(params["server"], 389)] + [d for d in dcs if d[0] != params["server"]]
        checks.append(_chk("dns-srv", f"DNS finds the {'domain controllers' if kind == 'ad' else 'IPA servers'}",
                           "ok" if dcs else "fail",
                           ", ".join(h for h, _ in dcs[:3]) if dcs else
                           f"no {name} SRV record: is this PC using the domain's DNS server?"))
        if dcs:
            dc = dcs[0][0]
            ports = [88, 389, 445, 464] if kind == "ad" else [88, 389, 443, 464]
            if kind == "ad" and params.get("membership") == "adcli":
                ports.remove(445)
            closed = [p for p in ports if not pr.tcp(dc, p)]
            checks.append(_chk("ports", f"Ports open on {dc}", "fail" if 88 in closed or 389 in closed else
                               ("warn" if closed else "ok"),
                               "all reachable" if not closed else "closed: " + ", ".join(map(str, closed))))
            off = pr.ntp(dc)
            if off is not None:
                checks.append(_chk("clock", "Clock matches the directory (Kerberos allows 5 minutes)",
                                   "ok" if abs(off) < 120 else ("warn" if abs(off) < 300 else "fail"),
                                   f"offset {off:+.1f}s"))
            else:
                s = pr.synced()
                checks.append(_chk("clock", "Clock is synchronised", "ok" if s else "warn",
                                   "NTP synchronised (the DC did not answer NTP)" if s else
                                   "could not compare with the directory and NTP is not synchronised"))
        if kind == "ad" and pr.which("realm"):
            rc, out = run(["realm", "discover", dom], timeout=30)
            checks.append(_chk("discover", "realm discover", "ok" if rc == 0 else "warn",
                               " ".join(out.split())[:200] if out else f"exit {rc}"))
    if kind == "ldap":
        ca = root.p(params["ca_file"])
        if not ca.is_file():
            checks.append(_chk("ca", "CA certificate", "fail", f"{params['ca_file']} not found"))
        else:
            ok, detail = pr.tls(params["uri"], params["starttls"], str(ca))
            checks.append(_chk("tls", "Encrypted connection to the directory", "ok" if ok else "fail", detail))
        if root.p(SSSD_CONF).exists():
            checks.append(_chk("sssd", "SSSD not already configured", "fail",
                               f"{SSSD_CONF} exists; remove the old directory setup first"))
    pam = greetd_pam(root)
    checks.append(_chk("pam-greetd", "Login screen can authenticate directory users",
                       "ok" if pam["ok"] else "warn",
                       "greetd PAM includes common-auth/account/session" if pam["ok"] else
                       "will add: " + ", ".join(pam["missing"])))
    return checks


def _preflight_obuntu(params: dict, pr: Probes, root: Root) -> list[dict]:
    """The PC is not using the directory's DNS yet (the join sets that up), so check the server by name or address."""
    host = pr.hostname().split(".")[0]
    name = params.get("computer_name") or host
    hn_ok = re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9-]*", host) and host.lower() not in ("localhost", "ubuntu", "obuntu")
    out = [_chk("hostname", "Computer name", "ok" if hn_ok and len(name) <= 15 else "warn",
                f"{name}" + ("" if len(name) <= 15 else " is longer than 15 characters: set a computer name")
                + ("" if hn_ok else " (pick a unique name, not localhost/ubuntu)"))]
    target = params.get("dc_ip") or params["dc"]
    closed = [p for p in (88, 389, 445, 464) if not pr.tcp(target, p)]
    out.append(_chk("ports", f"The directory server answers ({target})",
                    "fail" if closed else "ok", "closed: " + ", ".join(map(str, closed)) if closed else "all ports reachable"))
    if not closed:
        off = pr.ntp(target)
        if off is not None:
            out.append(_chk("clock", "Clock matches the directory (Kerberos allows 5 minutes)",
                            "ok" if abs(off) < 120 else ("warn" if abs(off) < 300 else "fail"), f"offset {off:+.1f}s"))
    if not params.get("dc_ip"):
        dcs = pr.srv(f"_ldap._tcp.dc._msdcs.{params['domain']}")
        out.append(_chk("dns-srv", "DNS finds the directory", "ok" if dcs else "fail",
                        ", ".join(h for h, _ in dcs[:3]) if dcs else
                        "no SRV record: use a join code that carries the server address, or point this PC's DNS at the server"))
    pam = greetd_pam(root)
    out.append(_chk("pam-greetd", "Login screen can authenticate directory users", "ok" if pam["ok"] else "warn",
                    "greetd PAM includes common-auth/account/session" if pam["ok"] else "will add: " + ", ".join(pam["missing"])))
    return out


def _preflight_policy(params: dict, pr: Probes) -> list[dict]:
    out = [_chk("key", "Organisation key", "ok", params["fingerprint"])]
    if not params.get("url"):
        out.append(_chk("url", "Policy URL", "warn", "none: policies can only be imported from files"))
        return out
    try:
        raw = pr.fetch(params["url"])
        sig = pr.fetch(params["url"] + ".minisig", 4096).decode("ascii", "replace")
        info = op.verify_signature(raw, sig, [params["code"]])
        pol, warns = op.validate(op.parse_bundle(raw, params["url"]), op.now_utc())
        out.append(_chk("bundle", "Policy downloads and its signature is valid", "ok",
                        f"{pol['org']} serial {pol['serial']}, key {info['key_id']}, expires {pol['expires']}"))
        if pol["org"] != params["org"]:
            out.append(_chk("org", "Organisation name matches the policy", "fail",
                            f"policy says {pol['org']!r}"))
    except (OSError, op.PolicyError) as e:
        out.append(_chk("bundle", "Policy downloads and its signature is valid", "fail", str(e)))
    return out


# --------------------------------------------------------------------------- the plan


@dataclasses.dataclass
class Step:
    id: str
    label: str
    argv: list = dataclasses.field(default_factory=list)
    func: str = ""                 # name of an in-process step (see Applier)
    secret: bool = False           # feed the secret on stdin
    optional: bool = False         # failure only warns
    env: dict = dataclasses.field(default_factory=dict)
    show: str = ""                 # what to print instead of argv (long wrappers)

    def describe(self) -> str:
        what = self.show or (shlex.join(self.argv) if self.argv else f"[{self.func}]")
        return f"{self.label}: {what}" + ("  (password on stdin)" if self.secret else "") + \
            ("  (optional)" if self.optional else "")


def missing_packages(pkgs: list[str], root: Root) -> list[str]:
    if not pkgs:
        return []
    if not root.is_real:
        return list(pkgs)
    rc, out = run(["dpkg-query", "-W", "-f", "${Package} ${db:Status-Status}\n", *pkgs], timeout=30)
    installed = {ln.split()[0] for ln in out.splitlines() if ln.endswith(" installed")}
    return [p for p in pkgs if p not in installed]


IPA_WRAPPER = ("import runpy,shutil,sys\n"
               "pw=sys.stdin.readline().rstrip('\\n')\n"
               "sys.argv=['ipa-client-install']+sys.argv[1:]+['--password='+pw]\n"
               "runpy.run_path(shutil.which('ipa-client-install'),run_name='__main__')\n")


def build_steps(params: dict, root: Root | None = None) -> list[Step]:
    """The exact steps the root helper will run, in order."""
    root = root or Root()
    k = params["kind"]
    steps: list[Step] = []
    pkgs = PACKAGES[k] + (GPO_PREVIEW_PACKAGES if params.get("gpo_preview") else [])
    miss = missing_packages(pkgs, root)
    if miss:
        steps.append(Step("packages", "Install directory packages",
                          ["apt-get", "-o", "DPkg::Lock::Timeout=300", "install", "-y", "--no-install-recommends", *miss]))
    if k == "obuntu":
        steps.append(Step("dns", "Use the directory's DNS for the domain only", func="dir_dns"))
        steps.append(Step("dns-restart", "Reload DNS settings", ["systemctl", "restart", "systemd-resolved"], optional=True))
        steps.append(Step("time", "Take the time from the directory (Kerberos needs a matching clock)", func="dir_time"))
        steps.append(Step("time-restart", "Restart time sync", ["systemctl", "restart", "chrony"], optional=True))
    if k in ("ad", "obuntu"):
        if params.get("computer_name") and params["computer_name"].lower() != socket.gethostname().split(".")[0].lower():
            steps.append(Step("hostname", "Set the computer name", ["hostnamectl", "set-hostname",
                                                                     params["computer_name"].lower()]))
        argv = ["realm", "join", "--verbose", f"--membership-software={params['membership']}",
                "--client-software=sssd", "--server-software=active-directory", f"--user={params['admin_user']}"]
        if params.get("ou"):
            argv.append(f"--computer-ou={params['ou']}")
        if params.get("computer_name"):
            argv.append(f"--computer-name={params['computer_name'].upper()}")
        steps.append(Step("join", f"Join {params['domain']}", argv + [params["domain"]], secret=True))
        steps.append(Step("sssd", "Tune SSSD (home folders, offline login, GPO login rights)", func="sssd_ad"))
        steps.append(Step("permit", "Allow directory sign-in",
                          ["realm", "permit", "-g", *params["login_groups"]] if params["login_groups"]
                          else ["realm", "permit", "--all"]))
        if k == "obuntu":
            steps.append(Step("dir-org", "Read the organisation's key and CA from the directory, and trust the key",
                              func="dir_org"))
            steps.append(Step("dir-policy", "Download, verify and apply the organisation policy",
                              ["obuntu-policy", "sync"], optional=True))
            steps.append(Step("dir-timer", "Refresh the policy every hour",
                              ["systemctl", "enable", "--now", "obuntu-policy.timer"], optional=True))
    elif k == "ipa":
        if params.get("hostname"):
            steps.append(Step("hostname", "Set the full computer name", ["hostnamectl", "set-hostname",
                                                                         params["hostname"]]))
        argv = ["setsid", "-w", "python3", "-I", "-c", IPA_WRAPPER, "--unattended", "--mkhomedir",
                f"--domain={params['domain']}", f"--realm={params['realm']}", f"--principal={params['principal']}"]
        if params.get("server"):
            argv.append(f"--server={params['server']}")
        if params.get("hostname"):
            argv.append(f"--hostname={params['hostname']}")
        steps.append(Step("join", f"Enrol in {params['domain']}", argv, secret=True,
                          show="ipa-client-install " + " ".join(argv[6:]) + " (password handed over in-process)"))
    elif k == "ldap":
        steps.append(Step("ca", "Install the directory CA certificate", func="ldap_ca"))
        steps.append(Step("sssd", "Write the SSSD LDAP configuration", func="sssd_ldap", secret=bool(params.get("bind_dn"))))
        steps.append(Step("sssd-enable", "Start SSSD", ["systemctl", "enable", "--now", "sssd"]))
    elif k == "policy":
        cmd = ["obuntu-policy", "configure", f"--org={params['org']}", f"--pubkey={params['code']}"]
        if params.get("url"):
            cmd.append(f"--url={params['url']}")
        cmd += [f"--host-group={g}" for g in params.get("host_groups", [])]
        steps.append(Step("configure", "Trust the organisation's policy key", cmd))
        if params.get("url"):
            steps.append(Step("sync", "Download, verify and apply the policy", ["obuntu-policy", "sync"]))
            steps.append(Step("timer", "Refresh the policy every hour",
                              ["systemctl", "enable", "--now", "obuntu-policy.timer"], optional=True))
    if k in ("ad", "ipa", "ldap", "obuntu"):
        if params.get("admin_groups"):
            steps.append(Step("admins", "Make directory admin groups local administrators", func="admins"))
        pam = ["pam-auth-update", "--enable", "sss", "mkhomedir"]
        if k in ("ad", "obuntu", "ipa"):
            # libpam-krb5's profile puts pam_krb5 ahead of pam_sss, and a success there skips SSSD completely: SSSD then
            # never sees the password, never caches it, and a PC that is off the network cannot sign anyone in.
            # `--disable` (not `--remove`, which only filters one run) keeps it out for good; SSSD does the Kerberos.
            pam = ["pam-auth-update", "--disable", "krb5", "--enable", "sss", "mkhomedir"]
        steps.append(Step("pam", "Turn on directory sign-in and home folders" +
                          (" (SSSD handles Kerberos, so it can cache passwords for offline sign-in)" if "--disable" in pam else ""),
                          pam))
        steps.append(Step("greetd", "Let the login screen sign in directory users", func="greetd_pam"))
        steps.append(Step("restart", "Restart SSSD", ["systemctl", "restart", "sssd"]))
        steps.append(Step("verify", "Check the directory answers", func="verify"))
    if params.get("gpo_preview"):
        steps.append(Step("gpo", "Group Policy preview (report only)", ["samba-gpupdate", "--rsop"], optional=True))
    steps.append(Step("state", "Record the join", func="state"))
    return steps


def touched_files(params: dict) -> list[str]:
    return BACKUP_COMMON + BACKUP_EXTRA[params["kind"]]


def plan_text(params: dict, checks: list[dict], steps: list[Step]) -> str:
    lines = [f"Join: {KINDS[params['kind']]}"]
    for key in ("domain", "dc", "dc_ip", "realm", "server", "uri", "base_dn", "url", "org", "ou", "computer_name", "hostname"):
        if params.get(key):
            lines.append(f"  {key:<14}{params[key]}")
    if params["kind"] in ("ad", "obuntu"):
        lines.append(f"  {'sign-in':<14}{', '.join(params['login_groups']) or 'all domain users (realm permit --all)'}")
        lines.append(f"  {'GPO rights':<14}{'enforcing' if params['gpo_enforce'] else 'permissive (logged, not enforced)'}")
    if params.get("admin_groups"):
        lines.append(f"  {'admins':<14}{', '.join(params['admin_groups'])} (sudo + polkit)")
    lines.append("")
    lines.append("Pre-flight:")
    for c in checks:
        mark = {"ok": "ok  ", "warn": "warn", "fail": "FAIL"}[c["status"]]
        lines.append(f"  [{mark}] {c['label']}" + (f": {c['detail']}" if c["detail"] else ""))
    lines.append("")
    lines.append("Steps (as root, one admin password prompt):")
    for i, s in enumerate(steps, 1):
        lines.append(f"  {i:>2}. {s.describe()}")
    lines.append("")
    lines.append("Backed up first (receipt in /var/lib/obuntu/enterprise/receipts/):")
    lines.append("  " + ", ".join(touched_files(params)))
    lines.append("On any failure the join is undone and these files are restored. Local accounts are not changed.")
    return "\n".join(lines)


# --------------------------------------------------------------------------- config writers (pure)


def sssd_ad_tune(text: str, params: dict) -> str:
    cp = configparser.RawConfigParser()
    cp.optionxform = str
    cp.read_string(text)
    sec = f"domain/{params['domain']}"
    if not cp.has_section(sec):
        found = [s for s in cp.sections() if s.startswith("domain/")]
        if not found:
            raise EnterpriseError("sssd.conf has no domain section after the join")
        sec = found[0]
    cp.set(sec, "use_fully_qualified_names", "True" if params.get("fq_names") else "False")
    cp.set(sec, "fallback_homedir", "/home/%u@%d" if params.get("fq_names") else "/home/%u")
    cp.set(sec, "default_shell", "/bin/bash")
    cp.set(sec, "cache_credentials", "True")
    cp.set(sec, "ad_gpo_access_control", "enforcing" if params.get("gpo_enforce") else "permissive")
    buf = io.StringIO()
    cp.write(buf)
    return "# Joined by obuntu-enterprise; tuned for Obuntu.\n" + buf.getvalue()


def sssd_ldap_conf(params: dict, bind_pw: str = "") -> str:
    lines = [
        "# Written by obuntu-enterprise (LDAP). TLS is required.",
        "[sssd]", "services = nss, pam", "domains = obuntu-ldap", "",
        "[domain/obuntu-ldap]",
        "id_provider = ldap", "auth_provider = ldap", "chpass_provider = ldap",
        f"ldap_uri = {params['uri']}", f"ldap_search_base = {params['base_dn']}",
        f"ldap_tls_cacert = {LDAP_CA}", "ldap_tls_reqcert = demand",
        f"ldap_id_use_start_tls = {'True' if params.get('starttls') else 'False'}",
        "cache_credentials = True", "enumerate = False",
        "fallback_homedir = /home/%u", "default_shell = /bin/bash",
    ]
    if params.get("bind_dn"):
        lines += [f"ldap_default_bind_dn = {params['bind_dn']}", "ldap_default_authtok_type = password",
                  f"ldap_default_authtok = {bind_pw}"]
    if params.get("login_groups"):
        lines += ["access_provider = simple", "simple_allow_groups = " + ", ".join(params["login_groups"])]
    else:
        lines += ["access_provider = permit"]
    return "\n".join(lines) + "\n"


def sudoers_text(groups: list[str]) -> str:
    out = ["# Directory groups that may administer this computer (obuntu-enterprise)."]
    for g in groups:
        esc = re.sub(r"([\\ ,:=])", r"\\\1", g)
        out.append(f"%{esc} ALL=(ALL:ALL) ALL")
    return "\n".join(out) + "\n"


def polkit_text(groups: list[str]) -> str:
    return ("// Directory groups that count as administrators for polkit (obuntu-enterprise).\n"
            "polkit.addAdminRule(function(action, subject) {\n"
            f"    var groups = {json.dumps(groups)};\n"
            "    for (var i = 0; i < groups.length; i++) {\n"
            "        if (subject.isInGroup(groups[i])) return [\"unix-group:\" + groups[i]];\n"
            "    }\n"
            "    return null;\n"
            "});\n")


# --------------------------------------------------------------------------- apply (root)


class Applier:
    """Runs a plan as root with backups; rolls back on failure. Use dry_run to only list."""

    def __init__(self, params: dict, secret: str = "", root: Root | None = None, dry_run: bool = True,
                 runner=None, log=print):
        self.params = params
        self.secret = secret
        self.root = root or Root()
        self.dry_run = dry_run
        self.log = log
        self.runner = runner or (run if self.root.is_real else (lambda argv, **kw: (0, "not run: test root")))
        rid = dt.datetime.now(dt.timezone.utc).strftime("%Y%m%dT%H%M%S.%fZ") + "-" + uuid.uuid4().hex[:6]
        self.receipt = {"id": rid, "kind": params["kind"], "params": params, "files": [], "steps": [], "ok": None}
        self.dir = self.root.receipts / rid
        self.joined = False
        self.old_hostname = socket.gethostname()
        self.renamed = False

    # -- files
    def backup_all(self):
        for path in touched_files(self.params):
            src = self.root.p(path)
            entry = {"path": path, "existed": src.exists()}
            if src.exists() and not self.dry_run:
                dst = self.dir / "files" / path.lstrip("/")
                dst.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
                shutil.copy2(src, dst)
                st = src.stat()
                entry.update(mode=st.st_mode & 0o7777, uid=st.st_uid, gid=st.st_gid)
            self.receipt["files"].append(entry)

    def write(self, path: str, content: str, mode: int = 0o644):
        if self.dry_run:
            return
        op.atomic_write(self.root.p(path), content, mode)

    def restore(self) -> list[str]:
        out = []
        for f in self.receipt["files"]:
            p = self.root.p(f["path"])
            if f["existed"]:
                src = self.dir / "files" / f["path"].lstrip("/")
                if src.exists():
                    p.parent.mkdir(parents=True, exist_ok=True)
                    shutil.copy2(src, p)
                    os.chmod(p, f.get("mode", 0o644))
                    if os.geteuid() == 0 and "uid" in f:
                        os.chown(p, f["uid"], f["gid"])
                    out.append(f"restored {f['path']}")
            elif p.exists():
                p.unlink()
                out.append(f"removed {f['path']}")
        return out

    # -- in-process steps
    def f_sssd_ad(self):
        p = self.root.p(SSSD_CONF)
        if self.dry_run:
            return
        self.write(SSSD_CONF, sssd_ad_tune(p.read_text(), self.params), 0o600)

    def f_dir_dns(self):
        if not self.params.get("dc_ip"):
            return
        self.write(DIR_DNS, f"# obuntu-enterprise: the directory answers for its own domain only\n[Resolve]\n"
                            f"DNS={self.params['dc_ip']}\nDomains=~{self.params['domain']}\n")

    def f_dir_time(self):
        self.write(DIR_TIME, f"# obuntu-enterprise: Kerberos needs the directory's clock\nserver {self.params['dc']} iburst\n")

    def f_dir_org(self):
        if not self.root.is_real:
            return
        from directory import client
        info = client.fetch_org(self.params["dc"], self.params["domain"])
        if self.params.get("code") and self.params["code"] != info["pubkey"]:
            raise EnterpriseError("the organisation key in the join code differs from the one the directory publishes")
        self.params["org"] = info["org"] or self.params.get("org") or self.params["domain"]
        self.params["key_fingerprint"] = info["fingerprint"]
        self.params["key_pinned_by_code"] = bool(self.params.get("code"))
        cfg = {"org": self.params["org"], "url": "", "pubkeys": [info["pubkey"]],
               "host_groups": self.params.get("host_groups", []),
               "directory": client.directory_cfg(self.params["dc"], self.params["domain"])}
        self.write("/etc/obuntu/enterprise/policy-source.json", op.dumps(cfg))
        self.write(DIR_ORG, op.dumps({"org": info["org"], "domain": info["domain"], "fingerprint": info["fingerprint"]}))
        if info["ca"].startswith("-----BEGIN CERTIFICATE-----"):
            self.write(DIR_CA, info["ca"])

    def f_ldap_ca(self):
        src = pathlib.Path(self.params["ca_file"]) if self.root.is_real else self.root.p(self.params["ca_file"])
        pem = src.read_text()
        if "-----BEGIN CERTIFICATE-----" not in pem:
            raise EnterpriseError("CA file is not a PEM certificate")
        self.write(LDAP_CA, pem, 0o644)

    def f_sssd_ldap(self):
        self.write(SSSD_CONF, sssd_ldap_conf(self.params, self.secret if self.params.get("bind_dn") else ""), 0o600)

    def f_admins(self):
        groups = self.params["admin_groups"]
        text = sudoers_text(groups)
        if not self.dry_run:
            tmp = self.root.p(SUDOERS + ".new")
            op.atomic_write(tmp, text, 0o440)
            if self.root.is_real:
                rc, out = run(["visudo", "-cf", str(tmp)])
                if rc:
                    tmp.unlink(missing_ok=True)
                    raise EnterpriseError(f"sudoers check failed: {out}")
            os.replace(tmp, self.root.p(SUDOERS))
        self.write(POLKIT, polkit_text(groups), 0o644)

    def f_greetd_pam(self):
        st = greetd_pam(self.root)
        if st["ok"] or not st["exists"]:
            if not st["exists"]:
                self.log("warning: /etc/pam.d/greetd not found; is the Obuntu login screen installed?")
            return
        p = self.root.p("/etc/pam.d/greetd")
        self.write("/etc/pam.d/greetd", greetd_pam_fixed(p.read_text(), st["missing"]), 0o644)

    def f_verify(self):
        if not self.root.is_real or self.dry_run:
            return
        k = self.params["kind"]
        if k in ("ad", "obuntu"):
            rc, out = run(["realm", "list", "--name-only"], timeout=30)
            if self.params["domain"] not in out.lower():
                raise EnterpriseError(f"realm does not list {self.params['domain']} after joining")
            if k == "obuntu":
                return
            rc, out = run(["id", f"{self.params['admin_user']}@{self.params['domain']}"], timeout=60)
            if rc:
                self.log(f"warning: directory lookup not answering yet ({out[:200]}); it can take a minute")
        else:
            rc, out = run(["sssctl", "domain-status", "obuntu-ldap" if k == "ldap" else self.params["domain"]], timeout=60)
            if rc:
                self.log(f"warning: sssctl domain-status: {out[:200]}")

    def f_state(self):
        st = {"kind": self.params["kind"], "org": self.params.get("org"),
              "domain": self.params.get("domain") or self.params.get("uri") or self.params.get("url", ""),
              "joined_at": op.now_utc().isoformat(), "receipt": self.receipt["id"],
              "params": {k: v for k, v in self.params.items() if k not in ("code",)}}
        self.write(STATE, op.dumps(st), 0o644)

    # -- run
    def apply(self) -> bool:
        steps = build_steps(self.params, self.root)
        if os.geteuid() != 0 and self.root.is_real and not self.dry_run:
            raise EnterpriseError("enterprise-apply must run as root (pkexec)")
        self.log(("Dry run: " if self.dry_run else "") + f"{len(steps)} steps, receipt {self.receipt['id']}")
        self.backup_all()
        if not self.dry_run:
            self.save_receipt()
        try:
            for i, s in enumerate(steps, 1):
                self.log(f"[{i}/{len(steps)}] {s.label}")
                if self.dry_run:
                    self.log(f"    would: {s.describe()}")
                    continue
                if s.func:
                    getattr(self, "f_" + s.func)()
                    self.receipt["steps"].append({"id": s.id, "rc": 0})
                else:
                    rc, out = self.runner(s.argv, stdin=(self.secret + "\n") if s.secret else None, env=s.env)
                    self.receipt["steps"].append({"id": s.id, "rc": rc, "output": redact(out, self.secret)[-3000:]})
                    for ln in redact(out, self.secret).splitlines()[-12:]:
                        self.log(f"    {ln}")
                    if rc and not s.optional:
                        raise EnterpriseError(f"{s.label} failed (exit {rc})")
                    if s.id == "join":
                        self.joined = True
                    if s.id == "hostname":
                        self.renamed = True
            self.receipt["ok"] = True
            self.save_receipt()
            self.log("Done." if not self.dry_run else "Dry run finished: nothing was changed.")
            return True
        except Exception as e:
            self.receipt["ok"] = False
            self.receipt["error"] = redact(str(e), self.secret)
            self.log(f"FAILED: {self.receipt['error']}")
            if not self.dry_run:
                self.rollback()
            return False

    def rollback(self):
        self.log("Rolling back...")
        if self.joined:
            for argv in leave_commands(self.params["kind"]):
                rc, out = self.runner(argv)
                self.log(f"    {' '.join(argv)} -> {rc}")
        for ln in self.restore():
            self.log(f"    {ln}")
        if self.renamed:
            rc, _ = self.runner(["hostnamectl", "set-hostname", self.old_hostname])
            self.log(f"    hostname back to {self.old_hostname} -> {rc}")
        self.receipt["rolled_back"] = True
        self.save_receipt()
        self.log("Rolled back. Installed packages were left in place.")

    def save_receipt(self):
        if self.dry_run:
            return
        self.dir.mkdir(parents=True, exist_ok=True, mode=0o700)
        op.atomic_write(self.dir / "receipt.json", op.dumps(self.receipt), 0o600)


def redact(text: str, secret: str) -> str:
    return text.replace(secret, "********") if secret else text


def leave_commands(kind: str) -> list[list[str]]:
    return {"ad": [["realm", "leave"]], "obuntu": [["realm", "leave"]],
            "ipa": [["ipa-client-install", "--uninstall", "--unattended"]],
            "ldap": [["systemctl", "stop", "sssd"]],
            "policy": [["obuntu-policy", "unenrol"]]}[kind]


def leave(root: Root | None = None, dry_run: bool = True, runner=None, log=print) -> bool:
    """Leave the organisation: undo the join locally. The directory's computer account is not deleted."""
    root = root or Root()
    st = current_join(root)
    if not st:
        log("This computer is not joined to an organisation.")
        return True
    kind = st.get("kind", "ad")
    runner = runner or (run if root.is_real else (lambda argv, **kw: (0, "not run: test root")))
    if os.geteuid() != 0 and root.is_real and not dry_run:
        raise EnterpriseError("leaving needs root (pkexec)")
    cmds = leave_commands(kind)
    if kind != "policy" and (root.p("/etc/obuntu/enterprise/policy-source.json").exists()):
        cmds.append(["obuntu-policy", "unenrol"])
    files = [SUDOERS, POLKIT, STATE] + ([SSSD_CONF, LDAP_CA] if kind == "ldap" else []) + \
        ([DIR_DNS, DIR_TIME, DIR_ORG, DIR_CA] if kind == "obuntu" else [])
    for argv in cmds:
        log(("would run: " if dry_run else "run: ") + " ".join(argv))
        if not dry_run:
            rc, out = runner(argv)
            if rc:
                log(f"    exit {rc}: {out[-300:]}")
    for f in files:
        if root.p(f).exists():
            log(("would remove " if dry_run else "remove ") + f)
            if not dry_run:
                bak = root.p("/var/lib/obuntu/enterprise/left") / f.lstrip("/")
                bak.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
                shutil.copy2(root.p(f), bak)
                root.p(f).unlink()
    log("PAM keeps pam_sss (harmless without a directory). Local accounts were not changed.")
    if kind in ("ad", "obuntu"):
        log("The computer account still exists in Active Directory: ask an admin to delete it.")
    return True


# --------------------------------------------------------------------------- status + compliance


def status(root: Root | None = None, with_trust: bool = False) -> dict:
    root = root or Root()
    st = current_join(root)
    out = {"joined": bool(st) and st.get("kind") != "policy", "enrolled": bool(st), "kind": st.get("kind", ""),
           "kind_label": KINDS.get(st.get("kind", ""), ""), "domain": st.get("domain", ""), "org": st.get("org", ""),
           "joined_at": st.get("joined_at", ""), "greetd_pam": greetd_pam(root), "local_admins": local_admins(root)}
    if root.is_real:
        rc, o = run(["systemctl", "is-active", "sssd"], timeout=5)
        out["sssd"] = o.strip() or "unknown"
        if with_trust and st.get("kind") in ("ad", "obuntu") and shutil.which("realm"):
            rc, o = run(["realm", "list"], timeout=20)
            out["trust"] = "configured" if rc == 0 and "configured:" in o else "unknown"
    pol = op.Paths(root.root if not root.is_real else None)
    try:
        locks = op.read_json(pol.locks_json, {}) or {}
        out["policy"] = {"org": locks.get("org", ""), "serial": locks.get("serial", 0),
                         "expires": locks.get("expires", ""), "stale": locks.get("stale", False),
                         "locks": locks.get("locks", [])}
    except Exception:
        out["policy"] = {}
    return out


def compliance(root: Root | None = None, diag: dict | None = None) -> dict:
    """Local compliance summary: obuntu-diag checks + policy + directory. Never sent anywhere by itself."""
    root = root or Root()
    if diag is None:
        diag = op.read_json(root.p("/run/obuntu/diagnostics.json"), None)
        if diag is None and root.is_real and shutil.which("obuntu-diag"):
            rc, o = run(["obuntu-diag", "--json"], timeout=120)
            try:
                diag = json.loads(o[o.index("{"):]) if rc == 0 else None
            except ValueError:
                diag = None
    s = status(root)
    checks = []
    for c in (diag or {}).get("checks", []):
        checks.append({"id": c.get("id"), "name": c.get("name"), "pass": bool(c.get("pass")), "detail": c.get("detail", "")})
    pol = s.get("policy") or {}
    if pol.get("org"):
        checks.append({"id": "POL-01", "name": "Organisation policy is current", "pass": not pol.get("stale"),
                       "detail": f"serial {pol.get('serial')} expires {pol.get('expires')}"})
        checks.append({"id": "POL-02", "name": "Screen lock enforced by logind",
                       "pass": root.p("/etc/systemd/logind.conf.d/50-obuntu-policy.conf").exists(), "detail": ""})
        usb = root.p("/etc/usbguard/rules.d/50-obuntu-policy.conf").exists() or \
            root.p("/etc/modprobe.d/obuntu-policy-usb-storage.conf").exists()
        checks.append({"id": "POL-03", "name": "USB storage policy enforced", "pass": usb,
                       "detail": "usbguard or modprobe block present" if usb else "not blocked (policy may allow it)"})
    if s["joined"]:
        checks.append({"id": "DIR-01", "name": "Login screen can authenticate directory users",
                       "pass": s["greetd_pam"]["ok"], "detail": ", ".join(s["greetd_pam"]["missing"])})
        checks.append({"id": "DIR-02", "name": "A local administrator exists", "pass": bool(s["local_admins"]),
                       "detail": ", ".join(s["local_admins"])})
    passed = sum(c["pass"] for c in checks)
    return {"generated": op.now_utc().isoformat(), "hostname": socket.gethostname(),
            "org": s.get("org") or pol.get("org", ""), "directory": s.get("domain", ""),
            "diag_available": diag is not None, "passed": passed, "total": len(checks),
            "ce_status": (diag or {}).get("ce_status", "unknown"), "checks": checks,
            "note": "Local report only. Obuntu never claims Intune/Entra compliance."}
