import { test } from 'node:test';
import assert from 'node:assert/strict';
import { FLASH_MS, pressWithFlash } from './pressFlash.ts';

/** Minimal element stub: the helper only touches classList. */
function stub() {
  const classes = new Set<string>();
  return {
    classList: {
      add: (...c: string[]) => c.forEach((x) => classes.add(x)),
      remove: (...c: string[]) => c.forEach((x) => classes.delete(x)),
      has: (c: string) => classes.has(c),
    },
    classes,
  } as unknown as HTMLElement & { classes: Set<string> };
}

test('pressing flashes the colour and runs the action', () => {
  const el = stub();
  let ran = 0;
  pressWithFlash(el, 'play', () => { ran++; });
  assert.equal(ran, 1);
  assert.ok((el as unknown as { classes: Set<string> }).classes.has('hit'));
  assert.ok((el as unknown as { classes: Set<string> }).classes.has('hit-play'),
            'the flash class names the kind, so the state class is left alone');
});

test('the flash never removes the semantic class it flashes', () => {
  const el = stub();
  (el as unknown as { classList: { add: (...c: string[]) => void } }).classList.add('play', 'on');
  pressWithFlash(el, 'play');
  const classes = (el as unknown as { classes: Set<string> }).classes;
  // After the flash times out, `play` and `on` must still be there.
  return new Promise<void>((resolve) => setTimeout(() => {
    assert.ok(!classes.has('hit'), 'the flash is gone');
    assert.ok(classes.has('play'), 'the state class survives');
    assert.ok(classes.has('on'), 'the state modifier survives');
    resolve();
  }, 200));
});

test('the flash reports its own length', () => {
  assert.equal(FLASH_MS, 130);
});

test('a missing element still runs the action', () => {
  let ran = 0;
  pressWithFlash(null, 'stop', () => { ran++; });
  assert.equal(ran, 1);
});
