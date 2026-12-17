#!/usr/bin/env bash
# Offscreen smoke test of the AI Hub window and its Threads tab: opens the Hub (a normal window now),
# a thread with sub-threads, a sub-thread and the Import list against made-up data (fakebin/obuntu-ai),
# and fails on any QML error. Never touches a display, a compositor or a real AI session.
#   tests/qml-smoke-aihub.sh [--shots DIR]
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
exec bash "$ROOT/tests/qml-smoke.sh" --steps "$ROOT/tests/qml-smoke/ai-threads.steps" "$@"
