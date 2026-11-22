import assert from 'node:assert/strict';
import test from 'node:test';
import { guardProjectReplacement } from './projectReplacement.ts';

test('F01 confirms an edit made before the next status poll', async () => {
  let prompted = false;
  const accepted = await guardProjectReplacement(async () => ({ dirty: true, revision: '2' }), async () => {
    prompted = true;
    return false;
  });
  assert.equal(prompted, true);
  assert.equal(accepted, null);
});

test('F01 prompts on unknown status and requires a verified revision', async () => {
  let prompted = false;
  await assert.rejects(guardProjectReplacement(async () => { throw new Error('offline'); }, async () => {
    prompted = true;
    return true;
  }), /Không xác minh/);
  assert.equal(prompted, true);
});

test('F01 keeps the revision seen before the confirmation', async () => {
  const status = { dirty: true, revision: '2' };
  let calls = 0;
  const token = await guardProjectReplacement(async () => { calls++; return { ...status }; }, async () => {
    status.revision = '3';
    return true;
  });
  assert.equal(token, '2');
  assert.equal(calls, 1);
});
