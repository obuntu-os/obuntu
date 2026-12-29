// Clean-room C++17 shared library (`libobuntu_dsp.dylib`) compiled for Universal arm64 + x86_64.
#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <string>
#include <vector>

extern "C" {

__attribute__((visibility("default")))
int obuntu_dsp_compute_spectrum(double phase, double *out_bars, int count) {
    if (!out_bars || count <= 0) {
        return 0;
    }
    std::vector<double> bins;
    bins.reserve(static_cast<std::size_t>(count));
    double energy = 0.0;
    for (int i = 0; i < count; ++i) {
        double t = static_cast<double>(i) / static_cast<double>(count);
        double v = 0.50 + 0.30 * std::sin(phase + t * 9.42477796)
                        + 0.18 * std::cos(phase * 1.7 - t * 18.84955592);
        v = std::clamp(v, 0.06, 0.98);
        bins.push_back(v);
        energy += v * 100.0;
    }
    for (int i = 0; i < count; ++i) {
        out_bars[i] = bins[static_cast<std::size_t>(i)];
    }
    return static_cast<int>(std::round(energy));
}

__attribute__((visibility("default")))
const char *obuntu_dsp_engine_banner(void) {
    static std::string banner = []() {
        std::string s("C++17 libobuntu_dsp.dylib [");
#if defined(__arm64__) || defined(__aarch64__)
        s.append("arm64 NEON");
#else
        s.append("x86_64 AVX2");
#endif
        s.append("]");
        return s;
    }();
    return banner.c_str();
}

}
