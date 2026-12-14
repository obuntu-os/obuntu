/*
 * avx_vnni_iq1_gemv.hpp — Reference Planar 2-Bit LUT GEMV Microkernel (AVX-VNNI / AVX-512 VNNI / AVX2)
 *
 * Note: This is a repacked planar 2-bit LUT kernel (4 codes per weight byte), NOT a raw
 * GGML IQ1_S/IQ1_M grid-codebook decoder (for raw IQ1/IQ2/IQ*_K GGUFs on AVX2, prefer
 * ik_llama.cpp's native row-interleaved _R4 kernels).
 *
 * Layout contract:
 *   - `n_bytes` MUST be a multiple of 32 (128 weights per planar 32-byte tile).
 *   - Within each 32-byte weight tile `w[0..31]`:
 *       bits [1:0] pair with act[0..31]
 *       bits [3:2] pair with act[32..63]
 *       bits [5:4] pair with act[64..95]
 *       bits [7:6] pair with act[96..127]
 *   - `lut4[0..3]` entries must satisfy |lut4[k]| <= 63 so the non-VNNI AVX2 `maddubs`
 *     int16 intermediate path never saturates (even with uint8 activations up to 255).
 *   - Supports BOTH AVX-VNNI (`__AVXVNNI__`, e.g. Intel Raptor Lake) AND AVX-512 VNNI+VL
 *     (`__AVX512VNNI__ && __AVX512VL__`, e.g. Ice Lake / Zen 4 / Zen 5).
 */
#pragma once

#include <cassert>
#include <cstddef>
#include <cstdint>

#if defined(__x86_64__) || defined(_M_X64)
#include <immintrin.h>
#endif

namespace obuntu_llm {

inline int32_t dot_2bit_lut_u8_block(
    const uint8_t *packed_w2,
    const uint8_t *act_u8,
    size_t n_bytes,
    const int8_t lut4[4]
) {
    assert((n_bytes % 32) == 0 && "dot_2bit_lut_u8_block requires n_bytes to be a multiple of 32");
#if defined(__AVX2__)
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
    __m256i acc0 = _mm256_setzero_si256();
    __m256i acc1 = _mm256_setzero_si256();
#if !(defined(__AVXVNNI__) || (defined(__AVX512VNNI__) && defined(__AVX512VL__)))
    const __m256i ones = _mm256_set1_epi16(1);
#endif

    for (size_t i = 0; i < n_bytes; i += 32) {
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

#if defined(__AVXVNNI__) || (defined(__AVX512VNNI__) && defined(__AVX512VL__))
        acc0 = _mm256_dpbusd_epi32(acc0, a0, w0);
        acc1 = _mm256_dpbusd_epi32(acc1, a1, w1);
        acc0 = _mm256_dpbusd_epi32(acc0, a2, w2);
        acc1 = _mm256_dpbusd_epi32(acc1, a3, w3);
#else
        acc0 = _mm256_add_epi32(acc0, _mm256_madd_epi16(_mm256_maddubs_epi16(a0, w0), ones));
        acc1 = _mm256_add_epi32(acc1, _mm256_madd_epi16(_mm256_maddubs_epi16(a1, w1), ones));
        acc0 = _mm256_add_epi32(acc0, _mm256_madd_epi16(_mm256_maddubs_epi16(a2, w2), ones));
        acc1 = _mm256_add_epi32(acc1, _mm256_madd_epi16(_mm256_maddubs_epi16(a3, w3), ones));
#endif
    }

    __m256i acc = _mm256_add_epi32(acc0, acc1);
    int32_t tmp[8];
    _mm256_storeu_si256(reinterpret_cast<__m256i *>(tmp), acc);
    return tmp[0] + tmp[1] + tmp[2] + tmp[3] + tmp[4] + tmp[5] + tmp[6] + tmp[7];
#else
    int32_t sum = 0;
    for (size_t i = 0; i < n_bytes; i += 32) {
        const uint8_t *a_ptr = act_u8 + i * 4;
        for (size_t j = 0; j < 32; ++j) {
            uint8_t b = packed_w2[i + j];
            sum += static_cast<int32_t>(a_ptr[0 + j]) * static_cast<int32_t>(lut4[(b >> 0) & 3]);
            sum += static_cast<int32_t>(a_ptr[32 + j]) * static_cast<int32_t>(lut4[(b >> 2) & 3]);
            sum += static_cast<int32_t>(a_ptr[64 + j]) * static_cast<int32_t>(lut4[(b >> 4) & 3]);
            sum += static_cast<int32_t>(a_ptr[96 + j]) * static_cast<int32_t>(lut4[(b >> 6) & 3]);
        }
    }
    return sum;
#endif
}

} /* namespace obuntu_llm */
