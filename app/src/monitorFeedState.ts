// The monitor feed's state, kept pure so the rules are testable without a DOM.
//
// The feed is polled, not pushed: one request every 400 ms replaces the whole
// list. That makes "pause" subtle — a response that was already in flight when
// the operator hit pause must not repopulate the list after the pause, or the
// button looks broken for one frame. The reducer is the single place that rule
// lives, and `pollingActive` is the other half: no request is made at all while
// paused or while the view is closed.
import type { MonitorLine } from './api';

export interface MonitorTotals {
  midi: number;
  osc: number;
}

export type MonitorFeedAction =
  | { type: 'data'; lines: MonitorLine[]; totals: MonitorTotals }
  | { type: 'pause' }
  | { type: 'resume' }
  | { type: 'clear' };

export interface MonitorFeedState {
  lines: MonitorLine[];
  totals: MonitorTotals;
  paused: boolean;
}

export function initialMonitorState(): MonitorFeedState {
  return { lines: [], totals: { midi: 0, osc: 0 }, paused: false };
}

/** Whether this view should be polling right now. */
export function pollingActive(active: boolean, paused: boolean): boolean {
  return active && !paused;
}

export function reduceMonitor(state: MonitorFeedState, action: MonitorFeedAction): MonitorFeedState {
  switch (action.type) {
    case 'data':
      // A response that lands after the pause is stale by definition.
      if (state.paused) return state;
      return { ...state, lines: action.lines, totals: action.totals };
    case 'pause':
      return state.paused ? state : { ...state, paused: true };
    case 'resume':
      return state.paused ? { ...state, paused: false } : state;
    case 'clear':
      return { ...state, lines: [], totals: { midi: 0, osc: 0 } };
  }
}
