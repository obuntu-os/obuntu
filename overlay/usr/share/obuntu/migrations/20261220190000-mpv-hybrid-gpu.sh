#!/usr/bin/env bash
# Hybrid-GPU laptops: mpv showed hardware-decoded video green (Vulkan on the NVIDIA GPU, VA-API on the Intel one).
# Write the managed mpv block now instead of waiting for the next login (obuntu-hardware-init does it from then on).
set -uo pipefail
command -v obuntu-gpu >/dev/null 2>&1 && obuntu-gpu mpv-config >/dev/null 2>&1 || true
