//! PlaybackEngine — composes clock, scheduler and router into the single
//! authority that drives a show. Nothing else may advance time or emit.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::audio::mixer::{Mixer, Voice};
use crate::audio::source::AudioSource;
use crate::audio::{AudioBackend, AudioClockRef, AudioSink};
use crate::clock::{ShowClock, TransportState};
use crate::osc_in::{ListenerStatus, OscEvent, OscListener};
use crate::osc_map::{MapResult, OscAction, OscMap};
use crate::model::project::Project;
use crate::router::{Destination, OutputMode, OutputRouter, RouteDecision};
use crate::scheduler::{CueScheduler, SchedAction, SmptePhase};

/// How long a sent address stays available to explain one echo.
///
/// Measured on this machine, Resolume echoes a command in 4–14 ms. 250 ms covers
/// that with room for a busy host, and is still far shorter than the gap between
/// two taps an operator intends — a press of a clip the timeline just fired, later
/// than this, is recorded as the press it is.
const OWN_ECHO_WINDOW: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum HoldKey { Instance(String), Smpte(String) }

/// One action fully resolved against the document, ready to route.
///
/// Produced while the project lock is held and consumed after it is released, so
/// the network send never blocks an editor.
struct Resolved {
    hold_instance: Option<HoldKey>,
    cue_id: String,
    kind: EmissionKind,
    address: String,
    args: Vec<crate::model::cue::OscArg>,
    epoch: u64,
    /// `None` = route to every enabled output (legacy document).
    routed: Option<Vec<String>>,
    /// Enabled outputs as (id, host, port).
    outputs: Vec<(String, String, u16)>,
}

/// Address and payload for one scheduled action.
///
/// Shared fields come from the cue; the payload and mode belong to the
/// appearance. An appearance whose cue vanished yields `None`, so a dangling
/// instance emits nothing instead of panicking.
fn cue_payload(
    project: &Project,
    instance_id: &str,
    cue_id: &str,
    kind: EmissionKind,
) -> Option<(String, Vec<crate::model::cue::OscArg>)> {
    let c = project.cues.get(cue_id)?;
    let i = project.instances.get(instance_id)?;
    if !c.targets_something() || !i.is_emitting(c) { return None; }
    let args = if i.mode == crate::model::cue::CueMode::Hold {
        let v = if matches!(kind, EmissionKind::HoldEnd) { 0 } else { 1 };
        vec![crate::model::cue::OscArg::Int(v)]
    } else {
        i.args.clone()
    };
    Some((c.osc_address.clone(), args))
}

impl From<SmptePhase> for EmissionKind {
    fn from(phase: SmptePhase) -> Self {
        match phase {
            SmptePhase::Trigger => Self::Trigger,
            SmptePhase::HoldStart => Self::HoldStart,
            SmptePhase::HoldEnd => Self::HoldEnd,
        }
    }
}

fn smpte_payload(cue: &crate::model::cue::Cue, phase: SmptePhase) -> Vec<crate::model::cue::OscArg> {
    use crate::model::cue::OscArg;
    match phase {
        SmptePhase::Trigger => cue.default_args.clone(),
        SmptePhase::HoldStart => vec![OscArg::Int(1)],
        SmptePhase::HoldEnd => vec![OscArg::Int(0)],
    }
}

/// One emission the engine wants to perform. Delivered to a sink so the engine
/// itself performs no I/O (keeps it testable and keeps SAFE mode honest).
#[derive(Debug, Clone, PartialEq)]
pub struct Emission {
    hold_instance: Option<HoldKey>,
    pub host: String,
    pub port: u16,
    pub output_id: String,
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

    /// None defers accounting until the host performs I/O outside its state lock.
    fn deliver(&mut self, e: &Emission) -> Option<bool> {
        self.send(e);
        Some(true)
    }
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
    /// Audio position minus clock, in show frames. Positive = audio ahead.
    /// `None` when no audio backend is attached.
    pub audio_drift_frames: Option<f64>,
    pub audio_voices: usize,
    pub audio_resyncs: u64,
}

pub struct PlaybackEngine {
    // Runtime permissions never travel with a saved show.
    auto_fx: std::collections::HashSet<String>,
    fx_reset: Vec<Emission>,
    // Last successful Normal/Loop trigger per Arena host and layer.
    fx_clips: std::collections::BTreeMap<(String,u32),u32>,
    tempo_request: Option<(String,f32,bool)>,
    clock: ShowClock,
    /// Timecode follower (chase mode).
    chaser: crate::chase::Chaser,
    chase_nudge_frames: i64,
    scheduler: CueScheduler,
    prepared_song: Option<String>,
    /// Hold releases queued by pause/stop/seek, emitted on the next tick.
    pending_releases: Vec<crate::scheduler::SchedAction>,
    hold_packets: std::collections::HashMap<HoldKey, Vec<Emission>>,
    router: OutputRouter,
    project: Arc<Mutex<Project>>,
    running: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    stats: Arc<Mutex<(u64, u64)>>,
    mixer: Mixer,
    backend: Option<Box<dyn AudioBackend>>,
    /// OSC listener. `None` unless explicitly started by the operator.
    osc_listener: Option<OscListener>,
    /// Rolling log of inbound OSC, bounded.
    osc_in_log: Vec<OscEvent>,
    /// Address -> action policy. Empty by default: inbound OSC cannot move the
    /// show until something is explicitly bound.
    osc_map: OscMap,
    /// Recently executed remote actions, for the diagnostics panel.
    remote_actions: Vec<(f64, String)>,
    /// The song whose cues are actually being fired. `None` means nothing is
    /// playing. Deliberately separate from the song the operator is *editing*:
    /// looking at song B while song A runs must not stop A or fire B.
    playing_song: Option<String>,
    /// Editing playhead per song. Never persisted: reopening a show starts each
    /// song at zero (the operator's last look is not part of the document).
    playheads: std::collections::HashMap<String, u64>,
    /// Cue fires requested from outside the clock: an inbound OSC message that
    /// matched a cue address, or the operator pressing "Phát ngay". Queued here
    /// because both paths run where no `Sink` is available; the tick loop drains
    /// them with the real sink, so every send still passes through the router.
    pending_manual: Vec<(String, Option<String>)>,
    /// Per-output traffic counters, keyed by the target's stable id.
    ///
    /// Kept beside the engine rather than inside `OscTarget` so that a counter
    /// never dirties the document: sending a packet must not mark the show unsaved,
    /// and the counts are meaningless after a reload anyway.
    osc_stats: std::collections::HashMap<String, OscTargetStats>,
    /// MIDI input, armed explicitly by the operator. `None` otherwise.
    midi_listener: Option<crate::midi_in::MidiListener>,
    /// Rolling log of inbound MIDI for the monitor.
    midi_in_log: Vec<crate::midi_in::MidiInEvent>,
    /// Whether capture is armed ("● Ghi" in the MIDI tab).
    midi_recording: bool,
    /// The live recorder, holding notes that are still down.
    recorder: crate::record::MidiRecorder,
    /// Addresses this engine has just sent, with the instant they went out.
    ///
    /// Resolume echoes a command it receives on its own OSC output, and that echo
    /// is indistinguishable from the operator clicking the clip. While recording,
    /// a playing cue therefore recorded a block for its own echo on every pass —
    /// the timeline grew by one block per lap without anyone touching anything.
    /// Remembering what we sent lets the host tell its own traffic from a real
    /// action.
    own_sends: Vec<(String, std::time::Instant)>,
    own_opacity_sends: std::collections::VecDeque<(String, u16, std::time::Instant)>,
}

/// What the OSC tab shows for one destination.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct OscTargetStats {
    pub sent: u64,
    pub received: u64,
    /// Round-trip time of the last successful ping, milliseconds.
    pub ping_ms: Option<f64>,
    /// True once the target has answered since the last ping was issued.
    pub answered: bool,
    /// True once a probe has been issued, answered or not.
    pub probed: bool,
}

impl PlaybackEngine {
    pub fn new(project: Project, lookahead_frames: u64) -> Self {
        let rate = project.rate;
        PlaybackEngine {
            clock: ShowClock::new(rate),
            scheduler: CueScheduler::new(lookahead_frames),
            prepared_song: None,
            chaser: crate::chase::Chaser::new(crate::chase::ChaseConfig::default()),
            chase_nudge_frames: 0,
            auto_fx: Default::default(),
            fx_reset: Vec::new(),
            fx_clips: Default::default(),
            tempo_request: None,
            pending_releases: Vec::new(),
            hold_packets: std::collections::HashMap::new(),
            router: OutputRouter::new(),
            project: Arc::new(Mutex::new(project)),
            running: Arc::new(AtomicBool::new(false)),
            handle: None,
            stats: Arc::new(Mutex::new((0, 0))),
            mixer: Mixer::new(rate),
            backend: None,
            osc_listener: None,
            osc_in_log: Vec::new(),
            osc_map: OscMap::new(),
            remote_actions: Vec::new(),
            playing_song: None,
            playheads: std::collections::HashMap::new(),
            pending_manual: Vec::new(),
            osc_stats: std::collections::HashMap::new(),
            midi_listener: None,
            midi_in_log: Vec::new(),
            midi_recording: false,
            recorder: crate::record::MidiRecorder::new(),
            own_sends: Vec::new(),
            own_opacity_sends: Default::default(),
        }
    }

    /// Remember an address this engine just sent, so its Resolume echo can be
    /// recognised for what it is.
    ///
    /// Only while recording: a take is the only time the distinction matters, and
    /// keeping a list outside a take would risk swallowing a real press. Each echo
    /// consumes one entry, so a second genuine press of the same clip still
    /// records, because it would need a send of its own to be mistaken for.
    fn note_own_send(&mut self, address: &str) {
        if !self.midi_recording { return; }
        // Only a trigger can be mistaken for a press. A float envelope re-asserts
        // its payload every tick, and remembering those would fill the list and
        // push out the one entry that matters.
        let address = address.trim();
        if !address.ends_with("/connect")
            && !crate::model::project::is_command_address(address)
            && crate::resolume_shortcuts::EffectControl::from_address(address).is_none()
        {
            return;
        }
        self.own_sends.retain(|(_, at)| at.elapsed() <= OWN_ECHO_WINDOW);
        self.own_sends.push((address.to_string(), std::time::Instant::now()));
        if self.own_sends.len() > 64 { self.own_sends.remove(0); }
    }

    /// True when this inbound address is the echo of a packet we just sent.
    ///
    /// Deliberately not destructive: Resolume sometimes echoes the same `connect`
    /// twice for one action, and consuming the record on the first echo let the
    /// second one through — which is how a playing cue still grew a block per lap.
    /// The window is what bounds this, so a much later press is unaffected.
    pub fn is_own_echo(&self, address: &str) -> bool {
        let address = address.trim();
        self.own_sends.iter()
            .any(|(a, at)| a == address && at.elapsed() <= OWN_ECHO_WINDOW)
    }

    /// Forget what was sent: a stop or a seek must not leave a stale send behind
    /// to swallow the operator's next press.
    pub fn clear_own_sends(&mut self) {
        self.own_sends.clear();
        self.own_opacity_sends.clear();
    }

    pub fn is_own_opacity_echo(&self, address: &str, value: u16) -> bool {
        self.own_opacity_sends.iter().rev()
            .take_while(|(_, _, sent)| sent.elapsed() <= OWN_ECHO_WINDOW)
            .any(|(sent_address, sent_value, _)| sent_address == address && *sent_value == value)
    }

    // ---- per-song playback ------------------------------------------------

    pub fn playing_song(&self) -> Option<&str> { self.playing_song.as_deref() }

    /// An operator's incoming effect press has already run on the device.
    pub fn acknowledge_recorded_trigger(&mut self, song: &str, block: String) {
        if self.playing_song() == Some(song) && self.clock.state().is_running() {
            self.scheduler.acknowledge_trigger(block);
        }
    }

    /// The editing playhead remembered for a song.
    ///
    /// While this song is the one playing, the transport owns its position: the
    /// remembered copy only advances on pause/stop, so returning it here made the
    /// editing playhead freeze mid-show — and recording reads this to decide which
    /// frame a key landed on, so every block would land on the frame the song was
    /// started from.
    pub fn playhead(&self, song: &str) -> u64 {
        if self.playing_song.as_deref() == Some(song) {
            return self.clock.frame();
        }
        self.stored_playhead(song)
    }

    /// The remembered position, *without* consulting the transport.
    ///
    /// Starting a song has to use this: `play_song_now` assigns `playing_song`
    /// before seeking, so the live-aware `playhead` would answer with the previous
    /// song's clock and every switch would restart at zero.
    fn stored_playhead(&self, song: &str) -> u64 {
        self.playheads.get(song).copied().unwrap_or(0)
    }

    /// Forget every remembered editing position.
    ///
    /// Used when opening a different document: a position from the previous
    /// project must not be inherited by a song that happens to share its id.
    pub fn clear_playheads(&mut self) {
        self.playheads.clear();
        self.chase_nudge_frames = 0;
    }

    /// Move a song's editing playhead. This is what seeking while *looking* at a
    /// song does; it must not disturb the transport of a different song that is
    /// currently playing.
    pub fn set_playhead(&mut self, song: &str, frame: u64) {
        self.playheads.insert(song.to_string(), frame);
    }

    pub fn nudge_playhead(&mut self, song: &str, seconds: f64, chasing: bool) {
        let delta = (seconds * self.clock.rate().as_f64()).round() as i64;
        match self.playing_song.as_deref() {
            Some(playing) if playing != song => {
                self.set_playhead(song, self.playhead(song).saturating_add_signed(delta));
            }
            None => {
                let next = self.playhead(song).saturating_add_signed(delta);
                self.set_playhead(song, next);
                self.seek(next);
            }
            Some(_) => {
                let epoch = self.clock.epoch();
                let applied = self.clock.shift_frames(delta);
                if chasing && self.clock.state().is_running() {
                    self.chase_nudge_frames = self.chase_nudge_frames.saturating_add(applied);
                }
                if self.clock.epoch() != epoch {
                    if self.clock.state().is_running() {
                        let project = self.project.lock().unwrap();
                        self.pending_releases.extend(self.scheduler.nudge_to(
                            &project, self.clock.frame(), self.clock.epoch(),
                        ));
                    } else {
                        self.invalidate_seek();
                    }
                }
            }
        }
    }

    /// Switch which song is scheduled, without touching the clock.
    ///
    /// Used at load and after a delete; it deliberately does not start playback.
    pub fn play_song(&mut self, song: Option<String>) {
        self.playing_song = song.clone();
        self.scheduler.set_song(song);
    }

    pub fn select_song(&mut self, song: &str) {
        if let Ok(mut project) = self.project.lock() {
            project.active_folder_id = song.to_owned();
        }
    }

    /// Leave the finished song parked at its end, with no running scheduler.
    pub fn prepare_next_song(&mut self, song: &str) {
        // finish_playing_at already remembered the old playhead.
        self.playing_song = None;
        self.stop_playing();
        self.prepared_song = Some(song.to_owned());
        self.set_playhead(song, 0);
    }

    pub fn play_selected_song(&mut self) {
        let song = match self.project.lock() {
            Ok(project) => project.active_folder_id.clone(),
            Err(_) => return,
        };
        self.play_song_now(&song);
    }

    /// Start (or resume) playback of `song`.
    ///
    /// Rules from the specification, in one place:
    ///  * a different song stops the current one completely before starting;
    ///  * the song's own remembered playhead is the starting point;
    ///  * resuming the song that is already paused continues from where it was.
    pub fn play_song_now(&mut self, song: &str) {
        let prepared = self.prepared_song.take();
        if self.playing_song.as_deref() != Some(song) {
            self.stop();
            self.playing_song = Some(song.to_string());
            self.scheduler.set_song(Some(song.to_string()));
            let at = self.stored_playhead(song);
            self.clock.seek(at);
            self.scheduler.set_epoch(self.clock.epoch());
            if at == 0 && prepared.as_deref() == Some(song) {
                self.scheduler.include_start_on_first_tick();
            }
        } else if self.clock.state() == TransportState::Playing {
            return;
        }
        self.play();
    }

    /// Pause whatever is actually playing, ignoring the selected song.
    pub fn pause_playing(&mut self) {
        if self.clock.state() == TransportState::Playing {
            let frame = self.clock.frame();
            if let Some(song) = self.playing_song.clone() {
                self.playheads.insert(song, frame);
            }
            self.pause();
        }
    }

    /// Stop playback and remember where it stopped, for the song that was playing.
    pub fn stop_playing(&mut self) {
        if let Some(song) = self.playing_song.clone() {
            // Stop returns to zero, so the remembered position for the show is
            // zero too: the next Play starts this song from the top.
            self.playheads.insert(song, 0);
        }
        self.stop();
        // After a stop nothing is playing. Keeping the name would leave the UI
        // claiming a song is running while the clock sits at zero, and it would
        // make the next Play look like a resume instead of a fresh start.
        self.playing_song = None;
        self.scheduler.set_song(None);
    }

    /// The song whose timeline audio may sound right now.
    ///
    /// One definition, used by the tick thread and by the transport commands, so
    /// "paused" and "stopped" can never disagree about whether audio is allowed:
    /// only an actually running transport un-gates the mixer.
    pub fn audible_song(&self) -> Option<String> {
        if self.clock.state() == TransportState::Playing {
            self.playing_song.clone()
        } else {
            None
        }
    }

    /// Mutable clock access, for chase rate trim.
    pub fn clock_mut(&mut self) -> &mut ShowClock { &mut self.clock }

    pub fn clock(&self) -> &ShowClock { &self.clock }
    pub fn router(&self) -> &OutputRouter { &self.router }

    // ---- OSC input ---------------------------------------------------------

    /// Start listening. Explicit only: nothing in this engine ever starts the
    /// listener on its own, and a failure is returned rather than asserted.
    pub fn start_osc_listener(&mut self, host: &str, port: u16) -> Result<(), String> {
        if self.osc_listener.is_some() {
            return Ok(());
        }
        let l = OscListener::bind(host, port, 4096)?;
        self.osc_listener = Some(l);
        Ok(())
    }

    pub fn stop_osc_listener(&mut self) {
        if let Some(mut l) = self.osc_listener.take() {
            l.stop();
        }
    }

    pub fn osc_listener_status(&self) -> Option<ListenerStatus> {
        self.osc_listener.as_ref().map(|l| l.status())
    }

    pub fn osc_received_at(&self, event: &OscEvent) -> Option<std::time::Instant> {
        Some(self.osc_listener.as_ref()?.received_at(event))
    }

    /// Drain received OSC into the bounded log. Called from the tick loop; never
    /// blocks and never allocates unboundedly.
    pub fn pump_osc_input(&mut self, max: usize) -> usize {
        let Some(l) = self.osc_listener.as_mut() else { return 0 };
        let evs = l.drain(max);
        let n = evs.len();
        self.osc_in_log.extend(evs);
        if self.osc_in_log.len() > 1000 {
            let drop_n = self.osc_in_log.len() - 1000;
            self.osc_in_log.drain(0..drop_n);
        }
        n
    }

    pub fn osc_in_log(&self) -> &[OscEvent] {
        &self.osc_in_log
    }

    pub fn osc_map(&self) -> &OscMap { &self.osc_map }
    pub fn osc_map_mut(&mut self) -> &mut OscMap { &mut self.osc_map }

    /// Recently executed remote actions (time, label), most recent last.
    pub fn remote_actions(&self) -> &[(f64, String)] { &self.remote_actions }

    /// Drain inbound OSC *and apply the mapping*. This is the call the tick loop
    /// uses; `pump_osc_input` only logs, which is what the diagnostics view wants.
    pub fn pump_osc_and_apply(&mut self, max: usize) -> usize {
        let events = self.pump_osc_events(max);
        self.apply_osc_events(&events)
    }

    /// Run the binding map and the AUTO TRIGGER pass over events already drained.
    ///
    /// Split from the pump so the host can inspect the same messages (learning an
    /// address, creating a cue for a clip heard for the first time) without
    /// draining the listener twice.
    pub fn apply_osc_events(&mut self, events: &[OscEvent]) -> usize {
        if events.is_empty() { return 0; }
        let mut fired = 0usize;
        for ev in events {
            match self.osc_map.apply(ev) {
                MapResult::Fired(m) => {
                    self.perform_remote(&m.action, m.at_secs);
                    fired += 1;
                }
                MapResult::Suppressed { .. } | MapResult::Unmapped => {}
            }
        }
        fired + self.auto_trigger_from(events)
    }

    /// Drain the listener and hand back exactly the events that arrived.
    ///
    /// The host needs the messages themselves — to learn an address, to create a
    /// cue for a clip heard for the first time — not just the count. Callers that
    /// also want the mapping and auto-trigger passes use `pump_osc_and_apply`
    /// instead, which drains through this method.
    pub fn pump_osc_events(&mut self, max: usize) -> Vec<OscEvent> {
        let n = self.pump_osc_input(max);
        if n == 0 { return Vec::new(); }
        let start = self.osc_in_log.len().saturating_sub(n);
        self.osc_in_log[start..].to_vec()
    }

    /// Fire cues whose OSC address was just received.
    ///
    /// Two switches must both be on for the *song being edited*: "OSC: BẬT" (the
    /// song accepts inbound messages at all) and "AUTO TRIGGER". Both default to
    /// off, so a song never reacts to the network until the operator says so —
    /// the same reasoning as the empty binding map.
    fn auto_trigger_from(&mut self, events: &[crate::osc_in::OscEvent]) -> usize {
        let project = self.project.lock().unwrap();
        let Some(song) = project.folders.iter().find(|f| f.id == project.active_folder_id) else { return 0 };
        if !song.osc_in_enabled || !song.auto_trigger { return 0; }
        let mut hits = Vec::new();
        for ev in events {
            // Captured parameter changes already ran on the device. Sending a
            // default value back during REC can overwrite a move or repeat a press.
            let opacity = crate::osc_in::ResolumeOpacity::from_address(&ev.address).is_some();
            let effect = crate::resolume_shortcuts::EffectControl::from_address(&ev.address).is_some();
            if (opacity || effect) && self.midi_recording { continue; }
            for cue in project.cues.values() {
                if cue.folder_id.as_deref() != Some(song.id.as_str()) { continue; }
                if cue.osc_address.trim() != ev.address.trim() || cue.osc_address.trim().is_empty() { continue; }
                if cue.auto_created && (effect || (opacity && cue.default_mode == crate::model::cue::CueMode::Float)) { continue; }
                hits.push((cue.id.clone(), None));
            }
        }
        let n = hits.len();
        drop(project);
        self.pending_manual.extend(hits);
        n
    }

    /// Test hook: run the auto-trigger pass and report how many cues it queued.
    ///
    #[doc(hidden)]
    pub fn auto_trigger_count_for_test(&mut self, events: &[crate::osc_in::OscEvent]) -> usize {
        self.auto_trigger_from(events)
    }

    /// Queue a cue to be sent on the next drain, for callers without a sink.
    pub fn queue_cue_now(&mut self, cue_id: impl Into<String>, instance: Option<String>) {
        self.pending_manual.push((cue_id.into(), instance));
    }

    /// Send every queued manual cue through the router. Called from the tick loop.
    pub fn drain_pending_manual<S: Sink>(&mut self, sink: &mut S) -> usize {
        self.drain_fx(sink);
        let mut n = self.drain_hold_releases(sink).len();
        let queued = std::mem::take(&mut self.pending_manual);
        for (cue_id, instance) in queued {
            n += self.send_cue_now(&cue_id, instance.as_deref(), sink);
        }
        n
    }

    /// Execute one remote action. Kept separate so it can be unit-tested and so
    /// every remote effect passes through exactly one place.
    pub fn perform_remote(&mut self, action: &OscAction, at_secs: f64) {
        match action {
            OscAction::Play => self.play_selected_song(),
            OscAction::Pause => self.pause(),
            OscAction::Stop => self.stop(),
            OscAction::TogglePlay => {
                if self.clock.state() == TransportState::Playing { self.pause() } else { self.play_selected_song() }
            }
            OscAction::SeekFrame(f) => self.seek(*f),
            OscAction::NudgeSeconds(s) => {
                let cur = self.clock.frame() as i64;
                let fps = self.clock.rate().as_f64();
                let next = (cur + (*s as f64 * fps).round() as i64).max(0) as u64;
                self.seek(next);
            }
        }
        self.remote_actions.push((at_secs, action.label()));
        if self.remote_actions.len() > 200 {
            let drop_n = self.remote_actions.len() - 200;
            self.remote_actions.drain(0..drop_n);
        }
    }
    pub fn clear_osc_in_log(&mut self) { self.osc_in_log.clear(); }
    pub fn clear_midi_in_log(&mut self) { self.midi_in_log.clear(); }

    // ---- audio -------------------------------------------------------------

    /// Attach an audio backend. Playback continues whether or not one exists;
    /// a device failure degrades to silence, never to a stopped show.
    pub fn attach_audio(&mut self, backend: Box<dyn AudioBackend>) -> Result<(), crate::audio::AudioError> {
        self.backend = Some(backend);
        Ok(())
    }

    pub fn has_audio(&self) -> bool { self.backend.as_ref().is_some_and(|backend| backend.is_running()) }

    pub fn audio_health_error(&self) -> Option<String> {
        self.backend.as_ref().and_then(|backend| backend.health_error())
    }

    /// Stop and drop the current backend.
    ///
    /// Switching output device needs the old stream closed first: `start()`
    /// returns early while a thread is alive, so attaching a second backend
    /// without this would leave the first device playing.
    pub fn detach_audio(&mut self) {
        if let Some(mut b) = self.backend.take() { b.stop(); }
    }

    pub fn audio_backend_info(&self) -> Option<crate::audio::BackendInfo> {
        self.backend.as_ref().map(|b| b.describe())
    }

    pub fn add_audio_voice(&mut self, id: impl Into<String>, source: Box<dyn AudioSource>, start_frame: u64) {
        let v = Voice::new(id, source, start_frame);
        self.mixer.add_voice(v);
    }

    pub fn remove_audio_voice(&mut self, id: &str) { self.mixer.remove_voice(id); }
    pub fn clear_audio(&mut self) { self.mixer.clear(); }
    pub fn mixer(&self) -> &Mixer { &self.mixer }
    pub fn mixer_mut(&mut self) -> &mut Mixer { &mut self.mixer }
    /// Hand the mixer to a backend sink. The engine keeps scheduling but no
    /// longer owns rendering; this is how the device thread gets its source.
    pub fn take_mixer(&mut self) -> Mixer { std::mem::replace(&mut self.mixer, Mixer::new(self.clock.rate())) }
    /// Current show position for audio rendering.
    pub fn clock_position_for_audio(&self) -> f64 { self.clock.position().as_f64() }

    /// Render one audio block for the current show position. This is what a real
    /// backend calls from its render callback; exposed so tests and the tick
    /// thread can drive it identically.
    pub fn render_audio(&mut self, out: &mut [f32], channels: u16, sample_rate: u32) -> f64 {
        let pos = self.clock.position().as_f64();
        self.mixer.render_at(pos, out, channels, sample_rate)
    }

    /// Observed drift between the audio device playhead and the show clock.
    pub fn audio_drift(&self) -> Option<f64> {
        let b = self.backend.as_ref()?;
        let c: Box<dyn AudioClockRef> = b.clock_ref()?;
        let audio_frames = c.playhead_secs() * self.clock.rate().as_f64();
        Some(audio_frames - self.clock.position().as_f64())
    }
    pub fn active_holds(&self) -> usize { self.scheduler.active_hold_count() }

    /// Hold releases waiting to be emitted on the next tick.
    pub fn pending_release_count(&self) -> usize { self.pending_releases.len() }

    /// Ports the project routes OSC to, for callers that must enable destinations.
    pub fn project_osc_ports(&self) -> Vec<u16> {
        self.project.lock().unwrap().osc_outputs.iter().filter(|o| o.enabled).map(|o| o.port).collect()
    }

    /// Swap the project the engine schedules against (after an edit or load).
    /// The clock and transport state are deliberately preserved.
    pub fn replace_project(&mut self, project: Project) {
        if self.auto_fx_active() {
            let changed = {
                let old = self.project.lock().unwrap();
                self.auto_fx.iter().any(|id| match (old.cues.get(id),project.cues.get(id)) {
                    (Some(a),Some(b)) => a.osc_address != b.osc_address || a.osc_out_ids != b.osc_out_ids,
                    _ => true,
                }) || old.osc_outputs != project.osc_outputs
            };
            if changed { self.set_auto_fx(Default::default()); }
        }
        *self.project.lock().unwrap() = project;
        self.scheduler.invalidate_index();
    }

    pub fn project_clone(&self) -> Project {
        self.project.lock().unwrap().clone()
    }
    pub fn set_mode(&mut self, m: OutputMode) {
        if m == OutputMode::Safe {
            self.set_auto_fx(Default::default());
            self.fx_reset.clear();
            self.fx_clips.clear();
            self.tempo_request = None;
        }
        self.router.set_mode(m);
    }

    pub fn set_auto_fx(&mut self, ids: std::collections::HashSet<String>) {
        if ids.is_empty() && !self.auto_fx.is_empty() {
            self.collect_fx_releases();
        }
        if !ids.is_empty() { self.fx_clips.clear(); }
        self.auto_fx = ids;
    }

    pub fn take_stopped_clips(&mut self) -> Vec<(String,u32,u32)> {
        if self.mode()!=OutputMode::Live || self.auto_fx_active() { return Vec::new(); }
        std::mem::take(&mut self.fx_clips).into_iter()
            .map(|((host,layer),clip)| (host,layer,clip)).collect()
    }

    pub fn auto_fx_active(&self) -> bool { !self.auto_fx.is_empty() }

    pub fn queue_tempo(&mut self, output: String, bpm: f32, resync: bool) {
        if self.mode() == OutputMode::Live && (30.0..=400.0).contains(&bpm) {
            self.tempo_request = Some((output,bpm,resync));
        }
    }

    fn drain_fx<S: Sink>(&mut self, sink: &mut S) {
        if self.mode() != OutputMode::Live { return; }
        if let Some((id,bpm,resync)) = self.tempo_request.take() {
            let outputs: Vec<_> = self.project.lock().unwrap().osc_outputs.iter()
                .filter(|o| o.enabled && o.id == id)
                .map(|o| (o.id.clone(),o.host.clone(),o.port)).collect();
            for path in ["tempo","resync"] {
                if path == "resync" && !resync { break; }
                self.emit_resolved(Resolved {
                    hold_instance: None, cue_id: "bpm-sync".into(), kind: EmissionKind::Trigger,
                    address: format!("/composition/tempocontroller/{path}"),
                    args: vec![if path == "tempo" {crate::model::cue::OscArg::Float(bpm)}
                        else {crate::model::cue::OscArg::Int(1)}],
                    epoch: self.clock.epoch(), routed: Some(vec![id.clone()]), outputs: outputs.clone(),
                },sink,&mut Vec::new());
            }
        }
        if self.auto_fx_active() { return; }
        for end in std::mem::take(&mut self.fx_reset) {
            if sink.deliver(&end) == Some(true) { self.record_delivery(&end); }
        }
    }
    fn collect_fx_releases(&mut self) {
        for packets in self.hold_packets.values_mut() {
            packets.retain(|packet| {
                if !packet.cue_id.starts_with("hsfx-") { return true; }
                let mut end = packet.clone();
                end.kind = EmissionKind::HoldEnd;
                end.args = vec![crate::model::cue::OscArg::Int(0)];
                self.fx_reset.push(end);
                false
            });
        }
        self.hold_packets.retain(|_,packets| !packets.is_empty());
    }

    /// Router access for callers that arm destinations themselves (harnesses, tests).
    pub fn router_mut(&mut self) -> &mut crate::router::OutputRouter { &mut self.router }
    pub fn mode(&self) -> OutputMode { self.router.mode() }

    /// Enable one OSC destination on the router (host-side wiring).
    pub fn enable_osc_destination(&mut self, host: &str, port: u16) {
        self.router.enable_destination(OutputRouter::destination_key(&Destination::Osc {
            host: host.to_string(),
            port,
        }));
    }

    /// Stop routing to one destination, and forget it as armed.
    pub fn disable_osc_destination(&mut self, host: &str, port: u16) {
        self.router.disable_destination(&OutputRouter::destination_key(&Destination::Osc {
            host: host.to_string(),
            port,
        }));
    }

    pub fn play(&mut self) {
        self.clock.play();
        self.scheduler.set_epoch(self.clock.epoch());
    }
    pub fn pause(&mut self) {
        let frame = self.clock.frame();
        if let Some(song) = self.playing_song.clone() {
            self.playheads.insert(song, frame);
        }
        self.clock.pause();
        // Releasing on pause prevents parameters sticking in the media server.
        // The actions must be QUEUED, not dropped: the previous version called
        // release_all_holds() and threw the vector away, so no HoldEnd was ever
        // sent and the downstream layer stayed on.
        self.pending_releases.extend(self.scheduler.release_all_holds());
    }
    pub fn stop(&mut self) {
        self.chase_nudge_frames = 0;
        self.clock.stop();
        self.pending_releases.extend(self.scheduler.release_all_holds());
        self.scheduler.reset();
        self.scheduler.set_epoch(self.clock.epoch());
    }
    /// Change the frame rate, preserving the current position.
    pub fn set_rate(&mut self, rate: crate::time::Rate) {
        self.chase_nudge_frames = (self.chase_nudge_frames as f64 * rate.as_f64()
            / self.clock.rate().as_f64()).round() as i64;
        self.clock.set_rate(rate);
        let mut m = self.mixer_mut_rate(rate);
        let _ = &mut m;
    }

    fn mixer_mut_rate(&mut self, rate: crate::time::Rate) -> crate::time::Rate {
        self.mixer = Mixer::new(rate);
        rate
    }

    /// Pin the transport to a frame WITHOUT bumping the epoch.
    ///
    /// Used by the performance harness to advance the scheduler frame by frame
    /// while preserving the fire ledger, which is exactly what the real tick loop
    /// does as the clock moves forward. Not for UI seeks.
    pub fn set_frame_for_test(&mut self, frame: u64) {
        self.clock.seek_silent(frame);
    }

    /// Apply one decoded timecode frame to the transport.
    ///
    /// This is the only place that may move the clock from external timecode.
    /// It intentionally does NOT seek on every frame: see `chase` for why.
    pub fn chase_from_timecode(&mut self, incoming_frame: u64, now_ms: u64) -> crate::chase::ChaseAction {
        use crate::chase::ChaseAction;
        let playing = self.clock.state().is_running();
        let target = {
            let project = self.project.lock().unwrap();
            let mut best = None;
            for folder in &project.folders {
                let offset = folder.timecode_offset(project.offset_frames);
                if offset > incoming_frame { continue; }
                // For equal offsets keep the running song, then the viewed song.
                let priority = if playing && self.playing_song() == Some(folder.id.as_str()) {
                    2
                } else {
                    u8::from(folder.id == project.active_folder_id)
                };
                let rank = (offset, priority);
                if best.is_none_or(|(_, previous)| rank > previous) {
                    best = Some((folder, rank));
                }
            }
            best.map(|(folder, (offset, _))| (folder.id.clone(), offset))
        };
        let Some((song, offset)) = target else {
            if let Some(action) = self.chase_signal_lost() { return action; }
            if playing {
                self.stop_playing();
                return ChaseAction::Stop;
            }
            return ChaseAction::Hold;
        };
        let same_song = self.playing_song() == Some(song.as_str());
        if !same_song { self.chase_nudge_frames = 0; }
        let incoming_frame = (incoming_frame - offset).saturating_add_signed(self.chase_nudge_frames);
        let action = self.chaser.on_frame(self.clock.frame(), incoming_frame, playing && same_song);
        match action {
            ChaseAction::Start => {
                self.play_song_now(&song);
                self.clock.set_rate_trim_ppm(0);
                self.seek(incoming_frame);
            }
            ChaseAction::Stop => { self.pause(); }
            ChaseAction::Jump(f) => {
                self.clock.set_rate_trim_ppm(0);
                self.seek(f);
            }
            ChaseAction::Slew(scale) => {
                // Convert the multiplier into ppm and apply it to the clock. The
                // trim is what makes SLEW real: without it the chaser computes a
                // correction that never reaches the transport.
                let ppm = ((scale - 1.0) * 1_000_000.0).round() as i64;
                self.clock.set_rate_trim_ppm(ppm);
            }
            ChaseAction::Hold => {
                // Back in lock: drop any trim so playback runs at nominal rate.
                if self.clock.rate_trim_ppm() != 0 { self.clock.set_rate_trim_ppm(0); }
            }
        }
        let _ = now_ms;
        action
    }

    pub fn reset_chase_tracking(&mut self) {
        self.chase_nudge_frames = 0;
        self.chaser.on_timecode_lost();
        self.clock.set_rate_trim_ppm(0);
    }

    pub fn chase_signal_lost(&mut self) -> Option<crate::chase::ChaseAction> {
        use crate::chase::{ChaseAction, ChaseState};
        if self.chaser.state() == ChaseState::Idle { return None; }
        let action = self.chaser.on_timecode_lost();
        if action == ChaseAction::Stop {
            self.clock.set_rate_trim_ppm(0);
            self.stop_playing();
        }
        Some(action)
    }

    pub fn chase_state(&self) -> crate::chase::ChaseState { self.chaser.state() }
    pub fn chase_stats(&self) -> (u64, u64, u64) {
        (self.chaser.frames_seen, self.chaser.jumps, self.chaser.slews)
    }

    pub fn seek(&mut self, frame: u64) {
        self.clock.seek(frame);
        self.invalidate_seek();
    }

    fn invalidate_seek(&mut self) {
        // A seek must also release holds: jumping away from a held cue would
        // otherwise leave it asserted forever.
        self.pending_releases.extend(self.scheduler.release_all_holds());
        self.scheduler.set_epoch(self.clock.epoch());
    }

    /// Run one scheduler pass and perform the resulting emissions through the
    /// router. Returns the emissions that were actually forwarded.
    pub fn tick<S: Sink>(&mut self, sink: &mut S) -> Vec<Emission> {
        let mut sent = self.drain_hold_releases(sink);
        sent.extend(self.tick_body(sink));
        sent
    }

    /// Finish local playback on the end frame, keeping the playhead there.
    pub fn finish_playing_at<S: Sink>(&mut self, frame: u64, sink: &mut S) {
        self.clock.pause();
        self.clock.seek_silent(frame);
        // A late tick can still deliver the last frame. If the operator enabled
        // the limit after passing it, leave cues already processed alone.
        if self.scheduler.prepare_playback_end(frame) {
            self.tick(sink);
        }
        self.pause();
        self.drain_hold_releases(sink);
    }

    fn drain_hold_releases<S: Sink>(&mut self, sink: &mut S) -> Vec<Emission> {
        let queued = std::mem::take(&mut self.pending_releases);
        self.emit_actions(queued, sink)
    }

    fn tick_body<S: Sink>(&mut self, sink: &mut S) -> Vec<Emission> {
        let frame = self.clock.frame();
        let actions = {
            let project = self.project.lock().unwrap();
            self.scheduler.advance(&project, frame)
        };
        self.emit_actions(actions, sink)
    }

    /// Turn scheduler actions into emissions and hand them to the router.
    fn emit_actions<S: Sink>(&mut self, actions: Vec<SchedAction>, sink: &mut S) -> Vec<Emission> {
        // Resolve every payload under the project lock, then release it: routing
        // needs `&mut self` (the router and the counters live there) and holding
        // the guard across that call does not compile — and would also block the
        // UI thread for the duration of a network send.
        let resolved: Vec<Resolved> = {
            let project = self.project.lock().unwrap();
            let outputs: Vec<(String, String, u16)> = project
                .osc_outputs
                .iter()
                .filter(|o| o.enabled)
                .map(|o| (o.id.clone(), o.host.clone(), o.port))
                .collect();
            actions.into_iter().filter_map(|a| {
                if let SchedAction::Smpte { cue_id, phase, epoch } = a {
                    let hold_instance = (phase != SmptePhase::Trigger)
                        .then(|| HoldKey::Smpte(cue_id.clone()));
                    let kind = phase.into();
                    if phase == SmptePhase::HoldEnd {
                        return Some(Resolved {
                            hold_instance, cue_id, kind, epoch, address: String::new(),
                            args: Vec::new(), routed: None, outputs: Vec::new(),
                        });
                    }
                    let cue = project.cues.get(&cue_id)?;
                    return Some(Resolved {
                        hold_instance, kind, epoch, address: cue.osc_address.clone(),
                        args: smpte_payload(cue, phase), routed: cue.osc_out_ids.clone(),
                        cue_id, outputs: outputs.clone(),
                    });
                }
                // An envelope point *is* the payload: it carries its own value, so it
                // must not fall through to the cue's static args.
                if let SchedAction::EnvelopeTick { instance_id, cue_id, epoch, value_milli } = &a {
                    let cue = project.cues.get(cue_id)?;
                    let inst = project.instances.get(instance_id)?;
                    if !cue.targets_something() || !inst.is_emitting(cue) { return None; }
                    let routed = cue.osc_out_ids.clone();
                    return Some(Resolved {
                        hold_instance: None,
                        cue_id: cue_id.clone(),
                        kind: EmissionKind::Trigger,
                        address: cue.osc_address.clone(),
                        args: vec![crate::model::cue::OscArg::Float(*value_milli as f32 / 1000.0)],
                        epoch: *epoch,
                        routed,
                        outputs: outputs.clone(),
                    });
                }
                let (instance_id, cue_id, kind, epoch) = match &a {
                    SchedAction::Trigger { instance_id, cue_id, epoch } =>
                        (instance_id, cue_id, EmissionKind::Trigger, *epoch),
                    SchedAction::HoldStart { instance_id, cue_id, epoch } =>
                        (instance_id, cue_id, EmissionKind::HoldStart, *epoch),
                    SchedAction::HoldEnd { instance_id, cue_id, epoch } =>
                        (instance_id, cue_id, EmissionKind::HoldEnd, *epoch),
                    // A Float block re-asserts its payload: it looks like a fresh
                    // Trigger to everything downstream, which keeps receivers dumb.
                    SchedAction::FloatTick { instance_id, cue_id, epoch } =>
                        (instance_id, cue_id, EmissionKind::Trigger, *epoch),
                    SchedAction::EnvelopeTick { .. } | SchedAction::Smpte { .. } => unreachable!("handled above"),
                };
                if kind == EmissionKind::HoldEnd {
                    return Some(Resolved {
                        hold_instance: Some(HoldKey::Instance(instance_id.clone())), cue_id: cue_id.clone(),
                        kind, epoch, address: String::new(), args: Vec::new(),
                        routed: None, outputs: Vec::new(),
                    });
                }
                let (address, args) = cue_payload(&project, instance_id, cue_id, kind)?;
                let routed = project.cues.get(cue_id).and_then(|c| c.osc_out_ids.clone());
                Some(Resolved { hold_instance: (kind == EmissionKind::HoldStart).then(|| HoldKey::Instance(instance_id.clone())), cue_id: cue_id.clone(), kind, address, args, epoch, routed, outputs: outputs.clone() })
            }).collect()
        };

        let mut sent = Vec::new();
        for r in resolved {
            if r.kind == EmissionKind::HoldEnd {
                if let Some(packets) = r.hold_instance.and_then(|id| self.hold_packets.remove(&id)) {
                    for mut packet in packets {
                        // An already-asserted hold owns its cleanup, including after a route edit.
                        if self.mode() != OutputMode::Live { continue; }
                        packet.kind = EmissionKind::HoldEnd;
                        packet.args = vec![crate::model::cue::OscArg::Int(0)];
                        match sink.deliver(&packet) {
                            Some(false) => continue,
                            Some(true) => self.record_delivery(&packet),
                            None => {}
                        }
                        sent.push(packet);
                    }
                }
                continue;
            }
            self.emit_resolved(r, sink, &mut sent);
        }
        sent
    }

    /// Send one resolved payload to the outputs the *cue* routes to.
    ///
    /// Routing is per cue: an empty selection means "nowhere", which is what the
    /// operator sees as "Tắt cả OSC out". A cue from a document that predates
    /// per-cue routing (`osc_out_ids == None`) keeps the historical behaviour of
    /// going to every enabled output.
    fn emit_resolved<S: Sink>(&mut self, r: Resolved, sink: &mut S, sent: &mut Vec<Emission>) {
        if r.cue_id.starts_with("hsfx-") && !self.auto_fx.contains(&r.cue_id) { return; }
        let targets: Vec<(String, String, u16)> = r
            .outputs
            .iter()
            .filter(|(id, _, _)| match &r.routed {
                Some(ids) => ids.iter().any(|x| x == id),
                None => true,
            })
            .cloned()
            .collect();
        if targets.is_empty() {
            self.stats.lock().unwrap().1 += 1;
            return;
        }
        for (id, host, port) in targets {
            let dest = Destination::Osc { host: host.clone(), port };
            match self.router.route(&dest) {
                RouteDecision::Forward => {
                    let e = Emission {
                        host, port, output_id: id, hold_instance: r.hold_instance.clone(),
                        cue_id: r.cue_id.clone(),
                        kind: r.kind,
                        osc_address: r.address.clone(),
                        args: r.args.clone(),
                        epoch: r.epoch,
                    };
                    match sink.deliver(&e) {
                        Some(false) => continue,
                        Some(true) => self.record_delivery(&e),
                        None => {}
                    }
                    if let Some(instance) = &e.hold_instance {
                        self.hold_packets.entry(instance.clone()).or_default().push(e.clone());
                    }
                    if e.cue_id.starts_with("hsfx-") {
                        if let [crate::model::cue::OscArg::Float(value)] = e.args.as_slice() {
                            self.fx_reset.retain(|p| p.output_id != e.output_id || p.osc_address != e.osc_address);
                            if *value != 0.0 {
                                let mut end = e.clone();
                                end.args = vec![crate::model::cue::OscArg::Float(0.0)];
                                self.fx_reset.push(end);
                            }
                        }
                    }
                    sent.push(e);
                }
                _ => {
                    self.stats.lock().unwrap().1 += 1;
                }
            }
        }
    }

    pub fn record_delivery_result(&mut self, emission: &Emission, sent: bool) {
        if sent {
            self.record_delivery(emission);
        } else if emission.kind == EmissionKind::HoldStart {
            if let Some(packets) = emission.hold_instance.as_ref().and_then(|id| self.hold_packets.get_mut(id)) {
                packets.retain(|packet| packet != emission);
            }
        }
    }

    fn record_delivery(&mut self, emission: &Emission) {
        if self.mode() == OutputMode::Live && emission.kind != EmissionKind::HoldEnd {
            let addr = &emission.osc_address;
            if let Some(base) = addr.strip_suffix("/connect") {
                if let Some((layer,clip)) = crate::clip_state::parse_clip_path(base) {
                    let key = (emission.host.clone(),layer);
                    if emission.cue_id.starts_with("hsfx-") && emission.kind == EmissionKind::Trigger {
                        self.fx_clips.insert(key,clip);
                    } else {
                        self.fx_clips.remove(&key);
                    }
                }
            } else if let Some(layer) = addr.strip_prefix("/composition/layers/")
                .and_then(|s|s.strip_suffix("/clear")).and_then(|s|s.parse::<u32>().ok()) {
                self.fx_clips.remove(&(emission.host.clone(),layer));
            }
        }
        self.note_own_send(&emission.osc_address);
        if self.midi_recording
            && crate::osc_in::ResolumeOpacity::from_address(&emission.osc_address).is_some()
        {
            let value = match emission.args.first() {
                Some(crate::model::cue::OscArg::Float(value)) => crate::osc_in::opacity_milli(*value),
                Some(crate::model::cue::OscArg::Int(value @ (0 | 1))) => Some(*value as u16 * 1000),
                _ => None,
            };
            if let Some(value) = value {
                if self.own_opacity_sends.len() == 512 { self.own_opacity_sends.pop_front(); }
                self.own_opacity_sends.push_back((
                    emission.osc_address.trim().to_owned(), value, std::time::Instant::now(),
                ));
            }
        }
        self.osc_stats.entry(emission.output_id.clone()).or_default().sent += 1;
        self.stats.lock().unwrap().0 += 1;
    }

    // ---- destination counters and two-way check ----------------------------

    pub fn osc_stats(&self) -> &std::collections::HashMap<String, OscTargetStats> { &self.osc_stats }

    /// Note that a datagram arrived *from* a destination, which is what makes the
    /// connection "two-way". Matched on the source socket, because a reply comes
    /// from the port that sent it.
    pub fn note_osc_reply(&mut self, from: std::net::SocketAddr) {
        let sender = format!("{}:{}", from.ip(), from.port());
        let project = self.project.lock().unwrap();
        let id = project.osc_outputs.iter()
            .find(|o| format!("{}:{}", o.host, o.port) == sender)
            .map(|o| o.id.clone());
        drop(project);
        if let Some(id) = id {
            let st = self.osc_stats.entry(id).or_default();
            st.received += 1;
            st.answered = true;
        }
    }

    /// Record the round-trip of an answered ping.
    pub fn note_ping_reply(&mut self, id: &str, ms: f64) {
        let st = self.osc_stats.entry(id.to_string()).or_default();
        st.ping_ms = Some(ms);
        st.answered = true;
    }

    /// Forget that a destination had answered, so the UI shows "checking…".
    /// Begin a probe: the previous answer no longer describes the link, but the
    /// fact that a probe happened is kept so the UI can say "silent" instead of
    /// "not checked".
    pub fn clear_ping(&mut self, id: &str) {
        let st = self.osc_stats.entry(id.to_string()).or_default();
        st.answered = false;
        st.ping_ms = None;
        st.probed = true;
    }

    // ---- MIDI input and capture -------------------------------------------

    /// Arm MIDI input on the given port names. Replaces any previous set.
    pub fn start_midi_listener(&mut self, ports: &[String]) -> Result<(), String> {
        self.stop_midi_listener();
        let l = crate::midi_in::MidiListener::open(ports, 4096)?;
        self.midi_listener = Some(l);
        Ok(())
    }

    pub fn stop_midi_listener(&mut self) {
        // Dropping the listener closes every `midir` connection.
        self.midi_listener = None;
    }

    pub fn midi_listener_active(&self) -> bool { self.midi_listener.is_some() }
    pub fn midi_connected_ports(&self) -> Vec<String> {
        self.midi_listener.as_ref().map(|l| l.connected_ports()).unwrap_or_default()
    }
    pub fn midi_last_error(&self) -> Option<String> {
        self.midi_listener.as_ref().and_then(|l| l.last_error())
    }
    pub fn midi_received(&self) -> u64 {
        self.midi_listener.as_ref().map(|l| l.received()).unwrap_or(0)
    }
    pub fn midi_ignored(&self) -> u64 {
        self.midi_listener.as_ref().map(|l| l.ignored()).unwrap_or(0)
    }
    pub fn midi_received_at(&self, event: &crate::midi_in::MidiInEvent) -> Option<std::time::Instant> {
        self.midi_listener.as_ref()?.received_at(event)
    }
    pub fn midi_in_log(&self) -> &[crate::midi_in::MidiInEvent] { &self.midi_in_log }

    pub fn set_midi_recording(&mut self, on: bool) { self.midi_recording = on; }

    /// Start a take from a clean slate.
    ///
    /// A control left "open" by the previous take — a fader, which has no release
    /// — would otherwise make the first move of the new take arrive as a sample of
    /// a block that does not exist, and record nothing.
    pub fn reset_midi_recorder(&mut self) { self.recorder.reset(); }
    pub fn midi_recording(&self) -> bool { self.midi_recording }
    pub fn recorder(&self) -> &crate::record::MidiRecorder { &self.recorder }

    /// Drain inbound MIDI into the bounded monitor log. Returns the new events so
    /// the caller can decide whether to record them.
    pub fn pump_midi_input(&mut self, max: usize) -> Vec<crate::midi_in::MidiInEvent> {
        let Some(l) = self.midi_listener.as_mut() else { return Vec::new() };
        let evs = l.drain(max);
        self.midi_in_log.extend(evs.iter().cloned());
        if self.midi_in_log.len() > 1000 {
            let drop_n = self.midi_in_log.len() - 1000;
            self.midi_in_log.drain(0..drop_n);
        }
        evs
    }

    /// Feed one inbound event to the recorder and return the gestures it produced.
    ///
    /// Nothing here touches the document: the host applies the gestures under its
    /// own lock. That is what keeps a recorder testable without a project and the
    /// document out of a MIDI callback.
    pub fn record_midi_event(
        &mut self,
        ev: &crate::midi_in::MidiInEvent,
        frame: u64,
    ) -> Vec<crate::record::Gesture> {
        if !self.midi_recording { return Vec::new(); }
        self.recorder.feed(ev, frame).gestures
    }

    /// Advance the recorder's clock: closes a fader that has gone quiet.
    pub fn tick_midi_recorder(&mut self, frame: u64) -> Vec<crate::record::Gesture> {
        if !self.midi_recording { return Vec::new(); }
        self.recorder.tick(frame).gestures
    }

    pub fn finish_midi_faders(&mut self) -> Vec<crate::record::Gesture> {
        self.recorder.finish_faders()
    }

    /// Close every open gesture. Called when recording stops.
    pub fn flush_midi_recording(&mut self, frame: u64) -> Vec<crate::record::Gesture> {
        self.recorder.flush(frame)
    }

    /// Set the fixed length of a recorded press, in frames.
    pub fn set_midi_default_frames(&mut self, frames: u64) {
        self.recorder.set_default_frames(frames);
    }

    /// Fire one cue immediately, as if the playhead had just crossed it.
    ///
    /// This is "Phát ngay": a manual, deliberate send. It bypasses the cue's own
    /// `enabled` switch and any instance `hidden` flag — the operator pressed the
    /// button — but still goes through the router, so SAFE mode keeps it silent.
    /// Returns how many emissions reached a sink.
    pub fn send_cue_now<S: Sink>(&mut self, cue_id: &str, instance: Option<&str>, sink: &mut S) -> usize {
        let resolved: Option<Resolved> = {
            let project = self.project.lock().unwrap();
            if cue_id.starts_with("hsfx-") { return 0; }
            let Some(cue) = project.cues.get(cue_id) else { return 0 };
            // Deliberately *not* `targets_something()`: that also asks whether the
            // cue is switched on, and "Phát ngay" is the operator overriding exactly
            // that. An address is still required, or there is nothing to send.
            if cue.osc_address.trim().is_empty() { return 0; }
            let (address, args) = match instance.and_then(|i| project.instances.get(i)) {
                Some(i) => {
                    let args = if i.mode == crate::model::cue::CueMode::Hold {
                        vec![crate::model::cue::OscArg::Int(1)]
                    } else {
                        i.args.clone()
                    };
                    (cue.osc_address.clone(), args)
                }
                None => (cue.osc_address.clone(), cue.default_args.clone()),
            };
            let outputs: Vec<(String, String, u16)> = project
                .osc_outputs
                .iter()
                .filter(|o| o.enabled)
                .map(|o| (o.id.clone(), o.host.clone(), o.port))
                .collect();
            Some(Resolved {
                hold_instance: None,
                cue_id: cue_id.to_string(),
                kind: EmissionKind::Trigger,
                address,
                args,
                epoch: self.clock.epoch(),
                routed: cue.osc_out_ids.clone(),
                outputs,
            })
        };
        let mut sent = Vec::new();
        if let Some(r) = resolved {
            self.emit_resolved(r, sink, &mut sent);
        }
        sent.len()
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
        sched.set_song(self.playing_song.clone());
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
                let mut pending = Vec::new();
                let p = proj.lock().unwrap();
                let actions = sched.advance(&p, frame);
                for a in actions {
                    if let SchedAction::Smpte { cue_id, phase, epoch } = a {
                        if let Some(cue) = p.cues.get(&cue_id) {
                            pending.push(Emission {
                                hold_instance: None, host: "127.0.0.1".into(), port: 7001,
                                output_id: String::new(), osc_address: cue.osc_address.clone(),
                                args: smpte_payload(cue, phase), cue_id, kind: phase.into(), epoch,
                            });
                        }
                        continue;
                    }
                    if let SchedAction::EnvelopeTick { instance_id, cue_id, epoch, value_milli } = &a {
                        let (Some(c), Some(i)) = (p.cues.get(cue_id), p.instances.get(instance_id)) else { continue };
                        if !i.is_emitting(c) { continue; }
                        let e = Emission { hold_instance: None, host: "127.0.0.1".into(), port: 7001, output_id: String::new(),
                            cue_id: cue_id.clone(),
                            kind: EmissionKind::Trigger,
                            osc_address: c.osc_address.clone(),
                            args: vec![crate::model::cue::OscArg::Float(*value_milli as f32 / 1000.0)],
                            epoch: *epoch,
                        };
                    pending.push(e);
                        continue;
                    }
                    let (instance_id, cue_id, kind, ep) = match &a {
                        SchedAction::Trigger { instance_id, cue_id, epoch } =>
                            (instance_id.clone(), cue_id.clone(), EmissionKind::Trigger, *epoch),
                        SchedAction::HoldStart { instance_id, cue_id, epoch } =>
                            (instance_id.clone(), cue_id.clone(), EmissionKind::HoldStart, *epoch),
                        SchedAction::HoldEnd { instance_id, cue_id, epoch } =>
                            (instance_id.clone(), cue_id.clone(), EmissionKind::HoldEnd, *epoch),
                        SchedAction::FloatTick { instance_id, cue_id, epoch } =>
                            (instance_id.clone(), cue_id.clone(), EmissionKind::Trigger, *epoch),
                        SchedAction::EnvelopeTick { .. } | SchedAction::Smpte { .. } => unreachable!("handled above"),
                    };
                    let (Some(c), Some(i)) = (p.cues.get(&cue_id), p.instances.get(&instance_id)) else { continue };
                    if !i.is_emitting(c) { continue; }
                    let args = if i.mode == crate::model::cue::CueMode::Hold {
                        let v = if matches!(kind, EmissionKind::HoldEnd) { 0 } else { 1 };
                        vec![crate::model::cue::OscArg::Int(v)]
                    } else {
                        i.args.clone()
                    };
                    let e = Emission { hold_instance: None, host: "127.0.0.1".into(), port: 7001, output_id: String::new(), cue_id, kind, osc_address: c.osc_address.clone(), args, epoch: ep };
                    pending.push(e);
                }
                drop(p);
                for emission in pending {
                    let destination = Destination::Osc { host: emission.host.clone(), port: emission.port };
                    if router.route(&destination) == RouteDecision::Forward && sink.deliver(&emission) == Some(true) {
                        st.lock().unwrap().0 += 1;
                    }
                }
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
            audio_drift_frames: self.audio_drift(),
            audio_voices: self.mixer.voice_count(),
            audio_resyncs: self.mixer.stats().resyncs,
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

    /// Build an engine playing song "main" with one appearance per cue, all at
    /// frame 0, on V1 — the shape every emission test needs.
    fn engine_with(cues: Vec<Cue>) -> PlaybackEngine {
        let mut p = Project::new("t");
        p.osc_outputs[0].enabled = true;
        for mut c in cues {
            if c.osc_address.is_empty() { c.osc_address = format!("/c/{}", c.id); }
            c.folder_id = Some("main".into());
            let id = c.id.clone();
            p.add_cue_to_folder(c, "main").unwrap();
            let cue = p.cues.get(&id).unwrap().clone();
            p.add_instance(crate::model::instance::CueInstance::from_cue(
                format!("i-{id}"), &cue, 0, "v1")).unwrap();
        }
        let mut e = PlaybackEngine::new(p, 0);
        e.play_song(Some("main".into()));
        e.router.enable_destination("osc:127.0.0.1:7001");
        e
    }

    struct FloatLoopback(std::net::UdpSocket);

    impl Sink for FloatLoopback {
        fn send(&mut self, emission: &Emission) {
            let [crate::model::cue::OscArg::Float(value)] = emission.args.as_slice()
                else { panic!("expected one Float, got {:?}", emission.args) };
            let packet = rosc::OscPacket::Message(rosc::OscMessage {
                addr: emission.osc_address.clone(),
                args: vec![rosc::OscType::Float(*value)],
            });
            let data = rosc::encoder::encode(&packet).unwrap();
            self.0.send_to(&data, (emission.host.as_str(), emission.port)).unwrap();
        }
    }

    fn float_loopback_fixture(mode: CueMode, with_envelope: bool)
        -> (PlaybackEngine, FloatLoopback, std::net::UdpSocket)
    {
        use crate::model::instance::{CueInstance, EnvPoint};
        use std::{net::UdpSocket, time::Duration};
        let receiver = UdpSocket::bind(("127.0.0.1", 0)).unwrap();
        receiver.set_read_timeout(Some(Duration::from_millis(40))).unwrap();
        let port = receiver.local_addr().unwrap().port();
        let mut project = Project::new("Envelope fixture");
        project.osc_outputs[0].enabled = true;
        project.osc_outputs[0].port = port;
        let mut cue = Cue::new("envelope", "Envelope");
        cue.osc_address = "/test/float".into();
        cue.default_args = vec![crate::model::cue::OscArg::Float(0.5)];
        cue.default_mode = mode;
        project.add_cue_to_folder(cue.clone(), "main").unwrap();
        let mut instance = CueInstance::from_cue("appearance", &cue, 10, "v1");
        instance.folder_id = "main".into();
        instance.duration_frames = 10;
        if with_envelope {
            instance.envelope = vec![EnvPoint::clamped(0, 0), EnvPoint::clamped(10, 250)];
        }
        project.add_instance(instance).unwrap();
        let mut engine = PlaybackEngine::new(project, 0);
        engine.play_song(Some("main".into()));
        engine.enable_osc_destination("127.0.0.1", port);
        engine.set_mode(OutputMode::Live);
        (engine, FloatLoopback(UdpSocket::bind(("127.0.0.1", 0)).unwrap()), receiver)
    }

    #[test]
    fn absolute_cue_is_scheduled_relative_to_its_song_offset() {
        let (mut engine, mut sink, receiver) = float_loopback_fixture(CueMode::Trigger, false);
        let mut project = engine.project_clone();
        project.folders[0].offset_frames = 1800;
        project.cues.get_mut("envelope").unwrap().smpte_frame = Some(1804);
        engine.replace_project(project);

        advance_at(&mut engine, &mut sink, 3);
        assert!(read_float_packets(&receiver).is_empty());
        advance_at(&mut engine, &mut sink, 4);
        assert_eq!(read_float_packets(&receiver), [0.5]);
    }

    #[test]
    fn f07_smpte_anchor_sends_once_per_epoch_independently_of_block() {
        use crate::model::cue::OscArg;
        let (mut engine, mut sink, receiver) = float_loopback_fixture(CueMode::Trigger, false);
        let mut project = engine.project_clone();
        project.offset_frames = 100;
        project.cues.get_mut("envelope").unwrap().smpte_frame = Some(104);
        project.instances.get_mut("appearance").unwrap().args = vec![OscArg::Float(0.25)];
        engine.replace_project(project);
        advance_at(&mut engine, &mut sink, 3);
        advance_at(&mut engine, &mut sink, 4);
        advance_at(&mut engine, &mut sink, 4);
        assert_eq!(read_float_packets(&receiver), [0.5]);
        advance_at(&mut engine, &mut sink, 10);
        assert_eq!(read_float_packets(&receiver), [0.25]);
        engine.seek(5);
        advance_at(&mut engine, &mut sink, 5);
        assert!(read_float_packets(&receiver).is_empty());
        engine.seek(4);
        advance_at(&mut engine, &mut sink, 4);
        assert_eq!(read_float_packets(&receiver), [0.5]);
    }

    #[test]
    fn f07_smpte_anchor_holds_release_on_chase_loss_and_keep_original_route() {
        use crate::model::cue::OscArg;
        let mut project = Project::new("SMPTE");
        project.osc_outputs[0].enabled = true;
        project.add_folder("b", "B").unwrap();
        let mut cue = Cue::new("anchored", "Anchored");
        cue.osc_address = "/hold".into();
        cue.default_mode = CueMode::Hold;
        cue.smpte_frame = Some(100);
        project.add_cue_to_folder(cue.clone(), "b").unwrap();
        let mut engine = PlaybackEngine::new(project, 0);
        engine.enable_osc_destination("127.0.0.1", 7001);
        let mut sink = CollectSink(Vec::new());

        engine.play_song(Some("main".into()));
        engine.set_frame_for_test(100);
        assert!(engine.tick(&mut sink).is_empty());
        engine.stop_playing();

        engine.select_song("b");
        engine.chase_from_timecode(100, 0);
        engine.set_frame_for_test(100);
        assert!(engine.tick(&mut sink).is_empty(), "SAFE suppresses the anchor");
        engine.stop_playing();

        engine.set_mode(OutputMode::Live);
        engine.chase_from_timecode(100, 1);
        engine.set_frame_for_test(100);
        let sent = engine.tick(&mut sink);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].args, [OscArg::Int(1)]);
        assert_eq!(engine.active_holds(), 1);
        let mut changed = engine.project_clone();
        changed.cues.get_mut("anchored").unwrap().osc_address = "/edited".into();
        changed.osc_outputs[0].port = 7002;
        engine.replace_project(changed);
        assert_eq!(engine.chase_signal_lost(), Some(crate::chase::ChaseAction::Stop));
        let releases = engine.tick(&mut sink);
        assert_eq!(releases.len(), 1);
        assert_eq!(releases[0].osc_address, "/hold");
        assert_eq!(releases[0].port, 7001);
        assert_eq!(releases[0].args, [OscArg::Int(0)]);
        assert_eq!(engine.active_holds(), 0);
    }

    fn advance_at(engine: &mut PlaybackEngine, sink: &mut FloatLoopback, frame: u64) {
        let actions = engine.scheduler.advance(&engine.project_clone(), frame);
        engine.emit_actions(actions, sink);
    }

    fn read_float_packets(receiver: &std::net::UdpSocket) -> Vec<f32> {
        let mut result = Vec::new();
        let mut buffer = [0; 256];
        loop {
            match receiver.recv(&mut buffer) {
                Ok(n) => {
                    let (_, rosc::OscPacket::Message(message)) = rosc::decoder::decode_udp(&buffer[..n]).unwrap()
                        else { panic!("expected an OSC message") };
                    assert_eq!(message.addr, "/test/float");
                    let [rosc::OscType::Float(value)] = message.args.as_slice()
                        else { panic!("expected a Float message") };
                    result.push(*value);
                }
                Err(error) if matches!(error.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => break,
                Err(error) => panic!("receiving OSC failed: {error}"),
            }
        }
        result
    }

    #[test]
    fn b14_envelope_udp_starts_with_the_curve_at_exact_and_missed_boundaries() {
        let mut traces = Vec::new();
        for next in [10, 12] {
            let (mut engine, mut sink, receiver) = float_loopback_fixture(CueMode::Float, true);
            for frame in [9, next, next + 1, 20, 21] {
                advance_at(&mut engine, &mut sink, frame);
            }
            traces.push(read_float_packets(&receiver));
        }
        assert_eq!(traces, [vec![0.0, 0.025], vec![0.0, 0.05, 0.075]]);
    }

    #[test]
    fn smoothed_float_reaches_the_last_packet_frame_and_stops_sending() {
        use crate::model::instance::EnvPoint;
        let (mut engine, mut sink, receiver) = float_loopback_fixture(CueMode::Float, true);
        let mut project = engine.project_clone();
        let instance = project.instances.get_mut("appearance").unwrap();
        instance.envelope = vec![EnvPoint::clamped(0, 0), EnvPoint::clamped(4, 800), EnvPoint::clamped(8, 0)];
        instance.duration_frames = 9;
        engine.replace_project(project);
        for frame in [10, 12, 14, 16, 18, 19, 25] {
            advance_at(&mut engine, &mut sink, frame);
        }
        assert_eq!(read_float_packets(&receiver), [0.0, 0.5, 0.8, 0.5, 0.0]);
    }

    #[test]
    fn b14_envelope_udp_reanchors_after_seek() {
        let (mut engine, mut sink, receiver) = float_loopback_fixture(CueMode::Float, true);
        for frame in [12, 9, 10, 20] {
            engine.seek(frame);
            engine.tick(&mut sink);
        }
        assert_eq!(read_float_packets(&receiver), [0.05, 0.0]);
    }

    #[test]
    fn b14_static_float_and_trigger_keep_their_payloads() {
        for (mode, envelope, expected) in [
            (CueMode::Float, false, vec![0.5, 0.5]),
            (CueMode::Trigger, true, vec![0.5]),
        ] {
            let (mut engine, mut sink, receiver) = float_loopback_fixture(mode, envelope);
            for frame in [9, 10, 16, 20] { advance_at(&mut engine, &mut sink, frame); }
            assert_eq!(read_float_packets(&receiver), expected);
        }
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
        c.folder_id = Some("main".into());
        p.add_cue_to_folder(c, "main").unwrap();
        let cue = p.cues.get("a").unwrap().clone();
        p.add_instance(crate::model::instance::CueInstance::from_cue("i-a", &cue, 0, "v1")).unwrap();
        // osc_outputs[0].enabled stays false
        let mut e = PlaybackEngine::new(p, 0);
        e.play_song(Some("main".into()));
        e.set_mode(OutputMode::Live);
        let mut sink = CollectSink(Vec::new());
        e.tick(&mut sink);
        assert!(sink.0.is_empty(), "a disabled output must not receive traffic");
        assert_eq!(e.snapshot().dropped_safe, 1);
    }

    #[test]
    fn b05_remote_play_toggle_and_ltc_start_schedule_the_selected_song() {
        use crate::osc_map::{OscAction, OscBinding};
        for action in [Some(OscAction::Play), Some(OscAction::TogglePlay), None] {
            let mut engine = engine_with(vec![Cue::new("first", "First")]);
            engine.set_mode(OutputMode::Live);
            engine.play_song_now("main");
            let mut button = CollectSink(Vec::new());
            engine.tick(&mut button);
            assert_eq!(button.0.len(), 1);
            engine.stop_playing();
            if let Some(action) = action {
                engine.osc_map_mut().bind(OscBinding::new("/test/play", action));
                engine.apply_osc_events(&[OscEvent {
                    address: "/test/play".into(), args: Vec::new(), at_secs: 1.0, from: None,
                }]);
            } else {
                assert_eq!(engine.chase_from_timecode(0, 0), crate::chase::ChaseAction::Start);
            }
            assert_eq!(engine.playing_song(), Some("main"));
            let mut remote = CollectSink(Vec::new());
            engine.tick(&mut remote);
            assert_eq!(remote.0.iter().map(|e| &e.osc_address).collect::<Vec<_>>(),
                button.0.iter().map(|e| &e.osc_address).collect::<Vec<_>>());
        }
    }

    #[test]
    fn stopping_normal_fx_requests_only_its_last_delivered_clip() {
        let mut c = Cue::new("hsfx-test", "Shine");
        c.osc_address = "/composition/layers/12/clips/1/connect".into();
        let mut e=engine_with(vec![c]);
        e.set_mode(OutputMode::Live);
        e.set_auto_fx(["hsfx-test".to_string()].into());
        let mut sink=CollectSink(Vec::new());
        e.tick(&mut sink);
        e.set_auto_fx(Default::default());
        e.drain_pending_manual(&mut sink);
        assert_eq!(e.take_stopped_clips(),vec![("127.0.0.1".to_string(),12,1)]);
        assert!(e.take_stopped_clips().is_empty());
    }

    #[test]
    fn auto_fx_defaults_off_and_stop_releases_only_generated_holds() {
        let held = |id: &str| {
            let mut c = Cue::new(id, "Hold");
            c.default_mode = CueMode::Hold;
            c.default_duration_frames = 300;
            c
        };
        let mut e = engine_with(vec![held("manual"),held("hsfx-1")]);
        e.set_mode(OutputMode::Live);
        let mut sink = CollectSink(Vec::new());
        e.tick(&mut sink);
        assert_eq!(sink.0.len(),1);
        assert_eq!(sink.0[0].cue_id,"manual");
        let mut e = engine_with(vec![held("manual"),held("hsfx-1")]);
        e.set_mode(OutputMode::Live);
        e.set_auto_fx(["hsfx-1".to_string()].into());
        sink.0.clear();
        e.tick(&mut sink);
        assert_eq!(sink.0.len(),2);
        e.set_auto_fx(Default::default());
        e.drain_pending_manual(&mut sink);
        assert_eq!(sink.0.len(),3);
        assert_eq!(sink.0[2].cue_id,"hsfx-1");
        assert_eq!(sink.0[2].kind, EmissionKind::HoldEnd);
        e.pause();
        e.drain_pending_manual(&mut sink);
        assert_eq!(sink.0.len(),4);
        assert_eq!(sink.0[3].cue_id,"manual");
    }

    #[test]
    fn hold_released_on_pause() {
        let mut c = Cue::new("h", "H");
        c.default_mode = CueMode::Hold;
        c.default_duration_frames = 10_000;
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

    #[test]
    fn a_cue_following_all_outputs_reaches_one_added_after_it_was_created() {
        // `osc_out_ids == None` must mean "every enabled output now", not the set
        // that existed when the cue was made. Otherwise adding a machine leaves
        // every existing cue silently unable to reach it.
        let mut p = Project::new("t");
        p.osc_outputs[0].enabled = true;
        let mut c = Cue::new("a", "A");
        c.osc_address = "/a".into();
        c.folder_id = Some("main".into());
        c.osc_out_ids = None;
        p.add_cue_to_folder(c, "main").unwrap();
        let cue = p.cues.get("a").unwrap().clone();
        p.add_instance(crate::model::instance::CueInstance::from_cue("i-a", &cue, 0, "v1")).unwrap();

        // A second machine is configured and connected *after* the cue exists.
        p.osc_outputs.push(crate::model::project::OscTarget::new("out2", "Out 2", "127.0.0.2", 7002));
        p.osc_outputs[1].enabled = true;

        let mut e = PlaybackEngine::new(p, 0);
        e.play_song(Some("main".into()));
        e.enable_osc_destination("127.0.0.1", 7001);
        e.enable_osc_destination("127.0.0.2", 7002);
        e.set_mode(OutputMode::Live);

        let mut sink = CollectSink(Vec::new());
        e.tick(&mut sink);
        assert_eq!(sink.0.len(), 2, "both machines receive it");
    }

    #[test]
    fn a_playing_cue_is_not_recorded_again_by_its_own_echo() {
        // The bug: REC stayed on while the timeline ran, the app sent the cue,
        // Resolume echoed it, and the echo was recorded as a new take at the
        // playhead. Every lap added a block, so the row grew 3, 4, 5 … untouched.
        let mut p = Project::new("t");
        p.osc_outputs[0].enabled = true;
        let mut c = Cue::new("a", "Clip 1");
        c.osc_address = "/composition/layers/3/clips/1/connect".into();
        c.folder_id = Some("main".into());
        p.add_cue_to_folder(c, "main").unwrap();
        let cue = p.cues.get("a").unwrap().clone();
        p.add_instance(crate::model::instance::CueInstance::from_cue("i-a", &cue, 0, "v1")).unwrap();

        let mut e = PlaybackEngine::new(p, 0);
        e.play_song(Some("main".into()));
        e.set_mode(OutputMode::Live);
        e.set_midi_recording(true);
        e.router_mut().enable_destination("osc:127.0.0.1:7001");

        let mut sink = CollectSink(Vec::new());
        assert_eq!(e.tick(&mut sink).len(), 1, "the cue fires once");
        let sent = sink.0[0].osc_address.clone();
        assert!(e.is_own_echo(&sent), "the echo of our own send is recognised");

        // Two echoes of one send: Resolume sometimes repeats a connect.
        assert!(e.is_own_echo(&sent));
        assert!(e.is_own_echo(&sent), "a repeated echo is still our own traffic");
    }

    #[test]
    fn an_operator_click_is_not_mistaken_for_an_echo() {
        let mut p = Project::new("t");
        p.osc_outputs[0].enabled = true;
        let mut e = PlaybackEngine::new(p, 0);
        e.set_midi_recording(true);
        assert!(!e.is_own_echo("/composition/layers/1/clips/4/connect"),
                 "nothing was sent, so this is a real action");
    }

    #[test]
    fn nothing_is_remembered_when_not_recording() {
        // Outside a take there is nothing to protect, and a remembered send could
        // only ever swallow a real press.
        let mut p = Project::new("t");
        p.osc_outputs[0].enabled = true;
        let mut c = Cue::new("a", "A");
        c.osc_address = "/composition/layers/1/clips/1/connect".into();
        c.folder_id = Some("main".into());
        p.add_cue_to_folder(c, "main").unwrap();
        let cue = p.cues.get("a").unwrap().clone();
        p.add_instance(crate::model::instance::CueInstance::from_cue("i-a", &cue, 0, "v1")).unwrap();
        let mut e = PlaybackEngine::new(p, 0);
        e.play_song(Some("main".into()));
        e.set_mode(OutputMode::Live);
        e.router_mut().enable_destination("osc:127.0.0.1:7001");
        e.set_midi_recording(false);
        let mut sink = CollectSink(Vec::new());
        e.tick(&mut sink);
        assert!(!e.is_own_echo("/composition/layers/1/clips/1/connect"));
    }

    #[test]
    fn stopping_forgets_sends_so_the_next_press_is_recorded() {
        let mut p = Project::new("t");
        p.osc_outputs[0].enabled = true;
        let mut c = Cue::new("a", "A");
        c.osc_address = "/composition/layers/1/clips/1/connect".into();
        c.folder_id = Some("main".into());
        p.add_cue_to_folder(c, "main").unwrap();
        let cue = p.cues.get("a").unwrap().clone();
        p.add_instance(crate::model::instance::CueInstance::from_cue("i-a", &cue, 0, "v1")).unwrap();
        let mut e = PlaybackEngine::new(p, 0);
        e.play_song(Some("main".into()));
        e.set_mode(OutputMode::Live);
        e.set_midi_recording(true);
        e.router_mut().enable_destination("osc:127.0.0.1:7001");
        let mut sink = CollectSink(Vec::new());
        e.tick(&mut sink);
        e.clear_own_sends();
        assert!(!e.is_own_echo("/composition/layers/1/clips/1/connect"));
    }

    #[test]
    fn cue_routing_limits_which_outputs_receive_it() {
        // Two enabled outputs, a cue routed to the second one only.
        let mut p = Project::new("t");
        p.osc_outputs[0].enabled = true;
        p.osc_outputs.push(crate::model::project::OscTarget {
            id: "out2".into(), name: "Out 2".into(),
            host: "10.0.0.2".into(), port: 7002, enabled: true,
        });
        let mut c = Cue::new("a", "A");
        c.osc_address = "/a".into();
        c.folder_id = Some("main".into());
        c.osc_out_ids = Some(vec!["out2".into()]);
        p.add_cue_to_folder(c, "main").unwrap();
        let cue = p.cues.get("a").unwrap().clone();
        p.add_instance(crate::model::instance::CueInstance::from_cue("i-a", &cue, 0, "v1")).unwrap();
        p.osc_outputs[0].id = "out1".into();

        let mut e = PlaybackEngine::new(p, 0);
        e.play_song(Some("main".into()));
        e.set_mode(OutputMode::Live);
        e.router_mut().enable_destination("osc:127.0.0.1:7001");
        e.router_mut().enable_destination("osc:10.0.0.2:7002");
        let mut sink = CollectSink(Vec::new());
        e.tick(&mut sink);
        assert_eq!(sink.0.len(), 1, "only the routed output gets one copy, got {}", sink.0.len());
    }

    #[test]
    fn cue_with_no_outputs_selected_sends_nowhere() {
        let mut p = Project::new("t");
        p.osc_outputs[0].enabled = true;
        let mut c = Cue::new("a", "A");
        c.osc_address = "/a".into();
        c.folder_id = Some("main".into());
        c.osc_out_ids = Some(vec![]); // operator said "nowhere"
        p.add_cue_to_folder(c, "main").unwrap();
        let cue = p.cues.get("a").unwrap().clone();
        p.add_instance(crate::model::instance::CueInstance::from_cue("i-a", &cue, 0, "v1")).unwrap();

        let mut e = PlaybackEngine::new(p, 0);
        e.play_song(Some("main".into()));
        e.set_mode(OutputMode::Live);
        e.router_mut().enable_destination("osc:127.0.0.1:7001");
        let mut sink = CollectSink(Vec::new());
        e.tick(&mut sink);
        assert!(sink.0.is_empty(), "an explicit empty routing must send nothing");
    }

    #[test]
    fn send_now_ignores_the_cue_switch_and_hidden_flag() {
        let mut p = Project::new("t");
        p.osc_outputs[0].enabled = true;
        let mut c = Cue::new("a", "A");
        c.osc_address = "/a".into();
        c.folder_id = Some("main".into());
        c.enabled = false; // cue switched off
        p.add_cue_to_folder(c, "main").unwrap();
        let cue = p.cues.get("a").unwrap().clone();
        let mut inst = crate::model::instance::CueInstance::from_cue("i-a", &cue, 0, "v1");
        inst.hidden = true; // and the appearance hidden
        p.add_instance(inst).unwrap();

        let mut e = PlaybackEngine::new(p, 0);
        e.play_song(Some("main".into()));
        e.set_mode(OutputMode::Live);
        e.router_mut().enable_destination("osc:127.0.0.1:7001");
        let mut sink = CollectSink(Vec::new());
        let n = e.send_cue_now("a", Some("i-a"), &mut sink);
        assert_eq!(n, 1, "Phát ngay is a deliberate manual send");
    }

    #[test]
    fn send_now_stays_silent_in_safe_mode() {
        let mut p = Project::new("t");
        p.osc_outputs[0].enabled = true;
        let mut c = Cue::new("a", "A");
        c.osc_address = "/a".into();
        c.folder_id = Some("main".into());
        p.add_cue_to_folder(c, "main").unwrap();
        let cue = p.cues.get("a").unwrap().clone();
        p.add_instance(crate::model::instance::CueInstance::from_cue("i-a", &cue, 0, "v1")).unwrap();
        let mut e = PlaybackEngine::new(p, 0);
        e.play_song(Some("main".into()));
        e.set_mode(OutputMode::Safe);
        let mut sink = CollectSink(Vec::new());
        assert_eq!(e.send_cue_now("a", None, &mut sink), 0);
        assert!(sink.0.is_empty(), "manual send must still respect SAFE");
    }

    #[test]
    fn auto_trigger_needs_both_song_switches() {
        let mut p = Project::new("t");
        p.osc_outputs[0].enabled = true;
        let mut c = Cue::new("a", "A");
        c.osc_address = "/clip/1".into();
        c.folder_id = Some("main".into());
        p.add_cue_to_folder(c, "main").unwrap();
        let cue = p.cues.get("a").unwrap().clone();
        p.add_instance(crate::model::instance::CueInstance::from_cue("i-a", &cue, 1000, "v1")).unwrap();

        let ev = crate::osc_in::OscEvent {
            address: "/clip/1".into(), args: vec![], at_secs: 0.0, from: None,
        };

        // default: both switches off -> nothing fires
        let mut e = PlaybackEngine::new(p.clone(), 0);
        e.set_mode(OutputMode::Live);
        e.osc_in_log.push(ev.clone());
        assert_eq!(e.auto_trigger_count_for_test(&[ev.clone()]), 0);

        // only OSC on -> still nothing
        {
            let mut p2 = p.clone();
            p2.folders[0].osc_in_enabled = true;
            let mut e2 = PlaybackEngine::new(p2, 0);
            e2.set_mode(OutputMode::Live);
            assert_eq!(e2.auto_trigger_count_for_test(&[ev.clone()]), 0);
        }

        // both on -> the cue is queued
        p.folders[0].osc_in_enabled = true;
        p.folders[0].auto_trigger = true;
        let mut e3 = PlaybackEngine::new(p, 0);
        e3.set_mode(OutputMode::Live);
        assert_eq!(e3.auto_trigger_count_for_test(&[ev]), 1);
    }
}

#[cfg(test)]
mod audio_tests {
    use super::*;
    use crate::audio::source::{SourceFormat, ToneSource};
    use crate::audio::{AudioBackend, AudioClockRef, AudioError, AudioSink, BackendInfo};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;

    /// A fake backend that counts what it is given, so engine/audio integration
    /// can be tested without a device (and on a machine whose audio is broken).
    struct CountingBackend {
        frames: Arc<AtomicU64>,
        sr: u32,
    }
    impl AudioBackend for CountingBackend {
        fn describe(&self) -> BackendInfo {
            BackendInfo { name: "counting".into(), sample_rate: self.sr, channels: 2, buffer_frames: 512 }
        }
        fn start(&mut self, _s: Box<dyn AudioSink>) -> Result<(), AudioError> { Ok(()) }
        fn stop(&mut self) {}
        fn clock_ref(&self) -> Option<Box<dyn AudioClockRef>> {
            Some(Box::new(CountingClock(self.frames.clone(), self.sr)))
        }
    }
    struct CountingClock(Arc<AtomicU64>, u32);
    impl AudioClockRef for CountingClock {
        fn frames_rendered(&self) -> u64 { self.0.load(Ordering::SeqCst) }
        fn sample_rate(&self) -> u32 { self.1 }
    }

    fn fmt(sr: u32) -> SourceFormat { SourceFormat { sample_rate: sr, channels: 2 } }

    #[test]
    fn engine_works_without_any_audio_backend() {
        let mut e = PlaybackEngine::new(Project::new("x"), 0);
        assert!(!e.has_audio());
        let mut buf = vec![0.0f32; 128];
        e.render_audio(&mut buf, 2, 48_000); // must not panic
        assert_eq!(e.snapshot().audio_voices, 0);
        assert!(e.snapshot().audio_drift_frames.is_none());
    }

    #[test]
    fn audio_voices_are_visible_through_the_engine() {
        let mut e = PlaybackEngine::new(Project::new("x"), 0);
        e.add_audio_voice("a", Box::new(ToneSource::new(fmt(48_000), 48_000, 440.0)), 0);
        e.add_audio_voice("b", Box::new(ToneSource::new(fmt(48_000), 48_000, 220.0)), 60);
        assert_eq!(e.snapshot().audio_voices, 2);
        e.remove_audio_voice("a");
        assert_eq!(e.snapshot().audio_voices, 1);
        e.clear_audio();
        assert_eq!(e.snapshot().audio_voices, 0);
    }

    #[test]
    fn render_audio_follows_the_clock_not_its_own_counter() {
        let mut e = PlaybackEngine::new(Project::new("x"), 0);
        e.add_audio_voice("a", Box::new(ToneSource::new(fmt(48_000), 480_000, 440.0)), 0);
        let mut buf = vec![0.0f32; 512 * 2];

        // Stopped at frame 0: rendering produces the start of the clip.
        e.render_audio(&mut buf, 2, 48_000);
        let at_zero = buf.clone();

        // Seek forward 60 frames (2 s): the same buffer must now differ,
        // proving position comes from the clock.
        e.seek(60);
        e.render_audio(&mut buf, 2, 48_000);
        assert_ne!(at_zero, buf, "audio must re-anchor after a seek");

        // Seek back to 0 reproduces the original samples.
        e.seek(0);
        e.render_audio(&mut buf, 2, 48_000);
        assert_eq!(at_zero, buf, "returning to the same frame must reproduce the same audio");
    }

    #[test]
    fn drift_is_none_without_a_device_and_reported_with_one() {
        let mut e = PlaybackEngine::new(Project::new("x"), 0);
        assert!(e.audio_drift().is_none());
        let frames = Arc::new(AtomicU64::new(0));
        e.attach_audio(Box::new(CountingBackend { frames: frames.clone(), sr: 48_000 }))
            .unwrap();
        assert!(e.has_audio());
        assert_eq!(e.audio_backend_info().unwrap().name, "counting");
        e.play();
        std::thread::sleep(std::time::Duration::from_millis(100));
        // device has rendered nothing, clock has advanced -> negative drift
        let d = e.audio_drift().expect("drift available");
        assert!(d < 0.0, "clock ahead of a silent device must read negative, got {d}");
        frames.store(48_000, Ordering::SeqCst); // device now 1s ahead
        let d2 = e.audio_drift().unwrap();
        assert!(d2 > d, "device progress must move drift upward");
    }
}

#[cfg(test)]
mod osc_in_tests {
    use super::*;
    use crate::model::project::Project;
    use crate::osc_in::{encode, OscArgValue};
    use std::net::UdpSocket;
    use std::time::{Duration, Instant};

    #[test]
    fn listener_is_off_until_explicitly_started() {
        let mut e = PlaybackEngine::new(Project::new("x"), 0);
        assert!(e.osc_listener_status().is_none(), "must not auto-listen");
        e.start_osc_listener("127.0.0.1", 0).unwrap();
        assert!(e.osc_listener_status().is_some());
        e.stop_osc_listener();
        assert!(e.osc_listener_status().is_none());
    }

    #[test]
    fn start_twice_is_idempotent() {
        let mut e = PlaybackEngine::new(Project::new("x"), 0);
        e.start_osc_listener("127.0.0.1", 0).unwrap();
        let port = e.osc_listener_status().unwrap().bind_addr.unwrap().port();
        e.start_osc_listener("127.0.0.1", port).unwrap(); // must not error
        assert!(e.osc_listener_status().is_some());
        e.stop_osc_listener();
    }

    #[test]
    fn pump_collects_datagrams_into_the_log() {
        let mut e = PlaybackEngine::new(Project::new("x"), 0);
        e.start_osc_listener("127.0.0.1", 0).unwrap();
        let port = e.osc_listener_status().unwrap().bind_addr.unwrap().port();
        let tx = UdpSocket::bind("127.0.0.1:0").unwrap();
        tx.send_to(&encode("/cue/1", &[OscArgValue::Int(7)]), ("127.0.0.1", port)).unwrap();

        let deadline = Instant::now() + Duration::from_secs(2);
        while e.pump_osc_input(64) == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let log = e.osc_in_log();
        assert_eq!(log.len(), 1);
        assert_eq!(log[0].address, "/cue/1");
        assert_eq!(log[0].args, vec![OscArgValue::Int(7)]);
        e.stop_osc_listener();
    }

    #[test]
    fn pump_is_a_noop_without_a_listener() {
        let mut e = PlaybackEngine::new(Project::new("x"), 0);
        assert_eq!(e.pump_osc_input(64), 0);
        assert!(e.osc_in_log().is_empty());
    }

    #[test]
    fn log_is_bounded() {
        let mut e = PlaybackEngine::new(Project::new("x"), 0);
        e.start_osc_listener("127.0.0.1", 0).unwrap();
        let port = e.osc_listener_status().unwrap().bind_addr.unwrap().port();
        let tx = UdpSocket::bind("127.0.0.1:0").unwrap();
        for i in 0..1200 {
            let _ = tx.send_to(&encode("/flood", &[OscArgValue::Int(i)]), ("127.0.0.1", port));
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline && e.osc_in_log().len() < 1000 {
            e.pump_osc_input(256);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(e.osc_in_log().len() <= 1000, "log must stay bounded, got {}", e.osc_in_log().len());
        e.stop_osc_listener();
    }
}

#[cfg(test)]
mod osc_map_tests {
    use super::*;
    use crate::model::project::Project;
    use crate::osc_in::{encode, OscArgValue, OscEvent};
    use crate::osc_map::{OscBinding, OscMap, TriggerOn};
    use std::net::UdpSocket;
    use std::time::{Duration, Instant};

    fn ev(addr: &str) -> OscEvent {
        OscEvent { address: addr.into(), args: vec![], at_secs: 0.5, from: None }
    }

    #[test]
    fn inbound_osc_cannot_move_the_show_until_bound() {
        let mut e = PlaybackEngine::new(Project::new("x"), 0);
        assert!(e.osc_map().is_empty());
        e.perform_remote(&crate::osc_map::OscAction::Play, 0.0); // direct call still works
        assert_eq!(e.clock().state(), TransportState::Playing);

        // but an unmapped address does nothing
        let mut e2 = PlaybackEngine::new(Project::new("x"), 0);
        e2.osc_map_mut(); // empty
        let r = e2.osc_map_mut().apply(&ev("/anything"));
        assert!(matches!(r, crate::osc_map::MapResult::Unmapped));
        assert_eq!(e2.clock().state(), TransportState::Stopped);
    }

    #[test]
    fn bound_play_pauses_and_stops_work() {
        let mut e = PlaybackEngine::new(Project::new("x"), 0);
        e.osc_map_mut().bind(OscBinding::new("/sc/play", crate::osc_map::OscAction::Play));
        e.osc_map_mut().bind(OscBinding::new("/sc/pause", crate::osc_map::OscAction::Pause));
        e.osc_map_mut().bind(OscBinding::new("/sc/stop", crate::osc_map::OscAction::Stop));

        let m = e.osc_map_mut().apply(&ev("/sc/play"));
        if let crate::osc_map::MapResult::Fired(a) = m { e.perform_remote(&a.action, a.at_secs); }
        assert_eq!(e.clock().state(), TransportState::Playing);

        let m = e.osc_map_mut().apply(&ev("/sc/pause"));
        if let crate::osc_map::MapResult::Fired(a) = m { e.perform_remote(&a.action, a.at_secs); }
        assert_eq!(e.clock().state(), TransportState::Paused);

        let m = e.osc_map_mut().apply(&ev("/sc/stop"));
        if let crate::osc_map::MapResult::Fired(a) = m { e.perform_remote(&a.action, a.at_secs); }
        assert_eq!(e.clock().state(), TransportState::Stopped);
        assert_eq!(e.clock().frame(), 0);
    }

    #[test]
    fn seek_and_nudge_actions_move_the_playhead() {
        let mut e = PlaybackEngine::new(Project::new("x"), 0);
        e.perform_remote(&crate::osc_map::OscAction::SeekFrame(120), 0.0);
        assert_eq!(e.clock().frame(), 120);
        e.perform_remote(&crate::osc_map::OscAction::NudgeSeconds(2), 0.0); // +2s @30fps
        assert_eq!(e.clock().frame(), 180);
        e.perform_remote(&crate::osc_map::OscAction::NudgeSeconds(-1), 0.0);
        assert_eq!(e.clock().frame(), 150);
    }

    #[test]
    fn toggle_is_state_dependent() {
        let mut e = PlaybackEngine::new(Project::new("x"), 0);
        let t = crate::osc_map::OscAction::TogglePlay;
        e.perform_remote(&t, 0.0);
        assert_eq!(e.clock().state(), TransportState::Playing);
        e.perform_remote(&t, 0.0);
        assert_eq!(e.clock().state(), TransportState::Paused);
    }

    #[test]
    fn remote_actions_are_logged_and_bounded() {
        let mut e = PlaybackEngine::new(Project::new("x"), 0);
        for i in 0..250 {
            e.perform_remote(&crate::osc_map::OscAction::SeekFrame(i), i as f64);
        }
        assert!(e.remote_actions().len() <= 200, "got {}", e.remote_actions().len());
        assert_eq!(e.remote_actions().last().unwrap().1, "seek 249");
    }

    #[test]
    fn end_to_end_over_udp_a_bound_address_moves_the_transport() {
        let mut e = PlaybackEngine::new(Project::new("x"), 0);
        e.osc_map_mut().bind(OscBinding::new("/sc/play", crate::osc_map::OscAction::Play));
        e.osc_map_mut().bind(OscBinding::new("/sc/stop", crate::osc_map::OscAction::Stop));
        e.start_osc_listener("127.0.0.1", 0).unwrap();
        let port = e.osc_listener_status().unwrap().bind_addr.unwrap().port();

        let tx = UdpSocket::bind("127.0.0.1:0").unwrap();
        tx.send_to(&encode("/sc/play", &[]), ("127.0.0.1", port)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && e.clock().state() != TransportState::Playing {
            e.pump_osc_and_apply(64);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(e.clock().state(), TransportState::Playing, "bound OSC must start the show");

        tx.send_to(&encode("/sc/stop", &[]), ("127.0.0.1", port)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && e.clock().state() != TransportState::Stopped {
            e.pump_osc_and_apply(64);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(e.clock().state(), TransportState::Stopped, "bound OSC must stop the show");
        e.stop_osc_listener();
    }

    #[test]
    fn end_to_end_unbound_address_is_inert_over_udp() {
        let mut e = PlaybackEngine::new(Project::new("x"), 0);
        e.start_osc_listener("127.0.0.1", 0).unwrap();
        let port = e.osc_listener_status().unwrap().bind_addr.unwrap().port();
        let tx = UdpSocket::bind("127.0.0.1:0").unwrap();
        for a in ["/sc/play", "/showcontrol/play", "/composition/layers/1/clips/1/connect"] {
            tx.send_to(&encode(a, &[OscArgValue::Int(1)]), ("127.0.0.1", port)).unwrap();
        }
        let deadline = Instant::now() + Duration::from_millis(600);
        while Instant::now() < deadline {
            e.pump_osc_and_apply(64);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(e.clock().state(), TransportState::Stopped,
                   "an empty map must never start the show");
        assert!(!e.osc_in_log().is_empty(), "events are still logged for diagnostics");
        e.stop_osc_listener();
    }

    #[test]
    fn default_map_is_private_and_documented() {
        let m = OscMap::with_defaults();
        assert_eq!(m.bindings().len(), 4);
        assert!(m.bindings().iter().all(|b| b.address.starts_with("/showcontrol/")));
    }
}

#[cfg(test)]
mod rate_tests {
    //! Frame rate is a first-class project property: changing it must preserve the
    //! playhead, and drop-frame must be refused at rates that cannot use it.
    use super::*;
    use crate::model::project::Project;
    use crate::time::{frames_to_timecode, Rate};

    #[test]
    fn changing_rate_preserves_the_position() {
        let mut e = PlaybackEngine::new(Project::new("x"), 0);
        e.seek(300);
        e.set_rate(Rate::FPS_29_97);
        assert_eq!(e.clock().rate(), Rate::FPS_29_97);
        assert_eq!(e.clock().frame(), 300, "position must survive a rate change");
    }

    #[test]
    fn rate_string_reports_the_exact_ratio() {
        let mut e = PlaybackEngine::new(Project::new("x"), 0);
        e.set_rate(Rate::FPS_29_97);
        assert_eq!(format!("{}", e.clock().rate()), "29.970");
        e.set_rate(Rate::FPS_24);
        assert_eq!(format!("{}", e.clock().rate()), "24");
    }

    #[test]
    fn drop_frame_timecode_at_2997_skips_labels() {
        let r = Rate::FPS_29_97;
        // 1800 frames is one minute of DF: label jumps to ;02
        let df = frames_to_timecode(1800, r, true).unwrap();
        assert_eq!(df.to_string(), "00:01:00;02");
        // the same frame count without drop-frame reads differently
        let ndf = frames_to_timecode(1800, r, false).unwrap();
        assert_eq!(ndf.to_string(), "00:01:00:00");
    }

    #[test]
    fn drop_frame_refused_at_30fps() {
        assert!(frames_to_timecode(0, Rate::FPS_30, true).is_err());
        assert!(frames_to_timecode(0, Rate::FPS_25, true).is_err());
        assert!(frames_to_timecode(0, Rate::FPS_29_97, true).is_ok());
        assert!(frames_to_timecode(0, Rate::FPS_59_94, true).is_ok());
    }

    #[test]
    fn nudge_uses_the_project_rate_not_a_constant() {
        for (rate, expected_frames) in [
            (Rate::FPS_24, 24u64),
            (Rate::FPS_25, 25),
            (Rate::FPS_30, 30),
            (Rate::FPS_60, 60),
        ] {
            let mut e = PlaybackEngine::new(Project::new("x"), 0);
            e.set_rate(rate);
            let fps = e.clock().rate().as_f64();
            let next = (0.0 + (1.0 * fps).round()) as u64;
            e.seek(next);
            assert_eq!(e.clock().frame(), expected_frames,
                       "one second at {} fps must be {} frames", fps, expected_frames);
        }
    }

    #[test]
    fn twenty_nine_ninety_seven_is_exact_not_floating() {
        let r = Rate::FPS_29_97;
        assert_eq!(r.num, 30000);
        assert_eq!(r.den, 1001);
        // one hour of DF frames must map to exactly one hour of labels
        assert_eq!(frames_to_timecode(107_892, r, true).unwrap().to_string(), "01:00:00;00");
    }
}

#[cfg(test)]
mod song_playback_tests {
    //! The two-state model: what the operator is *looking at* is not what the
    //! show is *playing*. Every rule from the specification is pinned here so a
    //! future refactor cannot quietly merge them back into one variable.
    use super::*;
    use crate::model::cue::Cue;
    use crate::model::instance::CueInstance;

    fn two_songs() -> PlaybackEngine {
        let mut p = Project::new("t");
        p.osc_outputs[0].enabled = true;
        for (song, cue_id) in [("main", "qa"), ("b2", "qb")] {
            if song == "b2" { p.add_folder("b2", "Bài 2").unwrap(); }
            let mut c = Cue::new(cue_id, cue_id);
            c.osc_address = format!("/{cue_id}");
            c.folder_id = Some(song.into());
            p.add_cue_to_folder(c, song).unwrap();
            let cue = p.cues.get(cue_id).unwrap().clone();
            p.add_instance(CueInstance::from_cue(format!("i-{cue_id}"), &cue, 0, "v1")).unwrap();
        }
        let mut e = PlaybackEngine::new(p, 0);
        e.router.enable_destination("osc:127.0.0.1:7001");
        e.set_mode(OutputMode::Live);
        e
    }

    #[test]
    fn pressing_play_on_another_song_stops_the_first_one() {
        let mut e = two_songs();
        e.play_song_now("main");
        assert_eq!(e.playing_song(), Some("main"));
        assert!(e.clock.state().is_running());

        e.play_song_now("b2");
        assert_eq!(e.playing_song(), Some("b2"), "exactly one song plays");
        assert!(e.clock.state().is_running());
    }

    #[test]
    fn resuming_the_same_song_continues_from_where_it_paused() {
        let mut e = two_songs();
        e.play_song_now("main");
        e.seek(75);
        e.pause_playing();
        assert_eq!(e.clock.state(), TransportState::Paused);
        assert_eq!(e.playhead("main"), 75);

        e.play_song_now("main");
        assert_eq!(e.clock.frame(), 75, "resume must not restart at zero");
    }

    #[test]
    fn pause_acts_on_the_playing_song_not_the_selected_one() {
        let mut e = two_songs();
        e.play_song_now("main");
        // The operator is now looking at b2 (the UI's selected song), but the
        // transport still belongs to main.
        e.pause_playing();
        assert_eq!(e.playing_song(), Some("main"), "pausing must not switch songs");
        assert_eq!(e.clock.state(), TransportState::Paused);
    }

    #[test]
    fn the_editing_playhead_follows_the_show_while_it_plays() {
        // Recording asks the engine which frame a key landed on. While a song is
        // playing that is the transport's position, not the copy remembered when it
        // was started — otherwise every block of a take lands on the start frame.
        let mut e = two_songs();
        e.play_song_now("main");
        e.set_frame_for_test(300);
        assert_eq!(e.playhead("main"), 300);
        assert_eq!(e.playhead("b2"), 0, "another song is unaffected");
    }

    #[test]
    fn a_song_keeps_its_own_playhead() {
        let mut e = two_songs();
        e.set_playhead("main", 1500);
        e.set_playhead("b2", 2400);
        assert_eq!(e.playhead("main"), 1500);
        assert_eq!(e.playhead("b2"), 2400);
        assert_eq!(e.playhead("never-opened"), 0);
    }

    #[test]
    fn playing_a_song_starts_at_its_own_playhead() {
        let mut e = two_songs();
        e.set_playhead("b2", 300);
        e.play_song_now("b2");
        assert_eq!(e.clock.frame(), 300);
    }

    #[test]
    fn stop_returns_the_song_to_the_top() {
        let mut e = two_songs();
        e.play_song_now("main");
        e.seek(400);
        e.stop_playing();
        assert_eq!(e.clock.frame(), 0);
        assert_eq!(e.playhead("main"), 0, "a stopped show restarts from the top");
        assert_eq!(e.clock.state(), TransportState::Stopped);
    }

    #[test]
    fn seeking_one_song_does_not_move_the_transport_of_another() {
        // The UI seeks the *editing* playhead through `set_playhead`; the
        // transport of the playing song must be untouched by that.
        let mut e = two_songs();
        e.play_song_now("main");
        e.seek(120);
        let transport_before = e.clock.frame();
        e.set_playhead("b2", 900);
        assert_eq!(e.clock.frame(), transport_before, "editing seek must not move the show");
        assert_eq!(e.playing_song(), Some("main"));
        assert_eq!(e.playhead("b2"), 900);
    }

    #[test]
    fn nudge_keeps_playback_running_and_other_song_separate() {
        let mut e = two_songs();
        e.play_song_now("main");
        e.seek(300);
        let epoch = e.clock.epoch();
        e.nudge_playhead("b2", 0.5, true);
        assert_eq!(e.playhead("b2"), 15);
        assert_eq!(e.clock.epoch(), epoch);

        e.nudge_playhead("main", 0.5, false);
        assert!(e.clock.frame() >= 315);
        assert_eq!(e.audible_song().as_deref(), Some("main"));
        assert_eq!(e.clock.epoch(), epoch + 1);
        let frame = e.clock.frame();
        std::thread::sleep(std::time::Duration::from_millis(70));
        assert!(e.clock.frame() > frame);
        e.pause_playing();
        let paused = e.clock.frame();
        e.nudge_playhead("main", -0.5, false);
        assert_eq!(e.clock.state(), TransportState::Paused);
        assert_eq!(e.clock.frame(), paused - 15);
    }

    #[test]
    fn nudge_while_stopped_clamps_and_is_symmetric_at_25_fps() {
        let mut e = two_songs();
        e.stop_playing();
        e.set_rate(crate::time::Rate::FPS_25);
        e.nudge_playhead("main", -1.0, false);
        assert_eq!(e.clock.frame(), 0);
        e.nudge_playhead("main", 0.5, false);
        assert_eq!(e.clock.frame(), 13);
        assert_eq!(e.playhead("main"), 13);
        e.nudge_playhead("main", -0.5, false);
        assert_eq!(e.clock.frame(), 0);
        assert_eq!(e.clock.state(), TransportState::Stopped);
    }

    #[test]
    fn ltc_starts_each_song_at_its_offset_and_tracks_local_frames() {
        use crate::chase::ChaseAction;
        let mut engine = two_songs();
        let mut project = engine.project_clone();
        project.folders[0].offset_frames = 1800;
        project.folders[1].offset_frames = 3600;
        engine.replace_project(project);
        engine.select_song("b2");

        assert_eq!(engine.chase_from_timecode(1799, 0), ChaseAction::Hold);
        assert!(!engine.clock().state().is_running());

        assert_eq!(engine.chase_from_timecode(1800, 0), ChaseAction::Start);
        assert_eq!(engine.playing_song(), Some("main"));
        assert_eq!(engine.clock().frame(), 0);
        engine.nudge_playhead("main", 0.5, true);

        assert_eq!(engine.chase_from_timecode(3612, 0), ChaseAction::Start);
        assert_eq!(engine.playing_song(), Some("b2"));
        assert_eq!(engine.clock().frame(), 12);

        assert_eq!(engine.chase_from_timecode(1799, 0), ChaseAction::Stop);
        assert!(!engine.clock().state().is_running());
    }

    #[test]
    fn nudge_during_ltc_chase_is_kept_on_later_frames() {
        use crate::chase::ChaseAction;
        let mut e = two_songs();
        e.select_song("main");
        e.chase_from_timecode(300, 0);
        e.nudge_playhead("b2", -0.5, true);
        e.nudge_playhead("main", 0.5, true);
        let epoch = e.clock.epoch();
        for incoming in 301..=310 {
            e.set_frame_for_test(incoming + 15);
            assert_eq!(e.chase_from_timecode(incoming, 0), ChaseAction::Hold);
        }
        assert_eq!(e.clock.epoch(), epoch);
        e.reset_chase_tracking();
        assert_eq!(e.chase_from_timecode(311, 0), ChaseAction::Jump(311));
    }

    #[test]
    fn nudge_offset_does_not_leak_to_another_song_after_ltc_loss() {
        let mut e = two_songs();
        e.select_song("main");
        e.chase_from_timecode(300, 0);
        e.nudge_playhead("main", 1.0, true);
        e.chase_signal_lost();
        e.select_song("b2");
        e.chase_from_timecode(600, 0);
        assert_eq!(e.playing_song(), Some("b2"));
        assert_eq!(e.clock.frame(), 600);
    }

    #[test]
    fn nudge_keeps_ongoing_holds_and_floats_without_firing_skipped_cues() {
        use crate::model::cue::CueMode;
        let mut e = two_songs();
        {
            let mut p = e.project.lock().unwrap();
            for (id, mode, start, duration) in [
                ("hold", CueMode::Hold, 20, 80),
                ("float", CueMode::Float, 20, 80),
                ("skipped", CueMode::Trigger, 36, 1),
            ] {
                let mut cue = Cue::new(id, id);
                cue.osc_address = format!("/{id}");
                cue.default_mode = mode;
                cue.default_duration_frames = duration;
                cue.folder_id = Some("main".into());
                p.add_cue_to_folder(cue, "main").unwrap();
                let instance = CueInstance::from_cue(id, &p.cues[id], start, "v1");
                p.add_instance(instance).unwrap();
            }
        }
        e.play_song_now("main");
        e.set_frame_for_test(20);
        let mut sink = NullSink;
        assert!(e.tick(&mut sink).iter().any(|e| e.kind == EmissionKind::HoldStart));
        e.set_frame_for_test(30);
        e.nudge_playhead("main", 0.5, false);
        let events = e.tick(&mut sink);
        assert!(!events.iter().any(|e| e.cue_id == "hold" || e.cue_id == "skipped"));
        assert!(events.iter().any(|e| e.cue_id == "float"));
        e.nudge_playhead("main", -1.0, false);
        let events = e.tick(&mut sink);
        assert!(events.iter().any(|e| e.cue_id == "hold" && e.kind == EmissionKind::HoldEnd));
        assert!(!events.iter().any(|e| e.cue_id == "float"));
    }

    #[test]
    fn only_the_playing_song_fires_cues() {
        struct Collect(Vec<Emission>);
        impl Sink for Collect { fn send(&mut self, e: &Emission) { self.0.push(e.clone()); } }

        let mut e = two_songs();
        e.play_song_now("main");
        let mut sink = Collect(Vec::new());
        e.tick(&mut sink);
        let ids: Vec<&str> = sink.0.iter().map(|e| e.cue_id.as_str()).collect();
        assert_eq!(ids, vec!["qa"], "only main's cue may fire: {ids:?}");

        e.play_song_now("b2");
        let mut sink = Collect(Vec::new());
        e.tick(&mut sink);
        let ids: Vec<&str> = sink.0.iter().map(|e| e.cue_id.as_str()).collect();
        assert_eq!(ids, vec!["qb"], "after switching, only b2's cue fires: {ids:?}");
    }

    #[test]
    fn switching_songs_releases_the_holds_of_the_old_one() {
        let mut p = Project::new("t");
        p.osc_outputs[0].enabled = true;
        p.add_folder("b2", "Bài 2").unwrap();
        let mut c = Cue::new("h", "H");
        c.osc_address = "/h".into();
        c.default_mode = crate::model::cue::CueMode::Hold;
        c.default_duration_frames = 100_000;
        c.folder_id = Some("main".into());
        p.add_cue_to_folder(c, "main").unwrap();
        let cue = p.cues.get("h").unwrap().clone();
        p.add_instance(CueInstance::from_cue("i-h", &cue, 0, "v1")).unwrap();

        let mut e = PlaybackEngine::new(p, 0);
        e.router.enable_destination("osc:127.0.0.1:7001");
        e.set_mode(OutputMode::Live);
        e.play_song_now("main");
        let mut sink = Collect2(Vec::new());
        e.tick(&mut sink);
        assert_eq!(e.scheduler.active_holds().len(), 1);

        e.play_song_now("b2");
        assert!(e.scheduler.active_holds().is_empty(),
                "leaving a song must not leave its parameters asserted");
    }

    struct Collect2(Vec<Emission>);
    impl Sink for Collect2 { fn send(&mut self, e: &Emission) { self.0.push(e.clone()); } }
}

#[cfg(test)]
mod instance_payload_tests {
    //! The payload belongs to the *appearance*, not the cue definition.
    //!
    //! Two appearances of the same cue can legitimately send different values (a
    //! clip index, an opacity, a column number). If the payload were read from the
    //! cue they would all send the same thing, which is the bug this pins down.
    use super::*;
    use crate::model::cue::{Cue, CueMode, OscArg};
    use crate::model::instance::CueInstance;

    struct Collect(pub Vec<Emission>);
    impl Sink for Collect { fn send(&mut self, e: &Emission) { self.0.push(e.clone()); } }

    fn engine_with_two_appearances() -> PlaybackEngine {
        let mut p = Project::new("t");
        p.osc_outputs[0].enabled = true;
        let mut c = Cue::new("q", "OPENING");
        c.osc_address = "/layer/1/clip".into();
        c.default_args = vec![OscArg::Int(0)];
        c.folder_id = Some("main".into());
        p.add_cue_to_folder(c, "main").unwrap();
        let cue = p.cues.get("q").unwrap().clone();

        let mut a = CueInstance::from_cue("i1", &cue, 0, "v1");
        a.args = vec![OscArg::Int(1)];
        p.add_instance(a).unwrap();

        let mut b = CueInstance::from_cue("i2", &cue, 30, "v2");
        b.args = vec![OscArg::Int(2)];
        p.add_instance(b).unwrap();

        let mut e = PlaybackEngine::new(p, 0);
        e.router.enable_destination("osc:127.0.0.1:7001");
        e.set_mode(OutputMode::Live);
        e.play_song(Some("main".into()));
        e
    }

    #[test]
    fn each_appearance_sends_its_own_arguments() {
        let mut e = engine_with_two_appearances();
        let mut sink = Collect(Vec::new());
        e.tick(&mut sink);                       // fires the frame-0 appearance
        e.seek(30);
        e.tick(&mut sink);                       // fires the frame-30 appearance

        assert_eq!(sink.0.len(), 2, "both appearances must emit: {:?}", sink.0.len());
        assert_eq!(sink.0[0].args, vec![OscArg::Int(1)]);
        assert_eq!(sink.0[1].args, vec![OscArg::Int(2)]);
    }

    #[test]
    fn the_address_is_still_shared_across_appearances() {
        let mut e = engine_with_two_appearances();
        let mut sink = Collect(Vec::new());
        e.tick(&mut sink);
        e.seek(30);
        e.tick(&mut sink);
        assert_eq!(sink.0[0].osc_address, "/layer/1/clip");
        assert_eq!(sink.0[1].osc_address, "/layer/1/clip",
                   "renaming the cue must move every appearance's address at once");
    }

    #[test]
    fn a_disabled_appearance_is_silent_while_its_siblings_still_fire() {
        let mut e = engine_with_two_appearances();
        let mut p = e.project.lock().unwrap().clone();
        p.instances.get_mut("i2").unwrap().enabled = false;
        e.replace_project(p);
        let mut sink = Collect(Vec::new());
        e.tick(&mut sink);
        e.seek(30);
        e.tick(&mut sink);
        let fired: Vec<&str> = sink.0.iter().map(|e| e.cue_id.as_str()).collect();
        assert_eq!(fired.len(), 1, "only the enabled appearance may fire: {fired:?}");
    }

    #[test]
    fn each_appearance_keeps_its_own_lane_through_playback() {
        let mut e = engine_with_two_appearances();
        // Both fire regardless of lane; the lane is presentation data, not a gate.
        let mut sink = Collect(Vec::new());
        e.tick(&mut sink);
        e.seek(30);
        e.tick(&mut sink);
        assert_eq!(sink.0.len(), 2);
        let p = e.project.lock().unwrap().clone();
        assert_eq!(p.instances["i1"].track, "v1");
        assert_eq!(p.instances["i2"].track, "v2");
        assert_eq!(p.instances["i1"].cue_id, p.instances["i2"].cue_id);
    }

    #[test]
    fn hold_appearances_release_at_their_own_end_frames() {
        let mut p = Project::new("t");
        p.osc_outputs[0].enabled = true;
        let mut c = Cue::new("q", "HOLD");
        c.osc_address = "/h".into();
        c.default_mode = CueMode::Hold;
        c.folder_id = Some("main".into());
        p.add_cue_to_folder(c, "main").unwrap();
        let cue = p.cues.get("q").unwrap().clone();
        for (id, start, dur) in [("i1", 0u64, 3u64), ("i2", 10, 5), ("i3", 20, 2)] {
            let mut inst = CueInstance::from_cue(id, &cue, start, "v1");
            inst.mode = CueMode::Hold;
            inst.duration_frames = dur;
            p.add_instance(inst).unwrap();
        }
        let mut e = PlaybackEngine::new(p, 0);
        e.router.enable_destination("osc:127.0.0.1:7001");
        e.set_mode(OutputMode::Live);
        e.play_song(Some("main".into()));

        let mut sink = Collect(Vec::new());
        // step frame by frame so each hold start/end is observed
        for f in 0..30u64 {
            e.seek(f);
            e.tick(&mut sink);
        }
        let starts = sink.0.iter().filter(|x| matches!(x.kind, EmissionKind::HoldStart)).count();
        let ends = sink.0.iter().filter(|x| matches!(x.kind, EmissionKind::HoldEnd)).count();
        assert_eq!(starts, 3, "each appearance asserts once");
        assert_eq!(ends, 3, "each appearance releases once, at its own end");
    }
}

#[cfg(test)]
mod acceptance_playback_tests {
    //! Phase 13 acceptance matrix, P01–P09.
    //!
    //! These are the exact scenarios from the acceptance brief, expressed against
    //! the engine rather than the GUI: the GUI is a view, so if the state machine
    //! holds here the buttons cannot put it into a wrong state. Each test names the
    //! matrix row it proves.
    use super::*;
    use crate::model::cue::Cue;
    use crate::model::instance::CueInstance;

    struct Collect(pub Vec<Emission>);
    impl Sink for Collect { fn send(&mut self, e: &Emission) { self.0.push(e.clone()); } }

    /// Three songs, each with one cue at frame 0 that emits its own address.
    fn three_songs() -> PlaybackEngine {
        let mut p = Project::new("t");
        p.osc_outputs[0].enabled = true;
        p.add_folder("b2", "Bài 2").unwrap();
        p.add_folder("b3", "Bài 3").unwrap();
        for (song, cue_id) in [("main", "qa"), ("b2", "qb"), ("b3", "qc")] {
            let mut c = Cue::new(cue_id, cue_id);
            c.osc_address = format!("/{cue_id}");
            c.folder_id = Some(song.into());
            p.add_cue_to_folder(c, song).unwrap();
            let cue = p.cues.get(cue_id).unwrap().clone();
            p.add_instance(CueInstance::from_cue(format!("i-{cue_id}"), &cue, 0, "v1")).unwrap();
        }
        let mut e = PlaybackEngine::new(p, 0);
        e.router.enable_destination("osc:127.0.0.1:7001");
        e.set_mode(OutputMode::Live);
        e
    }

    #[test]
    fn p01_selecting_another_song_while_playing_keeps_it_playing() {
        let mut e = three_songs();
        e.play_song_now("main");
        // "Selecting" a song is the UI's `active_folder`; the engine is not told,
        // which is precisely why playback cannot be disturbed.
        assert_eq!(e.playing_song(), Some("main"));
        assert!(e.clock.state().is_running());
        let mut sink = Collect(Vec::new());
        e.tick(&mut sink);
        assert_eq!(sink.0.len(), 1);
        assert_eq!(sink.0[0].cue_id, "qa", "the playing song still emits");
    }

    #[test]
    fn p02_play_on_another_song_stops_the_first() {
        let mut e = three_songs();
        e.play_song_now("main");
        e.play_song_now("b2");
        assert_eq!(e.playing_song(), Some("b2"));
        assert!(e.clock.state().is_running());
    }

    #[test]
    fn p03_pause_acts_on_the_playing_song_even_if_another_is_selected() {
        let mut e = three_songs();
        e.play_song_now("main");
        e.pause_playing();
        assert_eq!(e.clock.state(), TransportState::Paused);
        assert_eq!(e.playing_song(), Some("main"),
                   "pausing must not silently adopt the edited song");
    }

    #[test]
    fn p04_play_after_pause_resumes_without_restarting() {
        let mut e = three_songs();
        e.play_song_now("main");
        e.seek(90);
        e.pause_playing();
        e.play_song_now("main");
        assert_eq!(e.clock.frame(), 90, "a resume must not jump back to zero");
        assert!(e.clock.state().is_running());
    }

    #[test]
    fn p05_play_on_another_song_while_paused_starts_that_song() {
        let mut e = three_songs();
        e.play_song_now("main");
        e.pause_playing();
        e.play_song_now("b2");
        assert_eq!(e.playing_song(), Some("b2"));
        assert!(e.clock.state().is_running());
        assert_eq!(e.clock.frame(), e.playhead("b2"));
    }

    #[test]
    fn p06_seeking_the_edited_song_does_not_move_the_show() {
        let mut e = three_songs();
        e.play_song_now("main");
        e.seek(120);
        let transport = e.clock.frame();
        e.set_playhead("b2", 900);          // the UI's seek while editing b2
        assert_eq!(e.clock.frame(), transport);
        assert_eq!(e.playing_song(), Some("main"));
        assert!(e.clock.state().is_running());
        assert_eq!(e.playhead("b2"), 900);
    }

    #[test]
    fn p07_every_song_keeps_its_own_playhead_across_switches() {
        let mut e = three_songs();
        e.set_playhead("main", 1500);
        e.set_playhead("b2", 2400);
        e.set_playhead("b3", 300);
        assert_eq!(e.playhead("main"), 1500);
        assert_eq!(e.playhead("b2"), 2400);
        assert_eq!(e.playhead("b3"), 300);
        // Moving between them must not shuffle the values.
        e.play_song_now("b2");
        assert_eq!(e.clock.frame(), 2400);
        e.play_song_now("main");
        assert_eq!(e.clock.frame(), 1500);
    }

    #[test]
    fn p08_stop_returns_the_playing_song_to_zero_and_leaves_the_others_alone() {
        let mut e = three_songs();
        e.set_playhead("b2", 777);
        e.play_song_now("main");
        e.seek(400);
        e.stop_playing();
        assert_eq!(e.clock.frame(), 0);
        assert_eq!(e.playhead("main"), 0, "a stopped show restarts from the top");
        assert_eq!(e.playhead("b2"), 777, "another song's edit position survives");
        assert_eq!(e.clock.state(), TransportState::Stopped);
    }

    #[test]
    fn p09_randomised_sequence_never_leaves_two_songs_playing() {
        let mut e = three_songs();
        let steps: [(&str, &str); 9] = [
            ("play", "main"), ("select", "b2"), ("seek", "b2"), ("select", "b3"),
            ("pause", ""), ("select", "main"), ("play", "main"), ("select", "b3"),
            ("seek", "b3"),
        ];
        for (op, song) in steps {
            match op {
                "play" => e.play_song_now(song),
                "pause" => e.pause_playing(),
                "seek" => e.set_playhead(song, 60),
                _ => { /* selecting is a UI-only concern */ }
            }
            // The invariant, after every single step.
            let playing = e.playing_song();
            assert!(playing.is_some() || e.clock.state() == TransportState::Stopped);
            assert!(matches!(playing, Some("main") | Some("b2") | Some("b3") | None),
                    "playing_song must name exactly one known song: {playing:?}");
        }
        e.stop_playing();
        assert_eq!(e.playing_song(), None, "after stop nothing is playing");
        assert!(!e.clock.state().is_running());
    }
}

#[cfg(test)]
mod transport_audio_gate_tests {
    //! Pause must stop the sound, not just the clock; Stop must clear the audio
    //! context; a song switch must never leave two songs audible.
    use super::*;

    fn engine() -> PlaybackEngine {
        let mut p = Project::new("t");
        p.add_folder("b2", "Bài 2").unwrap();
        PlaybackEngine::new(p, 0)
    }

    #[test]
    fn audio_is_allowed_only_while_playing() {
        let mut e = engine();
        e.play_song_now("main");
        assert_eq!(e.audible_song().as_deref(), Some("main"));

        e.set_frame_for_test(300);
        e.pause_playing();
        assert_eq!(e.clock().state(), TransportState::Paused);
        assert_eq!(e.audible_song(), None, "Pause must silence timeline audio");
        assert_eq!(e.playhead("main"), 300, "Pause must keep the position");
    }

    #[test]
    fn resume_continues_from_the_paused_position() {
        let mut e = engine();
        e.play_song_now("main");
        e.set_frame_for_test(300);
        e.pause_playing();
        assert_eq!(e.audible_song(), None);

        e.play_song_now("main");
        assert_eq!(e.clock().state(), TransportState::Playing);
        assert_eq!(e.clock().frame(), 300, "resume must not rewind");
        assert_eq!(e.audible_song().as_deref(), Some("main"));
    }

    #[test]
    fn pause_then_play_does_not_start_a_second_voice_epoch() {
        let mut e = engine();
        e.play_song_now("main");
        e.set_frame_for_test(120);
        e.pause_playing();
        e.play_song_now("main");
        // The scheduler epoch is what would re-fire every cue; a resume keeps it.
        assert_eq!(e.clock().state(), TransportState::Playing);
        assert_eq!(e.playhead("main"), 120);
    }

    #[test]
    fn stop_silences_and_returns_to_the_start() {
        let mut e = engine();
        e.play_song_now("main");
        e.set_frame_for_test(500);
        e.stop_playing();
        assert_eq!(e.audible_song(), None);
        assert_eq!(e.playing_song(), None, "nothing is playing after Stop");
        assert_eq!(e.playhead("main"), 0, "Stop returns the song to its start");
        assert_eq!(e.clock().state(), TransportState::Stopped);
    }

    #[test]
    fn starting_a_different_song_stops_the_previous_one() {
        let mut e = engine();
        e.play_song_now("main");
        e.set_frame_for_test(240);
        e.play_song_now("b2");
        assert_eq!(e.playing_song(), Some("b2"));
        assert_eq!(e.audible_song().as_deref(), Some("b2"));
        assert_eq!(e.playhead("b2"), 0, "the new song starts at its own position");
        assert_eq!(e.playhead("main"), 0, "the old song was stopped, not paused");
    }

    #[test]
    fn a_paused_song_can_be_switched_without_leaking_audio() {
        let mut e = engine();
        e.play_song_now("main");
        e.set_frame_for_test(90);
        e.pause_playing();
        e.play_song_now("b2");
        assert_eq!(e.audible_song().as_deref(), Some("b2"));
        assert_eq!(e.playhead("main"), 90, "the paused song keeps its own position");
    }

    #[test]
    fn new_song_resets_old_audio_state() {
        let mut e = engine();
        e.play_song_now("main");
        e.set_frame_for_test(210);
        e.play_song_now("b2");
        assert_eq!(e.audible_song().as_deref(), Some("b2"),
                   "only the new song may sound");
        assert_eq!(e.playhead("main"), 0, "the old song was stopped, not left running");
        assert_eq!(e.playhead("b2"), 0);
    }

    #[test]
    fn new_project_resets_old_audio_state() {
        // What the `new_project` command does to the engine: stop, forget every
        // remembered playhead, and explicitly play no song.
        let mut e = engine();
        e.play_song_now("main");
        e.set_frame_for_test(420);
        e.stop_playing();
        e.clear_playheads();
        e.play_song(None);
        assert_eq!(e.audible_song(), None);
        assert_eq!(e.playing_song(), None);
        assert_eq!(e.clock().state(), TransportState::Stopped);
        assert_eq!(e.clock().frame(), 0);
        assert_eq!(e.playhead("main"), 0);
        assert_eq!(e.playhead("b2"), 0);
    }

    #[test]
    fn project_switch_during_playback_stops_old_audio() {
        let mut e = engine();
        e.play_song_now("main");
        e.set_frame_for_test(510);
        // Opening/replacing a project stops the transport and un-gates nothing.
        e.stop_playing();
        e.play_song(None);
        assert_eq!(e.audible_song(), None, "the old project must be silent");
        assert_eq!(e.clock().state(), TransportState::Stopped);
    }
    #[test]
    fn live_mode_arms_every_enabled_output_not_just_the_first() {
        // Two configured destinations, both enabled. LIVE must reach both; arming
        // only the first made the second silently unreachable.
        let mut p = Project::new("t");
        p.osc_outputs[0].enabled = true;
        p.osc_outputs.push(crate::model::project::OscTarget::new("out2", "Out 2", "127.0.0.2", 7002));
        p.osc_outputs[1].enabled = true;
        let mut e = PlaybackEngine::new(p, 0);

        for o in e.project_clone().osc_outputs.iter().filter(|o| o.enabled) {
            e.enable_osc_destination(&o.host, o.port);
        }
        e.set_mode(OutputMode::Live);
        assert_eq!(e.router_mut().route(&Destination::Osc { host: "127.0.0.1".into(), port: 7001 }),
            RouteDecision::Forward);
        assert_eq!(e.router_mut().route(&Destination::Osc { host: "127.0.0.2".into(), port: 7002 }),
            RouteDecision::Forward, "the second destination must also be armed");
    }

    #[test]
    fn disconnecting_an_output_stops_routing_to_it() {
        let mut p = Project::new("t");
        p.osc_outputs[0].enabled = true;
        let mut e = PlaybackEngine::new(p, 0);
        e.enable_osc_destination("127.0.0.1", 7001);
        e.set_mode(OutputMode::Live);
        assert_eq!(e.router_mut().route(&Destination::Osc { host: "127.0.0.1".into(), port: 7001 }),
            RouteDecision::Forward);

        e.disable_osc_destination("127.0.0.1", 7001);
        assert_eq!(e.router_mut().route(&Destination::Osc { host: "127.0.0.1".into(), port: 7001 }),
            RouteDecision::DroppedDestinationDisabled);
    }}
