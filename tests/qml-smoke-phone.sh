#!/usr/bin/env bash
# Offscreen smoke test of the top-bar "Phone companion" panel (panel open phone): the switch, the networks it may listen on, the pairing
# QR card (shows, counts down, goes away when a phone pairs or on Cancel), the paired-phones list with Remove, and the
# organisation-policy lock, against a stand-in (fakebin/obuntu-phone). Never pairs, listens or sends anything.
#   tests/qml-smoke-phone.sh [--shots DIR]
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export QML_SMOKE_EXTRA="$ROOT/tests/qml-smoke/phone.checks.sh"
exec bash "$ROOT/tests/qml-smoke.sh" --steps "$ROOT/tests/qml-smoke/phone.steps" "$@"
