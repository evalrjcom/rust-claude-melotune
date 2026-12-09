//! Correct Pitch, Quantize Time and Leveling macros. All work across tracks.

use crate::model::{Note, Project};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Snap {
    Chromatic,
    Scale,
    ChordGrid,
}

fn unit(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Pitch a note would snap to under the given mode.
pub fn snap_pitch(project: &Project, pitch: f32, time: f64, snap: Snap) -> f32 {
    match snap {
        Snap::Chromatic => pitch.round(),
        Snap::Scale => project.scale.snap(pitch),
        Snap::ChordGrid => project
            .chords
            .iter()
            .rev()
            .find(|c| c.time <= time + 1e-6)
            .or_else(|| project.chords.first())
            .map_or_else(|| project.scale.snap(pitch), |c| c.snap(pitch)),
    }
}

/// `center` pulls pitch centres toward the grid, `drift` removes pitch drift;
/// both 0..1. Applied relative to the analysed original, so it is repeatable.
pub fn correct_pitch(project: &mut Project, ids: &[u64], center: f32, drift: f32, snap: Snap) {
    correct_pitch_beyond(project, ids, center, drift, snap, 0.0);
}

/// Shifts every listed pitched note by `cents` (v1.4.0). Returns how many.
pub fn shift_cents(project: &mut Project, ids: &[u64], cents: f32) -> usize {
    let ids = pitched_only(project, ids);
    if cents.is_finite() && cents != 0.0 {
        project.edit(&ids, |n| n.pitch += cents.clamp(-2400.0, 2400.0) / 100.0);
    }
    ids.len()
}

fn pitched_only(project: &Project, ids: &[u64]) -> Vec<u64> {
    // v1.3.1: one pass over the notes instead of a search per id.
    let pitched: std::collections::HashSet<u64> = project
        .tracks
        .iter()
        .filter(|t| t.algorithm.is_pitched())
        .flat_map(|t| t.notes.iter().filter(|n| n.live()).map(|n| n.id))
        .collect();
    ids.iter().copied().filter(|id| pitched.contains(id)).collect()
}

/// Longest silence between two notes that still count as back to back, seconds.
const JOINED: f64 = 0.05;
/// Sung pitches closer than this are heard as the same note, semitones.
const SAME_PITCH: f32 = 0.25;

/// Each note with the pitch it should be corrected to (v1.4.0). Back-to-back
/// notes sung at the same pitch share one target: on either side of a halfway
/// point they were pushed a semitone apart.
fn goals<'a>(project: &'a Project, ids: &[u64], snap: Snap) -> Vec<(&'a crate::model::Note, f32)> {
    let wanted: std::collections::HashSet<u64> = ids.iter().copied().collect();
    let middle = |n: &crate::model::Note| n.start + n.length / 2.0;
    let mut out = Vec::new();
    for track in &project.tracks {
        let mut notes: Vec<_> = track.notes.iter().filter(|n| n.live() && wanted.contains(&n.id)).collect();
        notes.sort_by(|a, b| a.voice.cmp(&b.voice).then(a.start.total_cmp(&b.start)));
        let joined = |a: &&crate::model::Note, b: &&crate::model::Note| {
            a.voice == b.voice && (b.start - a.end()).abs() < JOINED && (b.pitch - a.pitch).abs() < SAME_PITCH
        };
        for run in notes.chunk_by(joined) {
            let Some(anchor) = run.iter().max_by(|a, b| a.length.total_cmp(&b.length)) else { continue };
            let shared = snap_pitch(project, anchor.pitch, middle(anchor), snap);
            for &n in run {
                let own = snap_pitch(project, n.pitch, middle(n), snap);
                // Only close to the longest note, so a slow slide through a
                // run is not dragged along; and only if the grid at this time
                // (chords change) would give that pitch the same target.
                let follow = (n.pitch - anchor.pitch).abs() < SAME_PITCH
                    && snap_pitch(project, anchor.pitch, middle(n), snap) == shared;
                out.push((n, if follow { shared } else { own }));
            }
        }
    }
    out
}

/// `correct_pitch` that leaves alone any note already within `tolerance` cents
/// of its target, so good notes stay untouched audio (v1.4.0). Returns how many
/// notes were corrected.
pub fn correct_pitch_beyond(
    project: &mut Project,
    ids: &[u64],
    center: f32,
    drift: f32,
    snap: Snap,
    tolerance: f32,
) -> usize {
    let tolerance = if tolerance.is_finite() { tolerance.max(0.0) } else { 0.0 };
    let goals = goals(project, &pitched_only(project, ids), snap);
    let map: std::collections::HashMap<u64, f32> = goals
        .into_iter()
        .filter_map(|(n, goal)| {
            let off = (goal - n.pitch).abs() * 100.0;
            (tolerance == 0.0 || off > tolerance).then(|| (n.id, n.pitch + (goal - n.pitch) * unit(center)))
        })
        .collect();
    let ids: Vec<u64> = map.keys().copied().collect();
    project.edit(&ids, |n| {
        if let Some(p) = map.get(&n.id) {
            n.pitch = *p;
        }
        n.drift = 1.0 - unit(drift);
    });
    ids.len()
}

/// Moves note starts toward the grid (`division` steps per beat), or toward the
/// nearest note start of `reference` when given.
pub fn quantize_time(
    project: &mut Project,
    ids: &[u64],
    division: u32,
    amount: f32,
    reference: Option<usize>,
) {
    let refs: Vec<f64> = reference
        .and_then(|i| project.tracks.get(i))
        .map(|t| t.notes.iter().filter(|n| n.live()).map(|n| n.start).collect())
        .unwrap_or_default();
    let tempo = project.tempo.clone();
    let amount = f64::from(unit(amount));
    let skip = reference
        .and_then(|i| project.tracks.get(i))
        .map(|t| t.notes.iter().map(|n| n.id).collect::<std::collections::HashSet<_>>())
        .unwrap_or_default();
    let ids: Vec<u64> = ids.iter().copied().filter(|i| !skip.contains(i)).collect();
    project.edit(&ids, |n| {
        // v1.3.1: a reference track with no notes moves nothing; it used to
        // fall back to the tempo grid without saying so.
        let goal = if reference.is_none() {
            Some(tempo.snap_seconds(n.start, division))
        } else {
            // Only follow reference notes that are plausibly the same event.
            refs.iter()
                .copied()
                .min_by(|a, b| (a - n.start).abs().total_cmp(&(b - n.start).abs()))
                .filter(|g| (g - n.start).abs() < 0.3)
        };
        if let Some(goal) = goal {
            n.start += (goal - n.start) * amount;
        }
    });
}

/// Leveling: `quiet` raises notes below the median level, `loud` lowers notes
/// above it; both 0..1.
pub fn level(project: &mut Project, ids: &[u64], quiet: f32, loud: f32) {
    let db = |n: &Note| 20.0 * n.rms.max(1e-5).log10();
    let levels: Vec<f32> = project.notes_in(ids).map(db).collect();
    if levels.is_empty() {
        return;
    }
    let target = crate::dsp::median(&levels);
    project.edit(ids, |n| {
        let diff = target - db(n);
        let amount = if diff > 0.0 { unit(quiet) } else { unit(loud) };
        n.gain_db = (diff * amount).clamp(-18.0, 18.0);
    });
}
