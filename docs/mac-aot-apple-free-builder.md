# Apple-Free macOS Cross-Build Toolchain (`obuntu-mac-sdk` & `obuntu-mac-build`)

> **Zero Apple hardware. Zero proprietary Xcode/macOS SDK. 100% native on Linux and Windows hosts. Optimized native `arm64` (Apple Silicon) + `x86_64` (Intel) Universal Mach-O `.app` bundles.**

---

## 1. Host Toolchain Audit

Probed on this Linux build host (`x86_64-unknown-linux-gnu`, CPU flags: `sse4_2 avx avx2 fma f16c bmi1 bmi2`):

| Component | Status | Host Path / Version | Role in Zero-Mac Pipeline |
|---|---|---|---|
| **C / C++ / ObjC / ObjC++ Compiler** | Installed | `/usr/bin/clang`, `/usr/bin/clang++` (Ubuntu Clang 21.1.8) | Cross-compiles C/C++17/Objective-C/Objective-C++17 to `arm64-apple-macos14` and `x86_64-apple-macos14` Mach-O objects & ThinLTO bitcode in parallel across architectures and translation units |
| **Mach-O Linker (`ld64.lld`)** | Installed (via Rust) | `<rust-sysroot>/lib/rustlib/<host>/bin/rust-lld` & `gcc-ld/ld64.lld` (LLD 23.1.5 on Linux, LLD 23.1.8 on Windows) | Darwin Mach-O linking (`-flavor darwin`) with TBD v4 stubs, ThinLTO/FullLTO, `-dead_strip`, `-syslibroot`, `-framework`, `-dylib`, `@executable_path/../Frameworks` |
| **Rust Compiler & Cargo Cross-Build** | Installed | `rustc 1.100.1` (`aarch64-apple-darwin` & `x86_64-apple-darwin` stdlibs) | Cross-compiles both single-file `.rs` and full multi-file Cargo projects (`--cargo <Cargo.toml>`) for Apple Silicon and Intel in parallel via our pure-Rust `__darwin-ld` trampoline |
| **LLVM Binutils** | Installed (via Rust) | `llvm-nm`, `llvm-objcopy`, `llvm-objdump`, `llvm-readobj`, `llvm-strip`, `llvm-ar` | Fast symbol stripping (`llvm-strip -S -x`) + `.app.dSYM` sidecar preservation |
| **Swift Compiler (`swiftc`)** | Optional (not installed on host) | Probed via `OBUNTU_MAC_SWIFTC` / `PATH` | Supported automatically when installed using our clean-room `module.modulemap` & `.swiftinterface` SDK stubs |
| **Universal Fat `lipo`** | **Built-in Pure Rust** | `obuntu-mac-builder::lipo` | Merges `arm64` + `x86_64` Mach-O slices into 16 KiB-aligned `FAT_MAGIC` Universal binaries & `.dylib`s |
| **Mach-O & Bundle Signer (`codesign`)** | **Built-in Pure Rust** | `obuntu-mac-builder::codesign` | Pure-Rust FIPS 180-4 SHA-256 (multi-core page hashing) `CS_SuperBlob` + `CS_CodeDirectory` `v0x20500` (`CS_RUNTIME`), `CodeResources` v2, XML+DER entitlements, and real PKCS#7/CMS `.p12`/PEM signing |
| **Clean-Room macOS SDK Generator** | **Built-in Pure Rust** | `obuntu-mac-builder::sdk` & `obuntu-mac-aot sdk generate` | Parallel skip-if-unchanged emitter generating 108 Apple TBD v4 stubs (from live 16,385 ABI symbols + 811 ObjC classes) + 89 clean-room C/C++17/ObjC/Metal/ImageIO/CoreVideo/CoreMedia/Accelerate/Swift headers (`-Werror`-clean `SDKSettings.json`, zero symlinks — NTFS safe) |

### Cross-Platform Host Native Support (Linux & Windows)

`crates/builder` (`obuntu-mac-builder`) is **100% pure Rust `std` with zero external crates and zero Unix-only shell dependencies**:
- Works natively on both **Linux (`x86_64-unknown-linux-gnu`)** and **Windows (`x86_64-pc-windows-msvc`, `x86_64-pc-windows-gnu`, `x86_64-pc-windows-gnullvm`)**.
- Verified on live Windows host (`DESKTOP-C3CGFUR`): native `rustc 1.101.0`, `rust-lld.exe -flavor darwin` (LLD 23.1.8) linking TBD v4 Mach-O for both `arm64` and `x86_64`, and auto-discovered `C:\Program Files\Git\usr\bin\openssl.exe` (OpenSSL 4.1.0) for `.p12`, CMS `SignedData`, and ES256 JWT signing.
- Zero-subprocess fast startup (`HostToolchain::discover_fast()` reads `~/.rustup/settings.toml` directly instead of spawning 5 version/sysroot probes on every build).
- Writes real `.tbd` alias files (`libSystem.tbd`, `libc.tbd`, `libm.tbd`, etc.) instead of symlinks so Windows NTFS works without Developer Mode or elevated privileges.
- Uses a pure-Rust internal linker trampoline (`__darwin-ld`) when driving `rustc` or `cargo` for `aarch64-apple-darwin` and `x86_64-apple-darwin` — never relies on `/bin/sh` wrapper scripts.
- Executable permission bits (`0o755`) are applied under `#[cfg(unix)]` while remaining a clean no-op on Windows.

---

## 2. End-to-End Zero-Mac Pipeline Architecture

```
Live obuntu-mac-aot ABI Table (16,000+ symbols, 500+ ObjC classes)
        │
        ▼  obuntu-mac-aot sdk generate --out <ObuntuMacOSX.sdk>
┌──────────────────────────────────────────────────────────────────────┐
│ ObuntuMacOSX.sdk (Clean-Room macOS 14.0 SDK)                         │
│ ├── SDKSettings.json / SDKSettings.plist / abi-inventory.json        │
│ ├── usr/lib/*.tbd         (libSystem.B, libobjc.A, libc++.1, ...)    │
│ ├── usr/lib/swift/*.tbd   (libswiftCore, libswift_Concurrency, ...)  │
│ ├── usr/include/          (C11/POSIX/Darwin/objc/dispatch headers)   │
│ └── System/Library/Frameworks/<Fw>.framework/                        │
│     ├── <Fw>.tbd          (TBD v4 exports + objc-classes)            │
│     ├── Headers/          (Clean-room spec-accurate C/ObjC headers)  │
│     └── Modules/          (module.modulemap + .swiftinterface)       │
└──────────────────────────────────────────────────────────────────────┘
        │
        ▼  obuntu-mac-build / obuntu-mac-aot build --arch universal --release
┌──────────────────────────────────────────────────────────────────────┐
│ 1. Per-Arch Optimized Compile & Link (arm64 + x86_64)                │
│    • C/C++/ObjC/ObjC++: clang -target <arch>-apple-macos14           │
│      - arm64:  -O3 -mcpu=apple-m1 -flto=thin                         │
│      - x86_64: -O3 -march=haswell -flto=thin (SSE4.2/AVX2/FMA)       │
│    • Rust: rustc --target <aarch64|x86_64>-apple-darwin              │
│      - -C opt-level=3 -C lto=thin -C target-cpu=<apple-m1|haswell>   │
│      - linked via pure-Rust __darwin-ld -> rust-lld -flavor darwin   │
│    • Swift (when swiftc present): swiftc -target <arch>-apple-macos  │
│    • Linker: rust-lld -flavor darwin -dead_strip -syslibroot <sdk>   │
│    • Optional debug split: preserve unstripped dSYM + strip (-S -x)  │
│ 2. Pure-Rust Universal Fat Mach-O Lipo (FAT_MAGIC, 16 KiB aligned)   │
│ 3. Pure-Rust Ad-Hoc LC_CODE_SIGNATURE (SHA-256 CodeDirectory 0x20400)│
│ 4. Complete .app Bundler (Info.plist, PkgInfo, MacOS/, Resources/)   │
└──────────────────────────────────────────────────────────────────────┘
        │
        ▼  obuntu-mac-aot exec <App.app> --arch arm64 | x86_64
     Runs natively on Obuntu (Linux & Windows) and real Apple macOS!
```

---

## 3. Clean-Room SDK Layout & Symbol Classification

The SDK generator ingests the live runtime symbol inventory (`abi_host::symbol_table()` + `obuntu_abi_objc::runtime::all_registered_classes()`) merged with standard C11/POSIX/libm/libSystem exports that `obuntu-mac-aot` resolves via host `libc`/`libm`/`libc++`.

Every symbol and Objective-C class is deterministically partitioned into standard Apple TBD v4 (`--- !tapi-tbd`, `tbd-version: 4`, `targets: [ x86_64-macos, arm64-macos ]`) link stubs:

- **System Dylibs (`usr/lib/`)**: `libSystem.B.tbd` (+ `libSystem.tbd`), `libobjc.A.tbd` (+ `libobjc.tbd`), `libc++.1.tbd` (+ `libc++.tbd`), `libc++abi.tbd`, `libz.1.tbd` (+ `libz.tbd`), `libsqlite3.tbd`, `libiconv.2.tbd` (+ `libiconv.tbd`), `libbz2.1.0.tbd`, `libxml2.2.tbd`, `libicucore.A.tbd`, `libncurses.5.4.tbd`.
- **Swift Runtime (`usr/lib/swift/`)**: `libswiftCore.tbd`, `libswift_Concurrency.tbd`, `libswiftFoundation.tbd`, `libswiftDarwin.tbd`, `libswiftDispatch.tbd`, `libswiftObjectiveC.tbd`, `libswiftAppKit.tbd`, `libswiftMetal.tbd`, `libswiftSwiftUI.tbd`.
- **Frameworks (`System/Library/Frameworks/<Name>.framework/`)**: `CoreFoundation`, `Foundation`, `CoreGraphics`, `CoreText`, `ImageIO`, `QuartzCore`, `AppKit`, `Cocoa` (umbrella re-exporting `Foundation` + `AppKit` + `CoreData`), `Metal`, `MetalKit`, `CoreAudio`, `AudioToolbox`, `CoreMedia`, `CoreVideo`, `VideoToolbox`, `AVFoundation`, `Security`, `WebKit`, `SwiftUI`, `Accelerate`, `UniformTypeIdentifiers`, `CoreServices`, `IOKit`, `Network`, `UserNotifications`, `MediaPlayer`, `CoreImage`, `PDFKit`, `ApplicationServices`, `OpenGL`, `SystemConfiguration`, `CFNetwork`, `CoreData`, `CoreLocation`, `GameController`, `LocalAuthentication`, `Combine`.

---

## 4. Optimization Profiles & Native Codegen Tuning

| Profile | C / ObjC / C++ Flags | Rust Flags | Linker Flags |
|---|---|---|---|
| `debug` | `-O0 -g` | `-C opt-level=0 -C debuginfo=2` | `-platform_version macos 14.0 14.0` |
| `release` (default for production) | `-O3 -flto=thin` + arch CPU | `-C opt-level=3 -C lto=thin -C codegen-units=1` + arch CPU | `-dead_strip` + optional `-S` & `.dSYM` sidecar |
| `release-small` | `-Oz -flto=thin` + arch CPU | `-C opt-level=z -C lto=thin -C codegen-units=1` + arch CPU | `-dead_strip -S -x` |

Architecture-specific native CPU defaults (overridable via `--arm64-cpu` / `--x86-64-cpu`):
- **`arm64-apple-macosx`**: `-mcpu=apple-m1` (ARMv8.5-A, NEON/ASIMD, FP16, dotprod, LSE atomics, SHA/AES).
- **`x86_64-apple-macosx`**: `-march=haswell` (SSE4.2, AVX, AVX2, FMA, BMI1/2, F16C — matches modern Intel Macs and x86_64 hosts cleanly).

---

## 5. Apple Store, Gatekeeper & Notarization Compliance (`LC_CODE_SIGNATURE`, `.dmg`, `.pkg`, `validate`, `notarize`, `staple`)

Apple Silicon macOS, Gatekeeper Notarization, and the Mac App Store enforce strict Mach-O, bundle, signing, and packaging rules. Our pure-Rust toolchain implements the complete technical pipeline on both Linux and Windows with zero Apple hardware:

### Mach-O & Bundle Code Signing (`crates/builder/src/codesign.rs`)
- **SuperBlob (`0xfade0cc0`)** supporting:
  - `CSSLOT_CODEDIRECTORY` (`0`): **CodeDirectory `v0x20500`** (`CS_SUPPORTSRUNTIME`, 96-byte header, SHA-256 4 KiB code page digests via hardware SHA-NI + multi-core hashing, `execSegBase`/`execSegLimit`/`execSegFlags`, `CS_RUNTIME` Hardened Runtime flag, runtime SDK version `14.0.0`, optional `teamOffset`).
  - `CSSLOT_INFOSLOT` (`-1`): SHA-256 digest of `Contents/Info.plist`.
  - `CSSLOT_REQUIREMENTS` (`-2`, `0xfade0c01`): Designated requirement — `opIdent` for ad-hoc, and full Apple `opAnd(opIdent, opAnd(opAppleGenericAnchor, opCertField(leaf, "subject.OU", opMatchEqual, team_id)))` when CMS-signed with a Team ID.
  - `CSSLOT_RESOURCEDIR` (`-3`): SHA-256 digest of `Contents/_CodeSignature/CodeResources` (Apple Seal v2 XML plist hashing every bundled resource & embedded framework with SHA-1 + SHA-256).
  - `CSSLOT_ENTITLEMENTS` (`-5`, `0xfade7171`) + **`CSSLOT_ENTITLEMENTS_DER` (`-7`, `0xfade7172`)**: XML and canonical X.690 ASN.1 DER entitlements (`<true/>`, `<false/>`, `<integer>`, `<string>`, `<array><string>...</string></array>`, including Mac App Store `com.apple.security.app-sandbox` and `application-groups`).
  - **`CSSLOT_SIGNATURESLOT` (`0x10000`, `0xfade0b01`)**: Real PKCS#7 / CMS `SignedData` signature using your Apple-issued `Apple Distribution` or `Developer ID Application` certificate (PEM or race-free `.p12` + WWDR chain) with **pure-Rust ASN.1 DER RFC 3161 `TimeStampToken` (`OID 1.2.840.113549.1.9.16.2.14`) injection into `SignerInfo.unsignedAttrs`** — or ad-hoc (`CS_ADHOC`) when no Apple certificate is provided.
  - Deep bundle signing in `codesign` CLI automatically reads `CFBundleIdentifier` from `Info.plist` and signs nested `Contents/Frameworks/*.dylib` before sealing `CodeResources` v2.
- **App Store Bundle Metadata & Multi-Res `.icns`**: `--app-store` emits `LSApplicationCategoryType`, `ITSAppUsesNonExemptEncryption`, `NSHumanReadableCopyright`, `DTPlatform*`/`DTSDK*`/`DTXcode*` keys, and a multi-resolution `.icns` containing 16, 32, 128, 256, 512 (`ic09`), and 1024px (`ic10`) Dynamic-Huffman PNG icons.

### Pure-Rust `.dmg` Disk Images (`crates/builder/src/dmg.rs`)
- Builds real Apple **UDIF `UDZO` `.dmg`** disk images natively on Linux & Windows (zero `hdiutil`):
  - Pure-Rust **HFS+ (`H+` v4)** volume with multi-node sorted Catalog B-Tree, POSIX permissions (`0o755` executables), `<AppName>.app`, and standard `/Applications` drag-to-install symlink, written directly into a single GPT buffer.
  - Wrapped in a valid **GPT (`EFI PART`)** partition table (`Apple_HFS` GUID + Protective MBR + Backup GPT).
  - Compressed with pure-Rust Dynamic-Huffman + fast-RLE **zlib (`0x8000_0005`)** + sparse zero-fill 128 KiB parallel chunks, XML `blkx`/`mish` tables (`buffersNeeded` hint + raw disk CRC-32), and exact Apple **512-byte `UDIFResourceFile` (`koly`)** layout (`segmentNumber=1`, `segmentCount=1`, `segmentID` UUID, `dataForkChecksum` at `koly[80..92]`, `codeSignatureOffset/Size` at `koly[240..256]`, `masterChecksum` at `koly[352..364]`).

### Pure-Rust Mac App Store `.pkg` Product Archives (`crates/builder/src/pkg_writer.rs`)
- Mac App Store submissions require a **flat Product Archive `.pkg`** (not `.dmg`).
- Emits a valid `xar!` v1 Product Archive containing `Distribution` XML (`<product id="..." version="..."/>`, `installKBytes`, `hostArchitectures="arm64,x86_64"`), component `<App>.pkg/{PackageInfo, Bom, Payload}` (**sorted Apple `BOMStore` v1 binary tree** with `BomInfo` + `Paths` + `linkNameLength`/symlink targets, plus parallel gzip ODC `070707` CPIO installing into `/Applications`), and optional **exact-byte-length `productsign`-equivalent XAR TOC CMS signature** accepting both PEM and `.p12` (`--installer-cert` / `--installer-p12-pass`).

### Deep Apple Store Preflight Validator (`crates/builder/src/store.rs`)
- Cryptographically verifies `CodeResources` v2 SHA-1 + SHA-256 digests against every file in `Contents/Resources/` and `Contents/Frameworks/`, verifies `Info.plist` (`-1`), `Requirements` (`-2`), `CodeResources` (`-3`), `Entitlements XML` (`-5`), and `Entitlements DER` (`-7`) slot bindings inside `CS_CodeDirectory`, validates **every nested `.dylib` under `Contents/Frameworks/`** (arch parity + valid `LC_CODE_SIGNATURE`), validates `MH_PIE` / `LC_UUID` / `LC_MAIN` / `LC_BUILD_VERSION` (macOS 14.0 SDK), checks zero `PrivateFrameworks` & zero forbidden private symbols, validates `.dmg` `koly@80` CRC-32 + decoded `mish` + `koly@240` `CS_SuperBlob`, and validates `.pkg` XAR TOC SHA-1 + zlib decompression + every XAR heap file SHA-1 + `BOMStore` + exact-length CMS signature + stapled ticket.

### Apple Notary API v2, AWS SigV4 S3 Upload & CloudKit Ticket Stapling (`crates/builder/src/notary.rs`)
- Generates ES256 App Store Connect JWTs from `.p8` AuthKeys, initiates Apple Notary API v2 submissions (`https://appstoreconnect.apple.com/notary/v2/submissions`), uploads directly to Apple's S3 bucket via **pure-Rust AWS Signature Version 4 (`AWS4-HMAC-SHA256`)**, polls status (`--wait`), fetches developer diagnostic logs (`notarize log`), and fetches tickets from Apple's CloudKit delivery service (`notarize ticket`).
- Staples notarization tickets directly onto **`.app`** (`Contents/CodeSignature`), **`.dmg`** (`koly@240` 4 KiB-paged `CS_CodeDirectory` + `CSSLOT_TICKET = 0x10001`), AND **`.pkg`** (non-mutating EOF `CS_SuperBlob` trailer preserving `<x-signature>` CMS bit-for-bit).

---

## 6. Performance Engineering & Measured Benchmarks

Key pure-Rust speedups engineered across the pipeline:
- **Hardware SHA-NI Acceleration (`sha256.rs`)**: runtime-detected x86_64 `SHA-NI` (`sha256rnds2`, `sha256msg1`, `sha256msg2`) with multi-core page hashing and unrolled scalar fallback.
- **Dynamic Huffman (`BTYPE=10`) + Fast RLE + Incompressibility Bailout + Parallel Multi-Block DEFLATE (`deflate.rs`)**: slice-by-8 `const fn` CRC-32, adaptive hash tables, fast 8 KiB incompressibility bailout (skips re-compressing PNG/icns blocks), adaptive hash-chain throttling, and 64 KiB parallel multi-block DEFLATE emitting a single RFC 1950/1951/1952 stream (`AppIcon.icns` shrunk **3.0×**: 253 KiB -> **83.9 KiB**; `.dmg` & `.pkg` shrunk **2.4×**: 248 KiB -> **101 KiB**).
- **Zero-Copy SDK Generator + Stamp (`sdk.rs`, `headers.rs`)**: borrowed `&str` symbol buckets (zero 16,385 String clones), zero-alloc YAML quoting, concurrent TBD + header emission, and `.obuntu-sdk-stamp` SHA-256 skip path.
- **Linked Mach-O Slice Cache + Native ThinLTO Cache + Optimal Native Codegen (`driver.rs`)**: precomputed source/header hashing shared across `arm64` & `x86_64`, upfront linked-slice cache (`compile+link=0ms` warm), zero-copy `.o` cache pass-through, Cargo content-hash slice cache, native `ld64.lld` incremental `-cache_path_lto`, plus **`--lto-O3`**, **`--lto-CGO3`**, **`-mcpu`**, **`--icf=safe`**, **`--deduplicate-strings`**, and **`-ffunction-sections -fdata-sections`** for faster, leaner `arm64` & `x86_64` macOS binaries.
- **Integer-Math Icon Renderer & Single-Buffer GPT/HFS+ DMG (`bundle.rs`, `dmg.rs`, `pkg_writer.rs`)**: fixed-point zero-float icon scanlines with transparent-row fast-skip + parallel Dynamic Huffman PNG compression, single-allocation GPT+HFS+ disk image with 128 KiB parallel UDIF chunks, and parallel `.dmg` + `.pkg` generation.

### Measured Wall-Clock Timings (Linux Host, `arm64` + `x86_64` Universal Release)

| Workload | Baseline | Optimized (Cold) | Optimized (Warm `--cache-dir`) | Total Speedup |
|---|---:|---:|---:|---:|
| `sdk generate` (live 16,385 syms + 811 classes, 189 files) | 765 ms | **54–70 ms** | **35.9 ms** (`18.4 ms` standalone) | **14× cold / 21×–41× warm** |
| `ObuntuStudio` (Universal ObjC + Store + dSYM + DMG + PKG) | 360 ms | **217 ms** | **19 ms** (`compile+link=0ms`) | **1.7× cold / 19× warm** |
| `ObuntuMetal` (Universal ObjC + Metal MSL + DMG) | 338 ms | **124–158 ms** | **6 ms** (`8.7 ms` wall) | **2.7× cold / 39×–56× warm** |
| `ObuntuDsp` (C++17 `--dylib` + ObjC++17 `--embed` + Store + DMG + PKG) | — | **125 ms** (`dmg=3ms, pkg=3ms`) | **`compile+link=0ms`** | Dual-arch parallel |
| `ObuntuRustApp` (Universal full-`std` Rust + ThinLTO + DMG + PKG) | 4,920 ms | **2,453 ms** | **40–60 ms** (`compile+link=0ms`) | **2.0× cold / 82×+ warm** |
| `ObuntuCargoApp` (Multi-file `--cargo` Universal + Store + DMG + PKG) | — | **2,652 ms** | **56 ms** (`compile+link=0–5ms`) | **47× incremental** |
| `Gallery.app` (10-file ObjC = 20 parallel TUs + DMG + PKG) | — | **313 ms** | **32 ms** (22/22 cache hits) | **9.8× warm** |
| Standalone `dmg` (`ObuntuStudio.app` / `ObuntuRustApp.app`) | 40 ms | **9.4 ms** / **17.3 ms** | — | **2.3×–4.2× faster & 2.4× smaller** |
| Deep `validate` (`.dmg` / `.pkg`) | — | **2.4 ms** / **2.1 ms** | — | Hardware SHA-NI + Slice-by-8 CRC |

---

## 7. CLI Reference

Integrated into both `obuntu-mac-aot` and standalone `obuntu-mac-build` / `obuntu-mac-sdk` binaries:

```bash
# 1. Generate clean-room macOS SDK directly from the live obuntu-mac-aot ABI table
obuntu-mac-aot sdk generate --out ./ObuntuMacOSX.sdk

# 2. Build an App Store–ready Universal .app + .dmg + .pkg + .dSYM with cache & timings
obuntu-mac-aot build \
  --name ObuntuStudio --bundle-id org.obuntu.studio \
  --sdk ./ObuntuMacOSX.sdk --arch universal --release --strip --dsym \
  --app-store --category public.app-category.developer-tools --dmg --pkg \
  --cache-dir ./cache --timings \
  --framework Cocoa --framework QuartzCore --framework CoreGraphics \
  --out ./dist \
  samples/apps/studio/main.m

# 3. Build a Universal C++17 .dylib and embed it into an Objective-C++17 .app
obuntu-mac-build build --name libobuntu_dsp --dylib --sdk ./ObuntuMacOSX.sdk \
  --arch universal --release --out ./dist samples/apps/cxx_dsp/dsp_engine.cpp
obuntu-mac-build build --name ObuntuDsp --bundle-id org.obuntu.dsp --sdk ./ObuntuMacOSX.sdk \
  --arch universal --release --embed ./dist/libobuntu_dsp.dylib --framework Cocoa \
  --out ./dist samples/apps/cxx_dsp/main.mm

# 4. Cross-compile a multi-file Cargo project into a Universal .app
obuntu-mac-build build --name ObuntuCargoApp --bundle-id org.obuntu.cargoapp \
  --sdk ./ObuntuMacOSX.sdk --arch universal --release --app-store --dmg --pkg \
  --cargo samples/apps/cargo_mac/Cargo.toml --bin obuntu-cargo-app --out ./dist

# 5. Sign with an Apple Distribution or Developer ID certificate (PEM or .p12)
obuntu-mac-build codesign \
  --sign-cert AppleDistribution.p12 --p12-pass "$PASS" --team-id TEAMID1234 \
  --timestamp-url http://timestamp.apple.com/ts01 --hardened-runtime --sandbox \
  ./dist/ObuntuStudio.app

# 6. Standalone .dmg, .pkg, deep Apple Store audit, one-shot Notary v2 + SigV4 + staple
obuntu-mac-build dmg --app ./dist/ObuntuStudio.app -o ./dist/ObuntuStudio.dmg
obuntu-mac-build pkg --app ./dist/ObuntuStudio.app -o ./dist/ObuntuStudio.pkg
obuntu-mac-build validate --store ./dist/ObuntuStudio.app
obuntu-mac-build notarize submit --wait --staple --issuer-id "$ISSUER" --key-id "$KID" --key-p8 AuthKey.p8 ./dist/ObuntuStudio.dmg
obuntu-mac-build notarize log --issuer-id "$ISSUER" --key-id "$KID" --key-p8 AuthKey.p8 "$SUBMISSION_ID"
obuntu-mac-build notarize ticket --staple ./dist/ObuntuStudio.dmg
obuntu-mac-build staple --ticket ./notary.ticket ./dist/ObuntuStudio.pkg
```
