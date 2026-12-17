<picture>
  <source media="(prefers-color-scheme: dark)" srcset="site/obuntu-wordmark-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="site/obuntu-wordmark-light.svg">
  <img src="site/obuntu-wordmark-light.svg" alt="Obuntu" height="64">
</picture>

**Built for you. Ready for work.**

Obuntu isn't a fork and it isn't a stripped-back shell. You get genuine Ubuntu 26.04 LTS underneath so work vulnerability scanners see standard Ubuntu, with Hyprland, zero telemetry, full-disk encryption, dev tools and optional local AI on top.

> **Honest status:** the desktop shell, top bar panels, launcher, dock, updates, Whisper voice and Claude AI were tested end to end on real hardware on 2026-12-15. Everything else is **Experimental** until it has been, and a few things described in earlier docs are **not available** in this release. See [Feature status](#feature-status).

<img src="site/img/obuntu-desktop.png" alt="Obuntu desktop running Hyprland, Quickshell top bar, 36px obsidian dock, dark Thunar, Foot terminal and welcome notification" width="100%">

**[Try Obuntu native (Mac · Win · Linux)](#try-obuntu-before-you-install)** · **[Boot Obuntu in your browser](https://obuntu.dev/try/?boot=1)** · **[Download Obuntu](https://obuntu.dev/download/)** · [Make a share card](https://obuntu.dev/share/) · [Website](https://obuntu.dev/) · [Security](https://obuntu.dev/security/)

---

## Try Obuntu before you install

| How | Runner | What you get |
|---|---|---|
| **macOS (Apple Silicon M1-M5, macOS 14+)** | `brew install --cask obuntu-os/obuntu/try-obuntu` or [Try-Obuntu-macOS-arm64.dmg](https://github.com/obuntu-os/obuntu/releases/latest/download/Try-Obuntu-macOS-arm64.dmg) (`109 KB`) | Native Swift app on Apple's `Virtualization.framework`. No UTM or QEMU needed. Homebrew strips quarantine so there is no Gatekeeper popup. Retina VirtIO GPU, audio and real `Super`/Command keys. The host also offers a shared clipboard and a `~/ObuntuShared` folder, but the guest does not set them up yet (untested). |
| **Windows 10/11 (x64)** | [Try-Obuntu-Windows-x64.exe](https://github.com/obuntu-os/obuntu/releases/latest/download/Try-Obuntu-Windows-x64.exe) (`20 KB`), [Try-Obuntu-Windows-x64.msix](https://github.com/obuntu-os/obuntu/releases/latest/download/Try-Obuntu-Windows-x64.msix) (`20 KB`), or `irm https://raw.githubusercontent.com/obuntu-os/obuntu/master/scripts/try-obuntu.ps1 \| iex` | Uses Windows' built-in .NET 4.8 (no runtime downloads). Pick **Boot Desktop VM** (WHPX + UEFI + auto QEMU via `winget`) or **Install Obuntu in WSL2** (`-WSL` installs Canonical Ubuntu 26.04.1 LTS with Obuntu's CLI, AI, LLM, MCP and zero-telemetry stack). |
| **Linux (x64 / ARM64)** | `curl -fsSL https://raw.githubusercontent.com/obuntu-os/obuntu/master/scripts/try-obuntu.sh \| bash` (`4 KB`) | Native KVM + QEMU hardware VM with VirGL 3D GPU (`virtio-vga-gl`), OVMF UEFI, PipeWire audio and SHA-256 verification. |
| **Browser preview (no install)** | [Boot in this tab](https://obuntu.dev/try/?boot=1) | WebAssembly Linux kernel booting real Ubuntu 26.04.1 with Hyprland, dock, Thunar and Foot locally over WebGL. Streams the demo image on first boot (size varies). |

Checksums and signing: [SHA256SUMS-try-apps](https://github.com/obuntu-os/obuntu/releases/latest/download/SHA256SUMS-try-apps) · [Code Signing Policy](docs/CODE-SIGNING-POLICY.md) · [MIT Licence](LICENSE). Each desktop runner downloads the official Obuntu ISO, checks it against `SHA256SUMS` and refuses to boot an ISO that can't be verified, then installs onto a thin 32 GB sparse disk. (The Homebrew cask itself tracks the rolling release and is not checksum-pinned.)

---

## What you actually get

### 1. Fast Wayland desktop (no GNOME or XFCE bloat)
- **Hyprland + Quickshell top bar + dock:** Legacy GNOME and XFCE desktop sessions are stripped and APT-pinned out. The top bar has drop-down panels for sound, Wi-Fi, Bluetooth, battery, performance, security, session and calendar; the dock shows pinned and running apps; the launcher (`Super+Space`) searches apps, settings, actions and files and does sums. Optional window title bars.
- **25 live themes & 10 custom wallpapers:** `obuntu-theme-set` switches Hyprland borders, Quickshell, dock, GTK3/4, Foot, Ghostty, Neovim, tmux, Mako and wallpaper together (defaults to `Obuntu Obsidian`).
- **Thunar + Tailscale + drop-in AppImages:** Standalone Thunar with `smb://`, `sftp://`, `davs://`, zip extraction and Tailscale peer browsing (`obuntu-connect`). Drop any `.AppImage` into `~/Applications` and `obuntu-appimage` pulls the real SVG/PNG icon and adds it to your launcher with 0 MB idle RAM. Electron AppImages blocked by Ubuntu's AppArmor rule are launched with Chromium's sandbox off.
- **Daily Ubuntu apps:** Ghostty and official Ubuntu hardware/NVIDIA drivers come with every install. Everything else you pick while installing: Bare (the default: desktop, Files and Ghostty) or Standard (adds a video player, image viewer, PDF viewer and archive manager), your default browser (Zen unless you choose Ladybird, Firefox, Chromium, Brave, Google Chrome or none) and optional add-ons. Brave is added for web apps only if you choose it. Change any of it later from Setup › Defaults › Apps & Browser. Converting an existing Ubuntu install keeps `snapd`, Flatpak, CUPS and ModemManager. ISO installs include `snapd` only; add the others with `apt`.

### 2. Real Ubuntu underneath, zero telemetry & on-demand CVE checks
- **Untouched Ubuntu 26.04 LTS + 7 packages from Obuntu's GPG-signed APT repository:** No modified Ubuntu base packages and an untouched `/etc/os-release` (supported to 2031), so vulnerability scanners match it as standard Ubuntu. Optionally (Experimental), Obuntu-signed security backports cover a few universe packages whose Ubuntu fixes ship only in Ubuntu Pro (for example libass, FFmpeg): we rebuild Ubuntu's own package with Debian's or upstream's fix, in a separate pinned APT suite, and Ubuntu's own update always replaces it. A timer runs `unattended-upgrade` every 4 hours and installs Ubuntu security, updates and ESM upgrades plus Obuntu-repo upgrades; it also updates Zen. `obuntu-update` checks for firmware updates (`fwupd`); install them from Update › Firmware. You can also install updates from the Security panel in the top bar. Obuntu itself upgrades via standard `sudo apt update && sudo apt upgrade` through 7 multi-arch packages from Obuntu's GPG-signed APT repository: `obuntu-core`, `obuntu-desktop`, `obuntu-security`, `obuntu-ai`, `obuntu-workstation` (meta-package, while WSL2 installs `obuntu-core obuntu-security obuntu-ai`), `quickshell` and `waypilot-core`.
- **Zero-telemetry baseline (`obuntu-privacy`):** Strips and APT-pins out `apport`, `whoopsie`, `ubuntu-report`, `popularity-contest` and `kerneloops`, turns off connectivity probes, applies managed privacy policies to 7 browsers (Zen, Brave, Firefox, Chromium, Chrome, Edge, Vivaldi; keeping Safe Browsing on), and sets 17 CLI/SDK opt-outs.
- **Trivy + live Canonical USN & CISA KEV (`obuntu-trivy`):** Cross-checks installed packages against Trivy, live Ubuntu Security Notices and CISA KEV (on demand by default, so 0 MB idle RAM). Reports unique CVEs as fixable vs total and flags fixable Critical/High or known-exploited CVEs whose fix has been available for 14 days or more. Opens a local HTML dashboard and can autopatch fixable Critical/High CVEs (it takes a snapshot first only if the root filesystem is Btrfs with Snapper set up, which the Obuntu installer does not create). Modes: `on-demand`, `boot`, `daily`, `watch`, `always`.
- **Locked-down defaults:** Canonical-signed UEFI Secure Boot, LUKS2 encryption on LVM + ext4 (recommended in the installer; one password unlocks both the disk and your account; optional TPM 2.0 unlock), `ufw`, AppArmor (plus profiles for media/OCR decoders — mpv, FFmpeg, Tesseract, thumbnailers — in complain mode until you choose `obuntu-security confine enforce`), `auditd`, `fail2ban` (its SSH jail turns on only if you install an SSH server), and `obuntu-diag`. Third-party repositories (Brave, Tailscale, Trivy, 1Password, VS Code, Chrome) use pinned GPG fingerprints; Obuntu's own key is fetched over HTTPS without a pin. Clipboard history stays in RAM (unless you opt in to keeping it), and `Super+Ctrl+Shift+V` redacts keys, tokens, emails, IP addresses and UK National Insurance numbers locally.

### 3. Daily dev tools
- **Whole-OS GRUB rollback: not available in this release.** Ubuntu 26.04's installer has no guided Btrfs layout, so Obuntu installs on LUKS2 + LVM + ext4, where Snapper snapshots and GRUB rollback are not possible.
- **Built-in dev tools:** `obuntu-project` (`Super+P` git repo + named tmux switcher), `obuntu-remote` (`Super+Ctrl+Alt+R` lid-closed Tailscale dev mode with screen lock active), `obuntu-sync` (AES-256 encrypted config/manifest backup that never touches `~/.ssh`), `obuntu-scaffold` (offline project generator with `AGENTS.md` and rootless Podman), `tdl` and `fip`.

### 4. Optional local AI, voice & computer control (local by default)
- **Universal AI Hub (`Super+Ctrl+X`, `obuntu-ai`):** 23 providers across local engines (Ollama, llama-server, vLLM, LM Studio), keyring-backed APIs (including OpenCode Zen) and subscription CLIs (Claude Code, Codex, Gemini CLI, Antigravity, Cursor, Kiro, Pi, OpenCode, GitHub Copilot) with task routing, automatic MCP/skill sync and local usage stats. `obuntu-ai` routes to local models only, and redacts keys, tokens, emails, IP addresses and `password=` values, until you run `sudo obuntu-ai policy hybrid`. This policy covers `obuntu-ai` only: agent CLIs you install (such as `claude` or `codex`) are not restricted by it. API keys go in the system keyring, or a private (0600) file if no keyring is available. Tested so far: the Claude subscription (`claude` CLI) connection; other providers, agent installs and offline local models are experimental.
- **LLM hardware profiler & 4-tier GGUF splitter (`obuntu-llm` / `obuntu-ai llm`):** Profiles CPU/GPU/NVMe with native C/C++ microbenchmarks, plans 4-tier VRAM → RAM → NVMe → LAN/Tailscale RPC GGUF splits, builds optimised engines (`llama-cpp`, `xolotl`, `rustingstrata`), and exposes read-only `obuntu_llm_probe` / `obuntu_llm_plan` MCP tools + `obuntu-llm-tune` agent skill.
- **Wayland computer control (`obuntu-computer`, `Super+Alt+A`, experimental):** Backed by `waypilot-core` (Rust with no `unsafe`, 0 MB idle RAM) for pipelined AT-SPI2 actions, pure-Wayland virtual mouse control (glides, hover, drag-and-drop, right/double/triple click and scroll with zero `/dev/uinput` or daemons), fast dHash/blackout, loopback Browser CDP on `127.0.0.1` (Brave/Chromium/Chrome, blocking `chrome-extension://` vaults), reusable `{{param}}` macros (`obuntu-computer macro`), a native `GUI Models` tab for 16 open-source models (`obuntu-computer models --pick`), and a 5-case offline benchmark (`obuntu-computer bench`).
- **Human safety gates:** Confirmation for sensitive actions (passwords, delete, send, pay, typing commands or pressing Return/Enter in a terminal; pointer-only on the Obuntu card, while the fuzzel and terminal fallbacks also accept the keyboard), mid-action physical mouse takeover, `Esc Esc` kill switch (`waypilot-core`), Visual Guide mode (`@@`), `obuntu-mcp` (read-only system/LLM tools plus 17 gated computer/CDP/macro tools with `--computer`), and `obuntu-ai-sandbox --offline` (hides your home folder except the project folder you start it in, and refuses to run from your home folder or system folders).
- **Local Whisper voice:** Speech-to-text runs on your machine with faster-whisper (NVIDIA GPU when present, CPU fallback; tested). The speech engine is downloaded from PyPI the first time you install it, so that step needs internet. Experimental: Voice Computer Pilot (`Super+Alt+V` single turn / `Super+Ctrl+Alt+V` continuous) plus `Alt+Space` dictation. Dictation runs as a background service with a recording pill, types each phrase when you pause, refuses password fields (falls back to the clipboard if the field isn't editable), and handles spoken edits like *"scratch that"* within the current phrase.

---

## Feature status

Generated from [`docs/feature-status.json`](docs/feature-status.json) by `make feature-status`. The website shows the same list at [obuntu.dev/status](https://obuntu.dev/status/).

<!-- feature-status:start -->
<!-- Generated by scripts/gen-feature-status.py from docs/feature-status.json. Edit the JSON, not this block. -->

Obuntu 26.04.1, status as of 2026-12-16: **49 tested**, **178 experimental**, **4 not available yet**.

- **Tested**: checked end to end on real hardware or in the Obuntu test VM (date and machine below).
- **Experimental**: shipped, but not yet tested end to end. Expect rough edges and please report problems.
- **Not available yet**: described in earlier docs but not delivered in this release.

Test machine: Dell Precision 7680 (Intel Raptor Lake, NVIDIA RTX 2000 Ada, Realtek ALC289 audio, LUKS2 + LVM + ext4).
Test machine: Obuntu test VM (QEMU/KVM, 4 virtual CPUs, software graphics, Obuntu installed from the release ISO, demo data only; tools/vm).

| Area | Feature | Status | Notes |
|---|---|---|---|
| Desktop | Desktop shell (top bar + dock) | Tested | 2026-12-15 on Dell Precision 7680: Shell starts reliably after login and restarts automatically if it crashes. |
| Desktop | Top bar drop-down panels | Tested | 2026-12-15 on Dell Precision 7680: Every panel opens and its controls work, including lock, suspend, log out, restart and shut down. |
| Desktop | Popups that close properly and never block a password prompt | Tested | 2026-12-16 on Obuntu test VM: In the test VM, open panels closed on an outside click, Esc, another bar icon (one click switches), a workspace change and a newly opened app window; a password prompt opened over a panel and over a running install came up on top with the keyboard. |
| Desktop | Top-bar progress chip | Tested | 2026-12-16 on Obuntu test VM: In the test VM, a running task showed in the top bar with its percentage, never took the keyboard, let a password prompt come first, opened its details on a click and kept running when hidden; queued and failed tasks are checked by the shell tests. |
| Desktop | Dock size, auto-hide and pinning | Tested | 2026-12-16 on Obuntu test VM: In the test VM, Small/Medium/Large resized the dock, auto-hide hid it and the bottom edge brought it back (also after shell restarts), and apps were unpinned from the dock's right-click menu and pinned with Ctrl+P in search. |
| Desktop | Dock window previews and window picker | Experimental | Not tested end to end yet. |
| Desktop | Spacedock workspace dock (optional) | Experimental | Not tested end to end yet. |
| Desktop | Right-click desktop menu | Tested | 2026-12-16 on Obuntu test VM: In the test VM, right-clicking the desktop opened the menu; its items worked by mouse and by arrow keys + Enter, and it closed on Esc or a click elsewhere. |
| Desktop | Display & scaling settings | Experimental | Not tested end to end yet. |
| Desktop | Dark / light mode and theme picker | Tested | 2026-12-16 on Obuntu test VM: In the test VM, Dark to Light to Dark came back to the same dark theme (and Light to Dark to Light to the same light one), from the panel, desktop menu and command line. |
| Desktop | Native forms instead of terminal prompts | Experimental | Not tested end to end yet. |
| Desktop | Launcher (Super+Space) | Tested | 2026-12-15 on Dell Precision 7680: App, settings and action search, calculator and file search all return results and launch. |
| Desktop | Options menu (right-click) on every row | Experimental | Not tested end to end yet. |
| Desktop | All apps (icon grid) | Experimental | Not tested end to end yet. |
| Desktop | Dock | Tested | 2026-12-15 on Dell Precision 7680: Pinned and running apps show the right icons; right-click menu, minimise and restore work. |
| Desktop | Window title bars | Tested | 2026-12-15 on Dell Precision 7680: Title bars toggle from the settings panel; drag to move and all three buttons work. |
| Desktop | Screen sharing in the browser | Tested | 2026-12-15 on Dell Precision 7680: Whole-screen sharing works from the browser via the Hyprland portal. |
| Desktop | Screen-share picker | Experimental | Not tested end to end yet. |
| Desktop | 25 themes + 10 wallpapers | Tested | 2026-12-16 on Obuntu test VM: In the test VM, picking a theme card recoloured the shell, window borders and wallpaper and rewrote the GTK, Foot, Ghostty, Mako, tmux, btop and lock-screen colours. |
| Desktop | Graphical login screen | Experimental | Not tested end to end yet. |
| Desktop | Night light | Experimental | Not tested end to end yet. |
| Desktop | Live shortcut cheat sheet (Super+K) | Tested | 2026-12-16 on Obuntu test VM: In the test VM, Super+K opened the searchable shortcut list read from the live Hyprland config, and Esc closed it. |
| Desktop | Screenshots, recording, OCR and QR | Experimental | Not tested end to end yet. |
| Desktop | Laptop and hybrid-GPU tuning | Experimental | Not tested end to end yet. |
| Desktop | Pop-out, centred 4:3 and close-all windows | Tested | 2026-12-16 on Obuntu test VM: In the test VM, Super+Shift+O floated and pinned a window on every workspace and back, Super+Alt+Backspace centred a lone window at 4:3 and back, and Close all asked first. |
| Desktop | Layout cycle and floating workspaces | Tested | 2026-12-16 on Obuntu test VM: In the test VM, Super+L switched Dwindle and Master; Super+Shift+Space floated every window in place (new ones too) and tiled them again. |
| Desktop | Touchpad / touchscreen on and off | Experimental | Not tested end to end yet. |
| Desktop | Click to focus or focus follows mouse | Tested | 2026-12-16 on Obuntu test VM: In the test VM, moving the pointer over another window left the keyboard where it was until a click; Follow the mouse moved it with the pointer; the choice applied from the settings form and the menu, survived a config reload, and an existing install's old default moved to click to focus. |
| Desktop | Top bar settings | Tested | 2026-12-16 on Obuntu test VM: In the test VM, right-clicking the bar opened its settings; 12-hour clock, seconds, short date and auto-hide applied live and were saved. |
| Desktop | Notification history & controls | Tested | 2026-12-16 on Obuntu test VM: In the test VM, the bell listed recent notifications; close newest, close all, bring back last and Clear worked, and Do not disturb kept new pop-ups off screen while still listing them. |
| Desktop | Idle screensaver | Experimental | Not tested end to end yet. |
| Desktop | Keyboard backlight, external monitor brightness, fine steps | Experimental | Not tested end to end yet. |
| Desktop | Input methods (CJK and more) | Experimental | Not tested end to end yet. |
| Desktop | Restart / reset helpers | Experimental | Not tested end to end yet. |
| Desktop | Wallpaper picker | Tested | 2026-12-16 on Obuntu test VM: In the test VM, clicking a thumbnail changed the background and Theme's put the theme's own back. |
| Desktop | Font picker | Experimental | Not tested end to end yet. |
| Desktop | Icon theme picker | Experimental | Not tested end to end yet. |
| Desktop | Window corners | Experimental | Not tested end to end yet. |
| Desktop | Install themes from Git | Experimental | Not tested end to end yet. |
| Desktop | Theme colours for VS Code and Qt apps (opt-in) | Experimental | Not tested end to end yet. |
| Desktop | Show desktop | Tested | 2026-12-16 on Obuntu test VM: In the test VM, Super+D showed an empty desktop and pressing it again brought every window back in exactly the same layout. |
| Desktop | Dock shows every open window | Tested | 2026-12-16 on Obuntu test VM: In the test VM, three terminal windows showed as three dots under the terminal icon. |
| Desktop | Menu items that appear when ready | Tested | 2026-12-16 on Obuntu test VM: In the test VM, Hibernate and the touchpad/touchscreen rows stayed hidden where they can't work, and opening the menu sent no notifications. |
| Desktop | Menu grouped by job | Tested | 2026-12-16 on Obuntu test VM: In the test VM, Super+Space showed the nine groups, toggles showed their real state, and search found actions and apps (also by plural words). |
| Desktop | Ghostty as the terminal | Experimental | Not tested end to end yet. |
| Desktop | Consistent scaling for X11 apps | Experimental | Not tested end to end yet. |
| Desktop | Hardware screen recording | Experimental | Not tested end to end yet. |
| Desktop | Close button quits the app | Experimental | Not tested end to end yet. |
| Desktop | Auto-hide top bar | Tested | 2026-12-16 on Obuntu test VM: In the test VM, auto-hide shrank the bar to a 2 px strip with no reserved space, and touching the top edge brought it back. |
| Desktop | Apps grouped by program in Performance | Experimental | Not tested end to end yet. |
| Desktop | Keyboard & screen-reader access | Experimental | Not tested end to end yet. |
| Desktop | Auto-hide dock and top bar | Tested | 2026-12-16 on Obuntu test VM: In the test VM, the dock and top bar auto-hide switches worked from the menu, the bar settings and the command line, and each edge brought its bar back. |
| Desktop | Frozen, smart screenshot selection | Tested | 2026-12-17 on Dell Precision 7680: Physical Print Screen key confirmed working on the Dell Precision 7680 (2026-12-17); in the test VM, PrtSc froze the screen, dragging saved that area, a single click saved the window under the pointer, Esc cancelled with a notice, and Ctrl+Shift+PrtSc opened the Capture menu. |
| Desktop | Install on first use | Experimental | Not tested end to end yet. |
| Desktop | Touchpad gestures | Experimental | Not tested end to end yet. |
| Desktop | Screen zoom | Experimental | Not tested end to end yet. |
| Desktop | Universal copy/paste | Experimental | Not tested end to end yet. |
| Desktop | Window groups (tabs) | Experimental | Not tested end to end yet. |
| Desktop | Lock before sleep | Experimental | Not tested end to end yet. |
| Desktop | Password prompts float | Experimental | Not tested end to end yet. |
| Desktop | Dock follows your default browser | Experimental | Not tested end to end yet. |
| Desktop | Volume and brightness bar | Experimental | Not tested end to end yet. |
| Desktop | Keyboard backlight control | Experimental | Not tested end to end yet. |
| Desktop | Brightness on panels that ignore the default signal | Tested | 2026-12-16 on Dell Precision 7680: On the Dell Precision 7680 (OLED/DPCD panel) the brightness keys change the screen in 5% steps, set through logind so no extra group is needed; owner confirmed. |
| Desktop | Pop-ups close when you click away | Tested | 2026-12-16 on Obuntu test VM: In the test VM, bar panels, the dock and desktop menus, the AI Hub and an empty form closed on a click elsewhere; a form with typed text stayed open; the Pilot panel only hid. (The AI Hub was a pop-up then; it is a normal window now.) |
| Desktop | Keyboard shortcuts panel (Super+K) | Experimental | Not tested end to end yet. |
| Apps | Zen browser | Experimental | Not tested end to end yet. |
| Apps | Web apps (Teams and others) | Tested | 2026-12-15 on Dell Precision 7680: Teams and other web apps open with their icons and are matched to their windows in the dock. |
| Apps | Thunar with network shares | Experimental | Not tested end to end yet. |
| Apps | Drop-in AppImages | Experimental | Not tested end to end yet. |
| Apps | Install downloaded .deb files | Experimental | Not tested end to end yet. |
| Apps | Snaps, Flatpak and printing | Experimental | Not tested end to end yet. |
| Apps | Screen recording with microphone or webcam | Experimental | Not tested end to end yet. |
| Apps | Keep my microphone level steady | Experimental | Not tested end to end yet. |
| Apps | Default apps | Experimental | Not tested end to end yet. |
| Apps | Terminal apps in the launcher | Experimental | Not tested end to end yet. |
| Apps | More apps to install | Experimental | Not tested end to end yet. |
| Apps | Remove preinstalled apps | Experimental | Not tested end to end yet. |
| Apps | Set up your Obuntu (apps & browser) | Experimental | Not tested end to end yet. |
| Apps | Pick your default browser | Experimental | Not tested end to end yet. |
| Apps | Hardware video in browsers | Experimental | Not tested end to end yet. |
| Apps | Ladybird as a browser choice | Experimental | Not tested end to end yet. |
| Apps | Windows apps interim runner | Experimental | Not tested end to end yet. |
| AI | AI assistant with a Claude subscription | Tested | 2026-12-15 on Dell Precision 7680: Sign-in works and the AI Hub connection test passes. |
| AI | AI Hub with 23 providers | Experimental | Not tested end to end yet. |
| AI | Obuntu AI window (optional native app) | Experimental | Not tested end to end yet. |
| AI | Other agent installs | Experimental | Not tested end to end yet. |
| AI | Offline local models | Experimental | Not tested end to end yet. |
| AI | AI Computer Pilot | Experimental | Not tested end to end yet. |
| AI | MCP tools and offline AI sandbox | Experimental | Not tested end to end yet. |
| AI | One-click AI CLI setup | Experimental | Not tested end to end yet. |
| AI | AI Hub model picker | Experimental | Not tested end to end yet. |
| AI | AI Hub model search | Experimental | Not tested end to end yet. |
| AI | Google Antigravity provider | Experimental | Not tested end to end yet. |
| AI | AI Hub Voice tab | Experimental | Not tested end to end yet. |
| AI | AI usage and limits | Experimental | Not tested end to end yet. |
| AI | Antigravity quota in AI usage | Experimental | Not tested end to end yet. |
| AI | More than one AI subscription per provider | Experimental | Not tested end to end yet. |
| AI | AI threads (several coding AIs at once) | Experimental | Not tested end to end yet. |
| AI | AI threads that start sub-threads | Experimental | Not tested end to end yet. |
| AI | Import sessions from other AI tools | Experimental | Not tested end to end yet. |
| AI | Ask AI about a problem | Experimental | Not tested end to end yet. |
| AI | Grok and OpenAI in AI threads | Experimental | Not tested end to end yet. |
| AI | AI Hub as a normal window | Experimental | Not tested end to end yet. |
| AI | Quota-aware model routing | Experimental | Not tested end to end yet. |
| AI | Local AI coding agent (form) | Experimental | Not tested end to end yet. |
| AI | AI sandbox (form) | Experimental | Not tested end to end yet. |
| AI | Pilot: native computer-use for every provider | Experimental | Not tested end to end yet. |
| AI | Pilot panel | Experimental | Not tested end to end yet. |
| AI | Pilot background tasks | Experimental | Not tested end to end yet. |
| AI | One owner at a time for computer control | Experimental | Not tested end to end yet. |
| AI | Pilot uses your apps first | Experimental | Not tested end to end yet. |
| AI | OpenWhispr starts at login | Experimental | Not tested end to end yet. |
| AI | Agent API: AI reads and changes settings directly | Experimental | Not tested end to end yet. |
| AI | Pilot plans long tasks | Experimental | Not tested end to end yet. |
| AI | Instant request router (local) | Experimental | Not tested end to end yet. |
| AI | Obuntu screen-reading model (local) | Not available yet | Not built yet. |
| AI | Obuntu Pilot model (local) | Not available yet | Not built yet. |
| AI | Agent layer (optional, off by default) | Experimental | Not tested end to end yet. |
| AI | Agents can see Obuntu's own panels | Tested | 2026-12-16 on Obuntu test VM: In the test VM an agent found the AI Hub model search box among 65 Obuntu controls, clicked it at the reported position, typed a query and read it back; the approval card was never listed. With an app window active under the AI Hub, the agent's Ctrl+A and Backspace cleared the Hub search box and no key reached the app; after the Hub closed, its keys were refused. |
| AI | Computer use keeps your clipboard and other windows private | Tested | 2026-12-16 on Obuntu test VM: In the test VM, with text on the clipboard and two windows open, the agent's view showed "clipboard: has text (contents not shared)", only the app name of the other window and the email in the focused window's title redacted. |
| AI | Approval cards and the control pill stay truthful | Tested | 2026-12-16 on Obuntu test VM: In the test VM: two sessions asking at once got one card each in turn with the right answers; killing a requester removed its card; an agent's pill went idle 6 s after its last action and right after its process was killed; three agent Escape presses did not stop the session while a real Esc Esc did. |
| AI | AI agent access: ask once, remember or always ask | Experimental | Not tested end to end yet. |
| AI | Private passwords for AI agents | Experimental | Not tested end to end yet. |
| AI | Frugal AI token use | Experimental | Not tested end to end yet. |
| AI | Decision model first, AI second | Experimental | Not tested end to end yet. |
| AI | Help train Obuntu's model (opt-in) | Experimental | Not tested end to end yet. |
| Voice | Local Whisper voice transcription | Tested | 2026-12-16 on Dell Precision 7680: Transcription is word-perfect on a public test recording. Whisper models run on the RTX 2000 Ada GPU with CPU fallback; the faster Ribbon model the model finder picks runs on the CPU by design (about 50x real time), leaving the GPU free. |
| Voice | Microphone level fix (Realtek ALC289) | Tested | 2026-12-15 on Dell Precision 7680: Microphone level fix applied; the internal microphone records at a usable level. |
| Voice | Live dictation into apps (Alt+Space) | Experimental | Not tested end to end yet. |
| Voice | Voice Computer Pilot | Experimental | Not tested end to end yet. |
| Voice | OpenWhispr dictation | Experimental | Not tested end to end yet. |
| Voice | Voice model finder (dictation, cleanup, assistant) | Experimental | Not tested end to end yet. |
| Voice | Voice knows when you have finished speaking | Experimental | Not tested end to end yet. |
| Voice | Talk over the assistant, other sound turned down | Experimental | Not tested end to end yet. |
| Voice | Spoken replies | Experimental | Not tested end to end yet. |
| Voice | Parakeet speech to text (NVIDIA, permissive licence) | Experimental | Not tested end to end yet. |
| Voice | Voice corner indicator | Experimental | Not tested end to end yet. |
| Voice | GPU placement for voice models | Experimental | Not tested end to end yet. |
| Voice | Obuntu Voice: one key to dictate or command | Experimental | Not tested end to end yet. |
| Voice | Hands-free "Hey Obuntu" | Experimental | Not tested end to end yet. |
| Voice | Voice history, dictionary and settings | Experimental | Not tested end to end yet. |
| Voice | Obuntu voice command model | Experimental | Not tested end to end yet. |
| Voice | Train Obuntu on my voice | Experimental | Not tested end to end yet. |
| Voice | Voice profiles: Obuntu knows who is speaking | Experimental | Not tested end to end yet. |
| Voice | One-key voice (auto type vs act) | Experimental | Not tested end to end yet. |
| Networking | Tailscale install from the panel | Tested | 2026-12-15 on Dell Precision 7680: Tailscale installs from the panel. |
| Networking | Tailscale exit nodes and remote dev mode | Experimental | Not tested end to end yet. |
| Networking | Share (Taildrop, AirDrop-style) | Experimental | Not tested end to end yet. |
| Networking | Wi-Fi power saving & sign-in page | Experimental | Not tested end to end yet. |
| Networking | Connect to server (SMB / SFTP / SSH) | Experimental | Not tested end to end yet. |
| Networking | Remote desktop (Gliff) | Experimental | Not tested end to end yet. |
| Networking | WireGuard VPN (import or type in) | Tested | 2026-12-16 on Obuntu test VM: In the practice VM, against a test WireGuard server: added from the form and from a .conf file, connected, traffic passed, disconnected and removed as a normal user with no admin password. |
| Networking | OpenVPN import | Tested | 2026-12-16 on Obuntu test VM: In the practice VM, against a test OpenVPN server: imported a provider-style .ovpn with inline certificates, connected, traffic passed, disconnected and removed as a normal user. |
| Networking | Work VPNs without vendor apps (OpenConnect) | Experimental | Not tested end to end yet. |
| Networking | L2TP/IPsec and IKEv2 VPNs | Tested | 2026-12-17 on Dell Precision 7680: L2TP/IPsec with a pre-shared key confirmed working on the Dell Precision 7680 (2026-12-17); IKEv2 (user name + password) connected and passed traffic against a test server in the practice VM. |
| Networking | Network panel with Wi-Fi, VPN, Tailscale and Wired tabs | Experimental | Not tested end to end yet. |
| Networking | Connection stats, speed test and DNS provider | Tested | 2026-12-16 on Obuntu test VM: In the test VM on a wired connection, the stats filled in and updated only while the panel was open, the speed test ran from the gauge button with its progress in the top bar and the result in the panel, and Cloudflare, custom servers and Automatic each applied to the live connection at once (a mistyped address was refused). |
| Networking | Network Settings app (no terminal) | Experimental | Not tested end to end yet. |
| Networking | Per-network IP, DNS and privacy settings | Experimental | Not tested end to end yet. |
| Networking | Wi-Fi hotspot | Experimental | Not tested end to end yet. |
| Networking | System proxy | Experimental | Not tested end to end yet. |
| Networking | Fix my connection | Experimental | Not tested end to end yet. |
| Networking | Wi-Fi join without the password on the command line | Experimental | Not tested end to end yet. |
| Networking | Phone companion | Experimental | Not tested end to end yet. |
| Security | Install updates from the Security panel | Tested | 2026-12-15 on Dell Precision 7680: Password prompt appears, progress shows in the panel and updates install. |
| Security | Automatic security updates | Tested | 2026-12-16 on Obuntu test VM: In the practice VM, security updates published after the install were installed by the update service on its own (with snapshots before and after on Btrfs). |
| Security | Telemetry-off privacy baseline | Experimental | Not tested end to end yet. |
| Security | CVE scanning (Trivy + USN + CISA KEV) | Experimental | Not tested end to end yet. |
| Security | Optional antivirus & malware protection (ClamAV + rkhunter) | Experimental | Not tested end to end yet. |
| Security | Cyber Essentials Plus and Qualys checks | Experimental | Not tested end to end yet. |
| Security | Firewall and hardening defaults | Experimental | Not tested end to end yet. |
| Security | LUKS2 full-disk encryption | Experimental | Not tested end to end yet. |
| Security | RAM-only clipboard with redaction | Experimental | Not tested end to end yet. |
| Security | Btrfs snapshots and rollback (install option) | Tested | 2026-12-16 on Obuntu test VM: Installed encrypted Btrfs in a VM, then: apt snapshots taken, rollback after a restart, booting a snapshot from the boot menu and keeping it all worked; home files untouched. |
| Security | Lock screen always gets the keyboard; AI control pauses while locked | Experimental | Not tested end to end yet. |
| Security | Camera privacy switch | Tested | 2026-12-16 on Dell Precision 7680: Turning the camera off disconnects the built-in webcam at USB level (no camera devices, no app can open it); turning it on reconnects it. "Keep off after a restart" stayed blocked through a simulated reconnect and came back on cleanly. No kernel module is touched, so Secure Boot is unaffected. |
| Security | Ubuntu Pro security updates | Experimental | Not tested end to end yet. |
| Security | Join Active Directory / Samba AD | Experimental | Not tested end to end yet. |
| Security | Join FreeIPA | Experimental | Not tested end to end yet. |
| Security | Join an LDAP directory | Experimental | Not tested end to end yet. |
| Security | Signed organisation policy | Experimental | Not tested end to end yet. |
| Security | Policy from your own HTTPS server | Experimental | Not tested end to end yet. |
| Security | Obuntu Cloud & Enterprise Center web console (obuntu-console) | Experimental | Not tested end to end yet. |
| Security | Join Obuntu Cloud | Experimental | Not tested end to end yet. |
| Security | Permissions by group (roles) | Experimental | Not tested end to end yet. |
| Security | Obuntu Cloud administrator roles | Experimental | Not tested end to end yet. |
| Security | Reach a self-hosted directory through Cloudflare Tunnel | Experimental | Not tested end to end yet. |
| Security | Local compliance report | Experimental | Not tested end to end yet. |
| Security | USB storage enforcement | Experimental | Not tested end to end yet. |
| Security | Windows Group Policy templates (ADMX) | Not available yet | Not built yet. |
| Security | 802.1X enterprise Wi-Fi policy | Experimental | Not tested end to end yet. |
| Security | Local admin password rotation (LAPS) | Not available yet | Not built yet. |
| Security | Obuntu security backports (no Ubuntu Pro needed) | Experimental | Not tested end to end yet. |
| Security | Pro-only fixes report | Experimental | Not tested end to end yet. |
| Security | Automatic security backport pipeline | Experimental | Not tested end to end yet. |
| Security | Built-in vulnerability self-check | Experimental | Not tested end to end yet. |
| Security | AppArmor confinement of media and OCR decoders | Experimental | Not tested end to end yet. |
| Security | One-click Secure Boot | Experimental | Not tested end to end yet. |
| Security | Obuntu Directory | Experimental | Not tested end to end yet. |
| Security | Enterprise Center desktop app | Experimental | Not tested end to end yet. |
| Install | Guided ISO installer | Experimental | Not tested end to end yet. |
| Install | Offline install | Experimental | Not tested end to end yet. |
| Install | Convert an existing Ubuntu 26.04 install | Experimental | Not tested end to end yet. |
| Install | Repair script | Experimental | Not tested end to end yet. |
| Install | Try apps (macOS, Windows, Linux) | Experimental | Not tested end to end yet. |
| Install | Browser preview | Experimental | Not tested end to end yet. |
| Install | Use whole disk | Experimental | Not tested end to end yet. |
| Install | Choose apps while installing | Tested | 2026-12-16 on Obuntu test VM: Bare + Firefox + Office chosen through the installer's answers installed exactly those, with Firefox as the default browser. |
| Install | Lean Bare install | Tested | 2026-12-16 on Obuntu test VM: A Bare install in the practice VM had Hyprland, the shell, Thunar, Ghostty and the security baseline, and none of the optional apps. |
| Install | Installs finish fully up to date | Tested | 2026-12-16 on Obuntu test VM: A fresh online install in the practice VM finished with no package left to upgrade. |
| System | System locale and UTF-8 | Tested | 2026-12-15 on Dell Precision 7680: The session runs with the system locale and UTF-8. |
| System | Signed Obuntu APT packages | Tested | 2026-12-16 on Obuntu test VM: In the practice VM the Obuntu packages updated from the signed online repo and the signed local repo with no warnings. |
| System | Hibernate | Experimental | Not tested end to end yet. |
| System | Graphics mode switch | Experimental | Not tested end to end yet. |
| System | Regional formats | Experimental | Not tested end to end yet. |
| System | Kernel & update channel | Experimental | Not tested end to end yet. |
| System | Per-user upgrade steps | Experimental | Not tested end to end yet. |
| System | Hardware quirk table | Experimental | Not tested end to end yet. |
| System | Updates for everything | Experimental | Not tested end to end yet. |
| System | Graphics acceleration page | Experimental | Not tested end to end yet. |
| System | Shared GPU detection | Experimental | Not tested end to end yet. |
| System | Cooling control (fans and thermal mode) | Experimental | Not tested end to end yet. |
| System | Cool background AI work (Light / Normal / Full) | Experimental | Not tested end to end yet. |
| System | Obuntu Doctor | Experimental | Not tested end to end yet. |
| Developer | Dev tools | Experimental | Not tested end to end yet. |
| Developer | SSH keys on GitHub | Experimental | Not tested end to end yet. |
| Developer | Test databases | Experimental | Not tested end to end yet. |
| Developer | Language runtimes | Experimental | Not tested end to end yet. |
| Developer | Obuntu model training data and eval tools | Experimental | Not tested end to end yet. |
| Developer | Throwaway VM for screen training data | Experimental | Not tested end to end yet. |

<!-- feature-status:end -->

---

## Everyday keys

| Action | Keys |
|---|---|
| Command menu (apps, themes, Wi-Fi, Tailscale, `=calc`, `/files`, `?ai`, `@do`, `@@guide`, `!cmd`) | `Super+Space` |
| Terminal (Ghostty, or your default terminal) | `Super+Return` |
| Minimise window / restore last / show desktop (press again to bring windows back) | `Super+M` / `Super+Shift+M` / `Super+D` |
| Universal AI Hub (23 providers, routing, MCP/skills, usage) | `Super+Ctrl+X` |
| AI bar / AI scratchpad | `Super+A` / `Super+X` |
| Wayland computer control / Visual Guide (`@@`) | `Super+Alt+A` / `Super+Shift+Alt+A` |
| Whisper Voice Pilot (single turn / continuous) | `Super+Alt+V` / `Super+Ctrl+Alt+V` |
| Dictation, typed phrase by phrase (field-aware, skips passwords) | `Alt+Space` |
| Emergency AI stop (Rust kill switch, bash fallback) | `Esc Esc` / `Super+Shift+Escape` |
| Project git repo switcher (named tmux workspace) | `Super+P` |
| Remote phone dev mode (AC lid-closed + Tailscale) | `Super+Ctrl+Alt+R` |
| Redact clipboard keys, tokens, emails, IPs & UK NI numbers in place | `Super+Ctrl+Shift+V` |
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

Pick **Install Obuntu** in the boot menu and the guided installer opens full screen: keyboard, time zone, Wi-Fi, your account, which drive, and encryption (LUKS2, unlocked with your password). It erases the whole chosen drive, including old partitions, LVM, LUKS and other operating systems, after you type `ERASE`, then installs Obuntu on LUKS2-encrypted LVM with ext4 and restarts when done. It works without an internet connection (packages come from the ISO; Zen, Brave and extra GPU drivers are queued until you're online). Offline install is **Experimental**. The guided installer changed on 2026-12-15 and is **Experimental** until it has been re-tested on real hardware. For manual partitioning or dual boot, pick **Install Obuntu (classic Ubuntu installer)** instead.

### Convert an existing Ubuntu 26.04 machine

Adds Obuntu's GPG-signed APT repo and installs `obuntu-workstation` (`obuntu-core`, `obuntu-desktop`, `obuntu-security`, `obuntu-ai`, `quickshell`, `waypilot-core`) so `sudo apt upgrade` keeps Obuntu updated cleanly. Your files, browsers, snaps and Ubuntu identity stay untouched. By default it also removes GNOME/XFCE, LibreOffice, Thunderbird, Rhythmbox, Nautilus, apport, whoopsie and multipath-tools; the interactive picker lets you choose. Interactive picker by default, or pass `--defaults` for unattended setup:

```bash
curl -fsSL https://raw.githubusercontent.com/obuntu-os/obuntu/master/scripts/obuntu-customize.sh | sudo bash
```

### Repair an installed machine

Login screen glitching, or an install that stopped part-way (for example with no internet)? Switch to a text console with **Ctrl+Alt+F2**, log in, and run the repair script. It fixes the login screen, finishes interrupted package installs, restores missing Obuntu files and re-enables services. Add `--check` to only report problems, or `--offline` to skip downloads (when piping from `curl`, pass them as `sudo bash -s -- --check`):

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
| `tests/` | `tests/run-unit-tests.sh` runs every unit suite, the stand-in shell tests and the feature-status check; package, scaffold and ISO verification |
| `docs/` | Architecture and feature reference ([features](docs/ARCHITECTURE-AND-FEATURES.md), [Omarchy comparison](docs/OMARCHY-PARITY.md), [organisation join and policy](docs/ENTERPRISE.md), [agent layer](docs/agent-layer.md), [AI threads API](docs/AI-THREADS-API.md), [models plan](docs/OBUNTU-MODELS-PLAN.md)) |

---

## Disclaimer & Trademarks

Obuntu is an independent, unofficial community project. It is not affiliated with, sponsored by, or endorsed by Canonical Ltd, Ubuntu, Hyprland, Aqua Security (Trivy), or any other company, vendor, or project mentioned in this repository. All product names, logos, and trademarks belong to their respective owners.
