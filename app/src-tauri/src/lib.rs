//! Tauri shell. Contains NO timing logic: it translates commands into core
//! intents and reads snapshots back. The core owns time.

mod audio_follow;
mod bpm;
mod autosave;
mod buffered_audio;
mod convert;
mod document_images;
mod resolume_capture;
mod session_files;

#[cfg(target_os = "macos")]
mod audio_mac;

use std::net::UdpSocket;
use std::sync::{Arc, Mutex};

use tauri::{Emitter, Manager};
use showcore::engine::{Emission, EmissionKind, PlaybackEngine, Sink};
use showcore::model::cue::{Cue, CueMode, OscArg, Protocol};
use showcore::audio::bridge::{AudioBridge, MixerHandle as _};
use showcore::audio::peak::PeakPyramid;
use showcore::audio::source::AudioSource as _;
use showcore::model::project::{MediaRef, Project};
use showcore::router::OutputMode;
use showcore::time::frames_to_timecode;
use tauri::State;

/// Performs real OSC output. The engine only calls this after the router has
/// decided Forward, so SAFE mode never reaches here.
struct OscSink {
    log: Arc<Mutex<Vec<(f64, String)>>>,
    t0: std::time::Instant,
    /// reused socket: opening one per message is wasteful and was a real
    /// per-emission cost in the first version of this sink.
    sock: UdpSocket,
}

impl OscSink {
    fn new(log: Arc<Mutex<Vec<(f64, String)>>>) -> Self {
        OscSink {
            log,
            t0: std::time::Instant::now(),
            sock: UdpSocket::bind("0.0.0.0:0").expect("bind osc sink"),
        }
    }
}

impl Sink for OscSink {
    fn send(&mut self, e: &Emission) { let _ = self.deliver(e); }

    fn deliver(&mut self, e: &Emission) -> Option<bool> {
        let args: Vec<rosc::OscType> = e.args.iter().map(|a| match a {
            OscArg::Int(i) => rosc::OscType::Int(*i),
            OscArg::Float(f) => rosc::OscType::Float(*f),
            OscArg::Str(s) => rosc::OscType::String(s.clone()),
            OscArg::Bool(b) => rosc::OscType::Bool(*b),
        }).collect();
        let pkt = rosc::OscPacket::Message(rosc::OscMessage {
            addr: e.osc_address.clone(),
            args,
        });
        let result = rosc::encoder::encode(&pkt).map_err(|error| error.to_string())
            .and_then(|bytes| self.sock.send_to(&bytes, (e.host.as_str(), e.port))
                .map_err(|error| error.to_string()));
        let kind = match e.kind {
            EmissionKind::Trigger => "trigger",
            EmissionKind::HoldStart => "hold",
            EmissionKind::HoldEnd => "release",
        };
        if let Ok(mut log) = self.log.lock() {
            let label = match &result {
                Ok(_) => format!("{kind} {}", e.osc_address),
                Err(error) => format!("OSC send error {}:{} {}: {error}", e.host, e.port, e.osc_address),
            };
            log.push((self.t0.elapsed().as_secs_f64(), label));
            if log.len() > 500 { log.drain(0..100); }
        }
        Some(result.is_ok())
    }
}

#[derive(Default)]
struct PendingOsc(Vec<Emission>);

impl Sink for PendingOsc {
    fn send(&mut self, emission: &Emission) { self.0.push(emission.clone()); }

    fn deliver(&mut self, emission: &Emission) -> Option<bool> {
        self.send(emission);
        None
    }
}

pub struct AppState {
    audio_lifecycle: Mutex<()>,
    ltc_lifecycle: Arc<Mutex<()>>,
    save_operation: Mutex<()>,
    pub inner: Arc<Mutex<Inner>>,
    pub sink_log: Arc<Mutex<Vec<(f64, String)>>>,
    t0: std::time::Instant,
}

pub struct Inner {
    pub engine: PlaybackEngine,
    pub project: Project,
    /// Where the project package lives (set by save/load/open).
    pub package: Option<std::path::PathBuf>,
    saved_hash: Option<String>,
    session: Option<session_files::SessionFiles>,
    /// Changes when the document or its media bindings change.
    media_revision: u64,
    /// Timeline clipboard. Lives here, not in the UI, so it survives re-renders
    /// and so a paste is an ordinary document edit covered by undo.
    pub clipboard: showcore::edit::Clipboard,
    /// Running LTC capture, if the operator started one.
    pub ltc_capture: Option<showcore::ltc_capture::LtcCapture>,
    /// True when incoming timecode is allowed to drive the transport.
    pub chase_enabled: bool,
    end_music: bool,
    auto_next: bool,
    fx_stop: bpm::StopState,
    advance_count: u64,
    last_ltc_sequence: Option<u64>,
    /// Monotonic document revision; the UI refetches the cue list when it changes.
    pub revision: u64,
    /// Undo/redo with gesture coalescing.
    pub history: showcore::history::History,
    /// True when the project has unsaved edits.
    pub dirty: bool,
    /// Present once audible playback has been started.
    pub audio_bridge: Option<showcore::audio::bridge::AudioBridge>,
    buffered_audio_enabled: bool,
    audio_worker: Option<buffered_audio::Worker>,
    preview_media_id: Option<String>,
    /// Output device the operator picked, by name. `None` means the system
    /// default. Kept on the shell rather than in the document: which soundcard
    /// this machine has is not a property of the show.
    pub audio_device: Option<String>,
    /// Shared mixer the device callback pulls from. Kept here so clips can be
    /// added at any time without tearing down the audio stream.
    pub mixer_handle: showcore::audio::bridge::SharedMixer,
    /// Song currently published to the mixer. The tick thread used to republish it
    /// every 2 ms, taking the mixer lock 500 times a second for a value that almost
    /// never changed — a steady source of contention with the audio callback.
    pub audible_published: Option<Option<String>>,
    /// Wall time the last `sync_timeline_audio` held the mixer lock, in µs.
    pub last_sync_us: f64,
    /// The one armed OSC learn, if any.
    pub learn: showcore::learn::OscLearn,
    /// Wall-clock origin for learn windows.
    ///
    /// The window is 200 ms of *real time*; the transport clock is not a clock when
    /// the show is stopped, so feeding it to the learn state machine left an armed
    /// window open forever while editing — the exact state that lets the next
    /// connect rebind a cue.
    pub learn_epoch: std::time::Instant,
    /// Resolume's composition map, re-read at most every few seconds.
    pub resolume: Option<(std::time::Instant, showcore::resolume_map::CompositionMap)>,
    /// What keys Resolume already has mapped, read from its own shortcut files.
    pub shortcuts: Option<showcore::resolume_shortcuts::ShortcutMap>,
    live_styles: resolume_capture::LiveStyles,
    mode_learn: Option<resolume_capture::ModeLearn>,
    mode_learn_status: Option<resolume_capture::ModeLearnStatus>,
    /// What Resolume last said each clip was doing. Written on the tick thread as
    /// inbound OSC is drained, read by the learn machine and the press classifier.
    pub clip_states: showcore::clip_state::ClipStateTable,
    /// Presses waiting for their post-release window before they are classified.
    pub presses: showcore::press_classify::PressQueue,
    /// Why the last learn attempt refused to bind, for the MIDI REC status line.
    pub last_bind_reject: Option<String>,
    /// Monotonic origin shared by inbound OSC and MIDI timestamps.
    pub io_epoch: std::time::Instant,
    /// A key held down whose press has been recorded but whose clip state has not
    /// been read yet: the cue, the blocks it created, and when it went down.
    pub open_presses: std::collections::HashMap<
        showcore::model::MidiControlKey, (String, Vec<String>, f64)>,
    capture_echoes: showcore::midi_record::CaptureEchoes,
    pending_opacity: std::collections::VecDeque<resolume_capture::PendingOpacity>,
    opacity_takes: std::collections::HashMap<String, resolume_capture::OpacityTake>,
    effect_buttons: showcore::resolume_shortcuts::EffectButtons,
}

impl Inner {
    fn recovery_scratch(&self) -> std::path::PathBuf {
        self.session.as_ref().map(session_files::SessionFiles::scratch)
            .unwrap_or_else(unsaved_autosave_dir)
    }

    fn is_scratch(&self, path: &std::path::Path) -> bool {
        path == self.recovery_scratch() || path == unsaved_autosave_dir()
            || path == legacy_unsaved_media_dir()
    }

    /// A monotonic frame for learn windows, independent of the transport.
    fn learn_frame(&self) -> u64 {
        let rate = self.project.rate.nominal().max(1) as f64;
        (self.learn_epoch.elapsed().as_secs_f64() * rate) as u64
    }

    /// Rebuild the learn machine for the current project's thresholds.
    fn reset_learn(&mut self) {
        self.learn = showcore::learn::OscLearn::new(self.project.midi.settings());
        self.learn_epoch = std::time::Instant::now();
        self.live_styles = Default::default();
        self.mode_learn = None;
        self.mode_learn_status = None;
        self.capture_echoes.clear();
        self.pending_opacity.clear();
        self.opacity_takes.clear();
    }

    /// Milliseconds since the shared I/O origin. Inbound OSC and MIDI both stamp
    /// their events on their own clocks, and the clip-state table and the press
    /// classifier must compare them, so everything is normalised through here.
    fn now_secs(&self) -> f64 { self.io_epoch.elapsed().as_secs_f64() }

    /// Resolume's clip table, re-reading the `.avc` only when it could have
    /// changed. A show keeps this on a hot path (every learn and every inbound
    /// connect), so it must not stat and parse on every call.
    fn resolume_map(&mut self, force: bool) -> &showcore::resolume_map::CompositionMap {
        let now = std::time::Instant::now();
        match &mut self.resolume {
            Some((at, map)) if !force && at.elapsed() > std::time::Duration::from_secs(2) => {
                map.refresh();
                *at = now;
                self.shortcuts = None;
            }
            Some(_) if !force => {}
            _ => {
                self.resolume = Some((now, showcore::resolume_map::load(None)));
                self.shortcuts = None;
            }
        }
        &self.resolume.as_ref().unwrap().1
    }

    fn shortcut_map(&mut self) -> Option<&showcore::resolume_shortcuts::ShortcutMap> {
        if self.shortcuts.is_none() {
            let map = &self.resolume.as_ref()?.1;
            let root = map.settings_root.as_deref()?;
            self.shortcuts = Some(showcore::resolume_shortcuts::load_active(
                root, map.midi_preset.as_deref(),
            ));
        }
        self.shortcuts.as_ref()
    }

    /// Publish a document mutation that happened outside `edit()`.
    ///
    /// Recording and learning are performance data: they are not undoable, so they
    /// must not push a snapshot — but they still have to reach the scheduler, the
    /// dirty flag and the UI.
    fn touch_performance(&mut self) {
        self.project.revision = self.project.revision.wrapping_add(1);
        self.revision = self.revision.wrapping_add(1);
        self.dirty = true;
        let snap = self.project.clone();
        self.engine.replace_project(snap);
    }

    fn finish_midi_faders(&mut self) {
        if resolume_capture::flush_opacity(self, f64::INFINITY) { self.touch_performance(); }
        self.opacity_takes.clear();
        let song = self.project.active_folder_id.clone();
        let mut touched = false;
        for gesture in self.engine.finish_midi_faders() {
            if matches!(showcore::midi_record::apply(&mut self.project, &song, &gesture), Ok(Some(_))) {
                touched = true;
            }
        }
        if touched { self.touch_performance(); }
    }


}

impl AppState {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> { self.inner.lock().unwrap() }
}

impl Inner {
    fn can_auto_next(&self) -> bool {
        self.end_music && !self.chase_enabled && self.engine.mode() == OutputMode::Live
    }

    fn tick_playback(&mut self, sink: &mut impl Sink) {
        if self.end_music && !self.chase_enabled {
            if let Some(song) = self.engine.playing_song() {
                let end = self.project.clips.values()
                    .filter(|clip| clip.is_audio() && clip.duration_frames > 0
                        && clip.folder_id.as_deref() == Some(song))
                    .map(|clip| clip.end_frame())
                    .max();
                if let Some(frame) = end.filter(|end| self.engine.clock().frame() >= *end) {
                    // A paused seek or a late toggle must never advance the set list.
                    let next = if self.auto_next && self.can_auto_next() && self.engine.clock().state().is_running() {
                        self.project.folders.windows(2).find(|pair| pair[0].id == song)
                            .map(|pair| pair[1].id.clone())
                    } else { None };
                    self.engine.finish_playing_at(frame, sink);
                    if let Some(target) = next {
                        // Detach the scheduler before resetting the clock. Only Play
                        // may arm the next song, including its frame-zero triggers.
                        self.engine.prepare_next_song(&target);
                        self.select_viewed_song(&target);
                        self.advance_count = self.advance_count.wrapping_add(1);
                    }
                    self.set_audible_now();
                    return;
                }
            }
        }
        self.engine.tick(sink);
    }

    fn nudge_active_playhead(&mut self, seconds: f64) -> bool {
        let selected = self.project.active_folder_id.clone();
        let epoch = self.engine.clock().epoch();
        self.engine.nudge_playhead(&selected, seconds, self.chase_enabled);
        let moved_transport = self.engine.clock().epoch() != epoch;
        if moved_transport { self.publish_audio_position(); }
        moved_transport
    }

    fn publish_audio_position(&self) {
        let clock = self.engine.clock();
        if let Some(worker) = &self.audio_worker {
            worker.clock(clock.epoch(), showcore::audio::buffered::ClockPosition {
                frame: self.engine.clock_position_for_audio(),
                rate: clock.rate(),
                playing: clock.state().is_running(),
                trim_ppm: clock.rate_trim_ppm(),
                published_at: std::time::Instant::now(),
            }, self.engine.audible_song());
        } else if let Some(bridge) = &self.audio_bridge {
            bridge.publish_transport(self.engine.clock_position_for_audio(), clock.rate());
        }
    }

    fn sync_project_rate(&mut self) {
        let rate = self.project.rate;
        if self.engine.clock().rate() != rate {
            self.engine.set_rate(rate);
        }
        self.publish_audio_position();
    }

    fn stop_transport(&mut self) {
        let song = self.engine.playing_song().map(str::to_owned);
        self.engine.stop_playing();
        self.engine.clear_own_sends();
        self.reset_timeline_audio();
        if let Some(song) = song { self.drop_timeline_voices_for(&song); }
    }

    fn set_ltc_drive(&mut self, enabled: bool) {
        if self.chase_enabled || enabled {
            if let Some(song) = self.engine.playing_song().map(str::to_owned) {
                let frame = self.engine.playhead(&song);
                self.stop_transport();
                self.engine.set_playhead(&song, frame);
            }
        }
        if enabled { self.auto_next = false; }
        self.chase_enabled = enabled;
        self.last_ltc_sequence = None;
        self.engine.reset_chase_tracking();
    }

    fn select_viewed_song(&mut self, id: &str) {
        if self.project.active_folder_id == id { return; }
        self.finish_midi_faders();
        self.mode_learn = None;
        self.mode_learn_status = None;
        self.learn.disarm();
        self.engine.select_song(id);
        self.project.active_folder_id = id.to_owned();
        self.revision = self.revision.wrapping_add(1);
    }

    /// The show clock is song-relative. Convert it to the SMPTE label shown in
    /// the toolbar using the running song, or the viewed one while stopped.
    fn transport_timecode(&self, frame: u64) -> String {
        let song = self.engine.playing_song().unwrap_or(&self.project.active_folder_id);
        let absolute = frame.saturating_add(self.project.song_offset(song));
        frames_to_timecode(absolute, self.project.rate, self.project.drop_frame)
            .map_or_else(|_| "00:00:00:00".into(), |tc| tc.to_string())
    }

    fn publish_transport_start(&mut self) {
        self.stop_library_preview();
        self.engine.clear_own_sends();
        self.sync_timeline_audio();
        self.set_audible_now();
    }

    /// Make the mixer's timeline voices match the document.
    ///
    /// A voice copies a clip's window when it is created. That copy is what made a
    /// moved clip keep sounding at its old position: the drawing followed the
    /// model, the decoder did not. Reconciling after every edit keeps the two in
    /// step, drops voices whose clip is gone and collapses duplicates.
    fn sync_timeline_audio(&mut self) {
        // Without a device there are no voices to keep in step; the first
        // `audio_start` builds them from the document.
        if self.audio_bridge.is_none() { return; }
        // Only the song the transport owns may keep voices. Holding every song's
        // decoders let a newly created song inherit the previous one's state;
        // while stopped/paused-to-stop there is no playback context, so no
        // timeline voice survives an edit.
        let windows = match self.engine.playing_song() {
            Some(song) => showcore::audio::schedule::windows_for_song(&self.project, song),
            None => Vec::new(),
        };
        let media: std::collections::HashMap<String, showcore::model::MediaRef> =
            self.project.media.iter().map(|m| (m.id.clone(), m.clone())).collect();
        let pkg = self.package.clone();
        if let Some(worker) = &self.audio_worker {
            worker.timeline(buffered_audio::Timeline { windows, media, package: pkg });
            return;
        }
        // Plan under the lock (cheap, read-only), then open decoders OUTSIDE it.
        //
        // Opening a file allocates, primes a compressed stream and touches the
        // filesystem: doing that while holding the mixer lock is exactly what made
        // the audio callback drop blocks during an edit. The audio thread only
        // waits for the tiny apply below.
        let plan = {
            let mixer = self.mixer_handle.inner_mut();
            showcore::audio::schedule::plan(&mixer, &windows)
        };
        let sources: Vec<Option<Box<dyn showcore::audio::AudioSource>>> = plan
            .additions
            .iter()
            .map(|w| {
                let media = media.get(&w.media_id)?;
                let pkg = pkg.as_ref()?;
                let real = showcore::media::resolve(pkg, media)?;
                match showcore::audio::decode::FileSource::open(&real) {
                    Ok(src) => Some(Box::new(src) as Box<dyn showcore::audio::AudioSource>),
                    Err(_) => None,
                }
            })
            .collect();
        let lock_start = std::time::Instant::now();
        {
            let mut mixer = self.mixer_handle.inner_mut();
            showcore::audio::schedule::apply(&mut mixer, &plan, sources);
        }
        self.last_sync_us = lock_start.elapsed().as_secs_f64() * 1e6;
    }

    /// Silence timeline audio and invalidate every voice position.
    ///
    /// Used when the document itself is replaced (new song, new project, load):
    /// the previous context's audio must not be resumed from a stale cursor.
    fn reset_timeline_audio(&mut self) {
        if let Some(worker) = &self.audio_worker {
            worker.reset_timeline();
            self.publish_audio_position();
            return;
        }
        let mut m = self.mixer_handle.inner_mut();
        m.set_audible_song(None);
        for v in m.voices_mut().iter_mut().filter(|v| !v.is_preview()) {
            v.rendered_frames = 0.0;
            v.src_cursor = f64::NAN;
            v.hist_frames = 0;
            v.stream_pos = 0;
        }
    }

    /// Drop every timeline voice that belongs to `song`.
    ///
    /// Creating a new song is a new world: the previous song's decoders must not
    /// stay in the scheduler, even muted. They are rebuilt by `sync_timeline_audio`
    /// when that song is played again. Preview voices are unaffected.
    fn drop_timeline_voices_for(&mut self, song: &str) {
        if self.audio_worker.is_some() { return; }
        self.mixer_handle.inner_mut().voices_mut().retain(|v| {
            v.is_preview() || v.folder.as_deref() != Some(song)
        });
    }

    /// Point the mixer at the song that is allowed to sound, right now.
    ///
    /// Both the tick thread and the transport commands call this, so it publishes
    /// only when the value actually changed: taking the mixer lock every 2 ms for
    /// an unchanged song was competing with the audio callback for no reason.
    fn set_audible_now(&mut self) {
        if self.audio_worker.is_some() {
            self.publish_audio_position();
            return;
        }
        let audible = self.engine.audible_song();
        if self.audible_published.as_ref() == Some(&audible) { return; }
        self.mixer_handle.inner_mut().set_audible_song(audible.clone());
        self.audible_published = Some(audible);
    }

    fn clear_audio_context(&mut self) {
        self.preview_media_id = None;
        if let Some(worker) = &self.audio_worker {
            worker.clear();
            self.publish_audio_position();
        } else {
            let mut mixer = self.mixer_handle.inner_mut();
            mixer.clear();
            mixer.set_audible_song(None);
        }
        self.audible_published = None;
    }

    fn stop_library_preview(&mut self) {
        if self.preview_media_id.take().is_none() { return; }
        if let Some(worker) = &self.audio_worker {
            worker.preview(buffered_audio::Preview::Stop);
        } else {
            self.mixer_handle.inner_mut().clear_preview();
        }
    }
}

/// True when a `connect 1` (or float 1.0) arrived on a clip or column address.
fn connect_arg_one(ev: &showcore::osc_in::OscEvent) -> Option<i32> {
    let a = ev.address.trim();
    if !a.starts_with("/composition/") || !a.ends_with("/connect") { return None; }
    match ev.args.first()? {
        showcore::osc_in::OscArgValue::Int(v) if *v == 1 => Some(1),
        showcore::osc_in::OscArgValue::Float(v) if (*v - 1.0).abs() < 0.005 => Some(1),
        _ => None,
    }
}

/// Apply whatever the learn machine decided. Returns true when the document
/// changed.
///
/// Both the tick thread and the UI poll can close a window (`tick`), so the
/// decision is applied here rather than inside the OSC loop: a bind that only
/// happened to close on a poll must still reach the cue.
fn apply_learn_result(g: &mut Inner, result: showcore::learn::LearnResult) -> bool {
    match result {
        showcore::learn::LearnResult::Bound { cue_id, address, args, confidence } => {
            g.last_bind_reject = None;
            let Ok(ids) = g.project.set_cue_osc_address(&cue_id, &address) else { return false };
            let nominal = g.project.rate.nominal().max(1) as f64;
            let clip = showcore::resolume_map::clip_for_address(&g.resolume_map(false).clips, &address).cloned();
            for id in ids {
                let Some(cue) = g.project.cues.get_mut(&id) else { continue };
                cue.default_args = args.clone();
                cue.bind_confidence = Some(confidence.as_str().to_string());
                if let Some(clip) = &clip {
                    cue.clip_name = Some(clip.name.clone());
                    if clip.duration_secs > 0.0 {
                        cue.video_length_frames = Some((clip.duration_secs * nominal).round() as u64);
                        cue.length_source = showcore::model::LengthSource::Resolume;
                    }
                }
            }
            // The echo that taught this address may already have conjured a
            // stand-alone cue for it (`cue_for_inbound_connect`). That cue exists
            // only because the address was not yet known to belong to a key, so it
            // is a duplicate of this one, not a second binding: drop it.
            g.project.drop_auto_cue_for_address(&cue_id, &address);
            resolume_capture::fill_saved_clip(g, &cue_id, &address);
            true
        }
        showcore::learn::LearnResult::Ambiguous { candidates, .. } => {
            g.last_bind_reject = Some(format!(
                "có {candidates} clip cùng lúc, hãy bấm riêng clip này"));
            false
        }
        showcore::learn::LearnResult::Idle => false,
    }
}

/// The integer value of a `/connected` message, when this event is one.
fn connected_value(ev: &showcore::osc_in::OscEvent) -> i32 {
    if !ev.address.trim().ends_with("/connected") { return -1; }
    match ev.args.first() {
        Some(showcore::osc_in::OscArgValue::Int(v)) => *v,
        Some(showcore::osc_in::OscArgValue::Float(v)) => v.round() as i32,
        _ => -1,
    }
}

/// The layer number of a `/layers/N/clear` message.
fn clear_layer_of(ev: &showcore::osc_in::OscEvent) -> Option<u32> {
    let a = ev.address.trim();
    let rest = a.strip_prefix("/composition/layers/")?;
    let mut parts = rest.split('/');
    let layer: u32 = parts.next()?.parse().ok()?;
    if parts.next()? != "clear" { return None; }
    let pressed = match ev.args.first() {
        Some(showcore::osc_in::OscArgValue::Int(v)) => *v == 1,
        Some(showcore::osc_in::OscArgValue::Float(v)) => (*v - 1.0).abs() < 0.005,
        _ => false,
    };
    if pressed { Some(layer) } else { None }
}

/// The cue that owns a recorded block.
fn cue_of_block(project: &Project, block_id: &str) -> String {
    project.instances.get(block_id).map(|i| i.cue_id.clone()).unwrap_or_default()
}

/// Faders and wheels are continuous; keys and program changes are not.
fn keys_is_continuous(key: &showcore::model::MidiControlKey) -> bool {
    matches!(
        key.kind,
        showcore::model::MidiControlKind::ControlChange
            | showcore::model::MidiControlKind::PitchBend
    )
}

/// The master tick loop. This is the ONLY place the scheduler advances.
/// It runs on a dedicated thread so playback is independent of the UI event
/// loop: minimising or hiding the window cannot stall the show.
fn ltc_position(frame: &showcore::ltc::LtcFrame, rate: showcore::time::Rate) -> Option<u64> {
    showcore::time::timecode_to_frames(showcore::time::Timecode {
        hours: frame.hours,
        minutes: frame.minutes,
        seconds: frame.seconds,
        frames: frame.frames,
        drop_frame: frame.drop_frame,
    }, rate).ok()
}

fn update_ltc_chase(
    engine: &mut PlaybackEngine,
    capture: Option<&showcore::ltc_input::LtcState>,
    rate: showcore::time::Rate,
    last_sequence: &mut Option<u64>,
) -> (bool, Option<showcore::chase::ChaseAction>) {
    let latest = capture.and_then(|state| state.latest_fresh(500));
    match latest {
        Some((sequence, _)) if *last_sequence == Some(sequence) => (true, None),
        Some((sequence, frame)) => {
            let Some(position) = ltc_position(&frame, rate) else { return (false, None) };
            *last_sequence = Some(sequence);
            (true, Some(engine.chase_from_timecode(position, 0)))
        }
        None => {
            *last_sequence = None;
            (false, engine.chase_signal_lost())
        }
    }
}

fn midi_capture_frame(engine: &PlaybackEngine, song: &str, received: Option<std::time::Instant>) -> u64 {
    match received {
        Some(at) if engine.playing_song() == Some(song) => engine.clock().frame_at(at),
        _ => engine.playhead(song),
    }
}

fn with_autosave_snapshot<T, Job>(
    state: &Mutex<T>,
    snapshot: impl FnOnce(&T) -> Option<Job>,
    submit: impl FnOnce(Job),
) -> bool {
    let job = {
        let Ok(state) = state.lock() else { return false };
        snapshot(&state)
    };
    let Some(job) = job else { return false };
    submit(job);
    true
}

fn spawn_tick_thread(
    inner: Arc<Mutex<Inner>>,
    log: Arc<Mutex<Vec<(f64, String)>>>,
    app: tauri::AppHandle,
    autosave: autosave::AutosaveWorker,
) {
    std::thread::Builder::new()
        .name("show-tick".into())
        .spawn(move || {
            let mut sink = OscSink::new(log);
            let mut last_autosave = std::time::Instant::now();
            let audio_follow = app.state::<audio_follow::Sessions>();
            let mut last_audio_follow = last_autosave;
            loop {
                let mut pending = PendingOsc::default();
                let mut ltc_lost = false;
                {
                    let mut g = inner.lock().unwrap();
                    // Only advance the show while actually playing; a paused or
                    // stopped transport must not consume scheduler passes.
                    // Inbound OSC. Drained once, then inspected twice: the host
                    // needs the raw messages (to learn an address, to create a cue
                    // for a clip heard for the first time) and the engine needs
                    // them for the binding map and AUTO TRIGGER.
                    // Learn windows are wall time; the transport may be stopped.
                    let now = g.now_secs();
                    resolume_capture::poll_learn_clip(&mut g, &sink.sock, now);
                    let mut osc_events = g.engine.pump_osc_events(64);
                    // Record OSC reports after capturing MIDI from this same tick.
                    let mut connect_reports = Vec::new();
                    if !osc_events.is_empty() {
                        let mut touched = false;
                        // Clip states first: the learn machine and the classifier
                        // both read this table, and a state that arrived in this
                        // very batch is evidence for a press in the same batch.
                        for ev in &osc_events {
                            touched |= resolume_capture::receive_style(&mut g, ev);
                            let received = g.engine.osc_received_at(ev)
                                .map(|at| at.saturating_duration_since(g.io_epoch).as_secs_f64())
                                .unwrap_or(now);
                            if !g.clip_states.push_connected(ev.address.trim(), connected_value(ev), received) {
                                if clear_layer_of(ev).is_some() {
                                    g.clip_states.push_clear(ev.address.trim(), received);
                                }
                            }
                        }
                        g.clip_states.prune(now);
                        // Replies to our metadata polls are status, not show commands.
                        osc_events.retain(|ev| !g.live_styles.is_poll_reply(ev, now));
                        for ev in &osc_events {
                            // Our own traffic, coming back. Resolume echoes every
                            // command it receives, and while recording that echo
                            // looked exactly like the operator clicking the clip:
                            // a playing cue added one block per pass, so the
                            // timeline grew by itself (3, 4, 5 …) with nobody
                            // touching the controller. One send explains one echo.
                            if g.engine.is_own_echo(ev.address.trim()) { continue; }
                            // Learn: does this message belong to the armed cue?
                            let states = g.clip_states.clone();
                            let received = g.engine.osc_received_at(ev)
                                .map(|at| at.saturating_duration_since(g.io_epoch).as_secs_f64())
                                .unwrap_or(now);
                            let result = g.learn.feed(showcore::learn::LearnInput::Osc {
                                event: ev, at_secs: received,
                            }, &states);
                            if apply_learn_result(&mut g, result) { touched = true; }

                            // The first time a connect address is heard, it becomes
                            // a real cue in the song's list. Deduped by address, so
                            // an echo adds nothing.
                            //
                            // Not while a key is learning: the address belongs to
                            // the cue being taught, and creating a second cue for it
                            // would leave the operator with a duplicate the moment
                            // the bind lands.
                            if g.learn.armed_cue().is_some() { continue; }
                            if showcore::resolume_shortcuts::EffectControl::from_address(&ev.address).is_some() { continue; }
                            // A command the operator pressed — clearing a layer,
                            // disconnecting everything — is a stage action worth a
                            // cue even though it is not a clip.
                            if showcore::model::project::is_command_address(ev.address.trim()) {
                                let song = g.project.active_folder_id.clone();
                                let address = ev.address.trim().to_string();
                                if let Some(id) = resolume_capture::command_cue(&mut g.project, &song, ev) {
                                    // A key press already recorded this take on its own
                                    // cue; Resolume's report of the same press is not a
                                    // second one.
                                    if g.engine.midi_recording() {
                                        connect_reports.push((id, address, g.engine.playhead(&song)));
                                    }
                                    touched = true;
                                }
                                // A layer's own `.../connect` is both a command and a
                                // `.../connect` argument 1, so the clip branch below
                                // would record the same action a second time.
                                continue;
                            }
                            if connect_arg_one(ev).is_some() {
                                let address = ev.address.trim();
                                let song = g.project.active_folder_id.clone();
                                let known = g.project.cue_for_address_in(&song, address).is_some();
                                if let Some(id) = g.project.cue_for_inbound_connect(&song, address, None) {
                                    let filled = resolume_capture::fill_saved_clip(&mut g, &id, address);
                                    if g.engine.midi_recording() {
                                        connect_reports.push((id, address.to_owned(), g.engine.playhead(&song)));
                                    }
                                    touched |= !known || filled;
                                }
                            }
                        }
                        // AUTO TRIGGER and the binding map still see every message.
                        let was_playing = g.engine.clock().state() == showcore::TransportState::Playing;
                        let epoch = g.engine.clock().epoch();
                        g.engine.apply_osc_events(&osc_events);
                        if g.engine.clock().state() == showcore::TransportState::Playing
                            && (!was_playing || g.engine.clock().epoch() != epoch)
                        {
                            g.publish_transport_start();
                        }
                        if touched { g.touch_performance(); }
                    }

                    // MIDI capture. Events are drained on the tick thread (never on
                    // the `midir` callback) so the document is only touched here,
                    // under the one lock, and a block lands on the timeline in the
                    // same frame it was played.
                    if g.engine.midi_listener_active() {
                        let frame = g.engine.playhead(&g.project.active_folder_id);
                        let song = g.project.active_folder_id.clone();
                        let evs = g.engine.pump_midi_input(256);
                        let mut touched = false;
                        for ev in &evs {
                            if g.project.song_locked(&song) { continue; }
                            let received = g.engine.midi_received_at(ev);
                            let at_secs = received.map(|at| at.saturating_duration_since(g.io_epoch).as_secs_f64())
                                .unwrap_or(now);
                            let key = ev.key();
                            if resolume_capture::feed_mode_learn(&mut g, &key, ev.on, at_secs) {
                                continue;
                            }
                            // An unbound recorded cue still learns its OSC address.
                            // Recording runs before the arm, because on the very
                            // first press of a key the cue does not exist yet: the
                            // recorder is what creates it, and arming first found
                            // nothing to arm and quietly learned nothing.
                            let mut created: Vec<String> = Vec::new();
                            if g.engine.midi_recording() {
                                let press_frame = midi_capture_frame(&g.engine, &song, received);
                                for gs in g.engine.record_midi_event(ev, press_frame) {
                                    if let Ok(id) = showcore::midi_record::apply(&mut g.project, &song, &gs) {
                                        touched = true;
                                        if let Some(id) = id {
                                            if matches!(gs.phase, showcore::record::GesturePhase::Press
                                                | showcore::record::GesturePhase::Point)
                                            {
                                                let cue_id = cue_of_block(&g.project, &id);
                                                let address = g.project.cues.get(&cue_id)
                                                    .map(|cue| cue.osc_address.clone()).unwrap_or_default();
                                                g.capture_echoes.expect(&address, id.clone(), now);
                                            }
                                            created.push(id);
                                        }
                                    }
                                }
                            }
                            if ev.on && g.mode_learn.is_none() {
                                let unbound = g.project.cue_needing_learn(&song, &key)
                                    .map(|c| c.id.clone());
                                if let Some(id) = unbound {
                                    let kind = if keys_is_continuous(&key) {
                                        showcore::learn::LearnKind::Cc
                                    } else {
                                        showcore::learn::LearnKind::Note
                                    };
                                    g.last_bind_reject = None;
                                    g.learn.arm(&id, Some(key.clone()), kind);
                                }
                            }
                            let states = g.clip_states.clone();
                            let _ = g.learn.feed(showcore::learn::LearnInput::Midi {
                                note_on: ev.on,
                                kind: ev.kind,
                                key: &key,
                                value: ev.value,
                                at_secs,
                            }, &states);
                            if g.engine.midi_recording() {
                                // Remember which cue this press belongs to, so its
                                // release can be classified and, if the mode changes,
                                // only that press's blocks are resized.
                                if !keys_is_continuous(&key) {
                                    if ev.on {
                                        if let Some(id) = created.pop() {
                                            let cue_id = cue_of_block(&g.project, &id);
                                            g.open_presses.insert(
                                                key.clone(), (cue_id, vec![id], at_secs));
                                        }
                                    } else if let Some((cue_id, mut blocks, t_on)) =
                                        g.open_presses.remove(&key)
                                    {
                                        for id in created { blocks.push(id); }
                                        if let Some(cue) = g.project.cues.get(&cue_id) {
                                            if !cue.osc_address.trim().is_empty() {
                                                let base = cue.osc_address.trim()
                                                    .trim_end_matches("/connect").to_string();
                                                let len = cue.video_length_frames
                                                    .map(|f| f as f64 / g.project.rate.nominal().max(1) as f64);
                                                let settings = g.project.midi.settings();
                                                g.presses.push(showcore::press_classify::PendingPress {
                                                    cue_id,
                                                    block_ids: blocks,
                                                    obs: showcore::press_classify::PressObservation {
                                                        base, t_on, t_off: at_secs, video_len_secs: len,
                                                    },
                                                    deadline: 0.0,
                                                }, &settings);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        // A fader that stops moving must still close its block.
                        if g.engine.midi_recording() {
                            let gestures = g.engine.tick_midi_recorder(frame);
                            for gs in gestures {
                                if showcore::midi_record::apply(&mut g.project, &song, &gs).is_ok() {
                                    g.touch_performance();
                                }
                            }
                        }
                        if touched { g.touch_performance(); }
                    }

                    resolume_capture::record_opacity_events(&mut g, &osc_events, now);
                    resolume_capture::record_effect_buttons(&mut g, &osc_events, now);

                    for (cue_id, address, frame) in connect_reports {
                        if g.mode_learn.as_ref().is_some_and(|learn| learn.is_test_clip(&address)) {
                            continue;
                        }
                        resolume_capture::queue_connect(&mut g, &sink.sock, cue_id, address, frame, now);
                    }
                    if resolume_capture::flush_connects(&mut g, now, false) {
                        g.touch_performance();
                    }

                    // Close a learn window that has run out, even when no further
                    // OSC arrives: the decision may already be made from evidence
                    // collected earlier, and leaving it open is what made a press
                    // learn nothing unless the Inspector happened to be polling.
                    {
                        let states = g.clip_states.clone();
                        let result = g.learn.tick(now, &states);
                        let changed = apply_learn_result(&mut g, result);
                        if resolume_capture::settle_mode_learn(&mut g, now) || changed {
                            g.touch_performance();
                        }
                    }

                    // Settle presses whose post-release window has closed. The
                    // queue was filled while draining MIDI, so this sees every
                    // press from this tick too, and nothing sleeps.
                    let settle_settings = g.project.midi.settings();
                    let settle_states = g.clip_states.clone();
                    let settled = g.presses.settle(now, &settle_settings, &settle_states);
                    if !settled.is_empty() {
                        let settings = g.project.midi.settings();
                        let nominal = g.project.rate.nominal().max(1) as u64;
                        let mut touched = false;
                        for settled_press in settled {
                            if g.project.cue_locked(&settled_press.cue_id) { continue; }
                            let class = match settled_press.outcome.class {
                                showcore::press_classify::PressClass::Piano => Some(showcore::CueMode::Hold),
                                showcore::press_classify::PressClass::Trigger => Some(showcore::CueMode::Trigger),
                                showcore::press_classify::PressClass::Unknown => None,
                            };
                            let before = g.project.cues.get(&settled_press.cue_id)
                                .map(|c| c.default_mode);
                            let outcome = showcore::midi_record::apply_observation(
                                &mut g.project, &settled_press.cue_id, class,
                                settings.consistent_observations);
                            if let Some(cue) = g.project.cues.get(&settled_press.cue_id) {
                                let mode = cue.default_mode;
                                let live_correction = cue.mode_source == showcore::model::cue::ModeSource::ResolumeLive
                                    && settled_press.block_ids.iter().any(|id| {
                                        g.project.instances.get(id).is_some_and(|block| block.mode != mode)
                                    });
                                if outcome == showcore::midi_record::ModeOutcome::Changed || live_correction {
                                    let hold = (settled_press.obs.t_off - settled_press.obs.t_on)
                                        * nominal as f64;
                                    showcore::midi_record::resize_press_blocks(
                                        &mut g.project, &settled_press.block_ids, mode,
                                        Some(hold.round() as u64), nominal);
                                    touched = true;
                                }
                            }
                            if before != g.project.cues.get(&settled_press.cue_id).map(|c| c.default_mode) {
                                touched = true;
                            }
                        }
                        if touched { g.touch_performance(); }
                    }
                    // Chase runs BEFORE the playing check: incoming timecode is what
                    // starts the transport in the first place. Nesting this inside
                    // "if playing" made chase dead code from a stopped state.
                    let (can_tick, chase_action) = if g.chase_enabled {
                        let g = &mut *g;
                        let capture = g.ltc_capture.as_ref().map(|cap| cap.state.as_ref());
                        update_ltc_chase(&mut g.engine, capture, g.project.rate, &mut g.last_ltc_sequence)
                    } else {
                        (true, None)
                    };
                    match chase_action {
                        Some(showcore::chase::ChaseAction::Start) => {
                            if let Some(song) = g.engine.playing_song().map(str::to_owned) {
                                g.select_viewed_song(&song);
                            }
                            g.publish_transport_start();
                        }
                        Some(showcore::chase::ChaseAction::Stop) => {
                            g.reset_timeline_audio();
                            ltc_lost = !can_tick;
                        }
                        _ => {}
                    }
                    let at = std::time::Instant::now();
                    if at.duration_since(last_audio_follow) >= std::time::Duration::from_millis(100) {
                        last_audio_follow = at;
                        audio_follow.correct_automatically(&mut g, at);
                    }
                    g.publish_audio_position();
                    if g.audio_worker.is_none() { g.set_audible_now(); }

                    if can_tick && g.engine.clock().state() == showcore::TransportState::Playing
                    {
                        g.tick_playback(&mut pending);
                    }
                    // Manual sends ("Phát ngay", auto-triggered cues) are queued by
                    // commands and inbound OSC because neither owns a sink. Draining
                    // here keeps one router for every path, and runs even while the
                    // transport is stopped, which is what "send now" means.
                    let _ = g.engine.drain_pending_manual(&mut pending);
                    // The previous batch has finished delivery. No new FX may
                    // enter this batch after the stop command disarmed them.
                    if let Some(tx) = g.fx_stop.pending.take() {
                        let _ = tx.send(g.engine.take_stopped_clips());
                    }
                }
                if !pending.0.is_empty() {
                    let results: Vec<_> = pending.0.into_iter().map(|emission| {
                        let sent = sink.deliver(&emission) == Some(true);
                        (emission, sent)
                    }).collect();
                    if let Ok(mut g) = inner.lock() {
                        for (emission, sent) in results { g.engine.record_delivery_result(&emission, sent); }
                    }
                }
                if ltc_lost {
                    let _ = app.emit_to("main", "ltc-lost", "LTC lost");
                }
                // Periodic autosave: every 30 s of wall time, only when there is
                // something to save and the project has unsaved edits. Writing the
                // autosave mirror never touches the user's document.
                {
                    let now = std::time::Instant::now();
                    if now.duration_since(last_autosave) >= std::time::Duration::from_secs(30) {
                        last_autosave = now;
                        if autosave.reserve_periodic()
                            && !with_autosave_snapshot(&inner, |g| g.dirty.then(|| {
                                let package = g.package.clone().unwrap_or_else(|| g.recovery_scratch());
                                autosave.snapshot(package, &g.project, g.saved_hash.as_deref())
                            }), |snapshot| autosave.enqueue_periodic(snapshot))
                        {
                            autosave.release_periodic();
                        }
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        })
        .expect("failed to spawn tick thread");
}

/// Run one document mutation as a single undoable gesture.
///
/// `begin_edit` captures the pre-edit state; `commit` only records it if the
/// document actually changed, so no-op edits do not consume an undo slot.
/// Bump the document revision. Call this from EVERY command that changes the
/// project, otherwise the UI never learns about the change.
fn touch(g: &mut Inner) {
    g.revision = g.revision.wrapping_add(1);
    g.dirty = true;
}

/// Apply a document change, optionally keeping the current gesture open.
///
/// A drag sends one command per animation frame. Without this, every frame pushed
/// its own undo entry, so Ctrl+Z after a trim rewound one pixel at a time. With
/// `commit: false` the first call captures the pre-gesture snapshot and later
/// calls reuse it; the final call (`commit: true`) closes the gesture as one undo.
fn edit_gesture<F>(g: &mut Inner, commit: bool, f: F) -> Result<(), String>
where
    F: FnOnce(&mut Project) -> Result<(), String>,
{
    if commit {
        // Closing call: keep the snapshot the first drag frame captured, so the
        // whole gesture becomes one undo entry.
        let before = g.project.clone();
        g.history.begin_edit(&before);
    } else if !g.history.has_pending() {
        let before = g.project.clone();
        g.history.begin_edit(&before);
    }
    f(&mut g.project)?;

    g.dirty = true;
    g.revision = g.revision.wrapping_add(1);
    let snapshot = g.project.clone();
    g.engine.replace_project(snapshot);
    // Clips are the document's description of what should sound. Reconcile
    // here, once, so every mutation path (move, trim, paste, undo, …) reaches
    // the mixer without each command having to remember.
    g.sync_timeline_audio();
    if commit {
        g.history.commit(&g.project);
    }
    Ok(())
}

fn edit<F>(g: &mut Inner, f: F) -> Result<(), String>
where
    F: FnOnce(&mut Project) -> Result<(), String>,
{
    // An ordinary edit is its own gesture: it must never inherit a snapshot left
    // open by a drag that failed to send its closing command.
    let before = g.project.clone();
    let result = f(&mut g.project);
    if result.is_err() || !g.project.preserves_locks(&before) {
        g.project = before;
        return result.and(Err("Bài đang khóa. Mở khóa bài để chỉnh sửa.".into()));
    }
    g.history.begin_new_edit(&before);
    finish_edit(g);
    Ok(())
}

fn finish_edit(g: &mut Inner) {
    g.dirty = true;
    g.revision = g.revision.wrapping_add(1);
    let snapshot = g.project.clone();
    g.engine.replace_project(snapshot);
    g.sync_timeline_audio();
    g.history.commit(&g.project);
}

fn snapshot_dto(g: &Inner) -> SnapshotDto {
    let snap = g.engine.snapshot();
    let tc = g.transport_timecode(snap.frame);
    let cues = cue_dtos(g);
    SnapshotDto {
        frame: snap.frame,
        state: match snap.state {
            showcore::TransportState::Stopped => "stopped",
            showcore::TransportState::Playing => "playing",
            showcore::TransportState::Paused => "paused",
        },
        epoch: snap.epoch,
        timecode: tc,
        rate: format!("{}", g.project.rate),
        forwarded: snap.forwarded,
        dropped_safe: snap.dropped_safe,
        held: g.engine.active_holds(),
        transport_mode: match g.engine.mode() { OutputMode::Safe => "safe", OutputMode::Live => "live" },
        cues,
        instances: instance_dtos(g),
        clips: clip_dtos(g),
        active_folder: g.project.active_folder_id.clone(),
        playing_song: g.engine.playing_song().map(|s| s.to_string()),
        playhead: g.engine.playhead(&g.project.active_folder_id),
        folders: folder_dtos(g),
        osc_outputs: osc_out_dtos(g),
        midi_lanes: midi_lane_dtos(g),
        midi_captures: midi_capture_dtos(g),
        midi_armed: g.project.midi.ports.clone(),
        midi_recording: g.engine.midi_recording(),
    }
}

/// Cue definitions, ordered by the owning song then by list position.
fn cue_dtos(g: &Inner) -> Vec<CueDto> {
    g.project.cues.values().map(|c| CueDto {
        id: c.id.clone(),
        name: c.display_name(),
        mode: c.default_mode.as_str(),
        osc_address: c.osc_address.clone(),
        args: serde_json::to_value(&c.default_args).unwrap_or(serde_json::Value::Null),
        enabled: c.default_enabled,
        duration_frames: c.default_duration_frames,
        color: c.color.clone(),
        folder_id: c.folder_id.clone(),
        cue_enabled: c.enabled,
        smpte_frame: c.smpte_frame,
        osc_out_ids: c.osc_out_ids.clone(),
        midi_key: c.midi_key.as_ref().map(|k| format!(
            "{} · ch{} · {} {}", k.port, k.channel, k.kind.as_str(), k.number)),
        midi_track: c.midi_track.clone(),
        video_length_frames: c.video_length_frames,
        clip_name: c.clip_name.clone(),
        length_source: match c.length_source {
            showcore::model::LengthSource::Default => "default",
            showcore::model::LengthSource::Resolume => "resolume",
            showcore::model::LengthSource::Manual => "manual",
        },
        piano: c.default_mode == showcore::CueMode::Hold,
        mode_source: c.mode_source.as_str(),
        mode_observations: c.mode_observation.as_ref().map(|o| o.count),
        observed_class: c.mode_observation.as_ref().map(|o| o.class.clone()),
        bind_confidence: c.bind_confidence.clone(),
        recorded_cue: c.midi_key.is_some(),
    }).collect()
}

/// Every cue appearance, flattened. The UI groups these by cue (to show ×N) and
/// by song (to draw the right timeline).
fn instance_dtos(g: &Inner) -> Vec<InstanceDto> {
    let mut list: Vec<InstanceDto> = g.project.instances.values().map(|i| InstanceDto {
        id: i.id.clone(),
        folder_id: i.folder_id.clone(),
        cue_id: i.cue_id.clone(),
        start_frame: i.start_frame,
        duration_frames: i.duration_frames,
        track: i.track.clone(),
        args: serde_json::to_value(&i.args).unwrap_or(serde_json::Value::Null),
        mode: i.mode.as_str(),
        enabled: i.enabled,
        protocol: i.protocol.as_str(),
        hidden: i.hidden,
        color: i.color.clone(),
        original_envelope: i.original_envelope.iter().map(|p| EnvPointDto { at: p.at, value_milli: p.value_milli }).collect(),
        envelope: i.envelope.iter().map(|p| EnvPointDto { at: p.at, value_milli: p.value_milli }).collect(),
        recorded: i.recorded,
    }).collect();
    list.sort_by(|a, b| a.start_frame.cmp(&b.start_frame).then(a.id.cmp(&b.id)));
    list
}

/// Audio appearances. The waveform is fetched separately by media id so this stays
/// cheap to poll.
fn clip_dtos(g: &Inner) -> Vec<ClipDto> {
    let mut list: Vec<ClipDto> = g.project.clips.values().map(|c| ClipDto {
        id: c.id.clone(),
        folder_id: c.folder_id.clone(),
        media_id: c.media_id.clone(),
        track: c.track.clone(),
        start_frame: c.start_frame,
        duration_frames: c.duration_frames,
        source_in_secs: c.source_in_secs,
        gain_db: c.gain_db,
        source_out_secs: c.source_out_secs,
        name: c.media_id.as_ref()
            .and_then(|m| g.project.media.iter().find(|x| &x.id == m))
            .map(|m| m.name.clone())
            .unwrap_or_default(),
        // The whole-file length: the waveform is stored per media, so drawing a
        // trimmed clip needs to know what fraction of the file it covers.
        media_duration_secs: c.media_id.as_ref()
            .and_then(|m| g.project.media.iter().find(|x| &x.id == m))
            .map(|m| m.duration_secs)
            .unwrap_or(0.0),
    }).collect();
    list.sort_by(|a, b| a.start_frame.cmp(&b.start_frame).then(a.id.cmp(&b.id)));
    list
}

fn folder_dtos(g: &Inner) -> Vec<FolderDto> {
    g.project.folders.iter().map(|f| FolderDto {
        edit_locked: f.edit_locked,
        color: f.color.clone(),
        offset_frames: f.timecode_offset(g.project.offset_frames),
        children: f.children.clone(),
        id: f.id.clone(), name: f.name.clone(), cue_count: f.children.len(),
        // Lanes are per song and created at runtime, so the UI must read them
        // rather than assume the default V3/V2/V1/A1/R1 layout.
        tracks: f.tracks.iter().map(|t| TrackDto {
            id: t.id.clone(),
            name: t.name.clone(),
            kind: match t.kind {
                showcore::model::TrackKind::Video => "video",
                showcore::model::TrackKind::Audio => "audio",
                showcore::model::TrackKind::Record => "record",
            },
            locked: t.locked,
        }).collect(),
        osc_in_enabled: f.osc_in_enabled,
        auto_trigger: f.auto_trigger,
    }).collect()
}

/// The OSC outputs a cue may be routed to. Read by the inspector's multi-select.
fn osc_out_dtos(g: &Inner) -> Vec<OscOutDto> {
    let stats = g.engine.osc_stats().clone();
    g.project.osc_outputs.iter().map(|o| {
        let s = stats.get(&o.id).cloned().unwrap_or_default();
        OscOutDto {
            id: o.id.clone(),
            name: o.name.clone(),
            host: o.host.clone(),
            port: o.port,
            enabled: o.enabled,
            sent: s.sent,
            received: s.received,
            ping_ms: s.ping_ms,
            answered: s.answered,
            probed: s.probed,
        }
    }).collect()
}

fn midi_lane_dtos(g: &Inner) -> Vec<MidiLaneDto> {
    g.project.midi_lanes.iter().map(|l| MidiLaneDto {
        id: l.id.clone(),
        folder_id: l.folder_id.clone(),
        track: l.track.clone(),
        label: l.label(),
        kind: l.key.kind.as_str(),
        channel: l.key.channel,
        number: l.key.number,
    }).collect()
}

fn midi_capture_dtos(g: &Inner) -> Vec<MidiCaptureDto> {
    let mut list: Vec<MidiCaptureDto> = g.project.midi_captures.iter().map(|c| MidiCaptureDto {
        id: c.id.clone(),
        lane_id: c.lane_id.clone(),
        folder_id: c.folder_id.clone(),
        start_frame: c.start_frame,
        duration_frames: c.duration_frames,
        value_start: c.value_start,
        value_end: c.value_end,
        channel: c.channel,
        kind: c.kind.as_str(),
    }).collect();
    list.sort_by(|a, b| a.start_frame.cmp(&b.start_frame).then(a.id.cmp(&b.id)));
    list
}

#[derive(serde::Serialize)]
struct SnapshotDto {
    frame: u64,
    state: &'static str,
    epoch: u64,
    timecode: String,
    rate: String,
    forwarded: u64,
    dropped_safe: u64,
    held: usize,
    transport_mode: &'static str,
    cues: Vec<CueDto>,
    instances: Vec<InstanceDto>,
    clips: Vec<ClipDto>,
    active_folder: String,
    /// The song whose cues are being fired, which may differ from `active_folder`.
    playing_song: Option<String>,
    /// Editing position of the active song.
    playhead: u64,
    folders: Vec<FolderDto>,
    /// Destinations with their live counters. Carried by the startup snapshot so
    /// the OSC tab is populated before the first edit; the poll only refetches on
    /// a revision change, so a field missing here stays empty until then.
    osc_outputs: Vec<OscOutDto>,
    midi_lanes: Vec<MidiLaneDto>,
    midi_captures: Vec<MidiCaptureDto>,
    midi_armed: Vec<String>,
    midi_recording: bool,
}

#[derive(serde::Serialize)]
struct InstanceDto {
    id: String,
    folder_id: String,
    cue_id: String,
    start_frame: u64,
    duration_frames: u64,
    track: String,
    args: serde_json::Value,
    mode: &'static str,
    enabled: bool,
    protocol: &'static str,
    /// "Ẩn clip": drawn greyed and hatched, never emits. Per appearance.
    hidden: bool,
    /// Per-block colour override. Absent means "follow the cue".
    #[serde(skip_serializing_if = "Option::is_none")]
    color: Option<String>,
    /// The block's envelope, in thousandths of `0..=1000`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    envelope: Vec<EnvPointDto>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    original_envelope: Vec<EnvPointDto>,
    /// True for a block a MIDI gesture created. Not covered by undo.
    recorded: bool,
}

#[derive(serde::Serialize)]
struct EnvPointDto {
    at: u64,
    value_milli: u16,
}

#[derive(serde::Serialize)]
struct CueDto {
    id: String,
    name: String,
    mode: &'static str,
    osc_address: String,
    args: serde_json::Value,
    enabled: bool,
    duration_frames: u64,
    color: String,
    /// Folder ("Bài") this cue belongs to.
    folder_id: Option<String>,
    /// Cue-level output gate ("Bật cue"). False means no appearance emits.
    cue_enabled: bool,
    /// SMPTE anchor for the cue, in frames, when one is set.
    smpte_frame: Option<u64>,
    /// Selected OSC outputs by id; `null` = legacy "every enabled output".
    osc_out_ids: Option<Vec<String>>,
    /// The MIDI control this cue was recorded from, as `port · ch · kind · number`.
    #[serde(skip_serializing_if = "Option::is_none")]
    midi_key: Option<String>,
    /// The record row (`r{N}`) this cue owns.
    #[serde(skip_serializing_if = "Option::is_none")]
    midi_track: Option<String>,
    /// Clip length from Resolume's composition file, in frames.
    #[serde(skip_serializing_if = "Option::is_none")]
    video_length_frames: Option<u64>,
    /// Clip name from the same file.
    #[serde(skip_serializing_if = "Option::is_none")]
    clip_name: Option<String>,
    /// Where the length came from: `default`, `resolume` or `manual`.
    length_source: &'static str,
    /// Where the mode came from: `default`, `state`, `manual` or `inherit`.
    mode_source: &'static str,
    /// Identical classifications accumulated so far, when a change is pending.
    #[serde(skip_serializing_if = "Option::is_none")]
    mode_observations: Option<u32>,
    /// Which class that run is, when a change is pending.
    #[serde(skip_serializing_if = "Option::is_none")]
    observed_class: Option<String>,
    /// How well the learned address was backed by clip state.
    #[serde(skip_serializing_if = "Option::is_none")]
    bind_confidence: Option<String>,
    /// True when this cue is in Piano mode.
    piano: bool,
    /// True when this cue is a recorded (performance) cue, outside undo.
    recorded_cue: bool,
}

#[derive(serde::Serialize)]
struct ResolumeClipDto {
    layer: u16,
    column: u16,
    name: String,
    duration_secs: f64,
}

#[derive(serde::Serialize)]
struct ResolumeMapDto {
    file: Option<String>,
    clips: Vec<ResolumeClipDto>,
    error: Option<String>,
}

#[derive(serde::Serialize)]
struct OscOutDto {
    id: String,
    name: String,
    host: String,
    port: u16,
    enabled: bool,
    /// Packets sent to this destination since the app started.
    sent: u64,
    /// Datagrams received *from* it, which is what makes the link two-way.
    received: u64,
    /// Round-trip of the last answered ping, milliseconds.
    ping_ms: Option<f64>,
    /// True once it has answered since the last ping was issued.
    answered: bool,
    /// True once "Kiểm tra" has been pressed, whether or not it answered.
    /// Distinguishes "never probed" from "probed, silent", which are different
    /// facts: a media server that only receives will always be silent.
    probed: bool,
}

#[derive(serde::Serialize)]
struct MidiLaneDto {
    id: String,
    folder_id: String,
    /// The `r{N}` row this lane draws on.
    track: String,
    label: String,
    kind: &'static str,
    channel: u8,
    number: u8,
}

#[derive(serde::Serialize)]
struct MidiCaptureDto {
    id: String,
    lane_id: String,
    folder_id: String,
    start_frame: u64,
    duration_frames: u64,
    value_start: u8,
    value_end: u8,
    channel: u8,
    kind: &'static str,
}

#[derive(serde::Serialize)]
struct FolderSwitches {
    id: String,
    osc_in_enabled: bool,
    auto_trigger: bool,
}

#[derive(serde::Serialize)]
struct ClipDto {
    id: String,
    folder_id: Option<String>,
    media_id: Option<String>,
    track: String,
    start_frame: u64,
    duration_frames: u64,
    source_in_secs: f64,
    gain_db: f32,
    source_out_secs: Option<f64>,
    name: String,
    media_duration_secs: f64,
}

#[derive(serde::Serialize)]
struct TrackDto {
    id: String,
    name: String,
    kind: &'static str,
    locked: bool,
}

#[derive(serde::Serialize)]
struct FolderDto {
    edit_locked: bool,
    id: String,
    name: String,
    /// Colour swatch for the folder card.
    color: String,
    /// Timecode offset applied when this folder starts.
    offset_frames: u64,
    /// Cue ids in this folder, in order.
    children: Vec<String>,
    cue_count: usize,
    /// Lanes of this song, in display order.
    tracks: Vec<TrackDto>,
    /// "OSC: TẮT/BẬT" for this song: may incoming messages trigger anything.
    osc_in_enabled: bool,
    /// "AUTO TRIGGER": an inbound address matching a cue fires that cue.
    auto_trigger: bool,
}

/// Lightweight transport snapshot, polled at frame rate.
///
/// The full `snapshot` embeds every cue. At 10 000 cues that is ~1.8 MB of JSON
/// per poll; at 30 Hz it saturated the IPC boundary and pinned the WebKit main
/// thread (measured: 99.9% CPU, with the hot stack in startURLSchemeTask).
/// This command carries only what changes every frame.
#[tauri::command]
fn transport(st: State<AppState>) -> serde_json::Value {
    let g = st.lock();
    let snap = g.engine.snapshot();
    let tc = g.transport_timecode(snap.frame);
    serde_json::json!({
        "frame": snap.frame,
        "state": match snap.state {
            showcore::TransportState::Stopped => "stopped",
            showcore::TransportState::Playing => "playing",
            showcore::TransportState::Paused => "paused",
        },
        "epoch": snap.epoch,
        "timecode": tc,
        "rate": format!("{}", g.project.rate),
        "end_music": g.end_music,
        "auto_next": g.auto_next,
        "auto_fx": g.engine.auto_fx_active(),
        "advance_count": g.advance_count,
        "chase_enabled": g.chase_enabled,
        "active_folder": g.project.active_folder_id,
        "forwarded": snap.forwarded,
        "dropped_safe": snap.dropped_safe,
        "held": g.engine.active_holds(),
        "transport_mode": match g.engine.mode() {
            OutputMode::Safe => "safe", OutputMode::Live => "live" },
        "playing_song": g.engine.playing_song().map(|s| s.to_string()),
        // The editing playhead of the song being viewed. This rides on the fast
        // poll because seeking the viewed song does not touch the document
        // revision, and the timeline must follow a seek immediately.
        "playhead": g.engine.playhead(&g.project.active_folder_id),
        "revision": g.revision,
    })
}

/// The cue list, fetched only when `revision` changes.
#[tauri::command]
fn cues(st: State<AppState>) -> serde_json::Value {
    let g = st.lock();
    serde_json::json!({
        "revision": g.revision,
        "media_revision": g.media_revision,
        "cues": cue_dtos(&g),
        "instances": instance_dtos(&g),
        "clips": clip_dtos(&g),
        "folders": folder_dtos(&g),
        "active_folder": g.project.active_folder_id,
        "playing_song": g.engine.playing_song().map(|s| s.to_string()),
        "playhead": g.engine.playhead(&g.project.active_folder_id),
        "osc_outputs": osc_out_dtos(&g),
        "midi_lanes": midi_lane_dtos(&g),
        "midi_captures": midi_capture_dtos(&g),
        "midi_armed": g.project.midi.ports,
        "midi_recording": g.engine.midi_recording(),
    })
}

#[tauri::command]
fn full_snapshot(st: State<AppState>) -> SnapshotDto {
    let g = st.lock();
    snapshot_dto(&g)
}

/// Play the song the operator is looking at.
///
/// If a different song is already playing it is stopped first, so two never run
/// at once, and this song starts from its own remembered playhead.
#[tauri::command]
fn transport_play(st: State<AppState>) {
    let mut g = st.lock();
    if g.chase_enabled { return; }
    g.engine.play_selected_song();
    g.publish_transport_start();
}

#[tauri::command]
fn set_end_music(st: State<AppState>, enabled: bool) {
    let mut g = st.lock();
    g.end_music = enabled;
    if !enabled { g.auto_next = false; }
}

#[tauri::command]
fn set_auto_next(st: State<AppState>, enabled: bool) {
    let mut g = st.lock();
    g.auto_next = enabled && g.can_auto_next();
}

/// Pause whatever is actually playing, even if another song is selected.
///
/// Pause is not Stop: the clock keeps its position and the voices keep their
/// rendered position, so Play resumes exactly here. Only the audible gate closes,
/// which silences the device immediately instead of letting the last rendered
/// position keep sounding.
#[tauri::command]
fn transport_pause(st: State<AppState>) {
    let mut g = st.lock();
    if g.chase_enabled { return; }
    g.engine.pause_playing();
    g.set_audible_now();
}

#[tauri::command]
fn transport_stop(st: State<AppState>) {
    let mut g = st.lock();
    if !g.chase_enabled { g.stop_transport(); }
}

/// Seek within the song being *edited*.
///
/// While another song is playing this only moves the editing playhead; the
/// running show must not jump. When nothing else is playing there is nothing to
/// protect, so the transport itself moves.
#[tauri::command]
fn transport_seek(st: State<AppState>, frame: u64) {
    let mut g = st.lock();
    let selected = g.project.active_folder_id.clone();
    match g.engine.playing_song().map(|s| s.to_string()) {
        Some(playing) if playing != selected => {
            g.engine.set_playhead(&selected, frame);
        }
        Some(_) if g.chase_enabled => return,
        Some(_) => {
            g.engine.set_playhead(&selected, frame);
            g.engine.seek(frame);
        }
        None => {
            g.engine.set_playhead(&selected, frame);
            g.engine.seek(frame);
        }
    }
    if g.audio_worker.is_some() { g.publish_audio_position(); }
}

#[tauri::command]
fn transport_nudge(st: State<AppState>, seconds: f64) {
    st.lock().nudge_active_playhead(seconds);
}

#[tauri::command]
fn set_output_mode(st: State<AppState>, mode: String) {
    let mut g = st.lock();
    let m = if mode == "live" { OutputMode::Live } else { OutputMode::Safe };
    if m == OutputMode::Safe { g.auto_next = false; g.fx_stop.cancel(); }
    if m == OutputMode::Live { bpm::cancel_bpm(); }
    g.engine.set_mode(m);
    // LIVE must arm *every* enabled destination, not just the first. Arming only
    // `osc_outputs.first()` meant a second configured machine stayed silent while
    // the panel reported it enabled — the router drops unarmed destinations.
    if m == OutputMode::Live {
        // Collected first: the router borrows the engine mutably while the project
        // is borrowed immutably.
        let targets: Vec<(String, u16)> = g.project.osc_outputs.iter()
            .filter(|o| o.enabled)
            .map(|o| (o.host.clone(), o.port))
            .collect();
        for (host, port) in targets {
            g.engine.enable_osc_destination(&host, port);
        }
    }
}

/// Name given to every cue created from the UI. The operator renames them; the
/// old numbered names produced two "Cue 12"s whenever a document was reopened.
const CUE_DEFAULT_NAME: &str = "Cue mới";

/// A random fixed-width token for generated ids.
///
/// Ids are opaque keys — nothing parses them — so a random token removes the whole
/// class of "the counter restarted and minted an id the document already owned".
/// `RandomState` is seeded from the OS, so two runs cannot repeat a sequence.
fn fresh_token() -> String {
    use std::hash::{BuildHasher, Hasher};
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(nanos);
    h.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    h.write_u32(std::process::id());
    format!("{:012x}", h.finish() & 0xffff_ffff_ffff)
}

/// A generated id the document does not already own.
fn fresh_id(prefix: &str, is_taken: impl Fn(&str) -> bool) -> String {
    loop {
        let id = format!("{prefix}-{}", fresh_token());
        if !is_taken(&id) { return id; }
    }
}

/// Create a cue in the current (or given) song.
///
/// The cue is only a definition: nothing is placed on any timeline. That is the
/// behaviour of the "+ Cue" button; placing comes from dragging onto the timeline
/// or from the timeline's own "Add Cue" context item.
///
/// A new cue starts with an **empty** OSC address and empty arguments: a cue that
/// silently invented `/composition/layers/1/...` used to fire unrelated show
/// actions the moment it was created.
#[tauri::command]
fn add_cue(st: State<AppState>, folder_id: Option<String>) -> Result<String, String> {
    let mut g = st.lock();
    let id = fresh_id("cue", |candidate| g.project.cues.contains_key(candidate));
    let default_dur = g.project.default_cue_duration_frames();
    let mut c = Cue::new(&id, CUE_DEFAULT_NAME.to_string());
    // A new cue sends to **every** connected output by default: that is how a show
    // is wired — one operator, several machines, and a cue that silently reached
    // only one of them would look broken. `None` means "all enabled outputs", and
    // it keeps meaning that as outputs are added, which is what "gửi tất cả" has to
    // do to stay true. Narrowing a cue is an explicit act (untick a machine).
    c.osc_out_ids = None;
    c.default_duration_frames = default_dur;
    c.default_mode = CueMode::Trigger;
    c.default_args = Vec::new();
    c.osc_address = String::new();
    let target = folder_id.unwrap_or_else(|| g.project.active_folder_id.clone());
    edit(&mut g, |p| p.add_cue_to_folder(c, &target).map_err(|e| e.to_string()))?;
    Ok(id)
}

/// Create a cue *and* place its first appearance at a timeline position and lane.
///
/// This is the timeline's right-click "Add Cue": one gesture, one undo step, and
/// the result is visible immediately. A1 cannot take a cue, and the document layer
/// rejects it as well.
#[tauri::command]
fn add_cue_at(st: State<AppState>, frame: u64, track: String) -> Result<serde_json::Value, String> {
    let mut g = st.lock();
    if !showcore::model::is_cue_lane(&track) {
        return Err(format!("lane {track:?} cannot carry cues"));
    }
    if g.project.lane_locked(&track) {
        return Err("lane is locked".into());
    }
    let cue_id = fresh_id("cue", |candidate| g.project.cues.contains_key(candidate));
    let inst_id = fresh_id("inst", |candidate| g.project.instances.contains_key(candidate));
    let target = g.project.active_folder_id.clone();
    let default_dur = g.project.default_cue_duration_frames();
    let track_for_inst = track.clone();

    let mut c = Cue::new(&cue_id, CUE_DEFAULT_NAME.to_string());
    // Same default as `add_cue`: every connected output.
    c.osc_out_ids = None;
    c.default_duration_frames = default_dur;
    c.default_mode = CueMode::Trigger;
    c.default_args = Vec::new();
    c.osc_address = String::new();

    edit(&mut g, |p| {
        p.add_cue_to_folder(c, &target).map_err(|e| e.to_string())?;
        let cue = p.cues.get(&cue_id).cloned().ok_or("cue vanished")?;
        p.add_instance(showcore::model::CueInstance::from_cue(&inst_id, &cue, frame, &track_for_inst))
            .map_err(|e| e.to_string())
    })?;
    Ok(serde_json::json!({ "cue_id": cue_id, "instance_id": inst_id }))
}

/// Place an existing cue on the timeline.
#[tauri::command]
fn add_instance(st: State<AppState>, cue_id: String, frame: u64, track: String) -> Result<String, String> {
    let mut g = st.lock();
    let id = fresh_id("inst", |candidate| g.project.instances.contains_key(candidate));
    if !g.project.lane_accepts(&track) {
        return Err("lane is locked or missing".into());
    }
    let cue = g.project.cues.get(&cue_id).cloned().ok_or_else(|| format!("no cue {cue_id}"))?;
    let inst = showcore::model::CueInstance::from_cue(&id, &cue, frame, &track);
    edit(&mut g, |p| p.add_instance(inst).map_err(|e| e.to_string()))?;
    Ok(id)
}

#[tauri::command]
fn remove_instance(st: State<AppState>, id: String) -> Result<(), String> {
    let mut g = st.lock();
    edit(&mut g, |p| {
        let instance = p.instances.get(&id).ok_or("Không tìm thấy cue trên timeline.")?;
        check_unlocked(p, &instance.folder_id, &instance.track)?;
        p.remove_instance(&id);
        Ok(())
    })
}

/// Move one appearance. Its siblings and its cue are untouched.
#[tauri::command]
fn move_instance(st: State<AppState>, id: String, frame: u64, track: Option<String>) -> Result<(), String> {
    let mut g = st.lock();
    edit(&mut g, |p| {
        if !p.can_edit_instance(&id) { return Err("lane is locked".into()); }
        let song = p.instances.get(&id)
            .map(|i| i.folder_id.clone())
            .ok_or_else(|| format!("no instance {id}"))?;
        if let Some(t) = &track {
            if !p.lane_accepts_in(&song, t) {
                return Err("target lane is locked or missing".into());
            }
        }
        let inst = p.instances.get_mut(&id).ok_or_else(|| format!("no instance {id}"))?;
        inst.start_frame = frame;
        if let Some(t) = track {
            if !showcore::model::is_cue_lane(&t) {
                return Err(format!("lane {t:?} cannot carry cues"));
            }
            inst.track = t;
        }
        Ok(())
    })
}

/// Move a group of appearances together.
///
/// `d_frames` shifts every block on the time axis; `d_lanes` shifts them across cue
/// lanes while keeping their relative spacing. Blocks on a locked lane stay put
/// instead of blocking the whole group. Returns how many actually moved.
#[tauri::command]
fn nudge_instances(st: State<AppState>, ids: Vec<String>, d_frames: i64, d_lanes: i64) -> Result<usize, String> {
    let mut g = st.lock();
    let mut moved = 0usize;
    edit(&mut g, |p| { moved = p.nudge_instances(&ids, d_frames, d_lanes); Ok(()) })?;
    Ok(moved)
}

/// Set the colour of a group of appearances.
///
/// Colour lives on the appearance, not on the cue, so recolouring a block never
/// changes the same cue elsewhere. Passing `null` clears the override and the
/// block follows its cue again. Returns how many blocks changed.
#[tauri::command]
fn set_instances_color(st: State<AppState>, ids: Vec<String>, color: Option<String>) -> Result<usize, String> {
    let mut g = st.lock();
    let mut n = 0usize;
    edit(&mut g, |p| {
        n = p.set_instances_color(&ids, color.as_deref());
        Ok(())
    })?;
    Ok(n)
}

/// Edit a field of one appearance.
///
/// `name`, `osc_address` and `color` are *shared*: they are written to the cue, so
/// every appearance of it updates. Everything else belongs to this appearance only.
#[tauri::command]
fn set_instance_field(st: State<AppState>, id: String, field: String, value: serde_json::Value) -> Result<(), String> {
    let mut g = st.lock();
    edit(&mut g, |p| {
        let cue_id = p.instances.get(&id).map(|i| i.cue_id.clone())
            .ok_or_else(|| format!("no instance {id}"))?;
        if !p.can_edit_instance(&id) {
            return Err("lane is locked".into());
        }
        let folder = p.instances.get(&id)
            .map(|i| i.folder_id.clone())
            .ok_or_else(|| format!("no instance {id}"))?;
        // Validate a requested lane before taking the mutable instance borrow:
        // `p` cannot be read while `inst` is alive.
        let requested_track = if field == "track" {
            let t = value.as_str().unwrap_or_default().to_string();
            if !showcore::model::is_cue_lane(&t) {
                return Err(format!("lane {t:?} cannot carry cues"));
            }
            if !p.lane_accepts_in(&folder, &t) {
                return Err("target lane is locked or missing".into());
            }
            Some(t)
        } else { None };
        match field.as_str() {
            // shared, written through to the cue
            "name" | "osc_address" | "color" | "cue_enabled" | "smpte_frame" | "osc_out_ids" => {
                apply_cue_field(p, &cue_id, &field, value)?;
            }
            // private to this appearance
            "start_frame" | "duration_frames" | "track" | "args" | "mode" | "enabled" | "hidden" | "protocol" | "color" | "envelope" | "simplify_envelope" | "restore_envelope" => {
                let inst = p.instances.get_mut(&id).ok_or_else(|| format!("no instance {id}"))?;
                match field.as_str() {
                    "start_frame" => inst.start_frame = value.as_u64().unwrap_or(0),
                    "duration_frames" => inst.duration_frames = value.as_u64().unwrap_or(1).max(1),
                    "track" => inst.track = requested_track.clone().expect("validated above"),
                    "args" => inst.args = serde_json::from_value(value)
                        .map_err(|e| format!("bad args: {e}"))?,
                    "mode" => inst.mode = parse_mode(value.as_str().unwrap_or("trigger")),
                    "enabled" => inst.enabled = value.as_bool().unwrap_or(true),
                    "hidden" => inst.hidden = value.as_bool().unwrap_or(false),
                    "protocol" => inst.protocol = parse_protocol(value.as_str().unwrap_or("osc")),
                    // An empty value clears the override, so the block follows the
                    // cue's colour again.
                    "restore_envelope" => {
                        if inst.original_envelope.is_empty() { return Err("Không có bản gốc".into()); }
                        inst.envelope = std::mem::take(&mut inst.original_envelope);
                    }
                    "envelope" | "simplify_envelope" => {
                        let simplify = field == "simplify_envelope";
                        let edited = simplify && value["edited"].as_bool() == Some(true);
                        let value = if simplify {
                            let expected: Vec<showcore::model::EnvPoint> = serde_json::from_value(value["expected"].clone())
                                .map_err(|e| e.to_string())?;
                            if expected != inst.envelope {
                                return Err("Đường cong đã thay đổi. Hãy xem trước lại.".into());
                            }
                            value["points"].clone()
                        } else { value };
                        let pts: Vec<showcore::model::EnvPoint> = serde_json::from_value(value)
                            .map_err(|e| format!("bad envelope: {e}"))?;
                        // Sorted on write so the scheduler's bracketing scan and the
                        // editor's drawing agree even for a hand-crafted payload.
                        let mut next: Vec<showcore::model::EnvPoint> = pts.into_iter()
                            .map(|p| showcore::model::EnvPoint::clamped(p.at, p.value_milli))
                            .collect();
                        next.sort_by_key(|p| p.at);
                        if simplify {
                            let source = if inst.original_envelope.is_empty() { &inst.envelope } else { &inst.original_envelope };
                            // Pure simplification preserves endpoints. In an edited preview
                            // the user may also move, insert or remove those endpoints.
                            if next.is_empty() || source.is_empty()
                                || next.windows(2).any(|pair| pair[0].at >= pair[1].at)
                                || (!edited && (next.len() < 2 || next.first() != source.first() || next.last() != source.last())) {
                                return Err("Đường cong không hợp lệ".into());
                            }
                            if inst.original_envelope.is_empty() { inst.original_envelope = inst.envelope.clone(); }
                        }
                        inst.envelope = next;
                    }
                    "color" => {
                        let v = value.as_str().unwrap_or_default().trim().to_string();
                        inst.color = if v.is_empty() { None } else {
                            let hex = v.trim_start_matches('#').to_lowercase();
                            if !(hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit())) {
                                return Err("color must be #rrggbb".into());
                            }
                            Some(format!("#{hex}"))
                        };
                    }
                    _ => unreachable!(),
                }
            }
            other => return Err(format!("unknown instance field {other}")),
        }
        Ok(())
    })
}

fn parse_mode(s: &str) -> CueMode {
    match s {
        "hold" => CueMode::Hold,
        "float" => CueMode::Float,
        _ => CueMode::Trigger,
    }
}

fn parse_protocol(s: &str) -> Protocol {
    match s {
        "midi" => Protocol::Midi,
        _ => Protocol::Osc,
    }
}

/// Apply an edit to a cue definition. Shared by every path that edits shared data.
fn apply_cue_field(p: &mut Project, id: &str, field: &str, value: serde_json::Value) -> Result<(), String> {
    if field == "osc_address" {
        return p.set_cue_osc_address(id, value.as_str().unwrap_or_default())
            .map(|_| ()).map_err(|error| error.to_string());
    }
    let c = p.cues.get_mut(id).ok_or_else(|| format!("no cue {id}"))?;
    match field {
        "name" => c.name = value.as_str().unwrap_or_default().to_string(),
        "color" => {
            let col = value.as_str().unwrap_or("");
            let hex = col.trim_start_matches('#');
            if (hex.len() == 3 || hex.len() == 6) && hex.chars().all(|ch| ch.is_ascii_hexdigit()) {
                c.color = format!("#{hex}");
            } else {
                return Err(format!("invalid colour {col:?}"));
            }
        }
        "default_enabled" | "enabled" => c.default_enabled = value.as_bool().unwrap_or(true),
        "default_duration_frames" | "duration_frames" =>
            c.default_duration_frames = value.as_u64().unwrap_or(1).max(1),
        "default_mode" | "mode" => {
            c.default_mode = parse_mode(value.as_str().unwrap_or("trigger"));
            // An explicit choice is final: classification must not overwrite it.
            c.mode_source = showcore::model::cue::ModeSource::Manual;
            c.mode_observation = None;
        }
        "default_protocol" | "protocol" =>
            c.default_protocol = parse_protocol(value.as_str().unwrap_or("osc")),
        "default_args" | "args" =>
            c.default_args = serde_json::from_value(value).map_err(|e| format!("bad args: {e}"))?,
        // Cue-level output gate. Separate from `default_enabled`, which only seeds
        // new appearances; this one silences every appearance at once.
        "cue_enabled" => c.enabled = value.as_bool().unwrap_or(true),
        // SMPTE anchor. `null` clears it and returns the cue to timeline-only.
        "smpte_frame" => {
            c.smpte_frame = match value {
                serde_json::Value::Null => None,
                v => Some(v.as_u64().ok_or_else(|| format!("bad smpte frame {v:?}"))?),
            };
        }
        // Clip length typed by the operator. Metadata only: it never changes how
        // long a block is, and it records that the number is theirs, not Resolume's.
        "video_length_frames" => {
            c.video_length_frames = match value {
                serde_json::Value::Null => None,
                v => Some(v.as_u64().ok_or_else(|| format!("bad video length {v:?}"))?),
            };
            c.length_source = if c.video_length_frames.is_some() {
                showcore::model::LengthSource::Manual
            } else {
                showcore::model::LengthSource::Default
            };
        }
        "clip_name" => {
            c.clip_name = value.as_str().filter(|s| !s.trim().is_empty()).map(|s| s.to_string());
        }
        // Per-cue output routing. An explicit empty list means "nowhere", which is
        // a real operator choice and must not decay back to "everything".
        "osc_out_ids" => {
            c.osc_out_ids = match value {
                serde_json::Value::Null => None,
                serde_json::Value::Array(a) => Some(
                    a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect(),
                ),
                other => return Err(format!("bad osc_out_ids {other:?}")),
            };
        }
        other => return Err(format!("unknown cue field {other}")),
    }
    Ok(())
}

/// Create a new empty "Bài" (folder) and make it active.
///
/// Creating a song is an ordinary undoable edit: the previous implementation
/// cleared the whole history, so a mis-click could not be undone.
///
/// Two rules the old version broke:
///  * the display name may repeat, so the model appends ` (2)`, ` (3)`, … and the
///    id comes from a monotonic sequence rather than `folders.len() + 1`;
///  * a new song starts with the reference lanes, otherwise the fallback lanes
///    drawn by the UI were replaced by the first +V.
///
/// Switching songs is also a playback boundary: audio from the previous song must
/// not keep sounding while a new, empty song is being prepared.
#[tauri::command]
fn add_folder(st: State<AppState>) -> Result<String, String> {
    let mut g = st.lock();
    let previous = g.project.active_folder_id.clone();
    // Stop the show first; a new song is a new context, not a continuation.
    if g.engine.playing_song().is_some()
        || g.engine.clock().state() != showcore::TransportState::Stopped {
        g.engine.stop_playing();
    }
    // The previous song's decoders must not survive into the new song, even when
    // the transport was already stopped (they would still be in the scheduler).
    g.reset_timeline_audio();
    g.finish_midi_faders();
    // Neither may the recorder's idea of which controls are held: a fader from the
    // previous song would otherwise consume this song's first move.
    g.engine.reset_midi_recorder();
    g.open_presses.clear();
    g.drop_timeline_voices_for(&previous);
    let n = g.project.folders.len() + 1;
    let mut created = String::new();
    edit(&mut g, |p| {
        created = p.create_folder(&format!("Bài {n}")).map_err(|e| e.to_string())?;
        Ok(())
    })?;
    Ok(created)
}

/// Select the song being edited. Never touches what is playing.
#[tauri::command]
fn select_folder(st: State<AppState>, id: String) {
    let mut g = st.lock();
    if g.project.folders.iter().any(|f| f.id == id) {
        g.select_viewed_song(&id);
    }
}

/// Delete a song with everything it owns. Shared media survives.
#[tauri::command]
fn remove_folder(st: State<AppState>, id: String) -> Result<(), String> {
    let mut g = st.lock();
    if g.project.song_locked(&id) { return Err("Bài đang khóa".into()); }
    if g.project.folders.len() <= 1 {
        return Err("a show must keep at least one Bài".into());
    }
    if g.engine.playing_song().map(|s| s == id).unwrap_or(false) {
        g.engine.stop_playing();
        g.engine.play_song(None);
    }
    let pos = g.project.folders.iter().position(|f| f.id == id)
        .ok_or_else(|| format!("no folder {id}"))?;
    // Choose the neighbour before the delete: right, else left.
    let next = g.project.folders.get(pos + 1).map(|f| f.id.clone())
        .or_else(|| if pos > 0 { g.project.folders.get(pos - 1).map(|f| f.id.clone()) } else { None });
    if g.project.active_folder_id == id { g.finish_midi_faders(); }
    edit(&mut g, |p| {
        if p.remove_folder(&id) { Ok(()) } else { Err("cannot delete that Bài".into()) }
    })?;
    if let Some(n) = next {
        if g.project.active_folder_id == id || !g.project.folders.iter().any(|f| f.id == g.project.active_folder_id) {
            g.project.active_folder_id = n;
        }
    }
    Ok(())
}

/// Rename a song. Duplicate names are allowed; the id never changes.
#[tauri::command]
fn rename_folder(st: State<AppState>, id: String, name: String) -> Result<(), String> {
    let mut g = st.lock();
    edit(&mut g, |p| p.rename_folder(&id, &name).map_err(|e| e.to_string()))
}

/// Set a song's absolute LTC start, as one undoable document edit.
#[tauri::command]
fn set_folder_offset(st: State<AppState>, id: String, timecode: String) -> Result<(), String> {
    update_folder_offset(&mut st.lock(), &id, &timecode)
}

fn update_folder_offset(g: &mut Inner, id: &str, timecode: &str) -> Result<(), String> {
    use showcore::time::{parse_timecode, timecode_to_frames};
    let rate = g.project.rate;
    let label = parse_timecode(timecode, rate)
        .map_err(|_| format!("OFFSET không hợp lệ ở {} fps.", rate))?;
    if label.hours >= 24 || label.drop_frame != g.project.drop_frame || label.to_string() != timecode.trim() {
        return Err("OFFSET phải nằm trong 24 giờ và khớp định dạng SMPTE của project.".into());
    }
    let frames = timecode_to_frames(label, rate).map_err(|error| error.to_string())?;
    let index = g.project.folders.iter().position(|folder| folder.id == id)
        .ok_or("Không tìm thấy bài để đổi OFFSET.")?;
    if g.project.folders[index].timecode_offset(g.project.offset_frames) == frames { return Ok(()); }
    edit(g, |project| {
        // Copy the legacy fallback into each song before changing an offset.
        // This lets the operator explicitly set a song to zero.
        if project.offset_frames != 0 {
            for song in &mut project.folders {
                song.offset_frames = song.timecode_offset(project.offset_frames);
            }
            project.offset_frames = 0;
        }
        project.folders[index].offset_frames = frames;
        Ok(())
    })
}

/// Create a lane of the given kind (`video`, `audio`, `record`).
#[tauri::command]
fn add_lane(st: State<AppState>, kind: String) -> Result<String, String> {
    let mut g = st.lock();
    let k = match kind.as_str() {
        "video" | "v" => showcore::model::TrackKind::Video,
        "audio" | "a" => showcore::model::TrackKind::Audio,
        "record" | "r" => showcore::model::TrackKind::Record,
        other => return Err(format!("unknown lane kind {other:?}")),
    };
    let song = g.project.active_folder_id.clone();
    let mut out = String::new();
    edit(&mut g, |p| {
        let f = p.folders.iter_mut().find(|f| f.id == song)
            .ok_or_else(|| format!("no song {song}"))?;
        out = f.add_lane(k)?;
        Ok(())
    })?;
    Ok(out)
}

#[tauri::command]
fn empty_lanes(st: State<AppState>, song: String) -> Result<Vec<(String,String)>, String> {
    let g = st.lock();
    if song != g.project.active_folder_id { return Err("Bài đang xem đã thay đổi.".into()); }
    Ok(g.project.empty_lanes(&song))
}

#[tauri::command]
fn clean_empty_lanes(st: State<AppState>, song: String, confirmed: Vec<(String,String)>) -> Result<(), String> {
    let mut g = st.lock();
    edit(&mut g, |p| p.clean_empty_lanes(&song, &confirmed))
}

/// Delete a lane with everything on it. Cue definitions and the music library stay.
#[tauri::command]
fn remove_lane(st: State<AppState>, id: String) -> Result<(), String> {
    let mut g = st.lock();
    let song = g.project.active_folder_id.clone();
    edit(&mut g, |p| {
        if p.remove_lane_in(&song, &id) { Ok(()) }
        else { Err("không xoá được line (đang khoá, là line cuối, hoặc không tồn tại)".into()) }
    })
}

#[tauri::command]
fn set_lane_locked(st: State<AppState>, id: String, locked: bool) -> Result<(), String> {
    let mut g = st.lock();
    edit(&mut g, |p| {
        if p.set_lane_locked(&id, locked) { Ok(()) } else { Err(format!("no lane {id}")) }
    })
}

/// Move an audio clip along its lane, refusing overlaps.
#[tauri::command]
fn move_audio(st: State<AppState>, id: String, frame: u64, lane: Option<String>) -> Result<(), String> {
    let mut g = st.lock();
    let fps = g.project.rate.as_f64();
    edit(&mut g, |p| {
        let clip = p.clips.get(&id).ok_or_else(|| format!("no clip {id}"))?.clone();
        let song = clip.folder_id.clone().unwrap_or_else(|| p.active_folder_id.clone());
        if p.lane_locked_in(&song, &clip.track) {
            return Err("lane is locked".into());
        }
        if let Some(to) = lane {
            if !showcore::model::is_audio_lane(&to) {
                return Err(format!("{to:?} cannot carry audio"));
            }
            if !p.lane_accepts_in(&song, &to) {
                return Err("target lane is locked or missing".into());
            }
            // Moving across lanes also needs its own overlap check.
            if let Some(other) = p.audio_collides_in(
                &song, &to, frame, clip.duration_frames, Some(&id)) {
                return Err(format!("chồng lấn với clip {}", other.id));
            }
            let c = p.clips.get_mut(&id).expect("checked");
            c.track = to;
        }
        p.move_audio(&id, frame).map_err(|e| e.to_string())?;
        let _ = fps;
        Ok(())
    })
}

#[tauri::command]
fn set_folder_color(st: State<AppState>, id: String, color: String) -> Result<(), String> {
    let mut g = st.lock();
    edit(&mut g, |p| p.set_folder_color(&id, &color).map_err(|e| e.to_string()))
}

/// Copy a cue into another song. Definition only; nothing lands on a timeline.
#[tauri::command]
fn copy_cue_to_folder(st: State<AppState>, cue_id: String, target: String) -> Result<String, String> {
    let mut g = st.lock();
    let new_id = fresh_id("cue", |candidate| g.project.cues.contains_key(candidate));
    let mut out = String::new();
    edit(&mut g, |p| {
        out = p.copy_cue_to_folder(&cue_id, &target, &new_id).map_err(|e| e.to_string())?;
        Ok(())
    })?;
    Ok(out)
}

// ---- reusable cue lists ---------------------------------------------------
//
// The library is shared across shows, so it lives in the app's data directory
// rather than in any one project package.

fn cue_list_root() -> std::path::PathBuf {
    // `HOME` is always present on macOS/Linux and the app has no other place to
    // put user-level data that outlives a project.
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    home.join("Library").join("Application Support").join("HuyShowControl")
}

#[tauri::command]
fn cue_lists() -> Vec<serde_json::Value> {
    showcore::cue_list::list_all(&cue_list_root()).into_iter().map(|l| serde_json::json!({
        "name": l.name,
        "count": l.cues.len(),
        "created_at": l.created_at,
    })).collect()
}

#[tauri::command]
fn save_cue_list(st: State<AppState>, folder_id: String, name: String) -> Result<usize, String> {
    let g = st.lock();
    let created = chrono_like_now();
    let list = showcore::cue_list::CueList::from_project(&g.project, &folder_id, &name, &created);
    let n = list.cues.len();
    showcore::cue_list::save(&cue_list_root(), &list)?;
    Ok(n)
}

#[tauri::command]
fn load_cue_list(st: State<AppState>, name: String, folder_id: Option<String>) -> Result<Vec<String>, String> {
    let mut g = st.lock();
    let list = showcore::cue_list::load(&cue_list_root(), &name)?;
    let target = folder_id.unwrap_or_else(|| g.project.active_folder_id.clone());
    // One random prefix per import: two imports can never mint the same ids.
    let prefix = format!("cl{}", fresh_token());
    let mut out = Vec::new();
    edit(&mut g, |p| {
        out = list.load_into(p, &target, &prefix)?;
        Ok(())
    })?;
    Ok(out)
}

#[tauri::command]
fn delete_cue_list(name: String) -> Result<(), String> {
    showcore::cue_list::delete(&cue_list_root(), &name)
}

/// A compact UTC timestamp; the list only needs to say when it was captured.
fn chrono_like_now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs()).unwrap_or(0);
    let days = secs / 86_400;
    let rem = secs % 86_400;
    // Civil-from-days (Howard Hinnant's algorithm), so no chrono dependency.
    let z = days as i64 + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, (rem / 60) % 60, rem % 60)
}

/// Delete a cue definition and every appearance of it.
#[tauri::command]
fn remove_cue(st: State<AppState>, id: String) {
    let mut g = st.lock();
    let _ = edit(&mut g, |p| { p.remove_cue(&id); Ok(()) });
}

/// Move a cue to an explicit slot in its folder's list (drag in the left column).
///
/// This changes only the list order; no appearance on any timeline moves, because
/// the order is the operator's reading order, not a show position.
#[tauri::command]
fn move_cue_to(st: State<AppState>, id: String, index: usize) {
    let mut g = st.lock();
    let _ = edit(&mut g, |p| { p.move_cue_to(&id, index); Ok(()) });
}

/// Move a Bài to an explicit slot in the song list.
#[tauri::command]
fn move_folder_to(st: State<AppState>, id: String, index: usize) {
    let mut g = st.lock();
    if g.project.song_locked(&id) { return; }
    let _ = edit(&mut g, |p| { p.move_folder_to(&id, index); Ok(()) });
}

/// Edit a cue definition (shared fields, and the defaults for future appearances).
#[tauri::command]
fn set_cue_field(st: State<AppState>, id: String, field: String, value: serde_json::Value) -> Result<(), String> {
    let mut g = st.lock();
    edit(&mut g, |p| {
        apply_cue_field(p, &id, &field, value)
    })
}

/// Open a project by absolute path without the native file panel.
///
/// The macOS open sheet could not be driven reliably from automation, which made
/// end-to-end verification of a loaded project impossible. This exists so tests can
/// exercise the real load path; it is not part of the operator UI.
/// Open the pointer probe page in a window of its own.
///
/// Test affordance: it exists to answer whether WKWebView reports offsetX/offsetY
/// during a real drag, which is the last unverified link in timeline trimming.
/// Test affordance, deliberately NOT registered: no UI calls it.
#[allow(dead_code)]
fn debug_pointer_probe(app: tauri::AppHandle) {
    use tauri::Manager;
    if let Some(w) = app.get_webview_window("probe") { let _ = w.close(); }
    let _ = tauri::WebviewWindowBuilder::new(&app, "probe",
        tauri::WebviewUrl::App("pointer-probe.html".into()))
        .title("pointer probe")
        .inner_size(640.0, 320.0)
        .build();
}

/// Save to an absolute path without the native panel. Test affordance.
/// Test affordance, deliberately NOT registered: no UI calls it.
#[allow(dead_code)]
fn debug_save_project(st: State<AppState>, path: String) -> Result<serde_json::Value, String> {
    let mut g = st.lock();
    showcore::save_package(std::path::Path::new(&path), &g.project).map_err(|e| e.to_string())?;
    g.package = Some(std::path::PathBuf::from(&path));
    g.dirty = false;
    Ok(serde_json::json!({
        "clips": g.project.clips.len(),
        "cues": g.project.cues.len(),
    }))
}

/// Test affordance, deliberately NOT registered: no UI calls it.
#[allow(dead_code)]
fn debug_open_project(st: State<AppState>, path: String) -> Result<serde_json::Value, String> {
    let l = showcore::load_package(std::path::Path::new(&path)).map_err(|e| e.to_string())?;
    let mut g = st.lock();
    // Opening a document is a new world: nothing may keep sounding from the one
    // that was open before it.
    g.engine.stop_playing();
    g.engine.clear_playheads();
    g.clear_audio_context();
    g.project = l.project;
    g.package = Some(std::path::PathBuf::from(&path));
    g.history.clear();
    g.dirty = false;
    g.revision = g.revision.wrapping_add(1);
    g.sync_project_rate();
    let snapshot = g.project.clone();
    g.engine.replace_project(snapshot);
    Ok(serde_json::json!({
        "clips": g.project.clips.len(),
        "cues": g.project.cues.len(),
        "media": g.project.media.len(),
    }))
}

#[derive(Default)]
struct SaveAsState(Mutex<Option<(String, Arc<std::sync::atomic::AtomicBool>)>>);

struct SaveAsRun<'a> {
    state: &'a SaveAsState,
    cancelled: Arc<std::sync::atomic::AtomicBool>,
}

impl SaveAsState {
    fn begin(&self, id: String) -> Result<SaveAsRun<'_>, String> {
        let mut active = self.0.lock().map_err(|error| error.to_string())?;
        if active.is_some() { return Err("Đang lưu một bản sao khác.".into()); }
        let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
        *active = Some((id, cancelled.clone()));
        Ok(SaveAsRun { state: self, cancelled })
    }

    fn busy(&self) -> bool {
        self.0.lock().map(|slot| slot.is_some()).unwrap_or(true)
    }
}

impl Drop for SaveAsRun<'_> {
    fn drop(&mut self) {
        if let Ok(mut active) = self.state.0.lock() { *active = None; }
    }
}

#[tauri::command]
fn cancel_save_as(state: State<SaveAsState>, request_id: String) -> Result<(), String> {
    let active = state.0.lock().map_err(|error| error.to_string())?;
    if let Some((_, flag)) = active.as_ref().filter(|(id, _)| id == &request_id) {
        flag.store(true, std::sync::atomic::Ordering::Release);
    }
    Ok(())
}

#[tauri::command]
async fn save_project(app: tauri::AppHandle, path: String, request_id: Option<String>) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<SaveAsState>();
        let run = request_id.as_ref().map(|id| state.begin(id.clone())).transpose()?;
        let mut last_update = None::<(std::time::Instant, usize)>;
        save_project_at(&app.state::<AppState>(), std::path::PathBuf::from(path),
            &app.state::<autosave::AutosaveWorker>(), |progress| {
                if let (Some(run), Some(id)) = (&run, &request_id) {
                    if run.cancelled.load(std::sync::atomic::Ordering::Acquire) {
                        return Err(std::io::Error::new(std::io::ErrorKind::Interrupted, "Đã hủy Save As."));
                    }
                    if last_update.is_none_or(|(at, files)| files != progress.files_done || at.elapsed().as_millis() >= 100) {
                        let _ = app.emit_to("main", "save-as-progress", serde_json::json!({
                            "request_id": id,
                            "files_done": progress.files_done, "files_total": progress.files_total,
                            "bytes_done": progress.bytes_done, "bytes_total": progress.bytes_total,
                        }));
                        last_update = Some((std::time::Instant::now(), progress.files_done));
                    }
                }
                Ok(())
            })
    }).await.map_err(|error| error.to_string())?
}

fn save_project_at(
    st: &AppState, path: std::path::PathBuf, autosave: &autosave::AutosaveWorker,
    progress: impl FnMut(showcore::persist::SaveProgress) -> std::io::Result<()>,
) -> Result<(), String> {
    let _save = st.save_operation.lock().map_err(|error| error.to_string())?;
    let (source, mut project, revision) = {
        let g = st.lock();
        (g.package.clone(), g.project.clone(), g.revision)
    };
    project.name = project_name_for(&path);
    let saved_hash = showcore::persist::project_content_hash(&project).map_err(|e| e.to_string())?;
    let same_package = source.as_ref().is_some_and(|old| {
        old == &path || old.canonicalize().ok().zip(path.canonicalize().ok())
            .is_some_and(|(a, b)| a == b)
    });
    showcore::persist::save_snapshot_with_progress(source.as_deref(), &path, &project, progress).map_err(|e| e.to_string())?;
    let (snapshot, scratch, session) = {
        let mut g = st.lock();
        if same_package && g.package == source {
            g.saved_hash = Some(saved_hash.clone());
        }
        if g.revision != revision || g.package != source {
            return Err("Đã lưu bản chụp ra đĩa. Project hiện tại đã thay đổi và chưa chuyển sang bản lưu.".into());
        }
        let scratch = if source.is_none() {
            Some(autosave.discard(g.recovery_scratch()))
        } else {
            source.filter(|old| *old != path && g.is_scratch(old))
                .map(|old| autosave.discard(old))
        };
        g.project.name = project.name;
        g.dirty = false;
        if g.package.as_ref() != Some(&path) {
            g.media_revision = g.media_revision.wrapping_add(1);
        }
        g.package = Some(path.clone());
        g.saved_hash = Some(saved_hash);
        g.revision = g.revision.wrapping_add(1);
        (autosave.snapshot(path.clone(), &g.project, g.saved_hash.as_deref()), scratch, g.session.clone())
    };
    let _ = autosave.write_and_wait(snapshot);
    if let Some(scratch) = scratch { let _ = autosave.write_and_wait(scratch); }
    remember_saved_project(session.as_ref(), &path)
}

fn remember_saved_project(session: Option<&session_files::SessionFiles>, path: &std::path::Path)
    -> Result<(), String>
{
    if let Some(session) = session {
        session.remember(path).map_err(|e| format!("Không ghi được thông tin mở lại project: {e}"))?;
    }
    Ok(())
}

/// Project state for the UI: which file, and whether it has unsaved edits.
/// Set the project frame rate. The rate is a *rational*, so 29.97 is stored as
/// 30000/1001 and never as a float. Changing it preserves the current position.
#[tauri::command]
fn set_rate(st: State<AppState>, num: u32, den: u32, drop_frame: bool) -> Result<(), String> {
    use showcore::time::Rate;
    let rate = Rate::new(num, den);
    rate.validate().map_err(|e| e.to_string())?;
    if drop_frame && !rate.supports_drop_frame() {
        return Err(format!("drop-frame is not valid at {}/{}", num, den));
    }
    let mut g = st.lock();
    g.project.rate = rate;
    g.project.drop_frame = drop_frame;
    g.sync_project_rate();
    g.reset_learn();
    touch(&mut g);
    Ok(())
}

/// Available rates, with which ones may use drop-frame labelling.
#[tauri::command]
fn available_rates() -> serde_json::Value {
    use showcore::time::Rate;
    let rates = [
        Rate::FPS_23_976, Rate::FPS_24, Rate::FPS_25,
        Rate::FPS_29_97, Rate::FPS_30, Rate::FPS_50,
        Rate::FPS_59_94, Rate::FPS_60,
    ];
    let rows: Vec<serde_json::Value> = rates.iter().map(|r| serde_json::json!({
        "num": r.num, "den": r.den,
        "label": format!("{}", r),
        "drop_frame_capable": r.supports_drop_frame(),
    })).collect();
    serde_json::json!(rows)
}

/// Open (or focus) the mini show-control window.
///
/// It is a second *view* onto the same `AppState`: there is exactly one
/// PlaybackEngine and one clock, so the two windows can never disagree about the
/// show position. Creating a separate engine here would be the classic bug.
#[tauri::command]
fn mini_toggle(app: tauri::AppHandle, show: Option<bool>) -> bool {
    use tauri::Manager;
    let existing = app.get_webview_window("mini");
    if let Some(w) = existing {
        let want = show.unwrap_or(false);
        if want {
            let _ = w.show();
            let _ = w.set_focus();
        } else {
            let _ = w.hide();
        }
        return want;
    }
    if show == Some(false) { return false; }
    let url = tauri::WebviewUrl::App("mini.html".into());
    let built = tauri::WebviewWindowBuilder::new(&app, "mini", url)
        .title("HS Control · Mini")
        // Sized for a second screen beside Resolume, and resizable: the view scales
        // from one unit, so the operator can make it as large as their layout allows.
        .inner_size(900.0, 620.0)
        .min_inner_size(640.0, 440.0)
        // Pinned only when the operator asks: a show window that steals focus is
        // worse than one that can be covered.
        .always_on_top(false)
        .resizable(true)
        .devtools(true)
        .build();
    match built {
        Ok(w) => { let _ = w.set_focus(); true }
        Err(e) => { eprintln!("[mini] build failed: {e}"); false }
    }
}

#[tauri::command]
fn main_set_pinned(app: tauri::AppHandle, pinned: bool) -> Result<(), String> {
    let window = app.get_webview_window("main").ok_or("Không tìm thấy cửa sổ chính")?;
    window.set_always_on_top(pinned).map_err(|error| error.to_string())
}

/// Pin/unpin the mini window (always-on-top), matching the reference's pin.
#[tauri::command]
fn mini_set_pinned(app: tauri::AppHandle, pinned: bool) {
    use tauri::Manager;
    if let Some(w) = app.get_webview_window("mini") {
        let _ = w.set_always_on_top(pinned);
    }
}

/// Open (or hide) the monitor window.
///
/// Like `mini_toggle`, this is a second *view*: the feed is polled from the same
/// `AppState`, so there is no second engine, clock or log. The label is `watch`
/// rather than reusing `mini`, because the two windows have different contents
/// and the operator may want both at once.
#[tauri::command]
fn monitor_toggle(app: tauri::AppHandle, show: Option<bool>) -> bool {
    use tauri::Manager;
    let existing = app.get_webview_window("watch");
    if let Some(w) = existing {
        let want = show.unwrap_or(false);
        if want {
            let _ = w.show();
            let _ = w.set_focus();
        } else {
            // Destroy rather than hide: a hidden webview keeps its 400 ms poll
            // running, and this window has no state worth keeping warm.
            let _ = w.destroy();
        }
        return want;
    }
    if show == Some(false) { return false; }
    let url = tauri::WebviewUrl::App("monitor.html".into());
    let built = tauri::WebviewWindowBuilder::new(&app, "watch", url)
        .title("HS Control · Giám sát")
        // Small enough to sit beside Resolume on the same screen, resizable for
        // a dedicated diagnostic display on the second one.
        .inner_size(560.0, 520.0)
        .min_inner_size(380.0, 260.0)
        // Without a position, macOS cascades each rebuilt window further right;
        // by the second open it sat mostly off-screen. Centering is predictable
        // and the operator moves it once.
        .center()
        // Pinned only when the operator asks; it is a diagnostic, not the show.
        .always_on_top(false)
        .resizable(true)
        .devtools(true)
        .build();
    match built {
        Ok(w) => { let _ = w.set_focus(); true }
        Err(e) => { eprintln!("[monitor] build failed: {e}"); false }
    }
}

/// Pin/unpin the monitor window (always-on-top).
#[tauri::command]
fn monitor_set_pinned(app: tauri::AppHandle, pinned: bool) {
    use tauri::Manager;
    if let Some(w) = app.get_webview_window("watch") {
        let _ = w.set_always_on_top(pinned);
    }
}

/// Quit after the frontend has run its unsaved-changes guard.
/// Quit after the frontend has run its unsaved-changes guard.
///
/// The exit veto in `run()` refuses to exit while the project is dirty, so this
/// must clear the flag first — otherwise "Close anyway" would veto itself and
/// the app could never be quit.
/// Trim one edge of a clip. Model operation, then engine resync.
/// Superseded by `trim_any`, which handles cue appearances as well. Kept for the
/// audio-only path used by tests.
#[allow(dead_code)]
fn trim_clip(st: State<AppState>, id: String, edge: String, frame: u64) -> Result<(), String> {
    let mut g = st.lock();
    let fps = g.project.rate.as_f64();
    let e = if edge == "left" { showcore::edit::Edge::Left } else { showcore::edit::Edge::Right };
    if let Some(c) = g.project.clips.get(&id) {
        let song = c.folder_id.as_deref().unwrap_or(g.project.active_folder_id.as_str());
        if g.project.lane_locked_in(song, &c.track) {
            return Err("lane is locked".into());
        }
    }
    let res = showcore::edit::trim_clip(&g.project, &id, e, frame, fps)
        .map_err(|e| e.to_string())?;
    edit(&mut g, |p| {
        // Extending an edge must not swallow a neighbour on the same lane.
        let song = res.clip.folder_id.clone().unwrap_or_else(|| p.active_folder_id.clone());
        if let Some(other) = p.audio_collides_in(
            &song, &res.clip.track, res.clip.start_frame, res.clip.duration_frames, Some(&id)) {
            return Err(format!("chồng lấn với clip {}", other.id));
        }
        p.clips.insert(id.clone(), res.clip.clone());
        Ok(())
    })?;
    Ok(())
}

/// Trim either a cue appearance or an audio clip.
///
/// One command for both: the App layer knows an id but not which table it lives in,
/// and the operator's gesture ("grab the edge") is identical. Cue appearances are
/// trimmed in the document; audio clips go through `edit::trim_clip`, which also
/// moves the source in/out point.
#[tauri::command]
fn trim_any(
    st: State<AppState>, id: String, edge: String, frame: u64, commit: Option<bool>,
) -> Result<(), String> {
    let mut g = st.lock();
    let commit = commit.unwrap_or(true);
    let e = if edge == "left" { showcore::edit::Edge::Left } else { showcore::edit::Edge::Right };
    let fps = g.project.rate.as_f64();

    if g.project.instances.contains_key(&id) {
        if !g.project.can_edit_instance(&id) { return Err("lane is locked".into()); }
        edit_gesture(&mut g, commit, |p| {
            let inst = p.instances.get_mut(&id).ok_or_else(|| format!("no instance {id}"))?;
            let old_end = inst.start_frame.saturating_add(inst.duration_frames);
            if e == showcore::edit::Edge::Left {
                // Moving the left edge changes start and duration together so the
                // right edge stays where the operator left it.
                let new_start = frame.min(old_end.saturating_sub(1));
                inst.duration_frames = old_end - new_start;
                inst.start_frame = new_start;
            } else {
                inst.duration_frames = frame.saturating_sub(inst.start_frame).max(1);
            }
            Ok(())
        })?;
        return Ok(());
    }

    if g.project.clips.contains_key(&id) {
        if let Some(c) = g.project.clips.get(&id) {
            let song = c.folder_id.as_deref().unwrap_or(g.project.active_folder_id.as_str());
            if g.project.lane_locked_in(song, &c.track) { return Err("lane is locked".into()); }
        }
        let res = showcore::edit::trim_clip(&g.project, &id, e, frame, fps)
            .map_err(|err| err.to_string())?;
        edit_gesture(&mut g, commit, |p| commit_audio_trim(p, res.clip))?;
        return Ok(());
    }

    Err(format!("no block {id}"))
}

/// Set a field on an audio clip from the inspector.
///
/// Only the source in/out is exposed: those are what the operator types to trim
/// precisely after dragging an edge. Length follows the source span, so a clip
/// cannot claim a duration its media does not have.
#[tauri::command]
fn set_audio_field(
    st: State<AppState>, id: String, field: String, value: f64,
) -> Result<(), String> {
    let mut g = st.lock();
    let fps = g.project.rate.as_f64();
    if !value.is_finite() { return Err("giá trị không hợp lệ".into()); }
    let clip = g.project.clips.get(&id).ok_or_else(|| format!("no clip {id}"))?.clone();
    let song = clip.folder_id.as_deref().unwrap_or(g.project.active_folder_id.as_str()).to_string();
    if g.project.lane_locked_in(&song, &clip.track) { return Err("lane is locked".into()); }
    edit(&mut g, |p| set_audio_field_in_project(p, &id, &field, value, fps))
}

fn set_audio_field_in_project(p: &mut Project, id: &str, field: &str, value: f64, fps: f64) -> Result<(), String> {
    if !value.is_finite() { return Err("giá trị không hợp lệ".into()); }
    let mut c = p.clips.get(id).ok_or_else(|| format!("no clip {id}"))?.clone();
    if !c.is_audio() { return Err("Chọn một clip nhạc.".into()); }
    match field {
        "start_frame" => {
            if value.fract() != 0.0 || value < 0.0 || value > (u64::MAX - c.duration_frames) as f64 {
                return Err("Thời điểm kích hoạt không hợp lệ.".into());
            }
            return p.move_audio(id, value as u64).map_err(|e| e.to_string());
        }
        "gain_db" => {
            if !(-60.0..=12.0).contains(&value) {
                return Err("Âm lượng phải từ −60 đến +12 dB.".into());
            }
            c.gain_db = value as f32;
            p.clips.insert(id.into(), c);
            p.revision += 1;
            return Ok(());
        }
        "source_in_secs" => {
            let out = c.source_out_secs
                .unwrap_or(c.source_in_secs + c.duration_frames as f64 / fps);
            let new_in = value.max(0.0);
            if new_in >= out { return Err("TRIM IN phải trước TRIM OUT".into()); }
            c.source_in_secs = new_in;
            c.duration_frames = (((out - new_in) * fps).round() as u64).max(1);
        }
        "source_out_secs" => {
            if value <= c.source_in_secs { return Err("TRIM OUT phải sau TRIM IN".into()); }
            if let Some(end) = showcore::edit::media_secs(p, &c) {
                if value > end { return Err(format!("TRIM OUT vượt thời lượng tệp ({end:.3} s)")); }
            }
            c.source_out_secs = Some(value);
            c.duration_frames =
                (((value - c.source_in_secs) * fps).round() as u64).max(1);
        }
        other => return Err(format!("không sửa được trường {other}")),
    }
    c.duration_frames = showcore::edit::limit_audio_duration(p, &c, c.duration_frames, fps);
    if c.duration_frames == 0 { return Err("Phần cắt không đủ một frame âm thanh".into()); }
    commit_audio_trim(p, c)
}

fn commit_audio_trim(p: &mut Project, clip: showcore::model::timeline::Clip) -> Result<(), String> {
    let song = clip.folder_id.as_deref().unwrap_or(&p.active_folder_id);
    if let Some(other) = p.audio_collides_in(
        song, &clip.track, clip.start_frame, clip.duration_frames, Some(&clip.id),
    ) {
        return Err(format!("chồng lấn với clip {}", other.id));
    }
    p.clips.insert(clip.id.clone(), clip);
    Ok(())
}

#[tauri::command]
fn split_block(st: State<AppState>, id: String, frame: u64) -> Result<String, String> {
    let mut g = st.lock();
    let before = g.project.clone();
    let right = showcore::edit::split_block(&mut g.project, &id, frame)?;
    if before.instances.contains_key(&id) {
        g.history.begin_split(&before, &id, &right);
    } else {
        g.history.begin_new_edit(&before);
    }
    finish_edit(&mut g);
    Ok(right)
}

/// Cut a block at `frame`, keeping only what comes BEFORE it.
///
/// "Cut the part after" was the operator's choice: the block becomes shorter and
/// the tail is gone, rather than being split into a second block they would then
/// have to delete.
#[tauri::command]
fn cut_after(st: State<AppState>, id: String, frame: u64) -> Result<(), String> {
    let mut g = st.lock();
    let fps = g.project.rate.as_f64();
    if g.project.instances.contains_key(&id) {
        if !g.project.can_edit_instance(&id) { return Err("lane is locked".into()); }
        edit(&mut g, |p| {
            let inst = p.instances.get_mut(&id).ok_or_else(|| format!("no instance {id}"))?;
            if frame <= inst.start_frame { return Err("điểm cắt nằm trước block".into()); }
            inst.duration_frames = (frame - inst.start_frame).max(1);
            Ok(())
        })?;
        return Ok(());
    }
    if g.project.clips.contains_key(&id) {
        if let Some(c) = g.project.clips.get(&id) {
            let song = c.folder_id.as_deref().unwrap_or(g.project.active_folder_id.as_str());
            if g.project.lane_locked_in(song, &c.track) { return Err("lane is locked".into()); }
        }
        let res = showcore::edit::trim_clip(&g.project, &id, showcore::edit::Edge::Right, frame, fps)
            .map_err(|err| err.to_string())?;
        edit(&mut g, |p| { p.clips.insert(id.clone(), res.clip.clone()); Ok(()) })?;
        return Ok(());
    }
    Err(format!("no block {id}"))
}

/// Copy the given clips into the app clipboard.
#[tauri::command]
fn clips_copy(st: State<AppState>, ids: Vec<String>) -> Result<usize, String> {
    let mut g = st.lock();
    let cb = showcore::edit::Clipboard::capture(&g.project, &ids)
        .map_err(|e| e.to_string())?;
    let n = cb.clips.len();
    g.clipboard = cb;
    Ok(n)
}

/// Paste at the requested frame. A context-menu paste also supplies the destination lane.
#[tauri::command]
fn clips_paste(st: State<AppState>, frame: u64, track: Option<String>, song: Option<String>) -> Result<Vec<String>, String> {
    let mut g = st.lock();
    if song.as_deref().is_some_and(|song| song != g.project.active_folder_id) {
        return Err("Bài đích đã đổi.".into());
    }
    let mut staged = g.project.clone();
    let ids = paste_into_active_song(&mut staged, &g.clipboard, frame, track.as_deref())?;
    edit(&mut g, |project| {
        *project = staged;
        Ok(())
    })?;
    Ok(ids)
}

fn check_unlocked(project: &Project, song: &str, track: &str) -> Result<(), String> {
    if project.lane_locked_in(song, track) {
        return Err(format!("Làn {} đang khóa.", track.to_uppercase()));
    }
    Ok(())
}

fn paste_into_active_song(
    project: &mut Project, clipboard: &showcore::edit::Clipboard, frame: u64, track: Option<&str>,
) -> Result<Vec<String>, String> {
    let song = project.active_folder_id.clone();
    let folder = project.folders.iter().find(|folder| folder.id == song).ok_or("Không tìm thấy bài đích.")?;
    let mut placed = clipboard.clone();
    for clip in &mut placed.clips {
        if clip.media_id.as_ref().is_some_and(|id| !project.media.iter().any(|media| &media.id == id)) {
            return Err("File đã được gỡ khỏi thư viện nhạc.".into());
        }
        let requested = track.unwrap_or(&clip.track);
        let lane = folder.tracks.iter().find(|lane| lane.id.eq_ignore_ascii_case(requested))
            .ok_or_else(|| format!("Làn {} không có trong bài đích.", requested.to_uppercase()))?;
        check_unlocked(project, &song, &lane.id)?;
        let accepts_cues = lane.kind != showcore::model::TrackKind::Audio;
        if accepts_cues != clip.is_cue() {
            return Err(format!("Làn {} không nhận loại clip này.", lane.name));
        }
        clip.track.clone_from(&lane.id);
    }
    let paste = showcore::edit::paste_clips(project, &placed, frame).map_err(|e| e.to_string())?;
    for (mut clip, source) in paste.clips.into_iter().zip(&clipboard.clips) {
        if let Some(cue_id) = &clip.cue_id {
            let new_cue_id = format!("{}-cue", clip.id);
            let mut cue = clipboard.cues.get(cue_id).cloned().ok_or("Thiếu cue trong clipboard.")?;
            // The independent SMPTE trigger belongs to the original cue definition.
            cue.smpte_frame = None;
            project.add_cue_copy(cue, &song, &new_cue_id).map_err(|e| e.to_string())?;
            let mut instance = clipboard.instances.get(&source.id).cloned().unwrap_or_else(|| {
                showcore::model::CueInstance::from_cue(
                    &clip.id, &project.cues[&new_cue_id], clip.start_frame, &clip.track,
                )
            });
            instance.id = clip.id;
            instance.cue_id = new_cue_id;
            instance.folder_id = song.clone();
            instance.start_frame = clip.start_frame;
            instance.duration_frames = clip.duration_frames;
            instance.track = clip.track;
            instance.recorded = false;
            project.add_instance(instance).map_err(|e| e.to_string())?;
        } else {
            clip.folder_id = Some(song.clone());
            project.clips.insert(clip.id.clone(), clip);
        }
    }
    Ok(paste.ids)
}

/// Cut removes the selected appearances only after saving their complete payload.
#[tauri::command]
fn clips_cut(st: State<AppState>, ids: Vec<String>) -> Result<usize, String> {
    let mut g = st.lock();
    let clipboard = showcore::edit::Clipboard::capture(&g.project, &ids).map_err(|e| e.to_string())?;
    remove_timeline_items(&mut g, &ids)?;
    let n = clipboard.clips.len();
    g.clipboard = clipboard;
    Ok(n)
}

#[tauri::command]
fn clips_duplicate(st: State<AppState>, ids: Vec<String>) -> Result<Vec<String>, String> {
    let mut g = st.lock();
    let clipboard = showcore::edit::Clipboard::capture(&g.project, &ids).map_err(|e| e.to_string())?;
    let at = clipboard.clips.iter().map(|clip| clip.end_frame().max(clip.start_frame.saturating_add(1)))
        .max().unwrap_or(clipboard.anchor_frame);
    let mut staged = g.project.clone();
    let out = paste_into_active_song(&mut staged, &clipboard, at, None)?;
    edit(&mut g, |project| {
        *project = staged;
        Ok(())
    })?;
    Ok(out)
}

fn delete_timeline_items(project: &mut Project, ids: &[String]) -> Result<(), String> {
    let mut cue_ids = std::collections::BTreeSet::new();
    for id in ids {
        if let Some(clip) = project.clips.get(id) {
            let song = clip.folder_id.as_deref().unwrap_or(&project.active_folder_id);
            check_unlocked(project, song, &clip.track)?;
            // An audio deletion never implies deletion of a timecode cue.
            if !clip.is_audio() {
                cue_ids.extend(clip.cue_id.iter().cloned());
            }
        } else if let Some(instance) = project.instances.get(id) {
            check_unlocked(project, &instance.folder_id, &instance.track)?;
        } else if project.cues.contains_key(id) {
            cue_ids.insert(id.clone());
        } else {
            return Err(format!("Không tìm thấy clip hoặc cue {id}."));
        }
    }
    for instance in project.instances.values().filter(|instance| cue_ids.contains(&instance.cue_id)) {
        check_unlocked(project, &instance.folder_id, &instance.track)?;
    }
    for clip in project.clips.values().filter(|clip| clip.cue_id.as_ref().is_some_and(|id| cue_ids.contains(id))) {
        let song = clip.folder_id.as_deref().unwrap_or(&project.active_folder_id);
        check_unlocked(project, song, &clip.track)?;
    }
    for id in ids {
        if project.clips.remove(id).is_some() {
            project.revision += 1;
        } else if project.instances.contains_key(id) {
            project.remove_instance(id);
        }
    }
    for cue_id in cue_ids { project.remove_cue(&cue_id); }
    Ok(())
}

/// Delete clips, cue appearances, or explicitly selected cue definitions.
#[tauri::command]
fn clips_delete(st: State<AppState>, ids: Vec<String>, audio_only: Option<bool>) -> Result<(), String> {
    let mut g = st.lock();
    if audio_only == Some(true) && ids.iter().any(|id| !g.project.clips.get(id).is_some_and(|c| c.is_audio())) {
        return Err("Danh sách nhạc đã thay đổi. Hãy chọn lại clip.".into());
    }
    remove_timeline_items(&mut g, &ids)
}

fn remove_timeline_items(g: &mut Inner, ids: &[String]) -> Result<(), String> {
    let mut staged = g.project.clone();
    delete_timeline_items(&mut staged, ids)?;
    edit(g, |project| {
        *project = staged;
        Ok(())
    })
}

/// How many clips the clipboard holds, so the UI can enable/disable Paste.
#[tauri::command]
fn clipboard_size(st: State<AppState>) -> usize {
    st.lock().clipboard.clips.len()
}

/// Inspect the clipboard contents, for diagnosing why paste appears to do nothing.
/// Test affordance, deliberately NOT registered: no UI calls it.
#[allow(dead_code)]
fn debug_clipboard(st: State<AppState>) -> serde_json::Value {
    let g = st.lock();
    serde_json::json!({
        "count": g.clipboard.clips.len(),
        "anchor": g.clipboard.anchor_frame,
        "ids": g.clipboard.clips.iter().map(|c| c.id.clone()).collect::<Vec<_>>(),
    })
}

/// List audio input devices. Never call this on the show thread.
#[tauri::command]
async fn ltc_devices() -> Result<serde_json::Value, String> {
    // Device enumeration touches CoreAudio and can block for seconds (it has hung
    // outright on this host with a Bluetooth default output). It must not run on
    // the IPC thread, otherwise the reply never arrives and the UI shows an empty
    // device list with no error.
    let list = tauri::async_runtime::spawn_blocking(|| {
        showcore::ltc_capture::devices()
    })
    .await
    .map_err(|e| format!("enumeration task failed: {e}"))?;
    Ok(serde_json::json!(list
        .into_iter()
        .map(|(n, ch, sr)| serde_json::json!({
            "name": n, "channels": ch, "sample_rate": sr
        }))
        .collect::<Vec<_>>()))
}

/// Start listening for LTC on an input device.
#[tauri::command]
async fn ltc_start(st: State<'_, AppState>, device: String, chase: Option<bool>) -> Result<serde_json::Value, String> {
    let inner = st.inner.clone();
    let lifecycle = st.ltc_lifecycle.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _lifecycle = lifecycle.lock().map_err(|error| error.to_string())?;
        let (rate, media_revision) = {
            let g = inner.lock().unwrap();
            (g.project.rate, g.media_revision)
        };
        let cap = showcore::ltc_capture::LtcCapture::start(&device, rate)?;
        let info = serde_json::json!({
            "device": cap.device_name, "sample_rate": cap.sample_rate, "channels": cap.channels,
        });
        let previous = {
            let mut g = inner.lock().unwrap();
            if g.project.rate != rate || g.media_revision != media_revision {
                return Err("Project đã đổi trong lúc mở đầu vào LTC.".into());
            }
            g.set_ltc_drive(chase.unwrap_or(false));
            g.ltc_capture.replace(cap)
        };
        drop(previous);
        Ok(info)
    }).await.map_err(|error| error.to_string())?
}

#[tauri::command]
async fn ltc_stop(st: State<'_, AppState>) -> Result<(), String> {
    let inner = st.inner.clone();
    let lifecycle = st.ltc_lifecycle.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _lifecycle = lifecycle.lock().map_err(|error| error.to_string())?;
        let capture = {
            let mut g = inner.lock().unwrap();
            g.set_ltc_drive(false);
            g.ltc_capture.take()
        };
        drop(capture);
        Ok(())
    }).await.map_err(|error| error.to_string())?
}

#[tauri::command]
fn ltc_set_chase(st: State<AppState>, enabled: bool) {
    let mut g = st.lock();
    if enabled && g.ltc_capture.is_none() { return; }
    if g.chase_enabled != enabled { g.set_ltc_drive(enabled); }
    if g.project.ltc.chase != enabled {
        g.project.ltc.chase = enabled;
        g.touch_performance();
    }
}

/// Persist which device the operator chose.
#[tauri::command]
fn ltc_set_device(st: State<AppState>, device: String) {
    let mut g = st.lock();
    g.project.ltc.device = device;
    g.touch_performance();
}

/// Read the persisted LTC configuration (used when a project opens).
#[tauri::command]
fn ltc_config(st: State<AppState>) -> serde_json::Value {
    let g = st.lock();
    serde_json::json!({
        "device": g.project.ltc.device,
        "chase": g.project.ltc.chase,
        "jump_threshold": g.project.ltc.jump_threshold,
        "lock_threshold": g.project.ltc.lock_threshold,
        "max_slew": g.project.ltc.max_slew,
    })
}

/// Current timecode state for the UI.
#[tauri::command]
fn ltc_status(st: State<AppState>) -> serde_json::Value {
    let g = st.lock();
    match &g.ltc_capture {
        Some(c) => {
            let latest = c.state.latest();
            let (peak, waveform) = c.state.waveform();
            serde_json::json!({
                "running": true,
                "chase": g.chase_enabled,
                "device": c.device_name,
                "sample_rate": c.sample_rate,
                "channels": c.channels,
                "timecode": latest.as_ref().map(|f| f.to_string_tc()),
                "frames": c.state.total(),
                "rejected": c.state.rejected(),
                "live": c.state.is_live(500),
                "peak": peak,
                "waveform": waveform,
                "chase_state": format!("{:?}", g.engine.chase_state()),
            })
        }
        None => serde_json::json!({
            "running": false, "chase": false,
            "timecode": null, "frames": 0, "rejected": 0, "live": false, "peak": 0.0,
            "waveform": [],
            "chase_state": "Idle",
        }),
    }
}

#[tauri::command]
fn can_undo(st: State<AppState>) -> serde_json::Value {
    let g = st.lock();
    serde_json::json!({ "undo": g.history.can_undo(), "redo": g.history.can_redo(),
                        "depth": g.history.depth() })
}

#[tauri::command]
fn undo(st: State<AppState>) -> bool {
    let mut g = st.lock();
    let cur = g.project.clone();
    if let Some(prev) = g.history.undo(&cur) {
        if prev.media != cur.media {
            g.media_revision = g.media_revision.wrapping_add(1);
            g.stop_library_preview();
        }
        g.project = prev;
        g.sync_project_rate();
        let s = g.project.clone();
        g.engine.replace_project(s);
        touch(&mut g);
        g.sync_timeline_audio();
        true
    } else { false }
}

#[tauri::command]
fn redo(st: State<AppState>) -> bool {
    let mut g = st.lock();
    let cur = g.project.clone();
    if let Some(next) = g.history.redo(&cur) {
        if next.media != cur.media {
            g.media_revision = g.media_revision.wrapping_add(1);
            g.stop_library_preview();
        }
        g.project = next;
        g.sync_project_rate();
        let s = g.project.clone();
        g.engine.replace_project(s);
        touch(&mut g);
        g.sync_timeline_audio();
        true
    } else { false }
}

#[tauri::command]
fn quit_now(app: tauri::AppHandle) -> Result<(), String> {
    if app.state::<SaveAsState>().busy() { return Err("Đang lưu project.".into()); }
    if block_document_quit(&app) { return Err("Đang xuất tài liệu.".into()); }
    if let Some(st) = app.try_state::<AppState>() {
        st.lock().dirty = false;
    }
    app.exit(0);
    Ok(())
}

#[tauri::command]
fn project_status(st: State<AppState>) -> serde_json::Value {
    let g = st.lock();
    serde_json::json!({
        "package": g.package.as_ref().filter(|p| !g.is_scratch(p)).map(|p| p.display().to_string()),
        "dirty": g.dirty,
        "revision": g.revision.to_string(),
        "name": g.project.name,
        "cue_count": g.project.cues.len(),
        "media_count": g.project.media.len(),
        "rate": format!("{}", g.project.rate),
        "drop_frame": g.project.drop_frame,
    })
}

fn require_project_revision(g: &Inner, confirmed: Option<&str>) -> Result<(), String> {
    if confirmed.and_then(|token| token.parse::<u64>().ok()) == Some(g.revision) {
        Ok(())
    } else {
        Err("Project đã thay đổi. Hãy kiểm tra và xác nhận lại.".into())
    }
}

/// New empty project, conditional on the revision seen by the caller.
#[tauri::command]
fn new_project(st: State<AppState>, name: String, revision: String) -> Result<(), String> {
    replace_with_new_project(&mut st.lock(), name, Some(&revision))
}

fn replace_with_new_project(g: &mut Inner, name: String, confirmed: Option<&str>) -> Result<(), String> {
    require_project_revision(g, confirmed)?;
    let mut p = Project::new(if name.is_empty() { "Untitled".to_string() } else { name });
    if let Some(o) = p.osc_outputs.first_mut() { o.enabled = true; }
    g.project = p;
    let snapshot = g.project.clone();
    g.engine.replace_project(snapshot);
    // A new project must be a new world: no song, cue, audio voice or preview
    // from the previous document may survive. Without this, a fresh project kept
    // playing the music of the one before it.
    g.engine.stop();
    g.engine.play_song(None);
    g.engine.clear_playheads();
    g.sync_project_rate();
    g.clear_audio_context();
    g.package = None;
    g.saved_hash = None;
    g.dirty = false;
    g.history.clear();
    g.revision = g.revision.wrapping_add(1);
    g.media_revision = g.media_revision.wrapping_add(1);
    g.reset_learn();
    Ok(())
}

/// Autosave the current session without touching the user's document.
/// Test affordance, deliberately NOT registered: no UI calls it.
#[allow(dead_code)]
fn autosave_now(st: State<AppState>, autosave: State<autosave::AutosaveWorker>) -> Result<Option<String>, String> {
    let snapshot = {
        let g = st.lock();
        let pkg = g.package.clone().unwrap_or_else(|| g.recovery_scratch());
        autosave.snapshot(pkg, &g.project, g.saved_hash.as_deref())
    };
    autosave.write_and_wait(snapshot).map(|path| path.map(|path| path.display().to_string()))
}

fn recovery_package(package: Option<std::path::PathBuf>, scratch: &std::path::Path)
    -> Option<std::path::PathBuf>
{
    let path = package.unwrap_or_else(|| scratch.to_owned());
    showcore::persist::autosave_is_newer(&path).then_some(path)
}

fn recovery_destination(
    package: Option<std::path::PathBuf>, scratch: std::path::PathBuf,
    dirty: bool, session: Option<&session_files::SessionFiles>,
) -> Option<std::path::PathBuf> {
    if let Some(path) = recovery_package(package.clone(), &scratch) {
        return Some(path);
    }
    if dirty { return None; }
    // A newer untitled draft can follow a named project. Keep older scratch
    // work out of this launch after the operator explicitly opens another file.
    let after = package.as_ref().and_then(|_| session?.remembered_at());
    [scratch, unsaved_autosave_dir(), legacy_unsaved_media_dir()].into_iter()
        .filter_map(|path| {
            let modified = path.join("autosave/session.json").metadata().ok()?.modified().ok()?;
            if after.is_some_and(|after| modified < after) { return None; }
            recovery_package(None, &path).map(|path| (modified, path))
        })
        .max_by_key(|(modified, _)| *modified)
        .map(|(_, path)| path)
}

#[tauri::command]
async fn recovery_available(st: State<'_, AppState>) -> Result<bool, String> {
    let (package, scratch, dirty, session, revision) = {
        let g = st.lock();
        (g.package.clone(), g.recovery_scratch(), g.dirty, g.session.clone(), g.revision)
    };
    let checked_package = package.clone();
    // Reading and hashing recovery data must not block the event loop or hold the app lock.
    let available = tauri::async_runtime::spawn_blocking(move || {
        recovery_destination(package, scratch, dirty, session.as_ref()).is_some()
    }).await.map_err(|error| error.to_string())?;
    if !available { return Ok(false); }
    let g = st.lock();
    Ok(g.revision == revision && g.package == checked_package && g.dirty == dirty)
}

#[tauri::command]
fn recover_from_autosave(st: State<AppState>) -> Result<(), String> {
    let (package, scratch, dirty, session, revision) = {
        let g = st.lock();
        (g.package.clone(), g.recovery_scratch(), g.dirty, g.session.clone(), g.revision.to_string())
    };
    let pkg = recovery_destination(package, scratch, dirty, session.as_ref())
        .ok_or("Không tìm thấy bản khôi phục mới hơn")?;
    let l = showcore::persist::recover_autosave(&pkg).map_err(|e| e.to_string())?;
    let mut g = st.lock();
    require_project_revision(&g, Some(&revision))?;
    g.engine.stop_playing();
    g.engine.clear_playheads();
    g.clear_audio_context();
    g.project = l.project;
    if g.package.as_ref() != Some(&pkg) { g.saved_hash = None; }
    g.package = Some(pkg);
    g.history.clear();
    g.media_revision = g.media_revision.wrapping_add(1);
    g.sync_project_rate();
    g.reset_learn();
    let snapshot = g.project.clone();
    g.engine.replace_project(snapshot);
    touch(&mut g);
    Ok(())
}

fn unsaved_autosave_dir() -> std::path::PathBuf {
    std::env::temp_dir().join("showcontrol-autosave-unsaved.showproj")
}

fn legacy_unsaved_media_dir() -> std::path::PathBuf {
    std::env::temp_dir().join("showcontrol-untitled.showproj")
}

/// Delete the project file from disk by moving it to the Trash.
///
/// Moving to the Trash is reversible, which matters because this is one click away
/// from the File menu. The caller confirms first; this only performs the move.
#[tauri::command]
fn delete_project_file(st: State<AppState>, revision: String) -> Result<String, String> {
    let pkg = {
        let g = st.lock();
        require_project_revision(&g, Some(&revision))?;
        g.package.clone().ok_or("chưa có file nào để xoá")?
    };
    if !pkg.exists() {
        return Err(format!("không tìm thấy {}", pkg.display()));
    }
    let name = pkg.file_name().map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| pkg.display().to_string());
    trash::delete(&pkg).map_err(|e| e.to_string())?;
    let mut g = st.lock();
    // The document it represented is gone: forget the path so the next save asks
    // for a new one instead of writing into a trashed folder.
    if g.package.as_ref() == Some(&pkg) { g.package = None; }
    Ok(name)
}

/// Set the music bus trim, in dB. The mixer clamps to [-60, +6].
#[tauri::command]
fn set_master_db(st: State<AppState>, db: f32) -> f32 {
    // Atomic cell: dragging the slider must never contend with the audio thread.
    let handle = { st.lock().mixer_handle.clone() };
    handle.set_master_db_now(db);
    handle.master_db_now()
}

#[tauri::command]
fn get_master_db(st: State<AppState>) -> f32 {
    let handle = { st.lock().mixer_handle.clone() };
    handle.master_db_now()
}

/// Name a project after the file it lives in.
///
/// The document title is the file name: creating "A1" and then seeing "Untitled" in
/// the title bar made the app look like it had not saved. Any extension is dropped so
/// `A1.showproj` reads as `A1`.
fn project_name_for(path: &std::path::Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Untitled".into())
}

#[tauri::command]
async fn save_and_quit(app: tauri::AppHandle, path: Option<String>) -> Result<(), String> {
    if app.state::<SaveAsState>().busy() { return Err("Đang lưu project.".into()); }
    if block_document_quit(&app) { return Err("Đang xuất tài liệu.".into()); }
    tauri::async_runtime::spawn_blocking(move || {
        let st = app.state::<AppState>();
        let autosave = app.state::<autosave::AutosaveWorker>();
        let (path, dirty, session) = {
            let mut g = st.lock();
            let destination = path.map(std::path::PathBuf::from)
                .or_else(|| g.package.clone().filter(|path| !g.is_scratch(path)));
            if g.dirty && destination.is_none() { return Err("Hãy chọn nơi lưu project.".into()); }
            finish_recording_for_quit(&mut g)?;
            if g.dirty && destination.is_none() { return Err("Hãy chọn nơi lưu project.".into()); }
            (destination, g.dirty, g.session.clone())
        };
        if let Some(path) = path {
            if dirty {
                save_project_at(&st, path, &autosave, |_| Ok(()))?;
            } else {
                remember_saved_project(session.as_ref(), &path)?;
            }
        }
        app.exit(0);
        Ok(())
    }).await.map_err(|error| error.to_string())?
}

fn finish_recording_for_quit(g: &mut Inner) -> Result<(), String> {
    let mut touched = resolume_capture::flush_connects(g, 0.0, true);
    let mut error = None;
    if g.engine.midi_recording() {
        touched |= resolume_capture::flush_opacity(g, f64::INFINITY);
        g.opacity_takes.clear();
        let song = g.project.active_folder_id.clone();
        let frame = g.engine.playhead(&song);
        let gestures = g.engine.flush_midi_recording(frame);
        g.engine.set_midi_recording(false);
        g.open_presses.clear();
        for gesture in gestures {
            match showcore::midi_record::apply(&mut g.project, &song, &gesture) {
                Ok(block) => touched |= block.is_some(),
                Err(e) => { error.get_or_insert_with(|| e.to_string()); }
            }
        }
    }
    if touched { g.touch_performance(); }
    error.map_or(Ok(()), Err)
}

#[tauri::command]
fn load_project(st: State<AppState>, path: String, revision: String) -> Result<Vec<showcore::anchor_audit::AnchorRow>, String> {
    let _save = st.save_operation.lock().map_err(|e| e.to_string())?;
    require_project_revision(&st.lock(), Some(&revision))?;
    let l = showcore::load_package(std::path::Path::new(&path)).map_err(|e| e.to_string())?;
    let anchors = showcore::anchor_audit::list(&l.project);
    let saved_hash = showcore::persist::project_content_hash(&l.project).map_err(|e| e.to_string())?;
    let mut g = st.lock();
    require_project_revision(&g, Some(&revision))?;
    let path = std::path::PathBuf::from(path);
    remember_saved_project(g.session.as_ref(), &path)?;
    install_saved_project(&mut g, l.project, path, saved_hash);
    Ok(anchors)
}

fn install_saved_project(g: &mut Inner, project: Project, path: std::path::PathBuf, saved_hash: String) {
    g.engine.stop_playing();
    g.engine.clear_playheads();
    g.clear_audio_context();
    g.project = project;
    g.saved_hash = Some(saved_hash);
    // The opened file becomes the document. Without this the app still believed it
    // had no file, so "Lưu" fell through to the "choose a name" branch and asked to
    // save as a new project instead of writing back to the file just opened.
    g.project.name = project_name_for(&path);
    g.package = Some(path);
    // The UI must discard waveforms from the previous document.
    g.media_revision = g.media_revision.wrapping_add(1);
    g.history.clear();
    g.dirty = false;
    g.revision = g.revision.wrapping_add(1);
    g.sync_project_rate();
    g.reset_learn();
    let snapshot = g.project.clone();
    g.engine.replace_project(snapshot);
}

#[derive(serde::Serialize)]
struct MediaDto {
    id: String,
    name: String,
    duration_secs: f64,
    sample_rate: u32,
    /// True when the referenced file cannot be found on disk.
    #[serde(default)]
    missing: bool,
}

#[tauri::command]
fn library(st: State<AppState>) -> Vec<MediaDto> {
    let (pkg, media) = {
        let g = st.lock();
        (g.package.clone(), g.project.media.clone())
    };
    media.iter().map(|m| MediaDto {
        id: m.id.clone(),
        name: m.name.clone(),
        duration_secs: m.duration_secs,
        sample_rate: m.sample_rate,
        // A reference whose file cannot be found is still listed. Dropping it
        // would take the audio appearances with it and lose the trim.
        missing: pkg.as_ref().map(|p| showcore::media::is_missing(p, m)).unwrap_or(true),
    }).collect()
}

#[tauri::command]
fn remove_media(st: State<AppState>, media_id: String, media_revision: u64, clip_ids: Option<Vec<String>>) -> Result<(), String> {
    let _lifecycle = st.audio_lifecycle.lock().map_err(|error| error.to_string())?;
    let mut g = st.lock();
    if media_revision != g.media_revision {
        return Err("Thư viện đã thay đổi. Hãy chọn lại bài cần gỡ.".into());
    }
    remove_library_media(&mut g, &media_id, &clip_ids.unwrap_or_default())
}

fn remove_library_media(g: &mut Inner, media_id: &str, confirmed: &[String]) -> Result<(), String> {
    let index = g.project.media.iter().position(|media| media.id == media_id)
        .ok_or("Không tìm thấy bài trong thư viện nhạc.")?;
    let mut expected = confirmed.to_vec();
    expected.sort();
    let mut actual = Vec::new();
    for clip in g.project.clips.values().filter(|c| c.media_id.as_deref() == Some(media_id)) {
        check_unlocked(&g.project, clip.folder_id.as_deref().unwrap_or(&g.project.active_folder_id), &clip.track)?;
        actual.push(clip.id.clone());
    }
    actual.sort();
    if actual != expected {
        return Err("Các clip trên timeline đã thay đổi. Hãy chọn lại file nhạc.".into());
    }
    if g.preview_media_id.as_deref() == Some(media_id) {
        g.stop_library_preview();
    }
    // One undo restores the library reference and its audio clips together.
    edit(g, |project| {
        for id in actual { project.clips.remove(&id); }
        project.media.remove(index);
        project.revision += 1;
        Ok(())
    })?;
    g.media_revision = g.media_revision.wrapping_add(1);
    Ok(())
}

/// Point an existing media reference at a replacement file.
///
/// The reference keeps its **id**, so every audio appearance keeps pointing at
/// it: no instance is created, deleted, moved or retrimmed. Only the file the id
/// resolves to changes, which is exactly what "relink" should mean.
#[tauri::command]
async fn relink_media(st: State<'_, AppState>, media_id: String, path: String) -> Result<MediaDto, String> {
    let state = st.inner.clone();
    tauri::async_runtime::spawn_blocking(move || {
        relink_media_with(&state, media_id, path, |package, source| {
            showcore::media::import_file(package, source, analyze_audio).map_err(|error| error.to_string())
        })
    }).await.map_err(|error| error.to_string())?
}

fn relink_media_with(
    state: &Mutex<Inner>, media_id: String, path: String,
    prepare: impl FnOnce(&std::path::Path, &std::path::Path) -> Result<showcore::media::Imported, String>,
) -> Result<MediaDto, String> {
    let (pkg, revision) = {
        let g = state.lock().map_err(|error| error.to_string())?;
        if g.project.clips.values().any(|c| c.media_id.as_ref() == Some(&media_id)
            && g.project.song_locked(c.folder_id.as_deref().unwrap_or(&g.project.active_folder_id))) {
            return Err("Nhạc này đang dùng trong bài đã khóa.".into());
        }
        (g.package.clone().ok_or("no project package open")?, g.revision)
    };
    let src = std::path::PathBuf::from(&path);
    if !src.exists() { return Err(format!("file not found: {path}")); }

    let (staging, imported) = prepare_media(&pkg, &src, prepare)?;

    let mut out = None;
    {
        let mut g = state.lock().map_err(|error| error.to_string())?;
        if g.revision != revision || g.package.as_ref() != Some(&pkg) {
            return Err("Project đã thay đổi trong lúc chọn lại media.".into());
        }
        let new_dur = imported.media.duration_secs;
        let new_rel = imported.media.relative_path.clone();
        let new_sha = imported.media.sha256.clone();
        let new_orig = imported.media.original_path.clone();
        if let Some(m) = g.project.media.iter_mut().find(|m| m.id == media_id) {
            showcore::media::publish_prepared(staging.path(), &pkg, &imported.media)
                .map_err(|error| error.to_string())?;
            // Keep id and display name: the operator relinked "Em.mp3", they did
            // not rename it. Duration/sample rate follow the new file.
            m.relative_path = new_rel;
            m.sha256 = new_sha;
            m.original_path = new_orig;
            m.duration_secs = new_dur;
            m.sample_rate = imported.media.sample_rate;
            out = Some(MediaDto {
                id: m.id.clone(), name: m.name.clone(),
                duration_secs: m.duration_secs, sample_rate: m.sample_rate, missing: false,
            });
        }
        if out.is_some() {
            g.media_revision = g.media_revision.wrapping_add(1);
            touch(&mut g);
        }
    }
    out.ok_or_else(|| format!("no media {media_id}"))
}

/// Import audio into the current package. Returns the media entry.
#[tauri::command]
async fn import_media(st: State<'_, AppState>, path: String) -> Result<MediaDto, String> {
    let state = st.inner.clone();
    tauri::async_runtime::spawn_blocking(move || {
        import_media_with(&state, path, |package, source| {
            showcore::media::import_file(package, source, analyze_audio).map_err(|error| error.to_string())
        })
    }).await.map_err(|error| error.to_string())?
}

fn import_media_with(
    state: &Mutex<Inner>, path: String,
    prepare: impl FnOnce(&std::path::Path, &std::path::Path) -> Result<showcore::media::Imported, String>,
) -> Result<MediaDto, String> {
    let (original, pkg, revision) = {
        let g = state.lock().map_err(|error| error.to_string())?;
        let original = g.package.clone();
        let pkg = original.clone().unwrap_or_else(|| g.recovery_scratch());
        (original, pkg, g.revision)
    };
    let src = std::path::PathBuf::from(&path);
    let (staging, imported) = prepare_media(&pkg, &src, prepare)?;
    let m = imported.media;
    {
        let mut g = state.lock().map_err(|error| error.to_string())?;
        if g.revision != revision || g.package != original {
            return Err("Project đã thay đổi trong lúc nhập media.".into());
        }
        showcore::media::publish_prepared(staging.path(), &pkg, &m)
            .map_err(|error| error.to_string())?;
        if !g.project.media.iter().any(|x| x.id == m.id) {
            g.project.media.push(m.clone());
        }
        g.package = Some(pkg);
        g.media_revision = g.media_revision.wrapping_add(1);
        touch(&mut g);
    }
    Ok(MediaDto {
        id: m.id, name: m.name, duration_secs: m.duration_secs, sample_rate: m.sample_rate,
        missing: false,
    })
}

fn prepare_media(
    package: &std::path::Path, source: &std::path::Path,
    prepare: impl FnOnce(&std::path::Path, &std::path::Path) -> Result<showcore::media::Imported, String>,
) -> Result<(tempfile::TempDir, showcore::media::Imported), String> {
    let directory = package.canonicalize().unwrap_or_else(|_| package.to_owned());
    let parent = directory.parent().filter(|folder| !folder.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."));
    std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let staging = tempfile::Builder::new().prefix(".showproj-media-").tempdir_in(parent)
        .map_err(|error| error.to_string())?;
    let media = prepare(staging.path(), source)?;
    Ok((staging, media))
}

fn analyze_audio(path: &std::path::Path) -> Result<(PeakPyramid, u32, u16, f64), String> {
    let mut fs = showcore::audio::decode::FileSource::open(path).map_err(|e| e.to_string())?;
    let info = fs.info().clone();
    let ch = info.channels.max(1) as usize;
    let mut peaks = showcore::audio::peak::PeakBuilder::new(info.total_frames, 8192);
    let mut buf = vec![0.0f32; 8192 * ch];
    loop {
        let n = fs.read(&mut buf, 8192);
        if n == 0 { break; }
        for frame in buf[..n * ch].chunks_exact(ch) {
            peaks.push(frame.iter().sum::<f32>() / ch as f32);
        }
    }
    let pyramid = peaks.finish(info.sample_rate);
    let duration = pyramid.duration_secs();
    Ok((pyramid, info.sample_rate, info.channels, duration))
}

/// None means the requested project or media changed while loading.
#[tauri::command]
async fn waveform(st: State<'_, AppState>, media_id: String, px: usize) -> Result<Option<Vec<[f32; 2]>>, String> {
    let state = st.inner.clone();
    tauri::async_runtime::spawn_blocking(move || waveform_data(&state, &media_id, px))
        .await.map_err(|error| error.to_string())?
}

fn waveform_data(state: &Mutex<Inner>, media_id: &str, px: usize) -> Result<Option<Vec<[f32; 2]>>, String> {
    let (package, media, revision) = {
        let g = state.lock().map_err(|error| error.to_string())?;
        let Some(media) = g.project.media.iter().find(|media| media.id == media_id) else { return Ok(None) };
        let Some(package) = g.package.clone() else { return Ok(None) };
        (package, media.clone(), g.media_revision)
    };
    let pyramid = showcore::media::load_or_build_pyramid(&package, &media, analyze_audio)
        .map_err(|error| error.to_string())?;
    let current = state.lock().map_err(|error| error.to_string())?.media_revision;
    if current != revision { return Ok(None); }
    Ok(Some(pyramid.map_or_else(Vec::new, |p| {
        p.query(0, p.total_frames(), px.clamp(8, 20_000)).into_iter().map(|(a, b)| [a, b]).collect()
    })))
}

/// Place a media clip on the timeline at a frame, and cue the mixer to play it.
#[tauri::command]
fn place_audio(st: State<AppState>, media_id: String, track: String, start_frame: u64) -> Result<String, String> {
    let (media, pkg, revision) = {
        let g = st.lock();
        let media = g.project.media.iter().find(|m| m.id == media_id).cloned()
            .ok_or_else(|| format!("no media {media_id}"))?;
        (media, g.package.clone().ok_or("no package")?, g.revision.to_string())
    };
    if showcore::media::resolve(&pkg, &media).is_none() {
        return Err("media file missing".into());
    }
    let mut g = st.lock();
    require_project_revision(&g, Some(&revision))?;
    let fps = g.project.rate.as_f64();
    if !g.project.lane_accepts(&track) {
        return Err("lane is locked or missing".into());
    }
    let mut id = String::new();
    // Routed through `edit` so the revision bumps (the UI refetches on revision)
    // and the engine is refreshed. Writing `clips` directly used to leave a placed
    // file invisible until some unrelated edit happened.
    edit(&mut g, |p| {
        id = p.place_audio(&media_id, &track, start_frame, fps).map_err(|e| e.to_string())?;
        Ok(())
    })?;
    Ok(id)
}

/// Start audible playback: attach the device, hand the mixer over, publish the clock.
///
/// `device` is the operator's choice of output, by name. It is remembered on the
/// shell so a later `play` reopens the same soundcard instead of silently falling
/// back to the system default. `None` keeps the current choice.
#[tauri::command]
fn audio_start(st: State<AppState>, device: Option<String>) -> Result<bool, String> {
    if let Some(d) = device {
        let d = d.trim().to_string();
        let mut g = st.lock();
        g.audio_device = if d.is_empty() { None } else { Some(d) };
    }
    start_audio(&st)?;
    Ok(true)
}

/// Open the configured output and hand it the mixer.
///
/// Activation and device opening happen with the app lock released. On macOS
/// opening a Bluetooth headset means first asking CoreAudio to route to it, which
/// can take tens of milliseconds; the tick thread wants that same lock every few
/// milliseconds, so holding it here would stutter the show.
fn start_audio(st: &State<AppState>) -> Result<(), String> {
    let _lifecycle = st.audio_lifecycle.lock().map_err(|error| error.to_string())?;
    start_audio_locked(st)
}

fn start_audio_locked(st: &State<AppState>) -> Result<(), String> {
    use showcore::audio::{AudioBackend as _, AudioSink};
    let (wanted, mixer, buffered, old_worker) = {
        let mut g = st.lock();
        if g.engine.has_audio() { return Ok(()); }
        if let Some(bridge) = g.audio_bridge.take() { bridge.set_running(false); }
        g.preview_media_id = None;
        (g.audio_device.clone(), g.mixer_handle.clone(), g.buffered_audio_enabled, g.audio_worker.take())
    };
    if let Some(worker) = old_worker { worker.join(); }
    mixer.inner_mut().clear_preview();

    let mut backend = open_backend(wanted.as_deref())?;
    let bridge = AudioBridge::new();
    let (sink, worker): (Box<dyn AudioSink>, _) = if buffered {
        let epoch = showcore::audio::ring::Epoch::default();
        let (ahead, sink) = showcore::audio::buffered::buffered_output(
            bridge.clone(), epoch.clone(), backend.describe().channels,
        );
        let worker = buffered_audio::Worker::start(ahead, epoch, mixer)
            .map_err(|error| error.to_string())?;
        (Box::new(sink), Some(worker))
    } else {
        (Box::new(bridge.sink(mixer)), None)
    };
    if let Err(error) = backend.start(sink) {
        if let Some(worker) = worker { worker.join(); }
        return Err(error.to_string());
    }

    let mut g = st.lock();
    if worker.is_none() {
        let mut mixer = g.mixer_handle.inner_mut();
        let quality = mixer.quality();
        mixer.set_device_rate(backend.describe().sample_rate, quality);
    }
    g.audio_worker = worker;
    g.audio_bridge = Some(bridge.clone());
    g.sync_timeline_audio();
    g.audio_device = Some(backend.describe().name);
    g.engine.attach_audio(Box::new(backend)).map_err(|error| error.to_string())?;
    g.publish_audio_position();
    bridge.set_running(true);
    g.set_audible_now();
    Ok(())
}

type CpalBackend = showcore::audio::backend::cpal_backend::CpalBackend;

/// Open the output device `wanted`, or the system default for `None`.
#[cfg(target_os = "macos")]
fn open_backend(wanted: Option<&str>) -> Result<CpalBackend, String> {
    use showcore::audio::AudioBackend as _;
    let Some(name) = wanted else {
        return CpalBackend::open_default().map_err(|e| e.to_string());
    };
    // macOS exposes a device's stream formats only while it is the active output,
    // so an inactive Bluetooth headset cannot be opened directly. Routing to it
    // activates it; cpal then opens the default device.
    crate::audio_mac::set_default_output(name)?;
    let mut last = String::from("thiết bị chưa sẵn sàng");
    for _ in 0..8 {
        match CpalBackend::open_default() {
            Ok(b) => {
                let actual = b.describe().name;
                if actual == name { return Ok(b); }
                last = format!("hệ thống vẫn đang phát qua {actual}");
            }
            Err(e) => last = e.to_string(),
        }
        std::thread::sleep(std::time::Duration::from_millis(80));
    }
    Err(format!("không mở được “{name}”: {last}"))
}

#[cfg(not(target_os = "macos"))]
fn open_backend(wanted: Option<&str>) -> Result<CpalBackend, String> {
    match wanted {
        Some(name) => CpalBackend::open_named_with_timeout(
            name, std::time::Duration::from_millis(800)),
        None => CpalBackend::open_default(),
    }.map_err(|e| e.to_string())
}

/// Every output device the host can see.
///
/// On macOS this asks CoreAudio, not cpal: cpal hides a device macOS is not
/// currently routing to, which is every Bluetooth headset before it is picked.
#[cfg(target_os = "macos")]
fn list_output_devices() -> Vec<String> { crate::audio_mac::output_names() }

#[cfg(not(target_os = "macos"))]
fn list_output_devices() -> Vec<String> {
    // Enumeration is timed and never runs on the show thread; a hung core audio
    // daemon yields an empty list, not a freeze.
    showcore::audio::backend::cpal_backend::output_device_names(
        std::time::Duration::from_millis(800))
}

#[tauri::command]
fn audio_devices() -> Vec<String> { list_output_devices() }

/// Pick the output device. Applies immediately when audio is running.
#[tauri::command]
fn audio_set_device(st: State<AppState>, device: Option<String>) -> Result<(), String> {
    let wanted = device.map(|d| d.trim().to_string()).filter(|d| !d.is_empty());
    let _lifecycle = st.audio_lifecycle.lock().map_err(|error| error.to_string())?;
    {
        let mut g = st.lock();
        if g.audio_device == wanted && g.engine.has_audio() { return Ok(()); }
        g.stop_library_preview();
        g.audio_device = wanted;
        if !g.engine.has_audio() { return Ok(()); }
        // Close the old stream, then reopen on the new device.
        if let Some(b) = g.audio_bridge.take() { b.set_running(false); }
        g.engine.detach_audio();
    }
    start_audio_locked(&st)
}

#[tauri::command]
fn audio_add_clip(st: State<AppState>, clip_id: String) -> Result<(), String> {
    let mut g = st.lock();
    if g.audio_bridge.is_none() { return Err("audio not started".into()); }
    if !g.project.clips.contains_key(&clip_id) { return Err(format!("no clip {clip_id}")); }
    // Idempotent: the reconcile updates an existing voice instead of stacking a
    // second decoder for the same clip. Registering the same clip twice used to
    // double its gain and produce the "rè" the operator reported.
    g.sync_timeline_audio();
    Ok(())
}

/// Start the OSC listener. Explicit operator action only; a failure is returned
/// as an error string, never as a blocking dialog.
#[tauri::command]
fn osc_listen_start(st: State<AppState>, host: String, port: u16) -> Result<(), String> {
    let mut g = st.lock();
    g.engine.start_osc_listener(&host, port)
}

#[tauri::command]
fn osc_listen_stop(st: State<AppState>) {
    st.lock().engine.stop_osc_listener();
}

#[tauri::command]
fn osc_listen_status(st: State<AppState>) -> serde_json::Value {
    let g = st.lock();
    match g.engine.osc_listener_status() {
        Some(s) => serde_json::json!({
            "state": match s.state {
                showcore::osc_in::ListenerState::Stopped => "stopped",
                showcore::osc_in::ListenerState::Starting => "starting",
                showcore::osc_in::ListenerState::Listening => "listening",
                showcore::osc_in::ListenerState::Failed => "failed",
            },
            "bind": s.bind_addr.map(|a| a.to_string()),
            "received": s.received,
            "dropped": s.dropped,
            "decode_errors": s.decode_errors,
            "filtered": s.filtered,
            "last_error": s.last_error,
        }),
        None => serde_json::json!({ "state": "off" }),
    }
}

#[tauri::command]
fn osc_in_log(st: State<AppState>) -> serde_json::Value {
    let g = st.lock();
    let events: Vec<serde_json::Value> = g.engine.osc_in_log().iter().rev().take(50).map(|e| {
        let args: Vec<String> = e.args.iter().map(|a| match a {
            showcore::osc_in::OscArgValue::Int(v) => format!("{v}"),
            showcore::osc_in::OscArgValue::Float(v) => format!("{v:.3}"),
            showcore::osc_in::OscArgValue::Str(v) => format!("\"{v}\""),
            showcore::osc_in::OscArgValue::Bool(v) => format!("{v}"),
            showcore::osc_in::OscArgValue::Nil => "nil".into(),
            showcore::osc_in::OscArgValue::Unsupported => "khác".into(),
        }).collect();
        serde_json::json!({
            "t": (e.at_secs * 1000.0).round() / 1000.0,
            "address": e.address,
            "args": args,
        })
    }).collect();
    serde_json::json!({ "count": g.engine.osc_in_log().len(), "recent": events })
}

#[derive(serde::Serialize)]
struct BindingDto {
    address: String,
    action: String,
    trigger: String,
    enabled: bool,
}

fn bindings_of(g: &Inner) -> Vec<BindingDto> {
    g.engine.osc_map().bindings().iter().map(|b| BindingDto {
        address: b.address.clone(),
        action: b.action.label(),
        trigger: match b.trigger {
            showcore::osc_map::TriggerOn::EveryMessage => "every",
            showcore::osc_map::TriggerOn::FirstArgTruthy => "truthy",
            showcore::osc_map::TriggerOn::Once => "once",
        }.to_string(),
        enabled: b.enabled,
    }).collect()
}

#[tauri::command]
fn osc_bindings(st: State<AppState>) -> Vec<BindingDto> {
    let g = st.lock();
    bindings_of(&g)
}

/// Bind an OSC address to a transport action. The map is empty by default, so
/// this is the only way inbound OSC can affect the show.
#[tauri::command]
fn osc_bind(st: State<AppState>, address: String, action: String) -> Result<(), String> {
    use showcore::osc_map::{OscAction, OscBinding};
    let act = match action.as_str() {
        "play" => OscAction::Play,
        "pause" => OscAction::Pause,
        "stop" => OscAction::Stop,
        "toggle" => OscAction::TogglePlay,
        other => return Err(format!("unknown action {other}")),
    };
    // The listener drops these before they reach the map, so a binding on one
    // would be a row that can never fire. Refuse it here instead of silently
    // accepting dead configuration.
    if showcore::osc_in::is_telemetry(address.trim()) {
        return Err("địa chỉ .../position là telemetry Resolume, bị bỏ ngay khi nhận — không bind được".into());
    }
    let mut g = st.lock();
    g.engine.osc_map_mut().bind(OscBinding::new(address, act));
    Ok(())
}

#[tauri::command]
fn osc_unbind(st: State<AppState>, address: String) {
    st.lock().engine.osc_map_mut().unbind(&address);
}

#[tauri::command]
fn osc_bind_defaults(st: State<AppState>) {
    let mut g = st.lock();
    let d = showcore::osc_map::OscMap::with_defaults();
    for b in d.bindings().to_vec() { g.engine.osc_map_mut().bind(b); }
}

#[tauri::command]
fn remote_actions(st: State<AppState>) -> Vec<serde_json::Value> {
    let g = st.lock();
    g.engine.remote_actions().iter().rev().take(20).map(|(t, l)| {
        serde_json::json!({ "t": t, "action": l })
    }).collect()
}

/// Audition a Music-library file.
///
/// Rules enforced here rather than in the UI, so every caller obeys them:
///  * refused while the show is playing;
///  * starting a second file stops the first;
///  * the device is started on demand and left running afterwards;
///  * nothing in the document changes (no clip, no cue, no playhead).
#[tauri::command]
fn preview_play(st: State<AppState>, media_id: String, speed: Option<f32>) -> Result<(), String> {
    let _lifecycle = st.audio_lifecycle.lock().map_err(|error| error.to_string())?;
    let mut g = st.lock();
    if !showcore::audio::mixer::preview_allowed(g.engine.clock().state()) {
        return Err("không nghe thử khi show đang PLAY".into());
    }
    let revision = g.media_revision;
    let media = g.project.media.iter().find(|m| m.id == media_id).cloned()
        .ok_or_else(|| format!("no media {media_id}"))?;
    let pkg = g.package.clone().ok_or("no package")?;
    if !g.engine.has_audio() {
        drop(g);
        start_audio_locked(&st)?;
        g = st.lock();
    }
    if g.media_revision != revision || !showcore::audio::mixer::preview_allowed(g.engine.clock().state()) {
        return Err("Bài hoặc trạng thái phát đã đổi. Hãy thử lại.".into());
    }
    let speed = speed.unwrap_or(1.0);
    if let Some(worker) = &g.audio_worker {
        let (reply, result) = std::sync::mpsc::channel();
        worker.preview(buffered_audio::Preview::Start(pkg, media, speed, reply));
        drop(g);
        result.recv().map_err(|_| "yêu cầu nghe thử đã thay đổi")??;
        g = st.lock();
        if g.media_revision != revision || !showcore::audio::mixer::preview_allowed(g.engine.clock().state()) {
            if let Some(worker) = &g.audio_worker { worker.preview(buffered_audio::Preview::Stop); }
            g.preview_media_id = None;
            return Err("Bài hoặc trạng thái phát đã đổi. Hãy thử lại.".into());
        }
    } else {
        let real = showcore::media::resolve(&pkg, &media).ok_or("Không tìm thấy file nhạc.")?;
        let src = showcore::audio::decode::FileSource::open(&real).map_err(|e| e.to_string())?;
        g.mixer_handle.inner_mut().set_preview(Box::new(src), speed)?;
    }
    g.preview_media_id = Some(media_id);
    Ok(())
}

#[tauri::command]
fn preview_stop(st: State<AppState>) {
    let Ok(_lifecycle) = st.audio_lifecycle.lock() else { return };
    st.lock().stop_library_preview();
}

#[tauri::command]
fn preview_speed(st: State<AppState>, speed: f32) -> bool {
    let g = st.lock();
    if let Some(worker) = &g.audio_worker {
        let (reply, result) = std::sync::mpsc::channel();
        worker.speed(speed, reply);
        drop(g);
        result.recv().unwrap_or(false)
    } else {
        g.mixer_handle.inner_mut().set_preview_speed(speed)
    }
}

#[tauri::command]
fn audio_stop(st: State<AppState>) {
    let Ok(_lifecycle) = st.audio_lifecycle.lock() else { return };
    let worker = {
        let mut g = st.lock();
        g.stop_library_preview();
        if let Some(b) = g.audio_bridge.take() { b.set_running(false); }
        g.engine.detach_audio();
        g.audio_worker.take()
    };
    if let Some(worker) = worker { worker.join(); }
}

#[tauri::command]
fn audio_level(st: State<AppState>) -> serde_json::Value {
    let g = st.lock();
    let peak = g.audio_bridge.as_ref().map(|b| b.peak()).unwrap_or(0.0);
    let blocks = g.audio_bridge.as_ref().map(|b| b.blocks()).unwrap_or(0);
    let stale = g.audio_bridge.as_ref().map(|b| b.stale_renders()).unwrap_or(0);
    // Read the counters the callback republishes: polling this every 100 ms used to
    // take the mixer lock four times, and each acquisition that overlapped a
    // callback produced a silent block.
    let (voices, active, preview_voices) = g.mixer_handle.counts_now();
    let resyncs = g.mixer_handle.resyncs_now();
    let misses = g.mixer_handle.try_lock_misses();
    let health = g.engine.audio_health_error();
    let preview_id = if preview_voices > 0 && g.engine.has_audio() && health.is_none() {
        g.preview_media_id.as_deref()
    } else {
        None
    };
    serde_json::json!({
        "peak": peak,
        "blocks": blocks,
        "stale": stale,
        // Show audio and preview are counted separately: a file being auditioned
        // in the library is not part of the timeline, and mixing the two numbers
        // made the voice count jump during a soundcheck.
        "voices": voices,
        // Voices whose window covers the show position right now. This is the
        // observable that proves a moved clip stopped sounding.
        "active": active,
        "preview_voices": preview_voices,
        "preview_media_id": preview_id,
        "resyncs": resyncs,
        // Blocks the audio callback had to replace with silence because the mixer
        // was locked. This is the number that must stay at 0 during an edit.
        "lock_misses": misses,
        // Longest wait the callback ever had for the mixer, and how long the last
        // edit held it. Both are the numbers to watch while dragging a trim.
        "lock_wait_ms": g.mixer_handle.lock_wait_max_nanos.load(std::sync::atomic::Ordering::Relaxed) as f64 / 1e6,
        "sync_ms": g.last_sync_us / 1000.0,
        "pipeline": if g.buffered_audio_enabled { "buffered" } else { "legacy" },
        "buffer_underruns": g.audio_bridge.as_ref().map_or(0, AudioBridge::buffered_underruns),
        "buffer_missing_frames": g.audio_bridge.as_ref().map_or(0, AudioBridge::buffered_missing_frames),
        "health_error": health,
        "device": g.engine.audio_backend_info().map(|i| i.name).unwrap_or_default(),
    })
}

/// Diagnostics for the panel and for automated QA.
#[tauri::command]
fn diagnostics(st: State<AppState>) -> serde_json::Value {
    let g = st.lock();
    let log = st.sink_log.lock().unwrap();
    serde_json::json!({
        "frame": g.engine.clock().frame(),
        "epoch": g.engine.clock().epoch(),
        "held": g.engine.active_holds(),
        "sent": g.engine.snapshot().forwarded,
        "recent": log.iter().rev().take(10).map(|(t, a)| serde_json::json!({"t": t, "what": a})).collect::<Vec<_>>(),
        "uptime_s": st.t0.elapsed().as_secs_f64(),
    })
}

// ---- Convert nhạc ---------------------------------------------------------
//
// Thin wrappers only: the transcode logic, the argument mapping and the safety
// rules live in `convert.rs`, which is tested on its own and never touches the
// show's audio path.

#[tauri::command]
async fn ffmpeg_status() -> convert::FfmpegStatus {
    tauri::async_runtime::spawn_blocking(convert::status_cmd)
        .await
        .unwrap_or_else(|e| convert::FfmpegStatus {
            ok: false,
            version: String::new(),
            source: format!("lỗi: {e}"),
            formats: Vec::new(),
            ffmpeg: String::new(),
            ffprobe: String::new(),
        })
}

/// Probe files and folders. Probing shells out to ffprobe per file, so it runs off
/// the async runtime's threads: a folder with hundreds of files must never block
/// the UI's IPC.
#[tauri::command]
async fn convert_probe(
    st: State<'_, convert::ConvertState>, paths: Vec<String>, recursive: Option<bool>,
) -> Result<Vec<convert::ProbedFile>, String> {
    let state = st.inner().clone();
    let recursive = recursive.unwrap_or(true);
    tauri::async_runtime::spawn_blocking(move || convert::probe_cmd(&state, paths, recursive))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
fn convert_files(st: State<convert::ConvertState>) -> Vec<convert::ProbedFile> {
    convert::files_cmd(&st)
}

#[tauri::command]
fn convert_snapshot(st: State<convert::ConvertState>) -> Option<convert::RunSnapshot> {
    convert::snapshot_cmd(&st)
}

#[tauri::command]
fn convert_clear(st: State<convert::ConvertState>, ids: Vec<String>) {
    convert::clear_cmd(&st, ids);
}

#[tauri::command]
async fn convert_start(
    app: tauri::AppHandle, st: State<'_, convert::ConvertState>,
    options: convert::ConvertOptions, file_ids: Vec<String>,
) -> Result<usize, String> {
    // Starting is quick (it only spawns threads), but the writability probe and the
    // encoder check touch the filesystem, so keep them off the UI thread.
    let state = st.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        convert::start_cmd(app, &state, options, file_ids)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn convert_pause(st: State<convert::ConvertState>) {
    convert::pause_cmd(&st);
}

#[tauri::command]
fn convert_resume(st: State<convert::ConvertState>) {
    convert::resume_cmd(&st);
}

#[tauri::command]
fn convert_cancel(st: State<convert::ConvertState>) {
    convert::cancel_cmd(&st);
}

fn block_document_quit(app: &tauri::AppHandle) -> bool {
    if !app.state::<document_images::DocumentStore>().is_exporting() { return false; }
    let _ = app.emit_to("main", "document-batch-quit-requested", ());
    true
}

/// Intercept a window close. A dirty project is never discarded silently: the
/// main window is kept open and the frontend is told to run its own unsaved guard.
///
/// This handler is registered app-wide, so it also sees the diagnostic windows
/// (`watch`, `mini`). Those are views, not documents: closing one must never
/// veto itself on the project's dirty flag, and must never raise the main
/// window's "discard changes?" dialog — confirming it quits the entire app, so
/// closing the monitor used to kill the show.
fn handle_close_request(window: &tauri::Window, event: &tauri::WindowEvent) {
    let tauri::WindowEvent::CloseRequested { api, .. } = event else { return };
    if window.label() != "main" { return; }
    if window.state::<SaveAsState>().busy() || block_document_quit(window.app_handle()) {
        api.prevent_close();
        return;
    }
    let st: tauri::State<AppState> = window.state();
    let dirty = { st.lock().dirty };
    if !dirty { return; }
    api.prevent_close();
    // Addressed to the main window only. A broadcast would reach the monitor and
    // mini webviews too, which do not implement the guard.
    let _ = window.emit_to(window.label(), "close-requested-dirty", ());
}

/// Pin the main window to the top-left on every launch.
///
/// The config's x/y only apply the first time: macOS restores the last frame after
/// that, so the window drifted back to wherever it was previously moved.
fn place_window_top_left(app: &tauri::AppHandle) {
    use tauri::Manager;
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.set_position(tauri::PhysicalPosition::new(0, 44));
    }
}

/// Add one OSC destination ("+ Thêm" in the OSC tab).
///
/// New destinations start *disabled*: adding a machine must not start sending to
/// it before the operator has checked the address.
#[tauri::command]
fn add_osc_output(st: State<AppState>, name: String, host: String, port: u16) -> Result<String, String> {
    let mut g = st.lock();
    let id = fresh_id("out", |candidate| g.project.osc_outputs.iter().any(|o| o.id == candidate));
    let target = showcore::model::project::OscTarget::new(&id, name, host, port);
    edit(&mut g, |p| { p.osc_outputs.push(target); Ok(()) })?;
    Ok(id)
}

/// Change one field of an OSC destination: `name`, `host`, `port` or `enabled`.
#[tauri::command]
fn set_osc_output_field(st: State<AppState>, id: String, field: String, value: serde_json::Value) -> Result<(), String> {
    let mut g = st.lock();
    edit(&mut g, |p| {
        let o = p.osc_outputs.iter_mut().find(|o| o.id == id)
            .ok_or_else(|| format!("no osc output {id}"))?;
        match field.as_str() {
            "name" => o.name = value.as_str().unwrap_or_default().to_string(),
            "host" => o.host = value.as_str().unwrap_or_default().to_string(),
            "port" => o.port = value.as_u64().unwrap_or(7001) as u16,
            "enabled" => o.enabled = value.as_bool().unwrap_or(false),
            other => return Err(format!("unknown osc output field {other}")),
        }
        p.revision += 1;
        Ok(())
    })?;
    // Enabling or moving an output changes where packets go, so the router learns
    // about it at once rather than on the next unrelated edit. Both directions are
    // handled: a destination the operator disconnected must stop being armed, or
    // re-connecting later would silently double-arm it.
    let all: Vec<(String, String, u16, bool)> = g.project.osc_outputs.iter()
        .map(|o| (o.id.clone(), o.host.clone(), o.port, o.enabled))
        .collect();
    for (id, host, port, enabled) in all {
        if enabled {
            g.engine.enable_osc_destination(&host, port);
        } else {
            g.engine.disable_osc_destination(&host, port);
            // Disconnecting also clears the probe result: "two-way" must not
            // outlive the connection it described.
            g.engine.clear_ping(&id);
        }
    }
    Ok(())
}

/// Remove an OSC destination. Refuses the last one, so the show always has a
/// place to send.
#[tauri::command]
fn remove_osc_output(st: State<AppState>, id: String) -> Result<(), String> {
    let mut g = st.lock();
    if g.project.osc_outputs.len() <= 1 {
        return Err("không thể xoá OSC out cuối cùng".into());
    }
    edit(&mut g, |p| {
        p.osc_outputs.retain(|o| o.id != id);
        p.revision += 1;
        Ok(())
    })
}

/// Probe one destination: send `/ping`, and let the listener decide two-way.
///
/// The probe is a real datagram from the show's own socket, so a target that
/// answers proves the route works in both directions, not merely that DNS
/// resolved. A target that stays silent is reported as "chỉ gửi", which is a
/// legitimate setup for a media server.
#[tauri::command]
fn ping_osc_output(st: State<AppState>, id: String) -> Result<(), String> {
    let mut g = st.lock();
    let (host, port) = g.project.osc_outputs.iter()
        .find(|o| o.id == id)
        .map(|o| (o.host.clone(), o.port))
        .ok_or_else(|| format!("no osc output {id}"))?;
    g.engine.clear_ping(&id);
    let msg = rosc::OscPacket::Message(rosc::OscMessage {
        addr: "/ping".into(),
        args: Vec::new(),
    });
    let bytes = rosc::encoder::encode(&msg).map_err(|e| e.to_string())?;
    let sock = std::net::UdpSocket::bind("0.0.0.0:0").map_err(|e| e.to_string())?;
    sock.set_read_timeout(Some(std::time::Duration::from_millis(300))).ok();
    sock.send_to(&bytes, format!("{host}:{port}")).map_err(|e| e.to_string())?;
    let started = std::time::Instant::now();
    let mut buf = [0u8; 1500];
    // A synchronous 300 ms wait is acceptable here and nowhere else: this is an
    // explicit button press, and the answer is the whole point of the command.
    match sock.recv_from(&mut buf) {
        Ok((_, from)) => {
            g.engine.note_osc_reply(from);
            g.engine.note_ping_reply(&id, started.elapsed().as_secs_f64() * 1000.0);
            Ok(())
        }
        Err(_) => Ok(()), // silence is a result: the UI shows "chỉ gửi"
    }
}

/// Every MIDI input port the machine exposes right now.
#[tauri::command]
fn midi_ports() -> Vec<String> {
    showcore::midi_in::available_ports()
}

/// Arm MIDI input on the named ports.
///
/// `remember` decides whether the choice is written into the document. The UI
/// arms every available port on its own (the operator only excludes the ones they
/// do not want), and that automatic choice must not mark a freshly opened show as
/// edited — so it passes `false`.
#[tauri::command]
fn midi_arm(st: State<AppState>, ports: Vec<String>, remember: Option<bool>) -> Result<(), String> {
    let mut g = st.lock();
    if ports.is_empty() {
        g.engine.stop_midi_listener();
        g.project.midi.ports = Vec::new();
        g.revision = g.revision.wrapping_add(1);
        return Ok(());
    }
    g.engine.start_midi_listener(&ports)?;
    if remember.unwrap_or(true) {
        edit(&mut g, |p| {
            p.midi.ports = ports.clone();
            p.revision += 1;
            Ok(())
        })
    } else {
        g.project.midi.ports = ports;
        g.revision = g.revision.wrapping_add(1);
        Ok(())
    }
}

/// Disarm MIDI input. Closes every port.
#[tauri::command]
fn midi_disarm(st: State<AppState>) -> Result<(), String> {
    let mut g = st.lock();
    if resolume_capture::flush_opacity(&mut g, f64::INFINITY) { g.touch_performance(); }
    // Anything still held down must be closed *before* the port goes away, or the
    // note would stay open in the recorder forever.
    let song = g.project.active_folder_id.clone();
    let frame = g.engine.playhead(&song);
    let gestures = g.engine.flush_midi_recording(frame);
    g.engine.stop_midi_listener();
    g.mode_learn = None;
    g.mode_learn_status = None;
    g.learn.disarm();
    let mut touched = false;
    for gs in gestures {
        if showcore::midi_record::apply(&mut g.project, &song, &gs).is_ok() {
            touched = true;
        }
    }
    if touched { g.touch_performance(); }
    // Nothing is listening, so the document must not claim any port is armed:
    // the MIDI tab reads this list to draw its checkboxes.
    g.project.midi.ports.clear();
    g.revision = g.revision.wrapping_add(1);
    Ok(())
}

/// Resolume's clip table, read from its composition file.
///
/// `file` and `error` are both reported: a missing directory is a normal state on a
/// machine that has never run Resolume, and the Inspector must be able to say so
/// rather than silently showing zero clips.
#[tauri::command]
fn resolume_map(st: State<AppState>) -> ResolumeMapDto {
    let mut g = st.lock();
    let map = g.resolume_map(true);
    ResolumeMapDto {
        file: map.file.as_ref().map(|p| p.display().to_string()),
        clips: map.clips.iter().map(|c| ResolumeClipDto {
            layer: c.layer + 1,
            column: c.column + 1,
            name: c.name.clone(),
            duration_secs: c.duration_secs,
        }).collect(),
        error: map.error.clone(),
    }
}

/// Fill a cue's clip name and length from Resolume's composition file.
///
/// "Lấy từ Resolume": nice-to-have, never required. A cue with no address, or an
/// address no clip matches, reports why and changes nothing.
#[tauri::command]
fn resolume_apply_clip(st: State<AppState>, cue_id: String) -> Result<(), String> {
    let mut g = st.lock();
    if g.project.cue_locked(&cue_id) { return Err("Bài đang khóa".into()); }
    let address = g.project.cues.get(&cue_id)
        .map(|c| c.osc_address.clone())
        .ok_or_else(|| format!("no cue {cue_id}"))?;
    if address.trim().is_empty() {
        return Err("cue chưa có địa chỉ OSC".into());
    }
    let map = g.resolume_map(true);
    let clip = showcore::resolume_map::clip_for_address(&map.clips, &address)
        .cloned()
        .ok_or_else(|| match &map.error {
            Some(e) => format!("không đọc được Resolume: {e}"),
            None => format!("không tìm thấy clip cho {address}"),
        })?;
    let nominal = g.project.rate.nominal().max(1) as f64;
    let frames = (clip.duration_secs * nominal).round() as u64;
    edit(&mut g, |p| {
        let cue = p.cues.get_mut(&cue_id).ok_or_else(|| format!("no cue {cue_id}"))?;
        cue.clip_name = Some(clip.name.clone());
        if clip.duration_secs > 0.0 {
            cue.video_length_frames = Some(frames);
            cue.length_source = showcore::model::LengthSource::Resolume;
        }
        Ok(())
    })
}

/// Arm ("on") or clear ("off") OSC learning for one cue.
///
/// Arming a second cue replaces the first: two open windows would let one key's
/// address bind to another key, which is the failure the short window exists for.
#[tauri::command]
fn midi_learn_arm(st: State<AppState>, cue_id: String, on: bool, osc_only: Option<bool>) -> Result<(), String> {
    let mut g = st.lock();
    if g.project.cue_locked(&cue_id) { return Err("Bài đang khóa".into()); }
    g.mode_learn = None;
    g.mode_learn_status = None;
    g.learn.disarm();
    if !on { return Ok(()); }
    let cue = g.project.cues.get(&cue_id).ok_or_else(|| format!("no cue {cue_id}"))?;
    let address = cue.osc_address.trim().to_string();
    let osc_only = osc_only.unwrap_or(false);
    let known_clip = resolume_capture::clip_base(&address).is_some();
    if !osc_only && known_clip {
        g.resolume_map(true);
        if resolume_capture::fill_saved_clip(&mut g, &cue_id, &address) {
            g.touch_performance();
        }
    }
    let key = g.project.cues[&cue_id].midi_key.clone();
    let note = key.as_ref().is_some_and(|key| key.kind == showcore::model::MidiControlKind::Note);
    g.last_bind_reject = None;

    // An existing clip can validate one key against its recorded address.
    // If the note already exists and its address is learned in the same gesture,
    // keep listening for the release beyond the address collection window.
    if !osc_only && ((known_clip && (note || key.is_none())) || (address.is_empty() && note)) {
        if !g.engine.midi_listener_active() {
            return Err("hãy bật MIDI Input trước khi xác nhận mode".into());
        }
        resolume_capture::start_mode_learn(&mut g, &cue_id, address, key.clone());
        if known_clip { return Ok(()); }
    }

    let (key, kind) = if osc_only {
        (None, showcore::learn::LearnKind::OscOnly)
    } else {
        let kind = match key.as_ref() {
            Some(key) if keys_is_continuous(key) => showcore::learn::LearnKind::Cc,
            Some(_) => showcore::learn::LearnKind::Note,
            None => showcore::learn::LearnKind::OscOnly,
        };
        (key, kind)
    };
    g.learn.arm(&cue_id, key, kind);
    Ok(())
}

/// The cue currently learning, if any.
#[tauri::command]
fn midi_learn_status(st: State<AppState>) -> Option<String> {
    let mut g = st.lock();
    let now = g.now_secs();
    let states = g.clip_states.clone();
    let result = g.learn.tick(now, &states);
    let changed = apply_learn_result(&mut g, result);
    if resolume_capture::settle_mode_learn(&mut g, now) || changed {
        g.touch_performance();
    }
    g.mode_learn.as_ref().map(|learn| learn.cue_id.clone())
        .or_else(|| g.learn.armed_cue().map(str::to_string))
}

/// Set how long a learn window stays open, in milliseconds (80–600).
#[tauri::command]
fn set_learn_window_ms(st: State<AppState>, ms: u64) -> Result<(), String> {
    let mut g = st.lock();
    g.project.midi.learn_window_ms = ms;
    g.project.midi.clamp();
    let window = g.project.midi.learn_window_ms;
    g.learn.set_window_ms(window);
    g.learn_epoch = std::time::Instant::now();
    g.touch_performance();
    Ok(())
}

/// Turn capture on or off ("● Ghi" / "■ Dừng").
#[tauri::command]
fn midi_record(st: State<AppState>, on: bool) -> Result<(), String> {
    let mut g = st.lock();
    if on && g.project.song_locked(&g.project.active_folder_id) { return Err("Bài đang khóa".into()); }
    if resolume_capture::flush_opacity(&mut g, f64::INFINITY) { g.touch_performance(); }
    g.opacity_takes.clear();
    if on {
        let root = g.resolume_map(true).settings_root.clone();
        g.effect_buttons = showcore::resolume_shortcuts::EffectButtons::load(root.as_deref());
        // Recording does not require a MIDI port: taking a show also means
        // clicking clips in Resolume, and those arrive as OSC. Refusing to arm
        // without a controller blocked exactly the operator who runs the show
        // from Resolume's own interface.
        // "One second" is the project's rate, never a literal 30 frames.
        let one_second = g.project.rate.nominal().max(1) as u64;
        g.engine.set_midi_default_frames(one_second);
        // A take starts clean: a fader still "open" from the previous take would
        // swallow the first move of this one, and a send remembered by the previous
        // take would look like the echo of a press in this one.
        g.engine.reset_midi_recorder();
        g.engine.clear_own_sends();
        g.capture_echoes.clear();
        g.engine.set_midi_recording(true);
        return Ok(());
    }
    let song = g.project.active_folder_id.clone();
    let frame = g.engine.playhead(&song);
    let gestures = g.engine.flush_midi_recording(frame);
    g.engine.set_midi_recording(false);
    g.engine.clear_own_sends();
    g.capture_echoes.clear();
    // Closing notes are part of the take: applied outside `edit()` like every other
    // recording, so undo can neither delete nor resurrect them.
    let mut touched = resolume_capture::flush_connects(&mut g, 0.0, true);
    for gs in gestures {
        if showcore::midi_record::apply(&mut g.project, &song, &gs).is_ok() {
            touched = true;
        }
    }
    if touched { g.touch_performance(); }
    Ok(())
}

#[tauri::command]
fn midi_status(st: State<AppState>) -> serde_json::Value {
    let g = st.lock();
    serde_json::json!({
        "active": g.engine.midi_listener_active(),
        "recording": g.engine.midi_recording(),
        "ports": g.engine.midi_connected_ports(),
        "armed": g.project.midi.ports,
        "received": g.engine.midi_received(),
        "ignored": g.engine.midi_ignored(),
        "error": g.engine.midi_last_error(),
        "open_controls": g.engine.recorder().open_count(),
        // The learn card lives in the OSC tab now, and it must show the window
        // stored in the document rather than a hardcoded default.
        "learn_window_ms": g.project.midi.learn_window_ms,
        // Whether Resolume is publishing clip state at all. Without it no press
        // can be classified, and the operator needs to know that rather than see
        // a cue silently keep its old mode.
        "clip_states_seen": g.clip_states.has_any_state(),
        "bind_reject": g.last_bind_reject.clone(),
        "mode_learn": g.mode_learn_status,
    })
}

/// The monitor's feed: newest first, bounded, in one list for both protocols.
///
/// One list rather than two because an operator diagnosing "why did nothing
/// happen" needs the order: a MIDI note and the OSC packet it produced are one
/// story, and splitting them into panels hides the causality.
#[tauri::command]
fn monitor_log(st: State<AppState>, midi: bool, osc: bool, limit: usize) -> serde_json::Value {
    let g = st.lock();
    let lim = limit.clamp(1, 500);
    let mut out: Vec<serde_json::Value> = Vec::new();
    // Outbound packets matter as much as inbound when diagnosing "why did nothing
    // happen": without them the monitor shows a silent feed even while the app is
    // sending, which reads as "the app is broken" rather than "the far end is".
    let mut outbound_total = 0usize;
    if osc {
        let log = st.sink_log.lock().unwrap();
        outbound_total = log.len();
        for (t, text) in log.iter().rev().take(lim) {
            out.push(serde_json::json!({
                "src": "osc",
                "t": (t * 100.0).round() / 100.0,
                "text": text,
                "dir": "out",
            }));
        }
    }
    if midi {
        for e in g.engine.midi_in_log().iter().rev().take(lim) {
            out.push(serde_json::json!({
                "src": "midi",
                "t": (e.at_secs * 100.0).round() / 100.0,
                "text": e.describe(),
            }));
        }
    }
    if osc {
        for e in g.engine.osc_in_log().iter().rev().take(lim) {
            let args: Vec<String> = e.args.iter().map(|a| match a {
                showcore::osc_in::OscArgValue::Int(v) => format!("{v}"),
                showcore::osc_in::OscArgValue::Float(v) => format!("{v:.3}"),
                showcore::osc_in::OscArgValue::Str(v) => format!("\"{v}\""),
                showcore::osc_in::OscArgValue::Bool(v) => format!("{v}"),
                showcore::osc_in::OscArgValue::Nil => "nil".into(),
                showcore::osc_in::OscArgValue::Unsupported => "khác".into(),
            }).collect();
            out.push(serde_json::json!({
                "src": "osc",
                "t": (e.at_secs * 100.0).round() / 100.0,
                "text": format!("{} {}", e.address, args.join(" ")),
                "dir": "in",
            }));
        }
    }
    // Two independent rings cannot be merged in true order without a shared
    // timestamp, so sort on the timestamp both carry (seconds since their own
    // listener started). Close enough to read as one feed, and honest about it.
    out.sort_by(|a, b| {
        let ta = a["t"].as_f64().unwrap_or(0.0);
        let tb = b["t"].as_f64().unwrap_or(0.0);
        tb.partial_cmp(&ta).unwrap_or(std::cmp::Ordering::Equal)
    });
    out.truncate(lim);
    serde_json::json!({
        "lines": out,
        "midi_total": g.engine.midi_in_log().len(),
        "osc_total": g.engine.osc_in_log().len(),
        "osc_out_total": outbound_total,
    })
}

#[tauri::command]
fn clear_monitor(st: State<AppState>) {
    let mut g = st.lock();
    g.engine.clear_osc_in_log();
    g.engine.clear_midi_in_log();
}

/// Send one cue immediately, without moving the playhead.
///
/// This is the operator's "Phát ngay". It deliberately bypasses the cue's own
/// switch and any instance `hidden` flag — the operator pressed the button — but
/// it still goes through the router, so SAFE mode keeps it silent.
///
/// The send itself happens on the tick thread, which owns the sink; this command
/// only queues the request, so it cannot block the UI on a UDP write.
#[tauri::command]
fn send_cue_now(st: State<AppState>, cue_id: String, instance_id: Option<String>) -> Result<(), String> {
    let mut g = st.lock();
    if !g.project.cues.contains_key(&cue_id) {
        return Err(format!("no cue {cue_id}"));
    }
    g.engine.queue_cue_now(cue_id, instance_id);
    Ok(())
}

/// Turn a song's inbound-OSC switch or its AUTO TRIGGER switch on or off.
///
/// Both live on the song, not on a cue: they describe whether this show may be
/// driven from the network, which is a property of the show.
#[tauri::command]
fn set_folder_switch(st: State<AppState>, id: String, field: String, value: bool) -> Result<(), String> {
    let mut g = st.lock();
    if field == "edit_locked" {
        let song = g.project.folders.iter_mut().find(|f| f.id == id).ok_or("Không tìm thấy bài")?;
        if song.edit_locked == value { return Ok(()); }
        song.edit_locked = value;
        g.project.revision += 1;
        if value && id == g.project.active_folder_id {
            g.learn.disarm();
            g.mode_learn = None;
            g.finish_midi_faders();
        }
        touch(&mut g);
        let snapshot = g.project.clone();
        g.engine.replace_project(snapshot);
        return Ok(());
    }
    edit(&mut g, |p| {
        let f = p.folders.iter_mut().find(|f| f.id == id)
            .ok_or_else(|| format!("no folder {id}"))?;
        match field.as_str() {
            "osc_in_enabled" => f.osc_in_enabled = value,
            "auto_trigger" => f.auto_trigger = value,
            other => return Err(format!("unknown folder switch {other}")),
        }
        // The revision must move: `edit()` commits only when the document changed,
        // and the UI refetches on the revision.
        p.revision += 1;
        Ok(())
    })
}


fn initial_inner(project: Project, engine: PlaybackEngine) -> Inner {
    Inner { engine, project, package: None, saved_hash: None, session: None, media_revision: 0, clipboard: showcore::edit::Clipboard::default(), ltc_capture: None, chase_enabled: false, end_music: false, auto_next: false, fx_stop: Default::default(), advance_count: 0, last_ltc_sequence: None, revision: 0, history: showcore::history::History::new(), dirty: false, audio_bridge: None, buffered_audio_enabled: true, audio_worker: None, preview_media_id: None, audio_device: None, mixer_handle: showcore::audio::bridge::SharedMixer::new(showcore::time::Rate::FPS_30), audible_published: None, last_sync_us: 0.0, learn: showcore::learn::OscLearn::new(showcore::model::midi_capture::MidiConfig::default().settings()), learn_epoch: std::time::Instant::now(), resolume: None, shortcuts: None, live_styles: Default::default(), mode_learn: None, mode_learn_status: None, clip_states: showcore::clip_state::ClipStateTable::default(), presses: showcore::press_classify::PressQueue::new(), last_bind_reject: None, io_epoch: std::time::Instant::now(), open_presses: std::collections::HashMap::new(), capture_echoes: Default::default(), pending_opacity: Default::default(), opacity_takes: Default::default(), effect_buttons: Default::default() }
}

pub fn run() {
    let project = Project::new("Untitled");
    let mut engine = PlaybackEngine::new(project.clone(), 0);
    engine.set_mode(OutputMode::Safe);

    // The project's first OSC output starts enabled so LIVE has somewhere to go;
    // the transport still starts in SAFE, so nothing is sent until the operator
    // deliberately switches.
    let mut project = Project::new("Untitled");
    if let Some(o) = project.osc_outputs.first_mut() { o.enabled = true; }
    let mut engine = PlaybackEngine::new(project.clone(), 0);
    engine.set_mode(OutputMode::Safe);
    // Enable router destinations from the project itself, so the shell has no
    // hardcoded address and any configured output works identically.
    for o in project.osc_outputs.iter().filter(|o| o.enabled) {
        engine.enable_osc_destination(&o.host, o.port);
    }

    let inner = Arc::new(Mutex::new(initial_inner(project, engine)));
    let sink_log = Arc::new(Mutex::new(Vec::new()));

    let st = AppState {
        audio_lifecycle: Mutex::new(()), ltc_lifecycle: Arc::new(Mutex::new(())),
        save_operation: Mutex::new(()),
        inner,
        sink_log,
        t0: std::time::Instant::now(),
    };

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(audio_follow::Sessions::default())
        .manage(convert::ConvertState::default())
        .manage(SaveAsState::default())
        .manage(document_images::DocumentStore::default())
        .manage(st)
        .on_window_event(handle_close_request)


        .invoke_handler(tauri::generate_handler![
            full_snapshot, transport_play, transport_pause, transport_stop, set_end_music, set_auto_next,
            transport_seek, transport_nudge, set_output_mode,
            bpm::analyze_bpm, bpm::apply_bpm, bpm::bpm_control, bpm::stop_fx, bpm::cancel_bpm,
            add_cue, add_cue_at, add_instance, remove_instance, move_instance, set_instance_field,
            select_folder, remove_folder, set_folder_color, copy_cue_to_folder, rename_folder, set_folder_offset,
            add_lane, remove_lane, empty_lanes, clean_empty_lanes, set_lane_locked, move_audio,
            remove_cue, set_cue_field, send_cue_now, set_folder_switch,
            move_cue_to, move_folder_to, nudge_instances, set_instances_color,
            add_osc_output, set_osc_output_field, remove_osc_output, ping_osc_output,
            midi_ports, midi_arm, midi_disarm, midi_record, midi_status,
            resolume_map, resolume_apply_clip, midi_learn_arm, midi_learn_status,
            set_learn_window_ms,
            monitor_log, clear_monitor,
            cue_lists, save_cue_list, load_cue_list, delete_cue_list, relink_media,
            save_project, cancel_save_as, load_project, delete_project_file, save_and_quit,
            set_master_db, get_master_db, trim_any, cut_after, split_block, set_audio_field, diagnostics,
            transport, cues, main_set_pinned, mini_toggle, mini_set_pinned, monitor_toggle, monitor_set_pinned, quit_now, can_undo, undo, redo, set_rate, available_rates, project_status, new_project, recovery_available, recover_from_autosave,
            library, import_media, remove_media, waveform, place_audio,
            audio_start, audio_stop, audio_level, audio_add_clip, audio_devices, audio_set_device,
            audio_follow::audio_follow_inputs, audio_follow::audio_follow_start,
            audio_follow::audio_follow_stop, audio_follow::audio_follow_status,
            audio_follow::audio_follow_apply, audio_follow::audio_follow_set_auto,
            audio_follow::audio_follow_set_range,
            preview_play, preview_stop, preview_speed,
            osc_listen_start, osc_listen_stop, osc_listen_status, osc_in_log,
            osc_bindings, osc_bind, osc_unbind, osc_bind_defaults, remote_actions,
            add_folder, clips_copy, clips_paste, clips_cut, clips_duplicate, clips_delete, clipboard_size,
            ltc_devices, ltc_start, ltc_stop, ltc_set_chase, ltc_set_device, ltc_config, ltc_status,
            ffmpeg_status, convert_probe, convert_files, convert_snapshot, convert_clear,
            convert_start, convert_pause, convert_resume, convert_cancel,
            document_images::document_open, document_images::document_images_info,
            document_images::document_media_info, document_images::document_preview, document_images::document_export,
            document_images::document_cancel_export, document_images::document_close, document_images::document_reveal
        ])
        .setup(|app| {
            if let Err(error) = document_images::clean_orphaned_exports(app.handle()) {
                eprintln!("document export staging: {error}");
            }
            let autosave = autosave::AutosaveWorker::start()?;
            app.manage(autosave.clone());
            let state = app.state::<AppState>();
            if let Ok(directory) = app.path().app_data_dir() {
                let session = session_files::SessionFiles::new(directory);
                let reopened = session.reopen().and_then(|candidate| {
                    candidate.map(|(path, project)| {
                        let hash = showcore::persist::project_content_hash(&project)
                            .map_err(|e| e.to_string())?;
                        Ok((path, project, hash))
                    }).transpose()
                });
                let mut g = state.lock();
                g.session = Some(session);
                match reopened {
                    Ok(Some((path, project, hash))) => {
                        for out in project.osc_outputs.iter().filter(|out| out.enabled) {
                            g.engine.enable_osc_destination(&out.host, out.port);
                        }
                        install_saved_project(&mut g, project, path, hash);
                    }
                    Err(e) => eprintln!("Mở lại project gần nhất: {e}"),
                    Ok(None) => {}
                }
            }
            match app.path().app_config_dir().map_err(|error| error.to_string())
                .and_then(|dir| buffered_audio::enabled(&dir))
            {
                Ok(enabled) => state.lock().buffered_audio_enabled = enabled,
                Err(error) => eprintln!("audio-output.json: {error}"),
            }
            spawn_tick_thread(state.inner.clone(), state.sink_log.clone(), app.handle().clone(), autosave);
            place_window_top_left(&app.handle());
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app, event| {
            match event {
                // Only the main window closing means "quit". The monitor and mini
                // windows are views: closing one leaves the show running.
                tauri::RunEvent::ExitRequested { api, .. } => {
                    if app.state::<SaveAsState>().busy() || block_document_quit(app) {
                        api.prevent_exit();
                        return;
                    }
                    let st: tauri::State<AppState> = app.state();
                    let dirty = { st.lock().dirty };
                    if dirty {
                        api.prevent_exit();
                        let _ = app.emit_to("main", "close-requested-dirty", ());
                    }
                }
                // The app is really going away: an orphaned ffmpeg would keep
                // encoding after the window closed, and its `.part` file would be
                // left behind with no thread alive to delete it.
                tauri::RunEvent::Exit => {
                    if let Some(cs) = app.try_state::<convert::ConvertState>() {
                        convert::shutdown(&cs);
                    }
                }
                _ => {}
            }
        });
}

#[cfg(test)]
mod output_transport_tests {
    use super::*;

    #[test]
    fn locked_song_rejects_changes_without_partial_edits() {
        let mut p = Project::new("lock");
        let mut cue = showcore::model::Cue::new("q","cue");
        cue.folder_id = Some("main".into());
        p.add_cue_to_folder(cue,"main").unwrap();
        p.add_folder("other","Other").unwrap();
        p.folders[0].edit_locked = true;
        let mut g = initial_inner(p.clone(), PlaybackEngine::new(p.clone(),0));
        assert!(edit(&mut g, |p| { p.folders[1].name = "changed".into(); p.cues.get_mut("q").unwrap().name = "oops".into(); Ok(()) }).is_err());
        assert!(edit(&mut g, |p| { p.remove_folder("main"); Ok(()) }).is_err());
        assert!(update_folder_offset(&mut g, "main", "00:00:01:00").is_err());
        assert_eq!(g.project,p);
        assert!(update_folder_offset(&mut g,"other","00:00:01:00").is_ok());
        assert!(g.project.preserves_locks(&p));
        assert!(g.project.song_locked("main"));
    }

    #[test]
    fn end_music_pauses_at_the_final_audio_clip_of_the_playing_song() {
        let mut project = Project::new("END NHẠC");
        project.add_folder("other", "Bài khác").unwrap();
        project.add_folder("empty", "Không có nhạc").unwrap();
        for (id, song, start, duration) in [
            ("first", "main", 0, 60),
            ("last", "main", 90, 30),
            ("later", "other", 180, 60),
        ] {
            let mut clip = showcore::model::Clip::new(id, "a1", start, duration);
            clip.folder_id = Some(song.into());
            clip.media_id = Some("media".into());
            project.clips.insert(id.into(), clip);
        }
        let mut cue_clip = showcore::model::Clip::new("legacy-cue", "v1", 280, 30);
        cue_clip.folder_id = Some("main".into());
        cue_clip.cue_id = Some("cue".into());
        project.clips.insert(cue_clip.id.clone(), cue_clip);
        project.osc_outputs[0].enabled = true;
        let port = project.osc_outputs[0].port;
        for (id, frame) in [("at-end", 120), ("after-end", 121)] {
            let mut cue = Cue::new(id, id);
            cue.osc_address = format!("/{id}");
            project.add_cue_to_folder(cue, "main").unwrap();
            let instance = showcore::model::CueInstance::from_cue(id, &project.cues[id], frame, "v1");
            project.add_instance(instance).unwrap();
        }
        let mut g = initial_inner(project.clone(), PlaybackEngine::new(project, 0));
        g.engine.set_mode(OutputMode::Live);
        g.engine.enable_osc_destination("127.0.0.1", port);
        let mut pending = PendingOsc::default();
        assert!(!g.end_music);
        g.engine.play_song_now("main");
        g.engine.set_frame_for_test(122);
        g.tick_playback(&mut pending);
        assert!(g.engine.clock().state().is_running());

        g.end_music = true;
        g.project.active_folder_id = "other".into();
        g.tick_playback(&mut pending);
        assert_eq!(g.engine.clock().state(), showcore::TransportState::Paused);
        assert_eq!(g.engine.playhead("main"), 120);
        assert_eq!(g.engine.playhead("other"), 0);

        // Switching the limit off can continue from the boundary.
        g.end_music = false;
        g.engine.play_song_now("main");
        g.tick_playback(&mut pending);
        assert!(g.engine.clock().state().is_running());

        g.engine.stop_playing();
        g.end_music = true;
        g.engine.play_song_now("main");
        g.engine.set_frame_for_test(70);
        g.tick_playback(&mut pending);
        assert!(g.engine.clock().state().is_running(), "there is another audio clip after the gap");
        pending.0.clear();
        g.engine.set_frame_for_test(123);
        g.tick_playback(&mut pending);
        assert_eq!(g.engine.playhead("main"), 120);
        assert_eq!(pending.0.iter().map(|emission| emission.cue_id.as_str()).collect::<Vec<_>>(), ["at-end"]);

        g.engine.play_song_now("empty");
        g.engine.set_frame_for_test(600);
        g.tick_playback(&mut pending);
        assert!(g.engine.clock().state().is_running());
    }

    #[test]
    fn auto_next_waits_for_play_and_keeps_song_boundaries() {
        use showcore::TransportState;
        let mut project = Project::new("AUTO NEXT");
        project.add_folder("second", "Second").unwrap();
        project.add_folder("third", "Third").unwrap();
        for (id, song, start, duration) in [
            ("intro", "main", 0, 30), ("outro", "main", 60, 30),
            ("last", "third", 0, 60),
        ] {
            let mut clip = showcore::model::Clip::new(id, "a1", start, duration);
            clip.folder_id = Some(song.into());
            clip.media_id = Some("media".into());
            project.clips.insert(id.into(), clip);
        }
        project.osc_outputs[0].enabled = true;
        let port = project.osc_outputs[0].port;
        for (id, song, frame) in [("end", "main", 90), ("late", "main", 91), ("first", "second", 0)] {
            let mut cue = Cue::new(id, id);
            cue.osc_address = format!("/{id}");
            project.add_cue_to_folder(cue, song).unwrap();
            let instance = showcore::model::CueInstance::from_cue(id, &project.cues[id], frame, "v1");
            project.add_instance(instance).unwrap();
        }
        for viewed in ["main", "second", "third"] {
            let mut g = initial_inner(project.clone(), PlaybackEngine::new(project.clone(), 0));
            assert!(!g.auto_next);
            g.select_viewed_song(viewed);
            g.engine.set_mode(OutputMode::Live);
            g.engine.enable_osc_destination("127.0.0.1", port);
            g.end_music = true;
            g.auto_next = true;
            g.engine.set_playhead("second", 456);
            g.engine.play_song_now("main");
            let mut pending = PendingOsc::default();
            g.engine.set_frame_for_test(45);
            g.tick_playback(&mut pending);
            assert_eq!(g.engine.playing_song(), Some("main"));
            g.engine.set_frame_for_test(93);
            for _ in 0..5 { g.tick_playback(&mut pending); }
            assert_eq!(g.advance_count, 1);
            assert_eq!(g.project.active_folder_id, "second");
            assert_eq!(g.engine.clock().state(), TransportState::Stopped);
            assert_eq!(g.engine.clock().frame(), 0);
            assert_eq!(g.engine.playhead("main"), 90);
            assert_eq!(g.engine.playhead("second"), 0);
            assert_eq!(g.engine.playing_song(), None);
            assert_eq!(g.engine.audible_song(), None);
            assert_eq!(pending.0.iter().map(|e| e.cue_id.as_str()).collect::<Vec<_>>(), ["end"]);
            g.engine.play_selected_song();
            g.engine.set_frame_for_test(1);
            g.tick_playback(&mut pending);
            assert_eq!(g.engine.playing_song(), Some("second"));
            assert_eq!(pending.0.iter().map(|e| e.cue_id.as_str()).collect::<Vec<_>>(), ["end", "first"]);
            for seek_before_play in [true, false] {
                g.engine.prepare_next_song("second");
                if seek_before_play { g.engine.set_playhead("second", 10); }
                g.engine.play_selected_song();
                if !seek_before_play { g.engine.seek(10); }
                g.tick_playback(&mut pending);
                assert_eq!(pending.0.len(), 2, "seek must not replay the first cue");
            }
            g.select_viewed_song("third");
            g.engine.play_selected_song();
            g.engine.set_frame_for_test(61);
            g.tick_playback(&mut pending);
            assert_eq!(g.engine.clock().state(), TransportState::Paused);
            assert_eq!(g.engine.playhead("third"), 60);
            assert_eq!(g.project.active_folder_id, "third");
            assert_eq!(g.advance_count, 1);
        }
    }

    #[test]
    fn auto_next_requires_live_end_music_and_running_internal_transport() {
        for disabled in ["safe", "end", "auto", "ltc", "paused"] {
            let mut project = Project::new("Gates");
            project.add_folder("second", "Second").unwrap();
            project.active_folder_id = "main".into();
            let mut clip = showcore::model::Clip::new("track", "a1", 0, 30);
            clip.folder_id = Some("main".into());
            clip.media_id = Some("media".into());
            project.clips.insert(clip.id.clone(), clip);
            let mut g = initial_inner(project.clone(), PlaybackEngine::new(project, 0));
            if disabled != "safe" { g.engine.set_mode(OutputMode::Live); }
            g.end_music = disabled != "end";
            g.auto_next = disabled != "auto";
            g.set_ltc_drive(disabled == "ltc");
            g.engine.play_song_now("main");
            g.engine.set_frame_for_test(31);
            if disabled == "paused" { g.engine.pause_playing(); }
            g.tick_playback(&mut PendingOsc::default());
            assert_eq!(g.advance_count, 0, "{disabled}");
            assert_eq!(g.project.active_folder_id, "main");
            assert_eq!(g.engine.clock().state().is_running(), matches!(disabled, "ltc" | "end"));
        }
    }

    #[test]
    fn turning_off_ltc_releases_holds_and_restores_manual_playback() {
        use showcore::{chase::ChaseAction, model::cue::CueMode, TransportState};
        let mut project = Project::new("LTC switch");
        project.osc_outputs[0].enabled = true;
        let mut cue = Cue::new("hold", "Hold");
        cue.default_mode = CueMode::Hold;
        cue.default_duration_frames = 30;
        cue.osc_address = "/hold".to_owned();
        project.add_cue_to_folder(cue, "main").unwrap();
        project.add_instance(showcore::model::CueInstance::from_cue(
            "hold-block", &project.cues["hold"], 5, "v1",
        )).unwrap();
        let mut engine = PlaybackEngine::new(project.clone(), 0);
        engine.enable_osc_destination("127.0.0.1", 7001);
        engine.set_mode(OutputMode::Live);
        let mut g = initial_inner(project, engine);
        g.engine.play_selected_song();
        g.set_ltc_drive(true);
        assert_eq!(g.engine.clock().state(), TransportState::Stopped);

        assert_eq!(g.engine.chase_from_timecode(5, 0), ChaseAction::Start);
        let mut sink = PendingOsc::default();
        g.engine.tick(&mut sink);
        assert_eq!(sink.0.len(), 1);
        assert_eq!(sink.0[0].kind, EmissionKind::HoldStart);
        sink.0.clear();

        g.set_ltc_drive(false);
        assert!(!g.chase_enabled);
        assert_eq!(g.engine.clock().state(), TransportState::Stopped);
        assert_eq!(g.engine.playhead("main"), 5);
        g.engine.drain_pending_manual(&mut sink);
        assert_eq!(sink.0.len(), 1);
        assert_eq!(sink.0[0].kind, EmissionKind::HoldEnd);
        g.engine.play_selected_song();
        assert_eq!(g.engine.clock().state(), TransportState::Playing);
    }

    #[test]
    fn saved_song_offsets_drive_decoded_ltc_in_drop_frame_mode() {
        use showcore::{chase::ChaseAction, ltc::{encode_sequence, LtcDecoder},
            ltc_input::LtcState, time::Rate};
        let rate = Rate::FPS_29_97;
        let mut project = Project::new("LTC Show");
        project.rate = rate;
        project.drop_frame = true;
        project.offset_frames = 300;
        project.add_folder("second", "Bài 2").unwrap();
        let engine = PlaybackEngine::new(project.clone(), 0);
        let mut g = initial_inner(project, engine);
        assert!(update_folder_offset(&mut g, "main", "00:01:00;00").is_err());
        assert!(!g.dirty);
        update_folder_offset(&mut g, "main", "00:00:00;00").unwrap();
        assert_eq!(g.project.song_offset("main"), 0);
        assert_eq!(g.project.song_offset("second"), 300);
        update_folder_offset(&mut g, "main", "00:01:00;02").unwrap();
        update_folder_offset(&mut g, "second", "00:02:00;02").unwrap();
        assert!(g.dirty);
        let before_second_edit = g.history.undo(&g.project).unwrap();
        assert_eq!(before_second_edit.song_offset("second"), 300);
        let redo = g.history.redo(&before_second_edit).unwrap();
        assert_eq!(redo, g.project);

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("LTC Show.showproj");
        showcore::save_package(&path, &g.project).unwrap();
        let saved = showcore::load_package(&path).unwrap().project;
        let capture = LtcState::new();
        let mut decoder = LtcDecoder::new(48_000, rate);
        let mut sequence = None;
        let engine = PlaybackEngine::new(saved.clone(), 0);
        let mut g = initial_inner(saved, engine);
        g.select_viewed_song("second");
        for (minute, frame, expected, action) in [
            (0, 0, None, ChaseAction::Hold),
            (1, 2, Some(("main", 0, "00:01:00;02")), ChaseAction::Start),
            (2, 12, Some(("second", 10, "00:02:00;12")), ChaseAction::Start),
        ] {
            capture.feed(&mut decoder, &encode_sequence(&[(0, minute, 0, frame, true)], 48_000, rate));
            assert_eq!(update_ltc_chase(&mut g.engine, Some(&capture), rate, &mut sequence), (true, Some(action)));
            if let Some((song, local, label)) = expected {
                assert_eq!(g.engine.playing_song(), Some(song));
                assert_eq!(g.engine.clock().frame(), local);
                assert_eq!(g.transport_timecode(local), label);
            } else {
                assert_eq!(g.engine.playing_song(), None);
            }
        }
    }

    #[test]
    fn ltc_one_decoded_sequence_does_not_pull_the_transport_back() {
        use showcore::{chase::ChaseAction, ltc::{encode_sequence, LtcDecoder},
            ltc_input::LtcState, time::Rate};
        let rate = Rate::FPS_30;
        let capture = LtcState::new();
        capture.feed(&mut LtcDecoder::new(48_000, rate),
            &encode_sequence(&[(0, 0, 3, 10, false)], 48_000, rate));
        let input = ltc_position(&capture.latest().unwrap(), rate).unwrap();
        let mut engine = PlaybackEngine::new(Project::new("LTC timing fixture"), 0);
        let mut last_sequence = None;
        assert_eq!(update_ltc_chase(&mut engine, Some(&capture), rate, &mut last_sequence),
            (true, Some(ChaseAction::Start)));
        let input_sequence = capture.seq();
        let mut max_rewind = 0;
        for elapsed_frames in 1..=13 {
            let expected = input + elapsed_frames;
            engine.set_frame_for_test(expected);
            assert_eq!(update_ltc_chase(&mut engine, Some(&capture), rate, &mut last_sequence),
                (true, None));
            max_rewind = max_rewind.max(expected.saturating_sub(engine.clock().frame()));
        }
        assert_eq!(capture.seq(), input_sequence);
        let (observations, jumps, slews) = engine.chase_stats();
        eprintln!("LTC sequence={input_sequence} polls=14 frames_seen={observations} jumps={jumps} slews={slews} max_rewind={max_rewind}");
        assert_eq!((observations, jumps, max_rewind), (1, 0, 0));
        capture.feed(&mut LtcDecoder::new(48_000, rate),
            &encode_sequence(&[(0, 0, 3, 23, false)], 48_000, rate));
        assert!(update_ltc_chase(&mut engine, Some(&capture), rate, &mut last_sequence).1.is_some());
        assert_eq!(engine.chase_stats().0, 2);
    }

    #[test]
    fn midi_delayed_drain_preserves_separate_receive_times() {
        use std::time::{Duration, Instant};

        let project = Project::new("MIDI timing fixture");
        let mut engine = PlaybackEngine::new(project, 0);
        engine.play_song_now("main");
        engine.set_frame_for_test(0);
        let started = Instant::now();
        let received = [started + Duration::from_millis(5), started + Duration::from_millis(75)];
        std::thread::sleep(Duration::from_millis(210));

        engine.set_midi_recording(true);
        let frames = received.map(|at| midi_capture_frame(&engine, "main", Some(at)));
        let first = showcore::midi_in::decode("fixture", &[0x90, 60, 100], 0.005).unwrap();
        let second = showcore::midi_in::decode("fixture", &[0x90, 61, 100], 0.075).unwrap();
        let recorded = engine.record_midi_event(&first, frames[0]).into_iter().chain(
            engine.record_midi_event(&second, frames[1])
        ).map(|gesture| gesture.start_frame).collect::<Vec<_>>();
        let expected = [0u64, 2];
        let max_error = frames.into_iter().zip(expected).map(|(got, want)| got.abs_diff(want)).max().unwrap();
        eprintln!("MIDI expected={expected:?} recorded={recorded:?} max_error={max_error}");
        assert_eq!(recorded, frames);
        assert!(max_error <= 1 && frames[0] < frames[1]);

        engine.set_playhead("other", 42);
        assert_eq!(midi_capture_frame(&engine, "other", Some(received[0])), 42);
        engine.seek(90);
        assert_eq!(midi_capture_frame(&engine, "main", Some(received[0])), 90);
    }

    #[test]
    #[ignore = "large synthetic WAV for the B21 RSS and IPC measurement"]
    fn b21_large_import_ipc_covers_the_entire_waveform() {
        use std::io::{Seek, SeekFrom, Write};
        use tauri::test::{get_ipc_response, mock_builder, mock_context, noop_assets, INVOKE_KEY};

        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("two-hours.wav");
        let rate = 16_000u32;
        let frames = rate * 2 * 3600;
        let bytes = frames * 2;
        let mut wav = std::fs::File::create(&source).unwrap();
        wav.write_all(b"RIFF").unwrap();
        wav.write_all(&(36 + bytes).to_le_bytes()).unwrap();
        wav.write_all(b"WAVEfmt \x10\0\0\0\x01\0\x01\0").unwrap();
        wav.write_all(&rate.to_le_bytes()).unwrap();
        wav.write_all(&(rate * 2).to_le_bytes()).unwrap();
        wav.write_all(b"\x02\0\x10\0data").unwrap();
        wav.write_all(&bytes.to_le_bytes()).unwrap();
        wav.seek(SeekFrom::Start(44 + bytes as u64 - 2)).unwrap();
        wav.write_all(&24_576i16.to_le_bytes()).unwrap();
        drop(wav);

        let project = Project::new("B21 fixture");
        let mut state = initial_inner(project.clone(), PlaybackEngine::new(project, 0));
        let package = root.path().join("fixture.showproj");
        state.package = Some(package.clone());
        let app = mock_builder()
            .manage(AppState {
                audio_lifecycle: Mutex::new(()), ltc_lifecycle: Arc::new(Mutex::new(())), save_operation: Mutex::new(()),
                inner: Arc::new(Mutex::new(state)), sink_log: Arc::new(Mutex::new(Vec::new())),
                t0: std::time::Instant::now(),
            })
            .invoke_handler(tauri::generate_handler![import_media])
            .build(mock_context(noop_assets())).unwrap();
        let view = tauri::WebviewWindowBuilder::new(&app, "main", Default::default()).build().unwrap();
        let before = std::time::Instant::now();
        let result = get_ipc_response(&view, tauri::webview::InvokeRequest {
            cmd: "import_media".into(), callback: tauri::ipc::CallbackFn(0), error: tauri::ipc::CallbackFn(1),
            url: "tauri://localhost".parse().unwrap(), headers: Default::default(),
            invoke_key: INVOKE_KEY.into(),
            body: tauri::ipc::InvokeBody::Json(serde_json::json!({"path": source})),
        }).unwrap().deserialize::<serde_json::Value>().unwrap();
        eprintln!("B21 IPC_ms={:.1} input_bytes={bytes}", before.elapsed().as_secs_f64() * 1000.0);
        let id = result["id"].as_str().unwrap();
        let cache: PeakPyramid = serde_json::from_slice(
            &std::fs::read(showcore::media::peaks_path(&package, id)).unwrap()
        ).unwrap();
        eprintln!("B21 analyzed_frames={} expected={frames}", cache.total_frames());
        assert_eq!(cache.total_frames(), frames as u64);
        assert!(cache.levels[0].last().unwrap().1 > 0.7, "marker near the end must be visible");
    }

    #[test]
    fn wave6_import_and_relink_reject_a_project_switch_during_io() {
        use std::fs;
        for relink in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let package = root.path().join("original.showproj");
            let source = root.path().join("new.wav");
            fs::write(&source, b"fixture").unwrap();
            let mut project = Project::new("original");
            let original = MediaRef {
                id: "same-id".into(), name: "old".into(), relative_path: "media/old.wav".into(),
                original_path: None, sha256: None, duration_secs: 1.0, sample_rate: 48_000,
            };
            project.media.push(original.clone());
            let engine = PlaybackEngine::new(project.clone(), 0);
            let mut inner = initial_inner(project, engine);
            inner.package = Some(package.clone());
            let state = Mutex::new(inner);
            let prepare = |destination: &std::path::Path, source: &std::path::Path| {
                let result = showcore::media::import_file(destination, source, |_| {
                    Ok((PeakPyramid::build(&[0.0; 64], 48_000, 32), 48_000, 1, 1.0))
                }).map_err(|error| error.to_string())?;
                // New/Open wins after the file is copied and before the old IPC resumes.
                let mut guard = state.lock().unwrap();
                guard.project = Project::new("replacement");
                guard.project.media.push(original.clone());
                guard.package = Some(root.path().join("replacement.showproj"));
                guard.revision += 1;
                Ok(result)
            };
            let path = source.display().to_string();
            let result = if relink { relink_media_with(&state, original.id.clone(), path, prepare) }
                else { import_media_with(&state, path, prepare) };
            assert!(result.is_err(), "stale operation must fail (relink={relink})");
            let replacement = state.lock().unwrap();
            assert_eq!(replacement.project.name, "replacement");
            assert_eq!(replacement.project.media, [original]);
            assert!(!package.join("media").exists());
            assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1, "staging cleaned");
        }
    }

    #[test]
    fn wave6_paste_targets_viewed_song_for_audio_and_cue() {
        use showcore::model::{instance::CueInstance, timeline::Clip};

        let mut project = Project::new("paste");
        project.add_folder("b", "B").unwrap();
        let mut audio = Clip::new("audio", "a1", 12, 30);
        audio.folder_id = Some("main".into());
        project.clips.insert(audio.id.clone(), audio);
        let mut cue = Cue::new("cue", "Cue");
        cue.smpte_frame = Some(1800);
        project.add_cue_to_folder(cue, "main").unwrap();
        let mut block = CueInstance::from_cue("block", &project.cues["cue"], 18, "v1");
        block.hidden = true;
        project.add_instance(block).unwrap();
        let clipboard = showcore::edit::Clipboard::capture(&project, &["audio".into(), "block".into()]).unwrap();

        for (song, frame) in [("main", 135), ("b", 87)] {
            project.active_folder_id = song.into();
            let ids = paste_into_active_song(&mut project, &clipboard, frame, None).unwrap();
            let pasted_audio = &project.clips[&ids[0]];
            assert_eq!(pasted_audio.folder_id.as_deref(), Some(song));
            assert_eq!(pasted_audio.start_frame, frame);
            let pasted_cue = &project.instances[&ids[1]];
            assert_eq!(pasted_cue.folder_id, song);
            assert_eq!(pasted_cue.start_frame, frame + 6);
            assert!(pasted_cue.hidden);
            assert_eq!(project.cues[&pasted_cue.cue_id].smpte_frame, None);
        }
        assert_eq!(project.cues["cue"].smpte_frame, Some(1800));
    }

    #[test]
    fn timeline_clipboard_uses_the_requested_lane_and_frame_without_losing_cue_data() {
        use showcore::model::{CueInstance, EnvPoint, Track, TrackKind};
        use tauri::test::{get_ipc_response, mock_builder, mock_context, noop_assets, INVOKE_KEY};

        let mut project = Project::new("Timeline clipboard");
        project.folders[0].tracks.push(Track::new("v4", "V4", TrackKind::Video));
        let mut cue = Cue::new("cue", "Effect");
        cue.osc_address = "/effect".into();
        project.add_cue_to_folder(cue, "main").unwrap();
        let mut block = CueInstance::from_cue("block", &project.cues["cue"], 90, "v2");
        block.mode = showcore::model::cue::CueMode::Float;
        block.envelope = vec![EnvPoint::clamped(0, 100), EnvPoint::clamped(10, 400)];
        project.add_instance(block.clone()).unwrap();
        project.add_instance(CueInstance::from_cue("sibling", &project.cues["cue"], 10, "v1")).unwrap();
        let inner = Arc::new(Mutex::new(initial_inner(project.clone(), PlaybackEngine::new(project, 0))));
        let app = mock_builder().manage(AppState {
            audio_lifecycle: Mutex::new(()), ltc_lifecycle: Arc::new(Mutex::new(())), save_operation: Mutex::new(()),
            inner: inner.clone(), sink_log: Arc::new(Mutex::new(Vec::new())), t0: std::time::Instant::now(),
        }).invoke_handler(tauri::generate_handler![clips_copy, clips_cut, clips_paste, clips_duplicate, clips_delete])
            .build(mock_context(noop_assets())).unwrap();
        let window = tauri::WebviewWindowBuilder::new(&app, "main", Default::default()).build().unwrap();
        let invoke = |cmd: &str, args| get_ipc_response(&window, tauri::webview::InvokeRequest {
            cmd: cmd.into(), callback: tauri::ipc::CallbackFn(0), error: tauri::ipc::CallbackFn(1),
            url: "tauri://localhost".parse().unwrap(), headers: Default::default(),
            invoke_key: INVOKE_KEY.into(), body: tauri::ipc::InvokeBody::Json(args),
        }).map(|r| r.deserialize::<serde_json::Value>().unwrap());
        let ids = serde_json::json!({"ids":["block"]});
        assert_eq!(invoke("clips_copy", ids.clone()).unwrap(), 1);
        let pasted = invoke("clips_paste", serde_json::json!({"frame":377,"track":"V4","song":"main"})).unwrap();
        let pasted_id = pasted[0].as_str().unwrap();
        {
            let mut g = inner.lock().unwrap();
            let instance = &g.project.instances[pasted_id];
            assert_eq!((instance.start_frame, instance.track.as_str()), (377, "v4"));
            assert_eq!(instance.envelope, block.envelope);
            g.project.folders[0].tracks.iter_mut().find(|lane| lane.id == "v4").unwrap().locked = true;
        }
        for command in ["clips_cut", "clips_duplicate", "clips_delete"] {
            let result = invoke(command, serde_json::json!({"ids":[pasted_id]}));
            assert_eq!(result.unwrap_err(), "Làn V4 đang khóa.");
        }
        assert_eq!(invoke("clips_paste", serde_json::json!({"frame":400,"track":"v4"})).unwrap_err(),
            "Làn V4 đang khóa.");
        let duplicate = invoke("clips_duplicate", ids.clone()).unwrap();
        assert!(inner.lock().unwrap().project.instances.contains_key(duplicate[0].as_str().unwrap()));
        assert_eq!(invoke("clips_cut", ids).unwrap(), 1);
        assert!(!inner.lock().unwrap().project.instances.contains_key("block"));
        let restored = invoke("clips_paste", serde_json::json!({"frame":200,"track":"v3"})).unwrap();
        let restored_id = restored[0].as_str().unwrap();
        assert_eq!(inner.lock().unwrap().project.instances[restored_id].envelope, block.envelope);
        invoke("clips_delete", serde_json::json!({"ids":[restored_id]})).unwrap();
        let g = inner.lock().unwrap();
        assert!(!g.project.instances.contains_key(restored_id));
        assert!(g.project.instances.contains_key("sibling"));
    }

    #[test]
    fn b01_routes_each_datagram_to_its_selected_receiver() {
        let a = UdpSocket::bind(("127.0.0.1", 0)).unwrap();
        let b = UdpSocket::bind(("127.0.0.1", 0)).unwrap();
        for socket in [&a, &b] { socket.set_read_timeout(Some(std::time::Duration::from_millis(150))).unwrap(); }
        let ports = [a.local_addr().unwrap().port(), b.local_addr().unwrap().port()];
        let mut p = Project::new("loopback");
        p.osc_outputs = ["a", "b"].into_iter().zip(ports).map(|(id, port)| {
            let mut target = showcore::model::project::OscTarget::new(id, id, "127.0.0.1", port);
            target.enabled = true;
            target
        }).collect();
        for (id, targets) in [("one", vec!["a".into()]), ("both", vec!["a".into(), "b".into()])] {
            let mut cue = Cue::new(id, id);
            cue.osc_address = format!("/{id}");
            cue.osc_out_ids = Some(targets);
            p.add_cue_to_folder(cue, "main").unwrap();
        }
        let mut engine = PlaybackEngine::new(p, 0);
        for port in ports { engine.enable_osc_destination("127.0.0.1", port); }
        engine.set_mode(OutputMode::Live);
        let mut sink = OscSink::new(Arc::new(Mutex::new(Vec::new())));
        let mut buf = [0; 1024];
        assert_eq!(engine.send_cue_now("one", None, &mut sink), 1);
        assert!(a.recv(&mut buf).is_ok());
        assert_eq!(b.recv(&mut buf).unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
        assert_eq!(engine.send_cue_now("both", None, &mut sink), 2);
        for socket in [&a, &b] {
            assert!(socket.recv(&mut buf).is_ok());
            assert_eq!(socket.recv(&mut buf).unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
        }
        assert_eq!(engine.snapshot().forwarded, 3);
    }

    #[test]
    fn resolume_playdirection_sends_the_selected_blocks_int_argument_over_udp() {
        let receiver = UdpSocket::bind(("127.0.0.1", 0)).unwrap();
        receiver.set_read_timeout(Some(std::time::Duration::from_secs(1))).unwrap();
        let port = receiver.local_addr().unwrap().port();
        let address = "/composition/layers/4/video/opacity/behaviour/playdirection";
        let mut project = Project::new("playdirection");
        project.osc_outputs[0].port = port;
        project.osc_outputs[0].enabled = true;
        let mut cue = Cue::new("direction", "Direction");
        cue.osc_address = address.into();
        cue.default_args.clear();
        project.add_cue_to_folder(cue, "main").unwrap();
        for value in 0..=2 {
            let mut block = showcore::model::CueInstance::from_cue(
                format!("direction-{value}"), &project.cues["direction"], 30 * value as u64, "v1",
            );
            block.args = vec![OscArg::Int(value)];
            project.add_instance(block).unwrap();
        }

        let mut engine = PlaybackEngine::new(project, 0);
        engine.enable_osc_destination("127.0.0.1", port);
        engine.set_mode(OutputMode::Live);
        let mut sink = OscSink::new(Arc::new(Mutex::new(Vec::new())));
        let check = |expected| {
            let mut bytes = [0; 512];
            let count = receiver.recv(&mut bytes).unwrap();
            let (_, packet) = rosc::decoder::decode_udp(&bytes[..count]).unwrap();
            assert_eq!(packet, rosc::OscPacket::Message(rosc::OscMessage {
                addr: address.into(), args: expected,
            }));
        };
        assert_eq!(engine.send_cue_now("direction", None, &mut sink), 1);
        check(vec![]);
        for value in 0..=2 {
            let id = format!("direction-{value}");
            assert_eq!(engine.send_cue_now("direction", Some(&id), &mut sink), 1);
            check(vec![rosc::OscType::Int(value)]);
        }
    }

    #[test]
    fn b02_pause_and_stop_release_the_original_hold_over_udp() {
        for stop in [false, true] {
            let original = UdpSocket::bind(("127.0.0.1", 0)).unwrap();
            let edited = UdpSocket::bind(("127.0.0.1", 0)).unwrap();
            for socket in [&original, &edited] {
                socket.set_read_timeout(Some(std::time::Duration::from_millis(150))).unwrap();
            }
            let mut project = Project::new("hold");
            project.osc_outputs[0].enabled = true;
            project.osc_outputs[0].port = original.local_addr().unwrap().port();
            let mut cue = Cue::new("hold", "Hold");
            cue.osc_address = "/original".into();
            cue.default_mode = showcore::model::cue::CueMode::Hold;
            cue.default_duration_frames = 100;
            project.add_cue_to_folder(cue, "main").unwrap();
            let cue = project.cues["hold"].clone();
            project.add_instance(showcore::model::instance::CueInstance::from_cue(
                "instance", &cue, 0, "v1",
            )).unwrap();
            let mut engine = PlaybackEngine::new(project.clone(), 0);
            engine.enable_osc_destination("127.0.0.1", project.osc_outputs[0].port);
            engine.set_mode(OutputMode::Live);
            engine.play_song_now("main");
            let mut sink = OscSink::new(Arc::new(Mutex::new(Vec::new())));
            engine.tick(&mut sink);
            let mut buffer = [0; 1024];
            let mut read = |socket: &UdpSocket| -> rosc::OscMessage {
                let bytes = socket.recv(&mut buffer).expect("expected OSC datagram");
                match rosc::decoder::decode_udp(&buffer[..bytes]).unwrap().1 {
                    rosc::OscPacket::Message(message) => message,
                    _ => panic!("unexpected OSC bundle"),
                }
            };
            assert_eq!(read(&original).args, vec![rosc::OscType::Int(1)]);
            engine.disable_osc_destination("127.0.0.1", project.osc_outputs[0].port);
            project.osc_outputs[0].port = edited.local_addr().unwrap().port();
            engine.enable_osc_destination("127.0.0.1", project.osc_outputs[0].port);
            project.cues.get_mut("hold").unwrap().osc_address = "/edited".into();
            engine.replace_project(project);
            if stop { engine.stop_playing(); } else { engine.pause_playing(); }
            assert_ne!(engine.clock().state(), showcore::TransportState::Playing);
            engine.drain_pending_manual(&mut sink);
            let release = read(&original);
            assert_eq!(release.addr, "/original");
            assert_eq!(release.args, vec![rosc::OscType::Int(0)]);
            assert!(edited.recv(&mut buffer).is_err());
        }
    }

    #[test]
    fn b06_stale_ltc_stops_scheduling_and_releases_hold_once() {
        use showcore::{chase::ChaseAction, ltc::{encode_sequence, LtcDecoder},
            ltc_input::LtcState, model::cue::CueMode, time::Rate, TransportState};
        let rate = Rate::FPS_30;
        let capture = LtcState::new();
        capture.feed(&mut LtcDecoder::new(48_000, rate),
            &encode_sequence(&[(0, 0, 0, 0, false)], 48_000, rate));

        let mut project = Project::new("LTC");
        project.osc_outputs[0].enabled = true;
        for (id, start, mode) in [("hold", 0, CueMode::Hold), ("future", 20, CueMode::Trigger)] {
            let mut cue = Cue::new(id, id);
            cue.osc_address = format!("/{id}");
            cue.default_mode = mode;
            cue.default_duration_frames = 100;
            project.add_cue_to_folder(cue, "main").unwrap();
            project.add_instance(showcore::model::instance::CueInstance::from_cue(
                id, &project.cues[id], start, "v1",
            )).unwrap();
        }
        let mut engine = PlaybackEngine::new(project, 0);
        engine.enable_osc_destination("127.0.0.1", 7001);
        engine.set_mode(OutputMode::Live);
        let mut last_sequence = None;
        assert_eq!(update_ltc_chase(&mut engine, Some(&capture), rate, &mut last_sequence),
            (true, Some(ChaseAction::Start)));
        let mut sink = PendingOsc::default();
        engine.tick(&mut sink);
        assert_eq!(sink.0.len(), 1);
        assert_eq!(sink.0[0].kind, EmissionKind::HoldStart);
        sink.0.clear();

        std::thread::sleep(std::time::Duration::from_millis(520));
        assert!(!capture.is_live(500));
        assert_eq!(update_ltc_chase(&mut engine, Some(&capture), rate, &mut last_sequence),
            (false, Some(ChaseAction::Stop)));
        assert_eq!(engine.clock().state(), TransportState::Stopped);
        assert_eq!(update_ltc_chase(&mut engine, Some(&capture), rate, &mut last_sequence), (false, None));
        engine.drain_pending_manual(&mut sink);
        assert_eq!(sink.0.len(), 1);
        assert_eq!(sink.0[0].kind, EmissionKind::HoldEnd);
        assert_eq!(sink.0[0].osc_address, "/hold");
    }

    #[test]
    fn b11_ltc_position_decodes_drop_frame_and_preserves_non_drop() {
        use showcore::{ltc::LtcFrame, time::Rate};
        let position = |rate, hours, minutes, seconds, frames, drop_frame| {
            ltc_position(&LtcFrame {
                hours, minutes, seconds, frames, drop_frame, user_bits: 0, end_sample: 0,
            }, rate)
        };
        let df = Rate::FPS_29_97;
        assert_eq!(position(df, 0, 0, 59, 29, true), Some(1799));
        assert_eq!(position(df, 0, 1, 0, 2, true), Some(1800));
        assert_eq!(position(df, 0, 9, 0, 2, true), Some(16184));
        assert_eq!(position(df, 0, 10, 0, 0, true), Some(17982));
        assert_eq!(position(df, 1, 0, 0, 0, true), Some(107892));
        assert_eq!(position(df, 0, 1, 0, 0, true), None);
        assert_eq!(position(Rate::FPS_25, 0, 1, 0, 0, false), Some(1500));
        assert_eq!(position(Rate::FPS_25, 1, 0, 0, 0, false), Some(90000));
        assert_eq!(position(Rate::FPS_30, 0, 1, 0, 0, false), Some(1800));
        assert_eq!(position(Rate::FPS_30, 1, 0, 0, 0, false), Some(108000));
    }

    #[test]
    fn b26_inspector_trim_rejects_past_end_and_same_lane_overlap() {
        let mut project = Project::new("trim");
        project.media.push(MediaRef {
            id: "media".into(), name: "5 seconds.wav".into(),
            relative_path: "media/test.wav".into(), original_path: None, sha256: None,
            duration_secs: 5.0, sample_rate: 48_000,
        });
        let mut clip = showcore::model::timeline::Clip::new("audio", "a1", 0, 90);
        clip.folder_id = Some("main".into());
        clip.media_id = Some("media".into());
        clip.source_out_secs = Some(3.0);
        project.clips.insert(clip.id.clone(), clip);
        assert!(set_audio_field_in_project(&mut project, "audio", "source_out_secs", 10.0, 30.0).is_err());
        assert_eq!(project.clips["audio"].duration_frames, 90);
        let mut next = project.clips["audio"].clone();
        next.id = "next".into();
        next.start_frame = 120;
        project.clips.insert(next.id.clone(), next);
        assert!(set_audio_field_in_project(&mut project, "audio", "source_out_secs", 5.0, 30.0).is_err());
        assert_eq!(project.clips["audio"].source_out_secs, Some(3.0));
        assert!(set_audio_field_in_project(&mut project, "audio", "start_frame", 31.0, 30.0).is_err());
        assert_eq!(project.clips["audio"].start_frame, 0);
        set_audio_field_in_project(&mut project, "audio", "start_frame", 30.0, 30.0).unwrap();
        set_audio_field_in_project(&mut project, "audio", "gain_db", -4.5, 30.0).unwrap();
        assert_eq!(project.clips["audio"].duration_frames, 90);
        assert_eq!(project.clips["audio"].start_frame, 30);
        assert_eq!(project.clips["audio"].gain_db, -4.5);
        assert_eq!(project.clips["next"].gain_db, 0.0);
        assert!(set_audio_field_in_project(&mut project, "audio", "gain_db", 13.0, 30.0).is_err());
        project.clips.remove("next");
        set_audio_field_in_project(&mut project, "audio", "source_out_secs", 5.0, 30.0).unwrap();
        assert_eq!(project.clips["audio"].duration_frames, 150);
    }

    #[test]
    fn b07_autosave_writer_does_not_hold_the_project_mutex() {
        use std::sync::mpsc;
        use std::time::Duration;
        let state = Arc::new(Mutex::new(Project::new("project")));
        let other = state.clone();
        let (writing, started) = mpsc::channel();
        let (release, blocked) = mpsc::channel();
        let job = std::thread::spawn(move || {
            with_autosave_snapshot(&other, |project| Some(project.clone()), |_| {
                writing.send(()).unwrap();
                blocked.recv().unwrap();
            });
        });
        started.recv_timeout(Duration::from_secs(2)).unwrap();
        let can_edit = state.try_lock().is_ok();
        release.send(()).unwrap();
        job.join().unwrap();
        assert!(can_edit, "autosave kept the project locked during the write");
    }
}

#[cfg(test)]
mod project_replacement_tests {
    use super::*;

    #[test]
    fn b16_unnamed_project_can_find_its_worker_mirror() {
        let scratch = tempfile::tempdir().unwrap();
        let worker = autosave::AutosaveWorker::start().unwrap();
        let project = Project::new("Unsaved draft");
        worker.write_and_wait(worker.snapshot(scratch.path().to_owned(), &project, None)).unwrap();
        let destination = recovery_package(None, scratch.path()).expect("scratch recovery destination");
        assert!(showcore::persist::autosave_is_newer(&destination));
        assert_eq!(showcore::persist::recover_autosave(&destination).unwrap().project, project);
    }

    #[test]
    fn b15_waveform_is_loaded_after_reopening_with_a_fresh_state() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("fixture.wav");
        let package = temp.path().join("test.showproj");
        std::fs::write(&source, b"synthetic audio").unwrap();
        let imported = showcore::media::import_file(&package, &source, |_| {
            Ok((PeakPyramid::build(&[0.2, -0.2], 48_000, 16), 48_000, 1, 2.0 / 48_000.0))
        }).unwrap();
        let id = imported.media.id.clone();
        let mut project = Project::new("Waveform");
        project.media.push(imported.media);
        showcore::save_package(&package, &project).unwrap();
        let project = showcore::load_package(&package).unwrap().project;
        let mut g = initial_inner(project.clone(), PlaybackEngine::new(project, 0));
        g.package = Some(package);
        let data = waveform_data(&Mutex::new(g), &id, 128).unwrap().unwrap();
        assert!(!data.is_empty(), "the package still contains its waveform cache");
    }

    #[test]
    fn removing_library_media_keeps_source_and_package_files_and_protects_timeline() {
        let temp = tempfile::tempdir().unwrap();
        let original = temp.path().join("Track.wav");
        let package = temp.path().join("music.showproj");
        let bytes = b"unchanged audio bytes";
        std::fs::write(&original, bytes).unwrap();
        let imported = showcore::media::import_file(&package, &original, |_| {
            Ok((PeakPyramid::build(&[0.2, -0.2], 48_000, 16), 48_000, 1, 2.0))
        }).unwrap();
        let id = imported.media.id.clone();
        let copy = package.join(&imported.media.relative_path);
        let mut project = Project::new("Music");
        project.media.push(imported.media);
        let clip = project.place_audio(&id, "a1", 0, 30.0).unwrap();
        let mut cue = showcore::Cue::new("timecode", "Keep");
        cue.smpte_frame = Some(1234);
        project.add_cue_to_folder(cue, "main").unwrap();
        project.add_instance(showcore::model::CueInstance::from_cue("event", &project.cues["timecode"], 42, "v1")).unwrap();
        let mut g = initial_inner(project.clone(), PlaybackEngine::new(project, 0));
        g.package = Some(package.clone());
        assert!(remove_library_media(&mut g, &id, &[]).unwrap_err().contains("timeline"));
        assert_eq!(g.project.media.len(), 1);
        assert!(g.project.clips.contains_key(&clip));
        assert!(!g.dirty);

        let mut timeline = g.project.clone();
        timeline.clips.get_mut(&clip).unwrap().cue_id = Some("timecode".into());
        delete_timeline_items(&mut timeline, std::slice::from_ref(&clip)).unwrap();
        assert_eq!(timeline.instances["event"].start_frame, 42);
        assert_eq!(timeline.cues["timecode"].smpte_frame, Some(1234));
        remove_library_media(&mut g, &id, std::slice::from_ref(&clip)).unwrap();
        assert!(g.dirty && g.project.media.is_empty() && g.project.clips.is_empty());
        let undone = g.history.undo(&g.project).unwrap();
        assert!(undone.media.iter().any(|item| item.id == id) && undone.clips.contains_key(&clip));
        showcore::save_package(&package, &g.project).unwrap();
        let loaded = showcore::load_package(&package).unwrap().project;
        assert!(loaded.media.is_empty());
        assert_eq!(loaded.active_folder_id, "main");
        assert_eq!(loaded.instances["event"].start_frame, 42);
        assert_eq!(loaded.cues["timecode"].smpte_frame, Some(1234));
        assert_eq!(std::fs::read(original).unwrap(), bytes);
        assert_eq!(std::fs::read(copy).unwrap(), bytes);
    }

    #[test]
    fn f01_an_edit_after_confirmation_preserves_the_current_project() {
        let project = Project::new("Current");
        let mut g = initial_inner(project.clone(), PlaybackEngine::new(project, 0));
        touch(&mut g);
        let confirmed = g.revision.to_string();
        touch(&mut g);
        assert!(replace_with_new_project(&mut g, "Replacement".into(), Some(&confirmed)).is_err());
        assert_eq!(g.project.name, "Current");
    }

    #[test]
    fn f02_new_ids_are_random_and_never_reuse_a_loaded_document_id() {
        use std::collections::HashSet;
        // A document opened from disk already owns inst-1…inst-12 and cue-1…cue-12.
        let mut project = Project::new("Loaded");
        let folder = project.active_folder_id.clone();
        for n in 1..=12u64 {
            project.add_cue_to_folder(Cue::new(format!("cue-{n}"), format!("Cue {n}")), &folder).unwrap();
        }
        for n in 1..=12u64 {
            let cue = project.cues.get(&format!("cue-{n}")).cloned().unwrap();
            let inst = showcore::model::CueInstance::from_cue(&format!("inst-{n}"), &cue, n, "v1");
            project.add_instance(inst).unwrap();
        }
        let g = initial_inner(project.clone(), PlaybackEngine::new(project.clone(), 0));

        let inst_id = fresh_id("inst", |candidate| g.project.instances.contains_key(candidate));
        assert!(!g.project.instances.contains_key(&inst_id), "fresh instance id must be free: {inst_id}");
        let cue_id = fresh_id("cue", |candidate| g.project.cues.contains_key(candidate));
        assert!(!g.project.cues.contains_key(&cue_id), "fresh cue id must be free: {cue_id}");

        let tokens: HashSet<String> = (0..512).map(|_| fresh_token()).collect();
        assert_eq!(tokens.len(), 512, "tokens must not repeat");
        assert!(tokens.iter().all(|t| t.len() == 12 && t.chars().all(|c| c.is_ascii_hexdigit())));
        assert_eq!(CUE_DEFAULT_NAME, "Cue mới");
    }

    #[test]
    fn f03_add_cue_at_never_collides_on_a_document_that_already_owns_ids() {
        use tauri::test::{get_ipc_response, mock_builder, mock_context, noop_assets, INVOKE_KEY};

        // The document the operator opened already owns inst-1…inst-12 and cue-1…cue-12.
        let mut project = Project::new("Loaded");
        let folder = project.active_folder_id.clone();
        for n in 1..=12u64 {
            project.add_cue_to_folder(Cue::new(format!("cue-{n}"), format!("Cue {n}")), &folder).unwrap();
        }
        for n in 1..=12u64 {
            let cue = project.cues.get(&format!("cue-{n}")).cloned().unwrap();
            let inst = showcore::model::CueInstance::from_cue(&format!("inst-{n}"), &cue, n, "v1");
            project.add_instance(inst).unwrap();
        }
        let state = initial_inner(project.clone(), PlaybackEngine::new(project, 0));
        let app = mock_builder()
            .manage(AppState {
                audio_lifecycle: Mutex::new(()), ltc_lifecycle: Arc::new(Mutex::new(())), save_operation: Mutex::new(()),
                inner: Arc::new(Mutex::new(state)), sink_log: Arc::new(Mutex::new(Vec::new())),
                t0: std::time::Instant::now(),
            })
            .invoke_handler(tauri::generate_handler![add_cue_at])
            .build(mock_context(noop_assets())).unwrap();
        let view = tauri::WebviewWindowBuilder::new(&app, "main", Default::default()).build().unwrap();

        let mut ids = std::collections::HashSet::new();
        for frame in 0..14u64 {
            let result: serde_json::Value = get_ipc_response(&view, tauri::webview::InvokeRequest {
                cmd: "add_cue_at".into(), callback: tauri::ipc::CallbackFn(0), error: tauri::ipc::CallbackFn(1),
                url: "tauri://localhost".parse().unwrap(), headers: Default::default(),
                invoke_key: INVOKE_KEY.into(),
                body: tauri::ipc::InvokeBody::Json(serde_json::json!({"frame": frame, "track": "v1"})),
            }).expect("right-click add must work on a document that already owns inst-1…inst-12")
              .deserialize::<serde_json::Value>().unwrap();
            let inst = result["instance_id"].as_str().unwrap().to_string();
            assert!(inst.starts_with("inst-"), "unexpected instance id {inst}");
            assert!(ids.insert(inst), "instance ids must never repeat");
        }
    }
}
