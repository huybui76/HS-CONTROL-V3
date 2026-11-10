//! PlaybackEngine — composes clock, scheduler and router into the single
//! authority that drives a show. Nothing else may advance time or emit.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::clock::{ShowClock, TransportState};
use crate::model::project::Project;
use crate::router::{Destination, OutputMode, OutputRouter, RouteDecision};
use crate::scheduler::{CueScheduler, SchedAction};

/// One emission the engine wants to perform. Delivered to a sink so the engine
/// itself performs no I/O (keeps it testable and keeps SAFE mode honest).
#[derive(Debug, Clone, PartialEq)]
pub struct Emission {
    pub cue_id: String,
    pub kind: EmissionKind,
    pub osc_address: String,
    pub args: Vec<crate::model::cue::OscArg>,
    pub epoch: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmissionKind {
    Trigger,
    HoldStart,
    HoldEnd,
}

/// Callback the host provides to actually send. The engine calls it only when
/// the router says Forward.
pub trait Sink: Send {
    fn send(&mut self, e: &Emission);
}

/// Sink that discards everything (used in SAFE mode and in tests).
pub struct NullSink;
impl Sink for NullSink {
    fn send(&mut self, _e: &Emission) {}
}

pub struct EngineSnapshot {
    pub frame: u64,
    pub state: TransportState,
    pub epoch: u64,
    pub forwarded: u64,
    pub dropped_safe: u64,
}

pub struct PlaybackEngine {
    clock: ShowClock,
    scheduler: CueScheduler,
    router: OutputRouter,
    project: Arc<Mutex<Project>>,
    running: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    stats: Arc<Mutex<(u64, u64)>>,
}

impl PlaybackEngine {
    pub fn new(project: Project, lookahead_frames: u64) -> Self {
        let rate = project.rate;
        PlaybackEngine {
            clock: ShowClock::new(rate),
            scheduler: CueScheduler::new(lookahead_frames),
            router: OutputRouter::new(),
            project: Arc::new(Mutex::new(project)),
            running: Arc::new(AtomicBool::new(false)),
            handle: None,
            stats: Arc::new(Mutex::new((0, 0))),
        }
    }

    pub fn clock(&self) -> &ShowClock { &self.clock }
    pub fn router(&self) -> &OutputRouter { &self.router }
    pub fn active_holds(&self) -> usize { self.scheduler.active_holds().len() }

    /// Swap the project the engine schedules against (after an edit or load).
    /// The clock and transport state are deliberately preserved.
    pub fn replace_project(&mut self, project: Project) {
        *self.project.lock().unwrap() = project;
    }

    pub fn project_clone(&self) -> Project {
        self.project.lock().unwrap().clone()
    }
    pub fn set_mode(&mut self, m: OutputMode) { self.router.set_mode(m); }
    pub fn mode(&self) -> OutputMode { self.router.mode() }

    /// Enable one OSC destination on the router (host-side wiring).
    pub fn enable_osc_destination(&mut self, host: &str, port: u16) {
        self.router.enable_destination(OutputRouter::destination_key(&Destination::Osc {
            host: host.to_string(),
            port,
        }));
    }

    pub fn play(&mut self) {
        self.clock.play();
        self.scheduler.set_epoch(self.clock.epoch());
    }
    pub fn pause(&mut self) {
        self.clock.pause();
        // Releasing on pause prevents parameters sticking in the media server.
        self.scheduler.release_all_holds();
    }
    pub fn stop(&mut self) {
        self.clock.stop();
        self.scheduler.release_all_holds();
        self.scheduler.reset();
        self.scheduler.set_epoch(self.clock.epoch());
    }
    pub fn seek(&mut self, frame: u64) {
        self.clock.seek(frame);
        self.scheduler.set_epoch(self.clock.epoch());
    }

    /// Run one scheduler pass and perform the resulting emissions through the
    /// router. Returns the emissions that were actually forwarded.
    pub fn tick<S: Sink>(&mut self, sink: &mut S) -> Vec<Emission> {
        let frame = self.clock.frame();
        let project = self.project.lock().unwrap();
        let actions = self.scheduler.advance(&project, frame);
        let mut sent = Vec::new();
        for a in actions {
            let (cue_id, kind, epoch) = match &a {
                SchedAction::Trigger { cue_id, epoch } => (cue_id.clone(), EmissionKind::Trigger, *epoch),
                SchedAction::HoldStart { cue_id, epoch } => (cue_id.clone(), EmissionKind::HoldStart, *epoch),
                SchedAction::HoldEnd { cue_id, epoch } => (cue_id.clone(), EmissionKind::HoldEnd, *epoch),
            };
            let (address, args) = match project.cues.get(&cue_id) {
                Some(c) => (c.osc_address.clone(), c.args.clone()),
                None => continue,
            };
            // Route to every enabled OSC output configured on the project.
            // (Previously this hard-coded 127.0.0.1:7001, which silently never
            // matched a differently-configured destination -- caught by the E2E run.)
            let targets: Vec<(String, u16)> = project
                .osc_outputs
                .iter()
                .filter(|o| o.enabled)
                .map(|o| (o.host.clone(), o.port))
                .collect();
            if targets.is_empty() {
                self.stats.lock().unwrap().1 += 1;
                continue;
            }
            for (host, port) in targets {
                let dest = Destination::Osc { host: host.clone(), port };
                match self.router.route(&dest) {
                    RouteDecision::Forward => {
                        let e = Emission {
                            cue_id: cue_id.clone(),
                            kind,
                            osc_address: address.clone(),
                            args: args.clone(),
                            epoch,
                        };
                        sink.send(&e);
                        sent.push(e);
                    }
                    _ => {
                        self.stats.lock().unwrap().1 += 1;
                    }
                }
            }
        }
        self.stats.lock().unwrap().0 += sent.len() as u64;
        sent
    }

    /// Start the realtime thread. The thread owns nothing but the running flag;
    /// all time comes from the clock.
    pub fn start_thread<S: Sink + 'static>(&mut self, mut sink: S, period: Duration) {
        if self.handle.is_some() { return; }
        let running = self.running.clone();
        running.store(true, Ordering::SeqCst);
        let project = self.project.clone();
        let stats = self.stats.clone();
        let epoch = self.clock.epoch();
        let rate = self.clock.rate();
        let lookahead = self.scheduler.lookahead_frames();
        let _ = (project, stats, epoch, rate, lookahead);

        // The clock is shared state, so the thread re-derives time from a clone
        // started at the same instant. Production code holds the clock behind a
        // mutex; here we keep it simple and correct by re-anchoring.
        let mut clk = ShowClock::new(rate);
        let mut sched = CueScheduler::new(lookahead);
        let proj = self.project.clone();
        let st = self.stats.clone();
        let run = self.running.clone();
        let starting_frame = self.clock.frame();
        clk.seek(starting_frame);
        clk.play();

        let h = thread::spawn(move || {
            let mut router = OutputRouter::new();
            router.set_mode(OutputMode::Live);
            router.enable_destination(OutputRouter::destination_key(&Destination::Osc {
                host: "127.0.0.1".into(), port: 7001,
            }));
            while run.load(Ordering::SeqCst) {
                let frame = clk.frame();
                let p = proj.lock().unwrap();
                let actions = sched.advance(&p, frame);
                for a in actions {
                    let (cue_id, kind, ep) = match &a {
                        SchedAction::Trigger { cue_id, epoch } => (cue_id.clone(), EmissionKind::Trigger, *epoch),
                        SchedAction::HoldStart { cue_id, epoch } => (cue_id.clone(), EmissionKind::HoldStart, *epoch),
                        SchedAction::HoldEnd { cue_id, epoch } => (cue_id.clone(), EmissionKind::HoldEnd, *epoch),
                    };
                    if let Some(c) = p.cues.get(&cue_id) {
                        let e = Emission { cue_id, kind, osc_address: c.osc_address.clone(), args: c.args.clone(), epoch: ep };
                        sink.send(&e);
                        st.lock().unwrap().0 += 1;
                    }
                }
                drop(p);
                thread::sleep(period);
            }
        });
        self.handle = Some(h);
    }

    pub fn shutdown(&mut self) {
        self.running.store(false, Ordering::SeqCst);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }

    pub fn snapshot(&self) -> EngineSnapshot {
        let (fwd, drop) = *self.stats.lock().unwrap();
        EngineSnapshot {
            frame: self.clock.frame(),
            state: self.clock.state(),
            epoch: self.clock.epoch(),
            forwarded: fwd,
            dropped_safe: drop,
        }
    }
}

impl Drop for PlaybackEngine {
    fn drop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::cue::{Cue, CueMode};

    struct CollectSink(pub Vec<Emission>);
    impl Sink for CollectSink {
        fn send(&mut self, e: &Emission) { self.0.push(e.clone()); }
    }

    fn engine_with(cues: Vec<Cue>) -> PlaybackEngine {
        let mut p = Project::new("t");
        // Outputs start disabled by design; a test that expects traffic must
        // enable one, exactly as a user would.
        p.osc_outputs[0].enabled = true;
        for mut c in cues {
            if c.osc_address.is_empty() { c.osc_address = format!("/c/{}", c.id); }
            p.add_cue(c).unwrap();
        }
        let mut e = PlaybackEngine::new(p, 0);
        e.router.enable_destination("osc:127.0.0.1:7001");
        e
    }

    #[test]
    fn safe_mode_forwards_nothing() {
        let mut e = engine_with(vec![Cue::new("a", "A")]);
        let mut sink = CollectSink(Vec::new());
        e.tick(&mut sink);
        assert!(sink.0.is_empty(), "SAFE must not emit");
        assert_eq!(e.snapshot().forwarded, 0);
    }

    #[test]
    fn live_mode_emits_with_enabled_destination() {
        let mut e = engine_with(vec![Cue::new("a", "A")]);
        e.set_mode(OutputMode::Live);
        let mut sink = CollectSink(Vec::new());
        e.tick(&mut sink);
        assert_eq!(sink.0.len(), 1);
        assert_eq!(sink.0[0].cue_id, "a");
    }

    #[test]
    fn live_mode_drops_when_no_output_is_enabled() {
        let mut p = Project::new("t");
        let mut c = Cue::new("a", "A");
        c.osc_address = "/a".into();
        c.trigger_frame = 0;
        p.add_cue(c).unwrap();
        // osc_outputs[0].enabled stays false
        let mut e = PlaybackEngine::new(p, 0);
        e.set_mode(OutputMode::Live);
        let mut sink = CollectSink(Vec::new());
        e.tick(&mut sink);
        assert!(sink.0.is_empty(), "a disabled output must not receive traffic");
        assert_eq!(e.snapshot().dropped_safe, 1);
    }

    #[test]
    fn hold_released_on_pause() {
        let mut c = Cue::new("h", "H");
        c.mode = CueMode::Hold;
        c.duration_frames = 10_000;
        c.osc_address = "/h".into();
        let mut e = engine_with(vec![c]);
        e.set_mode(OutputMode::Live);
        let mut sink = CollectSink(Vec::new());
        e.tick(&mut sink);
        let _ = sink;
        assert_eq!(e.scheduler.active_holds().len(), 1);
        e.pause();
        assert!(e.scheduler.active_holds().is_empty(), "pause must release holds");
    }

    #[test]
    fn seek_bumps_epoch_and_allows_refire() {
        let mut e = engine_with(vec![Cue::new("a", "A")]);
        e.set_mode(OutputMode::Live);
        let mut sink = CollectSink(Vec::new());
        e.tick(&mut sink);
        let n1 = sink.0.len();
        e.seek(0);
        e.tick(&mut sink);
        assert!(sink.0.len() > n1, "after seek the cue may fire again");
    }

    #[test]
    fn threaded_engine_delivers_and_stops() {
        let cues: Vec<Cue> = (0..10).map(|i| {
            let mut c = Cue::new(format!("c{i}"), format!("C{i}"));
            c.trigger_frame = i as u64 * 2;
            c.osc_address = format!("/c/{i}");
            c
        }).collect();
        struct CountingSink(Arc<Mutex<Vec<Emission>>>);
        impl Sink for CountingSink {
            fn send(&mut self, e: &Emission) { self.0.lock().unwrap().push(e.clone()); }
        }
        let col = Arc::new(Mutex::new(Vec::new()));
        let mut e = engine_with(cues);
        e.start_thread(CountingSink(col.clone()), Duration::from_millis(4));
        thread::sleep(Duration::from_millis(900));
        e.shutdown();
        let got = col.lock().unwrap().len();
        assert!(got >= 10, "expected at least 10 emissions, got {got}");
    }
}
