#!/usr/bin/env bash
# Offscreen smoke test: when the screen locks (FocusGuard.locked, fed by obuntu-lockwatch; a stand-in here), the launcher,
# panels and every other layer that could take the keyboard let go of it, approval cards keep their pending state and
# give the keyboard back a moment after unlocking, and nothing re-grabs it unexpectedly. The real lock screen is proved
# in the practice VM (tools/vm/guest/lock_e2e.py).
#   tests/qml-smoke-lock.sh [--shots DIR]
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export QML_SMOKE_EXTRA="$ROOT/tests/qml-smoke/lock.checks.sh"
exec bash "$ROOT/tests/qml-smoke.sh" --steps "$ROOT/tests/qml-smoke/lock.steps" "$@"
