// The OSC listener's saved port and its "turned off" switch.
import { test } from 'node:test';
import assert from 'node:assert/strict';

import { DEFAULT_OSC_PORT, readAutoOff, readOscPort } from './oscPrefs.ts';

test('a stored port is used as-is', () => {
  assert.equal(readOscPort('7001'), 7001);
});

test('nothing stored means the reference port', () => {
  assert.equal(readOscPort(null), DEFAULT_OSC_PORT);
  assert.equal(readOscPort(''), DEFAULT_OSC_PORT);
});

test('an unusable port falls back rather than binding something odd', () => {
  assert.equal(readOscPort('0'), DEFAULT_OSC_PORT);
  assert.equal(readOscPort('70000'), DEFAULT_OSC_PORT);
  assert.equal(readOscPort('abc'), DEFAULT_OSC_PORT);
});

test('only an explicit "1" means the operator stopped the listener', () => {
  assert.equal(readAutoOff('1'), true);
  assert.equal(readAutoOff('0'), false);
  assert.equal(readAutoOff(null), false);
});
