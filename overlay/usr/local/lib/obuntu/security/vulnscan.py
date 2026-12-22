#!/usr/bin/env python3
"""Obuntu's own vulnerability-scan checks: the classes an external scanner (Qualys-style)
reports that Obuntu can see on the machine itself, before the scanner does.

  obuntu-security vulns [--json] [--offline]

Every check works from local data (dpkg, apt, the apt config) plus the cached backports
index (obuntu-security backports refresh); nothing is sent anywhere.

Classes:
  pro-only     a fix exists but only in Ubuntu Pro (esm-apps / esm-infra); Obuntu either has
               a signed backport (install it) or does not yet (accepted risk, listed)
  uncovered    an enabled apt source the unattended updater does not update from, so its
               packages never get patched automatically
  kept-back    apt holds or keeps back upgrades (held packages, phased/dependency kept-back)
  kernels      old kernel images left installed beside the running and newest ones
  local-debs   installed packages no apt source provides (a hand-installed .deb: nothing
               updates it unless Obuntu's own app updater knows it)
"""
import json
import os
import re
import subprocess
import sys
from functools import cmp_to_key

HERE = os.path.dirname(os.path.abspath(__file__))
ESM_RE = re.compile(r"[+~]esm\d")
# Origins unattended-upgrades always takes from (Allowed-Origins in 51obuntu-instant-upgrades)
BUILTIN_ORIGINS = {"ubuntu", "ubuntuesm", "ubuntuesmapps", "obuntu"}
# Packages a vendor ships with its own updater/agent, not expected from an apt source
LOCAL_OK = {"qualys-cloud-agent"}


def _dpkg(a, op, b):
    return subprocess.run(["dpkg", "--compare-versions", a, op, b]).returncode == 0


def is_esm_version(v):
    """True for a Ubuntu Pro (ESM) version such as 7:8.0.1-3ubuntu2+esm5 or 5.5.0-1ubuntu0.1~esm1."""
    return bool(ESM_RE.search(v or ""))


def classify_fix(fixed, candidate, pro_enabled=False):
    """What can be done about a finding whose fixed version is `fixed`.

    fixable   apt can install it now (the candidate already has the fix: Ubuntu, Ubuntu Pro
              or an Obuntu backport)
    pro-only  the fix exists only as an ESM version nobody without Ubuntu Pro can install
    none      no fixed version is known"""
    if not fixed:
        return "none"
    if candidate and _dpkg(candidate, "ge", fixed):
        return "fixable"
    if is_esm_version(fixed) and not pro_enabled:
        return "pro-only"
    return "fixable"


def parse_candidates(policy_out):
    """{package: candidate version} from `apt-cache policy <pkgs>` output."""
    cands, pkg = {}, None
    for line in policy_out.splitlines():
        if line and not line.startswith(" ") and line.rstrip().endswith(":"):
            pkg = line.rstrip()[:-1]
        elif pkg and line.strip().startswith("Candidate:"):
            v = line.split(":", 1)[1].strip()
            cands[pkg] = "" if v == "(none)" else v
    return cands


def mark_pro_only(vulns, candidates=None, pro_enabled=None):
    """Scanner findings (dicts with pkg, fixed) whose only fix is an Ubuntu Pro (ESM) version that
    apt cannot install here get fixed="" and pro_fix=<that version>, so they count as 'no fix you
    can install' rather than as a patch the updater will never apply. Returns the pro-only count."""
    esm = [v for v in vulns if v.get("pkg") and is_esm_version(v.get("fixed"))]
    if not esm:
        return 0
    if candidates is None:
        candidates = parse_candidates(_run(["apt-cache", "policy", *sorted({v["pkg"] for v in esm})]))
    if pro_enabled is None:
        sys.path.insert(0, HERE)
        import backports
        pro_enabled = backports.pro_esm_apps()
    n = 0
    for v in esm:
        if classify_fix(v["fixed"], candidates.get(v["pkg"], ""), pro_enabled) == "pro-only":
            v["pro_fix"], v["fixed"] = v["fixed"], ""
            n += 1
    return n


def parse_kept_back(out):
    """Package names from the 'kept back' block of `apt-get -s upgrade` output."""
    names, on = [], False
    for line in out.splitlines():
        if line.startswith("The following packages have been kept back"):
            on = True
        elif on:
            if line.startswith("  "):
                names += line.split()
            else:
                on = False
    return names


def parse_holds(out):
    return [l.strip() for l in out.splitlines() if l.strip()]


def parse_policy_origins(text):
    """[(host, origin_label)] for every apt source in `apt-cache policy` output (deduplicated).

    apt prints, per source: "<prio> <url> ...", then "release ...,o=<Origin>,...", then
    "origin <host>" (sources without a host, like local files, have no origin line)."""
    out, seen, label = [], set(), None
    for line in text.splitlines():
        s = line.strip()
        if re.match(r"^\d+ ", s):
            label = None
        elif s.startswith("release "):
            m = re.search(r"(?:^|[ ,])o=([^,]*)", s)
            label = m.group(1) if m else ""
        elif s.startswith("origin ") and label is not None:
            item = (s.split(None, 1)[1].strip(), label)
            if item not in seen:
                seen.add(item)
                out.append(item)
    return out


def updater_patterns(conf_text):
    """Hosts and origin names unattended-upgrades is told to update from (Origins-Pattern)."""
    sites = set(re.findall(r'site=([^"\s;]+)', conf_text))
    origins = {o.lower() for o in re.findall(r'(?<!\w)(?:origin|o)=([^"\s;,]+)', conf_text)}
    return sites, origins


def uncovered_sources(policy_text, conf_text):
    """Enabled apt sources whose packages the updater will never upgrade."""
    sites, origins = updater_patterns(conf_text)
    bad = set()
    for host, label in parse_policy_origins(policy_text):
        if not host:  # file: / cdrom:
            continue
        if label.lower().replace(" ", "") in BUILTIN_ORIGINS or label.lower() in origins:
            continue
        if host in sites or any(host.endswith("." + s) for s in sites):
            continue
        bad.add(host)
    return sorted(bad)


def old_kernels(rows, running):
    """Installed kernel images that are neither the running one nor the newest.

    rows: [(package, version)] of installed linux-image-<release> packages (not meta-packages)."""
    imgs = [(p, v) for p, v in rows if re.match(r"^linux-image-\d", p)]
    if len(imgs) <= 2:
        return []
    newest = max(imgs, key=cmp_to_key(lambda x, y: 0 if x[1] == y[1] else (-1 if _dpkg(x[1], "lt", y[1]) else 1)))[0]
    keep = {newest, f"linux-image-{running}"}
    return sorted(p for p, _ in imgs if p not in keep)


GH_DEB = "/usr/local/bin/obuntu-gh-deb"


def gh_deb_packages(path=GH_DEB):
    """dpkg names of the GitHub-release .deb apps obuntu-gh-deb keeps up to date (its APPS table)."""
    try:
        text = open(path, errors="ignore").read()
    except OSError:
        return set()
    return set(re.findall(r'"[^|"\n]+\|[^|"\n]+\|[^|"\n]+\|[^|"\n]+\|([^|"\n]+)"', text))


def parse_local_packages(apt_list_out, known=()):
    """Packages apt lists as [installed,local] (no repository provides them), minus the ones
    Obuntu's own updater (obuntu-gh-deb) or the vendor keeps current."""
    known = set(known) | LOCAL_OK
    out = []
    for line in apt_list_out.splitlines():
        if ",local]" in line:
            name = line.split("/", 1)[0]
            if name and name not in known:
                out.append(name)
    return sorted(out)


def _run(cmd, timeout=60):
    try:
        return subprocess.run(cmd, capture_output=True, text=True, timeout=timeout,
                              env=dict(os.environ, LC_ALL="C")).stdout
    except (OSError, subprocess.TimeoutExpired):
        return ""


def _conf_text():
    d, text = "/etc/apt/apt.conf.d", []
    try:
        for fn in sorted(os.listdir(d)):
            if "unattended" in fn or "obuntu" in fn:
                text.append(open(os.path.join(d, fn), errors="ignore").read())
    except OSError:
        pass
    return "\n".join(text)


def scan(offline=True):
    """Run every check on this machine. Returns a JSON-friendly dict."""
    sys.path.insert(0, HERE)
    import backports
    res = {}
    try:
        summary, _index, pro, _suite = backports.collect(["--offline"] if offline else [])
        rows = backports.open_notices(summary)
        res["pro_only"] = {"checked": _index is not None, "index": summary["index"], "suite_enabled": summary["backports_suite_enabled"],
                           "pro_enabled": pro,
                           "open": [{"usn": r["usn"], "source": r["source"], "state": r["state"],
                                     "fixed": r["pro_fixed_version"], "cves": r["cves"],
                                     "progress": r.get("progress"), "confined_by": r.get("confined_by")} for r in rows]}
    except Exception as e:  # a missing index must never break the audit
        res["pro_only"] = {"checked": False, "index": f"error: {e}", "open": [], "suite_enabled": None, "pro_enabled": None}
    res["uncovered_sources"] = uncovered_sources(_run(["apt-cache", "policy"]), _conf_text())
    res["held"] = parse_holds(_run(["apt-mark", "showhold"]))
    res["kept_back"] = parse_kept_back(_run(["apt-get", "-s", "--with-new-pkgs", "upgrade"]))
    dq = _run(["dpkg-query", "-W", "-f", "${db:Status-Abbrev}\t${Package}\t${Version}\n", "linux-image-*"])
    krows = [(p, v) for st, p, v in (l.split("\t") for l in dq.splitlines() if l.count("\t") == 2) if st.startswith("ii")]
    res["old_kernels"] = old_kernels(krows, os.uname().release)
    res["local_debs"] = parse_local_packages(_run(["apt", "list", "--installed"]), gh_deb_packages())
    return res


def findings(r):
    """[(id, ok, name, problem_name, detail)] for the Security panel / obuntu-diag."""
    po = r["pro_only"]
    n = len(po["open"])
    no_bp = sum(1 for x in po["open"] if x["state"] == "no-backport-yet")
    srcs = ", ".join(sorted({x["source"] for x in po["open"]})[:8])
    # what Obuntu is doing about the ones without a backport (from the published index)
    words = {"no-public-fix": "no public fix yet", "newer-release-only": "fixed only in newer releases", "in-review": "in review", "publishing": "being published",
             "blocked": "held back", "build-failed": "build being fixed", "no-route": "need a hand port", "queued": "queued"}
    counts = {}
    for x in po["open"]:
        if x["state"] == "no-backport-yet":
            k = words.get(((x.get("progress") or {}).get("state")) or "", "")
            if k:
                counts[k] = counts.get(k, 0) + 1
    why = (" (" + ", ".join(f"{v} {k}" for k, v in sorted(counts.items(), key=lambda kv: -kv[1])) + ")") if counts else ""
    return [
        ("VS-01", n == 0 if po.get("checked") else None, "No security fix is stuck behind Ubuntu Pro",
         "Security fixes are only available in Ubuntu Pro",
         "Not checked yet: no backports index cached (obuntu-security backports refresh)" if not po.get("checked") else
         "None" if n == 0 else
         f"{n} notice(s) for installed packages ({srcs}): {no_bp} without an Obuntu backport yet{why}, {n - no_bp} with one to install"
         + ("" if po.get("suite_enabled") else "; the Obuntu backports suite is off (obuntu-security backports enable)")),
        ("VS-02", not r["uncovered_sources"], "Every app repository is updated automatically",
         "Some app repositories are never updated automatically",
         "All enabled apt sources are covered" if not r["uncovered_sources"] else "not covered: " + ", ".join(r["uncovered_sources"])),
        ("VS-03", not (r["held"] or r["kept_back"]), "No package is held back from updates",
         "Some packages are held back from updates",
         "None held or kept back" if not (r["held"] or r["kept_back"])
         else "held: " + (", ".join(r["held"]) or "none") + "; kept back: " + (", ".join(r["kept_back"]) or "none")),
        ("VS-04", not r["old_kernels"], "Only the running and newest kernel are installed",
         "Old kernels are still installed",
         "Only the running and newest kernel" if not r["old_kernels"] else ", ".join(r["old_kernels"])),
        ("VS-05", not r["local_debs"], "Every installed package comes from an updated source",
         "Some hand-installed packages are never updated by apt",
         "None" if not r["local_debs"] else ", ".join(r["local_debs"]) + " (not known to obuntu-gh-deb)"),
    ]


def main(argv):
    r = scan(offline="--offline" in argv)
    if "--json" in argv:
        print(json.dumps(r, indent=2))
        return 0
    print("Obuntu vulnerability self-check")
    for fid, ok, name, problem, detail in findings(r):
        print(f"  [{'SKIP' if ok is None else 'PASS' if ok else 'WARN'}] {fid} {name if ok is not False else problem}: {detail}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
