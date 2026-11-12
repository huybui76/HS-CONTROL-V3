import { useCallback, useEffect, useRef, useState } from 'react';

/** Width bounds for the resizable sidebars (px). */
export const SIDEBAR_MIN = 170;
export const SIDEBAR_MAX = 280;
export const SIDEBAR_DEFAULT = 210;

const STORAGE_KEY = 'hs.sidebarWidth';

function load(): { left: number; right: number } {
  if (typeof localStorage === 'undefined') {
    return { left: SIDEBAR_DEFAULT, right: SIDEBAR_DEFAULT };
  }
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (raw) {
      const p = JSON.parse(raw) as { left?: number; right?: number };
      const clamp = (n: unknown) =>
        typeof n === 'number' && Number.isFinite(n)
          ? Math.max(SIDEBAR_MIN, Math.min(SIDEBAR_MAX, Math.round(n)))
          : SIDEBAR_DEFAULT;
      return { left: clamp(p.left), right: clamp(p.right) };
    }
  } catch { /* fall through to defaults */ }
  return { left: SIDEBAR_DEFAULT, right: SIDEBAR_DEFAULT };
}

/**
 * Shared sidebar widths + a drag handler for a vertical divider.
 *
 * The divider element must be positioned so its own x roughly tracks the
 * panel edge; the drag is purely delta-based (pointer down -> move), so it
 * works regardless of how the grid distributes the remaining space.
 */
export function useSidebarWidths() {
  const [widths, setWidths] = useState(load);
  const widthsRef = useRef(widths);
  widthsRef.current = widths;

  useEffect(() => {
    try { localStorage.setItem(STORAGE_KEY, JSON.stringify(widths)); } catch { /* private mode */ }
  }, [widths]);

  const beginResize = useCallback(
    (side: 'left' | 'right', e: React.PointerEvent<HTMLDivElement>) => {
      e.preventDefault();
      const el = e.currentTarget;
      const startX = e.clientX;
      const startW = widthsRef.current[side];
      // left sidebar: drag right = wider; right sidebar: drag right = narrower
      const sign = side === 'left' ? 1 : -1;
      el.setPointerCapture(e.pointerId);
      el.classList.add('dragging');

      const onMove = (ev: PointerEvent) => {
        const dx = ev.clientX - startX;
        const w = Math.max(SIDEBAR_MIN, Math.min(SIDEBAR_MAX, Math.round(startW + sign * dx)));
        setWidths((prev) => (prev[side] === w ? prev : { ...prev, [side]: w }));
      };
      const onUp = (ev: PointerEvent) => {
        el.removeEventListener('pointermove', onMove);
        el.removeEventListener('pointerup', onUp);
        el.removeEventListener('pointercancel', onUp);
        try { el.releasePointerCapture(ev.pointerId); } catch { /* released */ }
        el.classList.remove('dragging');
      };
      el.addEventListener('pointermove', onMove);
      el.addEventListener('pointerup', onUp);
      el.addEventListener('pointercancel', onUp);
    },
    []);

  const reset = useCallback((side: 'left' | 'right') => {
    setWidths((prev) => ({ ...prev, [side]: SIDEBAR_DEFAULT }));
  }, []);

  return { widths, beginResize, reset };
}
