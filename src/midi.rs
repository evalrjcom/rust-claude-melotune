//! Audio-to-MIDI export (Standard MIDI File, format 1).

use crate::model::Project;
use std::io::{self, Write};
use std::path::Path;

const PPQ: f64 = 480.0;

fn var_len(out: &mut Vec<u8>, mut v: u32) {
    v = v.min(0x0FFF_FFFF);
    let mut bytes = [0u8; 4];
    let mut i = 3;
    bytes[i] = (v & 0x7F) as u8;
    while v > 0x7F {
        v >>= 7;
        i -= 1;
        bytes[i] = (v & 0x7F) as u8 | 0x80;
    }
    out.extend_from_slice(&bytes[i..]);
}

/// Serialises absolute-tick events into one MTrk chunk.
fn chunk(mut events: Vec<(u32, u8, Vec<u8>)>) -> Vec<u8> {
    // The middle key orders note-offs before note-ons on the same tick.
    events.sort_by_key(|e| (e.0, e.1));
    let mut body = Vec::new();
    let mut last = 0;
    for (tick, _, data) in events {
        var_len(&mut body, tick - last);
        body.extend(data);
        last = tick;
    }
    body.extend([0x00, 0xFF, 0x2F, 0x00]);
    let mut out = b"MTrk".to_vec();
    out.extend((body.len() as u32).to_be_bytes());
    out.extend(body);
    out
}

pub fn encode(project: &Project) -> Vec<u8> {
    // With bar 1 later than the start, a lead-in of whole bars holds the
    // earlier notes. v1.3.1: it has a tempo of its own that makes it last
    // exactly as long as the audio before bar 1, so both the bar lines and the
    // note times are right (they used to be shifted).
    let offset = project.tempo.offset().max(0.0);
    let bar = f64::from(project.tempo.signatures()[0].1);
    let lead = ((-project.tempo.seconds_to_beat(0.0)).max(0.0) / bar).ceil() * bar;
    let tick = |seconds: f64| {
        let beat = if lead > 0.0 && seconds < offset {
            seconds.max(0.0) / offset * lead
        } else {
            lead + project.tempo.seconds_to_beat(seconds)
        };
        (beat * PPQ).round().max(0.0) as u32
    };
    let set_tempo = |at: f64, us: f64| {
        let b = (us.round().clamp(1.0, f64::from(0x00FF_FFFF_u32)) as u32).to_be_bytes();
        ((at * PPQ) as u32, 0, vec![0xFF, 0x51, 0x03, b[1], b[2], b[3]])
    };
    let mut tempo = Vec::new();
    if lead > 0.0 {
        tempo.push(set_tempo(0.0, offset / lead * 1_000_000.0));
    }
    let beats = project.tempo.points();
    for (i, p) in beats.iter().enumerate() {
        // Ramps are approximated with one tempo event per beat.
        let mut list = vec![(p.beat, p.bpm)];
        if let (true, Some(next)) = (p.ramp, beats.get(i + 1)) {
            let mut b = p.beat + 1.0;
            while b < next.beat && list.len() < 4096 {
                list.push((b, p.bpm + (next.bpm - p.bpm) * (b - p.beat) / (next.beat - p.beat)));
                b += 1.0;
            }
        }
        for (beat, bpm) in list {
            tempo.push(set_tempo(beat + lead, 60_000_000.0 / bpm));
        }
    }
    for (beat, beats) in project.tempo.signatures() {
        let at = if *beat == 0 { 0.0 } else { f64::from(*beat) + lead };
        let bytes = vec![0xFF, 0x58, 0x04, (*beats).clamp(1, 32) as u8, 2, 24, 8];
        tempo.push(((at * PPQ) as u32, 0, bytes));
    }
    let mut chunks = vec![chunk(tempo)];
    for (i, t) in project.tracks.iter().enumerate() {
        // Channel 10 is reserved for drums.
        let drums = !t.algorithm.is_pitched();
        let channel: u8 = if drums { 9 } else { [0, 1, 2, 3, 4, 5, 6, 7, 8, 10, 11, 12, 13, 14, 15][i % 15] };
        let mut name = vec![0xFF, 0x03];
        // v1.0.1: cut long names between characters, not inside one.
        let mut cut = t.name.len().min(127);
        while !t.name.is_char_boundary(cut) {
            cut -= 1;
        }
        let label = &t.name.as_bytes()[..cut];
        name.push(label.len() as u8);
        name.extend_from_slice(label);
        let mut events = vec![(0, 0, name)];
        let mut played: Vec<(u8, u32, u32, u8)> = Vec::new();
        for n in t.notes.iter().filter(|n| !n.muted && n.live()) {
            let key = if drums { 38 } else { n.pitch.round().clamp(0.0, 127.0) as u8 };
            let velocity =
                (127.0 + 2.0 * (20.0 * n.rms.max(1e-5).log10() + n.gain_db)).clamp(1.0, 127.0) as u8;
            let on = tick(n.start);
            played.push((key, on, tick(n.end()).max(on + 1), velocity));
        }
        // v1.0.1: where notes of one pitch overlap, end the earlier one at the
        // next onset; otherwise its note-off silenced the later note.
        played.sort_unstable();
        played.dedup_by_key(|n| (n.0, n.1));
        for i in 0..played.len() {
            let (key, on, mut off, velocity) = played[i];
            if let Some(next) = played.get(i + 1).filter(|n| n.0 == key) {
                off = off.min(next.1);
            }
            events.push((on, 2, vec![0x90 | channel, key, velocity]));
            events.push((off, 1, vec![0x80 | channel, key, 0]));
        }
        chunks.push(chunk(events));
    }
    let mut out = b"MThd".to_vec();
    out.extend(6u32.to_be_bytes());
    out.extend(1u16.to_be_bytes());
    out.extend((chunks.len() as u16).to_be_bytes());
    out.extend((PPQ as u16).to_be_bytes());
    out.extend(chunks.into_iter().flatten());
    out
}

pub fn export(project: &Project, path: &Path) -> io::Result<()> {
    crate::project::guard_source(project, path)?; // v1.0.1: never overwrite a take
    let data = encode(project);
    crate::project::atomic_write(path, |f| f.write_all(&data))
}
