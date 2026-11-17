# MIDI REC → OSC learn → cue per key: design

Date: 2026-11-17
Status: revised after review — awaiting approval

## Intent

The reference app (404 TimeCode, screenshots supplied 2026-11-17) lets an operator
press a key on a MIDI controller and end up with a *cue* on the timeline that,
during playback, sends the same OSC message to Resolume that the key originally
triggered — one row per control, with the clip name and clip length filled in from
Resolume. This document specifies the same workflow for HS Control V3.

Why: today HS Control can record MIDI gestures (`crates/showcore/src/record.rs`)
but those captures are inert. They are drawn on the timeline, never sent over OSC,
cannot be selected, edited or undone, and carry no link to Resolume. The operator
therefore still has to hand-build a cue per key.

## What exists today (verified)

| Area | Current behaviour | File |
|---|---|---|
| MIDI capture | note-on → note-off becomes one block; a fast tap is 1 frame (`MIN_CAPTURE_FRAMES`) | `crates/showcore/src/record.rs` |
| Lanes | one record lane per `MidiControlKey` (port, channel, kind, number), header renamed `R4 E3` | `Project::midi_lane_for`, `model/project.rs:467` |
| CC | ramps sampled in 6-frame windows, model stores only `value_start`/`value_end` | `record.rs`, `model/midi_capture.rs` |
| Timeline | captures drawn read-only; no hit-test, no selection, no inspector | `app/src/Timeline.tsx:663`, `timelineInteraction.ts` |
| Playback | scheduler fires `CueInstance`s only; captures never emit | `crates/showcore/src/scheduler.rs` |
| MIDI → cue | `MidiBinding`/`resolve` exist but are unused, not persisted, not exposed | `crates/showcore/src/midi.rs:169` |
| OSC in | listener + log of address/args; bindings only map to transport actions; no learn, no cue creation | `osc_in.rs`, `osc_map.rs`, `app/src/OscPanel.tsx` |
| Resolume | no integration at all; OSC out is address-agnostic | — |
| Cue fields | `osc_address`, args, mode trigger/hold/float, `smpte_frame`, per-instance colour | `model/cue.rs`, `model/instance.rs` |

## Decisions taken with the operator

1. **A recording becomes a real cue.** One `Cue` per MIDI control (named
   `MIDI E3 (52) · ch1`), one `CueInstance` per press on that control's R lane.
   Chosen over a separate capture table because cues already have an OSC address,
   modes, an inspector, drag/drop and a scheduler path; a parallel system would have
   to re-implement all of it. Recordings are deliberately excluded from undo (see
   "Undo vs recording"), which a capture table would not have given either.
2. **Retrigger, not merge.** Every press creates a new instance. A second press
   while the previous instance is still inside its window **trims the previous
   instance at the second press frame** and starts the new one; blocks never overlap
   on one row. This is the Trigger rule only — a Piano cue ends its block on
   note-off instead.
3. **Default length 1 second, fixed.** A Trigger block is exactly one second of
   frames (30 at 30 fps). Holding the key longer does **not** lengthen it; only a
   cue in Piano mode uses the real hold time. Clip length is metadata only and
   never changes a block.
4. **Duration comes from Resolume's composition file, not REST and not OSC.**
   Verified in the reference bundle: it parses `.avc` XML (`src/resolume_map.rs`,
   `TC404_RESOLUME_DIR`, `quick-xml`). The `.avc` carries
   `<DurationSource defaultDuration="7.0s">` and `<Param name="Name" value="…">`
   per clip keyed by `layerIndex`/`columnIndex`.
5. **Duration source:** automatically the newest `.avc` in
   `~/Documents/Resolume Arena/Compositions` (override via `TC404_RESOLUME_DIR`),
   with a manual field as fallback.
6. **Float controls get an editable envelope** of points in 0..1, click to add,
   drag vertically to edit.

## Goals

- Press a key while REC is on → a cue exists for that key and a fixed 1 s block
  sits on the playhead on that key's row.
- Learn the OSC address the key triggers: the matching inbound OSC from Resolume
  binds address + args (+ clip name/column) to the cue. The learn window is short
  (200 ms) and only runs for a cue that has no address yet.
- A cue with an address plays back through the existing router at its timeline
  position; a cue without one stays silent and visibly "chưa gán".
- CC / fader controls record an envelope that is editable as a curve and emitted
  while the block runs.
- A `connect` address heard for the first time becomes a real cue in the left
  list (colour bar, icon, name, address underneath), deduped by address, and can
  be dragged into a video lane.

## Non-goals

- No bidirectionalsync of Resolume state beyond reading `.avc` and inbound OSC.
- No REST API dependency (operator does not run Resolume's webserver).
- No MIDI *output* and no MIDI-triggered live playback in this phase.
- No change to timecode/transport semantics, undo granularity, or persistence
  format version beyond additive fields.

## Constraints

- Recording runs on the tick thread under the single project lock
  (`app/src-tauri/src/lib.rs:230-260`); no I/O may happen inside the recorder.
- The engine never performs I/O; sends go through `Sink`/router only.
- Frames are integer at project rate (30 fps default); every length is a frame count.
- `.avc` is written by Resolume on save/autosave, so it can be stale; duration must
  always be overridable.
- Learning requires Resolume's OSC **output** to be enabled and pointed at our
  listener port; when it is not, the cue must stay usable with an empty address.

## Approaches considered

**A. Keep `MidiCapture`, add address/args, teach the scheduler to emit it.**
Smallest diff, but selection, trimming, undo, inspector, colour, drag/drop and
copy/paste would all need a second implementation parallel to cues. Rejected.

**B. Promote recordings to cues (chosen).** Cue per control, instance per press,
existing R lane per control, existing scheduler/router/undo/drag reused. The cost
is a migration of existing `midi_captures` and slightly more objects per press.

**C. A separate "performance" document section.** Cleanest conceptually, most new
surface area, and it still needs to reach the same router. Rejected.

## Design

### Model (additive, serde defaults keep old projects loading)

```rust
// model/cue.rs
pub struct Cue {
    // …existing…
    /// Set when this cue was created from a MIDI control. Together with
    /// folder_id it identifies the row this cue owns.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub midi_key: Option<MidiControlKey>,
    /// The R lane this MIDI cue owns. Kept on the cue (not in a side table) so a
    /// row is derivable from the document alone. `None` means the row must be
    /// recreated on the next press (lane deleted, or cue duplicated).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub midi_track: Option<String>,
    /// Clip length read from Resolume's .avc. Metadata only: it does **not**
    /// change the block length (reference keeps the block at 1 s and shows
    /// 6.999 s separately). Used by the Inspector and by SMPTE anchoring.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_length_frames: Option<u64>,
    /// Clip name as resolved from the composition file, for the Inspector.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip_name: Option<String>,
    /// Where the length came from, for the Inspector's provenance line.
    #[serde(default)]
    pub length_source: LengthSource, // default | resolume | manual
    /// One-shot hint: Resolume answered `connect 0` on this address, so the
    /// control is momentary. Only ever *suggests* Piano; the operator's explicit
    /// mode choice is final (`piano_choice_made`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub piano_detected: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub piano_choice_made: bool,
}

// Every cue with `midi_key` — and every instance of it — is the *performance
// layer*: excluded from undo snapshots (see "Undo vs recording").

// model/instance.rs
pub struct CueInstance {
    // …existing…
    /// Breakpoints in 0..1, offsets in frames from start_frame. Only Float
    /// blocks use it; empty means "send args once", the old behaviour.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub envelope: Vec<EnvPoint>,
    /// True when a MIDI gesture created this block. Recorded blocks are not part
    /// of undo snapshots, so Ctrl+Z can neither delete nor resurrect them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub recorded: bool,
}
pub struct EnvPoint { pub at: u64, pub value: f32 } // value clamped 0..1
```

`MidiCapture`/`MidiLane` stay in the type system for reading old files, but nothing
writes them after migration. Migration on load: group captures by `lane_id`, create
one cue per lane key, one instance per capture, map `value_start/value_end` onto a
two-point envelope for CC kinds.

### Recording rules (`record.rs` + the tick wiring)

- **Note on** → if the control's cue does not exist, create it (name
  `MIDI <note name> (<n>) · ch<ch>`, colour from the existing palette, mode
  Trigger, args `[int 1]`, address empty). Append an instance at the playhead with
  `duration = default_frames` where `default_frames = round(rate)` (30 at 30 fps,
  not a literal 30). Clip length is metadata and never lengthens the block.
- **Retrigger (Trigger mode).** If the same control's newest instance is still
  inside its window (`start + duration >= now`), trim it to `now - start` (minimum
  1 frame) and start the new 1 s block. Blocks never overlap on one row. In Piano
  mode this rule does not apply — note-off closes the block instead.
- **Note off** changes nothing in Trigger mode: the block stays at 1 s whatever
  the hold was. The only exception is a cue already in Piano mode (see below).
- **Piano is a separate mode and never the default.** A new cue is Trigger, and a
  Trigger block is always the fixed 1 s. A cue becomes Piano in exactly two ways:
  the operator picks Piano in the Inspector, or Resolume answers `connect 0` on the
  cue's address while its key is held (the momentary case, detected once — see
  "Piano detection"). In Piano, a note press records the **real hold time** as the
  block length, the block carries a `P` badge, playback sends `connect 1` at the
  block start and `connect 0` at its end (the existing HoldEnd path already emits
  `Int(0)`), and retriggering is not applied: note-off closes the block.
- **CC**: first value opens a Float cue + instance; subsequent values append
  `EnvPoint { at: now - start, value: v/127 }`, coalesced so points are at least
  6 frames apart; the block keeps a 1 s minimum. Clip length never applies.
- **Program change** behaves like a note with the default length.
- Captures are created only while `midi_recording()`; arming and the record toggle
  stay where they are.

### Undo vs recording (investigated — the suspected bug is real)

Snapshot undo stores whole `Project` clones (`crates/showcore/src/history.rs`), and
the recording path mutates `g.project` directly without `edit()`
(`app/src-tauri/src/lib.rs:230-260`). Trace of the failure:

1. first press creates the cue through `edit()`, pushing undo entry **U1** — a
   snapshot of the document *before* that cue existed;
2. presses 2..n add instances with no history at all;
3. an ordinary edit later pushes **U2**, which does contain the recorded blocks;
4. Ctrl+Z twice restores U1 and **every recorded block disappears**.

So yes: snapshot undo deletes recorded data. Fix, without giving recordings undo
semantics:

- **The performance layer is outside the snapshot domain.** A cue with `midi_key`
  and every instance with `recorded = true` are stripped from the project before
  `History` stores a snapshot, and the live performance layer is merged back into
  the restored project after `undo()` / `redo()`. Invariant: *undo never changes
  the set of recorded cues or recorded blocks.*
- `History::begin_edit`, `begin_new_edit`, `commit`, `undo` and `redo` all go
  through one pair of helpers (`structural_view`, `merge_performance`) so there is
  a single place to get this right; nothing else in history changes.
- A lane created for a recorded cue (`midi_track`) is part of the performance
  layer too: `merge_performance` re-adds the lane to its song when the restored
  snapshot lacks it, so a restored document never has an instance pointing at a
  missing lane.
- Consequence, stated in the UI: deleting a recorded cue or block is **permanent**,
  and the delete confirmation says so ("xoá vĩnh viễn — bản ghi MIDI không nằm
  trong undo"). A cue's OSC address / mode / clip metadata are also part of the
  performance layer, so they are not undoable either; they are re-learnable.
- Editing an ordinary (non-MIDI) cue still behaves exactly as today.

### Learn (MIDI ⇄ OSC)

`midi_learn_arm(cue_id)` puts one cue in "learning". Automatic learning happens
**only for a cue that has no address yet**, so an already-mapped control is never
re-mapped by accident. The next MIDI press of that cue's control opens a short
window, `LEARN_WINDOW_MS` (default **200 ms**, configurable in Settings), and the
first accepted inbound OSC message inside it is bound to the cue: address + args
stored on the cue, `osc_address` normalised without the trailing value.

Acceptance rules, deliberately narrow so a neighbouring key cannot steal a
mapping:

- note cues: an address matching `/composition/…/connect` whose first arg is an
  int `1` **or** a float `1.0` (Resolume sends the same trigger both ways
  depending on the output setting);
- CC cues: a `/composition/…` float within 3/127 of the value just captured, so
  opacity/position feedback on other layers is rejected;
- the window closes immediately on **any MIDI event from another control** (not
  just note-on: a neighbouring fader must not leak into a key's mapping), on a
  second event of the same control, and when the window expires. An event inside
  an open window never extends it.

If the window closes with nothing accepted the cue simply keeps its empty address
and the Inspector shows "chưa có địa chỉ" with the learn button. If Resolume's
OSC output is silent, the operator can type the address (existing field) or use
"Bấm = bản OSC": arm, click the clip in Resolume, take the last inbound address
without needing a MIDI press.

Only one learn may be armed at a time; arming a second clears the first with a
status line, never a modal.

**Piano detection** is deliberately not part of the 200 ms learn window, because a
release comes far later. After an address is bound, the cue watches its own
address for up to 5 s or until the next note-on of that control. If Resolume
answers `connect 0` on it, the cue switches to Piano and the fact is recorded as
`piano_detected: bool`. A cue that never sees a `0` stays Trigger for good.
Detection is one-shot: once the operator changes the mode in the Inspector,
`piano_choice_made` is set and detection never touches it again. Detection never
changes a block that is already recorded — only the cue, so subsequent presses
record hold lengths.

### Resolume composition map (`crates/showcore/src/resolume_map.rs`, new)

- Locate the newest `*.avc` under `TC404_RESOLUME_DIR` or
  `~/Documents/Resolume Arena/Compositions` (also try `Resolume Avenue`).
- Stream-parse with `quick-xml` (new dependency in `showcore`), keeping memory
  bounded: walk `Clip` elements, read `layerIndex`, `columnIndex`, the `Name`
  param and `DurationSource/@defaultDuration`.
- Expose `clips: Vec<ResolumeClip { layer: u16, column: u16, name: String,
  duration_secs: f64, file: Option<PathBuf> }>`, keyed for lookup by
  `(layer, column)` from an OSC address `/composition/layers/L/clips/C/…`.
- Re-scan when the file's mtime or size changes, at most every 2 s, on the tick
  thread or a command call — never blocking the UI.
- Failure modes are values: missing directory, unreadable file, XML error, and
  a file over 64 MB all report a reason string; the feature degrades to manual
  entry.

`resolume_clips()` / `resolume_rescan()` commands return the table; the Inspector's
"Lấy từ Resolume" fills `video_length_frames` (+ clip name in the note line) from
the cue's address, and records `length_source = resolume`.

### Float envelope playback

`CueScheduler` keeps the existing 6-frame `FloatTick`, and gains an envelope path:
while the playhead is inside a Float/Piano instance that has `envelope`, emit one
value per frame interpolated linearly between the surrounding points (clamped to
0..1), instead of re-sending the static args. One value per frame is the target;
the emit path may batch identical consecutive frames. `SchedAction` gains
`EnvelopeTick { instance_id, cue_id, value }`; the engine converts it to an OSC
float arg for the cue's address. Seek clears the envelope state exactly like the
existing `floats` list.

### UI

- **MIDI REC toolbar** above the R lanes (today only the side panel has record):
  `● REC BẬT`, `PAD: Tự động`, `MIDI (n)`, `Resolume`, `MAP`, `Bấm = bản OSC`,
  `SMPTE Input`, `Ghi thêm`, `Dọn trùng`, `+R`, and a right-aligned last-mapping
  readout (`30 · MIDI E3 (52) · ch1 → Layer 1 · Clip 2`).
- **R lane header** keeps `R4 · E3 (52)`; block label shows key, duration, and an
  OSC badge when an address is bound; unbound blocks are hatched and say
  "chưa gán". A Piano block carries a `P` badge and its length follows the hold;
  Trigger blocks all read exactly 1.00 s.
- **Settings** gains one field: `Cửa sổ học OSC` in ms (default 200, 80–600).

```
R4 │ E3 (52)  [▓▓ E3 · 1.00 s ▓▓]     [▓ E3 · 0.55 s P ▓]   [▓▓ E3 · 1.00 s ▓▓]
                  ↑ mặc định, bấm nhanh      ↑ Piano, giữ 0.55s
```
- **Inspector for a MIDI cue**: key pill + `Bỏ gán` + `Học`; address field with
  green provenance line when learned; start/duration; video length with
  `Lấy từ Resolume` and manual entry; mode Trigger/Piano/Float (choosing one sets
  `piano_choice_made` when it is Piano); envelope editor (SVG, click adds a point,
  vertical drag edits, delete removes); `Phát ngay` (already exists); a one-line
  note that this cue is performance data and is not covered by undo.
- **Cue list**: rows show the OSC address under the name (already) plus an `OSC`
  or `MIDI` badge. The first time a `connect` address is heard it creates a real
  cue here — colour bar, icon, name from the `.avc` clip table (falling back to
  `Layer L · Clip C`), address underneath — deduped by address so a second echo
  does not add a row. Dropping that row into a video lane creates one 1 s
  instance. `Dọn trùng` never touches a cue with `midi_key`; it only merges true
  duplicates (same address, same start, not MIDI-created) and is never automatic.
- Captures become selectable/trim-able/movable because they are instances; no new
  hit-test code, the existing instance paths apply.

## Out of scope but noted

- `SMPTE Input` semantics (cue is only an anchor at the clip head while Resolume
  follows LTC) already exist as `smpte_frame` + one-shot firing; no change.
- MIDI-triggered live playback (press a key outside the timeline) is the natural
  next step and is not part of this design.

## Testing

- `record.rs`: a Trigger block is 1 s regardless of hold time; Piano block equals
  the hold and ends on note-off; retrigger trims the previous block in Trigger and
  does nothing in Piano; CC point coalescing ≥6 frames; nothing below 1 frame;
  clip length never changes a duration.
- Piano: playback of a Piano block emits `connect 1` at its start and `connect 0`
  at its end; `piano_detected` set by a `connect 0` echo never overwrites a mode the
  operator chose (`piano_choice_made`).
- `midi_lane_for`: unchanged tests still pass (one lane per key/port).
- Migration: a fixture project with `midi_captures` loads into cues + instances
  with the same start/duration and a two-point envelope.
- `resolume_map`: fixture `.avc` (a copy of the small `Untitled(3).avc`) yields the
  expected `(layer, column) → (name, 7.0 s)`; malformed XML and missing dir return
  error strings, never panic; 64 MB guard.
- Learn: accepted int `1` and float `1.0` on `/composition/…/connect`; a float
  outside 3/127 rejected; an event from another control closes the window so the
  following OSC is **not** bound; an already-addressed cue never opens a window;
  `LEARN_WINDOW_MS` honoured at its configured value (200 ms default).
- Undo: recording a cue + 5 blocks, then performing an unrelated edit and pressing
  Ctrl+Z twice, leaves all 5 blocks present; redo does not duplicate them; a lane
  created by recording survives a restore; the delete-confirmation string is
  present for recorded blocks.
- Cue list: the first `connect` echo creates exactly one cue; the second echo of
  the same address creates none; `Dọn trùng` leaves every `midi_key` cue alone.
- Scheduler: envelope interpolation at 1-frame granularity, seek clears state.
- E2E: virtual CoreMIDI endpoints as in `evidence/PHASE44-MIDI.txt`, plus a local
  UDP listener asserting the emitted address/args.

## Resolved after the builder check (calls made by the designer)

1. **Cue-level vs instance-level fields.** `osc_address`, `args`, `mode`,
   `video_length_frames`, `clip_name` live on the cue and are **written through to
   every instance of that cue** when learn or "Lấy từ Resolume" runs. They describe
   the physical control, which cannot change per appearance. Per-instance overrides
   (`colour`, `hidden`, start, length, envelope) remain per instance.
   *A cue is never shared between songs*: `add_instance` rejects an instance whose
   `folder_id` differs from the cue's owner (`project.rs:323-344`), and
   `copy_cue_to_folder` creates a new id. So "every instance in the song" and
   "every instance in the project" are the same set for a cue — no extra rule is
   needed, and duplicating a MIDI cue strips `midi_key`/`midi_track`, making the
   copy a plain cue that can never co-own a control.
2. **Row ownership.** The cue owns `midi_track`. `Project::midi_row_for(song, key)`
   finds the song's cue with that `midi_key` and returns its track; when there is
   none it creates a record lane with the existing `add_lane(Record)` and stores
   its id on the cue. Deleting the lane clears instances; if the cue has no
   instances left its `midi_track` becomes `None` and the next press recreates
   the row. Dragging an instance to another lane is allowed and changes nothing
   about ownership. The new cue is created inside the same `edit()` as its first
   instance.
3. **CC/Float instance end.** A fader ride ends when no value arrives for
   `default_frames` (1 s), when REC stops, or when another control is touched.
   `duration = max(default_frames, last_point_at + default_frames)` so the last
   value holds for a second and the curve is always visible. The retrigger rule
   applies only to notes.
4. **Hold vs clip length.** Clip length is metadata; it never changes a block's
   length. `default_frames = round(rate)` (30 at 30 fps, 25 at 25 fps) and a
   Trigger block is always that length, however long the key was held. Only a
   **Piano** cue records the real hold time, and then the block length *is* the
   hold (minimum 1 frame).
5. **Learn window and discriminator.** `LEARN_WINDOW_MS` = **200 ms** by default,
   configurable in Settings (allowed 80–600 ms). It opens only for a cue that has
   no address yet, closes on any event from another control, on a second event of
   the same control, and on expiry — an event never extends it. Accepted: note
   cues take `/composition/…/connect` with first arg int `1` **or** float `1.0`;
   CC cues take `/composition/…` floats within 3/127 of the captured value.
   Everything else is logged and ignored. `Học` re-arms explicitly, "Bấm = bản
   OSC" arms without a MIDI press, and only one arm exists at a time.
6. **Outputs.** Recorded cues keep `osc_out_ids = None` (all enabled outputs),
   matching a hand-made cue, so "press key → clip plays" works with default
   settings. Per-cue targeting stays in the Inspector.
7. **Migration.** `midi_captures` / `midi_lanes` stay in the file untouched; on
   load they are converted into cues + instances once. The timeline draws a
   capture only when no cue exists for its control, so old files show no doubles
   and nothing is destroyed if the operator goes back to an older build.
8. **Inbound addresses create real cues.** The first time a `connect` address is
   heard (clip or column), a real cue is created in the active song's list, with
   the colour bar, icon, name from the `.avc` table and the address underneath.
   Dedupe is by address, so later echoes add nothing; auto-creation is limited to
   `connect` addresses and never fires for floats. There is no transient group.
   Dropping the row into a video lane creates a 1 s instance. Auto-creation is not
   an undo step (it is inbound data, like recording). `Dọn trùng` never touches a
   cue with `midi_key`; it merges only true duplicates — same address, same start,
   not MIDI-created — and is never automatic.
9. **Undo.** Recording pushes no history entry, and the performance layer is
   excluded from snapshots and merged back after restore (see "Undo vs recording").
   Deleting a recorded block is therefore permanent and the confirmation says so.
   Everything about a MIDI cue — address, mode, clip metadata, name, colour,
   envelope — is part of that layer and therefore not undoable. The UI states this
   once in the MIDI REC toolbar hint rather than pretending otherwise.

## Decided by the operator (2026-11-17)

- **No undo for recordings.** Delete blocks by hand. The whole performance layer
  (recorded cues, recorded blocks, their lanes and metadata) is outside undo, so a
  restore can never remove or duplicate it.
- **Auto Trigger stays on for learned cues.** Resolume's own echo on a cue's
  address fires that cue, exactly like an operator-driven trigger. A loop is the
  operator's responsibility (Auto Trigger OFF, or no output pointed back at the
  source). This matches the reference's behaviour; no per-cue suppression flag is
  introduced.

## Review round 1 (2026-11-17) — what changed

| # | Review point | Resolution in this doc |
|---|---|---|
| 1 | 1.5 s learn window can bind the wrong key | 200 ms window (configurable 80–600), closes on a foreign note-on, per-key only, accepted args int `1` **or** float `1.0`; only for cues without an address. Decisions 5, Learn section, Testing. |
| 2 | `Dọn trùng` contradicts "two keys, one address" | Duplicate cleanup never touches a `midi_key` cue and only merges same-address + same-start non-MIDI cues. Decisions 8, UI. |
| 3 | Piano vs fixed 1 s Trigger | Trigger is fixed 1 s whatever the hold; Piano is a separate mode whose block equals the real hold, carries `P`, and emits `connect 0` at the end. Piano detection (`connect 0` echo) is one-shot and never overrides the operator. Decisions 2-3, Recording rules, Piano detection. |
| 4 | Cue list contradiction (transient vs auto-created) | The first `connect` address creates a real cue in the left list, deduped by address; no transient group. Dragging it into a lane creates one 1 s instance. Decision 8, Goals, UI. |
| 5 | Undo may delete recorded data | Confirmed by reading `history.rs` + the tick path. Performance layer (MIDI cues, recorded blocks, their lanes) is excluded from snapshots and merged back on undo/redo. New "Undo vs recording" section, decision 9, Testing. |
| a | CC rule mentioned clip length | Removed; clip length never changes a block. |
| b | Decision 3 pointed at a non-existent "still open" | Reference removed and the decision rewritten. |
| c | Are cues shared between songs? | No: `add_instance` rejects a foreign `folder_id` and `copy_cue_to_folder` mints a new id, so "every instance in the song" == "in the project" for a cue. Stated in resolved item 1. |
