//! Bounded single-producer/single-consumer PCM transport.
//!
//! Each endpoint has exclusive access to its cursor. A producer publishes an
//! entire slot with a release store, and the consumer releases that slot only
//! after it finishes reading it. Atomic payloads keep the implementation safe
//! Rust without adding locks or allocation to either endpoint.
use std::sync::{
    atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering},
    Arc,
};

#[derive(Clone)]
pub struct Epoch(Arc<AtomicU64>);

impl Default for Epoch {
    fn default() -> Self {
        Self(Arc::new(AtomicU64::new(1)))
    }
}

impl Epoch {
    pub fn current(&self) -> u64 {
        self.0.load(Ordering::Acquire)
    }
    pub fn advance(&self) -> u64 {
        self.0.fetch_add(1, Ordering::AcqRel).wrapping_add(1)
    }
}

/// Absolute output-frame position within one device stream. An epoch change
/// invalidates queued data without resetting that monotonically advancing cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Block {
    pub epoch: u64,
    pub start: u64,
    pub channels: u16,
    pub sample_rate: u32,
}

struct Slot {
    epoch: AtomicU64,
    start: AtomicU64,
    channels: AtomicU32,
    sample_rate: AtomicU32,
    frames: AtomicUsize,
    samples: Box<[AtomicU32]>,
}

#[repr(align(64))]
struct Cursor(AtomicUsize);

struct Ring {
    slots: Box<[Slot]>,
    mask: usize,
    written: Cursor,
    released: Cursor,
}

pub struct Producer {
    ring: Arc<Ring>,
    cursor: usize,
}

pub struct Consumer {
    ring: Arc<Ring>,
    cursor: usize,
    offset: usize,
}

/// Allocate all storage on the control thread. Slots must be a power of two.
pub fn pcm_ring(slots: usize, samples_per_slot: usize) -> (Producer, Consumer) {
    assert!(slots.is_power_of_two() && samples_per_slot != 0);
    let ring = Arc::new(Ring {
        slots: (0..slots)
            .map(|_| Slot {
                epoch: AtomicU64::new(0),
                start: AtomicU64::new(0),
                channels: AtomicU32::new(0),
                sample_rate: AtomicU32::new(0),
                frames: AtomicUsize::new(0),
                samples: (0..samples_per_slot).map(|_| AtomicU32::new(0)).collect(),
            })
            .collect(),
        mask: slots - 1,
        written: Cursor(AtomicUsize::new(0)),
        released: Cursor(AtomicUsize::new(0)),
    });
    (
        Producer {
            ring: ring.clone(),
            cursor: 0,
        },
        Consumer {
            ring,
            cursor: 0,
            offset: 0,
        },
    )
}

impl Producer {
    pub fn is_full(&self) -> bool {
        self.cursor
            .wrapping_sub(self.ring.released.0.load(Ordering::Acquire))
            == self.ring.slots.len()
    }

    pub fn push(&mut self, tag: Block, samples: &[f32]) -> bool {
        let slot = &self.ring.slots[self.cursor & self.ring.mask];
        let channels = usize::from(tag.channels);
        if channels == 0
            || tag.sample_rate == 0
            || samples.is_empty()
            || samples.len() % channels != 0
            || samples.len() > slot.samples.len()
            || self.is_full()
        {
            return false;
        }
        slot.epoch.store(tag.epoch, Ordering::Relaxed);
        slot.start.store(tag.start, Ordering::Relaxed);
        slot.channels
            .store(u32::from(tag.channels), Ordering::Relaxed);
        slot.sample_rate.store(tag.sample_rate, Ordering::Relaxed);
        slot.frames
            .store(samples.len() / channels, Ordering::Relaxed);
        for (dest, sample) in slot.samples.iter().zip(samples) {
            dest.store(sample.to_bits(), Ordering::Relaxed);
        }
        self.cursor = self.cursor.wrapping_add(1);
        self.ring.written.0.store(self.cursor, Ordering::Release);
        true
    }
}

impl Consumer {
    pub fn is_empty(&self) -> bool {
        self.cursor == self.ring.written.0.load(Ordering::Acquire)
    }

    fn release_slot(&mut self) {
        self.offset = 0;
        self.cursor = self.cursor.wrapping_add(1);
        self.ring.released.0.store(self.cursor, Ordering::Release);
    }

    /// Copy the requested span without waiting. Return the number of missing
    /// frames. Late or invalid-epoch data is discarded. Future data stays queued.
    pub fn read_at(&mut self, tag: Block, out: &mut [f32]) -> usize {
        self.read_spans(tag, out, |_, _| {})
    }

    pub(crate) fn read_spans(
        &mut self,
        tag: Block,
        out: &mut [f32],
        mut visit: impl FnMut(&mut [f32], bool),
    ) -> usize {
        out.fill(0.0);
        let channels = usize::from(tag.channels);
        if channels == 0 {
            return 0;
        }
        let frames = out.len() / channels;
        let mut copied = 0;
        let mut at = 0;
        // Snapshot once: a fast producer cannot make the callback loop forever.
        let ready = self.ring.written.0.load(Ordering::Acquire);
        while at < frames && self.cursor != ready {
            let slot = &self.ring.slots[self.cursor & self.ring.mask];
            let start = slot.start.load(Ordering::Relaxed);
            let length = slot.frames.load(Ordering::Relaxed);
            let wanted = tag.start.saturating_add(at as u64);
            if slot.epoch.load(Ordering::Relaxed) != tag.epoch
                || slot.channels.load(Ordering::Relaxed) != u32::from(tag.channels)
                || slot.sample_rate.load(Ordering::Relaxed) != tag.sample_rate
                || start.saturating_add(length as u64) <= wanted
            {
                self.release_slot();
                continue;
            }
            let position = start.saturating_add(self.offset as u64);
            if position > wanted {
                let gap = (position - wanted).min((frames - at) as u64) as usize;
                visit(&mut out[at * channels..(at + gap) * channels], false);
                at += gap;
                continue;
            }
            self.offset = (wanted - start) as usize;
            let count = (frames - at).min(length - self.offset);
            let dest = &mut out[at * channels..(at + count) * channels];
            let source = self.offset * channels;
            for (sample, cell) in dest
                .iter_mut()
                .zip(&slot.samples[source..source + count * channels])
            {
                *sample = f32::from_bits(cell.load(Ordering::Relaxed));
            }
            visit(dest, true);
            self.offset += count;
            at += count;
            copied += count;
            if self.offset == length {
                self.release_slot();
            }
        }
        if at < frames {
            visit(&mut out[at * channels..frames * channels], false);
        }
        frames - copied
    }
}
