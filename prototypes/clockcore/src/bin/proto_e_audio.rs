//! Audio leg of Prototype F: real device output via cpal, verifying a sample-accurate
//! callback runs on a dedicated thread and reports its own playhead.
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn main() {
    println!("=== Audio prototype: cpal output stream, callback timing ===");
    let host = cpal::default_host();
    let dev = match host.default_output_device() {
        Some(d) => d,
        None => { println!("RESULT: no default output device"); return; }
    };
    println!("device: {}", dev.name().unwrap_or_default());
    let cfg = match dev.default_output_config() {
        Ok(c) => c,
        Err(e) => { println!("RESULT: no default output config: {e}"); return; }
    };
    println!("default config: {:?} {} Hz, {} ch", cfg.sample_format(), cfg.sample_rate().0, cfg.channels());
    let sc = cfg.config();

    let frames = Arc::new(AtomicU64::new(0));
    let cb_count = Arc::new(AtomicU64::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let (f2, c2, s2) = (frames.clone(), cb_count.clone(), stop.clone());
    let sr = sc.sample_rate.0 as u64;
    let ch = sc.channels as u64;

    let stream = dev.build_output_stream(
        &sc,
        move |data: &mut [f32], _| {
            for s in data.iter_mut() { *s = 0.0; }
            let n = (data.len() as u64) / ch;
            f2.fetch_add(n, Ordering::Relaxed);
            c2.fetch_add(1, Ordering::Relaxed);
        },
        |e| eprintln!("stream error: {e}"),
        None,
    );
    let stream = match stream {
        Ok(s) => s,
        Err(e) => { println!("RESULT: build_output_stream failed: {e}"); return; }
    };
    if let Err(e) = stream.play() { println!("RESULT: play failed: {e}"); return; }

    let t0 = Instant::now();
    let mut last = 0u64;
    let mut gaps: Vec<f64> = Vec::new();
    let mut perframes: Vec<(f64, u64)> = Vec::new();
    while t0.elapsed() < Duration::from_secs(3) {
        std::thread::sleep(Duration::from_millis(200));
        let f = frames.load(Ordering::Relaxed);
        perframes.push((t0.elapsed().as_secs_f64(), f));
        if f > last { last = f; } else { gaps.push(t0.elapsed().as_secs_f64()); }
    }
    stop.store(true, Ordering::Relaxed);

    let total = frames.load(Ordering::Relaxed);
    let cbs = cb_count.load(Ordering::Relaxed);
    let wall = t0.elapsed().as_secs_f64();
    println!("callbacks={} frames={} ({:.3}s of audio) wall={:.3}s", cbs, total, total as f64 / sr as f64, wall);
    println!("effective sample rate = {:.1} Hz (nominal {})", total as f64 / wall, sr);
    println!("audio/wall ratio = {:.5}", (total as f64 / sr as f64) / wall);
    println!("callback size ≈ {:.1} frames ({:.3} ms)", total as f64 / cbs.max(1) as f64,
             (total as f64 / cbs.max(1) as f64) / sr as f64 * 1000.0);
    println!("stalled windows (no new frames in a 200ms poll): {}", gaps.len());
    println!("RESULT: device output stream runs; drift vs wall = {:.0} ppm",
             ((total as f64 / sr as f64 / wall) - 1.0) * 1e6);
}
