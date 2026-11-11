# PRIORITY 6 — AUDIO SYNCHRONIZATION

**Date:** 2026-11-11
**Scope:** macOS ARM64 only (Windows deferred per the updated strategy).
**Evidence:** `evidence/phase6-suite.txt`, `evidence/phase6-audio-sync.txt`, `evidence/phase6-audio-device.txt`.

---

## 1. Result

| Check | Threshold | Measured | Verdict |
|---|---|---|---|
| Audio vs clock, steady state | < 1 frame | **0.22 frames** (7.4 ms) | **PASS** |
| Re-seeks during playback | 0 | **0** | **PASS** |
| Real device tracks clock (3 s) | < 1 frame | **0.33 frames** | **PASS** |
| Device callback ran | > 0 | 258–259 blocks | **PASS** |
| Real output level | > 0 | **peak 0.499** (tone amplitude) | **PASS** |
| Late render blocks | 0 | **0** | **PASS** |
| Test suite | all green | **100 tests** | **PASS** |

This closes the gap Phase 2 explicitly left open: Phase 2 could only show *co-scheduling*;
this measures **actual audio alignment against the master clock**, including on a real device.

---

## 2. Why this matters (and where the reference differs)

| | 404TimeCode (verified Phase 0) | This app |
|---|---|---|
| Audio ownership | `HTMLAudioElement` in the webview | Rust mixer, device callback |
| Position source | element `currentTime`, polled | computed from the master clock each block |
| Drift policy | poll every 100 ms, **hard re-seek when \|err\| > 1.2 frames** | **no re-seek at all**; position is derived, so drift cannot accumulate |
| Audible risk | a snap during music | none in steady state; re-anchor only on a real seek |
| Device failure | element error → user-facing log | degrades to **silence**, show keeps running |

The key design choice: **the mixer is a pure function of show time.** `render_at(show_frame)`
computes source positions arithmetically. Because the position is never *integrated*
sample-by-sample, there is nothing to drift. `resyncs` exists only to detect and count
genuine discontinuities (a seek or a huge stall), and it stayed at **0** for the entire run.

---

## 3. Architecture

```
ShowClock ──publish(frame)──► AudioBridge (atomic, wait-free)
                                    │
                            BridgeSink.render()
                                    │
                              Mixer.render_at(show_frame)
                                    │
                            ┌───────┴────────┐
                        Voice (clip)    Voice (clip)
                            │
                      AudioSource (tone / file / silent)
```

Three layers, each replaceable:

1. **`AudioSource`** — supplies samples. `ToneSource` and `SilentSource` make tests
   deterministic and device-free.
2. **`Mixer`** — mixes voices from a *given* show position. Holds no time of its own.
3. **`AudioBackend`** — opens a device and calls `AudioSink::render`. `CpalBackend` is the
   macOS implementation; `NullBackend` and a counting test backend also exist.

**No macOS type crosses the core boundary.** Porting to Windows means implementing
`AudioBackend` once — not touching the mixer or scheduler.

---

## 4. The device hazard, and how it is contained

Measured on this exact machine:

```
=== audio device enumeration (bounded) ===
  enumeration did NOT complete within 5s
RESULT: CoreAudio device query blocked; must not run on the show thread
```

The default output device is a Bluetooth headset. `cpal`'s device *enumeration* blocks
indefinitely while it is default — but **asking for the default device and opening it
works fine** (the device test played a tone). This produced four hard rules, now in code:

| Rule | Implementation |
|---|---|
| Never enumerate on the show thread | `open_default()` asks the host for the default directly; the stream lives on its own thread |
| Enumeration failure is not fatal | `open_named_with_timeout` falls back to the default; the engine runs fine with `NullBackend` |
| The stream is `!Send` | the stream is owned by a dedicated `audio-device` thread; the backend holds a channel and counters |
| Position must not be stale-read | `AudioBridge` publishes an atomic; `stale_renders` counts violations and stays 0 |

---

## 5. Bugs this phase found (all real, all fixed)

1. **Backend never started.** The first device run showed `drift = −89.5 frames` and
   silence. Cause: the backend was attached but `start()` was never called, so the device
   callback never existed. *The drift number is what exposed it* — without the diagnostic
   the app would have looked correct while being mute.
2. **Voice lost on hand-off.** Rendering remained silent with `peak 0.000` because the
   voice was added to the engine's mixer *before* that mixer was moved to the callback.
   Fixed by adding voices to the mixer that the callback actually owns.
3. **Peak measured the wrong block.** `peak` used `store` (last block only), which reads
   `0.000` as soon as the clip ends — masking a perfectly working tone. Now a running
   `fetch_max`.
4. **Unit confusion in the prototype (Phase 2 carry-over lesson):** sleep unit errors
   produced a 31-second "lateness" that looked like framework failure. Same class of bug;
   hence the insistence on independent, physical measurements (peak level, block count).

---

## 6. What is deliberately NOT here yet

| Missing | Reason |
|---|---|
| Decoding MP3/WAV into `AudioSource` | `symphonia` is wired as an optional feature; the file source lands with the waveform UI so the two share one decode pass |
| Waveform in the app UI | pyramid is implemented and tested (`audio::peak`), not yet rendered in the timeline |
| Sample-rate conversion between file and device | mixer assumes matching rates today; SRC is required before arbitrary media |
| Multi-track gain/mute UI | `Voice.gain` and `Track.muted` exist in the model; no control surface yet |
| Windows device backend | deferred by instruction |

None of these is claimed as complete.

---

## 7. Next

Priorities 1–6 are done. The remaining item in the current instruction was **7. Project**,
which was cut off mid-sentence — I will confirm what is wanted there rather than invent
scope (it could be project UI, project file workflow, or project/open-save UX).
