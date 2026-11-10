//! Time base: rational frame rates, frame positions, SMPTE timecode (incl. drop-frame).
//!
//! Design rules established in Phase 2:
//!  - never store frames-per-second as a float for 29.97/23.976; use a ratio
//!  - all timeline storage is integer frames
//!  - drop-frame is a *labelling* scheme, never a change to the frame counter

use serde::{Deserialize, Serialize};
use std::fmt;
use thiserror::Error;

/// Exact rational frame rate, e.g. 30000/1001 for 29.97.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rate {
    pub num: u32,
    pub den: u32,
}

impl Rate {
    pub const fn new(num: u32, den: u32) -> Self {
        Rate { num, den }
    }
    pub const FPS_23_976: Rate = Rate::new(24000, 1001);
    pub const FPS_24: Rate = Rate::new(24, 1);
    pub const FPS_25: Rate = Rate::new(25, 1);
    pub const FPS_29_97: Rate = Rate::new(30000, 1001);
    pub const FPS_30: Rate = Rate::new(30, 1);
    pub const FPS_50: Rate = Rate::new(50, 1);
    pub const FPS_59_94: Rate = Rate::new(60000, 1001);
    pub const FPS_60: Rate = Rate::new(60, 1);

    pub fn as_f64(&self) -> f64 {
        self.num as f64 / self.den as f64
    }

    /// Nominal integer rate used for timecode labels (29.97 -> 30).
    pub fn nominal(&self) -> u32 {
        ((self.num as f64 / self.den as f64).round()) as u32
    }

    /// True for the 1001-based rates that may use drop-frame labels.
    pub fn is_1001(&self) -> bool {
        self.den == 1001
    }

    /// Whether drop-frame labelling is *allowed* at this rate (29.97 and 59.94 only).
    pub fn supports_drop_frame(&self) -> bool {
        matches!(self.nominal(), 30 | 60) && self.is_1001()
    }

    pub fn seconds_per_frame(&self) -> f64 {
        self.den as f64 / self.num as f64
    }

    /// Normalise so that equal rates compare equal (30000/1001 == 60000/2002).
    pub fn reduced(&self) -> Rate {
        let g = gcd(self.num as u64, self.den as u64).max(1) as u32;
        Rate::new(self.num / g, self.den / g)
    }

    pub fn validate(&self) -> Result<(), TimeError> {
        if self.num == 0 || self.den == 0 {
            return Err(TimeError::InvalidRate {
                num: self.num,
                den: self.den,
            });
        }
        if self.as_f64() < 1.0 || self.as_f64() > 240.0 {
            return Err(TimeError::UnsupportedRate { num: self.num, den: self.den });
        }
        Ok(())
    }
}

impl fmt::Display for Rate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.den == 1 {
            write!(f, "{}", self.num)
        } else {
            write!(f, "{:.3}", self.as_f64())
        }
    }
}

fn gcd(a: u64, b: u64) -> u64 {
    if b == 0 { a } else { gcd(b, a % b) }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TimeError {
    #[error("invalid frame rate {num}/{den}")]
    InvalidRate { num: u32, den: u32 },
    #[error("unsupported frame rate {num}/{den}")]
    UnsupportedRate { num: u32, den: u32 },
    #[error("malformed timecode {0:?} (expected HH:MM:SS:FF)")]
    Malformed(String),
    #[error("timecode field out of range in {0:?}")]
    OutOfRange(String),
    #[error("frame {0} is not representable at this rate")]
    FrameNotRepresentable(u64),
}

/// A timecode label. `frames` is the *nominal* field value (00..=nominal-1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Timecode {
    pub hours: u32,
    pub minutes: u32,
    pub seconds: u32,
    pub frames: u32,
    pub drop_frame: bool,
}

impl fmt::Display for Timecode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Drop-frame is conventionally written with ';' before frames.
        let sep = if self.drop_frame { ';' } else { ':' };
        write!(
            f,
            "{:02}:{:02}:{:02}{}{:02}",
            self.hours, self.minutes, self.seconds, sep, self.frames
        )
    }
}

/// Convert an absolute frame count to a timecode label.
///
/// Non-drop: simple division by the nominal rate.
/// Drop-frame: the standard SMPTE algorithm that skips frame numbers 00 and 01
/// at the start of every minute except every tenth minute. Crucially the *frame
/// counter itself is unchanged* — only the printed label skips.
pub fn frames_to_timecode(frame: u64, rate: Rate, drop_frame: bool) -> Result<Timecode, TimeError> {
    rate.validate()?;
    if drop_frame && !rate.supports_drop_frame() {
        return Err(TimeError::UnsupportedRate { num: rate.num, den: rate.den });
    }
    let nominal = rate.nominal() as u64;
    if nominal == 0 {
        return Err(TimeError::InvalidRate { num: rate.num, den: rate.den });
    }

    if !drop_frame {
        let total_seconds = frame / nominal;
        return Ok(Timecode {
            hours: (total_seconds / 3600) as u32 % 100,
            minutes: ((total_seconds / 60) % 60) as u32,
            seconds: (total_seconds % 60) as u32,
            frames: (frame % nominal) as u32,
            drop_frame: false,
        });
    }

    // Drop-frame: 2 frame numbers dropped per minute, except every 10th minute.
    let drop_frames_per_min = if nominal == 60 { 4 } else { 2 };
    let frames_per_10min = nominal * 600 - drop_frames_per_min * 9;
    let frames_per_min = nominal * 60 - drop_frames_per_min;

    let d = frame / frames_per_10min;
    let m = frame % frames_per_10min;
    let extra = (m.saturating_sub(drop_frames_per_min)) / frames_per_min;
    let label = frame + drop_frames_per_min * 9 * d + drop_frames_per_min * extra;

    Ok(Timecode {
        hours: ((label / (nominal * 3600)) % 24) as u32,
        minutes: ((label / (nominal * 60)) % 60) as u32,
        seconds: ((label / nominal) % 60) as u32,
        frames: (label % nominal) as u32,
        drop_frame: true,
    })
}

/// Inverse of [`frames_to_timecode`].
pub fn timecode_to_frames(tc: Timecode, rate: Rate) -> Result<u64, TimeError> {
    rate.validate()?;
    let nominal = rate.nominal() as u64;
    if tc.drop_frame && !rate.supports_drop_frame() {
        return Err(TimeError::UnsupportedRate { num: rate.num, den: rate.den });
    }
    if tc.minutes > 59 || tc.seconds > 59 || tc.frames >= nominal as u32 {
        return Err(TimeError::OutOfRange(tc.to_string()));
    }
    let total_minutes = tc.hours as u64 * 60 + tc.minutes as u64;
    let nominal_frames = (total_minutes * 60 + tc.seconds as u64) * nominal + tc.frames as u64;

    if !tc.drop_frame {
        return Ok(nominal_frames);
    }
    let drop_frames_per_min: u64 = if nominal == 60 { 4 } else { 2 };
    // Frames 00 and 01 of every minute (except each 10th) do not exist.
    if tc.seconds == 0 && (tc.frames as u64) < drop_frames_per_min && (tc.minutes % 10) != 0 {
        return Err(TimeError::FrameNotRepresentable(nominal_frames));
    }
    let total_dropped = drop_frames_per_min * (total_minutes - total_minutes / 10);
    Ok(nominal_frames - total_dropped)
}

/// Parse "HH:MM:SS:FF" or "HH:MM:SS;FF" (the ';' implies drop-frame).
pub fn parse_timecode(s: &str, rate: Rate) -> Result<Timecode, TimeError> {
    let s = s.trim();
    let drop_frame = s.contains(';');
    let parts: Vec<&str> = s
        .split(|c| c == ':' || c == ';')
        .collect();
    if parts.len() != 4 {
        return Err(TimeError::Malformed(s.to_string()));
    }
    let mut v = [0u32; 4];
    for (i, p) in parts.iter().enumerate() {
        if p.len() != 2 || !p.chars().all(|c| c.is_ascii_digit()) {
            return Err(TimeError::Malformed(s.to_string()));
        }
        v[i] = p.parse().map_err(|_| TimeError::Malformed(s.to_string()))?;
    }
    let tc = Timecode { hours: v[0], minutes: v[1], seconds: v[2], frames: v[3], drop_frame };
    timecode_to_frames(tc, rate)?; // validate representability
    Ok(tc)
}

/// A position on the show timeline, in frames plus a sub-frame phase for smooth UI.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FramePos {
    pub frame: u64,
    pub phase: f64,
}

impl FramePos {
    pub fn new(frame: u64, phase: f64) -> Self {
        FramePos { frame, phase: phase.clamp(0.0, 0.999_999) }
    }
    pub fn from_frames(frame: u64) -> Self {
        FramePos { frame, phase: 0.0 }
    }
    /// Continuous (fractional) frame value, for scrubbing and audio scheduling.
    pub fn as_f64(&self) -> f64 {
        self.frame as f64 + self.phase
    }
    pub fn to_seconds(&self, rate: Rate) -> f64 {
        self.as_f64() * rate.seconds_per_frame()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_reduce_and_compare() {
        assert_eq!(Rate::new(60000, 2002).reduced(), Rate::new(30000, 1001));
    }

    #[test]
    fn nominal_rate() {
        assert_eq!(Rate::FPS_29_97.nominal(), 30);
        assert_eq!(Rate::FPS_23_976.nominal(), 24);
        assert_eq!(Rate::FPS_59_94.nominal(), 60);
    }

    #[test]
    fn only_2997_and_5994_support_drop_frame() {
        assert!(Rate::FPS_29_97.supports_drop_frame());
        assert!(Rate::FPS_59_94.supports_drop_frame());
        assert!(!Rate::FPS_30.supports_drop_frame());
        assert!(!Rate::FPS_25.supports_drop_frame());
        assert!(!Rate::FPS_23_976.supports_drop_frame());
    }

    #[test]
    fn non_drop_basic() {
        let tc = frames_to_timecode(0, Rate::FPS_30, false).unwrap();
        assert_eq!(tc.to_string(), "00:00:00:00");
        // 1h 1m 12s 7f = (3600 + 60 + 12) * 30 + 7
        let f = (3600 + 60 + 12) * 30 + 7;
        let tc = frames_to_timecode(f, Rate::FPS_30, false).unwrap();
        assert_eq!(tc.to_string(), "01:01:12:07");
        // exactly 1:30:00:00
        let f = (3600 + 1800) * 30;
        assert_eq!(frames_to_timecode(f, Rate::FPS_30, false).unwrap().to_string(), "01:30:00:00");
    }

    #[test]
    fn non_drop_roundtrip() {
        let r = Rate::FPS_25;
        for f in 0..(25 * 600) {
            let tc = frames_to_timecode(f, r, false).unwrap();
            assert_eq!(timecode_to_frames(tc, r).unwrap(), f, "frame {f}");
        }
    }

    #[test]
    fn drop_frame_known_values() {
        // Canonical SMPTE 29.97 DF checkpoints.
        let r = Rate::FPS_29_97;
        assert_eq!(frames_to_timecode(0, r, true).unwrap().to_string(), "00:00:00;00");
        // 1798 frames == 00:01:00;00 in drop-frame (the first minute keeps 60 s worth)
        assert_eq!(frames_to_timecode(1798, r, true).unwrap().to_string(), "00:00:59;28");
        assert_eq!(frames_to_timecode(1799, r, true).unwrap().to_string(), "00:00:59;29");
        assert_eq!(frames_to_timecode(1800, r, true).unwrap().to_string(), "00:01:00;02");
        // One hour of DF 29.97 = 107892 frames and must read exactly 01:00:00;00
        assert_eq!(frames_to_timecode(107892, r, true).unwrap().to_string(), "01:00:00;00");
        // Ten minutes = 17982 frames, still exact
        assert_eq!(frames_to_timecode(17982, r, true).unwrap().to_string(), "00:10:00;00");
    }

    #[test]
    fn drop_frame_skips_labels_but_not_frames() {
        let r = Rate::FPS_29_97;
        // frame 1800 labels as 00:01:00;02 -- 00 and 01 are skipped
        let tc = frames_to_timecode(1800, r, true).unwrap();
        assert_eq!((tc.minutes, tc.seconds, tc.frames), (1, 0, 2));
        // The inverse must reject the non-existent labels
        let bad = Timecode { hours: 0, minutes: 1, seconds: 0, frames: 0, drop_frame: true };
        assert!(timecode_to_frames(bad, r).is_err());
        let bad1 = Timecode { hours: 0, minutes: 1, seconds: 0, frames: 1, drop_frame: true };
        assert!(timecode_to_frames(bad1, r).is_err());
        // ... but minute 10 exists in full
        let good10 = Timecode { hours: 0, minutes: 10, seconds: 0, frames: 0, drop_frame: true };
        assert!(timecode_to_frames(good10, r).is_ok());
    }

    #[test]
    fn drop_frame_roundtrip_one_hour() {
        let r = Rate::FPS_29_97;
        for f in 0..107_892u64 {
            let tc = frames_to_timecode(f, r, true).unwrap();
            let back = timecode_to_frames(tc, r).unwrap();
            assert_eq!(back, f, "frame {f} -> {tc} -> {back}");
        }
    }

    #[test]
    fn drop_frame_rejected_on_non_df_rates() {
        assert!(frames_to_timecode(10, Rate::FPS_30, true).is_err());
        assert!(frames_to_timecode(10, Rate::FPS_25, true).is_err());
    }

    #[test]
    fn parse_variants() {
        let r = Rate::FPS_29_97;
        let tc = parse_timecode("01:00:00;00", r).unwrap();
        assert!(tc.drop_frame);
        assert_eq!(timecode_to_frames(tc, r).unwrap(), 107892);
        assert!(parse_timecode("01:00:00:00", r).is_ok());
        assert!(parse_timecode("1:00:00:00", r).is_err());
        assert!(parse_timecode("99:99:99:99", r).is_err());
        assert!(parse_timecode("nope", r).is_err());
    }

    #[test]
    fn invalid_rates_rejected() {
        assert!(Rate::new(0, 1).validate().is_err());
        assert!(Rate::new(1, 0).validate().is_err());
        assert!(Rate::new(1000, 1).validate().is_err());
        assert!(Rate::new(1, 2).validate().is_err());
    }

    #[test]
    fn frame_pos_seconds() {
        let p = FramePos::new(30, 0.5);
        assert!((p.to_seconds(Rate::FPS_30) - 1.01666).abs() < 1e-4);
    }
}
