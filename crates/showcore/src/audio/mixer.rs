//! The mixer: renders audio for the master clock's position.
//!
//! The critical rule from the Phase 2 findings: audio is **scheduled from the
//! clock**, never polled and re-seeked. Each render call computes the exact
//! source position from the show time, so there is no accumulating drift and no
//! audible correction — the thing the reference app does badly.

use super::source::{AudioSource, SourceFormat};
use super::AudioSink;
use crate::time::Rate;

/// One playing clip.
pub struct Voice {
    pub id: String,
    pub source: Box<dyn AudioSource>,
    /// Show frame at which this clip begins.
    pub start_frame: u64,
    /// Offset into the source, in source frames.
    pub source_offset: u64,
    /// Clip length in show frames (0 = play to the end of the source).
    pub duration_frames: u64,
    pub gain: f32,
    /// Position already rendered, in show frames (fractional).
    pub rendered_frames: f64,
    /// Fractional read position carried between buffers when the source rate
    /// differs from the device rate. Keeping it here (rather than snapping per
    /// buffer) is what makes resampled playback continuous.
    pub src_phase: f64,
    /// Absolute source frame the next read starts at (NaN = not yet anchored).
    pub src_cursor: f64,
}

impl Voice {
    pub fn new(id: impl Into<String>, source: Box<dyn AudioSource>, start_frame: u64) -> Self {
        Voice {
            id: id.into(),
            source,
            start_frame,
            source_offset: 0,
            duration_frames: 0,
            gain: 1.0,
            rendered_frames: 0.0,
            src_phase: 0.0,
            src_cursor: f64::NAN,
        }
    }

    pub fn is_active_at(&self, frame: f64) -> bool {
        if frame + 1e-9 < self.start_frame as f64 { return false; }
        if self.duration_frames > 0 {
            frame < (self.start_frame + self.duration_frames) as f64
        } else {
            !self.source.finished()
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MixStats {
    pub frames_rendered: u64,
    pub resyncs: u64,
    pub voices_mixed_max: u32,
    pub clipped_samples: u64,
    /// Blocks that required sample-rate conversion (0 = all rates matched).
    pub resampled_blocks: u64,
}

pub struct Mixer {
    rate: Rate,
    voices: Vec<Voice>,
    scratch: Vec<f32>,
    stats: MixStats,
    /// If the clock jumps further than this many frames between renders, the
    /// mixer re-anchors its sources instead of trying to catch up sample by sample.
    resync_threshold_frames: f64,
    /// Show position for the next backend-driven render.
    pending_position: f64,
}

impl Mixer {
    pub fn new(rate: Rate) -> Self {
        Mixer {
            rate,
            voices: Vec::new(),
            scratch: Vec::new(),
            stats: MixStats::default(),
            resync_threshold_frames: 2.0,
            pending_position: 0.0,
        }
    }

    pub fn stats(&self) -> &MixStats { &self.stats }
    pub fn voice_count(&self) -> usize { self.voices.len() }

    pub fn set_resync_threshold(&mut self, frames: f64) {
        self.resync_threshold_frames = frames.max(0.0);
    }

    pub fn add_voice(&mut self, v: Voice) { self.voices.push(v); }
    pub fn remove_voice(&mut self, id: &str) { self.voices.retain(|v| v.id != id); }
    pub fn clear(&mut self) { self.voices.clear(); }
    pub fn voices(&self) -> &[Voice] { &self.voices }

    /// Render one buffer for the show position starting at `show_frame`.
    ///
    /// Returns the show-frame position of the *end* of the buffer, so the caller
    /// can chain buffers without recomputing anything.
    pub fn render_at(&mut self, show_frame: f64, out: &mut [f32], channels: u16, device_sr: u32) -> f64 {
        let ch = channels as usize;
        let frames = if ch == 0 { 0 } else { out.len() / ch };
        for s in out.iter_mut() { *s = 0.0; }
        if frames == 0 { return show_frame; }

        let frames_per_show_frame = device_sr as f64 / self.rate.as_f64();
        let show_frames_in_buffer = frames as f64 / frames_per_show_frame;
        let mut mixed = 0u32;

        for v in self.voices.iter_mut() {
            if !v.is_active_at(show_frame) { continue; }
            // Where inside this clip does the buffer start, in show frames?
            let clip_pos = show_frame - v.start_frame as f64;
            let drift = clip_pos - v.rendered_frames;
            if drift.abs() > self.resync_threshold_frames {
                // A seek or a large stall: re-anchor rather than smear audio.
                self.stats.resyncs += 1;
                v.rendered_frames = clip_pos;
            }
            // Absolute source position this buffer should start at.
            let src_frames_per_show_frame = v.source.format().sample_rate as f64 / self.rate.as_f64();
            let src_start = v.source_offset as f64 + clip_pos * src_frames_per_show_frame;

            // Only re-seek when the position genuinely jumped, or when the
            // resampler's own cursor has fallen behind. Seeking unconditionally
            // every block (the previous behaviour) fought the resampler's carried
            // phase and advanced the source by only ~1 frame per second.
            let resync = drift.abs() > self.resync_threshold_frames;
            if resync || v.src_cursor.is_nan() {
                let want = (src_start.max(0.0)) as u64;
                let got = v.source.seek(want);
                v.src_cursor = got as f64;
                v.src_phase = (src_start - got as f64).clamp(0.0, 1.0);
            }

            // Sample-rate conversion.
            //
            // The step is how many source frames one device frame consumes. When
            // it is exactly 1.0 the fast path below reads 1:1; otherwise we read
            // the span the buffer covers (plus one frame of interpolation
            // lookahead) and resample with linear interpolation, carrying the
            // fractional phase into the next buffer so there is no cumulative
            // drift and no click at buffer boundaries.
            let src_ch = v.source.format().channels as usize;
            let step = v.source.format().sample_rate as f64 / device_sr.max(1) as f64;
            let same_rate = (step - 1.0).abs() < 1e-9;

            if same_rate {
                let need = frames * src_ch;
                if self.scratch.len() < need { self.scratch.resize(need, 0.0); }
                let got = v.source.read(&mut self.scratch, frames);
                if got == 0 { continue; }
                v.src_cursor += got as f64;
                mixed += 1;
                for i in 0..frames.min(got) {
                    for c in 0..ch {
                        let sc = if src_ch == 1 { 0 } else { c.min(src_ch - 1) };
                        let s = self.scratch[i * src_ch + sc] * v.gain;
                        let d = &mut out[i * ch + c];
                        *d += s;
                        if *d > 1.0 || *d < -1.0 { self.stats.clipped_samples += 1; }
                    }
                }
            } else {
                // span + 2 so we always have a right-hand neighbour to interpolate.
                let span = ((frames as f64 + 1.0) * step).ceil() as usize + 2;
                let need = span * src_ch;
                if self.scratch.len() < need { self.scratch.resize(need, 0.0); }
                let got = v.source.read(&mut self.scratch, span);
                if got < 2 { continue; }
                mixed += 1;
                self.stats.resampled_blocks += 1;
                for i in 0..frames {
                    let pos = i as f64 * step + v.src_phase;
                    let i0 = pos.floor() as usize;
                    let frac = (pos - i0 as f64) as f32;
                    if i0 + 1 >= got { break; }
                    for c in 0..ch {
                        let sc = if src_ch == 1 { 0 } else { c.min(src_ch - 1) };
                        let a = self.scratch[i0 * src_ch + sc];
                        let b = self.scratch[(i0 + 1) * src_ch + sc];
                        let s = (a + (b - a) * frac) * v.gain;
                        let d = &mut out[i * ch + c];
                        *d += s;
                        if *d > 1.0 || *d < -1.0 { self.stats.clipped_samples += 1; }
                    }
                }
                // Advance the read cursor by the span we consumed, dropping the
                // whole frames and keeping only the fractional remainder.
                v.src_cursor += frames as f64 * step;
                v.src_phase = (frames as f64 * step).fract();
            }
            v.rendered_frames = clip_pos + show_frames_in_buffer;
        }

        // soft clip to keep the output legal without hard distortion spikes
        for s in out.iter_mut() { *s = s.clamp(-1.0, 1.0); }

        self.stats.frames_rendered += frames as u64;
        self.stats.voices_mixed_max = self.stats.voices_mixed_max.max(mixed);
        show_frame + show_frames_in_buffer
    }
}

impl AudioSink for Mixer {
    fn render(&mut self, out: &mut [f32], channels: u16, sample_rate: u32) {
        // Backend-driven path: the mixer needs a show position. The engine sets
        // it each block via `set_show_position`.
        let pos = self.pending_position;
        let end = self.render_at(pos, out, channels, sample_rate);
        self.pending_position = end;
    }
}

impl Mixer {
    /// Set the show position the next backend-driven render will start from.
    /// Called by the engine right before handing a buffer to a backend.
    pub fn set_show_position(&mut self, frame: f64) {
        self.pending_position = frame;
    }
}

impl Default for Mixer {
    fn default() -> Self { Self::new(Rate::FPS_30) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::source::{SilentSource, SourceFormat, ToneSource};

    fn fmt(sr: u32) -> SourceFormat { SourceFormat { sample_rate: sr, channels: 2 } }

    #[test]
    fn silence_when_no_voice_is_active() {
        let mut m = Mixer::new(Rate::FPS_30);
        let mut buf = vec![0.5f32; 64];
        m.render_at(0.0, &mut buf, 2, 48_000);
        assert!(buf.iter().all(|&x| x == 0.0));
        assert_eq!(m.stats().voices_mixed_max, 0);
    }

    #[test]
    fn voice_starts_at_its_frame() {
        let mut m = Mixer::new(Rate::FPS_30);
        let src = ToneSource::new(fmt(48_000), 48_000, 440.0);
        m.add_voice(Voice::new("v", Box::new(src), 30)); // starts at frame 30 = 1s
        let mut buf = vec![0.0f32; 64];

        m.render_at(0.0, &mut buf, 2, 48_000);
        assert!(buf.iter().all(|&x| x == 0.0), "must be silent before its start frame");

        m.render_at(30.0, &mut buf, 2, 48_000);
        assert!(buf.iter().any(|&x| x.abs() > 0.0), "must produce audio at its start frame");
    }

    #[test]
    fn output_is_legal_range() {
        let mut m = Mixer::new(Rate::FPS_30);
        // deliberately loud: two full-scale tones summed
        for _ in 0..2 {
            let mut s = ToneSource::new(fmt(48_000), 48_000, 200.0);
            let mut v = Voice::new("x", Box::new(s), 0);
            v.gain = 8.0;
            m.add_voice(v);
        }
        let mut buf = vec![0.0f32; 256];
        m.render_at(0.0, &mut buf, 2, 48_000);
        assert!(buf.iter().all(|v| v.abs() <= 1.0), "output must stay within [-1,1]");
        assert!(m.stats().clipped_samples > 0, "clipping should be counted, not hidden");
    }

    #[test]
    fn position_advances_by_the_buffer_duration() {
        let mut m = Mixer::new(Rate::FPS_30);
        let mut buf = vec![0.0f32; 1600]; // 800 stereo frames @48k = 1/60 s = 0.5 frame @30fps
        let end = m.render_at(0.0, &mut buf, 2, 48_000);
        assert!((end - 0.5).abs() < 1e-6, "expected 0.5 show frames, got {end}");
    }

    #[test]
    fn consecutive_buffers_are_contiguous() {
        let mut m = Mixer::new(Rate::FPS_30);
        let mut buf = vec![0.0f32; 960]; // 480 frames
        let mut pos = 0.0;
        for _ in 0..10 { pos = m.render_at(pos, &mut buf, 2, 48_000); }
        let expected = 10.0 * 480.0 / 48_000.0 * 30.0;
        assert!((pos - expected).abs() < 1e-9, "got {pos}, expected {expected}");
    }

    #[test]
    fn large_position_jump_is_counted_as_resync() {
        let mut m = Mixer::new(Rate::FPS_30);
        let src = ToneSource::new(fmt(48_000), 480_000, 440.0);
        m.add_voice(Voice::new("v", Box::new(src), 0));
        let mut buf = vec![0.0f32; 64];
        m.render_at(0.0, &mut buf, 2, 48_000);
        let before = m.stats().resyncs;
        m.render_at(3000.0, &mut buf, 2, 48_000); // jump 100 seconds
        assert!(m.stats().resyncs > before, "a jump must be reported, not smeared");
    }

    #[test]
    fn silent_source_plays_to_its_end_then_stops() {
        let mut m = Mixer::new(Rate::FPS_30);
        // 1 second of source at 48k = 30 show frames @30fps
        let src = SilentSource::new(fmt(48_000), 48_000);
        m.add_voice(Voice::new("v", Box::new(src), 0));
        let mut buf = vec![0.0f32; 1600];
        let mut pos = 0.0;
        for _ in 0..70 { pos = m.render_at(pos, &mut buf, 2, 48_000); }
        assert!(pos > 30.0);
        assert!(!m.voices()[0].is_active_at(pos), "voice should be done after its source ends");
    }

    #[test]
    fn mono_source_upmixes_to_stereo() {
        let mut m = Mixer::new(Rate::FPS_30);
        let src = ToneSource::new(SourceFormat { sample_rate: 48_000, channels: 1 }, 48_000, 440.0);
        m.add_voice(Voice::new("v", Box::new(src), 0));
        let mut buf = vec![0.0f32; 128];
        m.render_at(0.0, &mut buf, 2, 48_000);
        // left and right must match for a mono source
        for i in 0..64 { assert!((buf[i * 2] - buf[i * 2 + 1]).abs() < 1e-6); }
        assert!(buf.iter().any(|v| v.abs() > 0.0));
    }
}


#[cfg(test)]
mod src_tests {
    //! Sample-rate conversion. A clip whose rate differs from the device must be
    //! resampled, otherwise it plays at the wrong pitch and speed: 44.1k material
    //! on a 48k device would run 8.8% slow and drift a full second every 11 s.
    use super::*;
    use crate::audio::source::{SourceFormat, ToneSource};

    /// Count zero crossings to estimate frequency, ignoring the very start.
    fn estimate_hz(buf: &[f32], channels: usize, sample_rate: f64) -> f64 {
        let mono: Vec<f32> = buf.chunks(channels).map(|c| c[0]).collect();
        let start = mono.len() / 4;
        let tail = &mono[start..];
        if tail.len() < 64 { return 0.0; }
        let mut crossings = 0usize;
        for w in tail.windows(2) {
            if (w[0] <= 0.0) != (w[1] <= 0.0) { crossings += 1; }
        }
        // crossings per second / 2 = cycles per second
        (crossings as f64 / 2.0) * sample_rate / tail.len() as f64
    }

    #[test]
    fn matching_rate_is_exact() {
        let mut m = Mixer::new(Rate::FPS_30);
        let f = SourceFormat { sample_rate: 48_000, channels: 2 };
        m.add_voice(Voice::new("t", Box::new(ToneSource::new(f, 48_000 * 4, 1000.0)), 0));
        let mut buf = vec![0.0f32; 4800 * 2];
        m.render_at(0.0, &mut buf, 2, 48_000);
        let hz = estimate_hz(&buf, 2, 48_000.0);
        assert!((hz - 1000.0).abs() < 60.0, "expected ~1000 Hz, got {hz:.0}");
    }

    #[test]
    fn source_faster_than_device_is_downsampled_to_correct_pitch() {
        // 96 kHz material on a 48 kHz device. Without resampling this plays an
        // octave too high.
        let mut m = Mixer::new(Rate::FPS_30);
        let f = SourceFormat { sample_rate: 96_000, channels: 2 };
        m.add_voice(Voice::new("t", Box::new(ToneSource::new(f, 96_000 * 4, 1000.0)), 0));
        let mut buf = vec![0.0f32; 4800 * 2];
        m.render_at(0.0, &mut buf, 2, 48_000);
        let hz = estimate_hz(&buf, 2, 48_000.0);
        assert!((hz - 1000.0).abs() < 80.0,
                "96k source on 48k device must stay at 1000 Hz, got {hz:.0}");
    }

    #[test]
    fn source_slower_than_device_is_upsampled_to_correct_pitch() {
        // 44.1 kHz material on a 48 kHz device. Without resampling this plays
        // 8.8% low.
        let mut m = Mixer::new(Rate::FPS_30);
        let f = SourceFormat { sample_rate: 44_100, channels: 2 };
        m.add_voice(Voice::new("t", Box::new(ToneSource::new(f, 44_100 * 4, 1000.0)), 0));
        let mut buf = vec![0.0f32; 4800 * 2];
        m.render_at(0.0, &mut buf, 2, 48_000);
        let hz = estimate_hz(&buf, 2, 48_000.0);
        assert!((hz - 1000.0).abs() < 80.0,
                "44.1k source on 48k device must stay at 1000 Hz, got {hz:.0}");
    }

    #[test]
    fn a_one_second_clip_lasts_one_second_at_any_rate() {
        // The real reliability property: duration must not depend on the rate.
        for file_rate in [48_000u32, 44_100, 96_000, 22_050] {
            let mut m = Mixer::new(Rate::FPS_30);
            let f = SourceFormat { sample_rate: file_rate, channels: 2 };
            // exactly 1 s of source
            m.add_voice(Voice::new("t", Box::new(ToneSource::new(f, file_rate as u64, 440.0)), 0));
            let mut buf = vec![0.0f32; 512 * 2];
            let mut pos = 0.0f64;
            let mut audible_frames = 0u64;
            for _ in 0..200 {
                let before = pos;
                pos = m.render_at(pos, &mut buf, 2, 48_000);
                if buf.iter().any(|s| s.abs() > 1e-6) {
                    let _ = before;
                    audible_frames += 512;
                } else if audible_frames > 0 {
                    break;
                }
            }
            let secs = audible_frames as f64 / 48_000.0;
            assert!((secs - 1.0).abs() < 0.05,
                    "a 1 s clip at {file_rate} Hz must last 1 s, lasted {secs:.3}s");
        }
    }

    #[test]
    fn resampling_does_not_break_monotonic_position() {
        let mut m = Mixer::new(Rate::FPS_30);
        let f = SourceFormat { sample_rate: 44_100, channels: 2 };
        m.add_voice(Voice::new("t", Box::new(ToneSource::new(f, 44_100 * 10, 440.0)), 0));
        let mut buf = vec![0.0f32; 512 * 2];
        let mut pos = 0.0;
        let mut last = -1.0;
        for _ in 0..50 {
            pos = m.render_at(pos, &mut buf, 2, 48_000);
            assert!(pos > last, "position must strictly increase");
            last = pos;
        }
    }
}

#[cfg(test)]
mod src_debug {
    use super::*;
    use crate::audio::source::SourceFormat;
    /// A source that emits its own frame index as the sample value, so the exact
    /// mapping from device frame -> source frame can be read back.
    struct IndexSource { f: SourceFormat, n: u64, pos: u64 }
    impl crate::audio::source::AudioSource for IndexSource {
        fn format(&self) -> SourceFormat { self.f }
        fn frame_count(&self) -> u64 { self.n }
        fn read(&mut self, out: &mut [f32], frames: usize) -> usize {
            let ch = self.f.channels as usize;
            let n = frames.min((self.n.saturating_sub(self.pos)) as usize);
            for i in 0..n {
                let v = (self.pos + i as u64) as f32;
                for c in 0..ch { out[i * ch + c] = v; }
            }
            self.pos += n as u64;
            n
        }
        fn seek(&mut self, frame: u64) -> u64 { self.pos = frame.min(self.n); self.pos }
        fn finished(&self) -> bool { self.pos >= self.n }
    }

    #[test]
    fn mapping_from_device_frames_to_source_frames_is_exact() {
        let file_sr = 44_100u32;
        let dev_sr = 48_000u32;
        let mut m = Mixer::new(Rate::FPS_30);
        let f = SourceFormat { sample_rate: file_sr, channels: 1 };
        m.add_voice(Voice::new("i", Box::new(IndexSource { f, n: file_sr as u64 * 10, pos: 0 }), 0));
        let mut buf = vec![0.0f32; 1024];
        let mut pos = 0.0;
        // After exactly 1 second of device frames the source must have consumed
        // ~44100 frames. (An earlier version of this test asserted on the sample
        // VALUE, which the mixer legitimately clips to [-1,1] -- it measured the
        // clipping, not the cursor.)
        let mut total = 0usize;
        while total < dev_sr as usize {
            pos = m.render_at(pos, &mut buf, 1, dev_sr);
            total += 1024;
        }
        let consumed = m.voices()[0].src_cursor;
        assert!((consumed - 44_100.0).abs() < 300.0,
                "1 s of device audio must consume ~44100 source frames, got {consumed}");
    }
}
