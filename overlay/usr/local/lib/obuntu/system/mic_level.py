"""Keep my microphone level steady: a fixed hardware gain for built-in laptop microphones.

Why: WebRTC apps (Teams, Meet, Zoom... in a browser or Electron) run automatic gain control and
raise the microphone's volume. On built-in HDA codecs PipeWire maps that volume onto the codec's
hardware "Capture" amplifier (up to +30 dB) and the "Mic Boost" stages, so normal speech clips at
0 dBFS and, after the app's noise suppression, sounds muffled.

What it does (per user, on by default when the PC has a built-in microphone):
  * a WirePlumber drop-in turns on api.alsa.soft-mixer for the built-in sound card only, so every
    volume change (yours or an app's) is applied in software and never moves the hardware gain;
  * at login the card's hardware capture gain is set to a fixed, codec-appropriate level
    (no clipping at normal speaking distance) and the Mic Boost stages to 0, and playback
    Master/PCM to 100% (the software volume does the rest, as before).
Turning it off removes the drop-in and leaves a marker so it is never turned back on by itself.

Nothing here needs root. The card is found generically (PCI/platform sound card with a capture
device, not USB, not HDMI-only), never by one machine's PCI path.
"""
from __future__ import annotations

import json
import math
import os
import pathlib
import re
import shutil
import struct
import subprocess

DROPIN_NAME = "51-obuntu-mic-level.conf"


def _cfg_home() -> pathlib.Path:
    return pathlib.Path(os.environ.get("XDG_CONFIG_HOME") or (pathlib.Path.home() / ".config"))


def dropin_path() -> pathlib.Path:
    return _cfg_home() / "wireplumber" / "wireplumber.conf.d" / DROPIN_NAME


def off_marker() -> pathlib.Path:
    return _cfg_home() / "obuntu" / "mic-level-off"


ASOUND = pathlib.Path(os.environ.get("OBUNTU_ASOUND_ROOT", "/proc/asound"))
SYS_SOUND = pathlib.Path(os.environ.get("OBUNTU_SYS_SOUND_ROOT", "/sys/class/sound"))

# Hardware capture gain (dB on the codec's "Capture" control) per codec family. Realtek's
# ALC2xx/ALC1xxx laptop codecs were measured on a Dell Precision (ALC289): +9 dB gives speech
# peaks around -13 dBFS with no clipped samples. Others start from the same value, which is
# below the point where the built-in array clips on every codec family we know of.
CODEC_GAIN_DB = [
    (r"^Realtek ALC", 9.0),
    (r"^(Conexant|Synaptics) ", 6.0),
    (r"^Cirrus Logic ", 6.0),
    (r"^(IDT|Sigmatel|Tempo) ", 6.0),
    (r"^Analog Devices ", 6.0),
    (r"^VIA ", 6.0),
]
DEFAULT_GAIN_DB = 6.0


def gain_for_codec(codec: str) -> float:
    for pat, db in CODEC_GAIN_DB:
        if re.search(pat, codec or ""):
            return db
    return DEFAULT_GAIN_DB


def _read(p: pathlib.Path) -> str:
    try:
        return p.read_text(errors="replace")
    except OSError:
        return ""


def _udev_props(card_sys: pathlib.Path) -> dict[str, str]:
    """ID_PATH etc. from the udev database (no udevadm needed)."""
    props: dict[str, str] = {}
    try:
        dev = (card_sys / "dev").read_text().strip() if (card_sys / "dev").exists() else ""
    except OSError:
        dev = ""
    cands = []
    if dev:
        cands.append(pathlib.Path(os.environ.get("OBUNTU_UDEV_DATA", "/run/udev/data")) / f"c{dev}")
    for c in cands:
        for line in _read(c).splitlines():
            if line.startswith("E:") and "=" in line:
                k, v = line[2:].split("=", 1)
                props[k] = v
    if "ID_PATH" not in props and shutil.which("udevadm"):
        try:
            out = subprocess.run(["udevadm", "info", "-q", "property", "-p", str(card_sys)],
                                 capture_output=True, text=True, timeout=5).stdout
            for line in out.splitlines():
                if "=" in line:
                    k, v = line.split("=", 1)
                    props.setdefault(k, v)
        except (OSError, subprocess.SubprocessError):
            pass
    return props


def _card_name(n: int) -> str:
    """' 0 [PCH            ]: HDA-Intel - HDA Intel PCH' -> 'HDA Intel PCH'"""
    for line in _read(ASOUND / "cards").splitlines():
        m = re.match(rf"\s*{n} \[[^\]]*\]:\s*(.*)$", line)
        if m:
            return m.group(1).split(" - ", 1)[-1].strip()
    return ""


def builtin_cards() -> list[dict]:
    """Built-in sound cards that have a microphone (capture device), best first."""
    out = []
    for d in sorted(ASOUND.glob("card[0-9]*"), key=lambda p: int(p.name[4:])):
        n = int(d.name[4:])
        if not any(d.glob("pcm*c")):
            continue                                  # no capture: HDMI/DP-only, speakers only
        card_sys = SYS_SOUND / f"card{n}"
        bus = ""
        try:
            bus = pathlib.Path(os.path.realpath(card_sys / "device" / "subsystem")).name
        except OSError:
            pass
        if bus == "usb" or "usb" in _read(d / "id").lower():
            continue                                  # headsets and webcams keep their own levels
        if bus and bus not in ("pci", "platform", "acpi", "soundwire"):
            continue
        codec = ""
        for c in sorted(d.glob("codec#*")):
            m = re.search(r"^Codec:\s*(.+)$", _read(c), re.M)
            if m and "hdmi" not in m.group(1).lower():
                codec = m.group(1).strip()
                break
        props = _udev_props(card_sys)
        id_path = props.get("ID_PATH", "")
        out.append({
            "card": n,
            "id": _read(d / "id").strip(),
            "name": _card_name(n),
            "bus": bus or "unknown",
            "codec": codec,
            "id_path": id_path,
            "device_name": ("alsa_card." + re.sub(r"[^A-Za-z0-9._-]", "_", id_path)) if id_path else "",
            "gain_db": gain_for_codec(codec),
        })
    out.sort(key=lambda c: (0 if c["codec"] else 1, c["card"]))
    return out


def render_dropin(cards: list[dict]) -> str:
    matches = []
    for c in cards:
        if c["id_path"]:
            matches.append(f'          {{ device.bus-path = "{c["id_path"]}" }}')
            matches.append(f'          {{ device.name = "{c["device_name"]}" }}')
        else:
            matches.append(f'          {{ api.alsa.card = "{c["card"]}" }}')
    names = ", ".join(f'{c["codec"] or c["id"]} (card {c["card"]})' for c in cards)
    return (
        "# Obuntu: keep my microphone level steady (obuntu-mic-level; Sound settings).\n"
        f"# Built-in sound card: {names}.\n"
        "# Software volume only on this card, so apps' automatic gain control can never push the\n"
        "# codec's hardware Capture/Mic Boost into clipping. The hardware gain is set once at\n"
        "# login (obuntu-mic-level apply). Turn off: obuntu-mic-level off.\n"
        "monitor.alsa.rules = [\n"
        "  {\n"
        "    matches = [\n" + "\n".join(matches) + "\n"
        "    ]\n"
        "    actions = {\n"
        "      update-props = {\n"
        "        api.alsa.soft-mixer = true\n"
        "      }\n"
        "    }\n"
        "  }\n"
        "]\n"
    )


def enabled() -> bool:
    return not off_marker().exists()


# ------------------------------------------------------------------ amixer
def _amixer(card: int, *args: str) -> subprocess.CompletedProcess:
    return subprocess.run(["amixer", "-q", "-c", str(card), *args], capture_output=True, text=True, timeout=10)


def simple_controls(card: int) -> list[str]:
    try:
        out = subprocess.run(["amixer", "-c", str(card), "scontrols"], capture_output=True, text=True,
                             timeout=10).stdout
    except (OSError, subprocess.SubprocessError):
        return []
    return [n if i == "0" else f"{n},{i}" for n, i in re.findall(r"Simple mixer control '([^']+)',(\d+)", out)]


def plan_hardware(card: dict, controls: list[str]) -> list[list[str]]:
    """amixer sset arguments that fix the hardware gain (pure, for tests)."""
    steps = []
    for c in controls:
        base = c.split(",")[0]
        low = base.lower()
        if low == "capture":
            steps.append([c, f"{card['gain_db']:g}dB", "cap"])
        elif "boost" in low and ("mic" in low or "capture" in low):
            steps.append([c, "0"])
        elif low in ("master", "pcm"):
            steps.append([c, "100%"])
    return steps


def apply_hardware(card: dict) -> list[str]:
    done = []
    if not shutil.which("amixer"):
        return done
    for args in plan_hardware(card, simple_controls(card["card"])):
        if _amixer(card["card"], "sset", *args).returncode == 0:
            done.append(" ".join(args))
    return done


# ------------------------------------------------------------------ on / off / apply
def write_dropin(cards: list[dict]) -> bool:
    """Write the drop-in; True when its content changed."""
    p = dropin_path()
    text = render_dropin(cards)
    if p.exists() and p.read_text(errors="replace") == text:
        return False
    p.parent.mkdir(parents=True, exist_ok=True)
    tmp = p.with_suffix(".tmp")
    tmp.write_text(text)
    tmp.replace(p)
    return True


def restart_wireplumber() -> None:
    subprocess.run(["systemctl", "--user", "try-restart", "wireplumber.service"],
                   capture_output=True, timeout=30)


def turn_on() -> dict:
    off_marker().unlink(missing_ok=True)
    cards = builtin_cards()
    if not cards:
        return {"ok": False, "enabled": True, "text": "No built-in microphone found; nothing to do."}
    changed = write_dropin(cards)
    if changed:
        restart_wireplumber()
    done = apply_hardware(cards[0])
    return {"ok": True, "enabled": True, "card": cards[0], "hardware": done,
            "text": "Your microphone level stays steady: apps can no longer push it into clipping."}


def turn_off() -> dict:
    m = off_marker()
    m.parent.mkdir(parents=True, exist_ok=True)
    m.touch()
    had = dropin_path().exists()
    dropin_path().unlink(missing_ok=True)
    if had:
        restart_wireplumber()
    return {"ok": True, "enabled": False,
            "text": "Off: the system and apps control the microphone's hardware gain again."}


def apply_login() -> dict:
    """Login hook: keep the drop-in current and set the hardware gain. Never turns itself on
    after the user turned it off."""
    if not enabled():
        return {"ok": True, "enabled": False, "text": "off"}
    cards = builtin_cards()
    if not cards:
        return {"ok": True, "enabled": True, "text": "no built-in microphone"}
    if write_dropin(cards):
        restart_wireplumber()
    return {"ok": True, "enabled": True, "card": cards[0], "hardware": apply_hardware(cards[0])}


def status() -> dict:
    cards = builtin_cards()
    return {"enabled": enabled(), "active": dropin_path().exists(), "available": bool(cards),
            "cards": cards, "dropin": str(dropin_path())}


# ------------------------------------------------------------------ level meter
def analyse(samples: bytes, clip_at: int = 32767) -> dict:
    """Peak/RMS in dBFS and clipped-sample count of signed 16-bit little-endian mono audio."""
    n = len(samples) // 2
    if n == 0:
        return {"peak_db": -120.0, "rms_db": -120.0, "clipped": 0, "samples": 0}
    vals = struct.unpack(f"<{n}h", samples[: n * 2])
    peak = max(abs(v) for v in vals)
    rms = math.sqrt(sum(v * v for v in vals) / n)
    db = (lambda x: round(20 * math.log10(x / 32768.0), 1) if x > 0 else -120.0)
    clipped = sum(1 for v in vals if v >= clip_at or v <= -clip_at - 1)
    return {"peak_db": db(peak), "rms_db": db(rms), "clipped": clipped, "samples": n}


def verdict(stats: dict) -> str:
    if stats["samples"] == 0:
        return "No sound was recorded. Check that the microphone isn't muted."
    if stats["clipped"] > 0 or stats["peak_db"] >= -1.0:
        return "Too loud: your voice is clipping (it will sound distorted or muffled)."
    if stats["peak_db"] < -35:
        return "Very quiet: speak closer to the computer or raise the input volume."
    return "Good level: no clipping."


def meter(seconds: float = 5.0, rate: int = 16000, chunk_s: float = 0.1, emit=print) -> dict:
    """Record from the default microphone, print one JSON line per chunk, then a summary."""
    if shutil.which("pw-record"):
        cmd = ["pw-record", "--rate", str(rate), "--channels", "1", "--format", "s16", "-"]
    elif shutil.which("parecord"):
        cmd = ["parecord", "--raw", f"--rate={rate}", "--channels=1", "--format=s16le"]
    else:
        return {"ok": False, "text": "No recorder found (pw-record or parecord)."}
    want = int(rate * seconds) * 2
    step = max(2, int(rate * chunk_s) * 2)
    buf = bytearray()
    proc = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    try:
        while len(buf) < want:
            part = proc.stdout.read(step)
            if not part:
                break
            buf += part
            s = analyse(bytes(part))
            emit(json.dumps({"level": s["peak_db"], "rms": s["rms_db"], "clipped": s["clipped"]}))
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=3)
        except subprocess.TimeoutExpired:
            proc.kill()
    total = analyse(bytes(buf))
    return {"ok": True, **total, "text": verdict(total)}
