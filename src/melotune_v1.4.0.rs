//! MeloTune v1.4.0 - note-based pitch and time editor (Rust + FLTK).
//! File: src/melotune_v1.4.0.rs
//!
//! Usage: melotune [project.mtp | audio.wav ...]   open the editor
//!        melotune --help                          headless commands
//!
//! Changelog: see CHANGELOG.md.
//!   1.4.0  Live playback of edits, render cache, cents shift, live take view.
//!   1.3.0  Time handles, copy/paste, custom scales, Auto Stretch, shortcuts, macOS.
//!   1.3.1  Audit fixes: release tails, tempo assignment, MIDI timing, save limits.
//!   1.2.3  Clean pitch correction: grains stay in step with the waveform.
//!   1.2.2  Space plays after using a menu or button.
//!   1.2.1  Windows recording asks for a larger capture buffer.
//!   1.2.0  Microphone and audio interface selection, level meter, device checks.
//!   1.1.0  Multi-core analysis, progress and Cancel, autosave and recovery.
//!   1.0.1  Audit fixes: source files are never overwritten, safer CLI parsing.
//!   1.0.0  First release.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod ui;

use melotune::analysis;
use melotune::macros::{self, Snap};
use melotune::model::{Algorithm, Project};
use melotune::music::{ScaleKind, NOTE_NAMES};
use melotune::{midi, render, wav, VERSION};
use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const HELP: &str = "MeloTune v1.4.0
  melotune [project.mtp | audio.wav ...]   open the editor
  melotune --demo                          open the built-in demo session
  melotune analyze <in.wav> [--alg NAME]   list detected notes
  melotune tune <in.wav> <out.wav> [--key C:major] [--center 100] [--drift 50]
                [--tolerance 0] [--shift 0]   (cents)
  melotune midi <in.wav> <out.mid> [--alg NAME]
  melotune --version
NAME: melodic | polyphonic | percussive | percussive-pitched | universal";

// v1.0.1: arguments are split into paths and known options. Options may now
// come anywhere, misspelt ones are rejected, and paths need not be UTF-8.
struct Args {
    files: Vec<PathBuf>,
    options: Vec<(String, String)>,
}

impl Args {
    fn parse(raw: &[OsString], known: &[&str]) -> Result<Args, String> {
        let mut args = Args { files: Vec::new(), options: Vec::new() };
        let mut it = raw.iter();
        while let Some(a) = it.next() {
            match a.to_str().filter(|a| a.starts_with("--")) {
                Some(name) if known.contains(&name) => {
                    let value = it.next().and_then(|v| v.to_str()).filter(|v| !v.starts_with("--"));
                    let value = value.ok_or(format!("{name} needs a value"))?;
                    args.options.push((name.to_string(), value.to_string()));
                }
                Some(name) => return Err(format!("unknown option '{name}'")),
                None => args.files.push(PathBuf::from(a)),
            }
        }
        Ok(args)
    }

    fn option(&self, name: &str) -> Option<&str> {
        self.options.iter().rev().find(|o| o.0 == name).map(|o| o.1.as_str())
    }

    fn files<const N: usize>(&self, usage: &str) -> Result<[&Path; N], String> {
        let files: Vec<&Path> = self.files.iter().map(PathBuf::as_path).collect();
        files.try_into().map_err(|_| format!("expected {usage}"))
    }

    fn algorithm(&self) -> Result<Algorithm, String> {
        let name = self.option("--alg").unwrap_or("melodic");
        Algorithm::ALL
            .into_iter()
            .find(|a| a.name().to_lowercase().replace(' ', "-") == name.to_lowercase())
            .ok_or(format!("unknown algorithm '{name}'"))
    }

    fn percent(&self, name: &str, default: f32) -> Result<f32, String> {
        let v = match self.option(name) {
            Some(v) => v.parse::<f32>().map_err(|_| format!("{name}: not a number"))?,
            None => default,
        };
        // v1.0.1: "nan" or 500 used to be accepted and silently clamped.
        if !(0.0..=100.0).contains(&v) {
            return Err(format!("{name} must be between 0 and 100"));
        }
        Ok(v / 100.0)
    }
}

fn refuse_overwrite(input: &Path, output: &Path) -> Result<(), String> {
    match (std::fs::canonicalize(input), std::fs::canonicalize(output)) {
        (Ok(a), Ok(b)) if a == b => Err("output would overwrite the input file".into()),
        _ => Ok(()),
    }
}

fn load(path: &Path, alg: Algorithm) -> Result<Project, String> {
    let audio = wav::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut p = Project::default();
    p.add_track("audio", Some(path.to_path_buf()), audio, alg)?;
    Ok(p)
}

// v1.0.1: `println!` panicked when the reader closed the pipe (`| head`).
fn emit(line: std::fmt::Arguments) -> Result<(), String> {
    match writeln!(std::io::stdout(), "{line}") {
        Err(e) if e.kind() != std::io::ErrorKind::BrokenPipe => Err(e.to_string()),
        _ => Ok(()),
    }
}

fn command(name: &str, raw: &[OsString]) -> Result<(), String> {
    match name {
        "analyze" => {
            let args = Args::parse(raw, &["--alg"])?;
            let [input] = args.files("analyze <in.wav>")?;
            let p = load(input, args.algorithm()?)?;
            emit(format_args!("{:>9} {:>9} {:>6} {:>7}", "start", "length", "note", "cents"))?;
            for n in &p.tracks[0].notes {
                emit(format_args!(
                    "{:9.3} {:9.3} {:>6} {:+7.0}",
                    n.start,
                    n.length,
                    melotune::music::note_name(n.pitch),
                    (n.pitch - n.pitch.round()) * 100.0
                ))?;
            }
            if let Some(bpm) = analysis::detect_tempo(&p.tracks[0].audio) {
                emit(format_args!("tempo: {bpm} BPM"))?;
            }
        }
        "tune" => {
            let args = Args::parse(raw, &["--key", "--center", "--drift", "--tolerance", "--shift"])?;
            let [input, output] = args.files("tune <in.wav> <out.wav>")?;
            refuse_overwrite(input, output)?;
            // Check every option before the slow analysis starts.
            let (center, drift) = (args.percent("--center", 100.0)?, args.percent("--drift", 50.0)?);
            let number = |name: &str, limit: f32| -> Result<f32, String> {
                let v = args.option(name).unwrap_or("0").parse::<f32>();
                v.ok().filter(|v| v.abs() <= limit).ok_or(format!("{name} must be within {limit} cents"))
            };
            // v1.4.0
            let (tolerance, shift) = (number("--tolerance", 100.0)?, number("--shift", 2400.0)?);
            let mut p = load(input, Algorithm::Melodic)?;
            let snap = match args.option("--key") {
                Some(key) => {
                    let (root, kind) = key.split_once(':').unwrap_or((key, "major"));
                    p.scale.root = NOTE_NAMES
                        .iter()
                        .position(|n| n.eq_ignore_ascii_case(root))
                        .ok_or(format!("unknown root '{root}'"))? as u8;
                    p.scale.kind = ScaleKind::ALL
                        .into_iter()
                        // A custom scale is defined in the editor, not by name.
                        .filter(|k| *k != ScaleKind::Custom)
                        .find(|k| k.name().to_lowercase().replace(' ', "-") == kind.to_lowercase())
                        .ok_or(format!("unknown scale '{kind}'"))?;
                    Snap::Scale
                }
                None => Snap::Chromatic,
            };
            let ids: Vec<u64> = p.tracks[0].notes.iter().map(|n| n.id).collect();
            let fixed = macros::correct_pitch_beyond(&mut p, &ids, center, drift, snap, tolerance);
            macros::shift_cents(&mut p, &ids, shift);
            let out = wav::Audio { sample_rate: p.sample_rate, samples: render::mix(&p) };
            wav::write(output, &out, wav::Depth::Pcm24).map_err(|e| format!("{}: {e}", output.display()))?;
            emit(format_args!("tuned {fixed} of {} notes -> {}", ids.len(), output.display()))?;
        }
        _ => {
            let args = Args::parse(raw, &["--alg"])?;
            let [input, output] = args.files("midi <in.wav> <out.mid>")?;
            refuse_overwrite(input, output)?;
            let mut p = load(input, args.algorithm()?)?;
            if let Some(bpm) = analysis::detect_tempo(&p.tracks[0].audio) {
                p.tempo = melotune::music::TempoMap::constant(bpm);
            }
            midi::export(&p, output).map_err(|e| format!("{}: {e}", output.display()))?;
            emit(format_args!("{} notes -> {}", p.tracks[0].notes.len(), output.display()))?;
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    let raw: Vec<OsString> = std::env::args_os().skip(1).collect();
    let result = match raw.first().and_then(|a| a.to_str()) {
        Some("--version") => emit(format_args!("MeloTune v{VERSION}")),
        Some("--help" | "-h") => emit(format_args!("{HELP}")),
        Some(name @ ("analyze" | "tune" | "midi")) => command(name, &raw[1..]),
        _ => {
            let demo = raw.iter().any(|a| a == "--demo");
            let files = raw.iter().filter(|a| *a != "--demo").map(PathBuf::from).collect();
            ui::run(files, demo)
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            // `eprintln!` can itself panic on a closed stream.
            let _ = writeln!(std::io::stderr(), "melotune: {e}");
            ExitCode::FAILURE
        }
    }
}
