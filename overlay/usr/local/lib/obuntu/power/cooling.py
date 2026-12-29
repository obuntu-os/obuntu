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

Fan mode and power mode are two separate settings: PPD is started without its platform-profile half
(sh/power-profiles-start.sh), so it only decides how the CPU trades speed for battery, and only this
file touches the fans. Where PPD can't do without that half (no CPU driver of its own) the two stay
tied, as described below.

In every mode the CPU stays below LIMIT_C: its own hardware limit (Intel's TCC offset) is lowered so it
slows itself down before it gets there, and the boost ceiling is stepped down before that is needed.

Tied: PPD only knows power-saver / balanced / performance, so "Cool" and "Balanced" share PPD's
"balanced". A small root daemon (`obuntu-cooling daemon`, obuntu-cooling.service) keeps the
chosen mode: it re-applies the platform profile after PPD or a restart reset it, and when the
person changes PPD's own profile it adopts that as the new mode (power-saver -> Quiet,
performance -> Performance) instead of overriding them. It says so: the switch is logged and
saved as "changed", and the Power panel names it. An app that only holds a profile for a while
(`powerprofilesctl launch`, a game or a benchmark) is followed for that while and never saved
as the person's choice.

Everything goes through `Env` (filesystem root + command runner) so tests use a fake sysfs.
"""
from __future__ import annotations

import dataclasses
import json
import os
import pathlib
import subprocess
import sys
import threading
import time

PLATFORM = "/sys/firmware/acpi/platform_profile"
PLATFORM_CHOICES = "/sys/firmware/acpi/platform_profile_choices"
FW_ATTR_ROOT = "/sys/class/firmware-attributes"
THERMAL = "/sys/class/thermal"
HWMON = "/sys/class/hwmon"
INTEL_MAX_PERF = "/sys/devices/system/cpu/intel_pstate/max_perf_pct"
PCI = "/sys/bus/pci/devices"
RAPL_DOMAINS = (
    "/sys/class/powercap/intel-rapl:0",
    "/sys/class/powercap/intel-rapl-mmio:0",
)
RAPL_TDP_MIN_UW = 10_000_000    # 10 W
RAPL_TDP_MAX_UW = 150_000_000   # 150 W
RAPL_PL1_RATIO = 0.82           # sustained cap vs rated TDP when BIOS locks TCC offset
LIMIT_C = 90                 # what people are promised, in every mode
HW_LIMIT_C = 88              # where the CPU itself starts slowing down: a little room below the promise
DEFAULT_MODE = "cool"        # until someone chooses, on a laptop that has a Cool profile
STATE = "/etc/obuntu/cooling.json"
BOOT_ID = "/proc/sys/kernel/random/boot_id"

# Dynamic CPU boost ceiling (intel_pstate/max_perf_pct) per cooling mode so sustained
# mixed CPU+GPU loads stay below the thermal target without killing background GPU work.
THERMAL_TARGETS = {
    "cool": {"hot": 80.0, "cool": 72.0, "floor": 35, "cap": 100},
    "balanced": {"hot": 84.0, "cool": 76.0, "floor": 35, "cap": 100},
    "quiet": {"hot": 78.0, "cool": 70.0, "floor": 35, "cap": 75},
    "performance": {"hot": 86.0, "cool": 80.0, "floor": 35, "cap": 100},
}

MODES = ("cool", "balanced", "quiet", "performance")
INFO = {
    "cool": {"label": "Cool", "text": "Fans work earlier to keep the laptop cooler. Best for long, heavy work.",
             "platform": ("cool", "balanced"), "ppd": "balanced",
             "bios": ("Cool", "Cool Mode")},
    "balanced": {"label": "Balanced", "text": "The maker's everyday setting: a mix of quiet and cool.",
                 "platform": ("balanced",), "ppd": "balanced",
                 "bios": ("Optimized", "Balanced")},
    "quiet": {"label": "Quiet", "text": "Fans stay low, so the laptop slows down sooner when it works hard.",
              "platform": ("quiet", "low-power"), "ppd": "power-saver",
              "bios": ("Quiet", "Quiet Mode")},
    "performance": {"label": "Performance", "text": "The maker's fastest and loudest setting.",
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


PPD_BUS = ["busctl", "--system", "--json=short", "get-property", "org.freedesktop.UPower.PowerProfiles",
           "/org/freedesktop/UPower/PowerProfiles", "org.freedesktop.UPower.PowerProfiles", "ActiveProfileHolds"]


def ppd_holds(env: Env) -> list[dict]:
    """Apps holding a PPD profile for now: [{"profile", "app", "reason"}]. Empty when none or unknown."""
    rc, out, _ = env.run(PPD_BUS)
    if rc != 0:
        return []
    try:
        data = json.loads(out).get("data") or []
    except (ValueError, AttributeError):
        return []
    holds = []
    for h in data if isinstance(data, list) else []:
        if not isinstance(h, dict):
            continue
        val = lambda k: str((h.get(k) or {}).get("data", "")) if isinstance(h.get(k), dict) else ""
        holds.append({"profile": val("Profile"), "app": val("ApplicationId") or "An app", "reason": val("Reason")})
    return holds


PPD_PROFILES = PPD_BUS[:-1] + ["Profiles"]


def tied(env: Env) -> bool:
    """Does PPD also switch the platform profile (the fans)? Unknown counts as yes: then nobody fights."""
    rc, out, _ = env.run(PPD_PROFILES)
    if rc != 0:
        return True
    try:
        profiles = json.loads(out).get("data") or []
        return any((p.get("PlatformDriver") or {}).get("data") == "platform_profile" for p in profiles)
    except (ValueError, AttributeError):
        return True


def _log(msg: str) -> None:
    """One line for the journal (the daemon's stderr)."""
    try:
        print("obuntu-cooling: " + msg, file=sys.stderr, flush=True)
    except OSError:
        pass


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


def tcc_offset(env: Env) -> pathlib.Path | None:
    """The file that lowers the CPU's own temperature limit (Intel), or None when this CPU has none."""
    try:
        return next(iter(sorted(env.path(PCI).glob("*/tcc_offset_degree_celsius"))), None)
    except OSError:
        return None


def tjmax(env: Env) -> int | None:
    """The CPU's highest allowed temperature as built (°C)."""
    try:
        for h in env.path(HWMON).glob("hwmon*"):
            if _read(h / "name") == "coretemp":
                for lab in h.glob("temp*_label"):
                    if _read(lab).startswith("Package"):
                        v = int(_read(lab.with_name(lab.name.replace("_label", "_crit")))) // 1000
                        return v if 80 <= v <= 125 else None
    except (OSError, ValueError):
        pass
    return None


def hw_limit(env: Env) -> int | None:
    """Where the CPU slows itself down now (°C), None when unknown."""
    f, tj = tcc_offset(env), tjmax(env)
    try:
        return tj - int(_read(f)) if f and tj else None
    except ValueError:
        return None


def _rapl_tdp_uw(dom: pathlib.Path) -> int | None:
    """Rated sustained TDP (µW) for an Intel RAPL package domain, or None when unknown/out of range."""
    try:
        tdp = int(_read(dom / "constraint_0_max_power_uw"))
    except ValueError:
        return None
    return tdp if RAPL_TDP_MIN_UW <= tdp <= RAPL_TDP_MAX_UW else None


def rapl_capped(env: Env) -> bool:
    """True when Intel RAPL package power is capped within the safe TDP envelope (BIOS-locked TCC fallback)."""
    found = False
    for rel in RAPL_DOMAINS:
        dom = env.path(rel)
        tdp = _rapl_tdp_uw(dom)
        if tdp is None:
            continue
        found = True
        pl1_cap = int(tdp * RAPL_PL1_RATIO)
        try:
            pl1 = int(_read(dom / "constraint_0_power_limit_uw"))
        except ValueError:
            return False
        if pl1 > pl1_cap:
            return False
        pl2_raw = _read(dom / "constraint_1_power_limit_uw")
        if pl2_raw:
            try:
                if int(pl2_raw) > tdp:
                    return False
            except ValueError:
                return False
    return found


def keep_rapl_limit(env: Env) -> bool:
    """Root fallback when BIOS locks TCC offset: cap RAPL PL1/PL2 to rated TDP so bursts never spike to 100 °C.
    Never raises an already-lower limit (e.g. battery or vendor Quiet mode). True when any limit was lowered."""
    changed = False
    logged_w: tuple[int, int] | None = None
    for rel in RAPL_DOMAINS:
        dom = env.path(rel)
        tdp = _rapl_tdp_uw(dom)
        if tdp is None:
            continue
        pl1_cap = int(tdp * RAPL_PL1_RATIO)
        pl1_path = dom / "constraint_0_power_limit_uw"
        pl2_path = dom / "constraint_1_power_limit_uw"
        try:
            cur_pl1 = int(_read(pl1_path))
        except ValueError:
            cur_pl1 = 0
        if cur_pl1 > pl1_cap and _write(pl1_path, str(pl1_cap)):
            changed = True
            logged_w = (round(pl1_cap / 1_000_000), round(tdp / 1_000_000))
        try:
            cur_pl2 = int(_read(pl2_path))
        except ValueError:
            cur_pl2 = 0
        if cur_pl2 > tdp and _write(pl2_path, str(tdp)):
            changed = True
            logged_w = (round(pl1_cap / 1_000_000), round(tdp / 1_000_000))
    if changed and logged_w:
        _log("CPU temperature limit is locked by BIOS; capped package power to %d W sustained / %d W burst" % logged_w)
    return changed


def keep_limit(env: Env) -> bool:
    """Root: hold the CPU's own limit at HW_LIMIT_C or lower (sleep and a restart reset it).
    Falls back to capping Intel RAPL package power when BIOS locks the TCC offset. True when changed."""
    cur, tj = hw_limit(env), tjmax(env)
    if cur is not None:
        if cur <= HW_LIMIT_C:
            return False
        if _write(tcc_offset(env), str(tj - HW_LIMIT_C)):
            now = hw_limit(env)
            if now is not None and now <= HW_LIMIT_C:
                _log("the CPU now slows itself down at %d °C (was %d °C)" % (now, cur))
                return True
    return keep_rapl_limit(env)


def thermal_step(env: Env, mode: str, raise_ok: bool = True) -> str:
    """Step intel_pstate max_perf_pct down when CPU exceeds the mode's hot threshold, recover when cool."""
    tgt = THERMAL_TARGETS.get(mode)
    if not tgt:
        return ""
    cur = cpu_perf_pct(env)
    if cur is None:
        return ""
    cap, floor = tgt["cap"], tgt["floor"]
    new = cur
    if cur > cap:
        new = cap
    else:
        cpu = temps(env).get("cpu")
        if cpu is not None:
            if cpu >= HW_LIMIT_C:
                new = min(cur, max(floor, cur - 20))
            elif cpu >= tgt["hot"]:
                new = min(cur, max(floor, cur - 10))
            elif raise_ok and cpu <= tgt["cool"] and cur < cap:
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
            "separate": bool(choices) and not tied(env),
            "limit": LIMIT_C if ((hw_limit(env) or 999) <= HW_LIMIT_C or rapl_capped(env)) else None,
            "temps": temps(env), "fans": fans(env), "cpu_perf_pct": cpu_perf_pct(env),
            "changed": _changed_note(st, mode), "held_by": _held_note(env, st, ppd, chosen)}


def _changed_note(st: dict, mode: str) -> dict | None:
    """The last switch Cooling made on its own, while it is still the live mode."""
    ch = st.get("changed")
    if not isinstance(ch, dict) or ch.get("to") != mode or ch.get("from") not in MODES:
        return None
    return {"from": ch["from"], "from_label": INFO[ch["from"]]["label"], "to": mode,
            "at": int(ch.get("at") or 0), "why": str(ch.get("why") or "power profile")}


def _held_note(env: Env, st: dict, ppd: str, chosen: str) -> dict | None:
    """An app holding the power profile for now, and the mode that comes back after."""
    if not st.get("held") or not chosen:
        return None
    holds = [h for h in ppd_holds(env) if h["profile"] == ppd]
    if not holds:
        return None
    return {"app": holds[0]["app"], "reason": holds[0]["reason"], "back_to": INFO[chosen]["label"]}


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
    st.pop("changed", None)                       # the person chose it themselves
    st.pop("held", None)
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
def sync_bios(env: Env, lower_to: str = "") -> str:
    """Root: keep the saved BIOS thermal mode true to the firmware. Only root can read it, so the panel shows the saved
    value; it was only what Obuntu last asked for, which the firmware (or a BIOS change) may not match.
    `lower_to`: the mode a power-profile change was just followed to. The BIOS follows it down (Balanced, Quiet), so it is
    not left on Performance, but it is never raised without the person choosing it in Cooling. Returns the real value."""
    fw = fw_thermal(env)
    cur = fw.get("current") or ""
    if not cur:
        return ""
    st = load_state(env)
    want = fw["values"].get(lower_to, "") if lower_to and lower_to != "performance" and not fw["admin_pw"] else ""
    if want and cur == fw["values"].get("performance") and _write(env.path(fw["dir"]) / "current_value", want):
        _log("BIOS thermal mode %s -> %s, to match %s (full effect after a restart)" % (cur, want, INFO[lower_to]["label"]))
        cur = _read(env.path(fw["dir"]) / "current_value") or want
        st.update(bios_changed=True, boot_id=boot_id(env))
    if st.get("mode") in MODES and (st.get("bios_value") != cur or want):
        if st.get("bios_value") not in (None, cur) and not want:
            _log("the BIOS thermal mode is really %s, not %s" % (cur, st["bios_value"]))
        st["bios_value"] = cur
        save_state(env, st)
    return cur


def reconcile(env: Env) -> str:
    """One daemon tick. Returns what it did: '', 'reapplied', 'adopted:<mode>', 'held:<app>' or 'perf:<pct>'."""
    keep_limit(env)
    st = load_state(env)
    mode = st.get("mode")
    if mode not in MODES and DEFAULT_MODE in platform_choices(env) and not tied(env):
        mode = st["mode"] = DEFAULT_MODE
        _log("no fan mode chosen yet: " + INFO[mode]["label"])
        save_state(env, st)
    if mode not in MODES:
        live = FROM_PLATFORM.get(platform_profile(env), "") or FROM_PPD.get(ppd_get(env), "")
        return thermal_step(env, live) if live in MODES else ""
    want = platform_for(mode, platform_choices(env))
    if want and platform_profile(env) != want:
        ppd = ppd_get(env)
        new = adopt_ppd(mode, ppd) if tied(env) else mode
        if new != mode:
            holds = [h for h in ppd_holds(env) if h["profile"] == ppd]
            if holds:                             # an app holds it for a while: follow, never save
                if st.get("held") != holds[0]["app"]:
                    _log("%s asked for %s for now (%s); %s comes back when it lets go" % (
                        holds[0]["app"], INFO[new]["label"], holds[0]["reason"] or "no reason given",
                        INFO[mode]["label"]))
                    st["held"] = holds[0]["app"]
                    save_state(env, st)
                thermal_step(env, new)
                return "held:" + holds[0]["app"]
            # the power profile itself was changed (power menu, obuntu-power, a script): follow it,
            # and say so, so a hotter laptop is never a mystery
            _log("the power profile was changed to %s outside Cooling: following it, %s -> %s" % (
                ppd, INFO[mode]["label"], INFO[new]["label"]))
            st["mode"] = new
            st["changed"] = {"from": mode, "to": new, "at": int(time.time()), "why": "power profile"}
            st.pop("held", None)
            save_state(env, st)
            sync_bios(env, lower_to=new)
            thermal_step(env, new)
            return "adopted:" + new
        if _write(env.path(PLATFORM), want):
            if st.pop("held", None):
                _log("the app let go; back to " + INFO[mode]["label"])
                save_state(env, st)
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
        next_bios = next_tick = 0.0
        while not _stopped():
            # Warm or already held back: look every 2 seconds, so heat is answered before the hardware has to.
            # The rest (fan mode) and speeding up again keep the slow pace.
            now = time.monotonic()
            if now >= next_tick:
                next_tick = now + interval
                reconcile(env)
            else:
                m = load_state(env).get("mode")
                live = FROM_PLATFORM.get(platform_profile(env), "")
                thermal_step(env, live or (m if m in MODES else "balanced"), raise_ok=False)
            if time.monotonic() >= next_bios:     # at start, then every 10 minutes
                next_bios = time.monotonic() + 600
                sync_bios(env)
            cpu = temps(env).get("cpu")
            if cpu is not None and cpu >= 80:
                wait_s = max(0.0, min(interval, 1.0))
            elif (cpu is not None and cpu >= 70) or not ((hw_limit(env) or 999) <= HW_LIMIT_C or rapl_capped(env)):
                wait_s = max(0.0, min(interval, 2.0))
            else:
                wait_s = interval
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
