#!/usr/bin/env bash
# Offscreen smoke test of Obuntu's native CaptureOverlay.qml + HotCornersOverlay capture suppression:
# hot-corner hiding during capture, right-click/middle-click non-cancel, mid-drag right-click reset,
# tiny touchpad slip non-cancel on empty desktop, window box snap-capture, real drag from (0,0),
# full-monitor hotkey, Esc cancel, and lock-screen auto-cancel & block.
#   tests/qml-smoke-capture.sh [--shots DIR]
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export QML_SMOKE_EXTRA="$ROOT/tests/qml-smoke/capture.checks.sh"
exec bash "$ROOT/tests/qml-smoke.sh" --steps "$ROOT/tests/qml-smoke/capture.steps" "$@"
