# Obuntu for Windows

**Obuntu for Windows** lives in its own dedicated repository: **[`https://github.com/obuntu-os/obuntu-windows`](https://github.com/obuntu-os/obuntu-windows)**.

It pulls canonical customizations directly from this repository (`obuntu-os/obuntu`) via `scripts/sync-from-obuntu.py` (all 27 Obuntu themes, 17 CLI/SDK telemetry opt-outs, Hyprland configs, Quickshell UI references, and Flea Protocol v1 plugins), keeping Obuntu Linux and Obuntu for Windows 1:1 in lockstep without bloating the Linux OS repo.

## What `obuntu-os/obuntu-windows` Ships

- **Pure native Rust suite** (`obuntu-win`, `obuntu-win-wm`, `obuntu-win-shell`, `obuntu-win-files` — zero `explorer.exe`, zero WebView2, zero .NET, zero Windows ISO redistribution)
- **Exact Obuntu Linux UI/UX & `~/.config/` parity**: `24px` flush obsidian Top Bar (`TopBar.qml`), `36px` monochrome vector Command Dock (`Dock.qml`), real `~/.config/hypr/hyprland.conf` + `user.conf` parser, Flea 0.6.0 UI & Protocol v1 plugins (`~/.config/flea/`), and portable `~/.config/quickshell/obuntu/plugins/` (created automatically by `obuntu-scaffold plugin <name>` on Obuntu Linux)
- **AI Control, 19-tool local MCP server & 22-policy Windows AI removal** (strips Copilot, Recall, Click to Do, Paint/Notepad AI, AIFabric)
- **Optional zero-VM Obuntu Native Layer** (`obuntu-win linux enable`): 37 command shims (`obuntu`, `apt`, `dpkg`, `sudo`, `systemctl`, `flea`, `obuntu-*`), native `.deb` engine, direct NTFS & `127.0.0.1` localhost, `0 MB vmmemWSL`, plus optional `obuntu-win linux purge-wsl`
- **Hard security invariants**: Windows Update, Defender, Firewall, UAC, BitLocker, and Secure Boot remain 100% intact, with instant rollback (`obuntu-win shell restore` / `snapshot restore latest`).
