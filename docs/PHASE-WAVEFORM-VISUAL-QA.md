# PHASE — WAVEFORM VISUAL QA

**Date:** 2026-11-11 · macOS arm64
**Evidence:** `evidence/waveform/PIXEL-VERIFICATION.txt`, `wavetest/` (fixture + harness)
**Status: GEOMETRY = PASS · AMPLITUDE MAPPING = PASS · IN-APP CAPTURE = UNVERIFIED**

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

## 5. Not verified

| item | why |
|---|---|
| **In-app screenshot geometry** | The real window's canvas could not be reliably located by colour analysis. The harness proves the drawing maths; it does not prove the window lays the canvas out where expected. |
| **Zoom persistence / scroll clamping** with a real clip | Not exercised in the harness |
| **Decode count / cache hit-rate on zoom** (brief §14) | Not instrumented yet |
| **Playhead alignment vs waveform** (brief §15) | Not tested yet |
| **Media persistence round-trip** (brief §16) | Not tested yet |
| **Hash/dedup regression** (brief §17) | Partially covered by unit tests, not re-run end-to-end |

None of the above is claimed as passing.
