#!/usr/bin/env bash
# Offscreen smoke test of the Enterprise Center app (center.qml, its own window): every section in the standard view and
# in the Admin view, the ask -> confirm -> approval -> result flow, a missing backend ("Needs the Obuntu Directory update"),
# the not-managed state and the keyboard, against stand-ins (fakebin/obuntu-enterprise runs the real section builders on
# made-up answers; fakebin/pkexec only records). Never touches a display, a compositor, the network or a real policy.
#   tests/qml-smoke-enterprise.sh [--shots DIR]
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export QML_SMOKE_ENTRY=center.qml OBUNTU_REPO="$ROOT"
export QML_SMOKE_EXTRA="$ROOT/tests/qml-smoke/enterprise.checks.sh"
exec bash "$ROOT/tests/qml-smoke.sh" --steps "$ROOT/tests/qml-smoke/enterprise.steps" "$@"
