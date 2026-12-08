//! When to autosave, and offering recovery at start-up (v1.1.0).

use super::{alert, App, Job, Msg};
use fltk::prelude::*;
use melotune::model::Project;
use melotune::recovery::{self, Autosave, Orphan};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const INTERVAL: Duration = Duration::from_secs(30);

pub struct Keeper {
    /// `None` when no private folder is available; autosave is then off.
    store: Option<Arc<Mutex<Autosave>>>,
    /// Bumped by `clear`, so a write that was queued earlier is abandoned.
    generation: Arc<AtomicU64>,
    due: Instant,
    saved: Option<Project>,
    /// Set by the writing thread, so a failure is shown and retried.
    failed: Arc<AtomicBool>,
}

impl Keeper {
    pub fn new() -> Keeper {
        let store = recovery::default_root().and_then(|root| match Autosave::create(&root) {
            Ok(a) => Some(Arc::new(Mutex::new(a))),
            Err(e) => {
                eprintln!("melotune: autosave is off: {e}");
                None
            }
        });
        let due = Instant::now() + INTERVAL;
        Keeper { store, generation: Arc::default(), due, saved: None, failed: Arc::default() }
    }

    /// Autosave at the next opportunity instead of waiting out the interval.
    pub fn soon(&mut self) {
        self.due = Instant::now();
    }

    /// Writes in the background if the project changed since the last write.
    fn write(&mut self, project: &Project, origin: Option<PathBuf>) {
        let Some(store) = self.store.clone() else { return };
        self.due = Instant::now() + INTERVAL;
        if self.saved.as_ref().is_some_and(|p| p.same_content(project)) {
            return;
        }
        let (copy, generation) = (project.clone(), self.generation.clone());
        let wanted = generation.load(Ordering::SeqCst);
        let failed = self.failed.clone();
        let started = std::thread::Builder::new().name("melotune-autosave".into()).spawn(move || {
            let Ok(mut store) = store.lock() else { return };
            if generation.load(Ordering::SeqCst) != wanted {
                return;
            }
            if let Err(e) = store.write(&copy, origin.as_deref()) {
                eprintln!("melotune: autosave failed: {e}");
                failed.store(true, Ordering::SeqCst);
            }
        });
        if started.is_ok() {
            self.saved = Some(project.clone());
        }
    }

    /// Writes now, on this thread. Returns whether it succeeded.
    fn write_now(&mut self, project: &Project, origin: Option<&std::path::Path>) -> bool {
        let Some(store) = &self.store else { return false };
        let ok = store.lock().is_ok_and(|mut s| s.write(project, origin).is_ok());
        if ok {
            self.saved = Some(project.clone());
        }
        ok
    }

    /// The work was saved or deliberately dropped.
    pub fn clear(&mut self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        // Waits for a write in progress, then removes what it wrote.
        if let Some(Ok(mut store)) = self.store.as_ref().map(|s| s.lock()) {
            store.clear();
        }
        self.saved = None;
    }
}

fn age(orphan: &Orphan) -> String {
    let minutes = orphan.when.elapsed().map_or(0, |d| d.as_secs() / 60);
    match minutes {
        0 => "less than a minute ago".into(),
        1..=119 => format!("{minutes} minutes ago"),
        120..=2879 => format!("{} hours ago", minutes / 60),
        _ => format!("{} days ago", minutes / 1440),
    }
}

impl App {
    pub(super) fn autosave_tick(&mut self) {
        if self.autosave.failed.swap(false, Ordering::SeqCst) {
            self.autosave.saved = None;
            self.status("Autosave failed. Save your project to keep your work.");
        }
        if self.busy || Instant::now() < self.autosave.due {
            return;
        }
        let s = self.state.borrow();
        // Not in the middle of a drag: the note is still moving.
        if s.dirty && matches!(s.drag, super::state::Drag::None) {
            self.autosave.write(&s.project, s.path.clone());
        }
    }

    pub(super) fn offer_recovery(&mut self) {
        let Some(orphan) = recovery::default_root().and_then(|r| recovery::orphans(&r).into_iter().next())
        else {
            return;
        };
        let question =
            format!("MeloTune did not close normally. Restore the unsaved work from {}?", age(&orphan));
        // Closing the question keeps the data for next time.
        match fltk::dialog::choice2_default(&question, "Later", "Restore", "Discard") {
            Some(1) => self.spawn("Restoring...", move |m| {
                match melotune::project::load_with(&orphan.project(), m) {
                    Ok(p) => Job::Restored { project: Box::new(p), orphan: Box::new(orphan) },
                    Err(_) if m.cancelled() => Job::Cancelled,
                    Err(e) => Job::Failed(format!(
                        "Could not restore: {e}\nThe files are kept in {}",
                        orphan.dir.display()
                    )),
                }
            }),
            Some(2) => orphan.discard(),
            _ => {}
        }
    }

    pub(super) fn restore(&mut self, mut project: Project, orphan: Orphan) {
        let origin = orphan.origin();
        // Takes held in the old folder become unsaved audio again, so that a
        // later save writes them next to the project.
        for t in &mut project.tracks {
            let inside =
                t.path.as_ref().is_some_and(|p| match (p.canonicalize(), orphan.dir.canonicalize()) {
                    (Ok(p), Ok(d)) => p.starts_with(d),
                    _ => false,
                });
            if inside {
                t.path = None;
            }
        }
        // The old copy goes only once a new one exists.
        if self.autosave.write_now(&project, origin.as_deref()) {
            orphan.discard();
        } else {
            alert(&format!("Restored. A copy is also kept in {}", orphan.dir.display()));
        }
        {
            let mut s = self.state.borrow_mut();
            s.history.clear();
            s.project = project;
            s.path = origin;
            s.dirty = true;
            s.selection.clear();
            s.loop_range = None;
            s.playhead = 0.0;
            s.prune();
        }
        self.fit();
        self.status("Restored unsaved work. Save to keep it.");
        self.send.send(Msg::Refresh);
    }

    pub(super) fn show_progress(&mut self) {
        if !self.busy {
            return;
        }
        let (stage, fraction) = self.monitor.status();
        self.progress.set_value(fraction);
        self.progress.set_label(&format!("{stage} {:.0}%", fraction * 100.0));
        self.progress.redraw();
    }
}
