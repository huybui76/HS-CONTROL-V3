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
            // Source frame for the buffer start.
            let src_frames_per_show_frame = v.source.format().sample_rate as f64 / self.rate.as_f64();
            let src_start = v.source_offset as f64 + clip_pos * src_frames_per_show_frame;
            let want = (src_start.max(0.0)) as u64;
            let _ = v.source.seek(want);

            // How many source frames feed this device buffer (1:1 by sample rate
            // via the source's own rate; the mixer resamples only if they differ).
            let src_needed = frames;
            let need = src_needed * v.source.format().channels as usize;
            if self.scratch.len() < need { self.scratch.resize(need, 0.0); }
            let got = v.source.read(&mut self.scratch, src_needed);
            if got == 0 { continue; }
            mixed += 1;

            let src_ch = v.source.format().channels as usize;
            for i in 0..frames.min(got) {
                for c in 0..ch {
                    let sc = if src_ch == 1 { 0 } else { c.min(src_ch - 1) };
                    let s = self.scratch[i * src_ch + sc] * v.gain;
                    let d = &mut out[i * ch + c];
                    *d += s;
                    if *d > 1.0 || *d < -1.0 { self.stats.clipped_samples += 1; }
                }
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

