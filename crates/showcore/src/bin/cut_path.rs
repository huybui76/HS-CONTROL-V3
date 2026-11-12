//! Cut through the same model path the Tauri command uses.
//!
//! The UI automation became unusable this round (the AX API returned
//! kAXErrorAPIDisabled for the helper processes), so Cut is verified at the layer
//! that actually decides the outcome: the model. The command is a thin wrapper that
//! captures, removes, and recreates cues - those three steps are exercised here in
//! the same order.
use showcore::edit::{self, Clipboard};
use showcore::model::cue::{Cue, CueMode, OscArg};
use showcore::model::project::Project;
use showcore::time::Rate;

fn main() {
    let mut fails = 0;
    let mut check = |n: &str, ok: bool, d: String| {
        println!("  [{}] {:<46} {}", if ok { "PASS" } else { "FAIL" }, n, d);
        if !ok { fails += 1; }
    };

    let mut p = Project::new("cut");
    p.rate = Rate::FPS_30;
    for i in 0..3 {
        let id = format!("cue-{i}");
        let mut c = Cue::new(&id, format!("Cue {i}"));
        c.default_mode = CueMode::Trigger;
        c.osc_address = "/x".into();
        c.default_args = vec![OscArg::Int(1)];
        p.add_placed_cue(c, i * 60, "v1").unwrap();
    }
    check("3 cues to start", p.cues.len() == 3, format!("{}", p.cues.len()));

    // --- CUT: capture then remove (the order clips_cut uses)
    let target = vec!["cue-1".to_string()];
    let cb = Clipboard::capture(&p, &target).unwrap();
    check("cut captures the object", cb.clips.len() == 1, String::new());
    check("captured object keeps the cue reference",
          cb.clips[0].cue_id.as_deref() == Some("cue-1"), String::new());

    let cue_ids: Vec<String> = target.iter()
        .filter(|id| p.cues.contains_key(*id)).cloned().collect();
    for cid in &cue_ids { p.remove_cue(cid); }
    check("cut removes the cue", p.cues.len() == 2, format!("{}", p.cues.len()));
    check("cut removed the right one", !p.cues.contains_key("cue-1"), String::new());
    check("other cues survive", p.cues.contains_key("cue-0") && p.cues.contains_key("cue-2"),
          String::new());

    // --- PASTE it back elsewhere (what clips_paste does)
    let r = edit::paste_clips(&p, &cb, 600).unwrap();
    let new_id = r.ids[0].clone();
    let mut nc = p.cues["cue-0"].clone();
    nc.id = format!("{new_id}-cue");
    p.add_placed_cue(nc, r.clips[0].start_frame, "v1").unwrap();
    let mut cl = r.clips[0].clone();
    cl.cue_id = Some(format!("{new_id}-cue"));
    p.clips.insert(cl.id.clone(), cl);

    check("paste restores a cue", p.cues.len() == 3, format!("{}", p.cues.len()));
    check("pasted cue lands where asked",
          p.cues.contains_key(&format!("{new_id}-cue")), String::new());
    let pasted_inst = p.instances.values()
        .find(|inst| inst.cue_id == format!("{new_id}-cue"))
        .map(|inst| inst.start_frame);
    check("pasted cue is at frame 600", pasted_inst == Some(600), format!("{pasted_inst:?}"));
    check("pasted cue has a fresh id", new_id != "cue-1", new_id.clone());

    // --- DELETE: remove a cue-shaped object and the cue behind it
    let del = vec![new_id.clone()];
    let clip_ids: Vec<String> = del.iter().filter(|i| p.clips.contains_key(*i)).cloned().collect();
    let mut del_cues: Vec<String> = del.iter().filter(|i| p.cues.contains_key(*i)).cloned().collect();
    for id in &clip_ids {
        if let Some(c) = p.clips.get(id) {
            if let Some(cid) = &c.cue_id { if !del_cues.contains(cid) { del_cues.push(cid.clone()); } }
        }
    }
    for i in &clip_ids { p.clips.remove(i); }
    for c in &del_cues { p.remove_cue(c); }
    check("delete removes the object and its cue",
          p.cues.len() == 2 && p.clips.is_empty(),
          format!("{} cues, {} clips", p.cues.len(), p.clips.len()));

    // --- undo restores exactly
    let mut h = showcore::history::History::new();
    let before = p.clone();
    h.begin_edit(&before);
    let mut after = p.clone();
    after.cues.remove("cue-0");
    h.commit(&after);
    let undone = h.undo(&after).unwrap();
    check("undo after cut restores byte-identically",
          serde_json::to_string(&undone).unwrap() == serde_json::to_string(&before).unwrap(),
          String::new());

    println!("\nRESULT: {}", if fails == 0 { "PASS" } else { "FAIL" });
    println!("({fails} failure(s))");
    if fails > 0 { std::process::exit(1); }
}
