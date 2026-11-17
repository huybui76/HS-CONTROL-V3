// Polling for the monitor feed, in one place.
//
// Both the tool panel and the separate monitor window render the same list, and
// each ones polls on its own: two views must be able to pause independently, and
// a closed window must stop its own interval without touching the other.
// `active` is what each view passes (`!hidden`, `mounted`), so the effect is the
// only thing that decides whether a timer exists.
import { useCallback, useEffect, useReducer, useState } from 'react';

import { api } from './api';
import { initialMonitorState, pollingActive, reduceMonitor, type MonitorFeedState } from './monitorFeedState';

/** Polling period. The core keeps the last 500 events; 400 ms is fast enough to
 *  read a burst and slow enough not to fight the timeline for the lock. */
const POLL_MS = 400;
const LIMIT = 200;

export interface MonitorFeedControls {
  state: MonitorFeedState;
  showMidi: boolean;
  showOsc: boolean;
  setShowMidi: (v: boolean) => void;
  setShowOsc: (v: boolean) => void;
  togglePaused: () => void;
  clear: () => void;
}

export function useMonitorFeed(active: boolean): MonitorFeedControls {
  const [state, dispatch] = useReducer(reduceMonitor, undefined, initialMonitorState);
  const [showMidi, setShowMidi] = useState(true);
  const [showOsc, setShowOsc] = useState(true);

  useEffect(() => {
    if (!pollingActive(active, state.paused)) return;
    let alive = true;
    const tick = async () => {
      if (!api.isTauri) return;
      try {
        const r = await api.monitorLog(showMidi, showOsc, LIMIT);
        // The dispatch is what makes a late response harmless: the reducer
        // drops `data` while paused, so `alive` here only guards the unmount.
        if (!alive) return;
        dispatch({ type: 'data', lines: r.lines, totals: { midi: r.midi_total, osc: r.osc_total } });
      } catch { /* the core may be restarting; the next tick retries */ }
    };
    void tick();
    const id = window.setInterval(tick, POLL_MS);
    return () => { alive = false; window.clearInterval(id); };
  }, [active, state.paused, showMidi, showOsc]);

  const togglePaused = useCallback(() => {
    dispatch({ type: state.paused ? 'resume' : 'pause' });
  }, [state.paused]);

  const clear = useCallback(() => {
    // Clear the view immediately, then ask the core to forget its ring buffer:
    // the next poll would otherwise bring every cleared line straight back.
    dispatch({ type: 'clear' });
    if (api.isTauri) void api.clearMonitor().catch(() => { /* view already cleared */ });
  }, []);

  return { state, showMidi, showOsc, setShowMidi, setShowOsc, togglePaused, clear };
}
