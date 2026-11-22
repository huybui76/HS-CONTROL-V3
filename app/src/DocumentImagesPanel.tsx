import { ipcListeners } from './ipcListeners';
import Modal from './Modal';
import { useCallback, useEffect, useMemo, useRef, useState, type RefObject } from 'react';
import { api, type DocumentInfo, type DocumentImageProgress, type DocumentImageSettings, type DocumentMediaItem, type DocumentSize } from './api';
import './documentImages.css';

const EXTENSIONS = ['pdf', 'doc', 'docx', 'ppt', 'pptx'];
type Mode = DocumentImageSettings['mode'];
type Row = { path: string; document?: DocumentInfo; error?: string };
type ImagesInfo = { sizes?: DocumentSize[]; error?: string };
type MediaInfo = { items?: DocumentMediaItem[]; error?: string };
type QuitChoice = 'wait' | 'cancel' | 'stay';
type Preview = { size: DocumentSize; url: string; key: string };

function fileName(path: string) {
  return path.split(/[\\/]/).pop() || path;
}

function extension(path: string) {
  return fileName(path).split('.').pop()?.toLowerCase() ?? '';
}

function message(error: unknown) {
  return String(error).replace(/^Error:\s*/, '');
}

function validSizing(sizing: DocumentImageSettings['sizing']) {
  if (sizing.kind === 'dpi') return Number.isInteger(sizing.dpi) && sizing.dpi >= 24 && sizing.dpi <= 600;
  if (sizing.kind === 'canvas') {
    const { width, height } = sizing;
    return [width, height].every(n => Number.isInteger(n) && n >= 1 && n <= 16384)
      && width * height <= 48_000_000;
  }
  return true;
}

export default function DocumentImagesPanel({ onClose, onStatus, quitGuard }: {
  onClose: () => void;
  onStatus: (message: string) => void;
  quitGuard: RefObject<(() => Promise<boolean>) | null>;
}) {
  const documents = useRef(new Map<string, number>());
  const busy = useRef(false);
  const [activity, setActivity] = useState<'opening' | 'exporting' | null>(null);
  const [rows, setRows] = useState<Row[]>([]);
  const [selected, setSelected] = useState<string>();
  const [mode, setMode] = useState<Mode>('pages');
  const [index, setIndex] = useState(0);
  const [preset, setPreset] = useState('1920');
  const [dpi, setDpi] = useState('150');
  const [width, setWidth] = useState('1920');
  const [height, setHeight] = useState('1080');
  const [format, setFormat] = useState<DocumentImageSettings['format']>('png');
  const [destination, setDestination] = useState('');
  const [scope, setScope] = useState<'current' | 'all'>('current');
  const [dragging, setDragging] = useState(false);
  const [embedded, setEmbedded] = useState<Record<number, ImagesInfo>>({});
  const [media, setMedia] = useState<Record<number, MediaInfo>>({});
  const [preview, setPreview] = useState<Preview>();
  const [previewError, setPreviewError] = useState<{ key: string; message: string }>();
  const [status, setStatus] = useState('');
  const [errors, setErrors] = useState<string[]>([]);
  const [output, setOutput] = useState('');
  const [progress, setProgress] = useState<DocumentImageProgress>();
  const [quitPrompt, setQuitPrompt] = useState<{ choose: (choice: QuitChoice) => void } | null>(null);

  const settings = useMemo<DocumentImageSettings>(() => ({
    mode,
    format,
    sizing: mode !== 'pages' ? { kind: 'long_edge', pixels: 1920 }
      : preset === 'dpi' ? { kind: 'dpi', dpi: Number(dpi) }
        : preset === 'canvas' ? { kind: 'canvas', width: Number(width), height: Number(height) }
          : { kind: 'long_edge', pixels: Number(preset) },
  }), [mode, format, preset, dpi, width, height]);

  const valid = mode !== 'pages' || validSizing(settings.sizing);
  const row = rows.find(item => item.path === selected);
  const id = row?.document?.id;
  const imageInfo = id === undefined ? undefined : embedded[id];
  const sizes = mode === 'images' ? imageInfo?.sizes : row?.document?.pages;
  const mediaInfo = mode === 'media' && id !== undefined ? media[id] : undefined;
  const mediaItem = mediaInfo?.items?.[index];
  const currentCount = (mode === 'media' ? mediaInfo?.items?.length : sizes?.length) ?? 0;
  const unavailable = row?.error || (mode === 'media' ? mediaInfo?.error
    : mode === 'images' ? imageInfo?.error : row?.document?.page_error);
  const previewKey = JSON.stringify([id, index, settings]);
  const shown = preview?.key === previewKey ? preview : undefined;
  const renderError = previewError?.key === previewKey ? previewError.message : '';
  const dimensions = mode === 'images' ? sizes?.[index] : shown?.size;
  const readyRows = rows.filter(item => item.document && (mode === 'media'
    ? ['ppt', 'pptx'].includes(extension(item.path))
    : mode === 'images' || item.document.pages.length > 0));
  const outputUnit = mode === 'media' ? 'tệp media' : 'ảnh';
  const exportingName = rows.find(item => item.document?.id === progress?.id)?.path;
  const visibleStatus = progress && activity === 'exporting'
    ? `${fileName(exportingName ?? '')} · ${progress.completed}/${progress.total} ${outputUnit}`
    : status;

  const addPaths = useCallback(async (paths: string[]) => {
    if (busy.current) return;
    const accepted = [...new Set(paths)].filter(path => EXTENSIONS.includes(extension(path)));
    if (!accepted.length) {
      setStatus('Chọn tệp PDF, DOC, DOCX, PPT hoặc PPTX.');
      return;
    }
    busy.current = true;
    setActivity('opening');
    setSelected(accepted[0]);
    setIndex(0);
    setErrors([]);
    setOutput('');
    setRows(previous => {
      const newRows = accepted.filter(path => !previous.some(row => row.path === path)).map(path => ({ path }));
      return [...previous, ...newRows];
    });
    try {
      for (const path of accepted) {
        if (documents.current.has(path)) continue;
        setStatus(`Đang đọc ${fileName(path)}…`);
        try {
          const document = await api.documentOpen(path);
          documents.current.set(path, document.id);
          setRows(previous => previous.map(row => row.path === path ? { path, document } : row));
        } catch (error) {
          setRows(previous => previous.map(row => row.path === path ? { path, error: message(error) } : row));
        }
      }
      setStatus('');
    } finally {
      busy.current = false;
      setActivity(null);
    }
  }, []);

  useEffect(() => {
    if (!api.isTauri) return;
    const scope = ipcListeners();
    const drag = import('@tauri-apps/api/webview').then(({ getCurrentWebview }) => {
      if (scope.disposed) return;
      return scope.track(getCurrentWebview().onDragDropEvent(event => {
        if (scope.disposed) return;
        const payload = event.payload;
        if (payload.type === 'enter' || payload.type === 'over') setDragging(true);
        if (payload.type === 'leave' || payload.type === 'drop') setDragging(false);
        if (payload.type === 'drop') void addPaths(payload.paths);
      }));
    });
    const progressListener = import('@tauri-apps/api/event').then(({ listen }) => {
      if (scope.disposed) return;
      return scope.track(listen<DocumentImageProgress>('document-image-progress', event => {
        if (!scope.disposed) setProgress(event.payload);
      }));
    });
    void Promise.all([drag, progressListener]).catch(error => {
      if (!scope.disposed) setStatus(message(error));
    });
    return scope.dispose;
  }, [addPaths]);

  useEffect(() => {
    if (mode !== 'images' || id === undefined || imageInfo) return;
    let active = true;
    api.documentImagesInfo(id).then(
      sizes => { if (active) setEmbedded(value => ({ ...value, [id]: { sizes } })); },
      error => { if (active) setEmbedded(value => ({ ...value, [id]: { error: message(error) } })); },
    );
    return () => { active = false; };
  }, [mode, id, imageInfo]);

  useEffect(() => {
    if (mode !== 'media' || id === undefined || mediaInfo) return;
    let active = true;
    api.documentMediaInfo(id).then(
      items => { if (active) setMedia(value => ({ ...value, [id]: { items } })); },
      error => { if (active) setMedia(value => ({ ...value, [id]: { error: message(error) } })); },
    );
    return () => { active = false; };
  }, [mode, id, mediaInfo]);

  useEffect(() => {
    if (mode === 'media' || !valid || id === undefined || index >= currentCount) return;
    let active = true;
    const timer = window.setTimeout(() => {
      api.documentPreview(id, index, settings).then(
        result => { if (active) { setPreview({ ...result, key: previewKey }); setPreviewError(undefined); } },
        error => { if (active) setPreviewError({ key: previewKey, message: message(error) }); },
      );
    }, 120);
    return () => { active = false; window.clearTimeout(timer); };
  }, [mode, valid, id, index, currentCount, settings, previewKey]);

  async function pickFiles() {
    if (!api.isTauri) { setStatus('Mở HS Control trên máy để chuyển tài liệu.'); return; }
    try {
      const { open } = await import('@tauri-apps/plugin-dialog');
      const paths = await open({ title: 'Chọn tài liệu', multiple: true, filters: [
        { name: 'PDF, Word, PowerPoint', extensions: EXTENSIONS },
      ] });
      if (paths) await addPaths(Array.isArray(paths) ? paths : [paths]);
    } catch (error) { setStatus(message(error)); }
  }

  async function chooseFolder() {
    if (!api.isTauri) return null;
    const { open } = await import('@tauri-apps/plugin-dialog');
    const path = await open({ directory: true, multiple: false, title: 'Chọn thư mục lưu ảnh' });
    if (path) setDestination(path);
    return path;
  }

  async function exportImages() {
    if (busy.current) return;
    busy.current = true;
    setActivity('exporting');
    setOutput('');
    setErrors([]);
    setProgress(undefined);
    setStatus('');
    try {
      const directory = destination || await chooseFolder();
      if (!directory) return;
      const batch = scope === 'all' ? rows : row ? [row] : [];
      const ids = batch.flatMap(item => item.document ? [item.document.id] : []);
      const failures = batch.filter(item => !item.document).map(
        item => `${fileName(item.path)}: ${item.error || 'Không đọc được tệp.'}`,
      );
      if (!ids.length) {
        setErrors(failures);
        return;
      }
      setStatus('Đang chuẩn bị tài liệu…');
      const exported = api.documentExport(ids, settings, directory);
      quitGuard.current = async () => {
        const choice = await new Promise<QuitChoice>(choose => setQuitPrompt({ choose }));
        setQuitPrompt(null);
        if (choice === 'stay') return false;
        try {
          if (choice === 'cancel') await api.documentCancelExport();
          await exported;
          return true;
        } catch (error) {
          setStatus(message(error));
          return false;
        }
      };
      const { count, directory: last, errors, cancelled } = await exported;
      const result = cancelled ? `Đã hủy. Đã xuất ${count} ${outputUnit}.`
        : count === 0 ? `Chưa xuất được ${outputUnit}.` : `Đã xuất ${count} ${outputUnit}.`;
      setStatus(result);
      setErrors([...failures, ...errors]);
      if (count) {
        setOutput(scope === 'all' ? directory : last ?? '');
        onStatus(result);
      }
    } catch (error) {
      setStatus(message(error));
    } finally {
      quitGuard.current = null;
      busy.current = false;
      setActivity(null);
    }
  }

  function removeCurrent() {
    if (!row || busy.current) return;
    if (id !== undefined) {
      void api.documentClose([id]).catch(error => setStatus(message(error)));
      documents.current.delete(row.path);
    }
    const remaining = rows.filter(item => item.path !== row.path);
    setRows(remaining);
    setSelected(remaining[0]?.path);
    setIndex(0);
    setErrors([]);
  }

  function requestClose() {
    if (quitPrompt) { quitPrompt.choose('stay'); return; }
    if (busy.current) return;
    const ids = [...documents.current.values()];
    if (ids.length) void api.documentClose(ids).catch(error => onStatus(message(error)));
    onClose();
  }

  const itemLabel = mode === 'media' ? 'Tệp' : mode === 'images' ? 'Ảnh' : extension(selected ?? '').startsWith('ppt') ? 'Slide' : 'Trang';
  const isBusy = activity !== null || quitPrompt !== null;
  const enabled = valid && !isBusy && (scope === 'current' ? currentCount > 0 : readyRows.length > 0);
  const exportLabel = mode === 'media' ? 'Tách media' : mode === 'images' ? 'Tách ảnh' : `Xuất ${format.toUpperCase()}`;

  return (
    <Modal className="docimg" aria-labelledby="docimg-title" data-testid="document-images-panel"
      onDismiss={requestClose}>
      <header className="docimg-head">
        <span className="docimg-mark" aria-hidden="true">▧</span>
        <div><span>CÔNG CỤ</span><h2 id="docimg-title">Tài liệu thành ảnh</h2></div>
        <button type="button" className="docimg-close" onClick={requestClose} disabled={isBusy} aria-label="Đóng">×</button>
      </header>

      <div className="docimg-workspace">
        <section className="docimg-box docimg-source" aria-labelledby="docimg-source-title">
          <header><h3 id="docimg-source-title">Tệp nguồn</h3><span>{rows.length} tệp</span></header>
          <button type="button" className={`docimg-drop${dragging ? ' over' : ''}`} onClick={() => void pickFiles()} disabled={isBusy}>
            <strong>＋ Thêm hoặc thả tệp</strong><span>PDF · DOC · DOCX · PPT · PPTX</span>
          </button>
          <div className="docimg-files">
            {rows.map(item => {
              const ext = extension(item.path);
              const unit = ext.startsWith('ppt') ? 'slide' : 'trang';
              const count = item.document?.pages.length;
              const detail = count ? `${count} ${unit}`
                : item.error || item.document?.page_error ? 'Xem chi tiết' : 'Đang đọc…';
              return <button type="button" key={item.path} className="docimg-file" aria-pressed={selected === item.path}
                title={item.path} disabled={activity === 'exporting'} onClick={() => { setSelected(item.path); setIndex(0); }}>
                <span className={`docimg-ext ${ext}`}>{ext.toUpperCase()}</span>
                <span className="docimg-filename"><b>{fileName(item.path)}</b><small>{detail}</small></span>
              </button>;
            })}
          </div>
          {row && <button type="button" className="docimg-remove" disabled={isBusy} onClick={removeCurrent}>Bỏ tệp đang chọn</button>}
        </section>

        <section className="docimg-box docimg-preview" aria-labelledby="docimg-preview-title">
          <header><h3 id="docimg-preview-title">Xem trước</h3><span title={row?.path}>{row && fileName(row.path)}</span></header>
          <div className="docimg-stage" aria-live="polite">
            {mediaItem ? <div className="docimg-media-item">
                <span>{mediaItem.kind === 'video' ? 'Video' : 'Âm thanh'}</span>
                <strong>{mediaItem.name}</strong>
                <span>{new Intl.NumberFormat('vi-VN', { style: 'unit', unit: 'byte', notation: 'compact' }).format(mediaItem.bytes)}</span>
              </div> : shown && !renderError ? <img src={shown.url} alt={`${itemLabel} ${index + 1} · ${fileName(row?.path ?? '')}`} /> :
              <p role={unavailable || renderError ? 'alert' : undefined}>
                {unavailable || renderError || (!row ? 'Thêm tệp để xem ảnh đầu ra.'
                  : !valid ? 'Nhập kích thước trong phạm vi cho phép.'
                    : mode === 'media' && mediaInfo?.items && !currentCount
                      ? extension(row.path) === 'ppt'
                        ? 'Không tìm thấy media sau khi đọc PPT. Thử lưu lại dưới dạng PPTX trong PowerPoint.'
                        : 'Tệp không có video hoặc âm thanh nhúng được hỗ trợ.'
                      : mode === 'images' && sizes && !currentCount ? 'Tệp không có ảnh raster nhúng.'
                        : 'Đang đọc nội dung tệp…')}
              </p>}
          </div>
          <footer>
            <strong>{dimensions ? `${dimensions.width} × ${dimensions.height} px${mode === 'images' ? ' · Gốc' : ''}` : '—'}</strong>
            <div className="docimg-navigation">
              <button type="button" aria-label="Mục trước" disabled={index === 0} onClick={() => setIndex(index - 1)}>‹</button>
              <span>{currentCount ? `${itemLabel} ${index + 1} / ${currentCount}` : '—'}</span>
              <button type="button" aria-label="Mục sau" disabled={index + 1 >= currentCount} onClick={() => setIndex(index + 1)}>›</button>
            </div>
          </footer>
        </section>

        <section className="docimg-box docimg-options" aria-labelledby="docimg-options-title">
          <header><h3 id="docimg-options-title">Thiết lập xuất</h3></header>
          <fieldset disabled={activity === 'exporting'}>
            <legend className="docimg-sr">Thiết lập xuất</legend>
            <div>
              <span id="docimg-mode-label">Nội dung xuất</span>
              <div className="docimg-segments" role="group" aria-labelledby="docimg-mode-label">
                <button type="button" aria-pressed={mode === 'pages'} onClick={() => { setMode('pages'); setIndex(0); }}>Nguyên trang / slide</button>
                <button type="button" aria-pressed={mode === 'images'} onClick={() => { setMode('images'); setIndex(0); }}>Ảnh nhúng gốc</button>
                <button type="button" aria-pressed={mode === 'media'} onClick={() => { setMode('media'); setIndex(0); }}>Video / âm thanh nhúng</button>
              </div>
            </div>
            {mode === 'pages' && <>
              <label>Kích thước đầu ra
                <select value={preset} onChange={event => setPreset(event.target.value)}>
                  <option value="1920">Cạnh dài 1920 px</option>
                  <option value="3840">Cạnh dài 3840 px</option>
                  <option value="dpi">Theo DPI</option>
                  <option value="canvas">Khung pixel tùy chỉnh</option>
                </select>
              </label>
              {preset === 'dpi' && <label>Độ phân giải (24–600 DPI)
                <input type="number" min="24" max="600" value={dpi} onChange={event => setDpi(event.target.value)} />
              </label>}
              {preset === 'canvas' && <div className="docimg-dimensions">
                <label>Rộng (px)<input type="number" min="1" max="16384" value={width} onChange={event => setWidth(event.target.value)} /></label>
                <label>Cao (px)<input type="number" min="1" max="16384" value={height} onChange={event => setHeight(event.target.value)} /></label>
              </div>}
              <label>Định dạng ảnh
                <select value={format} onChange={event => setFormat(event.target.value === 'jpg' ? 'jpg' : 'png')}>
                  <option value="png">PNG</option><option value="jpg">JPG</option>
                </select>
              </label>
            </>}
            <p>{mode === 'media' ? 'PPTX giữ nguyên tệp gốc. Với PPT cũ, chỉ lấy được media còn giữ sau khi chuyển sang PPTX.'
              : mode === 'images' ? 'Giữ số pixel của ảnh raster. PNG, JPG và TIFF được giữ định dạng nếu có thể.'
              : preset === 'canvas' ? 'Giữ tỷ lệ. Phần khung dư được đệm đen.'
                : 'Giữ tỷ lệ từng trang hoặc slide. Kích thước pixel hiện dưới ảnh xem trước.'}</p>
          </fieldset>
        </section>
      </div>

      {(visibleStatus || errors.length > 0) && <div className="docimg-feedback" role="status">
        <span>{visibleStatus}</span>
        {output && <button type="button" onClick={() => void api.documentReveal(output).catch(error => setStatus(message(error)))}>Mở thư mục đầu ra</button>}
        {errors.length > 0 && <ul>{errors.map(error => <li key={error}>{error}</li>)}</ul>}
      </div>}
      {quitPrompt && <div className="docimg-feedback" role="group" aria-label="Thoát khi đang xuất tài liệu">
        <span>Batch đang xuất. Bạn có thể chờ hoàn tất hoặc hủy phần đang xuất rồi thoát.</span>
        <button type="button" autoFocus data-testid="docimg-quit-wait" onClick={() => quitPrompt.choose('wait')}>Chờ xong rồi thoát</button>
        <button type="button" data-testid="docimg-quit-cancel" onClick={() => quitPrompt.choose('cancel')}>Hủy batch rồi thoát</button>
        <button type="button" onClick={() => quitPrompt.choose('stay')}>Ở lại</button>
      </div>}
      <footer className="docimg-foot">
        <div className="docimg-destination">
          <span>Lưu tại</span>
          <button type="button" title={destination} disabled={isBusy} onClick={() => void chooseFolder().catch(error => setStatus(message(error)))}>
            {destination || 'Chọn thư mục…'}
          </button>
        </div>
        {rows.length > 1 && <label className="docimg-scope">
          <span className="docimg-sr">Tệp cần xuất</span>
          <select value={scope} disabled={isBusy} onChange={event => setScope(event.target.value === 'all' ? 'all' : 'current')}>
            <option value="current">Tệp đang chọn</option><option value="all">Tất cả tệp</option>
          </select>
        </label>}
        <button type="button" className="docimg-primary" disabled={!enabled} onClick={() => void exportImages()}>
          {activity === 'exporting' ? 'Đang xuất…' : exportLabel}
        </button>
      </footer>
    </Modal>
  );
}
