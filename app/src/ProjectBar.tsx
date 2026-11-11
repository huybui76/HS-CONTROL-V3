import { useCallback, useEffect, useState } from 'react';
import { api, type ProjectStatus } from './api';

// Project lifecycle: New / Open / Save / Save As, plus a visible dirty marker and
// an explicit unsaved-changes guard. The reference app blocks on a modal at quit;
// this asks, but never silently discards.
export default function ProjectBar({ onChanged }: { onChanged: () => void }) {
  const [st, setSt] = useState<ProjectStatus | null>(null);
  const [msg, setMsg] = useState('');
  const [recover, setRecover] = useState(false);

  const refresh = useCallback(async () => {
    if (!api.isTauri) {
      setSt({ package: null, dirty: false, name: 'Untitled', cue_count: 0, media_count: 0, rate: '30', drop_frame: false });
      return;
    }
    try {
      setSt(await api.projectStatus());
      setRecover(await api.recoveryAvailable());
    } catch { /* core not ready */ }
  }, []);

  useEffect(() => {
    refresh();
    const id = setInterval(refresh, 700);
    return () => clearInterval(id);
  }, [refresh]);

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
    return window.confirm('This project has unsaved changes. Continue without saving?');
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
      <button onClick={() => doSave(true)} data-testid="proj-saveas">Save As…</button>
      <span className="pname" data-testid="proj-name">
        {st?.package ? st.package.split('/').pop() : 'Untitled'}
      </span>
      {st?.dirty && <span className="dirty" data-testid="proj-dirty" title="unsaved changes">●</span>}
      {recover && (
        <button className="recover" onClick={doRecover} data-testid="proj-recover"
                title="an autosave is newer than the saved file">Recover</button>
      )}
      {msg && <span className="pmsg" data-testid="proj-msg">{msg}</span>}
    </div>
  );
}
