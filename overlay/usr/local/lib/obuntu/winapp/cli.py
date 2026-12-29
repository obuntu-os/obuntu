"""obuntu-winapp commands (the bin/obuntu-winapp launcher calls main())."""
from __future__ import annotations

import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import time

from . import core, store, vm
from .core import WinappError

SELF = "/usr/local/bin/obuntu-winapp"
FORM = "obuntu-form"

PKGS = {   # first candidate that apt knows wins
    "wine": [["wine"], ["icoutils"]],
    "vm": [["podman"], ["freerdp3-x11", "freerdp2-x11"]],
}


def out(msg: str = "") -> None:
    print(msg, flush=True)


def fail(msg: str, code: int = 1) -> int:
    print(msg, file=sys.stderr)
    return code


# --------------------------------------------------------------------------- forms (Obuntu's own windows, no terminal)

def ask(spec: dict) -> dict | None:
    """Show an obuntu-form; None when cancelled or when there is no Obuntu shell (callers fall back to the command line)."""
    if os.environ.get("OBUNTU_WINAPP_FORM_STDIN") == "1":           # tests
        line = sys.stdin.readline()
        return json.loads(line) if line.strip() else None
    exe = shutil.which(FORM)
    if not exe or not os.environ.get("WAYLAND_DISPLAY"):
        return None
    r = subprocess.run([exe, json.dumps(spec)], capture_output=True, text=True)
    if r.returncode != 0:
        return None
    try:
        d = json.loads(r.stdout)
    except ValueError:
        return None
    return d if d.get("ok") else None


def pick(title: str, text: str, options: list[dict], ok: str = "Continue") -> str | None:
    d = ask({"title": title, "text": text, "ok": ok, "fields": [{"id": "v", "type": "choice", "label": "", "options": options}]})
    return (d or {}).get("values", {}).get("v")


def confirm(title: str, text: str, ok: str = "OK") -> bool:
    if os.environ.get("OBUNTU_WINAPP_FORM_STDIN") == "1":
        return ask({}) is not None
    if not shutil.which(FORM) or not os.environ.get("WAYLAND_DISPLAY"):
        return False
    return subprocess.run([FORM, "--confirm", title, text, ok]).returncode == 0


# --------------------------------------------------------------------------- availability

def host_scale() -> float:
    if shutil.which("hyprctl") and os.environ.get("HYPRLAND_INSTANCE_SIGNATURE"):
        try:
            mons = json.loads(subprocess.run(["hyprctl", "-j", "monitors"], capture_output=True, text=True, timeout=5).stdout)
            return float(mons[0].get("scale", 1.0))
        except (OSError, ValueError, IndexError, subprocess.SubprocessError):
            pass
    return 1.0


def vm_configured() -> bool:
    return vm.paths()["cfg"].exists() and bool(vm.load_user_password()) and vm.freerdp_bin() is not None


def availability() -> dict:
    pol = core.load_policy()
    return {"native": bool(shutil.which("obuntu-winnative")), "wine": core.wine_bin() is not None,
            "vm": vm_configured() and pol.get("allow_vm", True)}


def vm_cfg() -> dict:
    cfg, _ = vm.validate_config(core.read_json(vm.paths()["cfg"], {}))
    return cfg


def systemctl(*a: str) -> int:
    try:
        return subprocess.run(["systemctl", *a], capture_output=True, timeout=60).returncode
    except (OSError, subprocess.SubprocessError):
        return 1


def vm_phase() -> str:
    if not vm.paths()["cfg"].exists():
        return "not-set-up"
    active = subprocess.run(["systemctl", "is-active", vm.UNIT], capture_output=True, text=True).stdout.strip() == "active"
    if not active:
        return "stopped"
    st = vm.read_state()
    return "paused" if st.get("paused") else "running" if st.get("ready") else "installing"


# --------------------------------------------------------------------------- install

def _resolve_target(target: str, catalog: dict) -> tuple[dict | None, pathlib.Path | None]:
    if target in catalog:
        return catalog[target], None
    p = pathlib.Path(target).expanduser()
    if p.is_file() and p.suffix.lower() in (".exe", ".msi"):
        return None, p
    raise WinappError(f"'{target}' is not in the app list and is not an .exe or .msi file. See: obuntu-winapp catalog")


def prepare_prefix(app_id: str, cfg: dict) -> pathlib.Path:
    wine = core.wine_bin()
    if not wine:
        raise WinappError("Wine is not set up yet. Open Super+Space, Apps, Windows apps, Set up.")
    px = core.prefix_dir(app_id)
    px.mkdir(parents=True, exist_ok=True)
    env = core.wine_env(px, display=cfg["display"])
    first = not (px / "system.reg").exists()
    if first:
        out("Preparing a private Windows space for this app…")
        r = subprocess.run([wine, "wineboot", "-u"], env=env, capture_output=True, timeout=900)
        if r.returncode != 0 and not (px / "system.reg").exists():
            raise WinappError("Could not create the app's private Windows space.")
        scale = host_scale()
        dpi = round(96 * scale) if scale > 1.05 and cfg["display"] == "x11" else 0
        reg = px / "obuntu.reg"
        reg.write_text(core.reg_file(core.ui_font(), dpi, cfg["display"]))
        subprocess.run([wine, "regedit", "/S", str(reg)], env=env, capture_output=True, timeout=120)
        reg.unlink(missing_ok=True)
        subprocess.run([shutil.which("wineserver") or "wineserver", "-w"], env=env, capture_output=True, timeout=120)
    return px


def install(target: str, backend: str = "", exe: str = "", name: str = "") -> int:
    catalog = core.load_catalog()
    entry, path = _resolve_target(target, catalog)
    pol = core.load_policy()
    app_id = entry["id"] if entry else core.slug(name or path.stem)
    ok, why = core.app_allowed(pol, app_id, own_installer=entry is None)
    if not ok:
        return fail(why, 3)
    apps = core.load_apps()
    cfg = core.load_config()
    probe = {"id": app_id, "backend": backend or "", "prefer": (entry or {}).get("prefer", "wine")}
    try:
        chosen, _ = core.choose_backend(probe, cfg, pol, availability(), core.native_supports(app_id if entry else str(path)))
    except WinappError as e:
        return fail(str(e), 4)
    app = {"id": app_id, "name": (entry or {}).get("name") or name or path.stem, "description": (entry or {}).get("description", ""),
           "backend": backend if backend in ("wine", "vm") else "auto", "prefer": (entry or {}).get("prefer", "wine"),
           "categories": (entry or {}).get("categories", ["Utility"]), "mime": (entry or {}).get("mime", []),
           "source": f"catalog:{app_id}" if entry else "file", "installed": int(time.time())}
    if chosen == "native":
        r = subprocess.run(["obuntu-winnative", "install", app_id if entry else str(path)])
        if r.returncode != 0:
            return fail("The native layer could not install this app.", 5)
        app["backend"] = "native"
    elif chosen == "wine":
        rc = _install_wine(app, entry, path, exe, cfg)
        if rc:
            return rc
    else:
        rc = _install_vm(app, entry, path, exe)
        if rc:
            return rc
    apps[app_id] = app
    core.save_apps(apps)
    out(f"{app['name']} is installed. Find it in Super+Space like any other app.")
    return 0


def _installer_argv(wine: str, entry: dict | None, path: pathlib.Path) -> list[str]:
    if path.suffix.lower() == ".msi" or (entry or {}).get("kind") == "msi":
        return [wine, "msiexec", "/i", core.unix_to_win(str(path)), *(["/qn"] if entry else [])]
    return [wine, core.unix_to_win(str(path)), *((entry or {}).get("silent", []))]


def _install_wine(app: dict, entry: dict | None, path: pathlib.Path | None, exe: str, cfg: dict) -> int:
    try:
        if entry:
            out(f"Downloading {entry['name']} {entry.get('version', '')} (official file, checked against its pinned SHA-256)…")
            path = core.fetch_verified(entry)
            out("Checked: the download matches.")
        px = prepare_prefix(app["id"], cfg)
    except WinappError as e:
        return fail(str(e), 5)
    wine, env = core.wine_bin(), core.wine_env(core.prefix_dir(app["id"]), display=cfg["display"])
    before = core.scan_exes(px)
    if entry and entry["kind"] == "portable":
        dest = px / "drive_c" / "/".join(pathlib.PureWindowsPath(entry["exe"]).parts[1:])
        dest.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(path, dest)
        winexe = entry["exe"]
    else:
        out("Installing…")
        log = core.state_dir() / f"{app['id']}-install.log"
        log.parent.mkdir(parents=True, exist_ok=True)
        with open(log, "w") as lf:
            r = subprocess.run(_installer_argv(wine, entry, path), env=env, stdout=lf, stderr=lf, timeout=1800)
        subprocess.run([shutil.which("wineserver") or "wineserver", "-w"], env=env, capture_output=True, timeout=300)
        winexe = exe or (entry or {}).get("exe", "")
        if not winexe or not core.win_to_unix(px, winexe):
            found = core.pick_new_exes(before, core.scan_exes(px), app["name"])
            if not found:
                core.say_error(f"{app['name']} could not be installed", "The installer finished but left no program behind. "
                               "You could try the Windows VM instead.")
                return fail(f"The installer finished (code {r.returncode}) but left no program behind. See {log}.", 6)
            if len(found) > 1 and not exe:
                opts = [{"value": f, "label": pathlib.Path(f).name, "hint": str(pathlib.Path(f).relative_to(px / "drive_c"))} for f in found[:12]]
                chosen = pick(f"Which program is {app['name']}?", "The installer added more than one program. Pick the one to open.", opts)
                found = [chosen] if chosen else found[:1]
            winexe = "C:\\" + "\\".join(pathlib.Path(found[0]).relative_to(px / "drive_c").parts)
    app["exe"] = winexe
    unix_exe = core.win_to_unix(px, winexe)
    icon = core.extract_icon(unix_exe, app["id"]) if unix_exe else ""
    app["wmclass"] = pathlib.PureWindowsPath(winexe).name
    core.write_entry(app, icon)
    return 0


def _install_vm(app: dict, entry: dict | None, path: pathlib.Path | None, exe: str) -> int:
    try:
        if entry:
            path = core.fetch_verified(entry)
        winexe = exe or (entry or {}).get("exe", "")
        if not winexe:
            return fail("Say where the program will be inside Windows with --exe 'C:\\Program Files\\App\\app.exe'.", 2)
        ensure_vm_running(app["name"])
        stage = core.cache_dir() / "stage"
        stage.mkdir(parents=True, exist_ok=True)
        staged = stage / path.name
        shutil.copyfile(path, staged)
        out("Running the installer inside Windows (it opens as a window; follow it as usual)…")
        sub = dict(app, vm_cmd=f"\\\\tsclient\\obuntu\\{staged.name}")
        if entry and entry.get("silent"):
            sub["vm_args"] = " ".join(entry["silent"])
        rc = run_rdp(sub, [], share=str(stage), raw_cmd=sub.get("vm_args", ""))
        staged.unlink(missing_ok=True)
    except WinappError as e:
        return fail(str(e), 5)
    app.update(exe=winexe, vm_cmd=winexe, backend="vm", wmclass=core.entry_name(app["id"]))
    core.write_entry(app)
    return 0 if rc in (0, None) else 0


# --------------------------------------------------------------------------- run

def ensure_vm_running(label: str = "Windows") -> None:
    cfg = vm_cfg()
    phase = vm_phase()
    if phase == "not-set-up":
        raise WinappError("The Windows VM is not set up yet. Open Super+Space, Apps, Windows apps, Windows VM.")
    if phase == "stopped":
        core.toast(f"Starting {label}… (Windows is starting quietly in the background)")
        if systemctl("start", vm.UNIT) != 0:
            raise WinappError("Could not start the Windows VM (is it allowed on this computer? See Windows apps, Check).")
    elif phase == "paused":
        core.toast(f"Starting {label}…")
        systemctl("reload", vm.UNIT)
    if not vm.wait_ready("127.0.0.1", cfg["rdp_port"], 30 * 60 if phase == "stopped" else 120,
                         tick=lambda: core.toast(f"Starting {label}…")):
        raise WinappError("Windows did not finish starting. The first start installs Windows and can take a long while.")


def run_rdp(app: dict, files: list[str], share: str = "", raw_cmd: str = "") -> int:
    binary = vm.freerdp_bin()
    if not binary:
        raise WinappError("FreeRDP is not installed. Open Super+Space, Apps, Windows apps, Set up.")
    cfg, ucfg = vm_cfg(), core.load_config()
    files = core.file_args(files)
    if files and not share:
        share = str(pathlib.Path(files[0]).resolve().parent)
    argv = vm.rdp_argv(app, cfg, ucfg, binary=binary, share=share, files=files if not raw_cmd else None, scale=host_scale())
    if raw_cmd:
        argv = [a if not a.startswith("/app:") else a + f',cmd:"{raw_cmd}"' for a in argv]
    r, w = os.pipe()
    os.write(w, vm.rdp_stdin_args(vm.load_user_password()).encode())
    os.close(w)
    argv.insert(1, f"/args-from:fd:{r}")
    log = core.state_dir() / f"{app['id']}.log"
    log.parent.mkdir(parents=True, exist_ok=True)
    with open(log, "w") as lf:
        return subprocess.run(argv, stdout=lf, stderr=lf, pass_fds=(r,)).returncode


def run(target: str, files: list[str]) -> int:
    apps = core.load_apps()
    if target not in apps:
        p = pathlib.Path(target).expanduser()
        if p.is_file() and p.suffix.lower() == ".exe":
            return run_adhoc(p, files)
        return fail(f"No Windows app called '{target}'. See: obuntu-winapp list", 2)
    app = apps[target]
    pol, cfg = core.load_policy(), core.load_config()
    try:
        backend, _ = core.choose_backend(app, cfg, pol, availability(), core.native_supports(app["id"]))
    except WinappError as e:
        core.say_error(f"{app['name']} can't open", str(e))
        return 4
    core.toast(f"Starting {app['name']}…", tag=f"obuntu-winapp-{app['id']}")
    started = time.monotonic()
    try:
        if backend == "native":
            rc = subprocess.run(["obuntu-winnative", "run", app["id"], *files]).returncode
        elif backend == "wine":
            rc = run_wine(app, files, cfg)
        else:
            ensure_vm_running(app["name"])
            rc = run_rdp(app, files)
    except WinappError as e:
        core.say_error(f"{app['name']} can't open", str(e))
        return 5
    if rc != 0 and time.monotonic() - started < 10:
        hint = " Try the Windows VM for this app in Windows apps, Settings." if backend == "wine" and availability()["vm"] else ""
        core.say_error(f"{app['name']} stopped right away", f"It could not start with {backend}.{hint} Details: {core.state_dir() / (app['id'] + '.log')}")
    return rc


def run_wine(app: dict, files: list[str], cfg: dict) -> int:
    px = core.prefix_dir(app["id"])
    if not (px / "system.reg").exists():
        raise WinappError("This app's Windows space is missing. Remove it and add it again.")
    log = core.state_dir() / f"{app['id']}.log"
    log.parent.mkdir(parents=True, exist_ok=True)
    with open(log, "w") as lf:
        return subprocess.run(core.wine_run_argv(app, files), env=core.wine_env(px, display=cfg["display"]),
                              stdout=lf, stderr=lf, stdin=subprocess.DEVNULL).returncode


def run_adhoc(exe: pathlib.Path, files: list[str]) -> int:
    pol = core.load_policy()
    ok, why = core.app_allowed(pol, "adhoc", own_installer=True)
    if not ok:
        return fail(why, 3)
    app = {"id": "adhoc", "name": exe.stem, "exe": core.unix_to_win(str(exe))}
    cfg = core.load_config()
    prepare_prefix("adhoc", cfg)
    return run_wine(app, files, cfg)


# --------------------------------------------------------------------------- list / remove / backend

def list_apps(as_json: bool) -> int:
    apps, pol, avail = core.load_apps(), core.load_policy(), availability()
    rows = []
    for a in sorted(apps.values(), key=lambda x: x["name"].lower()):
        ok, why = core.app_allowed(pol, a["id"])
        try:
            b = core.choose_backend(a, core.load_config(), pol, avail)[0] if ok else ""
        except WinappError:
            b = ""
        rows.append({"id": a["id"], "name": a["name"], "backend": a.get("backend", "auto"), "runs_with": b,
                     "allowed": ok, "why_blocked": why})
    if as_json:
        out(json.dumps(rows))
    else:
        for r in rows:
            out(f"{r['id']:14} {r['name']:24} {r['backend']:6} {('runs with ' + r['runs_with']) if r['runs_with'] else (r['why_blocked'] or 'needs setup')}")
        if not rows:
            out("No Windows apps yet. Try: obuntu-winapp install 7zip   (see: obuntu-winapp catalog)")
    return 0


def list_catalog(as_json: bool) -> int:
    cat = core.load_catalog()
    pol = core.load_policy()
    rows = [{"id": e["id"], "name": e["name"], "description": e.get("description", ""), "version": e.get("version", ""),
             "size": e.get("size", 0), "sha256": e["sha256"], "verified_by": e.get("verified_by", ""),
             "allowed": core.app_allowed(pol, e["id"])[0]} for e in cat.values()]
    if as_json:
        out(json.dumps(rows))
    else:
        for r in rows:
            out(f"{r['id']:12} {r['name']:14} {r['version']:10} {r['description']}" + ("" if r["allowed"] else "  [blocked by your organisation]"))
    return 0


def remove(app_id: str) -> int:
    apps = core.load_apps()
    if app_id not in apps:
        return fail(f"No Windows app called '{app_id}'.", 2)
    core.remove_entry(app_id)
    shutil.rmtree(core.prefix_dir(app_id), ignore_errors=True)
    for f in (core.state_dir() / f"{app_id}.log", core.state_dir() / f"{app_id}-install.log"):
        f.unlink(missing_ok=True)
    in_vm = apps.pop(app_id).get("backend") == "vm"
    core.save_apps(apps)
    out("Removed from your menu. (The program itself stays inside the Windows VM; uninstall it in Windows if you wish.)"
        if in_vm else "Removed, with its private Windows space.")
    return 0


def remove_all() -> int:
    for a in list(core.load_apps()):
        remove(a)
    shutil.rmtree(core.data_dir(), ignore_errors=True)
    shutil.rmtree(core.cache_dir(), ignore_errors=True)
    shutil.rmtree(core.state_dir(), ignore_errors=True)
    (core.config_dir() / "config.json").unlink(missing_ok=True)
    (core.config_dir() / "vm-password").unlink(missing_ok=True)
    out("All Windows apps and their data are removed from your account. To remove the Windows VM too: obuntu-winapp vm remove")
    return 0


def set_backend(app_id: str, b: str) -> int:
    apps = core.load_apps()
    if app_id not in apps or b not in ("auto", "wine", "vm"):
        return fail("Use: obuntu-winapp backend APP auto|wine|vm", 2)
    apps[app_id]["backend"] = b
    core.save_apps(apps)
    out(f"{apps[app_id]['name']} will open with: {b}")
    return 0


# --------------------------------------------------------------------------- doctor

def doctor() -> list[dict]:
    res = []

    def add(cid, status, msg, fix=""):
        res.append({"id": cid, "status": status, "message": msg, **({"fix": fix} if fix else {})})
    pol = core.load_policy()
    if pol["managed"]:
        add("policy", "info", f"Managed by {pol['org'] or 'your organisation'}: Windows apps {'on' if pol['enabled'] else 'OFF'}"
            + (f", allowed apps: {', '.join(pol['allowed_apps'])}" if pol["allowed_apps"] else "")
            + ("" if pol["allow_wine"] else ", Wine off") + ("" if pol["allow_vm"] else ", VM off"))
    wine = core.wine_bin()
    if wine:
        v = subprocess.run([wine, "--version"], capture_output=True, text=True, timeout=30).stdout.strip()
        add("wine", "ok", f"Wine is installed ({v})")
    else:
        add("wine", "warn", "Wine is not installed (needed for most Windows apps)", "Windows apps, Set up")
    add("icons", "ok" if shutil.which("wrestool") and shutil.which("icotool") else "warn",
        "icoutils present: apps get their own icons" if shutil.which("wrestool") else
        "icoutils missing: apps show a generic icon", "" if shutil.which("wrestool") else "Windows apps, Set up")
    cat_bad = [e for e in core.load_catalog().values() if core.validate_catalog_entry(e)]
    add("catalog", "ok" if core.load_catalog() else "fail", f"{len(core.load_catalog())} apps in the list, each pinned by SHA-256")
    freerdp, podman = vm.freerdp_bin(), shutil.which("podman")
    kvm = os.access("/dev/kvm", os.R_OK | os.W_OK)
    if vm.paths()["cfg"].exists():
        cfg = vm_cfg()
        add("vm-config", "ok", f"Windows VM: {cfg['cpus']} vCPU, {cfg['ram_gb']} GB RAM, {cfg['disk_gb']} GB disk, pause after "
            f"{cfg['idle_pause_min']} min, stop after {cfg['idle_stop_min']} min idle")
        if not cfg["image_digest"]:
            add("vm-image", "warn", "The VM image is not pinned by digest", "obuntu-winapp vm setup (set an image digest)")
        add("vm-state", "info", f"VM is {vm_phase()}")
        add("freerdp", "ok" if freerdp else "fail", f"FreeRDP: {freerdp}" if freerdp else "FreeRDP is not installed", "" if freerdp else "Windows apps, Set up")
        add("podman", "ok" if podman else "fail", "podman present" if podman else "podman is not installed", "" if podman else "Windows apps, Set up")
        add("kvm", "ok" if kvm else "fail", "/dev/kvm is usable" if kvm else "/dev/kvm is not usable by you (is virtualisation on in the BIOS?)")
        add("polkit", "ok" if core.sysp("/etc/polkit-1/rules.d/50-obuntu-winvm.rules").exists() else "fail",
            "Seated users can start and stop only the Windows VM" if core.sysp("/etc/polkit-1/rules.d/50-obuntu-winvm.rules").exists()
            else "The polkit rule for the VM is missing")
    else:
        add("vm", "info", "The Windows VM is not set up (optional; only for apps Wine can't run)")
    for a in core.load_apps().values():
        if a.get("backend") != "vm" and not core.prefix_dir(a["id"]).exists() and a.get("backend") != "native":
            add(f"app-{a['id']}", "warn", f"{a['name']}: its Windows space is missing", f"obuntu-winapp remove {a['id']} and add it again")
    du = sum(f.stat().st_size for f in core.data_dir().rglob("*") if f.is_file()) if core.data_dir().exists() else 0
    add("disk", "info", f"Windows apps use {du / 1048576:.0f} MB in your account")
    return res


def cmd_doctor(as_json: bool) -> int:
    r = doctor()
    if as_json:
        out(json.dumps(r))
    else:
        for c in r:
            out(f"[{c['status']:4}] {c['message']}" + (f"  -> {c['fix']}" if c.get("fix") else ""))
    return 1 if any(c["status"] == "fail" for c in r) else 0


# --------------------------------------------------------------------------- setup (optional components, with approval)

def apt_candidates(kind: str) -> list[str]:
    pkgs = []
    for group in PKGS[kind]:
        for p in group:
            r = subprocess.run(["apt-cache", "policy", p], capture_output=True, text=True)
            if "Candidate:" in r.stdout and "Candidate: (none)" not in r.stdout:
                pkgs.append(p)
                break
    return pkgs


def setup(kind: str, yes: bool) -> int:
    if kind not in PKGS:
        return fail("Use: obuntu-winapp setup wine|vm", 2)
    pol = core.load_policy()
    if not pol["enabled"] or not pol["allow_" + ("wine" if kind == "wine" else "vm")]:
        return fail("This is turned off by your organisation.", 3)
    pkgs = apt_candidates(kind)
    if not pkgs:
        return fail("Obuntu could not find these packages in its package sources.", 2)
    names = ", ".join(pkgs)
    what = "run most Windows apps (Wine)" if kind == "wine" else "run Windows apps that need real Windows in a light VM"
    if not yes and not confirm("Set up Windows apps?", f"To {what}, Obuntu installs: {names}.\n"
                               "They come from Ubuntu's own package sources, install nothing else, and you can remove them "
                               "later with Windows apps, Remove everything.", "Install"):
        return fail("Cancelled. Nothing was installed.", 1)
    return subprocess.call(["pkexec", SELF, "root-install-packages", *pkgs]) if os.geteuid() else root_install(pkgs)


def root_install(pkgs: list[str]) -> int:
    """Run as root through pkexec. Only the packages in PKGS may be installed (never arbitrary names)."""
    allowed = {p for g in PKGS.values() for grp in g for p in grp}
    if os.geteuid() != 0 or not pkgs or not set(pkgs) <= allowed:
        return fail("Not allowed.", 2)
    if _enterprise_profile():
        cat = core.read_json(pathlib.Path("/usr/share/obuntu/catalogue/approved-packages.json"), {})
        ok = {p.get("name") for p in cat.get("packages", [])}
        if not set(pkgs) <= ok:
            return fail("This computer only installs approved software. Ask your administrator to approve: " + ", ".join(sorted(set(pkgs) - ok)), 3)
    env = dict(os.environ, DEBIAN_FRONTEND="noninteractive")
    return subprocess.call(["apt-get", "install", "-y", "--no-install-recommends", *pkgs], env=env)


def _enterprise_profile() -> bool:
    try:
        p = pathlib.Path("/etc/obuntu/profile").read_text().strip()
    except OSError:
        return True
    return p in ("enterprise", "ubuntu-ceplus")


# --------------------------------------------------------------------------- the VM (user side and root side)

def vm_setup_gui() -> int:
    cur = vm_cfg()
    d = ask({"title": "Windows VM", "ok": "Set up",
             "text": "Some Windows apps need real Windows. Obuntu keeps a small Windows VM for them: it starts only when you open "
                     "one of those apps, runs in the background with no desktop window, and pauses and stops itself when idle.\n\n"
                     "Windows is not included. You need your own Windows licence (you activate Windows yourself). Use your own ISO, "
                     "or leave the file empty and the VM fetches Microsoft's own installer.",
             "fields": [{"id": "iso", "type": "text", "label": "Your Windows ISO file (optional)", "value": cur["iso"], "placeholder": "/home/you/Downloads/Win11.iso"},
                        {"id": "version", "type": "choice", "label": "Windows version", "value": cur["version"], "options": ["11", "10"]},
                        {"id": "cpus", "type": "number", "label": "Processors (virtual)", "value": cur["cpus"]},
                        {"id": "ram_gb", "type": "number", "label": "Memory (GB)", "value": cur["ram_gb"]},
                        {"id": "disk_gb", "type": "number", "label": "Disk (GB, grows as used)", "value": cur["disk_gb"]}]})
    if d is None:
        return 1
    v = d["values"]
    raw = {"iso": str(v.get("iso") or ""), "version": str(v.get("version") or "11"), "cpus": int(v.get("cpus") or 2),
           "ram_gb": int(v.get("ram_gb") or 4), "disk_gb": int(v.get("disk_gb") or 64)}
    return vm_configure(raw)


def vm_configure(raw: dict) -> int:
    clean, errs = vm.validate_config({**vm_cfg(), **raw})
    if errs:
        return fail("; ".join(errs), 2)
    pw = vm.load_user_password() or vm.new_password()
    payload = json.dumps({"config": clean, "password": pw})
    if os.geteuid() == 0:
        rc = root_vm_configure(payload)
    else:
        rc = subprocess.run(["pkexec", SELF, "root-vm-configure"], input=payload, text=True).returncode
    if rc == 0:
        vm.save_user_password(pw)
        out("The Windows VM is configured. It starts the first time you open an app that needs it.")
    return rc


def root_vm_configure(stdin_text: str) -> int:
    if os.geteuid() != 0:
        return fail("Not allowed.", 2)
    try:
        doc = json.loads(stdin_text)
    except ValueError:
        return fail("Bad input.", 2)
    pol = core.load_policy()
    if not pol["enabled"] or not pol["allow_vm"]:
        return fail("The Windows VM is turned off by your organisation.", 3)
    cfg, errs = vm.validate_config(doc.get("config") or {})
    pw = str(doc.get("password") or "")
    if errs or not re.fullmatch(r"[A-Za-z0-9]{12,64}", pw):
        return fail("; ".join(errs) or "Bad password.", 2)
    if cfg["iso"] and not pathlib.Path(cfg["iso"]).is_file():
        return fail("That ISO file does not exist.", 2)
    p = vm.paths()
    for d in (p["cfg"].parent, p["storage"], p["oem"]):
        d.mkdir(parents=True, exist_ok=True)
    os.chmod(p["storage"], 0o700)
    core.atomic_write(p["cfg"], json.dumps(cfg, indent=2) + "\n", 0o644)
    core.atomic_write(p["env"], vm.env_file_text(cfg["username"], pw), 0o600)
    core.atomic_write(p["oem"] / "install.bat", vm.OEM_INSTALL_BAT.replace("\n", "\r\n"), 0o644)
    return 0


def root_vm_allowed() -> int:
    pol = core.load_policy()
    return 0 if pol["enabled"] and pol["allow_vm"] and vm.paths()["cfg"].exists() else 1


def root_vm_run() -> int:
    if root_vm_allowed() != 0:
        return fail("The Windows VM is not set up, or is turned off by your organisation.", 3)
    cfg = vm_cfg()
    p = vm.paths()
    p["storage"].mkdir(parents=True, exist_ok=True)
    vm.write_state({"ready": (p["storage"] / "ready").exists(), "paused": False, "conns": 0, "last_active": time.time()})
    argv = vm.podman_run_argv(cfg)
    os.execv(argv[0], argv)
    return 1


def _tcp_text() -> str:
    t = ""
    for f in ("/proc/net/tcp", "/proc/net/tcp6"):
        try:
            t += pathlib.Path(f).read_text()
        except OSError:
            pass
    return t


def root_vm_idle(once: bool = False, sleep=time.sleep) -> int:
    cfg, p = vm_cfg(), vm.paths()
    st = {"ready": (p["storage"] / "ready").exists(), "paused": False, "conns": 0, "last_active": time.time()}
    while True:
        if not st["ready"] and vm.rdp_ready("127.0.0.1", cfg["rdp_port"], 2):
            st["ready"] = True
            (p["storage"] / "ready").touch()
        st["conns"] = vm.count_rdp_connections(_tcp_text(), cfg["rdp_port"])
        if st["conns"] or not st["ready"]:
            st["last_active"] = time.time()
        if st["paused"] and st["conns"]:
            st["paused"] = False
        act = vm.idle_decision(st, time.time(), cfg)
        if act == "pause" and subprocess.call(["/usr/bin/podman", "pause", vm.CONTAINER], stderr=subprocess.DEVNULL) == 0:
            st["paused"] = True
        elif act == "stop":
            vm.write_state(st)
            return subprocess.call(["systemctl", "stop", vm.UNIT])
        vm.write_state(st)
        if once:
            return 0
        sleep(20)


def root_vm_resume() -> int:
    subprocess.call(["/usr/bin/podman", "unpause", vm.CONTAINER], stderr=subprocess.DEVNULL)
    st = vm.read_state()
    st.update(paused=False, last_active=time.time())
    vm.write_state(st)
    return 0


def vm_cmd(rest: list[str]) -> int:
    sub = rest[0] if rest else "status"
    if sub == "status":
        out(vm_phase())
        return 0
    if sub == "start":
        try:
            ensure_vm_running("Windows")
        except WinappError as e:
            return fail(str(e), 5)
        return 0
    if sub == "stop":
        return systemctl("stop", vm.UNIT)
    if sub == "setup":
        return vm_setup_gui() if len(rest) == 1 else vm_configure(json.loads(rest[1]))
    if sub == "config":
        out(json.dumps(vm_cfg(), indent=2))
        return 0
    if sub == "remove":
        if os.geteuid() != 0:
            return subprocess.call(["pkexec", SELF, "root-vm-remove"])
    return fail("Use: obuntu-winapp vm status|start|stop|setup|config|remove", 2)


def root_vm_remove() -> int:
    if os.geteuid() != 0:
        return fail("Not allowed.", 2)
    subprocess.call(["systemctl", "stop", vm.UNIT])
    p = vm.paths()
    shutil.rmtree(p["storage"], ignore_errors=True)
    shutil.rmtree(p["cfg"].parent, ignore_errors=True)
    out("The Windows VM and its disk are removed.")
    return 0


# --------------------------------------------------------------------------- optional Windows Store (winget-pkgs + VM MS Store)

def store_list(as_json: bool) -> int:
    pol = core.load_policy()
    ok, why = core.store_allowed(pol)
    if not ok:
        if as_json:
            out(json.dumps({"ok": False, "error": why}, indent=2))
        else:
            fail(why, 3)
        return 3
    featured = [
        e for e in store.load_featured()
        if core.store_allowed(pol, store.slug_for_winget(e["id"]), e["id"])[0]
    ]
    if as_json:
        out(json.dumps({"apps": featured, "ms_store_vm_ready": vm_phase() != "not-set-up"}, indent=2))
        return 0
    out("Optional Windows app store (powered by Microsoft's public winget-pkgs SHA-256 catalog):")
    for e in featured:
        tag = " (VM recommended)" if e.get("prefer") == "vm" else ""
        out(f"  {e['id']:30s} {e['name']}{tag} — {e['description']}")
    out("")
    out("Search thousands more: obuntu-winapp store search <query>")
    out("Install any package:   obuntu-winapp store install <Publisher.Package>")
    out("Microsoft Store (VM):  obuntu-winapp store ms-store")
    return 0


def store_search(query: str, offline: bool = False, as_json: bool = False) -> int:
    pol = core.load_policy()
    ok, why = core.store_allowed(pol)
    if not ok:
        if as_json:
            out(json.dumps({"ok": False, "error": why}, indent=2))
        else:
            fail(why, 3)
        return 3
    matches = [
        m for m in store.search_store(query, include_remote=not offline)
        if core.store_allowed(pol, store.slug_for_winget(m["id"]), m["id"])[0]
    ]
    if as_json:
        out(json.dumps({"query": query, "results": matches}, indent=2))
        return 0
    if not matches:
        out(f"No Windows Store apps matched '{query}'.")
        return 0
    for m in matches:
        src = "featured" if m.get("featured") else "winget"
        out(f"  {m['id']:32s} {m['name']} [{src}] — {m.get('description', '')}")
    return 0


def store_info(pkg_id: str, as_json: bool = False) -> int:
    pol = core.load_policy()
    ok, why = core.store_allowed(pol, store.slug_for_winget(pkg_id), pkg_id)
    if not ok:
        if as_json:
            out(json.dumps({"ok": False, "error": why}, indent=2))
        else:
            fail(why, 3)
        return 3
    resolved = store.resolve_winget_package(pkg_id)
    if as_json:
        out(json.dumps(resolved, indent=2))
        return 0
    inst = resolved["installer"]
    out(f"{resolved['name']} {resolved['version']} ({resolved['winget_id']})")
    if resolved.get("publisher"):
        out(f"  Publisher:   {resolved['publisher']}")
    if resolved.get("description"):
        out(f"  Summary:     {resolved['description']}")
    out(f"  Manifest:    {resolved['manifest_source']}")
    if inst.get("compatible"):
        out(f"  Installer:   {inst['installer_type']} ({inst['architecture']}), kind={inst['kind']}")
        out(f"  URL:         {inst['url']}")
        out(f"  SHA-256:     {inst['sha256']}")
    else:
        out(f"  Status:      {inst.get('reason', 'Incompatible')}")
    return 0


def store_install(pkg_id: str, backend: str = "", exe: str = "", dry_run: bool = False, as_json: bool = False) -> int:
    pol = core.load_policy()
    slug = store.slug_for_winget(pkg_id)
    ok, why = core.store_allowed(pol, slug, pkg_id)
    if not ok:
        if as_json:
            out(json.dumps({"ok": False, "error": why}, indent=2))
        else:
            fail(why, 3)
        return 3
    resolved = store.resolve_winget_package(pkg_id)
    entry = store.to_catalog_entry(resolved)
    if dry_run:
        plan = {
            "ok": True,
            "dry_run": True,
            "id": entry["id"],
            "winget_id": entry["winget_id"],
            "name": entry["name"],
            "version": entry["version"],
            "kind": entry["kind"],
            "url": entry["url"],
            "sha256": entry["sha256"],
            "silent": entry["silent"],
            "prefer": entry["prefer"],
            "manifest_source": resolved["manifest_source"],
        }
        if as_json:
            out(json.dumps(plan, indent=2))
        else:
            out(f"Dry run: would install {entry['name']} {entry['version']} ({entry['winget_id']})")
            out(f"  URL:      {entry['url']}")
            out(f"  SHA-256:  {entry['sha256']}")
            out(f"  Manifest: {resolved['manifest_source']}")
        return 0

    apps, cfg = core.load_apps(), core.load_config()
    probe = {"id": entry["id"], "winget_id": entry["winget_id"], "backend": backend or "", "prefer": entry["prefer"]}
    try:
        chosen, _ = core.choose_backend(probe, cfg, pol, availability(), core.native_supports(entry["id"]))
    except WinappError as e:
        return fail(str(e), 4)
    app = {
        "id": entry["id"],
        "winget_id": entry["winget_id"],
        "name": entry["name"],
        "description": entry.get("description", ""),
        "backend": backend if backend in ("wine", "vm") else "auto",
        "prefer": entry.get("prefer", "wine"),
        "categories": entry.get("categories", ["Utility"]),
        "mime": [],
        "source": f"winget:{entry['winget_id']}",
        "installed": int(time.time()),
    }
    if chosen == "native":
        r = subprocess.run(["obuntu-winnative", "install", entry["id"]])
        if r.returncode != 0:
            return fail("The native layer could not install this app.", 5)
        app["backend"] = "native"
    elif chosen == "wine":
        rc = _install_wine(app, entry, None, exe, cfg)
        if rc:
            return rc
    else:
        winexe = exe or entry.get("exe", "")
        if not winexe:
            return fail(
                "Installing a winget package in the Windows VM requires --exe 'C:\\Program Files\\App\\app.exe' "
                "(or install with --backend wine for automatic .exe discovery).",
                2,
            )
        rc = _install_vm(app, entry, None, winexe)
        if rc:
            return rc
    apps[entry["id"]] = app
    core.save_apps(apps)
    if as_json:
        out(json.dumps({"ok": True, "app": app}, indent=2))
    else:
        out(f"{app['name']} is installed from winget. Find it in Super+Space like any other app.")
    return 0


def store_ms_store(dry_run: bool = False, as_json: bool = False) -> int:
    pol = core.load_policy()
    ok, why = core.store_allowed(pol, "ms-store", "Microsoft.WindowsStore")
    if not ok:
        if as_json:
            out(json.dumps({"ok": False, "error": why}, indent=2))
        else:
            fail(why, 3)
        return 3
    if not pol.get("allow_vm", True):
        msg = "The optional Windows VM is turned off by your organisation, so Microsoft Store cannot be opened."
        if as_json:
            out(json.dumps({"ok": False, "error": msg}, indent=2))
        else:
            fail(msg, 3)
        return 3
    phase = vm_phase()
    if dry_run:
        info = {
            "ok": phase != "not-set-up",
            "dry_run": True,
            "vm_phase": phase,
            "command": "explorer.exe ms-windows-store:",
        }
        if as_json:
            out(json.dumps(info, indent=2))
        else:
            if phase == "not-set-up":
                out("Windows VM is not set up yet. Configure it in Super+Space -> Apps -> Windows apps -> Windows VM.")
            else:
                out(f"Dry run: would launch Microsoft Store in Windows VM (state: {phase}) via explorer.exe ms-windows-store:")
        return 0
    if phase == "not-set-up":
        return fail("Microsoft Store requires the optional Windows VM. Set it up first: Super+Space, Apps, Windows apps, Windows VM.", 4)
    ensure_vm_running("Microsoft Store")
    return run_rdp({"id": "ms-store", "name": "Microsoft Store", "vm_cmd": "explorer.exe"}, [], raw_cmd="ms-windows-store:")


def store_cmd(rest: list[str], as_json: bool = False) -> int:
    sub = rest[0] if rest else "list"
    sub_rest = list(rest[1:])
    dry_run = "--dry-run" in sub_rest
    offline = "--offline" in sub_rest
    sub_rest = [a for a in sub_rest if a not in ("--dry-run", "--offline")]
    backend = ""
    if "--backend" in sub_rest:
        i = sub_rest.index("--backend")
        backend = sub_rest[i + 1] if i + 1 < len(sub_rest) else ""
        del sub_rest[i : i + 2]
    exe = ""
    if "--exe" in sub_rest:
        i = sub_rest.index("--exe")
        exe = sub_rest[i + 1] if i + 1 < len(sub_rest) else ""
        del sub_rest[i : i + 2]
    if sub == "list":
        return store_list(as_json)
    if sub == "search" and sub_rest:
        return store_search(" ".join(sub_rest), offline=offline, as_json=as_json)
    if sub == "info" and sub_rest:
        return store_info(sub_rest[0], as_json=as_json)
    if sub == "install" and sub_rest:
        return store_install(sub_rest[0], backend=backend, exe=exe, dry_run=dry_run, as_json=as_json)
    if sub == "ms-store":
        return store_ms_store(dry_run=dry_run, as_json=as_json)
    return fail(
        "Usage: obuntu-winapp store list | search <query> | info <Publisher.Package> | "
        "install <Publisher.Package> [--backend auto|wine|vm] [--exe 'C:\\path\\app.exe'] [--dry-run] | ms-store [--dry-run]",
        2,
    )


# --------------------------------------------------------------------------- GUI hub

def gui(page: str = "hub") -> int:
    if not os.environ.get("WAYLAND_DISPLAY") and os.environ.get("OBUNTU_WINAPP_FORM_STDIN") != "1":
        return fail("Open this from Super+Space, Apps, Windows apps. (Command line: obuntu-winapp --help)", 2)
    pol = core.load_policy()
    if page == "hub":
        while True:
            note = ("Managed by " + (pol["org"] or "your organisation") + ". ") if pol["managed"] else ""
            act = pick("Windows apps",
                       note + "An interim way to run Windows programs until Obuntu's own Windows layer is ready. Each app gets its own "
                       "private space and opens as a normal window. Windows itself is never included.",
                       [{"value": "run", "label": "Open a Windows app"},
                        {"value": "store", "label": "Browse Windows app store (winget)",
                         "hint": "Optional: search Microsoft's public winget catalog (SHA-256 verified, works in Wine)"},
                        {"value": "ms-store", "label": "Open Microsoft Store (Windows VM)",
                         "hint": "Optional: launches the official Microsoft Store when your Windows VM is set up"},
                        {"value": "catalog", "label": "Add an app from the list",
                         "hint": "Official downloads, checked against a pinned SHA-256"},
                        {"value": "file", "label": "Add from an .exe or .msi file"}, {"value": "settings", "label": "Settings and backends"},
                        {"value": "remove", "label": "Remove an app"}, {"value": "setup", "label": "Set up Wine"},
                        {"value": "vm", "label": "Windows VM (for apps Wine can't run)"}, {"value": "check", "label": "Check everything"}])
            if not act:
                return 0
            gui(act)
    if page == "store":
        ok, why = core.store_allowed(pol)
        if not ok:
            confirm("Windows app store disabled", why, "OK")
            return 3
        featured = [
            e for e in store.load_featured()
            if core.store_allowed(pol, store.slug_for_winget(e["id"]), e["id"])[0]
        ]
        opts = [{"value": "__search__", "label": "Search all winget Windows apps…",
                 "hint": "Search thousands of official apps from Microsoft's public winget-pkgs catalog"}]
        opts += [{"value": e["id"], "label": e["name"],
                  "hint": f"{e['category']} · {e['description']} ({e['id']})"} for e in featured]
        chosen = pick("Windows app store (optional)",
                      "Official installers resolved directly from github.com/microsoft/winget-pkgs and verified by SHA-256 before anything runs.",
                      opts, "Continue")
        if not chosen:
            return 0
        if chosen == "__search__":
            d = ask({"title": "Search Windows app store", "ok": "Search",
                     "text": "Search by app name or winget ID (e.g. VLC, Everything, VideoLAN.VLC).",
                     "fields": [{"id": "q", "type": "text", "label": "Search", "placeholder": "e.g. VLC"}]})
            q = (d["values"].get("q") or "").strip() if d else ""
            if not q:
                return 0
            matches = [
                m for m in store.search_store(q, include_remote=True)
                if core.store_allowed(pol, store.slug_for_winget(m["id"]), m["id"])[0]
            ]
            if not matches:
                confirm("No matches", f"No Windows apps matched '{q}'.", "OK")
                return 0
            chosen = pick(f"Results for '{q}'", "Select a package to fetch its official winget-pkgs manifest and SHA-256.",
                          [{"value": m["id"], "label": f"{m['name']} ({m['id']})", "hint": m.get("description", "")} for m in matches],
                          "Install")
            if not chosen:
                return 0
        return subprocess.call(["obuntu-task", f"Installing {chosen}", f"obuntu-winapp store install {shlex_q(chosen)}"])
    if page == "ms-store":
        if vm_phase() == "not-set-up":
            if confirm("Windows VM required for Microsoft Store",
                       "The official Microsoft Store runs inside the optional Windows VM (your own Windows ISO). Set up the Windows VM now?",
                       "Set up VM"):
                return gui("vm")
            return 0
        return store_ms_store()
    if page == "run":
        apps = core.load_apps()
        if not apps:
            confirm("No Windows apps yet", "Add one from the list first.", "OK")
            return 0
        a = pick("Open a Windows app", "", [{"value": i, "label": v["name"]} for i, v in sorted(apps.items())], "Open")
        return run(a, []) if a else 0
    if page == "catalog":
        cat = core.load_catalog()
        opts = [{"value": k, "label": e["name"], "hint": f"{e.get('description', '')} · {e.get('version', '')}"}
                for k, e in cat.items() if core.app_allowed(pol, k)[0]]
        a = pick("Add a Windows app", "Official download, checked against its pinned SHA-256 before anything runs.", opts, "Install")
        return subprocess.call(["obuntu-task", f"Installing {cat[a]['name']}", f"obuntu-winapp install {a}"]) if a else 0
    if page == "file":
        d = ask({"title": "Add a Windows program", "ok": "Install",
                 "text": "Pick the .exe or .msi installer (or a portable program). Only add programs you trust and are licensed to use.",
                 "fields": [{"id": "path", "type": "text", "label": "File", "placeholder": "/home/you/Downloads/setup.exe"}]})
        if d and d["values"].get("path"):
            return subprocess.call(["obuntu-task", "Installing a Windows app", f"obuntu-winapp install {shlex_q(d['values']['path'])}"])
        return 0
    if page == "settings":
        return gui_settings()
    if page == "remove":
        apps = core.load_apps()
        a = pick("Remove a Windows app", "Deletes the app and its private Windows space (its settings and files inside it).",
                 [{"value": i, "label": v["name"]} for i, v in sorted(apps.items())] + [{"value": "*", "label": "Remove everything", "hint": "All apps and their data"}], "Remove") if apps else None
        if a == "*":
            return remove_all() if confirm("Remove all Windows apps?", "This deletes every Windows app and its data in your account.", "Remove everything") else 0
        return remove(a) if a else 0
    if page == "setup":
        return setup("wine", False)
    if page == "vm":
        if vm_phase() == "not-set-up":
            return vm_setup_gui() if confirm("Set up the Windows VM?", "First install Podman and FreeRDP (Obuntu asks you first).", "Continue") and setup("vm", False) == 0 else 0
        return vm_setup_gui()
    if page == "check":
        r = doctor()
        text = "\n".join(f"{ {'ok': '✔', 'warn': '!', 'fail': '✖', 'info': '·'}[c['status']] } {c['message']}" for c in r)
        ask({"title": "Windows apps: check", "text": text, "ok": "OK", "cancel": ""})
        return 0
    return 2


def shlex_q(s: str) -> str:
    import shlex
    return shlex.quote(s)


def gui_settings() -> int:
    apps = core.load_apps()
    cfg = core.load_config()
    pol = core.load_policy()
    fields = [{"id": "default_backend", "type": "choice", "label": "Default for new apps", "value": cfg["default_backend"],
               "options": [{"value": "auto", "label": "Automatic (Wine first, VM if needed)"}, {"value": "wine", "label": "Always Wine"},
                           {"value": "vm", "label": "Always the Windows VM"}]},
              {"id": "clipboard", "type": "toggle", "label": "Share the clipboard with VM apps", "value": cfg["vm"]["clipboard"]},
              {"id": "sound", "type": "toggle", "label": "Sound from VM apps", "value": cfg["vm"]["sound"]}]
    for i, a in sorted(apps.items()):
        forced = pol["backends"].get(i)
        fields.append({"id": f"app:{i}", "type": "choice", "label": a["name"] + (" (set by your organisation)" if forced else ""),
                       "value": forced or a.get("backend", "auto"),
                       "options": ["auto", "wine", "vm"] if not forced else [forced]})
    d = ask({"title": "Windows apps: settings", "ok": "Save", "fields": fields})
    if not d:
        return 0
    v = d["values"]
    cfg["default_backend"] = v.get("default_backend", cfg["default_backend"])
    cfg["vm"]["clipboard"], cfg["vm"]["sound"] = bool(v.get("clipboard")), bool(v.get("sound"))
    core.save_config(cfg)
    for k, val in v.items():
        if k.startswith("app:") and k[4:] in apps and not pol["backends"].get(k[4:]) and val in ("auto", "wine", "vm"):
            apps[k[4:]]["backend"] = val
    core.save_apps(apps)
    return 0


def open_with(files: list[str]) -> int:
    """Right-click, Open with Windows app…: pick one of your Windows apps (or add one first)."""
    files = core.file_args(files)
    if not files:
        return fail("Use: obuntu-winapp open-with FILE", 2)
    apps = core.load_apps()
    pol = core.load_policy()
    opts = [
        {"value": i, "label": v["name"]}
        for i, v in sorted(apps.items())
        if core.app_allowed(pol, i, aliases=(v.get("winget_id", ""),))[0]
    ]
    if not opts:
        confirm("No Windows apps yet", "Add a Windows app first: Super+Space, Apps, Windows apps.", "OK")
        return 1
    a = pick("Open with a Windows app", pathlib.Path(files[0]).name, opts, "Open")
    return run(a, files) if a else 1


# --------------------------------------------------------------------------- entry point

HELP = """obuntu-winapp: run Windows apps on Obuntu (interim, optional; Obuntu's own Windows layer will replace this).

  obuntu-winapp                          open the Windows apps window (Super+Space, Apps, Windows apps)
  obuntu-winapp catalog [--json]         the approved app list (official downloads, pinned SHA-256)
  obuntu-winapp store list|search|info|install|ms-store [--dry-run] [--json]
                                         optional Windows Store (Microsoft winget-pkgs SHA-256 catalog + VM MS Store)
  obuntu-winapp install ID|FILE [--backend auto|wine|vm] [--exe 'C:\\path\\app.exe'] [--name NAME]
  obuntu-winapp run ID|FILE.exe [FILE...]   open an app (with files)
  obuntu-winapp open-with FILE...        pick one of your Windows apps to open FILE
  obuntu-winapp list [--json]            your Windows apps and what runs each one
  obuntu-winapp backend ID auto|wine|vm  choose how one app runs
  obuntu-winapp remove ID | remove-all   delete an app (and its private Windows space) / everything
  obuntu-winapp setup wine|vm [--yes]    install the optional components (asks first)
  obuntu-winapp vm status|start|stop|setup|config|remove
  obuntu-winapp doctor [--json]          check what is installed, set up and allowed

Backends, in order for "auto": Obuntu's native layer (when installed and it supports the app) -> Wine -> a light Windows VM.
Organisation policy ([windows_apps]) can allow or block apps and choose backends. Docs: docs/WINDOWS-APPS.md
"""


def main(argv: list[str]) -> int:
    if not argv:
        return gui()
    cmd, rest = argv[0], argv[1:]
    js = "--json" in rest
    rest = [a for a in rest if a != "--json"]

    def opt(name: str) -> str:
        if name in rest:
            i = rest.index(name)
            v = rest[i + 1] if i + 1 < len(rest) else ""
            del rest[i:i + 2]
            return v
        return ""
    try:
        if cmd in ("-h", "--help", "help"):
            out(HELP)
            return 0
        if cmd == "catalog":
            return list_catalog(js)
        if cmd == "store":
            return store_cmd(rest, as_json=js)
        if cmd == "list":
            return list_apps(js)
        if cmd == "install" and rest:
            b, e, n = opt("--backend"), opt("--exe"), opt("--name")
            return install(rest[0], b, e, n)
        if cmd == "run" and rest:
            return run(rest[0], rest[1:])
        if cmd == "install-file" and rest:
            return subprocess.call(["obuntu-task", "Installing a Windows app", f"obuntu-winapp install {shlex_q(rest[0])}"])
        if cmd == "open-with":
            return open_with(rest)
        if cmd == "remove" and rest:
            return remove(rest[0])
        if cmd == "remove-all":
            return remove_all()
        if cmd == "backend" and len(rest) == 2:
            return set_backend(*rest)
        if cmd == "doctor":
            return cmd_doctor(js)
        if cmd == "setup" and rest:
            return setup(rest[0], "--yes" in rest)
        if cmd == "vm":
            return vm_cmd(rest)
        if cmd in ("open", "gui"):
            return gui(rest[0] if rest else "hub")
        if cmd == "state":
            out("on" if core.load_apps() else "off")
            return 0
        if cmd == "root-install-packages":
            return root_install(rest)
        if cmd == "root-vm-configure":
            return root_vm_configure(sys.stdin.read())
        if cmd == "root-vm-allowed":
            return root_vm_allowed()
        if cmd == "root-vm-run":
            return root_vm_run()
        if cmd == "root-vm-idle":
            return root_vm_idle()
        if cmd == "root-vm-resume":
            return root_vm_resume()
        if cmd == "root-vm-remove":
            return root_vm_remove()
    except WinappError as e:
        return fail(str(e), 2)
    return fail("Unknown command. See: obuntu-winapp --help", 2)
