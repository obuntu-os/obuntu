# Flea File Manager — Native Windows Rust Port (`obuntu-win-files.exe`)

Upstream **Flea** (`github.com/thisisgm/flea`, MIT) is Obuntu's default native Rust file manager (packaged for Linux in [scripts/build-flea-deb.sh](../../scripts/build-flea-deb.sh)).

For **Obuntu for Windows**, we ship a pure native Win32/Rust port directly inside `rust/obuntu-win/obuntu-win-files/` (`obuntu-win-files.exe`, ~469 KB, zero WebView2/.NET/Electron dependencies).

## Shipped Windows Native Parity Matrix

| Flea Linux Component | Role | Windows Native Implementation (`obuntu-win-files.exe`) | Status |
|---|---|---|---|
| `flea-gui` (file browser) | Sidebar Places, file list, instant `/` fuzzy filter, Quick Look text/hex preview (`Space`), New Folder (`N`), Copy/Paste (`C`/`P`), terminal-here (`T`) | Native Win32 GDI/DWM window (`rust/obuntu-win/obuntu-win-files/src/win_gui.rs`) + `--list --json` CLI | **Shipped & Verified** |
| Built-in Image Viewer | Instant media preview (replaces Windows Photos & Paint) | Dynamic `gdiplus.dll` Win32 viewer (`obuntu-win-files.exe --view <image>`, PNG/JPG/BMP/GIF/TIFF/ICO) | **Shipped & Verified** |
| `flea-udisks` (`udisks2`) | Mounted drives & free disk capacity | Live Win32 `GetLogicalDrives` + `GetDiskFreeSpaceExW` in sidebar | **Shipped & Verified** |
| XDG Trash (`~/.local/share/Trash`) | Safe delete | Windows Recycle Bin (`SHFileOperationW` with `FO_DELETE | FOF_ALLOWUNDO`) | **Shipped & Verified** |
| `flea-portal` / `FileManager1` | Default folder handler | `HKCU\Software\Classes\Directory\shell\open\command` registered by `obuntu-win.exe` (keeping `shell32.dll` / `IFileDialog` intact so Win32 Open/Save dialogs never break) | **Shipped & Verified** |
| Theme sync (`colors.toml`) | Live 27-theme Obuntu sync | `%APPDATA%\flea\colors.toml` + `%LOCALAPPDATA%\Obuntu\current\shell.json` | **Shipped & Verified** |
| Network shares (`smb://`) | UNC / SMB share browsing | Native Windows UNC paths (`\\server\share`) supported directly by Win32 filesystem APIs | **Supported** |
