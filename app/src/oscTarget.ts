// What a Resolume-style OSC address points at, for the operator.
//
// A cue's address is a technical string; the same information is worth reading at
// a glance ("Layer 2 · Clip 2"). Everything here is derived from the
// address itself — nothing is stored in the document, so it cannot drift.

export interface OscTargetInfo {
  /** `Layer 2 · Clip 2`, or '' when the address is not understood. */
  full: string;
  /** `L2:2`, for cue blocks too narrow for the long form. */
  short: string;
  /** One pill per part, for the inspector. */
  chips: string[];
}

const EMPTY: OscTargetInfo = { full: '', short: '', chips: [] };

export function describeOscTarget(address: string): OscTargetInfo {
  const a = (address ?? '').trim();
  if (!a) return EMPTY;

  const fader = a.match(/^\/composition(?:\/(layers|groups)\/(\d+)(?:\/clips\/(\d+))?)?\/(?:video\/(?:effects\/([^/]+)\/)?(opacity)|(master))$/);
  if (fader) {
    const [, scope, index, clip, effect, opacity] = fader;
    const group = scope === 'groups';
    const chips = [scope ? `${group ? 'Group' : 'Layer'} ${index}` : 'Composition'];
    let short = scope ? `${group ? 'G' : 'L'}${index}` : 'COMP';
    if (clip) { chips.push(`Clip ${clip}`); short += `:${clip}`; }
    if (effect) { chips.push(effect); short += ' ' + effect; }
    chips.push(opacity ? 'Opacity' : 'Master');
    return { full: chips.join(' · '), short: short + (opacity ? ' OP' : ' M'), chips };
  }

  let m = a.match(/^\/composition\/layers\/(\d+)\/clips\/(\d+)\/(?:connect|disconnect)$/);
  if (m) {
    const chips = [`Layer ${Number(m[1])}`, `Clip ${Number(m[2])}`];
    return { full: chips.join(' · '), short: `L${Number(m[1])}:${Number(m[2])}`, chips };
  }

  m = a.match(/^\/composition\/groups\/([1-9]\d*)\/columns\/([1-9]\d*)\/connect$/);
  if (m) {
    const chips = [`Group ${m[1]}`, `Column ${m[2]}`];
    return { full: chips.join(' · '), short: `G${m[1]}:C${m[2]}`, chips };
  }

  m = a.match(/^\/composition\/groups\/([1-9]\d*)\/disconnectlayers$/);
  if (m) {
    return { full: `Group ${m[1]} · Ngắt group`, short: `Ngắt G${m[1]}`, chips: [`Group ${m[1]}`, 'Ngắt group'] };
  }

  m = a.match(/^\/composition\/columns\/(\d+)\/(?:connect|disconnect)$/);
  if (m) {
    const column = Number(m[1]);
    return { full: `Column ${column}`, short: `COL${column}`, chips: [`Column ${column}`] };
  }

  m = a.match(/^\/composition\/layers\/(\d+)\/(?:connect|disconnect)$/);
  if (m) {
    const layer = Number(m[1]);
    return { full: `Layer ${layer}`, short: `L${layer}`, chips: [`Layer ${layer}`] };
  }

  if (a === '/composition/disconnectall') {
    return { full: 'Ngắt tất cả clip', short: 'Ngắt tất cả', chips: ['Tất cả clip'] };
  }

  return EMPTY;
}

/** How much of a cue block's label fits, given its drawn size. */
export type CueLabelMode = 'two-full' | 'two-short' | 'short-only' | 'name-only';

/** Prefer a complete position to a clipped automatic name. */
export function cueLabelMode(width: number, height: number, info: OscTargetInfo): CueLabelMode {
  if (!info.full) return 'name-only';
  if (width < 96) return 'short-only';
  if (height >= 30) return width >= 190 ? 'two-full' : 'two-short';
  return 'name-only';
}
