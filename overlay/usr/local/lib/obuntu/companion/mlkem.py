"""ML-KEM-768 (FIPS 203) through the system's OpenSSL 3.5 (libcrypto), for the phone companion's post-quantum hybrid.

python3-cryptography on Ubuntu 26.04 has no ML-KEM yet, OpenSSL 3.5 has it: this is a small ctypes binding to the
EVP_PKEY KEM calls. Keys are the standard FIPS 203 encodings (public 1184 bytes, private 2400 bytes, ciphertext
1088 bytes, shared secret 32 bytes), so Android (BouncyCastle) and iOS (CryptoKit MLKEM768) interoperate.

Nothing here writes a key anywhere: callers store the private key (0600) themselves.
"""
from __future__ import annotations

import ctypes
import ctypes.util

ALG = b"ML-KEM-768"
PUB_LEN, PRIV_LEN, CT_LEN, SS_LEN = 1184, 2400, 1088, 32


class Unavailable(RuntimeError):
    """This OpenSSL has no ML-KEM (older than 3.5)."""


_lib = None


def _crypto():
    global _lib
    if _lib is not None:
        return _lib
    try:
        try:
            L = ctypes.CDLL("libcrypto.so.3")           # by soname: no ldconfig subprocess (confined services)
        except OSError:
            L = ctypes.CDLL(ctypes.util.find_library("crypto") or "libcrypto.so.3")
        vp, sz = ctypes.c_void_p, ctypes.c_size_t
        for fn, res, args in (
            ("EVP_PKEY_CTX_new_from_name", vp, [vp, ctypes.c_char_p, ctypes.c_char_p]),
            ("EVP_PKEY_CTX_new_from_pkey", vp, [vp, vp, ctypes.c_char_p]),
            ("EVP_PKEY_CTX_free", None, [vp]),
            ("EVP_PKEY_free", None, [vp]),
            ("EVP_PKEY_keygen_init", ctypes.c_int, [vp]),
            ("EVP_PKEY_generate", ctypes.c_int, [vp, ctypes.POINTER(vp)]),
            ("EVP_PKEY_get_raw_public_key", ctypes.c_int, [vp, ctypes.c_void_p, ctypes.POINTER(sz)]),
            ("EVP_PKEY_get_raw_private_key", ctypes.c_int, [vp, ctypes.c_void_p, ctypes.POINTER(sz)]),
            ("EVP_PKEY_new_raw_public_key_ex", vp, [vp, ctypes.c_char_p, ctypes.c_char_p, ctypes.c_char_p, sz]),
            ("EVP_PKEY_new_raw_private_key_ex", vp, [vp, ctypes.c_char_p, ctypes.c_char_p, ctypes.c_char_p, sz]),
            ("EVP_PKEY_encapsulate_init", ctypes.c_int, [vp, vp]),
            ("EVP_PKEY_decapsulate_init", ctypes.c_int, [vp, vp]),
            ("EVP_PKEY_encapsulate", ctypes.c_int, [vp, ctypes.c_void_p, ctypes.POINTER(sz), ctypes.c_void_p, ctypes.POINTER(sz)]),
            ("EVP_PKEY_decapsulate", ctypes.c_int, [vp, ctypes.c_void_p, ctypes.POINTER(sz), ctypes.c_char_p, sz]),
            ("OPENSSL_cleanse", None, [ctypes.c_void_p, sz]),
        ):
            f = getattr(L, fn)
            f.restype, f.argtypes = res, args
    except (OSError, AttributeError) as e:
        raise Unavailable(f"libcrypto without ML-KEM: {e}") from None
    ctx = L.EVP_PKEY_CTX_new_from_name(None, ALG, None)
    if not ctx:
        raise Unavailable("OpenSSL has no ML-KEM-768 (needs 3.5 or newer)")
    L.EVP_PKEY_CTX_free(ctx)
    _lib = L
    return L


def available() -> bool:
    try:
        _crypto()
        return True
    except Unavailable:
        return False


def _raw(L, getter, pkey, want: int) -> bytes:
    n = ctypes.c_size_t(want)
    buf = ctypes.create_string_buffer(want)
    if getter(pkey, buf, ctypes.byref(n)) != 1 or n.value != want:
        raise ValueError("ML-KEM key export failed")
    out = buf.raw[:want]
    L.OPENSSL_cleanse(buf, want)
    return out


def generate() -> tuple[bytes, bytes]:
    """A new key pair: (private 2400 bytes, public 1184 bytes)."""
    L = _crypto()
    ctx = L.EVP_PKEY_CTX_new_from_name(None, ALG, None)
    pkey = ctypes.c_void_p()
    try:
        if L.EVP_PKEY_keygen_init(ctx) != 1 or L.EVP_PKEY_generate(ctx, ctypes.byref(pkey)) != 1:
            raise ValueError("ML-KEM key generation failed")
        return _raw(L, L.EVP_PKEY_get_raw_private_key, pkey, PRIV_LEN), _raw(L, L.EVP_PKEY_get_raw_public_key, pkey, PUB_LEN)
    finally:
        if pkey:
            L.EVP_PKEY_free(pkey)
        L.EVP_PKEY_CTX_free(ctx)


def public_from_private(priv: bytes) -> bytes:
    L = _crypto()
    pkey = L.EVP_PKEY_new_raw_private_key_ex(None, ALG, None, bytes(priv), len(priv))
    if not pkey:
        raise ValueError("not an ML-KEM-768 private key")
    try:
        return _raw(L, L.EVP_PKEY_get_raw_public_key, pkey, PUB_LEN)
    finally:
        L.EVP_PKEY_free(pkey)


def encapsulate(pub: bytes) -> tuple[bytes, bytes]:
    """(ciphertext 1088 bytes, shared secret 32 bytes) for this public key: what the phone does."""
    if len(pub) != PUB_LEN:
        raise ValueError("ML-KEM-768 public keys are 1184 bytes")
    L = _crypto()
    pkey = L.EVP_PKEY_new_raw_public_key_ex(None, ALG, None, bytes(pub), len(pub))
    if not pkey:
        raise ValueError("not an ML-KEM-768 public key")
    ctx = L.EVP_PKEY_CTX_new_from_pkey(None, pkey, None)
    try:
        wl, sl = ctypes.c_size_t(CT_LEN), ctypes.c_size_t(SS_LEN)
        w, s = ctypes.create_string_buffer(CT_LEN), ctypes.create_string_buffer(SS_LEN)
        if L.EVP_PKEY_encapsulate_init(ctx, None) != 1 or L.EVP_PKEY_encapsulate(ctx, w, ctypes.byref(wl), s, ctypes.byref(sl)) != 1:
            raise ValueError("ML-KEM encapsulation failed")
        out = (w.raw[:wl.value], s.raw[:sl.value])
        L.OPENSSL_cleanse(s, SS_LEN)
        return out
    finally:
        L.EVP_PKEY_CTX_free(ctx)
        L.EVP_PKEY_free(pkey)


def decapsulate(priv: bytes, ct: bytes) -> bytes:
    """The 32-byte shared secret. A wrong ciphertext gives a different (implicitly rejected) secret, never an error,
    as FIPS 203 requires: the AES-GCM tag that follows is what catches it."""
    if len(ct) != CT_LEN:
        raise ValueError("ML-KEM-768 ciphertexts are 1088 bytes")
    L = _crypto()
    pkey = L.EVP_PKEY_new_raw_private_key_ex(None, ALG, None, bytes(priv), len(priv))
    if not pkey:
        raise ValueError("not an ML-KEM-768 private key")
    ctx = L.EVP_PKEY_CTX_new_from_pkey(None, pkey, None)
    try:
        sl = ctypes.c_size_t(SS_LEN)
        s = ctypes.create_string_buffer(SS_LEN)
        if L.EVP_PKEY_decapsulate_init(ctx, None) != 1 or L.EVP_PKEY_decapsulate(ctx, s, ctypes.byref(sl), bytes(ct), len(ct)) != 1:
            raise ValueError("ML-KEM decapsulation failed")
        out = s.raw[:sl.value]
        L.OPENSSL_cleanse(s, SS_LEN)
        return out
    finally:
        L.EVP_PKEY_CTX_free(ctx)
        L.EVP_PKEY_free(pkey)
