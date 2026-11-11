fn main() {
    use cpal::traits::{DeviceTrait, HostTrait};
    let host = cpal::default_host();
    println!("=== output devices ===");
    if let Ok(devs) = host.output_devices() {
        for d in devs {
            let name = d.name().unwrap_or_default();
            let cfg = d.default_output_config().ok()
                .map(|c| format!("{:?} {}ch {}Hz", c.sample_format(), c.channels(), c.sample_rate().0))
                .unwrap_or_else(|| "?".into());
            println!("  {name:<32} {cfg}");
        }
    }
    println!("=== input devices ===");
    if let Ok(devs) = host.input_devices() {
        for d in devs {
            let name = d.name().unwrap_or_default();
            let cfg = d.default_input_config().ok()
                .map(|c| format!("{:?} {}ch {}Hz", c.sample_format(), c.channels(), c.sample_rate().0))
                .unwrap_or_else(|| "?".into());
            println!("  {name:<32} {cfg}");
        }
    }
}
