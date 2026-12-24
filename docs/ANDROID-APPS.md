# Native Android APK apps on Obuntu

`obuntu-android` brings ChromeOS-grade native Android `.apk` app support to Obuntu using **Waydroid**, Linux `binderfs`, and native Wayland multi-window mode — with **zero VM overhead** and **zero bloat** in Bare installs.

## Architecture

Unlike emulators or virtual machines, Waydroid runs an Android userland inside a lightweight LXC Linux container directly on Obuntu's official Ubuntu 26.04 LTS host kernel and Wayland compositor:

1. **Host kernel `binder_linux` & `binderfs`:** Ubuntu 26.04 LTS already ships `CONFIG_ANDROID_BINDER_IPC=m` and `CONFIG_ANDROID_BINDERFS=m` in its official kernel. `obuntu-android setup` loads `binder_linux` with `devices="binder,hwbinder,vndbinder"` and persists `/etc/modules-load.d/obuntu-android.conf` and `/etc/modprobe.d/obuntu-android.conf`.
2. **100% optional, installed on demand:** Neither `waydroid` nor `lxc` is preinstalled in Bare or Standard images. `obuntu-android setup` configures the official signed Waydroid APT repository (`https://repo.waydro.id`) with pinned GPG fingerprint verification (`7CE0331F71E0A238BB1002D70E406D181DCEE19C`) and graceful Ubuntu codename fallback (`resolute` → `questing` → `noble`), then installs `waydroid` and `lxc` via `pkexec`.
3. **Native Wayland multi-window mode:** Setup sets `persist.waydroid.multi_windows=true` and `persist.waydroid.uevent=true`. Every installed Android app opens as its own native Obuntu Wayland window (not a trapped phone-screen box) and gets a clean launcher entry (`obuntu-android-<app>.desktop` with `StartupWMClass=waydroid.<package>`) so Super+Space, Alt+Tab, and the Dock treat it just like a native Linux app.

## Privacy & image choices

- **Vanilla by default (zero Google telemetry):** `obuntu-android setup` initializes Waydroid with `waydroid init -s VANILLA`. No Google Play Services, no Google account prompts, and no Google telemetry are included. Sideload any `.apk` or install open-source stores like F-Droid.
- **Optional GAPPS:** Only when you explicitly pass `obuntu-android setup --gapps` (or choose **Android with Google Apps (GAPPS)** in the GUI setup wizard) does Obuntu initialize `waydroid init -s GAPPS`.

## Usage

### Double-click any `.apk`
Double-clicking a downloaded `.apk` file in Flea or your browser invokes `obuntu-apk-install.desktop` (`MimeType=application/vnd.android.package-archive;`). Obuntu validates the APK archive, shows a native `obuntu-form` confirmation dialog (never a raw terminal), sets up the Android runtime on first use if needed, installs the app, and adds it directly to Super+Space and the Dock.

### Right-click in Flea
The built-in `obuntu.android` Flea plugin adds **Install Android App (.apk)** to the right-click menu for any `.apk` file, with inline progress and notifications.

### Super+Space desktop menu
Open **Super+Space → Apps → Android apps** to:
- Install an optional Android app store (F-Droid, Aurora Store, or Obtainium — SHA-256 verified)
- Install an Android `.apk` file
- Set up the Android runtime (Vanilla or GAPPS)
- Open installed Android apps
- Start or stop the Android runtime
- Run diagnostics
- Remove Android apps or cleanly reset the runtime

### Command line (`obuntu-android`)

```bash
# Inspect status and diagnostics
obuntu-android status [--json]
obuntu-android doctor [--json]

# Preview or run one-time setup (Vanilla by default; add --gapps for Google Play Services)
obuntu-android setup --dry-run
obuntu-android setup
obuntu-android setup --gapps

# Install, list, launch, and remove APK apps
obuntu-android store list [--json]
obuntu-android store install fdroid [--dry-run] [--json]
obuntu-android install ~/Downloads/F-Droid.apk [--json]
obuntu-android list [--json]
obuntu-android launch org.fdroid.fdroid
obuntu-android remove org.fdroid.fdroid

# Control the Waydroid session
obuntu-android start
obuntu-android stop
```

## APK safety checks

Before passing any `.apk` to Waydroid, `obuntu-android` validates:
- Regular, non-empty `.apk` file within sane size limits
- Valid ZIP archive with an intact `AndroidManifest.xml` at the archive root
- Strict Zip Slip / path traversal rejection (any archive entry with `..`, leading `/`, leading `\`, or drive prefixes is refused)
- Enterprise policy approval

## Enterprise policy gate

Managed machines can disable Android apps, forbid GAPPS images, or enforce allow/block lists via root-owned managed policy files:

- `/etc/obuntu/managed/ai.json`: set `"allow_android_apps": false` (top-level or under `keys`/`settings`)
- `/etc/obuntu/managed/policy.json`: set `settings.allow_android_apps: false` or configure `settings.android_apps`
- `/etc/obuntu/managed/android-apps.json`: dedicated managed policy file

Example `/etc/obuntu/managed/android-apps.json`:

```json
{
  "org": "Acme Corp",
  "android_apps": {
    "enabled": true,
    "allow_android_apps": true,
    "allow_android_stores": true,
    "allow_gapps": false,
    "blocked_apps": ["com.untrusted.*"]
  }
}
```

Policy fails closed: if an existing managed policy file is unreadable or malformed, `setup`, `install`, `start`, and `launch` are refused cleanly.

## Clean removal

To remove all Android launcher entries, extracted icons, and user Android data without touching the base OS:

```bash
obuntu-android remove-all
```

To also remove `/var/lib/waydroid`, kernel module persistence files (`/etc/modules-load.d/obuntu-android.conf`, `/etc/modprobe.d/obuntu-android.conf`), and the Waydroid APT source/keyring:

```bash
obuntu-android remove-all --system
```

## Status

**Experimental.** Unit-tested (covering APK ZIP/traversal validation, `binder_linux` & signed APT repo setup plans, codename fallback, Vanilla vs GAPPS initialization, multi-window properties, install/list/launch/remove lifecycle, Flea plugin protocol, `.desktop` MIME handler, and enterprise policy gates). Live desktop Waydroid verification on hardware/VM is pending.
