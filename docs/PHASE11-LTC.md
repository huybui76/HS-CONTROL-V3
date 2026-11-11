# PHASE 11 — LTC / TIMECODE INPUT

**Date:** 2026-11-11 · macOS arm64
**Status: DECODER = PASS · REAL-DEVICE CAPTURE = PASS (60/60 frames) · TRANSPORT CHASE = NOT STARTED**

---

## 1. Result

The decoder now works. Independent round trip, 9 sample-rate × frame-rate combinations:

| sample rate | rate | frames | decoded | result |
|---:|---|---:|---:|---|
| 44100 | 24 | 24 | 24 | PASS |
| 44100 | 25 | 25 | 25 | PASS |
| 44100 | 30 | 30 | 30 | PASS |
| 48000 | 23.976 | 24 | 24 | PASS |
| 48000 | 24 | 24 | 24 | PASS |
| 48000 | 25 | 25 | 25 | PASS |
| 48000 | 29.970 | 30 | 30 | PASS |
| 48000 | 30 | 30 | 30 | PASS |
| 96000 | 30 | 30 | 30 | PASS |

**242 frames encoded, 242 decoded.** Silence and random noise produce zero frames.

## 2. The four bugs that were hiding behind each other

Last round I reported "decoder drops mid-cell transitions" and stopped. That was the
first of **four** independent faults, each of which masked the next.

### 2.1 Encoder flipped once per cell instead of twice per 1-bit

Biphase-mark requires a transition at every cell boundary **and** an extra one at the
midpoint for a `1`. My encoder flipped once per cell, so a `1` ended on the opposite
level and the following boundary produced no transition — the edge stream showed
`delta = 30` where `10 + 20` belonged.

### 2.2 Decoder emitted one bit per interval

A `1` spans **two** intervals (half cell, then the rest of the cell). Emitting a bit for
each interval shifted the stream by one bit per `1`. The decoder now swallows the tail
interval of a `1`.

**These two faults cancelled**: the broken encoder produced no mid-transitions, so the
broken decoder's double-counting never triggered. Both had to be fixed before any frame
could decode. That is why single-sided debugging was futile.

### 2.3 Concatenated frames were not a continuous signal

`encode_frame` restarted the level at `+1` every call. Real LTC is one continuous
signal, so joining standalone frames inserted a spurious transition at every boundary.
Added `encode_sequence` which keeps the level continuous. The `consecutive_frames` test
had been asserting on an invalid signal.

### 2.4 The BCD tens field was read 4 bits wide

SMPTE 12M layout:

```
bits 0-3   frames units
bits 8-9   frames tens      <- two bits
bit  10    DROP FRAME flag  <- NOT part of the value
bit  11    colour frame
```

Reading the tens field as a 4-bit nibble pulled the drop-frame flag in as the tens
value, so a drop-frame frame decoded as `frames = 42`, failed the range check, and was
silently dropped. This is why **only** the drop-frame test failed while everything else
passed — the bug was invisible for non-drop timecode.

### 2.5 Bit clock must use the nominal rate

LTC always carries 80 bits per frame, so at 29.97 the bit rate is `30 × 80 = 2400 Hz`,
not `29.97 × 80`. Deriving the half-cell from `as_f64()` gave 10.01 samples instead of
10.0 — a 0.1 % error accumulating over 160 boundaries per frame.

## 3. Tests (9, all passing)

`decodes_a_single_frame_correctly` · `decodes_drop_frame_flag` ·
`consecutive_frames_all_decode` · `decodes_across_rates_and_sample_rates` ·
`tens_fields_do_not_swallow_the_drop_flag` · `silence_yields_nothing` ·
`noise_does_not_produce_frames` · `half_cell_matches_the_expected_duration` ·
`frame_to_total_frames_is_consistent`

Suite total: **193 passing, 0 failing, 0 ignored.**

## 4. Real-device capture — PASS

`ltc_loopback` renders LTC into an audio output and captures it back through an
input, so the signal passes through CoreAudio's format conversion and buffering.

```
output: Loopback Audio  48000 Hz 2 ch
input : Loopback Audio  48000 Hz 2 ch
signal: 60 frames, 00:00:10:00 .. 00:00:10:59, 2.00 s
captured 115200 samples (2.40 s with pre/post roll)
decoded  60 frames — every frame, in order
RESULT: PASS
```

`ltc_input::LtcState` provides the runtime surface: latest frame, a monotonic
sequence number, a live/stale flag, total and rejected counters, and a peak meter.
Three unit tests cover it with synthetic signals.

## 5. What this does NOT prove

| claim | status |
|---|---|
| Decodes LTC from an **external hardware generator** | **UNVERIFIED** — no LTC device on this host |
| Survives acoustic transmission / ground-loop noise / level mismatch | **UNVERIFIED** — Loopback is virtual, not acoustic |
| Transport can chase incoming timecode | **not started** |
| Handles dropouts and partial frames from a real device | **UNVERIFIED** |
| Correct with DC offset or a different amplitude | **UNVERIFIED** (gate is fixed at 0.02) |

The round trip uses one encoder written by the same author as the decoder. That is
weaker than an external reference: it proves the *implementation is self-consistent*,
not that it matches SMPTE 12M. The bit layout in §2.4 was checked against the standard,
which is the one place an external source was used.

## 6. Next

1. Connect incoming timecode to the transport (chase mode) — the actual Phase 11 goal
2. Test against an external LTC generator when hardware is available
3. Auto-detect which input channel carries LTC (currently folds to the loudest)
