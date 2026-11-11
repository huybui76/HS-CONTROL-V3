//! The app path without the app: start a capture, feed LTC, and check that the
//! engine's transport follows. This is what the tick thread does.
use showcore::engine::PlaybackEngine;
use showcore::ltc::{encode_sequence, LtcDecoder};
use showcore::model::project::Project;
use showcore::time::Rate;
fn main(){
    let rate = Rate::FPS_30;
    let mut engine = PlaybackEngine::new(Project::new("app-path"), 0);
    let mut dec = LtcDecoder::new(48_000, rate);
    let frames: Vec<(u32,u32,u32,u32,bool)> = (0..60u32).map(|i|(0,0,5,i%30,false)).collect();
    let sig = encode_sequence(&frames, 48_000, rate);
    let mut moved = 0;
    let mut last = None;
    for s in &sig {
        if let Some(f) = dec.push(*s) {
            let incoming = f.total_frames(30);
            engine.chase_from_timecode(incoming, 0);
            last = Some((f.to_string_tc(), engine.clock().frame()));
            moved += 1;
        }
    }
    println!("frames fed = {moved}, last = {last:?}, chase state = {:?}", engine.chase_state());
    println!("transport state = {:?}", engine.clock().state());
    let ok = moved == 60 && last.map(|(_, l)| l >= 149).unwrap_or(false);
    println!("RESULT: {}", if ok {"PASS"} else {"FAIL"});
    assert!(ok);
}
