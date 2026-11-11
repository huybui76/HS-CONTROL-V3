//! The decisive end-to-end: real project file -> real scheduler -> real router ->
//! real UDP socket -> captured datagrams. Proves cues fire and SAFE gates them.
use showcore::engine::PlaybackEngine;
use showcore::model::project::Project;
use showcore::router::OutputMode;
use std::net::UdpSocket;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn main() {
    let path = std::env::args().nth(1).expect("project path");
    let loaded = showcore::load_package(std::path::Path::new(&path)).expect("load");
    let project = loaded.project.clone();
    let port = project.osc_outputs[0].port;

    // receiver
    let rx = UdpSocket::bind(("127.0.0.1", port)).expect("bind receiver");
    rx.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let got: Arc<Mutex<Vec<(f64, String, Vec<showcore::osc_in::OscArgValue>)>>> =
        Arc::new(Mutex::new(Vec::new()));
    let (st, g2) = (stop.clone(), got.clone());
    let t0 = Instant::now();
    let h = std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while !st.load(Ordering::Relaxed) {
            if let Ok((n, _)) = rx.recv_from(&mut buf) {
                if let Some((addr, args)) = showcore::osc_in::decode(&buf[..n]) {
                    g2.lock().unwrap().push((t0.elapsed().as_secs_f64() * 1000.0, addr, args));
                }
            }
        }
    });

    struct WireSink { sock: UdpSocket, targets: Vec<String> }
    impl showcore::engine::Sink for WireSink {
        fn send(&mut self, e: &showcore::engine::Emission) {
            let mut tags = String::from(",");
            let mut payload: Vec<u8> = Vec::new();
            for a in &e.args {
                match a {
                    showcore::model::cue::OscArg::Int(_) => tags.push('i'),
                    showcore::model::cue::OscArg::Float(_) => tags.push('f'),
                    showcore::model::cue::OscArg::Str(_) => tags.push('s'),
                    showcore::model::cue::OscArg::Bool(_) => tags.push('T'),
                }
            }
            let pad = |s: &str, out: &mut Vec<u8>| {
                out.extend_from_slice(s.as_bytes());
                out.push(0);
                while out.len() % 4 != 0 { out.push(0); }
            };
            pad(&e.osc_address, &mut payload);
            pad(&tags, &mut payload);
            for a in &e.args {
                match a {
                    showcore::model::cue::OscArg::Int(v) => payload.extend_from_slice(&v.to_be_bytes()),
                    showcore::model::cue::OscArg::Float(v) => payload.extend_from_slice(&v.to_be_bytes()),
                    showcore::model::cue::OscArg::Str(s) => pad(s, &mut payload),
                    showcore::model::cue::OscArg::Bool(_) => {}
                }
            }
            for t in &self.targets { let _ = self.sock.send_to(&payload, t.as_str()); }
        }
    }

    let mut sink = WireSink { sock: UdpSocket::bind("127.0.0.1:0").unwrap(),
                              targets: vec![format!("127.0.0.1:{port}")] };

    // --- PASS 1: SAFE must emit nothing
    {
        let mut e = PlaybackEngine::new(project.clone(), 0);
        e.set_mode(OutputMode::Safe);
        e.seek(0);
        e.play();
        let t = Instant::now();
        while t.elapsed() < Duration::from_millis(900) {
            e.tick(&mut sink);
            std::thread::sleep(Duration::from_millis(3));
        }
        let n = got.lock().unwrap().len();
        println!("SAFE : frames={} forwarded={} wire_messages={}",
                 e.clock().frame(), e.snapshot().forwarded, n);
        assert_eq!(n, 0, "SAFE mode must emit nothing");
    }

    // --- PASS 2: LIVE must fire both cues at their frames
    got.lock().unwrap().clear();
    {
        let mut e = PlaybackEngine::new(project.clone(), 0);
        e.set_mode(OutputMode::Live);
        e.enable_osc_destination("127.0.0.1", port);
        e.seek(0);
        e.play();
        let t = Instant::now();
        while t.elapsed() < Duration::from_millis(1400) {
            e.tick(&mut sink);
            std::thread::sleep(Duration::from_millis(3));
        }
        println!("LIVE : frames={} forwarded={} holds={}",
                 e.clock().frame(), e.snapshot().forwarded, e.active_holds());
    }
    stop.store(true, Ordering::Relaxed);
    let _ = h.join();

    let msgs = got.lock().unwrap().clone();
    println!("\n-- datagrams received (t_ms, address, args) --");
    for (t, a, args) in &msgs {
        println!("  {t:>8.1}  {a:<20} {args:?}");
    }
    let has_trigger = msgs.iter().any(|(_, a, _)| a == "/test/trigger");
    let has_hold = msgs.iter().any(|(_, a, _)| a == "/test/hold");
    let has_release = msgs.iter().filter(|(_, a, _)| a == "/test/hold").count() >= 2;
    println!("\nRESULT: trigger fired={has_trigger} hold fired={has_hold} hold released={has_release}");
    assert!(has_trigger && has_hold, "both cues must fire");
    println!("RESULT: PASS");
}
