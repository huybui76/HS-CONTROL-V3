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
    pos_micro: Arc<AtomicU64>,
    running: Arc<AtomicBool>,
    /// Observed peak output level (0..1), for diagnostics.
    peak_milli: Arc<AtomicU64>,
    /// Number of renders that found the position stale (should stay 0).
    stale_renders: Arc<AtomicU64>,
    /// Total blocks rendered by the device (0 means the callback never ran).
    blocks: Arc<AtomicU64>,
}

impl AudioBridge {
    pub fn new() -> Self {
        AudioBridge {
            pos_micro: Arc::new(AtomicU64::new(0)),
            running: Arc::new(AtomicBool::new(false)),
            peak_milli: Arc::new(AtomicU64::new(0)),
            stale_renders: Arc::new(AtomicU64::new(0)),
            blocks: Arc::new(AtomicU64::new(0)),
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
    pub fn blocks(&self) -> u64 { self.blocks.load(Ordering::Relaxed) }

    /// Build the sink handed to a backend.
    pub fn sink<M: MixerHandle>(&self, mixer: M) -> BridgeSink<M> {
        BridgeSink { bridge: self.clone(), mixer, last_pos: f64::NAN }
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
    fn remove_source(&mut self, id: &str);
    fn format(&self) -> SourceFormat;
}

pub struct BridgeSink<M: MixerHandle> {
    bridge: AudioBridge,
    mixer: M,
    last_pos: f64,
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
        self.last_pos = pos;
        self.mixer.render_block(pos, out, channels, sample_rate);
        self.bridge.blocks.fetch_add(1, Ordering::Relaxed);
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
    pub fn stats(&self) -> crate::audio::mixer::MixStats {
        self.inner.lock().unwrap().stats().clone()
    }
    pub fn voice_count(&self) -> usize { self.inner.lock().unwrap().voice_count() }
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
        let mut m = self.inner.lock().unwrap();
        m.remove_voice(&id);
        let mut v = super::mixer::Voice::new(id, source, start_frame);
        v.duration_frames = duration_frames;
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
        let mut v = super::mixer::Voice::new(id, source, start_frame);
        v.duration_frames = duration_frames;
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
