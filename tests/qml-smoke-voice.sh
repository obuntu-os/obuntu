#!/usr/bin/env bash
# Offscreen smoke test of the voice pill's one-key note (DictateHud.qml): what Alt+Space decided ("Typed",
# "Doing: ...", "Asked Pilot", "Copied", a password refusal), Undo only after typing, Stop only while a Pilot task
# runs. Feeds made-up dictate-hud.json files; nothing is recorded, typed or run.
#   tests/qml-smoke-voice.sh [--shots DIR]
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export QML_SMOKE_EXTRA="$ROOT/tests/qml-smoke/voice.checks.sh"
exec bash "$ROOT/tests/qml-smoke.sh" --steps "$ROOT/tests/qml-smoke/voice.steps" "$@"
