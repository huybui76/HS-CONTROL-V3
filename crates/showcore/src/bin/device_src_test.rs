//! REAL-DEVICE SRC validation.
//!
//! Plays a 44.1 kHz / 1000 Hz tone through the actual CoreAudio output device,
//! while a separate process records the device's loopback input. The recorded
//! file is analysed by an independent tool — the audio meter is never used as
//! evidence.
//!
//! usage: device_src_test <wav> <device_name_substring> [seconds]
use showcore::audio::backend::CpalBackend;
use showcore::audio::bridge::AudioBridge;
use showcore::audio::decode::FileSource;
use showcore::audio::{AudioBackend, BackendInfo};
use std::time::{Duration, Instant};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let file = a.get(1).cloned().unwrap_or_else(|| "srctest/fixtures/sine1000_44100_10s.wav".into());
    let want = a.get(2).cloned().unwrap_or_else(|| "Loopback".into());
    let secs: f64 = a.get(3).and_then(|s| s.parse().ok()).unwrap_or(6.0);

    println!("=== real-device SRC test ===");
    println!("source file : {file}");
    println!("output device: *{want}*");

    let mut src = match FileSource::open(&file) {
        Ok(s) => s,
        Err(e) => { println!("RESULT: cannot open source: {e}"); std::process::exit(2); }
    };
    let info = src.info().clone();
    println!("source: {} Hz, {} ch, {:.2}s", info.sample_rate, info.channels, info.duration_secs);

    let backend = match CpalBackend::open_named_with_timeout(&want, Duration::from_secs(5)) {
        Ok(b) => b,
        Err(e) => { println!("RESULT: device open failed: {e}"); std::process::exit(2); }
    };
    let dev: BackendInfo = backend.describe();
    println!("device opened: {} @ {} Hz, {} ch", dev.name, dev.sample_rate, dev.channels);

    if info.sample_rate == dev.sample_rate {
        println!("NOTE: source rate == device rate, no conversion will occur");
    } else {
        println!("conversion: {} Hz -> {} Hz (ratio {:.5})",
                 info.sample_rate, dev.sample_rate,
                 dev.sample_rate as f64 / info.sample_rate as f64);
    }

    let bridge = AudioBridge::new();
    let mut sink_mixer = showcore::audio::mixer::Mixer::new(showcore::time::Rate::FPS_30);
    sink_mixer.set_resample_quality(showcore::audio::resample::Quality::Best);
    sink_mixer.add_voice(showcore::audio::mixer::Voice::new("t", Box::new(src), 0));

    let mut backend = backend;
    if let Err(e) = backend.start(Box::new(bridge.sink(sink_mixer))) {
        println!("RESULT: device start failed: {e}");
        std::process::exit(2);
    }
    bridge.set_running(true);

    // publish show position on a dedicated thread while the device callback renders
    let b2 = bridge.clone();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let st = stop.clone();
    let show_fps = showcore::time::Rate::FPS_30.as_f64();
    let h = std::thread::spawn(move || {
        let t0 = Instant::now();
        while !st.load(std::sync::atomic::Ordering::Relaxed) {
            b2.publish(t0.elapsed().as_secs_f64() * show_fps);
            std::thread::sleep(Duration::from_millis(2));
        }
    });

    let t0 = Instant::now();
    while t0.elapsed().as_secs_f64() < secs { std::thread::sleep(Duration::from_millis(50)); }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    let _ = h.join();
    bridge.set_running(false);
    backend.stop();

    println!("played {:.1}s; peak seen by sink = {:.3}", secs, bridge.peak());
    println!("device blocks rendered = {}", bridge.blocks());
    println!("RESULT: playback complete on device '{}'", dev.name);
}
