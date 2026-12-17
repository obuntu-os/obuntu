#!/usr/bin/env bash
# Keep per-user tools on their latest release: AI CLIs installed with npm into
# ~/.local, Claude Code's native install, Flatpak apps and snaps.
# Run as root (from obuntu-instant-update.service) it updates every desktop user;
# run as a user it updates just that user.
set -uo pipefail

# npm 12 no longer runs install scripts during updates unless the package is allowed, and
# some CLIs (Claude Code downloads its native binary in postinstall) are broken without
# them. Only packages already installed on purpose are updated, so allow exactly those.
npm_allow() {   # npm_allow [--prefix DIR] -> --allow-scripts=<pkg> for each installed top-level package
  npm ls -g "$@" --depth=0 --json 2>/dev/null | python3 -c '
import json, sys
try: deps = json.load(sys.stdin).get("dependencies", {})
except Exception: deps = {}
print(" ".join("--allow-scripts=" + n for n in sorted(deps) if n != "npm"))'
}

user_tools() {   # $1 = user, runs as that user
  runuser -u "$1" -- bash -lc "$(declare -f npm_allow)"'
    export PATH="$HOME/.local/bin:$PATH"
    if [[ -d "$HOME/.local/lib/node_modules" ]] && command -v npm >/dev/null; then
      echo "[user-tools] npm CLIs for $USER"
      timeout 600 npm update -g --prefix "$HOME/.local" --no-fund --no-audit $(npm_allow --prefix "$HOME/.local") 2>&1 | tail -3
    fi
    if [[ -x "$HOME/.local/bin/claude" ]] && readlink -f "$HOME/.local/bin/claude" | grep -q "/.local/share/claude/"; then
      timeout 300 "$HOME/.local/bin/claude" update 2>&1 | tail -2
    fi
    command -v flatpak >/dev/null && timeout 900 flatpak update --user -y --noninteractive 2>&1 | tail -2
    true'
}

if [[ $EUID -eq 0 ]]; then
  # Global npm CLIs installed earlier with sudo npm -g (e.g. /usr/local/bin/gemini)
  if command -v npm >/dev/null && [[ -d /usr/local/lib/node_modules ]] && [[ -n "$(ls -A /usr/local/lib/node_modules 2>/dev/null)" ]]; then
    echo "[user-tools] global npm CLIs"
    timeout 600 npm update -g --no-fund --no-audit $(npm_allow) 2>&1 | tail -3
  fi
  # Apps installed from GitHub release .debs (OpenWhispr, ...), checksum-verified
  [[ -x /usr/local/bin/obuntu-gh-deb ]] && timeout 1800 /usr/local/bin/obuntu-gh-deb update 2>&1 | tail -2
  command -v flatpak >/dev/null && timeout 900 flatpak update --system -y --noninteractive 2>&1 | tail -2
  command -v snap >/dev/null && timeout 900 snap refresh 2>&1 | tail -2
  while IFS=: read -r name _ uid _ _ home _; do
    [[ "$uid" -ge 1000 && "$uid" -lt 60000 && -d "$home" ]] || continue
    user_tools "$name"
  done < /etc/passwd
else
  export PATH="$HOME/.local/bin:$PATH"
  if [[ -d "$HOME/.local/lib/node_modules" ]] && command -v npm >/dev/null; then
    npm update -g --prefix "$HOME/.local" --no-fund --no-audit $(npm_allow --prefix "$HOME/.local") 2>&1 | tail -3
  fi
  if [[ -x "$HOME/.local/bin/claude" ]]; then "$HOME/.local/bin/claude" update 2>&1 | tail -2 || true; fi
  command -v flatpak >/dev/null && flatpak update --user -y --noninteractive 2>&1 | tail -2
fi
exit 0
