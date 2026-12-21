#!/usr/bin/env bash
# Offscreen smoke test of the AI-agent access card (scopes, Allow this session / Always allow / Deny)
# and the AI Hub "Apps allowed to control the computer" list, against made-up data only
# (fakebin/obuntu-computer, a hand-written hud.json). Never touches a display, a compositor or a real agent.
#   tests/qml-smoke-access.sh [--shots DIR]
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export QML_SMOKE_EXTRA="$ROOT/tests/qml-smoke/access-card.checks.sh"
exec bash "$ROOT/tests/qml-smoke.sh" --steps "$ROOT/tests/qml-smoke/access-card.steps" "$@"
