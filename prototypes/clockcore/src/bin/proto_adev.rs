//! Device enumeration must never block the show. Probe with a timeout and report
//! clearly: this reproduces a real CoreAudio hazard (a Bluetooth default output
//! device can make `output_devices()` block).
use cpal::traits::{DeviceTrait, HostTrait};
use std::sync::mpsc;
use std::time::Duration;

fn main() {
    println!("=== audio device enumeration (bounded) ===");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let host = cpal::default_host();
        let mut names = Vec::new();
        if let Ok(ds) = host.output_devices() {
            for d in ds {
                let n = d.name().unwrap_or_else(|_| "?".into());
                let cfg = d.default_output_config().ok()
                    .map(|c| format!("{:?} {}Hz {}ch", c.sample_format(), c.sample_rate().0, c.channels()))
                    .unwrap_or_else(|| "?".into());
                names.push(format!("OUT  {n:<28} {cfg}"));
            }
        }
        let _ = tx.send(names);
    });
    match rx.recv_timeout(Duration::from_secs(5)) {
        Ok(v) => {
            if v.is_empty() { println!("  (no output devices reported)"); }
            for l in v { println!("  {l}"); }
            println!("RESULT: enumeration completed");
        }
        Err(_) => {
            println!("  enumeration did NOT complete within 5s");
            println!("RESULT: CoreAudio device query blocked; must not run on the show thread");
            println!("        and the app must fall back to the system default silently.");
            std::process::exit(3);
        }
    }
}
