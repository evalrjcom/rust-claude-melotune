//! Lock-free single-producer, single-consumer sample queue (v1.1.0). The audio
//! input callback writes to it without locking or allocating; a normal thread
//! empties it.

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

pub struct Ring {
    // Samples are stored as bits so that no `unsafe` is needed.
    slots: Box<[AtomicU32]>,
    /// Total samples ever written and read; the difference is what is queued.
    written: AtomicUsize,
    read: AtomicUsize,
    dropped: AtomicUsize,
}

impl Ring {
    pub fn new(capacity: usize) -> Ring {
        // A power of two keeps `index % len` valid when the counters wrap.
        let capacity = capacity.max(2).next_power_of_two();
        Ring {
            slots: (0..capacity).map(|_| AtomicU32::new(0)).collect(),
            written: AtomicUsize::new(0),
            read: AtomicUsize::new(0),
            dropped: AtomicUsize::new(0),
        }
    }

    /// Producer side. A sample that does not fit is counted and discarded.
    pub fn push(&self, sample: f32) {
        let w = self.written.load(Ordering::Relaxed);
        if w.wrapping_sub(self.read.load(Ordering::Acquire)) >= self.slots.len() {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return;
        }
        self.slots[w % self.slots.len()].store(sample.to_bits(), Ordering::Relaxed);
        // Release: the consumer sees the sample before it sees the new count.
        self.written.store(w.wrapping_add(1), Ordering::Release);
    }

    /// Producer side: queues a whole frame or none of it, so that channels
    /// cannot slip against each other when the queue is full (v1.2.0).
    pub fn push_frame(&self, frame: &[f32]) {
        let w = self.written.load(Ordering::Relaxed);
        if self.slots.len() - w.wrapping_sub(self.read.load(Ordering::Acquire)) < frame.len() {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return;
        }
        for (i, s) in frame.iter().enumerate() {
            self.slots[w.wrapping_add(i) % self.slots.len()].store(s.to_bits(), Ordering::Relaxed);
        }
        self.written.store(w.wrapping_add(frame.len()), Ordering::Release);
    }

    /// Consumer side: moves everything queued into `out`.
    pub fn drain_into(&self, out: &mut Vec<f32>) {
        let w = self.written.load(Ordering::Acquire);
        let mut r = self.read.load(Ordering::Relaxed);
        out.reserve(w.wrapping_sub(r));
        while r != w {
            out.push(f32::from_bits(self.slots[r % self.slots.len()].load(Ordering::Relaxed)));
            r = r.wrapping_add(1);
        }
        // Release: the producer may reuse the slots only after they were read.
        self.read.store(r, Ordering::Release);
    }

    pub fn dropped(&self) -> usize {
        self.dropped.load(Ordering::Relaxed)
    }
}
