import { useEffect, useState } from 'react';
import { api, type OscBinding, type OscInEvent, type OscStatus, type RemoteAction } from './api';

// OSC input panel. Deliberately manual: the listener starts only when the
// operator presses the button. A bind failure is shown inline, never as a modal.
export default function OscPanel() {
  const [status, setStatus] = useState<OscStatus>({ state: 'off' });
  const [events, setEvents] = useState<OscInEvent[]>([]);
  const [port, setPort] = useState(7000);
  const [err, setErr] = useState('');
  const [bindings, setBindings] = useState<OscBinding[]>([]);
  const [remotes, setRemotes] = useState<RemoteAction[]>([]);
  const [newAddr, setNewAddr] = useState('/showcontrol/play');
  const [newAction, setNewAction] = useState('play');

  const refresh = async () => {
    if (!api.isTauri) return;
    try {
      setStatus(await api.oscStatus());
      const l = await api.oscLog();
      setEvents(l.recent);
      setBindings(await api.oscBindings());
      setRemotes(await api.remoteActions());
    } catch { /* core not ready */ }
  };

  useEffect(() => {
    refresh();
    const id = setInterval(refresh, 250);
    return () => clearInterval(id);
  }, []);

  const startAt = async (p: number) => {
    setErr('');
    setStatus((s) => ({ ...s, last_error: null }));
    if (!api.isTauri) { setStatus((s) => ({ ...s, state: 'listening', bind: 'mock' })); return; }
    // Probe upward for a free port. In a real rig the operator's chosen port is
    // often taken by another show app, and hunting for a free one manually is
    // exactly the friction the reference has.
    let firstError = '';
    for (let candidate = p; candidate <= p + 32; candidate++) {
      try {
        await api.oscStart('0.0.0.0', candidate);
        setPort(candidate);
        setErr('');
        setStatus((s) => ({ ...s, last_error: null }));
        await refresh();
        return;
      } catch (e) {
        const msg = String(e);
        if (!firstError) firstError = msg;
        if (!msg.includes('Address already in use')) { setErr(msg); await refresh(); return; }
      }
    }
    setErr(`${firstError} — no free port in ${p}..${p + 32}`);
    await refresh();
  };

  const toggle = async () => {
    setErr('');
    if (!api.isTauri) {
      setStatus((s) => ({ ...s, state: s.state === 'listening' ? 'stopped' : 'listening', bind: 'mock' }));
      return;
    }
    if (status.state === 'listening') { await api.oscStop(); await refresh(); return; }
    await startAt(port);
  };

  const on = status.state === 'listening';
  const listening = status.state === 'listening';
  return (
    <section className="oscin" data-testid="osc-panel">
      <header>
        <h3>OSC IN</h3>
        <button onClick={toggle} data-testid="osc-toggle" className={listening ? 'on' : ''}>
          {listening ? '● listening' : '○ start'}
        </button>
      </header>

      {status.state === 'off' && <div className="k dim">listener is off</div>}
      {listening && (
        <div className="k" data-testid="osc-status">
          {status.bind} · rx {status.received ?? 0}
          {(status.dropped ?? 0) > 0 && ` · dropped ${status.dropped}`}
          {(status.decode_errors ?? 0) > 0 && ` · bad ${status.decode_errors}`}
        </div>
      )}

      {err && <div className="msg err" data-testid="osc-error">{err}</div>}
      {status.last_error && <div className="msg err">{status.last_error}</div>}

      <div className="row">
        <label htmlFor="osc-port">port</label>
        <input id="osc-port" type="number" value={port}
               onChange={(e) => setPort(Number(e.target.value) || 7000)}
               data-testid="osc-port" />
        {!listening && (
          <button data-testid="osc-start-port" title="start on this port"
            onClick={() => startAt(port)}>▶</button>
        )}
      </div>

      <div className="bind">
        <h4>BINDINGS <span className="dim">({bindings.length})</span></h4>
        {bindings.length === 0 && (
          <div className="k dim" data-testid="no-bindings">
            none — inbound OSC cannot move the show
          </div>
        )}
        <ul className="bindlist" data-testid="osc-bindings">
          {bindings.map((b) => (
            <li key={b.address}>
              <span className="a">{b.address}</span>
              <span className="act">{b.action}</span>
              <button title="remove" onClick={async () => {
                if (api.isTauri) await api.oscUnbind(b.address);
                await refresh();
              }}>×</button>
            </li>
          ))}
        </ul>
        <div className="row">
          <input className="addr" value={newAddr} onChange={(e) => setNewAddr(e.target.value)}
                 data-testid="bind-address" placeholder="/address" />
          <select value={newAction} onChange={(e) => setNewAction(e.target.value)}
                  data-testid="bind-action">
            <option value="play">play</option>
            <option value="pause">pause</option>
            <option value="stop">stop</option>
            <option value="toggle">toggle</option>
          </select>
          <button data-testid="bind-add" onClick={async () => {
            if (api.isTauri) {
              try { await api.oscBind(newAddr, newAction); setErr(''); }
              catch (e) { setErr(String(e)); }
            }
            await refresh();
          }}>+</button>
          <button title="install /showcontrol/{play,pause,stop,toggle}" data-testid="bind-defaults"
            onClick={async () => { if (api.isTauri) await api.oscBindDefaults(); await refresh(); }}>defaults</button>
        </div>
        {remotes.length > 0 && (
          <div className="remotes" data-testid="remote-actions">
            last: {remotes[0].action}
          </div>
        )}
      </div>

      <ul className="osclog" data-testid="osc-log">
        {events.map((e, i) => (
          <li key={i}>
            <span className="t">{(e.t * 1000).toFixed(0)}ms</span>
            <span className="a">{e.address}</span>
            <span className="v">{e.args.join(' ')}</span>
          </li>
        ))}
        {events.length === 0 && listening && <li className="none">waiting for messages…</li>}
      </ul>
    </section>
  );
}
