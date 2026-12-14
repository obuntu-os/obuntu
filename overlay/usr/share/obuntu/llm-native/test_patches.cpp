/*
 * test_patches.cpp — Offline Unit Verification for Obuntu Native LLM Optimization Headers
 */
#include <cassert>
#include <cmath>
#include <cstdint>
#include <iostream>
#include <limits>
#include <vector>

#include "patches/avx_vnni_iq1_gemv.hpp"
#include "patches/cache_aware_moe_prune.hpp"
#include "patches/engram_hot_cache.hpp"
#include "patches/hybrid_pe_scheduler.hpp"

int main() {
    using namespace obuntu_llm;

    /* 1. Cache-Aware MoE Pruning + max_dropped_mass cap + NaN guard */
    {
        std::vector<MoeCandidate> cands = {
            {10, 0.35f, true}, {22, 0.25f, true}, {31, 0.18f, false},
            {44, 0.12f, true}, {55, 0.06f, false}, {66, 0.04f, false},
        };
        MoePruneConfig cfg;
        cfg.miss_tau = 0.08f;
        cfg.max_dropped_mass = 0.15f;
        cfg.k_min = 4;
        auto st = filter_moe_experts(cands, cfg);
        assert(st.kept == 4 && st.dropped_ssd_misses == 2 && st.kept_mass > 0.89f);
        float sum = 0.0f;
        for (const auto &c : cands) sum += c.weight;
        assert(std::fabs(sum - 1.0f) < 1e-5f);

        /* Test max_dropped_mass prevents dropping 4x 0.075 = 0.30 mass when k=8 */
        std::vector<MoeCandidate> c8 = {
            {1, 0.25f, true}, {2, 0.20f, true}, {3, 0.15f, true}, {4, 0.10f, true},
            {5, 0.075f, false}, {6, 0.075f, false}, {7, 0.075f, false}, {8, 0.075f, false},
        };
        auto st8 = filter_moe_experts(c8, cfg);
        assert(st8.kept >= 6); /* At most 2x 0.075 = 0.15 dropped */
        assert(st8.kept_mass >= 0.849f);

        /* NaN tau disables pruning safely */
        std::vector<MoeCandidate> cnan = c8;
        MoePruneConfig bad;
        bad.miss_tau = std::numeric_limits<float>::quiet_NaN();
        auto stn = filter_moe_experts(cnan, bad);
        assert(stn.kept == static_cast<int32_t>(c8.size()) && stn.dropped_ssd_misses == 0);
    }

    /* 2. Persistent Hybrid P/E Thread Pool */
    {
        auto topo = HybridTopology::detect();
        assert(!topo.physical_cores.empty());
        HybridThreadPool pool(topo, 8);
        const int64_t N = 4096;
        for (int iter = 0; iter < 5; ++iter) {
            std::vector<int32_t> visited(N, 0);
            pool.parallel_for(N, 32, 2.0, [&](int64_t s, int64_t e, int) {
                for (int64_t i = s; i < e; ++i) visited[i] += 1;
            });
            for (int64_t i = 0; i < N; ++i) assert(visited[i] == 1);
        }
    }

    /* 3. Sharded Sparse Row Hot Cache + Batch API + Duplicate-Key Dedup */
    {
        SparseRowHotCache cache(64 * 1024, 64, 8);
        uint64_t batch_calls = 0;
        auto batch_cold = [&](const std::vector<uint64_t> &ids, const std::vector<void *> &dsts) {
            batch_calls++;
            for (size_t i = 0; i < ids.size(); ++i) {
                auto *p = static_cast<uint64_t *>(dsts[i]);
                for (int j = 0; j < 8; ++j) p[j] = ids[i] ^ (uint64_t)j;
            }
        };
        std::vector<uint64_t> req_ids(16);
        for (size_t i = 0; i < 16; ++i) req_ids[i] = i;
        std::vector<uint8_t> out(16 * 64);
        size_t h1 = cache.get_or_load_batch(req_ids.data(), out.data(), 16, batch_cold);
        size_t h2 = cache.get_or_load_batch(req_ids.data(), out.data(), 16, batch_cold);
        assert(h1 == 0 && h2 == 16 && batch_calls == 1);
        /* Verify duplicate insert does not corrupt or double-insert */
        cache.insert(0, out.data());
        uint64_t check[8];
        assert(cache.try_get(0, check) && check[7] == 7ULL);
    }

    /* 4. Planar 2-bit LUT GEMV vs Scalar Oracle */
    {
        const int8_t lut4[4] = {-3, -1, 1, 3};
        const size_t n_bytes = 256;
        std::vector<uint8_t> w(n_bytes);
        std::vector<uint8_t> a(n_bytes * 4);
        for (size_t i = 0; i < n_bytes; ++i) w[i] = static_cast<uint8_t>((i * 37 + 13) & 0xFF);
        for (size_t i = 0; i < a.size(); ++i) a[i] = static_cast<uint8_t>((i * 17 + 5) & 0x7F);

        int32_t expected = 0;
        for (size_t i = 0; i < n_bytes; i += 32) {
            const uint8_t *ap = a.data() + i * 4;
            for (size_t j = 0; j < 32; ++j) {
                uint8_t b = w[i + j];
                expected += static_cast<int32_t>(ap[0 + j]) * static_cast<int32_t>(lut4[(b >> 0) & 3]);
                expected += static_cast<int32_t>(ap[32 + j]) * static_cast<int32_t>(lut4[(b >> 2) & 3]);
                expected += static_cast<int32_t>(ap[64 + j]) * static_cast<int32_t>(lut4[(b >> 4) & 3]);
                expected += static_cast<int32_t>(ap[96 + j]) * static_cast<int32_t>(lut4[(b >> 6) & 3]);
            }
        }
        int32_t got = dot_2bit_lut_u8_block(w.data(), a.data(), n_bytes, lut4);
        assert(got == expected);
    }

    std::cout << "obuntu-llm native C++ optimization headers self-test PASSED\n";
    return 0;
}
