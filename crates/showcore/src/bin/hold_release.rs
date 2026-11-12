//! A hold that is not released leaves a downstream layer stuck on. The release
//! must happen on STOP, PAUSE and SEEK, not only on stop.
use showcore::engine::PlaybackEngine;
use showcore::model::cue::{Cue, CueMode, OscArg};
use showcore::model::project::Project;
use showcore::router::OutputMode;
use showcore::time::Rate;

struct NullSink;
impl showcore::engine::Sink for NullSink {
    fn send(&mut self, _e: &showcore::engine::Emission) {}
}

fn engine_with_hold() -> PlaybackEngine {
    let mut p = Project::new("hold");
    let mut c = Cue::new("h", "hold");
    c.default_mode = CueMode::Hold;
    c.osc_address = "/test/hold".into();
    c.default_args = vec![OscArg::Int(1)];
    c.default_duration_frames = 10_000;   // long enough that only an explicit action ends it
    c.folder_id = Some("main".into());
    p.add_cue_to_folder(c, "main").unwrap();
    let cue = p.cues.get("h").unwrap().clone();
    p.add_instance(showcore::model::instance::CueInstance::from_cue("i-h", &cue, 0, "v1")).unwrap();
    // Project::new() ships outputs disabled, which is correct: a new show must not
    // transmit until the operator enables an output. Enable it for this test.
    for o in p.osc_outputs.iter_mut() { o.enabled = true; }
    let mut e = PlaybackEngine::new(p, 0);
    e.play_song(Some("main".into()));
    e.set_mode(OutputMode::Live);
    // enable the port the project actually routes to, otherwise every emission is
    // dropped as DroppedDestinationDisabled
    let port = e.project_osc_ports().first().copied().unwrap_or(7001);
    e.enable_osc_destination("127.0.0.1", port);
    e
}

fn main() {
    let mut fails = 0;
    let mut check = |name: &str, ok: bool, detail: String| {
        println!("  [{}] {:<40} {}", if ok { "PASS" } else { "FAIL" }, name, detail);
        if !ok { fails += 1; }
    };

    // establish a hold, then end it three different ways
    for action in ["stop", "pause", "seek"] {
        let mut e = engine_with_hold();
        e.seek(0);
        e.play();
        let mut sink = NullSink;
        // First tick at frame 0 so the cue (also at frame 0) is inside the window.
        e.set_frame_for_test(0);
        e.tick(&mut sink);
        // Then advance so the hold is genuinely active before the action.
        e.set_frame_for_test(2);
        e.tick(&mut sink);
        let held_before = e.active_holds();
        if std::env::var("DBG").is_ok() {
            println!("    [dbg] before {action}: active_holds={held_before}");
        }
        match action {
            "stop" => e.stop(),
            "pause" => e.pause(),
            "seek" => e.seek(500),
            _ => unreachable!(),
        }
        // Count the actual HoldEnd emissions: stop() also resets the scheduler, so
        // active_holds() alone cannot tell "released" from "dropped on the floor".
        if std::env::var("DBG").is_ok() {
            println!("    [dbg] queued={} ports={:?} mode={:?}",
                     e.pending_release_count(), e.project_osc_ports(), e.mode());
        }
        let sent = e.tick(&mut sink);
        let released = sent.iter().any(|em| {
            matches!(em.kind, showcore::engine::EmissionKind::HoldEnd)
        });
        let held_after = e.active_holds();
        // `held_after` is not a reliable signal for stop(): returning to frame 0
        // lets the next tick re-register the hold, which is intended. The HoldEnd
        // emission is what proves the downstream was told to let go.
        let ok = held_before >= 1 && released
            && (action == "stop" || held_after == 0);
        check(&format!("hold released on {action}"), ok,
              format!("held {held_before} -> {held_after}, HoldEnd emitted {released}"));
    }

    // a hold must also survive an unrelated tick (not released prematurely)
    {
        let mut e = engine_with_hold();
        e.seek(0);
        e.play();
        let mut sink = NullSink;
        e.set_frame_for_test(0);
        e.tick(&mut sink);
        let a = e.active_holds();
        e.set_frame_for_test(2);
        e.tick(&mut sink);
        check("hold stays held across ticks", e.active_holds() == a && a >= 1,
              format!("{a} -> {}", e.active_holds()));
    }

    println!("\nRESULT: {}", if fails == 0 { "PASS" } else { "FAIL" });
    if fails > 0 { std::process::exit(1); }
}
