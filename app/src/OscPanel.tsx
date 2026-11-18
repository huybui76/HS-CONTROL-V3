import { useEffect, useState } from 'react';
import { api, type OscBinding, type OscInEvent, type OscStatus, type RemoteAction } from './api';
import { portToBind, boundPort, describeBindError, portDisplayText } from './oscPort';

// OSC input panel. Deliberately manual: the listener starts only when the
// operator presses the button. A bind failure is shown inline, never as a modal.
export default function OscPanel() {
  const [status, setStatus] = useState<OscStatus>({ state: 'off' });
  const [events, setEvents] = useState<OscInEvent[]>([]);
  // The port is kept as text, not a number: a half-typed value must not become 7000
  // under the cursor, and the operator must be able to see what they typed.
  const [portText, setPortText] = useState('7000');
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

  /**
   * Start listening on exactly the port in the field.
   *
   * There is no "next free port" fallback. The port is half of a route — Resolume
   * sends to a fixed port — so binding a different one produces a listener that
   * reports success and receives nothing. When the port is taken, that is the
   * answer, and the operator is told which program is in the way.
   */
  const startAt = async (p: number) => {
    setErr('');
    setStatus((s) => ({ ...s, last_error: null }));
    if (!api.isTauri) { setStatus((s) => ({ ...s, state: 'listening', bind: `0.0.0.0:${p}` })); return; }
    try {
      await api.oscStart('0.0.0.0', p);
      setPortText(String(p));
      await refresh();
    } catch (e) {
      setErr(describeBindError(p, String(e)));
      await refresh();
    }
  };

  const toggle = async () => {
    setErr('');
    if (!api.isTauri) {
      setStatus((s) => ({ ...s, state: s.state === 'listening' ? 'stopped' : 'listening', bind: 'mock' }));
      return;
    }
    if (status.state === 'listening') { await api.oscStop(); await refresh(); return; }
    const p = portToBind(portText);
    if (p === null) { setErr('Cổng phải là số từ 1 đến 65535.'); return; }
    await startAt(p);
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
          {(status.filtered ?? 0) > 0 && (
            <span title="Resolume phát lại các fader .../position mỗi frame; show không bao giờ dùng chúng nên bị bỏ ngay khi nhận.">
              {` · bỏ qua ${status.filtered} telemetry`}
            </span>
          )}
        </div>
      )}

      {err && <div className="msg err" data-testid="osc-error">{err}</div>}
      {status.last_error && <div className="msg err">{status.last_error}</div>}

      <div className="row">
        <label htmlFor="osc-port">port</label>
        <input id="osc-port" type="text" inputMode="numeric"
               value={portDisplayText(portText, status.bind, listening)}
               onChange={(e) => setPortText(e.target.value.replace(/\D/g, ''))}
               disabled={listening}
               title={listening
                 ? `Đang nghe trên cổng ${boundPort(status.bind) ?? '?'}`
                 : 'Cổng nhận OSC. Phải khớp cổng Resolume gửi tới.'}
               data-testid="osc-port" />
        {!listening && (
          <button data-testid="osc-start-port" title="Mở cổng này"
            onClick={() => {
              const p = portToBind(portText);
              if (p === null) { setErr('Cổng phải là số từ 1 đến 65535.'); return; }
              void startAt(p);
            }}>▶</button>
        )}
      </div>

      {/* Bindings are the *only* way an inbound address is allowed to move the
          show. Receiving a message is not acting on it: without a binding it is
          logged and dropped, which is why an empty BINDINGS list looks like "OSC
          is not working" when in fact it is working exactly as designed. */}
      <div className="bind">
        <h4 title="Mỗi dòng nối một địa chỉ OSC với một hành động của show">BINDINGS <span className="dim">({bindings.length})</span></h4>
        {bindings.length === 0 && (
          <div className="k dim" data-testid="no-bindings">
            Chưa có liên kết nào — tin OSC đến vẫn được nhận và ghi vào MONITOR,
            nhưng không điều khiển được show. Thêm một địa chỉ ở dưới để nối nó
            với một hành động. Telemetry .../position của Resolume không nhận.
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
          <button data-testid="bind-add" title="Nối địa chỉ này với hành động đã chọn" onClick={async () => {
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
