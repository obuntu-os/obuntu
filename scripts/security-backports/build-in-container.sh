#!/usr/bin/env bash
# Runs INSIDE a throwaway ubuntu:26.04 container (see build-backport.sh). Never on a host.
set -euo pipefail
export DEBIAN_FRONTEND=noninteractive
: "${SRC:?}" "${ARCHIVE_V:?}" "${NEW_V:?}" "${CVES:?}" "${USNS:?}"
KIND="${KIND:-patch}"; TESTS_MODE="${TESTS_MODE:-run}"
# One line per automatic gate: gate<TAB>name<TAB>pass|fail|none<TAB>detail. The release pipeline
# (pipeline.py evaluate) reads this to decide what may be approved without a person.
mkdir -p /out
: > /out/gates.tsv
gate() { printf 'gate\t%s\t%s\t%s\n' "$1" "$2" "$3" >> /out/gates.tsv; }
trap 'rc=$?; [[ $rc -ne 0 ]] && gate failed "fail" "script exited with status $rc"; true' EXIT

# Official archive only, with deb-src for the exact Ubuntu source.
sed -i 's/^Types: deb$/Types: deb deb-src/' /etc/apt/sources.list.d/ubuntu.sources
# Mirrors (security.ubuntu.com especially) sometimes publish an index before the
# pool file is there, giving a 404 for a just-superseded package. Retry with a
# fresh index, then fall back to the main archive mirror for that run.
apt_retry() {   # apt_retry <apt-get args...>
  local i
  for i in 1 2 3; do
    apt-get update -qq && apt-get "$@" && return 0
    echo "[backport] apt-get $1 failed (attempt $i); retrying" >&2
    [[ $i -eq 2 ]] && sed -i 's#http://security.ubuntu.com/ubuntu#http://archive.ubuntu.com/ubuntu#' /etc/apt/sources.list.d/ubuntu.sources
    sleep $((i * 15))
  done
  return 1
}
apt_retry install -y -qq --no-install-recommends dpkg-dev fakeroot quilt ca-certificates python3-minimal binutils patch >/dev/null

useradd -m builder
mkdir -p /build && chown builder: /build
cd /build
DEBIAN_DSC="$(ls /upstream/*.dsc 2>/dev/null | head -n1 || true)"
if [[ -n "$DEBIAN_DSC" ]]; then
  # Debian's own source package (debian/ + test data + every orig component), checksums pinned by the recipe
  cp /upstream/* /build/ && chown -R builder: /build
  su builder -c "cd /build && dpkg-source -x --no-check '$(basename "$DEBIAN_DSC")' debsrc" >/dev/null
  dir=./debsrc
else
  su builder -c "apt-get source -qq --only-source '${SRC}=${ARCHIVE_V}'"
  dir="$(find . -maxdepth 1 -mindepth 1 -type d | head -n1)"
fi
[[ -n "$dir" ]] || { echo "apt-get source produced no tree" >&2; exit 1; }
apt_retry build-dep -y -qq "$dir" >/dev/null

if [[ "$KIND" == point-release && -z "$DEBIAN_DSC" ]]; then
  # Ubuntu's packaging (debian/) around the fixed upstream release. The new tarball becomes the
  # orig tarball; Ubuntu patches the release already contains are dropped, the rest must apply.
  tarball="$(ls /upstream/*.tar.* | head -n1)"
  ext="${tarball##*.}"
  newdir="/build/${SRC}-${NEW_UP}"
  if [[ "${ORIGIN:-upstream}" != debian ]] && grep -q '^Files-Excluded' "$dir/debian/copyright" 2>/dev/null; then
    apt_retry install -y -qq --no-install-recommends devscripts >/dev/null
    base="${NEW_UP%+dfsg}"; suffix=""; [[ "$NEW_UP" == *+dfsg ]] && suffix="+dfsg"
    (cd "$dir" && mk-origtargz --package "$SRC" --version "$base" ${suffix:+--repack-suffix "$suffix"} --repack \
        --compression xz --directory /build "$tarball" >/dev/null)
    orig="$(ls /build/${SRC}_${NEW_UP}.orig.tar.* | head -n1)"
  else
    orig="/build/${SRC}_${NEW_UP}.orig.tar.${ext}"
    cp "$tarball" "$orig"
  fi
  mkdir "$newdir" && tar -xf "$orig" -C "$newdir" --strip-components=1
  cp -a "$dir/debian" "$newdir/debian"
  while read -r p; do
    [[ -n "$p" ]] || continue
    grep -qxF "$p" "$newdir/debian/patches/series" || { echo "drop_patches names $p, which is not in Ubuntu's series" >&2; exit 1; }
    sed -i "\#^${p}\([[:space:]]\|\$\)#d" "$newdir/debian/patches/series"
    rm -f "$newdir/debian/patches/$p"
    echo "[backport] dropped Ubuntu patch $p (already in ${NEW_UP})"
  done < /patches/drop
  dir="$newdir"
  chown -R builder: /build
fi

cd "$dir"
if [[ "${ABI_ALLOW:-[]}" != "[]" ]]; then python3 /pointrelease.py drop-symbols debian; fi
fmt="$(cat debian/source/format 2>/dev/null || echo '1.0')"
[[ "$fmt" == "3.0 (quilt)" ]] || { echo "source format '$fmt' not supported yet (needs 3.0 (quilt))" >&2; exit 1; }
mkdir -p debian/patches
touch debian/patches/series
while read -r p; do
  [[ -n "$p" ]] || continue
  cp "/patches/$p" "debian/patches/$p"
  echo "$p" >> debian/patches/series
done < /patches/series
chown -R builder: .

# Apply everything now so a patch that doesn't fit fails loudly before the long build.
# (status 2 = every patch is already applied, which is what dpkg-source -x leaves for a source package whose patches we do not add to)
su builder -c 'QUILT_PATCHES=debian/patches quilt push -a --fuzz=0' || [[ $? -eq 2 ]] || { gate patches fail "an Ubuntu or recipe patch does not apply"; exit 1; }
gate patches pass "every patch applies with fuzz 0"
su builder -c 'QUILT_PATCHES=debian/patches quilt pop -a' >/dev/null

{
  echo "${SRC} (${NEW_V}) resolute; urgency=medium"
  echo
  echo "  * Obuntu security backport (not from Canonical) for Ubuntu 26.04 LTS."
  echo "    Fixes the issues Ubuntu fixed only in Ubuntu Pro (${USNS}):"
  echo "    ${CVES}"
  while read -r p; do [[ -n "$p" ]] && echo "    - debian/patches/${p}"; done < /patches/series
  if [[ "$KIND" == point-release ]]; then
    echo "  * New upstream release ${NEW_UP} (point release of the same branch, same SONAMEs; checked against"
    echo "    Ubuntu's binaries for removed symbols, package test suite run). Ubuntu patches already in it dropped."
    echo "  * Built from Ubuntu ${ARCHIVE_V} packaging and the upstream ${NEW_UP} release."
  else
    echo "  * Built from the Ubuntu archive source ${ARCHIVE_V} plus the patches above."
  fi
  echo "    Ubuntu's own archive update, when published, has a higher version and"
  echo "    replaces this one automatically."
  echo
  echo " -- Obuntu Security Backports <security@obuntu.local>  $(date -R)"
  echo
  cat debian/changelog
} > debian/changelog.new
mv debian/changelog.new debian/changelog
chown builder: debian/changelog

# Source + binaries; -sa keeps the orig tarball in the upload so the suite can serve deb-src.
su builder -c "DEB_BUILD_OPTIONS='${DEB_BUILD_OPTIONS:-}' dpkg-buildpackage -uc -us -sa" > /out/build.log 2>&1 || {
  gate build fail "dpkg-buildpackage failed (see build.log)"; tail -n 80 /out/build.log; exit 1; }
gate build pass "dpkg-buildpackage succeeded"
tail -n 5 /out/build.log

# Point-release gates: the package's own tests ran and passed, and Ubuntu's binaries lose no
# exported symbol (same SONAMEs). Written to BACKPORT-REPORT.txt next to the packages.
{
  echo "Obuntu security backport report: ${SRC} ${NEW_V} (${KIND})"
  echo "Built from Ubuntu ${ARCHIVE_V} packaging; fixes ${USNS}: ${CVES}"
} > /out/BACKPORT-REPORT.txt
tests_line="$(python3 /pointrelease.py tests /out/build.log || true)"
echo "tests: ${tests_line}" | tee -a /out/BACKPORT-REPORT.txt
tstat="${tests_line%%$'\t'*}"; tdetail="${tests_line#*$'\t'}"
case "$tstat" in passed) gate tests pass "$tdetail" ;; failed) gate tests fail "$tdetail" ;; *) gate tests none "$tdetail" ;; esac
if [[ "$KIND" == point-release ]]; then
  if [[ "$TESTS_MODE" == run && "$tstat" != passed ]]; then
    echo "REFUSED: the recipe requires the package's own tests to pass (${tests_line})" >&2; exit 1; fi
  [[ "$tstat" == failed ]] && { echo "REFUSED: the package's tests failed" >&2; exit 1; }
fi
# ABI: shared libraries keep their SONAME and lose no exported symbol compared with Ubuntu's binaries.
# Refuses a point release; recorded (and blocks auto-approval) for a patch.
mkdir -p /abi/old /abi/new /abi/headers
chown -R builder: /abi          # apt-get download runs as the unprivileged builder
cd /abi/old
for deb in /build/*_"${NEW_V#*:}"_*.deb; do
  name="$(dpkg-deb -f "$deb" Package)"
  case "$name" in *-dev|*-doc|*-dbgsym) continue ;; esac
  cp "$deb" /abi/new/
  su builder -c "cd /abi/old && apt-get download -qq '$name'" || echo "[abi] could not download Ubuntu's $name"
done
chmod -R a+rX /abi
if python3 /pointrelease.py closure /abi/new "${BINARIES:?}"; then gate closure pass "allow-list covers exact-version siblings"
else gate closure fail "allow-list incomplete"; [[ "$KIND" == point-release ]] && { echo "REFUSED: allow-list incomplete" >&2; exit 1; }; fi
# public headers of Ubuntu's own -dev packages: a removed symbol is only ever "internal" if none of them names it
for deb in /build/*_"${NEW_V#*:}"_*.deb; do
  name="$(dpkg-deb -f "$deb" Package)"
  case "$name" in *-dev) su builder -c "cd /abi/headers && apt-get download -qq '$name'" 2>/dev/null && dpkg-deb -x /abi/headers/"$name"_*.deb /abi/headers/x || echo "[abi] no public headers for $name" ;; esac
done
if abi_out="$(ABI_ALLOW="${ABI_ALLOW:-[]}" python3 /pointrelease.py abi /abi/old /abi/new /abi/headers/x)"; then
  gate abi pass "${abi_out##*$'\n'}"
  grep -q '^ABI ACCEPTED' <<<"$abi_out" && gate abi_internal pass "$(grep '^ABI ACCEPTED' <<<"$abi_out" | head -n 3 | tr '\n' ' ')"
else
  echo "$abi_out" >&2
  gate abi fail "$(printf '%s' "$abi_out" | head -n 3 | tr '\n' ' ')"
  [[ "$KIND" == point-release ]] && { echo "REFUSED: ABI check failed" >&2; exit 1; }
fi
echo "abi: ${abi_out}" | tee -a /out/BACKPORT-REPORT.txt

cd /build
nv="${NEW_V#*:}"   # file names carry no epoch
# Only our build (+ the unchanged upstream orig tarball), not the Ubuntu .dsc apt-get fetched.
cp -a ./*"_${nv}"_*.deb ./*"_${nv}".dsc ./*"_${nv}".debian.tar.* ./*.orig.tar.* ./*.orig-*.tar.* \
      ./*"_${nv}"_*.buildinfo ./*"_${nv}"_*.changes /out/ 2>/dev/null || true
# Drop -dev/-doc/-dbgsym; only runtime libraries/tools go in the suite.
rm -f /out/*-dev_*.deb /out/*-doc_*.deb /out/*-dbgsym_*.deb /out/*.ddeb

# 3. Smoke test: install over Ubuntu's version, check versions and that every .so resolves.
fail=0
# apt must prefer ours over everything Ubuntu publishes today (release, updates, security): if Ubuntu's
# own candidate is already as new as ours, the backport is obsolete (retire the recipe) and apt would
# never pick it.
for deb in /out/*.deb; do
  pkg="$(dpkg-deb -f "$deb" Package)"
  cand="$(apt-cache policy "$pkg" | awk '/Candidate:/{print $2; exit}')"
  if [[ -n "$cand" && "$cand" != "(none)" ]] && ! dpkg --compare-versions "$NEW_V" gt "$cand"; then
    echo "FAIL: Ubuntu's archive already has $pkg $cand, not older than ours ($NEW_V): retire this recipe"; fail=1
  fi
done
# A source can build alternatives that conflict with each other (ffmpeg: libavcodec62 and
# libavcodec-extra62). They cannot all be installed at once: install the main set (every package
# that conflicts with none of the others, or is the allow-listed one), then each alternative on
# its own, replacing its sibling, exactly as apt would on a machine that uses it.
mapfile -t groups < <(python3 - "$BINARIES" /out/*.deb <<'PY'
import re, subprocess, sys
allow = set(sys.argv[1].split(","))
debs = sys.argv[2:]

def field(d, k):
    return subprocess.run(["dpkg-deb", "-f", d, k], capture_output=True, text=True).stdout.strip()

def names_in(rel):        # "a (>= 1) | b, c:any" -> {a, b, c}
    return {re.split(r"[\s(:]", x.strip())[0] for x in re.split(r"[,|]", rel) if x.strip()}

name = {d: field(d, "Package") for d in debs}
conflicts = {d: names_in(field(d, "Conflicts")) for d in debs}
depends = {d: names_in(field(d, "Depends") + "," + field(d, "Pre-Depends")) for d in debs}
alts = [d for d in debs if name[d] not in allow
        and any(o != d and (name[o] in conflicts[d] or name[d] in conflicts[o]) for o in debs)]
groups, used = [], set(alts)
for a in alts:                     # an alternative goes with the packages that need it
    g = [a] + [x for x in debs if x not in used and name[a] in depends[x]]
    used.update(g)
    groups.append(g)
print(" ".join(d for d in debs if d not in used))
for g in groups:
    print(" ".join(g))
PY
)
smoke_check() {
  for deb in "$@"; do
    pkg="$(dpkg-deb -f "$deb" Package)"
    v="$(dpkg-query -W -f='${Version}' "$pkg")"
    ok=ok
    [[ "$v" == "$NEW_V" ]] || { echo "FAIL: $pkg installed as $v, expected $NEW_V"; fail=1; ok=FAILED; }
    while read -r f; do
      [[ "$f" == *.so* && -f "$f" && ! -L "$f" ]] || continue
      if ldd "$f" 2>&1 | grep -q 'not found'; then echo "FAIL: unresolved libs in $f"; fail=1; ok=FAILED; fi
    done < <(dpkg -L "$pkg")
    echo "[smoke] $pkg $v $ok"
  done
}
read -r -a main_set <<<"${groups[0]}"
apt_retry install -y -qq --no-install-recommends "${main_set[@]}" >/dev/null || fail=1
smoke_check "${main_set[@]}"
for g in "${groups[@]:1}"; do
  read -r -a alt_set <<<"$g"
  echo "[smoke] alternative $(dpkg-deb -f "${alt_set[0]}" Package): installed on its own"
  apt_retry install -y -qq --no-install-recommends "${alt_set[@]}" >/dev/null || fail=1
  smoke_check "${alt_set[@]}"
done
dpkg --compare-versions "$NEW_V" gt "$ARCHIVE_V" || { echo "FAIL: version order"; fail=1; }
if [[ $fail -eq 0 ]]; then gate smoke pass "installs over Ubuntu's, versions right, every .so resolves"; else gate smoke fail "see the log"; fi
chmod -R a+rX /out
exit "$fail"
