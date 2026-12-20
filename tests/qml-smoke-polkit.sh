#!/usr/bin/env bash
# Offscreen smoke test of Obuntu's own password prompt (overlays/PolkitPrompt.qml): a stand-in polkit request
# (never a real agent: OBUNTU_QML_SMOKE=1 keeps the agent unloaded), typing, a wrong password, the right one,
# Cancel, the password box being cleared, other shell layers stepping aside while it is up.
#   tests/qml-smoke-polkit.sh [--shots DIR]
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export QML_SMOKE_EXTRA="$ROOT/tests/qml-smoke/polkit.checks.sh"
exec bash "$ROOT/tests/qml-smoke.sh" --steps "$ROOT/tests/qml-smoke/polkit.steps" "$@"
