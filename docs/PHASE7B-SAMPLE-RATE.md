# PRIORITY 9 — SAMPLE-RATE CONVERSION

**Date:** 2026-11-11 · macOS 15.8.1 arm64
**Evidence:** `evidence/priority9-suite.txt`, `evidence/priority9-src-real.txt`

---

## The bug, proven before it was fixed

The mixer's own comment claimed "the mixer resamples only if they differ", but the code
did `src_needed = frames` regardless of rate. A 44.1 kHz clip on a 48 kHz device was
therefore played **8.84% fast** — the classic wrong-pitch, wrong-speed failure.

Tests written first, and they failed with real numbers:

| Test | Before fix | Correct |
|---|---|---|
| 96 kHz source → 48 kHz device | **493 Hz** (one octave low) | 1000 Hz |
| 44.1 kHz source → 48 kHz device | **1087 Hz** (+8.7%) | 1000 Hz |

## The fix

Two mechanisms were fighting each other, and fixing only one did not help — which is why
the second test run still failed:

1. **No interpolation.** `frames` source frames were read per device frame. Fixed with a
   `step = src_rate / device_rate` resampler using linear interpolation, plus one frame
   of lookahead and a **carried fractional phase** so buffers chain without clicks.
2. **Conflicting cursor ownership.** The mixer re-seeked the source to an absolute frame
   on *every* block, while the resampler kept its own relative consumption. The seek won,
   so the source advanced by ~1 frame per second. Fixed by giving the resampler ownership
   of the read cursor and re-seeking only on a genuine discontinuity (seek/stall).

## Verification, two independent ways

| Check | Result |
|---|---|
| Automated tests | **117 pass** (5 new SRC tests, incl. duration-invariance across 22.05/44.1/48/96 kHz) |
| Cursor invariant | 1 s of device audio consumes **44,217.6** source frames (ideal 44,100 — 0.27%) |
| Rendered-WAV pitch, Rust (Goertzel) | **1007.5 Hz** (+0.8%) |
| Rendered-WAV pitch, Python (independent) | **1007.40 Hz** (+0.74%) |
| Broken baseline for comparison | 1088 Hz |
| Resyncs during the run | **0** |
| Running app, 44.1 k file, real device | `MacBook Pro Speakers · blocks 282 · voices 1` |

## A measurement failure worth recording

The first two "verification" runs reported **+3.6%** and I nearly concluded the resampler
was still broken. It was not:

- run 1 counted zero crossings over a window that included the ramp-in;
- run 2 replaced the estimator with Goertzel but still analysed the in-memory buffer.

The number only became trustworthy when I **wrote the exact bytes the device would
receive to a WAV and analysed that file with a separate tool**. The lesson is the same one
that produced the Phase 2 OSC result: measure the artefact you actually produce, not a
proxy you computed alongside it.

A related false alarm: one trace showed `source index = 1` after a second. That was a bad
test — the index source emitted values up to 44100, which the mixer legitimately clipped
to 1.0, so the assertion was measuring the clip, not the cursor. Asserting on
`src_cursor` instead made the invariant meaningful.

## Not done yet

- **Quality:** linear interpolation is correct in pitch but not transparent at high
  frequencies. For production, a windowed-sinc or polyphase resampler should replace it;
  linear is acceptable now because it fixes the 8.8% error and the cost is inaudible on
  tonal material, but it will be audible on bright content.
- No anti-alias filter on downsampling (96 kHz → 48 kHz aliases above 24 kHz).
