"""Obuntu Cloud client: enrol with a one-time join code, fetch signed policy, check in. Experimental.

The cloud service (cloud/ in the repo, a Cloudflare Worker) is an alternative to a self-hosted
Obuntu Directory. This module is everything a computer does to be managed by it:

  enrol    generate a device key (Ed25519, root-only file), prove it to the service with the one-time
           join code, pin the organisation's policy-signing key, switch on the timer
  sync     GET the newest signed policy for this device, verify it with the SAME code and the same
           pinned key as a self-hosted policy (enterprise/policy.py), apply it with `obuntu-policy`,
           then POST a check-in (inventory + security checks, nothing personal)
  leave    tell the service, remove the managed policy, delete the device key

Files (all under a test root with OBUNTU_ENTERPRISE_ROOT / OBUNTU_POLICY_ROOT):

  /etc/obuntu/enterprise/cloud.json         url, org, device id, key fingerprint, ring, last sync (0644, no secret)
  /etc/obuntu/enterprise/cloud-device.key   device private key (0600, root only, never printed or sent)
  /etc/obuntu/enterprise/policy-source.json trust config shared with obuntu-policy (pubkeys = the tenant key)

Every request after enrolment is signed with the device key (see signing_string) so the service
can tell a real device from anyone who learned a device id; nothing secret travels in a header.
"""
from __future__ import annotations

import base64
import hashlib
import json
import os
import pathlib
import re
import secrets
import socket
import subprocess
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request

from enterprise import policy as op

CFG = "/etc/obuntu/enterprise/cloud.json"
KEY = "/etc/obuntu/enterprise/cloud-device.key"
JOIN_STATE = "/etc/obuntu/enterprise/state.json"
WIPE = "/var/lib/obuntu/enterprise/wipe-request.json"
CLIENT_VERSION = "0.1.0"
MAX_BODY = 2 * 1024 * 1024
CODE_RE = re.compile(r"^[A-Za-z0-9]{4}(-?[A-Za-z0-9]{4}){3}$")


class CloudError(Exception):
    """Something the user should read (bad code, service unreachable, refused policy...)."""


# --------------------------------------------------------------------------- paths


class Root:
    def __init__(self, root=None):
        self.root = pathlib.Path(root or os.environ.get("OBUNTU_ENTERPRISE_ROOT") or os.environ.get("OBUNTU_POLICY_ROOT") or "/")

    def p(self, path: str) -> pathlib.Path:
        return self.root / path.lstrip("/")

    @property
    def is_real(self) -> bool:
        return str(self.root) == "/"

    @property
    def paths(self) -> op.Paths:
        return op.Paths(self.root)


# --------------------------------------------------------------------------- URL


def check_url(url: str) -> str:
    """https only. Plain http is accepted for a loopback address (local testing), never for a network host."""
    u = urllib.parse.urlsplit((url or "").strip())
    host = u.hostname or ""
    loop = host in ("localhost", "127.0.0.1", "::1")
    if u.scheme == "https" or (u.scheme == "http" and loop):
        if not host or u.username or u.password or u.query or u.fragment:
            raise CloudError("the service address must look like https://cloud.example.com")
        return f"{u.scheme}://{u.netloc}{u.path.rstrip('/')}"
    raise CloudError("the service address must start with https://")


def check_code(code: str) -> str:
    c = (code or "").strip()
    if not CODE_RE.match(c):
        raise CloudError("the join code looks like ABCD-EFGH-JKLM-NPQR")
    return re.sub(r"[^A-Z0-9]", "", c.upper())


# --------------------------------------------------------------------------- device key


class DeviceKey:
    """Ed25519 device key: python3-cryptography when present, else the `openssl` binary (both in Ubuntu main)."""

    def __init__(self, pem: bytes):
        self.pem = pem

    @classmethod
    def generate(cls) -> "DeviceKey":
        try:
            from cryptography.hazmat.primitives import serialization
            from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
            k = Ed25519PrivateKey.generate()
            return cls(k.private_bytes(serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8,
                                       serialization.NoEncryption()))
        except ImportError:
            r = subprocess.run(["openssl", "genpkey", "-algorithm", "ED25519"], capture_output=True)
            if r.returncode:
                raise CloudError("cannot create a device key: install python3-cryptography or openssl") from None
            return cls(r.stdout)

    def public_raw(self) -> bytes:
        try:
            from cryptography.hazmat.primitives import serialization
            k = serialization.load_pem_private_key(self.pem, None)
            return k.public_key().public_bytes(serialization.Encoding.Raw, serialization.PublicFormat.Raw)
        except ImportError:
            r = subprocess.run(["openssl", "pkey", "-pubout", "-outform", "DER"], input=self.pem, capture_output=True)
            if r.returncode or len(r.stdout) < 32:
                raise CloudError("cannot read the device key") from None
            return r.stdout[-32:]

    def sign(self, msg: bytes) -> bytes:
        try:
            from cryptography.hazmat.primitives import serialization
            return serialization.load_pem_private_key(self.pem, None).sign(msg)
        except ImportError:
            with tempfile.TemporaryDirectory() as d:
                dp = pathlib.Path(d)
                os.chmod(d, 0o700)
                (dp / "k").write_bytes(self.pem)
                (dp / "m").write_bytes(msg)
                r = subprocess.run(["openssl", "pkeyutl", "-sign", "-inkey", str(dp / "k"), "-rawin",
                                    "-in", str(dp / "m"), "-out", str(dp / "s")], capture_output=True)
                if r.returncode:
                    raise CloudError("cannot sign with the device key") from None
                return (dp / "s").read_bytes()


def load_key(root: Root) -> DeviceKey:
    f = root.p(KEY)
    try:
        mode = f.stat().st_mode & 0o077
    except OSError:
        raise CloudError("this computer has no device key: it is not enrolled in Obuntu Cloud") from None
    if mode and root.is_real:
        raise CloudError(f"{KEY} must not be readable by others (mode 600); refusing to use it")
    return DeviceKey(f.read_bytes())


def write_private(path: pathlib.Path, data: bytes):
    """Create a root-only file atomically; never leaves a world-readable moment."""
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_name(path.name + f".{secrets.token_hex(4)}.tmp")
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(fd, "wb") as fh:
        fh.write(data)
    os.replace(tmp, path)


# --------------------------------------------------------------------------- request signing


def signing_string(method: str, path_query: str, ts: str, nonce: str, body: bytes, device_id: str) -> bytes:
    """Must match cloud/src/device.ts signingString()."""
    return (f"OBUNTU1\n{method}\n{path_query}\n{ts}\n{nonce}\n{hashlib.sha256(body).hexdigest()}\n{device_id}").encode()


def signed_headers(key: DeviceKey, device_id: str, method: str, path_query: str, body: bytes,
                   now_ms: int | None = None, nonce: str | None = None) -> dict:
    ts = str(now_ms if now_ms is not None else int(time.time() * 1000))
    nonce = nonce or secrets.token_urlsafe(12)
    sig = key.sign(signing_string(method, path_query, ts, nonce, body, device_id))
    return {"X-Obuntu-Device": device_id, "X-Obuntu-Timestamp": ts, "X-Obuntu-Nonce": nonce,
            "X-Obuntu-Signature": base64.b64encode(sig).decode()}


# --------------------------------------------------------------------------- transport


class _NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None


def http(method: str, url: str, headers: dict, body: bytes | None) -> tuple[int, bytes]:
    """HTTPS request, 30 s, size-capped, no redirects (a redirect could move a signed request elsewhere)."""
    req = urllib.request.Request(url, data=body, method=method,
                                 headers={"User-Agent": f"obuntu-cloud/{CLIENT_VERSION}", **headers})
    opener = urllib.request.build_opener(_NoRedirect)
    try:
        with opener.open(req, timeout=30) as r:
            return r.status, r.read(MAX_BODY + 1)[:MAX_BODY]
    except urllib.error.HTTPError as e:
        with e:
            return e.code, e.read(MAX_BODY + 1)[:MAX_BODY]
    except (urllib.error.URLError, OSError) as e:
        raise CloudError(f"cannot reach the service: {getattr(e, 'reason', e)}") from None


def _json(raw: bytes) -> dict:
    try:
        v = json.loads(raw.decode() or "{}")
        return v if isinstance(v, dict) else {}
    except ValueError:
        return {}


def _err(status: int, raw: bytes) -> CloudError:
    j = _json(raw)
    code = j.get("error", "")
    msg = {"invalid_code": "That join code is not valid. It may be used, expired or mistyped: ask your administrator for a new one.",
           "device_revoked": "This computer was removed by an administrator.",
           "clock_skew": "This computer's clock is wrong by more than 5 minutes; fix the time and try again.",
           "unauthenticated": "The service did not accept this computer's key."}.get(code)
    return CloudError(msg or f"the service answered {status}" + (f" ({code})" if code else ""))


# --------------------------------------------------------------------------- config


def load_cfg(root: Root) -> dict:
    return op.read_json(root.p(CFG), {}) or {}


def save_cfg(root: Root, cfg: dict):
    op.atomic_write(root.p(CFG), op.dumps(cfg), 0o644)


def enrolled(root: Root) -> bool:
    return bool(load_cfg(root).get("device_id"))


# --------------------------------------------------------------------------- enrol


def plan_text(url: str) -> str:
    return "\n".join([
        f"Join Obuntu Cloud at {url}", "",
        "This will:",
        f"  1. create a device key in {KEY} (root only; it never leaves this computer)",
        "  2. send the service: the one-time join code, this computer's host name and the PUBLIC key",
        "  3. trust the organisation's policy-signing key the service returns (shown as a fingerprint)",
        "  4. fetch the organisation's signed policy every hour and report a small check-in:",
        "     OS version, pending updates, firewall/encryption/Secure Boot state and pass/fail security checks",
        "     (no user names, files, browsing, location, IP or MAC addresses)",
        "  5. keep a local administrator and all local accounts; you can leave at any time",
    ])


def enrol(root: Root, url: str, code: str, send=http, hostname: str | None = None, runner=None,
          expect_fingerprint: str = "", log=print) -> dict:
    url = check_url(url)
    code = check_code(code)
    runner = runner or (run if root.is_real else (lambda argv: (0, "not run: test root")))
    if enrolled(root):
        raise CloudError("this computer is already enrolled in Obuntu Cloud: leave first (obuntu-enterprise leave)")
    st = op.read_json(root.p(JOIN_STATE), {}) or {}
    if st.get("kind") in ("ad", "ipa", "ldap", "policy"):
        raise CloudError(f"this computer already has an organisation ({st.get('kind')}): leave it first")
    host = (hostname or socket.gethostname()).split(".")[0].lower()[:63] or "obuntu"
    key = DeviceKey.generate()
    pub = base64.b64encode(key.public_raw()).decode()
    proof = base64.b64encode(key.sign(f"obuntu-enrol\n{code}\n{pub}\n{host}".encode())).decode()
    body = json.dumps({"code": code, "device_pubkey": pub, "hostname": host, "proof": proof,
                       "client_version": CLIENT_VERSION}).encode()
    status, raw = send("POST", url + "/v1/enrol", {"Content-Type": "application/json"}, body)
    if status != 201:
        raise _err(status, raw)
    r = _json(raw)
    try:
        tenant_pub = r["tenant_pubkey"]
        fp = op.key_fingerprint(tenant_pub)
        device_id, org = r["device_id"], str(r["org"])[:80]
        if not re.fullmatch(r"[0-9a-f]{32}", device_id):
            raise ValueError("device id")
    except (KeyError, ValueError, op.PolicyError):
        raise CloudError("the service sent an answer this computer cannot use") from None
    if expect_fingerprint and expect_fingerprint.replace(" ", "").lower() != fp.replace(" ", "").lower():
        raise CloudError(f"the organisation's key fingerprint is {fp}, not the one you expected: not joined")
    groups = [g for g in r.get("groups", []) if isinstance(g, str) and re.fullmatch(r"[A-Za-z0-9._-]{1,64}", g)]
    ring = str(r.get("ring", "standard"))[:32]
    # Everything below is local. The key is written first, then the config that refers to it.
    write_private(root.p(KEY), key.pem)
    save_cfg(root, {"url": url, "org": org, "device_id": device_id, "fingerprint": fp, "ring": ring, "groups": groups,
                    "enrolled_at": op.now_utc().isoformat(), "interval_seconds": int(r.get("interval_seconds", 3600))})
    paths = root.paths
    op.atomic_write(paths.source_cfg, op.dumps({"org": org, "url": "", "pubkeys": [tenant_pub.strip()],
                                                "host_groups": groups, "managed_by": "obuntu-cloud"}), 0o644)
    op.atomic_write(root.p(JOIN_STATE), op.dumps({"kind": "cloud", "org": org, "domain": "", "service": url,
                                                  "joined_at": op.now_utc().isoformat()}), 0o644)
    for argv in (["systemctl", "enable", "--now", "obuntu-cloud.timer"], ["systemctl", "enable", "--now", "obuntu-policy.timer"]):
        runner(argv)
    log(f"Joined {org}. Organisation key {fp}")
    return {"org": org, "device_id": device_id, "fingerprint": fp, "ring": ring, "groups": groups}


# --------------------------------------------------------------------------- inventory (no personal data)

_SAFE = re.compile(r"^[A-Za-z0-9 ._()+/-]{1,64}$")
_CHECK = re.compile(r"^[A-Z]{2,4}-\d{2}$")


def _safe(v) -> str | None:
    return v if isinstance(v, str) and _SAFE.match(v) else None


def os_pretty(root: Root) -> str | None:
    try:
        for ln in root.p("/etc/os-release").read_text().splitlines():
            if ln.startswith("PRETTY_NAME="):
                return _safe(ln.split("=", 1)[1].strip().strip('"'))
    except OSError:
        pass
    return None


def inventory(root: Root, diag: dict | None = None, uname=None) -> dict:
    """The complete check-in body. Built from an allow-list of fields: nothing else can be added by accident.

    Host name is the one identifying value (the admin needs it to know which computer this is).
    """
    if diag is None:
        diag = op.read_json(root.p("/run/obuntu/diagnostics.json"), {}) or {}
    u = uname or os.uname()
    checks = [{"id": c["id"], "pass": bool(c.get("pass"))} for c in diag.get("checks", [])
              if isinstance(c, dict) and isinstance(c.get("id"), str) and _CHECK.match(c["id"])]
    by = {c["id"]: c["pass"] for c in checks}
    cnt = lambda v: v if isinstance(v, int) and not isinstance(v, bool) and 0 <= v < 100000 else None  # noqa: E731
    locks = op.read_json(root.paths.locks_json, {}) or {}
    srv = op.load_state(root.paths)["sources"].get("server") or {}
    ce = diag.get("ce_status")
    return {
        "client_version": CLIENT_VERSION,
        "os_version": os_pretty(root),
        "kernel": _safe(getattr(u, "release", None)),
        "arch": _safe(getattr(u, "machine", None)),
        "updates_pending": cnt(diag.get("pending_total")),
        "security_updates_pending": cnt(diag.get("pending_security")),
        "reboot_required": diag.get("reboot_required") if isinstance(diag.get("reboot_required"), bool) else None,
        "disk_encrypted": by.get("CE-07"), "secure_boot": by.get("CE-06"), "firewall_enabled": by.get("CE-04"),
        "policy_serial": cnt(srv.get("serial")),
        "policy_stale": locks.get("stale") if isinstance(locks.get("stale"), bool) else None,
        "ce_status": ce if ce in ("PASS", "WARN", "FAIL") else "unknown",
        "checks": checks,
    }


# --------------------------------------------------------------------------- run helper


def run(argv: list[str], timeout: int = 120) -> tuple[int, str]:
    try:
        r = subprocess.run(argv, capture_output=True, text=True, timeout=timeout)
        return r.returncode, (r.stdout + r.stderr)
    except (OSError, subprocess.TimeoutExpired) as e:
        return 127, str(e)


# --------------------------------------------------------------------------- sync


def _signed(root: Root, cfg: dict, key: DeviceKey, method: str, path_query: str, body: bytes, send):
    h = signed_headers(key, cfg["device_id"], method, path_query, body)
    if body:
        h["Content-Type"] = "application/json"
    return send(method, cfg["url"] + path_query, h, body or None)


def apply_bundle(root: Root, raw: bytes, sig: str, name: str, runner) -> tuple[bool, str]:
    """Hand a bundle that already passed verification to obuntu-policy (it verifies again, then enforces)."""
    with tempfile.TemporaryDirectory() as d:
        f = pathlib.Path(d) / name
        f.write_bytes(raw)
        pathlib.Path(str(f) + ".minisig").write_text(sig)
        rc, out = runner(["obuntu-policy", "import", str(f), "--source", "server", "--quiet"])
    return rc == 0, out.strip()[-400:]


def fetch_policy(root: Root, send=http, runner=None, applier=None) -> dict:
    runner = runner or (run if root.is_real else (lambda argv: (0, "not run: test root")))
    cfg = load_cfg(root)
    if not cfg.get("device_id"):
        raise CloudError("not enrolled in Obuntu Cloud")
    key = load_key(root)
    paths = root.paths
    have = int((op.load_state(paths)["sources"].get("server") or {}).get("serial", 0))
    status, raw = _signed(root, cfg, key, "GET", f"/v1/device/policy?have={have}", b"", send)
    if status == 204:
        return {"changed": False, "serial": have}
    if status != 200:
        raise _err(status, raw)
    r = _json(raw)
    try:
        bundle = str(r["bundle"]).encode()
        sig = str(r["signature"])
        name = "policy.json"
    except KeyError:
        raise CloudError("the service sent a policy this computer cannot read") from None
    # The gate every policy passes, from any source: pinned key, signature, schema, org, serial, expiry, targets.
    try:
        pol, warnings, info = op.accept_bundle(bundle, sig, name, "server", paths)
    except op.PolicyError as e:
        return {"changed": False, "serial": have, "rejected": str(e)}
    ok, out = (applier or apply_bundle)(root, bundle, sig, name, runner)
    return {"changed": ok, "serial": pol["serial"] if ok else have, "warnings": warnings, "error": "" if ok else out}


def handle_actions(root: Root, actions: list, runner) -> list[str]:
    """Remote lock locks the screen. A wipe request is only RECORDED here: erasing a computer is never automatic."""
    done = []
    for a in actions if isinstance(actions, list) else []:
        if not isinstance(a, dict) or not re.fullmatch(r"[0-9a-f]{32}", str(a.get("id", ""))):
            continue
        if a.get("kind") == "lock":
            runner(["loginctl", "lock-sessions"])
        elif a.get("kind") == "wipe_request":
            op.atomic_write(root.p(WIPE), op.dumps({"id": a["id"], "requested": op.now_utc().isoformat(),
                                                    "note": "Your administrator asked for this computer to be wiped. "
                                                            "Nothing was erased; this needs a local administrator."}), 0o600)
        else:
            continue
        done.append(a["id"])
    return done


def checkin(root: Root, send=http, runner=None, diag: dict | None = None) -> dict:
    runner = runner or (run if root.is_real else (lambda argv: (0, "not run: test root")))
    cfg = load_cfg(root)
    if not cfg.get("device_id"):
        raise CloudError("not enrolled in Obuntu Cloud")
    key = load_key(root)
    body = inventory(root, diag)
    body["ack"] = cfg.get("pending_ack", [])
    status, raw = _signed(root, cfg, key, "POST", "/v1/device/checkin", json.dumps(body).encode(), send)
    if status == 401 and _json(raw).get("error") == "device_revoked":
        cfg.update(revoked=True, last_checkin={"at": op.now_utc().isoformat(), "ok": False, "error": "removed by an administrator"})
        save_cfg(root, cfg)
        raise _err(status, raw)
    if status != 200:
        raise _err(status, raw)
    r = _json(raw)
    cfg["pending_ack"] = handle_actions(root, r.get("actions", []), runner)
    cfg["last_checkin"] = {"at": op.now_utc().isoformat(), "ok": True}
    save_cfg(root, cfg)
    return {"ok": True, "actions": len(cfg["pending_ack"])}


def sync(root: Root, send=http, runner=None, applier=None) -> dict:
    """What the timer runs: policy first (so the check-in reports the new serial), then check-in. Never raises on a network outage."""
    rep: dict = {"policy": None, "checkin": None}
    cfg = load_cfg(root)
    for name, fn in (("policy", lambda: fetch_policy(root, send, runner, applier)), ("checkin", lambda: checkin(root, send, runner))):
        try:
            rep[name] = fn()
        except CloudError as e:
            rep[name] = {"error": str(e)}
    cfg = load_cfg(root)
    cfg["last_sync"] = {"at": op.now_utc().isoformat(), "ok": not any(isinstance(v, dict) and (v.get("error") or v.get("rejected")) for v in rep.values()),
                        "detail": next((v.get("error") or v.get("rejected") for v in rep.values() if isinstance(v, dict) and (v.get("error") or v.get("rejected"))), "")}
    save_cfg(root, cfg)
    rep["ok"] = cfg["last_sync"]["ok"]
    return rep


# --------------------------------------------------------------------------- leave / status


def leave(root: Root, send=http, runner=None, log=print) -> bool:
    runner = runner or (run if root.is_real else (lambda argv: (0, "not run: test root")))
    cfg = load_cfg(root)
    if not cfg.get("device_id"):
        log("This computer is not enrolled in Obuntu Cloud.")
        return True
    try:
        _signed(root, cfg, load_key(root), "POST", "/v1/device/leave", b"", send)     # best effort: offline leaves still work
    except CloudError as e:
        log(f"note: the service could not be told ({e}); ask your administrator to remove this computer")
    for argv in (["systemctl", "disable", "--now", "obuntu-cloud.timer"], ["obuntu-policy", "unenrol"]):
        log("run: " + " ".join(argv))
        runner(argv)
    for f in (KEY, CFG, WIPE):
        root.p(f).unlink(missing_ok=True)
    st = op.read_json(root.p(JOIN_STATE), {}) or {}
    if st.get("kind") == "cloud":
        root.p(JOIN_STATE).unlink(missing_ok=True)
    log("Left Obuntu Cloud. The device key was deleted; local accounts were not changed.")
    return True


def status(root: Root) -> dict:
    cfg = load_cfg(root)
    if not cfg.get("device_id"):
        return {"enrolled": False}
    srv = (op.load_state(root.paths)["sources"].get("server") or {})
    return {"enrolled": True, "org": cfg.get("org", ""), "url": cfg.get("url", ""), "fingerprint": cfg.get("fingerprint", ""),
            "ring": cfg.get("ring", ""), "groups": cfg.get("groups", []), "revoked": bool(cfg.get("revoked")),
            "policy_serial": srv.get("serial", 0), "policy_expires": srv.get("expires", ""),
            "last_sync": cfg.get("last_sync", {}), "last_checkin": cfg.get("last_checkin", {}),
            "wipe_requested": root.p(WIPE).exists()}
