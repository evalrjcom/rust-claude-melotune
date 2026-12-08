//! Project data model, note editing operations and undo history.

use crate::analysis::{self, Analysis};
use crate::music::{Chord, Scale, TempoMap};
use crate::progress::Monitor;
use crate::wav::Audio;
use std::path::PathBuf;
use std::sync::Arc;

pub const MAX_TRACKS: usize = 64;
pub const HARMONICS: usize = 16;
/// Error text of a cancelled operation.
pub const CANCELLED: &str = "cancelled";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Algorithm {
    Melodic,
    Polyphonic,
    Percussive,
    PercussivePitched,
    Universal,
}

impl Algorithm {
    pub const ALL: [Algorithm; 5] = [
        Algorithm::Melodic,
        Algorithm::Polyphonic,
        Algorithm::Percussive,
        Algorithm::PercussivePitched,
        Algorithm::Universal,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Algorithm::Melodic => "Melodic",
            Algorithm::Polyphonic => "Polyphonic",
            Algorithm::Percussive => "Percussive",
            Algorithm::PercussivePitched => "Percussive Pitched",
            Algorithm::Universal => "Universal",
        }
    }

    pub fn is_pitched(self) -> bool {
        matches!(self, Algorithm::Melodic | Algorithm::Polyphonic | Algorithm::PercussivePitched)
    }
}

/// One editable note ("blob"). `src_*` locate it in the original audio and
/// never move; every other field is a non-destructive edit.
#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub id: u64,
    pub src_start: usize,
    pub src_end: usize,
    /// Index into `Analysis::voices` for polyphonic material.
    pub voice: Option<usize>,
    pub pitch_orig: f32,
    pub rms: f32,
    /// Position and length on the timeline, seconds.
    pub start: f64,
    pub length: f64,
    pub pitch: f32,
    /// Vibrato scale: 1 = original, 0 = flat.
    pub modulation: f32,
    /// Pitch drift scale: 1 = original, 0 = steady.
    pub drift: f32,
    /// Glide time from the preceding note, seconds.
    pub transition: f32,
    /// Formant shift in semitones.
    pub formant: f32,
    pub gain_db: f32,
    pub fade_in: f32,
    pub fade_out: f32,
    pub sibilant_db: f32,
    /// Attack shaping, -1 (soft) to 1 (hard).
    pub attack: f32,
    pub muted: bool,
}

impl Note {
    pub fn detected(id: u64, src_start: usize, src_end: usize, rate: u32, pitch: f32, rms: f32) -> Note {
        let sr = f64::from(rate);
        Note {
            id,
            src_start,
            src_end,
            voice: None,
            pitch_orig: pitch,
            rms,
            start: src_start as f64 / sr,
            length: (src_end - src_start) as f64 / sr,
            pitch,
            modulation: 1.0,
            drift: 1.0,
            transition: 0.0,
            formant: 0.0,
            gain_db: 0.0,
            fade_in: 0.0,
            fade_out: 0.0,
            sibilant_db: 0.0,
            attack: 0.0,
            muted: false,
        }
    }

    pub fn end(&self) -> f64 {
        self.start + self.length
    }

    pub fn pitch_edited(&self) -> bool {
        (self.pitch - self.pitch_orig).abs() > 1e-4
            || (self.modulation - 1.0).abs() > 1e-4
            || (self.drift - 1.0).abs() > 1e-4
            || self.transition > 1e-4
            || self.formant.abs() > 1e-4
    }

    pub fn timing_edited(&self, rate: u32) -> bool {
        let sr = f64::from(rate);
        (self.start - self.src_start as f64 / sr).abs() * sr > 0.5
            || (self.length - (self.src_end - self.src_start) as f64 / sr).abs() * sr > 0.5
    }

    pub fn is_edited(&self, rate: u32) -> bool {
        self.pitch_edited()
            || self.timing_edited(rate)
            || self.gain_db.abs() > 1e-4
            || self.fade_in > 1e-4
            || self.fade_out > 1e-4
            || self.sibilant_db.abs() > 1e-4
            || self.attack.abs() > 1e-4
            || self.muted
    }

    /// Clears every edit, returning the note to the analysed original.
    pub fn reset(&mut self, rate: u32) {
        let keep = self.voice;
        *self = Note::detected(self.id, self.src_start, self.src_end, rate, self.pitch_orig, self.rms);
        self.voice = keep;
    }

    /// Clamps every field to a safe range (used after edits and file loads).
    pub fn sanitize(&mut self) {
        fn f(v: f32, lo: f32, hi: f32, d: f32) -> f32 {
            if v.is_finite() {
                v.clamp(lo, hi)
            } else {
                d
            }
        }
        self.start = if self.start.is_finite() { self.start.clamp(0.0, 3600.0) } else { 0.0 };
        self.length = if self.length.is_finite() { self.length.clamp(0.01, 600.0) } else { 0.1 };
        self.pitch = f(self.pitch, 0.0, 127.0, 60.0);
        self.pitch_orig = f(self.pitch_orig, 0.0, 127.0, 60.0);
        self.rms = f(self.rms, 0.0, 8.0, 0.0);
        self.modulation = f(self.modulation, -2.0, 4.0, 1.0);
        self.drift = f(self.drift, -2.0, 4.0, 1.0);
        self.transition = f(self.transition, 0.0, 1.0, 0.0);
        self.formant = f(self.formant, -12.0, 12.0, 0.0);
        self.gain_db = f(self.gain_db, -60.0, 24.0, 0.0);
        self.fade_in = f(self.fade_in, 0.0, 30.0, 0.0);
        self.fade_out = f(self.fade_out, 0.0, 30.0, 0.0);
        self.sibilant_db = f(self.sibilant_db, -60.0, 12.0, 0.0);
        self.attack = f(self.attack, -1.0, 1.0, 0.0);
    }
}

/// Sound Editor: per-harmonic levels and spectral tilt for a whole track.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sound {
    pub harmonics_db: [f32; HARMONICS],
    /// dB per octave around 1 kHz.
    pub tilt_db: f32,
}

impl Default for Sound {
    fn default() -> Self {
        Sound { harmonics_db: [0.0; HARMONICS], tilt_db: 0.0 }
    }
}

impl Sound {
    pub fn is_flat(&self) -> bool {
        self.tilt_db.abs() < 0.05 && self.harmonics_db.iter().all(|h| h.abs() < 0.05)
    }
}

#[derive(Clone, Debug)]
pub struct Track {
    pub name: String,
    /// Source file; `None` for generated or recorded audio not yet saved.
    pub path: Option<PathBuf>,
    pub algorithm: Algorithm,
    pub audio: Arc<Audio>,
    pub analysis: Arc<Analysis>,
    pub notes: Vec<Note>,
    pub gain_db: f32,
    pub mute: bool,
    pub solo: bool,
    pub visible: bool,
    pub sound: Sound,
}

#[derive(Clone, Debug)]
pub struct Project {
    pub sample_rate: u32,
    pub tracks: Vec<Track>,
    pub tempo: TempoMap,
    pub scale: Scale,
    pub chords: Vec<Chord>,
    /// Reference pitch of A4 in Hz.
    pub a4: f32,
    next_id: u64,
}

impl Default for Project {
    fn default() -> Self {
        Project {
            sample_rate: 44_100,
            tracks: Vec::new(),
            tempo: TempoMap::default(),
            scale: Scale::default(),
            chords: Vec::new(),
            a4: 440.0,
            next_id: 1,
        }
    }
}

impl Project {
    pub fn new_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// Ensures future ids are greater than `used`.
    pub fn reserve_ids(&mut self, used: u64) {
        self.next_id = self.next_id.max(used.saturating_add(1));
    }

    /// Resamples to the project rate, analyses and appends a track.
    pub fn add_track(
        &mut self,
        name: &str,
        path: Option<PathBuf>,
        audio: Audio,
        algorithm: Algorithm,
    ) -> Result<usize, String> {
        self.add_track_with(name, path, audio, algorithm, &Monitor::default())
    }

    /// `add_track` that reports progress and can be cancelled (v1.1.0). The
    /// project is unchanged when it returns an error.
    pub fn add_track_with(
        &mut self,
        name: &str,
        path: Option<PathBuf>,
        mut audio: Audio,
        algorithm: Algorithm,
        monitor: &Monitor,
    ) -> Result<usize, String> {
        if self.tracks.len() >= MAX_TRACKS {
            return Err(format!("track limit of {MAX_TRACKS} reached"));
        }
        let rate = if self.tracks.is_empty() { audio.sample_rate } else { self.sample_rate };
        resample_to(&mut audio, rate, monitor)?;
        let (analysis, mut notes) =
            analysis::analyze_with(&audio, algorithm, self.a4, monitor).ok_or(CANCELLED)?;
        self.sample_rate = rate;
        for n in &mut notes {
            n.id = self.new_id();
        }
        self.tracks.push(Track {
            name: name.replace(['\n', '\r'], " "),
            path,
            algorithm,
            audio: Arc::new(audio),
            analysis: Arc::new(analysis),
            notes,
            gain_db: 0.0,
            mute: false,
            solo: false,
            visible: true,
            sound: Sound::default(),
        });
        Ok(self.tracks.len() - 1)
    }

    /// Re-runs analysis with another algorithm, discarding note edits.
    pub fn set_algorithm(&mut self, track: usize, algorithm: Algorithm) {
        self.set_algorithm_with(track, algorithm, &Monitor::default());
    }

    /// Returns false, leaving the project unchanged, when cancelled.
    pub fn set_algorithm_with(&mut self, track: usize, algorithm: Algorithm, monitor: &Monitor) -> bool {
        let a4 = self.a4;
        let Some(audio) = self.tracks.get(track).map(|t| t.audio.clone()) else { return false };
        let Some((analysis, mut notes)) = analysis::analyze_with(&audio, algorithm, a4, monitor) else {
            return false;
        };
        for n in &mut notes {
            n.id = self.new_id();
        }
        let t = &mut self.tracks[track];
        t.algorithm = algorithm;
        t.analysis = Arc::new(analysis);
        t.notes = notes;
        true
    }

    pub fn find(&self, id: u64) -> Option<(usize, usize)> {
        self.tracks
            .iter()
            .enumerate()
            .find_map(|(ti, t)| t.notes.iter().position(|n| n.id == id).map(|ni| (ti, ni)))
    }

    pub fn note(&self, id: u64) -> Option<&Note> {
        self.find(id).map(|(t, n)| &self.tracks[t].notes[n])
    }

    /// Applies `f` to every listed note, then sanitises it.
    pub fn edit(&mut self, ids: &[u64], mut f: impl FnMut(&mut Note)) {
        let set: std::collections::HashSet<u64> = ids.iter().copied().collect();
        for t in &mut self.tracks {
            for n in t.notes.iter_mut().filter(|n| set.contains(&n.id)) {
                f(n);
                n.sanitize();
            }
        }
    }

    /// True when `other` holds the same user-visible content.
    // v1.0.1: lets the editor skip undo steps for actions that changed nothing.
    pub fn same_content(&self, other: &Project) -> bool {
        self.sample_rate == other.sample_rate
            && self.a4 == other.a4
            && self.scale == other.scale
            && self.tempo == other.tempo
            && self.chords == other.chords
            && self.tracks.len() == other.tracks.len()
            && self.tracks.iter().zip(&other.tracks).all(|(a, b)| {
                a.name == b.name
                    && a.path == b.path
                    && a.algorithm == b.algorithm
                    && Arc::ptr_eq(&a.audio, &b.audio)
                    && Arc::ptr_eq(&a.analysis, &b.analysis)
                    && a.notes == b.notes
                    && a.gain_db == b.gain_db
                    && (a.mute, a.solo, a.visible) == (b.mute, b.solo, b.visible)
                    && a.sound == b.sound
            })
    }

    /// Note Separation tool: cuts a note at a timeline position.
    pub fn split_note(&mut self, id: u64, at: f64) -> Option<u64> {
        let (ti, ni) = self.find(id)?;
        let new_id = self.new_id();
        let rate = self.sample_rate;
        let n = &mut self.tracks[ti].notes[ni];
        let frac = (at - n.start) / n.length;
        let src_len = n.src_end - n.src_start;
        let min = rate as usize / 100;
        let cut = (src_len as f64 * frac.clamp(0.0, 1.0)) as usize;
        if cut < min || src_len - cut < min {
            return None;
        }
        // v1.0.1: place the cut on a whole sample. Using the raw fraction left
        // both halves up to a sample off, which counted as a timing edit and
        // time-stretched audio the user had only separated.
        let frac = cut as f64 / src_len as f64;
        let mut right = n.clone();
        right.id = new_id;
        right.src_start = n.src_start + cut;
        right.start = n.start + n.length * frac;
        right.length = n.length * (1.0 - frac);
        right.fade_in = 0.0;
        right.transition = 0.0;
        // v1.0.1: the second half has no onset of its own to shape.
        right.attack = 0.0;
        n.src_end = n.src_start + cut;
        n.length *= frac;
        n.fade_out = 0.0;
        self.tracks[ti].notes.insert(ni + 1, right);
        Some(new_id)
    }

    /// Glues a note to the one that follows it in the source audio.
    pub fn merge_with_next(&mut self, id: u64) -> bool {
        let Some((ti, ni)) = self.find(id) else { return false };
        let notes = &mut self.tracks[ti].notes;
        let a = &notes[ni];
        let Some(j) = notes
            .iter()
            .enumerate()
            .filter(|(j, b)| *j != ni && b.voice == a.voice && b.src_start >= a.src_end)
            .min_by_key(|(_, b)| b.src_start)
            .map(|(j, _)| j)
        else {
            return false;
        };
        let b = notes[j].clone();
        let a = &mut notes[ni];
        let (wa, wb) = ((a.src_end - a.src_start) as f32, (b.src_end - b.src_start) as f32);
        a.pitch_orig = (a.pitch_orig * wa + b.pitch_orig * wb) / (wa + wb);
        a.pitch = (a.pitch * wa + b.pitch * wb) / (wa + wb);
        a.src_end = b.src_end;
        a.length = (b.end() - a.start).max(a.length);
        a.fade_out = b.fade_out;
        notes.remove(j);
        true
    }

    /// Timeline length in seconds, including moved notes.
    pub fn duration(&self) -> f64 {
        let sr = f64::from(self.sample_rate);
        self.tracks
            .iter()
            .flat_map(|t| {
                std::iter::once(t.audio.samples.len() as f64 / sr).chain(t.notes.iter().map(Note::end))
            })
            .fold(0.0, f64::max)
    }
}

/// Converts `audio` to `rate`, refusing results that would exhaust memory.
// v1.0.1: an 8 kHz file in a 384 kHz project used to grow 48-fold unchecked.
pub fn resample_to(audio: &mut Audio, rate: u32, monitor: &Monitor) -> Result<(), String> {
    if audio.sample_rate == rate {
        return Ok(());
    }
    let wanted = audio.samples.len() as u64 * u64::from(rate) / u64::from(audio.sample_rate.max(1));
    if wanted > 2 * crate::wav::MAX_FRAMES as u64 {
        return Err("audio is too long to convert to the project sample rate".into());
    }
    audio.samples =
        crate::dsp::resample_with(&audio.samples, audio.sample_rate, rate, monitor).ok_or(CANCELLED)?;
    audio.sample_rate = rate;
    Ok(())
}

/// Snapshot undo. Audio and analysis are shared by `Arc`, so snapshots are cheap.
#[derive(Default)]
pub struct History {
    undo: Vec<Project>,
    redo: Vec<Project>,
}

impl History {
    const LIMIT: usize = 100;

    pub fn push(&mut self, before: Project) {
        if self.undo.len() == Self::LIMIT {
            self.undo.remove(0);
        }
        self.undo.push(before);
        self.redo.clear();
    }

    pub fn undo(&mut self, current: &mut Project) -> bool {
        match self.undo.pop() {
            Some(p) => {
                self.redo.push(std::mem::replace(current, p));
                true
            }
            None => false,
        }
    }

    pub fn redo(&mut self, current: &mut Project) -> bool {
        match self.redo.pop() {
            Some(p) => {
                self.undo.push(std::mem::replace(current, p));
                true
            }
            None => false,
        }
    }

    /// Reverts the latest step without keeping it for redo.
    // v1.0.1: used to take back the split made by the first half of a double-click.
    pub fn cancel_last(&mut self, current: &mut Project) -> bool {
        match self.undo.pop() {
            Some(p) => {
                *current = p;
                true
            }
            None => false,
        }
    }

    /// Copies source paths assigned by a save into the stored snapshots.
    // v1.0.1: undo after a first save no longer writes a second copy of the audio.
    pub fn adopt_paths(&mut self, saved: &Project) {
        for snapshot in self.undo.iter_mut().chain(&mut self.redo) {
            for t in &mut snapshot.tracks {
                if let Some(s) = saved.tracks.iter().find(|s| Arc::ptr_eq(&s.audio, &t.audio)) {
                    t.path.clone_from(&s.path);
                }
            }
        }
    }

    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }
}
