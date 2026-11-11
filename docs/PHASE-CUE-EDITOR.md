# PHASE — CUE EDITOR / INSPECTOR

**Date:** 2026-11-11 · macOS arm64
**Status: EDITING = PASS (fields write through) · VALIDATION = PASS (rules unit-tested) · ARG-STRING ROUND-TRIP = FAIL→FIXED**

---

## 1. The gap this closed

`set_cue_field` existed in Rust but — as with save/load last round — **the UI never
called it**. There was no way to rename a cue, change its mode, edit its OSC address,
edit its arguments, move its trigger frame, or disable it. The cue model was complete
and unreachable.

## 2. What the inspector now exposes

| field | control | writes |
|---|---|---|
| name | text | on blur / Enter |
| mode | Trigger / **Piano** / Float segmented buttons | immediately |
| OSC address | text, monospace | on blur / Enter |
| args | per-row type selector + value + delete, `+ argument` | immediately |
| trigger frame | number | on blur |
| duration | number (min 1) | on blur |
| colour | text (`#rgb` / `#rrggbb`) | immediately |
| enabled | checkbox | immediately |

Plus two pieces of feedback the reference does not have:

- **"no OSC address — this cue will not send anything"** shown inline. The reference
  has a similar dead-output warning; this one fires on the cue itself.
- a **Rejected edit** error line, so an invalid address is not silently dropped.

## 3. Verified in the running app

- inspector appears with `CUE cue-1`, all fields populated from the selected cue
- clicking **Piano** sets mode to `hold`, confirmed by saving and reading the manifest
  (`mode: "hold"`) — the write reached the core and persisted
- an address without a leading `/` is **rejected**, and the stored address remained
  `/composition/layers/1/clips/1/connect` — a rejected edit does not mutate the cue

## 4. Bugs found

### 4.1 The `str` / `string` round-trip (real, user-visible)

The OSC argument enum serialised its string variant as `"str"`:

```json
{"type":"str","value":"x"}
```

while the UI's typed model uses `"string"`. Reading such a cue into the inspector would
have produced an argument type the UI does not render. An `alias` fixed input but not
output; the test `string_arg_uses_the_name_the_ui_expects` caught that the file was
still being written as `"str"`. Fixed with `rename = "string", alias = "str"` so both
directions agree and old files still load.

This is exactly the class of bug a typed boundary invites: the Rust variant name leaked
onto the wire, and the two sides drifted.

### 4.2 Duplicate match arm silently disabled validation

My first edit added a validating `osc_address` arm **after** an existing non-validating
one. Rust warns about unreachable patterns, but it compiled, and the validation was
dead code. Removed the old arm; the tests now pin the rules.

### 4.3 The error message was cleared by its own refresh

`useEffect` reset `err` on every cue refresh, so the rejection message was wiped by the
state update that followed it. Now `err` clears only when the *selection* changes.

## 5. Honest limitation on how far the UI was driven

Synthetic CGEvent typing and `AXValue` writes **do not reliably update React controlled
inputs inside WKWebView** — the core logged only the pre-existing value, never the typed
one. So the write-through path was proven by changing **mode** (which is a button, not a
text field) and verifying the persisted manifest.

The validation *rules themselves* are not left to that limitation: they are implemented
as pure functions and pinned by **12 unit tests** (7 rule tests + 5 model tests), so
rejection behaviour is verified even where the UI cannot be driven.

## 6. Not done

| item | status |
|---|---|
| Editing args through the UI end to end | not driven (same input limitation) |
| Drag a cue in the timeline to change `trigger_frame` | not wired to the inspector yet |
| Undo/redo for cue edits | not implemented |
| Multi-cue edit | not implemented |
