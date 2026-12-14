/*
 * obuntu-hw-bench.c — Portable Native Hardware Roofline Microbenchmark
 *
 * Compiled on-demand per machine with:
 *   gcc -O3 -march=native -fopenmp -pthread obuntu-hw-bench.c -o obuntu-hw-bench
 *
 * Measures actual hardware capabilities for Obuntu's universal LLM splitter &
 * AI-delegated machine tuner:
 *   1. Sustained DDR read bandwidth (all threads + optional P-core count)
 *   2. Native SIMD int8 dot-product throughput (AVX-512 VNNI / AVX-VNNI / AVX2 / NEON)
 *   3. Optional parallel O_DIRECT aligned storage read scaling (1T vs 4T vs 8T)
 *      to detect exFAT serialization, LUKS crypto bottlenecks, and Gen3/4/5 NVMe limits.
 *
 * Outputs clean JSON on stdout. Zero external dependencies beyond glibc + libgomp.
 */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <omp.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

#if defined(__x86_64__) || defined(_M_X64)
#include <immintrin.h>
#endif

static double now_sec(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (double)ts.tv_sec + (double)ts.tv_nsec * 1e-9;
}

static double bench_ram_read(int threads, size_t bytes, int rounds) {
    size_t n = bytes / sizeof(uint64_t);
    uint64_t *buf = NULL;
    if (posix_memalign((void **)&buf, 64, n * sizeof(uint64_t)) != 0 || !buf) {
        return 0.0;
    }
    omp_set_num_threads(threads);
    #pragma omp parallel for schedule(static)
    for (size_t i = 0; i < n; i++) {
        buf[i] = (uint64_t)i * 2654435761ULL;
    }

    uint64_t sink = 0;
    double t0 = now_sec();
    for (int r = 0; r < rounds; r++) {
        uint64_t acc = 0;
        #pragma omp parallel for reduction(+:acc) schedule(static)
        for (size_t i = 0; i < n; i++) {
            acc += buf[i];
        }
        sink ^= acc;
    }
    double dt = now_sec() - t0;
    free(buf);
    if (sink == 0xdeadbeefULL) fprintf(stderr, " ");
    return (dt > 0.0) ? ((double)bytes * (double)rounds / 1e9) / dt : 0.0;
}

static double bench_simd_int8_gops(int threads, const char **isa_out) {
    const size_t vec_bytes = 64 * 1024; /* Fits in L1/L2 per thread to measure pure compute */
    const int iters = 8000;
    omp_set_num_threads(threads);

#if defined(__AVX512VNNI__)
    *isa_out = "avx512_vnni";
#elif defined(__AVXVNNI__)
    *isa_out = "avx_vnni";
#elif defined(__AVX2__)
    *isa_out = "avx2";
#elif defined(__ARM_FEATURE_DOTPROD)
    *isa_out = "neon_dotprod";
#elif defined(__aarch64__)
    *isa_out = "neon";
#else
    *isa_out = "scalar";
#endif

    uint8_t *ua = NULL;
    int8_t *sb = NULL;
    if (posix_memalign((void **)&ua, 64, vec_bytes) != 0 ||
        posix_memalign((void **)&sb, 64, vec_bytes) != 0) {
        free(ua);
        free(sb);
        return 0.0;
    }
    for (size_t i = 0; i < vec_bytes; i++) {
        ua[i] = (uint8_t)(i & 0x7f);
        sb[i] = (int8_t)((i % 15) - 7);
    }

    int64_t total_sink = 0;
    double t0 = now_sec();
    #pragma omp parallel reduction(+:total_sink)
    {
        int64_t local_sum = 0;
        for (int it = 0; it < iters; it++) {
#if defined(__AVX512VNNI__)
            __m512i acc0 = _mm512_setzero_si512();
            __m512i acc1 = _mm512_setzero_si512();
            for (size_t i = 0; i < vec_bytes; i += 128) {
                __m512i a0 = _mm512_load_si512((const void *)(ua + i));
                __m512i b0 = _mm512_load_si512((const void *)(sb + i));
                __m512i a1 = _mm512_load_si512((const void *)(ua + i + 64));
                __m512i b1 = _mm512_load_si512((const void *)(sb + i + 64));
                acc0 = _mm512_dpbusd_epi32(acc0, a0, b0);
                acc1 = _mm512_dpbusd_epi32(acc1, a1, b1);
            }
            local_sum += _mm512_reduce_add_epi32(_mm512_add_epi32(acc0, acc1));
#elif defined(__AVXVNNI__)
            __m256i acc0 = _mm256_setzero_si256();
            __m256i acc1 = _mm256_setzero_si256();
            for (size_t i = 0; i < vec_bytes; i += 64) {
                __m256i a0 = _mm256_load_si256((const __m256i *)(ua + i));
                __m256i b0 = _mm256_load_si256((const __m256i *)(sb + i));
                __m256i a1 = _mm256_load_si256((const __m256i *)(ua + i + 32));
                __m256i b1 = _mm256_load_si256((const __m256i *)(sb + i + 32));
                acc0 = _mm256_dpbusd_epi32(acc0, a0, b0);
                acc1 = _mm256_dpbusd_epi32(acc1, a1, b1);
            }
            __m256i s = _mm256_add_epi32(acc0, acc1);
            int32_t tmp[8];
            _mm256_storeu_si256((__m256i *)tmp, s);
            for (int k = 0; k < 8; k++) local_sum += tmp[k];
#elif defined(__AVX2__)
            __m256i acc0 = _mm256_setzero_si256();
            __m256i ones = _mm256_set1_epi16(1);
            for (size_t i = 0; i < vec_bytes; i += 32) {
                __m256i a0 = _mm256_load_si256((const __m256i *)(ua + i));
                __m256i b0 = _mm256_load_si256((const __m256i *)(sb + i));
                __m256i p16 = _mm256_maddubs_epi16(a0, b0);
                acc0 = _mm256_add_epi32(acc0, _mm256_madd_epi16(p16, ones));
            }
            int32_t tmp[8];
            _mm256_storeu_si256((__m256i *)tmp, acc0);
            for (int k = 0; k < 8; k++) local_sum += tmp[k];
#else
            int64_t s = 0;
            for (size_t i = 0; i < vec_bytes; i++) {
                s += (int32_t)ua[i] * (int32_t)sb[i];
            }
            local_sum += s;
#endif
        }
        total_sink += local_sum;
    }
    double dt = now_sec() - t0;
    free(ua);
    free(sb);
    if (total_sink == 123456789LL) fprintf(stderr, " ");
    /* 2 ops (mul + add) per byte element */
    double total_ops = (double)threads * (double)iters * (double)vec_bytes * 2.0;
    return (dt > 0.0) ? (total_ops / 1e9) / dt : 0.0;
}

typedef struct {
    int fd;
    size_t offset;
    size_t length;
    size_t chunk;
    int ok;
} disk_worker_t;

static void *disk_read_worker(void *arg) {
    disk_worker_t *w = (disk_worker_t *)arg;
    void *buf = NULL;
    if (posix_memalign(&buf, 4096, w->chunk) != 0 || !buf) {
        w->ok = 0;
        return NULL;
    }
    size_t done = 0;
    while (done < w->length) {
        size_t to_read = (w->length - done < w->chunk) ? (w->length - done) : w->chunk;
        ssize_t r = pread(w->fd, buf, to_read, (off_t)(w->offset + done));
        if (r <= 0) {
            w->ok = 0;
            free(buf);
            return NULL;
        }
        done += (size_t)r;
    }
    free(buf);
    w->ok = 1;
    return NULL;
}

static double bench_disk_parallel(const char *path, size_t total_bytes, int nthreads, int *used_odirect) {
    int flags = O_RDONLY | O_DIRECT;
    int fd = open(path, flags);
    *used_odirect = 1;
    if (fd < 0) {
        fd = open(path, O_RDONLY);
        *used_odirect = 0;
        if (fd < 0) return 0.0;
        posix_fadvise(fd, 0, 0, POSIX_FADV_DONTNEED);
    }

    size_t per_thread = (total_bytes / (size_t)nthreads) & ~(size_t)4095;
    size_t chunk = 2 * 1024 * 1024; /* 2 MiB aligned — matches MoE expert matrix read size */
    if (chunk > per_thread) chunk = per_thread;

    pthread_t th[32];
    disk_worker_t wk[32];
    if (nthreads > 32) nthreads = 32;

    double t0 = now_sec();
    for (int i = 0; i < nthreads; i++) {
        wk[i].fd = fd;
        wk[i].offset = (size_t)i * per_thread;
        wk[i].length = per_thread;
        wk[i].chunk = chunk;
        wk[i].ok = 0;
        pthread_create(&th[i], NULL, disk_read_worker, &wk[i]);
    }
    int all_ok = 1;
    for (int i = 0; i < nthreads; i++) {
        pthread_join(th[i], NULL);
        if (!wk[i].ok) all_ok = 0;
    }
    double dt = now_sec() - t0;
    close(fd);
    if (!all_ok || dt <= 0.0) return 0.0;
    return ((double)(per_thread * (size_t)nthreads) / 1e9) / dt;
}

int main(int argc, char **argv) {
    int pcores = 0;
    const char *disk_dir = NULL;
    size_t ram_mb = 256;
    size_t disk_mb = 128;

    for (int i = 1; i < argc; i++) {
        if (strcmp(argv[i], "--pcores") == 0 && i + 1 < argc) {
            pcores = atoi(argv[++i]);
        } else if (strcmp(argv[i], "--disk-dir") == 0 && i + 1 < argc) {
            disk_dir = argv[++i];
        } else if (strcmp(argv[i], "--ram-mb") == 0 && i + 1 < argc) {
            ram_mb = (size_t)atol(argv[++i]);
        } else if (strcmp(argv[i], "--disk-mb") == 0 && i + 1 < argc) {
            disk_mb = (size_t)atol(argv[++i]);
        }
    }

    int max_threads = omp_get_max_threads();
    if (pcores <= 0 || pcores > max_threads) {
        pcores = (max_threads >= 8) ? (max_threads / 2) : max_threads;
    }

    double ram_all = bench_ram_read(max_threads, ram_mb * 1024ULL * 1024ULL, 4);
    double ram_p = bench_ram_read(pcores, ram_mb * 1024ULL * 1024ULL, 4);
    const char *isa = "unknown";
    double simd_all = bench_simd_int8_gops(max_threads, &isa);
    double simd_p = bench_simd_int8_gops(pcores, &isa);

    double disk_1t = 0.0, disk_4t = 0.0, disk_8t = 0.0;
    int disk_odirect = 0;
    int disk_tested = 0;
    if (disk_dir && disk_dir[0]) {
        char tmppath[1024];
        snprintf(tmppath, sizeof(tmppath), "%s/.obuntu-hw-bench-%d.tmp", disk_dir, (int)getpid());
        size_t total_bytes = disk_mb * 1024ULL * 1024ULL;
        int wfd = open(tmppath, O_CREAT | O_TRUNC | O_WRONLY, 0600);
        if (wfd >= 0) {
            size_t blk = 4 * 1024 * 1024;
            void *wbuf = NULL;
            if (posix_memalign(&wbuf, 4096, blk) == 0 && wbuf) {
                memset(wbuf, 0xA5, blk);
                size_t written = 0;
                int wok = 1;
                while (written < total_bytes) {
                    size_t n = (total_bytes - written < blk) ? (total_bytes - written) : blk;
                    if (write(wfd, wbuf, n) != (ssize_t)n) { wok = 0; break; }
                    written += n;
                }
                fsync(wfd);
                close(wfd);
                free(wbuf);
                if (wok) {
                    disk_1t = bench_disk_parallel(tmppath, total_bytes, 1, &disk_odirect);
                    int od4 = 0, od8 = 0;
                    disk_4t = bench_disk_parallel(tmppath, total_bytes, 4, &od4);
                    disk_8t = bench_disk_parallel(tmppath, total_bytes, 8, &od8);
                    disk_tested = 1;
                }
            } else {
                close(wfd);
            }
            unlink(tmppath);
        }
    }

    printf("{\n");
    printf("  \"max_threads\": %d,\n", max_threads);
    printf("  \"pcore_threads\": %d,\n", pcores);
    printf("  \"simd_isa\": \"%s\",\n", isa);
    printf("  \"ram_read_gbps_all\": %.2f,\n", ram_all);
    printf("  \"ram_read_gbps_pcore\": %.2f,\n", ram_p);
    printf("  \"simd_int8_gops_all\": %.1f,\n", simd_all);
    printf("  \"simd_int8_gops_pcore\": %.1f,\n", simd_p);
    printf("  \"disk_tested\": %s,\n", disk_tested ? "true" : "false");
    printf("  \"disk_odirect\": %s,\n", disk_odirect ? "true" : "false");
    printf("  \"disk_read_gbps_1t\": %.2f,\n", disk_1t);
    printf("  \"disk_read_gbps_4t\": %.2f,\n", disk_4t);
    printf("  \"disk_read_gbps_8t\": %.2f\n", disk_8t);
    printf("}\n");
    return 0;
}
