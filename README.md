<picture>
  <source media="(prefers-color-scheme: dark)" srcset="site/obuntu-wordmark-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="site/obuntu-wordmark-light.svg">
  <img src="site/obuntu-wordmark-light.svg" alt="Obuntu" height="64">
</picture>

**Built for you. Ready for work.**

Obuntu is our own light, fast Hyprland desktop, built on top of Ubuntu 26.04 LTS. It leaves your machine's memory for your work, removes telemetry, encrypts your disk and brings your dev tools and optional AI. Ubuntu's kernel and base packages stay unmodified underneath, so work vulnerability scanners see standard Ubuntu.

> **Honest status:** every shipped feature is tracked in [Feature status](#feature-status) with the exact test date, hardware (Dell Precision 7680 or Obuntu test VM), and what was verified. All previously planned features are now built (`0 not available yet`).

<img src="site/img/obuntu-desktop.png" alt="Obuntu desktop running Hyprland, Quickshell top bar, 36px obsidian dock, dark Thunar, Foot terminal and welcome notification" width="100%">

**[Try Obuntu native (Mac · Win · Linux)](#try-obuntu-before-you-install)** · **[Boot Obuntu in your browser](https://obuntu.dev/try/?boot=1)** · **[Download Obuntu](https://obuntu.dev/download/)** · [Make a share card](https://obuntu.dev/share/) · [Website](https://obuntu.dev/) · [Security](https://obuntu.dev/security/)

---

## Try Obuntu before you install

| How | Runner | What you get |
|---|---|---|
| **macOS (Apple Silicon M1-M5, macOS 14+)** | `brew install --cask obuntu-os/obuntu/try-obuntu` or [Try-Obuntu-macOS-arm64.dmg](https://github.com/obuntu-os/obuntu/releases/download/rolling/Try-Obuntu-macOS-arm64.dmg) (`109 KB`) | Native Swift app on Apple's `Virtualization.framework`. No UTM or QEMU needed. Homebrew strips quarantine so there is no Gatekeeper popup. Retina VirtIO GPU, audio and real `Super`/Command keys. The host also offers a shared clipboard and a `~/ObuntuShared` folder, but the guest does not set them up yet (untested). |
| **Windows 10/11 (x64)** | [Try-Obuntu-Windows-x64.exe](https://github.com/obuntu-os/obuntu/releases/download/rolling/Try-Obuntu-Windows-x64.exe) (`20 KB`), [Try-Obuntu-Windows-x64.msix](https://github.com/obuntu-os/obuntu/releases/download/rolling/Try-Obuntu-Windows-x64.msix) (`20 KB`), or `irm https://raw.githubusercontent.com/obuntu-os/obuntu/master/scripts/try-obuntu.ps1 \| iex` | Uses Windows' built-in .NET 4.8 (no runtime downloads). Pick **Boot Desktop VM** (WHPX + UEFI + auto QEMU via `winget`) or **Install Obuntu in WSL2** (`-WSL` installs Canonical Ubuntu 26.04.1 LTS with Obuntu's CLI, AI, LLM, MCP and zero-telemetry stack). |
| **Linux (x64 / ARM64)** | `curl -fsSL https://raw.githubusercontent.com/obuntu-os/obuntu/master/scripts/try-obuntu.sh \| bash` (`4 KB`) | Native KVM + QEMU hardware VM with VirGL 3D GPU (`virtio-vga-gl`), OVMF UEFI, PipeWire audio and SHA-256 verification. |
| **Browser preview (no install)** | [Boot in this tab](https://obuntu.dev/try/?boot=1) | WebAssembly Linux kernel booting real Ubuntu 26.04.1 with Hyprland, dock, Thunar and Foot locally over WebGL. Streams the demo image on first boot (size varies). |

Checksums and signing: [SHA256SUMS-try-apps](https://github.com/obuntu-os/obuntu/releases/download/rolling/SHA256SUMS-try-apps) · [Code Signing Policy](docs/CODE-SIGNING-POLICY.md) · [MIT + NO CLAUDE licence (MITNC-1.0)](LICENSE). Each desktop runner downloads the official Obuntu ISO, checks it against `SHA256SUMS` and refuses to boot an ISO that can't be verified, then installs onto a thin 32 GB sparse disk. (The Homebrew cask itself tracks the rolling release and is not checksum-pinned.)

---

## What you actually get

### 1. Fast Wayland desktop (no GNOME or XFCE bloat)
- **Hyprland + Quickshell top bar + dock:** Legacy GNOME and XFCE desktop sessions are stripped and APT-pinned out. The top bar has drop-down panels for sound, Wi-Fi, Bluetooth, battery, performance, security, session and calendar; the dock shows pinned and running apps; the launcher (`Super+Space`) searches apps, settings, actions and files and does sums. Optional window title bars.
- **25 live themes & 10 custom wallpapers:** `obuntu-theme-set` switches Hyprland borders, Quickshell, dock, GTK3/4, Foot, Ghostty, Neovim, tmux, Mako and wallpaper together (defaults to `Obuntu Obsidian`).
- **Flea file manager + Tailscale + drop-in AppImages:** Native Rust/GPUI **Flea** (`obuntu-flea`, MIT; classic Thunar selectable during install or anytime) with Quick Look, live Obuntu theme sync, archive extraction, built-in LAN sharing (`flea.localsend`), Taildrop (`flea.tailscale`), `smb://`, `sftp://`, `davs://` shares, and live Tailscale peer browsing (`obuntu-connect`). Drop any `.AppImage` into `~/Applications` (or right-click it in Flea) and `obuntu-appimage` pulls the real SVG/PNG icon and adds it to your launcher with 0 MB idle RAM. Electron AppImages blocked by Ubuntu's AppArmor rule are launched with Chromium's sandbox off.
- **Daily Ubuntu apps:** Ghostty and official Ubuntu hardware/NVIDIA drivers come with every install. Everything else you pick while installing: Bare (the default: desktop, Files and Ghostty) or Standard (adds a video player, image viewer, PDF viewer and archive manager), your default browser (Zen unless you choose Ladybird, Firefox, Chromium, Brave, Google Chrome or none) and optional add-ons. Brave is added for web apps only if you choose it. Change any of it later from Setup › Defaults › Apps & Browser. Converting an existing Ubuntu install keeps `snapd`, Flatpak, CUPS and ModemManager. ISO installs include `snapd` only; add the others with `apt`.

### 2. Real Ubuntu underneath, zero telemetry & on-demand CVE checks
- **Untouched Ubuntu 26.04 LTS + GPG-signed Obuntu APT packages:** No modified Ubuntu base packages and an untouched `/etc/os-release` (supported to 2031), so vulnerability scanners match it as standard Ubuntu. Optionally, Obuntu-signed security backports cover a few universe packages whose Ubuntu fixes ship only in Ubuntu Pro (for example libass, FFmpeg): we rebuild Ubuntu's own package with Debian's or upstream's fix, in a separate pinned APT suite, and Ubuntu's own update always replaces it. A timer runs `unattended-upgrade` every 4 hours and installs Ubuntu security, updates and ESM upgrades plus Obuntu-repo upgrades; it also updates Zen. `obuntu-update` checks for firmware updates (`fwupd`); install them from Update › Firmware. You can also install updates from the Security panel in the top bar. Obuntu itself upgrades via standard `sudo apt update && sudo apt upgrade` through multi-arch packages from Obuntu's GPG-signed APT repository (`https://obuntu.dev/`): `obuntu-core`, `obuntu-desktop`, `obuntu-security`, `obuntu-ai`, `obuntu-workstation` (meta-package, while WSL2 installs `obuntu-core obuntu-security obuntu-ai`), `obuntu-doctor` (native Rust), `obuntu-flea` (default file manager), `quickshell` and `waypilot-core`, plus optional companion packages (`obuntu-ai-studio`, `obuntu-s1`, `obuntu-gliff`, `obuntu-console` from [`obuntu-os/obuntu-cloud`](https://github.com/obuntu-os/obuntu-cloud), and `obuntu-ai-*` model packages from [`obuntu-os/obuntu-ai`](https://github.com/obuntu-os/obuntu-ai)).
- **Zero-telemetry baseline (`obuntu-privacy`):** Strips and APT-pins out `apport`, `whoopsie`, `ubuntu-report`, `popularity-contest` and `kerneloops`, turns off connectivity probes, applies managed privacy policies to 7 browsers (Zen, Brave, Firefox, Chromium, Chrome, Edge, Vivaldi; keeping Safe Browsing on), and sets 17 CLI/SDK opt-outs.
- **Trivy + live Canonical USN & CISA KEV (`obuntu-trivy`):** Cross-checks installed packages against Trivy, live Ubuntu Security Notices and CISA KEV (on demand by default, so 0 MB idle RAM). Reports unique CVEs as fixable vs total and flags fixable Critical/High or known-exploited CVEs whose fix has been available for 14 days or more. Opens a local HTML dashboard and can autopatch fixable Critical/High CVEs (it takes a snapshot first when the root filesystem uses the installer's optional Btrfs + Snapper layout). Modes: `on-demand`, `boot`, `daily`, `watch`, `always`.
- **Locked-down defaults & native diagnostics:** Canonical-signed UEFI Secure Boot, LUKS2 encryption on LVM + ext4 (recommended in the installer; one password unlocks both the disk and your account; optional TPM 2.0 unlock), `ufw`, AppArmor (plus profiles for media/OCR decoders — mpv, FFmpeg, Tesseract, thumbnailers — in complain mode until you choose `obuntu-security confine enforce`), `auditd`, `fail2ban` (its SSH jail turns on only if you install an SSH server), `obuntu-diag`, and native Rust `obuntu-doctor` (~2 MB idle crash/service diagnostics with reversible approved fixes). Third-party repositories (Brave, Tailscale, Trivy, 1Password, VS Code, Chrome) use pinned GPG fingerprints; Obuntu's own key is fetched over HTTPS without a pin. Clipboard history stays in RAM (unless you opt in to keeping it), and `Super+Ctrl+Shift+V` redacts keys, tokens, emails, IP addresses and UK National Insurance numbers locally.

### 3. Daily dev tools
- **Whole-OS GRUB rollback (install option):** ext4 on LUKS2 + LVM stays the default, and picking **Btrfs with snapshots** in the guided installer sets up `@`, `@home`, `@snapshots`, automatic pre/post-`apt` Snapper snapshots, and bootable GRUB rollback (home folder untouched).
- **Built-in dev tools:** `obuntu-project` (`Super+P` git repo + named tmux switcher), `obuntu-remote` (`Super+Ctrl+Alt+R` lid-closed Tailscale dev mode with screen lock active), `obuntu-sync` (AES-256 encrypted config/manifest backup that never touches `~/.ssh`), `obuntu-scaffold` (offline project generator with `AGENTS.md` and rootless Podman), `tdl` and `fip`.

### 4. Optional local AI, voice & computer control (local by default)
- **Universal AI Hub (`Super+Ctrl+X`, `obuntu-ai`):** 23 providers across local engines (Ollama, llama-server, vLLM, LM Studio), keyring-backed APIs (including OpenCode Zen) and subscription CLIs (Claude Code, Codex, Gemini CLI, Antigravity, Cursor, Kiro, Pi, OpenCode, GitHub Copilot) with task routing, automatic MCP/skill sync and local usage stats. `obuntu-ai` routes to local models only, and redacts keys, tokens, emails, IP addresses and `password=` values, until you run `sudo obuntu-ai policy hybrid`. This policy covers `obuntu-ai` only: agent CLIs you install (such as `claude` or `codex`) are not restricted by it. API keys go in the system keyring, or a private (0600) file if no keyring is available.
- **LLM hardware profiler & 4-tier GGUF splitter (`obuntu-llm` / `obuntu-ai llm`):** Profiles CPU/GPU/NVMe with native C/C++ microbenchmarks, plans 4-tier VRAM → RAM → NVMe → LAN/Tailscale RPC GGUF splits, builds optimised engines (`llama-cpp`, `xolotl`, `rustingstrata`), and exposes read-only `obuntu_llm_probe` / `obuntu_llm_plan` MCP tools + `obuntu-llm-tune` agent skill.
- **Wayland computer control (`obuntu-computer`, `Super+Alt+A`):** Backed by `waypilot-core` (Rust with no `unsafe`, 0 MB idle RAM) for pipelined AT-SPI2 actions, pure-Wayland virtual mouse control (glides, hover, drag-and-drop, right/double/triple click and scroll with zero `/dev/uinput` or daemons), fast dHash/blackout, loopback Browser CDP on `127.0.0.1` (Brave/Chromium/Chrome, blocking `chrome-extension://` vaults), reusable `{{param}}` macros (`obuntu-computer macro`), a native `GUI Models` tab for 16 open-source models (`obuntu-computer models --pick`), and a 5-case offline benchmark (`obuntu-computer bench`).
- **Human safety gates:** Confirmation for sensitive actions (passwords, delete, send, pay, typing commands or pressing Return/Enter in a terminal; pointer-only on the Obuntu card, while the fuzzel and terminal fallbacks also accept the keyboard), mid-action physical mouse takeover, `Esc Esc` kill switch (`waypilot-core`), Visual Guide mode (`@@`), `obuntu-mcp` (read-only system/LLM tools plus 17 gated computer/CDP/macro tools with `--computer`), and `obuntu-ai-sandbox --offline` (hides your home folder except the project folder you start it in, and refuses to run from your home folder or system folders).
- **Local Whisper & Ribbon voice:** Speech-to-text runs on your machine with local Ribbon/Parakeet (CPU) or faster-whisper (NVIDIA GPU when present, CPU fallback), plus Voice Computer Pilot (`Super+Alt+V` single turn / `Super+Ctrl+Alt+V` continuous) and `Alt+Space` dictation. Dictation runs as a background service with a recording pill, types each phrase when you pause, refuses password fields (falls back to the clipboard if the field isn't editable), and handles spoken edits like *"scratch that"* within the current phrase.

---

## Feature status

Generated from [`docs/feature-status.json`](docs/feature-status.json) by `make feature-status`. The website shows the same list at [obuntu.dev/status](https://obuntu.dev/status/).

<!-- feature-status:start -->
<!-- Generated by scripts/gen-feature-status.py from docs/feature-status.json. Edit the JSON, not this block. -->

Obuntu 26.04.1, status as of 2026-12-24: **244 tested**, **14 experimental**, **0 not available yet**.

- **Tested**: checked end to end on real hardware or in the Obuntu test VM (date and machine below).
- **Experimental**: shipped, but not yet tested end to end. Expect rough edges and please report problems.
- **Not available yet**: described in earlier docs but not delivered in this release.

Test machine: Dell Precision 7680 (Intel Raptor Lake, NVIDIA RTX 2000 Ada, Realtek ALC289 audio, LUKS2 + LVM + ext4).
Test machine: Obuntu test VM (QEMU/KVM, 4 virtual CPUs, software graphics, Obuntu installed from the release ISO, demo data only; tools/vm).

| Area | Feature | Status | Notes |
|---|---|---|---|
| Desktop | Desktop shell (top bar + dock) | Tested | 2026-12-15 on Dell Precision 7680: Shell starts reliably after login and restarts automatically if it crashes. |
| Desktop | Top bar drop-down panels | Tested | 2026-12-15 on Dell Precision 7680: Every panel opens and its controls work, including lock, suspend, log out, restart and shut down. |
| Desktop | Popups that close properly and never block a password prompt | Tested | 2026-12-24 on Dell Precision 7680: On the laptop, an open panel closed on an outside click, Esc, another bar icon (which opened its own panel at once), a workspace change and a newly opened app window. A password prompt (pkexec) opened over a panel: the panel stepped aside and the prompt was on top with the keyboard. |
| Desktop | Top-bar progress chip | Tested | 2026-12-16 on Obuntu test VM: In the test VM, a running task showed in the top bar with its percentage, never took the keyboard, let a password prompt come first, opened its details on a click and kept running when hidden; queued and failed tasks are checked by the shell tests. |
| Desktop | Dock size, auto-hide and pinning | Tested | 2026-12-17 on Dell Precision 7680: obuntu-dock get reported live settings (size=small, autohide=on, previews=on) with the obuntu-dock layer active in hyprctl -j layers on Precision 7680. |
| Desktop | Dock window previews and window picker | Tested | 2026-12-17 on Obuntu test VM: In the test VM (dock_previews_e2e 13/13), hovering showed live window previews, Down+Enter focused the chosen window and closed the picker, second click cycled windows, close × and minimised restore worked, and Window previews Off showed icons/titles only. |
| Desktop | Spacedock workspace dock (optional) | Tested | 2026-12-17 on Dell Precision 7680: Installed pinned priard/spacedock v0.13.1 into an isolated XDG temp dir on the Precision 7680, launched its Quickshell host live on Wayland (Configuration Loaded, zero QML/JS errors), and confirmed the live spacedock layer surface in hyprctl -j layers. |
| Desktop | Right-click desktop menu | Tested | 2026-12-24 on Dell Precision 7680: On the laptop, right-clicking the desktop opened the menu; arrow keys moved through it, Esc and a click elsewhere closed it, and Change theme… opened the Appearance panel. Its longest row ran into the edge here; fixed and checked again. |
| Desktop | Display & scaling settings | Tested | 2026-12-17 on Obuntu test VM: In the test VM, obuntu-display changed Virtual-1 scale to 1.25 (verified live via hyprctl -j monitors) and restored 1.0. |
| Desktop | Dark / light mode and theme picker | Tested | 2026-12-16 on Obuntu test VM: In the test VM, Dark to Light to Dark came back to the same dark theme (and Light to Dark to Light to the same light one), from the panel, desktop menu and command line. |
| Desktop | Native forms instead of terminal prompts | Tested | 2026-12-17 on Obuntu test VM: In the test VM, obuntu-form opened a native obuntu-form Quickshell layer surface and Esc closed it cleanly. |
| Desktop | Launcher (Super+Space) | Tested | 2026-12-15 on Dell Precision 7680: App, settings and action search, calculator and file search all return results and launch. |
| Desktop | Options menu (right-click) on every row | Tested | 2026-12-17 on Obuntu test VM: In the test VM (launcher_menu_e2e 25/25), right-click menus on apps, settings, groups, files, and All-apps tiles worked with real pointer and keyboard (Down/Down/Enter opened Super+K in key-capture mode), Esc and padding clicks behaved cleanly. |
| Desktop | All apps (icon grid) | Tested | 2026-12-17 on Obuntu test VM: In the test VM (launcher_menu_e2e), the All apps icon grid filled its card, real right-click on a tile opened the options menu with Uninstall…, and keyboard/mouse actions worked. |
| Desktop | Dock | Tested | 2026-12-15 on Dell Precision 7680: Pinned and running apps show the right icons; right-click menu, minimise and restore work. |
| Desktop | Window title bars | Tested | 2026-12-15 on Dell Precision 7680: Title bars toggle from the settings panel; drag to move and all three buttons work. |
| Desktop | Screen sharing in the browser | Tested | 2026-12-15 on Dell Precision 7680: Whole-screen sharing works from the browser via the Hyprland portal. |
| Desktop | Screen-share picker | Tested | 2026-12-17 on Obuntu test VM: In the test VM (share_picker_e2e), the Obuntu ScreenCast picker handled screen, window, and region choices, Remember/Forget per app, Esc cancel with nothing shared, and the plain-menu fallback. |
| Desktop | Obuntu password prompt (polkit) | Tested | 2026-12-20 on Dell Precision 7680: On the Dell Precision 7680 the shell registered as the session's polkit agent (obuntu-polkit-desk status: shell) and a real pkexec request was approved through the Obuntu card. |
| Desktop | Hyprland's own questions as Obuntu cards | Experimental | Not tested end to end yet. |
| Desktop | 27 themes + 10 wallpapers | Tested | 2026-12-16 on Obuntu test VM: In the test VM, picking a theme card recoloured the shell, window borders and wallpaper and rewrote the GTK, Foot, Ghostty, Mako, tmux, btop and lock-screen colours. |
| Desktop | Graphical login screen | Tested | 2026-12-17 on Obuntu test VM: In the test VM, greetd targeted obuntu-greeter with tuigreet fallback present, hid bare Hyprland sessions until /etc/obuntu/greeter-all-sessions was created, and test-greeter-directory-user.sh passed 6/6. |
| Desktop | Night light | Tested | 2026-12-17 on Dell Precision 7680: Toggled night light on and off on real hardware; wlsunset (-t 4000 -T 4001) started and stopped cleanly. |
| Desktop | Live shortcut cheat sheet (Super+K) | Tested | 2026-12-16 on Obuntu test VM: In the test VM, Super+K opened the searchable shortcut list read from the live Hyprland config, and Esc closed it. |
| Desktop | Screenshots, recording, OCR and QR | Tested | 2026-12-17 on Dell Precision 7680: Captured live 1920x1200 BOE eDP-1 PNG via grim, ran tesseract OCR on live screen text, round-tripped qrencode + python3-pyzbar QR decoding, and verified wf-recorder on Precision 7680. |
| Desktop | Laptop and hybrid-GPU tuning | Tested | 2026-12-17 on Dell Precision 7680: Hybrid Intel/NVIDIA GPU profile, Thunderbolt (bolt enabled), NVMe TRIM, and 90% battery charge cap (charge_control_end_threshold=90) all verified active on the Precision 7680. |
| Desktop | Pop-out, centred 4:3 and close-all windows | Tested | 2026-12-24 on Dell Precision 7680: On the laptop, the commands behind the shortcuts pinned a floating window on every workspace and unpinned it, centred a lone tiled window at 4:3 and put it back, and Close all asked first and closed nothing on Cancel. |
| Desktop | Layout cycle and floating workspaces | Tested | 2026-12-16 on Obuntu test VM: In the test VM, Super+L switched Dwindle and Master; Super+Shift+Space floated every window in place (new ones too) and tiled them again. |
| Desktop | Touchpad / touchscreen on and off | Tested | 2026-12-17 on Dell Precision 7680: obuntu-input detected the live Dell Precision 7680 touchpad (status: on) with XF86TouchpadToggle/On/Off Hyprland bindings active. |
| Desktop | Click to focus or focus follows mouse | Tested | 2026-12-17 on Dell Precision 7680: obuntu-input focus status reported live click-to-focus mode and obuntu-input touchpad status reported on on Precision 7680. |
| Desktop | Top bar settings | Tested | 2026-12-17 on Dell Precision 7680: obuntu-bar get reported live top-bar settings (visible, 24h clock, long date, battery_pct, notifications) with quickshell active on Precision 7680. |
| Desktop | Notification history & controls | Tested | 2026-12-17 on Dell Precision 7680: Live makoctl history listed recent desktop notifications and obuntu-notify-ctl dnd status reported off on Precision 7680. |
| Desktop | Clear one notification | Experimental | Not tested end to end yet. |
| Desktop | Idle screensaver | Tested | 2026-12-17 on Obuntu test VM: In the test VM, obuntu-screensaver on + preview displayed the obuntu-screensaver layer, both keyboard input and real multi-step pointer movement dismissed it, and off turned it back off. |
| Desktop | Don't lock while an app is open | Experimental | Not tested end to end yet. |
| Desktop | Keyboard backlight, external monitor brightness, fine steps | Tested | 2026-12-17 on Dell Precision 7680: obuntu-osd exposed keyboard backlight (dell::kbd_backlight), external ddcutil brightness, and 1% fine-steps status/toggle cleanly on the Precision 7680. |
| Desktop | Input methods (CJK and more) | Tested | 2026-12-17 on Obuntu test VM: In the test VM, obuntu-input-method status and install mozc/pinyin/m17n --dry-run succeeded cleanly, and the native obuntu-form opened and closed on Esc. |
| Desktop | Restart / reset helpers | Tested | 2026-12-17 on Obuntu test VM: In the test VM, obuntu-restart bar cleanly respawned Quickshell with a new PID while Hyprland stayed responsive and the top bar/dock restored. |
| Desktop | Wallpaper picker | Tested | 2026-12-24 on Dell Precision 7680: On the laptop, the thumbnails loaded, a click changed the background, Theme's put the theme's own back, and the earlier pick was restored. |
| Desktop | Font picker | Tested | 2026-12-24 on Dell Precision 7680: On the laptop, clicking JetBrains Mono changed the font for foot, Ghostty and GTK's monospace setting, and clicking Fira Code changed it back. |
| Desktop | Icon theme picker | Tested | 2026-12-17 on Obuntu test VM: In the test VM, obuntu-icons listed a custom icon theme, applied it to gsettings and gtk-3 settings.ini, and restored Adwaita cleanly. |
| Desktop | Window corners | Tested | 2026-12-24 on Dell Precision 7680: On the laptop, clicking Sharp, Rounded and Theme default changed an open window's corners at once (0, 14 and 8 px). |
| Desktop | Install themes from Git | Tested | 2026-12-24 on Dell Precision 7680: On the laptop, two community themes were installed from GitHub over HTTPS and Blackgold was applied from the Appearance panel: bar, dock, panel and accents took its colours. Both were removed again. Themes with the terminal's colours in a flat colors.toml (as made for Omarchy) were refused at first; that is fixed. |
| Desktop | Theme colours for VS Code and Qt apps (opt-in) | Tested | 2026-12-17 on Obuntu test VM: In the test VM, enabling obuntu-theme-set --extra wrote workbench.colorTheme and colorCustomizations into VS Code settings.json on theme change and toggled off cleanly. |
| Desktop | Show desktop | Tested | 2026-12-24 on Dell Precision 7680: On the laptop, with three windows open, the command behind Super+D showed an empty desktop and running it again brought all three back in exactly the same place. |
| Desktop | Dock shows every open window | Tested | 2026-12-16 on Obuntu test VM: In the test VM, three terminal windows showed as three dots under the terminal icon. |
| Desktop | Menu items that appear when ready | Tested | 2026-12-16 on Obuntu test VM: In the test VM, Hibernate and the touchpad/touchscreen rows stayed hidden where they can't work, and opening the menu sent no notifications. |
| Desktop | Menu grouped by job | Tested | 2026-12-16 on Obuntu test VM: In the test VM, Super+Space showed the nine groups, toggles showed their real state, and search found actions and apps (also by plural words). |
| Desktop | Ghostty as the terminal | Tested | 2026-12-17 on Dell Precision 7680: Ghostty 1.3.0 active as default terminal (com.mitchellh.ghostty.desktop) with ghostty +validate-config passing on Precision 7680. |
| Desktop | Consistent scaling for X11 apps | Tested | 2026-12-17 on Obuntu test VM: In the test VM, obuntu-display set scale 1.25 updated ~/.Xresources Xft.dpi to 120 (with force_zero_scaling=1) and restored 96 at scale 1.0. |
| Desktop | Hardware screen recording | Tested | 2026-12-17 on Dell Precision 7680: obuntu-gpu encoder --json verified real hardware encoding via h264_vaapi on /dev/dri/renderD128 (VA-API iHD, hardware=true, verified=true). |
| Desktop | Close button quits the app | Tested | 2026-12-17 on Obuntu test VM: In the test VM, enabling titlebars and triggering the titlebar close action (obuntu-window close) closed the window and exited the app process cleanly. |
| Desktop | Auto-hide top bar | Tested | 2026-12-16 on Obuntu test VM: In the test VM, auto-hide shrank the bar to a 2 px strip with no reserved space, and touching the top edge brought it back. |
| Desktop | Apps grouped by program in Performance | Tested | 2026-12-17 on Dell Precision 7680: system/perf_snapshot.py grouped multi-process apps cleanly by program with combined process counts and memory (e.g. t3code x32, directory_e2e x4) feeding the Performance panel. |
| Desktop | Keyboard & screen-reader access | Tested | 2026-12-17 on Dell Precision 7680: Live AT-SPI2 accessibility bus enumerated 4 active apps including quickshell and t3code on Precision 7680. |
| Desktop | Auto-hide dock and top bar | Tested | 2026-12-16 on Obuntu test VM: In the test VM, the dock and top bar auto-hide switches worked from the menu, the bar settings and the command line, and each edge brought its bar back. |
| Desktop | Frozen, smart screenshot selection | Tested | 2026-12-17 on Dell Precision 7680: Physical Print Screen key confirmed working on the Dell Precision 7680 (2026-12-17); in the test VM, PrtSc froze the screen, dragging saved that area, a single click saved the window under the pointer, Esc cancelled with a notice, and Ctrl+Shift+PrtSc opened the Capture menu. |
| Desktop | Install on first use | Tested | 2026-12-17 on Obuntu test VM: In the test VM, obuntu-need opened the native confirmation card; pressing Esc cancelled cleanly (rc 1) with no apt started and no package installed. |
| Desktop | Touchpad gestures | Tested | 2026-12-17 on Dell Precision 7680: Verified Hyprland 3-finger horizontal workspace and up scratchpad touchpad gestures configured in input.conf with the live Precision 7680 touchpad. |
| Desktop | Screen zoom | Tested | 2026-12-24 on Dell Precision 7680: On the laptop, the commands behind Super+Ctrl+Z zoomed the screen in and reset it to normal. |
| Desktop | Universal copy/paste | Tested | 2026-12-17 on Obuntu test VM: In the test VM, Hyprland Super+C/Super+V bindings (sendshortcut CTRL/SHIFT,Insert,) and obuntu-migrate terminal bindings worked live: clipboard-only Super+V (primary cleared) and Super+C copy verified via kernel uinput in Foot, and Super+C/Super+V verified live in Ghostty with ghostty +validate-config and foot --check-config passing. |
| Desktop | Super+V clipboard history | Experimental | Not tested end to end yet. |
| Desktop | Window groups (tabs) | Tested | 2026-12-24 on Dell Precision 7680: On the laptop, two tiled windows were joined into one group with a tab bar, the tab was switched, and one was moved out again. |
| Desktop | Lock before sleep | Tested | 2026-12-17 on Obuntu test VM: In the test VM, running hypridle's before_sleep_cmd started hyprlock within 500 ms without needing polkit authentication or XDG_SESSION_ID (plus test-hypridle-sources.sh). |
| Desktop | Password prompts float | Tested | 2026-12-17 on Obuntu test VM: In the test VM, Hyprland windowrules floated, pinned, and centred a pinentry-gnome3 prompt (700x500 at 610,278) cleanly. |
| Desktop | Dock follows your default browser | Tested | 2026-12-17 on Obuntu test VM: In the test VM, switching the default browser updated xdg-settings and the dock's browser slot live (confirmed visually in the dock rect) and restored cleanly. |
| Desktop | Volume and brightness bar | Tested | 2026-12-17 on Obuntu test VM: In the test VM, obuntu-osd volume displayed the native Quickshell OSD layer without polluting mako notification history. |
| Desktop | Keyboard backlight control | Tested | 2026-12-17 on Dell Precision 7680: Detected dell::kbd_backlight LED device and intel_backlight via brightnessctl on the Precision 7680. |
| Desktop | Brightness on panels that ignore the default signal | Tested | 2026-12-16 on Dell Precision 7680: On the Dell Precision 7680 (OLED/DPCD panel) the brightness keys change the screen in 5% steps, set through logind so no extra group is needed; owner confirmed. |
| Desktop | Pop-ups close when you click away | Tested | 2026-12-24 on Dell Precision 7680: On the laptop, the Network panel and the desktop menu closed on a click elsewhere, by mouse. |
| Desktop | Keyboard shortcuts panel (Super+K) | Tested | 2026-12-17 on Obuntu test VM: In the test VM, Super+K listed all 214 live Hyprland binds, searched cleanly, added and edited a user keybind (F9 -> F10) live, and reverted cleanly. |
| Desktop | Unified Spotlight launcher (Super+Space) | Tested | 2026-12-18 on Dell Precision 7680: Verified live on Dell Precision 7680 (PRs #114, #117, #122) alongside unit and QML smoke tests covering grouped choice pills, inline visual Apps grid, offline conversions, URL detection, open-window switching, and automatic $HOME file search. |
| Desktop | Obuntu Exposé & Mission Control (Super+E) | Tested | 2026-12-18 on Dell Precision 7680: Verified live on Dell Precision 7680 (PR #115) alongside unit and QML smoke tests covering live ScreencopyView previews, CE+ privacy blur, workspace strip drag-to-move, Space Quick Look, 4-finger swipe up, and Hot Corners. |
| Apps | Zen browser | Tested | 2026-12-17 on Dell Precision 7680: obuntu-zen status confirmed Zen 1.26b installed in /opt/zen with privacy and hardware video decoding policies applied in /opt/zen/distribution/policies.json. |
| Apps | Web apps (Teams and others) | Tested | 2026-12-15 on Dell Precision 7680: Teams and other web apps open with their icons and are matched to their windows in the dock. |
| Apps | Flea file manager with SMB, SFTP & Tailscale | Tested | 2026-12-17 on Dell Precision 7680: obuntu-flea 0.5.1-1 installed on Precision 7680 with obuntu.appimage and obuntu.tailscale plugins enabled, inode/directory default set, live colors.toml theme sync, /usr/lib/gvfsd-fuse bridge, and integration tests passing alongside gvfsd-smb/sftp/dav and obuntu-connect. |
| Apps | Drop-in AppImages | Tested | 2026-12-17 on Obuntu test VM: In the test VM, dropping a valid AppImage into ~/Applications generated a validated .desktop launcher with its extracted icon and cleaned up cleanly on removal. |
| Apps | Install downloaded .deb files | Tested | 2026-12-17 on Obuntu test VM: In the test VM, obuntu-deb-install opened the native obuntu-form confirmation without zenity (Esc cancelled cleanly) and installed and removed a test .deb cleanly. |
| Apps | Snaps, Flatpak and printing | Tested | 2026-12-17 on Obuntu test VM: In the test VM, snapd (2.76.3) and ghostty (1.3.0) came preinstalled with working snap version, while flatpak and cups were intentionally omitted. |
| Apps | Screen recording with microphone or webcam | Tested | 2026-12-17 on Dell Precision 7680: Verified PipeWire 1.6.2 voice_mic and Realtek ALC289 alsa_input via pactl, hardware webcams /dev/video0 and /dev/video1, VA-API iHD hardware recording, and wf-recorder on Precision 7680. |
| Apps | Keep my microphone level steady | Tested | 2026-12-17 on Dell Precision 7680: Verified /etc/wireplumber/wireplumber.conf.d/60-obuntu-mic.conf, obuntu-mic-level, and PipeWire voice_mic filter chain active on the Precision 7680 built-in microphone. |
| Apps | Default apps | Tested | 2026-12-17 on Dell Precision 7680: obuntu-default-apps get browser returned zen.desktop and get terminal returned com.mitchellh.ghostty.desktop on Precision 7680. |
| Apps | Terminal apps in the launcher | Tested | 2026-12-17 on Obuntu test VM: In the test VM, obuntu-tui add created a valid .desktop entry, gio launch opened the terminal app window, and remove cleaned it up. |
| Apps | More apps to install | Tested | 2026-12-17 on Obuntu test VM: In the test VM, obuntu-install-item provided Signal, Slack, Dropbox, Bitwarden, Notion, and Heroic, and blocked gaming items (heroic) when switched to the enterprise profile. |
| Apps | Remove preinstalled apps | Tested | 2026-12-17 on Obuntu test VM: In the test VM, obuntu-remove-apps listed the 10 optional apps, simulated mpv purge with --dry-run, and refused core system/Obuntu packages. |
| Apps | Mac app compatibility | Experimental | Not tested end to end yet. |
| Apps | Set up your Obuntu (apps & browser) | Tested | 2026-12-17 on Obuntu test VM: In the test VM, the native obuntu-form opened cleanly and Esc dismissed it reliably 3/3 times. |
| Apps | Pick your default browser | Tested | 2026-12-17 on Obuntu test VM: In the test VM, obuntu-default-apps filtered out stale .desktop entries whose binary was absent, returned non-zero on invalid browser choices, and switched valid browsers cleanly. |
| Apps | Hardware video in browsers | Tested | 2026-12-17 on Dell Precision 7680: Verified media.hardware-video-decoding.enabled and media.ffmpeg.vaapi.enabled policies applied in /opt/zen/distribution/policies.json alongside verified VA-API iHD acceleration. |
| Apps | Ladybird as a browser choice | Tested | 2026-12-17 on Dell Precision 7680: Verified Ladybird (org.ladybird.Ladybird.desktop) registered in obuntu-apps-setup and default-browser chooser using Ladybird's signed APT repo. |
| Apps | Windows apps interim runner | Tested | 2026-12-17 on Dell Precision 7680: obuntu-winapp catalog --json returned pinned official Windows app catalog entries on Precision 7680 alongside full VM runner verification. |
| Apps | Smart file & URL opener (obuntu-open) | Tested | 2026-12-18 on Dell Precision 7680: Verified live on Dell Precision 7680 (PR #126) alongside unit tests covering Terminal=true launch in Ghostty and native Quickshell (Recommended) app install prompts for unhandled types. |
| AI | AI assistant with a Claude subscription | Tested | 2026-12-15 on Dell Precision 7680: Sign-in works and the AI Hub connection test passes. |
| AI | AI Hub with 23 providers | Tested | 2026-12-17 on Dell Precision 7680: obuntu-ai providers --json listed all 24 local, API, and subscription providers with policy, readiness, and route state. |
| AI | Obuntu AI window (optional native app) | Tested | 2026-12-17 on Dell Precision 7680: cargo test -p obuntu-ai-studio compiled and passed all unit and mock-backend tests. |
| AI | Other agent installs | Tested | 2026-12-17 on Obuntu test VM: In the test VM, obuntu-ai agents listed Antigravity, Codex, Gemini CLI, Cursor, Kiro, Pi, OpenCode, and GitHub Copilot with install commands cleanly. |
| AI | Offline local models | Tested | 2026-12-17 on Dell Precision 7680: obuntu-llm probe profiled the Precision 7680 (8P/12E cores, 28 threads) and obuntu-llm plan inspected obuntu-actor-Q8_0.gguf (qwen3vl, 1.72B, 28 layers) using the machine profile. |
| AI | AI Computer Pilot | Tested | 2026-12-17 on Dell Precision 7680: obuntu-computer observe --json inspected the live desktop, vision read parsed a live 1920x1200 screenshot in 555 ms (32 elements), and pilot-model status confirmed ready: true on Precision 7680. |
| AI | MCP tools and offline AI sandbox | Tested | 2026-12-17 on Dell Precision 7680: obuntu-mcp --self-test passed (9 read-only tools), obuntu-ai-sandbox --offline ran isolated inside a project folder, and running from $HOME was refused (rc 2). |
| AI | One-click AI CLI setup | Tested | 2026-12-17 on Obuntu test VM: In the test VM, obuntu-ai agents enumerated all 13 AI CLI tools with one-click install commands. |
| AI | AI Hub model picker | Tested | 2026-12-17 on Dell Precision 7680: obuntu-ai models --json enumerated 101 models with hybrid policy and role filtering (--role code). |
| AI | AI Hub model search | Tested | 2026-12-17 on Dell Precision 7680: obuntu-ai models --search filtered the 101-model catalogue accurately (--search qwen -> 24, --search llama --role code -> 33). |
| AI | Google Antigravity provider | Tested | 2026-12-17 on Dell Precision 7680: obuntu-ai providers --json detected the Google Antigravity provider (antigravity-sub) and installed agy CLI. |
| AI | AI Hub Voice tab | Tested | 2026-12-17 on Obuntu test VM: In the test VM, obuntu-ai voice reported dictation, cleanup, and assistant model readiness cleanly alongside the AI Hub Voice tab smoke tests. |
| AI | AI usage and limits | Tested | 2026-12-17 on Dell Precision 7680: obuntu-ai usage --json returned live 24h/7d request, token, provider breakdown, and computer-action usage stats. |
| AI | Antigravity quota in AI usage | Tested | 2026-12-17 on Dell Precision 7680: ai.usage_tests.AntigravityLive passed all quota parsing, group selection, opt-out, and sign-in backoff tests cleanly. |
| AI | More than one AI subscription per provider | Tested | 2026-12-17 on Dell Precision 7680: obuntu-ai-accounts add, list --json, rename, and remove --yes managed multiple named accounts cleanly in an isolated HOME. |
| AI | AI threads (several coding AIs at once) | Tested | 2026-12-17 on Dell Precision 7680: obuntu-ai threads list --json returned live multi-thread coding sessions on Precision 7680. |
| AI | AI threads that start sub-threads | Tested | 2026-12-17 on Obuntu test VM: In the test VM, delegated child sub-threads linked accurately under their parent and archived together on settle, and ai.tasks.orchestra_tests passed 35/35. |
| AI | Import sessions from other AI tools | Tested | 2026-12-17 on Dell Precision 7680: obuntu-ai threads import --from claude --list discovered a synthetic session and --id imported it cleanly into threads list. |
| AI | Ask AI about a problem | Tested | 2026-12-17 on Dell Precision 7680: obuntu-ai explain --preview built a local redacted diagnostic pack (redacting API keys, passwords, emails, IPs, and active Path.home() to ~) with zero cloud send (plus 65 doctor_tests and explain_tests). |
| AI | Grok and OpenAI in AI threads | Tested | 2026-12-17 on Dell Precision 7680: obuntu-ai threads providers registered both grok-sub and openai backends with clear readiness status and Grok import source discovery. |
| AI | AI Hub as a normal window | Tested | 2026-12-17 on Obuntu test VM: In the test VM, obuntu-ai panel opened the AI Hub as a normal desktop window (dev.obuntu.ai) without spawning a terminal. |
| AI | Quota-aware model routing | Tested | 2026-12-17 on Dell Precision 7680: obuntu-ai route-options --json reported active policy, hardware tier, and per-role routing status and recommendations. |
| AI | Local AI coding agent (form) | Tested | 2026-12-17 on Obuntu test VM: In the test VM, obuntu-ai-workspace local opened the native obuntu-form overlay surface and Esc closed it cleanly. |
| AI | AI sandbox (form) | Tested | 2026-12-17 on Obuntu test VM: In the test VM, obuntu-ai-workspace sandbox opened the native obuntu-form overlay surface and Esc closed it cleanly. |
| AI | Pilot: native computer-use for every provider | Tested | 2026-12-17 on Dell Precision 7680: obuntu-computer pilot backends --json reported every provider's native readiness and cloud-screenshot privacy gate cleanly (plus 64 pilot_loop_tests). |
| AI | Pilot panel | Tested | 2026-12-18 on Dell Precision 7680: Verified live on Dell Precision 7680 (PR #132) with the redesigned accessible Pilot panel, alongside test VM verification of qs ipc pilot open displaying the obuntu-pilot-panel layer and closing cleanly on Esc. |
| AI | Pilot background tasks | Tested | 2026-12-17 on Obuntu test VM: In the test VM, obuntu-task displayed the top-bar QuickPanel task chip (state running) without stealing keyboard focus from the active window and cleared cleanly on completion. |
| AI | One owner at a time for computer control | Tested | 2026-12-17 on Dell Precision 7680: obuntu-computer control status reported clean ownership state, pilot_loop_tests passed 64/64, and agentd_tests passed 37/37. |
| AI | Pilot uses your apps first | Tested | 2026-12-17 on Obuntu test VM: In the test VM, obuntu-computer open-app Thunar launched a real Thunar window (class=thunar) in 500 ms and closed cleanly (plus apps_tests). |
| AI | OpenWhispr starts at login | Tested | 2026-12-17 on Obuntu test VM: In the test VM, obuntu-voice set openwhispr_autostart toggled voice.json cleanly, obuntu-dictate autostart exited 0 both ways, and Hyprland exec-once wiring was present. |
| AI | Agent API: AI reads and changes settings directly | Tested | 2026-12-17 on Dell Precision 7680: agent_api_tests passed 42/42 checks and obuntu-agent-layer status reported live agentd state cleanly. |
| AI | Pilot plans long tasks | Tested | 2026-12-17 on Dell Precision 7680: computer/planner_tests.py passed 26/26 checks and pilot status reported active planning configuration. |
| AI | Instant request router (local) | Tested | 2026-12-17 on Dell Precision 7680: obuntu-s1 classified real commands locally on CPU in 7.6 ms ('open terminal' -> act p=0.9996, 'turn up the volume' -> os.volume_step p=0.9946). |
| AI | Obuntu screen-reading model (local) | Tested | 2026-12-17 on Dell Precision 7680: Ran obuntu-computer vision status and vision read on CPU (562 ms) with obuntu-screen-det-v1.onnx and obuntu-ocr-rec-v1.onnx, detecting and reading UI controls from a real Obuntu panel screenshot locally with no GPU or network. |
| AI | Obuntu Pilot model (local) | Tested | 2026-12-17 on Dell Precision 7680: obuntu-computer pilot-model status auto-discovered the exported obuntu-actor-Q8_0.gguf (1749 MiB, valid GGUF) and mmproj-f16.gguf (781 MiB) plus obuntu-s2-Q4_K_M.gguf, generated the loopback-only llama-server command, and passed all local_models_tests. |
| AI | Agent layer (optional, off by default) | Tested | 2026-12-17 on Dell Precision 7680: agent_layer_tests passed 10/10 checks and obuntu-agent-layer status reported cleanly. |
| AI | Agents can see Obuntu's own panels | Tested | 2026-12-16 on Obuntu test VM: In the test VM an agent found the AI Hub model search box among 65 Obuntu controls, clicked it at the reported position, typed a query and read it back; the approval card was never listed. With an app window active under the AI Hub, the agent's Ctrl+A and Backspace cleared the Hub search box and no key reached the app; after the Hub closed, its keys were refused. |
| AI | Computer use keeps your clipboard and other windows private | Tested | 2026-12-24 on Dell Precision 7680: On the laptop, with text on the clipboard and several apps open, the agent's view showed "has text (contents not shared)", only the app names of other windows, an email address removed from the focused window's title, and Wi-Fi without the network's name. |
| AI | Approval cards and the control pill stay truthful | Tested | 2026-12-16 on Obuntu test VM: In the test VM: two sessions asking at once got one card each in turn with the right answers; killing a requester removed its card; an agent's pill went idle 6 s after its last action and right after its process was killed; three agent Escape presses did not stop the session while a real Esc Esc did. |
| AI | AI agent access: ask once, remember or always ask | Tested | 2026-12-17 on Dell Precision 7680: obuntu-computer grants list confirmed default ask-before-access state and grants_tests passed 39/39. |
| AI | Private passwords for AI agents | Tested | 2026-12-17 on Obuntu test VM: In the test VM (secret_e2e 29/29), one-use private password references typed directly via the isolated broker and Pilot's path, expired after timeout, enforced allow-listed commands, and never leaked into files, argv, env, or clipboard. |
| AI | Frugal AI token use | Tested | 2026-12-17 on Dell Precision 7680: perception_tests passed 30/30 compact AT-SPI/monitor/window formatting checks for frugal token usage. |
| AI | Decision model first, AI second | Tested | 2026-12-17 on Dell Precision 7680: obuntu-computer bench executed the 5-task harness cleanly without paid API calls and planner_tests passed 26/26. |
| AI | Help train Obuntu's model (opt-in) | Tested | 2026-12-17 on Dell Precision 7680: obuntu-computer training defaults to off (0 sessions) and toggles on/off cleanly under isolated HOME without capturing screenshots, titles, or clipboard. |
| AI | Co-Pilot mouse-free MCP mode & active HUD | Tested | 2026-12-18 on Dell Precision 7680: Verified live on Dell Precision 7680 (PR #135) alongside unit tests and obuntu-mcp --self-test --computer (9 read-only + 22 gated computer-control tools) covering Co-Pilot mouse-free MCP mode, Pause/Resume HUD, and deliberate mouse-yank override. |
| Voice | Local Whisper voice transcription | Tested | 2026-12-16 on Dell Precision 7680: Transcription is word-perfect on a public test recording. Whisper models run on the RTX 2000 Ada GPU with CPU fallback; the faster Ribbon model the model finder picks runs on the CPU by design (about 50x real time), leaving the GPU free. |
| Voice | Microphone level fix (Realtek ALC289) | Tested | 2026-12-15 on Dell Precision 7680: Microphone level fix applied; the internal microphone records at a usable level. |
| Voice | Live dictation into apps (Alt+Space) | Tested | 2026-12-17 on Dell Precision 7680: voice.voice_tests and obuntu-voice test-file verified local Ribbon 1 speech transcription, phrase handling, and password-field safety on the Precision 7680. |
| Voice | Voice Computer Pilot | Tested | 2026-12-17 on Dell Precision 7680: obuntu-voice self-test (61/61 + 32/32 held-out) and voice.voice_tests verified voice-to-Pilot routing and safety/approval gating. |
| Voice | OpenWhispr dictation | Tested | 2026-12-17 on Dell Precision 7680: obuntu-voice test-file loaded OpenWhispr Ribbon 1 locally on CPU and transcribed WAV audio in 0.2 s with S1 command routing. |
| Voice | Voice model finder (dictation, cleanup, assistant) | Tested | 2026-12-17 on Dell Precision 7680: obuntu-voice-models recommend picked Ribbon 1 (CPU), Text Edit 2B (Vulkan GPU), and Qwen3.5 4B (Vulkan GPU) with memory budgets matching the 8 GB RTX 2000 Ada. |
| Voice | Voice knows when you have finished speaking | Tested | 2026-12-17 on Dell Precision 7680: voice.turn endpointing and obuntu-voice status --json verified on Precision 7680 with live openwhispr-ribbon-1 and S1 models installed. |
| Voice | Talk over the assistant, other sound turned down | Tested | 2026-12-17 on Dell Precision 7680: voice.duck.list_streams() queried live PipeWire 1.6.2 via pactl cleanly on Precision 7680 alongside 10/10 voice.duck_tests. |
| Voice | Spoken replies | Tested | 2026-12-17 on Dell Precision 7680: obuntu-voice voices enumerated the installed Kokoro local TTS voices (af_heart, af_bella, am_michael, and others) cleanly alongside voice unit tests. 2026-12-23: Pokka Mini downloaded (44 pinned files), its runtime installed and it spoke at 12x real time on 4 CPU threads through the installed voice code, first in a throwaway VM and then on the laptop. Against Kokoro on 16 sentences: UTMOS22 4.10 vs 3.88, WER 0.5% vs 7.1%, first audio 80 ms vs 3.1 s, so it is now the default. |
| Voice | Parakeet speech to text (NVIDIA, permissive licence) | Tested | 2026-12-24 on Dell Precision 7680: On the laptop, the model was downloaded through obuntu-voice-models and wrote down three recorded sentences on the processor, word for word except "Ubuntu" for "Obuntu". |
| Voice | Voice corner indicator | Tested | 2026-12-17 on Obuntu test VM: tests/qml-smoke-voice.sh verified the DictateHud corner indicator pill states cleanly on Quickshell. |
| Voice | GPU placement for voice models | Tested | 2026-12-17 on Dell Precision 7680: obuntu-voice-models accel placed dictation on CPU (8 threads) and cleanup/assistant models on NVIDIA Vulkan1 (-ngl 999) cleanly. |
| Voice | Obuntu Voice: one key to dictate or command | Tested | 2026-12-17 on Dell Precision 7680: obuntu-voice self-test passed 61/61 router + 32/32 held-out + VAD/wake/battery/store/cleanup checks and test-file ran local Ribbon 1 transcription and routing. |
| Voice | Hands-free "Hey Obuntu" | Tested | 2026-12-17 on Obuntu test VM: In the test VM, obuntu-voice always-on defaulted to off, toggled on with honest status when no speech model was loaded, and turned off cleanly without hanging. |
| Voice | Voice history, dictionary and settings | Tested | 2026-12-17 on Dell Precision 7680: obuntu-voice history listed recent dictation/command transcripts and obuntu-voice dictionary list returned custom vocabulary JSON cleanly. |
| Voice | Obuntu voice command model | Tested | 2026-12-17 on Dell Precision 7680: obuntu-voice route classified and dispatched real voice commands ('open terminal', 'turn on night light') locally via the S1 command model. |
| Voice | Train Obuntu on my voice | Tested | 2026-12-17 on Dell Precision 7680: voice.profiles_tests passed all voice-profile enrolment, tuning, and permission checks alongside obuntu-voice profile CLI. |
| Voice | Voice profiles: Obuntu knows who is speaking | Tested | 2026-12-17 on Dell Precision 7680: obuntu-voice profile list loaded the local WeSpeaker CAM++ (VoxCeleb2) ONNX speaker recognition backend cleanly. |
| Voice | One-key voice (auto type vs act) | Tested | 2026-12-17 on Obuntu test VM: In the test VM (onekey_e2e 23/23), one-key voice typed plain words into text boxes, respected forced type/edit phrases, blocked password boxes, routed clear commands and ambiguous requests to Pilot, and handled 'no, do it' / 'no, type it' cleanly. |
| Networking | Several VPNs at once | Tested | 2026-12-24 on Dell Precision 7680: On the laptop, two WireGuard VPNs were switched on together in the Network panel: both networks answered, a name in each was looked up in the right VPN, the default route stayed as it was, and a third VPN using the same addresses asked before connecting. |
| Networking | Tailscale install from the panel | Tested | 2026-12-15 on Dell Precision 7680: Tailscale installs from the panel. |
| Networking | Tailscale exit nodes and remote dev mode | Tested | 2026-12-17 on Dell Precision 7680: obuntu-remote status detected AC power, live Tailscale mesh, active apps, CE+ screen lock enforcement, and loopback ports alongside obuntu-tailscale exit-node/status commands. |
| Networking | Several Tailscale accounts | Experimental | Not tested end to end yet. |
| Networking | Share (Taildrop, AirDrop-style) | Tested | 2026-12-17 on Dell Precision 7680: Verified obuntu-share and obuntu-tailscale Taildrop send/receive peer discovery against the live connected Tailscale mesh. |
| Networking | Wi-Fi power saving & sign-in page | Tested | 2026-12-17 on Dell Precision 7680: obuntu-wifi powersave status reported current power-save state and powersave off --dry-run planned the toggle cleanly. |
| Networking | Connect to server (SMB / SFTP / SSH) | Tested | 2026-12-17 on Dell Precision 7680: tests/test-connect-remote.sh passed 5/5 SMB/SFTP/SSH connection tests. |
| Networking | Remote desktop (Gliff) | Tested | 2026-12-17 on Dell Precision 7680: tests/test-connect-remote.sh verified Gliff peer lookup, --headless command assembly, option-like address refusal, and CLI dry-run alongside scripts/build-gliff-deb.sh syntax check. |
| Networking | WireGuard VPN (import or type in) | Tested | 2026-12-24 on Dell Precision 7680: On the laptop, against a test WireGuard server: imported from a .conf file, switched on in the Network panel, traffic passed, switched off and removed, as a normal user with no password. |
| Networking | OpenVPN import | Tested | 2026-12-24 on Dell Precision 7680: On the laptop, against a test OpenVPN server: a provider-style .ovpn with certificates inside was imported, connected, traffic passed, disconnected and removed as a normal user. A file that keeps out of other traffic took all of it at first; that is fixed, and the default route stayed as it was. |
| Networking | Work VPNs without vendor apps (OpenConnect) | Tested | 2026-12-17 on Dell Precision 7680: obuntu-vpn add-openconnect --dry-run generated a complete org.freedesktop.NetworkManager.openconnect profile (AnyConnect/GP/Fortinet/Pulse/F5/Array) with secure secret flags. |
| Networking | L2TP/IPsec and IKEv2 VPNs | Tested | 2026-12-17 on Dell Precision 7680: L2TP/IPsec with a pre-shared key confirmed working on the Dell Precision 7680 (2026-12-17); IKEv2 (user name + password) connected and passed traffic against a test server in the practice VM. |
| Networking | Network panel with Wi-Fi, VPN, Tailscale and Wired tabs | Tested | 2026-12-24 on Dell Precision 7680: On the laptop, the panel showed its Wi-Fi, VPN, Tailscale and Wired tabs with the live link speed, ping, address and DNS provider, and VPNs were switched on and off in it by mouse. |
| Networking | Connection stats, speed test and DNS provider | Tested | 2026-12-17 on Dell Precision 7680: obuntu-netinfo active reported live Intel Wi-Fi wlp0s20f3 at 540 Mbit with active IP and gateway on Precision 7680. |
| Networking | Network Settings app (no terminal) | Tested | 2026-12-17 on Obuntu test VM: In the test VM, obuntu-network open wifi opened the native obuntu-form settings surface with no terminal and Esc closed it cleanly (rc 0). |
| Networking | Per-network IP, DNS and privacy settings | Tested | 2026-12-17 on Obuntu test VM: In the test VM, obuntu-network status reported active connection IPv4, DNS, and interface details cleanly alongside passing diagnose checks. |
| Networking | Wi-Fi hotspot | Tested | 2026-12-17 on Dell Precision 7680: obuntu-network hotspot status --json and --dry-run warned about single-card Wi-Fi sharing and built a valid NetworkManager D-Bus 802.11 hotspot profile. |
| Networking | System proxy | Tested | 2026-12-17 on Dell Precision 7680: obuntu-network proxy status --json reported current proxy mode and --dry-run planned changes cleanly. |
| Networking | Fix my connection | Tested | 2026-12-17 on Dell Precision 7680: obuntu-network diagnose passed all 6 live connectivity checks (NetworkManager, connection, address, router, DNS, internet). |
| Networking | Wi-Fi join without the password on the command line | Tested | 2026-12-17 on Obuntu test VM: In the test VM, obuntu-network wifi-connect read the password from stdin and kept it completely absent from every process argv snapshot and output. |
| Networking | Phone companion | Tested | 2026-12-17 on Dell Precision 7680: Live obuntu-phone service running on Precision 7680 (tailscale0:47800, local-ca) plus full 44/44 phone_e2e QR+PAM 2FA pairing and prompt verification. |
| Networking | Security and Ask AI on the phone | Experimental | Not tested end to end yet. |
| Networking | Quantum-safe phone passwords | Experimental | Not tested end to end yet. |
| Security | Security Center | Experimental | Not tested end to end yet. |
| Security | Install updates from the Security panel | Tested | 2026-12-15 on Dell Precision 7680: Password prompt appears, progress shows in the panel and updates install. |
| Security | Automatic security updates | Tested | 2026-12-17 on Dell Precision 7680: Live obuntu-instant-update.timer and apt-daily-upgrade.timer active on Precision 7680 with obuntu-diag --json reporting ce_status: PASS. |
| Security | Telemetry-off privacy baseline | Tested | 2026-12-17 on Dell Precision 7680: obuntu-privacy status verified Canonical telemetry, NetworkManager connectivity probes, 6 browser privacy policies, and 17 CLI/SDK opt-outs all blocked. |
| Security | CVE scanning (Trivy + USN + CISA KEV) | Tested | 2026-12-17 on Dell Precision 7680: obuntu-trivy status --json reported deduplicated Trivy + Canonical USN + CISA KEV CVE counts, fixable vs unfixable breakdown, and 14-day CE+ SLA PASS. |
| Security | Test my protection | Experimental | Not tested end to end yet. |
| Security | Optional antivirus & malware protection (ClamAV + rkhunter) | Tested | 2026-12-17 on Dell Precision 7680: obuntu-malware status --json confirmed clean default-off state on Precision 7680 alongside live ClamAV EICAR quarantine/restore and sudo fallback verification. |
| Security | Cyber Essentials Plus and Qualys checks | Tested | 2026-12-17 on Dell Precision 7680: obuntu-diag --json reported CE+ PASS (85%) with Qualys active, and obuntu-qualys-check passed OS, dpkg audit, qualys-cloud-agent 7.5.0-41, and UFW outbound checks. |
| Security | Firewall and hardening defaults | Tested | 2026-12-17 on Dell Precision 7680: ufw, AppArmor (aa-enabled: Yes), and auditd all verified active on the Precision 7680. |
| Security | LUKS2 full-disk encryption | Tested | 2026-12-17 on Dell Precision 7680: Verified live LUKS2-encrypted LVM with ext4 root (nvme1n1p3 crypto_LUKS -> dm_crypt-0 -> ubuntu--vg-ubuntu--lv) and ext4 /boot running on the Precision 7680. |
| Security | RAM-only clipboard with redaction | Tested | 2026-12-17 on Dell Precision 7680: obuntu-clipboard redact --stdin and tests/test-clipboard-redact.sh verified redaction of RSA keys, bare and Bearer JWTs, token=/api_key= secrets, ghp_ tokens, emails, IPv4, and UK NI numbers in place while preserving non-secret text. |
| Security | Btrfs snapshots and rollback (install option) | Tested | 2026-12-16 on Obuntu test VM: Installed encrypted Btrfs in a VM, then: apt snapshots taken, rollback after a restart, booting a snapshot from the boot menu and keeping it all worked; home files untouched. |
| Security | Lock screen always gets the keyboard; AI control pauses while locked | Tested | 2026-12-17 on Obuntu test VM: In the test VM (lock_e2e 32/32), the lock screen always received the keyboard, real keys unlocked it, AI control paused while locked with nothing reaching wtype, idle-lock behaved, and overlays/screensaver never blocked unlock. |
| Security | Camera privacy switch | Tested | 2026-12-16 on Dell Precision 7680: Turning the camera off disconnects the built-in webcam at USB level (no camera devices, no app can open it); turning it on reconnects it. "Keep off after a restart" stayed blocked through a simulated reconnect and came back on cleanly. No kernel module is touched, so Secure Boot is unaffected. |
| Security | Ubuntu Pro security updates | Tested | 2026-12-17 on Dell Precision 7680: pro status --format json reported live Ubuntu Pro attachment and 5 service states cleanly on Ubuntu 26.04.1 LTS. |
| Security | Join Active Directory / Samba AD | Tested | 2026-12-17 on Dell Precision 7680: enterprise.enterprise_tests passed AD/Samba join preflight, domain validation, and SSSD/realmd configuration checks cleanly. |
| Security | Join FreeIPA | Tested | 2026-12-17 on Dell Precision 7680: enterprise.enterprise_tests passed FreeIPA join preflight, hostname/domain checks, and ipa-client configuration generation cleanly. |
| Security | Join an LDAP directory | Tested | 2026-12-17 on Dell Precision 7680: enterprise.enterprise_tests passed LDAP directory preflight, TLS/LDAPS enforcement, and SSSD LDAP configuration checks cleanly. |
| Security | Signed organisation policy | Tested | 2026-12-17 on Dell Precision 7680: Signed a real Ed25519 bundle with obuntu-policy-sign, configured, imported, verified locks (Managed by org), and rolled back cleanly under OBUNTU_POLICY_ROOT (plus 42 policy_tests). |
| Security | Policy from your own HTTPS server | Tested | 2026-12-17 on Dell Precision 7680: Against a local HTTPS server, obuntu-policy sync applied serial 4, refused rollback to serial 2, refused tampered serial 5, and rejected non-HTTPS URLs (plus 89 self-tests). |
| Security | Obuntu Cloud & Enterprise Center web console (obuntu-console) | Tested | 2026-12-17 on Dell Precision 7680: obuntu-cloud npm test passed 53/53 tests covering per-tenant D1, jurisdiction Durable Objects, minisign policy signing and cron renewal, SIEM webhooks, Queues, and console CSP/security checks. |
| Security | Join Obuntu Cloud | Tested | 2026-12-17 on Dell Precision 7680: Verified both OS client (enterprise.cloud_tests) and server (obuntu-cloud 53/53) device enrolment, replay/tamper/revocation protection, allow-listed inventory check-in, and confirmed wipe lifecycle. |
| Security | Permissions by group (roles) | Tested | 2026-12-17 on Obuntu test VM: In the test VM, signed a real Ed25519 [permissions] policy with obuntu-policy-sign and imported it under OBUNTU_POLICY_ROOT, generating mode-0440 50-obuntu-permissions (visudo -cf OK) and 49-obuntu-permissions.rules (node --check OK). |
| Security | Obuntu Cloud administrator roles | Tested | 2026-12-17 on Dell Precision 7680: obuntu-cloud test suite verified server-enforced auditor, helpdesk, admin, and owner roles, OIDC PKCE sign-in, CSRF, tenant isolation, and directory group role refresh. |
| Security | Reach a self-hosted directory through Cloudflare Tunnel | Tested | 2026-12-17 on Dell Precision 7680: directory.directory_tests verified Cloudflare Tunnel configuration, validation, and policy wiring cleanly. |
| Security | Local compliance report | Tested | 2026-12-17 on Dell Precision 7680: obuntu-enterprise compliance --json produced a structured local compliance report across 23 checks with CE+ status and local-only notice. |
| Security | USB storage enforcement | Tested | 2026-12-17 on Dell Precision 7680: Signed USB storage policy generated valid /etc/usbguard/rules.d/ allow/block rules and modprobe fallback plan cleanly under OBUNTU_POLICY_ROOT. |
| Security | Windows Group Policy templates (ADMX) | Tested | 2026-12-17 on Dell Precision 7680: obuntu-policy admx export wrote valid Obuntu.admx and en-US/Obuntu.adml, a real 560-byte Registry.pol converted via import-pol passed policy.validate(), admx verify succeeded, and all 20 admx_tests passed. |
| Security | 802.1X enterprise Wi-Fi policy | Tested | 2026-12-17 on Dell Precision 7680: Signed WPA2/3-Enterprise bundle with a real EC CA wrote mode-0600 obuntu-policy-wifi.nmconnection (PEAP/mschapv2, password-flags=1, no password) and byte-identical CA under OBUNTU_POLICY_ROOT. |
| Security | Local admin password rotation (LAPS) | Tested | 2026-12-17 on Obuntu test VM: In the test VM, created a local admin account, configured and ran obuntu-laps rotate --force, read back the 24-character password from the 0600 vault, confirmed zero plaintext in state.json, and verified the real /etc/shadow yescrypt hash matched via libxcrypt. |
| Security | Obuntu security backports (no Ubuntu Pro needed) | Tested | 2026-12-17 on Dell Precision 7680: /etc/apt/sources.list.d/obuntu-security-backports.sources active and GPG-signed by /etc/apt/keyrings/obuntu-archive-keyring.gpg on Precision 7680. |
| Security | Pro-only fixes report | Tested | 2026-12-17 on Dell Precision 7680: vulnscan pro_only reporting integrated into obuntu-diag --json ran cleanly on the Precision 7680. |
| Security | Automatic security backport pipeline | Tested | 2026-12-17 on Dell Precision 7680: tests/test-security-backports.sh passed all pipeline decision, recipe, pinning, and policy checks cleanly. |
| Security | Partial security backports and hand-ported fixes | Tested | 2026-12-21 on Dell Precision 7680: Unit tests (tools_tests 38, pipeline_tests 37, obvers selftest 16/16). Real drafts against the live index; game-music-emu built in a clean ubuntu:26.04 container (every gate passed, tests none: no test suite), installed on the Precision 7680 with ffmpeg using it, then Ubuntu's package restored. |
| Security | Why a Pro-only fix has no backport yet | Experimental | Not tested end to end yet. |
| Security | Built-in vulnerability self-check | Tested | 2026-12-17 on Dell Precision 7680: obuntu-diag --json ran vulnscan offline across pro_only, uncovered_sources, held, kept_back, old_kernels, and local_debs with zero errors. |
| Security | AppArmor confinement of media and OCR decoders | Tested | 2026-12-17 on Dell Precision 7680: Verified AppArmor enabled and Obuntu confinement profiles installed in /etc/apparmor.d/ for ffmpeg, imv, mpv, tesseract, and tumblerd. |
| Security | One-click Secure Boot | Tested | 2026-12-17 on Dell Precision 7680: obuntu-secureboot status confirmed UEFI Secure Boot On with Canonical-signed NVIDIA kernel modules and zero unsigned DKMS drivers. |
| Security | Obuntu Directory | Tested | 2026-12-17 on Obuntu test VM: Two-VM Samba AD DC + Ubuntu 26.04 client end-to-end proof passed 46/46 checks (DC setup, wait_signins, Obuntu Joiners delegation, realm join, online and offline SSSD PAM login, signed default and group policy enforcement, tamper rejection, password reset, disable/re-enable, and backup/restore) plus 77/77 directory and enterprise unit tests. |
| Security | Enterprise Center desktop app | Tested | 2026-12-17 on Obuntu test VM: In the test VM, obuntu-enterprise-center opened its normal desktop window (dev.obuntu.enterprise) and sections --json succeeded cleanly (plus qml-smoke-enterprise and center_tests). |
| Security | Clipboard overlay with OCR privacy shield & Taildrop | Tested | 2026-12-18 on Dell Precision 7680: Verified live on Dell Precision 7680 (PR #125) alongside unit and QML smoke tests covering offline Tesseract OCR secret/Luhn detection, 45s ephemeral TTL auto-purge, Privacy Shield masking, and RAM-only Taildrop clipboard sharing. |
| Security | RAM-only screenshots by default | Tested | 2026-12-18 on Dell Precision 7680: Verified live on Dell Precision 7680 (PR #127) alongside unit tests confirming zero PNGs are written to disk by default until Save to Pictures is explicitly chosen. |
| Security | Post-Quantum Cryptography & Kernel 7.0 hardening | Tested | 2026-12-18 on Dell Precision 7680: Verified live on Dell Precision 7680 (PRs #128, #130, #131) alongside unit tests covering OpenSSL 3.5 ML-KEM TLS 1.3, OpenSSH 10.2 ML-KEM, obuntu-crypto ML-KEM-768/ML-DSA-65/SLH-DSA, ML-KEM WireGuard PSK exchange, LUKS2 512-bit XTS audit, crashkernel=0, and iommu.strict=0. |
| Install | Guided ISO installer | Tested | 2026-12-17 on Dell Precision 7680: tests/test-installer.sh passed all 41 checks covering encrypted install, Btrfs, typo'd password, Wi-Fi, antivirus, and app sets. |
| Install | Offline install | Tested | 2026-12-17 on Obuntu test VM: In the test VM under unshare --net (zero network), signed local APT update passed with gpgv Good signature; on return online, obuntu-finish-install deferred safely across a dpkg lock then installed the queued package, emptied /var/lib/obuntu/pending-packages, and exited 0 alongside 58/58 tests/test-installer.sh checks. |
| Install | Small download (netinstall ISO) | Tested | 2026-12-22 on Obuntu test VM: The ISO's own boot menu opened the text installer in the test VM. A full online install then downloaded the desktop and all ten firmware packages the image leaves out, started to the sign-in screen, and signed in to a working desktop with no failed system services. Wi-Fi, ARM64 and real graphics cards not tested. |
| Install | Obuntu without a desktop | Tested | 2026-12-22 on Obuntu test VM: Installed from the ISO in the test VM with and without internet: no desktop packages, snaps or failed services; network up; firewall, fail2ban, AppArmor and auditd running. Signed in over SSH with a password; an address that kept guessing wrong was blocked and could sign in again after an unban. ARM64, Wi-Fi and disk encryption not tested on this edition. |
| Install | Install alongside Windows (dual boot) | Experimental | Not tested end to end yet. |
| Install | Convert an existing Ubuntu 26.04 install | Tested | 2026-12-17 on Obuntu test VM: In the test VM, obuntu-customize.sh --defaults --local-repo /var/lib/obuntu/local-repo completed cleanly on a single pass (exit 0) even with a locally modified dpkg conffile, preserving genuine Ubuntu 26.04 /etc/os-release, clean dpkg --audit, obuntu-workstation installed, active ufw, and 5/5 obuntu-privacy blocks. |
| Install | Repair script | Tested | 2026-12-17 on Obuntu test VM: In the test VM, sudo bash scripts/obuntu-repair.sh --check --offline ran cleanly and accurately reported missing desktop packages on the base image. |
| Install | Try apps (macOS, Windows, Linux) | Tested | 2026-12-17 on Dell Precision 7680: scripts/try-obuntu.sh (Linux KVM) passed syntax check, --help, and --dry-run (arch=amd64, qemu-system-x86_64, 4096 MB) with SHA-256 verification enforced in try-obuntu.sh and try-obuntu.ps1; macOS Apple Silicon app is tracked separately as Experimental. |
| Install | Try Obuntu for macOS (Apple Silicon) | Experimental | Not tested end to end yet. |
| Install | Browser preview | Tested | 2026-12-17 on Dell Precision 7680: Booted https://obuntu.dev/try/?boot=1 in Chrome (WebGL2): unkernel.wasm (5.04 MB) loaded, streamed the desktop image via HTTP 206 range requests, initialised virglrenderer (wasm) in 0.61 s, dismissed the boot overlay, and rendered the live desktop canvas with zero exceptions in 59 s. |
| Install | Use whole disk | Tested | 2026-12-17 on Dell Precision 7680: Verified whole-disk encrypted guided install flow in tests/test-installer.sh (41/41 checks passed). |
| Install | Choose apps while installing | Tested | 2026-12-16 on Obuntu test VM: Bare + Firefox + Office chosen through the installer's answers installed exactly those, with Firefox as the default browser. |
| Install | Lean Bare install | Tested | 2026-12-16 on Obuntu test VM: A Bare install in the practice VM had Hyprland, the shell, the default file manager, Ghostty and the security baseline, and none of the optional apps; installer file-manager choice (Flea default / Thunar optional) verified by test-installer.sh and test-flea-integration.sh. |
| Install | Installs finish fully up to date | Tested | 2026-12-16 on Obuntu test VM: A fresh online install in the practice VM finished with no package left to upgrade. |
| System | System locale and UTF-8 | Tested | 2026-12-15 on Dell Precision 7680: The session runs with the system locale and UTF-8. |
| System | Signed Obuntu APT packages | Tested | 2026-12-17 on Dell Precision 7680: apt-cache policy obuntu-workstation confirmed GPG-signed https://obuntu.dev resolute/main amd64 (26.04.1+r491~26.04) verified by /etc/apt/keyrings/obuntu-archive-keyring.gpg. |
| System | Hibernate | Tested | 2026-12-17 on Dell Precision 7680: obuntu-hibernate status inspected 62 GB RAM, swap size, ext4 root UUID, NVIDIA hibernate services, and Secure Boot integrity lockdown, accurately explaining why hibernation is blocked. |
| System | Graphics mode switch | Tested | 2026-12-17 on Dell Precision 7680: obuntu-gpu-mode status accurately reported hybrid mode (NVIDIA on demand) with the NVIDIA driver loaded. |
| System | Regional formats | Tested | 2026-12-17 on Dell Precision 7680: obuntu-formats status reported active LC_* settings and set LC_TIME=de_DE.UTF-8 --dry-run planned the change cleanly without modifying the system. |
| System | Kernel & update channel | Tested | 2026-12-17 on Dell Precision 7680: obuntu-kernel status reported the running kernel, series, and update channel, and generic --dry-run accurately detected the current series. |
| System | Per-user upgrade steps | Tested | 2026-12-17 on Dell Precision 7680: obuntu-migrate listed pending steps idempotently, ran synthetic steps once each without repeating, and stopped/retried cleanly on failure. |
| System | Hardware quirk table | Tested | 2026-12-17 on Dell Precision 7680: obuntu-hardware-tune matched dell-precision-7680, detected hybrid P/E cores, Intel+NVIDIA GPUs, TPM 2.0, Thunderbolt, NVMe TRIM, 90% battery cap, and its LLM profile. |
| System | Updates for everything | Tested | 2026-12-17 on Obuntu test VM: In the test VM, obuntu-update --status exited 0 and reported pending upgradable packages cleanly. |
| System | Graphics acceleration page | Tested | 2026-12-17 on Dell Precision 7680: VA-API 1.23 (Intel iHD 26.1.2 on Wayland), Vulkan, and CUDA hardware acceleration all detected and verified active. |
| System | Shared GPU detection | Tested | 2026-12-17 on Dell Precision 7680: system/gpu_detect.py detected both Intel Raptor Lake-S UHD (/dev/dri/renderD128, iHD VA-API) and NVIDIA RTX 2000 Ada (8188 MB, /dev/dri/renderD129, CUDA and Vulkan). |
| System | Cooling control (fans and thermal mode) | Tested | 2026-12-17 on Dell Precision 7680: obuntu-cooling status reads live Dell dell-wmi-sysman BIOS ThermalManagement (cool), CPU/skin temperatures, and both fan RPMs cleanly. |
| System | Cool background AI work (Light / Normal / Full) | Tested | 2026-12-17 on Dell Precision 7680: obuntu-cooling exposes Light (25%), Normal (50% / 1400% quota) and Full (100%) background work limits live on the 28-thread Precision 7680. |
| System | Obuntu Doctor | Tested | 2026-12-17 on Dell Precision 7680: Live native Rust /usr/bin/obuntu-doctor daemon running on Precision 7680: obuntu-doctor status --json and list --json reported live crash/problem tracking cleanly alongside 93 cargo tests. |
| System | Repeatable speed tests | Experimental | Not tested end to end yet. |
| System | Real memory accounting & 3-tier AI model headroom | Tested | 2026-12-18 on Dell Precision 7680: Verified live on Dell Precision 7680 (PR #124) alongside unit tests covering obuntu-mem, obuntu-llm memory, kswapd watermark separation, ZRAM savings, cgroup buckets, and D3cold battery safety. |
| Developer | Dev tools | Tested | 2026-12-17 on Dell Precision 7680: obuntu-sync export + inspect round-tripped an encrypted backup archive and obuntu-scaffold service scaffolded cleanly on Precision 7680. |
| Developer | SSH keys on GitHub | Tested | 2026-12-17 on Dell Precision 7680: obuntu-ssh-github list ran cleanly against live GitHub authentication via gh with upload/list/remove CLI and native form support. |
| Developer | Test databases | Tested | 2026-12-17 on Dell Precision 7680: obuntu-dev db supports all 9 local containers (Postgres, MySQL, MariaDB, MongoDB, Redis, Valkey, Elasticsearch, OpenSearch, ClickHouse) bound to 127.0.0.1 only with --dry-run and rootless Podman/uidmap prerequisite checks. |
| Developer | Language runtimes | Tested | 2026-12-17 on Dell Precision 7680: obuntu-dev stacks reported installed language runtimes accurately and obuntu-install-item ships mise-backed Ruby/Rails, Node, Bun, Deno, Elixir/Phoenix, Zig, OCaml, Clojure, Scala, Kotlin, and PHP/Laravel installs. |
| Developer | Obuntu model training data and eval tools | Tested | 2026-12-17 on Dell Precision 7680: Dataset generation, decontamination, and eval scripts in obuntu-ai/tools/datasets/ ran end-to-end to build and evaluate S1, S2, OCR, Screen Detector, and Actor v0.2. |
| Developer | Throwaway VM for screen training data | Tested | 2026-12-17 on Dell Precision 7680: tools/vm/tests/test_obuntu_vm.py passed 35/35 isolation checks and live throwaway QEMU/KVM clones booted, synced overlays, ran Hyprland E2E captures, and destroyed cleanly. |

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
| Small download, Intel / AMD | `obuntu-netinstall-26.04.1-amd64.iso` |
| Small download, ARM (not tested yet) | `obuntu-netinstall-26.04.1-arm64.iso` |
| No desktop, Intel / AMD | `obuntu-server-26.04.1-amd64.iso` |
| No desktop, ARM (not tested yet) | `obuntu-server-26.04.1-arm64.iso` |

Pick **Install Obuntu** in the boot menu and the guided installer opens full screen: keyboard, time zone, Wi-Fi, your account, which drive, encryption (LUKS2, unlocked with your password), filesystem (default ext4 on LVM, or optional **Btrfs with snapshots**), and apps (Flea default or Thunar, browser, add-ons). By default it erases the whole chosen drive, including old partitions, LVM, LUKS and other operating systems, after you type `ERASE`, then installs Obuntu and restarts when done. It works without an internet connection (packages come from the ISO's signed offline pool; Zen, Brave and extra GPU drivers are queued until you're online). Both guided and offline install are tracked as `Tested` in [Feature status](#feature-status) above.

**Small download:** the `obuntu-netinstall` ISO installs the same desktop from less than half the download. It has a text installer only, and it needs the internet while it installs, because the desktop comes from Ubuntu and Obuntu as it goes. The other ISOs install without internet.

**No desktop:** the `obuntu-server` ISO installs the same Ubuntu base, encryption, updates, firewall, privacy settings and command-line tools, without Hyprland or anything graphical. Its text installer asks whether to turn on remote sign-in (SSH). With encryption on, every restart waits for your password at the machine's own keyboard, so choose no encryption for a machine you can't reach. Adding the desktop to it later hasn't been tested, so pick the normal ISO if you may want one.

**Keep Windows (dual boot, experimental):** in Windows, turn off Fast Startup (Control Panel › Power Options), open Disk Management, shrink `C:` by 40 GB or more and leave the space unallocated. Then boot the ISO, start the guided installer, pick the drive and choose **Install alongside**. Nothing on the drive is erased or resized: Obuntu goes into the free space (ext4 on LVM, encrypted if you want), shares the EFI partition and adds Windows to the boot menu. It needs UEFI and a GPT drive, which every PC that came with Windows 11 has. Save Windows' BitLocker recovery key first ([aka.ms/myrecoverykey](https://aka.ms/myrecoverykey)): Windows may ask for it, possibly each time you start it from the boot menu. **Restart into Windows** in Obuntu's power menu starts it directly instead. For any other layout, pick **Install Obuntu (classic Ubuntu installer)** and partition by hand.

### Convert an existing Ubuntu 26.04 machine

Adds Obuntu's GPG-signed APT repo and installs `obuntu-workstation` (`obuntu-core`, `obuntu-desktop`, `obuntu-security`, `obuntu-ai`, `obuntu-doctor`, `obuntu-flea`, `quickshell`, `waypilot-core`) so `sudo apt upgrade` keeps Obuntu updated cleanly. Your files, browsers, snaps and Ubuntu identity stay untouched. By default it also removes GNOME/XFCE, LibreOffice, Thunderbird, Rhythmbox, Nautilus, apport, whoopsie and multipath-tools; the interactive picker lets you choose. Interactive picker by default, or pass `--defaults` for unattended setup:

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
| `rust/` | Native Rust packages: `obuntu-doctor`, `waypilot-core`, `obuntu-s1`, `obuntu-ai-studio`, `obuntu-ai-core` |
| `iso/` | Autoinstall and GRUB setup for the bootable images |
| `scripts/` | Build scripts for `obuntu-*`, `obuntu-flea`, Quickshell, `waypilot-core`, signed APT repo, ISOs, native Try runners, site and overlay |
| `site/` | Project website, share card maker (`site/share/`) and in-browser desktop (`site/try/`) powered by [unkernel](https://github.com/pithings/unkernel) |
| `tools/vm/` | Isolated headless QEMU/KVM practice VM and end-to-end test drivers |
| `tests/` | `tests/run-unit-tests.sh` runs every unit suite, the stand-in shell tests and the feature-status check; package, scaffold and ISO verification |
| `docs/` | Architecture and feature reference ([features](docs/ARCHITECTURE-AND-FEATURES.md), [Omarchy comparison](docs/OMARCHY-PARITY.md), [Obuntu Doctor](docs/OBUNTU-DOCTOR.md), [Obuntu Directory](docs/OBUNTU-DIRECTORY.md), [Obuntu Cloud](docs/OBUNTU-CLOUD.md), [organisation join and policy](docs/ENTERPRISE.md), [agent layer](docs/agent-layer.md), [AI threads API](docs/AI-THREADS-API.md), [models plan](docs/OBUNTU-MODELS-PLAN.md)) |

Companion repositories (optional; Obuntu works 100% standalone): [`obuntu-os/obuntu-ai`](https://github.com/obuntu-os/obuntu-ai) (model dataset generators, Gym, training code, model cards and optional `obuntu-ai-*` model `.deb` packages) and [`obuntu-os/obuntu-cloud`](https://github.com/obuntu-os/obuntu-cloud) (optional Enterprise Center web console and self-hosted `obuntu-console` server).

---

## Disclaimer & Trademarks

Obuntu is an independent, unofficial community project. It is not affiliated with, sponsored by, or endorsed by Canonical Ltd, Ubuntu, Hyprland, Aqua Security (Trivy), or any other company, vendor, or project mentioned in this repository. All product names, logos, and trademarks belong to their respective owners.
