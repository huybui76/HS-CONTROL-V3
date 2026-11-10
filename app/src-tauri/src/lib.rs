//! Tauri shell. Contains NO timing logic: it translates commands into core
//! intents and reads snapshots back. The core owns time.

use std::net::UdpSocket;
use std::sync::{Arc, Mutex};

use showcore::engine::{Emission, EmissionKind, PlaybackEngine, Sink};
use showcore::model::cue::{Cue, CueMode, OscArg};
use showcore::model::project::Project;
use showcore::router::OutputMode;
use showcore::time::frames_to_timecode;
use tauri::State;

/// Performs real OSC output. The engine only calls this after the router has
/// decided Forward, so SAFE mode never reaches here.
struct OscSink {
    log: Arc<Mutex<Vec<(f64, String)>>>,
    t0: std::time::Instant,
    /// "host:port" strings, refreshed from the project on every tick.
    targets: Vec<String>,
    /// reused socket: opening one per message is wasteful and was a real
    /// per-emission cost in the first version of this sink.
    sock: UdpSocket,
}

impl OscSink {
    fn new(log: Arc<Mutex<Vec<(f64, String)>>>) -> Self {
        OscSink {
            log,
            t0: std::time::Instant::now(),
            targets: Vec::new(),
            sock: UdpSocket::bind("0.0.0.0:0").expect("bind osc sink"),
        }
    }
}

impl Sink for OscSink {
    fn send(&mut self, e: &Emission) {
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
        let Ok(bytes) = rosc::encoder::encode(&pkt) else { return };
        // Targets are supplied by the engine; the engine already filtered by router.
        for t in self.targets.iter() {
            let _ = self.sock.send_to(&bytes, t.as_str());
        }
        let kind = match e.kind {
            EmissionKind::Trigger => "trigger",
            EmissionKind::HoldStart => "hold",
            EmissionKind::HoldEnd => "release",
        };
        let mut log = self.log.lock().unwrap();
        log.push((self.t0.elapsed().as_secs_f64(), format!("{kind} {}", e.osc_address)));
        if log.len() > 500 { log.drain(0..100); }
    }
}

pub struct AppState {
    pub inner: Arc<Mutex<Inner>>,
    pub sink_log: Arc<Mutex<Vec<(f64, String)>>>,
    t0: std::time::Instant,
}

pub struct Inner {
    pub engine: PlaybackEngine,
    pub project: Project,
    pub next_id: u64,
}

impl AppState {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> { self.inner.lock().unwrap() }
}

/// The master tick loop. This is the ONLY place the scheduler advances.
/// It runs on a dedicated thread so playback is independent of the UI event
/// loop: minimising or hiding the window cannot stall the show.
fn spawn_tick_thread(inner: Arc<Mutex<Inner>>) -> Arc<Mutex<Vec<(f64, String)>>> {
    let log = Arc::new(Mutex::new(Vec::new()));
    let log_for_thread = log.clone();
    std::thread::Builder::new()
        .name("show-tick".into())
        .spawn(move || {
            let mut sink = OscSink::new(log_for_thread);
            loop {
                {
                    let mut g = inner.lock().unwrap();
                    sink.targets = g
                        .project
                        .osc_outputs
                        .iter()
                        .filter(|o| o.enabled)
                        .map(|o| format!("{}:{}", o.host, o.port))
                        .collect();
                    // Only advance the show while actually playing; a paused or
                    // stopped transport must not consume scheduler passes.
                    if g.engine.clock().state() == showcore::TransportState::Playing {
                        let _ = g.engine.tick(&mut sink);
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        })
        .expect("failed to spawn tick thread");
    // Returned so `diagnostics` can read what was really sent.
    log
}

fn snapshot_dto(g: &Inner) -> SnapshotDto {
    let snap = g.engine.snapshot();
    let tc = frames_to_timecode(snap.frame + g.project.offset_frames, g.project.rate, g.project.drop_frame)
        .map(|t| t.to_string())
        .unwrap_or_else(|_| "00:00:00:00".into());
    let mut cues: Vec<CueDto> = g.project.cues.values().map(|c| CueDto {
        id: c.id.clone(),
        name: c.name.clone(),
        mode: c.mode.as_str(),
        osc_address: c.osc_address.clone(),
        args: serde_json::to_value(&c.args).unwrap_or(serde_json::Value::Null),
        enabled: c.enabled,
        duration_frames: c.duration_frames,
        trigger_frame: c.trigger_frame,
        color: c.color.clone(),
    }).collect();
    cues.sort_by(|a, b| a.trigger_frame.cmp(&b.trigger_frame).then(a.id.cmp(&b.id)));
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
        active_folder: g.project.active_folder_id.clone(),
        folders: g.project.folders.iter().map(|f| FolderDto {
            id: f.id.clone(), name: f.name.clone(), cue_count: f.children.len(),
        }).collect(),
    }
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
    active_folder: String,
    folders: Vec<FolderDto>,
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
    trigger_frame: u64,
    color: String,
}

#[derive(serde::Serialize)]
struct FolderDto { id: String, name: String, cue_count: usize }

#[tauri::command]
fn snapshot(st: State<AppState>) -> SnapshotDto {
    let g = st.lock();
    snapshot_dto(&g)
}

#[tauri::command]
fn transport_play(st: State<AppState>) { st.lock().engine.play(); }

#[tauri::command]
fn transport_pause(st: State<AppState>) { st.lock().engine.pause(); }

#[tauri::command]
fn transport_stop(st: State<AppState>) { st.lock().engine.stop(); }

#[tauri::command]
fn transport_seek(st: State<AppState>, frame: u64) { st.lock().engine.seek(frame); }

#[tauri::command]
fn transport_nudge(st: State<AppState>, seconds: i64) {
    let mut g = st.lock();
    let cur = g.engine.clock().frame() as i64;
    let fps = g.project.rate.as_f64();
    let next = (cur + (seconds as f64 * fps).round() as i64).max(0) as u64;
    g.engine.seek(next);
}

#[tauri::command]
fn set_output_mode(st: State<AppState>, mode: String) {
    let mut g = st.lock();
    let m = if mode == "live" { OutputMode::Live } else { OutputMode::Safe };
    g.engine.set_mode(m);
    if m == OutputMode::Live {
        if let Some(o) = g.project.osc_outputs.first().cloned() {
            g.engine.enable_osc_destination(&o.host, o.port);
        }
    }
}

#[tauri::command]
fn add_cue(st: State<AppState>, frame: u64) -> Result<String, String> {
    let mut g = st.lock();
    g.next_id += 1;
    let id = format!("cue-{}", g.next_id);
    let mut c = Cue::new(&id, format!("Cue {}", g.next_id));
    c.trigger_frame = frame;
    c.osc_address = "/composition/layers/1/clips/1/connect".into();
    c.args = vec![OscArg::Int(1)];
    c.mode = CueMode::Trigger;
    g.project.add_cue(c).map_err(|e| e.to_string())?;
    // keep the engine's project view in sync
    let snapshot = g.project.clone();
    g.engine.replace_project(snapshot);
    Ok(id)
}

#[tauri::command]
fn remove_cue(st: State<AppState>, id: String) {
    let mut g = st.lock();
    g.project.remove_cue(&id);
    let snapshot = g.project.clone();
    g.engine.replace_project(snapshot);
}

#[tauri::command]
fn move_cue(st: State<AppState>, id: String, delta: i64) {
    let mut g = st.lock();
    g.project.move_cue(&id, delta as i32);
}

#[tauri::command]
fn move_cue_to_frame(st: State<AppState>, id: String, frame: u64) {
    let mut g = st.lock();
    if let Some(c) = g.project.cues.get_mut(&id) { c.trigger_frame = frame; }
    let snapshot = g.project.clone();
    g.engine.replace_project(snapshot);
}

#[tauri::command]
fn set_cue_field(st: State<AppState>, id: String, field: String, value: serde_json::Value) -> Result<(), String> {
    let mut g = st.lock();
    {
        let c = g.project.cues.get_mut(&id).ok_or_else(|| format!("no cue {id}"))?;
        match field.as_str() {
            "name" => c.name = value.as_str().unwrap_or_default().to_string(),
            "osc_address" => c.osc_address = value.as_str().unwrap_or_default().to_string(),
            "enabled" => c.enabled = value.as_bool().unwrap_or(true),
            "trigger_frame" => c.trigger_frame = value.as_u64().unwrap_or(0),
            "duration_frames" => c.duration_frames = value.as_u64().unwrap_or(1).max(1),
            "mode" => {
                c.mode = match value.as_str().unwrap_or("trigger") {
                    "hold" => CueMode::Hold,
                    "float" => CueMode::Float,
                    _ => CueMode::Trigger,
                }
            }
            "color" => c.color = value.as_str().unwrap_or("#46f0b0").to_string(),
            other => return Err(format!("unknown cue field {other}")),
        }
    }
    let snapshot = g.project.clone();
    g.engine.replace_project(snapshot);
    Ok(())
}

#[tauri::command]
fn save_project(st: State<AppState>, path: String) -> Result<(), String> {
    let g = st.lock();
    showcore::save_package(std::path::Path::new(&path), &g.project)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn load_project(st: State<AppState>, path: String) -> Result<(), String> {
    let l = showcore::load_package(std::path::Path::new(&path)).map_err(|e| e.to_string())?;
    let mut g = st.lock();
    g.project = l.project;
    let snapshot = g.project.clone();
    g.engine.replace_project(snapshot);
    Ok(())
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
        "sent": log.len(),
        "recent": log.iter().rev().take(10).map(|(t, a)| serde_json::json!({"t": t, "what": a})).collect::<Vec<_>>(),
        "uptime_s": st.t0.elapsed().as_secs_f64(),
    })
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

    let inner = Arc::new(Mutex::new(Inner { engine, project, next_id: 0 }));
    let sink_log = spawn_tick_thread(inner.clone());

    let st = AppState {
        inner,
        sink_log,
        t0: std::time::Instant::now(),
    };

    tauri::Builder::default()
        .manage(st)
        .invoke_handler(tauri::generate_handler![
            snapshot, transport_play, transport_pause, transport_stop,
            transport_seek, transport_nudge, set_output_mode,
            add_cue, remove_cue, move_cue, move_cue_to_frame, set_cue_field,
            save_project, load_project, diagnostics
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
