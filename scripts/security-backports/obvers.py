#!/usr/bin/env python3
"""Version scheme for Obuntu security backports.

A backport must sort
  * ABOVE the version in Ubuntu's archive (so apt picks it up),
  * ABOVE (or equal in effect to) the Ubuntu Pro/ESM version that fixes the same USN, so a
    scanner comparing installed versions against the USN's "fixed" version (Qualys, Trivy,
    obuntu-qualys-check) sees the package as fixed,
  * BELOW any future update Ubuntu publishes to the normal archive (resolute-security /
    resolute-updates), so Ubuntu's own fix always wins the moment it exists.

The anchor is the ESM version from the USN, with its "esm" token replaced by "obuntu":
    3.6.5-0.1ubuntu2+esm1            -> 3.6.5-0.1ubuntu2+obuntu1
    1:0.17.4-2ubuntu0.1~esm1         -> 1:0.17.4-2ubuntu0.1~obuntu1
    1.86.0-1ubuntu0.26.04.1~esm1     -> 1.86.0-1ubuntu0.26.04.1~obuntu1
'o' > 'e' puts us just above the ESM version; the '+'/'~' that Ubuntu already uses keeps us
below the next archive version (e.g. 0.1ubuntu2.1, 2ubuntu0.1, 1ubuntu0.26.04.1).
A respin of the same anchor adds ".N": +obuntu1.2.

`check()` proves those three properties with dpkg --compare-versions for every build.
"""
import re
import subprocess
import sys


def backport_version(esm_version: str, respin: int = 1) -> str:
    m = list(re.finditer(r"esm(\d+)", esm_version))
    if not m:
        raise ValueError(f"not an ESM version: {esm_version}")
    last = m[-1]
    token = f"obuntu{last.group(1)}" + (f".{respin}" if respin > 1 else "")
    return esm_version[: last.start()] + token + esm_version[last.end():]


def partial_version(esm_version: str, respin: int = 1) -> str:
    """A PARTIAL backport: it fixes the notices up to this ESM version, but a later notice of the
    same package is not fixed yet. "+obuntuN" after the whole ESM version sorts just above it and
    below the next ESM version (~esm1+obuntu1 < ~esm2), so the later notice stays flagged.
    (backport_version would be wrong here: "~obuntu1" sorts above "~esm2", 'o' > 'e'.)"""
    if not re.search(r"esm\d+", esm_version):
        raise ValueError(f"not an ESM version: {esm_version}")
    return f"{esm_version}+obuntu{respin}"


def next_esm(esm_version: str) -> str:
    """The version a later notice's ESM fix would have (esmN -> esmN+1)."""
    m = list(re.finditer(r"esm(\d+)", esm_version))[-1]
    return esm_version[: m.start(1)] + str(int(m.group(1)) + 1) + esm_version[m.end(1):]


def make_version(esm_version: str, respin: int = 1, scheme: str = "full") -> str:
    return partial_version(esm_version, respin) if scheme == "partial" else backport_version(esm_version, respin)


def _cmp(a: str, op: str, b: str) -> bool:
    return subprocess.run(["dpkg", "--compare-versions", a, op, b]).returncode == 0


def future_archive_versions(archive_version: str, esm_version: str):
    """Plausible next versions Ubuntu could publish to the normal archive."""
    base = esm_version.split("~esm")[0].split("+esm")[0]
    out = {base} if base != archive_version else set()
    out.add(archive_version + ".1")
    rev = archive_version.rsplit("-", 1)[-1] if "-" in archive_version else ""
    if "ubuntu" in rev:
        n = re.search(r"ubuntu(\d+)$", archive_version)
        if n:
            out.add(archive_version[: n.start(1)] + str(int(n.group(1)) + 1))
    else:
        stem = re.sub(r"build\d+$", "", archive_version)
        out.update({stem + "ubuntu0.1", stem + "ubuntu0.26.04.1", stem + "ubuntu0.26.04.2",
                    stem + "ubuntu1"})
    return sorted(out)


def check(archive_version: str, esm_version: str, ours: str, scheme: str = "full"):
    problems = []
    if scheme == "partial" and not _cmp(ours, "lt", next_esm(esm_version)):
        problems.append(f"{ours} is a partial backport but sorts above the next notice's fix {next_esm(esm_version)} "
                        "(it would hide a notice it does not fix)")
    if not _cmp(ours, "gt", archive_version):
        problems.append(f"{ours} is not above archive {archive_version}")
    if not _cmp(ours, "ge", esm_version):
        problems.append(f"{ours} is below the USN fixed version {esm_version} (scanners would still flag it)")
    # Ubuntu never publishes an archive fix below its own ESM fix (Pro users would not get
    # it), so only futures above the ESM version are plausible.
    for fut in future_archive_versions(archive_version, esm_version):
        if _cmp(fut, "gt", esm_version) and not _cmp(ours, "lt", fut):
            problems.append(f"{ours} would shadow a future Ubuntu archive update {fut}")
    return problems


if __name__ == "__main__":
    if len(sys.argv) >= 3 and sys.argv[1] == "make":
        esm = sys.argv[2]
        print(make_version(esm, int(sys.argv[3]) if len(sys.argv) > 3 else 1, sys.argv[4] if len(sys.argv) > 4 else "full"))
    elif len(sys.argv) >= 4 and sys.argv[1] == "check":
        scheme = sys.argv[5] if len(sys.argv) > 5 else "full"
        probs = check(sys.argv[2], sys.argv[3], sys.argv[4] if len(sys.argv) > 4 else make_version(sys.argv[3], 1, scheme), scheme)
        for p in probs:
            print("FAIL:", p)
        sys.exit(1 if probs else 0)
    elif len(sys.argv) == 2 and sys.argv[1] == "selftest":
        cases = [
            ("3.6.5-0.1ubuntu2", "3.6.5-0.1ubuntu2+esm3"),
            ("1:0.17.4-2", "1:0.17.4-2ubuntu0.1~esm1"),
            ("1.86.0-1", "1.86.0-1ubuntu0.26.04.1~esm1"),
            ("5.5.0-1build1", "5.5.0-1ubuntu0.1~esm2"),
            ("7:8.0.1-3ubuntu2", "7:8.0.1-3ubuntu2+esm5"),
            ("6.10.2+dfsg-7", "6.10.2+dfsg-7ubuntu0.1~esm2"),
            ("1.5.4-3", "1.5.4-3ubuntu0.1~esm1"),
            ("0.41.0-2ubuntu4", "0.41.0-2ubuntu4+esm1"),
        ]
        bad = 0
        for arch, esm in cases:
            for scheme in ("full", "partial"):
                ours = make_version(esm, 1, scheme)
                probs = check(arch, esm, ours, scheme)
                print(("ok  " if not probs else "FAIL"), scheme, arch, "|", esm, "->", ours, *probs)
                bad += bool(probs)
            # a full backport claims every later notice too; that is why partial ones need their own scheme
            if not _cmp(backport_version(esm), "gt", next_esm(esm)):
                print("FAIL full scheme no longer sorts above the next ESM version: revisit partial_version")
                bad += 1
        sys.exit(1 if bad else 0)
    else:
        print("usage: obvers.py make <esm-version> [respin] | check <archive> <esm> [ours] | selftest", file=sys.stderr)
        sys.exit(2)
