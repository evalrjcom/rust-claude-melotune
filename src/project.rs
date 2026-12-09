//! Project files (`.mtp`): a line-based text format. Audio is referenced by
//! path and re-analysed on load; only the edits are stored.

use crate::model::{resample_to, Algorithm, Handle, Note, Project, MAX_HANDLES, MAX_NOTES, MAX_TRACKS};
use crate::music::{Chord, ChordQuality, Scale, ScaleKind, TempoMap, TempoPoint, Tuning};
use crate::progress::Monitor;
use crate::wav;
use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};

const MAGIC: &str = "MELOTUNE 1";
// v1.3.1: room for MAX_NOTES notes; 16 MiB could be too small for them.
const MAX_PROJECT_BYTES: u64 = 64 * 1024 * 1024;

/// Writes through an exclusively-created temporary file, then renames over the
/// destination. The destination is untouched if anything fails.
pub fn atomic_write(path: &Path, write: impl FnOnce(&mut File) -> io::Result<()>) -> io::Result<()> {
    let name =
        path.file_name().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing file name"))?;
    let mut tmp_name = std::ffi::OsString::from(".");
    tmp_name.push(name);
    let nanos = std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_nanos());
    tmp_name.push(format!(".{}-{nanos}.tmp", std::process::id()));
    let tmp = path.with_file_name(tmp_name);
    // `create_new` refuses to follow a pre-planted symlink.
    let mut file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    let result = write(&mut file).and_then(|()| file.sync_all());
    drop(file);
    let result = result.and_then(|()| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn bad(line: usize, what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("line {line}: {what}"))
}

fn one_line(s: &str) -> String {
    s.replace(['\n', '\r'], " ")
}

/// True when `path` names the file a track was loaded from.
pub fn is_source(project: &Project, path: &Path) -> bool {
    let Ok(target) = fs::canonicalize(path) else { return false };
    project
        .tracks
        .iter()
        .filter_map(|t| t.path.as_deref())
        .any(|p| fs::canonicalize(p).is_ok_and(|p| p == target))
}

/// Refuses to write an output file over a recording the project depends on.
// v1.0.1: saving a project or MIDI file as `vocal.wav` destroyed the take.
pub fn guard_source(project: &Project, path: &Path) -> io::Result<()> {
    if is_source(project, path) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "that file is the audio source of a track; choose a different name",
        ));
    }
    Ok(())
}

/// Saves the project. Tracks that have no source file, or whose file has gone,
/// get one written next to the project first.
pub fn save(project: &mut Project, path: &Path) -> io::Result<()> {
    guard_source(project, path)?;
    // v1.3.1: never write a project that the loader would refuse to open.
    if project.tracks.iter().map(|t| t.notes.len()).sum::<usize>() > MAX_NOTES {
        return Err(io::Error::other(format!(
            "more than {MAX_NOTES} notes; delete pasted copies or remove a track"
        )));
    }
    let dir = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("project").to_string();
    for (i, t) in project.tracks.iter_mut().enumerate() {
        // v1.0.1: a moved or deleted source used to make saving impossible.
        // The audio is still in memory, so write a fresh copy of it.
        if t.path.as_ref().is_none_or(|p| !p.is_file()) {
            // Never overwrite an existing recording.
            let mut n = 0;
            let target = loop {
                let candidate = dir.join(format!("{stem}_track{}_{n}.wav", i + 1));
                if !candidate.exists() {
                    break candidate;
                }
                n += 1;
            };
            wav::write(&target, &t.audio, wav::Depth::Float32)?;
            t.path = Some(target);
        }
    }
    let base = fs::canonicalize(&dir)?;
    let mut s = String::new();
    let _ = writeln!(s, "{MAGIC}");
    let _ = writeln!(s, "rate {}", project.sample_rate);
    let _ = writeln!(s, "a4 {}", project.a4);
    let sc = project.scale;
    let kind = ScaleKind::ALL.iter().position(|k| *k == sc.kind).unwrap_or(0);
    let tuning = Tuning::ALL.iter().position(|k| *k == sc.tuning).unwrap_or(0);
    let _ = writeln!(s, "scale {} {kind} {tuning}", sc.root);
    // Kept even while a preset is selected, so "Custom" brings it back.
    let plain = Scale::default();
    if sc.kind == ScaleKind::Custom || (sc.degrees, sc.offsets) != (plain.degrees, plain.offsets) {
        let _ = write!(s, "custom {}", sc.degrees);
        for c in sc.offsets {
            let _ = write!(s, " {c}");
        }
        s.push('\n');
    }
    let signatures = project.tempo.signatures();
    let _ = writeln!(s, "meter {}", signatures[0].1);
    for (beat, beats) in &signatures[1..] {
        let _ = writeln!(s, "signature {beat} {beats}");
    }
    if project.tempo.offset() != 0.0 {
        let _ = writeln!(s, "offset {}", project.tempo.offset());
    }
    for p in project.tempo.points() {
        let _ = writeln!(s, "tempo {} {} {}", p.beat, p.bpm, u8::from(p.ramp));
    }
    for c in &project.chords {
        let q = ChordQuality::ALL.iter().position(|q| *q == c.quality).unwrap_or(0);
        let _ = writeln!(s, "chord {} {} {q}", c.time, c.root);
    }
    for t in &project.tracks {
        let source = t.path.as_deref().ok_or_else(|| bad(0, "track without source"))?;
        let source = fs::canonicalize(source)?;
        let stored = source.strip_prefix(&base).unwrap_or(&source);
        let stored = stored
            .to_str()
            .filter(|p| !p.contains(['\n', '\r']))
            .ok_or_else(|| bad(0, "audio path is not storable text"))?;
        let alg = Algorithm::ALL.iter().position(|a| *a == t.algorithm).unwrap_or(0);
        let _ = writeln!(
            s,
            "track {alg} {} {} {} {} {}",
            t.gain_db,
            u8::from(t.mute),
            u8::from(t.solo),
            u8::from(t.visible),
            t.analysis.a4
        );
        let _ = writeln!(s, "name {}", one_line(&t.name));
        let _ = writeln!(s, "file {stored}");
        let _ = write!(s, "sound {}", t.sound.tilt_db);
        for h in t.sound.harmonics_db {
            let _ = write!(s, " {h}");
        }
        s.push('\n');
        for n in &t.notes {
            let voice = n.voice.map_or(-1, |v| v as i64);
            let _ = writeln!(
                s,
                "note {} {} {} {voice} {} {} {} {} {} {} {} {} {} {} {} {} {} {}",
                n.id,
                n.src_start,
                n.src_end,
                n.pitch_orig,
                n.rms,
                n.start,
                n.length,
                n.pitch,
                n.modulation,
                n.drift,
                n.transition,
                n.formant,
                n.gain_db,
                n.fade_in,
                n.fade_out,
                n.sibilant_db,
                u8::from(n.muted),
            );
            if n.attack != 0.0 {
                let _ = writeln!(s, "attack {}", n.attack);
            }
            // v1.3.0: written only when used, so plain projects stay readable
            // by earlier versions.
            if !n.handles.is_empty() {
                s.push_str("handles");
                for h in &n.handles {
                    let _ = write!(s, " {} {}", h.src, h.out);
                }
                s.push('\n');
            }
            if n.level_glide != 0.0 || n.formant_glide != 0.0 {
                let _ = writeln!(s, "glides {} {}", n.level_glide, n.formant_glide);
            }
            if n.pasted || n.deleted {
                let _ = writeln!(s, "flags {} {}", u8::from(n.pasted), u8::from(n.deleted));
            }
        }
        let _ = writeln!(s, "end");
    }
    atomic_write(path, |f| f.write_all(s.as_bytes()))
}

fn num<'a, T: std::str::FromStr>(it: &mut impl Iterator<Item = &'a str>, line: usize) -> io::Result<T> {
    it.next().and_then(|v| v.parse().ok()).ok_or_else(|| bad(line, "bad or missing number"))
}

pub fn load(path: &Path) -> io::Result<Project> {
    load_with(path, &Monitor::default())
}

/// `load` that reports progress and can be cancelled (v1.1.0).
pub fn load_with(path: &Path, monitor: &Monitor) -> io::Result<Project> {
    let mut text = String::new();
    File::open(path)?.take(MAX_PROJECT_BYTES + 1).read_to_string(&mut text)?;
    if text.len() as u64 > MAX_PROJECT_BYTES {
        return Err(bad(0, "project file too large"));
    }
    let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let mut lines = text.lines().enumerate().map(|(i, l)| (i + 1, l));
    if lines.next().map(|l| l.1) != Some(MAGIC) {
        return Err(bad(1, "not a MeloTune project"));
    }
    let mut p = Project::default();
    p.tempo = TempoMap::constant(120.0);
    let mut note_total = 0usize;
    let mut max_id = 0u64;
    while let Some((ln, line)) = lines.next() {
        let (key, rest) = line.split_once(' ').unwrap_or((line, ""));
        let mut it = rest.split_ascii_whitespace();
        match key {
            "rate" => {
                // v1.0.1: note positions of earlier tracks depend on the rate.
                if !p.tracks.is_empty() {
                    return Err(bad(ln, "rate must come before the tracks"));
                }
                p.sample_rate = num::<u32>(&mut it, ln)?.clamp(8_000, 384_000);
            }
            "a4" => {
                let a: f32 = num(&mut it, ln)?;
                p.a4 = if a.is_finite() { a.clamp(380.0, 500.0) } else { 440.0 };
            }
            "scale" => {
                p.scale.root = num::<u8>(&mut it, ln)? % 12;
                p.scale.kind =
                    *ScaleKind::ALL.get(num::<usize>(&mut it, ln)?).ok_or_else(|| bad(ln, "scale"))?;
                p.scale.tuning =
                    *Tuning::ALL.get(num::<usize>(&mut it, ln)?).ok_or_else(|| bad(ln, "tuning"))?;
            }
            "custom" => {
                p.scale.degrees = num::<u16>(&mut it, ln)? & 0x0FFF;
                for c in &mut p.scale.offsets {
                    let v: f32 = num(&mut it, ln)?;
                    *c = if v.is_finite() { v.clamp(-100.0, 100.0) } else { 0.0 };
                }
            }
            "meter" => p.tempo.set_signature(0, num(&mut it, ln)?),
            "signature" => {
                if p.tempo.signatures().len() > 1000 {
                    return Err(bad(ln, "too many time signatures"));
                }
                let beat = num(&mut it, ln)?;
                p.tempo.set_signature(beat, num(&mut it, ln)?);
            }
            "offset" => p.tempo.set_offset(num(&mut it, ln)?),
            "tempo" => {
                if p.tempo.points().len() > 10_000 {
                    return Err(bad(ln, "too many tempo points"));
                }
                let beat = num(&mut it, ln)?;
                let bpm = num(&mut it, ln)?;
                let ramp = num::<u8>(&mut it, ln)? != 0;
                p.tempo.set(TempoPoint { beat, bpm, ramp });
            }
            "chord" => {
                if p.chords.len() >= 10_000 {
                    return Err(bad(ln, "too many chords"));
                }
                let time: f64 = num(&mut it, ln)?;
                let root = num::<u8>(&mut it, ln)? % 12;
                let quality =
                    *ChordQuality::ALL.get(num::<usize>(&mut it, ln)?).ok_or_else(|| bad(ln, "chord"))?;
                if time.is_finite() {
                    p.chords.push(Chord { time: time.max(0.0), root, quality });
                }
            }
            "track" => {
                if p.tracks.len() >= MAX_TRACKS {
                    return Err(bad(ln, "too many tracks"));
                }
                let alg =
                    *Algorithm::ALL.get(num::<usize>(&mut it, ln)?).ok_or_else(|| bad(ln, "algorithm"))?;
                let gain: f32 = num(&mut it, ln)?;
                let mute = num::<u8>(&mut it, ln)? != 0;
                let solo = num::<u8>(&mut it, ln)? != 0;
                let visible = num::<u8>(&mut it, ln)? != 0;
                let analysis_a4: f32 = num(&mut it, ln)?;
                if !(300.0..=600.0).contains(&analysis_a4) {
                    return Err(bad(ln, "reference pitch out of range"));
                }
                let mut field = |prefix: &str| -> io::Result<(usize, String)> {
                    let (n, l) = lines.next().ok_or_else(|| bad(ln, "truncated track"))?;
                    l.strip_prefix(prefix)
                        .map(|v| (n, v.to_string()))
                        .ok_or_else(|| bad(n, "unexpected field"))
                };
                let name = field("name ")?.1;
                let file = PathBuf::from(field("file ")?.1);
                let (sl, sound) = field("sound ")?;
                // Network paths could leak credentials just by being opened.
                if matches!(file.components().next(), Some(Component::Prefix(pre))
                    if !matches!(pre.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)))
                {
                    return Err(bad(ln, "network or device paths are not allowed"));
                }
                let full = if file.is_absolute() { file } else { dir.join(file) };
                let mut audio = wav::read(&full)?;
                // Note positions are in project-rate samples, whichever track is first.
                resample_to(&mut audio, p.sample_rate, monitor).map_err(|e| bad(ln, &e))?;
                let project_a4 = std::mem::replace(&mut p.a4, analysis_a4);
                let added = p.add_track_with(&name, Some(full), audio, alg, monitor);
                p.a4 = project_a4;
                let index = added.map_err(|e| bad(ln, &e))?;
                let voices = p.tracks[index].analysis.voices.len();
                let samples = p.tracks[index].audio.samples.len();
                let voice_ranges: Vec<(usize, usize)> = p.tracks[index]
                    .analysis
                    .voices
                    .iter()
                    .map(|v| (v.offset, v.offset + v.audio.len()))
                    .collect();
                let mut sit = sound.split_ascii_whitespace();
                let t = &mut p.tracks[index];
                t.gain_db = if gain.is_finite() { gain.clamp(-60.0, 24.0) } else { 0.0 };
                (t.mute, t.solo, t.visible) = (mute, solo, visible);
                let tilt: f32 = num(&mut sit, sl)?;
                t.sound.tilt_db = if tilt.is_finite() { tilt.clamp(-12.0, 12.0) } else { 0.0 };
                for h in &mut t.sound.harmonics_db {
                    let v: f32 = num(&mut sit, sl)?;
                    *h = if v.is_finite() { v.clamp(-60.0, 24.0) } else { 0.0 };
                }
                let mut notes: Vec<Note> = Vec::new();
                loop {
                    let (n, l) = lines.next().ok_or_else(|| bad(ln, "missing end"))?;
                    if l == "end" {
                        break;
                    }
                    let (k, r) = l.split_once(' ').ok_or_else(|| bad(n, "bad line"))?;
                    let mut it = r.split_ascii_whitespace();
                    if matches!(k, "attack" | "handles" | "glides" | "flags") {
                        let last = notes.last_mut().ok_or_else(|| bad(n, "setting without note"))?;
                        match k {
                            "attack" => last.attack = num(&mut it, n)?,
                            "glides" => {
                                last.level_glide = num(&mut it, n)?;
                                last.formant_glide = num(&mut it, n)?;
                            }
                            "flags" => {
                                last.pasted = num::<u8>(&mut it, n)? != 0;
                                last.deleted = num::<u8>(&mut it, n)? != 0;
                            }
                            _ => {
                                last.handles.clear();
                                let mut values = it.by_ref().peekable();
                                while values.peek().is_some() {
                                    if last.handles.len() >= MAX_HANDLES {
                                        return Err(bad(n, "too many time handles"));
                                    }
                                    let src = num(&mut values, n)?;
                                    let out = num(&mut values, n)?;
                                    last.handles.push(Handle { src, out });
                                }
                            }
                        }
                        last.sanitize();
                        continue;
                    }
                    if k != "note" {
                        return Err(bad(n, "unexpected line"));
                    }
                    note_total += 1;
                    if note_total > MAX_NOTES {
                        return Err(bad(n, "too many notes"));
                    }
                    let id: u64 = num(&mut it, n)?;
                    let src_start: usize = num(&mut it, n)?;
                    let src_end: usize = num(&mut it, n)?;
                    let voice: i64 = num(&mut it, n)?;
                    if id == 0 || id > u64::MAX / 2 || src_start >= src_end || src_end > samples {
                        return Err(bad(n, "note out of range (has the audio file changed?)"));
                    }
                    let voice = usize::try_from(voice).ok();
                    let poly = alg == Algorithm::Polyphonic;
                    if poly != voice.is_some() || voice.is_some_and(|v| v >= voices) {
                        return Err(bad(n, "voice mismatch (has the audio file changed?)"));
                    }
                    if voice.is_some_and(|v| src_start < voice_ranges[v].0 || src_end > voice_ranges[v].1) {
                        return Err(bad(n, "note outside its voice"));
                    }
                    let mut note = Note::detected(id, src_start, src_end, t.audio.sample_rate, 60.0, 0.0);
                    note.voice = voice;
                    note.pitch_orig = num(&mut it, n)?;
                    note.rms = num(&mut it, n)?;
                    note.start = num(&mut it, n)?;
                    note.length = num(&mut it, n)?;
                    note.pitch = num(&mut it, n)?;
                    note.modulation = num(&mut it, n)?;
                    note.drift = num(&mut it, n)?;
                    note.transition = num(&mut it, n)?;
                    note.formant = num(&mut it, n)?;
                    note.gain_db = num(&mut it, n)?;
                    note.fade_in = num(&mut it, n)?;
                    note.fade_out = num(&mut it, n)?;
                    note.sibilant_db = num(&mut it, n)?;
                    note.muted = num::<u8>(&mut it, n)? != 0;
                    note.sanitize();
                    max_id = max_id.max(id);
                    notes.push(note);
                }
                p.tracks[index].notes = notes;
            }
            "" => {}
            _ => return Err(bad(ln, "unknown key")),
        }
    }
    // v1.0.1: Chord Grid snapping assumes time order; a hand-edited file may not.
    p.chords.sort_by(|a, b| a.time.total_cmp(&b.time));
    // Ids must stay unique so selection and editing target one note.
    let mut seen = std::collections::HashSet::new();
    if !p.tracks.iter().flat_map(|t| &t.notes).all(|n| seen.insert(n.id)) {
        return Err(bad(0, "duplicate note id"));
    }
    p.reserve_ids(max_id);
    Ok(p)
}
