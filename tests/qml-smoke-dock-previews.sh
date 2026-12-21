#!/usr/bin/env bash
# Offscreen smoke test of the dock's window previews (hover popover, multi-window picker,
# close ×, minimised windows, titles-only mode, blurred sensitive windows) against stand-in
# windows (Harness.qml dockwins). Never touches a display, a compositor or a real window.
#   tests/qml-smoke-dock-previews.sh [--shots DIR]
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export QML_SMOKE_EXTRA="$ROOT/tests/qml-smoke/dock-previews.checks.sh"
exec bash "$ROOT/tests/qml-smoke.sh" --steps "$ROOT/tests/qml-smoke/dock-previews.steps" "$@"
