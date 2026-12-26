# Windows apps on Obuntu (Tested, interim)

Obuntu is building its own native Windows-compatible runtime layer. Until that layer is ready, `obuntu-winapp` provides an **optional, lightweight, interim** way to run Windows apps in normal Obuntu windows:

1. **Native layer (first, when installed and supported):** as soon as Obuntu's own Windows layer supports an app, `auto` switches to it automatically without changing your launcher entries.
2. **Wine (second):** each app runs in its own isolated Wine prefix (`~/.local/share/obuntu/winapps/prefixes/<id>`) with no Wine console windows, no Wine menu clutter, and its own `.desktop` entry (`obuntu-winapp-<id>`) so the dock, Alt+Tab, and window previews group it like any native app.
3. **On-demand Windows VM fallback (only when needed):** for apps Wine cannot run, an optional lightweight KVM/QEMU VM (`obuntu-winvm.service`, capped at 2 vCPU / 4 GiB RAM by default, never touching the host GPU) boots only when a VM-backed app is launched, opens seamless per-app windows over localhost-only FreeRDP RemoteApp (never a full Windows desktop or taskbar), and suspends/stops automatically when idle (`obuntu-winvm-idle.service`).

> **Scope note:** this interim Wine/VM runner is for **Windows apps only**. macOS apps on Obuntu remain native-only (`obuntu-mac`).

> **Status: Tested** (2026-12-17, `windows-apps` in [feature-status.json](feature-status.json)). `obuntu-winapp` doctor,
> catalog (`obuntu-winapp catalog --json`), policy checks, and 47 unit tests pass on the Dell Precision 7680 and in the
> practice VM. The interim Wine/VM runner remains optional until Obuntu's native layer replaces it.

## Usage

- **Desktop menu:** **Super+Space → Apps → Windows apps** (open an app, add from the curated list, add from an `.exe`/`.msi` file, configure backends, set up Wine or the VM, remove an app, or run checks).
- **Files:** right-click a file in Super+Space → **Open with Windows app…** (shown once at least one Windows app is added).
- **CLI:**
  ```bash
  obuntu-winapp list
  obuntu-winapp store list
  obuntu-winapp store search vlc
  obuntu-winapp store info VideoLAN.VLC
  obuntu-winapp store install VideoLAN.VLC [--dry-run]
  obuntu-winapp store ms-store
  obuntu-winapp install 7zip
  obuntu-winapp install --file ~/Downloads/setup.exe --name "My App"
  obuntu-winapp run 7zip
  obuntu-winapp doctor
  obuntu-winapp remove 7zip
  obuntu-winapp remove-all
  ```

## Optional Windows app store (winget-pkgs & VM Microsoft Store)

- **Winget-backed store (works in Wine, no VM or Microsoft account needed):** `obuntu-winapp store` offers a featured list (`/usr/share/obuntu/winapp/store-featured.json`, extensible via `/etc/obuntu/winapps/store.d/*.json`) and live search across Microsoft's public `winget-pkgs` catalog. Authoritative installer URLs and SHA-256 hashes are always fetched directly from `github.com/microsoft/winget-pkgs` and verified before anything runs. MSIX/Microsoft Store-only packages are flagged clearly as requiring the optional Windows VM.
- **Official Microsoft Store (Windows VM only):** `obuntu-winapp store ms-store` (or **Super+Space → Apps → Windows apps → Open Microsoft Store (Windows VM)**) launches `explorer.exe ms-windows-store:` inside your optional Windows VM when configured.
- **Policy:** organisations can set `"allow_windows_store": false` under `[windows_apps]` to disable the optional store cleanly.

## Curated list and integrity

The built-in catalog (`/usr/share/obuntu/winapp/catalog.json`) contains official download URLs pinned by SHA-256 (7-Zip, Notepad++, PuTTY). Downloads whose hash does not match are refused before anything runs. Organisations can add entries via `/etc/obuntu/winapps/catalog.d/*.json`.

## Licensing and privacy

- **Bring your own Windows image and licence:** Obuntu never bundles Windows images, product keys, or activation tools. If you enable the optional VM fallback, you provide your own legally licensed Windows ISO.
- **No extra privileges:** a polkit rule (`/etc/polkit-1/rules.d/50-obuntu-winvm.rules`) lets the seated desktop user start and stop only `obuntu-winvm.service` without needing the `docker` or `podman` group.
- **Local only:** FreeRDP connects over `127.0.0.1` only; clipboard sharing is opt-in; nothing leaves your machine.
- **Organisation policy:** managed machines can disable Windows apps or restrict allowed backends (`native`, `wine`, `vm`) through signed enterprise policy.

## Removal

Nothing is installed by default (Wine, FreeRDP, and QEMU are optional). To remove every Wine prefix, launcher entry, and VM image cleanly:

```bash
obuntu-winapp remove-all
```

## Status

**Tested** (2026-12-17, `windows-apps` in [feature-status.json](feature-status.json)). Verified with 47 unit tests (covering backend selection, pinned SHA-256 verification, desktop entry generation, idle-stop logic, VM caps, and policy gates), `obuntu-winapp` doctor/catalog/policy checks on the Dell Precision 7680, and VM runner verification in the practice VM. End-to-end GUI launches using Wine or a user-supplied Windows ISO remain optional until Obuntu's native Windows runtime layer replaces this interim runner.
