//! Verify FileSource::read returns exactly the fixture's samples (no seek involved).
use showcore::audio::decode::FileSource;
use showcore::audio::source::AudioSource;
fn main() {
    let mut s = FileSource::open("srctest/fixtures/sine1000_44100_10s.wav").expect("open");
    let info = s.info().clone();
    let ch = info.channels as usize;
    let n = info.total_frames as usize;
    let mut all = vec![0.0f32; n * ch];
    let got = s.read(&mut all, n);
    println!("read {got} of {n} frames, ch={ch}");
    // print a few samples for comparison with numpy
    for i in [0usize, 1, 2, 1000, 1001, 50000] {
        println!("  frame {i}: {}", all[i * ch]);
    }
}
