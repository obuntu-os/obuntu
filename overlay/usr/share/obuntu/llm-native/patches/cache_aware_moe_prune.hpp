/*
 * cache_aware_moe_prune.hpp — Universal Cache-Aware Miss-Threshold MoE Router Filter
 *
 * Model-agnostic optimization for ANY Mixture-of-Experts architecture
 * (DeepSeek-V4.1, Qwen4/3.8/3.6, Mixtral, GLM-5.3, Hy4, etc.) when routed
 * experts exceed system RAM and overflow onto NVMe SSD.
 *
 * Idea:
 *   - Experts already resident in VRAM or RAM are cheap (~0.1-0.3 ms) -> ALWAYS keep.
 *   - Experts that miss both VRAM and RAM must be streamed from NVMe (~1-3 ms each).
 *   - If a cold SSD-miss expert has normalized router probability < miss_tau AND
 *     we already have at least k_min experts kept, drop that cold miss and
 *     renormalize the remaining routing weights.
 *
 * Controlled at runtime via environment variables:
 *   OBUNTU_MOE_MISS_TAU=0.08   (0 disables pruning)
 *   OBUNTU_MOE_MIN_K=4         (minimum experts guaranteed per token)
 */
#pragma once

#include <algorithm>
#include <cstdint>
#include <cstdlib>
#include <vector>

namespace obuntu_llm {

struct MoeCandidate {
    int32_t expert_id;
    float weight;
    bool resident; /* true if in VRAM or RAM cache; false if cold SSD miss */
};

struct MoePruneConfig {
    float miss_tau = 0.08f;
    int32_t k_min = 4;
    bool renormalize = true;

    static MoePruneConfig from_env() {
        MoePruneConfig cfg;
        if (const char *s = std::getenv("OBUNTU_MOE_MISS_TAU")) {
            cfg.miss_tau = std::strtof(s, nullptr);
        }
        if (const char *s = std::getenv("OBUNTU_MOE_MIN_K")) {
            cfg.k_min = std::atoi(s);
        }
        if (cfg.k_min < 1) cfg.k_min = 1;
        return cfg;
    }
};

struct MoePruneStats {
    int32_t kept = 0;
    int32_t dropped_ssd_misses = 0;
    float kept_mass = 0.0f;
};

/*
 * Filters top-K routed experts in-place. Assumes candidates are already sorted
 * descending by weight (or sorts them first). Returns stats for telemetry.
 */
inline MoePruneStats filter_moe_experts(
    std::vector<MoeCandidate> &cands,
    const MoePruneConfig &cfg
) {
    MoePruneStats st;
    if (cands.empty()) return st;

    std::sort(cands.begin(), cands.end(), [](const MoeCandidate &a, const MoeCandidate &b) {
        return a.weight > b.weight;
    });

    float total_mass = 0.0f;
    for (const auto &c : cands) total_mass += c.weight;
    if (total_mass <= 0.0f) total_mass = 1.0f;

    if (cfg.miss_tau <= 0.0f) {
        st.kept = static_cast<int32_t>(cands.size());
        st.kept_mass = 1.0f;
        return st;
    }

    std::vector<MoeCandidate> out;
    out.reserve(cands.size());

    /* Pass 1: always keep every resident expert + every high-probability miss */
    std::vector<MoeCandidate> deferred_misses;
    for (const auto &c : cands) {
        float norm_w = c.weight / total_mass;
        if (c.resident || norm_w >= cfg.miss_tau) {
            out.push_back(c);
        } else {
            deferred_misses.push_back(c);
        }
    }

    /* Pass 2: guarantee at least k_min experts by promoting highest-weight deferred misses */
    size_t idx = 0;
    while (static_cast<int32_t>(out.size()) < cfg.k_min && idx < deferred_misses.size()) {
        out.push_back(deferred_misses[idx++]);
    }
    st.dropped_ssd_misses = static_cast<int32_t>(deferred_misses.size() - idx);

    float kept_sum = 0.0f;
    for (const auto &c : out) kept_sum += c.weight;
    st.kept_mass = kept_sum / total_mass;

    if (cfg.renormalize && kept_sum > 0.0f) {
        float scale = total_mass / kept_sum;
        for (auto &c : out) c.weight *= scale;
    }

    cands.swap(out);
    st.kept = static_cast<int32_t>(cands.size());
    return st;
}

} /* namespace obuntu_llm */
