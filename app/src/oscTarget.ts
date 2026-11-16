// What a Resolume-style OSC address points at, for the operator.
//
// A cue's address is a technical string; the same information is worth reading at
// a glance ("Layer 2 · Column 2 · Clip 2"). Everything here is derived from the
// address itself — nothing is stored in the document, so it cannot drift.

export interface OscTargetInfo {
  /** `Layer 2 · Column 2 · Clip 2`, or '' when the address is not understood. */
  full: string;
  /** `L2 Col2 C2`, for cue blocks too narrow for the long form. */
  short: string;
  /** One pill per part, for the inspector. */
  chips: string[];
}

const EMPTY: OscTargetInfo = { full: '', short: '', chips: [] };

export function describeOscTarget(address: string): OscTargetInfo {
  const a = (address ?? '').trim();
  if (!a) return EMPTY;

  let m = a.match(/^\/composition\/layers\/(\d+)\/clips\/(\d+)\/(?:connect|disconnect)$/);
  if (m) {
    const layer = Number(m[1]);
    const column = Number(m[2]);
    return {
      full: `Layer ${layer} · Column ${column} · Clip ${column}`,
      short: `L${layer} Col${column} C${column}`,
      chips: [`Layer ${layer}`, `Column ${column}`, `Clip ${column}`],
    };
  }

  m = a.match(/^\/composition\/columns\/(\d+)\/(?:connect|disconnect)$/);
  if (m) {
    const column = Number(m[1]);
    return { full: `Column ${column}`, short: `Col${column}`, chips: [`Column ${column}`] };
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

/** Below this width a name has no room left, so the position stands in. */
export const NAME_MIN_PX = 26;

/**
 * Pick the label layout for a cue block.
 *
 * The name is what the operator reads, so it survives every width it can. The
 * clip position is the second line of a tall block, and only replaces the name
 * when the block is too narrow to show even a couple of characters of it.
 */
export function cueLabelMode(width: number, height: number, info: OscTargetInfo): CueLabelMode {
  if (height >= 30 && width >= 96 && info.full) return width >= 190 ? 'two-full' : 'two-short';
  if (width < NAME_MIN_PX && info.short) return 'short-only';
  return 'name-only';
}
