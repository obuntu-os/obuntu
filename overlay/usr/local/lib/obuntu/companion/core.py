"""Phone companion: state, keys, pairing, request signatures, replay protection, rate limits, interface choice.

No network I/O here (server.py does that) and no desktop I/O (cards.py), so every rule is unit-tested.
Crypto: ECDSA P-256 (the phone's WebCrypto key signs each request; this computer's identity key signs each
response and is the TLS certificate's key), ECDH P-256 + HKDF + AES-GCM for a password sent from the phone
(end to end: only this computer's `enc` key can open it). Everything is `cryptography` (python3-cryptography).
"""
from __future__ import annotations

import base64
import ctypes
import ctypes.util
import datetime
import fcntl
import hashlib
import hmac
import ipaddress
import json
import os
import pathlib
import re
import plistlib
import pwd
import secrets
import subprocess
import threading
import time
import uuid
from typing import Any, Callable

from cryptography import x509
from cryptography.exceptions import InvalidSignature
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec, utils as asym_utils
from cryptography.hazmat.primitives.ciphers.aead import AESGCM
from cryptography.hazmat.primitives.kdf.hkdf import HKDF
from cryptography.x509.oid import NameOID

DEFAULT_PORT = 47800
PAIR_TTL_S = 120.0          # a pairing QR works for 2 minutes, once
SESSION_TTL_S = 900.0       # a signed-in phone session lasts 15 minutes
SKEW_S = 60.0               # request timestamps may be this far off
MAX_DEVICES = 8
MAX_BODY = 8192
NAME_MAX = 32
PW_INFO = b"obuntu-phone/pw/v1|"
PW_INFO_PQ = b"obuntu-phone/pw/v2-mlkem768-p256|"
PQ_TAG = 0x02            # first byte of a hybrid blob (a v1 blob starts with 0x04, the uncompressed P-256 point)
_NONCE_RE = re.compile(r"^[A-Za-z0-9_-]{16,64}$")
_ID_RE = re.compile(r"^[0-9a-f]{16}$")


# --------------------------------------------------------------------------- paths and small helpers

def _xdg(var: str, fallback: str) -> pathlib.Path:
    return pathlib.Path(os.environ.get(var) or (pathlib.Path.home() / fallback))


def config_dir() -> pathlib.Path:
    d = _xdg("XDG_CONFIG_HOME", ".config") / "obuntu" / "phone"
    d.mkdir(parents=True, exist_ok=True, mode=0o700)
    os.chmod(d, 0o700)
    return d


def run_dir() -> pathlib.Path:
    base = os.environ.get("XDG_RUNTIME_DIR")
    d = (pathlib.Path(base) if base and pathlib.Path(base).is_dir() else _xdg("XDG_STATE_HOME", ".local/state")) / "obuntu" / "phone"
    d.mkdir(parents=True, exist_ok=True, mode=0o700)
    os.chmod(d, 0o700)
    return d


def b64u(b: bytes) -> str:
    return base64.urlsafe_b64encode(b).rstrip(b"=").decode()


def unb64u(s: str) -> bytes:
    s = str(s)
    return base64.urlsafe_b64decode(s + "=" * (-len(s) % 4))


def write_private(path: pathlib.Path, data: bytes) -> None:
    tmp = path.with_name(path.name + f".{os.getpid()}.{threading.get_ident()}.tmp")
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC | getattr(os, "O_NOFOLLOW", 0), 0o600)
    try:
        with os.fdopen(fd, "wb") as f:
            f.write(data)
        os.replace(tmp, path)
    except Exception:
        tmp.unlink(missing_ok=True)
        raise


class _Lock:
    """An exclusive flock on a file next to the data, so the server and the command line never write at once."""
    def __init__(self, path: pathlib.Path) -> None:
        self.path = path.with_name(path.name + ".lock")

    def __enter__(self):
        self.fd = os.open(self.path, os.O_RDWR | os.O_CREAT, 0o600)
        fcntl.flock(self.fd, fcntl.LOCK_EX)
        return self

    def __exit__(self, *a):
        fcntl.flock(self.fd, fcntl.LOCK_UN)
        os.close(self.fd)


# --------------------------------------------------------------------------- settings and policy

def load_config(path: pathlib.Path | None = None) -> dict[str, Any]:
    cfg = {"enabled": False, "interfaces": [], "port": DEFAULT_PORT}
    try:
        raw = json.loads((path or config_dir() / "phone.json").read_text())
        if isinstance(raw, dict):
            cfg["enabled"] = raw.get("enabled") is True
            cfg["interfaces"] = [str(x)[:32] for x in raw.get("interfaces", []) if isinstance(x, str)][:8]
            p = raw.get("port")
            cfg["port"] = p if isinstance(p, int) and 1024 <= p <= 65535 else DEFAULT_PORT
    except (OSError, ValueError):
        pass
    return cfg


def policy_requires_pq() -> bool:
    """Organisation policy [computer] phone_require_post_quantum = true: passwords from a phone must use the
    ML-KEM-768 + P-256 hybrid (phones that cannot do it are refused instead of falling back)."""
    try:
        from ai import providers as ap
        return bool(ap.load_full_policy()["computer"].get("phone_require_post_quantum", False))
    except Exception:
        return False


MIN_PAIR_AGE_MAX_HOURS = 720


def _clamp_pair_hours(val: Any) -> int:
    if isinstance(val, bool):
        return 0
    try:
        n = int(val)
    except (TypeError, ValueError):
        return 0
    return max(0, min(MIN_PAIR_AGE_MAX_HOURS, n))


def policy_min_pair_age_hours(c: dict[str, Any] | None = None) -> int:
    """Organisation policy [computer] phone_polkit_min_pair_hours: minimum hours a phone must be paired before
    it may answer root / permission prompts (0 = no cooling-off period)."""
    if c is None:
        try:
            from ai import providers as ap
            c = ap.load_full_policy()["computer"]
        except Exception:
            return 0
    return _clamp_pair_hours(c.get("phone_polkit_min_pair_hours", 0))


def policy_requires_webauthn_uv(c: dict[str, Any] | None = None) -> bool:
    """Organisation policy [computer] phone_require_webauthn_uv = true: require a verified WebAuthn user-verification
    assertion before accepting administrator passwords from the phone."""
    if c is None:
        try:
            from ai import providers as ap
            c = ap.load_full_policy()["computer"]
        except Exception:
            return False
    return bool(c.get("phone_require_webauthn_uv", False))


def save_config(cfg: dict[str, Any], path: pathlib.Path | None = None) -> None:
    p = path or config_dir() / "phone.json"
    with _Lock(p):
        write_private(p, json.dumps({k: cfg[k] for k in ("enabled", "interfaces", "port")}, indent=1).encode())


def load_prefs(path: pathlib.Path | None = None) -> dict[str, Any]:
    """Small switches kept apart from phone.json: allow_while_locked (default ON), require_pq (default OFF),
    all_alerts (default OFF), min_pair_age_hours (default 0; e.g. 24 for the 24-hour cooling-off rule before a newly
    paired phone can approve root / permission prompts), and require_webauthn_uv (default OFF: require platform
    WebAuthn user-verification before accepting system-auth passwords)."""
    prefs: dict[str, Any] = {
        "allow_while_locked": True,
        "require_pq": False,
        "all_alerts": False,
        "min_pair_age_hours": 0,
        "require_webauthn_uv": False,
    }
    try:
        raw = json.loads((path or config_dir() / "prefs.json").read_text())
        if isinstance(raw, dict):
            for k in ("allow_while_locked", "require_pq", "all_alerts", "require_webauthn_uv"):
                if isinstance(raw.get(k), bool):
                    prefs[k] = raw[k]
            if "min_pair_age_hours" in raw:
                prefs["min_pair_age_hours"] = _clamp_pair_hours(raw.get("min_pair_age_hours"))
    except (OSError, ValueError):
        pass
    return prefs


def save_prefs(prefs: dict[str, Any], path: pathlib.Path | None = None) -> None:
    p = path or config_dir() / "prefs.json"
    with _Lock(p):
        write_private(p, json.dumps({
            "allow_while_locked": bool(prefs.get("allow_while_locked", True)),
            "require_pq": bool(prefs.get("require_pq", False)),
            "all_alerts": bool(prefs.get("all_alerts", False)),
            "min_pair_age_hours": _clamp_pair_hours(prefs.get("min_pair_age_hours", 0)),
            "require_webauthn_uv": bool(prefs.get("require_webauthn_uv", False)),
        }, indent=1).encode())


def require_pq(prefs: dict[str, Any] | None = None) -> bool:
    """The person's switch (prefs.json require_pq) or organisation policy [computer] phone_require_post_quantum."""
    p = prefs if prefs is not None else load_prefs()
    return bool(p.get("require_pq")) or policy_requires_pq()


def effective_min_pair_age_hours(prefs: dict[str, Any] | None = None, c: dict[str, Any] | None = None) -> int:
    """Effective minimum pairing age (in hours) before a phone may approve root / permission prompts."""
    p = prefs if prefs is not None else load_prefs()
    return max(_clamp_pair_hours(p.get("min_pair_age_hours", 0)), policy_min_pair_age_hours(c))


def require_webauthn_uv(prefs: dict[str, Any] | None = None, c: dict[str, Any] | None = None) -> bool:
    """True when either the user or organisation policy requires WebAuthn UV before root passwords."""
    p = prefs if prefs is not None else load_prefs()
    return bool(p.get("require_webauthn_uv")) or policy_requires_webauthn_uv(c)


def format_wait(seconds: int) -> str:
    """Human-readable remaining cooling-off duration (e.g. '23h 15m', '45m', '1m')."""
    s = max(0, int(seconds))
    mins = (s + 59) // 60
    h, m = divmod(mins, 60)
    if h and m:
        return f"{h}h {m}m"
    if h:
        return f"{h}h"
    return f"{max(1, m)}m"


def device_polkit_eligible(dev: dict[str, Any], *, min_age_hours: int | None = None,
                           now: float | None = None) -> tuple[bool, int]:
    """Return (eligible, wait_seconds) for one paired phone to answer root / permission prompts.

    Checks the per-phone allow_polkit switch and, when min_age_hours > 0, enforces that the phone
    has been paired for at least min_age_hours hours (failing closed if `added` is missing or unparseable).
    """
    if not dev or not dev.get("allow_polkit"):
        return False, 0
    hours = effective_min_pair_age_hours() if min_age_hours is None else _clamp_pair_hours(min_age_hours)
    if hours <= 0:
        return True, 0
    need = hours * 3600
    added_raw = str(dev.get("added") or "").strip()
    if not added_raw:
        return False, need
    try:
        dt = datetime.datetime.fromisoformat(added_raw.replace("Z", "+00:00"))
        if dt.tzinfo is None:
            dt = dt.replace(tzinfo=datetime.timezone.utc)
        added_ts = dt.timestamp()
    except ValueError:
        return False, need
    cur = time.time() if now is None else float(now)
    rem = need - (cur - added_ts)
    if rem <= 0:
        return True, 0
    return False, int(rem) + (1 if rem > int(rem) else 0)


def policy_allows_while_locked(c: dict[str, Any] | None = None) -> tuple[bool, str]:
    """Organisation policy [computer] allow_phone_while_locked = false stops phone prompts while the screen is locked
    (unset: allowed, behind the person's own switch). Fails closed when the policy cannot be read."""
    if c is None:
        try:
            from ai import providers as ap
            c = ap.load_full_policy()["computer"]
        except Exception:
            return False, "Obuntu could not read the policy."
    if c.get("allow_phone_while_locked", True) is False:
        return False, "Phone prompts while the screen is locked are turned off by your organisation."
    return True, ""


def locked_prompts_allowed(prefs: dict[str, Any] | None = None, policy: Callable[[], tuple[bool, str]] | None = None) -> tuple[bool, str]:
    """May a phone be asked while the screen is locked? (the person's switch AND organisation policy)"""
    if not (prefs if prefs is not None else load_prefs()).get("allow_while_locked", True):
        return False, "Phone prompts while the screen is locked are off (obuntu-phone locked on)."
    return (policy or policy_allows_while_locked)()


def screen_locked() -> bool:
    """Is this computer's screen locked? (lockstate.py; assumed unlocked when it cannot be told)"""
    try:
        import lockstate
        return bool(lockstate.is_locked())
    except Exception:
        return False


def phone_prompts_gate(devices: list[dict[str, Any]], enabled: bool, *, policy: Callable[[], tuple[bool, str]] | None = None,
                       polkit_policy: Callable[[], tuple[bool, str]] | None = None, locked: Callable[[], bool] | None = None,
                       prefs: dict[str, Any] | None = None, locked_policy: Callable[[], tuple[bool, str]] | None = None,
                       now: float | None = None, min_age_hours: int | None = None) -> tuple[bool, str]:
    """May a root / permission prompt (polkit, sudo, USB, Obuntu approvals) be offered to a phone right now?
    companion on + organisation allows it + allow_phone_polkit + at least one eligible paired phone (meeting any
    configured pairing cooling-off age), and while the screen is locked also allow_while_locked (default on) +
    organisation allow_phone_while_locked. The lock screen itself is never touched."""
    ok, why = (policy or policy_allows)()
    if ok and not enabled:
        ok, why = False, "The phone companion is off."
    if not ok:
        return False, why
    ok, why = (polkit_policy or policy_allows_polkit)()
    if not ok:
        return False, why
    polkit_devs = [d for d in devices if d.get("allow_polkit")]
    if not polkit_devs:
        return False, "No paired phone has \"Root & permission prompts on phone\" switched on."
    eff_hours = effective_min_pair_age_hours(prefs) if min_age_hours is None else _clamp_pair_hours(min_age_hours)
    if eff_hours > 0:
        waits = []
        eligible = False
        for d in polkit_devs:
            dev_ok, wait_s = device_polkit_eligible(d, min_age_hours=eff_hours, now=now)
            if dev_ok:
                eligible = True
                break
            waits.append(wait_s)
        if not eligible:
            soonest = min(waits) if waits else eff_hours * 3600
            return False, f"Paired phone cooling-off period ({eff_hours}h) active: {format_wait(soonest)} remaining."
    if (locked or screen_locked)():
        return locked_prompts_allowed(prefs, locked_policy)
    return True, ""


def policy_allows_polkit(c: dict[str, Any] | None = None) -> tuple[bool, str]:
    """Organisation policy [computer] allow_phone_polkit = false forbids root / permission prompts on phones (when it
    is not set at all they are allowed, still behind the per-phone switch). Fails closed when unreadable."""
    if c is None:
        try:
            from ai import providers as ap
            c = ap.load_full_policy()["computer"]
        except Exception:
            return False, "Obuntu could not read the policy."
    if c.get("allow_phone_polkit", True) is False:
        return False, "Password and permission prompts on phones are turned off by your organisation."
    return True, ""


ADMIN_EXEC_ACTION = "org.freedesktop.policykit.exec"


def policy_allows_admin_commands(c: dict[str, Any] | None = None) -> tuple[bool, str]:
    """Organisation policy [computer] allow_phone_admin_commands = false forbids admin commands (pkexec of any program)
    on phones; also forbidden whenever phone polkit prompts are. Unset: allowed, behind the per-phone switch."""
    if c is None:
        try:
            from ai import providers as ap
            c = ap.load_full_policy()["computer"]
        except Exception:
            return False, "Obuntu could not read the policy."
    ok, why = policy_allows_polkit(c)
    if not ok:
        return ok, why
    if c.get("allow_phone_admin_commands", True) is False:
        return False, "Admin commands on phones are turned off by your organisation."
    return True, ""


def policy_allows_view(c: dict[str, Any] | None = None) -> tuple[bool, str]:
    """Organisation policy [computer] allow_phone_view = false forbids showing this screen on a phone. Unset: allowed, behind
    the per-phone switch. Fails closed when unreadable."""
    if c is None:
        try:
            from ai import providers as ap
            c = ap.load_full_policy()["computer"]
        except Exception:
            return False, "Obuntu could not read the policy."
    if c.get("allow_phone_view", True) is False:
        return False, "Seeing this screen on a phone is turned off by your organisation."
    return True, ""


_RUN_CMD_RE = re.compile(r"to run [`'\"](.+?)[`'\"] as ")


def command_for_phone(details: dict[str, str], message: str = "") -> str:
    """The command pkexec will run, for the phone's card: secrets redacted, at most 120 characters. polkit does not
    always pass pkexec's program and command line as details; its message always names the whole command
    ("Authentication is needed to run `/usr/bin/apt-get upgrade' as the super user")."""
    cmd = (details.get("command_line") or details.get("program") or "").strip()
    if not cmd:
        m = _RUN_CMD_RE.search(message or "")
        cmd = m.group(1).strip() if m else ""
    cmd = redact_text(cmd)
    return cmd if len(cmd) <= 120 else cmd[:117] + "..."


def policy_allows() -> tuple[bool, str]:
    """(allowed, why not). Organisation policy [ai] allow_phone_companion = false wins over everything.
    Fails closed when the policy cannot be read at all."""
    try:
        from ai import providers as ap
        full = ap.load_full_policy()
        c = full["computer"]
    except Exception:
        return False, "Obuntu could not read the AI policy."
    if not c.get("allow_phone_companion", True):
        return False, "The phone companion is turned off by your organisation."
    if not c.get("enabled", True):
        return False, "Computer control is turned off by your organisation."
    return True, ""


# --------------------------------------------------------------------------- keys

def _save_key(path: pathlib.Path, key: ec.EllipticCurvePrivateKey) -> None:
    write_private(path, key.private_bytes(serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8,
                                          serialization.NoEncryption()))


def load_or_create_key(path: pathlib.Path) -> ec.EllipticCurvePrivateKey:
    with _Lock(path):
        try:
            k = serialization.load_pem_private_key(path.read_bytes(), None)
            if isinstance(k, ec.EllipticCurvePrivateKey):
                return k
        except (OSError, ValueError):
            pass
        k = ec.generate_private_key(ec.SECP256R1())
        _save_key(path, k)
        return k


class EncKeys:
    """The keys a password from the phone is encrypted to: P-256 (enc.pem, since phase 1) and ML-KEM-768
    (enc-kem.key, raw FIPS 203 private key, 0600). `kem` is None when this OpenSSL has no ML-KEM: then only the
    classical scheme is offered and `pq` is False."""

    def __init__(self, ec_key: ec.EllipticCurvePrivateKey, kem_priv: bytes | None):
        self.ec = ec_key
        self.kem = kem_priv
        self.kem_pub = b""
        if kem_priv:
            from . import mlkem
            self.kem_pub = mlkem.public_from_private(kem_priv)

    @property
    def pq(self) -> bool:
        return bool(self.kem)


def load_or_create_kem(path: pathlib.Path) -> bytes | None:
    from . import mlkem
    if not mlkem.available():
        return None
    with _Lock(path):
        try:
            raw = path.read_bytes()
            if len(raw) == mlkem.PRIV_LEN:
                mlkem.public_from_private(raw)          # a damaged file is replaced, not trusted
                return raw
        except (OSError, ValueError):
            pass
        priv, _pub = mlkem.generate()
        write_private(path, priv)
        return priv


def load_enc_keys(cd: pathlib.Path | None = None) -> EncKeys:
    cd = cd or config_dir()
    return EncKeys(load_or_create_key(cd / "enc.pem"), load_or_create_kem(cd / "enc-kem.key"))


def kem_message(kem_pub: bytes) -> bytes:
    """What the identity key signs so the phone can trust the ML-KEM key like the P-256 one (enc_message)."""
    return b"kem\n" + kem_pub


def pub_raw(key: ec.EllipticCurvePrivateKey | ec.EllipticCurvePublicKey) -> bytes:
    pk = key.public_key() if isinstance(key, ec.EllipticCurvePrivateKey) else key
    return pk.public_bytes(serialization.Encoding.X962, serialization.PublicFormat.UncompressedPoint)


def pub_from_raw(raw: bytes) -> ec.EllipticCurvePublicKey:
    return ec.EllipticCurvePublicKey.from_encoded_point(ec.SECP256R1(), raw)


def fingerprint(identity_pub_raw: bytes) -> str:
    """What the pairing QR carries so the phone can recognise this computer's identity key: 128 bits."""
    return b64u(hashlib.sha256(identity_pub_raw).digest()[:16])


def sign(key: ec.EllipticCurvePrivateKey, msg: bytes) -> bytes:
    r, s = asym_utils.decode_dss_signature(key.sign(msg, ec.ECDSA(hashes.SHA256())))
    return r.to_bytes(32, "big") + s.to_bytes(32, "big")


def verify_sig(pub: bytes, msg: bytes, sig: bytes) -> bool:
    """WebCrypto's ECDSA signature is raw r||s (64 bytes)."""
    if len(sig) != 64 or len(pub) != 65:
        return False
    try:
        pub_from_raw(pub).verify(asym_utils.encode_dss_signature(int.from_bytes(sig[:32], "big"), int.from_bytes(sig[32:], "big")),
                                 msg, ec.ECDSA(hashes.SHA256()))
        return True
    except (InvalidSignature, ValueError):
        return False


def request_message(method: str, path: str, ts: str, nonce: str, body: bytes, session: str) -> bytes:
    return "\n".join(["req", method, path, ts, nonce, hashlib.sha256(body).hexdigest(), session]).encode()


def response_message(nonce: str, status: int, body: bytes) -> bytes:
    return "\n".join(["resp", nonce, str(status), hashlib.sha256(body).hexdigest()]).encode()


def pair_message(token: str, name: str, nonce: str) -> bytes:
    return "\n".join(["pair", token, name, nonce]).encode()


def enc_message(enc_pub: bytes) -> bytes:
    return b"enc\n" + enc_pub


# password end to end: the phone sends eph_pub(65) || iv(12) || AES-GCM(ciphertext+tag), bound to the card nonce
def pair_bind(token: str, nonce: str) -> str:
    """What the pairing password is bound to (HKDF info and AES-GCM AAD): this pairing token and this request's nonce."""
    return f"pair|{token}|{nonce}"


def bind_id(*parts: str) -> str:
    """One id from several secrets that both sides know (card nonce, action id, polkit cookie): the phone only ever sees
    this hash, but a ciphertext made for any other combination does not open (it is the AAD)."""
    h = hashlib.sha256()
    for p in parts:
        h.update(len(p.encode()).to_bytes(4, "big") + p.encode())
    return b64u(h.digest()[:18])


def password_key(shared: bytes, nonce: str) -> bytes:
    return HKDF(algorithm=hashes.SHA256(), length=32, salt=None, info=PW_INFO + nonce.encode()).derive(shared)


def password_key_pq(ss_ecdh: bytes, ss_kem: bytes, eph_pub: bytes, kem_ct: bytes, nonce: str) -> bytes:
    """Hybrid key: both shared secrets in, the transcript (both public halves) as salt. It stays secret as long as
    either P-256 or ML-KEM-768 holds."""
    salt = hashlib.sha256(eph_pub + kem_ct).digest()
    return HKDF(algorithm=hashes.SHA256(), length=32, salt=salt, info=PW_INFO_PQ + nonce.encode()).derive(ss_ecdh + ss_kem)


def blob_is_pq(blob: bytes) -> bool:
    return bool(blob) and blob[0] == PQ_TAG


def decrypt_password(enc_key: "ec.EllipticCurvePrivateKey | EncKeys", blob: bytes, nonce: str,
                     require_pq: bool = False) -> bytearray | None:
    """Open a password from the phone. v1: eph_pub(65) || iv(12) || AES-GCM. v2 (post-quantum hybrid):
    0x02 || eph_pub(65) || ML-KEM-768 ciphertext(1088) || iv(12) || AES-GCM. require_pq refuses v1."""
    keys = enc_key if isinstance(enc_key, EncKeys) else EncKeys(enc_key, None)
    if blob_is_pq(blob):
        from . import mlkem
        head = 1 + 65 + mlkem.CT_LEN
        if not keys.kem or len(blob) < head + 12 + 16 + 1 or len(blob) > head + 12 + 16 + 1100:
            return None
        eph, kct = blob[1:66], blob[66:head]
        try:
            ss_e = keys.ec.exchange(ec.ECDH(), pub_from_raw(eph))
            ss_k = mlkem.decapsulate(keys.kem, kct)
            plain = AESGCM(password_key_pq(ss_e, ss_k, eph, kct, nonce)).decrypt(blob[head:head + 12], blob[head + 12:], nonce.encode())
        except Exception:
            return None
        return bytearray(plain)
    if require_pq:
        return None
    if len(blob) < 65 + 12 + 16 + 1 or len(blob) > 65 + 12 + 16 + 1100:
        return None
    try:
        shared = keys.ec.exchange(ec.ECDH(), pub_from_raw(blob[:65]))
        plain = AESGCM(password_key(shared, nonce)).decrypt(blob[65:77], blob[77:], nonce.encode())
    except Exception:
        return None
    return bytearray(plain)


def encrypt_password_pq(enc_pub: bytes, kem_pub: bytes, value: bytes, nonce: str) -> bytes:
    """The hybrid blob, as the phone apps make it (the stand-in phone and the tests use this)."""
    from . import mlkem
    eph = ec.generate_private_key(ec.SECP256R1())
    eph_pub = pub_raw(eph)
    ss_e = eph.exchange(ec.ECDH(), pub_from_raw(enc_pub))
    kct, ss_k = mlkem.encapsulate(kem_pub)
    iv = secrets.token_bytes(12)
    ct = AESGCM(password_key_pq(ss_e, ss_k, eph_pub, kct, nonce)).encrypt(iv, value, nonce.encode())
    return bytes([PQ_TAG]) + eph_pub + kct + iv + ct


def encrypt_password(enc_pub: bytes, value: bytes, nonce: str) -> bytes:
    """What the phone does (the stand-in phone and the tests use this; the web app does the same in WebCrypto)."""
    eph = ec.generate_private_key(ec.SECP256R1())
    shared = eph.exchange(ec.ECDH(), pub_from_raw(enc_pub))
    iv = secrets.token_bytes(12)
    return pub_raw(eph) + iv + AESGCM(password_key(shared, nonce)).encrypt(iv, value, nonce.encode())


# --------------------------------------------------------------------------- the TLS certificate: a two-tier, per-machine PKI
#
#   Obuntu Phone CA (10 years, path length 0, name-constrained to private addresses and *.ts.net)
#     └── server certificate (365 days, serverAuth, SANs = every address it listens on + the tailnet name)
#
# The phone installs the CA once (a one-tap profile on iPhone, a certificate file on Android, served by the
# plain-HTTP setup page, see server.py), after which this computer's HTTPS has no warning. The leaf keeps the identity
# key as its key, so the pin the phone made at pairing (and the app-level signatures) never change.

CA_NAME = "Obuntu Phone CA"
CA_DAYS = 3650
LEAF_DAYS = 365          # iOS and Android reject server certificates valid for more than 398 days
LEAF_MAX_DAYS = 397
RENEW_DAYS = 30
CA_CERT, CA_KEY = "ca.pem", "ca-key.pem"


def _now() -> datetime.datetime:
    return datetime.datetime.now(datetime.timezone.utc)


def _ca_constraints() -> x509.NameConstraints:
    """The CA may only vouch for private-network addresses and tailnet names, so installing it on a phone never lets a
    stolen CA key impersonate a public website."""
    permitted: list[x509.GeneralName] = [x509.IPAddress(n) for n in PRIVATE_NETS]
    permitted.append(x509.DNSName("ts.net"))                  # ts.net and every name under it (RFC 5280: no leading dot)
    return x509.NameConstraints(permitted_subtrees=permitted, excluded_subtrees=None)


def ensure_ca(directory: pathlib.Path) -> tuple[x509.Certificate, ec.EllipticCurvePrivateKey]:
    """The local root CA in `directory` (ca.pem + ca-key.pem, both 0600), made on first use and again when it has under
    a month left (phones then need the new one)."""
    directory.mkdir(parents=True, exist_ok=True, mode=0o700)
    cert_p, key_p = directory / CA_CERT, directory / CA_KEY
    with _Lock(cert_p):
        try:
            cert = x509.load_pem_x509_certificate(cert_p.read_bytes())
            key = serialization.load_pem_private_key(key_p.read_bytes(), None)
            if (isinstance(key, ec.EllipticCurvePrivateKey) and pub_raw(cert.public_key()) == pub_raw(key)
                    and cert.not_valid_after_utc - _now() > datetime.timedelta(days=RENEW_DAYS)):
                os.chmod(cert_p, 0o600)
                os.chmod(key_p, 0o600)
                return cert, key
        except Exception:
            pass
        key = ec.generate_private_key(ec.SECP256R1())
        name = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, CA_NAME)])
        now = _now()
        cert = (x509.CertificateBuilder().subject_name(name).issuer_name(name).public_key(key.public_key())
                .serial_number(x509.random_serial_number()).not_valid_before(now - datetime.timedelta(minutes=5))
                .not_valid_after(now + datetime.timedelta(days=CA_DAYS))
                .add_extension(x509.BasicConstraints(ca=True, path_length=0), critical=True)
                .add_extension(x509.KeyUsage(digital_signature=False, content_commitment=False, key_encipherment=False, data_encipherment=False,
                                             key_agreement=False, key_cert_sign=True, crl_sign=True, encipher_only=False, decipher_only=False), critical=True)
                .add_extension(x509.SubjectKeyIdentifier.from_public_key(key.public_key()), critical=False)
                .add_extension(_ca_constraints(), critical=True)
                .sign(key, hashes.SHA256()))
        _save_key(key_p, key)
        write_private(cert_p, cert.public_bytes(serialization.Encoding.PEM))
        return cert, key


def ca_der(directory: pathlib.Path) -> bytes | None:
    try:
        return x509.load_pem_x509_certificate((directory / CA_CERT).read_bytes()).public_bytes(serialization.Encoding.DER)
    except Exception:
        return None


def ensure_cert(identity: ec.EllipticCurvePrivateKey, addrs: list[str], path: pathlib.Path, names: list[str] | None = None,
                ca_dir: pathlib.Path | None = None) -> pathlib.Path:
    """The server certificate for the addresses (and names) this server listens on, signed by the local CA (made next
    to it, or in `ca_dir`). Its key is the identity key, so the phone's pin keeps working when the certificate is renewed
    or an address changes. Kept while it is signed by the current CA, covers every address and has 30+ days left."""
    ca_cert, ca_key = ensure_ca(ca_dir or path.parent)
    want_ip, want_dns = set(addrs), {n for n in (names or []) if n}
    try:
        cert = x509.load_pem_x509_certificate(path.read_bytes())
        san = cert.extensions.get_extension_for_class(x509.SubjectAlternativeName).value
        have_ip = {str(i) for i in san.get_values_for_type(x509.IPAddress)}
        have_dns = set(san.get_values_for_type(x509.DNSName))
        left = cert.not_valid_after_utc - _now()
        if (want_ip <= have_ip and want_dns <= have_dns and left > datetime.timedelta(days=RENEW_DAYS)
                and cert.issuer == ca_cert.subject and pub_raw(cert.public_key()) == pub_raw(identity)):
            cert.verify_directly_issued_by(ca_cert)
            return path
    except Exception:
        pass
    now = _now()
    sans: list[x509.GeneralName] = [x509.IPAddress(ipaddress.ip_address(a)) for a in sorted(want_ip)]
    sans += [x509.DNSName(n) for n in sorted(want_dns)]
    cert = (x509.CertificateBuilder().subject_name(x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "Obuntu phone companion")]))
            .issuer_name(ca_cert.subject).public_key(identity.public_key())
            .serial_number(x509.random_serial_number()).not_valid_before(now - datetime.timedelta(minutes=5))
            .not_valid_after(now + datetime.timedelta(days=LEAF_DAYS))
            .add_extension(x509.SubjectAlternativeName(sans), critical=False)
            .add_extension(x509.BasicConstraints(ca=False, path_length=None), critical=True)
            .add_extension(x509.KeyUsage(digital_signature=True, content_commitment=False, key_encipherment=False, data_encipherment=False,
                                         key_agreement=False, key_cert_sign=False, crl_sign=False, encipher_only=False, decipher_only=False), critical=True)
            .add_extension(x509.ExtendedKeyUsage([x509.oid.ExtendedKeyUsageOID.SERVER_AUTH]), critical=False)
            .add_extension(x509.SubjectKeyIdentifier.from_public_key(identity.public_key()), critical=False)
            .add_extension(x509.AuthorityKeyIdentifier.from_issuer_public_key(ca_cert.public_key()), critical=False)
            .sign(ca_key, hashes.SHA256()))
    write_private(path, cert.public_bytes(serialization.Encoding.PEM))
    return path


def mobileconfig(ca_der_bytes: bytes) -> bytes:
    """An unsigned Apple Configuration Profile (XML plist) that installs the root CA. iOS then asks the person to
    install it (Settings > Profile Downloaded) and to turn on full trust (Settings > General > About > Certificate Trust Settings)."""
    fp = hashlib.sha256(ca_der_bytes).hexdigest()
    ns = uuid.UUID("6f1e0c1a-5b0e-4c55-9a43-0b5a2f6f1d10")
    payload = {
        "PayloadType": "com.apple.security.root", "PayloadVersion": 1, "PayloadContent": ca_der_bytes,
        "PayloadIdentifier": "org.obuntu.phone.ca.root", "PayloadUUID": str(uuid.uuid5(ns, "root|" + fp)).upper(),
        "PayloadDisplayName": CA_NAME, "PayloadDescription": "Lets this phone trust your Obuntu computer's phone companion without a certificate warning.",
    }
    top = {
        "PayloadType": "Configuration", "PayloadVersion": 1, "PayloadContent": [payload],
        "PayloadIdentifier": "org.obuntu.phone.ca", "PayloadUUID": str(uuid.uuid5(ns, "profile|" + fp)).upper(),
        "PayloadDisplayName": CA_NAME, "PayloadOrganization": "Obuntu", "PayloadRemovalDisallowed": False,
        "PayloadDescription": "Trusts this computer's own certificate authority for private-network addresses only.",
    }
    return plistlib.dumps(top, fmt=plistlib.FMT_XML)


# --------------------------------------------------------------------------- the laptop user's login password (2nd pairing factor)

def login_user() -> str:
    """The Linux account this service runs as (the logged-in person)."""
    try:
        return pwd.getpwuid(os.getuid()).pw_name
    except KeyError:
        return os.environ.get("USER", "")


def _pam_service() -> str:
    for svc in ("polkit-1", "sudo", "su", "login"):
        if any((pathlib.Path(d) / svc).is_file() for d in ("/etc/pam.d", "/usr/lib/pam.d")):
            return svc
    return "other"


def pam_verify(user: str, password: bytearray) -> bool:
    """True when `password` is `user`'s login password, checked by PAM (libpam via ctypes). On Linux pam_unix verifies
    the calling user's OWN password through unix_chkpwd without needing root. The caller zeroes `password`; the only other
    copy is the C string PAM is handed, which libpam overwrites and frees. Fails closed (False) on any error."""
    if not user or not password or len(password) > 1024 or b"\0" in password or user != login_user():
        return False
    try:
        pam = ctypes.CDLL(ctypes.util.find_library("pam") or "libpam.so.0")
        libc = ctypes.CDLL(ctypes.util.find_library("c") or "libc.so.6")
    except OSError:
        return False

    class Msg(ctypes.Structure):
        _fields_ = [("msg_style", ctypes.c_int), ("msg", ctypes.c_char_p)]

    class Resp(ctypes.Structure):
        _fields_ = [("resp", ctypes.c_void_p), ("resp_retcode", ctypes.c_int)]

    class Conv(ctypes.Structure):
        pass

    CONV = ctypes.CFUNCTYPE(ctypes.c_int, ctypes.c_int, ctypes.POINTER(ctypes.POINTER(Msg)), ctypes.POINTER(ctypes.POINTER(Resp)), ctypes.c_void_p)
    Conv._fields_ = [("conv", CONV), ("appdata", ctypes.c_void_p)]
    libc.calloc.restype, libc.calloc.argtypes = ctypes.c_void_p, [ctypes.c_size_t, ctypes.c_size_t]
    libc.strdup.restype, libc.strdup.argtypes = ctypes.c_void_p, [ctypes.c_void_p]
    pam.pam_start.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.POINTER(Conv), ctypes.POINTER(ctypes.c_void_p)]
    pam.pam_authenticate.argtypes = [ctypes.c_void_p, ctypes.c_int]
    pam.pam_end.argtypes = [ctypes.c_void_p, ctypes.c_int]
    password.append(0)                                   # a C string for the length of this call only
    try:
        addr = ctypes.addressof((ctypes.c_char * len(password)).from_buffer(password))

        def conv(n, msgs, resp, _data):
            arr = libc.calloc(n, ctypes.sizeof(Resp))
            if not arr:
                return 5                                  # PAM_BUF_ERR
            rows = ctypes.cast(arr, ctypes.POINTER(Resp))
            for i in range(n):
                if msgs[i].contents.msg_style == 1:       # PAM_PROMPT_ECHO_OFF
                    rows[i].resp = libc.strdup(addr)
            resp[0] = rows
            return 0

        cb = CONV(conv)
        cv = Conv(cb, None)
        handle = ctypes.c_void_p()
        if pam.pam_start(_pam_service().encode(), user.encode(), ctypes.byref(cv), ctypes.byref(handle)) != 0:
            return False
        try:
            return pam.pam_authenticate(handle, 1) == 0   # PAM_DISALLOW_NULL_AUTHTOK
        finally:
            pam.pam_end(handle, 0)
    except Exception:
        return False
    finally:
        for i in range(len(password)):
            password[i] = 0
        del password[-1]


# --------------------------------------------------------------------------- paired devices

def clean_name(name: Any) -> str:
    n = re.sub(r"[^\w .'-]", "", str(name or ""), flags=re.A).strip()[:NAME_MAX].strip()
    return n or "Phone"


class Devices:
    """devices.json (0600). Read fresh on every request, so `obuntu-phone remove` takes effect at once."""

    def __init__(self, path: pathlib.Path | None = None) -> None:
        self.path = path or config_dir() / "devices.json"

    def list(self) -> list[dict[str, Any]]:
        try:
            raw = json.loads(self.path.read_text())
            return [d for d in raw.get("devices", []) if isinstance(d, dict) and _ID_RE.match(str(d.get("id", "")))]
        except (OSError, ValueError, AttributeError):
            return []

    def _save(self, devs: list[dict[str, Any]]) -> None:
        write_private(self.path, json.dumps({"devices": devs}, indent=1).encode())

    def get(self, did: str) -> dict[str, Any] | None:
        return next((d for d in self.list() if d["id"] == did), None)

    def add(self, name: str, pub: bytes, now: float | None = None) -> dict[str, Any] | None:
        with _Lock(self.path):
            devs = self.list()
            if len(devs) >= MAX_DEVICES:
                return None
            d = {"id": secrets.token_hex(8), "name": clean_name(name), "pub": b64u(pub),
                 "added": datetime.datetime.fromtimestamp(now or time.time(), datetime.timezone.utc).isoformat(timespec="seconds"),
                 "last_seen": "", "allow_polkit": False, "allow_admin_commands": False, "view": "off"}
            self._save(devs + [d])
            return d

    def remove(self, key: str) -> int:
        """Remove by id or by exact name; returns how many."""
        with _Lock(self.path):
            devs = self.list()
            keep = [d for d in devs if d["id"] != key and d["name"] != key]
            if len(keep) != len(devs):
                self._save(keep)
            return len(devs) - len(keep)

    def set_polkit(self, value: bool, key: str | None = None) -> int:
        """Allow (or stop) root / permission prompts on one phone (id or name) or on every phone; returns how many."""
        return self._set_flag("allow_polkit", value, key)

    def set_admin_commands(self, value: bool, key: str | None = None) -> int:
        """Allow (or stop) admin commands (pkexec / GUI sudo of any program, the command shown) on one phone or all."""
        return self._set_flag("allow_admin_commands", value, key)

    def _set_flag(self, flag: str, value: bool, key: str | None) -> int:
        with _Lock(self.path):
            devs = self.list()
            n = 0
            for d in devs:
                if key is None or d["id"] == key or d["name"] == key:
                    d[flag] = bool(value)
                    n += 1
            if n:
                self._save(devs)
            return n

    def set_view(self, mode: str, key: str | None = None) -> int:
        """off | watch | control: whether this phone may see (and use) this computer's screen."""
        with _Lock(self.path):
            devs = self.list()
            hit = [d for d in devs if key is None or d["id"] == key or d["name"] == key]
            for d in hit:
                d["view"] = mode
            if hit:
                self._save(devs)
            return len(hit)

    def touch(self, did: str, now: float) -> None:
        with _Lock(self.path):
            devs = self.list()
            for d in devs:
                if d["id"] == did:
                    d["last_seen"] = datetime.datetime.fromtimestamp(now, datetime.timezone.utc).isoformat(timespec="seconds")
            self._save(devs)

    def set_webauthn(self, did: str, cred: dict[str, Any] | None, now: float | None = None) -> bool:
        """Store or clear a device's verified WebAuthn credential."""
        with _Lock(self.path):
            devs = self.list()
            found = False
            for d in devs:
                if d["id"] == did:
                    if cred is None:
                        d.pop("webauthn", None)
                    else:
                        rec = dict(cred)
                        rec["registered_at"] = datetime.datetime.fromtimestamp(
                            now if now is not None else time.time(), datetime.timezone.utc
                        ).isoformat(timespec="seconds")
                        d["webauthn"] = rec
                    found = True
            if found:
                self._save(devs)
            return found

    def update_webauthn_count(self, did: str, sign_count: int) -> None:
        with _Lock(self.path):
            devs = self.list()
            changed = False
            for d in devs:
                if d["id"] == did and isinstance(d.get("webauthn"), dict):
                    d["webauthn"]["sign_count"] = int(sign_count)
                    changed = True
            if changed:
                self._save(devs)


# --------------------------------------------------------------------------- pairing token (2 minutes, once)

def new_pairing(directory: pathlib.Path | None = None, now: float | None = None) -> tuple[str, float]:
    d = directory or run_dir()
    token = secrets.token_urlsafe(16)
    exp = (now if now is not None else time.time()) + PAIR_TTL_S
    p = d / "pairing.json"
    with _Lock(p):
        write_private(p, json.dumps({"hash": hashlib.sha256(token.encode()).hexdigest(), "expires": exp}).encode())
    return token, exp


def consume_pairing(token: str, directory: pathlib.Path | None = None, now: float | None = None) -> bool:
    """True once for the live token; the file is gone after that (or after it expires)."""
    p = (directory or run_dir()) / "pairing.json"
    t = time.time() if now is None else now
    with _Lock(p):
        try:
            raw = json.loads(p.read_text())
        except (OSError, ValueError):
            return False
        if not isinstance(raw, dict) or float(raw.get("expires", 0)) < t:
            p.unlink(missing_ok=True)
            return False
        ok = hmac.compare_digest(str(raw.get("hash", "")), hashlib.sha256(str(token).encode()).hexdigest())
        if ok:
            p.unlink(missing_ok=True)
        return ok


def check_pairing(token: str, directory: pathlib.Path | None = None, now: float | None = None) -> bool:
    """Is this the live pairing token? (Does not use it up: the laptop password is checked before it is spent.)"""
    p = (directory or run_dir()) / "pairing.json"
    t = time.time() if now is None else now
    with _Lock(p):
        try:
            raw = json.loads(p.read_text())
            return (isinstance(raw, dict) and float(raw.get("expires", 0)) >= t
                    and hmac.compare_digest(str(raw.get("hash", "")), hashlib.sha256(str(token).encode()).hexdigest()))
        except (OSError, ValueError, TypeError):
            return False


def cancel_pairing(directory: pathlib.Path | None = None) -> None:
    ((directory or run_dir()) / "pairing.json").unlink(missing_ok=True)


def pairing_active(directory: pathlib.Path | None = None, now: float | None = None) -> float:
    """Seconds left on a live pairing QR, else 0."""
    try:
        raw = json.loads(((directory or run_dir()) / "pairing.json").read_text())
        return max(0.0, float(raw["expires"]) - (time.time() if now is None else now))
    except (OSError, ValueError, KeyError, TypeError):
        return 0.0


# --------------------------------------------------------------------------- replay protection and sessions

class ReplayGuard:
    """A request is fresh (timestamp within SKEW_S) and its nonce was never seen from that device."""

    def __init__(self, clock: Callable[[], float] = time.time, cap: int = 20000) -> None:
        self.now = clock
        self.cap = cap
        self.seen: dict[tuple[str, str], float] = {}
        self.lock = threading.Lock()

    def check(self, device: str, ts: Any, nonce: str) -> bool:
        try:
            t = float(ts)
        except (TypeError, ValueError):
            return False
        n = self.now()
        if abs(n - t) > SKEW_S or not _NONCE_RE.match(str(nonce)):
            return False
        with self.lock:
            if len(self.seen) > self.cap or (len(self.seen) % 256 == 0):
                self.seen = {k: e for k, e in self.seen.items() if e > n}
            if len(self.seen) >= self.cap:
                return False
            if (device, nonce) in self.seen:
                return False
            self.seen[(device, nonce)] = n + 2 * SKEW_S
            return True


class Sessions:
    def __init__(self, clock: Callable[[], float] = time.time, ttl: float = SESSION_TTL_S, cap: int = 64) -> None:
        self.now = clock
        self.ttl = ttl
        self.cap = cap
        self.items: dict[str, tuple[str, float]] = {}
        self.lock = threading.Lock()

    def new(self, device: str) -> str:
        n = self.now()
        with self.lock:
            self.items = {k: v for k, v in self.items.items() if v[1] > n}
            if len(self.items) >= self.cap:
                self.items.pop(next(iter(self.items)))
            tok = secrets.token_urlsafe(32)
            self.items[tok] = (device, n + self.ttl)
            return tok

    def device(self, token: str) -> str | None:
        with self.lock:
            v = self.items.get(token)
            if v and v[1] > self.now():
                return v[0]
            self.items.pop(token, None)
            return None

    def drop_device(self, device: str) -> None:
        with self.lock:
            self.items = {k: v for k, v in self.items.items() if v[0] != device}


# --------------------------------------------------------------------------- rate limits

class Buckets:
    """Token buckets per key (a client address or a device)."""

    def __init__(self, rate: float, burst: float, clock: Callable[[], float] = time.monotonic, cap: int = 4096) -> None:
        self.rate, self.burst, self.now, self.cap = rate, burst, clock, cap
        self.state: dict[str, tuple[float, float]] = {}
        self.lock = threading.Lock()

    def allow(self, key: str, cost: float = 1.0) -> bool:
        n = self.now()
        with self.lock:
            if len(self.state) > self.cap:
                self.state.clear()
            tokens, last = self.state.get(key, (self.burst, n))
            tokens = min(self.burst, tokens + (n - last) * self.rate)
            ok = tokens >= cost
            self.state[key] = (tokens - cost if ok else tokens, n)
            return ok


class Lockout:
    """5 failed sign-ins or pairings from one address within a minute: that address waits a minute."""

    def __init__(self, limit: int = 5, window: float = 60.0, hold: float = 60.0, clock: Callable[[], float] = time.monotonic) -> None:
        self.limit, self.window, self.hold, self.now = limit, window, hold, clock
        self.fails: dict[str, list[float]] = {}
        self.until: dict[str, float] = {}
        self.lock = threading.Lock()

    def blocked(self, key: str) -> bool:
        with self.lock:
            return self.until.get(key, 0) > self.now()

    def fail(self, key: str) -> None:
        n = self.now()
        with self.lock:
            if len(self.fails) > 2048:
                self.fails.clear()
                self.until.clear()
            fl = [t for t in self.fails.get(key, []) if n - t < self.window] + [n]
            self.fails[key] = fl
            if len(fl) >= self.limit:
                self.until[key] = n + self.hold
                self.fails[key] = []


# --------------------------------------------------------------------------- where the server may listen

def list_interfaces(runner: Callable[[list[str]], str] | None = None) -> list[dict[str, Any]]:
    """[{name, kind, addrs}] for interfaces that are up (`ip -j addr`). kind: tailscale | vpn | lan | other."""
    def _run(argv: list[str]) -> str:
        try:
            return subprocess.run(argv, capture_output=True, text=True, timeout=5).stdout
        except (OSError, subprocess.SubprocessError):
            return "[]"
    try:
        rows = json.loads((runner or _run)(["ip", "-j", "addr", "show", "up"]) or "[]")
    except ValueError:
        rows = []
    out = []
    for r in rows:
        name = str(r.get("ifname", ""))
        if not name or name == "lo":
            continue
        addrs = [a["local"] for a in r.get("addr_info", []) if a.get("family") in ("inet", "inet6") and a.get("local")]
        if name.startswith("tailscale"):
            kind = "tailscale"
        elif re.match(r"^(wg|tun|tap|ppp|ipsec|zt|nordlynx|proton)", name):
            kind = "vpn"
        elif re.match(r"^(docker|br-|veth|virbr|lxc|cni|podman|flannel|vnet)", name):
            kind = "other"
        else:
            kind = "lan"
        out.append({"name": name, "kind": kind, "addrs": addrs})
    return out


PRIVATE_NETS = [ipaddress.ip_network(n) for n in (
    "10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16",      # RFC 1918
    "100.64.0.0/10",                                       # Tailscale / carrier-grade NAT
    "169.254.0.0/16",                                      # IPv4 link-local
    "fc00::/7", "fe80::/10")]                              # IPv6 unique-local and link-local


def is_private_addr(a: str, allow_loopback: bool = False) -> bool:
    """Only the address ranges of a home, office, VPN or tailnet (an explicit list: Python's own "is_private" also
    says yes to documentation ranges). Never public, unspecified, multicast or (unless testing) loopback."""
    try:
        ip = ipaddress.ip_address(a.split("%")[0])
    except ValueError:
        return False
    if isinstance(ip, ipaddress.IPv6Address) and ip.ipv4_mapped:
        ip = ip.ipv4_mapped
    if ip.is_unspecified or ip.is_multicast:
        return False
    if ip.is_loopback:
        return allow_loopback
    return any(ip in n for n in PRIVATE_NETS if n.version == ip.version)


def pair_link(urls: list[dict[str, Any]], token: str, fp: str) -> str:
    """The pairing QR's link: the first address, plus the others as `h=` (host:port, comma-separated) so the phone app
    can reach this computer over Wi-Fi or Tailscale, whichever works. The web page ignores `h`."""
    first = urls[0]["url"]
    alts = []
    for u in urls[1:]:
        hp = str(u.get("url", "")).removeprefix("https://").rstrip("/")
        if hp and hp != first.removeprefix("https://").rstrip("/") and hp not in alts:
            alts.append(hp)
    link = f"{first}/pair#t={token}&k={fp}"
    return link + ("&h=" + ",".join(alts[:5]) if alts else "")


def select_binds(chosen: list[str], ifaces: list[dict[str, Any]], allow_loopback: bool = False) -> list[tuple[str, str]]:
    """[(interface, address)] to listen on: only interfaces the person chose (when none was chosen: Tailscale and the
    home/office network, Wi-Fi or Ethernet, so the phone connects at home and away), only private addresses, IPv6
    link-local excluded. Never 0.0.0.0 / ::."""
    names = list(chosen) or [i["name"] for i in ifaces if i["kind"] in ("tailscale", "lan")]
    out = []
    for i in ifaces:
        if i["name"] not in names:
            continue
        for a in i["addrs"]:
            try:
                ip = ipaddress.ip_address(a.split("%")[0])
            except ValueError:
                continue
            if ip.version == 6 and ip.is_link_local:
                continue
            if is_private_addr(a, allow_loopback):
                out.append((i["name"], a))
    return out


def client_allowed(addr: str, allow_loopback: bool = False) -> bool:
    return is_private_addr(addr, allow_loopback)


def firewall_argv(action: str, iface: str, port: int, euid: int | None = None) -> list[str] | None:
    """The ufw command that lets the phone reach the service through this computer's firewall (Obuntu's firewall denies
    incoming connections by default; Tailscale's own interface is opened by `obuntu-tailscale install`). Needs
    administrator rights: pkexec asks for the password in the usual prompt. None for a bad interface name."""
    if action not in ("allow", "remove") or not re.fullmatch(r"[A-Za-z0-9_.-]{1,15}", iface or "") or not 1024 <= port <= 65535:
        return None
    rule = ["in", "on", iface, "to", "any", "port", str(port), "proto", "tcp"]
    argv = ["ufw", "allow", *rule, "comment", "Obuntu phone companion"] if action == "allow" else ["ufw", "delete", "allow", *rule]
    return argv if (os.geteuid() if euid is None else euid) == 0 else ["pkexec", *argv]


# --------------------------------------------------------------------------- notifications shown on the phone

_FALLBACK = [
    (re.compile(r"[\w.+-]+@[\w-]+(\.[\w-]+)+"), "<email>"),
    (re.compile(r"\b\d{1,3}(?:\.\d{1,3}){3}\b"), "<ip>"),
    (re.compile(r"\b[0-9A-Fa-f]{32,}\b|\b[A-Za-z0-9_-]{40,}\b"), "<hidden>"),
    (re.compile(r"(?i)\b(password|passwd|token|secret|key|pin)\b(\s*[:=]\s*|\s+is\s+)\S+"), r"\1\2<hidden>"),
]


_names: tuple[float, list[str]] = (float("-inf"), [])


def _private_names(explain: Any, ttl: float = 60.0) -> list[str]:
    """The names to hide (this person, computer, Wi-Fi and VPN connections), looked up once a minute: the lookup starts
    nmcli, and it used to run for every line of every alert."""
    global _names
    now = time.monotonic()
    if now - _names[0] > ttl:
        _names = (now, explain.private_names())
    return _names[1]


def redact_text(text: str) -> str:
    """The same redaction as "Ask AI" (ai/explain.py) so a phone never sees more than a cloud AI would; a
    conservative built-in pass when that module cannot load."""
    try:
        from ai import explain
        return explain.redact(text, _private_names(explain))
    except Exception:
        for rx, rep in _FALLBACK:
            text = rx.sub(rep, text)
        return text


def _int(v: Any, default: int = 0) -> int:
    try:
        return int(v)
    except (TypeError, ValueError):
        return default


def is_obuntu_alert(row: dict[str, Any]) -> bool:
    """Obuntu's own alerts: the system, Doctor, security and malware checks, updates, backups, password and permission
    requests. They are sent as "Obuntu ..." (obuntu_notify, obuntu-doctor) or by an obuntu-* program. App messages
    (chat, mail, browsers) are not: the phone has its own apps for those."""
    app = str(row.get("app", "")).strip().lower()
    entry = str(row.get("desktop_entry", "")).strip().lower()
    return app.startswith("obuntu") or entry.startswith("obuntu") or entry.startswith("dev.obuntu")


def clean_notifications(rows: Any, redactor: Callable[[str], str] = redact_text, limit: int = 30,
                        all_apps: bool = False) -> list[dict[str, Any]]:
    out = []
    for r in (rows if isinstance(rows, list) else []):
        if len(out) >= limit:
            break
        if not isinstance(r, dict) or not (all_apps or is_obuntu_alert(r)):
            continue
        out.append({"id": _int(r.get("id")),
                    "app": redactor(str(r.get("app", "")))[:60],
                    "title": redactor(str(r.get("summary", "")))[:160],
                    "body": redactor(str(r.get("body", "")))[:400],
                    "urgency": _int(r.get("urgency"), 1),
                    "on_screen": bool(r.get("on_screen"))})
    return out


# --------------------------------------------------------------------------- QR code (qrencode is installed with the desktop)

def qr_matrix(text: str, runner: Callable[[list[str], str], str] | None = None) -> list[list[int]]:
    """Rows of 0/1 modules for `text`, from qrencode's ASCII output (2 characters per module). [] when qrencode is missing."""
    def _run(argv: list[str], data: str) -> str:
        try:
            return subprocess.run(argv, input=data, capture_output=True, text=True, timeout=5).stdout
        except (OSError, subprocess.SubprocessError):
            return ""
    out = (runner or _run)(["qrencode", "-t", "ASCII", "-m", "0", "-l", "M", "-o", "-"], text)
    rows = [ln for ln in out.split("\n") if ln.strip("\r") != "" or ln]
    rows = [ln for ln in rows if ln]
    if not rows or len({len(r) for r in rows}) != 1 or len(rows) * 2 != len(rows[0]):
        return []
    return [[1 if ln[i] == "#" else 0 for i in range(0, len(ln), 2)] for ln in rows]
