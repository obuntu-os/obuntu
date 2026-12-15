# Changelog

## [1.3.0](https://github.com/obuntu-os/obuntu/compare/v1.2.0...v1.3.0) (2026-12-15)


### Features

* **iso:** full-screen guided installer that wipes the whole drive ([#5](https://github.com/obuntu-os/obuntu/issues/5)) ([d4bac34](https://github.com/obuntu-os/obuntu/commit/d4bac340156fe603f891ae2a53c98be91d5ada9a))
* **login:** graphical Quickshell greeter, tty1 login fix, qt6-wayland, obuntu.dev/fix repair ([#4](https://github.com/obuntu-os/obuntu/issues/4)) ([2d6adc7](https://github.com/obuntu-os/obuntu/commit/2d6adc7f369ff1ee3abbb80f8d228d5b59d5d6c4))


### Bug Fixes

* **iso:** install fully offline from a bundled package pool; never halt the autoinstall ([#9](https://github.com/obuntu-os/obuntu/issues/9)) ([be3a5aa](https://github.com/obuntu-os/obuntu/commit/be3a5aab9771d9719d5f756344c5a975ebc1b055))
* **network:** hand Wi-Fi to NetworkManager only so it appears quickly ([#6](https://github.com/obuntu-os/obuntu/issues/6)) ([4e8452a](https://github.com/obuntu-os/obuntu/commit/4e8452a3d940b81135447c6f05d680b9306efbd5))

## [1.2.0](https://github.com/obuntu-os/obuntu/compare/v1.1.0...v1.2.0) (2026-12-15)


### Features

* **ai,computer:** unified Super+A AI overlay, faster local VLM grounding, point-only mode & strict local-only guards ([09ebc52](https://github.com/obuntu-os/obuntu/commit/09ebc5218de71864d0c1089d95b5c6de7fcabaf8))

## [1.1.0](https://github.com/obuntu-os/obuntu/compare/v1.0.0...v1.1.0) (2026-12-15)


### Features

* add Antigravity/Cursor/Kiro/Pi/OpenCode Zen providers and weak-model computer-use upgrades ([d21e72a](https://github.com/obuntu-os/obuntu/commit/d21e72a7aaa666496eaf137aa4dc7215261bf62c))
* add live field-aware streaming OpenWhisper dictation, GVFS/Tailscale Thunar integration, and rename theme to obuntu-obsidian ([dd0aaa7](https://github.com/obuntu-os/obuntu/commit/dd0aaa71b6af6705bc87c831baa667af948c2aaa))
* add native Try Obuntu desktop runners for macOS (Apple Silicon), Windows (x64 WHPX), and Linux (KVM) ([693edc5](https://github.com/obuntu-os/obuntu/commit/693edc5741bf0271d3785e54293d8aab49e07125))
* add native Wayland mouse/drag-drop, loopback Browser CDP DOM/tabs bridge, and semantic macro replay ([0a16399](https://github.com/obuntu-os/obuntu/commit/0a163993119bba0c6320480172c9d8dc43b2cf6f))
* add obuntu-llm universal hardware profiler, 4-tier GGUF splitter, native C/C++ toolkit, and AI tuner ([c196cdf](https://github.com/obuntu-os/obuntu/commit/c196cdf0f9d8be14fcf55229e6de32ae8f257e86))
* add universal AI hub (subscriptions, APIs, local routing) and model-agnostic computer control with live HUD & OpenWhisper voice ([dd01a9b](https://github.com/obuntu-os/obuntu/commit/dd01a9b9bd840f05a90afc6b7528d2fc0f960eb3))
* add WSL2 installer, Microsoft Store MSIX packaging, SignPath policy/CI hook, and macOS Homebrew tap ([216df1b](https://github.com/obuntu-os/obuntu/commit/216df1b203cf56516d947c5b5e92af66b397b0b0))
* **apt:** package Obuntu as 5 GPG-signed obuntu-* APT packages (core, desktop, security, ai, workstation) ([1600351](https://github.com/obuntu-os/obuntu/commit/160035184e09c799a2f7327fd3a18c40a024ff71))
* **computer:** add zero-unsafe Rust waypilot-core APT package & open-source GUI model picker ([5cad5d7](https://github.com/obuntu-os/obuntu/commit/5cad5d7ab19ea175d57686a17254fb3f94de2731))
* **hosting:** migrate website, signed APT repo, and browser demo to Cloudflare Pages (obuntu.dev) + R2 (assets.obuntu.dev) ([c7a5b63](https://github.com/obuntu-os/obuntu/commit/c7a5b63d3311fc6e6083bc84a11b4f4e1490a511))
* **r2:** add zero-dependency S3v4 multipart uploader for 875 MiB browser demo image on assets.obuntu.dev ([f5d7f69](https://github.com/obuntu-os/obuntu/commit/f5d7f69c5e988ef1772fbf1a45921421e5227341))
* **themes,branding:** 10 bespoke developer wallpapers (25 themes), animated Obuntu boot splash & first-boot Share ([#2](https://github.com/obuntu-os/obuntu/issues/2)) ([221320f](https://github.com/obuntu-os/obuntu/commit/221320f81bddbc834553518cf3c8571707056c08))
* **ui,ci:** add TopBar PILOT status, native AI Hub GUI Models tab & Release Please pipeline ([bb16f9e](https://github.com/obuntu-os/obuntu/commit/bb16f9ee4d0660c7f11b96f1010eaf7f11deffd6))


### Bug Fixes

* guard AT-SPI2 bus probe against headless SIGABRT and sync baremetal keyboard/seat input ([c8e8bff](https://github.com/obuntu-os/obuntu/commit/c8e8bffb1fbd26b5dd4162b94d1950961eeba114))
* **obuntu-llm:** harden KV/VRAM/RPC math, pin Dell 7680 8 P-cores, add ik_llama.cpp & RTD3 socket proxy, fix C++ races ([62c5cd9](https://github.com/obuntu-os/obuntu/commit/62c5cd975cb45ff4cb569cf20ac437d01f057755))
* **r2:** use 25 MiB parts with automatic retry on transient connection resets ([1a88e55](https://github.com/obuntu-os/obuntu/commit/1a88e55f0c85c772ef6235dcbe87ce62a6a4454d))
* use official foundation/windows10/restrictedcapabilities XML namespace in MSIX AppxManifest ([94d8281](https://github.com/obuntu-os/obuntu/commit/94d8281be5e262729afebf3491759ceeef37205a))


### Performance Improvements

* add pure-bash ~5ms Double-Escape emergency stop and parallel grim + AT-SPI/CDP capture ([6b8150a](https://github.com/obuntu-os/obuntu/commit/6b8150ac0a5ef5a638ee2cb1f9563ea5aed38fb8))
* **obuntu-llm:** add boot NVMe E-core IRQ pinning, LUKS2 workqueue bypass, nvidia-powerd, calibrate & XFS disk-plan ([68b41e4](https://github.com/obuntu-os/obuntu/commit/68b41e42bda002bb05c4ab900411145881ba2e81))
