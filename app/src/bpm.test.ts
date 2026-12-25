import test from 'node:test';
import assert from 'node:assert/strict';
import { tempo, sections, generate, defaults } from './bpm.ts';
const bins = Array.from({ length: 3000 }, (_, i): [number, number] => [i % 50 === 0 ? 1 : 0, 0]);
test('120 BPM, offset, silence and short clips', () => {
  assert.equal(tempo(bins).bpm, 120);
  assert.equal(tempo(bins.slice(40)).phase, 0.1);
  assert.equal(tempo(bins.slice(0, 100)).bpm, 0);
  assert.equal(tempo(bins.map(() => [0, 0])).confidence, 0);
});
test('opt-in only, trimmed clip bounds, spaced events and sections', () => {
  const beats = sections(bins, 120, 0);
  assert.equal(beats[0].section, 'Intro');
  assert.equal(generate(beats, defaults, 30, 900, 'Rap', 100, 100, 0).length, 0);
  const events = generate(
    beats,
    [{ ...defaults[0], on: true, address: '/composition/layers/1/clips/1/connect' }],
    30,
    890,
    'Rap',
    100,
    100,
    0,
  );
  assert.equal(events.length, 15);
  assert.ok(events.every((e) => e.frame + e.duration <= 890));
});
test('fractional beat periods do not fold into half or third tempo', () => {
  for (const bpm of [
    60, 70, 80, 90, 98, 100, 110, 120, 125, 128, 130, 135, 140, 145, 150, 155, 160, 175, 180, 195,
  ]) {
    const series = Array.from({ length: 6000 }, (): [number, number] => [0, 0]);
    for (let i = 0; i < 6000; i += 6000 / bpm) series[Math.floor(i)] = [1, 0];
    const result = tempo(series);
    assert.ok(Math.abs(result.bpm - bpm) < 0.1, JSON.stringify({ bpm, result }));
    assert.ok(result.phase < 0.02, JSON.stringify({ bpm, result }));
  }
});
test('resync preserves the new downbeat and offset', () => {
  const beats = sections(
    bins.map(() => [1, 0]),
    120,
    1.05,
  );
  const events = generate(
    beats,
    [{ ...defaults[0], on: true, address: '/composition/layers/1/clips/1/connect' }],
    30,
    900,
    'Rap',
    100,
    100,
    0,
  );
  assert.equal(beats.find((b) => b.index === 0)?.time, 1.05);
  assert.equal(events.length, 15);
  assert.ok(events.every((e) => e.frame % 60 === 32 || e.frame % 60 === 31));
});
test('unrelated noise does not arm tempo sync', () => {
  let seed = 13;
  for (let i = 0; i < 10; i++) {
    const noise = Array.from({ length: 800 }, (): [number, number] => [
      (seed = (seed * 16807) % 2147483647) / 2147483647,
      0,
    ]);
    assert.ok(tempo(noise).confidence < 35);
  }
});
test('one FX per layer including partial overlaps, but different layers may fire together', () => {
  const beats = sections(bins, 120, 0).slice(0, 3);
  beats[1].time = 0.1;
  const rules = ['12/clips/1/connect', '12/clips/7/connect', '12/video/opacity', '14/clips/4/connect'].map(
    (path) => ({ ...defaults[0], on: true, when: '1', address: '/composition/layers/' + path }),
  );
  const events = generate(beats, rules, 30, 900, 'My Style', 100, 100, 0);
  assert.deepEqual(
    events.map((e) => [e.frame, e.address]),
    [0, 30].flatMap((f) => [0, 3].map((i) => [f, rules[i].address])),
  );
});
test('existing cue wins on partial overlap; a touching boundary is free', () => {
  const beats=sections(bins,120,0).slice(0,3);
  const rule={...defaults[0],on:true,when:'1',address:'/composition/layers/12/clips/1/connect'};
  const result=generate(beats,[rule],30,900,'My Style',100,100,0,[{layer:12,start:6,end:15}]);
  assert.deepEqual(result.map(e=>e.frame),[15,30]);
});
