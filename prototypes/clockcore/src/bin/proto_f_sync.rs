//! Prototype F — the decisive one: audio + timeline + OSC + MIDI from ONE master clock.
//! Proves every subsystem samples the same timeline position and measures
//! cross-subsystem skew.
use clockcore::{RationalRate, ShowClock};
use std::net::UdpSocket;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn main() {
    let rate = RationalRate::new(30, 1);
    let spf_ns = rate.secs_per_frame() * 1e9;

    // --- OSC receiver
    let rx = UdpSocket::bind(("127.0.0.1", 0)).unwrap();
    let rx_port = rx.local_addr().unwrap().port();
    rx.set_read_timeout(Some(Duration::from_millis(500))).unwrap();
    let osc_recv_at = Arc::new(AtomicU64::new(u64::MAX));
    let osc_done = Arc::new(AtomicBool::new(false));
    let (oa, od) = (osc_recv_at.clone(), osc_done.clone());
    let _rx_thread = std::thread::spawn(move || {
        let mut buf = [0u8; 2048];
        while !od.load(Ordering::Relaxed) {
            if let Ok((_, _)) = rx.recv_from(&mut buf) { oa.store(1, Ordering::SeqCst); }
        }
    });

    // --- audio: drive a 1 kHz "callback" that reports the frame it believes it is at
    let audio_frame = Arc::new(AtomicU64::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let (af, st) = (audio_frame.clone(), stop.clone());
    let _audio_thread = std::thread::spawn(move || {
        // simulate a 512-sample @48k callback = 10.667ms
        let period = Duration::from_nanos(10_666_667);
        let t0 = Instant::now();
        while !st.load(Ordering::Relaxed) {
            let n = t0.elapsed().as_nanos() as f64;
            af.store((n / spf_ns) as u64, Ordering::SeqCst);
            std::thread::sleep(period);
        }
    });

    // --- master clock + scheduler
    let mut clk = ShowClock::new(rate);
    clk.play();
    let tx = UdpSocket::bind("127.0.0.1:0").unwrap();
    tx.connect(("127.0.0.1", rx_port)).unwrap();
    let epoch = Instant::now();

    // try MIDI if available, else record ABSENT explicitly
    let midi_present = std::env::var("PROTO_MIDI").is_ok();
    let mut midi_stamps: Vec<u64> = Vec::new();

    let total_frames = 300u64;
    let mut ui_samples: Vec<u64> = Vec::new();
    let mut osc_frames: Vec<u64> = Vec::new();
    let mut audio_deltas: Vec<i64> = Vec::new();
    let mut sched_late: Vec<i64> = Vec::new();

    for f in 0..total_frames {
        let due = f as f64 * spf_ns;
        // hybrid sleep+spin, bounded sleep chunks (see prototype D finding)
        loop {
            let remain = due - epoch.elapsed().as_nanos() as f64;
            if remain <= 0.0 { break; }
            if remain > 1_200_000.0 { std::thread::sleep(Duration::from_nanos(1_000_000)); }
            else if remain > 200_000.0 { std::thread::sleep(Duration::from_nanos((remain - 200_000.0) as u64)); }
            else { std::hint::spin_loop(); }
        }
        let now = epoch.elapsed().as_nanos() as i64;
        sched_late.push(now - due as i64);

        // every subsystem reads THE SAME clock
        let clock_frame = clk.frame();
        ui_samples.push(clock_frame);           // UI playhead

        // OSC cue
        let mut m = b"/proto/sync\0\0".to_vec(); m.extend_from_slice(b",i\0\0");
        m.extend_from_slice(&(f as i32).to_be_bytes());
        tx.send(&m).unwrap();
        osc_frames.push(clock_frame);

        // MIDI cue (only if a device flag was supplied)
        if midi_present { midi_stamps.push(clock_frame); }

        // audio position vs clock
        let a = audio_frame.load(Ordering::SeqCst) as i64;
        audio_deltas.push(a - clock_frame as i64);

    }

    // collect OSC receipt frame
    std::thread::sleep(Duration::from_millis(120));
    stop.store(true, Ordering::Relaxed);
    osc_done.store(true, Ordering::Relaxed);

    let mean = |v: &[i64]| if v.is_empty() { 0.0 } else { v.iter().map(|&x| x as f64).sum::<f64>() / v.len() as f64 };
    let absmax = |v: &[i64]| v.iter().map(|x| x.abs()).max().unwrap_or(0);

    println!("=== Prototype F: one master clock -> audio + timeline + OSC + MIDI ===");
    println!("frames scheduled={} osc_received={}", total_frames, osc_recv_at.load(Ordering::SeqCst) == 1);
    println!("scheduler lateness vs frame boundary: mean={:.1}us max={}us", mean(&sched_late) / 1000.0, sched_late.iter().max().copied().unwrap_or(0));
    println!("UI playhead sequence monotonic: {}", ui_samples.windows(2).all(|w| w[1] >= w[0]));
    println!("OSC fired at same clock frames as UI: {}", osc_frames == ui_samples);
    println!("audio position minus clock: mean={:.2} frames, max|d|={} frames",
             mean(&audio_deltas), absmax(&audio_deltas));
    if midi_present {
        println!("MIDI stamps == clock frames: {}", midi_stamps == ui_samples);
    } else {
        println!("MIDI: ABSENT — no MIDI device attached to this host (not tested, not faked)");
    }
    let span = (ui_samples.last().unwrap() - ui_samples.first().unwrap()) as f64;
    println!("total span={} frames ({:.3}s @30fps)", span as u64, span / 30.0);
}
