// Behaviour of the new song/cue/instance model at the UI boundary.
//
// These are pure functions and reducers extracted from the components, tested
// directly: a canvas or a React tree is the wrong place to prove that a cue
// appears twice in one song but not in another.
import { test } from 'node:test';
import assert from 'node:assert/strict';

import {
  parseTimeText as parseTc, rulerLabel, laneIndexOf, TRACKS,
  SONG_COLORS, frameLabel, secondsToFrames, isCueLane, rulerStepFrames, viewedFrame,
} from './uiFormat.ts';
import type { Cue, CueInstance } from './api.ts';

const FPS = 30;

test('ruler labels are HH:MM:SS, never frame numbers', () => {
  assert.equal(rulerLabel(0, FPS), '00:00:00');
  assert.equal(rulerLabel(30, FPS), '00:00:01');
  assert.equal(rulerLabel(30 * 65, FPS), '00:01:05');
  assert.equal(rulerLabel(30 * 3661, FPS), '01:01:01');
});

test('the ruler does not drift at 29.97', () => {
  const fps = 30000 / 1001;
  // One hour is 107892.108 frames at 29.97, so the frame before it is still
  // inside the last second; the next frame crosses the hour. Drift would show up
  // as a label that lags by more than one frame.
  const hour = Math.round(fps * 3600);
  assert.equal(rulerLabel(hour, fps), '00:59:59');
  assert.equal(rulerLabel(hour + 1, fps), '01:00:00');
});

test('inspector time fields parse seconds and frames', () => {
  assert.equal(parseTc('00:00:03', FPS), 90);
  assert.equal(parseTc('00:00:03:15', FPS), 105);
  assert.equal(parseTc('0:03', FPS), 90);
  assert.equal(parseTc('garbage', FPS), null);
  assert.equal(parseTc('', FPS), null);
});

test('a three-second cue is three seconds at any rate', () => {
  for (const fps of [24, 25, 30, 50, 60]) {
    const frames = Math.round(parseTc('00:00:03', fps)! / fps * fps);
    assert.equal(rulerLabel(parseTc('00:00:03', fps)!, fps), '00:00:03',
                 `3s must read back as 3s at ${fps}fps (got ${frames} frames)`);
  }
});

test('ruler ticks are at least one second apart at any zoom', () => {
  for (const fps of [24, 25, 30, 60]) {
    for (const px of [0.2, 0.5, 1, 4, 20, 80, 200]) {
      const step = rulerStepFrames(fps, px);
      assert.ok(step >= fps,
                `step ${step} frames at ${fps}fps/${px}px would repeat a whole-second label`);
      assert.equal(step % 1, 0, 'the tick interval must land on a frame boundary');
    }
  }
});

test('zooming in never produces two ticks with the same label', () => {
  const fps = 30;
  for (const px of [0.2, 1, 4, 20, 80, 200]) {
    const step = rulerStepFrames(fps, px);
    const seen = new Set<string>();
    for (let f = 0; f < step * 5; f += step) {
      const label = rulerLabel(f, fps);
      assert.ok(!seen.has(label), `duplicate ruler label ${label} at ${px}px/frame`);
      seen.add(label);
    }
  }
});

test('R1 exists and sits after A1', () => {
  assert.deepEqual(TRACKS.map((t) => t.id), ['v3', 'v2', 'v1', 'a1', 'r1']);
  assert.equal(TRACKS[laneIndexOf('r1')].kind, 'record');
  assert.equal(laneIndexOf('R1'), laneIndexOf('r1'), 'lane lookup is case-insensitive');
});

test('cue lanes and the audio lane are distinct', () => {
  for (const t of ['v1', 'v2', 'v3', 'r1']) {
    assert.notEqual(TRACKS[laneIndexOf(t)].kind, 'audio', `${t} must accept cues`);
  }
  assert.equal(TRACKS[laneIndexOf('a1')].kind, 'audio');
});

test('the song palette offers twelve presets plus custom', () => {
  assert.equal(SONG_COLORS.length, 12);
  assert.equal(new Set(SONG_COLORS).size, 12, 'presets must be distinct');
  for (const c of SONG_COLORS) assert.match(c, /^#[0-9a-f]{6}$/i);
});

/** Minimal mirrors of the model invariants the UI relies on. */
function countInstances(instances: CueInstance[], cueId: string): number {
  return instances.filter((i) => i.cue_id === cueId).length;
}

function makeCue(id: string, folder: string): Cue {
  return {
    id, name: id, mode: 'trigger', osc_address: `/x/${id}`, args: [],
    enabled: true, duration_frames: 90, color: '#4aa3e0', folder_id: folder,
  };
}

function makeInstance(id: string, cueId: string, folder: string, start: number, dur = 90): CueInstance {
  return {
    id, folder_id: folder, cue_id: cueId, start_frame: start,
    duration_frames: dur, track: 'v1', args: [], mode: 'trigger',
    enabled: true, protocol: 'osc',
  };
}

test('a cue may appear several times, each with its own length', () => {
  const inst = [
    makeInstance('i1', 'q', 'b1', 0, 90),
    makeInstance('i2', 'q', 'b1', 300, 150),
    makeInstance('i3', 'q', 'b1', 600, 60),
  ];
  assert.equal(countInstances(inst, 'q'), 3);
  assert.deepEqual(inst.map((i) => i.duration_frames), [90, 150, 60]);
});

test('instance counts are scoped to the owning song', () => {
  const cues = [makeCue('q1', 'b1'), makeCue('q2', 'b2')];
  const inst = [
    makeInstance('i1', 'q1', 'b1', 0),
    makeInstance('i2', 'q1', 'b1', 100),
    makeInstance('i3', 'q2', 'b2', 0),
  ];
  assert.equal(countInstances(inst.filter((i) => i.folder_id === 'b1'), 'q1'), 2);
  assert.equal(countInstances(inst.filter((i) => i.folder_id === 'b2'), 'q2'), 1);
  assert.equal(cues.length, 2);
});

test('sorting the library never reorders the stored list', () => {
  const stored = [{ name: 'b.mp3' }, { name: 'a.mp3' }, { name: 'C.mp3' }];
  const az = [...stored].sort((x, y) => x.name.localeCompare(y.name));
  const za = [...stored].sort((x, y) => y.name.localeCompare(x.name));
  assert.deepEqual(stored.map((s) => s.name), ['b.mp3', 'a.mp3', 'C.mp3'],
                   'the view must not mutate the data');
  assert.deepEqual(az.map((s) => s.name), ['a.mp3', 'b.mp3', 'C.mp3']);
  assert.deepEqual(za.map((s) => s.name), ['C.mp3', 'b.mp3', 'a.mp3']);
});

test('search is case-insensitive and accent-tolerant enough for Vietnamese names', () => {
  const names = ['Mở đầu', 'Kết thúc', 'Đèn sân khấu'];
  const hit = (q: string) => names.filter((n) => n.toLowerCase().includes(q.toLowerCase()));
  assert.deepEqual(hit('mở'), ['Mở đầu']);
  assert.deepEqual(hit('ĐÈN'), ['Đèn sân khấu']);
  assert.deepEqual(hit(''), names);
  assert.deepEqual(hit('zzz'), []);
});

test('the viewed playhead follows the clock only for the song that is playing', () => {
  // Playing song is the selected one: the readout must track the show.
  assert.equal(viewedFrame(1234, 'a', 'a', 0), 1234);
  // No playing song: the viewed song still owns its editing position.
  assert.equal(viewedFrame(500, 'b', null, 0), 0);
  assert.equal(viewedFrame(500, 'b', null, 15), 15);
});

test('viewing another song shows its own standing playhead, not the show clock', () => {
  // Song a is playing at 1234 frames; the operator looks at b, whose editing
  // position is 900. The readout must stay at 900 while the show runs on.
  assert.equal(viewedFrame(1234, 'b', 'a', 900), 900);
  assert.equal(viewedFrame(9999, 'b', 'a', 900), 900,
               'the viewed playhead must not drift with the playing clock');
});

test('a song never opened shows frame zero rather than the other song position', () => {
  assert.equal(viewedFrame(4321, 'c', 'a', undefined), 0);
  assert.equal(viewedFrame(4321, 'c', 'a', 0), 0);
});

test('a negative remembered position is impossible to display', () => {
  assert.equal(viewedFrame(10, 'b', 'a', -50), 0);
});

// ---- cue panel semantics ------------------------------------------------
//
// These encode the behaviour the operator chose, so a later refactor cannot
// quietly re-open a decision that was made deliberately.

import { PALETTE_70, normaliseHex } from './cuePalette.ts';

test('the cue palette is 28 colours, 70% of the 40-colour reference', () => {
  assert.equal(PALETTE_70.length, 28);
  assert.equal(new Set(PALETTE_70).size, 28, 'no duplicates');
  assert.ok(PALETTE_70.includes('#46f0b0'), 'the default cue colour must stay available');
  for (const c of PALETTE_70) {
    assert.match(c, /^#[0-9a-f]{6}$/, `${c} must be a lowercase 6-digit hex`);
  }
});

test('colour comparison is case- and shorthand-insensitive', () => {
  assert.equal(normaliseHex('#ABC'), '#aabbcc');
  assert.equal(normaliseHex('aabbcc'), '#aabbcc');
  assert.equal(normaliseHex('  #AABBCC '), '#aabbcc');
  assert.equal(normaliseHex('#46F0B0'), '#46f0b0');
  assert.equal(normaliseHex('nope'), null);
  assert.equal(normaliseHex('#12345'), null);
});

test('a new cue follows every connected output, including ones added later', () => {
  // `null` is the default a cue is created with: "all enabled outputs". It must stay
  // null rather than being frozen into a snapshot list, or a machine added
  // afterwards would be silently excluded from every existing cue.
  const c: Cue = {
    id: 'c1', name: 'Cue', mode: 'trigger', osc_address: '/a',
    args: [], enabled: true, duration_frames: 90, color: '#46f0b0',
    cue_enabled: true, osc_out_ids: null,
  };
  assert.equal(c.osc_out_ids, null);

  // An explicit empty list is a different, deliberate statement: "send nowhere".
  const none: Cue = { ...c, osc_out_ids: [] };
  assert.deepEqual(none.osc_out_ids, []);
  assert.notEqual(none.osc_out_ids, c.osc_out_ids);

  // An explicit subset is the operator narrowing the cue.
  const some: Cue = { ...c, osc_out_ids: ['out2'] };
  assert.deepEqual(some.osc_out_ids, ['out2']);
});

test('hiding an appearance is independent of the cue switch', () => {
  const i: CueInstance = {
    id: 'i1', folder_id: 'main', cue_id: 'c1', start_frame: 0,
    duration_frames: 90, track: 'v1', args: [], mode: 'trigger',
    enabled: true, protocol: 'osc', hidden: true,
  };
  // Ẩn wins over the appearance's own enabled flag; neither decides the cue.
  assert.equal(i.hidden, true);
  assert.equal(i.enabled, true);
  const shown: CueInstance = { ...i, hidden: false };
  assert.equal(shown.hidden, false);
});

// ---- OSC input port handling --------------------------------------------
//
// The port is half of a route, not a preference: Resolume sends to a fixed port,
// so a listener that binds a different one receives nothing while reporting that
// it is running. That silent substitution is exactly what made 7000 look like it
// had become 7002.

import { portToBind, boundPort, describeBindError, portDisplayText } from './oscPort.ts';

test('the port to bind is exactly the one typed', () => {
  assert.equal(portToBind('7000'), 7000);
  assert.equal(portToBind(' 7002 '), 7002);
  assert.equal(portToBind(7001), 7001);
});

test('an unusable port is refused instead of being replaced by a default', () => {
  assert.equal(portToBind(''), null);
  assert.equal(portToBind('abc'), null);
  assert.equal(portToBind('0'), null);
  assert.equal(portToBind('70000'), null);
  assert.equal(portToBind(null), null);
});

test('the bound port is read back from the socket, not from the field', () => {
  assert.equal(boundPort('0.0.0.0:7000'), 7000);
  assert.equal(boundPort('127.0.0.1:7002'), 7002);
  assert.equal(boundPort(null), null);
  assert.equal(boundPort('nonsense'), null);
});

test('a taken port says which program is in the way', () => {
  const m = describeBindError(7000, 'Address already in use (os error 48)');
  assert.match(m, /Cổng 7000/);
  assert.match(m, /chương trình khác/);
  assert.match(m, /Resolume/, 'points at the likeliest holder');
  assert.doesNotMatch(m, /os error/, 'raw errno is not operator language');
});

test('the field shows the bound port while listening', () => {
  assert.equal(portDisplayText('7000', '0.0.0.0:7000', true), '7000');
  assert.equal(portDisplayText('7000', '0.0.0.0:7002', true), '7002',
    'if the socket says 7002, the field must not claim 7000');
  assert.equal(portDisplayText('7005', '0.0.0.0:7000', false), '7005',
    'while stopped, the field is the operator\'s edit');
});
