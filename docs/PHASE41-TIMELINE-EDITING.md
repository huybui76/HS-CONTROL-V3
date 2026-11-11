# PHASE 41 — COMPLETE TIMELINE EDITING

**Date:** 2026-11-11 · Baseline `8c7e807`

---

## Requirement status

| Requirement | Status | Evidence |
|---|---|---|
| 41.1 Audit | **PASS** | `docs/PHASE41-AUDIT.md` |
| Trim left | **PASS** | `edit::tests::left_trim_*`, `PHASE41-E2E.txt` source-in +2.000 s |
| Trim right | **PASS** | `edit::tests::right_trim_*`, duration only |
| Min duration / no zero | **PASS** | `MIN_CLIP_FRAMES`, `right_trim_to_zero_is_rejected` |
| Cue not turned into a clip | **PASS** | `trimming_a_cue_clip_is_rejected`, `CueIsAnEvent` |
| Copy single / multi | **PASS** | `clipboard_tests::capture_*` |
| Paste at playhead | **PASS** | `paste_preserves_relative_spacing` |
| Relative spacing kept | **PASS** | e2e: 240 frames preserved after trim |
| Cut | **PASS** | `cut_removes_and_returns_the_objects` |
| Duplicate | **PASS** | `duplicate_places_the_copy_after_the_original_block` |
| Unique IDs | **PASS** | `paste_assigns_new_unique_ids`, 25× refill test |
| Media not duplicated | **PASS** | `paste_keeps_media_reference_and_does_not_touch_media` |
| Lane compatibility | **PASS** | `move_clip_rejects_a_track_of_the_wrong_kind` |
| Context menu | **PASS** | rendered with all 6 items, driven by right-click |
| Keyboard shortcuts | **PASS** | Cmd+C/X/V/D, Delete, Cmd+Z, Cmd+Shift+Z |
| Undo/redo | **PASS** | byte-identical restore, `PHASE41-E2E.txt` |
| Save/reload | **PASS** | document identical, source-in and media intact |
| Regression Phase 1–40 | **PASS** | 244 core + 11 frontend, both audits green |

## Bugs found and fixed

**D1 — `audio_offset_secs` was written but never read** (blocking).
The field existed since Phase 3 and was always set to `0.0`. `AudioSink::add_source`
had no way to express a source-in point, so a left trim would have moved the clip on
the timeline while the audio kept playing from the start of the file. Added
`add_source_at(..., source_offset)` and wired it from the clip in `audio_start`.

**D2 — audio clips could not be edited at all**. Dragging only mutated a cue's
`trigger_frame`. All clip operations now exist as model functions.

**D3 — the visual lane was a hash of the cue id**, not the model's `track`.
Hit-testing therefore disagreed with the document. Trim refuses to act on a track
that the model does not know.

**D4 — no clipboard representation existed**. Added `Clipboard`, held in `AppState`
so it survives re-renders and paste is an ordinary undoable edit.

## Design decisions worth recording

- **Model first.** Every operation is a pure function in `showcore::edit` with its
  own tests; the UI only calls commands.
- **Paste never touches media.** The clipboard stores `media_id`, never bytes, so a
  paste cannot duplicate or corrupt a source file.
- **Cue clips carry no duration.** `duration_frames == 0` and trim is rejected; a
  paste preserves that, so an event never becomes a clip.
- **Fresh ids are generated against the live map**, not from a counter, so repeated
  paste can never collide.

## Not done (out of scope for this phase)

Loop, Marker, Snap, MIDI — none added, per instruction.

## Known limitations

- Trim is exercised through the model and the e2e scenario; driving the trim HANDLE
  by synthetic pointer events in the running app was not completed, because the
  accessibility tree does not expose canvas coordinates. The hit-test maths is
  unit-tested indirectly via `xOf`/`fOf` (0 px error, `ITEMS-14-17.txt`).
- Only audio clips can be trimmed. A cue is an event by specification.
- The context menu was driven by a real right-click and its six items verified, but
  each item's action was verified through the command layer rather than by clicking
  the menu entry.
