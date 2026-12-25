// RMS and bass energy in 10 ms windows. No microphone samples enter the section model.
export type Bin = [number, number];
export function tempo(bins: Bin[]) {
  const empty = { bpm: 0, confidence: 0, phase: 0 };
  if (bins.length < 300) return empty;
  const flux = bins.map(([v, b], i) =>
    Math.max(0, v + b - (bins[i - 2]?.[0] ?? 0) - (bins[i - 2]?.[1] ?? 0)),
  );
  const mean = flux.reduce((s, v) => s + v, 0) / flux.length;
  if (mean < 0.00001) return empty;
  const x = flux.map((v) => Math.min(8, Math.max(0, v / mean - 1)));
  // Remove the noise floor so uncorrelated transients cannot lock BPM Sync.
  const floor = x.reduce((s, v) => s + v, 0) / x.length;
  const corr = (lag: number) => {
    let ab = 0,
      aa = 0,
      bb = 0;
    for (let i = lag; i < x.length; i++) {
      const a = x[i] - floor,
        b = x[i - lag] - floor;
      ab += a * b;
      aa += a * a;
      bb += b * b;
    }
    return ab / Math.sqrt(aa * bb || 1);
  };
  let best = 0,
    period = 0;
  // A beat at 160 BPM alternates 37 and 38 bins. Combine adjacent
  // peaks before comparing with the deceptively clean 75-bin octave.
  const peaks = Array.from({ length: 103 }, (_, lag) => (lag < 29 ? 0 : corr(lag)));
  for (let lag = 30; lag <= 100; lag++) {
    const side = Math.max(peaks[lag - 1], peaks[lag + 1]);
    const score = Math.min(1, peaks[lag] + side * 0.94) * (1 - (0.16 * (lag - 30)) / 70);
    if (peaks[lag] >= side && score > best) {
      best = score;
      period = lag;
    }
  }
  if (best < 0.22) return empty;
  // Refine over several bars, then fit phase to the entire grid.
  const multiple = Math.min(24, Math.floor(x.length / (period * 2)));
  let peak = 0,
    lag = period * multiple;
  for (let j = Math.round(lag - multiple / 2); j <= period * multiple + multiple / 2; j++) {
    const value = corr(j);
    if (value > peak) {
      peak = value;
      lag = j;
    }
  }
  if (peak > best * 0.45) {
    const left = Math.max(0, corr(lag - 1)),
      right = Math.max(0, corr(lag + 1));
    period = (lag + (right - left) / (peak + left + right)) / multiple;
  }
  const votes = new Float64Array(Math.ceil(period));
  x.forEach((v, i) => {
    votes[Math.floor(i % period)] += v;
  });
  const phase = votes.indexOf(Math.max(...votes));
  return {
    bpm: 6000 / period,
    confidence: Math.round(100 * best),
    phase: phase >= period - 2 ? 0 : phase / 100,
  };
}
export type Beat = { time: number; index: number; energy: number; bass: number; section: string };
export function sections(bins: Bin[], bpm: number, phase: number): Beat[] {
  if (!(bpm >= 30 && bpm <= 400)) return [];
  const step = 60 / bpm,
    beats: Beat[] = [];
  const firstBeat = Math.ceil(-phase / step);
  for (let index = firstBeat; index < firstBeat + bins.length; index++) {
    const time = phase + index * step;
    if (time >= bins.length / 100) break;
    const slice = bins.slice(Math.round(time * 100), Math.round((time + step) * 100));
    if (!slice.length) break;
    const energy = Math.sqrt(slice.reduce((s, [v]) => s + v * v, 0) / slice.length);
    beats.push({ time, index, energy, bass: Math.max(...slice.map((b) => b[1])), section: '' });
  }
  const max = beats.reduce((m, b) => Math.max(m, b.energy), 1e-6);
  const bass = beats.reduce((m, b) => Math.max(m, b.bass), 1e-6);
  for (const b of beats) {
    b.energy /= max;
    b.bass /= bass;
  }
  // Fit three local energy clusters (1D k-means) to four-beat bars.
  const bars: number[] = [];
  for (let i = 0; i < beats.length; i += 4) {
    const bar = beats.slice(i, i + 4);
    bars.push(bar.reduce((s, b) => s + 0.75 * b.energy + 0.25 * b.bass, 0) / bar.length);
  }
  let centers = [0.15, 0.5, 0.85];
  const classify = (v: number) =>
    centers.reduce((k, c, j) => (Math.abs(c - v) < Math.abs(centers[k] - v) ? j : k), 0);
  for (let i = 0; i < 10; i++) {
    const groups = centers.map(() => [] as number[]);
    bars.forEach((v) => groups[classify(v)].push(v));
    centers = groups.map((g, j) => (g.length ? g.reduce((s, v) => s + v, 0) / g.length : centers[j]));
  }
  bars.forEach((v, i) => {
    const section =
      i === 0
        ? 'Intro'
        : classify(v) === 0
          ? 'Break'
          : classify(v) === 2 && v - bars[i - 1] > 0.14
            ? 'Drop'
            : bars[i + 1] > v + 0.08
              ? 'Build Up'
              : Math.abs(v - bars[i - 1]) > 0.2
                ? 'Transition'
                : 'Verse';
    beats.slice(i * 4, i * 4 + 4).forEach((b) => (b.section = section));
  });
  return beats;
}
export const styles = ['My Style', 'EDM', 'Rap', 'Pop', 'Ballad'];
export type Rule = {
  name: string;
  address: string;
  mode: 'trigger' | 'hold' | 'float';
  when: string;
  level: number;
  on: boolean;
};
export const defaults: Rule[] = [
  'Shine',
  'Wiper',
  'Opacity',
  'Zoom',
  'Glow',
  'RGB Shift',
  'Shake',
  'Strobe',
  'Blackout',
].map((name, i) => ({
  name,
  address: '',
  mode: i === 2 ? 'float' : i >= 7 ? 'hold' : 'trigger',
  when: ['4', 'Transition', 'Bass', 'Kick', '8', '16', 'Drop', 'Drop', 'Break'][i],
  level: 65,
  on: false,
}));
export function layerOf(address: string) {
  return Number(/^\/composition\/layers\/(\d+)\//.exec(address)?.[1] ?? 0);
}
export type Occupied = { layer: number; start: number; end: number };
export function generate(
  beats: Beat[],
  rules: Rule[],
  fps: number,
  length: number,
  style: string,
  density: number,
  intensity: number,
  variation: number,
  occupied: Occupied[] = [],
) {
  const pace = [1, 0.5, 1, 1.5, 2][styles.indexOf(style)] ?? 1;
  const last = new Map<string, number>();
  // Half-open frame ranges. Original cues win, then earlier rules on a tie.
  const busyUntil = new Map<number, number>();
  const reserved = [...occupied].sort((a, b) => a.start - b.start);
  let cursor = 0;
  const events = [];
  for (const [i, b] of beats.entries()) {
    if (b.energy < 0.04) continue;
    const frame = Math.round(b.time * fps);
    for (const [j, r] of rules.entries()) {
      if (!r.on || !r.address) continue;
      const change = b.section !== beats[i - 1]?.section;
      const match =
        r.when === 'Bass'
          ? b.bass > 0.65
          : r.when === 'Kick'
            ? b.bass > 0.72 && b.bass > (beats[i - 1]?.bass ?? 0) + 0.12
            : r.when === 'Transition'
              ? change && i > 0
              : Number(r.when)
                ? b.index % Math.max(1, Math.round((Number(r.when) * pace * 100) / density)) === 0
                : change && b.section === r.when;
      const critical = ['Strobe', 'Blackout'].includes(r.name);
      if (
        !match ||
        frame - (last.get(r.address) ?? -Infinity) <
          (critical ? fps * 8 : Math.max(3, (fps * pace * 12) / density))
      )
        continue;
      if ((i * 31 + j * 47) % 101 < variation * (1 - b.energy) * 0.7) continue;
      const duration = Math.min(length - frame, Math.max(3, Math.round(fps * (critical ? 0.12 : 0.22))));
      if (duration < 3) continue;
      const layer = layerOf(r.address);
      while (cursor < reserved.length && reserved[cursor].start < frame + duration) {
        const span = reserved[cursor++];
        busyUntil.set(span.layer, Math.max(span.end, busyUntil.get(span.layer) ?? 0));
      }
      if (!layer || frame < (busyUntil.get(layer) ?? 0)) continue;
      const level = Math.round(
        Math.min(1, (((r.level / 100) * intensity) / 100) * (0.5 + 0.5 * b.energy)) * 1000,
      );
      if (!level) continue;
      events.push({ ...r, level, frame, duration, section: b.section });
      if (events.length > 5000) return events;
      busyUntil.set(layer, frame + duration);
      last.set(r.address, frame + duration);
    }
  }
  return events;
}
