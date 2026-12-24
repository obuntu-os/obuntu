# Obuntu for Windows (Native Rust Suite — Experimental)

**Genuine Windows 10/11 underneath. Zero `explorer.exe`, zero WebView2, zero .NET bloat — pure native Rust desktop & debloater on top. Zero ISO redistribution.**

Obuntu for Windows brings Obuntu Linux's exact philosophy to existing Windows 10/11 machines: strip consumer bloat, telemetry, and expensive desktop shells (`explorer.exe`, `SearchHost`, `Widgets`, `msedgewebview2`, `StartMenuExperienceHost`, `OneDrive`, `SysMain`, `WSearch`, `DiagTrack`) to drastically cut default idle RAM, while keeping genuine Windows Update, Defender, Firewall, BitLocker, TPM 2.0, and Secure Boot 100% intact.

> **Honest status:** **Tested** (2026-12-24, tracked in [feature-status.json](feature-status.json)). Verified end-to-end in a disposable Windows Server 2025 VM (PR #355: **12/12 `vm-verify`**, 22/22 Windows AI policies, live Microsoft Edge purge, `+1.30 GB` disk reclaimed, `explorer.exe` = `0 MB`, 7/7 security audit, full rollback verified) and live (elevated) on `DESKTOP-C3CGFUR` (Windows 11 Home 26H2 build 26300: **12/12 `vm-verify`**, **7/7 `audit` PASS** with `AllowTelemetry=0` & `AutoRestartShell=0`, `ObuntuWinShellWatchdog` active in Session 1, visible `24px` flush obsidian Top Bar & `36px` monochrome vector Command Dock, `34/34` optional zero-WSL Obuntu command shims, RAM drop `-1,748 MB`, cumulative **`+13.02 GB` disk reclaimed**, `explorer.exe = 0 MB`, Windows Update / Defender / Firewall / UAC all intact).

---

## Exact Obuntu Linux UI/UX, Customization Files & Plugin Parity

Obuntu for Windows uses the **exact same customization config files, plugin protocols, and obsidian aesthetic** as Obuntu Linux — zero separate Windows-only config dialect:
- **Hyprland configs (`~/.config/hypr/`)**: `obuntu-win-wm.exe` parses real Hyprland `.conf` syntax (`source = ...`, `general { gaps_in, gaps_out, border_size, layout }`, `decoration { rounding }`, `master { mfact }`, Hyprland 0.53 `windowrule { ... }`, `windowrulev2`, `bind`) from `~/.config/hypr/hyprland.conf`, `user.conf`, `windowrules.conf`, `bindings.conf`, and `~/.config/obuntu/window-layout.conf`, reloaded live with `Alt+Shift+R`.
- **Top Bar & Command Dock (`~/.config/obuntu/`)**: `obuntu-win-shell.exe` renders Obuntu's exact `24px` flush obsidian Top Bar (`TopBar.qml`: vector Obuntu logo mark, underline-only workspaces `1..5`, active window `× Title`, true centered clock, flush monochrome `✦` AI / CPU / speaker [scroll wheel] / vector battery / power — zero pill boxes) and tight `36px` monochrome vector Command Dock (`Dock.qml`), hot-reloading `~/.config/obuntu/bar.json`, `dock.json`, `dock-settings.json`, `dock-hidden`, `appearance.json`, and `current/shell.json`.
- **Quickshell / Bar Plugins (`~/.config/quickshell/obuntu/plugins/`)**: Discovers plugins across `~/.config/quickshell/obuntu/plugins/`, `~/.config/obuntu/plugins/`, and `%LOCALAPPDATA%\Obuntu\plugins/` (supporting both `plugin.json` and `shell.qml` command/timer fallback; `obuntu-scaffold plugin <name>` on Linux emits both by default).
- **Flea 0.6.0 UI/UX & Plugin Protocol v1 (`~/.config/flea/`)**: `obuntu-win-files.exe` (`flea`) reads `~/.config/flea/colors.toml` (exact flat format), `config.toml`, `tags.json`, and `~/.config/flea/plugins/<id>/manifest.json` (`protocolVersion: 1` JSON-lines stdio for `rail-section` & `menu-action` plugins, plus exact `flea plugin list|validate|add|enable|disable|remove` CLI), with List / Grid / Miller Columns / Dual-Pane views, Tabs, Breadcrumbs, Shelf staging bar, inline GDI+ Quick Look previews, Color Tags, and Settings > Plugins.

---

## All-In Native Rust Architecture (`rust/obuntu-win/`)

Instead of stacking heavy WebView2/Electron/.NET desktop replacements on top of `explorer.exe`, Obuntu for Windows ships **four tiny, self-contained native Win32 Rust binaries** (~10–20 MB combined idle RAM vs ~1.5–2.5 GB for stock Windows shell + widgets + search + Edge preloads):

| Binary | Role | Linux Obuntu Twin | Highlights |
|---|---|---|---|
| **`obuntu-win-wm.exe`** | Native Win32/DWM tiling window manager | Hyprland | Per-Monitor DPI V2, single-instance guard, `wm.json` config (gaps, master split, floating & workspace rules, live `Alt+Shift+R` reload), lock-free `SetWinEventHook` + atomic `DeferWindowPos` tiling (Dwindle / Master / Float), Linux-style dark/themed app titlebars (`DWMWA_CAPTION_COLOR` + `Alt+Shift+B` borderless toggle), 9 workspaces + scratchpad (`Alt+S`/`Alt+Shift+S`), master resize (`Alt+-`/`Alt+=`), AI shortcuts (`Alt+Shift+A` panel, `Alt+Shift+Esc` emergency stop), and `\\.\pipe\obuntu-win-wm` IPC. |
| **`obuntu-win-shell.exe`** | Native GDI Top Bar + Dock + Portable Plugin Runner + AI Control HUD/Panel + Palette + Notes + Perf + Clipboard + Switcher + Cheat Sheet + Power + Explorer-Free Supervisor | Quickshell | Per-Monitor DPI V2 + direct `SPI_SETWORKAREA` (works with zero `explorer.exe`), monitored/auto-restarted Top Bar & Bottom Dock, live **portable Top Bar plugins** (`%LOCALAPPDATA%\Obuntu\plugins\<id>\plugin.json`, hot-reloaded, `>= 5000 ms` battery clamp, clickable chips + palette actions), live **`[AI: <owner> \| STOP]`** HUD pill + native AI Control Panel (`--ai`, `Alt+Shift+A`), `Alt+Space` fuzzy launcher + `=calc`, Notes (`--notes`), Perf (`--perf`), Clipboard Redactor (`--clipboard`), Switcher (`--switcher`), Cheat Sheet (`--cheatsheet`), Power Menu (`--power`), and 3-crash auto-fallback to `explorer.exe`. |
| **`obuntu-win-files.exe`** | Native Rust Flea file manager + GDI+ image viewer for Windows | Flea (`obuntu-flea`) | Per-Monitor DPI V2 Win32 GUI + CLI (`--list --json`) + native Win32/GDI+ image viewer (`--view <imgpath>`, replacing Windows Photos/Paint), Places + live Windows logical drives (`GetLogicalDrives` + free GB), instant fuzzy filter (`/`), Quick Look text/hex preview (`Space`), New Folder (`N`), Copy/Paste (`C`/`P`), Recycle Bin delete (`Del`), terminal-here (`T`), and live `colors.toml` theme sync. |
| **`obuntu-win.exe`** | Native Rust debloater, AI control & local MCP server, Windows AI purger, portable plugin CLI, browser picker/Edge purger, doctor, smart opener, screenshot capture, UAC elevator, rollback & `vm-verify` | `obuntu-customize` / `obuntu-mcp` / `obuntu-computer` / `obuntu-doctor` / `obuntu-scaffold` | Direct Win32 Registry & ToolHelp32/PSAPI + `EmptyWorkingSet` RAM trim, **`ai purge-windows-ai`** (22 HKCU/HKLM policies + Copilot/Recall/ClickToDo/AIFabric/AugLoop/CoreAI/Cortana removal), **`mcp [--computer]`** (0 MB idle stdio JSON-RPC 2.0 MCP server with PII redaction, opt-in gates, lock-screen guard, mouse-yank override & audit log), **`computer`** (Win32 semantic observe/click/type/key/scroll/focus), **`plugin`** (`list\|new\|enable\|disable\|test` sharing exact Linux `plugin.json` contract), **`browser`**, **`doctor`**, **`open`**, **`capture`**, **`elevate`** (official UAC consent prompt), Task Scheduler job-escaped persistent shell launch, and **10/10 `vm-verify`**. |

### Removing What We Replace (`obuntu-win purge-replaced` & `obuntu-win browser`)

Minus security (Windows Update, Defender, Firewall, UAC, BitLocker, Secure Boot, WinUI/VCLibs runtimes, `winget`, codecs, and instant Explorer rollback stay 100% protected), every heavy Windows inbox component that has a lightweight Obuntu port or user choice is stripped:
- **Microsoft Edge & Legacy IE11** → replaced by `obuntu-win browser pick|set <zen|brave|firefox|librewolf|vivaldi|chromium|chrome>` (only purges Edge AppX, Win32 setup `--force-uninstall`, `EdgeUpdate` services/tasks, `msedgewebview2`, and Desktop shortcuts once an alternative browser is confirmed installed!)
- **Explorer Desktop, Start, Taskbar & Power Flyout** → replaced by `obuntu-win-shell.exe` + `obuntu-win-wm.exe` + `--power` (`Alt+Shift+E`) (kills `explorer`, `StartMenuExperienceHost`, `ShellExperienceHost`; removes `Microsoft.StartExperiencesApp`, Explorer thumbcaches)
- **File Explorer** → replaced by `obuntu-win-files.exe` (`HKCU\Software\Classes\Directory\shell\open\command`)
- **Windows Search / Bing & Calculator** → replaced by `obuntu-win-shell.exe --palette` (`Alt+Space` + `=calc`) + `obuntu-win-files.exe` `/` filter (disables `WSearch`, kills `SearchHost`/`SearchIndexer`, removes `Microsoft.BingSearch`, `Microsoft.WindowsCalculator`)
- **Windows Notepad, Sticky Notes & WordPad** → replaced by `obuntu-win-shell.exe --notes` (`Alt+Shift+N` lightweight themed Win32 editor; removes `Microsoft.WindowsNotepad`, `Microsoft.MicrosoftStickyNotes`, `Microsoft.Windows.WordPad`)
- **Windows Photos & Paint** → replaced by `obuntu-win-files.exe --view <image>` (native Win32/GDI+ image viewer; removes `Microsoft.Windows.Photos`, `Microsoft.Paint`)
- **Widgets & WebView2 Feed** → replaced by 24 px native GDI Top Bar (kills `Widgets`/`msedgewebview2`, removes `WebExperience`/`WidgetsPlatformRuntime`)
- **Windows Cloud Clipboard** → replaced by `obuntu-win-shell.exe --clipboard` (RAM-only + secret redactor; disables `AllowClipboardHistory`/`AllowCrossDeviceClipboard`, kills `TextInputHost`)
- **Snipping Tool / CapturePicker** → replaced by `obuntu-win.exe capture` (RAM-only `BitBlt` clipboard screenshot; removes `Microsoft.ScreenSketch`, `Microsoft.Windows.CapturePicker`, kills `ScreenClippingHost`)
- **Get Help, Feedback Hub, Tips, Quick Assist & Steps Recorder** → replaced by `obuntu-win.exe doctor` + `obuntu-win-shell.exe --cheatsheet` (`Alt+F1`)
- **AI Fabric, Copilot, ContentDeliveryManager Ads & Consumer Bloat** → removes `Microsoft.Copilot`, `Microsoft.Windows.AugLoop.CBS`, `Microsoft.AIFabric.CBS.1.6`, `MicrosoftWindows.Client.CoreAI`, `Microsoft.Windows.ContentDeliveryManager` (plus HKCU ad-reinstall suppression), `Microsoft.Windows.ParentalControls`, `Microsoft.Windows.NarratorQuickStart`, `Microsoft.XboxGameCallableUI`, CrossDevice, DevHome, PeopleExperienceHost, OneDrive consumer, Teams startup entry, and >24 h stale `%TEMP%` / CrashDumps / WER caches.
- **Zero third-party shell bloat in the repo:** superseded GlazeWM, Zebar (WebView2), and Flow Launcher (.NET) configs were removed from `windows/` in favor of our pure Rust binaries.

All four binaries share **`obuntu-win-core`**, which embeds Obuntu's canonical 27 themes (`windows/themes/themes.json` generated from `overlay/usr/share/obuntu/themes/*/colors.toml`) and all debloat/service/privacy/CE+ manifests with compile- and runtime-enforced `protected_never_remove` & `protected_never_touch` safety guards.

---

## Quick Start (On an Existing Windows 10/11 Machine)

```powershell
# 1. Read-only RAM footprint, browser/bloat check & CE+ health report
.\dist\windows\obuntu-win.exe doctor

# 2. Pick your browser (Zen, Brave, Firefox, LibreWolf, Vivaldi, Chromium, Chrome) & purge Microsoft Edge
.\dist\windows\obuntu-win.exe browser pick
# Or directly: .\dist\windows\obuntu-win.exe browser set zen

# 3. Dry-run preview of full Explorer-free lightweight setup
.\dist\windows\obuntu-win.exe apply --profile workstation --shell replace --theme obuntu-obsidian --browser auto --dry-run

# 4. Apply (saves rollback snapshot first, removes replaced Windows apps/bloat & Edge once an alternative
#    browser is present, reclaims stale temp/thumb caches, kills explorer/Widgets/SearchHost/WebView2 waste,
#    switches Winlogon\Shell to obuntu-win-shell.exe --supervisor, registers Flea for folders)
.\dist\windows\obuntu-win.exe apply --profile workstation --shell replace --theme obuntu-obsidian --browser auto

# 5. Switch any of Obuntu's 27 themes live & launch native lightweight tools
.\dist\windows\obuntu-win.exe theme list
.\dist\windows\obuntu-win.exe theme set tokyo-night
.\dist\windows\obuntu-win.exe capture                     # RAM-only screenshot (replaces Snipping Tool)
.\dist\windows\obuntu-win.exe open C:\Users\You\photo.png # Native GDI+ image viewer (replaces Photos)
.\dist\windows\obuntu-win-shell.exe --notes               # Native Notes/Scratchpad (replaces Notepad)
```

### Portable Cross-Platform Plugins (Linux + Windows)

Plugins use the **exact same `plugin.json` manifest and 1-line JSON stdout contract** on both Obuntu Linux (`obuntu-scaffold plugin <name> --portable` in `~/.config/obuntu/plugins/`) and Obuntu for Windows (`obuntu-win plugin new <name>` in `%LOCALAPPDATA%\Obuntu\plugins\`):

```powershell
obuntu-win plugin new git-status       # Scaffolds plugin.json + plugin.py / plugin.ps1 / plugin.sh
obuntu-win plugin test git-status      # Runs with 4s timeout and previews rendered Top Bar chip
obuntu-win plugin disable git-status   # Creates `disabled` file without deleting (identical to Linux)
```

### Local AI Control, MCP Server & Windows Built-In AI Removal

```powershell
obuntu-win ai purge-windows-ai         # Strips Copilot, Recall, Click to Do, Paint/Notepad AI, AIFabric
obuntu-win ai status                   # Inspect detected local/CLI AI providers & Windows AI removal
obuntu-win mcp --print-config --computer  # Ready-to-paste MCP config for Claude/Codex/T3/Cursor
obuntu-win mcp --self-test --computer  # Verifies JSON-RPC handshake, tools/list & safety-gate denial
obuntu-win ai enable --mcp             # Opt-in to gated computer control (Alt+Shift+Esc = emergency Stop)
```

### Optional Native Zero-WSL Obuntu `.deb` & Command Layer

Opt-in (`obuntu-win apply --with-linux` or `obuntu-win linux install-shims`, plus optional `--purge-wsl` / `obuntu-win linux purge-wsl` to remove WSL2 & `VirtualMachinePlatform` hypervisor overhead):
- **Native Rust `.deb` engine** (`obuntu-win deb -i <file.deb>` / `dpkg -l` / `dpkg -r <pkg>`): pure-Rust GNU `ar` parser + native `tar.exe` extraction into `%LOCALAPPDATA%\Obuntu\rootfs\` with standard `/var/lib/dpkg/status` database and auto-generated command shims in `%LOCALAPPDATA%\Obuntu\linux-bin\` (0 MB VM RAM).
- **34 identical Obuntu/Linux commands on Windows PATH**: `apt`, `apt-get`, `dpkg`, `sudo` (official UAC), `systemctl`, `journalctl`, `uname`, `free`, `df`, `uptime`, `ls`/`ll`/`la`, `cat`, `head`, `tail`, `grep`, `find`, `which`, `touch`, `pwd`, `ps`, `kill`, `obuntu-doctor`, `obuntu-diagnose`, `obuntu-open`, `obuntu-theme`, `obuntu-mcp`, `obuntu-computer`, `obuntu-plugin`, `obuntu-scaffold`, `obuntu-capture`, `flea`, `obuntu-notes`.
- **Optional WSL2 purge** (`obuntu-win linux purge-wsl`): cleanly shuts down WSL, disables `WSLService` / `Microsoft-Windows-Subsystem-Linux` / `VirtualMachinePlatform`, and removes the WSL AppX package when you no longer want Hyper-V/`vmmemWSL` overhead.

### Instant Rollback (Never Locked Out)

```powershell
# Immediately restore stock explorer.exe shell, AutoRestartShell=1 & Explorer folder verb
.\dist\windows\obuntu-win.exe shell restore

# Full rollback of registry exports & shell from the latest snapshot
.\dist\windows\obuntu-win.exe snapshot restore latest
```

Safety guarantees in Explorer-Free mode:
- Only `HKCU\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon\Shell` is overridden — `HKLM` stays `explorer.exe` so Safe Mode and other accounts are never affected.
- `obuntu-win-shell.exe --supervisor` automatically launches `explorer.exe` if `obuntu-win-wm.exe` exits cleanly (`Alt+Shift+Q`) or crashes 3 times inside 30 seconds.
- `shell32.dll` and `IFileDialog` are never deleted, so Open/Save dialogs in Win32 apps keep working.

---

## Building From Source (Linux Cross-Compile or Native Windows)

```bash
# On Linux (produces native 64-bit MSVC PE32+ EXEs via cargo-xwin):
cd rust/obuntu-win
cargo test --workspace
cargo xwin build --release --workspace --target x86_64-pc-windows-msvc

# On Windows (native MSVC toolchain):
cd rust\obuntu-win
cargo test --workspace
cargo build --release --workspace
```

---

## Optional Local BYO-ISO Slimmer (Zero Redistribution)

To build a smaller Windows 11 install ISO locally from your own official Microsoft Windows 11 ISO (Pro, Enterprise, or IoT Enterprise LTSC), see [`windows/scripts/build-slim-iso.ps1`](../windows/scripts/build-slim-iso.ps1). Obuntu never hosts or distributes Windows images, product keys, or activation tools.

---

## Automated VM Proof (`vm-verify`) Before Testing on a Real Machine

Inside a disposable Windows 11 VM:

```powershell
# 1. Automated component, IPC, Flea, theme, shell-replace/restore & protected-service proof
.\dist\windows\obuntu-win.exe vm-verify

# 2. Full live Explorer-free apply + reboot test + RAM footprint comparison
.\dist\windows\obuntu-win.exe audit --json > before.json
.\dist\windows\obuntu-win.exe apply --shell replace --theme obuntu-obsidian
# Reboot, verify 0 MB explorer.exe, tiling, Alt+Space palette, Alt+E Flea, Windows Update & Defender:
.\dist\windows\obuntu-win.exe audit --json > after.json
```

Only once the VM passes every check do we apply and measure on the target Windows laptop.
