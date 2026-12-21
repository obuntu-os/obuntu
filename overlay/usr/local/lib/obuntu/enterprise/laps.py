"""Obuntu LAPS: rotate a local admin password and escrow it (Experimental).

Layout (all paths can be moved under a test root with OBUNTU_LAPS_ROOT):

  /etc/obuntu/enterprise/laps.json   config (no secrets), mode 0600
  /var/lib/obuntu/laps/state.json    METADATA ONLY (account, times, backend, rotation_id, last_status), mode 0600
  /var/lib/obuntu/laps/vault.json    the `vault` backend's store (root-only, 0600)
  /etc/obuntu/enterprise/laps.token  bearer token for the `directory` backend (root-only, 0600)

Rotation order (so a failed escrow never locks anyone out):
  1. generate a password
  2. store it in the backend FIRST; if that fails the local password is not touched
  3. set the Linux password with `chpasswd`, line fed on stdin only (never argv)
  4. write the metadata to state.json (never the password)

The password only ever exists in memory, on a pipe, and in the backend.
"""
from __future__ import annotations

import base64
import datetime as dt
import json
import os
import pathlib
import pwd
import re
import secrets
import socket
import ssl
import string
import subprocess
import urllib.error
import urllib.parse
import urllib.request
import uuid

from enterprise import policy as op

BACKENDS = ("ldap", "directory", "vault")
ACCOUNT_RE = re.compile(r"^[a-z_][a-z0-9_-]{0,31}$")
SYMBOLS = "!@#%^*-_=+."                 # no ':' (chpasswd), no quotes, no shell/LDIF-significant characters
MIN_LEN, MAX_LEN, DEFAULT_LEN = 16, 64, 20
DEFAULTS = {"enabled": False, "account": "", "rotate_days": 30, "password_length": DEFAULT_LEN, "backend": "vault",
            "ldap_uri": "", "computer_dn": "", "use_starttls": False, "directory_url": "", "vault_path": "",
            "allow_root": False, "legacy_attrs": False}
FILETIME_EPOCH = dt.datetime(1601, 1, 1, tzinfo=dt.timezone.utc)
ATTR_NEW, ATTR_NEW_EXP = "msLAPS-Password", "msLAPS-PasswordExpirationTime"
ATTR_OLD, ATTR_OLD_EXP = "ms-Mcs-AdmPwd", "ms-Mcs-AdmPwdExpirationTime"


class LapsError(Exception):
    """Something LAPS refuses or cannot do. Messages never contain a password."""


# --------------------------------------------------------------------------- paths


class Paths:
    def __init__(self, root: str | os.PathLike | None = None):
        self.root = pathlib.Path(root or os.environ.get("OBUNTU_LAPS_ROOT") or "/")

    def p(self, path: str) -> pathlib.Path:
        return self.root / str(path).lstrip("/")

    @property
    def config(self): return self.p("/etc/obuntu/enterprise/laps.json")
    @property
    def token(self): return self.p("/etc/obuntu/enterprise/laps.token")
    @property
    def var(self): return self.p("/var/lib/obuntu/laps")
    @property
    def state(self): return self.var / "state.json"
    @property
    def vault_default(self): return self.var / "vault.json"


# --------------------------------------------------------------------------- password + time


def generate_password(length: int = DEFAULT_LEN) -> str:
    """Random password with at least one upper, lower, digit and symbol. Length is clamped to 16..64."""
    try:
        n = int(length)
    except (TypeError, ValueError):
        n = DEFAULT_LEN
    n = max(MIN_LEN, min(MAX_LEN, n))
    classes = (string.ascii_uppercase, string.ascii_lowercase, string.digits, SYMBOLS)
    chars = [secrets.choice(c) for c in classes]
    pool = "".join(classes)
    chars += [secrets.choice(pool) for _ in range(n - len(chars))]
    secrets.SystemRandom().shuffle(chars)
    return "".join(chars)


def to_windows_filetime(when: dt.datetime) -> int:
    """100-ns ticks since 1601-01-01 UTC (AD `ms-Mcs-AdmPwdExpirationTime`, `msLAPS-PasswordExpirationTime`)."""
    if when.tzinfo is None:
        raise LapsError("time must include a time zone")
    d = when.astimezone(dt.timezone.utc) - FILETIME_EPOCH
    return (d.days * 86400 + d.seconds) * 10_000_000 + d.microseconds * 10


def from_windows_filetime(ft: int | str) -> dt.datetime:
    try:
        n = int(ft)
    except (TypeError, ValueError):
        raise LapsError("not a FILETIME") from None
    if n < 0:
        raise LapsError("not a FILETIME")
    return FILETIME_EPOCH + dt.timedelta(microseconds=n // 10)


def windows_laps_payload(account: str, password: str, rotated_at: dt.datetime) -> str:
    """The `msLAPS-Password` JSON value: {"n": account, "t": hex FILETIME of the change, "p": password}."""
    return json.dumps({"n": account, "t": format(to_windows_filetime(rotated_at), "x"), "p": password},
                      separators=(",", ":"))


def iso(when: dt.datetime) -> str:
    return when.astimezone(dt.timezone.utc).replace(microsecond=0).isoformat()


def parse_iso(s) -> dt.datetime | None:
    try:
        d = dt.datetime.fromisoformat(str(s).replace("Z", "+00:00"))
    except ValueError:
        return None
    return d if d.tzinfo else None


# --------------------------------------------------------------------------- config + state


def validate_config(cfg: dict, strict: bool | None = None) -> list[str]:
    """Problems with a config (or the policy [laps] table). `strict` (default: when enabled) also requires
    the fields the chosen backend needs."""
    errs = []
    if strict is None:
        strict = bool(cfg.get("enabled"))
    acct = cfg.get("account")
    if acct not in (None, "") and not (isinstance(acct, str) and ACCOUNT_RE.match(acct)):
        errs.append("laps.account must be a lower-case Linux user name (a-z, 0-9, _ -)")
    if cfg.get("account") == "root" and not cfg.get("allow_root"):
        errs.append("laps.account root is refused unless allow_root is set locally")
    for key, lo, hi in (("rotate_days", 1, 365), ("password_length", MIN_LEN, MAX_LEN)):
        v = cfg.get(key)
        if v is not None and (isinstance(v, bool) or not isinstance(v, int) or not lo <= v <= hi):
            errs.append(f"laps.{key} must be a whole number from {lo} to {hi}")
    be = cfg.get("backend")
    if be is not None and be not in BACKENDS:
        errs.append(f"laps.backend must be one of {', '.join(BACKENDS)}")
    uri = cfg.get("ldap_uri")
    if uri and not (isinstance(uri, str) and re.match(r"^ldaps?://[^\s/]+/?$", uri)):
        errs.append("laps.ldap_uri must look like ldaps://dc1.example.com")
    url = cfg.get("directory_url")
    if url and not (isinstance(url, str) and url.startswith("https://") and " " not in url):
        errs.append("laps.directory_url must be an https:// URL")
    dn = cfg.get("computer_dn")
    if dn and not (isinstance(dn, str) and "\n" not in dn and len(dn) <= 1024):
        errs.append("laps.computer_dn must be a single-line distinguished name")
    if strict:
        if not acct:
            errs.append("laps.account is required")
        if be == "ldap" and not (uri and dn):
            errs.append("laps.backend ldap needs ldap_uri and computer_dn")
        elif be == "ldap" and uri.lower().startswith("ldap://") and not cfg.get("use_starttls"):
            errs.append("laps.ldap_uri must be ldaps:// (or set use_starttls): cleartext LDAP is refused")
        if be == "directory" and not url:
            errs.append("laps.backend directory needs directory_url")
    return errs


def load_config(paths: Paths) -> dict:
    cfg = dict(DEFAULTS)
    cfg.update({k: v for k, v in (op.read_json(paths.config, {}) or {}).items() if k in DEFAULTS or k in ("managed", "org", "serial", "schema")})
    return cfg


def save_config(paths: Paths, cfg: dict):
    errs = validate_config(cfg)
    if errs:
        raise LapsError("; ".join(errs))
    _private_dir(paths.config.parent, 0o755)
    op.atomic_write(paths.config, op.dumps(cfg), 0o600)


def _private_dir(path: pathlib.Path, mode: int = 0o700):
    path.mkdir(parents=True, exist_ok=True)
    if mode == 0o700:
        os.chmod(path, mode)


def load_state(paths: Paths) -> dict:
    return op.read_json(paths.state, {}) or {}


STATE_KEYS = ("account", "rotated_at", "expires_at", "backend", "rotation_id", "last_status")


def save_state(paths: Paths, state: dict):
    """Metadata only. Anything else (a password included) is dropped, not stored."""
    _private_dir(paths.var)
    clean = {k: state[k] for k in STATE_KEYS if k in state and isinstance(state[k], str)}
    op.atomic_write(paths.state, op.dumps(clean), 0o600)


def hostname() -> str:
    return socket.gethostname().split(".")[0].lower()


def is_due(state: dict, cfg: dict, now: dt.datetime, force: bool = False) -> bool:
    if force:
        return True
    exp = parse_iso(state.get("expires_at"))
    if exp is None or state.get("account") != cfg.get("account"):
        return True
    return now >= exp


# --------------------------------------------------------------------------- backends
# A record: {account, password, rotated_at, expires_at, rotation_id} (ISO 8601 UTC strings).


class VaultBackend:
    """A root-only JSON file keyed by host name. For standalone, air-gapped and VM use."""
    name = "vault"

    def __init__(self, path: pathlib.Path):
        self.path = path

    def _load(self) -> dict:
        try:
            st = self.path.stat()
        except FileNotFoundError:
            return {"schema": 1, "hosts": {}}
        if st.st_mode & 0o077:
            raise LapsError(f"{self.path} must not be readable by group or others (chmod 600)")
        try:
            data = json.loads(self.path.read_text())
        except (OSError, ValueError):
            raise LapsError(f"{self.path} is not valid JSON") from None
        if not isinstance(data, dict) or not isinstance(data.get("hosts"), dict):
            raise LapsError(f"{self.path} is not a LAPS vault")
        return data

    def store(self, host: str, record: dict):
        data = self._load()
        data["hosts"][host] = {k: record[k] for k in ("account", "password", "rotated_at", "expires_at", "rotation_id")}
        _private_dir(self.path.parent)
        op.atomic_write(self.path, op.dumps(data), 0o600)

    def fetch(self, host: str) -> dict | None:
        rec = self._load()["hosts"].get(host)
        return dict(rec) if isinstance(rec, dict) else None


def _default_http(method: str, url: str, headers: dict, body: bytes | None, timeout: int = 30):
    req = urllib.request.Request(url, data=body, method=method, headers=headers)
    try:
        with urllib.request.urlopen(req, timeout=timeout, context=ssl.create_default_context()) as r:
            return r.status, r.read(1 << 20)
    except urllib.error.HTTPError as e:
        return e.code, e.read(1 << 16)
    except (urllib.error.URLError, OSError) as e:
        raise LapsError(f"cannot reach the directory: {e.__class__.__name__}") from None


class DirectoryBackend:
    """Obuntu Directory / Obuntu Cloud over HTTPS (certificate verified), bearer token from a 0600 file."""
    name = "directory"

    def __init__(self, url: str, token_file: pathlib.Path, http=None):
        if not url.startswith("https://"):
            raise LapsError("directory_url must be https://")
        self.url, self.token_file, self.http = url.rstrip("/"), token_file, http or _default_http

    def _token(self) -> str:
        try:
            st = self.token_file.stat()
            if st.st_mode & 0o077:
                raise LapsError(f"{self.token_file} must be mode 0600")
            tok = self.token_file.read_text().strip()
        except OSError:
            raise LapsError(f"no host token at {self.token_file}") from None
        if not tok or any(c.isspace() for c in tok):
            raise LapsError("the host token file is empty or malformed")
        return tok

    def _call(self, method, host, body=None):
        url = f"{self.url}/api/v1/laps/{urllib.parse.quote(host, safe='')}"
        headers = {"Authorization": f"Bearer {self._token()}", "Accept": "application/json"}
        if body is not None:
            headers["Content-Type"] = "application/json"
            body = json.dumps(body).encode()
        return self.http(method, url, headers, body)

    def store(self, host: str, record: dict):
        status, _ = self._call("PUT", host, record)
        if status not in (200, 201, 204):
            raise LapsError(f"the directory refused the password (HTTP {status})")

    def fetch(self, host: str) -> dict | None:
        status, data = self._call("GET", host)
        if status == 404:
            return None
        if status != 200:
            raise LapsError(f"the directory refused the request (HTTP {status})")
        try:
            rec = json.loads(data)
        except ValueError:
            raise LapsError("the directory sent something that is not JSON") from None
        return rec if isinstance(rec, dict) else None


def ldif_value(attr: str, value: str) -> str:
    """Always base64 (`attr:: ...`): no value can ever add a line or an attribute to the LDIF."""
    return f"{attr}:: {base64.b64encode(value.encode()).decode()}"


def build_ldif(dn: str, record: dict, legacy: bool = False) -> str:
    rotated = parse_iso(record["rotated_at"])
    expires = parse_iso(record["expires_at"])
    if not rotated or not expires:
        raise LapsError("record has no valid times")
    changes = [(ATTR_NEW, windows_laps_payload(record["account"], record["password"], rotated)),
               (ATTR_NEW_EXP, str(to_windows_filetime(expires)))]
    if legacy:
        changes += [(ATTR_OLD, record["password"]), (ATTR_OLD_EXP, str(to_windows_filetime(expires)))]
    lines = [ldif_value("dn", dn), "changetype: modify"]
    for attr, val in changes:
        lines += [f"replace: {attr}", ldif_value(attr, val), "-"]
    return "\n".join(lines) + "\n"


def parse_ldif(text: str) -> dict:
    out = {}
    for ln in text.splitlines():
        if ":" not in ln or ln.startswith("#"):
            continue
        k, _, v = ln.partition(":")
        if v.startswith(":"):
            try:
                out[k] = base64.b64decode(v[1:].strip()).decode()
            except ValueError:
                continue
        else:
            out[k] = v.strip()
    return out


def _default_run(argv: list[str], stdin: str | None = None) -> tuple[int, str]:
    try:
        r = subprocess.run(argv, input=stdin, capture_output=True, text=True, timeout=60,
                           env=dict(os.environ, LC_ALL="C"))
        return r.returncode, (r.stdout + r.stderr)
    except (OSError, subprocess.TimeoutExpired) as e:
        return 127, str(e)


class LdapBackend:
    """Windows LAPS attributes on the computer object via ldapmodify/ldapsearch (GSSAPI, the machine's Kerberos
    ticket). The LDIF goes in on stdin only. Cleartext ldap:// is refused unless StartTLS is on."""
    name = "ldap"

    def __init__(self, uri: str, dn: str, starttls: bool = False, legacy: bool = False, run=None,
                 allow_insecure_test: bool = False):
        if not uri.lower().startswith("ldaps://") and not starttls and not allow_insecure_test:
            raise LapsError("refusing cleartext LDAP: use an ldaps:// URI or set use_starttls")
        if not dn:
            raise LapsError("computer_dn is required for the ldap backend")
        self.uri, self.dn, self.legacy = uri, dn, legacy
        self.starttls = starttls and not uri.lower().startswith("ldaps://")
        self.run = run or _default_run

    def _argv(self, tool: str) -> list[str]:
        argv = [tool, "-Q", "-Y", "GSSAPI", "-H", self.uri]
        return argv + ["-ZZ"] if self.starttls else argv

    def store(self, host: str, record: dict):
        rc, out = self.run(self._argv("ldapmodify"), build_ldif(self.dn, record, self.legacy))
        if rc != 0:
            raise LapsError(f"ldapmodify failed ({rc}): {_scrub(out, record['password'])[-200:]}")

    def fetch(self, host: str) -> dict | None:
        argv = self._argv("ldapsearch") + ["-LLL", "-o", "ldif-wrap=no", "-b", self.dn, "-s", "base",
                                           ATTR_NEW, ATTR_NEW_EXP, ATTR_OLD, ATTR_OLD_EXP]
        rc, out = self.run(argv, None)
        if rc != 0:
            raise LapsError(f"ldapsearch failed ({rc})")
        a = parse_ldif(out)
        exp = a.get(ATTR_NEW_EXP) or a.get(ATTR_OLD_EXP)
        try:
            expires = iso(from_windows_filetime(exp)) if exp else ""
        except LapsError:
            expires = ""
        if a.get(ATTR_NEW):
            try:
                j = json.loads(a[ATTR_NEW])
                rotated = iso(from_windows_filetime(int(j["t"], 16)))
                return {"account": j["n"], "password": j["p"], "rotated_at": rotated, "expires_at": expires}
            except (ValueError, KeyError, TypeError, LapsError):
                raise LapsError(f"{ATTR_NEW} is not valid Windows LAPS JSON") from None
        if a.get(ATTR_OLD):
            return {"account": "", "password": a[ATTR_OLD], "rotated_at": "", "expires_at": expires}
        return None


def _scrub(text: str, secret: str) -> str:
    return text.replace(secret, "***")


def make_backend(paths: Paths, cfg: dict, http=None, run=None, allow_insecure_test: bool = False):
    be = cfg.get("backend")
    if be == "vault":
        vp = cfg.get("vault_path")
        return VaultBackend(paths.p(vp) if vp else paths.vault_default)
    if be == "directory":
        if not cfg.get("directory_url"):
            raise LapsError("directory_url is not set")
        return DirectoryBackend(cfg["directory_url"], paths.token, http)
    if be == "ldap":
        if not (cfg.get("ldap_uri") and cfg.get("computer_dn")):
            raise LapsError("ldap_uri and computer_dn are required")
        return LdapBackend(cfg["ldap_uri"], cfg["computer_dn"], bool(cfg.get("use_starttls")),
                           bool(cfg.get("legacy_attrs")), run, allow_insecure_test)
    raise LapsError(f"unknown backend {be!r}")


# --------------------------------------------------------------------------- rotation


def _chpasswd(paths: Paths):
    def run(account: str, password: str):
        if str(paths.root) != "/":
            raise LapsError("not changing real passwords from a test root")
        rc, out = _default_run(["chpasswd"], f"{account}:{password}\n")
        if rc != 0:
            raise LapsError(f"chpasswd failed ({rc}): {_scrub(out, password).strip()[-200:]}")
    return run


def _user_exists(account: str) -> bool:
    try:
        pwd.getpwnam(account)
        return True
    except KeyError:
        return False


def rotate(paths: Paths | None = None, *, force: bool = False, dry_run: bool = False, now: dt.datetime | None = None,
           backend=None, chpasswd_fn=None, host: str | None = None, user_exists_fn=None) -> dict:
    """Rotate the managed account's password. Returns a result with NO password in it."""
    paths = paths or Paths()
    now = now or op.now_utc()
    cfg = load_config(paths)
    errs = validate_config(cfg, strict=True)
    if errs:
        raise LapsError("; ".join(errs))
    if not cfg.get("enabled") and not force:
        return {"rotated": False, "reason": "LAPS is not enabled"}
    account = cfg["account"]
    if account == "root" and cfg.get("allow_root") is not True:
        raise LapsError("rotating root is refused unless allow_root is true in laps.json")
    if not ACCOUNT_RE.match(account):
        raise LapsError("invalid account name")
    state = load_state(paths)
    if not is_due(state, cfg, now, force):
        return {"rotated": False, "reason": "not due", "account": account, "expires_at": state.get("expires_at")}
    if not (user_exists_fn or _user_exists)(account):
        raise LapsError(f"account {account!r} does not exist on this computer")
    host = host or hostname()
    be = backend or make_backend(paths, cfg)
    rid = uuid.uuid4().hex
    result = {"rotated": True, "dry_run": dry_run, "account": account, "backend": be.name, "host": host,
              "rotation_id": rid, "rotated_at": iso(now), "expires_at": iso(now + dt.timedelta(days=cfg["rotate_days"]))}
    if dry_run:
        return result
    record = {"account": account, "password": generate_password(cfg["password_length"]),
              "rotated_at": result["rotated_at"], "expires_at": result["expires_at"], "rotation_id": rid}
    meta = {"account": account, "backend": be.name, "rotation_id": rid}
    try:
        prev = be.fetch(host)
    except LapsError:
        prev = None
    try:
        be.store(host, record)                         # (2) escrow first
    except LapsError as e:
        _fail(paths, state, meta, f"escrow failed: {e}")
        raise LapsError(f"escrow failed, local password NOT changed: {e}") from None
    try:
        (chpasswd_fn or _chpasswd(paths))(account, record["password"])   # (3) then the real account
    except Exception as e:
        restored = False
        if prev and prev.get("password") and prev.get("expires_at"):     # put the old escrow back: it is still the real one
            try:
                be.store(host, {"account": prev.get("account") or account, "password": prev["password"],
                                "rotated_at": prev.get("rotated_at") or iso(now),
                                "expires_at": prev["expires_at"], "rotation_id": prev.get("rotation_id", "")})
                restored = True
            except Exception:
                pass
        msg = _scrub(str(e), record["password"])
        _fail(paths, state, meta, f"chpasswd failed: {msg}")
        raise LapsError(f"setting the local password failed ({'previous escrow restored' if restored else 'escrow may be ahead of the account: rotate again'}): {msg}") from None
    save_state(paths, {**meta, "rotated_at": record["rotated_at"], "expires_at": record["expires_at"], "last_status": "ok"})
    return result


def _fail(paths: Paths, state: dict, meta: dict, status: str):
    try:
        save_state(paths, {**state, "last_status": status[:300]})
    except OSError:
        pass


def read_password(paths: Paths | None = None, host: str | None = None, backend=None) -> dict:
    """The escrowed password and expiry for `host` (default: this computer) from the configured backend."""
    paths = paths or Paths()
    cfg = load_config(paths)
    be = backend or make_backend(paths, cfg)
    host = host or hostname()
    rec = be.fetch(host)
    if not rec:
        raise LapsError(f"no password is stored for {host}")
    return {"host": host, "backend": be.name, "account": rec.get("account", ""), "password": rec.get("password", ""),
            "rotated_at": rec.get("rotated_at", ""), "expires_at": rec.get("expires_at", "")}


def status(paths: Paths | None = None, now: dt.datetime | None = None) -> dict:
    paths = paths or Paths()
    now = now or op.now_utc()
    cfg, st = load_config(paths), load_state(paths)
    return {"enabled": bool(cfg["enabled"]), "account": cfg["account"], "backend": cfg["backend"],
            "rotate_days": cfg["rotate_days"], "password_length": cfg["password_length"],
            "managed": bool(cfg.get("managed")), "rotated_at": st.get("rotated_at", ""),
            "expires_at": st.get("expires_at", ""), "rotation_id": st.get("rotation_id", ""),
            "last_status": st.get("last_status", "never rotated"),
            "due": bool(cfg["enabled"] and cfg["account"] and is_due(st, cfg, now))}
