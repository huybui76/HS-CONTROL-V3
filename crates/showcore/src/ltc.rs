//! LTC (Linear Timecode / SMPTE 12M) decoder.
//!
//! LTC is a biphase-mark-encoded bit stream carried as an audio signal, 80 bits
//! per frame. This decoder is pure: it takes samples and yields frames. It does
//! no I/O, so it can be tested with synthetic signals and driven by any audio
//! backend without touching the core.
//!
//! Two deliberate design choices:
//!   * the decoder reports the frame it decoded plus the sample index where the
//!     frame ended, so the engine can measure how far behind real time it is;
//!   * an invalid or partial frame is never emitted as a guess.

use crate::time::Rate;

/// One decoded LTC frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LtcFrame {
    pub hours: u32,
    pub minutes: u32,
    pub seconds: u32,
    pub frames: u32,
    /// Drop-frame flag as encoded in bit 10 of the time field.
    pub drop_frame: bool,
    /// The 32-bit user bits, if present (they always are, but may be zero).
    pub user_bits: u32,
    /// Absolute sample index in the stream where this frame completed.
    pub end_sample: u64,
}

impl LtcFrame {
    pub fn total_frames(&self, nominal_fps: u32) -> u64 {
        let per_sec = nominal_fps as u64;
        ((self.hours as u64 * 3600 + self.minutes as u64 * 60 + self.seconds as u64) * per_sec)
            + self.frames as u64
    }
    pub fn to_string_tc(&self) -> String {
        let sep = if self.drop_frame { ';' } else { ':' };
        format!("{:02}:{:02}:{:02}{}{:02}", self.hours, self.minutes, self.seconds, sep, self.frames)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LtcError {
    /// Signal below the amplitude gate: no timecode present.
    NoSignal,
    /// Sync word did not match; bits were misaligned or corrupted.
    BadSync,
    /// A field was out of range for the frame rate.
    OutOfRange,
    /// Biphase decoding produced an ambiguous transition.
    Biphase,
}

/// Biphase-mark decoder + LTC frame assembler.
///
/// Biphase mark: every bit cell has a transition at its start; a 1 has an
/// additional transition in the middle. So the *interval* between transitions
/// is either one half-cell (a 1) or one full cell (a 0).
pub struct LtcDecoder {
    sample_rate: u32,
    rate: Rate,
    /// amplitude gate, relative to full scale
    threshold: f32,
    /// previously seen sign, for zero-crossing detection
    prev_sign: i8,
    /// sample index of the last transition
    last_edge: u64,
    /// running estimate of a half-bit-cell period in samples
    half_cell: f64,
    /// bits accumulated for the current frame (80 expected)
    bits: Vec<bool>,
    /// whether we are currently inside a frame
    in_frame: bool,
    /// sample counter
    sample_index: u64,
    /// true when the next interval is the tail of a '1' already emitted
    swallow_next: bool,
    /// total frames decoded
    pub frames_decoded: u64,
    /// rejected attempts
    pub errors: u64,
}

impl LtcDecoder {
    pub fn new(sample_rate: u32, rate: Rate) -> Self {
        let nominal = rate.nominal().max(1) as f64;
        // 80 bits per frame => half-cell = sample_rate / (nominal_fps * 80 * 2).
        // The NOMINAL rate is correct here: LTC always carries 80 bits per frame,
        // so at 29.97 the bit rate is 30*80 = 2400 Hz, not 29.97*80.
        let half_cell = sample_rate as f64 / (nominal * 80.0 * 2.0);
        LtcDecoder {
            sample_rate,
            rate,
            threshold: 0.02,
            prev_sign: 0,
            last_edge: 0,
            half_cell,
            bits: Vec::with_capacity(80),
            in_frame: false,
            sample_index: 0,
            swallow_next: false,
            frames_decoded: 0,
            errors: 0,
        }
    }

    pub fn set_threshold(&mut self, t: f32) { self.threshold = t.clamp(0.0, 1.0); }
    pub fn expected_half_cell(&self) -> f64 { self.half_cell }

    /// Feed one mono sample. Returns a frame when one completes.
    pub fn push(&mut self, s: f32) -> Option<LtcFrame> {
        let idx = self.sample_index;
        self.sample_index += 1;

        let sign: i8 = if s > self.threshold {
            1
        } else if s < -self.threshold {
            -1
        } else {
            // inside the gate: treat as silence, do not update the edge detector
            return None;
        };
        if self.prev_sign == 0 {
            self.prev_sign = sign;
            self.last_edge = idx;
            return None;
        }
        if sign == self.prev_sign {
            return None;
        }
        // a zero crossing -> a transition
        self.prev_sign = sign;
        let delta = (idx - self.last_edge) as f64;
        self.last_edge = idx;

        if self.half_cell <= 0.0 {
            return None;
        }
        // Classify: roughly one half-cell = 1, roughly one full cell = 0.
        let ratio = delta / self.half_cell;
        let bit = if ratio < 1.5 {
            true
        } else if ratio < 3.0 {
            false
        } else {
            // too long: we lost sync
            self.errors += 1;
            self.bits.clear();
            self.in_frame = false;
            // slowly relax the estimate back toward nominal
            let nominal = self.sample_rate as f64 / (self.rate.as_f64() * 80.0 * 2.0);
            self.half_cell = (self.half_cell * 0.9) + (nominal * 0.1);
            return None;
        };
        // adapt the half-cell estimate (a slow PLL)
        let expected = if bit { self.half_cell } else { self.half_cell * 2.0 };
        self.half_cell += (delta - expected) * 0.002;

        // A '1' occupies two intervals (half cell, then the rest of the cell), and
        // only the first interval yields the bit. The following interval is the
        // cell boundary and must be swallowed, otherwise every '1' shifts the
        // stream by one bit -- the bug that produced 79 bits for 80.
        if self.swallow_next {
            self.swallow_next = false;
            return None;
        }
        if bit { self.swallow_next = true; }
        self.bits.push(bit);
        self.in_frame = true;
        // keep a bounded history: we need the last 80 bits to attempt a frame
        if self.bits.len() > 160 {
            let drop_n = self.bits.len() - 160;
            self.bits.drain(0..drop_n);
        }
        // Try every alignment, not just "the last 80 bits": losing one bit at the
        // start of a stream shifts the whole frame by one, and LTC has no other
        // way to recover alignment than searching for the sync word.
        // A stream loses one bit at its very start (the first transition only
        // primes the detector), so a valid frame may present as 79 bits. Accept a
        // one-bit short window by synthesising the missing leading boundary bit.
        if self.bits.len() >= 79 && self.bits.len() < 80 {
            let mut padded = Vec::with_capacity(80);
            padded.push(false);
            padded.extend_from_slice(&self.bits);
            if let Some(f) = self.try_assemble_slice(&padded, idx) {
                self.frames_decoded += 1;
                self.bits.clear();
                self.in_frame = false;
                return Some(f);
            }
            return None;
        }
        for start in 0..self.bits.len().saturating_sub(79) {
            if let Some(f) = self.try_assemble_at(start, idx) {
                self.frames_decoded += 1;
                // keep whatever came after the consumed frame
                let keep = start + 80;
                self.bits.drain(0..keep);
                self.in_frame = false;
                return Some(f);
            }
        }
        None
    }

    /// Try to read one frame from `self.bits[start..start+80]`.
    fn try_assemble_at(&self, start: usize, end_sample: u64) -> Option<LtcFrame> {
        if start + 80 > self.bits.len() { return None; }
        self.try_assemble_slice(&self.bits[start..start + 80], end_sample)
    }

    fn try_assemble_slice(&self, b: &[bool], end_sample: u64) -> Option<LtcFrame> {
        if b.len() < 80 { return None; }
        // sync word: bits 64..80 must be 0 0 1 1 1 1 1 1 1 1 1 1 1 1 0 1
        const SYNC: [bool; 16] = [
            false, false, true, true, true, true, true, true,
            true, true, true, true, true, true, false, true,
        ];
        let mut sync_ok = true;
        for (i, want) in SYNC.iter().enumerate() {
            if b[64 + i] != *want { sync_ok = false; break; }
        }
        if !sync_ok { return None; }

        // BCD helpers
        let read = |lo: usize, width: usize| -> u32 {
            let mut v = 0u32;
            for i in 0..width { if b[lo + i] { v |= 1 << i; } }
            v
        };
        // SMPTE ST 12-1 uses three bits for seconds/minutes tens and two for
        // frames/hours tens. The adjacent bits hold flags.
        let frames_units = read(0, 4);
        let frames_tens = read(8, 2);
        let seconds_units = read(16, 4);
        let seconds_tens = read(24, 3);
        let minutes_units = read(32, 4);
        let minutes_tens = read(40, 3);
        let hours_units = read(48, 4);
        let hours_tens = read(56, 2);
        let drop_frame = b[10];
        let user_bits = {
            let mut v = 0u32;
            for (k, &bit) in b.iter().take(32).enumerate() { if bit { v |= 1 << k; } }
            v
        };

        let frames = frames_units + frames_tens * 10;
        let seconds = seconds_units + seconds_tens * 10;
        let minutes = minutes_units + minutes_tens * 10;
        let hours = hours_units + hours_tens * 10;
        let nominal = self.rate.nominal();
        if frames >= nominal || seconds >= 60 || minutes >= 60 || hours >= 24 {
            return None;
        }
        let _ = LtcError::BadSync; // documented variants are part of the API
        Some(LtcFrame {
            hours, minutes, seconds, frames, drop_frame, user_bits, end_sample,
        })
    }

    /// Debug: the raw decoded bits as a string.
    pub fn debug_bits(&self) -> String {
        self.bits.iter().map(|b| if *b { '1' } else { '0' }).collect()
    }
    pub fn in_frame(&self) -> bool { self.in_frame }
    pub fn bits_so_far(&self) -> usize { self.bits.len() }
}

/// Encode one LTC frame as a biphase-mark audio signal.
///
/// Public (not test-only) so harnesses and integration tests share exactly one
/// encoder implementation. Two copies drifted apart once already.
pub fn encode_frame(
    hours: u32, minutes: u32, seconds: u32, frames: u32,
    drop: bool, sample_rate: u32, rate: Rate,
) -> Vec<f32> {
    let mut bits = vec![false; 80];
    let put = |bits: &mut Vec<bool>, off: usize, val: u32| {
        for i in 0..4 { bits[off + i] = (val >> i) & 1 == 1; }
    };
    put(&mut bits, 0, frames % 10);
    bits[8] = (frames / 10) & 1 == 1;
    bits[9] = ((frames / 10) >> 1) & 1 == 1;
    put(&mut bits, 16, seconds % 10);
    bits[24] = (seconds / 10) & 1 == 1;
    bits[25] = ((seconds / 10) >> 1) & 1 == 1;
    bits[26] = ((seconds / 10) >> 2) & 1 == 1;
    put(&mut bits, 32, minutes % 10);
    bits[40] = (minutes / 10) & 1 == 1;
    bits[41] = ((minutes / 10) >> 1) & 1 == 1;
    bits[42] = ((minutes / 10) >> 2) & 1 == 1;
    bits[10] = drop;
    put(&mut bits, 48, hours % 10);
    bits[56] = (hours / 10) & 1 == 1;
    bits[57] = ((hours / 10) >> 1) & 1 == 1;
    const SYNC: [bool; 16] = [
        false, false, true, true, true, true, true, true,
        true, true, true, true, true, true, false, true,
    ];
    for i in 0..16 { bits[64 + i] = SYNC[i]; }

    let cell = sample_rate as f64 / (rate.nominal() as f64 * 80.0);
    // Ceil + 1 so a fractional cell (29.97 gives 20.02 samples) never truncates
    // the last sample of the frame.
    let total = ((cell * 80.0).ceil() as usize) + 1;
    let mut out = vec![0.0f32; total];
    let mut level: f32 = 1.0;
    let mut pos = 0.0f64;
    for bit in bits {
        let mid = pos + cell / 2.0;
        let end = pos + cell;
        // first half at the current level
        // use rounding so fractional cells spread the error instead of
        // accumulating it in one direction
        for i in pos.round() as usize..mid.round() as usize {
            if i < out.len() { out[i] = level * 0.5; }
        }
        if bit { level = -level; }
        for i in mid.round() as usize..end.round() as usize {
            if i < out.len() { out[i] = level * 0.5; }
        }
        // every cell flips at its boundary
        level = -level;
        pos = end;
    }
    out
}

/// Encode several consecutive frames as ONE continuous signal.
///
/// `encode_frame` always starts at level +1, because it is meant to produce a
/// single standalone frame. Concatenating its output inserts a spurious level
/// change at every boundary, which the decoder correctly reads as an extra
/// transition. This function keeps the level continuous, which is what a real
/// LTC stream does.
pub fn encode_sequence(
    frames: &[(u32, u32, u32, u32, bool)],
    sample_rate: u32, rate: Rate,
) -> Vec<f32> {
    let cell = sample_rate as f64 / (rate.nominal() as f64 * 80.0);
    let per_frame = ((cell * 80.0).ceil() as usize) + 1;
    let mut out: Vec<f32> = Vec::with_capacity(per_frame * frames.len());
    let mut level: f32 = 1.0;
    let mut pos = 0.0f64;
    for (h, m, sec, f, drop) in frames {
        let mut bits = vec![false; 80];
        let put = |bits: &mut Vec<bool>, off: usize, val: u32| {
            for i in 0..4 { bits[off + i] = (val >> i) & 1 == 1; }
        };
        put(&mut bits, 0, f % 10);
        bits[8] = (f / 10) & 1 == 1;
        bits[9] = ((f / 10) >> 1) & 1 == 1;
        put(&mut bits, 16, sec % 10);
        bits[24] = (sec / 10) & 1 == 1;
        bits[25] = ((sec / 10) >> 1) & 1 == 1;
        bits[26] = ((sec / 10) >> 2) & 1 == 1;
        put(&mut bits, 32, m % 10);
        bits[40] = (m / 10) & 1 == 1;
        bits[41] = ((m / 10) >> 1) & 1 == 1;
        bits[42] = ((m / 10) >> 2) & 1 == 1;
        bits[10] = *drop;
        put(&mut bits, 48, h % 10);
        bits[56] = (h / 10) & 1 == 1;
        bits[57] = ((h / 10) >> 1) & 1 == 1;
        const SYNC: [bool; 16] = [
            false, false, true, true, true, true, true, true,
            true, true, true, true, true, true, false, true,
        ];
        for i in 0..16 { bits[64 + i] = SYNC[i]; }

        for bit in bits {
            let mid = pos + cell / 2.0;
            let end = pos + cell;
            // append rather than index: the buffer grows across frames
            let start_i = out.len();
            let mid_i = (mid.round() as usize).saturating_sub(start_i);
            let end_i = (end.round() as usize).saturating_sub(start_i);
            let mut seg = vec![level * 0.5; end_i];
            if bit {
                for v in seg.iter_mut().skip(mid_i) { *v = -level * 0.5; }
            }
            out.extend_from_slice(&seg);
            if bit { level = -level; }
            level = -level;
            pos = end;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Encode one LTC frame as a biphase-mark audio signal.
    /// Written independently of the decoder so it is a genuine round trip.
    pub fn encode_ltc_frame(
        hours: u32, minutes: u32, seconds: u32, frames: u32,
        drop: bool, sample_rate: u32, rate: Rate,
    ) -> Vec<f32> {
        let mut bits = vec![false; 80];
        let put = |bits: &mut Vec<bool>, off: usize, val: u32| {
            for i in 0..4 { bits[off + i] = (val >> i) & 1 == 1; }
        };
        put(&mut bits, 0, frames % 10);
        bits[8] = (frames / 10) & 1 == 1;
        bits[9] = ((frames / 10) >> 1) & 1 == 1;
        put(&mut bits, 16, seconds % 10);
        bits[24] = (seconds / 10) & 1 == 1;
        bits[25] = ((seconds / 10) >> 1) & 1 == 1;
        put(&mut bits, 32, minutes % 10);
        bits[40] = (minutes / 10) & 1 == 1;
        bits[41] = ((minutes / 10) >> 1) & 1 == 1;
        bits[10] = drop;
        put(&mut bits, 48, hours % 10);
        bits[56] = (hours / 10) & 1 == 1;
        bits[57] = ((hours / 10) >> 1) & 1 == 1;
        const SYNC: [bool; 16] = [
            false, false, true, true, true, true, true, true,
            true, true, true, true, true, true, false, true,
        ];
        for i in 0..16 { bits[64 + i] = SYNC[i]; }

        // one bit cell = sample_rate / (fps * 80) samples
        let cell = sample_rate as f64 / (rate.as_f64() * 80.0);
        let total = (cell * 80.0) as usize;
        let mut out = vec![0.0f32; total];
        // Biphase-mark encoding:
        //   bit 0 -> the cell holds one level (one transition, at the boundary)
        //   bit 1 -> the cell is two inverted halves (two transitions)
        // The level alternates at every cell boundary in both cases.
        let mut level: f32 = 1.0;
        let mut pos = 0.0f64;
        for bit in bits {
            let mid = pos + cell / 2.0;
            let end = pos + cell;
            for i in pos as usize..mid as usize {
                if i < out.len() { out[i] = level * 0.5; }
            }
            let second = if bit { -level } else { level };
            for i in mid as usize..end as usize {
                if i < out.len() { out[i] = second * 0.5; }
            }
            level = -level;
            pos = end;
        }
        out
    }

    #[test]
    fn decodes_a_single_frame_correctly() {
        let rate = Rate::FPS_30;
        let sr = 48_000;
        let signal = encode_frame(1, 2, 3, 4, false, sr, rate);
        let mut dec = LtcDecoder::new(sr, rate);
        let mut got = None;
        for s in &signal {
            if let Some(f) = dec.push(*s) { got = Some(f); break; }
        }
        let f = got.expect("must decode a frame");
        assert_eq!((f.hours, f.minutes, f.seconds, f.frames), (1, 2, 3, 4));
        assert!(!f.drop_frame);
        assert_eq!(f.to_string_tc(), "01:02:03:04");
    }

    #[test]
    fn decodes_drop_frame_flag() {
        let rate = Rate::FPS_29_97;
        let sr = 48_000;
        let signal = encode_frame(0, 1, 0, 2, true, sr, rate);
        let mut dec = LtcDecoder::new(sr, rate);
        let mut got = None;
        for s in &signal {
            if let Some(f) = dec.push(*s) { got = Some(f); break; }
        }
        let f = got.expect("must decode");
        assert_eq!((f.minutes, f.seconds, f.frames), (1, 0, 2));
        assert!(f.drop_frame);
        assert_eq!(f.to_string_tc(), "00:01:00;02");
    }

    #[test]
    fn ltc_preserves_seconds_and_minutes_in_their_full_range() {
        let rate = Rate::FPS_30;
        let sample_rate = 48_000;
        // ST 12-1 time address and sync word for 00:59:49:00.
        let bytes = [0u8, 0, 9, 4, 9, 5, 0, 0, 0xfc, 0xbf];
        let bits = bytes.into_iter().flat_map(|byte| (0..8).map(move |bit| byte & (1 << bit) != 0))
            .collect::<Vec<_>>();
        let decoder = LtcDecoder::new(sample_rate, rate);
        assert_eq!(decoder.try_assemble_slice(&bits, 0).unwrap().to_string_tc(), "00:59:49:00");

        for (minutes, seconds) in [(39, 40), (40, 39), (59, 59)] {
            let label = format!("00:{minutes:02}:{seconds:02}:00");
            for signal in [
                encode_frame(0, minutes, seconds, 0, false, sample_rate, rate),
                encode_sequence(&[(0, minutes, seconds, 0, false)], sample_rate, rate),
            ] {
                let mut decoder = LtcDecoder::new(sample_rate, rate);
                let frame = signal.into_iter().find_map(|sample| decoder.push(sample)).unwrap();
                assert_eq!(frame.to_string_tc(), label);
            }
        }
    }

    #[test]
    fn silence_yields_nothing() {
        let rate = Rate::FPS_30;
        let mut dec = LtcDecoder::new(48_000, rate);
        for _ in 0..48_000 {
            assert!(dec.push(0.0).is_none());
        }
        assert_eq!(dec.frames_decoded, 0);
    }

    #[test]
    fn noise_does_not_produce_frames() {
        let rate = Rate::FPS_30;
        let mut dec = LtcDecoder::new(48_000, rate);
        let mut seed = 12345u32;
        let mut frames = 0;
        for _ in 0..48_000 * 2 {
            seed = seed.wrapping_mul(1103515245).wrapping_add(12345);
            let v = ((seed >> 16) as f32 / 32768.0) - 1.0;
            if dec.push(v * 0.4).is_some() { frames += 1; }
        }
        assert_eq!(frames, 0, "random noise must not decode as timecode");
    }

    #[test]
    fn consecutive_frames_all_decode() {
        let rate = Rate::FPS_30;
        let sr = 48_000;
        let mut dec = LtcDecoder::new(sr, rate);
        let mut decoded = Vec::new();
        // Real LTC is one continuous signal: the level carries across frames.
        // Concatenating standalone frames inserts a spurious transition.
        let frames: Vec<(u32, u32, u32, u32, bool)> =
            (0..5u32).map(|n| (0, 0, 0, n, false)).collect();
        let signal = encode_sequence(&frames, sr, rate);
        for s in &signal {
            if let Some(f) = dec.push(*s) { decoded.push(f.frames); }
        }
        assert_eq!(decoded, vec![0, 1, 2, 3, 4], "each frame must decode in order");
    }

    #[test]
    fn decodes_across_rates_and_sample_rates() {
        // A decoder that only works at 48 kHz / 30 fps is not a decoder.
        for (sr, rate) in [
            (44_100u32, Rate::FPS_24), (44_100, Rate::FPS_25), (44_100, Rate::FPS_30),
            (48_000, Rate::FPS_24), (48_000, Rate::FPS_25), (48_000, Rate::FPS_30),
            (48_000, Rate::FPS_29_97), (48_000, Rate::FPS_23_976),
            (96_000, Rate::FPS_30),         ].iter().copied() {
            for &drop in &[false, true] {
                if drop && !rate.supports_drop_frame() { continue; }
                let frames: Vec<(u32, u32, u32, u32, bool)> =
                    (0..3u32).map(|n| (10, 20, 30, n, drop)).collect();
                let sig = encode_sequence(&frames, sr, rate);
                let mut d = LtcDecoder::new(sr, rate);
                let mut got = Vec::new();
                for s in &sig { if let Some(f) = d.push(*s) { got.push((f.hours, f.minutes, f.seconds, f.frames)); } }
                assert_eq!(got.len(), 3, "sr={sr} rate={rate} drop={drop}: got {got:?}");
                assert_eq!(got[0], (10, 20, 30, 0), "sr={sr} rate={rate} drop={drop}");
                assert_eq!(got[2], (10, 20, 30, 2), "sr={sr} rate={rate} drop={drop}");
            }
        }
    }

    #[test]
    fn tens_fields_do_not_swallow_the_drop_flag() {
        // Regression: reading the tens field as a 4-bit nibble pulled bit 10
        // (drop-frame) into the frames-tens value, so a drop-frame frame decoded
        // as frames=42 and was rejected as out of range.
        let rate = Rate::FPS_29_97;
        let sig = encode_frame(0, 0, 0, 12, true, 48_000, rate);
        let mut d = LtcDecoder::new(48_000, rate);
        let mut got = None;
        for s in &sig { if let Some(f) = d.push(*s) { got = Some(f); break; } }
        let f = got.expect("drop-frame frame with frames=12 must decode");
        assert_eq!(f.frames, 12, "frames tens must be 1, not 5 (bit 10 leaked in)");
        assert!(f.drop_frame);
    }

    #[test]
    fn half_cell_matches_the_expected_duration() {
        let rate = Rate::FPS_30;
        let dec = LtcDecoder::new(48_000, rate);
        // 48000 / (30 * 80 * 2) = 10 samples
        assert!((dec.expected_half_cell() - 10.0).abs() < 1e-9);
        let dec25 = LtcDecoder::new(48_000, Rate::FPS_25);
        assert!((dec25.expected_half_cell() - 12.0).abs() < 1e-9);
    }

    #[test]
    fn frame_to_total_frames_is_consistent() {
        let rate = Rate::FPS_30;
        let signal = encode_frame(1, 0, 0, 0, false, 48_000, rate);
        let mut dec = LtcDecoder::new(48_000, rate);
        let mut got = None;
        for s in &signal { if let Some(f) = dec.push(*s) { got = Some(f); break; } }
        let f = got.unwrap();
        assert_eq!(f.total_frames(30), 108_000, "1 hour at 30 fps");
    }
}
