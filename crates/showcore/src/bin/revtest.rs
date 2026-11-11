// Simulate what the Tauri edit() does, using the real History, to see whether
// revision would advance on repeated cue adds within the coalescing window.
use showcore::history::History;
use showcore::model::cue::Cue;
use showcore::model::project::Project;
fn main() {
    let mut p = Project::new("t");
    let mut h = History::new();
    let mut rev = 0u64;
    for i in 0..4 {
        let before = p.clone();
        h.begin_edit(&before);
        let mut c = Cue::new(format!("c{i}"), format!("c{i}"));
        c.osc_address = "/x".into();
        p.add_cue(c).unwrap();
        let committed = h.commit(&p);
        if committed { rev += 1; }
        println!("add {i}: committed={committed} revision={rev} cues={}", p.cues.len());
    }
    println!("final revision={rev} (must advance on every add)");
    assert_eq!(rev, 4, "revision must advance for every committed edit");
}
