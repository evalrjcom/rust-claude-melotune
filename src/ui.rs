//! Main window, menus, transport and background jobs.

mod audio;
mod autosave;
mod commands;
mod dialogs;
mod editor;
mod input_ui;
mod playback;
mod state;

use dialogs::{form, Field};
use fltk::enums::{Align, CallbackTrigger, Color, FrameType, Shortcut};
use fltk::{app, button, dialog, frame, group, menu, misc, prelude::*, valuator, widget::Widget, window};
use melotune::macros::{self, Snap};
use melotune::model::{Algorithm, Clipboard, History, Project, HARMONICS, MAX_TRACKS};
use melotune::music::{self, Chord, ChordQuality, ScaleKind, TempoPoint, Tuning, NOTE_NAMES};
use melotune::progress::Monitor;
use melotune::{analysis, demo, midi, project, recovery, render, wav, APP_NAME, VERSION};
use state::{State, Tool};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug)]
pub enum Msg {
    Refresh,
    New,
    Open,
    Save,
    SaveAs,
    Import,
    ExportWav,
    ExportMidi,
    Quit,
    Undo,
    Redo,
    SelectAll,
    Reset,
    Mute,
    Split,
    Merge,
    SetTool(Tool),
    CorrectPitch,
    ShiftPitch,
    Quantize,
    Level,
    ScaleEditor,
    DetectKey,
    TempoEditor,
    DetectTempo,
    DetectChords,
    EditChord(f64),
    SoundEditor,
    TrackMenu(usize),
    Play,
    Record,
    AudioInput,
    Seek,
    ToggleLoop,
    ToggleClick,
    ZoomFit,
    LoadDemo,
    Help,
    About,
    SnapChanged,
    Scrolled,
    Inspect(usize),
    Cancel,
    Recover,
    Tick,
    Space,
    Copy,
    Cut,
    Paste,
    Delete,
    RestoreDeleted,
    CustomScale,
    SetBarOne,
    AssignBeat,
    AutoStretch,
    Shortcuts,
}

/// Results from worker threads.
enum Job {
    Reanalysed(Box<Project>),
    Loaded {
        project: Box<Project>,
        path: Option<PathBuf>,
        errors: Vec<String>,
        replace: bool,
        dirty: bool,
    },
    Rendered {
        data: Vec<f32>,
        rate: u32,
        from: f64,
        range: (f64, f64),
        looping: bool,
    },
    Exported(String),
    Restored {
        project: Box<Project>,
        orphan: Box<recovery::Orphan>,
    },
    Cancelled,
    Failed(String),
    /// v1.4.0: something to do on the UI thread with a worker's result.
    Apply(Box<dyn FnOnce(&mut App) + Send>),
}

const INSPECTOR: [(&str, f64, f64, f64); 14] = [
    ("Pitch (MIDI)", 0.0, 127.0, 0.01),
    ("Start (s)", 0.0, 3600.0, 0.001),
    ("Length (s)", 0.01, 600.0, 0.001),
    ("Vibrato %", -200.0, 400.0, 1.0),
    ("Drift %", -200.0, 400.0, 1.0),
    ("Glide (ms)", 0.0, 1000.0, 1.0),
    ("Formant (st)", -12.0, 12.0, 0.1),
    ("Level (dB)", -60.0, 24.0, 0.1),
    ("Fade in (s)", 0.0, 30.0, 0.01),
    ("Fade out (s)", 0.0, 30.0, 0.01),
    ("Sibilant (dB)", -60.0, 12.0, 0.5),
    ("Attack %", -100.0, 100.0, 1.0),
    ("Vol glide (ms)", 0.0, 1000.0, 1.0),
    ("Fmt glide (ms)", 0.0, 1000.0, 1.0),
];

/// A second Space within this time returns to the first note.
const DOUBLE_SPACE: Duration = Duration::from_millis(400);

struct App {
    state: Rc<RefCell<State>>,
    send: app::Sender<Msg>,
    jobs_tx: mpsc::Sender<Job>,
    jobs_rx: mpsc::Receiver<Job>,
    window: window::Window,
    editor: Widget,
    tracks: Widget,
    inspector: Vec<valuator::ValueInput>,
    inspector_title: frame::Frame,
    /// Notes whose values the inspector is showing.
    inspected: Vec<u64>,
    status: frame::Frame,
    scrollbar: valuator::Scrollbar,
    snap: menu::Choice,
    grid: menu::Choice,
    tools: Vec<button::RadioButton>,
    player: Option<audio::Player>,
    live: playback::Live,
    recorder: Option<audio::Recorder>,
    /// Saved microphone / interface choice.
    input: melotune::input::Settings,
    meter: input_ui::MeterState,
    busy: bool,
    /// Watches the running worker, for the progress bar and Cancel.
    monitor: Arc<Monitor>,
    progress: misc::Progress,
    cancel: button::Button,
    /// The status row, re-laid out when the bar or Cancel appear.
    footer: group::Flex,
    autosave: autosave::Keeper,
    menu: menu::MenuBar,
    keys: melotune::shortcuts::Overrides,
    clipboard: Clipboard,
    last_space: Option<Instant>,
    /// The running job is a playback render, which Space may cancel.
    rendering: bool,
}

fn alert(text: &str) {
    // `@` starts an FLTK symbol escape in labels.
    dialog::alert_default(&text.replace('@', "@@"));
}

fn confirm(question: &str) -> bool {
    dialog::choice2_default(question, "Cancel", "Yes", "") == Some(1)
}

fn choose_file(
    kind: dialog::NativeFileChooserType,
    title: &str,
    filter: &str,
    preset: &str,
) -> Option<PathBuf> {
    let mut c = dialog::NativeFileChooser::new(kind);
    c.set_title(title);
    c.set_filter(filter);
    c.set_preset_file(preset);
    c.set_option(dialog::NativeFileChooserOptions::SaveAsConfirm);
    c.show();
    let p = c.filename();
    (!p.as_os_str().is_empty()).then_some(p)
}

// v1.0.1: the extension is always the expected one ("song.v2" saved without
// `.mtp` could not be reopened), and because the file dialog confirmed only the
// name typed, an existing file under the completed name is confirmed here.
fn with_extension(p: PathBuf, ext: &str) -> Option<PathBuf> {
    if p.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext)) {
        return Some(p);
    }
    let mut name = p.into_os_string();
    name.push(".");
    name.push(ext);
    let p = PathBuf::from(name);
    let question = || format!("{} exists. Overwrite it?", p.display()).replace('@', "@@");
    (!p.exists() || confirm(&question())).then_some(p)
}

/// Reads and analyses files off the UI thread.
fn load_files(mut base: Project, mut files: Vec<PathBuf>, algorithm: Algorithm, monitor: &Monitor) -> Job {
    let is_project = |f: &PathBuf| f.extension().is_some_and(|e| e.eq_ignore_ascii_case("mtp"));
    // v1.0.1: open the project first, so audio listed before it is not lost.
    files.sort_by_key(|f| !is_project(f));
    let mut errors = Vec::new();
    let mut opened = None;
    let mut added = false;
    for f in files {
        // v1.1.0: cancelling drops the whole batch; nothing is half-imported.
        if monitor.cancelled() {
            return Job::Cancelled;
        }
        if is_project(&f) {
            let loaded = match opened {
                Some(_) => Err("only one project can be opened at a time".to_string()),
                None => project::load_with(&f, monitor).map_err(|e| e.to_string()),
            };
            match loaded {
                Ok(p) => {
                    base = p;
                    opened = Some(f);
                }
                Err(e) => errors.push(format!("{}: {e}", f.display())),
            }
            continue;
        }
        let name = f.file_stem().map_or_else(|| "audio".into(), |s| s.to_string_lossy().into_owned());
        let result = wav::read(&f)
            .map_err(|e| e.to_string())
            .and_then(|a| base.add_track_with(&name, Some(f.clone()), a, algorithm, monitor));
        match result {
            Ok(_) => added = true,
            Err(e) => errors.push(format!("{}: {e}", f.display())),
        }
    }
    if monitor.cancelled() {
        return Job::Cancelled;
    }
    let replace = opened.is_some();
    // v1.0.1: tracks added on top of an opened project count as unsaved.
    Job::Loaded { project: Box::new(base), path: opened, errors, replace, dirty: replace && added }
}

impl App {
    fn status(&mut self, text: &str) {
        self.status.set_label(&format!("  {}", text.replace('@', "@@")));
        self.status.redraw();
    }

    /// Runs `work` on a thread; editing is blocked until it reports back.
    fn spawn(&mut self, label: &str, work: impl FnOnce(&Monitor) -> Job + Send + 'static) {
        self.start_job(label, true, work);
    }

    /// v1.4.0: finds something on a worker and applies it on the UI thread,
    /// unless Cancel was pressed meanwhile.
    fn detect<T: Send + 'static>(
        &mut self,
        label: &str,
        find: impl FnOnce() -> T + Send + 'static,
        apply: impl FnOnce(&mut App, T) + Send + 'static,
    ) {
        self.spawn(label, move |m| {
            let found = find();
            if m.cancelled() {
                return Job::Cancelled;
            }
            Job::Apply(Box::new(move |app: &mut App| apply(app, found)))
        });
    }

    fn start_job(
        &mut self,
        label: &str,
        cancellable: bool,
        work: impl FnOnce(&Monitor) -> Job + Send + 'static,
    ) {
        // A fresh monitor: cancelling one job cannot affect the next.
        self.monitor = Arc::new(Monitor::default());
        let monitor = self.monitor.clone();
        self.rendering = false;
        self.busy = true;
        self.status(label);
        let tx = self.jobs_tx.clone();
        let spawned = std::thread::Builder::new().name("melotune-worker".into()).spawn(move || {
            let job = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&monitor)))
                .unwrap_or_else(|_| Job::Failed("internal error while processing audio".into()));
            let _ = tx.send(job);
            app::awake();
        });
        if let Err(e) = spawned {
            self.busy = false;
            alert(&format!("Could not start worker: {e}"));
        }
        self.set_enabled(!self.busy);
        if self.busy {
            self.hide_meter(); // restores the bar's colour
            self.progress.set_value(0.0);
            self.progress.set_label("");
            if cancellable {
                self.cancel.activate();
            }
            self.show_footer(true, cancellable);
        }
    }

    /// v1.2.0: a Flex gives a widget that was hidden no place until it is laid
    /// out again; without this the bar and Cancel ended up behind the menu.
    fn show_footer(&mut self, bar: bool, cancel: bool) {
        if self.progress.visible() == bar && self.cancel.visible() == cancel {
            return;
        }
        if bar {
            self.progress.show();
        } else {
            self.progress.hide();
        }
        if cancel {
            self.cancel.show();
        } else {
            self.cancel.hide();
        }
        self.footer.layout();
        self.footer.redraw();
    }

    fn set_enabled(&mut self, on: bool) {
        for w in [&mut self.editor, &mut self.tracks] {
            if on {
                w.activate();
            } else {
                w.deactivate();
            }
        }
        // v1.4.0: disabling the editor hands the keyboard to a text box in the
        // inspector, where Ctrl+Z and the arrows would stay afterwards.
        if on {
            let _ = self.editor.take_focus();
        }
    }

    fn fit(&mut self) {
        let (w, h) = (self.editor.w(), self.editor.h());
        self.state.borrow_mut().fit(w, h);
    }

    /// Pushes state into the toolbar, inspector, scrollbar and title.
    fn refresh(&mut self) {
        let s = self.state.borrow();
        let first = s.selection.iter().min().and_then(|id| s.project.note(*id));
        self.inspected = s.selection.iter().copied().collect();
        let values: Option<[f64; 14]> = first.map(|n| {
            [
                f64::from(n.pitch),
                n.start,
                n.length,
                f64::from(n.modulation) * 100.0,
                f64::from(n.drift) * 100.0,
                f64::from(n.transition) * 1000.0,
                f64::from(n.formant),
                f64::from(n.gain_db),
                f64::from(n.fade_in),
                f64::from(n.fade_out),
                f64::from(n.sibilant_db),
                f64::from(n.attack) * 100.0,
                f64::from(n.level_glide) * 1000.0,
                f64::from(n.formant_glide) * 1000.0,
            ]
        });
        for (i, input) in self.inspector.iter_mut().enumerate() {
            match values {
                Some(v) => {
                    input.activate();
                    let step = INSPECTOR[i].3;
                    input.set_value((v[i] / step).round() * step);
                }
                None => {
                    input.set_value(0.0);
                    input.deactivate();
                }
            }
        }
        let title = match first {
            Some(n) if s.selection.len() == 1 => format!("Note {}", music::note_name(n.pitch)),
            Some(_) => format!("{} notes", s.selection.len()),
            None => "No selection".to_string(),
        };
        self.inspector_title.set_label(&title);
        let visible = f64::from((self.editor.w() - state::KEY_W).max(1)) / s.pps;
        let total = (s.project.duration() + visible * 0.5).max(visible);
        // The scrollbar works in milliseconds.
        self.scrollbar.set_bounds(0.0, ((total - visible) * 1000.0).max(0.0));
        self.scrollbar.set_slider_size((visible / total).clamp(0.05, 1.0) as f32);
        self.scrollbar.set_value(s.scroll * 1000.0);
        let name = s
            .path
            .as_ref()
            .and_then(|p| p.file_name())
            .map_or_else(|| "untitled".to_string(), |n| n.to_string_lossy().into_owned());
        let mark = if s.dirty { " *" } else { "" };
        self.window.set_label(&format!(
            "{APP_NAME} v{VERSION} - {name}{mark}  [{}, {:.1} BPM]",
            s.project.scale.name(),
            s.project.tempo.points()[0].bpm
        ));
        drop(s);
        self.window.redraw();
    }

    fn stop(&mut self) {
        self.player = None;
        // v1.4.0: frees the last render and the project copy it was made from.
        self.live.stopped();
    }

    fn play(&mut self) {
        if self.player.is_some() {
            self.stop();
            self.status("Stopped");
            return;
        }
        let Some(rate) = audio::output_rate() else {
            alert("No audio output device is available. File > Export WAV still works.");
            return;
        };
        let s = self.state.borrow();
        let p = s.project.clone();
        let range = match s.loop_range {
            Some(r) => r,
            None => (0.0, p.duration()),
        };
        let from = if s.playhead >= range.0 && s.playhead < range.1 - 0.01 { s.playhead } else { range.0 };
        let (looping, click) = (s.looping, s.click);
        let fixed = s.loop_range;
        drop(s);
        if range.1 <= range.0 {
            return;
        }
        self.live.started(p.clone(), click, fixed);
        let cache = self.live.cache.clone();
        self.spawn("Rendering...", move |m| match playback::render_song(&p, click, rate, &cache, m) {
            Some(data) => Job::Rendered { data, rate, from, range, looping },
            None => Job::Cancelled,
        });
        self.rendering = self.busy;
    }

    /// Space plays or stops; pressed twice quickly it returns to the first note.
    fn space(&mut self) {
        let now = Instant::now();
        let double = self.last_space.is_some_and(|t| now.duration_since(t) < DOUBLE_SPACE);
        self.last_space = (!double).then_some(now);
        // Imports, exports and analysis are never interrupted by Space.
        if self.busy && !self.rendering {
            return;
        }
        if self.busy {
            // The first press is still rendering: call it off.
            self.monitor.cancel();
        }
        if double {
            self.stop();
            self.go_to_first_note();
            self.status("Back to the first note");
        } else if !self.busy {
            self.play();
        }
    }

    fn go_to_first_note(&mut self) {
        let mut s = self.state.borrow_mut();
        let first = s
            .project
            .tracks
            .iter()
            .filter(|t| t.visible)
            .flat_map(|t| &t.notes)
            .filter(|n| n.live())
            .min_by(|a, b| a.start.total_cmp(&b.start))
            .map(|n| (n.start, n.pitch));
        let (start, pitch) = first.map_or((0.0, None), |f| (f.0, Some(f.1)));
        s.playhead = start;
        let visible = f64::from((self.editor.w() - state::KEY_W).max(1)) / s.pps;
        s.scroll = (start - visible * 0.1).max(0.0);
        // Bring the note into the pitch range too if it is out of view.
        if let Some(p) = pitch {
            let rows = (f64::from(self.editor.h() - state::RULER_H - state::CHORD_H) / s.row) as f32;
            if p > s.top - 1.0 || p < s.top - rows + 1.0 {
                s.top = (p + rows / 2.0).clamp(12.0, 127.0);
            }
        }
    }

    fn copy(&mut self) -> Vec<u64> {
        let ids: Vec<u64> = self.state.borrow().selection.iter().copied().collect();
        if ids.is_empty() {
            self.status("Select notes first");
        } else {
            self.clipboard = self.state.borrow().project.copy_notes(&ids);
            self.status(&format!("Copied {} note(s)", self.clipboard.len()));
        }
        ids
    }

    fn delete(&mut self, ids: &[u64]) {
        if !ids.is_empty() {
            let mut s = self.state.borrow_mut();
            s.drag = state::Drag::None;
            s.change(|p| p.delete_notes(ids));
        }
    }

    /// Pastes at the playhead, on the grid when time snap is on.
    fn paste(&mut self) {
        let mut ids = Vec::new();
        {
            let mut s = self.state.borrow_mut();
            let at = if s.time_snap {
                s.project.tempo.snap_seconds(s.playhead, s.division).max(0.0)
            } else {
                s.playhead
            };
            let clipboard = &self.clipboard;
            s.change(|p| ids = p.paste(clipboard, at));
            s.selection = ids.iter().copied().collect();
        }
        if ids.is_empty() {
            self.status("Nothing to paste: copy notes from a track of this project first");
        } else {
            self.status(&format!("Pasted {} note(s) at the playhead", ids.len()));
        }
    }

    fn record(&mut self) {
        if let Some(r) = self.recorder.take() {
            let rate = r.rate;
            let take = r.finish();
            self.hide_meter();
            // v1.2.0: say what is wrong with a take while it can still be redone.
            let warnings = melotune::input::take_warnings(&take.samples, rate, take.lost, take.clipped);
            let samples = take.samples;
            if samples.is_empty() {
                alert("Nothing was recorded.");
                return;
            }
            if !warnings.is_empty() {
                alert(&warnings.join("\n\n"));
            }
            let mut p = self.state.borrow().project.clone();
            // v1.1.0: no Cancel here, it would throw the take away.
            self.start_job("Analysing recording...", false, move |m| {
                let name = format!("Recording {}", p.tracks.len() + 1);
                let take = wav::Audio { sample_rate: rate, samples };
                match p.add_track_with(&name, None, take, Algorithm::Melodic, m) {
                    Ok(_) => Job::Loaded {
                        project: Box::new(p),
                        path: None,
                        errors: Vec::new(),
                        replace: false,
                        dirty: false,
                    },
                    Err(e) => Job::Failed(e),
                }
            });
            return;
        }
        // v1.0.1: check before recording; a take used to be discarded afterwards.
        if self.state.borrow().project.tracks.len() >= MAX_TRACKS {
            alert(&format!("The track limit of {MAX_TRACKS} is reached. Remove a track first."));
            return;
        }
        self.stop();
        self.start_recording();
    }

    fn finish_jobs(&mut self) {
        while let Ok(job) = self.jobs_rx.try_recv() {
            self.busy = false;
            self.set_enabled(true);
            self.show_footer(false, false);
            match job {
                Job::Loaded { project, path, errors, replace, dirty } => {
                    let first = {
                        let mut s = self.state.borrow_mut();
                        let first = replace || s.project.tracks.is_empty();
                        if replace {
                            // The previous work was discarded on purpose.
                            self.autosave.clear();
                            self.live = playback::Live::default();
                            s.history.clear();
                            s.project = *project;
                            s.path = path;
                            s.dirty = dirty;
                            s.selection.clear();
                            s.loop_range = None;
                            s.playhead = 0.0;
                        } else if project.tracks.len() > s.project.tracks.len() {
                            let old = std::mem::replace(&mut s.project, *project);
                            s.history.push(old);
                            s.active = s.project.tracks.len() - 1;
                            s.dirty = true;
                        }
                        s.prune();
                        first
                    };
                    if first {
                        self.fit();
                    }
                    // v1.1.0: protect a new recording right away.
                    self.autosave.soon();
                    self.status("Ready");
                    if !errors.is_empty() {
                        alert(&errors.join("\n"));
                    }
                }
                Job::Reanalysed(project) => {
                    let mut s = self.state.borrow_mut();
                    s.change(|p| *p = *project);
                    drop(s);
                    self.status("Ready");
                }
                Job::Exported(message) => self.status(&message),
                Job::Cancelled => self.status("Cancelled"),
                Job::Restored { project, orphan } => self.restore(*project, *orphan),
                // v1.3.0: a render called off just as it finished stays silent.
                Job::Rendered { .. } if self.monitor.cancelled() => {}
                Job::Rendered { data, rate, from, range, looping } => {
                    let at = |t: f64| (t * f64::from(rate)) as usize;
                    match audio::Player::start(data, at(from), (at(range.0), at(range.1)), looping) {
                        Ok(p) => {
                            self.player = Some(p);
                            self.status("Playing (edits are heard as you make them)");
                        }
                        Err(e) => alert(&format!("Cannot play: {e}")),
                    }
                }
                Job::Apply(act) => act(self),
                Job::Failed(e) => {
                    self.status("Failed");
                    alert(&e);
                }
            }
            self.refresh();
        }
    }

    /// True when it is fine to throw the current project away.
    fn may_discard(&self) -> bool {
        let dirty = self.state.borrow().dirty;
        !dirty || confirm("Discard unsaved changes?")
    }

    fn save(&mut self, ask: bool) {
        let current = self.state.borrow().path.clone();
        let path = match current {
            Some(p) if !ask => p,
            _ => {
                let Some(p) = choose_file(
                    dialog::NativeFileChooserType::BrowseSaveFile,
                    "Save project",
                    "MeloTune project\t*.mtp",
                    "song.mtp",
                ) else {
                    return;
                };
                let Some(p) = with_extension(p, "mtp") else { return };
                p
            }
        };
        // v1.4.0: written by a worker, so a large project does not freeze the
        // window. Editing waits until it is done.
        let mut copy = self.state.borrow().project.clone();
        self.start_job("Saving...", false, move |_| {
            let result = project::save(&mut copy, &path);
            Job::Apply(Box::new(move |app: &mut App| match result {
                Ok(()) => app.saved(&copy, path),
                Err(e) => alert(&format!("Save failed: {e}")),
            }))
        });
    }

    fn saved(&mut self, written: &Project, path: PathBuf) {
        {
            let mut s = self.state.borrow_mut();
            let s = &mut *s;
            // Saving may have given recordings a file of their own.
            for t in &mut s.project.tracks {
                if let Some(w) = written.tracks.iter().find(|w| Arc::ptr_eq(&w.audio, &t.audio)) {
                    t.path.clone_from(&w.path);
                }
            }
            s.history.adopt_paths(&s.project);
            s.path = Some(path);
            s.dirty = false;
        }
        self.autosave.clear();
        self.status("Saved");
    }

    fn pick_algorithm(&self) -> Option<Algorithm> {
        let v = form(
            "Detection algorithm",
            &[Field::Choice {
                label: "Algorithm",
                options: Algorithm::ALL.iter().map(|a| a.name().to_string()).collect(),
                value: 0,
            }],
        )?;
        Algorithm::ALL.get(v[0] as usize).copied()
    }

    fn import(&mut self) {
        let mut c = dialog::NativeFileChooser::new(dialog::NativeFileChooserType::BrowseMultiFile);
        c.set_title("Import WAV audio");
        c.set_filter("WAV audio\t*.{wav,WAV}");
        c.show();
        let files = c.filenames();
        if files.is_empty() {
            return;
        }
        let Some(alg) = self.pick_algorithm() else { return };
        let base = self.state.borrow().project.clone();
        self.spawn("Analysing...", move |m| load_files(base, files, alg, m));
    }

    fn export_wav(&mut self) {
        let Some(v) = form(
            "Export audio",
            &[
                Field::Choice {
                    label: "Format",
                    options: ["16-bit PCM", "24-bit PCM", "32-bit float"].map(String::from).to_vec(),
                    value: 1,
                },
                Field::Choice {
                    label: "Source",
                    options: ["Mix", "Active track only"].map(String::from).to_vec(),
                    value: 0,
                },
            ],
        ) else {
            return;
        };
        let Some(path) = choose_file(
            dialog::NativeFileChooserType::BrowseSaveFile,
            "Export WAV",
            "WAV audio\t*.wav",
            "export.wav",
        ) else {
            return;
        };
        let Some(path) = with_extension(path, "wav") else { return };
        let depth = [wav::Depth::Pcm16, wav::Depth::Pcm24, wav::Depth::Float32][(v[0] as usize).min(2)];
        let (p, active) = {
            let s = self.state.borrow();
            (s.project.clone(), (v[1] as usize == 1).then_some(s.active))
        };
        // Exporting over a source file would destroy the original recording.
        if project::is_source(&p, &path) {
            alert("That file is the source of a track. Choose a different name.");
            return;
        }
        let cache = self.live.cache.clone();
        // v1.0.1: rendering runs on a worker; long exports froze the window.
        self.spawn("Exporting...", move |m| {
            let samples = match active.and_then(|i| p.tracks.get(i)) {
                // v1.3.1: shows progress and can be cancelled, like the mix.
                Some(t) => {
                    m.stage("Rendering", t.notes.len());
                    let done = playback::lock(&cache).track(t, p.sample_rate, p.a4, m);
                    done.map(|d| d.to_vec())
                }
                None => render::mix_cached(&p, m, &mut playback::lock(&cache)),
            };
            let Some(samples) = samples.filter(|_| !m.cancelled()) else { return Job::Cancelled };
            if samples.is_empty() {
                return Job::Failed("Nothing to export: every track is muted or empty.".into());
            }
            // v1.0.1: say so when a PCM export had to clip.
            let clipped = match depth {
                wav::Depth::Float32 => 0,
                _ => samples.iter().filter(|v| v.abs() > 1.0).count(),
            };
            match wav::write(&path, &wav::Audio { sample_rate: p.sample_rate, samples }, depth) {
                Ok(()) if clipped > 0 => Job::Exported(format!(
                    "Exported, but {clipped} samples clipped: lower the track volume or use 32-bit float"
                )),
                Ok(()) => Job::Exported("Exported audio".into()),
                Err(e) => Job::Failed(format!("Export failed: {e}")),
            }
        });
    }

    fn export_midi(&mut self) {
        let Some(path) = choose_file(
            dialog::NativeFileChooserType::BrowseSaveFile,
            "Export MIDI",
            "MIDI file\t*.mid",
            "export.mid",
        ) else {
            return;
        };
        let Some(path) = with_extension(path, "mid") else { return };
        let result = midi::export(&self.state.borrow().project, &path);
        match result {
            Ok(()) => self.status("Exported MIDI"),
            Err(e) => alert(&format!("Export failed: {e}")),
        }
    }

    fn correct_pitch(&mut self) {
        let current = match self.state.borrow().pitch_snap {
            Some(Snap::Scale) => 1,
            Some(Snap::ChordGrid) => 2,
            _ => 0,
        };
        let Some(v) = form(
            "Correct Pitch macro",
            &[
                Field::Slider { label: "Pitch center %", min: 0.0, max: 100.0, step: 1.0, value: 100.0 },
                Field::Slider { label: "Pitch drift %", min: 0.0, max: 100.0, step: 1.0, value: 40.0 },
                Field::Choice {
                    label: "Snap to",
                    options: ["Chromatic", "Scale", "Chord Grid"].map(String::from).to_vec(),
                    value: current,
                },
                // v1.4.0: good notes are left exactly as recorded. These defaults
                // were chosen by ear to avoid an autotuned sound.
                Field::Number { label: "Skip if within (cents)", min: 0.0, max: 100.0, value: 20.0 },
            ],
        ) else {
            return;
        };
        let snap = [Snap::Chromatic, Snap::Scale, Snap::ChordGrid][(v[2] as usize).min(2)];
        let ids = self.state.borrow().targets();
        let (center, drift) = (v[0] as f32 / 100.0, v[1] as f32 / 100.0);
        let mut fixed = 0;
        self.state.borrow_mut().change(|p| {
            fixed = macros::correct_pitch_beyond(p, &ids, center, drift, snap, v[3] as f32);
        });
        self.status(&format!("Corrected {fixed} note(s)"));
    }

    /// v1.4.0: moves the selection (or the whole track) by a number of cents.
    fn shift_pitch(&mut self) {
        let Some(v) = form(
            "Shift pitch (100 cents = 1 semitone)",
            &[Field::Number { label: "Cents (+ up, - down)", min: -2400.0, max: 2400.0, value: 0.0 }],
        ) else {
            return;
        };
        let ids = self.state.borrow().targets();
        let mut moved = 0;
        self.state.borrow_mut().change(|p| moved = macros::shift_cents(p, &ids, v[0] as f32));
        self.status(&format!("Shifted {moved} note(s) by {:+.0} cents", v[0]));
    }

    fn quantize(&mut self) {
        let mut references = vec!["Tempo grid".to_string()];
        references.extend(self.state.borrow().project.tracks.iter().map(|t| format!("Track: {}", t.name)));
        let Some(v) = form(
            "Quantize Time macro",
            &[
                Field::Slider { label: "Intensity %", min: 0.0, max: 100.0, step: 1.0, value: 100.0 },
                Field::Choice {
                    label: "Grid",
                    options: ["1/4", "1/8", "1/12 (triplet)", "1/16", "1/32"]
                        .map(|s| s.replace('/', ":"))
                        .to_vec(),
                    value: 1,
                },
                Field::Choice { label: "Reference", options: references, value: 0 },
            ],
        ) else {
            return;
        };
        let division = [1, 2, 3, 4, 8][(v[1] as usize).min(4)];
        let reference = (v[2] as usize).checked_sub(1);
        let ids = self.state.borrow().targets();
        self.state
            .borrow_mut()
            .change(|p| macros::quantize_time(p, &ids, division, v[0] as f32 / 100.0, reference));
    }

    fn level(&mut self) {
        let Some(v) = form(
            "Leveling macro",
            &[
                Field::Slider { label: "Make quiet louder %", min: 0.0, max: 100.0, step: 1.0, value: 60.0 },
                Field::Slider { label: "Make loud quieter %", min: 0.0, max: 100.0, step: 1.0, value: 60.0 },
            ],
        ) else {
            return;
        };
        let ids = self.state.borrow().targets();
        self.state.borrow_mut().change(|p| macros::level(p, &ids, v[0] as f32 / 100.0, v[1] as f32 / 100.0));
    }

    fn scale_editor(&mut self) {
        let (scale, a4) = {
            let s = self.state.borrow();
            (s.project.scale, s.project.a4)
        };
        let Some(v) = form(
            "Key, scale and tuning",
            &[
                Field::Choice {
                    label: "Root",
                    options: NOTE_NAMES.map(String::from).to_vec(),
                    value: usize::from(scale.root),
                },
                Field::Choice {
                    label: "Scale",
                    options: ScaleKind::ALL.iter().map(|k| k.name().to_string()).collect(),
                    value: ScaleKind::ALL.iter().position(|k| *k == scale.kind).unwrap_or(0),
                },
                Field::Choice {
                    label: "Tuning",
                    options: Tuning::ALL.iter().map(|t| t.name().to_string()).collect(),
                    value: Tuning::ALL.iter().position(|t| *t == scale.tuning).unwrap_or(0),
                },
                Field::Slider { label: "A4 (Hz)", min: 415.0, max: 466.0, step: 0.5, value: f64::from(a4) },
            ],
        ) else {
            return;
        };
        self.state.borrow_mut().change(|p| {
            p.scale.root = v[0] as u8 % 12;
            p.scale.kind = ScaleKind::ALL[(v[1] as usize).min(ScaleKind::ALL.len() - 1)];
            p.scale.tuning = Tuning::ALL[(v[2] as usize).min(Tuning::ALL.len() - 1)];
            // Existing analysis keeps its pitches; shift them to the new reference.
            let shift = 12.0 * (p.a4 / v[3] as f32).log2();
            p.a4 = v[3] as f32;
            for n in p.tracks.iter_mut().flat_map(|t| &mut t.notes) {
                n.pitch += shift;
                n.pitch_orig += shift;
            }
        });
    }

    fn detect_key(&mut self) {
        // v1.4.0: detection runs on a worker.
        let p = self.state.borrow().project.clone();
        let find = move || {
            music::detect_key(
                p.tracks
                    .iter()
                    .filter(|t| t.algorithm.is_pitched())
                    .flat_map(|t| t.notes.iter().filter(|n| n.live()).map(|n| (n.pitch, n.length as f32))),
            )
        };
        self.detect("Detecting key...", find, |app, found| {
            app.status("Ready");
            let Some((root, kind)) = found else {
                return alert("There are no pitched notes to analyse.");
            };
            app.state.borrow_mut().change(|p| {
                p.scale.root = root;
                p.scale.kind = kind;
            });
            let name = app.state.borrow().project.scale.name();
            app.status(&format!("Detected key: {name}"));
        });
    }

    fn detect_chords(&mut self) {
        let p = self.state.borrow().project.clone();
        self.detect(
            "Detecting chords...",
            move || analysis::detect_chords(&p),
            |app, chords| {
                app.state.borrow_mut().change(|p| p.chords = chords);
                app.status("Ready");
            },
        );
    }

    fn tempo_editor(&mut self) {
        let (map, beat, beats) = {
            let s = self.state.borrow();
            let tempo = &s.project.tempo;
            let (_, start, beats) = tempo.bar_at(tempo.seconds_to_beat(s.playhead).floor() as i64);
            (tempo.clone(), start, beats)
        };
        let at = beat as f64;
        let current = map.points().iter().rev().find(|p| p.beat <= at).copied().unwrap_or(map.points()[0]);
        let Some(v) = form(
            "Tempo and time signature at playhead bar",
            &[
                // v1.3.1: the full ranges the map allows; a narrower slider
                // silently lowered a faster tempo or a longer bar on OK.
                Field::Slider { label: "BPM", min: 20.0, max: 400.0, step: 0.1, value: current.bpm },
                Field::Choice {
                    label: "To next change",
                    options: ["Hold (sudden)", "Ramp (gradual)"].map(String::from).to_vec(),
                    value: usize::from(current.ramp),
                },
                Field::Slider { label: "Beats per bar", min: 1.0, max: 32.0, step: 1.0, value: beats as f64 },
                Field::Choice {
                    label: "Audio",
                    options: ["Stays where it is", "Stretches with the tempo"].map(String::from).to_vec(),
                    value: 0,
                },
            ],
        ) else {
            return;
        };
        let ramp = v[1] as usize == 1;
        let mut fits = true;
        self.state.borrow_mut().change(|p| {
            let mut tempo = p.tempo.clone();
            tempo.set_signature(u32::try_from(beat).unwrap_or(0), v[2] as u32);
            // v1.3.1: only a changed tempo adds a point. Changing just the
            // signature in the middle of a ramp used to bend the ramp.
            if (v[0] - current.bpm).abs() > 0.05 || ramp != current.ramp {
                tempo.set(TempoPoint { beat: at, bpm: v[0], ramp });
            }
            if v[3] as usize == 1 {
                fits = p.retime(tempo);
            } else {
                p.tempo = tempo;
            }
        });
        if !fits {
            alert("That tempo would stretch notes beyond the timeline. Nothing was changed.");
        }
    }

    /// Tempo assignment: says which bar and beat the playhead is on.
    fn assign_beat(&mut self) {
        let (map, time) = {
            let s = self.state.borrow();
            (s.project.tempo.clone(), s.playhead)
        };
        let nearest = map.seconds_to_beat(time).round().max(1.0) as i64;
        let (bar, start, _) = map.bar_at(nearest);
        let Some(v) = form(
            "The playhead is on",
            &[
                Field::Slider { label: "Bar", min: 1.0, max: 999.0, step: 1.0, value: (bar + 1) as f64 },
                Field::Slider {
                    label: "Beat",
                    min: 1.0,
                    max: 32.0,
                    step: 1.0,
                    value: (nearest - start + 1) as f64,
                },
            ],
        ) else {
            return;
        };
        let beat = map.beat_of_bar(v[0] as i64 - 1) + v[1] as i64 - 1;
        let mut tempo = map;
        match tempo.assign(beat as f64, time) {
            Ok(bpm) => {
                self.state.borrow_mut().change(|p| p.tempo = tempo);
                self.status(&format!("Tempo set to {bpm:.2} BPM; the audio has not moved"));
            }
            Err(e) => alert(&format!("Cannot assign that beat: {e}.")),
        }
    }

    /// Finds the active track's tempo on a worker, then calls `then`.
    fn with_track_tempo(&mut self, then: impl FnOnce(&mut App, usize, Option<f64>) + Send + 'static) {
        let Some((index, audio)) = ({
            let s = self.state.borrow();
            s.project.tracks.get(s.active).map(|t| (s.active, t.audio.clone()))
        }) else {
            return;
        };
        self.detect(
            "Detecting tempo...",
            move || analysis::detect_tempo(&audio),
            move |app, found| {
                app.status("Ready");
                then(app, index, found);
            },
        );
    }

    /// Stretches the active track from its own tempo to the song's.
    fn auto_stretch(&mut self) {
        self.with_track_tempo(|app, index, found| app.ask_stretch(index, found));
    }

    fn ask_stretch(&mut self, index: usize, found: Option<f64>) {
        let song = self.state.borrow().project.tempo.points()[0].bpm;
        let title = match found {
            Some(_) => format!("Fit this track to {song:.1} BPM"),
            None => format!("No tempo found - enter it ({song:.1} BPM song)"),
        };
        let Some(v) = form(
            &title,
            &[Field::Slider {
                label: "Track tempo (BPM)",
                min: 20.0,
                max: 400.0,
                step: 0.1,
                value: found.unwrap_or(song),
            }],
        ) else {
            return;
        };
        let mut fits = true;
        self.state.borrow_mut().change(|p| fits = p.stretch_track(index, v[0]));
        if !fits {
            alert("That would stretch notes beyond the timeline. Nothing was changed.");
        }
    }

    fn detect_tempo(&mut self) {
        self.with_track_tempo(|app, _, found| match found {
            Some(bpm) => {
                // v1.3.0: keeps time signatures and the position of bar 1.
                app.state.borrow_mut().change(|p| p.tempo.set_single(bpm));
                app.status(&format!("Detected tempo: {bpm} BPM"));
            }
            None => alert("Could not find a tempo in the active track (needs 3 s of rhythmic audio)."),
        });
    }

    fn edit_chord(&mut self, time: f64) {
        let existing = {
            let s = self.state.borrow();
            s.project.chords.iter().find(|c| (c.time - time).abs() < 0.05).copied()
        };
        let mut roots = NOTE_NAMES.map(String::from).to_vec();
        roots.push("(remove)".into());
        let Some(v) = form(
            "Chord track entry",
            &[
                Field::Choice {
                    label: "Root",
                    options: roots,
                    value: existing.map_or(0, |c| usize::from(c.root)),
                },
                Field::Choice {
                    label: "Quality",
                    options: ChordQuality::ALL
                        .iter()
                        .map(|q| if q.suffix().is_empty() { "major".into() } else { q.suffix().to_string() })
                        .collect(),
                    value: existing
                        .and_then(|c| ChordQuality::ALL.iter().position(|q| *q == c.quality))
                        .unwrap_or(0),
                },
            ],
        ) else {
            return;
        };
        self.state.borrow_mut().change(|p| {
            p.chords.retain(|c| (c.time - time).abs() >= 0.05);
            if (v[0] as usize) < 12 {
                let quality = ChordQuality::ALL[(v[1] as usize).min(ChordQuality::ALL.len() - 1)];
                p.chords.push(Chord { time, root: v[0] as u8, quality });
                p.chords.sort_by(|a, b| a.time.total_cmp(&b.time));
            }
        });
    }

    fn sound_editor(&mut self) {
        let Some((index, name, sound)) = ({
            let s = self.state.borrow();
            s.project.tracks.get(s.active).map(|t| (s.active, t.name.clone(), t.sound))
        }) else {
            return;
        };
        let mut win =
            window::Window::default().with_size(HARMONICS as i32 * 32 + 20, 290).with_label("Sound Editor");
        dialogs::center(&mut win);
        win.make_modal(true);
        let mut title = frame::Frame::new(10, 4, 500, 20, None);
        title.set_label(&format!("{} - harmonic levels (dB)", name.replace('@', "@@")));
        title.set_align(Align::Left | Align::Inside);
        let sliders: Vec<valuator::Slider> = (0..HARMONICS)
            .map(|i| {
                let mut s = valuator::Slider::new(14 + i as i32 * 32, 30, 24, 170, None);
                // Reversed bounds put boost at the top.
                s.set_bounds(18.0, -48.0);
                s.set_value(f64::from(sound.harmonics_db[i]));
                let mut l = frame::Frame::new(14 + i as i32 * 32, 202, 24, 16, None);
                l.set_label(&(i + 1).to_string());
                s
            })
            .collect();
        let mut tilt = valuator::HorValueSlider::new(110, 224, 300, 22, None);
        let mut l = frame::Frame::new(10, 224, 100, 22, "Tilt dB/oct");
        l.set_align(Align::Left | Align::Inside);
        tilt.set_bounds(-12.0, 12.0);
        tilt.set_step(0.5, 1);
        tilt.set_value(f64::from(sound.tilt_db));
        let mut flat = button::Button::new(14, 256, 80, 26, "Flat");
        let mut ok = button::ReturnButton::new(HARMONICS as i32 * 32 - 80, 256, 90, 26, "Apply");
        win.end();
        win.show();
        let applied = Rc::new(std::cell::Cell::new(false));
        let a = applied.clone();
        let mut w = win.clone();
        ok.set_callback(move |_| {
            a.set(true);
            w.hide();
        });
        let mut copies = sliders.clone();
        let mut t = tilt.clone();
        flat.set_callback(move |_| {
            copies.iter_mut().for_each(|s| s.set_value(0.0));
            t.set_value(0.0);
            app::redraw();
        });
        while win.shown() {
            if !app::wait() {
                break;
            }
        }
        if applied.get() {
            self.state.borrow_mut().change(|p| {
                if let Some(t) = p.tracks.get_mut(index) {
                    for (i, s) in sliders.iter().enumerate() {
                        t.sound.harmonics_db[i] = s.value().round() as f32;
                    }
                    t.sound.tilt_db = tilt.value() as f32;
                }
            });
        }
        window::Window::delete(win);
    }

    fn track_menu(&mut self, index: usize) {
        let Some((gain, name, algorithm)) =
            self.state.borrow().project.tracks.get(index).map(|t| (t.gain_db, t.name.clone(), t.algorithm))
        else {
            return;
        };
        let popup = menu::MenuItem::new(&["Rename", "Volume", "Change algorithm", "Remove track"]);
        let Some(choice) = popup.popup(app::event_x(), app::event_y()).and_then(|c| c.label()) else {
            return;
        };
        match choice.as_str() {
            "Rename" => {
                if let Some(n) = dialog::input_default("Track name", &name) {
                    let n = n.trim().replace(['\n', '\r'], " ");
                    if !n.is_empty() {
                        self.state.borrow_mut().change(|p| p.tracks[index].name = n);
                    }
                }
            }
            "Volume" => {
                if let Some(v) = form(
                    "Track volume",
                    &[Field::Slider {
                        label: "Gain (dB)",
                        min: -48.0,
                        max: 12.0,
                        step: 0.5,
                        value: f64::from(gain),
                    }],
                ) {
                    self.state.borrow_mut().change(|p| p.tracks[index].gain_db = v[0] as f32);
                }
            }
            "Change algorithm" => {
                let Some(alg) = self.pick_algorithm() else { return };
                if alg == algorithm || !confirm("Re-detect notes? Note edits on this track are lost.") {
                    return;
                }
                let mut p = self.state.borrow().project.clone();
                self.spawn("Analysing...", move |m| {
                    if p.set_algorithm_with(index, alg, m) {
                        Job::Reanalysed(Box::new(p))
                    } else {
                        Job::Cancelled
                    }
                });
            }
            "Remove track" if confirm("Remove this track?") => {
                self.state.borrow_mut().change(|p| {
                    p.tracks.remove(index);
                });
            }
            _ => {}
        }
    }

    fn search_commands(&mut self) {
        let (list, messages): (Vec<_>, Vec<_>) = command_list().into_iter().unzip();
        let run = commands::search(&list, &mut self.keys);
        build_menu(&mut self.menu, self.send, &self.keys);
        if let Some(i) = run {
            self.send.send(messages[i]);
        }
    }

    fn handle(&mut self, msg: Msg) {
        // While a worker runs only passive messages are honoured.
        if self.busy
            && !matches!(
                msg,
                Msg::Tick | Msg::Quit | Msg::Cancel | Msg::Refresh | Msg::Help | Msg::About | Msg::Space
            )
        {
            return;
        }
        match msg {
            Msg::Tick => {
                // v1.0.1: finish a take automatically when it reaches the limit.
                self.watch_recording();
                if !self.busy && self.recorder.as_ref().is_some_and(audio::Recorder::is_full) {
                    self.record();
                }
                self.show_progress();
                self.autosave_tick();
                self.show_take();
                if !self.busy {
                    self.follow_edits();
                }
                if let Some(p) = &self.player {
                    let t = p.seconds();
                    let done = p.finished();
                    let mut s = self.state.borrow_mut();
                    // v1.4.0: while recording, the take owns the view; a backing
                    // track playing along would scroll its notes out of sight.
                    if s.take.is_none() {
                        s.playhead = t;
                        let visible = f64::from((self.editor.w() - state::KEY_W).max(1)) / s.pps;
                        if t < s.scroll || t > s.scroll + visible * 0.95 {
                            s.scroll = (t - visible * 0.1).max(0.0);
                        }
                    }
                    drop(s);
                    if done {
                        self.stop();
                        self.status("Stopped");
                    }
                    self.editor.redraw();
                }
                return;
            }
            Msg::Refresh => {}
            Msg::Cancel => {
                self.monitor.cancel();
                self.cancel.deactivate();
                self.status("Cancelling...");
                return;
            }
            Msg::Recover => self.offer_recovery(),
            Msg::New => {
                if self.may_discard() {
                    self.stop();
                    self.autosave.clear();
                    self.live = playback::Live::default();
                    let mut s = self.state.borrow_mut();
                    s.project = Project::default();
                    s.history = History::default();
                    s.path = None;
                    s.dirty = false;
                    s.loop_range = None;
                    s.playhead = 0.0;
                    s.prune();
                }
            }
            Msg::Open => {
                if self.may_discard() {
                    if let Some(f) = choose_file(
                        dialog::NativeFileChooserType::BrowseFile,
                        "Open project",
                        "MeloTune project\t*.mtp",
                        "",
                    ) {
                        self.stop();
                        self.spawn("Opening...", move |m| {
                            load_files(Project::default(), vec![f], Algorithm::Melodic, m)
                        });
                    }
                }
            }
            Msg::Save => self.save(false),
            Msg::SaveAs => self.save(true),
            Msg::Import => self.import(),
            Msg::ExportWav => self.export_wav(),
            Msg::ExportMidi => self.export_midi(),
            Msg::Quit => {
                // v1.0.1: quitting silently lost a running take or unfinished job.
                let interrupt = (self.recorder.is_none() || confirm("Discard the recording in progress?"))
                    && (!self.busy || confirm("Work is still in progress. Quit anyway?"));
                if interrupt && self.may_discard() {
                    self.monitor.cancel();
                    self.autosave.clear();
                    self.stop();
                    app::quit();
                    return;
                }
            }
            Msg::Undo | Msg::Redo => {
                let mut s = self.state.borrow_mut();
                let s = &mut *s;
                let moved = if matches!(msg, Msg::Undo) {
                    s.history.undo(&mut s.project)
                } else {
                    s.history.redo(&mut s.project)
                };
                s.dirty |= moved;
                // v1.0.1: a drag in progress would later restore a stale snapshot.
                s.drag = state::Drag::None;
                s.split_click = None;
                s.prune();
            }
            Msg::SelectAll => {
                let mut s = self.state.borrow_mut();
                s.selection = s
                    .project
                    .tracks
                    .iter()
                    .filter(|t| t.visible)
                    .flat_map(|t| t.notes.iter().filter(|n| n.live()).map(|n| n.id))
                    .collect();
            }
            Msg::Reset => {
                let ids = self.state.borrow().targets();
                self.state.borrow_mut().change(|p| {
                    let rate = p.sample_rate;
                    p.edit(&ids, |n| n.reset(rate));
                });
            }
            Msg::Mute => {
                let ids: Vec<u64> = self.state.borrow().selection.iter().copied().collect();
                if !ids.is_empty() {
                    self.state.borrow_mut().change(|p| p.edit(&ids, |n| n.muted = !n.muted));
                }
            }
            Msg::Split => {
                let (ids, at) = {
                    let s = self.state.borrow();
                    (s.targets(), s.playhead)
                };
                self.state.borrow_mut().change(|p| {
                    for id in ids {
                        p.split_note(id, at);
                    }
                });
            }
            Msg::Merge => {
                let mut ids: Vec<u64> = self.state.borrow().selection.iter().copied().collect();
                ids.sort_unstable();
                if let Some(first) = {
                    let s = self.state.borrow();
                    ids.iter().filter_map(|i| s.project.note(*i)).min_by_key(|n| n.src_start).map(|n| n.id)
                } {
                    self.state.borrow_mut().change(|p| {
                        p.merge_with_next(first);
                    });
                }
            }
            Msg::SetTool(t) => {
                self.state.borrow_mut().tool = t;
                for (b, tool) in self.tools.iter_mut().zip(Tool::ALL) {
                    b.set_value(tool == t);
                }
                self.status(t.hint());
            }
            Msg::CorrectPitch => self.correct_pitch(),
            Msg::ShiftPitch => self.shift_pitch(),
            Msg::Quantize => self.quantize(),
            Msg::Level => self.level(),
            Msg::ScaleEditor => self.scale_editor(),
            Msg::DetectKey => self.detect_key(),
            Msg::TempoEditor => self.tempo_editor(),
            Msg::DetectTempo => self.detect_tempo(),
            Msg::DetectChords => self.detect_chords(),
            Msg::EditChord(t) => self.edit_chord(t),
            Msg::SoundEditor => self.sound_editor(),
            Msg::TrackMenu(i) => self.track_menu(i),
            Msg::Play => self.play(),
            Msg::Space => self.space(),
            Msg::Copy => {
                self.copy();
            }
            Msg::Cut => {
                let ids = self.copy();
                self.delete(&ids);
            }
            Msg::Paste => self.paste(),
            Msg::Delete => {
                let ids: Vec<u64> = self.state.borrow().selection.iter().copied().collect();
                self.delete(&ids);
            }
            Msg::RestoreDeleted => {
                let mut s = self.state.borrow_mut();
                let track = s.active;
                s.change(|p| p.restore_deleted(track));
            }
            Msg::CustomScale => {
                let current = self.state.borrow().project.scale;
                if let Some(scale) = commands::custom_scale(current) {
                    self.state.borrow_mut().change(|p| p.scale = scale);
                }
            }
            Msg::SetBarOne => {
                let mut s = self.state.borrow_mut();
                let at = s.playhead;
                s.change(|p| p.tempo.set_offset(at));
            }
            Msg::AssignBeat => self.assign_beat(),
            Msg::AutoStretch => self.auto_stretch(),
            Msg::Shortcuts => self.search_commands(),
            Msg::Record => self.record(),
            Msg::AudioInput => self.audio_input(),
            Msg::Seek => {
                if self.player.is_some() {
                    self.stop();
                    self.play();
                }
            }
            Msg::ToggleLoop => {
                let mut s = self.state.borrow_mut();
                s.looping = !s.looping;
                let on = s.looping;
                drop(s);
                if let Some(p) = &self.player {
                    p.set_looping(on);
                }
                self.status(if on { "Loop on (drag on the ruler to set a range)" } else { "Loop off" });
            }
            Msg::ToggleClick => {
                let mut s = self.state.borrow_mut();
                s.click = !s.click;
                let on = s.click;
                drop(s);
                self.status(if on { "Metronome on" } else { "Metronome off" });
            }
            Msg::ZoomFit => self.fit(),
            Msg::LoadDemo => {
                if self.may_discard() {
                    self.stop();
                    self.spawn("Building demo session...", |_| Job::Loaded {
                        project: Box::new(demo::project()),
                        path: None,
                        errors: Vec::new(),
                        replace: true,
                        dirty: false,
                    });
                }
            }
            Msg::Help => dialog::message_default(&format!(
                "Space play/stop    Space twice: back to the first note\n\
                 1-9, 0 tools    arrows nudge (Shift = 10 cents)\n\
                 Wheel scroll pitch    Shift+wheel scroll time\n{c}+wheel zoom time    Alt+wheel zoom pitch\n\
                 Alt while dragging bypasses snapping\n\
                 Help > Commands and shortcuts searches and changes keys",
                c = if cfg!(target_os = "macos") { "Cmd" } else { "Ctrl" },
            )),
            Msg::About => dialog::message_default(&format!(
                "{APP_NAME} v{VERSION}\nNote-based pitch and time editor.\nRust + FLTK."
            )),
            Msg::SnapChanged => {
                let mut s = self.state.borrow_mut();
                s.pitch_snap = match self.snap.value() {
                    1 => Some(Snap::Chromatic),
                    2 => Some(Snap::Scale),
                    3 => Some(Snap::ChordGrid),
                    _ => None,
                };
                s.time_snap = self.grid.value() > 0;
                s.division = [4, 1, 2, 3, 4, 8][(self.grid.value().max(0) as usize).min(5)];
            }
            Msg::Scrolled => self.state.borrow_mut().scroll = self.scrollbar.value() / 1000.0,
            Msg::Inspect(i) => {
                let v = self.inspector[i].value().clamp(INSPECTOR[i].1, INSPECTOR[i].2);
                // v1.0.1: apply to the notes the box was showing. Clicking another
                // note commits the typed text, and must not edit that other note.
                let ids = self.inspected.clone();
                if !ids.is_empty() && v.is_finite() {
                    let f = v as f32;
                    self.state.borrow_mut().change(|p| {
                        // v1.0.1: with several notes, pitch and start move them
                        // together instead of collapsing them onto one value.
                        let shown = ids.iter().min().and_then(|id| p.note(*id)).cloned();
                        let Some(shown) = shown else { return };
                        let first_start = p.notes_in(&ids).fold(f64::MAX, |m, n| m.min(n.start));
                        let shift = (v - shown.start).max(-first_start);
                        let interval = f - shown.pitch;
                        p.edit(&ids, |n| match i {
                            0 => n.pitch += interval,
                            1 => n.start += shift,
                            2 => n.length = v,
                            3 => n.modulation = f / 100.0,
                            4 => n.drift = f / 100.0,
                            5 => n.transition = f / 1000.0,
                            6 => n.formant = f,
                            7 => n.gain_db = f,
                            8 => n.fade_in = f,
                            9 => n.fade_out = f,
                            10 => n.sibilant_db = f,
                            11 => n.attack = f / 100.0,
                            12 => n.level_glide = f / 1000.0,
                            _ => n.formant_glide = f / 1000.0,
                        });
                    });
                }
            }
        }
        self.refresh();
    }
}

/// Menu path, message and default key. "Ctrl" is Command on macOS.
const MENU: [(&str, Msg, &str); 44] = [
    ("&File/&New", Msg::New, "Ctrl+N"),
    ("&File/&Open project", Msg::Open, "Ctrl+O"),
    ("&File/&Save", Msg::Save, "Ctrl+S"),
    ("&File/Save &as", Msg::SaveAs, "Ctrl+Shift+S"),
    ("&File/&Import audio", Msg::Import, "Ctrl+I"),
    ("&File/&Export WAV", Msg::ExportWav, "Ctrl+E"),
    ("&File/Export &MIDI", Msg::ExportMidi, ""),
    ("&File/&Quit", Msg::Quit, "Ctrl+Q"),
    ("&Edit/&Undo", Msg::Undo, "Ctrl+Z"),
    ("&Edit/&Redo", Msg::Redo, "Ctrl+Y"),
    ("&Edit/Cu&t", Msg::Cut, "Ctrl+X"),
    ("&Edit/&Copy", Msg::Copy, "Ctrl+C"),
    ("&Edit/Paste at play&head", Msg::Paste, "Ctrl+V"),
    ("&Edit/&Delete", Msg::Delete, "Delete"),
    ("&Edit/Restore deleted &notes", Msg::RestoreDeleted, ""),
    ("&Edit/Select &all", Msg::SelectAll, "Ctrl+A"),
    ("&Edit/Re&set notes to original", Msg::Reset, ""),
    ("&Edit/&Mute selection", Msg::Mute, "Ctrl+M"),
    ("&Edit/S&plit at playhead", Msg::Split, "Ctrl+K"),
    ("&Edit/&Glue to next note", Msg::Merge, "Ctrl+J"),
    ("&Macros/Correct &Pitch", Msg::CorrectPitch, "Ctrl+1"),
    ("&Macros/&Quantize Time", Msg::Quantize, "Ctrl+2"),
    ("&Macros/&Leveling", Msg::Level, "Ctrl+3"),
    ("&Macros/Shift pitch by &cents", Msg::ShiftPitch, "Ctrl+4"),
    ("&Song/&Key, scale and tuning", Msg::ScaleEditor, ""),
    ("&Song/C&ustom scale", Msg::CustomScale, ""),
    ("&Song/&Detect key", Msg::DetectKey, ""),
    ("&Song/&Tempo and time signature", Msg::TempoEditor, ""),
    ("&Song/Detect t&empo", Msg::DetectTempo, ""),
    ("&Song/Set &bar 1 at playhead", Msg::SetBarOne, ""),
    ("&Song/Assign beat at &playhead", Msg::AssignBeat, ""),
    ("&Song/&Auto Stretch track to tempo", Msg::AutoStretch, ""),
    ("&Song/Detect &chords", Msg::DetectChords, ""),
    ("&Song/&Sound Editor", Msg::SoundEditor, ""),
    ("&Transport/&Play or stop", Msg::Play, ""),
    ("&Transport/&Record", Msg::Record, "Ctrl+R"),
    ("&Transport/Audio &input...", Msg::AudioInput, ""),
    ("&Transport/&Loop", Msg::ToggleLoop, "Ctrl+L"),
    ("&Transport/&Metronome", Msg::ToggleClick, ""),
    ("&View/&Fit", Msg::ZoomFit, "Ctrl+F"),
    ("&Help/Load &demo", Msg::LoadDemo, ""),
    ("&Help/&Commands and shortcuts", Msg::Shortcuts, "F1"),
    ("&Help/&Keyboard and mouse", Msg::Help, ""),
    ("&Help/&About", Msg::About, ""),
];

/// Every command: the menus, then the editing tools.
fn command_list() -> Vec<(commands::Command, Msg)> {
    let menus = MENU.iter().map(|(path, msg, default)| (path.replace('&', ""), *msg, *default));
    let tools = Tool::ALL.iter().map(|t| (format!("Tools/{}", t.label()), Msg::SetTool(*t), ""));
    menus.chain(tools).map(|(name, msg, default)| (commands::Command { name, default }, msg)).collect()
}

fn build_menu(bar: &mut menu::MenuBar, send: app::Sender<Msg>, keys: &melotune::shortcuts::Overrides) {
    bar.clear();
    let tools = Tool::ALL.iter().map(|t| (format!("T&ools/{}", t.label()), Msg::SetTool(*t), ""));
    let menus = MENU.iter().map(|(path, msg, default)| (path.to_string(), *msg, *default));
    // The Tools menu sits before View and Help.
    let split = MENU.iter().position(|m| m.0.starts_with("&View")).unwrap_or(MENU.len());
    let mut items: Vec<(String, Msg, &str)> = menus.collect();
    items.splice(split..split, tools);
    for (path, msg, default) in items {
        let key = keys.binding(&path.replace('&', ""), default);
        bar.add_emit(&path, commands::to_fltk(key), menu::MenuFlag::Normal, send, msg);
    }
    bar.redraw();
}

pub fn run(files: Vec<PathBuf>, with_demo: bool) -> Result<(), String> {
    let application = app::App::default().with_scheme(app::Scheme::Gtk);
    app::background(60, 62, 68);
    app::background2(40, 42, 46);
    app::foreground(230, 230, 230);
    // Enables fltk's thread wake-up used by worker threads.
    app::lock().map_err(|e| e.to_string())?;
    let (send, receive) = app::channel::<Msg>();
    let (jobs_tx, jobs_rx) = mpsc::channel();
    let state = Rc::new(RefCell::new(State::new()));

    let mut win = window::Window::default().with_size(1280, 780).with_label(APP_NAME);
    let mut column = group::Flex::default_fill().column();
    column.set_pad(2);

    let mut bar = menu::MenuBar::default();
    let keys = commands::load();
    build_menu(&mut bar, send, &keys);
    bar.clear_visible_focus();
    column.fixed(&bar, 25);

    let mut toolbar = group::Flex::default().row();
    toolbar.set_pad(2);
    let mut tools = Vec::new();
    for tool in Tool::ALL {
        let mut b = button::RadioButton::default().with_label(tool.label());
        b.set_frame(FrameType::GtkUpBox);
        b.set_down_frame(FrameType::GtkDownBox);
        b.set_selection_color(Color::from_rgb(70, 120, 190));
        b.set_label_size(12);
        b.set_tooltip(tool.hint());
        b.set_value(tool == Tool::Main);
        b.clear_visible_focus();
        b.emit(send, Msg::SetTool(tool));
        toolbar.fixed(&b, 66);
        tools.push(b);
    }
    frame::Frame::default();
    toolbar.end();
    column.fixed(&toolbar, 28);

    // v1.3.0: snapping and transport have their own row.
    let mut toolbar = group::Flex::default().row();
    toolbar.set_pad(2);
    let mut snap_label = frame::Frame::default().with_label("Pitch snap");
    snap_label.set_label_size(11);
    toolbar.fixed(&snap_label, 60);
    let mut snap = menu::Choice::default();
    snap.add_choice("Off|Chromatic|Scale|Chord Grid");
    snap.set_value(1);
    // v1.2.2: nothing but a text field may keep the focus, so Space plays.
    snap.clear_visible_focus();
    snap.emit(send, Msg::SnapChanged);
    toolbar.fixed(&snap, 102);
    let mut grid_label = frame::Frame::default().with_label("Time snap");
    grid_label.set_label_size(11);
    toolbar.fixed(&grid_label, 56);
    let mut grid = menu::Choice::default();
    grid.add_choice("Off|Beat|Half beat|Triplet|Quarter beat|Eighth beat");
    grid.set_value(0);
    grid.clear_visible_focus();
    grid.emit(send, Msg::SnapChanged);
    toolbar.fixed(&grid, 90);
    frame::Frame::default();
    for (label, msg, width) in [
        ("Play", Msg::Play, 52),
        ("Record", Msg::Record, 56),
        ("Loop", Msg::ToggleLoop, 46),
        ("Click", Msg::ToggleClick, 46),
    ] {
        let mut b = button::Button::default().with_label(label);
        b.set_label_size(12);
        b.clear_visible_focus();
        b.emit(send, msg);
        toolbar.fixed(&b, width);
    }
    toolbar.end();
    column.fixed(&toolbar, 28);

    let mut middle = group::Flex::default().row();
    let mut tracks = Widget::default();
    middle.fixed(&tracks, 180);
    let mut editor_widget = Widget::default();

    let mut side = group::Flex::default().column();
    side.set_pad(3);
    side.set_margin(4);
    let inspector_title = frame::Frame::default().with_label("No selection");
    side.fixed(&inspector_title, 24);
    let mut inspector = Vec::new();
    for (i, (label, min, max, step)) in INSPECTOR.iter().enumerate() {
        let mut row = group::Flex::default().row();
        let mut l = frame::Frame::default().with_label(label);
        l.set_align(Align::Left | Align::Inside);
        l.set_label_size(11);
        let mut input = valuator::ValueInput::default();
        input.set_bounds(*min, *max);
        input.set_step(*step, 1);
        // v1.0.1: apply on Enter or focus loss only. Applying each keystroke
        // rewrote the text while typing ("0.5" became "0.010.5").
        input.set_trigger(CallbackTrigger::EnterKey | CallbackTrigger::Release);
        input.set_soft(false);
        input.set_text_size(11);
        input.emit(send, Msg::Inspect(i));
        row.fixed(&input, 76);
        row.end();
        side.fixed(&row, 22);
        inspector.push(input);
    }
    for (label, msg) in [
        ("Correct Pitch...", Msg::CorrectPitch),
        ("Quantize Time...", Msg::Quantize),
        ("Leveling...", Msg::Level),
        ("Sound Editor...", Msg::SoundEditor),
    ] {
        let mut b = button::Button::default().with_label(label);
        b.set_label_size(12);
        b.clear_visible_focus();
        b.emit(send, msg);
        side.fixed(&b, 26);
    }
    frame::Frame::default();
    side.end();
    middle.fixed(&side, 190);
    middle.end();

    let mut scrollbar = valuator::Scrollbar::default();
    scrollbar.set_type(valuator::ScrollbarType::Horizontal);
    scrollbar.clear_visible_focus();
    scrollbar.emit(send, Msg::Scrolled);
    column.fixed(&scrollbar, 16);
    // v1.1.0: the status line gains a progress bar and Cancel while a job runs.
    let mut footer = group::Flex::default().row();
    let mut status = frame::Frame::default().with_label("  Ready");
    status.set_align(Align::Left | Align::Inside);
    status.set_label_size(12);
    let mut progress = misc::Progress::default();
    progress.set_minimum(0.0);
    progress.set_maximum(1.0);
    progress.set_selection_color(Color::from_rgb(70, 120, 190));
    progress.set_label_size(11);
    footer.fixed(&progress, 260);
    let mut cancel = button::Button::default().with_label("Cancel");
    cancel.set_label_size(11);
    cancel.clear_visible_focus();
    cancel.emit(send, Msg::Cancel);
    footer.fixed(&cancel, 70);
    footer.end();
    progress.hide();
    cancel.hide();
    column.fixed(&footer, 20);
    column.end();
    win.resizable(&column);
    win.size_range(1100, 640, 0, 0);
    win.end();

    editor::attach_editor(&mut editor_widget, state.clone(), send);
    editor::attach_tracks(&mut tracks, state.clone(), send);
    win.set_callback(move |_| {
        // Escape must not close the window and lose work.
        if app::event() == fltk::enums::Event::Close {
            send.send(Msg::Quit);
        }
    });
    // Space toggles playback wherever the focus is.
    win.handle(move |_, ev| {
        if ev == fltk::enums::Event::Shortcut || ev == fltk::enums::Event::KeyDown {
            if app::event_key() == fltk::enums::Key::from_char(' ') {
                send.send(Msg::Space);
                return true;
            }
            let digit = app::event_text().chars().next().and_then(|c| c.to_digit(10));
            let modified = app::event_state().intersects(Shortcut::Ctrl | Shortcut::Command | Shortcut::Alt);
            if let Some(d) = digit.filter(|_| !modified) {
                let i = if d == 0 { 9 } else { d as usize - 1 };
                send.send(Msg::SetTool(Tool::ALL[i]));
                return true;
            }
        }
        false
    });
    win.show();

    app::add_timeout3(0.04, move |handle| {
        send.send(Msg::Tick);
        app::repeat_timeout3(0.04, handle);
    });

    let mut main = App {
        state,
        send,
        jobs_tx,
        jobs_rx,
        window: win,
        editor: editor_widget,
        tracks,
        inspector,
        inspector_title,
        inspected: Vec::new(),
        status,
        scrollbar,
        snap,
        grid,
        tools,
        player: None,
        live: playback::Live::default(),
        recorder: None,
        input: input_ui::load_settings(),
        meter: input_ui::MeterState::default(),
        busy: false,
        monitor: Arc::new(Monitor::default()),
        progress,
        cancel,
        footer,
        autosave: autosave::Keeper::new(),
        menu: bar,
        keys,
        clipboard: Clipboard::default(),
        last_space: None,
        rendering: false,
    };
    main.fit();
    main.refresh();
    // Asked after start-up, once the window is on screen.
    if files.is_empty() && !with_demo {
        main.send.send(Msg::Recover);
    }
    if with_demo {
        main.send.send(Msg::LoadDemo);
    } else if !files.is_empty() {
        main.spawn("Loading...", move |m| load_files(Project::default(), files, Algorithm::Melodic, m));
    }
    while application.wait() {
        main.finish_jobs();
        while let Some(msg) = receive.recv() {
            main.handle(msg);
        }
    }
    Ok(())
}
