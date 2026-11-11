//! Phase 41.7 — combined editing scenario against the REAL model and REAL file.
//!
//! trim -> copy -> paste -> move -> save -> reopen -> undo -> redo, on a project
//! written to disk and read back. This is the acceptance gate the specification
//! asks for, and it does not depend on clicking pixels.
use showcore::edit::{self, Clipboard, Edge};
use showcore::model::project::{MediaRef, Project};
use showcore::model::timeline::Clip;
use showcore::time::Rate;

fn main() {
    let mut fails = 0;
    let mut check = |name: &str, ok: bool, detail: String| {
        println!("  [{}] {:<46} {}", if ok { "PASS" } else { "FAIL" }, name, detail);
        if !ok { fails += 1; }
    };

    // A project with two audio clips on the audio track and one cue clip on video.
    let mut p = Project::new("phase41");
    p.rate = Rate::FPS_30;
    p.media.push(MediaRef {
        id: "m1".into(), name: "tone.wav".into(),
        relative_path: "media/m1.wav".into(), original_path: None,
        sha256: Some("deadbeef".into()), duration_secs: 30.0, sample_rate: 48_000,
    });
    let mut a = Clip::new("clip-a", "a1", 300, 150);   // 10 s at frame 300
    a.media_id = Some("m1".into());
    let mut b = Clip::new("clip-b", "a1", 600, 90);
    b.media_id = Some("m1".into());
    // the cue-clip references a cue, which must exist or save is rejected
    let mut cue = showcore::model::cue::Cue::new("c1", "Cue 1");
    cue.osc_address = "/test".into();
    cue.trigger_frame = 450;
    p.add_cue(cue).unwrap();
    let mut e = Clip::new("clip-e", "v1", 450, 0);
    e.cue_id = Some("c1".into());
    p.clips.insert(a.id.clone(), a.clone());
    p.clips.insert(b.id.clone(), b.clone());
    p.clips.insert(e.id.clone(), e.clone());

    // --- 1. TRIM left by 60 frames (2 s)
    let r = edit::trim_clip(&p, "clip-a", Edge::Left, 360, 30.0).unwrap();
    p.clips.insert("clip-a".into(), r.clip.clone());
    check("trim left: position", r.clip.start_frame == 360, format!("{}", r.clip.start_frame));
    check("trim left: duration", r.clip.duration_frames == 90, format!("{}", r.clip.duration_frames));
    check("trim left: source-in +2.000 s",
          (r.clip.audio_offset_secs - 2.0).abs() < 1e-9,
          format!("{:.4}", r.clip.audio_offset_secs));

    // --- 2. TRIM right on clip-b
    let r2 = edit::trim_clip(&p, "clip-b", Edge::Right, 660, 30.0).unwrap();
    p.clips.insert("clip-b".into(), r2.clip.clone());
    check("trim right: duration", r2.clip.duration_frames == 60, format!("{}", r2.clip.duration_frames));
    check("trim right: source-in unchanged", r2.clip.audio_offset_secs == 0.0, String::new());

    // --- 3. a cue clip must refuse trimming
    check("cue clip refuses trim",
          edit::trim_clip(&p, "clip-e", Edge::Right, 500, 30.0).is_err(), String::new());

    // --- 4. COPY both audio clips, PASTE at the playhead
    let cb = Clipboard::capture(&p, &["clip-a".into(), "clip-b".into()]).unwrap();
    let pasted = edit::paste_clips(&p, &cb, 1800).unwrap();
    for c in &pasted.clips { p.clips.insert(c.id.clone(), c.clone()); }
    check("paste: two new clips", pasted.clips.len() == 2, format!("{}", pasted.clips.len()));
    // clip-a starts at 360 after its trim, clip-b at 600 -> the real spacing is 240
    check("paste: relative spacing kept",
          pasted.clips[1].start_frame - pasted.clips[0].start_frame == 240,
          format!("{}", pasted.clips[1].start_frame - pasted.clips[0].start_frame));
    check("paste: fresh ids",
          pasted.ids.iter().all(|i| !["clip-a", "clip-b", "clip-e"].contains(&i.as_str())),
          format!("{:?}", pasted.ids));
    check("paste: media reference preserved",
          pasted.clips[0].media_id.as_deref() == Some("m1"), String::new());
    check("paste: source-in preserved",
          (pasted.clips[0].audio_offset_secs - 2.0).abs() < 1e-9,
          format!("{:.4}", pasted.clips[0].audio_offset_secs));

    // --- 5. MOVE the pasted clip
    let moved = edit::move_clip(&p, &pasted.ids[0], 2400, None).unwrap();
    p.clips.insert(moved.id.clone(), moved.clone());
    check("move: position", moved.start_frame == 2400, format!("{}", moved.start_frame));
    check("move: duration kept", moved.duration_frames == 90, format!("{}", moved.duration_frames));

    // --- 6. DUPLICATE
    let dup = edit::duplicate_clips(&p, &["clip-a".into()]).unwrap();
    for c in &dup.clips { p.clips.insert(c.id.clone(), c.clone()); }
    check("duplicate: lands after the original",
          dup.clips[0].start_frame == 360 + 90,
          format!("{}", dup.clips[0].start_frame));

    // --- 7. CUT
    let cut = edit::cut_clips(&mut p, &["clip-b".into()]).unwrap();
    check("cut: removed", !p.clips.contains_key("clip-b") && cut.len() == 1, String::new());

    // --- 8. SAVE -> REOPEN
    let dir = std::env::temp_dir().join("phase41-e2e.showproj");
    let _ = std::fs::remove_dir_all(&dir);
    showcore::save_package(&dir, &p).expect("save");
    let back = showcore::load_package(&dir).expect("load");
    let a2 = serde_json::to_string(&p).unwrap();
    let b2 = serde_json::to_string(&back.project).unwrap();
    check("save/reload: document identical", a2 == b2, String::new());
    check("save/reload: clip count", back.project.clips.len() == p.clips.len(),
          format!("{}", back.project.clips.len()));
    let ra = &back.project.clips["clip-a"];
    check("save/reload: source-in preserved",
          (ra.audio_offset_secs - 2.0).abs() < 1e-9, format!("{:.4}", ra.audio_offset_secs));
    check("save/reload: media intact", back.project.media.len() == 1, String::new());
    check("save/reload: cue clip still an event",
          back.project.clips["clip-e"].duration_frames == 0, String::new());

    // --- 9. UNDO / REDO over an edit
    let mut h = showcore::history::History::new();
    let before = p.clone();
    h.begin_edit(&before);
    let mut after = p.clone();
    after.clips.insert("z".into(), Clip::new("z", "a1", 5000, 30));
    h.commit(&after);
    let undone = h.undo(&after).unwrap();
    check("undo: document restored byte-for-byte",
          serde_json::to_string(&undone).unwrap() == serde_json::to_string(&before).unwrap(),
          String::new());
    let redone = h.redo(&undone).unwrap();
    check("redo: edit reapplied", redone.clips.contains_key("z"), String::new());

    // --- 10. no duplicate ids anywhere
    let mut ids: Vec<&String> = p.clips.keys().collect();
    let total = ids.len();
    ids.sort(); ids.dedup();
    check("no duplicate clip ids", ids.len() == total, format!("{total} clips"));

    println!("\nRESULT: {}", if fails == 0 { "PASS" } else { "FAIL" });
    println!("({fails} failure(s))");
    if fails > 0 { std::process::exit(1); }
}
