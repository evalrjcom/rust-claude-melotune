//! Non-destructive resynthesis: PSOLA for pitched notes, WSOLA for everything
//! else, then the Sound Editor filter and the track mix.

use crate::analysis::Analysis;
use crate::dsp;
use crate::model::{Algorithm, Note, Project, Track};
use crate::music;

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

    /// f0 at a local sample position, 0 when unvoiced.
    fn hz(&self, pos: f64) -> f32 {
        self.f0.get(self.frame(pos)).copied().unwrap_or(0.0)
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

/// Pitch marks: one per period, aligned to local waveform peaks.
fn pitch_marks(src: &Source, from: usize, to: usize, rate: u32) -> Vec<usize> {
    let unvoiced = (rate as usize / 200).max(16);
    let mut marks = Vec::new();
    let mut pos = from;
    while pos < to {
        marks.push(pos);
        let hz = src.hz(pos as f64);
        if hz <= 0.0 {
            pos += unvoiced;
            continue;
        }
        let period = (rate as f32 / hz).max(8.0) as usize;
        let lo = pos + period * 4 / 5;
        let hi = (pos + period * 6 / 5).min(src.audio.len());
        pos = (lo..hi).max_by(|a, b| src.audio[*a].total_cmp(&src.audio[*b])).unwrap_or(pos + period);
    }
    marks
}

/// TD-PSOLA. `pre`/`post` are extra output samples either side for crossfades.
#[allow(clippy::too_many_arguments)]
fn psola(
    src: &Source,
    start: usize,
    src_len: usize,
    out_len: usize,
    pre: usize,
    post: usize,
    rate: u32,
    a4: f32,
    formant: f32,
    sib_gain: f32,
    target: impl Fn(f64, f64) -> f32,
) -> Vec<f32> {
    let total = pre + out_len + post;
    let mut out = vec![0.0f32; total];
    let mut weight = vec![0.0f32; total];
    let speed = src_len as f64 / out_len.max(1) as f64;
    let margin = rate as usize / 20;
    let from = start.saturating_sub((pre as f64 * speed) as usize + margin);
    let to = (start + src_len + (post as f64 * speed) as usize + margin).min(src.audio.len());
    let marks = pitch_marks(src, from, to, rate);
    if marks.is_empty() {
        return out;
    }
    let unvoiced = (rate as usize / 200).max(16);
    let formant_ratio = f64::from(2f32.powf(formant / 12.0));
    let mut seed = 0x2545_F491u32;
    let mut u = -(pre as f64);
    while u < (out_len + post) as f64 {
        let s = start as f64 + u * speed;
        let idx = marks.partition_point(|m| (*m as f64) < s);
        let nearest = match (idx.checked_sub(1).map(|i| marks[i]), marks.get(idx)) {
            (Some(a), Some(&b)) => {
                if s - a as f64 <= b as f64 - s {
                    a
                } else {
                    b
                }
            }
            (Some(a), None) => a,
            (None, Some(&b)) => b,
            (None, None) => break,
        };
        let hz = src.hz(nearest as f64);
        let (center, half, step, stretch, gain) = if hz > 0.0 {
            let goal = music::midi_to_hz(target(s, u), a4).clamp(30.0, 4000.0);
            let period = f64::from(rate) / f64::from(hz);
            (nearest as f64, period, f64::from(rate) / f64::from(goal), formant_ratio, 1.0)
        } else {
            // Noise keeps its pitch; jitter avoids buzz when stretched.
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let jitter = if (speed - 1.0).abs() > 0.02 {
                f64::from(seed % (unvoiced as u32)) - unvoiced as f64 / 2.0
            } else {
                0.0
            };
            let g = if src.is_sibilant(s) { sib_gain } else { 1.0 };
            (s + jitter, unvoiced as f64, unvoiced as f64, 1.0, g)
        };
        let reach = half / stretch;
        let at = u + pre as f64;
        let first = (at - reach).ceil().max(0.0) as usize;
        let last = ((at + reach).floor().max(0.0) as usize).min(total.saturating_sub(1));
        for i in first..=last {
            let k = i as f64 - at;
            let w = 0.5 + 0.5 * (std::f64::consts::PI * k / reach).cos() as f32;
            out[i] += dsp::sample_at(src.audio, center + k * stretch) * w * gain;
            weight[i] += w;
        }
        u += step.max(4.0);
    }
    for (o, w) in out.iter_mut().zip(&weight) {
        *o /= w.max(1.0);
    }
    out
}

/// A rendered piece placed on the output timeline.
struct Clip {
    start: isize,
    pre: usize,
    post: usize,
    data: Vec<f32>,
}

/// Mixes with linear ramps over `2 * pre/post`, so adjacent unedited clips sum
/// back to the original signal exactly.
fn place(out: &mut [f32], clip: &Clip) {
    let n = clip.data.len();
    let (fin, fout) = (clip.pre * 2, clip.post * 2);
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
    x: usize,
    rate: u32,
) -> Clip {
    let pre = x.min(from).min(start);
    let post = x.min(audio.len().saturating_sub(to));
    let data = if out_len == to - from {
        audio[from - pre..to + post].to_vec()
    } else {
        dsp::wsola(&audio[from - pre..to + post], out_len + pre + post, rate)
    };
    Clip { start: start as isize, pre, post, data }
}

fn note_clip(track: &Track, note: &Note, prev: Option<&Note>, rate: u32, a4: f32, xf: usize) -> Clip {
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
    let out_len =
        if note.timing_edited(rate) { (note.length * sr).round().max(1.0) as usize } else { to - from };
    let src = Source { audio, f0, sibilant, hop: a.hop.max(1) };
    let pre = xf.min(from).min(start);
    let post = xf.min(audio.len() - to);
    let periodic = matches!(track.algorithm, Algorithm::Melodic | Algorithm::Polyphonic);
    let sib_gain = db(note.sibilant_db);

    let mut clip = if periodic && note.pitch_edited() {
        let curve = target_curve(a, note, rate, a4);
        let first = from / src.hop;
        let glide = f64::from(note.transition) * sr;
        let from_pitch = prev.filter(|p| note.start - p.end() < 0.1).map(|p| p.pitch);
        let target = |s: f64, u: f64| {
            let i = ((s / src.hop as f64).round().max(0.0) as usize).saturating_sub(first);
            let mut p = curve.get(i.min(curve.len().saturating_sub(1))).copied().unwrap_or(note.pitch);
            if let Some(prev) = from_pitch {
                if glide > 0.0 && u < glide {
                    let t = (u / glide).clamp(0.0, 1.0) as f32;
                    p = prev + (p - prev) * t * t * (3.0 - 2.0 * t);
                }
            }
            p
        };
        let mut data =
            psola(&src, from, to - from, out_len, pre, post, rate, a4, note.formant, sib_gain, target);
        // Overlapping grains partly cancel on large shifts; restore the note's level.
        let rms = |x: &[f32]| (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt();
        let (want, got) = (rms(&audio[from..to]), rms(&data[pre..pre + out_len]));
        if got > 1e-6 && note.sibilant_db.abs() < 1e-4 {
            let makeup = (want / got).clamp(0.5, 2.0);
            data.iter_mut().for_each(|v| *v *= makeup);
        }
        Clip { start: start as isize, pre, post, data }
    } else if !periodic && (note.pitch - note.pitch_orig).abs() > 1e-4 {
        // Stretch by the pitch ratio, then resample back to the wanted length.
        let ratio = f64::from(2f32.powf((note.pitch - note.pitch_orig) / 12.0));
        let want = out_len + pre + post;
        let seg = &audio[from - pre..to + post];
        let stretched = dsp::wsola(seg, ((want as f64 * ratio) as usize).max(1), rate);
        let data = (0..want).map(|i| dsp::sample_at(&stretched, i as f64 * ratio)).collect();
        Clip { start: start as isize, pre, post, data }
    } else {
        let mut c = plain_clip(audio, from, to, start, out_len, xf, rate);
        if note.sibilant_db.abs() > 1e-4 {
            let speed = (to - from) as f64 / out_len.max(1) as f64;
            for (i, v) in c.data.iter_mut().enumerate() {
                if src.is_sibilant(from as f64 + (i as f64 - c.pre as f64) * speed) {
                    *v *= sib_gain;
                }
            }
        }
        c
    };

    let gain = if note.muted { 0.0 } else { db(note.gain_db) };
    let fade_in = f64::from(note.fade_in) * sr;
    let fade_out = f64::from(note.fade_out) * sr;
    let attack_tau = sr * 0.02;
    for (i, v) in clip.data.iter_mut().enumerate() {
        let u = i as f64 - clip.pre as f64;
        let mut g = f64::from(gain);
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
    let sr = f64::from(rate);
    let bin_hz = rate as f32 / N as f32;
    let mut cached = (usize::MAX, 0.0f32);
    dsp::stft_filter(&out, N, 512, |center, k| {
        if cached.0 != center {
            // Harmonics follow the lowest note sounding at this frame.
            let t = center as f64 / sr;
            let low = track
                .notes
                .iter()
                .filter(|n| !n.muted && t >= n.start && t < n.end())
                .map(|n| n.pitch)
                .fold(f32::MAX, f32::min);
            cached = (center, if low < f32::MAX { music::midi_to_hz(low, a4) } else { 0.0 });
        }
        let hz = k as f32 * bin_hz;
        let mut gain_db = track.sound.tilt_db * (hz.max(20.0) / 1000.0).log2();
        if cached.1 > 0.0 {
            let h = (hz / cached.1).round() as usize;
            if (1..=track.sound.harmonics_db.len()).contains(&h) {
                gain_db += track.sound.harmonics_db[h - 1];
            }
        }
        db(gain_db.clamp(-60.0, 24.0))
    })
}

/// Renders one track. An unedited track is returned bit-for-bit.
pub fn render_track(track: &Track, rate: u32, a4: f32) -> Vec<f32> {
    let src = &track.audio.samples;
    if track.notes.iter().all(|n| !n.is_edited(rate)) {
        return apply_sound(track, src.clone(), rate, a4);
    }
    let sr = f64::from(rate);
    let len = track.notes.iter().map(|n| (n.end() * sr).ceil() as usize).fold(src.len(), usize::max);
    let xf = rate as usize / 200;
    let mut out = vec![0.0f32; len];
    let poly = track.algorithm == Algorithm::Polyphonic;

    let mut order: Vec<&Note> = track.notes.iter().collect();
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
                for n in parts {
                    // Note positions are absolute; clips read from the voice buffer.
                    place(&mut out, &note_clip(track, n, None, rate, a4, xf));
                }
            }
        }
    } else {
        // Audio between notes (breaths, room tone) follows the notes around it.
        let mut gap = |from: usize, to: usize, start: f64, end: f64| {
            if to > from && to <= src.len() && end > start {
                let s = (start * sr).round().max(0.0) as usize;
                let l = ((end - start) * sr).round() as usize;
                if l > 0 {
                    place(&mut out, &plain_clip(src, from, to, s, l, xf, rate));
                }
            }
        };
        match (order.first(), order.last()) {
            (Some(first), Some(last)) => {
                let lead = first.src_start as f64 / sr;
                let skip = (lead - first.start).max(0.0);
                gap((skip * sr) as usize, first.src_start, (first.start - lead).max(0.0), first.start);
                let tail = src.len().saturating_sub(last.src_end) as f64 / sr;
                gap(last.src_end, src.len(), last.end(), (last.end() + tail).min(len as f64 / sr));
            }
            _ => gap(0, src.len(), 0.0, src.len() as f64 / sr),
        }
        for w in order.windows(2) {
            gap(w[0].src_end, w[1].src_start, w[0].end(), w[1].start);
        }
        for (i, n) in order.iter().enumerate() {
            let prev = i.checked_sub(1).map(|j| order[j]);
            place(&mut out, &note_clip(track, n, prev, rate, a4, xf));
        }
    }
    apply_sound(track, out, rate, a4)
}

pub fn audible(project: &Project, index: usize) -> bool {
    let any_solo = project.tracks.iter().any(|t| t.solo);
    project.tracks.get(index).is_some_and(|t| !t.mute && (!any_solo || t.solo))
}

/// Mono mix of all audible tracks.
pub fn mix(project: &Project) -> Vec<f32> {
    let mut out: Vec<f32> = Vec::new();
    for (i, t) in project.tracks.iter().enumerate() {
        if !audible(project, i) {
            continue;
        }
        let r = render_track(t, project.sample_rate, project.a4);
        if r.len() > out.len() {
            out.resize(r.len(), 0.0);
        }
        let g = db(t.gain_db);
        for (o, v) in out.iter_mut().zip(&r) {
            *o += v * g;
        }
    }
    out
}

/// Metronome click track aligned to the tempo map.
pub fn click(project: &Project, buffer: &mut [f32]) {
    let sr = f64::from(project.sample_rate);
    let bar = i64::from(project.tempo.beats_per_bar.max(1));
    for beat in 0i64.. {
        let at = (project.tempo.beat_to_seconds(beat as f64) * sr) as usize;
        if at >= buffer.len() {
            break;
        }
        let hz = if beat % bar == 0 { 1760.0 } else { 880.0 };
        for i in 0..(sr * 0.03) as usize {
            let Some(v) = buffer.get_mut(at + i) else { break };
            let env = (-(i as f64) / (sr * 0.006)).exp();
            *v += (0.35 * env * (2.0 * std::f64::consts::PI * hz * i as f64 / sr).sin()) as f32;
        }
    }
}
