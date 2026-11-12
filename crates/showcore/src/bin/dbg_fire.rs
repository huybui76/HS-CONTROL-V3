use showcore::engine::PlaybackEngine;
use showcore::model::project::Project;
use showcore::router::OutputMode;
struct N; impl showcore::engine::Sink for N { fn send(&mut self,_:&showcore::engine::Emission){} }
fn main(){
    let l = showcore::load_package(std::path::Path::new("/tmp/perf/big.showproj")).unwrap();
    let p: Project = l.project;
    println!("cues={} first triggers: {:?}", p.cues.len(),
        p.instances.values().take(3).map(|i| i.start_frame).collect::<Vec<_>>());
    let mut e = PlaybackEngine::new(p, 0);
    e.set_mode(OutputMode::Live);
    e.enable_osc_destination("127.0.0.1", 7601);
    let mut s = N;
    for f in 0..20u64 {
        e.set_frame_for_test(f);
        let n = e.tick(&mut s).len();
        if f < 5 || n > 0 { println!("frame {f}: emitted {n}, forwarded={}", e.snapshot().forwarded); }
    }
}
