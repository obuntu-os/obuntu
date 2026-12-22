#!/usr/bin/env bash
# base-image.sh moves on to the next registry when one refuses. Uses a stand-in docker; no network.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
T="$(mktemp -d)"; trap 'rm -rf "$T"' EXIT
cat > "$T/docker" <<'EOS'
#!/usr/bin/env bash
echo "$*" >> "$CALLS"
case "$1" in
  image) [[ " ${LOCAL:-} " == *" $3 "* ]] ;;
  pull)  [[ " ${WORKS:-} " == *" ${3%%/*} "* ]] ;;
esac
EOS
chmod +x "$T/docker"
export CALLS="$T/calls" CONTAINER_ENGINE="$T/docker" OBUNTU_BASE_IMAGE_WAIT=0
unset OBUNTU_BASE_IMAGE
is() { [[ "$2" == "$3" ]] && echo "ok - $1" || { echo "not ok - $1: got '$2', wanted '$3'"; exit 1; }; }
pick() { : > "$CALLS"; "$ROOT/scripts/base-image.sh" 2>/dev/null || echo none; }
E1=public.ecr.aws/docker/library/ubuntu:26.04; E2=docker.io/library/ubuntu:26.04; E3=mirror.gcr.io/library/ubuntu:26.04
is "the first registry is used when it works" "$(WORKS="public.ecr.aws docker.io" pick)" "$E1"
is "a refusal moves on to Docker Hub" "$(WORKS="docker.io mirror.gcr.io" pick)" "$E2"
is "then to Google's mirror" "$(WORKS="mirror.gcr.io" pick)" "$E3"
is "each refusal was tried twice" "$(grep -c '^pull' "$CALLS")" 5
is "nothing works: it fails" "$(WORKS="" pick)" none
is "an image already here needs no download" "$(LOCAL="$E2" WORKS="" pick)" "$E2"
is "OBUNTU_BASE_IMAGE wins" "$(OBUNTU_BASE_IMAGE=mine:1 pick)" mine:1
for f in "$ROOT"/scripts/build-*.sh "$ROOT"/tests/verify-*.sh; do
  ! grep -q 'public.ecr.aws' "$f" || { echo "not ok - $f names a registry itself"; exit 1; }
done
echo "ok - build scripts leave the choice to base-image.sh"
