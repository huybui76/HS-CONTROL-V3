import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  tcOf, NO_NEXT_CUE, visibleFramesFor, snapToSecond,
  miniWindowFrames, clampScrollFrames, followScroll,
} from './miniTimecode.ts';

test('timecode keeps every field two digits, including frames', () => {
  assert.equal(tcOf(0, 30), '00:00:00:00');
  assert.equal(tcOf(29, 30), '00:00:00:29');
  assert.equal(tcOf(30, 30), '00:00:01:00');
  assert.equal(tcOf(30 * 61 + 7, 30), '00:01:01:07');
  assert.equal(tcOf(30 * 3661, 30), '01:01:01:00');
});

test('a countdown is negated, never double-negated', () => {
  assert.equal(tcOf(60, 30, true), '−00:00:02:00');
  assert.equal(tcOf(0, 30, true), '−00:00:00:00');
  // Negative frames cannot happen, but must not produce "--00" if they did.
  assert.equal(tcOf(-5, 30, true), '−00:00:00:00');
});

test('a fractional rate rounds to a whole frame count instead of truncating', () => {
  // 29.97 must behave as 30 frames per timecode second, or the frame field drifts.
  assert.equal(tcOf(29, 29.97), '00:00:00:29');
  assert.equal(tcOf(30, 29.97), '00:00:01:00');
});

test('no next cue has a placeholder rather than a zero countdown', () => {
  assert.equal(NO_NEXT_CUE, '−:−:−:−');
  assert.notEqual(NO_NEXT_CUE, tcOf(0, 30, true));
});

test('the whole-song span reaches the end of the last appearance', () => {
  const inst = [
    { start_frame: 0, duration_frames: 90 },
    { start_frame: 200, duration_frames: 40 },
  ];
  // 240 frames is shorter than the 30-second minimum, so the ruler gets the minimum.
  assert.equal(visibleFramesFor(0, 30, inst), 30 * 30);
  // A song longer than the minimum keeps its own length.
  assert.equal(visibleFramesFor(0, 30, [{ start_frame: 0, duration_frames: 1200 }]), 1200);
});

test('an empty song still shows a readable ruler instead of one frame', () => {
  // A one-frame span printed a single label and no grid, which looked like the
  // timeline had failed to load.
  assert.equal(visibleFramesFor(0, 30, []), 30 * 30, '30 seconds at 30 fps');
  assert.equal(visibleFramesFor(0, 25, []), 30 * 25, 'the minimum follows the rate');
  // A short song is also stretched to the minimum so its ruler is usable.
  assert.equal(visibleFramesFor(0, 30, [{ start_frame: 0, duration_frames: 45 }]), 900);
  // A long song keeps its own length.
  assert.equal(visibleFramesFor(0, 30, [{ start_frame: 0, duration_frames: 3000 }]), 3000);
});

test('a span in seconds is measured at the project rate', () => {
  assert.equal(visibleFramesFor(30, 30, []), 900);
  assert.equal(visibleFramesFor(60, 25, []), 1500);
  assert.equal(visibleFramesFor(180, 30, []), 5400);
});

test('a drag snaps to whole seconds, never below zero', () => {
  assert.equal(snapToSecond(44, 30), 30);
  assert.equal(snapToSecond(46, 30), 60);
  assert.equal(snapToSecond(-100, 30), 0);
  assert.equal(snapToSecond(60, 30), 60, 'an exact second stays put');
});

test('a span shorter than the song is a window that scrolls', () => {
  // 75 seconds of content, a 30-second window at 30 fps.
  assert.deepEqual(miniWindowFrames(30, 30, 2250), { frames: 900, maxScroll: 1350 });
});

test('a span longer than the song collapses to the song', () => {
  assert.deepEqual(miniWindowFrames(180, 30, 600), { frames: 600, maxScroll: 0 });
});

test('"Cả bài" fits the whole song and never scrolls', () => {
  assert.deepEqual(miniWindowFrames(0, 30, 900), { frames: 900, maxScroll: 0 });
  assert.deepEqual(miniWindowFrames(0, 30, 3000), { frames: 3000, maxScroll: 0 });
});

test('a scroll position is clamped inside the song', () => {
  assert.equal(clampScrollFrames(-20, 1350), 0);
  assert.equal(clampScrollFrames(400, 1350), 400);
  assert.equal(clampScrollFrames(9999, 1350), 1350);
  assert.equal(clampScrollFrames(10, 0), 0);
});

test('followScroll leaves a playhead inside the band alone', () => {
  assert.equal(followScroll(100, 500, 900, 1350), 100);
});

test('followScroll re-seats a playhead that runs off the end', () => {
  // frame 1000 past the 85% edge of a 900-frame window: 1000 - 315 = 685.
  assert.equal(followScroll(0, 1000, 900, 1350), 685);
});

test('followScroll never scrolls past the song end', () => {
  assert.equal(followScroll(1300, 2250, 900, 1350), 1350);
});

test('followScroll pulls back when the playhead is behind the window', () => {
  assert.equal(followScroll(500, 100, 900, 1350), 0);
});
