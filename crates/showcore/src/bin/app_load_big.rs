//! Load a large project through the exact call the app's load_project uses, then
//! run every editing operation against the loaded document. This verifies the path
//! the UI takes without needing the native file panel.
use showcore::edit::{self, Clipboard, Edge};

use std::time::Instant as T;

fn main() {
    let path = std::env::args().nth(1).expect("project path");
    let mut fails = 0;
    let mut check = |n: &str, ok: bool, d: String| {
        println!("  [{}] {:<44} {}", if ok { "PASS" } else { "FAIL" }, n, d);
        if !ok { fails += 1; }
    };

    let t = T::now();
    let loaded = showcore::load_package(std::path::Path::new(&path)).expect("load");
    let mut p = loaded.project;
    let ms = t.elapsed().as_secs_f64() * 1000.0;
    check("large project loads", p.clips.len() == 400, format!("{} clips, {ms:.0} ms", p.clips.len()));
    check("cues load", p.cues.len() == 200, format!("{}", p.cues.len()));
    check("media reference loads", p.media.len() == 1, String::new());

    // every editing operation against the LOADED document
    let r = edit::trim_clip(&p, "clip-0", Edge::Left, 60, 30.0).unwrap();
    p.clips.insert("clip-0".into(), r.clip.clone());
    check("trim on loaded clip", r.clip.start_frame == 60 && r.clip.duration_frames == 240,
          format!("start {} dur {}", r.clip.start_frame, r.clip.duration_frames));

    let ids: Vec<String> = (0..50).map(|i| format!("clip-{i}")).collect();
    let cb = Clipboard::capture(&p, &ids).unwrap();
    let pasted = edit::paste_clips(&p, &cb, 200_000).unwrap();
    for c in &pasted.clips { p.clips.insert(c.id.clone(), c.clone()); }
    check("paste 50 on loaded project", pasted.clips.len() == 50, String::new());

    let dup = edit::duplicate_clips(&p, &["clip-1".into()]).unwrap();
    for c in &dup.clips { p.clips.insert(c.id.clone(), c.clone()); }
    check("duplicate on loaded project", dup.clips.len() == 1, String::new());

    let cut = edit::cut_clips(&mut p, &["clip-2".into()]).unwrap();
    check("cut on loaded project", cut.len() == 1, String::new());

    // cue clips must still refuse trimming after a load
    check("cue clip still refuses trim after load",
          edit::trim_clip(&p, "clipc-0", Edge::Right, 50, 30.0).is_err(), String::new());

    // save + reload the edited document
    let dir = std::env::temp_dir().join("p42-reloaded.showproj");
    let _ = std::fs::remove_dir_all(&dir);
    showcore::save_package(&dir, &p).expect("save");
    let back = showcore::load_package(&dir).expect("load2");
    check("edited document reloads identically",
          serde_json::to_string(&p).unwrap() == serde_json::to_string(&back.project).unwrap(),
          String::new());

    println!("\nRESULT: {}", if fails == 0 { "PASS" } else { "FAIL" });
    if fails > 0 { std::process::exit(1); }
}
