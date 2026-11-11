// Print every crossing the decoder can see, plus the sign sequence, to locate
// exactly where mid-cell transitions vanish.
use showcore::ltc::encode_frame;
use showcore::time::Rate;
fn main(){
    let sig = encode_frame(1,2,3,4,false,48000,Rate::FPS_30);
    // Raw sign transitions with the SAMPLE VALUES around each.
    let mut prev: i8 = 0;
    let mut edges: Vec<usize> = vec![];
    for (i, s) in sig.iter().enumerate() {
        let sg: i8 = if *s > 0.02 { 1 } else if *s < -0.02 { -1 } else { 0 };
        if sg == 0 { continue; }
        if prev != 0 && sg != prev { edges.push(i); }
        prev = sg;
    }
    println!("edge count = {}", edges.len());
    println!("first 12 edges (sample index, delta):");
    for w in edges.windows(2).take(12) {
        println!("  {} -> {}  delta={}", w[0], w[1], w[1]-w[0]);
    }
    // cell = 20 samples. A delta of 20 is a boundary (bit 0); 10 is a mid (bit 1).
    let mut bits = String::new();
    for w in edges.windows(2) {
        let d = w[1]-w[0];
        bits.push(if d <= 14 { '1' } else { '0' });
    }
    println!("bits from raw edges ({} bits): {}", bits.len(), bits);
}
