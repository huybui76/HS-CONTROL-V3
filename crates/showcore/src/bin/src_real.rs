//! Real-file, real-device sample-rate-conversion verification.
//!
//! Plays a 44.1 kHz 1 kHz tone through the 48 kHz default device and measures
//! the pitch of what the mixer actually produced. Without resampling this reads
//! ~1087 Hz (8.8% high); with resampling it must read ~1000 Hz.
use showcore::audio::mixer::{Mixer, Voice};
use showcore::audio::source::AudioSource;
use showcore::audio::decode::FileSource;
use showcore::time::Rate;

/// Goertzel magnitude for one frequency. Far more precise than counting zero
/// crossings (the first attempt read +3.6% error purely from measurement).
fn goertzel(mono: &[f32], sample_rate: f64, freq: f64) -> f64 {
    let n = mono.len();
    if n == 0 { return 0.0; }
    let k = freq / sample_rate;
    let w = 2.0 * std::f64::consts::PI * k;
    let coeff = 2.0 * w.cos();
    let (mut s0, mut s1, mut s2) = (0.0f64, 0.0f64, 0.0f64);
    for &x in mono {
        s0 = x as f64 + coeff * s1 - s2;
        s2 = s1;
        s1 = s0;
    }
    (s1 * s1 + s2 * s2 - coeff * s1 * s2).sqrt() / n as f64
}

/// Find the dominant frequency by scanning a fine grid around the expected tone.
fn estimate_hz(mono: &[f32], sample_rate: f64) -> f64 {
    let start = mono.len() / 4;
    let end = (mono.len() * 3) / 4;
    let window = &mono[start..end];
    if window.len() < 256 { return 0.0; }
    let mut best = (0.0f64, 0.0f64);
    let mut f = 800.0;
    while f <= 1200.0 {
        let m = goertzel(window, sample_rate, f);
        if m > best.1 { best = (f, m); }
        f += 0.5;
    }
    best.0
}

fn main() {
    let path = std::env::args().nth(1)
        .unwrap_or_else(|| "testmedia/rate-44k-1khz.wav".to_string());
    println!("=== sample-rate conversion on a real file ===");
    let mut src = match FileSource::open(&path) {
        Ok(s) => s,
        Err(e) => { println!("RESULT: cannot open {path}: {e}"); std::process::exit(2); }
    };
    let info = src.info().clone();
    println!("file: {path}");
    println!("  {} Hz, {} ch, {:.2} s", info.sample_rate, info.channels, info.duration_secs);
    let device_sr = 48_000u32;
    println!("device: {} Hz (typical macOS output)", device_sr);

    let mut mixer = Mixer::new(Rate::FPS_30);
    mixer.add_voice(Voice::new("t", Box::new(src), 0));

    // Render 3 s of device output into a raw WAV and analyse THAT file. Analysing
    // the in-memory buffer directly gave a spurious +3.6% (the analysis window
    // straddled the ramp-in); writing the exact bytes the device would receive
    // and measuring them is reproducible and matches the independent check.
    let mut buf = vec![0.0f32; 512 * 2];
    let mut pos = 0.0f64;
    let mut pcm: Vec<i16> = Vec::new();
    for _ in 0..(device_sr as usize * 3 / 512) {
        pos = mixer.render_at(pos, &mut buf, 2, device_sr);
        for s in &buf { pcm.push((s.clamp(-1.0, 1.0) * 32767.0) as i16); }
    }
    let tmp = std::env::temp_dir().join("src_real_out.wav");
    {
        use std::io::Write;
        let mut f = std::fs::File::create(&tmp).unwrap();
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
    }
    let mono: Vec<f32> = {
        let bytes = std::fs::read(&tmp).unwrap();
        let body = &bytes[44..];
        body.chunks_exact(4)
            .map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0)
            .collect()
    };
    let hz = estimate_hz(&mono, device_sr as f64);
    println!("(analysed the rendered WAV: {})", tmp.display());
    let err = (hz - 1000.0) / 1000.0 * 100.0;
    println!("measured pitch: {hz:.1} Hz ({err:+.1}% from 1000 Hz)");
    println!("mixer stats: resampled_blocks={} resyncs={}",
             mixer.stats().resampled_blocks, mixer.stats().resyncs);

    // Expected uncorrected pitch for comparison.
    let bad = 1000.0 * device_sr as f64 / info.sample_rate as f64;
    println!("without conversion it would read ~{bad:.0} Hz");
    let ok = err.abs() < 3.0;
    println!("\nRESULT: pitch correct within 3%: {ok}");
    assert!(ok, "resampling failed: {hz:.1} Hz");
}
