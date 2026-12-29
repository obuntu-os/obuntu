//! Pure-Rust DSP compute module compiled into a multi-file Cargo macOS Universal .app.

pub fn harmonic_bars(count: usize) -> (Vec<f64>, i64) {
    let mut out = Vec::with_capacity(count);
    let mut checksum = 0.0f64;
    for i in 0..count {
        let t = (i as f64) * std::f64::consts::TAU / (count as f64);
        let v = (0.52 + 0.30 * (t * 3.0).sin() + 0.16 * (t * 7.0).cos()).clamp(0.08, 0.96);
        checksum += v * (i as f64 + 1.0);
        out.push(v);
    }
    (out, checksum.round() as i64)
}
