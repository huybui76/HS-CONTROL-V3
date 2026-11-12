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
    c.default_mode = CueMode::Hold;
    c.osc_address = "/composition/layers/1/clips/1/connect".into();
    c.default_args = vec![
        OscArg::Int(-42),
        OscArg::Float(0.125),
        OscArg::Str("unicode: 日本語 émoji 🎬".into()),
        OscArg::Bool(false),
    ];
    c.default_enabled = false;
    c.default_duration_frames = 777;
    c.color = "#a1b2c3".into();
    c.folder_id = Some("main".into());
    p.add_cue_to_folder(c, "main").unwrap();

    // every field of an appearance too
    let cue = p.cues.get("c1").unwrap().clone();
    let mut inst = showcore::model::instance::CueInstance::from_cue("i1", &cue, 54321, "v2");
    inst.duration_frames = 777;
    p.add_instance(inst).unwrap();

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
    let li = &loaded.project.instances["i1"];
    println!("  cue mode:           {:?} (must be Hold)", lc.default_mode);
    println!("  cue args:           {:?}", lc.default_args);
    println!("  cue enabled:        {} (must be false)", lc.default_enabled);
    println!("  cue duration:       {} (must be 777)", lc.default_duration_frames);
    println!("  instance start:     {} (must be 54321)", li.start_frame);
    println!("  instance duration:  {} (must be 777)", li.duration_frames);
    println!("  instance track:     {} (must be v2)", li.track);
    println!("  cue colour:         {} (must be #a1b2c3)", lc.color);

    // a second save must be byte-identical (no nondeterministic key order)
    let dir2 = std::env::temp_dir().join("showcore-fidelity2.showproj");
    let _ = std::fs::remove_dir_all(&dir2);
    showcore::save_package(&dir2, &loaded.project).expect("save2");
    let b1 = std::fs::read(dir.join("project.json")).unwrap();
    let b2 = std::fs::read(dir2.join("project.json")).unwrap();
    println!("  save is byte-stable: {}", b1 == b2);

    let ok = a == b && loaded.project.drop_frame && loaded.project.offset_frames == 1234
        && lc.default_mode == CueMode::Hold && lc.default_args.len() == 4 && !lc.default_enabled
        && lc.default_duration_frames == 777
        && li.start_frame == 54321 && li.duration_frames == 777 && li.track == "v2"
        && lc.color == "#a1b2c3" && b1 == b2;
    println!("RESULT: {}", if ok { "PASS" } else { "FAIL" });
    assert!(ok);
}
