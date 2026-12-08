//! Built-in synthetic session: a slightly out-of-tune lead, a harmony and drums.

use crate::model::{Algorithm, Project};
use crate::music::{self, ChordQuality};
use crate::wav::Audio;

const RATE: u32 = 44_100;

/// Vowel-like tone: harmonics shaped by two formant peaks, with vibrato and drift.
pub fn voice(buf: &mut [f32], at: f64, len: f64, midi: f32, cents: f32, level: f32) {
    let sr = f64::from(RATE);
    let first = (at * sr) as usize;
    let count = (len * sr) as usize;
    let mut phase = 0.0f64;
    for i in 0..count {
        let Some(out) = buf.get_mut(first + i) else { break };
        let t = i as f64 / sr;
        let vibrato = if t > 0.15 { 0.25 * (2.0 * std::f64::consts::PI * 5.5 * t).sin() } else { 0.0 };
        let drift = f64::from(cents) / 100.0 + 0.12 * (t / len - 0.5);
        let hz = f64::from(music::midi_to_hz((f64::from(midi) + vibrato + drift) as f32, 440.0));
        phase += hz / sr;
        let env = (t / 0.03).min(1.0) * ((len - t) / 0.06).clamp(0.0, 1.0);
        let mut v = 0.0;
        for h in 1..=20 {
            let f = hz * f64::from(h);
            if f > sr * 0.45 {
                break;
            }
            let formant =
                (-((f - 700.0) / 250.0).powi(2)).exp() + 0.5 * (-((f - 1200.0) / 300.0).powi(2)).exp();
            let a = (0.08 + formant) / f64::from(h);
            v += a * (2.0 * std::f64::consts::PI * phase * f64::from(h)).sin();
        }
        *out += (v * env) as f32 * level;
    }
}

fn noise(buf: &mut [f32], at: f64, len: f64, level: f32, decay: f64, seed: &mut u32) {
    let sr = f64::from(RATE);
    let first = (at * sr) as usize;
    let mut prev = 0.0;
    for i in 0..(len * sr) as usize {
        let Some(out) = buf.get_mut(first + i) else { break };
        *seed ^= *seed << 13;
        *seed ^= *seed >> 17;
        *seed ^= *seed << 5;
        let white = (*seed as f32 / u32::MAX as f32) * 2.0 - 1.0;
        let hp = white - prev;
        prev = white;
        *out += hp * level * (-(i as f64) / sr / decay).exp() as f32;
    }
}

pub fn project() -> Project {
    let mut p = Project::default();
    let len = (RATE as usize) * 8;
    let mut seed = 0x1234_5678;

    let mut lead = vec![0.0; len];
    let melody: [(f32, f32, f64, f64); 8] = [
        (60.0, 28.0, 0.25, 0.65),
        (64.0, -34.0, 1.0, 0.7),
        (67.0, 41.0, 2.0, 0.9),
        (65.0, -22.0, 3.05, 0.8),
        (64.0, 36.0, 4.0, 0.9),
        (62.0, -40.0, 5.0, 0.8),
        (59.0, 25.0, 6.0, 0.7),
        (60.0, -18.0, 6.85, 1.0),
    ];
    for (i, (m, c, at, l)) in melody.iter().enumerate() {
        if i % 3 == 1 {
            noise(&mut lead, at - 0.09, 0.09, 0.07, 0.2, &mut seed);
        }
        voice(&mut lead, *at, *l, *m, *c, 0.3 + 0.12 * (i % 3) as f32 / 2.0);
    }

    let mut harmony = vec![0.0; len];
    for (i, root) in [48.0f32, 53.0, 55.0, 48.0].iter().enumerate() {
        for (k, step) in [0.0, 4.0, 7.0].iter().enumerate() {
            voice(&mut harmony, i as f64 * 2.0 + 0.02, 1.9, root + step, 0.0, 0.1 - 0.01 * k as f32);
        }
    }

    let mut drums = vec![0.0; len];
    for beat in 0..16 {
        let at = f64::from(beat) * 0.5 + if beat % 3 == 2 { 0.035 } else { 0.0 };
        noise(&mut drums, at, 0.12, if beat % 4 == 0 { 0.35 } else { 0.18 }, 0.025, &mut seed);
    }

    for (name, samples, alg) in [
        ("Lead Vocal", lead, Algorithm::Melodic),
        ("Harmony", harmony, Algorithm::Polyphonic),
        ("Percussion", drums, Algorithm::Percussive),
    ] {
        // Cannot fail: the demo is far below the track limit.
        let _ = p.add_track(name, None, Audio { sample_rate: RATE, samples }, alg);
    }
    p.scale.kind = music::ScaleKind::Major;
    p.chords = [(0.0, 0u8), (2.0, 5), (4.0, 7), (6.0, 0)]
        .iter()
        .map(|(time, root)| music::Chord { time: *time, root: *root, quality: ChordQuality::Major })
        .collect();
    p
}
