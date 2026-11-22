import assert from 'node:assert/strict';
import test from 'node:test';
import { selectedCueId } from './uiFormat.ts';

test('U05 resolves a recorded R-lane block for MAP and Play OSC', () => {
  const cues = [{ id: 'note-cue', recorded_cue: true }];
  const instances = [{ id: 'recorded-block', cue_id: 'note-cue', track: 'r1', recorded: true }];
  assert.equal(selectedCueId(new Set(['recorded-block']), cues, instances), 'note-cue');
  assert.equal(selectedCueId(new Set(['note-cue']), cues, instances), 'note-cue');
  assert.equal(selectedCueId(new Set(['audio']), cues, instances), null);
});
