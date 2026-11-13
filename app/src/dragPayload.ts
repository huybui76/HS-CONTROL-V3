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

export function beginDrag(p: DragPayload, x: number, y: number): void {
  current = p;
  origin = { x, y };
}
export function currentDrag(): DragPayload | null { return current; }
export function dragOrigin(): { x: number; y: number } | null { return origin; }
export function endDrag(): void { current = null; origin = null; }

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
