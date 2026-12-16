#!/usr/bin/env python3
"""Draft a security-backport recipe (status "trial") for one source package.

  draft-recipe.py SOURCE [--status FILE|URL] [--debian-tar URL --debian-member PATH ...]
                         [--exclude GLOB ...] [--out recipes/SOURCE.json]

Reads the watcher's status.json (default: https://obuntu.dev/security-backports/status.json),
takes EVERY Ubuntu Pro-only notice for SOURCE (or just the --usn ones), anchors the version at the highest ESM one (a
backport must cover all of them or the scanner still flags the package), and pins the fix
patches by sha256:
  * upstream fix commits the watcher found (GitHub/GitLab ".patch"), oldest first;
  * Debian stable security patches named with --debian-tar/--debian-member (when Debian fixed
    it with targeted patches).
It downloads every patch to hash it, and writes a "trial" recipe. A human still reads the
patches, checks they apply (build-backport.sh does that in a container), and sets "approved".
Test files are excluded by default (the older Ubuntu source rarely matches them).
"""
import argparse
import email.utils
import hashlib
import json
import os
import re
import sys
import tarfile
import tempfile
import time
import urllib.error
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
STATUS = "https://obuntu.dev/security-backports/status.json"
TEST_GLOBS = ["test/*", "tests/*", "*/test/*", "*/tests/*", "testing/*", "unittest/*", "unittests/*", "*/unittests/*"]
UA = "obuntu-security-backports"


def get(url):
    for attempt in range(5):
        try:
            return urllib.request.urlopen(urllib.request.Request(url, headers={"User-Agent": UA}), timeout=120).read()
        except urllib.error.HTTPError as e:
            if e.code not in (429, 500, 502, 503, 504) or attempt == 4:
                raise
        except urllib.error.URLError:
            if attempt == 4:
                raise
        time.sleep(3 * (attempt + 1))


def patch_url(commit_url):
    """https://github.com/o/r/commit/<sha> -> .../<sha>.patch (GitLab and cgit-style hosts too)."""
    if "/commit/" in commit_url and not commit_url.endswith(".patch"):
        return commit_url + ".patch"
    return commit_url


def commit_date(data):
    m = re.search(rb"^Date:\s*(.+)$", data, re.M)
    try:
        return email.utils.parsedate_to_datetime(m.group(1).decode()).timestamp() if m else 0
    except (TypeError, ValueError):
        return 0


def esm_n(v):
    m = re.findall(r"esm(\d+)", v)
    return int(m[-1]) if m else 0


def draft(source, status, debian=(), exclude=TEST_GLOBS, fetch=get, usns=()):
    notices = [c for c in status["candidates"] if c["source"] == source and (not usns or c["usn"] in usns)]
    if not notices:
        raise SystemExit(f"{source}: no Pro-only notice in the status index")
    top = max(notices, key=lambda c: esm_n(c["pro_fixed_version"]))
    cves, commits, missing = {}, {}, []
    for c in notices:
        for cve, info in c.get("cves", {}).items():
            fc = info.get("fix_commits") or []
            cves[cve] = "upstream " + ", ".join(u.rsplit("/", 1)[-1][:9] for u in fc) if fc else "see Debian patch"
            if not fc and not debian:
                missing.append(cve)
            for u in fc:
                commits[patch_url(u)] = cve
    patches = []
    for url, cve in commits.items():
        data = fetch(url)
        patches.append((commit_date(data), {"name": f"obuntu-{cve}-{url.rsplit('/', 1)[-1][:9]}.patch", "url": url,
                                           "sha256": hashlib.sha256(data).hexdigest(), "exclude": exclude}))
    patches = [p for _, p in sorted(patches, key=lambda x: x[0])]
    for tar_url, member in debian:
        with tempfile.NamedTemporaryFile() as t:
            t.write(fetch(tar_url)); t.flush()
            data = tarfile.open(t.name).extractfile(member).read()
        patches.append({"name": "obuntu-" + os.path.basename(member), "url": tar_url, "member": member,
                        "sha256": hashlib.sha256(data).hexdigest(), "exclude": exclude})
    binaries = sorted({b for c in notices for b in c.get("installed_binaries", [])})
    recipe = {"source": source, "status": "trial", "approved_by": "",
              "archive_version": top["archive_version"], "anchor_esm_version": top["pro_fixed_version"], "respin": 1,
              "usns": sorted(c["usn"] for c in notices), "cves": dict(sorted(cves.items())),
              "patches": patches, "binaries": binaries}
    return recipe, missing


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("source")
    ap.add_argument("--status", default=STATUS)
    ap.add_argument("--debian-tar", action="append", default=[])
    ap.add_argument("--debian-member", action="append", default=[])
    ap.add_argument("--exclude", action="append")
    ap.add_argument("--usn", action="append", default=[],
                    help="only these notices (a partial backport stays below the later notices' fixed version, so the scanner still flags them)")
    ap.add_argument("--out")
    a = ap.parse_args()
    if len(a.debian_tar) != len(a.debian_member):
        ap.error("--debian-tar and --debian-member come in pairs")
    status = json.loads(open(a.status).read() if os.path.exists(a.status) else get(a.status))
    recipe, missing = draft(a.source, status, list(zip(a.debian_tar, a.debian_member)), a.exclude or TEST_GLOBS, usns=a.usn)
    if missing:
        print(f"WARNING: no fix commit known for {', '.join(missing)}: a partial backport must not claim the USN", file=sys.stderr)
    text = json.dumps(recipe, indent=2) + "\n"
    if a.out:
        open(a.out, "w").write(text)
        print(f"wrote {a.out}: {len(recipe['patches'])} patches, usns {recipe['usns']}")
    else:
        sys.stdout.write(text)


if __name__ == "__main__":
    main()
