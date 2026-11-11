//! Does SLEW actually converge? Start the transport with a small persistent
//! offset and check that chase closes it without ever seeking.
use showcore::chase::{ChaseAction, ChaseConfig, Chaser};
use showcore::engine::PlaybackEngine;
use showcore::model::project::Project;
use showcore::time::Rate;
use std::time::{Duration, Instant};

fn main() {
    println!("=== chase SLEW convergence (external timeline 0.5% fast) ===");
    let mut engine = PlaybackEngine::new(Project::new("slew"), 0);
    engine.set_rate(Rate::FPS_30);
    let mut chaser = Chaser::new(ChaseConfig::default());

    // The incoming timecode is permanently 6 frames ahead of us: inside the jump
    // threshold (12) so it must be corrected by slewing, never by seeking.
    let offset_frames = 6u64;
    engine.seek(0);
    engine.play();

    let frame_dt = Duration::from_secs_f64(1.0 / 30.0);
    let mut t = Instant::now();
    let mut jumps_after_acquire = 0;
    let mut acquired = false;
    let mut slews = 0;
    let mut first_err = None;
    let mut last_err = 0i64;
    for i in 0..300u64 {          // 10 seconds of show
        t += frame_dt;
        let now = Instant::now();
        if t > now { std::thread::sleep(t - now); }
        let local = engine.clock().frame();
        // External timecode: independent timeline running 0.5% fast. The transport
        // follows its own clock, so an offset builds up continuously and only
        // slewing can hold it inside the lock window.
        let incoming = ((i as f64) * 1.005).round() as u64 + offset_frames;
        let err = incoming as i64 - local as i64;
        if first_err.is_none() { first_err = Some(err); }
        last_err = err;
        match chaser.on_frame(local, incoming, true) {
            ChaseAction::Jump(x) => {
                engine.seek(x);
                if acquired { jumps_after_acquire += 1; }
                acquired = true;
            }
            ChaseAction::Slew(scale) => {
                let ppm = ((scale - 1.0) * 1_000_000.0).round() as i64;
                engine.clock_mut().set_rate_trim_ppm(ppm);
                slews += 1;
            }
            ChaseAction::Hold => {
                if engine.clock().rate_trim_ppm() != 0 { engine.clock_mut().set_rate_trim_ppm(0); }
            }
            _ => {}
        }
        if i % 60 == 0 {
            println!("  t={:>4.1}s  local={:<5} err={:<3} trim={:<7} state={:?}",
                     i as f64 / 30.0, local, err, engine.clock().rate_trim_ppm(), chaser.state());
        }
    }
    println!("\n  first offset = {first_err:?} frames");
    println!("  last offset  = {last_err} frames");
    println!("  jumps after acquisition = {jumps_after_acquire} (must be 0)");
    println!("  slews = {slews}");
    println!("  final trim = {} ppm", engine.clock().rate_trim_ppm());
    let corrected = last_err.abs() < first_err.unwrap().abs();
    println!("\nRESULT: {}", if jumps_after_acquire == 0 && corrected { "PASS" } else { "FAIL" });
    println!("  no seek after acq : {}", jumps_after_acquire == 0);
    println!("  offset reduced    : {corrected}");
}
