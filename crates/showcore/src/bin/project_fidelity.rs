//! Does a project survive a save/load round trip with NOTHING lost?
//!
//! This is the question that matters for a show file: a cue that silently loses its
//! args or its drop-frame flag is a show failure, not a cosmetic bug.
use showcore::model::cue::{Cue, CueMode, OscArg};
use showcore::model::project::Project;
use showcore::time::Rate;

fn main() {
    println!("=== project round-trip fidelity ===");
    let mut p = Project::new("Fidelity");
    p.rate = Rate::FPS_29_97;
    p.drop_frame = true;
    p.offset_frames = 1234;

    // a cue exercising every field and every arg type
    let mut c = Cue::new("c1", "Every field");
    c.mode = CueMode::Hold;
    c.osc_address = "/composition/layers/1/clips/1/connect".into();
    c.args = vec![
        OscArg::Int(-42),
        OscArg::Float(0.125),
        OscArg::Str("unicode: 日本語 émoji 🎬".into()),
        OscArg::Bool(false),
    ];
    c.enabled = false;
    c.duration_frames = 777;
    c.trigger_frame = 54321;
    c.color = "#a1b2c3".into();
    p.add_cue(c).unwrap();

    // a second cue with defaults, to catch default-vs-missing confusion
    p.add_cue(Cue::new("c2", "Defaults")).unwrap();

    let dir = std::env::temp_dir().join("showcore-fidelity.showproj");
    let _ = std::fs::remove_dir_all(&dir);
    showcore::save_package(&dir, &p).expect("save");
    let loaded = showcore::load_package(&dir).expect("load");

    let a = serde_json::to_string(&p).unwrap();
    let b = serde_json::to_string(&loaded.project).unwrap();
    if a != b {
        println!("MISMATCH\n  saved: {a}\n  loaded: {b}");
    }
    println!("  document identical after round trip: {}", a == b);
    println!("  rate preserved:     {}/{}  ({})",
             loaded.project.rate.num, loaded.project.rate.den, loaded.project.rate);
    println!("  drop_frame:         {} (must be true)", loaded.project.drop_frame);
    println!("  offset_frames:      {} (must be 1234)", loaded.project.offset_frames);
    let lc = &loaded.project.cues["c1"];
    println!("  cue mode:           {:?} (must be Hold)", lc.mode);
    println!("  cue args:           {:?}", lc.args);
    println!("  cue enabled:        {} (must be false)", lc.enabled);
    println!("  cue duration:       {} (must be 777)", lc.duration_frames);
    println!("  cue trigger:        {} (must be 54321)", lc.trigger_frame);
    println!("  cue colour:         {} (must be #a1b2c3)", lc.color);

    // a second save must be byte-identical (no nondeterministic key order)
    let dir2 = std::env::temp_dir().join("showcore-fidelity2.showproj");
    let _ = std::fs::remove_dir_all(&dir2);
    showcore::save_package(&dir2, &loaded.project).expect("save2");
    let b1 = std::fs::read(dir.join("project.json")).unwrap();
    let b2 = std::fs::read(dir2.join("project.json")).unwrap();
    println!("  save is byte-stable: {}", b1 == b2);

    let ok = a == b && loaded.project.drop_frame && loaded.project.offset_frames == 1234
        && lc.mode == CueMode::Hold && lc.args.len() == 4 && !lc.enabled
        && lc.duration_frames == 777 && lc.trigger_frame == 54321
        && lc.color == "#a1b2c3" && b1 == b2;
    println!("RESULT: {}", if ok { "PASS" } else { "FAIL" });
    assert!(ok);
}
