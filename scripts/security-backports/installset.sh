#!/usr/bin/env bash
# Print what a fresh Obuntu install contains, as "binary<TAB>source<TAB>source-version<TAB>version",
# by simulating (apt-get -s) the provisioner's package list in a throwaway ubuntu:26.04
# container. Feed the output to watch.py --package-list.
#
#   scripts/security-backports/installset.sh [core|extras|all] > installset.tsv
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
TIER="${1:-all}"
IMAGE="${IMAGE:-public.ecr.aws/docker/library/ubuntu:26.04}"   # AWS public mirror of the official image (Docker Hub rate-limits CI)
CONTAINER="${CONTAINER:-$(command -v docker >/dev/null 2>&1 && echo docker || echo podman)}"

# Packages that come from obuntu.dev or third-party repos aren't in the Ubuntu archive.
NOT_IN_UBUNTU='^(quickshell|waypilot-core|obuntu-.*|hyprland-plugin-hyprbars|ghostty|tuigreet)$'
mapfile -t PKGS < <("${ROOT}/scripts/install-obuntu-overlay.sh" --print-packages amd64 all "$TIER" | grep -vE "$NOT_IN_UBUNTU")

net=()
[[ "$CONTAINER" == podman ]] && net=(--network=host)
"$CONTAINER" run --rm "${net[@]}" -e PKGS="${PKGS[*]}" "$IMAGE" bash -c '
  set -euo pipefail
  export DEBIAN_FRONTEND=noninteractive
  apt-get update -qq >/dev/null
  # Drop anything this archive does not know (keeps the simulation going).
  want=(); for p in $PKGS; do apt-cache show --no-all-versions "$p" >/dev/null 2>&1 && want+=("$p") || echo "skip: $p" >&2; done
  apt-get install -s --no-install-recommends "${want[@]}" | awk "/^Inst /{print \$2}" | sort -u > /tmp/inst
  # One apt-cache call, then map Package -> Source / Version.
  apt-cache show --no-all-versions $(cat /tmp/inst) | awk -v OFS="\t" "
    /^Package: /{p=\$2; s=\$2; sv=\"\"}
    /^Source: /{s=\$2; if (\$3 ~ /^\\(/) { sv=\$3; gsub(/[()]/, \"\", sv) } }
    /^Version: /{v=\$2}
    /^\$/{ if (p != \"\") print p, s, (sv == \"\" ? v : sv), v; p=\"\" }
    END{ if (p != \"\") print p, s, (sv == \"\" ? v : sv), v }"
'
