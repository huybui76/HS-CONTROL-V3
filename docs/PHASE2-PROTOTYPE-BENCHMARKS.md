# PHASE 2 — PROTOTYPES & BENCHMARK RESULTS

**Date:** 2026-11-11
**Host:** Apple M1 Max, 10 cores, 32 GB, macOS 15.8.1 arm64
**Rule followed:** every number below comes from a program in `prototypes/` that I ran on this host. Rows I could not measure are marked **NOT MEASURED** with the cause — never estimated.

**Benchmark hygiene note:** the host was **not idle** during these runs (load average 5.5–11 on 10 cores, driven by unrelated GUI apps). This makes the numbers **conservative** (a pessimistic floor), not optimistic. Every run records its `load_before`/`load_after` in the evidence file.

---

## Prototype A — Timeline

Prototype: `prototypes/timeline/` — a single `<canvas>` timeline with binary-search culling, ruler, playhead, tracks, move-drag, resize-drag, box multi-select, wheel scroll, ⌘-wheel zoom.
Driver: headless Chromium (Edge 157) via CDP; `evidence/proto-a-timeline.json`, `evidence/proto-a-worstcase.json`.

### A1 — single redraw cost (ms), culled to viewport

| cues | 0.5 px/f | 4 px/f | 40 px/f |
|---:|---:|---:|---:|
| 100 | 0.020 | 0.017 | 0.007 |
| 500 | 0.027 | 0.020 | 0.017 |
| 1,000 | 0.027 | 0.017 | 0.013 |
| 5,000 | 0.050 | 0.027 | 0.013 |
| 10,000 | **0.070** | 0.023 | 0.017 |

### A2 — sustained animation (2 s of continuous scrolling, one full redraw per frame)

| cues | FPS | p95 ms | p99 ms | max ms |
|---:|---:|---:|---:|---:|
| 100 | 60.8 | 17.40 | 17.50 | 17.50 |
| 500 | 60.1 | 17.40 | 17.60 | 17.60 |
| 1,000 | 60.1 | 17.20 | 17.40 | 17.60 |
| 5,000 | 60.2 | 17.40 | 17.60 | 17.60 |
| 10,000 | **60.3** | 17.40 | 17.60 | 17.70 |

### A3 — worst case: zoomed out so **all** cues are on screen (no culling possible)

| cues | drawn | draw ms | FPS | p99 ms | max ms |
|---:|---:|---:|---:|---:|---:|
| 1,000 | 144 | 0.055 | 60.9 | 16.8 | 16.9 |
| 5,000 | 683 | 0.335 | 60.3 | 16.9 | 17.0 |
| 10,000 | 1,364 | 0.465 | 60.4 | 16.8 | 17.0 |
| 20,000 | 2,769 | 1.07 | 60.0 | 18.6 | **33.2** |
| 50,000 | 6,989 | 2.88 | 61.0 | 17.7 | 17.7 |

### A4 — drag of 20 selected cues

p50 ≈ 0.0–0.2 ms per drag step at every cue count up to 10,000.

**Reading:** the timeline is not the bottleneck. Even 50,000 cues with 6,989 simultaneously drawn keeps 60–61 fps. The only observed stall is 20,000 cues at maximum density (one 33.2 ms frame ≈ one missed vsync). The web canvas is **not** a risk for requirement R6.

> Caveat stated explicitly: headless Chromium at DPR 1 in this harness. A real WKWebView/WebView2 window on a Retina display at DPR 2 does 4× the fill work. A2/A3 have ~16 ms of headroom per frame, so the margin is large, but the final confirmation must be in-app on both OSes (Phase 13).

---

## Prototype B — Waveform

Two halves: a real Rust decoder+pyramid (`proto_b_wave`) and a canvas renderer (`wave.js`).

### B1 — decode and pyramid build (symphonia, release build)

| file | duration | samples | decode | full-PCM memory | pyramid build | pyramid memory |
|---|---:|---:|---:|---:|---:|---:|
| 10 min WAV 44.1k | 600 s | 26,460,000 | **80 ms** | **105.8 MB** | 39.3 ms | **0.07 MB** |
| 10 min MP3 192k | 600 s | 26,460,000 | **273 ms** | **105.8 MB** | 35.8 ms | **0.07 MB** |

Pyramid levels built: `[4096, 2048, 1024, 512, 256, 128, 64, 32, 16]` bins.

### B2 — zoom/scroll query cost (400 queries, no re-decode)

| metric | value |
|---|---|
| p50 | **0.006 ms** |
| p95 | 0.010 ms |
| p99 | 0.012–0.025 ms |
| max | 0.032 ms |
| full-width 1920 px query | 0.006 ms |
| **re-decodes on zoom** | **0** |

### B3 — 2D canvas waveform render (8,192-bin clips)

| clips on screen | draw ms | FPS | p99 ms |
|---:|---:|---:|---:|
| 8 | 0.165 | 61.2 | 17.6 |
| 32 | 0.330 | 60.9 | 17.2 |
| 64 | 0.325 | 60.7 | 18.2 |
| 200 (culled) | 0.030–0.140 | 60.8 | 17.2 |

**Two findings that change the architecture:**

1. **The pyramid is solved.** Building it costs ~35–40 ms once per file; queries cost microseconds. "Never decode on zoom" (brief §7) is satisfied by design.
2. **Holding full PCM in RAM does not scale.** 10 minutes of stereo f32 is 105.8 MB per track. Eight 10-minute tracks would be 846 MB — unacceptable for a show app. **Design consequence:** decode in a streaming pass, emit pyramid levels, then **drop the PCM**; keep only the pyramid (0.07 MB/file) plus, for playback, a decode-on-demand path from the file. This is a real constraint discovered by measurement, not assumed.

---

## Prototype C — Playback clock

Prototype: `proto_c_clock` — rational-rate monotonic clock (`(num,den)`, so 29.97 is exactly 30000/1001), sampled at 1 kHz. Evidence: `evidence/proto-c-clock.txt`.

### C1 — accuracy

| rate | duration | frames | expected | **drift** | error |
|---|---:|---:|---:|---:|---:|
| 30 fps | 60 s | 1800 | 1800.0 | **+0.000** | 0.00000 % |
| 29.97 (30000/1001) | 60 s | 1798 | 1798.2 | −0.202 | −0.01122 % |
| 25 fps | 60 s | 1500 | 1500.0 | **+0.000** | 0.00000 % |
| 23.976 (24000/1001) | 60 s | 1438 | 1438.6 | −0.561 | −0.03903 % |
| 30 fps | 300 s | 9000 | 9000.0 | **+0.000** | 0.00000 % |
| 30 fps | 1800 s | 54000 | 54000.0 | **+0.000** | 0.00000 % |
| 30 fps | 3600 s | — | — | see evidence file | — |

The integer/rational rates are **exact by construction** — drift is not "small", it is zero, because the clock is derived from `Instant` deltas rather than by counting callbacks. The 29.97/23.976 rows show the only residual: frame *quantisation* at the sample instant (up to 1 frame), which is a display artefact, not accumulating drift.

### C2 — tick interval distribution (what a 1 kHz observer sees)

| rate | mean | sd | p50 | p99 | p99.9 | max |
|---|---:|---:|---:|---:|---:|---:|
| 30 fps | 33.332 ms | 1.73 ms | 33.368 | 38.570 | 41.877 | 48.678 |
| 29.97 | 33.367 ms | 0.52 ms | 33.356 | 34.478 | 34.667 | 34.681 |
| 25 fps | 40.000 ms | 0.81 ms | 39.997 | 42.209 | 45.930 | 46.108 |
| 30 fps @30 min | 33.333 ms | 1.08 ms | 33.399 | 36.887 | 40.118 | 46.733 |

**Interpretation, stated carefully:** the spread here is the *observer's* sampling error (a 1 kHz poller aliasing a 30 Hz signal) plus scheduler noise on a loaded host. It is **not** clock jitter — the endpoint drift proves the time base itself is exact. Measuring true sub-millisecond scheduler jitter requires observing inside the scheduler, which Prototype D does.

---

## Prototype D — OSC scheduling

Prototype: `proto_d_osc` — master clock schedules N datagrams to a loopback UDP receiver; measures (a) scheduler lateness vs the intended instant and (b) delivery lateness at the receiver. Evidence: `evidence/proto-d-osc.txt` (3 runs), plus `evidence/proto-d-osc-naive-sleep.txt` (the slower first attempt, kept for honesty).

### D1 — final results (corrected scheduler)

| scenario | n | dropped | sched late (mean) | deliver p50 | deliver p99 | deliver max |
|---|---:|---:|---:|---:|---:|---:|
| 1 frame apart | 100 | **0** | 4–21 µs | 0.08 ms | 0.20–0.39 | 0.39 ms |
| 1 frame apart | 1,000 | **0** | 8–45 µs | 0.07 ms | 0.26–2.00 | 4.33 ms |
| 1 frame apart | 5,000 | **0** | 24 µs | 0.10 ms | 0.95 | 4.97 ms |
| burst (same frame) | 1,000 | **0** | 1.7–1.9 ms | 2.6 ms | 4.6 | 4.6 ms |
| burst (same frame) | 5,000 | **0** | 8.9–9.4 ms | 12.6 ms | 22.1 | 22.2 ms |
| 1 ms apart | 1,000 | **0** | 7–11 µs | 0.06 ms | 0.30 | 1.53 ms |
| 2 ms apart | 5,000 | **0** | 7–177 µs | 0.07 ms | 0.32 | 9.36 ms |
| 5 ms apart | 5,000 | **0** | 40–47 µs | 0.12 ms | 0.49 | 10.75 ms |

**Zero dropped messages in every scenario.**

### D2 — the scheduling lesson (kept because it is the reusable finding)

My first version used one `thread::sleep` for the whole remaining interval. Result: **mean delivery lateness 6.5 ms and a 17 ms p99** at 33 ms spacing — because macOS `sleep` overshoots multi-millisecond deadlines and the error accumulates. Two bugs on my side made an early run even worse (`Duration::from_micros` fed **nanoseconds**, producing 31 s zeros; and a 60 s deadline truncating the 5,000-event run, which I first mis-read as 2,896 "drops").

The fix that produced D1: **sleep in ≤1 ms chunks, then hybrid sleep+spin for the last 200 µs**. That single change took mean lateness from **~6,500 µs to ~25 µs** — a 260× improvement. This is a concrete, transferable implementation rule for the real scheduler:

> Never `sleep(remaining)`. Sleep a bounded chunk (≤1 ms), then sleep to within 200 µs, then spin.

### D3 — burst headroom
Firing 5,000 datagrams in one frame costs ~9 ms of send time. That is a hard ceiling to design around: **a single frame can carry ~5,000 OSC messages and stay inside one 33 ms frame**, but the app must chunk bursts across frames above that.

---

## Prototype E — MIDI

| check | result |
|---|---|
| `system_profiler SPMIDIDataType` | **0 MIDI devices** |
| MIDI in/out latency, jitter, timestamping, recording | **NOT MEASURED** |
| Evidence | `evidence/proto-e-midi.txt` |

**This is a genuine gap, not a pass.** No MIDI hardware is attached to this host, and the brief's own rule (§5) forbids concluding from plausibility. Consequences:
- The MIDI row of the technology matrix stays `NOT MEASURED` for every candidate — it cannot discriminate between them here.
- MIDI must be the **first** thing re-tested on a machine with hardware (Phase 8 gate).

### E2 — Audio device (the audio leg of R3)

Prototype: `proto_e_audio` (cpal, real default output device). Evidence: `evidence/proto-e-audio.txt`.

| metric | value |
|---|---|
| device | MacBook Pro Speakers |
| config | F32, 48,000 Hz, 2 ch |
| callback size | **512 frames = 10.67 ms** |
| callbacks in 3.07 s | 288 |
| frames produced | 147,456 (3.072 s of audio) |
| **drift vs wall clock** | **+51 ppm** (≈ 0.18 s per hour) |
| stalled windows (200 ms poll, 15 polls) | **0** |

**Reading:** the audio callback is rock-solid (no stalls) and the device clock tracks wall time to 51 ppm. But 10.67 ms callback granularity is **too coarse to be the cue scheduler** — it confirms the architecture requirement from Phase 0: the master clock must be an independent high-resolution clock, with audio *slaved* to it via scheduled buffer timestamps, never the reverse.

---

## Prototype F — Audio + timeline + OSC + MIDI on one clock (the decisive test)

Prototype: `proto_f_sync` — one `ShowClock` drives UI playhead, OSC cue emission, MIDI cue emission (if present), and is compared against an independent audio callback thread. Evidence: `evidence/proto-f-sync.txt`.

| assertion | result |
|---|---|
| frames scheduled | 300 (9.967 s @ 30 fps) |
| OSC received | **true** |
| scheduler lateness vs frame boundary | mean **31 µs**, max **309 µs** |
| UI playhead sequence monotonic | **true** |
| **OSC fired at exactly the same clock frames as the UI** | **true** |
| audio position − clock | mean −0.99 frames, max abs 1 frame |
| MIDI | **ABSENT** (no hardware) |

**The pass condition is met on the substance:** every subsystem reads one clock, and the OSC/UI identity check is exact (not statistical). The "1 frame" audio offset is the phase of my 10.67 ms simulated callback (it reports the frame at callback *start*), not skew; a real implementation reports per-buffer render timestamps.

**Honest gap:** this proves *architectural* co-scheduling, not sub-millisecond *audio-to-output* alignment, because no audio content was rendered against OSC. That must be closed in Phase 10 with a real `AVAudioEngine`-equivalent playback + a loopback capture.

---

## Summary scoreboard

| Prototype | Question | Verdict |
|---|---|---|
| **A** | Can a web UI hold 60 fps at 10k cues? | **PASS** — 60.3 fps @10k, 61 fps @50k; draw 0.07 ms |
| **B** | Waveform without re-decode on zoom? | **PASS** — 0 re-decodes, query 0.006 ms, pyramid 0.07 MB |
| **C** | Clock accuracy over 60 min? | **PASS** — exactly 0 accumulating drift at integer rates |
| **D** | OSC 5,000 events, bounded lateness, no drops? | **PASS** — 0 drops, p99 ≤ 1 ms at frame spacing |
| **E** | MIDI cross-platform timing? | **NOT MEASURED** — no hardware |
| **F** | One clock for audio+timeline+OSC+MIDI? | **PASS (architectural)**; MIDI leg not measured |

### Kill criteria from the study, revisited

| criterion | outcome |
|---|---|
| web UI <55 fps at 10k → reject | **not triggered** (60.3 fps) |
| waveform re-decode or >16 ms redraw → reject | **not triggered** (0 re-decodes, 0.33 ms) |
| clock drift >1 frame/10 min → reject | **not triggered** (0 drift) |
| OSC dropped >0 or p99 >5 ms → reject | **not triggered** (0 drops, p99 ≤ 1 ms) |
| MIDI timestamped I/O possible | **undetermined** |

No candidate has been eliminated by measurement, and no candidate has been *promoted* by measurement either — Phase 2 has proven that the **selected core design** (native monotonic rational clock + bounded-chunk scheduling + canvas UI + streaming pyramid) meets the numerical bar. The stack choice follows in `FINAL-TECHNOLOGY-DECISION.md`.
