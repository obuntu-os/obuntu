"""Obuntu Directory, pure parts: validation, config text, samba-tool command building, join codes, signing.

Nothing in this module runs a command or touches the system. The root helper (directory-admin) and the
client join code call these functions, and the unit tests hold them to the rules:

  * every samba-tool / ldbsearch / ufw command is a list (never a shell string);
  * every name that reaches an argument is validated first and can never start with "-";
  * passwords are never put in an argument list (they go on stdin).
"""
from __future__ import annotations

import base64
import datetime as dt
import hashlib
import ipaddress
import json
import os
import re
import secrets
import time

from enterprise import policy as op

STATE_DIR = "/var/lib/obuntu/directory"
SERVER_JSON = STATE_DIR + "/server.json"
TOKENS_JSON = STATE_DIR + "/tokens.json"
CA_DIR = STATE_DIR + "/ca"
KEY_DIR = STATE_DIR + "/keys"
BACKUP_DIR = "/var/backups/obuntu-directory"
SAMBA_PRIVATE = "/var/lib/samba/private"
SAM_LDB = SAMBA_PRIVATE + "/sam.ldb"
SYSVOL = "/var/lib/samba/sysvol"
TLS_DIR = SAMBA_PRIVATE + "/tls"
CLIENT_DIR = "/etc/obuntu/directory"
PUBLIC_JSON = CLIENT_DIR + "/server.json"      # world-readable: lets the UI know this PC is a directory server

SERVER_PACKAGES = ["samba", "samba-ad-dc", "samba-ad-provision", "samba-dsdb-modules", "smbclient", "krb5-user",
                   "krb5-config", "chrony", "ldb-tools", "tdb-tools", "openssl", "python3-cryptography", "ufw", "dnsutils"]
OPTIONAL_PACKAGES = ["qrencode"]        # QR codes for join codes; a failed install only costs the QR picture
DEFAULT_GROUPS = ("Obuntu Users", "Obuntu Admins")
# Members (only ever the one-time join accounts) may add computers to the domain and nothing else: Samba refuses an
# ordinary user "Create computer objects" on CN=Computers (acl: unable to get access), so the group is delegated that
# one right on that one container, plus the "Add workstations to domain" privilege (SeMachineAccountPrivilege).
JOINERS_GROUP = "Obuntu Joiners"
SID_RE = re.compile(r"^S-1-5-21-\d+-\d+-\d+-\d+$")
JOIN_PREFIX = "join-"
TOKEN_MAX_MINUTES = 24 * 60
# Ports a Samba AD DC needs; nothing else is opened. (proto, port or range, why)
FIREWALL_PORTS = (
    ("tcp", "53", "DNS"), ("udp", "53", "DNS"),
    ("tcp", "88", "Kerberos"), ("udp", "88", "Kerberos"),
    ("udp", "123", "Time (NTP)"),
    ("tcp", "135", "RPC endpoint mapper"),
    ("tcp", "389", "LDAP"), ("udp", "389", "LDAP"),
    ("tcp", "445", "SMB (SYSVOL, join)"),
    ("tcp", "464", "Kerberos password change"), ("udp", "464", "Kerberos password change"),
    ("tcp", "636", "LDAPS"),
    ("tcp", "3268", "Global catalog"), ("tcp", "3269", "Global catalog over TLS"),
    ("tcp", "49152:49251", "RPC (restricted dynamic range)"),
)
RPC_RANGE = "49152-49251"


class DirectoryError(Exception):
    """A request that must not be carried out. The message is shown to the administrator."""


# --------------------------------------------------------------------------- validation

DOMAIN_RE = re.compile(r"^(?=.{4,63}$)[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?(\.[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?)+$")
NETBIOS_RE = re.compile(r"^[A-Z0-9][A-Z0-9-]{0,14}$")
HOST_RE = re.compile(r"^[a-z0-9][a-z0-9-]{0,14}$")
FQDN_RE = re.compile(r"^(?=.{3,253}$)([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}$")
USER_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]{0,19}$")
GROUP_RE = re.compile(r"^[A-Za-z0-9]([A-Za-z0-9 ._-]{0,62}[A-Za-z0-9._-])?$")
COMPUTER_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9-]{0,14}$")
JOINUSER_RE = re.compile(r"^join-[a-z2-9]{4}$")
SCOPE_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9_-]{0,62}$")      # policy scope / host group (no dots, no slashes)
TEXT_RE = re.compile(r"^[^\x00-\x1f\x7f\\\"'`$;|&<>]{1,64}$")
MAIL_RE = re.compile(r"^[A-Za-z0-9._%+-]{1,64}@[A-Za-z0-9.-]{1,190}\.[A-Za-z]{2,24}$")
ORG_RE = re.compile(r"^[^\x00-\x1f\x7f\"\\]{1,80}$")


def need(value, rx: re.Pattern, what: str, hint: str = "") -> str:
    v = value.strip() if isinstance(value, str) else ""
    if not rx.match(v):
        raise DirectoryError(f"{what} is not valid" + (f" ({hint})" if hint else ""))
    return v


def check_password(pw, what: str = "password") -> str:
    if not isinstance(pw, str) or not 12 <= len(pw) <= 127:
        raise DirectoryError(f"The {what} must be 12 to 127 characters long.")
    if any(c in pw for c in "\r\n\x00"):
        raise DirectoryError(f"The {what} cannot contain a line break.")
    return pw


def netbios_of(domain: str) -> str:
    return re.sub(r"[^A-Z0-9-]", "", domain.split(".")[0].upper())[:15] or "OBUNTU"


def base_dn(domain: str) -> str:
    return ",".join("DC=" + p for p in domain.split("."))


def joiners_commands(p: dict, sid: str) -> list[Cmd]:
    """The two commands that let the join group add computers (and nothing else): an ACE on CN=Computers, then the
    'Add workstations to domain' privilege. The Administrator password goes on stdin of the second one."""
    if not SID_RE.match(sid or ""):
        raise DirectoryError("the join group's SID could not be read")
    return [Cmd([SAMBA_TOOL, "dsacl", "set", f"--objectdn=CN=Computers,{base_dn(p['domain'])}", f"--sddl=(A;CI;CC;;;{sid})"]),
            Cmd(["net", "rpc", "rights", "grant", f"{p['netbios']}\\{JOINERS_GROUP}", "SeMachineAccountPrivilege",
                 "-S", "127.0.0.1", "-U", "Administrator"])]


def validate_setup(p: dict) -> dict:
    """The setup form -> clean parameters. Raises DirectoryError with one readable message."""
    out: dict = {}
    errs: list[str] = []

    def take(key, fn):
        try:
            out[key] = fn()
        except DirectoryError as e:
            errs.append(str(e))

    take("domain", lambda: need((p.get("domain") or "").lower(), DOMAIN_RE, "The domain name",
                                 "like corp.example: at least two parts, letters, digits and '-'"))
    if out.get("domain", "").endswith(".local"):
        errs.append("The domain name must not end in .local (it clashes with mDNS); use something like ad.corp.example")
    if out.get("domain"):
        out["realm"] = out["domain"].upper()
        nb = (p.get("netbios") or netbios_of(out["domain"])).strip().upper()
        take("netbios", lambda: need(nb, NETBIOS_RE, "The short domain name", "up to 15 letters, digits or '-'"))
    take("dc_name", lambda: need((p.get("dc_name") or "dc1").lower(), HOST_RE, "The server's computer name",
                                 "up to 15 letters, digits or '-'"))
    if out.get("dc_name") and out.get("netbios") and out["dc_name"].upper() == out["netbios"]:
        errs.append("The server's computer name must differ from the short domain name")
    try:
        ip = ipaddress.ip_address(str(p.get("ip") or "").strip())
        if ip.version != 4 or ip.is_loopback or ip.is_unspecified or ip.is_multicast:
            raise ValueError
        out["ip"] = str(ip)
    except ValueError:
        errs.append("The server address must be a fixed IPv4 address like 10.0.0.5")
    try:
        net = ipaddress.ip_network(str(p.get("lan") or "").strip(), strict=False)
        if net.version != 4 or net.prefixlen < 8:
            raise ValueError
        out["lan"] = str(net)
        if out.get("ip") and ipaddress.ip_address(out["ip"]) not in net:
            errs.append("The server's address is not inside the network the clients are on")
    except ValueError:
        errs.append("The client network must look like 10.0.0.0/24")
    fw = str(p.get("dns_forwarder") or "").strip()
    if fw:
        try:
            out["dns_forwarder"] = str(ipaddress.ip_address(fw))
        except ValueError:
            errs.append("The DNS forwarder must be an IP address (or empty for none)")
    else:
        out["dns_forwarder"] = ""
    take("org", lambda: need(p.get("org") or "", ORG_RE, "The organisation name"))
    ssh = str(p.get("ssh_from") or "").strip()
    if ssh:
        try:
            out["ssh_from"] = str(ipaddress.ip_network(ssh, strict=False))
        except ValueError:
            errs.append("'Allow SSH from' must be a network like 10.0.0.0/24, or empty")
    else:
        out["ssh_from"] = ""
    out["firewall"] = bool(p.get("firewall", True))
    out["min_pwd_length"] = int(p.get("min_pwd_length") or 12)
    if not 8 <= out["min_pwd_length"] <= 64:
        errs.append("The minimum password length must be 8 to 64")
    if errs:
        raise DirectoryError("; ".join(errs))
    out["fqdn"] = f"{out['dc_name']}.{out['domain']}"
    out["base_dn"] = base_dn(out["domain"])
    return out


# --------------------------------------------------------------------------- config text


def provision_argv(p: dict) -> list[str]:
    """samba-tool domain provision. No --adminpass: Samba picks a random one, which is replaced over stdin
    straight afterwards, so the real password never appears in a process list."""
    return ["samba-tool", "domain", "provision", "--use-rfc2307", "--server-role=dc", "--dns-backend=SAMBA_INTERNAL",
            f"--realm={p['realm']}", f"--domain={p['netbios']}", f"--host-name={p['dc_name']}",
            f"--host-ip={p['ip']}", "--option=interfaces=lo " + p["ip"], "--option=bind interfaces only=yes"]


def smb_conf(p: dict) -> str:
    """The whole smb.conf for the DC (replaces the one provisioning wrote). Hardened; see docs/OBUNTU-DIRECTORY.md."""
    g = [
        "# Written by obuntu-directory. Regenerated by `obuntu-directory harden`; local edits belong in",
        "# /etc/samba/obuntu-extra.conf (included at the end).",
        "[global]",
        f"\tnetbios name = {p['dc_name'].upper()}",
        f"\tworkgroup = {p['netbios']}",
        f"\trealm = {p['realm']}",
        "\tserver role = active directory domain controller",
        "\tidmap_ldb:use rfc2307 = yes",
        f"\tinterfaces = lo {p['ip']}",
        "\tbind interfaces only = yes",
    ]
    if p.get("dns_forwarder"):
        g.append(f"\tdns forwarder = {p['dns_forwarder']}")
    g += [
        "",
        "\t# --- hardening ---",
        "\tserver min protocol = SMB3",
        "\tclient min protocol = SMB3",
        "\tserver signing = mandatory",
        "\tclient signing = mandatory",
        "\tclient ipc signing = mandatory",
        "\tntlm auth = mschapv2-and-ntlmv2-only",
        "\tlanman auth = no",
        "\tclient lanman auth = no",
        "\tldap server require strong auth = yes",
        # NOT 2: level 2 refuses every anonymous IPC$ connection, and `net ads join` (realm join, Samba membership)
        # looks the domain SID up over an anonymous LSA pipe first, so it fails with NT_STATUS_INVALID_SID. Level 1
        # still forbids anonymous enumeration of users, groups and shares.
        "\trestrict anonymous = 1",
        "\tallow dns updates = secure only",
        f"\trpc server dynamic port range = {RPC_RANGE}",
        "\ttls enabled = yes",
        f"\ttls keyfile = {TLS_DIR}/key.pem",
        f"\ttls certfile = {TLS_DIR}/cert.pem",
        f"\ttls cafile = {TLS_DIR}/ca.pem",
        "\ttls verify peer = no_check",
        "",
        "[sysvol]",
        f"\tpath = {SYSVOL}",
        "\tread only = No",
        "",
        "[netlogon]",
        f"\tpath = {SYSVOL}/{p['domain']}/scripts",
        "\tread only = No",
        "",
        "include = /etc/samba/obuntu-extra.conf",
        "",
    ]
    return "\n".join(g)


def chrony_conf(p: dict) -> str:
    return ("# obuntu-directory: this server hands out time to the domain (Kerberos needs clocks within 5 minutes)\n"
            f"allow {p['lan']}\n"
            "local stratum 10 orphan\n"
            "makestep 1.0 3\n")


def resolved_dropin(p: dict) -> str:
    return ("# obuntu-directory: this server is its own DNS server for the domain\n"
            f"[Resolve]\nDNS={p['ip']}\nDomains={p['domain']}\n")


def hosts_text(existing: str, p: dict) -> str:
    """/etc/hosts with one line for the DC (its FQDN must resolve to its LAN address, not 127.0.1.1)."""
    keep = [ln for ln in existing.splitlines()
            if not re.search(rf"(^|\s){re.escape(p['dc_name'])}(\.|\s|$)", ln) or ln.lstrip().startswith("#")]
    keep = [ln for ln in keep if not ln.startswith("127.0.1.1")]
    keep.append(f"{p['ip']} {p['fqdn']} {p['dc_name']}")
    return "\n".join(keep) + "\n"


def ufw_commands(p: dict) -> list[list[str]]:
    """ufw rules for the DC's ports, only from the clients' network. Every rule is tagged for later removal."""
    cmds: list[list[str]] = []
    for proto, port, why in FIREWALL_PORTS:
        cmds.append(["ufw", "allow", "from", p["lan"], "to", "any", "port", port, "proto", proto,
                     "comment", f"obuntu-directory: {why}"])
    if p.get("ssh_from"):
        cmds.append(["ufw", "allow", "from", p["ssh_from"], "to", "any", "port", "22", "proto", "tcp",
                     "comment", "obuntu-directory: SSH"])
    return cmds


def tls_names(p: dict) -> tuple[list[str], list[str]]:
    return [p["fqdn"], p["dc_name"], p["domain"]], [p["ip"]]


# --------------------------------------------------------------------------- CA and LDAPS certificate


def make_ca(org: str, years: int = 10):
    """A new CA key and certificate (ECDSA P-256). Returns (key_pem, cert_pem)."""
    from cryptography import x509
    from cryptography.hazmat.primitives import hashes, serialization
    from cryptography.hazmat.primitives.asymmetric import ec
    from cryptography.x509.oid import NameOID
    key = ec.generate_private_key(ec.SECP256R1())
    name = x509.Name([x509.NameAttribute(NameOID.ORGANIZATION_NAME, org[:64]),
                      x509.NameAttribute(NameOID.COMMON_NAME, f"{org[:40]} Directory CA")])
    now = dt.datetime.now(dt.timezone.utc) - dt.timedelta(minutes=5)
    cert = (x509.CertificateBuilder().subject_name(name).issuer_name(name).public_key(key.public_key())
            .serial_number(x509.random_serial_number()).not_valid_before(now)
            .not_valid_after(now + dt.timedelta(days=365 * years))
            .add_extension(x509.BasicConstraints(ca=True, path_length=0), critical=True)
            .add_extension(x509.KeyUsage(digital_signature=True, key_cert_sign=True, crl_sign=True, content_commitment=False,
                                         key_encipherment=False, data_encipherment=False, key_agreement=False,
                                         encipher_only=False, decipher_only=False), critical=True)
            .sign(key, hashes.SHA256()))
    return (key.private_bytes(serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8,
                              serialization.NoEncryption()).decode(),
            cert.public_bytes(serialization.Encoding.PEM).decode())


def make_server_cert(ca_key_pem: str, ca_cert_pem: str, names: list[str], ips: list[str], days: int = 825):
    """A server certificate for the DC (LDAPS, SMB-over-TLS clients). Returns (key_pem, cert_pem)."""
    from cryptography import x509
    from cryptography.hazmat.primitives import hashes, serialization
    from cryptography.hazmat.primitives.asymmetric import ec
    from cryptography.x509.oid import ExtendedKeyUsageOID, NameOID
    ca_key = serialization.load_pem_private_key(ca_key_pem.encode(), password=None)
    ca = x509.load_pem_x509_certificate(ca_cert_pem.encode())
    key = ec.generate_private_key(ec.SECP256R1())
    now = dt.datetime.now(dt.timezone.utc) - dt.timedelta(minutes=5)
    sans = [x509.DNSName(n) for n in names] + [x509.IPAddress(ipaddress.ip_address(i)) for i in ips]
    cert = (x509.CertificateBuilder().subject_name(x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, names[0])]))
            .issuer_name(ca.subject).public_key(key.public_key()).serial_number(x509.random_serial_number())
            .not_valid_before(now).not_valid_after(now + dt.timedelta(days=days))
            .add_extension(x509.SubjectAlternativeName(sans), critical=False)
            .add_extension(x509.BasicConstraints(ca=False, path_length=None), critical=True)
            .add_extension(x509.ExtendedKeyUsage([ExtendedKeyUsageOID.SERVER_AUTH]), critical=False)
            .sign(ca_key, hashes.SHA256()))
    return (key.private_bytes(serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8,
                              serialization.NoEncryption()).decode(),
            cert.public_bytes(serialization.Encoding.PEM).decode())


def cert_days_left(cert_pem: str) -> int:
    from cryptography import x509
    c = x509.load_pem_x509_certificate(cert_pem.encode())
    return (c.not_valid_after_utc - dt.datetime.now(dt.timezone.utc)).days


def cert_fingerprint(cert_pem: str) -> str:
    from cryptography import x509
    from cryptography.hazmat.primitives import hashes
    c = x509.load_pem_x509_certificate(cert_pem.encode())
    return c.fingerprint(hashes.SHA256()).hex()


# --------------------------------------------------------------------------- samba-tool command builder

SAMBA_TOOL = "samba-tool"


class Cmd:
    """One command: an argument list plus optional stdin text (used for passwords)."""

    def __init__(self, argv: list[str], stdin: str | None = None):
        self.argv, self.stdin = argv, stdin

    def __repr__(self):                                  # never shows stdin
        return f"Cmd({self.argv!r}, stdin={'<hidden>' if self.stdin else None})"


def build_command(opname: str, args: dict) -> Cmd:
    """Validate the arguments of one management operation and return the exact samba-tool command.

    Raises DirectoryError for anything that is not a plain, valid name. Names never start with '-', contain no
    shell characters, and are always their own list element."""
    a = args or {}

    def user():
        u = need(a.get("user"), USER_RE, "The user name", "letters, digits, . _ - up to 20 characters")
        if u.lower().startswith(JOIN_PREFIX) and opname not in ("user_delete", "user_disable"):
            raise DirectoryError("Names starting with 'join-' are reserved for one-time join codes")
        return u

    def group():
        return need(a.get("group"), GROUP_RE, "The group name", "letters, digits, spaces and . _ -")

    def members():
        raw = a.get("members")
        names = [raw] if isinstance(raw, str) else list(raw or [])
        if not names:
            raise DirectoryError("Choose at least one user")
        return [need(n, USER_RE, "A member name") for n in names]

    if opname == "token_user_create":
        u = need(a.get("user"), JOINUSER_RE, "The join account")
        pw = check_password(a.get("password"), "join password")
        return Cmd([SAMBA_TOOL, "user", "create", u, "--description=Obuntu one-time join account"], f"{pw}\n{pw}\n")
    if opname == "token_user_group":
        return Cmd([SAMBA_TOOL, "group", "addmembers", JOINERS_GROUP, need(a.get("user"), JOINUSER_RE, "The join account")])
    if opname == "token_user_expiry":
        return Cmd([SAMBA_TOOL, "user", "setexpiry", need(a.get("user"), JOINUSER_RE, "The join account"), "--days=1"])
    if opname == "token_user_delete":
        return Cmd([SAMBA_TOOL, "user", "delete", need(a.get("user"), JOINUSER_RE, "The join account")])
    if opname == "user_create":
        argv = [SAMBA_TOOL, "user", "create", user()]
        for opt, key, rx in (("--given-name", "given_name", TEXT_RE), ("--surname", "surname", TEXT_RE),
                             ("--mail-address", "mail", MAIL_RE), ("--description", "description", TEXT_RE)):
            if a.get(key):
                argv.append(f"{opt}={need(a[key], rx, key.replace('_', ' '))}")
        if a.get("must_change"):
            argv.append("--must-change-at-next-login")
        pw = check_password(a.get("password"))
        return Cmd(argv, f"{pw}\n{pw}\n")
    if opname == "user_setpassword":
        pw = check_password(a.get("password"), "new password")
        argv = [SAMBA_TOOL, "user", "setpassword", user()]
        if a.get("must_change", True):
            argv.append("--must-change-at-next-login")
        return Cmd(argv, f"{pw}\n{pw}\n")
    if opname in ("user_enable", "user_disable", "user_delete", "user_show"):
        sub = {"user_enable": "enable", "user_disable": "disable", "user_delete": "delete", "user_show": "show"}[opname]
        return Cmd([SAMBA_TOOL, "user", sub, user()])
    if opname == "group_create":
        argv = [SAMBA_TOOL, "group", "add", group()]
        if a.get("description"):
            argv.append(f"--description={need(a['description'], TEXT_RE, 'description')}")
        return Cmd(argv)
    if opname == "group_delete":
        g = group()
        if g in ("Domain Admins", "Domain Users", "Domain Computers", "Domain Controllers", "Enterprise Admins",
                 "Schema Admins", "Administrators", "Obuntu Users", "Obuntu Admins", JOINERS_GROUP):
            raise DirectoryError(f"'{g}' is a built-in group and cannot be deleted here")
        return Cmd([SAMBA_TOOL, "group", "delete", g])
    if opname == "group_members":
        return Cmd([SAMBA_TOOL, "group", "listmembers", group()])
    if opname in ("group_addmembers", "group_removemembers"):
        sub = "addmembers" if opname == "group_addmembers" else "removemembers"
        return Cmd([SAMBA_TOOL, "group", sub, group(), ",".join(members())])
    if opname == "computer_delete":
        c = need(str(a.get("computer") or "").rstrip("$"), COMPUTER_RE, "The computer name")
        return Cmd([SAMBA_TOOL, "computer", "delete", c])
    if opname == "passwordsettings":
        n = int(a.get("min_length") or 12)
        if not 8 <= n <= 64:
            raise DirectoryError("The minimum password length must be 8 to 64")
        return Cmd([SAMBA_TOOL, "domain", "passwordsettings", "set", f"--min-pwd-length={n}", "--complexity=on",
                    "--history-length=12", "--account-lockout-threshold=10", "--account-lockout-duration=15",
                    "--reset-account-lockout-after=15"])
    raise DirectoryError(f"unknown operation {opname!r}")


LDB_USER_FILTER = "(&(objectCategory=person)(objectClass=user)(!(objectClass=computer)))"
LDB_GROUP_FILTER = "(objectClass=group)"
LDB_COMPUTER_FILTER = "(objectClass=computer)"
LDB_ATTRS = {
    "users": ["sAMAccountName", "displayName", "mail", "userAccountControl", "memberOf", "whenCreated",
              "lastLogonTimestamp", "description", "pwdLastSet", "lockoutTime"],
    "groups": ["sAMAccountName", "description", "member", "groupType"],
    "computers": ["sAMAccountName", "dNSHostName", "operatingSystem", "userAccountControl", "whenCreated",
                  "lastLogonTimestamp"],
}


def ldbsearch_argv(kind: str, domain: str) -> list[str]:
    filt = {"users": LDB_USER_FILTER, "groups": LDB_GROUP_FILTER, "computers": LDB_COMPUTER_FILTER}[kind]
    return ["ldbsearch", "-H", SAM_LDB, "-b", base_dn(domain), "-s", "sub", filt, *LDB_ATTRS[kind]]


def parse_ldif(text: str) -> list[dict]:
    """ldbsearch output -> [{attr: value | [values]}]. Handles base64 (::) values and folded lines."""
    entries: list[dict] = []
    cur: dict | None = None
    lines: list[str] = []
    for raw in text.splitlines():
        if raw.startswith(" ") and lines:
            lines[-1] += raw[1:]
        else:
            lines.append(raw)
    for ln in lines:
        if not ln.strip():
            continue
        if ln.startswith("#") or ln.startswith("ref:") or ln.startswith("returned:"):
            continue
        key, sep, val = ln.partition(":")
        if not sep:
            continue
        if val.startswith(":"):
            try:
                val = base64.b64decode(val[1:].strip()).decode("utf-8", "replace")
            except ValueError:
                val = ""
        else:
            val = val.strip()
        if key == "dn":
            cur = {"dn": val}
            entries.append(cur)
        elif cur is not None:
            if key in cur:
                if not isinstance(cur[key], list):
                    cur[key] = [cur[key]]
                cur[key].append(val)
            else:
                cur[key] = val
    return entries


def _list(v) -> list:
    return v if isinstance(v, list) else ([v] if v not in (None, "") else [])


def _cn(dn: str) -> str:
    m = re.match(r"(?i)^CN=((?:\\.|[^,\\])+)", dn)
    return m.group(1).replace("\\,", ",") if m else dn


def summarise(kind: str, entries: list[dict]) -> list[dict]:
    out = []
    for e in entries:
        name = e.get("sAMAccountName") or ""
        if not name:
            continue
        if kind == "users":
            if name.lower().startswith(JOIN_PREFIX):
                continue
            uac = int(e.get("userAccountControl") or 0)
            out.append({"name": name, "display": e.get("displayName", ""), "mail": e.get("mail", ""),
                        "enabled": not uac & 0x2, "locked": e.get("lockoutTime", "0") not in ("0", ""),
                        "groups": sorted(_cn(g) for g in _list(e.get("memberOf"))),
                        "created": e.get("whenCreated", ""), "description": e.get("description", "")})
        elif kind == "groups":
            out.append({"name": name, "description": e.get("description", ""),
                        "members": sorted(_cn(m) for m in _list(e.get("member")))})
        else:
            uac = int(e.get("userAccountControl") or 0)
            out.append({"name": name.rstrip("$"), "dns": e.get("dNSHostName", ""),
                        "os": e.get("operatingSystem", ""), "enabled": not uac & 0x2, "created": e.get("whenCreated", "")})
    return sorted(out, key=lambda r: r["name"].lower())


# --------------------------------------------------------------------------- join codes

CODE_ALPHABET = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789"     # no I, O, 0, 1
LONG_PREFIX = "obd1."


def _rand(n: int) -> str:
    return "".join(secrets.choice(CODE_ALPHABET) for _ in range(n))


def new_join_secret() -> dict:
    """A one-time join login: the account name, its password and the short code the admin reads out."""
    ident, sec = _rand(4), _rand(12)
    return {"id": ident.lower(), "user": JOIN_PREFIX + ident.lower(),
            "password": f"Obd9-{sec}-a", "short": f"{ident}-{sec[:4]}-{sec[4:8]}-{sec[8:]}"}


def parse_short_code(code: str) -> tuple[str, str]:
    """'K7QM-2XPD-9TNA-4HWB' -> (account, password). Case and dashes do not matter."""
    c = re.sub(r"[\s-]", "", str(code or "")).upper()
    if not re.fullmatch(f"[{CODE_ALPHABET}]{{16}}", c):
        raise DirectoryError("That join code does not look right: it has 16 letters and digits like K7QM-2XPD-9TNA-4HWB")
    return JOIN_PREFIX + c[:4].lower(), f"Obd9-{c[4:]}-a"


def encode_long_code(info: dict) -> str:
    """Everything a PC needs, for a QR code or a paste: obd1.<base64url(json)>."""
    body = {"v": 1, "d": info["domain"], "s": info["dc"], "i": info.get("ip", ""), "u": info["user"],
            "p": info["password"], "k": info.get("pubkey", ""), "o": info.get("org", ""), "g": info.get("group", ""),
            "e": int(info["expires"])}
    raw = json.dumps(body, separators=(",", ":"), sort_keys=True).encode()
    return LONG_PREFIX + base64.urlsafe_b64encode(raw).decode().rstrip("=")


def decode_long_code(code: str, now: float | None = None) -> dict:
    c = str(code or "").strip()
    if not c.startswith(LONG_PREFIX):
        raise DirectoryError("Not an Obuntu Directory join code")
    try:
        body_b64 = c[len(LONG_PREFIX):]
        raw = base64.urlsafe_b64decode(body_b64 + "=" * (-len(body_b64) % 4))
        body = json.loads(raw)
    except ValueError:
        raise DirectoryError("The join code is damaged") from None
    if not isinstance(body, dict) or body.get("v") != 1:
        raise DirectoryError("This join code is from a newer Obuntu; update this PC first")
    try:
        info = {"domain": need(str(body.get("d", "")).lower(), DOMAIN_RE, "The domain in the code"),
                "dc": need(str(body.get("s", "")).lower(), FQDN_RE, "The server in the code"),
                "ip": "", "user": need(str(body.get("u", "")), USER_RE, "The join account in the code"),
                "password": check_password(str(body.get("p", "")), "join password"),
                "pubkey": str(body.get("k", "")).strip(), "org": need(str(body.get("o", "")), ORG_RE, "The organisation"),
                "group": str(body.get("g", "")).strip(), "expires": int(body.get("e", 0))}
        if body.get("i"):
            info["ip"] = str(ipaddress.ip_address(str(body["i"])))
        if info["group"]:
            need(info["group"], SCOPE_RE, "The host group in the code")
        if info["pubkey"]:
            op.key_fingerprint(info["pubkey"])
    except (DirectoryError, ValueError, op.PolicyError) as e:
        raise DirectoryError(str(e)) from None
    if not info["user"].startswith(JOIN_PREFIX):
        raise DirectoryError("The join account in the code is not a one-time join account")
    info["expired"] = bool(info["expires"]) and info["expires"] < (now if now is not None else time.time())
    return info


def policy_scope_path(scope: str) -> str:
    """Where a policy lives inside SYSVOL (relative to <sysvol>/<domain>/obuntu). 'default' or 'group:<name>'."""
    if scope == "default":
        return "policy/default.toml"
    kind, _, name = scope.partition(":")
    if kind != "group":
        raise DirectoryError("The scope is 'default' or 'group:<name>'")
    return f"policy/groups/{need(name, SCOPE_RE, 'The group name for the policy')}.toml"


# --------------------------------------------------------------------------- signing (org key)


def generate_org_key(org: str, passphrase: str | None = None) -> tuple[str, str]:
    """A new org policy signing key in the format obuntu-policy-sign uses. Returns (pub_text, key_text)."""
    from cryptography.hazmat.primitives import serialization
    from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
    sk = Ed25519PrivateKey.generate()
    pk = sk.public_key().public_bytes(serialization.Encoding.Raw, serialization.PublicFormat.Raw)
    kid = os.urandom(8)
    enc = serialization.BestAvailableEncryption(passphrase.encode()) if passphrase else serialization.NoEncryption()
    pem = sk.private_bytes(serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8, enc).decode()
    key_text = (f"untrusted comment: obuntu-policy secret key for {org} (Obuntu Directory)\n"
                f"key-id: {kid.hex()}\n{pem}")
    pub_text = (f"untrusted comment: obuntu-policy public key for {org}\n"
                + base64.b64encode(b"Ed" + kid + pk).decode() + "\n")
    return pub_text, key_text


def sign_policy(raw: bytes, name: str, key_text: str, passphrase: str | None = None) -> str:
    """minisign-format signature (prehashed Ed25519) of a policy file, same as obuntu-policy-sign."""
    from cryptography.hazmat.primitives import serialization
    m = re.search(r"^key-id: ([0-9a-f]{16})$", key_text, re.M)
    if not m:
        raise DirectoryError("That is not an Obuntu policy signing key")
    pol, _ = op.validate(op.parse_bundle(raw, name), dt.datetime.now(dt.timezone.utc))
    pem = key_text[key_text.index("-----BEGIN"):].encode()
    try:
        sk = serialization.load_pem_private_key(pem, password=passphrase.encode() if passphrase else None)
    except (TypeError, ValueError):
        raise DirectoryError("The signing key needs its passphrase, or the passphrase is wrong") from None
    sig = sk.sign(hashlib.blake2b(raw, digest_size=64).digest())
    trusted = f"timestamp:{int(time.time())}\tfile:{name}\tserial:{pol['serial']}\torg:{pol['org']}"
    gsig = sk.sign(sig + trusted.encode())
    return ("untrusted comment: signature from Obuntu Directory\n"
            + base64.b64encode(b"ED" + bytes.fromhex(m.group(1)) + sig).decode() + "\n"
            + f"trusted comment: {trusted}\n" + base64.b64encode(gsig).decode() + "\n")


def bump_policy_text(text: str, days: int, now: dt.datetime | None = None) -> str:
    """serial+1, issued=now, expires=now+days (the same edit obuntu-policy-sign --bump makes)."""
    now = (now or dt.datetime.now(dt.timezone.utc)).replace(microsecond=0)
    m = re.search(r"^serial\s*=\s*(\d+)", text, re.M)
    if not m:
        raise DirectoryError("the policy has no 'serial = N' line")
    text = text[:m.start(1)] + str(int(m.group(1)) + 1) + text[m.end(1):]
    for field, when in (("issued", now), ("expires", now + dt.timedelta(days=days))):
        text, n = re.subn(rf"^{field}\s*=.*$", f"{field} = {when.isoformat().replace('+00:00', 'Z')}", text,
                          count=1, flags=re.M)
        if not n:
            raise DirectoryError(f"the policy has no '{field} = ...' line")
    return text


def _toml_value(v) -> str:
    if isinstance(v, bool):
        return "true" if v else "false"
    if isinstance(v, int):
        return str(v)
    if isinstance(v, str):
        return json.dumps(v, ensure_ascii=False)
    if isinstance(v, list):
        return "[" + ", ".join(_toml_value(x) for x in v) + "]"
    if isinstance(v, dict):
        return "{ " + ", ".join(f"{k if re.fullmatch(r'[A-Za-z0-9_-]+', k) else json.dumps(k)} = {_toml_value(x)}"
                                for k, x in v.items()) + " }"
    raise DirectoryError(f"cannot write {v!r} into a policy")


def policy_toml(org: str, settings: dict, locks: list[str], serial: int = 1, days: int = 30,
                targets: list[str] | None = None, now: dt.datetime | None = None) -> str:
    """Build a policy file from the guided form: {section: {key: value}} (+ lock globs). Values are checked
    by obuntu-policy's own validator before anything is signed."""
    now = (now or dt.datetime.now(dt.timezone.utc)).replace(microsecond=0)
    head = [f"# Obuntu Directory policy for {org}", "schema = 1", f"org = {_toml_value(org)}", f"serial = {int(serial)}",
            f"issued = {now.isoformat().replace('+00:00', 'Z')}",
            f"expires = {(now + dt.timedelta(days=days)).isoformat().replace('+00:00', 'Z')}",
            f"targets = {_toml_value(list(targets or []))}", ""]
    if locks:
        head += ["[lock]", f"keys = {_toml_value(list(locks))}", ""]
    for sec, kv in settings.items():
        if not kv:
            continue
        head.append(f"[{sec}]")
        for k, v in kv.items():
            head.append(f"{k} = {_toml_value(v)}")
        head.append("")
    text = "\n".join(head)
    _, warns = op.validate(op.parse_bundle(text.encode()), now)   # refuses wrong-typed settings...
    if warns:                                                     # ...and anything Obuntu would only warn about
        raise DirectoryError("; ".join(warns))
    return text


def org_info_json(org: str, domain: str, pub_text: str) -> str:
    pub_line = [ln for ln in pub_text.splitlines() if not ln.lower().startswith("untrusted comment:")][0].strip()
    return json.dumps({"schema": 1, "org": org, "domain": domain, "pubkey": pub_line,
                       "fingerprint": op.key_fingerprint(pub_text)}, indent=1, sort_keys=True) + "\n"
