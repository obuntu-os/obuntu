#!/usr/bin/env python3
"""Pick the right backport route for a source package and collect the evidence.

Order of preference (draft-recipe.py uses this):
  1. patch        Debian or upstream fix commits that apply to Ubuntu's source (recipe kind "patch");
  2. debian       Debian already shipped a release that fixes every CVE: take Debian's orig tarball
                  of that release and Ubuntu's packaging ("point-release", origin debian);
  3. upstream     the fixed point release of the SAME branch (same SONAMEs) straight from the
                  project ("point-release", origin upstream);
  4. manual       nothing above proves the fix: a person has to port it.

Evidence per CVE, first that applies: Debian security tracker (the Debian version that fixed it),
the release notes of the upstream releases, the CVE text ("fixed in version X"), a fix commit
found in the release (cherry-pick trailers). Nothing is guessed: a CVE with no evidence is listed
as uncovered and the recipe cannot be approved until a person has dealt with it.
"""
import json
import os
import re
import subprocess
import sys
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
UA = "obuntu-security-backports"


def load_upstreams():
    with open(os.path.join(HERE, "upstreams.json")) as f:
        return json.load(f)


def vkey(v):
    """Sort key for dotted upstream versions."""
    return tuple((0, int(x), "") if x.isdigit() else (1, 0, x) for x in re.split(r"[.]", v))


def norm_upstream(debian_version):
    """Upstream part of a Debian version without epoch, revision and +dfsg/+ds repack suffixes."""
    v = debian_version.split(":", 1)[-1]
    v = v.rsplit("-", 1)[0] if "-" in v else v
    return re.sub(r"[+~](dfsg|ds|repack)\d*$", "", v)


def debian_fixed(tracker_html, source):
    """Debian version (unstable) that fixed the CVE for this source package, or None."""
    for row in re.findall(r"<tr>(.*?)</tr>", tracker_html, re.S):
        cells = [re.sub(r"<[^>]+>", "", c).strip() for c in re.findall(r"<td[^>]*>(.*?)</td>", row, re.S)]
        if len(cells) >= 4 and cells[0] == source and cells[1] == "source" and cells[2] == "(unstable)" and cells[3] not in ("", "0") and not cells[3].startswith("("):
            return cells[3]
    return None


def description_fixed(tracker_html):
    """'fixed in version X' / 'before X' in the CVE text, as a last resort."""
    m = re.search(r"<td><b>Description</b></td><td>(.*?)</td>", tracker_html, re.S)
    if not m:
        return None
    text = re.sub(r"<[^>]+>", "", m.group(1))
    m2 = re.search(r"(?:fixed in|fixed in version|fixed in release|before|prior to) (?:version )?v?(\d+(?:\.\d+)+)", text)
    return m2.group(1) if m2 else None


def branch_versions(cfg, tags):
    """Released versions in the allowed branch, oldest first."""
    rx = re.compile("^" + re.escape(cfg["tag"]).replace(r"\{v\}", r"(?P<v>[\d.]+)") + "$")
    out = set()
    for t in tags:
        m = rx.match(t)
        if m and re.match(cfg["branch"], m.group("v")):
            out.add(m.group("v"))
    return sorted(out, key=vkey)


def git_tags(repo):
    r = subprocess.run(["git", "ls-remote", "--tags", f"https://github.com/{repo}.git"], capture_output=True, text=True)
    return [l.split("refs/tags/")[1] for l in r.stdout.splitlines() if "refs/tags/" in l and not l.endswith("^{}")]


def fetch(url):
    headers = {"User-Agent": UA}
    if url.startswith("https://api.github.com/") and os.environ.get("GITHUB_TOKEN"):   # CI: raises the API rate limit
        headers["Authorization"] = "Bearer " + os.environ["GITHUB_TOKEN"]
    return urllib.request.urlopen(urllib.request.Request(url, headers=headers), timeout=120).read()


def release_notes(repo, tag_fmt, versions, fetch=fetch):
    """{tag: notes} from GitHub releases (only used when the project names CVEs in them)."""
    notes = {}
    for v in versions:
        tag = tag_fmt.format(v=v)
        try:
            d = json.loads(fetch(f"https://api.github.com/repos/{repo}/releases/tags/{tag}"))
            notes[v] = d.get("body") or ""
        except Exception as e:
            print(f"warning: no release notes for {tag}: {e}", file=sys.stderr)
    return notes


def commit_messages(repo, base_tag, head_tag, fetch=fetch):
    """[(sha, message)] of all commits between two tags (100 per page; at most 40 pages)."""
    out = []
    for page in range(1, 41):
        try:
            d = json.loads(fetch(f"https://api.github.com/repos/{repo}/compare/{base_tag}...{head_tag}?per_page=100&page={page}"))
        except Exception as e:
            print(f"warning: commits {base_tag}...{head_tag} page {page}: {e}", file=sys.stderr)
            break
        got = [(c["sha"], c["commit"]["message"]) for c in d.get("commits", [])]
        out += [m for m in got if m not in out[-100:]]
        if len(got) < 100 or len(out) >= d.get("total_commits", 0):
            break
    return out


def patch_subjects(data):
    """Commit titles in a ".patch" file (one per commit), unfolded and without "[PATCH n/m]"."""
    text = data.decode("utf-8", "replace") if isinstance(data, bytes) else data
    found = re.findall(r"^From [0-9a-f]{40} .*?^Subject: (.*?)(?=\n\S|\n\n)", text, re.M | re.S)
    return [re.sub(r"^\[PATCH[^\]]*\]\s*", "", re.sub(r"\s+", " ", s).strip()) for s in found]


def fixes_in_release(urls, msgs, fetch_fn=fetch):
    """(fix titles or ids found in the release, those not found) for a CVE's fix URLs.

    A fix is in the release when a commit there is it or names its id (cherry-pick trailer), or has
    exactly its title: a maintenance branch gets a new id for every fix, and a pull request's own ids
    are not the ones that were merged."""
    titles = {re.sub(r"\s+", " ", m.split("\n", 1)[0]).strip() for _, m in msgs}
    found, absent = [], []
    for url in urls:
        sha = url.rstrip("/").rsplit("/", 1)[-1].removesuffix(".patch")
        if "/commit/" in url and any(sid.startswith(sha) or sha in msg for sid, msg in msgs):
            found.append(sha[:9])
            continue
        try:
            subjects = patch_subjects(fetch_fn(url if url.endswith(".patch") else url + ".patch"))
        except Exception:
            subjects = []
        if not subjects:
            absent.append(sha[:9])
        for s in subjects:
            (found if s in titles else absent).append(s)
    return found, absent


def plan_route(source, cves, ubuntu_up, fetch_fn=fetch, tags_fn=git_tags, cfgs=None):
    """cves: {cve: [fix commit urls]}. Returns the route decision with evidence.

    ubuntu_up: upstream version of Ubuntu's package (e.g. 3.6.5)."""
    cfgs = cfgs or load_upstreams()
    cfg = cfgs.get(source)
    if not cfg:
        return {"route": "manual", "why": "no upstream configured for this source (scripts/security-backports/upstreams.json)"}
    if cfg.get("why_not") or not cfg.get("tarball"):
        return {"route": "manual", "why": cfg.get("why_not", "no release tarball configured")}
    versions = [v for v in branch_versions(cfg, tags_fn(cfg["repo"])) if vkey(v) > vkey(ubuntu_up)]
    if not versions:
        return {"route": "manual", "why": f"no newer release than {ubuntu_up} in the allowed branch {cfg['branch']}"}
    latest = versions[-1]
    notes = release_notes(cfg["repo"], cfg["tag"], versions, fetch_fn) if cfg.get("notes") else {}
    from_notes = {}
    for v in versions:
        for c in set(re.findall(r"CVE-\d{4}-\d+", notes.get(v, ""))):
            from_notes.setdefault(c, v)
    msgs = None
    ev, uncovered, review = {}, [], []
    for cve, commits in sorted(cves.items()):
        fixed_in, by = None, None
        try:
            page = fetch_fn(f"https://security-tracker.debian.org/tracker/{cve}").decode("utf-8", "replace")
        except Exception:
            page = ""
        dv = debian_fixed(page, cfg.get("debian_source", source))
        if dv:
            fixed_in, by = norm_upstream(dv), f"Debian {dv}"
        if not fixed_in and cve in from_notes:
            fixed_in, by = from_notes[cve], f"release notes {from_notes[cve]}"
        if not fixed_in:
            d = description_fixed(page)
            if d:
                fixed_in, by = d, "CVE text"
        # Debian often fixes a CVE with a release of another branch, while the fix is in ours as well
        if commits and (not fixed_in or not re.match(cfg["branch"], fixed_in)):
            if msgs is None:
                msgs = commit_messages(cfg["repo"], cfg["tag"].format(v=ubuntu_up), cfg["tag"].format(v=latest), fetch_fn)
            found, absent = fixes_in_release(commits, msgs, fetch_fn)
            if found:
                fixed_in, by = latest, f"fix commit in {latest}: " + "; ".join(found)
                if absent:
                    review.append(f"{cve}: not every listed commit is in {latest}: " + "; ".join(absent))
        if fixed_in and re.match(cfg["branch"], fixed_in) is None and vkey(fixed_in) <= vkey(ubuntu_up):
            fixed_in, by = None, None            # fixed before Ubuntu's own version: not this notice
        if fixed_in and not re.match(cfg["branch"], fixed_in):
            # fixed in a different branch (e.g. a newer minor): the same-branch release only covers it if
            # a same-branch release names it; so it counts as uncovered
            uncovered.append(cve)
            ev[cve] = {"fixed_in": fixed_in, "by": by, "same_branch": False}
            continue
        if fixed_in:
            ev[cve] = {"fixed_in": fixed_in, "by": by}
        else:
            uncovered.append(cve)
    covering = [e["fixed_in"] for e in ev.values() if e.get("same_branch", True)]
    target = max(covering, key=vkey) if covering else latest
    target = target if target in versions else next((v for v in versions if vkey(v) >= vkey(target)), latest)
    debian_orig = cfg.get("debian_orig")
    # the covering release, or the next one that has a tarball (Debian packaged only some releases)
    covering_target = target
    origin, url = "upstream", None
    deb = None
    for cand in [v for v in versions if vkey(v) >= vkey(covering_target)]:
        # Debian's own full source package for this release (its debian/ and its test data) is the best route
        if debian_orig:
            deb = debian_dsc(cfg.get("debian_source", source), cand, fetch_fn)
            if deb:
                origin, url, target = "debian", deb[1], cand
                break
        if cfg.get("tarball"):
            try:
                fetch_fn(cfg["tarball"].format(v=cand))
            except Exception:
                continue
            origin, url, target = "upstream", cfg["tarball"].format(v=cand), cand
            break
    if not url:
        return {"route": "manual", "why": f"no downloadable tarball for {covering_target} or a later release in the branch"}
    if not covering:
        return {"route": "manual", "why": f"neither Debian, the release notes, the CVE text nor the commits show any of the {len(cves)} CVEs fixed in "
                f"{', '.join(versions)} (newest same-branch release {latest}); the fixes are not in a release of this branch yet",
                "latest_release": latest}
    return {"route": "point-release", "origin": origin, "target": target, "tarball_url": None if origin == "debian" else url, "dsc_url": url if origin == "debian" else None,
            "debian_version": deb[0] if deb else None,
            "versions_between": versions, "cves": ev, "uncovered_cves": sorted(uncovered), "review": review, "tests": cfg.get("tests", "run"),
            "feature_release": cfg.get("why_feature")}


def debian_dsc(source, upstream, fetch_fn=fetch):
    """(debian version, .dsc URL) of Debian's own source package for exactly this upstream release, or None."""
    try:
        text = fetch_fn(f"https://api.ftp-master.debian.org/madison?package={source}&text=on&s=unstable,testing,stable").decode()
    except Exception:
        return None
    best = None
    for line in text.splitlines():
        f = [c.strip() for c in line.split("|")]
        if len(f) >= 4 and f[0] == source and "source" in f[3] and norm_upstream(f[1]) == upstream:
            if best is None or ("~deb" not in f[1] and "~deb" in best):
                best = f[1]
    if not best:
        return None
    prefix = source[:4] if source.startswith("lib") else source[0]
    url = f"https://deb.debian.org/debian/pool/main/{prefix}/{source}/{source}_{best.split(':', 1)[-1]}.dsc"
    try:
        fetch_fn(url)
    except Exception:
        return None
    return best, url


def runtime_binaries(dsc_text):
    """Runtime binary packages a source builds (no -dev/-doc/-dbg/-dbgsym), from its Package-List."""
    sec = re.search(r"^Package-List:\n((?: .*\n?)+)", dsc_text, re.M)
    out = []
    for line in (sec.group(1).splitlines() if sec else []):
        f = line.split()
        if len(f) >= 2 and f[1] == "deb" and not re.search(r"-(dev|doc|doc-html|dbg|dbgsym|examples)$", f[0]):
            out.append(f[0])
    return sorted(out)


def ubuntu_dsc(source, archive_version, fetch_fn=fetch):
    """Text of Ubuntu's .dsc for this exact version, or None when the archive does not have it."""
    ver = archive_version.split(":", 1)[-1]
    prefix = source[:4] if source.startswith("lib") else source[0]
    for comp in ("main", "universe"):
        try:
            return fetch_fn(f"http://archive.ubuntu.com/ubuntu/pool/{comp}/{prefix}/{source}/{source}_{ver}.dsc").decode()
        except Exception:
            continue
    return None


def ubuntu_source(source, archive_version, dest, fetch_fn=fetch):
    """Download Ubuntu's source package and unpack it WITHOUT applying its patches into dest/tree."""
    ver = archive_version.split(":", 1)[-1]
    prefix = source[:4] if source.startswith("lib") else source[0]
    for comp in ("main", "universe"):
        base = f"http://archive.ubuntu.com/ubuntu/pool/{comp}/{prefix}/{source}/"
        try:
            dsc = fetch_fn(f"{base}{source}_{ver}.dsc").decode()
        except Exception:
            continue
        os.makedirs(dest, exist_ok=True)
        open(os.path.join(dest, f"{source}_{ver}.dsc"), "w").write(dsc)
        sec = re.search(r"^Files:\n((?: .*\n?)+)", dsc, re.M)
        files = [l.split()[2] for l in (sec.group(1).splitlines() if sec else []) if len(l.split()) == 3]
        for f in files:
            open(os.path.join(dest, f), "wb").write(fetch_fn(base + f))
        subprocess.run(["dpkg-source", "-x", "--skip-patches", "--no-check", f"{source}_{ver}.dsc", "tree"],
                       cwd=dest, check=True, capture_output=True)
        return os.path.join(dest, "tree")
    raise RuntimeError(f"Ubuntu source {source} {archive_version} not found in the archive")


if __name__ == "__main__":
    print(__doc__)
