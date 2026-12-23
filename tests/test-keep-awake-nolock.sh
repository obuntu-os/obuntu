#!/usr/bin/env bash
# Keep-Awake's "don't lock while this app is open". Every check is about the lock coming back:
# only an open window of exactly the chosen app may hold it off. Stand-in programs only.
set -euo pipefail
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
WORK="$(mktemp -d)"; trap 'rm -rf "${WORK}"' EXIT
pass() { echo "  [PASS] $*"; }
fail() { echo "  [FAIL] $*" >&2; exit 1; }
command -v jq >/dev/null || fail "jq is needed"
mkdir -p "${WORK}/bin" "${WORK}/cfg/obuntu"
# Private copies of the /tmp state paths, so the real session is never touched
sed "s#/tmp/obuntu-awake#${WORK}/awake#g; s#^source /usr/local/lib/obuntu#source ${ROOT_DIR}/overlay/usr/local/lib/obuntu#; s#^is_on_ac() {#is_on_ac() { [[ -e ${WORK}/ac ]]; return; #" \
  "${ROOT_DIR}/overlay/usr/local/bin/obuntu-awake" > "${WORK}/bin/obuntu-awake"
fake() { printf '#!/bin/bash\n%s\n' "$2" > "${WORK}/bin/$1"; chmod +x "${WORK}/bin/$1"; }
chmod +x "${WORK}/bin/obuntu-awake"
fake hyprctl "cat ${WORK}/clients"
fake pidof "[[ -e ${WORK}/locked ]]"
fake pgrep "exit 1"
fake notify-send "exit 0"
fake systemd-inhibit "exit 0"
fake obuntu-idle-lock "[[ -e ${WORK}/managed ]]"
fake systemd-run "echo \"\$*\" > ${WORK}/unit"
fake systemctl "case \"\$*\" in *is-active*) [[ -e ${WORK}/unit ]] ;; *stop*) rm -f ${WORK}/unit ;; esac"
export PATH="${WORK}/bin:${PATH}" XDG_CONFIG_HOME="${WORK}/cfg" HYPRLAND_INSTANCE_SIGNATURE=test
unset WAYLAND_DISPLAY
A() { obuntu-awake "$@" >/dev/null 2>&1; }
windows() { printf '%s' "$1" > "${WORK}/clients"; }
held() { A sync || true; [[ -e "${WORK}/unit" ]]; }
APP='[{"class":"com.example.App","title":"x","workspace":{"name":"1"}}]'
touch "${WORK}/ac"; windows "${APP}"

A add com.example.App
held && fail "adding an app turned the lock off by itself" || pass "off until chosen: adding an app only stops sleep"
A nolock com.example.App on
held && pass "chosen app open: lock held off" || fail "not held"
grep -q -- '--what=idle' "${WORK}/unit" && grep -q 'nolock-watch' "${WORK}/unit" && pass "holds only the idle lock, and watches the app itself" || fail "unit command"
grep -q 'lock off' "${WORK}/awake.active" && pass "top bar label says the lock is off" || fail "label"
windows '[]'; held && fail "still held after the app closed" || pass "app closed: lock is back"
windows '[{"class":"browser","title":"com.example.App","workspace":{"name":"1"}},{"class":"com.example.App.evil","title":"","workspace":{"name":"1"}}]'
held && fail "a title or longer class held off the lock" || pass "a look-alike title or class doesn't count"
windows "${APP}"; rm "${WORK}/ac"; held && fail "held on battery" || pass "on battery: lock is back"
touch "${WORK}/ac" "${WORK}/locked"; held && fail "held while locked" || pass "already locked: display may switch off"
rm "${WORK}/locked"; held || fail "not held again after unlocking"; pass "unlocked again: held again"
timeout 3 obuntu-awake nolock-watch >/dev/null 2>&1 && fail "watcher ended while the app is open" || pass "watcher stays while the app is open"
windows '[]'; timeout 3 obuntu-awake nolock-watch >/dev/null 2>&1 && pass "watcher ends by itself when the app closes" || fail "watcher kept going"
windows "${APP}"; touch "${WORK}/managed"; held && fail "ignored the organisation policy" || pass "organisation policy wins"
A nolock com.example.App on && fail "accepted under a policy" || pass "can't be turned on under a policy"
rm "${WORK}/managed"; held || fail "setup"; A nolock com.example.App off
held && fail "off didn't stick" || pass "off: lock is back"
A nolock com.example.App on; A remove com.example.App; held && fail "removed app still holds" || pass "removing the app clears its choice"
echo "=== KEEP-AWAKE NO-LOCK TESTS PASSED ==="
