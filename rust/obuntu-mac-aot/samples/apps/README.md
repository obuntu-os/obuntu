# Apple-Free macOS Sample Applications

All five sample applications in this directory (plus the existing 10-file `../gallery/` sample) are real macOS `.app` bundles compiled directly on Linux or Windows with **zero Apple hardware and zero proprietary Xcode/macOS SDK files** using `obuntu-mac-sdk` and `obuntu-mac-build` (`obuntu-mac-aot sdk` / `obuntu-mac-aot build`).

## 1. Generate the Clean-Room macOS 14.0 SDK (~54 ms cold / ~42 ms warm)

```bash
obuntu-mac-aot sdk generate --out ./ObuntuMacOSX.sdk
```

## 2. Build All Universal (`arm64` + `x86_64`) Sample Apps

### `studio/` — `ObuntuStudio.app` (Objective-C AppKit GUI + Store + DMG + PKG)
Native window, menus, controls (`NSButton`, checkbox, `NSSlider`, `NSSegmentedControl`, `NSProgressIndicator`, `NSTextField`), CoreGraphics linear gradients & vector waveforms, `NSAttributedString` typography, Foundation `NSTimer`, and `NSURLSession`:

```bash
obuntu-mac-aot build \
  --name ObuntuStudio --bundle-id org.obuntu.studio \
  --sdk ./ObuntuMacOSX.sdk --arch universal --release --strip --dsym \
  --app-store --dmg --pkg --cache-dir ./cache --timings \
  --framework Cocoa --framework CoreGraphics --framework QuartzCore \
  --out ./dist \
  samples/apps/studio/main.m
```

### `metal_demo/` — `ObuntuMetal.app` (Metal GPU App)
Loads external `shaders.metal` from `Contents/Resources/`, compiles MSL -> SPIR-V -> Vulkan 1.3 via `MTLDevice` / `MTLCommandQueue` / `MTLRenderPipelineState` / `MTLBuffer`, and presents live animated frames on `CAMetalLayer`:

```bash
obuntu-mac-aot build \
  --name ObuntuMetal --bundle-id org.obuntu.metal \
  --sdk ./ObuntuMacOSX.sdk --arch universal --release --dmg --cache-dir ./cache \
  --framework Cocoa --framework QuartzCore --framework Metal \
  --out ./dist \
  samples/apps/metal_demo/main.m samples/apps/metal_demo/shaders.metal
```

### `rust_mac/` — `ObuntuRustApp.app` (Full-`std` Single-File Rust macOS App)
Cross-compiled to both `aarch64-apple-darwin` (`-C target-cpu=apple-m1`) and `x86_64-apple-darwin` (`-C target-cpu=haswell`) in parallel with ThinLTO, linked via pure-Rust `__darwin-ld`, Fat-merged, signed, and packaged:

```bash
obuntu-mac-aot build \
  --name ObuntuRustApp --bundle-id org.obuntu.rustapp \
  --sdk ./ObuntuMacOSX.sdk --arch universal --release --dmg --pkg --cache-dir ./cache \
  --framework Cocoa --framework CoreGraphics \
  --out ./dist \
  samples/apps/rust_mac/main.rs
```

### `cxx_dsp/` — `libobuntu_dsp.dylib` + `ObuntuDsp.app` (C++17 Shared `.dylib` + Objective-C++17 App)
Compiles a Universal C++17 dynamic library (`--dylib`) using our clean-room `<vector>`, `<string>`, `<cmath>`, `<algorithm>` headers, then embeds and signs it inside `ObuntuDsp.app/Contents/Frameworks/libobuntu_dsp.dylib` (`--embed`, `@executable_path/../Frameworks`):

```bash
obuntu-mac-build build \
  --name libobuntu_dsp --dylib --sdk ./ObuntuMacOSX.sdk \
  --arch universal --release --cache-dir ./cache --out ./dist \
  samples/apps/cxx_dsp/dsp_engine.cpp

obuntu-mac-build build \
  --name ObuntuDsp --bundle-id org.obuntu.dsp \
  --sdk ./ObuntuMacOSX.sdk --arch universal --release --app-store --dmg --pkg \
  --embed ./dist/libobuntu_dsp.dylib --cache-dir ./cache \
  --framework Cocoa --framework CoreGraphics \
  --out ./dist \
  samples/apps/cxx_dsp/main.mm
```

### `cargo_mac/` — `ObuntuCargoApp.app` (Multi-File Cargo Project Cross-Build)
Cross-compiles a real multi-file Cargo project (`--cargo`) for both `aarch64-apple-darwin` and `x86_64-apple-darwin` in parallel with ThinLTO:

```bash
obuntu-mac-build build \
  --name ObuntuCargoApp --bundle-id org.obuntu.cargoapp \
  --sdk ./ObuntuMacOSX.sdk --arch universal --release --app-store --dmg --pkg \
  --cargo samples/apps/cargo_mac/Cargo.toml --bin obuntu-cargo-app \
  --cache-dir ./cache --out ./dist
```

## 3. Run Both Slices Natively on `obuntu-mac-aot`

```bash
for app in ObuntuStudio ObuntuMetal ObuntuRustApp ObuntuDsp ObuntuCargoApp; do
  for arch in arm64 x86_64; do
    OBUNTU_MAC_AUTO_CLOSE_MS=1500 \
    OBUNTU_MAC_SCREENSHOT="./dist/${app}-${arch}.png" \
      obuntu-mac-aot exec "./dist/${app}.app" --arch "$arch"
  done
done
```
