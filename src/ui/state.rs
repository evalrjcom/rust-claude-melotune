//! Editor state shared by the widgets, and the view transform.

use melotune::macros::Snap;
use melotune::model::{History, Note, Project};
use melotune::render::CurveCache;
use std::cell::RefCell;
use std::collections::HashSet;
use std::path::PathBuf;

pub const KEY_W: i32 = 46;
pub const RULER_H: i32 = 22;
pub const CHORD_H: i32 = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Main,
    Pitch,
    Modulation,
    Drift,
    Transition,
    Formant,
    Amplitude,
    Fade,
    Timing,
    Sibilant,
    Attack,
    Split,
    /// v1.3.0 tools follow, so the number keys keep their old meanings.
    Handles,
    LevelGlide,
    FormantGlide,
    Zoom,
}

impl Tool {
    pub const ALL: [Tool; 16] = [
        Tool::Main,
        Tool::Pitch,
        Tool::Modulation,
        Tool::Drift,
        Tool::Transition,
        Tool::Formant,
        Tool::Amplitude,
        Tool::Fade,
        Tool::Timing,
        Tool::Sibilant,
        Tool::Attack,
        Tool::Split,
        Tool::Handles,
        Tool::LevelGlide,
        Tool::FormantGlide,
        Tool::Zoom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Tool::Main => "Main",
            Tool::Pitch => "Pitch",
            Tool::Modulation => "Vibrato",
            Tool::Drift => "Drift",
            Tool::Transition => "Glide",
            Tool::Formant => "Formant",
            Tool::Amplitude => "Level",
            Tool::Fade => "Fade",
            Tool::Timing => "Time",
            Tool::Sibilant => "Sibilant",
            Tool::Attack => "Attack",
            Tool::Split => "Split",
            Tool::Handles => "Handles",
            Tool::LevelGlide => "Vol glide",
            Tool::FormantGlide => "Fmt glide",
            Tool::Zoom => "Magnify",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Tool::Main => {
                "Drag up/down for pitch, left/right for time, right edge to stretch. Double-click snaps."
            }
            Tool::Pitch => "Drag up/down to fine-tune pitch in cents.",
            Tool::Modulation => "Drag up for more vibrato, down for less.",
            Tool::Drift => "Drag up for more pitch drift, down to steady the note.",
            Tool::Transition => "Drag right to lengthen the glide from the previous note.",
            Tool::Formant => "Drag up/down to shift formants.",
            Tool::Amplitude => "Drag up/down for note level. Double-click mutes.",
            Tool::Fade => "Drag in the left half for fade-in, right half for fade-out.",
            Tool::Timing => "Drag an edge to stretch, the middle to move.",
            Tool::Sibilant => "Drag down to de-ess, up to emphasise sibilants.",
            Tool::Attack => "Drag up for a harder attack, down for a softer one.",
            Tool::Split => "Click to separate a note. Double-click glues it to the next.",
            Tool::Handles => {
                "Drag inside a note to stretch one part and squeeze the other. Double-click a handle removes it."
            }
            Tool::LevelGlide => "Drag right to glide the level in from the previous note.",
            Tool::FormantGlide => "Drag right to glide the formant in from the previous note.",
            Tool::Zoom => "Drag a box to zoom into it. Click zooms in, Alt-click out, double-click fits.",
        }
    }
}

#[derive(Clone, Copy)]
pub enum DragKind {
    Move,
    LeftEdge,
    RightEdge,
    FadeIn,
    FadeOut,
}

pub enum Drag {
    None,
    Notes {
        x: i32,
        y: i32,
        kind: DragKind,
        anchor: u64,
        originals: Vec<Note>,
        before: Box<Project>,
        changed: bool,
    },
    Band {
        x: i32,
        y: i32,
        to_x: i32,
        to_y: i32,
        keep: HashSet<u64>,
    },
    Loop {
        from: f64,
    },
    /// Dragging one time handle of one note.
    Handle {
        id: u64,
        index: usize,
        x: i32,
        /// Handle position when it was grabbed.
        from: f32,
        before: Box<Project>,
    },
    /// Magnify tool box.
    Zoom {
        x: i32,
        y: i32,
        to_x: i32,
        to_y: i32,
    },
}

/// The take being recorded, as shown in the editor (v1.4.0).
#[derive(Default)]
pub struct LiveTake {
    pub notes: Vec<melotune::analysis::LiveNote>,
    /// Pitch frames received and their length in seconds.
    pub frames: usize,
    pub hop: f64,
    pub seconds: f64,
}

pub struct State {
    pub take: Option<LiveTake>,
    pub project: Project,
    pub history: History,
    pub selection: HashSet<u64>,
    pub active: usize,
    pub tool: Tool,
    /// `None` switches pitch snapping off.
    pub pitch_snap: Option<Snap>,
    pub time_snap: bool,
    pub division: u32,
    pub scroll: f64,
    pub pps: f64,
    /// MIDI pitch at the top edge of the note area.
    pub top: f32,
    pub row: f64,
    pub playhead: f64,
    pub loop_range: Option<(f64, f64)>,
    pub looping: bool,
    pub click: bool,
    pub drag: Drag,
    /// Note separated by the last Split-tool click (see `editor::push`).
    pub split_click: Option<u64>,
    /// Filled while drawing, which only has shared access to the state.
    pub curves: RefCell<CurveCache>,
    pub path: Option<PathBuf>,
    pub dirty: bool,
}

impl State {
    pub fn new() -> State {
        State {
            take: None,
            project: Project::default(),
            history: History::default(),
            selection: HashSet::new(),
            active: 0,
            tool: Tool::Main,
            pitch_snap: Some(Snap::Chromatic),
            time_snap: false,
            division: 4,
            scroll: 0.0,
            pps: 140.0,
            top: 76.0,
            row: 20.0,
            playhead: 0.0,
            loop_range: None,
            looping: false,
            click: false,
            drag: Drag::None,
            split_click: None,
            curves: RefCell::default(),
            path: None,
            dirty: false,
        }
    }

    /// Records an undo step and applies `f`.
    pub fn change(&mut self, f: impl FnOnce(&mut Project)) {
        let before = self.project.clone();
        f(&mut self.project);
        // v1.0.1: no-op actions used to add empty undo steps, mark the project
        // unsaved and throw away the redo list.
        if !before.same_content(&self.project) {
            self.history.push(before);
            self.dirty = true;
        }
        self.prune();
    }

    /// Drops selections and indices that no longer exist.
    pub fn prune(&mut self) {
        let alive: HashSet<u64> = self
            .project
            .tracks
            .iter()
            .flat_map(|t| t.notes.iter().filter(|n| n.live()).map(|n| n.id))
            .collect();
        self.selection.retain(|id| alive.contains(id));
        self.active = self.active.min(self.project.tracks.len().saturating_sub(1));
    }

    /// Selected notes, or every note of the active track when none are.
    pub fn targets(&self) -> Vec<u64> {
        if !self.selection.is_empty() {
            return self.selection.iter().copied().collect();
        }
        self.project
            .tracks
            .get(self.active)
            .map(|t| t.notes.iter().filter(|n| n.live()).map(|n| n.id).collect())
            .unwrap_or_default()
    }

    /// Frames all notes of the visible tracks inside a `w` x `h` editor.
    pub fn fit(&mut self, w: i32, h: i32) {
        let (mut lo, mut hi) = (127.0f32, 0.0f32);
        let visible = self.project.tracks.iter().filter(|t| t.visible).flat_map(|t| &t.notes);
        for n in visible.filter(|n| n.live()) {
            lo = lo.min(n.pitch);
            hi = hi.max(n.pitch);
        }
        if lo > hi {
            (lo, hi) = (55.0, 72.0);
        }
        let rows = f64::from(hi - lo) + 5.0;
        self.row = (f64::from((h - RULER_H - CHORD_H).max(50)) / rows).clamp(6.0, 40.0);
        self.top = hi + 2.5;
        let secs = self.project.duration().max(4.0);
        self.pps = (f64::from((w - KEY_W).max(50)) / (secs * 1.02)).clamp(10.0, 1500.0);
        self.scroll = 0.0;
    }

    /// Magnify (v1.3.0): shows the box from (`t0`, `hi`) to (`t1`, `lo`) in a
    /// `w` x `h` editor.
    pub fn zoom_to(&mut self, (t0, t1): (f64, f64), (lo, hi): (f32, f32), w: i32, h: i32) {
        let width = f64::from((w - KEY_W).max(50));
        let height = f64::from((h - RULER_H - CHORD_H).max(50));
        self.pps = (width / (t1 - t0).max(0.001)).clamp(5.0, 3000.0);
        self.row = (height / f64::from(hi - lo).max(0.5)).clamp(5.0, 60.0);
        // Centred on the box, also when a zoom limit stops short of filling it.
        self.scroll = ((t0 + t1 - width / self.pps) / 2.0).max(0.0);
        let rows = (height / self.row) as f32;
        self.top = ((lo + hi + rows) / 2.0).clamp(12.0, 127.0);
    }

    /// One zoom step keeping the point under (`x`, `y`) still.
    pub fn zoom_step(&mut self, factor: f64, left: i32, top: i32, x: i32, y: i32) {
        let (t, p) = (self.time_of(left, x), self.pitch_of(top, y));
        self.pps = (self.pps * factor).clamp(5.0, 3000.0);
        self.row = (self.row * factor.sqrt()).clamp(5.0, 60.0);
        self.scroll = (t - f64::from(x - left - KEY_W) / self.pps).max(0.0);
        self.top = (p + (f64::from(y - top - RULER_H - CHORD_H) / self.row) as f32).clamp(12.0, 127.0);
    }

    pub fn x_of(&self, left: i32, t: f64) -> i32 {
        (f64::from(left + KEY_W) + (t - self.scroll) * self.pps).clamp(-30_000.0, 30_000.0) as i32
    }

    pub fn time_of(&self, left: i32, x: i32) -> f64 {
        self.scroll + f64::from(x - left - KEY_W) / self.pps
    }

    /// Screen y of the centre line of a pitch.
    pub fn y_of(&self, top: i32, pitch: f32) -> i32 {
        (f64::from(top + RULER_H + CHORD_H) + f64::from(self.top - pitch) * self.row)
            .clamp(-30_000.0, 30_000.0) as i32
    }

    pub fn pitch_of(&self, top: i32, y: i32) -> f32 {
        self.top - (f64::from(y - top - RULER_H - CHORD_H) / self.row) as f32
    }
}
