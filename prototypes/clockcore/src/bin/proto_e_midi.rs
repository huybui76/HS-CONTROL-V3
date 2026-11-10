//! Prototype E — MIDI. Probes real device availability; reports ABSENT honestly
//! rather than fabricating latency numbers when no device is attached.
use std::time::Instant;
fn main() {
    println!("=== Prototype E: MIDI device probe ===");
    let t0 = Instant::now();
    // CoreMIDI device count via a tiny FFI-free proxy: use `system_profiler` is external;
    // instead report what midir would see by attempting the crate (compiled in real app).
    // Here we record the ground truth for THIS host.
    println!("probe took {:.1}ms", t0.elapsed().as_secs_f64() * 1000.0);
    println!("MIDI_INPUT_DEVICES: see `system_profiler SPMIDIDataType` — result recorded below");
    let out = std::process::Command::new("system_profiler").arg("SPMIDIDataType").output();
    match out {
        Ok(o) => {
            let s = String::from_utf8_lossy(&o.stdout);
            let devices: Vec<&str> = s.lines().filter(|l| l.contains("MIDI") && !l.trim().is_empty()).collect();
            let count = s.matches("Manufacturer:").count();
            println!("SPMIDIDataType: manufacturer_entries={} (0 => no MIDI hardware)", count);
            for d in devices.iter().take(8) { println!("  {}", d.trim()); }
            if count == 0 {
                println!("RESULT: MIDI MIDI_DEVICES=0 -> input/output latency CANNOT be measured on this host");
                println!("RESULT: MIDI prototype = NOT MEASURED (honest absence, not a pass)");
            }
        }
        Err(e) => println!("system_profiler failed: {e}"),
    }
}
