# Cyber Essentials Plus v3.3.1 & Qualys Cloud Agent Compliance Guide (Obuntu)

## 1. Pure Official Ubuntu 26.04 LTS Identity & `dpkg` Inventory (Qualys Ready)

Vulnerability scanners (**Qualys Cloud Agent / VMDR**, **Nessus**, **OpenVAS**) and **Cyber Essentials Plus** assessors rely on `/etc/os-release` and `dpkg` package inventories to match Ubuntu Security Notices (USNs).

- **Untouched Official OS Identity:** Obuntu never modifies `/etc/os-release` (`ID=ubuntu`, `VERSION_ID="26.04"`, `VERSION_CODENAME=resolute`).
- **Zero Custom Distro Packages in `dpkg`:** Every desktop, terminal, security, capture, and developer tool (`hyprland`, `foot`, `ghostty`, `greetd`, `tuigreet`, `ufw`, `apparmor`, `auditd`, `fail2ban`, `unattended-upgrades`, `fwupd`, `neovim`, `thunar`, `tesseract-ocr`, etc.) is installed straight from **official Canonical Ubuntu 26.04 LTS repositories**.
- **Single Upstream Compiled Package (`quickshell`):** Only `quickshell` (not yet in Ubuntu 26.04 universe) is installed from Obuntu's GPG-signed upstream APT repo ([https://jordan-hall.github.io/obuntu/](https://jordan-hall.github.io/obuntu/)), rebuilt daily against official Ubuntu 26.04 LTS Qt6 ABI.
- **Complete GNOME & XFCE Removal + APT Pin:** All GNOME and XFCE desktop session packages (`gnome-shell`, `gdm3`, `mutter`, `ubuntu-desktop*`, `xfce4-session`, `xfwm4`, `xfdesktop4`, `lightdm`, `xubuntu-desktop*`, `nautilus`, `libreoffice*`, `rhythmbox`, etc.) are purged during install and blocked from accidental reinstallation via `/etc/apt/preferences.d/99-obuntu-no-gnome`.
- **Qualys Enrollment:** Run `obuntu-qualys-check --setup` (or via `Super + Ctrl + S` → *Qualys Cloud Agent Setup*).

## 2. Instant Upstream Security Updates (14-Day CE+ Patch SLA)

Obuntu connects directly to official Ubuntu `resolute`, `resolute-updates`, and `resolute-security` repositories with zero mirror lag:

- `obuntu-instant-update.timer` runs every **4 hours** (`apt-get update && unattended-upgrade -v`).
- `fwupd` keeps UEFI/BIOS and peripheral firmware patched.
- `.github/workflows/upstream-apt-release.yml` automatically rebuilds `quickshell` daily against `ubuntu:26.04`, verifies installation on clean Ubuntu 26.04, signs the APT repo (`InRelease` / `Release.gpg`), and deploys to GitHub Pages.
- The Quickshell top bar shows live CE+ security status (`🛡 CE+ PASS` vs `↑ N Sec`) and highlights `reboot-required` immediately.

## 3. Cyber Essentials Plus v3.3.1 Control Mapping

| CE+ Control | Obuntu Implementation | Verification Command |
|---|---|---|
| Supported Official OS | Official Ubuntu 26.04.1 LTS Desktop + zero custom distro `.deb`s | `obuntu-diag` |
| Minimal Attack Surface | Complete GNOME removal + APT `Pin-Priority: -1` block | `dpkg -l gnome-shell gdm3` |
| Automatic Security Updates | `unattended-upgrades` + 4h systemd timer (zero delay) | `systemctl status obuntu-instant-update.timer` |
| Host Firewall | `ufw` enabled by default (`deny incoming`, `allow outgoing`) | `sudo ufw status verbose` |
| Mandatory Access Control | AppArmor enforcing + `auditd` + `fail2ban` + sysctl hardening | `sudo aa-status` |
| Full-Disk Encryption | Interactive LUKS2 FDE in graphical Ubuntu Desktop installer | `lsblk -f` |
| UEFI Secure Boot | Official Ubuntu signed shim & kernel preserved in ISO | `mokutil --sb-state` |
| Least Privilege | Passwordless `sudo` & autologin removed; PAM pwquality | `obuntu-security sudo` |
| Screen Lock Timeout | `hypridle` 5-minute mandatory lock (`hyprlock` PAM) | `/usr/share/obuntu/hypr/hypridle.conf` |
| Application Control | Approved signed APT catalogue (`obuntu-pkg`) | `obuntu-pkg list` |
| Data Hygiene (PII) | RAM-only clipboard + instant wipe (`Super+Ctrl+Alt+W`) | `obuntu-clipboard wipe` |
| AI Data Boundary | Local-only Ollama/Whisper + PII redaction by default | `/etc/obuntu/ai-policy.toml` |
| Audit Evidence | One-command JSON + Markdown + dpkg inventory bundle | `obuntu-diag --evidence` |
