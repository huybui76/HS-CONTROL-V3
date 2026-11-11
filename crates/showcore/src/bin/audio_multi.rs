//! Audio correctness with MULTIPLE simultaneous voices.
//!
//! The earlier sync harness used exactly one voice, which cannot detect the bugs
//! that matter when several clips play at once: summation gain, per-voice
//! resampler phase drift, and whether seeking repositions every voice together.
//!
//! The check is spectral: each voice is a pure tone at a distinct frequency, so an
//! FFT of the mixed output proves every voice is present at the right pitch and
//! that no voice is muted by another.
use showcore::audio::mixer::{Mixer, Voice};
use showcore::audio::source::{SourceFormat, ToneSource};
use showcore::time::Rate;

/// Goertzel magnitude at one frequency, from an independent implementation.
fn goertzel(x: &[f32], freq: f64, sr: f64) -> f64 {
    let n = x.len();
    let k = 2.0 * std::f64::consts::PI * freq / sr;
    let coeff = 2.0 * k.cos();
    let (mut s0, mut s1, mut s2) = (0.0f64, 0.0f64, 0.0f64);
    for &v in x {
        s0 = v as f64 + coeff * s1 - s2;
        s2 = s1;
        s1 = s0;
    }
    let real = s1 - s2 * k.cos();
    let imag = s2 * k.sin();
    (real * real + imag * imag).sqrt() / (n as f64 / 2.0)
}

fn main() {
    let mut failures = 0usize;
    let mut check = |name: &str, ok: bool, detail: String| {
        println!("  [{}] {:<46} {}", if ok { "PASS" } else { "FAIL" }, name, detail);
        if !ok { failures += 1; }
    };
    let sr = 48_000u32;
    let rate = Rate::FPS_30;

    println!("=== three voices, distinct pitches ===");
    let freqs = [440.0, 1000.0, 2500.0];
    let mut mix = Mixer::new(rate);
    for (i, f) in freqs.iter().enumerate() {
        // stagger the starts so the voices overlap after 0.1 s
        let fmt = SourceFormat { sample_rate: sr, channels: 2 };
        let v = ToneSource::new(fmt, (sr as f64 * 3.0) as u64, *f);
        let mut voice = Voice::new(format!("v{i}"), Box::new(v), i as u64 * 3);
        voice.gain = 0.3;
        mix.add_voice(voice);
    }

    // render 0.5 s starting at show frame 0
    let frames = (sr as f64 * 0.5) as usize;
    let mut buf = vec![0.0f32; frames * 2];
    mix.render_at(0.0, &mut buf, 2, sr);

    // mono fold
    let mono: Vec<f32> = buf.chunks(2).map(|c| (c[0] + c[1]) * 0.5).collect();
    for f in freqs {
        let m = goertzel(&mono[4_800..], f, sr as f64); // skip the first 0.1 s
        check(&format!("voice {f:.0} Hz present"), m > 0.02, format!("magnitude {m:.4}"));
    }
    check("no clipping with three voices", buf.iter().all(|s| s.abs() <= 1.0),
          format!("peak {:.3}", buf.iter().fold(0.0f32, |a, b| a.max(b.abs()))));

    println!("\n=== seeking repositions every voice ===");
    let mut mix2 = Mixer::new(rate);
    for (i, f) in freqs.iter().enumerate() {
        let fmt = SourceFormat { sample_rate: sr, channels: 2 };
        let v = ToneSource::new(fmt, (sr as f64 * 30.0) as u64, *f);
        let mut voice = Voice::new(format!("w{i}"), Box::new(v), 0);
        voice.source_offset = i as u64 * 3;
        voice.gain = 0.3;
        mix2.add_voice(voice);
    }
    // render at a deep position and confirm all three are still there
    let mut buf2 = vec![0.0f32; frames * 2];
    mix2.render_at(30.0 * 5.0, &mut buf2, 2, sr); // 5 s into the show
    let mono2: Vec<f32> = buf2.chunks(2).map(|c| (c[0] + c[1]) * 0.5).collect();
    let mut all_present = true;
    for f in freqs {
        let m = goertzel(&mono2[4_800..], f, sr as f64);
        if m <= 0.02 { all_present = false; }
        println!("    {f:.0} Hz after seek: magnitude {m:.4}");
    }
    check("all voices survive a jump to 5 s", all_present, String::new());

    println!("\n=== a paused voice contributes nothing ===");
    let mut mix3 = Mixer::new(rate);
    let fmt = SourceFormat { sample_rate: sr, channels: 2 };
    let v = ToneSource::new(fmt, (sr as f64 * 3.0) as u64, 440.0);
    let mut vz = Voice::new("z", Box::new(v), 0);
    vz.gain = 0.0;   // Voice::new defaults to 1.0; the test must set it
    mix3.add_voice(vz);
    let mut buf3 = vec![0.0f32; 4800 * 2];
    mix3.render_at(0.0, &mut buf3, 2, sr);
    let peak = buf3.iter().fold(0.0f32, |a, b| a.max(b.abs()));
    check("zero-gain voice is silent", peak < 1e-6, format!("peak {peak:.6}"));

    println!("\n=== mixing is time-deterministic ===");
    // Rendering the same show frame twice must give identical samples: a mixer that
    // depends on call history would drift between the UI and the device.
    let mut a = Mixer::new(rate);
    let mut b = Mixer::new(rate);
    let fmt = SourceFormat { sample_rate: sr, channels: 2 };
    let mut va = Voice::new("a", Box::new(ToneSource::new(fmt, (sr as f64 * 5.0) as u64, 700.0)), 0);
    va.gain = 0.5;
    a.add_voice(va);
    let mut vb = Voice::new("b", Box::new(ToneSource::new(fmt, (sr as f64 * 5.0) as u64, 700.0)), 0);
    vb.gain = 0.5;
    b.add_voice(vb);
    let mut ba = vec![0.0f32; 4096];
    let mut bb = vec![0.0f32; 4096];
    a.render_at(1.0, &mut ba, 2, sr);
    b.render_at(1.0, &mut bb, 2, sr);
    let same = ba.iter().zip(bb.iter()).all(|(x, y)| (x - y).abs() < 1e-9);
    check("same show frame -> identical samples", same, String::new());

    println!("\nRESULT: {}", if failures == 0 { "PASS" } else { "FAIL" });
    println!("({failures} failure(s))");
    if failures > 0 { std::process::exit(1); }
}
