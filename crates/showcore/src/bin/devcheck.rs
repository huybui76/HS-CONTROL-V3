fn main(){
    println!("via ltc_capture::devices():");
    let d = showcore::ltc_capture::devices();
    println!("  {} devices, first={:?}", d.len(), d.first());
    println!("via ltc_input::list_input_devices():");
    match showcore::ltc_input::list_input_devices() {
        Ok(v) => println!("  {} devices, first={:?}", v.len(), v.first().map(|x| &x.name)),
        Err(e) => println!("  error: {e}"),
    }
}
