#!/usr/bin/env bash
# Offscreen smoke test of Obuntu's screen-share picker (overlays/SharePicker.qml): tabs, keyboard,
# remember box, region drag, answers written with the request's nonce, Cancel / Esc, a second
# request replacing the first, a password prompt hiding it. Stand-in screens and windows only
# (spec.stub): nothing is captured, no compositor, no portal.
#   tests/qml-smoke-share-picker.sh [--shots DIR]
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export QML_SMOKE_EXTRA="$ROOT/tests/qml-smoke/share-picker.checks.sh"
exec bash "$ROOT/tests/qml-smoke.sh" --steps "$ROOT/tests/qml-smoke/share-picker.steps" "$@"
