/*
 * hybrid_pe_scheduler.hpp — Linux Hybrid P-Core / E-Core Weighted Work-Stealing Dispatcher
 *
 * On Intel 12th/13th/14th/Core Ultra CPUs (e.g. i7-13850HX: 8 P-cores @ 5.3 GHz
 * with 2x256-bit FMA/VNNI + 12 E-cores @ 3.8 GHz with 1x256-bit), splitting
 * GEMV rows uniformly across threads causes fast P-cores to stall at barriers
 * waiting for slower E-cores.
 *
 * This header auto-detects physical P-cores vs E-cores from Linux sysfs
 * (`cpufreq/cpuinfo_max_freq` + `topology/core_id`) and dispatches work in
 * dynamic weighted chunks (e.g. 2x chunk size for P-cores vs E-cores) with
 * zero barrier skew.
 */
#pragma once

#include <algorithm>
#include <atomic>
#include <cstdint>
#include <fstream>
#include <functional>
#include <map>
#include <pthread.h>
#include <sched.h>
#include <string>
#include <thread>
#include <vector>

namespace obuntu_llm {

struct CpuCoreInfo {
    int cpu_id = 0;       /* primary logical CPU for this physical core */
    int core_id = 0;
    int max_khz = 0;
    bool is_pcore = true;
};

struct HybridTopology {
    std::vector<CpuCoreInfo> physical_cores;
    int p_count = 0;
    int e_count = 0;
    bool is_hybrid = false;

    static HybridTopology detect() {
        HybridTopology topo;
        std::map<int, CpuCoreInfo> by_phys;
        int n_logical = static_cast<int>(std::thread::hardware_concurrency());
        if (n_logical <= 0) n_logical = 1;

        for (int cpu = 0; cpu < n_logical; ++cpu) {
            std::string base = "/sys/devices/system/cpu/cpu" + std::to_string(cpu);
            int core_id = cpu;
            int pkg_id = 0;
            int max_khz = 0;
            {
                std::ifstream f(base + "/topology/core_id");
                if (f) f >> core_id;
            }
            {
                std::ifstream f(base + "/topology/physical_package_id");
                if (f) f >> pkg_id;
            }
            {
                std::ifstream f(base + "/cpufreq/cpuinfo_max_freq");
                if (f) f >> max_khz;
            }
            int key = (pkg_id << 16) | core_id;
            if (by_phys.find(key) == by_phys.end()) {
                by_phys[key] = CpuCoreInfo{cpu, core_id, max_khz, true};
            }
        }

        int global_max = 0;
        for (const auto &kv : by_phys) {
            if (kv.second.max_khz > global_max) global_max = kv.second.max_khz;
        }
        int threshold = static_cast<int>(global_max * 0.85);

        for (auto &kv : by_phys) {
            CpuCoreInfo info = kv.second;
            if (global_max > 0 && info.max_khz > 0 && info.max_khz < threshold) {
                info.is_pcore = false;
                topo.e_count++;
            } else {
                info.is_pcore = true;
                topo.p_count++;
            }
            topo.physical_cores.push_back(info);
        }
        topo.is_hybrid = (topo.p_count > 0 && topo.e_count > 0);
        return topo;
    }
};

/*
 * Weighted dynamic parallel-for across physical cores.
 * P-cores pull `p_chunk` rows per atomic grab; E-cores pull `e_chunk` rows.
 * Near the tail, chunks taper automatically to avoid tail stragglers.
 */
template <typename Fn>
inline void parallel_for_hybrid(
    int64_t total_rows,
    const HybridTopology &topo,
    int max_workers,
    int64_t base_chunk,
    double pe_ratio,
    Fn &&fn
) {
    if (total_rows <= 0) return;
    int n_workers = std::min<int>(max_workers, static_cast<int>(topo.physical_cores.size()));
    if (n_workers <= 1 || total_rows <= base_chunk) {
        fn(0, total_rows, 0);
        return;
    }

    std::atomic<int64_t> cursor{0};
    std::vector<std::thread> threads;
    threads.reserve(n_workers);

    int64_t p_chunk = std::max<int64_t>(1, static_cast<int64_t>(base_chunk * pe_ratio));
    int64_t e_chunk = std::max<int64_t>(1, base_chunk);

    for (int tid = 0; tid < n_workers; ++tid) {
        const CpuCoreInfo core = topo.physical_cores[tid];
        threads.emplace_back([&, tid, core]() {
#ifdef __linux__
            cpu_set_t cpuset;
            CPU_ZERO(&cpuset);
            CPU_SET(core.cpu_id, &cpuset);
            pthread_setaffinity_np(pthread_self(), sizeof(cpu_set_t), &cpuset);
#endif
            int64_t my_chunk = core.is_pcore ? p_chunk : e_chunk;
            while (true) {
                int64_t cur = cursor.load(std::memory_order_relaxed);
                int64_t rem = total_rows - cur;
                if (rem <= 0) break;
                int64_t take = std::min(my_chunk, std::max<int64_t>(1, rem / (n_workers * 2)));
                if (take < 1) take = 1;
                int64_t start = cursor.fetch_add(take, std::memory_order_relaxed);
                if (start >= total_rows) break;
                int64_t end = std::min(total_rows, start + take);
                fn(start, end, tid);
            }
        });
    }
    for (auto &t : threads) t.join();
}

} /* namespace obuntu_llm */
