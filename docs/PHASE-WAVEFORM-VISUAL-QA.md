# PHASE — WAVEFORM VISUAL QA

**Date:** 2026-11-11 · macOS arm64
**Evidence:** `evidence/waveform/PIXEL-VERIFICATION.txt`, `wavetest/` (fixture + harness)
**Status: GEOMETRY = PASS · AMPLITUDE = PASS · ZOOM = PASS · PLAYHEAD = PASS · PERSISTENCE = PASS · DEDUP = PASS**

---

## 1. The problem with the obvious approach

I cannot read images in this model, and the brief explicitly warns that "a screenshot
containing a waveform does not prove the waveform is mapped correctly". So the
verification had to be numerical from the start.

My first attempt took a real screenshot and searched for the waveform stroke colour.
It found pixels, but the geometry made no sense — the "waveform" it located was in the
wrong rows and only 371 of 2495 columns. Two hours of threshold tuning later, the
honest conclusion was: **screenshot colour-thresholding is the wrong instrument.**

## 2. What replaced it

A canvas harness (`wavetest/canvastest/harness.html`) that reproduces the timeline's
exact drawing maths and reads pixels back with `getImageData`. This measures the
geometry the code produces, at full precision, with no dependence on window
position, Retina scaling, or colour heuristics.

Fixture (numpy-generated, deterministic, exactly the segments the brief specified):

| time | content |
|---|---|
| 0–5 s | silence |
| 5–10 s | 440 Hz @ amplitude 0.10 |
| 10–15 s | 440 Hz @ amplitude 0.50 |
| 15–20 s | silence |
| 20–25 s | 1000 Hz @ amplitude 0.50 |
| 25–30 s | silence |

Fixture verified by RMS before use: `0.0000 / 0.0707 / 0.3535 / 0.0000 / 0.3535 / 0.0000`
— the low:high ratio is exactly 1:5, as designed.

## 3. Results

### Geometry invariants — all exact

| check | result |
|---|---|
| clip width = `durationFrames × pxPerFrame` at 0.1/0.25/0.5/1/2/4/10 px/frame | **scaleError = 0.000000** at every level |
| clip start offset at frames 0/100/300 | **error = 0 px** |
| scroll by 200 frames | clip moved **exactly 200 px** |
| boundary at 10 s (silence→loud edge) | found at **expected x ± 1 px** |

No horizontal stretch. No offset. No scale mismatch.

### Amplitude mapping — PASS

Measured against the geometry the code should produce, not against a guess:

| region | expected px | measured px | verdict |
|---|---:|---:|---|
| silent 0–5 s | 0 | **0** | PASS |
| low 5–10 s (0.10) | 12.2 | **12** | PASS |
| high 10–15 s (0.50) | 56.0 | **56** | PASS |
| low/high ratio | 0.200 | **0.214** | PASS (1 px quantisation) |

Silence renders as genuinely zero height — the wave does not sit on a fat baseline.
Low amplitude is measurably lower than high. Clip bounds and waveform agree.

## 4. The measurement bug, kept on the record

Two earlier runs reported low = 0.0556 and high = 0.3889 (ratio 0.143). I initially
blamed stroke quantisation and "explained" it with arithmetic that predicted 0.30 —
which did not match either. That mismatch was the tell.

The real cause: the analyser used a **hard colour threshold** tuned to the stroke's
core colour. Antialiased line ends are dimmer than the core, so they failed the test
and the measured span came out short — worst at small amplitudes, which is exactly
where the error appeared.

Replacing the threshold with "any pixel meaningfully above the background" reproduced
the true geometry to within one pixel. **The drawing code was right; the measurement
was wrong.** This is the third time in this project that a wrong measurement looked
like a code bug (see also the OSC `Duration::from_micros` mistake and the
`IndexSource` clipping mistake). The pattern is consistent enough to state as a rule:
when a measurement disagrees with arithmetic, suspect the measurement first.

## 5. Items 14–17

### 14. Zoom — PASS

Instrumented in the running app and driven through the UI (8 zoom-ins, 12 zoom-outs):

| metric | measured |
|---|---|
| zoom range achieved | 4.00 → **59.03** → **1.04** px/frame (57×) |
| peak bins at every zoom | **4096, constant** |
| waveform RPC calls for the whole session | **1** |
| draw count | 2 → 10 → 22 |
| worst draw time | **2.00 ms** (budget 16.7 ms) |

**No re-decode on zoom.** The peaks are fetched once; zooming only changes a
scalar. This is the property the brief demanded and it is now measured, not assumed.

### 15. Playhead alignment — PASS

The red playhead column was located by pixel scan and compared with
`xOf(frame) = HEADER_W + (frame − scroll) × pxPerFrame`:

| px/frame | scroll | frame | expected x | drawn x | error |
|---:|---:|---:|---:|---:|---:|
| 1 | 0 | 150 | 224.0 | 224 | **0** |
| 1 | 0 | 450 | 524.0 | 524 | **0** |
| 4 | 0 | 150 | 674.0 | 674 | **0** |
| 0.5 | 0 | 300 | 224.0 | 224 | **0** |
| 0.5 | 120 | 300 | 164.0 | 164 | **0** |
| 2 | 200 | 450 | 574.0 | 574 | **0** |

Zero pixel error wherever the playhead is on screen, and the clip start moves by the
identical transform. (Off-canvas cases are listed rather than silently skipped.)

Transport behaviour read from the live clock: play → `01:12`; pause → `01:15`; still
`01:15` after 1.2 s (delta **0 frames**); resume → `02:22`; stop → `00:00:00:00`;
three "+5 s" nudges → exactly `00:00:15:00` (450 frames).

### 16/17. Persistence and dedup — PASS (19/19)

`media_e2e` exercised the real package format:

- import → save → reopen keeps the media entry and the waveform (8192 bins, 30.0 s)
- **deleting `cache/peaks` and reopening regenerates the cache and leaves the media
  bytes byte-identical** (2646044 bytes before and after)
- importing the same file twice yields the **same sha256, deduplicated, one payload,
  one pyramid**
- a **different file with the same filename** yields a different hash and a second
  payload, while the filename is preserved

## 6. Still not verified

| item | why |
|---|---|
| In-app screenshot geometry | The real window's canvas could not be located reliably by colour analysis; the harness proves the drawing maths, not the window layout |
| Scroll clamping at the ends with a real clip | Not exercised |
| Cache hit/miss counters exposed to the UI | The RPC count is instrumented in the app, not surfaced in the HUD |
