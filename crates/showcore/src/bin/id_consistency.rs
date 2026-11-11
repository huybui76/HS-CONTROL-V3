//! UI and model must agree on object identity.
//!
//! The Phase 41 defect was not a wrong function: every operation was correct, but
//! the timeline drew CUES while the editing commands took CLIP ids, so a cue made
//! from the UI could not be copied. No unit test could see that, because the two
//! halves were each tested against themselves.
//!
//! This harness asserts the invariant directly: for every object the UI can select,
//! an editing operation must be able to reach it.
use showcore::edit::{self, Clipboard, Edge};
use showcore::model::cue::{Cue, CueMode, OscArg};
use showcore::model::project::Project;
use showcore::model::timeline::Clip;
use showcore::time::Rate;

fn main() {
    let mut fails = 0;
    let mut check = |n: &str, ok: bool, d: String| {
        println!("  [{}] {:<50} {}", if ok { "PASS" } else { "FAIL" }, n, d);
        if !ok { fails += 1; }
    };

    // Exactly what add_cue produces in the app: a cue and nothing else.
    let mut p = Project::new("ids");
    p.rate = Rate::FPS_30;
    let mut c = Cue::new("cue-1", "Cue 1");
    c.mode = CueMode::Trigger;
    c.osc_address = "/x".into();
    c.args = vec![OscArg::Int(1)];
    c.trigger_frame = 0;
    p.add_cue(c).unwrap();

    check("add_cue creates a cue", p.cues.contains_key("cue-1"), String::new());
    check("add_cue creates NO clip (this was the defect)",
          !p.clips.contains_key("cue-1"),
          format!("clips: {}", p.clips.len()));

    // The invariant: every selectable id must be capturable.
    let sel = vec!["cue-1".to_string()];
    let cap = Clipboard::capture(&p, &sel);
    check("a bare cue is capturable (was EmptyClipboard before)",
          cap.is_ok(), format!("{:?}", cap.as_ref().err()));
    let cb = cap.unwrap();
    check("captured as a timeline object", cb.clips.len() == 1, String::new());
    check("captured object keeps the cue reference",
          cb.clips[0].cue_id.as_deref() == Some("cue-1"), String::new());
    check("captured object sits at the cue's frame",
          cb.clips[0].start_frame == 0, format!("{}", cb.clips[0].start_frame));

    // Pasting must produce something the timeline can draw AND the scheduler can fire.
    let r = edit::paste_clips(&p, &cb, 300).unwrap();
    check("paste produces an object", r.clips.len() == 1, String::new());
    check("pasted object lands at the requested frame",
          r.clips[0].start_frame == 300, format!("{}", r.clips[0].start_frame));
    check("pasted object has a fresh id", r.ids[0] != "cue-1", r.ids[0].clone());
    check("pasted object still references a cue",
          r.clips[0].cue_id.is_some(), String::new());

    // A cue-shaped clip must not be trimmed (it is an event).
    check("pasted cue object refuses trim",
          edit::trim_clip(&p, &r.ids[0], Edge::Right, 400, 30.0).is_err(), String::new());

    // Mixed selection: a real clip and a bare cue in one gesture.
    let mut p2 = Project::new("mixed");
    p2.rate = Rate::FPS_30;
    let mut m = Cue::new("cue-a", "Cue A");
    m.trigger_frame = 100;
    m.osc_address = "/a".into();
    p2.add_cue(m).unwrap();
    let mut cl = Clip::new("clip-a", "a1", 500, 120);
    cl.media_id = Some("m1".into());
    p2.clips.insert("clip-a".into(), cl);

    let mixed = Clipboard::capture(&p2, &["cue-a".to_string(), "clip-a".to_string()]).unwrap();
    check("mixed selection captures both", mixed.clips.len() == 2, String::new());
    check("mixed anchor is the earliest", mixed.anchor_frame == 100,
          format!("{}", mixed.anchor_frame));
    let mp = edit::paste_clips(&p2, &mixed, 1000).unwrap();
    check("mixed paste keeps relative spacing",
          mp.clips[1].start_frame - mp.clips[0].start_frame == 400,
          format!("{}", mp.clips[1].start_frame - mp.clips[0].start_frame));

    // An id that exists in neither map must be rejected, not silently ignored.
    check("unknown id is rejected",
          Clipboard::capture(&p2, &["ghost".to_string()]).is_err(), String::new());

    // Every cue in a populated project must be capturable: the general invariant.
    let mut p3 = Project::new("all");
    for i in 0..50 {
        let id = format!("cue-{i}");
        let mut c = Cue::new(&id, format!("Cue {i}"));
        c.trigger_frame = i * 30;
        c.osc_address = "/x".into();
        p3.add_cue(c).unwrap();
    }
    let all: Vec<String> = p3.cues.keys().cloned().collect();
    let allcap = Clipboard::capture(&p3, &all);
    check("every cue in a project is capturable",
          allcap.as_ref().map(|c| c.clips.len()).unwrap_or(0) == 50,
          format!("{:?}", allcap.map(|c| c.clips.len())));

    // Persistence: a pasted cue-shaped object must survive save/reload WITH its cue,
    // otherwise the timeline would draw a bar for a cue that no longer exists.
    let mut p4 = Project::new("persist");
    p4.rate = Rate::FPS_30;
    let mut c4 = Cue::new("cue-1", "Cue 1");
    c4.trigger_frame = 0;
    c4.osc_address = "/x".into();
    p4.add_cue(c4).unwrap();
    let cb4 = Clipboard::capture(&p4, &["cue-1".to_string()]).unwrap();
    let r4 = edit::paste_clips(&p4, &cb4, 300).unwrap();
    // mirror what the command layer does: recreate the cue behind the object
    let mut nc = p4.cues["cue-1"].clone();
    nc.id = format!("{}-cue", r4.ids[0]);
    nc.trigger_frame = r4.clips[0].start_frame;
    p4.add_cue(nc).unwrap();
    let mut cc = r4.clips[0].clone();
    cc.cue_id = Some(format!("{}-cue", r4.ids[0]));
    p4.clips.insert(cc.id.clone(), cc);

    let dir = std::env::temp_dir().join("id-consistency.showproj");
    let _ = std::fs::remove_dir_all(&dir);
    showcore::save_package(&dir, &p4).expect("save");
    let back = showcore::load_package(&dir).expect("load");
    check("pasted cue survives save/reload", back.project.cues.len() == 2,
          format!("{} cues", back.project.cues.len()));
    check("pasted object survives save/reload", back.project.clips.len() == 1,
          format!("{} clips", back.project.clips.len()));
    check("object still points at an existing cue", {
        let cl = &back.project.clips[&r4.ids[0]];
        cl.cue_id.as_ref().map(|id| back.project.cues.contains_key(id)).unwrap_or(false)
    }, String::new());

    println!("\nRESULT: {}", if fails == 0 { "PASS" } else { "FAIL" });
    println!("({fails} failure(s))");
    if fails > 0 { std::process::exit(1); }
}
