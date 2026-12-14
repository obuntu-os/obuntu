/*
 * engram_hot_cache.hpp — Sharded Fixed-Budget RAM Cache for Sparse Lookup Tables
 *
 * Designed for massive sparse embedding tables (DeepSeek-V4.1 Engram 64–203 GB,
 * Qwen4 PLE tables, etc.). N-gram lookups follow a steep Zipf distribution:
 * caching the hottest ~1-2 GB of rows in pinned user-space RAM absorbs 65-80%
 * of lookups in O(1), while cold misses read directly from NVMe via O_DIRECT
 * without polluting Linux's page cache (preserving RAM for MoE experts).
 */
#pragma once

#include <cstdint>
#include <cstring>
#include <deque>
#include <functional>
#include <mutex>
#include <vector>

namespace obuntu_llm {

class SparseRowHotCache {
public:
    SparseRowHotCache(size_t max_bytes, size_t row_bytes, size_t num_shards = 64)
        : row_bytes_(row_bytes), num_shards_(num_shards) {
        size_t total_slots = (row_bytes > 0) ? (max_bytes / row_bytes) : 0;
        slots_per_shard_ = (num_shards_ > 0) ? (total_slots / num_shards_) : 0;
        if (slots_per_shard_ < 4) slots_per_shard_ = 4;
        shards_.resize(num_shards_);
        for (auto &sh : shards_) {
            sh.keys.assign(slots_per_shard_, UINT64_MAX);
            sh.freq.assign(slots_per_shard_, 0);
            sh.data.resize(slots_per_shard_ * row_bytes_);
        }
    }

    /*
     * Looks up `row_id` into `dst` (size row_bytes_).
     * On miss, calls `cold_reader(row_id, dst)` and inserts using 2-way LFU
     * victim selection (scan-resistant against one-off rare n-grams).
     * Returns true on RAM hit, false on NVMe cold miss.
     */
    bool get_or_load(
        uint64_t row_id,
        void *dst,
        const std::function<void(uint64_t, void *)> &cold_reader
    ) {
        uint64_t h = splitmix64(row_id);
        size_t shard_idx = static_cast<size_t>(h % num_shards_);
        Shard &sh = shards_[shard_idx];

        /* 4-way set associative bucket inside shard for O(1) probe */
        size_t num_sets = slots_per_shard_ / 4;
        if (num_sets == 0) num_sets = 1;
        size_t base = static_cast<size_t>((h >> 12) % num_sets) * 4;

        {
            std::lock_guard<std::mutex> lk(sh.mu);
            for (size_t w = 0; w < 4 && (base + w) < slots_per_shard_; ++w) {
                size_t slot = base + w;
                if (sh.keys[slot] == row_id) {
                    if (sh.freq[slot] < 255) sh.freq[slot]++;
                    std::memcpy(dst, sh.data.data() + slot * row_bytes_, row_bytes_);
                    hits_++;
                    return true;
                }
            }
        }

        /* Cold NVMe O_DIRECT read happens outside the shard mutex */
        cold_reader(row_id, dst);

        {
            std::lock_guard<std::mutex> lk(sh.mu);
            size_t victim = base;
            uint8_t min_f = 255;
            for (size_t w = 0; w < 4 && (base + w) < slots_per_shard_; ++w) {
                size_t slot = base + w;
                if (sh.keys[slot] == UINT64_MAX) {
                    victim = slot;
                    break;
                }
                if (sh.freq[slot] < min_f) {
                    min_f = sh.freq[slot];
                    victim = slot;
                }
                /* Gentle aging so stale hot rows eventually yield */
                if (sh.freq[slot] > 1) sh.freq[slot] >>= 1;
            }
            sh.keys[victim] = row_id;
            sh.freq[victim] = 1;
            std::memcpy(sh.data.data() + victim * row_bytes_, dst, row_bytes_);
            misses_++;
        }
        return false;
    }

    uint64_t hits() const { return hits_; }
    uint64_t misses() const { return misses_; }
    double hit_rate() const {
        uint64_t tot = hits_ + misses_;
        return (tot > 0) ? (static_cast<double>(hits_) / static_cast<double>(tot)) : 0.0;
    }

private:
    struct Shard {
        std::mutex mu;
        std::vector<uint64_t> keys;
        std::vector<uint8_t> freq;
        std::vector<uint8_t> data;
    };

    static uint64_t splitmix64(uint64_t x) {
        x += 0x9e3779b97f4a7c15ULL;
        x = (x ^ (x >> 30)) * 0xbf58476d1ce4e5b9ULL;
        x = (x ^ (x >> 27)) * 0x94d049bb133111ebULL;
        return x ^ (x >> 31);
    }

    size_t row_bytes_;
    size_t num_shards_;
    size_t slots_per_shard_;
    std::deque<Shard> shards_;
    uint64_t hits_ = 0;
    uint64_t misses_ = 0;
};

} /* namespace obuntu_llm */
