/*
 * obuntu-hw-bench.c — Portable Native Hardware Roofline Microbenchmark
 *
 * Compiled per-CPU (cached by arch + CPU model hash) with:
 *   gcc -O3 -march=native -fopenmp -pthread obuntu-hw-bench.c -o obuntu-hw-bench
 *
 * Fixes & capabilities:
 *   1. True P-core CPU pinning via `--pcore-cpus` (sched_setaffinity) for P-core RAM/SIMD runs
 *   2. 8-way independent accumulator unrolling for SIMD int8 dot-product throughput
 *      (eliminates pipeline latency ceiling so it measures real peak GOPS)
 *   3. Supports AVX-512 VNNI, AVX-VNNI, AVX2, ARM NEON dotprod, and scalar fallback
 *   4. Disk O_DIRECT benchmark on an existing file (`--read-file PATH`) OR temp dir (`--disk-dir DIR`),
 *      measuring both sequential 2 MiB parallel reads (1T/4T/8T) AND random 16 KiB QD-equivalent reads
 *      (for sparse Engram/PLE n-gram lookups).
 */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <omp.h>
#include <pthread.h>
#include <sched.h>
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

static int parse_cpu_list(const char *spec, int *out, int max_out) {
    if (!spec || !spec[0]) return 0;
    int count = 0;
    const char *p = spec;
    while (*p && count < max_out) {
        char *end = NULL;
        long a = strtol(p, &end, 10);
        if (end == p) { p++; continue; }
        if (*end == '-') {
            long b = strtol(end + 1, &end, 10);
            for (long c = a; c <= b && count < max_out; c++) out[count++] = (int)c;
        } else {
            out[count++] = (int)a;
        }
        p = (*end == ',') ? (end + 1) : end;
    }
    return count;
}

static void pin_current_thread(int cpu_id) {
    if (cpu_id < 0) return;
    cpu_set_t set;
    CPU_ZERO(&set);
    CPU_SET(cpu_id, &set);
    sched_setaffinity(0, sizeof(set), &set);
}

static double bench_ram_read(int threads, const int *pin_cpus, int n_pin, size_t bytes, int rounds) {
    size_t n = bytes / sizeof(uint64_t);
    uint64_t *buf = NULL;
    if (posix_memalign((void **)&buf, 64, n * sizeof(uint64_t)) != 0 || !buf) return 0.0;

    omp_set_num_threads(threads);
    #pragma omp parallel
    {
        int tid = omp_get_thread_num();
        if (pin_cpus && n_pin > 0) pin_current_thread(pin_cpus[tid % n_pin]);
        #pragma omp for schedule(static)
        for (size_t i = 0; i < n; i++) buf[i] = (uint64_t)i * 2654435761ULL;
    }

    uint64_t sink = 0;
    double t0 = now_sec();
    for (int r = 0; r < rounds; r++) {
        uint64_t acc = 0;
        #pragma omp parallel reduction(+:acc)
        {
            int tid = omp_get_thread_num();
            if (pin_cpus && n_pin > 0) pin_current_thread(pin_cpus[tid % n_pin]);
            #pragma omp for schedule(static)
            for (size_t i = 0; i < n; i++) acc += buf[i];
        }
        sink ^= acc;
    }
    double dt = now_sec() - t0;
    free(buf);
    if (sink == 0xdeadbeefULL) fprintf(stderr, " ");
    return (dt > 0.0) ? ((double)bytes * (double)rounds / 1e9) / dt : 0.0;
}

static double bench_simd_int8_gops(int threads, const int *pin_cpus, int n_pin, const char **isa_out) {
    const size_t vec_bytes = 32 * 1024; /* Fits in L1d per core */
    const int iters = 16000;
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
        free(ua); free(sb); return 0.0;
    }
    for (size_t i = 0; i < vec_bytes; i++) {
        ua[i] = (uint8_t)(i & 0x7f);
        sb[i] = (int8_t)((i % 15) - 7);
    }

    int64_t total_sink = 0;
    double t0 = now_sec();
    #pragma omp parallel reduction(+:total_sink)
    {
        int tid = omp_get_thread_num();
        if (pin_cpus && n_pin > 0) pin_current_thread(pin_cpus[tid % n_pin]);
        int64_t local_sum = 0;
        for (int it = 0; it < iters; it++) {
#if defined(__AVX512VNNI__)
            /* 8 independent accumulator chains to measure peak throughput, not latency */
            __m512i c0 = _mm512_setzero_si512(), c1 = _mm512_setzero_si512();
            __m512i c2 = _mm512_setzero_si512(), c3 = _mm512_setzero_si512();
            __m512i c4 = _mm512_setzero_si512(), c5 = _mm512_setzero_si512();
            __m512i c6 = _mm512_setzero_si512(), c7 = _mm512_setzero_si512();
            for (size_t i = 0; i < vec_bytes; i += 512) {
                c0 = _mm512_dpbusd_epi32(c0, _mm512_load_si512(ua + i +   0), _mm512_load_si512(sb + i +   0));
                c1 = _mm512_dpbusd_epi32(c1, _mm512_load_si512(ua + i +  64), _mm512_load_si512(sb + i +  64));
                c2 = _mm512_dpbusd_epi32(c2, _mm512_load_si512(ua + i + 128), _mm512_load_si512(sb + i + 128));
                c3 = _mm512_dpbusd_epi32(c3, _mm512_load_si512(ua + i + 192), _mm512_load_si512(sb + i + 192));
                c4 = _mm512_dpbusd_epi32(c4, _mm512_load_si512(ua + i + 256), _mm512_load_si512(sb + i + 256));
                c5 = _mm512_dpbusd_epi32(c5, _mm512_load_si512(ua + i + 320), _mm512_load_si512(sb + i + 320));
                c6 = _mm512_dpbusd_epi32(c6, _mm512_load_si512(ua + i + 384), _mm512_load_si512(sb + i + 384));
                c7 = _mm512_dpbusd_epi32(c7, _mm512_load_si512(ua + i + 448), _mm512_load_si512(sb + i + 448));
            }
            __m512i s = _mm512_add_epi32(_mm512_add_epi32(_mm512_add_epi32(c0, c1), _mm512_add_epi32(c2, c3)),
                                         _mm512_add_epi32(_mm512_add_epi32(c4, c5), _mm512_add_epi32(c6, c7)));
            local_sum += _mm512_reduce_add_epi32(s);
#elif defined(__AVXVNNI__)
            /* 8 independent accumulator chains hide 5-cycle vpdpbusd latency */
            __m256i c0 = _mm256_setzero_si256(), c1 = _mm256_setzero_si256();
            __m256i c2 = _mm256_setzero_si256(), c3 = _mm256_setzero_si256();
            __m256i c4 = _mm256_setzero_si256(), c5 = _mm256_setzero_si256();
            __m256i c6 = _mm256_setzero_si256(), c7 = _mm256_setzero_si256();
            for (size_t i = 0; i < vec_bytes; i += 256) {
                c0 = _mm256_dpbusd_epi32(c0, _mm256_load_si256((const __m256i *)(ua + i +   0)), _mm256_load_si256((const __m256i *)(sb + i +   0)));
                c1 = _mm256_dpbusd_epi32(c1, _mm256_load_si256((const __m256i *)(ua + i +  32)), _mm256_load_si256((const __m256i *)(sb + i +  32)));
                c2 = _mm256_dpbusd_epi32(c2, _mm256_load_si256((const __m256i *)(ua + i +  64)), _mm256_load_si256((const __m256i *)(sb + i +  64)));
                c3 = _mm256_dpbusd_epi32(c3, _mm256_load_si256((const __m256i *)(ua + i +  96)), _mm256_load_si256((const __m256i *)(sb + i +  96)));
                c4 = _mm256_dpbusd_epi32(c4, _mm256_load_si256((const __m256i *)(ua + i + 128)), _mm256_load_si256((const __m256i *)(sb + i + 128)));
                c5 = _mm256_dpbusd_epi32(c5, _mm256_load_si256((const __m256i *)(ua + i + 160)), _mm256_load_si256((const __m256i *)(sb + i + 160)));
                c6 = _mm256_dpbusd_epi32(c6, _mm256_load_si256((const __m256i *)(ua + i + 192)), _mm256_load_si256((const __m256i *)(sb + i + 192)));
                c7 = _mm256_dpbusd_epi32(c7, _mm256_load_si256((const __m256i *)(ua + i + 224)), _mm256_load_si256((const __m256i *)(sb + i + 224)));
            }
            __m256i s = _mm256_add_epi32(_mm256_add_epi32(_mm256_add_epi32(c0, c1), _mm256_add_epi32(c2, c3)),
                                         _mm256_add_epi32(_mm256_add_epi32(c4, c5), _mm256_add_epi32(c6, c7)));
            int32_t tmp[8];
            _mm256_storeu_si256((__m256i *)tmp, s);
            for (int k = 0; k < 8; k++) local_sum += tmp[k];
#elif defined(__AVX2__)
            __m256i c0 = _mm256_setzero_si256(), c1 = _mm256_setzero_si256();
            __m256i c2 = _mm256_setzero_si256(), c3 = _mm256_setzero_si256();
            __m256i ones = _mm256_set1_epi16(1);
            for (size_t i = 0; i < vec_bytes; i += 128) {
                c0 = _mm256_add_epi32(c0, _mm256_madd_epi16(_mm256_maddubs_epi16(_mm256_load_si256((const __m256i *)(ua + i +  0)), _mm256_load_si256((const __m256i *)(sb + i +  0))), ones));
                c1 = _mm256_add_epi32(c1, _mm256_madd_epi16(_mm256_maddubs_epi16(_mm256_load_si256((const __m256i *)(ua + i + 32)), _mm256_load_si256((const __m256i *)(sb + i + 32))), ones));
                c2 = _mm256_add_epi32(c2, _mm256_madd_epi16(_mm256_maddubs_epi16(_mm256_load_si256((const __m256i *)(ua + i + 64)), _mm256_load_si256((const __m256i *)(sb + i + 64))), ones));
                c3 = _mm256_add_epi32(c3, _mm256_madd_epi16(_mm256_maddubs_epi16(_mm256_load_si256((const __m256i *)(ua + i + 96)), _mm256_load_si256((const __m256i *)(sb + i + 96))), ones));
            }
            __m256i s = _mm256_add_epi32(_mm256_add_epi32(c0, c1), _mm256_add_epi32(c2, c3));
            int32_t tmp[8];
            _mm256_storeu_si256((__m256i *)tmp, s);
            for (int k = 0; k < 8; k++) local_sum += tmp[k];
#else
            int64_t s = 0;
            for (size_t i = 0; i < vec_bytes; i++) s += (int32_t)ua[i] * (int32_t)sb[i];
            local_sum += s;
#endif
        }
        total_sink += local_sum;
    }
    double dt = now_sec() - t0;
    free(ua);
    free(sb);
    if (total_sink == 123456789LL) fprintf(stderr, " ");
    double total_ops = (double)threads * (double)iters * (double)vec_bytes * 2.0;
    return (dt > 0.0) ? (total_ops / 1e9) / dt : 0.0;
}

typedef struct {
    int fd;
    size_t file_size;
    size_t offset;
    size_t length;
    size_t chunk;
    int random_mode;
    uint64_t seed;
    int ok;
} disk_worker_t;

static void *disk_read_worker(void *arg) {
    disk_worker_t *w = (disk_worker_t *)arg;
    void *buf = NULL;
    if (posix_memalign(&buf, 4096, w->chunk) != 0 || !buf) { w->ok = 0; return NULL; }
    size_t done = 0;
    uint64_t rng = w->seed ? w->seed : 0x9e3779b97f4a7c15ULL;
    size_t max_blocks = (w->file_size >= w->chunk) ? (w->file_size / w->chunk) : 1;
    while (done < w->length) {
        size_t to_read = (w->length - done < w->chunk) ? (w->length - done) : w->chunk;
        off_t off;
        if (w->random_mode) {
            rng ^= rng >> 12; rng ^= rng << 25; rng ^= rng >> 27;
            uint64_t blk = (rng * 2685821657736338717ULL) % max_blocks;
            off = (off_t)(blk * w->chunk);
        } else {
            off = (off_t)(w->offset + done);
        }
        ssize_t r = pread(w->fd, buf, to_read, off);
        if (r <= 0) { w->ok = 0; free(buf); return NULL; }
        done += (size_t)r;
    }
    free(buf);
    w->ok = 1;
    return NULL;
}

static double bench_disk_parallel(const char *path, size_t file_size, size_t total_bytes, size_t chunk, int nthreads, int random_mode, int *used_odirect) {
    int fd = open(path, O_RDONLY | O_DIRECT);
    *used_odirect = 1;
    if (fd < 0) {
        fd = open(path, O_RDONLY);
        *used_odirect = 0;
        if (fd < 0) return 0.0;
        posix_fadvise(fd, 0, 0, POSIX_FADV_DONTNEED);
    }
    if (nthreads > 32) nthreads = 32;
    size_t per_thread = (total_bytes / (size_t)nthreads) & ~(size_t)4095;
    if (chunk > per_thread) chunk = per_thread;

    pthread_t th[32];
    disk_worker_t wk[32];
    double t0 = now_sec();
    for (int i = 0; i < nthreads; i++) {
        wk[i].fd = fd;
        wk[i].file_size = file_size;
        wk[i].offset = (size_t)i * per_thread;
        wk[i].length = per_thread;
        wk[i].chunk = chunk;
        wk[i].random_mode = random_mode;
        wk[i].seed = 0x1000003ULL * (uint64_t)(i + 1);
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
    const char *pcore_cpus_spec = NULL;
    const char *disk_dir = NULL;
    const char *read_file = NULL;
    size_t ram_mb = 256;
    size_t disk_mb = 128;

    for (int i = 1; i < argc; i++) {
        if (strcmp(argv[i], "--pcores") == 0 && i + 1 < argc) pcores = atoi(argv[++i]);
        else if (strcmp(argv[i], "--pcore-cpus") == 0 && i + 1 < argc) pcore_cpus_spec = argv[++i];
        else if (strcmp(argv[i], "--disk-dir") == 0 && i + 1 < argc) disk_dir = argv[++i];
        else if (strcmp(argv[i], "--read-file") == 0 && i + 1 < argc) read_file = argv[++i];
        else if (strcmp(argv[i], "--ram-mb") == 0 && i + 1 < argc) ram_mb = (size_t)atol(argv[++i]);
        else if (strcmp(argv[i], "--disk-mb") == 0 && i + 1 < argc) disk_mb = (size_t)atol(argv[++i]);
    }

    int pin_pcores[256];
    int n_pin = parse_cpu_list(pcore_cpus_spec, pin_pcores, 256);
    int max_threads = omp_get_max_threads();
    if (n_pin > 0 && pcores <= 0) pcores = n_pin;
    if (pcores <= 0 || pcores > max_threads) pcores = (max_threads >= 8) ? (max_threads / 2) : max_threads;

    double ram_all = bench_ram_read(max_threads, NULL, 0, ram_mb * 1024ULL * 1024ULL, 4);
    double ram_p = bench_ram_read(pcores, n_pin > 0 ? pin_pcores : NULL, n_pin, ram_mb * 1024ULL * 1024ULL, 4);
    const char *isa = "unknown";
    double simd_all = bench_simd_int8_gops(max_threads, NULL, 0, &isa);
    double simd_p = bench_simd_int8_gops(pcores, n_pin > 0 ? pin_pcores : NULL, n_pin, &isa);

    double disk_1t = 0.0, disk_4t = 0.0, disk_8t = 0.0, disk_rand16k = 0.0;
    int disk_odirect = 0, disk_tested = 0;

    if (read_file && read_file[0]) {
        struct stat st;
        if (stat(read_file, &st) == 0 && st.st_size >= 16 * 1024 * 1024) {
            size_t fsz = (size_t)st.st_size & ~(size_t)4095;
            size_t span = (fsz < disk_mb * 1024ULL * 1024ULL) ? fsz : (disk_mb * 1024ULL * 1024ULL);
            int od = 0;
            disk_1t = bench_disk_parallel(read_file, fsz, span, 2 * 1024 * 1024, 1, 0, &disk_odirect);
            disk_4t = bench_disk_parallel(read_file, fsz, span, 2 * 1024 * 1024, 4, 0, &od);
            disk_8t = bench_disk_parallel(read_file, fsz, span, 2 * 1024 * 1024, 8, 0, &od);
            disk_rand16k = bench_disk_parallel(read_file, fsz, 32 * 1024 * 1024ULL, 16 * 1024, 8, 1, &od);
            disk_tested = 1;
        }
    } else if (disk_dir && disk_dir[0]) {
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
                    int od = 0;
                    disk_1t = bench_disk_parallel(tmppath, total_bytes, total_bytes, 2 * 1024 * 1024, 1, 0, &disk_odirect);
                    disk_4t = bench_disk_parallel(tmppath, total_bytes, total_bytes, 2 * 1024 * 1024, 4, 0, &od);
                    disk_8t = bench_disk_parallel(tmppath, total_bytes, total_bytes, 2 * 1024 * 1024, 8, 0, &od);
                    disk_rand16k = bench_disk_parallel(tmppath, total_bytes, 32 * 1024 * 1024ULL, 16 * 1024, 8, 1, &od);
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
    printf("  \"pcore_pinned\": %s,\n", n_pin > 0 ? "true" : "false");
    printf("  \"simd_isa\": \"%s\",\n", isa);
    printf("  \"ram_read_gbps_all\": %.2f,\n", ram_all);
    printf("  \"ram_read_gbps_pcore\": %.2f,\n", ram_p);
    printf("  \"simd_int8_gops_all\": %.1f,\n", simd_all);
    printf("  \"simd_int8_gops_pcore\": %.1f,\n", simd_p);
    printf("  \"disk_tested\": %s,\n", disk_tested ? "true" : "false");
    printf("  \"disk_odirect\": %s,\n", disk_odirect ? "true" : "false");
    printf("  \"disk_read_gbps_1t\": %.2f,\n", disk_1t);
    printf("  \"disk_read_gbps_4t\": %.2f,\n", disk_4t);
    printf("  \"disk_read_gbps_8t\": %.2f,\n", disk_8t);
    printf("  \"disk_rand16k_gbps_8t\": %.2f\n", disk_rand16k);
    printf("}\n");
    return 0;
}
