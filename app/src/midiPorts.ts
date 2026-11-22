// Which MIDI inputs to listen to.
//
// The default is "all of them": a controller that is plugged in should work
// without being armed by hand. The operator only marks the ports they do not
// want, and that short list is what survives a restart. Storing the exclusions
// rather than the selection also means a keyboard plugged in later is picked up
// on the next scan instead of staying silent until someone notices a checkbox.

export const MIDI_EXCLUDED_KEY = 'midi.excluded';

export function readExcluded(raw: string | null | undefined): string[] {
  try {
    const v = JSON.parse(String(raw ?? '[]'));
    return Array.isArray(v) ? v.filter((x): x is string => typeof x === 'string') : [];
  } catch {
    return [];
  }
}

/** The ports to arm: everything available, minus what the operator excluded. */
export function portsToArm(available: string[], excluded: string[]): string[] {
  const skip = new Set(excluded);
  return available.filter((p) => !skip.has(p));
}

/** The exclusion list after clicking `name`: on becomes off and the reverse. */
export function toggleExcluded(excluded: string[], name: string): string[] {
  return excluded.includes(name) ? excluded.filter((p) => p !== name) : [...excluded, name];
}
