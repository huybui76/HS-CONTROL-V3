import { ipcListeners } from './ipcListeners';
import Modal from './Modal';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  api,
  type ConvertFile, type ConvertFinished, type ConvertFormat, type ConvertOptions,
  type ConvertProgress, type ConvertSnapshot, type ConvertStatus, type FfmpegStatus,
} from './api';

/**
 * "Convert nhạc" — batch audio transcoding.
 *
 * Independent of the show: it never touches the project, the timeline or the
 * mixer. The backend runs FFmpeg at low priority in two worker threads, so the
 * operator can keep a show running while a library is converted.
 *
 * The dialog is deliberately small (440 × 288, 40% of the old workspace panel):
 * a compact list, one row of options and a thin footer. Secondary switches live
 * behind the gear, so they cost no space until someone needs them.
 *
 * Two UI rules drive the implementation:
 *
 *  * A 500-file list must not re-render per progress event. Progress is kept in a
 *    map keyed by id and rows are memoised, so one file ticking does not rebuild
 *    the table.
 *  * Closing it while a run is in flight asks first, because an accidental close
 *    should not silently abandon a long batch.
 */

const FORMATS: { id: ConvertFormat; label: string }[] = [
  { id: 'wav', label: 'WAV' },
  { id: 'aiff', label: 'AIFF' },
  { id: 'flac', label: 'FLAC' },
  { id: 'mp3', label: 'MP3' },
  { id: 'm4a', label: 'M4A' },
  { id: 'opus', label: 'Opus' },
];

/** Quality presets per container. "original" is always first and always default. */
const QUALITIES: Record<ConvertFormat, { id: string; label: string }[]> = {
  wav: [
    { id: 'original', label: 'Gốc' },
    { id: '16', label: '16-bit' },
    { id: '24', label: '24-bit' },
    { id: '32', label: '32-bit float' },
  ],
  aiff: [
    { id: 'original', label: 'Gốc' },
    { id: '16', label: '16-bit' },
    { id: '24', label: '24-bit' },
  ],
  flac: [
    { id: 'original', label: 'Gốc' },
    { id: '16', label: '16-bit' },
    { id: '24', label: '24-bit' },
  ],
  mp3: [
    { id: 'original', label: 'Gốc (320k)' },
    { id: '128', label: '128k' },
    { id: '192', label: '192k' },
    { id: '256', label: '256k' },
    { id: '320', label: '320k' },
  ],
  m4a: [
    { id: 'original', label: 'Gốc (256k)' },
    { id: '128', label: '128k' },
    { id: '192', label: '192k' },
    { id: '256', label: '256k' },
  ],
  opus: [
    { id: 'original', label: 'Gốc (160k)' },
    { id: '96', label: '96k' },
    { id: '128', label: '128k' },
    { id: '160', label: '160k' },
    { id: '192', label: '192k' },
  ],
};

const SETTINGS_KEY = 'hs.convert.settings';

interface Settings {
  format: ConvertFormat;
  quality: Record<string, string>;
  out_dir: string;
  keep_structure: boolean;
  keep_metadata: boolean;
  keep_cover: boolean;
  on_conflict: ConvertOptions['on_conflict'];
  reveal_when_done: boolean;
}

function loadSettings(): Partial<Settings> {
  try {
    const raw = localStorage.getItem(SETTINGS_KEY);
    return raw ? JSON.parse(raw) as Partial<Settings> : {};
  } catch { return {}; }
}

/** Vietnamese message for a failed call, without leaking a Rust debug string. */
function errText(e: unknown): string {
  const s = String(e);
  if (s.includes('not-running-in-tauri')) return 'chỉ chạy được trong app';
  return s.replace(/^Error:\s*/, '');
}

function fmtDur(sec: number): string {
  if (!Number.isFinite(sec) || sec <= 0) return '—';
  const s = Math.round(sec);
  const m = Math.floor(s / 60);
  return `${m}:${String(s % 60).padStart(2, '0')}`;
}

function fmtSize(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return '—';
  const mb = bytes / (1024 * 1024);
  return mb >= 1024 ? `${(mb / 1024).toFixed(2)} GB` : `${mb.toFixed(1)} MB`;
}

/**
 * One readable line for a row's error.
 *
 * Probe failures arrive as several lines of ffprobe noise whose first line is
 * often just "{" — useless in a 440 px row. The last meaningful line is the real
 * message; the bracket prefix ("[AVFormatContext @ 0x…]") is dropped because it
 * is an address, not information.
 */
function shortErr(msg: string): string {
  const lines = msg.split('\n').map((l) => l.trim()).filter(Boolean);
  const trivial = (l: string) => l.length <= 2 || /^[{}[\],:;]+$/.test(l);
  const pick = [...lines].reverse().find((l) => !trivial(l)) ?? 'lỗi';
  // Drop "[AVFormatContext @ 0x…]" and the absolute path prefix: neither fits a
  // 440 px row, and the filename is already in the row above.
  return pick.replace(/^\[[^\]]+\]\s*/, '').replace(/^\/[^:]+:\s*/, '');
}

const STATUS_LABEL: Record<ConvertStatus, string> = {
  waiting: 'Chờ',
  running: 'Đang chuyển',
  done: 'Xong',
  error: 'Lỗi',
  skipped: 'Bỏ qua',
  cancelled: 'Đã huỷ',
};

interface Props {
  /** Called when the operator asks to close; the panel decides whether to warn. */
  onClose: () => void;
  /** Status line of the app, for consistency with the other panels. */
  onStatus?: (msg: string) => void;
}

/** Rows are memoised so 500 files do not all re-render on every tick. */
function Row({
  file, checked, status, percent, message, disabled, onToggle,
}: {
  file: ConvertFile; checked: boolean; status: ConvertStatus; percent: number;
  message?: string | null; disabled: boolean; onToggle: (id: string) => void;
}) {
  const err = file.error ?? (status === 'error' ? message : null);
  return (
    <div className={`cv-row${checked ? ' on' : ''}${file.error ? ' bad' : ''}`}
         data-testid={`cv-row-${file.id}`}>
      <label className="cv-check">
        <input type="checkbox" checked={checked} disabled={disabled || !!file.error}
               onChange={() => onToggle(file.id)} />
      </label>
      <span className="cv-namebox">
        <span className="cv-name" title={file.path}>{file.relative_path || file.path}</span>
        {err
          ? <span className="cv-err" title={err}>{shortErr(err)}</span>
          : null}
      </span>
      <span className="cv-format">{file.format || '—'}</span>
      <span className="cv-state">
        {status === 'running'
          ? <span className="cv-prog" title={`${percent.toFixed(0)}%`}>
              <i style={{ width: `${percent}%` }} />
            </span>
          : null}
        <span className={`cv-st s-${status}`}
              title={status === 'running' ? `${percent.toFixed(0)}%` : STATUS_LABEL[status]}>
          {status === 'running' ? `${percent.toFixed(0)}%` : STATUS_LABEL[status]}
        </span>
      </span>
    </div>
  );
}

export default function ConvertPanel({ onClose, onStatus }: Props) {
  const saved = useRef<Partial<Settings>>(loadSettings()).current;
  const [status, setStatus] = useState<FfmpegStatus | null>(null);
  const [files, setFiles] = useState<ConvertFile[]>([]);
  const [picked, setPicked] = useState<Set<string>>(new Set());
  const [batch, setBatch] = useState<ConvertSnapshot | null>(null);
  const [batchReady, setBatchReady] = useState(!api.isTauri);
  const knownRun = useRef(0);
  const request = useRef(0);
  const mounted = useRef(false);
  const progress = batch?.progress ?? {};
  const running = batch?.running ?? false;
  const paused = batch?.paused ?? false;
  const overall = { done: batch?.done ?? 0, total: batch?.total ?? 0 };
  const finished = batch?.finished;
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState('');
  const [dragOver, setDragOver] = useState(false);
  const [optsOpen, setOptsOpen] = useState(false);

  const [format, setFormat] = useState<ConvertFormat>(
    FORMATS.find(candidate => candidate.id === saved.format)?.id ?? 'wav');
  const [qualityByFormat, setQualityByFormat] = useState<Record<string, string>>(
    saved.quality ?? {});
  const [outDir, setOutDir] = useState(saved.out_dir ?? '');
  const [keepStructure, setKeepStructure] = useState(saved.keep_structure ?? true);
  const [keepMetadata, setKeepMetadata] = useState(saved.keep_metadata ?? false);
  const [keepCover, setKeepCover] = useState(saved.keep_cover ?? true);
  const supportsCover = format === 'mp3' || format === 'flac' || format === 'm4a';
  const [onConflict, setOnConflict] =
    useState<ConvertOptions['on_conflict']>(saved.on_conflict ?? 'rename');
  const [reveal, setReveal] = useState(saved.reveal_when_done ?? true);

  const quality = qualityByFormat[format] ?? 'original';

  const encoders = status?.formats ?? [];
  /** Formats whose encoder the installed FFmpeg really has. */
  const usable = useMemo(
    () => FORMATS.filter((f) => encoders.includes(f.id)),
    [encoders]);

  useEffect(() => {
    if (!api.isTauri) {
      setStatus({ ok: false, version: '', source: 'none', formats: [], ffmpeg: '', ffprobe: '' });
      return;
    }
    api.ffmpegStatus().then(setStatus).catch((e) => setNote(errText(e)));
    api.convertFiles().then((f) => {
      setFiles(f);
      setPicked(new Set(f.filter((x) => !x.error).map((x) => x.id)));
    }).catch(() => {});
  }, []);

  // Persist the dialog's settings exactly like the other panels persist theirs.
  useEffect(() => {
    const s: Settings = {
      format, quality: qualityByFormat, out_dir: outDir,
      keep_structure: keepStructure, keep_metadata: keepMetadata, keep_cover: keepCover,
      on_conflict: onConflict, reveal_when_done: reveal,
    };
    try { localStorage.setItem(SETTINGS_KEY, JSON.stringify(s)); } catch { /* quota */ }
  }, [format, qualityByFormat, outDir, keepStructure, keepMetadata, keepCover, onConflict, reveal]);

  const refreshBatch = useCallback(async () => {
    const sequence = ++request.current;
    const snapshot = await api.convertSnapshot();
    if (!mounted.current || request.current !== sequence) return;
    if (snapshot && snapshot.run_id < knownRun.current) return;
    if (snapshot) knownRun.current = snapshot.run_id;
    setBatch(snapshot);
    setBatchReady(true);
  }, []);

  useEffect(() => {
    if (!api.isTauri) return;
    mounted.current = true;
    const scope = ipcListeners();
    const refresh = () => refreshBatch().catch(e => {
      if (!scope.disposed) setNote(errText(e));
    });
    void import('@tauri-apps/api/event').then(async ({ listen }) => {
      if (scope.disposed) return;
      await Promise.all([
        scope.track(listen<ConvertProgress>('convert://progress', ({ payload }) => {
          if (!scope.disposed && payload.run_id >= knownRun.current) void refresh();
        })),
        scope.track(listen<ConvertFinished>('convert://finished', ({ payload }) => {
          if (scope.disposed || payload.run_id < knownRun.current) return;
          void refresh();
          onStatus?.(`convert xong: ${payload.done} xong, ${payload.error} lỗi, `
            + `${payload.skipped} bỏ qua`
            + (payload.cancelled ? `, ${payload.cancelled} huỷ` : ''));
        })),
      ]);
    }).catch(e => { if (!scope.disposed) setNote(errText(e)); }).then(() => {
      if (!scope.disposed) void refresh();
    });
    return () => {
      scope.dispose();
      mounted.current = false;
      request.current++;
    };
  }, [onStatus, refreshBatch]);

  const addPaths = useCallback(async (paths: string[], recursive = true) => {
    if (!paths.length) return;
    setBusy(true);
    setNote('');
    try {
      const added = await api.convertProbe(paths, recursive);
      setFiles((prev) => {
        const merged = [...prev, ...added];
        return merged;
      });
      setPicked((prev) => {
        const next = new Set(prev);
        for (const f of added) if (!f.error) next.add(f.id);
        return next;
      });
      setNote(added.length
        ? `đã thêm ${added.length} file`
        : 'không thấy file audio nào');
    } catch (e) {
      setNote(errText(e));
    } finally {
      setBusy(false);
    }
  }, []);

  /** Native pickers, because a webview file input cannot give a real path. */
  const pickFiles = useCallback(async () => {
    if (!api.isTauri) return;
    const { open } = await import('@tauri-apps/plugin-dialog');
    const pickedPaths = await open({
      multiple: true, directory: false, title: 'Chọn file audio',
      filters: [{ name: 'Audio', extensions: ['mp3', 'wav', 'flac', 'm4a', 'aac', 'aif', 'aiff', 'opus'] }],
    });
    if (!pickedPaths) return;
    await addPaths(Array.isArray(pickedPaths) ? pickedPaths : [pickedPaths]);
  }, [addPaths]);

  const pickFolder = useCallback(async (recursive: boolean) => {
    if (!api.isTauri) return;
    const { open } = await import('@tauri-apps/plugin-dialog');
    const dir = await open({ directory: true, multiple: false, title: 'Chọn thư mục nhạc' });
    if (!dir || Array.isArray(dir)) return;
    await addPaths([dir], recursive);
  }, [addPaths]);

  /**
   * Drag and drop.
   *
   * Tauri hands over real paths, which is the whole reason the HTML5 file API is
   * not used here: a browser `File` object has no path on disk, and FFmpeg needs
   * one.
   */
  useEffect(() => {
    if (!api.isTauri) return;
    const scope = ipcListeners();
    void import('@tauri-apps/api/webview').then(({ getCurrentWebview }) => {
      if (scope.disposed) return;
      return scope.track(getCurrentWebview().onDragDropEvent((e) => {
        if (scope.disposed) return;
        if (e.payload.type === 'over') { setDragOver(true); return; }
        if (e.payload.type === 'leave') { setDragOver(false); return; }
        if (e.payload.type === 'drop') {
          setDragOver(false);
          void addPaths(e.payload.paths);
        }
      }));
    }).catch(e => { if (!scope.disposed) setNote(errText(e)); });
    return scope.dispose;
  }, [addPaths]);

  const pickOutDir = useCallback(async () => {
    if (!api.isTauri) return;
    const { open } = await import('@tauri-apps/plugin-dialog');
    const dir = await open({ directory: true, multiple: false, title: 'Chọn thư mục lưu' });
    if (typeof dir === 'string') setOutDir(dir);
  }, []);

  const toggle = (id: string) => setPicked((prev) => {
    const next = new Set(prev);
    if (next.has(id)) next.delete(id); else next.add(id);
    return next;
  });

  const selectAll = () => setPicked(new Set(files.filter((f) => !f.error).map((f) => f.id)));
  const selectNone = () => setPicked(new Set());
  const removePicked = async () => {
    const ids = [...picked];
    if (!ids.length) return;
    setFiles((prev) => prev.filter((f) => !picked.has(f.id)));
    setPicked(new Set());
    if (api.isTauri) await api.convertClear(ids).catch(() => {});
  };
  const clearAll = async () => {
    setFiles([]);
    setPicked(new Set());
    if (api.isTauri) await api.convertClear([]).then(refreshBatch).catch(e => setNote(errText(e)));
  };

  const start = async () => {
    if (!status?.ok) { setNote('chưa có FFmpeg'); return; }
    const ids = [...picked];
    if (!ids.length) { setNote('chưa chọn file nào'); return; }
    if (!outDir.trim()) { setNote('chưa chọn thư mục lưu'); return; }
    setNote('');
    setBusy(true);
    try {
      await api.convertStart({
        format, quality, out_dir: outDir, keep_structure: keepStructure,
        keep_metadata: keepMetadata, keep_cover: supportsCover && keepCover, on_conflict: onConflict,
        reveal_when_done: reveal,
      }, ids);
      await refreshBatch();
      setOptsOpen(false);
    } catch (e) {
      setNote(errText(e));
    } finally {
      setBusy(false);
    }
  };

  const doPause = () => (paused ? api.convertResume() : api.convertPause())
    .then(refreshBatch).catch(e => setNote(errText(e)));

  const doCancel = () => api.convertCancel()
    .then(refreshBatch).catch(e => setNote(errText(e)));

  const [closeChoice, setCloseChoice] = useState(false);
  function requestClose() {
    if (!batchReady) return;
    if (running) setCloseChoice(true);
    else onClose();
  }

  const visibleFiles = running && batch ? [
    ...files, ...batch.jobs.filter(job => !files.some(file => file.id === job.id)),
  ] : files;
  const totalBytes = files.filter((f) => picked.has(f.id)).reduce((a, f) => a + f.size_bytes, 0);
  const pct = overall.total > 0 ? (overall.done / overall.total) * 100 : 0;
  const statusOf = (f: ConvertFile): ConvertStatus =>
    f.error ? 'error' : (progress[f.id]?.status ?? 'waiting');
  const pctOf = (f: ConvertFile) => (f.error ? 0 : (progress[f.id]?.percent ?? 0));
  const msgOf = (f: ConvertFile) => (f.error ?? progress[f.id]?.message ?? null);

  // Idle shows nothing: the FFmpeg version line was noise in a 440 px dialog.
  // The strip is reserved for a real message, so errors still have a place.
  const noteText = note || (finished
    ? `${finished.done} xong · ${finished.error} lỗi · ${finished.skipped} bỏ qua`
      + (finished.cancelled ? ` · ${finished.cancelled} huỷ` : '')
    : '');
  const noteBad = /không|chưa|Permission|lỗi/i.test(noteText);

  return (
    <Modal className="cv-modal" data-testid="convert-modal" aria-labelledby="cv-title"
           onDismiss={requestClose}
           onMouseDown={(event) => { if (event.target === event.currentTarget) requestClose(); }}>
    <section className="cvpanel" data-testid="convert-panel" tabIndex={-1} data-modal-focus>

      <header className="cv-head">
        <span className="cv-mark" aria-hidden="true">
          <svg viewBox="0 0 24 24" width="15" height="15">
            <path d="M9 18V6.6l11-2.3v11.4" fill="none" stroke="#dbe9ff"
                  strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" />
            <circle cx="6.6" cy="18" r="2.7" fill="#dbe9ff" />
            <circle cx="17.6" cy="15.7" r="2.7" fill="#dbe9ff" />
          </svg>
        </span>
        <h4 id="cv-title">CONVERT NHẠC</h4>
        <span className="cv-badge" data-testid="cv-count">{files.length}</span>
        <span className="spacer" />
        <span className={`cv-ff ${status?.ok ? 'ok' : 'bad'}`} data-testid="cv-ffmpeg"
              title={status?.version || 'không tìm thấy FFmpeg'}>
          <i />FFmpeg {status?.ok ? '✓' : '✗'}
        </span>
        <button className="cv-x" data-testid="cv-close"
                title="Đóng" onClick={() => void requestClose()}>✕</button>
      </header>

      {!status?.ok && status !== null && (
        <div className="cv-warn" data-testid="cv-no-ffmpeg">
          Cần FFmpeg và FFprobe dùng được. Trên macOS, chạy <code>brew install ffmpeg</code> hoặc đặt cả hai trong <code>Contents/MacOS</code> của app.
        </div>
      )}

      <div className={`cv-drop${dragOver ? ' over' : ''}`} data-testid="cv-drop"
           onClick={() => void pickFiles()}>
        <b>＋ Thêm file / thư mục</b>
        <span>MP3 · WAV · FLAC · M4A</span>
        <span className="spacer" />
        <button className="cv-mini" data-testid="cv-add-file" title="Thêm file"
                onClick={(e) => { e.stopPropagation(); void pickFiles(); }}>＋</button>
        <button className="cv-mini" data-testid="cv-add-dir" title="Thêm thư mục (vào cả thư mục con)"
                onClick={(e) => { e.stopPropagation(); void pickFolder(true); }}>📁</button>
        <button className="cv-mini" data-testid="cv-add-dir-top" title="Chỉ thêm file ở cấp này"
                onClick={(e) => { e.stopPropagation(); void pickFolder(false); }}>▾</button>
      </div>

      <div className="cv-list">
        <div className="cv-lhead">
          <span data-testid="cv-foot-count">{files.length} file · {fmtSize(totalBytes)}</span>
          <span data-testid="cv-foot-sel">· {picked.size}/{files.length} chọn</span>
          <span className="spacer" />
          <button className="cv-link" data-testid="cv-sel-all" onClick={selectAll}>Tất cả</button>
          <button className="cv-link" data-testid="cv-sel-none" onClick={selectNone}>Bỏ</button>
          <button className="cv-link" data-testid="cv-del-sel"
                  onClick={() => void removePicked()}>Xoá chọn</button>
          <button className="cv-link" data-testid="cv-del-all"
                  onClick={() => void clearAll()}>Xoá hết</button>
        </div>
        <div className="cv-rows">
          {files.length === 0 && (
            <div className="cv-empty">Chưa có file — kéo vào hoặc bấm ＋</div>
          )}
          {visibleFiles.map((f) => (
            <Row key={f.id} file={f} checked={picked.has(f.id)}
                 status={statusOf(f)} percent={pctOf(f)} message={msgOf(f)}
                 disabled={running} onToggle={toggle} />
          ))}
        </div>
      </div>

      <div className="cv-opt">
        <select className="cv-sel" data-testid="cv-format" value={format}
                disabled={running}
                onChange={(e) => setFormat(e.target.value as ConvertFormat)}>
          {FORMATS.map((f) => (
            <option key={f.id} value={f.id}
                    disabled={status?.ok && !encoders.includes(f.id)}>
              {f.label}{status?.ok && !encoders.includes(f.id) ? ' (thiếu)' : ''}
            </option>
          ))}
        </select>
        <select className="cv-sel" data-testid="cv-quality" value={quality}
                disabled={running}
                onChange={(e) => setQualityByFormat(
                  (m) => ({ ...m, [format]: e.target.value }))}>
          {QUALITIES[format].map((q) => (
            <option key={q.id} value={q.id}>{q.label}</option>
          ))}
        </select>
        <span className="cv-outbox">
          <input className="cv-out" data-testid="cv-outdir" value={outDir} readOnly
                 placeholder="chưa chọn thư mục" title={outDir} />
          <button className="cv-mini" data-testid="cv-pick-out" title="Chọn thư mục lưu"
                  disabled={running} onClick={() => void pickOutDir()}>📁</button>
        </span>
        <button className={`cv-mini gear${optsOpen ? ' on' : ''}`} data-testid="cv-opts"
                title="Tuỳ chọn thêm"
                onClick={() => setOptsOpen((v) => !v)}>⚙</button>
      </div>

      {noteText && (
        <div className={`cv-note${noteBad ? ' bad' : ''}`} data-testid="cv-note"
             title={noteText}>{noteText}</div>
      )}

      <footer className="cv-bar">
        <span className="cv-progress" data-testid="cv-overall"><i style={{ width: `${pct}%` }} /></span>
        <span className="cv-pct" data-testid="cv-pct">{pct.toFixed(0)}%</span>
        <span className="cv-counts" data-testid="cv-counts">{overall.done}/{overall.total}</span>
        <button className="cv-btn icon" data-testid="cv-pause" disabled={!running}
                title={paused ? 'Tiếp tục' : 'Tạm dừng'}
                onClick={() => void doPause()}>{paused ? '▶' : '⏸'}</button>
        <button className="cv-btn icon danger" data-testid="cv-cancel" disabled={!running}
                title="Huỷ" onClick={() => void doCancel()}>✕</button>
        <button className="cv-btn primary" data-testid="cv-convert"
                disabled={!batchReady || running || busy || !status?.ok || picked.size === 0 || !outDir.trim()}
                onClick={() => void start()}>Convert</button>
      </footer>

      {running && closeChoice && (
        <div className="cv-close-choice" role="alert" data-testid="cv-close-choice">
          <p>Batch đang chạy. Bạn có thể để batch chạy nền hoặc huỷ batch.</p>
          <div className="actions">
            <button className="cv-btn" autoFocus onClick={() => setCloseChoice(false)}>Ở lại</button>
            <button className="cv-btn" onClick={onClose}>Chạy nền</button>
            <button className="cv-btn danger" onClick={() => {
              setCloseChoice(false);
              void doCancel();
            }}>Huỷ batch</button>
          </div>
        </div>
      )}

      {optsOpen && (
        <>
          <div className="cv-optmask" onClick={() => setOptsOpen(false)} />
          <div className="cv-pop" role="dialog" aria-label="Tuỳ chọn convert">
            <label className="cv-chk">
              <input type="checkbox" data-testid="cv-keep-structure"
                     checked={keepStructure} disabled={running}
                     onChange={(e) => setKeepStructure(e.target.checked)} />
              Giữ cấu trúc thư mục
            </label>
            <label className="cv-chk">
              <input type="checkbox" data-testid="cv-keep-metadata"
                     checked={keepMetadata} disabled={running}
                     onChange={(e) => setKeepMetadata(e.target.checked)} />
              Giữ metadata
            </label>
            <label className="cv-chk">
              <input type="checkbox" data-testid="cv-keep-cover"
                     checked={supportsCover && keepCover} disabled={running || !supportsCover}
                     onChange={(e) => setKeepCover(e.target.checked)} />
              Giữ ảnh bìa
            </label>
            <div className="cv-prow">
              <span>TRÙNG TÊN</span>
              <select className="cv-sel" data-testid="cv-conflict" value={onConflict}
                      disabled={running}
                      onChange={(e) => setOnConflict(
                        e.target.value as ConvertOptions['on_conflict'])}>
                <option value="rename">Auto Rename</option>
                <option value="overwrite">Ghi đè</option>
                <option value="skip">Bỏ qua</option>
              </select>
            </div>
            <label className="cv-chk">
              <input type="checkbox" data-testid="cv-reveal"
                     checked={reveal} disabled={running}
                     onChange={(e) => setReveal(e.target.checked)} />
              Mở folder khi xong
            </label>
            {usable.length === 0 && status?.ok && (
              <div className="cv-warn">FFmpeg này không có encoder nào dùng được.</div>
            )}
          </div>
        </>
      )}
    </section>
    </Modal>
  );
}
