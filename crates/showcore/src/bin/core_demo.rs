//! Interactive proof-of-behaviour harness for the core (Phase 3 evidence).
use showcore::{OutputMode, OutputRouter, Rate, ShowClock, Timecode};
use std::time::{Duration, Instant};

fn main() {
    println!("=== showcore Phase 3 behaviour demo ===");

    // --- timecode table across rates, incl. drop-frame
    println!("\n-- timecode at frame 1800 --");
    for (label, rate, df) in [
        ("30", Rate::FPS_30, false),
        ("25", Rate::FPS_25, false),
        ("24", Rate::FPS_24, false),
        ("23.976", Rate::FPS_23_976, false),
        ("29.97 NDF", Rate::FPS_29_97, false),
        ("29.97 DF", Rate::FPS_29_97, true),
    ] {
        let tc: Timecode = showcore::time::frames_to_timecode(1800, rate, df).unwrap();
        println!("  {label:<10} -> {tc}");
    }

    println!("\n-- 29.97 DF: one hour of frames --");
    let r = Rate::FPS_29_97;
    let one_hour = showcore::time::timecode_to_frames(
        showcore::time::parse_timecode("01:00:00;00", r).unwrap(), r).unwrap();
    println!("  01:00:00;00 == {one_hour} frames (expected 107892)");
    println!("  frame {one_hour} -> {}", showcore::time::frames_to_timecode(one_hour, r, true).unwrap());

    // --- clock behaviour
    println!("\n-- clock: play 500ms, pause 500ms, resume 500ms --");
    let mut clk = ShowClock::new(Rate::FPS_30);
    clk.play();
    std::thread::sleep(Duration::from_millis(500));
    let after_play = clk.frame();
    clk.pause();
    let at_pause = clk.frame();
    std::thread::sleep(Duration::from_millis(500));
    let after_pause = clk.frame();
    clk.play();
    std::thread::sleep(Duration::from_millis(500));
    let after_resume = clk.frame();
    println!("  after 500ms play   : frame {after_play} ({:.1} expected)", 15.0);
    println!("  at pause           : frame {at_pause}");
    println!("  after 500ms paused : frame {after_pause}  (drift {} frames)", after_pause as i64 - at_pause as i64);
    println!("  after 500ms resume : frame {after_resume}  (added {} frames, ~15 expected)", after_resume as i64 - at_pause as i64);

    // --- epoch invalidation
    println!("\n-- epoch invalidation --");
    let e0 = clk.epoch();
    clk.seek(1000);
    println!("  epoch {} -> {} after seek(1000); frame now {}", e0, clk.epoch(), clk.frame());

    // --- router safety
    println!("\n-- output router --");
    let mut router = OutputRouter::new();
    let dest = showcore::router::Destination::Osc { host: "127.0.0.1".into(), port: 7001 };
    router.enable_destination(OutputRouter::destination_key(&dest));
    println!("  mode={:?}  route={:?} (must drop)", router.mode(), router.route(&dest));
    router.set_mode(OutputMode::Live);
    println!("  mode={:?}  route={:?} (must forward)", router.mode(), router.route(&dest));
    println!("  stats={:?}", router.stats());

    // --- steady-state drift check over 10s
    println!("\n-- 10s steady-state drift --");
    let mut c2 = ShowClock::new(Rate::FPS_30);
    c2.play();
    let t0 = Instant::now();
    std::thread::sleep(Duration::from_secs(10));
    let wall = t0.elapsed().as_secs_f64();
    let expected = wall * 30.0;
    let got = c2.frame() as f64;
    println!("  wall={wall:.4}s expected={expected:.1} got={got:.0} drift={:+.0} frames", got - expected);
}
