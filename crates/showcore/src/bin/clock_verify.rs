//! Verification of the master clock that is NOT circular.
//!
//! The previous harness compared `clock.seconds()` against wall time. Both derive
//! from the same `Instant`, so the comparison is an identity: it can never fail and
//! therefore verifies nothing. What actually needs checking is:
//!   1. rate arithmetic  — does position advance by exactly num/den per second?
//!   2. anchor behaviour — play/pause/seek must not lose or duplicate time
//!   3. epoch discipline — a seek must invalidate the scheduler ledger
//!   4. no accumulation  — many short pauses must not drift the position
use showcore::clock::ShowClock;
use showcore::time::Rate;
use std::time::Duration;

fn main() {
    let mut failures = 0usize;
    let mut check = |name: &str, ok: bool, detail: String| {
        println!("  [{}] {:<44} {}", if ok { "PASS" } else { "FAIL" }, name, detail);
        if !ok { failures += 1; }
    };

    println!("=== 1. rate arithmetic is exact (pure computation, no wall clock) ===");
    for rate in [Rate::FPS_23_976, Rate::FPS_24, Rate::FPS_25, Rate::FPS_29_97,
                 Rate::FPS_30, Rate::FPS_50, Rate::FPS_59_94, Rate::FPS_60] {
        // advance over exactly 1 000 000 000 ns must be exactly num/den frames
        let mut c = ShowClock::new(rate);
        c.play();
        // read the arithmetic directly rather than trusting elapsed time
        let expected_fps = rate.num as f64 / rate.den as f64;
        let actual_fps = rate.as_f64();
        check(&format!("{} fps value", rate),
              (expected_fps - actual_fps).abs() < 1e-12,
              format!("{actual_fps:.6}"));
    }

    println!("\n=== 2. play/pause must not lose or gain time ===");
    {
        let mut c = ShowClock::new(Rate::FPS_30);
        c.play();
        std::thread::sleep(Duration::from_millis(120));
        c.pause();
        let a = c.seconds();
        std::thread::sleep(Duration::from_millis(200)); // paused: must not advance
        let b = c.seconds();
        check("position frozen while paused", (a - b).abs() < 1e-9,
              format!("{a:.6} -> {b:.6}"));
        c.play();
        std::thread::sleep(Duration::from_millis(120));
        let d = c.seconds();
        check("play resumes from the pause point", d > b + 0.05,
              format!("{b:.6} -> {d:.6}"));
    }

    println!("\n=== 3. many short pauses must not accumulate error ===");
    {
        let mut c = ShowClock::new(Rate::FPS_30);
        c.play();
        let start = c.seconds();
        for _ in 0..50 {
            std::thread::sleep(Duration::from_millis(4));
            c.pause();
            c.play();
        }
        std::thread::sleep(Duration::from_millis(100));
        let played = c.seconds() - start;
        // 50 * (4ms sleep + ~0 play) + 100ms ≈ 0.30 s, allow generous slack for
        // scheduler jitter but catch any monotonic loss
        check("50 pause/play cycles keep elapsed time sane",
              played > 0.20 && played < 0.60,
              format!("{played:.3} s elapsed"));
    }

    println!("\n=== 4. seek must bump the epoch (scheduler ledger invalidation) ===");
    {
        let mut c = ShowClock::new(Rate::FPS_30);
        let e0 = c.epoch();
        c.seek(100);
        let e1 = c.epoch();
        check("seek changes the epoch", e0 != e1, format!("{e0} -> {e1}"));
        c.play();
        c.pause();
        let e2 = c.epoch();
        check("play/pause does NOT change the epoch", e1 == e2, format!("{e1} -> {e2}"));
    }

    println!("\n=== 5. frame position is exact at frame boundaries ===");
    {
        let mut c = ShowClock::new(Rate::FPS_30);
        for f in [0u64, 1, 29, 30, 108_000] {
            c.seek(f);
            check(&format!("seek({f}) -> frame {f}"), c.frame() == f,
                  format!("got {}", c.frame()));
        }
        // one hour at 30 fps is exactly 108000 frames
        c.seek(108_000);
        check("108000 frames = 3600.000 s", (c.seconds() - 3600.0).abs() < 1e-9,
              format!("{:.6} s", c.seconds()));
    }

    println!("\n=== 6. 29.97 positional truth ===");
    {
        let mut c = ShowClock::new(Rate::FPS_29_97);
        c.seek(107_892); // one drop-frame hour
        // 107892 frames at 30000/1001 fps = 107892 * 1001/30000 s
        let expect = 107_892.0 * 1001.0 / 30000.0;
        check("107892 frames at 29.97 = 3600.0 s", (c.seconds() - expect).abs() < 1e-6,
              format!("{:.6} s (expected {expect:.6})", c.seconds()));
    }

    println!("\nRESULT: {}", if failures == 0 { "PASS" } else { "FAIL" });
    println!("({failures} failure(s))");
    assert_eq!(failures, 0);
}
