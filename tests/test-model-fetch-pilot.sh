#!/usr/bin/env bash
# obuntu-model-fetch pilot: installs the pinned files, keeps the other models in the same folder, and leaves the
# installed model alone when a checksum does not match. Uses a stand-in curl; no network.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
T="$(mktemp -d)"; trap 'rm -rf "$T"' EXIT
D="$T/data/obuntu/models/pilot"
mkdir -p "$T/bin" "$D"
echo planner > "$D/obuntu-s2-Q4_K_M.gguf"
echo old > "$D/obuntu-actor-pro-IQ4_XS.gguf"
cat > "$T/bin/curl" <<'EOS'
#!/usr/bin/env bash
out=""; while [[ $# -gt 0 ]]; do [[ "$1" == "-o" ]] && { out="$2"; shift; }; shift; done
echo "new" > "$out"
EOS
chmod +x "$T/bin/curl"
run() { PATH="$T/bin:$PATH" HOME="$T" XDG_DATA_HOME="$T/data" OBUNTU_SYSTEM_MODELS_DIR="$T/data/obuntu/models" bash "$1" pilot >"$T/out" 2>&1; }
fail() { echo "FAIL: $*"; cat "$T/out"; exit 1; }

F="$ROOT/overlay/usr/local/bin/obuntu-model-fetch"
if run "$F"; then fail "a bad checksum was accepted"; fi
grep -q "checksum mismatch" "$T/out" || fail "no checksum message"
[[ "$(cat "$D/obuntu-actor-pro-IQ4_XS.gguf")" == old ]] || fail "the installed model was touched"
[[ -z "$(find "$T/data/obuntu/models" -name '.fetch.*')" ]] || fail "staging folder left behind"

sum="$(echo new | sha256sum | cut -d' ' -f1)"
sed -E "/^  \"pilot\|/s/[0-9a-f]{64}\"/${sum}\"/" "$F" > "$T/fetch"
run "$T/fetch" || fail "install failed"
[[ "$(cat "$D/obuntu-actor-pro-IQ4_XS.gguf")" == new ]] || fail "the model was not replaced"
[[ -s "$D/obuntu-actor-pro-mmproj-q8_0.gguf" && -s "$D/LICENSE-NOTES.txt" ]] || fail "files missing"
[[ "$(cat "$D/obuntu-s2-Q4_K_M.gguf")" == planner ]] || fail "the planner was removed"
echo "ok"
