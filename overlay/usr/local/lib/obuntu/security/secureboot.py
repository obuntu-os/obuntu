"""One-click Secure Boot for Obuntu: check, prepare (machine key + signed drivers),
restart to enrol the key, done. Used by /usr/local/bin/obuntu-secureboot and the
Privacy & security > Secure Boot panel.

How it works (Ubuntu's own mechanism, nothing vendor-specific):
  * A Machine Owner Key (MOK) at /var/lib/shim-signed/mok/MOK.{priv,der}: the one
    Ubuntu's DKMS already uses, created if missing.
  * DKMS is told to sign with it (/etc/dkms/framework.conf.d/obuntu-secureboot.conf)
    and every DKMS driver for the running kernel (NVIDIA included) is rebuilt and signed.
  * `mokutil --import` queues the key with a one-time code (hash file, so the code
    never appears on a command line). At the next start shim's blue MOK manager asks
    for it: Enroll MOK > Continue > Yes > type the code > Reboot.
All root steps run in one pkexec call, so the password is asked once. Nothing here
ever restarts the computer by itself.

Everything goes through `Env` (filesystem root + command runner), so tests use fakes
and `--dry-run` prints the plan without running a single command.
"""
from __future__ import annotations

import dataclasses
import json
import os
import pathlib
import re
import secrets
import subprocess
import time

MOK_DIR = "/var/lib/shim-signed/mok"
MOK_PRIV = MOK_DIR + "/MOK.priv"
MOK_DER = MOK_DIR + "/MOK.der"
DKMS_CONF = "/etc/dkms/framework.conf.d/obuntu-secureboot.conf"
CODE_DIGITS = 8
# Firmware settings Linux can change itself (dell-wmi-sysman, think-lmi, hp-bioscfg, …)
FW_ATTR_ROOT = "/sys/class/firmware-attributes"
CERT_SUBJECT = "/CN=Obuntu module signing key/"
# Code signing + the kernel's "module signing only" EKU (as Ubuntu's update-secureboot-policy)
CERT_EKU = "extendedKeyUsage=codeSigning,1.3.6.1.4.1.2312.16.1.2"


@dataclasses.dataclass
class Env:
    """Where the system is (root="/" for real) and how commands run."""
    root: pathlib.Path = pathlib.Path("/")
    runner: object = None              # callable(argv, input=None) -> (rc, stdout, stderr)
    kernel: str = ""

    def path(self, p: str) -> pathlib.Path:
        return self.root / p.lstrip("/")

    def run(self, argv: list[str], input: str | None = None) -> tuple[int, str, str]:
        if self.runner:
            return self.runner(argv, input)
        try:
            r = subprocess.run(argv, input=input, capture_output=True, text=True, timeout=120,
                               env=dict(os.environ, LC_ALL="C"))
            return r.returncode, r.stdout, r.stderr
        except (OSError, subprocess.TimeoutExpired) as e:
            return 127, "", str(e)

    def kver(self) -> str:
        return self.kernel or os.uname().release


# ---------------------------------------------------------------- facts (read-only)
def sb_state(env: Env) -> dict:
    rc, out, err = env.run(["mokutil", "--sb-state"])
    text = (out + err).lower()
    return {"known": rc == 0 or "secureboot" in text, "enabled": "secureboot enabled" in text,
            "setup_mode": "setup mode" in text}


def key_state(env: Env) -> str:
    """missing | new | pending | enrolled | delete-pending"""
    der = env.path(MOK_DER)
    if not der.exists():
        return "missing"
    rc, out, err = env.run(["mokutil", "--test-key", str(der)])
    t = (out + err).lower()
    if "enrollment request" in t:
        return "pending"
    if "already enrolled" in t:
        rc2, out2, _ = env.run(["mokutil", "--list-delete"])
        fp = cert_fingerprint(env)
        if fp and fp.lower() in out2.lower().replace(":", ""):
            return "delete-pending"
        return "enrolled"
    return "new"


def cert_fingerprint(env: Env) -> str:
    rc, out, _ = env.run(["openssl", "x509", "-inform", "der", "-in", str(env.path(MOK_DER)),
                          "-noout", "-fingerprint", "-sha1"])
    m = re.search(r"=([0-9A-Fa-f:]+)", out)
    return m.group(1).replace(":", "") if rc == 0 and m else ""


def dkms_modules(env: Env) -> list[dict]:
    """DKMS drivers built for the running kernel: [{name, version, signer, nvidia}]."""
    rc, out, _ = env.run(["dkms", "status", "-k", env.kver()])
    mods = []
    if rc != 0:
        return mods
    for ln in out.splitlines():
        m = re.match(r"^([^/,\s]+)[/,]\s*([^,\s]+),\s*([^,\s]+)(?:,\s*[^:]+)?:\s*(\w+)", ln.strip())
        if not m or m.group(4) not in ("installed", "built"):
            continue
        name = m.group(1)
        mods.append({"name": name, "version": m.group(2), "signer": module_signer(env, name),
                     "nvidia": name.startswith("nvidia")})
    return mods


def module_signer(env: Env, name: str) -> str:
    rc, out, _ = env.run(["modinfo", "-k", env.kver(), "-F", "signer", name])
    return out.strip() if rc == 0 else ""


def nvidia_driver(env: Env) -> dict:
    """Is an NVIDIA kernel driver in use, where from, and is it signed?"""
    rc, out, _ = env.run(["modinfo", "-k", env.kver(), "-F", "filename", "nvidia"])
    if rc != 0 or not out.strip():
        return {"present": False}
    fn = out.strip()
    return {"present": True, "dkms": "/updates/dkms/" in fn or "/dkms/" in fn, "signer": module_signer(env, "nvidia"),
            "filename": fn}


def _read(p: pathlib.Path) -> str:
    try:
        return p.read_text().strip()
    except OSError:
        return ""


def fw_secureboot(env: Env) -> dict:
    """The firmware's own Secure Boot switch, when the kernel exposes it (no BIOS menus needed).

    Empty when there is none, or when a BIOS admin password guards it (Linux can't pass that)."""
    root = env.path(FW_ATTR_ROOT)
    try:
        drivers = sorted(p for p in root.iterdir() if p.is_dir())
    except OSError:
        return {}
    for d in drivers:
        a = d / "attributes" / "SecureBoot"
        if "Enabled" not in _read(a / "possible_values").split(";"):
            continue
        rel = "/" + str(a.relative_to(env.root)).lstrip("/")
        mode = d / "attributes" / "SecureBootMode"
        mode_ok = "DeployedMode" in _read(mode / "possible_values").split(";")
        return {"driver": d.name, "attr": rel + "/current_value",
                "mode_attr": ("/" + str(mode.relative_to(env.root)).lstrip("/") + "/current_value") if mode_ok else "",
                "admin_pw": _read(d / "authentication" / "Admin" / "is_enabled") == "1",
                "pending": _read(d / "attributes" / "pending_reboot") == "1",
                "current": _read(a / "current_value")}       # root-only on some firmware: "" as a user
    return {}


def gather(env: Env) -> dict:
    return {"uefi": env.path("/sys/firmware/efi").is_dir(), "sb": sb_state(env), "key": key_state(env),
            "has_priv": env.path(MOK_PRIV).exists() or env.path(MOK_DER).exists(),
            "dkms_conf": env.path(DKMS_CONF).exists(), "dkms": dkms_modules(env), "nvidia": nvidia_driver(env),
            "kernel": env.kver(), "fw": fw_secureboot(env)}


# ---------------------------------------------------------------- what the panel shows
def status(facts: dict, mine: dict | None = None) -> dict:
    """Panel model: state (off | restart | on), step, checklist, the one action, the code."""
    mine = mine or {}
    sb, key = facts["sb"], facts["key"]
    unsigned = [m["name"] for m in facts["dkms"] if not m["signer"]]
    nv = facts["nvidia"]
    checks = []

    if not facts["uefi"]:
        checks.append(item("firmware", "Firmware (UEFI)", "fail",
                           "This PC started in legacy BIOS mode. Secure Boot needs UEFI: switch the boot mode in the "
                           "firmware settings (this usually means reinstalling)."))
    elif sb["enabled"]:
        checks.append(item("firmware", "Firmware (UEFI)", "ok", "UEFI, Secure Boot is on."))
    elif sb["setup_mode"]:
        checks.append(item("firmware", "Firmware (UEFI)", "warn",
                           "UEFI in setup mode (no platform key). Restore the factory keys in the firmware settings."))
    else:
        fw = facts.get("fw") or {}
        if fw and (fw.get("pending") or fw.get("current") == "Enabled"):
            checks.append(item("firmware", "Firmware (UEFI)", "restart",
                               "Switched on in the firmware: it takes effect at the next restart."))
        elif fw and not fw.get("admin_pw"):
            checks.append(item("firmware", "Firmware (UEFI)", "todo",
                               "UEFI. Secure Boot is off: Obuntu can switch it on for you, no firmware menus."))
        else:
            checks.append(item("firmware", "Firmware (UEFI)", "todo",
                               "UEFI. Secure Boot is off in the firmware: turn it on there after the key is enrolled."))

    # A machine key is only needed for drivers built here (DKMS); Ubuntu signs the rest
    needs_key = bool(facts["dkms"]) or bool(nv.get("present") and nv.get("dkms"))
    key_words = {"missing": ("todo", "Not made yet: Set up makes one for this computer.") if needs_key
                 else ("na", "Not needed: every driver here is signed by Ubuntu."),
                 "new": ("todo", "Made, not enrolled yet: Set up enrols it."),
                 "pending": ("restart", "Waiting for a restart to be enrolled."),
                 "enrolled": ("ok", "Enrolled: drivers signed with it are trusted."),
                 "delete-pending": ("restart", "Will be removed at the next restart.")}
    st, words = key_words[key]
    checks.append(item("mok", "Machine key", st, words))

    if not nv.get("present"):
        checks.append(item("nvidia", "NVIDIA driver", "na", "Not used on this computer."))
    elif not nv.get("dkms") and nv.get("signer"):
        checks.append(item("nvidia", "NVIDIA driver", "ok", "Signed by Ubuntu (" + nv["signer"] + ")."))
    elif nv.get("signer") and key == "enrolled":
        checks.append(item("nvidia", "NVIDIA driver", "ok", "Built here and signed with your machine key."))
    else:
        checks.append(item("nvidia", "NVIDIA driver", "todo", "Built here; Set up signs it with your machine key."))

    others = [m for m in facts["dkms"] if not m["nvidia"]]
    if not others:
        checks.append(item("dkms", "Other DKMS drivers", "na", "None installed."))
    elif any(not m["signer"] for m in others):
        checks.append(item("dkms", "Other DKMS drivers", "todo",
                           "Set up signs: " + ", ".join(m["name"] for m in others if not m["signer"]) + "."))
    else:
        checks.append(item("dkms", "Other DKMS drivers", "ok", "All signed: " + ", ".join(m["name"] for m in others) + "."))

    ready = (key == "enrolled" or (key in ("missing", "new") and not needs_key)) and not unsigned
    if not facts["uefi"]:
        state, step, action = "off", "check", ""
    elif key in ("pending", "delete-pending"):
        state, step, action = "restart", "restart", "restart"
    elif ready and sb["enabled"]:
        state, step, action = "on", "done", "remove" if key == "enrolled" else ""
    elif ready:
        # Drivers are fine; Secure Boot itself is switched off in the firmware. Where the
        # firmware exposes its switch to Linux, flip it here (one password) instead of the menus.
        fw = facts.get("fw") or {}
        if fw and (fw.get("pending") or fw.get("current") == "Enabled"):
            state, step, action = "restart", "restart", "restart"
        elif fw and not fw.get("admin_pw"):
            state, step, action = "off", "prepare", "enable"
        else:
            state, step, action = "off", "restart", "firmware"
    else:
        state, step, action = "off", "prepare" if facts["has_priv"] or mine.get("started") else "check", "setup"
    code = mine.get("code", "") if state == "restart" else ""
    return {"state": state, "step": step, "action": action, "checks": checks, "code": code,
            "removing": key == "delete-pending", "sb_enabled": sb["enabled"], "uefi": facts["uefi"],
            "key": key, "needs_key": needs_key, "unsigned": unsigned, "kernel": facts.get("kernel", ""),
            "firmware_switch": bool(facts.get("fw")) and not (facts.get("fw") or {}).get("admin_pw"),
            "fw_pending": state == "restart" and key not in ("pending", "delete-pending")}


def item(id_: str, label: str, st: str, text: str) -> dict:
    return {"id": id_, "label": label, "status": st, "text": text}


# ---------------------------------------------------------------- the one action
def new_code() -> str:
    """A one-time code for the MOK manager: digits only (easy to type at boot)."""
    return "".join(secrets.choice("0123456789") for _ in range(CODE_DIGITS))


def hash_code(env: Env, code: str) -> str:
    """crypt(3) SHA-512 hash mokutil --hash-file accepts; the code goes in on stdin."""
    rc, out, err = env.run(["openssl", "passwd", "-6", "-stdin"], input=code + "\n")
    if rc != 0 or not out.startswith("$6$"):
        raise RuntimeError("Couldn't prepare the one-time code (openssl): " + (err or out).strip()[-200:])
    return out.strip()


def plan_setup(facts: dict, hash_file: str) -> list[dict]:
    """Root steps, in order. Each: {desc, argv} or {desc, write: (path, text, mode)}."""
    steps = []
    if facts["key"] == "missing":
        steps.append({"desc": "Make a machine key for this computer", "argv": ["install", "-d", "-m", "0700", MOK_DIR]})
        steps.append({"desc": "Make a machine key for this computer",
                      "argv": ["openssl", "req", "-new", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "36500",
                               "-subj", CERT_SUBJECT, "-addext", CERT_EKU, "-keyout", MOK_PRIV,
                               "-outform", "DER", "-out", MOK_DER]})
        steps.append({"desc": "Protect the private key", "argv": ["chmod", "0600", MOK_PRIV]})
    steps.append({"desc": "Tell DKMS to sign drivers with it",
                  "write": (DKMS_CONF, f'mok_signing_key="{MOK_PRIV}"\nmok_certificate="{MOK_DER}"\n', 0o644)})
    for m in facts["dkms"]:
        steps.append({"desc": f"Sign the {m['name']} driver",
                      "argv": ["dkms", "install", "--force", "-m", m["name"], "-v", m["version"], "-k", facts["kernel"]]})
    if facts["key"] in ("missing", "new"):
        steps.append({"desc": "Queue the key for enrolment at the next start",
                      "argv": ["mokutil", "--import", MOK_DER, "--hash-file", hash_file]})
    return steps


def plan_enable(facts: dict) -> list[dict]:
    """Switch Secure Boot on through the firmware's own settings interface (takes effect at restart)."""
    fw = facts.get("fw") or {}
    if not fw or fw.get("admin_pw"):
        return []
    steps = []
    if fw.get("mode_attr"):
        steps.append({"desc": "Set Secure Boot to enforce (deployed mode)", "sysfs": (fw["mode_attr"], "DeployedMode")})
    steps.append({"desc": "Switch Secure Boot on in the firmware", "sysfs": (fw["attr"], "Enabled")})
    return steps


def plan_remove(hash_file: str) -> list[dict]:
    return [{"desc": "Queue the key for removal at the next start",
             "argv": ["mokutil", "--delete", MOK_DER, "--hash-file", hash_file]}]


def plan_cancel(facts: dict) -> list[dict]:
    if facts["key"] == "pending":
        return [{"desc": "Cancel the waiting enrolment", "argv": ["mokutil", "--revoke-import"]}]
    if facts["key"] == "delete-pending":
        return [{"desc": "Cancel the waiting removal", "argv": ["mokutil", "--revoke-delete"]}]
    return []


def apply(env: Env, steps: list[dict], out=print) -> tuple[bool, str]:
    """Run root steps, printing 'NN% what' lines (the top-bar chip reads the %)."""
    n = len(steps)
    for i, s in enumerate(steps):
        out(f"{int(i * 100 / max(1, n))}% {s['desc']}…")
        if "sysfs" in s:                       # firmware attribute: plain write, no mkdir/chmod
            p, value = s["sysfs"]
            try:
                env.path(p).write_text(value)
            except OSError as e:
                return False, f"{s['desc']}: the firmware refused ({e.strerror or e})"
            continue
        if "write" in s:
            p, text, mode = s["write"]
            fp = env.path(p)
            try:
                fp.parent.mkdir(parents=True, exist_ok=True)
                fp.write_text(text)
                fp.chmod(mode)
            except OSError as e:
                return False, f"{s['desc']}: {e}"
            continue
        rc, o, e = env.run(s["argv"])
        if rc != 0:
            return False, f"{s['desc']} didn't work: {(e or o).strip()[-600:]}"
    out("100% Done.")
    return True, ""


def explain_plan(steps: list[dict]) -> list[dict]:
    """--dry-run: what would run, never the secrets (there are none in argv anyway)."""
    out = []
    for s in steps:
        if "sysfs" in s:
            out.append({"step": s["desc"], "firmware": s["sysfs"][0], "value": s["sysfs"][1]})
        elif "write" in s:
            out.append({"step": s["desc"], "write": s["write"][0], "text": s["write"][1]})
        else:
            out.append({"step": s["desc"], "run": " ".join(s["argv"])})
    return out


# ---------------------------------------------------------------- the user's side
def state_path() -> pathlib.Path:
    base = os.environ.get("XDG_STATE_HOME") or str(pathlib.Path.home() / ".local/state")
    return pathlib.Path(base) / "obuntu" / "secureboot.json"


def mine_load() -> dict:
    try:
        return json.loads(state_path().read_text())
    except (OSError, ValueError):
        return {}


def mine_save(d: dict):
    p = state_path()
    p.parent.mkdir(parents=True, exist_ok=True)
    tmp = p.with_suffix(".tmp")
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)   # holds the one-time code
    with os.fdopen(fd, "w") as f:
        json.dump(d, f)
    os.replace(tmp, p)


def remember_code(code: str, action: str):
    mine_save({"code": code, "action": action, "at": int(time.time()), "started": True})
