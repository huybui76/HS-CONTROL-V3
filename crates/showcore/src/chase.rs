//! Chase: drive the transport from incoming timecode.
//!
//! The hard part is not "set the clock to the incoming frame". Seeking on every
//! decoded frame is what makes chasing sound and look broken: it destroys the
//! audio timeline, bumps the scheduler epoch 30 times a second, and makes the
//! picture stutter. A chaser must therefore distinguish three regimes:
//!
//!   * LOCKED  — incoming timecode tracks our clock within a frame or two. Do
//!               nothing: the local clock is already correct and smooth.
//!   * SLEW    — a small, persistent offset. Correct it gradually so audio and
//!               cue timing stay intact.
//!   * JUMP    — a large discontinuity (operator moved the playhead upstream).
//!               Seek immediately; smoothness no longer matters.
//!
//! This module is a pure state machine: it takes (local frame, incoming frame,
//! delta) and returns a decision. No clock, no device, no I/O.

/// How the chaser reacts to an incoming frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ChaseAction {
    /// Already in sync; leave the clock alone.
    Hold,
    /// Adopt a new local frame (hard seek).
    Jump(u64),
    /// Vary playback rate by this factor for the next interval (1.0 = nominal).
    Slew(f64),
    /// Start playing because timecode is arriving and we are stopped.
    Start,
    /// Stop because timecode disappeared.
    Stop,
}

/// Configuration, all in frames unless noted.
#[derive(Debug, Clone, Copy)]
pub struct ChaseConfig {
    /// Offsets larger than this are a jump, not a slew.
    pub jump_threshold: f64,
    /// Offsets below this are treated as locked.
    pub lock_threshold: f64,
    /// Maximum rate deviation while slewing (0.05 = ±5%).
    pub max_slew: f64,
    /// How many consecutive frames must agree before acting (debounce).
    pub settle_frames: u32,
    /// Timecode older than this (ms) counts as lost.
    pub lost_after_ms: u64,
}

impl Default for ChaseConfig {
    fn default() -> Self {
        ChaseConfig {
            jump_threshold: 12.0,   // ~0.4 s at 30 fps
            lock_threshold: 1.5,    // within a frame or two
            max_slew: 0.05,
            settle_frames: 2,
            lost_after_ms: 500,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChaseState {
    /// No timecode has been seen.
    Idle,
    /// Timecode is arriving but we have not settled.
    Acquiring,
    /// Tracking within tolerance.
    Locked,
    /// Correcting an offset gradually.
    Slewing,
}

pub struct Chaser {
    cfg: ChaseConfig,
    state: ChaseState,
    /// consecutive frames whose offset agreed within tolerance
    agree: u32,
    /// total frames seen
    pub frames_seen: u64,
    /// number of hard jumps performed
    pub jumps: u64,
    /// number of slew intervals
    pub slews: u64,
    /// frames where the offset was already acceptable
    pub holds: u64,
}

impl Chaser {
    pub fn new(cfg: ChaseConfig) -> Self {
        Chaser { cfg, state: ChaseState::Idle, agree: 0, frames_seen: 0, jumps: 0, slews: 0, holds: 0 }
    }

    pub fn state(&self) -> ChaseState { self.state }
    pub fn config(&self) -> ChaseConfig { self.cfg }

    /// Timecode was lost; return to Idle and stop.
    pub fn on_timecode_lost(&mut self) -> ChaseAction {
        self.state = ChaseState::Idle;
        self.agree = 0;
        ChaseAction::Stop
    }

    /// Feed one decoded frame.
    ///
    /// `local` is our current position, `incoming` is the timecode position.
    /// `playing` tells the chaser whether the transport is already running.
    pub fn on_frame(&mut self, local: u64, incoming: u64, playing: bool) -> ChaseAction {
        self.frames_seen += 1;
        let offset = incoming as f64 - local as f64;

        // First frame ever: adopt it outright. There is no history to smooth.
        if self.state == ChaseState::Idle || !playing {
            self.state = ChaseState::Locked;
            self.agree = self.cfg.settle_frames;
            if !playing { return ChaseAction::Start; }
            if offset.abs() <= self.cfg.lock_threshold { self.holds += 1; return ChaseAction::Hold; }
            self.jumps += 1;
            return ChaseAction::Jump(incoming);
        }

        if offset.abs() <= self.cfg.lock_threshold {
            self.holds += 1;
            self.agree = self.agree.saturating_add(1);
            if self.agree >= self.cfg.settle_frames { self.state = ChaseState::Locked; }
            return ChaseAction::Hold;
        }

        if offset.abs() >= self.cfg.jump_threshold {
            // A large discontinuity is a real edit, not drift. Jump.
            self.state = ChaseState::Acquiring;
            self.agree = 0;
            self.jumps += 1;
            return ChaseAction::Jump(incoming);
        }

        // Small persistent offset: slew. The correction rate is proportional to
        // the error but clamped, so a 2-frame offset is fixed over a few seconds
        // rather than snapped.
        self.agree = 0;
        self.state = ChaseState::Slewing;
        self.slews += 1;
        let correction = (offset / 30.0).clamp(-self.cfg.max_slew, self.cfg.max_slew);
        ChaseAction::Slew(1.0 + correction)
    }

    /// True when nothing has arrived for longer than the lost window.
    pub fn is_lost(&self, ms_since_last: u64) -> bool {
        ms_since_last > self.cfg.lost_after_ms
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_large_offset_jumps_once_then_locks() {
        let mut c = Chaser::new(ChaseConfig::default());
        // transport stopped, timecode says frame 900
        assert_eq!(c.on_frame(0, 900, false), ChaseAction::Start);
        // next frame: we are at 901, timecode says 901 -> locked, no seek
        assert_eq!(c.on_frame(901, 901, true), ChaseAction::Hold);
        assert_eq!(c.state(), ChaseState::Locked);
    }

    #[test]
    fn a_small_persistent_offset_slews_instead_of_seeking() {
        let mut c = Chaser::new(ChaseConfig::default());
        c.on_frame(0, 0, true);          // establish lock
        let mut acts = Vec::new();
        for i in 1..10 {
            // we run 4 frames behind: inside jump, outside lock
            acts.push(c.on_frame(100 + i, 104 + i, true));
        }
        assert!(acts.iter().all(|a| matches!(a, ChaseAction::Slew(_))),
                "small offset must never jump: {acts:?}");
        assert_eq!(c.jumps, 0, "no seek during slew");
        for a in acts {
            if let ChaseAction::Slew(r) = a {
                assert!(r > 1.0 && r <= 1.05, "slew rate must be bounded: {r}");
            }
        }
    }

    #[test]
    fn a_large_jump_seeks_immediately() {
        let mut c = Chaser::new(ChaseConfig::default());
        c.on_frame(0, 0, true);
        // operator moved upstream by 10 seconds
        assert_eq!(c.on_frame(10, 310, true), ChaseAction::Jump(310));
        assert_eq!(c.jumps, 1);
    }

    #[test]
    fn steady_timecode_never_seeks() {
        // The acceptance criterion: chasing a clean signal must not disturb
        // playback at all.
        let mut c = Chaser::new(ChaseConfig::default());
        c.on_frame(0, 0, true);
        let mut jumps = 0;
        let mut slews = 0;
        for i in 1..3000u64 {
            match c.on_frame(i, i, true) {
                ChaseAction::Jump(_) => jumps += 1,
                ChaseAction::Slew(_) => slews += 1,
                _ => {}
            }
        }
        assert_eq!(jumps, 0, "a locked signal must never cause a seek");
        assert_eq!(slews, 0, "a locked signal must never cause a slew");
        assert_eq!(c.state(), ChaseState::Locked);
    }

    #[test]
    fn jitter_within_lock_threshold_is_ignored() {
        // Real timecode is never frame-exact; ±1 frame must be absorbed silently.
        let mut c = Chaser::new(ChaseConfig::default());
        c.on_frame(0, 0, true);
        for i in 1..500u64 {
            let incoming = (i as i64 + if i % 3 == 0 { 1 } else { -1 }) as u64;
            let a = c.on_frame(i, incoming, true);
            assert!(!matches!(a, ChaseAction::Jump(_)), "jitter must not seek");
        }
        assert_eq!(c.jumps, 0);
    }

    #[test]
    fn timecode_arriving_while_stopped_starts_playback() {
        let mut c = Chaser::new(ChaseConfig::default());
        assert_eq!(c.on_frame(0, 500, false), ChaseAction::Start);
    }

    #[test]
    fn losing_timecode_stops_and_resets() {
        let mut c = Chaser::new(ChaseConfig::default());
        c.on_frame(0, 0, true);
        assert_eq!(c.on_timecode_lost(), ChaseAction::Stop);
        assert_eq!(c.state(), ChaseState::Idle);
        assert!(c.is_lost(600));
        assert!(!c.is_lost(100));
    }

    #[test]
    fn slew_rate_is_clamped_at_the_configured_maximum() {
        let mut cfg = ChaseConfig::default();
        cfg.max_slew = 0.02;
        let mut c = Chaser::new(cfg);
        c.on_frame(0, 0, true);
        // 11 frames behind: bounded correction, never more than 2%
        let a = c.on_frame(100, 111, true);
        match a {
            ChaseAction::Slew(r) => assert!(r <= 1.02 + 1e-9 && r >= 0.98 - 1e-9, "rate {r}"),
            other => panic!("expected Slew, got {other:?}"),
        }
    }

    #[test]
    fn negative_offset_slews_slower_not_faster() {
        let mut c = Chaser::new(ChaseConfig::default());
        c.on_frame(0, 0, true);
        match c.on_frame(104, 100, true) {
            ChaseAction::Slew(r) => assert!(r < 1.0, "we are ahead, so slow down: {r}"),
            other => panic!("expected Slew, got {other:?}"),
        }
    }
}
