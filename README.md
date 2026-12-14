<picture>
  <source media="(prefers-color-scheme: dark)" srcset="site/obuntu-wordmark-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="site/obuntu-wordmark-light.svg">
  <img src="site/obuntu-wordmark-light.svg" alt="Obuntu" height="52">
</picture>

**Ubuntu, built for real work.**

Obuntu is a ready-to-run Ubuntu 26.04 LTS workstation, not a separate distro and not just a desktop theme. Genuine Canonical Ubuntu stays underneath so vulnerability scanners recognise standard Ubuntu out of the box. On top, you get Hyprland, a slim bottom dock, Quickshell bar, dark-themed GUI apps, on-device AI, and bootable Btrfs rollback.

<img src="site/img/obuntu-desktop.png" alt="Obuntu desktop running Hyprland, Quickshell top bar, bottom dock, Thunar file manager, Foot terminal and welcome notification" width="100%">

**[Try in your browser](https://jordan-hall.github.io/obuntu/try/?boot=1)** · **[Full-speed Try apps (Mac / Win / Linux)](#try-before-you-install)** · **[Direct ISO downloads](https://jordan-hall.github.io/obuntu/download/)** · [Website](https://jordan-hall.github.io/obuntu/) · [Security](https://jordan-hall.github.io/obuntu/security/)

---

## What Obuntu is (and isn't)

Most Linux work laptops force a bad choice:

| Usually you pick between… | Obuntu gives you both |
|---|---|
| A distro your security team can scan **or** a desktop you enjoy | Genuine Ubuntu 26.04 LTS underneath with Hyprland, a slim dock, and 16 coordinated themes on top |
| A locked-down LTS base **or** modern dev tools | Five-year LTS foundation, 4-hour security patches, and current Wayland tooling |
| Useful AI **or** keeping work data private | Dictation, diagnostics and an assistant running locally on your own hardware by default |

## Six reasons to run it

1. **Vulnerability scanners see standard Ubuntu.** Every base package comes from Canonical's official archive and `/etc/os-release` stays untouched. Automated scans match straight to Ubuntu Security Notices with no manual exceptions. The only extra package is `quickshell`, rebuilt daily against Ubuntu's Qt6 and GPG-signed.
2. **Security patches land in hours, not weeks.** Updates pull straight from `resolute-security` on a 4-hour timer, plus firmware through `fwupd`, with no delayed mirror in the middle.
3. **Undo a bad update from the boot menu.** The installer defaults to encrypted Btrfs (`@` + `@home`), and Snapper takes snapshots before and after every `apt` change. If an update breaks a display or driver, reboot into the earlier snapshot from GRUB. Works with UEFI Secure Boot and LUKS2.
4. **Universal AI Hub, model-agnostic computer control & voice pilot — local by default.** `obuntu-ai` (`Super+Ctrl+X`) connects 23 providers across local engines (Ollama, llama-server, vLLM, LM Studio), direct keyring-backed APIs (including OpenCode Zen), and subscription CLIs (Claude Code, Codex, Gemini CLI, Antigravity, Cursor, Kiro, Pi, OpenCode, GitHub Copilot) with task routing, MCP/skill sync and local usage stats. Built-in Wayland computer control (`obuntu-computer`, `Super+Alt+A`, `@`/`@@` Guide mode) pairs direct AT-SPI2 semantic actions, pure-Wayland virtual pointer control (smooth glides, hover, drag-and-drop, right/double/triple click and wheel scroll with zero `/dev/uinput` or daemons), loopback Browser CDP DOM and tab control on `127.0.0.1` (Brave/Chromium/Chrome, blocking `chrome-extension://` vaults; Firefox works via AT-SPI2 + OCR), reusable semantic macros with `{{param}}` templates (`obuntu-computer macro`), deterministic recipes (`obuntu-computer recipe`), constrained `element_id` grammar, local OCR, and a 5-case offline model benchmark (`obuntu-computer bench`) so even small local or text-only models work reliably — with 0 MB idle RAM, a live click-through HUD, pointer-only confirmation for sensitive actions, mid-action physical mouse takeover, `Esc Esc` kill switch, and hands-free OpenWhisper Voice Pilot (`Super+Alt+V`). Cloud APIs stay off and PII redaction stays on unless you opt in (`sudo obuntu-ai policy hybrid`), coding agents connect via `obuntu-mcp` (6 read-only tools, plus 17 human-consented desktop, browser CDP, recipe and macro tools with `--computer`), and `obuntu-ai-sandbox --offline` isolates untrusted tools from the network and `~/.ssh`.
5. **Fast desktop, zero GNOME/XFCE bloat.** Hyprland tiling and floating windows, a razor-thin bottom dock, one command menu (`Super+Space`), lean on-demand cursors, standalone Thunar with native `smb://`/`sftp://`/`davs://` and Tailscale peer browsing (`obuntu-connect`), a shared Foot terminal server, zstd ZRAM, and 16 themes. Legacy GNOME and XFCE desktop sessions are stripped and APT-pinned out so you keep your RAM and shrink your patch surface.
6. **Zero-telemetry privacy baseline.** `obuntu-privacy` strips and APT-pins out OS crash/usage reporters (`apport`, `whoopsie`, `ubuntu-report`, `popularity-contest`, `kerneloops`), disables `motd-news` and NetworkManager connectivity probes, applies managed privacy policies to Brave, Firefox, Chromium, Chrome, Edge and Vivaldi (keeping Safe Browsing on), and sets 17 CLI/SDK opt-outs — with an explicit warning gate to re-enable anything.
7. **Trivy + live Canonical USN & CISA KEV scanning with safe auto-patching.** `obuntu-trivy` combines open-source Trivy with live Ubuntu Security Notices (`ubuntu.com/security/notices.json`) and CISA Known Exploited Vulnerabilities (KEV) feeds with 0 MB idle RAM, opens a local HTML dashboard with KEV/USN badges, and can auto-patch fixable Critical and High packages via Ubuntu APT after taking a Btrfs pre-snapshot. Modes: `on-demand` (default), `boot`, `daily`, `watch` (30-min USN/KEV poll + APT hook), or `always` (plus `*-autopatch`).
8. **Built-in hardening check.** `obuntu-diag` checks OS identity, pending patches, privacy baseline, firewall, AppArmor, Secure Boot and disk encryption in one command so you can spot drift quickly.

## Who it's for

- **Developers on work laptops** who want a modern Wayland workstation on an OS IT already supports and scans.
- **Small teams and consultants** who want hardened Ubuntu laptops out of the box without hiring a dedicated sysadmin.
- **Linux users tired of rolling breakage** who want Hyprland and modern tooling on a stable LTS base with instant rollback.

## Locked down out of the box

Every control uses standard Ubuntu components you can check with normal commands:

- UEFI Secure Boot with Canonical's signed shim, kernel and GRUB2
- LUKS2 full-disk encryption set up in the installer
- `ufw` deny-incoming, AppArmor enforcing, `auditd` and `fail2ban`
- 5-minute screen lock, no passwordless sudo, no autologin
- A signed catalogue of approved software (`obuntu-pkg`) with pinned 40-char GPG primary key fingerprints over TLS 1.2+
- RAM-only clipboard with one-key wipe and local secret/UK-PII redaction (`Super+Ctrl+Shift+V`)
- AES-256 encrypted workstation backup & restore (`obuntu-sync`, excludes `~/.ssh`)

See the full security baseline on the [Security page](https://jordan-hall.github.io/obuntu/security/).

## Everyday keys

| Action | Keys |
|---|---|
| Command menu (apps, settings, themes, install, Tailscale, security, `=calc`, `/files`, `?ai`, `@do`, `@@guide`, `!cmd`) | `Super+Space` |
| Quick actions | `Super+Ctrl+Alt+Space` |
| Terminal (shared Foot server) | `Super+Return` |
| Universal AI Hub (local engines, APIs, CLIs, routing, usage) | `Super+Ctrl+X` |
| AI bar / AI scratchpad | `Super+A` / `Super+X` |
| Model-agnostic AI computer control / Visual Co-Pilot Guide (`@@`) | `Super+Alt+A` / `Super+Shift+Alt+A` |
| Local OpenWhisper Voice Computer Pilot (single turn / continuous loop) | `Super+Alt+V` / `Super+Ctrl+Alt+V` |
| Emergency AI computer-control kill switch | `Esc Esc` / `Super+Shift+Escape` |
| Instant git repo switcher (branch, dirty state, named tmux workspace) | `Super+P` |
| Remote phone dev mode (AC lid-closed keep-awake + Tailscale, screen lock stays on) | `Super+Ctrl+Alt+R` |
| Local clipboard secret & UK-PII redaction | `Super+Ctrl+Shift+V` |
| Keep-Awake app picker / drop zone (stays awake on AC, screen still locks) | `Super+Ctrl+Alt+A` / `Super+Shift+K` |
| Live streaming voice dictation (AT-SPI2 field-aware OpenWhisper, skips password fields, spoken edits) | `Alt+Space` |
| Every shortcut, read live from your config | `Super+K` |
| New app, service, plugin or theme (optionally handed to your AI agent) | `Super+Alt+N` |

## Build things on it

`obuntu-scaffold` creates new projects offline with tests, `AGENTS.md` (linked as `CLAUDE.md`) and a `Makefile`. Add `--ai "what to build"` to open your coding agent with the matching Obuntu skill loaded.

```bash
obuntu-scaffold app notes --stack qml                 # Qt6/QML, python, rust or webapp
obuntu-scaffold service api --stack go --db postgres  # fastapi, go, node, rust, laravel, rails or dotnet
obuntu-scaffold plugin cpu-temp                       # Quickshell bar widget
obuntu-scaffold theme midnight --from nord            # live theme across Hyprland, Quickshell, Foot, GTK & Neovim
tdl                                                   # tmux workspace: editor | AI agent | shell
fip devbox 5432 8080                                  # forward remote ports to 127.0.0.1 over SSH
```

Services bind to `127.0.0.1`, run unprivileged with capabilities dropped, and use rootless Podman for databases.

## Get started

### Try before you install

- **Instant zero-download preview:** [Boot the full desktop in your browser](https://jordan-hall.github.io/obuntu/try/?boot=1) (WebAssembly Linux kernel, runs locally in your tab).
- **Full-speed native Try Obuntu runners (10–20× faster):** hardware-accelerated VM launchers with real `Super` key capture, audio and shared folders. Each runner downloads and SHA-256 verifies the official Obuntu ISO onto a thin 32 GB sparse disk automatically ([SHA256SUMS-try-apps](https://github.com/Jordan-Hall/obuntu/releases/latest/download/SHA256SUMS-try-apps)):

| Platform | Runner | Details |
|---|---|---|
| **macOS (Apple Silicon M1–M5, macOS 14+)** | [Try-Obuntu-macOS-arm64.dmg](https://github.com/Jordan-Hall/obuntu/releases/latest/download/Try-Obuntu-macOS-arm64.dmg) (`109 KB`) | Native Swift + Apple `Virtualization.framework` (no Homebrew, UTM or QEMU needed). Retina VirtIO GPU, audio, SPICE clipboard, `~/ObuntuShared` and full `Super`/Command capture. First launch: right-click → Open (or `xattr -cr "/Applications/Try Obuntu.app"`). |
| **Windows 10/11 (x64)** | [Try-Obuntu-Windows-x64.exe](https://github.com/Jordan-Hall/obuntu/releases/latest/download/Try-Obuntu-Windows-x64.exe) (`20 KB`) or `irm https://raw.githubusercontent.com/Jordan-Hall/obuntu/master/scripts/try-obuntu.ps1 \| iex` | Built-in .NET 4.8 dark WinForms app (zero runtime downloads). Auto-installs QEMU via `winget` if absent and boots with WHPX hardware virtualisation and UEFI. |
| **Linux (x64 / ARM64)** | `curl -fsSL https://raw.githubusercontent.com/Jordan-Hall/obuntu/master/scripts/try-obuntu.sh \| bash` (`4 KB`) | Native KVM + QEMU hardware VM with VirGL 3D GPU (`virtio-vga-gl`), OVMF UEFI, PipeWire audio and SHA-256 verification. |

### Fresh install (direct ISO download)

Download a single-file ISO from [the download page](https://jordan-hall.github.io/obuntu/download/) or [GitHub Releases](https://github.com/Jordan-Hall/obuntu/releases), flash it to USB or drop it onto Ventoy, and boot with Secure Boot enabled. The installer sets up Wi-Fi, LUKS2 encryption, and Btrfs snapshots from day one.

| Platform | Image |
|---|---|
| Intel / AMD 64-bit | `obuntu-26.04.1-amd64.iso` |
| ARM 64-bit (Apple silicon VM & ARM hardware) | `obuntu-26.04.1-arm64.iso` |

Drivers, including NVIDIA and hybrid-GPU laptops, come straight from Ubuntu's `ubuntu-drivers`.

### Convert an existing Ubuntu 26.04 machine

Already on stock Ubuntu 26.04 LTS? Run the interactive customiser. Obuntu's workstation defaults are pre-selected and you can toggle individual pieces. Your files, `snapd`, CUPS, browsers and official Ubuntu identity stay intact:

```bash
curl -fsSL https://raw.githubusercontent.com/Jordan-Hall/obuntu/master/scripts/obuntu-customize.sh | sudo bash
```

For unattended full setup with Obuntu's defaults:

```bash
curl -fsSL https://raw.githubusercontent.com/Jordan-Hall/obuntu/master/scripts/obuntu-customize.sh | sudo bash -s -- --defaults
```

## FAQ

**Is Obuntu a separate Linux distribution?**
No. It is genuine Ubuntu 26.04 LTS plus Obuntu's workstation scripts, desktop and hardening under `/usr/local/bin`, `/usr/share/obuntu` and `/etc/obuntu`. Support contracts, vulnerability scanner signatures and Ubuntu docs all still apply.

**Can I still use snaps, AppImages, printers and normal GUI apps?**
Yes. `snapd`, Flatpak, CUPS, ModemManager, Brave, standalone Thunar and your normal Linux apps stay. AppImages work out of the box with `libfuse2t64` and `obuntu-appimage`: drop any `.AppImage` into `~/Applications`, double-click it, or right-click in Thunar to integrate it with its real extracted SVG/PNG icon (zero idle RAM via `systemd --user` path watcher, plus Electron/Wayland fixes and optional offline sandboxing). Only legacy GNOME and XFCE desktop sessions are stripped and APT-pinned out.

**Where did the desktop workflow come from?**
It is built from scratch around keyboard-first Hyprland tiling, Quickshell, a 5-year Ubuntu LTS base, zero-telemetry privacy defaults, Btrfs rollback, and local AI tooling needed on real work machines. See [docs/ARCHITECTURE-AND-FEATURES.md](docs/ARCHITECTURE-AND-FEATURES.md).

## Repository layout

| Path | Contents |
|---|---|
| `overlay/` | Desktop, dock, cursor themes, `obuntu-*` tools, hardening and themes |
| `iso/` | Autoinstall and GRUB setup for the bootable images |
| `scripts/` | Build the Quickshell `.deb`, signed APT repo, ISO, site and overlay installer |
| `site/` | Project website and in-browser full desktop demo (`site/try/`) powered by [unkernel](https://github.com/pithings/unkernel) |
| `tests/` | Package and ISO verification |
| `docs/` | Compliance guide and feature matrix |

Build everything locally with `make all`.

---

## Disclaimer & Trademarks

Obuntu is an independent, unofficial community project. It is not affiliated with, sponsored by, or endorsed by Canonical Ltd, Ubuntu, Hyprland, Aqua Security (Trivy), or any other company, vendor, or project mentioned in this repository. All product names, logos, and trademarks belong to their respective owners.
