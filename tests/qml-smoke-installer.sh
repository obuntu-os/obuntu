#!/usr/bin/env bash
# Offscreen smoke test for Obuntu's graphical installer & setup customizer GUI (setup-gui.qml).
# Verifies zero QML errors, 5-step Customizer mode, 6-step ISO Install mode, Bare vs Custom
# optional modules (including phone_companion & android_apps), valid choices JSON emission,
# dry-run apply, and UiDescribe accessibility tree. Never touches a display or real disk.
#   tests/qml-smoke-installer.sh [--shots DIR]
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export QML_SMOKE_ENTRY=setup-gui.qml OBUNTU_REPO="$ROOT"
export QML_SMOKE_EXTRA="$ROOT/tests/qml-smoke/installer.checks.sh"
exec bash "$ROOT/tests/qml-smoke.sh" --steps "$ROOT/tests/qml-smoke/installer.steps" "$@"
