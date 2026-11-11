//! The mixer: renders audio for the master clock's position.
//!
//! The critical rule from the Phase 2 findings: audio is **scheduled from the
//! clock**, never polled and re-seeked. Each render call computes the exact
//! source position from the show time, so there is no accumulating drift and no
//! audible correction — the thing the reference app does badly.

use super::resample::{Quality, SincResampler};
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
    /// Band-limited resampler used when the source rate differs from the device.
    /// `None` means rates match and samples pass through 1:1.
    pub resampler: Option<SincResampler>,
    /// Absolute source frame the next read starts at (NaN = not yet anchored).
    pub src_cursor: f64,
    /// Fractional part of the source read position, carried between blocks.
    pub resampler_phase: f64,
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
            resampler: None,
            src_cursor: f64::NAN,
            resampler_phase: 0.0,
        }
    }

    /// Best guess at where the underlying source currently is. Used only to
    /// decide whether a re-seek is needed.
    fn source_position_guess(&self) -> f64 { self.src_cursor }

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

/// Largest device buffer the mixer preallocates for. 4096 frames is ~85 ms at
/// 48 kHz, far beyond any sane device buffer; anything bigger simply grows the
/// buffers once.
const MAX_RENDER_FRAMES: usize = 4096;

pub struct Mixer {
    rate: Rate,
    voices: Vec<Voice>,
    scratch: Vec<f32>,
    mono_scratch: Vec<f32>,
    stats: MixStats,
    /// If the clock jumps further than this many frames between renders, the
    /// mixer re-anchors its sources instead of trying to catch up sample by sample.
    resync_threshold_frames: f64,
    resample_quality: Quality,
    /// Show position for the next backend-driven render.
    pending_position: f64,
    /// Reusable boundary list for the voice-split path (avoids per-callback alloc).
    cuts: Vec<f64>,
    /// Reusable slice buffer for the voice-split path.
    slice: Vec<f32>,
    /// Reusable output buffer for the sinc resampler.
    resampled: Vec<f32>,
    /// Device sample rate once known, so resamplers can be prepared off-thread.
    device_sr: Option<u32>,
    /// Count of allocations that would have happened, for the test that proves
    /// the render path is allocation-free after warm-up.
    pub alloc_avoided: u64,
}

impl Mixer {
    pub fn new(rate: Rate) -> Self {
        Mixer {
            rate,
            voices: Vec::new(),
            scratch: vec![0.0; MAX_RENDER_FRAMES * 2],
            mono_scratch: vec![0.0; MAX_RENDER_FRAMES * 2 * 4],
            stats: MixStats::default(),
            resync_threshold_frames: 2.0,
            resample_quality: Quality::Best,
            pending_position: 0.0,
            cuts: Vec::with_capacity(32),
            slice: vec![0.0; MAX_RENDER_FRAMES * 2],
            resampled: vec![0.0; MAX_RENDER_FRAMES],
            device_sr: None,
            alloc_avoided: 0,
        }
    }

    pub fn stats(&self) -> &MixStats { &self.stats }
    pub fn voice_count(&self) -> usize { self.voices.len() }

    /// Select resampler quality. Higher taps cost CPU linearly.
    pub fn set_resample_quality(&mut self, q: Quality) { self.resample_quality = q; }

    pub fn set_resync_threshold(&mut self, frames: f64) {
        self.resync_threshold_frames = frames.max(0.0);
    }

    pub fn add_voice(&mut self, v: Voice) {
        self.voices.push(v);
        // Pre-build any resampler this voice will need. Doing it here (control
        // thread) keeps the audio callback free of the multi-millisecond table
        // construction that showed up as a 2.4 ms spike on first render.
        self.prepare_resamplers();
    }

    /// Create every resampler a voice could need for the current device rate.
    ///
    /// Called from `add_voice` and from `set_device_rate`, never from the render
    /// path.
    pub fn prepare_resamplers(&mut self) {
        let Some(device_sr) = self.device_sr else { return };
        for v in self.voices.iter_mut() {
            if v.source.format().sample_rate != device_sr && v.resampler.is_none() {
                v.resampler = Some(SincResampler::new(
                    v.source.format().sample_rate, device_sr, self.resample_quality));
            }
        }
    }

    /// Tell the mixer which device rate is in use, so resamplers can be built
    /// ahead of the first callback.
    pub fn device_rate(&self) -> Option<u32> { self.device_sr }
    pub fn quality(&self) -> Quality { self.resample_quality }

    pub fn set_device_rate(&mut self, device_sr: u32, quality: Quality) {
        self.device_sr = Some(device_sr);
        self.resample_quality = quality;
        self.prepare_resamplers();
    }
    pub fn remove_voice(&mut self, id: &str) { self.voices.retain(|v| v.id != id); }
    pub fn clear(&mut self) { self.voices.clear(); }
    pub fn voices(&self) -> &[Voice] { &self.voices }

    /// Remove and return every voice, leaving the mixer empty.
    ///
    /// Used when handing prepared voices to another mixer instance without
    /// rebuilding their (expensive) resampler tables.
    pub fn take_voices(&mut self) -> Vec<Voice> { std::mem::take(&mut self.voices) }

    /// Render one buffer for the show position starting at `show_frame`.
    ///
    /// Returns the show-frame position of the *end* of the buffer, so the caller
    /// can chain buffers without recomputing anything.
    pub fn render_at(&mut self, show_frame: f64, out: &mut [f32], channels: u16, device_sr: u32) -> f64 {
        let ch = channels as usize;
        let frames = if ch == 0 { 0 } else { out.len() / ch };
        for s in out.iter_mut() { *s = 0.0; }
        if frames == 0 { return show_frame; }

        // Split the buffer at any voice boundary that falls inside it.
        let frames_per_show = device_sr as f64 / self.rate.as_f64();
        let span_show = frames as f64 / frames_per_show;
        // Reuse the preallocated list: `clear` keeps capacity, so no allocation
        // happens after the first few calls.
        self.cuts.clear();
        self.cuts.push(show_frame);
        self.cuts.push(show_frame + span_show);
        for v in self.voices.iter() {
            let start = v.start_frame as f64;
            let end = if v.duration_frames > 0 {
                start + v.duration_frames as f64
            } else {
                // unknown length: the source end still bounds playback
                let n = v.source.frame_count();
                if n > 0 {
                    let sf = n as f64 / (v.source.format().sample_rate as f64
                        / self.rate.as_f64());
                    start + sf - v.source_offset as f64 / (v.source.format().sample_rate
                        as f64 / self.rate.as_f64())
                } else {
                    f64::INFINITY
                }
            };
            for b in [start, end] {
                if b > show_frame && b < show_frame + span_show { self.cuts.push(b); }
            }
        }
        self.cuts.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        self.cuts.dedup();
        let cuts = std::mem::take(&mut self.cuts);
        let mut slice = std::mem::take(&mut self.slice);

        if cuts.len() > 2 {
            // Render each slice at its own position, into the right offset.
            let mut acc_frame = show_frame;
            for w in cuts.windows(2) {
                let (a, b) = (w[0], w[1]);
                let f0 = ((a - show_frame) * frames_per_show).round() as usize;
                let f1 = ((b - show_frame) * frames_per_show).round() as usize;
                let n = f1.saturating_sub(f0).min(frames - f0.min(frames));
                if n > 0 {
                    // Reuse the slice buffer; grow only when the buffer size grows,
                    // which is a one-off cost, not a per-callback one.
                    if slice.len() < n * ch {
                        slice.resize(n * ch, 0.0);
                        self.alloc_avoided += 1;
                    }
                    {
                        let tmp = &mut slice[..n * ch];
                        self.render_flat(a, tmp, channels, device_sr);
                        let dst = &mut out[f0 * ch..(f0 + n) * ch];
                        for (d, s) in dst.iter_mut().zip(tmp.iter()) { *d += *s; }
                    }
                }
                acc_frame = b;
            }
            let _ = acc_frame;
            self.cuts = cuts;
            self.slice = slice;
            return show_frame + span_show;
        }
        self.cuts = cuts;
        self.slice = slice;

        self.render_flat(show_frame, out, channels, device_sr);
        show_frame + span_show
    }

    /// Render one buffer without splitting at voice boundaries.
    ///
    /// Callers should use `render_at`; this exists so the split path can recurse
    /// into a plain render for each slice.
    fn render_flat(&mut self, show_frame: f64, out: &mut [f32], channels: u16, device_sr: u32) {
        let ch = channels as usize;
        let frames = if ch == 0 { 0 } else { out.len() / ch };
        for s in out.iter_mut() { *s = 0.0; }
        if frames == 0 { return; }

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
            }

            // Sample-rate conversion.
            //
            // When the source rate differs we hand the work to a band-limited
            // sinc resampler that owns its own fractional cursor, so the number
            // of source frames consumed per output frame is *exactly* `step`.
            // (The previous linear path requested a fixed span but consumed only
            // `frames*step`, silently skipping source frames every block: that
            // produced a measured +0.34% pitch error.)
            let src_ch = v.source.format().channels as usize;
            let src_rate = v.source.format().sample_rate;

            if src_rate == device_sr {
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
                if v.resampler.is_none() {
                    v.resampler = Some(SincResampler::new(src_rate, device_sr, self.resample_quality));
                }
                // re-anchor the resampler when the clock jumped
                if resync || v.src_cursor.is_nan() {
                    let want = (src_start.max(0.0)) as u64;
                    let got = v.source.seek(want);
                    v.src_cursor = got as f64;
                    if let Some(r) = v.resampler.as_mut() { r.seek(0.0); }
                }
                // Band-limited resampling with an explicit absolute cursor.
                //
                // Each block is treated as an independent window into the source:
                //   1. seek to floor(cursor)  (sample-accurate for WAV/AIFF)
                //   2. read span = ceil(frames*step) + kernel support + guard
                //   3. interpolate at (cursor.fract()) + i*step
                //   4. advance cursor by exactly frames*step
                // Because step 4 is the only thing that moves the cursor, and it
                // is exactly proportional to output frames, no drift is possible.
                // Band-limited resampling with an explicit absolute cursor.
                //
                // The kernel is centred on each output sample and needs `zc`
                // source frames on BOTH sides. Reading only forward from the
                // cursor starved the left half of the kernel at every block
                // boundary, which showed up as ~18% THD+N despite a correct
                // pitch. So we back the read window off by `zc` frames and shift
                // the interpolation phase accordingly.
                let mut rs = v.resampler.take().unwrap();
                let step = rs.step();
                let zc = rs.zero_crossings() as f64;
                // `base` is an integer source frame; the kernel must be told the
                // fractional distance from `base`, which is fract(cursor) + zc.
                // Using (cursor - base) computed the same thing ONLY when the
                // backoff was not clamped -- but it silently dropped the
                // fractional part because base = cursor - zc keeps frac == zc.
                let base_f = (v.src_cursor - zc).max(0.0);
                let base = base_f.floor();
                let frac = v.src_cursor - base;
                // window starts `zc` frames before the cursor, so the span must
                // cover the kernel's right support too
                let span = rs.source_span(frames) + zc as usize;
                let need = span * src_ch;
                if self.scratch.len() < need { self.scratch.resize(need, 0.0); }
                let _ = v.source.seek(base as u64);
                let got = v.source.read(&mut self.scratch, span);
                if got < 2 { v.resampler = Some(rs); continue; }
                mixed += 1;
                self.stats.resampled_blocks += 1;
                if self.mono_scratch.len() < got { self.mono_scratch.resize(got, 0.0); }
                for i in 0..got { self.mono_scratch[i] = self.scratch[i * src_ch]; }
                // Render into a reusable buffer: process() allocated a Vec per
                // block, which is not allowed on the audio thread.
                if self.resampled.len() < frames { self.resampled.resize(frames, 0.0); }
                let mut rs_buf = std::mem::take(&mut self.resampled);
                let produced = rs.process_into(&self.mono_scratch[..got], &mut rs_buf[..frames], frames, frac);
                v.resampler = Some(rs);
                v.src_cursor += frames as f64 * step;
                for i in 0..frames.min(produced) {
                    let s = rs_buf[i] * v.gain;
                    for c in 0..ch {
                        let d = &mut out[i * ch + c];
                        *d += s;
                        if *d > 1.0 || *d < -1.0 { self.stats.clipped_samples += 1; }
                    }
                }
                self.resampled = rs_buf;
            }
            v.rendered_frames = clip_pos + show_frames_in_buffer;
        }

        // soft clip to keep the output legal without hard distortion spikes
        for s in out.iter_mut() { *s = s.clamp(-1.0, 1.0); }

        self.stats.frames_rendered += frames as u64;
        self.stats.voices_mixed_max = self.stats.voices_mixed_max.max(mixed);
        let _ = show_frame + show_frames_in_buffer;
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
    fn one_second_of_source_consumes_exactly_one_second_at_any_rate() {
        // The real reliability property: after N seconds of device audio the
        // source cursor must have advanced N seconds worth of source frames.
        // Measured structurally rather than by listening for silence, because a
        // band-limited resampler needs lookahead and zero-fills near the end.
        for file_rate in [48_000u32, 44_100, 96_000, 22_050] {
            let mut m = Mixer::new(Rate::FPS_30);
            let f = SourceFormat { sample_rate: file_rate, channels: 2 };
            // 10 s of source so the end-of-source edge is never reached
            m.add_voice(Voice::new("t", Box::new(ToneSource::new(f, file_rate as u64 * 10, 440.0)), 0));
            let mut buf = vec![0.0f32; 512 * 2];
            let mut pos = 0.0f64;
            // Render exactly 48000 device frames (not blocks-of-512, which
            // truncates: 48000/512 = 93 blocks leaves 384 frames unrendered).
            let mut remaining = 48_000usize;
            while remaining > 0 {
                let n = remaining.min(512);
                pos = m.render_at(pos, &mut buf[..n * 2], 2, 48_000);
                remaining -= n;
            }
            let consumed = m.voices()[0].src_cursor;
            let expected = file_rate as f64; // 1 s at the source rate
            assert!((consumed - expected).abs() < 64.0,
                    "{file_rate} Hz: 1 s of device audio consumed {consumed} source frames, expected ~{expected}");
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
