//! Phase 44 — MIDI end to end through real CoreMIDI virtual ports.
//!
//! This machine has no MIDI hardware, so the test creates a virtual output and a
//! virtual input with CoreMIDI. Both are real OS endpoints: the bytes travel through
//! the MIDI server, not through a mock.
use midir::os::unix::{VirtualInput, VirtualOutput};
use showcore::midi::{self, MidiBinding, MidiEvent, MidiMessage, MidiSink};
use std::sync::mpsc;
use std::time::{Duration, Instant};

fn main() {
    let mut fails = 0;
    let mut check = |n: &str, ok: bool, d: String| {
        println!("  [{}] {:<48} {}", if ok { "PASS" } else { "FAIL" }, n, d);
        if !ok { fails += 1; }
    };

    println!("=== Phase 44 — MIDI end to end ===");

    // ---- 1. encoder correctness (no hardware involved)
    let on = MidiMessage::note_on(0, 60, 100);
    check("note_on encodes", on.bytes == vec![0x90, 60, 100], format!("{:?}", on.bytes));
    let off = MidiMessage::note_off(0, 60);
    check("note_off encodes", off.bytes == vec![0x80, 60, 0], format!("{:?}", off.bytes));

    // ---- 2. a real OS-level round trip through virtual CoreMIDI endpoints
    //
    // Create a virtual SOURCE. Another client opens it as an output, which is what
    // the app does in production, and we receive on a virtual DESTINATION.
    let (tx, rx) = mpsc::channel::<Vec<u8>>();

    let sink_in = match midir::MidiInput::new("hs-e2e") {
        Ok(i) => i,
        Err(e) => { println!("  cannot create MidiInput: {e}"); std::process::exit(1); }
    };
    let _conn_in = match sink_in.create_virtual("hs-e2e-INPUT", move |_ts, bytes, _d: &mut ()| {
        let _ = tx.send(bytes.to_vec());
    }, ()) {
        Ok(c) => c,
        Err(e) => { println!("  cannot create virtual input: {e:?}"); std::process::exit(1); }
    };
    std::thread::sleep(Duration::from_millis(400));

    let ports = midi::output_ports();
    println!("  output ports visible: {ports:?}");
    let target = ports.iter().find(|p| p.contains("hs-e2e-INPUT")).cloned();
    check("virtual endpoint is published to the OS", target.is_some(), format!("{target:?}"));

    if let Some(name) = target {
        let out = match midir::MidiOutput::new("hs-e2e-send") {
            Ok(o) => o,
            Err(e) => { println!("  cannot create MidiOutput: {e}"); std::process::exit(1); }
        };
        let port = out.ports().into_iter().find(|p| {
            out.port_name(p).map(|n| n.contains(&name)).unwrap_or(false)
        });
        if let Some(port) = port {
            let mut conn = match out.connect(&port, "hs-e2e-out") {
                Ok(c) => c,
                Err(e) => { println!("  cannot connect: {e}"); std::process::exit(1); }
            };
            let t0 = Instant::now();
            let _ = conn.send(&[0x90, 64, 99]);
            let got = rx.recv_timeout(Duration::from_millis(1000));
            let latency = t0.elapsed().as_secs_f64() * 1000.0;
            check("bytes cross CoreMIDI", matches!(&got, Ok(b) if b.as_slice() == [0x90u8, 64, 99]),
                  format!("{got:?} in {latency:.1} ms"));

            if let Ok(bytes) = got {
                let ev = MidiEvent::decode(&bytes);
                check("received bytes decode to note_on",
                      ev == Some(MidiEvent::NoteOn { channel: 0, note: 64, velocity: 99 }),
                      format!("{ev:?}"));
                let bindings = vec![MidiBinding { channel: 0, note: 64, cue_id: "cue-7".into() }];
                check("binding resolves to the cue",
                      ev.as_ref().and_then(|e| midi::resolve(&bindings, e)).as_deref()
                          == Some("cue-7"), String::new());
            }

            for n in 60..68u8 { let _ = conn.send(&[0x90, n, 80]); }
            let mut seen = Vec::new();
            let deadline = Instant::now() + Duration::from_millis(1000);
            while Instant::now() < deadline && seen.len() < 8 {
                if let Ok(b) = rx.recv_timeout(Duration::from_millis(50)) {
                    if b.len() == 3 && b[0] & 0xF0 == 0x90 { seen.push(b[1]); }
                }
            }
            check("8 notes arrive in order",
                  seen == (60..68u8).collect::<Vec<_>>(), format!("{seen:?}"));
        } else {
            check("could open the published port", false, String::new());
        }
    }

    println!("\nRESULT: {}", if fails == 0 { "PASS" } else { "FAIL" });
    println!("({fails} failure(s))");
    if fails > 0 { std::process::exit(1); }
}
