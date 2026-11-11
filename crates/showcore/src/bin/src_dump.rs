//! Dump the mixer's raw device-rate output to a WAV so an external tool can
//! verify the pitch independently of any Rust-side estimator.
use showcore::audio::decode::FileSource;
use showcore::audio::mixer::{Mixer, Voice};
use showcore::time::Rate;
use std::io::Write;

fn main() {
    let path = std::env::args().nth(1).unwrap();
    let out_path = std::env::args().nth(2).unwrap();
    let device_sr = 48_000u32;
    let src = FileSource::open(&path).expect("open");
    let info = src.info().clone();
    let mut mixer = Mixer::new(Rate::FPS_30);
    mixer.add_voice(Voice::new("t", Box::new(src), 0));
    let mut buf = vec![0.0f32; 512 * 2];
    let mut pos = 0.0;
    let mut pcm: Vec<i16> = Vec::new();
    for _ in 0..(device_sr as usize * 3 / 512) {
        pos = mixer.render_at(pos, &mut buf, 2, device_sr);
        for s in &buf { pcm.push((s.clamp(-1.0, 1.0) * 32767.0) as i16); }
    }
    let mut f = std::fs::File::create(&out_path).unwrap();
    let data_bytes = (pcm.len() * 2) as u32;
    f.write_all(b"RIFF").unwrap();
    f.write_all(&(36 + data_bytes).to_le_bytes()).unwrap();
    f.write_all(b"WAVEfmt ").unwrap();
    f.write_all(&16u32.to_le_bytes()).unwrap();
    f.write_all(&1u16.to_le_bytes()).unwrap();
    f.write_all(&2u16.to_le_bytes()).unwrap();
    f.write_all(&device_sr.to_le_bytes()).unwrap();
    f.write_all(&(device_sr * 4).to_le_bytes()).unwrap();
    f.write_all(&4u16.to_le_bytes()).unwrap();
    f.write_all(&16u16.to_le_bytes()).unwrap();
    f.write_all(b"data").unwrap();
    f.write_all(&data_bytes.to_le_bytes()).unwrap();
    for s in pcm { f.write_all(&s.to_le_bytes()).unwrap(); }
    println!("wrote {out_path}: src {}Hz -> dev {}Hz", info.sample_rate, device_sr);
}
