//! Bridge between the master clock and a device callback thread.
//!
//! The backend's render callback runs on the audio thread and must be wait-free:
//! it cannot lock the engine, and it must never read a stale position. So the
//! show position is published into an atomic that the engine updates, and the
//! callback only reads that atomic plus its own mixer.
//!
//! Invariant: the callback never *writes* the clock. Audio follows, it never leads.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use super::mixer::Mixer;
use super::{AudioSink, SourceFormat};
use crate::audio::source::AudioSource;

/// Published show position, stored as (frame * 1e6) in a u64.
pub struct AudioBridge {
    /// Callbacks where the position advanced by more than one buffer, i.e. at
    /// least one device period produced no audio.
    pub gaps: Arc<AtomicU64>,
    /// Largest observed per-callback advance, in 1e-6 show frames.
    pub max_advance_milli: Arc<AtomicU64>,
    /// Total callbacks seen, for computing a gap rate.
    pub callbacks: Arc<AtomicU64>,
    /// Callbacks used for interval statistics (excludes the settling period).
    pub periods_seen: Arc<AtomicU64>,
    /// Callbacks whose work exceeded one device period (device underran).
    pub underruns: Arc<AtomicU64>,
    /// Callbacks that arrived more than 1.5 periods late.
    pub overruns: Arc<AtomicU64>,
    /// Longest single callback work time, in nanoseconds.
    pub max_work_nanos: Arc<AtomicU64>,
    pos_micro: Arc<AtomicU64>,
    running: Arc<AtomicBool>,
    /// Observed peak output level (0..1), for diagnostics.
    peak_milli: Arc<AtomicU64>,
    /// Number of renders that found the position stale (should stay 0).
    stale_renders: Arc<AtomicU64>,
    /// Total blocks rendered by the device (0 means the callback never ran).
    blocks: Arc<AtomicU64>,
    frames_out: Arc<AtomicU64>,
}

impl AudioBridge {
    pub fn new() -> Self {
        AudioBridge {
            pos_micro: Arc::new(AtomicU64::new(0)),
            running: Arc::new(AtomicBool::new(false)),
            peak_milli: Arc::new(AtomicU64::new(0)),
            stale_renders: Arc::new(AtomicU64::new(0)),
            blocks: Arc::new(AtomicU64::new(0)),
            frames_out: Arc::new(AtomicU64::new(0)),
            gaps: Arc::new(AtomicU64::new(0)),
            max_advance_milli: Arc::new(AtomicU64::new(0)),
            callbacks: Arc::new(AtomicU64::new(0)),
            periods_seen: Arc::new(AtomicU64::new(0)),
            underruns: Arc::new(AtomicU64::new(0)),
            overruns: Arc::new(AtomicU64::new(0)),
            max_work_nanos: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Called by the engine tick (or the transport) with the authoritative position.
    pub fn publish(&self, frame: f64) {
        let micro = (frame.max(0.0) * 1_000_000.0) as u64;
        self.pos_micro.store(micro, Ordering::Release);
    }

    pub fn position(&self) -> f64 {
        self.pos_micro.load(Ordering::Acquire) as f64 / 1_000_000.0
    }

    pub fn set_running(&self, on: bool) { self.running.store(on, Ordering::Release); }
    pub fn running(&self) -> bool { self.running.load(Ordering::Acquire) }
    /// Maximum output peak observed since construction.
    pub fn peak(&self) -> f64 { self.peak_milli.load(Ordering::Relaxed) as f64 / 1000.0 }
    pub fn reset_peak(&self) { self.peak_milli.store(0, Ordering::Relaxed); }
    pub fn stale_renders(&self) -> u64 { self.stale_renders.load(Ordering::Relaxed) }
    /// Callbacks separated by more than 1.5 device periods: at least one period
    /// produced no audio.
    pub fn gaps(&self) -> u64 { self.gaps.load(Ordering::Relaxed) }
    pub fn underruns(&self) -> u64 { self.underruns.load(Ordering::Relaxed) }
    pub fn overruns(&self) -> u64 { self.overruns.load(Ordering::Relaxed) }
    pub fn max_work_ms(&self) -> f64 { self.max_work_nanos.load(Ordering::Relaxed) as f64 / 1e6 }

    /// Largest interval between callbacks, in MILLISECONDS.
    pub fn max_callback_interval_ms(&self) -> f64 { self.max_advance_milli.load(Ordering::Relaxed) as f64 / 1000.0 }
    pub fn callbacks(&self) -> u64 { self.callbacks.load(Ordering::Relaxed) }
    pub fn blocks(&self) -> u64 { self.blocks.load(Ordering::Relaxed) }
    /// Frames the device callback actually produced. Use this, not blocks x a guess.
    pub fn frames_out(&self) -> u64 { self.frames_out.load(Ordering::Relaxed) }

    /// Build the sink handed to a backend.
    pub fn sink<M: MixerHandle>(&self, mixer: M) -> BridgeSink<M> {
        BridgeSink { bridge: self.clone(), mixer, last_pos: f64::NAN, last_callback: None }
    }
}

impl Clone for AudioBridge {
    fn clone(&self) -> Self {
        AudioBridge {
            pos_micro: self.pos_micro.clone(),
            running: self.running.clone(),
            peak_milli: self.peak_milli.clone(),
            stale_renders: self.stale_renders.clone(),
            blocks: self.blocks.clone(),
            frames_out: self.frames_out.clone(),
            gaps: self.gaps.clone(),
            max_advance_milli: self.max_advance_milli.clone(),
            callbacks: self.callbacks.clone(),
            periods_seen: self.periods_seen.clone(),
            underruns: self.underruns.clone(),
            overruns: self.overruns.clone(),
            max_work_nanos: self.max_work_nanos.clone(),
        }
    }
}

impl Default for AudioBridge {
    fn default() -> Self { Self::new() }
}

/// Anything that can render a block from a show position.
pub trait MixerHandle: Send + 'static {
    fn render_block(&mut self, show_frame: f64, out: &mut [f32], channels: u16, sample_rate: u32) -> f64;
    fn add_source(&mut self, id: String, source: Box<dyn AudioSource>, start_frame: u64, duration_frames: u64);
    /// Register a source that begins `source_offset` frames into the file.
    ///
    /// This is what makes a left trim audible: the clip's timeline position moves
    /// and the source-in moves with it, so the audio under the remaining part does
    /// not slide.
    fn add_source_at(&mut self, id: String, source: Box<dyn AudioSource>,
                     start_frame: u64, duration_frames: u64, source_offset: u64);
    fn remove_source(&mut self, id: &str);
    fn format(&self) -> SourceFormat;
}

pub struct BridgeSink<M: MixerHandle> {
    bridge: AudioBridge,
    mixer: M,
    last_pos: f64,
    /// Arrival time of the previous callback, for dropout detection.
    last_callback: Option<std::time::Instant>,
}

impl<M: MixerHandle> AudioSink for BridgeSink<M> {
    fn render(&mut self, out: &mut [f32], channels: u16, sample_rate: u32) {
        if !self.bridge.running() {
            for s in out.iter_mut() { *s = 0.0; }
            return;
        }
        let pos = self.bridge.position();
        if pos == self.last_pos {
            self.bridge.stale_renders.fetch_add(1, Ordering::Relaxed);
        }
        // Detect a skipped device period by CALLBACK ARRIVAL TIME.
        //
        // An earlier version compared the published show position between
        // callbacks. That measures publish jitter, not underruns: the engine
        // publishes on its own schedule, so the callback legitimately sees the same
        // value twice and then a double step. Arrival time is the honest signal -
        // if consecutive callbacks are more than ~1.5 buffer periods apart, the
        // device produced silence in between.
        let buffer_frames = out.len() as f64 / channels.max(1) as f64;
        let period = buffer_frames / sample_rate as f64;
        let now = std::time::Instant::now();
        if let Some(prev) = self.last_callback {
            let dt = now.duration_since(prev).as_secs_f64();
            let milli = (dt * 1e6) as u64;
            self.bridge.max_advance_milli.fetch_max(milli, Ordering::Relaxed);
            self.bridge.periods_seen.fetch_add(1, Ordering::Relaxed);
            // Overrun of the arrival interval: the device had to wait for us.
            if self.bridge.periods_seen.load(Ordering::Relaxed) > 20 && dt > period * 1.5 {
                self.bridge.gaps.fetch_add(1, Ordering::Relaxed);
                self.bridge.overruns.fetch_add(1, Ordering::Relaxed);
            }
        }
        self.last_callback = Some(now);
        self.last_pos = pos;
        self.bridge.callbacks.fetch_add(1, Ordering::Relaxed);
        let work_start = std::time::Instant::now();
        self.mixer.render_block(pos, out, channels, sample_rate);
        // Callback work that exceeds its own period cannot be absorbed: the device
        // underruns. This is the signal that catches a stall INSIDE the callback,
        // which the arrival-interval check above is blind to.
        let work = work_start.elapsed().as_secs_f64();
        self.bridge.max_work_nanos.fetch_max((work * 1e9) as u64, Ordering::Relaxed);
        if self.bridge.periods_seen.load(Ordering::Relaxed) > 20 && work > period {
            self.bridge.gaps.fetch_add(1, Ordering::Relaxed);
            self.bridge.underruns.fetch_add(1, Ordering::Relaxed);
        }
        self.bridge.blocks.fetch_add(1, Ordering::Relaxed);
        self.bridge.frames_out.fetch_add(out.len() as u64 / channels.max(1) as u64,
                                         Ordering::Relaxed);
        // publish peak for the meters
        let mut peak = 0.0f32;
        for &s in out.iter() { if s.abs() > peak { peak = s.abs(); } }
        // Running maximum: a single `store` kept only the LAST block's peak,
        // which reads 0 once the clip has finished (this masked a working tone).
        self.bridge
            .peak_milli
            .fetch_max((peak as f64 * 1000.0) as u64, Ordering::Relaxed);
    }
}

/// A mixer shared between the engine thread and the device callback.
///
/// Voices can be added/removed at any time without reopening the audio stream,
/// which is what lets the UI place a clip while the show is already running.
#[derive(Clone)]
pub struct SharedMixer {
    inner: Arc<std::sync::Mutex<Mixer>>,
}

impl SharedMixer {
    pub fn new(rate: crate::time::Rate) -> Self {
        SharedMixer { inner: Arc::new(std::sync::Mutex::new(Mixer::new(rate))) }
    }
    /// Direct access for setup code that runs off the audio thread.
    ///
    /// Never call this from the device callback: it blocks.
    pub fn inner_mut(&self) -> std::sync::MutexGuard<'_, Mixer> { self.inner.lock().unwrap() }

    pub fn stats(&self) -> crate::audio::mixer::MixStats {
        self.inner.lock().unwrap().stats().clone()
    }
    pub fn voice_count(&self) -> usize { self.inner.lock().unwrap().voice_count() }
    /// Show audio only.
    pub fn timeline_voice_count(&self) -> usize { self.inner.lock().unwrap().timeline_voice_count() }
    /// Library preview only.
    pub fn preview_count(&self) -> usize { self.inner.lock().unwrap().preview_count() }
}

impl MixerHandle for SharedMixer {
    fn render_block(&mut self, show_frame: f64, out: &mut [f32], channels: u16, sample_rate: u32) -> f64 {
        // `try_lock` keeps the audio callback from ever blocking on the UI.
        // If the lock is contended we output silence for this block and let the
        // mixer's position logic absorb it on the next one.
        match self.inner.try_lock() {
            Ok(mut m) => {
                // Record the device rate the first time we see it, so voices added
                // LATER can prebuild their resampler off the audio thread.
                if m.device_rate() != Some(sample_rate) {
                    let q = m.quality();
                    m.set_device_rate(sample_rate, q);
                }
                m.render_at(show_frame, out, channels, sample_rate)
            }
            Err(_) => {
                for s in out.iter_mut() { *s = 0.0; }
                show_frame
            }
        }
    }
    fn add_source(&mut self, id: String, source: Box<dyn AudioSource>, start_frame: u64, duration_frames: u64) {
        self.add_source_at(id, source, start_frame, duration_frames, 0);
    }
    fn add_source_at(&mut self, id: String, source: Box<dyn AudioSource>,
                     start_frame: u64, duration_frames: u64, source_offset: u64) {
        let mut m = self.inner.lock().unwrap();
        m.remove_voice(&id);
        let mut v = super::mixer::Voice::new(id, source, start_frame);
        v.duration_frames = duration_frames;
        v.source_offset = source_offset;
        m.add_voice(v);
    }
    fn remove_source(&mut self, id: &str) { self.inner.lock().unwrap().remove_voice(id); }
    fn format(&self) -> SourceFormat { SourceFormat { sample_rate: 48_000, channels: 2 } }
}

impl MixerHandle for Mixer {
    fn render_block(&mut self, show_frame: f64, out: &mut [f32], channels: u16, sample_rate: u32) -> f64 {
        self.render_at(show_frame, out, channels, sample_rate)
    }
    fn add_source(&mut self, id: String, source: Box<dyn AudioSource>, start_frame: u64, duration_frames: u64) {
        self.add_source_at(id, source, start_frame, duration_frames, 0);
    }
    fn add_source_at(&mut self, id: String, source: Box<dyn AudioSource>,
                     start_frame: u64, duration_frames: u64, source_offset: u64) {
        let mut v = super::mixer::Voice::new(id, source, start_frame);
        v.duration_frames = duration_frames;
        v.source_offset = source_offset;
        self.add_voice(v);
    }
    fn remove_source(&mut self, id: &str) { self.remove_voice(id); }
    fn format(&self) -> SourceFormat {
        SourceFormat { sample_rate: 48_000, channels: 2 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publish_and_read_position() {
        let b = AudioBridge::new();
        b.publish(12.5);
        assert!((b.position() - 12.5).abs() < 1e-6);
        b.publish(0.0);
        assert_eq!(b.position(), 0.0);
    }

    #[test]
    fn sink_is_silent_when_not_running() {
        let b = AudioBridge::new();
        let mut sink = b.sink(Mixer::new(crate::time::Rate::FPS_30));
        let mut out = vec![1.0f32; 64];
        sink.render(&mut out, 2, 48_000);
        assert!(out.iter().all(|&s| s == 0.0), "not running must be silent");
    }

    #[test]
    fn sink_reports_stale_positions() {
        let b = AudioBridge::new();
        b.set_running(true);
        b.publish(0.0);
        let mut sink = b.sink(Mixer::new(crate::time::Rate::FPS_30));
        let mut out = vec![0.0f32; 64];
        sink.render(&mut out, 2, 48_000);
        sink.render(&mut out, 2, 48_000); // same position twice
        assert!(b.stale_renders() >= 1, "a non-advancing position must be visible in diagnostics");
    }

    #[test]
    fn bridge_is_shareable_across_threads() {
        let b = AudioBridge::new();
        let b2 = b.clone();
        std::thread::spawn(move || b2.publish(42.0)).join().unwrap();
        assert!((b.position() - 42.0).abs() < 1e-6);
    }
}
