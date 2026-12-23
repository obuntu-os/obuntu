#!/usr/bin/env bash
# obuntu-privacy takes hwctl (Ubuntu's snap that can send hardware details to Canonical) out of a new
# install's queue and off an installed machine, and nothing else.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
T="$(mktemp -d)"; trap 'rm -rf "$T"' EXIT
fail() { echo "FAIL: $*" >&2; exit 1; }
mkdir -p "$T/snapd/seed/snaps" "$T/snapd/seed/assertions" "$T/snapd/snaps" "$T/bin"
cat > "$T/snapd/seed/seed.yaml" <<'YAML'
snaps:
  - {name: core24, channel: stable, file: core24_1643.snap}
  - {name: snapd, channel: stable, file: snapd_27710.snap}
  - {name: hwctl, channel: stable/ubuntu-26.04, file: hwctl_123.snap}
YAML
touch "$T/snapd/seed/snaps/"{core24_1643,snapd_27710,hwctl_123}.snap "$T/snapd/seed/assertions/hwctl_123.assert" "$T/snapd/snaps/hwctl_123.snap"
printf '#!/bin/sh\necho "$*" >> "%s/calls"\n[ "$1" = remove ] && rm -f "%s/snapd/snaps/hwctl_123.snap"\nexit 0\n' "$T" "$T" > "$T/bin/snap"; chmod +x "$T/bin/snap"
# only the functions: the command itself needs root
sed -n '/^SNAP_ROOT=/,/^state_canonical()/p' "$ROOT/overlay/usr/local/bin/obuntu-privacy" | sed '$d' > "$T/fn.sh"
run() { OBUNTU_SNAPD_DIR="$T/snapd" PATH="$T/bin:$PATH" bash -c "source '$T/fn.sh'; $1"; }
run hwctl_present || fail "does not see hwctl"
run remove_hwctl
run hwctl_present && fail "hwctl is still there"
grep -qx 'remove --purge --no-wait hwctl' "$T/calls" || fail "snap was not asked to remove it"
[[ "$(ls "$T/snapd/seed/snaps" | tr '\n' ' ')" == "core24_1643.snap snapd_27710.snap " ]] || fail "wrong snaps left"
[[ ! -e "$T/snapd/seed/assertions/hwctl_123.assert" ]] || fail "assertion left behind"
grep -q 'name: core24' "$T/snapd/seed/seed.yaml" && grep -q 'name: snapd' "$T/snapd/seed/seed.yaml" || fail "other snaps lost"
run remove_hwctl; [[ "$(wc -l < "$T/calls")" == 1 ]] || fail "runs again when there is nothing to do"
echo "ok: hwctl removed from the queue and the machine, other snaps kept"
# New installs: it is already in Ubuntu's image, so a unit takes it out once snapd is up.
UNIT=obuntu-hwctl-removal.service
grep -q '^ConditionPathExistsGlob=/var/lib/snapd/snaps/hwctl_' "$ROOT/overlay/etc/systemd/system/$UNIT" || fail "$UNIT would run on every start"
[[ "$(grep -c "$UNIT" "$ROOT/scripts/build-obuntu-debs.sh")" == 2 ]] || fail "$UNIT is not packaged and enabled by obuntu-security"
grep -q '^ConditionPathExists=/etc/apt/preferences.d/99-obuntu-no-telemetry' "$ROOT/overlay/etc/systemd/system/$UNIT" || fail "$UNIT ignores the owner's choice"
! grep -q 'privacy.conf' "$ROOT/overlay/etc/systemd/system/$UNIT" || fail "$UNIT must not read a state that hwctl itself changes"
# While hwctl waits for the first start, the saved setting stays "off"; only the live status says it is there.
touch "$T/snapd/snaps/hwctl_123.snap" "$T/pin"
state() { OBUNTU_SNAPD_DIR="$T/snapd" PATH="$T/bin:$PATH" APT_PIN="$T/pin" MOTD_DEF="$T/none" bash -c "source '$T/state.sh'; state_canonical ${1:-}"; }
sed -n '/^SNAP_ROOT=/,/^}/p;/^state_canonical()/,/^}/p' "$ROOT/overlay/usr/local/bin/obuntu-privacy" > "$T/state.sh"
printf '#!/bin/sh\nexit 1\n' > "$T/bin/dpkg-query"; chmod +x "$T/bin/dpkg-query"
[[ "$(state)" == 0 && "$(state policy)" == 1 ]] || fail "hwctl being present reads as the owner's choice"
grep -q 'state_canonical policy' <(sed -n '/^write_state_conf()/,/^}/p' "$ROOT/overlay/usr/local/bin/obuntu-privacy") || fail "the saved setting must not depend on hwctl"
echo "ok: also removed at the first start of a new install, and never mistaken for a choice"
