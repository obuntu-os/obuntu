#!/usr/bin/env bash
# One-time user migration: switch default file manager integration to Flea
# (plugins for AppImage actions + Tailscale shares, theme palette, inode/directory).
set -euo pipefail
command -v obuntu-flea-setup >/dev/null 2>&1 && obuntu-flea-setup || true
