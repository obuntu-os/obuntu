#!/usr/bin/env bash
# Build one Obuntu security backport from an approved recipe, in a throwaway ubuntu:26.04
# container. Nothing is installed on the host.
#
#   scripts/security-backports/build-backport.sh recipes/libass.json [out-dir]
#
# Steps:
#   1. download every patch named in the recipe and verify its pinned sha256
#      (a recipe is only merged after a human has read those patches);
#   2. in ubuntu:26.04 with deb-src enabled: apt-get source <src>=<archive_version> (the exact
#      Ubuntu source currently in the archive), build-dep, add the patches to debian/patches,
#      add a changelog entry with the Obuntu version, dpkg-buildpackage (source + binaries,
#      upstream test suite runs as normal);
#   3. smoke test inside the same container: install the built binaries over Ubuntu's and
#      check every shared library still resolves;
#   4. leave .deb/.dsc/.debian.tar/.orig/.buildinfo/.changes in out-dir for
#      assemble-suite.sh (the signed resolute-security-backports suite).
#
# Uses docker, or podman when docker is missing (CONTAINER=podman to force).
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
RECIPE="$(realpath "${1:?usage: build-backport.sh <recipe.json> [out-dir]}")"
SRC="$(python3 -I -c 'import json,sys; print(json.load(open(sys.argv[1]))["source"])' "$RECIPE")"
OUT="$(realpath -m "${2:-${HERE}/../../build/security-backports/${SRC}}")"
IMAGE="${IMAGE:-public.ecr.aws/docker/library/ubuntu:26.04}"   # AWS public mirror of the official image (Docker Hub rate-limits CI)
CONTAINER="${CONTAINER:-$(command -v docker >/dev/null 2>&1 && echo docker || echo podman)}"

WORK="$(mktemp -d "${TMPDIR:-/tmp}/obuntu-backport-${SRC}.XXXXXX")"
trap 'rm -rf "$WORK" 2>/dev/null || true' EXIT
mkdir -p "$OUT" "$WORK/patches" "$WORK/upstream" "$WORK/stage"

# 1. Fetch + verify patches (on the host: no build tooling involved, only curl/tar/sha256sum).
python3 -I - "$RECIPE" "$WORK/patches" "$HERE" <<'PY'
import hashlib, json, re, subprocess, sys, tarfile, tempfile, urllib.request, os
recipe = json.load(open(sys.argv[1])); dest = sys.argv[2]
sys.path.insert(0, sys.argv[3])
import difftools
series = []
for p in recipe.get("patches", []):
    if p.get("path"):
        # a hand-ported patch kept in this repository (scripts/security-backports/patches/...),
        # reviewed like any other change; still pinned by sha256 in the recipe
        rel = os.path.normpath(p["path"])
        if os.path.isabs(rel) or not rel.startswith("patches" + os.sep) or ".." in rel.split(os.sep):
            sys.exit(f"patch path must be under scripts/security-backports/patches/: {p['path']}")
        data = open(os.path.join(sys.argv[3], rel), "rb").read()
    else:
        req = urllib.request.Request(p["url"], headers={"User-Agent": "obuntu-security-backports"})
        data = urllib.request.urlopen(req, timeout=120).read()
    if p.get("member"):
        with tempfile.NamedTemporaryFile() as t:
            t.write(data); t.flush()
            with tarfile.open(t.name) as tf:
                data = tf.extractfile(p["member"]).read()
    got = hashlib.sha256(data).hexdigest()
    if got != p["sha256"]:
        sys.exit(f"sha256 mismatch for {p['name']}: got {got}, recipe pins {p['sha256']}")
    if not difftools.is_patch(data):
        sys.exit(f"{p['name']} is not a patch (an HTML page or error text): fix the recipe's URL")
    if p.get("exclude"):   # e.g. test files that differ in the older Ubuntu source
        data = difftools.filter_diff(data.decode(), p["exclude"]).encode()
        print(f"[backport] excluded {p['exclude']} from {p['name']}")
    open(os.path.join(dest, p["name"]), "wb").write(data)
    series.append(p["name"])
    print(f"[backport] patch ok: {p['name']} ({got[:12]})")
open(os.path.join(dest, "series"), "w").write("\n".join(series) + "\n" if series else "")
# "point-release" recipes: the fixed upstream release, pinned by sha256, becomes the new orig tarball
# (or Debian's own source package, pinned by its .dsc, is rebuilt).
if recipe.get("kind") == "point-release" and recipe["status"] == "approved" and recipe.get("evidence", {}).get("uncovered_cves"):
    sys.exit("approved point-release recipe still has CVEs the release is not shown to fix: "
             + ", ".join(recipe["evidence"]["uncovered_cves"]))
if recipe.get("kind") == "point-release" and recipe["upstream"].get("dsc"):
    # Debian's own source package: the .dsc is pinned by sha256, it pins every file it lists
    sys.path.insert(0, sys.argv[3]); import pointrelease
    dsc = recipe["upstream"]["dsc"]
    def get(u):
        return urllib.request.urlopen(urllib.request.Request(u, headers={"User-Agent": "obuntu-security-backports"}), timeout=900).read()
    dsc_data = get(dsc["url"])
    if hashlib.sha256(dsc_data).hexdigest() != dsc["sha256"]:
        sys.exit("sha256 mismatch for the Debian .dsc: the recipe pins " + dsc["sha256"])
    base = dsc["url"].rsplit("/", 1)[0] + "/"
    updir = os.path.join(dest, "..", "upstream")
    open(os.path.join(updir, os.path.basename(dsc["url"])), "wb").write(dsc_data)
    for sha, size, name in pointrelease.parse_dsc_files(dsc_data.decode()):
        if "/" in name or name.startswith("."):
            sys.exit(f"unexpected file name in the .dsc: {name}")
        blob = get(base + name)
        if hashlib.sha256(blob).hexdigest() != sha or len(blob) != size:
            sys.exit(f"{name}: does not match the checksum in the pinned .dsc")
        open(os.path.join(updir, name), "wb").write(blob)
        print(f"[backport] Debian source file ok: {name}")
    open(os.path.join(dest, "drop"), "w").write("")
elif recipe.get("kind") == "point-release":
    up = recipe["upstream"]["tarball"]
    req = urllib.request.Request(up["url"], headers={"User-Agent": "obuntu-security-backports"})
    data = urllib.request.urlopen(req, timeout=900).read()
    got = hashlib.sha256(data).hexdigest()
    if got != up["sha256"]:
        sys.exit(f"sha256 mismatch for the upstream tarball: got {got}, recipe pins {up['sha256']}")
    name = os.path.basename(up["url"].split("?")[0])
    if not re.search(r"\.tar\.(gz|bz2|xz)$", name):
        sys.exit(f"upstream tarball must be .tar.gz/.bz2/.xz, got {name}")
    open(os.path.join(dest, "..", "upstream", name), "wb").write(data)
    open(os.path.join(dest, "drop"), "w").write("\n".join(recipe.get("drop_patches", [])) + "\n")
    print(f"[backport] upstream release ok: {name} ({got[:12]})")
PY

read -r ARCHIVE_V ESM_V RESPIN < <(python3 -I -c '
import json,sys; r=json.load(open(sys.argv[1])); print(r["archive_version"], r["anchor_esm_version"], r.get("respin",1))' "$RECIPE")
KIND="$(python3 -I -c 'import json,sys; print(json.load(open(sys.argv[1])).get("kind","patch"))' "$RECIPE")"
ABI_ALLOW="$(python3 -I -c 'import json,sys; print(json.dumps(json.load(open(sys.argv[1])).get("abi_allow_removed", [])))' "$RECIPE")"
BINARIES="$(python3 -I -c 'import json,sys; print(",".join(json.load(open(sys.argv[1]))["binaries"]))' "$RECIPE")"
NEW_UP=""; TESTS_MODE=run; ORIGIN=upstream
if [[ "$KIND" == point-release ]]; then
  NEW_UP="$(python3 -I -c 'import json,sys; r=json.load(open(sys.argv[1])); print(r["upstream"]["version"])' "$RECIPE")"
  ORIGIN="$(python3 -I -c 'import json,sys; print(json.load(open(sys.argv[1]))["upstream"].get("origin","upstream"))' "$RECIPE")"
  TESTS_MODE="$(python3 -I -c 'import json,sys; print(json.load(open(sys.argv[1])).get("tests","run"))' "$RECIPE")"
  NEW_V="$(python3 -I "${HERE}/pointrelease.py" version "$ARCHIVE_V" "$NEW_UP" "$RESPIN")"
  python3 -I "${HERE}/pointrelease.py" check "$ARCHIVE_V" "$ESM_V" "$NEW_UP" "$RESPIN"
else
  SCHEME="$(python3 -I -c 'import json,sys; print(json.load(open(sys.argv[1])).get("version_scheme","full"))' "$RECIPE")"
  NEW_V="$(python3 -I "${HERE}/obvers.py" make "$ESM_V" "$RESPIN" "$SCHEME")"
  python3 -I "${HERE}/obvers.py" check "$ARCHIVE_V" "$ESM_V" "$NEW_V" "$SCHEME"
fi
CVES="$(python3 -I -c 'import json,sys; print(", ".join(json.load(open(sys.argv[1]))["cves"]))' "$RECIPE")"
USNS="$(python3 -I -c 'import json,sys; print(", ".join(json.load(open(sys.argv[1]))["usns"]))' "$RECIPE")"
echo "[backport] ${SRC} ${ARCHIVE_V} -> ${NEW_V} (${USNS}: ${CVES})"

# 2 + 3. Build and smoke-test in a clean container.
net=()
[[ "$CONTAINER" == podman ]] && net=(--network=host)
rc=0
"$CONTAINER" run --rm "${net[@]}" \
  -e ABI_ALLOW="$ABI_ALLOW" -e BINARIES="$BINARIES" -e KIND="$KIND" -e ORIGIN="$ORIGIN" -e NEW_UP="$NEW_UP" -e TESTS_MODE="$TESTS_MODE" \
  -e SRC="$SRC" -e ARCHIVE_V="$ARCHIVE_V" -e NEW_V="$NEW_V" -e CVES="$CVES" -e USNS="$USNS" \
  -e DEB_BUILD_OPTIONS="${DEB_BUILD_OPTIONS:-parallel=$(nproc)}" \
  -v "$WORK/patches:/patches:ro" -v "$WORK/upstream:/upstream:ro" \
  -v "${HERE}/pointrelease.py:/pointrelease.py:ro" \
  -v "${HERE}/build-in-container.sh:/build-in-container.sh:ro" \
  -v "$WORK/stage:/out" \
  "$IMAGE" bash /build-in-container.sh || rc=$?
if [[ $rc -ne 0 ]]; then
  # Keep the whole log: the reason is rarely in the last lines (a parallel build, "make check -k").
  cp "$WORK/stage/build.log" "$WORK/stage/gates.tsv" "$OUT/" 2>/dev/null || true
  echo "[backport] FAILED ($rc); full log: $OUT/build.log" >&2
  exit "$rc"
fi

# Each recipe is built, and smoke-tested, in an out directory of its own. The publish job builds
# several recipes into one directory; the install check looks at every .deb it finds in /out, so
# a second recipe used to fail on the first one's packages ("libass9 installed as ...").
cp -a "$WORK/stage/." "$OUT/"
echo "[backport] done: $(ls "$WORK/stage" | tr '\n' ' ')"
