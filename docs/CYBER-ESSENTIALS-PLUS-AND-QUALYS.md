# Cyber Essentials Plus v3.3.1 & Qualys Cloud Agent Guide (Obuntu)

> **Status: Experimental.** The checks below have not yet been tested end to end against a real Cyber Essentials Plus assessment or a live Qualys subscription. Obuntu's tools *report what they find*; they do not certify compliance and cannot guarantee a pass. Your assessor and your scanner have the final word. See [Feature status](ARCHITECTURE-AND-FEATURES.md#feature-status).

## 1. Standard Ubuntu 26.04 LTS Identity & `dpkg` Inventory

Vulnerability scanners (**Qualys Cloud Agent / VMDR**, **Nessus**, **OpenVAS**) and **Cyber Essentials Plus** assessors rely on `/etc/os-release` and `dpkg` package inventories to match Ubuntu Security Notices (USNs).

- **Untouched OS Identity:** Obuntu never modifies `/etc/os-release` (`ID=ubuntu`, `VERSION_ID="26.04"`, `VERSION_CODENAME=resolute`).
- **Ubuntu packages come from Ubuntu:** Every desktop, terminal, security, capture and developer tool (`hyprland`, `foot`, `ghostty`, `greetd`, `tuigreet`, `ufw`, `apparmor`, `auditd`, `fail2ban`, `unattended-upgrades`, `fwupd`, `neovim`, `thunar`, `tesseract-ocr`, etc.) is installed from **official Canonical Ubuntu 26.04 LTS repositories**. No Ubuntu base package is modified.
- **Obuntu's own packages are visible in `dpkg`:** `obuntu-core`, `obuntu-desktop`, `obuntu-security`, `obuntu-ai`, `obuntu-workstation`, `quickshell` (not yet in Ubuntu 26.04 universe) and `waypilot-core` come from Obuntu's GPG-signed APT repo ([https://obuntu.dev/](https://obuntu.dev/)). Scanners will list them as non-Ubuntu packages; they are not matched against USNs.
- **GNOME & XFCE Removal + APT Pin:** GNOME and XFCE desktop session packages (`gnome-shell`, `gdm3`, `mutter`, `ubuntu-desktop*`, `xfce4-session`, `xfwm4`, `xfdesktop4`, `lightdm`, `xubuntu-desktop*`, `nautilus`, `libreoffice*`, `rhythmbox`, etc.) are purged during install and blocked from accidental reinstallation via `/etc/apt/preferences.d/99-obuntu-no-gnome`.
- **Qualys Enrollment:** Run `obuntu-qualys-check --setup` (or via `Super + Ctrl + S` → *Qualys Cloud Agent Setup*). `obuntu-qualys-check` reports the agent's real state (installed, service active, activated) rather than a blanket "ready".

## 2. Automatic Security Updates (supports the CE+ 14-day patching rule)

Obuntu pulls directly from official Ubuntu `resolute`, `resolute-updates` and `resolute-security` repositories, with no third-party mirror in between:

- `obuntu-instant-update.timer` runs `apt-get update && unattended-upgrade` every **4 hours** (systemd `OnCalendar` with catch-up, so a run missed while the laptop was asleep happens on wake).
- `fwupd` firmware updates run when you use `obuntu-update`; they are not part of the 4-hour timer.
- `.github/workflows/upstream-apt-release.yml` rebuilds `quickshell` daily against `ubuntu:26.04`, verifies installation on clean Ubuntu 26.04, signs the APT repo (`InRelease` / `Release.gpg`), and deploys to GitHub Pages.
- The Security panel in the top bar shows pending updates and `reboot-required`, and can install updates with a graphical password prompt (tested 2026-12-15).
- `obuntu-trivy` counts **unique CVEs**, split into fixable vs total, and only raises **ACTION REQUIRED** for fixable Critical/High or CISA KEV (known-exploited) CVEs that have been outstanding for more than 14 days. Unfixed CVEs with no Ubuntu patch are reported but are not something Obuntu can patch.

## 3. Cyber Essentials Plus v3.3.1 Control Mapping

What each control is mapped to, and the command to check it yourself. A row here means "Obuntu configures this and here is how to verify it", not "this control passes".

| CE+ Control | Obuntu Implementation | Verification Command |
|---|---|---|
| Supported OS | Ubuntu 26.04.1 LTS (supported to 2031), untouched `/etc/os-release`, plus Obuntu's own signed packages | `obuntu-diag` |
| Minimal Attack Surface | GNOME removal + APT `Pin-Priority: -1` block | `dpkg -l gnome-shell gdm3` |
| Automatic Security Updates | `unattended-upgrades` on a 4-hour systemd timer with catch-up | `systemctl status obuntu-instant-update.timer` |
| Host Firewall | `ufw` enabled by default (`deny incoming`, `allow outgoing`) | `sudo ufw status verbose` |
| Mandatory Access Control | AppArmor enforcing + `auditd` + sysctl hardening. `fail2ban`'s SSH jail is enabled only when an SSH server is installed (none is by default) | `sudo aa-status` |
| Full-Disk Encryption | LUKS2 on LVM + ext4, set up by the guided Obuntu installer (experimental) or the classic Ubuntu installer | `lsblk -f` |
| UEFI Secure Boot | Official Ubuntu signed shim & kernel preserved in ISO | `mokutil --sb-state` |
| Least Privilege | Passwordless `sudo` & autologin removed; PAM pwquality | `obuntu-security sudo` |
| Screen Lock Timeout | `hypridle` 5-minute lock (`hyprlock` PAM) | `/usr/share/obuntu/hypr/hypridle.conf` |
| Application Control | Approved signed APT catalogue (`obuntu-pkg`) | `obuntu-pkg list` |
| Data Hygiene (PII) | RAM-only clipboard + one-key wipe (`Super+Ctrl+Alt+W`) | `obuntu-clipboard wipe` |
| AI Data Boundary | Local-only Ollama/Whisper + PII redaction by default | `/etc/obuntu/ai-policy.toml` |
| Audit Evidence | One-command JSON + Markdown + dpkg inventory bundle | `obuntu-diag --evidence` |
