# Flea File Manager — Native Windows Rust Port (`obuntu-win-files.exe`)

Upstream **Flea** (`github.com/thisisgm/flea` / `github.com/obuntu-os/flea`, MIT) is Obuntu's default native Rust file manager (packaged for Obuntu Linux in [scripts/build-flea-deb.sh](../../scripts/build-flea-deb.sh)).

For **Obuntu for Windows**, we ship a pure native Win32/Rust port directly inside `rust/obuntu-win/obuntu-win-files/` (`obuntu-win-files.exe`, ~380 KB, <5 MB RAM, zero WebView2/.NET/Electron dependencies) with **exact Flea 0.6.0 config, UI/UX, and Plugin Protocol v1 parity**.

## Shipped Windows Native Parity Matrix

| Flea Component | Role | Windows Native Implementation (`obuntu-win-files.exe`) | Status |
|---|---|---|---|
| `flea-gui` (views & navigation) | Tabs (`Ctrl+T`/`Ctrl+W`), Back/Forward/Up, clickable Breadcrumbs, List (`1`), Grid (`2`), Miller Columns (`3`), Dual-Pane (`F3`/`Tab`/`F5`), instant `/` or `Ctrl+F` fuzzy filter, Shelf staging bar (`S`), Color Tags (`Ctrl+1..6`), crisp vector icons | Double-buffered Win32/DWM GUI (`rust/obuntu-win/obuntu-win-files/src/win_gui.rs`) + `--list --json` CLI | **Shipped & Verified** |
| Flea Plugin Protocol v1 (`PLUGINS.md`) | `manifest.json` (`schemaVersion: 1`), JSON-lines stdio `protocolVersion: 1` (`hello` -> `ready`, `section` -> `rail-section` sidebar rows, `run` -> `menu-action` context menu items), Settings > Plugins drawer (`Ctrl+,`) | `rust/obuntu-win/obuntu-win-core/src/flea_compat.rs` + `flea plugin list|validate|add|enable|disable|remove` CLI | **Shipped & Verified** |
| Quick Look & Image Viewer | Inline image thumbnails + text/hex preview (`Space`) + standalone viewer (replaces Windows Photos & Paint) | Dynamic `gdiplus.dll` inline preview + `obuntu-win-files.exe --view <image>` (PNG/JPG/BMP/GIF/TIFF/ICO) | **Shipped & Verified** |
| `flea-udisks` (`udisks2`) | Mounted drives & free disk capacity | Live Win32 `GetLogicalDrives` + `GetDiskFreeSpaceExW` in sidebar | **Shipped & Verified** |
| XDG Trash (`~/.local/share/Trash`) | Safe delete | Windows Recycle Bin (`SHFileOperationW` with `FO_DELETE \| FOF_ALLOWUNDO`) | **Shipped & Verified** |
| `flea-portal` / `FileManager1` | Default folder handler | `HKCU\Software\Classes\Directory\shell\open\command` registered by `obuntu-win.exe` (keeping `shell32.dll` / `IFileDialog` intact) | **Shipped & Verified** |
| Config & Theme sync | Exact flat `~/.config/flea/colors.toml` + `config.toml` + `tags.json` | Reads/hot-reloads `~/.config/flea/colors.toml` (exact flat format synced by `obuntu-theme-set`) + `%APPDATA%\flea\colors.toml` | **Shipped & Verified** |
| Network shares (`smb://`) | UNC / SMB share browsing & `rail-section` links | Converts `smb://host/share` to native Windows UNC (`\\host\share`) | **Shipped & Verified** |

## Future Upstream Fork Roadmap (`obuntu-os/flea` GPUI DX11 Backend)

Upstream `thisisgm/flea` (5,633 `.rs` files) currently pins `thisisgm/gpui-omarchy` (`features = ["wayland", "x11"]`) and calls Linux-only APIs (`std::os::unix`, `libc`, `rustix`, `x11rb`, `zbus`, `UDisks2`, `GVFS`, `inotify`) across **722 source files**. If we later add a native Windows platform backend directly to `obuntu-os/flea`, the required abstraction seams are:
1. Switch `gpui` / `gpui_platform` dependencies on `cfg(windows)` to upstream Zed `gpui` (DirectX 11 / Direct2D).
2. Abstract filesystem watching (`inotify` -> `ReadDirectoryChangesW`), descriptor-relative `openat`/`stat` (`rustix` -> Win32 `CreateFileW` / `GetFileInformationByHandle`), and Trash (`SHFileOperationW`).
3. Replace D-Bus (`zbus`), `UDisks2`, `GVFS`, and `x11rb` helpers with Win32 `GetLogicalDrives`, `WNet`, and native Windows clipboard/portal shims.
4. Keep `manifest.json` (`protocolVersion: 1`), `~/.config/flea/colors.toml`, and `config.toml` 100% shared with our current `obuntu-win-files.exe`!
