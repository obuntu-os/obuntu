"""WebAuthn (FIDO2) user-verification helpers for Obuntu phone companion.

Verifies real platform-authenticator ES256 (P-256 / SHA-256) WebAuthn
registrations and assertions with strict UP (User Present) and UV (User
Verified) flags, rpIdHash, origin, single-use card-bound challenge, and
monotonic signCount anti-cloning checks. Uses only Python stdlib and
`cryptography` (already required by companion.core).
"""
from __future__ import annotations

import hashlib
import hmac
import ipaddress
import json
import secrets
import struct
import threading
import time
from typing import Any, Callable

from cryptography.exceptions import InvalidSignature
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec

from . import core

FLAG_UP = 0x01
FLAG_UV = 0x04
FLAG_AT = 0x40

REG_TTL_S = 120.0
ASSERT_TTL_S = 60.0
MAX_PENDING = 64


class WebAuthnError(ValueError):
    """Raised when a WebAuthn registration or assertion fails verification."""


# --------------------------------------------------------------------------- Host / RP ID / Origin helpers

def extract_rp_and_origin(headers: dict[str, str], *, scheme: str = "https") -> tuple[str, str]:
    """Return (rp_id, origin) from the HTTP Host header, rejecting raw IP addresses.

    W3C WebAuthn forbids IP literals as RP IDs; a valid DNS hostname such as a
    Tailscale MagicDNS name (or `localhost` in tests) is required.
    """
    host_hdr = (headers.get("host") or "").strip().lower()
    if not host_hdr or "/" in host_hdr or " " in host_hdr or "@" in host_hdr:
        raise WebAuthnError("Missing or invalid Host header.")
    if host_hdr.startswith("["):
        raise WebAuthnError("Biometric verification requires a hostname (such as your Tailscale name), not an IP address.")
    host, sep, port = host_hdr.partition(":")
    if not host:
        raise WebAuthnError("Missing hostname.")
    if sep:
        if not port.isdigit() or not (1 <= int(port) <= 65535):
            raise WebAuthnError("Invalid port in Host header.")
    is_ip = False
    try:
        ipaddress.ip_address(host)
        is_ip = True
    except ValueError:
        pass
    if is_ip:
        raise WebAuthnError("Biometric verification requires a hostname (such as your Tailscale name), not an IP address.")
    # Basic RFC 1123 hostname characters only
    if len(host) > 253 or any(not (c.isalnum() or c in ".-") for c in host) or host.startswith(".") or host.endswith("."):
        raise WebAuthnError("Invalid hostname for WebAuthn RP ID.")
    # Normalize default HTTPS port out of origin
    if sep and ((scheme == "https" and port == "443") or (scheme == "http" and port == "80")):
        origin = f"{scheme}://{host}"
    else:
        origin = f"{scheme}://{host_hdr}"
    return host, origin


# --------------------------------------------------------------------------- Minimal strict CBOR decoder for COSE keys

def _cbor_read_uint(buf: bytes, pos: int, ai: int) -> tuple[int, int]:
    if ai < 24:
        return ai, pos
    if ai == 24:
        if pos + 1 > len(buf):
            raise WebAuthnError("Truncated CBOR uint8.")
        return buf[pos], pos + 1
    if ai == 25:
        if pos + 2 > len(buf):
            raise WebAuthnError("Truncated CBOR uint16.")
        return struct.unpack_from(">H", buf, pos)[0], pos + 2
    if ai == 26:
        if pos + 4 > len(buf):
            raise WebAuthnError("Truncated CBOR uint32.")
        return struct.unpack_from(">I", buf, pos)[0], pos + 4
    if ai == 27:
        if pos + 8 > len(buf):
            raise WebAuthnError("Truncated CBOR uint64.")
        return struct.unpack_from(">Q", buf, pos)[0], pos + 8
    raise WebAuthnError("Unsupported CBOR integer encoding.")


def _cbor_decode(buf: bytes, pos: int = 0, depth: int = 0) -> tuple[Any, int]:
    if depth > 4 or pos >= len(buf):
        raise WebAuthnError("Invalid CBOR data.")
    ib = buf[pos]
    pos += 1
    major, ai = ib >> 5, ib & 0x1F
    if major == 0:  # unsigned int
        return _cbor_read_uint(buf, pos, ai)
    if major == 1:  # negative int
        n, pos = _cbor_read_uint(buf, pos, ai)
        return -1 - n, pos
    if major == 2:  # byte string
        n, pos = _cbor_read_uint(buf, pos, ai)
        if pos + n > len(buf):
            raise WebAuthnError("Truncated CBOR byte string.")
        return buf[pos:pos + n], pos + n
    if major == 3:  # text string
        n, pos = _cbor_read_uint(buf, pos, ai)
        if pos + n > len(buf):
            raise WebAuthnError("Truncated CBOR text string.")
        return buf[pos:pos + n].decode("utf-8"), pos + n
    if major == 4:  # array
        n, pos = _cbor_read_uint(buf, pos, ai)
        out = []
        for _ in range(min(n, 32)):
            v, pos = _cbor_decode(buf, pos, depth + 1)
            out.append(v)
        if n > 32:
            raise WebAuthnError("CBOR array too large.")
        return out, pos
    if major == 5:  # map
        n, pos = _cbor_read_uint(buf, pos, ai)
        if n > 32:
            raise WebAuthnError("CBOR map too large.")
        out_map: dict[Any, Any] = {}
        for _ in range(n):
            k, pos = _cbor_decode(buf, pos, depth + 1)
            v, pos = _cbor_decode(buf, pos, depth + 1)
            out_map[k] = v
        return out_map, pos
    raise WebAuthnError("Unsupported CBOR major type in COSE key.")


def parse_cose_p256(cose_bytes: bytes) -> ec.EllipticCurvePublicKey:
    """Decode a COSE EC2 P-256 (ES256) public key to a cryptography EllipticCurvePublicKey."""
    obj, _ = _cbor_decode(cose_bytes, 0)
    if not isinstance(obj, dict):
        raise WebAuthnError("COSE key must be a CBOR map.")
    # kty=2 (EC2), alg=-7 (ES256), crv=1 (P-256), -2=x (32B), -3=y (32B)
    if obj.get(1) != 2 or obj.get(3) != -7 or obj.get(-1) != 1:
        raise WebAuthnError("Only ES256 (EC2 P-256) WebAuthn keys are supported.")
    x, y = obj.get(-2), obj.get(-3)
    if not (isinstance(x, bytes) and isinstance(y, bytes) and len(x) == 32 and len(y) == 32):
        raise WebAuthnError("Invalid P-256 coordinates in COSE key.")
    try:
        nums = ec.EllipticCurvePublicNumbers(int.from_bytes(x, "big"), int.from_bytes(y, "big"), ec.SECP256R1())
        pub = nums.public_key()
        # Force point validation by serializing
        pub.public_bytes(serialization.Encoding.X962, serialization.PublicFormat.UncompressedPoint)
        return pub
    except Exception as exc:
        raise WebAuthnError("COSE public key is not a valid P-256 point.") from exc


def parse_spki_p256(spki_bytes: bytes) -> ec.EllipticCurvePublicKey:
    """Load and validate an ASN.1 DER SubjectPublicKeyInfo P-256 key."""
    try:
        pub = serialization.load_der_public_key(spki_bytes)
    except Exception as exc:
        raise WebAuthnError("Invalid SPKI public key.") from exc
    if not isinstance(pub, ec.EllipticCurvePublicKey) or not isinstance(pub.curve, ec.SECP256R1):
        raise WebAuthnError("WebAuthn public key must use P-256 (ES256).")
    return pub


def pub_to_spki_b64(pub: ec.EllipticCurvePublicKey) -> str:
    return core.b64u(pub.public_bytes(serialization.Encoding.DER, serialization.PublicFormat.SubjectPublicKeyInfo))


# --------------------------------------------------------------------------- Registration & assertion verification

def _parse_client_data(client_data_b64: str, expected_type: str, expected_challenge: bytes, expected_origin: str) -> bytes:
    try:
        raw = core.unb64u(client_data_b64)
        obj = json.loads(raw.decode("utf-8"))
    except Exception as exc:
        raise WebAuthnError("Malformed clientDataJSON.") from exc
    if not isinstance(obj, dict):
        raise WebAuthnError("Malformed clientDataJSON.")
    if obj.get("type") != expected_type:
        raise WebAuthnError("Unexpected WebAuthn ceremony type.")
    got_chal = str(obj.get("challenge", ""))
    exp_chal = core.b64u(expected_challenge)
    if not hmac.compare_digest(got_chal, exp_chal):
        raise WebAuthnError("WebAuthn challenge mismatch.")
    got_origin = str(obj.get("origin", "")).lower().rstrip("/")
    if not hmac.compare_digest(got_origin, expected_origin.lower().rstrip("/")):
        raise WebAuthnError("WebAuthn origin mismatch.")
    return raw


def _parse_auth_data(auth_data_b64: str, expected_rp_id: str) -> tuple[bytes, int, int]:
    try:
        raw = core.unb64u(auth_data_b64)
    except Exception as exc:
        raise WebAuthnError("Malformed authenticatorData.") from exc
    if len(raw) < 37:
        raise WebAuthnError("authenticatorData too short.")
    rp_hash = hashlib.sha256(expected_rp_id.encode("ascii")).digest()
    if not hmac.compare_digest(raw[:32], rp_hash):
        raise WebAuthnError("WebAuthn RP ID hash mismatch.")
    flags = raw[32]
    if not (flags & FLAG_UP):
        raise WebAuthnError("User presence (UP) flag missing.")
    if not (flags & FLAG_UV):
        raise WebAuthnError("Biometric / user verification (UV) was not performed.")
    sign_count = struct.unpack_from(">I", raw, 33)[0]
    return raw, flags, sign_count


def verify_registration(
    *,
    cred_id_b64: str,
    client_data_b64: str,
    auth_data_b64: str,
    spki_b64: str = "",
    expected_challenge: bytes,
    expected_rp_id: str,
    expected_origin: str,
) -> dict[str, Any]:
    """Verify a WebAuthn registration response and return the normalized credential record."""
    if not cred_id_b64 or len(cred_id_b64) > 512:
        raise WebAuthnError("Missing credential ID.")
    try:
        cred_id = core.unb64u(cred_id_b64)
    except Exception as exc:
        raise WebAuthnError("Malformed credential ID.") from exc
    if not (8 <= len(cred_id) <= 256):
        raise WebAuthnError("Unexpected credential ID length.")

    _parse_client_data(client_data_b64, "webauthn.create", expected_challenge, expected_origin)
    auth_data, flags, sign_count = _parse_auth_data(auth_data_b64, expected_rp_id)

    pub_from_at: ec.EllipticCurvePublicKey | None = None
    if flags & FLAG_AT:
        if len(auth_data) < 55:
            raise WebAuthnError("Truncated attested credential data.")
        cred_len = struct.unpack_from(">H", auth_data, 53)[0]
        end = 55 + cred_len
        if end >= len(auth_data):
            raise WebAuthnError("Truncated credential ID in authenticatorData.")
        at_cred_id = auth_data[55:end]
        if not hmac.compare_digest(at_cred_id, cred_id):
            raise WebAuthnError("Credential ID does not match authenticatorData.")
        pub_from_at = parse_cose_p256(auth_data[end:])

    pub_from_spki: ec.EllipticCurvePublicKey | None = None
    if spki_b64:
        try:
            pub_from_spki = parse_spki_p256(core.unb64u(spki_b64))
        except WebAuthnError:
            raise
        except Exception as exc:
            raise WebAuthnError("Malformed SPKI public key.") from exc

    if pub_from_at is not None and pub_from_spki is not None:
        if pub_to_spki_b64(pub_from_at) != pub_to_spki_b64(pub_from_spki):
            raise WebAuthnError("Submitted public key does not match authenticatorData.")
        pub = pub_from_at
    elif pub_from_at is not None:
        pub = pub_from_at
    elif pub_from_spki is not None:
        pub = pub_from_spki
    else:
        raise WebAuthnError("Missing public key in registration.")

    return {
        "cred_id": core.b64u(cred_id),
        "spki": pub_to_spki_b64(pub),
        "rp_id": expected_rp_id,
        "sign_count": int(sign_count),
    }


def verify_assertion(
    *,
    cred: dict[str, Any],
    cred_id_b64: str,
    client_data_b64: str,
    auth_data_b64: str,
    sig_b64: str,
    expected_challenge: bytes,
    expected_rp_id: str,
    expected_origin: str,
) -> int:
    """Verify a WebAuthn assertion (UP+UV+ES256 signature+signCount) and return the new signCount."""
    if not isinstance(cred, dict) or not cred.get("cred_id") or not cred.get("spki"):
        raise WebAuthnError("No WebAuthn credential registered for this phone.")
    if not hmac.compare_digest(str(cred_id_b64), str(cred["cred_id"])):
        raise WebAuthnError("Unknown WebAuthn credential ID.")
    if cred.get("rp_id") and str(cred["rp_id"]) != expected_rp_id:
        raise WebAuthnError("WebAuthn credential was registered for a different hostname.")

    client_data_raw = _parse_client_data(client_data_b64, "webauthn.get", expected_challenge, expected_origin)
    auth_data_raw, _flags, new_count = _parse_auth_data(auth_data_b64, expected_rp_id)

    try:
        sig = core.unb64u(sig_b64)
    except Exception as exc:
        raise WebAuthnError("Malformed assertion signature.") from exc
    if not (8 <= len(sig) <= 128):
        raise WebAuthnError("Invalid assertion signature length.")

    pub = parse_spki_p256(core.unb64u(str(cred["spki"])))
    signed = auth_data_raw + hashlib.sha256(client_data_raw).digest()
    try:
        pub.verify(sig, signed, ec.ECDSA(hashes.SHA256()))
    except InvalidSignature as exc:
        raise WebAuthnError("Biometric signature check failed.") from exc

    old_count = int(cred.get("sign_count", 0) or 0)
    if (old_count > 0 or new_count > 0) and new_count <= old_count:
        raise WebAuthnError("Authenticator sign counter did not advance.")
    return int(new_count)


# --------------------------------------------------------------------------- Single-use challenge store

class ChallengeStore:
    """In-memory single-use WebAuthn challenges bound to device + purpose (+ card_id)."""

    def __init__(self, clock: Callable[[], float] = time.monotonic) -> None:
        self.now = clock
        self._lock = threading.Lock()
        self._items: dict[tuple[str, str, str], dict[str, Any]] = {}

    def issue(self, device_id: str, kind: str, *, card_id: str = "", rp_id: str, origin: str) -> bytes:
        ttl = REG_TTL_S if kind == "register" else ASSERT_TTL_S
        chal = secrets.token_bytes(32)
        now = self.now()
        with self._lock:
            self._items = {k: v for k, v in self._items.items() if v["exp"] > now}
            if len(self._items) >= MAX_PENDING:
                oldest = min(self._items.items(), key=lambda kv: kv[1]["exp"])[0]
                self._items.pop(oldest, None)
            self._items[(device_id, kind, card_id)] = {
                "challenge": chal,
                "rp_id": rp_id,
                "origin": origin,
                "exp": now + ttl,
            }
        return chal

    def consume(self, device_id: str, kind: str, *, card_id: str = "") -> dict[str, Any] | None:
        now = self.now()
        with self._lock:
            entry = self._items.pop((device_id, kind, card_id), None)
        if not entry or entry["exp"] <= now:
            return None
        return entry
