// The MIDI/OSC event feed, shared by the tool panel and the monitor window.
//
// One renderer for both surfaces: the panel is the full view, the separate window
// only passes `compact` to trim margins. The polling and pause rules live in
// `useMonitorFeed`; this file only decides what a line looks like.
import { useCallback, useEffect, useReducer, useState } from 'react';

import { api } from './api';
import { initialMonitorState, pollingActive, reduceMonitor } from './monitorFeedState';

// Polling for the feed. It lives beside the component so the tools/check.sh
// wiring audit, which reads .tsx files, can see that a feed command is actually
// reachable from the UI (api.monitorLog used to be called from SidePanel.tsx).

/** Polling period. The core keeps the last 500 events; 400 ms reads a burst
 *  without fighting the timeline for the lock. */
const POLL_MS = 400;
const LIMIT = 200;

function useMonitorFeed(active: boolean) {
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
        // The reducer drops `data` while paused, so `alive` only guards unmount.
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

export default function MonitorFeed({ compact = false }: { compact?: boolean }) {
  const { state, showMidi, showOsc, setShowMidi, setShowOsc, togglePaused, clear } =
    useMonitorFeed(true);

  return (
    <div className={`monitorfeed${compact ? ' compact' : ''}`} data-testid="monitor-feed">
      <div className="monctl">
        <label className="switchrow">
          <span className={`chk ${showMidi ? 'on' : ''}`} onClick={() => setShowMidi(!showMidi)}>
            {showMidi ? '✓' : ''}
          </span>MIDI
        </label>
        <label className="switchrow">
          <span className={`chk ${showOsc ? 'on' : ''}`} onClick={() => setShowOsc(!showOsc)}>
            {showOsc ? '✓' : ''}
          </span>OSC
        </label>
        <span className="spacer" />
        {!compact && (
          <span className={`st ${state.paused ? 'off' : 'ok'}`}><i />{state.paused ? 'TẠM DỪNG' : 'ĐANG CHẠY'}</span>
        )}
        <button className="mini-btn" data-testid="monitor-pause" onClick={togglePaused}>
          {state.paused ? '▶ Tiếp' : '⏸ Tạm dừng'}
        </button>
        <button className="mini-btn danger" data-testid="monitor-clear" onClick={clear}>Xoá</button>
      </div>

      <div className="counters">
        <span>midi <b>{state.totals.midi}</b></span>
        <span>osc <b>{state.totals.osc}</b></span>
        {!compact && <><span className="spacer" /><span>mới nhất ở trên</span></>}
      </div>

      <div className="monlist" data-testid="monitor-list">
        {state.lines.map((l, i) => (
          <div key={`${l.src}-${l.t}-${i}`} className={`mline ${l.src === 'midi' ? 'm' : 'o'}`}>
            <span className="t">{l.t.toFixed(2)}</span>
            <span className="src">{l.src === 'midi' ? 'MIDI' : (l.dir === 'out' ? 'OSC→' : 'OSC←')}</span>
            <span className="v">{l.text}</span>
          </div>
        ))}
        {state.lines.length === 0 && (
          <div className="mempty">{state.paused ? 'đang tạm dừng' : 'chưa có sự kiện nào'}</div>
        )}
      </div>
    </div>
  );
}
