import { useEffect, useMemo, useState } from 'react';
import { api, type MediaItem } from './api';
import { beginDrag, beginGesture, endedGesture, endGesture, finishDrag } from './dragPayload';

interface Props {
  /** Place at the playhead when no frame is given. */
  onPlace: (mediaId: string, atFrame: number) => void;
  frame: number;
  fps: number;
  /** True while the show is actually playing: preview is forbidden then. */
  showPlaying?: boolean;
}

type SortDir = 'az' | 'za';
const SPEEDS = [0.5, 0.75, 1, 1.25, 1.5, 2];

export default function MediaLibrary({ onPlace, frame, fps, showPlaying = false }: Props) {
  const [items, setItems] = useState<MediaItem[]>([]);
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState('');
  const [relinking, setRelinking] = useState<string | null>(null);
  const [filter, setFilter] = useState('');
  const [searchOpen, setSearchOpen] = useState(false);
  // Sort is a *view* concern: it never reorders the stored library.
  const [sortDir, setSortDir] = useState<SortDir>('az');
  const [previewId, setPreviewId] = useState<string | null>(null);
  const [previewPlaying, setPreviewPlaying] = useState(false);
  const [speed, setSpeed] = useState(1);

  const refresh = async () => {
    if (!api.isTauri) { setItems(DEMO); return; }
    try { setItems(await api.library()); } catch (e) { setMsg(String(e)); }
  };

  useEffect(() => { refresh(); }, []);

  // The show taking over playback must silence any audition, otherwise two
  // unrelated streams would play at once.
  useEffect(() => {
    if (showPlaying && previewPlaying) {
      void api.previewStop().catch(() => {});
      setPreviewPlaying(false);
      setPreviewId(null);
    }
  }, [showPlaying, previewPlaying]);

  const importPaths = async (paths: string[]) => {
    let ok = 0;
    for (const p of paths) {
      try { await api.importMedia(p); ok += 1; }
      catch (e) { setMsg(`bỏ qua ${p}: ${e}`); }
    }
    setMsg(`đã nhập ${ok}/${paths.length} file`);
    await refresh();
  };

  const pick = async () => {
    setBusy(true);
    setMsg('');
    try {
      if (!api.isTauri) {
        setItems((it) => [...it, { id: `demo${it.length}`, name: `demo-${it.length + 1}.wav`, duration_secs: 30, sample_rate: 48000 }]);
        return;
      }
      const mod = await import('@tauri-apps/plugin-dialog');
      // Multiple selection in one gesture; the old build imported only the first.
      const sel = await (mod.open as (o: unknown) => Promise<string | string[] | null>)({
        multiple: true,
        filters: [{ name: 'Audio', extensions: ['wav', 'mp3', 'aiff', 'aif', 'flac', 'm4a', 'aac', 'ogg'] }],
      });
      if (!sel) { setMsg('cancelled'); return; }
      await importPaths(Array.isArray(sel) ? sel : [sel]);
    } catch (e) {
      setMsg(`import failed: ${e}`);
    } finally {
      setBusy(false);
    }
  };

  /** Drop from Finder: import every audio file that was dragged in. */
  const onDrop = async (e: React.DragEvent) => {
    e.preventDefault();
    const files = Array.from(e.dataTransfer.files ?? []);
    const paths = files.map((f) => (f as File & { path?: string }).path ?? '').filter(Boolean);
    if (paths.length === 0) { setMsg('không đọc được đường dẫn file'); return; }
    setBusy(true);
    try { await importPaths(paths); } finally { setBusy(false); }
  };

  const visible = useMemo(() => {
    const q = filter.trim().toLowerCase();
    const list = q ? items.filter((m) => m.name.toLowerCase().includes(q)) : items;
    return [...list].sort((a, b) => sortDir === 'az'
      ? a.name.localeCompare(b.name)
      : b.name.localeCompare(a.name));
  }, [items, filter, sortDir]);

  const togglePreview = async (m: MediaItem) => {
    if (!api.isTauri) { setPreviewId(m.id); setPreviewPlaying(true); return; }
    if (previewPlaying && previewId === m.id) { await api.previewStop(); setPreviewPlaying(false); return; }
    try {
      await api.previewPlay(m.id, speed);
      setPreviewId(m.id);
      setPreviewPlaying(true);
    } catch (e) { setMsg(`preview: ${e}`); }
  };

  const resetPreview = async () => {
    if (!api.isTauri) { setPreviewPlaying(false); setPreviewId(null); return; }
    await api.previewStop();
    setPreviewPlaying(false);
    setPreviewId(null);
  };

  const changeSpeed = async (s: number) => {
    setSpeed(s);
    if (api.isTauri && previewPlaying) await api.previewSpeed(s);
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
    setMsg('');
    try {
      const mod = await import('@tauri-apps/plugin-dialog');
      const sel = await (mod.open as (o: unknown) => Promise<string | null>)({
        multiple: false,
        filters: [{ name: 'Audio', extensions: ['wav', 'mp3', 'aiff', 'aif', 'flac', 'm4a', 'aac', 'ogg'] }],
      });
      if (!sel) { setMsg('đã huỷ'); return; }
      await api.relinkMedia(m.id, String(sel));
      setMsg(`đã nối lại "${m.name}" — vị trí và trim giữ nguyên`);
      await refresh();
    } catch (e) { setMsg(`nối lại thất bại: ${e}`); }
    finally { setRelinking(null); }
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
        <button onClick={() => setSortDir((d) => (d === 'az' ? 'za' : 'az'))}
                data-testid="media-sort"
                title="đảo chiều sắp xếp">{sortDir === 'az' ? 'A→Z' : 'Z→A'}</button>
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

      {/* One player for the whole library: only one file can be auditioned. */}
      <div className="lc-preview" data-testid="media-preview">
        <button data-testid="preview-play" disabled={showPlaying || !previewId}
                title={showPlaying ? 'không nghe thử khi show đang PLAY' : 'phát thử'}
                onClick={() => { const m = items.find((x) => x.id === previewId); if (m) void togglePreview(m); }}>
          {previewPlaying ? '❚❚' : '▶'}
        </button>
        <button data-testid="preview-reset" disabled={showPlaying || !previewId}
                onClick={() => void resetPreview()}>↻</button>
        <select data-testid="preview-speed" value={speed}
                onChange={(e) => void changeSpeed(Number(e.target.value))}>
          {SPEEDS.map((s) => <option key={s} value={s}>{s}×</option>)}
        </select>
        <span className="lc-hint">
          {showPlaying ? 'Đang chạy show — không nghe thử'
            : previewId ? `đang nghe: ${items.find((x) => x.id === previewId)?.name ?? ''}`
            : 'chọn một file để nghe thử'}
        </span>
      </div>

      <div className="lc-drop" onClick={pick} data-testid="import-media"
           role="button" tabIndex={0}
           onDragOver={(e) => { e.preventDefault(); }}
           onDrop={onDrop}
           onKeyDown={(e) => { if (e.key === 'Enter') void pick(); }}>
        <div className="lc-plus">+</div>
        <div>
          <b>{busy ? 'đang nhập…' : 'Thêm nhạc hoặc kéo vào'}</b>
          <small>MP3 · WAV · FLAC · M4A · AIFF — chọn nhiều file cùng lúc</small>
        </div>
      </div>

      {msg && <div className="msg" data-testid="media-msg">{msg}</div>}

      <ul className="lc-songs">
        {visible.map((m, i) => (
          <li key={m.id}
              title={m.missing ? 'file thiếu — nối lại trước khi kéo' : 'kéo vào A1 để đặt tại vị trí'}
              onPointerDown={m.missing ? undefined : (e) => {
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
              className={`lc-song ${previewId === m.id ? 'on' : ''} ${m.missing ? 'missing' : ''}`}
              data-testid="media-item">
            <span className="lc-idx">{i + 1}.</span>
            <div className="lc-sinfo">
              <div className="lc-sname" title={m.name}>{m.name}</div>
              <div className="lc-smeta">
                <span className={`lc-fmt ${fmt(m.name).toLowerCase()}`}>{fmt(m.name)}</span>
                <span className="lc-len">
                  {mmss(m.duration_secs)} · {(m.sample_rate / 1000).toFixed(1)} kHz
                </span>
                {m.missing && (
                  <span className="lc-missing" data-testid={`missing-${m.name}`}
                        title="Không tìm thấy file — vị trí và trim vẫn được giữ">
                    thiếu file
                  </span>
                )}
              </div>
            </div>
            {m.missing ? (
              <button className="lc-relink" data-testid={`relink-${m.name}`}
                      disabled={relinking === m.id}
                      title="chọn file thay thế; giữ nguyên vị trí và trim"
                      onClick={() => void relink(m)}>
                {relinking === m.id ? '…' : 'Nối lại'}
              </button>
            ) : (
              <button className="lc-ico" title="nghe thử"
                      data-testid={`preview-${m.name}`}
                      disabled={showPlaying}
                      onClick={() => void togglePreview(m)}>▶</button>
            )}
            <button className="lc-place" title={`đặt tại frame ${frame}`}
                    data-testid={`place-${m.name}`}
                    onClick={() => onPlace(m.id, frame)}>+A1</button>
          </li>
        ))}
        {visible.length === 0 && (
          <li className="lc-none">{items.length === 0 ? 'chưa có nhạc — thêm một file' : 'không tìm thấy nhạc'}</li>
        )}
      </ul>
    </section>
  );
}

const DEMO: MediaItem[] = [
  { id: 'demo-a', name: 'intro.wav', duration_secs: 30, sample_rate: 48000 },
  { id: 'demo-b', name: 'song.mp3', duration_secs: 180, sample_rate: 44100 },
];
