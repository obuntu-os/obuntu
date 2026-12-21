#!/usr/bin/env bash
# Offscreen smoke test of obuntu-form's extra answer buttons ("buttons" in the spec).
# Never touches a display, a compositor or a real app.
#   tests/qml-smoke-form-buttons.sh [--shots DIR]
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export QML_SMOKE_EXTRA="$ROOT/tests/qml-smoke/form-buttons.checks.sh"
exec bash "$ROOT/tests/qml-smoke.sh" --steps "$ROOT/tests/qml-smoke/form-buttons.steps" "$@"
