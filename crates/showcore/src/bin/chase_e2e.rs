//! Chase end to end: real LTC through a real audio device drives the transport.
//!
//! This is the acceptance test for Phase 11. It answers the question that matters:
//! does incoming timecode move the show, and does it do so WITHOUT seeking on every
//! frame (which would shred audio and cue timing)?
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use showcore::chase::{ChaseAction, ChaseConfig, Chaser};
use showcore::engine::PlaybackEngine;
use showcore::ltc::{encode_sequence, LtcDecoder};
use showcore::model::project::Project;
use showcore::time::Rate;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn find(host: &cpal::Host, want: &str, input: bool) -> Option<cpal::Device> {
    let it = if input { host.input_devices().ok()? } else { host.output_devices().ok()? };
    it.into_iter().find(|d| d.name().unwrap_or_default().to_lowercase().contains(&want.to_lowercase()))
}

fn main() {
    println!("=== LTC chase end-to-end (real device) ===");
    let host = cpal::default_host();
    let out_dev = find(&host, "Loopback", false).expect("output device");
    let in_dev = find(&host, "Loopback", true).expect("input device");
    let out_cfg = out_dev.default_output_config().unwrap();
    let in_cfg = in_dev.default_input_config().unwrap();
    let sr = out_cfg.sample_rate().0;
    let rate = Rate::FPS_30;

    // Timecode starts at frame 300 (00:00:10:00) and runs for 3 seconds.
    let start_frame = 300u32;
    let n_frames = 90u32;
    let frames: Vec<(u32, u32, u32, u32, bool)> = (0..n_frames).map(|i| {
        let f = start_frame + i;
        (0, 0, f / 30, f % 30, false)
    }).collect();
    let mono = encode_sequence(&frames, sr, rate);
    println!("signal: {} frames from 00:00:10:00, {:.2} s", frames.len(),
             mono.len() as f64 / sr as f64);

    // play it out
    let pos = Arc::new(AtomicUsize::new(0));
    let done = Arc::new(AtomicBool::new(false));
    let out_ch = out_cfg.channels() as usize;
    let sig = mono.clone();
    let (p2, d2) = (pos.clone(), done.clone());
    let out_stream = out_dev.build_output_stream(&out_cfg.config(), move |data: &mut [f32], _| {
        for f in data.chunks_mut(out_ch) {
            let i = p2.fetch_add(1, Ordering::Relaxed);
            let v = if i < sig.len() { sig[i] } else { 0.0 };
            for s in f.iter_mut() { *s = v; }
        }
        if p2.load(Ordering::Relaxed) >= sig.len() { d2.store(true, Ordering::Relaxed); }
    }, |e| eprintln!("out {e}"), None).unwrap();

    // capture
    let captured: Arc<Mutex<Vec<f32>>> = Arc::new(Mutex::new(Vec::new()));
    let cap = captured.clone();
    let in_ch = in_cfg.channels() as usize;
    let in_stream = in_dev.build_input_stream(&in_cfg.config(), move |data: &[f32], _| {
        let mut c = cap.lock().unwrap();
        for f in data.chunks(in_ch) {
            c.push(f.iter().copied().fold(0.0f32, |a, b| if b.abs() > a.abs() { b } else { a }));
        }
    }, |e| eprintln!("in {e}"), None).unwrap();

    out_stream.play().unwrap();
    in_stream.play().unwrap();
    let t0 = Instant::now();
    while !done.load(Ordering::Relaxed) && t0.elapsed() < Duration::from_secs(15) {
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(400));
    drop(out_stream);
    drop(in_stream);

    let samples = captured.lock().unwrap().clone();
    println!("captured {} samples", samples.len());

    // decode, then drive a real engine with the decoded frames
    let mut dec = LtcDecoder::new(in_cfg.sample_rate().0, rate);
    let mut decoded = Vec::new();
    for s in &samples { if let Some(f) = dec.push(*s) { decoded.push(f); } }
    println!("decoded {} timecode frames", decoded.len());
    if decoded.is_empty() { println!("RESULT: FAIL (no timecode)"); std::process::exit(1); }

    let mut engine = PlaybackEngine::new(Project::new("chase"), 0);
    let mut chaser = Chaser::new(ChaseConfig::default());
    // Pre-position local transport where the incoming timecode begins, so the
    // first frame does not look like a 10-second jump.
    engine.seek(decoded[0].total_frames(30));

    let mut jumps = 0u64;
    let mut slews = 0u64;
    let mut holds = 0u64;
    let mut started = false;
    let frame_interval = Duration::from_secs_f64(1.0 / 30.0);
    let mut next_tick = Instant::now();
    for f in &decoded {
        // release each timecode frame at its proper moment
        next_tick += frame_interval;
        let now = Instant::now();
        if next_tick > now { std::thread::sleep(next_tick - now); }
        let incoming = f.total_frames(30);
        let local = engine.clock().frame();
        let playing = engine.clock().state() == showcore::clock::TransportState::Playing;
        let a = chaser.on_frame(local, incoming, playing);
        match a {
            ChaseAction::Start => { engine.play(); started = true; }
            ChaseAction::Jump(x) => { engine.seek(x); jumps += 1; }
            ChaseAction::Slew(_) => { slews += 1; }
            ChaseAction::Hold => { holds += 1; }
            ChaseAction::Stop => { engine.pause(); }
        }
    }
    let final_tc = decoded.last().unwrap().to_string_tc();
    let final_local = engine.clock().frame();
    println!("\nchase result over {} frames:", decoded.len());
    println!("  started transport    = {started}");
    println!("  hard jumps (seeks)   = {jumps}");
    println!("  slews                = {slews}");
    println!("  holds (locked)       = {holds}");
    println!("  final timecode       = {final_tc}");
    println!("  final local frame    = {final_local}");
    println!("  chase state          = {:?}", chaser.state());

    // Acceptance: timecode must move the transport, and a clean signal must not
    // cause a seek storm.
    let moved = started && final_local >= decoded[0].total_frames(30);
    let smooth = jumps <= 2;
    println!("\nRESULT: {}", if moved && smooth { "PASS" } else { "FAIL" });
    println!("  timecode moved the transport : {moved}");
    println!("  no seek storm                : {smooth} ({jumps} jumps)");
    if !(moved && smooth) { std::process::exit(1); }
}
