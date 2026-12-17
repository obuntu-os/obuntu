#!/usr/bin/env bash
# Obuntu Doctor (Experimental): the per-user watcher that notices crashes and failed services, on by default.
# Turn it off with `obuntu-doctor pause` (stops recording) or `systemctl --user disable --now obuntu-doctor`;
# an already-disabled unit stays disabled (a migration runs once).
set -uo pipefail
command -v obuntu-doctor >/dev/null 2>&1 || exit 0
systemctl --user enable --now obuntu-doctor.service >/dev/null 2>&1 || true
exit 0
