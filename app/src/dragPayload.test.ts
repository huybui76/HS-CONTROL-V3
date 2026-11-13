// The drag gesture must suppress the browser's own text selection.
//
// Dragging with a pointer (not HTML5 DnD) leaves the browser free to treat the
// same movement as "select everything the cursor crosses": the readouts, the tab
// bar and the cue rows all got highlighted while a cue was being dragged onto the
// timeline. These tests pin the suppression rules.

import { test } from 'node:test';
import assert from 'node:assert/strict';

import {
  beginGesture, endedGesture, gestureActive, endGesture,
  shouldSuppressSelection, DRAG_THRESHOLD_PX,
} from './dragPayload.ts';

test('nothing is suppressed before a gesture starts', () => {
  endGesture();
  assert.equal(gestureActive(), false);
  assert.equal(shouldSuppressSelection(), false,
               'normal clicks must still be able to select text');
});

test('a press alone does not suppress selection', () => {
  beginGesture(100, 100);
  assert.equal(gestureActive(), true);
  assert.equal(shouldSuppressSelection(), false,
               'a plain click must not be turned into a drag');
  endGesture();
});

test('moving past the threshold suppresses selection for the whole drag', () => {
  beginGesture(100, 100);
  endedGesture(100 + DRAG_THRESHOLD_PX + 1, 100);
  assert.equal(shouldSuppressSelection(), true,
               'once the pointer is really dragging, text must not be selected');
  endGesture();
  assert.equal(shouldSuppressSelection(), false, 'released drags restore selection');
});

test('a diagonal move past the threshold also counts', () => {
  beginGesture(0, 0);
  endedGesture(3, 3);              // 3 px each axis: below the per-axis threshold
  assert.equal(shouldSuppressSelection(), false);
  endedGesture(5, 5);
  assert.equal(shouldSuppressSelection(), true);
  endGesture();
});

test('ending the gesture always clears the suppression', () => {
  beginGesture(0, 0);
  endedGesture(50, 50);
  assert.equal(shouldSuppressSelection(), true);
  endGesture();
  assert.equal(shouldSuppressSelection(), false);
  assert.equal(gestureActive(), false);
});
