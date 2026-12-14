/*
 * avx_vnni_iq1_gemv.hpp — Reference AVX2 + AVX-VNNI (vpdpbusd) Low-Bit LUT GEMV Microkernel
 *
 * Targets x86_64 CPUs with AVX2 + AVX-VNNI (such as Intel 12th/13th/14th Gen
 * Raptor Lake i7-13850HX, which lack AVX-512) as well as AVX-512 VNNI hosts.
 *
 * Demonstrates fused 2-bit/nibble LUT unpack via `vpshufb` + int8 dot-product
 * accumulation via `vpdpbusd` (`_mm256_dpbusd_epi32`) with software prefetching,
 * suitable for repacked offline low-bit MoE expert tiles.
 */
#pragma once

#include <cstddef>
#include <cstdint>

#if defined(__x86_64__) || defined(_M_X64)
#include <immintrin.h>
#endif

namespace obuntu_llm {

/*
 * Computes dot product of `n_bytes * 4` 2-bit signed weights packed 4 per byte
 * (2-bit code -> signed int8 LUT in `lut4[4]`, shifted by +128 or symmetric)
 * against quantized uint8 activations `act_u8` with zero-point offset handled
 * externally via `sum_w * act_zero`.
 *
 * Note: requires `n_bytes` to be a multiple of 8 (32 weights per iteration).
 */
inline int32_t dot_2bit_lut_u8_block(
    const uint8_t *packed_w2,
    const uint8_t *act_u8,
    size_t n_bytes,
    const int8_t lut4[4]
) {
#if defined(__AVX2__)
    /* Build 16-entry nibble LUT for lower and upper 2-bit pairs */
    alignas(32) int8_t lut_lo[32];
    alignas(32) int8_t lut_hi[32];
    for (int i = 0; i < 16; ++i) {
        lut_lo[i] = lut_lo[i + 16] = lut4[i & 3];
        lut_hi[i] = lut_hi[i + 16] = lut4[(i >> 2) & 3];
    }
    const __m256i v_lut_lo = _mm256_load_si256(reinterpret_cast<const __m256i *>(lut_lo));
    const __m256i v_lut_hi = _mm256_load_si256(reinterpret_cast<const __m256i *>(lut_hi));
    const __m256i mask_lo = _mm256_set1_epi8(0x03);
    const __m256i mask_nib = _mm256_set1_epi8(0x0F);
    __m256i acc = _mm256_setzero_si256();
#if !defined(__AVXVNNI__)
    const __m256i ones = _mm256_set1_epi16(1);
#endif

    size_t i = 0;
    for (; i + 32 <= n_bytes; i += 32) {
        _mm_prefetch(reinterpret_cast<const char *>(packed_w2 + i + 128), _MM_HINT_T0);
        _mm_prefetch(reinterpret_cast<const char *>(act_u8 + (i + 128) * 4), _MM_HINT_T0);

        __m256i w = _mm256_loadu_si256(reinterpret_cast<const __m256i *>(packed_w2 + i));
        __m256i w0 = _mm256_shuffle_epi8(v_lut_lo, _mm256_and_si256(w, mask_lo));
        __m256i w1 = _mm256_shuffle_epi8(v_lut_hi, _mm256_and_si256(w, mask_nib));
        __m256i w_hi_nib = _mm256_and_si256(_mm256_srli_epi16(w, 4), mask_nib);
        __m256i w2 = _mm256_shuffle_epi8(v_lut_lo, _mm256_and_si256(w_hi_nib, mask_lo));
        __m256i w3 = _mm256_shuffle_epi8(v_lut_hi, w_hi_nib);

        const uint8_t *a_ptr = act_u8 + i * 4;
        __m256i a0 = _mm256_loadu_si256(reinterpret_cast<const __m256i *>(a_ptr + 0));
        __m256i a1 = _mm256_loadu_si256(reinterpret_cast<const __m256i *>(a_ptr + 32));
        __m256i a2 = _mm256_loadu_si256(reinterpret_cast<const __m256i *>(a_ptr + 64));
        __m256i a3 = _mm256_loadu_si256(reinterpret_cast<const __m256i *>(a_ptr + 96));

#if defined(__AVXVNNI__)
        acc = _mm256_dpbusd_epi32(acc, a0, w0);
        acc = _mm256_dpbusd_epi32(acc, a1, w1);
        acc = _mm256_dpbusd_epi32(acc, a2, w2);
        acc = _mm256_dpbusd_epi32(acc, a3, w3);
#else
        acc = _mm256_add_epi32(acc, _mm256_madd_epi16(_mm256_maddubs_epi16(a0, w0), ones));
        acc = _mm256_add_epi32(acc, _mm256_madd_epi16(_mm256_maddubs_epi16(a1, w1), ones));
        acc = _mm256_add_epi32(acc, _mm256_madd_epi16(_mm256_maddubs_epi16(a2, w2), ones));
        acc = _mm256_add_epi32(acc, _mm256_madd_epi16(_mm256_maddubs_epi16(a3, w3), ones));
#endif
    }

    int32_t tmp[8];
    _mm256_storeu_si256(reinterpret_cast<__m256i *>(tmp), acc);
    int32_t sum = tmp[0] + tmp[1] + tmp[2] + tmp[3] + tmp[4] + tmp[5] + tmp[6] + tmp[7];

    /* Tail (matches interleaved planar layout within each 32-byte tile) */
    for (; i < n_bytes; ++i) {
        uint8_t b = packed_w2[i];
        sum += static_cast<int32_t>(act_u8[i * 4 + 0]) * static_cast<int32_t>(lut4[(b >> 0) & 3]);
        sum += static_cast<int32_t>(act_u8[i * 4 + 1]) * static_cast<int32_t>(lut4[(b >> 2) & 3]);
        sum += static_cast<int32_t>(act_u8[i * 4 + 2]) * static_cast<int32_t>(lut4[(b >> 4) & 3]);
        sum += static_cast<int32_t>(act_u8[i * 4 + 3]) * static_cast<int32_t>(lut4[(b >> 6) & 3]);
    }
    return sum;
#else
    /* Portable scalar reference for planar-32 tile layout */
    int32_t sum = 0;
    size_t i = 0;
    for (; i + 32 <= n_bytes; i += 32) {
        const uint8_t *a_ptr = act_u8 + i * 4;
        for (size_t j = 0; j < 32; ++j) {
            uint8_t b = packed_w2[i + j];
            sum += static_cast<int32_t>(a_ptr[0 + j]) * static_cast<int32_t>(lut4[(b >> 0) & 3]);
            sum += static_cast<int32_t>(a_ptr[32 + j]) * static_cast<int32_t>(lut4[(b >> 2) & 3]);
            sum += static_cast<int32_t>(a_ptr[64 + j]) * static_cast<int32_t>(lut4[(b >> 4) & 3]);
            sum += static_cast<int32_t>(a_ptr[96 + j]) * static_cast<int32_t>(lut4[(b >> 6) & 3]);
        }
    }
    for (; i < n_bytes; ++i) {
        uint8_t b = packed_w2[i];
        sum += static_cast<int32_t>(act_u8[i * 4 + 0]) * static_cast<int32_t>(lut4[(b >> 0) & 3]);
        sum += static_cast<int32_t>(act_u8[i * 4 + 1]) * static_cast<int32_t>(lut4[(b >> 2) & 3]);
        sum += static_cast<int32_t>(act_u8[i * 4 + 2]) * static_cast<int32_t>(lut4[(b >> 4) & 3]);
        sum += static_cast<int32_t>(act_u8[i * 4 + 3]) * static_cast<int32_t>(lut4[(b >> 6) & 3]);
    }
    return sum;
#endif
}

} /* namespace obuntu_llm */
