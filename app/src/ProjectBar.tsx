import { createPortal } from 'react-dom';
import Modal from './Modal';
import { ipcListeners } from './ipcListeners';
import { guardProjectReplacement } from './projectReplacement';
import { useCallback, useEffect, useRef, useState } from 'react';
import { api, type ProjectStatus, type RateOption, type SmpteAnchor, type SaveAsProgress } from './api';

// Project lifecycle: New / Open / Save / Save As, plus a visible dirty marker and
// an explicit unsaved-changes guard. The reference app blocks on a modal at quit;
// this asks, but never silently discards.
export default function ProjectBar({ onChanged, saveSlot, onBeforeQuit }: {
  onChanged: () => void;
  saveSlot?: HTMLElement | null;
  onBeforeQuit: () => Promise<boolean>;
}) {
  const [st, setSt] = useState<ProjectStatus | null>(null);
  const [msg, setMsg] = useState('');
  const [anchors, setAnchors] = useState<{ rows: SmpteAnchor[]; listing: boolean } | null>(null);
  const saveRequest = useRef<string | null>(null);
  const saveSerial = useRef(0);
  const [copying, setCopying] = useState(false);
  const [copyProgress, setCopyProgress] = useState<SaveAsProgress | null>(null);
  const [cancelPending, setCancelPending] = useState(false);
  const [recover, setRecover] = useState(false);
  const [rates, setRates] = useState<RateOption[]>([]);
  const [rateErr, setRateErr] = useState('');
  // A promise-backed modal. window.confirm() does not block inside a Tauri
  // webview (it resolves immediately), which made the quit guard auto-confirm.
  const [ask, setAsk] = useState<{
    text: string; okLabel?: string; cancelLabel?: string;
    resolve: (ok: boolean) => void;
  } | null>(null);
  /**
   * Promise-backed confirmation.
   *
   * The button labels are part of the question: a dialog asking to move a file to
   * the Trash must not offer "Discard", which reads like it throws away unsaved
   * work. Callers pass the verb that will actually happen.
   */
  const confirmAsync = (text: string, okLabel?: string, cancelLabel?: string) =>
    new Promise<boolean>((resolve) => setAsk({ text, okLabel, cancelLabel, resolve }));

  const refresh = useCallback(async () => {
    if (!api.isTauri) {
      setSt({ package: null, dirty: false, revision: '', name: 'Untitled', cue_count: 0, media_count: 0, rate: '30', drop_frame: false });
      return;
    }
    try {
      setSt(await api.projectStatus());
      setRecover(await api.recoveryAvailable());
      if (rates.length === 0) setRates(await api.availableRates());
    } catch { /* core not ready */ }
  }, []);

  useEffect(() => {
    refresh();
    const id = setInterval(refresh, 700);
    return () => clearInterval(id);
  }, [refresh]);

  // The window-close guard for a dirty project lives in App: this component only
  // exists while the File menu is open, so a listener here missed every close.

  /**
   * Ask for a project path.
   *
   * A `.showproj` is a DIRECTORY bundle, so opening one needs a folder picker: a
   * file picker greys the package out and the operator cannot open the project at
   * all. Saving keeps the name field, which is how a new package gets its name.
   */
  const pickPath = async (save: boolean): Promise<string | null> => {
    const mod = await import('@tauri-apps/plugin-dialog');
    if (save) {
      const fn = mod.save as (o: unknown) => Promise<string | null>;
      return fn({
        defaultPath: st?.package ?? undefined,
        filters: [{ name: 'Show project', extensions: ['showproj'] }],
      });
    }
    const fn = mod.open as (o: unknown) => Promise<string | string[] | null>;
    const picked = await fn({
      directory: true,
      multiple: false,
      title: 'Mở project (.showproj)',
      defaultPath: st?.package ?? undefined,
    });
    return typeof picked === 'string' ? picked : null;
  };

  const guardUnsaved = () => guardProjectReplacement(api.projectStatus, () =>
      confirmAsync('Project có thay đổi chưa lưu. Tiếp tục mà không lưu?',
                   'Tiếp tục, bỏ thay đổi', 'Huỷ'));

  const doNew = async () => {
    if (!api.isTauri) return;
    try {
      const revision = await guardUnsaved();
      if (revision === null) return;
      await api.newProject('Untitled', revision);
      setMsg('new project'); onChanged(); await refresh();
    }
    catch (e) { setMsg(String(e)); }
  };

  const doOpen = async () => {
    if (!api.isTauri) return;
    try {
      const p = await pickPath(false);
      if (!p) { setMsg('cancelled'); return; }
      const revision = await guardUnsaved();
      if (revision === null) return;
      const rows = await api.load(String(p), revision);
      setAnchors(rows?.some(row => row.active) ? { rows, listing: false } : null);
      setMsg(`đã mở ${String(p).split('/').pop()}`);
      onChanged(); await refresh();
    } catch (e) { setMsg(`open failed: ${e}`); }
  };

  /** Write to the current file, or ask for a path when there is none yet. */
  const saveTo = async (forceAs: boolean): Promise<boolean> => {
    if (saveRequest.current) return false;
    let p = st?.package ?? null;
    const saveAs = forceAs || !p;
    if (saveAs) {
      p = await pickPath(true);
      if (!p) { setMsg('cancelled'); return false; }
    }
    const requestId = saveAs ? `${Date.now()}-${++saveSerial.current}` : undefined;
    if (requestId) {
      saveRequest.current = requestId;
      setCopying(true);
    }
    try { await api.save(String(p), requestId); }
    finally {
      if (requestId) {
        saveRequest.current = null;
        setCopying(false);
        setCopyProgress(null);
        setCancelPending(false);
      }
    }
    setMsg(`saved ${String(p).split('/').pop()}`);
    onChanged(); await refresh();
    return true;
  };

  const cancelCopy = async () => {
    const requestId = saveRequest.current;
    if (!requestId || cancelPending || !copyProgress) return;
    setCancelPending(true);
    try { await api.cancelSaveAs(requestId); }
    catch (error) {
      setMsg(String(error));
      setCancelPending(false);
    }
  };

  const doSave = async (forceAs: boolean) => {
    if (!api.isTauri) return;
    try { await saveTo(forceAs); }
    catch (e) { setMsg(`save failed: ${e}`); }
  };

  /**
   * Quit, saving first.
   *
   * A project that has never been written asks for a place first: quitting is the
   * one moment where "save then quit" can silently lose an entire show if there is
   * nowhere to save it to yet.
   */
  const doQuit = async () => {
    if (!api.isTauri) return;
    try {
      if (!(await onBeforeQuit())) return;
      if (st?.dirty || !st?.package) {
        if (!(await saveTo(false))) return;   // cancelled the save dialog
      }
      await api.saveAndQuit();
    } catch (e) { setMsg(`quit failed: ${e}`); }
  };

  /** Move the open file to the Trash, after an explicit confirmation. */
  const doDeleteFile = async () => {
    if (!api.isTauri) return;
    try {
      const status = await api.projectStatus();
      if (!status.package) return;
      const name = status.package.split('/').pop();
      const ok = await confirmAsync(
        `Xoá file này?\n\n${name} sẽ được chuyển vào Thùng rác. ` +
        `Thay đổi chưa lưu (nếu có) sẽ mất theo.\n\nSau khi xoá, app mở một project trống.`,
        'Chuyển vào Thùng rác', 'Huỷ'
      );
      if (!ok) return;
      const gone = await api.deleteProjectFile(status.revision);
      await api.newProject('Untitled', status.revision);
      setMsg(`đã chuyển ${gone} vào Thùng rác`);
      onChanged(); await refresh();
    } catch (e) { setMsg(`xoá thất bại: ${e}`); }
  };

  /**
   * ⌘S / ⌘Q.
   *
   * Only these two: the other File items are rare enough that a stray shortcut is
   * more likely to surprise than to help. Both are guarded so a repeated key press
   * (key repeat) cannot open two save dialogs.
   */
  const busy = useRef(false);
  const requestQuit = () => {
    if (busy.current || saveRequest.current) return;
    busy.current = true;
    void doQuit().finally(() => { busy.current = false; });
  };
  const quit = useRef(requestQuit);
  useEffect(() => { quit.current = requestQuit; });
  useEffect(() => {
    if (!api.isTauri) return;
    const scope = ipcListeners();
    void import('@tauri-apps/api/event').then(({ listen }) => {
      if (scope.disposed) return;
      return Promise.all([
        scope.track(listen('document-batch-quit-requested', () => {
          if (!scope.disposed) quit.current();
        })),
        scope.track(listen<SaveAsProgress>('save-as-progress', ({payload}) => {
          if (!scope.disposed && saveRequest.current === payload.request_id) setCopyProgress(payload);
        })),
      ]);
    }).catch(error => { if (!scope.disposed) setMsg(String(error)); });
    return scope.dispose;
  }, []);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!(e.metaKey || e.ctrlKey) || e.altKey) return;
      const k = e.key.toLowerCase();
      if (k === 's' && !e.shiftKey) {
        e.preventDefault();
        if (busy.current) return;
        busy.current = true;
        void doSave(false).finally(() => { busy.current = false; });
      } else if (k === 'q') {
        e.preventDefault();
        requestQuit();
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  });

  const changeRate = async (label: string) => {
    const r = rates.find((x) => x.label === label);
    if (!r || !api.isTauri) return;
    // drop-frame can only be honoured at 29.97 / 59.94; ask only when it applies
    let df = false;
    if (r.drop_frame_capable) {
      df = await confirmAsync(
        `Dùng drop-frame ở ${r.label}?\n\n` +
        `Drop-frame bỏ số frame 00 và 01 mỗi phút để đồng hồ khớp giờ thực. ` +
        `Chọn Huỷ nếu muốn non-drop.`,
        'Dùng drop-frame', 'Non-drop'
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

  const saveTitle = st?.package ? `Ghi vào ${String(st.package).split('/').pop()} (⌘S)` : 'Lưu lần đầu (⌘S)';
  return (
    <div className="projbar" data-testid="project-bar">
      {saveSlot && createPortal(
        <button className="mini2" data-testid="toolbar-save" title={saveTitle}
                onClick={() => doSave(false)}>Lưu</button>,
        saveSlot,
      )}
      <button onClick={doNew} data-testid="proj-new">File mới</button>
      <button onClick={doOpen} data-testid="proj-open">Mở file…</button>
      <button onClick={() => doSave(false)} data-testid="proj-save"
              title={saveTitle}>Lưu</button>
      <button onClick={() => doSave(true)} data-testid="proj-saveas">Lưu thành…</button>
      {recover && (
        <button className="recover" onClick={doRecover} data-testid="proj-recover"
                title="bản autosave mới hơn file đã lưu">Khôi phục autosave</button>
      )}
      <div className="msep" />
      <button className="danger" data-testid="proj-delete-file"
              disabled={!st?.package}
              title={st?.package ? String(st.package) : 'chưa có file nào'}
              onClick={() => void doDeleteFile()}>Xoá file này…</button>
      <div className="msep" />
      <button data-testid="proj-quit" title="Tự lưu rồi thoát (⌘Q)"
              onClick={requestQuit}>Đóng ứng dụng</button>
      {st?.drop_frame && <span className="df" data-testid="df-on" title="drop-frame">DF</span>}
      {rateErr && <span className="perr" data-testid="rate-err">{rateErr}</span>}
      {msg && <span className="pmsg" data-testid="proj-msg">{msg}</span>}
      {copying && createPortal(
        <Modal className="modal-backdrop" aria-labelledby="save-copy-title" onDismiss={() => void cancelCopy()}>
          <div className="modal">
            <p id="save-copy-title">Đang lưu bản sao project</p>
            <div data-testid="save-as-progress" role="status">
              {copyProgress ? <>
                <p>{copyProgress.files_done}/{copyProgress.files_total} tệp</p>
                <p>{copyProgress.bytes_done.toLocaleString('vi-VN')} / {copyProgress.bytes_total.toLocaleString('vi-VN')} byte</p>
                <progress value={copyProgress.bytes_done} max={Math.max(1, copyProgress.bytes_total)} />
              </> : <p>Đang chuẩn bị…</p>}
            </div>
            <div className="actions">
              <button type="button" data-testid="save-as-cancel" disabled={!copyProgress || cancelPending}
                onClick={() => void cancelCopy()}>{cancelPending ? 'Đang hủy…' : 'Hủy'}</button>
            </div>
          </div>
        </Modal>, document.body,
      )}
      {anchors && createPortal(
        <Modal className="modal-backdrop" aria-labelledby="project-anchor-title" onDismiss={() => setAnchors(null)}>
          <div className="modal smpte-anchor-modal">
            <p id="project-anchor-title">Project có {anchors.rows.filter(row => row.active).length} mốc SMPTE đang hoạt động.</p>
            {anchors.listing && <ul data-testid="smpte-anchor-list">
              {anchors.rows.map(row => <li key={row.cue_id}>
                {row.song || '—'} · {row.lanes.join(', ') || 'không có block'} · {row.name}
                {' · '}{row.smpte} · {row.mode} · {row.address || '—'}
                {' · '}{row.outputs.join(', ') || 'không có đích'}{!row.active && ' · không hoạt động'}
              </li>)}
            </ul>}
            {!anchors.listing && <p data-testid="smpte-anchor-notice">
              {anchors.rows.filter(row => row.active).length} mốc SMPTE có thể kích hoạt cue khi chạy bài.
            </p>}
            <div className="actions">
              <button type="button" onClick={() => setAnchors(null)}>Đóng</button>
              {!anchors.listing && <button type="button" data-testid="smpte-anchor-open"
                onClick={() => setAnchors({ ...anchors, listing: true })}>Xem danh sách</button>}
            </div>
          </div>
        </Modal>, document.body,
      )}
      {ask && (
        <Modal className="modal-backdrop" data-testid="guard-modal" aria-labelledby="project-confirm-text"
               onDismiss={() => { ask.resolve(false); setAsk(null); }}>
          <div className="modal">
            <p id="project-confirm-text">{ask.text}</p>
            <div className="actions">
              <button data-testid="guard-cancel"
                onClick={() => { ask.resolve(false); setAsk(null); }}>
                {ask.cancelLabel ?? 'Cancel'}
              </button>
              <button className="danger" data-testid="guard-ok"
                onClick={() => { ask.resolve(true); setAsk(null); }}>
                {ask.okLabel ?? 'Discard'}
              </button>
            </div>
          </div>
        </Modal>
      )}
    </div>
  );
}
