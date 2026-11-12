//! End-to-end: real engine -> real router -> real UDP OSC -> real receiver.
//! Proves the Phase 3 core emits correct OSC on the wire in both SAFE and LIVE.
use showcore::engine::{Emission, EmissionKind, PlaybackEngine, Sink};
use showcore::model::cue::{Cue, CueMode, OscArg};
use showcore::model::project::Project;
use showcore::router::OutputMode;
use std::net::UdpSocket;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

struct WireSink {
    addr: std::net::SocketAddr,
    log: Arc<Mutex<Vec<(f64, String, Vec<OscArg>)>>>,
    t0: Instant,
}

impl Sink for WireSink {
    fn send(&mut self, e: &Emission) {
        if e.kind == EmissionKind::HoldEnd {
            // represent release as a distinct address suffix for observability
        }
        let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        let args: Vec<rosc::OscType> = e.args.iter().map(|a| match a {
            OscArg::Int(i) => rosc::OscType::Int(*i),
            OscArg::Float(f) => rosc::OscType::Float(*f),
            OscArg::Str(s) => rosc::OscType::String(s.clone()),
            OscArg::Bool(b) => rosc::OscType::Bool(*b),
        }).collect();
        let pkt = rosc::OscPacket::Message(rosc::OscMessage {
            addr: e.osc_address.clone(),
            args,
        });
        let bytes = rosc::encoder::encode(&pkt).unwrap();
        let _ = sock.send_to(&bytes, self.addr);
        self.log.lock().unwrap().push((
            self.t0.elapsed().as_secs_f64() * 1000.0,
            e.osc_address.clone(),
            e.args.clone(),
        ));
    }
}

fn main() {
    println!("=== Phase 3 E2E: engine -> UDP OSC ===");
    let rx = UdpSocket::bind("127.0.0.1:0").unwrap();
    let addr = rx.local_addr().unwrap();
    rx.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
    let stop = Arc::new(AtomicBool::new(false));

    let rx_stop = stop.clone();
    let collector = Arc::new(Mutex::new(Vec::<(f64, String, Vec<OscArg>)>::new()));
    let coll = collector.clone();
    let t0 = Instant::now();
    let rx_thread = std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while !rx_stop.load(Ordering::SeqCst) {
            match rx.recv_from(&mut buf) {
                Ok((n, _)) => {
                    if let Ok((_, rosc::OscPacket::Message(m))) = rosc::decoder::decode_udp(&buf[..n]) {
                        coll.lock().unwrap().push((
                            t0.elapsed().as_secs_f64() * 1000.0,
                            m.addr,
                            m.args.iter().map(|a| match a {
                                rosc::OscType::Int(i) => OscArg::Int(*i),
                                rosc::OscType::Float(f) => OscArg::Float(*f),
                                rosc::OscType::String(s) => OscArg::Str(s.clone()),
                                rosc::OscType::Bool(b) => OscArg::Bool(*b),
                                _ => OscArg::Int(-999),
                            }).collect(),
                        ));
                    }
                }
                Err(_) => {}
            }
        }
    });

    // Build a small show: 3 cues, one of them a hold.
    let mut p = Project::new("E2E");
    let mut c1 = Cue::new("c1", "Clip 1");
    c1.osc_address = "/composition/layers/1/clips/1/connect".into();
    c1.default_args = vec![OscArg::Int(1)];
    let mut c2 = Cue::new("c2", "Opacity");
    c2.default_mode = CueMode::Hold;
    c2.default_duration_frames = 8;
    c2.osc_address = "/composition/layers/1/video/opacity".into();
    c2.default_args = vec![OscArg::Float(0.5)];
    let mut c3 = Cue::new("c3", "Column");
    c3.osc_address = "/composition/columns/2/connect".into();
    c3.default_args = vec![OscArg::Int(1)];
    for (mut c, at) in [(c1, 0u64), (c2, 6), (c3, 12)] {
        c.folder_id = Some("main".into());
        p.add_cue_to_folder(c, "main").unwrap();
        let cue = p.cues.values().last().unwrap().clone();
        p.add_instance(showcore::model::instance::CueInstance::from_cue(
            format!("i-{at}"), &cue, at, "v1")).unwrap();
    }

    let mut eng = PlaybackEngine::new(p, 0);
    eng.play_song(Some("main".into()));

    // --- SAFE mode must emit nothing
    {
        let mut sink = WireSink { addr, log: Arc::new(Mutex::new(Vec::new())), t0 };
        eng.play();
        for _ in 0..30 {
            eng.tick(&mut sink);
            std::thread::sleep(Duration::from_millis(10));
        }
        println!("SAFE mode: engine forwarded={} dropped={} wire_messages={}",
                 eng.snapshot().forwarded,
                 eng.snapshot().dropped_safe,
                 collector.lock().unwrap().len());
        assert_eq!(collector.lock().unwrap().len(), 0, "SAFE must be silent");
    }

    // --- LIVE mode, full run
    collector.lock().unwrap().clear();
    let mut p2 = Project::new("E2E");
    p2.osc_outputs = vec![showcore::model::project::OscTarget {
        id: "out1".into(),
        name: "test".into(),
        host: addr.ip().to_string(),
        port: addr.port(),
        enabled: true,
    }];
    for (cue, at) in eng_project_cues() {
        let mut cue = cue;
        cue.folder_id = Some("main".into());
        p2.add_cue_to_folder(cue, "main").unwrap();
        let c = p2.cues.values().last().unwrap().clone();
        p2.add_instance(showcore::model::instance::CueInstance::from_cue(
            format!("i2-{at}"), &c, at, "v1")).unwrap();
    }
    let mut eng = PlaybackEngine::new(p2, 0);
    eng.play_song(Some("main".into()));
    eng.enable_osc_destination(&addr.ip().to_string(), addr.port());
    eng.set_mode(OutputMode::Live);
    eng.play();
    {
        let sink_log = Arc::new(Mutex::new(Vec::new()));
        let mut sink = WireSink { addr, log: sink_log.clone(), t0 };
        let start = Instant::now();
        let mut last_frame = u64::MAX;
        while start.elapsed() < Duration::from_millis(900) {
            let n = eng.tick(&mut sink);
            let snap = eng.snapshot();
            if snap.frame != last_frame {
                last_frame = snap.frame;
            }
            if !n.is_empty() {
                println!("    tick frame={} emitted {:?}", snap.frame,
                         n.iter().map(|e| (e.cue_id.clone(), e.kind)).collect::<Vec<_>>());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let snap = eng.snapshot();
        let sent = sink_log.lock().unwrap().len();
        let on_wire = collector.lock().unwrap().len();
        println!("LIVE: frame={} state={:?} forwarded={} dropped={} holds={} sink_sends={} wire_messages={}",
                 snap.frame, snap.state, snap.forwarded, snap.dropped_safe,
                 eng.active_holds(), sent, on_wire);
        assert_eq!(sent, on_wire, "each forwarded emission must produce exactly one datagram");
    }

    stop.store(true, Ordering::SeqCst);
    let _ = rx_thread.join();
    println!("\n-- messages received on the wire (t_ms, address, args) --");
    for (t, a, args) in collector.lock().unwrap().iter() {
        println!("  {t:>8.1} ms  {a:<45} {args:?}");
    }
    assert!(!collector.lock().unwrap().is_empty(), "LIVE must produce traffic");
    println!("\nRESULT: SAFE silent, LIVE delivers real OSC datagrams. PASS");
}

fn eng_project_cues() -> Vec<(Cue, u64)> {
    let mut c1 = Cue::new("c1", "Clip 1");
    c1.osc_address = "/composition/layers/1/clips/1/connect".into();
    c1.default_args = vec![OscArg::Int(1)];
    let mut c2 = Cue::new("c2", "Opacity");
    c2.default_mode = CueMode::Hold;
    c2.default_duration_frames = 8;
    c2.osc_address = "/composition/layers/1/video/opacity".into();
    c2.default_args = vec![OscArg::Float(0.5)];
    let mut c3 = Cue::new("c3", "Column");
    c3.osc_address = "/composition/columns/2/connect".into();
    c3.default_args = vec![OscArg::Int(1)];
    vec![(c1, 0), (c2, 6), (c3, 12)]
}
