#!/usr/bin/env bash
# Offscreen smoke test of the Power panel's Cooling row and "Background AI work" setting against
# made-up readings (fakebin/obuntu-cooling, obuntu-heavy). Changes nothing on this computer.
#   tests/qml-smoke-cooling.sh [--shots DIR]
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export QML_SMOKE_EXTRA="$ROOT/tests/qml-smoke/cooling.checks.sh"
exec bash "$ROOT/tests/qml-smoke.sh" --steps "$ROOT/tests/qml-smoke/cooling.steps" "$@"
