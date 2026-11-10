//! Prototype B — waveform pyramid: decode ONCE, build multi-resolution peaks,
//! then answer zoom/scroll queries from the cache. Measures peak-build cost and
//! query latency, and proves no re-decode happens on zoom.
use std::path::Path;
use std::time::Instant;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::DecoderOptions;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

fn decode(path: &str) -> (Vec<f32>, u32, f64) {
    let t0 = Instant::now();
    let file = std::fs::File::open(path).expect("open");
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = Path::new(path).extension().and_then(|e| e.to_str()) { hint.with_extension(ext); }
    let probed = symphonia::default::get_probe()
        .format(&hint, mss, &FormatOptions { enable_gapless: true, ..Default::default() }, &MetadataOptions::default())
        .expect("probe");
    let mut format = probed.format;
    let track = format.default_track().expect("track").clone();
    let sample_rate = track.codec_params.sample_rate.unwrap_or(48000);
    let mut decoder = symphonia::default::get_codecs().make(&track.codec_params, &DecoderOptions::default()).expect("decoder");
    let mut out: Vec<f32> = Vec::new();
    let mut channels = 1usize;
    while let Ok(packet) = format.next_packet() {
        if packet.track_id() != track.id { continue; }
        match decoder.decode(&packet) {
            Ok(decoded) => {
                channels = decoded.spec().channels.count();
                let mut sb = SampleBuffer::<f32>::new(decoded.capacity() as u64, *decoded.spec());
                sb.copy_interleaved_ref(decoded);
                let s = sb.samples();
                if channels > 1 { for f in s.chunks(channels) { out.push(f.iter().sum::<f32>() / channels as f32); } }
                else { out.extend_from_slice(s); }
            }
            Err(symphonia::core::errors::Error::DecodeError(_)) => continue,
            Err(_) => break,
        }
    }
    let secs = Instant::now().duration_since(t0).as_secs_f64();
    let _ = channels;
    (out, sample_rate, secs)
}

/// Multi-resolution peak pyramid. Level k has `base/k` bins.
/// Storing min/max per bin lets any zoom draw from O(visible px) bins.
struct Pyramid { levels: Vec<Vec<(f32, f32)>>, base: usize, samples: usize }

impl Pyramid {
    fn build(sample: &[f32], base_bins: usize) -> (Self, f64) {
        let t0 = Instant::now();
        let mut levels = Vec::new();
        // level 0: base_bins bins over the whole sample
        let l0: Vec<(f32, f32)> = {
            let n = sample.len();
            let mut v = Vec::with_capacity(base_bins);
            for i in 0..base_bins {
                let a = i * n / base_bins;
                let b = ((i + 1) * n / base_bins).max(a + 1).min(n);
                let mut mn = f32::MAX; let mut mx = f32::MIN;
                for &s in &sample[a..b] { if s < mn { mn = s } if s > mx { mx = s } }
                v.push((mn, mx));
            }
            v
        };
        levels.push(l0);
        // higher levels: pairwise reduce
        let mut cur = levels[0].clone();
        while cur.len() > 16 {
            let next: Vec<(f32, f32)> = cur.chunks(2).map(|c| {
                let mn = c.iter().map(|x| x.0).fold(f32::MAX, f32::min);
                let mx = c.iter().map(|x| x.1).fold(f32::MIN, f32::max);
                (mn, mx)
            }).collect();
            levels.push(next.clone());
            cur = next;
        }
        (Pyramid { levels, base: base_bins, samples: sample.len() }, t0.elapsed().as_secs_f64() * 1000.0)
    }
    /// Query exactly `px` bins for a visible sample window [s0,s1).
    fn query(&self, s0: usize, s1: usize, px: usize) -> Vec<(f32, f32)> {
        let lvl = self.levels.iter().rev().find(|l| l.len() >= px).or_else(|| self.levels.first()).unwrap();
        let n = self.samples;
        let mut out = Vec::with_capacity(px);
        for i in 0..px {
            let a = s0 + (s1 - s0) * i / px;
            let b = (s0 + (s1 - s0) * (i + 1) / px).max(a + 1).min(n);
            // map sample range -> this level's bins, then aggregate
            let la = a * lvl.len() / n;
            let lb = (b * lvl.len() / n).max(la + 1).min(lvl.len());
            let mut mn = f32::MAX; let mut mx = f32::MIN;
            for &(x, y) in &lvl[la..lb] { if x < mn { mn = x } if y > mx { mx = y } }
            out.push((mn, mx));
        }
        out
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let path = args.get(1).cloned().unwrap_or_else(|| "testmedia/tone-3min.mp3".into());
    let zoom_queries = 400;

    println!("=== Prototype B: waveform decode + pyramid ===");
    let (samples, sr, dec_secs) = decode(&path);
    let dur = samples.len() as f64 / sr as f64;
    println!("file={path} samples={} sr={} dur={:.2}s decode={:.0}ms  audio_mem={:.2}MB",
             samples.len(), sr, dur, dec_secs * 1000.0, samples.len() as f64 * 4.0 / 1e6);

    let (pyr, build_ms) = Pyramid::build(&samples, 4096);
    let lv: Vec<usize> = pyr.levels.iter().map(|l| l.len()).collect();
    println!("pyramid build={:.1}ms levels={:?} peak_mem={:.2}MB",
             build_ms, lv, lv.iter().sum::<usize>() as f64 * 8.0 / 1e6);

    // Simulate zoom/scroll: 400 queries at varying px widths, NO re-decode.
    let mut times = Vec::with_capacity(zoom_queries);
    let mut checksum = 0.0f64;
    for i in 0..zoom_queries {
        let px = 200 + (i % 40) * 80;              // 200..3320 px
        let vis = (samples.len() / 8).max(1000);   // visible window
        let s0 = (i * 7919) % (samples.len().saturating_sub(vis).max(1));
        let t0 = Instant::now();
        let v = pyr.query(s0, (s0 + vis).min(samples.len()), px);
        times.push(t0.elapsed().as_secs_f64() * 1000.0);
        checksum += v.iter().map(|x| (x.0 + x.1) as f64).sum::<f64>();
    }
    times.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = times.len();
    println!("query n={} p50={:.3}ms p95={:.3}ms p99={:.3}ms max={:.3}ms (checksum {:.1})",
             n, times[n / 2], times[(n as f64 * 0.95) as usize], times[(n as f64 * 0.99) as usize], times[n - 1], checksum);
    println!("framework under test: symphonia (pure-Rust decode) + in-memory pyramid; re-decodes on zoom: 0");

    // Redraw budget: how many times can a 4ms frame draw from the pyramid?
    let t0 = Instant::now();
    for _ in 0..100 { let _ = pyr.query(0, samples.len().min(samples.len() / 4), 1920); }
    println!("full-width 1920px query = {:.3}ms", t0.elapsed().as_secs_f64() * 1000.0 / 100.0);
}
