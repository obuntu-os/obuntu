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
sys.path.insert(0, HERE)
from difftools import change_key, is_patch  # noqa: E402
STATUS = "https://obuntu.dev/security-backports/status.json"
TEST_GLOBS = ["test/*", "tests/*", "*/test/*", "*/tests/*", "testing/*", "unittest/*", "unittests/*", "*/unittests/*"]
UA = "obuntu-security-backports"


def get(url):
    for attempt in range(5):
        try:
            headers = {"User-Agent": UA}
            if url.startswith("https://api.github.com/") and os.environ.get("GITHUB_TOKEN"):
                headers["Authorization"] = "Bearer " + os.environ["GITHUB_TOKEN"]
            return urllib.request.urlopen(urllib.request.Request(url, headers=headers), timeout=120).read()
        except urllib.error.HTTPError as e:
            if e.code not in (429, 500, 502, 503, 504) or attempt == 4:
                raise
        except urllib.error.URLError:
            if attempt == 4:
                raise
        time.sleep(3 * (attempt + 1))


# Upstreams whose own git web sometimes answers with a bot check: the same commits from their
# official GitHub mirror.
MIRRORS = {"https://git.ffmpeg.org/gitweb/ffmpeg.git": "https://github.com/FFmpeg/FFmpeg",
           "https://code.ffmpeg.org/FFmpeg/FFmpeg": "https://github.com/FFmpeg/FFmpeg"}


def patch_url(commit_url):
    """A commit page -> the URL of its plain patch.

    GitHub/GitLab: .../commit/<sha> -> .../commit/<sha>.patch. gitweb: .../commit/<sha> (or
    ;a=commit;h=<sha>) -> .../patch/<sha>, cgit: /commit/?id=<sha> -> /patch/?id=<sha>: on those hosts
    "<sha>.patch" is not a patch but an HTML page (git.ffmpeg.org serves a bot check that differs on
    every request, so its sha256 never matched again at build time)."""
    for web, mirror in MIRRORS.items():         # official GitHub mirrors: stable patches, no bot check
        m = re.match(re.escape(web) + r"/commit/([0-9a-fA-F]{7,40})(?:\.patch)?$", commit_url)
        if m:
            return f"{mirror}/commit/{m.group(1)}.patch"
    m = re.match(r"(https?://[^?#]+/gitweb/[^/?#]+)/commit/([0-9a-fA-F]{7,40})(?:\.patch)?$", commit_url)
    if m:
        return f"{m.group(1)}/patch/{m.group(2)}"
    if re.search(r"[?;]a=commit(?:diff)?(?:;|&|$)", commit_url):
        return re.sub(r"([?;])a=commit(?:diff)?(?=;|&|$)", r"\1a=patch", commit_url)
    if "/commit/?id=" in commit_url:
        return commit_url.replace("/commit/?id=", "/patch/?id=")
    if "/commit/" in commit_url and not commit_url.endswith(".patch"):
        return commit_url + ".patch"
    return commit_url


def covered_prefix(notices, missing):
    """The oldest notices whose every CVE has a fix, in order, up to the first one that does not.

    A partial backport is versioned at the newest of these notices' Pro fix (esmN -> obuntuN), so it
    stays below every later notice's fixed version and the scanner keeps flagging those."""
    out = []
    for c in sorted(notices, key=lambda c: esm_n(c["pro_fixed_version"])):
        if any(cve in missing for cve in c.get("cves", {})):
            break
        out.append(c["usn"])
    return out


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
    patches, bad, good, seen = [], {}, set(), {}
    for url, cve in commits.items():
        try:
            data = fetch(url)
        except urllib.error.HTTPError as e:
            if e.code not in (403, 404, 410):
                raise
            data = b""
        if not is_patch(data):
            print(f"WARNING: {url} is not a patch (HTML page, bot check or error): not used", file=sys.stderr)
            bad.setdefault(cve, 0)
            bad[cve] += 1
            continue
        sha = re.sub(r"[^0-9a-zA-Z]", "", url.rstrip("/").rsplit("/", 1)[-1].replace(".patch", "").split("=")[-1])[:9]
        key = change_key(data)
        if key in seen:
            print(f"{url}: same change as {seen[key]} (a cherry-pick to another branch): used once", file=sys.stderr)
            good.add(cve)
            continue
        seen[key] = url
        good.add(cve)
        patches.append((commit_date(data), {"name": f"obuntu-{cve}-{sha}.patch", "url": url,
                                           "sha256": hashlib.sha256(data).hexdigest(), "exclude": exclude}))
    # a CVE none of whose fix commits could be fetched as a patch has no fix
    for cve in bad:
        if cve not in good and cve not in missing:
            missing.append(cve)
            cves[cve] = "fix commit is not available as a patch"
    patches = [p for _, p in sorted(patches, key=lambda x: x[0])]
    for tar_url, member in debian:
        with tempfile.NamedTemporaryFile() as t:
            t.write(fetch(tar_url)); t.flush()
            data = tarfile.open(t.name).extractfile(member).read()
        patches.append({"name": "obuntu-" + os.path.basename(member), "url": tar_url, "member": member,
                        "sha256": hashlib.sha256(data).hexdigest(), "exclude": exclude})
    # Every runtime package of the source, not only the ones the scanned install has: the fix may be
    # in a library this install lacks (qt6-base: QtXml), and a sibling left on Ubuntu's version would
    # break strict "= version" dependencies (ffmpeg's -extra alternatives). apt only upgrades what is installed.
    import routes
    dsc = routes.ubuntu_dsc(source, top["archive_version"], fetch)
    binaries = sorted({b for c in notices for b in c.get("installed_binaries", [])}
                      | set(routes.runtime_binaries(dsc) if dsc else []))
    recipe = {"source": source, "status": "trial", "approved_by": "",
              "archive_version": top["archive_version"], "anchor_esm_version": top["pro_fixed_version"], "respin": 1,
              "usns": sorted(c["usn"] for c in notices), "cves": dict(sorted(cves.items())),
              "patches": patches, "binaries": binaries}
    if len(notices) < len([c for c in status["candidates"] if c["source"] == source]):
        # only some of the package's notices: a version that stays below the later notices' fixes
        recipe["version_scheme"] = "partial"
    return recipe, missing


def draft_patch_route(source, status, debian=(), exclude=TEST_GLOBS, usns=(), fetch=get):
    """The patch route. Without explicit usns, a notice is only claimed when every one of its CVEs
    has a fix: if some do not, the recipe covers the oldest fully fixed notices (a partial backport,
    evidence.partial says what is left) or, when even the oldest is not covered, there is no route.

    Returns (recipe or None, CVEs without a fix among the claimed notices)."""
    cache = {}

    def cached(u):
        if u not in cache:
            cache[u] = fetch(u)
        return cache[u]
    recipe, missing = draft(source, status, debian, exclude, fetch=cached, usns=usns)
    if usns or not missing:
        return recipe, missing
    notices = [c for c in status["candidates"] if c["source"] == source]
    prefix = covered_prefix(notices, missing)
    if not prefix:
        return None, missing
    recipe, still = draft(source, status, debian, exclude, fetch=cached, usns=prefix)
    later = sorted(c["usn"] for c in notices if c["usn"] not in prefix)
    recipe["evidence"] = {"route": "patch (partial)",
                          "partial": {"covered_usns": prefix, "later_usns": later, "uncovered_cves": sorted(missing),
                                      "seen_top_esm": max(esm_n(c["pro_fixed_version"]) for c in notices)}}
    return recipe, still


def parse_abi_allow(text):
    """LIB=SYMBOL=REASON, or LIB=re:REGEX[@NAMESPACE]=REASON for a C++ library whose new release hides its internals."""
    lib, sym, reason = text.split("=", 2)
    if sym.startswith("re:"):
        rx, _, ns = sym[3:].partition("@")
        entry = {"library": lib, "symbol_regex": rx}
        if ns:
            entry["namespace"] = ns
    else:
        entry = {"library": lib, "symbol": sym}
    entry["reason"] = reason
    return entry


def draft_point(source, status, usns=(), verify=True, fetch=get):
    """A "point-release" recipe: the fixed release of the same branch, with its evidence."""
    import shutil
    import subprocess
    sys.path.insert(0, HERE)
    import pointrelease
    import routes
    notices = [c for c in status["candidates"] if c["source"] == source and (not usns or c["usn"] in usns)]
    if not notices:
        raise SystemExit(f"{source}: no Pro-only notice in the status index")
    top = max(notices, key=lambda c: esm_n(c["pro_fixed_version"]))
    cves = {}
    for c in notices:
        for cve, info in c.get("cves", {}).items():
            # as patch addresses: a gitweb page is HTML, and then the fix's title cannot be read
            cves.setdefault(cve, []).extend(patch_url(u) for u in info.get("fix_commits") or [])
    ubuntu_up = pointrelease.split_version(top["archive_version"])[1]
    ubuntu_up = re.sub(r"[+~](dfsg|ds)\d*$", "", ubuntu_up)
    plan = routes.plan_route(source, cves, ubuntu_up, fetch_fn=fetch)
    if plan["route"] != "point-release":
        return None, plan
    debian_source = plan["origin"] == "debian"
    if debian_source:
        # Debian's own source package, rebuilt as it is (its debian/, its test data): only the version changes
        dsc_raw = fetch(plan["dsc_url"])
        dsc_text = dsc_raw.decode()
        new_up = pointrelease.dsc_upstream_version(dsc_text)
        upstream = {"version": new_up, "origin": "debian", "packaging": "debian", "debian_version": plan["debian_version"],
                    "dsc": {"url": plan["dsc_url"], "sha256": hashlib.sha256(dsc_raw).hexdigest()}}
    else:
        suffix = re.search(r"[+~](dfsg|ds)\d*$", pointrelease.split_version(top["archive_version"])[1])
        new_up = plan["target"] + (suffix.group(0) if suffix else "")
        data = fetch(plan["tarball_url"])
        upstream = {"version": new_up, "origin": plan["origin"],
                    "tarball": {"url": plan["tarball_url"], "sha256": hashlib.sha256(data).hexdigest()}}
    evidence = {"route": f"point-release ({plan['origin']})", "release": plan["target"],
                **({"packaging": f"Debian's own source package {plan['debian_version']} (its debian/ and test data); Ubuntu's packaging is not used"}
                   if debian_source else {}),
                "releases_between": plan["versions_between"], "cves": plan["cves"],
                "uncovered_cves": plan["uncovered_cves"],
                **({"feature_release": plan["feature_release"]} if plan.get("feature_release") else {}),
                "abi": "checked by the build: SONAMEs unchanged and no exported symbol removed versus Ubuntu's binaries",
                "tests": "the package's own test suite must run and pass in the build (recipe tests=run)",
                **({"review": plan["review"]} if plan.get("review") else {})}
    drop, all_runtime = [], []
    if verify and not debian_source:
        tmp = tempfile.mkdtemp(prefix="obuntu-draft-")
        try:
            tree = routes.ubuntu_source(source, top["archive_version"], os.path.join(tmp, "ubuntu"), fetch)
            newtree = os.path.join(tmp, "new")
            os.makedirs(newtree)
            with tempfile.NamedTemporaryFile(suffix=os.path.basename(plan["tarball_url"])) as t:
                t.write(data); t.flush()
                subprocess.run(["tar", "-xf", t.name, "-C", newtree, "--strip-components=1"], check=True)
            shutil.copytree(os.path.join(tree, "debian"), os.path.join(newtree, "debian"))
            sp = os.path.join(newtree, "debian", "patches", "series")
            dsc = next(f for f in os.listdir(os.path.dirname(tree)) if f.endswith(".dsc"))
            all_runtime = routes.runtime_binaries(open(os.path.join(os.path.dirname(tree), dsc)).read())
            series = [l.split("#")[0].split()[0] for l in open(sp) if l.split("#")[0].strip()] if os.path.exists(sp) else []
            result = pointrelease.plan_patches(newtree, os.path.join(newtree, "debian", "patches"), series)
            evidence["ubuntu_patches"] = result
            drop = sorted(k for k, v in result.items() if v in ("drop", "partial"))
            if any(v == "conflict" for v in result.values()):
                evidence["blocking"] = [k for k, v in result.items() if v == "conflict"]
            if any(v == "partial" for v in result.values()):
                evidence["review"] = evidence.get("review", []) + [f"{k}: only part of it is in the release; drop_patches assumes the rest is test-only"
                                      for k, v in result.items() if v == "partial"]
        finally:
            shutil.rmtree(tmp, ignore_errors=True)
    # Every runtime package of the source: a sibling left on Ubuntu's version while one is upgraded would
    # break strict "= version" dependencies; apt only ever upgrades the ones that are installed.
    if debian_source:
        all_runtime = routes.runtime_binaries(dsc_text)
    binaries = sorted({b for c in notices for b in c.get("installed_binaries", [])} | set(all_runtime))
    recipe = {"source": source, "kind": "point-release", "status": "trial", "approved_by": "",
              "archive_version": top["archive_version"], "anchor_esm_version": top["pro_fixed_version"], "respin": 1,
              "usns": sorted(c["usn"] for c in notices),
              "cves": {k: (f"fixed in {v['fixed_in']} ({v['by']})" if k in plan["cves"] and v.get("same_branch", True)
                           else "NOT shown to be fixed by this release") for k, v in
                       {c: plan["cves"].get(c, {}) for c in sorted(cves)}.items()},
              "upstream": upstream,
              "drop_patches": drop, "tests": plan["tests"], "patches": [], "binaries": binaries, "evidence": evidence}
    return recipe, plan


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("source")
    ap.add_argument("--status", default=STATUS)
    ap.add_argument("--debian-tar", action="append", default=[])
    ap.add_argument("--debian-member", action="append", default=[])
    ap.add_argument("--exclude", action="append")
    ap.add_argument("--usn", action="append", default=[],
                    help="only these notices (a partial backport stays below the later notices' fixed version, so the scanner still flags them)")
    ap.add_argument("--kind", choices=("auto", "patch", "point-release"), default="auto",
                    help="auto: fix patches when they all exist and apply to Ubuntu's source, else the fixed point release")
    ap.add_argument("--no-verify", action="store_true", help="do not download Ubuntu's source to test the patches")
    ap.add_argument("--abi-allow", action="append", default=[], metavar="LIB=SYMBOL=REASON",
                    help="a symbol that is internal and that the new release removes; the build only accepts it if no public header names it, "
                         "and the recipe then never approves itself")
    ap.add_argument("--out")
    a = ap.parse_args()
    if len(a.debian_tar) != len(a.debian_member):
        ap.error("--debian-tar and --debian-member come in pairs")
    status = json.loads(open(a.status).read() if os.path.exists(a.status) else get(a.status))
    if a.kind in ("auto", "point-release") and not a.debian_tar:
        recipe, plan = draft_point(a.source, status, a.usn, verify=not a.no_verify)
        if recipe is not None and a.abi_allow:
            recipe["abi_allow_removed"] = [parse_abi_allow(x) for x in a.abi_allow]
        if recipe is None:
            print(f"{a.source}: no point-release route: {plan['why']}", file=sys.stderr)
            if a.kind == "point-release":
                sys.exit(1)
        elif a.kind == "auto" and recipe["evidence"]["uncovered_cves"] and not a.usn:
            # a release that is not shown to fix every CVE can never be approved (build-backport.sh
            # refuses it): fix patches that fully cover at least the oldest notice are better
            alt, _ = draft_patch_route(a.source, status, exclude=a.exclude or TEST_GLOBS)
            if alt is not None and alt["patches"]:
                print(f"{a.source}: point release {recipe['upstream']['version']} does not prove "
                      f"{len(recipe['evidence']['uncovered_cves'])} CVE(s) fixed; using fix patches instead", file=sys.stderr)
                return write_patch_recipe(a, alt, [])
        if recipe is not None:
            text = json.dumps(recipe, indent=2) + "\n"
            if a.out:
                open(a.out, "w").write(text)
                u = recipe["evidence"]["uncovered_cves"]
                print(f"wrote {a.out}: point release {recipe['upstream']['version']} ({recipe['upstream']['origin']}), "
                      f"{len(recipe['cves']) - len(u)}/{len(recipe['cves'])} CVEs shown fixed"
                      + (f"; NOT shown: {', '.join(u)}" if u else "") + f"; drop {recipe['drop_patches']}")
            else:
                sys.stdout.write(text)
            return
    recipe, missing = draft_patch_route(a.source, status, list(zip(a.debian_tar, a.debian_member)), a.exclude or TEST_GLOBS,
                                        usns=a.usn)
    if recipe is None or not recipe["patches"]:
        print(f"{a.source}: no route: no point release proves the fixes and no fix commits are known"
              + (f" (none for {', '.join(sorted(missing))})" if missing else "") + "; needs a hand-ported patch", file=sys.stderr)
        sys.exit(0 if a.kind == "auto" else 1)
    write_patch_recipe(a, recipe, missing)


def write_patch_recipe(a, recipe, missing):
    if missing:
        print(f"WARNING: no fix commit known for {', '.join(missing)}: a partial backport must not claim the USN", file=sys.stderr)
    part = recipe.get("evidence", {}).get("partial")
    if part:
        print(f"partial backport: covers {', '.join(part['covered_usns'])}; later notices {', '.join(part['later_usns'])} "
              f"stay open (no fix known for {', '.join(part['uncovered_cves'])})", file=sys.stderr)
    text = json.dumps(recipe, indent=2) + "\n"
    if a.out:
        open(a.out, "w").write(text)
        print(f"wrote {a.out}: {len(recipe['patches'])} patches, usns {recipe['usns']}")
    else:
        sys.stdout.write(text)


if __name__ == "__main__":
    main()
