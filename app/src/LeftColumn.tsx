import { useMemo, useState } from 'react';
import { api, type Cue, type Snapshot } from './api';
import MediaLibrary from './MediaLibrary';
import { SONG_COLORS } from './uiFormat';
import { beginDrag, endDrag, finishDrag, DRAG_THRESHOLD_PX } from './dragPayload';

// The left column, modelled on the user's own design: a branding block, a compact
// transport, a gold tab bar, then either the "Bài" (song) view or the "Nhạc" view.

export type LeftView = 'bai' | 'nhac';

/** Fallback swatch for a cue that has no colour of its own. */
const CUE_COLORS = ['#d9a441', '#e0492f', '#e07b2f', '#3fbf6a', '#4aa3e0', '#b06fe0'];

export { SONG_COLORS };

function cueColor(i: number): string { return CUE_COLORS[i % CUE_COLORS.length]; }

/** Format a frame count as HH:MM:SS.FF for the song OFFSET box. */
function offsetTC(frames: number, fps: number): string {
  const n = Math.max(1, Math.round(fps));
  const f = Math.max(0, Math.floor(frames));
  const s = Math.floor(f / n);
  const p = (x: number) => String(x).padStart(2, '0');
  return `${p(Math.floor(s / 3600))}:${p(Math.floor(s / 60) % 60)}:${p(s % 60)}.${p(f % n)}`;
}

interface Props {
  snap: Snapshot;
  fps: number;
  view: LeftView;
  onView: (v: LeftView) => void;
  selected: Set<string>;
  onSelect: (s: Set<string>) => void;
  onSeek: (f: number) => void;
  onAddCue: (folderId?: string) => void;
  onAddFolder: () => void;
  onCopy: () => void;
  onCut: () => void;
  onPaste: () => void;
  onDelete: () => void;
  onPlaceAudio: (mediaId: string, atFrame?: number) => void;
  /** Choose the song being edited. Never starts or stops playback. */
  onSelectSong: (id: string) => void;
  onSetSongColor: (id: string, color: string) => void;
  onDeleteSong: (id: string) => void;
  /** Copy a cue into another song's list (no timeline change). */
  onCopyCueToSong: (cueId: string, target: string) => void;
  /** Place a cue on the timeline of the song being edited. */
  onPlaceCue: (cueId: string, frame: number) => void;
  onReorderSong?: (id: string, toIndex: number) => void;
  onOpenCueLists: () => void;
  /** True once the user has pressed 📚; the drawer itself lives in App. */
  cueListsOpen?: boolean;
}

export default function LeftColumn({
  snap, fps, view, onView, selected, onSelect, onSeek,
  onAddCue, onAddFolder, onCopy, onCut, onPaste, onDelete, onPlaceAudio,
  onSelectSong, onSetSongColor, onDeleteSong, onCopyCueToSong, onPlaceCue,
  onOpenCueLists, cueListsOpen = false,
}: Props) {
  const [filter, setFilter] = useState('');
  const [searchOpen, setSearchOpen] = useState(false);
  const [collapsed, setCollapsed] = useState<Set<string>>(new Set());
  const [palette, setPalette] = useState<string | null>(null);
  const [dragCue, setDragCue] = useState<string | null>(null);
  const [dropSong, setDropSong] = useState<string | null>(null);

  const active = snap.active_folder;
  const playing = snap.playing_song ?? null;

  /** cue id -> number of appearances *in its own song*. */
  const useCount = useMemo(() => {
    const m = new Map<string, number>();
    for (const i of snap.instances ?? []) m.set(i.cue_id, (m.get(i.cue_id) ?? 0) + 1);
    return m;
  }, [snap.instances]);

  const byId = useMemo(() => {
    const m = new Map<string, Cue>();
    for (const c of snap.cues) m.set(c.id, c);
    return m;
  }, [snap.cues]);

  /** Search spans every song, because a cue belongs to one song only and the
   *  operator needs to find it wherever it lives. */
  const q = filter.trim().toLowerCase();
  const match = (c: Cue) => !q || c.name.toLowerCase().includes(q);
  const globalMatches = useMemo(() => {
    if (!q) return null;
    return snap.cues.filter((c) => c.name.toLowerCase().includes(q));
  }, [snap.cues, q]);

  const toggle = (id: string) => {
    const n = new Set(collapsed);
    if (n.has(id)) n.delete(id); else n.add(id);
    setCollapsed(n);
  };

  const folders = snap.folders.length ? snap.folders : [];

  return (
    <aside className="side-l lc">
      <div className="lc-brand">
        <div className="lc-logo">HS <span>TIMECODE</span></div>
        <div className="lc-tag">HUY SHOW CONTROL</div>
      </div>

      {/* Play and Pause are separate buttons by request; Pause acts on whatever is
          actually playing, Play on the song being edited. */}
      <div className="lc-tp">
        <button onClick={() => onSeek(0)} title="về đầu">⏮</button>
        <button className="play" onClick={() => void api.play()} title="phát bài đang chọn">▶</button>
        <button className="pause" onClick={() => void api.pause()} title="tạm dừng bài đang phát">❚❚</button>
        <button className="stop" onClick={() => void api.stop()} title="dừng">■</button>
        <button className="speed" data-testid="lc-rate" title="tốc độ phát">1×</button>
      </div>

      <div className="lc-tabs" data-testid="lc-tabs">
        <button className={view === 'bai' ? 'on' : ''} data-testid="tab-bai"
                onClick={() => onView('bai')}>Bài</button>
        <button className={view === 'nhac' ? 'on' : ''} data-testid="tab-nhac"
                onClick={() => onView('nhac')}>Nhạc</button>
        <button disabled title="chưa dùng">Lưu</button>
        <button disabled title="chưa dùng">Mở</button>
      </div>

      {view === 'bai' ? (
        <>
          <div className="lc-tools">
            <button className="primary" data-testid="lc-add-cue"
                    onClick={() => onAddCue(active || folders[0]?.id)}>+ Cue</button>
            <button onClick={onAddFolder} data-testid="lc-add-folder">+ Bài</button>
            <button onClick={() => setSearchOpen((v) => !v)} data-testid="lc-search-toggle"
                    title="tìm cue trong mọi bài">🔍</button>
            <button onClick={onOpenCueLists} data-testid="lc-cue-lists"
                    className={cueListsOpen ? 'on' : ''}
                    title="danh sách cue dùng lại được">📚</button>
          </div>

          {searchOpen && (
            <div className="lc-search">
              <span>🔍</span>
              <input
                autoFocus
                data-testid="lc-search"
                placeholder="Tìm cue — tên hoặc số…"
                value={filter}
                onChange={(e) => setFilter(e.target.value)}
                onKeyDown={(e) => { if (e.key === 'Escape') { setFilter(''); setSearchOpen(false); } }}
              />
              {filter && <button onClick={() => setFilter('')} title="xoá lọc">×</button>}
            </div>
          )}

          <div className="lc-body">
            {/* Search results are grouped by owning song, because a cue cannot be
                shared between songs. Clicking one switches to that song. */}
            {globalMatches && (
              <div className="lc-searchres" data-testid="lc-search-results">
                {globalMatches.length === 0 && (
                  <div className="lc-empty">Không tìm thấy cue nào</div>
                )}
                {folders.map((f) => {
                  const hits = globalMatches.filter((c) => c.folder_id === f.id);
                  if (hits.length === 0) return null;
                  return (
                    <div key={`sr-${f.id}`} className="lc-srgroup">
                      <div className="lc-srhead">{f.name}</div>
                      {hits.map((c) => (
                        <div key={`sr-${c.id}`} className="lc-srrow" data-testid={`sr-${c.id}`}
                             onClick={() => { onSelectSong(f.id); onSelect(new Set([c.id])); }}>
                          <i className="lc-bar" style={{ background: c.color || '#4aa3e0' }} />
                          <span>{c.name}</span>
                        </div>
                      ))}
                    </div>
                  );
                })}
              </div>
            )}

            {!globalMatches && folders.map((f) => {
              const ids = f.children ?? [];
              const cues = ids.map((id) => byId.get(id)).filter((c): c is Cue => !!c && match(c));
              const isSel = f.id === active;
              const isPlaying = f.id === playing;
              const count = cues.reduce((n, c) => n + (useCount.get(c.id) ?? 0), 0);
              return (
                <section key={f.id}
                         className={`lc-folder ${isSel ? 'sel' : ''} ${isPlaying ? 'playing' : ''} ${dropSong === f.id ? 'drop' : ''}`}
                         data-testid={`folder-${f.id}`}
                         style={f.color ? { background: `${f.color}1f`, borderColor: f.color } : undefined}
                         onClick={() => onSelectSong(f.id)}
                         onDragOver={(e) => { if (dragCue) { e.preventDefault(); setDropSong(f.id); } }}
                         onDragLeave={() => setDropSong((d) => (d === f.id ? null : d))}
                         onDrop={(e) => {
                           e.preventDefault();
                           const cueId = dragCue ?? e.dataTransfer.getData('text/cue-id');
                           setDropSong(null);
                           setDragCue(null);
                           // Dropping on the card copies the cue; nothing is placed
                           // on any timeline. Only the card is a copy target.
                           if (cueId && cueId !== '' && f.id !== byId.get(cueId)?.folder_id) {
                             onCopyCueToSong(cueId, f.id);
                           }
                         }}>
                  <header className="lc-fhead">
                    <span className="lc-grip" title="kéo để đổi thứ tự bài"
                          data-testid={`folder-grip-${f.id}`}
                          draggable
                          onDragStart={(e) => { e.dataTransfer.setData('text/song-id', f.id); }}
                          onClick={(e) => e.stopPropagation()}>⠿</span>
                    <span className="lc-tri" data-testid={`folder-tri-${f.id}`}
                          onClick={(e) => { e.stopPropagation(); toggle(f.id); }}>
                      {collapsed.has(f.id) ? '▶' : '▼'}
                    </span>
                    <span className="lc-fname">{f.name}</span>
                    {isPlaying && <span className="lc-live" data-testid={`folder-playing-${f.id}`}>▶</span>}
                    <span className="lc-pill" title="số lần trên timeline">{count}</span>
                    <span className="lc-ico" title="màu bài"
                          data-testid={`folder-color-${f.id}`}
                          onClick={(e) => { e.stopPropagation(); setPalette(palette === f.id ? null : f.id); }}>🎨</span>
                    <span className="lc-ico" title="xoá bài"
                          data-testid={`folder-del-${f.id}`}
                          onClick={(e) => { e.stopPropagation(); onDeleteSong(f.id); }}>🗑</span>
                  </header>

                  {palette === f.id && (
                    <div className="lc-palette" data-testid={`palette-${f.id}`}
                         onClick={(e) => e.stopPropagation()}>
                      {SONG_COLORS.map((c) => (
                        <i key={c} style={{ background: c }}
                           className={f.color === c ? 'on' : ''}
                           onClick={() => { onSetSongColor(f.id, c); setPalette(null); }} />
                      ))}
                      <input type="color" title="màu tuỳ chọn"
                             value={f.color || '#4aa3e0'}
                             onChange={(e) => onSetSongColor(f.id, e.target.value)} />
                    </div>
                  )}

                  <div className="lc-offset">
                    <span className="lc-olbl">OFFSET</span>
                    <span className="lc-oval" data-testid={`offset-${f.id}`}>
                      {offsetTC(f.offset_frames ?? 0, fps)}
                    </span>
                  </div>

                  {!collapsed.has(f.id) && (
                    cues.length === 0
                      ? <div className="lc-empty">Chưa có cue — nhấn + Cue</div>
                      : <ul className="lc-cues">
                          {cues.map((c, i) => (
                            <li key={c.id}
                                className={selected.has(c.id) ? 'sel' : ''}
                                data-testid={`cue-row-${c.id}`}
                                onPointerDown={(e) => {
                                  // Arm a pointer drag. A plain click still selects,
                                  // because the timeline only acts once the pointer
                                  // has actually moved.
                                  const x0 = e.clientX, y0 = e.clientY;
                                  const id = c.id;
                                  setDragCue(id);
                                  let armed = false;
                                  const start = (ev: PointerEvent) => {
                                    if (Math.abs(ev.clientX - x0) > DRAG_THRESHOLD_PX
                                     || Math.abs(ev.clientY - y0) > DRAG_THRESHOLD_PX) {
                                      armed = true;
                                      beginDrag({ kind: 'cue', id, label: c.name }, x0, y0);
                                      window.removeEventListener('pointermove', start);
                                    }
                                  };
                                  window.addEventListener('pointermove', start);
                                  window.addEventListener('pointerup', (ev) => {
                                    window.removeEventListener('pointermove', start);
                                    // A real drag announces itself so the timeline
                                    // can accept it; a plain click stays a click.
                                    if (armed) finishDrag(ev.clientX, ev.clientY);
                                    else endDrag();
                                    setDragCue(null);
                                    setDropSong(null);
                                  }, { once: true });
                                }}
                                onClick={(e) => { e.stopPropagation(); onSelectSong(f.id); onSelect(new Set([c.id])); }}
                                onDoubleClick={() => onPlaceCue(c.id, snap.frame)}>
                              <i className="lc-bar" style={{ background: c.color || cueColor(i) }} />
                              <div className="lc-txt">
                                <b>{c.name}</b>
                                <small>{c.osc_address || 'chưa điền địa chỉ OSC'}</small>
                              </div>
                              <span className="lc-mult" title="số lần trên timeline của bài này"
                                    data-testid={`cue-count-${c.id}`}>×{useCount.get(c.id) ?? 0}</span>
                            </li>
                          ))}
                        </ul>
                  )}
                </section>
              );
            })}
            {folders.length === 0 && (
              <div className="lc-empty">Chưa có bài — nhấn + Bài</div>
            )}
          </div>
        </>
      ) : (
        <>
          <MediaLibrary onPlace={onPlaceAudio} frame={snap.frame} fps={fps}
                        showPlaying={snap.state === 'playing'} />
        </>
      )}
    </aside>
  );
}
