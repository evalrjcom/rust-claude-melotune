//! Pitch names, scales and tunings, key detection, chords and the tempo map.

pub const NOTE_NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];

pub fn midi_to_hz(midi: f32, a4: f32) -> f32 {
    a4 * 2f32.powf((midi - 69.0) / 12.0)
}

pub fn hz_to_midi(hz: f32, a4: f32) -> f32 {
    69.0 + 12.0 * (hz.max(1e-3) / a4).log2()
}

pub fn note_name(midi: f32) -> String {
    let m = midi.round() as i32;
    format!("{}{}", NOTE_NAMES[m.rem_euclid(12) as usize], m.div_euclid(12) - 1)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScaleKind {
    Chromatic,
    Major,
    Minor,
    HarmonicMinor,
    MelodicMinor,
    Dorian,
    Phrygian,
    Lydian,
    Mixolydian,
    Locrian,
    MajorPentatonic,
    MinorPentatonic,
    Blues,
    /// Degrees and tunings chosen in the custom scale editor (v1.3.0).
    Custom,
}

impl ScaleKind {
    pub const ALL: [ScaleKind; 14] = [
        ScaleKind::Chromatic,
        ScaleKind::Major,
        ScaleKind::Minor,
        ScaleKind::HarmonicMinor,
        ScaleKind::MelodicMinor,
        ScaleKind::Dorian,
        ScaleKind::Phrygian,
        ScaleKind::Lydian,
        ScaleKind::Mixolydian,
        ScaleKind::Locrian,
        ScaleKind::MajorPentatonic,
        ScaleKind::MinorPentatonic,
        ScaleKind::Blues,
        ScaleKind::Custom,
    ];

    pub fn name(self) -> &'static str {
        match self {
            ScaleKind::Chromatic => "Chromatic",
            ScaleKind::Major => "Major",
            ScaleKind::Minor => "Minor",
            ScaleKind::HarmonicMinor => "Harmonic Minor",
            ScaleKind::MelodicMinor => "Melodic Minor",
            ScaleKind::Dorian => "Dorian",
            ScaleKind::Phrygian => "Phrygian",
            ScaleKind::Lydian => "Lydian",
            ScaleKind::Mixolydian => "Mixolydian",
            ScaleKind::Locrian => "Locrian",
            ScaleKind::MajorPentatonic => "Major Pentatonic",
            ScaleKind::MinorPentatonic => "Minor Pentatonic",
            ScaleKind::Blues => "Blues",
            ScaleKind::Custom => "Custom",
        }
    }

    pub fn intervals(self) -> &'static [u8] {
        match self {
            ScaleKind::Chromatic => &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
            ScaleKind::Major => &[0, 2, 4, 5, 7, 9, 11],
            ScaleKind::Minor => &[0, 2, 3, 5, 7, 8, 10],
            ScaleKind::HarmonicMinor => &[0, 2, 3, 5, 7, 8, 11],
            ScaleKind::MelodicMinor => &[0, 2, 3, 5, 7, 9, 11],
            ScaleKind::Dorian => &[0, 2, 3, 5, 7, 9, 10],
            ScaleKind::Phrygian => &[0, 1, 3, 5, 7, 8, 10],
            ScaleKind::Lydian => &[0, 2, 4, 6, 7, 9, 11],
            ScaleKind::Mixolydian => &[0, 2, 4, 5, 7, 9, 10],
            ScaleKind::Locrian => &[0, 1, 3, 5, 6, 8, 10],
            ScaleKind::MajorPentatonic => &[0, 2, 4, 7, 9],
            ScaleKind::MinorPentatonic => &[0, 3, 5, 7, 10],
            ScaleKind::Blues => &[0, 3, 5, 6, 7, 10],
            // Held by `Scale`, which knows the chosen degrees.
            ScaleKind::Custom => &[],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tuning {
    Equal,
    Just,
    Pythagorean,
    Meantone,
}

impl Tuning {
    pub const ALL: [Tuning; 4] = [Tuning::Equal, Tuning::Just, Tuning::Pythagorean, Tuning::Meantone];

    pub fn name(self) -> &'static str {
        match self {
            Tuning::Equal => "Equal Temperament",
            Tuning::Just => "Just Intonation",
            Tuning::Pythagorean => "Pythagorean",
            Tuning::Meantone => "Quarter-comma Meantone",
        }
    }

    /// Deviation in cents from equal temperament per degree above the root.
    pub fn cents(self) -> [f32; 12] {
        match self {
            Tuning::Equal => [0.0; 12],
            Tuning::Just => [0.0, 11.7, 3.9, 15.6, -13.7, -2.0, -9.8, 2.0, 13.7, -15.6, 17.6, -11.7],
            Tuning::Pythagorean => [0.0, -9.8, 3.9, -5.9, 7.8, -2.0, 11.7, 2.0, -7.8, 5.9, -3.9, 9.8],
            Tuning::Meantone => [0.0, -24.0, -6.8, 10.3, -13.7, 3.4, -20.5, -3.4, -27.4, -10.3, 6.8, -17.1],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scale {
    /// Pitch class of the root, 0 = C.
    pub root: u8,
    pub kind: ScaleKind,
    pub tuning: Tuning,
    /// Custom scale: bit `d` set when degree `d` above the root belongs.
    pub degrees: u16,
    /// Custom scale: offset of each degree from equal temperament, cents.
    pub offsets: [f32; 12],
}

impl Default for Scale {
    fn default() -> Self {
        // The custom scale starts as a major scale, ready to be changed.
        Scale {
            root: 0,
            kind: ScaleKind::Chromatic,
            tuning: Tuning::Equal,
            degrees: 0b1010_1011_0101,
            offsets: [0.0; 12],
        }
    }
}

impl Scale {
    /// Whether degree `degree` (0..12 above the root) belongs to the scale.
    pub fn has(&self, degree: u8) -> bool {
        match self.kind {
            ScaleKind::Custom => self.degrees & (1 << (degree % 12)) != 0,
            kind => kind.intervals().contains(&degree),
        }
    }

    fn cents(&self) -> [f32; 12] {
        match self.kind {
            ScaleKind::Custom => self.offsets,
            _ => self.tuning.cents(),
        }
    }

    /// Nearest in-scale pitch (fractional MIDI, tuning applied).
    pub fn snap(&self, midi: f32) -> f32 {
        let cents = self.cents();
        let mut best = midi.round();
        let mut dist = f32::MAX;
        let base = midi.floor() as i32;
        for cand in base - 12..=base + 12 {
            let degree = (cand - i32::from(self.root)).rem_euclid(12) as u8;
            if !self.has(degree) {
                continue;
            }
            let pitch = cand as f32 + cents[degree as usize] / 100.0;
            if (pitch - midi).abs() < dist {
                dist = (pitch - midi).abs();
                best = pitch;
            }
        }
        best
    }

    pub fn name(&self) -> String {
        format!("{} {}", NOTE_NAMES[usize::from(self.root % 12)], self.kind.name())
    }
}

/// Krumhansl-Schmuckler key detection from (pitch, weight) pairs.
pub fn detect_key(notes: impl Iterator<Item = (f32, f32)>) -> Option<(u8, ScaleKind)> {
    const MAJ: [f32; 12] = [6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88];
    const MIN: [f32; 12] = [6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17];
    let mut hist = [0.0f32; 12];
    for (pitch, weight) in notes {
        hist[(pitch.round() as i32).rem_euclid(12) as usize] += weight;
    }
    if hist.iter().sum::<f32>() <= 0.0 {
        return None;
    }
    let corr = |profile: &[f32; 12], root: usize| {
        let mean_h = hist.iter().sum::<f32>() / 12.0;
        let mean_p = profile.iter().sum::<f32>() / 12.0;
        let (mut num, mut dh, mut dp) = (0.0, 0.0, 0.0);
        for i in 0..12 {
            let h = hist[(i + root) % 12] - mean_h;
            let p = profile[i] - mean_p;
            num += h * p;
            dh += h * h;
            dp += p * p;
        }
        num / (dh * dp).sqrt().max(1e-9)
    };
    let mut best = (0u8, ScaleKind::Major, f32::MIN);
    for root in 0..12 {
        for (profile, kind) in [(&MAJ, ScaleKind::Major), (&MIN, ScaleKind::Minor)] {
            let c = corr(profile, root);
            if c > best.2 {
                best = (root as u8, kind, c);
            }
        }
    }
    Some((best.0, best.1))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChordQuality {
    Major,
    Minor,
    Dim,
    Aug,
    Dom7,
    Maj7,
    Min7,
    Sus2,
    Sus4,
}

impl ChordQuality {
    pub const ALL: [ChordQuality; 9] = [
        ChordQuality::Major,
        ChordQuality::Minor,
        ChordQuality::Dim,
        ChordQuality::Aug,
        ChordQuality::Dom7,
        ChordQuality::Maj7,
        ChordQuality::Min7,
        ChordQuality::Sus2,
        ChordQuality::Sus4,
    ];

    pub fn suffix(self) -> &'static str {
        match self {
            ChordQuality::Major => "",
            ChordQuality::Minor => "m",
            ChordQuality::Dim => "dim",
            ChordQuality::Aug => "aug",
            ChordQuality::Dom7 => "7",
            ChordQuality::Maj7 => "maj7",
            ChordQuality::Min7 => "m7",
            ChordQuality::Sus2 => "sus2",
            ChordQuality::Sus4 => "sus4",
        }
    }

    pub fn intervals(self) -> &'static [u8] {
        match self {
            ChordQuality::Major => &[0, 4, 7],
            ChordQuality::Minor => &[0, 3, 7],
            ChordQuality::Dim => &[0, 3, 6],
            ChordQuality::Aug => &[0, 4, 8],
            ChordQuality::Dom7 => &[0, 4, 7, 10],
            ChordQuality::Maj7 => &[0, 4, 7, 11],
            ChordQuality::Min7 => &[0, 3, 7, 10],
            ChordQuality::Sus2 => &[0, 2, 7],
            ChordQuality::Sus4 => &[0, 5, 7],
        }
    }
}

/// A chord track entry; it lasts until the next entry.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Chord {
    pub time: f64,
    pub root: u8,
    pub quality: ChordQuality,
}

impl Chord {
    pub fn name(&self) -> String {
        format!("{}{}", NOTE_NAMES[usize::from(self.root % 12)], self.quality.suffix())
    }

    pub fn contains(&self, midi: i32) -> bool {
        let degree = (midi - i32::from(self.root)).rem_euclid(12) as u8;
        self.quality.intervals().contains(&degree)
    }

    /// Nearest chord tone: the "Chord Grid" snap target.
    pub fn snap(&self, midi: f32) -> f32 {
        let base = midi.floor() as i32;
        (base - 12..=base + 12)
            .filter(|m| self.contains(*m))
            .map(|m| m as f32)
            .min_by(|a, b| (a - midi).abs().total_cmp(&(b - midi).abs()))
            .unwrap_or_else(|| midi.round())
    }
}

/// Best chord for a pitch-class weight histogram.
pub fn match_chord(chroma: &[f32; 12]) -> Option<(u8, ChordQuality)> {
    let total: f32 = chroma.iter().sum();
    if total <= 0.0 {
        return None;
    }
    let mut best = (0u8, ChordQuality::Major, f32::MIN);
    for root in 0..12u8 {
        for q in ChordQuality::ALL {
            let inside: f32 = q.intervals().iter().map(|i| chroma[usize::from((root + i) % 12)]).sum();
            // Penalise energy outside the chord and silent chord tones.
            let missing = q
                .intervals()
                .iter()
                .filter(|i| chroma[usize::from((root + **i) % 12)] < total * 0.05)
                .count() as f32;
            let score = inside / total - missing * 0.2 + chroma[usize::from(root)] / total * 0.1
                - q.intervals().len() as f32 * 0.01;
            if score > best.2 {
                best = (root, q, score);
            }
        }
    }
    Some((best.0, best.1))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TempoPoint {
    pub beat: f64,
    pub bpm: f64,
    /// Glide linearly to the next point instead of jumping.
    pub ramp: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TempoMap {
    /// Sorted by beat; the first entry is always at beat 0.
    points: Vec<TempoPoint>,
    /// (beat, beats per bar), sorted; the first entry is at beat 0. Each change
    /// starts a new bar.
    signatures: Vec<(u32, u32)>,
    /// Time of beat 0 (bar 1), seconds.
    offset: f64,
}

impl Default for TempoMap {
    fn default() -> Self {
        TempoMap::constant(120.0)
    }
}

impl TempoMap {
    pub fn constant(bpm: f64) -> Self {
        let mut map = TempoMap { points: Vec::new(), signatures: vec![(0, 4)], offset: 0.0 };
        map.set(TempoPoint { beat: 0.0, bpm, ramp: false });
        map
    }

    pub fn points(&self) -> &[TempoPoint] {
        &self.points
    }

    /// One tempo for the whole song; signatures and bar 1 stay.
    pub fn set_single(&mut self, bpm: f64) {
        self.points.truncate(1);
        let first = TempoPoint { beat: 0.0, bpm, ramp: false };
        self.set(first);
    }

    pub fn signatures(&self) -> &[(u32, u32)] {
        &self.signatures
    }

    pub fn offset(&self) -> f64 {
        self.offset
    }

    /// Places bar 1 at `seconds` without touching the audio.
    pub fn set_offset(&mut self, seconds: f64) {
        self.offset = if seconds.is_finite() { seconds.clamp(0.0, 3600.0) } else { 0.0 };
    }

    /// Starts `beats` per bar at `beat`; a change that changes nothing is dropped.
    pub fn set_signature(&mut self, beat: u32, beats: u32) {
        let (beat, beats) = (beat.min(1_000_000), beats.clamp(1, 32));
        match self.signatures.binary_search_by_key(&beat, |s| s.0) {
            Ok(i) => self.signatures[i].1 = beats,
            Err(i) => self.signatures.insert(i, (beat, beats)),
        }
        // A repeat of the signature in force would still restart the bar, so
        // keep it only when it falls inside a bar.
        let mut i = 1;
        while i < self.signatures.len() {
            let (a, b) = (self.signatures[i - 1], self.signatures[i]);
            if a.1 == b.1 && (b.0 - a.0) % a.1 == 0 {
                self.signatures.remove(i);
            } else {
                i += 1;
            }
        }
    }

    /// Zero-based bar containing `beat`, its first beat and its length.
    pub fn bar_at(&self, beat: i64) -> (i64, i64, i64) {
        let beat = beat.max(0);
        let mut bars = 0i64;
        let mut i = 0;
        while let Some(next) = self.signatures.get(i + 1).filter(|n| i64::from(n.0) <= beat) {
            let (from, len) = self.signatures[i];
            let span = i64::from(next.0 - from);
            let len = i64::from(len);
            bars += (span + len - 1) / len;
            i += 1;
        }
        let (from, len) = (i64::from(self.signatures[i].0), i64::from(self.signatures[i].1));
        let into = (beat - from) / len;
        (bars + into, from + into * len, len)
    }

    /// First beat of the bar after the one containing `beat`.
    pub fn next_bar(&self, beat: i64) -> i64 {
        let (_, start, len) = self.bar_at(beat);
        let next = self.signatures.iter().map(|s| i64::from(s.0)).find(|b| *b > start);
        next.map_or(start + len, |n| n.min(start + len))
    }

    /// First beat of a zero-based bar.
    pub fn beat_of_bar(&self, bar: i64) -> i64 {
        let mut beat = 0;
        for _ in 0..bar.clamp(0, 100_000) {
            beat = self.next_bar(beat);
        }
        beat
    }

    /// Tempo assignment: makes `beat` fall at `seconds` by changing the tempo
    /// that leads up to it. The audio does not move.
    pub fn assign(&mut self, beat: f64, seconds: f64) -> Result<f64, String> {
        let from = self.points.iter().rev().find(|p| p.beat < beat).copied();
        let from = from.ok_or("choose a beat after bar 1, beat 1")?;
        let span = seconds - self.beat_to_seconds(from.beat);
        let bpm = (beat - from.beat) * 60.0 / span;
        if !(span > 0.0 && (20.0..=400.0).contains(&bpm)) {
            return Err("that would need a tempo outside 20-400 BPM".into());
        }
        // Changes in between would bend the line being drawn. v1.3.1: one at
        // `beat` itself is kept (it used to be deleted).
        let between = self.points.iter().rev().find(|p| p.beat > from.beat && p.beat < beat).copied();
        self.points.retain(|p| p.beat <= from.beat || p.beat >= beat);
        self.set(TempoPoint { beat: from.beat, bpm, ramp: false });
        // v1.3.1: pin the assigned beat, so assigning a later one does not move
        // it again. The tempo after it stays what it was, or carries on.
        if !self.points.iter().any(|p| p.beat == beat) {
            let after = between.unwrap_or(TempoPoint { beat, bpm, ramp: false });
            self.set(TempoPoint { beat, ..after });
        }
        Ok(bpm)
    }

    /// Inserts or replaces a point; values are clamped to sane ranges.
    pub fn set(&mut self, mut p: TempoPoint) {
        p.bpm = if p.bpm.is_finite() { p.bpm.clamp(20.0, 400.0) } else { 120.0 };
        p.beat = if p.beat.is_finite() { p.beat.clamp(0.0, 1e6) } else { 0.0 };
        match self.points.binary_search_by(|q| q.beat.total_cmp(&p.beat)) {
            Ok(i) => self.points[i] = p,
            Err(i) => self.points.insert(i, p),
        }
        if self.points[0].beat > 0.0 {
            let bpm = self.points[0].bpm;
            self.points.insert(0, TempoPoint { beat: 0.0, bpm, ramp: false });
        }
    }

    /// Seconds spanned from point `i` to `beat` (which lies in its segment).
    fn segment_seconds(&self, i: usize, beat: f64) -> f64 {
        let a = self.points[i];
        let d = beat - a.beat;
        match self.points.get(i + 1) {
            Some(b) if a.ramp && (b.bpm - a.bpm).abs() > 1e-6 => {
                // BPM linear in beats, so time integrates to a logarithm.
                let k = (b.bpm - a.bpm) / (b.beat - a.beat);
                60.0 / k * ((a.bpm + k * d) / a.bpm).ln()
            }
            _ => d * 60.0 / a.bpm,
        }
    }

    pub fn beat_to_seconds(&self, beat: f64) -> f64 {
        if beat < 0.0 {
            return self.offset + beat * 60.0 / self.points[0].bpm;
        }
        let mut t = self.offset;
        for i in 0..self.points.len() {
            match self.points.get(i + 1) {
                Some(next) if next.beat <= beat => t += self.segment_seconds(i, next.beat),
                _ => return t + self.segment_seconds(i, beat),
            }
        }
        t
    }

    pub fn seconds_to_beat(&self, seconds: f64) -> f64 {
        // Before bar 1 the first tempo continues backwards.
        if seconds < self.offset {
            return (seconds - self.offset) * self.points[0].bpm / 60.0;
        }
        let mut t = self.offset;
        for i in 0..self.points.len() {
            let a = self.points[i];
            let end = self.points.get(i + 1).map(|n| self.segment_seconds(i, n.beat));
            match end {
                Some(len) if t + len <= seconds => t += len,
                _ => {
                    let d = seconds - t;
                    return match self.points.get(i + 1) {
                        Some(b) if a.ramp && (b.bpm - a.bpm).abs() > 1e-6 => {
                            let k = (b.bpm - a.bpm) / (b.beat - a.beat);
                            a.beat + a.bpm * ((k * d / 60.0).exp() - 1.0) / k
                        }
                        _ => a.beat + d * a.bpm / 60.0,
                    };
                }
            }
        }
        0.0
    }

    /// Nearest grid line, with `division` steps per beat.
    pub fn snap_seconds(&self, seconds: f64, division: u32) -> f64 {
        let d = f64::from(division.max(1));
        self.beat_to_seconds((self.seconds_to_beat(seconds) * d).round() / d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_snapping() {
        let c = Scale { kind: ScaleKind::Major, ..Scale::default() };
        assert_eq!(c.snap(61.2), 62.0);
        assert_eq!(c.snap(64.4), 64.0);
        assert_eq!(note_name(69.0), "A4");
        assert_eq!(note_name(60.0), "C4");
    }

    #[test]
    fn tempo_map_round_trips_with_ramps() {
        let mut m = TempoMap::constant(120.0);
        m.set(TempoPoint { beat: 4.0, bpm: 120.0, ramp: true });
        m.set(TempoPoint { beat: 12.0, bpm: 60.0, ramp: false });
        for beat in [0.0, 1.5, 4.0, 7.25, 12.0, 20.0] {
            let back = m.seconds_to_beat(m.beat_to_seconds(beat));
            assert!((back - beat).abs() < 1e-6, "{beat} -> {back}");
        }
        assert!((m.beat_to_seconds(4.0) - 2.0).abs() < 1e-9);
    }
}
