//! MeloTune v1.0.0 - note-based pitch and time editor (Rust + FLTK).
//! File: src/melotune_v1.0.0.rs
//!
//! Usage: melotune [project.mtp | audio.wav ...]   open the editor
//!        melotune --help                          headless commands
//!
//! Changelog: see CHANGELOG.md.
//!   1.0.0  First release.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod ui;

use melotune::analysis;
use melotune::macros::{self, Snap};
use melotune::model::{Algorithm, Project};
use melotune::music::{ScaleKind, NOTE_NAMES};
use melotune::{midi, render, wav, VERSION};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const HELP: &str = "MeloTune v1.0.0
  melotune [project.mtp | audio.wav ...]   open the editor
  melotune --demo                          open the built-in demo session
  melotune analyze <in.wav> [--alg NAME]   list detected notes
  melotune tune <in.wav> <out.wav> [--key C:major] [--center 100] [--drift 50]
  melotune midi <in.wav> <out.mid> [--alg NAME]
  melotune --version
NAME: melodic | polyphonic | percussive | percussive-pitched | universal";

fn option<'a>(args: &'a [String], name: &str) -> Result<Option<&'a str>, String> {
    match args.iter().position(|a| a == name) {
        Some(i) => args.get(i + 1).map(|v| Some(v.as_str())).ok_or(format!("{name} needs a value")),
        None => Ok(None),
    }
}

fn algorithm(args: &[String]) -> Result<Algorithm, String> {
    let name = option(args, "--alg")?.unwrap_or("melodic");
    Algorithm::ALL
        .into_iter()
        .find(|a| a.name().to_lowercase().replace(' ', "-") == name.to_lowercase())
        .ok_or(format!("unknown algorithm '{name}'"))
}

fn percent(args: &[String], name: &str, default: f32) -> Result<f32, String> {
    match option(args, name)? {
        Some(v) => v.parse::<f32>().map(|p| p / 100.0).map_err(|_| format!("{name}: not a number")),
        None => Ok(default / 100.0),
    }
}

fn refuse_overwrite(input: &str, output: &str) -> Result<(), String> {
    match (std::fs::canonicalize(input), std::fs::canonicalize(output)) {
        (Ok(a), Ok(b)) if a == b => Err("output would overwrite the input file".into()),
        _ => Ok(()),
    }
}

fn load(path: &str, alg: Algorithm) -> Result<Project, String> {
    let audio = wav::read(Path::new(path)).map_err(|e| format!("{path}: {e}"))?;
    let mut p = Project::default();
    p.add_track("audio", Some(PathBuf::from(path)), audio, alg)?;
    Ok(p)
}

fn command(args: &[String]) -> Result<(), String> {
    match args[0].as_str() {
        "analyze" => {
            let input = args.get(1).ok_or("analyze needs an input file")?;
            let p = load(input, algorithm(args)?)?;
            println!("{:>9} {:>9} {:>6} {:>7}", "start", "length", "note", "cents");
            for n in &p.tracks[0].notes {
                println!(
                    "{:9.3} {:9.3} {:>6} {:+7.0}",
                    n.start,
                    n.length,
                    melotune::music::note_name(n.pitch),
                    (n.pitch - n.pitch.round()) * 100.0
                );
            }
            if let Some(bpm) = analysis::detect_tempo(&p.tracks[0].audio) {
                println!("tempo: {bpm} BPM");
            }
        }
        "tune" => {
            let (input, output) = match (args.get(1), args.get(2)) {
                (Some(i), Some(o)) => (i, o),
                _ => return Err("tune needs <in.wav> <out.wav>".into()),
            };
            refuse_overwrite(input, output)?;
            let mut p = load(input, Algorithm::Melodic)?;
            let snap = match option(args, "--key")? {
                Some(key) => {
                    let (root, kind) = key.split_once(':').unwrap_or((key, "major"));
                    p.scale.root = NOTE_NAMES
                        .iter()
                        .position(|n| n.eq_ignore_ascii_case(root))
                        .ok_or(format!("unknown root '{root}'"))? as u8;
                    p.scale.kind = ScaleKind::ALL
                        .into_iter()
                        .find(|k| k.name().to_lowercase().replace(' ', "-") == kind.to_lowercase())
                        .ok_or(format!("unknown scale '{kind}'"))?;
                    Snap::Scale
                }
                None => Snap::Chromatic,
            };
            let ids: Vec<u64> = p.tracks[0].notes.iter().map(|n| n.id).collect();
            let (center, drift) = (percent(args, "--center", 100.0)?, percent(args, "--drift", 50.0)?);
            macros::correct_pitch(&mut p, &ids, center, drift, snap);
            let out = wav::Audio { sample_rate: p.sample_rate, samples: render::mix(&p) };
            wav::write(Path::new(output), &out, wav::Depth::Pcm24).map_err(|e| format!("{output}: {e}"))?;
            println!("tuned {} notes -> {output}", ids.len());
        }
        "midi" => {
            let (input, output) = match (args.get(1), args.get(2)) {
                (Some(i), Some(o)) => (i, o),
                _ => return Err("midi needs <in.wav> <out.mid>".into()),
            };
            refuse_overwrite(input, output)?;
            let mut p = load(input, algorithm(args)?)?;
            if let Some(bpm) = analysis::detect_tempo(&p.tracks[0].audio) {
                p.tempo = melotune::music::TempoMap::constant(bpm);
            }
            midi::export(&p, Path::new(output)).map_err(|e| format!("{output}: {e}"))?;
            println!("{} notes -> {output}", p.tracks[0].notes.len());
        }
        other => return Err(format!("unknown command '{other}'\n{HELP}")),
    }
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    match args.first().map(String::as_str) {
        Some("--version") => println!("MeloTune v{VERSION}"),
        Some("--help" | "-h") => println!("{HELP}"),
        Some("analyze" | "tune" | "midi") => {
            if let Err(e) = command(&args) {
                eprintln!("melotune: {e}");
                return ExitCode::FAILURE;
            }
        }
        _ => {
            let demo = args.iter().any(|a| a == "--demo");
            let files = std::env::args_os().skip(1).filter(|a| a != "--demo").map(PathBuf::from).collect();
            if let Err(e) = ui::run(files, demo) {
                eprintln!("melotune: {e}");
                return ExitCode::FAILURE;
            }
        }
    }
    ExitCode::SUCCESS
}
