//! Phase 43 — one-hour endurance.
//!
//! Runs the real engine for a full hour and samples the things that decay over long
//! sessions: clock drift against wall time, scheduler latency, memory growth, and
//! whether every cue that should fire fired exactly once.
//!
//! Usage: endurance [--minutes N] [--cues N] [--rate 29.97|30]
use showcore::engine::{Emission, PlaybackEngine, Sink};

/// Counts what the engine emits, so "every cue fired exactly once" is measured
/// rather than inferred from the scheduler.
#[derive(Default)]
struct CountingSink {
    n: usize,
    /// Distinct cue ids that produced at least one emission.
    ids: std::collections::HashSet<String>,
    /// Cue ids that produced more than one emission (hold cues legitimately do).
    multi: std::collections::HashSet<String>,
}
impl Sink for CountingSink {
    fn send(&mut self, e: &Emission) {
        self.n += 1;
        if !self.ids.insert(e.cue_id.clone()) { self.multi.insert(e.cue_id.clone()); }
    }
}
use showcore::model::cue::{Cue, CueMode, OscArg};
use showcore::model::project::{MediaRef, Project};
use showcore::model::timeline::Folder;
use showcore::model::timeline::Clip;
use showcore::time::Rate;
use std::time::{Duration, Instant};

fn rss_kb() -> u64 {
    // macOS: read the resident set size from ps for our own pid.
    let pid = std::process::id();
    let out = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &pid.to_string()])
        .output().ok();
    out.and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(0)
}

struct Sample {
    minute: f64,
    frames: u64,
    drift_ms: f64,
    fired: usize,
    rss_mb: f64,
    worst_tick_us: f64,
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let get = |name: &str, dflt: &str| -> String {
        args.iter().position(|a| a == name)
            .and_then(|i| args.get(i + 1)).cloned().unwrap_or_else(|| dflt.into())
    };
    let minutes: f64 = get("--minutes", "60").parse().unwrap_or(60.0);
    let n_cues: u64 = get("--cues", "500").parse().unwrap_or(500);
    let rate_name = get("--rate", "29.97");
    let rate = if rate_name == "30" { Rate::FPS_30 } else { Rate::FPS_29_97 };
    let fps = rate.num as f64 / rate.den as f64;

    println!("=== Phase 43 endurance ===");
    println!("duration : {minutes} min");
    println!("rate     : {}/{} = {fps:.6} fps", rate.num, rate.den);
    println!("cues     : {n_cues}");
    println!("pid      : {}\n", std::process::id());

    // Build a project that exercises the whole path: cues spread across the hour,
    // a folder, and an audio clip.
    let mut p = Project::new("endurance");
    p.rate = rate;
    p.media.push(MediaRef {
        id: "m1".into(), name: "tone.wav".into(),
        relative_path: "media/m1.wav".into(), original_path: None,
        sha256: Some("aa".into()), duration_secs: 3600.0, sample_rate: 48_000,
    });
    let total_frames = (minutes * 60.0 * fps) as u64;
    let step = (total_frames / n_cues).max(1);

    let mut f = Folder::new("main", "Bài 1");
    f.children.clear();
    p.folders.clear();
    p.folders.push(f);
    p.active_folder_id = "main".into();

    for i in 0..n_cues {
        let id = format!("cue-{i}");
        let mut c = Cue::new(&id, format!("Cue {i}"));
        c.mode = if i % 17 == 0 { CueMode::Hold } else { CueMode::Trigger };
        c.osc_address = "/composition/layers/1/clips/1/connect".into();
        c.args = vec![OscArg::Int(1)];
        c.trigger_frame = i * step;
        c.placed = true;
        p.cues.insert(id.clone(), c);
        p.folders[0].children.push(id.clone());
        let mut cl = Clip::new(&format!("clip-{i}"), "v1", i * step, 0);
        cl.cue_id = Some(id);
        p.clips.insert(cl.id.clone(), cl);
    }
    let mut ac = Clip::new("clip-audio", "a1", 0, (minutes * 60.0 * fps) as u64);
    ac.media_id = Some("m1".into());
    p.clips.insert("clip-audio".into(), ac);

    p.osc_outputs[0].enabled = true;
      // default output ships disabled
    let mut eng = PlaybackEngine::new(p, 2);
    eng.set_mode(showcore::router::OutputMode::Live);
    // The router tracks enabled destinations separately from the project's targets.
    eng.router_mut().enable_destination("osc:127.0.0.1:7001");
    eng.set_rate(rate);
    eng.play();

    let start = Instant::now();
    let start_frame = eng.clock().frame();
    let mut samples: Vec<Sample> = Vec::new();
    let mut next_sample = 60.0_f64;         // first sample at 1 minute
    let mut fired_seen = 0usize;
    let mut worst_tick_us = 0.0_f64;
    // Fixed-size log-scale histogram: 64 buckets, constant memory regardless of run
    // length. (Storing every tick sample cost 27 MB per hour and mimicked a leak.)
    const BUCKETS: usize = 256;
    let mut hist = [0u64; BUCKETS];
    let mut tick_total: u64 = 0;
    let mut ticks: u64 = 0;
    let mut sink = CountingSink::default();

    // Tick at ~1 kHz: far faster than 30 fps, so the scheduler is not the bottleneck
    // and a missed window would show up as a late tick.
    let tick_hz = 1000.0;
    let tick_dur = Duration::from_secs_f64(1.0 / tick_hz);
    let mut next_tick = Instant::now();


    loop {
        let elapsed = start.elapsed().as_secs_f64();
        if elapsed >= minutes * 60.0 { break; }

        let t0 = Instant::now();
        let fired = eng.tick(&mut sink);

        let dt = t0.elapsed().as_secs_f64() * 1e6;
        if dt > worst_tick_us { worst_tick_us = dt; }
        tick_total += 1;
        let slot = if dt <= 0.0 { 0 }
            else { ((dt.log2() * 32.0).round() as usize + 128).min(BUCKETS - 1) };
        hist[slot] += 1;
        fired_seen = sink.n;
        ticks += 1;

        if elapsed >= next_sample {
            let wall_frames = elapsed * fps;
            // Sub-frame precision: frame() alone truncates and turns the remainder
            // into a fake drift of up to one frame.
            let pos = eng.clock().position();
            let precise = pos.as_f64();
            let actual = precise - start_frame as f64;
            let drift_ms = (actual - wall_frames) / fps * 1000.0;
            samples.push(Sample {
                minute: (elapsed / 60.0 * 10.0).round() / 10.0,
                frames: actual as u64,
                drift_ms,
                fired: fired_seen,
                rss_mb: rss_kb() as f64 / 1024.0,
                worst_tick_us,
            });
            println!(
                "min {:5.1}  frames {:>10}  drift {:>+8.2} ms  fired {:>6}  rss {:>6.1} MB  worst tick {:>7.1} us",
                elapsed / 60.0, actual as u64, drift_ms, fired_seen,
                samples.last().unwrap().rss_mb, worst_tick_us
            );
            next_sample += 60.0;
        }

        next_tick += tick_dur;
        let now = Instant::now();
        if next_tick > now { std::thread::sleep(next_tick - now); } else { next_tick = now; }
    }

    eng.stop();
    let total = start.elapsed().as_secs_f64();

    println!("\n=== RESULT ===");
    let mut fails = 0;
    let mut check = |n: &str, ok: bool, d: String| {
        println!("  [{}] {:<44} {}", if ok { "PASS" } else { "FAIL" }, n, d);
        if !ok { fails += 1; }
    };

    let last = samples.last().expect("at least one sample");
    let distinct = sink.ids.len();
    let hold_count = (0..n_cues).filter(|i| i % 17 == 0).count();
    check("every cue fired", distinct == n_cues as usize,
          format!("{distinct} distinct of {n_cues}"));
    check("only hold cues emit twice",
          sink.multi.len() <= hold_count,
          format!("{} cue(s) emitted twice, {hold_count} hold cue(s)", sink.multi.len()));
    check("total emissions match the mode mix",
          fired_seen == (n_cues as usize - hold_count) + hold_count * 2,
          format!("{fired_seen} = {} trigger + {} hold x2",
                  n_cues as usize - hold_count, hold_count));
    check("clock drift under 100 ms over the run", last.drift_ms.abs() < 100.0,
          format!("{:+.2} ms", last.drift_ms));
    check("drift does not grow with time",
          samples.len() < 2 || (samples.last().unwrap().drift_ms.abs()
              <= samples[0].drift_ms.abs() + 50.0),
          format!("first {:+.1} last {:+.1} ms",
                  samples[0].drift_ms, last.drift_ms));
    let rss_first = samples[0].rss_mb;
    let rss_last = last.rss_mb;
    check("memory stable (growth < 50 MB)", rss_last - rss_first < 50.0,
          format!("{rss_first:.1} -> {rss_last:.1} MB"));
    let quantile = |q: f64| -> f64 {
        let target = (tick_total as f64 * q) as u64;
        let mut acc = 0u64;
        for (i, &c) in hist.iter().enumerate() {
            acc += c;
            if acc >= target {
                // bucket i covers [2^((i-128)/32), 2^((i-127)/32))
                return 2f64.powf((i as f64 - 128.0) / 32.0);
            }
        }
        worst_tick_us
    };
    let (p50, p99, p999) = (quantile(0.50), quantile(0.99), quantile(0.999));
    check("median tick under 100 us", p50 < 100.0, format!("{p50:.1} us"));
    check("p99 tick under 1 ms", p99 < 1000.0, format!("{p99:.1} us"));
    check("p99.9 tick under 5 ms", p999 < 5000.0, format!("{p999:.1} us"));
    println!("  tick distribution: p50 {p50:.1} us  p99 {p99:.1} us  p99.9 {p999:.1} us  max {worst_tick_us:.1} us  (n={tick_total})");

    println!("\n  wall clock : {:.1} s", total);
    println!("  ticks      : {ticks}");
    println!("  fired      : {fired_seen}");
    println!("RESULT: {}", if fails == 0 { "PASS" } else { "FAIL" });
    if fails > 0 { std::process::exit(1); }
}
