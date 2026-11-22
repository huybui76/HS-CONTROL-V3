//! cpal backend.
//!
//! Two hard rules learned from the device-enumeration hazard (docs/AUDIO-
//! ARCHITECTURE-NOTE.md):
//!   1. never enumerate devices on the show thread;
//!   2. if anything about the device is slow or broken, open the **default**
//!      device and keep the show running in silence rather than blocking.

use crate::audio::{
    AudioBackend, AudioClockRef, AudioError, AudioSink, BackendInfo,
};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

pub struct CpalBackend {
    info: BackendInfo,
    /// The stream is `!Send`, so it lives on its own thread. We hold only a
    /// handle to that thread and the shared counters — this is what makes the
    /// whole backend `Send` and therefore storable in the engine.
    thread: Option<std::thread::JoinHandle<()>>,
    stop_tx: Option<std::sync::mpsc::Sender<()>>,
    frames: Arc<AtomicU64>,
    running: Arc<AtomicBool>,
    failed: Arc<AtomicBool>,
    /// Device name requested by the caller, if any. `start()` reopens by this name;
    /// without it every named request silently fell back to the default device.
    wanted_name: Option<String>,
}

impl CpalBackend {
    /// Open the default output device. Never enumerates: asks the host for the
    /// default directly, which is fast even when enumeration hangs.
    pub fn open_default() -> Result<Self, AudioError> {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or_else(|| AudioError::DeviceUnavailable("no default output device".into()))?;
        let config = device
            .default_output_config()
            .map_err(|e| AudioError::DeviceUnavailable(e.to_string()))?;
        let name = device.name().unwrap_or_else(|_| "default".into());
        let sample_rate = config.sample_rate().0;
        let channels = config.channels();
        let buffer_frames = match config.buffer_size() {
            cpal::SupportedBufferSize::Range { min, .. } => (*min).max(256),
            cpal::SupportedBufferSize::Unknown => 512,
        };
        Ok(CpalBackend {
            info: BackendInfo { name, sample_rate, channels, buffer_frames },
            thread: None,
            stop_tx: None,
            frames: Arc::new(AtomicU64::new(0)),
            running: Arc::new(AtomicBool::new(false)),
            failed: Arc::new(AtomicBool::new(false)),
            wanted_name: None,
        })
    }

    /// Build a backend around a device picked by name, but only if enumeration
    /// finishes within `timeout`. Falls back to the default device on timeout.
    pub fn open_named_with_timeout(
        wanted: &str,
        timeout: std::time::Duration,
    ) -> Result<Self, AudioError> {
        let (tx, rx) = std::sync::mpsc::channel();
        let want = wanted.to_string();
        std::thread::spawn(move || {
            let host = cpal::default_host();
            let mut chosen: Option<BackendInfo> = None;
            if let Ok(list) = host.output_devices() {
                for d in list {
                    if d.name().map(|n| n == want).unwrap_or(false) {
                        if let Ok(cfg) = d.default_output_config() {
                            let buffer_frames = match cfg.buffer_size() {
                                cpal::SupportedBufferSize::Range { min, .. } => (*min).max(256),
                                cpal::SupportedBufferSize::Unknown => 512,
                            };
                            chosen = Some(BackendInfo {
                                name: want.clone(),
                                sample_rate: cfg.sample_rate().0,
                                channels: cfg.channels(),
                                buffer_frames,
                            });
                        }
                        break;
                    }
                }
            }
            let _ = tx.send(chosen);
        });
        match rx.recv_timeout(timeout) {
            Ok(Some(info)) => Ok(CpalBackend {
                info,
                thread: None,
                stop_tx: None,
                frames: Arc::new(AtomicU64::new(0)),
                running: Arc::new(AtomicBool::new(false)),
                failed: Arc::new(AtomicBool::new(false)),
                wanted_name: Some(wanted.to_string()),
            }),
            // named device genuinely absent (or enumeration hung): use the default
            _ => Self::open_default(),
        }
    }

    fn can_start(&mut self) -> bool {
        if self.thread.as_ref().is_some_and(|worker| worker.is_finished()) {
            self.stop();
        }
        self.thread.is_none()
    }
    pub fn last_error(&self) -> Option<String> {
        self.failed.load(Ordering::Acquire).then(|| "Audio stream failed or device disconnected".into())
    }
}

/// Names of every output device the host reports, or an empty list if
/// enumeration does not finish in time.
///
/// Enumeration is done on its own thread and abandoned on timeout: the same
/// hazard that made `open_named_with_timeout` exist, now on the listing side.
/// A hung core audio daemon must cost one menu that stays short, not a frozen UI.
#[cfg(feature = "cpal-backend")]
pub fn output_device_names(timeout: std::time::Duration) -> Vec<String> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let host = cpal::default_host();
        let mut names = Vec::new();
        if let Ok(list) = host.output_devices() {
            for d in list {
                if let Ok(n) = d.name() {
                    if !names.iter().any(|x: &String| x == &n) { names.push(n); }
                }
            }
        }
        let _ = tx.send(names);
    });
    rx.recv_timeout(timeout).unwrap_or_default()
}

impl AudioBackend for CpalBackend {
    fn describe(&self) -> BackendInfo { self.info.clone() }

    fn start(&mut self, mut sink: Box<dyn AudioSink>) -> Result<(), AudioError> {
        if !self.can_start() { return Ok(()); }
        let frames = self.frames.clone();
        let running = Arc::new(AtomicBool::new(true));
        let failed = Arc::new(AtomicBool::new(false));
        let worker_running = running.clone();
        let worker_failed = failed.clone();
        let self_wanted = self.wanted_name.clone();
        let (stop_tx, stop_rx) = std::sync::mpsc::channel::<()>();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<BackendInfo, String>>();

        let handle = std::thread::Builder::new()
            .name("audio-device".into())
            .spawn(move || {
                let host = cpal::default_host();
                let want = self_wanted.clone();
                let device = match &want {
                    Some(n) => host.output_devices().ok().and_then(|mut list| {
                        list.find(|d| d.name().map(|x| &x == n).unwrap_or(false))
                    }).or_else(|| host.default_output_device()),
                    None => host.default_output_device(),
                };
                let Some(device) = device else {
                    let _ = ready_tx.send(Err("no default output device".into()));
                    return;
                };
                let supported = match device.default_output_config() {
                    Ok(c) => c,
                    Err(e) => { let _ = ready_tx.send(Err(e.to_string())); return; }
                };
                let channels = supported.channels();
                let sample_rate = supported.sample_rate().0;
                let config: cpal::StreamConfig = supported.config();
                let info = BackendInfo {
                    name: device.name().unwrap_or_else(|_| "default".into()),
                    sample_rate,
                    channels,
                    buffer_frames: 512,
                };

                let f = frames.clone();
                let r = worker_running.clone();
                let error_running = worker_running.clone();
                let error = worker_failed.clone();
                let stream = device.build_output_stream(
                    &config,
                    move |data: &mut [f32], _info: &cpal::OutputCallbackInfo| {
                        if !r.load(Ordering::SeqCst) {
                            for s in data.iter_mut() { *s = 0.0; }
                            return;
                        }
                        sink.render(data, channels, sample_rate);
                        f.fetch_add((data.len() / channels.max(1) as usize) as u64, Ordering::Relaxed);
                    },
                    move |_err| {
                        error.store(true, Ordering::Release);
                        error_running.store(false, Ordering::Release);
                    },
                    None,
                );
                let stream = match stream {
                    Ok(s) => s,
                    Err(err) => { let _ = ready_tx.send(Err(err.to_string())); return; }
                };
                if let Err(err) = stream.play() {
                    let _ = ready_tx.send(Err(err.to_string()));
                    return;
                }
                let _ = ready_tx.send(Ok(info));
                // Keep the stream alive until asked to stop.
                wait_for_stop(&stop_rx, &worker_failed, std::time::Duration::from_millis(25));
                worker_running.store(false, Ordering::Release);
                drop(stream);
            })
            .map_err(|e| AudioError::Backend(e.to_string()))?;

        match ready_rx.recv_timeout(std::time::Duration::from_secs(5)) {
            Ok(Ok(info)) => {
                self.info = info;
                self.running = running;
                self.failed = failed;
                self.thread = Some(handle);
                self.stop_tx = Some(stop_tx);
                Ok(())
            }
            Ok(Err(e)) => Err(AudioError::Backend(e)),
            Err(_) => Err(AudioError::EnumerationTimeout),
        }
    }

    fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
            && self.thread.as_ref().is_some_and(|worker| !worker.is_finished())
    }

    fn health_error(&self) -> Option<String> { self.last_error() }

    fn stop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
        if let Some(tx) = self.stop_tx.take() { let _ = tx.send(()); }
        if let Some(h) = self.thread.take() { let _ = h.join(); }
    }

    fn clock_ref(&self) -> Option<Box<dyn AudioClockRef>> {
        Some(Box::new(CpalClock {
            frames: self.frames.clone(),
            sample_rate: self.info.sample_rate,
        }))
    }
}

struct CpalClock {
    frames: Arc<AtomicU64>,
    sample_rate: u32,
}

impl AudioClockRef for CpalClock {
    fn frames_rendered(&self) -> u64 { self.frames.load(Ordering::SeqCst) }
    fn sample_rate(&self) -> u32 { self.sample_rate }
}

fn wait_for_stop(stop: &std::sync::mpsc::Receiver<()>, failed: &AtomicBool, interval: std::time::Duration) {
    use std::sync::mpsc::RecvTimeoutError;
    while !failed.load(Ordering::Acquire) {
        match stop.recv_timeout(interval) {
            Err(RecvTimeoutError::Timeout) => {}
            Ok(()) | Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc, time::Duration};

    #[test]
    fn b03_idle_worker_survives_check_interval_until_stop_or_disconnect() {
        for send_stop in [true, false] {
            let (stop_tx, stop_rx) = mpsc::channel();
            let (ended_tx, ended_rx) = mpsc::channel();
            let handle = std::thread::spawn(move || {
                wait_for_stop(&stop_rx, &AtomicBool::new(false), Duration::from_millis(5));
                let _ = ended_tx.send(());
            });
            let result = ended_rx.recv_timeout(Duration::from_millis(45));
            assert_eq!(result, Err(mpsc::RecvTimeoutError::Timeout));
            if send_stop { stop_tx.send(()).unwrap(); }
            drop(stop_tx);
            ended_rx.recv_timeout(Duration::from_secs(1)).unwrap();
            handle.join().unwrap();
        }
    }

    #[test]
    fn b03_finished_device_thread_does_not_block_restart() {
        let mut backend = CpalBackend {
            info: BackendInfo { name: "test".into(), sample_rate: 48_000, channels: 2, buffer_frames: 128 },
            thread: Some(std::thread::spawn(|| {})),
            stop_tx: Some(mpsc::channel().0),
            frames: Arc::new(AtomicU64::new(0)),
            running: Arc::new(AtomicBool::new(false)),
            failed: Arc::new(AtomicBool::new(false)),
            wanted_name: None,
        };
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        while !backend.thread.as_ref().unwrap().is_finished() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
        assert!(backend.can_start());
        assert!(backend.thread.is_none());
        assert!(backend.stop_tx.is_none());
    }
}
