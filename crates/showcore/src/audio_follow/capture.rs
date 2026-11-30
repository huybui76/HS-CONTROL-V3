//! Device and analysis worker for the song-follow meter. It observes a clock via
//! a callback and has no handle to change transport or cues.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc, Mutex,
};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use serde::Serialize;

use super::{find_match, has_signal, Extractor, Feature, HOPS_PER_SECOND, QUERY_HOPS};
use crate::audio::decode::FileSource;
use crate::audio::source::AudioSource;
use crate::clock::ShowClock;
use crate::time::Rate;

pub struct Reference {
    pub path: PathBuf,
    pub timeline_start: f64,
    pub source_start: f64,
    pub source_end: Option<f64>,
}

pub struct Input {
    pub device: String,
    pub channel: u16,
    pub microphone: bool,
}

pub enum Clock {
    Waiting,
    ReferenceChanged,
    Playing {
        epoch: u64,
        seconds: f64,
        range_seconds: u8,
        rate: Rate,
    },
}

#[derive(Clone, Serialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
enum Phase {
    Preparing,
    Waiting,
    Listening,
    NoSignal,
    Uncertain,
    Locked,
    Error { message: String },
}

#[derive(Clone, Serialize)]
pub struct Reading {
    position_seconds: f64,
    pub offset_ms: i32,
    pub epoch: u64,
    pub range_seconds: u8,
    pub synchronized: bool,
    #[serde(skip)]
    pub captured_at: Instant,
}

fn within_one_frame(offset_seconds: f64, rate: Rate) -> bool {
    offset_seconds.abs() * rate.as_f64() < 1.0
}

#[derive(Clone, Serialize)]
pub struct Status {
    #[serde(flatten)]
    phase: Phase,
    last_match: Option<Reading>,
}

impl Status {
    fn preparing() -> Self {
        Self {
            phase: Phase::Preparing,
            last_match: None,
        }
    }

    fn matched(&mut self, reading: Reading) {
        self.phase = Phase::Locked;
        self.last_match = Some(reading);
    }

    pub fn correction_at(
        &self,
        clock: &ShowClock,
        automatic: bool,
        now: Instant,
    ) -> Option<&Reading> {
        if matches!(self.phase, Phase::Error { .. } | Phase::Waiting)
            || (automatic && !matches!(self.phase, Phase::Locked))
        {
            return None;
        }
        let reading = self.last_match.as_ref()?;
        (clock.sample_is_current(reading.epoch, reading.captured_at)
            && (!automatic
                || now.saturating_duration_since(reading.captured_at) <= Duration::from_secs(1)))
        .then_some(reading)
    }
}

pub struct Session {
    until_stopped: Arc<AtomicBool>,
    status: Arc<Mutex<Status>>,
}

impl Session {
    pub fn start(
        reference: Reference,
        input: Input,
        clock: impl Fn(Instant) -> Clock + Send + 'static,
    ) -> Result<Self, String> {
        let session = Self {
            until_stopped: Arc::new(AtomicBool::new(false)),
            status: Arc::new(Mutex::new(Status::preparing())),
        };
        let stop = session.until_stopped.clone();
        let status = session.status.clone();
        std::thread::Builder::new()
            .name("audio-follow".into())
            .spawn(move || {
                if let Err(message) = run(reference, input, clock, &stop, &status) {
                    if !stop.load(Ordering::Relaxed) {
                        publish(&status, Phase::Error { message });
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(session)
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.until_stopped.store(true, Ordering::Relaxed);
    }
}

fn publish(status: &Mutex<Status>, next: Phase) {
    status.lock().unwrap().phase = next;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_confirmed_measurement_survives_states_between_matches() {
        let status = Mutex::new(Status::preparing());
        assert!(
            serde_json::to_value(status.lock().unwrap().clone()).unwrap()["last_match"].is_null()
        );
        status.lock().unwrap().matched(Reading {
            position_seconds: 12.42,
            offset_ms: 7_800,
            epoch: 42,
            range_seconds: 10,
            synchronized: false,
            captured_at: Instant::now(),
        });

        for (phase, name) in [
            (Phase::Uncertain, "uncertain"),
            (Phase::NoSignal, "no_signal"),
            (Phase::Waiting, "waiting"),
        ] {
            publish(&status, phase);
            let reading = serde_json::to_value(status.lock().unwrap().clone()).unwrap();
            assert_eq!(reading["phase"], name);
            assert_eq!(reading["last_match"]["position_seconds"], 12.42);
            assert_eq!(reading["last_match"]["offset_ms"], 7_800);
        }
    }

    #[test]
    fn correction_requires_the_current_playback_and_auto_requires_a_fresh_lock() {
        let mut clock = ShowClock::new(crate::time::Rate::FPS_30);
        clock.play();
        let now = Instant::now();
        let mut status = Status::preparing();
        status.matched(Reading {
            position_seconds: 2.25,
            offset_ms: 2_250,
            epoch: clock.epoch(),
            range_seconds: 10,
            synchronized: false,
            captured_at: now,
        });
        assert!(status.correction_at(&clock, true, now).is_some());
        assert!(status
            .correction_at(&clock, true, now + Duration::from_secs(2))
            .is_none());
        status.phase = Phase::Uncertain;
        assert!(status.correction_at(&clock, true, now).is_none());
        assert!(status.correction_at(&clock, false, now).is_some());

        // Moving the same transport invalidates this offset for either input.
        assert_eq!(clock.shift_frames(68), 68);
        assert!(status
            .correction_at(&clock, false, Instant::now())
            .is_none());
        status.matched(Reading {
            position_seconds: 2.26,
            offset_ms: -12,
            epoch: clock.epoch(),
            range_seconds: 10,
            synchronized: true,
            captured_at: Instant::now(),
        });
        clock.pause();
        assert!(status
            .correction_at(&clock, false, Instant::now())
            .is_none());
        clock.play();
        assert!(status.correction_at(&clock, true, Instant::now()).is_none());
    }

    #[test]
    fn sync_tolerance_is_strictly_one_frame_at_the_project_rate() {
        assert!(within_one_frame(0.033, Rate::FPS_30));
        assert!(!within_one_frame(-0.034, Rate::FPS_30));
        assert!(within_one_frame(-0.039, Rate::FPS_25));
        assert!(!within_one_frame(0.04, Rate::FPS_25));
        assert!(!within_one_frame(0.033, Rate::FPS_60));
    }
}

fn reference_features(reference: &Reference, stop: &AtomicBool) -> Result<Vec<Feature>, String> {
    let mut source = FileSource::open(&reference.path)
        .map_err(|error| format!("Không mở được nhạc tham chiếu: {error}"))?;
    let format = source.format();
    let channels = usize::from(format.channels).max(1);
    let mut extractor = Extractor::new(format.sample_rate);
    let mut buffer = vec![0.0; 4096 * channels];
    let limit = reference
        .source_end
        .map(|end| (end * HOPS_PER_SECOND as f64).ceil() as usize);
    let mut features = Vec::new();
    while !stop.load(Ordering::Relaxed) && limit.is_none_or(|limit| features.len() < limit) {
        let frames = source.read(&mut buffer, 4096);
        if frames == 0 {
            break;
        }
        for frame in buffer[..frames * channels].chunks_exact(channels) {
            let mono = frame.iter().sum::<f32>() / channels as f32;
            if let Some(feature) = extractor.push(mono) {
                features.push(feature);
            }
        }
    }
    Ok(features)
}

struct Sample {
    feature: Feature,
    sequence: u64,
    end: Instant,
}

type CaptureMessage = Result<Sample, String>;

fn open_input(input: &Input, tx: mpsc::SyncSender<CaptureMessage>) -> Result<cpal::Stream, String> {
    let host = cpal::default_host();
    let device = host
        .input_devices()
        .map_err(|e| e.to_string())?
        .find(|device| device.name().is_ok_and(|name| name == input.device))
        .ok_or_else(|| format!("Không tìm thấy ngõ vào “{}”", input.device))?;
    let config = device.default_input_config().map_err(|e| e.to_string())?;
    if input.channel == 0 || input.channel > config.channels() {
        return Err(format!("Thiết bị chỉ có {} kênh", config.channels()));
    }
    let channel = usize::from(input.channel - 1);
    let format = config.sample_format();
    let config = config.config();
    let stream = match format {
        cpal::SampleFormat::F32 => input_stream::<f32>(&device, &config, channel, tx),
        cpal::SampleFormat::I16 => input_stream::<i16>(&device, &config, channel, tx),
        cpal::SampleFormat::I32 => input_stream::<i32>(&device, &config, channel, tx),
        cpal::SampleFormat::U16 => input_stream::<u16>(&device, &config, channel, tx),
        _ => return Err(format!("Định dạng ngõ vào {format} chưa hỗ trợ")),
    }
    .map_err(|e| format!("Không mở được ngõ vào: {e}"))?;
    stream
        .play()
        .map_err(|e| format!("Không đọc được ngõ vào: {e}"))?;
    Ok(stream)
}

fn input_stream<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    channel: usize,
    tx: mpsc::SyncSender<CaptureMessage>,
) -> Result<cpal::Stream, cpal::BuildStreamError>
where
    T: cpal::SizedSample,
    f32: cpal::FromSample<T>,
{
    use cpal::Sample as _;
    let channels = usize::from(config.channels);
    let rate = config.sample_rate.0;
    let mut extractor = Extractor::new(rate);
    let mut sequence = 0_u64;
    let errors = tx.clone();
    device.build_input_stream(
        config,
        move |data: &[T], info| {
            let now = Instant::now();
            let timestamps = info.timestamp();
            let buffer_time =
                Duration::from_secs_f64((data.len() / channels) as f64 / f64::from(rate));
            let delay = timestamps
                .callback
                .duration_since(&timestamps.capture)
                .filter(|delay| *delay <= Duration::from_secs(1))
                .unwrap_or(buffer_time);
            let start = now.checked_sub(delay).unwrap_or(now);
            for (index, frame) in data.chunks_exact(channels).enumerate() {
                if let Some(feature) = extractor.push(f32::from_sample(frame[channel])) {
                    sequence = sequence.wrapping_add(1);
                    let end = start + Duration::from_secs_f64((index + 1) as f64 / f64::from(rate));
                    let _ = tx.try_send(Ok(Sample {
                        feature,
                        sequence,
                        end,
                    }));
                }
            }
        },
        move |error| {
            let _ = errors.try_send(Err(format!("Mất ngõ vào âm thanh: {error}")));
        },
        None,
    )
}

fn run(
    reference: Reference,
    input: Input,
    clock: impl Fn(Instant) -> Clock,
    stop: &AtomicBool,
    status: &Mutex<Status>,
) -> Result<(), String> {
    let features = reference_features(&reference, stop)?;
    if stop.load(Ordering::Relaxed) {
        return Ok(());
    }
    let hz = HOPS_PER_SECOND as f64;
    let first = (reference.source_start * hz).ceil() as usize;
    let last = reference
        .source_end
        .map_or(features.len(), |end| (end * hz).floor() as usize)
        .min(features.len());
    if last.saturating_sub(first) < QUERY_HOPS {
        return Err("Đoạn nhạc tham chiếu phải dài ít nhất 1,5 giây".into());
    }
    // A longer sample helps distinguish music through a small speaker or in a
    // room with reflections. A line input can confirm with less history.
    let query_hops = if input.microphone {
        350.min(last - first)
    } else {
        QUERY_HOPS
    };
    let (tx, rx) = mpsc::sync_channel(256);
    // The stream stays on this worker until the operator turns the mode off.
    let _stream = open_input(&input, tx)?;
    publish(status, Phase::Waiting);
    let mut samples = VecDeque::with_capacity(query_hops);
    let mut previous_sequence: Option<u64> = None;
    let mut epoch = None;
    let mut search_range = None;
    let mut candidate: Option<f64> = None;
    let mut lock = None;
    while !stop.load(Ordering::Relaxed) {
        let sample = match rx.recv_timeout(Duration::from_millis(150)) {
            Ok(sample) => sample?,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err("Ngõ vào âm thanh đã ngắt".into())
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let phase = match clock(Instant::now()) {
                    Clock::ReferenceChanged => {
                        return Err("Bài hoặc nhạc tham chiếu đã đổi. Hãy bật bám nhạc lại.".into())
                    }
                    Clock::Waiting => Phase::Waiting,
                    Clock::Playing { .. } => Phase::NoSignal,
                };
                publish(status, phase);
                continue;
            }
        };
        if previous_sequence.is_some_and(|prior| prior.wrapping_add(1) != sample.sequence) {
            samples.clear();
            candidate = None;
        }
        previous_sequence = Some(sample.sequence);
        if samples.len() == query_hops {
            samples.pop_front();
        }
        samples.push_back(sample.feature);
        if sample.sequence % 20 != 0 {
            continue;
        }
        let (current_epoch, expected, range_seconds, rate) = match clock(sample.end) {
            Clock::ReferenceChanged => {
                return Err("Bài hoặc nhạc tham chiếu đã đổi. Hãy bật bám nhạc lại.".into())
            }
            Clock::Waiting => {
                epoch = None;
                candidate = None;
                lock = None;
                publish(status, Phase::Waiting);
                continue;
            }
            Clock::Playing {
                epoch,
                seconds,
                range_seconds,
                rate,
            } => (epoch, seconds, range_seconds, rate),
        };
        if epoch != Some(current_epoch) {
            if epoch.is_some() {
                samples.clear();
            }
            epoch = Some(current_epoch);
            candidate = None;
            lock = None;
        }
        if search_range != Some(range_seconds) {
            search_range = Some(range_seconds);
            candidate = None;
            lock = None;
        }
        let live = samples.make_contiguous();
        if live.len() < query_hops {
            publish(status, Phase::Listening);
            continue;
        }
        if !has_signal(live) {
            candidate = None;
            publish(status, Phase::NoSignal);
            continue;
        }
        let expected_source = expected - reference.timeline_start + reference.source_start;
        // At zero, verify the current alignment within the sync tolerance.
        let radius = if range_seconds == 0 {
            1.0 / rate.as_f64()
        } else {
            f64::from(range_seconds)
        };
        let Some(hit) = find_match(
            &features,
            live,
            expected_source,
            (first, last),
            radius,
            lock,
        ) else {
            candidate = None;
            publish(status, Phase::Uncertain);
            continue;
        };
        let delta = hit.source_seconds - expected_source;
        let synchronized = within_one_frame(delta, rate);
        if range_seconds == 0 && !synchronized {
            candidate = None;
            publish(status, Phase::Uncertain);
            continue;
        }
        if lock.is_none() {
            let confirmed = candidate.is_some_and(|previous| (previous - delta).abs() <= 0.07);
            candidate = Some(delta);
            if !confirmed {
                publish(status, Phase::Listening);
                continue;
            }
            lock = Some(delta);
        }
        status.lock().unwrap().matched(Reading {
            position_seconds: hit.source_seconds - reference.source_start
                + reference.timeline_start,
            offset_ms: (delta * 1000.0).round() as i32,
            epoch: current_epoch,
            range_seconds,
            synchronized,
            captured_at: sample.end,
        });
    }
    Ok(())
}
