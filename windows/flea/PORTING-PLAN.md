# Flea File Manager — Native Windows Porting Plan

Upstream **Flea** (`github.com/thisisgm/flea`, MIT) is Obuntu's default native Rust/GPUI file manager (packaged for Linux in [scripts/build-flea-deb.sh](../../scripts/build-flea-deb.sh)).

Because Flea renders via **GPUI** (Zed's GPU UI framework), and GPUI already ships a first-class **Windows DirectX 11 + DirectWrite + Win32** backend, porting Flea natively to Windows is a focused platform-glue effort rather than a UI rewrite.

## Component Porting Matrix

| Flea Linux Component | Role | Windows Native Equivalent | Status |
|---|---|---|---|
| `flea-gui` (Rust + GPUI) | Columns/list/grid/dual-pane UI, Quick Look, instant search, archive UI, `colors.toml` theme engine | GPUI Windows backend (`dx11` / `DirectWrite` / `windows` crate) | Ready to port behind `#[cfg(target_os = "windows")]` |
| `flea --tui` | Terminal fallback | Native Win32 Console / ConPTY (`crossterm` already cross-platform) | Portable as-is |
| `flea-gio-auth` + GVFS (`smb://`, `sftp://`, `davs://`) | Network shares & auth | Native Windows UNC/SMB (`WNetAddConnection2W` — no FUSE needed for SMB!), `russh`/`sftp` or WinFsp for SFTP/WebDAV | Platform shim needed |
| `flea-udisks` (`udisks2`) | Mounted drives, removable USB, eject | Win32 `GetLogicalDriveStringsW`, `GetDriveTypeW`, `WM_DEVICECHANGE`, `IOCTL_STORAGE_EJECT_MEDIA` | Platform shim needed |
| `wl-clipboard` | File/path copy & paste | Win32 clipboard (`CF_HDROP` + `CF_UNICODETEXT` via `clipboard-win` / `windows` crate) | Platform shim needed |
| XDG Trash (`~/.local/share/Trash`) | Safe delete | Windows Recycle Bin (`IFileOperation::DeleteItem` with `FOF_ALLOWUNDO`) | Platform shim needed |
| `flea-portal` / `FileManager1` D-Bus | Default folder handler & file picker | `HKCU\Software\Classes\Directory\shell\open\command` (handled by `register-flea-handler.ps1`); keep standard `IFileDialog` intact so Win32 apps never break | Folder handler ready |
| Theme sync (`~/.config/flea/colors.toml`) | Live 27-theme Obuntu sync | `%APPDATA%\flea\colors.toml` (generated live by `windows/modules/ThemeSync.psm1`) | Shipped |

## Interim Fallback (Today)

Until an upstream/Obuntu Windows `flea.exe` release binary is published and checksum-pinned:
1. `register-flea-handler.ps1` generates `%LOCALAPPDATA%\Obuntu\bin\obuntu-files.cmd`.
2. When `flea.exe` is installed at `%LOCALAPPDATA%\Obuntu\bin\flea.exe`, `Alt+E` and folder opens launch **Flea**.
3. Otherwise it cleanly falls back to **Yazi** (native Rust terminal file manager installed via `winget`) or stock `explorer.exe`—never leaving the user without a working file manager.
