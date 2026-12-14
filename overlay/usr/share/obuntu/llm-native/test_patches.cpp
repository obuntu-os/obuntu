/*
 * test_patches.cpp — Offline Unit Verification for Obuntu Native LLM Optimization Headers
 */
#include <cassert>
#include <cmath>
#include <cstdint>
#include <iostream>
#include <numeric>
#include <vector>

#include "patches/avx_vnni_iq1_gemv.hpp"
#include "patches/cache_aware_moe_prune.hpp"
#include "patches/engram_hot_cache.hpp"
#include "patches/hybrid_pe_scheduler.hpp"

int main() {
    using namespace obuntu_llm;

    /* 1. Test Cache-Aware Miss-Threshold MoE Pruning */
    {
        std::vector<MoeCandidate> cands = {
            {10, 0.35f, true},
            {22, 0.25f, true},
            {31, 0.18f, false}, /* high-prob miss -> MUST keep */
            {44, 0.12f, true},  /* resident -> MUST keep */
            {55, 0.06f, false}, /* low-prob SSD miss -> DROP */
            {66, 0.04f, false}, /* low-prob SSD miss -> DROP */
        };
        MoePruneConfig cfg;
        cfg.miss_tau = 0.08f;
        cfg.k_min = 4;
        cfg.renormalize = true;
        auto st = filter_moe_experts(cands, cfg);
        assert(st.kept == 4);
        assert(st.dropped_ssd_misses == 2);
        assert(st.kept_mass > 0.89f);
        float sum = 0.0f;
        for (const auto &c : cands) sum += c.weight;
        assert(std::fabs(sum - 1.0f) < 1e-5f);
    }

    /* 2. Test k_min floor when many experts miss */
    {
        std::vector<MoeCandidate> cands = {
            {1, 0.40f, true},
            {2, 0.20f, false},
            {3, 0.15f, false},
            {4, 0.07f, false},
            {5, 0.06f, false},
            {6, 0.05f, false},
        };
        MoePruneConfig cfg;
        cfg.miss_tau = 0.10f;
        cfg.k_min = 4;
        auto st = filter_moe_experts(cands, cfg);
        assert(st.kept == 4);
        assert(st.dropped_ssd_misses == 2);
    }

    /* 3. Test Hybrid P/E Topology & Work-Stealing Dispatcher */
    {
        auto topo = HybridTopology::detect();
        assert(!topo.physical_cores.empty());
        const int64_t N = 4096;
        std::vector<int32_t> visited(N, 0);
        parallel_for_hybrid(N, topo, 8, 32, 2.0, [&](int64_t s, int64_t e, int) {
            for (int64_t i = s; i < e; ++i) visited[i] += 1;
        });
        for (int64_t i = 0; i < N; ++i) assert(visited[i] == 1);
    }

    /* 4. Test Sparse Lookup Hot Cache (Engram / PLE) */
    {
        SparseRowHotCache cache(64 * 1024, 64, 8);
        uint64_t disk_reads = 0;
        auto cold = [&](uint64_t row_id, void *dst) {
            disk_reads++;
            auto *p = static_cast<uint64_t *>(dst);
            for (int i = 0; i < 8; ++i) p[i] = row_id ^ (uint64_t)i;
        };
        uint64_t buf[8];
        /* Simulate Zipf-like repeated hot keys */
        for (int round = 0; round < 20; ++round) {
            for (uint64_t k = 0; k < 32; ++k) {
                cache.get_or_load(k, buf, cold);
                assert(buf[0] == k && buf[7] == (k ^ 7ULL));
            }
        }
        assert(cache.hit_rate() > 0.90);
        assert(disk_reads <= 64);
    }

    /* 5. Test AVX2 / AVX-VNNI 2-bit LUT GEMV against scalar oracle */
    {
        const int8_t lut4[4] = {-3, -1, 1, 3};
        const size_t n_bytes = 256; /* 1024 2-bit weights */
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
