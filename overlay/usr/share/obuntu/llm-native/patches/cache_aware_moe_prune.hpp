/*
 * cache_aware_moe_prune.hpp — Universal Cache-Aware Miss-Threshold MoE Router Filter
 *
 * Model-agnostic optimization for ANY Mixture-of-Experts architecture when routed
 * experts exceed system RAM and overflow onto NVMe SSD.
 *
 * Safeguards:
 *   - Guards NaN / negative / out-of-range env values safely.
 *   - Enforces BOTH `k_min` (minimum experts kept) AND `max_dropped_mass` (caps total
 *     cumulative routing probability mass that may be dropped across all pruned misses,
 *     preventing excessive quality loss on higher top-K models like k=8).
 *   - Note: because pruning depends on cache residency, output can differ slightly from
 *     greedy cache-independent runs; set OBUNTU_MOE_MISS_TAU=0 for bit-reproducible runs.
 */
#pragma once

#include <algorithm>
#include <cmath>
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
    float max_dropped_mass = 0.15f;
    int32_t k_min = 4;
    bool renormalize = true;

    static MoePruneConfig from_env() {
        MoePruneConfig cfg;
        if (const char *s = std::getenv("OBUNTU_MOE_MISS_TAU")) {
            float v = std::strtof(s, nullptr);
            cfg.miss_tau = (std::isfinite(v) && v >= 0.0f && v <= 0.5f) ? v : 0.0f;
        }
        if (const char *s = std::getenv("OBUNTU_MOE_MAX_DROP_MASS")) {
            float v = std::strtof(s, nullptr);
            cfg.max_dropped_mass = (std::isfinite(v) && v >= 0.0f && v <= 0.5f) ? v : 0.15f;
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
    for (const auto &c : cands) {
        if (std::isfinite(c.weight) && c.weight > 0.0f) total_mass += c.weight;
    }
    if (total_mass <= 0.0f) total_mass = 1.0f;

    if (!std::isfinite(cfg.miss_tau) || cfg.miss_tau <= 0.0f) {
        st.kept = static_cast<int32_t>(cands.size());
        st.kept_mass = 1.0f;
        return st;
    }
    float max_drop = (std::isfinite(cfg.max_dropped_mass) && cfg.max_dropped_mass >= 0.0f)
        ? cfg.max_dropped_mass : 0.15f;

    std::vector<MoeCandidate> out;
    out.reserve(cands.size());
    std::vector<MoeCandidate> deferred_misses;

    for (const auto &c : cands) {
        float norm_w = (c.weight > 0.0f ? c.weight : 0.0f) / total_mass;
        if (c.resident || norm_w >= cfg.miss_tau) {
            out.push_back(c);
        } else {
            deferred_misses.push_back(c);
        }
    }

    /* Promote highest-weight deferred misses until BOTH k_min AND max_dropped_mass are satisfied */
    float deferred_mass = 0.0f;
    for (const auto &d : deferred_misses) deferred_mass += (d.weight > 0.0f ? d.weight : 0.0f) / total_mass;

    size_t idx = 0;
    while (idx < deferred_misses.size() &&
           (static_cast<int32_t>(out.size()) < cfg.k_min || deferred_mass > max_drop + 1e-6f)) {
        const auto &d = deferred_misses[idx++];
        out.push_back(d);
        deferred_mass -= (d.weight > 0.0f ? d.weight : 0.0f) / total_mass;
    }
    st.dropped_ssd_misses = static_cast<int32_t>(deferred_misses.size() - idx);

    float kept_sum = 0.0f;
    for (const auto &c : out) kept_sum += (c.weight > 0.0f ? c.weight : 0.0f);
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
