//! Phase 42 — timeline editing under stress.
//!
//! Phase 41 proved each operation is correct on small inputs. This asks the
//! question a real show asks: does it still hold with thousands of objects, and
//! does it stay fast enough to feel immediate?
use showcore::edit::{self, Clipboard, Edge};
use showcore::model::cue::Cue;
use showcore::model::project::{MediaRef, Project};
use showcore::model::timeline::Clip;
use showcore::time::Rate;
use std::time::Instant;

fn build(n_clips: usize, n_cues: usize) -> Project {
    let mut p = Project::new("stress");
    p.rate = Rate::FPS_30;
    p.media.push(MediaRef {
        id: "m1".into(), name: "tone.wav".into(),
        relative_path: "media/m1.wav".into(), original_path: None,
        sha256: Some("aa".into()), duration_secs: 3600.0, sample_rate: 48_000,
    });
    for i in 0..n_clips {
        let id = format!("clip-{i}");
        let mut c = Clip::new(&id, "a1", (i as u64) * 400, 300);
        c.media_id = Some("m1".into());
        p.clips.insert(id, c);
    }
    for i in 0..n_cues {
        let id = format!("cue-{i}");
        let mut c = Cue::new(&id, format!("Cue {i}"));
        let start = (i as u64) * 37;
        c.osc_address = "/x".into();
        p.add_placed_cue(c, start, "v1").ok();
        let clip_id = format!("clipc-{i}");
        let mut cl = Clip::new(&clip_id, "v1", (i as u64) * 37, 0);
        cl.cue_id = Some(id);
        p.clips.insert(clip_id, cl);
    }
    p
}

fn main() {
    let mut fails = 0;
    let mut check = |name: &str, ok: bool, detail: String| {
        println!("  [{}] {:<48} {}", if ok { "PASS" } else { "FAIL" }, name, detail);
        if !ok { fails += 1; }
    };

    println!("=== 1. large project: 2 000 audio clips + 2 000 cue clips ===");
    let mut p = build(2000, 2000);
    check("project built", p.clips.len() == 4000 && p.cues.len() == 2000,
          format!("{} clips, {} cues", p.clips.len(), p.cues.len()));

    // --- trim cost
    let t = Instant::now();
    for i in 0..500 {
        let id = format!("clip-{i}");
        let r = edit::trim_clip(&p, &id, Edge::Left, (i as u64) * 400 + 60, 30.0).unwrap();
        p.clips.insert(id, r.clip);
    }
    let trim_ms = t.elapsed().as_secs_f64() * 1000.0;
    check("500 trims complete", trim_ms < 500.0, format!("{trim_ms:.1} ms ({:.3} ms each)", trim_ms / 500.0));

    // --- prove the trims actually applied (0.2 ms for 500 is fast enough to doubt)
    let applied = p.clips.get("clip-0").unwrap();
    check("trim actually applied to clip-0",
          applied.start_frame == 60 && applied.duration_frames == 240,
          format!("start {} dur {}", applied.start_frame, applied.duration_frames));
    check("trim advanced source-in on clip-0",
          (applied.source_in_secs - 2.0).abs() < 1e-9,
          format!("{:.4}", applied.source_in_secs));
    let mid = p.clips.get("clip-250").unwrap();
    check("trim applied to clip-250",
          mid.start_frame == 250 * 400 + 60, format!("start {}", mid.start_frame));

    // --- trim must not have disturbed neighbours
    let untouched = p.clips.get("clip-1999").unwrap();
    check("trim leaves distant clips alone",
          untouched.start_frame == 1999 * 400 && untouched.duration_frames == 300,
          format!("start {} dur {}", untouched.start_frame, untouched.duration_frames));

    // --- copy 500 clips in one gesture
    let ids: Vec<String> = (0..500).map(|i| format!("clip-{i}")).collect();
    let t = Instant::now();
    let cb = Clipboard::capture(&p, &ids).unwrap();
    let cap_ms = t.elapsed().as_secs_f64() * 1000.0;
    check("copy 500 clips", cap_ms < 100.0, format!("{cap_ms:.1} ms"));

    // --- paste them 10 times (5 000 new objects)
    let t = Instant::now();
    let mut total = 0;
    for k in 0..10u64 {
        let r = edit::paste_clips(&p, &cb, 100_000 + k * 250_000).unwrap();
        for c in &r.clips { p.clips.insert(c.id.clone(), c.clone()); }
        total += r.clips.len();
    }
    let paste_ms = t.elapsed().as_secs_f64() * 1000.0;
    check("10 pastes of 500 clips", total == 5000, format!("{total} clips, {paste_ms:.1} ms"));
    check("no id collisions after 5 000 pastes", {
        let mut ids: Vec<&String> = p.clips.keys().collect();
        let n = ids.len();
        ids.sort(); ids.dedup();
        ids.len() == n
    }, format!("{} clips total", p.clips.len()));

    // --- duplicate a large selection
    let big: Vec<String> = (0..1000).map(|i| format!("clip-{i}")).collect();
    let t = Instant::now();
    let d = edit::duplicate_clips(&p, &big).unwrap();
    for c in &d.clips { p.clips.insert(c.id.clone(), c.clone()); }
    let dup_ms = t.elapsed().as_secs_f64() * 1000.0;
    check("duplicate 1000 clips", d.clips.len() == 1000 && dup_ms < 200.0,
          format!("{dup_ms:.1} ms"));

    // --- cut a large selection
    let t = Instant::now();
    let removed = edit::cut_clips(&mut p, &big).unwrap();
    let cut_ms = t.elapsed().as_secs_f64() * 1000.0;
    check("cut 1000 clips", removed.len() == 1000 && cut_ms < 200.0, format!("{cut_ms:.1} ms"));

    println!("\n=== 2. save / reload a big project ===");
    let dir = std::env::temp_dir().join("phase42-stress.showproj");
    let _ = std::fs::remove_dir_all(&dir);
    let t = Instant::now();
    showcore::save_package(&dir, &p).expect("save");
    let save_ms = t.elapsed().as_secs_f64() * 1000.0;
    let t = Instant::now();
    let back = showcore::load_package(&dir).expect("load");
    let load_ms = t.elapsed().as_secs_f64() * 1000.0;
    check("save + reload", true, format!("save {save_ms:.0} ms, load {load_ms:.0} ms"));
    check("reload is byte-identical",
          serde_json::to_string(&p).unwrap() == serde_json::to_string(&back.project).unwrap(),
          String::new());
    check("reload keeps every clip", back.project.clips.len() == p.clips.len(),
          format!("{}", back.project.clips.len()));

    println!("\n=== 3. adversarial inputs ===");
    // zero-length clip
    let mut z = Project::new("z");
    let mut zc = Clip::new("z", "a1", 100, 0);
    zc.media_id = Some("m1".into());
    z.clips.insert("z".into(), zc);
    check("zero-length clip cannot be trimmed",
          edit::trim_clip(&z, "z", Edge::Right, 50, 30.0).is_err(), String::new());

    // clip at frame 0 trimmed left
    let mut e0 = Project::new("e0");
    let mut c0 = Clip::new("c0", "a1", 0, 100);
    c0.media_id = Some("m1".into());
    e0.clips.insert("c0".into(), c0);
    let r0 = edit::trim_clip(&e0, "c0", Edge::Left, 0, 30.0).unwrap();
    check("left trim at frame 0 is a no-op", r0.clip.start_frame == 0 && r0.clip.duration_frames == 100,
          String::new());

    // extremely large start frame
    let mut big_p = Project::new("big");
    let mut big_c = Clip::new("b", "a1", u64::MAX - 1000, 500);
    big_c.media_id = Some("m1".into());
    big_p.clips.insert("b".into(), big_c);
    let rb = edit::trim_clip(&big_p, "b", Edge::Right, u64::MAX - 900, 30.0);
    check("trim near u64::MAX does not overflow", rb.is_ok(), format!("{:?}", rb.map(|r| r.clip.duration_frames)));

    // paste 5000 times in the same place
    let mut rep = build(1, 0);
    let cb1 = Clipboard::capture(&rep, &["clip-0".to_string()]).unwrap();
    for _ in 0..5000 {
        let r = edit::paste_clips(&rep, &cb1, 0).unwrap();
        for c in &r.clips { rep.clips.insert(c.id.clone(), c.clone()); }
    }
    check("5 000 pastes at one position, unique ids", {
        let mut ids: Vec<&String> = rep.clips.keys().collect();
        let n = ids.len(); ids.sort(); ids.dedup(); ids.len() == n && n == 5001
    }, format!("{} clips", rep.clips.len()));

    // missing media reference
    let mut miss = Project::new("m");
    let mut mc = Clip::new("x", "a1", 0, 100);
    mc.media_id = Some("does-not-exist".into());
    miss.clips.insert("x".into(), mc);
    check("clip with missing media is still editable",
          edit::trim_clip(&miss, "x", Edge::Right, 50, 30.0).is_ok(), String::new());

    println!("\nRESULT: {}", if fails == 0 { "PASS" } else { "FAIL" });
    println!("({fails} failure(s))");
    if fails > 0 { std::process::exit(1); }
}
