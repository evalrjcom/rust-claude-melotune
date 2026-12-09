//! Non-destructive resynthesis: PSOLA for pitched notes, WSOLA for everything
//! else, then the Sound Editor filter and the track mix.

use crate::analysis::Analysis;
use crate::dsp;
use crate::model::{Algorithm, Note, Project, Track};
use crate::music;
use crate::progress::Monitor;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Weak};

fn db(v: f32) -> f32 {
    10f32.powf(v / 20.0)
}

/// A pitch track plus the signal it describes.
struct Source<'a> {
    audio: &'a [f32],
    f0: &'a [f32],
    sibilant: &'a [bool],
    hop: usize,
}

impl Source<'_> {
    fn frame(&self, pos: f64) -> usize {
        ((pos / self.hop as f64).round().max(0.0) as usize).min(self.f0.len().saturating_sub(1))
    }

    fn is_sibilant(&self, pos: f64) -> bool {
        self.sibilant.get(self.frame(pos)).copied().unwrap_or(false)
    }
}

/// Target pitch per analysis frame of one note, with drift, vibrato and
/// centre scaled independently.
pub fn target_curve(a: &Analysis, note: &Note, rate: u32, a4: f32) -> Vec<f32> {
    let (f0, offset) = match note.voice.and_then(|v| a.voices.get(v)) {
        Some(v) => (&v.f0[..], v.offset),
        None => (&a.f0[..], 0),
    };
    let hop = a.hop.max(1);
    let lo = (note.src_start.saturating_sub(offset) / hop).min(f0.len());
    let hi = (note.src_end.saturating_sub(offset).div_ceil(hop)).clamp(lo, f0.len());
    // Unvoiced frames hold the last voiced value so the curve stays continuous.
    let mut last = note.pitch_orig;
    let dev: Vec<f32> = f0[lo..hi]
        .iter()
        .map(|f| {
            if *f > 0.0 {
                last = music::hz_to_midi(*f, a4);
            }
            (last - note.pitch_orig).clamp(-6.0, 6.0)
        })
        .collect();
    // Prefix sums keep the moving average O(n).
    let mut prefix = vec![0.0f64; dev.len() + 1];
    for (i, d) in dev.iter().enumerate() {
        prefix[i + 1] = prefix[i] + f64::from(*d);
    }
    let half = (rate as usize / 10 / hop).max(1);
    (0..dev.len())
        .map(|i| {
            let a = i.saturating_sub(half);
            let b = (i + half + 1).min(dev.len());
            let drift = ((prefix[b] - prefix[a]) / (b - a) as f64) as f32;
            note.pitch + drift * note.drift + (dev[i] - drift) * note.modulation
        })
        .collect()
}

/// Everything `target_curve` reads; equal keys give equal curves.
#[derive(PartialEq)]
struct CurveKey {
    analysis: *const Analysis,
    range: (usize, usize),
    voice: Option<usize>,
    shape: [f32; 4],
    rate: u32,
    a4: f32,
}

/// Remembers pitch curves between redraws (v1.1.0). During playback the editor
/// repaints 25 times a second, and the curves rarely change.
#[derive(Default)]
pub struct CurveCache {
    curves: HashMap<u64, CachedCurve>,
}

struct CachedCurve {
    key: CurveKey,
    /// Keeps the address in the key from being reused by another analysis.
    _analysis: Weak<Analysis>,
    curve: Rc<Vec<f32>>,
}

impl CurveCache {
    const LIMIT: usize = 20_000;

    pub fn get(&mut self, a: &Arc<Analysis>, note: &Note, rate: u32, a4: f32) -> Rc<Vec<f32>> {
        let key = CurveKey {
            analysis: Arc::as_ptr(a),
            range: (note.src_start, note.src_end),
            voice: note.voice,
            shape: [note.pitch_orig, note.pitch, note.drift, note.modulation],
            rate,
            a4,
        };
        if let Some(cached) = self.curves.get(&note.id).filter(|c| c.key == key) {
            return cached.curve.clone();
        }
        if self.curves.len() >= Self::LIMIT {
            self.curves.clear();
        }
        let curve = Rc::new(target_curve(a, note, rate, a4));
        let cached = CachedCurve { key, _analysis: Arc::downgrade(a), curve: curve.clone() };
        self.curves.insert(note.id, cached);
        curve
    }
}

/// Pitch tracks flicker to "unvoiced" for a few frames inside a note. Switching
/// synthesis methods there is audible, so short holes are bridged (v1.2.3).
fn bridge(f0: &[f32], max_gap: usize) -> Vec<f32> {
    let mut out = f0.to_vec();
    let mut last: Option<usize> = None;
    for i in 0..f0.len() {
        if f0[i] <= 0.0 {
            continue;
        }
        if let Some(a) = last {
            let gap = i - a - 1;
            if gap > 0 && gap <= max_gap {
                for (k, v) in out[a + 1..i].iter_mut().enumerate() {
                    *v = f0[a] + (f0[i] - f0[a]) * (k + 1) as f32 / (gap + 1) as f32;
                }
            }
        }
        last = Some(i);
    }
    out
}

/// Normalised likeness of the stretches of `len` samples at `a` and `b`.
fn likeness(x: &[f32], a: usize, b: usize, len: usize) -> f32 {
    let end = len.min(x.len().saturating_sub(a.max(b)));
    let (mut dot, mut ea, mut eb) = (0.0f32, 1e-9f32, 1e-9f32);
    for i in (0..end).step_by(2) {
        let (p, q) = (x[a + i], x[b + i]);
        dot += p * q;
        ea += p * p;
        eb += q * q;
    }
    dot / (ea * eb).sqrt()
}

/// The mark one period after (`dir` = 1) or before (-1) `from`: the lag at
/// which the waveform best repeats, to a fraction of a sample.
fn next_mark(x: &[f32], from: f64, period: f64, dir: f64) -> f64 {
    let len = period.max(16.0) as usize;
    let half = len / 2;
    let here = (from.round() as usize).saturating_sub(half);
    let score = |lag: isize| {
        let there = from.round() + dir * lag as f64 - half as f64;
        likeness(x, here, there.max(0.0) as usize, len)
    };
    let lo = (period * 0.8) as isize;
    let hi = ((period * 1.2).ceil() as isize).max(lo + 1);
    let mut best = (period.round() as isize, f32::MIN);
    for lag in (lo..=hi).step_by(2) {
        let v = score(lag);
        if v > best.1 {
            best = (lag, v);
        }
    }
    for lag in [best.0 - 1, best.0 + 1] {
        let v = score(lag);
        if v > best.1 {
            best = (lag, v);
        }
    }
    // Parabola through the peak and its neighbours.
    let (l, c, r) = (score(best.0 - 1), best.1, score(best.0 + 1));
    let bend = l - 2.0 * c + r;
    let shift = if bend < -1e-9 { f64::from(0.5 * (l - r) / bend).clamp(-0.5, 0.5) } else { 0.0 };
    from + dir * (best.0 as f64 + shift)
}

/// Pitch marks of a whole buffer, one per period of every voiced stretch
/// (v1.2.3). Each stretch is followed outwards from its strongest peak by
/// waveform likeness, so marks stay at the same point of every cycle. They
/// depend only on the audio, so neighbouring notes agree about them.
fn pitch_marks(x: &[f32], f0: &[f32], hop: usize, rate: u32) -> Vec<f64> {
    let mut marks: Vec<f64> = Vec::new();
    let mut i = 0;
    while i < f0.len() {
        if f0[i] <= 0.0 {
            i += 1;
            continue;
        }
        let first = i;
        while i < f0.len() && f0[i] > 0.0 {
            i += 1;
        }
        let from = (first * hop).saturating_sub(hop / 2);
        let to = (i * hop - hop / 2).min(x.len());
        let Some(anchor) = (from..to).max_by(|a, b| x[*a].total_cmp(&x[*b])) else { continue };
        let period = |pos: f64| {
            let frame = ((pos / hop as f64).round().max(0.0) as usize).clamp(first, i - 1);
            (f64::from(rate) / f64::from(f0[frame])).max(8.0)
        };
        let start = marks.len();
        let mut pos = anchor as f64;
        loop {
            pos = next_mark(x, pos, period(pos), -1.0);
            if pos < from as f64 {
                break;
            }
            marks.push(pos);
        }
        marks[start..].reverse();
        let mut pos = anchor as f64;
        while pos < to as f64 {
            marks.push(pos);
            pos = next_mark(x, pos, period(pos), 1.0);
        }
    }
    marks
}

/// Noise above this is "air" (breath, rasp) and is left where it is, Hz.
const AIR_HZ: f64 = 3500.0;

/// Windowed-sinc high-pass above `AIR_HZ`, centred so nothing is delayed.
fn high_pass(x: &[f32], from: usize, to: usize, rate: u32, out: &mut [f32]) {
    const HALF: usize = 24;
    let cut = (AIR_HZ / f64::from(rate)).min(0.45);
    let mut low: Vec<f64> = (0..=HALF * 2)
        .map(|k| {
            let n = k as f64 - HALF as f64;
            let a = std::f64::consts::PI * n;
            let sinc = if n == 0.0 { 2.0 * cut } else { (2.0 * cut * a).sin() / a };
            sinc * (0.5 + 0.5 * (a / (HALF + 1) as f64).cos())
        })
        .collect();
    let sum: f64 = low.iter().sum();
    low.iter_mut().for_each(|v| *v /= sum);
    for i in from.max(HALF)..to.min(x.len().saturating_sub(HALF)) {
        let smooth: f64 = low.iter().zip(&x[i - HALF..]).map(|(w, v)| w * f64::from(*v)).sum();
        out[i] = x[i] - smooth as f32;
    }
}

/// v1.4.0: the breath and rasp of voiced audio: what lies above `AIR_HZ` in
/// cycles where it does not repeat. Pitch shifting noise makes it repeat like a
/// tone, much of the "synthetic" sound, so it is left where it is. Where the
/// highs do repeat (bright harmonics) they are shifted as before.
fn air_of(x: &[f32], marks: &[f64], rate: u32) -> Vec<f32> {
    let mut high = vec![0.0f32; x.len()];
    let longest = f64::from(rate) / 40.0;
    let joined = |a: f64, b: f64| b - a < longest;
    // One stretch of marks per voiced passage.
    let mut start = 0;
    let mut air = vec![0.0f32; x.len()];
    for end in 1..=marks.len() {
        if end < marks.len() && joined(marks[end - 1], marks[end]) {
            continue;
        }
        let passage = &marks[start..end];
        start = end;
        if passage.len() < 4 {
            continue;
        }
        let (from, to) = (passage[0] as usize, (passage[passage.len() - 1] as usize).min(x.len()));
        high_pass(x, from, to, rate, &mut high);
        // Share of each cycle's highs that is noise, 0 or 1 for clear cases.
        let mut share: Vec<f32> = passage
            .windows(2)
            .map(|w| {
                let period = (w[1] - w[0]).round() as usize;
                let same = likeness(&high, w[0] as usize, w[1] as usize, period.max(32));
                ((0.7 - same) / 0.4).clamp(0.0, 1.0)
            })
            .collect();
        // Nothing is held back at the edges, so the joins stay clean.
        share.insert(0, 0.0);
        if let Some(last) = share.last_mut() {
            *last = 0.0;
        }
        for (k, w) in passage.windows(2).enumerate() {
            let (a, b) = (w[0] as usize, (w[1] as usize).min(to));
            for i in a..b {
                let t = (i - a) as f32 / (b - a).max(1) as f32;
                let g = share[k] + (share.get(k + 1).copied().unwrap_or(0.0) - share[k]) * t;
                air[i] = high[i] * g;
            }
        }
    }
    air
}

/// A source prepared for pitch shifting.
struct Prepared {
    f0: Vec<f32>,
    marks: Vec<f64>,
    /// `audio - air`: what gets shifted.
    body: Vec<f32>,
    air: Vec<f32>,
}

impl Prepared {
    fn new(audio: &[f32], f0: &[f32], hop: usize, rate: u32) -> Prepared {
        let f0 = bridge(f0, (rate as usize * 3 / 100 / hop).max(1));
        let marks = pitch_marks(audio, &f0, hop, rate);
        let air = air_of(audio, &marks, rate);
        let body = audio.iter().zip(&air).map(|(x, a)| x - a).collect();
        Prepared { f0, marks, body, air }
    }

    /// Index of the mark closest to `s`.
    fn nearest(&self, s: f64) -> Option<usize> {
        let i = self.marks.partition_point(|m| *m < s);
        match (i.checked_sub(1), self.marks.get(i)) {
            (Some(a), Some(b)) => Some(if s - self.marks[a] <= b - s { a } else { i }),
            (Some(a), None) => Some(a),
            (None, Some(_)) => Some(i),
            (None, None) => None,
        }
    }

    /// Length of the cycle at mark `i`, falling back to the pitch track at the
    /// ends of a voiced stretch.
    fn period(&self, i: usize, fallback: f64) -> f64 {
        let near = |a: f64| a > fallback * 0.75 && a < fallback * 1.3;
        let after = self.marks.get(i + 1).map(|n| n - self.marks[i]).filter(|d| near(*d));
        let before = i.checked_sub(1).map(|p| self.marks[i] - self.marks[p]).filter(|d| near(*d));
        after.or(before).unwrap_or(fallback)
    }
}

/// TD-PSOLA. `pre`/`post` are extra output samples either side for crossfades;
/// `shift(source, output)` is the pitch change in semitones. `lattice` holds the
/// output positions of the previous note's grains, which this note continues so
/// that the two are in phase where they cross-fade. Returns this note's.
#[allow(clippy::too_many_arguments)]
fn psola(
    src: &Source,
    prepared: &Prepared,
    time: &TimeMap,
    out_start: usize,
    pre: usize,
    post: usize,
    rate: u32,
    formant: impl Fn(f64) -> f32,
    sib_gain: f32,
    lattice: &[f64],
    shift: impl Fn(f64, f64) -> f32,
) -> (Vec<f32>, Vec<f64>) {
    let out_len = time.out_len;
    let total = pre + out_len + post;
    let mut out = vec![0.0f32; total];
    let mut weight = vec![0.0f32; total];
    let mut grains = Vec::new();
    let unvoiced = (rate as usize / 200).max(16);
    let mut seed = 0x2545_F491u32;
    // Begin early enough that the first output sample is fully covered.
    let lead = -((pre + rate as usize / 25) as f64);
    let carried = lattice.iter().rev().map(|g| g - out_start as f64).find(|u| *u <= -(pre as f64));
    let carried = carried.filter(|u| *u >= lead);
    let (mut u, mut in_phase) = (carried.unwrap_or(lead), carried.is_some());
    // Grains only move forward: lining one up may not step back past the last.
    let mut floor = f64::NEG_INFINITY;
    while u < (out_len + post) as f64 {
        let mut s = time.source(u);
        let hz = prepared.f0.get(src.frame(s)).copied().unwrap_or(0.0);
        let mark = if hz > 0.0 { prepared.nearest(s) } else { None };
        let fallback = f64::from(rate) / f64::from(hz.max(1.0));
        let mark = mark.filter(|i| (prepared.marks[*i] - s).abs() < fallback * 1.5);
        let (center, half, step, stretch, gain) = if let Some(i) = mark {
            let m = prepared.marks[i];
            if !in_phase {
                // Entering a voiced stretch: line the grain up with the source,
                // so it joins the untouched audio before it.
                u = time.output(m).max(floor);
                s = m;
                in_phase = true;
            }
            let period = prepared.period(i, fallback);
            let ratio = f64::from(2f32.powf(shift(s, u).clamp(-24.0, 24.0) / 12.0));
            let colour = f64::from(2f32.powf(formant(u) / 12.0));
            (m, period, period / ratio, colour, 1.0)
        } else {
            in_phase = false;
            // Noise keeps its pitch; jitter avoids buzz when stretched.
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let jitter = if time.stretched() {
                f64::from(seed % (unvoiced as u32)) - unvoiced as f64 / 2.0
            } else {
                0.0
            };
            let g = if src.is_sibilant(s) { sib_gain } else { 1.0 };
            (s + jitter, unvoiced as f64, unvoiced as f64, 1.0, g)
        };
        grains.push(out_start as f64 + u);
        let reach = half / stretch;
        let at = u + pre as f64;
        let first = (at - reach).ceil().max(0.0) as usize;
        let last = (at + reach).floor().min(total as f64 - 1.0);
        if last >= 0.0 {
            for i in first..=last as usize {
                let k = i as f64 - at;
                let w = 0.5 + 0.5 * (std::f64::consts::PI * k / reach).cos() as f32;
                out[i] += dsp::sample_at(&prepared.body, center + k * stretch) * w * gain;
                weight[i] += w;
            }
        }
        floor = u + 4.0;
        u += step.max(4.0);
    }
    for (o, w) in out.iter_mut().zip(&weight) {
        *o /= w.max(1.0);
    }
    // v1.4.0: breath goes back where it was, at its own pitch.
    if time.stretched() {
        let air = time.warp(
            &prepared.air,
            pre.min(time.from),
            post.min(src.audio.len() - time.from - time.src_len),
            1.0,
            rate,
        );
        out.iter_mut().skip(pre - pre.min(time.from)).zip(air).for_each(|(o, a)| *o += a);
    } else {
        for (i, o) in out.iter_mut().enumerate() {
            *o += dsp::sample_at(&prepared.air, time.source(i as f64 - pre as f64));
        }
    }
    (out, grains)
}

/// Where each output sample of a note comes from, time handles included.
struct TimeMap<'a> {
    note: &'a Note,
    from: usize,
    src_len: usize,
    out_len: usize,
}

impl TimeMap<'_> {
    /// Source position for output sample `u` of the note.
    fn source(&self, u: f64) -> f64 {
        let out = u / self.out_len.max(1) as f64;
        self.from as f64 + self.note.src_fraction(out) * self.src_len.max(1) as f64
    }

    /// Inverse of `source`.
    fn output(&self, s: f64) -> f64 {
        let src = (s - self.from as f64) / self.src_len.max(1) as f64;
        self.note.out_fraction(src) * self.out_len.max(1) as f64
    }

    fn stretched(&self) -> bool {
        self.note.warped() || (self.src_len as f64 / self.out_len.max(1) as f64 - 1.0).abs() > 0.02
    }

    /// WSOLA of the note, `pre`/`post` margin samples either side, to a length
    /// `scale` times the output (for pitch shifting by resampling).
    fn warp(&self, audio: &[f32], pre: usize, post: usize, scale: f64, rate: u32) -> Vec<f32> {
        let seg = &audio[self.from - pre..self.from + self.src_len + post];
        let want = (((self.out_len + pre + post) as f64 * scale) as usize).max(1);
        if !self.note.warped() {
            return dsp::wsola(seg, want, rate);
        }
        dsp::wsola_map(seg, want, rate, |pos| {
            let u = pos as f64 / scale - pre as f64;
            (self.source(u) - (self.from - pre) as f64).max(0.0) as usize
        })
    }
}

/// A rendered piece placed on the output timeline.
#[derive(Clone)]
struct Clip {
    start: isize,
    pre: usize,
    data: Vec<f32>,
    // v1.0.1: ramp lengths are separate from the margins (voice edges need none).
    ramp_in: usize,
    ramp_out: usize,
}

/// Extra source samples either side of a segment, and how they are faded.
#[derive(Clone, Copy, PartialEq)]
struct Margins {
    pre: usize,
    post: usize,
    ramp_in: usize,
    ramp_out: usize,
}

impl Margins {
    /// Linear crossfades of half-width `pre`/`post` around two boundaries.
    fn crossfade(pre: usize, post: usize) -> Margins {
        Margins { pre, post, ramp_in: pre * 2, ramp_out: post * 2 }
    }

    fn clamped(mut self, from: usize, start: usize, after: usize) -> Margins {
        let (pre, post) = (self.pre.min(from).min(start), self.post.min(after));
        // A shortened margin shortens its ramp with it.
        self.ramp_in = self.ramp_in.min(pre * 2);
        self.ramp_out = self.ramp_out.min(post * 2);
        (self.pre, self.post) = (pre, post);
        self
    }
}

/// Mixes with linear ramps, so adjacent unedited clips sum back to the original
/// signal exactly.
fn place(out: &mut [f32], clip: &Clip) {
    let n = clip.data.len();
    let (fin, fout) = (clip.ramp_in, clip.ramp_out);
    for (i, v) in clip.data.iter().enumerate() {
        let j = clip.start - clip.pre as isize + i as isize;
        if j < 0 || j as usize >= out.len() {
            continue;
        }
        let mut w = 1.0;
        if fin > 0 && i < fin {
            w *= (i as f32 + 0.5) / fin as f32;
        }
        if fout > 0 && n - i <= fout {
            w *= (n as f32 - i as f32 - 0.5) / fout as f32;
        }
        out[j as usize] += v * w;
    }
}

/// Verbatim or time-stretched copy of a source range with crossfade margins.
fn plain_clip(
    audio: &[f32],
    from: usize,
    to: usize,
    start: usize,
    out_len: usize,
    margins: Margins,
    rate: u32,
) -> Clip {
    let m = margins.clamped(from, start, audio.len().saturating_sub(to));
    let data = if out_len == to - from {
        audio[from - m.pre..to + m.post].to_vec()
    } else {
        dsp::wsola(&audio[from - m.pre..to + m.post], out_len + m.pre + m.post, rate)
    };
    Clip { start: start as isize, pre: m.pre, data, ramp_in: m.ramp_in, ramp_out: m.ramp_out }
}

/// Whether pitch resynthesis would change anything. A glide with no note to
/// come from, or from the same value, must leave the audio alone (v1.3.1).
fn changes_pitch(note: &Note, prev: Option<&Note>) -> bool {
    let plain = Note { transition: 0.0, formant_glide: 0.0, ..note.clone() };
    let prev = prev.filter(|p| note.start - p.end() < 0.1);
    plain.pitch_edited()
        || prev.is_some_and(|p| {
            (note.transition > 1e-4 && (p.pitch - note.pitch).abs() > 1e-4)
                || (note.formant_glide > 1e-4 && (p.formant - note.formant).abs() > 1e-4)
        })
}

/// Half-width of the blend where two corrected notes meet, seconds.
const JOIN: f64 = 0.045;

/// v1.4.0: two notes sung without a break, corrected by different amounts, used
/// to jump from one correction to the other in a single cycle (the "autotune"
/// step). Returns what to add to this note's shift at output sample `u`.
fn join_blend(note: &Note, prev: Option<&Note>, next: Option<&Note>, u: f64, len: f64, sr: f64) -> f32 {
    let amount = |n: &Note| n.pitch - n.pitch_orig;
    // 1 at the boundary, 0 once `width` samples away.
    let fade = |distance: f64, width: f64| {
        let t = (distance / width).clamp(0.0, 1.0) as f32;
        1.0 - t * t * (3.0 - 2.0 * t)
    };
    let width = (JOIN * sr).min(len / 3.0).max(1.0);
    let mut add = 0.0;
    if let Some(p) = prev.filter(|p| (note.start - p.end()).abs() < 0.03 && note.transition <= 1e-4) {
        let step = amount(p) - amount(note);
        add += if p.pitch_edited() {
            // Both are resynthesised: each goes half of the way.
            0.5 * step * fade(u, width)
        } else {
            // The note before is untouched audio, so this one starts where it is.
            step * fade(u, width * 2.0)
        };
    }
    if let Some(n) = next.filter(|n| (n.start - note.end()).abs() < 0.03 && n.transition <= 1e-4) {
        let step = amount(n) - amount(note);
        add += if n.pitch_edited() {
            0.5 * step * fade(len - u, width)
        } else {
            step * fade(len - u, width * 2.0)
        };
    }
    add
}

#[allow(clippy::too_many_arguments)]
fn note_clip(
    track: &Track,
    note: &Note,
    prev: Option<&Note>,
    next: Option<&Note>,
    rate: u32,
    a4: f32,
    margins: Margins,
    prepared: &mut Option<Prepared>,
    lattice: &mut Vec<f64>,
) -> Clip {
    let a = &track.analysis;
    let sr = f64::from(rate);
    let (audio, f0, sibilant, offset): (&[f32], &[f32], &[bool], usize) =
        match note.voice.and_then(|v| a.voices.get(v)) {
            Some(v) => (&v.audio, &v.f0, &[], v.offset),
            None => (&track.audio.samples, &a.f0, &a.sibilant, 0),
        };
    let from = note.src_start.saturating_sub(offset).min(audio.len());
    let to = note.src_end.saturating_sub(offset).clamp(from, audio.len());
    let start = (note.start * sr).round().max(0.0) as usize;
    let out_len = if note.timing_edited(rate) || note.pasted {
        (note.length * sr).round().max(1.0) as usize
    } else {
        to - from
    };
    let time = TimeMap { note, from, src_len: to - from, out_len };
    let src = Source { audio, f0, sibilant, hop: a.hop.max(1) };
    let m = margins.clamped(from, start, audio.len() - to);
    let (pre, post) = (m.pre, m.post);
    let clip_of =
        |data: Vec<f32>| Clip { start: start as isize, pre, data, ramp_in: m.ramp_in, ramp_out: m.ramp_out };
    let periodic = matches!(track.algorithm, Algorithm::Melodic | Algorithm::Polyphonic);
    let sib_gain = db(note.sibilant_db);
    // Smoothing looks at the neighbour even across a tiny gap or overlap.
    let before = prev;
    // Pitch, level and formant arrive from a note that ends right before.
    let prev = prev.filter(|p| note.start - p.end() < 0.1);
    // Smooth 0..1 over the first `seconds` of the note.
    let arrive = move |u: f64, seconds: f32| {
        let t = if seconds > 0.0 { (u / (f64::from(seconds) * sr)).clamp(0.0, 1.0) as f32 } else { 1.0 };
        t * t * (3.0 - 2.0 * t)
    };

    // v1.3.0: a deleted note is silence where it used to sound.
    let mut clip = if note.deleted {
        clip_of(vec![0.0; out_len + pre + post])
    } else if periodic && note.pitch_edited() && changes_pitch(note, prev) {
        let prepared = prepared.get_or_insert_with(|| Prepared::new(audio, f0, src.hop, rate));
        let curve = target_curve(a, note, rate, a4);
        // The same curve as analysed, so the difference is the wanted change.
        let heard = Note { pitch: note.pitch_orig, drift: 1.0, modulation: 1.0, ..note.clone() };
        let heard = target_curve(a, &heard, rate, a4);
        let first = from / src.hop;
        let glide = f64::from(note.transition) * sr;
        let from_pitch = prev.map(|p| p.pitch);
        let from_formant = prev.map_or(note.formant, |p| p.formant);
        let formant = |u: f64| from_formant + (note.formant - from_formant) * arrive(u, note.formant_glide);
        let shift = |s: f64, u: f64| {
            let i = ((s / src.hop as f64).round().max(0.0) as usize).saturating_sub(first);
            let i = i.min(curve.len().saturating_sub(1));
            let mut p = curve.get(i).copied().unwrap_or(note.pitch);
            if let Some(prev) = from_pitch {
                if glide > 0.0 && u < glide {
                    let t = (u / glide).clamp(0.0, 1.0) as f32;
                    p = prev + (p - prev) * t * t * (3.0 - 2.0 * t);
                }
            }
            p - heard.get(i).copied().unwrap_or(note.pitch_orig)
                + join_blend(note, before, next, u, out_len as f64, sr)
        };
        let (mut data, grains) =
            psola(&src, prepared, &time, start, pre, post, rate, formant, sib_gain, lattice, shift);
        *lattice = grains;
        // Overlapping grains partly cancel on large shifts; restore the note's level.
        let rms = |x: &[f32]| (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt();
        // v1.0.1: sibilants are left out of the measurement instead of disabling
        // the makeup, so de-essing a shifted note no longer changes its level.
        let tonal = |x: &[f32], at: &dyn Fn(usize) -> f64| {
            let v: Vec<f32> =
                x.iter().enumerate().filter(|(i, _)| !src.is_sibilant(at(*i))).map(|(_, v)| *v).collect();
            rms(&v)
        };
        let want = tonal(&audio[from..to], &|i| (from + i) as f64);
        let got = tonal(&data[pre..pre + out_len], &|i| time.source(i as f64));
        if got > 1e-6 {
            let makeup = (want / got).clamp(0.5, 2.0);
            data.iter_mut().for_each(|v| *v *= makeup);
        }
        clip_of(data)
    } else if !periodic && (note.pitch - note.pitch_orig).abs() > 1e-4 {
        // Stretch by the pitch ratio, then resample back to the wanted length.
        let ratio = f64::from(2f32.powf((note.pitch - note.pitch_orig) / 12.0));
        let want = out_len + pre + post;
        let stretched = time.warp(audio, pre, post, ratio, rate);
        let data = (0..want).map(|i| dsp::sample_at(&stretched, i as f64 * ratio)).collect();
        clip_of(data)
    } else {
        let mut c = if !note.warped() {
            plain_clip(audio, from, to, start, out_len, m, rate)
        } else {
            clip_of(time.warp(audio, pre, post, 1.0, rate))
        };
        if note.sibilant_db.abs() > 1e-4 {
            for (i, v) in c.data.iter_mut().enumerate() {
                if src.is_sibilant(time.source(i as f64 - c.pre as f64)) {
                    *v *= sib_gain;
                }
            }
        }
        c
    };

    let gain = if note.muted { 0.0 } else { db(note.gain_db) };
    let from_db = prev.map_or(note.gain_db, |p| p.gain_db);
    let fade_in = f64::from(note.fade_in) * sr;
    let fade_out = f64::from(note.fade_out) * sr;
    let attack_tau = sr * 0.02;
    for (i, v) in clip.data.iter_mut().enumerate() {
        let u = i as f64 - clip.pre as f64;
        let mut g = if !note.muted && note.level_glide > 0.0 {
            f64::from(db(from_db + (note.gain_db - from_db) * arrive(u, note.level_glide)))
        } else {
            f64::from(gain)
        };
        if fade_in > 0.0 {
            g *= (u / fade_in).clamp(0.0, 1.0);
        }
        if fade_out > 0.0 {
            g *= ((out_len as f64 - u) / fade_out).clamp(0.0, 1.0);
        }
        if note.attack != 0.0 {
            g *= 1.0 + f64::from(note.attack) * (-u.max(0.0) / attack_tau).exp();
        }
        *v *= g as f32;
    }
    clip
}

fn apply_sound(track: &Track, out: Vec<f32>, rate: u32, a4: f32) -> Vec<f32> {
    if track.sound.is_flat() {
        return out;
    }
    const N: usize = 4096;
    const HOP: usize = 512;
    let sr = f64::from(rate);
    let bin_hz = rate as f32 / N as f32;
    // Harmonics follow the lowest note sounding at each frame. v1.3.1: worked
    // out once per note, not by scanning every note for every frame.
    let mut lowest = vec![f32::MAX; (out.len() + N / 2).div_ceil(HOP)];
    for n in track.notes.iter().filter(|n| !n.muted && n.live()) {
        let frame = |t: f64| ((t * sr / HOP as f64).ceil().max(0.0) as usize).min(lowest.len());
        let (from, to) = (frame(n.start), frame(n.end()));
        lowest[from..to].iter_mut().for_each(|v| *v = v.min(n.pitch));
    }
    dsp::stft_filter(&out, N, HOP, |center, k| {
        let low = lowest.get(center / HOP).copied().unwrap_or(f32::MAX);
        let base = if low < f32::MAX { music::midi_to_hz(low, a4) } else { 0.0 };
        let hz = k as f32 * bin_hz;
        let mut gain_db = track.sound.tilt_db * (hz.max(20.0) / 1000.0).log2();
        if base > 0.0 {
            let h = (hz / base).round() as usize;
            if (1..=track.sound.harmonics_db.len()).contains(&h) {
                gain_db += track.sound.harmonics_db[h - 1];
            }
        }
        db(gain_db.clamp(-60.0, 24.0))
    })
}

/// Renders one track. An unedited track is returned bit-for-bit.
pub fn render_track(track: &Track, rate: u32, a4: f32) -> Vec<f32> {
    render_track_with(track, rate, a4, &Monitor::default()).unwrap_or_default()
}

/// Everything a note's audio depends on, and the result.
struct CachedClip {
    note: Note,
    prev: Option<Note>,
    next: Option<Note>,
    margins: Margins,
    lattice_in: Vec<f64>,
    clip: Clip,
    lattice_out: Vec<f64>,
}

/// What can be reused between renders of one track.
#[derive(Default)]
struct TrackCache {
    /// Source the entries were made from; a change empties the cache.
    audio: Weak<crate::wav::Audio>,
    analysis: Weak<Analysis>,
    algorithm: Option<Algorithm>,
    rate: u32,
    a4: f32,
    prepared: HashMap<Option<usize>, Prepared>,
    clips: HashMap<u64, CachedClip>,
    /// The finished track and what it was made of.
    whole: Option<(Vec<Note>, crate::model::Sound, Arc<Vec<f32>>)>,
}

impl TrackCache {
    fn belongs(&self, track: &Track) -> bool {
        std::ptr::eq(self.audio.as_ptr(), Arc::as_ptr(&track.audio))
    }

    fn adopt(&mut self, track: &Track, rate: u32, a4: f32) {
        let same = self.belongs(track)
            && std::ptr::eq(self.analysis.as_ptr(), Arc::as_ptr(&track.analysis))
            && self.algorithm == Some(track.algorithm)
            && (self.rate, self.a4) == (rate, a4);
        if !same {
            *self = TrackCache {
                audio: Arc::downgrade(&track.audio),
                analysis: Arc::downgrade(&track.analysis),
                algorithm: Some(track.algorithm),
                rate,
                a4,
                ..TrackCache::default()
            };
        }
    }

    /// `note_clip`, reusing the last result when nothing it reads has changed.
    #[allow(clippy::too_many_arguments)]
    fn clip(
        &mut self,
        track: &Track,
        note: &Note,
        prev: Option<&Note>,
        next: Option<&Note>,
        margins: Margins,
        lattice: &mut Vec<f64>,
        made: &mut usize,
    ) -> Clip {
        let hit = self.clips.get(&note.id).filter(|c| {
            c.note == *note
                && c.prev.as_ref() == prev
                && c.next.as_ref() == next
                && c.margins == margins
                && c.lattice_in == *lattice
        });
        if let Some(c) = hit {
            lattice.clone_from(&c.lattice_out);
            return c.clip.clone();
        }
        *made += 1;
        let lattice_in = lattice.clone();
        let mut prepared = self.prepared.remove(&note.voice);
        let clip = note_clip(track, note, prev, next, self.rate, self.a4, margins, &mut prepared, lattice);
        if let Some(p) = prepared {
            self.prepared.insert(note.voice, p);
        }
        let entry = CachedClip {
            note: note.clone(),
            prev: prev.cloned(),
            next: next.cloned(),
            margins,
            lattice_in,
            clip: clip.clone(),
            lattice_out: lattice.clone(),
        };
        self.clips.insert(note.id, entry);
        clip
    }
}

/// Rendered tracks and notes kept between playbacks and exports (v1.4.0).
#[derive(Default)]
pub struct RenderCache {
    tracks: Vec<TrackCache>,
    /// Notes synthesised since the cache was made (the rest were reused).
    pub made: usize,
}

impl RenderCache {
    /// The rendered track; `None` when cancelled.
    pub fn track(&mut self, track: &Track, rate: u32, a4: f32, monitor: &Monitor) -> Option<Arc<Vec<f32>>> {
        let i = match self.tracks.iter().position(|c| c.belongs(track)) {
            Some(i) => i,
            None => {
                // Forget tracks whose audio is gone.
                self.tracks.retain(|c| c.audio.strong_count() > 0);
                self.tracks.push(TrackCache::default());
                self.tracks.len() - 1
            }
        };
        let cache = &mut self.tracks[i];
        cache.adopt(track, rate, a4);
        if let Some((notes, sound, out)) = &cache.whole {
            if *notes == track.notes && *sound == track.sound {
                monitor.advance(track.notes.len());
                return Some(out.clone());
            }
        }
        let out = Arc::new(render_into(track, monitor, cache, &mut self.made)?);
        let ids: std::collections::HashSet<u64> = track.notes.iter().map(|n| n.id).collect();
        cache.clips.retain(|id, _| ids.contains(id));
        cache.whole = Some((track.notes.clone(), track.sound, out.clone()));
        Some(out)
    }
}

/// `render_track` with progress; `None` when cancelled.
pub fn render_track_with(track: &Track, rate: u32, a4: f32, monitor: &Monitor) -> Option<Vec<f32>> {
    let mut cache = TrackCache::default();
    cache.adopt(track, rate, a4);
    render_into(track, monitor, &mut cache, &mut 0)
}

/// Renders a track, one progress step per note.
fn render_into(
    track: &Track,
    monitor: &Monitor,
    cache: &mut TrackCache,
    made: &mut usize,
) -> Option<Vec<f32>> {
    let (rate, a4) = (cache.rate, cache.a4);
    let src = &track.audio.samples;
    if track.notes.iter().all(|n| !n.is_edited(rate)) {
        monitor.advance(track.notes.len());
        return Some(apply_sound(track, src.clone(), rate, a4));
    }
    let sr = f64::from(rate);
    // v1.3.1: one definition of the length, shared with `Project::duration`.
    let len = track.rendered_len(rate);
    let xf = rate as usize / 200;
    let mut out = vec![0.0f32; len];
    let poly = track.algorithm == Algorithm::Polyphonic;

    // v1.3.0: pasted copies are not part of the source's order; they are mixed
    // in afterwards.
    let mut order: Vec<&Note> = track.notes.iter().filter(|n| !n.pasted).collect();
    order.sort_by_key(|n| (n.voice, n.src_start));

    if poly {
        out[..track.analysis.residual.len()].copy_from_slice(&track.analysis.residual);
        // Unedited voices are added back verbatim, so residual + voices = source.
        for (vi, voice) in track.analysis.voices.iter().enumerate() {
            let parts: Vec<&&Note> = order.iter().filter(|n| n.voice == Some(vi)).collect();
            if parts.iter().all(|n| !n.is_edited(rate)) {
                for (i, v) in voice.audio.iter().enumerate() {
                    if let Some(o) = out.get_mut(voice.offset + i) {
                        *o += v;
                    }
                }
            } else {
                // v1.0.1: the voice buffer already ramps in and out over 10 ms
                // outside the note. Keep all of it, and crossfade only where the
                // user split a voice (edits used to drop the note's edges).
                let ramp = rate as usize / 100;
                let mut lattice = Vec::new();
                for n in &parts {
                    if monitor.cancelled() {
                        return None;
                    }
                    monitor.advance(1);
                    let joined_before = parts.iter().any(|o| o.src_end == n.src_start);
                    let joined_after = parts.iter().any(|o| o.src_start == n.src_end);
                    let margins = Margins {
                        pre: if joined_before { xf } else { ramp },
                        post: if joined_after { xf } else { ramp },
                        ramp_in: if joined_before { xf * 2 } else { 0 },
                        ramp_out: if joined_after { xf * 2 } else { 0 },
                    };
                    // Note positions are absolute; clips read from the voice buffer.
                    let clip = cache.clip(track, n, None, None, margins, &mut lattice, made);
                    place(&mut out, &clip);
                }
            }
        }
    } else {
        // v1.0.1: a crossfade may not be wider than half of either neighbour,
        // otherwise three clips overlap around very short gaps.
        let width = |a: usize, b: usize| xf.min(a / 2).min(b / 2);
        let note_len = |n: &Note| n.src_end - n.src_start;
        let gap_len = |a: &Note, b: &Note| b.src_start.saturating_sub(a.src_end);
        let before: Vec<usize> = (0..order.len())
            .map(|i| match i.checked_sub(1).map(|j| order[j]) {
                Some(p) if gap_len(p, order[i]) == 0 => width(note_len(p), note_len(order[i])),
                Some(p) => width(gap_len(p, order[i]), note_len(order[i])),
                None => width(order[i].src_start, note_len(order[i])),
            })
            .collect();
        let after: Vec<usize> = (0..order.len())
            .map(|i| match order.get(i + 1) {
                Some(next) if gap_len(order[i], next) == 0 => width(note_len(order[i]), note_len(next)),
                Some(next) => width(note_len(order[i]), gap_len(order[i], next)),
                None => width(note_len(order[i]), src.len().saturating_sub(order[i].src_end)),
            })
            .collect();
        // Audio between notes (breaths, room tone) follows the notes around it.
        let mut gap = |from: usize, to: usize, start: f64, end: f64, pre: usize, post: usize| {
            if to > from && to <= src.len() && end > start {
                let s = (start * sr).round().max(0.0) as usize;
                // v1.3.1: never allocate beyond the capped track length.
                let l = (((end - start) * sr).round() as usize).min(len.saturating_sub(s));
                if l > 0 {
                    let margins = Margins::crossfade(pre, post);
                    place(&mut out, &plain_clip(src, from, to, s, l, margins, rate));
                }
            }
        };
        match (order.first(), order.last()) {
            (Some(first), Some(last)) => {
                let lead = first.src_start as f64 / sr;
                let skip = (lead - first.start).max(0.0);
                let from = (skip * sr) as usize;
                gap(from, first.src_start, (first.start - lead).max(0.0), first.start, 0, before[0]);
                let tail = src.len().saturating_sub(last.src_end) as f64 / sr;
                let end = (last.end() + tail).min(len as f64 / sr);
                gap(last.src_end, src.len(), last.end(), end, after[order.len() - 1], 0);
            }
            _ => gap(0, src.len(), 0.0, src.len() as f64 / sr, 0, 0),
        }
        for (i, w) in order.windows(2).enumerate() {
            gap(w[0].src_end, w[1].src_start, w[0].end(), w[1].start, after[i], before[i + 1]);
        }
        let mut lattice = Vec::new();
        for (i, n) in order.iter().enumerate() {
            if monitor.cancelled() {
                return None;
            }
            monitor.advance(1);
            let prev = i.checked_sub(1).map(|j| order[j]).filter(|p| p.live());
            let next = order.get(i + 1).copied().filter(|p| p.live());
            let margins = Margins::crossfade(before[i], after[i]);
            let clip = cache.clip(track, n, prev, next, margins, &mut lattice, made);
            place(&mut out, &clip);
        }
    }
    let ramp = rate as usize / 100;
    for n in track.notes.iter().filter(|n| n.pasted) {
        if monitor.cancelled() {
            return None;
        }
        monitor.advance(1);
        let margins = Margins::crossfade(ramp, ramp);
        let mut clip = cache.clip(track, n, None, None, margins, &mut Vec::new(), made);
        // v1.3.1: a copy of audio at the very start or end of the file has no
        // margin to fade over, and started or stopped with a click.
        clip.ramp_in = clip.ramp_in.max(ramp / 2);
        clip.ramp_out = clip.ramp_out.max(ramp / 2);
        place(&mut out, &clip);
    }
    Some(apply_sound(track, out, rate, a4))
}

pub fn audible(project: &Project, index: usize) -> bool {
    let any_solo = project.tracks.iter().any(|t| t.solo);
    project.tracks.get(index).is_some_and(|t| !t.mute && (!any_solo || t.solo))
}

/// Mono mix of all audible tracks.
pub fn mix(project: &Project) -> Vec<f32> {
    mix_with(project, &Monitor::default()).unwrap_or_default()
}

/// `mix` that reports progress and returns `None` when cancelled (v1.1.0).
pub fn mix_with(project: &Project, monitor: &Monitor) -> Option<Vec<f32>> {
    mix_cached(project, monitor, &mut RenderCache::default())
}

/// `mix_with` that only redoes what changed since the last call (v1.4.0).
pub fn mix_cached(project: &Project, monitor: &Monitor, cache: &mut RenderCache) -> Option<Vec<f32>> {
    // v1.3.1: muted tracks are not rendered, so they are not counted either.
    let total = (0..project.tracks.len()).filter(|i| audible(project, *i));
    monitor.stage("Rendering", total.map(|i| project.tracks[i].notes.len()).sum());
    let mut out: Vec<f32> = Vec::new();
    for (i, t) in project.tracks.iter().enumerate() {
        if !audible(project, i) {
            continue;
        }
        let r = cache.track(t, project.sample_rate, project.a4, monitor)?;
        if r.len() > out.len() {
            out.resize(r.len(), 0.0);
        }
        let g = db(t.gain_db);
        for (o, v) in out.iter_mut().zip(r.iter()) {
            *o += v * g;
        }
    }
    (!monitor.cancelled()).then_some(out)
}

/// Metronome click track aligned to the tempo map.
pub fn click(project: &Project, buffer: &mut [f32]) {
    let sr = f64::from(project.sample_rate);
    for beat in 0i64.. {
        let at = (project.tempo.beat_to_seconds(beat as f64) * sr) as usize;
        if at >= buffer.len() {
            break;
        }
        let hz = if project.tempo.bar_at(beat).1 == beat { 1760.0 } else { 880.0 };
        for i in 0..(sr * 0.03) as usize {
            let Some(v) = buffer.get_mut(at + i) else { break };
            let env = (-(i as f64) / (sr * 0.006)).exp();
            *v += (0.35 * env * (2.0 * std::f64::consts::PI * hz * i as f64 / sr).sin()) as f32;
        }
    }
}
