// MIDI port selection: default is "all of them", the operator only excludes.
import { test } from 'node:test';
import assert from 'node:assert/strict';

import { portsToArm, readExcluded, toggleExcluded } from './midiPorts.ts';

test('every discovered port is armed by default', () => {
  assert.deepEqual(portsToArm(['A', 'B'], []), ['A', 'B']);
});

test('a port the operator excluded stays off', () => {
  assert.deepEqual(portsToArm(['A', 'B', 'C'], ['B']), ['A', 'C']);
});

test('a port plugged in later is picked up without being listed', () => {
  assert.deepEqual(portsToArm(['A', 'B', 'New'], ['B']), ['A', 'New']);
});

test('clicking a port flips its exclusion in both directions', () => {
  assert.deepEqual(toggleExcluded([], 'A'), ['A']);
  assert.deepEqual(toggleExcluded(['A', 'B'], 'A'), ['B']);
});

test('a corrupt stored list is treated as no exclusions', () => {
  assert.deepEqual(readExcluded('not json'), []);
  assert.deepEqual(readExcluded(null), []);
  assert.deepEqual(readExcluded('{"a":1}'), []);
  assert.deepEqual(readExcluded('["A",3,null]'), ['A']);
});
