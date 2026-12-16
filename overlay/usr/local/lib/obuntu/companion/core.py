"""Phone companion: state, keys, pairing, request signatures, replay protection, rate limits, interface choice.

No network I/O here (server.py does that) and no desktop I/O (cards.py), so every rule is unit-tested.
Crypto: ECDSA P-256 (the phone's WebCrypto key signs each request; this computer's identity key signs each
response and is the TLS certificate's key), ECDH P-256 + HKDF + AES-GCM for a password sent from the phone
(end to end: only this computer's `enc` key can open it). Everything is `cryptography` (python3-cryptography).
"""
from __future__ import annotations

import base64
import datetime
import fcntl
import hashlib
import hmac
import ipaddress
import json
import os
import pathlib
import re
import secrets
import subprocess
import threading
import time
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


def save_config(cfg: dict[str, Any], path: pathlib.Path | None = None) -> None:
    p = path or config_dir() / "phone.json"
    with _Lock(p):
        write_private(p, json.dumps({k: cfg[k] for k in ("enabled", "interfaces", "port")}, indent=1).encode())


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
def password_key(shared: bytes, nonce: str) -> bytes:
    return HKDF(algorithm=hashes.SHA256(), length=32, salt=None, info=PW_INFO + nonce.encode()).derive(shared)


def decrypt_password(enc_key: ec.EllipticCurvePrivateKey, blob: bytes, nonce: str) -> bytearray | None:
    if len(blob) < 65 + 12 + 16 + 1 or len(blob) > 65 + 12 + 16 + 1100:
        return None
    try:
        shared = enc_key.exchange(ec.ECDH(), pub_from_raw(blob[:65]))
        plain = AESGCM(password_key(shared, nonce)).decrypt(blob[65:77], blob[77:], nonce.encode())
    except Exception:
        return None
    return bytearray(plain)


def encrypt_password(enc_pub: bytes, value: bytes, nonce: str) -> bytes:
    """What the phone does (the stand-in phone and the tests use this; the web app does the same in WebCrypto)."""
    eph = ec.generate_private_key(ec.SECP256R1())
    shared = eph.exchange(ec.ECDH(), pub_from_raw(enc_pub))
    iv = secrets.token_bytes(12)
    return pub_raw(eph) + iv + AESGCM(password_key(shared, nonce)).encrypt(iv, value, nonce.encode())


# --------------------------------------------------------------------------- the TLS certificate (key = identity key)

def ensure_cert(identity: ec.EllipticCurvePrivateKey, addrs: list[str], path: pathlib.Path, names: list[str] | None = None) -> pathlib.Path:
    """A self-signed certificate for the addresses this server listens on. Its key is the identity key, so the
    phone's pin (the fingerprint in the QR) keeps working when the certificate is renewed or the address changes."""
    want = set(addrs)
    try:
        cert = x509.load_pem_x509_certificate(path.read_bytes())
        san = cert.extensions.get_extension_for_class(x509.SubjectAlternativeName).value
        have = {str(i) for i in san.get_values_for_type(x509.IPAddress)}
        left = cert.not_valid_after_utc - datetime.datetime.now(datetime.timezone.utc)
        if want <= have and left > datetime.timedelta(days=30):
            return path
    except Exception:
        pass
    now = datetime.datetime.now(datetime.timezone.utc)
    name = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "Obuntu phone companion")])
    sans: list[x509.GeneralName] = [x509.IPAddress(ipaddress.ip_address(a)) for a in sorted(want)]
    sans += [x509.DNSName(n) for n in (names or [])]
    cert = (x509.CertificateBuilder().subject_name(name).issuer_name(name).public_key(identity.public_key())
            .serial_number(x509.random_serial_number()).not_valid_before(now - datetime.timedelta(minutes=5))
            .not_valid_after(now + datetime.timedelta(days=365))
            .add_extension(x509.SubjectAlternativeName(sans), critical=False)
            .add_extension(x509.BasicConstraints(ca=False, path_length=None), critical=True)
            .sign(identity, hashes.SHA256()))
    write_private(path, cert.public_bytes(serialization.Encoding.PEM))
    return path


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
                 "last_seen": ""}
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

    def touch(self, did: str, now: float) -> None:
        with _Lock(self.path):
            devs = self.list()
            for d in devs:
                if d["id"] == did:
                    d["last_seen"] = datetime.datetime.fromtimestamp(now, datetime.timezone.utc).isoformat(timespec="seconds")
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


def select_binds(chosen: list[str], ifaces: list[dict[str, Any]], allow_loopback: bool = False) -> list[tuple[str, str]]:
    """[(interface, address)] to listen on: only interfaces the person chose (Tailscale when none was chosen and it
    exists), only private addresses, IPv6 link-local excluded. Never 0.0.0.0 / ::."""
    names = list(chosen) or [i["name"] for i in ifaces if i["kind"] == "tailscale"][:1]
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


def redact_text(text: str) -> str:
    """The same redaction as "Ask AI" (ai/explain.py) so a phone never sees more than a cloud AI would; a
    conservative built-in pass when that module cannot load."""
    try:
        from ai import explain
        return explain.redact(text)
    except Exception:
        for rx, rep in _FALLBACK:
            text = rx.sub(rep, text)
        return text


def _int(v: Any, default: int = 0) -> int:
    try:
        return int(v)
    except (TypeError, ValueError):
        return default


def clean_notifications(rows: Any, redactor: Callable[[str], str] = redact_text, limit: int = 30) -> list[dict[str, Any]]:
    out = []
    for r in (rows if isinstance(rows, list) else [])[:limit]:
        if not isinstance(r, dict):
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
