#!/usr/bin/env bash
# Offline checks for the security-backports tooling and the decoder AppArmor profiles.
# No network, no root, nothing loaded into the kernel (apparmor_parser -Q = parse only).
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SB="$ROOT/scripts/security-backports"
fail=0

python3 -I "$SB/obvers.py" selftest >/dev/null || { echo "FAIL: version scheme"; fail=1; }
python3 -I "$SB/make-pin.py" --check || fail=1
python3 -I "$SB/pipeline_tests.py" >/dev/null 2>&1 || { echo "FAIL: pipeline policy tests"; python3 -I "$SB/pipeline_tests.py" 2>&1 | tail -15; fail=1; }
python3 -I - "$SB/policy.json" <<'PY' || fail=1
import json, sys
p = json.load(open(sys.argv[1]))
known = {"debian-rebuild", "debian-patch", "upstream-point-release", "upstream-patch", "hand-patch"}
assert set(p["auto_approve_routes"]) <= known, "unknown route in policy.json"
assert set(p["require_gates"]) >= {"patches", "build", "tests", "closure", "abi", "smoke"}, "policy must require every gate"
assert isinstance(p["enabled"], bool) and isinstance(p["max_new_per_run"], int)
for v in p.get("blocked", {}).values():
    # a string blocks the package; {"routes": [...], "reason": ...} blocks only those routes
    reason = v.get("reason", "") if isinstance(v, dict) else v
    assert isinstance(reason, str) and len(reason) > 20, "a blocked package needs the reason written down"
    if isinstance(v, dict):
        assert v.get("routes") and set(v["routes"]) <= known, "blocked routes must be known routes"
PY
python3 -I "$SB/tools_tests.py" >/dev/null 2>&1 || { echo "FAIL: difftools / draft-recipe tests"; python3 -I "$SB/tools_tests.py" 2>&1 | tail -15; fail=1; }
for f in "$SB"/*.sh "$ROOT/overlay/usr/local/bin/obuntu-security"; do bash -n "$f" || { echo "FAIL: syntax $f"; fail=1; }; done
for f in "$SB"/*.py "$ROOT/overlay/usr/local/lib/obuntu/security/backports.py"; do
  python3 -I -c "import ast,sys; ast.parse(open(sys.argv[1]).read())" "$f" || { echo "FAIL: python $f"; fail=1; }
done
for r in "$SB"/recipes/*.json; do
  python3 -I - "$r" <<'PY' || fail=1
import json, re, sys
r = json.load(open(sys.argv[1]))
for k in ("source", "status", "archive_version", "anchor_esm_version", "usns", "cves", "patches", "binaries"):
    assert k in r, f"{sys.argv[1]}: missing {k}"
assert r["status"] in ("trial", "approved", "retired"), r["status"]
assert re.search(r"esm\d+", r["anchor_esm_version"]), "anchor must be the USN's ESM version"
for p in r["patches"]:
    assert re.fullmatch(r"[0-9a-f]{64}", p["sha256"]), f"{p['name']}: sha256 must be pinned"
    if p.get("path"):   # hand-ported, kept in the repository, with what was changed and why
        assert p["path"].startswith("patches/") and ".." not in p["path"], p["path"]
        assert p.get("ported_from", {}).get("url", "").startswith("https://") and len(p["ported_from"].get("change", "")) > 20, \
            f"{p['name']}: ported_from needs the upstream url and what was changed"
    else:
        assert p["url"].startswith("https://"), p["url"]
    assert isinstance(p.get("exclude", []), list), "exclude must be a list of globs"
if r["status"] == "retired":
    assert r.get("retired_on") and r.get("retired_reason"), "retired recipes keep the date and the reason"
assert r.get("version_scheme", "full") in ("full", "partial"), r.get("version_scheme")
if r.get("version_scheme") == "partial":
    part = r.get("evidence", {}).get("partial", {})
    assert part.get("later_usns") and part.get("uncovered_cves"), "a partial backport says what stays open"
kind = r.get("kind", "patch")
assert kind in ("patch", "point-release"), kind
if kind == "point-release":
    up = r["upstream"]
    if up.get("dsc"):
        assert re.fullmatch(r"[0-9a-f]{64}", up["dsc"]["sha256"]), "Debian .dsc must be pinned by sha256"
        assert up["dsc"]["url"].startswith("https://deb.debian.org/") and up["dsc"]["url"].endswith(".dsc"), up["dsc"]["url"]
    else:
        assert re.fullmatch(r"[0-9a-f]{64}", up["tarball"]["sha256"]), "upstream tarball must be pinned by sha256"
        assert up["tarball"]["url"].startswith("https://") and re.search(r"\.tar\.(gz|bz2|xz)$", up["tarball"]["url"]), up["tarball"]["url"]
    for a in r.get("abi_allow_removed", []):
        assert a.get("library") and (a.get("symbol") or a.get("symbol_regex")) and len(a.get("reason", "")) > 20, "abi_allow_removed entries need library, symbol (or symbol_regex) and a real reason"
    assert up["origin"] in ("debian", "upstream"), up["origin"]
    assert r.get("tests") in ("run", "none"), "tests must be run or none"
    assert isinstance(r.get("drop_patches", []), list)
    ev = r["evidence"]
    for k in ("route", "cves", "uncovered_cves", "abi"):
        assert k in ev, f"{sys.argv[1]}: evidence missing {k}"
    assert sorted(r["cves"]) == sorted(set(ev["cves"]) | set(ev["uncovered_cves"])) or r["status"] != "approved", "evidence must account for every CVE"
if r["status"] == "approved":
    assert r.get("approved_by"), "approved recipes name their reviewer"
    if kind == "point-release":
        assert not r["evidence"]["uncovered_cves"], "approved: every CVE must be shown fixed by the release"
        assert not r["evidence"].get("blocking"), "approved: no Ubuntu patch may conflict with the new release"
        assert r["tests"] == "run" or r.get("tests_reason"), "approved with tests=none needs tests_reason"
PY
done

# Mode is set by obuntu-confine via force-complain symlinks, never by flags in the shipped
# conffiles (editing them would make upgrades stop at a conffile prompt).
for f in "$ROOT"/overlay/etc/apparmor.d/obuntu.*; do
  if grep -E '^profile ' "$f" | grep -q 'complain'; then echo "FAIL: $f hard-codes complain; obuntu-confine sets the mode"; fail=1; fi
  n="$(basename "$f")"
  grep -qw "$n" "$ROOT/overlay/usr/local/lib/obuntu/sh/obuntu-confine" || { echo "FAIL: $n missing from obuntu-confine PROFILES"; fail=1; }
done
sh -n "$ROOT/overlay/usr/local/lib/obuntu/sh/obuntu-confine" || { echo "FAIL: obuntu-confine syntax"; fail=1; }
if command -v apparmor_parser >/dev/null 2>&1; then
  for f in "$ROOT"/overlay/etc/apparmor.d/obuntu.*; do
    apparmor_parser -Q -K --skip-cache -I "$ROOT/overlay/etc/apparmor.d" -I /etc/apparmor.d "$f" \
      || { echo "FAIL: apparmor parse $f"; fail=1; }
  done
else
  echo "skip: apparmor_parser not installed"
fi

# The publish job builds several recipes one after the other: each needs an out directory of its own
# (its install check looks at every .deb in it), copied into the shared one afterwards.
grep -q 'WORK/stage:/out' "$SB/build-backport.sh" || { echo "FAIL: build-backport.sh must build into a per-recipe stage directory"; fail=1; }

# GitHub turns "~" in asset names into ".": the names a .dsc lists must come back, or "apt source" fails.
src="$(mktemp -d)"
h=0000000000000000000000000000000000000000000000000000000000000000
printf 'Checksums-Sha256:\n %s 1 a_1~esm1.debian.tar.xz\n %s 1 a_1.orig.tar.xz\nFiles:\n' "$h" "$h" > "$src/a_1.esm1.dsc"
echo d > "$src/a_1.esm1.debian.tar.xz"; echo o > "$src/a_1.orig.tar.xz"
bash "$SB/restore-source-names.sh" "$src"
[[ -f "$src/a_1~esm1.debian.tar.xz" && -f "$src/a_1.orig.tar.xz" && ! -e "$src/a_1.esm1.debian.tar.xz" ]] \
  || { echo "FAIL: source file names not restored"; fail=1; }
rm -rf "$src"

[[ $fail -eq 0 ]] && echo "security-backports: all checks passed"
exit "$fail"
