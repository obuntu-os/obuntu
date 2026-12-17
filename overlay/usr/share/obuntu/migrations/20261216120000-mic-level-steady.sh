#!/usr/bin/env bash
# "Keep my microphone level steady" (obuntu-mic-level), on by default for built-in laptop
# microphones: apps' automatic gain control used to push the codec's hardware Capture gain
# up to +30 dB, so speech clipped and sounded muffled. Turns it on for existing users (unless
# they turned it off) and enables the login hook that sets the fixed hardware gain.
set -uo pipefail
command -v obuntu-mic-level >/dev/null 2>&1 || exit 0
systemctl --user enable obuntu-mic-level.service >/dev/null 2>&1 || true
obuntu-mic-level apply >/dev/null 2>&1 || true
exit 0
