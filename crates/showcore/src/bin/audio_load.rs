//! Audio dropouts while the rest of the show is running.
//!
//! audio_xrun proved the stream is clean when it has the machine to itself. A real
//! show never does: the tick thread, an OSC listener, an LTC capture thread and a
//! WebKit render are all competing, and 10k cues make the scheduler work for its
//! budget. This runs all of that at once and counts dropped device periods.
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use showcore::audio::bridge::{AudioBridge, SharedMixer};
use showcore::audio::mixer::Voice;
use showcore::audio::source::{SourceFormat, ToneSource};
use showcore::engine::PlaybackEngine;
use showcore::ltc::LtcDecoder;
use showcore::ltc_input::LtcState;
use showcore::model::cue::{Cue, CueMode, OscArg};
use showcore::model::project::Project;
use showcore::router::OutputMode;
use showcore::time::Rate;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

struct NullSink;
impl showcore::engine::Sink for NullSink {
    fn send(&mut self, _e: &showcore::engine::Emission) {}
}

fn main() {
    let secs: u64 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(10);
    let cues: usize = std::env::args().nth(2).and_then(|s| s.parse().ok()).unwrap_or(10_000);
    println!("=== audio under concurrent show load ({secs}s, {cues} cues) ===");

    let host = cpal::default_host();
    let dev = host.output_devices().expect("devices")
        .find(|d| d.name().unwrap_or_default().to_lowercase().contains("loopback"))
        .or_else(|| host.default_output_device()).expect("output");
    let cfg = dev.default_output_config().expect("config");
    let (sr, ch) = (cfg.sample_rate().0, cfg.channels());
    println!("device: {} {sr} Hz {ch} ch", dev.name().unwrap_or_default());

    let rate = Rate::FPS_30;
    let stop = Arc::new(AtomicBool::new(false));

    // ---- concurrent load 1: a 10k-cue project being scheduled every frame
    // --self-test: sleep 40 ms inside one callback to prove the detector works.
    let self_test = std::env::args().any(|a| a == "--self-test");
    let mut project = Project::new("load");
    for i in 0..cues {
        let mut c = Cue::new(format!("c{i}"), format!("cue {i}"));
        c.default_mode = CueMode::Trigger;
        c.osc_address = "/x".into();
        c.default_args = vec![OscArg::Int(1)];
        project.add_placed_cue(c, i as u64 * 6, "v1").ok();
    }
    let mut engine = PlaybackEngine::new(project, 0);
    engine.set_mode(OutputMode::Live);
    engine.enable_osc_destination("127.0.0.1", 1); // counted, not actually useful
    engine.play();
    let tick_count = Arc::new(AtomicUsize::new(0));
    {
        let (st, tc) = (stop.clone(), tick_count.clone());
        std::thread::Builder::new().name("load-tick".into()).spawn(move || {
            let mut sink = NullSink;
            let t0 = Instant::now();
            while !st.load(Ordering::Relaxed) {
                engine.set_frame_for_test((t0.elapsed().as_secs_f64() * 30.0) as u64);
                let _ = engine.tick(&mut sink);
                tc.fetch_add(1, Ordering::Relaxed);
                std::thread::sleep(Duration::from_micros(500));
            }
        }).unwrap();
    }

    // ---- concurrent load 2: LTC decoding from a synthetic stream
    let ltc_frames = Arc::new(AtomicUsize::new(0));
    {
        let (st, lf) = (stop.clone(), ltc_frames.clone());
        std::thread::Builder::new().name("load-ltc".into()).spawn(move || {
            let state = LtcState::new();
            let mut dec = LtcDecoder::new(48_000, rate);
            let mut n = 0u32;
            while !st.load(Ordering::Relaxed) {
                let sig = showcore::ltc::encode_frame(0, 0, (n / 30) % 60, n % 30, false, 48_000, rate);
                state.feed(&mut dec, &sig);
                lf.store(state.total() as usize, Ordering::Relaxed);
                n += 1;
            }
        }).unwrap();
    }

    // ---- concurrent load 3: an OSC listener thread hammering a UDP socket
    let osc_recv = Arc::new(AtomicUsize::new(0));
    {
        let (st, orx) = (stop.clone(), osc_recv.clone());
        std::thread::Builder::new().name("load-osc".into()).spawn(move || {
            let sock = std::net::UdpSocket::bind("127.0.0.1:7999").ok();
            let Some(sock) = sock else { return };
            sock.set_read_timeout(Some(Duration::from_millis(20))).ok();
            let mut buf = [0u8; 1024];
            while !st.load(Ordering::Relaxed) {
                if let Ok((n, _)) = sock.recv_from(&mut buf) {
                    if showcore::osc_in::decode(&buf[..n]).is_some() {
                        orx.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
        }).unwrap();
    }
    // a sender so the listener actually does work
    {
        let st = stop.clone();
        std::thread::Builder::new().name("load-osc-tx".into()).spawn(move || {
            let s = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
            while !st.load(Ordering::Relaxed) {
                for _ in 0..50 {
                    let _ = s.send_to(&[0x2f, b'x', 0, 0, 0x2c, 0, 0, 0], ("127.0.0.1", 7999));
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        }).unwrap();
    }

    // ---- the audio stream
    let shared = SharedMixer::new(rate);
    {
        let mut m = shared.inner_mut();
        let q = m.quality();
        m.set_device_rate(sr, q);
        let fmt = SourceFormat { sample_rate: sr, channels: 2 };
        let fmt44 = SourceFormat { sample_rate: 44_100, channels: 2 };
        for (i, f) in [440.0, 1000.0].iter().enumerate() {
            let mut v = Voice::new(format!("a{i}"), Box::new(ToneSource::new(fmt, sr as u64 * 60, *f)), 0);
            v.gain = 0.05;
            m.add_voice(v);
        }
        let mut v = Voice::new("rs", Box::new(ToneSource::new(fmt44, 44_100 * 60, 2500.0)), 0);
        v.gain = 0.05;
        m.add_voice(v);
        m.prepare_resamplers();
    }
    let bridge = AudioBridge::new();
    bridge.publish(0.0);
    bridge.set_running(true);
    let sink = bridge.sink(shared.clone());
    let sink_mx = Arc::new(std::sync::Mutex::new(sink));
    let sm = sink_mx.clone();
    let injected = Arc::new(AtomicBool::new(false));
    let self_test_cb = Arc::new(AtomicUsize::new(0));
    let inj = injected.clone();
    let stc = self_test_cb.clone();
    let stream = dev.build_output_stream(&cfg.config(), move |data: &mut [f32], _| {
        if self_test {
            // stall on callback 100, well after the settling window
            let n = self_test_cb.fetch_add(1, Ordering::Relaxed);
            if n == 100 && !inj.swap(true, Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(40));
            }
        }
        if let Ok(mut s) = sm.try_lock() {
            use showcore::audio::AudioSink as _;
            s.render(data, ch, sr);
        } else {
            for x in data.iter_mut() { *x = 0.0; }
        }
    }, |e| eprintln!("stream error: {e}"), None).expect("stream");
    stream.play().expect("play");

    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(secs) {
        bridge.publish(t0.elapsed().as_secs_f64() * rate.as_f64());
        std::thread::sleep(Duration::from_millis(4));
    }
    bridge.set_running(false);
    stop.store(true, Ordering::Relaxed);
    std::thread::sleep(Duration::from_millis(200));
    drop(stream);

    let callbacks = bridge.callbacks();
    let gaps = bridge.gaps();
    let stale = bridge.stale_renders();
    println!("\nconcurrent load:");
    println!("  scheduler ticks   : {}", tick_count.load(Ordering::Relaxed));
    println!("  LTC frames decoded: {}", ltc_frames.load(Ordering::Relaxed));
    println!("  OSC messages recv : {}", osc_recv.load(Ordering::Relaxed));
    println!("audio:");
    println!("  callbacks         : {callbacks}");
    println!("  dropped periods   : {gaps}");
    println!("  stale publishes   : {stale}");
    println!("  underruns (work > period): {}", bridge.underruns());
    println!("  overruns  (late arrival) : {}", bridge.overruns());
    println!("  max callback work        : {:.3} ms", bridge.max_work_ms());
    println!("  max callback gap  : {:.3} ms (expected {:.3})",
             bridge.max_callback_interval_ms(), 512.0 / sr as f64 * 1000.0);

    let ok = callbacks > 100 && gaps == 0;
    println!("\nRESULT: {}", if ok { "PASS" } else { "FAIL" });
    if !ok { std::process::exit(1); }
}
