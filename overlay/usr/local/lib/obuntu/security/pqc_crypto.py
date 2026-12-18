#!/usr/bin/env python3
"""Obuntu Post-Quantum Cryptography (PQC) & Kernel 7.0 Hardening engine.

Pure Python standard library + native OpenSSL 3.5.5 (`openssl` CLI & `libcrypto.so.3`).
Zero third-party dependencies. Compatible with Ubuntu 26.04 LTS signed Kernel 7.0,
Secure Boot, Qualys Cloud Agent, NVIDIA, KVM, and Cyber Essentials Plus v3.3.1.
"""
from __future__ import annotations

import argparse
import base64
import ctypes
import ctypes.util
import hashlib
import hmac
import json
import os
import pathlib
import platform
import re
import shutil
import struct
import subprocess
import sys
import tempfile
from typing import Any, Callable

# ---- Constants ----

OBPQ_MAGIC = b"OBPQ"
OBPQ_VERSION = 1
GCM_NONCE_LEN = 12
GCM_TAG_LEN = 16
HKDF_SALT_LEN = 32
AES_KEY_LEN = 32
CHUNK_SIZE = 65536

KEM_ALGORITHMS = (
    "ML-KEM-512",
    "ML-KEM-768",
    "ML-KEM-1024",
)

SIGN_ALGORITHMS = (
    "ML-DSA-44",
    "ML-DSA-65",
    "ML-DSA-87",
    "SLH-DSA-SHA2-128s",
    "SLH-DSA-SHA2-128f",
    "SLH-DSA-SHA2-192s",
    "SLH-DSA-SHA2-192f",
    "SLH-DSA-SHA2-256s",
    "SLH-DSA-SHA2-256f",
    "SLH-DSA-SHAKE-128s",
    "SLH-DSA-SHAKE-128f",
    "SLH-DSA-SHAKE-192s",
    "SLH-DSA-SHAKE-192f",
    "SLH-DSA-SHAKE-256s",
    "SLH-DSA-SHAKE-256f",
)

SUPPORTED_ALGORITHMS = KEM_ALGORITHMS + SIGN_ALGORITHMS

DEFAULT_OPENSSL_POLICY = pathlib.Path("/etc/ssl/obuntu-pqc.cnf")
DEFAULT_OPENSSL_CNF = pathlib.Path("/etc/ssl/openssl.cnf")
DEFAULT_OPENSSL_CONF_D = pathlib.Path("/etc/ssl/openssl.conf.d")
DEFAULT_OPENSSL_DROPIN = DEFAULT_OPENSSL_CONF_D / "99-obuntu-pqc.cnf"

SSH_CLIENT_CONF = pathlib.Path("/etc/ssh/ssh_config.d/99-obuntu-pqc.conf")
SSH_CLIENT_STRICT_CONF = pathlib.Path("/etc/ssh/ssh_config.d/99-obuntu-pqc-strict.conf")
SSH_SERVER_CONF = pathlib.Path("/etc/ssh/sshd_config.d/99-obuntu-pqc.conf")
SSH_SERVER_STRICT_CONF = pathlib.Path("/etc/ssh/sshd_config.d/99-obuntu-pqc-strict.conf")

KERNEL_MODE_FILE = pathlib.Path("/etc/obuntu/kernel-hardening.mode")
SYSCTL_CEPLUS_CONF = pathlib.Path("/etc/sysctl.d/99-obuntu-ceplus.conf")
MODPROBE_HARDENING_CONF = pathlib.Path("/etc/modprobe.d/99-obuntu-hardening.conf")
GRUB_HARDENING_CFG = pathlib.Path("/etc/default/grub.d/99-obuntu-hardening.cfg")

STRICT_SSH_CLIENT_CONTENT = (
    "# Obuntu OpenSSH 10.2+ Strict Post-Quantum KEX Override\n"
    "# Managed by `obuntu-security pqc strict|balanced`.\n"
    "Host *\n"
    "    KexAlgorithms mlkem768x25519-sha256,sntrup761x25519-sha512\n"
)

STRICT_SSH_SERVER_CONTENT = (
    "# Obuntu OpenSSH 10.2+ Strict Post-Quantum Server KEX Override\n"
    "# Managed by `obuntu-security pqc strict|balanced`.\n"
    "KexAlgorithms mlkem768x25519-sha256,sntrup761x25519-sha512\n"
)

EXPECTED_BOOT_PARAMS_BALANCED = (
    "init_on_alloc=1",
    "slab_nomerge",
    "page_alloc.shuffle=1",
    "randomize_kstack_offset=on",
    "vsyscall=none",
    "efi=disable_early_pci_dma",
    "iommu=force",
)

EXPECTED_SYSCTLS: dict[str, int] = {
    "kernel.kexec_load_disabled": 1,
    "net.core.bpf_jit_harden": 2,
    "kernel.perf_event_paranoid": 3,
    "kernel.kptr_restrict": 2,
    "kernel.dmesg_restrict": 1,
    "kernel.unprivileged_bpf_disabled": 1,
    "kernel.yama.ptrace_scope": 1,
    "kernel.sysrq": 0,
}

WEAK_SSH_ALGOS = (
    "hmac-sha1",
    "hmac-sha1-96",
    "hmac-sha1-etm@openssh.com",
    "umac-64@openssh.com",
    "umac-64-etm@openssh.com",
    "aes128-ctr",
    "3des-cbc",
    "aes128-cbc",
    "aes192-cbc",
    "aes256-cbc",
    "diffie-hellman-group1-sha1",
    "diffie-hellman-group14-sha1",
    "diffie-hellman-group14-sha256",
)


class CryptoError(RuntimeError):
    """Raised on any cryptographic, verification, or policy error (fail-closed)."""


# ---- Native OpenSSL libcrypto AES-256-GCM (zero argv key exposure) ----

_EVP_CTRL_GCM_SET_IVLEN = 0x9
_EVP_CTRL_GCM_GET_TAG = 0x10
_EVP_CTRL_GCM_SET_TAG = 0x11

_LIBCRYPTO: ctypes.CDLL | None = None


def _get_libcrypto() -> ctypes.CDLL:
    global _LIBCRYPTO
    if _LIBCRYPTO is not None:
        return _LIBCRYPTO
    candidates = [
        ctypes.util.find_library("crypto"),
        "libcrypto.so.3",
        "/usr/lib/x86_64-linux-gnu/libcrypto.so.3",
        "/usr/lib/aarch64-linux-gnu/libcrypto.so.3",
    ]
    lib = None
    for name in candidates:
        if not name:
            continue
        try:
            lib = ctypes.CDLL(name)
            break
        except OSError:
            continue
    if lib is None:
        raise CryptoError("Unable to load OpenSSL libcrypto.so.3")

    lib.EVP_CIPHER_CTX_new.restype = ctypes.c_void_p
    lib.EVP_CIPHER_CTX_free.argtypes = [ctypes.c_void_p]
    lib.EVP_aes_256_gcm.restype = ctypes.c_void_p
    lib.EVP_EncryptInit_ex.argtypes = [
        ctypes.c_void_p, ctypes.c_void_p, ctypes.c_void_p, ctypes.c_char_p, ctypes.c_char_p
    ]
    lib.EVP_DecryptInit_ex.argtypes = [
        ctypes.c_void_p, ctypes.c_void_p, ctypes.c_void_p, ctypes.c_char_p, ctypes.c_char_p
    ]
    lib.EVP_CIPHER_CTX_ctrl.argtypes = [
        ctypes.c_void_p, ctypes.c_int, ctypes.c_int, ctypes.c_void_p
    ]
    lib.EVP_EncryptUpdate.argtypes = [
        ctypes.c_void_p, ctypes.c_char_p, ctypes.POINTER(ctypes.c_int), ctypes.c_char_p, ctypes.c_int
    ]
    lib.EVP_EncryptFinal_ex.argtypes = [
        ctypes.c_void_p, ctypes.c_char_p, ctypes.POINTER(ctypes.c_int)
    ]
    lib.EVP_DecryptUpdate.argtypes = [
        ctypes.c_void_p, ctypes.c_char_p, ctypes.POINTER(ctypes.c_int), ctypes.c_char_p, ctypes.c_int
    ]
    lib.EVP_DecryptFinal_ex.argtypes = [
        ctypes.c_void_p, ctypes.c_char_p, ctypes.POINTER(ctypes.c_int)
    ]
    _LIBCRYPTO = lib
    return lib


def hkdf_sha3_256(ikm: bytes, salt: bytes, info: bytes, length: int = AES_KEY_LEN) -> bytes:
    """RFC 5869 HKDF using SHA3-256."""
    if not salt:
        salt = b"\x00" * 32
    prk = hmac.new(salt, ikm, hashlib.sha3_256).digest()
    okm = bytearray()
    t = b""
    counter = 1
    while len(okm) < length:
        t = hmac.new(prk, t + info + bytes([counter]), hashlib.sha3_256).digest()
        okm.extend(t)
        counter += 1
        if counter > 255:
            raise CryptoError("HKDF output length exceeded")
    return bytes(okm[:length])


def aes256_gcm_encrypt(key: bytes, nonce: bytes, plaintext: bytes, aad: bytes) -> tuple[bytes, bytes]:
    if len(key) != AES_KEY_LEN or len(nonce) != GCM_NONCE_LEN:
        raise CryptoError("Invalid AES-256-GCM key or nonce length")
    lib = _get_libcrypto()
    ctx = lib.EVP_CIPHER_CTX_new()
    if not ctx:
        raise CryptoError("EVP_CIPHER_CTX_new failed")
    try:
        if lib.EVP_EncryptInit_ex(ctx, lib.EVP_aes_256_gcm(), None, None, None) != 1:
            raise CryptoError("EVP_EncryptInit_ex cipher init failed")
        if lib.EVP_CIPHER_CTX_ctrl(ctx, _EVP_CTRL_GCM_SET_IVLEN, len(nonce), None) != 1:
            raise CryptoError("EVP_CTRL_GCM_SET_IVLEN failed")
        if lib.EVP_EncryptInit_ex(ctx, None, None, key, nonce) != 1:
            raise CryptoError("EVP_EncryptInit_ex key/iv init failed")

        outlen = ctypes.c_int(0)
        if aad:
            for off in range(0, len(aad), CHUNK_SIZE):
                chunk = aad[off : off + CHUNK_SIZE]
                if lib.EVP_EncryptUpdate(ctx, None, ctypes.byref(outlen), chunk, len(chunk)) != 1:
                    raise CryptoError("EVP_EncryptUpdate AAD failed")

        ct_parts: list[bytes] = []
        buf = ctypes.create_string_buffer(CHUNK_SIZE + 16)
        for off in range(0, len(plaintext), CHUNK_SIZE):
            chunk = plaintext[off : off + CHUNK_SIZE]
            if lib.EVP_EncryptUpdate(ctx, buf, ctypes.byref(outlen), chunk, len(chunk)) != 1:
                raise CryptoError("EVP_EncryptUpdate failed")
            if outlen.value:
                ct_parts.append(buf.raw[: outlen.value])

        fin = ctypes.create_string_buffer(16)
        finlen = ctypes.c_int(0)
        if lib.EVP_EncryptFinal_ex(ctx, fin, ctypes.byref(finlen)) != 1:
            raise CryptoError("EVP_EncryptFinal_ex failed")
        if finlen.value:
            ct_parts.append(fin.raw[: finlen.value])

        tag = ctypes.create_string_buffer(GCM_TAG_LEN)
        if lib.EVP_CIPHER_CTX_ctrl(ctx, _EVP_CTRL_GCM_GET_TAG, GCM_TAG_LEN, tag) != 1:
            raise CryptoError("EVP_CTRL_GCM_GET_TAG failed")
        return b"".join(ct_parts), tag.raw
    finally:
        lib.EVP_CIPHER_CTX_free(ctx)


def aes256_gcm_decrypt(key: bytes, nonce: bytes, ciphertext: bytes, aad: bytes, tag: bytes) -> bytes:
    if len(key) != AES_KEY_LEN or len(nonce) != GCM_NONCE_LEN or len(tag) != GCM_TAG_LEN:
        raise CryptoError("Invalid AES-256-GCM parameters")
    lib = _get_libcrypto()
    ctx = lib.EVP_CIPHER_CTX_new()
    if not ctx:
        raise CryptoError("EVP_CIPHER_CTX_new failed")
    try:
        if lib.EVP_DecryptInit_ex(ctx, lib.EVP_aes_256_gcm(), None, None, None) != 1:
            raise CryptoError("EVP_DecryptInit_ex cipher init failed")
        if lib.EVP_CIPHER_CTX_ctrl(ctx, _EVP_CTRL_GCM_SET_IVLEN, len(nonce), None) != 1:
            raise CryptoError("EVP_CTRL_GCM_SET_IVLEN failed")
        if lib.EVP_DecryptInit_ex(ctx, None, None, key, nonce) != 1:
            raise CryptoError("EVP_DecryptInit_ex key/iv init failed")

        outlen = ctypes.c_int(0)
        if aad:
            for off in range(0, len(aad), CHUNK_SIZE):
                chunk = aad[off : off + CHUNK_SIZE]
                if lib.EVP_DecryptUpdate(ctx, None, ctypes.byref(outlen), chunk, len(chunk)) != 1:
                    raise CryptoError("EVP_DecryptUpdate AAD failed")

        pt_parts: list[bytes] = []
        buf = ctypes.create_string_buffer(CHUNK_SIZE + 16)
        for off in range(0, len(ciphertext), CHUNK_SIZE):
            chunk = ciphertext[off : off + CHUNK_SIZE]
            if lib.EVP_DecryptUpdate(ctx, buf, ctypes.byref(outlen), chunk, len(chunk)) != 1:
                raise CryptoError("EVP_DecryptUpdate failed")
            if outlen.value:
                pt_parts.append(buf.raw[: outlen.value])

        tag_buf = ctypes.create_string_buffer(tag, GCM_TAG_LEN)
        if lib.EVP_CIPHER_CTX_ctrl(ctx, _EVP_CTRL_GCM_SET_TAG, GCM_TAG_LEN, tag_buf) != 1:
            raise CryptoError("EVP_CTRL_GCM_SET_TAG failed")

        fin = ctypes.create_string_buffer(16)
        finlen = ctypes.c_int(0)
        if lib.EVP_DecryptFinal_ex(ctx, fin, ctypes.byref(finlen)) != 1:
            raise CryptoError("Authentication failed: payload or header tampered or wrong key")
        if finlen.value:
            pt_parts.append(fin.raw[: finlen.value])
        return b"".join(pt_parts)
    finally:
        lib.EVP_CIPHER_CTX_free(ctx)


# ---- Subprocess & File Helpers ----

def _run(
    argv: list[str],
    *,
    env: dict[str, str] | None = None,
    timeout: int = 30,
    check: bool = False,
) -> subprocess.CompletedProcess[str]:
    proc = subprocess.run(
        argv,
        capture_output=True,
        text=True,
        env=env,
        timeout=timeout,
    )
    if check and proc.returncode != 0:
        detail = (proc.stderr or proc.stdout or f"exit {proc.returncode}").strip()
        raise CryptoError(f"{argv[0]} failed: {detail}")
    return proc


def _atomic_write_bytes(dest: pathlib.Path, data: bytes, mode: int) -> None:
    dest.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp_name = tempfile.mkstemp(prefix=".obpq-", dir=str(dest.parent))
    tmp_path = pathlib.Path(tmp_name)
    try:
        os.fchmod(fd, mode)
        with os.fdopen(fd, "wb") as f:
            f.write(data)
            f.flush()
            os.fsync(f.fileno())
        os.replace(tmp_path, dest)
    except Exception:
        try:
            tmp_path.unlink(missing_ok=True)
        except OSError:
            pass
        raise


def _detect_key_algorithm(key_path: pathlib.Path, *, pubin: bool) -> str:
    cmd = ["openssl", "pkey"]
    if pubin:
        cmd.append("-pubin")
    cmd.extend(["-in", str(key_path), "-text", "-noout"])
    proc = _run(cmd, check=True)
    first_line = (proc.stdout.splitlines() or [""])[0].strip()
    for alg in SUPPORTED_ALGORITHMS:
        if first_line.upper().startswith(alg.upper()):
            return alg
    # Normalize fallback match from line
    m = re.match(r"^([A-Za-z0-9_-]+)\s+(?:Public|Private)-Key", first_line)
    if m:
        return m.group(1)
    raise CryptoError(f"Unsupported or unrecognized key format in {key_path}: {first_line!r}")


# ---- Keygen, Encrypt, Decrypt, Sign, Verify ----

def keygen(alg: str, out_prefix: str | pathlib.Path) -> dict[str, str]:
    if alg not in SUPPORTED_ALGORITHMS:
        raise CryptoError(
            f"Unsupported algorithm {alg!r}. Choose one of: {', '.join(SUPPORTED_ALGORITHMS)}"
        )
    prefix = pathlib.Path(out_prefix)
    priv_path = pathlib.Path(f"{prefix}.key")
    pub_path = pathlib.Path(f"{prefix}.pub")
    priv_path.parent.mkdir(parents=True, exist_ok=True)

    with tempfile.TemporaryDirectory(prefix="obuntu-pqc-kg-") as td:
        os.chmod(td, 0o700)
        td_path = pathlib.Path(td)
        tmp_priv = td_path / "priv.key"
        tmp_pub = td_path / "pub.pem"

        # Pre-create private key file with 0600 before openssl writes to it
        fd = os.open(tmp_priv, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
        os.close(fd)

        _run(["openssl", "genpkey", "-algorithm", alg, "-out", str(tmp_priv)], check=True)
        _run(["openssl", "pkey", "-in", str(tmp_priv), "-pubout", "-out", str(tmp_pub)], check=True)

        _atomic_write_bytes(priv_path, tmp_priv.read_bytes(), 0o600)
        _atomic_write_bytes(pub_path, tmp_pub.read_bytes(), 0o644)

    kind = "kem" if alg in KEM_ALGORITHMS else "signature"
    return {
        "alg": alg,
        "kind": kind,
        "private_key": str(priv_path),
        "public_key": str(pub_path),
    }


def _build_aad(header_core: dict[str, Any]) -> bytes:
    canonical = json.dumps(header_core, sort_keys=True, separators=(",", ":")).encode("utf-8")
    return OBPQ_MAGIC + struct.pack("!H", OBPQ_VERSION) + canonical


def encrypt_bytes(
    pub_path: str | pathlib.Path,
    plaintext: bytes,
    *,
    purpose: str | None = None,
) -> tuple[bytes, dict[str, Any]]:
    pub = pathlib.Path(pub_path)
    if not pub.is_file():
        raise CryptoError(f"Public key not found: {pub}")

    alg = _detect_key_algorithm(pub, pubin=True)
    if alg not in KEM_ALGORITHMS:
        raise CryptoError(f"Encryption requires an ML-KEM public key, got {alg!r}")

    with tempfile.TemporaryDirectory(prefix="obuntu-pqc-enc-") as td:
        os.chmod(td, 0o700)
        td_path = pathlib.Path(td)
        kem_ct_file = td_path / "kem.ct"
        ss_file = td_path / "shared.bin"
        _run(
            [
                "openssl",
                "pkeyutl",
                "-encap",
                "-inkey",
                str(pub),
                "-pubin",
                "-out",
                str(kem_ct_file),
                "-secret",
                str(ss_file),
            ],
            check=True,
        )
        kem_ct = kem_ct_file.read_bytes()
        shared_secret = ss_file.read_bytes()

    salt = os.urandom(HKDF_SALT_LEN)
    nonce = os.urandom(GCM_NONCE_LEN)
    info = f"obuntu-pqc-v{OBPQ_VERSION}|{alg}|AES-256-GCM".encode("utf-8")
    aead_key = hkdf_sha3_256(shared_secret, salt, info, AES_KEY_LEN)

    header_core: dict[str, Any] = {
        "alg": alg,
        "cipher": "AES-256-GCM",
        "kdf": "HKDF-SHA3-256",
        "kem_ct": base64.b64encode(kem_ct).decode("ascii"),
        "nonce": base64.b64encode(nonce).decode("ascii"),
        "salt": base64.b64encode(salt).decode("ascii"),
        "v": OBPQ_VERSION,
    }
    if purpose:
        header_core["purpose"] = purpose
    aad = _build_aad(header_core)
    ciphertext, tag = aes256_gcm_encrypt(aead_key, nonce, plaintext, aad)

    full_header = dict(header_core)
    full_header["tag"] = base64.b64encode(tag).decode("ascii")
    header_bytes = json.dumps(full_header, sort_keys=True, separators=(",", ":")).encode("utf-8")

    envelope = (
        OBPQ_MAGIC
        + struct.pack("!HI", OBPQ_VERSION, len(header_bytes))
        + header_bytes
        + ciphertext
    )
    meta: dict[str, Any] = {
        "alg": alg,
        "cipher": "AES-256-GCM",
        "kdf": "HKDF-SHA3-256",
        "plaintext_bytes": len(plaintext),
        "envelope_bytes": len(envelope),
    }
    if purpose:
        meta["purpose"] = purpose
    return envelope, meta


def decrypt_bytes(
    key_path: str | pathlib.Path,
    raw: bytes,
    *,
    expected_purpose: str | None = None,
) -> tuple[bytes, dict[str, Any]]:
    priv = pathlib.Path(key_path)
    if not priv.is_file():
        raise CryptoError(f"Private key not found: {priv}")

    if len(raw) < 10 or raw[:4] != OBPQ_MAGIC:
        raise CryptoError("Invalid .obpq envelope: bad magic header")
    version, header_len = struct.unpack("!HI", raw[4:10])
    if version != OBPQ_VERSION:
        raise CryptoError(f"Unsupported .obpq envelope version: {version}")
    if header_len <= 0 or 10 + header_len > len(raw):
        raise CryptoError("Invalid .obpq envelope: corrupted header length")

    try:
        header = json.loads(raw[10 : 10 + header_len].decode("utf-8"))
    except Exception as exc:
        raise CryptoError(f"Invalid .obpq envelope header JSON: {exc}") from exc

    ciphertext = raw[10 + header_len :]
    try:
        alg = str(header["alg"])
        if alg not in KEM_ALGORITHMS:
            raise CryptoError(f"Unsupported KEM algorithm in envelope: {alg!r}")
        if header.get("cipher") != "AES-256-GCM" or header.get("kdf") != "HKDF-SHA3-256":
            raise CryptoError("Unsupported cipher or KDF in envelope")
        if expected_purpose is not None and header.get("purpose") != expected_purpose:
            raise CryptoError(
                f"Envelope purpose mismatch: expected {expected_purpose!r}, got {header.get('purpose')!r}"
            )
        kem_ct = base64.b64decode(header["kem_ct"], validate=True)
        nonce = base64.b64decode(header["nonce"], validate=True)
        salt = base64.b64decode(header["salt"], validate=True)
        tag = base64.b64decode(header["tag"], validate=True)
    except CryptoError:
        raise
    except Exception as exc:
        raise CryptoError(f"Malformed .obpq header fields: {exc}") from exc

    with tempfile.TemporaryDirectory(prefix="obuntu-pqc-dec-") as td:
        os.chmod(td, 0o700)
        td_path = pathlib.Path(td)
        kem_ct_file = td_path / "kem.ct"
        ss_file = td_path / "shared.bin"
        kem_ct_file.write_bytes(kem_ct)
        _run(
            [
                "openssl",
                "pkeyutl",
                "-decap",
                "-inkey",
                str(priv),
                "-in",
                str(kem_ct_file),
                "-out",
                str(ss_file),
            ],
            check=True,
        )
        shared_secret = ss_file.read_bytes()

    info = f"obuntu-pqc-v{version}|{alg}|AES-256-GCM".encode("utf-8")
    aead_key = hkdf_sha3_256(shared_secret, salt, info, AES_KEY_LEN)

    header_core = {k: v for k, v in header.items() if k != "tag"}
    aad = _build_aad(header_core)

    # Verify GCM tag BEFORE returning plaintext (fail-closed)
    plaintext = aes256_gcm_decrypt(aead_key, nonce, ciphertext, aad, tag)
    meta: dict[str, Any] = {
        "alg": alg,
        "plaintext_bytes": len(plaintext),
    }
    if "purpose" in header:
        meta["purpose"] = header["purpose"]
    return plaintext, meta


def encrypt_file(
    pub_path: str | pathlib.Path,
    in_path: str | pathlib.Path,
    out_path: str | pathlib.Path | None = None,
) -> dict[str, Any]:
    src = pathlib.Path(in_path)
    dst = pathlib.Path(out_path) if out_path else pathlib.Path(f"{src}.obpq")
    if not src.is_file():
        raise CryptoError(f"Input file not found: {src}")

    envelope, meta = encrypt_bytes(pub_path, src.read_bytes())
    _atomic_write_bytes(dst, envelope, 0o644)
    return {
        **meta,
        "input": str(src),
        "output": str(dst),
    }


def decrypt_file(
    key_path: str | pathlib.Path,
    in_path: str | pathlib.Path,
    out_path: str | pathlib.Path | None = None,
) -> dict[str, Any]:
    src = pathlib.Path(in_path)
    if out_path:
        dst = pathlib.Path(out_path)
    elif str(src).endswith(".obpq"):
        dst = pathlib.Path(str(src)[:-5])
    else:
        dst = pathlib.Path(f"{src}.dec")

    if not src.is_file():
        raise CryptoError(f"Encrypted input not found: {src}")

    plaintext, meta = decrypt_bytes(key_path, src.read_bytes())
    _atomic_write_bytes(dst, plaintext, 0o600)
    return {
        **meta,
        "input": str(src),
        "output": str(dst),
    }


# ---- Post-Quantum WireGuard PSK, ML-KEM Exchange & Rosenpass Templates ----

WG_KEY_LEN = 32


def is_valid_wg_key(key_b64: str) -> bool:
    """Validate an exact 32-byte base64 WireGuard key/PSK (44 chars)."""
    s = key_b64.strip()
    if len(s) != 44:
        return False
    try:
        return len(base64.b64decode(s, validate=True)) == WG_KEY_LEN
    except Exception:
        return False


def generate_wg_psk() -> str:
    """Generate a cryptographically strong 256-bit WireGuard PresharedKey (44-char base64)."""
    return base64.b64encode(os.urandom(WG_KEY_LEN)).decode("ascii")


def wg_psk_fingerprint(psk_b64: str) -> str:
    """Non-secret SHA-256 fingerprint (16 hex chars) for out-of-band PSK confirmation."""
    raw = base64.b64decode(psk_b64.strip(), validate=True)
    return hashlib.sha256(raw).hexdigest()[:16]


def _resolve_wg_peer_pub(peer_spec: str) -> str:
    candidate = peer_spec.strip()
    if is_valid_wg_key(candidate):
        return candidate
    p = pathlib.Path(candidate)
    if p.is_file():
        val = p.read_text(encoding="utf-8").strip()
        if is_valid_wg_key(val):
            return val
    raise CryptoError(
        "Invalid WireGuard peer public key: expected a 44-character base64 key or path to a file containing one."
    )


def render_rosenpass_template(
    *,
    peer_pub: str | None = None,
    device: str = "wg0",
    endpoint: str = "vpn.example.com:9999",
    listen: str = "0.0.0.0:9999",
) -> str:
    """Render a valid Rosenpass TOML config snippet + hardened systemd unit (as TOML comments)."""
    peer_line = f'peer = "{peer_pub}"\n' if peer_pub else '# peer = "<WIREGUARD_PEER_PUBLIC_KEY>"\n'
    device_line = f'device = "{device}"\n' if peer_pub else f'# device = "{device}"\n'
    return (
        "# Obuntu Post-Quantum WireGuard PSK Rotator (Rosenpass)\n"
        "# Hybrid Classic McEliece + Kyber/ML-KEM continuous PSK rotation for WireGuard.\n"
        "# Optional tool — zero extra default packages required on Obuntu.\n"
        "# Quick start:\n"
        "#   1. Install rosenpass (upstream release or distro package)\n"
        "#   2. Generate Rosenpass keys: rosenpass gen-keys /etc/rosenpass/config.toml\n"
        "#   3. Exchange /etc/rosenpass/pqpk with your peer and update endpoint/peer below\n"
        "#   4. Install the systemd unit (commented at the bottom) to /etc/systemd/system/rosenpass.service\n"
        "#   5. sudo systemctl enable --now rosenpass.service\n"
        "\n"
        'public_key = "/etc/rosenpass/pqpk"\n'
        'secret_key = "/etc/rosenpass/pqsk"\n'
        f'listen = ["{listen}"]\n'
        'verbosity = "Verbose"\n'
        "\n"
        "[[peers]]\n"
        'public_key = "/etc/rosenpass/peer-pqpk"\n'
        f'endpoint = "{endpoint}"\n'
        'key_out = "/run/rosenpass/wg0.psk"\n'
        f"{device_line}"
        f"{peer_line}"
        "\n"
        "# --- Optional systemd unit (/etc/systemd/system/rosenpass.service) ---\n"
        "# [Unit]\n"
        "# Description=Rosenpass Post-Quantum WireGuard PSK Rotator\n"
        "# After=network-online.target\n"
        "# Wants=network-online.target\n"
        "#\n"
        "# [Service]\n"
        "# Type=simple\n"
        "# ExecStart=/usr/local/bin/rosenpass exchange-config /etc/rosenpass/config.toml\n"
        "# Restart=on-failure\n"
        "# RestartSec=5\n"
        "# RuntimeDirectory=rosenpass\n"
        "# RuntimeDirectoryMode=0700\n"
        "# NoNewPrivileges=yes\n"
        "# ProtectSystem=strict\n"
        "# ProtectHome=yes\n"
        "# PrivateTmp=yes\n"
        "# ReadOnlyPaths=/etc/rosenpass\n"
        "# CapabilityBoundingSet=CAP_NET_ADMIN\n"
        "# AmbientCapabilities=CAP_NET_ADMIN\n"
        "#\n"
        "# [Install]\n"
        "# WantedBy=multi-user.target\n"
    )


def render_wg_peer_config(
    peer_pub: str,
    *,
    psk: str | None = None,
    psk_file: str | None = None,
) -> str:
    """Render a WireGuard [Peer] config snippet with post-quantum 256-bit PresharedKey."""
    lines = [
        "[Peer]",
        f"PublicKey = {peer_pub}",
    ]
    if psk_file:
        lines.append(f"# PresharedKey stored securely (mode 0600) at: {psk_file}")
        lines.append(f"# Apply live with: sudo wg set wg0 peer {peer_pub} preshared-key {psk_file}")
        lines.append(f"# Or via NetworkManager: obuntu-vpn pqc-psk <connection> --psk-file {psk_file}")
    elif psk:
        lines.append(f"PresharedKey = {psk}")
    return "\n".join(lines) + "\n"


def wg_psk_generate(
    *,
    out_path: str | pathlib.Path | None = None,
    peer_config: str | None = None,
    rotator_template: bool = False,
) -> dict[str, Any]:
    """Generate a 256-bit WireGuard PSK, optional [Peer] config, or Rosenpass TOML template."""
    peer_pub = _resolve_wg_peer_pub(peer_config) if peer_config else None

    if rotator_template:
        tpl = render_rosenpass_template(peer_pub=peer_pub)
        out_str: str | None = None
        if out_path is not None:
            dst = pathlib.Path(out_path)
            _atomic_write_bytes(dst, tpl.encode("utf-8"), 0o600)
            out_str = str(dst)
        return {
            "kind": "rosenpass_template",
            "template": tpl,
            "output": out_str,
            "peer_public_key": peer_pub,
        }

    psk = generate_wg_psk()
    fp = wg_psk_fingerprint(psk)
    out_str = None
    if out_path is not None:
        dst = pathlib.Path(out_path)
        _atomic_write_bytes(dst, f"{psk}\n".encode("ascii"), 0o600)
        out_str = str(dst)

    snippet = (
        render_wg_peer_config(peer_pub, psk=None if out_str else psk, psk_file=out_str)
        if peer_pub
        else None
    )
    return {
        "kind": "wg_psk",
        "psk": psk,
        "psk_bits": 256,
        "pq_symmetric_bits": 128,
        "psk_fingerprint": fp,
        "output": out_str,
        "peer_public_key": peer_pub,
        "peer_config": snippet,
    }


def wg_exchange_wrap(
    pub_path: str | pathlib.Path,
    out_path: str | pathlib.Path,
    *,
    psk_out: str | pathlib.Path | None = None,
    psk_in: str | pathlib.Path | None = None,
) -> dict[str, Any]:
    """Generate (or load) a 256-bit WireGuard PSK and wrap it in an ML-KEM .obpq envelope."""
    if psk_in is not None:
        src_psk = pathlib.Path(psk_in)
        if not src_psk.is_file():
            raise CryptoError(f"PSK input file not found: {src_psk}")
        psk = src_psk.read_text(encoding="utf-8").strip()
        if not is_valid_wg_key(psk):
            raise CryptoError(f"Invalid 32-byte base64 WireGuard PSK in {src_psk}")
    else:
        psk = generate_wg_psk()

    payload = f"{psk}\n".encode("ascii")
    envelope, meta = encrypt_bytes(pub_path, payload, purpose="wireguard-psk")

    dst = pathlib.Path(out_path)
    _atomic_write_bytes(dst, envelope, 0o644)

    psk_out_str: str | None = None
    if psk_out is not None:
        psk_dst = pathlib.Path(psk_out)
        _atomic_write_bytes(psk_dst, payload, 0o600)
        psk_out_str = str(psk_dst)

    return {
        "alg": meta["alg"],
        "cipher": meta["cipher"],
        "kdf": meta["kdf"],
        "purpose": "wireguard-psk",
        "envelope": str(dst),
        "envelope_bytes": len(envelope),
        "psk_out": psk_out_str,
        "psk_bits": 256,
        "pq_symmetric_bits": 128,
        "psk_fingerprint": wg_psk_fingerprint(psk),
        "psk": psk,
    }


def wg_exchange_unwrap(
    key_path: str | pathlib.Path,
    in_path: str | pathlib.Path,
    out_path: str | pathlib.Path,
) -> dict[str, Any]:
    """Unwrap an ML-KEM .obpq WireGuard PSK envelope directly into a 0600 key file (fail-closed)."""
    src = pathlib.Path(in_path)
    if not src.is_file():
        raise CryptoError(f"Envelope file not found: {src}")

    plaintext, meta = decrypt_bytes(key_path, src.read_bytes(), expected_purpose="wireguard-psk")
    try:
        psk = plaintext.decode("ascii").strip()
    except UnicodeDecodeError as exc:
        raise CryptoError("Unwrapped payload is not a valid ASCII WireGuard PSK") from exc

    if not is_valid_wg_key(psk):
        raise CryptoError("Unwrapped payload is not a valid 32-byte base64 WireGuard PSK")

    dst = pathlib.Path(out_path)
    _atomic_write_bytes(dst, f"{psk}\n".encode("ascii"), 0o600)
    return {
        "alg": meta["alg"],
        "purpose": "wireguard-psk",
        "input": str(src),
        "output": str(dst),
        "mode": "0600",
        "psk_bits": 256,
        "pq_symmetric_bits": 128,
        "psk_fingerprint": wg_psk_fingerprint(psk),
    }


def sign_file(
    key_path: str | pathlib.Path,
    in_path: str | pathlib.Path,
    out_path: str | pathlib.Path | None = None,
) -> dict[str, Any]:
    priv = pathlib.Path(key_path)
    src = pathlib.Path(in_path)
    dst = pathlib.Path(out_path) if out_path else pathlib.Path(f"{src}.sig")

    if not priv.is_file():
        raise CryptoError(f"Private key not found: {priv}")
    if not src.is_file():
        raise CryptoError(f"Input file not found: {src}")

    alg = _detect_key_algorithm(priv, pubin=False)
    if alg not in SIGN_ALGORITHMS:
        raise CryptoError(f"Signing requires an ML-DSA or SLH-DSA private key, got {alg!r}")

    with tempfile.TemporaryDirectory(prefix="obuntu-pqc-sign-") as td:
        os.chmod(td, 0o700)
        tmp_sig = pathlib.Path(td) / "out.sig"
        _run(
            [
                "openssl",
                "pkeyutl",
                "-sign",
                "-rawin",
                "-inkey",
                str(priv),
                "-in",
                str(src),
                "-out",
                str(tmp_sig),
            ],
            check=True,
        )
        sig_bytes = tmp_sig.read_bytes()

    _atomic_write_bytes(dst, sig_bytes, 0o644)
    return {
        "alg": alg,
        "input": str(src),
        "signature": str(dst),
        "signature_bytes": len(sig_bytes),
    }


def verify_file(
    pub_path: str | pathlib.Path,
    in_path: str | pathlib.Path,
    sig_path: str | pathlib.Path,
) -> dict[str, Any]:
    pub = pathlib.Path(pub_path)
    src = pathlib.Path(in_path)
    sig = pathlib.Path(sig_path)

    if not pub.is_file():
        raise CryptoError(f"Public key not found: {pub}")
    if not src.is_file():
        raise CryptoError(f"Input file not found: {src}")
    if not sig.is_file():
        raise CryptoError(f"Signature file not found: {sig}")

    alg = _detect_key_algorithm(pub, pubin=True)
    if alg not in SIGN_ALGORITHMS:
        raise CryptoError(f"Verification requires an ML-DSA or SLH-DSA public key, got {alg!r}")

    proc = _run(
        [
            "openssl",
            "pkeyutl",
            "-verify",
            "-rawin",
            "-pubin",
            "-inkey",
            str(pub),
            "-in",
            str(src),
            "-sigfile",
            str(sig),
        ]
    )
    ok = proc.returncode == 0 and "Signature Verified Successfully" in proc.stdout
    return {
        "ok": ok,
        "alg": alg,
        "input": str(src),
        "signature": str(sig),
        "detail": (proc.stdout or proc.stderr).strip(),
    }


# ---- OpenSSL Policy Validation & Idempotent Wiring ----

def validate_openssl_config(conf_path: str | pathlib.Path) -> tuple[bool, str]:
    """Validate an OpenSSL config file with both `openssl version` and Python ssl TLS context init."""
    cfg = str(pathlib.Path(conf_path).resolve())
    env = dict(os.environ)
    env["OPENSSL_CONF"] = cfg
    r1 = _run(["openssl", "version"], env=env)
    if r1.returncode != 0:
        return False, f"openssl version failed: {(r1.stderr or r1.stdout).strip()}"
    r2 = _run(
        [sys.executable, "-c", "import ssl; ssl.create_default_context()"],
        env=env,
    )
    if r2.returncode != 0:
        return False, f"TLS system_default config error: {(r2.stderr or r2.stdout).strip()}"
    return True, r1.stdout.strip()


def apply_openssl_policy(
    policy_path: pathlib.Path = DEFAULT_OPENSSL_POLICY,
    openssl_cnf: pathlib.Path = DEFAULT_OPENSSL_CNF,
    conf_d: pathlib.Path = DEFAULT_OPENSSL_CONF_D,
) -> dict[str, Any]:
    """Idempotently wire /etc/ssl/obuntu-pqc.cnf without breaking /etc/ssl/openssl.cnf on upgrades."""
    if not policy_path.is_file():
        raise CryptoError(f"OpenSSL PQC policy file missing: {policy_path}")

    ok, detail = validate_openssl_config(policy_path)
    if not ok:
        raise CryptoError(f"OpenSSL PQC policy validation failed: {detail}")

    cnf_text = openssl_cnf.read_text(encoding="utf-8") if openssl_cnf.is_file() else ""
    include_line = f".include {policy_path}"

    # Preferred path on Ubuntu 26.04 LTS: drop-in under /etc/ssl/openssl.conf.d/
    # so /etc/ssl/openssl.cnf is never modified and apt upgrades stay conflict-free.
    uses_conf_d = bool(
        re.search(rf"^\s*\.include\s+{re.escape(str(conf_d))}\s*$", cnf_text, re.M)
    )
    if uses_conf_d and conf_d.is_dir():
        dropin = conf_d / "99-obuntu-pqc.cnf"
        dropin_content = (
            "# Obuntu Post-Quantum Cryptography (PQC) OpenSSL 3.5+ drop-in\n"
            f"{include_line}\n"
        )
        # Validate combined config in a temp file before writing
        with tempfile.TemporaryDirectory(prefix="obuntu-ssl-check-") as td:
            test_cnf = pathlib.Path(td) / "openssl.cnf"
            test_cnf.write_text(cnf_text + "\n" + dropin_content, encoding="utf-8")
            ok2, detail2 = validate_openssl_config(test_cnf)
            if not ok2:
                raise CryptoError(f"Combined OpenSSL config validation failed: {detail2}")

        if dropin.is_file() and dropin.read_text(encoding="utf-8") == dropin_content:
            return {"ok": True, "method": "conf.d", "path": str(dropin), "changed": False}
        _atomic_write_bytes(dropin, dropin_content.encode("utf-8"), 0o644)
        return {"ok": True, "method": "conf.d", "path": str(dropin), "changed": True}

    # Fallback path: idempotent `.include /etc/ssl/obuntu-pqc.cnf` in /etc/ssl/openssl.cnf
    if re.search(rf"^\s*\.include\s+{re.escape(str(policy_path))}\s*$", cnf_text, re.M):
        return {"ok": True, "method": "include", "path": str(openssl_cnf), "changed": False}

    updated = cnf_text.rstrip() + "\n\n# Obuntu Post-Quantum Cryptography (PQC) policy\n" + include_line + "\n"
    with tempfile.TemporaryDirectory(prefix="obuntu-ssl-check-") as td:
        test_cnf = pathlib.Path(td) / "openssl.cnf"
        test_cnf.write_text(updated, encoding="utf-8")
        ok2, detail2 = validate_openssl_config(test_cnf)
        if not ok2:
            raise CryptoError(f"Combined OpenSSL config validation failed: {detail2}")

    bak = openssl_cnf.with_suffix(openssl_cnf.suffix + ".obuntu-bak")
    if openssl_cnf.is_file() and not bak.exists():
        shutil.copy2(openssl_cnf, bak)
    _atomic_write_bytes(openssl_cnf, updated.encode("utf-8"), 0o644)
    return {"ok": True, "method": "include", "path": str(openssl_cnf), "changed": True}


# ---- PQC & Kernel Mode Switchers ----

def set_pqc_mode(
    mode: str,
    *,
    ssh_client_strict: pathlib.Path = SSH_CLIENT_STRICT_CONF,
    ssh_server_strict: pathlib.Path = SSH_SERVER_STRICT_CONF,
    apply_ssl: bool = True,
) -> dict[str, Any]:
    if mode not in ("balanced", "strict"):
        raise CryptoError(f"Invalid PQC mode {mode!r}; expected 'balanced' or 'strict'")

    ssl_res: dict[str, Any] = {"skipped": True}
    if apply_ssl and DEFAULT_OPENSSL_POLICY.is_file():
        ssl_res = apply_openssl_policy()

    changed_files: list[str] = []
    if mode == "strict":
        ssh_client_strict.parent.mkdir(parents=True, exist_ok=True)
        _atomic_write_bytes(ssh_client_strict, STRICT_SSH_CLIENT_CONTENT.encode("utf-8"), 0o644)
        changed_files.append(str(ssh_client_strict))
        if ssh_server_strict.parent.is_dir():
            _atomic_write_bytes(ssh_server_strict, STRICT_SSH_SERVER_CONTENT.encode("utf-8"), 0o644)
            changed_files.append(str(ssh_server_strict))
    else:
        for p in (ssh_client_strict, ssh_server_strict):
            if p.exists():
                p.unlink()
                changed_files.append(f"removed:{p}")

    return {"ok": True, "mode": mode, "openssl": ssl_res, "ssh_changes": changed_files}


def set_kernel_mode(
    mode: str,
    *,
    mode_file: pathlib.Path = KERNEL_MODE_FILE,
    run_system_cmds: bool = True,
) -> dict[str, Any]:
    if mode not in ("balanced", "strict"):
        raise CryptoError(f"Invalid kernel mode {mode!r}; expected 'balanced' or 'strict'")

    _atomic_write_bytes(mode_file, f"{mode}\n".encode("utf-8"), 0o644)

    sysctl_ok = None
    grub_ok = None
    if run_system_cmds:
        if shutil.which("sysctl"):
            sysctl_ok = _run(["sysctl", "--system"]).returncode == 0
        if shutil.which("update-grub"):
            grub_ok = _run(["update-grub"], timeout=90).returncode == 0

    return {
        "ok": True,
        "mode": mode,
        "mode_file": str(mode_file),
        "sysctl_applied": sysctl_ok,
        "grub_updated": grub_ok,
        "reboot_required": True,
    }


# ---- Live PQC & Kernel 7.0 Security Audit ----

def _audit_tls(
    policy_path: pathlib.Path = DEFAULT_OPENSSL_POLICY,
    openssl_cnf: pathlib.Path = DEFAULT_OPENSSL_CNF,
    conf_d: pathlib.Path = DEFAULT_OPENSSL_CONF_D,
) -> dict[str, Any]:
    ver_r = _run(["openssl", "version"])
    openssl_version = ver_r.stdout.strip() if ver_r.returncode == 0 else "unavailable"

    kem_r = _run(["openssl", "list", "-kem-algorithms"])
    kem_text = kem_r.stdout if kem_r.returncode == 0 else ""
    ml_kem = [
        alg
        for alg in (
            "ML-KEM-512",
            "ML-KEM-768",
            "ML-KEM-1024",
            "X25519MLKEM768",
            "SecP256r1MLKEM768",
            "SecP384r1MLKEM1024",
        )
        if alg in kem_text
    ]

    sig_r = _run(["openssl", "list", "-signature-algorithms"])
    sig_text = sig_r.stdout if sig_r.returncode == 0 else ""
    ml_dsa = [alg for alg in ("ML-DSA-44", "ML-DSA-65", "ML-DSA-87") if alg in sig_text]
    slh_dsa = sorted(set(re.findall(r"SLH-DSA-(?:SHA2|SHAKE)-(?:128|192|256)[sf]", sig_text)))

    policy_present = policy_path.is_file()
    hybrid_group = ""
    if policy_present:
        ptext = policy_path.read_text(encoding="utf-8", errors="replace")
        m = re.search(r"^\s*Groups\s*=\s*(.+)$", ptext, re.M)
        if m and "X25519MLKEM768" in m.group(1):
            hybrid_group = "X25519MLKEM768"

    dropin = conf_d / "99-obuntu-pqc.cnf"
    cnf_text = openssl_cnf.read_text(encoding="utf-8", errors="replace") if openssl_cnf.is_file() else ""
    policy_active = bool(
        (dropin.is_file() and str(policy_path) in dropin.read_text(encoding="utf-8", errors="replace"))
        or re.search(rf"^\s*\.include\s+{re.escape(str(policy_path))}\s*$", cnf_text, re.M)
        or os.environ.get("OPENSSL_CONF") == str(policy_path)
    )

    return {
        "openssl_version": openssl_version,
        "ml_kem": ml_kem,
        "ml_dsa": ml_dsa,
        "slh_dsa": slh_dsa,
        "policy_file": str(policy_path),
        "policy_present": policy_present,
        "policy_active": policy_active,
        "hybrid_group": hybrid_group,
        "ready": bool("X25519MLKEM768" in ml_kem and "ML-KEM-768" in ml_kem),
    }


def _audit_ssh(
    client_conf: pathlib.Path = SSH_CLIENT_CONF,
    client_strict: pathlib.Path = SSH_CLIENT_STRICT_CONF,
    server_conf: pathlib.Path = SSH_SERVER_CONF,
    server_strict: pathlib.Path = SSH_SERVER_STRICT_CONF,
) -> dict[str, Any]:
    ssh_bin = shutil.which("ssh")
    version = "unavailable"
    active_kex: list[str] = []
    active_ciphers: list[str] = []
    active_macs: list[str] = []

    if ssh_bin:
        vr = _run([ssh_bin, "-V"])
        # OpenSSH prints version to stderr
        version = (vr.stderr or vr.stdout).strip().splitlines()[0] if (vr.stderr or vr.stdout) else "unknown"
        gr = _run([ssh_bin, "-G", "localhost"])
        if gr.returncode == 0:
            for line in gr.stdout.splitlines():
                parts = line.split(None, 1)
                if len(parts) != 2:
                    continue
                k, v = parts[0].lower(), parts[1].strip()
                if k == "kexalgorithms":
                    active_kex = [x for x in v.split(",") if x]
                elif k == "ciphers":
                    active_ciphers = [x for x in v.split(",") if x]
                elif k == "macs":
                    active_macs = [x for x in v.split(",") if x]

    first_kex = active_kex[0] if active_kex else ""
    pqc_kex_first = first_kex.startswith(("mlkem768", "sntrup761"))
    all_active = set(active_kex) | set(active_ciphers) | set(active_macs)
    weak_present = sorted(a for a in WEAK_SSH_ALGOS if a in all_active)
    mode = "strict" if (client_strict.is_file() or server_strict.is_file()) else "balanced"

    return {
        "version": version,
        "mode": mode,
        "active_kex": active_kex,
        "first_kex": first_kex,
        "pqc_kex_first": pqc_kex_first,
        "weak_algos_present": weak_present,
        "weak_stripped": len(weak_present) == 0 and bool(active_kex),
        "client_policy_present": client_conf.is_file(),
        "server_policy_present": server_conf.is_file(),
        "ready": pqc_kex_first,
    }


def parse_cryptsetup_status(output: str) -> dict[str, Any]:
    """Parse `cryptsetup status <name>` stdout into structured cipher/keysize/device metadata."""
    info: dict[str, Any] = {
        "luks_type": None,
        "cipher": None,
        "keysize_bits": None,
        "device": None,
        "sector_size": None,
    }
    m_t = re.search(r"^\s*type:\s*(\S+)", output, re.M)
    if m_t:
        info["luks_type"] = m_t.group(1).strip()
    m_c = re.search(r"^\s*cipher:\s*(\S+)", output, re.M)
    if m_c:
        info["cipher"] = m_c.group(1).strip()
    m_k = re.search(r"^\s*keysize:\s*(\d+)\b", output, re.M)
    if m_k:
        info["keysize_bits"] = int(m_k.group(1))
    m_d = re.search(r"^\s*device:\s*(\S+)", output, re.M)
    if m_d:
        info["device"] = m_d.group(1).strip()
    m_s = re.search(r"^\s*sector\s+size:\s*(\d+)\b", output, re.M)
    if m_s:
        info["sector_size"] = int(m_s.group(1))
    return info


def parse_cryptsetup_luks_dump(output: str) -> dict[str, Any]:
    """Parse `cryptsetup luksDump <device>` stdout (LUKS2 and LUKS1)."""
    info: dict[str, Any] = {
        "luks_version": None,
        "cipher": None,
        "keysize_bits": None,
        "pbkdf": None,
        "hash": None,
    }
    m_v = re.search(r"^\s*Version:\s*(\d+)", output, re.M)
    if m_v:
        info["luks_version"] = f"LUKS{m_v.group(1)}"

    # LUKS2 Data segments `cipher: aes-xts-plain64` (preferred) or Keyslot `Cipher:`
    m_c = re.search(r"^\s*cipher:\s*(\S+)", output, re.M)
    if not m_c:
        m_c = re.search(r"^\s*Cipher:\s*(\S+)", output, re.M)
    if m_c:
        info["cipher"] = m_c.group(1).strip()
    else:
        # LUKS1 fallback: `Cipher name: aes` + `Cipher mode: xts-plain64`
        m_cn = re.search(r"^\s*Cipher name:\s*(\S+)", output, re.M)
        m_cm = re.search(r"^\s*Cipher mode:\s*(\S+)", output, re.M)
        if m_cn and m_cm:
            info["cipher"] = f"{m_cn.group(1).strip()}-{m_cm.group(1).strip()}"

    # LUKS2 Keyslots `Key: 512 bits` / `Cipher key: 512 bits`, or LUKS1 `MK bits: 512`
    for pat in (
        r"^\s*Key:\s*(\d+)\s*bits\b",
        r"^\s*Cipher key:\s*(\d+)\s*bits\b",
        r"^\s*MK bits:\s*(\d+)\b",
    ):
        m_k = re.search(pat, output, re.M)
        if m_k:
            info["keysize_bits"] = int(m_k.group(1))
            break

    # Keyslot PBKDF (e.g., `PBKDF: argon2id`)
    pbkdfs = [m.group(1).strip().lower() for m in re.finditer(r"^\s*PBKDF:\s*(\S+)", output, re.M)]
    if pbkdfs:
        info["pbkdf"] = "argon2id" if "argon2id" in pbkdfs else pbkdfs[0]

    # Header / digest hash (`Hash: sha512` / `Hash spec: sha256`)
    m_h = re.search(r"^\s*Hash(?:\s+spec)?:\s*(\S+)", output, re.M)
    if m_h:
        info["hash"] = m_h.group(1).strip().lower()
    return info


def compute_pq_symmetric_bits(cipher: str | None, keysize_bits: int | None) -> int | None:
    """Compute effective post-quantum symmetric strength (Grover's algorithm halves key strength).

    In XTS mode (e.g., aes-xts-plain64), the key is split into two equal keys (AES key + tweak key),
    so effective classical symmetric strength is keysize_bits // 2 and PQ strength is keysize_bits // 4
    (512-bit XTS => 256-bit AES => 128-bit post-quantum security; 256-bit XTS => 64-bit PQ).
    """
    if keysize_bits is None or keysize_bits <= 0:
        return None
    if cipher and "xts" in cipher.lower():
        return keysize_bits // 4
    return keysize_bits // 2


def evaluate_luks_volume(
    *,
    luks_version: str,
    cipher: str | None,
    keysize_bits: int | None,
    pbkdf: str | None = None,
) -> tuple[int | None, bool]:
    """Return (pq_symmetric_bits, pq_ready) for a single LUKS volume."""
    pq_bits = compute_pq_symmetric_bits(cipher, keysize_bits)
    pbkdf_ok = True if pbkdf is None else (pbkdf.lower() == "argon2id")
    pq_ready = bool(
        luks_version == "LUKS2"
        and pq_bits is not None
        and pq_bits >= 128
        and pbkdf_ok
    )
    return pq_bits, pq_ready


def _audit_disk(
    *,
    sys_block: pathlib.Path = pathlib.Path("/sys/block"),
    runner: Callable[[list[str]], subprocess.CompletedProcess[str]] | None = None,
    cryptsetup_bin: str | None = None,
    lsblk_bin: str | None = None,
    allow_unprivileged_cryptsetup: bool = False,
) -> dict[str, Any]:
    run_fn = runner or _run
    cs_bin = cryptsetup_bin if cryptsetup_bin is not None else shutil.which("cryptsetup")
    lb_bin = lsblk_bin if lsblk_bin is not None else shutil.which("lsblk")
    can_cryptsetup = bool(cs_bin) and (
        runner is not None or allow_unprivileged_cryptsetup or os.geteuid() == 0
    )

    mappings: list[dict[str, Any]] = []
    if sys_block.is_dir():
        for dm in sorted(sys_block.glob("dm-*")):
            uuid_file = dm / "dm" / "uuid"
            name_file = dm / "dm" / "name"
            try:
                uuid_val = uuid_file.read_text(encoding="utf-8").strip()
            except OSError:
                continue
            if not uuid_val.startswith("CRYPT-"):
                continue
            try:
                dm_name = name_file.read_text(encoding="utf-8").strip()
            except OSError:
                dm_name = dm.name
            parts = uuid_val.split("-")
            luks_ver = parts[1] if len(parts) > 1 else "CRYPT"

            cipher: str | None = None
            keysize_bits: int | None = None
            pbkdf: str | None = None
            luks_hash: str | None = None
            backing_dev: str | None = None

            # Discover underlying slave device from sysfs as a fallback for luksDump
            slaves_dir = dm / "slaves"
            if slaves_dir.is_dir():
                try:
                    slaves = sorted(p.name for p in slaves_dir.iterdir())
                    if slaves:
                        backing_dev = f"/dev/{slaves[0]}"
                except OSError:
                    pass

            if can_cryptsetup and cs_bin:
                cr = run_fn([cs_bin, "status", dm_name])
                if cr.returncode == 0:
                    st = parse_cryptsetup_status(cr.stdout)
                    if st["luks_type"]:
                        luks_ver = st["luks_type"]
                    if st["cipher"]:
                        cipher = st["cipher"]
                    if st["keysize_bits"] is not None:
                        keysize_bits = st["keysize_bits"]
                    if st["device"]:
                        backing_dev = st["device"]

                if backing_dev:
                    dr = run_fn([cs_bin, "luksDump", backing_dev])
                    if dr.returncode == 0:
                        dump = parse_cryptsetup_luks_dump(dr.stdout)
                        if dump["luks_version"]:
                            luks_ver = dump["luks_version"]
                        if cipher is None and dump["cipher"]:
                            cipher = dump["cipher"]
                        if keysize_bits is None and dump["keysize_bits"] is not None:
                            keysize_bits = dump["keysize_bits"]
                        if dump["pbkdf"]:
                            pbkdf = dump["pbkdf"]
                        if dump["hash"]:
                            luks_hash = dump["hash"]

            pq_bits, pq_ready = evaluate_luks_volume(
                luks_version=luks_ver,
                cipher=cipher,
                keysize_bits=keysize_bits,
                pbkdf=pbkdf,
            )
            entry: dict[str, Any] = {
                "device": dm.name,
                "name": dm_name,
                "uuid": uuid_val,
                "luks_version": luks_ver,
                "backing_device": backing_dev,
                "cipher": cipher,
                "keysize_bits": keysize_bits,
                "key_bits": keysize_bits,
                "pbkdf": pbkdf,
                "hash": luks_hash,
                "pq_symmetric_bits": pq_bits,
                "pq_ready": pq_ready,
            }
            mappings.append(entry)

    # Also detect unmapped or underlying crypto_LUKS partitions via lsblk (unprivileged)
    luks_partitions: list[str] = []
    if lb_bin:
        lr = run_fn([lb_bin, "-pnro", "NAME,FSTYPE"])
        if lr.returncode == 0:
            for line in lr.stdout.splitlines():
                cols = line.split()
                if len(cols) >= 2 and cols[1] == "crypto_LUKS":
                    luks_partitions.append(cols[0])

    luks2_active = any(m["luks_version"] == "LUKS2" for m in mappings)
    inspected = [m for m in mappings if m["keysize_bits"] is not None]
    all_verified_pq = bool(mappings) and all(m["pq_ready"] for m in mappings)
    grover_ok = luks2_active and (
        all(m["pq_ready"] for m in inspected) if inspected else True
    )
    if luks2_active and all_verified_pq:
        ciphers = sorted({f"{m['cipher'] or 'LUKS2'} ({m['keysize_bits']}-bit -> {m['pq_symmetric_bits']}-bit PQ)" for m in mappings})
        note = (
            "LUKS2 full-disk encryption verified post-quantum Grover-resistant: "
            + ", ".join(ciphers)
            + "."
        )
    elif luks2_active and inspected and not grover_ok:
        note = (
            "LUKS2 mapping detected with <128-bit post-quantum symmetric strength "
            "(upgrade to aes-xts-plain64 512-bit key + argon2id for 128-bit Grover resistance)."
        )
    elif luks2_active:
        note = (
            "LUKS2 full-disk encryption active (run as root for cryptsetup cipher/keysize/PBKDF inspection). "
            "Standard Ubuntu 26.04 LUKS2 uses AES-256-XTS (512-bit key) + Argon2id (128-bit PQ symmetric)."
        )
    elif luks_partitions:
        note = "LUKS partition detected but not currently mapped via dm-crypt."
    else:
        note = "No active LUKS2 dm-crypt mapping detected on this host."

    return {
        "luks2_active": luks2_active,
        "mappings": mappings,
        "luks_partitions": luks_partitions,
        "pq_ready": all_verified_pq,
        "grover_resistant_ready": grover_ok,
        "note": note,
    }


def _read_lockdown() -> str:
    p = pathlib.Path("/sys/kernel/security/lockdown")
    try:
        text = p.read_text(encoding="utf-8").strip()
    except OSError:
        return "unknown"
    m = re.search(r"\[([^\]]+)\]", text)
    return m.group(1) if m else text


def _read_lsm() -> list[str]:
    p = pathlib.Path("/sys/kernel/security/lsm")
    try:
        return [x.strip() for x in p.read_text(encoding="utf-8").strip().split(",") if x.strip()]
    except OSError:
        return []


def _read_sysctl(key: str) -> tuple[int | None, str]:
    proc_path = pathlib.Path("/proc/sys") / key.replace(".", "/")
    try:
        val = proc_path.read_text(encoding="utf-8").strip()
        return int(val), "live"
    except PermissionError:
        return None, "root_required"
    except (OSError, ValueError):
        return None, "unavailable"


def _audit_kernel(
    mode_file: pathlib.Path = KERNEL_MODE_FILE,
    modprobe_conf: pathlib.Path = MODPROBE_HARDENING_CONF,
    grub_cfg: pathlib.Path = GRUB_HARDENING_CFG,
    sysctl_conf: pathlib.Path = SYSCTL_CEPLUS_CONF,
) -> dict[str, Any]:
    release = platform.release()
    mode = "balanced"
    if mode_file.is_file():
        raw_mode = mode_file.read_text(encoding="utf-8", errors="replace").strip().lower()
        if raw_mode in ("balanced", "strict"):
            mode = raw_mode

    lockdown = _read_lockdown()
    lsm = _read_lsm()

    try:
        cmdline_tokens = set(pathlib.Path("/proc/cmdline").read_text(encoding="utf-8").split())
    except OSError:
        cmdline_tokens = set()

    check_params = list(EXPECTED_BOOT_PARAMS_BALANCED) + ["init_on_free=1"]
    boot_params = {param: (param in cmdline_tokens) for param in check_params}
    expected_params = list(EXPECTED_BOOT_PARAMS_BALANCED) + (["init_on_free=1"] if mode == "strict" else [])
    active_expected = sum(1 for p in expected_params if boot_params.get(p))

    sysctl_conf_text = sysctl_conf.read_text(encoding="utf-8", errors="replace") if sysctl_conf.is_file() else ""
    sysctls: dict[str, dict[str, Any]] = {}
    for key, expected in EXPECTED_SYSCTLS.items():
        live, state = _read_sysctl(key)
        configured = bool(re.search(rf"^\s*-?{re.escape(key)}\s*=\s*{expected}\b", sysctl_conf_text, re.M))
        if live is not None:
            ok = (live >= expected) if key in ("kernel.perf_event_paranoid", "kernel.kptr_restrict", "net.core.bpf_jit_harden") else (live == expected)
        else:
            ok = None
        sysctls[key] = {
            "expected": expected,
            "live": live,
            "state": state,
            "configured": configured,
            "ok": ok,
        }

    blacklist_count = 0
    if modprobe_conf.is_file():
        for line in modprobe_conf.read_text(encoding="utf-8", errors="replace").splitlines():
            if line.strip().startswith("blacklist "):
                blacklist_count += 1

    return {
        "release": release,
        "mode": mode,
        "lockdown": lockdown,
        "lsm": lsm,
        "landlock": "landlock" in lsm,
        "apparmor": "apparmor" in lsm,
        "boot_params": boot_params,
        "boot_params_active_count": active_expected,
        "boot_params_expected_count": len(expected_params),
        "grub_policy_present": grub_cfg.is_file(),
        "sysctls": sysctls,
        "modprobe_blacklist_present": modprobe_conf.is_file(),
        "modprobe_blacklist_count": blacklist_count,
    }


def _split_nmcli_terse(line: str) -> list[str]:
    out: list[str] = []
    cur = ""
    i = 0
    while i < len(line):
        c = line[i]
        if c == "\\" and i + 1 < len(line):
            cur += line[i + 1]
            i += 2
            continue
        if c == ":":
            out.append(cur)
            cur = ""
        else:
            cur += c
        i += 1
    out.append(cur)
    return out


def _nmcli_show_has_wg_psk(text: str) -> bool:
    """Detect whether `nmcli [-s] connection show` output indicates a WireGuard preshared-key."""
    for line in text.splitlines():
        m = re.search(r"preshared-key\s*[:=]\s*(\S+)", line, re.I)
        if not m:
            continue
        val = m.group(1).strip().strip(",;\"'")
        if not val or val.lower() in ("(none)", "none", "--", "unset", "null"):
            continue
        if val == "<hidden>" or is_valid_wg_key(val):
            return True
    return False


def _audit_vpn(
    *,
    sys_net: pathlib.Path = pathlib.Path("/sys/class/net"),
    runner: Callable[[list[str]], subprocess.CompletedProcess[str]] | None = None,
    which: Callable[[str], str | None] = shutil.which,
) -> dict[str, Any]:
    run_fn = runner or _run
    ts_installed = bool(which("tailscale"))
    wg_bin = which("wg")
    wg_installed = bool(wg_bin)
    rosenpass_installed = bool(which("rosenpass"))

    rosenpass_active = False
    systemctl_bin = which("systemctl")
    if systemctl_bin:
        r_rp = run_fn([systemctl_bin, "is-active", "rosenpass"])
        if r_rp.returncode == 0 and r_rp.stdout.strip() == "active":
            rosenpass_active = True
        else:
            r_list = run_fn(
                [systemctl_bin, "list-units", "--type=service", "--state=active", "--no-legend", "rosenpass*"]
            )
            if r_list.returncode == 0 and any(
                ln.strip().startswith("rosenpass") for ln in r_list.stdout.splitlines()
            ):
                rosenpass_active = True

    wg_ifaces: list[str] = []
    if sys_net.is_dir():
        for iface in sorted(sys_net.iterdir()):
            uevent = iface / "uevent"
            try:
                if "DEVTYPE=wireguard" in uevent.read_text(encoding="utf-8", errors="replace"):
                    wg_ifaces.append(iface.name)
            except OSError:
                pass

    wg_psk_ifaces: list[str] = []
    wg_queried_ifaces: set[str] = set()
    if wg_bin and wg_ifaces and (runner is not None or os.geteuid() == 0):
        for iface_name in wg_ifaces:
            r_psk = run_fn([wg_bin, "show", iface_name, "preshared-keys"])
            if r_psk.returncode == 0:
                wg_queried_ifaces.add(iface_name)
                peers = [ln.split() for ln in r_psk.stdout.splitlines() if len(ln.split()) >= 2]
                if peers and all(cols[1] != "(none)" for cols in peers):
                    wg_psk_ifaces.append(iface_name)

    wg_profiles: list[dict[str, Any]] = []
    nmcli_bin = which("nmcli")
    if nmcli_bin:
        r_nm = run_fn([nmcli_bin, "-t", "-f", "NAME,UUID,TYPE,STATE", "connection", "show"])
        if r_nm.returncode == 0:
            for ln in r_nm.stdout.splitlines():
                cols = _split_nmcli_terse(ln)
                if len(cols) < 4 or cols[2] != "wireguard":
                    continue
                name, c_uuid, state = cols[0], cols[1], cols[3]
                active = state == "activated"
                r_show = run_fn([nmcli_bin, "-s", "connection", "show", "uuid", c_uuid])
                if r_show.returncode != 0:
                    r_show = run_fn([nmcli_bin, "connection", "show", "uuid", c_uuid])
                has_psk = r_show.returncode == 0 and _nmcli_show_has_wg_psk(r_show.stdout)
                wg_profiles.append({
                    "name": name,
                    "uuid": c_uuid,
                    "active": active,
                    "state": state or "off",
                    "has_psk": has_psk,
                })

    active_profiles = [p for p in wg_profiles if p["active"]]
    if rosenpass_active:
        pqc_status = "pq-hybrid-rosenpass"
        recommendation = (
            "Rosenpass post-quantum hybrid PSK rotation is active for WireGuard "
            "(Classic McEliece + ML-KEM/Kyber)."
        )
    elif wg_ifaces or active_profiles:
        active_checks: list[bool] = []
        if wg_queried_ifaces:
            for iface_name in wg_ifaces:
                active_checks.append(iface_name in wg_psk_ifaces)
        elif active_profiles:
            active_checks = [bool(p["has_psk"]) for p in active_profiles]
            untracked = max(0, len(wg_ifaces) - len(active_profiles))
            active_checks.extend([False] * untracked)
        else:
            active_checks = [False] * len(wg_ifaces)

        if active_checks and all(active_checks):
            pqc_status = "pq-psk"
            recommendation = (
                "Active WireGuard tunnel(s) use a 256-bit PresharedKey (128-bit PQ symmetric). "
                "Rotate PSKs via `obuntu-crypto wg-exchange` / `obuntu-vpn pqc-psk` or automate "
                "continuous hybrid rotation with Rosenpass (`obuntu-crypto wg-psk --rotator-template`)."
            )
        elif any(active_checks):
            pqc_status = "partial"
            recommendation = (
                "Some active WireGuard tunnel(s) lack a PresharedKey. Apply a 256-bit PSK via "
                "`obuntu-crypto wg-exchange` + `obuntu-vpn pqc-psk <name>`, or pair with Rosenpass "
                "for hybrid post-quantum PSK rotation."
            )
        else:
            pqc_status = "classical"
            recommendation = (
                "Active WireGuard tunnel(s) use classical Curve25519 key exchange without a PSK. "
                "Generate and exchange a 256-bit PSK with `obuntu-crypto wg-exchange` + "
                "`obuntu-vpn pqc-psk <name>`, or pair with Rosenpass for hybrid post-quantum PSK rotation."
            )
    else:
        pqc_status = "classical"
        recommendation = (
            "WireGuard and Tailscale use classical Curve25519 key exchange. "
            "For post-quantum tunnel confidentiality, exchange a 256-bit WireGuard PSK via "
            "`obuntu-crypto wg-exchange` and apply with `obuntu-vpn pqc-psk <name>`, "
            "or pair with Rosenpass (`obuntu-crypto wg-psk --rotator-template`) for hybrid post-quantum PSK rotation."
        )

    return {
        "tailscale_installed": ts_installed,
        "wireguard_installed": wg_installed,
        "rosenpass_installed": rosenpass_installed,
        "rosenpass_active": rosenpass_active,
        "wireguard_active_ifaces": wg_ifaces,
        "wireguard_psk_ifaces": wg_psk_ifaces,
        "wireguard_profiles": wg_profiles,
        "pqc_status": pqc_status,
        "pq_ready": pqc_status in ("pq-hybrid-rosenpass", "pq-psk"),
        "recommendation": recommendation,
    }


def audit() -> dict[str, Any]:
    tls = _audit_tls()
    ssh = _audit_ssh()
    disk = _audit_disk()
    kernel = _audit_kernel()
    vpn = _audit_vpn()

    k_major = ".".join(kernel["release"].split(".")[:2]) if kernel["release"] else "Linux"
    k_mode_label = kernel["mode"].capitalize()
    tls_label = "TLS ML-KEM" if tls["ready"] else "TLS Classical"
    ssh_label = (
        f"SSH ML-KEM ({ssh['mode'].capitalize()})"
        if ssh["pqc_kex_first"] and ssh["mode"] == "strict"
        else ("SSH ML-KEM" if ssh["pqc_kex_first"] else "SSH Classical")
    )
    summary = f"{tls_label} · {ssh_label} · Kernel {k_major} {k_mode_label}"

    return {
        "summary": summary,
        "mode": {
            "pqc": ssh["mode"],
            "kernel": kernel["mode"],
        },
        "tls": tls,
        "ssh": ssh,
        "disk": disk,
        "kernel": kernel,
        "vpn": vpn,
    }


def format_audit_report(report: dict[str, Any]) -> str:
    tls = report["tls"]
    ssh = report["ssh"]
    disk = report["disk"]
    kernel = report["kernel"]
    vpn = report["vpn"]

    lines = [
        "=== Obuntu Post-Quantum Cryptography & Kernel Hardening Audit ===",
        f"Summary: {report['summary']}",
        "",
        "[1] TLS (OpenSSL)",
        f"  Version:        {tls['openssl_version']}",
        f"  Native ML-KEM:  {', '.join(tls['ml_kem']) or 'none'}",
        f"  Native ML-DSA:  {', '.join(tls['ml_dsa']) or 'none'}",
        f"  Native SLH-DSA: {len(tls['slh_dsa'])} variant(s)",
        f"  PQC Policy:     {'active' if tls['policy_active'] else ('installed (not wired)' if tls['policy_present'] else 'not installed')} ({tls['hybrid_group'] or 'default'})",
        "",
        "[2] SSH (OpenSSH)",
        f"  Version:        {ssh['version']}",
        f"  Mode:           {ssh['mode']}",
        f"  First KEX:      {ssh['first_kex'] or 'unknown'} ({'PQC hybrid' if ssh['pqc_kex_first'] else 'classical'})",
        f"  Weak algos:     {'none (stripped)' if ssh['weak_stripped'] else ', '.join(ssh['weak_algos_present']) or 'unknown'}",
        f"  Policies:       client={'yes' if ssh['client_policy_present'] else 'no'}, server={'yes' if ssh['server_policy_present'] else 'no'}",
        "",
        "[3] Disk Encryption (LUKS2)",
        f"  LUKS2 active:   {'yes' if disk['luks2_active'] else 'no'} ({len(disk['mappings'])} mapping(s), pq_ready={'yes' if disk.get('pq_ready') else 'no'})",
        *[
            f"    - {m['name']} ({m['luks_version']}): cipher={m.get('cipher') or 'unknown'}, "
            f"keysize={m.get('keysize_bits') or 'unknown'} bits, "
            f"pbkdf={m.get('pbkdf') or 'unknown'}, "
            f"pq_bits={m.get('pq_symmetric_bits') or 'unknown'}, "
            f"pq_ready={'yes' if m.get('pq_ready') else 'no'}"
            for m in disk["mappings"]
        ],
        f"  Note:           {disk['note']}",
        "",
        "[4] Kernel Hardening",
        f"  Kernel:         {kernel['release']} (mode: {kernel['mode']})",
        f"  LSMs:           lockdown={kernel['lockdown']}, landlock={'yes' if kernel['landlock'] else 'no'}, apparmor={'yes' if kernel['apparmor'] else 'no'}",
        f"  Boot flags:     {kernel['boot_params_active_count']}/{kernel['boot_params_expected_count']} active (GRUB drop-in: {'yes' if kernel['grub_policy_present'] else 'no'})",
        f"  Modprobe deny:  {'yes' if kernel['modprobe_blacklist_present'] else 'no'} ({kernel['modprobe_blacklist_count']} modules)",
        "  Live sysctls:",
    ]
    for k, info in kernel["sysctls"].items():
        if info["live"] is not None:
            status = "PASS" if info["ok"] else f"WARN (live={info['live']}, want={info['expected']})"
        else:
            status = f"N/A ({info['state']}; config={'set' if info['configured'] else 'missing'})"
        lines.append(f"    - {k}: {status}")
    lines.extend([
        "",
        "[5] VPN / Mesh",
        f"  PQC Status:     {vpn['pqc_status']} (pq_ready={'yes' if vpn.get('pq_ready') else 'no'})",
        f"  Tailscale:      {'installed' if vpn['tailscale_installed'] else 'not installed'}",
        f"  WireGuard:      {'installed' if vpn['wireguard_installed'] else 'not installed'} (active ifaces: {', '.join(vpn['wireguard_active_ifaces']) or 'none'}; PSK ifaces: {', '.join(vpn.get('wireguard_psk_ifaces') or []) or 'none'})",
        f"  Rosenpass:      {'active' if vpn.get('rosenpass_active') else ('installed (inactive)' if vpn.get('rosenpass_installed') else 'not installed')}",
        f"  PQC note:       {vpn['recommendation']}",
    ])
    return "\n".join(lines)


# ---- CLI Entrypoint ----

def build_parser(prog: str = "obuntu-crypto") -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(
        prog=prog,
        description="Obuntu native Post-Quantum Cryptography (ML-KEM / ML-DSA / SLH-DSA) & Kernel 7.0 audit CLI",
    )
    sub = p.add_subparsers(dest="cmd", required=True)

    kg = sub.add_parser("keygen", help="Generate a post-quantum keypair (ML-KEM, ML-DSA, or SLH-DSA)")
    kg.add_argument(
        "--alg",
        default="ML-KEM-768",
        choices=SUPPORTED_ALGORITHMS,
        help="Post-quantum algorithm (default: ML-KEM-768)",
    )
    kg.add_argument("--out", required=True, help="Output prefix (creates <prefix>.key [0600] and <prefix>.pub [0644])")

    enc = sub.add_parser("encrypt", help="Encrypt a file with ML-KEM + HKDF-SHA3-256 + AES-256-GCM (.obpq)")
    enc.add_argument("--pub", required=True, help="Recipient ML-KEM public key (.pub)")
    enc.add_argument("infile", help="Plaintext input file")
    enc.add_argument("-o", "--out", default=None, help="Output .obpq file (default: <infile>.obpq)")

    dec = sub.add_parser("decrypt", help="Decrypt and verify a .obpq file (fail-closed on any tamper)")
    dec.add_argument("--key", required=True, help="Recipient ML-KEM private key (.key)")
    dec.add_argument("infile", help="Encrypted .obpq input file")
    dec.add_argument("-o", "--out", default=None, help="Output plaintext file (mode 0600)")

    sg = sub.add_parser("sign", help="Sign a file with ML-DSA or SLH-DSA")
    sg.add_argument("--key", required=True, help="Signing private key (.key)")
    sg.add_argument("infile", help="File to sign")
    sg.add_argument("-o", "--out", default=None, help="Output signature file (default: <infile>.sig)")

    vf = sub.add_parser("verify", help="Verify an ML-DSA or SLH-DSA file signature")
    vf.add_argument("--pub", required=True, help="Signer public key (.pub)")
    vf.add_argument("infile", help="Signed file")
    vf.add_argument("--sig", required=True, help="Signature file (.sig)")

    au = sub.add_parser("audit", help="Run live PQC & Kernel 7.0 hardening readiness audit")
    au.add_argument("--json", action="store_true", help="Emit JSON output")

    ap = sub.add_parser("apply-policy", help="Validate and wire /etc/ssl/obuntu-pqc.cnf cleanly (root)")
    ap.add_argument("--policy", default=str(DEFAULT_OPENSSL_POLICY), help="Path to obuntu-pqc.cnf")
    ap.add_argument("--json", action="store_true", help="Emit JSON output")

    pm = sub.add_parser("pqc-mode", help="Set PQC policy mode (balanced or strict) (root)")
    pm.add_argument("mode", choices=("balanced", "strict"))
    pm.add_argument("--json", action="store_true", help="Emit JSON output")

    km = sub.add_parser("kernel-mode", help="Set Kernel 7.0 hardening mode (balanced or strict) (root)")
    km.add_argument("mode", choices=("balanced", "strict"))
    km.add_argument("--json", action="store_true", help="Emit JSON output")

    wgp = sub.add_parser(
        "wg-psk",
        help="Generate a 256-bit post-quantum WireGuard PresharedKey or Rosenpass TOML template",
    )
    wgp.add_argument("-o", "--out", default=None, help="Write PSK or template to file (mode 0600)")
    wgp.add_argument(
        "--peer-config",
        default=None,
        metavar="PEER_PUB",
        help="WireGuard peer public key (44-char base64 or file) to render a [Peer] snippet or populate Rosenpass peer",
    )
    wgp.add_argument(
        "--rotator-template",
        action="store_true",
        help="Output a ready-to-use Rosenpass TOML config & systemd unit template for continuous PQ PSK rotation",
    )
    wgp.add_argument("--json", action="store_true", help="Emit JSON metadata output (redacts PSK when --out is used)")

    wge = sub.add_parser(
        "wg-exchange",
        help="Exchange a 256-bit WireGuard PresharedKey between Obuntu peers using ML-KEM-768 (.obpq)",
    )
    wge_sub = wge.add_subparsers(dest="wg_exchange_cmd", required=True)

    wge_wrap = wge_sub.add_parser(
        "wrap",
        help="Generate (or load) a 256-bit WireGuard PSK and wrap it in an ML-KEM .obpq envelope for a peer",
    )
    wge_wrap.add_argument("--pub", required=True, help="Recipient peer ML-KEM public key (.pub)")
    wge_wrap.add_argument("-o", "--out", required=True, help="Output .obpq envelope path (mode 0644)")
    wge_wrap.add_argument("--psk-out", default=None, help="Save local copy of the WireGuard PSK (mode 0600)")
    wge_wrap.add_argument("--psk-in", default=None, help="Wrap an existing 32-byte base64 WireGuard PSK file instead of generating one")
    wge_wrap.add_argument("--json", action="store_true", help="Emit JSON output (never includes raw PSK)")

    wge_unwrap = wge_sub.add_parser(
        "unwrap",
        help="Unwrap an ML-KEM .obpq WireGuard PSK envelope directly into a 0600 key file (fail-closed)",
    )
    wge_unwrap.add_argument("--key", required=True, help="Local ML-KEM private key (.key)")
    wge_unwrap.add_argument("--in", dest="in_opt", default=None, help="Input .obpq envelope file")
    wge_unwrap.add_argument("infile", nargs="?", default=None, help="Input .obpq envelope file (positional)")
    wge_unwrap.add_argument("-o", "--out", required=True, help="Output WireGuard PSK file (mode 0600)")
    wge_unwrap.add_argument("--json", action="store_true", help="Emit JSON output (never includes raw PSK)")

    return p


def main(argv: list[str] | None = None, prog: str = "obuntu-crypto") -> int:
    parser = build_parser(prog=prog)
    args = parser.parse_args(argv)
    try:
        if args.cmd == "keygen":
            res = keygen(args.alg, args.out)
            print(f"Generated {res['alg']} keypair:\n  private: {res['private_key']} (0600)\n  public:  {res['public_key']} (0644)")
            return 0
        if args.cmd == "encrypt":
            res = encrypt_file(args.pub, args.infile, args.out)
            print(f"Encrypted ({res['alg']} + {res['cipher']}): {res['output']} ({res['envelope_bytes']} bytes)")
            return 0
        if args.cmd == "decrypt":
            res = decrypt_file(args.key, args.infile, args.out)
            print(f"Decrypted & verified ({res['alg']}): {res['output']} ({res['plaintext_bytes']} bytes, mode 0600)")
            return 0
        if args.cmd == "sign":
            res = sign_file(args.key, args.infile, args.out)
            print(f"Signed ({res['alg']}): {res['signature']} ({res['signature_bytes']} bytes)")
            return 0
        if args.cmd == "verify":
            res = verify_file(args.pub, args.infile, args.sig)
            if res["ok"]:
                print(f"VERIFIED ({res['alg']}): {res['input']}")
                return 0
            print(f"VERIFICATION FAILED ({res['alg']}): {res['detail'] or 'invalid signature'}", file=sys.stderr)
            return 1
        if args.cmd == "audit":
            rep = audit()
            if args.json:
                print(json.dumps(rep, indent=2))
            else:
                print(format_audit_report(rep))
            return 0
        if args.cmd == "apply-policy":
            res = apply_openssl_policy(pathlib.Path(args.policy))
            if args.json:
                print(json.dumps(res, indent=2))
            else:
                state = "applied" if res["changed"] else "already active"
                print(f"OpenSSL PQC policy {state} via {res['method']} ({res['path']}).")
            return 0
        if args.cmd == "pqc-mode":
            res = set_pqc_mode(args.mode)
            if args.json:
                print(json.dumps(res, indent=2))
            else:
                print(f"Obuntu PQC mode set to '{res['mode']}'.")
            return 0
        if args.cmd == "kernel-mode":
            res = set_kernel_mode(args.mode)
            if args.json:
                print(json.dumps(res, indent=2))
            else:
                print(f"Obuntu Kernel 7.0 hardening mode set to '{res['mode']}'. Reboot to apply boot-time flags.")
            return 0
        if args.cmd == "wg-psk":
            res = wg_psk_generate(
                out_path=args.out,
                peer_config=args.peer_config,
                rotator_template=args.rotator_template,
            )
            if args.rotator_template:
                if args.json:
                    print(json.dumps(res, indent=2))
                elif res["output"]:
                    print(f"Rosenpass post-quantum WireGuard rotator template written to {res['output']} (mode 0600)")
                else:
                    print(res["template"], end="")
                return 0
            if args.json:
                out_doc = {k: v for k, v in res.items() if k != "psk"}
                if not res["output"]:
                    out_doc["psk"] = res["psk"]
                print(json.dumps(out_doc, indent=2))
            elif res["output"]:
                print(
                    f"Generated 256-bit WireGuard PSK (128-bit PQ symmetric, fp={res['psk_fingerprint']}): "
                    f"{res['output']} (mode 0600)"
                )
                if res["peer_config"]:
                    print()
                    print(res["peer_config"], end="")
            elif res["peer_config"]:
                print(res["peer_config"], end="")
            else:
                print(res["psk"])
            return 0
        if args.cmd == "wg-exchange":
            if args.wg_exchange_cmd == "wrap":
                res = wg_exchange_wrap(
                    args.pub,
                    args.out,
                    psk_out=args.psk_out,
                    psk_in=args.psk_in,
                )
                safe_res = {k: v for k, v in res.items() if k != "psk"}
                if args.json:
                    print(json.dumps(safe_res, indent=2))
                else:
                    msg = (
                        f"Wrapped 256-bit WireGuard PSK ({res['alg']} + {res['cipher']}, "
                        f"fp={res['psk_fingerprint']}): {res['envelope']} ({res['envelope_bytes']} bytes)"
                    )
                    if res["psk_out"]:
                        msg += f"\nLocal PSK saved: {res['psk_out']} (mode 0600)"
                    print(msg)
                return 0
            if args.wg_exchange_cmd == "unwrap":
                in_file = args.in_opt or args.infile
                if not in_file:
                    raise CryptoError("Missing input .obpq envelope path (pass --in FILE or positional FILE)")
                res = wg_exchange_unwrap(args.key, in_file, args.out)
                if args.json:
                    print(json.dumps(res, indent=2))
                else:
                    print(
                        f"Unwrapped & verified 256-bit WireGuard PSK ({res['alg']}, "
                        f"fp={res['psk_fingerprint']}): {res['output']} (mode 0600)"
                    )
                return 0
    except CryptoError as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1
    except PermissionError as exc:
        print(f"error: permission denied: {exc}", file=sys.stderr)
        return 1
    return 1


if __name__ == "__main__":
    raise SystemExit(main())
