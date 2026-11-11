//! Real-device LTC test: render LTC into an audio device and capture it back.
//!
//! Synthetic in-memory tests prove the decoder is self-consistent. This one plays
//! the signal out through CoreAudio and reads it back through an input device, so
//! it exercises the actual sample format conversions, buffering and drift.
//!
//! Usage: ltc_loopback <output-device-substring> <input-device-substring>
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use showcore::ltc::{encode_sequence, LtcDecoder};
use showcore::time::Rate;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn find(host: &cpal::Host, want: &str, input: bool) -> Option<cpal::Device> {
    let it = if input { host.input_devices().ok()? } else { host.output_devices().ok()? };
    for d in it {
        let n = d.name().unwrap_or_default();
        if n.to_lowercase().contains(&want.to_lowercase()) { return Some(d); }
    }
    None
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let out_want = args.get(1).cloned().unwrap_or_else(|| "Loopback".into());
    let in_want = args.get(2).cloned().unwrap_or_else(|| "Loopback".into());

    println!("=== LTC through a real audio device ===");
    let host = cpal::default_host();
    let out_dev = find(&host, &out_want, false).expect("output device not found");
    let in_dev = find(&host, &in_want, true).expect("input device not found");
    println!("out: {}", out_dev.name().unwrap_or_default());
    println!("in : {}", in_dev.name().unwrap_or_default());

    let out_cfg = out_dev.default_output_config().expect("out config");
    let in_cfg = in_dev.default_input_config().expect("in config");
    let sr = out_cfg.sample_rate().0;
    println!("out {} Hz {} ch | in {} Hz {} ch",
             sr, out_cfg.channels(), in_cfg.sample_rate().0, in_cfg.channels());

    let rate = Rate::FPS_30;
    // two seconds of timecode so the capture window is generous
    let frames: Vec<(u32, u32, u32, u32, bool)> =
        (0..60u32).map(|n| (0, 0, 10 + n / 30, n % 30, false)).collect();
    let mono = encode_sequence(&frames, sr, rate);
    println!("signal: {} samples ({:.2} s), {} frames encoded",
             mono.len(), mono.len() as f64 / sr as f64, frames.len());

    let pos = Arc::new(AtomicUsize::new(0));
    let done = Arc::new(AtomicBool::new(false));
    let out_ch = out_cfg.channels() as usize;
    let sig_for_out = mono.clone();
    let p2 = pos.clone();
    let d2 = done.clone();
    let out_stream = out_dev.build_output_stream(
        &out_cfg.config(),
        move |data: &mut [f32], _| {
            for f in data.chunks_mut(out_ch) {
                let i = p2.fetch_add(1, Ordering::Relaxed);
                let v = if i < sig_for_out.len() { sig_for_out[i] } else { 0.0 };
                for s in f.iter_mut() { *s = v; }
            }
            if p2.load(Ordering::Relaxed) >= sig_for_out.len() { d2.store(true, Ordering::Relaxed); }
        },
        |e| eprintln!("out err {e}"), None).expect("build out");

    let captured: Arc<Mutex<Vec<f32>>> = Arc::new(Mutex::new(Vec::new()));
    let cap = captured.clone();
    let in_ch = in_cfg.channels() as usize;
    let in_stream = in_dev.build_input_stream(
        &in_cfg.config(),
        move |data: &[f32], _| {
            let mut c = cap.lock().unwrap();
            for f in data.chunks(in_ch) {
                // fold to mono: LTC is usually on one channel only
                let v = f.iter().copied().fold(0.0f32, |a, b| if b.abs() > a.abs() { b } else { a });
                c.push(v);
            }
        },
        |e| eprintln!("in err {e}"), None).expect("build in");

    out_stream.play().expect("play out");
    in_stream.play().expect("play in");
    let t0 = Instant::now();
    while !done.load(Ordering::Relaxed) && t0.elapsed() < Duration::from_secs(15) {
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(400)); // let the tail arrive
    drop(out_stream);
    drop(in_stream);

    let samples = captured.lock().unwrap().clone();
    println!("captured {} samples ({:.2} s)", samples.len(),
             samples.len() as f64 / in_cfg.sample_rate().0 as f64);
    if samples.is_empty() { println!("RESULT: FAIL (no capture)"); std::process::exit(1); }

    let mut dec = LtcDecoder::new(in_cfg.sample_rate().0, rate);
    let mut got = Vec::new();
    for s in &samples { if let Some(f) = dec.push(*s) { got.push(f.to_string_tc()); } }
    println!("decoded {} frames from the captured signal", got.len());
    for (i, tc) in got.iter().take(8).enumerate() { println!("  [{i}] {tc}"); }
    if got.len() > 8 { println!("  ... {} more", got.len() - 8); }
    let ok = got.len() >= frames.len() / 2;
    println!("RESULT: {}", if ok { "PASS" } else { "FAIL" });
    if !ok { std::process::exit(1); }
}
