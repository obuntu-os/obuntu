"""Obuntu Cloud client: enrol with a one-time join code, fetch signed policy, check in. Experimental.

The cloud service (cloud/ in the repo, a Cloudflare Worker) is an alternative to a self-hosted
Obuntu Directory. This module is everything a computer does to be managed by it:

  enrol    generate a device key (Ed25519, root-only file), prove it to the service with the one-time
           join code, pin the organisation's policy-signing key, switch on the timer
  sync     GET the newest signed policy for this device, verify it with the SAME code and the same
           pinned key as a self-hosted policy (enterprise/policy.py), apply it with `obuntu-policy`,
           then POST a check-in (inventory + security checks, nothing personal)
  leave    tell the service, remove the managed policy, delete the device key

Optional v0.2.0 hooks (all dormant until this computer has joined a cloud service):

  check-in  one signed round trip carries the report, the lock/wipe acknowledgements AND the newest policy
            (`want_policy`); a service that does not answer with an inline policy gets the old GET instead
  wipe      an administrator's wipe request is only RECORDED. The person at the computer approves or declines it
            (`wipe approve|decline`), each with explicit confirmation; nothing here ever erases a disk
  --tpm     join with a NIST P-256 key held by a TPM 2.0 (tpm2-tools) vouching for the device key; absent tools or
            hardware give a clear refusal, never a silent software fallback; `rotate-key` replaces the device key
  identity  a computer already joined to a directory (Samba AD / FreeIPA / SSSD) may pair with the cloud too
            (`identity_mode = directory`): no sssd/krb5/smb/hostname file is touched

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
import shutil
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
CLIENT_VERSION = "0.2.0"
TPM_DIR = "/etc/obuntu/enterprise/cloud-tpm"
DIRECTORY_KINDS = ("ad", "ipa", "ldap", "obuntu")
REALM_RE = re.compile(r"^[A-Za-z0-9]([A-Za-z0-9.-]{0,124}[A-Za-z0-9])?$")
REPORT_STATES = ("approved_locally", "declined_locally", "completed")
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


# --------------------------------------------------------------------------- optional TPM 2.0

class Tpm:
    """A NIST P-256 attestation key inside a TPM 2.0, driven through tpm2-tools. Used only with `--tpm`.

    The key's blobs (useless without this TPM) live in TPM_DIR; the primary is re-derived each time. Everything
    that needs the hardware is behind available(), so a computer without a TPM or without tpm2-tools gets a plain
    "not available" and never a half-finished join. Signatures are raw r||s, which is what the service verifies.
    """
    TOOLS = ("tpm2_createprimary", "tpm2_create", "tpm2_load", "tpm2_readpublic", "tpm2_sign")
    DEVICES = ("/dev/tpmrm0", "/dev/tpm0")

    def __init__(self, root: "Root | None" = None, runner=None, which=shutil.which, exists=os.path.exists):
        self.root = root or Root()
        self.runner = runner or self._run
        self.which = which
        self.exists = exists

    @staticmethod
    def _run(argv: list[str], cwd: str) -> tuple[int, str]:
        try:
            r = subprocess.run(argv, capture_output=True, text=True, timeout=60, cwd=cwd)
            return r.returncode, (r.stdout + r.stderr).strip()
        except (OSError, subprocess.TimeoutExpired) as e:
            return 127, str(e)

    def missing(self) -> str:
        """Why the TPM cannot be used, or '' when it can."""
        gone = [t for t in self.TOOLS if not self.which(t)]
        if gone:
            return "the TPM tools are not installed (apt install tpm2-tools): " + ", ".join(gone)
        if not any(self.exists(d) for d in self.DEVICES):
            return "this computer has no TPM 2.0 device"
        return ""

    def available(self) -> bool:
        return not self.missing()

    def attest(self, message: bytes) -> tuple[str, str]:
        """(base64 AK public key as DER SPKI, base64 raw r||s signature over `message`)."""
        why = self.missing()
        if why:
            raise CloudError("a TPM was asked for, but " + why)
        store = self.root.p(TPM_DIR)
        store.mkdir(parents=True, exist_ok=True)
        os.chmod(store, 0o700)
        with tempfile.TemporaryDirectory() as d:
            os.chmod(d, 0o700)
            dp = pathlib.Path(d)

            def step(*argv):
                rc, out = self.runner(list(argv), d)
                if rc:
                    raise CloudError(f"the TPM refused {argv[0]}: {out[-200:]}")
            step("tpm2_createprimary", "-C", "o", "-G", "ecc256", "-g", "sha256", "-c", "primary.ctx")
            if not (store / "ak.pub").exists():
                step("tpm2_create", "-C", "primary.ctx", "-G", "ecc256:ecdsa-sha256", "-g", "sha256",
                     "-a", "fixedtpm|fixedparent|sensitivedataorigin|userwithauth|sign", "-u", "ak.pub", "-r", "ak.priv")
                for n in ("ak.pub", "ak.priv"):
                    write_private(store / n, (dp / n).read_bytes())
            else:
                for n in ("ak.pub", "ak.priv"):
                    (dp / n).write_bytes((store / n).read_bytes())
            step("tpm2_load", "-C", "primary.ctx", "-u", "ak.pub", "-r", "ak.priv", "-c", "ak.ctx")
            step("tpm2_readpublic", "-c", "ak.ctx", "-f", "der", "-o", "ak.der")
            (dp / "msg").write_bytes(message)
            step("tpm2_sign", "-c", "ak.ctx", "-g", "sha256", "-s", "ecdsa", "-f", "plain", "-o", "sig.bin", "msg")
            return (base64.b64encode((dp / "ak.der").read_bytes()).decode(),
                    base64.b64encode((dp / "sig.bin").read_bytes()).decode())


def _tpm_for(root: "Root", tpm) -> "Tpm | None":
    if not tpm:
        return None
    return Tpm(root) if tpm is True else tpm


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
           "unauthenticated": "The service did not accept this computer's key.",
           "tpm_required": "This join code needs a TPM 2.0 backed key: join again with --tpm.",
           "bad_tpm_attestation": "The service did not accept the TPM's proof for this key.",
           "tpm_downgrade_refused": "This computer's key is TPM backed and cannot be replaced by a software key.",
           "bad_proof": "The service did not accept the proof for the new key."}.get(code)
    return CloudError(msg or f"the service answered {status}" + (f" ({code})" if code else ""))


# --------------------------------------------------------------------------- config


def load_cfg(root: Root) -> dict:
    return op.read_json(root.p(CFG), {}) or {}


def save_cfg(root: Root, cfg: dict):
    op.atomic_write(root.p(CFG), op.dumps(cfg), 0o644)


def enrolled(root: Root) -> bool:
    return bool(load_cfg(root).get("device_id"))


# --------------------------------------------------------------------------- enrol


def plan_text(url: str, tpm: bool = False, directory_realm: str = "") -> str:
    extra = []
    if tpm:
        extra.append("  + the device key is vouched for by this computer's TPM 2.0 (a P-256 key that never leaves it)")
    if directory_realm:
        extra.append(f"  + this computer stays in its directory ({directory_realm}); only the realm name is shared, and no "
                     "sign-in, Kerberos or SSSD setting is changed")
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
        *extra,
    ])


def directory_identity(root: Root, realm: str = "") -> tuple[str, dict]:
    """(realm, directory source config) for a computer that is already in a directory. Raises when it is not."""
    st = op.read_json(root.p(JOIN_STATE), {}) or {}
    if st.get("kind") not in DIRECTORY_KINDS:
        raise CloudError("pairing with a directory needs this computer to be joined to one first (Samba AD, FreeIPA or LDAP)")
    r = (realm or st.get("domain") or "").strip()
    if not REALM_RE.match(r):
        raise CloudError("give the directory realm, like CORP.EXAMPLE.COM")
    cfg = op.load_source_cfg(root.paths)
    if cfg.get("url"):
        raise CloudError("this computer already fetches a policy from a web address: that slot is taken, so it cannot also use Obuntu Cloud")
    return r.upper(), cfg


def enrol(root: Root, url: str, code: str, send=http, hostname: str | None = None, runner=None,
          expect_fingerprint: str = "", log=print, tpm=False, directory: bool = False, directory_realm: str = "") -> dict:
    url = check_url(url)
    code = check_code(code)
    runner = runner or (run if root.is_real else (lambda argv: (0, "not run: test root")))
    if enrolled(root):
        raise CloudError("this computer is already enrolled in Obuntu Cloud: leave first (obuntu-enterprise leave)")
    st = op.read_json(root.p(JOIN_STATE), {}) or {}
    realm, dir_cfg = "", {}
    if directory:
        realm, dir_cfg = directory_identity(root, directory_realm)
    elif st.get("kind") in ("ad", "ipa", "ldap", "policy"):
        raise CloudError(f"this computer already has an organisation ({st.get('kind')}): leave it first"
                         + (" (or pair with it: join --cloud ... --with-directory)" if st.get("kind") in DIRECTORY_KINDS else ""))
    tpm_impl = _tpm_for(root, tpm)
    if tpm_impl is not None and not tpm_impl.available():     # before anything is created or sent
        raise CloudError("--tpm was asked for, but " + tpm_impl.missing() + ". Nothing was changed; join without --tpm to use a software key.")
    host = (hostname or socket.gethostname()).split(".")[0].lower()[:63] or "obuntu"
    key = DeviceKey.generate()
    pub = base64.b64encode(key.public_raw()).decode()
    proof = base64.b64encode(key.sign(f"obuntu-enrol\n{code}\n{pub}\n{host}".encode())).decode()
    req = {"code": code, "device_pubkey": pub, "hostname": host, "proof": proof, "client_version": CLIENT_VERSION}
    if tpm_impl is not None:
        ak, quote = tpm_impl.attest(f"obuntu-tpm2\n{code}\n{pub}\n{host}".encode())
        req.update(key_type="tpm2", tpm_ak_pubkey=ak, tpm_quote_sig=quote)
    if directory:
        req.update(identity_mode="directory", directory_realm=realm)
    status, raw = send("POST", url + "/v1/enrol", {"Content-Type": "application/json"}, json.dumps(req).encode())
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
    cfg = {"url": url, "org": org, "device_id": device_id, "fingerprint": fp, "ring": ring, "groups": groups,
           "enrolled_at": op.now_utc().isoformat(), "interval_seconds": int(r.get("interval_seconds", 3600)),
           "key_type": "tpm2" if tpm_impl is not None else "software"}
    if directory:
        cfg.update(identity_mode="directory", directory_realm=realm)
    save_cfg(root, cfg)
    paths = root.paths
    if directory:
        # Pair beside the directory: the cloud's key and organisation are pinned for the `server` source ONLY, the
        # directory's own trust, join state and sign-in configuration are left exactly as they are.
        dir_cfg.setdefault("source_pubkeys", {})["server"] = [tenant_pub.strip()]
        dir_cfg.setdefault("source_orgs", {})["server"] = org
        dir_cfg.setdefault("source_host_groups", {})["server"] = groups
        dir_cfg["cloud_paired"] = True
        op.atomic_write(paths.source_cfg, op.dumps(dir_cfg), 0o644)
    else:
        op.atomic_write(paths.source_cfg, op.dumps({"org": org, "url": "", "pubkeys": [tenant_pub.strip()],
                                                    "host_groups": groups, "managed_by": "obuntu-cloud"}), 0o644)
        op.atomic_write(root.p(JOIN_STATE), op.dumps({"kind": "cloud", "org": org, "domain": "", "service": url,
                                                      "joined_at": op.now_utc().isoformat()}), 0o644)
    for argv in (["systemctl", "enable", "--now", "obuntu-cloud.timer"], ["systemctl", "enable", "--now", "obuntu-policy.timer"]):
        runner(argv)
    log(f"Joined {org}. Organisation key {fp}")
    return {"org": org, "device_id": device_id, "fingerprint": fp, "ring": ring, "groups": groups,
            "key_type": cfg["key_type"], "identity_mode": cfg.get("identity_mode", "local")}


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
    cfg = load_cfg(root)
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
        **({"identity_mode": "directory", "directory_realm": cfg["directory_realm"]}
           if cfg.get("identity_mode") == "directory" and REALM_RE.match(str(cfg.get("directory_realm", ""))) else {}),
        **({"tpm_backed": True} if cfg.get("key_type") == "tpm2" else {}),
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


def _have(root: Root) -> int:
    return int((op.load_state(root.paths)["sources"].get("server") or {}).get("serial", 0))


def apply_policy_payload(root: Root, r: dict, have: int, runner, applier=None) -> dict:
    """One policy answer ({bundle, signature}) from either GET /v1/device/policy or an inline check-in reply."""
    try:
        bundle = str(r["bundle"]).encode()
        sig = str(r["signature"])
        name = "policy.json"
    except KeyError:
        raise CloudError("the service sent a policy this computer cannot read") from None
    # The gate every policy passes, from any source: pinned key, signature, schema, org, serial, expiry, targets.
    try:
        pol, warnings, info = op.accept_bundle(bundle, sig, name, "server", root.paths)
    except op.PolicyError as e:
        return {"changed": False, "serial": have, "rejected": str(e)}
    ok, out = (applier or apply_bundle)(root, bundle, sig, name, runner)
    return {"changed": ok, "serial": pol["serial"] if ok else have, "warnings": warnings, "error": "" if ok else out}


def fetch_policy(root: Root, send=http, runner=None, applier=None) -> dict:
    """The two-request path (and the fallback for a service that does not answer with an inline policy)."""
    runner = runner or (run if root.is_real else (lambda argv: (0, "not run: test root")))
    cfg = load_cfg(root)
    if not cfg.get("device_id"):
        raise CloudError("not enrolled in Obuntu Cloud")
    key = load_key(root)
    have = _have(root)
    status, raw = _signed(root, cfg, key, "GET", f"/v1/device/policy?have={have}", b"", send)
    if status == 204:
        return {"changed": False, "serial": have}
    if status != 200:
        raise _err(status, raw)
    return apply_policy_payload(root, _json(raw), have, runner, applier)


# --------------------------------------------------------------------------- actions: lock, wipe lifecycle

ACTION_ID = re.compile(r"[0-9a-f]{32}")


def wipe_record(root: Root) -> dict:
    return op.read_json(root.p(WIPE), {}) or {}


def _queue_report(cfg: dict, action_id: str, status: str):
    rep = {"id": action_id, "status": status}
    if rep not in cfg.setdefault("pending_reports", []):
        cfg["pending_reports"].append(rep)


def handle_actions(root: Root, actions: list, runner) -> list[str]:
    """Remote lock locks the screen. A wipe request is only RECORDED here (state `pending`): erasing a computer is
    never automatic, and it needs the person at the computer to answer it (wipe_respond)."""
    done = []
    for a in actions if isinstance(actions, list) else []:
        if not isinstance(a, dict) or not ACTION_ID.fullmatch(str(a.get("id", ""))):
            continue
        if a.get("kind") == "lock":
            runner(["loginctl", "lock-sessions"])
        elif a.get("kind") == "wipe_request":
            if wipe_record(root).get("id") != a["id"]:          # a repeat delivery never resets an answer
                op.atomic_write(root.p(WIPE), op.dumps({"id": a["id"], "requested": op.now_utc().isoformat(), "state": "pending",
                                                        "note": "Your administrator asked for this computer to be wiped. "
                                                                "Nothing was erased; this needs a local administrator "
                                                                "(obuntu-enterprise cloud wipe approve|decline)."}), 0o600)
        else:
            continue
        done.append(a["id"])
    return done


def handle_cancels(root: Root, cfg: dict, ids) -> list[str]:
    """The administrator took a request back: forget it here, and stop reporting on it."""
    gone = []
    for i in ids if isinstance(ids, list) else []:
        if not isinstance(i, str) or not ACTION_ID.fullmatch(i):
            continue
        if wipe_record(root).get("id") == i:
            root.p(WIPE).unlink(missing_ok=True)
        cfg["pending_reports"] = [x for x in cfg.get("pending_reports", []) if x.get("id") != i]
        cfg["pending_ack"] = [x for x in cfg.get("pending_ack", []) if x != i]
        gone.append(i)
    return gone


def wipe_respond(root: Root, decision: str, confirmed: bool = False) -> dict:
    """The local answer to a wipe request: approve | decline | complete. Always needs `confirmed=True`, which the
    caller may only set after the person at the computer said so. Nothing here erases anything: `approve` records
    the permission, `complete` records that the organisation's own wipe procedure has been carried out."""
    want = {"approve": ("pending", "approved_locally"), "decline": ("pending", "declined_locally"),
            "complete": ("approved_locally", "completed")}.get(decision)
    if not want:
        raise CloudError("wipe: approve | decline | complete")
    if not confirmed:
        raise CloudError("a wipe answer needs explicit confirmation from the person at this computer")
    cfg = load_cfg(root)
    if not cfg.get("device_id"):
        raise CloudError("not enrolled in Obuntu Cloud")
    rec = wipe_record(root)
    if not rec.get("id"):
        raise CloudError("there is no wipe request for this computer")
    if rec.get("state", "pending") != want[0]:
        raise CloudError(f"the wipe request is {rec.get('state', 'pending')}: it cannot be {want[1].replace('_', ' ')} now")
    rec.update(state=want[1], answered=op.now_utc().isoformat())
    op.atomic_write(root.p(WIPE), op.dumps(rec), 0o600)
    _queue_report(cfg, rec["id"], want[1])
    save_cfg(root, cfg)
    return {"id": rec["id"], "state": want[1], "erased_anything": False}


# --------------------------------------------------------------------------- check-in and sync


def checkin(root: Root, send=http, runner=None, diag: dict | None = None, want_policy: bool = True, applier=None) -> dict:
    """ONE signed request: the report, acknowledgements, local wipe answers and (want_policy) the newest policy.

    `policy_inline` says whether the service answered with a `policy` member at all; a service that predates v0.2.0
    ignores `want_policy`, and the caller then falls back to fetch_policy(). The report carries the policy serial
    from BEFORE this answer was applied; the next check-in shows the new one."""
    runner = runner or (run if root.is_real else (lambda argv: (0, "not run: test root")))
    cfg = load_cfg(root)
    if not cfg.get("device_id"):
        raise CloudError("not enrolled in Obuntu Cloud")
    key = load_key(root)
    body = inventory(root, diag)
    body["ack"] = cfg.get("pending_ack", [])
    sending = [x for x in cfg.get("pending_reports", []) if isinstance(x, dict) and x.get("status") in REPORT_STATES][:20]
    if sending:
        body["action_reports"] = sending
    have = _have(root)
    if want_policy:
        body.update(want_policy=True, have_policy=have)
    status, raw = _signed(root, cfg, key, "POST", "/v1/device/checkin", json.dumps(body).encode(), send)
    if status == 401 and _json(raw).get("error") == "device_revoked":
        cfg.update(revoked=True, last_checkin={"at": op.now_utc().isoformat(), "ok": False, "error": "removed by an administrator"})
        save_cfg(root, cfg)
        raise _err(status, raw)
    if status != 200:
        raise _err(status, raw)
    r = _json(raw)
    cfg["pending_ack"] = handle_actions(root, r.get("actions", []), runner)
    cancelled = handle_cancels(root, cfg, r.get("cancel_actions", []))
    cfg["pending_reports"] = [x for x in cfg.get("pending_reports", []) if x not in sending]
    cfg["last_checkin"] = {"at": op.now_utc().isoformat(), "ok": True}
    save_cfg(root, cfg)                                   # the acknowledgements are safe before the policy is applied
    out = {"ok": True, "actions": len(cfg["pending_ack"]), "cancelled": len(cancelled), "reports": len(sending),
           "policy_inline": bool(want_policy and "policy" in r), "policy": None}
    if out["policy_inline"]:
        p = r["policy"]
        try:
            out["policy"] = apply_policy_payload(root, p, have, runner, applier) if isinstance(p, dict) \
                else {"changed": False, "serial": have}
        except CloudError as e:
            out["policy"] = {"error": str(e)}
    return out


def sync(root: Root, send=http, runner=None, applier=None) -> dict:
    """What the timer runs: one check-in that also brings the policy; the older two-request path only when the
    service did not send one inline. Never raises on a network outage."""
    rep: dict = {"policy": None, "checkin": None}
    ci = None
    try:
        ci = checkin(root, send, runner, applier=applier)
        rep["policy"] = ci.pop("policy")
        rep["checkin"] = ci
    except CloudError as e:
        rep["checkin"] = {"error": str(e)}
    if (ci is None or not ci["policy_inline"]) and not load_cfg(root).get("revoked"):
        try:
            rep["policy"] = fetch_policy(root, send, runner, applier)
        except CloudError as e:
            rep["policy"] = {"error": str(e)}
    elif rep["policy"] is None:
        rep["policy"] = {"changed": False, "serial": _have(root)}
    cfg = load_cfg(root)
    bad = [v for v in rep.values() if isinstance(v, dict) and (v.get("error") or v.get("rejected"))]
    cfg["last_sync"] = {"at": op.now_utc().isoformat(), "ok": not bad,
                        "detail": (bad[0].get("error") or bad[0].get("rejected")) if bad else ""}
    save_cfg(root, cfg)
    rep["ok"] = cfg["last_sync"]["ok"]
    return rep


# --------------------------------------------------------------------------- rotate the device key


def rotate_key(root: Root, send=http, tpm=False, log=print) -> dict:
    """Replace the device key. The new key is on disk before the service hears about it and only takes the old
    key's place once the service said yes, so a failure at any point leaves this computer able to check in."""
    cfg = load_cfg(root)
    if not cfg.get("device_id"):
        raise CloudError("not enrolled in Obuntu Cloud")
    was_tpm = cfg.get("key_type") == "tpm2"
    tpm_impl = _tpm_for(root, tpm or was_tpm)
    if tpm_impl is not None and not tpm_impl.available():
        raise CloudError(("this computer's key is TPM backed and cannot go back to a software key, but " if was_tpm
                          else "--tpm was asked for, but ") + tpm_impl.missing() + ". Nothing was changed.")
    old = load_key(root)
    new = DeviceKey.generate()
    pub = base64.b64encode(new.public_raw()).decode()
    did = cfg["device_id"]
    body = {"new_pubkey": pub, "client_version": CLIENT_VERSION,
            "proof": base64.b64encode(new.sign(f"obuntu-rotate\n{did}\n{pub}".encode())).decode()}
    if tpm_impl is not None:
        ak, quote = tpm_impl.attest(f"obuntu-tpm2-rotate\n{did}\n{pub}".encode())
        body.update(key_type="tpm2", tpm_ak_pubkey=ak, tpm_quote_sig=quote)
    pending = root.p(KEY + ".new")
    write_private(pending, new.pem)
    try:
        status, raw = _signed(root, cfg, old, "POST", "/v1/device/rotate-key", json.dumps(body).encode(), send)
        if status != 200:
            raise _err(status, raw)
    except CloudError:
        pending.unlink(missing_ok=True)
        raise
    os.replace(pending, root.p(KEY))
    cfg.update(key_type=_json(raw).get("key_type") or ("tpm2" if tpm_impl is not None else "software"),
               key_rotated_at=op.now_utc().isoformat())
    save_cfg(root, cfg)
    log("Device key replaced.")
    return {"rotated": True, "key_type": cfg["key_type"]}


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
    log("run: systemctl disable --now obuntu-cloud.timer")
    runner(["systemctl", "disable", "--now", "obuntu-cloud.timer"])
    if cfg.get("identity_mode") == "directory":
        # The directory keeps its policy source, timer and bundles: only what the cloud added is taken out again.
        sc = op.load_source_cfg(root.paths)
        for k in ("source_pubkeys", "source_orgs", "source_host_groups"):
            (sc.get(k) or {}).pop("server", None)
            if k in sc and not sc[k]:
                del sc[k]
        sc.pop("cloud_paired", None)
        op.atomic_write(root.paths.source_cfg, op.dumps(sc), 0o644)
        op.drop_bundle("server", root.paths)
        log("run: obuntu-policy apply --quiet")
        runner(["obuntu-policy", "apply", "--quiet"])
    else:
        log("run: obuntu-policy unenrol")
        runner(["obuntu-policy", "unenrol"])
    for f in (KEY, KEY + ".new", CFG, WIPE):
        root.p(f).unlink(missing_ok=True)
    shutil.rmtree(root.p(TPM_DIR), ignore_errors=True)
    st = op.read_json(root.p(JOIN_STATE), {}) or {}
    if st.get("kind") == "cloud":
        root.p(JOIN_STATE).unlink(missing_ok=True)
    log("Left Obuntu Cloud. The device key was deleted; local accounts"
        + (" and the directory join" if cfg.get("identity_mode") == "directory" else "") + " were not changed.")
    return True


def status(root: Root) -> dict:
    cfg = load_cfg(root)
    if not cfg.get("device_id"):
        return {"enrolled": False}
    srv = (op.load_state(root.paths)["sources"].get("server") or {})
    wipe = wipe_record(root)
    return {"enrolled": True, "org": cfg.get("org", ""), "url": cfg.get("url", ""), "fingerprint": cfg.get("fingerprint", ""),
            "ring": cfg.get("ring", ""), "groups": cfg.get("groups", []), "revoked": bool(cfg.get("revoked")),
            "policy_serial": srv.get("serial", 0), "policy_expires": srv.get("expires", ""),
            "last_sync": cfg.get("last_sync", {}), "last_checkin": cfg.get("last_checkin", {}),
            "key_type": cfg.get("key_type", "software"), "identity_mode": cfg.get("identity_mode", "local"),
            "directory_realm": cfg.get("directory_realm", ""),
            "wipe_requested": bool(wipe.get("id")), "wipe_state": wipe.get("state", "pending") if wipe.get("id") else "",
            "pending_reports": len(cfg.get("pending_reports", []))}
