# MIDI REC → OSC Learn Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Turn recorded MIDI gestures into real cues on per-control R rows, learn each control's Resolume OSC address and clip length, play those cues back over OSC, and let float controls carry an editable 0–1 envelope.

**Architecture:** The core crate grows four small modules (`.avc` reader, learn state machine, gesture→cue recorder, envelope scheduling) and the existing snapshot-undo is taught to treat MIDI-owned objects as a performance layer outside its snapshot domain. The Tauri layer only wires tick-thread calls and DTO/commands; the React layer adds a record bar, inspector fields, the envelope editor, and stops drawing the old `midi_captures` table.

**Tech Stack:** Rust 2021 (`showcore`), Tauri 2, React 19 + TypeScript, canvas timeline, `quick-xml` 0.42 (already present in the app lockfile via `plist`).

**Spec:** `docs/superpowers/specs/2026-11-17-midi-rec-osc-learn-design.md`

## Global Constraints

- Schema is additive: every new field is `#[serde(default)]` (or `skip_serializing_if`) and `SCHEMA_VERSION` goes 5 → 6.
- Frames are integers at `Project::rate.nominal()`; a "1 second" default is `rate.nominal()` frames, never a literal 30.
- `midi_captures` / `midi_lanes` stay in the type system for reading old files; nothing writes them after migration.
- The engine never performs I/O; every send goes through `Sink`/router, and every document mutation in the tick thread stays outside `edit()`.
- Recorded cues and instances with `recorded = true` are never part of an undo snapshot.
- Only new dependency: `quick-xml = "0.42"` in `crates/showcore/Cargo.toml`.
- UI copy is Vietnamese, matching the existing operator vocabulary ("chưa gán", "Bản ghi", "Dọn trùng", "Phát ngay").
- Tests run with `cargo test --release --manifest-path crates/showcore/Cargo.toml`; the whole gate is `./tools/check.sh`.

## Review Focus

1. `.avc` missing, unreadable, malformed, or larger than 64 MB → `load()` returns an error string and an empty clip table; nothing panics and the Inspector still allows manual length entry.
2. Recorded blocks must survive `undo`, `redo`, and a later lane deletion — no block may disappear, duplicate, or point at a missing lane.
3. A foreign key pressed inside the learn window must not bind its OSC address to the armed cue.
4. Two different keys mapped to the same Resolume address, and a repeated `connect` echo of an already-known address → exactly one cue row per address, and `Dọn trùng` leaves both MIDI cues alone.
5. Envelope edge cases: zero points, one point, points beyond the block end, values above 1000 / below 0 → clamped, no divide-by-zero, no panic.

---

### Task 1: Resolume composition reader

**Files:**
- Create: `crates/showcore/src/resolume_map.rs`
- Modify: `crates/showcore/src/lib.rs` (add `pub mod resolume_map;`)
- Modify: `crates/showcore/Cargo.toml` (add `quick-xml = "0.42"` under `[dependencies]`)
- Test: inline `#[cfg(test)] mod tests` in `resolume_map.rs`

**Interfaces:**
- Produces:
  - `pub struct ResolumeClip { pub layer: u16, pub column: u16, pub name: String, pub duration_secs: f64, pub file: Option<String> }`
  - `pub struct CompositionMap { pub file: Option<std::path::PathBuf>, pub clips: Vec<ResolumeClip>, pub error: Option<String> }`
  - `pub fn parse_avc(xml: &str) -> Result<Vec<ResolumeClip>, String>`
  - `pub fn locate(dir: Option<&std::path::Path>) -> Option<std::path::PathBuf>`
  - `pub fn load(dir: Option<&std::path::Path>) -> CompositionMap`
  - `pub fn clip_for_address<'a>(clips: &'a [ResolumeClip], address: &str) -> Option<&'a ResolumeClip>`

- [ ] **Step 1: Write the failing tests**

```rust
fn sample_avc() -> &'static str {
    r#"<?xml version="1.0" encoding="UTF-8"?>
<Composition>
  <Layer uniqueId="1">
    <Clip name="Clip" uniqueId="11" layerIndex="0" columnIndex="0">
      <PreloadData><VideoFile value="/media/a.mov"/></PreloadData>
      <Params name="Params"><Param name="Name" T="STRING" default="A" value="A"/></Params>
      <Transport name="Transport"><Params name="Params">
        <ParamRange name="Position" T="DOUBLE" default="0" value="0">
          <DurationSource defaultDuration="7.0s"/>
        </ParamRange>
      </Params></Transport>
    </Clip>
    <Clip name="Clip" uniqueId="12" layerIndex="1" columnIndex="2">
      <Params name="Params"><Param name="Name" T="STRING" default="B" value="B"/></Params>
      <Transport name="Transport"><Params name="Params">
        <ParamRange name="Position" T="DOUBLE" default="0" value="0">
          <DurationSource defaultDuration="10s"/>
        </ParamRange>
      </Params></Params></Transport>
    </Clip>
  </Layer>
</Composition>"#
}

#[test]
fn parses_layer_column_name_and_duration() {
    let clips = parse_avc(sample_avc()).unwrap();
    assert_eq!(clips.len(), 2);
    assert_eq!((clips[0].layer, clips[0].column), (0, 0));
    assert_eq!(clips[0].name, "A");
    assert_eq!(clips[0].duration_secs, 7.0);
    assert_eq!(clips[0].file.as_deref(), Some("/media/a.mov"));
    assert_eq!((clips[1].layer, clips[1].column), (1, 2));
    assert_eq!(clips[1].duration_secs, 10.0);
}

#[test]
fn malformed_xml_is_an_error_not_a_panic() {
    assert!(parse_avc("<Composition><Clip").is_err());
}

#[test]
fn a_clip_without_a_duration_source_still_parses() {
    let xml = r#"<Composition><Clip layerIndex="0" columnIndex="3">
        <Params><Param name="Name" value="NoDur"/></Params></Clip></Composition>"#;
    let clips = parse_avc(xml).unwrap();
    assert_eq!(clips.len(), 1);
    assert_eq!(clips[0].duration_secs, 0.0);
    assert_eq!(clips[0].name, "NoDur");
}

#[test]
fn address_lookup_maps_layer_and_clip_one_based() {
    let clips = parse_avc(sample_avc()).unwrap();
    let c = clip_for_address(&clips, "/composition/layers/1/clips/1/connect").unwrap();
    assert_eq!(c.name, "A");
    let c = clip_for_address(&clips, "/composition/layers/2/clips/3/connect").unwrap();
    assert_eq!(c.name, "B");
    assert!(clip_for_address(&clips, "/composition/columns/2/connect").is_none());
    assert!(clip_for_address(&clips, "/composition/layers/9/clips/9/connect").is_none());
}

#[test]
fn a_missing_directory_is_reported_as_a_value() {
    let m = load(Some(std::path::Path::new("/definitely/not/here")));
    assert!(m.clips.is_empty());
    assert!(m.error.is_some());
}
```

- [ ] **Step 2: Run the tests, expect failure**

Run: `cargo test --release --manifest-path crates/showcore/Cargo.toml resolume_map`
Expected: compile error, `resolume_map` does not exist.

- [ ] **Step 3: Implement the module**

Stream with `quick_xml::Reader`; on `Event::Start` with name `Clip`, read attributes `layerIndex`/`columnIndex` (default 0) and enter a per-clip collector; inside it capture the first `Param` whose `name == "Name"` (`value` attr), the first `VideoFile` `value`, and the first `DurationSource` `defaultDuration`; on the clip's `Event::End` push `ResolumeClip`. Parse durations by trimming a trailing `s` and `f64::parse`, defaulting to `0.0` on failure. `locate` checks `TC404_RESOLUME_DIR`, then `~/Documents/Resolume Arena/Compositions`, then `~/Documents/Resolume Avenue/Compositions`, picking the newest `*.avc` by mtime. `load` refuses files over 64 MB with `error: Some("file too large")` and never unwraps.

- [ ] **Step 4: Run the tests, expect pass**

Run: `cargo test --release --manifest-path crates/showcore/Cargo.toml resolume_map`
Expected: `test result: ok. 5 passed`.

- [ ] **Step 5: Commit**

```bash
git add crates/showcore/src/resolume_map.rs crates/showcore/src/lib.rs crates/showcore/Cargo.toml crates/showcore/Cargo.lock
git commit -m "feat(core): read Resolume .avc clip names and durations"
```

---

### Task 2: Model fields, envelope type, schema v6 migration

**Files:**
- Modify: `crates/showcore/src/model/cue.rs`
- Modify: `crates/showcore/src/model/instance.rs`
- Modify: `crates/showcore/src/model/midi_capture.rs` (`MidiConfig.learn_window_ms`)
- Modify: `crates/showcore/src/model/project.rs` (`SCHEMA_VERSION`, `migrate_midi_captures`)
- Modify: `crates/showcore/src/model/mod.rs` (re-export `EnvPoint`, `LengthSource`)
- Modify: `crates/showcore/src/persist.rs` (call the migration when `found < 6`)
- Test: inline tests in `cue.rs`, `instance.rs`, `project.rs`

**Interfaces:**
- Produces:
  - `pub enum LengthSource { Default, Resolume, Manual }` (`#[serde(rename_all = "snake_case")]`, `Default` is `#[default]`)
  - `Cue { midi_key: Option<MidiControlKey>, midi_track: Option<String>, video_length_frames: Option<u64>, clip_name: Option<String>, length_source: LengthSource, piano_detected: bool, piano_choice_made: bool }`
  - `pub struct EnvPoint { pub at: u64, pub value_milli: u16 }` with `EnvPoint::clamped(at, value_milli)`
  - `CueInstance { envelope: Vec<EnvPoint>, recorded: bool }`
  - `MidiConfig { ports: Vec<String>, learn_window_ms: u64 }` defaulting to 200
  - `Project::migrate_midi_captures(&mut self)`

- [ ] **Step 1: Write the failing tests**

In `model/project.rs`:

```rust
#[test]
fn a_v5_document_loads_without_the_new_cue_fields() {
    let json = serde_json::json!({
        "schema_version": 5, "name": "t", "rate": {"num": 30.0, "den": 1.0},
        "active_folder_id": "main",
        "folders": [{"id": "main", "name": "Chính", "children": [], "tracks": []}],
        "cues": {"c1": {"id": "c1", "folder_id": "main", "name": "OPENING"}},
        "instances": {}
    });
    let p: Project = serde_json::from_value(json).unwrap();
    let c = p.cues.get("c1").unwrap();
    assert!(c.midi_key.is_none());
    assert!(c.midi_track.is_none());
    assert_eq!(c.length_source, crate::model::cue::LengthSource::Default);
    assert!(!c.piano_detected);
}

#[test]
fn legacy_captures_become_cues_and_instances_once() {
    let mut p = Project::new("t");
    let song = p.active_folder_id.clone();
    let key = crate::model::midi_capture::MidiControlKey::new(
        "K", 1, crate::model::midi_capture::MidiControlKind::Note, 60);
    let lane = p.midi_lane_for(&song, &key).unwrap();
    p.midi_captures.push(crate::model::midi_capture::MidiCapture {
        id: "mc-1".into(), lane_id: lane.clone(), folder_id: song.clone(),
        start_frame: 30, duration_frames: 15, value_start: 100, value_end: 0,
        channel: 1, kind: crate::model::midi_capture::MidiControlKind::Note,
        recorded_at_frame: 30,
    });
    p.migrate_midi_captures();
    assert_eq!(p.cues.values().filter(|c| c.midi_key.is_some()).count(), 1);
    assert_eq!(p.instances.values().filter(|i| i.recorded).count(), 1);
    let i = p.instances.values().find(|i| i.recorded).unwrap();
    assert_eq!((i.start_frame, i.duration_frames), (30, 15));
    let c = p.cues.values().find(|c| c.midi_key.is_some()).unwrap();
    assert_eq!(c.name, "MIDI C4 (60) · ch1");
    // second run is a no-op
    p.migrate_midi_captures();
    assert_eq!(p.instances.values().filter(|i| i.recorded).count(), 1);
}

#[test]
fn env_points_clamp_to_the_unit_range() {
    let p = crate::model::instance::EnvPoint::clamped(5, 4000);
    assert_eq!(p, crate::model::instance::EnvPoint { at: 5, value_milli: 1000 });
    let p = crate::model::instance::EnvPoint::clamped(5, 9000);
    assert_eq!(p.value_milli, 1000);
}
```

- [ ] **Step 2: Run the tests, expect failure**

Run: `cargo test --release --manifest-path crates/showcore/Cargo.toml model::`
Expected: compile errors for the missing fields.

- [ ] **Step 3: Add the fields and the migration**

Fields exactly as in **Interfaces**. `Cue::new` seeds `length_source: Default`, both flags `false`, `video_length_frames: None`, `clip_name: None`, `midi_key/midi_track: None`. `CueInstance::from_cue` seeds `envelope: vec![]`, `recorded: false`. `migrate_midi_captures` groups `midi_captures` by `lane_id`, skips any lane with no matching `MidiLane`, creates one cue per lane (`id = "midi-cue-{lane_key_short}-{n}"`, avoiding collisions by suffixing), one `recorded` instance per capture on the lane's `track`, and sets `midi_key` + `midi_track` on the cue. Clear `midi_captures` afterwards. Call it from `persist::migrate` right after `ensure_default_lanes()` when `found < 6`; bump `SCHEMA_VERSION` to 6 and add the `if found < 6 { value["schema_version"] = json!(6); }` step alongside the others.

- [ ] **Step 4: Run the tests, expect pass**

Run: `cargo test --release --manifest-path crates/showcore/Cargo.toml`
Expected: the full suite passes, including the three new tests.

- [ ] **Step 5: Commit**

```bash
git add crates/showcore/src/model crates/showcore/src/persist.rs
git commit -m "feat(core): midi cue fields, envelope points, v6 migration"
```

---

### Task 3: Recorder emits gestures with press/release phases

**Files:**
- Modify: `crates/showcore/src/record.rs`
- Test: inline tests in `record.rs` (replace the capture-shaped assertions)

**Interfaces:**
- Produces:
  - `pub enum GesturePhase { Press, Sample, Release, Point }`
  - `pub struct Gesture { pub key: MidiControlKey, pub channel: u8, pub kind: MidiControlKind, pub phase: GesturePhase, pub start_frame: u64, pub duration_frames: u64, pub value_start: u8, pub value_end: u8 }`
  - `pub struct RecorderOutput { pub gestures: Vec<Gesture> }`
  - `MidiRecorder::new()`, `set_default_frames(u64)`, `feed(&MidiInEvent, frame) -> RecorderOutput`, `tick(frame) -> RecorderOutput`, `flush(frame) -> Vec<Gesture>`, `open_count()`

- [ ] **Step 1: Write the failing tests** (replace the existing capture tests)

```rust
#[test]
fn a_note_press_emits_a_one_second_press_gesture_immediately() {
    let mut r = MidiRecorder::new();
    r.set_default_frames(30);
    let out = r.feed(&note("K", 60, true, 100, 0.0), 30);
    assert_eq!(out.gestures.len(), 1);
    let g = &out.gestures[0];
    assert_eq!(g.phase, GesturePhase::Press);
    assert_eq!((g.start_frame, g.duration_frames), (30, 30));
}

#[test]
fn a_trigger_release_reports_the_real_hold_and_keeps_the_default() {
    let mut r = MidiRecorder::new();
    r.set_default_frames(30);
    r.feed(&note("K", 60, true, 100, 0.0), 30);
    let out = r.feed(&note("K", 60, false, 0, 0.0), 75);
    assert_eq!(out.gestures.len(), 1);
    assert_eq!(out.gestures[0].phase, GesturePhase::Release);
    assert_eq!(out.gestures[0].duration_frames, 45, "real hold, applied only in Piano");
}

#[test]
fn a_second_press_inside_the_window_emits_press_before_release() {
    let mut r = MidiRecorder::new();
    r.set_default_frames(30);
    r.feed(&note("K", 60, true, 100, 0.0), 10);
    let out = r.feed(&note("K", 60, true, 100, 0.0), 20);
    assert_eq!(out.gestures[0].phase, GesturePhase::Press);
    assert_eq!(out.gestures[0].start_frame, 20);
}

#[test]
fn a_cc_move_is_press_then_samples_then_release_after_idle() {
    let mut r = MidiRecorder::new();
    r.set_default_frames(30);
    let first = r.feed(&cc("K", 7, 10, 0.0), 0);
    assert_eq!(first.gestures[0].phase, GesturePhase::Press);
    let mid = r.feed(&cc("K", 7, 90, 0.0), 12);
    assert!(mid.gestures.iter().all(|g| g.phase == GesturePhase::Sample));
    assert_eq!(mid.gestures[0].value_end, 90);
    let idle = r.tick(50);
    assert_eq!(idle.gestures[0].phase, GesturePhase::Release);
}

#[test]
fn a_flush_closes_open_notes_as_press_and_hold() {
    let mut r = MidiRecorder::new();
    r.set_default_frames(30);
    r.feed(&note("K", 60, true, 100, 0.0), 10);
    let flushed = r.flush(80);
    assert_eq!(flushed[0].phase, GesturePhase::Release);
    assert_eq!(flushed[0].duration_frames, 70);
    assert_eq!(r.open_count(), 0);
}

#[test]
fn program_change_is_a_single_point() {
    let mut r = MidiRecorder::new();
    let ev = MidiInEvent {
        port: "K".into(), channel: 1, kind: MidiControlKind::ProgramChange,
        number: 5, value: 5, on: true, at_secs: 0.0,
    };
    let out = r.feed(&ev, 42);
    assert_eq!(out.gestures[0].phase, GesturePhase::Point);
    assert_eq!(out.gestures[0].start_frame, 42);
}
```

- [ ] **Step 2: Run the tests, expect failure**

Run: `cargo test --release --manifest-path crates/showcore/Cargo.toml record::`
Expected: compile error on `Gesture`/`tick`.

- [ ] **Step 3: Rewrite the recorder**

Keep the existing `open` / `window` maps and `CC_WINDOW_FRAMES = 6`, `MIN_CAPTURE_FRAMES = 1`. Note-on emits `Press` with `duration_frames = default_frames` (clamped to `>= 1`) at the press frame; repeated note-on while open emits a fresh `Press` (retrigger). Note-off emits `Release` with `duration_frames = max(1, frame - start)`. CC emits `Press` on the first value, `Sample` on each coalesced window (`>= CC_WINDOW_FRAMES` since the last), and `tick` emits `Release` for any open CC whose last sample is `>= default_frames` old. Program change emits `Point` with `duration_frames = 1`. `flush` emits `Release` for everything open and clears state. No ids, no lane resolution — the recorder no longer knows about the document.

- [ ] **Step 4: Run the tests, expect pass**

Run: `cargo test --release --manifest-path crates/showcore/Cargo.toml record::`
Expected: all recorder tests pass.

- [ ] **Step 5: Commit**

```bash
git add crates/showcore/src/record.rs
git commit -m "feat(core): recorder emits press/release gestures"
```

---

### Task 4: Apply gestures to cues and instances

**Files:**
- Create: `crates/showcore/src/midi_record.rs`
- Modify: `crates/showcore/src/lib.rs` (`pub mod midi_record;`)
- Modify: `crates/showcore/src/model/project.rs` (`midi_row_for`, `midi_cue_in`, `cue_for_inbound_connect`)
- Test: inline tests in `midi_record.rs` and `project.rs`

**Interfaces:**
- Consumes: `Gesture`, `GesturePhase` from Task 3; `Cue`/`CueInstance` fields from Task 2.
- Produces:
  - `pub fn apply(project: &mut Project, song: &str, g: &Gesture) -> Result<Option<String>, ProjectError>` returning the instance id touched
  - `pub fn cue_name(key: &MidiControlKey) -> String` → `"MIDI C4 (60) · ch1"`
  - `Project::midi_cue_in(&self, song: &str, key: &MidiControlKey) -> Option<&Cue>`
  - `Project::midi_row_for(&mut self, song: &str, key: &MidiControlKey) -> Result<String, ProjectError>` → the `r{N}` track
  - `Project::cue_for_inbound_connect(&mut self, song: &str, address: &str, name: Option<&str>) -> Option<String>`

- [ ] **Step 1: Write the failing tests**

```rust
use crate::midi_record;
use crate::model::cue::CueMode;
use crate::model::midi_capture::{MidiControlKind, MidiControlKey};
use crate::record::{Gesture, GesturePhase};

fn gesture(k: &MidiControlKey, phase: GesturePhase, start: u64, dur: u64, v0: u8, v1: u8) -> Gesture {
    Gesture { key: k.clone(), channel: 1, kind: k.kind, phase, start_frame: start,
              duration_frames: dur, value_start: v0, value_end: v1 }
}

#[test]
fn a_press_creates_the_cue_and_places_a_one_second_block() {
    let mut p = Project::new("t");
    let song = p.active_folder_id.clone();
    let key = MidiControlKey::new("K", 1, MidiControlKind::Note, 60);
    let g = gesture(&key, GesturePhase::Press, 30, 30, 100, 100);
    let id = midi_record::apply(&mut p, &song, &g).unwrap().unwrap();
    let inst = p.instances.get(&id).unwrap();
    assert_eq!((inst.start_frame, inst.duration_frames, inst.track.as_str()), (30, 30, "r1"));
    assert!(inst.recorded);
    let cue = p.midi_cue_in(&song, &key).unwrap();
    assert_eq!(cue.name, "MIDI C4 (60) · ch1");
    assert_eq!(cue.midi_track.as_deref(), Some("r1"));
    assert!(cue.osc_address.is_empty(), "unmapped until learned");
}

#[test]
fn a_retrigger_inside_the_window_trims_the_previous_block() {
    let mut p = Project::new("t");
    let song = p.active_folder_id.clone();
    let key = MidiControlKey::new("K", 1, MidiControlKind::Note, 60);
    midi_record::apply(&mut p, &song, &gesture(&key, GesturePhase::Press, 10, 30, 100, 100)).unwrap();
    midi_record::apply(&mut p, &song, &gesture(&key, GesturePhase::Press, 20, 30, 100, 100)).unwrap();
    let blocks: Vec<_> = p.instances.values().filter(|i| i.recorded).collect();
    assert_eq!(blocks.len(), 2);
    let first = blocks.iter().find(|i| i.start_frame == 10).unwrap();
    assert_eq!(first.duration_frames, 10, "trimmed at the second press");
}

#[test]
fn a_piano_release_sets_the_block_to_the_real_hold() {
    let mut p = Project::new("t");
    let song = p.active_folder_id.clone();
    let key = MidiControlKey::new("K", 1, MidiControlKind::Note, 60);
    let id = midi_record::apply(&mut p, &song, &gesture(&key, GesturePhase::Press, 10, 30, 100, 100)).unwrap().unwrap();
    p.cues.values_mut().find(|c| c.midi_key.as_ref() == Some(&key)).unwrap().default_mode = CueMode::Hold;
    midi_record::apply(&mut p, &song, &gesture(&key, GesturePhase::Release, 10, 70, 100, 0)).unwrap();
    assert_eq!(p.instances.get(&id).unwrap().duration_frames, 70);
}

#[test]
fn a_trigger_release_never_changes_the_one_second_block() {
    let mut p = Project::new("t");
    let song = p.active_folder_id.clone();
    let key = MidiControlKey::new("K", 1, MidiControlKind::Note, 60);
    let id = midi_record::apply(&mut p, &song, &gesture(&key, GesturePhase::Press, 10, 30, 100, 100)).unwrap().unwrap();
    midi_record::apply(&mut p, &song, &gesture(&key, GesturePhase::Release, 10, 70, 100, 0)).unwrap();
    assert_eq!(p.instances.get(&id).unwrap().duration_frames, 30);
}

#[test]
fn cc_samples_build_one_envelope_and_extend_the_block() {
    let mut p = Project::new("t");
    let song = p.active_folder_id.clone();
    let key = MidiControlKey::new("K", 1, MidiControlKind::ControlChange, 1);
    let id = midi_record::apply(&mut p, &song, &gesture(&key, GesturePhase::Press, 0, 30, 10, 10)).unwrap().unwrap();
    midi_record::apply(&mut p, &song, &gesture(&key, GesturePhase::Sample, 0, 1, 10, 90)).unwrap();
    midi_record::apply(&mut p, &song, &gesture(&key, GesturePhase::Release, 0, 1, 10, 90)).unwrap();
    let inst = p.instances.get(&id).unwrap();
    assert_eq!(inst.mode, CueMode::Float);
    assert!(inst.envelope.len() >= 2);
    assert!(inst.duration_frames >= 30);
    assert!(inst.envelope.iter().all(|e| e.value_milli <= 1000));
}

#[test]
fn two_keys_may_share_one_address_and_each_keeps_its_row() {
    let mut p = Project::new("t");
    let song = p.active_folder_id.clone();
    let a = MidiControlKey::new("K", 1, MidiControlKind::Note, 60);
    let b = MidiControlKey::new("K", 1, MidiControlKind::Note, 62);
    midi_record::apply(&mut p, &song, &gesture(&a, GesturePhase::Press, 0, 30, 100, 100)).unwrap();
    midi_record::apply(&mut p, &song, &gesture(&b, GesturePhase::Press, 0, 30, 100, 100)).unwrap();
    for c in p.cues.values_mut() {
        c.osc_address = "/composition/layers/1/clips/2/connect".into();
    }
    let ca = p.midi_cue_in(&song, &a).unwrap();
    let cb = p.midi_cue_in(&song, &b).unwrap();
    assert_eq!(ca.osc_address, cb.osc_address, "one address, two keys");
    assert_ne!(ca.midi_track, cb.midi_track, "each key keeps its own row");
    assert_eq!(p.cues.len(), 2, "sharing an address never merges two keys");
}

#[test]
fn an_inbound_connect_creates_one_cue_per_address() {
    let mut p = Project::new("t");
    let song = p.active_folder_id.clone();
    let a = p.cue_for_inbound_connect(&song, "/composition/layers/1/clips/2/connect", Some("Clip 2")).unwrap();
    let b = p.cue_for_inbound_connect(&song, "/composition/layers/1/clips/2/connect", Some("Clip 2")).unwrap();
    assert_eq!(a, b, "deduped by address");
    let c = p.cue_for_inbound_connect(&song, "/composition/layers/1/clips/3/connect", None).unwrap();
    assert_ne!(a, c);
    assert_eq!(p.cues.len(), 2);
}
```

- [ ] **Step 2: Run the tests, expect failure**

Run: `cargo test --release --manifest-path crates/showcore/Cargo.toml midi_record::`
Expected: `midi_record` module does not exist.

- [ ] **Step 3: Implement**

`apply` rules:
- Resolve or create the cue via `ensure_midi_cue` (private): find by `(folder_id, midi_key)`; else create a record lane with `Folder::add_lane(TrackKind::Record)`, a cue named `cue_name(key)`, colour from a fixed palette cycled by cue count, `default_duration_frames = rate.nominal()`, `osc_out_ids = None`, `midi_track = Some(track)`.
- `Press` (note): if the cue's `default_mode == Trigger`, trim any block of this cue whose `start_frame + duration_frames >= g.start_frame` to `g.start_frame - start` (min 1); if `Hold`, do not trim. Append `CueInstance::from_cue` with `recorded = true`, `duration_frames = g.duration_frames`, `start_frame = g.start_frame`.
- `Press` (CC): same creation, mode `Float`, `duration_frames = max(g.duration_frames, 1)`, `envelope = vec![EnvPoint::clamped(0, milli(g.value_start))]`.
- `Sample`: find the newest recorded instance of the cue; append `EnvPoint::clamped(at, milli(g.value_end))` when it is at least `CC_WINDOW_FRAMES` past the last point; set `duration_frames = max(default_frames, at + default_frames)`.
- `Release` (note): when the cue is `Hold`, set the newest instance's duration to `max(1, g.duration_frames)`; when `Trigger`, nothing.
- `Release` (CC): append the final point if it differs, then stop.
- `Point`: one instance with `duration_frames = default_frames`, mode `Trigger`.
- Any mutation bumps `project.revision`.

`cue_for_inbound_connect` returns `Some(existing_id)` when any cue in the song already has that address; else creates a cue named `name` (or from the address tail: `Layer 1 · Clip 2`), with `osc_address`, `default_args = [Int(1)]`, colour palette, and `osc_out_ids = None`. Addresses without `/connect` are refused (`None`).

- [ ] **Step 4: Run the tests, expect pass**

Run: `cargo test --release --manifest-path crates/showcore/Cargo.toml`
Expected: full suite green.

- [ ] **Step 5: Commit**

```bash
git add crates/showcore/src/midi_record.rs crates/showcore/src/model/project.rs crates/showcore/src/lib.rs
git commit -m "feat(core): apply MIDI gestures as real cues and blocks"
```

---

### Task 5: Undo excludes the performance layer

**Files:**
- Modify: `crates/showcore/src/model/project.rs` (`performance_view`, `absorb_performance`)
- Modify: `crates/showcore/src/history.rs`
- Test: inline tests in `history.rs`

**Interfaces:**
- Produces:
  - `Project::performance_view(&self) -> Project` — a clone with MIDI cues removed from `cues` and their ids removed from folder `children`, `recorded` instances removed, and `midi_track` lanes removed from their folder's `tracks`
  - `Project::absorb_performance(&mut self, live: &Project)` — re-adds every MIDI cue, its `midi_track` lane, and its `recorded` instances from `live`, inserting keys that are missing and replacing existing ones by id
  - `History::begin_edit/begin_new_edit/commit/undo/redo` unchanged in signature, but snapshots store `performance_view()`

- [ ] **Step 1: Write the failing tests**

```rust
use crate::midi_record;
use crate::model::midi_capture::{MidiControlKind, MidiControlKey};
use crate::record::{Gesture, GesturePhase};

fn gesture(k: &MidiControlKey, phase: GesturePhase, start: u64, dur: u64, v0: u8, v1: u8) -> Gesture {
    Gesture { key: k.clone(), channel: 1, kind: k.kind, phase, start_frame: start,
              duration_frames: dur, value_start: v0, value_end: v1 }
}

#[test]
fn undo_after_recording_keeps_every_recorded_block() {
    let mut h = History::new();
    let mut p = Project::new("t");
    let song = p.active_folder_id.clone();
    let key = MidiControlKey::new("K", 1, MidiControlKind::Note, 60);
    // an ordinary edit first, so U1 exists before anything is recorded
    h.begin_new_edit(&p);
    p.add_cue(Cue::new("plain", "PLAIN")).unwrap();
    h.commit(&p);
    // five recorded blocks, no history
    for i in 0..5u64 {
        midi_record::apply(&mut p, &song,
            &gesture(&key, GesturePhase::Press, i * 10, 30, 100, 100)).unwrap();
    }
    // an unrelated edit afterwards
    h.begin_new_edit(&p);
    p.cues.get_mut("plain").unwrap().name = "RENAMED".into();
    h.commit(&p);

    let back1 = h.undo(&p).unwrap();
    let back2 = h.undo(&back1).unwrap();
    assert_eq!(back2.instances.values().filter(|i| i.recorded).count(), 5,
        "undo must never delete recorded blocks");
    assert!(back2.cues.values().any(|c| c.midi_key.as_ref() == Some(&key)),
        "the recorded cue survives too");
    let lane = back2.cues.values().find(|c| c.midi_key.as_ref() == Some(&key))
        .unwrap().midi_track.clone().unwrap();
    assert!(back2.folders.iter().any(|f| f.tracks.iter().any(|t| t.id == lane)),
        "the recorded lane survives with its blocks");
}

#[test]
fn redo_does_not_duplicate_recorded_blocks() {
    let mut h = History::new();
    let mut p = Project::new("t");
    let song = p.active_folder_id.clone();
    let key = MidiControlKey::new("K", 1, MidiControlKind::Note, 60);
    h.begin_new_edit(&p);
    p.add_cue(Cue::new("plain", "PLAIN")).unwrap();
    h.commit(&p);
    midi_record::apply(&mut p, &song, &gesture(&key, GesturePhase::Press, 0, 30, 100, 100)).unwrap();
    let back = h.undo(&p).unwrap();
    let again = h.redo(&back).unwrap();
    assert_eq!(again.instances.values().filter(|i| i.recorded).count(), 1);
}

#[test]
fn a_plain_document_round_trips_through_history_unchanged() {
    let mut h = History::new();
    let mut p = Project::new("t");
    p.add_cue(Cue::new("a", "A")).unwrap();
    let before = p.clone();
    h.begin_new_edit(&p);
    p.cues.get_mut("a").unwrap().name = "B".into();
    h.commit(&p);
    let back = h.undo(&p).unwrap();
    assert_eq!(
        serde_json::to_string(&back).unwrap(),
        serde_json::to_string(&before).unwrap(),
        "with no performance layer, undo must restore the document exactly"
    );
}
```

- [ ] **Step 2: Run the tests, expect failure**

Run: `cargo test --release --manifest-path crates/showcore/Cargo.toml history::`
Expected: `undo must never delete recorded blocks` fails.

- [ ] **Step 3: Implement**

`performance_view` clones the project, then removes: cue ids where `midi_key.is_some()` (drop from `cues`, drop from every folder's `children`), instance ids where `recorded` (drop from `instances`), and every `midi_track` lane owned by a surviving MIDI cue from its folder's `tracks`. `absorb_performance(&mut self, live)`: for each live cue with `midi_key`, insert into `self.cues`, ensure the id is in its owner folder's `children` when that folder exists, clone the lane from `live` when missing, then insert every live instance with `recorded` whose `cue_id` is one of those cues; bump `revision` only when something was added.

In `History`, wrap every capture and restore: `begin_edit`/`begin_new_edit` store `before.performance_view()`, `commit` compares `before.project == after.performance_view()`, `undo`/`redo` return `prev.project` after `absorb_performance(current)`. Keep the public signatures identical.

- [ ] **Step 4: Run the tests, expect pass**

Run: `cargo test --release --manifest-path crates/showcore/Cargo.toml`
Expected: full suite green, including the pre-existing history tests.

- [ ] **Step 5: Commit**

```bash
git add crates/showcore/src/history.rs crates/showcore/src/model/project.rs
git commit -m "fix(core): keep the MIDI performance layer out of undo snapshots"
```

---

### Task 6: Envelope playback in the scheduler and engine

**Files:**
- Modify: `crates/showcore/src/scheduler.rs`
- Modify: `crates/showcore/src/engine.rs`
- Test: inline tests in `scheduler.rs`

**Interfaces:**
- Consumes: `EnvPoint` from Task 2.
- Produces:
  - `SchedAction::EnvelopeTick { instance_id: String, cue_id: String, epoch: u64, value_milli: u16 }`
  - `SchedAction::instance_id()` / `cue_id()` cover the new variant
  - `fn envelope_value(points: &[EnvPoint], at: u64) -> u16` (public, clamps and interpolates)

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn an_envelope_block_emits_one_value_per_frame_between_its_points() {
    let mut p = Project::new("t");
    let song = p.active_folder_id.clone();
    let mut cue = Cue::new("e", "ENV");
    cue.folder_id = Some(song.clone());
    cue.osc_address = "/composition/layers/1/video/opacity".into();
    cue.default_mode = CueMode::Float;
    p.add_cue(cue.clone()).unwrap();
    let mut inst = CueInstance::from_cue("i1", &cue, 0, "r1");
    inst.envelope = vec![
        EnvPoint { at: 0, value_milli: 0 },
        EnvPoint { at: 10, value_milli: 1000 },
    ];
    inst.duration_frames = 20;
    p.add_instance(inst).unwrap();
    let mut s = CueScheduler::new(0);
    s.set_song(Some(song));
    let mut values = Vec::new();
    for f in 0..=11u64 {
        for a in s.advance(&p, f) {
            if let SchedAction::EnvelopeTick { value_milli, .. } = a { values.push(value_milli); }
        }
    }
    assert!(values.len() >= 10, "one value per frame, got {values:?}");
    assert_eq!(values[0], 0);
    assert!(values.contains(&500));
    assert!(values.iter().all(|v| *v <= 1000));
}

#[test]
fn envelope_values_clamp_outside_the_point_range() {
    let pts = [EnvPoint { at: 5, value_milli: 200 }, EnvPoint { at: 6, value_milli: 800 }];
    assert_eq!(envelope_value(&pts, 0), 200);
    assert_eq!(envelope_value(&pts, 99), 800);
    assert_eq!(envelope_value(&[], 3), 0);
    assert_eq!(envelope_value(&[EnvPoint { at: 9, value_milli: 999 }], 0), 999);
}
```

- [ ] **Step 2: Run the tests, expect failure**

Run: `cargo test --release --manifest-path crates/showcore/Cargo.toml scheduler::`
Expected: unknown variant `EnvelopeTick`.

- [ ] **Step 3: Implement**

`envelope_value` binary-searches by `at`, interpolates linearly in `u32`, clamps to `0..=1000`, and returns the single point's value when there is one. In `advance`, alongside the existing float pass, keep `envelopes: Vec<(String /*instance*/, u64 /*last frame*/, u16 /*last value*/)>` cleared by `release_all_holds`/`reset`; for a Float/Hold instance with a non-empty `envelope` whose window contains the frame, compute `value_milli` at `frame - start` and push `EnvelopeTick` only when it differs from the last value for that instance. Do not also push `FloatTick` for that instance. In `engine.rs`, handle `EnvelopeTick` in `emit_actions` before `cue_payload`: resolve the cue's address and route with `vec![OscArg::Float(value_milli as f32 / 1000.0)]`, mapping the action to `EmissionKind::Trigger`.

- [ ] **Step 4: Run the tests, expect pass**

Run: `cargo test --release --manifest-path crates/showcore/Cargo.toml`
Expected: full suite green.

- [ ] **Step 5: Commit**

```bash
git add crates/showcore/src/scheduler.rs crates/showcore/src/engine.rs
git commit -m "feat(core): play float envelopes one value per frame"
```

---

### Task 7: OSC learn state machine and Piano detection

**Files:**
- Create: `crates/showcore/src/learn.rs`
- Modify: `crates/showcore/src/lib.rs` (`pub mod learn;`)
- Test: inline tests in `learn.rs`

**Interfaces:**
- Produces:
  - `pub enum LearnKind { Note, Cc, OscOnly }`
  - `pub enum LearnInput<'a> { Midi { note_on: bool, kind: MidiControlKind, key: &'a MidiControlKey, value: u8, frame: u64 }, Osc { event: &'a OscEvent, frame: u64 } }`
  - `pub enum LearnResult { Idle, Bound { cue_id: String, address: String, args: Vec<OscArg> }, PianoHint { cue_id: String } }`
  - `pub struct OscLearn` with `new(rate: u32)`, `set_window_ms(u64)`, `arm(cue_id: &str, key: Option<MidiControlKey>, kind: LearnKind)`, `disarm()`, `armed_cue() -> Option<&str>`, `feed(input: LearnInput) -> LearnResult`, `tick(frame: u64) -> LearnResult`

- [ ] **Step 1: Write the failing tests**

```rust
fn key(n: u8) -> MidiControlKey { MidiControlKey::new("K", 1, MidiControlKind::Note, n) }
fn osc(address: &str, arg: OscArgValue, at: f64) -> OscEvent {
    OscEvent { address: address.into(), args: vec![arg], at_secs: at, from: None }
}

#[test]
fn a_bound_key_takes_the_connect_address_inside_the_window() {
    let mut l = OscLearn::new(30);
    l.arm("c1", Some(key(60)), LearnKind::Note);
    l.feed(LearnInput::Midi { note_on: true, kind: MidiControlKind::Note, key: &key(60), value: 100, frame: 0 });
    let r = l.feed(LearnInput::Osc {
        event: &osc("/composition/layers/1/clips/2/connect", OscArgValue::Int(1), 0.0), frame: 1,
    });
    match r {
        LearnResult::Bound { cue_id, address, .. } => {
            assert_eq!(cue_id, "c1");
            assert_eq!(address, "/composition/layers/1/clips/2/connect");
        }
        other => panic!("expected Bound, got {other:?}"),
    }
}

#[test]
fn float_one_counts_as_a_connect() {
    let mut l = OscLearn::new(30);
    l.arm("c1", Some(key(60)), LearnKind::Note);
    l.feed(LearnInput::Midi { note_on: true, kind: MidiControlKind::Note, key: &key(60), value: 100, frame: 0 });
    let r = l.feed(LearnInput::Osc {
        event: &osc("/composition/layers/1/clips/2/connect", OscArgValue::Float(1.0), 0.0), frame: 1,
    });
    assert!(matches!(r, LearnResult::Bound { .. }));
}

#[test]
fn an_address_outside_the_window_is_ignored() {
    let mut l = OscLearn::new(30);
    l.arm("c1", Some(key(60)), LearnKind::Note);
    l.feed(LearnInput::Midi { note_on: true, kind: MidiControlKind::Note, key: &key(60), value: 100, frame: 0 });
    // 200 ms at 30 fps = 6 frames
    let r = l.feed(LearnInput::Osc {
        event: &osc("/composition/layers/1/clips/2/connect", OscArgValue::Int(1), 0.0), frame: 7,
    });
    assert!(matches!(r, LearnResult::Idle), "window closed at 6 frames, got {r:?}");
}

#[test]
fn a_foreign_control_closes_the_window_and_never_binds() {
    let mut l = OscLearn::new(30);
    l.arm("c1", Some(key(60)), LearnKind::Note);
    l.feed(LearnInput::Midi { note_on: true, kind: MidiControlKind::Note, key: &key(60), value: 100, frame: 0 });
    l.feed(LearnInput::Midi { note_on: true, kind: MidiControlKind::Note, key: &key(62), value: 100, frame: 1 });
    let r = l.feed(LearnInput::Osc {
        event: &osc("/composition/layers/1/clips/3/connect", OscArgValue::Int(1), 0.0), frame: 2,
    });
    assert!(matches!(r, LearnResult::Idle), "the other key must not inherit this address");
    assert!(l.armed_cue().is_none());
}

#[test]
fn a_cc_binds_only_a_float_close_to_the_captured_value() {
    let mut l = OscLearn::new(30);
    let cc = MidiControlKey::new("K", 1, MidiControlKind::ControlChange, 1);
    l.arm("c1", Some(cc.clone()), LearnKind::Cc);
    l.feed(LearnInput::Midi { note_on: true, kind: MidiControlKind::ControlChange, key: &cc, value: 64, frame: 0 });
    let far = l.feed(LearnInput::Osc {
        event: &osc("/composition/layers/1/video/opacity", OscArgValue::Float(0.9), 0.0), frame: 1,
    });
    assert!(matches!(far, LearnResult::Idle));
    let near = l.feed(LearnInput::Osc {
        event: &osc("/composition/layers/1/video/opacity", OscArgValue::Float(64.0 / 127.0), 0.0), frame: 2,
    });
    assert!(matches!(near, LearnResult::Bound { .. }));
}

#[test]
fn a_connect_zero_after_the_bind_is_a_piano_hint() {
    let mut l = OscLearn::new(30);
    l.arm("c1", Some(key(60)), LearnKind::Note);
    l.feed(LearnInput::Midi { note_on: true, kind: MidiControlKind::Note, key: &key(60), value: 100, frame: 0 });
    l.feed(LearnInput::Osc { event: &osc("/composition/layers/1/clips/2/connect", OscArgValue::Int(1), 0.0), frame: 1 });
    let r = l.feed(LearnInput::Osc {
        event: &osc("/composition/layers/1/clips/2/connect", OscArgValue::Int(0), 0.0), frame: 40,
    });
    assert!(matches!(r, LearnResult::PianoHint { .. }));
}
```

- [ ] **Step 2: Run the tests, expect failure**

Run: `cargo test --release --manifest-path crates/showcore/Cargo.toml learn::`
Expected: module missing.

- [ ] **Step 3: Implement**

`OscLearn` holds the armed cue, its kind, the optional key, the frame the window opened, and a `piano_watch` (`cue_id`, address, frame_limit = opened + 5 s in frames). `set_window_ms` converts to frames as `ms * rate / 1000` (minimum 1). A MIDI event from another key (or a second event from the same key) closes the window. An OSC event is accepted only when the window is open, the address contains `/composition/`, and — for `LearnKind::Note` — the address ends in `/connect` with first arg `Int(1)` or `Float(v)` where `v > 0.5`; for `LearnKind::Cc`, the first float must be within `3.0/127.0` of the captured value. `LearnKind::OscOnly` accepts any `/composition/` message with the note rules relaxed to "connect with arg 1". After a bind, keep the piano watch and return `PianoHint` when a `/connect` with `Int(0)`/`Float(0.0)` arrives on the same address before the 5 s limit; then clear. `tick` closes an expired window and returns `Idle`.

- [ ] **Step 4: Run the tests, expect pass**

Run: `cargo test --release --manifest-path crates/showcore/Cargo.toml learn::`
Expected: 6 tests pass.

- [ ] **Step 5: Commit**

```bash
git add crates/showcore/src/learn.rs crates/showcore/src/lib.rs
git commit -m "feat(core): OSC learn windows with piano detection"
```

---

### Task 8: Tauri wiring, DTOs, and commands

**Files:**
- Modify: `app/src-tauri/src/lib.rs`
- Modify: `crates/showcore/src/engine.rs` (expose `recorder_mut`, drop the old capture path)
- Test: `cargo test --release --manifest-path crates/showcore/Cargo.toml` plus `cargo check --manifest-path app/src-tauri/Cargo.toml`

**Interfaces:**
- Consumes: Tasks 1, 3, 4, 5, 7.
- Produces (Tauri commands): `resolume_map() -> ResolumeMapDto`, `resolume_apply_clip(cue_id) -> Result<(), String>`, `midi_learn_arm(cue_id, on)`, `midi_learn_status() -> Option<String>`, `set_learn_window_ms(ms)`
- Produces (DTO additions): `CueDto { midi_key: Option<String>, midi_track: Option<String>, video_length_frames: Option<u64>, clip_name: Option<String>, piano: bool, recorded_cue: bool }`, `InstanceDto { envelope: Vec<EnvPointDto>, recorded: bool }`, `ResolumeMapDto { file: Option<String>, clips: Vec<ResolumeClipDto>, error: Option<String> }`

- [ ] **Step 1: Replace the tick-thread capture branch**

Replace the `record_midi_event` block with: drain events, for each build a `MidiInEvent`-derived `Gesture` via `g.engine.record_midi_event(ev, frame)`, then `showcore::midi_record::apply(&mut g.project, &song, &g)` — outside `edit()`, followed by `touch`-style revision/dirty/`replace_project` work already used there. After the loop, call `g.engine.tick_midi_recorder(frame)` and apply its gestures the same way (CC idle closes).

- [ ] **Step 2: Add the OSC pass**

In the same tick block, for each event from `g.engine.osc_events_since(last)`, feed `learn.feed(LearnInput::Osc { event, frame })`; on `Bound` write `osc_address` + `default_args` + `piano` to the cue (no history) and, when the clip is in the map, `video_length_frames`/`clip_name`; on `PianoHint` set the cue's mode to `Hold` unless `piano_choice_made`. Separately, for `/composition/…/connect` events with arg 1, call `project.cue_for_inbound_connect(...)` (no history) so the cue list grows on first sight.

- [ ] **Step 3: Wire `midi_record(on=false)` and add the new commands**

Keep the flush on stop, but route its gestures through `midi_record::apply`. Delete `flush_midi_recording`'s capture plumbing. Add the five commands above and register them in `invoke_handler`. `set_learn_window_ms` writes `project.midi.learn_window_ms` and calls `learn.set_window_ms`.

- [ ] **Step 4: Extend the DTOs**

Add the fields from **Interfaces** to `CueDto`, `InstanceDto`, and a new `ResolumeMapDto`; extend `midi_capture_dtos` likewise only if it is still sent (it stays for one release).

- [ ] **Step 5: Verify**

Run: `cargo check --manifest-path app/src-tauri/Cargo.toml`
Expected: compiles with no errors (warnings allowed).

Run: `cargo test --release --manifest-path crates/showcore/Cargo.toml`
Expected: full suite green.

- [ ] **Step 6: Commit**

```bash
git add app/src-tauri/src/lib.rs crates/showcore/src/engine.rs
git commit -m "feat(app): wire MIDI cue recording, learn, and resolume map"
```

---

### Task 9: Operator UI

**Files:**
- Modify: `app/src/api.ts` (DTO fields + new command wrappers)
- Create: `app/src/MidiRecBar.tsx`
- Create: `app/src/EnvelopeEditor.tsx`
- Modify: `app/src/App.tsx` (render the bar above the timeline; drop the `midi` prop wiring)
- Modify: `app/src/Timeline.tsx` (stop drawing `midi_captures`; draw the `P` badge and the "chưa gán" hatch for recorded instances)
- Modify: `app/src/Inspector.tsx` (MIDI fields, envelope editor, "Lấy từ Resolume")
- Modify: `app/src/LeftColumn.tsx` (OSC/MIDI badge, `Dọn trùng`)
- Modify: `app/src/styles.css`

**Interfaces:**
- Consumes: Task 8 DTOs and commands.
- Produces: `MidiRecBar` props `{ snap, status, onRecord, onArmLearn, onOscOnly, onScan, onDedupe, onAddRow }`; `EnvelopeEditor` props `{ points, onChange, fps }`

- [ ] **Step 1: Add API types and wrappers**

Add to `api.ts`: `Cue` gains `midi_key?: string | null`, `midi_track?: string | null`, `video_length_frames?: number | null`, `clip_name?: string | null`, `piano?: boolean`, `recorded_cue?: boolean`; `CueInstance` gains `envelope?: { at: number; value_milli: number }[]`, `recorded?: boolean`. Wrappers: `resolumeMap()`, `resolumeApplyClip(cueId)`, `midiLearnArm(cueId, on)`, `midiLearnStatus()`, `setLearnWindowMs(ms)`.

- [ ] **Step 2: Build `MidiRecBar`**

One row above the timeline: `● REC BẬT` / `■ DỪNG`, `PAD: Tự động` (static chip with title), `MIDI (n)` (armed port count), `Resolume` (scan; shows `N clip · file` or the error), `MAP` (arm learn for the selected cue), `Bấm = bản OSC` (arm `OscOnly`), `Dọn trùng`, `+R`, and the last-mapping readout. Every button is derived from `snap` + `status`; no local truth except a transient "armed" highlight.

- [ ] **Step 3: Build `EnvelopeEditor`**

An SVG in the inspector, `0..1` vertical, frames horizontal across the block; click adds a point (`EnvPoint::clamped`), vertical drag edits, double-click removes; commits via `api.setInstanceField(id, 'envelope', points)` on pointer-up. Zero points renders an empty grid; one point renders a flat line. Points past the block end are drawn clamped to the right edge.

- [ ] **Step 4: Inspector fields**

For a cue with `midi_key`: show the key pill, `Bỏ gán`, `Học`; address row with a green provenance line when non-empty; `Độ dài video` with `Lấy từ Resolume` (calls `resolumeApplyClip`) and manual entry; mode segmented control whose Piano choice sets `piano_choice_made`; the one-line "bản ghi không nằm trong undo" note. For an instance with `recorded`: the envelope editor instead of the args editor when `mode === 'float'`.

- [ ] **Step 5: Timeline and cue list**

Delete the `for (const m of midi)` drawing block and the `midi`/`midiLaneTracks` props (instances already draw on R lanes). Recorded blocks get a small `P` when `mode === 'hold'`, and hatch + "chưa gán" when the cue address is empty. `LeftColumn` rows gain an `OSC`/`MIDI` tag and a context action `Dọn trùng` that calls a new backend dedupe (merge same-address + same-start non-MIDI cues only).

- [ ] **Step 6: Verify**

Run: `npm run build` in `app/`
Expected: build succeeds.

Run: `./tools/check.sh`
Expected: core tests, revision audit, and the wired-command audit all pass.

- [ ] **Step 7: Commit**

```bash
git add app/src
git commit -m "feat(app): MIDI REC bar, envelope editor, cue list badges"
```

---

## Self-review notes

- **Spec coverage:** learn window/closure rules → Task 7; retrigger + fixed 1 s + Piano → Tasks 3–4; `.avc` duration and clip name → Task 1 + Task 8 step 2; envelope editing/emission → Tasks 2, 6, 9; inbound `connect` auto-cue + dedupe → Task 4 `cue_for_inbound_connect` + Task 9 step 5; undo exclusion → Task 5; row per control → Task 4 `midi_row_for`; settings field → Task 8 `set_learn_window_ms`; migration → Task 2.
- **Type consistency:** `EnvPoint.value_milli` (u16) is used identically in Tasks 2, 4, 6 and the DTO/UI; `SchedAction::EnvelopeTick.value_milli` matches; `midi_track` is a track id (`r{N}`) everywhere, never a `midi_lanes` id.
- **Review Focus tests:** (1) Task 1 `a_missing_directory_is_reported_as_a_value` + `malformed_xml_is_an_error_not_a_panic`; (2) Task 5 both undo tests; (3) Task 7 `a_foreign_control_closes_the_window_and_never_binds`; (4) Task 4 `two_keys_may_share_one_address_and_each_keeps_its_row` + `an_inbound_connect_creates_one_cue_per_address`; (5) Task 6 clamp tests + Task 9 step 3 edge cases. The 64 MB guard is asserted in Task 1's malformed-directory test path via `load`.
- **Out of scope, unchanged:** `SMPTE Input` cue semantics, MIDI-triggered live playback, REST API.
