#!/usr/bin/env python3
"""obuntu-hardware check: what works on this computer, in plain words, and (only if you choose) shared.

It only looks. It never records sound or video, never turns the camera on, changes nothing and sends nothing.
Sharing opens a filled-in form on GitHub in your browser: you see every word first and press the button yourself.
The report holds the make and model, the parts (processor, graphics, Wi-Fi chip...) and whether they work.
Never: names, serial numbers, addresses (MAC, IP), networks, accounts or files.
"""
from __future__ import annotations

import argparse
import datetime
import fcntl
import json
import os
import pathlib
import re
import struct
import subprocess
import sys
import urllib.parse

SCHEMA = 1
REPO = "https://github.com/obuntu-os/obuntu"
STATUS = {"works": "Works", "partly": "Partly", "no": "Doesn't work", "untested": "Not tested", "absent": "Not in this computer"}
# id -> name. The order is the order on the website.
PARTS = {
    "graphics": "Graphics", "video": "Video playback by the graphics chip", "external_screen": "External screen", "brightness": "Screen brightness",
    "wifi": "Wi-Fi", "bluetooth": "Bluetooth", "ethernet": "Network cable", "speakers": "Speakers", "microphone": "Microphone", "camera": "Camera",
    "touchpad": "Touchpad", "touchscreen": "Touchscreen", "keyboard_light": "Keyboard light", "fingerprint": "Fingerprint reader", "battery": "Battery",
    "sleep": "Sleep and waking up", "security_chip": "Security chip (TPM)", "secure_boot": "Secure Boot", "firmware": "Firmware updates", "other": "Other parts",
}
# What only a person can tell. Asked only for parts that are there.
ASK = {
    "speakers": "Do you hear sound from the speakers?", "microphone": "Does the microphone pick up your voice?", "camera": "Does the camera show a picture?",
    "external_screen": "Does an external screen work?", "sleep": "Does it sleep and wake up again?", "touchpad": "Does the touchpad work, with two fingers too?",
    "fingerprint": "Does the fingerprint reader work?", "touchscreen": "Does the touchscreen work?",
}
ANSWERS = [("untested", "Didn't try"), ("works", "Works"), ("partly", "Partly"), ("no", "Doesn't work")]


class Machine:
    """All reading goes through here, so the tests can hand in a made-up computer."""

    def __init__(self, root: str = "/"):
        self.root = pathlib.Path(root)

    def path(self, p: str) -> pathlib.Path:
        return self.root / p.lstrip("/")

    def read(self, p: str) -> str:
        try:
            return self.path(p).read_text(errors="replace").strip()
        except OSError:
            return ""

    def glob(self, p: str) -> list[pathlib.Path]:
        return sorted(self.root.glob(p.lstrip("/")))

    def driver(self, dev: pathlib.Path) -> str:
        try:
            return os.path.basename(os.readlink(dev / "driver"))
        except OSError:
            return ""

    def run(self, *cmd: str, timeout: float = 8) -> str:
        try:
            r = subprocess.run(cmd, capture_output=True, text=True, errors="replace", timeout=timeout, stdin=subprocess.DEVNULL, env={**os.environ, "LC_ALL": "C"})
            return r.stdout
        except (OSError, subprocess.SubprocessError):
            return ""

    def camera_captures(self, dev: str) -> bool:
        """VIDIOC_QUERYCAP: asks the driver what the device is. It does not start the camera."""
        try:
            fd = os.open(self.path("/dev/" + dev), os.O_RDWR | os.O_NONBLOCK)
        except OSError:
            return False
        try:
            buf = bytearray(104)
            fcntl.ioctl(fd, 0x80685600, buf)
            caps, device_caps = struct.unpack_from("<II", buf, 84)
            return bool((device_caps if caps & 0x80000000 else caps) & 0x1)
        except OSError:
            return False
        finally:
            os.close(fd)


def clean(s: str, n: int = 90) -> str:
    """Names of parts, without anything that could identify one computer."""
    s = re.sub(r"\b(?:[0-9A-Fa-f]{2}[:-]){5}[0-9A-Fa-f]{2}\b|\b\d{1,3}(?:\.\d{1,3}){3}\b|\S+@\S+", "", s)
    s = " ".join(w for w in s.split() if not (len(w) >= 10 and sum(c.isdigit() for c in w) >= 4 and w.isalnum()))      # some makers put a serial number in a name
    s = re.sub(r"\(R\)|\(TM\)|\(tm\)|\(rev [0-9a-f]+\)|\bCorporation\b|\bInc\.?|\bCo\.,? Ltd\.?|\bSemiconductor\b", "", s)
    s = re.sub(r"[^\w .,+()/&\[\]-]", "", s)
    return re.sub(r"\s+", " ", s).strip(" .,-")[:n]


JUNK = {"", "to be filled by oem", "system product name", "system manufacturer", "default string", "not applicable", "none", "o.e.m", "oem", "system version"}


def pci(m: Machine) -> dict[str, dict]:
    """lspci -vmmnnk -D as {slot: {class, name, driver}}."""
    out = {}
    for block in m.run("lspci", "-vmmnnk", "-D").split("\n\n"):
        f = dict(x.split(":\t", 1) for x in block.splitlines() if ":\t" in x)
        c = re.search(r"\[([0-9a-f]{4})\]$", f.get("Class", ""))
        if c and f.get("Slot"):
            strip = lambda s: re.sub(r"\s*\[[0-9a-f]{4}\]$", "", s)
            out[f["Slot"]] = {"class": c[1], "name": clean(f"{strip(f.get('Vendor', ''))} {strip(f.get('Device', ''))}"), "driver": f.get("Driver", "")}
    return out


def usb(m: Machine) -> list[dict]:
    """USB parts inside or on the computer: product name, and per interface its class and driver."""
    out = []
    for d in m.glob("/sys/bus/usb/devices/*"):
        base = f"/sys/bus/usb/devices/{d.name}"
        if ":" in d.name or m.read(base + "/bDeviceClass") in ("", "09"):
            continue
        ifs = [(m.read(f"{base}/{i.name}/bInterfaceClass"), m.driver(i)) for i in m.glob(f"{base}/{d.name}:*")]
        out.append({"name": clean(m.read(base + "/product").replace("_", " "), 60) or "a USB part", "ifs": ifs})
    return out


def part(status: str, note: str = "", chip: str = "", driver: str = "") -> dict:
    return {k: v for k, v in (("status", status), ("note", note), ("chip", chip), ("driver", driver)) if v}


def check(m: Machine) -> dict:
    dev, parts, plugged = pci(m), {}, usb(m)
    of = lambda *cls: [d for d in dev.values() if d["class"] in cls]

    gpus = of("0300", "0302", "0380")
    cards = [c for c in m.glob("/sys/class/drm/card*") if re.fullmatch(r"card\d+", c.name)]
    bare = [g for g in gpus if not g["driver"]]
    soft = "llvmpipe" in m.run("eglinfo", "-B")
    if gpus or cards:
        parts["graphics"] = part("no" if bare and len(bare) == len(gpus) or not cards else "partly" if bare or soft else "works",
                                 f"{bare[0]['name']} has no driver" if bare else "Drawn by the processor instead of the graphics chip" if soft else "", " + ".join(g["name"] for g in gpus), " + ".join(sorted({g["driver"] for g in gpus if g["driver"]})))
    prof = m.run("vainfo", "--display", "drm") or m.run("vainfo")
    codecs = [n for n, k in (("H.264", "H264"), ("HEVC", "HEVC"), ("VP9", "VP9"), ("AV1", "AV1")) if re.search(rf"VAProfile{k}\w*\s*:\s*VAEntrypointVLD", prof)]
    if gpus:
        parts["video"] = part("works" if codecs else "untested", ", ".join(codecs) if codecs else "The driver lists no video formats")

    connected = [c.parent.name for c in m.glob("/sys/class/drm/card*-*/status") if m.read(str(c.relative_to(m.root))) == "connected"]
    outside = [c for c in connected if not re.search(r"-(eDP|LVDS|DSI)-", c)]
    laptop = m.read("/sys/class/dmi/id/chassis_type") in ("8", "9", "10", "14", "30", "31", "32")
    if m.glob("/sys/class/drm/card*-*"):
        parts["external_screen"] = part("works", "Connected right now") if outside else part("untested")
    if laptop:
        parts["brightness"] = part("works") if m.glob("/sys/class/backlight/*") else part("no", "No brightness control found")

    wifi = [i for i in m.glob("/sys/class/net/*") if (i / "wireless").exists() or (i / "phy80211").exists()]
    chips = of("0280")
    if wifi:
        w = next((i for i in wifi if m.read(f"/sys/class/net/{i.name}/operstate") == "up"), wifi[0])
        up, seen = m.read(f"/sys/class/net/{w.name}/operstate") == "up", bool(m.run("nmcli", "-t", "-f", "SIGNAL", "device", "wifi", "list", "--rescan", "no").strip())
        parts["wifi"] = part("works" if up or seen else "untested", "Connected" if up else "Finds networks" if seen else "No networks in sight, or it is switched off", chips[0]["name"] if chips else "", m.driver(w / "device"))
    elif chips:
        parts["wifi"] = part("no", "No driver" if not chips[0]["driver"] else "The driver doesn't start it", chips[0]["name"], chips[0]["driver"])
    wired = [i for i in m.glob("/sys/class/net/*") if (i / "device").exists() and i not in wifi and m.read(f"/sys/class/net/{i.name}/type") == "1"]
    cable = of("0200")
    if wired:
        up = any(m.read(f"/sys/class/net/{i.name}/carrier") == "1" for i in wired)
        parts["ethernet"] = part("works" if up else "untested", "Connected" if up else "No cable in it now", cable[0]["name"] if cable else "", m.driver(wired[0] / "device"))
    elif cable:
        parts["ethernet"] = part("no", "No driver" if not cable[0]["driver"] else "The driver doesn't start it", cable[0]["name"], cable[0]["driver"])

    if m.glob("/sys/class/bluetooth/hci*"):
        show = m.run("bluetoothctl", "show")
        parts["bluetooth"] = part("works", "On") if "Powered: yes" in show else part("untested", "Found, switched off now")

    sinks = [x for x in m.run("pactl", "list", "short", "sinks").splitlines() if "auto_null" not in x]
    sources = [x for x in m.run("pactl", "list", "short", "sources").splitlines() if ".monitor" not in x and "auto_null" not in x]
    audio = of("0401", "0403", "0480")
    if sinks or audio:
        named = next((a for a in audio if not re.search("NVIDIA|AMD.*HDMI", a["name"])), audio[0] if audio else {"name": "", "driver": ""})
        parts["speakers"] = part("untested" if sinks else "no", "" if sinks else "No sound output found", named["name"], named["driver"])
        parts["microphone"] = part("untested") if sources else part("no", "No microphone found") if laptop else None
    cams = [d.name for d in m.glob("/dev/video*") if m.camera_captures(d.name)]
    if cams:
        parts["camera"] = part("untested", "", "", m.driver(m.path(f"/sys/class/video4linux/{cams[0]}/device")))
    elif eye := next((u for u in plugged if any(c == "0e" for c, _ in u["ifs"])), None):
        off = m.run("obuntu-privacy", "camera", "status").strip().startswith("off")
        parts["camera"] = part("untested", "Switched off in Obuntu's privacy settings", eye["name"]) if off else part("no", "The driver doesn't start it", eye["name"])
    names = re.findall(r'^N: Name="(.*)"', m.read("/proc/bus/input/devices"), re.M)
    if any(re.search("touchpad|trackpad|TPAD", n, re.I) for n in names):
        parts["touchpad"] = part("untested")
    if any(re.search(r"touchscreen|touch screen", n, re.I) for n in names):
        parts["touchscreen"] = part("untested")
    if m.glob("/sys/class/leds/*kbd_backlight*"):
        parts["keyboard_light"] = part("works", "Can be set from Obuntu")
    bat = [b for b in m.glob("/sys/class/power_supply/*") if m.read(f"/sys/class/power_supply/{b.name}/type") == "Battery" and m.read(f"/sys/class/power_supply/{b.name}/scope") != "Device"]
    if bat:
        limit = any((b / "charge_control_end_threshold").exists() for b in bat)
        parts["battery"] = part("works", "Charge limit can be set" if limit else "")
    if "net.reactivated.Fprint" in (fp := m.run("busctl", "--system", "call", "net.reactivated.Fprint", "/net/reactivated/Fprint/Manager", "net.reactivated.Fprint.Manager", "GetDevices")) or "/net/reactivated/Fprint/Device" in fp:
        parts["fingerprint"] = part("untested", "Found")
    modes = m.read("/sys/power/mem_sleep")
    if modes:
        parts["sleep"] = part("untested", "Kind of sleep: " + ("deep (S3)" if "[deep]" in modes else "light (S0ix)"))
    tpm = m.read("/sys/class/tpm/tpm0/tpm_version_major")
    if tpm:
        parts["security_chip"] = part("works", "TPM 2.0" if tpm == "2" else "TPM 1.2: too old for unlocking the disk")
    if m.path("/sys/firmware/efi").exists():
        sb = m.glob("/sys/firmware/efi/efivars/SecureBoot-*")
        try:
            on = bool(sb) and sb[0].read_bytes()[-1:] == b"\x01"
        except OSError:
            on = None
        parts["secure_boot"] = part("works", "On") if on else part("untested", "Off")
    try:
        fw = [d for d in json.loads(m.run("fwupdmgr", "get-devices", "--json", "--no-unreported-check", timeout=15) or "{}").get("Devices", []) if "updatable" in d.get("Flags", []) and "supported" in d.get("Flags", [])]
    except ValueError:
        fw = []
    if fw:
        parts["firmware"] = part("works", "From the maker, for " + ", ".join(dict.fromkeys(clean(d.get("Name", "a part"), 40) for d in fw[:3])))
    # anything else that is there but has no driver (bridges, memory controllers and the like never have one)
    odd = [d for d in dev.values() if not d["driver"] and d["class"][:2] in ("01", "02", "04", "07", "0c", "0d", "10", "11") and d["class"] not in ("0280", "0200", "0401", "0403", "0480", "0c05", "0700", "0780", "1180", "1101")]
    if parts.get("fingerprint") is None:                  # readers are driven by a program, so no kernel driver is normal there
        odd += [u for u in plugged if u["ifs"] and all(c == "ff" and not drv for c, drv in u["ifs"])]
    if odd:
        parts["other"] = part("partly", "No driver for " + ", ".join(dict.fromkeys(d["name"] for d in odd[:4])))
    parts = {k: parts.get(k) or part("absent") for k in PARTS if parts.get(k) or k not in ("other", "firmware")}

    dmi = lambda k: clean(m.read(f"/sys/class/dmi/id/{k}"), 60)
    maker, model = dmi("sys_vendor"), dmi("product_name")
    if maker.lower() == "lenovo" and dmi("product_version").lower() not in JUNK:        # there the model name is in another field
        model = dmi("product_version")
    if model.lower() in JUNK or maker.lower() in JUNK:
        maker, model = dmi("board_vendor"), dmi("board_name")
    model = re.sub(rf"^{re.escape(maker.split(' ')[0])}\s+", "", model, flags=re.I) if maker else model
    cpu = re.search(r"^model name\s*:\s*(.+)$", m.read("/proc/cpuinfo"), re.M)
    mem = re.search(r"^MemTotal:\s*(\d+)", m.read("/proc/meminfo"), re.M)
    ver = re.search(r'^(?:PRETTY_NAME)="?([^"\n]+)', m.read("/etc/os-release"), re.M)
    return {"schema": SCHEMA, "maker": maker or "Unknown", "model": model or "Unknown", "kind": "laptop" if laptop else "desktop",
            "processor": clean(re.sub(r"\s+CPU.*$|\s+@.*$|^\d+th Gen ", "", cpu[1])) if cpu else "", "memory_gb": round(int(mem[1]) / 1048576 / 8 + 0.2) * 8 or round(int(mem[1]) / 1048576) if mem else 0,
            "system": clean(ver[1]) if ver else "", "kernel": (re.match(r"\d+\.\d+", os.uname().release) or [""])[0], "checked": datetime.date.today().isoformat(), "parts": parts}


def summary(r: dict) -> str:
    n = {k: sum(p["status"] == k for p in r["parts"].values()) for k in STATUS}
    bits = [f"{n['works']} parts work"] + ([f"{n['partly']} partly"] if n["partly"] else []) + ([f"{n['no']} not"] if n["no"] else []) + ([f"{n['untested']} only you can judge"] if n["untested"] else [])
    return ", ".join(bits) + "."


def text(r: dict) -> str:
    out = [f"{r['maker']} {r['model']}  ({r['kind']})", ", ".join(x for x in (r["processor"], f"{r['memory_gb']} GB memory", r["system"], "Linux " + r["kernel"]) if x), ""]
    for k, p in r["parts"].items():
        if p["status"] != "absent":
            out.append(f"  {STATUS[p['status']]:<13} {PARTS[k]}" + (f": {', '.join(x for x in (p.get('note'), p.get('chip')) if x)}" if p.get("note") or p.get("chip") else ""))
    return "\n".join(out + ["", summary(r)])


def share_url(r: dict) -> str:
    q = {"template": "hardware.yml", "title": f"Hardware: {r['maker']} {r['model']}", "report": json.dumps(r, separators=(",", ":"), ensure_ascii=False)}
    return f"{REPO}/issues/new?" + urllib.parse.urlencode(q, quote_via=urllib.parse.quote)


def form(spec: dict) -> dict:
    r = subprocess.run([os.environ.get("OBUNTU_FORM", "obuntu-form"), json.dumps(spec)], capture_output=True, text=True)
    if r.returncode == 2:
        sys.exit("The Obuntu desktop is not running here. Use: obuntu-hardware check --text")
    try:
        return json.loads(r.stdout or "{}")
    except ValueError:
        return {}


def save(r: dict) -> pathlib.Path:
    d = pathlib.Path(os.environ.get("XDG_STATE_HOME") or pathlib.Path.home() / ".local/state") / "obuntu"
    d.mkdir(parents=True, exist_ok=True)
    f = d / "hardware-check.json"
    f.write_text(json.dumps(r, indent=1, ensure_ascii=False) + "\n")
    return f


def window(r: dict) -> int:
    """Results and questions in Obuntu's own form, then, if wanted, the exact report before it is shared."""
    lines = [f"{'✓' if p['status'] == 'works' else '✗' if p['status'] == 'no' else '~'}  {PARTS[k]}" + (f": {p['note']}" if p.get("note") else "") for k, p in r["parts"].items() if p["status"] in ("works", "partly", "no")]
    asked = [k for k in ASK if r["parts"].get(k, {}).get("status") == "untested"]
    a = form({"title": f"{r['maker']} {r['model']}", "icon": "computer", "text": summary(r), "ok": "Save", "cancel": "Close", "buttons": [{"id": "share", "label": "Share it…", "kind": "ghost"}],
              "fields": [{"id": "found", "type": "info", "label": "Found by itself", "value": "\n".join(lines)}] + [{"id": k, "type": "choice", "label": ASK[k], "value": "untested", "options": [{"value": v, "label": t} for v, t in ANSWERS]} for k in asked]})
    if not a.get("ok"):
        return 0
    for k in asked:
        v = (a.get("values") or {}).get(k)
        if v in ("works", "partly", "no"):
            r["parts"][k]["status"] = v
            r["parts"][k]["by"] = "person"
    f = save(r)
    if a.get("button") != "share":
        return 0
    b = form({"title": "Share this report?", "icon": "computer", "ok": "Open GitHub", "cancel": "Don't share",
              "text": "This is everything that is shared. It opens in your browser, filled in; nothing is sent until you press the button there. You need a GitHub account.",
              "fields": [{"id": "all", "type": "info", "label": "The whole report", "value": re.sub(r"^  (.*?)  +", r"\1: ", text(r), flags=re.M)}]})
    if b.get("ok"):
        subprocess.Popen(["xdg-open", share_url(r)], start_new_session=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    else:
        print(f"Saved on this computer only: {f}")
    return 0


def main(argv: list[str] | None = None) -> int:
    p = argparse.ArgumentParser(prog="obuntu-hardware check", description="What works on this computer. Changes and sends nothing.")
    g = p.add_mutually_exclusive_group()
    g.add_argument("--text", action="store_true", help="print it instead of opening the window")
    g.add_argument("--json", action="store_true", help="print the report as it would be shared")
    a = p.parse_args(argv)
    r = check(Machine())
    if a.json:
        print(json.dumps(r, indent=1, ensure_ascii=False))
    elif a.text:
        print(text(r))
    else:
        return window(r)
    return 0


if __name__ == "__main__":
    sys.exit(main())
