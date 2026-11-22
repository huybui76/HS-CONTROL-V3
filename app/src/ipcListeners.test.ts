import assert from 'node:assert/strict';
import test from 'node:test';
import { ipcListeners } from './ipcListeners.ts';

function fakeListen() {
  const removed: string[] = [];
  let register!: (off: () => void) => void;
  const registration = new Promise<() => void>(resolve => { register = resolve; });
  return { registration, removed, resolve: (name: string) => register(() => removed.push(name)) };
}

test('F05 unregisters IPC and drag/drop listeners that resolve after unmount', async () => {
  const scope = ipcListeners();
  const listen = fakeListen();
  const drag = fakeListen();
  const inflight = [scope.track(listen.registration), scope.track(drag.registration)];
  scope.dispose();
  listen.resolve('ipc');
  drag.resolve('drag');
  await Promise.all(inflight);
  assert.deepEqual(listen.removed, ['ipc']);
  assert.deepEqual(drag.removed, ['drag']);
});

test('F05 each StrictMode setup and cleanup owns exactly one registration', async () => {
  const first = ipcListeners();
  const old = fakeListen();
  const pending = first.track(old.registration);
  first.dispose();

  const second = ipcListeners();
  const current = fakeListen();
  const active = second.track(current.registration);
  current.resolve('current');
  await active;
  old.resolve('old');
  await pending;
  assert.deepEqual(old.removed, ['old']);
  assert.deepEqual(current.removed, []);
  second.dispose();
  second.dispose();
  assert.deepEqual(current.removed, ['current']);
});
