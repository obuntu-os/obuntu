#!/usr/bin/env bash
# Runs INSIDE a throwaway ubuntu:26.04 container (see build-backport.sh). Never on a host.
set -euo pipefail
export DEBIAN_FRONTEND=noninteractive
: "${SRC:?}" "${ARCHIVE_V:?}" "${NEW_V:?}" "${CVES:?}" "${USNS:?}"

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
apt_retry install -y -qq --no-install-recommends dpkg-dev fakeroot quilt ca-certificates >/dev/null

useradd -m builder
mkdir -p /build && chown builder: /build
cd /build
su builder -c "apt-get source -qq --only-source '${SRC}=${ARCHIVE_V}'"
dir="$(find . -maxdepth 1 -mindepth 1 -type d | head -n1)"
[[ -n "$dir" ]] || { echo "apt-get source produced no tree" >&2; exit 1; }
apt_retry build-dep -y -qq "$dir" >/dev/null

cd "$dir"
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
su builder -c 'QUILT_PATCHES=debian/patches quilt push -a --fuzz=0'
su builder -c 'QUILT_PATCHES=debian/patches quilt pop -a' >/dev/null

{
  echo "${SRC} (${NEW_V}) resolute; urgency=medium"
  echo
  echo "  * Obuntu security backport (not from Canonical) for Ubuntu 26.04 LTS."
  echo "    Fixes the issues Ubuntu fixed only in Ubuntu Pro (${USNS}):"
  echo "    ${CVES}"
  while read -r p; do [[ -n "$p" ]] && echo "    - debian/patches/${p}"; done < /patches/series
  echo "  * Built from the Ubuntu archive source ${ARCHIVE_V} plus the patches above."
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
  tail -n 80 /out/build.log; exit 1; }
tail -n 5 /out/build.log

cd /build
nv="${NEW_V#*:}"   # file names carry no epoch
# Only our build (+ the unchanged upstream orig tarball), not the Ubuntu .dsc apt-get fetched.
cp -a ./*"_${nv}"_*.deb ./*"_${nv}".dsc ./*"_${nv}".debian.tar.* ./*.orig.tar.* \
      ./*"_${nv}"_*.buildinfo ./*"_${nv}"_*.changes /out/ 2>/dev/null || true
# Drop -dev/-doc/-dbgsym; only runtime libraries/tools go in the suite.
rm -f /out/*-dev_*.deb /out/*-doc_*.deb /out/*-dbgsym_*.deb /out/*.ddeb

# 3. Smoke test: install over Ubuntu's version, check versions and that every .so resolves.
apt_retry install -y -qq --no-install-recommends /out/*.deb >/dev/null
fail=0
for deb in /out/*.deb; do
  pkg="$(dpkg-deb -f "$deb" Package)"
  v="$(dpkg-query -W -f='${Version}' "$pkg")"
  [[ "$v" == "$NEW_V" ]] || { echo "FAIL: $pkg installed as $v"; fail=1; }
  while read -r f; do
    [[ "$f" == *.so* && -f "$f" && ! -L "$f" ]] || continue
    if ldd "$f" 2>&1 | grep -q 'not found'; then echo "FAIL: unresolved libs in $f"; fail=1; fi
  done < <(dpkg -L "$pkg")
  echo "[smoke] $pkg $v ok"
done
dpkg --compare-versions "$NEW_V" gt "$ARCHIVE_V" || { echo "FAIL: version order"; fail=1; }
chmod -R a+rX /out
exit "$fail"
