//! Audio sources: what a clip plays. Kept tiny and testable; file decoding is a
//! separate concern so the mixer can be tested with synthetic signals.

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SourceFormat {
    pub sample_rate: u32,
    pub channels: u16,
}

/// A source of interleaved f32 samples at a known rate.
///
/// Rate conversion is the mixer's job, not the source's, so that a single
/// resampling policy applies everywhere and cannot drift between sources.
pub trait AudioSource: Send {
    fn format(&self) -> SourceFormat;
    /// Total frames available (0 = unknown/streaming).
    fn frame_count(&self) -> u64;
    /// Read up to `frames` frames into `out` (interleaved). Returns frames read.
    fn read(&mut self, out: &mut [f32], frames: usize) -> usize;
    /// Seek to a source frame. Returns the frame actually reached.
    fn seek(&mut self, frame: u64) -> u64;
    /// True when the source has been fully consumed for this pass.
    fn finished(&self) -> bool;
}

/// Emits silence. Useful as a placeholder while media loads and in tests.
pub struct SilentSource {
    format: SourceFormat,
    frames: u64,
    pos: u64,
}

impl SilentSource {
    pub fn new(format: SourceFormat, frames: u64) -> Self {
        SilentSource { format, frames, pos: 0 }
    }
}

impl AudioSource for SilentSource {
    fn format(&self) -> SourceFormat { self.format }
    fn frame_count(&self) -> u64 { self.frames }
    fn read(&mut self, out: &mut [f32], frames: usize) -> usize {
        let n = frames.min((self.frames.saturating_sub(self.pos)) as usize);
        let sample_cap = out.len().min(n * self.format.channels as usize);
        for s in out[..sample_cap].iter_mut() { *s = 0.0; }
        self.pos += n as u64;
        n
    }
    fn seek(&mut self, frame: u64) -> u64 {
        self.pos = frame.min(self.frames);
        self.pos
    }
    fn finished(&self) -> bool { self.pos >= self.frames }
}

/// A deterministic test tone source, so audio behaviour can be asserted in tests
/// without any media files or devices.
pub struct ToneSource {
    format: SourceFormat,
    frames: u64,
    pos: u64,
    hz: f64,
}

impl ToneSource {
    pub fn new(format: SourceFormat, frames: u64, hz: f64) -> Self {
        ToneSource { format, frames, pos: 0, hz }
    }
}

impl AudioSource for ToneSource {
    fn format(&self) -> SourceFormat { self.format }
    fn frame_count(&self) -> u64 { self.frames }
    fn read(&mut self, out: &mut [f32], frames: usize) -> usize {
        let ch = self.format.channels as usize;
        let n = frames.min((self.frames.saturating_sub(self.pos)) as usize);
        for i in 0..n {
            let t = (self.pos + i as u64) as f64 / self.format.sample_rate as f64;
            let v = (t * self.hz * std::f64::consts::TAU).sin() as f32 * 0.5;
            for c in 0..ch {
                if i * ch + c < out.len() { out[i * ch + c] = v; }
            }
        }
        self.pos += n as u64;
        n
    }
    fn seek(&mut self, frame: u64) -> u64 {
        self.pos = frame.min(self.frames);
        self.pos
    }
    fn finished(&self) -> bool { self.pos >= self.frames }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fmt() -> SourceFormat { SourceFormat { sample_rate: 48_000, channels: 2 } }

    #[test]
    fn silent_source_produces_zeros_and_stops() {
        let mut s = SilentSource::new(fmt(), 100);
        let mut buf = [1.0f32; 40]; // 20 stereo frames
        assert_eq!(s.read(&mut buf, 20), 20);
        assert!(buf.iter().all(|&x| x == 0.0));
        assert!(!s.finished());
        assert_eq!(s.read(&mut buf, 20), 20);
        let mut big = [1.0f32; 400];
        let last = s.read(&mut big, 200);
        assert_eq!(last, 60, "only 60 frames should remain");
        assert!(s.finished());
    }

    #[test]
    fn tone_is_bounded_and_deterministic() {
        let mut a = ToneSource::new(fmt(), 4800, 440.0);
        let mut b = ToneSource::new(fmt(), 4800, 440.0);
        let mut ba = vec![0.0f32; 200];
        let mut bb = vec![0.0f32; 200];
        a.read(&mut ba, 100);
        b.read(&mut bb, 100);
        assert_eq!(ba, bb, "same input must produce the same samples");
        assert!(ba.iter().all(|v| v.abs() <= 0.5 + 1e-6), "amplitude must stay bounded");
        assert!(ba.iter().any(|v| v.abs() > 0.1), "signal must not be silent");
    }

    #[test]
    fn seek_is_clamped() {
        let mut s = ToneSource::new(fmt(), 1000, 440.0);
        assert_eq!(s.seek(5000), 1000);
        assert!(s.finished());
        assert_eq!(s.seek(10), 10);
        assert!(!s.finished());
    }
}
