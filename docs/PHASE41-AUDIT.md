# PHASE 41.1 — TIMELINE EDITING AUDIT

**Date:** 2026-11-11 · Baseline commit `8c7e807` · git clean

---

## 1. Baseline (before any change)

```
core test suite           216 passed
revision + engine audit   PASS
UI wiring audit           PASS
rust build (app)          PASS
frontend unit tests       11 passed
typescript (app/tests)    PASS
=> ALL CHECKS PASSED (227 tests)
```

## 2. Data model as it actually exists

### Clip (`crates/showcore/src/model/timeline.rs:76`)

```rust
pub struct Clip {
    pub id: ClipId,
    pub track: TrackId,
    pub start_frame: u64,
    pub duration_frames: u64,
    pub cue_id: Option<String>,      // exactly one of these is set
    pub media_id: Option<String>,
    pub audio_offset_secs: f64,      // <- source-in for audio
    pub note: String,
    pub hidden: bool,
}
```

A `Clip` is the timeline object. It is either a **cue reference** or an **audio
reference**, not both. `duration_frames` already exists, so trim has somewhere to
write. `audio_offset_secs` already exists as the source-in point.

### Cue (`crates/showcore/src/model/cue.rs`)

A cue is an **instant event**: `trigger_frame`, no duration semantics in the
scheduler. It must NOT be turned into a resizeable clip (explicit instruction).

### Track / lane

`Track { id, name, kind: video|audio, locked, muted, gain_db }`. There is no
separate "R" lane; the `kind` field carries V vs A. Rendering-wise the timeline
currently derives a visual lane from a hash of the cue id (`laneFor`), which is
**not** the model's track — a real defect for editing.

## 3. Feature-by-feature status (verified by reading code, not by name)

| Capability | Status | Evidence |
|---|---|---|
| Clip model with duration | **EXISTS** | `timeline.rs:81` |
| Audio source-in field | **EXISTS but UNUSED** | see §4 defect D1 |
| Cue move by drag | **WORKS (cues only)** | `Timeline.tsx:299` → `move_cue_to_frame` |
| Audio clip drag | **MISSING** | drag path only touches `trigger_frame` |
| Selection (single + multi via meta/shift) | **PARTIAL** | `App.tsx:16`, `Timeline.tsx:283` |
| Trim / resize | **MISSING** | no edge hit-testing anywhere |
| Copy / paste / cut / duplicate | **MISSING** | no clipboard state in model or UI |
| Context menu | **MISSING** | no `onContextMenu` in any component |
| Cmd+C/V/X/D | **MISSING** | only Cmd+Z / Cmd+Shift+Z / Delete exist |
| Delete selected | **WORKS but cues only** | `App.tsx:229` |
| Undo/redo | **WORKS** | 900 ms coalescing, 9 unit tests |
| Persistence | **WORKS** | byte-identical round trip, `PROJECT-FIDELITY.txt` |
| Coordinate conversion `xOf`/`fOf` | **WORKS** | verified 0 px error, `ITEMS-14-17.txt` |
| Zoom / scroll | **WORKS** | 1.04–59.03 px/frame |

## 4. Defects that block Phase 41

### D1 — `audio_offset_secs` is written but never read (blocking)

```
model/timeline.rs:89      pub audio_offset_secs: f64,
app/src-tauri/src/lib.rs:856   audio_offset_secs: 0.0,   <- always zero
```
No other code reads it. `AudioSink::add_source` takes only
`(id, source, start_frame, duration_frames)` — there is no way to express
"start this file 3.2 s in". **Left-edge trim cannot be correct until this is
fixed.** This is the single most important finding of the audit.

### D2 — Audio clips cannot be edited at all (blocking)

Dragging only mutates `trigger_frame` of a cue. There is no path to change an
audio clip's `start_frame`, `duration_frames` or `audio_offset_secs` from the UI
or from any Tauri command.

### D3 — Visual lane is derived from a hash, not from the model (blocking for trim)

`Timeline.tsx` `laneFor(cue)` hashes the cue id to pick a row. A clip's real
`track` field is ignored. Any trim/resize that respects "lane compatibility"
needs the drawing and hit-testing to agree with the model's track.

### D4 — No clipboard model exists

Copy/paste has no representation to copy. A design decision is required: does
paste duplicate the `Clip` (sharing `media_id`) or the media file? The instruction
is explicit: **never duplicate or corrupt the source file.**

### D5 — Multi-select exists but operations ignore it

`selected` is a `Set<string>`, but delete iterates it while every other action
uses `[...selected][0]`.

## 5. What must be added, in dependency order

1. **Model operations in `showcore`** (no UI): `trim_clip`, `duplicate_clip`,
   `paste_clips`, each returning a new document state and participating in
   `History` via the existing `edit()` path.
2. **Source offset plumbing**: `AudioSink::add_source` must accept
   `source_offset`, or voices must be built from the clip. Otherwise D1 stays.
3. **Lane truth**: draw and hit-test from `clip.track` / cue's lane, not a hash.
4. **Tauri commands** wrapping the model operations, plus a clipboard held in
   `AppState` (not in the UI) so Undo covers it.
5. **UI**: edge hit zones, drag-to-trim, context menu, shortcuts.
6. **Tests**: core unit tests per operation first; UI wiring audit already
   guards that every new command is callable.

## 6. Explicit non-goals for this phase

Loop, Marker, Snap, MIDI, changes to audio/LTC/OSC architecture, timeline
rendering rewrite. None will be added.

## 7. Proposed order of work

| Step | Deliverable | Gate |
|---|---|---|
| 41.2 | `trim_clip` in the model + D1 plumbing + tests | core tests |
| 41.3 | copy/paste/cut/duplicate in the model + tests | core tests |
| 41.4 | Tauri commands + clipboard in AppState | both audits |
| 41.5 | UI: trim handles, context menu, shortcuts | ui wiring audit |
| 41.6 | undo/redo + persistence verification | round-trip test |
| 41.7 | regression + combined scenario | `tools/check.sh` |

Model first, interface second — as instructed.
