//! Test the SincResampler in isolation on a synthetic sine: no file, no mixer.
use showcore::audio::resample::{Quality, SincResampler};

fn main() {
    let src = 44100u32;
    let dst = 48000u32;
    let secs = 1.0f64;
    let n_src = (src as f64 * secs) as usize;
    let input: Vec<f32> = (0..n_src)
        .map(|i| (0.5 * (2.0 * std::f64::consts::PI * 1000.0 * i as f64 / src as f64).sin()) as f32)
        .collect();

    let n_out = (dst as f64 * secs) as usize;
    let mut r = SincResampler::new(src, dst, Quality::Balanced);
    let step = r.step();
    println!("step={step:.9} n_src={n_src} n_out={n_out}");

    // Process in one shot with enough input.
    let out = r.process(&input, n_out, 0.0);
    let peak = out.iter().fold(0.0f32, |a, &x| a.max(x.abs()));
    let rms = (out.iter().map(|x| (*x as f64).powi(2)).sum::<f64>() / out.len() as f64).sqrt();
    println!("ONE-SHOT: peak={peak:.4} rms={rms:.4} (expect peak 0.5, rms 0.3536)");
    println!("first 8: {:?}", &out[0..8]);
    println!("mid   8: {:?}", &out[2000..2008]);

    // Zero-crossing frequency estimate on the middle.
    let mid = &out[1000..3000];
    let zc = mid.windows(2).filter(|w| (w[0] <= 0.0) != (w[1] <= 0.0)).count();
    println!("ZC estimate over 2000 samples: {:.1} Hz", zc as f64 / 2.0 * dst as f64 / mid.len() as f64);
}
