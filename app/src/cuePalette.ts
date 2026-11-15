// Palette and colour parsing for the cue inspector.
//
// Kept in a plain `.ts` module rather than inside the component so the behaviour
// can be tested without a DOM or a JSX transform: the palette length and the
// case-insensitive comparison are decisions, not decoration.

/**
 * The cue palette: 28 swatches, which is 70% of the 40-colour reference strip.
 *
 * A flat warm-to-cool sweep followed by a grey ramp, so an operator finds a hue
 * by position instead of reading hex codes. `#46f0b0` is the default cue colour
 * and must stay in the list.
 */
export const PALETTE_70 = [
  '#ff963a', '#ffb55c', '#ffd23f', '#ffe868', '#c6e84a', '#8fe05f', '#46f0b0', '#46d9c6',
  '#4fc9e8', '#57b8e8', '#4aa3e0', '#4a7bf0', '#6a5cf0', '#9a5cf0',
  '#c86fe0', '#e85bb0', '#f05a8a', '#ef6a6a', '#f24d45', '#c92f2f', '#ef8f8f', '#f5b9a0',
  '#ffffff', '#d9d9d9', '#b8c4d0', '#8a95a5', '#2a2f38', '#141418',
];

/**
 * Normalise a user-typed colour so `#ABC`, `abc` and `#aabbcc` compare equal.
 *
 * Returns `null` for anything that is not a 3- or 6-digit hex colour, so callers
 * can reject a half-typed value instead of writing it to the document.
 */
export function normaliseHex(v: string): string | null {
  const t = v.trim().toLowerCase();
  const short = /^#?([0-9a-f]{3})$/.exec(t);
  if (short) {
    const [r, g, b] = short[1];
    return `#${r}${r}${g}${g}${b}${b}`;
  }
  const full = /^#?([0-9a-f]{6})$/.exec(t);
  return full ? `#${full[1]}` : null;
}
