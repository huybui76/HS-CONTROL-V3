import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  AUDIO_LANE, HEADER_W, ROW_H, RULER_H, TRIM_PX,
  audioRect, dragFrame, hitAudio, onPointerDown, trimFrame, xOf,
} from './timelineInteraction.ts';

const V = { pxPerFrame: 4, scrollFrames: 0 };
const clip = { id: 'clip-a', startFrame: 300, durationFrames: 150 };
const cue = { id: 'c1', trigger_frame: 100, duration_frames: 90 };
const laneOfCue = () => 0;
const audioY = RULER_H + AUDIO_LANE * ROW_H + ROW_H / 2;

test('audioRect matches xOf for both edges', () => {
  const r = audioRect(clip, V);
  assert.equal(r.x0, xOf(300, V));
  assert.equal(r.x1, xOf(300, V) + 150 * 4);
});

test('a click on the left edge starts a LEFT trim', () => {
  const r = audioRect(clip, V);
  const a = onPointerDown(r.x0, audioY, [clip], [], V, false, laneOfCue);
  assert.deepEqual(a, { kind: 'trim', id: 'clip-a', edge: 'left', additive: false });
});

test('a click on the right edge starts a RIGHT trim', () => {
  const r = audioRect(clip, V);
  const a = onPointerDown(r.x1, audioY, [clip], [], V, false, laneOfCue);
  assert.deepEqual(a, { kind: 'trim', id: 'clip-a', edge: 'right', additive: false });
});

test('a click in the middle selects, never trims', () => {
  const r = audioRect(clip, V);
  const mid = (r.x0 + r.x1) / 2;
  const a = onPointerDown(mid, audioY, [clip], [], V, false, laneOfCue);
  assert.deepEqual(a, { kind: 'select', id: 'clip-a', additive: false });
});

test('just outside the trim zone selects instead of trimming', () => {
  const r = audioRect(clip, V);
  const a = onPointerDown(r.x0 + TRIM_PX + 1, audioY, [clip], [], V, false, laneOfCue);
  assert.equal(a.kind, 'select');
});

test('a cue is never trimmed, even when clicked exactly on its start', () => {
  const y = RULER_H + 0 * ROW_H + ROW_H / 2;
  const a = onPointerDown(xOf(100, V), y, [], [cue], V, false, laneOfCue);
  assert.deepEqual(a, { kind: 'select', id: 'c1', additive: false },
    'a cue is an instant event and has no trim edge');
});

test('a click on the ruler seeks', () => {
  const a = onPointerDown(xOf(240, V), RULER_H - 5, [], [], V, false, laneOfCue);
  assert.equal(a.kind, 'seek');
  if (a.kind === 'seek') assert.equal(a.frame, 240);
});

test('a click on empty space clears the selection', () => {
  const a = onPointerDown(HEADER_W + 5, RULER_H + 0 * ROW_H + 5, [], [], V, false, laneOfCue);
  assert.equal(a.kind, 'clear');
});

test('a click in the header column hits nothing', () => {
  assert.equal(hitAudio(10, audioY, [clip], V), null);
});

test('additive selection is reported', () => {
  const r = audioRect(clip, V);
  const a = onPointerDown((r.x0 + r.x1) / 2, audioY, [clip], [], V, true, laneOfCue);
  assert.deepEqual(a, { kind: 'select', id: 'clip-a', additive: true });
});

test('dragFrame rounds to whole frames and clamps at zero', () => {
  assert.equal(dragFrame(100, 0, V), 100);
  assert.equal(dragFrame(100, 4, V), 101);
  assert.equal(dragFrame(100, 6, V), 102, '6 px at 4 px/frame is 1.5 -> 2');
  assert.equal(dragFrame(100, -10000, V), 0, 'cannot go negative');
});

test('a drag that returns to its origin is a no-op', () => {
  assert.equal(dragFrame(100, 0, V), 100);
  assert.equal(dragFrame(100, -2, V), 100, '-2 px rounds to 0 frames');
});

test('trimFrame rounds and clamps', () => {
  assert.equal(trimFrame(xOf(360, V), V), 360);
  assert.equal(trimFrame(0, V), 0, 'left of the header clamps to zero');
});

test('trim edges track zoom', () => {
  for (const pxPerFrame of [0.5, 2, 10, 40]) {
    const v = { pxPerFrame, scrollFrames: 0 };
    const r = audioRect(clip, v);
    const l = onPointerDown(r.x0, audioY, [clip], [], v, false, laneOfCue);
    const rt = onPointerDown(r.x1, audioY, [clip], [], v, false, laneOfCue);
    assert.equal(l.kind, 'trim', `left edge at ${pxPerFrame} px/frame`);
    assert.equal(rt.kind, 'trim', `right edge at ${pxPerFrame} px/frame`);
  }
});

test('trim edges track scrolling', () => {
  const v = { pxPerFrame: 4, scrollFrames: 250 };
  const r = audioRect(clip, v);
  const l = onPointerDown(r.x0, audioY, [clip], [], v, false, laneOfCue);
  assert.deepEqual(l, { kind: 'trim', id: 'clip-a', edge: 'left', additive: false });
});

// The canvas draws a cue appearance across its whole duration, so the hit box
// must match that rectangle. Capping it at a few pixels (as an earlier build did
// for instant cues) makes a long bar impossible to click anywhere but its start.
test('a cue appearance is clickable across its whole drawn width', () => {
  const v = { pxPerFrame: 4, scrollFrames: 0 };
  // 3 seconds at 30fps = 90 frames = 360 px wide.
  const cue = { id: 'i1', trigger_frame: 0, duration_frames: 90 };
  const y = RULER_H + 12;                    // middle of lane 0 (the cue's lane)
  const x0 = HEADER_W + 1;
  const act = onPointerDown(x0 + 300, y, [], [cue], v, false, () => 0);
  assert.deepEqual(act, { kind: 'select', id: 'i1', additive: false });
});

test('clicking just past the end of a cue appearance hits nothing', () => {
  const v = { pxPerFrame: 4, scrollFrames: 0 };
  const cue = { id: 'i1', trigger_frame: 0, duration_frames: 90 };
  const y = RULER_H + 12;
  const endX = HEADER_W + 90 * 4;
  const act = onPointerDown(endX + 40, y, [], [cue], v, false, () => 0);
  assert.deepEqual(act, { kind: 'clear' });
});

test('a cue on another lane is not hit', () => {
  const v = { pxPerFrame: 4, scrollFrames: 0 };
  const cue = { id: 'i1', trigger_frame: 0, duration_frames: 90 };
  const otherLaneY = RULER_H + 3 * 25 + 12;   // lane 3, not lane 0
  const act = onPointerDown(HEADER_W + 60, otherLaneY, [], [cue], v, false, () => 0);
  assert.deepEqual(act, { kind: 'clear' });
});

// ---- lane height is a view property, not a constant -------------------------
//
// The toolbar can stretch the lanes. If hit-testing kept using the reference
// ROW_H while drawing used the stretched height, clicks would land on the wrong
// lane — invisible in a screenshot and broken in a show.
test('a taller lane moves the hit band with it', () => {
  const tall = { pxPerFrame: 4, scrollFrames: 0, rowH: 50 };
  const clip = { id: 'clip-a', startFrame: 300, durationFrames: 150 };
  const r = audioRect(clip, tall);
  assert.equal(r.y0, RULER_H + AUDIO_LANE * 50);
  assert.equal(r.y1, RULER_H + (AUDIO_LANE + 1) * 50);
  const midY = (r.y0 + r.y1) / 2;
  const act = onPointerDown((r.x0 + r.x1) / 2, midY, [clip], [], tall, false, () => 0);
  assert.deepEqual(act, { kind: 'select', id: 'clip-a', additive: false });
});

test('the reference height still answers when no rowH is given', () => {
  const v = { pxPerFrame: 4, scrollFrames: 0 };
  const clip = { id: 'clip-a', startFrame: 300, durationFrames: 150 };
  const r = audioRect(clip, v);
  assert.equal(r.y0, RULER_H + AUDIO_LANE * ROW_H);
});

test('a click that was on the audio lane at 25px is off it at 50px', () => {
  const clip = { id: 'clip-a', startFrame: 300, durationFrames: 150 };
  const x = HEADER_W + 320 * 4;
  const refY = RULER_H + AUDIO_LANE * 25 + 12;
  const short = { pxPerFrame: 4, scrollFrames: 0, rowH: 25 };
  const tall = { pxPerFrame: 4, scrollFrames: 0, rowH: 50 };
  assert.equal(hitAudio(x, refY, [clip], short)?.id, 'clip-a');
  assert.equal(hitAudio(x, refY, [clip], tall), null);
});
