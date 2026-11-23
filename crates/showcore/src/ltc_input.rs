//! Audio input capture wired to the LTC decoder.
//!
//! Kept separate from the decoder so the decoder stays a pure function of samples
//! and can be tested without a device. This module owns the device, converts to
//! mono, and publishes the most recent decoded frame plus its age.
//!
//! Capture runs on its own thread because `cpal::Stream` is `!Send`; the same
//! constraint discovered during Phase 6 output work applies here.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::ltc::{LtcDecoder, LtcFrame};
use crate::time::Rate;

struct Observation {
    frame: LtcFrame,
    sequence: u64,
    received: Instant,
}

/// Shared state between the capture callback and the UI/engine.
pub struct LtcState {
    /// Most recent decoded frame, if any.
    latest: Mutex<Option<Observation>>,
    /// Monotonic sequence number, bumped on every decoded frame.
    seq: AtomicU64,
    /// True when a signal is present (a frame decoded recently).
    present: AtomicBool,
    /// Frames decoded in total.
    total: AtomicU64,
    /// Frames rejected by the decoder.
    rejected: AtomicU64,
    /// Peak input level, for a "is there a signal at all" indicator.
    peak: Mutex<f32>,
}

impl LtcState {
    pub fn new() -> Arc<Self> {
        Arc::new(LtcState {
            latest: Mutex::new(None),
            seq: AtomicU64::new(0),
            present: AtomicBool::new(false),
            total: AtomicU64::new(0),
            rejected: AtomicU64::new(0),
            peak: Mutex::new(0.0),
        })
    }

    pub fn latest(&self) -> Option<LtcFrame> {
        self.latest.lock().unwrap().as_ref().map(|observation| observation.frame.clone())
    }

    /// Read a coherent frame and sequence from the same capture callback.
    pub fn latest_fresh(&self, stale_ms: u64) -> Option<(u64, LtcFrame)> {
        let latest = self.latest.lock().ok()?;
        let observation = latest.as_ref()?;
        (observation.received.elapsed().as_millis() <= stale_ms as u128)
            .then(|| (observation.sequence, observation.frame.clone()))
    }
    pub fn seq(&self) -> u64 { self.seq.load(Ordering::Relaxed) }
    pub fn total(&self) -> u64 { self.total.load(Ordering::Relaxed) }
    pub fn rejected(&self) -> u64 { self.rejected.load(Ordering::Relaxed) }
    pub fn peak(&self) -> f32 { *self.peak.lock().unwrap() }

    /// True when a frame was decoded within `stale_ms`.
    pub fn is_live(&self, stale_ms: u64) -> bool {
        self.latest.lock().is_ok_and(|latest| latest.as_ref()
            .is_some_and(|observation| observation.received.elapsed().as_millis() <= stale_ms as u128))
    }

    /// Feed mono samples directly. Used by the capture callback and by tests.
    pub fn feed(&self, dec: &mut LtcDecoder, samples: &[f32]) {
        for s in samples {
            {
                let mut p = self.peak.lock().unwrap();
                if s.abs() > *p { *p = s.abs(); }
            }
            if let Some(f) = dec.push(*s) {
                self.total.fetch_add(1, Ordering::Relaxed);
                let mut latest = self.latest.lock().unwrap();
                let sequence = self.seq.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
                *latest = Some(Observation { frame: f, sequence, received: Instant::now() });
                self.present.store(true, Ordering::Relaxed);
            }
        }
        // decay the peak so the meter falls when the signal stops
        let mut p = self.peak.lock().unwrap();
        *p *= 0.999;
    }

    /// Reset the "present" flag when no frame has arrived recently.
    pub fn tick_staleness(&self, stale_ms: u64) {
        if !self.is_live(stale_ms) {
            self.present.store(false, Ordering::Relaxed);
        }
    }
}

impl Default for LtcState {
    fn default() -> Self {
        Arc::try_unwrap(LtcState::new()).unwrap_or_else(|_| LtcState {
            latest: Mutex::new(None),
            seq: AtomicU64::new(0),
            present: AtomicBool::new(false),
            total: AtomicU64::new(0),
            rejected: AtomicU64::new(0),
            peak: Mutex::new(0.0),
        })
    }
}

/// Which audio device to capture from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputDeviceInfo {
    pub name: String,
    pub channels: u16,
    pub sample_rate: u32,
}

/// List input-capable devices without opening a stream.
///
/// Device enumeration has hung on this host before when a Bluetooth device was the
/// default output, so callers must never do this on the show thread.
#[cfg(feature = "cpal-backend")]
pub fn list_input_devices() -> Result<Vec<InputDeviceInfo>, String> {
    use cpal::traits::{DeviceTrait, HostTrait};
    let host = cpal::default_host();
    let devices = host.input_devices().map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for d in devices {
        let name = d.name().unwrap_or_else(|_| "<unnamed>".into());
        let cfg = d.default_input_config();
        match cfg {
            Ok(c) => out.push(InputDeviceInfo {
                name,
                channels: c.channels(),
                sample_rate: c.sample_rate().0,
            }),
            Err(_) => out.push(InputDeviceInfo { name, channels: 0, sample_rate: 0 }),
        }
    }
    Ok(out)
}

#[cfg(not(feature = "cpal-backend"))]
pub fn list_input_devices() -> Result<Vec<InputDeviceInfo>, String> {
    Ok(Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ltc::encode_sequence;

    #[test]
    fn state_reports_decoded_frames_from_a_synthetic_signal() {
        // The same path the capture callback uses, without a device.
        let st = LtcState::new();
        let rate = Rate::FPS_30;
        let sr = 48_000;
        let frames: Vec<(u32, u32, u32, u32, bool)> =
            (0..4u32).map(|n| (0, 0, 1, n, false)).collect();
        let sig = encode_sequence(&frames, sr, rate);
        let mut dec = LtcDecoder::new(sr, rate);
        st.feed(&mut dec, &sig);
        assert_eq!(st.total(), 4, "four frames must be counted");
        assert_eq!(st.seq(), 4);
        assert!(st.is_live(10_000), "a frame just arrived, so it is live");
        assert_eq!(st.latest().unwrap().seconds, 1);
        assert!(st.peak() > 0.0, "peak must reflect the signal");
    }

    #[test]
    fn silence_leaves_no_frames_and_staleness_clears_presence() {
        let st = LtcState::new();
        let mut dec = LtcDecoder::new(48_000, Rate::FPS_30);
        st.feed(&mut dec, &vec![0.0f32; 48_000]);
        assert_eq!(st.total(), 0);
        assert!(st.latest().is_none());
        st.tick_staleness(0);
        assert!(!st.is_live(0), "no frame ever arrived");
    }

    #[test]
    fn stale_window_behaves() {
        let st = LtcState::new();
        assert!(!st.is_live(1000), "nothing decoded yet");
        let mut dec = LtcDecoder::new(48_000, Rate::FPS_30);
        let frames = [(0u32, 0u32, 0u32, 0u32, false)];
        let sig = encode_sequence(&frames, 48_000, Rate::FPS_30);
        st.feed(&mut dec, &sig);
        assert!(st.is_live(60_000));
        // a zero-length staleness window must consider the just-arrived frame stale
        std::thread::sleep(std::time::Duration::from_millis(2));
        assert!(!st.is_live(0));
    }
}
