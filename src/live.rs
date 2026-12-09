//! Lock-free double buffer that lets playback take up edits while it runs
//! (v1.4.0). The writer fills the buffer the audio callback is not using and
//! flips to it; the callback cross-fades across. No locks, no allocation and no
//! `unsafe` on the audio side.

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

pub struct Swap {
    // Samples are stored as bits, as in `ring`.
    buffers: [Box<[AtomicU32]>; 2],
    lengths: [AtomicUsize; 2],
    /// Buffer the reader should play.
    active: AtomicUsize,
    /// Buffer the reader has fully moved to.
    settled: AtomicUsize,
}

/// The audio callback's own position in the hand-over.
#[derive(Default)]
pub struct Reader {
    current: usize,
    fading: usize,
}

/// Length of the cross-fade between versions, samples.
const FADE: usize = 512;

impl Swap {
    pub fn new(data: &[f32], capacity: usize) -> Swap {
        let capacity = capacity.max(data.len());
        let buffer = || (0..capacity).map(|_| AtomicU32::new(0)).collect::<Box<[AtomicU32]>>();
        let swap = Swap {
            buffers: [buffer(), buffer()],
            lengths: [AtomicUsize::new(data.len()), AtomicUsize::new(0)],
            active: AtomicUsize::new(0),
            settled: AtomicUsize::new(0),
        };
        swap.fill(0, data);
        swap
    }

    fn fill(&self, which: usize, data: &[f32]) {
        for (slot, v) in self.buffers[which].iter().zip(data) {
            slot.store(v.to_bits(), Ordering::Relaxed);
        }
        self.lengths[which].store(data.len(), Ordering::Relaxed);
    }

    pub fn capacity(&self) -> usize {
        self.buffers[0].len()
    }

    /// Writer side (one thread). False when the reader is still moving to the
    /// previous version, or `data` does not fit: try again later.
    pub fn publish(&self, data: &[f32]) -> bool {
        let active = self.active.load(Ordering::Relaxed);
        if self.settled.load(Ordering::Acquire) != active || data.len() > self.capacity() {
            return false;
        }
        self.fill(1 - active, data);
        self.active.store(1 - active, Ordering::Release);
        true
    }

    fn at(&self, which: usize, pos: usize) -> f32 {
        if pos < self.lengths[which].load(Ordering::Relaxed) {
            f32::from_bits(self.buffers[which][pos].load(Ordering::Relaxed))
        } else {
            0.0
        }
    }

    /// Reader side (the audio callback): the sample at `pos`.
    pub fn read(&self, reader: &mut Reader, pos: usize) -> f32 {
        let wanted = self.active.load(Ordering::Acquire);
        if wanted != reader.current {
            reader.current = wanted;
            reader.fading = FADE;
        }
        let new = self.at(reader.current, pos);
        if reader.fading == 0 {
            return new;
        }
        let t = reader.fading as f32 / FADE as f32;
        let old = self.at(1 - reader.current, pos);
        reader.fading -= 1;
        if reader.fading == 0 {
            // Release: the old buffer may be overwritten from now on.
            self.settled.store(reader.current, Ordering::Release);
        }
        old * t + new * (1.0 - t)
    }
}
