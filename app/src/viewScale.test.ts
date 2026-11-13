import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  MAX_PX_PER_FRAME, MAX_ROW_H, MIN_PX_PER_FRAME, MIN_ROW_H,
  clamp, posToPx, posToRowH, pxToPos, round2, rowHToPos,
} from './viewScale.ts';

// The two toolbar sliders only look like decoration. If the mapping is wrong the
// operator drags and the timeline does not move, or moves to a scale that hides
// the show — so the ends and the round trip are pinned here.

test('the horizontal slider spans the full zoom range', () => {
  assert.equal(round2(posToPx(0)), MIN_PX_PER_FRAME);
  assert.equal(round2(posToPx(100)), MAX_PX_PER_FRAME);
});

test('the horizontal slider is logarithmic, so mid travel is geometric mid', () => {
  const mid = posToPx(50);
  assert.ok(mid > 4 && mid < 9, `expected ~6.3 px/f, got ${mid}`);
  // geometric, not arithmetic: the arithmetic midpoint would be ~100 px/f
  assert.ok(mid < 20);
});

test('horizontal slider round-trips for any reachable scale', () => {
  for (const px of [0.2, 1, 4, 12, 50, 200]) {
    assert.ok(Math.abs(pxToPos(posToPx(pxToPos(px))) - pxToPos(px)) < 1e-9);
  }
});

test('the slider is clamped, never returning an unusable view', () => {
  assert.equal(round2(posToPx(-40)), MIN_PX_PER_FRAME);
  assert.equal(round2(posToPx(180)), MAX_PX_PER_FRAME);
  assert.equal(pxToPos(0.0001), 0);
  assert.equal(pxToPos(1e6), 100);
});

test('the vertical slider spans the full lane-height range', () => {
  assert.equal(posToRowH(0), MIN_ROW_H);
  assert.equal(posToRowH(100), MAX_ROW_H);
});

test('lane height round-trips to whole pixels', () => {
  for (const h of [14, 25, 40, 55, 72]) {
    assert.equal(posToRowH(rowHToPos(h)), h);
  }
});

test('a lane never collapses to nothing', () => {
  assert.equal(posToRowH(-100), MIN_ROW_H);
  assert.equal(rowHToPos(1), 0);
});

test('clamp keeps the ends', () => {
  assert.equal(clamp(5, 0, 10), 5);
  assert.equal(clamp(-5, 0, 10), 0);
  assert.equal(clamp(50, 0, 10), 10);
});
