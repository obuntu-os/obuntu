#!/usr/bin/env python3
"""Decisions of the backport pipeline (.github/workflows/security-backports.yml).

Everything that decides something lives here, as plain functions with tests, so the workflow
is only glue:

  plan      which packages need a (new) recipe built: new Pro-only notices, stale recipes,
            trial recipes nobody has built yet (one open PR per package at a time)
  evaluate  gates of a finished build + policy.json -> "auto-approve" or "needs-owner"
  body      the pull request text: route, CVEs, evidence, gates, what happens next
  retire    approved recipes Ubuntu has now fixed itself -> retired (kept as history)
  files-ok  a pipeline pull request may only touch recipes and the generated APT pin

Safe by default: unknown route, missing or failing gate, unproven CVE, dropped patches that
were only partly in the new release, feature releases, or a disabled policy all mean
"needs-owner". Nothing here approves anything the policy file does not name.

  pipeline.py plan     --status status.json [--recipes DIR] [--open-branches a,b] [--policy policy.json]
  pipeline.py evaluate --recipe R.json --gates gates.tsv [--policy policy.json]
  pipeline.py body     --recipe R.json --gates gates.tsv [--policy policy.json]
  pipeline.py record   --recipe R.json --gates gates.tsv [--run-id N]   (gate results into the recipe's evidence)
  pipeline.py owner-approve --recipe R.json --pr N       (the approval label: refuses failed gates)
  pipeline.py approve  --recipe R.json --by TEXT            (sets status approved)
  pipeline.py retire   [--recipes DIR] [--archive-versions FILE] [--apply] [--today YYYY-MM-DD]
  pipeline.py unpublished --index FILE|URL     (approved recipes not in the published suite yet, split auto / owner)
  pipeline.py files-ok FILE...
  pipeline.py progress --status status.json [--open-branches a,b] [--stuck s:N:K,..] [--failed s,..]
                       (adds obuntu_progress {state, note} to every notice, in place)
  pipeline.py fingerprint --status status.json SOURCE   (the "stuck" marker: newest esm and CVEs with a known fix)
"""
import argparse
import datetime
import glob
import json
import os
import re
import subprocess
import sys
import urllib.error
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
RECIPES = os.path.join(HERE, "recipes")
POLICY = os.path.join(HERE, "policy.json")
REQUIRED_GATES = ("patches", "build", "tests", "closure", "abi", "smoke")
DEFAULT_POLICY = {"enabled": True, "blocked": {}, "auto_approve_routes": [], "auto_retire": True, "max_new_per_run": 3,
                  "require_gates": list(REQUIRED_GATES)}
ALLOWED_PR_FILES = (re.compile(r"^scripts/security-backports/recipes/[a-z0-9][a-z0-9+.\-]*\.json$"),
                    re.compile(r"^overlay/etc/apt/preferences\.d/60-obuntu-security-backports$"),
                    # a hand-ported patch the recipe names (data, never run; the owner reads it in the pull request)
                    re.compile(r"^scripts/security-backports/patches/[a-z0-9][a-z0-9+.\-]*/[A-Za-z0-9][A-Za-z0-9+._\-]*\.patch$"))


def load_policy(path=POLICY):
    """policy.json over the safest defaults (no route auto-approves)."""
    pol = dict(DEFAULT_POLICY)
    try:
        with open(path) as f:
            pol.update({k: v for k, v in json.load(f).items() if not k.startswith("_")})
    except (OSError, ValueError):
        pol["enabled"] = False
    return pol


def load_recipes(directory=RECIPES):
    out = {}
    for fn in sorted(glob.glob(os.path.join(directory, "*.json"))):
        with open(fn) as f:
            r = json.load(f)
        out[r["source"]] = r
    return out


def dpkg_cmp(a, op, b):
    return subprocess.run(["dpkg", "--compare-versions", a, op, b]).returncode == 0


def esm_n(v):
    m = re.findall(r"esm(\d+)", v or "")
    return int(m[-1]) if m else 0


def route_label(recipe):
    """The route a recipe uses, as named in policy.json."""
    if recipe.get("kind") == "point-release":
        return "debian-rebuild" if recipe.get("upstream", {}).get("origin") == "debian" else "upstream-point-release"
    urls = [p.get("url", "") for p in recipe.get("patches", [])]
    if urls and all("deb.debian.org" in u for u in urls):
        return "debian-patch"
    if urls and all(re.match(r"https://(github\.com|gitlab\.[\w.]+|git\.[\w.]+)/", u) for u in urls):
        return "upstream-patch"
    return "hand-patch"


# --- plan ---------------------------------------------------------------------------------------

def known_fixes(notices):
    """CVEs of these notices with a known fix commit."""
    return {cve for c in notices for cve, info in c.get("cves", {}).items() if info.get("fix_commits")}


def fingerprint(status, source):
    """"<newest esm>:<CVEs with a known fix>" for a package: the stuck marker. A stuck package is
    tried again when either number grows (a newer notice, or a fix commit for a CVE turned up)."""
    notices = [c for c in status.get("candidates", []) if c["source"] == source and not c.get("covered_by_backport")]
    top = max([esm_n(c["pro_fixed_version"]) for c in notices] or [0])
    return f"{top}:{len(known_fixes(notices))}"


def _stuck(source, top, known, stuck):
    for x in stuck:
        parts = x.split(":")
        if parts[0] != source or len(parts) < 2:
            continue
        n = int(parts[1] or 0)
        k = int(parts[2]) if len(parts) > 2 and parts[2].isdigit() else None
        if top <= n and (k is None or known <= k):
            return True
    return False


def blocked_kind(entry):
    """policy.json "blocked": a string blocks the package; {"routes": [...], "reason": ...} blocks only
    those routes. When only point-release routes are blocked, the patch route may still be tried."""
    if isinstance(entry, dict) and entry.get("routes"):
        if set(entry["routes"]) <= {"debian-rebuild", "upstream-point-release"}:
            return "patch"
    return None


def plan(status, recipes, open_branches=(), policy=None, stuck=()):
    """Packages to build now. status: the watcher's status.json; recipes: {source: recipe}.

    stuck: ["source:N[:K]", ...] packages whose last attempt found no route at notice esm<N> with K
    CVEs that had a known fix; they are left alone until a newer notice or a new fix turns up
    (otherwise they would use up every run)."""
    policy = policy or load_policy()
    pending = {}
    for c in status.get("candidates", []):
        if not c.get("covered_by_backport"):
            pending.setdefault(c["source"], []).append(c)
    work = []
    blocked = policy.get("blocked", {})
    for source in sorted(pending):
        kind = None
        if source in blocked:
            kind = blocked_kind(blocked[source])
            if kind is None:
                continue                                  # the owner decided (policy.json "blocked"): not built again until removed
        notices = pending[source]
        top = max(esm_n(c["pro_fixed_version"]) for c in notices)
        known = known_fixes(notices)
        r = recipes.get(source)
        if f"backport/{source}" in set(open_branches):
            continue                                      # one pull request per package at a time
        if _stuck(source, top, len(known), stuck):
            continue
        part = (r or {}).get("evidence", {}).get("partial") if (r or {}).get("version_scheme") == "partial" else None
        if r is None:
            action, reason = "draft", "new Pro-only notice, no recipe yet"
        elif r.get("status") == "retired":
            action, reason = "draft", "a new Pro-only notice appeared after the recipe was retired"
        elif part and top <= int(part.get("seen_top_esm", 0)) and not (known & set(part.get("uncovered_cves", []))):
            # a partial backport: the later notices still have CVEs without a known fix
            if r.get("status") == "trial":
                action, reason = "build-existing", "trial recipe not built by the pipeline yet"
            else:
                continue
        elif part and known & set(part.get("uncovered_cves", [])):
            action, reason = "redraft", ("a fix is now known for " + ", ".join(sorted(known & set(part["uncovered_cves"])))
                                         + " (the partial backport can cover more)")
        elif esm_n(r["anchor_esm_version"]) < top:
            action, reason = "redraft", f"a newer notice (esm{top}) than the recipe covers (esm{esm_n(r['anchor_esm_version'])})"
        elif r.get("status") == "trial":
            action, reason = "build-existing", "trial recipe not built by the pipeline yet"
        else:
            continue                                      # approved and current: the publish job owns it
        item = {"source": source, "action": action, "reason": reason, "usns": sorted(c["usn"] for c in notices)}
        if kind:
            item["kind"] = kind
            item["reason"] += f" (point-release routes blocked in policy.json: {kind} route only)"
        work.append(item)
    return work[: int(policy.get("max_new_per_run", 3))]


# --- gates and decision --------------------------------------------------------------------------

def parse_gates(text):
    """{name: (status, detail)} from gates.tsv (last line of a name wins)."""
    out = {}
    for line in text.splitlines():
        f = line.split("\t", 3)
        if len(f) >= 3 and f[0] == "gate":
            out[f[1]] = (f[2], f[3] if len(f) > 3 else "")
    return out


def decide(recipe, gates, policy):
    """('auto-approve' | 'needs-owner' | 'blocked', [reasons])."""
    reasons, blockers = [], []
    required = policy.get("require_gates", REQUIRED_GATES)
    for name in required:
        st = gates.get(name, ("missing", ""))[0]
        if st == "fail" or st == "missing":
            blockers.append(f"gate {name}: {st}")
        elif st == "none" and name == "tests":
            reasons.append("the package's own tests did not run (no test suite result in the build log)")
    if "failed" in gates:
        blockers.append("the build script failed: " + gates["failed"][1])
    if blockers:
        return "blocked", blockers
    route = route_label(recipe)
    ev = recipe.get("evidence", {})
    if not policy.get("enabled", False):
        reasons.append("automatic approval is switched off in policy.json")
    elif route not in policy.get("auto_approve_routes", []):
        reasons.append(f"route {route!r} is not allowed to auto-approve (policy.json: {policy.get('auto_approve_routes', [])})")
    if ev.get("uncovered_cves"):
        reasons.append(f"{len(ev['uncovered_cves'])} CVE(s) not shown fixed by this route: {', '.join(ev['uncovered_cves'][:5])}")
    if ev.get("blocking"):
        reasons.append("Ubuntu patches conflict with the new release: " + ", ".join(ev["blocking"]))
    if ev.get("review"):
        reasons.append("a person must check: " + "; ".join(ev["review"]))
    if recipe.get("abi_allow_removed"):
        reasons.append("the recipe allows removal of internal symbols (reviewed by a person, never automatic): "
                       + ", ".join(a.get("symbol") or a.get("symbol_regex") for a in recipe["abi_allow_removed"]))
    if ev.get("feature_release"):
        reasons.append("feature release, not a point release: " + ev["feature_release"])
    if any(p.get("path") or p.get("ported_from") for p in recipe.get("patches", [])):
        reasons.append("a hand-ported patch is part of the recipe (a person reads it)")
    if recipe.get("tests") == "none":
        reasons.append("recipe says the package has no test suite")
    if recipe.get("status") == "approved":
        reasons.append("recipe is already approved")
    return ("needs-owner" if reasons else "auto-approve"), reasons


def record_gates(recipe, gates, run_id=""):
    """Keep the gate results in the recipe's evidence: the pull request diff shows them, and the
    history says what was proven for which recipe."""
    r = json.loads(json.dumps(recipe))
    ev = r.setdefault("evidence", {})
    ev["gates"] = {n: {"result": st, "detail": d[:200]} for n, (st, d) in sorted(gates.items()) if n in REQUIRED_GATES}
    if run_id:
        ev["gates_run"] = str(run_id)
    return r


def approve(recipe, by):
    recipe = dict(recipe)
    recipe["status"] = "approved"
    recipe["approved_by"] = by
    return recipe


def owner_approve(recipe, pr_number):
    """The owner added the approval label to the pull request. Refuses a recipe whose recorded
    gates did not all pass (the label approves evidence, it cannot override a failed gate)."""
    if recipe.get("status") != "trial":
        raise ValueError(f"recipe status is {recipe.get('status')!r}, not trial")
    gates = recipe.get("evidence", {}).get("gates", {})
    for name in REQUIRED_GATES:
        res = gates.get(name, {}).get("result", "missing")
        if res == "pass" or (name == "tests" and res == "none"):
            continue
        raise ValueError(f"gate {name} is {res}: the pipeline proved nothing for it")
    return approve(recipe, f"owner via PR #{int(pr_number)}")


# --- pull request text ----------------------------------------------------------------------------

def body(recipe, gates, decision, reasons):
    ev = recipe.get("evidence", {})
    lines = [f"<!-- obuntu-security-backport-pr:{recipe['source']} -->",
             f"## Security backport: {recipe['source']} ({', '.join(recipe['usns'])})", "",
             f"* **Route:** `{route_label(recipe)}` ({ev.get('route', recipe.get('kind', 'patch'))})",
             f"* **Ubuntu archive version:** `{recipe['archive_version']}`; Ubuntu Pro fixed version: `{recipe['anchor_esm_version']}`"]
    if recipe.get("kind") == "point-release":
        up = recipe["upstream"]
        if up.get("dsc"):
            lines.append(f"* **Packaging:** Debian's own source package `{up.get('debian_version', up['version'])}` rebuilt as it is "
                         f"(its `debian/` and test data); `.dsc` sha256 `{up['dsc']['sha256']}`")
        else:
            lines.append(f"* **New upstream release:** `{up['version']}` ({up['origin']}), sha256 `{up['tarball']['sha256']}`")
            lines.append(f"* **Ubuntu patches dropped (already in the release):** {', '.join(recipe.get('drop_patches') or []) or 'none'}")
        for a in recipe.get("abi_allow_removed", []):
            lines.append(f"* **Internal symbol removed (reviewed in the recipe):** `{a['library']}` `{a.get('symbol') or a.get('symbol_regex')}`: {a['reason']}")
    else:
        lines.append("* **Patches:** " + ", ".join(f"`{p['name']}`" for p in recipe.get("patches", [])))
        for p in recipe.get("patches", []):
            if p.get("ported_from"):
                lines.append(f"* **Hand-ported:** `{p['name']}` from {p['ported_from']['url']}: {p['ported_from']['change']}")
    lines.append(f"* **Obuntu version:** `{our_version(recipe)}`")
    part = ev.get("partial") if recipe.get("version_scheme") == "partial" else None
    if part:
        lines.append(f"* **Partial backport:** fixes {', '.join(part['covered_usns'])}. Still open (no fix known for "
                     f"{', '.join(part['uncovered_cves'])}): {', '.join(part['later_usns'])}. The version stays below "
                     "those notices' fixed versions, so `obuntu-security vulns` and scanners keep reporting them.")
    lines += ["", "### Decision", ""]
    if decision == "auto-approve":
        lines.append("All gates passed and the policy allows this route to approve itself: this pull request is approved "
                     "(`approved_by` starts with `policy:`) and is merged by the workflow, then published.")
    else:
        lines.append("**Waiting for the owner.** " + "; ".join(reasons) + ".")
        lines.append("")
        lines.append("To approve: read the evidence below, then add the label `approve-backport`. "
                     "To reject: close this pull request.")
    lines += ["", "### Gates (clean container build)", "", "| gate | result | detail |", "|---|---|---|"]
    for name in REQUIRED_GATES:
        st, detail = gates.get(name, ("missing", ""))
        lines.append(f"| {name} | {st} | {detail.replace('|', '/')[:160]} |")
    lines += ["", "### CVEs", "", "| CVE | evidence |", "|---|---|"]
    for cve, why in sorted(recipe.get("cves", {}).items()):
        lines.append(f"| {cve} | {why} |")
    if ev.get("uncovered_cves"):
        lines += ["", f"Not shown fixed: {', '.join(ev['uncovered_cves'])}"]
    if ev.get("ubuntu_patches"):
        lines += ["", "### Ubuntu patches against the new release", ""]
        lines += [f"* `{k}`: {v}" for k, v in sorted(ev["ubuntu_patches"].items())]
    lines += ["", "The build report (`BACKPORT-REPORT.txt`) and the full build log are attached to the workflow run."]
    return "\n".join(lines) + "\n"


# --- retirement -----------------------------------------------------------------------------------

def our_version(recipe):
    if recipe.get("kind") == "point-release":
        sys.path.insert(0, HERE)
        import pointrelease
        return pointrelease.point_version(recipe["archive_version"], recipe["upstream"]["version"], recipe.get("respin", 1))
    sys.path.insert(0, HERE)
    import obvers
    return obvers.make_version(recipe["anchor_esm_version"], recipe.get("respin", 1), recipe.get("version_scheme", "full"))


def retire_plan(recipes, archive_versions, cmp=dpkg_cmp):
    """Approved recipes whose package Ubuntu itself has now updated to our version or newer.

    From that moment apt takes Ubuntu's package (ours is below any such version by construction),
    so the allow-list entry can go. archive_versions: {source: highest version in Ubuntu's own
    release/security/updates pockets}."""
    out = []
    for source, r in sorted(recipes.items()):
        have = archive_versions.get(source)
        if r.get("status") != "approved" or not have:
            continue
        ours = our_version(r)
        if cmp(have, "ge", ours):
            out.append({"source": source, "ours": ours, "archive": have})
    return out


def apply_retire(recipe, archive_version, today):
    r = dict(recipe)
    r["status"] = "retired"
    r["retired_on"] = today
    r["retired_reason"] = f"Ubuntu's archive now has {archive_version}, which is at least our version; Ubuntu's own package replaces ours"
    return r


def launchpad_versions(sources, fetch=None):
    """Highest version of each source in Ubuntu 26.04's own pockets (Release, Security, Updates)."""
    fetch = fetch or (lambda u: urllib.request.urlopen(urllib.request.Request(u, headers={"User-Agent": "obuntu-security-backports"}),
                                                       timeout=60).read())
    out = {}
    for s in sources:
        url = ("https://api.launchpad.net/devel/ubuntu/+archive/primary?ws.op=getPublishedSources&source_name="
               f"{s}&exact_match=true&status=Published&distro_series=https://api.launchpad.net/devel/ubuntu/resolute")
        try:
            entries = json.loads(fetch(url)).get("entries", [])
        except Exception:
            continue
        vs = [e["source_package_version"] for e in entries if e.get("pocket") in ("Release", "Security", "Updates")]
        best = None
        for v in vs:
            if best is None or dpkg_cmp(v, "gt", best):
                best = v
        if best:
            out[s] = best
    return out


# --- publishing ------------------------------------------------------------------------------------

def read_index(src, fetch=None):
    """Text of the published suite's Packages index (a file or a URL).

    Only "not found" means nothing is published yet. Any other failure raises: treating an
    unreadable index as empty would ask to publish every approved recipe again, and an
    owner-approved publish waits for a reviewer and holds up every later pipeline run."""
    if os.path.exists(src):
        return open(src).read()
    fetch = fetch or (lambda u: urllib.request.urlopen(urllib.request.Request(u, headers={"User-Agent": "obuntu-security-backports"}),
                                                       timeout=60).read())
    try:
        return fetch(src).decode()
    except urllib.error.HTTPError as e:
        if e.code == 404:
            return ""
        raise


def is_uploaded(recipe, assets):
    """Are all of the recipe's packages, for both architectures, on the security-backports release?

    They then only wait for the next signed suite build. GitHub asset names have "." for "~"."""
    version = our_version(recipe).split(":", 1)[-1].replace("~", ".")
    return all(f"{b}_{version}_{arch}.deb" in assets or f"{b}_{version}_all.deb" in assets
               for b in recipe["binaries"] for arch in ("amd64", "arm64"))


def unpublished(recipes, index_text, assets=()):
    """Approved recipes whose version is not in the published suite's Packages index yet, and not
    uploaded for it either (assets: file names on the security-backports release).

    Returns {"auto": [sources], "owner": [sources]}: recipes approved by policy (approved_by starts
    with "policy:") publish without a reviewer, the rest wait on the protected environment."""
    pkgs = {}
    for block in index_text.split("\n\n"):
        m = re.search(r"^Package: (\S+)", block, re.M)
        v = re.search(r"^Version: (\S+)", block, re.M)
        if m and v:
            pkgs.setdefault(m.group(1), set()).add(v.group(1))
    out = {"auto": [], "owner": []}
    for source, r in sorted(recipes.items()):
        if r.get("status") != "approved":
            continue
        ours = our_version(r)
        if all(ours in pkgs.get(b, ()) for b in r["binaries"]) or is_uploaded(r, set(assets)):
            continue
        out["auto" if str(r.get("approved_by", "")).startswith("policy:") else "owner"].append(source)
    return out


# --- progress per notice (shown on every Obuntu machine) -------------------------------------------

PROGRESS_NOTES = {
    "published": "Obuntu's signed backport is published",
    "publishing": "Obuntu's backport is approved and goes out with the next suite build",
    "in-review": "Obuntu's backport is built and tested; it waits for review",
    "no-public-fix": "no public fix exists yet for {missing}; Ubuntu Pro uses its own, unpublished patch",
    "newer-release-only": "{missing} {is_are} fixed only in a newer release line ({where}); no patch for Ubuntu's version "
                          "is public yet (Ubuntu Pro uses its own)",
    "blocked": "held back: {reason}",
    "build-failed": "the automatic build failed; it needs work by hand (Obuntu's maintainers have been told)",
    "no-route": "needs a hand-ported fix",
    "queued": "queued: Obuntu builds a signed backport",
}


def _upstream(v):
    v = v.split(":", 1)[-1]
    return v.rsplit("-", 1)[0] if "-" in v else v


def newer_fixes(c, cve, cmp=None):
    """Debian releases that fix the CVE with an upstream version newer than Ubuntu's (an older one
    belongs to another package line, e.g. Qt 5's qtbase for qt6-base)."""
    cmp = cmp or dpkg_cmp
    ours = _upstream(c.get("archive_version") or "0")
    return {k: v for k, v in (c["cves"][cve].get("debian") or {}).items() if v and cmp(_upstream(v), "gt", ours)}


def progress(status, recipes, policy=None, open_branches=(), stuck=(), failed=(), cmp=None):
    """Annotate every candidate in the watcher's status.json with "obuntu_progress": {"state", "note"},
    so `obuntu-security vulns`, obuntu-diag and the Security Center can say, per notice, what Obuntu is
    doing about it instead of promising a backport that cannot be built (yet)."""
    policy = policy if policy is not None else load_policy()
    blocked = policy.get("blocked", {})
    stuck_src = {x.split(":")[0] for x in stuck}
    for c in status.get("candidates", []):
        src, r = c["source"], recipes.get(c["source"]) or {}
        missing = sorted(cve for cve, info in c.get("cves", {}).items() if not info.get("fix_commits"))
        entry = blocked.get(src)
        if c.get("covered_by_backport"):
            state = "published"
        elif r.get("status") == "approved" and c["usn"] in r.get("usns", []):
            state = "publishing"
        elif entry is not None and blocked_kind(entry) is None and f"backport/{src}" not in set(open_branches):
            state = "blocked"                             # (an open pull request asks the owner to lift the block)
        elif missing and not (r.get("kind") == "point-release" and c["usn"] in r.get("usns", [])):
            fixed_elsewhere = {cve: newer_fixes(c, cve, cmp) for cve in missing}
            state = "newer-release-only" if all(fixed_elsewhere.values()) else "no-public-fix"
        elif f"backport/{src}" in set(open_branches):
            state = "in-review"
        elif src in set(failed):
            state = "build-failed"
        elif src in stuck_src:
            state = "no-route"
        else:
            state = "queued"
        reason = entry.get("reason", "") if isinstance(entry, dict) else str(entry or "")
        reason = re.split(r"(?<=[.:])\s", reason, maxsplit=1)[0].rstrip(".:") or "accepted risk"
        def _list(xs):
            return ", ".join(xs[:3]) + (f" and {len(xs) - 3} more" if len(xs) > 3 else "")
        nothing = [cve for cve in missing if state == "no-public-fix" and not newer_fixes(c, cve, cmp)]
        shown = _list(nothing if state == "no-public-fix" else missing)
        where = ""
        if state == "newer-release-only":
            seen = sorted({f"{k.replace(':', ' ')} {v.split(':')[-1]}" for cve in missing
                           for k, v in newer_fixes(c, cve, cmp).items()})
            where = ", ".join(seen[:3])
        note = PROGRESS_NOTES[state].format(missing=shown, reason=reason, where=where, is_are="is" if len(missing) == 1 else "are")
        later = [cve for cve in missing if cve not in nothing] if state == "no-public-fix" else []
        if later:
            note += f"; {_list(later)} {'is' if len(later) == 1 else 'are'} fixed only in a newer release line"
        c["obuntu_progress"] = {"state": state, "note": note}
    return status


# --- what a pipeline PR may touch -----------------------------------------------------------------

def files_ok(files):
    bad = [f for f in files if not any(rx.match(f) for rx in ALLOWED_PR_FILES)]
    return (not bad), bad


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    p = sub.add_parser("plan"); p.add_argument("--status", required=True); p.add_argument("--recipes", default=RECIPES)
    p.add_argument("--open-branches", default=""); p.add_argument("--policy", default=POLICY)
    p.add_argument("--stuck", default="")
    for name in ("evaluate", "body"):
        p = sub.add_parser(name); p.add_argument("--recipe", required=True); p.add_argument("--gates", required=True)
        p.add_argument("--policy", default=POLICY)
    p = sub.add_parser("record"); p.add_argument("--recipe", required=True); p.add_argument("--gates", required=True)
    p.add_argument("--run-id", default="")
    p = sub.add_parser("owner-approve"); p.add_argument("--recipe", required=True); p.add_argument("--pr", required=True)
    p = sub.add_parser("approve"); p.add_argument("--recipe", required=True); p.add_argument("--by", required=True)
    p = sub.add_parser("retire"); p.add_argument("--recipes", default=RECIPES); p.add_argument("--archive-versions")
    p.add_argument("--apply", action="store_true"); p.add_argument("--today", default=datetime.date.today().isoformat())
    p.add_argument("--policy", default=POLICY)
    p = sub.add_parser("unpublished"); p.add_argument("--recipes", default=RECIPES); p.add_argument("--index", required=True,
                                                                                       help="file or URL of the suite's Packages index")
    p.add_argument("--assets", help="file with the names of the security-backports release's assets, one per line")
    p = sub.add_parser("files-ok"); p.add_argument("files", nargs="*")
    p = sub.add_parser("fingerprint"); p.add_argument("--status", required=True); p.add_argument("source")
    p = sub.add_parser("progress"); p.add_argument("--status", required=True); p.add_argument("--recipes", default=RECIPES)
    p.add_argument("--policy", default=POLICY); p.add_argument("--open-branches", default="")
    p.add_argument("--stuck", default=""); p.add_argument("--failed", default="")
    a = ap.parse_args(argv)

    if a.cmd == "plan":
        status = json.load(open(a.status))
        print(json.dumps(plan(status, load_recipes(a.recipes), [b for b in a.open_branches.split(",") if b], load_policy(a.policy),
                         [x for x in a.stuck.split(",") if x])))
    elif a.cmd in ("evaluate", "body"):
        recipe = json.load(open(a.recipe))
        gates = parse_gates(open(a.gates).read())
        decision, reasons = decide(recipe, gates, load_policy(a.policy))
        if a.cmd == "evaluate":
            print(json.dumps({"decision": decision, "reasons": reasons, "route": route_label(recipe)}))
        else:
            sys.stdout.write(body(recipe, gates, decision, reasons))
    elif a.cmd == "record":
        recipe = record_gates(json.load(open(a.recipe)), parse_gates(open(a.gates).read()), a.run_id)
        open(a.recipe, "w").write(json.dumps(recipe, indent=2) + "\n")
    elif a.cmd == "owner-approve":
        try:
            recipe = owner_approve(json.load(open(a.recipe)), a.pr)
        except ValueError as e:
            print(f"refused: {e}", file=sys.stderr)
            return 1
        open(a.recipe, "w").write(json.dumps(recipe, indent=2) + "\n")
    elif a.cmd == "approve":
        recipe = approve(json.load(open(a.recipe)), a.by)
        open(a.recipe, "w").write(json.dumps(recipe, indent=2) + "\n")
    elif a.cmd == "retire":
        if not load_policy(a.policy).get("auto_retire", True):
            print("[]")
            return 0
        recipes = load_recipes(a.recipes)
        versions = json.load(open(a.archive_versions)) if a.archive_versions else \
            launchpad_versions([s for s, r in recipes.items() if r.get("status") == "approved"])
        todo = retire_plan(recipes, versions)
        if a.apply:
            for t in todo:
                path = os.path.join(a.recipes, f"{t['source']}.json")
                r = apply_retire(json.load(open(path)), t["archive"], a.today)
                open(path, "w").write(json.dumps(r, indent=2) + "\n")
        print(json.dumps(todo))
    elif a.cmd == "unpublished":
        try:
            text = read_index(a.index)
        except Exception as e:
            print(f"cannot read the published suite's index ({e}): publishing nothing this run", file=sys.stderr)
            return 1
        assets = open(a.assets).read().split() if a.assets else ()
        print(json.dumps(unpublished(load_recipes(a.recipes), text, assets)))
    elif a.cmd == "progress":
        st = progress(json.load(open(a.status)), load_recipes(a.recipes), load_policy(a.policy),
                      [b for b in a.open_branches.split(",") if b], [x for x in a.stuck.split(",") if x],
                      [x for x in a.failed.split(",") if x])
        tmp = a.status + ".tmp"
        with open(tmp, "w") as f:
            json.dump(st, f, indent=2)
        os.replace(tmp, a.status)
    elif a.cmd == "fingerprint":
        print(fingerprint(json.load(open(a.status)), a.source))
    elif a.cmd == "files-ok":
        ok, bad = files_ok(a.files)
        if not ok:
            print("not allowed in a pipeline pull request: " + ", ".join(bad), file=sys.stderr)
        return 0 if ok else 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
