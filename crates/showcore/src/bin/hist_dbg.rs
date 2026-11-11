// Reproduce the app's exact edit sequence including rapid bursts, to find whether
// History can get stuck with a stale pending snapshot.
use showcore::history::History;
use showcore::model::cue::Cue;
use showcore::model::project::Project;
fn main(){
    let mut p = Project::new("t");
    let mut h = History::new();
    let mut rev=0u64;
    // 5 rapid adds (inside the 900ms window) then 3 slow ones
    for i in 0..5 {
        let b=p.clone(); h.begin_edit(&b);
        p.add_cue(Cue::new(format!("r{i}"),format!("r{i}"))).unwrap();
        if h.commit(&p){rev+=1;}
    }
    println!("after 5 rapid: cues={} rev={} depth={}", p.cues.len(), rev, h.depth());
    for i in 0..3 {
        std::thread::sleep(std::time::Duration::from_millis(950));
        let b=p.clone(); h.begin_edit(&b);
        p.add_cue(Cue::new(format!("s{i}"),format!("s{i}"))).unwrap();
        let c=h.commit(&p);
        if c {rev+=1;}
        println!("slow add {i}: committed={c} cues={} rev={} depth={}", p.cues.len(), rev, h.depth());
    }
    // now undo twice
    for k in 0..2 {
        let cur=p.clone();
        match h.undo(&cur){ Some(prev)=>{p=prev; println!("undo {k}: cues={}",p.cues.len());}, None=>println!("undo {k}: NONE") }
    }
}
