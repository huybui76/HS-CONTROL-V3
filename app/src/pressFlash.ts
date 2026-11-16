// A one-shot colour flash on a transport button.
//
// The colour language is: blue = jump to start, green = play, amber = pause,
// red = stop. The state colour (playing / paused) is persistent, but a press must
// also be acknowledged when it changes nothing — pressing Play while already
// playing still tells the operator the click landed.

export interface FlashHandles {
  /** Add the flash class, then remove it after `FLASH_MS`. */
  press: (el: HTMLElement | null, kind: FlashKind) => void;
}

export type FlashKind = 'home' | 'play' | 'pause' | 'stop';

/** How long the press colour stays before fading back. */
export const FLASH_MS = 130;

/**
 * Run `action` and flash `el` as `kind`.
 *
 * Kept as one helper so every transport button behaves identically and the timeout
 * is always cleared — a stuck flash class left a button permanently lit.
 */
export function pressWithFlash(
  el: HTMLElement | null, kind: FlashKind, action?: () => void,
): void {
  action?.();
  if (!el) return;
  // A dedicated `hit-<kind>` class, never the semantic `kind` class itself: removing
  // `play` here stripped the state class and the button lost its "playing" colour
  // until the next re-render.
  const cls = `hit-${kind}`;
  el.classList.add('hit', cls);
  // `setTimeout` off the global rather than `window.`: the helper is exercised in
  // Node, where there is no window object.
  setTimeout(() => el.classList.remove('hit', cls), FLASH_MS);
}
