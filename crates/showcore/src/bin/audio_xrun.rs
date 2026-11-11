//! Real-device dropout check.
//!
//! The deadline harness measured render COST. This runs the actual cpal stream for
//! several seconds and counts callbacks where the published show position skipped
//! more than one device period - the observable symptom of an underrun.
//!
//! This uses the library's own AudioBridge accounting, not a copy: the same code
//! the app runs.
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use showcore::audio::bridge::{AudioBridge, BridgeSink};
use showcore::audio::mixer::{Mixer, Voice};
use showcore::audio::source::{SourceFormat, ToneSource};
use showcore::audio::AudioSink;
use showcore::time::Rate;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn main() {
    let secs: u64 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(6);
    println!("=== real-device dropout check ({secs}s) ===");
    let host = cpal::default_host();
    let dev = host
        .output_devices().expect("output devices")
        .find(|d| d.name().unwrap_or_default().to_lowercase().contains("loopback"))
        .or_else(|| host.default_output_device())
        .expect("output device");
    let cfg = dev.default_output_config().expect("config");
    let sr = cfg.sample_rate().0;
    let ch = cfg.channels();
    println!("device: {} {sr} Hz {ch} ch", dev.name().unwrap_or_default());

    let rate = Rate::FPS_30;
    let mut mix = Mixer::new(rate);
    mix.set_device_rate(sr, showcore::audio::resample::Quality::Best);
    let fmt = SourceFormat { sample_rate: sr, channels: 2 };
    let fmt44 = SourceFormat { sample_rate: 44_100, channels: 2 };
    for (i, f) in [440.0, 1000.0].iter().enumerate() {
        let mut v = Voice::new(format!("a{i}"), Box::new(ToneSource::new(fmt, sr as u64 * 60, *f)), 0);
        v.gain = 0.05;
        mix.add_voice(v);
    }
    // one voice at 44.1 kHz so the sinc path runs inside the callback
    let mut v = Voice::new("rs", Box::new(ToneSource::new(fmt44, 44_100 * 60, 2500.0)), 0);
    v.gain = 0.05;
    mix.add_voice(v);
    mix.prepare_resamplers();

    let shared = showcore::audio::bridge::SharedMixer::new(rate);
    {
        // move the prepared voices into the shared mixer
        let mut target = shared.inner_mut();
        for v in mix.take_voices() { target.add_voice(v); }
        let q = target.quality();
        target.set_device_rate(sr, q);
    }
    let bridge = AudioBridge::new();
    bridge.publish(0.0);
    bridge.set_running(true);

    // Use the library's sink: it owns the gap accounting the app relies on.
    let sink = bridge.sink(shared.clone());
    let sink_mx = Arc::new(Mutex::new(sink));
    let sm = sink_mx.clone();
    let stream = dev.build_output_stream(
        &cfg.config(),
        move |data: &mut [f32], _| {
            if let Ok(mut s) = sm.try_lock() {
                s.render(data, ch, sr);
            } else {
                for x in data.iter_mut() { *x = 0.0; }
            }
        },
        |e| eprintln!("stream error: {e}"),
        None,
    ).expect("stream");

    stream.play().expect("play");
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(secs) {
        bridge.publish(t0.elapsed().as_secs_f64() * rate.as_f64());
        std::thread::sleep(Duration::from_millis(4));
    }
    bridge.set_running(false);
    std::thread::sleep(Duration::from_millis(150));
    drop(stream);

    let callbacks = bridge.callbacks();
    let gaps = bridge.gaps();
    let blocks = bridge.blocks();
    println!("\ncallbacks {callbacks}, rendered blocks {blocks}, stale {}", bridge.stale_renders());
    println!("gaps (skipped device period) : {gaps}");
    println!("largest callback interval    : {:.3} ms", bridge.max_callback_interval_ms());
    println!("expected callback interval   : {:.3} ms", 512.0 / sr as f64 * 1000.0);
    let ok = callbacks > 100 && gaps == 0;
    println!("\nRESULT: {}", if ok { "PASS (no dropped device periods)" } else { "FAIL" });
    if !ok { std::process::exit(1); }
}
