//! Linear-PCM conversion: sample layouts (float/int, interleaved/planar, endianness), channel maps
//! and a windowed-sinc sample-rate converter.  Everything goes through interleaved f32.

use super::types::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pcm {
    pub rate: f64,
    pub channels: u32,
    pub float: bool,
    pub signed: bool,
    pub big_endian: bool,
    pub interleaved: bool,
    /// Significant bits per sample.
    pub bits: u32,
    /// Container bytes per sample.
    pub bytes: u32,
    pub aligned_high: bool,
    /// Fractional bits for "n.m" fixed point (AudioUnit canonical 8.24).
    pub frac: u32,
}

impl Pcm {
    pub fn from_asbd(a: &Asbd) -> Option<Pcm> {
        if a.format_id != F_LPCM || a.channels == 0 {
            return None;
        }
        let interleaved = a.flags & FF_NON_INTERLEAVED == 0;
        let bytes = if interleaved { a.bytes_per_frame / a.channels } else { a.bytes_per_frame };
        let bits = a.bits;
        if bytes == 0 || bits == 0 {
            return None;
        }
        let float = a.flags & FF_FLOAT != 0;
        if float && bits != 32 && bits != 64 {
            return None;
        }
        if !float && !matches!(bytes, 1..=4) {
            return None;
        }
        let frac = (a.flags >> 7) & 0x3f;
        Some(Pcm {
            rate: a.rate,
            channels: a.channels,
            float,
            signed: a.flags & FF_SIGNED_INT != 0,
            big_endian: a.flags & FF_BIG_ENDIAN != 0,
            interleaved,
            bits,
            bytes,
            aligned_high: a.flags & FF_ALIGNED_HIGH != 0,
            frac,
        })
    }
    pub fn frame_bytes(&self) -> usize {
        if self.interleaved { (self.bytes * self.channels) as usize } else { self.bytes as usize }
    }
}

fn rd_sample(p: *const u8, f: &Pcm) -> f32 {
    unsafe {
        if f.float {
            if f.bits == 64 {
                let mut b = [0u8; 8];
                std::ptr::copy_nonoverlapping(p, b.as_mut_ptr(), 8);
                let v = if f.big_endian { f64::from_be_bytes(b) } else { f64::from_le_bytes(b) };
                return v as f32;
            }
            let mut b = [0u8; 4];
            std::ptr::copy_nonoverlapping(p, b.as_mut_ptr(), 4);
            return if f.big_endian { f32::from_be_bytes(b) } else { f32::from_le_bytes(b) };
        }
        let n = f.bytes as usize;
        let mut raw: u32 = 0;
        for i in 0..n {
            let byte = *p.add(if f.big_endian { i } else { n - 1 - i }) as u32;
            raw = (raw << 8) | byte;
        }
        // raw holds the container as an unsigned big-number of n bytes.
        let container_bits = (n * 8) as u32;
        let mut v: i64 = raw as i64;
        if f.bits < container_bits && !f.aligned_high {
            // low-aligned: value in the low `bits`
            v &= (1i64 << f.bits) - 1;
        } else if f.bits < container_bits {
            v >>= container_bits - f.bits;
        }
        let bits = if f.frac > 0 { f.bits.max(f.frac + 1) } else { f.bits };
        if f.signed {
            let sign = 1i64 << (bits - 1);
            if v & sign != 0 {
                v -= 1i64 << bits;
            }
            v as f32 / (1i64 << (bits - 1)) as f32
        } else {
            (v as f32 - (1i64 << (bits - 1)) as f32) / (1i64 << (bits - 1)) as f32
        }
    }
}

fn wr_sample(p: *mut u8, f: &Pcm, v: f32) {
    unsafe {
        if f.float {
            if f.bits == 64 {
                let b = if f.big_endian { (v as f64).to_be_bytes() } else { (v as f64).to_le_bytes() };
                std::ptr::copy_nonoverlapping(b.as_ptr(), p, 8);
            } else {
                let b = if f.big_endian { v.to_be_bytes() } else { v.to_le_bytes() };
                std::ptr::copy_nonoverlapping(b.as_ptr(), p, 4);
            }
            return;
        }
        let bits = if f.frac > 0 { f.bits.max(f.frac + 1) } else { f.bits };
        let scale = (1i64 << (bits - 1)) as f64;
        let mut q = (v.clamp(-1.0, 1.0) as f64 * scale).round() as i64;
        let max = (1i64 << (bits - 1)) - 1;
        if q > max {
            q = max;
        }
        if !f.signed {
            q += 1i64 << (bits - 1);
        }
        let n = f.bytes as usize;
        let container_bits = (n * 8) as u32;
        let mut raw = (q as u64) & ((1u64 << bits) - 1);
        if f.bits < container_bits && f.aligned_high {
            raw <<= container_bits - f.bits;
        } else if f.bits < container_bits && f.signed {
            // low-aligned signed: sign-extend into the container
            let sign = 1u64 << (bits - 1);
            if raw & sign != 0 {
                raw |= !((1u64 << bits) - 1);
            }
            raw &= (1u64 << container_bits) - 1;
        }
        for i in 0..n {
            let shift = 8 * (n - 1 - i);
            let byte = ((raw >> shift) & 0xff) as u8;
            *p.add(if f.big_endian { i } else { n - 1 - i }) = byte;
        }
    }
}

/// Read `frames` frames from buffers laid out as `f` into interleaved f32.
///
/// # Safety
/// `bufs` must describe readable memory for that many frames.
pub unsafe fn to_f32(bufs: &[AudioBuffer], f: &Pcm, frames: usize, out: &mut Vec<f32>) {
    let ch = f.channels as usize;
    let base = out.len();
    out.resize(base + frames * ch, 0.0);
    let dst = &mut out[base..];
    if f.interleaved {
        let Some(b) = bufs.first() else { return };
        if b.data.is_null() {
            return;
        }
        let fb = f.frame_bytes();
        let avail = (b.size as usize / fb.max(1)).min(frames);
        if f.float && f.bits == 32 && !f.big_endian {
            std::ptr::copy_nonoverlapping(b.data as *const f32, dst.as_mut_ptr(), avail * ch);
            return;
        }
        for i in 0..avail {
            for c in 0..ch {
                dst[i * ch + c] = rd_sample(b.data.add(i * fb + c * f.bytes as usize), f);
            }
        }
    } else {
        for c in 0..ch {
            let Some(b) = bufs.get(c) else { break };
            if b.data.is_null() {
                continue;
            }
            let avail = (b.size as usize / f.bytes as usize).min(frames);
            for i in 0..avail {
                dst[i * ch + c] = rd_sample(b.data.add(i * f.bytes as usize), f);
            }
        }
    }
}

/// Write interleaved f32 into buffers laid out as `f`; sets each buffer's byte size.
///
/// # Safety
/// `bufs` must describe writable memory for that many frames.
pub unsafe fn from_f32(src: &[f32], f: &Pcm, frames: usize, bufs: &mut [AudioBuffer]) {
    let ch = f.channels as usize;
    if f.interleaved {
        let Some(b) = bufs.first_mut() else { return };
        if b.data.is_null() {
            return;
        }
        let fb = f.frame_bytes();
        let fit = (b.size as usize / fb.max(1)).min(frames);
        if f.float && f.bits == 32 && !f.big_endian {
            std::ptr::copy_nonoverlapping(src.as_ptr(), b.data as *mut f32, fit * ch);
        } else {
            for i in 0..fit {
                for c in 0..ch {
                    wr_sample(b.data.add(i * fb + c * f.bytes as usize), f, src.get(i * ch + c).copied().unwrap_or(0.0));
                }
            }
        }
        b.size = (fit * fb) as u32;
        b.channels = ch as u32;
    } else {
        for c in 0..ch {
            let Some(b) = bufs.get_mut(c) else { break };
            if b.data.is_null() {
                continue;
            }
            let fit = (b.size as usize / f.bytes as usize).min(frames);
            for i in 0..fit {
                wr_sample(b.data.add(i * f.bytes as usize), f, src.get(i * ch + c).copied().unwrap_or(0.0));
            }
            b.size = (fit * f.bytes as usize) as u32;
            b.channels = 1;
        }
    }
}

/// Remap interleaved channels.
pub fn remap(src: &[f32], in_ch: usize, out_ch: usize, map: Option<&[i32]>) -> Vec<f32> {
    if in_ch == out_ch && map.is_none() {
        return src.to_vec();
    }
    let frames = src.len() / in_ch.max(1);
    let mut out = vec![0f32; frames * out_ch];
    for i in 0..frames {
        let s = &src[i * in_ch..(i + 1) * in_ch];
        let d = &mut out[i * out_ch..(i + 1) * out_ch];
        if let Some(m) = map {
            for (c, dv) in d.iter_mut().enumerate() {
                let idx = m.get(c).copied().unwrap_or(-1);
                if idx >= 0 && (idx as usize) < in_ch {
                    *dv = s[idx as usize];
                }
            }
        } else if in_ch == 1 {
            for dv in d.iter_mut() {
                *dv = s[0];
            }
        } else if out_ch == 1 {
            d[0] = s.iter().sum::<f32>() / in_ch as f32;
        } else if in_ch == 2 && out_ch > 2 {
            d[0] = s[0];
            d[1] = s[1];
        } else if in_ch > 2 && out_ch == 2 {
            // 5.1 style downmix: L R C LFE Ls Rs
            let c = if in_ch >= 3 { s[2] * 0.7071 } else { 0.0 };
            let (ls, rs) = if in_ch >= 6 { (s[4] * 0.7071, s[5] * 0.7071) } else { (0.0, 0.0) };
            d[0] = (s[0] + c + ls).clamp(-1.0, 1.0);
            d[1] = (s[1] + c + rs).clamp(-1.0, 1.0);
        } else {
            for c in 0..in_ch.min(out_ch) {
                d[c] = s[c];
            }
        }
    }
    out
}

// ------------------------------------------------------------------ sample-rate conversion

const PHASES: usize = 256;

fn bessel_i0(x: f64) -> f64 {
    let mut sum = 1.0;
    let mut term = 1.0;
    let q = x * x / 4.0;
    for k in 1..40 {
        term *= q / (k * k) as f64;
        sum += term;
        if term < 1e-12 * sum {
            break;
        }
    }
    sum
}

/// Streaming windowed-sinc resampler (Kaiser window), any ratio, any channel count.
pub struct Resampler {
    ratio: f64,
    channels: usize,
    taps: usize,
    table: Vec<f32>,
    hist: Vec<f32>,
    /// Position of the next output sample in input samples, relative to `hist[0]`.
    pos: f64,
    step: f64,
    primed: bool,
}

impl Resampler {
    /// `quality`: 0 min, 1 low, 2 medium, 3 high, 4 max (kAudioConverterQuality_*).
    pub fn new(in_rate: f64, out_rate: f64, channels: usize, quality: u32) -> Resampler {
        let ratio = out_rate / in_rate;
        let half = match quality {
            0 => 4,
            1 => 8,
            2 => 12,
            3 => 20,
            _ => 32,
        };
        let taps = half * 2;
        let cutoff = ratio.min(1.0) * 0.97;
        let beta = 8.6;
        let i0b = bessel_i0(beta);
        let mut table = vec![0f32; (PHASES + 1) * taps];
        for ph in 0..=PHASES {
            let frac = ph as f64 / PHASES as f64;
            let mut sum = 0.0;
            let mut row = vec![0f64; taps];
            for (t, r) in row.iter_mut().enumerate() {
                let x = (t as f64 - (half as f64 - 1.0)) - frac;
                let sinc = if x.abs() < 1e-9 { 1.0 } else { (std::f64::consts::PI * cutoff * x).sin() / (std::f64::consts::PI * x) };
                let wpos = x / half as f64;
                let w = if wpos.abs() >= 1.0 { 0.0 } else { bessel_i0(beta * (1.0 - wpos * wpos).sqrt()) / i0b };
                *r = sinc * w;
                sum += *r;
            }
            for (t, r) in row.iter().enumerate() {
                table[ph * taps + t] = (r / sum) as f32;
            }
        }
        Resampler { ratio, channels, taps, table, hist: vec![0.0; (taps - 1) * channels], pos: (taps - 1) as f64, step: in_rate / out_rate, primed: false }
    }

    pub fn ratio(&self) -> f64 {
        self.ratio
    }

    /// Consume interleaved input; append interleaved output.
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        let ch = self.channels;
        if !self.primed {
            self.primed = true;
        }
        self.hist.extend_from_slice(input);
        let avail = self.hist.len() / ch;
        let half = self.taps / 2;
        // output n needs samples [floor(pos)-(half-1) .. floor(pos)+half] relative to a hist that
        // keeps (taps-1) lead samples, so the first usable position is `half - 1`.
        loop {
            let ip = self.pos.floor() as usize;
            if ip + half >= avail {
                break;
            }
            let frac = self.pos - ip as f64;
            let ph = frac * PHASES as f64;
            let p0 = ph.floor() as usize;
            let pf = (ph - p0 as f64) as f32;
            let r0 = &self.table[p0 * self.taps..(p0 + 1) * self.taps];
            let r1 = &self.table[(p0 + 1).min(PHASES) * self.taps..((p0 + 1).min(PHASES) + 1) * self.taps];
            let start = ip + 1 - half;
            for c in 0..ch {
                let mut acc = 0f32;
                for t in 0..self.taps {
                    let k = r0[t] + (r1[t] - r0[t]) * pf;
                    acc += k * self.hist[(start + t) * ch + c];
                }
                out.push(acc);
            }
            self.pos += self.step;
        }
        // drop consumed history, keep taps-1 samples before pos
        let keep_from = (self.pos.floor() as usize).saturating_sub(half - 1);
        if keep_from > 0 {
            self.hist.drain(..keep_from * ch);
            self.pos -= keep_from as f64;
        }
    }

    pub fn reset(&mut self) {
        self.hist = vec![0.0; (self.taps - 1) * self.channels];
        self.pos = (self.taps - 1) as f64;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(rate: f64, hz: f64, n: usize) -> Vec<f32> {
        (0..n).map(|i| (2.0 * std::f64::consts::PI * hz * i as f64 / rate).sin() as f32 * 0.5).collect()
    }

    /// Frequency estimate by counting rising zero crossings.
    fn freq(s: &[f32], rate: f64) -> f64 {
        let mut crossings = Vec::new();
        for i in 1..s.len() {
            if s[i - 1] < 0.0 && s[i] >= 0.0 {
                let f = -s[i - 1] / (s[i] - s[i - 1]);
                crossings.push(i as f64 - 1.0 + f as f64);
            }
        }
        if crossings.len() < 3 {
            return 0.0;
        }
        (crossings.len() - 1) as f64 / (crossings[crossings.len() - 1] - crossings[0]) * rate
    }

    #[test]
    fn src_44100_to_48000_keeps_frequency_and_level() {
        let input = sine(44100.0, 1000.0, 44100);
        let mut r = Resampler::new(44100.0, 48000.0, 1, 3);
        let mut out = Vec::new();
        for chunk in input.chunks(1000) {
            r.process(chunk, &mut out);
        }
        assert!((out.len() as f64 - 48000.0).abs() < 64.0, "length {}", out.len());
        let mid = &out[2000..out.len() - 2000];
        let f = freq(mid, 48000.0);
        assert!((f - 1000.0).abs() < 1.5, "frequency {f}");
        let peak = mid.iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!((peak - 0.5).abs() < 0.02, "peak {peak}");
    }

    #[test]
    fn src_down_48000_to_16000() {
        let input = sine(48000.0, 440.0, 48000);
        let mut r = Resampler::new(48000.0, 16000.0, 1, 2);
        let mut out = Vec::new();
        r.process(&input, &mut out);
        assert!((out.len() as f64 - 16000.0).abs() < 64.0);
        let f = freq(&out[500..out.len() - 500], 16000.0);
        assert!((f - 440.0).abs() < 1.0, "frequency {f}");
    }

    #[test]
    fn layouts_round_trip() {
        let src: Vec<f32> = (0..16).map(|i| (i as f32 / 8.0) - 1.0).collect();
        for a in [Asbd::pcm_s16(48000.0, 2, true), Asbd::pcm_s16(48000.0, 2, false), Asbd::pcm_f32(48000.0, 2, false), Asbd::pcm_f32(48000.0, 2, true)] {
            let f = Pcm::from_asbd(&a).unwrap();
            let frames = 8;
            let mut abl = OwnedAbl::new(a.n_buffers(), if f.interleaved { 2 } else { 1 }, frames * f.frame_bytes());
            let bufs = unsafe { AudioBufferList::buffers(abl.as_ptr()) };
            unsafe { from_f32(&src, &f, frames, bufs) };
            let mut back = Vec::new();
            unsafe { to_f32(bufs, &f, frames, &mut back) };
            for (a, b) in src.iter().zip(back.iter()) {
                assert!((a - b).abs() < 1.0 / 16384.0, "{a} vs {b}");
            }
        }
    }

    #[test]
    fn channel_maps() {
        assert_eq!(remap(&[0.5, 0.25], 1, 2, None), vec![0.5, 0.5, 0.25, 0.25]);
        assert_eq!(remap(&[1.0, 0.0], 2, 1, None), vec![0.5]);
        assert_eq!(remap(&[1.0, 2.0], 2, 2, Some(&[1, 0])), vec![2.0, 1.0]);
    }
}
