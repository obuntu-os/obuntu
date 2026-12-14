# Obuntu Architecture & Feature Matrix (Official Ubuntu 26.04.1 LTS)

All system packages come straight from **official Canonical Ubuntu 26.04 LTS repositories** (except `quickshell`, built daily from upstream against Ubuntu 26.04 Qt6 ABI). Legacy GNOME and XFCE desktop sessions are completely stripped and APT-pinned out, while Obuntu's desktop, security, privacy, and local AI tooling live cleanly under `/usr/local/bin/`, `/usr/share/obuntu/`, and `/etc/obuntu/`.

| Area | Obuntu Implementation | Source |
|---|---|---|
| Base OS | Official **Ubuntu 26.04.1 LTS** (full desktop drivers/NVIDIA/AMD/Intel/Wi-Fi, **GNOME & XFCE stripped and APT-pinned out**, `/etc/os-release` untouched for Qualys) | Official Ubuntu 26.04.1 ISO |
| Package Management | Official Ubuntu `apt` + approved signed catalogue (`obuntu-pkg`) | Official Ubuntu APT |
| Security Patching | **Direct upstream Ubuntu `resolute-security` & `resolute-updates`** + 4h instant `unattended-upgrades` + daily CI signed `quickshell` repo | Official Ubuntu APT + GitHub Pages |
| Boot & Rollback | Official Ubuntu **signed GRUB2 + UEFI Secure Boot shim + LUKS2 FDE + Btrfs (`@`/`@home`) + Snapper bootable GRUB snapshots** | Official Ubuntu Boot Chain + `obuntu-recovery` |
| Compositor | Official Ubuntu `hyprland` (dwindle/master/floating/grouped/scratchpad/10 workspaces + keep-awake special workspace) | Official Ubuntu + `/usr/share/obuntu/hypr/` |
| Shell, Top Bar & Dock | **Quickshell `v0.3.2`** (`quickshell_*.deb`) + razor-thin 24px `TopBar`, 36px obsidian `Dock`, `MenuOverlay`, `AiOverlay` + Waybar/Fuzzel/Mako fallback | Signed `quickshell` APT + `/usr/share/obuntu/quickshell/` |
| Login Manager | Stripped-back official Ubuntu **`greetd` + `tuigreet`** (zero GDM3/LightDM) + headless `gnome-keyring` PAM unlock | Official Ubuntu + `/usr/share/obuntu/greetd/` |
| Command Palette (`Super+Space`) | Unified `Go...` tree (`Apps`, `Appearance`, `Trigger`, `Setup`, `Install`, `Remove`, `Update`, `Learn`, `System`) + `=calc`, `/files`, `?ai`, `!cmd` | `/usr/share/obuntu/menu/obuntu-menu.json` |
| Quick Actions (`Super+Ctrl+Alt+Space`) | `obuntu-quick-actions` + direct `Super+Ctrl+Alt+*` hotkeys | `/usr/local/bin/obuntu-quick-actions` |
| Tailscale & Taildrop | Full Tailscale signed Ubuntu APT setup, connect/disconnect, exit nodes, Taildrop send & receive | `/usr/local/bin/obuntu-tailscale`, `obuntu-share` |
| Setup & Power Hub | `Setup...` (`Defaults`, `Performance`, `Plugins`, `Security`, `Privacy`, `Git`, `Config`, `Keyboard`, `Input`, `Region`, `Network`) + `obuntu-power` + `obuntu-awake` | `/usr/local/bin/obuntu-setup`, `obuntu-power`, `obuntu-awake` |
| Security & Trivy Hub | `CE+ Audit`, `AI Security Diag`, `Evidence Export`, `Qualys`, `Trivy CVE Scanner & HTML Dashboard` (0 MB idle RAM), `SSH`, `Fingerprint`, `FIDO2`, `Secure Boot & LUKS2`, `TPM2 PCR 0+7`, `UFW`, `AppArmor & Auditd`, `Passwordless Sudo/Login`, `USB Policy` | `/usr/local/bin/obuntu-security`, `obuntu-trivy` |
| Privacy & Zero Telemetry | Canonical crash/usage packages pinned out, `motd-news` & `connectivity-check` off, managed browser policies (Brave/Firefox/Chromium/Chrome/Edge/Vivaldi), 17 CLI/SDK opt-outs + explicit warning gate | `/usr/local/bin/obuntu-privacy` |
| Shortcut Reference (`Super+K`) | Dynamically parsed from `bindings.conf` + `~/.config/hypr/user.conf` | `/usr/local/bin/obuntu-hotkeys` |
| Theme & Cursor Engine | Single-source TOML engine with **16 coordinated themes**, live hot-reload, wallpaper generator, and custom dark/light open-tip droplet cursors | `/usr/local/bin/obuntu-theme-set`, `obuntu-cursor` |
| Terminal & Shell | Official Ubuntu **Foot** (default) + **Ghostty**, Bash, Starship, Tmux, Zoxide, Fzf, Ripgrep, `fd`/`bat` shims, Eza, Btop, Fastfetch, Direnv | Official Ubuntu + `/usr/share/obuntu/` |
| Capture, Recording, OCR & QR | Official Ubuntu Grim + Slurp + `wf-recorder` + Hyprpicker + local Tesseract OCR + `zbarimg` QR scan + CE+ capture purge | Official Ubuntu + `/usr/local/bin/obuntu-capture` |
| Clipboard | Official Ubuntu `wl-clipboard` + `cliphist` (RAM-only + instant CE+ wipe) | Official Ubuntu + `/usr/local/bin/obuntu-clipboard` |
| AI Hub, Subscriptions, APIs & Computer Control | Universal `obuntu-ai` (local Ollama / llama-server + direct APIs: Anthropic, OpenAI, Gemini, OpenRouter, xAI, Groq, DeepSeek, Mistral, Fireworks, Together + OAuth subscription CLIs: Claude Code, Codex, Gemini CLI, OpenCode, Copilot; keyring-encrypted keys, task routing, Quickshell AI Hub `Super+Ctrl+X`), model-agnostic `obuntu-computer` (AT-SPI2 + local OCR + Set-of-Mark + visual grounder assist, transparent Quickshell live HUD, physical mouse takeover, Double-Escape abort, sensitive-action approval gate, Visual Co-Pilot Guide mode, OpenWhisper voice mode), `obuntu-mcp` (read-only + `--computer`), offline Bubblewrap `obuntu-ai-sandbox`, 9 agent skills | `/usr/local/bin/obuntu-ai*`, `obuntu-computer`, `obuntu-dictate`, `obuntu-mcp` |
| Web Apps | Isolated browser profiles & desktop entries for work and AI apps | `/usr/local/bin/obuntu-webapp` |
| Config & OS Recovery | Btrfs Snapper + GRUB snapshot manager and config rollback | `/usr/local/bin/obuntu-recovery` |
