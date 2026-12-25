"""obuntu-winapp core: the interim way to run Windows apps (see docs/WINDOWS-APPS.md).

Backends, in the order obuntu-winapp tries them for an app set to "auto":
  native  Obuntu's own Windows-compatible layer, when it is installed and says it supports the app
  wine    one Wine prefix per app, no Wine branding, no console, no menu entries of its own
  vm      a light Windows VM started on demand, shown as seamless per-app windows (RemoteApp)
Everything here is optional and removable: `obuntu-winapp remove-all` deletes every prefix, entry and the VM.

Pure functions (backend choice, policy, desktop entries, catalog checks, Wine/RDP command lines) take their inputs as
arguments so tests can run them without Wine, a VM or a display.
"""
from __future__ import annotations

import fnmatch
import hashlib
import json
import os
import pathlib
import re
import shlex
import shutil
import subprocess
import tempfile
import time
import urllib.parse
import urllib.request

ID_RE = re.compile(r"^[a-z0-9][a-z0-9-]{0,39}$")
SHA_RE = re.compile(r"^[0-9a-f]{64}$")
BACKENDS = ("auto", "native", "wine", "vm")
MAX_DOWNLOAD = 2 * 1024 ** 3


class WinappError(Exception):
    """An error with a message that is fit to show to a person."""


class HashMismatch(WinappError):
    pass


# --------------------------------------------------------------------------- paths

def sysroot() -> str:
    return os.environ.get("OBUNTU_WINAPP_ROOT", "")


def sysp(path: str) -> pathlib.Path:
    return pathlib.Path(sysroot() + path)


def _xdg(var: str, default: str) -> pathlib.Path:
    v = os.environ.get(var)
    return pathlib.Path(v) if v else pathlib.Path(os.environ.get("HOME") or str(pathlib.Path.home())) / default


def data_dir() -> pathlib.Path:
    return _xdg("XDG_DATA_HOME", ".local/share") / "obuntu" / "winapps"


def config_dir() -> pathlib.Path:
    return _xdg("XDG_CONFIG_HOME", ".config") / "obuntu" / "winapps"


def cache_dir() -> pathlib.Path:
    return _xdg("XDG_CACHE_HOME", ".cache") / "obuntu" / "winapps"


def state_dir() -> pathlib.Path:
    return _xdg("XDG_STATE_HOME", ".local/state") / "obuntu" / "winapps"


def applications_dir() -> pathlib.Path:
    return _xdg("XDG_DATA_HOME", ".local/share") / "applications"


def icons_dir() -> pathlib.Path:
    return _xdg("XDG_DATA_HOME", ".local/share") / "icons" / "hicolor"


def prefix_dir(app_id: str) -> pathlib.Path:
    return data_dir() / "prefixes" / app_id


def entry_name(app_id: str) -> str:
    return f"obuntu-winapp-{app_id}"


def atomic_write(path: pathlib.Path, text: str, mode: int = 0o644) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp = tempfile.mkstemp(dir=path.parent, prefix=".tmp-")
    try:
        with os.fdopen(fd, "w") as f:
            f.write(text)
        os.chmod(tmp, mode)
        os.replace(tmp, path)
    except BaseException:
        pathlib.Path(tmp).unlink(missing_ok=True)
        raise


def read_json(path: pathlib.Path, default):
    try:
        return json.loads(path.read_text())
    except (OSError, ValueError):
        return default


# --------------------------------------------------------------------------- user config and the app list

DEFAULT_CONFIG = {
    "default_backend": "auto",     # auto | wine | vm
    "display": "auto",             # auto = Wayland window when Wine can, else X11 | x11
    "vm": {"clipboard": False, "sound": True},
}


def load_config() -> dict:
    cfg = json.loads(json.dumps(DEFAULT_CONFIG))
    user = read_json(config_dir() / "config.json", {})
    if isinstance(user, dict):
        for k, v in user.items():
            if k == "vm" and isinstance(v, dict):
                cfg["vm"].update({a: b for a, b in v.items() if a in cfg["vm"] and isinstance(b, bool)})
            elif k in cfg and k != "vm":
                cfg[k] = v
    if cfg["default_backend"] not in ("auto", "wine", "vm"):
        cfg["default_backend"] = "auto"
    if cfg["display"] not in ("auto", "x11"):
        cfg["display"] = "auto"
    return cfg


def save_config(cfg: dict) -> None:
    atomic_write(config_dir() / "config.json", json.dumps(cfg, indent=2) + "\n")


def load_apps() -> dict:
    apps = read_json(data_dir() / "apps.json", {})
    return {k: v for k, v in apps.items() if ID_RE.match(k) and isinstance(v, dict)} if isinstance(apps, dict) else {}


def save_apps(apps: dict) -> None:
    atomic_write(data_dir() / "apps.json", json.dumps(apps, indent=2, sort_keys=True) + "\n")


# --------------------------------------------------------------------------- organisation policy

POLICY_DEFAULT = {"enabled": True, "allow_wine": True, "allow_vm": True, "allow_own_installers": True,
                  "allow_windows_store": True, "allowed_apps": [], "blocked_apps": [], "backends": {}}


def load_policy() -> dict:
    """Effective organisation policy for Windows apps, from the managed layer (world-readable, root-owned):
         /etc/obuntu/managed/windows-apps.json   {"org": "...", "windows_apps": {...}}  (its own file, no other file needed)
         /etc/obuntu/managed/policy.json         settings.windows_apps, once the policy schema carries that section
       [windows_apps]  enabled, allow_wine, allow_vm, allow_own_installers (bool), allowed_apps / blocked_apps (list of
       app ids or globs; allowed empty = any), backends (table: app id -> auto|wine|vm|native).
       Fails closed: a managed file that exists but cannot be read turns Windows apps off."""
    pol = json.loads(json.dumps(POLICY_DEFAULT))
    pol.update(managed=False, org="", error="")
    found = []
    for rel, getter in (("/etc/obuntu/managed/policy.json", lambda d: (d.get("settings") or {}).get("windows_apps")),
                        ("/etc/obuntu/managed/windows-apps.json", lambda d: d.get("windows_apps", d))):
        p = sysp(rel)
        if not p.exists():
            continue
        try:
            doc = json.loads(p.read_text())
            sec = getter(doc)
            org = doc.get("org", "") if isinstance(doc, dict) else ""
        except (OSError, ValueError, AttributeError):
            pol.update(enabled=False, managed=True, error="Obuntu could not read your organisation's Windows apps policy.")
            return pol
        if isinstance(sec, dict):
            found.append((sec, org))
    explicit_store = False
    for sec, org in found:
        pol["managed"] = True
        pol["org"] = pol["org"] or org if isinstance(org, str) else pol["org"]
        if isinstance(sec.get("allow_windows_store"), bool):
            explicit_store = True
        for k, kind in (("enabled", bool), ("allow_wine", bool), ("allow_vm", bool),
                        ("allow_own_installers", bool), ("allow_windows_store", bool)):
            if isinstance(sec.get(k), kind):
                pol[k] = sec[k]
        for k in ("allowed_apps", "blocked_apps"):
            if isinstance(sec.get(k), list) and all(isinstance(x, str) for x in sec[k]):
                pol[k] = list(sec[k])
        if isinstance(sec.get("backends"), dict):
            pol["backends"] = {str(a): b for a, b in sec["backends"].items() if b in BACKENDS}
    # Existing catalog-only policies (allow_own_installers=false) also gate the public winget store
    # unless the organisation explicitly set allow_windows_store in any merged policy file.
    if not pol["allow_own_installers"] and not explicit_store:
        pol["allow_windows_store"] = False
    return pol


def _match(app_id: str, patterns: list[str]) -> bool:
    return any(fnmatch.fnmatchcase(app_id, p) for p in patterns)


def _identity_candidates(app_id: str, aliases: tuple[str, ...] | list[str] = ()) -> list[str]:
    out = []
    for c in (app_id, *aliases):
        if isinstance(c, str) and c and c not in out:
            out.append(c)
    return out


def app_allowed(
    policy: dict,
    app_id: str,
    own_installer: bool = False,
    aliases: tuple[str, ...] | list[str] = (),
) -> tuple[bool, str]:
    """(allowed, reason shown to the person). Blocked beats allowed; checks both app_id and aliases (e.g. winget_id)."""
    org = f" by {policy['org']}" if policy.get("org") else " by your organisation"
    if not policy.get("enabled", True):
        return False, policy.get("error") or f"Windows apps are turned off{org}."
    candidates = _identity_candidates(app_id, aliases)
    for c in candidates:
        if _match(c, policy.get("blocked_apps", [])):
            return False, f"This Windows app is blocked{org}."
    if own_installer and not policy.get("allow_own_installers", True):
        return False, f"Installing your own Windows programs is turned off{org}. Pick one from the approved list."
    allowed = policy.get("allowed_apps", [])
    if allowed and not any(_match(c, allowed) for c in candidates):
        return False, f"This Windows app is not on the approved list{org}."
    return True, ""


def store_allowed(policy: dict, app_id: str = "", winget_id: str = "") -> tuple[bool, str]:
    """Check whether Obuntu's optional Windows Store (and an optional package ID) is allowed by policy."""
    org = f" by {policy['org']}" if policy.get("org") else " by your organisation"
    if not policy.get("enabled", True):
        return False, policy.get("error") or f"Windows apps are turned off{org}."
    if not policy.get("allow_windows_store", True):
        return False, f"The optional Windows app store is turned off{org}."
    if app_id or winget_id:
        return app_allowed(policy, app_id or winget_id, aliases=(winget_id,) if app_id and winget_id else ())
    return True, ""


# --------------------------------------------------------------------------- catalog

def _catalog_files() -> list[pathlib.Path]:
    files = [sysp("/usr/share/obuntu/winapp/catalog.json")]
    here = pathlib.Path(__file__).resolve().parents[4] / "share" / "obuntu" / "winapp" / "catalog.json"
    if not files[0].exists() and here.exists():
        files = [here]
    d = sysp("/etc/obuntu/winapps/catalog.d")
    if d.is_dir():
        files += sorted(d.glob("*.json"))
    return files


def validate_catalog_entry(e) -> list[str]:
    errs = []
    if not isinstance(e, dict):
        return ["entry is not a table"]
    if not (isinstance(e.get("id"), str) and ID_RE.match(e["id"])):
        errs.append("id must be lower-case letters, digits and dashes")
    if not (isinstance(e.get("name"), str) and e["name"].strip()):
        errs.append("name is missing")
    u = e.get("url")
    if not (isinstance(u, str) and urllib.parse.urlparse(u).scheme == "https" and urllib.parse.urlparse(u).netloc):
        errs.append("url must be an https:// address")
    if not (isinstance(e.get("sha256"), str) and SHA_RE.match(e["sha256"])):
        errs.append("sha256 must be 64 lower-case hex digits (every download is pinned)")
    if e.get("kind") not in ("installer", "portable", "msi"):
        errs.append("kind must be installer, msi or portable")
    if not (isinstance(e.get("exe"), str) and re.match(r"^[A-Za-z]:\\", e["exe"])):
        if not (e.get("winget_id") and e.get("kind") in ("installer", "msi") and e.get("exe", "") == ""):
            errs.append("exe must be a Windows path such as C:\\Program Files\\App\\app.exe")
    if e.get("prefer", "wine") not in ("wine", "vm"):
        errs.append("prefer must be wine or vm")
    return errs


def load_catalog() -> dict[str, dict]:
    out: dict[str, dict] = {}
    for f in _catalog_files():
        doc = read_json(f, {})
        for e in doc.get("apps", []) if isinstance(doc, dict) else []:
            if not validate_catalog_entry(e):
                out[e["id"]] = e        # later files (the organisation's) win
    return out


def sha256_file(path: pathlib.Path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def fetch_verified(entry: dict, progress=None, opener=urllib.request.urlopen) -> pathlib.Path:
    """Download an official installer into the cache and refuse it unless its SHA-256 is the pinned one."""
    errs = validate_catalog_entry(entry)
    if errs:
        raise WinappError("Catalog entry is not valid: " + "; ".join(errs))
    name = pathlib.PurePosixPath(urllib.parse.urlparse(entry["url"]).path).name or entry["id"] + ".exe"
    dest = cache_dir() / "dl" / entry["sha256"][:16] / re.sub(r"[^A-Za-z0-9._+-]", "_", name)
    if dest.exists() and sha256_file(dest) == entry["sha256"]:
        return dest
    dest.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    part = dest.with_suffix(dest.suffix + ".part")
    h = hashlib.sha256()
    total = 0
    try:
        with opener(urllib.request.Request(entry["url"], headers={"User-Agent": "obuntu-winapp"}), timeout=60) as r, \
                open(part, "wb") as f:
            size = int(r.headers.get("Content-Length") or 0)
            while True:
                chunk = r.read(1 << 18)
                if not chunk:
                    break
                total += len(chunk)
                if total > MAX_DOWNLOAD:
                    raise WinappError("The download is far bigger than expected, so it was stopped.")
                h.update(chunk)
                f.write(chunk)
                if progress:
                    progress(total, size)
    except WinappError:
        part.unlink(missing_ok=True)
        raise
    except Exception as e:
        part.unlink(missing_ok=True)
        raise WinappError(f"Could not download {entry['name']}: {e}") from e
    if h.hexdigest() != entry["sha256"]:
        part.unlink(missing_ok=True)
        raise HashMismatch(f"{entry['name']} did not match its pinned SHA-256, so it was thrown away and nothing was installed.")
    os.replace(part, dest)
    return dest


# --------------------------------------------------------------------------- backend choice

def choose_backend(app: dict, cfg: dict, policy: dict, avail: dict, native_supports: bool = False) -> tuple[str, str]:
    """Pick the backend for one app: (backend, why). avail = {"native": bool, "wine": bool, "vm": bool} (installed and
    set up). Order for "auto": native layer (when present and it supports the app) -> Wine -> VM (an app can prefer the
    VM). An explicit per-app or default choice is respected, but organisation policy wins over everything. Raises
    WinappError with a plain explanation when nothing can run the app."""
    ok, why = app_allowed(policy, app.get("id", ""), aliases=(app.get("winget_id", ""),))
    if not ok:
        raise WinappError(why)
    forced = policy.get("backends", {}).get(app.get("id", "")) or policy.get("backends", {}).get(app.get("winget_id", ""))
    pref = forced or app.get("backend") or cfg.get("default_backend", "auto")
    allowed = {"native": True, "wine": policy.get("allow_wine", True), "vm": policy.get("allow_vm", True)}
    if pref == "auto":
        order = (["native"] if native_supports else []) + (["vm", "wine"] if app.get("prefer") == "vm" else ["wine", "vm"])
    else:
        order = [pref]
    reasons = []
    for b in order:
        if not allowed.get(b):
            reasons.append(f"{b} is turned off by your organisation")
        elif not avail.get(b):
            reasons.append({"wine": "Wine is not set up yet", "vm": "the Windows VM is not set up yet",
                            "native": "the native layer is not installed"}[b])
        else:
            return b, ("your choice" if pref != "auto" and not forced else "organisation policy" if forced else
                       "Obuntu's native layer" if b == "native" else "automatic")
    raise WinappError("This Windows app can't run yet: " + "; ".join(reasons) + ".")


def native_supports(target: str) -> bool:
    """The native layer's contract: an executable `obuntu-winnative` that answers `supports <app-id|path>` with exit 0."""
    exe = shutil.which("obuntu-winnative")
    if not exe:
        return False
    try:
        return subprocess.run([exe, "supports", target], capture_output=True, timeout=10).returncode == 0
    except (OSError, subprocess.SubprocessError):
        return False


def wine_bin() -> str | None:
    return shutil.which("wine") or shutil.which("wine64")


# --------------------------------------------------------------------------- Windows <-> Unix paths and Wine

def win_to_unix(prefix: pathlib.Path, wpath: str) -> pathlib.Path | None:
    """C:\\Program Files\\X\\y.exe -> <prefix>/drive_c/Program Files/X/y.exe (case-insensitive lookup)."""
    m = re.match(r"^[Cc]:\\(.*)$", wpath)
    if not m:
        return None
    cur = prefix / "drive_c"
    for part in [p for p in m.group(1).split("\\") if p]:
        if not cur.is_dir():
            return None
        hit = next((c for c in cur.iterdir() if c.name.lower() == part.lower()), None)
        if hit is None:
            return None
        cur = hit
    return cur


def unix_to_win(path: str) -> str:
    """Files outside the prefix are reached through Wine's Z: drive (the whole file system, as in any Wine)."""
    return "Z:" + os.path.abspath(path).replace("/", "\\")


def file_args(args: list[str]) -> list[str]:
    out = []
    for a in args:
        if a.startswith("file://"):
            a = urllib.parse.unquote(urllib.parse.urlparse(a).path)
        out.append(a)
    return out


def wine_env(prefix: pathlib.Path, base: dict | None = None, display: str = "auto") -> dict:
    env = dict(os.environ if base is None else base)
    env.update(WINEPREFIX=str(prefix), WINEARCH="win64", WINEDEBUG="-all",
               # no Wine menu entries or file associations of its own; no Mono/Gecko prompts
               WINEDLLOVERRIDES="winemenubuilder.exe=d;mscoree,mshtml=")
    if display == "x11":
        env.pop("WAYLAND_DISPLAY", None)
    return env


def wine_run_argv(app: dict, files: list[str]) -> list[str]:
    exe = app["exe"]
    args = [unix_to_win(f) if os.path.exists(f) else f for f in file_args(files)]
    return [wine_bin() or "wine", exe, *args]


def reg_file(font: str = "", dpi: int = 0, display: str = "auto") -> str:
    lines = ["Windows Registry Editor Version 5.00", ""]
    if display != "x11":
        lines += ["[HKEY_CURRENT_USER\\Software\\Wine\\Drivers]", '"Graphics"="wayland,x11"', ""]
    if dpi:
        lines += ["[HKEY_CURRENT_USER\\Control Panel\\Desktop]", f'"LogPixels"=dword:{dpi:08x}', ""]
    if font:
        lines += ["[HKEY_LOCAL_MACHINE\\Software\\Microsoft\\Windows NT\\CurrentVersion\\FontSubstitutes]",
                  f'"MS Shell Dlg"="{font}"', f'"MS Shell Dlg 2"="{font}"', f'"Segoe UI"="{font}"', ""]
    return "\n".join(lines)


def ui_font() -> str:
    try:
        r = subprocess.run(["fc-match", "-f", "%{family[0]}", "sans"], capture_output=True, text=True, timeout=5)
        return re.sub(r'[^A-Za-z0-9 ._-]', "", r.stdout.strip())
    except (OSError, subprocess.SubprocessError):
        return ""


BAD_EXE = re.compile(r"(unins|uninst|setup|install|update|crash|vcredist|helper|redist|dotnet|vc_redist|^wine|elevate)", re.I)


def scan_exes(prefix: pathlib.Path) -> dict[str, int]:
    out = {}
    for pf in ("Program Files", "Program Files (x86)", "users"):
        root = prefix / "drive_c" / pf
        if not root.is_dir():
            continue
        for p in root.rglob("*.exe"):
            try:
                out[str(p)] = p.stat().st_size
            except OSError:
                pass
    return out


def pick_new_exes(before: dict[str, int], after: dict[str, int], hint: str = "") -> list[str]:
    """New programs an installer left behind, best first (never uninstallers/helpers)."""
    new = [p for p in after if p not in before and not BAD_EXE.search(pathlib.Path(p).name)
           and "/windows/" not in p.lower() and "/appdata/local/temp/" not in p.lower()]
    hint = re.sub(r"[^a-z0-9]", "", hint.lower())

    def score(p: str) -> tuple:
        stem = re.sub(r"[^a-z0-9]", "", pathlib.Path(p).stem.lower())
        return (bool(hint) and (hint in stem or stem in hint), after[p])
    return sorted(new, key=score, reverse=True)


def slug(name: str) -> str:
    s = re.sub(r"[^a-z0-9]+", "-", name.lower()).strip("-")[:32].strip("-")
    return s if ID_RE.match(s or "x") and s else "app"


# --------------------------------------------------------------------------- desktop entries

def desktop_entry(app: dict, icon: str = "") -> str:
    """The launcher entry: just the app's name and icon (the Windows hint is only in the comment)."""
    def clean(s: str) -> str:
        return re.sub(r"[\r\n;]", " ", str(s)).strip()
    cats = ";".join(c for c in ([*app.get("categories", [])] or ["Utility"]) if re.fullmatch(r"[A-Za-z]+", c)) + ";"
    mime = "".join(m + ";" for m in app.get("mime", []) if re.fullmatch(r"[a-z0-9.+-]+/[a-z0-9.+*-]+", m))
    exe = pathlib.PureWindowsPath(app.get("exe", "")).name
    wm = app.get("wmclass") or exe
    lines = [
        "[Desktop Entry]", "Type=Application", "Version=1.0",
        f"Name={clean(app['name'])}",
        f"Comment={clean(app.get('description') or app['name'])} (Windows app)",
        f"Exec=obuntu-winapp run {app['id']} %U",
        f"Icon={icon or app.get('icon') or 'application-x-executable'}",
        "Terminal=false", f"Categories={cats}", "Keywords=Windows;",
        f"StartupWMClass={clean(wm)}",
    ]
    if mime:
        lines.append(f"MimeType={mime}")
    lines += ["X-Obuntu-WinApp=true", f"X-Obuntu-WinApp-Id={app['id']}", ""]
    return "\n".join(lines)


def write_entry(app: dict, icon: str = "") -> pathlib.Path:
    p = applications_dir() / f"{entry_name(app['id'])}.desktop"
    atomic_write(p, desktop_entry(app, icon))
    refresh_desktop_db()
    return p


def refresh_desktop_db() -> None:
    if shutil.which("update-desktop-database") and not os.environ.get("OBUNTU_TESTING"):
        subprocess.run(["update-desktop-database", str(applications_dir())], capture_output=True, timeout=30)


def remove_entry(app_id: str) -> None:
    (applications_dir() / f"{entry_name(app_id)}.desktop").unlink(missing_ok=True)
    for png in icons_dir().glob(f"*/apps/{entry_name(app_id)}.png"):
        png.unlink(missing_ok=True)
    refresh_desktop_db()


def extract_icon(exe: pathlib.Path, app_id: str) -> str:
    """Pull the program's own icon out of the .exe (needs icoutils). Returns the icon name, or "" when it can't."""
    if not (shutil.which("wrestool") and shutil.which("icotool")):
        return ""
    with tempfile.TemporaryDirectory() as td:
        ico = pathlib.Path(td) / "i.ico"
        try:
            r = subprocess.run(["wrestool", "-x", "-t", "14", str(exe)], capture_output=True, timeout=30)
            if r.returncode != 0 or not r.stdout:
                return ""
            ico.write_bytes(r.stdout)
            subprocess.run(["icotool", "-x", "-o", td, str(ico)], capture_output=True, timeout=30)
        except (OSError, subprocess.SubprocessError):
            return ""
        got = 0
        best: dict[int, tuple[int, pathlib.Path]] = {}
        for png in pathlib.Path(td).glob("*.png"):
            m = re.search(r"_(\d+)x(\d+)x(\d+)\.png$", png.name)
            if m and m.group(1) == m.group(2):
                s, depth = int(m.group(1)), int(m.group(3))
                if s in (16, 24, 32, 48, 64, 128, 256) and (s not in best or depth > best[s][0]):
                    best[s] = (depth, png)
        for s, (_, png) in best.items():
            dest = icons_dir() / f"{s}x{s}" / "apps" / f"{entry_name(app_id)}.png"
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(png, dest)
            got += 1
    return entry_name(app_id) if got else ""


# --------------------------------------------------------------------------- errors shown in Obuntu's own UI

def say_error(title: str, body: str = "") -> None:
    """An error in Obuntu's notifier; clicking it offers Ask AI, and Obuntu Doctor keeps a quiet record."""
    common = "/usr/local/lib/obuntu/sh/common.sh"
    if os.path.exists(common) and not os.environ.get("OBUNTU_TESTING"):
        subprocess.run(["bash", "-c", f'source {common}; obuntu_notify "$1" "$2" critical obuntu-winapp', "x", title, body],
                       capture_output=True, timeout=30)
    else:
        print(f"{title}: {body}" if body else title, file=__import__("sys").stderr)


def toast(msg: str, tag: str = "obuntu-winapp") -> None:
    """A small 'Starting 7-Zip…' state in the notifier (replaces itself, short-lived)."""
    if os.environ.get("OBUNTU_TESTING") or not shutil.which("notify-send") or not os.environ.get("WAYLAND_DISPLAY"):
        return
    subprocess.run(["notify-send", "-a", "Obuntu", "-t", "3500", "-h", f"string:x-canonical-private-synchronous:{tag}",
                    "-h", "int:transient:1", msg], capture_output=True, timeout=10)


def shquote(argv: list[str]) -> str:
    return " ".join(shlex.quote(a) for a in argv)


def now() -> float:
    return time.time()
