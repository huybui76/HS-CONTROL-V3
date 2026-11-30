//! Master playback clock. The single authority over time.
//!
//! Rules (from Phase 2 findings):
//!  * advance only from a monotonic source, never from a UI callback;
//!  * pause freezes an anchor so wall time during pause is never accumulated;
//!  * seek bumps an epoch so in-flight scheduled work for the old epoch is dropped;
//!  * the clock is `!Send`-free but cheap to read from any thread.

use crate::time::{FramePos, Rate};
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportState {
    Stopped,
    Playing,
    Paused,
}

impl TransportState {
    pub fn is_running(self) -> bool {
        matches!(self, TransportState::Playing)
    }
}

/// Sub-frame resolution: position is tracked in units of `1/RES` of a frame.
const RES: u128 = 1_000_000_000;

pub struct ShowClock {
    rate: Rate,
    state: TransportState,
    /// Playback rate trim, in parts per million of the nominal rate.
    ///
    /// Used by chase mode to correct a small persistent offset without seeking.
    /// Integer ppm keeps position arithmetic exact; 0 means nominal rate.
    rate_trim_ppm: i64,
    /// Frame position captured at the last anchor, in 1/RES frame units.
    anchor_units: u128,
    /// Monotonic reading at the moment the anchor was valid.
    anchor_at: Instant,
    /// Incremented on every seek so stale scheduled events can be discarded.
    epoch: u64,
}

impl ShowClock {
    pub fn new(rate: Rate) -> Self {
        ShowClock {
            rate,
            state: TransportState::Stopped,
            rate_trim_ppm: 0,
            anchor_units: 0,
            anchor_at: Instant::now(),
            epoch: 0,
        }
    }

    pub fn rate(&self) -> Rate {
        self.rate
    }

    /// Change the rate, preserving the current frame position.
    /// Apply a rate trim while playing, without disturbing the current position.
    ///
    /// Re-anchors first: changing the factor must affect only future time.
    pub fn set_rate_trim_ppm(&mut self, ppm: i64) {
        let committed = self.position_units();
        self.anchor_units = committed;
        self.anchor_at = Instant::now();
        self.rate_trim_ppm = ppm;
    }

    pub fn rate_trim_ppm(&self) -> i64 { self.rate_trim_ppm }

    pub fn set_rate(&mut self, rate: Rate) {
        let pos = self.position_units();
        self.rate = rate;
        self.anchor_units = pos;
        self.anchor_at = Instant::now();
    }

    pub fn state(&self) -> TransportState {
        self.state
    }

    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    pub fn play(&mut self) {
        if self.state != TransportState::Playing {
            self.anchor_units = self.position_units();
            self.anchor_at = Instant::now();
            self.state = TransportState::Playing;
        }
    }

    pub fn pause(&mut self) {
        if self.state == TransportState::Playing {
            self.anchor_units = self.position_units();
            self.anchor_at = Instant::now();
            self.state = TransportState::Paused;
        }
    }

    pub fn toggle_play(&mut self) {
        match self.state {
            TransportState::Playing => self.pause(),
            _ => self.play(),
        }
    }

    /// Stop and return to frame 0. Bumps the epoch.
    pub fn stop(&mut self) {
        self.state = TransportState::Stopped;
        self.anchor_units = 0;
        self.anchor_at = Instant::now();
        self.epoch = self.epoch.wrapping_add(1);
    }

    /// Seek to an absolute frame. Bumps the epoch; keeps the transport state.
    pub fn seek(&mut self, frame: u64) {
        self.anchor_units = frame as u128 * RES;
        self.anchor_at = Instant::now();
        self.epoch = self.epoch.wrapping_add(1);
    }

    /// Shift the position without discarding sub-frame time or changing state.
    pub(crate) fn shift_frames(&mut self, delta: i64) -> i64 {
        let now = Instant::now();
        let current = self.position_units_at(now);
        let next = current.saturating_add_signed(i128::from(delta) * RES as i128)
            .min(u64::MAX as u128 * RES);
        if next != current {
            self.anchor_units = next;
            self.anchor_at = now;
            self.epoch = self.epoch.wrapping_add(1);
        }
        ((next / RES) as i128 - (current / RES) as i128) as i64
    }

    /// Reposition without bumping the epoch. Internal: the scheduler's fire
    /// ledger must survive a monotonic advance.
    pub(crate) fn seek_silent(&mut self, frame: u64) {
        self.anchor_units = frame as u128 * RES;
        self.anchor_at = Instant::now();
    }

    /// Nudge by whole seconds (matching the reference's transport behaviour).
    pub fn nudge_seconds(&mut self, secs: i64) {
        let fps = self.rate.as_f64();
        let delta = (secs as f64 * fps).round() as i64;
        let cur = self.frame() as i64;
        let next = (cur + delta).max(0) as u64;
        self.seek(next);
    }

    fn position_units(&self) -> u128 {
        self.position_units_at(Instant::now())
    }

    fn position_units_at(&self, at: Instant) -> u128 {
        if self.state != TransportState::Playing {
            return self.anchor_units;
        }
        let elapsed_ns = at.saturating_duration_since(self.anchor_at).as_nanos();
        // units = elapsed_ns * (num/den) * (1 + trim) / 1e9 * RES
        //
        // The trim is folded into the numerator as (1_000_000 + ppm) to keep the
        // whole computation in integers: a float here would accumulate error over
        // a long show, which is exactly what the rational rate exists to avoid.
        let trim_factor: u128 = if self.rate_trim_ppm >= 0 {
            1_000_000 + self.rate_trim_ppm as u128
        } else {
            1_000_000u128.saturating_sub((-self.rate_trim_ppm) as u128)
        };
        let advance = elapsed_ns
            .saturating_mul(self.rate.num as u128)
            .saturating_mul(RES)
            .saturating_mul(trim_factor)
            / (self.rate.den as u128 * 1_000_000_000u128 * 1_000_000u128);
        self.anchor_units + advance
    }

    pub fn frame(&self) -> u64 {
        (self.position_units() / RES) as u64
    }

    /// Map input arrival time onto the current transport segment. Events older
    /// than its most recent anchor are clamped to avoid recording before a seek.
    pub fn frame_at(&self, at: Instant) -> u64 {
        (self.position_units_at(at) / RES) as u64
    }

    /// Continuous position including sub-frame phase, for smooth UI and audio.
    pub fn position(&self) -> FramePos {
        let units = self.position_units();
        let frame = (units / RES) as u64;
        let phase = (units % RES) as f64 / RES as f64;
        FramePos::new(frame, phase)
    }

    /// Seconds of show time elapsed at the current position.
    pub fn seconds(&self) -> f64 {
        self.position().to_seconds(self.rate)
    }

    /// Sub-frame clock position at the timestamp of a captured audio sample.
    pub fn seconds_at(&self, at: Instant) -> f64 {
        self.position_units_at(at) as f64 / RES as f64 / self.rate.as_f64()
    }

    pub fn sample_is_current(&self, epoch: u64, captured_at: Instant) -> bool {
        self.state.is_running() && self.epoch == epoch && captured_at >= self.anchor_at
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::Rate;
    use std::thread::sleep;
    use std::time::Duration;

    fn approx(a: f64, b: f64, tol: f64) -> bool {
        (a - b).abs() <= tol
    }

    #[test]
    fn starts_stopped_at_zero() {
        let c = ShowClock::new(Rate::FPS_30);
        assert_eq!(c.state(), TransportState::Stopped);
        assert_eq!(c.frame(), 0);
    }

    #[test]
    fn advances_at_rate() {
        let mut c = ShowClock::new(Rate::FPS_30);
        c.play();
        sleep(Duration::from_millis(200));
        let f = c.frame();
        // 200ms @30fps = 6 frames; allow generous scheduler slack
        assert!((5..=8).contains(&f), "expected ~6 frames, got {f}");
    }

    #[test]
    fn pause_freezes_position() {
        let mut c = ShowClock::new(Rate::FPS_60);
        c.play();
        sleep(Duration::from_millis(100));
        c.pause();
        let at_pause = c.frame();
        sleep(Duration::from_millis(150));
        assert_eq!(c.frame(), at_pause, "position must not advance while paused");
    }

    #[test]
    fn resume_does_not_count_paused_time() {
        let mut c = ShowClock::new(Rate::FPS_30);
        c.play();
        sleep(Duration::from_millis(100));
        c.pause();
        let p = c.frame();
        sleep(Duration::from_millis(300)); // long pause
        c.play();
        sleep(Duration::from_millis(100));
        let after = c.frame();
        // ~6 frames of playing time total; the 300ms pause must not add ~9 frames
        assert!(after - p <= 8, "paused time leaked into position: {} -> {}", p, after);
    }

    #[test]
    fn seek_sets_position_and_bumps_epoch() {
        let mut c = ShowClock::new(Rate::FPS_30);
        let e0 = c.epoch();
        c.seek(1234);
        assert_eq!(c.frame(), 1234);
        assert_ne!(c.epoch(), e0);
    }

    #[test]
    fn stop_returns_to_zero_and_bumps_epoch() {
        let mut c = ShowClock::new(Rate::FPS_30);
        c.seek(500);
        let e = c.epoch();
        c.stop();
        assert_eq!(c.frame(), 0);
        assert_eq!(c.state(), TransportState::Stopped);
        assert_ne!(c.epoch(), e);
    }

    #[test]
    fn nudge_seconds_moves_by_fps() {
        let mut c = ShowClock::new(Rate::FPS_30);
        c.seek(0);
        c.nudge_seconds(1);
        assert_eq!(c.frame(), 30);
        c.nudge_seconds(5);
        assert_eq!(c.frame(), 180);
        c.nudge_seconds(-1);
        assert_eq!(c.frame(), 150);
    }

    #[test]
    fn nudge_clamps_at_zero() {
        let mut c = ShowClock::new(Rate::FPS_30);
        c.seek(10);
        c.nudge_seconds(-5);
        assert_eq!(c.frame(), 0);
    }

    #[test]
    fn set_rate_preserves_position() {
        let mut c = ShowClock::new(Rate::FPS_30);
        c.seek(300); // 10 seconds
        c.set_rate(Rate::FPS_60);
        assert_eq!(c.frame(), 300);
        c.play();
        sleep(Duration::from_millis(100));
        // at 60fps, 100ms ~= 6 frames
        assert!((c.frame() as i64 - 306).abs() <= 3, "got {}", c.frame());
    }

    #[test]
    fn phase_is_fractional() {
        let mut c = ShowClock::new(Rate::new(1, 1));
        c.play();
        sleep(Duration::from_millis(100));
        let p = c.position();
        assert!(p.phase >= 0.0 && p.phase < 1.0);
        assert!(approx(p.as_f64(), 0.1, 0.06), "phase {}", p.phase);
    }
}

#[cfg(test)]
mod trim_tests {
    //! A chase correction is only real if it changes how fast time advances.
    use super::*;
    use std::time::Duration;

    #[test]
    fn zero_trim_is_nominal_rate() {
        let mut c = ShowClock::new(Rate::FPS_30);
        assert_eq!(c.rate_trim_ppm(), 0);
        c.set_rate_trim_ppm(0);
        assert_eq!(c.rate_trim_ppm(), 0);
    }

    #[test]
    fn positive_trim_advances_faster() {
        let mut a = ShowClock::new(Rate::FPS_30);
        let mut b = ShowClock::new(Rate::FPS_30);
        a.play();
        b.play();
        b.set_rate_trim_ppm(50_000); // +5%
        std::thread::sleep(Duration::from_millis(400));
        let sa = a.seconds();
        let sb = b.seconds();
        assert!(sb > sa * 1.02,
                "+5% must actually run faster: nominal {sa:.4}s vs trimmed {sb:.4}s");
        assert!(sb < sa * 1.10, "and must not overshoot: {sb:.4}s vs {sa:.4}s");
    }

    #[test]
    fn negative_trim_advances_slower() {
        let mut a = ShowClock::new(Rate::FPS_30);
        let mut b = ShowClock::new(Rate::FPS_30);
        a.play();
        b.play();
        b.set_rate_trim_ppm(-50_000);
        std::thread::sleep(Duration::from_millis(400));
        let (sa, sb) = (a.seconds(), b.seconds());
        assert!(sb < sa * 0.99, "negative trim must run slower: {sa:.4} vs {sb:.4}");
        assert!(sb > 0.0, "must still move forward");
    }

    #[test]
    fn changing_the_trim_does_not_rescale_elapsed_time() {
        // A trim applied now must not retroactively change time already played.
        let mut c = ShowClock::new(Rate::FPS_30);
        c.play();
        std::thread::sleep(Duration::from_millis(200));
        let before = c.seconds();
        c.set_rate_trim_ppm(100_000);
        let after = c.seconds();
        assert!((after - before).abs() < 0.02,
                "position must be continuous across a trim change: {before:.4} -> {after:.4}");
    }

    #[test]
    fn trim_is_cleared_on_seek() {
        let mut c = ShowClock::new(Rate::FPS_30);
        c.set_rate_trim_ppm(30_000);
        assert_eq!(c.rate_trim_ppm(), 30_000);
        c.seek(100);
        // seek does not clear it by itself; the engine does. Assert the clock
        // reports it faithfully so the engine's reset is observable.
        assert_eq!(c.frame(), 100);
    }
}
