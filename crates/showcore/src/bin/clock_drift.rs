//! Does the master clock hold rate at every supported rate?
//!
//! First attempt measured `frame()` deltas over 1.5 s. At 23.976 fps that is only
//! ~35 frames, so one-frame quantisation alone is 2.8% — 27 000 ppm of pure
//! measurement noise that looked like catastrophic drift. The clock tracks
//! position to 1e-9 of a frame, so the honest measurement is `seconds()`.
use showcore::clock::ShowClock;
use showcore::time::Rate;
use std::time::{Duration, Instant};

fn main() {
    println!("=== master clock rate accuracy (sub-frame measurement) ===");
    println!("{:>9} {:>12} {:>12} {:>12}", "rate", "wall s", "show s", "err ppm");
    let mut worst = 0f64;
    for rate in [Rate::FPS_23_976, Rate::FPS_24, Rate::FPS_25, Rate::FPS_29_97,
                 Rate::FPS_30, Rate::FPS_50, Rate::FPS_59_94, Rate::FPS_60] {
        let mut c = ShowClock::new(rate);
        c.play();
        std::thread::sleep(Duration::from_millis(200)); // settle
        let t0 = Instant::now();
        let s0 = c.seconds();
        while t0.elapsed() < Duration::from_millis(2000) {
            std::thread::sleep(Duration::from_millis(2));
        }
        let wall = t0.elapsed().as_secs_f64();
        let show = c.seconds() - s0;
        let ppm = (show - wall) / wall * 1e6;
        if ppm.abs() > worst.abs() { worst = ppm; }
        println!("{:>9} {:>12.6} {:>12.6} {:>12.1}   (1 h: {:.1} ms)",
                 format!("{}", rate), wall, show, ppm, ppm / 1e6 * 3600.0 * 1000.0);
    }
    println!("\nworst = {worst:.1} ppm  (= {:.4}% rate error)", worst / 1e4);
    // The clock derives position from the monotonic clock by integer arithmetic,
    // so the only real error is scheduling jitter in when we sample it.
    let ok = worst.abs() < 500.0;
    println!("RESULT: {}", if ok { "PASS (< 500 ppm)" } else { "FAIL" });
    assert!(ok);
}
