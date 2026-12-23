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
   - **Never stream MoE/Engram models off `exfat` or `ntfs`** (Linux exFAT serializes parallel reads — ~5x slower). Prefer unencrypted **XFS** or **ext4** on a CPU-attached NVMe (e.g. `nvme0n1` on Dell Precision 7680). On LUKS drives, enable `cryptsetup refresh --perf-no_read_workqueue --perf-no_write_workqueue --persistent`.
   - **Prefer `ik_llama.cpp`** for `vram-ram-moe` / AVX2 hosts (fused MoE, row-interleaved `_R4` IQ1/IQ2 kernels, large `-b 2048 -ub 2048` hybrid prefill, `--mlock` with `--no-mmap`).
   - **Asymmetric KV cache** (`-ctk q8_0 -ctv q4_0` with `-fa on`) beats symmetric `q4_0` on tight VRAM.
   - **Speculative decoding** helps `full-vram` and dense models, NOT CPU/SSD MoE (verifying K drafts touches ~K*k experts).
   - **RTD3 D3cold 0 W idle**: use `obuntu-llm serve <model> --emit-systemd-rtd3` (`systemd-socket-proxyd --exit-idle-time=300s`) so an idle server releases its CUDA context.
   - **P2PDMA caveat**: client Intel host bridges (like Raptor Lake `0xa729`) are not on Linux's `pci_p2pdma` whitelist; default P2P OFF and rely on batched `io_uring` + `O_DIRECT` into hugepage pinned RAM (`cudaHostRegister`).
   - Avoid applying rank-1 uncensored LoRAs directly on top of 1-bit `IQ1_M` (MMLU drops sharply); prefer pre-baked uncensored weights or `IQ2_XXS`/`Q2_K` + LoRA.
4. **Compile the optimal engine for this machine**:
   ```bash
   obuntu-llm build-engine ik_llama.cpp --dry-run
   obuntu-llm build-engine llama.cpp --dry-run
   obuntu-llm build-engine xolotl --dry-run
   ```
   Dense Llama GGUFs that carry Engram n-gram memory (`per_layer_token_embd` + `blk.N.engram_*`, from obuntu-ai's
   `convert_engram_gguf.py`) need `obuntu-llm build-engine llama.cpp --patch engram`. This clones the pinned b13018
   release and applies `llm-native/llama-patches/engram` before cmake. It builds into
   `~/.local/share/obuntu/llm-engines/llama.cpp-engram` and links `llama-server-engram`, `llama-quantize-engram`
   etc., so the stock `llama-server` is never replaced by the older pinned release. A stock llama.cpp refuses these files
   ("wrong number of tensors") instead of running them without the memory.
   The patched `llama-quantize` stores the Engram table as q4_0 below 6 bpw (a third smaller, 0.02 PPL), so a plain
   `llama-quantize model-f16.gguf model-Q4_K_M.gguf Q4_K_M` gives the best file; no Python is needed on the device.
   The table is placed on the device of the first Engram layer: with full GPU offload (`-ngl 99`) the lookups run on
   the GPU and generation matches a plain model's speed; with that layer on the CPU, or under `--lazy-mode on`, the
   table stays in host memory. Override with `-ot per_layer_token_embd=CPU` if VRAM is short.
5. **Inspect NVMe XFS layout, calibrate real silicon tok/s, and use thermal EPP mode**:
   ```bash
   obuntu-llm disk-plan
   obuntu-llm calibrate /var/lib/obuntu-models/model.gguf --apply
   sudo obuntu-hardware-tune llm-mode on   # balance_power EPP during memory-bound decode
   ```
6. **Emit or apply a machine-specific profile (or offload to another AI / remote machine)**:
   ```bash
   obuntu-llm offload-bundle --bench --wake-gpu --out /tmp/machine-bundle.json
   obuntu-llm profile apply /tmp/tuned-profile.toml
   obuntu-llm delegate-tune --host user@other-box --apply
   ```
6. **Multi-machine LAN/Tailscale RPC offloading**:
   - Prefer request-level routing to a bigger OpenAI-compat endpoint when a model fits on that machine.
   - For layer-splitting across machines: on the helper run `obuntu-llm rpc-worker` (defaults to Tailscale IPv4 + `-c` local tensor cache, never unauthenticated `0.0.0.0`); on the client run `obuntu-llm serve model.gguf --peers <tailscale-ip>:50052`.
