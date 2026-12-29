"""Obuntu managed policy: signed bundles, validation, merge and the managed layer.

A policy bundle is a TOML (or JSON) file plus a detached minisign signature
(`<file>.minisig`). Signatures are minisign format (Ed25519, prehashed "ED" or
legacy "Ed"), so admins can sign with `minisign -S` or `obuntu-policy-sign`.
Verification is done here with python3-cryptography (Ubuntu main), falling
back to `openssl pkeyutl` (main) and then the `minisign` binary (universe), so
no universe package is needed on clients.

Layout (all paths can be moved under a test root with OBUNTU_POLICY_ROOT):

  /etc/obuntu/enterprise/policy-source.json  trust config: url, pubkeys, org, host_groups
  /etc/obuntu/managed/policy.json            effective merged policy + provenance
  /etc/obuntu/managed/locks.json             what panels read: org, lock globs, flat values
  /etc/obuntu/managed/ai.json                AI / voice managed settings (see ENTERPRISE.md)
  /var/lib/obuntu/policy/state.json          last serials, hashes, enforcer state
  /var/lib/obuntu/policy/bundles/<src>.*     last accepted bundle + signature per source
  /var/lib/obuntu/policy/receipts/<id>/      receipt.json + backups of touched files

The managed layer is root-owned and world-readable. Nothing in it is secret.
"""
from __future__ import annotations

import base64
import copy
import datetime as dt
import fnmatch
import hashlib
import ipaddress
import json
import os
import pathlib
import re
import shutil
import socket
import subprocess
import tempfile
import tomllib
import urllib.parse
import urllib.request

SCHEMA = 1
MAX_BUNDLE = 1024 * 1024
SOURCES = ("file", "server", "directory", "directory-group")   # merge order: later wins
FUTURE_SKEW = dt.timedelta(minutes=10)

# --------------------------------------------------------------------------- paths


class Paths:
    """Every file location, relative to a root (``/`` on a real system)."""

    def __init__(self, root: str | os.PathLike | None = None):
        self.root = pathlib.Path(root or os.environ.get("OBUNTU_POLICY_ROOT") or "/")

    def p(self, path: str) -> pathlib.Path:
        return self.root / path.lstrip("/")

    @property
    def source_cfg(self): return self.p("/etc/obuntu/enterprise/policy-source.json")
    @property
    def managed(self): return self.p("/etc/obuntu/managed")
    @property
    def policy_json(self): return self.managed / "policy.json"
    @property
    def locks_json(self): return self.managed / "locks.json"
    @property
    def ai_json(self): return self.managed / "ai.json"
    @property
    def var(self): return self.p("/var/lib/obuntu/policy")
    @property
    def state_json(self): return self.var / "state.json"
    @property
    def bundles(self): return self.var / "bundles"
    @property
    def receipts(self): return self.var / "receipts"


class PolicyError(Exception):
    """A bundle that must not be applied (bad signature, rollback, expired...)."""


# --------------------------------------------------------------------------- small io helpers


def now_utc() -> dt.datetime:
    return dt.datetime.now(dt.timezone.utc)


def read_json(path: pathlib.Path, default=None):
    try:
        return json.loads(path.read_text())
    except (OSError, ValueError):
        return copy.deepcopy(default)


def atomic_write(path: pathlib.Path, data: str | bytes, mode: int = 0o644):
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp = tempfile.mkstemp(prefix=f".{path.name}.", dir=str(path.parent))
    try:
        with os.fdopen(fd, "wb") as f:
            f.write(data.encode() if isinstance(data, str) else data)
        os.chmod(tmp, mode)
        os.replace(tmp, path)
    except BaseException:
        try:
            os.unlink(tmp)
        except OSError:
            pass
        raise


def dumps(obj) -> str:
    return json.dumps(obj, indent=2, sort_keys=True, default=str) + "\n"


# --------------------------------------------------------------------------- minisign


def _b64(line: str) -> bytes:
    try:
        return base64.b64decode(line.strip(), validate=True)
    except (ValueError, base64.binascii.Error) as e:
        raise PolicyError(f"not valid base64: {e}") from None


def parse_pubkey(text: str) -> tuple[bytes, bytes]:
    """minisign public key (file text or bare base64 line) -> (key_id, 32-byte key)."""
    lines = [ln.strip() for ln in text.strip().splitlines() if ln.strip()]
    lines = [ln for ln in lines if not ln.lower().startswith("untrusted comment:")]
    if len(lines) != 1:
        raise PolicyError("public key must be one base64 line (minisign format)")
    raw = _b64(lines[0])
    if len(raw) != 42 or raw[:2] != b"Ed":
        raise PolicyError("not a minisign Ed25519 public key")
    return raw[2:10], raw[10:]


def key_fingerprint(text: str) -> str:
    """Human-checkable fingerprint: minisign key id (hex, as `minisign` prints it) + SHA-256 prefix."""
    kid, pk = parse_pubkey(text)
    return f"{kid[::-1].hex().upper()} / sha256:{hashlib.sha256(pk).hexdigest()[:16]}"


def parse_signature(text: str) -> dict:
    lines = text.replace("\r", "").split("\n")
    lines = [ln for ln in lines if ln.strip()]
    if len(lines) < 4 or not lines[0].startswith("untrusted comment:") \
            or not lines[2].startswith("trusted comment: "):
        raise PolicyError("signature is not in minisign format")
    raw = _b64(lines[1])
    if len(raw) != 74 or raw[:2] not in (b"Ed", b"ED"):
        raise PolicyError("unsupported minisign signature algorithm")
    gsig = _b64(lines[3])
    if len(gsig) != 64:
        raise PolicyError("bad minisign global signature")
    return {"alg": raw[:2], "key_id": raw[2:10], "sig": raw[10:],
            "trusted_comment": lines[2][len("trusted comment: "):], "global_sig": gsig}


def _ed25519_verify(pk: bytes, sig: bytes, msg: bytes) -> bool:
    try:
        from cryptography.exceptions import InvalidSignature
        from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey
    except ImportError:
        return _ed25519_verify_openssl(pk, sig, msg)
    try:
        Ed25519PublicKey.from_public_bytes(pk).verify(sig, msg)
        return True
    except InvalidSignature:
        return False


def _ed25519_verify_openssl(pk: bytes, sig: bytes, msg: bytes) -> bool:
    if not shutil.which("openssl"):
        raise PolicyError("cannot verify: install python3-cryptography or openssl")
    der = bytes.fromhex("302a300506032b6570032100") + pk
    pem = "-----BEGIN PUBLIC KEY-----\n" + base64.b64encode(der).decode() + "\n-----END PUBLIC KEY-----\n"
    with tempfile.TemporaryDirectory() as d:
        dp = pathlib.Path(d)
        (dp / "k.pem").write_text(pem)
        (dp / "m").write_bytes(msg)
        (dp / "s").write_bytes(sig)
        r = subprocess.run(["openssl", "pkeyutl", "-verify", "-pubin", "-inkey", str(dp / "k.pem"),
                            "-rawin", "-in", str(dp / "m"), "-sigfile", str(dp / "s")],
                           capture_output=True)
        return r.returncode == 0


def verify_signature(data: bytes, sig_text: str, pubkeys: list[str]) -> dict:
    """Verify a minisign signature against any trusted key. Returns info or raises PolicyError."""
    if not pubkeys:
        raise PolicyError("no trusted policy key is configured")
    sig = parse_signature(sig_text)
    for kt in pubkeys:
        try:
            kid, pk = parse_pubkey(kt)
        except PolicyError:
            continue
        if kid != sig["key_id"]:
            continue
        msg = hashlib.blake2b(data, digest_size=64).digest() if sig["alg"] == b"ED" else data
        if not _ed25519_verify(pk, sig["sig"], msg):
            raise PolicyError("signature does not match the policy file (tampered or wrong key)")
        if not _ed25519_verify(pk, sig["global_sig"], sig["sig"] + sig["trusted_comment"].encode()):
            raise PolicyError("trusted comment signature is invalid")
        return {"key_id": kid[::-1].hex().upper(), "trusted_comment": sig["trusted_comment"],
                "prehashed": sig["alg"] == b"ED"}
    raise PolicyError("signed by a key this computer does not trust")


# --------------------------------------------------------------------------- parse + validate

ENUMS = {
    ("usb", "storage"): ("allow", "audit", "block"),
    ("firewall", "default_incoming"): ("deny", "reject", "allow"),
    ("ai", "mode"): ("local", "hybrid", "cloud"),
    ("wifi_8021x", "eap"): ("peap", "ttls"),
    ("wifi_8021x", "phase2"): ("mschapv2", "pap"),
    ("laps", "backend"): ("ldap", "directory", "vault"),
}
# section -> key -> type ("bool", "int", "str", "list[str]", "enum", "table", "rules", "sources", "url")
SCHEMA_KEYS: dict[str, dict[str, str]] = {
    "lock": {"keys": "list[str]"},
    "screen": {"lock_after_seconds": "int", "require_password_on_resume": "bool"},
    "usb": {"storage": "enum", "allow": "list[str]"},
    "firewall": {"enabled": "bool", "default_incoming": "enum", "allow": "rules"},
    "apt": {"sources": "sources", "allowed_origins": "list[str]", "remove_unlisted": "bool"},
    "ai": {"mode": "enum", "allow_cloud_providers": "bool", "approved_cloud_providers": "list[str]",
           "allow_subscriptions": "bool", "computer_control": "bool", "allow_mcp_control": "bool", "allow_remembered_grants": "bool", "allow_secret_requests": "bool", "allow_phone_companion": "bool",
           "allow_phone_polkit": "bool", "allow_phone_admin_commands": "bool", "allow_phone_view": "bool", "allow_phone_while_locked": "bool",
           "phone_require_post_quantum": "bool", "phone_polkit_min_pair_hours": "int", "phone_require_webauthn_uv": "bool",

           "allow_cloud_screenshots": "bool", "cloud_screenshot_block_apps": "list[str]", "allow_problem_reports": "bool"},
    "voice": {"cloud_dictation": "bool"},
    # Application allow-lists (Obuntu Cloud v0.2.0 schema; also valid in any signed bundle).
    "flatpak": {"enabled": "bool", "allowed_remotes": "list[str]", "allowed_apps": "list[str]", "remove_unlisted": "bool"},
    "snap": {"enabled": "bool", "allowed_snaps": "list[str]", "block_unlisted": "bool"},
    "browser": {"homepage": "url", "chromium_extension_allowlist": "list[str]",
                "firefox_extension_allowlist": "list[str]", "block_other_extensions": "bool",
                "chromium_policies": "table", "firefox_policies": "table"},
    # Enterprise Wi-Fi (WPA2/WPA3-Enterprise). Passwords are never in a policy: NetworkManager
    # asks the user. ca_cert_pem and server_name are required so the server is always verified.
    # Roles from domain groups (Directory) or Cloud assignment; deep checks in permissions.validate.
    "permissions": {"groups": "table", "members": "table", "roles": "table", "helpdesk_actions": "list[str]",
                    "ssh_login_groups": "list[str]", "rdp_login_groups": "list[str]", "ssh_keep_local_admins": "bool"},
    # Local Admin Password Rotation (obuntu-laps). allow_root and the token path are local-only, never policy.
    "laps": {"enabled": "bool", "account": "str", "rotate_days": "int", "password_length": "int",
             "backend": "enum", "ldap_uri": "str", "computer_dn": "str", "directory_url": "url"},
    "wifi_8021x": {"ssid": "ssid", "eap": "enum", "phase2": "enum", "ca_cert_pem": "pem",
                   "server_name": "hostname", "anonymous_identity": "identity"},
}
# Recognised from the design but not enforced in this release (reported, never applied).
FUTURE_SECTIONS = ("privacy", "admins", "ssh")
TOP_KEYS = {"schema", "org", "serial", "issued", "expires", "targets", "description"}
SSID_RE = re.compile(r"^[\w .:@#()+,-]{1,32}$")
HOSTNAME_RE = re.compile(r"^(?=.{1,253}$)[A-Za-z0-9]([A-Za-z0-9-]{0,61}[A-Za-z0-9])?(\.[A-Za-z0-9]([A-Za-z0-9-]{0,61}[A-Za-z0-9])?)*$")
IDENTITY_RE = re.compile(r"^[\w.@+-]{1,64}$")
PEM_RE = re.compile(r"^-----BEGIN CERTIFICATE-----\n(?:[A-Za-z0-9+/=]{1,128}\n)+-----END CERTIFICATE-----\n?$")
USB_ID = re.compile(r"^[0-9a-f]{4}:([0-9a-f]{4}|\*)$")
PROVIDER = re.compile(r"^[a-z0-9][a-z0-9_.-]{0,63}$")
FLATPAK_APP = re.compile(r"^[A-Za-z0-9_]+(\.[A-Za-z0-9_-]+)+(\.\*)?$")          # org.mozilla.firefox, org.gnome.*
FLATPAK_REMOTE = re.compile(r"^([A-Za-z0-9][A-Za-z0-9._-]{0,63}|https://[A-Za-z0-9._~:/?#@!$&()*+,;=%-]{1,250})$")
SNAP_NAME = re.compile(r"^[a-z0-9][a-z0-9-]{0,62}$")


def parse_bundle(data: bytes, name: str = "policy.toml") -> dict:
    if len(data) > MAX_BUNDLE:
        raise PolicyError("policy file is larger than 1 MiB")
    try:
        text = data.decode("utf-8")
    except UnicodeDecodeError:
        raise PolicyError("policy file is not UTF-8") from None
    try:
        if name.endswith(".json") or text.lstrip().startswith("{"):
            return json.loads(text)
        return tomllib.loads(text)
    except (ValueError, tomllib.TOMLDecodeError) as e:
        raise PolicyError(f"policy file does not parse: {e}") from None


def _when(v, field: str) -> dt.datetime:
    if isinstance(v, dt.datetime):
        d = v
    elif isinstance(v, str):
        try:
            d = dt.datetime.fromisoformat(v.replace("Z", "+00:00"))
        except ValueError:
            raise PolicyError(f"{field} is not an ISO 8601 time") from None
    else:
        raise PolicyError(f"{field} must be a date-time")
    if d.tzinfo is None:
        raise PolicyError(f"{field} must include a time zone (e.g. Z)")
    return d.astimezone(dt.timezone.utc)


def _check_value(sec: str, key: str, kind: str, v, errors: list[str]):
    where = f"{sec}.{key}"
    if kind == "bool" and not isinstance(v, bool):
        errors.append(f"{where} must be true or false")
    elif kind == "int" and (not isinstance(v, int) or isinstance(v, bool)):
        errors.append(f"{where} must be a whole number")
    elif kind == "str" and not isinstance(v, str):
        errors.append(f"{where} must be text")
    elif kind == "list[str]" and not (isinstance(v, list) and all(isinstance(x, str) for x in v)):
        errors.append(f"{where} must be a list of strings")
    elif kind == "enum" and v not in ENUMS[(sec, key)]:
        errors.append(f"{where} must be one of {', '.join(ENUMS[(sec, key)])}")
    elif kind == "table":
        if not isinstance(v, dict):
            errors.append(f"{where} must be a table")
        elif len(json.dumps(v, default=str)) > 64 * 1024:
            errors.append(f"{where} is too large")
    elif kind == "url" and not (isinstance(v, str) and v.startswith("https://") and " " not in v):
        errors.append(f"{where} must be an https:// URL")
    elif kind == "ssid" and not (isinstance(v, str) and SSID_RE.match(v)):
        errors.append(f"{where} must be a network name of 1-32 letters, digits, spaces or . : @ # ( ) + , -")
    elif kind == "hostname" and not (isinstance(v, str) and HOSTNAME_RE.match(v)):
        errors.append(f"{where} must be a host name such as radius.example.com")
    elif kind == "identity" and not (isinstance(v, str) and IDENTITY_RE.match(v)):
        errors.append(f"{where} must be a short identity such as anonymous@example.com")
    elif kind == "pem" and not (isinstance(v, str) and len(v) <= 16384 and PEM_RE.match(v.replace("\r\n", "\n"))):
        errors.append(f"{where} must be one PEM certificate (-----BEGIN CERTIFICATE-----)")
    elif kind == "rules":
        if not isinstance(v, list):
            errors.append(f"{where} must be a list of rules")
            return
        for i, r in enumerate(v):
            try:
                firewall_rule(r)
            except PolicyError as e:
                errors.append(f"{where}[{i}]: {e}")
    elif kind == "sources":
        if not isinstance(v, list):
            errors.append(f"{where} must be a list")
            return
        for i, s in enumerate(v):
            try:
                apt_source(s)
            except PolicyError as e:
                errors.append(f"{where}[{i}]: {e}")


def firewall_rule(r) -> dict:
    """Normalise one [firewall] allow entry; raises PolicyError when unsafe or malformed."""
    if not isinstance(r, dict):
        raise PolicyError("rule must be a table like { port = 22, proto = \"tcp\", from = \"10.0.0.0/8\" }")
    extra = set(r) - {"port", "proto", "from"}
    if extra:
        raise PolicyError(f"unknown rule keys: {', '.join(sorted(extra))}")
    port = r.get("port")
    if isinstance(port, bool) or not isinstance(port, (int, str)):
        raise PolicyError("port must be a number or a range like \"6000:6010\"")
    ps = str(port)
    if not re.fullmatch(r"\d{1,5}(:\d{1,5})?", ps) or any(not 0 < int(x) < 65536 for x in ps.split(":")):
        raise PolicyError(f"bad port {ps!r}")
    proto = r.get("proto", "tcp")
    if proto not in ("tcp", "udp", "any"):
        raise PolicyError("proto must be tcp, udp or any")
    if ":" in ps and proto == "any":
        raise PolicyError("a port range needs proto tcp or udp")
    src = r.get("from", "any")
    if src != "any":
        try:
            src = str(ipaddress.ip_network(src, strict=False))
        except ValueError:
            raise PolicyError(f"bad source address {src!r}") from None
    return {"port": ps, "proto": proto, "from": src}


def apt_source(s) -> dict:
    """'URI suite comp...' or {uri, suites, components, signed_by} -> normalised dict."""
    if isinstance(s, str):
        parts = s.split()
        if len(parts) < 2:
            raise PolicyError("source string needs at least 'URI suite'")
        s = {"uri": parts[0], "suites": [parts[1]], "components": parts[2:]}
    if not isinstance(s, dict):
        raise PolicyError("source must be a string or a table")
    uri = s.get("uri", "")
    if not isinstance(uri, str) or not re.fullmatch(r"(https?)://[^\s]+", uri):
        raise PolicyError("uri must be http(s)://...")
    suites = s.get("suites", [])
    suites = [suites] if isinstance(suites, str) else suites
    comps = s.get("components", [])
    comps = comps.split() if isinstance(comps, str) else comps
    tok = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._/-]*$")
    if not suites or not all(isinstance(x, str) and tok.match(x) for x in suites + list(comps)):
        raise PolicyError("suites/components must be simple words")
    signed = s.get("signed_by", "")
    if signed and not (isinstance(signed, str) and re.fullmatch(r"/(usr/share/keyrings|etc/apt/keyrings)/[\w.+-]+", signed)):
        raise PolicyError("signed_by must be a file in /usr/share/keyrings or /etc/apt/keyrings")
    return {"uri": uri, "suites": list(suites), "components": list(comps), "signed_by": signed}


def validate(policy: dict, now: dt.datetime | None = None) -> tuple[dict, list[str]]:
    """Check a parsed bundle. Returns (normalised policy, warnings); raises PolicyError on errors."""
    if not isinstance(policy, dict):
        raise PolicyError("policy must be a table")
    errors, warnings = [], []
    if policy.get("schema") != SCHEMA:
        errors.append(f"schema must be {SCHEMA}")
    org = policy.get("org")
    if not (isinstance(org, str) and 0 < len(org.strip()) <= 80):
        errors.append("org must be a name (1-80 characters)")
    serial = policy.get("serial")
    if not isinstance(serial, int) or isinstance(serial, bool) or serial < 1:
        errors.append("serial must be a positive whole number")
    issued = expires = None
    for field in ("issued", "expires"):
        try:
            v = _when(policy.get(field), field)
            issued, expires = (v, expires) if field == "issued" else (issued, v)
        except PolicyError as e:
            errors.append(str(e))
    if issued and expires and expires <= issued:
        errors.append("expires must be after issued")
    targets = policy.get("targets", [])
    if not (isinstance(targets, list) and all(isinstance(t, str) for t in targets)):
        errors.append("targets must be a list of strings")
    out = {k: policy[k] for k in TOP_KEYS if k in policy}
    for sec, val in policy.items():
        if sec in TOP_KEYS:
            continue
        if sec in FUTURE_SECTIONS:
            warnings.append(f"[{sec}] is recognised but not enforced by this Obuntu release")
            continue
        if sec not in SCHEMA_KEYS:
            warnings.append(f"unknown section or key {sec!r} ignored")
            continue
        if not isinstance(val, dict):
            errors.append(f"[{sec}] must be a table")
            continue
        clean = {}
        for k, v in val.items():
            kind = SCHEMA_KEYS[sec].get(k)
            if kind is None:
                warnings.append(f"unknown key {sec}.{k} ignored")
                continue
            _check_value(sec, k, kind, v, errors)
            clean[k] = v
        out[sec] = clean
    if "permissions" in out:
        from enterprise import permissions as _perm
        errors += _perm.validate(out["permissions"])
    if "laps" in out:
        from enterprise import laps as _laps
        errors += _laps.validate_config({**out["laps"], "allow_root": False})
    w = out.get("wifi_8021x")
    if w is not None:
        for need in ("ssid", "ca_cert_pem", "server_name"):
            if not w.get(need):
                errors.append(f"wifi_8021x.{need} is required (the server must always be verified)")
    sc = out.get("screen", {}).get("lock_after_seconds")
    if isinstance(sc, int) and not 30 <= sc <= 86400:
        errors.append("screen.lock_after_seconds must be between 30 and 86400")
    for u in out.get("usb", {}).get("allow", []) if isinstance(out.get("usb", {}).get("allow"), list) else []:
        if isinstance(u, str) and not USB_ID.match(u.lower()):
            errors.append(f"usb.allow entry {u!r} must look like 1050:0407 or 1050:*")
    for p in out.get("ai", {}).get("approved_cloud_providers", []) or []:
        if isinstance(p, str) and not PROVIDER.match(p):
            errors.append(f"ai.approved_cloud_providers entry {p!r} is not a provider id")
    for sec, key, rx, what in (("flatpak", "allowed_apps", FLATPAK_APP, "a reverse-DNS app ID such as org.mozilla.firefox"),
                               ("flatpak", "allowed_remotes", FLATPAK_REMOTE, "a remote name or an https:// URL"),
                               ("snap", "allowed_snaps", SNAP_NAME, "a lowercase snap package name")):
        vals = out.get(sec, {}).get(key)
        for x in vals if isinstance(vals, list) else []:
            if isinstance(x, str) and not rx.fullmatch(x):
                errors.append(f"{sec}.{key} entry {x!r} must be {what}")
    for g in out.get("lock", {}).get("keys", []) or []:
        if isinstance(g, str) and not re.fullmatch(r"[a-z0-9_]+(\.[a-z0-9_*]+)*|[a-z0-9_]+\.\*|\*", g):
            errors.append(f"lock key {g!r} must look like screen.* or ai.mode")
    if errors:
        raise PolicyError("; ".join(errors))
    out["issued"], out["expires"] = issued.isoformat(), expires.isoformat()
    if now and issued > now + FUTURE_SKEW:
        raise PolicyError("policy is issued in the future: check this computer's clock")
    return out, warnings


def targeted(policy: dict, hostname: str, host_groups: list[str]) -> bool:
    """No targets = everyone. 'host:<glob>' matches the short hostname, 'group:<name>' a host group."""
    targets = policy.get("targets") or []
    if not targets or "all" in targets:
        return True
    short = hostname.split(".")[0].lower()
    for t in targets:
        kind, _, val = t.partition(":")
        if kind == "host" and fnmatch.fnmatchcase(short, val.lower()):
            return True
        if kind == "group" and val in host_groups:
            return True
    return False


def check_freshness(policy: dict, raw: bytes, prev: dict | None, now: dt.datetime) -> None:
    """Reject rollback (lower serial), same serial with new content, and expired bundles."""
    sha = hashlib.sha256(raw).hexdigest()
    if prev:
        last = int(prev.get("serial", 0))
        if policy["serial"] < last:
            raise PolicyError(f"serial {policy['serial']} is older than the applied serial {last} (rollback refused)")
        if policy["serial"] == last and prev.get("sha256") and prev["sha256"] != sha:
            raise PolicyError(f"serial {last} was already applied with different content; bump the serial")
    if _when(policy["expires"], "expires") <= now:
        raise PolicyError("policy has expired; ask your administrator to re-sign it")


# --------------------------------------------------------------------------- merge + locks


def deep_merge(base: dict, over: dict) -> dict:
    out = copy.deepcopy(base)
    for k, v in over.items():
        if isinstance(v, dict) and isinstance(out.get(k), dict):
            out[k] = deep_merge(out[k], v)
        else:
            out[k] = copy.deepcopy(v)
    return out


def merge(bundles: dict[str, dict]) -> dict:
    """Merge accepted bundles in SOURCES order (server wins over file). Locks are the union."""
    eff: dict = {}
    locks: list[str] = []
    org = ""
    for src in SOURCES:
        b = bundles.get(src)
        if not b:
            continue
        body = {k: v for k, v in b.items() if k in SCHEMA_KEYS and k != "lock"}
        eff = deep_merge(eff, body)
        for g in b.get("lock", {}).get("keys", []):
            if g not in locks:
                locks.append(g)
        org = b.get("org") or org
    return {"org": org, "settings": eff, "locks": locks}


def flatten(d: dict, prefix: str = "") -> dict:
    out = {}
    for k, v in d.items():
        key = f"{prefix}{k}"
        if isinstance(v, dict) and k not in ("chromium_policies", "firefox_policies"):
            out.update(flatten(v, key + "."))
        else:
            out[key] = v
    return out


def is_locked(key: str, locks: list[str]) -> bool:
    return any(fnmatch.fnmatchcase(key, g) for g in locks)


def locked(key: str, paths: Paths | None = None) -> dict:
    """What a panel needs to grey a setting out: {"locked", "org", "label", "value"}."""
    paths = paths or Paths()
    data = read_json(paths.locks_json, {}) or {}
    locks = data.get("locks", [])
    hit = is_locked(key, locks)
    return {"key": key, "locked": hit, "org": data.get("org", "") if hit else "",
            "label": data.get("managed_by", "") if hit else "",
            "value": data.get("values", {}).get(key) if hit else None,
            "stale": bool(data.get("stale")) if hit else False}


# --------------------------------------------------------------------------- state, config


def load_source_cfg(paths: Paths) -> dict:
    return read_json(paths.source_cfg, {}) or {}


def load_state(paths: Paths) -> dict:
    st = read_json(paths.state_json, {}) or {}
    st.setdefault("sources", {})
    st.setdefault("enforcers", {})
    return st


def save_state(paths: Paths, st: dict):
    atomic_write(paths.state_json, dumps(st), 0o644)


def short_hostname() -> str:
    return socket.gethostname().split(".")[0]


def source_trust(cfg: dict, source: str) -> tuple[list[str], str]:
    """(pubkeys, org) a bundle from this source must match. Normally the single pinned organisation; a computer that
    is ALSO paired with Obuntu Cloud while joined to a directory pins the cloud tenant for the `server` source only
    (`source_pubkeys` / `source_orgs`), so neither organisation's key can sign the other's bundles."""
    keys = (cfg.get("source_pubkeys") or {}).get(source) or cfg.get("pubkeys", [])
    org = (cfg.get("source_orgs") or {}).get(source) or cfg.get("org")
    return keys, org


def accept_bundle(raw: bytes, sig_text: str, name: str, source: str, paths: Paths,
                  now: dt.datetime | None = None, hostname: str | None = None) -> tuple[dict, list[str], dict]:
    """Full gate for one bundle: signature -> parse -> validate -> freshness -> target.

    Returns (policy, warnings, verify_info). Raises PolicyError when it must not be applied.
    """
    now = now or now_utc()
    cfg = load_source_cfg(paths)
    keys, want_org = source_trust(cfg, source)
    info = verify_signature(raw, sig_text, keys)
    policy, warnings = validate(parse_bundle(raw, name), now)
    if want_org and want_org != policy["org"]:
        raise PolicyError(f"bundle is for {policy['org']!r}, this computer is enrolled with {want_org!r}")
    st = load_state(paths)
    check_freshness(policy, raw, st["sources"].get(source), now)
    groups = (cfg.get("source_host_groups") or {}).get(source, cfg.get("host_groups", []))
    if not targeted(policy, hostname or short_hostname(), groups):
        raise PolicyError("this policy does not target this computer (see targets)")
    return policy, warnings, info


def store_bundle(raw: bytes, sig_text: str, name: str, source: str, policy: dict, paths: Paths):
    ext = ".json" if name.endswith(".json") else ".toml"
    paths.bundles.mkdir(parents=True, exist_ok=True)
    for old in paths.bundles.glob(f"{source}.*"):
        old.unlink()
    atomic_write(paths.bundles / f"{source}{ext}", raw, 0o644)
    atomic_write(paths.bundles / f"{source}{ext}.minisig", sig_text, 0o644)
    st = load_state(paths)
    st["sources"][source] = {"serial": policy["serial"], "sha256": hashlib.sha256(raw).hexdigest(),
                             "org": policy["org"], "issued": policy["issued"], "expires": policy["expires"],
                             "accepted": now_utc().isoformat()}
    save_state(paths, st)


def drop_bundle(source: str, paths: Paths):
    """Forget a stored bundle (the directory stopped publishing it)."""
    for old in paths.bundles.glob(f"{source}.*") if paths.bundles.is_dir() else []:
        old.unlink()
    st = load_state(paths)
    st["sources"].pop(source, None)
    save_state(paths, st)


def cached_bundles(paths: Paths, now: dt.datetime | None = None) -> tuple[dict[str, dict], list[str]]:
    """Re-verify the stored bundles (no network). Expired ones stay applied but are flagged stale."""
    out, notes = {}, []
    cfg = load_source_cfg(paths)
    for src in SOURCES:
        files = [f for f in paths.bundles.glob(f"{src}.*") if not f.name.endswith(".minisig")] \
            if paths.bundles.is_dir() else []
        if not files:
            continue
        f = files[0]
        sig = f.with_name(f.name + ".minisig")
        try:
            raw = f.read_bytes()
            verify_signature(raw, sig.read_text(), source_trust(cfg, src)[0])
            pol, _ = validate(parse_bundle(raw, f.name))
        except (OSError, PolicyError) as e:
            notes.append(f"{src}: stored bundle rejected: {e}")
            continue
        if _when(pol["expires"], "expires") <= (now or now_utc()):
            notes.append(f"{src}: policy serial {pol['serial']} expired {pol['expires']}: still enforced, "
                         "ask your administrator for a fresh one")
        out[src] = pol
    return out, notes


def write_managed_layer(merged: dict, bundles: dict[str, dict], paths: Paths, stale: bool) -> list[tuple[pathlib.Path, str]]:
    """Return (path, content) for policy.json and locks.json (the engine writes them with receipts)."""
    org = merged["org"]
    prov = {src: {"serial": b["serial"], "issued": b["issued"], "expires": b["expires"], "org": b["org"]}
            for src, b in bundles.items()}
    serial = max((b["serial"] for b in bundles.values()), default=0)
    expires = min((b["expires"] for b in bundles.values()), default="")
    policy_doc = {"schema": SCHEMA, "org": org, "sources": prov, "settings": merged["settings"],
                  "locks": merged["locks"], "stale": stale}
    flat = flatten(merged["settings"])
    locks_doc = {"schema": SCHEMA, "org": org, "managed_by": f"Managed by {org}" if org else "",
                 "serial": serial, "expires": expires, "stale": stale, "locks": merged["locks"],
                 "values": {k: v for k, v in flat.items() if is_locked(k, merged["locks"])}}
    if not bundles:
        return [(paths.policy_json, ""), (paths.locks_json, "")]
    return [(paths.policy_json, dumps(policy_doc)), (paths.locks_json, dumps(locks_doc))]


def fetch(url: str, limit: int = MAX_BUNDLE) -> bytes:
    """HTTPS GET with a size cap. Plain HTTP and HTTPS->HTTP redirects are refused."""
    if urllib.parse.urlsplit(url).scheme != "https":
        raise PolicyError("the policy URL must be https://")
    req = urllib.request.Request(url, headers={"User-Agent": "obuntu-policy/1"})
    with urllib.request.urlopen(req, timeout=20) as r:
        if urllib.parse.urlsplit(r.geturl()).scheme != "https":
            raise PolicyError("policy server redirected to a non-HTTPS URL")
        data = r.read(limit + 1)
    if len(data) > limit:
        raise PolicyError("download is larger than 1 MiB")
    return data
