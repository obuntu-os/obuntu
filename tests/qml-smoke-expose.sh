#!/usr/bin/env bash
# Offscreen smoke test of Obuntu Exposé & Mission Control (ExposeOverlay.qml + HotCornersOverlay.qml):
# mock windows, workspace strip, type-to-search, Quick Look, scope toggle, drag-to-workspace,
# App Windows mode, CE+ sensitive-window shielding, hot-corner sensor creation, and lock-screen safety.
#   tests/qml-smoke-expose.sh [--shots DIR]
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export QML_SMOKE_EXTRA="$ROOT/tests/qml-smoke/expose.checks.sh"
exec bash "$ROOT/tests/qml-smoke.sh" --steps "$ROOT/tests/qml-smoke/expose.steps" "$@"
