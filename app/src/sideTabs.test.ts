// An install that saved "monitor" must land on a tab that exists.
import { test } from 'node:test';
import assert from 'node:assert/strict';

import { readSideTab } from './sideTabs.ts';

test('an old MONITOR tab opens OSC', () => {
  assert.equal(readSideTab('monitor'), 'osc');
});

test('MIDI survives a reload', () => {
  assert.equal(readSideTab('midi'), 'midi');
});

test('missing or unknown values fall back to OSC', () => {
  assert.equal(readSideTab(null), 'osc');
  assert.equal(readSideTab('bogus'), 'osc');
});
