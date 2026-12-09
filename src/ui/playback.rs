//! Playback that follows edits while it runs (v1.4.0). Only what changed is
//! rendered again, on a worker, and swapped into the running stream.

use super::audio::Update;
use super::App;
use melotune::model::Project;
use melotune::progress::Monitor;
use melotune::render::{self, RenderCache};
use std::sync::{mpsc, Arc, Mutex, MutexGuard};

pub type Cache = Arc<Mutex<RenderCache>>;

/// The cache, emptied if a render ever panicked while holding it.
pub fn lock(cache: &Cache) -> MutexGuard<'_, RenderCache> {
    cache.lock().unwrap_or_else(|poisoned| {
        cache.clear_poison();
        let mut guard = poisoned.into_inner();
        *guard = RenderCache::default();
        guard
    })
}

/// What the player was last given.
pub struct Heard {
    project: Project,
    click: bool,
    /// Loop range chosen by the user; `None` follows the length of the song.
    range: Option<(f64, f64)>,
}

#[derive(Default)]
pub struct Live {
    pub cache: Cache,
    heard: Option<Heard>,
    /// A render on its way, or finished and waiting for the stream.
    coming: Option<mpsc::Receiver<Vec<f32>>>,
    ready: Option<(Vec<f32>, usize)>,
}

/// The whole song at `rate`; `None` when cancelled.
pub fn render_song(p: &Project, click: bool, rate: u32, cache: &Cache, m: &Monitor) -> Option<Vec<f32>> {
    let mut data = render::mix_cached(p, m, &mut lock(cache))?;
    data.resize((p.duration() * f64::from(p.sample_rate)).ceil() as usize, 0.0);
    if click {
        render::click(p, &mut data);
    }
    melotune::dsp::resample_with(&data, p.sample_rate, rate, m)
}

impl Live {
    /// Remembers what a starting playback was made from.
    pub fn started(&mut self, project: Project, click: bool, range: Option<(f64, f64)>) {
        self.stopped();
        self.heard = Some(Heard { project, click, range });
    }

    pub fn stopped(&mut self) {
        self.heard = None;
        self.coming = None;
        self.ready = None;
    }
}

impl App {
    /// Called on every tick while playing.
    pub(super) fn follow_edits(&mut self) {
        let Some(player) = &self.player else { return };
        let rate = player.rate;
        if let Some((data, end)) = self.live.ready.take() {
            match player.update(&data, end) {
                Update::Done => {}
                Update::Later => self.live.ready = Some((data, end)),
                Update::Restart => {
                    self.stop();
                    self.play();
                }
            }
            return;
        }
        if let Some(coming) = &self.live.coming {
            match coming.try_recv() {
                Ok(data) => {
                    let fixed = self.live.heard.as_ref().and_then(|h| h.range);
                    let end = fixed.map_or(data.len(), |r| (r.1 * f64::from(rate)) as usize);
                    self.live.ready = Some((data, end));
                    self.live.coming = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => self.live.coming = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
            return;
        }
        let s = self.state.borrow();
        let Some(heard) = &mut self.live.heard else { return };
        // Not while a note is still being dragged.
        if !matches!(s.drag, super::state::Drag::None)
            || (heard.click == s.click && heard.project.same_content(&s.project))
        {
            return;
        }
        heard.project = s.project.clone();
        heard.click = s.click;
        let (project, click, cache) = (s.project.clone(), s.click, self.live.cache.clone());
        let (tx, rx) = mpsc::channel();
        let started = std::thread::Builder::new().name("melotune-live".into()).spawn(move || {
            if let Some(data) = render_song(&project, click, rate, &cache, &Monitor::default()) {
                let _ = tx.send(data);
            }
        });
        if started.is_ok() {
            self.live.coming = Some(rx);
        }
    }
}
