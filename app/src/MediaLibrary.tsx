import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { api, type AudioClipDto, type MediaItem } from './api';
import { beginDrag, beginGesture, endedGesture, endGesture, finishDrag } from './dragPayload';
import { ipcListeners } from './ipcListeners';
import Modal from './Modal';

export interface MusicOutput {
  device: string;
  busy: boolean;
  revision: number;
  error: string | null;
  previewId: string | null;
  onDevice: (name: string) => void;
  onReady: (revision: number) => void;
}

interface Props {
  /** Place at the playhead when no frame is given. */
  onPlace: (mediaId: string, atFrame: number) => void;
  frame: number;
  output: MusicOutput;
  mediaRevision: number;
  clips?: AudioClipDto[];
  /** True while the show is actually playing: preview is forbidden then. */
  showPlaying?: boolean;
}

type SortDir = 'newest' | 'az' | 'za';
const SPEEDS = [0.5, 0.75, 1, 1.25, 1.5, 2];

export default function MediaLibrary({ onPlace, frame, output, mediaRevision, clips, showPlaying = false }: Props) {
  const [items, setItems] = useState<MediaItem[]>(() => api.isTauri ? [] : DEMO);
  const libraryRequest = useRef(0);
  const importing = useRef(false);
  const dropTarget = useRef<HTMLDivElement>(null);
  const [busy, setBusy] = useState(false);
  const [dragOver, setDragOver] = useState(false);
  const [message, setMessage] = useState<{ text: string; error?: boolean } | null>(null);
  const [relinking, setRelinking] = useState<string | null>(null);
  const [filter, setFilter] = useState('');
  const [searchOpen, setSearchOpen] = useState(false);
  // Sort is a *view* concern: it never reorders the stored library.
  const [sortDir, setSortDir] = useState<SortDir>('newest');
  const musicList = useRef<HTMLDivElement>(null);
  const showNewest = useCallback(() => {
    setFilter('');
    setSortDir('newest');
    musicList.current?.scrollTo(0, 0);
  }, []);
  const [previewId, setPreviewId] = useState<string | null>(null);
  const [demoPlaying, setDemoPlaying] = useState<string | null>(null);
  const [previewBusy, setPreviewBusy] = useState(false);
  const [previewError, setPreviewError] = useState<{ revision: number; text: string } | null>(null);
  const [speed, setSpeed] = useState(1);
  const [devices, setDevices] = useState<string[]>([]);
  const [removal, setRemoval] = useState<{ item: MediaItem; revision: number; clipIds: string[] } | null>(null);
  const [removing, setRemoving] = useState(false);
  const [removeError, setRemoveError] = useState('');

  const refresh = useCallback(async () => {
    if (!api.isTauri) return;
    const request = ++libraryRequest.current;
    try {
      const list = await api.library();
      if (request === libraryRequest.current) setItems(list);
    } catch (error) {
      if (request === libraryRequest.current) setMessage({ text: String(error), error: true });
    }
  }, []);

  useEffect(() => {
    void refresh();
    return () => { libraryRequest.current += 1; };
  }, [refresh, mediaRevision]);

  useEffect(() => {
    if (!api.isTauri) return;
    let alive = true;
    void api.audioDevices().then((list) => { if (alive) setDevices(list); }).catch(() => {});
    return () => { alive = false; };
  }, [output.revision]);

  const deviceChoices = output.device && !devices.includes(output.device)
    ? [...devices, output.device] : devices;
  const playingId = showPlaying || output.busy ? null : api.isTauri ? output.previewId : demoPlaying;
  const selectedItem = items.find((item) => item.id === (playingId ?? previewId));
  const disabledPreview = showPlaying || output.busy || previewBusy;
  const deviceError = output.error ?? (previewError?.revision === output.revision ? previewError.text : null);
  const clipsUsingRemoval = removal?.clipIds.length ?? 0;

  const importPaths = useCallback(async (paths: string[]) => {
    if (importing.current || paths.length === 0) return;
    importing.current = true;
    setBusy(true);
    setMessage(null);
    try {
      let ok = 0;
      let failure = '';
      for (const path of paths) {
        try { await api.importMedia(path); ok += 1; }
        catch (error) { failure = String(error); }
      }
      if (ok) showNewest();
      setMessage({ text: `Đã nhập ${ok}/${paths.length} file.${failure ? ` ${failure}` : ''}`, error: !!failure });
      await refresh();
    } finally {
      importing.current = false;
      setBusy(false);
    }
  }, [refresh, showNewest]);

  useEffect(() => {
    if (!api.isTauri) return;
    const scope = ipcListeners();
    void import('@tauri-apps/api/webview').then(({ getCurrentWebview }) => {
      if (scope.disposed) return;
      return scope.track(getCurrentWebview().onDragDropEvent(({ payload }) => {
        if (scope.disposed) return;
        if (payload.type === 'leave') {
          setDragOver(false);
          return;
        }
        // Wry reports AppKit/GTK coordinates in logical units, and Win32 in physical pixels.
        const scale = navigator.platform.startsWith('Win') ? window.devicePixelRatio : 1;
        const { x, y } = payload.position;
        const inside = !importing.current && !!dropTarget.current?.contains(document.elementFromPoint(x / scale, y / scale));
        setDragOver(inside && payload.type !== 'drop');
        if (inside && payload.type === 'drop') void importPaths(payload.paths);
      }));
    }).catch(error => {
      if (!scope.disposed) setMessage({ text: `Không bật được kéo thả nhạc. ${error}`, error: true });
    });
    return scope.dispose;
  }, [importPaths]);

  const pick = async () => {
    if (importing.current) return;
    try {
      if (!api.isTauri) {
        showNewest();
        setItems((it) => [...it, { id: `demo${it.length}`, name: `demo-${it.length + 1}.wav`, duration_secs: 30, sample_rate: 48000 }]);
        return;
      }
      const mod = await import('@tauri-apps/plugin-dialog');
      // Multiple selection in one gesture; the old build imported only the first.
      const sel = await (mod.open as (o: unknown) => Promise<string | string[] | null>)({
        multiple: true,
        filters: [{ name: 'Audio', extensions: ['wav', 'mp3', 'aiff', 'aif', 'flac', 'm4a', 'aac', 'ogg'] }],
      });
      if (!sel) return;
      await importPaths(Array.isArray(sel) ? sel : [sel]);
    } catch (e) {
      setMessage({ text: `Không thêm được nhạc. ${e}`, error: true });
    }
  };

  const visible = useMemo(() => {
    const q = filter.trim().toLowerCase();
    const list = q ? items.filter((m) => m.name.toLowerCase().includes(q)) : items;
    if (sortDir === 'newest') return [...list].reverse();
    return [...list].sort((a, b) => sortDir === 'az'
      ? a.name.localeCompare(b.name)
      : b.name.localeCompare(a.name));
  }, [items, filter, sortDir]);

  const togglePreview = async (m: MediaItem) => {
    if (disabledPreview || m.missing) return;
    const stop = playingId === m.id;
    setPreviewId(m.id);
    setPreviewError(null);
    if (!api.isTauri) { setDemoPlaying(stop ? null : m.id); return; }
    setPreviewBusy(true);
    try {
      if (stop) await api.previewStop();
      else {
        await api.previewPlay(m.id, speed);
        output.onReady(output.revision);
      }
    } catch (error) {
      setPreviewError({ revision: output.revision, text: String(error) });
    } finally {
      setPreviewBusy(false);
    }
  };

  const changeSpeed = async (s: number) => {
    setSpeed(s);
    if (api.isTauri && playingId) {
      try { await api.previewSpeed(s); }
      catch (error) { setPreviewError({ revision: output.revision, text: String(error) }); }
    }
  };

  /**
   * Point a broken reference at a replacement file.
   *
   * Only the file changes: the media id stays, so every audio appearance keeps
   * its position, trim and lane. That is the whole point of relinking rather than
   * deleting and re-importing.
   */
  const relink = async (m: MediaItem) => {
    if (!api.isTauri) return;
    setRelinking(m.id);
    setMessage(null);
    try {
      const mod = await import('@tauri-apps/plugin-dialog');
      const sel = await (mod.open as (o: unknown) => Promise<string | null>)({
        multiple: false,
        filters: [{ name: 'Audio', extensions: ['wav', 'mp3', 'aiff', 'aif', 'flac', 'm4a', 'aac', 'ogg'] }],
      });
      if (!sel) return;
      await api.relinkMedia(m.id, String(sel));
      setMessage({ text: `Đã nối lại “${m.name}”. Vị trí và trim giữ nguyên.` });
      await refresh();
    } catch (e) { setMessage({ text: `Không nối lại được file. ${e}`, error: true }); }
    finally { setRelinking(null); }
  };

  const remove = async () => {
    if (!removal || removing) return;
    const { item, revision } = removal;
    setRemoving(true);
    setRemoveError('');
    try {
      if (api.isTauri) await api.removeMedia(item.id, revision, removal.clipIds);
      else if (demoPlaying === item.id) setDemoPlaying(null);
      setItems((list) => list.filter((entry) => entry.id !== item.id));
      setPreviewId((id) => id === item.id ? null : id);
      setRemoval(null);
      setMessage({ text: `Đã gỡ “${item.name}” khỏi thư viện.` });
      await refresh();
    } catch (error) {
      setRemoveError(String(error));
    } finally {
      setRemoving(false);
    }
  };

  const fmt = (name: string) => (name.split('.').pop() || '').toUpperCase();
  const mmss = (secs: number) => {
    const s = Math.max(0, Math.floor(secs));
    return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
  };

  return (
    <section className="library lc-lib" data-testid="media-library">
      <div className="lc-mhead">
        <span className="lc-mtitle">BÀI HÁT</span>
        <span className="spacer" />
        <button onClick={() => setSearchOpen((v) => !v)} data-testid="media-search-toggle"
                title="tìm nhạc">🔍</button>
        <button onClick={() => setSortDir((d) => (d === 'newest' ? 'az' : d === 'az' ? 'za' : 'newest'))}
                data-testid="media-sort"
                title="Sắp xếp theo thứ tự thêm hoặc tên">{sortDir === 'newest' ? 'Mới nhất' : sortDir === 'az' ? 'A→Z' : 'Z→A'}</button>
      </div>

      {searchOpen && (
        <div className="lc-search">
          <span>🔍</span>
          <input autoFocus data-testid="media-search"
                 placeholder="Tìm nhạc — tên file…"
                 value={filter}
                 onChange={(e) => setFilter(e.target.value)}
                 onKeyDown={(e) => { if (e.key === 'Escape') { setFilter(''); setSearchOpen(false); } }} />
          {filter && <button onClick={() => setFilter('')}>×</button>}
        </div>
      )}

      <label className="lc-preview-output">
        <span>Ngõ ra nghe thử</span>
        <select data-testid="media-audio-device" value={output.device}
                title={output.device || 'Mặc định hệ thống'}
                disabled={output.busy} onChange={(event) => output.onDevice(event.target.value)}>
          <option value="">Mặc định hệ thống</option>
          {deviceChoices.map((device) => <option value={device} key={device}>{device}</option>)}
        </select>
      </label>
      {!output.busy && deviceError && (
        <div className="lc-media-message error" data-testid="preview-error" role="alert">
          <strong>Không nghe thử được</strong>
          <span>{deviceError.replace(/^Error:\s*/i, '')}</span>
        </div>
      )}
      <div className={`lc-preview${playingId ? ' on' : ''}`} data-testid="media-preview">
        <div className="lc-preview-info" aria-live="polite">
          <span className="lc-preview-state">
            {showPlaying ? 'Show đang phát' : output.busy ? 'Đang đổi ngõ ra…'
              : previewBusy ? 'Đang xử lý…' : playingId ? 'Đang nghe thử'
                : selectedItem ? 'Đã dừng' : 'Chọn bài để nghe thử'}
          </span>
          {selectedItem && <span className="lc-preview-name" title={selectedItem.name}>{selectedItem.name}</span>}
        </div>
        <button className="lc-media-icon" data-testid="preview-play"
                aria-label={playingId ? 'Dừng nghe thử' : 'Nghe thử'}
                disabled={disabledPreview || !selectedItem || selectedItem.missing}
                onClick={() => { if (selectedItem) void togglePreview(selectedItem); }}>
          {playingId ? '■' : '▶'}
        </button>
        <select data-testid="preview-speed" value={speed} aria-label="Tốc độ nghe thử"
                disabled={disabledPreview} onChange={(e) => void changeSpeed(Number(e.target.value))}>
          {SPEEDS.map((s) => <option key={s} value={s}>{s}×</option>)}
        </select>
      </div>

      <div ref={dropTarget} className={`lc-drop${dragOver ? ' over' : ''}`} onClick={pick} data-testid="import-media"
           role="button" tabIndex={0} aria-busy={busy}
           onKeyDown={(e) => { if (e.key === 'Enter') void pick(); }}>
        <div className="lc-plus">+</div>
        <div>
          <b>{busy ? 'đang nhập…' : 'Thêm nhạc hoặc kéo vào'}</b>
          <small>MP3 · WAV · FLAC · M4A · AIFF — chọn nhiều file cùng lúc</small>
        </div>
      </div>

      {message && <div className={`lc-media-message${message.error ? ' error' : ''}`}
                       role={message.error ? 'alert' : 'status'} data-testid="media-msg">{message.text}</div>}

      <div ref={musicList} className="lc-body lc-music-body">
      <ul className="lc-songs">
        {visible.map((m) => (
          <li key={m.id}
              title={m.missing ? 'file thiếu — nối lại trước khi kéo' : 'kéo vào A1 để đặt tại vị trí'}
              onPointerDown={m.missing ? undefined : (e) => {
                if (e.button !== 0 || (e.target as Element).closest('button')) return;
                // Only the audio lane accepts this; the timeline refuses the rest.
                e.preventDefault();
                const x0 = e.clientX, y0 = e.clientY;
                const id = m.id;
                beginGesture(x0, y0);
                let armed = false;
                const start = (ev: PointerEvent) => {
                  if (endedGesture(ev.clientX, ev.clientY)) {
                    armed = true;
                    beginDrag({ kind: 'audio', id, label: m.name }, x0, y0);
                    window.removeEventListener('pointermove', start);
                  }
                };
                window.addEventListener('pointermove', start);
                window.addEventListener('pointerup', (ev) => {
                  window.removeEventListener('pointermove', start);
                  if (armed) finishDrag(ev.clientX, ev.clientY);
                  else endGesture();
                }, { once: true });
              }}
              className={`lc-song${playingId === m.id ? ' on' : ''}${m.missing ? ' missing' : ''}`}
              data-testid="media-item">
            <div className="lc-sinfo">
              <div className="lc-sname" title={m.name}>{m.name}</div>
              <div className="lc-smeta">
                {playingId === m.id
                  ? <span className="lc-playing">Đang nghe thử</span>
                  : m.missing
                    ? <span className="lc-missing" data-testid={`missing-${m.name}`}>Thiếu file</span>
                    : <span className={`lc-fmt ${fmt(m.name).toLowerCase()}`}>{fmt(m.name)}</span>}
                <span className="lc-len">{mmss(m.duration_secs)}</span>
                {!m.missing && playingId !== m.id && <span className="lc-sample-rate">{(m.sample_rate / 1000).toFixed(1)} kHz</span>}
              </div>
            </div>
            <div className="lc-media-actions">
              {m.missing ? (
                <button className="lc-relink" data-testid={`relink-${m.name}`} disabled={!!relinking}
                        title="Chọn file thay thế và giữ vị trí đã đặt" onClick={() => void relink(m)}>
                  {relinking === m.id ? '…' : 'Nối lại'}
                </button>
              ) : (
                <>
                  <button className="lc-media-icon lc-media-play"
                          title={playingId === m.id ? 'Dừng nghe thử' : 'Nghe thử'}
                          aria-label={`${playingId === m.id ? 'Dừng nghe thử' : 'Nghe thử'} ${m.name}`}
                          data-testid={`preview-${m.name}`} disabled={disabledPreview}
                          onClick={() => void togglePreview(m)}>{playingId === m.id ? '■' : '▶'}</button>
                  <button className="lc-place" title={`Đặt vào A1 tại frame ${frame}`}
                          data-testid={`place-${m.name}`} onClick={() => onPlace(m.id, frame)}>+A1</button>
                </>
              )}
              <button className="lc-media-icon lc-media-remove"
                      title="Gỡ khỏi thư viện"
                      aria-label={`Gỡ ${m.name} khỏi thư viện`}
                      data-testid={`remove-${m.name}`}
                      onClick={() => { setRemoveError(''); setRemoval({
                        item: m, revision: mediaRevision,
                        clipIds: (clips ?? []).filter(c => c.media_id === m.id).map(c => c.id),
                      }); }}>
                <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.2" aria-hidden="true">
                  <path d="M2.5 4.5h11M6 4.5v-2h4v2m2.5 0-.7 9h-7.6l-.7-9m3 2v5m3-5v5" />
                </svg>
              </button>
            </div>
          </li>
        ))}
        {visible.length === 0 && (
          <li className="lc-none">{items.length === 0 ? 'chưa có nhạc — thêm một file' : 'không tìm thấy nhạc'}</li>
        )}
      </ul>
      </div>
      {removal && (
        <Modal className="modal-backdrop" aria-labelledby="media-remove-title"
               onDismiss={() => { if (!removing) setRemoval(null); }}>
          <section className="modal media-remove-dialog">
            <h3 id="media-remove-title">Gỡ nhạc khỏi thư viện?</h3>
            <p><strong>{removal.item.name}</strong></p>
            <p>{clipsUsingRemoval
              ? `Gỡ cả ${clipsUsingRemoval} clip dùng file này trên timeline của tất cả các bài. Giữ nguyên bài timecode, cue, mốc thời gian và file gốc.`
              : 'File gốc trên máy vẫn được giữ.'}</p>
            {removeError && <p role="alert" className="lc-media-message error">{removeError}</p>}
            <div className="actions">
              <button data-modal-focus disabled={removing} onClick={() => setRemoval(null)}>
                Huỷ
              </button>
              <button className="danger" data-testid="media-remove-confirm" disabled={removing}
                        onClick={() => void remove()}>{removing ? 'Đang gỡ…' : 'Chỉ gỡ nhạc'}</button>
            </div>
          </section>
        </Modal>
      )}
    </section>
  );
}

const DEMO: MediaItem[] = [
  { id: 'demo-a', name: 'intro.wav', duration_secs: 30, sample_rate: 48000 },
  { id: 'demo-b', name: 'song.mp3', duration_secs: 180, sample_rate: 44100 },
];
