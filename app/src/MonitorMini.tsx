// The monitor window: the only surface for the MIDI/OSC feed, sized for a second
// screen.
//
// It is a view, not a second application: `MonitorFeed` polls the one core and
// owns no show state. Closing the window destroys it (rather than hiding it), so
// its 400 ms interval dies with it; `monitor_toggle` builds a fresh one next time.
import { useState } from 'react';

import { api } from './api';
import MonitorFeed from './MonitorFeed';

export default function MonitorMini() {
  const [pinned, setPinned] = useState(false);

  return (
    <div className="monmini" data-testid="monitor-window">
      <header className="monmini-head">
        <span className="dot-blue" />
        <b>GIÁM SÁT</b>
        <span className="spacer" />
        <button className={`m2-pin ${pinned ? 'on' : ''}`}
                data-testid="mon-pin"
                title={pinned ? 'Đang ghim' : 'Ghim cửa sổ'}
                onClick={async () => {
                  const v = !pinned;
                  setPinned(v);
                  if (api.isTauri) await api.monitorSetPinned(v);
                }}>📌</button>
        <button className="minipanel-x" data-testid="mon-close" title="Đóng cửa sổ"
                onClick={() => {
                  // Ask the shell to destroy the window. The JS core API is not
                  // granted to this window (its capability only lists "main"), and
                  // destroy-by-command also bypasses the dirty-project close veto,
                  // which exists for the show document, not for a diagnostic.
                  if (api.isTauri) void api.monitorToggle(false);
                }}>✕</button>
      </header>
      <div className="monmini-body">
        <MonitorFeed />
      </div>
    </div>
  );
}
