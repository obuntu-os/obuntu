#!/usr/bin/env bash
# Offscreen smoke test of "Ask AI" on problems: the button on a failed panel task and on error
# notifications, and the card that shows what would be shared (Send / Edit / Cancel), against
# stand-ins only (fakebin/obuntu-ai, fakebin/obuntu-notify-ctl). Never sends anything anywhere.
#   tests/qml-smoke-ask-ai.sh [--shots DIR]
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export QML_SMOKE_EXTRA="$ROOT/tests/qml-smoke/ask-ai.checks.sh"
exec bash "$ROOT/tests/qml-smoke.sh" --steps "$ROOT/tests/qml-smoke/ask-ai.steps" "$@"
