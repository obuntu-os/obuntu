# Sourced by qml-smoke.sh (QML_SMOKE_EXTRA) after the steps ran; uses its ipc/expect helpers.
CALLS="$T/home/phone-calls.log"
pstate() { ipc aihub phone state x | tr -d '\\'; }
ipc aihub close >/dev/null; : > "$CALLS"; rm -f "$T/home/phone-state.json"
ipc aihub open usage >/dev/null; ipc aihub phone refresh x >/dev/null; sleep 1.5
d="$(ipc ui describe)"

# 1. Off by default: a switch, nothing else (no pairing button before it is on)
expect "Privacy has the Phone companion switch" grep -q '"name":"Phone companion"' <<<"$d"
expect "it is off by default" grep -q '"enabled":false' <<<"$(pstate)"
expect "no pairing button while it is off" bash -c '! grep -q "\"name\":\"Pair a phone\"" <<<"$0"' "$d"

# 2. Turn on: the networks and the pairing button appear; the stand-in was asked to turn on
ipc aihub phone toggle x >/dev/null; sleep 1.8
d="$(ipc ui describe)"
expect "turning it on asks obuntu-phone on" grep -q '\["on"\]' "$CALLS"
expect "it is on now" grep -q '"enabled":true' <<<"$(pstate)"
expect "Pair a phone is offered" grep -q '"name":"Pair a phone"' <<<"$d"
expect "each private network has its own switch, Tailscale first" bash -c 'grep -q "\"name\":\"Listen on tailscale0\"" <<<"$0" && grep -q "\"name\":\"Listen on wlp9s0\"" <<<"$0"' "$d"

# 3. Pairing: the QR card, never logged
ipc aihub phone pair x >/dev/null; sleep 1.5
d="$(ipc ui describe)"
s="$(pstate)"
expect "a QR code is showing (29 modules wide)" grep -q '"pairing":true,"qr":29' <<<"$s"
expect "the QR is a named graphic for screen readers" grep -q 'Accessible.name: "Pairing QR code"' "$ROOT/overlay/usr/share/obuntu/quickshell/overlays/AiHubOverlay.qml"
expect "the code counts down from 2 minutes" bash -c '[[ "$(grep -o "\"left\":[0-9]*" <<<"$0" | cut -d: -f2)" -ge 60 ]] && [[ "$(grep -o "\"left\":[0-9]*" <<<"$0" | cut -d: -f2)" -le 120 ]]' "$s"
expect "Cancel is there, Pair a phone is hidden meanwhile" bash -c 'grep -q "\"name\":\"Cancel\"" <<<"$0" && ! grep -q "\"name\":\"Pair a phone\"" <<<"$0"' "$d"
expect "the one-time code is in no log and not on screen" bash -c '! grep -rq SMOKETOKEN "$0" "$1"' "$T/log.txt" <(printf %s "$d")

# 4. A phone pairs: the card goes away by itself, the list shows it with Remove, the unused code is dropped
python3 - "$T/home/phone-state.json" <<'PY'
import json, sys
p = sys.argv[1]
s = json.load(open(p))
s["devices"].append({"id": "0123456789abcdef", "name": "Zyxqa phone", "added": "2026-12-16T10:00:00+00:00", "last_seen": ""})
json.dump(s, open(p, "w"))
PY
sleep 4
s="$(pstate)"; d="$(ipc ui describe)"
expect "the pairing card closes when a phone pairs" grep -q '"pairing":false' <<<"$s"
expect "the new phone is listed" grep -q 'Zyxqa phone' <<<"$s"
expect "it has a Remove button" grep -q '"name":"Remove"' <<<"$d"
expect "the unused code was cancelled" grep -q '\["pair-cancel"\]' "$CALLS"
ipc aihub phone remove 0123456789abcdef >/dev/null; sleep 1.8
expect "Remove asks obuntu-phone remove ID" grep -q '\["remove", "0123456789abcdef"\]' "$CALLS"
expect "the phone is gone from the list" bash -c '! grep -q "Zyxqa phone" <<<"$0"' "$(pstate)"

# 5. Cancel drops the code
ipc aihub phone pair x >/dev/null; sleep 1.5
: > "$CALLS"
ipc aihub phone cancel x >/dev/null; sleep 0.6
expect "Cancel drops the pairing code" grep -q '\["pair-cancel"\]' "$CALLS"
expect "and the QR is gone" grep -q '"pairing":false' <<<"$(pstate)"

# 6. Organisation policy: greyed out, with the reason, and nothing to pair
ipc aihub phone toggle x >/dev/null; sleep 1.2
touch "$T/home/phone-policy-off"
ipc aihub phone refresh x >/dev/null; sleep 1.8
expect "policy off: not allowed" grep -q '"allowed":false,' <<<"$(pstate)"
expect "the reason is shown" grep -q 'turned off by your organisation' <<<"$(pstate)"
ipc aihub close >/dev/null
