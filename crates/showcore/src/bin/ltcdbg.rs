use showcore::ltc::{encode_frame, LtcDecoder};
use showcore::time::Rate;
fn main(){
    for drop in [false, true] {
        let rate = Rate::FPS_29_97;
        let sig = encode_frame(0, 1, 0, 2, drop, 48000, rate);
        let mut d = LtcDecoder::new(48000, rate);
        let mut got: Option<(String,bool)> = None;
        for s in &sig { if let Some(f) = d.push(*s) { got = Some((f.to_string_tc(), f.drop_frame)); break; } }
        println!("drop={drop}: decoded={got:?} bits={} errors={}", d.debug_bits().len(), d.errors);
    }
}
