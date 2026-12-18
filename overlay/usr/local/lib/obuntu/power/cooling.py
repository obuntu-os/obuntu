"""Cooling: how hard the laptop's fans work, in one setting.

Used by /usr/local/bin/obuntu-cooling (and `obuntu-power cooling`) and the Power panel.

Four choices -- Cool, Balanced, Quiet, Performance -- each mapped to
  * the ACPI platform profile (/sys/firmware/acpi/platform_profile: cool, balanced, quiet,
    performance; a laptop without "cool" falls back to "balanced"),
  * the matching power-profiles-daemon (PPD) profile, so the two never fight, and
  * where the firmware lets Linux change it, the persistent BIOS thermal mode
    (firmware-attributes: Dell ThermalManagement = Optimized/Cool/Quiet/UltraPerformance;
    think-lmi / hp-bioscfg when they expose an attribute that looks the same). Skipped when a
    BIOS administrator password guards it.

PPD only knows power-saver / balanced / performance, so "Cool" and "Balanced" share PPD's
"balanced". A small root daemon (`obuntu-cooling daemon`, obuntu-cooling.service) keeps the
chosen mode: it re-applies the platform profile after PPD or a restart reset it, and when the
person changes PPD's own profile it adopts that as the new mode (power-saver -> Quiet,
performance -> Performance) instead of overriding them.

Everything goes through `Env` (filesystem root + command runner) so tests use a fake sysfs.
"""
from __future__ import annotations

import dataclasses
import json
import os
import pathlib
import subprocess
import threading
import time

PLATFORM = "/sys/firmware/acpi/platform_profile"
PLATFORM_CHOICES = "/sys/firmware/acpi/platform_profile_choices"
FW_ATTR_ROOT = "/sys/class/firmware-attributes"
THERMAL = "/sys/class/thermal"
HWMON = "/sys/class/hwmon"
INTEL_MAX_PERF = "/sys/devices/system/cpu/intel_pstate/max_perf_pct"
STATE = "/etc/obuntu/cooling.json"
BOOT_ID = "/proc/sys/kernel/random/boot_id"

# Dynamic CPU boost ceiling (intel_pstate/max_perf_pct) per cooling mode so sustained
# mixed CPU+GPU loads stay below the thermal target without killing background GPU work.
THERMAL_TARGETS = {
    "cool": {"hot": 80.0, "cool": 72.0, "floor": 50, "cap": 100},
    "balanced": {"hot": 86.0, "cool": 78.0, "floor": 65, "cap": 100},
    "quiet": {"hot": 78.0, "cool": 70.0, "floor": 45, "cap": 75},
    "performance": {"hot": None, "cool": None, "floor": 100, "cap": 100},
}

MODES = ("cool", "balanced", "quiet", "performance")
INFO = {
    "cool": {"label": "Cool", "text": "Fans work earlier to keep the laptop cooler. Best for long, heavy work.",
             "platform": ("cool", "balanced"), "ppd": "balanced",
             "bios": ("Cool", "Cool Mode")},
    "balanced": {"label": "Balanced", "text": "The maker's everyday setting: a mix of quiet and cool.",
                 "platform": ("balanced",), "ppd": "balanced",
                 "bios": ("Optimized", "Balanced")},
    "quiet": {"label": "Quiet", "text": "Fans stay low and the laptop runs slower. It gets warmer under load.",
              "platform": ("quiet", "low-power"), "ppd": "power-saver",
              "bios": ("Quiet", "Quiet Mode")},
    "performance": {"label": "Performance", "text": "Full speed, loudest fans and the warmest laptop.",
                    "platform": ("performance",), "ppd": "performance",
                    "bios": ("UltraPerformance", "Ultra Performance", "Performance")},
}
# What each platform profile means as a cooling mode
FROM_PLATFORM = {"cool": "cool", "balanced": "balanced", "balanced-performance": "balanced",
                 "quiet": "quiet", "low-power": "quiet", "performance": "performance"}
FROM_PPD = {"power-saver": "quiet", "balanced": "balanced", "performance": "performance"}
# Firmware attribute names that mean "thermal mode" (compared lower-case, without spaces/_/-)
FW_NAMES = ("thermalmanagement", "thermalmode", "thermalpolicy", "thermalprofile")


@dataclasses.dataclass
class Env:
    """Where the system is (root="/" for real) and how commands run."""
    root: pathlib.Path = pathlib.Path("/")
    runner: object = None              # callable(argv) -> (rc, stdout, stderr)

    def path(self, p: str) -> pathlib.Path:
        return self.root / p.lstrip("/")

    def run(self, argv: list[str]) -> tuple[int, str, str]:
        if self.runner:
            return self.runner(argv)
        try:
            r = subprocess.run(argv, capture_output=True, text=True, timeout=20, env=dict(os.environ, LC_ALL="C"))
            return r.returncode, r.stdout, r.stderr
        except (OSError, subprocess.TimeoutExpired) as e:
            return 127, "", str(e)


def _read(p: pathlib.Path) -> str:
    try:
        return p.read_text().strip()
    except OSError:
        return ""


def _write(p: pathlib.Path, v: str) -> bool:
    try:
        p.write_text(v)
        return True
    except OSError:
        return False


# ---------------------------------------------------------------- platform profile + PPD
def platform_choices(env: Env) -> list[str]:
    return _read(env.path(PLATFORM_CHOICES)).split()


def platform_profile(env: Env) -> str:
    return _read(env.path(PLATFORM))


def platform_for(mode: str, choices: list[str]) -> str:
    """The platform profile this laptop has for a cooling mode ('' when it has none)."""
    for p in INFO[mode]["platform"]:
        if p in choices:
            return p
    return ""


def ppd_get(env: Env) -> str:
    rc, out, _ = env.run(["powerprofilesctl", "get"])
    return out.strip() if rc == 0 else ""


def ppd_set(env: Env, profile: str) -> bool:
    return env.run(["powerprofilesctl", "set", profile])[0] == 0


def adopt_ppd(mode: str, ppd: str) -> str:
    """Mode after PPD is on `ppd`: unchanged when that is what the mode already implies."""
    if not ppd or ppd not in FROM_PPD:
        return mode
    return mode if INFO[mode]["ppd"] == ppd else FROM_PPD[ppd]


# ---------------------------------------------------------------- firmware (BIOS) thermal mode
def _norm(n: str) -> str:
    return "".join(c for c in n.lower() if c.isalnum())


def fw_thermal(env: Env) -> dict:
    """The firmware's own thermal-mode switch, when the kernel exposes one ({} when not)."""
    root = env.path(FW_ATTR_ROOT)
    try:
        drivers = sorted(p for p in root.iterdir() if p.is_dir())
    except OSError:
        return {}
    for d in drivers:
        try:
            attrs = sorted(p for p in (d / "attributes").iterdir() if p.is_dir())
        except OSError:
            continue
        for a in attrs:
            if _norm(a.name) not in FW_NAMES:
                continue
            possible = [v.strip() for v in _read(a / "possible_values").split(";") if v.strip()]
            values = {m: next((v for v in INFO[m]["bios"] if v in possible), "") for m in MODES}
            if sum(1 for v in values.values() if v) < 2:
                continue
            return {"driver": d.name, "attr": a.name, "dir": "/" + str(a.relative_to(env.root)).lstrip("/"),
                    "values": values, "current": _read(a / "current_value"),   # root-only on some firmware
                    "admin_pw": _read(d / "authentication" / "Admin" / "is_enabled") == "1",
                    "pending_flag": _read(d / "attributes" / "pending_reboot") == "1"}
    return {}


# ---------------------------------------------------------------- sensors
def temps(env: Env) -> dict:
    """CPU package and skin (outside of the laptop) temperatures in °C, None when unknown."""
    cpu = skin = None
    try:
        zones = sorted(env.path(THERMAL).glob("thermal_zone*"))
    except OSError:
        zones = []
    for z in zones:
        t, raw = _read(z / "type"), _read(z / "temp")
        try:
            v = int(raw) / 1000.0
        except ValueError:
            continue
        if t == "x86_pkg_temp":
            cpu = v if cpu is None else max(cpu, v)
        elif t.upper() in ("TSKN", "SKIN") or t.lower().startswith("skin"):
            skin = v if skin is None else max(skin, v)
    if cpu is None:                      # no pkg zone: the CPU driver's package sensor
        try:
            hw = sorted(env.path(HWMON).glob("hwmon*"))
        except OSError:
            hw = []
        for h in hw:
            if _read(h / "name") not in ("coretemp", "k10temp"):
                continue
            for f in sorted(h.glob("temp*_input")):
                lab = _read(f.with_name(f.name.replace("_input", "_label")))
                if lab in ("Package id 0", "Tctl", "Tdie"):
                    try:
                        cpu = int(_read(f)) / 1000.0
                    except ValueError:
                        pass
    return {"cpu": cpu, "skin": skin}


def fans(env: Env) -> list[dict]:
    """Fan speeds (rpm) from hwmon (dell_smm, dell_ddv, thinkpad, ...); first sensor wins per fan number."""
    out: dict[str, dict] = {}
    try:
        hw = sorted(env.path(HWMON).glob("hwmon*"), key=lambda h: (_read(h / "name") not in ("dell_smm", "dell_ddv"), h.name))
    except OSError:
        return []
    for h in hw:
        for f in sorted(h.glob("fan*_input")):
            n = f.name[len("fan"):-len("_input")]
            if n in out:
                continue
            try:
                rpm = int(_read(f))
            except ValueError:
                continue
            lab = _read(f.with_name("fan%s_label" % n)) or "Fan %s" % n
            out[n] = {"label": lab, "rpm": rpm}
    res = [out[k] for k in sorted(out)]
    if len({f["label"] for f in res}) < len(res):          # two "CPU Fan"s tell nothing: number them
        res = [{"label": "Fan %s" % k, "rpm": out[k]["rpm"]} for k in sorted(out)]
    return res


# ---------------------------------------------------------------- state
def boot_id(env: Env) -> str:
    return _read(env.path(BOOT_ID))


def load_state(env: Env) -> dict:
    try:
        d = json.loads(_read(env.path(STATE)) or "{}")
        return d if isinstance(d, dict) else {}
    except ValueError:
        return {}


def save_state(env: Env, st: dict) -> bool:
    p = env.path(STATE)
    try:
        p.parent.mkdir(parents=True, exist_ok=True)
        tmp = p.with_name(p.name + ".tmp")
        tmp.write_text(json.dumps(st, sort_keys=True) + "\n")
        os.chmod(tmp, 0o644)
        os.replace(tmp, p)
        return True
    except OSError:
        return False


def cpu_perf_pct(env: Env) -> int | None:
    """Current intel_pstate max_perf_pct (0..100), or None when unsupported."""
    raw = _read(env.path(INTEL_MAX_PERF))
    try:
        v = int(raw)
        return v if 1 <= v <= 100 else None
    except ValueError:
        return None


def thermal_step(env: Env, mode: str) -> str:
    """Step intel_pstate max_perf_pct down when CPU exceeds the mode's hot threshold, recover when cool."""
    tgt = THERMAL_TARGETS.get(mode)
    if not tgt:
        return ""
    cur = cpu_perf_pct(env)
    if cur is None:
        return ""
    cap, floor = tgt["cap"], tgt["floor"]
    if mode == "performance":
        if cur != 100 and _write(env.path(INTEL_MAX_PERF), "100"):
            return "perf:100"
        return ""
    new = cur
    if cur > cap:
        new = cap
    else:
        cpu = temps(env).get("cpu")
        if cpu is not None:
            if tgt["hot"] is not None and cpu >= tgt["hot"]:
                new = max(floor, cur - 10)
            elif tgt["cool"] is not None and cpu <= tgt["cool"] and cur < cap:
                new = min(cap, cur + 5)
    if new != cur and _write(env.path(INTEL_MAX_PERF), str(new)):
        return f"perf:{new}"
    return ""


# ---------------------------------------------------------------- status
def status(env: Env) -> dict:
    """What the Power panel shows."""
    choices = platform_choices(env)
    plat = platform_profile(env)
    st = load_state(env)
    fw = fw_thermal(env)
    ppd = ppd_get(env)
    chosen = st.get("mode") if st.get("mode") in MODES else ""
    live = FROM_PLATFORM.get(plat, "") or FROM_PPD.get(ppd, "")
    mode = live or chosen
    options = []
    for m in MODES:
        ok = bool(platform_for(m, choices)) if choices else bool(INFO[m]["ppd"] and ppd)
        options.append({"id": m, "label": INFO[m]["label"], "text": INFO[m]["text"], "available": ok})
    cur_bios = fw.get("current") or st.get("bios_value", "")
    bios = {"present": bool(fw), "driver": fw.get("driver", ""), "attr": fw.get("attr", ""),
            "admin_pw": bool(fw.get("admin_pw")), "value": cur_bios}
    pending = bool(fw) and not fw.get("admin_pw") and (
        bool(fw.get("pending_flag")) or (bool(st.get("bios_changed")) and st.get("boot_id") == boot_id(env)))
    return {"supported": bool(choices) or bool(ppd), "mode": mode, "chosen": chosen, "platform": plat,
            "ppd": ppd, "options": options, "bios": bios, "restart": pending,
            "temps": temps(env), "fans": fans(env), "cpu_perf_pct": cpu_perf_pct(env)}


# ---------------------------------------------------------------- set
def plan(env: Env, mode: str) -> dict:
    """What `set` would change (the user half uses it to skip the password prompt when nothing needs root)."""
    if mode not in MODES:
        raise ValueError("unknown cooling mode %r (cool, balanced, quiet, performance)" % mode)
    choices = platform_choices(env)
    want_p = platform_for(mode, choices)
    st = load_state(env)
    fw = fw_thermal(env)
    want_b = "" if (not fw or fw["admin_pw"]) else fw["values"].get(mode, "")
    cur_b = fw.get("current") or ""
    bios_todo = bool(want_b) and (cur_b != want_b if cur_b else st.get("bios_value") != want_b)
    return {"mode": mode, "platform": want_p, "platform_todo": bool(want_p) and platform_profile(env) != want_p,
            "ppd": INFO[mode]["ppd"], "bios_value": want_b, "bios_todo": bios_todo,
            "bios_skipped": "BIOS administrator password" if fw and fw["admin_pw"] else "",
            "state_todo": st.get("mode") != mode,
            "needs_root": (bool(want_p) and platform_profile(env) != want_p) or bios_todo or st.get("mode") != mode}


def set_ppd(env: Env, mode: str) -> bool:
    """User half: put PPD on the mode's profile (no password needed)."""
    want = INFO[mode]["ppd"]
    cur = ppd_get(env)
    if not cur or cur == want:
        return True
    return ppd_set(env, want)


def apply_root(env: Env, mode: str) -> dict:
    """Root half: platform profile, BIOS thermal mode, saved mode. Never raises."""
    p = plan(env, mode)
    res = {"ok": True, "mode": mode, "restart": False, "notes": []}
    if p["platform"]:
        if p["platform_todo"] and not _write(env.path(PLATFORM), p["platform"]):
            res["ok"] = False
            res["notes"].append("Could not change the platform profile.")
    else:
        res["notes"].append("This laptop has no matching platform profile.")
    st = load_state(env)
    fw = fw_thermal(env)
    st["mode"] = mode
    if p["bios_skipped"]:
        res["notes"].append("The BIOS thermal mode is protected by a BIOS administrator password; it was left as it is.")
    elif p["bios_value"] and fw:
        if p["bios_todo"]:
            if _write(env.path(fw["dir"]) / "current_value", p["bios_value"]):
                st.update(bios_value=p["bios_value"], bios_changed=True, boot_id=boot_id(env))
                res["restart"] = True
            else:
                res["notes"].append("The firmware refused the new thermal mode.")
        else:
            st["bios_value"] = p["bios_value"]
    save_state(env, st)
    thermal_step(env, mode)
    res["restart"] = res["restart"] or bool(status(env)["restart"])
    return res


# ---------------------------------------------------------------- daemon: keep the mode, never fight PPD
def reconcile(env: Env) -> str:
    """One daemon tick. Returns what it did: '', 'reapplied', 'adopted:<mode>', or 'perf:<pct>'."""
    st = load_state(env)
    mode = st.get("mode")
    if mode not in MODES:
        live = FROM_PLATFORM.get(platform_profile(env), "") or FROM_PPD.get(ppd_get(env), "")
        return thermal_step(env, live) if live in MODES else ""
    want = platform_for(mode, platform_choices(env))
    if want and platform_profile(env) != want:
        new = adopt_ppd(mode, ppd_get(env))
        if new != mode:                           # the person changed PPD's profile: follow it
            st["mode"] = new
            save_state(env, st)
            thermal_step(env, new)
            return "adopted:" + new
        if _write(env.path(PLATFORM), want):
            thermal_step(env, mode)
            return "reapplied"
    return thermal_step(env, mode)


def daemon(
    env: Env | None = None,
    interval: float = 10.0,
    stop=lambda: False,
    stop_event: threading.Event | None = None,
) -> None:
    env = env or Env()

    def _stopped() -> bool:
        return bool(stop()) or (stop_event is not None and stop_event.is_set())

    try:
        while not _stopped():
            reconcile(env)
            wait_s = max(0.0, interval)
            if stop_event is not None:
                if stop_event.wait(wait_s):
                    break
            else:
                deadline = time.monotonic() + wait_s
                while not _stopped():
                    remaining = deadline - time.monotonic()
                    if remaining <= 0:
                        break
                    time.sleep(min(0.2, remaining))
    finally:
        if cpu_perf_pct(env) not in (None, 100):
            _write(env.path(INTEL_MAX_PERF), "100")
