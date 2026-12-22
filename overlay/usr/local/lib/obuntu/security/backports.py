#!/usr/bin/env python3
"""obuntu-security backports: which installed packages have security fixes that Ubuntu
ships only in Ubuntu Pro, and whether Obuntu has a signed backport for them.

  obuntu-security backports status [--json] [--offline] [--osv]
  sudo obuntu-security backports enable | disable
  sudo obuntu-security backports auto      (updater: turn the suite on unless you turned it off)
  obuntu-security backports refresh        (download the index into the cache, for obuntu-diag)

status is read-only and needs no root. By default it downloads ONE public file,
https://obuntu.dev/security-backports/status.json (built daily by Obuntu's CI from Ubuntu's
public OSV data for the packages an Obuntu install contains), and compares it with dpkg
locally: your package list never leaves the machine. --osv additionally asks api.osv.dev
about every installed source package (that sends package names and versions to OSV, so it
is opt-in and says so).
"""
import json
import os
import re
import subprocess
import sys
import time
import urllib.request

INDEX_URL = os.environ.get("OBUNTU_BACKPORTS_STATUS", "https://obuntu.dev/security-backports/status.json")
CACHE_USER = os.path.join(os.environ.get("XDG_CACHE_HOME", os.path.expanduser("~/.cache")), "obuntu", "security-backports.json")
CACHE_SYSTEM = os.environ.get("OBUNTU_BACKPORTS_SYSCACHE", "/var/cache/obuntu/security-backports.json")
# root (the updater) writes the system cache so obuntu-diag and every user read the same data
CACHE = CACHE_SYSTEM if os.geteuid() == 0 else CACHE_USER
# `disable` leaves this so the updater's `auto` never turns the suite back on against your choice
USER_OFF = os.environ.get("OBUNTU_BACKPORTS_USER_OFF", "/var/lib/obuntu/backports-user-off")
SOURCES = "/etc/apt/sources.list.d/obuntu-security-backports.sources"
PIN = "/etc/apt/preferences.d/60-obuntu-security-backports"
PRO = "Ubuntu:Pro:26.04:LTS"
UA = "obuntu-security-backports"
# Decoders Obuntu confines with AppArmor (obuntu-security confine), by source package.
CONFINED = {"mpv": "obuntu-mpv", "ffmpeg": "obuntu-ffmpeg (CLI) / obuntu-mpv", "tesseract": "obuntu-tesseract",
            "leptonlib": "obuntu-tesseract", "libass": "obuntu-mpv", "tumbler": "obuntu-tumblerd",
            "imv": "obuntu-imv", "ffmpegthumbnailer": "obuntu-ffmpegthumbnailer"}


def dpkg_cmp(a, op, b):
    return subprocess.run(["dpkg", "--compare-versions", a, op, b]).returncode == 0


def installed():
    out = subprocess.run(["dpkg-query", "-W", "-f",
                          "${db:Status-Abbrev}\t${Package}\t${source:Package}\t${source:Version}\t${Version}\n"],
                         capture_output=True, text=True).stdout
    by_src = {}
    for line in out.splitlines():
        st, b, s, sv, v = line.split("\t")
        if st.startswith("ii"):
            e = by_src.setdefault(s, {"version": sv, "binaries": {}})
            e["binaries"][b] = v
    return by_src


def deb822_enabled(path):
    try:
        text = open(path).read()
    except OSError:
        return None
    m = re.search(r"^Enabled:\s*(\S+)", text, re.M | re.I)
    return not (m and m.group(1).lower() in ("no", "false", "0"))


def pro_esm_apps():
    for p in ("/etc/apt/sources.list.d/ubuntu-esm-apps.sources", "/etc/apt/sources.list.d/ubuntu-esm-apps.list"):
        if os.path.exists(p) and deb822_enabled(p) is not False:
            try:
                if any(l.strip() and not l.lstrip().startswith("#") for l in open(p)):
                    return True
            except OSError:
                pass
    return False


def allowlisted():
    try:
        text = open(PIN).read()
    except OSError:
        return set()
    out = set()
    for block in text.split("\n\n"):
        if "Pin-Priority: 500" in block:
            m = re.search(r"^Package:\s*(.+)$", block, re.M)
            if m:
                out.update(m.group(1).split())
    return out


def confine_mode():
    """Mode of the Obuntu decoder profiles (obuntu-confine keeps it in /var/lib/obuntu)."""
    import glob
    if not glob.glob("/etc/apparmor.d/obuntu.*"):
        return "not installed"
    try:
        mode = open("/var/lib/obuntu/confine-mode").read().strip()
    except OSError:
        mode = "complain"
    if mode == "enforce":
        return "enforce mode (confined)"
    return ("complain mode: only blocks reading keys/browser profiles; "
            "'sudo obuntu-security confine enforce' to confine fully")


def fetch(url, data=None):
    req = urllib.request.Request(url, data=data, headers={"User-Agent": UA, "Content-Type": "application/json"})
    return urllib.request.urlopen(req, timeout=30).read()


def load_index(offline):
    if not offline:
        try:
            body = fetch(INDEX_URL)
            try:
                d = json.loads(body)
            except ValueError:
                raise RuntimeError("index not published yet")
            os.makedirs(os.path.dirname(CACHE), exist_ok=True)
            open(CACHE, "wb").write(body)
            os.chmod(CACHE, 0o644)
            return d, "live"
        except Exception as e:  # unreachable, not published yet, bad JSON
            err = str(e)
    else:
        err = "offline"
    best = None
    for path in (CACHE_SYSTEM, CACHE_USER):
        try:
            if os.path.getmtime(path) > (best[0] if best else 0):
                best = (os.path.getmtime(path), path)
        except OSError:
            pass
    if best:
        try:
            d = json.load(open(best[1]))
            return d, f"cached {time.strftime('%Y-%m-%d', time.localtime(best[0]))} ({err})"
        except Exception:
            pass
    return None, err


def osv_candidates(pkgs):
    """Opt-in: ask OSV which installed sources are affected in the Pro ecosystem."""
    names = sorted(pkgs)
    hits = {}
    for i in range(0, len(names), 500):
        chunk = names[i:i + 500]
        q = {"queries": [{"package": {"name": n, "ecosystem": PRO}, "version": pkgs[n]["version"]} for n in chunk]}
        res = json.loads(fetch("https://api.osv.dev/v1/querybatch", json.dumps(q).encode())).get("results", [])
        for n, r in zip(chunk, res):
            usns = [v["id"] for v in r.get("vulns", []) if v["id"].startswith("USN-")]
            if usns:
                hits[n] = usns
    out = []
    for src, usns in hits.items():
        for u in usns:
            d = json.loads(fetch(f"https://api.osv.dev/v1/vulns/{u}"))
            for a in d.get("affected", []):
                if a["package"]["ecosystem"] == PRO and a["package"]["name"] == src:
                    fx = [e["fixed"] for r in a.get("ranges", []) for e in r["events"] if "fixed" in e]
                    if fx:
                        out.append({"source": src, "usn": u, "summary": d.get("summary", ""),
                                    "pro_fixed_version": fx[0], "backport_shipped": {}, "cves": {}})
    return out


def collect(args):
    """Rows for every Pro-only notice that touches an installed package (no printing)."""
    pkgs = installed()
    pro = pro_esm_apps()
    suite = deb822_enabled(SOURCES)
    allow = allowlisted()
    index, src_note = load_index("--offline" in args)
    cands = list((index or {}).get("candidates", []))
    if "--osv" in args:
        print("Asking api.osv.dev about your installed packages (names + versions are sent)...", file=sys.stderr)
        seen = {(c["source"], c["usn"]) for c in cands}
        cands += [c for c in osv_candidates(pkgs) if (c["source"], c["usn"]) not in seen]

    rows = []
    for c in cands:
        src = c["source"]
        if src not in pkgs:
            continue
        have = pkgs[src]
        bins = {b: v for b, v in have["binaries"].items()
                if not c.get("installed_binaries") or b in c["installed_binaries"]} or have["binaries"]
        fixed = c["pro_fixed_version"]
        if all(dpkg_cmp(v, "ge", fixed) for v in bins.values()):
            state = "fixed-obuntu" if any("obuntu" in v for v in bins.values()) else "fixed"
        elif c.get("backport_shipped"):
            state = "backport-available"
        else:
            state = "no-backport-yet"
        rows.append({"source": src, "usn": c["usn"], "summary": c.get("summary", ""), "installed": bins,
                     "pro_fixed_version": fixed, "state": state, "cves": len(c.get("cves", {})),
                     "backport_version": c.get("obuntu_version") if c.get("backport_shipped") else None,
                     "allowlisted": sorted(set(bins) & allow), "confined_by": CONFINED.get(src),
                     # what Obuntu's pipeline is doing about it (published / in review / no public fix yet / ...)
                     "progress": c.get("obuntu_progress")})

    summary = {"ubuntu_pro_esm_apps": pro, "backports_suite_enabled": bool(suite),
               "index": src_note, "notices": rows}
    return summary, index, pro, suite


def open_notices(summary):
    """Notices that still apply: no fix installed (Ubuntu Pro-only, Obuntu backport missing or not installed yet)."""
    return [r for r in summary["notices"] if r["state"] in ("no-backport-yet", "backport-available")]


def status(args):
    js = "--json" in args
    summary, index, pro, suite = collect(args)
    rows = summary["notices"]
    src_note = summary["index"]
    if js:
        print(json.dumps(summary, indent=2))
        return 0

    print("Obuntu security backports")
    print(f"  Ubuntu Pro (esm-apps): {'enabled: Ubuntu Pro covers these, backports not needed' if pro else 'not enabled'}")
    print(f"  Backports suite:       {'enabled' if suite else 'disabled'}"
          + ("" if suite or pro else "  (sudo obuntu-security backports enable)"))
    print(f"  Data:                  {src_note}" + ("" if index else f"  -> {INDEX_URL}"))
    if index is None and "--osv" not in args:
        print("\nNo backports index yet. Try again later, or run with --osv (sends package names to api.osv.dev).")
        return 1
    if not rows:
        print("\nNo installed package has a security fix that is available only in Ubuntu Pro.")
        return 0
    label = {"fixed": "fixed", "fixed-obuntu": "fixed (Obuntu backport)",
             "backport-available": "Obuntu backport available", "no-backport-yet": "no Obuntu backport yet"}
    print()
    for r in sorted(rows, key=lambda r: (r["state"] != "no-backport-yet", r["source"], r["usn"])):
        print(f"  {r['usn']:12} {r['source']:14} {label[r['state']]}")
        print(f"      installed {', '.join(f'{b} {v}' for b, v in sorted(r['installed'].items())[:3])}"
              f"{' ...' if len(r['installed']) > 3 else ''}")
        print(f"      Ubuntu Pro fix {r['pro_fixed_version']}" + (f"; Obuntu {r['backport_version']}" if r['backport_version'] else ""))
        if r["state"] == "backport-available" and not suite:
            print("      -> sudo obuntu-security backports enable && sudo apt upgrade")
        elif r["state"] == "backport-available":
            print("      -> sudo apt upgrade")
        if r["state"] == "no-backport-yet" and (r.get("progress") or {}).get("note"):
            print(f"      Obuntu: {r['progress']['note']}")
        if r["state"] == "no-backport-yet" and r["confined_by"]:
            print(f"      AppArmor: {r['confined_by']}, {confine_mode()}")
    open_n = sum(r["state"] in ("no-backport-yet", "backport-available") for r in rows)
    print(f"\n{open_n} of {len(rows)} Pro-only notices still apply to this computer.")
    return 0


def set_user_off(off):
    """Remember that the person turned the suite off, so `auto` leaves it off."""
    try:
        if off:
            os.makedirs(os.path.dirname(USER_OFF), exist_ok=True)
            open(USER_OFF, "w").write("disabled by the user\n")
        elif os.path.exists(USER_OFF):
            os.remove(USER_OFF)
    except OSError:
        pass


def auto():
    """Updater step (root): the suite is on unless Ubuntu Pro provides these fixes or you turned it off.

    Nothing from it is installed except the packages an approved recipe allow-lists (the APT
    pin), and only while their version beats Ubuntu's, so enabling it is safe by itself."""
    if os.geteuid() != 0:
        print("Run as root.", file=sys.stderr)
        return 1
    if pro_esm_apps() or os.path.exists(USER_OFF) or deb822_enabled(SOURCES) is not False:
        return 0
    # Only once the suite is really published and signed: switching on a missing suite makes
    # "apt-get update" fail, and with it every automatic update on the machine.
    if not suite_published():
        return 0
    set_enabled(True, user=False, quiet=True)
    return 0


def suite_published(sources=None):
    """True when the suite's InRelease exists and is a signed (clearsigned) file."""
    try:
        text = open(sources or SOURCES).read()
    except OSError:
        return False
    uri = re.search(r"^URIs:\s*(\S+)", text, re.M)
    suite = re.search(r"^Suites:\s*(\S+)", text, re.M)
    if not uri or not suite:
        return False
    try:
        body = fetch(f"{uri.group(1).rstrip('/')}/dists/{suite.group(1)}/InRelease")
    except Exception:
        return False
    return body.lstrip().startswith(b"-----BEGIN PGP SIGNED MESSAGE-----")


def refresh():
    """Download the public index into the cache (obuntu-diag reads it offline)."""
    d, note = load_index(False)
    if d is None:
        print(f"No index: {note}", file=sys.stderr)
        return 1
    print(f"index: {note}")
    return 0


def set_enabled(on, user=True, quiet=False):
    if os.geteuid() != 0:
        print("Run as root: sudo obuntu-security backports " + ("enable" if on else "disable"), file=sys.stderr)
        return 1
    if on and pro_esm_apps():
        print("Ubuntu Pro esm-apps is enabled: it already provides these fixes, so the Obuntu backports stay off.")
        return 1
    if not os.path.exists(SOURCES):
        print(f"{SOURCES} is missing (reinstall obuntu-security).", file=sys.stderr)
        return 1
    text = open(SOURCES).read()
    new = re.sub(r"^Enabled:.*$", f"Enabled: {'yes' if on else 'no'}", text, flags=re.M)
    if new == text and not re.search(r"^Enabled:", text, re.M):
        new = f"Enabled: {'yes' if on else 'no'}\n" + text
    tmp = SOURCES + ".tmp"
    open(tmp, "w").write(new)
    os.chmod(tmp, 0o644)
    os.replace(tmp, SOURCES)
    if user:
        set_user_off(not on)
    if quiet:
        return 0
    print(f"Obuntu security backports {'enabled' if on else 'disabled'}.")
    if on:
        subprocess.run(["apt-get", "update", "-qq"])
        print("Run 'sudo apt upgrade' (or wait for automatic updates) to install them.")
    else:
        print("Packages already installed from it stay until Ubuntu ships a newer version.")
    return 0


def main(argv):
    cmd = argv[0] if argv else "status"
    if cmd == "status":
        return status(argv[1:])
    if cmd == "auto":
        return auto()
    if cmd == "refresh":
        return refresh()
    if cmd in ("enable", "disable"):
        return set_enabled(cmd == "enable")
    print(__doc__.strip().split("\n\n")[1])
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
