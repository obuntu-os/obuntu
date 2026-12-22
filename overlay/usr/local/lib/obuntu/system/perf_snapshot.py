#!/usr/bin/env python3
"""One JSON line of live system stats for the top-bar Performance panel.

CPU use is measured over a short window (not ps's lifetime average), processes
are grouped by app so a browser shows as one row, and the NVIDIA GPU is only
queried when it is already awake: running nvidia-smi on a runtime-suspended
dGPU would wake it and cost battery.
"""
import glob
import shlex
import json
import os
import shutil
import subprocess
import time

WINDOW = 0.4
HZ = os.sysconf("SC_CLK_TCK")
PAGE_KB = os.sysconf("SC_PAGE_SIZE") // 1024
NCPU = os.cpu_count() or 1


def cpu_times():
    with open("/proc/stat") as f:
        v = [int(x) for x in f.readline().split()[1:]]
    idle = v[3] + (v[4] if len(v) > 4 else 0)
    return sum(v[:8]), idle


def proc_ticks():
    out = {}
    for d in os.listdir("/proc"):
        if not d.isdigit():
            continue
        try:
            with open(f"/proc/{d}/stat") as f:
                s = f.read()
            # comm may contain spaces/parens: split after the last ')'
            rest = s[s.rindex(")") + 2:].split()
            out[int(d)] = int(rest[11]) + int(rest[12])
        except (OSError, ValueError, IndexError):
            pass
    return out


def read(path, binary=False):
    try:
        with open(path, "rb" if binary else "r") as f:
            return f.read()
    except OSError:
        return b"" if binary else ""


def proc_table():
    """pid -> {ppid, comm, uid, rss_kb, exe, argv} for every process we can see."""
    out = {}
    for d in os.listdir("/proc"):
        if not d.isdigit():
            continue
        pid = int(d)
        stat = read(f"/proc/{pid}/stat")
        if not stat:
            continue
        try:
            comm = stat[stat.index("(") + 1:stat.rindex(")")]
            rest = stat[stat.rindex(")") + 2:].split()
            ppid = int(rest[1])
            rss_kb = int(read(f"/proc/{pid}/statm").split()[1]) * PAGE_KB
            uid = os.stat(f"/proc/{pid}").st_uid
        except (OSError, ValueError, IndexError):
            continue
        try:
            exe = os.readlink(f"/proc/{pid}/exe")
        except OSError:
            exe = ""
        argv = [a.decode(errors="replace") for a in read(f"/proc/{pid}/cmdline", True).split(b"\0") if a]
        if len(argv) == 1 and " --" in argv[0]:
            argv = argv[0].split()      # Chromium rewrites its cmdline into one string
        out[pid] = {"ppid": ppid, "comm": comm, "uid": uid, "rss_kb": rss_kb, "exe": exe, "argv": argv}
    return out


def pss_kb(pid, fallback):
    """Proportional memory (shared pages split between processes), so a browser's
    many processes don't count the same memory again and again."""
    for line in read(f"/proc/{pid}/smaps_rollup").splitlines():
        if line.startswith("Pss:"):
            try:
                return int(line.split()[1])
            except (IndexError, ValueError):
                break
    return fallback


# Processes that start apps but aren't apps themselves: an app is the first
# process below one of these (a terminal's shell children are their own apps).
BOUNDARY = {"systemd", "init", "Hyprland", "greetd", "obuntu-session", "uwsm", "login",
            "sshd", "sh", "bash", "zsh", "fish", "dash", "setsid", "tmux: server",
            "kthreadd", "dbus-daemon", "sudo", "pkexec", "env"}

# Wrappers that only start (or sandbox) another program: never shown as an app of
# their own. They are boundaries too, so the program they run is the app.
WRAPPERS = {"nsenter", "unshare", "env", "bwrap", "firejail", "timeout", "nice", "ionice",
            "setsid", "stdbuf", "chrt", "taskset", "flatpak-spawn", "systemd-run", "runuser",
            "su", "sudo", "pkexec", "xdg-dbus-proxy", "catatonit", "tini", "dumb-init"}
BOUNDARY |= WRAPPERS

# Friendlier names for apps whose process name says little
ALIASES = {
    "brave": "Brave", "brave-browser": "Brave", "chrome": "Chrome", "chromium": "Chromium",
    "firefox": "Firefox", "code": "VS Code", "electron": "Electron", "ghostty": "Ghostty",
    "foot": "Foot", "quickshell": "Obuntu shell", "qs": "Obuntu shell", "Hyprland": "Hyprland",
    "claude": "Claude", "node": "Node.js", "python3": "Python", "ollama": "Ollama",
    "open-whispr": "OpenWhispr", "flea": "Files", "flea-gui": "Files", "thunar": "Files", "Xwayland": "XWayland",
}

# Executable path -> app (checked before the process name: Brave's processes are called "chrome")
EXE_RULES = [
    ("/zen", "Zen"), ("brave", "Brave"), ("/google/chrome", "Chrome"), ("chromium", "Chromium"),
    ("firefox", "Firefox"), ("OpenWhispr", "OpenWhispr"), ("/code/", "VS Code"),
    ("ghostty", "Ghostty"), ("quickshell", "Obuntu shell"), ("/qs", "Obuntu shell"),
]

# The desktop itself: ending one of these from the panel would end the session
# (black screen, no bar, no sound or no password prompts), so they get no "End app".
ESSENTIAL_COMMS = {"Hyprland", "Xwayland", "quickshell", "qs", "systemd", "dbus-daemon", "dbus-broker",
                   "pipewire", "pipewire-pulse", "wireplumber", "mako", "hyprpolkitagent", "greetd",
                   "obuntu-session", "uwsm", "gnome-keyring-daemon", "gcr-ssh-agent", "at-spi-bus-launcher",
                   "at-spi2-registryd", "hypridle", "hyprpaper", "swaybg", "xdg-document-portal",
                   "xdg-permission-store"}
ESSENTIAL_NAMES = {"Hyprland", "XWayland", "Obuntu shell", "systemd"}


def is_essential(p, name):
    comm = p["comm"]
    return (name in ESSENTIAL_NAMES or comm in ESSENTIAL_COMMS or comm.startswith("xdg-desktop-portal")
            or os.path.basename(p["exe"] or "") in ESSENTIAL_COMMS)


_desktop_names = None
INTERPRETERS = {"python3", "python", "node", "perl", "ruby", "bun", "deno"}


def desktop_entries():
    """Executable basename -> [(Exec arguments, Name=)] from installed .desktop files.
    Several entries can share one launcher program and differ only in their arguments
    (`obuntu-mac-app open spotify`, `obuntu-webapp ...`), so every entry is kept."""
    global _desktop_names
    if _desktop_names is None:
        _desktop_names = {}
        dirs = [os.path.expanduser("~/.local/share/applications"), "/usr/local/share/applications",
                "/usr/share/applications", "/var/lib/flatpak/exports/share/applications"]
        for d in dirs:
            for f in sorted(glob.glob(f"{d}/*.desktop")):
                name = exe = ""
                args = []
                for line in read(f).splitlines():
                    if line.startswith("[") and line != "[Desktop Entry]" and (name or exe):
                        break
                    if line.startswith("Name=") and not name:
                        name = line[5:].strip()
                    elif line.startswith("Exec=") and not exe:
                        try:
                            tok = shlex.split(line[5:])
                        except ValueError:
                            tok = line[5:].split()
                        while tok and ("=" in tok[0] and not tok[0].startswith("/") or tok[0] == "env"):
                            tok = tok[1:]
                        exe = os.path.basename(tok[0]) if tok else ""
                        args = [t for t in tok[1:] if not (t.startswith("%") and len(t) == 2)]
                if name and exe:
                    _desktop_names.setdefault(exe, []).append((args, name))
    return _desktop_names


def desktop_name(exe, argv):
    """The launcher entry name for a process running `exe` with `argv`. With one entry
    for the program, that entry; with several, the one whose Exec arguments all appear
    in the command line (most specific wins); otherwise none (never a guess)."""
    entries = desktop_entries().get(exe)
    if not entries:
        return ""
    if len(entries) == 1:
        return entries[0][1]
    have = set(argv or [])
    best, best_n = "", 0
    for args, name in entries:
        if args and all(a in have for a in args) and len(args) > best_n:
            best, best_n = name, len(args)
    return best


def web_app_name(argv):
    """Chromium web-app windows (obuntu-webapp, --app=URL) get their own row."""
    cls = app = ""
    for a in argv:
        if a.startswith("--class="):
            cls = a.split("=", 1)[1]
        elif a.startswith("--app="):
            app = a.split("=", 1)[1]
    if not app:
        return ""
    if cls.startswith("obuntu-webapp-"):
        label = cls[len("obuntu-webapp-"):].replace("-", " ").title()
    else:
        host = app.split("//", 1)[-1].split("/", 1)[0]
        label = host.removeprefix("www.").split(".")[0].title() if host else "Web app"
    return f"{label} (web app)"


def cmd_name(p):
    """The command's own name: argv[0] (or the executable), not the thread name in
    `comm`, which apps rename (hyprpaper's main thread is called "Main")."""
    if p["argv"]:
        base = os.path.basename(p["argv"][0].split()[0]) if p["argv"][0].strip() else ""
        if base:
            return base
    if p["exe"]:
        return os.path.basename(p["exe"]).removesuffix(" (deleted)")
    return p["comm"]


def is_wrapper(p):
    return p["comm"] in WRAPPERS or cmd_name(p) in WRAPPERS


def bundle_app_name(argv):
    """A program running a macOS app bundle (obuntu-mac open/run …/X.app/…, the AOT
    runtime, …) is named after that app: CFBundleDisplayName/CFBundleName from its
    Info.plist, else the bundle's folder name. Helper bundles inside an app count as
    the outer app."""
    for a in argv[1:]:
        i = a.find(".app/")
        path = a[: i + 4] if i >= 0 else (a if a.endswith(".app") else "")
        if not path or not path.startswith("/"):
            continue
        plist = os.path.join(path, "Contents", "Info.plist")
        try:
            import plistlib
            with open(plist, "rb") as f:
                info = plistlib.load(f)
            name = info.get("CFBundleDisplayName") or info.get("CFBundleName")
            if isinstance(name, str) and name.strip():
                return name.strip()
        except Exception:
            pass
        return os.path.basename(path)[:-4]
    return ""


def app_name(p):
    wa = web_app_name(p["argv"])
    if wa:
        return wa
    ba = bundle_app_name(p["argv"])
    if ba:
        return ba
    # Interpreters: name the program they run, not "Python"/"Node.js"
    if p["comm"] in INTERPRETERS or os.path.basename(p["exe"]).rstrip("0123456789.") in INTERPRETERS:
        args = p["argv"][1:]
        while args and args[0].startswith("-") and args[0] not in ("-m", "-c", "-e"):
            args = args[1:]
        if len(args) >= 2 and args[0] == "-m":
            return args[1]
        if args and args[0] in ("-c", "-e"):
            # inline code (python3 -c "...", node -e "..."): name the interpreter, not the code
            return ALIASES.get(p["comm"]) or p["comm"]
        if args:
            script = os.path.basename(args[0])
            return desktop_name(script, args[1:]) or script.removesuffix(".py").removesuffix(".js")
    exe = p["exe"]
    for needle, name in EXE_RULES:
        if needle in exe:
            return name
    base = os.path.basename(exe) if exe else ""
    cmd = cmd_name(p)
    for n in (cmd, base, p["comm"]):
        if n in ALIASES:
            return ALIASES[n]
    argv = p["argv"][1:]
    dn = desktop_name(cmd, argv) or desktop_name(base, argv) or desktop_name(p["comm"], argv)
    return dn or cmd or p["comm"]


def app_root(pid, table):
    """Walk up to the process just below a launcher/shell/session process."""
    cur, seen = pid, set()
    while cur in table and cur not in seen:
        seen.add(cur)
        parent = table[cur]["ppid"]
        pp = table.get(parent)
        if parent <= 1 or pp is None or pp["comm"] in BOUNDARY:
            return cur
        cur = parent
    return pid


def proc_label(p, is_root):
    """What a process inside an app does: tab, GPU, network..."""
    argv, comm = p["argv"], p["comm"]
    for a in argv:
        if a.startswith("--type="):
            t = a.split("=", 1)[1]
            if t == "renderer":
                return "Extension" if "--extension-process" in argv else "Tab / page"
            if t == "gpu-process":
                return "GPU"
            if t == "zygote":
                return "Helper (zygote)"
            if t == "utility":
                for b in argv:
                    if b.startswith("--utility-sub-type="):
                        sub = b.split("=", 1)[1].lower()
                        for key, lab in (("network", "Network"), ("audio", "Audio"), ("storage", "Storage"),
                                         ("video", "Video decoding"), ("data_decoder", "Data decoder"),
                                         ("unzip", "Unzipper"), ("speech", "Speech")):
                            if key in sub:
                                return lab
                return "Utility"
            return t.replace("-", " ").capitalize()
    fx = {"Isolated Web Co": "Tab / page", "Web Content": "Tab / page", "WebExtensions": "Extensions",
          "RDD Process": "Media decoding", "Socket Process": "Network", "GPU Process": "GPU",
          "Utility Process": "Utility", "Privileged Cont": "Privileged page", "file:// Content": "Local file page",
          "Web Content Pr": "Tab / page", "Isolated Servic": "Service worker",
          "chrome_crashpad": "Crash reporter", "crashpad_handle": "Crash reporter"}
    if comm in fx:
        return fx[comm]
    cmd = cmd_name(p)
    return f"{cmd} (main)" if is_root else cmd


def gpus():
    """Every GPU (NVIDIA, AMD, Intel): see gpustat.py. Never wakes a sleeping dGPU."""
    try:
        import gpustat
        return gpustat.snapshot()
    except Exception:
        return []


def gpu(all_gpus=None):
    """The main GPU (discrete first), kept for older panels."""
    gs = gpus() if all_gpus is None else all_gpus
    return gs[0] if gs else None


def temp_c():
    best = None
    for h in glob.glob("/sys/class/hwmon/hwmon*"):
        try:
            name = open(f"{h}/name").read().strip()
        except OSError:
            continue
        if name in ("coretemp", "k10temp", "zenpower", "cpu_thermal"):
            for lbl in sorted(glob.glob(f"{h}/temp*_label")) or [f"{h}/temp1_label"]:
                inp = lbl.replace("_label", "_input")
                try:
                    label = open(lbl).read().strip() if os.path.exists(lbl) else ""
                    if not label or label.startswith(("Package", "Tctl", "Tdie")):
                        return round(int(open(inp).read()) / 1000)
                    best = best or round(int(open(inp).read()) / 1000)
                except (OSError, ValueError):
                    pass
    return best


def _load_mem_stats():
    try:
        from system import mem_stats
        return mem_stats
    except ImportError:
        try:
            import mem_stats
            return mem_stats
        except ImportError:
            return None


def meminfo(all_gpus=None, table=None):
    ms = _load_mem_stats()
    if ms is not None:
        try:
            return ms.quick_perf_mem(gpustat_gpus=all_gpus, proc_table=table)
        except Exception:
            pass
    m = {}
    with open("/proc/meminfo") as f:
        for line in f:
            k, v = line.split(":", 1)
            m[k] = int(v.split()[0])
    total = m["MemTotal"]
    used = total - m.get("MemAvailable", m.get("MemFree", 0))
    swap_used = m.get("SwapTotal", 0) - m.get("SwapFree", 0)
    return {"total_mb": total // 1024, "used_mb": used // 1024, "pct": round(100 * used / total),
            "swap_total_mb": m.get("SwapTotal", 0) // 1024, "swap_used_mb": swap_used // 1024}


def main():
    t0, i0 = cpu_times()
    p0 = proc_ticks()
    time.sleep(WINDOW)
    t1, i1 = cpu_times()
    p1 = proc_ticks()
    dt = max(1, t1 - t0)
    cpu = round(100 * (1 - (i1 - i0) / dt))

    me = os.getuid()
    table = proc_table()
    groups = {}
    for pid, ticks in p1.items():
        p = table.get(pid)
        if not p or p["ppid"] == 2 or pid == 2:      # kernel threads
            continue
        # Only the user's own apps (other users' and root's processes can't be
        # ended from here), and no launch/sandbox wrappers (nsenter, unshare...)
        if p["uid"] != me or is_wrapper(p):
            continue
        root = app_root(pid, table)
        name = app_name(table.get(root, p))
        # % of the whole machine, like the CPU figure above
        pc = 100 * (ticks - p0.get(pid, ticks)) / (HZ * WINDOW * NCPU)
        mem_kb = pss_kb(pid, p["rss_kb"]) if p["uid"] == me else p["rss_kb"]
        g = groups.setdefault(name, {"name": name, "cpu": 0.0, "rss_mb": 0, "pids": [], "count": 0,
                                     "mine": False, "procs": [], "_kb": 0})
        g["cpu"] += pc
        g["_kb"] += mem_kb
        g["count"] += 1
        g["procs"].append({"pid": pid, "label": proc_label(p, pid == root), "cpu": pc, "rss_mb": mem_kb // 1024})
        # Only the user's own processes can be ended from the panel, and never the desktop itself
        if p["uid"] == me and not is_essential(table.get(root, p), name) and not is_essential(p, name):
            g["pids"].append(pid)
            g["mine"] = True

    for g in groups.values():
        g["rss_mb"] = g.pop("_kb") // 1024
    apps = sorted(groups.values(), key=lambda g: (g["cpu"], g["rss_mb"]), reverse=True)
    top_cpu = [g for g in apps if g["cpu"] >= 0.5][:5]
    seen = {id(g) for g in top_cpu}
    by_mem = sorted(groups.values(), key=lambda g: g["rss_mb"], reverse=True)
    top = top_cpu + [g for g in by_mem if id(g) not in seen][: max(0, 6 - len(top_cpu))]
    for g in top:
        g["cpu"] = round(g["cpu"], 1)
        procs = sorted(g["procs"], key=lambda x: (x["cpu"], x["rss_mb"]), reverse=True)
        g["procs"] = [dict(x, cpu=round(x["cpu"], 1)) for x in procs[:15]]
        g["more"] = max(0, len(procs) - 15)

    with open("/proc/loadavg") as f:
        load = float(f.read().split()[0])
    with open("/proc/uptime") as f:
        up = int(float(f.read().split()[0]))
    du = shutil.disk_usage("/")
    _g = gpus()

    print(json.dumps({
        "cpu": max(0, min(100, cpu)), "cpus": NCPU, "load": load, "uptime_s": up,
        "temp_c": temp_c(), "mem": meminfo(all_gpus=_g, table=table), "gpus": _g, "gpu": gpu(_g),
        "disk": {"pct": round(100 * du.used / du.total), "free_gb": round(du.free / 1e9, 1)},
        "apps": top,
    }), flush=True)


if __name__ == "__main__":
    main()
