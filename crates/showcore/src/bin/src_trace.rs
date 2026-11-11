//! Trace the resampler block by block to find why the output is wrong.
use showcore::audio::decode::FileSource;
use showcore::audio::mixer::{Mixer, Voice};

fn main() {
    let src = FileSource::open("srctest/fixtures/sine1000_44100_10s.wav").expect("open");
    let info = src.info().clone();
    println!("src: {} Hz {} ch {} frames", info.sample_rate, info.channels, info.total_frames);
    let mut m = Mixer::new(showcore::time::Rate::FPS_30);
    m.add_voice(Voice::new("s", Box::new(src), 0));
    let mut buf = vec![0.0f32; 1024 * 2];
    let mut pos = 0.0f64;
    for b in 0..6 {
        pos = m.render_at(pos, &mut buf, 2, 48000);
        let v = &m.voices()[0];
        let peak = buf.iter().fold(0.0f32, |a, &x| a.max(x.abs()));
        println!("block {b}: cursor={:.2} peak={:.4} first={:?}", v.src_cursor, peak, &buf[0..3]);
    }
    println!("stats {:?}", m.stats());
}
