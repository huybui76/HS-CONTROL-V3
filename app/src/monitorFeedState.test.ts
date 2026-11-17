// The feed reducer, tested directly.
//
// Polling plus a pause button has one race: a response that was already on the
// wire when the operator paused. The reducer is where that rule lives, so it is
// tested without a DOM or a Tauri window.
import { test } from 'node:test';
import assert from 'node:assert/strict';

import { initialMonitorState, pollingActive, reduceMonitor } from './monitorFeedState.ts';
import type { MonitorLine } from './api.ts';

const line = (t: number): MonitorLine => ({ src: 'osc', t, text: `/x ${t}` });
const totals = (midi: number, osc: number) => ({ midi, osc });

test('a data frame replaces the list and counters while running', () => {
  const s = reduceMonitor(initialMonitorState(), { type: 'data', lines: [line(1)], totals: totals(2, 3) });
  assert.deepEqual(s.lines, [line(1)]);
  assert.deepEqual(s.totals, totals(2, 3));
});

test('a data frame that lands after pause is ignored', () => {
  const paused = reduceMonitor(initialMonitorState(), { type: 'pause' });
  const s = reduceMonitor(paused, { type: 'data', lines: [line(9)], totals: totals(9, 9) });
  assert.deepEqual(s.lines, [], 'a response in flight must not repopulate a paused feed');
  assert.deepEqual(s.totals, totals(0, 0));
});

test('resume keeps what was on screen and clear empties it', () => {
  let s = reduceMonitor(initialMonitorState(), { type: 'data', lines: [line(1)], totals: totals(1, 1) });
  s = reduceMonitor(s, { type: 'pause' });
  s = reduceMonitor(s, { type: 'resume' });
  assert.equal(s.lines.length, 1, 'resuming is not clearing');
  s = reduceMonitor(s, { type: 'clear' });
  assert.deepEqual(s.lines, []);
  assert.deepEqual(s.totals, totals(0, 0));
});

test('polling stops when the view is not active or is paused', () => {
  assert.equal(pollingActive(true, false), true);
  assert.equal(pollingActive(true, true), false);
  assert.equal(pollingActive(false, false), false);
});
