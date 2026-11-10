//! Shared master-clock primitives for the prototypes.
//! Rational frame clock: time is (frame: u64, frac_num: u64) over a rational fps.

#[derive(Clone, Copy, Debug)]
pub struct RationalRate { pub num: u64, pub den: u64 }

impl RationalRate {
    pub fn new(num: u64, den: u64) -> Self { Self { num, den } }
    /// seconds per frame = den/num
    pub fn secs_per_frame(&self) -> f64 { self.den as f64 / self.num as f64 }
    pub fn fps(&self) -> f64 { self.num as f64 / self.den as f64 }
}

/// Monotonic nanosecond clock. Never derived from a UI callback.
pub struct MonoClock { start: std::time::Instant }
impl MonoClock {
    pub fn new() -> Self { Self { start: std::time::Instant::now() } }
    pub fn ns(&self) -> u64 { self.start.elapsed().as_nanos() as u64 }
}

/// Show clock: converts monotonic ns -> rational frame position.
/// Pause is represented by a frozen anchor, so wall time during pause is never counted.
pub struct ShowClock {
    rate: RationalRate,
    pub playing: bool,
    anchor_ns: u64,
    anchor_frame_num: u128, // frame position in units of 1/den frame
    mono: MonoClock,
}

impl ShowClock {
    pub fn new(rate: RationalRate) -> Self {
        Self { rate, playing: false, anchor_ns: 0, anchor_frame_num: 0, mono: MonoClock::new() }
    }
    pub fn play(&mut self) {
        if !self.playing { self.anchor_ns = self.mono.ns(); self.playing = true; }
    }
    pub fn pause(&mut self) {
        if self.playing { self.anchor_frame_num = self.pos_num(); self.playing = false; }
    }
    fn pos_num(&self) -> u128 {
        let elapsed = if self.playing { self.mono.ns() - self.anchor_ns } else { 0 } as u128;
        // frames = elapsed_ns * num / (den * 1e9)
        self.anchor_frame_num + (elapsed * self.rate.num as u128 * self.rate.den as u128) / (self.rate.den as u128 * 1_000_000_000u128)
    }
    pub fn frame(&self) -> u64 { (self.pos_num() / self.rate.den as u128) as u64 }
    /// sub-frame phase in [0,1)
    pub fn phase(&self) -> f64 { ((self.pos_num() % self.rate.den as u128) as f64) / self.rate.den as f64 }
}

pub fn clk_frame_to_ns(frame: u64, phase: f64, spf_ns: f64) -> u64 {
    (frame as f64 * spf_ns + phase * spf_ns) as u64
}
