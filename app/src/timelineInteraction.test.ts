import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  AUDIO_LANE, HEADER_W, ROW_H, RULER_H, TRIM_PX,
  audioRect, dragFrame, hitAudio, onPointerDown, trimFrame, xOf,
  dropTarget, acceptsDrop, cursorFor, laneOf, contextMenuTarget,
} from './timelineInteraction.ts';
import { CUE_DRAG_SENSITIVITY, ITEM_DRAG_SENSITIVITY } from './uiFormat.ts';

const V = { pxPerFrame: 4, scrollFrames: 0 };
// Audio lives on a concrete lane; A1 is lane 3 in the default layout.
const clip = { id: 'clip-a', startFrame: 300, durationFrames: 150, lane: 3 };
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

test('a click in the middle starts a move, never a trim', () => {
  const r = audioRect(clip, V);
  const mid = (r.x0 + r.x1) / 2;
  const a = onPointerDown(mid, audioY, [clip], [], V, false, laneOfCue);
  // The body of an audio clip is the move handle; a trim only starts on an edge.
  assert.deepEqual(a, { kind: 'move', id: 'clip-a', fromFrame: 300 });
});

test('just outside the trim zone starts a move instead of trimming', () => {
  const r = audioRect(clip, V);
  const a = onPointerDown(r.x0 + TRIM_PX + 1, audioY, [clip], [], V, false, laneOfCue);
  assert.equal(a.kind, 'move');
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

test('additive selection of a cue is reported', () => {
  const y = RULER_H + 0 * ROW_H + ROW_H / 2;
  const a = onPointerDown(xOf(100, V), y, [], [cue], V, true, laneOfCue);
  assert.deepEqual(a, { kind: 'select', id: 'c1', additive: true });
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

// ---- drop target resolution ------------------------------------------------

test('a drop position resolves to the exact frame and lane', () => {
  const v = { pxPerFrame: 4, scrollFrames: 0 };
  const ids = ['v3', 'v2', 'v1', 'a1', 'r1'];

  // 5 seconds in at 4 px/frame is HEADER_W + 5*30*4.
  const x = HEADER_W + 5 * 30 * 4;
  const y = RULER_H + 1 * 25 + 10; // lane 1 = v2

  const t = dropTarget(x, y, v, ids);

  assert.equal(t.frame, 150, 'the frame must be the drop time, not zero');
  assert.equal(t.lane, 1);
  assert.equal(t.track, 'v2');
});

test('every lane resolves to itself, with no offset drift', () => {
  const v = { pxPerFrame: 4, scrollFrames: 0 };
  const ids = ['v3', 'v2', 'v1', 'a1', 'r1'];

  ids.forEach((want, i) => {
    const y = RULER_H + i * 25 + 12;
    const t = dropTarget(HEADER_W + 40, y, v, ids);

    assert.equal(t.track, want, `y for lane ${i} must resolve to ${want}`);
  });
});

test('a drop above the lanes or in the label column has no lane', () => {
  const v = { pxPerFrame: 4, scrollFrames: 0 };
  const ids = ['v3', 'v2', 'v1', 'a1', 'r1'];

  assert.equal(
    dropTarget(HEADER_W + 40, 5, v, ids).track,
    null,
    'the ruler is not a lane'
  );

  assert.equal(
    dropTarget(10, RULER_H + 10, v, ids).track,
    null,
    'the header column is not a lane'
  );

  assert.equal(
    dropTarget(HEADER_W + 40, RULER_H + 5 * 25 + 1, v, ids).track,
    null,
    'below the last lane there is no track'
  );
});

test('scrolling shifts the resolved time, not the lane', () => {
  const ids = ['v3', 'v2', 'v1', 'a1', 'r1'];
  const v = { pxPerFrame: 4, scrollFrames: 300 };
  const y = RULER_H + 2 * 25 + 12;

  const t = dropTarget(HEADER_W + 100, y, v, ids);

  assert.equal(t.frame, 300 + 25);
  assert.equal(t.track, 'v1');
});

test('cue drops are accepted on V and R lanes but never on A1', () => {
  for (const t of ['v1', 'v2', 'v3', 'r1']) {
    assert.equal(
      acceptsDrop('cue', t),
      true,
      `cue must be accepted on ${t}`
    );
  }

  assert.equal(
    acceptsDrop('cue', 'a1'),
    false,
    'a cue must never land on the audio lane'
  );
});

test('audio drops are accepted only on A1', () => {
  assert.equal(acceptsDrop('audio', 'a1'), true);

  for (const t of ['v1', 'v2', 'v3', 'r1']) {
    assert.equal(
      acceptsDrop('audio', t),
      false,
      `audio must be rejected on ${t}`
    );
  }

  assert.equal(acceptsDrop('audio', null), false);
  assert.equal(acceptsDrop('cue', null), false);
});

// ---- lane height is a view property, not a constant -------------------------
//
// The toolbar can stretch the lanes. If hit-testing kept using the reference
// ROW_H while drawing used the stretched height, clicks would land on the wrong
// lane — invisible in a screenshot and broken in a show.

test('a taller lane moves the hit band with it', () => {
  const tall = {
    pxPerFrame: 4,
    scrollFrames: 0,
    rowH: 50,
  };

  const clip = {
    id: 'clip-a',
    startFrame: 300,
    durationFrames: 150,
    lane: 3,
  };

  const r = audioRect(clip, tall);

  assert.equal(r.y0, RULER_H + AUDIO_LANE * 50);
  assert.equal(r.y1, RULER_H + (AUDIO_LANE + 1) * 50);

  const midY = (r.y0 + r.y1) / 2;

  const act = onPointerDown(
    (r.x0 + r.x1) / 2,
    midY,
    [clip],
    [],
    tall,
    false,
    () => 0
  );

  assert.deepEqual(act, {
    kind: 'move',
    id: 'clip-a',
    fromFrame: 300,
  });
});

test('the reference height still answers when no rowH is given', () => {
  const v = {
    pxPerFrame: 4,
    scrollFrames: 0,
  };

  const clip = {
    id: 'clip-a',
    startFrame: 300,
    durationFrames: 150,
    lane: 3,
  };

  const r = audioRect(clip, v);

  assert.equal(
    r.y0,
    RULER_H + AUDIO_LANE * ROW_H
  );
});

test('a click that was on the audio lane at 25px is off it at 50px', () => {
  const clip = {
    id: 'clip-a',
    startFrame: 300,
    durationFrames: 150,
    lane: 3,
  };

  const x = HEADER_W + 320 * 4;
  const refY = RULER_H + AUDIO_LANE * 25 + 12;

  const short = {
    pxPerFrame: 4,
    scrollFrames: 0,
    rowH: 25,
  };

  const tall = {
    pxPerFrame: 4,
    scrollFrames: 0,
    rowH: 50,
  };

  assert.equal(
    hitAudio(x, refY, [clip], short)?.id,
    'clip-a'
  );

  assert.equal(
    hitAudio(x, refY, [clip], tall),
    null
  );
});
// ---- audio move / trim / cursor -------------------------------------------

test('the body of an audio clip is a move handle, the edges are trim handles', () => {
  const r = audioRect(clip, V);
  const midY = (r.y0 + r.y1) / 2;
  assert.equal(cursorFor((r.x0 + r.x1) / 2, midY, [clip], [], V, laneOfCue), 'grab');
  assert.equal(cursorFor(r.x0 + 1, midY, [clip], [], V, laneOfCue), 'ew-resize');
  assert.equal(cursorFor(r.x1 - 1, midY, [clip], [], V, laneOfCue), 'ew-resize');
  assert.equal(cursorFor(r.x0 + TRIM_PX + 20, midY, [clip], [], V, laneOfCue), 'grab',
               'just inside the body must still be a move, not a trim');
});

test('a cue shows the grab cursor but never a trim cursor', () => {
  const y = RULER_H + 0 * ROW_H + ROW_H / 2;
  assert.equal(cursorFor(xOf(100, V), y, [], [cue], V, laneOfCue), 'grab');
  assert.equal(cursorFor(xOf(100, V), y, [], [cue], V, laneOfCue), 'grab');
});

test('the ruler shows a text cursor because it seeks', () => {
  assert.equal(cursorFor(xOf(100, V), RULER_H - 5, [], [], V, laneOfCue), 'text');
});

// ---- drag sensitivity ------------------------------------------------------

test('cue drags move at 30% of the pointer travel', () => {
  assert.equal(CUE_DRAG_SENSITIVITY, 0.3);
  // 100 px of pointer travel at 4 px/frame is 25 frames at 1:1; at 30% it is 7.5.
  const v = { pxPerFrame: 4, scrollFrames: 0 };
  const full = dragFrame(100, 100, v);                       // 125
  const slow = dragFrame(100, 100 * CUE_DRAG_SENSITIVITY, v); // 107
  assert.equal(full, 125);
  assert.equal(slow, 108);
  assert.ok(slow < full, 'the cue must lag the pointer');
});

test('audio item drags also move at 30% of the pointer travel', () => {
  // The operator asked for cue AND audio items to follow 30% of the pointer; a
  // 1:1 audio move overshot the same way. A fresh DROP still lands under the
  // pointer, because it is not an existing item being dragged.
  assert.equal(ITEM_DRAG_SENSITIVITY, 0.3);
  const v = { pxPerFrame: 4, scrollFrames: 0 };
  const full = dragFrame(0, 100, v);                        // 25 frames at 1:1
  const slow = dragFrame(0, 100 * ITEM_DRAG_SENSITIVITY, v); // 7.5 -> 8
  assert.equal(full, 25);
  assert.equal(slow, 8);
  assert.equal(dropTarget(HEADER_W + 100, RULER_H + 30, v, ['v3', 'v2']).frame, 25,
               'a drop is not scaled: it must land where the pointer is');
});

// ---- vertical scroll / row height -----------------------------------------

test('lane hit-testing follows vertical scroll', () => {
  const v = { pxPerFrame: 4, scrollFrames: 0, rowH: 25, scrollY: 25 };
  // With 25 px scrolled up, the second lane now sits where the first used to be.
  assert.equal(laneOf(RULER_H + 12, v), 1);
  assert.equal(laneOf(RULER_H + 12, { pxPerFrame: 4, scrollFrames: 0, rowH: 25 }), 0);
});

test('lane geometry and hit boxes share one source of truth', () => {
  for (const rowH of [18, 25, 40, 60]) {
    const v = { pxPerFrame: 4, scrollFrames: 0, rowH, scrollY: 0 };
    const c = { id: 'c', startFrame: 0, durationFrames: 90, lane: 2 };
    const r = audioRect(c, v);
    assert.equal(r.y1 - r.y0, rowH, 'the drawn height must equal the row height');
    // A click in the middle of that box must hit the clip.
    const hit = hitAudio((r.x0 + r.x1) / 2, (r.y0 + r.y1) / 2, [c], v);
    assert.equal(hit?.id, 'c', `row height ${rowH} must keep render and hit aligned`);
  }
});

// ---- vertical zoom must reach the drop side --------------------------------
//
// Bug 10: the lanes were drawn with the stretched row height but the drop zone
// kept using the reference 25 px and ignored scrollY, so a drop landed on a
// different lane than the one highlighted.

test('vertical zoom updates the drop zone geometry', () => {
  const ids = ['v3', 'v2', 'v1', 'a1', 'r1'];
  for (const rowH of [14, 18, 25, 40, 72]) {
    const v = { pxPerFrame: 4, scrollFrames: 0, rowH, scrollY: 0 };
    ids.forEach((want, i) => {
      // A point just inside the middle of lane i must resolve to lane i.
      const y = RULER_H + i * rowH + rowH / 2;
      assert.equal(dropTarget(HEADER_W + 40, y, v, ids).track, want,
                   `rowH ${rowH}: lane ${i} must accept its own drop`);
    });
  }
});

test('vertical zoom updates hit-test coordinates and the drop zone together', () => {
  for (const rowH of [14, 25, 40, 72]) {
    const v = { pxPerFrame: 4, scrollFrames: 0, rowH, scrollY: 0 };
    const y = RULER_H + 3 * rowH + rowH / 2;
    const clip = { id: 'a', startFrame: 0, durationFrames: 90, lane: 3 };
    // The clip is drawn on lane 3; a click and a drop at the same point must
    // agree with that lane.
    assert.ok(hitAudio(HEADER_W + 50, y, [clip], v), `rowH ${rowH}: click must hit the clip`);
    assert.equal(dropTarget(HEADER_W + 50, y, v, ['v3', 'v2', 'v1', 'a1', 'r1']).lane, 3);
  }
});

test('the drop target matches the visible lane while lanes are scrolled', () => {
  const ids = ['v3', 'v2', 'v1', 'a1', 'r1'];
  for (const scrollY of [0, 10, 25, 60]) {
    for (const rowH of [18, 40]) {
      const v = { pxPerFrame: 4, scrollFrames: 0, rowH, scrollY };
      for (let y = RULER_H; y < RULER_H + 5 * rowH; y += 3) {
        const visible = laneOf(y, v);
        const inside = visible >= 0 && visible < ids.length;
        const t = dropTarget(HEADER_W + 40, y, v, ids);
        assert.equal(t.lane, inside ? visible : -1,
                     `scrollY ${scrollY}, rowH ${rowH}, y ${y}: same lane`);
        assert.equal(t.track, inside ? ids[visible] : null);
      }
    }
  }
});

test('zoom in then out returns to the original drop geometry', () => {
  const ids = ['v3', 'v2', 'v1', 'a1', 'r1'];
  const base = { pxPerFrame: 4, scrollFrames: 0, rowH: 25, scrollY: 0 };
  const before = dropTarget(HEADER_W + 40, RULER_H + 2 * 25 + 12, base, ids);
  for (const rowH of [72, 14, 72, 25]) {
    dropTarget(HEADER_W + 40, RULER_H + 2 * rowH + 12, { ...base, rowH }, ids);
  }
  const after = dropTarget(HEADER_W + 40, RULER_H + 2 * 25 + 12, base, ids);
  assert.deepEqual(after, before);
});

// ---- right-click menu target ----------------------------------------------

test('right-click on an empty video lane offers Add Cue at that frame', () => {
  const lanes = [
    { id: 'v3', kind: 'video' as const, locked: false },
    { id: 'v2', kind: 'video' as const, locked: false },
    { id: 'v1', kind: 'video' as const, locked: false },
    { id: 'a1', kind: 'audio' as const, locked: false },
    { id: 'r1', kind: 'record' as const, locked: false },
  ];
  const v = { pxPerFrame: 4, scrollFrames: 0, rowH: 25, scrollY: 0 };
  const x = HEADER_W + 5 * 30 * 4;
  const y = RULER_H + 2 * 25 + 10;
  const t = contextMenuTarget(x, y, v, lanes);
  assert.equal(t.lane, 2);
  assert.equal(t.track, 'v1');
  assert.equal(t.frame, 150, 'the cue must be created at the clicked time');
  assert.equal(t.canAddCue, true);
});

test('right-click never offers Add Cue on an audio or locked lane', () => {
  const v = { pxPerFrame: 4, scrollFrames: 0, rowH: 25, scrollY: 0 };
  const audio = contextMenuTarget(HEADER_W + 40, RULER_H + 3 * 25 + 10, v, [
    { id: 'v1', kind: 'video' as const },
    { id: 'a1', kind: 'audio' as const },
  ]);
  assert.equal(audio.canAddCue, false);

  const locked = contextMenuTarget(HEADER_W + 40, RULER_H + 0 * 25 + 10, v, [
    { id: 'v1', kind: 'video' as const, locked: true },
  ]);
  assert.equal(locked.canAddCue, false, 'a locked lane is read-only');
});

test('right-click resolves the same lane and frame as a drop', () => {
  const lanes = [
    { id: 'v3', kind: 'video' as const },
    { id: 'v2', kind: 'video' as const },
    { id: 'v1', kind: 'video' as const },
    { id: 'a1', kind: 'audio' as const },
    { id: 'r1', kind: 'record' as const },
  ];
  const v = { pxPerFrame: 4, scrollFrames: 120, rowH: 32, scrollY: 20 };
  const y = RULER_H + 1 * 32 + 15;
  const menu = contextMenuTarget(HEADER_W + 300, y, v, lanes);
  const drop = dropTarget(HEADER_W + 300, y, v, lanes.map((l) => l.id));
  assert.deepEqual({ ...menu, canAddCue: undefined }, { ...drop, canAddCue: undefined });
});

// ---- lanes added at runtime ------------------------------------------------

test('lanes created at runtime accept the same payloads as the defaults', () => {
  assert.equal(acceptsDrop('cue', 'v4'), true);
  assert.equal(acceptsDrop('cue', 'r2'), true);
  assert.equal(acceptsDrop('audio', 'a2'), true);
  assert.equal(acceptsDrop('audio', 'v4'), false);
  assert.equal(acceptsDrop('cue', 'a2'), false);
  assert.equal(acceptsDrop('cue', { id: 'v4', kind: 'video', locked: true }), false,
               'a locked lane accepts nothing');
  assert.equal(acceptsDrop('audio', { id: 'a2', kind: 'audio', locked: false }), true);
});

test('dropTarget resolves lanes beyond the five defaults', () => {
  const ids = ['v5', 'v4', 'v3', 'v2', 'v1', 'a1', 'a2', 'r1'];
  const v = { pxPerFrame: 4, scrollFrames: 0, rowH: 25, scrollY: 0 };
  assert.equal(dropTarget(HEADER_W + 10, RULER_H + 6 * 25 + 10, v, ids).track, 'a2');
  assert.equal(dropTarget(HEADER_W + 10, RULER_H + 7 * 25 + 10, v, ids).track, 'r1');
});
