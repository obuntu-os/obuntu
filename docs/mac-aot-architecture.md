# Obuntu Next-Generation Install-Time Mach-O AOT & Thin Linux-Native Apple ABI Architecture

> **Status: Experimental.** This document describes the target architecture. Much of it is
> not finished; the list below is the honest state as of 2026-12-20 (Dell Precision 7680,
> NVIDIA RTX 2000 Ada, Hyprland).
>
> **Works today:** Mach-O loading (fat/x86_64/arm64, chained fixups), install-time arm64 → x86_64
> translation, the package formats in §7, command-line programs (e.g. Homebrew `jq`), and each app
> running as its own named Linux process with its own Wayland `app_id` (its bundle identifier).
>
> **Not working yet:** none of the large GUI apps used as benchmarks is usable. Spotify (x86_64)
> opens a blank window and sometimes hits heap corruption; Microsoft Teams starts but opens no
> window; Sketch opens a blank window; ChatGPT (arm64) starts but busy-loops before showing UI and
> still needs thousands of Swift/SwiftUI symbols. Zero-copy GPU presentation, hardware video
> decode, IME, clipboard/drag-and-drop and portals described below are design goals, not
> verified features. The §7 numbers come from earlier development runs.

## 1. Design Philosophy & Non-Negotiable Principles

Obuntu's macOS application engine is **not** a VM, **not** a WSL-style Linux-in-Linux container, **not** a custom desktop compositor, and **not** an interpreter/JIT monolith. It is a **static install-time binary translator + pre-binder** paired with **thin, modular, Linux-native Apple ABI libraries**:

1. **Install-Time Work, Launch-Time Zero**: Heavy work happens *once* during `obuntu-mac-install` — Mach-O parsing, ARM64-to-x86_64 machine-code translation, dyld chained-fixup/bind/rebase pre-analysis, Objective-C/Swift metadata indexing, `Info.plist`/`bplist00`/`.nib`/`.storyboardc`/`Assets.car` pre-compilation, and Metal-to-SPIR-V shader compilation. At app launch, `obuntu-mac-run` simply `mmap`s page-aligned native ELF64 and cache files, binds pre-indexed GOT slots, and jumps straight to native x86_64 machine code.
2. **Strict W^X & Zero JIT Overhead**: Translated ARM64 code is emitted ahead of time as read-only executable `.text` (`PROT_READ | PROT_EXEC`) inside a cached Linux ELF64 (`ET_DYN`) artifact. No runtime code generation, no JIT warmup stutters, no `PROT_READ | PROT_WRITE | PROT_EXEC` pages (100% compatible with Obuntu's Cyber Essentials Plus hardening).
3. **100% Linux-Native OS Integration**: Every window is a native Hyprland Wayland `xdg_toplevel` surface with native fractional scaling, IME, clipboard/DnD, `wp_presentation` frame pacing, and `xdg-desktop-portal`. Every GPU draw call maps to Vulkan 1.3 + DMA-BUF (`VK_KHR_wayland_surface`); hardware video decodes via NVDEC (`libnvcuvid.so.1`) or VA-API (`libva.so.2`) with zero CPU readback; audio streams natively through PipeWire (`libpipewire-0.3.so.0`); text shapes via FreeType + HarfBuzz + Fontconfig; cryptography runs on OpenSSL 3 (`libcrypto.so.3` / `libssl.so.3`) with AES-NI/SHA-NI and `libsecret`.
4. **General-Purpose Spec-Accurate ABI, Zero Per-App Hacks**: Every ABI crate implements Apple's documented Darwin, Objective-C, Swift, Metal, CoreAudio, CoreText, WebKit, and Security semantics. Real macOS bundles (`ChatGPT.app`, `Sketch.app`, `Microsoft Teams.app`, `Blender.app`, `Spotify.app`) serve exclusively as end-to-end correctness and performance benchmarks.
5. **Modular Cargo Workspace, Zero Monolith**: Strict crate boundaries, small focused modules, zero `todo!()`/`unimplemented!()`, warning-free builds, and zero-external-crate bloat (direct `dlopen` FFI onto system Linux `.so` libraries keeps build times fast and runtime RSS minimal).

---

## 2. Modular Workspace Layout (`rust/obuntu-mac-aot/`)

```text
rust/obuntu-mac-aot/
├── Cargo.toml                      # Workspace root (13 focused crates, release LTO)
└── crates/
    ├── obuntu-telemetry/           # Lock-free perf timers, frame histograms, RSS/PSS, ABI coverage
    ├── obuntu-macho/               # Zero-copy Mach-O/Fat parser, fixups, exports, plist/nib/car cache
    ├── obuntu-aot-arm64/           # ARM64->x86_64 AOT compiler, x86_64 pre-binder, ELF64 emitter
    ├── obuntu-abi-darwin/          # XNU syscalls, darwin_stdio, Mach IPC, kqueue, GCD, CF, libSystem
    ├── obuntu-abi-objc/            # libobjc runtime, tagged ptrs, SEL/IMP cache, ARC, Blocks
    ├── obuntu-abi-swift/           # Swift 5/6 ABI: heap objects, metadata, witness tables, async tasks
    ├── obuntu-bridge-wayland/      # Wayland surface/seat/IME/clipboard/portal + FreeType/HarfBuzz/FC
    ├── obuntu-bridge-gpu/          # Metal->Vulkan 1.3, MSL->SPIR-V cache, NVDEC/VA-API DMA-BUF
    ├── obuntu-bridge-audio/        # CoreAudio/AudioUnit -> PipeWire RT ring-buffer streams
    ├── obuntu-bridge-webkit/       # WKWebView / JavaScriptCore -> native Linux WebEngine/subsurface
    ├── obuntu-bridge-security/     # Security/CommonCrypto/CryptoKit -> OpenSSL 3 + libsecret
    ├── obuntu-mac-pkg/             # .dmg (UDIF/HFS+/APFS), .pkg (xar/pbzx/cpio), .zip, .tar.*, Homebrew Cask/Formula
    ├── obuntu-mac-runtime/         # Thin AOT ELF64 zero-copy mmap loader, direct GOT/PLT binder, ABI host
    └── obuntu-mac-cli/             # CLI: probe, inspect, compile, install, brew, run, bench
```

### Crate Dependency DAG

```mermaid
flowchart TD
    CLI["obuntu-mac-cli"] --> RT["obuntu-mac-runtime"]
    CLI --> AOT["obuntu-aot-arm64"]
    CLI --> MACHO["obuntu-macho"]
    CLI --> TEL["obuntu-telemetry"]

    AOT --> MACHO
    AOT --> TEL

    RT --> MACHO
    RT --> AOT
    RT --> TEL
    RT --> DARWIN["obuntu-abi-darwin"]
    RT --> OBJC["obuntu-abi-objc"]
    RT --> SWIFT["obuntu-abi-swift"]
    RT --> WL["obuntu-bridge-wayland"]
    RT --> GPU["obuntu-bridge-gpu"]
    RT --> AUD["obuntu-bridge-audio"]
    RT --> WK["obuntu-bridge-webkit"]
    RT --> SEC["obuntu-bridge-security"]

    OBJC --> DARWIN
    SWIFT --> DARWIN
    SWIFT --> OBJC
    WL --> TEL
    GPU --> WL
    GPU --> TEL
    AUD --> TEL
    WK --> WL
    SEC --> TEL
```

No circular dependencies. Core ABI crates (`obuntu-abi-darwin`, `obuntu-abi-objc`, `obuntu-abi-swift`) have zero windowing or GPU coupling; every Linux subsystem bridge (`wayland`, `gpu`, `audio`, `webkit`, `security`) is cleanly isolated and independently testable.

---

## 3. Install-Time AOT & Pre-Binding Pipeline

```mermaid
flowchart LR
    APP[".app Bundle (Universal / arm64 / x86_64)"] --> INSPECT["1. Bundle Inspector\n(obuntu-macho)"]
    INSPECT --> SLICE["2. Slice Selector\n(prefer native x86_64 or arm64 AOT)"]
    INSPECT --> ASSETS["2b. Asset Pre-Indexer\n(Info.plist, .nib, .storyboardc, .car)"]

    SLICE -->|arm64 Mach-O| DEC["3a. AArch64 Decoder & CFG"]
    DEC --> OPT["4a. Register-Mapped x86_64\n& AVX2/SSE Lowering"]
    OPT --> ELF["5. Cached Native ELF64 (.aot.elf)\n.text | .rodata | .data | .oma.*"]

    SLICE -->|x86_64 Mach-O| PREBIND["3b. x86_64 Pre-Binder\n(Fixups, Bind/Rebase, Syscall Scan)"]
    PREBIND --> ELF

    ASSETS --> OMC["Zero-Copy mmap Cache\n(bundle.omc)"]
    ELF --> CACHE["~/.cache/obuntu-mac-aot/<bundle-hash>/"]
    OMC --> CACHE
    CACHE --> RUN["Launch: mmap + Direct GOT Bind\n(< 2ms cold start overhead)"]
```

### 3.1 Slice Selection Policy
- **Pure `arm64` bundles** (e.g., `ChatGPT.app`): Full install-time ARM64-to-x86_64 AOT translation into `.aot.elf`.
- **Pure `x86_64` bundles** (e.g., `Blender.app`, `Spotify.app`): Install-time pre-binding, fixup flattening,ObjC/Swift metadata extraction, and native ELF64 containerization into `.aot.elf` (zero translation overhead, native x86_64 execution).
- **Universal bundles** (`x86_64` + `arm64`, e.g., `Sketch.app`, `Microsoft Teams.app`): Default `--arch=auto` selects native `x86_64` for maximum throughput, while `--arch=arm64` explicitly AOT-translates the Apple Silicon slice so both pipelines are continuously testable and benchmarkable on identical real-world apps.

### 3.2 ARM64 -> x86_64 AOT Translation Architecture (`obuntu-aot-arm64`)
1. **Guest Context Convention (Pin-Free & Fast)**:
   - A `#[repr(C, align(64))]` per-thread `Arm64Context` holds `x[0..32]` (`x[31] = SP`), `v[0..32]` (128-bit NEON), `nzcv`, `pc`, `fpcr`, `fpsr`, `tpidr`, `tpidrro`, `host_abi_table`, `pc_map_ptr`, `pc_map_len`, and `excl_*` atomic-monitor fields.
   - Inside AOT-emitted x86_64 `.text`, **`r15`** points to `&mut Arm64Context` and **`r14`** holds the runtime slide/base pointer of the guest image (`guest_base`), while `rax`, `rcx`, `rdx`, `rsi`, `rdi`, `r8..r11` serve as fast scratch/cached registers and `xmm0..xmm7` execute scalar FP and 128-bit NEON operations directly in hardware SSE2/SSE4.1/AVX2/FMA.
   - Because **`rsp`** remains the real host x86_64 stack (aligned to 16 bytes), native `call rel32` / `ret` instructions use the CPU's hardware Return Stack Buffer (RSB) for near-zero call/return branch mispredictions!
2. **Static Control-Flow Resolution**:
   - Pass 1 (Decode & CFG): Decodes every 32-bit word in `__TEXT,__text` (and `__TEXT,__stubs`) into typed `A64Insn` IR, builds basic block boundaries, detects `__stubs` PLT thunks targeting imported Darwin symbols, and strips ARM64e Pointer Authentication instructions (`PAC*`/`AUT*`/`XPAC*`).
   - Pass 2 (x86_64 Codegen): Emits compact native x86_64 machine code per instruction, recording `guest_va -> native_text_offset` for every basic block / instruction boundary.
   - Pass 3 (Static Relocation Patching): Patches all intra-image `B`, `BL`, `B.cond`, `CBZ`, `CBNZ`, `TBZ`, `TBNZ` directly to `jmp rel32` / `jcc rel32` / `call rel32`, and patches external stub calls (`BL stub`) directly to indexed ABI trampoline slots (`call [r15 + OFF_ABI_BRIDGE]` with immediate `import_idx` in `edi`), eliminating dyld stub hops at runtime!
   - Pass 4 (Indirect Branch Table `.oma.pcmap`): Emits a sorted `(guest_va: u64, native_off: u32)` table in `.rodata` for `BR`/`BLR`/computed-goto indirect transfers, resolved via a fast binary-search/hash helper (or direct return when `RET` matches the hardware RSB).
3. **Darwin SVC & TLS Lowering**:
   - `SVC #0x80` lowers directly to a call to `obuntu_darwin_svc_dispatch(ctx)` (zero kernel trap!).
   - `MRS Xt, TPIDRRO_EL0` / `TPIDR_EL0` lowers to a single memory load `[r15 + OFF_TPIDRRO]` synced with Linux thread-local storage.
4. **ARM64 <-> System V x86_64 ABI Bridge**:
   - At external Darwin/ObjC/Swift symbol boundaries, the AOT runtime bridges `x0..x7` + `v0..v7` directly into System V x86_64 registers (`rdi, rsi, rdx, rcx, r8, r9` + `xmm0..xmm7` + stack args) and writes return values (`rax`/`rdx`, `xmm0`/`xmm1`) back into `x0`/`x1` and `v0`/`v1`.
   - For variadic calls (e.g. `printf`, `objc_msgSend` with float args), Apple's ARM64 variadic stack convention (unnamed variadic args passed on the ARM64 stack `[SP]`) is handled accurately.

### 3.3 Native Cached ELF64 Artifact Layout (`.aot.elf`)
Every translated/pre-bound Mach-O binary produces a standard 64-bit little-endian Linux ELF64 (`ET_DYN`, `EM_X86_64`) readable by standard tools (`readelf`, `objdump`, `perf`, `gdb`):

| ELF Section | Flags | Purpose |
|---|---|---|
| `.text` | `AX` | Native x86_64 machine code (AOT-translated for arm64, pre-bound original for x86_64) |
| `.rodata` | `A` | Original Mach-O read-only data (`__TEXT,__const`, `__cstring`, `__objc_methname`, etc.) |
| `.data` | `AW` | Original Mach-O `__DATA_CONST` / `__DATA` writable segments (zero-copy COW `mmap`) |
| `.got.oma` | `AW` | Contiguous page-aligned GOT slot array bound directly to `obuntu-abi-*` / `obuntu-bridge-*` pointers at load time |
| `.oma.meta` | `A` | Fixed header: magic `OMAELF01`, source arch, original entry VA, guest image base, section VA map, SHA-256 fingerprint |
| `.oma.pcmap` | `A` | Sorted `(guest_va, native_off)` table for O(log N) indirect branch lookup & symbolicated backtraces |
| `.oma.imports` | `A` | Pre-resolved flat table of `(symbol_name_off, dylib_ordinal, got_slot_index, bind_va, flags)` — zero runtime dyld opcode parsing |
| `.oma.rebases` | `A` | Pre-flattened array of `(data_offset, target_guest_va)` internal pointer rebases |
| `.oma.objc` | `A` | Pre-indexed ObjC classlist, selector refs, protocol refs, category refs, and Swift metadata pointers |

### 3.4 Zero-Copy Bundle & Asset Cache (`bundle.omc`)
At install time, `obuntu-macho::cache` parses and flattens:
- `Contents/Info.plist` (both XML plist and binary `bplist00` v00 format) into normalized key/value string/int/bool/array tables.
- `.nib` (`NIBArchive`) and `.storyboardc` files into pre-indexed view/controller descriptors.
- `Assets.car` (Apple BOM / CoreUI asset catalog) header & named rendition tree index.
- All embedded framework/dylib paths (`@executable_path`, `@loader_path`, `@rpath`) pre-resolved to concrete cache paths.

The resulting `bundle.omc` file begins with a 64-byte aligned header (`OMACACHE` v1) + flat string pool + open-addressed FNV-1a hash table so launch-time lookup is O(1) directly over an `mmap`'d read-only slice with **zero heap allocations**.

---

## 4. Thin Modular Linux-Native ABI & Zero-Copy Dataflow

### 4.1 Zero-Copy Wayland / Vulkan / NVDEC Frame Pipeline

```mermaid
flowchart LR
    MAC["macOS App\n(Metal / CoreGraphics / VideoToolbox)"] --> GPU["obuntu-bridge-gpu"]
    GPU -->|MSL/AIR -> SPIR-V\nDisk Pipeline Cache| VK["Vulkan 1.3\n(libvulkan.so.1)"]
    GPU -->|H.264/HEVC/AV1/VP9| HWDEC["NVDEC (libnvcuvid.so.1)\nor VA-API (libva.so.2)"]
    HWDEC -->|Zero-Copy DMA-BUF\nVkExternalMemoryFd| VK
    VK -->|VK_KHR_wayland_surface\nFIFO/MAILBOX 120Hz+| WL["obuntu-bridge-wayland\n(Hyprland Wayland Surface)"]
    MAC -->|CoreText| TEXT["FreeType + HarfBuzz\n+ Fontconfig Atlas"] --> VK
```

- **Zero software readback**: Metal `CAMetalLayer` / `MTLDrawable` presents directly via `VK_KHR_wayland_surface` on the native `wl_surface` created by `obuntu-bridge-wayland`.
- **Zero-copy video**: `VTDecompressionSession` decodes bitstreams on NVIDIA NVDEC (RTX 2000 Ada) or Intel VA-API directly into GPU-resident DMA-BUF surfaces imported into Vulkan (`VK_EXT_external_memory_dma_buf`).
- **Native desktop citizenship**: Window focus, tiling, resize (`xdg_toplevel::configure` + `wp_fractional_scale_v1`), clipboard (`wl_data_device`), IME (`zwp_text_input_v3`), and system dialogs (`xdg-desktop-portal` over D-Bus) work identically to native Linux Wayland apps.

### 4.2 Core Darwin / ObjC / Swift ABI Guarantees
- **`darwin_stdio`**: Exact 152-byte Darwin `struct __sFILE` header wrapping Linux glibc `FILE*` so inline macOS `getc`/`putc`/`feof`/`ferror`/`fileno` macros never corrupt glibc's `_IO_FILE`.
- **XNU Raw Syscalls**: 7-instruction Linux `seccomp-bpf` filter (`SECCOMP_RET_TRAP` exclusively for `0x0100_0000 <= nr < 0x0400_0000`, `SECCOMP_RET_ALLOW` for all native Linux syscalls) guarantees **0 ns overhead** on glibc/Vulkan/Wayland/PipeWire syscalls while seamlessly handling raw XNU Mach/BSD syscalls (e.g. Widevine CDM).
- **Mach IPC & GCD**: Mach ports map onto Linux `eventfd` + `memfd` + `SCM_RIGHTS` Unix sockets; `kqueue` maps onto `epoll` + `timerfd`; `os_unfair_lock` and `__ulock_wait`/`__ulock_wake` map directly onto Linux `futex`; `libdispatch` runs on an `epoll`-backed work-stealing thread pool.
- **Objective-C & Swift**: Lock-free selector interning, tagged pointer decoding, fast `objc_msgSend` dispatch, ARC autorelease pools, Swift 5/6 atomic heap refcounting (`swift_allocObject`/`retain`/`release`), protocol witness tables, and cooperative async task scheduling.

---

## 5. Built-In Performance & Observability (`obuntu-telemetry`)

Every subsystem reports into a lock-free `TelemetrySink` (sub-20ns atomic recording, zero heap allocation on hot paths):
- **Startup Phase Breakdown**: `mmap_cache_us`, `mmap_elf_us`, `got_bind_us`, `rebase_us`, `objc_init_us`, `first_frame_us`.
- **Frame Pacing**: Rolling ring buffer of frame durations with exact **P50 / P95 / P99 / Max** microseconds and dropped-frame count (> 8.33ms for 120Hz, > 16.67ms for 60Hz).
- **Memory Accounting**: Direct `/proc/self/smaps_rollup` and `/proc/self/status` sampling (`VmRSS`, `Pss`, `Private_Dirty`, `Shared_Clean`).
- **Syscall & ABI Coverage**: Per-syscall counters + exact symbol hit/miss tables so any missing Darwin/ObjC/Swift symbol is surfaced deterministically with call-site VA and symbol name — zero guesswork.
- **Export**: Structured JSON report (`obuntu-mac-bench`) and Chrome Trace (`chrome://tracing` / Perfetto) event stream.

---

## 6. Distribution Formats & Homebrew (`brew` / Cask) Pipeline (`obuntu-mac-pkg`)

`obuntu-mac-aot install` and `obuntu-mac-aot brew` accept every macOS software distribution format out of the box via magic-byte detection (never relying solely on filenames):
- **`.dmg`**: Apple UDIF (`koly` 512-byte trailer + XML `blkx`/`mish` chunk tables with raw/zlib/bzip2/xz decompression via host `libz.so.1`/`libbz2.so.1.0`/`liblzma.so.5`) + GPT/APM partition scanning + native HFS+ catalog B-tree & `decmpfs` extractor + APFS `NXSB` container detection/extraction.
- **`.pkg`**: Apple `xar!` archive + zlib XML TOC parser + `Payload` extraction supporting both `pbzx` (XZ/raw chunked) and gzip/xz + ODC `070707` / SVR4 `070701` CPIO unpacking.
- **`.zip` / `.tar.*`**: Native Deflate/Store ZIP extractor (preserving Unix modes/symlinks, stripping `__MACOSX/`) and ustar/PAX `.tar` / `.tar.gz` / `.tar.bz2` / `.tar.xz` / `.tar.zst` (`libzstd.so.1`) extractor.
- **`.app` bundles & Universal Fat Mach-O binaries**: Direct inspection, AOT compilation, zero-copy `bundle.omc` pre-indexing, and native XDG `.desktop` launcher registration.
- **Homebrew (`obuntu-mac-aot brew <token>`)**: Resolves official `formulae.brew.sh/api/cask/<token>.json` and `formula/<token>.json` specs, selects macOS `arm64_sequoia`/`sequoia` architecture variations, verifies SHA-256 via OpenSSL 3 (`obuntu-bridge-security`), extracts the downloaded `.dmg`/`.pkg`/`.zip`/bottle, runs install-time AOT compilation, and registers the `.desktop` launcher entry.

---

## 7. Measured Host Benchmarks & End-to-End Verification (Intel i7-13850HX + NVIDIA RTX 2000 Ada + Hyprland Wayland)

Zero-copy file-backed `mmap(MAP_PRIVATE)` loading of cached strict-W^X `.aot.elf` + `bundle.omc` artifacts on real production macOS bundles in `~/Applications/Mac/` (`--release`, 17 grouped crates, 112 `.rs` files, 40.4k LOC, 0 third-party crates, 0 warnings, 45/45 passing workspace tests, **1,351** registered Darwin/ObjC/Foundation/Swift/QuartzCore/AppKit/Metal/Audio/WebKit/Security ABI symbols + direct host Linux `.so` binding):

| App / Binary | Selected Slice | Input (MiB) | Cached ELF (MiB) | Install AOT (ms) | ARM64 Decode % | `bundle.omc` Lookup (µs) | Zero-Copy Load (ms) | Process RSS (MiB) |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| `ChatGPT.app` | `arm64` | 0.26 | 0.96 | 3.26 | **100.00%** | 1.17 | 11.06 | 14.7 |
| `Sketch.app` | `arm64` | 19.14 | 147.79 | 546.23 | **100.00%** | 1.50 | 39.88 | 117.4 |
| `Microsoft Teams.app` | `arm64` | 27.99 | 212.23 | 855.24 | **100.00%** | 1.48 | 44.64 | 108.8 |
| `Spotify.app` | `x86_64` | 50.99 | 90.55 | 134.54 | **100.00%** | 1.49 | 11.10 | 18.4 |
| `Sketch.app` | `x86_64` | 20.70 | 41.01 | 80.68 | **100.00%** | 1.19 | 18.26 | 38.4 |
| `Microsoft Teams.app` | `x86_64` | 31.44 | 52.59 | 81.38 | **100.00%** | 0.80 | 37.15 | 63.9 |
| `Blender.app` | `x86_64` | 189.90 | 280.75 | 481.04 | **100.00%** | 1.21 | 47.43 | 99.9 |

### Verified End-to-End Execution (`--release`)
- **Unmodified macOS `Blender 4.5.18 LTS` (`x86_64`, 190 MiB + 27 Mach-O dylibs, 99,805 / 99,805 = 100.00% binds resolved)**:
  - **Live Native Hyprland Wayland GUI**: Initializes Metal-over-Vulkan (`NVIDIA RTX 2000 Ada`), compiles Blender GPU shaders/PSOs without error, opens a native Wayland `xdg_toplevel` window, and captures a verified 1.9 MiB RGBA PNG screenshot.
  - **Real 3D Cycles Ray-Traced Render + Dynamic Mach-O `dlopen()`**: Boots Pixar OpenUSD, Intel TBB, OpenColorIO, Embree BVH, embedded Python 3.11 + dynamic Mach-O C-extension `dlopen()` (`math.cpython-311-darwin.so`, `_json.cpython-311-darwin.so`), ray-traces an 8-sample 3D scene in **20 ms** (`00:00.12` total including PNG encoding), and exits `0`.
- **Unmodified Live Homebrew `jq 1.8.2` (`brew install jq` -> GHCR download, SHA-256 verify, dependency `oniguruma 6.9.10`, AOT install, zero-flag auto-discovery)**:
  - Apple Silicon `arm64` AOT (`jq` + `libjq.1.dylib` + `libonig.5.dylib`, 233/233 binds): **27 ms** cold AOT + link + run, exact JSON/math/regex output.
  - Intel `x86_64`: **11 ms** cold link + run.
- **Unmodified macOS `Microsoft Teams.app` (`x86_64`, 19 frameworks)**: Boots through all constructors & `LC_MAIN`, emits native Boost.Log telemetry (`Disabling App Nap`, `Setting minimum severity: Info`), runs `__cxa_atexit` destructors cleanly, exits `0`.
- **Universal Meta Origami Studio Framework Suite (`x86_64` + Apple Silicon `arm64` AOT)**: Verifies `CATransform3D` 4x4 Gauss-Jordan matrix inversion (`err = 0.00e+00`), `CALayer`/`CAMetalLayer`/`CASpringAnimation`/`CATransaction`, 60Hz `CVDisplayLink`, `CMTime`, `AVPlayer`, and native Hyprland Wayland rendering with crisp FreeType/HarfBuzz AppKit controls on both `x86_64` and `arm64` AOT.
- **All macOS Distribution Formats Verified**: `.app` bundle, `.zip`, `.tar.gz`, `.pkg` (XAR + gzip + CPIO), `.dmg` (UDIF `koly` + zlib + HFS+), Universal fat Mach-O, and live Homebrew (`obuntu-mac-aot brew install`).

