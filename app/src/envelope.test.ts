// The envelope editor's normalisation, tested directly.
//
// What the operator draws and what the scheduler reads must be the same value:
// points in frame order, offsets inside the block, values inside 0..1000. Getting
// this wrong is silent — the curve still draws, it just sends something else.
import { test } from 'node:test';
import assert from 'node:assert/strict';

import { editEnvelope, normaliseEnvelope } from './envelope.ts';

test('points are sorted by frame', () => {
  const out = normaliseEnvelope([
    { at: 30, value_milli: 500 },
    { at: 0, value_milli: 100 },
    { at: 10, value_milli: 200 },
  ]);
  assert.deepEqual(out.map((p) => p.at), [0, 10, 30]);
});

test('values are clamped into 0..1000', () => {
  const out = normaliseEnvelope([
    { at: 0, value_milli: -20 },
    { at: 5, value_milli: 4000 },
  ]);
  assert.deepEqual(out.map((p) => p.value_milli), [0, 1000]);
});

test('fractional input is rounded to whole frames and millis', () => {
  const out = normaliseEnvelope([{ at: 10.7, value_milli: 499.6 }]);
  assert.deepEqual(out, [{ at: 11, value_milli: 500 }]);
});

test('negative offsets are pulled to the block start', () => {
  const out = normaliseEnvelope([{ at: -12, value_milli: 300 }]);
  assert.deepEqual(out, [{ at: 0, value_milli: 300 }]);
});

test('an empty envelope stays empty', () => {
  assert.deepEqual(normaliseEnvelope([]), []);
});

test('a click inserts a point and a drag edits the point under the hand', () => {
  const start = [{ at: 10, value_milli: 200 }];
  const added = editEnvelope(start, null, 20, 999);
  assert.deepEqual(added, [{ at: 10, value_milli: 200 }, { at: 20, value_milli: 999 }]);
  const moved = editEnvelope(added, 1, 20, -5);
  assert.deepEqual(moved, [{ at: 10, value_milli: 200 }, { at: 20, value_milli: 0 }]);
  assert.deepEqual(start, [{ at: 10, value_milli: 200 }], 'the input is never mutated');
});

test('an edit keeps the curve in frame order', () => {
  const out = editEnvelope([{ at: 10, value_milli: 1 }, { at: 30, value_milli: 3 }], null, 20, 2);
  assert.deepEqual(out.map((p) => p.at), [10, 20, 30]);
});
