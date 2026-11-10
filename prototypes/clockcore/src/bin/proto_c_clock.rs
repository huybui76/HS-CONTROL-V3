//! Prototype C — master playback clock accuracy.
//! Measures drift and jitter of a monotonic rational clock over 1/5/30/60 minutes.
use clockcore::{RationalRate, ShowClock};
use std::time::{Duration, Instant};

fn run(minutes: f64, rate: RationalRate, label: &str, hz: f64) {
    let mut clk = ShowClock::new(rate);
    clk.play();
    let t0 = Instant::now();
    let dur = Duration::from_secs_f64(minutes * 60.0);
    let period = Duration::from_secs_f64(1.0 / hz);

    // expected frames at the wall-clock end, computed independently from `frame()`
    let expected_frames = dur.as_secs_f64() * rate.fps();

    let mut samples: u64 = 0;
    let mut last_frame = 0u64;
    let mut intervals: Vec<f64> = Vec::new();
    let mut last_change: Option<Instant> = None;
    let mut max_interval_ns: u64 = 0;

    while t0.elapsed() < dur {
        let f = clk.frame();
        samples += 1;
        if f != last_frame {
            if let Some(prev) = last_change {
                let d = prev.elapsed().as_nanos() as f64;
                if intervals.len() < 2_000_000 { intervals.push(d); }
                if d as u64 > max_interval_ns { max_interval_ns = d as u64; }
            }
            last_change = Some(Instant::now());
            last_frame = f;
        }
        std::thread::sleep(period);
    }

    let observed_frames = clk.frame() as f64;
    let wall = t0.elapsed().as_secs_f64();
    let drift_frames = observed_frames - expected_frames;
    let err_pct = 100.0 * (observed_frames - expected_frames) / expected_frames;

    intervals.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = intervals.len();
    let pct = |p: f64| -> f64 {
        if n == 0 { 0.0 } else { intervals[((n as f64 * p / 100.0) as usize).min(n - 1)] }
    };
    let mean = if n > 0 { intervals.iter().sum::<f64>() / n as f64 } else { 0.0 };
    let var = if n > 0 { intervals.iter().map(|x| (x - mean) * (x - mean)).sum::<f64>() / n as f64 } else { 0.0 };
    let sd = var.sqrt();
    let nominal_ns = rate.secs_per_frame() * 1e9;

    println!(
        "{label:<10} dur={:>5.0}s fps={:<8.5} samples={:<8} intervals={:<8} \
         wall={:.3}s frames={:.0} expected={:.1} drift={:+.3} fr ({:+.5}%) \
         tick mean={:.3}ms sd={:.3}ms p50={:.3}ms p99={:.3}ms p99.9={:.3}ms max={:.3}ms nominal={:.3}ms",
        minutes * 60.0, rate.fps(), samples, n,
        wall, observed_frames, expected_frames, drift_frames, err_pct,
        mean / 1e6, sd / 1e6, pct(50.0) / 1e6, pct(99.0) / 1e6, pct(99.9) / 1e6,
        max_interval_ns as f64 / 1e6, nominal_ns / 1e6
    );
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let quick = args.iter().any(|a| a == "--quick");
    // 29.97 = 30000/1001 exactly
    let rates = [
        ("30fps", RationalRate::new(30, 1)),
        ("29.97df", RationalRate::new(30000, 1001)),
        ("25fps", RationalRate::new(25, 1)),
        ("23.976", RationalRate::new(24000, 1001)),
    ];
    if quick {
        for (lbl, r) in rates { run(0.1, r, lbl, 2000.0); }
        return;
    }
    println!("=== Prototype C: master clock drift/jitter (tick sampled at 1 kHz) ===");
    for (lbl, r) in rates {
        run(1.0, r, lbl, 1000.0);
    }
    for mins in [1.0, 5.0, 30.0, 60.0] {
        println!("--- 30fps @ {mins} min ---");
        run(mins, RationalRate::new(30, 1), "30fps", 1000.0);
    }
}
