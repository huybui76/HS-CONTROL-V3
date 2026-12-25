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

/** Keep the endpoints anchored and interior points in their time order. */
export function moveEnvelopePoint(
  points: EnvPointDto[], index: number, at: number, milli: number, lastFrame: number,
): EnvPointDto[] {
  const point = points[index];
  const lower = index > 0 ? points[index - 1].at + 1 : 0;
  const upper = Math.min(lastFrame, (points[index + 1]?.at ?? 0) - 1);
  const frame = index > 0 && index < points.length - 1 && lower <= upper
    ? Math.min(upper, Math.max(lower, Math.round(at))) : point.at;
  return points.map((p, i) => i === index
    ? { at: frame, value_milli: Math.min(1000, Math.max(0, Math.round(milli))) }
    : p);
}

interface EnvelopeSegment {
  control1: EnvPointDto;
  control2: EnvPointDto;
  end: EnvPointDto;
}

/** Monotone Hermite tangents matching showcore's envelope_value. */
export function envelopeCurve(points: EnvPointDto[], lastFrame: number) {
  if (points.length === 0) return null;
  const ordered = points.some((p, i) => i > 0 && p.at <= points[i - 1].at)
    ? normaliseEnvelope(points).filter((p, i, sorted) => sorted[i + 1]?.at !== p.at)
    : points;
  const first = ordered[0];
  const segments: EnvelopeSegment[] = [];
  const secant = (i: number) => {
    const a = ordered[i], b = ordered[i + 1];
    const span = b.at - a.at;
    return { span, slope: (b.value_milli - a.value_milli) / span };
  };
  const tangent = (lo: ReturnType<typeof secant>, hi: ReturnType<typeof secant>) => {
    if (lo.slope * hi.slope <= 0) return 0;
    const w0 = 2 * hi.span + lo.span, w1 = hi.span + 2 * lo.span;
    return (w0 + w1) / (w0 / lo.slope + w1 / hi.slope);
  };

  for (let i = 0; i + 1 < ordered.length && ordered[i].at < lastFrame; i++) {
    const a = ordered[i], b = ordered[i + 1], line = secant(i);
    const m0 = i === 0 ? line.slope : tangent(secant(i - 1), line);
    const m1 = i + 2 === ordered.length ? line.slope : tangent(line, secant(i + 1));
    const c = { at: a.at + line.span / 3, value_milli: a.value_milli + m0 * line.span / 3 };
    const d = { at: b.at - line.span / 3, value_milli: b.value_milli - m1 * line.span / 3 };
    if (b.at <= lastFrame) {
      segments.push({ control1: c, control2: d, end: b });
      continue;
    }
    // Split the Bézier at the playable end so trimmed cues keep their original
    // shape, including the influence of keyframes just outside the window.
    const t = (lastFrame - a.at) / line.span;
    const mix = (x: EnvPointDto, y: EnvPointDto): EnvPointDto => ({
      at: x.at + (y.at - x.at) * t,
      value_milli: x.value_milli + (y.value_milli - x.value_milli) * t,
    });
    const ac = mix(a, c), cd = mix(c, d), db = mix(d, b);
    const acd = mix(ac, cd);
    segments.push({ control1: ac, control2: acd,
      end: { at: lastFrame, value_milli: mix(acd, mix(cd, db)).value_milli } });
  }
  return { first, segments };
}

/** Finish even when the pointer moves outside the graph before it is released. */
export function trackEnvelopeDrag(
  pointerId: number,
  onMove: (event: PointerEvent) => void,
  onFinish: (commit: boolean) => void,
): () => void {
  const move = (event: PointerEvent) => {
    if (event.pointerId === pointerId && (event.buttons & 1)) onMove(event);
  };
  const end = (event: PointerEvent) => {
    if (event.pointerId !== pointerId) return;
    cleanup();
    onFinish(event.type === 'pointerup');
  };
  const blur = () => {
    cleanup();
    onFinish(false);
  };
  const cleanup = () => {
    window.removeEventListener('pointermove', move);
    window.removeEventListener('pointerup', end);
    window.removeEventListener('pointercancel', end);
    window.removeEventListener('blur', blur);
  };
  window.addEventListener('pointermove', move);
  window.addEventListener('pointerup', end);
  window.addEventListener('pointercancel', end);
  window.addEventListener('blur', blur);
  return cleanup;
}

/** Simplify against the same Hermite interpolation used by the player.
 * Each pass adds at most one worst offender per span. Retained points can
 * still have different tangents, so check inside the original spans too. */
export function simplifyEnvelope(points: EnvPointDto[], tolerance: number): EnvPointDto[] {
  if (tolerance <= 0 || points.length < 3 ||
      points.some((p,i) => i && p.at <= points[i-1].at)) return points;
  const end = points[points.length-1].at;
  const source = envelopeCurve(points, end)!.segments;
  const keep = points.map(({value_milli:v},i) => {
    if (!i || i === points.length-1) return true;
    const a = v-points[i-1].value_milli, b = points[i+1].value_milli-v;
    return a*b <= 0 && (a !== 0 || b !== 0);
  });
  function value(a: EnvPointDto, s: EnvelopeSegment, at: number) {
    const t = (at-a.at)/(s.end.at-a.at), u = 1-t;
    return u*u*u*a.value_milli + 3*u*u*t*s.control1.value_milli +
      3*u*t*t*s.control2.value_milli + t*t*t*s.end.value_milli;
  }
  // Bound work for pathological data, falling back to the original.
  for (let pass=0; pass<48; pass++) {
    const indices = points.flatMap((_,i) => keep[i] ? [i] : []);
    if (indices.length === points.length) return points;
    const reduced = indices.map(i => points[i]);
    const candidate = envelopeCurve(reduced, end)!.segments;
    let changed = false;
    for (let k=0; k<candidate.length; k++) {
      const lo = indices[k], hi = indices[k+1];
      let worst = tolerance, split = -1;
      for (let i=lo; i<hi; i++) {
        const a = points[i], span = points[i+1].at-a.at;
        const delta = (at:number) => value(a,source[i],at)-value(points[lo],candidate[k],at);
        let error = Math.abs(delta(a.at));
        if (span > 1) {
          // A cubic difference lies inside the hull of its four control values.
          const b = a.at+span, v0 = delta(a.at), v3 = delta(b);
          const m = 27*delta(a.at+span/3)-8*v0-v3;
          const n = 27*delta(b-span/3)-v0-8*v3;
          error = Math.max(error,Math.abs(v3),Math.abs(2*m-n)/18,Math.abs(2*n-m)/18);
        }
        if (error > worst) { worst = error; split = i; }
      }
      if (split < 0) continue;
      if (hi-lo > 1) keep[Math.max(lo+1,split)] = true;
      else {
        // An unchanged interval can still be influenced by either neighbour.
        if (lo>0) keep[lo-1] = true;
        if (hi+1<points.length) keep[hi+1] = true;
      }
      changed = true;
    }
    if (!changed) return reduced;
  }
  return points;
}
