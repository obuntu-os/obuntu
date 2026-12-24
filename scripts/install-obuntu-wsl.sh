#!/usr/bin/env bash
# Obuntu WSL2 Provisioner — turns an official Canonical Ubuntu 26.04.1 LTS WSL2 distro
# into a zero-telemetry Obuntu CLI, AI, Security & Developer workstation while preserving
# 100% genuine Ubuntu 26.04 LTS identity (/etc/os-release untouched).
set -euo pipefail

export DEBIAN_FRONTEND=noninteractive
UPSTREAM_APT_URI="${OBUNTU_APT_URI:-https://obuntu.dev}"
OBUNTU_REPO_TARBALL="${OBUNTU_REPO_TARBALL:-https://github.com/obuntu-os/obuntu/archive/refs/heads/master.tar.gz}"
TARGET_USER="${1:-obuntu}"

# Sanitize Linux username
TARGET_USER="$(echo "$TARGET_USER" | tr '[:upper:]' '[:lower:]' | sed 's/[^a-z0-9_-]//g')"
if [[ -z "$TARGET_USER" || ! "$TARGET_USER" =~ ^[a-z] ]]; then
  TARGET_USER="obuntu"
fi

echo "[obuntu-wsl 1/5] Enforcing zero-telemetry APT pins (genuine Ubuntu 26.04 LTS preserved)..."
mkdir -p /etc/apt/preferences.d /etc/obuntu /var/lib/obuntu /var/log/obuntu /run/obuntu
cat > /etc/apt/preferences.d/98-obuntu-no-telemetry.pref <<'EOF'
Package: apport apport-gtk apport-symptoms whoopsie ubuntu-report popularity-contest kerneloops
Pin: release *
Pin-Priority: -1
EOF
apt-get purge -y apport whoopsie ubuntu-report popularity-contest 2>/dev/null || true
if [[ -f /etc/default/motd-news ]]; then
  sed -i 's/^ENABLED=.*/ENABLED=0/' /etc/default/motd-news || true
fi

echo "[obuntu-wsl 2/5] Installing official Ubuntu 26.04 CLI, AI, Security & Dev toolchain..."
apt-get update -qq
apt-get install -y --no-install-recommends \
  sudo locales ca-certificates curl gnupg git gh \
  neovim tmux fzf ripgrep fd-find bat eza btop fastfetch direnv jq zoxide bash-completion \
  python3 python3-yaml python3-venv python3-tomli-w build-essential \
  podman podman-compose aardvark-dns wslu xclip wl-clipboard \
  ufw libsecret-tools pciutils usbutils

# Install starship prompt if available in Ubuntu universe (or official binary fallback)
apt-get install -y --no-install-recommends starship 2>/dev/null || true

echo "[obuntu-wsl 3/5] Configuring GPG-signed Obuntu APT repo & installing obuntu-core, obuntu-security & obuntu-ai..."
mkdir -p /etc/apt/keyrings
if curl -fsSL "${UPSTREAM_APT_URI}/obuntu-archive-keyring.gpg" -o /etc/apt/keyrings/obuntu-archive-keyring.gpg; then
  chmod 0644 /etc/apt/keyrings/obuntu-archive-keyring.gpg
  cat > /etc/apt/sources.list.d/obuntu-upstream.sources <<EOF
Types: deb
URIs: ${UPSTREAM_APT_URI}
Suites: resolute
Components: main
Signed-By: /etc/apt/keyrings/obuntu-archive-keyring.gpg
EOF
  apt-get update -qq || true
fi

if apt-cache show obuntu-core obuntu-security obuntu-ai >/dev/null 2>&1; then
  apt-get install -y --no-install-recommends obuntu-core obuntu-security obuntu-ai
else
  echo "[obuntu-wsl] APT packages not yet mirrored; installing directly from master archive..."
  TMPDIR="$(mktemp -d)"
  trap 'rm -rf "$TMPDIR"' EXIT
  curl -fsSL "$OBUNTU_REPO_TARBALL" -o "$TMPDIR/obuntu.tar.gz"
  tar -xzf "$TMPDIR/obuntu.tar.gz" -C "$TMPDIR"
  SRC_DIR="$(find "$TMPDIR" -maxdepth 1 -mindepth 1 -type d | head -n 1)"

  if [[ ! -d "${SRC_DIR}/overlay" ]]; then
    echo "FAIL: Obuntu overlay directory missing in archive" >&2
    exit 1
  fi

  install -d -m 0755 /usr/local/bin /usr/local/lib/obuntu /usr/share/obuntu /etc/obuntu/llm-profiles /etc/profile.d /etc/xdg/fastfetch
  cp -a "${SRC_DIR}/overlay/usr/local/bin/." /usr/local/bin/
  cp -a "${SRC_DIR}/overlay/usr/local/lib/obuntu/." /usr/local/lib/obuntu/
  [[ -d "${SRC_DIR}/overlay/usr/share/obuntu/skills" ]] && cp -a "${SRC_DIR}/overlay/usr/share/obuntu/skills" /usr/share/obuntu/
  [[ -d "${SRC_DIR}/overlay/usr/share/obuntu/llm-native" ]] && cp -a "${SRC_DIR}/overlay/usr/share/obuntu/llm-native" /usr/share/obuntu/
  [[ -d "${SRC_DIR}/overlay/etc/obuntu/llm-profiles" ]] && cp -a "${SRC_DIR}/overlay/etc/obuntu/llm-profiles/." /etc/obuntu/llm-profiles/
  [[ -f "${SRC_DIR}/overlay/etc/profile.d/99-obuntu-privacy.sh" ]] && cp -a "${SRC_DIR}/overlay/etc/profile.d/99-obuntu-privacy.sh" /etc/profile.d/
  [[ -f "${SRC_DIR}/overlay/etc/xdg/fastfetch/config.jsonc" ]] && cp -a "${SRC_DIR}/overlay/etc/xdg/fastfetch/config.jsonc" /etc/xdg/fastfetch/
  chmod 0755 /usr/local/bin/obuntu* /usr/local/lib/obuntu/sh/*.sh 2>/dev/null || true
  find /usr/local/lib/obuntu -name '*.py' ! -path '*/computer/*' ! -name '__init__.py' -exec chmod 0755 {} + 2>/dev/null || true
fi

cat > /etc/obuntu/release <<'EOF'
OBUNTU_NAME="Obuntu"
OBUNTU_VERSION="26.04.1"
OBUNTU_ENVIRONMENT="wsl2"
OBUNTU_BASE_OS="Ubuntu 26.04.1 LTS (Resolute Raccoon)"
OBUNTU_PRIVACY_ZERO_TELEMETRY="true"
EOF

echo "[obuntu-wsl 4/5] Creating default WSL user (${TARGET_USER}) & configuring /etc/wsl.conf..."
if ! id -u "$TARGET_USER" >/dev/null 2>&1; then
  useradd -m -s /bin/bash -G sudo,adm,plugdev "$TARGET_USER" 2>/dev/null || useradd -m -s /bin/bash -G sudo "$TARGET_USER"
fi
echo "${TARGET_USER} ALL=(ALL) NOPASSWD:ALL" > "/etc/sudoers.d/90-obuntu-${TARGET_USER}"
chmod 0440 "/etc/sudoers.d/90-obuntu-${TARGET_USER}"

cat > /etc/wsl.conf <<EOF
[boot]
systemd=true

[user]
default=${TARGET_USER}

[interop]
enabled=true
appendWindowsPath=true
EOF

echo "[obuntu-wsl 5/5] Configuring user shell & Obuntu AI skills..."
USER_HOME="$(getent passwd "$TARGET_USER" | cut -d: -f6)"
cat > "${USER_HOME}/.bashrc.obuntu" <<'EOF'
# Obuntu WSL2 shell defaults
export PATH="/usr/local/bin:$HOME/.local/bin:$PATH"
if command -v starship >/dev/null 2>&1; then
  eval "$(starship init bash)"
fi
if command -v zoxide >/dev/null 2>&1; then
  eval "$(zoxide init bash)"
fi
alias ll='eza -la --git 2>/dev/null || ls -la'
alias cat='batcat --paging=never 2>/dev/null || cat'
EOF

if ! grep -q '\.bashrc\.obuntu' "${USER_HOME}/.bashrc" 2>/dev/null; then
  printf '\n[ -f "$HOME/.bashrc.obuntu" ] && source "$HOME/.bashrc.obuntu"\n' >> "${USER_HOME}/.bashrc"
fi
chown -R "${TARGET_USER}:${TARGET_USER}" "${USER_HOME}"

su - "$TARGET_USER" -c 'obuntu-skills sync 2>/dev/null || true'

# Verify genuine Ubuntu identity preserved
grep -q '^ID=ubuntu' /etc/os-release
echo "[obuntu-wsl] Complete! Genuine Ubuntu 26.04.1 LTS + Obuntu CLI/AI/Security ready in WSL2."
echo "Try: obuntu-diag | obuntu-ai | obuntu-llm probe | obuntu-trivy | obuntu-privacy | fastfetch"
