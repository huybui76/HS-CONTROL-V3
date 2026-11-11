fn main(){
    use cpal::traits::{DeviceTrait, HostTrait};
    let h = cpal::default_host();
    match h.output_devices() {
        Ok(it) => for d in it {
            let n = d.name().unwrap_or_default();
            match d.default_output_config() { Ok(c)=>println!("{:<40} {} ch @ {} Hz", n, c.channels(), c.sample_rate().0), Err(_)=>println!("{n:<40} (no config)") }
        },
        Err(e)=>println!("err {e}"),
    }
}
