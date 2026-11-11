# PHASE 11 — LTC / TIMECODE INPUT

**Date:** 2026-11-11 · macOS arm64
**Status: DECODER = IN PROGRESS, NOT WORKING · ENCODER = VERIFIED · INTEGRATION = NOT STARTED**

---

## 1. Why this is reported as incomplete

I built an LTC decoder and a matching test encoder. The encoder is correct — verified
by dumping the waveform per bit cell:

```
cell 0: ++++++++++++++++++++     bit 0  (one level, one boundary transition)
cell 1: --------------------     bit 0
cell 2: ++++++++++----------     bit 1  (two halves inverted, mid transition)
cell 3: --------------------     bit 0
```

The **decoder does not yet decode that signal**. It sees 80 transitions where the
signal contains 89 (80 cell boundaries + 9 mid-cell transitions from the nine 1-bits).

```
cells with mid-transition (ones) = 9
observed transitions = 80, expected = 89
frames decoded = []
errors = 5
```

**The decoder is dropping the half-cell transitions.** That is the whole bug, and it
is not fixed. I stopped rather than keep patching blindly.

## 2. What is actually implemented

| Piece | State |
|---|---|
| `ltc::encode_frame` — biphase-mark LTC generator | **VERIFIED** (waveform inspected per cell) |
| `ltc::LtcDecoder` — biphase decode + 80-bit assemble + sync word | **implemented, not decoding** |
| BCD field extraction, drop-frame bit, user bits | implemented (never reached) |
| Sliding sync-word search over all bit alignments | implemented |
| Adaptive half-cell PLL | implemented (suspect) |
| Audio capture → decoder wiring | **not started** |
| Transport driven by incoming LTC | **not started** |

## 3. Honest analysis of where it goes wrong

The transition classifier is:

```
ratio = delta / half_cell
bit = if ratio < 1.5 { 1 } else if ratio < 3.0 { 0 } else { lost }
```

With `cell = 20` samples and `half_cell` initialised to 10, a mid-cell transition gives
`delta ≈ 10` (ratio 1.0 → bit 1) and a boundary transition gives `delta ≈ 20`
(ratio 2.0 → bit 0). That arithmetic is right, so the failure must be that the
mid-cell transitions never reach the classifier at all — the count shows 80 crossings,
not 80 classified intervals. The likely cause is that consecutive samples on opposite
sides of a threshold-crossing are being coalesced somewhere, or the PLL update
(`half_cell += (delta - expected) * 0.002`) diverges during the first cells and pushes
subsequent classifications into the `ratio >= 3.0` "lost" branch (errors = 5 supports
this).

I have not proven which of the two it is.

## 4. What was learned and is worth keeping

- **A decoder must never be its own reference.** The first version's tests used an
  encoder that was itself wrong (it flipped at every boundary regardless of the bit),
  so both sides agreed on the wrong thing and the "round trip" passed nothing. Dumping
  the waveform per cell is what exposed it.
- **Two copies of an encoder drifted** between the module tests and the debug harness.
  Consolidated into one public `encode_frame`.
- **LTC needs an explicit bit-sync hunt.** Decoding biphase gives a bit stream with no
  frame boundary; only the 16-bit sync word at bits 64..80 establishes alignment, so the
  caller must search all offsets rather than assume the first 80 bits are a frame.

## 5. Not done

- Decoding any real LTC signal
- Audio input capture
- Using incoming timecode to drive or chase the transport
- GUI for LTC source selection
- Verification against a real LTC generator or a file from another tool

The objective's Phase 11 remains open.
