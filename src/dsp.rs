//! FFT, windows, STFT, interpolation and WSOLA time stretching.

use crate::progress::{parallel_map, Monitor};
use std::f32::consts::PI;

/// Iterative radix-2 FFT with precomputed twiddles. `n` must be a power of two.
pub struct Fft {
    n: usize,
    cos: Vec<f32>,
    sin: Vec<f32>,
    rev: Vec<u32>,
}

impl Fft {
    pub fn new(n: usize) -> Self {
        assert!(n.is_power_of_two() && n >= 2, "FFT size must be a power of two");
        let bits = n.trailing_zeros();
        let rev = (0..n as u32).map(|i| i.reverse_bits() >> (32 - bits)).collect();
        let (mut cos, mut sin) = (Vec::with_capacity(n / 2), Vec::with_capacity(n / 2));
        for k in 0..n / 2 {
            let a = -2.0 * std::f64::consts::PI * k as f64 / n as f64;
            cos.push(a.cos() as f32);
            sin.push(a.sin() as f32);
        }
        Fft { n, cos, sin, rev }
    }

    pub fn forward(&self, re: &mut [f32], im: &mut [f32]) {
        assert!(re.len() == self.n && im.len() == self.n);
        for (i, &j) in self.rev.iter().enumerate() {
            let j = j as usize;
            if j > i {
                re.swap(i, j);
                im.swap(i, j);
            }
        }
        let mut len = 2;
        while len <= self.n {
            let step = self.n / len;
            for start in (0..self.n).step_by(len) {
                for k in 0..len / 2 {
                    let (wr, wi) = (self.cos[k * step], self.sin[k * step]);
                    let (a, b) = (start + k, start + k + len / 2);
                    let tr = re[b] * wr - im[b] * wi;
                    let ti = re[b] * wi + im[b] * wr;
                    re[b] = re[a] - tr;
                    im[b] = im[a] - ti;
                    re[a] += tr;
                    im[a] += ti;
                }
            }
            len <<= 1;
        }
    }

    pub fn inverse(&self, re: &mut [f32], im: &mut [f32]) {
        for v in im.iter_mut() {
            *v = -*v;
        }
        self.forward(re, im);
        let scale = 1.0 / self.n as f32;
        for v in re.iter_mut() {
            *v *= scale;
        }
        for v in im.iter_mut() {
            *v *= -scale;
        }
    }
}

pub fn hann(n: usize) -> Vec<f32> {
    (0..n).map(|i| 0.5 - 0.5 * (2.0 * PI * i as f32 / n as f32).cos()).collect()
}

/// Windowed frame centred on `center`; samples outside the signal read as zero.
pub fn frame_at(x: &[f32], center: usize, window: &[f32], out: &mut [f32]) {
    let half = window.len() as isize / 2;
    for (i, (o, w)) in out.iter_mut().zip(window).enumerate() {
        let j = center as isize - half + i as isize;
        *o = if j >= 0 && (j as usize) < x.len() { x[j as usize] * w } else { 0.0 };
    }
}

/// Magnitude spectrum (bins 0..=n/2) of the frame centred on `center`.
pub fn magnitude(fft: &Fft, x: &[f32], center: usize, window: &[f32]) -> Vec<f32> {
    let n = window.len();
    let mut re = vec![0.0; n];
    let mut im = vec![0.0; n];
    frame_at(x, center, window, &mut re);
    fft.forward(&mut re, &mut im);
    (0..=n / 2).map(|k| (re[k] * re[k] + im[k] * im[k]).sqrt()).collect()
}

/// STFT filtering: `gain(frame_center, bin)` scales every bin, and the result
/// is weighted-overlap-added back. A gain of 1 everywhere reconstructs `x`.
pub fn stft_filter(x: &[f32], n: usize, hop: usize, mut gain: impl FnMut(usize, usize) -> f32) -> Vec<f32> {
    let fft = Fft::new(n);
    let window = hann(n);
    let mut out = vec![0.0f32; x.len()];
    let mut norm = vec![0.0f32; x.len()];
    let mut re = vec![0.0; n];
    let mut im = vec![0.0; n];
    let half = n / 2;
    let mut center = 0usize;
    while center < x.len() + half {
        frame_at(x, center, &window, &mut re);
        im.iter_mut().for_each(|v| *v = 0.0);
        fft.forward(&mut re, &mut im);
        for k in 0..=half {
            let g = gain(center, k);
            re[k] *= g;
            im[k] *= g;
            if k > 0 && k < half {
                re[n - k] *= g;
                im[n - k] *= g;
            }
        }
        fft.inverse(&mut re, &mut im);
        for i in 0..n {
            let j = center as isize - half as isize + i as isize;
            if j >= 0 && (j as usize) < x.len() {
                out[j as usize] += re[i] * window[i];
                norm[j as usize] += window[i] * window[i];
            }
        }
        center += hop;
    }
    for (o, w) in out.iter_mut().zip(&norm) {
        if *w > 1e-6 {
            *o /= w;
        }
    }
    out
}

/// Linear interpolation with silence outside the buffer.
#[inline]
pub fn sample_at(x: &[f32], pos: f64) -> f32 {
    if pos < 0.0 {
        return 0.0;
    }
    let i = pos as usize;
    let f = (pos - i as f64) as f32;
    let a = x.get(i).copied().unwrap_or(0.0);
    let b = x.get(i + 1).copied().unwrap_or(a);
    a + (b - a) * f
}

/// WSOLA time stretch of `x` to exactly `out_len` samples, preserving pitch.
pub fn wsola(x: &[f32], out_len: usize, rate: u32) -> Vec<f32> {
    if x.len() == out_len {
        return x.to_vec();
    }
    let ratio = x.len() as f64 / out_len.max(1) as f64;
    wsola_map(x, out_len, rate, |pos| (pos as f64 * ratio) as usize)
}

/// WSOLA following any rising map from output to input position (v1.3.0).
pub fn wsola_map(x: &[f32], out_len: usize, rate: u32, source: impl Fn(usize) -> usize) -> Vec<f32> {
    if x.is_empty() || out_len == 0 {
        return vec![0.0; out_len];
    }
    let n = ((rate as usize / 40).max(64) & !1).min((x.len() & !1).max(2));
    let hop = (n / 2).max(1);
    let search = n / 4;
    let window = hann(n);
    let mut out = vec![0.0f32; out_len + n];
    let mut norm = vec![0.0f32; out_len + n];
    let max_start = x.len().saturating_sub(n);
    let mut expected = 0usize;
    let mut pos = 0usize;
    while pos < out_len {
        let ideal = source(pos).min(max_start);
        let mut best = ideal;
        if pos > 0 && search > 0 {
            // Pick the offset that best continues the previous grain.
            let mut best_score = f32::MIN;
            let lo = ideal.saturating_sub(search);
            let hi = (ideal + search).min(max_start);
            let template = &x[expected.min(max_start)..];
            let cmp = hop.min(template.len());
            for s in (lo..=hi).step_by(2) {
                let seg = &x[s..(s + cmp).min(x.len())];
                let mut dot = 0.0;
                let mut energy = 1e-9;
                for (a, b) in seg.iter().zip(template).step_by(2) {
                    dot += a * b;
                    energy += a * a;
                }
                let score = dot / energy.sqrt();
                if score > best_score {
                    best_score = score;
                    best = s;
                }
            }
        }
        for i in 0..n {
            // The first half-window is left flat so the attack is not faded.
            let w = if pos == 0 && i < hop { 1.0 } else { window[i] };
            out[pos + i] += x.get(best + i).copied().unwrap_or(0.0) * w;
            norm[pos + i] += w;
        }
        expected = best + hop;
        pos += hop;
    }
    out.truncate(out_len);
    for (o, w) in out.iter_mut().zip(&norm) {
        if *w > 1e-3 {
            *o /= w;
        }
    }
    out
}

/// Median of a slice (0.0 when empty).
pub fn median(values: &[f32]) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    let mut v = values.to_vec();
    let mid = v.len() / 2;
    *v.select_nth_unstable_by(mid, f32::total_cmp).1
}

/// Band-limited (windowed sinc) sample-rate conversion.
pub fn resample(x: &[f32], from: u32, to: u32) -> Vec<f32> {
    resample_with(x, from, to, &Monitor::default()).unwrap_or_default()
}

/// `resample` on every core; `None` when cancelled (v1.1.0).
pub fn resample_with(x: &[f32], from: u32, to: u32, monitor: &Monitor) -> Option<Vec<f32>> {
    if from == to || x.is_empty() || from == 0 || to == 0 {
        return Some(x.to_vec());
    }
    const TAPS: i64 = 16;
    let step = f64::from(from) / f64::from(to);
    let cutoff = (1.0 / step).min(1.0);
    let len = ((x.len() as f64) / step).round() as usize;
    monitor.stage("Converting sample rate", len);
    parallel_map(len, 8192, monitor, |i| {
        let t = i as f64 * step;
        let c = t.floor() as i64;
        let (mut acc, mut norm) = (0.0f64, 0.0f64);
        for j in c - TAPS + 1..=c + TAPS {
            let d = t - j as f64;
            let a = std::f64::consts::PI * d * cutoff;
            let sinc = if a.abs() < 1e-9 { 1.0 } else { a.sin() / a };
            let w = sinc * (0.5 + 0.5 * (std::f64::consts::PI * d / TAPS as f64).cos());
            let v = if j >= 0 && (j as usize) < x.len() { x[j as usize] } else { 0.0 };
            acc += w * f64::from(v);
            norm += w;
        }
        (acc / norm.max(1e-9)) as f32
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fft_round_trip() {
        let fft = Fft::new(1024);
        let src: Vec<f32> = (0..1024).map(|i| ((i * 37 % 101) as f32 / 50.0) - 1.0).collect();
        let mut re = src.clone();
        let mut im = vec![0.0; 1024];
        fft.forward(&mut re, &mut im);
        fft.inverse(&mut re, &mut im);
        assert!(re.iter().zip(&src).all(|(a, b)| (a - b).abs() < 1e-4));
    }

    #[test]
    fn stft_unity_gain_reconstructs() {
        let x: Vec<f32> = (0..9000).map(|i| (i as f32 * 0.05).sin()).collect();
        let y = stft_filter(&x, 1024, 256, |_, _| 1.0);
        assert!(x.iter().zip(&y).all(|(a, b)| (a - b).abs() < 1e-3));
    }

    #[test]
    fn wsola_length_and_tiny_inputs() {
        for len in [1usize, 2, 3, 63, 5000] {
            assert_eq!(wsola(&vec![0.5; len], 1234, 44_100).len(), 1234);
        }
        assert!(wsola(&[], 10, 44_100).iter().all(|v| *v == 0.0));
    }
}
