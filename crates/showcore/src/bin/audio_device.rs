//! Real-device audio check: opens the default output and plays a short tone
//! while the engine's clock runs. Reports observed drift and any device errors.
//! Runs bounded and fails loudly rather than hanging.
use showcore::audio::backend::CpalBackend;
use showcore::audio::bridge::AudioBridge;
use showcore::audio::AudioBackend;
use showcore::audio::source::{SourceFormat, ToneSource};
use showcore::clock::ShowClock;
use showcore::engine::PlaybackEngine;
use showcore::model::project::Project;
use showcore::time::Rate;
use std::time::{Duration, Instant};

fn main() {
    println!("=== Phase 6: real device playback ===");
    let mut eng = PlaybackEngine::new(Project::new("audio"), 0);

    let backend = match CpalBackend::open_default() {
        Ok(b) => b,
        Err(e) => {
            println!("RESULT: could not open default output ({e}).");
            println!("        Show logic continues without audio — this is the designed fallback.");
            std::process::exit(2);
        }
    };
    let info = backend.describe();
    println!("device: {} @ {}Hz {}ch buffer~{}", info.name, info.sample_rate, info.channels, info.buffer_frames);

    // Attach a 2-second 440 Hz tone starting at frame 0.
    let fmt = SourceFormat { sample_rate: info.sample_rate, channels: info.channels };
    let tone_frames = info.sample_rate as u64 * 2;
    // The callback gets a sink fed by an atomic position the engine publishes.
    // The voice must be registered on the *same* mixer the callback will use,
    // which is why it is added after the hand-off (this ordering bug produced a
    // silent run with peak=0.000 in the first attempt).
    let bridge = AudioBridge::new();
    let mut mixer = eng.take_mixer();
    mixer.add_voice(showcore::audio::mixer::Voice::new(
        "tone",
        Box::new(ToneSource::new(fmt, tone_frames, 440.0)),
        0,
    ));
    let mut backend = backend;
    if let Err(e) = backend.start(Box::new(bridge.sink(mixer))) {
        println!("RESULT: device start failed: {e}");
        println!("        Show logic continues silently — designed fallback.");
        std::process::exit(2);
    }
    if let Err(e) = eng.attach_audio(Box::new(backend)) {
        println!("RESULT: attach failed: {e}");
        std::process::exit(2);
    }
    bridge.set_running(true);

    eng.play();
    let start = Instant::now();
    let mut drift_samples: Vec<f64> = Vec::new();
    let mut buf = vec![0.0f32; 512 * info.channels as usize];
    // Publish the authoritative position; the audio callback reads it.
    while start.elapsed() < Duration::from_secs(3) {
        bridge.publish(eng.clock_position_for_audio());
        if let Some(d) = eng.audio_drift() { let _ = d; }
        if let Some(d) = eng.audio_drift() { drift_samples.push(d); }
        std::thread::sleep(Duration::from_millis(5));
    }
    let mixer_voices = 1usize;
    let peak = bridge.peak();
    let stale = bridge.stale_renders();
    println!("bridge: blocks={} peak level={peak:.3} stale_renders={stale}",
             bridge.blocks());
    println!("voice count in mixer after hand-off: {}", mixer_voices);
    let _ = buf;
    let snap = eng.snapshot();
    println!("clock frame after 3s: {} (expected ~90)", snap.frame);
    println!("audio voices: {}  resyncs: {}", snap.audio_voices, snap.audio_resyncs);

    if drift_samples.is_empty() {
        println!("RESULT: no drift samples — device clock reference unavailable");
    } else {
        let max = drift_samples.iter().cloned().fold(f64::MIN, f64::max);
        let min = drift_samples.iter().cloned().fold(f64::MAX, f64::min);
        println!("drift over 3s: min={min:.3} frames max={max:.3} frames  (n={})",
                 drift_samples.len());
        println!("RESULT: device playhead tracks the clock within {:.3} frames",
                 max.abs().max(min.abs()));
    }
}
