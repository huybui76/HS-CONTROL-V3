//! Worst-case render time against the device deadline.
//!
//! Being allocation-free is necessary but not sufficient: a callback still has to
//! finish well inside the device period. This measures the real distribution of
//! render_at() durations across the configurations a show actually produces, and
//! compares the worst case to a 10.67 ms deadline (512 frames at 48 kHz).
use showcore::audio::mixer::{Mixer, Voice};
use showcore::audio::source::{SourceFormat, ToneSource};
use showcore::time::Rate;
use std::time::Instant;

fn run(label: &str, voices: usize, resample: bool, blocks: usize) -> f64 {
    let rate = Rate::FPS_30;
    let dev_sr = 48_000u32;
    let mut mix = Mixer::new(rate);
    for i in 0..voices {
        // a third at 44.1 kHz forces the sinc resampler
        let src_sr = if resample && i % 3 == 0 { 44_100 } else { dev_sr };
        let fmt = SourceFormat { sample_rate: src_sr, channels: 2 };
        let mut v = Voice::new(
            format!("v{i}"),
            Box::new(ToneSource::new(fmt, src_sr as u64 * 60, 200.0 + i as f64 * 37.0)),
            (i as u64 % 20) * 3,
        );
        v.gain = 0.05;
        mix.add_voice(v);
    }
    // Declare the device rate BEFORE adding work, so resamplers are built here
    // rather than inside the callback.
    mix.set_device_rate(dev_sr, showcore::audio::resample::Quality::Best);
    mix.prepare_resamplers();
    let mut out = vec![0.0f32; 512 * 2];
    // warm up
    for k in 0..16 { mix.render_at(k as f64 * 0.01, &mut out, 2, dev_sr); }

    let mut times = Vec::with_capacity(blocks);
    let mut pos = 0.16;
    for _ in 0..blocks {
        pos += 512.0 / dev_sr as f64 * 30.0;
        let t = Instant::now();
        mix.render_at(pos, &mut out, 2, dev_sr);
        times.push(t.elapsed().as_secs_f64() * 1e3);
    }
    times.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = times.len();
    let p50 = times[n / 2];
    let p99 = times[(n as f64 * 0.99) as usize];
    let max = times[n - 1];
    let deadline = 512.0 / dev_sr as f64 * 1e3;
    println!("  {:<26} voices {:>3}  p50 {:>6.3} ms  p99 {:>6.3} ms  max {:>6.3} ms  ({:>5.1}% of {:.2} ms)",
             label, voices, p50, p99, max, max / deadline * 100.0, deadline);
    max
}

fn main() {
    println!("=== render_at worst case vs a 10.67 ms device deadline ===");
    let cases = [
        ("1 voice, same rate", 1, false),
        ("8 voices, same rate", 8, false),
        ("32 voices, same rate", 32, false),
        ("8 voices, 1/3 resampled", 8, true),
        ("32 voices, 1/3 resampled", 32, true),
    ];
    let mut worst = 0f64;
    for (label, v, r) in cases {
        worst = worst.max(run(label, v, r, 1000));
    }
    let deadline = 512.0 / 48_000.0 * 1e3;
    println!("\n  worst observed {worst:.3} ms = {:.1}% of the {deadline:.2} ms budget",
             worst / deadline * 100.0);
    // A callback should use a small fraction of its budget; anything over half is
    // asking for trouble on a loaded machine.
    let ok = worst < deadline * 0.5;
    println!("  RESULT: {}", if ok { "PASS (< 50% of the deadline)" } else { "FAIL" });
    if !ok { std::process::exit(1); }
}
