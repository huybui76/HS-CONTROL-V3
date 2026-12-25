import { test } from 'node:test';
import assert from 'node:assert/strict';
import { cueLabelMode, describeOscTarget } from './oscTarget.ts';

test('a clip address names the layer and clip', () => {
  const t = describeOscTarget('/composition/layers/2/clips/2/connect');
  assert.equal(t.full, 'Layer 2 · Clip 2');
  assert.equal(t.short, 'L2:2');
  assert.deepEqual(t.chips, ['Layer 2', 'Clip 2']);
});

test('a disconnect address is described the same way as a connect', () => {
  assert.equal(describeOscTarget('/composition/layers/4/clips/1/disconnect').full,
               'Layer 4 · Clip 1');
});

test('column and layer addresses degrade to one part', () => {
  assert.deepEqual(describeOscTarget('/composition/columns/3/connect').chips, ['Column 3']);
  assert.equal(describeOscTarget('/composition/columns/3/connect').short, 'COL3');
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
               'Layer 1 · Clip 3');
});

test('a wide, tall block shows the name and the full clip position', () => {
  const info = describeOscTarget('/composition/layers/2/clips/2/connect');
  assert.equal(cueLabelMode(240, 44, info), 'two-full');
  assert.equal(cueLabelMode(150, 44, info), 'two-short');
});

test('narrow blocks show the complete short position instead of Lay…', () => {
  const info = describeOscTarget('/composition/layers/12/clips/1/connect');
  assert.equal(info.short,'L12:1');
  for (const width of [30, 40, 70]) assert.equal(cueLabelMode(width, 20, info), 'short-only');
});

test('faders retain the target and parameter at both zoom levels', () => {
  for (const [path, full, short] of [
    ['layers/2/video/opacity','Layer 2 · Opacity','L2 OP'],
    ['layers/14/clips/1/video/opacity','Layer 14 · Clip 1 · Opacity','L14:1 OP'],
    ['groups/2/video/effects/blur/opacity','Group 2 · blur · Opacity','G2 blur OP'],
    ['video/opacity','Composition · Opacity','COMP OP'],
    ['layers/23/master','Layer 23 · Master','L23 M'],
  ]) {
    const t = describeOscTarget('/composition/' + path);
    assert.equal(t.full,full);
    assert.equal(t.short,short);
  }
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

test('group commands distinguish a column press from disconnect and status', () => {
  assert.equal(describeOscTarget('/composition/groups/1/columns/3/connect').short, 'G1:C3');
  assert.equal(describeOscTarget('/composition/groups/2/disconnectlayers').full, 'Group 2 · Ngắt group');
  assert.equal(describeOscTarget('/composition/groups/1/columns/3/connected').full, '');
});
