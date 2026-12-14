---
name: obuntu-llm-tune
description: Probe hardware, inspect any GGUF model (dense, MoE, or sparse Engram/PLE), compute 4-tier VRAM/RAM/NVMe/RPC split plans, compile optimized inference engines, and generate or apply fine-tuned per-machine Obuntu LLM profiles on this laptop or remote machines.
---

# Obuntu Universal LLM Optimizer & Machine Tuning Skill

Use this skill whenever tuning local LLM performance on an Obuntu machine (this Dell Precision 7680 or any other workstation/laptop/server), planning how to split a model across GPU VRAM, system RAM, NVMe SSD(s), and LAN/Tailscale RPC peers, or compiling optimized engines.

## Architecture Overview

1. **Two-Tier Hardware Profiles** (lowest -> highest precedence):
   - System generic baseline: `/etc/obuntu/llm-profiles/adaptive-generic.toml`
   - System machine-specific profile (e.g. `/etc/obuntu/llm-profiles/dell-precision-7680.toml`)
   - User / AI-tuned override: `~/.config/obuntu/llm-profiles/<machine-slug>.toml`
   - **Never overwrite `/etc/obuntu/llm-profiles/` during live tuning** — always apply overrides via `obuntu-llm profile apply <file.toml>` so they land cleanly in `~/.config/obuntu/llm-profiles/`.
2. **Model-Agnostic 4-Tier Splitter (`obuntu-llm inspect` + `obuntu-llm plan`)**:
   - Classifies every tensor in ANY local or remote HuggingFace GGUF into `dense_attn`, `dense_ffn` (including shared experts), `embed_io`, `routed_moe`, `sparse_lookup` (Engram/PLE), and `norms_misc`.
   - Places weights across **Tier 0 VRAM -> Tier 1 RAM -> Tier 2 NVMe -> Tier 3 LAN/Tailscale RPC**.
3. **Native C/C++ Roofline Tools (`/usr/share/obuntu/llm-native/`)**:
   - `obuntu-hw-bench.c`: measures real DDR read BW, SIMD INT8 GOPS (`avx512_vnni`/`avx_vnni`/`avx2`/`neon`), and parallel `O_DIRECT` disk scaling (exposing exFAT serialization and LUKS penalties).
   - `patches/cache_aware_moe_prune.hpp`: drops cold SSD-miss tail experts below `OBUNTU_MOE_MISS_TAU` while always keeping RAM/VRAM hits and guaranteeing `OBUNTU_MOE_MIN_K`.
   - `patches/hybrid_pe_scheduler.hpp`: weighted dynamic work-stealing for hybrid P-core / E-core CPUs.
   - `patches/engram_hot_cache.hpp`: fixed-budget sharded RAM cache for Zipfian sparse lookup tables (Engram/PLE).
   - `patches/avx_vnni_iq1_gemv.hpp`: fused `vpshufb` + `vpdpbusd` AVX-VNNI low-bit LUT GEMV kernel.

## Standard AI Tuning Workflow (For Any Machine)

1. **Probe & benchmark the target machine**:
   ```bash
   obuntu-llm probe --wake-gpu --bench --json
   ```
   - To check storage streaming speed on a specific mount, add `--disk-dir /path/to/nvme`.
   - Never run `--wake-gpu` passively from background timers (respects RTD3 D3cold 0 W idle).
2. **Inspect any target model (before downloading!)**:
   ```bash
   obuntu-llm inspect AtomicChat/DeepSeek-V4.1-Flash-1214-Uncensored-GSQ-RCO-GGUF --quant IQ1_M --json
   obuntu-llm plan AtomicChat/DeepSeek-V4.1-Flash-1214-Uncensored-GSQ-RCO-GGUF --quant IQ1_M --speed fast --json
   ```
3. **Check critical bottlenecks**:
   - **Never stream MoE/Engram models off `exfat` or `ntfs`** (Linux exFAT serializes parallel reads — ~5x slower). Prefer unencrypted `ext4`/`xfs` on internal NVMe.
   - On tight VRAM (<= 8 GiB, e.g. RTX 2000 Ada), keep `offload_token_embd_when_tight = true` and `disable_vision_when_tight = true` so the dense backbone stays 100% in VRAM.
   - On hybrid P/E CPUs (e.g. Intel 13th/14th Gen HX), pin threads via `taskset` to physical cores and avoid HT oversubscription on low-bit CPU GEMVs.
   - If `CONFIG_PCI_P2PDMA=y` + Resizable BAR (`bar1_mib >= vram_total_mib`) are present on Linux with an NVIDIA Ada/Blackwell/Ampere GPU + NVMe, test `Xolotl Direct` NVMe->VRAM P2P DMA.
   - Avoid applying rank-1 uncensored LoRAs directly on top of 1-bit `IQ1_M` (MMLU drops sharply); prefer pre-baked uncensored weights or `IQ2_XXS`/`Q2_K` + LoRA.
4. **Compile the optimal engine for this machine**:
   ```bash
   obuntu-llm build-engine llama.cpp --dry-run
   obuntu-llm build-engine xolotl --dry-run
   ```
5. **Emit or apply a machine-specific profile (or offload to another AI / remote machine)**:
   ```bash
   obuntu-llm offload-bundle --bench --wake-gpu --out /tmp/machine-bundle.json
   obuntu-llm profile apply /tmp/tuned-profile.toml
   obuntu-llm delegate-tune --host user@other-box --apply
   ```
6. **Multi-machine LAN/Tailscale RPC offloading**:
   - On the helper machine: `obuntu-llm rpc-worker --host 0.0.0.0 --port 50052`
   - On the client laptop: `obuntu-llm serve model.gguf --peers <tailscale-ip>:50052`
