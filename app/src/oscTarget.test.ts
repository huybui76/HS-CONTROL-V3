import { test } from 'node:test';
import assert from 'node:assert/strict';
import { cueLabelMode, describeOscTarget } from './oscTarget.ts';

test('a clip address names the layer, column and clip', () => {
  const t = describeOscTarget('/composition/layers/2/clips/2/connect');
  assert.equal(t.full, 'Layer 2 · Column 2 · Clip 2');
  assert.equal(t.short, 'L2 Col2 C2');
  assert.deepEqual(t.chips, ['Layer 2', 'Column 2', 'Clip 2']);
});

test('a disconnect address is described the same way as a connect', () => {
  assert.equal(describeOscTarget('/composition/layers/4/clips/1/disconnect').full,
               'Layer 4 · Column 1 · Clip 1');
});

test('column and layer addresses degrade to one part', () => {
  assert.deepEqual(describeOscTarget('/composition/columns/3/connect').chips, ['Column 3']);
  assert.equal(describeOscTarget('/composition/columns/3/connect').short, 'Col3');
  assert.equal(describeOscTarget('/composition/layers/7/connect').full, 'Layer 7');
  assert.equal(describeOscTarget('/composition/layers/7/connect').short, 'L7');
});

test('disconnect-all has its own label', () => {
  assert.equal(describeOscTarget('/composition/disconnectall').full, 'Ngắt tất cả clip');
  assert.equal(describeOscTarget('/composition/disconnectall').short, 'Ngắt tất cả');
});

test('an empty or unknown address describes nothing', () => {
  assert.deepEqual(describeOscTarget(''), { full: '', short: '', chips: [] });
  assert.deepEqual(describeOscTarget('   '), { full: '', short: '', chips: [] });
  assert.deepEqual(describeOscTarget('/custom/thing'), { full: '', short: '', chips: [] });
});

test('surrounding whitespace does not change the reading', () => {
  assert.equal(describeOscTarget('  /composition/layers/1/clips/3/connect  ').full,
               'Layer 1 · Column 3 · Clip 3');
});

test('a wide, tall block shows the name and the full clip position', () => {
  const info = describeOscTarget('/composition/layers/2/clips/2/connect');
  assert.equal(cueLabelMode(240, 44, info), 'two-full');
  assert.equal(cueLabelMode(150, 44, info), 'two-short');
});

test('the name survives until the block is too narrow for any of it', () => {
  const info = describeOscTarget('/composition/layers/2/clips/2/connect');
  assert.equal(cueLabelMode(70, 44, info), 'name-only');
  assert.equal(cueLabelMode(40, 17, info), 'name-only');
  assert.equal(cueLabelMode(30, 20, info), 'name-only', 'a few characters still fit');
});

test('below the minimum only the position is drawn', () => {
  const info = describeOscTarget('/composition/layers/2/clips/2/connect');
  assert.equal(cueLabelMode(24, 20, info), 'short-only');
  assert.equal(cueLabelMode(9, 17, info), 'short-only');
});

test('a short block keeps the name, because two lines do not fit', () => {
  const info = describeOscTarget('/composition/layers/2/clips/2/connect');
  assert.equal(cueLabelMode(240, 17, info), 'name-only');
});

test('an address with nothing to describe never invents a second line', () => {
  const none = describeOscTarget('/custom/thing');
  assert.equal(cueLabelMode(240, 44, none), 'name-only');
});
