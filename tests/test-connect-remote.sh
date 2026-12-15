#!/usr/bin/env bash
# obuntu-connect remote (Gliff remote desktop form): builds the right gliff command from the
# form, refuses unsafe targets, and never needs a terminal. Stand-in programs only: no real
# tailnet, no ssh, nothing drawn on screen. Example names only (example.ts.net).
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CONNECT="$ROOT/overlay/usr/local/bin/obuntu-connect"
T="$(mktemp -d)"; trap 'rm -rf "$T"' EXIT
mkdir -p "$T/bin"
fail=0
ok() { echo "ok - $1"; }
bad() { echo "not ok - $1"; fail=1; }

cat > "$T/bin/tailscale" <<'EOF'
#!/bin/sh
echo '{"Peer":{"a":{"HostName":"demo-pc","DNSName":"demo-pc.example.ts.net.","TailscaleIPs":["100.64.0.9"],"OS":"linux","Online":true},
 "b":{"HostName":"demo-phone","DNSName":"demo-phone.example.ts.net.","TailscaleIPs":["100.64.0.10"],"OS":"android","Online":true}}}'
EOF
cat > "$T/bin/obuntu-form" <<'EOF'
#!/bin/sh
printf '%s' "$1" > "$SPEC"; cat "$ANSWER"
EOF
printf '#!/bin/sh\necho "$@" > "$OUT"\n' > "$T/bin/gliff"
printf '#!/bin/sh\nexit 0\n' > "$T/bin/notify-send"
chmod +x "$T/bin/"*
export SPEC="$T/spec" OUT="$T/out" ANSWER="$T/answer" HOME="$T"

gui() { WAYLAND_DISPLAY=demo PATH="$T/bin:/usr/bin:/bin" python3 -B "$CONNECT" remote "$@" </dev/null; }
wait_out() { for _ in $(seq 1 30); do [[ -s "$OUT" ]] && return 0; sleep 0.1; done; return 1; }

echo '{"values":{"pc":"peer:demo-pc","user":"me","headless":true}}' > "$ANSWER"; rm -f "$OUT"
gui && wait_out && [[ "$(cat "$OUT")" == "--headless me@demo-pc.example.ts.net" ]] \
  && ok "tailnet computer by name -> gliff --headless user@host" || bad "peer: $(cat "$OUT" 2>/dev/null)"
python3 - "$SPEC" <<'PY' && ok "form lists Linux computers only, explains both ends" || bad "form fields"
import json, sys
d = json.load(open(sys.argv[1]))
f = {x["id"]: x for x in d["fields"]}
labels = [o["label"] for o in f["pc"]["options"]]
assert labels == ["demo-pc", "Another computer…"], labels
assert "Hyprland" in f["about"]["value"] and "Gliff" in f["other_end"]["value"]
assert "terminal" not in json.dumps(d).lower()
PY

echo '{"values":{"pc":"other","addr":"192.168.1.20","user":"","headless":false}}' > "$ANSWER"; rm -f "$OUT"
gui && wait_out && [[ "$(cat "$OUT")" == "192.168.1.20" ]] && ok "typed address mirrors by default" || bad "addr: $(cat "$OUT" 2>/dev/null)"

echo '{"values":{"pc":"other","addr":"-oProxyCommand=evil","user":""}}' > "$ANSWER"; rm -f "$OUT"
gui; rc=$?; sleep 0.3
[[ $rc -ne 0 && ! -e "$OUT" ]] && ok "option-like address refused" || bad "unsafe address ran gliff (rc=$rc)"

out="$(PATH="$T/bin:/usr/bin:/bin" python3 -B "$CONNECT" remote demo@host-b --headless --dry-run </dev/null)"
[[ "$out" == "would run: gliff --headless demo@host-b" ]] && ok "command line + dry run" || bad "cli: $out"

exit $fail
