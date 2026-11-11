fn main(){
    match showcore::ltc_input::list_input_devices() {
        Ok(v) => for d in v { println!("{:<40} {} ch @ {} Hz", d.name, d.channels, d.sample_rate); },
        Err(e) => println!("error: {e}"),
    }
}
