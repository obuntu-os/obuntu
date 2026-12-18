# obuntu-mac: run macOS apps natively on Obuntu

No VM, no Wine, no third-party code (zero crates). Mac machine code runs directly on the CPU;
Obuntu supplies its own Rust implementation of the macOS libraries the app links.

```
obuntu-mac extract <file.pkg|file.dmg> <outdir>   # own zlib/bzip2/xz/xar/cpio/UDIF/HFS+ readers
obuntu-mac inspect <dir|binary>                   # archs, min macOS, Apple libraries, imports
obuntu-mac run <Mac executable> [args]            # native Mach-O loader (dyld) + macOS layer
obuntu-mac open <App.app> [args]                   # run a bundle's CFBundleExecutable
obuntu-mac bundle-info <App.app>                   # name/bundle_id/version/executable/icon
obuntu-mac icon <file.icns> <out.png>              # largest PNG inside an .icns
```

## Supported Mac apps in Apps
`/usr/share/obuntu/mac-apps.json` lists the Mac apps Obuntu supports (Spotify, Microsoft Teams).
Install › Apps › "<name> (Mac App, Experimental)" runs `obuntu-install-item mac-<id>`, which adds
Mac app compatibility if needed, then `obuntu-mac-app install <id>`: official vendor HTTPS download,
unpacked by obuntu-mac's own readers, installed to `~/Applications/Mac/`, real icon + a
`~/.local/share/applications/obuntu-mac-<id>.desktop` entry, so it shows in Apps and the dock
(StartupWMClass = bundle id). Launching runs `obuntu-mac-app open <id>`; output goes to
`~/.local/state/obuntu-mac/<id>.log` and an early stop raises a notification with the reason.
Remove › "<name> (Mac App)" removes it.

Debug: `OBUNTU_MAC_DEBUG=1` (images loaded), `OBUNTU_MAC_MISSING=<file>` (every macOS call
not implemented yet, written after loading), `OBUNTU_MAC_TRACE=1` or `=<text>` (log every
imported call, by thread). A crash prints the Mac image+offset (or Linux library!symbol) and the instruction bytes;
`OBUNTU_MAC_KEEP_CRASH_HANDLER=1` keeps that report even when the app installs its own handler.
Each thread running Mac code gets macOS thread-specific data at %gs (`frameworks/tsd.rs`).
Memory is W^X: generated code pages are never writable and executable at once (`wx.rs`). A call that is not implemented stops the program
with a message naming it.

## Layout
- `loader.rs`: dyld: maps images, classic + chained fixups, two-level namespace, @rpath,
  export tries, re-exports, TLV, initialisers, dlopen/dlsym of Mac libraries.
- `libsystem.rs`: libSystem core (malloc zones, pthread signature fix-ups, open() flags, TLV).
- `frameworks/<name>.rs`: one module per macOS library; each exposes `resolve(name)`.
- `desktop.rs`: Obuntu integration (web links -> the default browser from Default apps).

System libraries that ship with Ubuntu or the Linux kernel may be used (e.g. LLVM libc++ for
Apple's libc++: `frameworks/libcxx.rs`, packages libc++1 + libc++abi1 on the ISO).

Rules: generic for any Mac app (no per-app code); x86_64 Mac code only (arm64-only apps
need a translator, later); Experimental until real apps run end to end.

## Optional install
Not installed by default. Tick "Mac app compatibility" in the installer/customizer, or add it
later from Install › Mac App Compatibility (`obuntu-install-item mac-apps`); remove it from
Remove › Mac App Compatibility. Package: `obuntu-mac` (x86_64), built by
`scripts/build-obuntu-mac-deb.sh`; depends on Ubuntu's libc++1 + libc++abi1.

## Speed: as fast as on a Mac, using the GPU when there is one
- Mac code is never emulated: it runs at native CPU speed.
- Metal -> Vulkan, on the strongest GPU present (discrete NVIDIA/AMD first, via PRIME offload
  like `obuntu-gpu-run`); shaders translated once and cached on disk.
- Core Animation / window drawing composited on the GPU (Vulkan), presented as Wayland surfaces.
- VideoToolbox (video decode/encode) -> VA-API / NVDEC / NVENC hardware.
- Accelerate / vImage / BNNS -> the CPU's widest SIMD (AVX2/AVX-512) and Vulkan compute.
- CoreML -> Obuntu's local AI runtime on the GPU/NPU.
- Per-machine tuning from Obuntu's hardware profile (core count, GPU, memory).

## Obuntu integration (never GNOME UI)
- Keychain (Security.framework SecItem*/SecKeychain*) -> the Secret Service store
  (org.freedesktop.secrets over D-Bus) that Obuntu's own tools use via `secret-tool`
  (attributes `service`=`obuntu-mac`, `bundle`=<bundle id>, `account`, `server`...), unlocked at
  login by greetd PAM. Same store as obuntu-ai / obuntu-vpn; no GNOME screens.
- Password / permission prompts (SecurityAgent, camera/mic/screen access) -> Obuntu's own
  forms (`obuntu-form`) and privacy controls, never zenity/GNOME dialogs.
- Web links -> the default browser from Default apps; files -> obuntu-default-apps.

## No WebKit
- App drawing (AppKit, Core Animation, Metal) goes straight to the GPU through Obuntu's own
  Vulkan compositor; no GPUI or other toolkit in between.
- Apps that bring their own engine (Spotify: Chromium Embedded Framework; Teams: Edge
  WebView2) keep it; their Metal/IOSurface/CALayer output uses the same Vulkan path.
- WKWebView / SFSafariViewController / ASWebAuthenticationSession: backed by the user's default
  browser engine (Zen = Gecko), never WebKit. The page runs in a linked default-browser window
  with a per-app profile, driven over WebDriver BiDi (navigation, script evaluation, message
  handlers, sign-in redirect capture). Works with any default browser that speaks BiDi.
- JavaScriptCore C/ObjC API -> QuickJS from Ubuntu's libquickjs package (static library linked
  into obuntu-mac at build time, ~600 KB, MIT). Not SpiderMonkey: kept small and fast to start.
  Build dependency: libquickjs (Ubuntu universe).
