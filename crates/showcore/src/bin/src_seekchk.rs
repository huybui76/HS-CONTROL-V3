//! Does FileSource::seek land exactly where asked? A sine makes the offset visible.
use showcore::audio::decode::FileSource;
use showcore::audio::source::AudioSource;
fn main() {
    let mut s = FileSource::open("srctest/fixtures/sine1000_44100_10s.wav").expect("open");
    let info = s.info().clone();
    println!("{} Hz, {} frames", info.sample_rate, info.total_frames);
    // Seek to 1000 frames, read 4; then to 2000, read 4. Compare with a fresh
    // read from 0 advanced by hand.
    for target in [1000u64, 2000, 1001, 1000, 50000] {
        let got = s.seek(target);
        let mut buf = [0.0f32; 4];
        let n = s.read(&mut buf, 4);
        println!("seek({target}) -> returned {got}, read {n}, samples {buf:?}");
    }
}
