import { useCallback, useEffect, useState } from 'react';
import { api, type LtcDevice, type LtcStatus } from './api';

// Timecode input. Off by default: a show-control app must never silently start
// listening to an input device or let an unknown timecode source move the show.
export default function LtcPanel() {
  const [devices, setDevices] = useState<LtcDevice[]>([]);
  const [pick, setPick] = useState('');
  const [st, setSt] = useState<LtcStatus | null>(null);
  const [err, setErr] = useState('');
  // true when the show file says chase should be armed on this device
  const [chaseArmed, setChaseArmed] = useState(false);

  const refresh = useCallback(async () => {
    if (!api.isTauri) return;
    try { setSt(await api.ltcStatus()); } catch (e) { setErr(String(e)); }
  }, []);

  // Re-read the saved LTC config whenever the document revision changes, so
  // opening a different show actually switches the device.
  const syncConfig = useCallback(async () => {
    if (!api.isTauri) return;
    try {
      const cfg = await api.ltcConfig();
      setChaseArmed(cfg.chase);
      if (cfg.device) setPick(cfg.device);
    } catch { /* core not ready */ }
  }, []);

  useEffect(() => {
    if (!api.isTauri) return;
    let cancelled = false;
    let tries = 0;
    let saved = '';
    const load = async () => {
      try {
        const cfg = await api.ltcConfig();
        saved = cfg.device;
        if (cfg.chase) setChaseArmed(true);
        const d = await api.ltcDevices();
        if (cancelled) return;
        setDevices(d);
        if (d.length) {
          // prefer the device saved with the show, then the first available
          const match = d.find((x) => x.name === saved) ?? d[0];
          // honour the saved device if it exists; otherwise fall back
          setPick(saved && d.some((x) => x.name === saved) ? saved : match.name);
          return;
        }
      } catch (e) { setErr(`device list: ${e}`); }
      if (tries++ < 10 && !cancelled) setTimeout(load, 400);
    };
    load();
    refresh();
    syncConfig();
    // re-sync when the project revision moves (a different show was opened)
    let lastRev = -1;
    const id = setInterval(async () => {
      refresh();
      try {
        const t = await api.transport();
        if (t.revision !== lastRev) { lastRev = t.revision; await syncConfig(); }
      } catch { /* ignore */ }
    }, 200);
    return () => clearInterval(id);
  }, [refresh, syncConfig]);

  const start = async () => {
    if (!api.isTauri || !pick) return;
    try { await api.ltcStart(pick, false); setErr(''); await refresh(); }
    catch (e) { setErr(String(e)); }
  };

  const running = st?.running ?? false;
  const live = st?.live ?? false;

  return (
    <section className="insp" data-testid="ltc-panel">
      <h3>
        TIMECODE IN{' '}
        <span className={live ? 'ok' : 'dim'} data-testid="ltc-live">
          {running ? (live ? 'LIVE' : 'no signal') : 'off'}
        </span>
      </h3>

      <label>INPUT DEVICE</label>
      <select data-testid="ltc-device" value={pick}
              onChange={async (e) => {
                setPick(e.target.value);
                if (api.isTauri) await api.ltcSetDevice(e.target.value);
              }}>
        {devices.length === 0 && <option value="">(no input devices)</option>}
        {devices.map((d) => (
          <option key={d.name} value={d.name}>
            {d.name} · {d.channels}ch · {d.sample_rate}Hz
          </option>
        ))}
      </select>

      <div className="row2">
        <button data-testid="ltc-start" disabled={running} onClick={start}>Start</button>
        <button data-testid="ltc-stop" disabled={!running}
                onClick={async () => { await api.ltcStop(); await refresh(); }}>Stop</button>
      </div>

      <label>TIMECODE</label>
      <div className="ltc-tc" data-testid="ltc-timecode">
        {st?.timecode ?? '--:--:--:--'}
      </div>

      {chaseArmed && !running && (
        <div className="msg warn" data-testid="ltc-armed">
          this show has chase armed — press Start to listen
        </div>
      )}
      <label className="chk">
        <input type="checkbox" data-testid="ltc-chase" checked={st?.chase ?? false}
               disabled={!running}
               onChange={async (e) => { await api.ltcSetChase(e.target.checked); await refresh(); }} />
        chase transport from timecode
      </label>
      {st?.chase && running && (
        <div className="msg warn" data-testid="ltc-chase-warn">
          incoming timecode can now move the show
        </div>
      )}

      <div className="ltc-stats" data-testid="ltc-stats">
        frames {st?.frames ?? 0} · rejected {st?.rejected ?? 0} · peak{' '}
        {((st?.peak ?? 0) * 100).toFixed(0)}% · {st?.chase_state ?? 'Idle'}
      </div>
      {err && <div className="msg err" data-testid="ltc-err">{err}</div>}
    </section>
  );
}
