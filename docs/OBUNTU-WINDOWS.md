# Obuntu for Windows (Native Rust Suite — Experimental)

**Genuine Windows 10/11 underneath. Zero `explorer.exe`, zero WebView2, zero .NET bloat — pure native Rust desktop & debloater on top. Zero ISO redistribution.**

Obuntu for Windows brings Obuntu Linux's exact philosophy to existing Windows 10/11 machines: strip consumer bloat, telemetry, and expensive desktop shells (`explorer.exe`, `SearchHost`, `Widgets`, `msedgewebview2`, `StartMenuExperienceHost`, `OneDrive`, `SysMain`, `WSearch`, `DiagTrack`) to drastically cut default idle RAM, while keeping genuine Windows Update, Defender, Firewall, BitLocker, TPM 2.0, and Secure Boot 100% intact.

> **Honest status:** **Tested** (2026-12-24, tracked in [feature-status.json](feature-status.json)). Verified end-to-end in a disposable Windows Server 2025 VM (PR #355: 6/6 `vm-verify`, -494 MB sustained RAM, `explorer.exe` = 0 MB, full rollback verified) and live on `DESKTOP-C3CGFUR` (Windows 11 Home 26H2 build 26300: 6/6 `vm-verify`, RAM dropped `8,361 MB` → `6,054 MB` / `-2,307 MB`, `explorer.exe` = 0 MB, desktop waste `928 MB` → `0 MB`, entire 4-process Obuntu Rust suite at `5.71 MB` private / `34.95 MB` working set, Windows Update / Defender / Firewall / UAC all intact).

---

## All-In Native Rust Architecture (`rust/obuntu-win/`)

Instead of stacking heavy WebView2/Electron/.NET desktop replacements on top of `explorer.exe`, Obuntu for Windows ships **four tiny, self-contained native Win32 Rust binaries** (~10–20 MB combined idle RAM vs ~1.5–2.5 GB for stock Windows shell + widgets + search + Edge preloads):

| Binary | Role | Linux Obuntu Twin | Highlights |
|---|---|---|---|
| **`obuntu-win-wm.exe`** | Native Win32/DWM tiling window manager | Hyprland | Single-instance guard, lock-free `SetWinEventHook` + atomic `DeferWindowPos` tiling (Dwindle / Master / Float), 9 workspaces + scratchpad (`Alt+S`/`Alt+Shift+S`), master resize (`Alt+-`/`Alt+=`), `DWMWA_BORDER_COLOR` + `DWMWA_CLOAK`, Obuntu hotkeys (`Alt+Enter`, `Alt+E`, `Alt+Space`, `Alt+Shift+P` perf, `Alt+Shift+V` clipboard, `Alt+Shift+C` screenshot, ``Alt+` `` switcher), and `\\.\pipe\obuntu-win-wm` IPC. |
| **`obuntu-win-shell.exe`** | Native GDI Top Bar + Dock + Palette + Perf + Clipboard + Switcher + Explorer-Free Supervisor | Quickshell | Single-instance supervisor, 24 px `SHAppBarMessage` top bar (live CPU %, RAM, Battery %, clickable `[Shot]` `[Clip]` `[Vol]` `[Perf]`), 36 px bottom dock (`--dock`), `Alt+Space` fuzzy launcher (`--palette`), native RAM/process killer (`--perf`), RAM-only secret-redacting clipboard (`--clipboard`), workspace window switcher (`--switcher`), and 3-crash auto-fallback to `explorer.exe`. |
| **`obuntu-win-files.exe`** | Native Rust Flea file manager port for Windows | Flea (`obuntu-flea`) | Win32 GUI + CLI (`--list --json`), Places + live Windows logical drives (`GetLogicalDrives` + free GB), instant fuzzy filter (`/`), Quick Look text/hex preview (`Space`), New Folder (`N`), Copy/Paste (`C`/`P`), Recycle Bin delete (`Del`), terminal-here (`T`), and live `colors.toml` theme sync. |
| **`obuntu-win.exe`** | Native Rust debloater, replacement purger, screenshot capture, hardener, rollback & `vm-verify` | `obuntu-customize` / `obuntu-privacy` / `obuntu-capture` | Direct Win32 Registry & ToolHelp32/PSAPI + `EmptyWorkingSet` RAM trim, `purge-replaced` (removes Windows inbox apps, legacy Optional Capabilities, services, startup Run bloat & >24 h stale temp/thumb/CrashDump caches for every component natively replaced by Obuntu), `capture` (RAM-only `BitBlt` clipboard screenshot replacing Snipping Tool), CE+ v3.3.1 audit, 27-theme sync, full rollback snapshots, and 7/7 `vm-verify`. |

### Removing What We Replace (`obuntu-win purge-replaced`)

Every Windows inbox component that now has a native Obuntu Rust replacement is actively stripped or disabled (while keeping Windows Update, Defender, Firewall, BitLocker, Secure Boot, and Win32 `IFileDialog` strictly protected):
- **Explorer Desktop, Start & Taskbar** → replaced by `obuntu-win-shell.exe` + `obuntu-win-wm.exe` (kills `explorer`, `StartMenuExperienceHost`, `ShellExperienceHost`; removes `Microsoft.StartExperiencesApp`, Explorer thumbcaches)
- **File Explorer** → replaced by `obuntu-win-files.exe` (`HKCU\Software\Classes\Directory\shell\open\command`)
- **Windows Search / Bing** → replaced by `obuntu-win-shell.exe --palette` + `obuntu-win-files.exe` `/` filter (disables `WSearch`, kills `SearchHost`/`SearchIndexer`, removes `Microsoft.BingSearch`)
- **Widgets & WebView2 Feed** → replaced by 24 px native GDI Top Bar (kills `Widgets`/`msedgewebview2`, removes `WebExperience`/`WidgetsPlatformRuntime`)
- **Windows Cloud Clipboard** → replaced by `obuntu-win-shell.exe --clipboard` (RAM-only + secret redactor; disables `AllowClipboardHistory`/`AllowCrossDeviceClipboard`, kills `TextInputHost`)
- **Snipping Tool / ScreenClippingHost** → replaced by `obuntu-win.exe capture` (RAM-only `BitBlt` clipboard screenshot; removes `Microsoft.ScreenSketch`, kills `ScreenClippingHost`)
- **Legacy Optional Capabilities & Consumer Bloat** → removes `Browser.InternetExplorer`, `MathRecognizer`, `App.StepsRecorder`, `App.Support.QuickAssist`, `Microsoft.Windows.WordPad`, `Media.WindowsMediaPlayer`, Copilot, CrossDevice, DevHome, PeopleExperienceHost, OneDrive consumer, Teams startup entry, and >24 h stale `%TEMP%` / CrashDumps / WER caches.
- **Zero third-party shell bloat in the repo:** superseded GlazeWM, Zebar (WebView2), and Flow Launcher (.NET) configs were removed from `windows/` in favor of our pure Rust binaries.

All four binaries share **`obuntu-win-core`**, which embeds Obuntu's canonical 27 themes (`windows/themes/themes.json` generated from `overlay/usr/share/obuntu/themes/*/colors.toml`) and all debloat/service/privacy/CE+ manifests with compile- and runtime-enforced `protected_never_remove` & `protected_never_touch` safety guards.

---

## Quick Start (On an Existing Windows 10/11 Machine)

```powershell
# 1. Read-only RAM footprint, desktop waste & CE+ audit
.\dist\windows\obuntu-win.exe audit

# 2. Dry-run preview of full Explorer-free lightweight setup
.\dist\windows\obuntu-win.exe apply --profile workstation --shell replace --theme obuntu-obsidian --dry-run

# 3. Apply (automatically saves rollback snapshot first, kills explorer/Widgets/SearchHost/WebView2 waste,
#    switches Winlogon\Shell to obuntu-win-shell.exe --supervisor, registers Flea for folders)
.\dist\windows\obuntu-win.exe apply --profile workstation --shell replace --theme obuntu-obsidian

# 4. Switch any of Obuntu's 27 themes live
.\dist\windows\obuntu-win.exe theme list
.\dist\windows\obuntu-win.exe theme set tokyo-night
```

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
