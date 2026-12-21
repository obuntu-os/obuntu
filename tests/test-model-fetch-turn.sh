#!/usr/bin/env bash
# obuntu-model-fetch turn: a download whose checksum does not match is refused and nothing is installed.
# Uses a stand-in curl that writes garbage; no network.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
T="$(mktemp -d)"; trap 'rm -rf "$T"' EXIT
mkdir -p "$T/bin" "$T/data"
cat > "$T/bin/curl" <<'EOS'
#!/usr/bin/env bash
out=""; while [[ $# -gt 0 ]]; do [[ "$1" == "-o" ]] && { out="$2"; shift; }; shift; done
echo "not a model" > "$out"
EOS
chmod +x "$T/bin/curl"
if PATH="$T/bin:$PATH" HOME="$T" XDG_DATA_HOME="$T/data" bash "$ROOT/overlay/usr/local/bin/obuntu-model-fetch" turn >"$T/out" 2>&1; then
  echo "FAIL: a bad checksum was accepted"; cat "$T/out"; exit 1
fi
grep -q "checksum mismatch" "$T/out" || { echo "FAIL: no checksum message"; cat "$T/out"; exit 1; }
[[ ! -e "$T/data/obuntu/models/turn" ]] || { echo "FAIL: partial install left behind"; exit 1; }
bash "$ROOT/overlay/usr/local/bin/obuntu-model-fetch" list 2>/dev/null | grep -q "turn" || { echo "FAIL: turn not listed"; exit 1; }
echo "ok"
