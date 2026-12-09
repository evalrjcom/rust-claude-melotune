//! Audio analysis: YIN pitch tracking, note segmentation, onset detection,
//! multi-pitch (polyphonic) separation, tempo and chord recognition.

use crate::dsp::{self, Fft};
use crate::model::{Algorithm, Note, Project};
use crate::music::{self, Chord};
use crate::progress::{parallel_map, Monitor};
use crate::wav::Audio;

/// One separated polyphonic voice: its own audio and pitch track.
#[derive(Debug)]
pub struct Voice {
    /// Sample position of `audio[0]` in the source.
    pub offset: usize,
    pub audio: Vec<f32>,
    pub f0: Vec<f32>,
}

#[derive(Debug, Default)]
pub struct Analysis {
    pub hop: usize,
    /// Reference pitch used; polyphonic voice order depends on it.
    pub a4: f32,
    /// Hz per hop; 0 marks unvoiced frames.
    pub f0: Vec<f32>,
    pub rms: Vec<f32>,
    pub sibilant: Vec<bool>,
    /// Polyphonic only.
    pub voices: Vec<Voice>,
    /// Polyphonic only: source minus all voices.
    pub residual: Vec<f32>,
}

const FMIN: f32 = 55.0;
const FMAX: f32 = 1760.0;

/// YIN with an FFT-accelerated difference function.
struct Yin {
    fft: Fft,
    w: usize,
    tau_min: usize,
    tau_max: usize,
    rate: f32,
}

impl Yin {
    fn new(rate: u32) -> Yin {
        let w = (rate as usize / 25).next_power_of_two();
        Yin {
            fft: Fft::new(w * 2),
            w,
            tau_min: (rate as f32 / FMAX) as usize,
            tau_max: ((rate as f32 / FMIN) as usize).min(w - 2),
            rate: rate as f32,
        }
    }

    /// Returns (f0 in Hz or 0, aperiodicity 0..1).
    fn detect(&self, x: &[f32], center: usize) -> (f32, f32) {
        let (w, n) = (self.w, self.w * 2);
        let span = w + self.tau_max;
        let start = center as isize - span as isize / 2;
        let get = |i: usize| {
            let j = start + i as isize;
            if j >= 0 && (j as usize) < x.len() {
                x[j as usize]
            } else {
                0.0
            }
        };
        let buf: Vec<f32> = (0..span).map(get).collect();
        let (mut ar, mut ai) = (vec![0.0; n], vec![0.0; n]);
        let (mut br, mut bi) = (vec![0.0; n], vec![0.0; n]);
        ar[..w].copy_from_slice(&buf[..w]);
        br[..span].copy_from_slice(&buf);
        self.fft.forward(&mut ar, &mut ai);
        self.fft.forward(&mut br, &mut bi);
        for k in 0..n {
            // conj(A) * B gives the cross-correlation.
            let re = ar[k] * br[k] + ai[k] * bi[k];
            let im = ar[k] * bi[k] - ai[k] * br[k];
            ar[k] = re;
            ai[k] = im;
        }
        self.fft.inverse(&mut ar, &mut ai);
        let e0: f32 = buf[..w].iter().map(|v| v * v).sum();
        if e0 < 1e-8 {
            return (0.0, 1.0);
        }
        let mut et = e0;
        let mut cmnd = vec![1.0f32; self.tau_max + 1];
        let mut sum = 0.0;
        for tau in 1..=self.tau_max {
            et += buf[tau + w - 1] * buf[tau + w - 1] - buf[tau - 1] * buf[tau - 1];
            let d = (e0 + et - 2.0 * ar[tau]).max(0.0);
            sum += d;
            cmnd[tau] = if sum > 0.0 { d * tau as f32 / sum } else { 1.0 };
        }
        let mut best = 0;
        let mut tau = self.tau_min.max(2);
        while tau < self.tau_max {
            if cmnd[tau] < 0.15 {
                while tau + 1 < self.tau_max && cmnd[tau + 1] < cmnd[tau] {
                    tau += 1;
                }
                best = tau;
                break;
            }
            tau += 1;
        }
        if best == 0 {
            best = (self.tau_min.max(2)..self.tau_max)
                .min_by(|a, b| cmnd[*a].total_cmp(&cmnd[*b]))
                .unwrap_or(self.tau_min.max(2));
        }
        let aper = cmnd[best];
        if aper > 0.35 {
            return (0.0, aper);
        }
        let (a, b, c) = (cmnd[best - 1], cmnd[best], cmnd[best + 1]);
        let denom = a - 2.0 * b + c;
        let shift = if denom.abs() > 1e-9 { (0.5 * (a - c) / denom).clamp(-1.0, 1.0) } else { 0.0 };
        (self.rate / (best as f32 + shift), aper)
    }
}

pub fn hop_size(rate: u32) -> usize {
    ((rate as usize * 256) / 44_100).max(64)
}

/// Pitch tracking of audio as it arrives, for showing a take (v1.4.0).
pub struct LivePitch {
    yin: Yin,
    hop: usize,
    /// Audio not yet fully analysed; `base` is the position of its first sample.
    buffer: Vec<f32>,
    base: usize,
    next: usize,
}

impl LivePitch {
    pub fn new(rate: u32) -> LivePitch {
        let rate = rate.max(8_000);
        LivePitch { yin: Yin::new(rate), hop: hop_size(rate), buffer: Vec::new(), base: 0, next: 0 }
    }

    /// Adds audio; returns Hz (0 = no pitch) for each new hop.
    pub fn push(&mut self, samples: &[f32]) -> Vec<f32> {
        self.buffer.extend_from_slice(samples);
        let reach = (self.yin.w + self.yin.tau_max) / 2 + 1;
        let mut out = Vec::new();
        while self.next * self.hop + reach <= self.base + self.buffer.len() {
            let center = self.next * self.hop - self.base;
            let near =
                &self.buffer[center.saturating_sub(self.hop)..(center + self.hop).min(self.buffer.len())];
            let loud = near.iter().map(|v| v * v).sum::<f32>() / near.len().max(1) as f32 > 2.5e-5;
            out.push(if loud { self.yin.detect(&self.buffer, center).0 } else { 0.0 });
            self.next += 1;
        }
        // Keep only what later frames can still look at.
        let keep = (self.next * self.hop).saturating_sub(reach.max(self.hop)).saturating_sub(self.base);
        self.buffer.drain(..keep.min(self.buffer.len()));
        self.base += keep;
        out
    }
}

/// A rough note seen while recording: (first hop, end hop, MIDI pitch).
pub type LiveNote = (usize, usize, f32);

/// Appends pitch frames to a running list of rough notes (v1.4.0).
pub fn grow_live_notes(notes: &mut Vec<LiveNote>, first: usize, f0: &[f32], a4: f32) {
    for (i, f) in f0.iter().enumerate().filter(|(_, f)| **f > 0.0) {
        let (at, pitch) = (first + i, music::hz_to_midi(*f, a4));
        match notes.last_mut() {
            Some(n) if at <= n.1 + 4 && (pitch - n.2).abs() < 0.8 => {
                n.2 += (pitch - n.2) / (at + 1 - n.0) as f32;
                n.1 = at + 1;
            }
            _ => notes.push((at, at + 1, pitch)),
        }
    }
}

/// Per-hop pitch, level and sibilance.
// v1.1.0: frames are independent, so they are analysed on every core.
fn frames(x: &[f32], rate: u32, monitor: &Monitor, block: usize) -> Option<(Vec<f32>, Vec<f32>, Vec<bool>)> {
    let hop = hop_size(rate);
    let yin = Yin::new(rate);
    let count = x.len().div_ceil(hop);
    let rms: Vec<f32> = (0..count)
        .map(|i| {
            let lo = (i * hop).saturating_sub(hop);
            let hi = (i * hop + hop * 2).min(x.len());
            let seg = &x[lo.min(hi)..hi];
            (seg.iter().map(|v| v * v).sum::<f32>() / seg.len().max(1) as f32).sqrt()
        })
        .collect();
    let gate = (rms.iter().copied().fold(0.0, f32::max) * 0.012).max(2e-4);
    let analysed = parallel_map(count, block, monitor, |i| {
        if rms[i] < gate {
            return (0.0, false);
        }
        let center = i * hop;
        let (hz, aper) = yin.detect(x, center);
        // Energy of the first difference relative to the signal: high for noise.
        let lo = center.saturating_sub(hop * 2).max(1);
        let hi = (center + hop * 2).min(x.len());
        let (mut hf, mut e) = (0.0f32, 1e-12f32);
        for j in lo.min(hi)..hi {
            hf += (x[j] - x[j - 1]).powi(2);
            e += x[j] * x[j];
        }
        let sibilant = hf / e > 0.7 && (hz == 0.0 || aper > 0.2);
        (if sibilant { 0.0 } else { hz }, sibilant)
    })?;
    let (mut f0, sib): (Vec<f32>, Vec<bool>) = analysed.into_iter().unzip();
    // Five-point median removes isolated octave errors.
    let raw = f0.clone();
    for i in 2..count.saturating_sub(2) {
        if raw[i] > 0.0 {
            let voiced: Vec<f32> = raw[i - 2..=i + 2].iter().copied().filter(|v| *v > 0.0).collect();
            f0[i] = dsp::median(&voiced);
        }
    }
    Some((f0, rms, sib))
}

/// "Musically weighted" pitch centre: level-weighted median, edges ignored.
fn pitch_center(f0: &[f32], rms: &[f32], a4: f32) -> Option<f32> {
    let edge = f0.len() / 10;
    let mut v: Vec<(f32, f32)> = f0[edge..f0.len() - edge]
        .iter()
        .zip(&rms[edge..rms.len() - edge])
        .filter(|(f, _)| **f > 0.0)
        .map(|(f, r)| (music::hz_to_midi(*f, a4), *r))
        .collect();
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    let total: f32 = v.iter().map(|p| p.1).sum();
    let mut acc = 0.0;
    for (pitch, w) in &v {
        acc += w;
        if acc >= total / 2.0 {
            return Some(*pitch);
        }
    }
    v.last().map(|p| p.0)
}

fn segment_melodic(a: &Analysis, len: usize, rate: u32, a4: f32) -> Vec<Note> {
    let hop = a.hop;
    let count = a.f0.len();
    let ms = |m: usize| (rate as usize * m / 1000 / hop).max(1);
    // Voiced regions, bridging dropouts shorter than 30 ms.
    let mut regions: Vec<(usize, usize)> = Vec::new();
    let mut i = 0;
    while i < count {
        if a.f0[i] <= 0.0 {
            i += 1;
            continue;
        }
        let s = i;
        while i < count && a.f0[i] > 0.0 {
            i += 1;
        }
        match regions.last_mut() {
            Some(last) if s - last.1 <= ms(30) && a.sibilant[last.1..s].iter().all(|v| !v) => last.1 = i,
            _ => regions.push((s, i)),
        }
    }
    let midi: Vec<f32> =
        a.f0.iter().map(|f| if *f > 0.0 { music::hz_to_midi(*f, a4) } else { 0.0 }).collect();
    let voiced_median = |lo: usize, hi: usize| {
        let v: Vec<f32> = midi[lo..hi].iter().copied().filter(|m| *m > 0.0).collect();
        dsp::median(&v)
    };
    // Split each region at sustained pitch steps and deep level dips.
    let mut spans: Vec<(usize, usize)> = Vec::new();
    for (s, e) in regions {
        if e - s < ms(50) {
            continue;
        }
        let window = ms(180);
        let min_len = ms(90);
        let step: Vec<f32> = (s..e)
            .map(|i| {
                if i < s + min_len || i + min_len > e {
                    return 0.0;
                }
                let l = voiced_median(i.saturating_sub(window).max(s), i);
                let r = voiced_median(i, (i + window).min(e));
                (l - r).abs()
            })
            .collect();
        let mut cuts = vec![s];
        for i in s..e {
            let last = *cuts.last().unwrap_or(&s);
            if i < last + min_len || i + min_len > e {
                continue;
            }
            let near = ms(60);
            let lo = i.saturating_sub(near).max(s);
            let hi = (i + near).min(e);
            let d = step[i - s];
            // Among equally strong candidates, cut where the pitch moves fastest.
            let slope = |j: usize| (midi[(j + 3).min(e - 1)] - midi[j.saturating_sub(3).max(s)]).abs();
            let pitch_step = d > 0.75
                && (lo..hi).all(|j| step[j - s] <= d + 0.05)
                && (lo..hi).all(|j| step[j - s] < d - 0.05 || slope(j) <= slope(i) + 1e-6);
            let peak_l = a.rms[lo..i].iter().copied().fold(0.0, f32::max);
            let peak_r = a.rms[i..hi].iter().copied().fold(0.0, f32::max);
            let dip = a.rms[i] < 0.35 * peak_l.min(peak_r) && a.rms[lo..hi].iter().all(|r| *r >= a.rms[i]);
            if pitch_step || dip {
                cuts.push(i);
            }
        }
        cuts.push(e);
        spans.extend(cuts.windows(2).map(|c| (c[0], c[1])));
    }
    // Attach neighbouring sibilants to the note they belong to.
    let mut prev_end = 0;
    let starts: Vec<usize> = spans.iter().map(|s| s.0).collect();
    for (k, span) in spans.iter_mut().enumerate() {
        let limit = ms(200);
        let mut s = span.0;
        while s > prev_end && span.0 - s < limit && a.sibilant[s - 1] {
            s -= 1;
        }
        let next = starts.get(k + 1).copied().unwrap_or(count);
        let mut e = span.1;
        while e < next && e - span.1 < limit && a.sibilant[e] {
            e += 1;
        }
        *span = (s, e);
        prev_end = e;
    }
    spans
        .into_iter()
        .filter_map(|(s, e)| {
            let pitch = pitch_center(&a.f0[s..e], &a.rms[s..e], a4)?;
            let level = (a.rms[s..e].iter().map(|r| r * r).sum::<f32>() / (e - s) as f32).sqrt();
            let (ss, se) = ((s * hop).min(len), (e * hop).min(len));
            (se > ss).then(|| Note::detected(0, ss, se, rate, pitch, level))
        })
        .collect()
}

/// Spectral-flux onset envelope with the given hop.
// v1.1.0: computed in blocks across cores; each block recomputes the one
// spectrum before it, so the result matches a single pass exactly.
fn onset_envelope(x: &[f32], hop: usize, monitor: &Monitor) -> Option<Vec<f32>> {
    const BLOCK: usize = 256;
    let fft = Fft::new(1024);
    let window = dsp::hann(1024);
    let count = x.len().div_ceil(hop);
    monitor.stage("Finding onsets", count.div_ceil(BLOCK));
    let blocks = parallel_map(count.div_ceil(BLOCK), 1, monitor, |b| {
        let from = b * BLOCK;
        let mut prev = match from.checked_sub(1) {
            Some(i) => dsp::magnitude(&fft, x, i * hop, &window),
            None => vec![0.0f32; 513],
        };
        (from..(from + BLOCK).min(count))
            .map(|i| {
                let mag = dsp::magnitude(&fft, x, i * hop, &window);
                let flux: f32 = mag
                    .iter()
                    .zip(&prev)
                    .map(|(m, p)| ((1.0 + 10.0 * m).ln() - (1.0 + 10.0 * p).ln()).max(0.0))
                    .sum();
                prev = mag;
                flux
            })
            .collect::<Vec<f32>>()
    })?;
    Some(blocks.concat())
}

fn segment_onsets(a: &Analysis, env: &[f32], len: usize, rate: u32, a4: f32, pitched: bool) -> Vec<Note> {
    let hop = a.hop;
    let peak = env.iter().copied().fold(0.0, f32::max);
    if peak <= 0.0 {
        return Vec::new();
    }
    let half = (rate as usize / 10 / hop).max(1);
    let min_gap = (rate as usize / 14 / hop).max(1);
    let mut onsets: Vec<usize> = Vec::new();
    for i in 0..env.len() {
        let lo = i.saturating_sub(half);
        let hi = (i + half).min(env.len());
        let local = dsp::median(&env[lo..hi]);
        let is_peak = env[i.saturating_sub(3)..(i + 4).min(env.len())].iter().all(|v| *v <= env[i]);
        if is_peak && env[i] > local * 1.5 + peak * 0.08 && onsets.last().is_none_or(|l| i - l >= min_gap) {
            onsets.push(i);
        }
    }
    let gate = a.rms.iter().copied().fold(0.0, f32::max) * 0.015;
    let count = a.rms.len();
    let mut notes = Vec::new();
    for (k, &on) in onsets.iter().enumerate() {
        let s = on.saturating_sub(2);
        let next = onsets.get(k + 1).map_or(count, |n| n.saturating_sub(2));
        let mut e = (s + min_gap).min(next);
        while e < next && a.rms[e] > gate {
            e += 1;
        }
        let (ss, se) = ((s * hop).min(len), (e * hop).min(len));
        if se <= ss {
            continue;
        }
        let level = (a.rms[s..e].iter().map(|r| r * r).sum::<f32>() / (e - s).max(1) as f32).sqrt();
        let pitch = if pitched { pitch_center(&a.f0[s..e], &a.rms[s..e], a4).unwrap_or(60.0) } else { 60.0 };
        notes.push(Note::detected(0, ss, se, rate, pitch, level));
    }
    notes
}

const POLY_LOW: i32 = 36;
const POLY_HIGH: i32 = 96;
const POLY_VOICES: usize = 6;

/// Iterative harmonic-sum multi-pitch estimate for one magnitude spectrum.
fn multi_pitch(mag: &mut [f32], bin_hz: f32, a4: f32, floor: f32) -> Vec<(i32, f32)> {
    let peak_near = |mag: &[f32], hz: f32| {
        let lo = ((hz * 0.981 / bin_hz).floor() as usize).max(1);
        let hi = ((hz * 1.019 / bin_hz).ceil() as usize).min(mag.len().saturating_sub(2));
        (lo..=hi.max(lo))
            .filter(|k| *k + 1 < mag.len() && mag[*k] >= mag[*k - 1] && mag[*k] >= mag[*k + 1])
            .map(|k| mag[k])
            .fold(0.0, f32::max)
    };
    let mut found: Vec<(i32, f32)> = Vec::new();
    let mut first = 0.0;
    for _ in 0..POLY_VOICES {
        let salience: Vec<f32> = (POLY_LOW..=POLY_HIGH)
            .map(|m| {
                let f = music::midi_to_hz(m as f32, a4);
                let fund = peak_near(mag, f);
                if fund < floor {
                    return 0.0;
                }
                fund + (2..=10).map(|h| peak_near(mag, f * h as f32) / (h as f32).powf(0.8)).sum::<f32>()
            })
            .collect();
        let at = |m: i32| salience[(m - POLY_LOW) as usize];
        let mut best = (POLY_LOW..=POLY_HIGH)
            .map(|m| (m, at(m)))
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap_or((POLY_LOW, 0.0));
        // A loud overtone can outrank its fundamental (formants do this), so
        // prefer a well-supported note an octave, twelfth or two octaves below.
        if let Some(low) =
            [24, 19, 12].iter().map(|i| best.0 - i).find(|&low| low >= POLY_LOW && at(low) >= best.1 * 0.4)
        {
            best = (low, at(low));
        }
        if best.1 <= 0.0 || (!found.is_empty() && best.1 < first * 0.18) {
            break;
        }
        if found.is_empty() {
            first = best.1;
        }
        found.push(best);
        let f = music::midi_to_hz(best.0 as f32, a4);
        for h in 1..=24 {
            let c = (f * h as f32 / bin_hz).round() as usize;
            let spread = 2 + (c as f32 * 0.012) as usize;
            for k in c.saturating_sub(spread)..=(c + spread) {
                if let Some(v) = mag.get_mut(k) {
                    *v = 0.0;
                }
            }
        }
    }
    // A weak candidate sitting on a harmonic of a lower note is that note's
    // overtone, not a separate voice.
    let all = found.clone();
    found.retain(|&(m, sal)| {
        !all.iter()
            .any(|&(low, strong)| matches!(m - low, 12 | 19 | 24 | 28 | 31 | 34 | 36) && sal < strong * 0.75)
    });
    found
}

/// Direct note access: detect simultaneous notes, then split the signal into
/// one component per note with harmonic masks.
fn analyze_polyphonic(
    x: &[f32],
    rate: u32,
    a4: f32,
    monitor: &Monitor,
) -> Option<(Vec<Note>, Vec<Voice>, Vec<f32>)> {
    const N: usize = 8192;
    const HOP: usize = 1024;
    let fft = Fft::new(N);
    let window = dsp::hann(N);
    let bin_hz = rate as f32 / N as f32;
    let count = x.len().div_ceil(HOP);
    let level = x.iter().fold(0.0f32, |m, v| m.max(v.abs()));
    let floor = (level * N as f32 * 0.25 * 0.02).max(0.05);
    // v1.1.0: both the spectra and the per-note separation run on every core.
    monitor.stage("Finding chords", count);
    let active = parallel_map(count, 16, monitor, |i| {
        let mut row = [0.0f32; (POLY_HIGH - POLY_LOW + 1) as usize];
        let mut mag = dsp::magnitude(&fft, x, i * HOP, &window);
        for (m, sal) in multi_pitch(&mut mag, bin_hz, a4, floor) {
            row[(m - POLY_LOW) as usize] = sal;
        }
        row
    })?;
    // Track each semitone through time.
    let mut spans: Vec<(i32, usize, usize)> = Vec::new();
    for m in POLY_LOW..=POLY_HIGH {
        let col = (m - POLY_LOW) as usize;
        let mut i = 0;
        while i < count {
            if active[i][col] <= 0.0 {
                i += 1;
                continue;
            }
            let (s, mut e) = (i, i + 1);
            while i < count && i < e + 3 {
                if active[i][col] > 0.0 {
                    e = i + 1;
                }
                i += 1;
            }
            if e - s >= 5 {
                spans.push((m, s, e));
            }
        }
    }
    spans.sort_by_key(|s| (s.1, s.0));
    spans.truncate(4000);
    let samples: Vec<(usize, usize)> =
        spans.iter().map(|s| ((s.1 * HOP).min(x.len()), (s.2 * HOP).min(x.len()))).collect();
    let separate = |i: usize| {
        let m = spans[i].0;
        let (start, end) = samples[i];
        if end <= start {
            return None;
        }
        let f0 = music::midi_to_hz(m as f32, a4);
        let others: Vec<(f32, usize, usize)> = spans
            .iter()
            .zip(&samples)
            .enumerate()
            .filter(|(j, (_, r))| *j != i && r.0 < end + 4096 && r.1 + 4096 > start)
            .map(|(_, (s, r))| (music::midi_to_hz(s.0 as f32, a4), r.0, r.1))
            .collect();
        let offset = start.saturating_sub(2048);
        let stop = (end + 2048).min(x.len());
        let hz_per_bin = rate as f32 / 4096.0;
        // Weight of a bin for a note with fundamental `f`, 0 when unrelated.
        let claim = |f: f32, hz: f32| {
            let h = (hz / f).round();
            if !(1.0..=30.0).contains(&h) {
                return 0.0;
            }
            let width = (hz_per_bin * 2.0).max(h * f * 0.012);
            if (hz - h * f).abs() <= width {
                1.0 / h
            } else {
                0.0
            }
        };
        let mut audio = dsp::stft_filter(&x[offset..stop], 4096, 512, |center, k| {
            let hz = k as f32 * hz_per_bin;
            let own = claim(f0, hz);
            if own <= 0.0 {
                return 0.0;
            }
            let at = offset + center;
            let rival: f32 = others.iter().filter(|o| at >= o.1 && at < o.2).map(|o| claim(o.0, hz)).sum();
            own / (own + rival)
        });
        // Confine the voice to its note with short ramps.
        let ramp = rate as usize / 100;
        for (j, v) in audio.iter_mut().enumerate() {
            let at = offset + j;
            let inside = ((at + ramp).saturating_sub(start) as f32 / ramp as f32).min(1.0);
            let before_end = ((end + ramp).saturating_sub(at) as f32 / ramp as f32).min(1.0);
            *v *= inside.max(0.0) * before_end.max(0.0);
        }
        // Already on a worker thread: one block keeps this single-threaded.
        let (vf0, vrms, _) = frames(&audio, rate, &Monitor::default(), usize::MAX)?;
        // A voice's own pitch track is only trusted near the detected note.
        let vf0: Vec<f32> = vf0
            .iter()
            .map(|f| if *f > 0.0 && (music::hz_to_midi(*f, a4) - m as f32).abs() < 0.8 { *f } else { f0 })
            .collect();
        let pitch = pitch_center(&vf0, &vrms, a4).unwrap_or(m as f32);
        let rms = (audio.iter().map(|v| v * v).sum::<f32>() / audio.len() as f32).sqrt();
        let note = Note::detected(0, start, end, rate, pitch, rms);
        Some((note, Voice { offset, audio, f0: vf0 }))
    };
    monitor.stage("Separating notes", spans.len());
    let parts = parallel_map(spans.len(), 1, monitor, separate)?;
    // Subtracted in a fixed order, so the residual does not depend on timing.
    let mut residual = x.to_vec();
    let (mut notes, mut voices) = (Vec::new(), Vec::new());
    for (mut note, voice) in parts.into_iter().flatten() {
        for (r, v) in residual[voice.offset..].iter_mut().zip(&voice.audio) {
            *r -= v;
        }
        note.voice = Some(voices.len());
        notes.push(note);
        voices.push(voice);
    }
    Some((notes, voices, residual))
}

pub fn analyze(audio: &Audio, algorithm: Algorithm, a4: f32) -> (Analysis, Vec<Note>) {
    // An unwatched monitor is never cancelled.
    analyze_with(audio, algorithm, a4, &Monitor::default()).unwrap_or_default()
}

/// `analyze` that reports progress and returns `None` when cancelled.
pub fn analyze_with(
    audio: &Audio,
    algorithm: Algorithm,
    a4: f32,
    monitor: &Monitor,
) -> Option<(Analysis, Vec<Note>)> {
    let rate = audio.sample_rate;
    let x = &audio.samples;
    monitor.stage("Detecting pitch", x.len().div_ceil(hop_size(rate)));
    let (f0, rms, sibilant) = frames(x, rate, monitor, 64)?;
    let mut a = Analysis { hop: hop_size(rate), a4, f0, rms, sibilant, ..Analysis::default() };
    let notes = match algorithm {
        Algorithm::Melodic => segment_melodic(&a, x.len(), rate, a4),
        Algorithm::Percussive | Algorithm::Universal | Algorithm::PercussivePitched => {
            let env = onset_envelope(x, a.hop, monitor)?;
            let pitched = algorithm == Algorithm::PercussivePitched;
            segment_onsets(&a, &env, x.len(), rate, a4, pitched)
        }
        Algorithm::Polyphonic => {
            let (notes, voices, residual) = analyze_polyphonic(x, rate, a4, monitor)?;
            a.voices = voices;
            a.residual = residual;
            notes
        }
    };
    Some((a, notes))
}

/// Tempo in BPM from the autocorrelation of the onset envelope.
pub fn detect_tempo(audio: &Audio) -> Option<f64> {
    const HOP: usize = 512;
    let env = onset_envelope(&audio.samples, HOP, &Monitor::default())?;
    let fps = f64::from(audio.sample_rate) / HOP as f64;
    if (env.len() as f64) < fps * 3.0 {
        return None;
    }
    let mean = env.iter().sum::<f32>() / env.len() as f32;
    let e: Vec<f32> = env.iter().map(|v| v - mean).collect();
    let score = |lag: usize| -> f64 {
        if lag >= e.len() {
            return 0.0;
        }
        let r: f32 = e.iter().zip(&e[lag..]).map(|(a, b)| a * b).sum();
        f64::from(r) / (e.len() - lag) as f64
    };
    let lo = (fps * 60.0 / 220.0) as usize;
    let hi = (fps * 60.0 / 50.0) as usize;
    let scores: Vec<f64> = (0..=hi + 1).map(score).collect();
    let weight = |lag: usize| {
        let oct = (60.0 * fps / lag as f64 / 120.0).log2();
        (-0.5 * (oct / 0.9).powi(2)).exp()
    };
    let best =
        (lo.max(2)..=hi).max_by(|a, b| (scores[*a] * weight(*a)).total_cmp(&(scores[*b] * weight(*b))))?;
    if scores[best] <= 0.0 {
        return None;
    }
    let (a, b, c) = (scores[best - 1], scores[best], scores[best + 1]);
    let d = a - 2.0 * b + c;
    let shift = if d.abs() > 1e-12 { (0.5 * (a - c) / d).clamp(-0.5, 0.5) } else { 0.0 };
    Some((60.0 * fps / (best as f64 + shift) * 10.0).round() / 10.0)
}

/// Fills the chord track bar by bar from the notes of all pitched tracks.
pub fn detect_chords(project: &Project) -> Vec<Chord> {
    let total = project.duration();
    let mut out: Vec<Chord> = Vec::new();
    let mut beat = 0i64;
    for _ in 0..2000u32 {
        let next = project.tempo.next_bar(beat);
        let from = project.tempo.beat_to_seconds(beat as f64);
        let to = project.tempo.beat_to_seconds(next as f64);
        beat = next;
        if from >= total {
            break;
        }
        let mut chroma = [0.0f32; 12];
        for t in project.tracks.iter().filter(|t| t.algorithm.is_pitched()) {
            for n in t.notes.iter().filter(|n| !n.muted && n.live()) {
                let overlap = (n.end().min(to) - n.start.max(from)).max(0.0) as f32;
                chroma[(n.pitch.round() as i32).rem_euclid(12) as usize] += overlap * n.rms;
            }
        }
        if let Some((root, quality)) = music::match_chord(&chroma) {
            if out.last().is_none_or(|c| c.root != root || c.quality != quality) {
                out.push(Chord { time: from, root, quality });
            }
        }
    }
    out
}
