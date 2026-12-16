#!/usr/bin/env bash
# Put Tailscale machines that share files into Thunar's sidebar once, with the
# current naming, instead of waiting for the next obuntu-tailscale-places timer run.
set -euo pipefail
command -v obuntu-connect >/dev/null 2>&1 || exit 0
command -v tailscale >/dev/null 2>&1 || exit 0
# Not signed in / offline: nothing to sync, and the timer keeps it current later.
timeout 30 obuntu-connect sync --quiet || true
