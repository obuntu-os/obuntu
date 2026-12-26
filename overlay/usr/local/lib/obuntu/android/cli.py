"""obuntu-android CLI & GUI commands (invoked by /usr/local/bin/obuntu-android)."""
from __future__ import annotations

import json
import os
import pathlib
import shlex
import shutil
import subprocess
import sys
import time

from . import core, store
from .core import AndroidError

SELF = "/usr/local/bin/obuntu-android"
FORM = "obuntu-form"


def out(msg: str = "") -> None:
    print(msg, flush=True)


def fail(msg: str, code: int = 1) -> int:
    print(msg, file=sys.stderr)
    return code


# --------------------------------------------------------------------------- Obuntu GUI dialogs (no raw terminal)

def ask(spec: dict) -> dict | None:
    """Show an obuntu-form window; returns None when cancelled or unavailable."""
    if os.environ.get("OBUNTU_ANDROID_FORM_STDIN") == "1":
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
    if os.environ.get("OBUNTU_ANDROID_FORM_STDIN") == "1":
        return ask({}) is not None
    if os.environ.get("WAYLAND_DISPLAY") and shutil.which(FORM):
        rc = subprocess.run([FORM, "--confirm", title, text, ok]).returncode
        if rc != 2:
            return rc == 0
    if (os.environ.get("WAYLAND_DISPLAY") or os.environ.get("DISPLAY")) and shutil.which("zenity"):
        return subprocess.run(
            ["zenity", "--question", f"--title={title}", f"--ok-label={ok}", "--cancel-label=Cancel", f"--text={text}"],
            capture_output=True,
        ).returncode == 0
    return False


def info_dialog(title: str, text: str) -> None:
    if os.environ.get("WAYLAND_DISPLAY") and shutil.which(FORM):
        rc = subprocess.run([FORM, "--info", title, text]).returncode
        if rc != 2:
            return
    if (os.environ.get("WAYLAND_DISPLAY") or os.environ.get("DISPLAY")) and shutil.which("zenity"):
        subprocess.run(["zenity", "--info", f"--title={title}", f"--text={text}"], capture_output=True)
        return
    out(f"{title}: {text}")


def error_dialog(title: str, text: str) -> None:
    if os.environ.get("WAYLAND_DISPLAY") and shutil.which(FORM):
        rc = subprocess.run([FORM, "--info", title, text]).returncode
        if rc != 2:
            return
    core.say_error(title, text)


def pick_apk_file() -> str | None:
    if (os.environ.get("WAYLAND_DISPLAY") or os.environ.get("DISPLAY")) and shutil.which("zenity"):
        dl = os.environ.get("XDG_DOWNLOAD_DIR") or str(pathlib.Path.home() / "Downloads")
        r = subprocess.run(
            [
                "zenity",
                "--file-selection",
                "--title=Choose an Android .apk file",
                f"--filename={dl}/",
                "--file-filter=Android apps (*.apk) | *.apk",
            ],
            capture_output=True,
            text=True,
        )
        if r.returncode == 0 and r.stdout.strip():
            return r.stdout.strip()
        return None
    d = ask(
        {
            "title": "Install an Android app (.apk)",
            "ok": "Install",
            "text": "Enter the path to the downloaded .apk file. Only install Android apps you trust.",
            "fields": [{"id": "path", "type": "text", "label": "APK file", "placeholder": "/home/you/Downloads/app.apk"}],
        }
    )
    return (d or {}).get("values", {}).get("path") or None


# --------------------------------------------------------------------------- status & doctor

def cmd_state() -> int:
    if not shutil.which("waydroid") or core._service_state() != "active":
        out("stopped")
        return 0
    st = core._query_waydroid_status()
    out("running" if st.get("session") == "RUNNING" else "stopped")
    return 0


def cmd_status(as_json: bool) -> int:
    st = core.collect_status()
    if as_json:
        out(json.dumps(st, indent=2))
        return 0
    pol = st["policy"]
    out(f"Wayland session:     {'yes' if st['wayland'] else 'no'}")
    out(f"Kernel binder_linux: {'loaded' if st['binder_loaded'] else ('available' if st['binder_available'] else 'missing')} (binderfs: {'ready' if st['binderfs'] else 'not mounted'})")
    out(f"LXC runtime:         {'installed' if st['lxc_installed'] else 'not installed'}")
    out(f"Waydroid:            {'installed' if st['waydroid_installed'] else 'not installed'}")
    out(f"Container service:   {st['container_service']}")
    out(f"Session running:     {'yes' if st['session_running'] else 'no'}")
    out(f"Android image:       {st['system_type'] if st['images_initialized'] else 'not initialized'}")
    out(f"Multi-window mode:   {'enabled' if st['multi_windows'] else 'disabled'}")
    out(f"Enterprise policy:   {'allowed' if pol['allow_android_apps'] else 'BLOCKED'}")
    out(f"Installed apps:      {st['installed_apps_count']}")
    return 0


def cmd_doctor(as_json: bool) -> int:
    st = core.collect_status()
    checks = core.build_doctor_checks(st)
    if as_json:
        out(json.dumps(checks, indent=2))
    else:
        for c in checks:
            out(f"[{c['status']:4}] {c['message']}" + (f"  -> {c['fix']}" if c.get("fix") else ""))
    return 1 if any(c["status"] == "fail" for c in checks) else 0


# --------------------------------------------------------------------------- setup

def cmd_setup(gapps: bool = False, dry_run: bool = False, as_json: bool = False, force_init: bool = False) -> int:
    pol = core.load_policy()
    ok, why = core.check_policy(pol, action="setup", gapps=gapps)
    if not ok:
        return fail(why, 3)

    detected = core.detect_ubuntu_codename()
    probe = None if (dry_run or os.environ.get("OBUNTU_TESTING")) else core.probe_http_exists
    codename, used_fallback = core.resolve_waydroid_codename(detected, probe=probe)
    plan = core.build_setup_plan(gapps=gapps, codename=codename, used_fallback=used_fallback, force_init=force_init)

    if dry_run:
        if as_json:
            out(json.dumps(plan, indent=2))
        else:
            out(f"Dry run — Android runtime setup plan ({plan['system_type']}):")
            out(f"  APT repo suite: {plan['codename']}" + (" (fallback)" if plan["used_fallback"] else ""))
            out(f"  GPG key FPR:    {plan['gpg_fingerprint']}")
            out("  Files to write:")
            for fpath in plan["files"]:
                out(f"    - {fpath}")
            out("  Commands to run:")
            for argv in plan["commands"]:
                out(f"    $ {core.shquote(argv)}")
        return 0

    args = ["root-setup", "--codename", codename]
    if gapps:
        args.append("--gapps")
    if force_init:
        args.append("--force")

    if os.geteuid() == 0:
        return root_setup(codename=codename, gapps=gapps, force_init=force_init)
    if not shutil.which("pkexec"):
        return fail("pkexec is required to install Waydroid and configure binder_linux.", 2)
    return subprocess.call(["pkexec", SELF, *args])


def root_setup(codename: str, gapps: bool = False, force_init: bool = False) -> int:
    """Privileged setup step invoked via pkexec (only runs fixed, audited Waydroid setup steps)."""
    if os.geteuid() != 0 and not os.environ.get("OBUNTU_ANDROID_ALLOW_NONROOT_TEST"):
        return fail("Not allowed: root privileges required.", 2)
    pol = core.load_policy()
    ok, why = core.check_policy(pol, action="setup", gapps=gapps)
    if not ok:
        return fail(why, 3)

    plan = core.build_setup_plan(gapps=gapps, codename=codename, force_init=force_init)

    # 1. Persist kernel module config and load binder_linux
    core.atomic_write(core.sysp(core.MODULES_LOAD_CONF), plan["files"][core.MODULES_LOAD_CONF], 0o644)
    core.atomic_write(core.sysp(core.MODPROBE_CONF), plan["files"][core.MODPROBE_CONF], 0o644)
    r = subprocess.run(["modprobe", "binder_linux", f"devices={core.BINDER_DEVICES}"], capture_output=True, text=True)
    if r.returncode != 0:
        return fail(f"Could not load binder_linux kernel module: {(r.stderr or r.stdout).strip()}", 5)

    # Ensure /dev/binderfs is mounted if /dev/binder does not exist yet
    if not core.sysp("/dev/binder").exists() and not core.sysp("/dev/binderfs/binder-control").exists():
        binderfs = core.sysp("/dev/binderfs")
        binderfs.mkdir(parents=True, exist_ok=True)
        subprocess.run(["mount", "-t", "binder", "binder", str(binderfs)], capture_output=True)

    # 2. Verify and install pinned Waydroid APT signing key, then write DEB822 .sources file
    r = subprocess.run(
        [core.VERIFY_GPG_SCRIPT, core.WAYDROID_KEY_URL, core.APT_KEYRING_FILE, core.WAYDROID_GPG_FPR],
        capture_output=True,
        text=True,
    )
    if r.returncode != 0:
        return fail(f"Waydroid GPG key verification failed: {(r.stderr or r.stdout).strip()}", 5)
    core.atomic_write(core.sysp(core.APT_SOURCES_FILE), plan["files"][core.APT_SOURCES_FILE], 0o644)

    # 3. Install waydroid and lxc
    env = dict(os.environ, DEBIAN_FRONTEND="noninteractive")
    if subprocess.call(["apt-get", "update"], env=env) != 0:
        return fail("apt-get update failed after adding Waydroid repository.", 5)
    if subprocess.call(["apt-get", "install", "-y", "waydroid", "lxc"], env=env) != 0:
        return fail("Could not install waydroid and lxc packages.", 5)

    # 4. Initialize Waydroid image (VANILLA by default, GAPPS only if requested)
    cfg = core.parse_waydroid_cfg()
    img_dir = core.sysp(cfg["images_path"])
    already = cfg["exists"] and (img_dir / "system.img").is_file() and (img_dir / "vendor.img").is_file()
    if not already or force_init:
        init_cmd = ["waydroid", "init", "-s", plan["system_type"]]
        if force_init:
            init_cmd.append("-f")
        if subprocess.call(init_cmd) != 0:
            return fail(f"waydroid init -s {plan['system_type']} failed.", 5)

    # 5. Enable container service and configure native multi-window Wayland properties
    subprocess.call(["systemctl", "enable", "--now", core.WAYDROID_SERVICE])
    subprocess.call(["waydroid", "prop", "set", "persist.waydroid.multi_windows", "true"])
    subprocess.call(["waydroid", "prop", "set", "persist.waydroid.uevent", "true"])

    out(f"Android runtime ready ({plan['system_type']}, native multi-window enabled).")
    return 0


# --------------------------------------------------------------------------- session lifecycle

def ensure_session_running(wait_secs: float = 20.0) -> None:
    """Start the Waydroid container & user session cleanly if not already running."""
    wd = shutil.which("waydroid")
    if not wd:
        raise AndroidError("Waydroid is not installed yet. Run: obuntu-android setup")

    wd_state = core._query_waydroid_status()
    if wd_state["session"] == "RUNNING":
        return

    st = core.collect_status()
    if not st["images_initialized"] and not os.environ.get("OBUNTU_TESTING"):
        raise AndroidError("Android runtime is not initialized yet. Run: obuntu-android setup")

    if st["container_service"] != "active" and shutil.which("systemctl") and not os.environ.get("OBUNTU_TESTING"):
        if os.geteuid() == 0:
            subprocess.run(["systemctl", "start", core.WAYDROID_SERVICE], capture_output=True, timeout=30)
        elif shutil.which("pkexec"):
            subprocess.run(["pkexec", "systemctl", "start", core.WAYDROID_SERVICE], capture_output=True, timeout=60)

    core.toast("Starting Android runtime…")
    log = core.state_dir() / "session.log"
    log.parent.mkdir(parents=True, exist_ok=True)
    with open(log, "a", encoding="utf-8") as lf:
        subprocess.Popen(
            [wd, "session", "start"],
            stdin=subprocess.DEVNULL,
            stdout=lf,
            stderr=lf,
            start_new_session=True,
        )

    deadline = time.monotonic() + wait_secs
    while time.monotonic() < deadline:
        if core._query_waydroid_status()["session"] == "RUNNING":
            return
        time.sleep(0.5)
    # Give waydroid app commands a chance even if status probe lagged briefly


def cmd_start() -> int:
    pol = core.load_policy()
    ok, why = core.check_policy(pol, action="start")
    if not ok:
        return fail(why, 3)
    try:
        ensure_session_running()
    except AndroidError as exc:
        return fail(str(exc), 4)
    out("Android runtime started.")
    return 0


def cmd_stop() -> int:
    wd = shutil.which("waydroid")
    if not wd:
        return fail("Waydroid is not installed.", 2)
    r = subprocess.run([wd, "session", "stop"], capture_output=True, text=True, timeout=30)
    if r.returncode != 0:
        return fail((r.stderr or r.stdout or "Could not stop Waydroid session.").strip(), 5)
    out("Android runtime stopped.")
    return 0


# --------------------------------------------------------------------------- install / list / launch / remove

def cmd_install(apk_arg: str, as_json: bool = False) -> int:
    pol = core.load_policy()
    ok, why = core.check_policy(pol, action="install")
    if not ok:
        return fail(why, 3)

    try:
        meta = core.validate_apk(apk_arg)
    except AndroidError as exc:
        return fail(str(exc), 2)

    wd = shutil.which("waydroid")
    if not wd:
        return fail("Waydroid is not installed yet. Run: obuntu-android setup", 4)

    try:
        ensure_session_running()
    except AndroidError as exc:
        return fail(str(exc), 4)

    before = {a["package"]: a for a in core.query_live_apps()}
    r = subprocess.run([wd, "app", "install", meta["path"]], capture_output=True, text=True, timeout=300)
    if r.returncode != 0:
        detail = (r.stderr or r.stdout or "waydroid app install failed.").strip()
        return fail(f"Could not install {meta['filename']}: {detail}", 5)

    after_list = core.query_live_apps()
    after = {a["package"]: a for a in after_list}
    new_pkgs = [p for p in after if p not in before]

    installed_pkg = ""
    installed_name = meta["suggested_name"]
    if len(new_pkgs) == 1:
        installed_pkg = new_pkgs[0]
        installed_name = after[installed_pkg]["name"]
    elif new_pkgs:
        # Pick the best match against the APK filename stem
        stem_norm = "".join(c for c in meta["suggested_name"].lower() if c.isalnum())
        new_pkgs.sort(
            key=lambda p: (
                stem_norm in "".join(c for c in after[p]["name"].lower() if c.isalnum())
                or stem_norm in p.lower(),
                p,
            ),
            reverse=True,
        )
        installed_pkg = new_pkgs[0]
        installed_name = after[installed_pkg]["name"]
    else:
        # Re-install / upgrade of an already-installed package: match by suggested name
        stem_norm = "".join(c for c in meta["suggested_name"].lower() if c.isalnum())
        for p, info in after.items():
            if stem_norm and (stem_norm in p.lower() or stem_norm in info["name"].lower()):
                installed_pkg = p
                installed_name = info["name"]
                break

    desktop_path = ""
    if installed_pkg:
        # Check package-level enterprise allow/block policy if configured
        pkg_ok, pkg_why = core.check_policy(pol, action="install", package=installed_pkg)
        if not pkg_ok:
            subprocess.run([wd, "app", "remove", installed_pkg], capture_output=True, timeout=60)
            return fail(pkg_why, 3)

        icon = core.find_waydroid_icon(installed_pkg)
        if not icon and meta["icon_member"]:
            icon = core.extract_apk_icon(pathlib.Path(meta["path"]), meta["icon_member"], installed_pkg)

        apps = core.load_apps()
        record = {
            "package": installed_pkg,
            "name": installed_name,
            "icon": icon,
            "apk": meta["filename"],
            "installed": int(core.now()),
        }
        apps[installed_pkg] = record
        core.save_apps(apps)
        desktop_path = str(core.write_entry(record, icon))

    result = {
        "ok": True,
        "package": installed_pkg,
        "name": installed_name,
        "apk": meta["path"],
        "desktop_file": desktop_path,
    }
    if as_json:
        out(json.dumps(result, indent=2))
    else:
        if installed_pkg:
            out(f"Installed {installed_name} ({installed_pkg}). Find it in Super+Space or the Dock.")
        else:
            out(f"Installed {meta['filename']} into Android runtime.")
    return 0


def cmd_install_file(apk_arg: str) -> int:
    """GUI double-click handler for .apk files (uses obuntu-form / progress notifications, never a raw terminal)."""
    pol = core.load_policy()
    ok, why = core.check_policy(pol, action="install")
    if not ok:
        error_dialog("Android apps disabled", why)
        return 3

    try:
        meta = core.validate_apk(apk_arg)
    except AndroidError as exc:
        error_dialog("Invalid Android app (.apk)", str(exc))
        return 2

    size_mb = max(0.1, meta["size"] / (1024 * 1024))
    st = core.collect_status(live=False)
    if not st["waydroid_installed"] or not st["images_initialized"]:
        if not confirm(
            "Set up Android apps?",
            f"To install {meta['filename']} ({size_mb:.1f} MB), Obuntu first needs to set up the optional "
            "Android runtime (Waydroid Vanilla — zero Google telemetry, native Wayland windows).\n\n"
            "Set up the Android runtime and install this app now?",
            "Set up & Install",
        ):
            return 0
        if shutil.which("obuntu-task"):
            cmd = f"obuntu-android setup && obuntu-android install {shlex.quote(meta['path'])}"
            return subprocess.call(["obuntu-task", f"Installing {meta['suggested_name']}", cmd])
        core.toast(f"Setting up Android runtime for {meta['suggested_name']}…")
        if cmd_setup(gapps=False) != 0:
            error_dialog("Android setup failed", "Could not finish setting up the Android runtime.")
            return 5
    else:
        if not confirm(
            "Install Android App",
            f"Install {meta['filename']} ({size_mb:.1f} MB) as a native Obuntu window?\n\n"
            "Only install APK files from sources you trust.",
            "Install",
        ):
            return 0

    if shutil.which("obuntu-task"):
        return subprocess.call(
            ["obuntu-task", f"Installing {meta['suggested_name']}", f"obuntu-android install {shlex.quote(meta['path'])}"]
        )

    core.toast(f"Installing {meta['suggested_name']}…")
    rc = cmd_install(meta["path"], as_json=False)
    if rc == 0:
        core.toast(f"Installed {meta['suggested_name']}. Find it in Super+Space.")
    else:
        error_dialog("Install failed", f"Could not install {meta['filename']}.")
    return rc


def cmd_list(as_json: bool) -> int:
    tracked = core.load_apps()
    live = {a["package"]: a for a in core.query_live_apps()}
    merged: dict[str, dict] = {}
    for pkg, info in live.items():
        merged[pkg] = {
            "package": pkg,
            "name": info.get("name") or pkg,
            "icon": core.find_waydroid_icon(pkg),
            "source": "waydroid",
        }
    for pkg, rec in tracked.items():
        merged[pkg] = {
            "package": pkg,
            "name": rec.get("name") or merged.get(pkg, {}).get("name") or pkg,
            "icon": rec.get("icon") or merged.get(pkg, {}).get("icon") or "",
            "source": "obuntu",
            "desktop_file": str(core.applications_dir() / f"{core.entry_name(pkg)}.desktop"),
        }
    rows = sorted(merged.values(), key=lambda x: (x["name"].lower(), x["package"]))
    if as_json:
        out(json.dumps(rows, indent=2))
    else:
        if not rows:
            out("No Android apps installed yet. Install one with: obuntu-android install /path/to/app.apk")
        for r in rows:
            out(f"{r['package']:40} {r['name']}")
    return 0


def cmd_launch(pkg: str) -> int:
    if not core.validate_package_name(pkg):
        return fail(f"Invalid Android package name: {pkg!r}", 2)
    pol = core.load_policy()
    ok, why = core.check_policy(pol, action="launch", package=pkg)
    if not ok:
        core.say_error("Android app blocked", why)
        return 3
    wd = shutil.which("waydroid")
    if not wd:
        core.say_error("Android runtime missing", "Run obuntu-android setup first.")
        return 4
    try:
        ensure_session_running()
    except AndroidError as exc:
        core.say_error("Could not start Android runtime", str(exc))
        return 4
    tracked = core.load_apps()
    label = tracked.get(pkg, {}).get("name") or pkg.rsplit(".", 1)[-1]
    core.toast(f"Starting {label}…", tag=f"obuntu-android-{core.pkg_slug(pkg)}")
    return subprocess.call([wd, "app", "launch", pkg])


def cmd_remove(pkg: str) -> int:
    if not core.validate_package_name(pkg):
        return fail(f"Invalid Android package name: {pkg!r}", 2)
    wd = shutil.which("waydroid")
    if wd:
        r = subprocess.run([wd, "app", "remove", pkg], capture_output=True, text=True, timeout=60)
        if r.returncode != 0:
            # Continue removing local launcher/tracking entries if Waydroid wasn't running
            pass
    core.remove_entry(pkg)
    apps = core.load_apps()
    apps.pop(pkg, None)
    core.save_apps(apps)
    out(f"Removed Android app {pkg}.")
    return 0


def cmd_remove_all(system: bool = False) -> int:
    wd = shutil.which("waydroid")
    if wd:
        subprocess.run([wd, "session", "stop"], capture_output=True, timeout=30)

    # Remove all Obuntu & Waydroid user desktop entries and icons
    apps_dir = core.applications_dir()
    if apps_dir.is_dir():
        for f in list(apps_dir.glob("obuntu-android-*.desktop")) + list(apps_dir.glob("waydroid.*.desktop")):
            f.unlink(missing_ok=True)
    if core.icons_dir().is_dir():
        for png in core.icons_dir().glob("*/apps/obuntu-android-*.png"):
            png.unlink(missing_ok=True)

    for d in (core.data_dir(), core.config_dir(), core.cache_dir(), core.state_dir(), core.waydroid_user_dir()):
        shutil.rmtree(d, ignore_errors=True)

    core.refresh_desktop_db()

    if system:
        if os.geteuid() == 0:
            return root_remove_system()
        if shutil.which("pkexec"):
            return subprocess.call(["pkexec", SELF, "root-remove-system"])
        return fail("pkexec is required to remove system Waydroid files.", 2)

    out("Removed all Android apps, launcher entries, and user data without touching the base OS.")
    return 0


def root_remove_system() -> int:
    if os.geteuid() != 0 and not os.environ.get("OBUNTU_ANDROID_ALLOW_NONROOT_TEST"):
        return fail("Not allowed: root privileges required.", 2)
    if shutil.which("systemctl"):
        subprocess.run(["systemctl", "disable", "--now", core.WAYDROID_SERVICE], capture_output=True, timeout=30)
    shutil.rmtree(core.sysp(core.WAYDROID_VAR_DIR), ignore_errors=True)
    for rel in (core.MODULES_LOAD_CONF, core.MODPROBE_CONF, core.APT_SOURCES_FILE, core.APT_KEYRING_FILE):
        core.sysp(rel).unlink(missing_ok=True)
    out("Removed Android runtime system configuration, Waydroid images, and APT repository.")
    return 0


# --------------------------------------------------------------------------- GUI hub (Super+Space -> Apps -> Android apps)

# --------------------------------------------------------------------------- optional Android app stores

def cmd_store_list(as_json: bool = False) -> int:
    pol = core.load_policy()
    stores = store.load_stores()
    installed = core.load_apps()
    rows = []
    for sid, entry in stores.items():
        dl = store.select_download(entry)
        allowed, reason = core.check_policy(pol, action="install", package=entry["package"], store=True)
        rows.append(
            {
                "id": sid,
                "name": entry["name"],
                "package": entry["package"],
                "version": entry.get("version", ""),
                "description": entry.get("description", ""),
                "homepage": entry.get("homepage", ""),
                "arch": dl["arch"],
                "url": dl["url"],
                "sha256": dl["sha256"],
                "size": dl.get("size"),
                "verified_by": entry.get("verified_by", ""),
                "installed": entry["package"] in installed,
                "allowed": allowed,
                "policy_reason": reason,
            }
        )
    if as_json:
        out(json.dumps({"stores": rows, "policy_allowed": pol.get("allow_android_stores", True)}, indent=2))
        return 0
    if not rows:
        out("No optional Android app stores are configured.")
        return 0
    out("Optional Android app stores (official APKs, pinned by SHA-256):")
    for r in rows:
        tag = " [installed]" if r["installed"] else (" [blocked by policy]" if not r["allowed"] else "")
        out(f"  {r['id']:12s} {r['name']} {r['version']}{tag}")
        out(f"               {r['description']}")
    out("")
    out("Install one with: obuntu-android store install <fdroid|aurora|obtainium>")
    return 0


def cmd_store_install(store_id: str, dry_run: bool = False, as_json: bool = False) -> int:
    stores = store.load_stores()
    entry = stores.get(store_id.strip().lower())
    if not entry:
        known = ", ".join(sorted(stores.keys())) or "none"
        return fail(f"Unknown Android store '{store_id}'. Available stores: {known}", 2)
    pol = core.load_policy()
    ok, why = core.check_policy(pol, action="install", package=entry["package"], store=True)
    if not ok:
        if as_json:
            out(json.dumps({"ok": False, "error": why}, indent=2))
        else:
            fail(why, 3)
        return 3
    dl = store.select_download(entry)
    plan = {
        "ok": True,
        "dry_run": dry_run,
        "id": entry["id"],
        "name": entry["name"],
        "package": entry["package"],
        "version": entry.get("version", ""),
        "arch": dl["arch"],
        "url": dl["url"],
        "sha256": dl["sha256"],
        "size": dl.get("size"),
    }
    if dry_run:
        if as_json:
            out(json.dumps(plan, indent=2))
        else:
            out(f"Dry run: would download and install {entry['name']} {entry.get('version', '')} ({entry['package']})")
            out(f"  URL:    {dl['url']}")
            out(f"  Arch:   {dl['arch']}")
            out(f"  SHA256: {dl['sha256']}")
        return 0

    if not as_json:
        out(f"Downloading {entry['name']} {entry.get('version', '')} (SHA-256 verified)...")
    apk_path = store.download_verified(entry)
    return cmd_install(str(apk_path), as_json=as_json)


def cmd_gui(page: str = "hub") -> int:
    if not os.environ.get("WAYLAND_DISPLAY") and os.environ.get("OBUNTU_ANDROID_FORM_STDIN") != "1":
        return fail("Open this from Super+Space, Apps, Android apps. (Command line: obuntu-android --help)", 2)

    if page == "hub":
        act = pick(
            "Android apps",
            "Run native Android .apk apps directly on Ubuntu's kernel as native Wayland windows via Waydroid.",
            [
                {"value": "store", "label": "Install an Android app store (optional)"},
                {"value": "install", "label": "Install an Android .apk file"},
                {"value": "apps", "label": "Open an installed Android app"},
                {"value": "setup", "label": "Set up Android runtime (Waydroid)"},
                {"value": "start", "label": "Start Android runtime"},
                {"value": "stop", "label": "Stop Android runtime"},
                {"value": "doctor", "label": "Check Android apps (diagnostics)"},
                {"value": "remove", "label": "Remove Android apps / runtime"},
            ],
        )
        return cmd_gui(act) if act else 0

    if page == "store":
        pol = core.load_policy()
        ok, why = core.check_policy(pol, action="install", store=True)
        if not ok:
            error_dialog("Android app stores disabled", why)
            return 3
        stores = store.load_stores()
        installed = core.load_apps()
        opts = []
        for sid, entry in stores.items():
            allowed, _ = core.check_policy(pol, action="install", package=entry["package"], store=True)
            if not allowed:
                continue
            status_tag = " (installed)" if entry["package"] in installed else ""
            opts.append(
                {
                    "value": sid,
                    "label": f"{entry['name']} {entry.get('version', '')}{status_tag}".strip(),
                    "hint": entry.get("description", ""),
                }
            )
        if not opts:
            info_dialog("No Android stores available", "No optional Android app stores are allowed or configured.")
            return 0
        chosen = pick(
            "Install an Android app store",
            "Optional open-source stores that work on Vanilla Waydroid (zero Google account needed). Every APK is verified by SHA-256.",
            opts,
            "Install",
        )
        if not chosen:
            return 0
        st = core.collect_status(live=False)
        store_name = stores[chosen]["name"]
        if not st["waydroid_installed"] or not st["images_initialized"]:
            if not confirm(
                "Set up Android apps?",
                f"To install {store_name}, Obuntu first needs to set up the optional Android runtime "
                "(Waydroid Vanilla — zero Google telemetry, native Wayland windows).\n\n"
                "Set up the Android runtime and install this store now?",
                "Set up & Install",
            ):
                return 0
            if shutil.which("obuntu-task"):
                cmd = f"obuntu-android setup && obuntu-android store install {shlex.quote(chosen)}"
                return subprocess.call(["obuntu-task", f"Installing {store_name}", cmd])
            if cmd_setup(gapps=False) != 0:
                error_dialog("Android setup failed", "Could not finish setting up the Android runtime.")
                return 5
        if shutil.which("obuntu-task"):
            return subprocess.call(
                ["obuntu-task", f"Installing {store_name}", f"obuntu-android store install {shlex.quote(chosen)}"]
            )
        return cmd_store_install(chosen)

    if page == "install":
        apk = pick_apk_file()
        return cmd_install_file(apk) if apk else 0

    if page == "apps":
        tracked = core.load_apps()
        live = {a["package"]: a for a in core.query_live_apps()}
        merged = {**live, **tracked}
        if not merged:
            info_dialog("No Android apps yet", "Install an .apk file first by double-clicking it or choosing Install an Android .apk file.")
            return 0
        opts = [{"value": p, "label": v.get("name") or p, "hint": p} for p, v in sorted(merged.items(), key=lambda kv: (kv[1].get("name") or kv[0]).lower())]
        chosen = pick("Installed Android apps", "Select an Android app to open in a native Wayland window.", opts, "Open")
        return cmd_launch(chosen) if chosen else 0

    if page == "setup":
        pol = core.load_policy()
        ok, why = core.check_policy(pol, action="setup")
        if not ok:
            error_dialog("Android apps disabled", why)
            return 3
        variant = pick(
            "Set up Android apps",
            "Choose your Android image. Vanilla is recommended for zero Google telemetry.",
            [
                {"value": "vanilla", "label": "Vanilla Android (Recommended)", "hint": "Zero Google telemetry, sideload .apk & F-Droid"},
                {"value": "gapps", "label": "Android with Google Apps (GAPPS)", "hint": "Includes Google Play Services"},
            ],
            "Set up",
        )
        if not variant:
            return 0
        flag = " --gapps" if variant == "gapps" else ""
        if shutil.which("obuntu-task"):
            return subprocess.call(["obuntu-task", "Setting up Android runtime", f"obuntu-android setup{flag}"])
        return cmd_setup(gapps=(variant == "gapps"))

    if page == "start":
        return cmd_start()

    if page == "stop":
        return cmd_stop()

    if page == "doctor":
        checks = core.build_doctor_checks(core.collect_status())
        icons = {"ok": "✔", "warn": "!", "fail": "✖", "info": "·"}
        text = "\n".join(f"{icons[c['status']]} {c['message']}" for c in checks)
        ask({"title": "Android apps: diagnostics", "text": text, "ok": "OK", "cancel": ""})
        return 0

    if page == "remove":
        tracked = core.load_apps()
        opts = [{"value": p, "label": v.get("name") or p, "hint": p} for p, v in sorted(tracked.items())]
        opts.append({"value": "__all__", "label": "Remove all Android user data & entries", "hint": "Keeps base OS untouched"})
        chosen = pick("Remove Android apps", "Choose an app to remove, or clean up all Android user data.", opts, "Remove")
        if not chosen:
            return 0
        if chosen == "__all__":
            if confirm("Remove all Android apps?", "Removes all Android launcher entries and user data without touching the base OS.", "Remove all"):
                return cmd_remove_all(system=False)
            return 0
        return cmd_remove(chosen)

    return 2


# --------------------------------------------------------------------------- entry point

HELP = """obuntu-android: native Android APK app support on Obuntu (Waydroid + Linux binderfs + Wayland multi-window).

  obuntu-android                              open the Android apps GUI hub
  obuntu-android status [--json]              show Wayland, binderfs, Waydroid, image & policy status
  obuntu-android doctor [--json]              run diagnostics with fix hints
  obuntu-android setup [--gapps] [--dry-run] [--json]
                                              configure binder_linux, official Waydroid APT repo,
                                              init VANILLA (default, zero telemetry) or GAPPS image,
                                              and enable native Wayland multi-window mode
  obuntu-android install FILE.apk [--json]    validate and install an Android .apk app
  obuntu-android install-file FILE.apk        GUI prompt & install handler for double-clicking .apk files
  obuntu-android store list [--json]          list optional open-source Android app stores (F-Droid, Aurora, Obtainium)
  obuntu-android store install ID [--dry-run] [--json]
                                              download (SHA-256 verified) and install an optional Android store
  obuntu-android list [--json]                list installed Android apps
  obuntu-android launch PACKAGE               launch an Android app as a native Wayland window
  obuntu-android remove PACKAGE               uninstall an Android app and its launcher entry
  obuntu-android start | stop                 start or stop the Waydroid session
  obuntu-android remove-all [--system]        cleanly remove user Android data/entries (and optionally system runtime)

Docs: docs/ANDROID-APPS.md
"""


def main(argv: list[str]) -> int:
    if not argv:
        return cmd_gui("hub")
    cmd, rest = argv[0], list(argv[1:])
    as_json = "--json" in rest
    rest = [a for a in rest if a != "--json"]

    def pop_flag(flag: str) -> bool:
        if flag in rest:
            rest.remove(flag)
            return True
        return False

    def pop_opt(name: str) -> str:
        if name in rest:
            idx = rest.index(name)
            val = rest[idx + 1] if idx + 1 < len(rest) else ""
            del rest[idx : idx + 2]
            return val
        return ""

    try:
        if cmd in ("-h", "--help", "help"):
            out(HELP)
            return 0
        if cmd == "status":
            return cmd_status(as_json)
        if cmd == "state":
            return cmd_state()
        if cmd == "doctor":
            return cmd_doctor(as_json)
        if cmd == "setup":
            gapps = pop_flag("--gapps")
            dry_run = pop_flag("--dry-run")
            force = pop_flag("--force")
            return cmd_setup(gapps=gapps, dry_run=dry_run, as_json=as_json, force_init=force)
        if cmd == "install" and rest:
            return cmd_install(rest[0], as_json=as_json)
        if cmd == "install-file" and rest:
            return cmd_install_file(rest[0])
        if cmd == "store":
            sub = rest[0] if rest else "list"
            sub_rest = rest[1:]
            if sub == "list":
                return cmd_store_list(as_json=as_json)
            if sub == "install" and sub_rest:
                dry_run = "--dry-run" in sub_rest
                args = [a for a in sub_rest if a != "--dry-run"]
                if args:
                    return cmd_store_install(args[0], dry_run=dry_run, as_json=as_json)
            return fail("Usage: obuntu-android store list [--json] | store install <fdroid|aurora|obtainium> [--dry-run] [--json]", 2)
        if cmd == "list":
            return cmd_list(as_json)
        if cmd == "launch" and rest:
            return cmd_launch(rest[0])
        if cmd == "remove" and rest:
            return cmd_remove(rest[0])
        if cmd == "start":
            return cmd_start()
        if cmd == "stop":
            return cmd_stop()
        if cmd == "remove-all":
            return cmd_remove_all(system=pop_flag("--system"))
        if cmd in ("gui", "open"):
            return cmd_gui(rest[0] if rest else "hub")
        if cmd == "root-setup":
            codename = pop_opt("--codename") or core.detect_ubuntu_codename()
            return root_setup(codename=codename, gapps=pop_flag("--gapps"), force_init=pop_flag("--force"))
        if cmd == "root-remove-system":
            return root_remove_system()
    except AndroidError as exc:
        return fail(str(exc), 2)
    return fail("Unknown command. See: obuntu-android --help", 2)
