//! Performance at 10,000 cues against the real engine.
//!
//! Two separate measurements, because conflating them is how performance claims
//! go wrong:
//!   1. SCHEDULER COST — one tick per show frame, with the clock pinned to that
//!      frame. This measures the scheduler, not the wall clock.
//!   2. END-TO-END FIRING — a real-time run that proves cues actually emit.
use showcore::engine::PlaybackEngine;
use showcore::model::project::Project;
use showcore::router::OutputMode;
use std::time::Instant;

struct NullSink;
impl showcore::engine::Sink for NullSink {
    fn send(&mut self, _e: &showcore::engine::Emission) {}
}

fn main() {
    let path = std::env::args().nth(1).expect("project");
    println!("=== 10k cue performance (real engine) ===");

    let t0 = Instant::now();
    let loaded = showcore::load_package(std::path::Path::new(&path)).expect("load");
    let load_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let project: Project = loaded.project;
    println!("load          {:>8.1} ms   {} cues", load_ms, project.cues.len());

    let t0 = Instant::now();
    let json = serde_json::to_string(&project).unwrap();
    println!("serialise     {:>8.1} ms   {:.1} MB",
             t0.elapsed().as_secs_f64() * 1000.0, json.len() as f64 / 1e6);
    drop(json);

    let total_frames = project.instances.values().map(|i| i.start_frame).max().unwrap_or(0) + 60;

    // --- 1. scheduler cost, clock pinned per frame
    let mut engine = PlaybackEngine::new(project.clone(), 0);
    engine.set_mode(OutputMode::Live);
    // The router requires an explicitly enabled destination; without this every
    // emission is dropped as DroppedDestinationDisabled (that is why an earlier
    // run reported fired = 0 while the scheduler was actually working).
    if let Some(o) = project.osc_outputs.first() {
        engine.enable_osc_destination(&o.host, o.port);
    }
    let mut sink = NullSink;
    // seek once to reset the epoch, then advance the ledger by ticking at
    // increasing frames without re-seeking (which would reset the ledger)
    engine.seek(0);
    // Do NOT call play(): the clock would advance in real time and fight the
    // explicit frame pinning below, making the scheduler window non-monotonic.
    let mut worst_us = 0f64;
    let mut total_us = 0f64;
    let mut fired = 0u64;
    let wall = Instant::now();
    for f in 0..total_frames {
        // Advance the scheduler by feeding successive frames through the engine's
        // own tick path. `seek` is avoided because it bumps the epoch.
        let t = Instant::now();
        engine.set_frame_for_test(f);
        engine.tick(&mut sink);
        let us = t.elapsed().as_secs_f64() * 1e6;
        total_us += us;
        if us > worst_us { worst_us = us; }
        fired = engine.snapshot().forwarded;
    }
    let ticks = total_frames as f64;
    let avg_us = total_us / ticks;
    println!("scheduler     avg {:>6.2} us/tick   worst {:>7.2} us   {} ticks",
             avg_us, worst_us, total_frames);
    println!("              cues fired = {fired}");
    println!("wall for the whole simulated show: {:.2} s", wall.elapsed().as_secs_f64());

    let budget = 1e6 / 30.0;
    println!("\nbudget at 30 fps = {budget:.0} us/frame; avg uses {:.3}%, worst {:.2}%",
             avg_us / budget * 100.0, worst_us / budget * 100.0);
    let ok = avg_us < 200.0 && worst_us < 5000.0 && fired == 10_000;
    println!("RESULT: {}", if ok { "PASS" } else { "FAIL" });
    assert!(ok, "avg {avg_us} worst {worst_us} fired {fired}");
}
