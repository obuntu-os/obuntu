#!/usr/bin/env bash
# Obuntu Doctor is now a native program (/usr/bin/obuntu-doctor, package obuntu-doctor). A watcher that was already
# running keeps the old Python code and the old unit file in memory: reload systemd and restart it once. A unit
# the owner switched off stays off.
set -uo pipefail
command -v obuntu-doctor >/dev/null 2>&1 || exit 0
systemctl --user daemon-reload >/dev/null 2>&1 || true
if systemctl --user is-enabled --quiet obuntu-doctor.service 2>/dev/null; then
  systemctl --user restart obuntu-doctor.service >/dev/null 2>&1 || true
fi
exit 0
