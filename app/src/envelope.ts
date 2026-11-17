// Envelope normalisation, shared by the editor and its tests.
//
// An envelope is stored in the document, sent by the scheduler and drawn by the
// canvas; all three must agree. Keeping the rule in one pure function is what makes
// that checkable without a React tree.
import type { EnvPointDto } from './api';

/** The smallest point count a curve can have before it says nothing. */
export function normaliseEnvelope(points: EnvPointDto[]): EnvPointDto[] {
  return [...points]
    .map((p) => ({
      at: Math.max(0, Math.round(p.at)),
      value_milli: Math.min(1000, Math.max(0, Math.round(p.value_milli))),
    }))
    .sort((a, b) => a.at - b.at);
}

/**
 * Points after one editing gesture.
 *
 * `index === null` inserts a new point at (`at`, `milli`); otherwise it replaces
 * that point's value. Both go through `normaliseEnvelope`, so a hand-edited curve
 * and a recorded one stay the same kind of value.
 */
export function editEnvelope(
  points: EnvPointDto[],
  index: number | null,
  at: number,
  milli: number,
): EnvPointDto[] {
  const next = index === null
    ? [...points, { at, value_milli: milli }]
    : points.map((p, i) => (i === index ? { at, value_milli: milli } : p));
  return normaliseEnvelope(next);
}
