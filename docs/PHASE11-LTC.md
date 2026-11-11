# PHASE 11 — LTC / TIMECODE INPUT

**Date:** 2026-11-11 · macOS arm64
**Status: DECODER = PASS (242/242 frames) · AUDIO CAPTURE = NOT STARTED · TRANSPORT CHASE = NOT STARTED**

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

## 4. What this does NOT prove

| claim | status |
|---|---|
| Decodes a **real** LTC stream from hardware | **UNVERIFIED** — only synthetic signals tested |
| Audio capture wired to the decoder | **not started** |
| Transport can chase incoming timecode | **not started** |
| Handles jitter, dropouts, partial frames from a real device | **UNVERIFIED** |
| Correct on a signal with DC offset or different amplitude | **UNVERIFIED** (gate is fixed at 0.02) |

The round trip uses one encoder written by the same author as the decoder. That is
weaker than an external reference: it proves the *implementation is self-consistent*,
not that it matches SMPTE 12M. The bit layout in §2.4 was checked against the standard,
which is the one place an external source was used.

## 5. Next

1. Wire a real audio input device to the decoder
2. Capture a real LTC signal (or a file produced by another tool) and decode it
3. Only then connect timecode to the transport (chase mode)
