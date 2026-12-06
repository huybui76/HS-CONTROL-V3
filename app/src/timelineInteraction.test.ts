import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  AUDIO_LANE, HEADER_W, ROW_H, RULER_H, TRIM_PX, MIN_TRIM_PX,
  audioRect, dragFrame, itemDragUpdate, hitAudio, onPointerDown, trimFrame, xOf,
  dropTarget, acceptsDrop, cursorFor, laneOf, contextMenuTarget,
  laneHeights, laneTop, heightOf, playheadHit,
  marqueeSelect, normaliseRect, rectsIntersect, cueRect,
  keepsSelectionOnPress, clusterLaneDelta, playheadHeadHit,
  trimEdgeAt, overlapSpans, wheelScroll, compareCuePaintOrder,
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
  assert.deepEqual(a, { kind: 'move', id: 'clip-a', fromFrame: 300, additive: false });
});

test('just outside the trim zone starts a move instead of trimming', () => {
  const r = audioRect(clip, V);
  const a = onPointerDown(r.x0 + TRIM_PX + 1, audioY, [clip], [], V, false, laneOfCue);
  assert.equal(a.kind, 'move');
});

test('a cue trims from its start edge, like an audio clip', () => {
  // The operator asked to grab an edge and change the span; a cue occupies a
  // duration on the timeline even though it fires instantly.
  const y = RULER_H + 0 * ROW_H + ROW_H / 2;
  const a = onPointerDown(xOf(100, V), y, [], [cue], V, false, laneOfCue);
  assert.equal(a.kind, 'trim');
  if (a.kind === 'trim') assert.equal(a.edge, 'left');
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

test('additive selection of a cue is reported from its body, not its edge', () => {
  const y = RULER_H + 0 * ROW_H + ROW_H / 2;
  // Mid-block, clear of the trim handles on both ends.
  const mid = xOf(100, V) + (cue.duration_frames * V.pxPerFrame) / 2;
  const a = onPointerDown(mid, y, [], [cue], V, true, laneOfCue);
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
    additive: false,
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

test('a cue shows the trim cursor only on the strip INSIDE each edge', () => {
  const y = RULER_H + 0 * ROW_H + ROW_H / 2;
  const x0 = xOf(100, V);
  const x1 = x0 + cue.duration_frames * V.pxPerFrame;
  assert.equal(cursorFor(x0 + 1, y, [], [cue], V, laneOfCue), 'ew-resize');
  assert.equal(cursorFor(x1 - 1, y, [], [cue], V, laneOfCue), 'ew-resize');
  assert.equal(cursorFor(x0 + TRIM_PX + 1, y, [], [cue], V, laneOfCue), 'grab',
               'the body is still a move');
});

// The cursor used to appear in a symmetric band around the drawn edge, but the
// block's hit box stops at that edge, so the press was refused. Only the strip
// inside the block may promise a trim.
test('outside the block edge there is no trim cursor and no trim', () => {
  const y = RULER_H + ROW_H / 2;
  const x0 = xOf(100, V);
  assert.equal(cursorFor(x0 - 3, y, [], [cue], V, laneOfCue), 'default');
  assert.deepEqual(onPointerDown(x0 - 3, y, [], [cue], V, false, laneOfCue), { kind: 'clear' });
});

test(`a block narrower than ${MIN_TRIM_PX} px offers no trim handles`, () => {
  const v = { pxPerFrame: 4, scrollFrames: 0 };
  const tiny = { id: 't1', trigger_frame: 100, duration_frames: 4 };  // 16 px
  const y = RULER_H + ROW_H / 2;
  const x0 = xOf(100, v);
  assert.equal(cursorFor(x0 + 1, y, [], [tiny], v, laneOfCue), 'grab');
  assert.deepEqual(
    onPointerDown(x0 + 1, y, [], [tiny], v, false, laneOfCue),
    { kind: 'select', id: 't1', additive: false });
});

test(`${MIN_TRIM_PX} px is the narrowest block that still trims`, () => {
  const v = { pxPerFrame: 4, scrollFrames: 0 };
  const at = { id: 'a20', trigger_frame: 100, duration_frames: 5 };    // exactly 20 px
  const y = RULER_H + ROW_H / 2;
  const x0 = xOf(100, v);
  assert.deepEqual(
    onPointerDown(x0 + 1, y, [], [at], v, false, laneOfCue),
    { kind: 'trim', id: 'a20', edge: 'left', additive: false });
});

test('a narrow audio clip moves instead of trimming', () => {
  const v = { pxPerFrame: 4, scrollFrames: 0 };
  const tiny = { id: 'tiny', startFrame: 300, durationFrames: 4, lane: 3 };
  const y = RULER_H + AUDIO_LANE * ROW_H + ROW_H / 2;
  const a = onPointerDown(xOf(300, v) + 1, y, [tiny], [], v, false, laneOfCue);
  assert.equal(a.kind, 'move');
});

test('trimEdgeAt reports left, right, body and no-handle cases', () => {
  assert.equal(trimEdgeAt(0, 100), 'left');
  assert.equal(trimEdgeAt(TRIM_PX, 100), 'left');
  assert.equal(trimEdgeAt(TRIM_PX + 1, 100), null);
  assert.equal(trimEdgeAt(100 - TRIM_PX, 100), 'right');
  assert.equal(trimEdgeAt(100, 100), 'right');
  assert.equal(trimEdgeAt(10, MIN_TRIM_PX - 1), null);
  assert.equal(trimEdgeAt(-1, 100), null, 'outside the block is never a handle');
  assert.equal(trimEdgeAt(101, 100), null);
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

test('context paste finds the clicked lane after a taller audio lane and scrolling', () => {
  const view = { pxPerFrame: 4, scrollFrames: 80, scrollY: 10, rowH: 30, rowHs: [48, 30, 30] };
  const lanes = [
    { id: 'a1', kind: 'audio' as const },
    { id: 'v4', kind: 'video' as const },
    { id: 'v2', kind: 'video' as const },
  ];
  const target = contextMenuTarget(HEADER_W + 172, RULER_H + 64, view, lanes);
  assert.deepEqual(target, { frame: 123, lane: 1, track: 'v4', canAddCue: true });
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

// ---- audio lane is 60% taller ---------------------------------------------

test('audio lanes are 60% taller than cue and record lanes', () => {
  assert.deepEqual(laneHeights(['other', 'other', 'other', 'audio', 'other'], 32),
                   [32, 32, 32, 51, 32]);
  // A second audio lane added at runtime gets the same treatment.
  assert.deepEqual(laneHeights(['other', 'audio', 'audio'], 25), [25, 40, 40]);
});

test('laneTop stacks the mixed heights instead of multiplying one row', () => {
  const v = { pxPerFrame: 4, scrollFrames: 0, rowH: 32, rowHs: [32, 32, 32, 51, 32] };
  assert.equal(laneTop(0, v), RULER_H);
  assert.equal(laneTop(3, v), RULER_H + 96);
  assert.equal(laneTop(4, v), RULER_H + 147);
  assert.equal(heightOf(3, v), 51);
  assert.equal(heightOf(0, v), 32);
});

test('laneOf follows the taller audio lane', () => {
  const v = { pxPerFrame: 4, scrollFrames: 0, rowH: 32, rowHs: [32, 32, 32, 51, 32] };
  assert.equal(laneOf(RULER_H + 10, v), 0);
  assert.equal(laneOf(RULER_H + 96 + 10, v), 3, 'the audio lane starts after three 32px lanes');
  assert.equal(laneOf(RULER_H + 96 + 50, v), 3, 'still inside the 51px audio lane');
  assert.equal(laneOf(RULER_H + 147 + 5, v), 4);
  assert.equal(laneOf(RULER_H - 5, v), -1);
});

test('audio hit boxes use the taller lane, not the base row', () => {
  const v = { pxPerFrame: 4, scrollFrames: 0, rowH: 32, rowHs: [32, 32, 32, 51, 32] };
  const r = audioRect(clip, v);
  assert.equal(r.y0, RULER_H + 96);
  assert.equal(r.y1, RULER_H + 96 + 51);
});

// ---- playhead grab strip ---------------------------------------------------

test('the playhead is grabbable along the whole line below the ruler', () => {
  const total = 300;
  assert.equal(playheadHit(104, 200, 104, total), true);
  assert.equal(playheadHit(110, 200, 104, total), true, 'within the grab strip');
  assert.equal(playheadHit(120, 200, 104, total), false, 'far from the line');
  // The old rule started 40% down the canvas; the operator aims at the line where
  // it is drawn, so the lane band right under the ruler must work too.
  assert.equal(playheadHit(104, RULER_H + 2, 104, total), true, 'just under the ruler');
  assert.equal(playheadHit(104, 10, 104, total), false, 'the ruler is not a grab zone');
  assert.equal(playheadHit(104, total + 1, 104, total), false, 'past the last lane');
});

// ---- marquee selection -----------------------------------------------------

test('a marquee takes every block it touches, not only the ones fully inside', () => {
  const items = [
    { id: 'left', rect: { x0: 0, x1: 100, y0: 0, y1: 20 } },
    { id: 'mid', rect: { x0: 90, x1: 200, y0: 0, y1: 20 } },
    { id: 'far', rect: { x0: 400, x1: 500, y0: 0, y1: 20 } },
  ];
  const band = { x0: 95, x1: 150, y0: -5, y1: 25 };
  assert.deepEqual(marqueeSelect(band, items).sort(), ['left', 'mid']);
});

test('a marquee respects lanes, so a row below is untouched', () => {
  const items = [
    { id: 'v1', rect: { x0: 0, x1: 100, y0: 0, y1: 20 } },
    { id: 'v2', rect: { x0: 0, x1: 100, y0: 40, y1: 60 } },
  ];
  assert.deepEqual(marqueeSelect({ x0: 0, x1: 100, y0: 0, y1: 30 }, items), ['v1']);
});

test('a drag shorter than the threshold selects nothing', () => {
  const items = [{ id: 'a', rect: { x0: 0, x1: 100, y0: 0, y1: 20 } }];
  assert.deepEqual(marqueeSelect({ x0: 10, x1: 11, y0: 5, y1: 6 }, items), []);
});

test('the band normalises whichever corner the drag started from', () => {
  assert.deepEqual(normaliseRect(100, 50, 20, 10), { x0: 20, x1: 100, y0: 10, y1: 50 });
});

test('cue rectangles follow the taller audio lane and the drawn block inset', () => {
  const v = { pxPerFrame: 4, scrollFrames: 0, rowH: 32, rowHs: [32, 32, 32, 52, 32] };
  const r = cueRect(10, 30, 3, v);
  assert.equal(r.x0, HEADER_W + 40);
  assert.equal(r.x1, HEADER_W + 40 + 120);
  assert.equal(r.y0, RULER_H + 96 + 4);
  assert.equal(r.y1, RULER_H + 96 + 52 - 4);
});

// ---- cluster drag ----------------------------------------------------------

test('pressing an already selected block keeps the whole selection', () => {
  const sel = new Set(['a', 'b', 'c']);
  assert.equal(keepsSelectionOnPress('b', sel, false), true);
  assert.equal(keepsSelectionOnPress('b', new Set(['b']), false), false, 'one block is not a group');
  assert.equal(keepsSelectionOnPress('b', sel, true), false,
               'shift on a selected block is a de-select, which the caller handles');
  assert.equal(keepsSelectionOnPress('z', sel, false), false, 'an unselected block starts a new selection');
});

test('a cluster keeps its lane spacing and clamps at the edges', () => {
  // Lanes V3, V2, V1, R1 -> indices 0..3. Group on 1 and 2 (V2, V1).
  assert.equal(clusterLaneDelta(1, 0, [1, 2], 4), -1, 'one lane up');
  assert.equal(clusterLaneDelta(1, 2, [1, 2], 4), 1, 'one lane down');
  // Pushing a group at the top further up must not go past lane 0.
  assert.equal(clusterLaneDelta(0, 0, [0, 1], 4), 0);
  const dl = clusterLaneDelta(1, 0, [0, 1], 4);
  assert.deepEqual([0, 1].map((l) => l + dl), [0, 1], 'clamped, not wrapped');
  // And a group at the bottom stays at the bottom.
  const db = clusterLaneDelta(3, 3, [2, 3], 4);
  assert.deepEqual([2, 3].map((l) => l + db), [2, 3]);
});

test('the playhead has a head grab strip right under the ruler', () => {
  // 20px tall, and only near the line.
  assert.equal(playheadHeadHit(100, RULER_H + 5, 100), true);
  assert.equal(playheadHeadHit(100, RULER_H + 19, 100), true);
  assert.equal(playheadHeadHit(100, RULER_H + 25, 100), false, 'below the strip');
  assert.equal(playheadHeadHit(100, RULER_H - 3, 100), false, 'the ruler still seeks');
  assert.equal(playheadHeadHit(130, RULER_H + 5, 100), false, 'far from the line');
});

test('a cue trims from its edges and selects from its body', () => {
  const v = { pxPerFrame: 4, scrollFrames: 0, rowH: 32 };
  const cue = { id: 'c1', trigger_frame: 10, duration_frames: 20, track: 'v1' };
  const laneOfCue = () => 2;
  const y = RULER_H + 2 * 32 + 10;
  // Left edge, right edge, body.
  assert.equal(onPointerDown(HEADER_W + 40, y, [], [cue], v, false, laneOfCue).kind, 'trim');
  assert.equal(onPointerDown(HEADER_W + 40 + 80, y, [], [cue], v, false, laneOfCue).kind, 'trim');
  assert.equal(onPointerDown(HEADER_W + 40 + 40, y, [], [cue], v, false, laneOfCue).kind, 'select');
});

test('pressing an audio body reports a move that carries the additive flag', () => {
  const clip = { id: 'a1', startFrame: 0, durationFrames: 300, lane: 3 };
  const v = { pxPerFrame: 4, scrollFrames: 0, rowH: 32 };
  const y = RULER_H + 3 * 32 + 10;
  const plain = onPointerDown(HEADER_W + 200, y, [clip], [], v, false, () => -1);
  assert.equal(plain.kind, 'move');
  if (plain.kind === 'move') assert.equal(plain.additive, false);
  const shift = onPointerDown(HEADER_W + 200, y, [clip], [], v, true, () => -1);
  if (shift.kind === 'move') assert.equal(shift.additive, true);
});

// ---- overlap hatching ------------------------------------------------------

test('overlapSpans returns exactly the shared span', () => {
  assert.deepEqual(
    overlapSpans([{ start: 10, dur: 10 }, { start: 15, dur: 10 }]),
    [{ start: 15, end: 20 }]);
});

test('blocks that only touch are back-to-back, not overlapping', () => {
  assert.deepEqual(overlapSpans([{ start: 10, dur: 5 }, { start: 15, dur: 5 }]), []);
  assert.deepEqual(overlapSpans([{ start: 0, dur: 0 }, { start: 0, dur: 5 }]), []);
});

test('three overlapping spans merge into one hatched band', () => {
  const out = overlapSpans([
    { start: 0, dur: 10 }, { start: 5, dur: 10 }, { start: 8, dur: 10 },
  ]);
  assert.deepEqual(out, [{ start: 5, end: 15 }]);
});

test('separate pairs stay separate', () => {
  const out = overlapSpans([
    { start: 0, dur: 10 }, { start: 5, dur: 2 },
    { start: 40, dur: 10 }, { start: 45, dur: 3 },
  ]);
  assert.deepEqual(out, [{ start: 5, end: 7 }, { start: 45, end: 48 }]);
});

// ---- vertical wheel clamping ----------------------------------------------

test('wheelScroll clamps at both ends with a bounded elastic excess', () => {
  const small = wheelScroll(0, -6, 200);
  assert.equal(small.pos, 0);
  assert.ok(Math.abs(small.over - -2.1) < 1e-9, 'a small excess is proportional');
  assert.deepEqual(wheelScroll(0, -100, 200), { pos: 0, over: -24 });
  assert.deepEqual(wheelScroll(50, 30, 200), { pos: 80, over: 0 });
  assert.deepEqual(wheelScroll(200, 100, 200), { pos: 200, over: 24 });
});

test('a timeline that fits the viewport neither scrolls nor bounces', () => {
  assert.deepEqual(wheelScroll(0, 500, 0), { pos: 0, over: 0 });
  assert.deepEqual(wheelScroll(0, -500, -20), { pos: 0, over: 0 });
});

test('F02 vertical drags retrack at the same rounded frame', () => {
  const frame = dragFrame(100, 0, V);
  assert.deepEqual(itemDragUpdate({ frame: 100, track: 'v1' }, frame, { id: 'v2', kind: 'video' }, 'cue'),
    { frame: 100, track: 'v2' });
  assert.deepEqual(itemDragUpdate({ frame: 100, track: 'a1' }, frame, { id: 'a2', kind: 'audio' }, 'audio'),
    { frame: 100, track: 'a2' });
  assert.equal(itemDragUpdate({ frame: 100, track: 'a2' }, frame,
    { id: 'a1', kind: 'audio', locked: true }, 'audio'), null);
});

test('F03 click in an overlap selects the last-painted cue and respects ID ties', () => {
  const drawOrder = [
    { id: 'z', start_frame: 120, duration_frames: 60 },
    { id: 'older', start_frame: 100, duration_frames: 80 },
    { id: 'a', start_frame: 120, duration_frames: 70 },
  ].sort(compareCuePaintOrder).map(cue => ({ ...cue, trigger_frame: cue.start_frame }));
  const at = (frame: number) => onPointerDown(xOf(frame, V), RULER_H + 10, [], drawOrder, V, false, laneOfCue);
  assert.deepEqual(at(145), { kind: 'select', id: 'z', additive: false });
});
