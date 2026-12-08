//! Checks against real recordings. Not run by default because the audio is not
//! part of the repository:
//!
//!   sh tools/fetch_recordings.sh /tmp/recordings
//!   MELOTUNE_RECORDINGS=/tmp/recordings \
//!       cargo test --release --test recordings -- --ignored --nocapture

use melotune::analysis::analyze;
use melotune::model::{Algorithm, Project};
use melotune::render;
use melotune::wav::{self, Audio};
use std::path::PathBuf;
use std::time::Instant;

fn files() -> Vec<PathBuf> {
    let dir = std::env::var_os("MELOTUNE_RECORDINGS").expect("set MELOTUNE_RECORDINGS to a folder of WAVs");
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("wav")))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no WAV files found");
    files
}

fn rms(x: &[f32]) -> f32 {
    (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
}

/// Share of long notes whose pitch moved by 2 semitones (within 35 cents) when
/// the render of a +2 edit is analysed again. A resynthesis quality measure.
fn shift_accuracy(p: &Project, rendered: &[f32]) -> Option<(usize, usize)> {
    let audio = Audio { sample_rate: p.sample_rate, samples: rendered.to_vec() };
    let (_, again) = analyze(&audio, Algorithm::Melodic, p.a4);
    let (mut hit, mut total) = (0, 0);
    for n in p.tracks[0].notes.iter().filter(|n| n.length >= 0.15) {
        let middle = n.start + n.length / 2.0;
        total += 1;
        if let Some(m) = again.iter().find(|m| m.start <= middle && middle < m.end()) {
            hit += usize::from((m.pitch_orig - n.pitch).abs() < 0.35);
        }
    }
    (total > 0).then_some((hit, total))
}

#[test]
#[ignore = "needs recordings; see the file header"]
fn real_recordings() {
    for path in files() {
        let source = wav::read(&path).unwrap();
        let seconds = source.samples.len() as f64 / f64::from(source.sample_rate);
        println!("\n{} ({seconds:.1} s)", path.file_name().unwrap().to_string_lossy());
        for alg in Algorithm::ALL {
            let mut p = Project::default();
            let t = Instant::now();
            p.add_track("t", None, source.clone(), alg).unwrap();
            let analysed = t.elapsed();
            assert_eq!(render::mix(&p), source.samples, "{alg:?}: unedited render must be exact");
            let ids: Vec<u64> = p.tracks[0].notes.iter().map(|n| n.id).collect();

            let mut tiny = p.clone();
            tiny.edit(&ids, |n| n.gain_db = 0.0002);
            let diff =
                render::mix(&tiny).iter().zip(&source.samples).fold(0.0f32, |m, (a, b)| m.max((a - b).abs()));
            assert!(diff < 1e-3, "{alg:?}: inaudible edit changed audio by {diff}");

            let mut shifted = p.clone();
            shifted.edit(&ids, |n| n.pitch += 2.0);
            let t = Instant::now();
            let out = render::mix(&shifted);
            let rendered = t.elapsed();
            assert!(out.iter().all(|v| v.is_finite()), "{alg:?}: non-finite output");
            let level = 20.0 * (rms(&out) / rms(&source.samples).max(1e-9)).max(1e-9).log10();
            let accuracy = match (alg, shift_accuracy(&shifted, &out)) {
                (Algorithm::Melodic, Some((hit, total))) => format!(", +2 st verified {hit}/{total}"),
                _ => String::new(),
            };
            println!(
                "  {:18} {:4} notes, analyse {analysed:>8.2?}, render {rendered:>8.2?}, level {level:+.1} dB{accuracy}",
                alg.name(),
                ids.len()
            );
        }
    }
}
