// The envelope editor's normalisation, tested directly.
//
// What the operator draws and what the scheduler reads must be the same value:
// points in frame order, offsets inside the block, values inside 0..1000. Getting
// this wrong is silent — the curve still draws, it just sends something else.
import { test } from 'node:test';
import assert from 'node:assert/strict';

import { editEnvelope, envelopeCurve, normaliseEnvelope } from './envelope.ts';

test('points are sorted by frame', () => {
  const out = normaliseEnvelope([
    { at: 30, value_milli: 500 },
    { at: 0, value_milli: 100 },
    { at: 10, value_milli: 200 },
  ]);
  assert.deepEqual(out.map((p) => p.at), [0, 10, 30]);
});

test('values are clamped into 0..1000', () => {
  const out = normaliseEnvelope([
    { at: 0, value_milli: -20 },
    { at: 5, value_milli: 4000 },
  ]);
  assert.deepEqual(out.map((p) => p.value_milli), [0, 1000]);
});

test('fractional input is rounded to whole frames and millis', () => {
  const out = normaliseEnvelope([{ at: 10.7, value_milli: 499.6 }]);
  assert.deepEqual(out, [{ at: 11, value_milli: 500 }]);
});

test('negative offsets are pulled to the block start', () => {
  const out = normaliseEnvelope([{ at: -12, value_milli: 300 }]);
  assert.deepEqual(out, [{ at: 0, value_milli: 300 }]);
});

test('an empty envelope stays empty', () => {
  assert.deepEqual(normaliseEnvelope([]), []);
});

test('a click inserts a point and a drag edits the point under the hand', () => {
  const start = [{ at: 10, value_milli: 200 }];
  const added = editEnvelope(start, null, 20, 999);
  assert.deepEqual(added, [{ at: 10, value_milli: 200 }, { at: 20, value_milli: 999 }]);
  const moved = editEnvelope(added, 1, 20, -5);
  assert.deepEqual(moved, [{ at: 10, value_milli: 200 }, { at: 20, value_milli: 0 }]);
  assert.deepEqual(start, [{ at: 10, value_milli: 200 }], 'the input is never mutated');
});

test('an edit keeps the curve in frame order', () => {
  const out = editEnvelope([{ at: 10, value_milli: 1 }, { at: 30, value_milli: 3 }], null, 20, 2);
  assert.deepEqual(out.map((p) => p.at), [10, 20, 30]);
});

test('the rendered cubic matches playback through a rounded peak and clipped ending', () => {
  const points = [
    { at: 0, value_milli: 0 }, { at: 4, value_milli: 800 },
    { at: 8, value_milli: 800 }, { at: 12, value_milli: 0 },
  ];
  const curve = envelopeCurve(points, 10)!;
  const [rise, plateau, fall] = curve.segments;
  // Cubic Bézier at t=0.5, corresponding to frame 2.
  assert.equal(Math.round((curve.first.value_milli + 3 * rise.control1.value_milli
    + 3 * rise.control2.value_milli + rise.end.value_milli) / 8), 500);
  assert.equal(plateau.control1.value_milli, 800);
  assert.equal(plateau.control2.value_milli, 800);
  assert.equal(fall.end.at, 10);
  assert.equal(Math.round(fall.end.value_milli), 500);
  assert.equal(points[3].at, 12, 'clipping the view preserves the source keyframe');
});

test('linear legacy ramps and pre-roll remain visible when trimmed', () => {
  const points = [{ at: 60, value_milli: 1000 }, { at: 0, value_milli: 0 }];
  const curve = envelopeCurve(points, 29)!;
  assert.equal(Math.round(curve.segments[0].end.value_milli), 483);
  assert.equal(envelopeCurve([{ at: 34, value_milli: 750 }], 20)?.first.value_milli, 750);
});

import { simplifyEnvelope } from './envelope.ts';

test('simplification preserves extrema and bounds playback error on every frame', () => {
  const input = Array.from({length:250},(_,i)=>({
    at: i*2+Math.floor(i/5), value_milli: Math.round(480+420*Math.sin(i*.12)+20*Math.sin(i*.8)),
  }));
  const before = structuredClone(input);
  const sample = (points: typeof input) => {
    const values = [points[0].value_milli];
    let a = points[0];
    for (const {control1:c,control2:d,end:b} of envelopeCurve(points,points.at(-1)!.at)!.segments) {
      for(let f=a.at+1; f<=b.at; f++) {
        const t=(f-a.at)/(b.at-a.at), u=1-t;
        values.push(Math.round(u**3*a.value_milli+3*t*u*u*c.value_milli+3*u*t*t*d.value_milli+t**3*b.value_milli));
      }
      a=b;
    }
    return values;
  };
  const original=sample(input);
  for (const tolerance of [10,30,50]) {
    const output=simplifyEnvelope(input,tolerance);
    assert.ok(output.length<input.length);
    const values=sample(output);
    assert.equal(values.length,original.length);
    assert.ok(values.every((v,i)=>Math.abs(v-original[i])<=tolerance));
    input.forEach((p,i)=>{
      if (!i || i===input.length-1 ||
        (p.value_milli-input[i-1].value_milli)*(p.value_milli-input[i+1].value_milli)>0)
        assert.ok(output.includes(p));
    });
  }
  assert.deepEqual(input,before);
  assert.deepEqual(simplifyEnvelope(input,0),before);
});
