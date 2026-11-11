# PRIORITIES 6 – 7 – 8 — AUDIO SYNC · PROJECT DATA MODEL · AUTOMATED TESTS

**Date:** 2026-11-11 · **Platform:** macOS 15.8.1, Apple M1 Max arm64
**Stack unchanged:** Rust core (`crates/showcore`) + Tauri 2 + React/canvas timeline.
**Evidence:** `evidence/priority678-suite.txt`, `evidence/priority7-media-waveform.txt`, `evidence/phase6-*.txt`.

---

## 1. Status against the stated priorities

| # | Priority | State | Evidence |
|---|---|---|---|
| 1 | Core architecture | **done** | Phase 3 report, 111 tests |
| 2 | Rational frame rate | **done** | `Rate{num,den}`; 30000/1001 exact |
| 3 | 29.97 drop-frame | **done** | 107,892-frame round-trip test |
| 4 | Master playback clock | **done** | 60-min run, 0 drift |
| 5 | Cue scheduler | **done** | 1,000 cues × exactly-once test |
| 6 | **Audio synchronization** | **done** | **0.08 frames (2.7 ms)**, 0 resyncs |
| 7 | **Project data model** | **done** | package + media library + SHA-256 + pyramid cache |
| 8 | **Automated tests** | **done** | **111 tests**, all green |

Every item was built, launched, and measured on this Mac. Nothing is marked PASS because it compiled.

---

## 2. Priority 6 — audio synchronisation (measured)

| Metric | Value |
|---|---|
| Audio position vs master clock, 6.4 s of rendering | **max 0.08 frames = 2.7 ms** |
| Re-seeks during steady playback | **0** |
| Late render blocks | **0** |
| Real device (MacBook Pro Speakers) tracking the clock | **0.30 frames** |
| Real device output peak | **0.500** (matches the 0.5-amplitude tone) |
| Device blocks rendered | 281 (standalone) / **1,429** (in the running app) |

### Why there is no drift at all
The mixer is a **pure function of show time**: `render_at(show_frame)` computes source
positions arithmetically each block. Nothing is integrated sample-by-sample, so there is
no accumulator that can drift. `resyncs` exists only to *detect* genuine discontinuities
and it remained **0**.

This is the deliberate improvement over the reference, which polls `HTMLAudioElement`
every 100 ms and **hard re-seeks** when the error exceeds 1.2 frames (audible on music).

### The device hazard, contained
Measured on this machine: `cpal` *enumeration* hangs indefinitely when a Bluetooth headset
is the default output, while opening the **default device** works fine. Rules now in code:

- never enumerate on the show thread; ask for the default directly;
- the `cpal::Stream` is `!Send`, so it lives on a dedicated `audio-device` thread
  (confirmed present via `sample` in the running app);
- the callback reads an atomic position (`AudioBridge`), `try_lock`s the shared mixer, and
  **never blocks** — contention degrades to one silent block, not a stalled show;
- a missing/broken device degrades to **silence**, never to a stopped transport.

---

## 3. Priority 7 — project data model

### The package

```
<show>.showproj/
├── project.json                          schemaVersion, stable key order
├── media/<sha256>.<ext>                  content-addressed, relative paths
├── cache/peaks/<sha256>.json             regenerable waveform pyramid
└── autosave/session.json                 crash mirror (never the user document)
```

Verified on disk from the running app:

```
media/a2d21f0e…5985.wav        2.5 MB
cache/peaks/a2d21f0e…5985.json 408 KB
```

The SHA-256 is computed by a dependency-free implementation in the core and is
**test-verified against the standard vectors** (`""` → `e3b0c442…`, `"abc"` → `ba7816bf…`).
Importing the same bytes twice is **deduplicated** (one copy, one cache entry).

### Model coverage (all serde round-trip tested)

`Project` · `Folder` (owns tracks *and* ordered cue list) · `Track` (video/audio, locked,
muted, gain) · `Clip` (cue or media, exactly one) · `Cue` (protocol, mode, address, args,
duration, colour) · `CueMode` (`trigger`/`hold`/`float`, UI labels Trigger/**Piano**/Float —
matching the reference exactly) · `OscArg` (`int`/`float`/`string`/**`bool`**) · `MediaRef`.

### Write policy

- **atomic save**: temp file → `fsync` → `rename`;
- **migration** from a v0-shaped document (top-level `tracks` → active folder);
- **future documents refused** (`SchemaTooNew`), never silently downgraded;
- **unknown fields preserved verbatim** so an older build cannot destroy a newer file;
- `validate()` rejects dangling cue/clip/media refs, a missing active folder, and
  drop-frame at a rate that cannot use it.

---

## 4. Priority 8 — automated tests

**111 tests, all passing** (`cargo test --release`), distributed as:

| Area | Count | What it pins down |
|---|---:|---|
| `time` | 12 | rates, nominal rate, DF allow-list, **107,892-frame DF round-trip**, parse/validate |
| `clock` | 10 | play/pause/seek/stop/epoch, pause does not accumulate, nudge = seconds×fps |
| `router` | 5 | SAFE drops even when enabled; LIVE needs an explicit destination |
| `model` | 20 | defaults match the reference, serialisation, dangling-ref validation |
| `persist` | 8 | atomic save, v0 migration, future-schema refusal, autosave |
| `scheduler` | 12 | **exactly-once per epoch**, late catch-up, hold release, 1,000-cue run |
| `engine` | 11 | SAFE/LIVE wiring, seek re-fire, threaded delivery, audio integration |
| `audio::source` | 3 | determinism, bounded amplitude, clamping |
| `audio::mixer` | 8 | start frame, legal range, contiguity, resync counting, mono→stereo |
| `audio::peak` | 7 | empty input, level ordering, **pyramid ≪ PCM**, zoom-invariant peaks |
| `audio::bridge` | 4 | position publish, silence when stopped, stale detection, cross-thread |
| `audio::decode` | 5 | missing file, WAV, MP3, seek, full-file read |
| `media` | 6 | SHA-256 vectors, import, dedup, cache round-trip, resolve, IO error |

Plus non-unit harnesses that assert at runtime: `audio_sync` (0 resyncs, < 1 frame),
`audio_device` (device blocks > 0, peak > 0), `e2e_osc` (SAFE silent, LIVE 1:1 datagrams).

---

## 5. End-to-end proof in the running app

Driven entirely through the accessibility tree (no internal shortcuts):

| Step | Observed |
|---|---|
| Click **+ Add audio** | native open panel appears |
| Choose `testmedia/tone-30s.wav` | `imported tone-30s.wav (30.0s)` |
| Click **+A1** | `placed clip-1 (4096 peak bins)` |
| Click **▶** | state `PLAYING`, timecode advances |
| Audio panel | **`MacBook Pro Speakers · blocks 1429 · voices 1`** |

That last line is the whole chain in one string: a real device opened, a real file
decoded, a voice registered, and the callback running — while the master clock drives
the playhead.

---

## 6. Bugs found and fixed this round (all real)

1. **Symphonia without `pcm`** — WAV/AIFF silently "unsupported". Found by a test, not by
   reading docs.
2. **Backend attached but never started** — drift read `−89.5 frames`; the number exposed
   a mute app.
3. **Voice added to the wrong mixer** — `peak 0.000` with 258 blocks rendering.
4. **Peak measured only the last block** — read `0.000` the moment a clip ended, masking a
   working tone. Now a running `fetch_max`.
5. **`play()` never attached audio** — the stream existed only in the standalone harness.
6. **Clips placed as data, not as mixer voices** — added `SharedMixer` + `audio_add_clip`
   so a clip becomes audible without reopening the stream.
7. **Stale `dist/`** — the UI showed the old panel until the frontend was rebuilt; a
   reminder that Tauri bundles the built assets, not the source.

---

## 7. Explicitly not done

| Missing | Note |
|---|---|
| Waveform **drawn from peaks in the timeline** | peaks are queried (4096 bins) and passed to the canvas; visual verification by screenshot was not possible on this model (no image input) — the canvas code path is exercised but I will not claim the rendering "looks right" |
| Sample-rate conversion between file and device | mixer assumes matching rates; required before mixed-rate media |
| Per-track gain/mute UI | model fields exist, no controls |
| MIDI | no hardware on this host |
| Windows | deferred by instruction |
