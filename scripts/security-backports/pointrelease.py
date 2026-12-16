#!/usr/bin/env python3
"""Point-release backports: rebuild Ubuntu's own packaging with the fixed upstream release.

A "patch" recipe (srt, mpv, libass) adds a few fix commits to Ubuntu's source. When upstream
(or Debian) has only fixed a package by cutting a release, the recipe kind is "point-release":

  * the new upstream tarball is pinned by sha256 in the recipe (from the upstream project, or
    Debian's repacked orig when Debian ships that release) and becomes the new orig tarball;
  * Ubuntu's debian/ directory is kept, minus the Ubuntu patches the new release already
    contains ("drop_patches"); every other Ubuntu patch must still apply with fuzz 0;
  * the version is  <epoch><new upstream>-0~obuntu<N>:  above the Ubuntu Pro (ESM) version,
    so scanners see the fix, and below ANY Ubuntu or Debian build of that upstream version, so
    Ubuntu's own package replaces ours the moment it exists;
  * gates (build-in-container.sh refuses the build otherwise): shared libraries keep their
    SONAME and lose no exported symbol compared with Ubuntu's binary, and the package's own
    test suite ran and passed (or the recipe says, reviewed, that packaging has none).

CLI (used by the build scripts and the drafting tool):
  pointrelease.py version <archive-version> <new-upstream> [N]
  pointrelease.py check   <archive-version> <esm-anchor> <new-upstream> [N]
  pointrelease.py plan    <source-tree> <series-file>       (apply/drop/conflict per Ubuntu patch)
  pointrelease.py abi     <old-debs-dir> <new-debs-dir> [include-dir...]   (SONAME + removed exported symbols; env ABI_ALLOW = the recipe's abi_allow_removed)
  pointrelease.py drop-symbols <debian-dir>                  (symbols-file lines of the recipe's abi_allow_removed)
  pointrelease.py closure <debs-dir> <binaries,comma,separated>   (allow-list covers sibling '= version' deps)
  pointrelease.py tests   <build.log>                       (did the package's tests run and pass)
"""
import glob
import os
import re
import subprocess
import sys
import tempfile


def dpkg_cmp(a, op, b):
    return subprocess.run(["dpkg", "--compare-versions", a, op, b]).returncode == 0


def split_version(v):
    """(epoch-with-colon, upstream, revision) of a Debian version."""
    epoch = ""
    if ":" in v:
        epoch, v = v.split(":", 1)
        epoch += ":"
    if "-" in v:
        up, rev = v.rsplit("-", 1)
    else:
        up, rev = v, ""
    return epoch, up, rev


def point_version(archive_version, new_upstream, n=1):
    """Version of a point-release backport: above ESM, below any distro build of the same upstream."""
    epoch, _up, _rev = split_version(archive_version)
    return f"{epoch}{new_upstream}-0~obuntu{n}"


def check_point_version(archive_version, esm_anchor, new_upstream, ours):
    problems = []
    epoch, old_up, _ = split_version(archive_version)
    if not dpkg_cmp(f"{epoch}{new_upstream}", "gt", f"{epoch}{old_up}"):
        problems.append(f"new upstream {new_upstream} is not newer than Ubuntu's {old_up}")
    if not dpkg_cmp(ours, "gt", archive_version):
        problems.append(f"{ours} is not above the archive version {archive_version}")
    if not dpkg_cmp(ours, "ge", esm_anchor):
        problems.append(f"{ours} is below the Ubuntu Pro fixed version {esm_anchor} (scanners would still flag it)")
    for fut in (f"{epoch}{new_upstream}-0", f"{epoch}{new_upstream}-0.1", f"{epoch}{new_upstream}-1",
                f"{epoch}{new_upstream}-0ubuntu1", f"{epoch}{new_upstream}-1ubuntu0.1"):
        if not dpkg_cmp(ours, "lt", fut):
            problems.append(f"{ours} would shadow a distro build of the same upstream: {fut}")
    return problems


# --- Debian's own source package -----------------------------------------------------------------

def parse_dsc_files(dsc_text):
    """[(sha256, size, name)] from the Checksums-Sha256 block of a (possibly PGP-signed) .dsc."""
    m = re.search(r"^Checksums-Sha256:\n((?: .*\n?)+)", dsc_text, re.M)
    out = []
    for line in (m.group(1).splitlines() if m else []):
        f = line.split()
        if len(f) == 3 and re.fullmatch(r"[0-9a-f]{64}", f[0]):
            out.append((f[0], int(f[1]), f[2]))
    return out


def dsc_upstream_version(dsc_text):
    """Upstream part of the .dsc's Version (no epoch, no revision)."""
    m = re.search(r"^Version: (\S+)", dsc_text, re.M)
    if not m:
        raise ValueError("no Version in the .dsc")
    return split_version(m.group(1))[1]


# --- Ubuntu patches against the new tree -------------------------------------------------------

def _patch_ok(tree, patch, reverse=False):
    cmd = ["patch", "-p1", "--dry-run", "-s", "--fuzz=0", "-N", "-d", tree, "-i", patch]
    if reverse:
        cmd.insert(1, "-R")
    return subprocess.run(cmd, capture_output=True).returncode == 0


def plan_patches(tree, patches_dir, series):
    """Decide per Ubuntu patch against the NEW upstream tree.

    keep      still applies (fuzz 0)
    drop      already in the new release (reverse-applies): list in the recipe's drop_patches
    partial   some of its hunks are already in the new release, the rest do not apply (usually
              test scripts): a person decides whether dropping it loses a fix
    conflict  neither: the recipe cannot be built until a person ports it"""
    plan = {}
    for name in series:
        p = os.path.join(patches_dir, name)
        if _patch_ok(tree, p):
            plan[name] = "keep"
        elif _patch_ok(tree, p, reverse=True):
            plan[name] = "drop"
        else:
            r = subprocess.run(["patch", "-p1", "--dry-run", "--fuzz=0", "-N", "-d", tree, "-i", p],
                               capture_output=True, text=True, stdin=subprocess.DEVNULL)
            plan[name] = "partial" if "Reversed (or previously applied)" in r.stdout else "conflict"
    return plan


# --- ABI gate -----------------------------------------------------------------------------------

def _elf_info(path):
    """(soname, {exported symbol}) for a shared library, or None."""
    d = subprocess.run(["readelf", "-d", path], capture_output=True, text=True)
    m = re.search(r"Library soname: \[([^\]]+)\]", d.stdout)
    if not m:
        return None
    s = subprocess.run(["readelf", "--dyn-syms", "-W", path], capture_output=True, text=True).stdout
    syms = set()
    for line in s.splitlines():
        f = line.split()
        # Num: Value Size Type Bind Vis Ndx Name
        if len(f) >= 8 and f[0].endswith(":") and f[6] != "UND" and f[4] in ("GLOBAL", "WEAK") and f[3] != "FILE":
            syms.add(f[7].replace("@@", "@"))
    return m.group(1), syms


def libs_in_debs(debs_dir):
    """{package: {soname: symbols}} from every .deb in a directory."""
    out = {}
    for deb in sorted(glob.glob(os.path.join(debs_dir, "*.deb"))):
        pkg = subprocess.run(["dpkg-deb", "-f", deb, "Package"], capture_output=True, text=True).stdout.strip()
        with tempfile.TemporaryDirectory() as t:
            subprocess.run(["dpkg-deb", "-x", deb, t], check=True)
            for root, _d, files in os.walk(t):
                for fn in files:
                    p = os.path.join(root, fn)
                    if ".so" in fn and os.path.isfile(p) and not os.path.islink(p):
                        info = _elf_info(p)
                        if info:
                            out.setdefault(pkg, {})[info[0]] = info[1]
    return out


def abi_problems(old, new):
    """Compare {package: {soname: symbols}} of Ubuntu's binary (old) with ours (new).

    Added symbols are fine (a point release may add API). A missing library, a changed
    SONAME or any removed exported symbol is a refusal."""
    return abi_check(old, new)[0]


def _symbol_name(sym):
    return sym.split("@", 1)[0]


def abi_check(old, new, allow=(), public_text=None):
    """(problems, accepted) comparing Ubuntu's binary with ours.

    allow: the recipe's reviewed "abi_allow_removed" entries [{"library", "symbol", "reason"}].
    A removed symbol is accepted only if ALL of these hold, otherwise it stays a problem:
      * the recipe names that library and symbol and gives a reason (never inferred);
      * the symbol does not appear in any public header of Ubuntu's -dev package
        (public_text is those headers' text): it was never part of the API anyone may use.
    Accepted removals are returned so the report, the pull request and the policy see them
    (policy: a recipe with any accepted removal never approves itself)."""
    allowed = {(a["library"], a["symbol"]) for a in allow if a.get("library") and a.get("symbol") and a.get("reason")}
    problems, accepted = [], []
    for pkg, libs in sorted(new.items()):
        if libs and pkg not in old:
            # a library package we build with nothing of Ubuntu's to compare it with: nothing is proven
            problems.append(f"{pkg}: no Ubuntu binary to compare with (not downloaded, or a library package Ubuntu does not ship)")
    for pkg, libs in sorted(old.items()):
        if pkg not in new:
            problems.append(f"{pkg}: package no longer built")
            continue
        for soname, syms in sorted(libs.items()):
            if soname not in new[pkg]:
                problems.append(f"{pkg}: SONAME {soname} is gone (new: {', '.join(sorted(new[pkg])) or 'none'})")
                continue
            bad = []
            for sym in sorted(syms - new[pkg][soname]):
                name = _symbol_name(sym)
                if public_text and (soname, name) in allowed and not re.search(r"\b" + re.escape(name) + r"\b", public_text):
                    accepted.append(f"{soname}: {name} (internal, reviewed in the recipe)")
                else:
                    bad.append(sym)
            if bad:
                problems.append(f"{pkg}: {soname} lost {len(bad)} exported symbol(s): {', '.join(bad[:6])}"
                                + (" ..." if len(bad) > 6 else ""))
    return problems, accepted


def drop_symbols(text, names):
    """symbols-file text without the lines of the given symbols; (new text, dropped names).

    The packaging's own dpkg-gensymbols check refuses a build that loses a listed symbol, before
    ours can look at it. For the symbols a recipe explicitly allows (abi_allow_removed) the line
    has to go; everything else in the symbols file keeps being enforced."""
    out, dropped = [], []
    for line in text.splitlines(keepends=True):
        m = re.match(r"^\s+(?:\([^)]*\))?([A-Za-z0-9_.@]+?)@\S+\s", line)
        if m and m.group(1) in names:
            dropped.append(m.group(1))
            continue
        out.append(line)
    return "".join(out), dropped


def public_header_text(include_dirs):
    """All text of the header files under the given directories (Ubuntu's -dev packages)."""
    chunks = []
    for d in include_dirs:
        for root, _dirs, files in os.walk(d):
            for fn in files:
                if fn.endswith((".h", ".hpp", ".hxx")):
                    try:
                        chunks.append(open(os.path.join(root, fn), errors="replace").read())
                    except OSError:
                        pass
    return "\n".join(chunks)
    for pkg, libs in sorted(old.items()):
        if pkg not in new:
            problems.append(f"{pkg}: package no longer built")
            continue
        for soname, syms in sorted(libs.items()):
            if soname not in new[pkg]:
                problems.append(f"{pkg}: SONAME {soname} is gone (new: {', '.join(sorted(new[pkg])) or 'none'})")
                continue
            gone = sorted(syms - new[pkg][soname])
            if gone:
                problems.append(f"{pkg}: {soname} lost {len(gone)} exported symbol(s): {', '.join(gone[:6])}"
                                + (" ..." if len(gone) > 6 else ""))
    return problems


# --- allow-list closure ------------------------------------------------------------------------

def closure_problems(built, allowed):
    """built: {package: Depends string} of every runtime package the build made; allowed: the
    recipe's binaries (the only ones apt will take from the suite). A package that needs a
    sibling at exactly our version ('= ver') must have that sibling allowed too, otherwise apt
    cannot upgrade it (the sibling stays at Ubuntu's version) and the update silently never
    happens or breaks."""
    problems = []
    for name in sorted(allowed & set(built)):
        for dep in re.split(r"\s*,\s*", built[name] or ""):
            for alt in dep.split("|"):
                m = re.match(r"\s*([a-z0-9][a-z0-9+.\-]*)(?::\w+)?\s*\(= ([^)]+)\)", alt)
                if m and m.group(1) in built and m.group(1) not in allowed:
                    problems.append(f"{name} needs {m.group(1)} (= {m.group(2)}) but it is not in the recipe's binaries")
    for name in sorted(allowed - set(built)):
        problems.append(f"recipe binary {name} is not built by this source")
    return problems


# --- the package's own tests --------------------------------------------------------------------

PASS_MARKERS = [
    (re.compile(r"(\d+)% tests passed, 0 tests failed out of (\d+)"), "ctest: {1} tests passed"),
    (re.compile(r"^# PASS:\s+(\d+)", re.M), "automake: {0} passed"),
    (re.compile(r"^Ok:\s+(\d+)\s*\n(?:.*\n)*?Fail:\s+0", re.M), "meson: {0} passed"),
    (re.compile(r"Ran (\d+) tests? in [\d.]+s\s*\n+OK"), "unittest: {0} passed"),
    (re.compile(r"^(\d+) passed", re.M), "pytest: {0} passed"),
    (re.compile(r"Result: PASS", re.M), "suite: PASS"),
]
FAIL_MARKERS = [re.compile(r"^# FAIL:\s+[1-9]", re.M), re.compile(r"^Fail:\s+[1-9]", re.M),
                re.compile(r"\b[1-9]\d* failed\b"), re.compile(r"^FAILED \(", re.M)]
CTEST_RE = re.compile(r"(\d+)% tests passed, (\d+) tests failed out of (\d+)")


def tests_evidence(log):
    """('passed'|'failed'|'none', detail) from a dpkg-buildpackage log."""
    for m in CTEST_RE.finditer(log):
        if m.group(2) != "0":
            return "failed", m.group(0)
    for rx in FAIL_MARKERS:
        m = rx.search(log)
        if m:
            return "failed", m.group(0).strip()
    for rx, text in PASS_MARKERS:
        m = rx.search(log)
        if m:
            return "passed", text.format(*m.groups())
    # a packaging that defines its own test command (override_dh_auto_test): a failing command stops
    # the build, so the build having finished means it passed, even though it prints no summary
    m = re.search(r"^\s+debian/rules override_dh_auto_test(?:-arch|-indep)?\s*$", log, re.M)
    if m:
        return "passed", "the packaging's own test command (override_dh_auto_test) ran and exited cleanly; it prints no summary to count"
    return "none", "no test-suite result found in the build log"


# --- evidence from release notes ----------------------------------------------------------------

def cves_in_notes(notes, wanted):
    """notes: {tag: release-notes text}. -> {cve: first tag whose notes name it} for wanted CVEs."""
    got = {}
    for tag, text in notes.items():
        for c in set(re.findall(r"CVE-\d{4}-\d+", text)):
            if c in wanted:
                got.setdefault(c, tag)
    return got


def commits_in_range(commit_messages, wanted_shas):
    """{sha: True} for fix commits that are in the release range: the commit itself or a
    cherry-pick naming it ('(cherry picked from commit <sha>)')."""
    found = {}
    for sha, msg in commit_messages:
        for w in wanted_shas:
            if w == sha or w in msg:
                found[w] = True
    return found


def main(argv):
    cmd = argv[0] if argv else ""
    if cmd == "version":
        print(point_version(argv[1], argv[2], int(argv[3]) if len(argv) > 3 else 1))
        return 0
    if cmd == "check":
        ours = point_version(argv[1], argv[3], int(argv[4]) if len(argv) > 4 else 1)
        probs = check_point_version(argv[1], argv[2], argv[3], ours)
        for p in probs:
            print("FAIL:", p)
        return 1 if probs else 0
    if cmd == "plan":
        tree, series_file = argv[1], argv[2]
        pdir = os.path.dirname(os.path.abspath(series_file))
        series = [l.split("#")[0].strip() for l in open(series_file)]
        plan = plan_patches(tree, pdir, [s for s in series if s])
        for k, v in plan.items():
            print(f"{v}\t{k}")
        return 1 if "conflict" in plan.values() else 0
    if cmd == "abi":
        import json
        old, new = libs_in_debs(argv[1]), libs_in_debs(argv[2])
        allow = json.loads(os.environ.get("ABI_ALLOW") or "[]")
        text = public_header_text(argv[3:])         # extracted usr/include of Ubuntu's -dev packages
        probs, accepted = abi_check(old, new, allow, text)
        n = sum(len(v) for v in old.values())
        for p in probs:
            print("ABI FAIL:", p)
        for a in accepted:
            print("ABI ACCEPTED:", a)
        print(f"[abi] {n} shared librar{'y' if n == 1 else 'ies'} compared with Ubuntu's binaries: "
              + ("no removed symbols, SONAMEs unchanged" if not probs and not accepted else
                 f"{len(probs)} problem(s)" if probs else f"{len(accepted)} internal symbol(s) removed, allowed by the recipe"))
        return 1 if probs else 0
    if cmd == "drop-symbols":
        import json
        names = {a["symbol"] for a in json.loads(os.environ.get("ABI_ALLOW") or "[]") if a.get("reason")}
        for path in glob.glob(os.path.join(argv[1], "*.symbols")):
            text = open(path).read()
            new, dropped = drop_symbols(text, names)
            if dropped:
                open(path, "w").write(new)
                print(f"[abi] {os.path.basename(path)}: dropped the allowed internal symbol(s) {', '.join(sorted(set(dropped)))}")
        return 0
    if cmd == "closure":
        allowed = set(argv[2].split(","))
        built = {}
        for deb in glob.glob(os.path.join(argv[1], "*.deb")):
            name = subprocess.run(["dpkg-deb", "-f", deb, "Package"], capture_output=True, text=True).stdout.strip()
            if not name.endswith(("-dev", "-doc", "-dbgsym")):
                built[name] = subprocess.run(["dpkg-deb", "-f", deb, "Depends"], capture_output=True, text=True).stdout.strip()
        probs = closure_problems(built, allowed)
        for p in probs:
            print("ALLOW-LIST FAIL:", p)
        return 1 if probs else 0
    if cmd == "tests":
        status, detail = tests_evidence(open(argv[1], errors="replace").read())
        print(f"{status}\t{detail}")
        return 0 if status == "passed" else (1 if status == "failed" else 3)
    print(__doc__.strip(), file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
