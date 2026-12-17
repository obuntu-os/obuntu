# Sourced by qml-smoke.sh (QML_SMOKE_EXTRA) after the steps ran; uses its ipc/expect helpers.
CALLS="$T/home/phone-calls.log"
pstate() { ipc phone act state x | tr -d '\\'; }
ipc panel close >/dev/null; : > "$CALLS"; rm -f "$T/home/phone-state.json"
ipc panel open phone >/dev/null; ipc phone act refresh x >/dev/null; sleep 1.5
d="$(ipc ui describe)"

# 0. Opens as its own panel (panel open phone and the old spellings), not in the AI Hub
expect "the phone panel is showing" grep -q '"shown":true' <<<"$(pstate)"
ipc panel close >/dev/null; sleep 0.4
expect "closing it hides the section" grep -q '"shown":false' <<<"$(pstate)"
ipc panel open phone-companion >/dev/null; sleep 0.6
expect "phone-companion is an alias" grep -q '"shown":true' <<<"$(pstate)"
ipc panel close >/dev/null; ipc aihub open usage >/dev/null; sleep 1.2
expect "the AI Hub has no Phone companion switch" bash -c '! grep -q "\"name\":\"Phone companion\"" <<<"$0"' "$(ipc ui describe)"
ipc aihub close >/dev/null; ipc panel open phone >/dev/null; sleep 0.8
d="$(ipc ui describe)"

# 1. Off by default: a switch, nothing else (no pairing button before it is on)
expect "the Phone companion panel has its switch" grep -q '"name":"Phone companion"' <<<"$d"
expect "it is off by default" grep -q '"enabled":false' <<<"$(pstate)"
expect "no pairing button while it is off" bash -c '! grep -q "\"name\":\"Pair a phone\"" <<<"$0"' "$d"

# 2. Turn on: the networks and the pairing button appear; the stand-in was asked to turn on
ipc phone act toggle x >/dev/null; sleep 1.8
d="$(ipc ui describe)"
expect "turning it on asks obuntu-phone on" grep -q '\["on"\]' "$CALLS"
expect "it is on now" grep -q '"enabled":true' <<<"$(pstate)"
expect "Pair a phone is offered" grep -q '"name":"Pair a phone"' <<<"$d"
expect "each private network has its own switch, Tailscale first" bash -c 'grep -q "\"name\":\"Listen on tailscale0\"" <<<"$0" && grep -q "\"name\":\"Listen on wlp9s0\"" <<<"$0"' "$d"

# 3. Pairing: the QR card, never logged
ipc phone act pair x >/dev/null; sleep 1.5
d="$(ipc ui describe)"
s="$(pstate)"
expect "a QR code is showing (29 modules wide)" grep -q '"pairing":true,"qr":29' <<<"$s"
expect "the QR is a named graphic for screen readers" grep -q 'Accessible.name: "Pairing QR code"' "$ROOT/overlay/usr/share/obuntu/quickshell/panels/PhoneSection.qml"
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
expect "it has a Remove button" grep -q '"name":"Remove Zyxqa phone"' <<<"$d"
expect "the unused code was cancelled" grep -q '\["pair-cancel"\]' "$CALLS"
ipc phone act remove 0123456789abcdef >/dev/null; sleep 1.8
expect "Remove asks obuntu-phone remove ID" grep -q '\["remove", "0123456789abcdef"\]' "$CALLS"
expect "the phone is gone from the list" bash -c '! grep -q "Zyxqa phone" <<<"$0"' "$(pstate)"

# 5. Cancel drops the code
ipc phone act pair x >/dev/null; sleep 1.5
: > "$CALLS"
ipc phone act cancel x >/dev/null; sleep 0.6
expect "Cancel drops the pairing code" grep -q '\["pair-cancel"\]' "$CALLS"
expect "and the QR is gone" grep -q '"pairing":false' <<<"$(pstate)"

# 5b. Secure connection: the CA setup QR (local CA) or the trusted-by-Tailscale line; pairing says a password is needed too
d="$(ipc ui describe)"
expect "local CA: Fix SSL on phone is offered" grep -q '"name":"Fix SSL on phone (Install CA)"' <<<"$d"
expect "the QML names the Tailscale HTTPS line" grep -q 'Trusted HTTPS certificate (Tailscale)' "$ROOT/overlay/usr/share/obuntu/quickshell/panels/PhoneSection.qml"
expect "the pairing text asks for the laptop user's password too" grep -q 'login password of' "$ROOT/overlay/usr/share/obuntu/quickshell/panels/PhoneSection.qml"
: > "$CALLS"
ipc phone act ca x >/dev/null; sleep 1.5
expect "the setup QR is showing (25 modules wide)" grep -q '"ca":true,"caqr":25' <<<"$(pstate)"
expect "the setup QR is a named graphic for screen readers" grep -q 'Accessible.name: "Certificate setup QR code"' "$ROOT/overlay/usr/share/obuntu/quickshell/panels/PhoneSection.qml"
expect "it asked obuntu-phone ca-qr --json" grep -q '\["ca-qr", "--json"\]' "$CALLS"
expect "it carries no pairing code" bash -c '! grep -q SMOKETOKEN "$0"' <(printf %s "$(pstate)")
ipc phone act closeca x >/dev/null; sleep 0.5
expect "Done closes the setup QR" grep -q '"ca":false' <<<"$(pstate)"
python3 - "$T/home/phone-state.json" <<'PY'
import json, sys
p = sys.argv[1]
s = json.load(open(p))
s["tls"] = "tailscale"
s["devices"] = [{"id": "0123456789abcdef", "name": "Zyxqa phone", "added": "2026-12-16T10:00:00+00:00", "last_seen": "", "allow_polkit": False}]
json.dump(s, open(p, "w"))
PY
ipc phone act refresh x >/dev/null; sleep 1.8
expect "Tailscale HTTPS: reported as such" grep -q '"tls":"tailscale"' <<<"$(pstate)"
expect "Tailscale HTTPS: no Fix SSL button" bash -c '! grep -q "Fix SSL on phone" <<<"$0"' "$(ipc ui describe)"

# 5c. Root & permission prompts on the phone, and while the screen is locked (on by default, switchable)
d="$(ipc ui describe)"
expect "the Root & permission prompts toggle is there" grep -q 'permission prompts on phone' <<<"$d"
expect "off until the person turns it on" grep -q '"polkit":false' <<<"$(pstate)"
expect "its locked-screen switch is hidden while it is off" bash -c '! grep -q "Also while the screen is locked" <<<"$0"' "$d"
: > "$CALLS"
ipc phone act polkit x >/dev/null; sleep 1.8
expect "the toggle runs obuntu-phone polkit on" grep -q '\["polkit", "on"\]' "$CALLS"
expect "now on" grep -q '"polkit":true' <<<"$(pstate)"
d="$(ipc ui describe)"
expect "the locked-screen switch appears, on by default" bash -c 'grep -q "Also while the screen is locked" <<<"$0" && grep -q "\"whileLocked\":true" <<<"$1"' "$d" "$(pstate)"
ipc phone act locked x >/dev/null; sleep 1.8
expect "turning it off runs obuntu-phone locked off" grep -q '\["locked", "off"\]' "$CALLS"
expect "and the state follows" grep -q '"whileLocked":false' <<<"$(pstate)"
touch "$T/home/phone-polkit-off"; ipc phone act refresh x >/dev/null; sleep 1.8
expect "organisation policy greys it out with the reason" bash -c 'grep -q "\"polkitAllowed\":false" <<<"$0" && grep -q "polkitWhy\":\"Password and permission prompts on phones are turned off by your organisation" <<<"$0"' "$(pstate)"
rm -f "$T/home/phone-polkit-off"

# 6. Organisation policy: greyed out, with the reason, and nothing to pair
ipc phone act toggle x >/dev/null; sleep 1.2
touch "$T/home/phone-policy-off"
ipc phone act refresh x >/dev/null; sleep 1.8
expect "policy off: not allowed" grep -q '"allowed":false,' <<<"$(pstate)"
expect "the reason is shown" grep -q 'turned off by your organisation' <<<"$(pstate)"
ipc panel close >/dev/null
