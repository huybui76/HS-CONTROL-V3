//! Play LTC out an audio device so another process (the app) can chase it.
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use showcore::ltc::encode_sequence;
use showcore::time::Rate;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
fn main(){
    let secs: u32 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(6);
    let host = cpal::default_host();
    let dev = host.output_devices().unwrap()
        .find(|d| d.name().unwrap_or_default().to_lowercase().contains("loopback")).unwrap();
    let cfg = dev.default_output_config().unwrap();
    let rate = Rate::FPS_30;
    let n = 30 * secs;
    let frames: Vec<(u32,u32,u32,u32,bool)> = (0..n).map(|i| (0,0,(i/30)%60,i%30,false)).collect();
    let sig = encode_sequence(&frames, cfg.sample_rate().0, rate);
    let pos = Arc::new(AtomicUsize::new(0));
    let ch = cfg.channels() as usize;
    let s2 = sig.clone(); let p2 = pos.clone();
    let stream = dev.build_output_stream(&cfg.config(), move |d:&mut [f32],_|{
        for f in d.chunks_mut(ch){
            let i = p2.fetch_add(1, Ordering::Relaxed);
            let v = if i < s2.len() { s2[i] } else { 0.0 };
            for x in f.iter_mut(){ *x = v; }
        }
    }, |e| eprintln!("{e}"), None).unwrap();
    stream.play().unwrap();
    println!("playing {n} LTC frames into Loopback");
    while pos.load(Ordering::Relaxed) < sig.len() { std::thread::sleep(std::time::Duration::from_millis(20)); }
    std::thread::sleep(std::time::Duration::from_millis(200));
}
