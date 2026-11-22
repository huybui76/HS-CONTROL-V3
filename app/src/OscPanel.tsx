import { useEffect, useState } from 'react';
import { api, type OscStatus } from './api';
import { boundPort, describeBindError, portToBind } from './oscPort';
import { oscPrefs } from './oscPrefs';

/**
 * The OSC input card.
 *
 * The listener is part of "the app is running", not a mode the operator has to
 * enter: it is already up when this card first renders (the shell starts it at
 * launch). The card therefore reports state and offers exactly one control —
 * stop, and start again on the port in the field.
 *
 * Bindings and the raw packet log used to live here. Both are gone: inbound OSC
 * is observable in the separate monitor window, and this tab is for the two
 * things an operator sets up — where packets are received, and where they go.
 */
export default function OscPanel() {
  const [status, setStatus] = useState<OscStatus>({ state: 'off' });
  // The port stays text while typing: a half-typed value must not become 7000
  // under the cursor, and after `:70` the next digit has to reach the field.
  const [portText, setPortText] = useState(() => String(oscPrefs.port()));
  const [err, setErr] = useState('');

  useEffect(() => {
    let alive = true;
    const tick = () => {
      void api.oscStatus()
        .then((s) => { if (alive) setStatus(s); })
        .catch(() => { /* core not ready */ });
    };
    tick();
    const id = window.setInterval(tick, 500);
    return () => { alive = false; window.clearInterval(id); };
  }, []);

  const listening = status.state === 'listening';

  const startAt = async (port: number) => {
    setErr('');
    if (!api.isTauri) { setStatus({ state: 'listening', bind: `0.0.0.0:${port}` }); return; }
    try {
      await api.oscStart('0.0.0.0', port);
      setPortText(String(port));
      oscPrefs.savePort(port);
      oscPrefs.setAutoOff(false);
    } catch (e) {
      setErr(describeBindError(port, String(e)));
    }
    try { setStatus(await api.oscStatus()); } catch { /* keep last known */ }
  };

  const stop = async () => {
    setErr('');
    // Remembered, or the next launch would start it again and the button would
    // look like it did nothing.
    oscPrefs.setAutoOff(true);
    if (api.isTauri) await api.oscStop();
    try { setStatus(await api.oscStatus()); } catch { /* keep last known */ }
  };

  const toggle = () => {
    if (listening) { void stop(); return; }
    const p = portToBind(portText);
    if (p === null) { setErr('Cổng phải là số từ 1 đến 65535.'); return; }
    void startAt(p);
  };

  const commitPort = () => {
    const p = portToBind(portText);
    if (p === null) { setErr('Cổng phải là số từ 1 đến 65535.'); return; }
    setErr('');
    oscPrefs.savePort(p);
    setPortText(String(p));
    // A port is half of a route, so changing it while listening has to rebind;
    // doing nothing would leave the field disagreeing with the socket.
    if (listening && p !== boundPort(status.bind)) void startAt(p);
  };

  return (
    <section className="sidecard" data-testid="osc-panel">
      <header>
        <h4>OSC IN</h4>
        <span className="spacer" />
        <span className={`st ${listening ? 'ok' : 'off'}`} data-testid="osc-status">
          <i />{listening ? 'ĐANG NGHE' : 'TẮT'}
        </span>
      </header>

      <div className="frow">
        <label className="fcol port">
          <span>CỔNG</span>
          <input
            data-testid="osc-port"
            inputMode="numeric"
            value={portText}
            onChange={(e) => setPortText(e.target.value.replace(/\D/g, ''))}
            onBlur={commitPort}
            onKeyDown={(e) => { if (e.key === 'Enter') (e.target as HTMLInputElement).blur(); }}
          />
        </label>
        <button
          className={`mini-btn ${listening ? '' : 'pri'}`}
          style={{ height: 22 }}
          data-testid="osc-toggle"
          title={listening ? 'Tắt nghe — bật lại bằng nút này' : 'Bật nghe trên cổng này'}
          onClick={toggle}
        >{listening ? '■ Tắt' : '▶ Bật'}</button>
      </div>

      <div className="counters" title="gói nhận được · gói lỗi · telemetry bị bỏ">
        <span>rx <b>{status.received ?? 0}</b></span>
        {(status.decode_errors ?? 0) > 0 && <span>lỗi <b>{status.decode_errors}</b></span>}
      </div>

      {err && <div className="hint bad" data-testid="osc-error">{err}</div>}
      {status.last_error && <div className="hint bad">{status.last_error}</div>}
    </section>
  );
}
