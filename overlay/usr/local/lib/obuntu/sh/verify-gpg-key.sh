#!/usr/bin/env bash
# Obuntu Pinned GPG Key Fetcher & Verifier
# Refuses to install an APT signing key unless its primary fingerprint matches
# the exact pinned fingerprint. Prevents silent MITM or compromised-mirror key swaps.
#
# Usage:
#   verify-gpg-key.sh <url> <dest-keyring.gpg> <expected-fpr> [--dearmor]
set -euo pipefail

URL="${1:?Key URL required}"
DEST="${2:?Destination keyring path required}"
EXPECTED_FPR="${3:?Expected 40-char GPG fingerprint required}"
MODE="${4:-}"

EXPECTED_FPR="$(echo "$EXPECTED_FPR" | tr '[:lower:]' '[:upper:]' | tr -d '[:space:]')"
TMP_RAW="$(mktemp /tmp/obuntu-gpg-raw-XXXXXX)"
TMP_OUT="$(mktemp /tmp/obuntu-gpg-out-XXXXXX)"
trap 'rm -f "$TMP_RAW" "$TMP_OUT"' EXIT

curl --proto '=https' --tlsv1.2 -fsSL --connect-timeout 10 "$URL" -o "$TMP_RAW"

GNUPGHOME_TMP="$(mktemp -d /tmp/obuntu-gpg-home-XXXXXX)"
trap 'rm -rf "$TMP_RAW" "$TMP_OUT" "$GNUPGHOME_TMP"' EXIT

# Primary-key fingerprints only (the fpr line straight after each pub line).
FOUND_FPRS="$(gpg --show-keys --with-colons "$TMP_RAW" 2>/dev/null \
  | awk -F: '$1=="pub"{want=1; next} $1=="fpr" && want {print toupper($10); want=0}')"
if ! echo "$FOUND_FPRS" | grep -qx "$EXPECTED_FPR"; then
  echo "SECURITY ERROR: GPG fingerprint mismatch for ${URL}!" >&2
  echo "  Expected: ${EXPECTED_FPR}" >&2
  echo "  Got:      $(echo "$FOUND_FPRS" | tr '\n' ' ')" >&2
  exit 1
fi

# Install ONLY the pinned key (binary keyring), dropping any other keys the
# downloaded file may carry. --dearmor is accepted for compatibility.
gpg --homedir "$GNUPGHOME_TMP" --batch --quiet --import "$TMP_RAW" 2>/dev/null
gpg --homedir "$GNUPGHOME_TMP" --batch --export "$EXPECTED_FPR" > "$TMP_OUT"
[[ -s "$TMP_OUT" ]] || { echo "SECURITY ERROR: could not export pinned key ${EXPECTED_FPR}" >&2; exit 1; }
: "$MODE"

DEST_DIR="$(dirname "$DEST")"
if [[ "$(id -u)" -eq 0 || -w "$DEST_DIR" ]]; then
  [[ -d "$DEST_DIR" ]] || install -d -m 0755 "$DEST_DIR"
  install -m 0644 "$TMP_OUT" "$DEST"
else
  [[ -d "$DEST_DIR" ]] || sudo install -d -m 0755 "$DEST_DIR"
  sudo install -m 0644 "$TMP_OUT" "$DEST"
fi

echo "[obuntu-gpg] Verified pinned fingerprint ${EXPECTED_FPR} -> ${DEST}"
