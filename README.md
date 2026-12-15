<picture>
  <source media="(prefers-color-scheme: dark)" srcset="site/obuntu-wordmark-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="site/obuntu-wordmark-light.svg">
  <img src="site/obuntu-wordmark-light.svg" alt="Obuntu" height="64">
</picture>

**Built for you. Approved for work.**

Obuntu isn't a fork and it isn't a stripped-back shell. You get genuine Ubuntu 26.04 LTS underneath so work scanners pass out of the box, with Hyprland, zero telemetry, bootable GRUB rollback, dev tools and optional local AI sorted on top.

<img src="site/img/obuntu-desktop.png" alt="Obuntu desktop running Hyprland, Quickshell top bar, 36px obsidian dock, dark Thunar, Foot terminal and welcome notification" width="100%">

**[Try Obuntu native (Mac · Win · Linux)](#try-obuntu-before-you-install)** · **[Boot Obuntu in your browser](https://obuntu.dev/try/?boot=1)** · **[Download Obuntu](https://obuntu.dev/download/)** · [Make a share card](https://obuntu.dev/share/) · [Website](https://obuntu.dev/) · [Security](https://obuntu.dev/security/)

---

## Try Obuntu before you install

| How | Runner | What you get |
|---|---|---|
| **macOS (Apple Silicon M1-M5, macOS 14+)** | `brew install --cask obuntu-os/obuntu/try-obuntu` or [Try-Obuntu-macOS-arm64.dmg](https://github.com/obuntu-os/obuntu/releases/latest/download/Try-Obuntu-macOS-arm64.dmg) (`109 KB`) | Native Swift app on Apple's `Virtualization.framework`. No UTM or QEMU needed. Homebrew strips quarantine so there is no Gatekeeper popup. Retina VirtIO GPU, audio, clipboard, `~/ObuntuShared` and real `Super`/Command keys. |
| **Windows 10/11 (x64)** | [Try-Obuntu-Windows-x64.exe](https://github.com/obuntu-os/obuntu/releases/latest/download/Try-Obuntu-Windows-x64.exe) (`20 KB`), [Try-Obuntu-Windows-x64.msix](https://github.com/obuntu-os/obuntu/releases/latest/download/Try-Obuntu-Windows-x64.msix) (`20 KB`), or `irm https://raw.githubusercontent.com/obuntu-os/obuntu/master/scripts/try-obuntu.ps1 \| iex` | Uses Windows' built-in .NET 4.8 (no runtime downloads). Pick **Boot Desktop VM** (WHPX + UEFI + auto QEMU via `winget`) or **Install Obuntu in WSL2** (`-WSL` installs Canonical Ubuntu 26.04.1 LTS with Obuntu's CLI, AI, LLM, MCP and zero-telemetry stack). |
| **Linux (x64 / ARM64)** | `curl -fsSL https://raw.githubusercontent.com/obuntu-os/obuntu/master/scripts/try-obuntu.sh \| bash` (`4 KB`) | Native KVM + QEMU hardware VM with VirGL 3D GPU (`virtio-vga-gl`), OVMF UEFI, PipeWire audio and SHA-256 verification. |
| **Instant browser preview** | [Boot in this tab](https://obuntu.dev/try/?boot=1) | Zero-download WebAssembly Linux kernel booting real Ubuntu 26.04.1 with Hyprland, dock, Thunar and Foot locally over WebGL. |

Checksums and signing: [SHA256SUMS-try-apps](https://github.com/obuntu-os/obuntu/releases/latest/download/SHA256SUMS-try-apps) · [Code Signing Policy](docs/CODE-SIGNING-POLICY.md) · [MIT Licence](LICENSE). Each desktop runner downloads and SHA-256 checks the official Obuntu ISO onto a thin 32 GB sparse disk automatically.

---

## What you actually get

### 1. Fast Wayland desktop (no GNOME or XFCE bloat)
- **Hyprland + Quickshell + 36px dock:** Legacy GNOME and XFCE desktop sessions are stripped and APT-pinned out so they never creep back in. One command menu (`Super+Space`) covers apps, files, themes, Wi-Fi, Tailscale and AI.
- **25 live themes & 10 custom wallpapers:** `obuntu-theme-set` switches Hyprland borders, Quickshell, dock, GTK3/4, Foot, Ghostty, Neovim, tmux, Mako and wallpaper together (defaults to `Obuntu Obsidian`).
- **Thunar + Tailscale + drop-in AppImages:** Standalone Thunar with `smb://`, `sftp://`, `davs://`, zip extraction and Tailscale peer browsing (`obuntu-connect`). Drop any `.AppImage` into `~/Applications` and `obuntu-appimage` pulls the real SVG/PNG icon, fixes Electron/Wayland and adds it to your launcher with 0 MB idle RAM.
- **Daily Ubuntu apps stay:** `snapd`, Flatpak, CUPS, ModemManager, Brave, Foot, Ghostty and official Ubuntu hardware/NVIDIA drivers all keep working.

### 2. Real Ubuntu underneath, zero telemetry & zero-RAM CVE checks
- **Untouched Ubuntu 26.04 LTS + 7 GPG-signed APT packages:** Zero modified Ubuntu base packages and untouched `/etc/os-release` (supported to 2031) so vulnerability scanners match standard Ubuntu with no exceptions. Updates pull from `resolute-security` every 4 hours plus `fwupd`. Obuntu itself upgrades via standard `sudo apt update && sudo apt upgrade` through 7 GPG-signed multi-arch APT packages: `obuntu-core`, `obuntu-desktop`, `obuntu-security`, `obuntu-ai`, `obuntu-workstation` (meta-package, while WSL2 installs `obuntu-core obuntu-security obuntu-ai`), `quickshell` and `waypilot-core`.
- **Zero-telemetry baseline (`obuntu-privacy`):** Strips and APT-pins out `apport`, `whoopsie`, `ubuntu-report`, `popularity-contest` and `kerneloops`, turns off connectivity probes, applies managed privacy policies to 6 browsers (keeping Safe Browsing on), and sets 17 CLI/SDK opt-outs.
- **Trivy + live Canonical USN & CISA KEV (`obuntu-trivy`):** Cross-checks installed packages against Trivy, live Ubuntu Security Notices and CISA KEV at 0 MB idle RAM. Opens a local HTML dashboard and can autopatch fixable Critical/High CVEs after taking a Btrfs pre-snapshot (`on-demand`, `boot`, `daily`, `watch`, `always`).
- **Locked down out of the box:** Canonical-signed UEFI Secure Boot, LUKS2 full-disk encryption (optional TPM 2.0 unlock), `ufw`, AppArmor, `auditd`, `fail2ban`, pinned 40-char GPG repo fingerprints over TLS 1.2+, RAM-only clipboard with local secret/UK-PII redaction (`Super+Ctrl+Shift+V`), and `obuntu-diag`.

### 3. Bootable rollback & daily dev tools
- **Whole-OS GRUB rollback:** Encrypted Btrfs (`@` + `@home`) with pre/post-`apt` Snapper snapshots. If an update breaks a display or driver, reboot into the earlier snapshot straight from GRUB.
- **Built-in dev tools:** `obuntu-project` (`Super+P` git repo + named tmux switcher), `obuntu-remote` (`Super+Ctrl+Alt+R` lid-closed Tailscale dev mode with screen lock active), `obuntu-sync` (AES-256 encrypted config/manifest backup that never touches `~/.ssh`), `obuntu-scaffold` (offline project generator with `AGENTS.md` and rootless Podman), `tdl` and `fip`.

### 4. Optional local AI, voice & computer control (local by default)
- **Universal AI Hub (`Super+Ctrl+X`, `obuntu-ai`):** 23 providers across local engines (Ollama, llama-server, vLLM, LM Studio), keyring-backed APIs (including OpenCode Zen) and subscription CLIs (Claude Code, Codex, Gemini CLI, Antigravity, Cursor, Kiro, Pi, OpenCode, GitHub Copilot) with task routing, automatic MCP/skill sync and local usage stats. Stays local-only with PII redaction on until you run `sudo obuntu-ai policy hybrid`.
- **LLM hardware profiler & 4-tier GGUF splitter (`obuntu-llm` / `obuntu-ai llm`):** Profiles CPU/GPU/NVMe with native C/C++ microbenchmarks, plans 4-tier VRAM → RAM → NVMe → LAN/Tailscale RPC GGUF splits, builds optimised engines (`llama-cpp`, `xolotl`, `rustingstrata`), and exposes read-only `obuntu_llm_probe` / `obuntu_llm_plan` MCP tools + `obuntu-llm-tune` agent skill.
- **Wayland computer control (`obuntu-computer`, `Super+Alt+A`):** Backed by `waypilot-core` (zero-`unsafe` Rust, 0 MB idle RAM) for pipelined AT-SPI2 actions, pure-Wayland virtual mouse control (glides, hover, drag-and-drop, right/double/triple click and scroll with zero `/dev/uinput` or daemons), fast dHash/blackout, loopback Browser CDP on `127.0.0.1` (Brave/Chromium/Chrome, blocking `chrome-extension://` vaults), reusable `{{param}}` macros (`obuntu-computer macro`), a native `GUI Models` tab for 16 open-source models (`obuntu-computer models --pick`), and a 5-case offline benchmark (`obuntu-computer bench`).
- **Hard human safety gates:** Pointer-only confirmation for sensitive actions (passwords, delete, send, pay, terminal commands), mid-action physical mouse takeover, sub-1 ms `Esc Esc` kill switch (`waypilot-core`), Visual Guide mode (`@@`), `obuntu-mcp` (read-only system/LLM tools plus 17 gated computer/CDP/macro tools with `--computer`), and `obuntu-ai-sandbox --offline`.
- **Local OpenWhisper voice:** Voice Computer Pilot (`Super+Alt+V` single turn / `Super+Ctrl+Alt+V` continuous) plus AT-SPI2 field-aware live streaming dictation (`Alt+Space`) that revises words in place as you speak, refuses password fields, and handles spoken edits like *"scratch that"* or *"delete last sentence"*.

---

## Everyday keys

| Action | Keys |
|---|---|
| Command menu (apps, themes, Wi-Fi, Tailscale, `=calc`, `/files`, `?ai`, `@do`, `@@guide`, `!cmd`) | `Super+Space` |
| Terminal (shared Foot server) | `Super+Return` |
| Universal AI Hub (23 providers, routing, MCP/skills, usage) | `Super+Ctrl+X` |
| AI bar / AI scratchpad | `Super+A` / `Super+X` |
| Wayland computer control / Visual Guide (`@@`) | `Super+Alt+A` / `Super+Shift+Alt+A` |
| OpenWhisper Voice Pilot (single turn / continuous) | `Super+Alt+V` / `Super+Ctrl+Alt+V` |
| Live streaming dictation (field-aware, skips passwords) | `Alt+Space` |
| Emergency AI stop (sub-1 ms Rust kill switch) | `Esc Esc` / `Super+Shift+Escape` |
| Project git repo switcher (named tmux workspace) | `Super+P` |
| Remote phone dev mode (AC lid-closed + Tailscale) | `Super+Ctrl+Alt+R` |
| Redact clipboard secrets & UK PII in place | `Super+Ctrl+Shift+V` |
| Keep-Awake app picker | `Super+Ctrl+Alt+A` |
| Scaffold app, service, plugin or theme | `Super+Alt+N` |
| Live shortcut cheat sheet (parsed from config) | `Super+K` |

---

## Install on real hardware

### Fresh install (direct ISO download)

Download a single-file ISO from [the download page](https://obuntu.dev/download/) or [GitHub Releases](https://github.com/obuntu-os/obuntu/releases), flash to USB or drop onto Ventoy, and boot with Secure Boot on:

| Platform | Image |
|---|---|
| Intel / AMD 64-bit | `obuntu-26.04.1-amd64.iso` |
| ARM 64-bit (Apple silicon VM & ARM hardware) | `obuntu-26.04.1-arm64.iso` |

Pick **Install Obuntu** in the boot menu and the guided installer opens full screen: keyboard, time zone, Wi-Fi, your account, which drive, and encryption (LUKS2, unlocked with your password). It erases the whole chosen drive, including old partitions, LVM, LUKS and other operating systems, after you type `ERASE`, then installs Obuntu on Btrfs with snapshots and restarts when done. For manual partitioning or dual boot, pick **Install Obuntu (classic Ubuntu installer)** instead.

### Convert an existing Ubuntu 26.04 machine

Adds Obuntu's GPG-signed APT repo and installs `obuntu-workstation` (`obuntu-core`, `obuntu-desktop`, `obuntu-security`, `obuntu-ai`, `quickshell`, `waypilot-core`) so `sudo apt upgrade` keeps Obuntu updated cleanly. Your files, browsers, snaps and Ubuntu identity stay untouched. Interactive picker by default, or pass `--defaults` for unattended setup:

```bash
curl -fsSL https://raw.githubusercontent.com/obuntu-os/obuntu/master/scripts/obuntu-customize.sh | sudo bash
```

### Repair an installed machine

Login screen glitching, or an install that stopped part-way (for example with no internet)? Switch to a text console with **Ctrl+Alt+F2**, log in, and run the repair script. It fixes the login screen, finishes interrupted package installs, restores missing Obuntu files and re-enables services. Add `--check` to only report problems, or `--offline` to skip downloads:

```bash
curl -fsSL https://raw.githubusercontent.com/obuntu-os/obuntu/master/scripts/obuntu-repair.sh | sudo bash
```

No internet at all? Copy this repository to a USB stick and run `sudo bash scripts/obuntu-repair.sh` from it: it uses the `overlay/` folder next to it.

---

## Repository layout

| Path | Contents |
|---|---|
| `overlay/` | Desktop, dock, cursors, AI Hub, computer control, `obuntu-*` tools, hardening and themes |
| `iso/` | Autoinstall and GRUB setup for the bootable images |
| `scripts/` | Build scripts for Quickshell `.deb`, signed APT repo, ISOs, native Try runners, site and overlay |
| `site/` | Project website, share card maker (`site/share/`) and in-browser desktop (`site/try/`) powered by [unkernel](https://github.com/pithings/unkernel) |
| `tests/` | Package, scaffold and ISO verification |
| `docs/` | Architecture and feature reference |

---

## Disclaimer & Trademarks

Obuntu is an independent, unofficial community project. It is not affiliated with, sponsored by, or endorsed by Canonical Ltd, Ubuntu, Hyprland, Aqua Security (Trivy), or any other company, vendor, or project mentioned in this repository. All product names, logos, and trademarks belong to their respective owners.
