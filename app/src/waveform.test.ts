
// ---- peak mapping through a clip's source window ---------------------------

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { peakBinForClip } from './uiFormat.ts';

test('an untrimmed clip maps its whole width onto the whole file', () => {
  assert.equal(peakBinForClip(0, 0, 240, 240, 1000), 0);
  assert.equal(peakBinForClip(0.5, 0, 240, 240, 1000), 500);
  assert.equal(peakBinForClip(1, 0, 240, 240, 1000), 999, 'clamped to the last bin');
});

test('trimming the left edge slides the waveform instead of squeezing it', () => {
  // Source window 60..120 s of a 240 s file: the block starts a quarter in.
  assert.equal(peakBinForClip(0, 60, 60, 240, 1000), 250);
  assert.equal(peakBinForClip(0.5, 60, 60, 240, 1000), 375);
});

test('a shortened window shows only its own part of the file', () => {
  // 10 s window at 60 s in a 240 s file: the block's far edge is bin 291, not 999.
  assert.equal(peakBinForClip(1, 60, 10, 240, 1000), 291);
});

test('the mapping never runs off either end of the peak array', () => {
  assert.equal(peakBinForClip(-1, 0, 240, 240, 100), 0);
  assert.equal(peakBinForClip(2, 0, 240, 240, 100), 99);
  assert.equal(peakBinForClip(0.5, 0, 240, 0, 100), 50, 'a missing media length falls back');
});
