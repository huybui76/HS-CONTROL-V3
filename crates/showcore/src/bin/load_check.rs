//! Does the manifest we wrote actually load? Verifies the fixture before blaming the UI.
fn main() {
    let p = std::env::args().nth(1).expect("path");
    match showcore::load_package(std::path::Path::new(&p)) {
        Ok(l) => {
            let pr = &l.project;
            println!("OK: {} | rate {}/{} | df {} | cues {} | outputs {}",
                     pr.name, pr.rate.num, pr.rate.den, pr.drop_frame,
                     pr.cues.len(), pr.osc_outputs.len());
            for c in pr.cues.values() {
                println!("  cue {} mode={:?} addr={} default_args={:?}",
                         c.id, c.default_mode, c.osc_address, c.default_args);
            }
            for i in pr.instances.values() {
                println!("  instance {} of cue {} @{}f dur={} track={}",
                         i.id, i.cue_id, i.start_frame, i.duration_frames, i.track);
            }
            println!("  ltc: device={:?} chase={}", pr.ltc.device, pr.ltc.chase);
            for o in &pr.osc_outputs {
                println!("  out {}:{} enabled={}", o.host, o.port, o.enabled);
            }
        }
        Err(e) => { println!("LOAD FAILED: {e}"); std::process::exit(1); }
    }
}
