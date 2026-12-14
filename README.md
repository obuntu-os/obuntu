<picture>
  <source media="(prefers-color-scheme: dark)" srcset="site/obuntu-wordmark-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="site/obuntu-wordmark-light.svg">
  <img src="site/obuntu-wordmark-light.svg" alt="Obuntu" height="64">
</picture>

**Built for you. Approved for work.**

Obuntu brings together a razor-thin Hyprland desktop, zero-telemetry privacy, bootable GRUB rollback, built-in dev tools and optional local AI — all backed by genuine Ubuntu 26.04 LTS underneath.

<img src="site/img/obuntu-desktop.png" alt="Obuntu desktop running Hyprland, Quickshell top bar, 36px obsidian dock, dark Thunar, Foot terminal and welcome notification" width="100%">

**[Try Obuntu native (Mac · Win · Linux)](#try-obuntu-before-you-install)** · **[Boot Obuntu in your browser](https://jordan-hall.github.io/obuntu/try/?boot=1)** · **[Download Obuntu](https://jordan-hall.github.io/obuntu/download/)** · [Website](https://jordan-hall.github.io/obuntu/) · [Security](https://jordan-hall.github.io/obuntu/security/)

---

## Try Obuntu before you install

| How | Runner | What you get |
|---|---|---|
| **macOS (Apple Silicon M1–M5, macOS 14+)** | `brew install --cask jordan-hall/obuntu/try-obuntu` or [Try-Obuntu-macOS-arm64.dmg](https://github.com/Jordan-Hall/obuntu/releases/latest/download/Try-Obuntu-macOS-arm64.dmg) (`109 KB`) | Native Swift + Apple `Virtualization.framework` (no UTM or QEMU needed). Homebrew strips quarantine automatically (zero Gatekeeper popup). Retina VirtIO GPU, audio, clipboard, `~/ObuntuShared` and real `Super`/Command capture. |
| **Windows 10/11 (x64)** | [Try-Obuntu-Windows-x64.exe](https://github.com/Jordan-Hall/obuntu/releases/latest/download/Try-Obuntu-Windows-x64.exe) (`20 KB`), [Try-Obuntu-Windows-x64.msix](https://github.com/Jordan-Hall/obuntu/releases/latest/download/Try-Obuntu-Windows-x64.msix) (`20 KB`), or `irm https://raw.githubusercontent.com/Jordan-Hall/obuntu/master/scripts/try-obuntu.ps1 \| iex` | Built-in .NET 4.8 dark WinForms app (zero runtime downloads). Pick **Boot Desktop VM** (WHPX + UEFI + auto QEMU via `winget`) or **Install Obuntu in WSL2** (`-WSL` installs Canonical Ubuntu 26.04.1 LTS with Obuntu's CLI, AI, LLM, MCP and zero-telemetry stack). |
| **Linux (x64 / ARM64)** | `curl -fsSL https://raw.githubusercontent.com/Jordan-Hall/obuntu/master/scripts/try-obuntu.sh \| bash` (`4 KB`) | Native KVM + QEMU hardware VM with VirGL 3D GPU (`virtio-vga-gl`), OVMF UEFI, PipeWire audio and SHA-256 verification. |
| **Instant browser preview** | [Boot in this tab](https://jordan-hall.github.io/obuntu/try/?boot=1) | Zero-download WebAssembly Linux kernel booting real Ubuntu 26.04.1 with Hyprland, dock, Thunar and Foot locally over WebGL. |

Checksums & signing: [SHA256SUMS-try-apps](https://github.com/Jordan-Hall/obuntu/releases/latest/download/SHA256SUMS-try-apps) · [Code Signing Policy](docs/CODE-SIGNING-POLICY.md) · [MIT License](LICENSE). Each desktop runner downloads and SHA-256 verifies the official Obuntu ISO onto a thin 32 GB sparse disk automatically.

---

## Four layers. Zero bloat.

### 1. Fast Wayland desktop (zero GNOME or XFCE drag)
- **Hyprland + Quickshell + 36px obsidian dock:** Legacy GNOME and XFCE desktop sessions are stripped and APT-pinned out. One command menu (`Super+Space`) handles apps, files, themes, Wi-Fi, Tailscale and AI.
- **16 coordinated themes:** `obuntu-theme-set` switches Hyprland borders, Quickshell, dock, GTK3/4, Foot, Ghostty, Neovim, tmux, Mako and wallpaper together (defaults to `Obuntu Obsidian`).
- **Thunar + Tailscale + drop-in AppImages:** Standalone Thunar with native `smb://`, `sftp://`, `davs://`, zip extraction and Tailscale peer browsing (`obuntu-connect`). Drop any `.AppImage` into `~/Applications` for automatic real SVG/PNG icon extraction, Electron/Wayland fixes and optional offline sandboxing (`obuntu-appimage`, 0 MB idle RAM).
- **Normal Ubuntu apps stay:** `snapd`, Flatpak, CUPS, ModemManager, Brave, Foot, Ghostty and official Ubuntu hardware/NVIDIA drivers stay working.

### 2. Genuine Ubuntu base, zero telemetry & zero-RAM CVE scanning
- **Untouched Ubuntu 26.04 LTS + GPG-signed `obuntu-*` APT packages:** Zero modified Ubuntu base packages and untouched `/etc/os-release` (supported to 2031) so vulnerability scanners match standard Ubuntu with no exceptions. Updates pull from `resolute-security` every 4 hours plus `fwupd`. Obuntu itself is maintained and upgraded cleanly via standard `sudo apt update && sudo apt upgrade` through 7 GPG-signed multi-arch APT packages: `obuntu-core`, `obuntu-desktop`, `obuntu-security`, `obuntu-ai`, `obuntu-workstation` (meta-package; WSL2 installs `obuntu-core obuntu-security obuntu-ai`), `quickshell` and `waypilot-core`.
- **Zero-telemetry baseline (`obuntu-privacy`):** Removes and APT-pins out `apport`, `whoopsie`, `ubuntu-report`, `popularity-contest` and `kerneloops`, disables connectivity probes, applies managed privacy policies to 6 browsers (keeping Safe Browsing on), and sets 17 CLI/SDK opt-outs.
- **Trivy + live Canonical USN & CISA KEV (`obuntu-trivy`):** Cross-checks installed packages against Trivy, live Ubuntu Security Notices and CISA KEV at 0 MB idle RAM, opens a local HTML dashboard, and can autopatch fixable Critical/High CVEs after taking a Btrfs pre-snapshot (`on-demand`, `boot`, `daily`, `watch`, `always`).
- **Locked down out of the box:** Canonical-signed UEFI Secure Boot, LUKS2 full-disk encryption (optional TPM 2.0 unlock), `ufw`, AppArmor, `auditd`, `fail2ban`, pinned 40-char GPG repo fingerprints over TLS 1.2+, RAM-only clipboard with local secret/UK-PII redaction (`Super+Ctrl+Shift+V`), and `obuntu-diag`.

### 3. Bootable rollback & daily dev workflow
- **Whole-OS GRUB rollback:** Encrypted Btrfs (`@` + `@home`) with pre/post-`apt` Snapper snapshots. If an update breaks a display or driver, reboot into the earlier snapshot straight from GRUB.
- **Built-in dev tools:** `obuntu-project` (`Super+P` git repo + named tmux switcher), `obuntu-remote` (`Super+Ctrl+Alt+R` lid-closed Tailscale dev mode with screen lock active), `obuntu-sync` (AES-256 encrypted config/manifest backup, never touches `~/.ssh`), `obuntu-scaffold` (offline project generator with `AGENTS.md` and rootless Podman), `tdl` and `fip`.

### 4. Local AI, voice & computer control (optional, local by default)
- **Universal AI Hub (`Super+Ctrl+X`, `obuntu-ai`):** 23 providers across local engines (Ollama, llama-server, vLLM, LM Studio), keyring-backed APIs (including OpenCode Zen) and subscription CLIs (Claude Code, Codex, Gemini CLI, Antigravity, Cursor, Kiro, Pi, OpenCode, GitHub Copilot) with task routing, automatic MCP/skill sync and local usage stats. Stays local-only with PII redaction on until you run `sudo obuntu-ai policy hybrid`.
- **Universal LLM hardware profiler & 4-tier GGUF splitter (`obuntu-llm` / `obuntu-ai llm`):** Profiles CPU/GPU/NVMe with native C/C++ microbenchmarks, plans 4-tier VRAM → RAM → NVMe → LAN/Tailscale RPC GGUF splits, builds optimised engines (`llama-cpp`, `xolotl`, `rustingstrata`), and exposes read-only `obuntu_llm_probe` / `obuntu_llm_plan` MCP tools + `obuntu-llm-tune` agent skill.
- **Model-agnostic Wayland computer control (`obuntu-computer`, `Super+Alt+A`):** Backed by `waypilot-core` (zero-`unsafe` Rust, 0 MB idle RAM) for async pipelined AT-SPI2 semantic actions, pure-Wayland virtual pointer control (smooth glides, hover, drag-and-drop, right/double/triple click, wheel scroll — zero `/dev/uinput` or daemons), fast dHash/blackout, loopback Browser CDP on `127.0.0.1` (Brave/Chromium/Chrome, blocks `chrome-extension://` vaults), reusable `{{param}}` semantic macros (`obuntu-computer macro`), a hardware-tiered 16-model open-source picker (`obuntu-computer models --pick` for 1-click Ollama & GUI-agent GGUFs), and a 5-case offline benchmark (`obuntu-computer bench`).
- **Hard human safety gates:** Pointer-only confirmation for sensitive actions (passwords, delete, send, pay, terminal commands), mid-action physical mouse takeover, sub-1 ms `Esc Esc` kill switch (`waypilot-core`), non-destructive Visual Guide mode (`@@`), `obuntu-mcp` (read-only system/LLM tools; 17 gated computer/CDP/macro tools with `--computer`), and `obuntu-ai-sandbox --offline`.
- **Local OpenWhisper voice:** Voice Computer Pilot (`Super+Alt+V` single turn / `Super+Ctrl+Alt+V` continuous) plus AT-SPI2 field-aware live streaming dictation (`Alt+Space`) that revises words in place as you speak, refuses password fields, and supports spoken edits like *"scratch that"* or *"delete last sentence"*.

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

Download a single-file ISO from [the download page](https://jordan-hall.github.io/obuntu/download/) or [GitHub Releases](https://github.com/Jordan-Hall/obuntu/releases), flash to USB or drop onto Ventoy, and boot with Secure Boot on:

| Platform | Image |
|---|---|
| Intel / AMD 64-bit | `obuntu-26.04.1-amd64.iso` |
| ARM 64-bit (Apple silicon VM & ARM hardware) | `obuntu-26.04.1-arm64.iso` |

### Convert an existing Ubuntu 26.04 machine

Adds Obuntu's GPG-signed APT repo and installs `obuntu-workstation` (`obuntu-core`, `obuntu-desktop`, `obuntu-security`, `obuntu-ai`, `quickshell`, `waypilot-core`) so `sudo apt upgrade` keeps Obuntu updated cleanly. Your files, browsers, snaps and Ubuntu identity stay intact — interactive picker by default, or pass `--defaults` for unattended setup:

```bash
curl -fsSL https://raw.githubusercontent.com/Jordan-Hall/obuntu/master/scripts/obuntu-customize.sh | sudo bash
```

---

## Repository layout

| Path | Contents |
|---|---|
| `overlay/` | Desktop, dock, cursors, AI Hub, computer control, `obuntu-*` tools, hardening and themes |
| `iso/` | Autoinstall and GRUB setup for the bootable images |
| `scripts/` | Build scripts for Quickshell `.deb`, signed APT repo, ISOs, native Try runners, site and overlay |
| `site/` | Project website and in-browser desktop preview (`site/try/`) powered by [unkernel](https://github.com/pithings/unkernel) |
| `tests/` | Package, scaffold and ISO verification |
| `docs/` | Architecture and feature reference |

---

## Disclaimer & Trademarks

Obuntu is an independent, unofficial community project. It is not affiliated with, sponsored by, or endorsed by Canonical Ltd, Ubuntu, Hyprland, Aqua Security (Trivy), or any other company, vendor, or project mentioned in this repository. All product names, logos, and trademarks belong to their respective owners.
