#!/usr/bin/env bash
# obuntu-clipboard redact --stdin: secrets and personal details go, ordinary text stays. Offline.
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BIN="$ROOT/overlay/usr/local/bin/obuntu-clipboard"
fail=0
red() { printf '%s' "$1" | bash "$BIN" redact --stdin; }
gone() {  # input, secret that must not survive
  local out; out="$(red "$1")"
  if [[ "$out" == *"$2"* ]]; then echo "FAIL: '$2' survived: $out"; fail=1; fi
}
keep() {  # input that must come back unchanged
  local out; out="$(red "$1")"
  if [[ "$out" != "$1" ]]; then echo "FAIL: text changed: '$1' -> '$out'"; fail=1; fi
}
JWT="eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV"
gone "token=$JWT" "eyJ"
gone "token: $JWT" "eyJ"
gone "here is $JWT done" "eyJ"
gone "Authorization: Bearer $JWT" "eyJ"
gone "token=abcdef123456" "abcdef123456"
gone "token: 'zzyyxx998877'" "zzyyxx998877"
gone "access_token=abcdef123456" "abcdef123456"
gone "$(printf -- '-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEA\n-----END RSA PRIVATE KEY-----')" "MIIEowIBAAKCAQEA"
gone "ghp_abcdefghij0123456789ABCDEFGH" "ghp_abcdefghij"
gone "mail jo.bloggs@example.com now" "jo.bloggs"
gone "host 203.0.113.77 up" "203.0.113.77"
gone "NI AB123456C ok" "AB123456C"
keep "the token was refreshed and the tokens expire soon"
keep "Use a token for login; token count is 5"
keep "Failed to start Bluetooth service: exit code 1 (apt 2.8)"
keep "localhost 127.0.0.1 is fine"
if (( fail )); then exit 1; fi
echo "clipboard redaction: ok"
