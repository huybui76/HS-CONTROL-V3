//! Phase 49 — performance profiling across scale.
//!
//! Rather than one headline number, this measures each operation at several sizes so
//! growth can be seen: is the cost linear, and where does it stop being acceptable?
use showcore::edit::{self, Clipboard};
use showcore::engine::PlaybackEngine;
use showcore::model::cue::{Cue, CueMode, OscArg};
use showcore::model::project::{MediaRef, Project};
use showcore::model::timeline::Clip;
use showcore::scheduler::CueScheduler;
use showcore::time::Rate;
use std::time::Instant;

fn build(n: usize) -> Project {
    let mut p = Project::new("perf");
    p.rate = Rate::FPS_29_97;
    p.media.push(MediaRef {
        id: "m1".into(), name: "t.wav".into(), relative_path: "media/m1.wav".into(),
        original_path: None, sha256: None, duration_secs: 3600.0, sample_rate: 48_000,
    });
    p.folders[0].children.clear();
    for i in 0..n {
        let id = format!("cue-{i}");
        let mut c = Cue::new(&id, format!("Cue {i}"));
        c.mode = if i % 17 == 0 { CueMode::Hold } else { CueMode::Trigger };
        c.osc_address = "/composition/layers/1/clips/1/connect".into();
        c.args = vec![OscArg::Int(1)];
        c.trigger_frame = (i as u64) * 13;
        c.placed = true;
        p.cues.insert(id.clone(), c);
        p.folders[0].children.push(id.clone());
        let mut cl = Clip::new(&format!("clip-{i}"), "v1", (i as u64) * 13, 0);
        cl.cue_id = Some(id);
        p.clips.insert(cl.id.clone(), cl);
    }
    p
}

fn time<F: FnMut()>(iters: usize, mut f: F) -> f64 {
    // one warm-up pass so allocator and caches settle before timing
    f();
    let t = Instant::now();
    for _ in 0..iters { f(); }
    t.elapsed().as_secs_f64() * 1e6 / iters as f64
}

fn main() {
    let scales = [100usize, 1_000, 10_000, 50_000];
    println!("=== Phase 49 — profiling across scale ===\n");

    println!("scheduler tick (frames advanced per call = 1)");
    println!("{:>9} {:>12} {:>12} {:>10}", "cues", "first tick", "steady tick", "growth");
    let mut prev = 0.0_f64;
    for &n in &scales {
        let p = build(n);
        // first tick builds the index
        let mut s = CueScheduler::new(2);
        let t0 = Instant::now();
        let _ = s.advance(&p, 0);
        let first = t0.elapsed().as_secs_f64() * 1e6;
        let steady = time(2000, || { let _ = s.advance(&p, 100_000); });
        let growth = if prev > 0.0 { steady / prev } else { 1.0 };
        println!("{n:>9} {first:>10.1} us {steady:>10.1} us {growth:>9.2}x");
        prev = steady;
    }

    println!("\ncopy / paste / duplicate");
    println!("{:>9} {:>12} {:>12} {:>12}", "cues", "copy 100", "paste 100", "dup 100");
    for &n in &scales {
        let p = build(n);
        let ids: Vec<String> = (0..100.min(n)).map(|i| format!("cue-{i}")).collect();
        let copy = time(200, || { let _ = Clipboard::capture(&p, &ids); });
        let cb = Clipboard::capture(&p, &ids).unwrap();
        let paste = time(200, || { let _ = edit::paste_clips(&p, &cb, 900_000); });
        let dup = time(200, || { let _ = edit::duplicate_clips(&p, &ids); });
        println!("{n:>9} {copy:>10.1} us {paste:>10.1} us {dup:>10.1} us");
    }

    println!("\nserialise / deserialise (the save path)");
    println!("{:>9} {:>12} {:>12} {:>10}", "cues", "to_json", "size", "parse");
    for &n in &scales {
        let p = build(n);
        let t = Instant::now();
        let json = showcore::persist::to_json(&p).unwrap();
        let write_ms = t.elapsed().as_secs_f64() * 1000.0;
        let bytes = json.len();
        let t = Instant::now();
        let _ = showcore::persist::migrate(serde_json::from_str(&json).unwrap());
        let read_ms = t.elapsed().as_secs_f64() * 1000.0;
        println!("{n:>9} {write_ms:>10.1} ms {:>9.1} KB {read_ms:>8.1} ms", bytes as f64 / 1024.0);
    }

    println!("\nedit at the far end of a large project (worst case for scan-based code)");
    let p = build(50_000);
    let last = "cue-49999".to_string();
    let t = Instant::now();
    let _ = Clipboard::capture(&p, &[last.clone()]);
    println!("  capture the last of 50 000 cues: {:.1} us", t.elapsed().as_secs_f64() * 1e6);

    println!("\nengine tick with a running clock, 10 000 cues");
    let p = build(10_000);
    let mut eng = PlaybackEngine::new(p, 2);
    eng.play();
    let mut sink = NullSink;
    let per_tick = time(2000, || { let _ = eng.tick(&mut sink); });
    println!("  {per_tick:.1} us per tick  ({:.1}% of a 33.3 ms frame at 30 fps)",
             per_tick / 33_333.0 * 100.0);

    println!("\nRESULT: measurements above");
}

struct NullSink;
impl showcore::engine::Sink for NullSink {
    fn send(&mut self, _e: &showcore::engine::Emission) {}
}
