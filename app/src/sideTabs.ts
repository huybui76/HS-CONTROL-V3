// Which right-hand tab is showing — and what an old saved value becomes.
//
// The MONITOR tab moved into the "Giám sát OSC" tool panel. Every existing
// install has `side.tab = "monitor"` in localStorage, and a sidebar whose saved
// tab no longer exists would either render nothing or throw, so the value is
// coerced on read rather than trusted.
export type SideTab = 'osc' | 'midi';

export function readSideTab(raw: string | null): SideTab {
  return raw === 'midi' ? 'midi' : 'osc';
}
