# FINAL TECHNOLOGY DECISION

**Date:** 2026-11-11
**Gate:** PHASE 0 (reverse engineering) + PHASE 1 (technology study) + PHASE 2 (prototypes/benchmarks) — all complete.
**Evidence:** `docs/PHASE0-REVERSE-ENGINEERING-v2.md`, `docs/CROSS-PLATFORM-TECHNOLOGY-STUDY.md`, `docs/PHASE2-PROTOTYPE-BENCHMARKS.md`, `docs/MEASURED-RESULTS.md`, `evidence/`.

---

## 1. Decision

> **Rust core (single, OS-agnostic) + Tauri 2 shell + a canvas-rendered timeline in the webview.**

Concretely:

| Layer | Choice |
|---|---|
| **Core engine** | **Rust**, one crate, no UI dependency: clock, scheduler, audio, MIDI, OSC, timecode, persistence, diagnostics |
| **App shell** | **Tauri 2** (wraps WKWebView on macOS, WebView2 on Windows) — same shape as the reference, but with a *correct* timing architecture |
| **UI** | React/TS for panels and lists; **`<canvas>` for the timeline and waveform** (never DOM-per-cue) |
| **Clock** | Rust monotonic rational clock (`(num, den)`, exact at 30000/1001) |
| **Scheduler** | Rust; bounded-chunk sleep + spin (see §4) |
| **Audio** | Rust `cpal` output + `symphonia` decode; sample-accurate scheduling against the master clock; **pyramid only, PCM dropped** |
| **MIDI** | Rust `midir` (CoreMIDI / WinMM) |
| **OSC** | Rust `std::net::UdpSocket` + `rosc` |
| **Persistence** | Rust; package directory + manifest + content-addressed media |

**Why this stack won — in one line:** it is the only candidate that (a) provably meets every quantitative gate on this host, (b) satisfies the hard macOS **and** Windows requirement that eliminated Swift, and (c) keeps the entire timing path out of the UI layer — which is exactly the property the brief ranks above all others.

---

## 2. The decision is evidence-driven, not preference-driven

Each gate and its measured outcome:

| Gate | Threshold | Measured | Source |
|---|---|---|---|
| Timeline FPS at 10,000 cues | ≥ 55 fps | **60.3 fps** (draw 0.07 ms) | `proto-a-timeline.json` |
| Timeline at 50,000 cues | survive | **61.0 fps**, worst frame 17.7 ms | `proto-a-worstcase.json` |
| Waveform re-decode on zoom | 0 | **0** | `proto-b-wave.txt` |
| Waveform query cost | < 16 ms | **0.006 ms** p50 | `proto-b-wave.txt` |
| Clock drift, 60 min | < 1 frame | **0.000 frames / 108,000** | `proto-c-clock.txt` |
| OSC drops at 5,000 events | 0 | **0** (every scenario, 3 runs) | `proto-d-osc.txt` |
| OSC p99 at frame spacing | < 5 ms | **0.20–2.00 ms** | `proto-d-osc.txt` |
| Audio callback stalls | 0 | **0**, 512-frame callbacks, +51 ppm | `proto-e-audio.txt` |
| One clock across subsystems | exact | OSC/UI frame identity **true** | `proto-f-sync.txt` |
| macOS + Windows | both required | Tauri supports both; **Swift cannot** | study §3.6 |

No gate was waived. Nothing was "assumed suitable".

---

## 3. Technologies rejected, and on what grounds

| Technology | Outcome | Grounds (evidence, not taste) |
|---|---|---|
| **Swift / SwiftUI / AppKit** | **Rejected — hard requirement** | macOS-only. Cannot ship on Windows at all. (This was the prior Phase 0 report's recommendation and is the reason that report was superseded.) |
| **Electron + native addon** | Rejected | Same architecture shape as Tauri with a much larger runtime and a slower IPC path; no capability Tauri lacks. |
| **Flutter desktop** | Not selected | Pro-audio/MIDI/OSC arrive only through FFI plugins whose maturity is the weakest of the shortlist; a reliability-first show controller should not depend there. Also **unbenchmarked here** (not installed) — so it is not "disproven", it is *unproven and unnecessary*. |
| **Avalonia + .NET** | Not selected | Credible UI, but the audio path is Windows-centric (NAudio/WASAPI) and managed-GC-in-real-time is a reliability liability for the highest-weighted criterion. **Unbenchmarked here.** |
| **Qt 6** | Not selected | Technically capable, but licensing + C++ memory-safety burden + binary size are the worst fit for a small team shipping a safety-critical controller. **Unbenchmarked here.** |
| **Rust native UI (egui/iced)** | **Runner-up, not selected** | Same (best-in-class) core; rejected on *product* grounds: accessibility, native text input, and multi-window polish are materially weaker, and the brief ranks UI last but does not rank it zero. Recorded as the fallback if the webview ever fails a gate. |

**Honest limitation:** Avalonia, Flutter and Qt were not benchmarked on this host, so their rejection rests on architectural grounds and the absence of a proven advantage — not on a measured loss. If a future constraint invalidates Tauri (e.g. WebView2 unavailability on a target fleet), **Avalonia is the first candidate to re-open**, and the same six prototypes would be ported to it.

---

## 4. The five implementation rules this phase produced

These are the transferable engineering findings, each traceable to a measurement:

1. **Never `sleep(remaining)` in the scheduler.** Sleep in ≤1 ms chunks, then sleep to within 200 µs, then spin. This took mean OSC lateness from **~6,500 µs → ~25 µs** (260×). *(Prototype D, D2.)*
2. **Ratios, not floats, for frame rates.** `30000/1001` as a rational gives exact 29.97; drift was **0** over 60 minutes at integer rates. *(Prototype C.)*
3. **The pyramid is the deliverable, not the PCM.** 10 min of stereo f32 is **105.8 MB**; the pyramid is **0.07 MB**. Decode → emit levels → **drop PCM**. *(Prototype B, finding 2.)*
4. **The audio callback must never own time.** 512-frame callbacks (10.67 ms) are for rendering only; they are slaved to the clock, never the reverse. *(Prototype E2.)*
5. **Canvas, never DOM-per-cue.** 50,000 cues at 61 fps is only possible because the timeline is a single canvas with binary-search culling. *(Prototype A.)*

---

## 5. Architecture this decision fixes

```
┌─────────────────────────── UI (webview) ───────────────────────────┐
│ Timeline canvas · Waveform canvas · Inspector · Transport · Panels  │
│  renders state, sends Intent — never owns time, never fires outputs │
└───────────────────────────────┬─────────────────────────────────────┘
                    Tauri IPC (commands + coalesced events)
┌───────────────────────────────▼─────────────────────────────────────┐
│ CORE (Rust, OS-agnostic, no UI types)                                │
│                                                                     │
│  PlaybackEngine ── ShowClock (monotonic, rational)                  │
│         │        └ CueScheduler (bounded-chunk sleep+spin, ledger)  │
│         │        └ OutputRouter (SAFE/LIVE gate — single choke point)│
│         ├── AudioEngine   (cpal out, symphonia decode, pyramid cache)│
│         ├── MidiEngine    (midir in/out, timestamped)               │
│         ├── OscEngine     (UDP in/out, non-blocking bind)           │
│         ├── TimecodeEngine(LTC in, internal TC out)                 │
│         ├── ProjectStore  (package, schemaVersion, migrations)      │
│         └── Diagnostics   (ring buffers, production mode)           │
└─────────────────────────────────────────────────────────────────────┘
        Platform adapters ONLY for: app lifecycle, menu, file dialogs,
        always-on-top, permissions, device enumeration, packaging
```

**Non-negotiables inherited from this phase:**
- One clock. UI, audio, MIDI, OSC, timecode all read it. No subsystem keeps its own timer.
- No auto-output on project open. SAFE is the default.
- No blocking modal at launch for a background subsystem (the reference's OSC-bind defect).
- Audio is scheduled, never polled-and-reseeked (the reference's weakest subsystem).

---

## 6. What must still be proven (and cannot be proven here)

| Item | Why blocked | Where it must close |
|---|---|---|
| **MIDI latency / jitter / recording** | no MIDI hardware on this host | **Phase 8 gate** — first hardware test |
| **Windows behaviour of everything** | no Windows host or VM available | **Phase 13** — full platform matrix; every Windows row stays `UNVERIFIED` until then |
| **Audio-to-output sample alignment vs OSC** | Prototype F proved co-scheduling, not rendered-audio alignment | **Phase 10** with real playback + loopback capture |
| **WKWebView/WebView2 at DPR 2 with a real window** | headless DPR 1 harness | **Phase 5** in-app FPS instrumentation |
| **LTC chase behaviour** | no LTC source available | **Phase 11** |

**I will not mark any of these complete until they are measured.** The brief's rule stands: build → launch → test → benchmark → fix → regression → evidence → commit.

---

## 7. Phase 3 entry criteria — met

- [x] Phase 0 report with VERIFIED / INFERRED / UNKNOWN / ABSENT discipline, live workflow evidence, and four corrected prior claims
- [x] Phase 1 study of Tauri, Avalonia, Flutter, Rust-native, Qt (+ exclusions), with a pre-committed scoring rule
- [x] Phase 2 working prototypes for timeline, waveform, clock, OSC, audio; MIDI honestly `NOT MEASURED`
- [x] Benchmarks at 100/500/1,000/5,000/10,000 cues, and 1/5/30/60-minute clocks
- [x] **Decision made after the benchmarks, with the numbers attached**

**Next:** Phase 3 — production core architecture (`FramePosition`, `ShowClock`, `CueScheduler`, `OutputRouter`, project schema v1) with unit tests for frame/timecode conversion including 29.97 and drop-frame detection.
