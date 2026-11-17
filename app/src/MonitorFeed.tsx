// The MIDI/OSC event feed, shared by the tool panel and the monitor window.
//
// One renderer for both surfaces: the panel is the full view, the separate window
// only passes `compact` to trim margins. The polling and pause rules live in
// `useMonitorFeed`; this file only decides what a line looks like.
import { useMonitorFeed } from './useMonitorFeed';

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
