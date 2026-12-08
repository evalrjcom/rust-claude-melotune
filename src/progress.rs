//! Progress, cancellation and multi-core helpers for long jobs (v1.1.0).

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;

/// Shared between a worker and whoever watches it. Progress is per stage.
#[derive(Debug, Default)]
pub struct Monitor {
    done: AtomicUsize,
    total: AtomicUsize,
    cancel: AtomicBool,
    stage: Mutex<&'static str>,
}

impl Monitor {
    /// Starts a new stage of `total` equal steps.
    pub fn stage(&self, name: &'static str, total: usize) {
        self.done.store(0, Ordering::Relaxed);
        self.total.store(total, Ordering::Relaxed);
        if let Ok(mut s) = self.stage.lock() {
            *s = name;
        }
    }

    pub fn advance(&self, steps: usize) {
        self.done.fetch_add(steps, Ordering::Relaxed);
    }

    /// Current stage name and fraction done, 0..=1.
    pub fn status(&self) -> (&'static str, f64) {
        let total = self.total.load(Ordering::Relaxed);
        let done = self.done.load(Ordering::Relaxed);
        let name = self.stage.lock().map_or("", |s| *s);
        (name, if total == 0 { 0.0 } else { (done as f64 / total as f64).min(1.0) })
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

pub fn threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get()).min(32)
}

/// `(0..count).map(f)` spread over the CPU cores, results in order. Returns
/// `None` if the monitor is cancelled. Blocks are handed out as threads free up,
/// so uneven work still balances.
pub fn parallel_map<T: Send>(
    count: usize,
    block: usize,
    monitor: &Monitor,
    f: impl Fn(usize) -> T + Sync,
) -> Option<Vec<T>> {
    let block = block.max(1);
    let next = AtomicUsize::new(0);
    let work = || {
        let mut mine: Vec<(usize, Vec<T>)> = Vec::new();
        while !monitor.cancelled() {
            let from = next.fetch_add(block, Ordering::Relaxed);
            if from >= count {
                break;
            }
            let to = (from + block).min(count);
            mine.push((from, (from..to).map(&f).collect()));
            monitor.advance(to - from);
        }
        mine
    };
    let workers = threads().min(count.div_ceil(block));
    let mut parts = if workers <= 1 {
        work()
    } else {
        std::thread::scope(|s| {
            // A thread that cannot start just leaves its share to the others.
            let handles: Vec<_> =
                (1..workers).filter_map(|_| std::thread::Builder::new().spawn_scoped(s, work).ok()).collect();
            let mut parts = work();
            for h in handles {
                match h.join() {
                    Ok(p) => parts.extend(p),
                    Err(panic) => std::panic::resume_unwind(panic),
                }
            }
            parts
        })
    };
    if monitor.cancelled() {
        return None;
    }
    parts.sort_by_key(|p| p.0);
    Some(parts.into_iter().flat_map(|p| p.1).collect())
}
