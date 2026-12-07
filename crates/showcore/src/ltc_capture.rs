//! Device capture thread that feeds the LTC decoder.
//!
//! `cpal::Stream` is `!Send`, so the stream must live on the thread that created
//! it. This module owns that thread and publishes decoded frames through
//! `LtcState`, which is `Send + Sync`. The engine never touches the stream.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

#[cfg(feature = "cpal-backend")]
use crate::ltc::LtcDecoder;
use crate::ltc_input::{list_input_devices, LtcState};
use crate::time::Rate;

/// Handle to a running capture thread.
pub struct LtcCapture {
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
    pub state: Arc<LtcState>,
    pub device_name: String,
    pub sample_rate: u32,
    pub channels: u16,
    /// Set if the thread failed to open the device.
    error: Arc<Mutex<Option<String>>>,
}

impl LtcCapture {
    /// Start capturing from the first device whose name contains `want`
    /// (case-insensitive), or the system default input when empty.
    #[cfg(feature = "cpal-backend")]
    pub fn start(want: &str, rate: Rate) -> Result<LtcCapture, String> {
        let state = LtcState::new();
        let stop = Arc::new(AtomicBool::new(false));
        let error: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let (tx, rx) = std::sync::mpsc::channel::<Result<(String, u32, u16), String>>();

        let (st, sp, er) = (state.clone(), stop.clone(), error.clone());
        let want = want.to_string();
        let handle = std::thread::Builder::new()
            .name("ltc-capture".into())
            .spawn(move || {
                use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
                let host = cpal::default_host();
                let device = if want.trim().is_empty() {
                    host.default_input_device()
                } else {
                    host.input_devices().ok().and_then(|mut it| {
                        it.find(|d| {
                            d.name().unwrap_or_default().to_lowercase().contains(&want.to_lowercase())
                        })
                    })
                };
                let Some(device) = device else {
                    let _ = tx.send(Err(format!("no input device matching {want:?}")));
                    return;
                };
                let name = device.name().unwrap_or_else(|_| "<unnamed>".into());
                let cfg = match device.default_input_config() {
                    Ok(c) => c,
                    Err(e) => { let _ = tx.send(Err(e.to_string())); return; }
                };
                let sr = cfg.sample_rate().0;
                let ch = cfg.channels();
                let mut dec = LtcDecoder::new(sr, rate);
                let st2 = st.clone();
                let chs = ch as usize;
                let stream = device.build_input_stream(
                    &cfg.config(),
                    move |data: &[f32], _| {
                        // fold channels to mono by taking the loudest sample: LTC is
                        // usually on one channel and the others may be silent
                        let mut mono = Vec::with_capacity(data.len() / chs.max(1));
                        for f in data.chunks(chs.max(1)) {
                            mono.push(f.iter().copied()
                                .fold(0.0f32, |a, b| if b.abs() > a.abs() { b } else { a }));
                        }
                        st2.feed(&mut dec, &mono);
                    },
                    |e| eprintln!("[ltc] input error: {e}"),
                    None,
                );
                let stream = match stream {
                    Ok(s) => s,
                    Err(e) => { let _ = tx.send(Err(e.to_string())); return; }
                };
                if let Err(e) = stream.play() {
                    let _ = tx.send(Err(e.to_string()));
                    return;
                }
                let _ = tx.send(Ok((name.clone(), sr, ch)));
                // keep the stream alive until asked to stop
                while !sp.load(Ordering::Relaxed) {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                drop(stream);
            })
            .map_err(|e| e.to_string())?;

        match rx.recv_timeout(std::time::Duration::from_secs(5)) {
            Ok(Ok((device_name, sample_rate, channels))) => Ok(LtcCapture {
                stop, handle: Some(handle), state, device_name, sample_rate, channels, error,
            }),
            Ok(Err(e)) => { *error.lock().unwrap() = Some(e.clone()); Err(e) }
            Err(_) => {
                stop.store(true, Ordering::Relaxed);
                Err("input device did not open within 5 s".into())
            }
        }
    }

    #[cfg(not(feature = "cpal-backend"))]
    pub fn start(_want: &str, _rate: Rate) -> Result<LtcCapture, String> {
        Err("LTC device capture requires the cpal-backend feature".into())
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() { let _ = h.join(); }
    }

    pub fn last_error(&self) -> Option<String> { self.error.lock().unwrap().clone() }
}

impl Drop for LtcCapture {
    fn drop(&mut self) { self.stop(); }
}

/// Convenience for the UI: device list.
pub fn devices() -> Vec<(String, u16, u32)> {
    list_input_devices()
        .unwrap_or_default()
        .into_iter()
        .map(|d| (d.name, d.channels, d.sample_rate))
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn device_enumeration_does_not_panic() {
        // Enumeration has hung on this host before with a Bluetooth default
        // output, so it must never run on the show thread. Here we only assert it
        // returns rather than panics; the result list may legitimately be empty.
        let d = super::devices();
        println!("input devices: {d:?}");
    }

    #[test]
    fn starting_with_an_impossible_device_name_fails_cleanly() {
        let r = super::LtcCapture::start("__no_such_device__", crate::time::Rate::FPS_30);
        assert!(r.is_err(), "must report an error rather than hang or panic");
    }
}
