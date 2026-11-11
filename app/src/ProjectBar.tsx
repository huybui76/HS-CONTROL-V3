import { useCallback, useEffect, useState } from 'react';
import { api, type ProjectStatus, type RateOption } from './api';

// Project lifecycle: New / Open / Save / Save As, plus a visible dirty marker and
// an explicit unsaved-changes guard. The reference app blocks on a modal at quit;
// this asks, but never silently discards.
export default function ProjectBar({ onChanged }: { onChanged: () => void }) {
  const [st, setSt] = useState<ProjectStatus | null>(null);
  const [msg, setMsg] = useState('');
  const [recover, setRecover] = useState(false);
  const [rates, setRates] = useState<RateOption[]>([]);
  const [rateErr, setRateErr] = useState('');
  const [hist, setHist] = useState({ undo: false, redo: false, depth: 0 });
  const [debugPath, setDebugPath] = useState('');
  // A promise-backed modal. window.confirm() does not block inside a Tauri
  // webview (it resolves immediately), which made the quit guard auto-confirm.
  const [ask, setAsk] = useState<{ text: string; resolve: (ok: boolean) => void } | null>(null);
  const confirmAsync = (text: string) =>
    new Promise<boolean>((resolve) => setAsk({ text, resolve }));

  const refresh = useCallback(async () => {
    if (!api.isTauri) {
      setSt({ package: null, dirty: false, name: 'Untitled', cue_count: 0, media_count: 0, rate: '30', drop_frame: false });
      return;
    }
    try {
      setSt(await api.projectStatus());
      setRecover(await api.recoveryAvailable());
      if (rates.length === 0) setRates(await api.availableRates());
      setHist(await api.canUndo());
    } catch { /* core not ready */ }
  }, []);

  useEffect(() => {
    refresh();
    const id = setInterval(refresh, 700);
    return () => clearInterval(id);
  }, [refresh]);

  // The window close is intercepted in Rust when the project is dirty. The same
  // guard the buttons use runs here, so quitting cannot silently discard work.
  useEffect(() => {
    if (!api.isTauri) return;
    let unlisten: (() => void) | undefined;
    (async () => {
      const { listen } = await import('@tauri-apps/api/event');
      unlisten = await listen('close-requested-dirty', async () => {
        const ok = await confirmAsync(
          'This project has unsaved changes. Close anyway and lose them?'
        );
        if (ok) { await api.quitNow(); }
      });
    })().catch(() => { /* event API unavailable */ });
    return () => { unlisten?.(); };
  }, []);

  const pickPath = async (save: boolean): Promise<string | null> => {
    const mod = await import('@tauri-apps/plugin-dialog');
    const fn = (save ? mod.save : mod.open) as (o: unknown) => Promise<string | null>;
    return fn({
      defaultPath: st?.package ?? undefined,
      filters: [{ name: 'Show project', extensions: ['showproj'] }],
    });
  };

  const guardUnsaved = async (): Promise<boolean> => {
    if (!st?.dirty) return true;
    return confirmAsync('This project has unsaved changes. Continue without saving?');
  };

  const doNew = async () => {
    if (!api.isTauri) return;
    if (!(await guardUnsaved())) return;
    try { await api.newProject('Untitled'); setMsg('new project'); onChanged(); await refresh(); }
    catch (e) { setMsg(String(e)); }
  };

  const doOpen = async () => {
    if (!api.isTauri) return;
    if (!(await guardUnsaved())) return;
    try {
      const p = await pickPath(false);
      if (!p) { setMsg('cancelled'); return; }
      await api.load(String(p));
      setMsg(`opened ${String(p).split('/').pop()}`);
      onChanged(); await refresh();
    } catch (e) { setMsg(`open failed: ${e}`); }
  };

  const doSave = async (forceAs: boolean) => {
    if (!api.isTauri) return;
    try {
      let p = st?.package ?? null;
      if (forceAs || !p) {
        p = await pickPath(true);
        if (!p) { setMsg('cancelled'); return; }
      }
      await api.save(String(p));
      setMsg(`saved ${String(p).split('/').pop()}`);
      onChanged(); await refresh();
    } catch (e) { setMsg(`save failed: ${e}`); }
  };

  const changeRate = async (label: string) => {
    const r = rates.find((x) => x.label === label);
    if (!r || !api.isTauri) return;
    // drop-frame can only be honoured at 29.97 / 59.94; ask only when it applies
    let df = false;
    if (r.drop_frame_capable) {
      df = await confirmAsync(
        `Use drop-frame timecode at ${r.label}?\n\n` +
        `Drop-frame skips frame numbers 00 and 01 each minute so the clock matches ` +
        `wall time. Choose Cancel for non-drop.`
      );
    }
    try { await api.setRate(r.num, r.den, df); setRateErr(''); onChanged(); await refresh(); }
    catch (e) { setRateErr(String(e)); }
  };

  const doRecover = async () => {
    if (!api.isTauri) return;
    try { await api.recoverFromAutosave(); setMsg('recovered from autosave'); onChanged(); await refresh(); }
    catch (e) { setMsg(String(e)); }
  };

  return (
    <div className="projbar" data-testid="project-bar">
      <button onClick={doNew} data-testid="proj-new">New</button>
      <button onClick={doOpen} data-testid="proj-open">Open…</button>
      <button onClick={() => doSave(false)} data-testid="proj-save">Save</button>
      <span className="sep" />
      <input data-testid="debug-path" placeholder="/path/to.showproj"
             value={debugPath} onChange={(e) => setDebugPath(e.target.value)}
             style={{ width: 210, fontSize: 11 }} />
      <button data-testid="debug-save" title="save to the path above (test affordance)"
              onClick={async () => {
                if (!debugPath || !api.isTauri) return;
                try {
                  const r = await api.debugSaveProject(debugPath);
                  setMsg(`saved ${r.clips} clips, ${r.cues} cues`);
                  await refresh();
                } catch (e) { setMsg(`save failed: ${e}`); }
              }}>Save path</button>
      <button data-testid="debug-open" title="open by path (test affordance)"
              onClick={async () => {
                if (!debugPath || !api.isTauri) return;
                try {
                  const r = await api.debugOpenProject(debugPath);
                  setMsg(`opened ${r.clips} clips, ${r.cues} cues`);
                  onChanged(); await refresh();
                } catch (e) { setMsg(`open failed: ${e}`); }
              }}>Open path</button>
      <button data-testid="clip-debug" title="show clipboard contents"
              onClick={async () => {
                if (!api.isTauri) return;
                const c = await api.debugClipboard();
                setMsg(`clipboard: ${c.count} item(s) anchor ${c.anchor}`);
              }}>Clip</button>
      <button data-testid="pointer-probe" title="open the pointer probe window"
              onClick={() => { if (api.isTauri) void api.debugPointerProbe(); }}>Probe</button>
      <button data-testid="autosave-now" title="write the autosave mirror now"
              onClick={async () => {
                if (!api.isTauri) return;
                const p = await api.autosaveNow();
                setMsg(p ? `autosaved ${p.split('/').pop()}` : 'save the project first');
              }}>Autosave</button>
      <button data-testid="mini-toggle" title="open the mini show-control window"
              onClick={async () => { if (api.isTauri) await api.miniToggle(true); }}>MINI</button>
      <button data-testid="undo" disabled={!hist.undo}
              title={`Undo (${hist.depth})`}
              onClick={async () => { if (api.isTauri) { await api.undo(); onChanged(); await refresh(); } }}>↶</button>
      <button data-testid="redo" disabled={!hist.redo}
              title="Redo"
              onClick={async () => { if (api.isTauri) { await api.redo(); onChanged(); await refresh(); } }}>↷</button>
      <button onClick={() => doSave(true)} data-testid="proj-saveas">Save As…</button>
      <span className="pname" data-testid="proj-name">
        {st?.package ? st.package.split('/').pop() : 'Untitled'}
      </span>
      {st?.dirty && <span className="dirty" data-testid="proj-dirty" title="unsaved changes">●</span>}
      {recover && (
        <button className="recover" onClick={doRecover} data-testid="proj-recover"
                title="an autosave is newer than the saved file">Recover</button>
      )}
      <span className="sep" />
      <label className="rate">RATE</label>
      <select data-testid="rate-select" value={st?.rate ?? ''}
              onChange={(e) => changeRate(e.target.value)}>
        {rates.map((r) => (
          <option key={r.label} value={r.label}>{r.label}</option>
        ))}
      </select>
      {st?.drop_frame && <span className="df" data-testid="df-on" title="drop-frame">DF</span>}
      {rateErr && <span className="perr" data-testid="rate-err">{rateErr}</span>}
      {msg && <span className="pmsg" data-testid="proj-msg">{msg}</span>}
      {ask && (
        <div className="modal-backdrop" data-testid="guard-modal">
          <div className="modal">
            <p>{ask.text}</p>
            <div className="actions">
              <button data-testid="guard-cancel"
                onClick={() => { ask.resolve(false); setAsk(null); }}>Cancel</button>
              <button className="danger" data-testid="guard-ok"
                onClick={() => { ask.resolve(true); setAsk(null); }}>Discard</button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
