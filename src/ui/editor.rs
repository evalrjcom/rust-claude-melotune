//! The note editor and track list: drawing and mouse/keyboard handling.

use super::state::{Drag, DragKind, State, Tool, CHORD_H, KEY_W, RULER_H};
use super::Msg;
use fltk::enums::{Color, Cursor, Event, Font, Key, Shortcut};
use fltk::{app, draw, prelude::*, widget::Widget};
use melotune::macros;
use melotune::model::{Note, Track};
use melotune::music::{self, NOTE_NAMES};
use std::cell::RefCell;
use std::rc::Rc;

const TRACK_COLORS: [(u8, u8, u8); 6] =
    [(240, 150, 60), (80, 190, 230), (150, 210, 90), (220, 110, 190), (240, 210, 80), (150, 140, 240)];

pub fn track_color(i: usize, shade: f32) -> Color {
    let (r, g, b) = TRACK_COLORS[i % TRACK_COLORS.len()];
    let f = |v: u8| (f32::from(v) * shade).clamp(0.0, 255.0) as u8;
    Color::from_rgb(f(r), f(g), f(b))
}

const BG: (u8, u8, u8) = (34, 36, 40);

fn rgb(c: (u8, u8, u8)) -> Color {
    Color::from_rgb(c.0, c.1, c.2)
}

fn draw_blob(s: &State, w: &Widget, ti: usize, track: &Track, n: &Note) {
    let (x0, x1) = (s.x_of(w.x(), n.start), s.x_of(w.x(), n.end()));
    if x1 < w.x() + KEY_W || x0 > w.x() + w.w() {
        return;
    }
    let selected = s.selection.contains(&n.id);
    let active = ti == s.active;
    let shade = if n.muted {
        0.35
    } else if selected {
        1.25
    } else if active {
        0.9
    } else {
        0.55
    };
    let a = &track.analysis;
    let voice = n.voice.and_then(|v| a.voices.get(v));
    let mid = s.y_of(w.y(), n.pitch);
    let width = (x1 - x0).max(2);
    let peak = n.rms.max(1e-4) * 2.0;
    let gain = 10f32.powf(n.gain_db / 20.0).min(2.0);
    // Only the visible columns are drawn.
    let from = (w.x() + KEY_W - x0).max(0);
    let to = (w.x() + w.w() - x0).min(width);
    for px in from..to {
        let frac = f64::from(px) / f64::from(width);
        let src = n.src_start as f64 + n.src_fraction(frac) * (n.src_end - n.src_start) as f64;
        let hop = a.hop.max(1) as f64;
        let level = match voice {
            Some(v) => {
                let i = (src - v.offset as f64).max(0.0) as usize;
                let seg = &v.audio[i.min(v.audio.len())..(i + a.hop).min(v.audio.len())];
                (seg.iter().map(|x| x * x).sum::<f32>() / seg.len().max(1) as f32).sqrt()
            }
            None => a.rms.get((src / hop) as usize).copied().unwrap_or(0.0),
        };
        let t = frac * n.length;
        let mut env = (level / peak).min(1.0) * gain;
        if n.fade_in > 0.0 {
            env *= (t / f64::from(n.fade_in)).min(1.0) as f32;
        }
        if n.fade_out > 0.0 {
            env *= ((n.length - t) / f64::from(n.fade_out)).clamp(0.0, 1.0) as f32;
        }
        let half = (f64::from(env.min(1.4)) * s.row * 0.8).max(1.0) as i32;
        let sib = voice.is_none() && a.sibilant.get((src / hop) as usize).copied().unwrap_or(false);
        draw::set_draw_color(if sib {
            Color::from_rgb(200, 200, 210)
        } else {
            track_color(ti, shade * 0.75)
        });
        draw::draw_line(x0 + px, mid - half, x0 + px, mid + half);
    }
    draw::set_draw_color(if selected { Color::White } else { track_color(ti, shade) });
    draw::draw_line(x0, mid - (s.row * 0.5) as i32, x0, mid + (s.row * 0.5) as i32);
    draw::draw_line(x1, mid - (s.row * 0.5) as i32, x1, mid + (s.row * 0.5) as i32);
    if selected {
        draw::draw_rect(x0, mid - (s.row * 0.5) as i32, width, (s.row as i32).max(4));
    }
    // Time handles.
    if !n.handles.is_empty() || (s.tool == Tool::Handles && selected) {
        draw::set_draw_color(Color::from_rgb(255, 220, 90));
        let half = (s.row * 0.8) as i32;
        for h in &n.handles {
            let hx = x0 + (f64::from(h.out) * f64::from(width)) as i32;
            draw::draw_line(hx, mid - half, hx, mid + half);
            draw::draw_rect_fill(hx - 3, mid - half - 3, 7, 6, Color::from_rgb(255, 220, 90));
        }
    }
    // Pitch curve.
    if track.algorithm.is_pitched() {
        // v1.1.0: cached, so playback repaints do not recompute every curve.
        let curve = s.curves.borrow_mut().get(a, n, s.project.sample_rate, s.project.a4);
        draw::set_draw_color(Color::from_rgb(255, 255, 255));
        let step = (curve.len() / width.max(1) as usize).max(1);
        let mut last: Option<(i32, i32)> = None;
        for (i, p) in curve.iter().enumerate().step_by(step) {
            let at = n.out_fraction(i as f64 / curve.len().max(1) as f64);
            let x = x0 + (at * f64::from(width)) as i32;
            let y = s.y_of(w.y(), *p);
            if let Some((lx, ly)) = last {
                draw::draw_line(lx, ly, x, y);
            }
            last = Some((x, y));
        }
        if width > 34 && s.row >= 11.0 {
            draw::set_font(Font::Helvetica, 10);
            let cents = ((n.pitch - n.pitch.round()) * 100.0).round() as i32;
            let label = if cents == 0 {
                music::note_name(n.pitch)
            } else {
                format!("{} {cents:+}", music::note_name(n.pitch))
            };
            draw::set_draw_color(Color::from_rgb(220, 220, 220));
            draw::draw_text(&label, x0 + 2, mid - (s.row * 0.55) as i32);
        }
    }
}

pub fn draw_editor(s: &State, w: &Widget) {
    let (x, y, wd, ht) = (w.x(), w.y(), w.w(), w.h());
    draw::push_clip(x, y, wd, ht);
    draw::draw_rect_fill(x, y, wd, ht, rgb(BG));
    let body = y + RULER_H + CHORD_H;
    // Pitch rows, tinted by the current scale.
    draw::push_clip(x, body, wd, ht - RULER_H - CHORD_H);
    let high = s.top.ceil() as i32 + 1;
    let low = s.pitch_of(y, y + ht).floor() as i32 - 1;
    let rows = s.row as i32 + 1;
    for m in low.max(0)..=high.min(127) {
        let degree = (m - i32::from(s.project.scale.root)).rem_euclid(12) as u8;
        let in_scale = s.project.scale.has(degree);
        let cy = s.y_of(y, m as f32);
        let color = if degree == 0 {
            (52, 55, 66)
        } else if in_scale {
            (44, 46, 52)
        } else {
            BG
        };
        draw::draw_rect_fill(x + KEY_W, cy - rows / 2, wd - KEY_W, rows, rgb(color));
        draw::set_draw_color(Color::from_rgb(55, 57, 62));
        draw::draw_line(x + KEY_W, cy - rows / 2, x + wd, cy - rows / 2);
    }
    // Chord grid: chord tones highlighted while Chord Grid snapping is on.
    if s.pitch_snap == Some(macros::Snap::ChordGrid) {
        for (i, c) in s.project.chords.iter().enumerate() {
            let from = s.x_of(x, c.time).max(x + KEY_W);
            // v1.3.1: the length is only worked out for the last chord; it was
            // recomputed for every chord on every repaint.
            let end = s.project.chords.get(i + 1).map_or_else(|| s.project.duration(), |n| n.time);
            let to = s.x_of(x, end).min(x + wd);
            if to > from {
                for m in low.max(0)..=high.min(127) {
                    if c.contains(m) {
                        draw::set_draw_color(Color::from_rgb(120, 105, 60));
                        draw::draw_line(from, s.y_of(y, m as f32), to, s.y_of(y, m as f32));
                    }
                }
            }
        }
    }
    draw::pop_clip();

    // Ruler and beat grid.
    draw::draw_rect_fill(x, y, wd, RULER_H, Color::from_rgb(55, 58, 64));
    let tempo = &s.project.tempo;
    let first = tempo.seconds_to_beat(s.scroll).floor().max(0.0) as i64;
    let last = tempo.seconds_to_beat(s.time_of(x, x + wd)).ceil() as i64;
    // v1.3.1: the width of one beat; with bar 1 moved the old figure included
    // the lead-in and the ruler never thinned out.
    let dense = s.pps * (tempo.beat_to_seconds(1.0) - tempo.beat_to_seconds(0.0)) < 14.0;
    draw::set_font(Font::Helvetica, 11);
    for beat in first..=last.min(first + 5000) {
        let (number, bar_start, _) = tempo.bar_at(beat);
        let on_bar = bar_start == beat;
        if dense && !on_bar {
            continue;
        }
        let bx = s.x_of(x, tempo.beat_to_seconds(beat as f64));
        if bx < x + KEY_W {
            continue;
        }
        draw::set_draw_color(if on_bar {
            Color::from_rgb(105, 108, 116)
        } else {
            Color::from_rgb(62, 65, 72)
        });
        draw::draw_line(bx, body, bx, y + ht);
        if on_bar && (!dense || number % 4 == 0) {
            draw::set_draw_color(Color::from_rgb(200, 200, 200));
            draw::draw_line(bx, y + 4, bx, y + RULER_H);
            // A signature change is labelled where it takes effect.
            let change = tempo.signatures().iter().skip(1).find(|c| i64::from(c.0) == beat);
            let label = match change {
                Some((_, beats)) => format!("{} ({beats}/4)", number + 1),
                None => (number + 1).to_string(),
            };
            draw::draw_text(&label, bx + 3, y + 15);
        }
    }
    if let Some((a, b)) = s.loop_range {
        let (la, lb) = (s.x_of(x, a).max(x + KEY_W), s.x_of(x, b));
        draw::draw_rect_fill(la, y + RULER_H - 5, (lb - la).max(0), 5, Color::from_rgb(90, 170, 255));
    }
    // Chord track.
    draw::draw_rect_fill(x, y + RULER_H, wd, CHORD_H, Color::from_rgb(46, 44, 38));
    for c in &s.project.chords {
        let cx = s.x_of(x, c.time);
        if cx >= x + KEY_W - 30 && cx < x + wd {
            draw::set_draw_color(Color::from_rgb(240, 210, 130));
            draw::draw_line(cx, y + RULER_H, cx, y + RULER_H + CHORD_H);
            draw::draw_text(&c.name(), cx + 4, y + RULER_H + 14);
        }
    }

    draw::push_clip(x + KEY_W, body, wd - KEY_W, ht - RULER_H - CHORD_H);
    // The active track is drawn last so it sits on top.
    let order = (0..s.project.tracks.len()).filter(|i| *i != s.active).chain(std::iter::once(s.active));
    for ti in order {
        if let Some(t) = s.project.tracks.get(ti).filter(|t| t.visible) {
            for n in t.notes.iter().filter(|n| n.live()) {
                draw_blob(s, w, ti, t, n);
            }
        }
    }
    // v1.4.0: the take being recorded.
    if let Some(take) = &s.take {
        let half = ((s.row * 0.35) as i32).max(2);
        for &(from, to, pitch) in &take.notes {
            let (x0, x1) = (s.x_of(x, from as f64 * take.hop), s.x_of(x, to as f64 * take.hop));
            if x1 >= x + KEY_W && x0 <= x + wd {
                let my = s.y_of(y, pitch);
                draw::draw_rect_fill(x0, my - half, (x1 - x0).max(2), half * 2, Color::from_rgb(235, 90, 80));
            }
        }
    }
    if let Drag::Band { x: ax, y: ay, to_x, to_y, .. } | Drag::Zoom { x: ax, y: ay, to_x, to_y } = s.drag {
        draw::set_draw_color(Color::White);
        draw::draw_rect(ax.min(to_x), ay.min(to_y), (ax - to_x).abs(), (ay - to_y).abs());
    }
    draw::pop_clip();

    // Keyboard.
    draw::push_clip(x, body, KEY_W, ht - RULER_H - CHORD_H);
    for m in low.max(0)..=high.min(127) {
        let black = [1, 3, 6, 8, 10].contains(&(m % 12));
        let cy = s.y_of(y, m as f32);
        let fill = if black { Color::from_rgb(40, 40, 40) } else { Color::from_rgb(215, 215, 215) };
        draw::draw_rect_fill(x, cy - rows / 2, KEY_W - 2, rows, fill);
        draw::set_draw_color(Color::from_rgb(120, 120, 120));
        draw::draw_line(x, cy - rows / 2, x + KEY_W - 2, cy - rows / 2);
        if m % 12 == 0 || s.row >= 16.0 {
            draw::set_font(Font::Helvetica, 10);
            draw::set_draw_color(if black { Color::White } else { Color::Black });
            draw::draw_text(&format!("{}{}", NOTE_NAMES[(m % 12) as usize], m / 12 - 1), x + 4, cy + 4);
        }
    }
    draw::pop_clip();

    let px = s.x_of(x, s.playhead);
    if px >= x + KEY_W && px <= x + wd {
        draw::set_draw_color(Color::from_rgb(255, 70, 70));
        draw::draw_line(px, y, px, y + ht);
    }
    if s.project.tracks.is_empty() && s.take.is_none() {
        draw::set_font(Font::Helvetica, 16);
        draw::set_draw_color(Color::from_rgb(180, 180, 180));
        draw::draw_text("File > Import audio (Ctrl+I), or Help > Load demo", x + KEY_W + 30, body + 60);
    }
    draw::pop_clip();
}

/// Topmost note under the cursor, preferring the active track.
fn hit(s: &State, w: &Widget, mx: i32, my: i32) -> Option<(usize, u64, i32, i32)> {
    let order = std::iter::once(s.active).chain((0..s.project.tracks.len()).filter(|i| *i != s.active));
    for ti in order {
        let Some(t) = s.project.tracks.get(ti).filter(|t| t.visible) else { continue };
        for n in t.notes.iter().rev().filter(|n| n.live()) {
            let (x0, x1) = (s.x_of(w.x(), n.start), s.x_of(w.x(), n.end()));
            let mid = s.y_of(w.y(), n.pitch);
            if mx >= x0 && mx <= x1.max(x0 + 3) && f64::from((my - mid).abs()) <= (s.row * 0.7).max(6.0) {
                return Some((ti, n.id, x0, x1));
            }
        }
    }
    None
}

/// Applies the current drag to the originals it started from.
fn drag_notes(s: &mut State, mx: i32, my: i32) {
    let Drag::Notes { x, y, kind, anchor, ref originals, ref mut changed, .. } = s.drag else { return };
    let (dx, dy) = (mx - x, y - my);
    // A few pixels of travel are needed before a click turns into an edit.
    if !*changed && dx.abs() < 4 && dy.abs() < 4 {
        return;
    }
    *changed = true;
    let originals = originals.clone();
    let dt = f64::from(dx) / s.pps;
    let semis = (f64::from(dy) / s.row) as f32;
    let fine = dy as f32;
    let tool = s.tool;
    let vertical = dy.abs() > dx.abs();
    let alt = app::event_state().contains(Shortcut::Alt);
    let anchor = originals.iter().find(|n| n.id == anchor).cloned();
    // Snapping is computed once on the grabbed note so intervals are preserved.
    let pitch_delta = match (&anchor, s.pitch_snap, tool) {
        (Some(a), Some(snap), Tool::Main) if !alt && semis.abs() >= 0.5 => {
            macros::snap_pitch(&s.project, a.pitch + semis, a.start + a.length / 2.0, snap) - a.pitch
        }
        (_, _, Tool::Main) if !alt && s.pitch_snap.is_some() => 0.0,
        _ => semis,
    };
    let time_delta = match &anchor {
        Some(a) if s.time_snap && !alt => s.project.tempo.snap_seconds(a.start + dt, s.division) - a.start,
        _ => dt,
    };
    let ids: Vec<u64> = originals.iter().map(|n| n.id).collect();
    let by_id: std::collections::HashMap<u64, Note> = originals.into_iter().map(|n| (n.id, n)).collect();
    s.project.edit(&ids, |n| {
        let Some(o) = by_id.get(&n.id) else { return };
        *n = o.clone();
        match (tool, kind) {
            (_, DragKind::FadeIn) => n.fade_in = (o.fade_in + dt as f32).clamp(0.0, o.length as f32),
            (_, DragKind::FadeOut) => n.fade_out = (o.fade_out - dt as f32).clamp(0.0, o.length as f32),
            (_, DragKind::LeftEdge) => {
                let d = time_delta.clamp(-o.start, o.length - 0.02);
                n.start = o.start + d;
                n.length = o.length - d;
            }
            (_, DragKind::RightEdge) => n.length = (o.length + dt).max(0.02),
            (Tool::Main, _) if vertical => n.pitch = o.pitch + pitch_delta,
            (Tool::Main | Tool::Timing, _) => n.start = o.start + time_delta,
            (Tool::Pitch, _) => n.pitch = o.pitch + fine / 200.0,
            (Tool::Modulation, _) => n.modulation = o.modulation + fine / 60.0,
            (Tool::Drift, _) => n.drift = o.drift + fine / 60.0,
            (Tool::Transition, _) => n.transition = o.transition + dt as f32,
            (Tool::Formant, _) => n.formant = o.formant + fine / 15.0,
            (Tool::Amplitude, _) => n.gain_db = o.gain_db + fine / 5.0,
            (Tool::Sibilant, _) => n.sibilant_db = o.sibilant_db + fine / 3.0,
            (Tool::Attack, _) => n.attack = o.attack + fine / 80.0,
            (Tool::LevelGlide, _) => n.level_glide = o.level_glide + dt as f32,
            (Tool::FormantGlide, _) => n.formant_glide = o.formant_glide + dt as f32,
            (Tool::Fade | Tool::Split | Tool::Handles | Tool::Zoom, _) => {}
        }
    });
}

/// Handles tool: grabs the handle under the cursor or makes one there;
/// a double-click removes it.
fn push_handle(s: &mut State, id: u64, mx: i32, x0: i32, x1: i32, double: bool) {
    s.selection = [id].into();
    let width = f64::from((x1 - x0).max(1));
    let Some(n) = s.project.note(id) else { return };
    let near = n.handles.iter().position(|h| (x0 + (f64::from(h.out) * width) as i32 - mx).abs() <= 5);
    if double {
        if let Some(i) = near {
            s.change(|p| {
                p.edit(&[id], |n| {
                    n.handles.remove(i);
                })
            });
        }
        return;
    }
    let before = Box::new(s.project.clone());
    let at = (f64::from(mx - x0) / width) as f32;
    let mut index = near;
    if index.is_none() {
        s.project.edit(&[id], |n| index = n.add_handle(at));
    }
    let from = index.and_then(|i| s.project.note(id)?.handles.get(i)).map(|h| h.out);
    if let (Some(index), Some(from)) = (index, from) {
        s.drag = Drag::Handle { id, index, x: mx, from, before };
    }
}

fn push(s: &mut State, w: &Widget, send: &app::Sender<Msg>) {
    let (mx, my) = (app::event_x(), app::event_y());
    let t = s.time_of(w.x(), mx).max(0.0);
    if my < w.y() + RULER_H {
        s.playhead = t;
        // v1.0.1: seek on release. Seeking now would restart playback, which
        // disables the editor and swallowed the rest of a loop-range drag.
        s.drag = Drag::Loop { from: t };
        return;
    }
    if my < w.y() + RULER_H + CHORD_H {
        send.send(Msg::EditChord(s.project.tempo.snap_seconds(t, 1).max(0.0)));
        return;
    }
    if mx < w.x() + KEY_W {
        return;
    }
    if s.tool == Tool::Zoom {
        if app::event_clicks() {
            s.fit(w.w(), w.h());
            s.drag = Drag::None;
        } else {
            s.drag = Drag::Zoom { x: mx, y: my, to_x: mx, to_y: my };
        }
        return;
    }
    let ctrl = app::event_state().intersects(Shortcut::Command | Shortcut::Shift);
    let Some((ti, id, x0, x1)) = hit(s, w, mx, my) else {
        let keep = if ctrl { s.selection.clone() } else { Default::default() };
        s.selection = keep.clone();
        s.drag = Drag::Band { x: mx, y: my, to_x: mx, to_y: my, keep };
        return;
    };
    s.active = ti;
    let double = app::event_clicks();
    if s.tool == Tool::Split {
        if double {
            // v1.0.1: the first click of a double-click has already split the
            // note. Take that back, then glue the note that was clicked.
            let target = match s.split_click.take() {
                Some(original) => {
                    let s = &mut *s;
                    s.history.cancel_last(&mut s.project);
                    original
                }
                None => id,
            };
            s.change(|p| {
                p.merge_with_next(target);
            });
        } else {
            let before = s.project.clone();
            s.split_click = None;
            if s.project.split_note(id, t).is_some() {
                s.history.push(before);
                s.dirty = true;
                s.split_click = Some(id);
            }
        }
        return;
    }
    if s.tool == Tool::Handles {
        push_handle(s, id, mx, x0, x1, double);
        return;
    }
    if double {
        match s.tool {
            Tool::Amplitude => s.change(|p| p.edit(&[id], |n| n.muted = !n.muted)),
            Tool::Main | Tool::Pitch => {
                let snap = s.pitch_snap.unwrap_or(macros::Snap::Chromatic);
                s.change(|p| macros::correct_pitch(p, &[id], 1.0, 0.0, snap));
            }
            _ => {}
        }
        return;
    }
    if ctrl {
        if !s.selection.remove(&id) {
            s.selection.insert(id);
        }
    } else if !s.selection.contains(&id) {
        s.selection = [id].into();
    }
    if !s.selection.contains(&id) {
        return;
    }
    let edge = ((x1 - x0) / 4).min(7);
    let kind = match s.tool {
        Tool::Fade if mx < (x0 + x1) / 2 => DragKind::FadeIn,
        Tool::Fade => DragKind::FadeOut,
        Tool::Timing if mx <= x0 + edge => DragKind::LeftEdge,
        Tool::Timing | Tool::Main if mx >= x1 - edge => DragKind::RightEdge,
        _ => DragKind::Move,
    };
    let chosen: Vec<u64> = s.selection.iter().copied().collect();
    let originals = s.project.notes_in(&chosen).cloned().collect();
    s.drag = Drag::Notes {
        x: mx,
        y: my,
        kind,
        anchor: id,
        originals,
        before: Box::new(s.project.clone()),
        changed: false,
    };
}

fn drag(s: &mut State, w: &Widget) {
    let (mx, my) = (app::event_x(), app::event_y());
    match &mut s.drag {
        Drag::Notes { .. } => drag_notes(s, mx, my),
        Drag::Band { x, y, to_x, to_y, keep } => {
            (*to_x, *to_y) = (mx, my);
            let (ax, ay, mut chosen) = (*x, *y, keep.clone());
            let (t0, t1) = (s.time_of(w.x(), ax.min(mx)), s.time_of(w.x(), ax.max(mx)));
            let (hi, lo) = (s.pitch_of(w.y(), ay.min(my)), s.pitch_of(w.y(), ay.max(my)));
            // The band reaches across every visible track.
            let visible = s.project.tracks.iter().filter(|t| t.visible).flat_map(|t| &t.notes);
            for n in visible.filter(|n| n.live()) {
                if n.start < t1 && n.end() > t0 && n.pitch <= hi + 0.5 && n.pitch >= lo - 0.5 {
                    chosen.insert(n.id);
                }
            }
            s.selection = chosen;
        }
        Drag::Loop { from } => {
            let from = *from;
            let to = s.time_of(w.x(), mx).max(0.0);
            s.loop_range = ((to - from).abs() > 0.05).then_some((from.min(to), from.max(to)));
        }
        Drag::Handle { id, index, x, from, .. } => {
            let (id, index, from, dx) = (*id, *index, *from, mx - *x);
            if let Some(length) = s.project.note(id).map(|n| n.length) {
                let to = from + (f64::from(dx) / (length * s.pps).max(1.0)) as f32;
                s.project.edit(&[id], |n| n.move_handle(index, to));
            }
        }
        Drag::Zoom { to_x, to_y, .. } => (*to_x, *to_y) = (mx, my),
        Drag::None => {}
    }
}

fn release(s: &mut State, w: &Widget, send: &app::Sender<Msg>) {
    match std::mem::replace(&mut s.drag, Drag::None) {
        Drag::Handle { before, .. } if !before.same_content(&s.project) => {
            s.history.push(*before);
            s.dirty = true;
        }
        Drag::Zoom { x, y, to_x, to_y } => {
            if (to_x - x).abs() < 6 && (to_y - y).abs() < 6 {
                let out = app::event_state().contains(Shortcut::Alt);
                s.zoom_step(if out { 1.0 / 1.6 } else { 1.6 }, w.x(), w.y(), x, y);
            } else {
                let time = (s.time_of(w.x(), x.min(to_x)), s.time_of(w.x(), x.max(to_x)));
                let pitch = (s.pitch_of(w.y(), y.max(to_y)), s.pitch_of(w.y(), y.min(to_y)));
                s.zoom_to(time, pitch, w.w(), w.h());
            }
        }
        // v1.0.1: dragging away and back again is not an edit.
        Drag::Notes { before, changed: true, .. } if !before.same_content(&s.project) => {
            s.history.push(*before);
            s.dirty = true;
        }
        Drag::Loop { .. } => send.send(Msg::Seek),
        _ => {}
    }
}

fn wheel(s: &mut State, w: &Widget) {
    // -1 for wheel up, +1 for wheel down.
    let dir: f64 = match app::event_dy() {
        app::MouseWheel::Up => -1.0,
        app::MouseWheel::Down => 1.0,
        _ => 0.0,
    };
    let state = app::event_state();
    if state.contains(Shortcut::Command) {
        let t = s.time_of(w.x(), app::event_x());
        s.pps = (s.pps * 1.2f64.powf(-dir)).clamp(5.0, 3000.0);
        s.scroll = (t - f64::from(app::event_x() - w.x() - KEY_W) / s.pps).max(0.0);
    } else if state.contains(Shortcut::Alt) {
        s.row = (s.row * 1.15f64.powf(-dir)).clamp(5.0, 60.0);
    } else if state.contains(Shortcut::Shift) {
        s.scroll = (s.scroll + dir * 80.0 / s.pps).max(0.0);
    } else {
        s.top = (s.top - dir as f32 * 2.0).clamp(12.0, 127.0);
    }
}

fn key(s: &mut State) -> bool {
    let shift = app::event_state().contains(Shortcut::Shift);
    let step = if shift { 0.1 } else { 1.0 };
    let ids: Vec<u64> = s.selection.iter().copied().collect();
    let k = app::event_key();
    if k == Key::Up || k == Key::Down {
        let d = if k == Key::Up { step } else { -step };
        if !ids.is_empty() {
            s.change(|p| p.edit(&ids, |n| n.pitch += d));
        }
    } else if k == Key::Left || k == Key::Right {
        let d = if k == Key::Right { 0.01 } else { -0.01 };
        if ids.is_empty() {
            s.scroll = (s.scroll + d * 50.0).max(0.0);
        } else {
            s.change(|p| p.edit(&ids, |n| n.start += d));
        }
    } else if k == Key::Escape {
        s.selection.clear();
    } else {
        return false;
    }
    true
}

pub fn attach_editor(w: &mut Widget, state: Rc<RefCell<State>>, send: app::Sender<Msg>) {
    let s = state.clone();
    w.draw(move |w| {
        // Skipped while another handler holds the state; it redraws afterwards.
        if let Ok(s) = s.try_borrow() {
            draw_editor(&s, w);
        }
    });
    w.handle(move |w, ev| {
        // v1.0.1: accept focus before borrowing. `take_focus` below re-enters this
        // handler while the state is borrowed, so focus was always refused and
        // the arrow keys and Escape never reached the editor.
        if matches!(ev, Event::Focus | Event::Unfocus) {
            return true;
        }
        let Ok(mut s) = state.try_borrow_mut() else { return false };
        // The view follows the take; nothing can be edited meanwhile.
        if s.take.is_some() && matches!(ev, Event::Push | Event::Drag | Event::Released | Event::KeyDown) {
            return false;
        }
        match ev {
            Event::Push => {
                let _ = w.take_focus();
                push(&mut s, w, &send);
            }
            Event::Drag => drag(&mut s, w),
            Event::Released => release(&mut s, w, &send),
            Event::MouseWheel => wheel(&mut s, w),
            Event::KeyDown => {
                if !key(&mut s) {
                    return false;
                }
            }
            Event::Enter => {
                if let Some(mut win) = w.window() {
                    win.set_cursor(Cursor::Default);
                }
                return true;
            }
            _ => return false,
        }
        drop(s);
        send.send(Msg::Refresh);
        true
    });
}

const ROW_H: i32 = 66;

pub fn attach_tracks(w: &mut Widget, state: Rc<RefCell<State>>, send: app::Sender<Msg>) {
    let s = state.clone();
    w.draw(move |w| {
        let Ok(s) = s.try_borrow() else { return };
        let (x, y, wd) = (w.x(), w.y(), w.w());
        draw::push_clip(x, y, wd, w.h());
        draw::draw_rect_fill(x, y, wd, w.h(), Color::from_rgb(46, 48, 54));
        for (i, t) in s.project.tracks.iter().enumerate() {
            let ry = y + i as i32 * ROW_H - scroll_for(&s, w.h());
            let fill = if i == s.active { Color::from_rgb(70, 74, 84) } else { Color::from_rgb(52, 55, 62) };
            draw::draw_rect_fill(x + 1, ry + 1, wd - 2, ROW_H - 2, fill);
            draw::draw_rect_fill(x + 1, ry + 1, 6, ROW_H - 2, track_color(i, 1.0));
            draw::set_font(Font::HelveticaBold, 12);
            draw::set_draw_color(Color::White);
            draw::draw_text(&t.name, x + 13, ry + 16);
            draw::set_font(Font::Helvetica, 11);
            draw::set_draw_color(Color::from_rgb(190, 190, 190));
            draw::draw_text(&format!("{}  {:+.0} dB", t.algorithm.name(), t.gain_db), x + 13, ry + 31);
            for (k, (label, on)) in
                [("Show", t.visible), ("Mute", t.mute), ("Solo", t.solo)].iter().enumerate()
            {
                let bx = x + 13 + k as i32 * 48;
                let color = if *on { Color::from_rgb(90, 160, 230) } else { Color::from_rgb(80, 82, 90) };
                draw::draw_rect_fill(bx, ry + 40, 44, 18, color);
                draw::set_draw_color(Color::White);
                draw::draw_text(label, bx + 8, ry + 53);
            }
        }
        draw::pop_clip();
    });
    w.handle(move |w, ev| {
        if ev != Event::Push {
            return false;
        }
        let Ok(mut s) = state.try_borrow_mut() else { return false };
        let offset = app::event_y() - w.y() + scroll_for(&s, w.h());
        let i = (offset / ROW_H) as usize;
        if offset < 0 || i >= s.project.tracks.len() {
            return true;
        }
        s.active = i;
        let in_row = offset % ROW_H;
        let col = (app::event_x() - w.x() - 13) / 48;
        if app::event_mouse_button() == app::MouseButton::Right {
            send.send(Msg::TrackMenu(i));
        } else if (40..58).contains(&in_row) && (0..3).contains(&col) {
            s.change(|p| {
                let t = &mut p.tracks[i];
                match col {
                    0 => t.visible = !t.visible,
                    1 => t.mute = !t.mute,
                    _ => t.solo = !t.solo,
                }
            });
        }
        drop(s);
        send.send(Msg::Refresh);
        true
    });
}

/// Keeps the active track row in view when there are more rows than fit.
fn scroll_for(s: &State, height: i32) -> i32 {
    (((s.active as i32 + 1) * ROW_H) - height).max(0)
}
