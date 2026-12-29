#!/usr/bin/env bash
# obuntu-ai-sandbox with a stand-in bwrap: which folders and network it asks for.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
T="$(mktemp -d)"; trap 'rm -rf "$T"' EXIT
mkdir -p "$T/bin" "$T/project"
printf '#!/bin/sh\nprintf "%%s\\n" "$@"\n' > "$T/bin/bwrap"
# readlink says where /etc/resolv.conf points: normally into /run (systemd-resolved)
cat > "$T/bin/readlink" <<'S'
#!/bin/sh
[ "$2" = /etc/resolv.conf ] && { echo "$FAKE_RESOLV"; exit 0; }
exec /usr/bin/readlink "$@"
S
chmod +x "$T/bin/"*
cd "$T/project"
FAKE="$(find /run -maxdepth 3 -type f -readable 2>/dev/null | head -1 || true)"
sandbox() { PATH="$T/bin:$PATH" FAKE_RESOLV="$1" bash "$ROOT/overlay/usr/local/bin/obuntu-ai-sandbox" "${@:2}" true; }
fail() { echo "FAIL: $*" >&2; exit 1; }

if [[ -n "$FAKE" ]]; then
  sandbox "$FAKE" | grep -Fxq -- "$FAKE" || fail "with the network on, the name server file is missing: nothing resolves"
  sandbox "$FAKE" --offline | grep -Fxq -- "$FAKE" && fail "offline must not show it"
fi
sandbox /etc/resolv.conf | grep -Fxq -- /etc/resolv.conf && fail "a plain /etc/resolv.conf is already there"
sandbox "" --offline | grep -Fxq -- --unshare-net || fail "offline must cut the network"
sandbox "" | grep -Fxq -- --unshare-net && fail "the network was cut although it is on"
sandbox "" | grep -Fxq -- "$HOME" || fail "the home folder is not hidden"
( cd "$HOME" && sandbox "" >/dev/null 2>&1 ) && fail "the whole home folder must be refused"
echo "ai sandbox ok"
