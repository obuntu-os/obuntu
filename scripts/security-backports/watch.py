#!/usr/bin/env python3
"""Obuntu security-backports watcher (read-only).

Finds Ubuntu 26.04 security notices whose fix exists ONLY in Ubuntu Pro (esm-apps /
esm-infra), for source packages that an Obuntu install actually contains, and works out
whether Debian already has the fix we could rebuild.

Data (all public, no account, no telemetry):
  * OSV API (api.osv.dev), ecosystems "Ubuntu:Pro:26.04:LTS" and "Ubuntu:26.04:LTS":
    Canonical's own USN/CVE data, per source package, with fixed versions and binaries.
  * OSV "Debian" records (DEBIAN-CVE-*) for Debian's fixed versions per release.
  * Debian security tracker CVE pages for upstream fix commit links.
  * ftp-master madison for the versions currently in Debian.
  * The obuntu.dev resolute-security-backports index, to see what is already shipped.

It never builds or publishes. Output is a JSON report and one Markdown brief per
candidate; the daily workflow turns each new brief into a GitHub issue so a human decides
(and writes a recipe in recipes/, which build-backport.sh then builds).

Usage:
  watch.py --installed                       # this machine's installed packages (dpkg)
  watch.py --package-list pkgs.tsv           # "binary<TAB>source<TAB>version" lines
                                             # (installset.sh prints this for a fresh install)
  options: --json out.json --markdown-dir dir --cache-dir dir --source NAME (repeatable)
"""
import argparse
import hashlib
import json
import os
import re
import subprocess
import sys
import time
import urllib.error
import urllib.request

UA = "obuntu-security-backports"
PRO = "Ubuntu:Pro:26.04:LTS"
ARCHIVE = "Ubuntu:26.04:LTS"
DEBIAN_RELEASES = {"Debian:13": "trixie (stable)", "Debian:14": "forky (testing)"}
BACKPORTS_INDEX = os.environ.get(
    "OBUNTU_BACKPORTS_INDEX",
    "https://obuntu.dev/dists/resolute-security-backports/main/binary-amd64/Packages")
HERE = os.path.dirname(os.path.abspath(__file__))


class Fetcher:
    def __init__(self, cache_dir=None, max_age=6 * 3600):
        self.cache_dir, self.max_age = cache_dir, max_age
        if cache_dir:
            os.makedirs(cache_dir, exist_ok=True)

    def get(self, url, data=None):
        key = hashlib.sha256((url + (data or "")).encode()).hexdigest()
        path = os.path.join(self.cache_dir, key) if self.cache_dir else None
        if path and os.path.exists(path) and time.time() - os.path.getmtime(path) < self.max_age:
            return open(path, "rb").read()
        req = urllib.request.Request(url, data=data.encode() if data else None,
                                     headers={"User-Agent": UA, "Content-Type": "application/json"})
        for attempt in range(3):
            try:
                body = urllib.request.urlopen(req, timeout=60).read()
                break
            except urllib.error.HTTPError as e:
                if e.code == 404:
                    body = b""
                    break
                if attempt == 2:
                    raise
            except urllib.error.URLError:
                if attempt == 2:
                    raise
            time.sleep(2 * (attempt + 1))
        if path:
            open(path, "wb").write(body)
        return body

    def json(self, url, data=None):
        b = self.get(url, data)
        return json.loads(b) if b else {}


def dpkg_cmp(a, op, b):
    return subprocess.run(["dpkg", "--compare-versions", a, op, b]).returncode == 0


def osv_query(f, name, ecosystem):
    vulns, token = [], None
    while True:
        q = {"package": {"name": name, "ecosystem": ecosystem}}
        if token:
            q["page_token"] = token
        d = f.json("https://api.osv.dev/v1/query", json.dumps(q))
        vulns += d.get("vulns", [])
        token = d.get("next_page_token")
        if not token:
            return vulns


def prefilter(f, by_src, sources):
    """One OSV querybatch (version-aware): which sources have ANY open USN in the Pro ecosystem."""
    hits = set()
    for i in range(0, len(sources), 500):
        chunk = sources[i:i + 500]
        q = {"queries": [{"package": {"name": s, "ecosystem": PRO}, "version": by_src[s]["version"]} for s in chunk]}
        res = f.json("https://api.osv.dev/v1/querybatch", json.dumps(q)).get("results", [])
        hits.update(s for s, r in zip(chunk, res) if any(v["id"].startswith("USN-") for v in r.get("vulns", [])))
    return hits


def fixed_in(vuln, ecosystem, name):
    for a in vuln.get("affected", []):
        if a["package"]["ecosystem"] == ecosystem and a["package"]["name"] == name:
            for r in a.get("ranges", []):
                for e in r.get("events", []):
                    if "fixed" in e:
                        return e["fixed"], a
            return None, a
    return None, None


def installed_packages():
    out = subprocess.run(
        ["dpkg-query", "-W", "-f", "${db:Status-Abbrev}\t${Package}\t${source:Package}\t${source:Version}\t${Version}\n"],
        capture_output=True, text=True, check=True).stdout
    rows = []
    for line in out.splitlines():
        st, binary, src, srcv, binv = line.split("\t")
        if st.startswith("ii"):
            rows.append((binary, src, srcv, binv))
    return rows


def read_package_list(path):
    rows = []
    for line in open(path):
        parts = line.rstrip("\n").split("\t")
        if len(parts) >= 3 and not line.startswith("#"):
            rows.append((parts[0], parts[1], parts[2], parts[3] if len(parts) > 3 else parts[2]))
    return rows


def shipped_backports(f):
    """{binary: version} from the published suite (empty when it doesn't exist yet)."""
    try:
        text = f.get(BACKPORTS_INDEX).decode()
    except Exception:
        return {}
    out, pkg = {}, None
    for line in text.splitlines():
        if line.startswith("Package: "):
            pkg = line.split(": ", 1)[1]
        elif line.startswith("Version: ") and pkg:
            out[pkg] = line.split(": ", 1)[1]
    return out


def local_recipes():
    out = {}
    d = os.path.join(HERE, "recipes")
    for fn in sorted(os.listdir(d)) if os.path.isdir(d) else []:
        if fn.endswith(".json"):
            r = json.load(open(os.path.join(d, fn)))
            out.setdefault(r["source"], []).append(r)
    return out


UBUNTU_TRACKER = "https://git.launchpad.net/ubuntu-cve-tracker/plain"
COMMIT_URL = re.compile(r"https://(?:github\.com|gitlab\.[^/\s]+|code\.[^/\s]+)/[^\s]+/commit/[0-9a-f]{7,40}")
PULL_URL = re.compile(r"(https://(?:github\.com/[^/\s]+/[^/\s]+/pull|code\.[^/\s]+/[^/\s]+/[^/\s]+/pulls)/\d+)")


def link_fix(line):
    """The fix a line links: a commit, or a pull request's .patch; None for anything else."""
    c, p = COMMIT_URL.search(line), PULL_URL.search(line)
    return c.group(0) if c else p.group(1) + ".patch" if p else None


def own_repositories(source):
    """The project's own repositories (upstreams.json): the only ones whose links in a CVE's reference
    list are taken as a fix. Anyone can put a link to their own repository into a CVE."""
    try:
        with open(os.path.join(HERE, "upstreams.json")) as fh:
            cfg = json.load(fh).get(source) or {}
    except OSError:
        cfg = {}
    return [u.rstrip("/") + "/" for u in ([f"https://github.com/{cfg['repo']}"] if cfg.get("repo") else [])
            + ([cfg["web"]] if cfg.get("web") else [])]


def tracker_patches(text, source, own=()):
    """Upstream fixes a file of Ubuntu's public CVE tracker lists for one source package, in its order.

    "Patches_<source>:" is followed by indented lines such as " upstream: <commit or pull request URL>
    (note)". A pull request becomes its ".patch", which holds every commit in it. When nothing is listed
    there, commits and pull requests of the project itself (own) among the references are used."""
    m = re.search(r"^Patches_" + re.escape(source) + r":[^\n]*\n((?:[ \t]+.*\n?)*)", text, re.M)
    out = []
    for line in (m.group(1).splitlines() if m else []):
        if not re.match(r"\s*upstream:", line):
            continue                        # "vendor:", "debdiff:", "break-fix:" ... are not plain upstream fixes
        url = link_fix(line)
        if url and url not in out:
            out.append(url)
    if not out:
        refs = re.search(r"^References:[^\n]*\n((?:[ \t]+.*\n?)*)", text, re.M)
        for line in (refs.group(1).splitlines() if refs else []):
            url = link_fix(line) if any(line.strip().startswith(o) for o in own) else None
            if url and url not in out:
                out.append(url)
    return out


def ubuntu_fixes(f, cve, source):
    """Public information only: the tracker's text file, never a Pro package or its patches."""
    for state in ("active", "retired"):
        try:
            text = f.get(f"{UBUNTU_TRACKER}/{state}/{cve}").decode("utf-8", "replace")
        except Exception as e:
            print(f"[watch] warning: Ubuntu's CVE tracker did not answer for {cve}: {e}", file=sys.stderr)
            return []
        if text:
            return tracker_patches(text, source, own_repositories(source))
    return []


def known_fixes(path=os.path.join(HERE, "known-fixes.json")):
    try:
        with open(path) as fh:
            return {k: v for k, v in json.load(fh).items() if k.startswith("CVE-")}
    except OSError:
        return {}


def merge_fixes(*lists):
    """Every fix once: the same commit under a short and a full id, or on two hosts, counts as one."""
    out, ids = [], []
    for url in [u for urls in lists for u in urls]:
        sha = url.rstrip("/").rsplit("/", 1)[-1]
        if "/commit/" in url and any(sha.startswith(i) or i.startswith(sha) for i in ids):
            continue
        if "/commit/" in url:
            ids.append(sha)
        elif url in out:
            continue
        out.append(url)
    return out


def debian_status(f, cve):
    d = f.json(f"https://api.osv.dev/v1/vulns/DEBIAN-{cve}")
    rel = {}
    for a in d.get("affected", []):
        eco = a["package"]["ecosystem"]
        if eco in DEBIAN_RELEASES:
            fx = [e["fixed"] for r in a.get("ranges", []) for e in r["events"] if "fixed" in e]
            rel[eco] = fx[0] if fx else None
    commits = []
    try:
        page = f.get(f"https://security-tracker.debian.org/tracker/{cve}").decode("utf-8", "replace")
        commits = sorted(set(re.findall(r"https://(?:github\.com|gitlab\.[^/\"<]+|git\.[^/\"<]+)/[^\"<\s]*/commit/[0-9a-f]{7,40}", page)))
    except Exception:
        pass
    return {"debian": rel, "fix_commits": commits, "triaged": bool(d)}


def madison(f, source):
    try:
        d = f.json(f"https://api.ftp-master.debian.org/madison?package={source}&f=json")
        suites = d[0].get(source, {}) if d else {}
        return {s: list(v)[0] for s, v in suites.items() if s in ("stable", "testing", "unstable") and v}
    except Exception:
        return {}


def strategy(cves, deb_versions):
    """Suggest how to build, best first. A human confirms in the issue."""
    deb13 = [c["debian"].get("Debian:13") for c in cves.values()]
    if deb13 and all(v and "+deb13u" in v for v in deb13):
        return "debian-stable-patches", "Debian stable fixed every CVE with targeted patches (+deb13uN): take them from its debian/patches and apply to the Ubuntu source."
    if all(c["fix_commits"] for c in cves.values()):
        return "upstream-commits", "Debian's or Ubuntu's public CVE tracker links upstream fixes for every CVE: cherry-pick them onto the Ubuntu source."
    unfixed = [k for k, c in cves.items() if not any(c["debian"].values())]
    if unfixed:
        untriaged = [k for k in unfixed if not cves[k]["triaged"]]
        return "not-fixed-in-debian", (f"Debian has no fix yet for {len(unfixed)} of {len(cves)} CVEs"
                                       + (f" ({len(untriaged)} not triaged)" if untriaged else "")
                                       + ": wait, or find the upstream fixes manually. Partial backports are allowed only if the version stays BELOW the USN fixed version.")
    return "upstream-release-only", ("Debian fixed it only by moving to a new upstream release ("
                                    + ", ".join(f"{k} {v}" for k, v in deb_versions.items()) +
                                    "). Rebuilding that would outrank future Ubuntu updates; prefer extracting the fix commits.")


def main():
    ap = argparse.ArgumentParser()
    g = ap.add_mutually_exclusive_group(required=True)
    g.add_argument("--installed", action="store_true")
    g.add_argument("--package-list")
    ap.add_argument("--source", action="append", help="only check these source packages")
    ap.add_argument("--json")
    ap.add_argument("--markdown-dir")
    ap.add_argument("--cache-dir")
    ap.add_argument("--no-debian", action="store_true", help="skip the Debian lookups")
    args = ap.parse_args()

    f = Fetcher(args.cache_dir)
    rows = installed_packages() if args.installed else read_package_list(args.package_list)
    by_src = {}
    for binary, src, srcv, binv in rows:
        e = by_src.setdefault(src, {"version": srcv, "binaries": {}})
        e["binaries"][binary] = binv
    sources = sorted(s for s in (args.source or by_src) if s in by_src)
    affected = prefilter(f, by_src, sources)
    shipped = shipped_backports(f)
    recipes = local_recipes()
    known = known_fixes()

    candidates, checked = [], 0
    for src in sources:
        checked += 1
        if src not in affected:
            continue
        have = by_src[src]
        pro = osv_query(f, src, PRO)
        if not pro:
            continue
        archive = osv_query(f, src, ARCHIVE)
        archive_fixed = [fx for v in archive for fx in [fixed_in(v, ARCHIVE, src)[0]] if fx]
        ucves = {v["id"]: v for v in pro if v["id"].startswith("UBUNTU-CVE-")}
        for v in pro:
            if not v["id"].startswith("USN-"):
                continue
            fixed, aff = fixed_in(v, PRO, src)
            if not fixed or dpkg_cmp(have["version"], "ge", fixed):
                continue
            # Already fixed in the normal archive at or above this version? Then it's not Pro-only.
            if any(dpkg_cmp(a, "ge", fixed) for a in archive_fixed):
                continue
            bins = [b["binary_name"] for b in (aff or {}).get("ecosystem_specific", {}).get("binaries", [])]
            hit = sorted(b for b in bins if b in have["binaries"]) or sorted(have["binaries"])
            cve_ids = sorted(c[len("UBUNTU-"):] for c, cv in ucves.items()
                             if v["id"] in cv.get("related", []) and fixed_in(cv, PRO, src)[0])
            cves = {c: (debian_status(f, c) if not args.no_debian else {"debian": {}, "fix_commits": [], "triaged": False})
                    for c in cve_ids}
            for c, info in cves.items():
                info["fix_commits"] = merge_fixes(info["fix_commits"], ubuntu_fixes(f, c, src),
                                                  known.get(c, {}).get(src, []))
            debv = {} if args.no_debian else madison(f, src)
            strat, why = strategy(cves, debv) if cves else ("unknown", "no per-CVE data")
            ours = None
            try:
                sys.path.insert(0, HERE)
                sys.dont_write_bytecode = True
                from obvers import backport_version
                ours = backport_version(fixed)
            except Exception:
                pass
            shipped_v = {b: shipped[b] for b in hit if b in shipped}
            covered = bool(shipped_v) and all(dpkg_cmp(sv, "ge", fixed) for sv in shipped_v.values())
            candidates.append({
                "source": src, "usn": v["id"], "summary": v.get("summary", ""),
                "archive_version": have["version"], "pro_fixed_version": fixed,
                "obuntu_version": ours, "installed_binaries": hit, "cves": cves,
                "debian_versions": debv, "strategy": strat, "strategy_note": why,
                "backport_shipped": shipped_v, "covered_by_backport": covered,
                "recipe_exists": src in recipes,
                "published": v.get("published", ""),
            })

    report = {"generated": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
              "sources_checked": checked, "candidates": candidates}
    if args.json:
        json.dump(report, open(args.json, "w"), indent=2)
    if args.markdown_dir:
        os.makedirs(args.markdown_dir, exist_ok=True)
        for c in candidates:
            if c["covered_by_backport"]:
                continue
            with open(os.path.join(args.markdown_dir, f"{c['source']}--{c['usn']}.md"), "w") as fh:
                fh.write(render_issue(c))
    for c in candidates:
        state = "COVERED" if c["covered_by_backport"] else ("RECIPE" if c["recipe_exists"] else "OPEN")
        print(f"{state:8} {c['source']:16} {c['usn']:12} Pro fix {c['pro_fixed_version']:34} "
              f"{len(c['cves']):3} CVEs  -> {c['strategy']}")
    print(f"[watch] {checked} source packages checked, {len(candidates)} Pro-only notices", file=sys.stderr)


def render_issue(c):
    lines = [
        f"<!-- obuntu-security-backport:{c['source']}:{c['usn']} -->",
        f"**{c['usn']}** ({c['summary']}) is fixed for Ubuntu 26.04 only in Ubuntu Pro "
        f"(`{c['pro_fixed_version']}`). Obuntu installs `{c['source']}` {c['archive_version']} "
        f"via: {', '.join(f'`{b}`' for b in c['installed_binaries'])}.",
        "",
        f"Proposed Obuntu version: `{c['obuntu_version']}` (above the USN fixed version, below any future Ubuntu archive update).",
        "",
        f"**Suggested strategy:** `{c['strategy']}`: {c['strategy_note']}",
        "",
        "| CVE | Debian trixie | Debian forky | upstream fix commits |",
        "|---|---|---|---|",
    ]
    for cve, s in c["cves"].items():
        d = s["debian"]
        lines.append(f"| [{cve}](https://ubuntu.com/security/{cve}) | {d.get('Debian:13') or ('-' if s['triaged'] else 'not triaged')} "
                     f"| {d.get('Debian:14') or '-'} | {' '.join(s['fix_commits'][:4]) or '-'} |")
    lines += [
        "",
        "Debian now: " + (", ".join(f"{k} `{v}`" for k, v in c["debian_versions"].items()) or "unknown"),
        "",
        "### To approve",
        f"- [ ] Read each patch; add `scripts/security-backports/recipes/{c['source']}.json` with pinned sha256s",
        "- [ ] Every CVE above is covered (or explain why one does not apply to 26.04)",
        "- [ ] `build-backport.sh` passes (upstream tests + smoke test)",
        "- [ ] Add the binaries to `security-backports.list` so the APT pin allows them",
        "",
        "_Opened by the security-backports watcher. Nothing is built or published until a human merges a recipe._",
    ]
    return "\n".join(lines) + "\n"


if __name__ == "__main__":
    main()
