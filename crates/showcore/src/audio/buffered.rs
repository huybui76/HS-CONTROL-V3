//! Render-ahead PCM delivery. Only the sink is called by the audio device.
//! The caller owns the render worker and supplies its authoritative clock.
use std::{
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::Instant,
};

use super::{
    bridge::AudioBridge,
    ring::{pcm_ring, Block, Consumer, Epoch, Producer},
    AudioSink,
};
use crate::time::Rate;

// Spare slots allow a new generation to render while invalidated slots
// wait for the consumer. Only four blocks of the current generation are queued.
const RING_BLOCKS: usize = 8;
const LEAD_BLOCKS: u64 = 4;
const MAX_FRAMES: usize = 4096;
// Keep headroom for layout changes within the same device session. Devices
// with a wider reported layout get a larger ring before the callback opens.
const CHANNEL_HEADROOM: usize = 64;
const GAP_FADE_FRAMES: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceFormat {
    pub sample_rate: u32,
    pub channels: u16,
    pub frames: u16,
}

#[derive(Clone, Copy)]
pub struct ClockPosition {
    pub frame: f64,
    pub rate: Rate,
    pub playing: bool,
    pub trim_ppm: i64,
    pub published_at: Instant,
}

struct Feedback {
    format: AtomicU64,
    head: AtomicU64,
    next_at_ns: AtomicU64,
    sequence: AtomicU64,
    origin: Instant,
}

pub struct RenderAhead {
    producer: Producer,
    feedback: Arc<Feedback>,
    epoch: Epoch,
    last_epoch: Option<u64>,
    last_layout: Option<(u32, u16)>,
    next: u64,
    scratch: Box<[f32]>,
}

pub struct BufferedSink {
    consumer: Consumer,
    bridge: AudioBridge,
    feedback: Arc<Feedback>,
    epoch: Epoch,
    seen_epoch: u64,
    head: u64,
    last: Box<[f32]>,
    fade_from: Box<[f32]>,
    fade_progress: usize,
    playing_pcm: bool,
}

pub fn buffered_output(
    bridge: AudioBridge,
    epoch: Epoch,
    device_channels: u16,
) -> (RenderAhead, BufferedSink) {
    let channels = usize::from(device_channels).max(CHANNEL_HEADROOM);
    let (producer, consumer) = pcm_ring(RING_BLOCKS, MAX_FRAMES * channels);
    let feedback = Arc::new(Feedback {
        format: AtomicU64::new(0),
        head: AtomicU64::new(0),
        next_at_ns: AtomicU64::new(0),
        sequence: AtomicU64::new(0),
        origin: Instant::now(),
    });
    let ahead = RenderAhead {
        producer,
        feedback: feedback.clone(),
        epoch: epoch.clone(),
        last_epoch: None,
        last_layout: None,
        next: 0,
        scratch: vec![0.0; MAX_FRAMES * channels].into_boxed_slice(),
    };
    let sink = BufferedSink {
        consumer,
        bridge,
        feedback,
        epoch,
        seen_epoch: 0,
        head: 0,
        last: vec![0.0; channels].into_boxed_slice(),
        fade_from: vec![0.0; channels].into_boxed_slice(),
        fade_progress: GAP_FADE_FRAMES,
        playing_pcm: false,
    };
    (ahead, sink)
}

impl RenderAhead {
    pub fn format(&self) -> Option<DeviceFormat> {
        let packed = self.feedback.format.load(Ordering::Acquire);
        (packed != 0).then(|| DeviceFormat {
            sample_rate: (packed >> 32) as u32,
            channels: (packed >> 16) as u16,
            frames: packed as u16,
        })
    }

    /// Produce one block. A changed epoch, format, or device cursor jump
    /// invalidates the worker's anchor. The supplied renderer runs off callback.
    pub fn produce(
        &mut self,
        epoch: u64,
        clock: ClockPosition,
        render: impl FnOnce(f64, DeviceFormat, bool, &mut [f32]),
    ) -> bool {
        if epoch != self.epoch.current() || self.producer.is_full() {
            return false;
        }
        let sequence = self.feedback.sequence.load(Ordering::SeqCst);
        if sequence % 2 != 0 {
            return false;
        }
        let Some(format) = self.format() else {
            return false;
        };
        let head = self.feedback.head.load(Ordering::SeqCst);
        let next_at_ns = self.feedback.next_at_ns.load(Ordering::SeqCst);
        if self.feedback.sequence.load(Ordering::SeqCst) != sequence {
            return false;
        }
        let layout = (format.sample_rate, format.channels);
        let reset =
            self.last_epoch != Some(epoch) || self.last_layout != Some(layout) || self.next < head;
        if reset {
            self.next = head;
        }
        if self.next - head >= LEAD_BLOCKS * u64::from(format.frames) {
            return false;
        }
        let queued_secs = (self.next - head) as f64 / f64::from(format.sample_rate);
        let published_at = clock
            .published_at
            .saturating_duration_since(self.feedback.origin)
            .as_secs_f64();
        let offset = next_at_ns as f64 / 1e9 + queued_secs - published_at;
        let position = if clock.playing {
            clock.frame + offset * clock.rate.as_f64() * (1.0 + clock.trim_ppm as f64 / 1_000_000.0)
        } else {
            clock.frame
        }
        .max(0.0);
        let samples =
            &mut self.scratch[..usize::from(format.frames) * usize::from(format.channels)];
        render(position, format, reset, samples);
        if self.epoch.current() != epoch
            || self.feedback.format.load(Ordering::Acquire) >> 16 != pack_format(format) >> 16
        {
            return false;
        }
        let tag = Block {
            epoch,
            start: self.next,
            channels: format.channels,
            sample_rate: format.sample_rate,
        };
        if !self.producer.push(tag, samples) {
            return false;
        }
        self.last_epoch = Some(epoch);
        self.last_layout = Some(layout);
        self.next += u64::from(format.frames);
        true
    }
}

fn pack_format(format: DeviceFormat) -> u64 {
    (u64::from(format.sample_rate) << 32)
        | (u64::from(format.channels) << 16)
        | u64::from(format.frames)
}

impl AudioSink for BufferedSink {
    fn render(&mut self, out: &mut [f32], channels: u16, sample_rate: u32) {
        let ch = usize::from(channels);
        if ch == 0 || ch > self.last.len() || sample_rate == 0 {
            out.fill(0.0);
            return;
        }
        let frames = out.len() / ch;
        if frames == 0 {
            out.fill(0.0);
            return;
        }
        let format = pack_format(DeviceFormat {
            sample_rate,
            channels,
            frames: frames.min(MAX_FRAMES) as u16,
        });
        let start = self.head;
        self.head = self.head.saturating_add(frames as u64);
        let duration_ns = frames as u64 * 1_000_000_000 / u64::from(sample_rate);
        let now_ns = self.feedback.origin.elapsed().as_nanos() as u64;
        self.feedback.sequence.fetch_add(1, Ordering::SeqCst);
        let old_format = self.feedback.format.load(Ordering::Relaxed);
        // Grow the producer block if the driver asks for larger slices. A
        // smaller slice can drain a partial block without invalidating PCM.
        if old_format >> 16 != format >> 16 {
            self.epoch.advance();
            self.feedback.format.store(format, Ordering::Release);
        } else if (old_format as u16) < format as u16 {
            self.feedback.format.store(format, Ordering::Release);
        }
        self.feedback.head.store(self.head, Ordering::SeqCst);
        self.feedback
            .next_at_ns
            .store(now_ns + duration_ns, Ordering::SeqCst);
        self.feedback.sequence.fetch_add(1, Ordering::SeqCst);
        if !self.bridge.running() {
            out.fill(0.0);
            return;
        }

        let epoch = self.epoch.current();
        if epoch != self.seen_epoch {
            // No sample from the invalidated epoch may bleed into the new one.
            self.seen_epoch = epoch;
            self.last.fill(0.0);
            self.playing_pcm = false;
            self.fade_progress = GAP_FADE_FRAMES;
        }
        let (last, from, progress, had_pcm) = (
            &mut self.last,
            &mut self.fade_from,
            &mut self.fade_progress,
            &mut self.playing_pcm,
        );
        let missing = self.consumer.read_spans(
            Block {
                epoch,
                start,
                channels,
                sample_rate,
            },
            out,
            |span, pcm| {
                if *had_pcm != pcm {
                    *had_pcm = pcm;
                    *progress = 0;
                    from[..ch].copy_from_slice(&last[..ch]);
                }
                for frame in span.chunks_exact_mut(ch) {
                    if *progress < GAP_FADE_FRAMES {
                        let mix = (*progress + 1) as f32 / GAP_FADE_FRAMES as f32;
                        for (sample, before) in frame.iter_mut().zip(&from[..ch]) {
                            *sample = *sample * mix + *before * (1.0 - mix);
                        }
                        *progress += 1;
                    }
                    last[..ch].copy_from_slice(frame);
                }
            },
        );
        let missing = if self.epoch.current() != epoch {
            out.fill(0.0);
            frames
        } else {
            missing
        };
        self.bridge.note_buffered_output(out, frames, missing);
    }
}
