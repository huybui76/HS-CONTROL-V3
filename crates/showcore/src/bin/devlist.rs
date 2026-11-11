use cpal::traits::{DeviceTrait, HostTrait};
fn main() {
    let host = cpal::default_host();
    println!("default output: {:?}",
        host.default_output_device().and_then(|d| d.name().ok()));
    println!("default input : {:?}",
        host.default_input_device().and_then(|d| d.name().ok()));
}
