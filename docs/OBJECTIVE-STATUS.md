# OBJECTIVE STATUS — round 37 of 40

**Date:** 2026-11-11 · macOS 15.8.1 · Apple M1 Max · arm64

---

## 1. What the objective asked for

> A brand-new show-control application, macOS-first (Apple Silicon), Rust core +
> Tauri 2 + canvas timeline, with the core independent of the UI and free of macOS
> APIs so Windows can be ported later. Windows is DEFERRED: no VM, CI, build,
> installer or Windows test. Priorities: core architecture, rational frame rate,
> 29.97 drop-frame, master playback clock, cue scheduler, then audio
> synchronisation, then project. Every step must build + run + test + keep evidence.

## 2. Priority-by-priority status

| # | Priority | Status | Evidence |
|---|---|---|---|
| — | Core independent of UI and platform | **PASS** | `crates/showcore` has no tauri/AppKit/CoreAudio imports; audio goes through cpal |
| 1 | Rational frame rate | **PASS** | `CLOCK-VERIFY.txt` — 8 rates exact to 1e-12 |
| 2 | 29.97 drop-frame | **PASS** | `LTC-ROUNDTRIP.txt` 242/242; `FRAME-RATE.txt` shows `01:00;02` and the DF badge |
| 3 | Master playback clock | **PASS** | `CLOCK-VERIFY.txt` — 17 non-circular checks |
| 4 | Cue scheduler | **PASS** | `CUE-OSC-E2E.txt` (SAFE emits nothing, LIVE fires), `PERF-10K-CORE.txt` 16.2 µs/tick |
| 5 | Audio synchronisation | **PASS with caveat** | `AUDIO-SYNC.txt` max 0.16 frame; `AUDIO-XRUN.txt`, `AUDIO-LOAD.txt`, `AUDIO-MULTI.txt`, `AUDIO-RT.txt`, `AUDIO-DEADLINE.txt` |
| 6 | Project | **PASS** | `PROJECT-FIDELITY.txt` byte-identical round trip; `PROJECT-SWITCHING.txt` |

## 3. Beyond the stated priorities (built because they blocked real use)

- Cue editor / inspector, with validation
- Undo/redo with 900 ms coalescing
- Mini show-control window sharing the single engine clock
- LTC input: decoder, capture thread, chase (hold/slew/jump), persisted config
- Media library with content-addressed storage, dedup, waveform cache
- Frame-rate selector with drop-frame
- Release `.app` + `.dmg`

## 4. Automated checks — `tools/check.sh`

```
core test suite            216 passed
revision + engine audit    all mutating commands notify the UI and refresh the engine
UI wiring audit            every command is exposed and called
rust build (app)           ok
frontend unit tests        11 passed
typescript (app)           no type errors
typescript (tests)         no type errors
```

Three of those are *guards I wrote because the same bug kept recurring*, and each
was proved to fail before being trusted:
- `audit_revision.py` — a command that mutates without notifying the UI
- `audit_ui_wiring.py` — a command nothing calls
- callback-work underrun detection — proved with an injected 40 ms stall

## 5. Honest list of what is NOT proven

| Claim | Status | Why |
|---|---|---|
| Windows build | **DEFERRED** | By instruction. No CI, VM or installer was created. |
| Decoding LTC from an external hardware generator | **UNVERIFIED** | No LTC device on this host. Only synthetic signals and Loopback Audio. |
| Audio on real hardware | **UNVERIFIED** | Loopback Audio is a virtual device. Real driver timing may differ. |
| A 1-hour show | **UNVERIFIED** | Longest run is 12 s. All drift claims are rate-based, not endurance-based. |
| Audio + WebKit render together | **UNVERIFIED** | `audio_load` includes scheduler, LTC and OSC threads but not the app's WebKit render. |
| In-app gesture measurement (scroll/zoom FPS) | **UNVERIFIED** | Synthetic events cannot drive those gestures reliably. |
| MIDI | **NOT STARTED** | No MIDI hardware on this host. |
| Packaging/signing for distribution | **PARTIAL** | `.app` and `.dmg` build and launch; no signing, notarisation or installer. |
| Undo/redo in the release bundle | **PASS** | `RELEASE-UNDO-HOLD.txt` 3→4→5→4→3→4 |
| Hold cues in the release bundle | **PASS** | `RELEASE-UNDO-HOLD.txt` held 1 during, 0 after stop |
| SAFE gates output in the release bundle | **PASS** | `RELEASE-OSC-CHAIN.txt` counter frozen in SAFE |
| Hold release on pause / seek | **PASS** | `HOLD-RELEASE.txt` — two real bugs fixed |

## 6. Bugs found in my own work (recorded so the pattern is visible)

Several rounds were lost to faults in *measurement* rather than in the product:

- a clock "drift" test that compared the clock against itself (0.0 ppm, meaningless)
- a "no mid-cell transitions" conclusion that was one of four stacked bugs
- a gap detector blind to stalls inside the callback
- a guard that checked a call site instead of the implementation
- `window.confirm` silently auto-confirming in a Tauri webview

Each is documented in the corresponding evidence file. The recurring lesson:
**a measurement must be shown capable of failing before a pass means anything.**

## 7. Where the work stands

The objective's seven priorities are implemented, tested and evidenced on macOS
arm64. The application builds, launches, plays, fires cues to OSC, decodes LTC,
chases timecode, mixes audio without dropouts under load, and round-trips its show
file byte-for-byte.

It is **not** a finished product: no MIDI, no signing, no long-run endurance test,
and no verification against real LTC or real audio hardware. Calling it
"production ready" would be false.
