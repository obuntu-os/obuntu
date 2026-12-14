/*
 * hybrid_pe_scheduler.hpp — Persistent Linux Hybrid P-Core / E-Core Weighted Thread Pool
 *
 * Improvements:
 *   - Reads `/sys/devices/cpu_core/cpus` and `/sys/devices/cpu_atom/cpus` FIRST on Intel
 *     hybrid CPUs (falls back to cpufreq max-frequency clustering on other architectures).
 *   - Respects the process's current `sched_getaffinity` mask and handles sparse/offline CPUs.
 *   - Uses a persistent pinned worker pool with generation counters (zero per-GEMV thread
 *     spawn overhead — critical because spawning std::thread takes ~20-50 us per call).
 */
#pragma once

#include <algorithm>
#include <atomic>
#include <condition_variable>
#include <cstdint>
#include <fstream>
#include <functional>
#include <map>
#include <mutex>
#include <pthread.h>
#include <sched.h>
#include <set>
#include <sstream>
#include <string>
#include <thread>
#include <vector>

namespace obuntu_llm {

struct CpuCoreInfo {
    int cpu_id = 0;
    int core_id = 0;
    int max_khz = 0;
    bool is_pcore = true;
};

inline std::set<int> parse_sysfs_cpulist(const std::string &path) {
    std::set<int> out;
    std::ifstream f(path);
    std::string line;
    if (!f || !std::getline(f, line)) return out;
    std::stringstream ss(line);
    std::string tok;
    while (std::getline(ss, tok, ',')) {
        auto dash = tok.find('-');
        if (dash != std::string::npos) {
            int a = std::stoi(tok.substr(0, dash));
            int b = std::stoi(tok.substr(dash + 1));
            for (int c = a; c <= b; ++c) out.insert(c);
        } else if (!tok.empty()) {
            out.insert(std::stoi(tok));
        }
    }
    return out;
}

struct HybridTopology {
    std::vector<CpuCoreInfo> physical_cores;
    int p_count = 0;
    int e_count = 0;
    bool is_hybrid = false;

    static HybridTopology detect() {
        HybridTopology topo;
        std::set<int> allowed;
#ifdef __linux__
        cpu_set_t cur_mask;
        CPU_ZERO(&cur_mask);
        if (sched_getaffinity(0, sizeof(cur_mask), &cur_mask) == 0) {
            for (int c = 0; c < CPU_SETSIZE; ++c) {
                if (CPU_ISSET(c, &cur_mask)) allowed.insert(c);
            }
        }
#endif
        if (allowed.empty()) {
            int n = std::max(1, static_cast<int>(std::thread::hardware_concurrency()));
            for (int c = 0; c < n; ++c) allowed.insert(c);
        }

        const std::set<int> intel_p = parse_sysfs_cpulist("/sys/devices/cpu_core/cpus");
        const std::set<int> intel_e = parse_sysfs_cpulist("/sys/devices/cpu_atom/cpus");
        const bool has_intel_pmu_split = (!intel_p.empty() && !intel_e.empty());

        std::map<int, CpuCoreInfo> by_phys;
        for (int cpu : allowed) {
            std::string base = "/sys/devices/system/cpu/cpu" + std::to_string(cpu);
            int core_id = cpu, pkg_id = 0, max_khz = 0;
            { std::ifstream f(base + "/topology/core_id"); if (f) f >> core_id; }
            { std::ifstream f(base + "/topology/physical_package_id"); if (f) f >> pkg_id; }
            { std::ifstream f(base + "/cpufreq/cpuinfo_max_freq"); if (f) f >> max_khz; }
            int key = (pkg_id << 16) | core_id;
            if (by_phys.find(key) == by_phys.end()) {
                bool is_p = has_intel_pmu_split ? (intel_p.count(cpu) > 0) : true;
                by_phys[key] = CpuCoreInfo{cpu, core_id, max_khz, is_p};
            }
        }

        if (!has_intel_pmu_split) {
            int global_max = 0;
            for (const auto &kv : by_phys) global_max = std::max(global_max, kv.second.max_khz);
            int threshold = static_cast<int>(global_max * 0.85);
            for (auto &kv : by_phys) {
                if (global_max > 0 && kv.second.max_khz > 0 && kv.second.max_khz < threshold) {
                    kv.second.is_pcore = false;
                }
            }
        }

        for (const auto &kv : by_phys) {
            if (kv.second.is_pcore) topo.p_count++; else topo.e_count++;
            topo.physical_cores.push_back(kv.second);
        }
        /* Sort P-cores first so subset worker counts always prioritize P-cores */
        std::stable_sort(topo.physical_cores.begin(), topo.physical_cores.end(),
            [](const CpuCoreInfo &a, const CpuCoreInfo &b) {
                if (a.is_pcore != b.is_pcore) return a.is_pcore > b.is_pcore;
                return a.cpu_id < b.cpu_id;
            });
        topo.is_hybrid = (topo.p_count > 0 && topo.e_count > 0);
        return topo;
    }
};

/*
 * Persistent pinned worker pool with weighted dynamic work-stealing.
 * Zero thread-spawn overhead across decode GEMV calls.
 */
class HybridThreadPool {
public:
    explicit HybridThreadPool(const HybridTopology &topo, int max_workers)
        : n_workers_(std::max(1, std::min<int>(max_workers, static_cast<int>(topo.physical_cores.size())))) {
        cores_.assign(topo.physical_cores.begin(), topo.physical_cores.begin() + n_workers_);
        /* Spawn n_workers_ - 1 background workers; calling thread runs tid=0 */
        workers_.reserve(n_workers_ > 1 ? n_workers_ - 1 : 0);
        for (int tid = 1; tid < n_workers_; ++tid) {
            workers_.emplace_back([this, tid]() { worker_loop(tid); });
        }
    }

    ~HybridThreadPool() {
        {
            std::lock_guard<std::mutex> lk(mu_);
            stop_ = true;
            gen_++;
        }
        cv_start_.notify_all();
        for (auto &t : workers_) t.join();
    }

    HybridThreadPool(const HybridThreadPool &) = delete;
    HybridThreadPool &operator=(const HybridThreadPool &) = delete;

    template <typename Fn>
    void parallel_for(int64_t total_rows, int64_t base_chunk, double pe_ratio, Fn &&fn) {
        if (total_rows <= 0) return;
        if (n_workers_ <= 1 || total_rows <= base_chunk) {
            fn(0, total_rows, 0);
            return;
        }
        total_rows_ = total_rows;
        p_chunk_ = std::max<int64_t>(1, static_cast<int64_t>(base_chunk * pe_ratio));
        e_chunk_ = std::max<int64_t>(1, base_chunk);
        cursor_.store(0, std::memory_order_relaxed);
        remaining_workers_.store(n_workers_ - 1, std::memory_order_release);
        fn_ = [&](int64_t s, int64_t e, int tid) { fn(s, e, tid); };

        {
            std::lock_guard<std::mutex> lk(mu_);
            gen_++;
        }
        cv_start_.notify_all();

        run_work(0);

        /* Wait for background workers to finish this generation */
        if (remaining_workers_.load(std::memory_order_acquire) > 0) {
            std::unique_lock<std::mutex> lk(mu_done_);
            cv_done_.wait(lk, [&]() { return remaining_workers_.load(std::memory_order_acquire) == 0; });
        }
    }

    int worker_count() const { return n_workers_; }

private:
    void run_work(int tid) {
        int64_t my_chunk = cores_[tid].is_pcore ? p_chunk_ : e_chunk_;
        while (true) {
            int64_t cur = cursor_.load(std::memory_order_relaxed);
            int64_t rem = total_rows_ - cur;
            if (rem <= 0) break;
            int64_t take = std::min(my_chunk, std::max<int64_t>(1, rem / (n_workers_ * 2)));
            int64_t start = cursor_.fetch_add(take, std::memory_order_relaxed);
            if (start >= total_rows_) break;
            int64_t end = std::min(total_rows_, start + take);
            fn_(start, end, tid);
        }
    }

    void worker_loop(int tid) {
#ifdef __linux__
        cpu_set_t cpuset;
        CPU_ZERO(&cpuset);
        CPU_SET(cores_[tid].cpu_id, &cpuset);
        pthread_setaffinity_np(pthread_self(), sizeof(cpu_set_t), &cpuset);
#endif
        uint64_t local_gen = 0;
        while (true) {
            {
                std::unique_lock<std::mutex> lk(mu_);
                cv_start_.wait(lk, [&]() { return gen_ != local_gen; });
                if (stop_) return;
                local_gen = gen_;
            }
            run_work(tid);
            if (remaining_workers_.fetch_sub(1, std::memory_order_acq_rel) == 1) {
                std::lock_guard<std::mutex> lk(mu_done_);
                cv_done_.notify_one();
            }
        }
    }

    int n_workers_;
    std::vector<CpuCoreInfo> cores_;
    std::vector<std::thread> workers_;
    std::mutex mu_;
    std::condition_variable cv_start_;
    std::mutex mu_done_;
    std::condition_variable cv_done_;
    uint64_t gen_ = 0;
    bool stop_ = false;
    int64_t total_rows_ = 0;
    int64_t p_chunk_ = 1;
    int64_t e_chunk_ = 1;
    std::atomic<int64_t> cursor_{0};
    std::atomic<int> remaining_workers_{0};
    std::function<void(int64_t, int64_t, int)> fn_;
};

} /* namespace obuntu_llm */
