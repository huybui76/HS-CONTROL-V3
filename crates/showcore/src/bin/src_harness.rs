//! Offline SRC harness: read a WAV, resample to a target rate, write a real WAV.
//! The written file is analysed by an independent tool, so the resampler never
//! verifies itself.
//!
//! usage: src_harness <in.wav> <out.wav> <target_sr>
use showcore::audio::decode::FileSource;
use showcore::audio::mixer::{Mixer, Voice};
use std::io::Write;

fn write_wav(path: &str, sr: u32, ch: u16, pcm: &[i16]) -> std::io::Result<()> {
    let mut f = std::fs::File::create(path)?;
    let data_bytes = (pcm.len() * 2) as u32;
    f.write_all(b"RIFF")?;
    f.write_all(&(36 + data_bytes).to_le_bytes())?;
    f.write_all(b"WAVEfmt ")?;
    f.write_all(&16u32.to_le_bytes())?;
    f.write_all(&1u16.to_le_bytes())?;
    f.write_all(&ch.to_le_bytes())?;
    f.write_all(&sr.to_le_bytes())?;
    f.write_all(&(sr * ch as u32 * 2).to_le_bytes())?;
    f.write_all(&(ch * 2).to_le_bytes())?;
    f.write_all(&16u16.to_le_bytes())?;
    f.write_all(b"data")?;
    f.write_all(&data_bytes.to_le_bytes())?;
    for s in pcm { f.write_all(&s.to_le_bytes())?; }
    Ok(())
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 4 {
        println!("usage: src_harness <in.wav> <out.wav> <target_sr>");
        std::process::exit(2);
    }
    let (inp, outp) = (&a[1], &a[2]);
    let target: u32 = a[3].parse().expect("target rate");

    let src = FileSource::open(inp).expect("open input");
    let info = src.info().clone();
    let secs = info.duration_secs;

    let mut mixer = Mixer::new(showcore::time::Rate::FPS_30);
    if let Some(q) = std::env::var("SRC_QUALITY").ok() {
        use showcore::audio::resample::Quality;
        mixer.set_resample_quality(match q.as_str() {
            "fast" => Quality::Fast,
            "best" => Quality::Best,
            _ => Quality::Balanced,
        });
    }
    mixer.add_voice(Voice::new("s", Box::new(src), 0));

    // Render exactly the input duration at the target rate.
    let total_frames = (secs * target as f64).round() as usize;
    let block = 1024usize;
    let mut pcm: Vec<i16> = Vec::with_capacity(total_frames * 2);
    let mut buf = vec![0.0f32; block * 2];
    let mut pos = 0.0f64;
    let mut written = 0usize;
    while written < total_frames {
        let want = block.min(total_frames - written);
        pos = mixer.render_at(pos, &mut buf[..want * 2], 2, target);
        for i in 0..want {
            let s = (buf[i * 2].clamp(-1.0, 1.0) * 32767.0) as i16;
            pcm.push(s);
            pcm.push(s); // duplicate to stereo for tools that expect 2ch; analyser folds to mono
        }
        written += want;
    }
    write_wav(outp, target, 2, &pcm).expect("write output");
    println!(
        "{} ({} Hz) -> {} ({} Hz): {} frames, {:.4}s, resampled_blocks={} resyncs={}",
        inp, info.sample_rate, outp, target, total_frames, total_frames as f64 / target as f64,
        mixer.stats().resampled_blocks, mixer.stats().resyncs
    );
}
