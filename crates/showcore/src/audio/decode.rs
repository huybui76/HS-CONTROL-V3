//! File decoding into an [`AudioSource`].
//!
//! Policy from the Phase 2 measurement: decode **once**, emit a peak pyramid,
//! and keep the decoded PCM only while it is needed. A 10-minute stereo track is
//! ~106 MB as f32, so long media is decoded block-wise on demand rather than held.
//!
//! The decoder is behind the `decode` feature so the core still builds on a
//! machine or CI without it.

use super::source::{AudioSource, SourceFormat};
use super::AudioError;
use std::fs::File;
use std::path::{Path, PathBuf};

use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{Decoder, DecoderOptions};
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;

/// Metadata discovered before any playback.
#[derive(Debug, Clone, PartialEq)]
pub struct MediaInfo {
    pub sample_rate: u32,
    pub channels: u16,
    pub total_frames: u64,
    pub duration_secs: f64,
    pub codec: String,
}

impl MediaInfo {
    pub fn format(&self) -> SourceFormat {
        SourceFormat { sample_rate: self.sample_rate, channels: self.channels }
    }
}

/// Opens and decodes a media file. Seeking is implemented by re-seeking the
/// container, which is exact for WAV and correct (packet-aligned) for MP3/AAC.
pub struct FileSource {
    format_reader: Box<dyn FormatReader>,
    decoder: Box<dyn Decoder>,
    track_id: u32,
    info: MediaInfo,
    /// Interleaved samples of the packet currently being drained.
    buffer: Vec<f32>,
    buffer_pos: usize,
    /// Source frame position corresponding to `buffer[0]`.
    buffer_frame: u64,
    /// Next frame the caller will receive.
    pos: u64,
    finished: bool,
}

impl FileSource {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, AudioError> {
        let path: PathBuf = path.as_ref().to_path_buf();
        let file = File::open(&path)
            .map_err(|e| AudioError::DeviceUnavailable(format!("{}: {e}", path.display())))?;
        let mss = MediaSourceStream::new(Box::new(file), Default::default());
        let mut hint = Hint::new();
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            hint.with_extension(ext);
        }
        let probed = symphonia::default::get_probe()
            .format(
                &hint,
                mss,
                &FormatOptions { enable_gapless: true, ..Default::default() },
                &MetadataOptions::default(),
            )
            .map_err(|e| AudioError::UnsupportedFormat(e.to_string()))?;
        let format_reader = probed.format;
        let track = format_reader
            .default_track()
            .ok_or_else(|| AudioError::UnsupportedFormat("no default track".into()))?
            .clone();
        let track_id = track.id;
        let params = track.codec_params.clone();
        let sample_rate = params.sample_rate.unwrap_or(48_000);
        let channels = params.channels.map(|c| c.count()).unwrap_or(2) as u16;
        let decoder = symphonia::default::get_codecs()
            .make(&params, &DecoderOptions::default())
            .map_err(|e| AudioError::UnsupportedFormat(e.to_string()))?;
        let duration_secs = params
            .n_frames
            .map(|n| n as f64 / sample_rate as f64)
            .or_else(|| params.time_base.map(|_| 0.0))
            .unwrap_or(0.0);
        let total_frames = params.n_frames.unwrap_or(0);
        let codec = format!("{:?}", params.codec).to_lowercase();

        Ok(FileSource {
            format_reader,
            decoder,
            track_id,
            info: MediaInfo { sample_rate, channels, total_frames, duration_secs, codec },
            buffer: Vec::new(),
            buffer_pos: 0,
            buffer_frame: 0,
            pos: 0,
            finished: false,
        })
    }

    pub fn info(&self) -> &MediaInfo { &self.info }

    /// Fill `buffer` from the next packets until it has at least `want` frames
    /// or the stream ends.
    fn fill(&mut self, want: usize) -> bool {
        let ch = self.info.channels.max(1) as usize;
        while self.buffer.len() < want * ch {
            match self.format_reader.next_packet() {
                Ok(packet) => {
                    if packet.track_id() != self.track_id { continue; }
                    match self.decoder.decode(&packet) {
                        Ok(decoded) => {
                            let mut sb = SampleBuffer::<f32>::new(
                                decoded.capacity() as u64,
                                *decoded.spec(),
                            );
                            sb.copy_interleaved_ref(decoded);
                            let start_frame = self.pos_frame_of_buffer_end();
                            let _ = start_frame;
                            let s = sb.samples();
                            let mut v: Vec<f32> = s.to_vec();
                            // expose only the real channels
                            if v.len() >= ch { v.truncate(v.len() - v.len() % ch); }
                            self.buffer.extend_from_slice(&v);
                        }
                        Err(symphonia::core::errors::Error::DecodeError(_)) => continue,
                        Err(_) => {
                            self.finished = true;
                            break;
                        }
                    }
                }
                Err(_) => {
                    self.finished = true;
                    break;
                }
            }
        }
        self.buffer.len() >= want * ch
    }

    fn pos_frame_of_buffer_end(&self) -> u64 { self.buffer_frame }

    /// Drop the drained prefix and record which frame the buffer now starts at.
    fn compact(&mut self) {
        if self.buffer_pos == 0 { return; }
        let ch = self.info.channels.max(1) as usize;
        self.buffer_frame += (self.buffer_pos / ch) as u64;
        self.buffer.drain(0..self.buffer_pos);
        self.buffer_pos = 0;
    }
}

impl AudioSource for FileSource {
    fn format(&self) -> SourceFormat { self.info.format() }
    fn frame_count(&self) -> u64 { self.info.total_frames }

    fn read(&mut self, out: &mut [f32], frames: usize) -> usize {
        let ch = self.info.channels.max(1) as usize;
        if out.len() < frames * ch { return 0; }
        if !self.fill(frames) && self.buffer.len() < self.buffer_pos + ch {
            self.finished = true;
            return 0;
        }
        let avail = (self.buffer.len() - self.buffer_pos) / ch;
        let n = frames.min(avail);
        out[..n * ch].copy_from_slice(&self.buffer[self.buffer_pos..self.buffer_pos + n * ch]);
        self.buffer_pos += n * ch;
        self.pos += n as u64;
        self.compact();
        if n == 0 { self.finished = true; }
        n
    }

    /// Seek to an exact source frame.
    ///
    /// `SeekMode::Accurate` lands on a *packet boundary*, which for WAV is the
    /// frame itself but for compressed formats is earlier than requested. The
    /// previous implementation ignored that and simply relabelled the buffer as
    /// starting at `frame`, so every seek silently returned the wrong samples —
    /// which in turn corrupted resampled playback (measured as a 989 Hz reading
    /// for a 1000 Hz tone).
    ///
    /// This version reads forward from wherever the container landed until the
    /// requested frame is reached, so the returned position is truthful.
    fn seek(&mut self, frame: u64) -> u64 {
        let sr = self.info.sample_rate.max(1);
        let ch = self.info.channels.max(1) as usize;
        let t = Time { seconds: frame / sr as u64, frac: (frame % sr as u64) as f64 / sr as f64 };
        let landed = self
            .format_reader
            .seek(SeekMode::Accurate, SeekTo::Time { time: t, track_id: Some(self.track_id) })
            .ok()
            .map(|pos| pos.actual_ts)
            // if the container cannot report a timestamp, assume it landed on target
            .unwrap_or(frame);

        // A seek moves the container, not the codec. Compressed frames carry state
        // across packet boundaries (MP3 MDCT overlap and bit reservoir), so decoding
        // after a seek without resetting yields garbage — measured as 55% THD+N on
        // MP3 while the same file decoded sequentially measured 0.01%.
        self.decoder.reset();
        self.buffer.clear();
        self.buffer_pos = 0;
        self.buffer_frame = landed;
        self.pos = landed;
        self.finished = false;

        // A backward or exact seek must discard nothing further.
        if landed == frame {
            return frame;
        }
        // Container landed *before* the target: read forward to it.
        if landed < frame {
            let mut skip = frame - landed;
            let mut scratch = vec![0.0f32; 4096 * ch];
            while skip > 0 {
                let want = skip.min(4096) as usize;
                let n = self.read(&mut scratch, want);
                if n == 0 { break; }
                skip -= n as u64;
            }
            return self.pos;
        }
        // Container landed *after* the target (compressed formats can do this).
        // We cannot rewind inside a packet, so report where we actually are.
        self.pos
    }

    fn finished(&self) -> bool { self.finished }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tones_dir() -> PathBuf {
        // testmedia lives at the workspace root
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testmedia")
    }

    #[test]
    fn missing_file_reports_error() {
        assert!(FileSource::open("/nonexistent/x.wav").is_err());
    }

    #[test]
    fn opens_wav_when_available() {
        let p = tones_dir().join("tone-30s.wav");
        if !p.exists() { return; }
        let mut s = FileSource::open(&p).expect("open wav");
        let info = s.info().clone();
        assert_eq!(info.sample_rate, 44_100);
        // the generated fixture is mono; assert the discovered layout, not an
        // assumed one (an earlier version of this test assumed stereo).
        assert!(info.channels == 1 || info.channels == 2, "channels {}", info.channels);
        assert!((info.duration_secs - 30.0).abs() < 0.5, "duration {}", info.duration_secs);

        let mut buf = vec![0.0f32; 4096 * info.channels as usize];
        let n = s.read(&mut buf, 4096);
        assert!(n > 0, "must decode samples");
        let peak = buf[..n * info.channels as usize].iter().fold(0.0f32, |a, &x| a.max(x.abs()));
        assert!(peak > 0.1, "decoded audio must not be silent (peak {peak})");
    }

    #[test]
    fn decodes_mp3_when_available() {
        let p = tones_dir().join("tone-30s.wav");
        let mp3 = tones_dir().join("tone-3min.mp3");
        if !mp3.exists() { return; }
        let mut s = FileSource::open(&mp3).expect("open mp3");
        let info = s.info().clone();
        let mut buf = vec![0.0f32; 2048 * info.channels as usize];
        let n = s.read(&mut buf, 2048);
        assert!(n > 0, "mp3 must decode");
        let _ = p;
    }

    #[test]
    fn seek_repositions_the_source() {
        let p = tones_dir().join("tone-30s.wav");
        if !p.exists() { return; }
        let mut s = FileSource::open(&p).expect("open");
        let ch = s.info().channels as usize;
        let mut buf = vec![0.0f32; 1024 * ch];
        // read at 0, then at 10 s
        s.seek(0);
        let a = s.read(&mut buf, 1024);
        assert!(a > 0);
        s.seek(441_000); // 10 s @44.1k
        let b = s.read(&mut buf, 1024);
        assert!(b > 0, "must decode after seek");
    }

    #[test]
    fn compressed_audio_survives_the_resampled_mix_path() {
        // Regression: the mixer used to seek the source at the start of every
        // block so the resampler's kernel had look-behind. WAV tolerates that
        // (seeks are sample-accurate) but compressed formats do not: the block
        // came back at a slightly different offset each time, so every ~10 ms
        // boundary carried a step. Measured 55% THD+N and a 0.13 sample step on
        // MP3, heard as constant rasp; streaming decode measures <=0.02% and
        // <=0.008. The step metric is the cheap, deterministic proxy.
        let wav = tones_dir().join("tone-30s.wav");
        let mp3 = tones_dir().join("tone-3min.mp3");
        if !wav.exists() || !mp3.exists() { return; }
        for p in [&wav, &mp3] {
            let src = FileSource::open(p).expect("open");
            let mut m = crate::audio::mixer::Mixer::new(crate::time::Rate::FPS_30);
            m.add_voice(crate::audio::mixer::Voice::new("v", Box::new(src), 0));
            let mut buf = vec![0.0f32; 1024 * 2];
            let mut pos = 0.0;
            let mut out = Vec::new();
            while out.len() < 48_000 * 2 * 2 {
                pos = m.render_at(pos, &mut buf, 2, 48_000);
                out.extend_from_slice(&buf);
            }
            // Skip the first second, where the kernel is warming up.
            let tail = &out[48_000 * 2..];
            let step = tail
                .windows(2)
                .map(|w| (w[1] - w[0]).abs())
                .fold(0.0f32, f32::max);
            assert!(step < 0.02,
                    "{}: max sample step {step} means a discontinuity at a block boundary",
                    p.display());
        }
    }

    #[test]
    fn reads_full_file_without_panicking() {
        let p = tones_dir().join("tone-30s.wav");
        if !p.exists() { return; }
        let mut s = FileSource::open(&p).expect("open");
        let ch = s.info.channels as usize;
        let mut buf = vec![0.0f32; 8192 * ch];
        let mut total = 0u64;
        loop {
            let n = s.read(&mut buf, 8192);
            if n == 0 { break; }
            total += n as u64;
            assert!(total < 10_000_000, "must terminate");
        }
        assert!(total > 44_100, "should have read at least a second, got {total}");
        assert!(s.finished());
    }
}
