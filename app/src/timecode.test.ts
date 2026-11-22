import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  nominalFps, isDropFrameRate, formatTimecode, secondsToFrames, applyNudge,
  nextCue, previousCue, parseSmpte, formatSmpte,
} from './timecode.ts';

test('nominalFps rounds the 1001 family to whole frames', () => {
  assert.equal(nominalFps('29.970'), 30);
  assert.equal(nominalFps('23.976'), 24);
  assert.equal(nominalFps('59.940'), 60);
  assert.equal(nominalFps('25'), 25);
});

test('nominalFps never returns zero or NaN', () => {
  for (const bad of ['', 'abc', '0', -5, NaN, Infinity]) {
    const v = nominalFps(bad as never);
    assert.ok(v >= 1 && Number.isFinite(v), `${String(bad)} -> ${v}`);
  }
});

test('isDropFrameRate identifies only the 1001 family', () => {
  assert.equal(isDropFrameRate('29.970'), true);
  assert.equal(isDropFrameRate('23.976'), true);
  assert.equal(isDropFrameRate('59.940'), true);
  assert.equal(isDropFrameRate('30'), false);
  assert.equal(isDropFrameRate('25'), false);
});

test('formatTimecode counts whole frames', () => {
  assert.equal(formatTimecode(0, 30), '00:00:00:00');
  assert.equal(formatTimecode(29, 30), '00:00:00:29');
  assert.equal(formatTimecode(30, 30), '00:00:01:00');
  assert.equal(formatTimecode(108000, 30), '01:00:00:00');
  assert.equal(formatTimecode(60, 25), '00:00:02:10');
});

test('formatTimecode clamps negatives instead of emitting a minus sign', () => {
  assert.equal(formatTimecode(-1, 30), '00:00:00:00');
  assert.equal(formatTimecode(-100000, 30), '00:00:00:00');
});

test('formatTimecode handles fractional frames by flooring', () => {
  assert.equal(formatTimecode(29.99, 30), '00:00:00:29');
});

test('secondsToFrames uses the nominal rate', () => {
  assert.equal(secondsToFrames(1, 30), 30);
  assert.equal(secondsToFrames(5, 25), 125);
  assert.equal(secondsToFrames(0.5, 60), 30);
});

test('applyNudge never goes below frame zero', () => {
  assert.equal(applyNudge(0, -5, 30), 0);
  assert.equal(applyNudge(10, -5, 30), 0);
  assert.equal(applyNudge(0, 1, 30), 30);
  assert.equal(applyNudge(100, 5, 25), 225);
});

test('nextCue picks the earliest enabled cue at or after the frame', () => {
  const cues = [
    { id: 'c', trigger_frame: 50, enabled: true },
    { id: 'a', trigger_frame: 10, enabled: true },
    { id: 'b', trigger_frame: 10, enabled: false },
    { id: 'd', trigger_frame: 30, enabled: true },
  ];
  assert.equal(nextCue(cues, 0)?.id, 'a', 'disabled cue must be skipped');
  assert.equal(nextCue(cues, 10)?.id, 'a', 'a cue exactly at the frame counts');
  assert.equal(nextCue(cues, 11)?.id, 'd');
  assert.equal(nextCue(cues, 999), null);
});

test('nextCue breaks ties deterministically by id', () => {
  const cues = [
    { id: 'zz', trigger_frame: 10, enabled: true },
    { id: 'aa', trigger_frame: 10, enabled: true },
  ];
  assert.equal(nextCue(cues, 0)?.id, 'aa');
  assert.equal(nextCue([...cues].reverse(), 0)?.id, 'aa', 'input order must not matter');
});

test('previousCue picks the latest cue strictly before the frame', () => {
  const cues = [
    { id: 'a', trigger_frame: 10, enabled: true },
    { id: 'b', trigger_frame: 20, enabled: true },
    { id: 'c', trigger_frame: 20, enabled: false },
  ];
  assert.equal(previousCue(cues, 20)?.id, 'a', 'strictly before, so not b');
  assert.equal(previousCue(cues, 21)?.id, 'b');
  assert.equal(previousCue(cues, 0), null);
});

test('SMPTE follows core drop-frame and non-drop labels', () => {
  for (const [fps, label, frame] of [
    [29.97, '00:01:00;02', 1800],
    [29.97, '00:10:00;00', 17982],
    [29.97, '01:00:00;00', 107892],
    [59.94, '00:01:00;04', 3600],
    [29.97, '01:00:00:00', 108000],
    [25, '01:00:00:00', 90000],
    [30, '01:00:00:00', 108000],
  ] as const) {
    assert.equal(parseSmpte(label, fps), frame);
    assert.equal(formatSmpte(frame, fps, label.includes(';')), label);
  }
  for (const label of ['00:01:00;00', '00:01:00;01', '00:00:60;00', '00:00:00;30']) {
    assert.equal(parseSmpte(label, 29.97), null);
  }
  assert.equal(parseSmpte('00:01:00;02', 30), null);
});
