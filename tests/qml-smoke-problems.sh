#!/usr/bin/env bash
# Offscreen smoke test of the top-bar "Problems" panel (Obuntu Doctor): the list, Diagnose, known fixes with their exact
# command and an approval step, the AI preview (what would be shared, where it goes), the report draft you can edit,
# the "Post this issue" confirmation, the organisation-policy lock, copy developer report, forget and pause, against a
# stand-in (fakebin/obuntu-doctor). Never diagnoses, fixes, asks an AI or sends anything.
#   tests/qml-smoke-problems.sh [--shots DIR]
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export QML_SMOKE_EXTRA="$ROOT/tests/qml-smoke/problems.checks.sh"
exec bash "$ROOT/tests/qml-smoke.sh" --steps "$ROOT/tests/qml-smoke/problems.steps" "$@"
