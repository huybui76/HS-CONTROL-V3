//! Resample the whole fixture in ONE call to the kernel. If this is accurate but
//! the blocked path is not, the bug is block stitching, not the kernel.
use showcore::audio::decode::FileSource;
use showcore::audio::resample::{Quality, SincResampler};
use showcore::audio::source::AudioSource;
use std::io::Write;

fn main() {
    let mut s = FileSource::open("srctest/fixtures/sine1000_44100_10s.wav").expect("open");
    let info = s.info().clone();
    let ch = info.channels as usize;
    let mut all = vec![0.0f32; info.total_frames as usize * ch];
    let n = s.read(&mut all, info.total_frames as usize);
    let mono: Vec<f32> = (0..n).map(|i| all[i * ch]).collect();
    println!("read {n} mono frames at {} Hz", info.sample_rate);

    let out_n = (n as f64 * 48000.0 / 44100.0) as usize;
    let mut r = SincResampler::new(44100, 48000, Quality::Balanced);
    let out = r.process(&mono, out_n, 0.0);
    println!("produced {} frames", out.len());

    let path = "srctest/out/oneshot.wav";
    let mut f = std::fs::File::create(path).unwrap();
    let data_bytes = (out.len() * 2) as u32;
    f.write_all(b"RIFF").unwrap();
    f.write_all(&(36 + data_bytes).to_le_bytes()).unwrap();
    f.write_all(b"WAVEfmt ").unwrap();
    f.write_all(&16u32.to_le_bytes()).unwrap();
    f.write_all(&1u16.to_le_bytes()).unwrap();
    f.write_all(&1u16.to_le_bytes()).unwrap();
    f.write_all(&48000u32.to_le_bytes()).unwrap();
    f.write_all(&(48000u32 * 2).to_le_bytes()).unwrap();
    f.write_all(&2u16.to_le_bytes()).unwrap();
    f.write_all(&16u16.to_le_bytes()).unwrap();
    f.write_all(b"data").unwrap();
    f.write_all(&data_bytes.to_le_bytes()).unwrap();
    for v in &out {
        let q = (v.clamp(-1.0, 1.0) * 32767.0) as i16;
        f.write_all(&q.to_le_bytes()).unwrap();
    }
    println!("wrote {path}");
}
