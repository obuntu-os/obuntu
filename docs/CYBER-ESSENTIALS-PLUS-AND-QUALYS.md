# Cyber Essentials Plus v3.3.1 & Qualys Cloud Agent Guide (Obuntu)

> **Status: Tested** (2026-12-17, `compliance-checks` in [feature-status.json](feature-status.json)). `obuntu-diag` and `obuntu-qualys-check` have been verified on real hardware against a live `qualys-cloud-agent` installation, though Obuntu's tools *report what they find*; they do not certify compliance and cannot guarantee a Cyber Essentials Plus assessment pass. Your assessor and your scanner have the final word. See [Feature status](ARCHITECTURE-AND-FEATURES.md#feature-status).

## 1. Standard Ubuntu 26.04 LTS Identity & `dpkg` Inventory

Vulnerability scanners (**Qualys Cloud Agent / VMDR**, **Nessus**, **OpenVAS**) and **Cyber Essentials Plus** assessors rely on `/etc/os-release` and `dpkg` package inventories to match Ubuntu Security Notices (USNs).

- **Untouched OS Identity:** Obuntu never modifies `/etc/os-release` (`ID=ubuntu`, `VERSION_ID="26.04"`, `VERSION_CODENAME=resolute`).
- **Ubuntu packages come from Ubuntu:** Every desktop, terminal, security, capture and developer tool (`hyprland`, `foot`, `ghostty`, `greetd`, `tuigreet`, `ufw`, `apparmor`, `auditd`, `fail2ban`, `unattended-upgrades`, `fwupd`, `neovim`, `tesseract-ocr`, and optional `thunar`, etc.) is installed from **official Canonical Ubuntu 26.04 LTS repositories**. No Ubuntu base package is modified.
- **Obuntu's own packages are visible in `dpkg`:** `obuntu-core`, `obuntu-desktop`, `obuntu-security`, `obuntu-ai`, `obuntu-workstation`, `obuntu-doctor` (native Rust diagnostics daemon/CLI), `obuntu-flea` (default native Rust/GPUI file manager), `quickshell` (not yet in Ubuntu 26.04 universe) and `waypilot-core` — plus optional add-on packages when installed (`obuntu-console` from `obuntu-os/obuntu-cloud`, `obuntu-ai-*` model packages from `obuntu-os/obuntu-ai`, `obuntu-ai-studio`, `obuntu-s1`, and `obuntu-gliff`) — come from Obuntu's GPG-signed APT repo ([https://obuntu.dev/](https://obuntu.dev/)). Scanners will list them as non-Ubuntu packages; they are not matched against USNs.
- **GNOME & XFCE Removal + APT Pin:** GNOME and XFCE desktop session packages (`gnome-shell`, `gdm3`, `mutter`, `ubuntu-desktop*`, `xfce4-session`, `xfwm4`, `xfdesktop4`, `lightdm`, `xubuntu-desktop*`, etc.) are purged during install and blocked from accidental reinstallation via `/etc/apt/preferences.d/99-obuntu-no-gnome`. Apps such as `nautilus`, `libreoffice*` and `rhythmbox` are also purged, but the pin does not block them, so they can be reinstalled.
- **Qualys Enrollment:** Run `obuntu-qualys-check --setup` (or via `Super + Ctrl + S` → *Qualys Cloud Agent Setup*). It prints the manual enrolment steps; it does not install or activate the agent for you. `obuntu-qualys-check` reports the agent's real state (installed, service active, activated) rather than a blanket "ready".

## 2. Automatic Security Updates (supports the CE+ 14-day patching rule)

Obuntu pulls Ubuntu updates directly from the official Ubuntu `resolute`, `resolute-updates` and `resolute-security` repositories (plus ESM when enabled), with no third-party mirror in between. Obuntu's own packages come from Obuntu's APT repo:

- `obuntu-instant-update.timer` runs `apt-get update && unattended-upgrade` every **4 hours** (systemd `OnCalendar` with up to 10 minutes' random delay and catch-up, so a run missed while the laptop was asleep happens on wake). It installs Ubuntu security, updates and ESM upgrades plus Obuntu-repo upgrades, and also updates Zen.
- `obuntu-update` checks for `fwupd` firmware updates; install them from Update › Firmware. Firmware is not part of the 4-hour timer.
- `.github/workflows/upstream-apt-release.yml` rebuilds `quickshell`, `waypilot-core`, `obuntu-doctor`, `obuntu-flea` and the `obuntu-*` packages daily against `ubuntu:26.04` (plus fetches optional `obuntu-console` / `obuntu-ai-*` `.deb` releases), verifies installation on clean Ubuntu 26.04, signs the APT repo (`InRelease` / `Release.gpg`), and deploys it to Cloudflare Pages (obuntu.dev), mirrored to GitHub Pages.
- The Security panel in the top bar shows pending updates and `reboot-required`, and can install updates with a graphical password prompt (tested 2026-12-15).
- `obuntu-trivy` counts **unique CVEs**, split into fixable vs total, and only raises **ACTION REQUIRED** for fixable Critical/High or CISA KEV (known-exploited) CVEs whose fix has been available for 14 days or more (counted from the USN date, or from when Obuntu first saw the fix). Known-exploited CVEs are flagged only when a fix exists. Unfixed CVEs with no Ubuntu patch are reported but are not something Obuntu can patch.
- **Anti-malware is optional** (Off by default): Security > Malware protection, or the guided installer. Light = up-to-date ClamAV signatures plus scheduled low-priority scans; Full adds on-access scanning of Downloads and USB drives. When on, `obuntu-diag` check **AV-01** passes only with signatures under 2 days old (and, in Full, the scanner running); when off it is an "optional, off" note, not a failure. Design, research and costs: [security-malware.md](security-malware.md).
- **Scan findings Obuntu checks for itself** (`obuntu-security vulns`, checks `VS-01`..`VS-05` in `obuntu-diag`): fixes that exist only in Ubuntu Pro (listed per notice, with whether an Obuntu backport is available), enabled apt repositories the unattended updater does not cover, held or kept-back packages, old kernels left installed, and hand-installed `.deb` packages that nothing updates. The updater also turns the signed backports suite on by itself (unless Ubuntu Pro is attached or you ran `obuntu-security backports disable`) and takes updates from every third-party repository Obuntu adds, including phased ones (tracked as `Tested` in [feature-status.json](feature-status.json)).
- **What an external scan can still report on an Obuntu machine without Ubuntu Pro:** Ubuntu ships some universe-package fixes only in Ubuntu Pro (for example FFmpeg, mbedTLS, Tesseract, Qt 6, pip's wheel). Qualys-style scanners compare package versions with the Pro version, so these stay flagged until Obuntu publishes an approved backport (`scripts/security-backports/`, patch or point-release recipes, see its README) or Ubuntu releases the fix to everyone. Obuntu lists them (VS-01) so they can be recorded as accepted risk; the decoders stay confined by AppArmor (`sudo obuntu-security confine enforce` turns full confinement on).

## 3. Cyber Essentials Plus v3.3.1 Control Mapping

What each control is mapped to, and the command to check it yourself. A row here means "Obuntu configures this and here is how to verify it", not "this control passes".

| CE+ Control | Obuntu Implementation | Verification Command |
|---|---|---|
| Supported OS | Ubuntu 26.04.1 LTS (supported to 2031), untouched `/etc/os-release`, plus Obuntu's own signed packages | `obuntu-diag` |
| Minimal Attack Surface | GNOME removal + APT `Pin-Priority: -1` block | `dpkg -l gnome-shell gdm3` |
| Automatic Security Updates | `unattended-upgrades` on a 4-hour systemd timer with catch-up | `systemctl status obuntu-instant-update.timer` |
| Host Firewall | `ufw` enabled by default (`deny incoming`, `allow outgoing`) | `sudo ufw status verbose` |
| Mandatory Access Control | AppArmor + `auditd` + sysctl hardening (Obuntu's own CE+ check only confirms the AppArmor module is loaded; use `aa-status` to see enforcing profiles). `fail2ban`'s SSH jail is enabled only when an SSH server is installed (none is by default) | `sudo aa-status` |
| Full-Disk Encryption | LUKS2 on LVM + ext4 (or optional Btrfs with snapshots), set up by the guided Obuntu installer (tested) or the classic Ubuntu installer | `lsblk -f` |
| UEFI Secure Boot | Official Ubuntu signed shim & kernel preserved in ISO | `mokutil --sb-state` |
| Least Privilege | Checks for passwordless `sudo` and auto-login (doesn't change them). Password strength uses Ubuntu's default pwquality rules; the guided installer only warns about passwords shorter than 6 characters. WSL installs give the WSL user passwordless `sudo` | `obuntu-security sudo` |
| Screen Lock Timeout | `hypridle` 5-minute lock by default (`hyprlock` PAM); users can change it in `~/.config/hypr/hypridle.conf`, so it is not enforced | `/usr/share/obuntu/hypr/hypridle.conf` |
| Application Control | Approved-package list that `obuntu-pkg` enforces in the Enterprise profile (advisory: `apt` itself isn't restricted) | `obuntu-pkg list` |
| Data Hygiene (PII) | Clipboard history kept in RAM (`$XDG_RUNTIME_DIR`) unless the user opts in to keeping it, one-key wipe (`Super+Ctrl+Alt+W`), and redaction of keys/tokens, emails, IP addresses and UK National Insurance numbers | `obuntu-clipboard wipe` |
| AI Data Boundary | `obuntu-ai` routes to local Ollama/Whisper only by default, with redaction of secrets, emails and IP addresses (not names, phone numbers or NI numbers). Agent CLIs installed separately are not restricted by this policy | `/etc/obuntu/ai-policy.toml` |
| Audit Evidence | One-command JSON + Markdown + dpkg inventory bundle | `obuntu-diag --evidence` |
