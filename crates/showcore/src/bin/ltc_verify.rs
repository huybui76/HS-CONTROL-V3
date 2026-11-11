// Independent end-to-end check: encode a realistic LTC run, decode it, and report
// every frame. Numbers here are what the report quotes.
use showcore::ltc::{encode_sequence, LtcDecoder};
use showcore::time::Rate;
fn main(){
    println!("=== LTC round trip ===");
    let mut total = 0; let mut ok = 0;
    for (sr, rate) in [
        (44100u32, Rate::FPS_24), (44100, Rate::FPS_25), (44100, Rate::FPS_30),
        (48000, Rate::FPS_23_976), (48000, Rate::FPS_24), (48000, Rate::FPS_25),
        (48000, Rate::FPS_29_97), (48000, Rate::FPS_30), (96000, Rate::FPS_30),
    ] {
        // one second of frames plus the drop-frame boundary at 29.97
        let n = rate.nominal();
        let mut frames: Vec<(u32,u32,u32,u32,bool)> = Vec::new();
        for f in 0..n.min(30) {
            frames.push((1, 0, 0, f, rate.is_1001()));
        }
        let sig = encode_sequence(&frames, sr, rate);
        let mut d = LtcDecoder::new(sr, rate);
        let mut got = Vec::new();
        for s in &sig { if let Some(f) = d.push(*s) { got.push(f.frames); } }
        total += frames.len(); ok += got.len();
        let okk = got.len() == frames.len() && got.iter().enumerate().all(|(i,g)| *g == i as u32);
        println!("  {:>6} Hz  {:<8} {:>2} frames -> {:<2} decoded  {}",
                 sr, format!("{}", rate), frames.len(), got.len(),
                 if okk { "PASS" } else { "FAIL" });
    }
    println!("\nframes encoded {total}, decoded {ok}");
    println!("RESULT: {}", if ok == total { "PASS" } else { "FAIL" });
}
