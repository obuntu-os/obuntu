#!/usr/bin/env bash
# Offscreen smoke test of the Security Center app (security-center.qml, its own window): overview, areas, what Obuntu
# handles in the background, a fix's confirmation (what it changes) and run, restart needed and all-good, against a
# stand-in (fakebin/obuntu-security runs the real report builder on made-up checks and only records fixes).
#   tests/qml-smoke-security.sh [--shots DIR]
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export QML_SMOKE_ENTRY=security-center.qml
export QML_SMOKE_EXTRA="$ROOT/tests/qml-smoke/security.checks.sh"
exec bash "$ROOT/tests/qml-smoke.sh" --steps "$ROOT/tests/qml-smoke/security.steps" "$@"
