use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{mpsc, Arc, Mutex},
    thread::{self, JoinHandle},
    time::Duration,
};

use showcore::{
    audio::{
        bridge::{MixerHandle, SharedMixer},
        buffered::{ClockPosition, RenderAhead},
        decode::FileSource,
        ring::Epoch,
        schedule::{self, VoiceWindow},
        AudioSource,
    },
    model::MediaRef,
};

pub(crate) fn enabled(config_dir: &Path) -> Result<bool, String> {
    #[derive(serde::Deserialize)]
    struct Config {
        buffered: bool,
    }
    match std::fs::read(config_dir.join("audio-output.json")) {
        Ok(bytes) => serde_json::from_slice::<Config>(&bytes)
            .map(|config| config.buffered)
            .map_err(|error| error.to_string()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(error) => Err(error.to_string()),
    }
}

#[derive(PartialEq)]
pub(crate) struct Timeline {
    pub windows: Vec<VoiceWindow>,
    pub media: HashMap<String, MediaRef>,
    pub package: Option<PathBuf>,
}

pub(crate) enum Preview {
    Start(PathBuf, MediaRef, f32, mpsc::Sender<Result<(), String>>),
    Stop,
}

#[derive(Default)]
struct Pending {
    clock: Option<(u64, ClockPosition)>,
    timeline: Option<Arc<Timeline>>,
    audible: Option<String>,
    reset: bool,
    clear: bool,
    preview: Option<Preview>,
    speed: Option<(f32, mpsc::Sender<bool>)>,
    stop: bool,
}

pub(crate) struct Worker {
    pending: Arc<Mutex<Pending>>,
    epoch: Epoch,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    pub fn start(ahead: RenderAhead, epoch: Epoch, mixer: SharedMixer) -> std::io::Result<Self> {
        let pending = Arc::new(Mutex::new(Pending::default()));
        let commands = pending.clone();
        let generation = epoch.clone();
        let thread = thread::Builder::new()
            .name("audio-render".into())
            .spawn(move || render_loop(ahead, mixer, &commands, &generation))?;
        Ok(Self {
            pending,
            epoch,
            thread: Some(thread),
        })
    }

    fn send(&self, invalidate: bool, update: impl FnOnce(&mut Pending)) {
        let mut pending = self
            .pending
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        update(&mut pending);
        if invalidate {
            self.epoch.advance();
        }
        if let Some(thread) = &self.thread {
            thread.thread().unpark();
        }
    }

    pub fn clock(&self, identity: u64, clock: ClockPosition, audible: Option<String>) {
        let mut pending = self
            .pending
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let changed = pending.clock.is_none_or(|(previous, old)| {
            old.playing != clock.playing
                || ((old.playing || clock.playing)
                    && (previous != identity || old.rate != clock.rate))
        }) || pending.audible != audible;
        pending.clock = Some((identity, clock));
        pending.audible = audible;
        if changed {
            self.epoch.advance();
            if let Some(thread) = &self.thread {
                thread.thread().unpark();
            }
        }
    }

    pub fn timeline(&self, timeline: Timeline) {
        let mut pending = self
            .pending
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if pending.timeline.as_deref() == Some(&timeline) {
            return;
        }
        // An edit takes effect on the next produced block. Keeping the bounded
        // PCM already queued avoids interrupting every voice during a trim drag.
        pending.timeline = Some(Arc::new(timeline));
        if let Some(thread) = &self.thread {
            thread.thread().unpark();
        }
    }

    pub fn reset_timeline(&self) {
        self.send(false, |pending| {
            if pending.audible.is_some() {
                self.epoch.advance();
            }
            pending.reset = true;
            pending.timeline = None;
            pending.audible = None;
        });
    }

    pub fn clear(&self) {
        self.send(true, |pending| {
            pending.clear = true;
            pending.timeline = None;
            pending.audible = None;
            pending.preview = None;
            pending.speed = None;
        });
    }

    pub fn preview(&self, request: Preview) {
        self.send(true, |pending| {
            pending.preview = Some(request);
            pending.speed = None;
        });
    }

    pub fn speed(&self, speed: f32, reply: mpsc::Sender<bool>) {
        self.send(false, |pending| pending.speed = Some((speed, reply)));
    }

    pub fn join(mut self) {
        self.send(true, |pending| pending.stop = true);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if self.thread.is_some() {
            self.send(true, |pending| pending.stop = true);
        }
    }
}

fn open_source(package: &Path, media: &MediaRef) -> Result<Box<dyn AudioSource>, String> {
    let path = showcore::media::resolve(package, media).ok_or("media file missing")?;
    FileSource::open(&path)
        .map(|source| Box::new(source) as Box<dyn AudioSource>)
        .map_err(|error| error.to_string())
}

fn render_loop(
    mut ahead: RenderAhead,
    mut mixer: SharedMixer,
    commands: &Mutex<Pending>,
    epoch: &Epoch,
) {
    let mut device_rate = None;
    mixer.inner_mut().set_audible_song(None);
    let mut audible = None;
    let mut applied_timeline = None;
    loop {
        let (update, generation) = {
            let mut pending = commands.lock().unwrap_or_else(|error| error.into_inner());
            let retained = Pending {
                clock: pending.clock,
                timeline: pending.timeline.clone(),
                audible: pending.audible.clone(),
                ..Pending::default()
            };
            let update = std::mem::replace(&mut *pending, retained);
            (update, epoch.current())
        };
        if update.stop {
            return;
        }

        if let Some(format) = ahead.format() {
            if device_rate != Some(format.sample_rate) {
                let mut mix = mixer.inner_mut();
                let quality = mix.quality();
                mix.set_device_rate(format.sample_rate, quality);
                device_rate = Some(format.sample_rate);
            }
        }
        if update.clear {
            mixer.inner_mut().clear();
        }
        if update.reset {
            mixer
                .inner_mut()
                .voices_mut()
                .retain(|voice| voice.is_preview());
        }
        if let Some(timeline) = &update.timeline {
            let changed = applied_timeline
                .as_ref()
                .is_none_or(|old| !Arc::ptr_eq(old, timeline));
            if changed {
                schedule::reconcile(&mut mixer.inner_mut(), &timeline.windows, |window| {
                    let media = timeline.media.get(&window.media_id)?;
                    open_source(timeline.package.as_deref()?, media).ok()
                });
            }
        }
        applied_timeline = update.timeline;
        if audible != update.audible {
            audible = update.audible;
            mixer.inner_mut().set_audible_song(audible.clone());
        }
        match update.preview {
            Some(Preview::Start(package, media, speed, reply)) => {
                let result = open_source(&package, &media)
                    .and_then(|source| mixer.inner_mut().set_preview(source, speed));
                let _ = reply.send(result);
            }
            Some(Preview::Stop) => mixer.inner_mut().clear_preview(),
            None => {}
        }
        if let Some((speed, reply)) = update.speed {
            let _ = reply.send(mixer.inner_mut().set_preview_speed(speed));
        }

        let produced = update.clock.is_some_and(|(_, clock)| {
            ahead.produce(generation, clock, |position, format, reset, out| {
                if reset || device_rate != Some(format.sample_rate) {
                    let mut mix = mixer.inner_mut();
                    let quality = mix.quality();
                    if device_rate != Some(format.sample_rate) {
                        mix.set_device_rate(format.sample_rate, quality);
                    }
                    mix.reanchor_timeline();
                    device_rate = Some(format.sample_rate);
                }
                mixer.render_clocked_block(
                    position,
                    Some(clock.rate),
                    out,
                    format.channels,
                    format.sample_rate,
                );
            })
        });
        if !produced {
            thread::park_timeout(Duration::from_micros(500));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use showcore::{
        audio::{bridge::AudioBridge, buffered::buffered_output, AudioSink},
        time::Rate,
    };
    use std::time::Instant;

    #[test]
    fn defaults_to_buffered_and_reads_the_rollback_switch() {
        let path =
            std::env::temp_dir().join(format!("showcontrol-audio-config-{}", std::process::id()));
        std::fs::create_dir(&path).unwrap();
        assert!(enabled(&path).unwrap());
        std::fs::write(path.join("audio-output.json"), r#"{"buffered":false}"#).unwrap();
        assert!(!enabled(&path).unwrap());
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn desktop_worker_applies_seek_pause_and_rate_change_offline() {
        use showcore::audio::{mixer::Voice, source::SourceFormat};

        struct MarkerSource(u64);

        impl AudioSource for MarkerSource {
            fn format(&self) -> SourceFormat {
                SourceFormat {
                    sample_rate: 44_100,
                    channels: 1,
                }
            }
            fn frame_count(&self) -> u64 {
                44_100 * 10
            }
            fn read(&mut self, out: &mut [f32], frames: usize) -> usize {
                let count = frames
                    .min(out.len())
                    .min((self.frame_count() - self.0) as usize);
                let marker = (44_100 * 5)..(44_100 * 11 / 2);
                for sample in &mut out[..count] {
                    *sample = if marker.contains(&self.0) {
                        -0.25
                    } else {
                        0.25
                    };
                    self.0 += 1;
                }
                count
            }
            fn seek(&mut self, frame: u64) -> u64 {
                self.0 = frame.min(self.frame_count());
                self.0
            }
            fn finished(&self) -> bool {
                self.0 == self.frame_count()
            }
        }

        let mixer = SharedMixer::new(Rate::FPS_25);
        let mut voice = Voice::new("marker", Box::new(MarkerSource(0)), 0);
        voice.folder = Some("song".into());
        mixer.inner_mut().add_voice(voice);

        let epoch = Epoch::default();
        let bridge = AudioBridge::new();
        let (ahead, mut sink) = buffered_output(bridge.clone(), epoch.clone(), 1);
        let worker = Worker::start(ahead, epoch.clone(), mixer.clone()).unwrap();
        let mut out = [0.0; 512];
        sink.render(&mut out, 1, 48_000);
        bridge.set_running(true);

        let publish = |identity, frame, playing| {
            worker.clock(
                identity,
                ClockPosition {
                    frame,
                    playing,
                    published_at: Instant::now(),
                    rate: Rate::FPS_25,
                    trim_ppm: 0,
                },
                playing.then(|| "song".into()),
            );
        };
        let wait_for_pcm = |sink: &mut dyn AudioSink, out: &mut [f32], rate| {
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                thread::sleep(Duration::from_millis(5));
                sink.render(out, 1, rate);
                if out.iter().any(|sample| sample.abs() > 0.01) {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "worker did not render the timeline"
                );
            }
        };

        publish(0, 0.0, true);
        wait_for_pcm(&mut sink, &mut out, 48_000);
        assert!(out.iter().any(|&sample| sample > 0.05));
        let before_seek = epoch.current();
        publish(1, 125.0, true);
        assert_ne!(epoch.current(), before_seek);
        wait_for_pcm(&mut sink, &mut out, 48_000);
        assert!(
            out.iter().any(|&sample| sample < -0.05),
            "seek did not reach the five-second marker"
        );
        sink.render(&mut out, 1, 96_000);
        assert_eq!(out, [0.0; 512]);
        wait_for_pcm(&mut sink, &mut out, 96_000);
        let step = mixer.inner_mut().voices()[0].resamplers[0].step();
        assert!((step - 44_100.0 / 96_000.0).abs() < 1e-12);
        publish(1, 125.0, false);
        sink.render(&mut out, 1, 96_000);
        assert_eq!(out, [0.0; 512]);
        worker.join();
    }
}
