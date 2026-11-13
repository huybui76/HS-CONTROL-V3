// Pointer-driven dragging.
//
// The app window runs with Tauri's native drag-drop enabled (Finder file drops),
// which makes WKWebView swallow HTML5 drag sessions: `dragstart` never fires and
// `drop` is never delivered. So internal drags (cue -> timeline, music -> A1) are
// driven from pointer events instead, which the OS never intercepts.
//
// The payload is module-level rather than React state because the *drop* happens
// in a different subtree (the timeline canvas) that must read it synchronously
// during its own pointerup, without waiting for a render.

export type DragPayload =
  | { kind: 'cue'; id: string; label: string }
  | { kind: 'audio'; id: string; label: string }
  | { kind: 'song'; id: string; label: string };

let current: DragPayload | null = null;
/** Client coordinates where the gesture started, for the click/drag decision. */
let origin: { x: number; y: number } | null = null;
/** Last pointer position seen while the gesture was in flight. */
let last: { x: number; y: number } | null = null;
/** True once the pointer has genuinely travelled: this is a drag, not a click. */
let dragging = false;

/** Keep the document's cursor/selection class in step with the gesture state. */
function syncBodyClass(): void {
  if (typeof document === 'undefined') return;
  document.body.classList.toggle('hs-dragging', dragging || current !== null);
}

export function beginDrag(p: DragPayload, x: number, y: number): void {
  current = p;
  origin = { x, y };
  dragging = true;
  syncBodyClass();
}
export function currentDrag(): DragPayload | null { return current; }
export function dragOrigin(): { x: number; y: number } | null { return origin; }
export function endDrag(): void {
  current = null;
  origin = null;
  last = null;
  dragging = false;
  syncBodyClass();
}

/** Arm the click-vs-drag decision without committing to a drag yet. */
export function beginGesture(x: number, y: number): void {
  origin = { x, y };
  last = { x, y };
  dragging = false;
}

/** Record where the pointer is now; returns true once it has really moved. */
export function endedGesture(x: number, y: number): boolean {
  last = { x, y };
  if (!origin) return false;
  if (!dragging
      && (Math.abs(x - origin.x) > DRAG_THRESHOLD_PX
       || Math.abs(y - origin.y) > DRAG_THRESHOLD_PX)) {
    dragging = true;
    syncBodyClass();
  }
  return dragging;
}

export function endGesture(): void {
  endDrag();
}

/** True while a press is in progress, whether or not it has become a drag. */
export function gestureActive(): boolean {
  return origin !== null;
}

/**
 * Whether the browser must be stopped from selecting text right now.
 *
 * A pointer-driven drag looks identical to "press and sweep across the screen" to
 * the browser, so without this the whole UI gets highlighted blue as the cursor
 * passes over it. Selection is allowed before a drag starts so ordinary clicks
 * still behave normally.
 */
export function shouldSuppressSelection(): boolean {
  return dragging || current !== null;
}

/** True once the pointer has moved far enough to count as a drag, not a click. */
export const DRAG_THRESHOLD_PX = 4;

export interface DropEventDetail {
  payload: DragPayload;
  clientX: number;
  clientY: number;
}

/**
 * Event name for "the pointer was released after a drag".
 *
 * Dispatched from the *source* of the drag and consumed by the timeline. Using an
 * explicit event removes any dependence on the order in which two `pointerup`
 * listeners on `window` happen to run — a bug this had when the drop silently
 * did nothing.
 */
export const DROP_EVENT = 'hs:drop';

/** Finish a drag: hand the release position to whoever accepts the drop. */
export function finishDrag(clientX: number, clientY: number): void {
  const payload = current;
  endDrag();
  if (!payload) return;
  window.dispatchEvent(new CustomEvent<DropEventDetail>(DROP_EVENT, {
    detail: { payload, clientX, clientY },
  }));
}
