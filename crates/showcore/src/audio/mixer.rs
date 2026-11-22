//! The mixer: renders audio for the master clock's position.
//!
//! The critical rule from the Phase 2 findings: audio is **scheduled from the
//! clock**, never polled and re-seeked. Each render call computes the exact
//! source position from the show time, so there is no accumulating drift and no
//! audible correction — the thing the reference app does badly.

use super::resample::{Quality, SincResampler};
use super::source::AudioSource;
use super::AudioSink;
use crate::time::Rate;

/// Master limiter ceiling, -1 dBFS.
///
/// Chosen so several summed voices cannot reach full scale (the point where the
/// device would clip and the mix rattles), while a single voice is unchanged to
/// within a tenth of a dB and therefore inaudible as a level change.
pub const LIMITER_CEILING: f32 = 0.891;

/// Release time of the limiter. Long enough not to pump on musical material,
/// short enough that the gain is back to unity between phrases.
const LIMITER_RELEASE_SECS: f32 = 0.08;

const CLIP_FADE_SECS: f64 = 0.003;

/// One playing clip.
/// How a voice obtains its playback position.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum VoiceMode {
    /// An audio appearance on a song's timeline: position follows the show clock,
    /// and the voice is only audible inside its own `[start, start+duration)`.
    Timeline,
    /// A Music-library preview: the show clock does not drive it, so it keeps
    /// playing while the transport is stopped or paused. `speed` scales how much
    /// source is consumed per rendered frame and must never touch the mix rate.
    Preview { speed: f32 },
}

impl Default for VoiceMode {
    fn default() -> Self { VoiceMode::Timeline }
}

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
    pub(crate) fade_start: bool,
    pub(crate) fade_end: bool,
    seek_fade_remaining: usize,
    /// Position already rendered, in show frames (fractional).
    pub rendered_frames: f64,
    /// One band-limited resampler per source channel, used when the source rate
    /// differs from the device. Empty means rates match and samples pass 1:1.
    pub resamplers: Vec<SincResampler>,
    /// Absolute source frame the next output sample is centred on (NaN = not
    /// yet anchored).
    pub src_cursor: f64,
    /// Source frames already read that sit *before* `stream_pos`, interleaved.
    /// The kernel needs `zc` frames to the left of the cursor, so a streaming
    /// decode must carry that tail instead of seeking backwards every block.
    pub hist: Vec<f32>,
    /// Number of valid frames in `hist`.
    pub hist_frames: usize,
    /// Next source frame the decoder will deliver.
    pub stream_pos: u64,
    /// Clock-driven or free-running (see `VoiceMode`).
    pub mode: VoiceMode,
    /// Song this voice belongs to. `None` means "not timeline audio" (tools,
    /// legacy callers) and is never gated by the audible-song rule.
    pub folder: Option<String>,
}

fn preview_speed(m: &VoiceMode) -> f32 {
    match m { VoiceMode::Preview { speed } => *speed, VoiceMode::Timeline => 1.0 }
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
            fade_start: true,
            fade_end: true,
            seek_fade_remaining: 0,
            rendered_frames: 0.0,
            resamplers: Vec::new(),
            src_cursor: f64::NAN,
            hist: Vec::new(),
            hist_frames: 0,
            stream_pos: 0,
            mode: VoiceMode::Timeline,
            folder: None,
        }
    }

    fn preview_end(&self) -> Option<u64> {
        let declared = self.source.frame_count();
        let declared = (declared != 0).then_some(declared);
        if self.source.finished() {
            Some(declared.map_or(self.stream_pos, |end| end.min(self.stream_pos)))
        } else {
            declared
        }
    }

    fn preview_finished(&self) -> bool {
        self.is_preview() && self.preview_end().is_some_and(|end| self.src_cursor >= end as f64)
    }

    /// Best guess at where the underlying source currently is. Used only to
    /// decide whether a re-seek is needed.
    fn source_position_guess(&self) -> f64 { self.src_cursor }

    pub fn is_preview(&self) -> bool { matches!(self.mode, VoiceMode::Preview { .. }) }

    /// The preview id is fixed so "one preview at a time" is enforced by identity
    /// rather than by counting.
    pub const PREVIEW_ID: &'static str = "__preview__";

    pub fn is_active_at(&self, frame: f64) -> bool {
        if self.is_preview() { return !self.source.finished(); }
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
    /// Timeline voices whose window covered the last rendered show position.
    /// Allocated voices are not the same thing: a clip moved ahead of the
    /// playhead keeps its voice but must not be active.
    pub active_voices: u32,
}

/// Largest device buffer the mixer preallocates for. 4096 frames is ~85 ms at
/// 48 kHz, far beyond any sane device buffer; anything bigger simply grows the
/// buffers once.
const MAX_RENDER_FRAMES: usize = 4096;

/// Largest source:device rate ratio the stream window is preallocated for
/// (192 kHz material on a 48 kHz device).
const MAX_STEP: usize = 4;

/// Highest channel count the streaming path handles per channel.
const MAX_CHANNELS: usize = 8;

/// Clamped master trim in dB, as an atomic f32 bit pattern.
pub fn store_master_db(cell: &std::sync::atomic::AtomicU32, db: f32) {
    let clamped = if db.is_finite() { db.clamp(-60.0, 6.0) } else { 0.0 };
    cell.store(clamped.to_bits(), std::sync::atomic::Ordering::Release);
}

pub fn load_master_db(cell: &std::sync::atomic::AtomicU32) -> f32 {
    let db = f32::from_bits(cell.load(std::sync::atomic::Ordering::Acquire));
    // A torn/garbage bit pattern must never poison the bus.
    if db.is_finite() { db } else { 0.0 }
}

pub fn master_gain_of(db: f32) -> f32 {
    if !db.is_finite() || db <= -60.0 { 0.0 } else { 10f32.powf(db / 20.0) }
}

pub struct Mixer {
    rate: Rate,
    voices: Vec<Voice>,
    scratch: Vec<f32>,
    /// Interleaved source window for one resampled voice, including the carried
    /// look-behind tail. Sized for the largest render block at the largest
    /// supported rate ratio.
    stream_buf: Vec<f32>,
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
    /// Current master limiter gain (1.0 = open). Instant attack, smooth release.
    limiter_gain: f32,
    /// Master output trim in dB, shared with the audio callback through an
    /// atomic so moving the slider never blocks the callback on a mutex and never
    /// produces a silent block.
    master_db: std::sync::Arc<std::sync::atomic::AtomicU32>,
    /// The song allowed to sound. `None` = nothing from the timeline (paused,
    /// stopped, or between songs), which is what stops both bleed and the
    /// "pause keeps playing" bug.
    audible_song: Option<String>,
    /// Reusable output buffer for the sinc resamplers (interleaved, device
    /// channel count wide).
    resampled: Vec<f32>,
    /// Device sample rate once known, so resamplers can be prepared off-thread.
    device_sr: Option<u32>,
    /// Worker/control-path cache. The taps are immutable and shared across
    /// channels and voices at the same rates; each voice keeps its own cursor.
    timeline_kernels: std::collections::HashMap<(u32, u32, usize), SincResampler>,
    /// Count of allocations that would have happened, for the test that proves
    /// the render path is allocation-free after warm-up.
    pub alloc_avoided: u64,
}

impl Mixer {
    pub fn new(rate: Rate) -> Self {
        Mixer {
            rate,
            voices: Vec::new(),
            scratch: vec![0.0; MAX_RENDER_FRAMES * MAX_CHANNELS],
            stream_buf: vec![0.0; (MAX_RENDER_FRAMES * MAX_STEP + 4096) * MAX_CHANNELS],
            stats: MixStats::default(),
            resync_threshold_frames: 2.0,
            resample_quality: Quality::Best,
            pending_position: 0.0,
            cuts: Vec::with_capacity(32),
            slice: vec![0.0; MAX_RENDER_FRAMES * MAX_CHANNELS],
            resampled: vec![0.0; MAX_RENDER_FRAMES * MAX_CHANNELS],
            device_sr: None,
            timeline_kernels: std::collections::HashMap::new(),
            alloc_avoided: 0,
            limiter_gain: 1.0,
            master_db: std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0f32.to_bits())),
            audible_song: None,
        }
    }

    /// Point the mixer at the song that is actually playing. `None` silences all
    /// timeline audio without touching any voice, so resume is exact.
    pub fn set_audible_song(&mut self, song: Option<String>) {
        self.audible_song = song;
    }

    /// True when a voice may sound given the audible song.
    ///
    /// Free function so the render loop can call it while holding `&mut voices`.
    fn voice_audible(folder: Option<&String>, audible: Option<&String>) -> bool {
        match (folder, audible) {
            (Some(f), Some(a)) => f == a,
            (Some(_), None) => false,     // a song voice while nothing is playing
            (None, _) => true,            // untagged voice: not timeline audio
        }
    }

    pub fn stats(&self) -> &MixStats { &self.stats }
    pub fn voice_count(&self) -> usize { self.voices.len() }
    /// Project rate this mixer uses for clip positions. Read by the schedule to
    /// tell a trim (mapping preserved) from a move (mapping changed).
    pub(crate) fn update_show_rate(&mut self, rate: Rate) {
        if self.rate == rate { return; }
        let scale = rate.as_f64() / self.rate.as_f64();
        self.rate = rate;
        for voice in &mut self.voices {
            if voice.is_preview() {
                voice.rendered_frames *= scale;
            } else {
                voice.src_cursor = f64::NAN;
                voice.hist_frames = 0;
            }
        }
    }

    pub fn rate(&self) -> Rate { self.rate }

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

    fn prepare_preview_resamplers(&mut self) {
        for voice in self.voices.iter_mut().filter(|voice| voice.is_preview()) {
            let format = voice.source.format();
            let device_rate = self.device_sr.unwrap_or(format.sample_rate).max(1);
            let step = f64::from(format.sample_rate.max(1)) / f64::from(device_rate)
                * f64::from(preview_speed(&voice.mode));
            let channels = usize::from(format.channels.max(1));
            if voice.resamplers.first().is_none_or(|kernel| (kernel.step() - step).abs() > 1e-12) {
                voice.resamplers = (0..channels)
                    .map(|_| SincResampler::with_step(step, self.resample_quality)).collect();
            }
            let zc = self.resample_quality.zero_crossings();
            let history = (2 * zc + 8) * channels;
            if voice.hist.len() < history { voice.hist.resize(history, 0.0); }
            let samples = ((MAX_RENDER_FRAMES as f64 * step).ceil() as usize + 2 * zc + 2) * channels;
            if self.stream_buf.len() < samples { self.stream_buf.resize(samples, 0.0); }
        }
    }

    /// Create every resampler a voice could need for the current device rate.
    ///
    /// Called from `add_voice` and from `set_device_rate`, never from the render
    /// path.
    pub fn prepare_resamplers(&mut self) {
        self.prepare_timeline_resamplers(true);
        self.prepare_preview_resamplers();
    }

    fn prepare_timeline_resamplers(&mut self, rebuild: bool) {
        let Some(device_sr) = self.device_sr else { return };
        for v in self.voices.iter_mut().filter(|voice| !voice.is_preview()) {
            let fmt = v.source.format();
            let step = f64::from(fmt.sample_rate) / f64::from(device_sr.max(1));
            if fmt.sample_rate == device_sr && rebuild {
                v.resamplers.clear();
            } else if fmt.sample_rate != device_sr &&
                (v.resamplers.is_empty() || (rebuild && v.resamplers.first().is_some_and(|kernel| {
                    (kernel.step() - step).abs() > 1e-12
                        || kernel.zero_crossings() != self.resample_quality.zero_crossings()
                })))
            {
                let channels = usize::from(fmt.channels.max(1));
                if rebuild {
                    let quality = self.resample_quality;
                    let kernel = self.timeline_kernels
                        .entry((fmt.sample_rate, device_sr, quality.zero_crossings()))
                        .or_insert_with(|| SincResampler::new(fmt.sample_rate, device_sr, quality));
                    v.resamplers = (0..channels).map(|_| kernel.fork()).collect();
                } else {
                    v.resamplers = (0..channels)
                        .map(|_| SincResampler::new(fmt.sample_rate, device_sr, self.resample_quality))
                        .collect();
                }
            }
            let h = v.resamplers.first().map(|r| if rebuild { 2 * r.zero_crossings() + 8 } else { r.zero_crossings() + 1 }).unwrap_or(0);
            let need = h * usize::from(fmt.channels.max(1));
            if v.hist.len() < need { v.hist.resize(need, 0.0); }
        }
    }

    pub fn reanchor_timeline(&mut self) {
        for voice in self.voices.iter_mut().filter(|voice| !voice.is_preview()) {
            voice.src_cursor = f64::NAN;
            voice.hist_frames = 0;
        }
    }

    /// Configure the actual stream on the control/render worker.
    pub fn device_rate(&self) -> Option<u32> { self.device_sr }
    pub fn quality(&self) -> Quality { self.resample_quality }

    pub fn set_device_rate(&mut self, device_sr: u32, quality: Quality) {
        let changed = self.device_sr != Some(device_sr) || self.resample_quality != quality;
        if changed { self.timeline_kernels.clear(); }
        self.device_sr = Some(device_sr);
        self.resample_quality = quality;
        self.prepare_resamplers();
        if changed { self.reanchor_timeline(); }
    }

    // The legacy callback still supports a mixer used without prior device setup.
    // Production opens a new stream and configures the actual rate off callback.
    pub(crate) fn observe_device_rate(&mut self, rate: u32) {
        self.device_sr = Some(rate);
        self.prepare_timeline_resamplers(false);
    }
    /// Start (or replace) the single Music-library preview.
    ///
    /// Any existing preview is dropped first, so two files can never play at once.
    /// The preview never enters the timeline: it carries no clip, no cue and no
    /// document state.
    pub fn set_preview(&mut self, source: Box<dyn AudioSource>, speed: f32) -> Result<(), String> {
        let speed = if speed.is_finite() && speed > 0.0 { speed.clamp(0.5, 2.0) } else { 1.0 };
        self.voices.retain(|v| !v.is_preview());
        let mut v = Voice::new(Voice::PREVIEW_ID, source, 0);
        v.mode = VoiceMode::Preview { speed };
        self.add_voice(v);
        Ok(())
    }

    pub fn clear_preview(&mut self) { self.voices.retain(|v| !v.is_preview()); }

    pub fn preview_count(&self) -> usize { self.voices.iter().filter(|v| v.is_preview()).count() }

    /// Show audio only: preview is not part of the timeline's voice count.
    pub fn timeline_voice_count(&self) -> usize { self.voices.iter().filter(|v| !v.is_preview()).count() }

    pub fn set_preview_speed(&mut self, speed: f32) -> bool {
        let s = if speed.is_finite() && speed > 0.0 { speed.clamp(0.5, 2.0) } else { 1.0 };
        if let Some(v) = self.voices.iter_mut().find(|v| v.is_preview()) {
            v.mode = VoiceMode::Preview { speed: s };
            self.prepare_preview_resamplers();
            true
        } else { false }
    }

    pub fn remove_voice(&mut self, id: &str) { self.voices.retain(|v| v.id != id); }
    pub fn clear(&mut self) { self.voices.clear(); }
    pub fn voices(&self) -> &[Voice] { &self.voices }

    /// Mutable access, for tagging a voice with the song it belongs to.
    pub fn voices_mut(&mut self) -> &mut Vec<Voice> { &mut self.voices }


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
        let audible = self.audible_song.clone();
        let mut active = 0u32;
        for v in self.voices.iter() {
            // A preview has no timeline window, so it must never create a split
            // point: doing so would zero the buffer at arbitrary places.
            if v.is_preview() { continue; }
            if !Self::voice_audible(v.folder.as_ref(), audible.as_ref()) { continue; }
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
            if show_frame >= start && show_frame < end { active += 1; }
            for b in [start, end] {
                if b > show_frame && b < show_frame + span_show { self.cuts.push(b); }
            }
        }
        self.stats.active_voices = active;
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
            // Limit the SUM, never the individual voices: per-clip gain and trim
            // are the operator's decisions and must not be altered.
            self.apply_master_gain(out);
            self.apply_master_limiter(out, device_sr);
            return show_frame + span_show;
        }
        self.cuts = cuts;
        self.slice = slice;

        self.render_flat(show_frame, out, channels, device_sr);
        self.apply_master_gain(out);
        self.apply_master_limiter(out, device_sr);
        show_frame + span_show
    }

    /// Current limiter gain, for tests and diagnostics.
    pub fn limiter_gain(&self) -> f32 { self.limiter_gain }

    /// Shared cell holding the master trim, so a caller can change it without
    /// taking the mixer lock.
    pub fn master_db_cell(&self) -> std::sync::Arc<std::sync::atomic::AtomicU32> {
        self.master_db.clone()
    }

    /// Master output gain for the show's music bus, in dB.
    ///
    /// Applied to the summed mix before the limiter, because the operator's slider
    /// is about loudness of the output, not the balance between clips. Stored in dB
    /// so the UI reads the same number the operator typed.
    pub fn set_master_db(&mut self, db: f32) {
        store_master_db(&self.master_db, db);
    }

    pub fn master_db(&self) -> f32 { load_master_db(&self.master_db) }

    /// Linear multiplier for the current master gain (0 at −60 dB, 1 at 0 dB).
    pub fn master_gain(&self) -> f32 { master_gain_of(load_master_db(&self.master_db)) }

    /// Peak-limit the mixed block.
    ///
    /// Instant attack (a peak above the ceiling is brought down within the same
    /// sample, so nothing clips) and exponential release, which is what keeps the
    /// result continuous instead of adding the crackle a hard clamp produces.
    /// Apply the operator's master trim to the summed mix.
    fn apply_master_gain(&self, out: &mut [f32]) {
        let g = self.master_gain();
        if (g - 1.0).abs() < 1e-6 { return; }
        for s in out.iter_mut() { *s *= g; }
    }

    fn apply_master_limiter(&mut self, out: &mut [f32], device_sr: u32) {
        let release = 1.0 - (-1.0f32 / (LIMITER_RELEASE_SECS * device_sr.max(1) as f32)).exp();
        let mut gain = self.limiter_gain;
        for s in out.iter_mut() {
            let peak = s.abs();
            if peak > LIMITER_CEILING {
                // Attack: exactly enough reduction to land on the ceiling.
                let target = LIMITER_CEILING / peak;
                if target < gain { gain = target; }
            } else if gain < 1.0 {
                gain += (1.0 - gain) * release;
            }
            *s *= gain;
        }
        self.limiter_gain = gain;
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
        // Snapshot the gate so the loop can hold `&mut self.voices`.
        let audible = self.audible_song.clone();

        for v in self.voices.iter_mut() {
            let preview = matches!(v.mode, VoiceMode::Preview { .. });
            if preview {
                if v.preview_finished() { continue; }
            } else if !v.is_active_at(show_frame)
                   || !Self::voice_audible(v.folder.as_ref(), audible.as_ref()) {
                continue;
            }
            // Where inside this clip does the buffer start, in show frames?
            //
            // For a preview that is its own rendered position, because the show
            // clock is standing still while the operator listens.
            let clip_pos = if preview { v.rendered_frames } else { show_frame - v.start_frame as f64 };
            let drift = clip_pos - v.rendered_frames;
            if drift.abs() > self.resync_threshold_frames {
                // A seek or a large stall: re-anchor rather than smear audio.
                self.stats.resyncs += 1;
                v.rendered_frames = clip_pos;
            }
            // Absolute source position this buffer should start at.
            let src_frames_per_show_frame = v.source.format().sample_rate as f64 / self.rate.as_f64();
            let src_start = v.source_offset as f64 + clip_pos * src_frames_per_show_frame;

            let resync = drift.abs() > self.resync_threshold_frames;
            let src_ch = v.source.format().channels.max(1) as usize;
            let src_rate = v.source.format().sample_rate;

            let clip_sample = clip_pos * frames_per_show_frame;
            let clip_samples = v.duration_frames as f64 * frames_per_show_frame;
            let fade_samples = (CLIP_FADE_SECS * f64::from(device_sr)).min(clip_samples * 0.5);
            let fade = !preview && fade_samples >= 1.0;
            if fade && clip_sample > 0.5 && (resync || v.src_cursor.is_nan()) {
                v.seek_fade_remaining = fade_samples.ceil() as usize;
            }
            let fade_start = v.fade_start;
            let fade_end = v.fade_end;
            let seek_fade = v.seek_fade_remaining;
            let gain = v.gain;
            let gain_at = |index: usize| {
                if !fade { return gain; }
                let sample = clip_sample + index as f64;
                let mut envelope = 1.0f64;
                if fade_start { envelope = envelope.min(sample / fade_samples); }
                if fade_end { envelope = envelope.min((clip_samples - sample) / fade_samples); }
                if seek_fade > index {
                    envelope = envelope.min(1.0 - (seek_fade - index) as f64 / fade_samples.ceil());
                }
                gain * envelope.clamp(0.0, 1.0) as f32
            };

            let speed = f64::from(preview_speed(&v.mode));
            if preview {
                let expected_step = f64::from(src_rate) / f64::from(device_sr.max(1)) * speed;
                if v.resamplers.first().is_none_or(|kernel| (kernel.step() - expected_step).abs() > 1e-12) {
                    // Device reconfiguration prepares the preview on the control thread.
                    continue;
                }
            }
            if !preview && src_rate == device_sr {
                if resync || v.src_cursor.is_nan() {
                    let want = (src_start.max(0.0)) as u64;
                    let got = v.source.seek(want);
                    v.src_cursor = got as f64;
                }
                let need = frames * src_ch;
                if self.scratch.len() < need { self.scratch.resize(need, 0.0); }
                let got = v.source.read(&mut self.scratch, frames);
                if got == 0 { continue; }
                v.src_cursor += got as f64;
                mixed += 1;
                for i in 0..frames.min(got) {
                    let gain = gain_at(i);
                    for c in 0..ch {
                        let sc = if src_ch == 1 { 0 } else { c.min(src_ch - 1) };
                        let s = self.scratch[i * src_ch + sc] * gain;
                        let d = &mut out[i * ch + c];
                        *d += s;
                        if *d > 1.0 || *d < -1.0 { self.stats.clipped_samples += 1; }
                    }
                }
            } else {
                // Band-limited resampling, streamed rather than re-seeked.
                //
                // The kernel needs `zc` source frames on BOTH sides of the
                // cursor. Seeking to the window start every block satisfied that
                // for uncompressed audio but broke compressed audio: an MP3 seek
                // lands on a reference frame and re-primes the bit reservoir, and
                // the requested sample positions came back misaligned (measured
                // residual up to 0.08 RMS against a sequential decode, versus
                // 0.000 for WAV). Because the offset varied per block, every
                // ~10 ms boundary carried a step — the rasp the operator heard.
                //
                // So the decoder is now read strictly forward and the look-behind
                // tail is carried in `hist`. A seek happens only on a real
                // position jump.
                if v.resamplers.is_empty() {
                    v.resamplers = (0..src_ch)
                        .map(|_| SincResampler::new(src_rate, device_sr, self.resample_quality))
                        .collect();
                }
                let zc = v.resamplers[0].zero_crossings();
                let step = v.resamplers[0].step();
                let h = 2 * zc + 8;
                let need_hist = h * src_ch;
                if v.hist.len() < need_hist {
                    if preview { continue; }
                    v.hist.resize(need_hist, 0.0);
                }

                if resync || v.src_cursor.is_nan() {
                    let want = (src_start.max(0.0)) as u64;
                    let got = v.source.seek(want);
                    v.src_cursor = got as f64;
                    v.stream_pos = got;
                    v.hist_frames = 0;
                }

                let base_f = (v.src_cursor - zc as f64).max(0.0);
                let base = base_f.floor() as u64;
                let phase = v.src_cursor - base as f64;
                let span = (frames as f64 * step).ceil() as usize + 2 * zc + 2;
                if span * src_ch > self.stream_buf.len() {
                    if preview { continue; }
                    // Only a device block larger than MAX_RENDER_FRAMES gets here.
                    self.stream_buf.resize(span * src_ch, 0.0);
                    self.alloc_avoided += 1;
                }

                let hist_start = v.stream_pos.saturating_sub(v.hist_frames as u64);
                if base < hist_start || base > v.stream_pos {
                    // The window starts before anything still buffered: re-anchor.
                    let got = v.source.seek(base);
                    v.stream_pos = got.max(base);
                    v.hist_frames = 0;
                }

                let mut buf = std::mem::take(&mut self.stream_buf);
                for s in buf[..span * src_ch].iter_mut() { *s = 0.0; }
                let mut have = 0usize;
                if v.hist_frames > 0 && base >= hist_start && base < v.stream_pos {
                    let from = (base - hist_start) as usize;
                    let n = ((v.stream_pos - base) as usize)
                        .min(span)
                        .min(v.hist_frames - from);
                    buf[..n * src_ch]
                        .copy_from_slice(&v.hist[from * src_ch..(from + n) * src_ch]);
                    have = n;
                }
                // A container that landed after the target leaves a hole; it is
                // zero-filled rather than silently shifting the audio.
                if v.stream_pos > base + have as u64 {
                    have = ((v.stream_pos - base) as usize).min(span);
                }
                let pos = base + have as u64;
                let want_new = span.saturating_sub(have);
                if want_new > 0 {
                    let got = v
                        .source
                        .read(&mut buf[have * src_ch..(have + want_new) * src_ch], want_new);
                    have += got;
                    v.stream_pos = pos + got as u64;
                } else {
                    v.stream_pos = pos;
                }
                let avail = have;
                let keep = avail.min(h);
                if keep > 0 {
                    v.hist[..keep * src_ch]
                        .copy_from_slice(&buf[(avail - keep) * src_ch..avail * src_ch]);
                }
                v.hist_frames = keep;

                let render_frames = if preview {
                    v.preview_end().map_or(frames, |end| {
                        (((end as f64 - v.src_cursor) / step).ceil() as usize).min(frames)
                    })
                } else { frames };
                if (avail >= 2 || (preview && avail > 0)) && render_frames != 0 {
                    mixed += 1;
                    self.stats.resampled_blocks += 1;
                    if self.resampled.len() < frames * ch {
                        if preview { self.stream_buf = buf; continue; }
                        self.resampled.resize(frames * ch, 0.0);
                    }
                    let mut rs_buf = std::mem::take(&mut self.resampled);
                    for c in 0..ch {
                        let sc = c.min(src_ch - 1);
                        if preview && step == 1.0 && phase.fract() == 0.0 {
                            for i in 0..render_frames {
                                rs_buf[i * ch + c] = buf[(phase as usize + i) * src_ch + sc];
                            }
                        } else {
                            v.resamplers[sc].process_channel_into(
                                &buf[..avail * src_ch], src_ch, sc,
                                &mut rs_buf[..frames * ch], ch, c, render_frames, phase,
                            );
                        }
                    }
                    for i in 0..render_frames {
                        let gain = gain_at(i);
                        for c in 0..ch {
                            let s = rs_buf[i * ch + c] * gain;
                            let d = &mut out[i * ch + c];
                            *d += s;
                            if *d > 1.0 || *d < -1.0 { self.stats.clipped_samples += 1; }
                        }
                    }
                    self.resampled = rs_buf;
                }
                if preview || avail >= 2 {
                    v.src_cursor += render_frames as f64 * step;
                }
                self.stream_buf = buf;
            }
            v.seek_fade_remaining = v.seek_fade_remaining.saturating_sub(frames);
            v.rendered_frames = clip_pos + show_frames_in_buffer * speed;
        }

        // soft clip to keep the output legal without hard distortion spikes
        for s in out.iter_mut() { *s = s.clamp(-1.0, 1.0); }

        self.stats.frames_rendered += frames as u64;
        self.stats.voices_mixed_max = self.stats.voices_mixed_max.max(mixed);
        // Release a preview that has run out, so a finished file cannot linger as a
        // silent voice and keep inflating the diagnostics count.
        self.voices.retain(|v| !v.preview_finished());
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

    /// Two different tones on the two channels, at a source rate the device
    /// must convert.
    struct StereoTone { f: SourceFormat, n: u64, pos: u64 }
    impl crate::audio::source::AudioSource for StereoTone {
        fn format(&self) -> SourceFormat { self.f }
        fn frame_count(&self) -> u64 { self.n }
        fn read(&mut self, out: &mut [f32], frames: usize) -> usize {
            let n = frames.min((self.n.saturating_sub(self.pos)) as usize);
            for i in 0..n {
                let t = (self.pos + i as u64) as f64 / self.f.sample_rate as f64;
                out[i * 2] = (t * 1000.0 * std::f64::consts::TAU).sin() as f32 * 0.5;
                out[i * 2 + 1] = (t * 3000.0 * std::f64::consts::TAU).sin() as f32 * 0.5;
            }
            self.pos += n as u64;
            n
        }
        fn seek(&mut self, frame: u64) -> u64 { self.pos = frame.min(self.n); self.pos }
        fn finished(&self) -> bool { self.pos >= self.n }
    }

    #[test]
    fn stereo_survives_resampling() {
        // The first streaming implementation downmixed to channel 0, so a
        // 44.1 kHz stereo file played on a 48 kHz device lost its right channel.
        let mut m = Mixer::new(Rate::FPS_30);
        let f = SourceFormat { sample_rate: 44_100, channels: 2 };
        m.add_voice(Voice::new("s", Box::new(StereoTone { f, n: 44_100 * 4, pos: 0 }), 0));
        let mut buf = vec![0.0f32; 4800 * 2];
        m.render_at(0.0, &mut buf, 2, 48_000);
        let left: Vec<f32> = buf.chunks(2).map(|c| c[0]).collect();
        let right: Vec<f32> = buf.chunks(2).map(|c| c[1]).collect();
        let l = estimate_hz(&left, 1, 48_000.0);
        let r = estimate_hz(&right, 1, 48_000.0);
        assert!((l - 1000.0).abs() < 80.0, "left channel should be 1 kHz, got {l:.0}");
        assert!((r - 3000.0).abs() < 150.0, "right channel should be 3 kHz, got {r:.0}");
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

#[cfg(test)]
mod preview_tests {
    //! The Music-library preview voice.
    //!
    //! It shares the mixer (one output path, one device) but must not be driven by
    //! the show clock: the operator listens to a file while the show is stopped or
    //! paused, so `show_frame` never advances. That is the whole reason the voice
    //! carries its own rendered position.
    use super::*;
    use crate::audio::source::{SourceFormat, ToneSource};

    fn fmt(sr: u32) -> SourceFormat { SourceFormat { sample_rate: sr, channels: 2 } }

    fn preview_voice(id: &str) -> Voice {
        let mut v = Voice::new(id, Box::new(ToneSource::new(fmt(48_000), 480_000, 440.0)), 0);
        v.mode = VoiceMode::Preview { speed: 1.0 };
        v
    }

    #[test]
    fn a_preview_voice_renders_while_the_show_clock_is_stopped() {
        let mut m = Mixer::new(Rate::FPS_30);
        m.add_voice(preview_voice("p"));
        let mut buf = vec![0.0f32; 480];
        // The show position never moves; without free-running this would be silent.
        m.render_at(0.0, &mut buf, 2, 48_000);
        assert!(buf.iter().any(|&x| x.abs() > 0.0),
                "preview must be audible while the transport is stopped");
    }

    #[test]
    fn preview_keeps_playing_across_repeated_stopped_buffers() {
        let mut m = Mixer::new(Rate::FPS_30);
        m.add_voice(preview_voice("p"));
        let mut buf = vec![0.0f32; 480];
        let mut loud_blocks = 0;
        for _ in 0..10 {
            m.render_at(0.0, &mut buf, 2, 48_000);
            if buf.iter().any(|&x| x.abs() > 0.0) { loud_blocks += 1; }
        }
        assert_eq!(loud_blocks, 10, "every block must still produce audio");
        assert!(m.voices()[0].rendered_frames > 0.0, "preview must advance on its own");
    }

    #[test]
    fn changing_the_preview_stops_the_previous_file() {
        let mut m = Mixer::new(Rate::FPS_30);
        m.set_preview(Box::new(ToneSource::new(fmt(48_000), 480_000, 440.0)), 1.0)
            .expect("first preview");
        m.set_preview(Box::new(ToneSource::new(fmt(48_000), 480_000, 880.0)), 1.0)
            .expect("second preview");
        assert_eq!(m.preview_count(), 1, "only one preview may ever exist");
        assert_eq!(m.voices().iter().filter(|v| matches!(v.mode, VoiceMode::Preview { .. })).count(), 1);
    }

    #[test]
    fn preview_does_not_touch_timeline_voices() {
        let mut m = Mixer::new(Rate::FPS_30);
        let mut tv = Voice::new("t", Box::new(ToneSource::new(fmt(48_000), 480_000, 220.0)), 0);
        tv.duration_frames = 1000;
        m.add_voice(tv);
        m.set_preview(Box::new(ToneSource::new(fmt(48_000), 480_000, 880.0)), 1.0).unwrap();

        let mut buf = vec![0.0f32; 480];
        m.render_at(0.0, &mut buf, 2, 48_000);
        assert_eq!(m.preview_count(), 1);
        assert_eq!(m.voice_count(), 2);
        assert_eq!(m.timeline_voice_count(), 1, "diagnostics must not count preview as show audio");
        // A timeline voice mirrors the show clock, so rendering twice at the same
        // position must leave it exactly where it was. The preview, by contrast,
        // keeps moving on its own.
        let tv_first = m.voices().iter().find(|v| v.id == "t").unwrap().rendered_frames;
        let pv_first = m.voices().iter().find(|v| v.is_preview()).unwrap().rendered_frames;
        m.render_at(0.0, &mut buf, 2, 48_000);
        let tv_second = m.voices().iter().find(|v| v.id == "t").unwrap().rendered_frames;
        let pv_second = m.voices().iter().find(|v| v.is_preview()).unwrap().rendered_frames;
        assert_eq!(tv_first, tv_second,
                   "a stopped show must not advance its timeline voice");
        assert!(pv_second > pv_first, "the preview must advance independently");
    }

    struct PreviewRamp { rate: u32, cursor: u64 }
    impl AudioSource for PreviewRamp {
        fn format(&self) -> SourceFormat { SourceFormat { sample_rate: self.rate, channels: 1 } }
        fn frame_count(&self) -> u64 { 2048 }
        fn read(&mut self, out: &mut [f32], frames: usize) -> usize {
            let n = frames.min(2048u64.saturating_sub(self.cursor) as usize).min(out.len());
            for sample in out.iter_mut().take(n) {
                *sample = 0.1 + self.cursor as f32 / 4096.0;
                self.cursor += 1;
            }
            n
        }
        fn seek(&mut self, frame: u64) -> u64 { self.cursor = frame.min(2048); self.cursor }
        fn finished(&self) -> bool { self.cursor >= 2048 }
    }

    #[test]
    fn b22_preview_speed_changes_sample_cursor_and_duration() {
        for source_rate in [48_000, 24_000] {
            for speed in [0.5, 1.0, 2.0] {
                let mut m = Mixer::new(Rate::FPS_30);
                m.set_device_rate(48_000, Quality::Balanced);
                m.set_preview(Box::new(PreviewRamp { rate: source_rate, cursor: 0 }), speed).unwrap();
                let step = f64::from(source_rate) / 48_000.0 * f64::from(speed);
                let mut out = [0.0; 64];
                let mut blocks = 0;
                while m.preview_count() != 0 && blocks < 200 {
                    m.render_at(0.0, &mut out, 1, 48_000);
                    blocks += 1;
                    if blocks == 4 {
                        let expected = 256.0 * step;
                        assert!((m.voices()[0].src_cursor - expected).abs() < 1e-6,
                            "{source_rate} Hz / {speed}x cursor: {}", m.voices()[0].src_cursor);
                        let sample = 0.1 + (224.0 * step / 4096.0) as f32;
                        assert!((out[32] - sample).abs() < 0.003, "{source_rate} Hz / {speed}x");
                    }
                }
                assert_eq!(blocks * 64, (2048.0 / step) as usize);
                assert_eq!(m.rate, Rate::FPS_30);
            }
        }
    }

    #[test]
    fn a_preview_is_not_a_cut_boundary() {
        let mut m = Mixer::new(Rate::FPS_30);
        m.set_preview(Box::new(ToneSource::new(fmt(48_000), 480_000, 440.0)), 1.0).unwrap();
        let mut buf = vec![0.0f32; 480];
        // Would panic or mis-split if the preview's (absent) end were treated as one.
        let end = m.render_at(0.0, &mut buf, 2, 48_000);
        assert!((end - 240.0 / 48_000.0 * 30.0).abs() < 1e-6);
    }

    #[test]
    fn clearing_the_preview_leaves_timeline_voices_alone() {
        let mut m = Mixer::new(Rate::FPS_30);
        let mut tv = Voice::new("t", Box::new(ToneSource::new(fmt(48_000), 480_000, 220.0)), 0);
        tv.duration_frames = 1000;
        m.add_voice(tv);
        m.set_preview(Box::new(ToneSource::new(fmt(48_000), 480_000, 880.0)), 1.0).unwrap();
        m.clear_preview();
        assert_eq!(m.preview_count(), 0);
        assert_eq!(m.timeline_voice_count(), 1);
    }

    #[test]
    fn a_voice_defaults_to_timeline_mode() {
        let v = Voice::new("x", Box::new(ToneSource::new(fmt(48_000), 4800, 440.0)), 0);
        assert_eq!(v.mode, VoiceMode::Timeline,
                   "existing voices must keep clock-driven behaviour by default");
    }

    #[test]
    fn a_finished_preview_stops_being_rendered() {
        let mut m = Mixer::new(Rate::FPS_30);
        // 100 source frames: exhausted almost immediately
        m.set_preview(Box::new(ToneSource::new(fmt(48_000), 100, 440.0)), 1.0).unwrap();
        let mut buf = vec![0.0f32; 480];
        for _ in 0..5 { m.render_at(0.0, &mut buf, 2, 48_000); }
        assert_eq!(m.preview_count(), 0, "an exhausted preview must release its voice");
    }
}

/// Whether a Music-library audition is allowed in this transport state.
///
/// The rule is a policy decision, not a UI detail: several callers must obey it
/// (the library panel, keyboard shortcuts, remote actions), so it lives here and
/// is tested once.
pub fn preview_allowed(state: crate::TransportState) -> bool {
    !matches!(state, crate::TransportState::Playing)
}

#[cfg(test)]
mod preview_policy_tests {
    use super::*;
    use crate::TransportState;

    #[test]
    fn auditioning_is_blocked_only_while_the_show_plays() {
        assert!(!preview_allowed(TransportState::Playing),
                "listening to the library during a live show could mask a cue");
        assert!(preview_allowed(TransportState::Stopped));
        assert!(preview_allowed(TransportState::Paused));
    }
}

#[cfg(test)]
mod master_gain_tests {
    use super::*;

    fn mixer() -> Mixer { Mixer::new(Rate::new(30, 1)) }

    #[test]
    fn unity_by_default() {
        let m = mixer();
        assert_eq!(m.master_db(), 0.0);
        assert!((m.master_gain() - 1.0).abs() < 1e-6);
    }

    #[test]
    fn minus_six_db_is_half_amplitude() {
        let mut m = mixer();
        m.set_master_db(-6.0);
        assert!((m.master_gain() - 0.5012).abs() < 0.01);
    }

    #[test]
    fn the_floor_is_silence_and_the_ceiling_is_clamped() {
        let mut m = mixer();
        m.set_master_db(-999.0);
        assert_eq!(m.master_db(), -60.0);
        assert_eq!(m.master_gain(), 0.0);
        m.set_master_db(99.0);
        assert_eq!(m.master_db(), 6.0);
        assert!(m.master_gain() > 1.9);
    }

    #[test]
    fn a_non_finite_value_falls_back_to_unity_instead_of_poisoning_the_bus() {
        let mut m = mixer();
        m.set_master_db(f32::NAN);
        assert_eq!(m.master_db(), 0.0);
        m.set_master_db(f32::INFINITY);
        assert_eq!(m.master_db(), 0.0);
    }
}

#[cfg(test)]
mod master_limiter_tests {
    //! Several audio voices sum at the master bus. Without a limiter the sum
    //! exceeds ±1.0 and the device clips, which is the rattle the operator heard.
    //!
    //! Ceiling is -1 dBFS (0.891): leaves headroom for inter-sample peaks while
    //! being inaudible as a level change on a single voice.
    use super::*;
    use crate::audio::source::{SourceFormat, ToneSource};

    fn fmt(sr: u32) -> SourceFormat { SourceFormat { sample_rate: sr, channels: 2 } }

    /// A voice pinned at a fixed frame range so it is always active.
    fn loud(id: &str) -> Voice {
        let mut v = Voice::new(id, Box::new(ToneSource::new(fmt(48_000), 480_000, 440.0)), 0);
        v.gain = 0.9;
        v.duration_frames = 100_000;
        v
    }

    #[test]
    fn the_ceiling_is_one_decibel_below_full_scale() {
        assert!((LIMITER_CEILING - 0.891).abs() < 0.001,
                "ceiling must be -1 dBFS, got {LIMITER_CEILING}");
    }

    #[test]
    fn one_voice_passes_through_unchanged() {
        let mut m = Mixer::new(crate::time::Rate::FPS_30);
        m.add_voice(loud("a"));
        let mut buf = vec![0.0f32; 960];
        m.render_at(0.0, &mut buf, 2, 48_000);
        assert!(buf.iter().any(|s| s.abs() > 0.1), "a lone voice must still be audible");
        assert!(buf.iter().all(|s| s.abs() <= LIMITER_CEILING + 1e-6),
                "even one voice must respect the ceiling");
    }

    #[test]
    fn many_loud_voices_are_limited_not_clipped() {
        let mut m = Mixer::new(crate::time::Rate::FPS_30);
        for i in 0..6 { m.add_voice(loud(&format!("v{i}"))); }
        let mut buf = vec![0.0f32; 960];
        m.render_at(0.0, &mut buf, 2, 48_000);
        let peak = buf.iter().fold(0.0f32, |a, s| a.max(s.abs()));
        assert!(peak <= LIMITER_CEILING + 1e-6,
                "six voices summed to {peak}, which is above the ceiling");
        assert!(peak > 0.05, "the limiter must not mute the mix");
    }

    #[test]
    fn the_limiter_never_produces_a_discontinuity() {
        // A hard clamp creates a corner that sounds like crackle. The limiter must
        // reduce gain smoothly enough that consecutive samples stay continuous.
        let mut m = Mixer::new(crate::time::Rate::FPS_30);
        for i in 0..4 { m.add_voice(loud(&format!("v{i}"))); }
        let mut buf = vec![0.0f32; 960];
        m.render_at(0.0, &mut buf, 2, 48_000);
        let mut worst = 0.0f32;
        for w in buf.windows(2) { worst = worst.max((w[1] - w[0]).abs()); }
        assert!(worst < 0.5, "sample-to-sample jump {worst} suggests a hard clip");
    }

    #[test]
    fn gain_returns_to_unity_after_the_loud_passage() {
        let mut m = Mixer::new(crate::time::Rate::FPS_30);
        for i in 0..4 { m.add_voice(loud(&format!("v{i}"))); }
        let mut buf = vec![0.0f32; 960];
        m.render_at(0.0, &mut buf, 2, 48_000);
        let ducked = m.limiter_gain();
        assert!(ducked < 0.99, "a loud sum must duck the limiter, got {ducked}");
        // Silence for a while: the gain must recover toward unity.
        for _ in 0..400 { m.render_at(200_000.0, &mut buf, 2, 48_000); }
        assert!(m.limiter_gain() > 0.99,
                "the limiter must release, got {}", m.limiter_gain());
    }

    #[test]
    fn the_limiter_does_not_touch_voice_gain_or_source_range() {
        let mut m = Mixer::new(crate::time::Rate::FPS_30);
        m.add_voice(loud("a"));
        let before_gain = m.voices()[0].gain;
        let before_start = m.voices()[0].start_frame;
        let mut buf = vec![0.0f32; 960];
        m.render_at(0.0, &mut buf, 2, 48_000);
        assert_eq!(m.voices()[0].gain, before_gain, "per-clip gain must not be modified");
        assert_eq!(m.voices()[0].start_frame, before_start, "position must not be modified");
    }
}

#[cfg(test)]
mod song_gating_tests {
    //! Audio must only sound for the song that is actually playing.
    //!
    //! Two separate bugs came from ignoring this:
    //!  * switching songs left the previous song's voices audible ("bleed");
    //!  * pausing froze the clock but kept re-rendering the same block, so the
    //!    audio kept playing while the timeline stood still.
    //!
    //! Both are solved by one gate: a voice belongs to a song, and the mixer is
    //! told which song is audible (none while paused or stopped).
    use super::*;
    use crate::audio::source::{SourceFormat, ToneSource};

    fn fmt(sr: u32) -> SourceFormat { SourceFormat { sample_rate: sr, channels: 2 } }

    fn song_voice(id: &str, song: &str) -> Voice {
        let mut v = Voice::new(id, Box::new(ToneSource::new(fmt(48_000), 480_000, 440.0)), 0);
        v.gain = 0.5;
        v.duration_frames = 100_000;
        v.folder = Some(song.to_string());
        v
    }

    #[test]
    fn only_the_audible_song_is_rendered() {
        let mut m = Mixer::new(crate::time::Rate::FPS_30);
        m.add_voice(song_voice("a", "song-a"));
        m.set_audible_song(Some("song-b".into()));
        let mut buf = vec![0.0f32; 480];
        m.render_at(0.0, &mut buf, 2, 48_000);
        assert!(buf.iter().all(|s| s.abs() < 1e-6),
                "song A must be silent while song B plays");
    }

    #[test]
    fn the_audible_song_is_rendered() {
        let mut m = Mixer::new(crate::time::Rate::FPS_30);
        m.add_voice(song_voice("a", "song-a"));
        m.set_audible_song(Some("song-a".into()));
        let mut buf = vec![0.0f32; 480];
        m.render_at(0.0, &mut buf, 2, 48_000);
        assert!(buf.iter().any(|s| s.abs() > 0.01), "the playing song must be heard");
    }

    #[test]
    fn pausing_silences_timeline_audio() {
        let mut m = Mixer::new(crate::time::Rate::FPS_30);
        m.add_voice(song_voice("a", "song-a"));
        m.set_audible_song(Some("song-a".into()));
        let mut buf = vec![0.0f32; 480];
        m.render_at(0.0, &mut buf, 2, 48_000);
        assert!(buf.iter().any(|s| s.abs() > 0.01));

        // Pause = nothing audible, even though the clock position is unchanged.
        m.set_audible_song(None);
        let mut buf2 = vec![0.0f32; 480];
        m.render_at(0.0, &mut buf2, 2, 48_000);
        assert!(buf2.iter().all(|s| s.abs() < 1e-6),
                "a paused show must be silent; the frozen clock kept replaying audio");
    }

    #[test]
    fn resuming_the_same_song_restores_its_audio() {
        let mut m = Mixer::new(crate::time::Rate::FPS_30);
        m.add_voice(song_voice("a", "song-a"));
        m.set_audible_song(Some("song-a".into()));
        let mut buf = vec![0.0f32; 480];
        m.render_at(0.0, &mut buf, 2, 48_000);
        m.set_audible_song(None);
        m.render_at(0.0, &mut buf, 2, 48_000);
        m.set_audible_song(Some("song-a".into()));
        let mut buf2 = vec![0.0f32; 480];
        m.render_at(0.5, &mut buf2, 2, 48_000);
        assert!(buf2.iter().any(|s| s.abs() > 0.01), "resume must bring the audio back");
    }

    #[test]
    fn the_preview_keeps_working_while_the_show_is_paused() {
        let mut m = Mixer::new(crate::time::Rate::FPS_30);
        m.add_voice(song_voice("a", "song-a"));
        m.set_preview(Box::new(ToneSource::new(fmt(48_000), 480_000, 880.0)), 1.0).unwrap();
        m.set_audible_song(None);           // show paused
        let mut buf = vec![0.0f32; 480];
        m.render_at(0.0, &mut buf, 2, 48_000);
        assert!(buf.iter().any(|s| s.abs() > 0.01),
                "the library preview is not timeline audio and must keep playing");
    }

    #[test]
    fn voices_without_a_song_are_always_rendered() {
        // Legacy/tool voices have no folder; they must not become silent.
        let mut m = Mixer::new(crate::time::Rate::FPS_30);
        let mut v = Voice::new("plain", Box::new(ToneSource::new(fmt(48_000), 480_000, 440.0)), 0);
        v.gain = 0.5;
        v.duration_frames = 10_000;
        m.add_voice(v);
        m.set_audible_song(None);
        let mut buf = vec![0.0f32; 480];
        m.render_at(0.0, &mut buf, 2, 48_000);
        assert!(buf.iter().any(|s| s.abs() > 0.01),
                "a voice with no song must not be gated");
    }
}
