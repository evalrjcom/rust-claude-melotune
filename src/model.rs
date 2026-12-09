//! Project data model, note editing operations and undo history.

use crate::analysis::{self, Analysis};
use crate::music::{Chord, Scale, TempoMap};
use crate::progress::Monitor;
use crate::wav::Audio;
use std::path::PathBuf;
use std::sync::Arc;

pub const MAX_TRACKS: usize = 64;
pub const HARMONICS: usize = 16;
/// Notes a project may hold, and time handles a note may hold.
pub const MAX_NOTES: usize = 100_000;
pub const MAX_HANDLES: usize = 16;
/// Closest two time handles (or a handle and a note edge) may be, as a fraction.
const HANDLE_GAP: f32 = 0.01;
/// Latest start and longest length a note can hold, seconds.
const MAX_START: f64 = 3600.0;
const MAX_LENGTH: f64 = 600.0;
/// Longest rendered track, in samples, whatever a project file asks for.
const MAX_RENDER: usize = 4 * crate::wav::MAX_FRAMES;

/// A time handle (v1.3.0): the sound found `src` of the way through the source
/// is heard `out` of the way through the note.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Handle {
    pub src: f32,
    pub out: f32,
}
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
    /// Internal timing, ordered; empty means even.
    pub handles: Vec<Handle>,
    /// Time over which level and formant arrive from the preceding note, seconds.
    pub level_glide: f32,
    pub formant_glide: f32,
    /// A copy placed on top of the track, not part of the source's own order.
    pub pasted: bool,
    /// Silenced and hidden; kept so the audio it covered does not come back.
    pub deleted: bool,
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
            handles: Vec::new(),
            level_glide: 0.0,
            formant_glide: 0.0,
            pasted: false,
            deleted: false,
        }
    }

    pub fn end(&self) -> f64 {
        self.start + self.length
    }

    /// Whether the note is shown and heard.
    pub fn live(&self) -> bool {
        !self.deleted
    }

    /// Whether any handle has actually been moved. One that has only been
    /// placed must leave the audio exactly as it was.
    pub fn warped(&self) -> bool {
        self.handles.iter().any(|h| (h.src - h.out).abs() > 1e-5)
    }

    /// Piecewise-linear time map through the handles; `flip` inverts it.
    /// Positions outside 0..1 continue at the slope of the end segments.
    fn warp(&self, x: f64, flip: bool) -> f64 {
        if !self.warped() {
            return x;
        }
        let pick = |h: &Handle| {
            let (o, s) = (f64::from(h.out), f64::from(h.src));
            if flip {
                (s, o)
            } else {
                (o, s)
            }
        };
        let mut a = (0.0, 0.0);
        for b in self.handles.iter().map(pick) {
            if x < b.0 {
                return a.1 + (x - a.0) * (b.1 - a.1) / (b.0 - a.0);
            }
            a = b;
        }
        a.1 + (x - a.0) * (1.0 - a.1) / (1.0 - a.0)
    }

    /// Where in the source (0..1) the sound at note position `out` comes from.
    pub fn src_fraction(&self, out: f64) -> f64 {
        self.warp(out, false)
    }

    /// Where in the note (0..1) the source position `src` is heard.
    pub fn out_fraction(&self, src: f64) -> f64 {
        self.warp(src, true)
    }

    /// Adds a handle at note position `out` without changing the sound yet.
    /// Returns its index, or the index of a handle already there.
    pub fn add_handle(&mut self, out: f32) -> Option<usize> {
        if let Some(i) = self.handles.iter().position(|h| (h.out - out).abs() < HANDLE_GAP) {
            return Some(i);
        }
        if self.handles.len() >= MAX_HANDLES || !(HANDLE_GAP..=1.0 - HANDLE_GAP).contains(&out) {
            return None;
        }
        let src = self.src_fraction(f64::from(out)) as f32;
        let i = self.handles.iter().position(|h| h.out > out).unwrap_or(self.handles.len());
        self.handles.insert(i, Handle { src, out });
        Some(i)
    }

    /// Drags a handle; it stays between its neighbours.
    pub fn move_handle(&mut self, index: usize, out: f32) {
        if index >= self.handles.len() || !out.is_finite() {
            return;
        }
        let lo = index.checked_sub(1).map_or(0.0, |i| self.handles[i].out) + HANDLE_GAP;
        let hi = self.handles.get(index + 1).map_or(1.0, |h| h.out) - HANDLE_GAP;
        if lo <= hi {
            self.handles[index].out = out.clamp(lo, hi);
        }
    }

    pub fn pitch_edited(&self) -> bool {
        (self.pitch - self.pitch_orig).abs() > 1e-4
            || (self.modulation - 1.0).abs() > 1e-4
            || (self.drift - 1.0).abs() > 1e-4
            || self.transition > 1e-4
            || self.formant.abs() > 1e-4
            || self.formant_glide > 1e-4
    }

    pub fn timing_edited(&self, rate: u32) -> bool {
        let sr = f64::from(rate);
        self.warped()
            || (self.start - self.src_start as f64 / sr).abs() * sr > 0.5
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
            || self.level_glide > 1e-4
            || self.pasted
            || self.deleted
    }

    /// Clears every edit, returning the note to the analysed original.
    pub fn reset(&mut self, rate: u32) {
        let (voice, pasted, deleted, start) = (self.voice, self.pasted, self.deleted, self.start);
        *self = Note::detected(self.id, self.src_start, self.src_end, rate, self.pitch_orig, self.rms);
        (self.voice, self.pasted, self.deleted) = (voice, pasted, deleted);
        // A copy stays where it was put.
        if pasted {
            self.start = start;
        }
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
        self.start = if self.start.is_finite() { self.start.clamp(0.0, MAX_START) } else { 0.0 };
        self.length = if self.length.is_finite() { self.length.clamp(0.01, MAX_LENGTH) } else { 0.1 };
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
        self.level_glide = f(self.level_glide, 0.0, 1.0, 0.0);
        self.formant_glide = f(self.formant_glide, 0.0, 1.0, 0.0);
        // Handles must rise in both coordinates, strictly inside the note.
        let mut last = Handle { src: 0.0, out: 0.0 };
        self.handles.retain(|h| {
            let inside = |v: f32, after: f32| v.is_finite() && v > after && v <= 1.0 - HANDLE_GAP / 2.0;
            let keep = inside(h.src, last.src) && inside(h.out, last.out);
            if keep {
                last = *h;
            }
            keep
        });
        self.handles.truncate(MAX_HANDLES);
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

impl Track {
    /// Samples the rendered track occupies (v1.3.1).
    pub fn rendered_len(&self, rate: u32) -> usize {
        let sr = f64::from(rate);
        let source = self.audio.samples.len();
        let at = |t: f64| (t * sr).round().max(0.0) as usize;
        let mut len = source;
        for n in self.notes.iter().filter(|n| n.live()) {
            // v1.3.1: a copy at the very end keeps its fade-out (it was cut: a click).
            let ramp = if n.pasted { rate as usize / 100 } else { 0 };
            len = len.max(at(n.end()) + ramp);
        }
        // v1.3.1: the audio after the last note moves with it. Moving or
        // stretching that note used to cut the release or reverb off.
        if self.algorithm != Algorithm::Polyphonic {
            let last = self.notes.iter().filter(|n| !n.pasted).max_by_key(|n| n.src_start);
            if let Some(last) = last.filter(|n| n.timing_edited(rate)) {
                len = len.max(at(last.end()) + source.saturating_sub(last.src_end));
            }
        }
        len.min(MAX_RENDER.max(source))
    }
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
        // v1.3.1: splitting respects the note limit too.
        if self.tracks.iter().map(|t| t.notes.len()).sum::<usize>() >= MAX_NOTES {
            return None;
        }
        let new_id = self.new_id();
        let rate = self.sample_rate;
        let n = &mut self.tracks[ti].notes[ni];
        let at = ((at - n.start) / n.length).clamp(0.0, 1.0);
        let src_len = n.src_end - n.src_start;
        let min = rate as usize / 100;
        let cut = (src_len as f64 * n.src_fraction(at)) as usize;
        if cut < min || src_len - cut < min {
            return None;
        }
        // v1.0.1: place the cut on a whole sample. Using the raw fraction left
        // both halves up to a sample off, which counted as a timing edit and
        // time-stretched audio the user had only separated.
        let frac = cut as f64 / src_len as f64;
        // v1.3.0: with time handles the cut sits elsewhere in note time.
        let heard = n.out_fraction(frac);
        let mut right = n.clone();
        right.id = new_id;
        right.src_start = n.src_start + cut;
        right.start = n.start + n.length * heard;
        right.length = n.length * (1.0 - heard);
        let (fs, fo) = (frac as f32, heard as f32);
        right.handles = n
            .handles
            .iter()
            .filter(|h| h.src > fs)
            .map(|h| Handle { src: (h.src - fs) / (1.0 - fs), out: (h.out - fo) / (1.0 - fo) })
            .collect();
        right.level_glide = 0.0;
        right.formant_glide = 0.0;
        right.fade_in = 0.0;
        right.transition = 0.0;
        // v1.0.1: the second half has no onset of its own to shape.
        right.attack = 0.0;
        n.src_end = n.src_start + cut;
        n.length *= heard;
        n.fade_out = 0.0;
        n.handles = n
            .handles
            .iter()
            .filter(|h| h.src < fs)
            .map(|h| Handle { src: h.src / fs, out: h.out / fo })
            .collect();
        n.sanitize();
        right.sanitize();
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
            .filter(|(j, b)| {
                *j != ni && b.voice == a.voice && b.src_start >= a.src_end && b.pasted == a.pasted
            })
            .min_by_key(|(_, b)| b.src_start)
            // v1.3.0: a deleted neighbour is not skipped over (that would bring
            // its audio back).
            .filter(|(_, b)| b.deleted == a.deleted)
            // v1.3.1: two copies glue only if they join in the source and on the
            // timeline; unrelated copies used to merge, with the audio between.
            .filter(|(_, b)| !a.pasted || (b.src_start == a.src_end && (b.start - a.end()).abs() < 0.01))
            .map(|(j, _)| j)
        else {
            return false;
        };
        let b = notes[j].clone();
        let a = &mut notes[ni];
        let (wa, wb) = ((a.src_end - a.src_start) as f32, (b.src_end - b.src_start) as f32);
        a.pitch_orig = (a.pitch_orig * wa + b.pitch_orig * wb) / (wa + wb);
        a.pitch = (a.pitch * wa + b.pitch * wb) / (wa + wb);
        let length = (b.end() - a.start).max(a.length);
        // v1.3.0: keep the internal timing of both halves.
        let total = (b.src_end - a.src_start) as f32;
        let (sa, sb) = (wa / total, (b.src_start - a.src_start) as f32 / total);
        let oa = (a.length / length) as f32;
        let ob = ((b.start - a.start) / length) as f32;
        let timed = !a.handles.is_empty() || !b.handles.is_empty();
        if timed {
            let mut joined: Vec<Handle> =
                a.handles.iter().map(|h| Handle { src: h.src * sa, out: h.out * oa }).collect();
            joined.push(Handle { src: sb, out: ob });
            joined.extend(
                b.handles
                    .iter()
                    .map(|h| Handle { src: sb + h.src * (1.0 - sb), out: ob + h.out * (1.0 - ob) }),
            );
            a.handles = joined;
        }
        a.src_end = b.src_end;
        a.length = length;
        a.fade_out = b.fade_out;
        a.sanitize();
        notes.remove(j);
        true
    }

    /// Copies the listed notes (v1.3.0).
    pub fn copy_notes(&self, ids: &[u64]) -> Clipboard {
        let set: std::collections::HashSet<u64> = ids.iter().copied().collect();
        let items = self
            .tracks
            .iter()
            .flat_map(|t| t.notes.iter().map(move |n| (&t.audio, n)))
            .filter(|(_, n)| n.live() && set.contains(&n.id))
            .map(|(audio, n)| (audio.clone(), n.clone()))
            .collect();
        Clipboard { items, a4: self.a4 }
    }

    /// Pastes with the earliest note at `at` seconds, each into the track it
    /// came from (a note is a view of that track's audio). Returns the new ids.
    pub fn paste(&mut self, clip: &Clipboard, at: f64) -> Vec<u64> {
        let first = clip.items.iter().map(|(_, n)| n.start).fold(f64::MAX, f64::min);
        let mut total: usize = self.tracks.iter().map(|t| t.notes.len()).sum();
        let mut ids = Vec::new();
        // v1.3.1: A4 may have changed since the copy.
        let retune = if clip.a4 > 0.0 { 12.0 * (clip.a4 / self.a4).log2() } else { 0.0 };
        for (audio, note) in &clip.items {
            let Some(ti) = self.tracks.iter().position(|t| Arc::ptr_eq(&t.audio, audio)) else { continue };
            if total >= MAX_NOTES {
                break;
            }
            // Re-analysis replaces the voices a polyphonic note refers to.
            let poly = self.tracks[ti].algorithm == Algorithm::Polyphonic;
            // v1.3.1: the note must lie inside its voice, or the saved project
            // could not be opened again.
            let fits =
                |v: usize| {
                    self.tracks[ti].analysis.voices.get(v).is_some_and(|v| {
                        note.src_start >= v.offset && note.src_end <= v.offset + v.audio.len()
                    })
                };
            if note.voice.is_some() != poly || note.voice.is_some_and(|v| !fits(v)) {
                continue;
            }
            let mut n = note.clone();
            n.id = self.new_id();
            n.pasted = true;
            n.pitch += retune;
            n.pitch_orig += retune;
            n.start = at.max(0.0) + (note.start - first);
            n.sanitize();
            ids.push(n.id);
            self.tracks[ti].notes.push(n);
            total += 1;
        }
        ids
    }

    /// Removes pasted copies and silences original notes (v1.3.0).
    pub fn delete_notes(&mut self, ids: &[u64]) {
        let set: std::collections::HashSet<u64> = ids.iter().copied().collect();
        for t in &mut self.tracks {
            t.notes.retain(|n| !(n.pasted && set.contains(&n.id)));
            for n in t.notes.iter_mut().filter(|n| set.contains(&n.id)) {
                n.deleted = true;
            }
        }
    }

    /// Brings back the deleted notes of a track.
    pub fn restore_deleted(&mut self, track: usize) {
        if let Some(t) = self.tracks.get_mut(track) {
            t.notes.iter_mut().for_each(|n| n.deleted = false);
        }
    }

    /// Replaces the tempo map and moves every note and chord so that it keeps
    /// its musical position (Auto Stretch, v1.3.0). Returns false, changing
    /// nothing, when a note would no longer fit on the timeline.
    // v1.3.1: positions used to be clamped, piling notes on top of each other.
    pub fn retime(&mut self, tempo: TempoMap) -> bool {
        let old = &self.tempo;
        let map = |t: f64| tempo.beat_to_seconds(old.seconds_to_beat(t));
        let mut notes = self.tracks.iter().flat_map(|t| &t.notes);
        if !notes.all(|n| fits_timeline(map(n.start), map(n.end()))) {
            return false;
        }
        for n in self.tracks.iter_mut().flat_map(|t| &mut t.notes) {
            let (a, b) = (map(n.start), map(n.end()));
            n.start = a;
            n.length = b - a;
            n.sanitize();
        }
        for c in &mut self.chords {
            c.time = map(c.time).max(0.0);
        }
        self.tempo = tempo;
        true
    }

    /// Auto Stretch (v1.3.0): fits a track recorded at `bpm` to the song's
    /// tempo, working from the recording's own timing so it can be repeated.
    /// Returns false, changing nothing, when it cannot be done.
    pub fn stretch_track(&mut self, track: usize, bpm: f64) -> bool {
        let sr = f64::from(self.sample_rate);
        let tempo = &self.tempo;
        let Some(t) = self.tracks.get_mut(track).filter(|_| (20.0..=400.0).contains(&bpm)) else {
            return false;
        };
        let map = |sample: usize| tempo.beat_to_seconds(sample as f64 / sr * bpm / 60.0);
        let mut own = t.notes.iter().filter(|n| !n.pasted);
        if !own.all(|n| fits_timeline(map(n.src_start), map(n.src_end))) {
            return false;
        }
        for n in t.notes.iter_mut().filter(|n| !n.pasted) {
            n.start = map(n.src_start);
            n.length = map(n.src_end) - n.start;
            n.sanitize();
        }
        true
    }

    /// Timeline length in seconds, including moved notes.
    pub fn duration(&self) -> f64 {
        let rate = self.sample_rate;
        self.tracks.iter().map(|t| t.rendered_len(rate) as f64 / f64::from(rate)).fold(0.0, f64::max)
    }

    /// The listed notes, in one pass over the project (v1.3.1: looking each id
    /// up on its own took quadratic time on large selections).
    pub fn notes_in<'a>(&'a self, ids: &[u64]) -> impl Iterator<Item = &'a Note> + 'a {
        let set: std::collections::HashSet<u64> = ids.iter().copied().collect();
        self.tracks.iter().flat_map(|t| &t.notes).filter(move |n| set.contains(&n.id))
    }
}

fn fits_timeline(start: f64, end: f64) -> bool {
    start <= MAX_START && end - start <= MAX_LENGTH
}

/// Notes copied for pasting.
#[derive(Clone, Default)]
pub struct Clipboard {
    items: Vec<(Arc<Audio>, Note)>,
    /// Reference pitch the copied note numbers refer to.
    a4: f32,
}

impl Clipboard {
    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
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

/// A stored state. v1.4.0: unchanged notes are shared with the step before, so
/// a step costs only what it changed.
struct Snapshot {
    /// The project with its note lists taken out.
    project: Project,
    notes: Vec<Vec<Arc<Note>>>,
}

impl Snapshot {
    fn new(mut project: Project, like: Option<&Snapshot>) -> Snapshot {
        let known: std::collections::HashMap<u64, &Arc<Note>> =
            like.into_iter().flat_map(|s| s.notes.iter().flatten()).map(|n| (n.id, n)).collect();
        let notes = project
            .tracks
            .iter_mut()
            .map(|t| {
                std::mem::take(&mut t.notes)
                    .into_iter()
                    .map(|n| match known.get(&n.id) {
                        Some(old) if ***old == n => Arc::clone(old),
                        _ => Arc::new(n),
                    })
                    .collect()
            })
            .collect();
        Snapshot { project, notes }
    }

    fn restore(self) -> Project {
        let mut project = self.project;
        for (t, notes) in project.tracks.iter_mut().zip(self.notes) {
            t.notes = notes.into_iter().map(Arc::unwrap_or_clone).collect();
        }
        project
    }
}

#[derive(Default)]
pub struct History {
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
}

impl History {
    const LIMIT: usize = 100;

    pub fn push(&mut self, before: Project) {
        let step = Snapshot::new(before, self.undo.last());
        if self.undo.len() == Self::LIMIT {
            self.undo.remove(0);
        }
        self.undo.push(step);
        self.redo.clear();
    }

    pub fn undo(&mut self, current: &mut Project) -> bool {
        match self.undo.pop() {
            Some(step) => {
                let now = std::mem::take(current);
                self.redo.push(Snapshot::new(now, Some(&step)));
                *current = step.restore();
                true
            }
            None => false,
        }
    }

    pub fn redo(&mut self, current: &mut Project) -> bool {
        match self.redo.pop() {
            Some(step) => {
                let now = std::mem::take(current);
                self.undo.push(Snapshot::new(now, Some(&step)));
                *current = step.restore();
                true
            }
            None => false,
        }
    }

    /// Separate note records held by all steps (for tests and diagnostics).
    pub fn stored_notes(&self) -> usize {
        let all = self.undo.iter().chain(&self.redo).flat_map(|s| s.notes.iter().flatten());
        all.map(Arc::as_ptr).collect::<std::collections::HashSet<_>>().len()
    }

    /// Reverts the latest step without keeping it for redo.
    // v1.0.1: used to take back the split made by the first half of a double-click.
    pub fn cancel_last(&mut self, current: &mut Project) -> bool {
        match self.undo.pop() {
            Some(step) => {
                *current = step.restore();
                true
            }
            None => false,
        }
    }

    /// Copies source paths assigned by a save into the stored snapshots.
    // v1.0.1: undo after a first save no longer writes a second copy of the audio.
    pub fn adopt_paths(&mut self, saved: &Project) {
        for snapshot in self.undo.iter_mut().chain(&mut self.redo) {
            for t in &mut snapshot.project.tracks {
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
