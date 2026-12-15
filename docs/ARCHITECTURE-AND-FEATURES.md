# Obuntu Architecture & Feature Matrix (Official Ubuntu 26.04.1 LTS)

All system packages come straight from **official Canonical Ubuntu 26.04 LTS repositories** (except `quickshell` and `waypilot-core`, both built cleanly against official Ubuntu 26.04 LTS and shipped via Obuntu's GPG-signed multi-arch APT repository). Legacy GNOME and XFCE desktop sessions are completely stripped and APT-pinned out, while Obuntu's desktop, security, privacy, and local AI tooling live cleanly under `/usr/local/bin/`, `/usr/share/obuntu/`, and `/etc/obuntu/`.

Status labels (Tested / Experimental / Not available yet) for each user-facing feature are in [Feature status](#feature-status) below; anything not listed there as Tested should be treated as Experimental.

| Area | Obuntu Implementation | Source |
|---|---|---|
| Base OS | Official **Ubuntu 26.04.1 LTS** (full desktop drivers/NVIDIA/AMD/Intel/Wi-Fi, **GNOME & XFCE stripped and APT-pinned out**, `/etc/os-release` untouched for Qualys) | Official Ubuntu 26.04.1 ISO |
| Package Management | Official Ubuntu `apt` + approved signed catalogue (`obuntu-pkg`) | Official Ubuntu APT |
| Security Patching | **Direct upstream Ubuntu `resolute-security` & `resolute-updates`** + `unattended-upgrade` every 4 hours (systemd timer with catch-up) + `fwupd` firmware via `obuntu-update` + daily CI signed `quickshell` & `waypilot-core` APT repo | Official Ubuntu APT + GitHub Pages |
| Boot & Disk | Official Ubuntu **signed GRUB2 + UEFI Secure Boot shim + LUKS2 FDE on LVM + ext4** (guided install). Btrfs/Snapper bootable GRUB rollback is **not available**: the 26.04 installer has no guided Btrfs layout | Official Ubuntu Boot Chain |
| Compositor | Official Ubuntu `hyprland` (dwindle/master/floating/grouped/scratchpad/10 workspaces + keep-awake special workspace) | Official Ubuntu + `/usr/share/obuntu/hypr/` |
| Shell, Top Bar & Dock | **Quickshell `v0.3.2`** (`quickshell_*.deb`) + 24px `TopBar` with drop-down panels (Sound, Network, Bluetooth, Battery & power, Performance, Security, Session, Calendar), 36px `Dock` (pinned + running apps, minimise/restore), optional window title bars, `MenuOverlay`, `AiOverlay` + Waybar/Fuzzel/Mako fallback | Signed `quickshell` APT + `/usr/share/obuntu/quickshell/` |
| Login Manager | Official Ubuntu **`greetd`** on VT 1 with the **Obuntu graphical greeter** (Quickshell in a keybind-free Hyprland, themed with each user's Obuntu theme + wallpaper; automatic `tuigreet` fallback) (zero GDM3/LightDM) + headless `gnome-keyring` PAM unlock. Broken installs: `scripts/obuntu-repair.sh` | Official Ubuntu + `/usr/share/obuntu/greetd/`, `/usr/share/obuntu/greeter/` |
| Command Palette (`Super+Space`) | Unified `Go...` tree (`Apps`, `Appearance`, `Trigger`, `Setup`, `Install`, `Remove`, `Update`, `Learn`, `System`) + `=calc`, `/files`, `?ai`, `!cmd` | `/usr/share/obuntu/menu/obuntu-menu.json` |
| Quick Actions (`Super+Ctrl+Alt+Space`) | `obuntu-quick-actions` + direct `Super+Ctrl+Alt+*` hotkeys | `/usr/local/bin/obuntu-quick-actions` |
| Tailscale & Taildrop | Full Tailscale signed Ubuntu APT setup, connect/disconnect, exit nodes, Taildrop send & receive | `/usr/local/bin/obuntu-tailscale`, `obuntu-share` |
| Setup & Power Hub | `Setup...` (`Defaults`, `Performance`, `Plugins`, `Security`, `Privacy`, `Git`, `Config`, `Keyboard`, `Input`, `Region`, `Network`) + `obuntu-power` + `obuntu-awake` | `/usr/local/bin/obuntu-setup`, `obuntu-power`, `obuntu-awake` |
| Security & Trivy Hub | `CE+ Audit`, `AI Security Diag`, `Evidence Export`, `Qualys`, `Trivy CVE Scanner & HTML Dashboard` (on demand, 0 MB idle RAM; counts unique CVEs as fixable vs total), `Install updates` (graphical password prompt), `SSH`, `Fingerprint`, `FIDO2`, `Secure Boot & LUKS2`, `TPM2 PCR 0+7`, `UFW`, `AppArmor & Auditd`, `Passwordless Sudo/Login`, `USB Policy` | `/usr/local/bin/obuntu-security`, `obuntu-trivy` |
| Privacy & Zero Telemetry | Canonical crash/usage packages pinned out, `motd-news` & `connectivity-check` off, managed browser policies (Brave/Firefox/Chromium/Chrome/Edge/Vivaldi), 17 CLI/SDK opt-outs + explicit warning gate | `/usr/local/bin/obuntu-privacy` |
| Shortcut Reference (`Super+K`) | Dynamically parsed from `bindings.conf` + `~/.config/hypr/user.conf` | `/usr/local/bin/obuntu-hotkeys` |
| Theme & Cursor Engine | Single-source TOML engine with **25 coordinated themes** (10 with custom Obuntu wallpapers), live hot-reload, wallpaper generator, and custom dark/light open-tip droplet cursors | `/usr/local/bin/obuntu-theme-set`, `obuntu-cursor` |
| Terminal & Shell | Official Ubuntu **Foot** (default) + **Ghostty**, Bash, Starship, Tmux, Zoxide, Fzf, Ripgrep, `fd`/`bat` shims, Eza, Btop, Fastfetch, Direnv | Official Ubuntu + `/usr/share/obuntu/` |
| Capture, Recording, OCR & QR | Official Ubuntu Grim + Slurp + `wf-recorder` + Hyprpicker + local Tesseract OCR + `zbarimg` QR scan + CE+ capture purge | Official Ubuntu + `/usr/local/bin/obuntu-capture` |
| Clipboard | Official Ubuntu `wl-clipboard` + `cliphist` (RAM-only + one-key wipe) | Official Ubuntu + `/usr/local/bin/obuntu-clipboard` |
| AI Hub, Subscriptions, APIs & Computer Control | Universal `obuntu-ai` (local Ollama / llama-server + direct APIs: Anthropic, OpenAI, Gemini, OpenRouter, OpenCode Zen, xAI, Groq, DeepSeek, Mistral, Fireworks, Together + OAuth subscription CLIs: Antigravity `agy`, Claude Code, Codex, Gemini CLI, OpenCode, Cursor, Kiro, Pi, Copilot; keyring-encrypted keys, task routing, Quickshell AI Hub `Super+Ctrl+X`), model-agnostic `obuntu-computer` accelerated by zero-unsafe Rust **`waypilot-core`** (`waypilot-core_*.deb`: async pipelined `zbus` AT-SPI2 tree walks & actions, native `zwlr_virtual_pointer_v1` drag that releases the button when the drag ends (Rust `Drop`) & live Hyprland takeover detection, PNG dHash & atomic password blackout, `flock`-serialized Double-Escape abort; full Python/bash fallback when absent), loopback Chrome DevTools Protocol DOM/tabs bridge, local OCR + Set-of-Mark + visual grounder assist, curated hardware-tiered open-source computer-use model picker (`obuntu-computer models --pick` for Ollama `qwen3-vl`/`qwen3`/`qwen2.5vl` + verified HuggingFace `mmproj` GGUFs `GUI-Owl-1.5`, `Microsoft Fara-7B`, `UI-TARS-1.5-7B`, `MAI-UI`, `Holo2`), deterministic 1-step app/system recipes, user-recorded & saved semantic macro replay, strict per-step `element_id` GBNF enum, semantic delta coaching, closest-match hints, 1-step page reader, 5-case offline model benchmark `bench`, transparent Quickshell live HUD, physical mouse takeover, Double-Escape abort, sensitive-action approval gate, Visual Co-Pilot Guide mode, OpenWhisper voice mode, `obuntu-mcp` (read-only + `--computer` with 17 tools), offline Bubblewrap `obuntu-ai-sandbox`, 9 agent skills | Signed `waypilot-core` APT + `/usr/local/bin/obuntu-ai*`, `obuntu-computer*`, `obuntu-dictate`, `obuntu-mcp` |
| Web Apps | Isolated browser profiles & desktop entries for work and AI apps, with their own icons matched to windows in the dock | `/usr/local/bin/obuntu-webapp` |
| Config & OS Recovery | Config rollback. Whole-OS snapshot rollback needs a Btrfs root, which the Obuntu installer does not create, so it is not available on standard installs | `/usr/local/bin/obuntu-recovery` |

## Feature status

Generated from [`feature-status.json`](feature-status.json) by `make feature-status` (`scripts/gen-feature-status.py`). Edit the JSON, then regenerate.

<!-- feature-status:start -->
<!-- Generated by scripts/gen-feature-status.py from docs/feature-status.json. Edit the JSON, not this block. -->

Obuntu 26.04.1, status as of 2026-12-15: **14 tested**, **39 experimental**, **1 not available yet**.

- **Tested**: checked end to end on real hardware (date and machine below).
- **Experimental**: shipped, but not yet tested end to end. Expect rough edges and please report problems.
- **Not available yet**: described in earlier docs but not delivered in this release.

Test machine: Dell Precision 7680 (Intel Raptor Lake, NVIDIA RTX 2000 Ada, Realtek ALC289 audio, LUKS2 + LVM + ext4).

| Area | Feature | What it does | Status | Tested / notes |
|---|---|---|---|---|
| Desktop | Desktop shell (top bar + dock) | Quickshell top bar and dock on Hyprland, started after login and restarted automatically if it crashes. | Tested | 2026-12-15 on Dell Precision 7680: Shell starts reliably after login and restarts automatically if it crashes. |
| Desktop | Top bar drop-down panels | Sound, Wi-Fi/network, Bluetooth, Battery & power, Performance (CPU/memory/GPU/apps), Security, Session and Calendar panels. | Tested | 2026-12-15 on Dell Precision 7680: Every panel opens and its controls work, including lock, suspend, log out, restart and shut down. |
| Desktop | Dock size, auto-hide and pinning | Small/Medium/Large dock, hide it always or only while windows are open (bottom edge brings it back), and pin apps from the dock's right-click menu or with Pin to dock in Super+Space search. | Experimental |  |
| Desktop | Right-click desktop menu | Right-click the empty desktop to change theme, switch dark/light, open Display, Dock and title-bar settings, or open search, terminal, files and screenshots. | Experimental |  |
| Desktop | Display & scaling settings | Panel for each screen: scale (100–300%), resolution, refresh rate, rotation, position next to another screen or mirroring, on/off and night light. Risky changes undo themselves after 15 seconds unless you click Keep. Remembered per screen, so docks and projectors keep their settings. | Experimental |  |
| Desktop | Dark / light mode and theme picker | Appearance panel with a Dark/Light switch (brings back your last theme of that kind) and a visual grid of the 25 themes. | Experimental |  |
| Desktop | Native forms instead of terminal prompts | Settings and setup questions open as Obuntu forms (text, password, choices, switches) instead of a terminal. | Experimental |  |
| Desktop | Launcher (Super+Space) | Search apps, settings and actions, with a calculator and file search. Also on Super+Alt+Space. | Tested | 2026-12-15 on Dell Precision 7680: App, settings and action search, calculator and file search all return results and launch. |
| Desktop | Dock | Pinned apps, running apps with their icons, right-click menu, minimise and restore. | Tested | 2026-12-15 on Dell Precision 7680: Pinned and running apps show the right icons; right-click menu, minimise and restore work. |
| Desktop | Window title bars | Optional title bars to drag windows, with close/minimise/maximise dots and a settings panel. | Tested | 2026-12-15 on Dell Precision 7680: Title bars toggle from the settings panel; drag to move and all three buttons work. |
| Desktop | Screen sharing in the browser | Share the whole screen in browser calls through the Hyprland desktop portal. | Tested | 2026-12-15 on Dell Precision 7680: Whole-screen sharing works from the browser via the Hyprland portal. |
| Desktop | 25 themes + 10 wallpapers | obuntu-theme-set switches Hyprland borders, Quickshell, dock, GTK, Foot, Ghostty, Neovim, tmux, Mako and wallpaper together. | Experimental |  |
| Desktop | Graphical login screen | greetd with the Obuntu graphical greeter, themed per user, with a tuigreet fallback. | Experimental |  |
| Desktop | Night light | Warmer screen colours in the evening, toggled from quick actions. | Experimental |  |
| Desktop | Live shortcut cheat sheet (Super+K) | Lists every active shortcut, read from your Hyprland config. | Experimental |  |
| Desktop | Screenshots, recording, OCR and QR | Grim, Slurp, wf-recorder, Hyprpicker, local Tesseract OCR and QR scanning. | Experimental |  |
| Desktop | Laptop and hybrid-GPU tuning | Discrete GPU kept asleep until needed, Thunderbolt docks, lid handling and battery charge caps. | Experimental |  |
| Apps | Zen as the default browser | Zen Browser is installed from its official release (checksum-verified) in /opt/zen, opens links and the Browser dock button, and is updated by obuntu-update. Brave stays installed to run web apps such as Teams. | Tested | 2026-12-15 on Dell Precision 7680: Installed from the official 1.26b release with the checksum verified, set as the default for links, and the updater correctly reports it as up to date. |
| Apps | Web apps (Teams and others) | Web apps in isolated browser profiles with their own icons, matched to their windows in the dock. | Tested | 2026-12-15 on Dell Precision 7680: Teams and other web apps open with their icons and are matched to their windows in the dock. |
| Apps | Thunar with network shares | smb://, sftp://, davs:// and zip extraction. Tailscale machines that share files (SMB on Windows, SSH/SFTP on Linux and macOS) appear in the sidebar automatically and stay up to date. | Experimental |  |
| Apps | Drop-in AppImages | Drop a .AppImage into ~/Applications and obuntu-appimage adds it to the launcher with its real icon. | Experimental |  |
| Apps | Install downloaded .deb files | Double-click a .deb (or Super+Space › Install › .deb File) to see what it is, confirm, and install it with its dependencies; progress shows in the top-bar panel. | Experimental |  |
| Apps | Snaps, Flatpak and printing | snapd, Brave, Foot and Ghostty come installed; Flatpak, CUPS (printing) and ModemManager are not preinstalled; add them with apt if you need them. | Experimental |  |
| AI | AI assistant with a Claude subscription | Sign in with the claude CLI and use your Claude subscription from the AI Hub. | Tested | 2026-12-15 on Dell Precision 7680: Sign-in works and the AI Hub connection test passes. |
| AI | AI Hub with 23 providers | Local engines, keyring-backed APIs and subscription CLIs with task routing, MCP/skill sync and usage stats (Super+Ctrl+X). | Experimental |  |
| AI | Other agent installs | One-click installs for Antigravity, Codex, Gemini CLI, Cursor, Kiro, Pi, OpenCode and GitHub Copilot. | Experimental |  |
| AI | Offline local models | Ollama, llama-server, vLLM and LM Studio, plus the obuntu-llm hardware profiler and GGUF split planner. | Experimental |  |
| AI | AI Computer Pilot | obuntu-computer and waypilot-core: AI drives the desktop with confirmation gates, Esc Esc stop and Guide mode. | Experimental |  |
| AI | MCP tools and offline AI sandbox | obuntu-mcp read-only and gated tools, and obuntu-ai-sandbox --offline for untrusted tools. | Experimental |  |
| Voice | Local Whisper voice transcription | Speech to text on your own machine, on the NVIDIA GPU when present with CPU fallback. | Tested | 2026-12-15 on Dell Precision 7680: Transcription runs on the RTX 2000 Ada GPU, with CPU fallback. |
| Voice | Microphone level fix (Realtek ALC289) | Sets a usable internal microphone level on Realtek ALC289 laptops. | Tested | 2026-12-15 on Dell Precision 7680: Microphone level fix applied; the internal microphone records at a usable level. |
| Voice | Live dictation into apps (Alt+Space) | Types what you say into the focused text field, skips password fields, handles spoken edits. Runs as a background service that keeps the speech model loaded, with an on-screen recording pill (level meter, timer, latest words, Done/Cancel). | Experimental |  |
| Voice | Voice Computer Pilot | Run desktop tasks by voice (Super+Alt+V single turn, Super+Ctrl+Alt+V continuous). | Experimental |  |
| Networking | Tailscale install from the panel | Installs Tailscale from its signed APT repo straight from the top bar. | Tested | 2026-12-15 on Dell Precision 7680: Tailscale installs from the panel. |
| Networking | Tailscale exit nodes and remote dev mode | Connect/disconnect, exit nodes and lid-closed remote dev mode (Super+Ctrl+Alt+R). | Experimental |  |
| Networking | Share (Taildrop, AirDrop-style) | Send and receive files between your devices over Tailscale. | Experimental |  |
| Security | Install updates from the Security panel | Install pending updates from the top bar with a graphical password prompt and progress in the panel. | Tested | 2026-12-15 on Dell Precision 7680: Password prompt appears, progress shows in the panel and updates install. |
| Security | Automatic security updates | A timer runs apt update and unattended-upgrade every 4 hours (with catch-up after sleep). Firmware updates (fwupd) run from obuntu-update. | Experimental |  |
| Security | Telemetry-off privacy baseline | obuntu-privacy removes Ubuntu crash/usage reporters, turns off connectivity probes, sets browser privacy policies and 17 CLI/SDK opt-outs. | Experimental |  |
| Security | CVE scanning (Trivy + USN + CISA KEV) | Counts unique CVEs (fixable vs total) and flags fixable Critical/High or known-exploited ones older than 14 days. Autopatch snapshots first only when the root is Btrfs. | Experimental |  |
| Security | Cyber Essentials Plus and Qualys checks | obuntu-diag, CE+ audit, evidence export and obuntu-qualys-check report what they find; they do not certify compliance. | Experimental |  |
| Security | Firewall and hardening defaults | ufw deny-incoming, AppArmor, auditd, screen lock, no autologin. fail2ban's SSH jail turns on only if an SSH server is installed. | Experimental |  |
| Security | LUKS2 full-disk encryption | Guided install creates LUKS2-encrypted LVM with ext4, unlocked with your password. Optional TPM 2.0 unlock. | Experimental |  |
| Security | RAM-only clipboard with redaction | Clipboard history (Super+Ctrl+V) is kept in RAM only and is gone after logout or restart; Super+Ctrl+Shift+V strips private keys, API tokens, JWTs, UK NI numbers and emails in place (it never empties the clipboard); Super+Ctrl+Alt+W wipes clipboard and history. | Experimental |  |
| Security | Btrfs snapshots and GRUB rollback | Snapper snapshots before/after apt, bootable from GRUB. | Not available yet | The 26.04 installer has no guided Btrfs layout, so Obuntu installs on LUKS2 + LVM + ext4, where Snapper snapshots are not possible. |
| Install | Guided ISO installer | Full-screen install: keyboard, time zone, Wi-Fi, account, drive and encryption. Changed on 2026-12-15. | Experimental |  |
| Install | Offline install | Installing from the ISO with no network: the ISO carries a signed pool of the packages it needs. Anything that needs the internet (Zen, Brave, extra GPU drivers) is queued and finishes automatically once you are online. | Experimental |  |
| Install | Convert an existing Ubuntu 26.04 install | obuntu-customize.sh adds the signed APT repo and installs obuntu-workstation. | Experimental |  |
| Install | Repair script | obuntu-repair.sh fixes the login screen, finishes interrupted installs and restores missing files. | Experimental |  |
| Install | Try apps (macOS, Windows, Linux) | Small native launchers that download, check and boot the ISO in a VM, or install into WSL2. | Experimental |  |
| Install | Browser preview | Boots a WebAssembly Linux kernel with the Obuntu desktop in a browser tab. | Experimental |  |
| System | System locale and UTF-8 | The session runs with your chosen locale and UTF-8. | Tested | 2026-12-15 on Dell Precision 7680: The session runs with the system locale and UTF-8. |
| System | Signed Obuntu APT packages | obuntu-* packages, quickshell and waypilot-core from Obuntu's GPG-signed repo, updated with sudo apt upgrade. | Experimental |  |
| Developer | Dev tools | obuntu-project (Super+P), obuntu-sync, obuntu-scaffold, tdl and fip. | Experimental |  |

<!-- feature-status:end -->
