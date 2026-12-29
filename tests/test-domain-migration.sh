#!/usr/bin/env bash
# Unit tests for automatic obuntu.dev -> osmund.uk APT domain migration.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
MIGRATE="$ROOT/overlay/usr/local/lib/obuntu/sh/migrate-apt-domain.sh"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

cat > "$TMP/obuntu.sources" <<'EOF'
Types: deb
URIs: https://obuntu.dev
Suites: resolute
Components: main
Signed-By: /etc/apt/keyrings/obuntu-archive-keyring.gpg
EOF

cat > "$TMP/obuntu-security-backports.sources" <<'EOF'
Enabled: no
Types: deb
URIs: https://obuntu.dev
Suites: resolute-security-backports
Components: main
Signed-By: /etc/apt/keyrings/obuntu-archive-keyring.gpg
EOF

cat > "$TMP/third-party.sources" <<'EOF'
Types: deb
URIs: https://obuntu.dev
Suites: untouched
EOF

# 1. Unreachable probe must exit 0 and leave files untouched (offline-safe)
OSMUND_APT_SOURCES_DIR="$TMP" \
OSMUND_MIGRATE_PROBE_URL="http://127.0.0.1:1/unreachable" \
  bash "$MIGRATE"
grep -Fq "URIs: https://obuntu.dev" "$TMP/obuntu.sources"

# 2. Reachable probe migrates obuntu*.sources cleanly & preserves unrelated files
printf 'Suite: resolute\n' > "$TMP/Release"
OSMUND_APT_SOURCES_DIR="$TMP" \
OSMUND_MIGRATE_PROBE_URL="file://$TMP/Release" \
  bash "$MIGRATE"
grep -Fq "URIs: https://osmund.uk" "$TMP/obuntu.sources"
grep -Fq "Signed-By: /etc/apt/keyrings/obuntu-archive-keyring.gpg" "$TMP/obuntu.sources"
grep -Fq "URIs: https://osmund.uk" "$TMP/obuntu-security-backports.sources"
grep -Fq "URIs: https://obuntu.dev" "$TMP/third-party.sources"

# 3. Idempotent re-run succeeds immediately
OSMUND_APT_SOURCES_DIR="$TMP" \
OSMUND_MIGRATE_PROBE_URL="http://127.0.0.1:1/should-not-be-called" \
  bash "$MIGRATE"
grep -Fq "URIs: https://osmund.uk" "$TMP/obuntu.sources"

# 4. Unattended-upgrades config allows both osmund.uk and obuntu.dev
grep -Fq '"site=osmund.uk";' "$ROOT/overlay/etc/apt/apt.conf.d/51obuntu-instant-upgrades"
grep -Fq '"site=obuntu.dev";' "$ROOT/overlay/etc/apt/apt.conf.d/51obuntu-instant-upgrades"

echo "PASS: test-domain-migration.sh"
