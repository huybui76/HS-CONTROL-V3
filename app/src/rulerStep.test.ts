import { test } from 'node:test';
import assert from 'node:assert/strict';
import { labelStepSeconds, minorEvery, LABEL_STEPS, MIN_LABEL_PX } from './rulerStep.ts';

test('a short span in a wide ruler keeps one-second labels', () => {
  // 700 px over 10 s: 70 px per second, exactly the minimum.
  assert.equal(labelStepSeconds(700, 10), 1);
});

test('a crowded ruler steps up instead of overlapping', () => {
  // 700 px over 60 s: one second would be 11 px apart.
  const step = labelStepSeconds(700, 60);
  assert.ok((700 * step) / 60 >= MIN_LABEL_PX, `step ${step} still too tight`);
  assert.equal(step, 10);
});

test('a very long span reaches the largest step', () => {
  assert.equal(labelStepSeconds(300, 3600), 600);
});

test('every returned step is one of the known steps', () => {
  for (const w of [120, 400, 900, 2400]) {
    for (const s of [1, 10, 30, 120, 600, 3600]) {
      assert.ok((LABEL_STEPS as readonly number[]).includes(labelStepSeconds(w, s)));
    }
  }
});

test('degenerate sizes fall back to the largest step rather than dividing by zero', () => {
  assert.equal(labelStepSeconds(0, 60), 600);
  assert.equal(labelStepSeconds(600, 0), 600);
});

test('grid subdivisions stay sparse next to the labels', () => {
  assert.equal(minorEvery(1), 2);
  assert.equal(minorEvery(30), 3);
  assert.equal(minorEvery(60), 5);
});
