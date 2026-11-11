// Trace: how many transitions does the decoder actually see, and where?
use showcore::ltc::{encode_frame, LtcDecoder};
use showcore::time::Rate;
fn main(){
    let sig=encode_frame(1,2,3,4,false,48000,Rate::FPS_30);
    let cell=20.0f64;
    // expected: 80 boundaries + one mid per 1-bit
    let ones = {
        // count 1-bits from the encoding: cell with two halves inverted
        let mut n=0;
        for c in 0..80 {
            let a=c*20; let seg=&sig[a..a+20];
            if seg[0] > 0.0 && seg[10] < 0.0 { n+=1; }
        }
        n
    };
    println!("cells with mid-transition (ones) = {ones}");
    let mut edges=0; let mut prev=0i8;
    for s in &sig {
        let sg = if *s>0.02 {1} else if *s < -0.02 {-1} else {0};
        if sg!=0 { if prev!=0 && sg!=prev { edges+=1; } prev=sg; }
    }
    println!("observed transitions = {edges}, expected = {}", 80+ones);
    let mut d=LtcDecoder::new(48000, Rate::FPS_30);
    let mut frames=vec![];
    for s in &sig { if let Some(f)=d.push(*s) { frames.push(f.to_string_tc()); } }
    println!("frames decoded = {:?}, errors={}", frames, d.errors);
    let _ = cell;
}
