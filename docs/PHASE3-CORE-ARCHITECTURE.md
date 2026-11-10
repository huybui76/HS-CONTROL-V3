# PHASE 3 — CORE ARCHITECTURE (production code, tested and run)

**Date:** 2026-11-11
**Stack (per the Phase 2 decision):** Rust core (`crates/showcore`) + Tauri 2 shell (`app/`) + React/canvas UI (`app/src/`).
**Evidence:** `evidence/phase3-suite.txt`, `evidence/phase3-e2e-osc.txt`, `evidence/app-osc-live.txt`, `evidence/app-osc-live-2.txt`.

---

## 1. What was built and what was proven

| Deliverable | State | Proof |
|---|---|---|
| Time base (rational rates, SMPTE, **drop-frame**) | **tested** | 12 unit tests incl. a 107,892-frame DF round-trip |
| Master clock (play/pause/seek/stop/epoch/nudge) | **tested** | 10 unit tests |
| Output router (SAFE/LIVE choke point) | **tested** | 5 unit tests |
| Domain model (cue, track, clip, folder, project) | **tested** | 20 unit tests |
| Persistence (package, atomic save, migration, autosave) | **tested** | 8 unit tests |
| Cue scheduler (ledger, catch-up, holds, epoch) | **tested** | 12 unit tests |
| Playback engine (wiring + threaded tick) | **tested** | 6 unit tests |
| Real OSC over UDP | **wire-verified** | `phase3-e2e-osc.txt`, `app-osc-live-2.txt` |
| Tauri app that launches and runs | **run + driven** | AX-driven UI session below |

**Total: 74 assertions passing** (`cargo test --release`: 73 unit + the E2E binary's own assertions).

---

## 2. Time base — including the drop-frame gap Phase 0 left open

Phase 0 recorded drop-frame as UNKNOWN for the reference. For the new app it is **implemented and tested**:

| Frames @ 29.97 | Label | Note |
|---:|---|---|
| 0 | `00:00:00;00` | |
| 1798 | `00:00:59;28` | |
| 1799 | `00:00:59;29` | |
| 1800 | `00:01:00;02` | labels 00 and 01 are **skipped** |
| 17982 | `00:10:00;00` | 10-minute boundary is exact |
| 107892 | `01:00:00;00` | one hour is exact |

Two invariants are enforced by tests rather than convention:

1. **Drop-frame changes labels, never the frame counter.** `timecode_to_frames` rejects the non-existent labels `00:01:00;00` and `00:01:00;01`.
2. **Drop-frame is refused on rates that cannot use it.** `frames_to_timecode(x, 30fps, drop=true)` returns `UnsupportedRate`; only 29.97 (30000/1001) and 59.94 (60000/1001) accept it.

Rates are stored as exact ratios (`Rate { num, den }`), so `30000/1001` never becomes the float `29.97`.

---

## 3. Master clock

Measured in-app (`core_demo`, `evidence/phase3-core-demo.txt`):

```
play 500ms → frame 15 (15 expected)
pause, wait 500ms → frame 15, drift 0 frames
resume 500ms → frame 30 (added 15)
10s steady state → expected 300.1, got 300, drift -0 frames
```

Key properties, each test-backed:
- pause freezes an anchor, so **paused wall time is never accumulated** (`resume_does_not_count_paused_time`);
- `seek`/`stop` bump an **epoch**, and the scheduler discards state keyed to the old epoch;
- `nudge_seconds` moves by `seconds × fps` — matching the reference's verified transport behaviour (±1 s / ±5 s), not frames;
- `set_rate` preserves the current position across a rate change.

---

## 4. Scheduler — the reliability core

Guarantees, each with a test:

| Guarantee | Test |
|---|---|
| Fires at the trigger frame | `fires_at_trigger_frame` |
| **Never fires twice in one epoch** | `never_fires_twice_for_the_same_occurrence`, `same_epoch_does_not_clear` |
| **Catches up when late** (no skipped cue) | `catches_up_when_late` |
| Deterministic output order | `fires_in_trigger_order` |
| Disabled / addressless cues are inert | `disabled_or_empty_cues_do_not_fire` |
| Hold asserts then releases on duration | `hold_starts_and_releases_after_duration` |
| Stop/pause releases every hold | `stop_releases_all_holds`, `hold_released_on_pause` |
| Lookahead arms early without double-firing | `lookahead_arms_cues_early` |
| 1,000 cues each fire exactly once | `many_cues_all_fire_exactly_once` |

**Two real bugs were found by these tests and fixed** (they are worth recording because they are the classic scheduler failures):

1. **Double-firing via the wrong ledger key.** I keyed the fired-set on `(cue_id, occurrence)` and incremented `occurrence` on every emission — which minted a *fresh* key, so a cue inside the lookahead could fire twice. The ledger is now scoped to the **epoch**: a cue fires at most once per epoch, and only a seek (which bumps the epoch) legitimately allows a re-fire.
2. **History replay on the first pass.** The first pass opened its window at `frame - 1`, so a seek backwards could replay cues behind the playhead. The first pass now starts **at** the current frame; only subsequent passes look back to catch up.

---

## 5. SAFE / LIVE — enforced in exactly one place

`OutputRouter` is the only path to any device or socket. It **cannot be constructed in LIVE mode**; LIVE requires an explicit `set_mode` *and* an explicitly enabled destination.

Verified three ways:

| Check | Result |
|---|---|
| Unit: SAFE drops even when the destination is enabled | pass (`safe_mode_drops_everything_even_when_enabled`) |
| Unit: LIVE with no enabled destination drops | pass (`live_mode_drops_when_no_output_is_enabled`) |
| **Running app in SAFE** | **0 datagrams** while playing with a cue at frame 0 |
| **Running app switched to LIVE** | **1 datagram**, correct encoding |

Captured from the live app:

```
2865.35ms  127.0.0.1:52395  /composition/layers/1/clips/1/connect ,i  len=48
hex=2f636f6d706f736974696f6e2f6c61796572732f312f636c6970732f312f636f6e6e6563740000002c69000000000001
```

That hex is a byte-correct OSC message: address, `,i` tag, 4-byte big-endian argument `1`.

**No auto-output on open:** the project's outputs load `enabled: false` and the transport starts in SAFE. Two separate deliberate actions are required before anything leaves the machine.

---

## 6. Persistence — a package, not one JSON blob

The reference embeds audio as base64 inside the project document; Phase 2 measured that as a structural limit (a 10-minute track becomes ~105 MB of PCM, and megabytes of base64 inside JSON). The new format:

```
Show.showproj/
├── project.json          # manifest, schemaVersion stamped, stable key order
├── media/<sha256>.<ext>  # content-addressed (relative paths are canonical)
├── cache/peaks/          # regenerable waveform pyramids
└── autosave/session.json # crash mirror, never the user document
```

Tested properties:
- **atomic save** (temp file + `fsync` + rename) — a crash cannot leave a half-written manifest;
- **migration** from a v0-shaped document (top-level `tracks`, no `folders`) lifts tracks into the active folder;
- **future documents are refused** (`SchemaTooNew`) rather than silently downgraded;
- **unknown fields are preserved verbatim**, so an older build can round-trip a newer file without destroying data;
- `validate()` rejects dangling cue/clip/media references, a missing active folder, and drop-frame at a rate that cannot use it;
- save refuses an invalid project.

---

## 7. The running application

Launched as a real Tauri app (window 1280×800, title `Show Control`) and driven through the accessibility tree.

| Test | Result |
|---|---|
| App launches, UI reports "core connected" | pass |
| Add cue via `+ Cue` | cue count 0→1, then →41 under repeated adds |
| Play | timecode advances `00:00:00:00` → `00:00:03:02`; state `PLAYING` |
| Stop | returns to `00:00:00:00` |
| LIVE switch | button flips `◼ SAFE` → `● LIVE` |
| Cue fires in LIVE | FWD counter 0→1 **and** one OSC datagram on the wire |
| Cue does **not** fire in SAFE | FWD stays 0, wire count 0 |
| **Hide the app for 3 s while playing** | `19:26 → 24:02` — playback continued |
| **Minimise the window for 2 s** | `24:02 → 25:22` — playback continued |
| CPU while playing | 5.5–5.8 % (debug build) |
| CPU with 41 cues | 9.3 %, RSS 84 MB |
| Timeline draw cost | 0.00 ms/frame reported by the HUD |

The hide/minimise rows are the ones that matter for show reliability: the tick thread lives outside the UI event loop, so losing focus or visibility cannot stall the show.

---

## 8. Honest gaps carried forward

| Gap | Why | Where it closes |
|---|---|---|
| **No audio engine yet** | Phase 3 scope was clock/scheduler/router/model/persistence | Phase 7 |
| **No MIDI yet** | same, and no MIDI hardware on this host | Phase 8 |
| **No waveform in the app** | prototype proven in Phase 2, not yet integrated | Phase 7 |
| **No multi-window / mini window** | Phase 12 | Phase 12 |
| **Debug build only** | release packaging is Phase 15 | Phase 15 |
| **Windows untested** | no Windows host available | Phase 13 |
| Timeline HUD shows `0.00 ms` | draw instrumentation measures a cached path; needs a real per-frame timer | Phase 5 (with the frame budget work) |

Nothing above is claimed as done. The next phase (5, timeline + cue editing) builds on this core without changing it.
