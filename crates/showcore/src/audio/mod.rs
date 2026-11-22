//! Audio subsystem — backend-agnostic.
//!
//! Design rules (see `docs/AUDIO-ARCHITECTURE-NOTE.md`):
//!  * no device enumeration happens here; backends report readiness asynchronously
//!  * the mixer renders from the master clock, it never keeps its own time
//!  * a missing or disappearing device degrades to silence, never to a stopped show
//!  * no macOS type crosses this boundary, so a Windows backend is a drop-in

pub mod backend;
pub mod bridge;
pub mod buffered;
#[cfg(feature = "decode")]
pub mod decode;
pub mod mixer;
pub mod ring;
pub mod resample;
pub mod schedule;
pub mod peak;
pub mod source;

pub use mixer::{Mixer, MixStats};
pub use peak::{PeakPyramid, PeakLevel};
pub use source::{AudioSource, SilentSource, SourceFormat};

/// What a backend reports about itself. No platform handles, just facts.
#[derive(Debug, Clone, PartialEq)]
pub struct BackendInfo {
    pub name: String,
    pub sample_rate: u32,
    pub channels: u16,
    pub buffer_frames: u32,
}

impl BackendInfo {
    /// Latency the backend adds between render and speaker. Used only for
    /// *diagnostics and alignment*, never to advance the clock.
    pub fn buffer_secs(&self) -> f64 {
        self.buffer_frames as f64 / self.sample_rate as f64
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AudioError {
    #[error("no audio backend available")]
    NoBackend,
    #[error("device enumeration timed out")]
    EnumerationTimeout,
    #[error("device unavailable: {0}")]
    DeviceUnavailable(String),
    #[error("unsupported format: {0}")]
    UnsupportedFormat(String),
    #[error("backend error: {0}")]
    Backend(String),
}

/// The callback a backend invokes to get samples. Implemented by [`Mixer`].
pub trait AudioSink: Send {
    /// Fill `out` (interleaved, `channels` wide) with the next audio for the
    /// show position implied by the master clock.
    fn render(&mut self, out: &mut [f32], channels: u16, sample_rate: u32);
}

/// A backend can expose its own playhead so the engine can *observe* drift.
/// It must never be used to *drive* the master clock.
pub trait AudioClockRef: Send {
    /// Frames rendered since the backend started.
    fn frames_rendered(&self) -> u64;
    fn sample_rate(&self) -> u32;
    /// Seconds of audio actually delivered to the device.
    fn playhead_secs(&self) -> f64 {
        self.frames_rendered() as f64 / self.sample_rate().max(1) as f64
    }
}

/// The whole platform surface for audio.
pub trait AudioBackend: Send {
    fn is_running(&self) -> bool { true }
    fn health_error(&self) -> Option<String> { None }
    fn describe(&self) -> BackendInfo;
    fn start(&mut self, sink: Box<dyn AudioSink>) -> Result<(), AudioError>;
    fn stop(&mut self);
    fn clock_ref(&self) -> Option<Box<dyn AudioClockRef>>;
}

/// A backend that produces nothing. Used in tests, in SAFE mode, and when no
/// device is available — the show keeps running silently.
pub struct NullBackend {
    info: BackendInfo,
}

impl NullBackend {
    pub fn new() -> Self {
        NullBackend {
            info: BackendInfo {
                name: "none".into(),
                sample_rate: 48_000,
                channels: 2,
                buffer_frames: 512,
            },
        }
    }
}

impl Default for NullBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioBackend for NullBackend {
    fn describe(&self) -> BackendInfo { self.info.clone() }
    fn start(&mut self, _sink: Box<dyn AudioSink>) -> Result<(), AudioError> { Ok(()) }
    fn stop(&mut self) {}
    fn clock_ref(&self) -> Option<Box<dyn AudioClockRef>> { None }
}
