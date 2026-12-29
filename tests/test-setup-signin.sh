#!/usr/bin/env bash
# Offline tests for obuntu-setup fingerprint & FIDO2 sign-in flows and the opt-in obuntu-u2f PAM config.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT

# 1) Opt-in PAM profile structure & safety guarantees
PAM_CFG="$ROOT/overlay/usr/share/pam-configs/obuntu-u2f"
[[ -f "$PAM_CFG" ]]
grep -Fqx 'Default: no' "$PAM_CFG"
grep -Fqx 'Auth-Type: Primary' "$PAM_CFG"
grep -Fq 'pam_u2f.so' "$PAM_CFG"
grep -Fq 'nouserok' "$PAM_CFG"
grep -Fq 'success=end default=ignore' "$PAM_CFG"
grep -Fq '"usr/share/pam-configs/obuntu-u2f"' "$ROOT/scripts/build-obuntu-debs.sh"
bash -n "$ROOT/overlay/usr/local/bin/obuntu-setup"

# 2) Mock GUI environment for obuntu-setup fido2 (first key + backup key append + cancel)
BIN="$T/bin"
mkdir -p "$BIN"
sed "s|/usr/local/lib/obuntu/sh/common.sh|$ROOT/overlay/usr/local/lib/obuntu/sh/common.sh|" \
  "$ROOT/overlay/usr/local/bin/obuntu-setup" > "$T/obuntu-setup"
chmod +x "$T/obuntu-setup"

cat > "$BIN/systemd-cryptenroll" <<'EOF'
#!/usr/bin/env bash
echo "/dev/hidraw0  Yubico Security Key"
EOF
cat > "$BIN/obuntu-form" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$1" > "$TEST_DIR/last-form.json"
if [[ "${MOCK_FORM_RC:-0}" != "0" ]]; then exit "$MOCK_FORM_RC"; fi
printf '{"values":{"mode":"%s"}}\n' "${MOCK_MODE:-replace}"
EOF
cat > "$BIN/obuntu-task" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$1" > "$TEST_DIR/last-task-title"
printf '%s\n' "$2" > "$TEST_DIR/last-task-cmd"
bash -c "$2"
EOF
cat > "$BIN/pamu2fcfg" <<'EOF'
#!/usr/bin/env bash
if [[ "${1:-}" == "-n" ]]; then
  printf ':backupKeyHandle,backupPubKey,es256,+presence\n'
else
  printf 'testuser:primaryKeyHandle,primaryPubKey,es256,+presence\n'
fi
EOF
cat > "$BIN/pkexec" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$*" >> "$TEST_DIR/pkexec.log"
EOF
cat > "$BIN/fprintd-enroll" <<'EOF'
#!/usr/bin/env bash
echo "enrolled" >> "$TEST_DIR/fprintd.log"
EOF
cat > "$BIN/obuntu-confirm" <<'EOF'
#!/usr/bin/env bash
exit 0
EOF
chmod +x "$BIN/"*

run_setup() {
  env HOME="$T/home" PATH="$BIN:/usr/bin:/bin" WAYLAND_DISPLAY="wayland-test" TEST_DIR="$T" \
    MOCK_MODE="${MOCK_MODE:-replace}" MOCK_FORM_RC="${MOCK_FORM_RC:-0}" \
    bash "$T/obuntu-setup" "$@" </dev/null
}

mkdir -p "$T/home"

# First FIDO2 key registration: creates 0700 dir, 0600 u2f_keys, enables obuntu-u2f in PAM
run_setup fido2 >/dev/null
[[ -f "$T/home/.config/Yubico/u2f_keys" ]]
[[ "$(stat -c '%a' "$T/home/.config/Yubico")" == "700" ]]
[[ "$(stat -c '%a' "$T/home/.config/Yubico/u2f_keys")" == "600" ]]
grep -Fq 'primaryKeyHandle' "$T/home/.config/Yubico/u2f_keys"
grep -Fqx 'pam-auth-update --enable obuntu-u2f' "$T/pkexec.log"

# Second FIDO2 run with existing key defaults to offering append/replace choice and appends backup key
MOCK_MODE=append run_setup fido2 >/dev/null
grep -Fq 'Add as a backup key' "$T/last-form.json"
grep -Fq 'primaryKeyHandle' "$T/home/.config/Yubico/u2f_keys"
grep -Fq 'backupKeyHandle' "$T/home/.config/Yubico/u2f_keys"
[[ "$(stat -c '%a' "$T/home/.config/Yubico/u2f_keys")" == "600" ]]

# Cancel on GUI form exits 0 cleanly without falling back to terminal
: > "$T/last-task-cmd"
MOCK_FORM_RC=1 run_setup fido2 >/dev/null
[[ ! -s "$T/last-task-cmd" ]]

# Fingerprint flow runs fprintd-enroll + pam-auth-update --enable fprintd
: > "$T/pkexec.log"
run_setup fingerprint >/dev/null
grep -Fqx 'enrolled' "$T/fprintd.log"
grep -Fqx 'pam-auth-update --enable fprintd' "$T/pkexec.log"

echo "ok - fingerprint and FIDO2 sign-in setup tests passed"
