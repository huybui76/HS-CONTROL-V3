//! Phase 6 evidence: audio synchronisation against the master clock.
//!
//! Renders audio in device-sized buffers at a *simulated real-time* pace, while
//! the show clock runs freely, and measures every buffer's alignment error.
//! This is the measurement Phase 2 could not make (it only showed co-scheduling).
use showcore::audio::mixer::{Mixer, Voice};
use showcore::audio::source::{SourceFormat, ToneSource};
use showcore::clock::ShowClock;
use showcore::time::Rate;
use std::time::{Duration, Instant};

fn main() {
    let rate = Rate::FPS_30;
    let sr = 48_000u32;
    let ch = 2u16;
    let buffer_frames = 512usize; // matches the measured device callback
    let blocks = 600; // ~6.4 s of audio

    println!("=== Phase 6: audio sync against the master clock ===");
    println!("device: {}Hz {}ch, buffer {} frames ({:.2} ms)",
             sr, ch, buffer_frames, buffer_frames as f64 / sr as f64 * 1000.0);

    let mut clock = ShowClock::new(rate);
    let mut mixer = Mixer::new(rate);

    let fmt = SourceFormat { sample_rate: sr, channels: ch };
    let mut v = Voice::new("tone", Box::new(ToneSource::new(fmt, sr as u64 * 30, 440.0)), 0);
    v.duration_frames = 0;
    mixer.add_voice(v);

    let mut buf = vec![0.0f32; buffer_frames * ch as usize];
    let block_dur = Duration::from_secs_f64(buffer_frames as f64 / sr as f64);

    // Audio thread begins at show frame 0.
    clock.play();
    let t0 = Instant::now();
    let mut show_pos = 0.0f64;
    let mut errors: Vec<f64> = Vec::with_capacity(blocks);
    let mut max_abs_err = 0.0f64;
    let mut late_blocks = 0u64;

    for i in 0..blocks {
        // When should this block have been rendered?
        let due = block_dur * i as u32;
        let now = t0.elapsed();
        if now > due + block_dur {
            late_blocks += 1;
        } else if due > now {
            std::thread::sleep(due - now);
        }

        // The clock is the only source of truth for position.
        let clock_pos = clock.position().as_f64();
        // Render from where audio left off, then compare with the clock.
        let err = show_pos - clock_pos;
        errors.push(err);
        if err.abs() > max_abs_err { max_abs_err = err.abs(); }

        show_pos = mixer.render_at(show_pos, &mut buf, ch, sr);
    }

    errors.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = errors.len();
    let mean = errors.iter().sum::<f64>() / n as f64;
    let pct = |p: f64| errors[((n as f64 * p / 100.0) as usize).min(n - 1)];
    let wall = t0.elapsed().as_secs_f64();
    let audio_secs = blocks as f64 * buffer_frames as f64 / sr as f64;

    println!("blocks={blocks} wall={wall:.3}s audio={audio_secs:.3}s late_blocks={late_blocks}");
    println!("audio position minus clock (frames):");
    println!("  mean={mean:+.4}  p1={:+.4}  p50={:+.4}  p99={:+.4}  max|e|={max_abs_err:.4}",
             pct(1.0), pct(50.0), pct(99.0));
    let max_ms = max_abs_err / rate.as_f64() * 1000.0;
    println!("  max|e| = {max_abs_err:.4} frames = {max_ms:.3} ms");
    println!("mixer stats: {:?}", mixer.stats());

    // Synchronisation verdict: an error below one frame is inaudible for cue work;
    // below 10 ms is inaudible as an echo. Report both thresholds.
    let ok_frame = max_abs_err < 1.0;
    let ok_10ms = max_ms < 10.0;
    println!("\nRESULT: within 1 frame: {ok_frame}   within 10 ms: {ok_10ms}");
    println!("RESULT: resyncs={} (must be 0 in steady state)",
             mixer.stats().resyncs);
    assert_eq!(mixer.stats().resyncs, 0, "steady-state playback must never re-seek");
    assert!(ok_frame, "audio drifted more than one frame from the clock");
}
